// 上下文裁剪:trim_to_context(按 token 预算丢弃旧消息、极端情况截断 system)
// 与受保护头部长度(protected_head_len,供裁剪保护首条 system 与摘要槽/记忆槽)
// (自 messages.rs 拆分迁入,纯代码移动,逻辑不变)
// R3b:trim_tool_history(工具循环历史回灌上限,keep-recent + 预算双闸门,
// 旧轮 tool 结果原地替换为短摘要,tool_calls/tool_call_id 配对不破坏)。
// 可见性说明:trim_to_context 原 pub(super)(= 对 engine 可见)改为
// pub(in crate::agents::engine),供 messages/mod.rs 以相同可见性再导出,范围不变。
use crate::models::types::LlmMessage;

/// R3b:已摘要 tool 消息的幂等标记前缀(替换内容以此开头;
/// 再次扫描时凭此前缀跳过,不重复摘要、不占 keep_rounds 名额)。
/// 集成测试(tasks.rs 工具循环回灌用例)按「已省略」子串断言,改动需同步。
pub(in crate::agents::engine) const TOOL_HISTORY_SUMMARY_PREFIX: &str = "(较早工具结果已省略:";

/// 2026-09-14:被回收的工具参数占位前缀(后接 `"chars":N}` 构成合法 JSON 对象)。
/// 工具参数的 token 体量可远超工具结果——模型用 write 等工具写入长内容时,单轮参数
/// 可达数十万字符,而此前摘要只处理 tool 结果、token 计数也只数 content,
/// 参数因此既不被看见也不被裁剪,是 plan 模式 prompt 无界膨胀(实测单任务累计 150 万
/// token、单次调用 88 万)的主因。占位保持合法 JSON:严格后端对 arguments 做 JSON 解析,
/// 半截或非法会直接 400。
pub(in crate::agents::engine) const TOOL_ARGUMENTS_TRIMMED_PREFIX: &str = r#"{"_trimmed":true,"#;

/// trim_tool_history 的执行结果(供调用方观测「未能收敛」并留痕)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::agents::engine) struct ToolHistoryTrimOutcome {
    /// 本轮被摘要化的轮数(只计本次实际改动的轮)
    pub summarized_rounds: usize,
    /// 回收参数空间的轮数(保底轮也能回收)
    pub reclaimed_argument_rounds: usize,
    /// 裁剪后的估算 token 总量
    pub total_tokens: i64,
    /// 生效的预算(0 = 预算闸门禁用)
    pub budget_tokens: u32,
    /// 预算闸门是否达标;预算禁用时恒 true。
    /// false = 已尽力压缩仍超预算(单轮体量本身过大),调用方应告警并使该状态可见。
    pub converged: bool,
}

/// 按上下文窗口上限裁剪:始终保留 system(角色设定)与摘要槽(独立 system 消息,
/// 缓存感知管线·改造 A),从最旧的 user/assistant 起丢弃,直到总 token 不超过预算;
/// 极端情况下(仅剩 system 仍超)截断 system 内容,并优先保留尾部注入文本
/// (protected_tail 字符),避免注入先于角色设定被切掉。
/// 返回 `(最终 token 总数, content 字符总数)`:两者在同一遍里算出,
/// 供 `LAST_SEND_TOKENS` / `LAST_SEND_CHARS` 直接消费(ALGO-6,2026-11-05)。
pub(in crate::agents::engine) fn trim_to_context(
    messages: &mut Vec<LlmMessage>,
    max_context: Option<u32>,
    token_service: &mut crate::services::token_service::TokenService,
    model: &str,
    protected_tail: usize,
) -> (i64, usize) {
    let Some(budget) = max_context else {
        return token_service.count_message_tokens_and_chars(messages, model);
    };
    if budget == 0 || messages.len() <= 1 {
        return token_service.count_message_tokens_and_chars(messages, model);
    }
    // 受保护头部:首条 system + 摘要槽(存在时)——裁剪从其后开始
    let head = protected_head_len(messages);
    let (mut total, mut chars): (i64, usize) =
        token_service.count_message_tokens_and_chars(messages, model);
    // 从最旧消息(head 起)丢弃,直到不超预算或仅剩受保护头部。
    // 先算出待删区间再一次 drain:旧实现逐条 remove,每删一条都要前移 O(n)。
    let mut end = head;
    while total > budget as i64 && end < messages.len() {
        // 与 count_message_tokens 同口径(含 tool_calls 的参数成本,2026-09-14 修复)
        total -= token_service.count_single_message_tokens(&messages[end], model);
        chars -= messages[end].content.chars().count();
        end += 1;
    }
    if end > head {
        messages.drain(head..end);
    }
    // 仍超预算(极长角色设定):按预算截断 system,保留尾部注入块
    if total > budget as i64 && messages.len() == head && head > 0 {
        let sys = &mut messages[0];
        let text = sys.content.clone();
        // 字符预算估计(2026-09-13 批次 3 修正量纲混用):此前写成 `budget * 0.8` 直接把
        // **token 数当字符数**用,对中文(约 1.5 字符/token)属过度截断。改为
        // 「1 token ≈ 2 字符」的保守估计起步(英文约 4、中文约 1.5,取偏小侧保证不超窗),
        // 再用真实 tokenizer 复测:仍超预算则按比例收缩一次,消除量纲混用。
        let mut n: usize = ((budget as usize).saturating_mul(2)).max(200);
        let probe: String = text.chars().take(n).collect();
        let measured = token_service.count_tokens(&probe, model);
        if measured > budget as i64 {
            let ratio = (budget as f64 / measured as f64).clamp(0.1, 0.95);
            n = ((n as f64 * ratio) as usize).max(200);
        }
        drop(probe);
        let total_chars = text.chars().count();
        let keep_tail = protected_tail.min(total_chars);
        if keep_tail > 0 {
            // 核心运行时契约位于 system 开头，注入/步骤约束位于末尾；两端都必须保留。
            // 即使 protected_tail 大于估算字符预算，也至少保留一段头部契约，宁可少裁一点，
            // 不得生成“只剩不可信素材/尾部要求、系统权限规则消失”的提示词。
            let min_head = (n / 3)
                .clamp(80, 800)
                .min(total_chars.saturating_sub(keep_tail));
            let max_head = n.saturating_sub(keep_tail).max(min_head);
            let head: String = text.chars().take(max_head).collect();
            let tail: String = text.chars().skip(total_chars - keep_tail).collect();
            sys.content = format!("{head}\n\n[上下文裁剪：中间非核心内容已省略]\n\n{tail}");
            tracing::warn!(
                budget = budget,
                protected_chars = keep_tail,
                "上下文超限:系统提示词被截断(保留尾部注入块)"
            );
        } else {
            sys.content = text.chars().take(n).collect();
            tracing::warn!(budget = budget, "上下文超限:系统提示词被截断");
        }
        // 截断后内容变了,返回的 total/chars 必须按新内容重算(仅极端分支付这一次)。
        let (new_total, new_chars) = token_service.count_message_tokens_and_chars(messages, model);
        total = new_total;
        chars = new_chars;
    }
    (total, chars)
}

