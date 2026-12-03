import { describe, expect, it } from 'vitest';
import { idleAgent, reduceSseEvent, swipeCount, swipeIndex } from './sseReducer';
import type { SseStateSlice } from './sseReducer';

/** 全零 token 用量(finish 事件必带;测试只关心截断标记,数值无关) */
function zeroUsage() {
  return {
    prompt_tokens: 0,
    completion_tokens: 0,
    total_tokens: 0,
    context_tokens: 0,
    prompt_cache_hit_tokens: 0,
    prompt_cache_miss_tokens: 0,
  };
}

function state(): SseStateSlice {
  return {
    agent: idleAgent(),
    messages: [],
    generating: true,
    lastUsage: null,
    contextTokens: 0,
    mvuVariables: { stat_data: {}, display_data: {} },
  };
}

describe('reduceSseEvent', () => {
  it('tool_call/tool_result 透传 renderKind 到 toolCalls', () => {
    const current = state();
    reduceSseEvent(current, { type: 'tool_call', name: 'search', input: { q: 'x' }, call_id: 'c1', render_kind: 'search' });
    expect(current.agent.toolCalls[0]).toMatchObject({ name: 'search', renderKind: 'search' });

    reduceSseEvent(current, { type: 'tool_result', name: 'search', output: { results: [] }, call_id: 'c1', render_kind: 'search' });
    expect(current.agent.toolCalls[0]).toMatchObject({ renderKind: 'search', status: 'done' });
  });

  it('tool_result 未带 render_kind 时保留调用阶段已有的 renderKind', () => {
    const current = state();
    reduceSseEvent(current, { type: 'tool_call', name: 'read', input: {}, call_id: 'c1', render_kind: 'read' });
    // 旧服务端 tool_result 事件无 render_kind
    reduceSseEvent(current, { type: 'tool_result', name: 'read', output: '内容', call_id: 'c1' });
    expect(current.agent.toolCalls[0].renderKind).toBe('read');
  });

  it('tool_call 透传 origin 到 toolCalls(PLGM 3.3 来源徽章);旧服务端缺省不误标', () => {
    const current = state();
    reduceSseEvent(current, { type: 'tool_call', name: 'mcp_fs_read', input: {}, call_id: 'c9', origin: 'mcp' });
    expect(current.agent.toolCalls[0]).toMatchObject({ name: 'mcp_fs_read', origin: 'mcp' });
    reduceSseEvent(current, { type: 'tool_call', name: 'read', input: {}, call_id: 'c10' });
    expect(current.agent.toolCalls[1].origin).toBeUndefined();
  });

  it('tool_result 透传 snapshot_id 到 toolCalls(批 D-1 快照绑定);旧事件缺省不误设', () => {
    const current = state();
    reduceSseEvent(current, { type: 'tool_call', name: 'write', input: {}, call_id: 'c1' });
    reduceSseEvent(current, {
      type: 'tool_result', name: 'write', output: { ok: true }, call_id: 'c1', snapshot_id: 'snap-1',
    });
    expect(current.agent.toolCalls[0]).toMatchObject({ status: 'done', snapshotId: 'snap-1' });
    // 第二次调用:旧服务端事件无 snapshot_id → 不写字段(不误设、不复用上一条的 id)
    reduceSseEvent(current, { type: 'tool_call', name: 'write', input: {}, call_id: 'c2' });
    reduceSseEvent(current, { type: 'tool_result', name: 'write', output: { ok: true }, call_id: 'c2' });
    expect(current.agent.toolCalls[1].snapshotId).toBeUndefined();
  });

  it('授权事件按 call_id 标记对应的同名工具，不误改其他调用', () => {
    const current = state();
    reduceSseEvent(current, { type: 'tool_call', name: 'write', input: { path: 'a' }, call_id: 'call-a' });
    reduceSseEvent(current, { type: 'tool_call', name: 'write', input: { path: 'b' }, call_id: 'call-b' });

    reduceSseEvent(current, {
      type: 'tool_authorization_required',
      name: 'write',
      call_id: 'call-a',
      run_id: 'run-a',
      risk: 'dangerous',
      reason: '需要写入文件',
    });

    expect(current.agent.toolCalls[0]).toMatchObject({
      callId: 'call-a',
      runId: 'run-a',
      status: 'authorization_required',
      risk: 'dangerous',
      reason: '需要写入文件',
    });
    expect(current.agent.toolCalls[1]).toMatchObject({ callId: 'call-b', status: 'running' });
    expect(current.agent.pendingTool).toEqual({ name: 'write', input: { path: 'b' } });
  });

  /**
   * 三档授权（2026-11-06）新增 `tool_authorization_resolved` 事件：允许/拒绝/超时/取消
   * 四条收束路径各发一条。reducer 必须接这个变体——否则 `default` 子句的穷尽性断言
   * （`const exhaustive: never = event`）会让 vue-tsc 直接编译失败（2026-11-07 CI
   * `check-ubuntu` 实测 TS2322）。这里同时锁住状态迁移，避免只把类型补上却不改行为。
   */
  it('tool_authorization_resolved 按 call_id 收束工具状态并清掉待授权提示', () => {
    const current = state();
    reduceSseEvent(current, { type: 'tool_call', name: 'write', input: { path: 'a' }, call_id: 'call-a' });
    reduceSseEvent(current, {
      type: 'tool_authorization_required',
      name: 'write', call_id: 'call-a', run_id: 'run-a',
      risk: 'dangerous', reason: '需要写入文件',
    });
    expect(current.agent.toolCalls[0].status).toBe('authorization_required');

    reduceSseEvent(current, {
      type: 'tool_authorization_resolved',
      name: 'write', call_id: 'call-a', run_id: 'run-a', decision: 'allow',
    });

    // 放行后回到 running:真正的终态(结果/错误/超时文案)由随后的 tool_result 写入,
    // 这里不能直接判 done——工具还没真正执行。
    expect(current.agent.toolCalls[0].status).toBe('running');
    // 待授权提示必须清掉,否则输入区会一直显示「等待授权」
    expect(current.agent.pendingTool).toBeNull();
    // 收束事件进推理链,便于事后核对管理员的每一次点头
    expect(current.agent.chain.some((c) => c.text.includes('授权') && c.text.includes('放行'))).toBe(true);
  });

  it('tool_authorization_resolved 的拒绝/超时/取消把工具标成 error 并带上原因', () => {
    for (const [decision, needle] of [
      ['deny', '拒绝'],
      ['timeout', '超时'],
      ['cancelled', '取消'],
    ] as const) {
      const current = state();
      reduceSseEvent(current, { type: 'tool_call', name: 'write', input: {}, call_id: 'c1' });
      reduceSseEvent(current, {
        type: 'tool_authorization_required',
        name: 'write', call_id: 'c1', run_id: 'r1', risk: 'dangerous', reason: '需要写入文件',
      });
      reduceSseEvent(current, {
        type: 'tool_authorization_resolved',
        name: 'write', call_id: 'c1', run_id: 'r1', decision, detail: '用户没空',
      });
      expect(current.agent.toolCalls[0].status, decision).toBe('error');
      expect(current.agent.toolCalls[0].output, decision).toMatchObject({ error: expect.stringContaining(needle) });
      expect(current.agent.pendingTool, decision).toBeNull();
    }
  });

  it('interrupted 结束生成并削除未落库的临时草稿气泡', () => {
    const current = state();
    current.messages.push({ id: -1, role: 'assistant', content: '部分内容', extra: {}, streaming: true });

    const changes = reduceSseEvent(current, { type: 'interrupted' });

    expect(changes.generating).toBe(false);
    expect(current.agent).toMatchObject({ phase: 'interrupted', stepText: '已中断' });
    // 临时草稿(负 id)削除:未落库且无法经删除接口移除(负 id 幽灵气泡)。
    expect(current.messages.length).toBe(0);
    // 中断语义统一(HB-3):服务端会落库「已生成的部分正文」(extra.interrupted),
    // 故中断终态一律刷新历史,由带标记的正 id 消息回填。
    expect(changes.reloadHistory).toBe(true);
  });

  it('interrupted 保留已落库(正 id)消息,仅关闭流式状态,并请求刷新历史', () => {
    const current = state();
    current.messages.push({ id: 42, role: 'assistant', content: '已落库内容', extra: {}, streaming: true });

    const changes = reduceSseEvent(current, { type: 'interrupted' });

    expect(current.messages.length).toBe(1);
    expect(current.messages[0].streaming).toBe(false);
    // HB-3:中断的部分产出由服务端落库,刷新历史后以 extra.interrupted 渲染「已中断」
    expect(changes.reloadHistory).toBe(true);
  });

  it('finish 落最终正文、结束生成并请求刷新历史', () => {
    const current = state();
    current.messages.push({ id: -1, role: 'assistant', content: '部分', extra: {}, streaming: true });
    const usage = {
      prompt_tokens: 10,
      completion_tokens: 5,
      total_tokens: 15,
      context_tokens: 12,
      prompt_cache_hit_tokens: 3,
      prompt_cache_miss_tokens: 12,
    };

    const changes = reduceSseEvent(current, { type: 'finish', content: '最终正文', usage });

    expect(changes).toMatchObject({
      generating: false,
      lastUsage: usage,
      contextTokens: 12,
      reloadHistory: true,
    });
    expect(current.messages[0]).toMatchObject({ content: '最终正文', streaming: false });
  });

  it('finish_reason=length 时给消息打截断标记(可观测性问题①);stop 不打', () => {
    // 截断:正文是半截,extra.truncated 置位供气泡展示「截断」提示
    const truncatedState = state();
    truncatedState.messages.push({ id: -1, role: 'assistant', content: '半截', extra: {}, streaming: true });
    reduceSseEvent(truncatedState, {
      type: 'finish',
      content: '半截正文',
      usage: zeroUsage(),
      finish_reason: 'length',
    });
    expect(truncatedState.messages[0].extra.truncated).toBe(true);

    // 正常收尾:不得误标截断
    const normalState = state();
    normalState.messages.push({ id: -1, role: 'assistant', content: '部分', extra: {}, streaming: true });
    reduceSseEvent(normalState, {
      type: 'finish',
      content: '完整正文',
      usage: zeroUsage(),
      finish_reason: 'stop',
    });
    expect(normalState.messages[0].extra.truncated).toBeUndefined();

    // 未下发 finish_reason(旧客户端形态):同样不标
    const unknownState = state();
    unknownState.messages.push({ id: -1, role: 'assistant', content: '部分', extra: {}, streaming: true });
    reduceSseEvent(unknownState, { type: 'finish', content: '正文', usage: zeroUsage() });
    expect(unknownState.messages[0].extra.truncated).toBeUndefined();
  });

  it('截断标记不覆盖既有 extra 字段(status_bar 等需保留)', () => {
    const current = state();
    current.messages.push({
      id: -1,
      role: 'assistant',
      content: '半截',
      extra: { status_bar: 'HP 10/10' },
      streaming: true,
    });
    reduceSseEvent(current, {
      type: 'finish',
      content: '半截正文',
      usage: zeroUsage(),
      finish_reason: 'length',
    });
    expect(current.messages[0].extra).toMatchObject({
      status_bar: 'HP 10/10',
      truncated: true,
    });
  });

  it('error 终态结束生成、进入 error 阶段并清理未落库临时草稿(含部分内容)', () => {
    const current = state();
    current.messages.push({ id: -1, role: 'assistant', content: '写到一半的内容', extra: {}, streaming: true });

    const changes = reduceSseEvent(current, {
      type: 'error',
      code: 'request_timeout',
      message: '上游连接超时 504',
      retryable: true,
    });

    expect(changes).toMatchObject({ generating: false });
    // 无残留的用户临时气泡时不请求刷新历史
    expect(changes.reloadHistory).toBe(false);
    expect(current.agent).toMatchObject({ phase: 'error', stepText: '执行出错' });
    // 错误终态下服务端无落库:部分内容的临时草稿也必须削除(无法删除的幽灵气泡)
    expect(current.messages.length).toBe(0);
    // 推理链记录错误
    expect(current.agent.chain.some((c) => c.text.includes('上游连接超时 504'))).toBe(true);
  });

  it('error 终态保留已落库(有内容)的消息,只关闭流式状态', () => {
    const current = state();
    current.messages.push({ id: 42, role: 'assistant', content: '已落库内容', extra: {}, streaming: true });

    reduceSseEvent(current, { type: 'error', code: 'upstream_error', message: '连接失败', retryable: true });

    expect(current.messages.length).toBe(1);
    expect(current.messages[0].streaming).toBe(false);
  });

  it('interrupted 削除末尾未落库的用户临时气泡并请求刷新历史', () => {
    // 发送消息时前端先 push 负 id 用户气泡,服务端同步落库为正 id;该气泡会残留成
    // 「删不掉的草稿」(负 id 无法经删除接口移除),故削除并由刷新历史回填正 id 版本。
    const current = state();
    current.messages.push({ id: -100, role: 'user', content: '被中断的消息', extra: {}, streaming: false });

    const changes = reduceSseEvent(current, { type: 'interrupted' });

    expect(changes.generating).toBe(false);
    expect(changes.reloadHistory).toBe(true);
    expect(current.messages.length).toBe(0);
  });

  it('interrupted 削除用户临时气泡并保留其前已落库消息', () => {
    const current = state();
    current.messages.push({ id: 7, role: 'user', content: '已落库消息', extra: {}, streaming: false });
    current.messages.push({ id: -100, role: 'user', content: '被中断的临时气泡', extra: {}, streaming: false });

    const changes = reduceSseEvent(current, { type: 'interrupted' });

    expect(changes.reloadHistory).toBe(true);
    expect(current.messages.map((m) => m.id)).toEqual([7]);
  });

  it('error 终态削除末尾未落库的用户临时气泡并请求刷新历史', () => {
    const current = state();
    current.messages.push({ id: -100, role: 'user', content: '出错前发送的消息', extra: {}, streaming: false });

    const changes = reduceSseEvent(current, {
      type: 'error',
      code: 'request_timeout',
      message: '上游连接超时 504',
      retryable: true,
    });

    expect(changes).toMatchObject({ generating: false, reloadHistory: true });
    expect(current.messages.length).toBe(0);
  });

  it('task 事件不产生任何状态变更(仅供事件监控消费)', () => {
    const current = state();
    current.messages.push({ id: 7, role: 'assistant', content: '既有消息', extra: {}, streaming: false });
    const before = JSON.stringify(current);

    const changes = reduceSseEvent(current, {
      type: 'task',
      task_id: 't1',
      title: '写一首诗',
      status: 'running',
      detail: '计划步骤 1/3',
    });

    expect(changes).toEqual({});
    expect(JSON.stringify(current)).toBe(before);
  });
});

