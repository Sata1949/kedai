// 角色卡正则脚本(regex_scripts)解析与消息处理
// 兼容两种位置:
//   1. extensions.regex_scripts[] (V2 常见)
//   2. 顶层 regex_scripts[] (部分导出格式)
// 用途:AI 输出(或输入)中的占位符/变量标记按正则替换为 display HTML(如状态栏、提示词标记),
//       替换结果用于前端可选 HTML 渲染,不注入 LLM system。
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 规范化后的正则脚本
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegexScript {
    pub id: String,
    /// 脚本名(如 "状态栏"、"去除变量更新")
    pub script_name: String,
    /// 查找模式(JS 风格,如 "/<StatusPlaceHolderImpl/>" 或 "pattern"/"gmi")
    pub find_regex: String,
    /// 替换字符串
    pub replace_string: String,
    /// markdownOnly=true 表示仅作用于用户可见消息(本客户端一律作用于消息渲染,不区分 role)
    pub markdown_only: bool,
    /// promptOnly=true 表示仅作用于发往 LLM 的提示词,不作用于前端显示渲染
    #[serde(default)]
    pub prompt_only: bool,
    /// 是否启用
    pub enabled: bool,
    /// 酒馆楼层深度下限:仅对深度 >= min_depth 的消息生效(深度 0 = 最新一条)。
    /// 「删除远楼层开场标记」类脚本靠它避免误删当前开场(wuwa 卡主开场空白根因:
    /// 归一化丢弃该字段后,渲染层对所有楼层无差别删除占位符)。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_depth: Option<u32>,
    /// 酒馆楼层深度上限:仅对深度 <= max_depth 的消息生效
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_depth: Option<u32>,
    /// ST 作用位点:1=用户输入, 2=AI输出, 3=斜杠命令, 5=世界书, 6=思考;空数组表示不限
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placement: Vec<u8>,
    /// ST 正则宏替换模式:0=不替换, 1=原文展开, 2=展开后正则转义
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub substitute_regex: u8,
    /// ST 捕获组/匹配文本在插值前剥除的子串列表
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trim_strings: Vec<String>,
}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

/// 从角色卡 data_raw 提取正则脚本(extensions.regex_scripts 或顶层 regex_scripts)
pub fn extract_regex_scripts(data_raw: &Value) -> Vec<RegexScript> {
    let candidates = [
        data_raw
            .get("extensions")
            .and_then(|e| e.get("regex_scripts"))
            .and_then(|r| r.as_array()),
        data_raw.get("regex_scripts").and_then(|r| r.as_array()),
        // V3 布局:data.extensions.regex_scripts
        data_raw
            .get("data")
            .and_then(|d| d.get("extensions"))
            .and_then(|e| e.get("regex_scripts"))
            .and_then(|r| r.as_array()),
    ];
    for arr in candidates.into_iter().flatten() {
        let mut out: Vec<RegexScript> = Vec::new();
        for v in arr {
            if let Some(s) = normalize_script(v) {
                out.push(s);
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    Vec::new()
}

/// 多键名兼容取字符串:酒馆生态脚本键名有 camelCase(findRegex)与
/// snake_case(find_regex)两种写法,只认一种会导致脚本被静默丢弃(界面无 HTML 可渲染)
fn get_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_str()))
}

fn get_bool(v: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(|x| x.as_bool()))
}

fn get_u32(v: &Value, keys: &[&str]) -> Option<u32> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(|x| x.as_u64()))
        .and_then(|n| u32::try_from(n).ok())
}

