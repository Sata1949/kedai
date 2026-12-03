// 世界书完整 ST 匹配引擎(C7):
//   1. JS 风格 /pattern/flags 拆分 + regex 线性引擎优先、fancy-regex 前瞻回退(带进程级缓存)
//   2. selective + selectiveLogic(0=AND_ANY / 1=NOT_ALL / 2=NOT_ANY / 3=AND_ALL)
//   3. match_whole_words(ASCII 词边界判定,不误伤中文等非 ASCII 字符)
//   4. 递归控制标记(exclude_recursion / prevent_recursion / delay_until_recursion)
//
// 从 parsing/world_book.rs 拆出以遵守 check-file-size 上限,同属 L1 解析层(零上层依赖)。
use crate::parsing::world_book::WorldEntry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// ST 世界书扩展匹配与递归控制标记(扁平序列化到 WorldEntry)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorldStFlags {
    /// 是否启用主/副关键词选择性逻辑(false 时保持旧兼容:keys 与 keys_secondary 并列 OR)
    #[serde(default, skip_serializing_if = "is_false")]
    pub selective: bool,
    /// 副关键词逻辑:0=AND_ANY(默认), 1=NOT_ALL, 2=NOT_ANY, 3=AND_ALL
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub selective_logic: u8,
    /// 英文整词匹配(对 ASCII 字母/数字/下划线边界生效)
    #[serde(default, skip_serializing_if = "is_false")]
    pub match_whole_words: bool,
    /// 禁止被其他世界书条目输出递归触发
    #[serde(default, skip_serializing_if = "is_false")]
    pub exclude_recursion: bool,
    /// 本条目输出不参与触发后续递归条目
    #[serde(default, skip_serializing_if = "is_false")]
    pub prevent_recursion: bool,
    /// 仅在递归扫描阶段触发(第 0 轮历史消息扫描跳过)
    #[serde(default, skip_serializing_if = "is_false")]
    pub delay_until_recursion: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}
fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

/// 从条目 JSON(顶层优先,extensions 兜底)提取 ST 扩展匹配与递归标记
pub(crate) fn read_st_flags(v: &Value) -> WorldStFlags {
    let ext = v.get("extensions");
    let read_bool = |keys: &[&str]| -> bool {
        for k in keys {
            if let Some(b) = v.get(*k).and_then(|x| x.as_bool()) {
                return b;
            }
        }
        if let Some(e) = ext {
            for k in keys {
                if let Some(b) = e.get(*k).and_then(|x| x.as_bool()) {
                    return b;
                }
            }
        }
        false
    };
    let selective = read_bool(&["selective"]);
    let selective_logic = v
        .get("selectiveLogic")
        .or_else(|| v.get("selective_logic"))
        .or_else(|| ext.and_then(|e| e.get("selectiveLogic")))
        .or_else(|| ext.and_then(|e| e.get("selective_logic")))
        .and_then(|x| x.as_u64())
        .map(|n| n.min(3) as u8)
        .unwrap_or(0);
    let match_whole_words = read_bool(&["match_whole_words", "matchWholeWords"]);
    let exclude_recursion = read_bool(&["exclude_recursion", "excludeRecursion"]);
    let prevent_recursion = read_bool(&["prevent_recursion", "preventRecursion"]);
    let delay_until_recursion = read_bool(&["delay_until_recursion", "delayUntilRecursion"]);
    WorldStFlags {
        selective,
        selective_logic,
        match_whole_words,
        exclude_recursion,
        prevent_recursion,
        delay_until_recursion,
    }
}

/// 编译后正则:标准线性 regex 优先,前瞻/反向引用等特性回退 fancy_regex
pub(crate) enum CompiledRegex {
    Standard(regex::Regex),
    Fancy(fancy_regex::Regex),
}

impl CompiledRegex {
    pub(crate) fn is_match(&self, text: &str) -> bool {
        match self {
            CompiledRegex::Standard(re) => re.is_match(text),
            CompiledRegex::Fancy(re) => re.is_match(text).unwrap_or(false),
        }
    }
}

const REGEX_CACHE_CAP: usize = 4096;
type CompiledRegexCache = Mutex<HashMap<(String, bool), Option<Arc<CompiledRegex>>>>;

fn compiled_regex_cache() -> &'static CompiledRegexCache {
    static CACHE: OnceLock<CompiledRegexCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 拆分 JS 正则字面量 `/pattern/flags`;非 `/.../` 形式返回 `(raw, None)`
pub(crate) fn parse_js_regex_literal(raw: &str) -> (&str, Option<&str>) {
    let t = raw.trim();
    if t.len() >= 2 && t.starts_with('/') {
        let bytes = t.as_bytes();
        let mut i = bytes.len() - 1;
        while i > 0 {
            if bytes[i] == b'/' {
                let slashes = bytes[..i].iter().rev().take_while(|&&b| b == b'\\').count();
                if slashes % 2 == 0 {
                    let flags = &t[i + 1..];
                    if flags
                        .bytes()
                        .all(|b| matches!(b, b'g' | b'i' | b'm' | b's' | b'u' | b'y' | b'd' | b'v'))
                    {
                        return (&t[1..i], Some(flags));
                    }
                    break;
                }
            }
            i -= 1;
        }
    }
    (t, None)
}