describe('draft 隐藏草稿(RPFLOW:deep/agent 流程第 1 步)', () => {
  it('写入 agent.draft,且不产生消息气泡', () => {
    const current = state();

    const changes = reduceSseEvent(current, { type: 'draft', text: 'abc' });

    expect(current.agent.draft).toBe('abc');
    // 草稿不进对话区:正文由后续步骤另行生成(reducer 不 push 任何消息)
    expect(current.messages).toHaveLength(0);
    expect(changes).toEqual({});
  });

  it('idleAgent 初始草稿为空(空草稿时面板不渲染折叠区)', () => {
    expect(idleAgent().draft).toBe('');
  });
});

describe('swipe 版本纯函数(阶段六 6f)', () => {
  it('无 swipes(单版本)返回 -1 / 0,隐藏切换 UI', () => {
    expect(swipeIndex({})).toBe(-1);
    expect(swipeCount({})).toBe(0);
  });

  it('多版本时返回激活索引与总数', () => {
    const extra = {
      swipe_id: 1,
      swipes: [
        { swipe_id: 0, content: '旧', ts: 1 },
        { swipe_id: 1, content: '新', ts: 2 },
      ],
    };
    expect(swipeIndex(extra)).toBe(1);
    expect(swipeCount(extra)).toBe(2);
  });

  it('swipe_id 缺失(历史消息兼容)回退 -1', () => {
    expect(swipeIndex({ swipes: [{ swipe_id: 0, content: 'a', ts: 1 }] })).toBe(-1);
  });
});

