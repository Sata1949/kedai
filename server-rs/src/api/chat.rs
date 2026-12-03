// 聊天路由(核心):/api/chat/send(SSE)、/api/chat/stop
use crate::agents::engine::AgentRunRequest;
use crate::api::app_state::AppState;
pub use crate::api::chat_raw::{generate_raw, GenerateRawBody, GenerateRawMessage};
use crate::api::json_body::JsonBody;
use crate::api::{db_err, err_status};
use crate::models::types::{GenerationParams, ImageRef, PlanStep, SseEvent};
use crate::services::image_service::{ImageService, MAX_IMAGES_PER_MESSAGE, MAX_TOTAL_IMAGE_BYTES};
use crate::services::prompt_inject_service::{output_budget_for_word_count, InjectMode};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use std::sync::Arc;
use tracing::Instrument;

/// `pending_runs` 占位守卫:插入即武装,离开作用域(含早退 return、panic、任务被丢弃)
/// 自动移除。背景(2026-09-13 批次 2):此前清理逻辑散落在 5 处早退 + 1 处 spawn 收尾,
/// 若引擎在 `engine.run` 内 panic,spawn 收尾不执行 → 该会话条目永久残留,此后所有
/// 发送都 409(只能重启)。RAII 把「必然清理」变成类型保证,顺带删掉重复代码。
struct PendingRunGuard {
    pending:
        Arc<std::sync::Mutex<std::collections::HashMap<String, tokio::sync::watch::Sender<bool>>>>,
    session_id: String,
}

impl Drop for PendingRunGuard {
    fn drop(&mut self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.session_id);
    }
}

#[derive(Deserialize)]
pub struct SendBody {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub character_id: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub agent_mode: Option<String>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// 重发锚点:必须是当前会话现存的最后一条 user 消息,且正文与请求一致。
    #[serde(default)]
    pub resend_message_id: Option<i64>,
    /// 重生成锚点(阶段六 6f):必须是当前会话现存的最后一条 assistant 消息。
    /// 生成新版本时原地更新该消息(swipes 追加),不新增消息行;与 resend/continue 互斥。
    #[serde(default)]
    pub regenerate_assistant_id: Option<i64>,
    /// 续写锚点(Phase 3 Continue):必须是当前会话现存的最后一条 assistant 消息。
    /// 续写时原地追加到该消息末尾并刷新激活 swipe,不新增消息行;与 resend/regenerate 互斥。
    #[serde(default)]
    pub continue_assistant_id: Option<i64>,
    /// 图像附件(视觉能力包 D2;仅常规发送路径接收,重发/重生成/续写拒绝):
    /// data URL 形态,落盘后消息 extra 的 `image_refs` 只存引用。
    #[serde(default)]
    pub attachments: Option<Vec<ChatAttachment>>,
}

/// 一条聊天图像附件(前端读取 File 为 data URL 后提交;`mime` 为冗余提示,
/// 真实类型以 data URL 声明 + 魔数校验为准,见 `ImageService::decode_data_url`)。
#[derive(Deserialize, Clone)]
pub struct ChatAttachment {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub data_url: String,
}

#[derive(Deserialize)]
pub struct StopBody {
    #[serde(default)]
    pub session_id: Option<String>,
}

/// 手动压缩请求体(阶段借鉴 harness):对指定会话较早历史做摘要压缩。
#[derive(Deserialize)]
pub struct CompactBody {
    #[serde(default)]
    pub session_id: Option<String>,
}

