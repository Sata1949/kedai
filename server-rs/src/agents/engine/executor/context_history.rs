//! CTXZIP-1：归档成功后才允许折叠/裁剪；聊天与关闭开关的路径不经过这里。
use crate::agents::engine::messages::{
    trim_tool_history, ToolHistoryTrimOutcome, TOOL_ARGUMENTS_TRIMMED_PREFIX,
    TOOL_HISTORY_SUMMARY_PREFIX,
};
use crate::models::{db::Db, types::LlmMessage};
use crate::services::token_service::TokenService;
use crate::services::{task_change_service::hash_hex, task_context::archive_round};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const FOLDED_PREFIX: &str = "(与后续相同内容的工具结果重复,已折叠:";
const ARGUMENT_RECORD_MARKER: &str = ",\"_context_record_id\":\"";

fn is_placeholder(content: &str) -> bool {
    content.starts_with(TOOL_HISTORY_SUMMARY_PREFIX) || content.starts_with(FOLDED_PREFIX)
}

fn retained_record_id<'a>(content: &'a str, arguments: &'a str) -> Option<&'a str> {
    // 原文已经折叠或参数已回收时，坐标随该消息的占位保留，不能再用重复的 call_id 查库。
    content
        .strip_prefix(FOLDED_PREFIX)
        .and_then(|text| text.rsplit_once(" context_recall record="))
        .and_then(|(_, id)| id.strip_suffix(')'))
        .or_else(|| {
            arguments
                .strip_prefix(TOOL_ARGUMENTS_TRIMMED_PREFIX)
                .and_then(|text| text.rsplit_once(ARGUMENT_RECORD_MARKER))
                .and_then(|(_, id)| id.strip_suffix("\"}"))
        })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn trim(
    db: &Arc<Db>,
    task_id: &str,
    session_id: &str,
    round: usize,
    messages: &mut [LlmMessage],
    keep: usize,
    budget: u32,
    tokens: &mut TokenService,
    model: &str,
) -> ToolHistoryTrimOutcome {
    let mut ids: HashMap<usize, String> = HashMap::new();
    let mut call_positions = Vec::new();
    let mut eligible = HashSet::new();
    let mut protected = Vec::new();
    let round_count = messages
        .iter()
        .filter(|m| m.role == "assistant" && m.tool_calls.as_ref().is_some_and(|c| !c.is_empty()))
        .count();
    let mut ordinal = 0;
    let mut i = 0;
    while i < messages.len() {
        let assistant = &messages[i];
        let Some(calls) = assistant
            .tool_calls
            .as_ref()
            .filter(|c| assistant.role == "assistant" && !c.is_empty())
        else {
            i += 1;
            continue;
        };
        let end = i
            + 1
            + messages[i + 1..]
                .iter()
                .take_while(|m| m.role == "tool")
                .count();
        let tools = &messages[i + 1..end];
        // 只处理完整的 assistant/tool 轮；未返回的调用不得被归档成“空输出”。
        let complete = tools.len() == calls.len()
            && calls.iter().all(|call| {
                tools
                    .iter()
                    .any(|m| m.tool_call_id.as_deref() == Some(call.id.as_str()))
            });
        // 已整轮摘要的历史不会再被 trim 改写，也没有原文可归档；不要让历史轮数增长为
        // 每轮成百上千次空事务。折叠引用不走此捷径，后续摘要仍需要保留原始记录 id。
        if complete
            && tools
                .iter()
                .all(|m| m.content.starts_with(TOOL_HISTORY_SUMMARY_PREFIX))
        {
            ordinal += 1;
            i = end;
            continue;
        }
        let mut archived = false;
        if complete {
            let mut record_indices = Vec::new();
            let records: Vec<_> = tools
                .iter()
                .enumerate()
                .filter_map(|(offset, msg)| {
                    let call_index = calls
                        .iter()
                        .position(|call| msg.tool_call_id.as_deref() == Some(call.id.as_str()))?;
                    let call = &calls[call_index];
                    let index = i + 1 + offset;
                    call_positions.push((index, i, call_index));
                    if is_placeholder(&msg.content)
                        || call.arguments.starts_with(TOOL_ARGUMENTS_TRIMMED_PREFIX)
                    {
                        if let Some(id) = retained_record_id(&msg.content, &call.arguments) {
                            ids.insert(index, id.to_owned());
                        }
                        return None;
                    }
                    record_indices.push(index);
                    Some((
                        call.name.clone(),
                        call.id.clone(),
                        call.arguments.clone(),
                        msg.content.clone(),
                    ))
                })
                .collect();
            // phase/step_index 不由会话文本猜测；本接入点没有步骤元数据，使用 schema 的空值。
            let loop_round = round.saturating_sub(round_count).saturating_add(ordinal);
            match archive_round(db, task_id, session_id, "", None, loop_round, &records) {
                Ok(archived_ids) => {
                    // Vec 与 records 同序，一条 tool 消息绑定一个坐标；跨轮重复/空 id 不会覆盖。
                    ids.extend(record_indices.into_iter().zip(archived_ids));
                    // 开关可能在旧参数已回收后才打开：没有原文归档的结果也不能继续卸载。
                    archived = tools.iter().enumerate().all(|(offset, m)| {
                        is_placeholder(&m.content) || ids.contains_key(&(i + 1 + offset))
                    });
                    if archived {
                        eligible.extend(i + 1..end);
                    }
                }
                Err(error) => tracing::warn!(task_id, session_id, loop_round, %error,
                    "任务上下文归档失败，保留本轮参数与结果原文"),
            }
        }
        if !archived {
            // 旧 trim 不感知数据库结果；保存失败轮的整条消息，裁剪后恢复参数/思考/结果。
            // 不修改纯函数的算法与配对契约，成功轮仍可正常压缩。
            protected.extend((i..end).map(|index| (index, messages[index].clone())));
        }
        ordinal += 1;
        i = end;
    }

    // 逆序扫描确保相同正文只保留最新一份；占位本身不参与哈希，重复调用不会折叠引用。
    let mut seen = HashSet::new();
    for index in (0..messages.len()).rev() {
        let msg = &mut messages[index];
        if !eligible.contains(&index) || is_placeholder(&msg.content) {
            continue;
        }
        if !seen.insert(hash_hex(msg.content.as_bytes())) {
            let id = &ids[&index];
            let chars = msg.content.chars().count();
            msg.content =
                format!("{FOLDED_PREFIX}原 {chars} 字符;可回读 context_recall record={id})");
        }
    }
    let mut outcome = trim_tool_history(messages, keep, budget, tokens, model);
    for (index, original) in protected {
        messages[index] = original;
    }
    for (index, msg) in messages.iter_mut().enumerate().filter(|(index, m)| {
        eligible.contains(index)
            && m.role == "tool"
            && m.content.starts_with(TOOL_HISTORY_SUMMARY_PREFIX)
    }) {
        if let Some(id) = ids.get(&index) {
            let marker = format!(" [可回读:context_recall record={id}]");
            if !msg.content.ends_with(&marker) {
                msg.content.push_str(&marker);
            }
        }
    }
    for (index, assistant_index, call_index) in call_positions {
        if !eligible.contains(&index) || is_placeholder(&messages[index].content) {
            continue;
        }
        let Some(call) = messages[assistant_index]
            .tool_calls
            .as_mut()
            .and_then(|calls| calls.get_mut(call_index))
        else {
            continue;
        };
        let arguments = &mut call.arguments;
        if arguments.starts_with(TOOL_ARGUMENTS_TRIMMED_PREFIX)
            && !arguments.contains(ARGUMENT_RECORD_MARKER)
        {
            let id = &ids[&index];
            // 保底轮可能只回收参数、尚未摘要结果；把坐标带进合法 JSON 占位，供下次按位置恢复。
            arguments.pop();
            arguments.push_str(&format!("{ARGUMENT_RECORD_MARKER}{id}\"}}"));
        }
    }
    // 坐标会增加 token，失败轮恢复后也可能超预算；日志必须报告最终实际消息的成本。
    outcome.total_tokens = tokens.count_message_tokens(messages, model);
    outcome.converged = budget == 0 || outcome.total_tokens <= budget as i64;
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::engine::executor::generation::trim_round_history;
    use crate::api::app_state::AppState;
    use crate::models::types::ToolCallArgs;
    use crate::services::task_context::{list_packs, read_pack};
    use crate::utils::test_support::TempDataDir;

    fn setup() -> (TempDataDir, Arc<AppState>) {
        let guard = TempDataDir::new("ctxzip-history");
        let mut cfg = crate::config::test_config();
        cfg.data_dir = guard.join("data");
        cfg.images_dir = guard.join("images");
        cfg.imports_dir = guard.join("imports");
        cfg.task_scratch_dir = guard.join("scratch");
        cfg.log_dir = guard.join("logs");
        let app = AppState::new(cfg).unwrap();
        app.db
            .write()
            .execute(
                "INSERT INTO tasks (id,title,created_at,updated_at) VALUES ('a','测试','c','u')",
                [],
            )
            .unwrap();
        {
            let mut s = app.settings.lock().unwrap();
            s.task_context_offload_enabled = true;
            s.tool_history_keep_rounds = 16;
            s.tool_history_budget_tokens = 0;
        }
        (guard, app)
    }

    fn add_round(messages: &mut Vec<LlmMessage>, records: &[(&str, &str)]) {
        let mut assistant = LlmMessage::plain("assistant", "继续核对");
        assistant.reasoning_content = Some("本轮思考".into());
        assistant.tool_calls = Some(
            records
                .iter()
                .map(|(id, _)| ToolCallArgs {
                    id: (*id).into(),
                    name: "bash".into(),
                    arguments: "{\"command\":\"echo 归档\"}".into(),
                })
                .collect(),
        );
        messages.push(assistant);
        for (id, result) in records {
            let mut msg = LlmMessage::plain("tool", result);
            msg.tool_call_id = Some((*id).into());
            messages.push(msg);
        }
    }

    fn bytes(messages: &[LlmMessage]) -> Vec<u8> {
        serde_json::to_vec(messages).unwrap()
    }

    #[tokio::test]
    async fn duplicate_call_ids_across_rounds_get_their_own_recall_coordinates() {
        for call_id in ["call_0", ""] {
            let (_guard, app) = setup();
            app.settings.lock().unwrap().tool_history_keep_rounds = 1;
            let mut messages = vec![LlmMessage::plain("system", "系统")];
            add_round(&mut messages, &[(call_id, "第 1 轮独有正文")]);
            add_round(&mut messages, &[(call_id, "第 2 轮独有正文")]);
            trim_round_history(&app.engine, "task:a", 2, &mut messages);
            assert!(messages[2].content.starts_with(TOOL_HISTORY_SUMMARY_PREFIX));
            // keep_rounds=1 会保留最新轮；再推进一轮，让前两轮都成为可回读摘要。
            add_round(&mut messages, &[("call_1", "最新轮正文")]);
            trim_round_history(&app.engine, "task:a", 3, &mut messages);
            let mut ids = Vec::new();
            for (index, expected) in [(2, "第 1 轮独有正文"), (4, "第 2 轮独有正文")] {
                let summary = &messages[index].content;
                assert!(summary.starts_with(TOOL_HISTORY_SUMMARY_PREFIX));
                let id = summary
                    .rsplit_once(" [可回读:context_recall record=")
                    .expect("每个摘要都应带回读坐标")
                    .1
                    .strip_suffix(']')
                    .unwrap();
                let args = serde_json::json!({"action":"read", "record_id":id}).to_string();
                let page = app
                    .tool_registry
                    .execute(
                        "context_recall",
                        &args,
                        crate::models::types::ToolContext {
                            session_id: "task:a".into(),
                            character_id: String::new(),
                            agent_depth: 0,
                            scope: None,
                            budget: None,
                        },
                    )
                    .await
                    .unwrap();
                let page: serde_json::Value = serde_json::from_str(&page).unwrap();
                let payload: serde_json::Value =
                    serde_json::from_str(page["content"].as_str().unwrap()).unwrap();
                assert_eq!(
                    payload["result"], expected,
                    "消息下标 {index} 的坐标指错轮次"
                );
                ids.push(id.to_owned());
            }
            assert_ne!(ids[0], ids[1]);
            assert_eq!(list_packs(&app.db, "a", None, 20).unwrap().len(), 3);
        }
    }

    #[test]
    fn duplicate_results_keep_latest_across_and_within_rounds_idempotently() {
        let (_guard, app) = setup();
        let mut messages = vec![LlmMessage::plain("system", "系统")];
        add_round(&mut messages, &[("one", "相同正文"), ("two", "不同正文")]);
        add_round(
            &mut messages,
            &[("three", "相同正文"), ("four", "相同正文")],
        );
        let calls = messages
            .iter()
            .filter_map(|m| m.tool_calls.clone())
            .collect::<Vec<_>>();
        trim_round_history(&app.engine, "task:a:main:3:sub:x", 2, &mut messages);
        assert!(messages[2]
            .content
            .starts_with("(与后续相同内容的工具结果重复,已折叠:"));
        assert!(messages[5]
            .content
            .contains("可回读 context_recall record="));
        assert_eq!(messages[6].content, "相同正文");
        assert_eq!(messages[3].content, "不同正文");
        assert_eq!(messages[2].tool_call_id.as_deref(), Some("one"));
        assert_eq!(
            serde_json::to_value(
                messages
                    .iter()
                    .filter_map(|m| m.tool_calls.clone())
                    .collect::<Vec<_>>()
            )
            .unwrap(),
            serde_json::to_value(calls).unwrap()
        );
        let once = bytes(&messages);
        trim_round_history(&app.engine, "task:a:main:3:sub:x", 2, &mut messages);
        assert_eq!(bytes(&messages), once);
        assert_eq!(list_packs(&app.db, "a", None, 20).unwrap().len(), 4);
    }

    #[test]
    fn disabled_switch_never_trims_or_writes_to_preserve_cache_prefix() {
        let (_guard, app) = setup();
        app.settings.lock().unwrap().task_context_offload_enabled = false;
        let mut messages = vec![LlmMessage::plain("system", "系统")];
        for id in ["one", "two", "three"] {
            add_round(&mut messages, &[(id, "相同正文")]);
        }
        let original = bytes(&messages);
        trim_round_history(&app.engine, "task:a", 3, &mut messages);
        assert_eq!(bytes(&messages), original);
        assert!(list_packs(&app.db, "a", None, 20).unwrap().is_empty());
        // CACHE-TRIM-1 + CTXZIP-1 融合：关闭卸载开关时即便是严格 keep_rounds/budget
        // 也不得原地改写历史中段，确保模型 prompt 缓存前缀稳定且不写库。
        {
            let mut s = app.settings.lock().unwrap();
            s.tool_history_keep_rounds = 1;
            s.tool_history_budget_tokens = 1;
        }
        trim_round_history(&app.engine, "task:a", 3, &mut messages);
        assert_eq!(bytes(&messages), original);
        assert!(list_packs(&app.db, "a", None, 20).unwrap().is_empty());
    }

    #[test]
    fn chat_session_never_trims_or_archives_even_when_switch_enabled() {
        let (_guard, app) = setup();
        app.settings.lock().unwrap().tool_history_keep_rounds = 1;
        let mut messages = vec![LlmMessage::plain("system", "系统")];
        for id in ["one", "two", "three"] {
            add_round(&mut messages, &[(id, "相同正文")]);
        }
        let original = bytes(&messages);
        trim_round_history(&app.engine, "chat-session", 3, &mut messages);
        assert_eq!(bytes(&messages), original);
        assert!(list_packs(&app.db, "a", None, 20).unwrap().is_empty());
    }

    #[test]
    fn trimmed_and_previously_folded_results_keep_valid_recall_coordinates() {
        let (_guard, app) = setup();
        let mut messages = vec![LlmMessage::plain("system", "系统")];
        for id in ["one", "two"] {
            add_round(&mut messages, &[(id, "原始长证据")]);
        }
        trim_round_history(&app.engine, "task:a", 2, &mut messages);
        app.settings.lock().unwrap().tool_history_keep_rounds = 1;
        trim_round_history(&app.engine, "task:a", 2, &mut messages);
        let rows = list_packs(&app.db, "a", None, 20).unwrap();
        assert!(messages[2].content.starts_with("(较早工具结果已省略:"));
        assert!(messages[2]
            .content
            .ends_with(&format!(" [可回读:context_recall record={}]", rows[0].id)));
        let payload = read_pack(&app.db, "a", &rows[0].id, 0, 1000).unwrap();
        assert!(payload.content.contains("原始长证据"));
        assert!(payload.content.contains("arguments"));
        let once = bytes(&messages);
        trim_round_history(&app.engine, "task:a", 2, &mut messages);
        assert_eq!(bytes(&messages), once);
        assert_eq!(list_packs(&app.db, "a", None, 20).unwrap().len(), 2);
    }

    #[test]
    fn failed_archive_preserves_result_arguments_and_reasoning_even_under_trim_pressure() {
        let (_guard, app) = setup();
        app.settings.lock().unwrap().tool_history_keep_rounds = 1;
        app.settings.lock().unwrap().tool_history_budget_tokens = 1;
        let mut messages = vec![LlmMessage::plain("system", "系统")];
        for id in ["one", "two"] {
            add_round(&mut messages, &[(id, "不可丢失证据")]);
        }
        let original = bytes(&messages);
        trim_round_history(&app.engine, "task:missing", 2, &mut messages);
        assert_eq!(
            bytes(&messages),
            original,
            "写库失败的轮不得被旧裁剪继续卸载"
        );
        assert!(!messages.iter().any(|m| m.content.contains("可回读")));
        assert!(list_packs(&app.db, "a", None, 20).unwrap().is_empty());
    }

    #[test]
    fn a_failed_round_stays_intact_while_other_rounds_are_archived_and_trimmed() {
        let (_guard, app) = setup();
        app.settings.lock().unwrap().tool_history_keep_rounds = 1;
        app.db.write().execute_batch(
            "CREATE TRIGGER reject_context BEFORE INSERT ON task_context_packs WHEN NEW.call_id='bad'
             BEGIN SELECT RAISE(ABORT,'本轮写入失败'); END;"
        ).unwrap();
        let mut messages = vec![LlmMessage::plain("system", "系统")];
        for id in ["one", "bad", "three"] {
            add_round(&mut messages, &[(id, "同一证据")]);
        }
        let failed = bytes(&messages[3..5]);
        trim_round_history(&app.engine, "task:a", 3, &mut messages);
        assert_eq!(bytes(&messages[3..5]), failed);
        assert!(!messages[4].content.contains("可回读"));
        assert!(messages[2].content.starts_with(TOOL_HISTORY_SUMMARY_PREFIX));
        assert!(messages[2]
            .content
            .contains("可回读:context_recall record="));
        assert_eq!(messages[6].content, "同一证据");
        assert_eq!(list_packs(&app.db, "a", None, 20).unwrap().len(), 2);
    }

    #[test]
    fn reclaimed_arguments_are_not_rearchived_and_later_summary_still_has_coordinates() {
        let (_guard, app) = setup();
        {
            let mut settings = app.settings.lock().unwrap();
            settings.tool_history_keep_rounds = 1;
            settings.tool_history_budget_tokens = 100;
        }
        let mut messages = vec![LlmMessage::plain("system", "系统")];
        add_round(&mut messages, &[("call_0", "较早结果")]);
        add_round(&mut messages, &[("call_0", "次轮原文")]);
        let arguments =
            serde_json::json!({"command":"echo 参数", "content":"很长的参数😀".repeat(3000)})
                .to_string();
        messages[3].tool_calls.as_mut().unwrap()[0].arguments = arguments.clone();
        trim_round_history(&app.engine, "task:a", 2, &mut messages);
        assert!(messages[3].tool_calls.as_ref().unwrap()[0]
            .arguments
            .starts_with(TOOL_ARGUMENTS_TRIMMED_PREFIX));
        add_round(&mut messages, &[("call_0", "最新结果")]);
        app.settings.lock().unwrap().tool_history_budget_tokens = 0;
        trim_round_history(&app.engine, "task:a", 3, &mut messages);
        let packs = list_packs(&app.db, "a", None, 20).unwrap();
        assert_eq!(packs.len(), 3);
        assert!(messages[4]
            .content
            .ends_with(&format!(" [可回读:context_recall record={}]", packs[1].id)));
        let page = read_pack(&app.db, "a", &packs[1].id, 0, usize::MAX).unwrap();
        let original: serde_json::Value = serde_json::from_str(&page.content).unwrap();
        assert_eq!(original["arguments"], arguments);
        assert_eq!(original["result"], "次轮原文");
    }
}