fn get_u8_vec(v: &Value, keys: &[&str]) -> Vec<u8> {
    for k in keys {
        if let Some(arr) = v.get(*k).and_then(|x| x.as_array()) {
            return arr
                .iter()
                .filter_map(|x| x.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect();
        }
    }
    Vec::new()
}

fn get_string_vec(v: &Value, keys: &[&str]) -> Vec<String> {
    for k in keys {
        if let Some(arr) = v.get(*k).and_then(|x| x.as_array()) {
            return arr
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .filter(|s| !s.is_empty())
                .collect();
        }
    }
    Vec::new()
}

/// 归一化单条外部正则脚本条目(键名 camelCase/snake_case 都收)。
///
/// **调用方不止角色卡**:全局正则库(IMPHUB ⑥,`services/regex_service.rs`)的落盘文件与
/// 导入入参也走这里——同一套键名映射只有这一处实现,库里的条目与卡里的条目口径不会分叉。
/// 取不到查找模式的条目返回 `None`(调用方负责跳过并计数,不得静默丢弃)。
pub(crate) fn normalize_script(v: &Value) -> Option<RegexScript> {
    let find_regex = get_str(v, &["findRegex", "find_regex"])
        .unwrap_or("")
        .trim()
        .to_string();
    if find_regex.is_empty() {
        // 有替换体但取不到查找模式 = 键名变体不识别,记录下来而不是静默丢弃
        if get_str(v, &["replaceString", "replace_string"]).is_some() {
            let keys: Vec<&str> = v
                .as_object()
                .map(|o| o.keys().map(|k| k.as_str()).collect())
                .unwrap_or_default();
            eprintln!("[regex_scripts] 丢弃脚本:取不到 findRegex/find_regex(实际键:{keys:?})");
        }
        return None;
    }
    // 启用态:本机形态写 `enabled`,酒馆形态写 `disabled`(取反)。**先认 enabled**——
    // 全局正则库的往返读写用的就是本机形态,若只认 disabled,库里停用的条目会在
    // 「读—归一—写回」后被静默复活(找不到 disabled 键 → 缺省 true)。
    let enabled = get_bool(v, &["enabled"])
        .or_else(|| get_bool(v, &["disabled"]).map(|d| !d))
        .unwrap_or(true);
    Some(RegexScript {
        id: get_str(v, &["id"]).unwrap_or("").to_string(),
        script_name: get_str(v, &["scriptName", "script_name"])
            .unwrap_or("")
            .to_string(),
        find_regex,
        replace_string: get_str(v, &["replaceString", "replace_string"])
            .unwrap_or("")
            .to_string(),
        markdown_only: get_bool(v, &["markdownOnly", "markdown_only"]).unwrap_or(false),
        prompt_only: get_bool(v, &["promptOnly", "prompt_only"]).unwrap_or(false),
        enabled,
        min_depth: get_u32(v, &["minDepth", "min_depth"]),
        max_depth: get_u32(v, &["maxDepth", "max_depth"]),
        placement: get_u8_vec(v, &["placement"]),
        substitute_regex: get_u32(v, &["substituteRegex", "substitute_regex"])
            .map(|n| n.min(2) as u8)
            .unwrap_or(0),
        trim_strings: get_string_vec(v, &["trimStrings", "trim_strings"]),
    })
}

/// 将 JS 风格模式(可选 /pattern/flags 包裹)拆分为 (pattern, flags)
fn split_js_regex(find_regex: &str) -> (String, String) {
    let t = find_regex.trim();
    if t.len() >= 2 && t.starts_with('/') {
        // 找到最后一个未转义的 '/'
        let mut i = t.len() - 1;
        while i > 0 {
            let c = t.as_bytes()[i];
            if c == b'/' {
                let count = t.as_bytes()[..i]
                    .iter()
                    .rev()
                    .take_while(|&&b| b == b'\\')
                    .count();
                if count % 2 == 0 {
                    let pattern = t[1..i].to_string();
                    let flags = t[i + 1..].to_string();
                    return (pattern, flags);
                }
            }
            i -= 1;
        }
    }
    (t.to_string(), String::new())
}

/// 从 JS flags 生成 regex 编译配置(regex crate)
fn build_regex(pattern: &str, flags: &str) -> Result<regex::Regex, String> {
    let mut b = regex::RegexBuilder::new(pattern);
    for ch in flags.chars() {
        match ch {
            'i' => {
                b.case_insensitive(true);
            }
            'm' => {
                b.multi_line(true);
            }
            's' => {
                b.dot_matches_new_line(true);
            }
            _ => {}
        }
    }
    b.build().map_err(|e| e.to_string())
}

/// 对文本执行全部启用的正则脚本替换(按顺序;正则无效或替换字符串为空时跳过该脚本)
pub fn apply_regex_scripts(text: &str, scripts: &[RegexScript]) -> String {
    let mut out = text.to_string();
    for s in scripts {
        if !s.enabled {
            continue;
        }
        if s.replace_string.is_empty() {
            continue;
        }
        let (pattern, flags) = split_js_regex(&s.find_regex);
        if pattern.is_empty() {
            continue;
        }
        let Ok(re) = build_regex(pattern.as_str(), &flags) else {
            continue;
        };
        // 用占位替换避免递归处理
        let placeholders: Vec<String> = (0..64).map(|i| format!("\u{0}KDAI_PH_{i}\u{0}")).collect();
        let mut used = 0usize;
        let mut replaced = String::with_capacity(out.len());
        let mut last = 0usize;
        for cap in re.captures_iter(&out) {
            if let Some(m) = cap.get(0) {
                replaced.push_str(&out[last..m.start()]);
                let ph = if used < placeholders.len() {
                    let p = placeholders[used].clone();
                    used += 1;
                    p
                } else {
                    format!("\u{0}KDAI_PH_{}_\u{0}", used + 1000)
                };
                replaced.push_str(&ph);
                last = m.end();
            }
        }
        replaced.push_str(&out[last..]);
        // 还原占位符
        for ph in placeholders.iter().take(used) {
            replaced = replaced.replace(ph, &s.replace_string);
        }
        out = replaced;
    }
    out
}

/// 后端提示词正则宏上下文(用于 `substitute_regex` = 1/2 展开 `{{user}}`/`{{char}}`)
#[derive(Debug, Clone, Copy, Default)]
pub struct RegexMacroCtx<'a> {
    pub user_name: &'a str,
    pub char_name: &'a str,
}

