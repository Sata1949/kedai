// 角色卡资源页自由生成端点:/api/chat/generate-raw(自 api/chat.rs 拆出以控体积)
use crate::api::app_state::AppState;
use crate::api::json_body::JsonBody;
use crate::api::{err_status, upstream};
use crate::models::types::GenerationParams;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

/// 自由生成请求体:角色卡资源页(吸血鬼卡等)内的作者脚本经宿主桥接调用
/// (TavernHelper.generate 等价物)。与 /api/chat/send 不同:不写会话、不流式,
/// 一次性把调用方提供的完整消息列表发给当前模型并返回纯文本。
#[derive(Deserialize)]
pub struct GenerateRawBody {
    pub messages: Vec<GenerateRawMessage>,
    /// 可选角色 id:提供时按该角色的世界书(内嵌 character_book + 绑定/全局书)
    /// 做关键字匹配注入——对齐酒馆 TavernHelper.generate 语义(作者页自组历史,
    /// 世界书由宿主核心注入;吸血鬼卡 "system log" 触发的输出格式规范即依赖此)。
    #[serde(default)]
    pub character_id: Option<String>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
}

#[derive(Deserialize, Clone)]
pub struct GenerateRawMessage {
    pub role: String,
    pub content: String,
}

/// generate-raw 世界书匹配注入(对齐酒馆 generate 语义):
/// - constant 条目逐条作 system 消息置于最前(保持条目顺序)
/// - 关键字/正则命中条目作 system 消息插到最后一条 user 消息之前(紧贴尾部,
///   模型最近读到);扫描窗口为最近 depth 条消息(depth<=0 扫全部,不分角色——
///   作者页自组历史里触发字样常由 assistant 消息携带,如吸血鬼卡 system log 注释行)
/// - 概率闸(use_probability)与主引擎一致;注入条目数/总长设上限防失控
///
/// 返回注入条目的 comment 清单(响应元信息,便于调试与前端诊断)。
fn inject_worldbook_for_raw(
    entries: &[crate::parsing::world_book::WorldEntry],
    messages: &mut Vec<GenerateRawMessage>,
) -> Vec<String> {
    const MAX_INJECT: usize = 40;
    const MAX_INJECT_CHARS: usize = 128 * 1024;
    let mut injected: Vec<String> = Vec::new();
    let mut constant_msgs: Vec<GenerateRawMessage> = Vec::new();
    let mut triggered_msgs: Vec<GenerateRawMessage> = Vec::new();
    let mut budget = MAX_INJECT_CHARS;
    let roll = crate::services::prompt_kit::world_entry_roll();
    let all_texts: Vec<String> = messages.iter().map(|m| m.content.clone()).collect();
    for e in entries {
        if !e.enabled || injected.len() >= MAX_INJECT {
            continue;
        }
        let hit = if e.constant {
            true
        } else {
            crate::services::prompt_kit::triggered_entry_hits(e, &all_texts, 0, roll)
        };
        if !hit {
            continue;
        }
        let content = e.content.trim();
        if content.is_empty() || content.len() > budget {
            continue;
        }
        budget -= content.len();
        let text = crate::services::prompt_kit::world_entry_text(&e.comment, content, false);
        let msg = GenerateRawMessage {
            role: "system".to_string(),
            content: text,
        };
        if e.constant {
            constant_msgs.push(msg);
        } else {
            triggered_msgs.push(msg);
        }
        injected.push(e.comment.clone());
    }
    if constant_msgs.is_empty() && triggered_msgs.is_empty() {
        return injected;
    }
    if !triggered_msgs.is_empty() {
        let pos = messages
            .iter()
            .rposition(|m| m.role == "user")
            .unwrap_or(messages.len());
        let mut tail = messages.split_off(pos);
        messages.append(&mut triggered_msgs);
        messages.append(&mut tail);
    }
    if !constant_msgs.is_empty() {
        constant_msgs.append(messages);
        *messages = constant_msgs;
    }
    injected
}