pub async fn send(
    State(state): State<Arc<AppState>>,
    JsonBody(body): JsonBody<SendBody>,
) -> Response {
    let mut message = body.message.unwrap_or_default().trim().to_string();
    let attachments = body.attachments.clone().unwrap_or_default();
    if message.is_empty()
        && attachments.is_empty()
        && body.regenerate_assistant_id.is_none()
        && body.continue_assistant_id.is_none()
    {
        return err_status("消息不能为空", StatusCode::BAD_REQUEST);
    }

    // 定位会话(指定 session_id 或按角色取首个)
    let session_id = match &body.session_id {
        Some(sid) => sid.clone(),
        None => {
            let Some(cid) = &body.character_id else {
                return err_status("缺少 session_id 或 character_id", StatusCode::BAD_REQUEST);
            };
            // 无会话直接发消息的路径:ensure_session + 补开场白一并挪进阻塞线程(DB 并发改造)
            let svc = state.sessions.clone();
            let characters = state.characters.clone();
            let cid = cid.clone();
            match state
                .db_call(move || {
                    let s = svc.ensure_session(&cid)?;
                    crate::api::sessions::seed_first_message(&characters, &svc, &s.id, &cid, 0);
                    Ok::<_, String>(s)
                })
                .await
            {
                Err(e) => return db_err(&e),
                Ok(Ok(s)) => s.id,
                Ok(Err(e)) => return err_status(&e, StatusCode::INTERNAL_SERVER_ERROR),
            }
        }
    };
    let session = match state.sessions.get(&session_id) {
        Some(s) => s,
        None => return err_status("会话不存在", StatusCode::NOT_FOUND),
    };
    if state.engine.is_active(&session_id) {
        return err_status("该会话正在生成中", StatusCode::CONFLICT);
    }

    let mode = match body.agent_mode.as_deref() {
        Some("agent") => "agent",
        Some("deep") => "deep",
        Some("custom") => "custom",
        _ => "fast",
    };
    // 请求体优先，否则用运行期设置快照；不持锁跨 await。
    let (mut params, max_context_tokens) = {
        let s = state.settings_snapshot();
        (
            GenerationParams {
                temperature: body.temperature.unwrap_or(s.default_temperature),
                top_p: body.top_p.unwrap_or(s.default_top_p),
                max_tokens: body.max_tokens.unwrap_or(s.default_max_tokens),
                stop: None,
                tools: Vec::new(),
                // 工具循环轮次上限:运行期设置(默认 32),AGENT/CUSTOM 工具循环使用
                max_tool_rounds: Some(s.max_tool_rounds),
                tool_choice: crate::models::types::ToolChoice::Auto,
                connection_id: None,
                parallel_tool_calls: None,
                step_budget: None,
                semantic_guard: None,
                response_format: None,
                focused_action: false,
            },
            Some(s.max_context_tokens),
        )
    };
    // 简单模式注入的输出预算协调(R1):字数要求 > 当前输出上限时自动上调,
    // 否则思考模型推理占用预算后回复被截断,表现为「注入不生效」。
    {
        let inj = state
            .prompt_inject
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get()
            .clone();
        if inj.mode == InjectMode::Simple
            && inj.simple.word_count_enabled
            && inj.simple.word_count > 0
        {
            let before = params.max_tokens;
            params.max_tokens =
                output_budget_for_word_count(inj.simple.word_count, params.max_tokens);
            if params.max_tokens != before {
                tracing::info!(
                    word_count = inj.simple.word_count,
                    max_tokens_before = before,
                    max_tokens_after = params.max_tokens,
                    "简单模式字数注入:输出预算自动上调"
                );
            }
        }
    }
    // AGENT 模式:把工具定义下发给模型(function calling);其余模式不启用
    // (custom 模式由引擎按步骤的工具配置注入)。多步变量工具(get_state/apply_patch)
    // 不进正文默认列表——它们只服务于多步变量驱动器与显式白名单,泄漏进正文会
    // 诱导模型在正文轮里误用变量补丁通道。
    if mode == "agent" {
        // 聊天没有任务身份与工作区，排除工作区族、任务回读与正文元工具。
        // 截图另按全局开关过滤，与任务侧共用 filter_screenshot 判据。
        params.tools = crate::tools::tool_sets::exclude_task_context(
            crate::tools::tool_sets::exclude_workspace(crate::tools::tool_sets::exclude_meta(
                state.tool_registry.list_definitions(),
            )),
        );
        params.tools = crate::tools::tool_sets::filter_screenshot(
            params.tools,
            state.settings_snapshot().vision_screenshot_enabled,
        );
    }
    // 自定义流程(custom 模式):校验启用与合法性,步骤快照随请求传入引擎
    let mut flow_steps: Vec<PlanStep> = Vec::new();
    if mode == "custom" {
        let flow = match state.flow.lock().unwrap_or_else(|e| e.into_inner()).get() {
            Some(f) => f.clone(),
            // 流程库为空或未选中(仅删除全部流程后出现)
            None => {
                return err_status(
                    "未选择执行流程:请先在设置中新建或选择一个 Agent 执行流程",
                    StatusCode::BAD_REQUEST,
                );
            }
        };
        if !flow.enabled || flow.steps.is_empty() {
            return err_status(
                "自定义模式需要先在设置中启用并保存执行流程",
                StatusCode::BAD_REQUEST,
            );
        }
        if let Err(e) = state
            .flow
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .validate(&flow)
        {
            return err_status(format!("执行流程配置无效:{e}"), StatusCode::BAD_REQUEST);
        }
        flow_steps = match state
            .flow
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .chat_flow_steps(&flow)
        {
            Ok(steps) => steps,
            Err(e) => {
                return err_status(format!("执行流程配置无效:{e}"), StatusCode::BAD_REQUEST);
            }
        };
    }

    const MAX_GENERATION_TOKENS: u32 = 65_536;
    const MAX_CONTEXT_TOKENS: u32 = 1_048_576;
    if params.max_tokens == 0
        || params.max_tokens > MAX_GENERATION_TOKENS
        || max_context_tokens.is_some_and(|v| v == 0 || v > MAX_CONTEXT_TOKENS)
    {
        return err_status("生成参数超出安全上限", StatusCode::BAD_REQUEST);
    }

    // 视觉能力包 D2:图像附件校验(全部发生在占位与任何落盘之前)。
    // 1) 锚点路径(重发/重生成)不接收附件——原图随消息 extra 已在历史里,重复载荷会被
    //    静默丢掉或重复落盘,显式 400 更诚实;2) 张数/单张/合计限额;3) 能力闸门:
    //    当前默认连接必须开启「视觉输入」,否则上游必然失败——此处拒绝并给可操作指引。
    // 解码产物(decoded)在占位之后随消息写入一并落盘,校验失败不写任何字节。
    let mut decoded: Vec<(String, String, Vec<u8>)> = Vec::new();
    if !attachments.is_empty() {
        if body.resend_message_id.is_some()
            || body.regenerate_assistant_id.is_some()
            || body.continue_assistant_id.is_some()
        {
            return err_status(
                "重发/重生成/续写不接收附件载荷(原图随历史自动携带)",
                StatusCode::BAD_REQUEST,
            );
        }
        if attachments.len() > MAX_IMAGES_PER_MESSAGE {
            return err_status(
                format!("单条消息最多 {MAX_IMAGES_PER_MESSAGE} 张图片"),
                StatusCode::BAD_REQUEST,
            );
        }
        let vision_enabled = state
            .settings_snapshot()
            .active_connection()
            .map(|p| p.supports_vision)
            .unwrap_or(false);
        if !vision_enabled {
            return err_status(
                "当前默认连接未开启「视觉输入」:请在 设置 → 连接配置 → 模型能力 勾选后重试",
                StatusCode::BAD_REQUEST,
            );
        }
        let mut total = 0usize;
        for att in &attachments {
            let (mime, bytes) = match ImageService::decode_data_url(&att.name, &att.data_url) {
                Ok(v) => v,
                Err(e) => return err_status(&e, StatusCode::BAD_REQUEST),
            };
            total += bytes.len();
            if total > MAX_TOTAL_IMAGE_BYTES {
                return err_status("图片合计超过 20MB 限制", StatusCode::BAD_REQUEST);
            }
            decoded.push((att.name.clone(), mime, bytes));
        }
    }

    // 原子占位必须发生在任何消息写入之前;所有前置校验已完成。
    // 守卫随作用域自动清理:早退 / panic / 任务丢弃都必然移除条目(见 PendingRunGuard)。
    let (pending_guard, generation_lock) = {
        let mut pending = state
            .guards
            .pending_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if pending.contains_key(&session_id) || state.engine.is_active(&session_id) {
            return err_status("该会话正在生成中", StatusCode::CONFLICT);
        }
        // 回退互斥(codex 复审 P1-1):与 UndoService::restore 的 try-lock 成对——
        // 回退进行中拒绝本次生成;生成的持有期 = 本任务存续(guard 随任务 drop)。
        let generation_lock = match state.undo.session_lock(&session_id).try_lock_owned() {
            Ok(g) => g,
            Err(_) => return err_status("回退进行中,请稍后再试", StatusCode::CONFLICT),
        };
        let (cancel, _receiver) = tokio::sync::watch::channel(false);
        pending.insert(session_id.clone(), cancel);
        drop(pending);
        (
            PendingRunGuard {
                pending: state.guards.pending_runs.clone(),
                session_id: session_id.clone(),
            },
            generation_lock,
        )
    };

    // 消息写入四路分支(互斥):重生成锚点 / 续写锚点 / 重发锚点 / 常规新增 user 消息
    let anchor_count = usize::from(body.regenerate_assistant_id.is_some())
        + usize::from(body.continue_assistant_id.is_some())
        + usize::from(body.resend_message_id.is_some());
    if anchor_count > 1 {
        return err_status(
            "重生成、续写与重发锚点互斥,不能同时指定",
            StatusCode::BAD_REQUEST,
        );
    }
    if let Some(message_id) = body.regenerate_assistant_id {
        let msgs = state.sessions.get_messages(&session_id);
        let valid = msgs
            .last()
            .is_some_and(|m| m.id == message_id && m.role == "assistant");
        if !valid {
            return err_status("重生成锚点无效或已过期", StatusCode::CONFLICT);
        }
        // 重生成允许空 message:自动从锚点前最近的 user 消息恢复输入文本(P0-1)
        if message.is_empty() {
            message = msgs
                .iter()
                .rev()
                .find(|m| m.id < message_id && m.role == "user")
                .map(|m| m.content.trim().to_string())
                .unwrap_or_default();
        }
    } else if let Some(message_id) = body.continue_assistant_id {
        let msgs = state.sessions.get_messages(&session_id);
        let valid = msgs
            .last()
            .is_some_and(|m| m.id == message_id && m.role == "assistant");
        if !valid {
            return err_status("续写锚点无效或已过期", StatusCode::CONFLICT);
        }
        if message.is_empty() {
            message = msgs
                .iter()
                .rev()
                .find(|m| m.id < message_id && m.role == "user")
                .map(|m| m.content.trim().to_string())
                .unwrap_or_default();
        }
    } else if let Some(message_id) = body.resend_message_id {
        let valid = state
            .sessions
            .get_messages(&session_id)
            .last()
            .is_some_and(|m| m.id == message_id && m.role == "user" && m.content == message);
        if !valid {
            return err_status("重发消息锚点无效或已过期", StatusCode::CONFLICT);
        }
    } else {
        let model = state.engine.model();
        let prompt_tokens = {
            let mut ts = state
                .token_service
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ts.count_tokens(&message, &model)
        };
        let sessions = state.sessions.clone();
        let images_svc = state.images.clone();
        let write_session_id = session_id.clone();
        let write_message = message.clone();
        // 图像落盘与消息写入同一阻塞段(视觉能力包 D2):先存文件拿到引用,
        // 再连同 ts/prompt_tokens 一起写进 extra 的 `image_refs`——
        // 落盘失败则消息不写(500),不留「有引用没文件」的半截状态;
        // 极端情况下已写入的部分文件成为孤儿(仅占磁盘,日志留痕)。
        let write_result = crate::models::data_activity::spawn_blocking(move || {
            let mut refs: Vec<ImageRef> = Vec::with_capacity(decoded.len());
            for (name, mime, bytes) in &decoded {
                refs.push(images_svc.save(name, mime, bytes)?);
            }
            let mut extra = json!({
                "ts": chrono::Utc::now().timestamp_millis(),
                "prompt_tokens": prompt_tokens,
            });
            if !refs.is_empty() {
                extra["image_refs"] =
                    serde_json::to_value(&refs).unwrap_or(serde_json::Value::Null);
            }
            sessions.add_message(&write_session_id, "user", &write_message, extra)
        })
        .await;
        if let Err(e) = write_result.unwrap_or_else(|e| Err(format!("消息写入任务失败: {e}")))
        {
            return err_status(&e, StatusCode::INTERNAL_SERVER_ERROR);
        }
    }

    let pending_cancelled = state
        .guards
        .pending_runs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&session_id)
        .is_none_or(|flag| *flag.borrow());
    if pending_cancelled {
        return err_status("生成已中断", StatusCode::CONFLICT);
    }

    let character_id = session.character_id.clone();
    let engine = state.engine.clone();

    // 创建 mpsc 事件通道,流式发送给客户端
    let (tx, mut rx) = tokio::sync::mpsc::channel::<SseEvent>(1024);
    let req = AgentRunRequest {
        session_id: session_id.clone(),
        character_id,
        user_input: message,
        mode: mode.to_string(),
        params,
        max_context_tokens,
        flow: if mode == "custom" {
            Some(flow_steps)
        } else {
            None
        },
        regenerate_assistant_id: body.regenerate_assistant_id,
        continue_assistant_id: body.continue_assistant_id,
    };

    // 后台运行 Agent(assistant 落库在 Finish 前完成;若含延迟归档步,先释放会话锁再异步执行)。
    let run_span = tracing::info_span!("agent_run", sessionId = session_id.as_str());
    let archive_sid = session_id.clone();
    crate::models::data_activity::spawn(
        async move {
            let deferred = {
                let _pending_guard = pending_guard;
                let _generation_lock = generation_lock;
                engine.run(req, tx.clone()).await.1
            };
            if let Some(job) = deferred {
                let archive_span =
                    tracing::info_span!("agent_archive", sessionId = archive_sid.as_str());
                tokio::spawn(
                    async move { engine.run_deferred_archive(job, tx).await }
                        .instrument(archive_span),
                );
            }
        }
        .instrument(run_span),
    );

    let stream = async_stream::stream! {
        while let Some(event) = rx.recv().await {
            let json_str = serde_json::to_string(&event).unwrap_or_else(|_| "{}".into());
            let sse_event = Event::default().data(json_str);
            yield Ok::<Event, Infallible>(sse_event);
        }
    };

    // 装配单点在 api::util::sse_response(KeepAlive 30s + no-transform),
    // 与 /api/tasks/events 共用——两处必须一致,见该函数注释。
    super::sse_response(stream)
}

