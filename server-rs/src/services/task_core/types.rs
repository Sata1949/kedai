// 任务核心共享类型(批次 B.3 依赖倒置):任务引擎与任务服务两侧共用的纯数据类型,
// 自 task_service 机械搬迁至此,使 task_engine 只依赖 task_core、不再反向依赖宿主服务。
use crate::models::types::ToolCallArgs;

/// 截断自愈留痕的中性 DTO(批次 4.2 依赖倒置收口)。
///
/// 历史上 `TaskBackend::record_self_heals` 直接引用 `agents::engine::executor::SelfHealRecord`,
/// 使 task_core 的宿主能力缝反向依赖 agents 层(倒置不彻底)。改为本中性结构承载四个
/// 落库所需字段,由 task_engine(已依赖 agents 层)在调用边界转换后传入宿主侧;
/// task_core 本身不再出现 agents 层类型。
/// 字段语义与 `SelfHealRecord` 一一对应,不得漂移(宿主侧 db.rs::record_self_heals 消费)。
pub(crate) struct TruncationHeal {
    /// 触发原因描述(落 response_summary;如「返回空内容(已达 token 上限)」)
    pub note: String,
    /// 被截断调用的 token 用量(Err 形态拿不到,记 0)
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    /// 被截断调用的 finish_reason(Ok 形态恒 Some("length");Err 形态为 None)
    pub finish_reason: Option<String>,
    /// 重发使用的 max_tokens(翻倍后,上限截断自愈封顶)
    pub retried_max_tokens: u32,
}

/// 任务模式单次 LLM 调用的完整产出:正文 + 诊断信息。
/// 诊断字段来自流式 Usage/Finish/Reasoning 块,用于日志排障、空输出分级重试与 usage 落库。
pub(crate) struct TaskGenOutput {
    pub text: String,
    /// stop/length/content_filter 等;上游未下发时为 None
    pub finish_reason: Option<String>,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    /// completion 中推理消耗的 token(推理模型;0 = 无观测)
    pub reasoning_tokens: i64,
    /// prompt 缓存命中 token(CACHE-TRIM-2;无缓存字段的提供商恒为 0)
    pub prompt_cache_hit_tokens: i64,
    /// prompt 缓存未命中 token(CACHE-TRIM-2;无缓存字段的提供商恒为 0)
    pub prompt_cache_miss_tokens: i64,
    /// 推理正文字符数(reasoning_content 流;与 reasoning_tokens 互补,部分上游只给其一)
    pub reasoning_chars: usize,
    /// 本次调用模型请求的工具调用(仅下发 tools 的调用可能非空;问题②规划器侦察轮用,
    /// 其余调用方恒空)。来自流式 ToolCall 块聚合(与 execute_generation 同口径)。
    pub tool_calls: Vec<ToolCallArgs>,
    /// **未下发工具**的本轮仍到达的 ToolCall 块数(TM-EMPTY-1):协议异常形态,
    /// 聚合层按既有纪律丢弃(不入 `tool_calls`、记 warn),此处只留计数供
    /// 规划器侦察终轮判定「空文本 + tool_call」并触发一次纯文本提醒;其余调用方恒 0。
    pub dropped_tool_calls: usize,
}

impl TaskGenOutput {
    /// 由累计 `TokenUsage` 构造落库用产出（CACHE-TRIM-2：保留 prompt 缓存命中/未命中统计）。
    pub(crate) fn from_token_usage(usage: &crate::models::types::TokenUsage) -> Self {
        Self::from_counts(
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.prompt_cache_hit_tokens,
            usage.prompt_cache_miss_tokens,
        )
    }

    /// 由基础计数构造空正文产出（供自愈补记 / 重试结转复用）。
    pub(crate) fn from_counts(
        prompt_tokens: i64,
        completion_tokens: i64,
        prompt_cache_hit_tokens: i64,
        prompt_cache_miss_tokens: i64,
    ) -> Self {
        Self {
            text: String::new(),
            finish_reason: None,
            prompt_tokens,
            completion_tokens,
            reasoning_tokens: 0,
            prompt_cache_hit_tokens,
            prompt_cache_miss_tokens,
            reasoning_chars: 0,
            tool_calls: Vec::new(),
            dropped_tool_calls: 0,
        }
    }
}
