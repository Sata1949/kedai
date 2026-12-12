//! 字段级三态测试:合法值生效 / 非法值按 Reject 策略返回字段名 / 缺省不覆盖。
//!
//! 这里直接调用纯函数 `apply`,不经过 HTTP 与磁盘:验证的是补丁语义本身;
//! 「整批不落库」的事务边界仍由 `settings_connector` 集成测试覆盖。
use serde_json::{json, Value};

use super::{apply, PatchError};
use crate::config::test_config;
use crate::services::settings_service::{AppMode, RuntimeSettings};

fn settings() -> RuntimeSettings {
    RuntimeSettings::from_config(&test_config())
}

fn body(value: Value) -> super::super::UpdateSettingsBody {
    serde_json::from_value(value).expect("测试 patch 应能反序列化")
}

fn snapshot(s: &RuntimeSettings) -> Value {
    serde_json::to_value(s).expect("设置应可序列化")
}

fn apply_err(patch: Value, mode: AppMode) -> PatchError {
    let mut s = settings();
    apply(&mut s, &body(patch), mode).expect_err("该字段应被判为非法")
}

#[test]
fn roleplay_patch_writes_flat_fields() {
    let mut s = settings();
    let out = apply(
        &mut s,
        &body(json!({
            "default_temperature": 0.5,
            "max_tool_rounds": 7,
            "memory_inject_limit": 0,
            "undo_enabled": false,
        })),
        AppMode::Roleplay,
    )
    .expect("合法 patch 应通过");

    assert!(out.cleared_key_ids.is_empty());
    assert_eq!(s.default_temperature, 0.5);
    assert_eq!(s.max_tool_rounds, 7);
    assert_eq!(s.memory_inject_limit, 0);
    assert!(!s.undo_enabled);
    // roleplay 写入不得在 task 覆盖层留下影子值
    assert!(s.task.default_temperature.is_none());
    assert!(s.task.max_context_tokens.is_none());
    assert!(s.task.task_tool_policy.is_none());
}

#[test]
fn task_patch_writes_overlay_and_keeps_flat_values() {
    let mut s = settings();
    let flat_temperature = s.default_temperature;
    let flat_prompt = s.agent_system_prompt.0.clone();
    let flat_policy = s.task_tool_policy.clone();

    apply(
        &mut s,
        &body(json!({
            "default_temperature": 0.4,
            "agent_system_prompt": "任务专用提示词",
            "task_tool_policy": "allowlist",
            "exec_enabled": true,
        })),
        AppMode::Task,
    )
    .expect("合法 patch 应通过");

    assert_eq!(s.task.default_temperature, Some(0.4));
    assert_eq!(s.default_temperature, flat_temperature);
    assert_eq!(
        s.task
            .agent_system_prompt
            .as_ref()
            .map(|value| value.0.as_str()),
        Some("任务专用提示词")
    );
    assert_eq!(s.agent_system_prompt.0, flat_prompt);
    assert_eq!(s.task.task_tool_policy.as_deref(), Some("allowlist"));
    assert_eq!(s.task_tool_policy, flat_policy);
    // 全局能力开关即使从 task 模式写也直写扁平(不是覆盖层)
    assert!(s.exec_enabled);
}

