// SSE 事件 → 状态变更(纯函数化:就地更新传入的状态片段,返回值字段变更与副作用钩子,store 负责应用)
// 事件语义与原 store.onSseEvent 完全一致,不改变任何对外行为。
import type { SseEvent, TokenUsage } from './api';
import type { MvuVars } from './mvu/mvuStore';

export interface AgentActivity {
  /** 当前执行阶段:planning | executing | tool_call | reflecting | finished | interrupted | error | idle */
  phase: string;
  stepText: string;
  detail: string;
  /** 隐藏草稿(deep/agent 流程第 1 步产物;默认隐藏,仅面板折叠展示) */
  draft: string;
  /** 推理链(完整步骤记录) */
  chain: Array<{ at: number; text: string; detail?: string }>;
  /** 工具调用预告 */
  pendingTool: { name: string; input: unknown } | null;
  /** 完整工具调用列表(AGENT 模式多轮) */
  toolCalls: Array<{
    name: string;
    input: unknown;
    output?: unknown;
    status: 'running' | 'done' | 'error' | 'authorization_required';
    callId?: string;
    runId?: string;
    risk?: 'safe' | 'sensitive' | 'dangerous';
    reason?: string;
    /** 工具展示意图(render intent),缺省 undefined → 前端回退 JSON 直出 */
    renderKind?: string;
    /** 工具来源(`builtin`/`plugin`/`mcp`;PLGM 3.3 起由 SSE 事件携带,缺省不显示徽章) */
    origin?: string;
    /** 本次执行成功落库的回退快照 id(批 D-1;写工具且快照开关开时由 tool_result 携带)。
     *  「回退到此处」按此精确匹配;缺省(旧记录/开关关)时按钮禁用并解释。 */
    snapshotId?: string;
  }>;
  /** 自定义流程(custom 模式)步骤进度;其余模式为 null */
  flowProgress: { index: number; total: number; name: string } | null;
  /**
   * 最近一次错误终态是否可重试(HB-4):由 error 事件写入,新的一轮 step/token 清除。
   * 面板据此决定是否给「重试」入口——鉴权/参数类错误重试没有意义。
   */
  retryable: boolean;
  /** RP Flow 后台延迟归档进行中(Finish 后异步执行,不阻塞输入) */
  archiving?: boolean;
}

/** 初始 Agent 活动状态(多处重置复用) */
export function idleAgent(): AgentActivity {
  return {
    phase: 'idle',
    stepText: '',
    detail: '',
    draft: '',
    chain: [],
    pendingTool: null,
    toolCalls: [],
    flowProgress: null,
    retryable: false,
    archiving: false,
  };
}

/** 界面消息(带前端临时字段) */
export interface UiMessage {
  id: number;
  role: 'user' | 'assistant' | 'system';
  content: string;
  /** 服务端宏展开后的显示文本(GET history 生成);编辑后本地清除,避免陈旧展示 */
  content_display?: string;
  /** 流式思考正文增量(与持久化 extra.thinking 同源,供气泡顶部折叠展示) */
  reasoning?: string;
  extra: Record<string, unknown>;
  /** 流式渲染中的部分内容 */
  streaming?: boolean;
}

/** swipe 版本数组元素:{ swipe_id, content, ts } */
export interface SwipeEntry {
  swipe_id: number;
  content: string;
  ts: number;
}

/** 当前激活版本索引;无 swipes(单版本)时返回 -1 */
export function swipeIndex(extra: Record<string, unknown>): number {
  const idx = extra.swipe_id;
  return typeof idx === 'number' && Number.isInteger(idx) ? idx : -1;
}

/** 版本总数;无 swipes 时为 0 */
export function swipeCount(extra: Record<string, unknown>): number {
  const arr = extra.swipes;
  return Array.isArray(arr) ? arr.length : 0;
}

/** 传入 reducer 的可变状态片段(agent / messages 就地更新,保持响应式引用) */
export interface SseStateSlice {
  agent: AgentActivity;
  messages: UiMessage[];
  generating: boolean;
  lastUsage: TokenUsage | null;
  contextTokens: number;
  mvuVariables: MvuVars;
}

/** reducer 返回的变更描述(值类型字段 + finish 侧效应钩子) */
export interface SseStateChanges {
  generating?: boolean;
  lastUsage?: TokenUsage | null;
  contextTokens?: number;
  mvuVariables?: MvuVars;
  /** finish 且非空正文:需要解析变量块的消息(store 负责调用 applyMvuUpdate) */
  applyMvuOn?: UiMessage | null;
  /** finish 事件应刷新历史(会话存在时) */
  reloadHistory?: boolean;
}

