// RP Flow 异步后台归档(Phase 2 · P1-3):
// deep / agent 的 archive 步不再阻塞在 Finish 之前——正文收尾落库并发出 Finish
// 立即释放前端输入与会话锁,随后在独立后台任务中运行归档与世界书同步,仍沿原 SSE
// 通道推送轻量进度与工具调用事件,结束后记录归档用量并自然关闭流。
use super::*;

/// 由 step_loop 暂存、在 Finish 与解锁后于后台执行的归档作业快照。
pub struct DeferredArchive {
    pub(super) session_id: String,
    pub(super) agent_session: AgentSessionRecord,
    pub(super) step: PlanStep,
    pub(super) step_msgs: Vec<LlmMessage>,
    pub(super) step_params: GenerationParams,
    pub(super) tool_ctx: ToolContext,
    pub(super) run_id: String,
    pub(super) step_number: i64,
    pub(super) progress: (Option<usize>, Option<usize>),
}

impl AgentEngine {
    /// 后台执行延迟归档步:不占会话运行锁、不阻塞 Finish,失败仅告警与轻通知。
    pub async fn run_deferred_archive(&self, mut job: DeferredArchive, tx: mpsc::Sender<SseEvent>) {
        let (flag, abort_rx) = AbortFlag::new();
        let mut state_machine = StateMachine::new(&job.session_id);
        let mut archive_usage = TokenUsage::default();

        let _ = state_machine.transition(AgentState::Planning, &job.session_id);
        let _ = state_machine.transition(AgentState::Executing, &job.session_id);
        let _ = self.agent_sessions.update(
            &job.agent_session.id,
            Some("executing"),
            None,
            Some(job.step_number),
            None,
        );
        let _ = tx
            .send(step_evt(
                "归档与词条同步中…",
                Some("后台更新大纲/人物关系,并同步世界书词条".into()),
                job.progress.0,
                job.progress.1,
            ))
            .await;

        // 后台归档不弹交互式授权窗:白名单内工具自动放行,名单外拒绝(防止后台永久挂起)
        let gate = match job.step.tools.as_deref() {
            Some(list) if !list.is_empty() => crate::agents::engine::executor::ToolGate {
                whitelist: Some(list),
                no_ui_authorization: true,
                hard_exclude_outside: false,
            },
            _ => crate::agents::engine::executor::ToolGate {
                whitelist: None,
                no_ui_authorization: true,
                hard_exclude_outside: false,
            },
        };

        let res = run_tool_loop(ToolLoopRequest {
            engine: self,
            state_machine: &mut state_machine,
            agent_session: Some(&job.agent_session),
            session_id: &job.session_id,
            llm_messages: &mut job.step_msgs,
            params: &job.step_params,
            tool_ctx: &job.tool_ctx,
            tx: &tx,
            abort: &abort_rx,
            flag: &flag,
            total_usage: &mut archive_usage,
            self_heals: &mut Vec::new(),
            run_id: &job.run_id,
            gate,
            call_timeout: None,
            emit_tokens: false,
            emit_reasoning: false,
        })
        .await;

        if archive_usage.prompt_tokens > 0 || archive_usage.completion_tokens > 0 {
            self.record_usage(&job.session_id, &archive_usage).await;
        }
        let _ = self.agent_sessions.update(
            &job.agent_session.id,
            Some("idle"),
            None,
            Some(job.step_number),
            None,
        );

        match res {
            Ok(_) => {
                logging::agent_step(&job.session_id, "archive", Some("后台归档与词条同步完成"));
                let _ = tx
                    .send(step_evt(
                        "归档与词条同步完成",
                        Some("已同步大纲/人物关系与世界书".into()),
                        job.progress.0,
                        job.progress.1,
                    ))
                    .await;
            }
            Err(e) => {
                tracing::warn!(
                    session_id = job.session_id.as_str(),
                    error = e.message(),
                    "后台归档步执行失败(不影响已送达正文)"
                );
                let _ = tx
                    .send(step_evt(
                        "归档未完成",
                        Some(format!("后台归档失败:{}", e.message())),
                        job.progress.0,
                        job.progress.1,
                    ))
                    .await;
            }
        }
    }
}