/// 编译并缓存正则(兼容 JS `/pattern/flags` 与 `(?=...)` 前瞻回退)
pub(crate) fn compile_world_regex_cached(
    raw_pattern: &str,
    case_sensitive: bool,
) -> Option<Arc<CompiledRegex>> {
    let key = (raw_pattern.to_string(), case_sensitive);
    let cache = compiled_regex_cache();
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&key) {
            return hit.clone();
        }
    }
    let (pattern, js_flags) = parse_js_regex_literal(raw_pattern);
    if pattern.is_empty() {
        return None;
    }
    let (ci, multi_line, dot_nl) = match js_flags {
        Some(flags) => (
            flags.contains('i'),
            flags.contains('m'),
            flags.contains('s'),
        ),
        None => (!case_sensitive, false, false),
    };
    let compiled = regex::RegexBuilder::new(pattern)
        .case_insensitive(ci)
        .multi_line(multi_line)
        .dot_matches_new_line(dot_nl)
        .build()
        .ok()
        .map(CompiledRegex::Standard)
        .or_else(|| {
            // 回退 fancy-regex(支持 (?=...) / (?!...) / (?<=...) / 反向引用)
            let mut prefix = String::new();
            if ci {
                prefix.push('i');
            }
            if multi_line {
                prefix.push('m');
            }
            if dot_nl {
                prefix.push('s');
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
                .map(CompiledRegex::Fancy)
        })
        .map(Arc::new);
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= REGEX_CACHE_CAP {
            guard.clear();
        }
        guard.insert(key, compiled.clone());
    }
    compiled
}

fn is_ascii_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// 子串匹配(可选英文整词边界:仅当 needle 首/尾是 ASCII 词字符时约束对应边界)
fn contains_with_boundary(haystack: &str, needle: &str, whole_word: bool) -> bool {
    if !whole_word {
        return haystack.contains(needle);
    }
    if needle.is_empty() {
        return false;
    }
    let nb = needle.as_bytes();
    let check_left = is_ascii_word_byte(nb[0]);
    let check_right = is_ascii_word_byte(nb[nb.len() - 1]);
    if !check_left && !check_right {
        return haystack.contains(needle);
    }
    let hb = haystack.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let left_ok = !check_left || pos == 0 || !is_ascii_word_byte(hb[pos - 1]);
        let right_ok = !check_right || end >= hb.len() || !is_ascii_word_byte(hb[end]);
        if left_ok && right_ok {
            return true;
        }
        // 推进到下一个 UTF-8 字符边界
        let step = haystack[pos..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        start = pos + step;
    }
    false
}

/// 单个 key 在文本池中是否命中(支持独立 `/regex/flags` 字面量、use_regex、whole_word)
fn key_matches_pool(
    raw_key: &str,
    use_regex: bool,
    case_sensitive: bool,
    whole_word: bool,
    texts: &[String],
    lowered: Option<&[String]>,
) -> bool {
    let key = raw_key.trim();
    if key.is_empty() {
        return false;
    }
    // ST 语义:use_regex=true 或 key 本身是 /pattern/flags 字面量时走正则匹配
    let is_regex_lit = parse_js_regex_literal(key).1.is_some();
    if use_regex || is_regex_lit {
        return compile_world_regex_cached(key, case_sensitive)
            .is_some_and(|re| texts.iter().any(|t| re.is_match(t)));
    }
    if case_sensitive {
        texts
            .iter()
            .any(|t| contains_with_boundary(t, key, whole_word))
    } else {
        let lower_key = key.to_lowercase();
        match lowered {
            Some(pool) => pool
                .iter()
                .any(|t| contains_with_boundary(t, &lower_key, whole_word)),
            None => texts
                .iter()
                .any(|t| contains_with_boundary(&t.to_lowercase(), &lower_key, whole_word)),
        }
    }
}

