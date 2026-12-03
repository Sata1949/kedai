// followup(终态追加指令)执行器:原三段式 followup 后台执行主体的机械搬迁,
// 上 `ModeExecutor` 缝(批次 M3),消除「绕过 ModeExecutor 直调
// solo::run_agent_loop」的第三条执行路径。
//
// 语义不变:solo 单轮 run_agent_loop(工具集按 task_tool_policy 编译,不重新规划)→ 产出落
// assistant 消息(kind=followup,与首轮的 kind=result 区分)→ `append` 以
// 「追加 N」段附加进 result,`replace` 以「修订 N」段整体替换 → 终态映射
// (原 partial 保持 partial,其余回 done)。
//
// 收尾需「写 result 的文本 ≠ 落消息的文本」且消息 kind 非 result,故不走
// Complete 而用 TaskTerminal::Followup,由引擎 finalize_terminal 转调
// TaskService::complete_followup_run(守门与取消清理语义与 complete_mode_run 一致)。
// **永不返回 Err**。
use super::context::TaskRunContext;
use super::executor::{terminal_status, usage_as_output, ModeExecutor};
use super::solo::{run_agent_loop, AgentLoopCall};
use crate::agents::engine::AgentEngine;
use crate::models::types::{TaskFollowupMode, TokenUsage};
use crate::services::task_core::{TaskBackend, TaskTerminal};
use futures::future::BoxFuture;
use std::sync::Arc;

/// followup 执行参数(构造时注入;goal 走 TaskRunContext.goal,不在此处重复)。
pub(crate) struct FollowupParams {
    /// 用户追加/修订指令原文(消息落库与「追加 N」段概要取用)
    pub instruction: String,
    /// 本轮序号(第 N 次追加/修订)
    pub followup_no: usize,
    /// 上轮 result 快照(append 模式拼接基底)
    pub prev_result: String,
    /// 上轮是否 partial(决定本轮终态是否保持 partial)
    pub prev_partial: bool,
    /// append(默认)/ replace
    pub mode: TaskFollowupMode,
}

pub(crate) struct FollowupExecutor {
    svc: Arc<dyn TaskBackend>,
    engine: Arc<AgentEngine>,
    params: FollowupParams,
}

impl FollowupExecutor {
    pub(crate) fn new(
        svc: Arc<dyn TaskBackend>,
        engine: Arc<AgentEngine>,
        params: FollowupParams,
    ) -> Self {
        FollowupExecutor {
            svc,
            engine,
            params,
        }
    }
}

impl ModeExecutor for FollowupExecutor {
    fn run<'a>(
        &'a self,
        ctx: TaskRunContext,
    ) -> BoxFuture<'a, Result<(TaskTerminal, TokenUsage), String>> {
        Box::pin(async move {
            let svc = &self.svc;
            let task_id = ctx.task_id.as_str();
            let cancel = ctx.cancel;

            let Some(task) = svc.get(task_id) else {
                return Ok((TaskTerminal::Noop, TokenUsage::default()));
            };

            let call = AgentLoopCall {
                handoff: Vec::new(),
                task_id: ctx.task_id.clone(),
                session_id: format!("task:{}", ctx.task_id),
                goal: ctx.goal.clone(),
                settings: ctx.settings.clone(),
                executor_id: task.executor_id.clone(),
                character_id: task.character_id.clone(),
                phase: "agent",
                step_index: None,
                label: "主 agent".into(),
                // 任务级连接(A 批 B1):followup 续跑同样用任务的连接
                connection_id: ctx.connection_id.clone(),
                // 工作区作用域(编码通道批次 1):终态追加指令同样受工作区约束
                scope: ctx.scope.clone(),
                // 任务级总预算(PRODCAP-2):续跑同受本轮截止期约束
                deadline: ctx.deadline,
                // 终态续跑常见「先通读既有产物再修」,关闭连续只读守卫
                // (8 次只读即提醒/熔断会误伤总装;见 AgentLoopCall 字段注释)
                readonly_guard: false,
                // 无进展守卫按声明文件计数;followup 的 scope 通常没有声明文件,
                // 保持默认开启(有声明时仍应约束「只说不写」)。
                no_progress_guard: true,
                // followup 不是 team 集成主:无分片读取软提醒。
                shard_read_nudge_after: None,
                // 三档授权(2026-11-06):终态追加指令沿用任务创建期的档位
                task_authorization: ctx.tool_authorization,
            };
            let result =
                run_agent_loop(svc.clone(), self.engine.clone(), call, cancel.clone()).await;

            match result {
                Ok(out) => {
                    let super::solo::AgentLoopOutput {
                        text,
                        usage,
                        guard_stopped,
                        // followup 只看守卫截断；预算收尾仍按既有语义收尾（SKY-8）。
                        budget_stopped: _,
                    } = out;
                    svc.record_usage(task_id, "agent", None, &usage_as_output(&usage));
                    // 取消优先于写结果:stop 后产出不再落库(与 legacy 同口径)
                    if *cancel.borrow() {
                        return Ok((TaskTerminal::Failed { error: None }, usage));
                    }
                    let text = text.trim();
                    let brief: String = self.params.instruction.chars().take(80).collect();
                    let brief = if self.params.instruction.chars().count() > 80 {
                        format!("{brief}…")
                    } else {
                        brief
                    };
                    let mut section = if self.params.mode == TaskFollowupMode::Replace {
                        // replace:整体替换,段标「修订 N」,旧 result 不再保留
                        format!("**修订 {}:**{brief}\n\n{text}", self.params.followup_no)
                    } else {
                        format!("**追加 {}:**{brief}\n\n{text}", self.params.followup_no)
                    };
                    // SKY-6 第 2 项:追加指令被守卫截断时,在可见结果里留痕;
                    // 终态同时降 partial(prev_partial 也保持 partial,既有语义不变)。
                    if let Some(reason) = &guard_stopped {
                        section.push_str(&format!(
                            "\n\n> 本次追加指令被守卫截断({reason}),成果可能不完整。"
                        ));
                    }
                    let new_result = if self.params.mode == TaskFollowupMode::Replace {
                        section
                    } else {
                        // prev_result 为入口快照:追加期间仅本执行可写 result
                        //(is_current_run 守门;stop 只动状态不动 result),快照即当前
                        let prev = self.params.prev_result.trim_end();
                        if prev.is_empty() {
                            section
                        } else {
                            format!("{prev}\n\n---\n\n{section}")
                        }
                    };
                    // 仅当历史计划里仍有未完成/失败步骤时保留 partial(对齐既有契约);
                    // 若是 solo/multi 等无失败步骤的任务(因守卫截断或未改文件落入 partial),
                    // 本轮追问干净完成后应恢复为 done,不再永久锁死在 partial。
                    let has_failed_step = task.plan.iter().any(|s| {
                        matches!(
                            s.status,
                            crate::models::types::TaskStepStatus::Error
                                | crate::models::types::TaskStepStatus::Partial
                        )
                    });
                    let keep_partial =
                        (self.params.prev_partial && has_failed_step) || guard_stopped.is_some();
                    let (status, _) = terminal_status(keep_partial, None);
                    // 终态值:msg_text 落 kind=followup 消息,new_result 写 result
                    //(引擎 finalize_terminal 转调 complete_followup_run,守门一致)
                    Ok((
                        TaskTerminal::Followup {
                            msg_text: text.to_string(),
                            new_result,
                            status,
                            error: None,
                        },
                        usage,
                    ))
                }
                Err(e) => Ok((
                    TaskTerminal::Failed { error: Some(e) },
                    TokenUsage::default(),
                )),
            }
        })
    }
}
