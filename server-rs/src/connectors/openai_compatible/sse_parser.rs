// SSE 增量解析:事件切分 / delta 聚合 / usage 解析(自 openai_compatible.rs 迁入)
use super::tool_accum::PendingToolCalls;
use crate::models::llm_error::{LlmError, LlmErrorKind};
use crate::models::types::LlmStreamChunk;
use serde_json::Value;

#[derive(Default)]
pub(super) struct SseParser {
    buffer: Vec<u8>,
    pending_tools: PendingToolCalls,
    think_tag: ThinkTagSplitter,
    done: bool,
    /// 连续非 JSON data 行计数(兼容 keepalive 等;超阈值视为协议损坏)
    bad_json_count: usize,
}

/// 正文流式 `<think>...</think>` 剥离状态机(兼容把思考链内联在 `delta.content` 的推理模型):
/// 精确处理跨 chunk 截断的标签前缀(`<th` + `ink>`),正常流零延迟直出。
#[derive(Default)]
struct ThinkTagSplitter {
    in_think: bool,
    pending: String,
    trim_leading_nl: bool,
}

impl ThinkTagSplitter {
    fn emit(in_think: bool, text: &str, out: &mut Vec<LlmStreamChunk>) {
        if text.is_empty() {
            return;
        }
        if in_think {
            out.push(LlmStreamChunk::Reasoning(text.to_string()));
        } else {
            out.push(LlmStreamChunk::Token(text.to_string()));
        }
    }

    fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
        let hb = haystack.as_bytes();
        let nb = needle.as_bytes();
        if hb.len() < nb.len() {
            return None;
        }
        for i in 0..=hb.len() - nb.len() {
            if hb[i] == b'<' && hb[i..i + nb.len()].eq_ignore_ascii_case(nb) {
                return Some(i);
            }
        }
        None
    }

    fn trailing_prefix_len(haystack: &str, needle: &str) -> usize {
        let hb = haystack.as_bytes();
        let nb = needle.as_bytes();
        let max_len = hb.len().min(nb.len().saturating_sub(1));
        for len in (1..=max_len).rev() {
            let start = hb.len() - len;
            if hb[start] == b'<' && hb[start..].eq_ignore_ascii_case(&nb[..len]) {
                return len;
            }
        }
        0
    }

    fn push(&mut self, chunk: &str, out: &mut Vec<LlmStreamChunk>) {
        self.pending.push_str(chunk);
        loop {
            if self.trim_leading_nl {
                let trimmed_len = self
                    .pending
                    .bytes()
                    .take_while(|&b| b == b'\n' || b == b'\r')
                    .count();
                if trimmed_len > 0 {
                    self.pending.drain(..trimmed_len);
                }
                if !self.pending.is_empty() {
                    self.trim_leading_nl = false;
                } else {
                    break;
                }
            }
            if self.pending.is_empty() {
                break;
            }
            let tag = if self.in_think { "</think>" } else { "<think>" };
            if let Some(pos) = Self::find_ascii_ci(&self.pending, tag) {
                Self::emit(self.in_think, &self.pending[..pos], out);
                self.pending.drain(..pos + tag.len());
                self.in_think = !self.in_think;
                if !self.in_think {
                    self.trim_leading_nl = true;
                }
                continue;
            }
            let keep = Self::trailing_prefix_len(&self.pending, tag);
            let split = self.pending.len() - keep;
            if split > 0 {
                Self::emit(self.in_think, &self.pending[..split], out);
                self.pending.drain(..split);
            }
            break;
        }
    }

    fn flush(&mut self, out: &mut Vec<LlmStreamChunk>) {
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            Self::emit(self.in_think, &rest, out);
        }
    }
}

/// 非 JSON data 行容忍阈值:低于此值静默忽略(兼容 keepalive/注释行),
/// 达到后报错,避免上游错误被无限吞掉导致「空成功响应」
pub(super) const MAX_BAD_JSON_EVENTS: usize = 20;

