// worldbook_update 工具(RPFLOW-2 核心件:剧情推演 → 世界书词条同步)。
//
// 由 deep/agent 角色扮演流程的归档步**按名单释放**(`tool_sets::ARCHIVE_TOOLS`),
// 不进正文默认工具列表(见 `tool_sets::META_TOOLS`,同 `run_flow` 先例)——
// 避免正文生成轮被诱导改写用户的世界书原文设定。
//
// 生效范围(按设置两档开关对当前角色求值):
//   - 角色档 `worldbook_sync_character_enabled`(默认开):**绑定到当前角色**的世界书 +
//     角色卡内嵌 character_book;
//   - 全局档 `worldbook_sync_global_enabled`(默认关):未绑定角色(character_id 为空)的世界书。
//   两档全关 → skipped(不写任何东西)。注意分区必须**按绑定过滤**:`enabled_for_character`
//   的注入语义是「绑定书 ∪ 全局书」,整份采用会让「全局档关闭」拦不住对全局书的写入
//   (可写面按来源分档,不能直接复用注入面的检索结果)。
//
// 蓝绿灯语义(用户拍板):蓝灯 = constant 常驻条目 = 原著设定,**不改写**(改为同书新建
// 绿灯条目);绿灯 = 关键词触发条目,可直接更新(默认追加「【更新】」段,mode=replace 整段替换)。
use crate::models::types::{ToolContext, ToolDefinition, WorldBookEntryView};
use crate::tools::agent_tools::ToolDeps;
use crate::tools::registry::ToolRegistry;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

/// 工具名(注册 / 风险级 / 归档名单三处引用同一常量,避免字符串漂移)
pub const TOOL_NAME: &str = "worldbook_update";

/// 追加模式(默认)的段落前缀:命中绿灯条目时在原文后追加 `\n\n【更新】{content}` 一段
const APPEND_MARKER: &str = "【更新】";

/// 生效范围(返回体 scope 字段;与两档开关一一对应)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Character,
    Global,
}

impl Scope {
    fn as_str(self) -> &'static str {
        match self {
            Scope::Character => "character",
            Scope::Global => "global",
        }
    }
}

/// 可写来源(生效范围内的一本书):独立世界书 或 角色卡内嵌 character_book
struct Source {
    scope: Scope,
    /// 独立世界书 id(内嵌卡书为 None)
    book_id: Option<String>,
    /// 独立世界书名称(`book` 参数按「id 或名称」匹配用;内嵌卡书为 None)
    book_name: Option<String>,
    /// 返回体 book 字段的可读标签
    label: String,
    /// 该书当前条目视图(匹配用;收集来源时一次读出,避免逐条目重复查库)
    views: Vec<WorldBookEntryView>,
}

impl Source {
    /// `book` 参数是否指向本书(仅独立世界书可按 id/名称寻址)
    fn matches_book_arg(&self, arg: &str) -> bool {
        self.book_id.as_deref() == Some(arg) || self.book_name.as_deref() == Some(arg)
    }
}

/// 注册 worldbook_update(按名单释放的元工具,见文件头)
pub fn register_worldbook_tool(registry: &ToolRegistry, deps: Arc<ToolDeps>) {
    registry.register(
        ToolDefinition {
            name: TOOL_NAME.into(),
            description: "把剧情推演导致的世界观/角色设定变化同步到世界书词条(归档专用)。\
                按 topic 在生效范围内查找条目:命中「绿灯」(非常驻)条目则更新其内容;\
                命中「蓝灯」(常驻)条目时不改写原文,改为在同书新建一条绿灯条目;\
                未命中时在首选世界书新建绿灯条目。"
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "topic": {
                        "type": "string",
                        "description": "主题/条目名(与条目 comment 求包含、与 keys 求交集,大小写不敏感)"
                    },
                    "content": { "type": "string", "description": "要写入的最新内容" },
                    "keywords": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "新条目的触发关键词(仅新建条目时使用;缺省用 [topic])"
                    },
                    "book": {
                        "type": "string",
                        "description": "首选世界书 id 或名称(仅新建条目时生效;必须在生效范围内)"
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["append", "replace"],
                        "description": "命中绿灯条目时的写法:append 追加「【更新】」段(默认),replace 整段替换"
                    }
                },
                "required": ["topic", "content"]
            }),
        },
        Arc::new(move |args: Value, ctx: ToolContext| {
            let deps = deps.clone();
            Box::pin(async move { Ok(run_update(&deps, &ctx, &args)) })
        }),
    );
}

