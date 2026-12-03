// Anthropic Messages 请求体构建(自 openai_compatible/mod.rs 拆出以保持源码行数基线):
// - 顶层 system 合并(支持中途 system 按能力位就地转 user 保序);
// - 连续同角色消息合并(user 与 assistant 均合并,严格保证 user/assistant 交替);
// - 首条为 assistant(如开场白优先的 RP)时前置最小 user 引导消息,避免 Anthropic 400;
// - 不同时下发 temperature 与 top_p(优先 temperature;仅无合法 temperature 时发 top_p)。
use crate::models::types::{GenerationParams, LlmMessage};
use serde_json::{json, Value};

use super::{split_data_url, usable_images};

/// 动态尾部 system 注记判据(每轮都会变,绝不可上提污染顶层 system/instructions 破坏前缀缓存):
/// - 通道 2 相关记忆召回 (`【相关记忆召回】`)
/// - deep/agent 内部草稿 (`【内部草稿`)
/// - 步骤指令 (`[本步指令]`)
/// - 归档步最终正文 (`【本轮最终正文·供归档】`)
pub(super) fn is_dynamic_tail_system(content: &str) -> bool {
    let t = content.trim_start();
    t.starts_with("【相关记忆召回】")
        || t.starts_with("【内部草稿")
        || t.starts_with("[本步指令]")
        || t.starts_with("【本轮最终正文·供归档】")
}

/// Responses API 尾部动态 system 注记并入末条 user 输入项(不污染顶层 instructions 缓存)。
pub(super) fn append_responses_user(input: &mut Vec<Value>, text: &str) {
    if let Some(last) = input.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some("user") {
            match last.get_mut("content") {
                Some(Value::String(s)) => {
                    if s.is_empty() {
                        *s = text.to_string();
                    } else {
                        *s = format!("{s}\n\n{text}");
                    }
                    return;
                }
                Some(Value::Array(parts)) => {
                    parts.push(json!({ "type": "input_text", "text": text }));
                    return;
                }
                _ => {}
            }
        }
    }
    input.push(json!({ "role": "user", "content": text }));
}

/// 给 Anthropic 消息的最后一个内容块附加 `cache_control: {"type": "ephemeral"}` 断点。
fn attach_cache_control(msg: &mut Value) {
    let Some(content) = msg.get_mut("content") else {
        return;
    };
    match content {
        Value::String(s) => {
            if !s.is_empty() {
                *content = json!([{
                    "type": "text",
                    "text": s.as_str(),
                    "cache_control": { "type": "ephemeral" },
                }]);
            }
        }
        Value::Array(blocks) => {
            if let Some(last_block) = blocks.last_mut().and_then(Value::as_object_mut) {
                last_block.insert("cache_control".into(), json!({ "type": "ephemeral" }));
            }
        }
        _ => {}
    }
}

/// data URL → Anthropic image 块(base64 段不带前缀);形状不符返回 None(该图跳过)
fn image_block(img: &crate::models::types::ImageRef) -> Option<Value> {
    let (media_type, data) = split_data_url(&img.data_url)?;
    Some(json!({
        "type": "image",
        "source": { "type": "base64", "media_type": media_type, "data": data }
    }))
}

/// 将连续的 user 文本/块并入最后一条 user 消息,否则压入新 user 消息。
fn push_or_merge_user_blocks(out: &mut Vec<Value>, mut blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some("user") {
            if let Some(slot) = last.get_mut("content") {
                match slot {
                    Value::Array(prev) => {
                        prev.append(&mut blocks);
                        return;
                    }
                    Value::String(prev_text) => {
                        let mut merged = Vec::with_capacity(blocks.len() + 1);
                        if !prev_text.is_empty() {
                            merged.push(json!({ "type": "text", "text": prev_text.as_str() }));
                        }
                        merged.append(&mut blocks);
                        *slot = Value::Array(merged);
                        return;
                    }
                    _ => {}
                }
            }
        }
    }
    out.push(json!({ "role": "user", "content": blocks }));
}

