// 工具循环编排(C-2C,自 `executor.rs::run_tool_loop` 抽出)。
//
// 分层:
//   `generation`(仍在 executor.rs)一次生成 + 看门狗 + 传输重试 + 截断自愈;
//   `round` 一轮工具执行与副作用收尾;
//   `guard` 守卫计数与 7 类停止条件判定;
//   本文件只保留「循环骨架」:生成 → 执行工具 → 登记事实 → 判定 → 发事件/收尾。
//
// 行为契约(与抽取前逐字节一致):停止条件顺序、事件标题/明细、`guard_stopped`
// 文案、任务终态(预算类 done / 守卫类 partial)均由 `guard.rs` 与既有集成用例锁定。
mod context;
mod context_stage;
mod guard;
mod progress;
mod round;

pub(crate) use guard::{LoopStop, LoopStopKind};
pub(crate) use round::{execute_round as execute_tool_round, RoundContext as ToolRoundContext};

use super::executor::{
    budget_stop_content, generate_round, has_declared_change, resolve_call_watchdog,
    resolve_max_rounds, trim_round_history, ExecutorResult, SelfHealRecord, ToolGate,
};
use super::util::{send_event, step_evt};
use super::{AbortFlag, AgentEngine, EngineError};
use crate::agents::state_machine::StateMachine;
use crate::models::types::{
    AgentSessionRecord, GenerationParams, LlmMessage, SseEvent, TokenUsage, ToolContext,
};
use crate::utils::loop_guard::{LoopGuard, SemanticGuard};

use guard::{GuardConfig, GuardNotice, GuardState, RoundFacts};
use round::RoundContext;

/// 工具循环的输入聚合(C-2C 第 5 步:把 16 个位置参数收成一个结构体)。
///
/// 可变引用也收在本结构体内:调用方一次构造、函数内解构为独立局部变量,
/// 后续对 `llm_messages` / `total_usage` / `self_heals` 的借用互不影响。
pub(crate) struct ToolLoopRequest<'a> {
    pub(crate) engine: &'a AgentEngine,
    pub(crate) state_machine: &'a mut StateMachine,
    pub(crate) agent_session: Option<&'a AgentSessionRecord>,
    pub(crate) session_id: &'a str,
    pub(crate) llm_messages: &'a mut Vec<LlmMessage>,
    pub(crate) params: &'a GenerationParams,
    pub(crate) tool_ctx: &'a ToolContext,
    pub(crate) tx: &'a tokio::sync::mpsc::Sender<SseEvent>,
    pub(crate) abort: &'a tokio::sync::watch::Receiver<bool>,
    pub(crate) flag: &'a AbortFlag,
    pub(crate) total_usage: &'a mut TokenUsage,
    /// 截断自愈留痕(TMR3-2):由调用方持有,成功/失败都能拿到记录。
    pub(crate) self_heals: &'a mut Vec<SelfHealRecord>,
    pub(crate) run_id: &'a str,
    pub(crate) gate: ToolGate<'a>,
    /// 单次调用超时覆盖(A 批 A1):None = 宿主既有判定。
    pub(crate) call_timeout: Option<std::time::Duration>,
    /// 是否透出正文增量(RPFLOW-1):隐藏步骤传 false,工具事件照常透出。
    pub(crate) emit_tokens: bool,
    /// 是否透出思考正文增量(TMSHOW-1):仅任务侧传 true。
    /// 与 `emit_tokens` 是**两个独立开关**:隐藏草稿步可以既不要正文也不要思考;
    /// 而任务审计步需要的正是「不要正文但要思考」这一组合。
    pub(crate) emit_reasoning: bool,
}

/// 循环开始前解析一次的限制与守卫快照(循环内不再读设置锁,不留锁跨 await)。
struct LoopLimits {
    call_watchdog: Option<std::time::Duration>,
    declared_files: Vec<String>,
    /// SKY-8:集成主分片读取软提醒阈值(None = 关闭,只提醒不熔断)。
    shard_nudge_after: Option<usize>,
    guards: GuardState,
    semantic_guard: SemanticGuard,
}