/// 完整 ST 语义条目匹配判定(替代旧简单子串/纯 regex 实现,完全兼容既有单测):
/// - `use_regex && e.regex.is_some()` 时独立 regex 字段优先
/// - `!e.st.selective`:保持旧口径(`keys` 与 `keys_secondary` 并列 OR)
/// - `e.st.selective && !keys_secondary.is_empty()`:
///   主关键词须至少命中一个,且副关键词满足 `selective_logic`:
///   0=AND_ANY, 1=NOT_ALL, 2=NOT_ANY, 3=AND_ALL
pub(crate) fn entry_matches_texts_st(
    e: &WorldEntry,
    texts: &[String],
    lowered: Option<&[String]>,
) -> bool {
    if texts.is_empty() {
        return false;
    }
    // 独立 regex 字段(兼容旧结构):use_regex=true 且 regex 非空时直接判定
    if e.use_regex {
        if let Some(r) = e.regex.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return compile_world_regex_cached(r, e.case_sensitive)
                .is_some_and(|re| texts.iter().any(|t| re.is_match(t)));
        }
    }
    // 若未传入预构建小写池且大小写不敏感的非正则匹配需要多 key 复用,局部构建一次
    let owned_lowered: Option<Vec<String>> =
        if lowered.is_none() && !e.use_regex && !e.case_sensitive {
            let has_plain = e
                .keys
                .iter()
                .chain(e.keys_secondary.iter())
                .any(|k| !k.trim().is_empty() && parse_js_regex_literal(k).1.is_none());
            has_plain.then(|| texts.iter().map(|t| t.to_lowercase()).collect())
        } else {
            None
        };
    let lower_ref = lowered.or(owned_lowered.as_deref());
    let match_one = |k: &str| {
        key_matches_pool(
            k,
            e.use_regex,
            e.case_sensitive,
            e.st.match_whole_words,
            texts,
            lower_ref,
        )
    };

    let primary_keys: Vec<&str> = e
        .keys
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let secondary_keys: Vec<&str> = e
        .keys_secondary
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    if !e.st.selective || secondary_keys.is_empty() {
        // 未开 selective:兼容旧语义(主词与副词并列 OR);开启但无副词:只看主词
        if !e.st.selective {
            return primary_keys
                .iter()
                .chain(secondary_keys.iter())
                .any(|k| match_one(k));
        }
        return primary_keys.iter().any(|k| match_one(k));
    }

    // selective=true 且存在副关键词:主关键词必须先命中
    if !primary_keys.iter().any(|k| match_one(k)) {
        return false;
    }
    match e.st.selective_logic {
        1 => !secondary_keys.iter().all(|k| match_one(k)), // NOT_ALL
        2 => !secondary_keys.iter().any(|k| match_one(k)), // NOT_ANY
        3 => secondary_keys.iter().all(|k| match_one(k)),  // AND_ALL
        _ => secondary_keys.iter().any(|k| match_one(k)),  // 0: AND_ANY
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parsing::world_book::collect_entries;
    use serde_json::json;

    #[test]
    fn fancy_regex_lookahead_and_js_flags_work() {
        // 实卡 WuWa 前瞻正则形态
        let raw = json!({
            "entries": [{
                "uid": 1,
                "comment": "拉海洛美食",
                "keys": ["/^(?=.*(?:星炬学院|拉海洛))(?=.*(?:美食|吃的)).*$/s"],
                "use_regex": true,
                "constant": false,
                "content": "美食设定"
            }]
        });
        let entries = collect_entries(&raw);
        assert_eq!(entries.len(), 1);
        assert!(entry_matches_texts_st(
            &entries[0],
            &["我们在星炬学院附近\n找点好吃的美食吧".to_string()],
            None
        ));
        assert!(!entry_matches_texts_st(
            &entries[0],
            &["今天去了星炬学院上课".to_string()],
            None
        ));
    }

    #[test]
    fn selective_logic_all_four_modes() {
        let make = |logic: u8| {
            let raw = json!({
                "entries": [{
                    "uid": 1,
                    "keys": ["学院"],
                    "secondary_keys": ["食堂", "夜晚"],
                    "selective": true,
                    "selectiveLogic": logic,
                    "constant": false,
                    "content": "设定"
                }]
            });
            collect_entries(&raw).into_iter().next().unwrap()
        };
        // 0: AND_ANY
        let and_any = make(0);
        assert!(!entry_matches_texts_st(&and_any, &["学院".into()], None));
        assert!(entry_matches_texts_st(&and_any, &["学院食堂".into()], None));
        // 1: NOT_ALL
        let not_all = make(1);
        assert!(entry_matches_texts_st(&not_all, &["学院食堂".into()], None));
        assert!(!entry_matches_texts_st(
            &not_all,
            &["夜晚的学院食堂".into()],
            None
        ));
        // 2: NOT_ANY
        let not_any = make(2);
        assert!(entry_matches_texts_st(&not_any, &["学院广场".into()], None));
        assert!(!entry_matches_texts_st(
            &not_any,
            &["学院食堂".into()],
            None
        ));
        // 3: AND_ALL
        let and_all = make(3);
        assert!(!entry_matches_texts_st(
            &and_all,
            &["学院食堂".into()],
            None
        ));
        assert!(entry_matches_texts_st(
            &and_all,
            &["夜晚的学院食堂".into()],
            None
        ));
    }

    #[test]
    fn match_whole_words_respects_ascii_boundaries_and_keeps_cjk() {
        let raw = json!({
            "entries": [{
                "uid": 1,
                "keys": ["cat", "星炬"],
                "match_whole_words": true,
                "constant": false,
                "content": "设定"
            }]
        });
        let e = collect_entries(&raw).into_iter().next().unwrap();
        assert!(!entry_matches_texts_st(&e, &["category".into()], None));
        assert!(entry_matches_texts_st(&e, &["a cat sat".into()], None));
        assert!(entry_matches_texts_st(&e, &["来到星炬学院".into()], None));
    }
}