/// 将连续的 assistant 块并入最后一条 assistant 消息(相邻 text 块以空行合并),
/// 保证 Anthropic 严格的 user/assistant 角色交替要求。
fn push_or_merge_assistant(out: &mut Vec<Value>, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some("assistant") {
            if let Some(Value::Array(prev)) = last.get_mut("content") {
                let mut iter = blocks.into_iter();
                if let Some(first) = iter.next() {
                    let both_text = prev
                        .last()
                        .and_then(|b| b.get("type"))
                        .and_then(Value::as_str)
                        == Some("text")
                        && first.get("type").and_then(Value::as_str) == Some("text");
                    if both_text {
                        if let (Some(prev_b), Some(new_t)) =
                            (prev.last_mut(), first.get("text").and_then(Value::as_str))
                        {
                            let old_t = prev_b.get("text").and_then(Value::as_str).unwrap_or("");
                            prev_b["text"] = json!(format!("{old_t}\n\n{new_t}"));
                        }
                    } else {
                        prev.push(first);
                    }
                    prev.extend(iter);
                }
                return;
            }
        }
    }
    out.push(json!({ "role": "assistant", "content": blocks }));
}

fn flush_tool_results(out: &mut Vec<Value>, pending: &mut Vec<Value>) {
    if !pending.is_empty() {
        push_or_merge_user_blocks(out, std::mem::take(pending));
    }
}