describe('retry 事件与 retryable 消费(HB-4)', () => {
  it('retry 为非终态:阶段行显示重试进度并写入推理链,不改生成态', () => {
    const current = state();

    const changes = reduceSseEvent(current, {
      type: 'retry',
      attempt: 1,
      max: 3,
      reason: '上游返回 429 Too Many Requests',
    });

    // 非终态:不结束生成、不动消息气泡
    expect(changes).toMatchObject({});
    expect(current.agent.stepText).toBe('正在重试 (1/3)…');
    expect(current.agent.detail).toBe('上游返回 429 Too Many Requests');
    expect(current.agent.chain.at(-1)).toMatchObject({ text: '请求上游重试 (1/3)' });
    // 后续 token 到达即表示重试等待结束,阶段行交还给生成
    reduceSseEvent(current, { type: 'token', text: '好' });
    expect(current.agent.stepText).toBe('生成中…');
  });

  it('error 事件写入 retryable,新一轮 step 清除', () => {
    const current = state();
    reduceSseEvent(current, {
      type: 'error',
      code: 'upstream_error',
      message: '连接失败',
      retryable: true,
    });
    expect(current.agent.retryable).toBe(true);

    reduceSseEvent(current, { type: 'step', step: '计划中…' });
    expect(current.agent.retryable).toBe(false);
  });

  it('不可重试错误(鉴权类)不置可重试标记', () => {
    const current = state();
    reduceSseEvent(current, {
      type: 'error',
      code: 'auth_failed',
      message: '鉴权失败',
      retryable: false,
    });
    expect(current.agent.retryable).toBe(false);
  });

  it('原地重生成(正 id + streaming)收到反思重试与 token 时清除旧 content_display 与正文', () => {
    const current = state();
    current.messages.push({
      id: 42,
      role: 'assistant',
      content: '第一次草稿',
      content_display: '陈旧宏展示',
      extra: {},
      streaming: true,
    });
    reduceSseEvent(current, { type: 'step', step: '重新生成' });
    expect(current.messages[0].content).toBe('');
    expect(current.messages[0].content_display).toBeUndefined();

    current.messages[0].content_display = '残留展示';
    reduceSseEvent(current, { type: 'token', text: '新片段' });
    expect(current.messages[0].content).toBe('新片段');
    expect(current.messages[0].content_display).toBeUndefined();
  });

  it('reasoning 实时累加到流式气泡并在 finish 落入 extra.thinking,content_replace 按标志替换或清思考', () => {
    const current = state();
    reduceSseEvent(current, { type: 'reasoning', text: '第一步思考' });
    reduceSseEvent(current, { type: 'reasoning', text: '·第二步' });
    expect(current.messages).toHaveLength(1);
    expect(current.messages[0].streaming).toBe(true);
    expect(current.messages[0].reasoning).toBe('第一步思考·第二步');

    reduceSseEvent(current, { type: 'token', text: '初稿正文' });
    expect(current.messages[0].content).toBe('初稿正文');

    // 反思定点修正:替换正文但保留原思考
    reduceSseEvent(current, { type: 'content_replace', content: '修正后正文' });
    expect(current.messages[0].content).toBe('修正后正文');
    expect(current.messages[0].reasoning).toBe('第一步思考·第二步');

    // 回退重试清屏:同步清空思考
    reduceSseEvent(current, { type: 'content_replace', content: '', clear_thinking: true });
    expect(current.messages[0].content).toBe('');
    expect(current.messages[0].reasoning).toBe('');

    reduceSseEvent(current, { type: 'reasoning', text: '新思考' });
    reduceSseEvent(current, { type: 'finish', content: '最终定稿', usage: zeroUsage() });
    expect(current.messages[0].content).toBe('最终定稿');
    expect(current.messages[0].extra.thinking).toBe('新思考');

    // 后台延迟归档状态标志跟踪
    reduceSseEvent(current, { type: 'step', step: '归档与词条同步中…' });
    expect(current.agent.archiving).toBe(true);
    reduceSseEvent(current, { type: 'step', step: '归档与词条同步完成' });
    expect(current.agent.archiving).toBe(false);
  });

  it('P0-4:正 ID 助手消息重生成首 token 前出错时触发 reloadHistory 避免留下空白气泡', () => {
    const current = state();
    current.messages = [
      { id: 1, role: 'user', content: '问句', extra: {}, streaming: false },
      { id: 2, role: 'assistant', content: '', reasoning: '', extra: {}, streaming: true },
    ];
    const changes = reduceSseEvent(current, { type: 'error', message: '上游超时', code: 'timeout', retryable: true });
    expect(current.messages[1].streaming).toBe(false);
    expect(changes.generating).toBe(false);
    expect(changes.reloadHistory).toBe(true);
  });
});