fn resolve_loop_limits(
    engine: &AgentEngine,
    session_id: &str,
    params: &GenerationParams,
    tool_ctx: &ToolContext,
    gate: ToolGate<'_>,
    call_timeout: Option<std::time::Duration>,
) -> LoopLimits {
    // 单次调用总时长看门狗:仅任务模式启用(节点级 `call_timeout` 可覆盖)。
    let call_watchdog = resolve_call_watchdog(session_id, call_timeout);
    // token 预算(HB-1)与语义熔断默认值:循环前取一次设置快照。
    let (token_budget, budget_action, sem_window, sem_min_calls, sem_max_distinct) = {
        let s = engine.settings_snapshot();
        (
            s.session_token_budget,
            s.session_budget_action,
            s.loop_guard_semantic_window as usize,
            s.loop_guard_semantic_min_calls as usize,
            s.loop_guard_semantic_max_distinct as usize,
        )
    };
    // 任务侧由调用方显式传入收紧后的三值(只收不放,0 = 关闭位原样保持)。
    let (semantic_window, semantic_min_calls, semantic_max_distinct) = params
        .semantic_guard
        .unwrap_or((sem_window, sem_min_calls, sem_max_distinct));
    // 步骤墙钟预算(D3):None = 不设(聊天路径恒 None)。
    let step_budget = params.step_budget;
    // 轮次上限:None = 旧调用方/聊天路径默认 32;Some(0) = 显式不限(任务模式哨兵)。
    let max_rounds = resolve_max_rounds(params.max_tool_rounds);
    // 连续只读检测(TMR-5):任务侧特有,载体是 ToolBudget(聊天路径 None)。
    // 只有本轮确实下发工作区写工具时才启用——只读白名单/审计面/聊天路径不误提醒。
    let readonly_limit = tool_ctx
        .budget
        .as_ref()
        .and_then(|b| b.readonly_streak_limit)
        .filter(|n| *n > 0)
        .filter(|_| {
            gate.whitelist.is_some_and(|wl| {
                wl.iter()
                    .any(|n| crate::tools::tool_sets::is_workspace_write_tool(n))
            })
        });
    // 声明文件无进展守卫(P0-2):只在 scope 带声明文件(team 主 agent)时启用。
    let declared_files: Vec<String> = tool_ctx
        .scope
        .as_ref()
        .map(|s| s.declared_files().to_vec())
        .unwrap_or_default();
    let no_progress_limit = tool_ctx
        .budget
        .as_ref()
        .and_then(|b| b.no_progress_limit)
        .filter(|n| *n > 0)
        .filter(|_| !declared_files.is_empty());
    // SKY-8:集成主分片读取软提醒——依赖汇点主关闭了只读/无进展两道计数守卫,
    // 但全题复跑里总装主 201 次读/0 次写;累计成功 fs_read 达阈值后注入一次
    // 「梳理接口与验收条件」,只提醒不熔断(墙钟/团队份额仍是上限)。
    let shard_nudge_after = tool_ctx
        .budget
        .as_ref()
        .and_then(|b| b.shard_read_nudge_after)
        .filter(|n| *n > 0);

    LoopLimits {
        call_watchdog,
        declared_files,
        shard_nudge_after,
        guards: GuardState::new(GuardConfig {
            max_rounds,
            token_budget,
            stop_on_budget: budget_action == "stop",
            step_budget,
            readonly_limit,
            no_progress_limit,
            semantic_window,
        }),
        semantic_guard: SemanticGuard::new(
            semantic_window,
            semantic_min_calls,
            semantic_max_distinct,
        ),
    }
}