/// 求值主体:返回结构化 JSON 字符串(错误用 `{"error": "..."}` 形状,与既有工具一致)
/// append 模式单条目的字符上限(防数百轮归档后条目无限膨胀撑爆上下文)
const MAX_WORLDBOOK_APPEND_CHARS: usize = 4000;

/// 安全拼接世界书 append 内容:处理空原文、去重相同增量,超出 max_chars 时裁剪最旧的【更新】段。
fn compose_append_content(old: &str, addition: &str, max_chars: usize) -> String {
    let old_t = old.trim();
    let add_t = addition.trim();
    if old_t.is_empty() {
        return clip_tail_chars(add_t, max_chars);
    }
    if old_t.contains(add_t) {
        return old_t.to_string();
    }
    let sep = format!("\n\n{APPEND_MARKER}");
    let merged = format!("{old_t}{sep}{add_t}");
    if merged.chars().count() <= max_chars {
        return merged;
    }
    // 优先逐条丢弃最旧的【更新】段,保留设定原文与最新更新
    let mut parts: Vec<&str> = merged.split(&sep).collect();
    while parts.len() > 2 && parts.join(&sep).chars().count() > max_chars {
        parts.remove(1);
    }
    let candidate = parts.join(&sep);
    if candidate.chars().count() <= max_chars {
        candidate
    } else {
        clip_tail_chars(&candidate, max_chars)
    }
}

fn clip_tail_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let tail: String = s.chars().skip(total - keep).collect();
    format!("…{tail}")
}

fn undo_meta(src: &Source, ctx: &ToolContext, old_content: Option<String>) -> Value {
    let (target_kind, target_id) = match src.book_id.as_deref() {
        Some(id) => ("world_book", id),
        None => ("character_book", ctx.character_id.as_str()),
    };
    let mut m = json!({ "target_kind": target_kind, "target_id": target_id });
    if let Some(old) = old_content {
        m["old_content"] = json!(old);
    }
    m
}