/// 消息数组中受裁剪保护的头部条数:首条 system(恒保护)+ 开头连续的
/// 槽位 system 消息(摘要槽/记忆槽,存在则保护)。
/// trim_to_context 从其后开始丢弃旧消息,摘要槽与记忆槽不会被裁掉。
pub(super) fn protected_head_len(messages: &[LlmMessage]) -> usize {
    let mut n = usize::from(!messages.is_empty());
    for m in messages.iter().skip(1) {
        if m.role == "system" {
            n += 1;
        } else {
            break;
        }
    }
    n
}

/// R3b:工具循环历史回灌上限(2026-09-02 实测修复:run_tool_loop 每轮全量回灌
/// assistant/tool 交替历史,3 步任务 prompt 3,119→26,679 token 无界膨胀)。
///
/// 机制(keep-recent + 预算双闸门,均在「轮」粒度操作):
/// - 轮分组:assistant(tool_calls 非空)起一轮,其后连续 role="tool" 消息归属该轮;
/// - keep-recent:完整轮数超过 keep_rounds 时,最老轮的 tool 结果原地替换为短摘要
///   (TOOL_HISTORY_SUMMARY_PREFIX 前缀,含工具名与原输出长度);
/// - 预算(budget_tokens > 0):估算总 token 超预算时继续摘要更老完整轮,直到达标;
///   0 = 禁用预算闸门(仅 keep-recent);
/// - 保底:最近 1 轮始终完整(模型必须看到最新工具结果才能续推)。
///
/// 不误伤纪律:只改 tool 消息内容与旧轮 assistant 的 reasoning_content;
/// system/首条 user/非工具循环消息不动;tool_calls 与 tool_call_id 全部保留
/// (OpenAI assistant(tool_calls)↔tool 配对不破坏,严格后端不报 400);
/// 已摘要消息凭前缀标记跳过(幂等,重复调用不再改动)。
/// 与聊天主链路 compaction(compaction.rs)不同层:本函数只作用于工具循环的
/// 消息数组,不动摘要槽/记忆槽/protected_tail 注入语义。
pub(in crate::agents::engine) fn trim_tool_history(
    messages: &mut [LlmMessage],
    keep_rounds: usize,
    budget_tokens: u32,
    token_service: &mut crate::services::token_service::TokenService,
    model: &str,
) -> ToolHistoryTrimOutcome {
    let mut outcome = ToolHistoryTrimOutcome {
        summarized_rounds: 0,
        reclaimed_argument_rounds: 0,
        total_tokens: 0,
        budget_tokens,
        converged: true,
    };
    if messages.len() <= 2 {
        outcome.total_tokens = token_service.count_message_tokens(messages, model);
        return outcome;
    }
    // 1) 轮分组(按出现顺序):assistant 带非空 tool_calls = 一轮起点
    let mut rounds: Vec<(usize, Vec<usize>)> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if m.role == "assistant" && m.tool_calls.as_ref().is_some_and(|cs| !cs.is_empty()) {
            rounds.push((i, Vec::new()));
        } else if m.role == "tool" {
            if let Some(last) = rounds.last_mut() {
                last.1.push(i);
            }
        }
    }
    if rounds.is_empty() {
        outcome.total_tokens = token_service.count_message_tokens(messages, model);
        return outcome;
    }
    // 2) 完整轮 = 尚有 tool 消息未带摘要前缀的轮(无 tool 消息的轮视为完整,
    //    摘要对它无意义,keep 计数时占位——实际 run_tool_loop 每轮恒有 tool 消息)
    let full: Vec<usize> = (0..rounds.len())
        .filter(|&i| {
            let (_, tools) = &rounds[i];
            tools.is_empty()
                || tools
                    .iter()
                    .any(|&t| !messages[t].content.starts_with(TOOL_HISTORY_SUMMARY_PREFIX))
        })
        .collect();
    if full.len() <= 1 {
        outcome.total_tokens = token_service.count_message_tokens(messages, model);
        return outcome;
    }
    // 3) keep-recent 闸门:从最老完整轮起摘要,直到完整轮数 <= keep_rounds
    //    (full 下标游标 cursor 指向下一轮待摘要;full 末位 = 最近完整轮,保底不摘)
    let keep = keep_rounds.max(1);
    let mut cursor = 0usize;
    let mut excess = full.len().saturating_sub(keep);
    while excess > 0 && cursor + 1 < full.len() {
        summarize_round(messages, &rounds[full[cursor]]);
        cursor += 1;
        excess -= 1;
        outcome.summarized_rounds += 1;
    }
    // 4) 预算闸门(0 = 禁用):超预算继续摘要更老完整轮;保底最近 1 轮完整。
    //    (预算判定用含 tool_calls 参数的口径——见 count_message_tokens 的 2026-09-14 修复)
    if budget_tokens > 0 {
        let mut total = token_service.count_message_tokens(messages, model);
        while total > budget_tokens as i64 && cursor + 1 < full.len() {
            // 只重算被摘要的那一轮:旧实现每轮全量重扫全部历史(长工具循环 O(M·N))。
            let round = &rounds[full[cursor]];
            let before = round_cost(messages, round, token_service, model);
            summarize_round(messages, round);
            let after = round_cost(messages, round, token_service, model);
            total += after - before;
            debug_assert_eq!(
                total,
                token_service.count_message_tokens(messages, model),
                "增量计数与全量口径分叉(摘要轮)"
            );
            cursor += 1;
            outcome.summarized_rounds += 1;
        }
        // 5) 参数回收兜底(2026-09-14):仍超预算说明体量集中在「保底轮」本身
        //    (保底轮不能整轮摘要,否则模型失去最新工具结果的上下文)。
        //    但对保底轮回收**工具参数**是安全的:参数是历史调用记录,
        //    模型不需要凭旧参数复现调用;tool_calls[].id 保留 → 配对不破坏。
        //    这一步是防「单轮参数即超预算导致闸门永不达标」的关键兜底。
        if total > budget_tokens as i64 {
            for &ri in full.iter().skip(cursor) {
                let a_idx = rounds[ri].0;
                let before = token_service.count_single_message_tokens(&messages[a_idx], model);
                if reclaim_round_arguments(messages, a_idx) {
                    outcome.reclaimed_argument_rounds += 1;
                    let after = token_service.count_single_message_tokens(&messages[a_idx], model);
                    total += after - before;
                    debug_assert_eq!(
                        total,
                        token_service.count_message_tokens(messages, model),
                        "增量计数与全量口径分叉(参数回收)"
                    );
                    if total <= budget_tokens as i64 {
                        break;
                    }
                }
            }
        }
        outcome.converged = total <= budget_tokens as i64;
        outcome.total_tokens = total;
    } else {
        outcome.total_tokens = token_service.count_message_tokens(messages, model);
    }
    outcome
}