#[test]
fn invalid_values_are_rejected_with_field_name() {
    let cases = [
        (json!({ "default_temperature": 2.5 }), "default_temperature"),
        (json!({ "default_top_p": -0.1 }), "default_top_p"),
        (json!({ "max_context_tokens": 1024 }), "max_context_tokens"),
        (json!({ "mvu_vars_position": "top" }), "mvu_vars_position"),
        (json!({ "preset_tail_role": "system" }), "preset_tail_role"),
        (
            json!({ "reflect_advice_role": "system" }),
            "reflect_advice_role",
        ),
        (json!({ "max_tool_rounds": 0 }), "max_tool_rounds"),
        (
            json!({ "authorization_mode": "open" }),
            "authorization_mode",
        ),
        (
            json!({ "session_budget_action": "ignore" }),
            "session_budget_action",
        ),
        (json!({ "embedding_dim": 15 }), "embedding_dim"),
        // C-2B 收口的 6 个「静默忽略」字段:现在必须是 400 + 点名字段
        (json!({ "compaction_mode": "always" }), "compaction_mode"),
        (
            json!({ "compaction_keep_recent": 1 }),
            "compaction_keep_recent",
        ),
        (
            json!({ "compaction_snip_bytes": 1_048_577 }),
            "compaction_snip_bytes",
        ),
        (json!({ "memory_inject_limit": 51 }), "memory_inject_limit"),
        (
            json!({ "memory_inject_char_budget": 20_001 }),
            "memory_inject_char_budget",
        ),
        (
            json!({ "memory_max_entries": 10_001 }),
            "memory_max_entries",
        ),
        (
            json!({ "task_idle_timeout_secs": 1 }),
            "task_idle_timeout_secs",
        ),
        // 团队预算设置页下限 600s(2026-10-26);低于下限的有限值一律 400
        (
            json!({ "task_team_budget_secs": 599 }),
            "task_team_budget_secs",
        ),
    ];

    for (patch, field) in cases {
        let err = apply_err(patch, AppMode::Roleplay);
        assert_eq!(err.field, field, "错误必须点名具体字段");
        assert!(
            err.message.contains(field),
            "用户文案应包含字段名:{field} -> {}",
            err.message
        );
    }
}

/// 团队总预算(2026-10-26):设置页口径 `600..=1200`,超过 1200 归一为 `0`(不限)。
/// 「想设更久」的产品语义就是「别限时」,因此 >1200 不报错而是落到不限。
#[test]
fn team_budget_above_max_means_unlimited() {
    for (input, expected) in [
        (0_u32, 0_u32),
        (600, 600),
        (900, 900),
        (1200, 1200),
        (1201, 0),
        (86_400, 0),
    ] {
        let mut s = settings();
        s.task_team_budget_secs = 1200;
        apply(
            &mut s,
            &body(json!({ "task_team_budget_secs": input })),
            AppMode::Roleplay,
        )
        .expect("0 / 600..=1200 / >1200 都应通过归一");
        assert_eq!(s.task_team_budget_secs, expected, "输入 {input}");
    }
}

#[test]
fn empty_patch_leaves_settings_untouched() {
    for mode in [AppMode::Roleplay, AppMode::Task] {
        let mut s = settings();
        let before = snapshot(&s);
        let out = apply(&mut s, &body(json!({})), mode).expect("空 patch 应通过");
        assert!(out.cleared_key_ids.is_empty());
        assert_eq!(snapshot(&s), before, "缺省字段不得覆盖既有值");
    }
}

#[test]
fn connection_patch_collects_explicit_clear_ids() {
    let mut s = settings();
    let first = s.connections[0].clone();
    let mut second = first.clone();
    second.id = "second".to_string();
    second.name = "第二套".to_string();
    second.api_key = "old-second".to_string();
    s.connections.push(second);

    let out = apply(
        &mut s,
        &body(json!({
            "connections": [
                { "id": first.id, "clear_api_key": true },
                { "id": "second", "api_key": "new-second" }
            ]
        })),
        AppMode::Roleplay,
    )
    .expect("合法连接数组应通过");

    assert_eq!(out.cleared_key_ids, vec![first.id.clone()]);
    let saved_first = s
        .connections
        .iter()
        .find(|p| p.id == first.id)
        .expect("第一套连接仍在");
    assert!(saved_first.api_key.is_empty(), "显式清空应生效");
    let saved_second = s
        .connections
        .iter()
        .find(|p| p.id == "second")
        .expect("第二套连接仍在");
    assert_eq!(saved_second.api_key, "new-second");
}

