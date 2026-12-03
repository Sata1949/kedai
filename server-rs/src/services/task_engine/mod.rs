// 任务引擎(批次 4 六模式):模式执行器底座 + legacy 派发 + 五模式执行器实现。
// 设计依据 docs/功能.md:
// - 复用聊天引擎 execute_generation/run_tool_loop,不建影子 sessions 行;
// - runs 互斥只在 AgentEngine::run() 内登记,直调 run_tool_loop 天然绕开,
//   任务级互斥由 TaskService 的 cancel token 机制承担(register_cancel 在
//   TaskService::run/approve 内完成,本模块沿用其 cancel 接收端与 token);
// - multi/team/custom 执行器于批次 4.3b 填入同一 ModeExecutor 缝。
// 模块地图:
//   context.rs   TaskRunContext(目标/设置快照/执行者/取消通道)
//   sink.rs      引擎事件 → 任务事件桥(mpsc + drain,kind=agent_status)
//   executor.rs  ModeExecutor trait(产出 TaskTerminal 终态值 + usage)
//   solo.rs      单主 agent 工具自循环(run_agent_loop 共享骨架:solo/multi/team 复用)
//   multi.rs     solo 主循环 + 子 agent 工具化(agentgo 链路)
//   plan.rs      只规划不执行(planned 待批准)+ 批准续跑执行器(ApprovedPlanExecutor)
//   team.rs      自动拓扑多主 agent 并行 + 审计终审升华
//   custom.rs    AgentFlowConfig 步骤序列轻量执行器
//   legacy.rs    三段式(规划/逐步/汇总)执行器:自原三段式后台执行主体机械搬迁
//   followup.rs  终态追加指令执行器:自原 followup 后台执行主体机械搬迁
//   retry.rs     空输出/规划分级重试算法(批次 4.2 自 task_service 上移)
//   parse.rs     计划 JSON 解析(批次 4.2 自 task_service 上移)
//   esm_boundary.rs 单文件交付的 ESM/模块边界判定(SKY-10)
pub(crate) mod attachments;
pub(crate) mod browser_verify;
pub(crate) mod context;
pub(crate) mod custom;
pub(crate) mod delivery;
pub(crate) mod esm_boundary;
pub(crate) mod executor;
pub(crate) mod flow_call;
pub(crate) mod followup;
pub(crate) mod legacy;
pub(crate) mod multi;
pub(crate) mod parse;
pub(crate) mod plan;
pub(crate) mod retry;
pub(crate) mod runtime_check;
pub(crate) mod sink;
pub(crate) mod solo;
pub(crate) mod team;
pub(crate) mod team_audit;
pub(crate) mod tool_policy;
pub(crate) mod verification;
pub(crate) mod wiring;

use crate::agents::engine::AgentEngine;
use crate::models::types::{TaskEventKind, TaskRecord, TaskRunMode, TaskStatus, TaskStep};
use crate::services::settings_service::RuntimeSettings;
use crate::services::task_core::{TaskBackend, TaskTerminal};
use context::TaskRunContext;
use custom::CustomExecutor;
use executor::ModeExecutor;
use followup::{FollowupExecutor, FollowupParams};
use legacy::LegacyExecutor;
use multi::MultiExecutor;
use plan::{ApprovedPlanExecutor, PlanExecutor};
use solo::SoloExecutor;
use std::sync::Arc;
use std::time::{Duration, Instant};
use team::TeamExecutor;
use tokio::sync::watch;
use tracing::Instrument;