/// ST `placement` 常量:1=用户输入, 2=AI 输出, 5=世界书
pub const PLACEMENT_USER_INPUT: u8 = 1;
pub const PLACEMENT_AI_OUTPUT: u8 = 2;

enum PromptRegex {
    Standard(regex::Regex),
    Fancy(fancy_regex::Regex),
}

fn compile_prompt_regex(pattern: &str, flags: &str) -> Option<PromptRegex> {
    if let Ok(re) = build_regex(pattern, flags) {
        return Some(PromptRegex::Standard(re));
    }
    let mut prefix = String::new();
    for ch in flags.chars() {
        if matches!(ch, 'i' | 'm' | 's') && !prefix.contains(ch) {
            prefix.push(ch);
        }
    }
    let pat = if prefix.is_empty() {
        pattern.to_string()
    } else {
        format!("(?{prefix}){pattern}")
    };
    fancy_regex::RegexBuilder::new(&pat)
        .backtrack_limit(100_000)
        .build()
        .ok()
        .map(PromptRegex::Fancy)
}

fn apply_trim_strings(mut val: String, trims: &[String]) -> String {
    for t in trims {
        if !t.is_empty() {
            val = val.replace(t, "");
        }
    }
    val
}

fn expand_prompt_replace<'a>(
    replace_template: &str,
    full_match: &str,
    groups: &[Option<&'a str>],
    named: impl Fn(&str) -> Option<&'a str>,
    trims: &[String],
) -> String {
    // 对齐 ST runRegexScript:替换 {{match}} / $0 / $1..$n / $<name>,其余 $ 字面保留
    let src = replace_template.replace("{{match}}", "$0");
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next.is_ascii_digit() {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                if let Ok(idx) = src[start..end].parse::<usize>() {
                    let raw = if idx == 0 {
                        Some(full_match)
                    } else {
                        groups.get(idx).copied().flatten()
                    };
                    if let Some(v) = raw {
                        out.push_str(&apply_trim_strings(v.to_string(), trims));
                    }
                    i = end;
                    continue;
                }
            } else if next == b'<' {
                if let Some(close_rel) = src[i + 2..].find('>') {
                    let name = &src[i + 2..i + 2 + close_rel];
                    if let Some(v) = named(name) {
                        out.push_str(&apply_trim_strings(v.to_string(), trims));
                    }
                    i = i + 2 + close_rel + 1;
                    continue;
                }
            }
        }
        let Some(ch) = src[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn substitute_find_macros(pattern: &str, mode: u8, macros: Option<RegexMacroCtx<'_>>) -> String {
    let Some(ctx) = macros else {
        return pattern.to_string();
    };
    if mode == 0 {
        return pattern.to_string();
    }
    let fmt = |v: &str| {
        if mode == 2 {
            regex::escape(v)
        } else {
            v.to_string()
        }
    };
    let u = fmt(ctx.user_name);
    let c = fmt(ctx.char_name);
    pattern
        .replace("{{user}}", &u)
        .replace("{{USER}}", &u)
        .replace("{{char}}", &c)
        .replace("{{CHAR}}", &c)
}

/// 后端提示词侧完整 ST 正则管线(C8):
/// - 仅运行 `enabled && (prompt_only || !markdown_only)` 的规则
/// - 按 `placement`（1=user, 2=assistant）与 `min_depth`/`max_depth`（0=最新消息）精准过滤
/// - 支持空替换删除、无限次匹配、捕获组（`$1`/`$0`/`$<name>`/`{{match}}`）、`trim_strings`、`substitute_regex` 与 `fancy-regex` 前瞻回退
pub fn apply_prompt_regex_scripts(
    text: &str,
    scripts: &[RegexScript],
    placement: u8,
    depth: u32,
    macros: Option<RegexMacroCtx<'_>>,
) -> String {
    let mut out = text.to_string();
    for s in scripts {
        if !s.enabled || (!s.prompt_only && s.markdown_only) {
            continue;
        }
        if !s.placement.is_empty() && !s.placement.contains(&placement) {
            continue;
        }
        if let Some(min) = s.min_depth {
            if depth < min {
                continue;
            }
        }
        if let Some(max) = s.max_depth {
            if depth > max {
                continue;
            }
        }
        let trimmed = s.find_regex.trim();
        let has_js_delims = trimmed.len() >= 2 && trimmed.starts_with('/');
        let (raw_pattern, flags) = split_js_regex(trimmed);
        let pattern = substitute_find_macros(&raw_pattern, s.substitute_regex, macros);
        if pattern.is_empty() {
            continue;
        }
        let global = !has_js_delims || flags.contains('g');
        let Some(re) = compile_prompt_regex(&pattern, &flags) else {
            continue;
        };
        out = match re {
            PromptRegex::Standard(re) => {
                let mut next = String::with_capacity(out.len());
                let mut last = 0usize;
                for cap in re.captures_iter(&out) {
                    let Some(m) = cap.get(0) else { continue };
                    next.push_str(&out[last..m.start()]);
                    let groups: Vec<Option<&str>> = (0..cap.len())
                        .map(|idx| cap.get(idx).map(|g| g.as_str()))
                        .collect();
                    let rep = expand_prompt_replace(
                        &s.replace_string,
                        m.as_str(),
                        &groups,
                        |name| cap.name(name).map(|g| g.as_str()),
                        &s.trim_strings,
                    );
                    next.push_str(&rep);
                    last = m.end();
                    if !global {
                        break;
                    }
                }
                next.push_str(&out[last..]);
                next
            }
            PromptRegex::Fancy(re) => {
                let mut next = String::with_capacity(out.len());
                let mut last = 0usize;
                for cap_res in re.captures_iter(&out) {
                    let Ok(cap) = cap_res else { break };
                    let Some(m) = cap.get(0) else { continue };
                    next.push_str(&out[last..m.start()]);
                    let groups: Vec<Option<&str>> = (0..cap.len())
                        .map(|idx| cap.get(idx).map(|g| g.as_str()))
                        .collect();
                    let rep = expand_prompt_replace(
                        &s.replace_string,
                        m.as_str(),
                        &groups,
                        |name| cap.name(name).map(|g| g.as_str()),
                        &s.trim_strings,
                    );
                    next.push_str(&rep);
                    last = m.end();
                    if !global {
                        break;
                    }
                }
                next.push_str(&out[last..]);
                next
            }
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn script(find: &str, repl: &str, enabled: bool, markdown_only: bool) -> RegexScript {
        RegexScript {
            id: "x".into(),
            script_name: "t".into(),
            find_regex: find.into(),
            replace_string: repl.into(),
            markdown_only,
            prompt_only: false,
            enabled,
            min_depth: None,
            max_depth: None,
            placement: Vec::new(),
            substitute_regex: 0,
            trim_strings: Vec::new(),
        }
    }

    /// 从 extensions.regex_scripts 提取
    #[test]
    fn extracts_from_extensions() {
        let raw = json!({
            "extensions": {
                "regex_scripts": [
                    { "id": "1", "scriptName": "状态栏", "findRegex": "/<StatusPlaceHolderImpl\\/>/g", "replaceString": "<div class=\"status\">状态</div>", "markdownOnly": true, "disabled": false },
                    { "id": "2", "scriptName": "去除标记", "findRegex": "<UpdateVariable>[\\s\\S]*?</UpdateVariable>", "replaceString": "", "markdownOnly": true, "disabled": false }
                ]
            }
        });
        let scripts = extract_regex_scripts(&raw);
        assert_eq!(scripts.len(), 2);
        assert_eq!(scripts[0].script_name, "状态栏");
        assert!(scripts[0].markdown_only);
        assert!(scripts[0].enabled);
    }

    /// 楼层深度限制保留:wuwa 卡「删除远楼层开场标记」minDepth=2(只对远楼层生效),
    /// 归一化丢弃它会使渲染层误删当前开场的占位符,主开场界面永远空白
    #[test]
    fn preserves_floor_depth_limits() {
        let raw = json!({
            "extensions": {
                "regex_scripts": [
                    { "id": "1", "scriptName": "删除远楼层开场标记", "findRegex": "\\[角色创建与故事开场\\]", "replaceString": "", "markdownOnly": true, "disabled": false, "minDepth": 2, "maxDepth": null },
                    { "id": "2", "scriptName": "蛇形键", "find_regex": "/A/g", "replace_string": "B", "markdown_only": true, "enabled": true, "min_depth": 3 }
                ]
            }
        });
        let scripts = extract_regex_scripts(&raw);
        assert_eq!(scripts.len(), 2);
        assert_eq!(scripts[0].min_depth, Some(2));
        assert_eq!(scripts[0].max_depth, None);
        assert_eq!(scripts[1].min_depth, Some(3));
    }

    /// V3 data.extensions 布局
    #[test]
    fn extracts_from_v3_data() {
        let raw = json!({
            "data": {
                "extensions": {
                    "regex_scripts": [
                        { "id": "1", "scriptName": "s", "findRegex": "/A/g", "replaceString": "B", "markdownOnly": true, "disabled": false }
                    ]
                }
            }
        });
        let scripts = extract_regex_scripts(&raw);
        assert_eq!(scripts.len(), 1);
    }

    /// JS 风格模式拆分
    #[test]
    fn splits_js_regex() {
        assert_eq!(
            split_js_regex("/<StatusPlaceHolderImpl\\/>/g").0,
            "<StatusPlaceHolderImpl\\/>"
        );
        assert_eq!(split_js_regex("/abc/i").1, "i");
        assert_eq!(split_js_regex("plain").0, "plain");
    }

    /// 占位符替换生效
    #[test]
    fn replaces_placeholder() {
        let s = script(
            r"/<StatusPlaceHolderImpl\s*\/?>/",
            "<b>状态</b>",
            true,
            true,
        );
        let out = apply_regex_scripts("你好 <StatusPlaceHolderImpl/> 再见", &[s]);
        assert_eq!(out, "你好 <b>状态</b> 再见");
    }

    /// 多脚本顺序替换
    #[test]
    fn applies_in_order() {
        let s1 = script("A", "B", true, true);
        let s2 = script("B", "C", true, true);
        // "A B" → s1(A→B) → "B B" → s2(B→C) → "C C"(顺序替换的自然结果)
        let out = apply_regex_scripts("A B", &[s1, s2]);
        assert_eq!(out, "C C");
    }

    /// 禁用 / 空替换串 / 无效正则跳过
    #[test]
    fn skips_invalid_scripts() {
        let disabled = script("A", "B", false, true);
        let empty_repl = script("A", "", true, true);
        let bad_re = script("([", "B", true, true);
        let out = apply_regex_scripts("A", &[disabled, empty_repl, bad_re]);
        assert_eq!(out, "A");
    }

    /// snake_case 键名兼容(部分导出器写 find_regex/replace_string/script_name/markdown_only,
    /// 只认 camelCase 会把整批脚本静默丢弃 → 角色卡界面只有文字没有 HTML)
    #[test]
    fn extracts_snake_case_keys() {
        let raw = json!({
            "extensions": {
                "regex_scripts": [
                    { "id": "1", "script_name": "状态栏", "find_regex": "/<StatusPlaceHolderImpl\\/>/g", "replace_string": "<div>状态</div>", "markdown_only": true, "disabled": false }
                ]
            }
        });
        let scripts = extract_regex_scripts(&raw);
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].script_name, "状态栏");
        assert_eq!(scripts[0].replace_string, "<div>状态</div>");
        assert!(scripts[0].markdown_only);
        assert!(scripts[0].enabled);
    }

    /// 混合键名:camelCase 优先,缺项回退 snake_case
    #[test]
    fn mixed_key_styles_fallback() {
        let raw = json!({
            "extensions": {
                "regex_scripts": [
                    { "findRegex": "/A/g", "replace_string": "B" }
                ]
            }
        });
        let scripts = extract_regex_scripts(&raw);
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].find_regex, "/A/g");
        assert_eq!(scripts[0].replace_string, "B");
    }

    /// 归一化对**本机序列化形态**往返安全(全局正则库整库读写要经它重新归一):
    /// `enabled: false` 必须保住——只认 `disabled` 会让停用条目在读—写往返后静默复活。
    #[test]
    fn serialized_script_roundtrip_keeps_enabled() {
        let s = script("A", "B", false, true);
        let value = serde_json::to_value(&s).unwrap();
        let back = normalize_script(&value).expect("本机形态应可归一");
        assert!(!back.enabled, "停用条目往返后不得复活");
        assert_eq!(back.find_regex, "A");
        assert_eq!(back.replace_string, "B");
        assert!(back.markdown_only);
        // 酒馆形态仍按 disabled 取反(旧口径零变化)
        let st_off = json!({ "findRegex": "/A/g", "replaceString": "B", "disabled": true });
        assert!(!normalize_script(&st_off).unwrap().enabled);
        let st_on = json!({ "findRegex": "/A/g", "replaceString": "B", "disabled": false });
        assert!(normalize_script(&st_on).unwrap().enabled);
    }

    /// promptOnly / prompt_only 字段归一化(供前端跳过仅注入提示词的脚本)
    #[test]
    fn preserves_prompt_only_flag() {
        let raw = json!({
            "extensions": {
                "regex_scripts": [
                    { "findRegex": "/X/g", "replaceString": "Y", "markdownOnly": false, "promptOnly": true },
                    { "find_regex": "/A/g", "replace_string": "B", "markdown_only": true, "prompt_only": false }
                ]
            }
        });
        let scripts = extract_regex_scripts(&raw);
        assert_eq!(scripts.len(), 2);
        assert!(scripts[0].prompt_only);
        assert!(!scripts[0].markdown_only);
        assert!(!scripts[1].prompt_only);
        assert!(scripts[1].markdown_only);
    }

    #[test]
    fn prompt_regex_pipeline_handles_delete_depth_placement_captures_and_lookahead() {
        let raw = json!({
            "extensions": {
                "regex_scripts": [
                    { "scriptName": "删变量", "findRegex": "/<UpdateVariable>[\\s\\S]*?<\\/UpdateVariable>/g", "replaceString": "", "promptOnly": true, "markdownOnly": false, "placement": [2] },
                    { "scriptName": "10楼留总结", "findRegex": "/[\\s\\S]*?<summary>([\\s\\S]*?)<\\/summary>[\\s\\S]*/g", "replaceString": "摘要:$1", "promptOnly": true, "markdownOnly": false, "placement": [2], "minDepth": 10 },
                    { "scriptName": "仅前端美化", "findRegex": "/正文/g", "replaceString": "<b>正文</b>", "promptOnly": false, "markdownOnly": true, "placement": [2] },
                    { "scriptName": "前瞻去重", "findRegex": "/(啊)(?=啊)/g", "replaceString": "", "promptOnly": true, "markdownOnly": false, "placement": [2] }
                ]
            }
        });
        let scripts = extract_regex_scripts(&raw);
        let msg = "正文啊啊啊<UpdateVariable>x</UpdateVariable><summary>主角到达学院</summary>";
        // depth=2, assistant: 删变量 + 前瞻去重生效, 10楼留总结未到 minDepth, 仅前端美化跳过
        let d2 = apply_prompt_regex_scripts(msg, &scripts, PLACEMENT_AI_OUTPUT, 2, None);
        assert_eq!(d2, "正文啊<summary>主角到达学院</summary>");
        // depth=10, assistant: 10楼留总结生效且 $1 捕获组展开
        let d10 = apply_prompt_regex_scripts(msg, &scripts, PLACEMENT_AI_OUTPUT, 10, None);
        assert_eq!(d10, "摘要:主角到达学院");
        // depth=10, user: placement=[2] 不作用于用户输入
        let u10 = apply_prompt_regex_scripts(msg, &scripts, PLACEMENT_USER_INPUT, 10, None);
        assert_eq!(u10, msg);
    }
}