fn run_update(deps: &ToolDeps, ctx: &ToolContext, args: &Value) -> String {
    let topic = arg_str(args, "topic");
    if topic.is_empty() {
        return error_json("缺少 topic 参数(主题/条目名)");
    }
    let content = arg_str(args, "content");
    if content.is_empty() {
        return error_json("缺少 content 参数(要写入的最新内容)");
    }
    let keywords = arg_string_list(args, "keywords");
    let book_arg = {
        let b = arg_str(args, "book");
        (!b.is_empty()).then_some(b)
    };
    let mode = {
        let m = arg_str(args, "mode");
        if m.is_empty() {
            "append".to_string()
        } else {
            m
        }
    };
    if mode != "append" && mode != "replace" {
        return error_json("mode 只支持 append(默认)/ replace");
    }

    // ---- 两档开关求值(快照取自 ToolDeps,与既有工具同款) ----
    let settings = deps.settings_snapshot();
    let char_gate = settings.worldbook_sync_character_enabled;
    let global_gate = settings.worldbook_sync_global_enabled;
    if !char_gate && !global_gate {
        return json!({
            "action": "skipped",
            "reason": "角色档与全局档均已关闭(设置页「世界书词条同步」),未写入任何内容",
        })
        .to_string();
    }

    let sources = collect_sources(deps, ctx, char_gate, global_gate);
    // `book` 指定时先行校验:不在生效范围内直接报错(绝不静默落到别的书)
    let book_pin: Option<usize> = match book_arg.as_deref() {
        Some(arg) => match sources.iter().position(|s| s.matches_book_arg(arg)) {
            Some(i) => Some(i),
            None => {
                return error_json(&format!("未找到世界书「{arg}」(或它不在当前生效范围内)"));
            }
        },
        None => None,
    };
    if sources.is_empty() {
        return json!({ "action": "skipped", "reason": no_target_reason(char_gate, global_gate) })
            .to_string();
    }

    // ---- 匹配:在生效范围的全部条目里 `comment` 含 topic,或 `keys` 与 topic/keywords 有交集 ----
    // 取重合度最高的一条,并列取先出现的(来源按优先级、条目按 collect_entries 的稳定排序)。
    let topic_lower = topic.to_lowercase();
    let needles: HashSet<String> = std::iter::once(topic_lower.clone())
        .chain(keywords.iter().map(|k| k.to_lowercase()))
        .collect();
    let mut best: Option<(usize, i64, bool, String, i64)> = None;
    for (si, src) in sources.iter().enumerate() {
        for v in &src.views {
            let Some(score) = match_score(v, &topic_lower, &needles) else {
                continue;
            };
            if best.as_ref().is_none_or(|(_, _, _, _, s)| score > *s) {
                best = Some((si, v.id, v.constant, v.comment.clone(), score));
            }
        }
    }
    // 新建条目的关键词:显式 keywords 优先,缺省用 [topic]
    let new_keys = if keywords.is_empty() {
        vec![topic.clone()]
    } else {
        keywords.clone()
    };

    match best {
        // 绿灯(非常驻):直接更新内容,原子采集旧正文供 UndoService 落快照
        Some((si, uid, false, comment, _)) => {
            let src = &sources[si];
            let mut captured_old: Option<String> = None;
            let ok = if mode == "replace" {
                let c = content.clone();
                update_content(deps, src, ctx, uid, |old| {
                    captured_old = Some(old.to_string());
                    c.clone()
                })
            } else {
                let c = content.clone();
                update_content(deps, src, ctx, uid, |old| {
                    captured_old = Some(old.to_string());
                    compose_append_content(old, &c, MAX_WORLDBOOK_APPEND_CHARS)
                })
            };
            if !ok {
                return error_json("更新世界书条目失败(条目可能刚被改动,请重试)");
            }
            json!({
                "action": "updated",
                "book": src.label,
                "comment": comment,
                "entry_id": uid,
                "scope": src.scope.as_str(),
                "_undo": undo_meta(src, ctx, captured_old),
            })
            .to_string()
        }
        // 蓝灯(常驻 = 原著设定):不改写该条目,在同一本书新建绿灯条目
        Some((si, _, true, _, _)) => {
            let src = &sources[si];
            match create_in(deps, src, ctx, &topic, &new_keys, &content) {
                Some(entry_id) => json!({
                    "action": "created",
                    "book": src.label,
                    "comment": topic,
                    "entry_id": entry_id,
                    "scope": src.scope.as_str(),
                    "_undo": undo_meta(src, ctx, None),
                })
                .to_string(),
                None => error_json("命中常驻(蓝灯)条目,按规则未改写它;但新建绿灯条目失败,请重试"),
            }
        }
        // 未命中:在首选书新建绿灯条目
        None => {
            match create_in_preferred(deps, &sources, ctx, book_pin, &topic, &new_keys, &content) {
                Ok((si, entry_id)) => {
                    let src = &sources[si];
                    json!({
                        "action": "created",
                        "book": src.label,
                        "comment": topic,
                        "entry_id": entry_id,
                        "scope": src.scope.as_str(),
                        "_undo": undo_meta(src, ctx, None),
                    })
                    .to_string()
                }
                Err(e) => error_json(&e),
            }
        }
    }
}

/// 按两档开关收集生效范围内的可写来源,顺序 = 新建优先级(角色绑定书 → 卡内嵌书 → 全局书),
/// 也是匹配并列时的先出现顺序。
fn collect_sources(
    deps: &ToolDeps,
    ctx: &ToolContext,
    char_gate: bool,
    global_gate: bool,
) -> Vec<Source> {
    let svc = &deps.world_books;
    let cid = ctx.character_id.as_str();
    let mut bound: Vec<Source> = Vec::new();
    let mut global: Vec<Source> = Vec::new();
    for rec in svc.enabled_for_character(cid) {
        // 按绑定拆开再按闸门过滤:查询结果的语义是「绑定书 ∪ 全局书」,不能整份采用
        let scope = match rec.character_id.as_deref() {
            Some(c) if c == cid => {
                if !char_gate {
                    continue;
                }
                Scope::Character
            }
            None => {
                if !global_gate {
                    continue;
                }
                Scope::Global
            }
            // 防御:查询只应返回「绑定到本人 ∪ 全局」,其它角色的书不应出现
            Some(_) => continue,
        };
        let Some(views) = svc.entries(&rec.id) else {
            continue;
        };
        let src = Source {
            scope,
            book_id: Some(rec.id.clone()),
            book_name: Some(rec.name.clone()),
            label: rec.name.clone(),
            views,
        };
        if scope == Scope::Character {
            bound.push(src);
        } else {
            global.push(src);
        }
    }
    let mut sources = bound;
    if char_gate {
        if let Some(views) = svc.character_book_views(cid) {
            sources.push(Source {
                scope: Scope::Character,
                book_id: None,
                book_name: None,
                label: embedded_label(deps, cid),
                views,
            });
        }
    }
    sources.extend(global);
    sources
}