export function reduceSseEvent(state: SseStateSlice, event: SseEvent): SseStateChanges {
  const a = state.agent;
  switch (event.type) {
    case 'step':
      a.stepText = event.step;
      a.detail = event.detail ?? '';
      // 新一轮开始即清除上一轮的「可重试」标记(错误卡片随之收起)
      a.retryable = false;
      if (event.step === '计划中…') a.chain = [];
      a.chain.push({ at: Date.now(), text: event.step, detail: event.detail });
      // 反思重试:清空上一条流式 assistant 消息(含原地重生成正 id 槽位),避免两次生成内容拼接显示
      if (event.step === '重新生成') {
        const last = state.messages[state.messages.length - 1];
        if (last && last.role === 'assistant' && (last.id < 0 || last.streaming)) {
          last.content = '';
          last.reasoning = '';
          delete last.content_display;
        }
      }
      // 后台延迟归档状态跟踪(Finish 后异步执行,不阻塞输入与阅读)
      if (event.step === '归档与词条同步中…') {
        a.archiving = true;
      } else if (event.step === '归档与词条同步完成' || event.step === '归档未完成') {
        a.archiving = false;
      }
      // 自定义流程进度(custom 模式):按步骤名展示「x/y」
      if (event.index !== undefined && event.total !== undefined) {
        a.flowProgress = { index: event.index, total: event.total, name: event.detail ?? '' };
      }
      if (event.step === '计划中…') a.phase = 'planning';
      else if (event.step.includes('反思')) a.phase = 'reflecting';
      else if (event.step.includes('生成')) a.phase = 'executing';
      break;
    case 'tool_call':
      a.pendingTool = { name: event.name, input: event.input };
      a.toolCalls.push({ name: event.name, input: event.input, status: 'running', callId: event.call_id, renderKind: event.render_kind, origin: event.origin });
      a.phase = 'tool_call';
      a.chain.push({ at: Date.now(), text: `调用工具 ${event.name}`, detail: JSON.stringify(event.input) });
      break;
    case 'tool_authorization_required': {
      for (let i = a.toolCalls.length - 1; i >= 0; i--) {
        const t = a.toolCalls[i];
        if ((event.call_id ? t.callId === event.call_id : t.name === event.name) && t.status === 'running') {
          t.status = 'authorization_required';
          t.runId = event.run_id;
          t.risk = event.risk;
          t.reason = event.reason;
          break;
        }
      }
      const pending = [...a.toolCalls].reverse().find((t) => t.status === 'running');
      a.pendingTool = pending ? { name: pending.name, input: pending.input } : null;
      a.chain.push({ at: Date.now(), text: `工具 ${event.name} 等待授权`, detail: event.reason });
      break;
    }
    /**
     * 三档授权的收束事件(2026-11-06):允许 / 拒绝 / 超时 / 取消四条路径各发一条。
     *
     * 必须在这里接住——`default` 子句的穷尽性断言(`const exhaustive: never = event`)
     * 会让漏接的新变体直接编译失败(2026-11-07 CI `check-ubuntu` 实测 TS2322)。
     *
     * 状态迁移的取舍:
     * - `allow` → 回到 `running`。工具**还没真正执行**,终态由随后的 `tool_result`
     *   写入;此处若直接判 `done`,会让界面在执行前就显示「已完成」。
     * - 其余三档 → `error`,并把原因写进 `output.error`(与 `tool_result` 的错误形态
     *   一致,工具卡与结果渲染都按同一判据取红色)。
     * 无论哪档都要清 `pendingTool`:留着会让输入区一直显示「等待授权」。
     */
    case 'tool_authorization_resolved': {
      const target = [...a.toolCalls]
        .reverse()
        .find((t) => (event.call_id ? t.callId === event.call_id : t.name === event.name)
          && t.status === 'authorization_required');
      if (target) {
        if (event.decision === 'allow') {
          target.status = 'running';
        } else {
          const label = event.decision === 'deny' ? '拒绝'
            : event.decision === 'timeout' ? '超时'
              : '取消';
          target.status = 'error';
          target.output = { error: `工具授权${label}${event.detail ? `:${event.detail}` : ''}` };
        }
      }
      a.pendingTool = null;
      a.chain.push({
        at: Date.now(),
        text: `工具 ${event.name} 授权${event.decision === 'allow' ? '放行' : '未通过'}`,
        detail: event.detail ?? event.decision,
      });
      break;
    }
    case 'tool_result':
      a.pendingTool = null;
      // call_id 优先保证并行/同名工具结果稳定配对；旧服务端事件仍回退到同名逆序匹配。
      for (let i = a.toolCalls.length - 1; i >= 0; i--) {
        const t = a.toolCalls[i];
        if ((event.call_id ? t.callId === event.call_id : t.name === event.name)
          && (t.status === 'running' || t.status === 'authorization_required')) {
          t.output = event.output;
          t.status = t.output && typeof t.output === 'object' && 'error' in t.output ? 'error' : 'done';
          if (event.render_kind !== undefined) t.renderKind = event.render_kind;
          // 批 D-1:写工具成功落库的回退快照 id,绑定到本工具卡(「回退到此处」据此精确匹配)
          if (event.snapshot_id) t.snapshotId = event.snapshot_id;
          break;
        }
      }
      a.chain.push({ at: Date.now(), text: `工具 ${event.name} 返回`, detail: JSON.stringify(event.output) });
      break;
    case 'retry': {
      // 上游重试提示(HB-4):非终态——连接器正在退避等待下一轮请求。
      // 此前这段等待对界面完全不可见,表现为「停几十秒然后报错」;现在先在阶段行
      // 与推理链里给出「正在重试 (n/m)…」,随后的 token/finish 会自然覆盖阶段行。
      a.stepText = `正在重试 (${event.attempt}/${event.max})…`;
      a.detail = event.reason;
      a.chain.push({
        at: Date.now(),
        text: `请求上游重试 (${event.attempt}/${event.max})`,
        detail: event.reason,
      });
      break;
    }
    case 'token': {
      const last = state.messages[state.messages.length - 1];
      if (!last || last.role !== 'assistant') {
        state.messages.push({ id: -Date.now(), role: 'assistant', content: event.text, extra: {}, streaming: true });
      } else {
        last.content += event.text;
        last.streaming = true;
        delete last.content_display;
      }
      // 上游已开始出块:重试等待结束,阶段行交还给后续 step/finish
      if (a.stepText.startsWith('正在重试')) a.stepText = '生成中…';
      break;
    }
    case 'draft': {
      // 隐藏草稿(deep/agent 流程第 1 步):只进 Agent 面板折叠区,不产生消息气泡
      a.draft = event.text;
      break;
    }
    case 'reasoning': {
      // 思考正文增量(Phase 2 · P2-2):实时累加到流式 assistant 气泡顶部可折叠思考块
      const last = state.messages[state.messages.length - 1];
      if (!last || last.role !== 'assistant' || (!last.streaming && last.id > 0)) {
        state.messages.push({
          id: -Date.now(),
          role: 'assistant',
          content: '',
          reasoning: event.text,
          extra: {},
          streaming: true,
        });
      } else {
        last.reasoning = (last.reasoning ?? '') + event.text;
        last.streaming = true;
      }
      if (a.stepText.startsWith('正在重试')) a.stepText = '思考中…';
      break;
    }
    case 'content_replace': {
      // RP Flow 反思定点修正或重试清屏:即时替换当前流式气泡正文,无需等到 Finish
      const last = state.messages[state.messages.length - 1];
      if (last && last.role === 'assistant' && (last.id < 0 || last.streaming)) {
        last.content = event.content;
        delete last.content_display;
        if (event.clear_thinking) {
          last.reasoning = '';
          if ('thinking' in last.extra) {
            const nextExtra = { ...last.extra };
            delete nextExtra.thinking;
            last.extra = nextExtra;
          }
        }
      } else if (event.content) {
        state.messages.push({
          id: -Date.now(),
          role: 'assistant',
          content: event.content,
          extra: {},
          streaming: true,
        });
      }
      break;
    }
    case 'interrupted': {
      a.phase = 'interrupted';
      a.stepText = '已中断';
      a.chain.push({ at: Date.now(), text: '生成被中断' });
      // 中断语义统一(HB-3,2026-09-18):服务端会把**已生成的部分正文**以
      // assistant 消息落库(extra.interrupted=true),故中断终态一律刷新历史,
      // 让带标记的正 id 消息回填——刷新前后表现一致(与 truncated 同思路)。
      // 负 id 临时草稿仍照旧削除(未落库且无法经删除接口移除:负 id 幽灵气泡),
      // 正 id 已落库消息只关闭流式状态。
      const last = state.messages[state.messages.length - 1];
      if (last && last.role === 'assistant') {
        if (last.id < 0) {
          state.messages.pop();
        } else {
          last.streaming = false;
        }
      }
      // 末尾仍是未落库的用户气泡(如「编辑后重发」中断)时一并削除,由刷新历史
      // 回填服务端正 id 版本。
      const tail = state.messages[state.messages.length - 1];
      if (tail && tail.role === 'user' && tail.id < 0) {
        state.messages.pop();
      }
      return { generating: false, reloadHistory: true };
    }
    case 'error': {
      // 顶层生成错误终态:模型/上游失败(取代旧「空 finish 伪装成功」)。复位生成态,
      // 清理无内容的临时 assistant 气泡,展示错误信息。
      a.phase = 'error';
      a.stepText = '执行出错';
      // 消费 retryable(HB-4):网络/限流类错误可重试,鉴权/参数类不可——
      // 此前该字段进了线格式却无人消费,界面表现为「可重试却没有重试入口」。
      a.retryable = event.retryable;
      a.chain.push({ at: Date.now(), text: `执行出错:${event.message}`, detail: event.code });
      let emptyPersistedAssistant = false;
      const last = state.messages[state.messages.length - 1];
      if (last && last.role === 'assistant') {
        if (last.id < 0) {
          // 未落库的临时草稿:错误终态下服务端没有落库,一律削除(含部分内容),
          // 避免「最后一条草稿无法删除」的幽灵气泡残留。
          state.messages.pop();
        } else {
          last.streaming = false;
          // 重生成首 token 前出错:已落库槽位被清空,触发历史回拉恢复服务端权威回复
          if (!last.content.trim()) emptyPersistedAssistant = true;
        }
      }
      // 同 interrupted:削除残留的未落库用户临时气泡并请求刷新历史回填正 id
      let droppedUserDraft = false;
      const tail = state.messages[state.messages.length - 1];
      if (tail && tail.role === 'user' && tail.id < 0) {
        state.messages.pop();
        droppedUserDraft = true;
      }
      return { generating: false, reloadHistory: droppedUserDraft || emptyPersistedAssistant };
    }
    case 'task':
      // 任务模式事件(WP5 起为后端 /api/tasks/events 真实 SSE 推送):任务数据刷新由
      // task store 的订阅分发(onTaskEvent)处理;reducer 仅供事件监控面板消费,不产生任何状态变更
      break;
    case 'vars':
      // 酒馆助手变量树同步(后端权威:已应用 <UpdateVariable> 补丁);
      // display_data 用 stat_data 镜像(后端不维护"老->新"轨迹)
      return {
        mvuVariables: {
          stat_data: event.stat_data,
          display_data: { ...event.stat_data },
        },
      };
    case 'finish': {
      const changes: SseStateChanges = {
        generating: false,
        lastUsage: event.usage,
        contextTokens: event.usage.context_tokens,
        reloadHistory: true,
      };
      a.phase = 'finished';
      a.stepText = '完成';
      // 结束流式消息:非空正文落最终内容并解析变量块;空正文(纯变量更新消息)
      // 也结束流式状态——变量树已由 vars 事件更新,落库快照由后端保证,
      // 随后 loadHistory 回放不会再把变量树回滚到更新前。
      const last = state.messages[state.messages.length - 1];
      if (last && last.role === 'assistant') {
        last.content = event.content;
        last.streaming = false;
        delete last.content_display;
        const thinking = last.reasoning?.trim();
        if (thinking) {
          last.extra = { ...last.extra, thinking };
        }
        if (event.finish_reason === 'length') {
          last.extra = { ...last.extra, truncated: true };
        }
        if (!event.content && !thinking && last.id < 0) {
          state.messages.pop();
          changes.applyMvuOn = null;
        } else if (event.content) {
          changes.applyMvuOn = last;
        }
      }
      // 服务端已在 Finish 事件发出前落库 assistant 消息,此处 loadHistory 无竞态(由 store 应用)
      return changes;
    }
    default: {
      // 穷尽性断言:后端 SseEvent 新增变体而此处漏接时**编译失败**(比静默落到兜底更早暴露)。
      // 契约侧由 tools/check-contract.mjs 的「SSE 顶层事件枚举」映射守住 Rust↔TS 一致,
      // 本断言守住 TS union↔消费分支一致,两者配合才闭环(见该映射的登记注释)。
      //
      // 断言必须放在 default 子句内:若放到 switch 之后,`break` 的 case 会带着
      // 未收窄的成员跳到该位置,`never` 永不成立(实测 TS2322 恒报)。
      const exhaustive: never = event;
      void exhaustive;
      break;
    }
  }
  // 兜底(事件已穷尽,此处仅为满足 strict 下 noImplicitReturns)
  return {};
}