/// 一轮消息的 token 成本(assistant 起头 + 该轮全部 tool 消息),与
/// `count_message_tokens` 同口径(含 reasoning_content 与 tool_calls 参数)。
/// 预算闸门用它只重算被改动的一轮,避免每摘要一轮就全量重扫历史。
fn round_cost(
    messages: &[LlmMessage],
    round: &(usize, Vec<usize>),
    token_service: &mut crate::services::token_service::TokenService,
    model: &str,
) -> i64 {
    let (a_idx, tool_idxs) = round;
    let mut total = token_service.count_single_message_tokens(&messages[*a_idx], model);
    for &ti in tool_idxs {
        total += token_service.count_single_message_tokens(&messages[ti], model);
    }
    total
}

/// 从工具参数 JSON 里取「工作状态锚点」摘要(批次 3)。
///
/// - 只取**首行**并按字符截断(命令可能是多行长串,路径不会长),避免占位被撑大;
/// - 解析失败(非 JSON / 该键非字符串)返回空串——宁可不带锚点,也不得让摘要化本身报错;
/// - 已被回收过的参数占位里同样带着锚点,所以重复调用取到的值一致(幂等)。
fn anchor_excerpt(arguments: &str, key: &str) -> String {
    const MAX_ANCHOR_CHARS: usize = 80;
    let raw = serde_json::from_str::<serde_json::Value>(arguments)
        .ok()
        .and_then(|v| v.get(key).and_then(|x| x.as_str()).map(|s| s.to_string()))
        .unwrap_or_default();
    let one_line = raw.lines().next().unwrap_or("").trim();
    if one_line.is_empty() {
        return String::new();
    }
    if one_line.chars().count() > MAX_ANCHOR_CHARS {
        let cut: String = one_line.chars().take(MAX_ANCHOR_CHARS).collect();
        format!("{cut}…")
    } else {
        one_line.to_string()
    }
}

/// 工作状态锚点取值(批次 3;**2026-10-01 Q6 扩展为值制分派**)——摘要句与参数回收
/// 两处消费的统一入口:
/// - `fs_patch` 是结构化补丁,首行(「*** Begin Patch」)无信息量——锚点取**补丁目标
///   路径清单**(提取在 `agent_tools_fs_patch::patch_anchor`,与执行解析共用头部前缀
///   常量,单一出处);
/// - 其余写类/命令类按 `state_anchor_arg` 的键取参数值首行(截断与判空在原路径)。
///
/// 返回 (标签, 值):标签进占位 JSON 的键名与摘要句的 `{key}=` 前缀。
pub(crate) fn anchor_of(name: &str, arguments: &str) -> Option<(String, String)> {
    if let Some(v) = crate::tools::agent_tools_fs_patch::patch_anchor(name, arguments) {
        return Some(("files".to_string(), v));
    }
    crate::tools::tool_sets::state_anchor_arg(name)
        .map(|key| (key.to_string(), anchor_excerpt(arguments, key)))
        .filter(|(_, value)| !value.is_empty())
}

/// 回收一轮的工具参数空间(2026-09-14):把该轮 assistant 的 `tool_calls[].arguments`
/// 替换为合法 JSON 占位,保留 `id`/`name` → OpenAI 的 assistant(tool_calls)↔tool
/// 配对不破坏,严格后端不会 400。
/// 返回是否实际发生改动(已回收过则 false,保证幂等)。
fn reclaim_round_arguments(messages: &mut [LlmMessage], a_idx: usize) -> bool {
    let Some(calls) = messages[a_idx].tool_calls.as_mut() else {
        return false;
    };
    let mut changed = false;
    for c in calls.iter_mut() {
        if c.arguments.starts_with(TOOL_ARGUMENTS_TRIMMED_PREFIX) {
            continue;
        }
        let chars = c.arguments.chars().count();
        // 参数被回收,但**工作状态锚点留在占位里**(批次 3):模型跨压缩后仍要知道
        // 自己改过哪个文件 / 跑过什么命令,否则会重复读、重复改。占位仍是合法 JSON。
        let anchor = anchor_of(&c.name, &c.arguments);
        c.arguments = match &anchor {
            Some((key, value)) => format!(
                "{TOOL_ARGUMENTS_TRIMMED_PREFIX}\"{key}\":{},\"chars\":{chars}}}",
                serde_json::Value::String(value.clone())
            ),
            None => format!("{TOOL_ARGUMENTS_TRIMMED_PREFIX}\"chars\":{chars}}}"),
        };
        changed = true;
    }
    changed
}