/// anthropic 请求体映射:
/// - system 消息 → 顶层 `system`(字符串,多条空行拼接;Anthropic 无 system 角色消息)。
///   例外(2026-10-03 VISION-L6):连接声明「中途系统插入」且该 system 位于对话中途
///   (此前已出现 user/assistant/tool)时,就地转 user 保序——位关维持上提(既有行为);
/// - tool 结果 → user 消息的 `tool_result` 块,**连续多条合并进同一条 user 消息**;
/// - assistant 工具调用 → `tool_use` 块(input 为解析后的 JSON 对象);
/// - 连续同角色消息(user 与 assistant)均合并;首条为 assistant 时前置最小 user 引导消息;
/// - `max_tokens` 必填;temperature 与 top_p 二选一(优先 temperature,钳制 0..=1;
///   仅 temperature 缺失/非有限时下发 top_p);
/// - stop → `stop_sequences`;tools 为 `{name, description, input_schema}`;
/// - tool_choice:none 档不下发 tools;结构化输出不下发;reasoning_content 不回传。
pub(super) fn build_anthropic_body(
    model: &str,
    messages: &[LlmMessage],
    params: &GenerationParams,
    caps: crate::connectors::ConnectorCapabilities,
) -> Value {
    let mut system_parts: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    let mut pending_tool_results: Vec<Value> = Vec::new();
    let mut seen_non_system = false;

    for m in messages {
        if m.role == "tool" {
            seen_non_system = true;
            let images = usable_images(m, caps);
            let content = if images.is_empty() {
                json!(m.content)
            } else {
                let mut blocks: Vec<Value> = Vec::new();
                if !m.content.is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                }
                for img in &images {
                    if let Some(label) = &img.label {
                        blocks.push(json!({ "type": "text", "text": label }));
                    }
                    if let Some(block) = image_block(img) {
                        blocks.push(block);
                    }
                }
                if blocks.is_empty() {
                    json!(m.content)
                } else {
                    Value::Array(blocks)
                }
            };
            pending_tool_results.push(json!({
                "type": "tool_result",
                "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                "content": content,
            }));
            continue;
        }
        flush_tool_results(&mut out, &mut pending_tool_results);
        let last_is_user = out
            .last()
            .and_then(|msg| msg.get("role"))
            .and_then(Value::as_str)
            == Some("user");
        let effective_role = if m.role == "system"
            && seen_non_system
            && (caps.supports_mid_conversation_system
                || is_dynamic_tail_system(&m.content)
                || last_is_user)
        {
            "user"
        } else {
            m.role.as_str()
        };
        match effective_role {
            "system" => {
                if !m.content.is_empty() {
                    system_parts.push(m.content.clone());
                }
            }
            "assistant" => {
                seen_non_system = true;
                let mut blocks: Vec<Value> = Vec::new();
                if !m.content.is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                }
                if let Some(calls) = &m.tool_calls {
                    for c in calls {
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": c.id,
                            "name": c.name,
                            "input": serde_json::from_str::<Value>(&c.arguments)
                                .unwrap_or_else(|_| json!({})),
                        }));
                    }
                }
                push_or_merge_assistant(&mut out, blocks);
            }
            _ => {
                seen_non_system = true;
                let images = usable_images(m, caps);
                let mut image_blocks: Vec<Value> = Vec::new();
                for img in &images {
                    if let Some(label) = &img.label {
                        image_blocks.push(json!({ "type": "text", "text": label }));
                    }
                    if let Some(block) = image_block(img) {
                        image_blocks.push(block);
                    }
                }
                if image_blocks.is_empty() {
                    if let Some(last) = out.last_mut() {
                        if last.get("role").and_then(Value::as_str) == Some("user") {
                            match last.get_mut("content") {
                                Some(Value::String(s)) => {
                                    *s = format!("{s}\n\n{}", m.content);
                                    continue;
                                }
                                Some(Value::Array(blocks)) => {
                                    blocks.push(json!({ "type": "text", "text": m.content }));
                                    continue;
                                }
                                _ => {}
                            }
                        }
                    }
                    out.push(json!({ "role": "user", "content": m.content }));
                } else {
                    let mut blocks: Vec<Value> = Vec::new();
                    if !m.content.is_empty() {
                        blocks.push(json!({ "type": "text", "text": m.content }));
                    }
                    blocks.append(&mut image_blocks);
                    push_or_merge_user_blocks(&mut out, blocks);
                }
            }
        }
    }
    flush_tool_results(&mut out, &mut pending_tool_results);

    // Anthropic Messages 要求首条消息 role 必须为 "user"(开场白在先的 RP 历史首条常为 assistant)
    if out
        .first()
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
        == Some("assistant")
    {
        out.insert(0, json!({ "role": "user", "content": "(开始对话)" }));
    }

    // Anthropic Prompt Caching:对历史倒数第 2 条消息(当前最新 user 之前的稳定前缀尾部)打 ephemeral 断点
    if out.len() >= 2 {
        let bp_idx = out.len() - 2;
        attach_cache_control(&mut out[bp_idx]);
    }

    let mut body = json!({
        "model": model,
        "messages": out,
        "stream": true,
        "max_tokens": params.max_tokens.max(1),
    });
    // Anthropic 拒绝同时携带 temperature 与 top_p:优先 temperature,仅缺省/非有限时退用 top_p
    if params.temperature.is_finite() {
        body["temperature"] = json!(params.temperature.clamp(0.0, 1.0));
    } else if params.top_p.is_finite() {
        body["top_p"] = json!(params.top_p.clamp(0.0, 1.0));
    }
    if !system_parts.is_empty() {
        body["system"] = json!([{
            "type": "text",
            "text": system_parts.join("\n\n"),
            "cache_control": { "type": "ephemeral" },
        }]);
    }
    if let Some(stop) = &params.stop {
        if !stop.is_empty() {
            body["stop_sequences"] = json!(stop);
        }
    }
    if !params.tools.is_empty() && params.tool_choice != crate::models::types::ToolChoice::None {
        body["tools"] = Value::Array(
            params
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "input_schema": t.parameters,
                    })
                })
                .collect(),
        );
        body["tool_choice"] = match &params.tool_choice {
            crate::models::types::ToolChoice::Auto => json!({ "type": "auto" }),
            crate::models::types::ToolChoice::None => json!({ "type": "auto" }),
            crate::models::types::ToolChoice::Required => json!({ "type": "any" }),
            crate::models::types::ToolChoice::Function(name) => {
                json!({ "type": "tool", "name": name })
            }
        };
    }
    body
}