/// AGENT 模式工具循环:生成 → 有 tool_calls 则逐个执行并回填消息 → 重新生成。
///
/// 轮次上限:None = 聊天默认 32;Some(0) = 任务模式不限;Some(n>0) = 显式上限。
/// 无 tool_calls 时返回最终正文;每轮 usage 累加进 `total_usage`。
/// 停止条件与顺序见 `guard.rs` 模块头。
pub(crate) fn run_tool_loop<'a>(
    req: ToolLoopRequest<'a>,
) -> futures::future::BoxFuture<'a, Result<ExecutorResult, EngineError>> {
    // 递归 custom/run_flow 会嵌套本循环；把含生成与浏览器等待的状态放堆上，避免 Windows 栈溢出。
    Box::pin(async move {
        let ToolLoopRequest {
            engine,
            state_machine,
            agent_session,
            session_id,
            llm_messages,
            params,
            tool_ctx,
            tx,
            abort,
            flag,
            total_usage,
            self_heals,
            run_id,
            gate,
            call_timeout,
            emit_tokens,
            emit_reasoning,
        } = req;

        // 子 agent 继承本轮真正下发的连接和工具面，而不是重新读取默认设置。
        let mut execution_ctx = tool_ctx.clone();
        if let Some(budget) = execution_ctx.budget.as_mut() {
            budget.execution = Some(std::sync::Arc::new(
                crate::models::tool_policy::ToolExecutionSettings {
                    connection_id: params.connection_id.clone(),
                    allowed_tools: params.tools.iter().map(|tool| tool.name.clone()).collect(),
                },
            ));
        }
        let tool_ctx = &execution_ctx;

        let LoopLimits {
            call_watchdog,
            declared_files,
            shard_nudge_after,
            mut guards,
            mut semantic_guard,
        } = resolve_loop_limits(engine, session_id, params, tool_ctx, gate, call_timeout);
        let mut round = 0usize;
        // SKY-8:分片读取软提醒计数器(只提醒,不参与停止判定)。
        let mut shard_reads = 0usize;
        let mut shard_nudged = false;
        // 重复调用熔断(P0-2):窗口内同一「工具名+参数」指纹 ≥3 次即中止。
        let mut loop_guard = LoopGuard::with_defaults();
        let loop_started = std::time::Instant::now();
        // 轮级滚动:最近一次非空正文(墙钟/只读/无进展收尾的回退值)与各轮累积思考。
        let mut last_non_empty_content = String::new();
        let mut combined_reasoning = String::new();
        let task_id = crate::services::task_change_service::task_id_of(session_id);
        let task_context = if task_id.is_some() {
            let budget = tool_ctx.budget.as_ref().map_or(0, |b| b.input_token_budget);
            Some(context::TaskContextRuntime::new(engine, params, budget).await?)
        } else {
            None
        };
        let mut task_progress = task_id.as_ref().map(|_| progress::TaskProgress::default());
        let mut ledger_mark = task_id
            .as_ref()
            .and_then(|id| crate::services::task_change_service::max_id(&engine.db, id));
        let mut before_first_change = params.is_focused_action_round();
        let mut focus_next = false;
        let mut live_verification =
            crate::services::task_engine::verification::LiveVerification::default();
        loop {
            // CACHE-TRIM-1 + CTXZIP-1 融合：
            // 聊天与默认任务均不做逐轮原地工具历史摘要，保护模型 prompt 缓存前缀；
            // 任务开启 task_context_offload_enabled 时先执行无损卸载与回读坐标挂载，
            // 再由阶段压缩兜底输入预算上限。
            if let Some(task_context) = &task_context {
                if let Some(stop) = repair_budget_stop(
                    &mut guards,
                    session_id,
                    total_usage,
                    round,
                    loop_started,
                    llm_messages,
                    tx,
                    abort,
                    flag,
                )
                .await?
                {
                    return Ok(ExecutorResult::stopped(
                        last_non_empty_content,
                        None,
                        std::mem::take(self_heals),
                        stop,
                    ));
                }
                trim_round_history(engine, session_id, round, llm_messages);
                task_context
                    .compact(context::CompactRequest {
                        engine,
                        session_id,
                        run_id,
                        messages: llm_messages,
                        params,
                        tx,
                        abort,
                        flag,
                        call_watchdog,
                        total_usage,
                        remaining_budget: params
                            .step_budget
                            .map(|budget| budget.saturating_sub(loop_started.elapsed())),
                    })
                    .await?;
                if let Some(stop) = repair_budget_stop(
                    &mut guards,
                    session_id,
                    total_usage,
                    round,
                    loop_started,
                    llm_messages,
                    tx,
                    abort,
                    flag,
                )
                .await?
                {
                    return Ok(ExecutorResult::stopped(
                        last_non_empty_content,
                        None,
                        std::mem::take(self_heals),
                        stop,
                    ));
                }
            }

            // ===== 单轮生成(看门狗 + 传输重试 + 截断自愈)=====
            let focus_round = std::mem::take(&mut focus_next);
            if focus_round {
                // 新文件事实到手时明确眼前的改动粒度；不抢在必要阅读之前催写，
                // 也不把每轮临时引导累进历史，挤占后续的实现和验收上下文。
                llm_messages.push(LlmMessage::plain(
                    "user",
                    crate::services::task_core::prompt_consts::FOCUSED_ACTION_NEXT_NOTE,
                ));
            }
            let result = generate_round(
                engine,
                session_id,
                run_id,
                llm_messages,
                params,
                tx,
                abort,
                flag,
                emit_tokens,
                emit_reasoning,
                call_watchdog,
                round,
                total_usage,
                self_heals,
            )
            .await;
            if focus_round {
                llm_messages.pop();
            }
            let result = result?;

            total_usage.prompt_tokens += result.usage.prompt_tokens;
            total_usage.completion_tokens += result.usage.completion_tokens;
            total_usage.total_tokens += result.usage.total_tokens;
            total_usage.prompt_cache_hit_tokens += result.usage.prompt_cache_hit_tokens;
            total_usage.prompt_cache_miss_tokens += result.usage.prompt_cache_miss_tokens;
            if !result.reasoning.trim().is_empty() {
                if !combined_reasoning.is_empty() {
                    combined_reasoning.push_str("\n\n");
                }
                combined_reasoning.push_str(result.reasoning.trim());
            }
            if result.interrupted {
                // 本轮 usage 已累进 total_usage;返回体归零,避免调用方重复计数。
                return Ok(ExecutorResult {
                    usage: TokenUsage::default(),
                    reasoning: combined_reasoning,
                    self_heals: std::mem::take(self_heals),
                    ..result
                });
            }
            if result.tool_calls.is_empty() {
                if tool_ctx.agent_depth == 0 {
                    if let (Some(spec), Some(scope)) = (
                        tool_ctx
                            .budget
                            .as_ref()
                            .and_then(|b| b.verification.as_ref()),
                        tool_ctx.scope.as_ref(),
                    ) {
                        if let Some(stop) = repair_budget_stop(
                            &mut guards,
                            session_id,
                            total_usage,
                            round,
                            loop_started,
                            llm_messages,
                            tx,
                            abort,
                            flag,
                        )
                        .await?
                        {
                            return Ok(ExecutorResult::stopped(
                                result.content,
                                result.finish_reason,
                                std::mem::take(self_heals),
                                stop,
                            ));
                        }
                        if *abort.borrow() {
                            return Err(EngineError::Interrupted);
                        }
                        let vision = engine
                            .resolve_connector(params.connection_id.as_deref())
                            .await?
                            .0
                            .capabilities()
                            .supports_vision;
                        let remaining = params
                            .step_budget
                            .map(|budget| budget.saturating_sub(loop_started.elapsed()))
                            .unwrap_or(std::time::Duration::from_secs(45));
                        let probe_outcome = round::await_or_cancel(
                            tokio::time::timeout(
                                remaining,
                                live_verification.before_finish(
                                    spec,
                                    scope.workspace(),
                                    &engine.images,
                                    vision,
                                ),
                            ),
                            abort,
                        )
                        .await
                        .ok_or(EngineError::Interrupted)?;
                        let feedback = match probe_outcome {
                            Ok(feedback) => feedback?,
                            Err(_) => {
                                // 保留本轮待验契约；预算用完不把已有产物或旧通过记录冒充新验收。
                                let mut record =
                                    crate::services::task_engine::verification::load_current(
                                        &spec.evidence_dir,
                                        scope.workspace(),
                                        &spec.goal,
                                    );
                                record.status=crate::services::task_engine::verification::VerificationStatus::Unavailable;
                                record.current = false;
                                record.detail = "验收阶段预算耗尽，未完成验收".into();
                                crate::services::task_engine::verification::save(
                                    &spec.evidence_dir,
                                    &record,
                                )?;
                                return Ok(ExecutorResult::stopped(
                                    result.content,
                                    result.finish_reason,
                                    std::mem::take(self_heals),
                                    LoopStop {
                                        kind: LoopStopKind::StepBudget,
                                        message: record.detail.clone(),
                                        event_title: "验收预算耗尽",
                                        event_detail: record.detail,
                                    },
                                ));
                            }
                        };
                        if let Some((status, feedback)) = feedback {
                            send_event(
                                step_evt(status.event_title(), None, None, None),
                                tx,
                                abort,
                                flag,
                            )
                            .await?;
                            last_non_empty_content = result.content.clone();
                            llm_messages.push(LlmMessage::plain("assistant", &result.content));
                            llm_messages.push(feedback);
                            round += 1;
                            guards.observe_tool_calls(&[], true);
                            if let Some(stop) = repair_budget_stop(
                                &mut guards,
                                session_id,
                                total_usage,
                                round,
                                loop_started,
                                llm_messages,
                                tx,
                                abort,
                                flag,
                            )
                            .await?
                            {
                                return Ok(ExecutorResult::stopped(
                                    result.content,
                                    result.finish_reason,
                                    std::mem::take(self_heals),
                                    stop,
                                ));
                            }
                            continue;
                        }
                    }
                }
                return Ok(ExecutorResult {
                    content: result.content,
                    usage: TokenUsage::default(),
                    interrupted: false,
                    tool_calls: Vec::new(),
                    reasoning: combined_reasoning,
                    // 末轮(无工具调用)的 finish_reason 透出:任务模式落库截断标记用
                    finish_reason: result.finish_reason,
                    self_heals: std::mem::take(self_heals),
                    budget_stopped: false,
                    stop: None,
                });
            }
            round += 1;
            // 最近一次**非空**正文:工具型模型常见「只发工具调用、不带正文」的轮,
            // 预算类收尾若停在这样一轮,回退到这里避免返回空串。
            if !result.content.trim().is_empty() {
                last_non_empty_content = result.content.clone();
            }
            // ===== 回填 assistant 消息(完整 tool_calls[] + reasoning_content)=====
            // 旧实现为每个 call 单独追加一条 assistant,违反 OpenAI 多工具调用格式。
            let reasoning = (!result.reasoning.is_empty()).then_some(result.reasoning.clone());
            llm_messages.push(LlmMessage {
                role: "assistant".into(),
                content: result.content.clone(),
                reasoning_content: reasoning,
                tool_calls: Some(result.tool_calls.clone()),
                tool_call_id: None,
                images: Vec::new(),
            });

            // ===== 本轮工具执行(裁决/并发分组/状态机/SSE/tool 消息)=====
            let outcome = round::execute_round(
                RoundContext {
                    engine,
                    state_machine,
                    agent_session,
                    session_id,
                    llm_messages,
                    tool_ctx,
                    tx,
                    abort,
                    flag,
                    run_id,
                    gate,
                },
                &result.tool_calls,
            )
            .await?;
            if outcome.interrupted {
                return Ok(ExecutorResult {
                    content: String::new(),
                    usage: TokenUsage::default(),
                    interrupted: true,
                    tool_calls: Vec::new(),
                    reasoning: combined_reasoning,
                    // 工具执行期中断:生成未完成,finish_reason 不适用
                    finish_reason: None,
                    self_heals: std::mem::take(self_heals),
                    budget_stopped: false,
                    stop: None,
                });
            }

            // TQUAL-15：只认内容哈希变化，包含 fs_* 与 bash；同内容重写不重置重复记录。
            let changed = match (task_id.as_deref(), ledger_mark) {
                (Some(id), Some(mark)) => {
                    crate::services::task_change_service::paths_since(&engine.db, id, mark)
                }
                _ => Vec::new(),
            };
            if let Some(id) = task_id.as_deref() {
                ledger_mark = crate::services::task_change_service::max_id(&engine.db, id);
            }
            let workspace_changed = !changed.is_empty();
            if workspace_changed {
                before_first_change = false;
                loop_guard.clear();
                semantic_guard.clear();
            }
            let mut new_information = false;
            let mut new_file_fact = false;
            for e in &outcome.outputs {
                // SKY-8:累计**成功**的 fs_read(输出是字符串;错误对象不计),
                // 供集成主「读满阈值 → 梳理接口与验收条件」软提醒使用。
                if shard_nudge_after.is_some()
                    && e.call.name == crate::tools::agent_tools_fs::READ_TOOL
                    && e.output.as_str().is_some()
                {
                    shard_reads += 1;
                }
                if let Some(progress) = task_progress.as_mut() {
                    let fresh = progress.observe(&e.call.name, &e.output);
                    new_information |= fresh;
                    new_file_fact |= fresh
                        && e.call.name == crate::tools::agent_tools_fs::READ_TOOL
                        && e.output.as_str().is_some();
                }
            }
            focus_next = before_first_change && new_file_fact;
            let round_progress = new_information || has_declared_change(&declared_files, &changed);
            // ===== 无进展守卫的中途提醒(先提醒,后硬收尾)=====
            if let Some(notice) = guards.observe_round_progress(round_progress) {
                emit_notice(notice, llm_messages, tx, abort, flag).await?;
            }
            // 新读取/验证事实与真实修改均结束只读空转段，失败写入不能清零。
            guards.observe_tool_calls(&result.tool_calls, new_information || workspace_changed);
            let mut repeated = None;
            let mut semantic_break = None;
            // ===== 语义熔断登记(HB-2):看输出的实质变化,参数可以每轮都变 =====
            // 本轮改变了产物时，轮内操作跨版本，不把这些结果归入同一版本重复窗口。
            if !workspace_changed {
                for e in &outcome.outputs {
                    let output_fp = progress::result_fingerprint(&e.call.name, &e.output);
                    let repeat_fp = if task_progress.is_some() {
                        crate::utils::loop_guard::fnv1a_hash(&[
                            &e.call.name,
                            &e.call.arguments,
                            &output_fp.to_string(),
                        ])
                    } else {
                        crate::utils::loop_guard::fnv1a_hash(&[&e.call.name, &e.call.arguments])
                    };
                    if loop_guard.record(repeat_fp) && repeated.is_none() {
                        repeated = Some((e.call.name.clone(), loop_guard.count_of(repeat_fp)));
                    }
                    let fp = if task_progress.is_some()
                        && (crate::tools::tool_sets::is_workspace_readonly_tool(&e.call.name)
                            || matches!(e.call.name.as_str(), "bash" | "exec_log_read"))
                    {
                        output_fp
                    } else {
                        crate::utils::loop_guard::semantic_fingerprint(
                            &e.call.name,
                            &e.output.to_string(),
                            &e.call.arguments,
                        )
                    };
                    // SKY-6 第 4 项:纯读工具按整窗阈值判定(少量文件反复读是任务常态)。
                    let readonly_class =
                        crate::tools::tool_sets::is_workspace_readonly_tool(&e.call.name);
                    let hit = semantic_guard.record_classified(&e.call.name, fp, readonly_class);
                    if semantic_break.is_none() {
                        semantic_break = hit;
                    }
                }
            }

            // ===== 轮末判定(7 类停止条件;顺序见 guard.rs)=====
            // 两阶段:token 预算的提醒事件先发出,步骤墙钟再采样 elapsed——
            // 与抽取前「先 await token warn,再取墙钟」的时点一致。
            let mut evaluation = guards.evaluate_token(
                session_id,
                total_usage.prompt_tokens + total_usage.completion_tokens,
                round,
            );
            emit_notices(&mut evaluation.notices, llm_messages, tx, abort, flag).await?;
            if evaluation.stop.is_none() {
                evaluation = guards.evaluate_rest(
                    session_id,
                    RoundFacts {
                        round,
                        elapsed: loop_started.elapsed(),
                        used_tokens: total_usage.prompt_tokens + total_usage.completion_tokens,
                        semantic_break: semantic_break.take(),
                        repeated,
                    },
                );
                emit_notices(&mut evaluation.notices, llm_messages, tx, abort, flag).await?;
            }
            if let Some(stop) = evaluation.stop {
                let (title, detail) = stop.event();
                send_event(
                    step_evt(title, Some(detail.to_string()), None, None),
                    tx,
                    abort,
                    flag,
                )
                .await?;
                // 预算/轮次收尾用本轮正文;墙钟/只读/无进展承诺「带着已有产出」,
                // 本轮只有工具调用时回退到最近一次非空正文。
                let content = match stop.kind {
                    LoopStopKind::StepBudget
                    | LoopStopKind::Readonly
                    | LoopStopKind::NoProgress => {
                        budget_stop_content(result.content, &last_non_empty_content)
                    }
                    LoopStopKind::TokenBudget
                    | LoopStopKind::RoundLimit
                    | LoopStopKind::Semantic
                    | LoopStopKind::RepeatedCall => result.content,
                };
                let mut stopped = ExecutorResult::stopped(
                    content,
                    result.finish_reason,
                    std::mem::take(self_heals),
                    stop,
                );
                stopped.reasoning = combined_reasoning;
                return Ok(stopped);
            }
            // SKY-8:集成主读满阈值后提醒一次「梳理接口与验收条件」。放在所有终止闸门之后:
            // 本轮若已被预算/守卫收尾,提醒没有意义;未收尾则注入给下一轮模型请求。
            if let Some(after) = shard_nudge_after {
                if !shard_nudged && shard_reads >= after {
                    shard_nudged = true;
                    llm_messages.push(LlmMessage::plain(
                        "user",
                        crate::services::task_core::prompt_consts::SHARD_READ_FIRST_NUDGE,
                    ));
                    send_event(
                    step_evt(
                        "分片读取提醒",
                        Some(format!(
                            "已累计 {shard_reads} 次 fs_read:建议先用 fs_inline_html 写出入口骨架,再继续核对剩余分片"
                        )),
                        None,
                        None,
                    ),
                    tx,
                    abort,
                    flag,
                )
                .await?;
                }
            }
        }
    })
}