pub async fn stop(
    State(state): State<Arc<AppState>>,
    JsonBody(body): JsonBody<StopBody>,
) -> Response {
    let Some(sid) = body.session_id else {
        return err_status("缺少 session_id", StatusCode::BAD_REQUEST);
    };
    if sid.trim().is_empty() {
        return err_status("缺少 session_id", StatusCode::BAD_REQUEST);
    }
    if let Some(cancel) = state
        .guards
        .pending_runs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&sid)
    {
        let _ = cancel.send(true);
    }
    state.engine.stop(&sid);
    Json(json!({ "ok": true })).into_response()
}

/// POST /api/chat/compact:手动压缩会话历史(阶段借鉴 harness)。
/// 模式为 off 时拒绝;历史不足时返回 compacted=false。压缩结果落库,原文消息保留(可逆)。
pub async fn compact(
    State(state): State<Arc<AppState>>,
    JsonBody(body): JsonBody<CompactBody>,
) -> Response {
    let Some(sid) = body.session_id else {
        return err_status("缺少 session_id", StatusCode::BAD_REQUEST);
    };
    if sid.trim().is_empty() {
        return err_status("缺少 session_id", StatusCode::BAD_REQUEST);
    }
    // 会话正在生成时拒绝(避免与生成流程的 auto 压缩/历史读取并发)
    if state.engine.is_active(&sid) {
        return err_status("该会话正在生成中,暂不能压缩", StatusCode::CONFLICT);
    }
    match state.engine.compact_session(&sid).await {
        Ok(compacted) => Json(json!({ "ok": true, "compacted": compacted })).into_response(),
        Err(e) => err_status(&e, StatusCode::BAD_REQUEST),
    }
}

