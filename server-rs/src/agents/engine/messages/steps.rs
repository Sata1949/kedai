// 步骤派生:反思失败回退定位(retreat_to_generating_step)、步骤提示词视图
// (with_step_prompt)、按步骤派生生成参数(step_params_for)
// (自 build.rs 拆分迁入,纯代码移动,逻辑不变)
// 可见性说明:导出条目保持 pub(in crate::agents::engine),供 messages/mod.rs
// 以相同可见性再导出,可见范围与拆分前完全一致,未放宽。
use crate::models::types::{GenerationParams, LlmMessage, PlanStep};
use crate::parsing::macros::{expand_macros, MacroCtx};
use crate::tools::registry::ToolRegistry;

/// 反思失败回退:从 idx 往前找到最近一个「会生成内容」的 direct 步骤(下标)。
/// 跳过 generates=false 的步骤(如「理解意图」,不生成也不递增 attempt,不能作为重试锚点)。
/// 找不到返回 None。此函数保证反思重试必有界:回退后必然重新走 direct 生成分支 → attempt 递增。
pub(in crate::agents::engine) fn retreat_to_generating_step(
    steps: &[PlanStep],
    mut idx: usize,
) -> Option<usize> {
    while idx > 0 {
        idx -= 1;
        if steps[idx].action == "direct" && steps[idx].generates != Some(false) {
            return Some(idx);
        }
    }
    None
}

/// 草稿步「推理耗尽」提额判定(RPFLOW-1 实测回归):正文为空但已消耗 completion token
/// (预算被 reasoning 吃光,HTTP 200 + 空 `content`)时,给出翻倍后的输出上限;
/// 其余情况(有正文 / 未消耗 token / 已达封顶)返回 None。
/// 与 executor 的 `heal_budget_for` 同型:纯函数,便于单测边界。
pub(in crate::agents::engine) fn draft_heal_budget(
    content: &str,
    completion_tokens: i64,
    current_max_tokens: u32,
) -> Option<u32> {
    if !content.trim().is_empty() || completion_tokens <= 0 {
        return None;
    }
    crate::utils::retry::heal_budget_with_floor(
        current_max_tokens,
        crate::agents::planner::DRAFT_HEAL_MAX_TOKENS,
        crate::agents::planner::DRAFT_MAX_TOKENS,
    )
}

/// 自定义流程步骤消息视图:步骤级系统提示词(宏展开)作为尾部独立 system 消息追加,
/// 保持 `msgs[0]`(顶层 system)及整段早期历史前缀跨步骤逐字节不变(Prompt Cache 命中前提);
/// 无提示词时返回共享消息的克隆(不修改原数组,保证反思回退后视图可重建)。
///
/// POV-1:生成型 direct 步在 `[本步指令]` 之后再追加一次本轮人称锚定——存量
/// `data/agent_flows.json` 里的旧步骤文本不会自动更新,这一步保证「最后一条指令」
/// 始终是锚定,而不是旧文案里的「以角色自身视角」。草稿/反思/归档步不追加
/// (内部步骤,不面向用户)。
pub(in crate::agents::engine) fn with_step_prompt(
    base: &[LlmMessage],
    step: &PlanStep,
    mctx: &mut MacroCtx,
    pov_anchor: Option<&str>,
) -> Vec<LlmMessage> {
    let Some(tpl) = step.system_prompt.as_deref() else {
        return base.to_vec();
    };
    if tpl.trim().is_empty() {
        return base.to_vec();
    }
    let mut msgs = base.to_vec();
    let expanded = expand_macros(tpl, mctx);
    let mut step_body = format!("[本步指令]\n{expanded}");
    if step.action == "direct" && step.generates != Some(false) {
        if let Some(anchor) = pov_anchor.filter(|a| !a.trim().is_empty()) {
            step_body.push_str(&format!("\n\n{anchor}"));
        }
    }
    msgs.push(LlmMessage::plain("system", &step_body));
    msgs
}