#[test]
fn task_default_connection_must_exist_and_be_enabled() {
    let mut s = settings();
    let missing = apply(
        &mut s,
        &body(json!({ "task_default_connection_id": "does-not-exist" })),
        AppMode::Task,
    )
    .expect_err("不存在的连接应被拒绝");
    assert_eq!(missing.field, "task_default_connection_id");

    let id = s.connections[0].id.clone();
    s.connections[0].enabled = false;
    let disabled = apply(
        &mut s,
        &body(json!({ "task_default_connection_id": id })),
        AppMode::Task,
    )
    .expect_err("已停用的连接应被拒绝");
    assert_eq!(disabled.field, "task_default_connection_id");
}

/// RTSPLIT-R2 档二:已从 ModeSettings 移除的 21 个字段在 task 模式下必须直写扁平，
/// 不得在 s.task 制造静默死写；`max_context_tokens` 仍被任务侧消费，保持覆盖语义。
#[test]
fn rtsplit_r2_task_patch_writes_zero_consumption_fields_flat() {
    let mut s = settings();
    let flat_ctx_before = s.max_context_tokens;

    apply(
        &mut s,
        &body(json!({
            "mvu_vars_position": "user_tail",
            "reflect_prompt": "DIRECT-REFLECT",
            "preset_tail_prompt": "DIRECT-TAIL",
            "preset_tail_role": "assistant",
            "reflect_advice_prompt": "DIRECT-ADVICE",
            "reflect_advice_role": "assistant",
            "max_tool_rounds": 15,
            "render_html": true,
            "compaction_mode": "manual",
            "compaction_threshold": 0.7,
            "compaction_keep_recent": 8,
            "compaction_snip_bytes": 4096,
            "llm_request_log": true,
            "memory_distill_enabled": true,
            "memory_inject_limit": 12,
            "memory_inject_char_budget": 3500,
            "memory_max_entries": 350,
            "worldbook_sync_character_enabled": false,
            "worldbook_sync_global_enabled": true,
            "skill_progressive_disclosure": false
        })),
        AppMode::Task,
    )
    .expect("合法 patch 应通过");

    assert_eq!(s.mvu_vars_position, "user_tail");
    assert_eq!(s.reflect_prompt, "DIRECT-REFLECT");
    assert_eq!(s.preset_tail_prompt, "DIRECT-TAIL");
    assert_eq!(s.preset_tail_role, "assistant");
    assert_eq!(s.reflect_advice_prompt, "DIRECT-ADVICE");
    assert_eq!(s.reflect_advice_role, "assistant");
    assert_eq!(s.max_tool_rounds, 15);
    assert!(s.render_html);
    assert_eq!(s.compaction_mode, "manual");
    assert!((s.compaction_threshold - 0.7).abs() < 1e-6);
    assert_eq!(s.compaction_keep_recent, 8);
    assert_eq!(s.compaction_snip_bytes, 4096);
    assert!(s.llm_request_log);
    assert!(s.memory_distill_enabled);
    assert_eq!(s.memory_inject_limit, 12);
    assert_eq!(s.memory_inject_char_budget, 3500);
    assert_eq!(s.memory_max_entries, 350);
    assert!(!s.worldbook_sync_character_enabled);
    assert!(s.worldbook_sync_global_enabled);
    assert!(!s.skill_progressive_disclosure);
    assert_eq!(
        serde_json::to_value(&s.task).unwrap(),
        json!({}),
        "已移出 ModeSettings 的字段不得向 task 覆盖层写死值"
    );

    // 保留项：max_context_tokens 仍在 ModeSettings，task 写入不污染扁平值
    apply(
        &mut s,
        &body(json!({ "max_context_tokens": 262_144 })),
        AppMode::Task,
    )
    .expect("max_context_tokens 应合法");
    assert_eq!(s.task.max_context_tokens, Some(262_144));
    assert_eq!(s.max_context_tokens, flat_ctx_before);
}