/// POST /api/chat/compact/clear:撤销压缩,恢复完整原文历史(阶段借鉴 harness)。
/// 无摘要时返回 cleared=false;原文消息从未删除,清除摘要行即恢复。
pub async fn clear_compact(
    State(state): State<Arc<AppState>>,
    JsonBody(body): JsonBody<CompactBody>,
) -> Response {
    let Some(sid) = body.session_id else {
        return err_status("缺少 session_id", StatusCode::BAD_REQUEST);
    };
    if sid.trim().is_empty() {
        return err_status("缺少 session_id", StatusCode::BAD_REQUEST);
    }
    if state.engine.is_active(&sid) {
        return err_status("该会话正在生成中,暂不能恢复", StatusCode::CONFLICT);
    }
    match state.engine.clear_compaction(&sid) {
        Ok(cleared) => Json(json!({ "ok": true, "cleared": cleared })).into_response(),
        Err(e) => err_status(&e, StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 占位守卫:离开作用域必然移除条目——含 panic 路径
    /// (2026-09-13 批次 2:修复「引擎 panic → 该会话此后永久 409」)
    #[test]
    fn pending_run_guard_removes_entry_on_drop_and_panic() {
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};

        let map = Arc::new(Mutex::new(HashMap::new()));
        {
            let (tx, _rx) = tokio::sync::watch::channel(false);
            map.lock().unwrap().insert("s1".to_string(), tx);
            let guard = PendingRunGuard {
                pending: map.clone(),
                session_id: "s1".into(),
            };
            assert!(map.lock().unwrap().contains_key("s1"), "持有期间占位应在位");
            drop(guard);
        }
        assert!(!map.lock().unwrap().contains_key("s1"), "drop 后应移除");

        // panic 路径:catch_unwind 捕获后条目也必须已移除(修复的核心场景)
        let map_for_panic = map.clone();
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {})); // 静音预期的 panic 输出
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (tx, _rx) = tokio::sync::watch::channel(false);
            map_for_panic.lock().unwrap().insert("s2".to_string(), tx);
            let _guard = PendingRunGuard {
                pending: map_for_panic.clone(),
                session_id: "s2".into(),
            };
            panic!("模拟引擎 panic");
        }));
        std::panic::set_hook(hook);
        assert!(result.is_err(), "应捕获到 panic");
        assert!(!map.lock().unwrap().contains_key("s2"), "panic 后应移除");
    }
}