impl SseParser {
    /// 推入一段网络字节,产出可消费的流块。
    ///
    /// 返回值 = 本次解析出的**有效数据事件**数(合法 JSON 的 `data:`、或 `[DONE]`)。
    /// 上游的空闲判定依赖它:SSE 注释/心跳行(`:` 开头、无 `data:` 前缀)同样是字节,
    /// 但不是产出,不得让停滞的流无限续命(2026-09-18 修正;此前按「收到任何字节」
    /// 判活,上游建流后只发 `: ping` 即可让读取永久挂起)。
    pub(super) fn push(
        &mut self,
        bytes: &[u8],
        out: &mut Vec<LlmStreamChunk>,
    ) -> Result<usize, LlmError> {
        self.buffer.extend_from_slice(bytes);
        let mut data_events = 0usize;
        while let Some((end, separator_len)) = find_event_end(&self.buffer) {
            let event = self.buffer.drain(..end).collect::<Vec<_>>();
            self.buffer.drain(..separator_len);
            if self.parse_event(&event, out)? {
                data_events += 1;
            }
        }
        Ok(data_events)
    }

    pub(super) fn finish(&mut self, out: &mut Vec<LlmStreamChunk>) -> Result<(), LlmError> {
        if !self.buffer.is_empty() {
            let event = std::mem::take(&mut self.buffer);
            self.parse_event(&event, out)?;
        }
        self.think_tag.flush(out);
        self.pending_tools.flush(out)
    }

    pub(super) fn is_done(&self) -> bool {
        self.done
    }