/// 内嵌卡书在返回体里的可读标签(取角色显示名;取不到退回通用名)
fn embedded_label(deps: &ToolDeps, character_id: &str) -> String {
    deps.characters
        .get(character_id)
        .map(|c| format!("{}·内嵌世界书", c.chara_name))
        .unwrap_or_else(|| "角色卡内嵌世界书".to_string())
}

/// 「没有可写目标」的 skipped 说明(按开关状态给可操作的原因)
fn no_target_reason(char_gate: bool, global_gate: bool) -> String {
    let mut reason = String::from("没有可写目标:");
    reason.push_str(if char_gate {
        "当前角色没有绑定世界书,也没有内嵌 character_book;"
    } else {
        "角色档已关闭;"
    });
    reason.push_str(if global_gate {
        "也没有全局世界书。"
    } else {
        "全局档已关闭。"
    });
    reason
}

/// 匹配得分(None = 不匹配;已禁用条目一律跳过,防止覆写用户手动关闭的词条)。
fn match_score(
    entry: &WorldBookEntryView,
    topic_lower: &str,
    needles: &HashSet<String>,
) -> Option<i64> {
    if !entry.enabled {
        return None;
    }
    let mut score = 0i64;
    if !entry.comment.is_empty() && entry.comment.to_lowercase().contains(topic_lower) {
        score += 1;
    }
    for k in &entry.keys {
        if needles.contains(&k.to_lowercase()) {
            score += 1;
        }
    }
    (score > 0).then_some(score)
}

/// 更新命中条目内容:独立书走 `update_entry_content`;内嵌卡书走
/// `update_character_book_entry_content`(均只改 content 键,其余字段原样保留)
fn update_content<F>(deps: &ToolDeps, src: &Source, ctx: &ToolContext, uid: i64, compose: F) -> bool
where
    F: FnOnce(&str) -> String,
{
    let svc = &deps.world_books;
    match src.book_id.as_deref() {
        Some(id) => svc.update_entry_content(id, uid, compose).is_some(),
        None => svc
            .update_character_book_entry_content(&ctx.character_id, uid, compose)
            .is_some(),
    }
}

/// 在指定来源新建绿灯条目,返回新条目 uid
fn create_in(
    deps: &ToolDeps,
    src: &Source,
    ctx: &ToolContext,
    comment: &str,
    keys: &[String],
    content: &str,
) -> Option<i64> {
    let svc = &deps.world_books;
    match src.book_id.as_deref() {
        Some(id) => svc.create_trigger_entry(id, comment, keys, content),
        None => svc.create_character_book_entry(&ctx.character_id, comment, keys, content),
    }
}

fn create_in_preferred(
    deps: &ToolDeps,
    sources: &[Source],
    ctx: &ToolContext,
    pin: Option<usize>,
    comment: &str,
    keys: &[String],
    content: &str,
) -> Result<(usize, i64), String> {
    let order: Vec<usize> = match pin {
        Some(idx) => vec![idx],
        None => (0..sources.len()).collect(),
    };
    let mut failed: Vec<String> = Vec::new();
    for idx in order {
        let src = &sources[idx];
        match create_in(deps, src, ctx, comment, keys, content) {
            Some(uid) => return Ok((idx, uid)),
            None => failed.push(src.label.clone()),
        }
    }
    Err(format!("写入失败:世界书 {} 均未写入成功", failed.join("/")))
}

/// 取字符串参数并 trim(缺失/非字符串 → 空串)
fn arg_str(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// 取字符串数组参数;容忍单个字符串(按逗号/顿号/换行拆)——模型偶尔不按数组给
fn arg_string_list(args: &Value, key: &str) -> Vec<String> {
    let Some(v) = args.get(key) else {
        return Vec::new();
    };
    let parts: Vec<String> = match v {
        Value::Array(arr) => arr
            .iter()
            .filter_map(|x| x.as_str())
            .map(|s| s.to_string())
            .collect(),
        Value::String(s) => s
            .split([',', '，', '、', '\n'])
            .map(|s| s.to_string())
            .collect(),
        _ => Vec::new(),
    };
    parts
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 错误结果:`{"error": "..."}` 形状(与既有工具一致)
fn error_json(msg: &str) -> String {
    json!({ "error": msg }).to_string()
}

#[cfg(test)]
#[path = "worldbook_tests.rs"]
mod tests;