/// 判定任务目标是否明显属于「纯只读分析/审计/排查/问答」(无写盘或修改意图)。
///
/// 用于放宽两个只针对「应产出文件」的编码任务护栏:
/// 1) solo 模式的 `readonly_guard`(避免纯代码审计在读满 8/16 个文件后被催落盘或熔断);
/// 2) `apply_file_delivery_gate` 的「未声明必需文件时零改动降 Partial」弱门槛
///    (仍保留显式 `required` 必需文件检查,不削弱有明确产物契约的交付验证)。
pub(crate) fn is_readonly_analysis_goal(goal: &str) -> bool {
    let lower = goal.to_ascii_lowercase();
    let has_read_intent = [
        "分析",
        "审计",
        "审查",
        "检查",
        "查看",
        "排查",
        "调研",
        "梳理",
        "总结",
        "解释",
        "评估",
        "对比",
        "诊断",
        "找出问题",
        "得出问题",
        "列出问题",
        "看看",
        "review",
        "audit",
        "analyze",
        "inspect",
        "explain",
        "diagnose",
        "investigate",
        "summarize",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if !has_read_intent {
        return false;
    }
    let has_write_intent = [
        "修复",
        "修改",
        "改写",
        "重构",
        "实现",
        "新建",
        "创建",
        "编写",
        "生成",
        "写入",
        "更新",
        "替换",
        "删除",
        "移除",
        "补齐",
        "落地",
        "改造",
        "交付",
        "产出文件",
        "fix",
        "implement",
        "create",
        "write",
        "edit",
        "modify",
        "refactor",
        "patch",
        "delete",
        "add ",
        "build ",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    !has_write_intent
}

/// 连续只读工具调用上限(TMR-5,2026-10-19;单一出处)。
///
/// 口径 = **工具调用数**而非轮数:真实模型可能在一轮里并发几十个 `fs_read`
/// (审计实测一次响应 40 个),按轮计数会漏掉最典型的探索空转形态。
/// 达到 8 次先追加一次「先落盘」提醒并清零;再次达到 8 次则中止本步。
/// 只对「本轮确有工作区写工具」的任务循环启用(见 `run_tool_loop`),聊天/审计/子 agent
/// 的只读工具面不会触发。
pub(crate) const TASK_READONLY_STREAK_LIMIT: usize = 8;

/// 连续「没有写入本主声明文件」的轮数上限(P0-2,2026-10-22;单一出处)。
///
/// 为什么需要:2026-10-21 team 实测里,主 agent 写出交付物后继续用 `bash` 写探针
/// 脚本做自检,单主跑到 234 轮/139 轮仍不收敛;只读守卫把 `bash` 归为写类而清零,
/// 语义熔断又因每轮命令/输出各不相同抓不住。本守卫只认「成功写入本主声明文件」,
/// 连续 N 轮没有这种写入就带已有产出收尾。16 轮给正常「写—读回—小修」留余量,
/// 同时能在自检空转的早期止损(远早于单步 3600 秒预算)。
pub(crate) const TASK_NO_PROGRESS_LIMIT: usize = 16;

/// 集成主累计成功 `fs_read` 次数达到该值后提醒「先写入口骨架」(SKY-8,2026-10-24)。
///
/// 为什么需要:依赖汇点主豁免只读/无进展两道计数守卫(总装必须先读分片),但
/// 2026-10-24 全题复跑里总装主 201 次读、0 次写,把 1719s 全花在核对分片上。
/// 与只读守卫同阈值(8):只提醒一次,不熔断;步骤墙钟与团队份额仍是上限。
pub(crate) const TASK_SHARD_READ_NUDGE: usize = 8;

/// 任务侧工具循环的两道限制(提交 3 · D3),单一出处:单步墙钟预算与语义熔断三值。
///
/// 为什么在引擎侧集中算:两个装配点(solo 主循环与 custom 工具节点)必须**同口径**——
/// 各写一份必然漂移;而"哪些设置项对应哪些引擎参数"是任务引擎的知识,不是宿主的。
///
/// 返回 `(step_budget, semantic_guard)`:
///   - `step_budget`:`task_step_budget_secs == 0` → `None`(关);否则 `Some(Duration)`;
///   - `semantic_guard`:**恒`Some`**——任务侧只收不放,经
///     [`crate::utils::loop_guard::clamp_for_task`] 把用户三值压到任务上限
///     (窗口 ≤8 / 同工具次数 ≤4 / 去重 ≤2;`0` = 关闭位原样保持)。
///     注意语义:用户把窗口设得比上限更**紧**时按用户的(那是合法的收紧请求),
///     把它设得更松时按上限——绝不能把聊天侧的宽松值当任务侧许可。
pub(crate) fn task_loop_limits(
    settings: &RuntimeSettings,
) -> (Option<Duration>, Option<(usize, usize, usize)>) {
    let budget = (settings.task_step_budget_secs > 0)
        .then(|| Duration::from_secs(u64::from(settings.task_step_budget_secs)));
    let guard = crate::utils::loop_guard::clamp_for_task(
        settings.loop_guard_semantic_window as usize,
        settings.loop_guard_semantic_min_calls as usize,
        settings.loop_guard_semantic_max_distinct as usize,
    );
    (budget, Some(guard))
}

/// 任务级总预算的到点判定(纯函数,PRODCAP-2):`deadline = None`(总预算关)恒 false。
/// 消费点 = 多步执行器启动新步骤/节点/子目标前的守卫(到点不再启动,复用既有收尾路径)。
pub(crate) fn deadline_exhausted(deadline: Option<std::time::Instant>) -> bool {
    deadline.is_some_and(|d| std::time::Instant::now() >= d)
}

/// 单步墙钟预算与任务级截止期取小(PRODCAP-2):deadline 存在时,本步预算不得超过
/// 「距截止期的剩余时间」(`saturating` 到 0——到点后本步以零预算走引擎既有
/// 「带产出收尾」路径,不制造失败)。base 为 None(单步关)时以剩余时间为本步预算。
/// 两条预算都不设 = None(行为逐字节不变)。
pub(crate) fn effective_step_budget(
    base: Option<Duration>,
    deadline: Option<Instant>,
) -> Option<Duration> {
    match deadline {
        None => base,
        Some(d) => {
            let remaining = d.saturating_duration_since(std::time::Instant::now());
            Some(base.map_or(remaining, |b| b.min(remaining)))
        }
    }
}

/// 团队任务执行阶段的截止期(TMR3-4,单一出处):
/// `min(任务总预算截止期, now + task_team_budget_secs)`。
///
/// 返回 `(有效截止期, 是否由团队预算绑定)`:
///   - `team_budget_secs == 0` → 原样返回 `(task_deadline, false)`,不引入新闸
///     (0 = 用户显式关闭团队预算);
///   - 两者都有时取更早的一个;团队预算更早则 `true`,供文案区分
///     「团队总预算用尽」与「任务总预算用尽」。
///
/// 起算点在 **规划完成后**(见 `team::run_inner`):规划自身有 3×300s 的重试上限,
/// 把规划时间算进执行预算是另一层语义,会让 1200s 的默认值被规划吃掉大半。
pub(crate) fn team_deadline(
    task_deadline: Option<Instant>,
    team_budget_secs: u32,
) -> (Option<Instant>, bool) {
    if team_budget_secs == 0 {
        return (task_deadline, false);
    }
    let team = Instant::now() + Duration::from_secs(u64::from(team_budget_secs));
    match task_deadline {
        Some(d) if d <= team => (Some(d), false),
        _ => (Some(team), true),
    }
}

/// 任务引擎:持有任务后端与聊天引擎,按 task_mode 派发后台执行。
/// 轻量句柄(两个 Arc),在 TaskService::run/approve 处即时构造,无状态。
pub struct TaskEngine {
    svc: Arc<dyn TaskBackend>,
    engine: Arc<AgentEngine>,
}

impl TaskEngine {
    pub(crate) fn new(svc: Arc<dyn TaskBackend>, engine: Arc<AgentEngine>) -> Arc<Self> {
        Arc::new(TaskEngine { svc, engine })
    }

    /// 模式派发入口(run):spawn 后台执行;cancel/token 沿用 TaskService 已登记的本轮执行。
    pub(crate) fn run_mode(
        self: &Arc<Self>,
        task: &TaskRecord,
        cancel: watch::Receiver<bool>,
        token: u64,
    ) {
        let executor: Box<dyn ModeExecutor> = match task.task_mode {
            TaskRunMode::Legacy => Box::new(LegacyExecutor::new(self.svc.clone())),
            TaskRunMode::Solo => Box::new(SoloExecutor::new(self.svc.clone(), self.engine.clone())),
            TaskRunMode::Plan => Box::new(PlanExecutor::new(self.svc.clone())),
            TaskRunMode::Multi => {
                Box::new(MultiExecutor::new(self.svc.clone(), self.engine.clone()))
            }
            TaskRunMode::Team => Box::new(TeamExecutor::new(self.svc.clone(), self.engine.clone())),
            TaskRunMode::Custom => {
                Box::new(CustomExecutor::new(self.svc.clone(), self.engine.clone()))
            }
        };
        // TMR-3 文件交付门槛:只有「工具自循环 + 预期产出文件」的模式适用。
        // Legacy 无工具、Plan 本轮只规划、Custom 是用户自定义文本流,均不强制。
        let enforce_file_delivery = matches!(
            task.task_mode,
            TaskRunMode::Solo | TaskRunMode::Multi | TaskRunMode::Team
        );
        // 能力位显式传入(ATTFIX-5):Legacy 是三步纯文本生成,其余五个模式都走
        // 工具自循环。**不能从 task_mode 反推**——followup / approve 续跑会用别的
        // 执行器,那时 task_mode 记录的仍是任务当初怎么跑的(见 run_followup）。
        let executor_has_tools = !matches!(task.task_mode, TaskRunMode::Legacy);
        self.spawn_run(
            task,
            executor,
            None,
            cancel,
            token,
            enforce_file_delivery,
            executor_has_tools,
        );
    }

    /// followup(终态追加指令)派发入口:goal 由 TaskService 组装为「原目标 +
    /// 上轮 result + 追加指令」;params 携带消息文本与 append/replace 语义。
    /// 收尾由 FollowupExecutor 返回 TaskTerminal::Followup,引擎统一落库。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_followup(
        self: &Arc<Self>,
        task: &TaskRecord,
        goal: String,
        params: FollowupParams,
        cancel: watch::Receiver<bool>,
        token: u64,
    ) {
        let executor: Box<dyn ModeExecutor> = Box::new(FollowupExecutor::new(
            self.svc.clone(),
            self.engine.clone(),
            params,
        ));
        // 追加指令可以只回答文字(不产出文件),不做文件交付门槛。
        // 但 **FollowupExecutor 走 run_agent_loop,工具齐全**(ATTFIX-5):能力位必须是
        // true。legacy 任务续跑时若按 task_mode 推断会得到 false,模型便被告知
        // 「本模式没有文件读取工具」,而它其实能读——提示词在说谎。
        self.spawn_run(task, executor, Some(goal), cancel, token, false, true);
    }

    /// approve 续跑入口(plan 模式批准后):**只认已批准计划,不按 task_mode 派发**——
    /// 续跑语义是「按已批准计划执行」,若按 Plan 派发会再规划一遍回到 planned
    /// 死循环(批次 4.3 回归)。
    ///
    /// `exec_mode`(2026-09-17)是用户在批准界面选的**本次执行方式**,只作用于本轮续跑
    /// (不改 tasks.task_mode,那记录的是任务当初怎么产出计划):
    ///   - ApprovedPlan(默认)→ ApprovedPlanExecutor 逐步骤执行(每步独立
    ///     run_agent_loop + SUMMARIZER_PROMPT 汇总),即改造前行为;
    ///   - Solo/Multi/Team/Custom → 对应现有执行器,以 goal(目标 + 已批准计划)
    ///     作整体上下文自行组织执行。其中 **team/custom 会用自己的规划/流程重写
    ///     tasks.plan**——这是模式语义(team 自己分工、custom 按流程库执行),
    ///     已批准计划不丢失,仍在 goal 里作为权威上下文下发。
    ///
    /// goal 为「目标 + 已批准计划」组合文本。
    pub(crate) fn run_approved(
        self: &Arc<Self>,
        task: &TaskRecord,
        goal: String,
        plan: Vec<TaskStep>,
        exec_mode: crate::models::types::TaskApproveExecMode,
        cancel: watch::Receiver<bool>,
        token: u64,
    ) {
        use crate::models::types::TaskApproveExecMode as M;
        // TMR-3:批准后续跑里,只有实际走工具自循环且预期产出文件的执行方式才校验。
        // 注意不能用 task.task_mode 判断——批准后的任务行仍是 Plan。
        let enforce_file_delivery =
            matches!(exec_mode, M::ApprovedPlan | M::Solo | M::Multi | M::Team);
        let executor: Box<dyn ModeExecutor> = match exec_mode {
            M::ApprovedPlan => {
                if plan.is_empty() {
                    // 防御兜底:无计划可逐步执行时退化为纯 goal 续跑(approve 已拒绝空计划)
                    Box::new(SoloExecutor::new(self.svc.clone(), self.engine.clone()))
                } else {
                    Box::new(ApprovedPlanExecutor::new(
                        self.svc.clone(),
                        self.engine.clone(),
                        plan,
                    ))
                }
            }
            M::Solo => Box::new(SoloExecutor::new(self.svc.clone(), self.engine.clone())),
            M::Multi => Box::new(MultiExecutor::new(self.svc.clone(), self.engine.clone())),
            M::Team => Box::new(TeamExecutor::new(self.svc.clone(), self.engine.clone())),
            M::Custom => Box::new(CustomExecutor::new(self.svc.clone(), self.engine.clone())),
        };
        self.spawn_run(
            task,
            executor,
            Some(goal),
            cancel,
            token,
            enforce_file_delivery,
            // 批准续跑的四个分支全部走 run_agent_loop(ApprovedPlan 逐步 + Solo/Multi/
            // Team/Custom 整体),工具齐全(ATTFIX-5)。
            true,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_run(
        self: &Arc<Self>,
        task: &TaskRecord,
        executor: Box<dyn ModeExecutor>,
        goal: Option<String>,
        cancel: watch::Receiver<bool>,
        token: u64,
        enforce_file_delivery: bool,
        executor_has_tools: bool,
    ) {
        let this = Arc::clone(self);
        let task = task.clone();
        // span 不跨 tokio::spawn 自动继承:显式建 span + `.instrument(...)` 闭合。
        // 任务执行的两条入口(run / 批准续跑)都汇到此处,挂上 taskId 后执行器内
        // (含 service 层)所有日志自动携带该字段;若调用链源自 HTTP 请求,父链还含
        // http_request span,requestId 随之穿透。既有手工传参(task.id)保持不变。
        let run_span = tracing::info_span!("task_run", taskId = task.id.as_str());
        crate::models::data_activity::spawn(
            async move {
                this.run_inner(
                    task,
                    executor,
                    goal,
                    cancel,
                    token,
                    enforce_file_delivery,
                    executor_has_tools,
                )
                .await;
            }
            .instrument(run_span),
        );
    }

    // 参数偏多的原因与 spawn_run 相同:全是「本次派发的事实」(执行器、目标、取消、
    // token、两个策略位),没有可归并的同类项;拆结构体只会把调用点摊得更散。
    #[allow(clippy::too_many_arguments)]
    async fn run_inner(
        self: Arc<Self>,
        task: TaskRecord,
        executor: Box<dyn ModeExecutor>,
        goal: Option<String>,
        cancel: watch::Receiver<bool>,
        token: u64,
        enforce_file_delivery: bool,
        executor_has_tools: bool,
    ) {
        // 工作区作用域(编码通道批次 1;任务模式 D1 起「未绑定」也有作用域):绑定工作区
        // 的任务用它;**未绑定的任务改用任务级 scratch 目录**——否则 bash 的缺省 cwd 会
        // 回落到用户数据目录,「产出一份文档」类任务就会在用户真实数据里留垃圾文件
        //(2026-09 实测:一轮 77 条命令 / 12 个垃圾文件 / 中文重定向乱码重试)。
        // 目录不可用(绑定的工作区失效 / scratch 建不出来)时**不降级为 None**——降级会让
        // bash 的 cwd 回落到数据目录去动用户真实数据,这里宁可让任务以明确错误终止。
        let workspace: Result<Option<String>, String> = match task
            .workspace
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(w) => Ok(Some(w.to_string())),
            None => self
                .svc
                .scratch_dir_for(&task.id)
                .map(|d| Some(d.to_string_lossy().into_owned())),
        };
        let scope = match workspace.and_then(|ws| {
            crate::tools::workspace_guard::scope_for_task_with_authorization(
                ws.as_deref(),
                task.tool_authorization,
            )
        }) {
            Ok(scope) => scope,
            Err(e) => {
                finalize_with_cancel(
                    self.svc.as_ref(),
                    &task.id,
                    token,
                    TaskTerminal::Failed { error: Some(e) },
                    &cancel,
                );
                return;
            }
        };
        let settings = self.svc.task_settings();
        // TMR-3 文件交付门槛:只有「显式绑定工作区」的任务才视为预期有文件产出。
        // 未绑定任务用 scratch 跑,既可能是文件任务也可能是纯文本任务(研究/问答),
        // 强制要求文件变更会误伤后者;因此把「绑定工作区」作为用户的显式意图信号。
        // 策略层面再排除「allowlist 且白名单不含写工具」——那种任务根本没有写能力,
        // 判它没产物只会制造假 partial。
        let workspace_bound = task
            .workspace
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        let writes_possible = settings.task_tool_policy != "allowlist"
            || settings
                .task_tool_allowlist
                .iter()
                .any(|n| crate::tools::tool_sets::is_workspace_write_tool(n));
        let file_delivery_required = enforce_file_delivery && workspace_bound && writes_possible;
        // 执行前基线:台账是任务终身累计,必须比较「执行后 - 执行前」才是本轮产物。
        let change_baseline = file_delivery_required.then(|| self.svc.file_change_count(&task.id));
        // 任务级连接(A 批 B1):随上下文下传,供工具循环参数装配回退;
        // 第三级回退 = 任务模式默认连接(TM-SET-1),失效时软回退默认连接
        // (仅任务模式消费;roleplay 引擎不经本上下文)。
        let connection_id = task
            .connection_id
            .clone()
            .or_else(|| crate::services::settings_service::task_mode_default_connection(&settings));
        let vision = match self
            .engine
            .resolve_connector(connection_id.as_deref())
            .await
        {
            Ok((connector, _)) => connector.capabilities().supports_vision,
            Err(error) => {
                self.svc.finalize_terminal(
                    &task.id,
                    token,
                    TaskTerminal::Failed { error: Some(error) },
                    *cancel.borrow(),
                );
                return;
            }
        };
        // 任务级总预算截止期(PRODCAP-2):0 = 关(None,行为逐字节不变);否则从本轮
        // 执行起点起算——到点后多步执行器不再启动新步骤/节点/子目标,在跑步由
        // `effective_step_budget` 收窄后的步骤预算收口(见两函数文档)。
        let deadline = (settings.task_total_budget_secs > 0).then(|| {
            std::time::Instant::now()
                + Duration::from_secs(u64::from(settings.task_total_budget_secs))
        });
        // 任务目标就是 title(创建接口没有 goal 字段);这里先留一份供终态交付门槛
        // 判定「单文件交付」等目标级要求,再把目标移入执行上下文。
        let goal_text = goal.clone().unwrap_or_else(|| task.title.clone());
        // 任务附件(ATTACH-1):把附件清单拼进目标,六模式共用这一个入口——
        // 否则模型只知道有任务、不知道作用域里还躺着用户给的文件。
        // 无附件时逐字节不变(见 `attachments::with_attachments` 的短路)。
        let goal_text = match self.svc.list_task_attachments(&task.id) {
            Ok(list) if !list.is_empty() => attachments::with_attachments(
                &goal_text,
                &list,
                vision,
                // 由派发点按**实际执行器**传入(ATTFIX-5),不按 task_mode 反推:
                // legacy 任务续跑走的是 FollowupExecutor(工具齐全),按 task_mode
                // 推断会告诉模型「本模式没有文件读取工具」——提示词在说谎。
                executor_has_tools,
            ),
            Ok(_) => goal_text,
            Err(e) => {
                tracing::warn!(
                    task_id = task.id.as_str(),
                    "读取附件清单失败,目标不含附件段: {e}"
                );
                goal_text
            }
        };
        // 在任何模型/入口预置之前冻结用户契约并记待验；此后各步骤共用同一证据。
        let verification_scope = match scope.as_ref() {
            Some(scope) if settings.task_coding_bundle_enabled && executor_has_tools => {
                let prepared = self.svc.scratch_dir_for(&task.id).and_then(|scratch| {
                    let dir = verification::evidence_dir(&scratch);
                    verification::prepare_run(&dir, scope.workspace(), &goal_text)?;
                    Ok((dir, scope.clone()))
                });
                match prepared {
                    Ok(scope) => Some(scope),
                    Err(error) => {
                        self.svc.finalize_terminal(
                            &task.id,
                            token,
                            TaskTerminal::Failed { error: Some(error) },
                            *cancel.borrow(),
                        );
                        return;
                    }
                }
            }
            _ => None,
        };
        let ctx = TaskRunContext {
            task_id: task.id.clone(),
            token,
            goal: goal_text.clone(),
            settings,
            executor_id: task.executor_id.clone(),
            character_id: task.character_id.clone(),
            cancel: cancel.clone(),
            connection_id,
            scope,
            deadline,
            // 三档授权(2026-11-06):未绑定工作区的任务没有 scope,档位仍要下传
            tool_authorization: task.tool_authorization,
        };
        // 单一收尾出口(批次 B 依赖倒置):执行器返回终态值,引擎按值分派落库;
        // Err 分支兜底为 Failed(ended_by_cancel 以取消通道求值)。收尾判定所需的
        // 取消态在此处快照,消费方不得再次 borrow。
        match executor.run(ctx).await {
            Ok((mut terminal, usage)) => {
                tracing::info!(
                    task_id = task.id.clone(),
                    mode = task.task_mode.as_str(),
                    total_tokens = usage.total_tokens,
                    "任务模式执行完成"
                );
                // 编码验收门槛独立于是否要求本轮产出文件。预算早停不启动新浏览器，只按已有证据收尾。
                let mut handled_verification = false;
                if let Some((dir, scope)) = verification_scope {
                    if !*cancel.borrow()
                        && matches!(
                            terminal,
                            TaskTerminal::Complete { .. } | TaskTerminal::Followup { .. }
                        )
                    {
                        let record =
                            verification::load_current(&dir, scope.workspace(), &goal_text);
                        handled_verification =
                            record.browser_required || record.artifact_version.is_some();
                        if handled_verification {
                            self.svc.set_runtime_issues(&task.id, token, &record.issues);
                        }
                        verification::apply_terminal_gate(&mut terminal, &record);
                    }
                }
                // TMR-3/TMR-6:成功终态先过文件交付门槛,再落库——降级必须发生在
                // `finalize_terminal` 之前,否则用户看到的仍是 done。
                // TMR-6 起门槛多两项输入:最终 plan 的必需文件声明(TMR-4 写入)与
                // 磁盘上实际缺失的路径。plan 必须从库里重读:team 会在运行中重写 plan,
                // 执行前的 `task.plan` 是空的。
                let terminal = if let Some(baseline) = change_baseline {
                    let changed = self.svc.file_change_count(&task.id) > baseline;
                    let final_plan = self.svc.get(&task.id).map(|t| t.plan).unwrap_or_default();
                    let required = delivery::required_from_plan_for_goal(&final_plan, &goal_text);
                    let workspace = task.workspace.as_deref().map(std::path::Path::new);
                    let missing = workspace
                        .map(|ws| delivery::missing_files(ws, &required))
                        .unwrap_or_default();
                    // SKY-6 第 3 项 / SKY-1 确定性部分:声明交付物的内容体检
                    // (空文件/未替换 @@ 槽位/接线错误/单文件外链);
                    // 第 2 项:被守卫截断的步骤也要让门槛可见(防御未来模式漏标)。
                    let mut content_issues = workspace
                        .map(|ws| delivery::content_issues(ws, &required, &goal_text))
                        .unwrap_or_default();
                    // SKY-1 运行期闸门(SKY-9,2026-10-25):单文件交付在终态前用无头
                    // 浏览器加载最终入口,读应用自报的 ready/场景/地图状态。只对有
                    // 浏览器的机器生效;无浏览器时降级为「未判定」提示,不误判失败。
                    // 失败/结束类终态不跑:门槛本来就不会改写它们,白起一次浏览器。
                    let successful_terminal = matches!(
                        &terminal,
                        TaskTerminal::Complete { status, .. }
                            if matches!(status, TaskStatus::Done | TaskStatus::Partial)
                    );
                    if let (Some(ws), true, true) = (
                        workspace,
                        wiring::single_file_requested(&goal_text)
                            && !handled_verification
                            && !*cancel.borrow(),
                        successful_terminal,
                    ) {
                        let entry = delivery::pick_single_file_entry(ws, &required);
                        if let Some(entry) = entry.filter(|p| ws.join(p).is_file()) {
                            let outcome = runtime_check::probe(ws, &entry, &goal_text).await;
                            // SKY-9-L1:运行期问题随终态一起持久化,详情接口读列下发;
                            // 自检通过时也写空数组,保证本轮结论覆盖起跑时的清空值。
                            let runtime_issues: Vec<String> = outcome
                                .issues
                                .iter()
                                .map(|issue| format!("{entry}:{issue}"))
                                .collect();
                            if !runtime_issues.is_empty() {
                                content_issues.extend(runtime_issues.iter().cloned());
                            }
                            self.svc
                                .set_runtime_issues(&task.id, token, &runtime_issues);
                            if !outcome.notes.is_empty() {
                                self.svc.emit_event(
                                    TaskEventKind::Status,
                                    &task.id,
                                    None,
                                    None,
                                    Some(outcome.notes.join(";")),
                                );
                            }
                        }
                    }
                    // SKY-1 交付卫生:根目录未声明的临时脚本只作提示,不降终态。
                    let hygiene = workspace
                        .map(|ws| delivery::hygiene_issues(ws, &required))
                        .unwrap_or_default();
                    if !hygiene.is_empty() {
                        let head: Vec<&str> = hygiene.iter().take(5).map(String::as_str).collect();
                        let more = hygiene.len().saturating_sub(head.len());
                        self.svc.emit_event(
                            TaskEventKind::Status,
                            &task.id,
                            None,
                            None,
                            Some(format!(
                                "交付卫生提示:根目录有 {} 个未声明的临时/草稿文件({}){};建议清理后再交付。",
                                hygiene.len(),
                                head.join("、"),
                                if more > 0 {
                                    format!(" 等 {more} 个")
                                } else {
                                    String::new()
                                }
                            )),
                        );
                    }
                    let truncated = delivery::truncated_from_plan(&final_plan);
                    let gate_input = delivery::DeliveryGateInput {
                        required: &required,
                        missing: &missing,
                        content_issues: &content_issues,
                        truncated: &truncated,
                        changed,
                    };
                    // 仅调研/代码审计/问答类目标且未声明必需文件时,零文件改动属于正常交付,
                    // 不强行把 Done 降成 Partial 报红(仍校验必需文件与截断)。
                    let apply_gate = !(required.is_empty()
                        && !changed
                        && truncated.is_empty()
                        && is_readonly_analysis_goal(&goal_text));
                    let (terminal, downgraded) =
                        delivery::apply_file_delivery_gate(terminal, apply_gate, &gate_input);
                    if downgraded {
                        self.svc.emit_event(
                            TaskEventKind::Status,
                            &task.id,
                            None,
                            None,
                            Some(delivery::delivery_event_detail(&gate_input)),
                        );
                    }
                    terminal
                } else {
                    terminal
                };
                finalize_with_cancel(self.svc.as_ref(), &task.id, token, terminal, &cancel);
            }
            Err(e) => finalize_with_cancel(
                self.svc.as_ref(),
                &task.id,
                token,
                TaskTerminal::Failed { error: Some(e) },
                &cancel,
            ),
        }
    }
}

// 三条终态路径共用同一个取消快照边界。
fn finalize_with_cancel(
    sink: &dyn crate::services::task_core::TaskTerminalSink,
    task_id: &str,
    token: u64,
    terminal: TaskTerminal,
    cancel: &watch::Receiver<bool>,
) {
    let ended_by_cancel = *cancel.borrow();
    sink.finalize_terminal(task_id, token, terminal, ended_by_cancel);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_boundary_releases_watch_before_calling_sink() {
        use crate::services::task_core::TaskTerminalSink;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Mutex,
        };
        struct Sink {
            tx: watch::Sender<bool>,
            writable: AtomicBool,
            writer: Mutex<Option<std::thread::JoinHandle<()>>>,
        }
        impl TaskTerminalSink for Sink {
            fn finalize_terminal(&self, _: &str, _: u64, _: TaskTerminal, cancelled: bool) {
                assert!(!cancelled);
                let tx = self.tx.clone();
                let (done, wait) = std::sync::mpsc::channel();
                *self.writer.lock().unwrap() = Some(std::thread::spawn(move || {
                    tx.send(true).unwrap();
                    done.send(()).ok();
                }));
                // 模拟 stop 持 lifecycle 后写 watch：进入宿主时必须已释放读锁。
                // 超时也先返回宿主，让错误实现释放临时 Ref，避免测试永久挂死。
                self.writable.store(
                    wait.recv_timeout(Duration::from_secs(1)).is_ok(),
                    Ordering::SeqCst,
                );
            }
        }
        let (tx, rx) = watch::channel(false);
        let sink = Sink {
            tx,
            writable: AtomicBool::new(false),
            writer: Mutex::new(None),
        };
        finalize_with_cancel(&sink, "task", 1, TaskTerminal::Noop, &rx);
        sink.writer.lock().unwrap().take().unwrap().join().unwrap();
        assert!(
            sink.writable.load(Ordering::SeqCst),
            "终态调用仍持有 watch 读锁，会与 lifecycle 形成 ABBA"
        );
        assert!(*rx.borrow());
    }

    /// 最小配置 + `from_config` 构一份全默认设置(与设置加载/保存类测试同款;
    /// 不走 `serde_json::from_str("{}")`——连接类字段没有 serde default)。
    fn default_settings() -> RuntimeSettings {
        RuntimeSettings::from_config(&crate::config::test_config())
    }

    /// 预算映射:显式 1200 秒 = 开;0 = 关(None);到秒的换算不丢精度。
    #[test]
    fn task_loop_limits_maps_step_budget() {
        let mut s = default_settings();
        assert_eq!(
            task_loop_limits(&s).0,
            Some(Duration::from_secs(3600)),
            "缺省口径 = 3600 秒(TPROF-1)"
        );
        s.task_step_budget_secs = 1200;
        assert_eq!(
            task_loop_limits(&s).0,
            Some(Duration::from_secs(1200)),
            "显式 1200 秒按用户值"
        );
        s.task_step_budget_secs = 1;
        assert_eq!(
            task_loop_limits(&s).0,
            Some(Duration::from_secs(1)),
            "1 秒是合法值(测试靠它触发预算路径),不得被抬下限"
        );
        s.task_step_budget_secs = 0;
        assert_eq!(task_loop_limits(&s).0, None, "0 = 关");
    }

    /// 语义熔断钳制:宽松设置被压到任务上限;更紧的设置按用户的;0 保持关闭。
    #[test]
    fn task_loop_limits_clamps_semantic_guard() {
        let mut s = default_settings();
        // 默认三值(16/12/2)→ 任务上限(8/4/2)
        assert_eq!(
            task_loop_limits(&s).1,
            Some((
                crate::utils::loop_guard::TASK_MAX_SEMANTIC_WINDOW,
                crate::utils::loop_guard::TASK_MAX_SEMANTIC_MIN_CALLS,
                2
            )),
            "默认值在任务侧同样收紧"
        );
        // 用户把窗口设成 64(聊天侧允许的上限):任务侧仍得 8
        s.loop_guard_semantic_window = 64;
        s.loop_guard_semantic_min_calls = 12;
        s.loop_guard_semantic_max_distinct = 4;
        assert_eq!(
            task_loop_limits(&s).1.map(|g| g.0),
            Some(8),
            "宽松值不得溢出任务上限"
        );
        // 用户主动收紧(4/4/1)→ 按用户的
        s.loop_guard_semantic_window = 4;
        s.loop_guard_semantic_min_calls = 4;
        s.loop_guard_semantic_max_distinct = 1;
        assert_eq!(task_loop_limits(&s).1, Some((4, 4, 1)), "更紧按用户的");
        // 0 = 关闭本闸门:钳制必须原样保持,否则「关掉熔断」被静默推翻
        s.loop_guard_semantic_min_calls = 0;
        assert_eq!(
            task_loop_limits(&s).1.map(|g| g.1),
            Some(0),
            "0 必须保持关闭"
        );
    }

    /// 总预算关(None)→ 单步预算原样通过(行为逐字节不变,PRODCAP-2 的回归口)。
    #[test]
    fn effective_step_budget_is_identity_without_deadline() {
        assert_eq!(effective_step_budget(None, None), None);
        assert_eq!(
            effective_step_budget(Some(Duration::from_secs(1200)), None),
            Some(Duration::from_secs(1200))
        );
    }

    /// 截止期在时取 min(步骤预算, 剩余):剩余更小 → 用剩余(含精度容差);
    /// 步骤预算更小 → 原样用步骤预算;步骤预算关(None)→ 以剩余为本步预算;
    /// 截止期已过 → 饱和到 0(既有的「带产出收尾」在此立即生效,不 panic)。
    #[test]
    fn effective_step_budget_takes_min_with_deadline() {
        // 剩余(≈5s)小于步骤预算(10s):结果落在 (4s, 5s]
        let near = std::time::Instant::now() + Duration::from_secs(5);
        let by_remaining = effective_step_budget(Some(Duration::from_secs(10)), Some(near))
            .expect("deadline 在时必有值");
        assert!(
            by_remaining <= Duration::from_secs(5) && by_remaining > Duration::from_secs(4),
            "剩余更小应按剩余:{by_remaining:?}"
        );
        // 步骤预算(1s)小于剩余(≈1h):原样用步骤预算
        let far = std::time::Instant::now() + Duration::from_secs(3600);
        assert_eq!(
            effective_step_budget(Some(Duration::from_secs(1)), Some(far)),
            Some(Duration::from_secs(1)),
            "步骤预算更小不放大"
        );
        // 步骤预算关:以剩余为本步预算
        let by_remaining_only = effective_step_budget(None, Some(near)).expect("必有值");
        assert!(
            by_remaining_only <= Duration::from_secs(5)
                && by_remaining_only > Duration::from_secs(4),
            "单步关时以剩余为本步预算:{by_remaining_only:?}"
        );
        // 已过截止期:饱和 0
        let past = std::time::Instant::now() - Duration::from_secs(1);
        assert_eq!(
            effective_step_budget(Some(Duration::from_secs(10)), Some(past)),
            Some(Duration::ZERO),
            "到点饱和为 0,不得下溢"
        );
    }

    /// 截止期判定:关(None)→ 恒 false;未来 → false;已过(含恰好相等)→ true。
    #[test]
    fn deadline_exhausted_covers_none_past_and_future() {
        assert!(!deadline_exhausted(None), "总预算关:恒 false");
        assert!(
            !deadline_exhausted(Some(std::time::Instant::now() + Duration::from_secs(60))),
            "未到点:false"
        );
        assert!(
            deadline_exhausted(Some(std::time::Instant::now() - Duration::from_secs(1))),
            "已过:true"
        );
    }

    /// TMR3-4:团队预算 0 = 关,不得改变既有任务总预算截止期。
    #[test]
    fn team_deadline_zero_keeps_task_deadline() {
        let task = Some(std::time::Instant::now() + Duration::from_secs(60));
        assert_eq!(team_deadline(task, 0), (task, false));
        assert_eq!(team_deadline(None, 0), (None, false));
    }

    /// TMR3-4:两者都有时取更早;团队预算更早时标记为绑定(文案区分用)。
    #[test]
    fn team_deadline_takes_earlier_and_reports_binding() {
        let far_at = std::time::Instant::now() + Duration::from_secs(600);
        let far = Some(far_at);
        let (d, binding) = team_deadline(far, 10);
        assert!(binding, "团队预算更早应标记绑定");
        assert!(d.is_some_and(|d| d < far_at));

        let near = Some(std::time::Instant::now() + Duration::from_secs(5));
        let (d2, binding2) = team_deadline(near, 600);
        assert!(!binding2, "任务总预算更早时不应标记团队绑定");
        assert_eq!(d2, near);
    }
}