/// 验收与修复继续沿用原循环预算；没有工具的“准备交付”轮也必须检查。
#[allow(clippy::too_many_arguments)]
async fn repair_budget_stop(
    guards: &mut GuardState,
    session: &str,
    usage: &TokenUsage,
    round: usize,
    started: std::time::Instant,
    messages: &mut Vec<LlmMessage>,
    tx: &tokio::sync::mpsc::Sender<SseEvent>,
    abort: &tokio::sync::watch::Receiver<bool>,
    flag: &AbortFlag,
) -> Result<Option<LoopStop>, EngineError> {
    let used = usage.prompt_tokens + usage.completion_tokens;
    let mut evaluation = guards.evaluate_token(session, used, round);
    emit_notices(&mut evaluation.notices, messages, tx, abort, flag).await?;
    if evaluation.stop.is_none() {
        evaluation = guards.evaluate_rest(
            session,
            RoundFacts {
                round,
                elapsed: started.elapsed(),
                used_tokens: used,
                semantic_break: None,
                repeated: None,
            },
        );
        emit_notices(&mut evaluation.notices, messages, tx, abort, flag).await?;
    }
    Ok(evaluation.stop)
}

/// 发一条守卫提醒:只读/无进展会把提醒文本回灌给模型(先回灌再发事件,
/// 与抽取前顺序一致);token 预算 warn 档只有事件。
async fn emit_notice(
    notice: GuardNotice,
    llm_messages: &mut Vec<LlmMessage>,
    tx: &tokio::sync::mpsc::Sender<SseEvent>,
    abort: &tokio::sync::watch::Receiver<bool>,
    flag: &AbortFlag,
) -> Result<(), EngineError> {
    if let Some(text) = notice.nudge_text() {
        llm_messages.push(LlmMessage::plain("user", text));
    }
    let (title, detail) = notice.event();
    send_event(step_evt(title, Some(detail), None, None), tx, abort, flag).await?;
    Ok(())
}

/// 按顺序发出阶段内的全部提醒(两阶段判定共用;drain 避免调用方再管所有权)。
async fn emit_notices(
    notices: &mut Vec<GuardNotice>,
    llm_messages: &mut Vec<LlmMessage>,
    tx: &tokio::sync::mpsc::Sender<SseEvent>,
    abort: &tokio::sync::watch::Receiver<bool>,
    flag: &AbortFlag,
) -> Result<(), EngineError> {
    for notice in notices.drain(..) {
        emit_notice(notice, llm_messages, tx, abort, flag).await?;
    }
    Ok(())
}