    /// 解析单个事件;返回值表示「是否为有效数据事件」(推进信号,见 `push` 文档)。
    fn parse_event(
        &mut self,
        event: &[u8],
        out: &mut Vec<LlmStreamChunk>,
    ) -> Result<bool, LlmError> {
        let text = std::str::from_utf8(event)
            .map_err(|e| LlmError::generation(format!("SSE 响应不是有效 UTF-8: {e}")))?;
        let payload = text
            .lines()
            .filter_map(|line| {
                line.strip_suffix('\r')
                    .unwrap_or(line)
                    .strip_prefix("data:")
            })
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join("\n");
        if payload.is_empty() {
            return Ok(false);
        }
        if payload.trim() == "[DONE]" {
            self.done = true;
            self.think_tag.flush(out);
            self.pending_tools.flush(out)?;
            return Ok(true);
        }
        // 非 JSON data 行:兼容 keepalive/注释(计数容忍),超阈值视为协议损坏。
        // 标准 OpenAI error 对象({"error":{...}})直接暴露为错误,不再静默吞掉。
        let v: Value = match serde_json::from_str(&payload) {
            Ok(value) => value,
            Err(_) => {
                self.bad_json_count += 1;
                if self.bad_json_count >= MAX_BAD_JSON_EVENTS {
                    let sample: String = payload.chars().take(200).collect();
                    return Err(LlmError::generation(format!(
                        "上游返回过多非 JSON data 事件({} 个),疑似协议损坏: {sample}",
                        self.bad_json_count
                    )));
                }
                // 非 JSON 不是推进信号:容忍但不算上游有产出
                return Ok(false);
            }
        };
        // 标准错误对象:暴露给调用方,避免前端收到「空成功 finish」
        if let Some(err) = v.get("error") {
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("未知上游错误");
            let err_type = err.get("type").and_then(Value::as_str).unwrap_or("");
            let text = if err_type.is_empty() {
                format!("上游返回错误: {message}")
            } else {
                format!("上游返回错误 [{err_type}]: {message}")
            };
            // 流内错误对象的分类取自上游**结构化字段** type/code(协议词汇),
            // 不解析面向人的 message——HTTP 200 的流内报错此前靠文案子串才被判为
            // 限流/鉴权,一律归 generation_failed 会让可重试的瞬时限流变成不可重试。
            return Err(LlmError::new(classify_upstream_error_object(err), text));
        }
        // 合法 JSON 事件到来即重置连续计数
        self.bad_json_count = 0;
        if let Some(content) = v
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
        {
            if !content.is_empty() {
                self.think_tag.push(content, out);
            }
        }
        // 兼容 OpenAI/DeepSeek `reasoning_content` 与 OpenRouter/vLLM/Ollama `reasoning`
        let reasoning = v
            .pointer("/choices/0/delta/reasoning_content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                v.pointer("/choices/0/delta/reasoning")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            });
        if let Some(reasoning) = reasoning {
            out.push(LlmStreamChunk::Reasoning(reasoning.to_string()));
        }
        if let Some(calls) = v
            .pointer("/choices/0/delta/tool_calls")
            .and_then(Value::as_array)
        {
            for call in calls {
                let index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
                let entry = self.pending_tools.entry(
                    &index.to_string(),
                    index as usize,
                    &format!("call_{index}"),
                );
                if let Some(id) = call
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    entry.id = id.to_string();
                }
                if let Some(name) = call
                    .pointer("/function/name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                {
                    entry.name = name.to_string();
                }
                if let Some(arguments) = call.pointer("/function/arguments").and_then(Value::as_str)
                {
                    entry.arguments.push_str(arguments);
                }
            }
        }
        if let Some(usage) = v.get("usage") {
            let (
                prompt_tokens,
                completion_tokens,
                total_tokens,
                prompt_cache_hit_tokens,
                prompt_cache_miss_tokens,
                reasoning_tokens,
            ) = parse_usage(usage);
            out.push(LlmStreamChunk::Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens,
                prompt_cache_hit_tokens,
                prompt_cache_miss_tokens,
                reasoning_tokens,
            });
        }
        // finish_reason 处理:
        // - tool_calls:flush 工具调用(确保参数聚合完整),并同样产出 Finish 块——
        //   带工具轮此前 finish 无值,任务模式调用面板的 finish 列空白(2026-09-10
        //   六模式实测修复 F6);Finish 块不进事件流,仅上层 process_chunk 消费,
        //   且截断自愈只认 length,故不影响既有行为。
        // - 其他非空值(stop/length/content_filter 等)产出 Finish 块供上层诊断
        //   (任务模式据此区分「真空响应」与「max_tokens 截断」)。
        // 不提前 flush 半截工具调用,残留的 pending 由 finish() 在流结束时统一兜底。
        if let Some(reason) = v
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
        {
            if reason == "tool_calls" {
                self.pending_tools.flush(out)?;
            }
            if !reason.is_empty() {
                out.push(LlmStreamChunk::Finish {
                    reason: reason.to_string(),
                });
            }
        }
        Ok(true)
    }
}

/// 流内错误对象 → 分类:读上游**枚举化的** `error.type`/`error.code` 字段。
///
/// 这是协议字段翻译(OpenAI 兼容错误对象的既定词汇),不是对自由文案的子串猜测——
/// 判定只发生在连接器边界,分类结果随错误向上层传递,上层不再解析文案。
/// 无匹配时按可重试的上游故障处理(与 HTTP 5xx/连接中断同语义)。
/// 三方言共用:Anthropic 的 `error.type`(rate_limit_error/overloaded_error 等)同走本函数。
pub(super) fn classify_upstream_error_object(err: &Value) -> LlmErrorKind {
    let hint = ["type", "code"]
        .iter()
        .filter_map(|k| err.get(*k).and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    // 判定顺序与批次 4.3 前的文案匹配保持一致:超时 > 限流 > 鉴权 > 其他
    if hint.contains("timeout") {
        LlmErrorKind::Timeout
    } else if hint.contains("rate_limit") || hint.contains("too_many_requests") {
        LlmErrorKind::RateLimited
    } else if hint.contains("authentication")
        || hint.contains("permission")
        || hint.contains("unauthorized")
        || hint.contains("invalid_api_key")
    {
        LlmErrorKind::AuthFailed
    } else {
        LlmErrorKind::Upstream
    }
}

pub(super) fn find_event_end(buffer: &[u8]) -> Option<(usize, usize)> {
    let lf = buffer
        .windows(2)
        .position(|window| window == b"\n\n")
        .map(|index| (index, 2));
    let crlf = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| (index, 4));
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (Some(found), None) | (None, Some(found)) => Some(found),
        (None, None) => None,
    }
}