/// 摘要一轮:该轮每条未摘要的 tool 消息内容替换为短摘要(含工具名与原输出长度),
/// 该轮 assistant 的 reasoning_content 清空(推理对后续轮无用且占预算),
/// **并回收该轮工具参数空间**(2026-09-14:参数体量常远超工具结果);
/// tool_calls 的 id/name 与 tool_call_id 不动(配对完整)。已摘要消息跳过(幂等)。
fn summarize_round(messages: &mut [LlmMessage], round: &(usize, Vec<usize>)) {
    let (a_idx, tool_idxs) = round;
    for &ti in tool_idxs {
        if messages[ti]
            .content
            .starts_with(TOOL_HISTORY_SUMMARY_PREFIX)
        {
            continue;
        }
        // 工具名:按 tool_call_id 从该轮 assistant 的 tool_calls 反查;查不到用 id 兜底
        let call_id = messages[ti].tool_call_id.clone().unwrap_or_default();
        let matched = messages[*a_idx]
            .tool_calls
            .as_ref()
            .and_then(|cs| cs.iter().find(|c| c.id == call_id));
        let name = matched
            .map(|c| c.name.clone())
            .unwrap_or_else(|| call_id.clone());
        // 工作状态锚点(批次 3):写类/命令类工具在占位里保留「改了哪个文件 / 跑了什么命令」。
        // 只补这一句坐标,不豁免摘要——整轮结果与参数照旧回收,
        // 否则会重新打开「历史回灌无界膨胀」这条已被 R3b 关掉的口子(实测单任务 150 万 token)。
        let anchor = matched.and_then(|c| anchor_of(&c.name, &c.arguments));
        let chars = messages[ti].content.chars().count();
        messages[ti].content = match &anchor {
            Some((key, value)) => format!(
                "{TOOL_HISTORY_SUMMARY_PREFIX}工具 \"{name}\" {key}={value},原输出约 {chars} 字符)"
            ),
            None => {
                format!("{TOOL_HISTORY_SUMMARY_PREFIX}工具 \"{name}\" 原输出约 {chars} 字符)")
            }
        };
    }
    messages[*a_idx].reasoning_content = None;
    // 参数与工具结果同属「历史调用记录」,模型无需凭旧参数复现调用 → 一并回收
    reclaim_round_arguments(messages, *a_idx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::engine::messages::inject::{MEMORY_SLOT_MARKER, SUMMARY_SLOT_MARKER};

    /// trim_to_context:超预算时 system 截断必须保留尾部注入块(注入不能先于角色设定被切掉)
    #[test]
    fn trim_keeps_protected_inject_tail() {
        let mut ts = crate::services::token_service::TokenService::new();
        // 超长角色设定 + 尾部注入文本(简单模式「请将回复控制在 99 字以内。」)
        let long_desc = "长".repeat(2000);
        let inject_text = "\n\n请将回复控制在 99 字以内。".to_string();
        let sys_content = format!(
            "你是角色「测试」的扮演者与文学创作者,与用户进行沉浸式角色扮演 / 文学创作。\n\n角色设定:\n{long_desc}\n\n要求:以\"能否被称为一段好小说\"为最低验收标准。{inject_text}"
        );
        let mut messages = vec![
            LlmMessage::plain("system", &sys_content),
            LlmMessage::plain("user", "你好"),
        ];
        let protected_tail = inject_text.chars().count();
        // 极小预算 → 丢弃历史后仍超 → 截断 system,但尾部注入必须保留
        trim_to_context(
            &mut messages,
            Some(50),
            &mut ts,
            "deepseek-v4-flash",
            protected_tail,
        );
        assert_eq!(messages.len(), 1, "历史消息应被丢弃,仅剩 system");
        assert!(
            messages[0].content.ends_with(inject_text.as_str()),
            "注入文本应保留在 system 尾部,实际: ...{}",
            messages[0]
                .content
                .chars()
                .rev()
                .take(40)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        );
        assert!(
            messages[0].content.chars().count() < sys_content.chars().count(),
            "system 应被截断压缩:原 {} 字符,截后 {} 字符",
            sys_content.chars().count(),
            messages[0].content.chars().count()
        );
    }
    /// trim_to_context:无注入时(protected_tail=0)行为与旧逻辑等价——从头部截断
    #[test]
    fn trim_without_inject_truncates_head() {
        let mut ts = crate::services::token_service::TokenService::new();
        let sys_content = format!(
            "你是角色「测试」,与用户进行沉浸式角色扮演对话。\n\n角色设定:\n{}",
            "长".repeat(2000)
        );
        let mut messages = vec![
            LlmMessage::plain("system", &sys_content),
            LlmMessage::plain("user", "你好"),
        ];
        trim_to_context(&mut messages, Some(50), &mut ts, "deepseek-v4-flash", 0);
        assert_eq!(messages.len(), 1);
        assert!(
            messages[0].content.starts_with("你是角色「测试」"),
            "无保护尾部时应从头部截断,保留开头,实际: {}",
            &messages[0].content[..20.min(messages[0].content.len())]
        );
    }

    /// ALGO-3/ALGO-6:裁剪返回的 (tokens, chars) 与全量口径一致
    /// (含头部丢弃与 system 截断两条路径)。
    #[test]
    fn trim_to_context_returns_final_token_total_and_chars() {
        let model = "deepseek-v4-flash";
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = loop_messages(4, 10);
        let want = ts.count_message_tokens(&messages, model);
        let want_chars: usize = messages.iter().map(|m| m.content.chars().count()).sum();
        let (got, got_chars) = trim_to_context(&mut messages, Some(10_000), &mut ts, model, 0);
        assert_eq!(got, want, "未裁剪时返回值应等于全量计数");
        assert_eq!(got_chars, want_chars, "未裁剪时字符数应等于全量口径");

        let (got, got_chars) = trim_to_context(&mut messages, Some(5), &mut ts, model, 0);
        let want = ts.count_message_tokens(&messages, model);
        let want_chars: usize = messages.iter().map(|m| m.content.chars().count()).sum();
        assert_eq!(got, want, "裁剪(含 system 截断)后返回值应等于全量计数");
        assert_eq!(
            got_chars, want_chars,
            "裁剪(含 system 截断)后字符数应等于全量口径"
        );
    }

    /// 裁剪黄金测试：同时保留系统契约头、步骤/工具指南尾，丢弃中间非核心内容。
    #[test]
    fn trim_golden_keeps_contract_and_step_tool_tail() {
        let contract = "【核心运行时契约】系统权限规则不可修改。";
        let middle = "角色素材".repeat(3000);
        let tail = "【本步指令】完成当前步骤。\n\n【可用工具】仅按工具定义调用。";
        let mut messages = vec![
            LlmMessage::plain("system", &format!("{contract}\n{middle}\n{tail}")),
            LlmMessage::plain("user", "最新用户消息"),
        ];
        let mut ts = crate::services::token_service::TokenService::new();
        trim_to_context(
            &mut messages,
            Some(80),
            &mut ts,
            "deepseek-v4-flash",
            tail.chars().count(),
        );
        assert!(
            messages[0].content.contains(contract),
            "核心契约必须保留：{}",
            messages[0].content
        );
        assert!(
            messages[0].content.ends_with(tail),
            "步骤与工具指南尾必须保留：{}",
            messages[0].content
        );
        assert!(messages[0].content.contains("中间非核心内容已省略"));
    }

    /// trim_to_context:预算充足时不截断
    #[test]
    fn trim_does_nothing_when_within_budget() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain(
                "system",
                "你是角色「测试」,请回复。\n\n请将回复控制在 99 字以内。",
            ),
            LlmMessage::plain("user", "你好"),
        ];
        let original = messages.clone();
        trim_to_context(
            &mut messages,
            Some(100000),
            &mut ts,
            "deepseek-v4-flash",
            12,
        );
        assert_eq!(messages.len(), original.len());
        assert_eq!(messages[0].content, original[0].content);
        assert_eq!(messages[1].content, original[1].content);
    }

    /// trim_to_context 必须保护摘要槽:裁剪从摘要槽之后开始,不得删掉摘要
    #[test]
    fn trim_never_removes_summary_slot() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "系统提示"),
            LlmMessage::plain("system", "【早期对话摘要】\n很长的早期剧情摘要。"),
            LlmMessage::plain("user", "较早消息"),
            LlmMessage::plain("assistant", "较早回复"),
            LlmMessage::plain("user", "最新消息"),
        ];
        let head = protected_head_len(&messages);
        assert_eq!(head, 2, "system + 摘要槽都应受保护");
        trim_to_context(&mut messages, Some(30), &mut ts, "deepseek-v4-flash", 0);
        assert!(
            messages.iter().any(|m| m.content.contains("早期剧情摘要")),
            "极小预算下摘要槽也不得被裁掉: {:?}",
            messages
                .iter()
                .map(|m| m.content.chars().take(20).collect::<String>())
                .collect::<Vec<_>>()
        );
    }

    /// trim_to_context 必须保护记忆槽:极小预算下摘要槽与记忆槽都不得被裁掉
    #[test]
    fn trim_never_removes_memory_slot() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "系统提示"),
            LlmMessage::plain("system", "【早期对话摘要】\n早期剧情摘要。"),
            LlmMessage::plain("system", "【角色长期记忆】\n- 用户害怕打雷"),
            LlmMessage::plain("user", "较早消息"),
            LlmMessage::plain("user", "最新消息"),
        ];
        assert_eq!(
            protected_head_len(&messages),
            3,
            "system+摘要槽+记忆槽都应受保护"
        );
        trim_to_context(&mut messages, Some(30), &mut ts, "deepseek-v4-flash", 0);
        assert!(
            messages
                .iter()
                .any(|m| m.content.starts_with(MEMORY_SLOT_MARKER)),
            "极小预算下记忆槽也不得被裁掉: {:?}",
            messages
                .iter()
                .map(|m| m.content.chars().take(15).collect::<String>())
                .collect::<Vec<_>>()
        );
        assert!(
            messages
                .iter()
                .any(|m| m.content.starts_with(SUMMARY_SLOT_MARKER)),
            "摘要槽保护不受记忆槽影响"
        );
    }

    // ===== R3b:trim_tool_history(工具循环历史回灌上限)=====

    /// 一轮工具循环消息:assistant(带 tool_calls + reasoning)+ 一条 tool 结果
    fn tool_round(name: &str, call_id: &str, output: &str) -> Vec<LlmMessage> {
        tool_round_with_args(name, call_id, output, "{}")
    }

    /// 同上,但指定工具参数原文(用于验证参数回收)
    fn tool_round_with_args(
        name: &str,
        call_id: &str,
        output: &str,
        arguments: &str,
    ) -> Vec<LlmMessage> {
        vec![
            LlmMessage {
                role: "assistant".into(),
                content: String::new(),
                reasoning_content: Some(format!("第{call_id}轮推理")),
                tool_calls: Some(vec![crate::models::types::ToolCallArgs {
                    id: call_id.into(),
                    name: name.into(),
                    arguments: arguments.into(),
                }]),
                tool_call_id: None,
                images: Vec::new(),
            },
            LlmMessage {
                role: "tool".into(),
                content: output.into(),
                reasoning_content: None,
                tool_calls: None,
                tool_call_id: Some(call_id.into()),
                images: Vec::new(),
            },
        ]
    }

    /// system + user + n 轮工具循环(每轮 tool 输出 output_len 字符)
    fn loop_messages(rounds: usize, output_len: usize) -> Vec<LlmMessage> {
        let mut msgs = vec![
            LlmMessage::plain("system", "系统提示"),
            LlmMessage::plain("user", "任务目标"),
        ];
        for i in 0..rounds {
            msgs.extend(tool_round(
                "read",
                &format!("call-{i}"),
                &format!("第{i}轮{}", "果".repeat(output_len)),
            ));
        }
        msgs
    }

    /// 第 idx 轮是否完整(tool 输出未被摘要)
    fn round_intact(messages: &[LlmMessage], idx: usize) -> bool {
        messages.iter().any(|m| {
            m.tool_call_id.as_deref() == Some(format!("call-{idx}").as_str())
                && m.role == "tool"
                && !m.content.starts_with(TOOL_HISTORY_SUMMARY_PREFIX)
        })
    }

    /// keep-recent:超出 keep_rounds 的最老轮被摘要,最近 K 轮完整;system/user 不动
    #[test]
    fn tool_history_keeps_recent_k_rounds() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = loop_messages(4, 10);
        trim_tool_history(&mut messages, 2, 0, &mut ts, "deepseek-v4-flash");
        assert!(!round_intact(&messages, 0), "最老轮应被摘要: {messages:?}");
        assert!(!round_intact(&messages, 1), "次老轮应被摘要: {messages:?}");
        assert!(round_intact(&messages, 2), "倒数第二轮应完整保留");
        assert!(round_intact(&messages, 3), "最近一轮应完整保留");
        assert_eq!(messages[0].content, "系统提示", "system 不得被动");
        assert_eq!(messages[1].content, "任务目标", "user 目标不得被动");
        // 摘要文本可读:带工具名与原输出长度
        let summarized = messages
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some("call-0"))
            .unwrap();
        assert!(
            summarized.content.contains("read"),
            "摘要应含工具名: {}",
            summarized.content
        );
        assert!(
            summarized.content.contains("省略"),
            "摘要应含省略标记: {}",
            summarized.content
        );
    }

    /// 预算闸门:keep 之内仍超预算时,从最老轮继续摘要,但保底最近 1 轮完整
    #[test]
    fn tool_history_budget_summarizes_beyond_keep() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = loop_messages(4, 2000);
        // keep=3 本来允许 3 轮完整;极小预算应继续摘要更老轮,只剩最近 1 轮
        trim_tool_history(&mut messages, 3, 60, &mut ts, "deepseek-v4-flash");
        assert!(!round_intact(&messages, 0));
        assert!(!round_intact(&messages, 1));
        assert!(
            !round_intact(&messages, 2),
            "预算超限时 keep 之内的轮也应被摘要"
        );
        assert!(round_intact(&messages, 3), "保底:最近一轮始终完整");
    }

    /// ALGO-3:预算闸门的增量 total 必须与全量口径一致(含摘要轮与参数回收)。
    #[test]
    fn tool_history_incremental_total_matches_full_count() {
        let model = "deepseek-v4-flash";
        for &(rounds, keep, budget) in &[(4usize, 3usize, 60u32), (6, 2, 200), (8, 1, 40)] {
            let mut ts = crate::services::token_service::TokenService::new();
            let mut messages = loop_messages(rounds, 2000);
            let out = trim_tool_history(&mut messages, keep, budget, &mut ts, model);
            let full = ts.count_message_tokens(&messages, model);
            assert_eq!(
                out.total_tokens, full,
                "rounds={rounds} keep={keep} budget={budget} 增量计数应与全量一致"
            );
        }
    }

    /// 幂等 + 配对完整:二次调用结果不变;tool_call_id/tool_calls 配对不破坏;
    /// 被摘要轮的 assistant reasoning_content 清空(推理内容对后续轮无用且占预算)
    #[test]
    fn tool_history_idempotent_and_preserves_pairing() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = loop_messages(4, 10);
        trim_tool_history(&mut messages, 2, 0, &mut ts, "deepseek-v4-flash");
        let once = messages.clone();
        trim_tool_history(&mut messages, 2, 0, &mut ts, "deepseek-v4-flash");
        assert_eq!(
            serde_json::to_string(&messages).unwrap(),
            serde_json::to_string(&once).unwrap(),
            "二次调用不得再改动(幂等)"
        );
        // 配对:每条 tool 消息的 tool_call_id 都能在某条 assistant 的 tool_calls 里找到
        for m in &messages {
            if m.role == "tool" {
                let cid = m.tool_call_id.as_deref().unwrap();
                let paired = messages.iter().any(|a| {
                    a.role == "assistant"
                        && a.tool_calls
                            .as_ref()
                            .is_some_and(|cs| cs.iter().any(|c| c.id == cid))
                });
                assert!(paired, "tool 消息 {cid} 的 assistant 配对不得被破坏");
            }
        }
        // 被摘要轮的 assistant:tool_calls 保留(结构配对),reasoning 清空
        let a0 = messages
            .iter()
            .find(|a| {
                a.tool_calls
                    .as_ref()
                    .is_some_and(|cs| cs.iter().any(|c| c.id == "call-0"))
            })
            .unwrap();
        assert!(a0.tool_calls.is_some(), "被摘要轮的 tool_calls 不得删除");
        assert!(
            a0.reasoning_content.is_none(),
            "被摘要轮的 reasoning_content 应清空(省预算)"
        );
    }

    /// 关闭语义:轮数未超 keep 且预算禁用(0)时原样不动;无工具循环时无操作;
    /// 非工具循环消息(尾部 assistant 文本)不受摘要影响
    #[test]
    fn tool_history_disabled_or_within_keep_is_noop() {
        let mut ts = crate::services::token_service::TokenService::new();
        // 轮数 2 <= keep 4,预算 0 = 禁用 → 不动
        let mut messages = loop_messages(2, 5000);
        let original = messages.clone();
        trim_tool_history(&mut messages, 4, 0, &mut ts, "deepseek-v4-flash");
        assert_eq!(
            serde_json::to_string(&messages).unwrap(),
            serde_json::to_string(&original).unwrap(),
            "未超 keep 且预算禁用时不得改动"
        );
        // 无工具循环(纯 system+user)→ 无操作
        let mut plain = vec![
            LlmMessage::plain("system", "系统提示"),
            LlmMessage::plain("user", "目标"),
        ];
        trim_tool_history(&mut plain, 1, 1, &mut ts, "deepseek-v4-flash");
        assert_eq!(plain.len(), 2);
        assert_eq!(plain[1].content, "目标");
        // 尾部非工具 assistant 文本(模型最终回复途中)不受摘要影响
        let mut with_tail = loop_messages(4, 10);
        with_tail.push(LlmMessage::plain("assistant", "正在整理最终答案"));
        trim_tool_history(&mut with_tail, 2, 0, &mut ts, "deepseek-v4-flash");
        assert_eq!(
            with_tail.last().unwrap().content,
            "正在整理最终答案",
            "非工具循环的尾部 assistant 消息不得被动"
        );
    }

    // ===== 2026-09-14:工具参数回收(plan 模式 prompt 失控修复)=====

    /// 单轮参数体量即超预算时仍能收敛(此前的核心缺陷:闸门硬编码保底最近一轮,
    /// 单轮超预算时永远无法达标 → prompt 无界膨胀,实测 88 万 token)
    #[test]
    fn tool_history_single_round_oversized_args_still_converges() {
        let mut ts = crate::services::token_service::TokenService::new();
        let model = "gpt-4o-mini";
        // 3 轮,每轮参数巨大(约 4000 字符),tool 输出很小
        let mut messages = vec![
            LlmMessage::plain("system", "系统提示"),
            LlmMessage::plain("user", "任务目标"),
        ];
        for i in 0..3 {
            messages.extend(tool_round_with_args(
                "write",
                &format!("call-{i}"),
                "ok",
                &format!("{{\"content\":\"{}\"}}", "参".repeat(4000)),
            ));
        }
        // 极小预算:即便摘要掉旧轮内容,剩下的大参数也必然超标
        let outcome = trim_tool_history(&mut messages, 4, 200, &mut ts, model);

        assert!(
            outcome.reclaimed_argument_rounds > 0,
            "应发生参数回收: {outcome:?}"
        );
        // 参数已被回收为占位 → 总量应大幅下降且收敛
        let total = ts.count_message_tokens(&messages, model);
        assert!(
            total <= 200,
            "参数回收后必须收敛到预算内,total={total},outcome={outcome:?}"
        );
        assert!(outcome.converged, "必须报告已收敛: {outcome:?}");
    }

    /// 参数回收保持合法 JSON 与 id(严格后端会解析 arguments,非法即 400)
    #[test]
    fn tool_history_reclaimed_arguments_stay_valid_json_and_keep_ids() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "s"),
            LlmMessage::plain("user", "u"),
        ];
        for i in 0..3 {
            messages.extend(tool_round_with_args(
                "write",
                &format!("call-{i}"),
                "ok",
                &format!("{{\"content\":\"{}\"}}", "x".repeat(4000)),
            ));
        }
        trim_tool_history(&mut messages, 4, 200, &mut ts, "gpt-4o-mini");

        for m in messages.iter().filter(|m| m.role == "assistant") {
            for c in m.tool_calls.as_ref().unwrap() {
                // 占位必须是合法 JSON 对象
                let parsed: serde_json::Value = serde_json::from_str(&c.arguments)
                    .unwrap_or_else(|e| panic!("占位必须是合法 JSON: {} ({e})", c.arguments));
                assert_eq!(parsed["_trimmed"], serde_json::json!(true));
                // id 与 name 保留 → 配对可用
                assert!(c.id.starts_with("call-"), "id 不得改动: {}", c.id);
                assert_eq!(c.name, "write", "name 不得改动");
            }
        }
        // 配对完整:每条 tool 消息仍能反查到 assistant
        for m in messages.iter().filter(|m| m.role == "tool") {
            let cid = m.tool_call_id.as_deref().unwrap();
            assert!(
                messages.iter().any(|a| a
                    .tool_calls
                    .as_ref()
                    .is_some_and(|cs| cs.iter().any(|c| c.id == cid))),
                "tool {cid} 配对不得破坏"
            );
        }
    }

    /// 参数回收幂等:二次调用不再改动
    #[test]
    fn tool_history_argument_reclaim_is_idempotent() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "s"),
            LlmMessage::plain("user", "u"),
        ];
        for i in 0..3 {
            messages.extend(tool_round_with_args(
                "write",
                &format!("call-{i}"),
                "ok",
                &format!("{{\"c\":\"{}\"}}", "x".repeat(3000)),
            ));
        }
        trim_tool_history(&mut messages, 4, 200, &mut ts, "gpt-4o-mini");
        let once = serde_json::to_string(&messages).unwrap();
        trim_tool_history(&mut messages, 4, 200, &mut ts, "gpt-4o-mini");
        assert_eq!(
            serde_json::to_string(&messages).unwrap(),
            once,
            "参数回收必须幂等"
        );
    }

    /// 预算充足时不做多余回收(不误伤)
    #[test]
    fn tool_history_no_reclaim_when_within_budget() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "s"),
            LlmMessage::plain("user", "u"),
        ];
        for i in 0..3 {
            messages.extend(tool_round_with_args(
                "read",
                &format!("call-{i}"),
                "ok",
                "{\"path\":\"/tmp/a\"}",
            ));
        }
        let outcome = trim_tool_history(&mut messages, 4, 100_000, &mut ts, "gpt-4o-mini");
        assert_eq!(outcome.reclaimed_argument_rounds, 0, "预算充足不得回收参数");
        assert!(outcome.converged);
        assert!(
            messages.iter().any(|m| m
                .tool_calls
                .as_ref()
                .is_some_and(|cs| cs.iter().any(|c| c.arguments.contains("path")))),
            "参数原文应保留"
        );
    }

    /// 批次 3(HARNESS3-3)的公共构造:写类工具轮,参数含长正文(4000 字符)必然被回收。
    fn write_round(call_id: &str, name: &str, args: &str) -> Vec<LlmMessage> {
        tool_round_with_args(name, call_id, &"结果".repeat(600), args)
    }

    /// **写类工具被摘要后,目标路径仍留在占位里** —— 这是台账那条实测缺陷的正解:
    /// 旧占位只剩「工具 "fs_write" 原输出约 N 字符」,模型跨压缩后不知道自己改过哪些文件,
    /// 于是重复读、重复改。
    #[test]
    fn tool_history_summary_keeps_state_anchor_for_write_tools() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "s"),
            LlmMessage::plain("user", "u"),
        ];
        // 四轮:keep_rounds=1 → 前三轮被摘要化,最后一轮**原样保留**(所以断言只看前三条;
        // 早期版本拿最后一轮的 fs_read 断言「不带锚点」是错的——那一轮压根没被摘要)
        messages.extend(write_round(
            "c0",
            "fs_write",
            &format!(
                "{{\"path\":\"src/app/mod.rs\",\"content\":\"{}\"}}",
                "内".repeat(4000)
            ),
        ));
        messages.extend(write_round(
            "c1",
            "fs_edit",
            "{\"path\":\"src/db/repo.rs\",\"old\":\"a\",\"new\":\"b\"}",
        ));
        messages.extend(write_round(
            "c2",
            "fs_read",
            &format!(
                "{{\"path\":\"src/x.rs\",\"content\":\"{}\"}}",
                "y".repeat(4000)
            ),
        ));
        messages.extend(write_round("c3", "todo", "{}"));
        trim_tool_history(&mut messages, 1, 0, &mut ts, "gpt-4o-mini");

        let tool_contents: Vec<&str> = messages
            .iter()
            .filter(|m| m.role == "tool")
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(tool_contents.len(), 4);
        assert!(
            tool_contents[0].starts_with(TOOL_HISTORY_SUMMARY_PREFIX),
            "前置:第一轮应已被摘要化: {}",
            tool_contents[0]
        );
        assert!(
            tool_contents[0].contains("src/app/mod.rs"),
            "fs_write 的占位应带目标路径,实际: {}",
            tool_contents[0]
        );
        assert!(
            tool_contents[1].contains("src/db/repo.rs"),
            "fs_edit 同理,实际: {}",
            tool_contents[1]
        );
        // 只读工具**不带**锚点(回收口径不退化:读操作的 path 没必要进历史)
        assert!(
            tool_contents[2].starts_with(TOOL_HISTORY_SUMMARY_PREFIX)
                && !tool_contents[2].contains("src/x.rs"),
            "只读工具被摘要但不带锚点,实际: {}",
            tool_contents[2]
        );
        assert!(tool_contents[0].contains("fs_write"), "工具名仍须可见");
    }

    /// bash 的锚点是**命令首行**:多行命令不得整条塞回历史。
    #[test]
    fn bash_anchor_keeps_only_first_line() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "s"),
            LlmMessage::plain("user", "u"),
        ];
        let long_cmd =
            "cargo test --all\r\n&& echo 一堆后续输出\r\n".to_string() + &"z".repeat(400);
        let args = format!("{{\"command\":{}}}", serde_json::Value::String(long_cmd));
        messages.extend(write_round("b0", "bash", &args));
        messages.extend(write_round("b1", "bash", "{\"command\":\"echo second\"}"));
        trim_tool_history(&mut messages, 1, 0, &mut ts, "gpt-4o-mini");
        let first = messages
            .iter()
            .find(|m| m.role == "tool")
            .map(|m| m.content.clone())
            .unwrap_or_default();
        assert!(
            first.contains("cargo test --all"),
            "应保留命令首行: {first}"
        );
        assert!(
            !first.contains("一堆后续输出"),
            "只取首行,不得把整条多行命令塞回历史: {first}"
        );
    }

    /// `fs_patch` 的锚点是**补丁目标路径清单**(值制),不是无信息量的首行
    /// 「*** Begin Patch」——跨压缩后模型仍知道这轮补丁动过哪些文件(Q6)。
    #[test]
    fn patch_tool_anchor_lists_target_files_in_summary() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "s"),
            LlmMessage::plain("user", "u"),
        ];
        let patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** Add File: src/b.rs\n+z\n*** End Patch";
        let args = format!(
            "{{\"patch\":{}}}",
            serde_json::Value::String(patch.to_string())
        );
        messages.extend(write_round("p0", "fs_patch", &args));
        messages.extend(write_round("p1", "todo", "{}"));
        messages.extend(write_round("p2", "todo", "{}"));
        messages.extend(write_round("p3", "todo", "{}"));
        trim_tool_history(&mut messages, 1, 0, &mut ts, "gpt-4o-mini");
        let first = messages
            .iter()
            .find(|m| m.role == "tool")
            .map(|m| m.content.clone())
            .unwrap_or_default();
        assert!(
            first.contains("files=src/a.rs, src/b.rs"),
            "锚点应为补丁目标路径清单: {first}"
        );
        assert!(
            !first.contains("*** Begin Patch"),
            "不得把无信息量的补丁首行当锚点: {first}"
        );
    }

    /// `fs_patch` 的参数回收占位同样是**合法 JSON**,且 `files` 键带同一清单
    /// (摘要句与占位两处消费同源,由 anchor_of 统一分派)。
    #[test]
    fn patch_tool_anchor_survives_argument_reclaim() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "s"),
            LlmMessage::plain("user", "u"),
        ];
        for i in 0..3 {
            let args = format!(
                "{{\"patch\":{},\"pad\":\"{}\"}}",
                serde_json::Value::String("*** Update File: src/a.rs\n@@\n-x\n+y\n".to_string()),
                "x".repeat(4000)
            );
            messages.extend(write_round(&format!("p{i}"), "fs_patch", &args));
        }
        let outcome = trim_tool_history(&mut messages, 4, 200, &mut ts, "gpt-4o-mini");
        assert!(outcome.reclaimed_argument_rounds > 0, "{outcome:?}");
        for m in messages.iter().filter(|m| m.role == "assistant") {
            for c in m.tool_calls.as_ref().unwrap() {
                let parsed: serde_json::Value = serde_json::from_str(&c.arguments)
                    .unwrap_or_else(|e| panic!("占位必须是合法 JSON: {} ({e})", c.arguments));
                assert_eq!(parsed["_trimmed"], serde_json::json!(true));
                assert_eq!(
                    parsed["files"],
                    serde_json::json!("src/a.rs"),
                    "回收后应仍留着补丁目标路径: {}",
                    c.arguments
                );
            }
        }
    }

    /// **参数回收后锚点仍在占位 JSON 里,且仍是合法 JSON**
    /// (严格后端会解析 `arguments`,非法即 400;而参数恰恰是路径的唯一来源)。
    #[test]
    fn reclaimed_arguments_keep_anchor_and_stay_valid_json() {
        let mut ts = crate::services::token_service::TokenService::new();
        let mut messages = vec![
            LlmMessage::plain("system", "s"),
            LlmMessage::plain("user", "u"),
        ];
        for i in 0..3 {
            messages.extend(write_round(
                &format!("c{i}"),
                "fs_write",
                &format!(
                    "{{\"path\":\"src/f{i}.rs\",\"content\":\"{}\"}}",
                    "x".repeat(4000)
                ),
            ));
        }
        // 极小预算:逼出「摘要 + 参数回收」两步都跑
        let outcome = trim_tool_history(&mut messages, 4, 200, &mut ts, "gpt-4o-mini");
        assert!(outcome.reclaimed_argument_rounds > 0, "{outcome:?}");
        for m in messages.iter().filter(|m| m.role == "assistant") {
            for c in m.tool_calls.as_ref().unwrap() {
                let parsed: serde_json::Value = serde_json::from_str(&c.arguments)
                    .unwrap_or_else(|e| panic!("占位必须是合法 JSON: {} ({e})", c.arguments));
                assert_eq!(parsed["_trimmed"], serde_json::json!(true));
                assert!(
                    parsed["path"]
                        .as_str()
                        .is_some_and(|p| p.starts_with("src/f")),
                    "回收后应仍留着目标路径: {}",
                    c.arguments
                );
                assert!(
                    parsed["chars"].is_number(),
                    "原始字符数要保留: {}",
                    c.arguments
                );
            }
        }
    }

    /// **锚点不等于放宽预算**:带锚点的摘要仍须远小于原文,且重复调用幂等
    /// (否则本批就成了「为了记状态把历史灌回去」,正是 R3b 关掉的口子)。
    #[test]
    fn anchor_does_not_defeat_reclamation_and_is_idempotent() {
        let mut ts = crate::services::token_service::TokenService::new();
        let model = "gpt-4o-mini";
        let build = || {
            let mut messages = vec![
                LlmMessage::plain("system", "s"),
                LlmMessage::plain("user", "u"),
            ];
            for i in 0..4 {
                messages.extend(write_round(
                    &format!("c{i}"),
                    "fs_write",
                    &format!(
                        "{{\"path\":\"src/m{}.rs\",\"content\":\"{}\"}}",
                        i,
                        "x".repeat(4000)
                    ),
                ));
            }
            messages
        };
        let mut messages = build();
        let before = ts.count_message_tokens(&messages, model);
        trim_tool_history(&mut messages, 1, 0, &mut ts, model);
        let after = ts.count_message_tokens(&messages, model);
        // 回收力度不退化的**可直接核验形态**:每条被摘要化的 tool 消息都必须是有界短句。
        // (不用「总量必须降到 1/N」这类断言:最近一轮按设计整轮保留,比例随轮数浮动,
        //  早期版本据此写 20 倍就是把断言定在了被测性质之外 —— 自己踩到并改正。)
        let summarized: Vec<&str> = messages
            .iter()
            .filter(|m| m.role == "tool")
            .map(|m| m.content.as_str())
            .filter(|c| c.starts_with(TOOL_HISTORY_SUMMARY_PREFIX))
            .collect();
        assert_eq!(summarized.len(), 3, "四轮 keep_rounds=1 → 前三轮应被摘要化");
        for c in &summarized {
            assert!(
                c.chars().count() < 200,
                "带锚点的占位必须仍是有界短句(否则等于没摘),实际 {} 字符: {}",
                c.chars().count(),
                c
            );
        }
        assert!(
            after * 3 < before,
            "总回收量应大幅下降:before={before} after={after}"
        );
        // 幂等:再摘要一轮不应有任何字面变化(锚点也不得重复追加)
        let snapshot: Vec<String> = messages.iter().map(|m| m.content.clone()).collect();
        trim_tool_history(&mut messages, 1, 0, &mut ts, model);
        for (m, old) in messages.iter().zip(snapshot.iter()) {
            assert_eq!(m.content, *old, "重复调用必须幂等");
        }
    }
}