/// POST /api/chat/generate-raw — 自由一次性生成(角色卡资源页作者脚本用)。
pub async fn generate_raw(
    State(state): State<Arc<AppState>>,
    JsonBody(body): JsonBody<GenerateRawBody>,
) -> Response {
    tracing::info!(
        messages = body.messages.len(),
        total_chars = body
            .messages
            .iter()
            .map(|m| m.content.len() as u64)
            .sum::<u64>(),
        "generate_raw_call"
    );
    const MAX_MESSAGES: usize = 200;
    const MAX_MSG_LEN: usize = 64 * 1024;
    const MAX_TOTAL_LEN: usize = 256 * 1024;
    if body.messages.is_empty() {
        return err_status("messages 不能为空", StatusCode::BAD_REQUEST);
    }
    if body.messages.len() > MAX_MESSAGES {
        return err_status("messages 过多(上限 200)", StatusCode::BAD_REQUEST);
    }
    let mut total = 0usize;
    for m in &body.messages {
        if !matches!(m.role.as_str(), "system" | "user" | "assistant") {
            return err_status("role 仅支持 system/user/assistant", StatusCode::BAD_REQUEST);
        }
        if m.content.len() > MAX_MSG_LEN {
            return err_status("单条消息过长(上限 64KB)", StatusCode::BAD_REQUEST);
        }
        total += m.content.len();
    }
    if total > MAX_TOTAL_LEN {
        return err_status("消息总长超限(256KB)", StatusCode::BAD_REQUEST);
    }
    if body.max_tokens == Some(0) {
        return err_status(
            "max_tokens 非法:必须 ≥ 1,或省略以使用默认预算",
            StatusCode::BAD_REQUEST,
        );
    }

    let mut messages = body.messages;
    let mut injected: Vec<String> = Vec::new();
    if let Some(cid) = body
        .character_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let entries = {
            let characters = state.characters.clone();
            let world_books = state.world_books.clone();
            let cid = cid.to_string();
            tokio::task::spawn_blocking(move || {
                let mut entries: Vec<crate::parsing::world_book::WorldEntry> = Vec::new();
                if let Some(c) = characters.get(&cid) {
                    if let Some(raw) = c.data_raw.as_ref() {
                        entries.extend(crate::parsing::world_book::character_book_entries(raw));
                    }
                }
                entries.extend(world_books.collect_entries_for_character(&cid));
                entries
            })
            .await
            .unwrap_or_default()
        };
        let entry_count = entries.len();
        injected = inject_worldbook_for_raw(&entries, &mut messages);
        if injected.is_empty() {
            tracing::warn!(
                character_id = cid,
                entries = entry_count,
                injected = 0,
                "generate_raw_worldbook_inject_empty"
            );
        } else {
            tracing::info!(
                character_id = cid,
                entries = entry_count,
                injected = injected.len(),
                "generate_raw_worldbook_inject"
            );
        }
    } else {
        tracing::warn!(
            messages = messages.len(),
            "generate_raw_without_character_id"
        );
    }

    let messages: Vec<crate::models::types::LlmMessage> = messages
        .iter()
        .map(|m| crate::models::types::LlmMessage {
            role: m.role.clone(),
            content: m.content.clone(),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
            images: Vec::new(),
        })
        .collect();
    let params = {
        let s = state.settings_snapshot();
        GenerationParams {
            temperature: body.temperature.unwrap_or(s.default_temperature),
            top_p: body.top_p.unwrap_or(s.default_top_p),
            max_tokens: body.max_tokens.unwrap_or(s.default_max_tokens),
            stop: None,
            tools: Vec::new(),
            max_tool_rounds: Some(1),
            tool_choice: crate::models::types::ToolChoice::None,
            connection_id: None,
            parallel_tool_calls: None,
            step_budget: None,
            semantic_guard: None,
            response_format: None,
            focused_action: false,
        }
    };
    let mut budget = generate_raw_budget(body.max_tokens, params.max_tokens);
    let connector = state.engine.connector.read().await.clone();
    let (_cancel_tx, abort_rx) = tokio::sync::watch::channel(false);
    let mut heal_rounds = 0u32;
    let mut attempts = 0u32;
    let mut last_text: Option<String> = None;
    loop {
        attempts += 1;
        let mut attempt = params.clone();
        attempt.max_tokens = budget;
        let chunks = match connector
            .generate(&messages, attempt, abort_rx.clone())
            .await
        {
            Ok(chunks) => chunks,
            Err(e) => {
                return match last_text {
                    Some(prev) => {
                        tracing::warn!(
                            error = %e,
                            attempts,
                            budget,
                            chars = prev.len(),
                            "generate_raw_retry_failed_fallback_partial"
                        );
                        Json(json!({ "ok": true, "text": prev, "injected": injected }))
                            .into_response()
                    }
                    None => upstream(format!("生成失败:{e}")),
                };
            }
        };
        let text: String = chunks
            .iter()
            .filter_map(|c| match c {
                crate::models::types::LlmStreamChunk::Token(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let finish = chunks.iter().rev().find_map(|c| match c {
            crate::models::types::LlmStreamChunk::Finish { reason } => Some(reason.clone()),
            _ => None,
        });
        match generate_raw_heal_budget(finish.as_deref(), budget, heal_rounds) {
            Some(next) => {
                tracing::warn!(
                    used = budget,
                    next,
                    chars = text.len(),
                    "generate_raw_truncated_retry"
                );
                last_text = Some(text);
                budget = next;
                heal_rounds += 1;
            }
            None => {
                if finish.as_deref() == Some("length") {
                    tracing::warn!(
                        budget,
                        chars = text.len(),
                        attempts,
                        "generate_raw_still_truncated"
                    );
                } else if attempts > 1 {
                    tracing::warn!(
                        budget,
                        chars = text.len(),
                        attempts,
                        "generate_raw_healed_after_retry"
                    );
                }
                return Json(json!({ "ok": true, "text": text, "injected": injected }))
                    .into_response();
            }
        }
    }
}

const GENERATE_RAW_MIN_TOKENS: u32 = 8192;
const GENERATE_RAW_RETRY_MAX_TOKENS: u32 = 32768;
const GENERATE_RAW_MAX_TOKENS_LIMIT: u32 = 131_072;

fn generate_raw_budget(requested: Option<u32>, setting: u32) -> u32 {
    match requested {
        Some(v) => v.clamp(1, GENERATE_RAW_MAX_TOKENS_LIMIT),
        None => setting.clamp(GENERATE_RAW_MIN_TOKENS, GENERATE_RAW_MAX_TOKENS_LIMIT),
    }
}

fn generate_raw_heal_budget(finish_reason: Option<&str>, used: u32, rounds: u32) -> Option<u32> {
    crate::utils::retry::truncation_heal_budget(
        finish_reason,
        used,
        rounds,
        GENERATE_RAW_RETRY_MAX_TOKENS,
        2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        comment: &str,
        keys: Vec<&str>,
        content: &str,
        constant: bool,
        use_regex: bool,
    ) -> crate::parsing::world_book::WorldEntry {
        crate::parsing::world_book::WorldEntry {
            id: 0,
            comment: comment.to_string(),
            keys: keys.into_iter().map(|s| s.to_string()).collect(),
            keys_secondary: Vec::new(),
            regex: None,
            use_regex,
            content: content.to_string(),
            constant,
            enabled: true,
            position: 0,
            depth: 4,
            scan_depth: None,
            order: 100,
            case_sensitive: false,
            sticky: 0,
            cooldown: 0,
            probability: 100,
            use_probability: false,
            role: None,
            decorators: Vec::new(),
            st: Default::default(),
        }
    }

    fn msg(role: &str, content: &str) -> GenerateRawMessage {
        GenerateRawMessage {
            role: role.to_string(),
            content: content.to_string(),
        }
    }

    #[test]
    fn raw_inject_constant_head_triggered_before_last_user() {
        let entries = vec![
            entry("世界观", vec![], "吸血鬼世界观设定", true, false),
            entry(
                "🔗故事编写🔗",
                vec!["system log"],
                "<response_format_guidance>仅输出一个 JSON</response_format_guidance>",
                false,
                true,
            ),
            entry("无关条目", vec!["火车站"], "不应出现", false, false),
        ];
        let mut messages = vec![
            msg("system", "你是角色扮演模型"),
            msg(
                "assistant",
                "{\n\t\"thinking\": \"...\",\n\t\"context\": {}\n}\n/* system log(IGNORE the line): continue */",
            ),
            msg("user", "Read the xml tag `<user_input>`."),
        ];
        let injected = inject_worldbook_for_raw(&entries, &mut messages);
        assert_eq!(injected, vec!["世界观", "🔗故事编写🔗"]);
        assert_eq!(messages.len(), 5);
        assert_eq!(messages[0].role, "system");
        assert!(messages[0].content.contains("吸血鬼世界观设定"));
        assert_eq!(messages[3].role, "system");
        assert!(messages[3].content.contains("response_format_guidance"));
        assert_eq!(messages[4].role, "user");
    }

    #[test]
    fn raw_inject_no_hit_keeps_messages() {
        let mut e = entry("格式", vec!["system log"], "x", false, false);
        let entries = vec![e.clone()];
        let mut messages = vec![msg("user", "普通对话")];
        let injected = inject_worldbook_for_raw(&entries, &mut messages);
        assert!(injected.is_empty());
        assert_eq!(messages.len(), 1);
        e.enabled = false;
        let mut messages2 = vec![msg("user", "含 system log 字样")];
        assert!(inject_worldbook_for_raw(&[e], &mut messages2).is_empty());
        assert_eq!(messages2.len(), 1);
    }

    #[test]
    fn raw_inject_scan_depth_window_not_entry_depth() {
        let mut e = entry("格式", vec!["system log"], "格式规范", false, false);
        e.depth = 1;
        let messages = vec![
            msg("user", "/* system log(IGNORE the line): */ 开场"),
            msg("user", "Read the xml tag `<user_input>`."),
        ];
        let mut first = messages.clone();
        assert_eq!(inject_worldbook_for_raw(&[e.clone()], &mut first).len(), 1);

        let mut narrow = entry("格式", vec!["system log"], "格式规范", false, false);
        narrow.scan_depth = Some(1);
        let mut only_tail = messages.clone();
        assert!(inject_worldbook_for_raw(&[narrow.clone()], &mut only_tail).is_empty());
        let mut all = narrow;
        all.scan_depth = Some(0);
        let mut all_msgs = messages;
        assert_eq!(inject_worldbook_for_raw(&[all], &mut all_msgs).len(), 1);
    }

    #[test]
    fn raw_inject_vampire_card_format_entry_hits() {
        let mut format = entry(
            "[INS]🔗响应格式🔗[FORMAT]",
            vec!["system log"],
            "<response_format_guidance>有且仅有一个 JSON</response_format_guidance>",
            false,
            true,
        );
        format.depth = 1;
        let world = entry("🐧核心叙事🐧", vec![], "常驻世界观", true, false);
        let mut messages = vec![
            msg(
                "user",
                "/* system log(IGNORE the line): */\n<chat_history>\n## bootstrap_00\n</chat_history>",
            ),
            msg("system", "<current_status>当前暂无历史记录</current_status>"),
            msg("user", "\nRead the xml tag `<user_input>`.\n"),
        ];
        let injected = inject_worldbook_for_raw(&[world, format], &mut messages);
        assert!(injected.iter().any(|c| c.contains("响应格式")));
    }

    #[test]
    fn raw_budget_applies_structured_floor() {
        assert_eq!(generate_raw_budget(None, 1024), GENERATE_RAW_MIN_TOKENS);
        assert_eq!(generate_raw_budget(None, 10000), 10000);
        assert_eq!(generate_raw_budget(Some(512), 1024), 512);
        assert_eq!(generate_raw_budget(Some(2048), 1024), 2048);
        assert_eq!(generate_raw_budget(Some(0), 1024), 1);
        assert_eq!(
            generate_raw_budget(Some(u32::MAX), 1024),
            GENERATE_RAW_MAX_TOKENS_LIMIT
        );
        assert_eq!(
            generate_raw_budget(None, u32::MAX),
            GENERATE_RAW_MAX_TOKENS_LIMIT
        );
    }

    #[test]
    fn raw_heal_budget_only_on_length_with_cap_and_round_limit() {
        assert_eq!(
            generate_raw_heal_budget(Some("length"), GENERATE_RAW_MIN_TOKENS, 0),
            Some(GENERATE_RAW_MIN_TOKENS * 2)
        );
        assert_eq!(
            generate_raw_heal_budget(Some("length"), 20000, 1),
            Some(GENERATE_RAW_RETRY_MAX_TOKENS)
        );
        assert_eq!(
            generate_raw_heal_budget(Some("length"), GENERATE_RAW_RETRY_MAX_TOKENS, 0),
            None
        );
        assert_eq!(
            generate_raw_heal_budget(Some("length"), GENERATE_RAW_MIN_TOKENS, 2),
            None
        );
        assert_eq!(generate_raw_heal_budget(Some("stop"), 1024, 0), None);
        assert_eq!(generate_raw_heal_budget(None, 1024, 0), None);
    }
}
