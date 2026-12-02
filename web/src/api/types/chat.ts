// 聊天流 / SSE 事件域类型(对齐后端 SseEvent 线格式)。

import type { TaskEvent } from './task';
import type { ToolRisk } from './tools';

export interface TokenUsage {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  context_tokens: number;
  /** prompt 缓存命中 token(DeepSeek 等提供商;无缓存字段时为 0),用于计算当前命中率 */
  prompt_cache_hit_tokens: number;
  /** prompt 缓存未命中 token(命中 + 未命中 = prompt_tokens) */
  prompt_cache_miss_tokens: number;
}

export type SseEvent =
  | { type: 'token'; text: string }
  /** 隐藏草稿(deep/agent 流程第 1 步产物,RPFLOW):不进消息气泡,仅 Agent 面板折叠展示 */
  | { type: 'draft'; text: string }
  /** 思考正文增量(推理模型 reasoning_content / reasoning / <think> 分块,由 emit_reasoning 开关控制) */
  | { type: 'reasoning'; text: string }
  /** 正文整段替换(RP Flow 反思定点修正或回退重试清屏) */
  | { type: 'content_replace'; content: string; clear_thinking?: boolean }
  | { type: 'step'; step: string; detail?: string; index?: number; total?: number }
  | { type: 'tool_call'; name: string; input: unknown; call_id?: string; render_kind?: string; origin?: string }
  | {
      type: 'tool_authorization_required';
      name: string;
      risk: ToolRisk;
      reason: string;
      run_id: string;
      call_id: string;
      origin?: string;
      /** 2026-11-06 三档授权加性字段;旧服务端不下发,前端按可选处理 */
      session_id?: string;
      code?: string;
      input_preview?: string;
    }
  | {
      type: 'tool_authorization_resolved';
      name: string;
      run_id: string;
      call_id: string;
      session_id?: string;
      decision: 'allow' | 'deny' | 'timeout' | 'cancelled';
      detail?: string;
    }
  | { type: 'tool_result'; name: string; output: unknown; call_id?: string; render_kind?: string; origin?: string; snapshot_id?: string }
  | { type: 'vars'; stat_data: Record<string, unknown> }
  | { type: 'interrupted' }
  /** 上游请求重试中(HB-4):非终态提示事件,成功后照常继续 token/finish */
  | { type: 'retry'; attempt: number; max: number; reason: string }
  | { type: 'error'; code: string; message: string; retryable: boolean }
  | { type: 'finish'; usage: TokenUsage; content: string; finish_reason?: string }
  | TaskEvent;