/// 按步骤派生生成参数:温度/输出上限覆盖全局值;工具按步骤配置解析:
/// None=不使用工具、Some([])=全部工具、Some(list)=白名单。
/// 白名单名称已在流程保存阶段校验,此处只按注册表解析实际定义。
/// 白名单中的工具被视为已授权(白名单即授权语义),不再弹授权框。
/// 严格档(二维批次 6a)优先于上述配置:恒不下发工具 —— 见下方短路分支。
pub(in crate::agents::engine) fn step_params_for(
    params: &GenerationParams,
    step: &PlanStep,
    registry: &ToolRegistry,
) -> GenerationParams {
    let mut p = params.clone();
    if let Some(t) = step.temperature {
        p.temperature = t;
    }
    if let Some(m) = step.max_tokens {
        p.max_tokens = m;
    }
    // 节点级连接与工具轮次上限(二维批次 5b):与档位**无关**,严格档同样生效
    // (严格档只是不下发工具,连接仍决定这次调用走哪个 provider/模型)。
    // 连接解析统一在 `execute_generation` 里经 `AgentEngine::resolve_connector` 单点完成
    // ——聊天侧 custom 与任务侧 custom 因此共享同一分流,不各写一套。
    if let Some(id) = step.connection_ref() {
        p.connection_id = Some(id.to_string());
    }
    if let Some(rounds) = step.max_tool_rounds {
        p.max_tool_rounds = Some(rounds);
    }
    // 严格档 = 单次模型调用、不下发任何工具:清空工具相关参数后返回。
    // run_loop 的 custom 分支据 `step_params.tools.is_empty()` 走 execute_generation(单次),
    // 工具指南注入与 custom 变量回写也随之为空跳过 —— 任务侧 custom.rs 同一口径
    // (档位优先于 tools 配置;配置保留以便切回宽松档,编辑器已按此提示)。
    if step.is_strict() {
        p.tools = Vec::new();
        p.tool_choice = crate::models::types::ToolChoice::None;
        p.parallel_tool_calls = None;
        return p;
    }
    // 工作区工具族(fs_*)随工作区绑定下发,聊天侧没有工作区上下文 → 先在源头剔除:
    // 空名单等价于「全量定义」,不剔除就会让角色扮演的步骤看到 5 个注定报错的工具。
    let all_defs = crate::tools::tool_sets::exclude_task_context(
        crate::tools::tool_sets::exclude_workspace(registry.list_definitions()),
    );
    p.tools = match &step.tools {
        None => Vec::new(),
        Some(list) if list.is_empty() => all_defs,
        Some(list) => all_defs
            .into_iter()
            .filter(|t| list.iter().any(|n| n == &t.name))
            .collect(),
    };
    p.tool_choice = match step.tool_choice.as_deref().unwrap_or("auto") {
        "none" => crate::models::types::ToolChoice::None,
        "required" => crate::models::types::ToolChoice::Required,
        "function" => crate::models::types::ToolChoice::Function(
            step.tool_choice_function.clone().unwrap_or_default(),
        ),
        _ => crate::models::types::ToolChoice::Auto,
    };
    p.parallel_tool_calls = step.parallel_tool_calls;
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::planner::make_plan;
    use crate::agents::reflector::reflect;
    use crate::models::types::ToolDefinition;
    use serde_json::json;

    /// 反思失败回退必须落在「会生成内容」的 direct 步骤(regression:旧逻辑停在反思步骤本身
    /// 导致 attempt 永不递增、无限紧密循环,见 2026-08-06 日志 1ms 间隔的 reflect 洪流)。
    /// RPFLOW-1 计划改版后步骤序为 [草稿, 正文, 反思, 归档]——反思在 idx=2、
    /// 归档在 idx=3,两者回退都必须落在 idx=1 的正文步(generates=true)。
    #[test]
    fn retreat_lands_on_generating_step() {
        for mode in ["agent", "deep"] {
            let plan = make_plan("你好", mode);
            assert_eq!(
                retreat_to_generating_step(&plan.steps, 2),
                Some(1),
                "mode={mode}"
            );
            assert_eq!(
                retreat_to_generating_step(&plan.steps, 3),
                Some(1),
                "mode={mode}(从归档步回退)"
            );
        }
        // 无生成步骤可回退 → None(调用方应放弃反思而非死循环)
        let steps = vec![PlanStep {
            goal: "r".into(),
            action: "reflect".into(),
            generates: None,
            ..Default::default()
        }];
        assert_eq!(retreat_to_generating_step(&steps, 0), None);
        let steps = vec![PlanStep {
            goal: "理解".into(),
            action: "direct".into(),
            generates: Some(false),
            ..Default::default()
        }];
        assert_eq!(retreat_to_generating_step(&steps, 0), None);
    }
    /// 草稿步推理耗尽提额(2026-10-09 真实模型实测回归):只认「空正文 + 已消耗
    /// completion token」这一形态;封顶后不再重发(纯函数边界逐条钉住)。
    #[test]
    fn draft_heal_budget_only_when_reasoning_burned_the_budget() {
        use crate::agents::planner::{DRAFT_HEAL_MAX_TOKENS, DRAFT_MAX_TOKENS};
        // 空正文 + 已消耗 token(推理吃光预算)→ 翻倍(不低于 DRAFT_MAX_TOKENS)
        assert_eq!(
            draft_heal_budget("", 512, DRAFT_MAX_TOKENS),
            Some(DRAFT_MAX_TOKENS * 2)
        );
        assert_eq!(
            draft_heal_budget("  \n ", 3, DRAFT_MAX_TOKENS),
            Some(DRAFT_MAX_TOKENS * 2)
        );
        // 有正文 / 未消耗 token → 不提额(不是本防护的形态,别误重发)
        assert_eq!(draft_heal_budget("一段草稿", 512, DRAFT_MAX_TOKENS), None);
        assert_eq!(draft_heal_budget("", 0, DRAFT_MAX_TOKENS), None);
        // 已达封顶:翻倍还会撞顶 → None(与 heal_budget_with_floor 同口径)
        assert_eq!(draft_heal_budget("", 10, DRAFT_HEAL_MAX_TOKENS), None);
    }

    #[test]
    fn step_params_apply_tool_choice_and_parallel_calls() {
        let registry = ToolRegistry::new();
        registry.register(
            ToolDefinition {
                name: "read".into(),
                description: "读取".into(),
                parameters: json!({}),
            },
            std::sync::Arc::new(|_, _| Box::pin(async { Ok("ok".into()) })),
        );
        let base = GenerationParams {
            temperature: 1.0,
            top_p: 1.0,
            max_tokens: 100,
            stop: None,
            tools: Vec::new(),
            max_tool_rounds: None,
            tool_choice: crate::models::types::ToolChoice::Auto,
            connection_id: None,
            parallel_tool_calls: None,
            step_budget: None,
            semantic_guard: None,
            response_format: None,
            focused_action: false,
        };
        let step = PlanStep {
            tools: Some(vec!["read".into()]),
            tool_choice: Some("function".into()),
            tool_choice_function: Some("read".into()),
            parallel_tool_calls: Some(false),
            ..Default::default()
        };
        let params = step_params_for(&base, &step, &registry);
        assert_eq!(params.tools.len(), 1);
        assert_eq!(
            params.tool_choice,
            crate::models::types::ToolChoice::Function("read".into())
        );
        assert_eq!(params.parallel_tool_calls, Some(false));
    }

    /// 节点级连接与工具轮次上限(二维批次 5b)必须**穿透到生成参数**上——这是聊天侧
    /// `agent_mode=custom` 与任务侧 custom 共享同一分流的那一环:漏带上就退化成
    /// 「字段存在但静默无效」(编辑器配了连接却仍走默认连接)。
    #[test]
    fn step_params_carry_connection_and_tool_rounds_including_strict() {
        let registry = ToolRegistry::new();
        let base = GenerationParams {
            temperature: 1.0,
            top_p: 1.0,
            max_tokens: 100,
            stop: None,
            tools: Vec::new(),
            max_tool_rounds: None,
            tool_choice: crate::models::types::ToolChoice::Auto,
            connection_id: None,
            parallel_tool_calls: None,
            step_budget: None,
            semantic_guard: None,
            response_format: None,
            focused_action: false,
        };

        // 宽松档:两个字段都带上
        let loose = PlanStep {
            connection_id: Some("conn-b".into()),
            max_tool_rounds: Some(3),
            ..Default::default()
        };
        let params = step_params_for(&base, &loose, &registry);
        assert_eq!(params.connection_id.as_deref(), Some("conn-b"));
        assert_eq!(params.max_tool_rounds, Some(3));

        // 严格档:虽不下发工具,连接仍须生效(严格只是「单次调用」,不改变走哪个 provider)
        let strict = PlanStep {
            kind: Some("strict".into()),
            tools: Some(vec!["read".into()]),
            connection_id: Some("conn-c".into()),
            max_tool_rounds: Some(9),
            ..Default::default()
        };
        let params = step_params_for(&base, &strict, &registry);
        assert!(params.tools.is_empty(), "严格档不下发工具");
        assert_eq!(params.connection_id.as_deref(), Some("conn-c"));
        assert_eq!(params.max_tool_rounds, Some(9));

        // 未配置:沿用基参数(默认连接 / 全局轮次),不写空串
        let plain = PlanStep {
            connection_id: Some("  ".into()),
            ..Default::default()
        };
        let params = step_params_for(&base, &plain, &registry);
        assert_eq!(params.connection_id, None, "空白 id 视为未设置");
        assert_eq!(params.max_tool_rounds, None);
    }

    /// 反思持续失败时整个循环必须有界(回归:旧实现无限循环,本测试在旧代码上会挂死)
    #[test]
    fn reflect_failure_loop_is_bounded() {
        // 模拟 engine 反思循环语义:反思失败 → 回退 → 重生成(attempt+1)→ 反思。
        // retreat 只在反思失败分支被调用,此时 idx 恒指向反思步骤(plan 最后一步)。
        let plan = make_plan("你好", "agent");
        let max_attempts = 3usize;
        let mut attempt = 0usize;
        let mut reflect_retries = 0usize;
        let reflect_idx = plan.steps.len() - 1;
        let mut iterations = 0usize;
        loop {
            iterations += 1;
            assert!(
                iterations < 100,
                "反思循环未在有限步内停止(回归:旧逻辑死循环)"
            );
            let verdict = reflect("", "你好", attempt, max_attempts, false, None);
            if verdict.passed {
                break;
            }
            if verdict.retry_action == Some("stop")
                || attempt >= max_attempts
                || reflect_retries >= max_attempts
            {
                break; // 放弃反思
            }
            reflect_retries += 1;
            match retreat_to_generating_step(&plan.steps, reflect_idx) {
                Some(target) => {
                    // 重新执行 direct 生成步骤 → attempt 递增(这正是旧代码缺失的环节)
                    if plan.steps[target].generates != Some(false) {
                        attempt += 1;
                    }
                }
                None => break, // 无可回退的生成步骤:放弃(有界)
            }
        }
        assert!(attempt <= max_attempts, "attempt 超出上限: {attempt}");
        assert!(
            reflect_retries <= max_attempts,
            "反思重试超出上限: {reflect_retries}"
        );
        assert_eq!(
            reflect_retries, max_attempts,
            "应恰好重试 {max_attempts} 次后放弃"
        );
    }

    /// POV-1:步骤指令之后追加的人称锚定只对「生成型 direct 步」生效。
    /// 存量 agent_flows.json 的旧步骤文本不会被自动更新,这一层是运行期兜底;
    /// 草稿/反思/归档是内部步骤,追加锚定会污染它们。
    #[test]
    fn step_prompt_appends_pov_anchor_only_for_generating_direct_steps() {
        use crate::parsing::assistant::AssistantVars;
        use std::collections::HashMap;

        let base = vec![LlmMessage::plain("system", "BASE")];
        let mut vars = HashMap::new();
        let mut assistant = AssistantVars::new();
        let mut mctx = MacroCtx {
            character_name: "芽衣",
            character_description: "",
            user_name: "用户",
            user_description: "",
            personality: "",
            scenario: "",
            mes_example: "",
            user_input: "",
            history: &[],
            vars: &mut vars,
            assistant_vars: Some(&mut assistant),
            scopes: None,
        };
        let mut run = |action: &str, generates: Option<bool>| {
            let step = PlanStep {
                action: action.into(),
                generates,
                system_prompt: Some("正文指令".into()),
                ..Default::default()
            };
            with_step_prompt(&base, &step, &mut mctx, Some("【本轮人称锚定】ANCHOR"))
        };

        for (action, generates) in [("direct", Some(true)), ("direct", None)] {
            let msgs = run(action, generates);
            assert_eq!(
                msgs[0].content, "BASE",
                "顶层 system 前缀不得被步骤指令改写"
            );
            let tail = msgs.last().expect("应尾部追加步骤消息");
            assert_eq!(tail.role, "system");
            assert!(
                tail.content.contains("[本步指令]\n正文指令"),
                "步骤指令应在锚定之前: {}",
                tail.content
            );
            assert!(
                tail.content.ends_with("ANCHOR"),
                "生成型 direct 步应以锚定收尾: {}",
                tail.content
            );
        }
        for (action, generates) in [
            ("direct", Some(false)),
            ("reflect", None),
            ("draft", None),
            ("archive", None),
        ] {
            let msgs = run(action, generates);
            assert_eq!(msgs[0].content, "BASE", "顶层 system 前缀不得被改写");
            let tail = msgs.last().expect("应尾部追加步骤消息");
            assert!(
                !tail.content.contains("ANCHOR"),
                "action={action}, generates={generates:?} 不得追加锚定: {}",
                tail.content
            );
        }

        // 空锚定(未启用/取值为空)不产生空段
        let step = PlanStep {
            action: "direct".into(),
            generates: Some(true),
            system_prompt: Some("正文指令".into()),
            ..Default::default()
        };
        let msgs = with_step_prompt(&base, &step, &mut mctx, Some("   "));
        assert_eq!(msgs[0].content, "BASE");
        assert_eq!(msgs.last().unwrap().content, "[本步指令]\n正文指令");
    }
}