/// 从 OpenAI 兼容 usage 对象解析计数,返回 (prompt, completion, total, cache_hit, cache_miss, reasoning)。
/// 缓存字段两种风格取其一非空即可:
///   - DeepSeek 系:prompt_cache_hit_tokens / prompt_cache_miss_tokens 原样透传(优先);
///   - OpenAI 风格:prompt_tokens_details.cached_tokens 作为 hit,miss = prompt - cached 推导。
///
/// 两者都缺失(无缓存观测的提供商)时 hit/miss 为 0。
/// reasoning 取自 completion_tokens_details.reasoning_tokens(推理模型;无此字段为 0)。
pub(super) fn parse_usage(u: &Value) -> (i64, i64, i64, i64, i64, i64) {
    let prompt_tokens = u.get("prompt_tokens").and_then(|x| x.as_i64()).unwrap_or(0);
    let completion_tokens = u
        .get("completion_tokens")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let total_tokens = u.get("total_tokens").and_then(|x| x.as_i64()).unwrap_or(0);
    let reasoning_tokens = u
        .pointer("/completion_tokens_details/reasoning_tokens")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let deepseek_hit = u
        .get("prompt_cache_hit_tokens")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let deepseek_miss = u
        .get("prompt_cache_miss_tokens")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let openai_cached = u
        .pointer("/prompt_tokens_details/cached_tokens")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    // DeepSeek 字段优先;缺失时回退 OpenAI 风格(cached_tokens 为 hit,miss 推导)
    let (hit, miss) = if deepseek_hit > 0 || deepseek_miss > 0 {
        (deepseek_hit, deepseek_miss)
    } else if openai_cached > 0 {
        (openai_cached, (prompt_tokens - openai_cached).max(0))
    } else {
        (0, 0)
    };
    (
        prompt_tokens,
        completion_tokens,
        total_tokens,
        hit,
        miss,
        reasoning_tokens,
    )
}

#[cfg(test)]
mod think_tests {
    use super::*;

    #[test]
    fn parses_delta_reasoning_and_splits_inline_think_tags_across_chunks() {
        let mut p = SseParser::default();
        let mut out = Vec::new();
        // OpenRouter/vLLM 风格 delta.reasoning
        p.push(
            b"data: {\"choices\":[{\"delta\":{\"reasoning\":\"\xE6\x8E\xA8\xE7\x90\x86A\"}}]}\n\n",
            &mut out,
        )
        .unwrap();
        // 跨 chunk 切分的 <think>...</think> 与普通 <the> 非误伤
        let chunks = [
            "data: {\"choices\":[{\"delta\":{\"content\":\"<th\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"ink>内联思考</th\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"ink>\\n\\n正文<the>正常\"}}]}\n\n",
            "data: [DONE]\n\n",
        ];
        for c in chunks {
            p.push(c.as_bytes(), &mut out).unwrap();
        }
        p.finish(&mut out).unwrap();

        let reasoning: String = out
            .iter()
            .filter_map(|c| match c {
                LlmStreamChunk::Reasoning(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        let tokens: String = out
            .iter()
            .filter_map(|c| match c {
                LlmStreamChunk::Token(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(reasoning, "推理A内联思考");
        assert_eq!(tokens, "正文<the>正常");
    }
}
