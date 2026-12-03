// genSettings 模式分流测试:loadSettings/saveSettings 按 useTaskStore().appMode
// 向 api 层传 mode 参数(task / roleplay 两套提示词在服务端独立存储),
// 且 appMode 切换后再次调用参数跟随切换。mock 方式:vi.mock 替换 api 模块的
// getSettings/saveSettings(保留其余导出),断言调用入参。
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createPinia, setActivePinia } from 'pinia';
import {
  buildTaskParamTierPatch,
  identifyTaskParamTier,
  initialPendingTier,
  TASK_PARAM_DEFAULTS,
  TASK_PARAM_TIERS,
  useGenSettingsStore,
} from './genSettings';
import { useTaskStore } from './task';
import { useModelConnStore } from './modelConn';
import * as api from '../api';
import type { RuntimeSettings } from '../api';

// node 环境无 localStorage(task store setup 即读 appMode 持久化),补内存桩(同 task.test.ts)
const memStorage = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (k: string) => memStorage.get(k) ?? null,
  setItem: (k: string, v: string) => void memStorage.set(k, String(v)),
  removeItem: (k: string) => void memStorage.delete(k),
  clear: () => memStorage.clear(),
  key: (i: number) => [...memStorage.keys()][i] ?? null,
  get length() { return memStorage.size; },
});

vi.mock('../api', async (importOriginal) => {
  const orig = await importOriginal<typeof import('../api')>();
  return {
    ...orig,
    getSettings: vi.fn(),
    saveSettings: vi.fn(),
  };
});

const getSettingsMock = vi.mocked(api.getSettings);
const saveSettingsMock = vi.mocked(api.saveSettings);

/** 构造最小可用的 RuntimeSettings 响应(仅关心本测试断言字段,其余取默认) */
function makeSettings(overrides: Partial<RuntimeSettings> = {}): RuntimeSettings {
  return {
    openai_base_url: '',
    api_key_masked: '',
    has_api_key: false,
    model: 'test-model',
    default_temperature: 0.8,
    default_top_p: 0.9,
    default_max_tokens: 1024,
    max_context_tokens: 65536,
    agent_system_prompt: '',
    search_endpoint: '',
    mvu_vars_position: 'system',
    reflect_prompt: '',
    preset_tail_prompt: '',
    preset_tail_role: 'user',
    reflect_advice_prompt: '',
    reflect_advice_role: 'user',
    bypass_mode: false,
    authorization_mode: 'loose',
    // HB-1 成本护栏:单次生成 token 预算(0 = 关闭)与超限动作
    session_token_budget: 0,
    session_budget_action: 'warn',
    // HB-2 语义熔断:窗口/下限/去重上限
    loop_guard_semantic_window: 16,
    loop_guard_semantic_min_calls: 12,
    loop_guard_semantic_max_distinct: 2,
    // 提交 3:任务侧两道闸(步骤墙钟预算默认 3600 = 开;空闲看守默认 2400)
    task_step_budget_secs: 3600,
    task_context_offload_enabled: false,
    // PRODCAP-2:任务级总预算(默认 0 = 关)
    task_total_budget_secs: 0,
    // TMR3-4 / TPROF-1:团队任务执行阶段总预算(默认 0 = 不限;有限档 600-1200)
    task_team_budget_secs: 0,
    task_idle_timeout_secs: 2400,
    // HB-7:变量两步生成的独立模型/温度(默认未配置)
    mvu_model: null,
    mvu_temperature: null,
    bypass_blacklist: [],
    tool_authorization_timeout_secs: 300,
    task_tool_policy: 'deny_dangerous',
    task_tool_allowlist: [],
    max_tool_rounds: 32,
    // 流程调用闸与节点默认上下文(A 批 A3/A4;TPROF-2 起任务侧默认 5/64)
    max_flow_call_depth: 5,
    max_flow_calls_per_task: 64,
    default_node_max_context: 0,
    tool_history_keep_rounds: 16,
    tool_history_budget_tokens: 131072,
    render_html: false,
    compaction_mode: 'off',
    compaction_threshold: 0.8,
    compaction_keep_recent: 4,
    compaction_snip_bytes: 8192,
    llm_request_log: false,
    memory_distill_enabled: false,
    memory_inject_limit: 8,
    memory_inject_char_budget: 2000,
    memory_max_entries: 200,
    // 剧情推演词条同步两档(RPFLOW-2):角色档默认开、全局档默认关
    worldbook_sync_character_enabled: true,
    worldbook_sync_global_enabled: false,
    embedding_enabled: false,
    embedding_base_url: '',
    embedding_api_key_masked: '',
    has_embedding_api_key: false,
    embedding_model: '',
    embedding_dim: 0,
    skill_progressive_disclosure: true,
    subagent_max_depth: 3,
    subagent_max_concurrency: 8,
    subagent_result_max_chars: 8000,
    undo_enabled: true,
    emit_reasoning: true,
    mcp_enabled: false,
    mcp_servers: [],
    exec_enabled: false,
    exec_allow_root: false,
    exec_allow_shizuku: false,
    exec_allow_sandbox: false,
    vision_screenshot_enabled: false,
    task_coding_bundle_enabled: false,
    literary_bundle_enabled: false,
    task_literary_bundle_enabled: false,
    literary_style_preset: '',
    literary_recommend_preset: '',
    task_default_connection_id: '',
    // 多套连接(批次 4):默认空列表,具体连接由用例覆盖
    connections: [],
    active_connection_id: null,
    ...overrides,
  };
}

/**
 * 抹掉若干字段(模拟旧服务端/异常响应缺字段)。
 * 用 delete 而不是 `undefined as unknown as T`:后者属类型逃逸,会推高
 * `tools/check-frontend-lint.mjs` 的 ratchet 计数(该门禁只降不升)。
 */
function withoutFields(base: RuntimeSettings, keys: Array<keyof RuntimeSettings>): RuntimeSettings {
  const out: Partial<RuntimeSettings> = { ...base };
  for (const k of keys) delete out[k];
  return out as RuntimeSettings;
}

describe('genSettings 模式分流:loadSettings/saveSettings 按 appMode 传 mode 参数', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
    getSettingsMock.mockReset().mockResolvedValue(makeSettings());
    saveSettingsMock.mockReset().mockResolvedValue({ ok: true, settings: makeSettings() });
  });

  it('appMode=task 时 loadSettings 与 saveSettings 均带 mode=task', async () => {
    const task = useTaskStore();
    // 直接写 ref,避开 setAppMode 的任务列表加载等副作用(本测试只关注 mode 参数)
    task.appMode = 'task';
    const store = useGenSettingsStore();

    await store.loadSettings();
    expect(getSettingsMock).toHaveBeenCalledWith('task');

    await store.saveSettings({ agent_system_prompt: '任务专用词' });
    expect(saveSettingsMock).toHaveBeenCalledWith({ agent_system_prompt: '任务专用词' }, 'task');
  });

  it("appMode=roleplay 时 loadSettings 与 saveSettings 均带 mode=roleplay", async () => {
    const task = useTaskStore();
    task.appMode = 'roleplay';
    const store = useGenSettingsStore();

    await store.loadSettings();
    expect(getSettingsMock).toHaveBeenCalledWith('roleplay');

    await store.saveSettings({ agent_system_prompt: '人设词' });
    expect(saveSettingsMock).toHaveBeenCalledWith({ agent_system_prompt: '人设词' }, 'roleplay');
  });

  it('切换 appMode 后再次 loadSettings,mode 参数跟随切换', async () => {
    const task = useTaskStore();
    const store = useGenSettingsStore();

    task.appMode = 'task';
    await store.loadSettings();
    expect(getSettingsMock).toHaveBeenLastCalledWith('task');

    task.appMode = 'roleplay';
    await store.loadSettings();
    expect(getSettingsMock).toHaveBeenLastCalledWith('roleplay');
    expect(getSettingsMock).toHaveBeenCalledTimes(2);

    task.appMode = 'task';
    await store.loadSettings();
    expect(getSettingsMock).toHaveBeenLastCalledWith('task');
  });
});

// ===== RTSPLIT-2:切模式瞬间的响应时效 =====
//
// 共同背景:请求发出时按当时 appMode 取 mode,响应回来时模式可能已经变了。
// 此前无条件 applyRuntimeSettings(s) —— 旧模式的响应会把新模式的值覆盖掉,
// 用户看到的就是「切了模式但提示词没变」。
describe('genSettings 设置回填的模式时效(RTSPLIT-2)', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
    getSettingsMock.mockReset().mockResolvedValue(makeSettings());
    saveSettingsMock.mockReset().mockResolvedValue({ ok: true, settings: makeSettings() });
  });

  it('loadSettings 响应回来时模式已变:丢弃,不回填', async () => {
    const task = useTaskStore();
    task.appMode = 'roleplay';
    const store = useGenSettingsStore();
    store.agentSystemPrompt = '当前值';

    let release: (v: RuntimeSettings) => void = () => {};
    getSettingsMock.mockImplementationOnce(
      () => new Promise((r) => { release = r as (v: RuntimeSettings) => void; }),
    );

    const pending = store.loadSettings();
    // 请求在飞期间切到任务模式
    task.appMode = 'task';
    release(makeSettings({ agent_system_prompt: '角色扮演人设词' }));
    await pending;

    expect(store.agentSystemPrompt).toBe('当前值');
    expect(store.settingsMode).toBeNull();
  });

  it('loadSettings 成功时记录这份设置属于哪个模式', async () => {
    const task = useTaskStore();
    task.appMode = 'task';
    const store = useGenSettingsStore();
    getSettingsMock.mockResolvedValueOnce(makeSettings({ agent_system_prompt: '任务词' }));

    await store.loadSettings();

    expect(store.agentSystemPrompt).toBe('任务词');
    expect(store.settingsMode).toBe('task');
  });

  it('loadSettings 失败不再静默:置 settingsError,且不清空已有值', async () => {
    const task = useTaskStore();
    task.appMode = 'roleplay';
    const store = useGenSettingsStore();
    store.agentSystemPrompt = '保留值';
    getSettingsMock.mockRejectedValueOnce(new Error('网络断开'));

    await store.loadSettings();

    expect(store.settingsError).toContain('网络断开');
    expect(store.agentSystemPrompt).toBe('保留值');
  });

  it('loadSettings 成功会清掉上一次的错误', async () => {
    const task = useTaskStore();
    task.appMode = 'roleplay';
    const store = useGenSettingsStore();
    store.settingsError = '上一条错误';

    await store.loadSettings();

    expect(store.settingsError).toBe('');
  });

  it('saveSettings 响应回来时模式已变:只同步模型,不回填整份设置', async () => {
    const task = useTaskStore();
    task.appMode = 'roleplay';
    const store = useGenSettingsStore();
    store.agentSystemPrompt = '新模式的值';

    let release: (v: { ok: boolean; settings: RuntimeSettings }) => void = () => {};
    saveSettingsMock.mockImplementationOnce(
      () => new Promise((r) => { release = r as (v: { ok: boolean; settings: RuntimeSettings }) => void; }),
    );

    const pending = store.saveSettings({ agent_system_prompt: '角色扮演人设词' });
    task.appMode = 'task';
    release({ ok: true, settings: makeSettings({ agent_system_prompt: '角色扮演人设词', model: '新模型' }) });
    await pending;

    expect(store.agentSystemPrompt).toBe('新模式的值');
  });
});

describe('genSettings 保存队列固定提交时的模式', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
    getSettingsMock.mockReset().mockResolvedValue(makeSettings());
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({ agent_system_prompt: '排队保存的旧模式值' }),
    });
  });

  it.each([
    ['task', 'roleplay'],
    ['roleplay', 'task'],
  ] as const)('%s 补丁等待前一保存时切到 %s，仍写入提交时模式', async (submittedMode, nextMode) => {
    const task = useTaskStore();
    task.appMode = submittedMode;
    const store = useGenSettingsStore();
    let release: (value: { ok: boolean; settings: RuntimeSettings }) => void = () => {};
    saveSettingsMock.mockImplementationOnce(() => new Promise((resolve) => { release = resolve; }));

    const first = store.queueSettingsSave({ render_html: true });
    await Promise.resolve();
    expect(saveSettingsMock).toHaveBeenCalledTimes(1);
    const patch = { agent_system_prompt: '排队保存的旧模式值' };
    const queued = store.queueSettingsSave(patch);
    task.appMode = nextMode;
    store.agentSystemPrompt = '切换后的当前模式值';
    release({ ok: true, settings: makeSettings() });
    await Promise.all([first, queued]);

    expect(saveSettingsMock).toHaveBeenNthCalledWith(2, patch, submittedMode);
    expect(store.agentSystemPrompt).toBe('切换后的当前模式值');
  });

  it('前一保存失败后继续处理排队补丁，并保留其提交模式', async () => {
    const task = useTaskStore();
    task.appMode = 'task';
    const store = useGenSettingsStore();
    let rejectFirst: (error: Error) => void = () => {};
    saveSettingsMock.mockImplementationOnce(() => new Promise((_, reject) => { rejectFirst = reject; }));

    const first = store.queueSettingsSave({ render_html: true });
    const failed = expect(first).rejects.toThrow('首个保存失败');
    await Promise.resolve();
    const patch = { default_temperature: 1, default_max_tokens: 65536 };
    const queued = store.queueSettingsSave(patch);
    task.appMode = 'roleplay';
    rejectFirst(new Error('首个保存失败'));
    await Promise.all([failed, queued]);

    expect(saveSettingsMock).toHaveBeenNthCalledWith(2, patch, 'task');
  });
});

describe('genSettings 流程调用闸与节点默认上下文(A 批 A3/A4)', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('store 默认值与后端缺省一致(深度 5 / 每任务 64 / 不裁剪 0)', () => {
    const store = useGenSettingsStore();
    expect(store.maxFlowCallDepth).toBe(5);
    expect(store.maxFlowCallsPerTask).toBe(64);
    expect(store.defaultNodeMaxContext).toBe(0);
  });

  it('loadSettings 回填服务端值;缺字段兜底 5 / 64 / 0', async () => {
    const store = useGenSettingsStore();
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({
        max_flow_call_depth: 4,
        max_flow_calls_per_task: 32,
        default_node_max_context: 8192,
      }),
    );
    await store.loadSettings();
    expect(store.maxFlowCallDepth).toBe(4);
    expect(store.maxFlowCallsPerTask).toBe(32);
    expect(store.defaultNodeMaxContext).toBe(8192);

    // 旧服务端/异常响应缺字段:回退默认值(不裁剪 = 0,即 A 批之前的行为)
    getSettingsMock.mockReset().mockResolvedValue(
      withoutFields(makeSettings(), [
        'max_flow_call_depth',
        'max_flow_calls_per_task',
        'default_node_max_context',
      ]),
    );
    await store.loadSettings();
    expect(store.maxFlowCallDepth).toBe(5);
    expect(store.maxFlowCallsPerTask).toBe(64);
    expect(store.defaultNodeMaxContext).toBe(0);
  });

  it('saveSettings 响应回填三个字段(与 loadSettings 同口径)', async () => {
    const store = useGenSettingsStore();
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({
        max_flow_call_depth: 5,
        max_flow_calls_per_task: 64,
        default_node_max_context: 4096,
      }),
    });
    await store.saveSettings({
      max_flow_call_depth: 5,
      max_flow_calls_per_task: 64,
      default_node_max_context: 4096,
    });
    expect(store.maxFlowCallDepth).toBe(5);
    expect(store.maxFlowCallsPerTask).toBe(64);
    expect(store.defaultNodeMaxContext).toBe(4096);
  });
});

describe('genSettings 任务侧两道闸(提交 3 · D3/D7)', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('store 默认值与后端缺省一致(步骤预算 3600 / 总预算 0 / 团队预算 0 / 空闲超时 2400)', () => {
    const store = useGenSettingsStore();
    expect(store.taskStepBudgetSecs).toBe(3600);
    // PRODCAP-2:总预算缺省关(0);「0 是缺省」故缺字段兜底与真实值不可区分,只断言默认
    expect(store.taskTotalBudgetSecs).toBe(0);
    // TPROF-1:团队预算默认 0 = 不限(复杂团队任务不再被 20 分钟截断)
    expect(store.taskTeamBudgetSecs).toBe(0);
    // D7:空闲看守后端默认 2400(下限 2101);前端兜底必须与之一致,
    // 否则设置尚未加载时的保存会提交 900 并被后端 400。
    expect(store.taskIdleTimeoutSecs).toBe(2400);
  });

  it('loadSettings 回填服务端值;缺字段兜底 3600 / 0 / 2400', async () => {
    const store = useGenSettingsStore();
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({
        task_step_budget_secs: 300,
        task_total_budget_secs: 600,
        task_team_budget_secs: 900,
        task_idle_timeout_secs: 2101,
      }),
    );
    await store.loadSettings();
    expect(store.taskStepBudgetSecs).toBe(300);
    expect(store.taskTotalBudgetSecs).toBe(600);
    expect(store.taskTeamBudgetSecs).toBe(900);
    expect(store.taskIdleTimeoutSecs).toBe(2101);

    // 旧服务端缺字段:回退默认(而非 0——0 是「关」,不能把缺字段当用户关掉了闸门)
    getSettingsMock.mockReset().mockResolvedValue(
      withoutFields(makeSettings(), [
        'task_step_budget_secs',
        'task_team_budget_secs',
        'task_idle_timeout_secs',
      ]),
    );
    await store.loadSettings();
    expect(store.taskStepBudgetSecs).toBe(3600);
    expect(store.taskTeamBudgetSecs).toBe(0);
    expect(store.taskIdleTimeoutSecs).toBe(2400);
  });

  it('团队预算按 600-1200 归一:>1200 = 不限,低于下限抬到 600', async () => {
    const store = useGenSettingsStore();
    for (const [raw, expected] of [
      [0, 0],
      [300, 600],
      [600, 600],
      [1200, 1200],
      [1201, 0],
      [3600, 0],
    ] as const) {
      getSettingsMock.mockReset().mockResolvedValue(
        makeSettings({ task_team_budget_secs: raw }),
      );
      await store.loadSettings();
      expect(store.taskTeamBudgetSecs, `服务端返回 ${raw}`).toBe(expected);
    }
  });

  it('saveSettings 响应回填两个字段(与 loadSettings 同口径)', async () => {
    const store = useGenSettingsStore();
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({
        task_step_budget_secs: 0,
        task_idle_timeout_secs: 0,
      }),
    });
    await store.saveSettings({ task_step_budget_secs: 0, task_idle_timeout_secs: 0 });
    // 0 = 关,是合法用户选择:回填必须如实为 0(不得用 `?? 1200` 之类的兜底吃掉它)
    expect(store.taskStepBudgetSecs).toBe(0);
    expect(store.taskIdleTimeoutSecs).toBe(0);
  });
});

describe('genSettings 记忆槽预算与容量上限(B2/B3)', () => {  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('loadSettings 回填服务端值;缺字段兜底 2000 / 200', async () => {
    const store = useGenSettingsStore();
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({ memory_inject_char_budget: 4000, memory_max_entries: 500 }),
    );
    await store.loadSettings();
    expect(store.memoryInjectCharBudget).toBe(4000);
    expect(store.memoryMaxEntries).toBe(500);

    // 旧服务端/异常响应缺字段:回退默认值
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({
        memory_inject_char_budget: undefined as unknown as number,
        memory_max_entries: undefined as unknown as number,
      }),
    );
    await store.loadSettings();
    expect(store.memoryInjectCharBudget).toBe(2000);
    expect(store.memoryMaxEntries).toBe(200);
  });

  it('saveSettings 响应回填两个字段(与 loadSettings 同口径)', async () => {
    const store = useGenSettingsStore();
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({ memory_inject_char_budget: 0, memory_max_entries: 0 }),
    });
    await store.saveSettings({ memory_inject_char_budget: 0, memory_max_entries: 0 });
    expect(store.memoryInjectCharBudget).toBe(0);
    expect(store.memoryMaxEntries).toBe(0);
  });
});

describe('genSettings 任务参数档位(TPROF-2)', () => {
  it('保守档 = 旧任务优先参数(1.0 / 32768,流程 3/24,历史 12/64K,子代理 3/8/8000)', () => {
    const tier = TASK_PARAM_TIERS.steady;
    expect(tier.temperature).toBe(1.0);
    expect(tier.topP).toBe(1.0);
    expect(tier.maxTokens).toBe(32768);
    expect(tier.maxFlowCallDepth).toBe(3);
    expect(tier.maxFlowCallsPerTask).toBe(24);
    expect(tier.defaultNodeMaxContext).toBe(0);
    expect(tier.toolHistoryKeepRounds).toBe(12);
    expect(tier.toolHistoryBudgetTokens).toBe(65536);
    expect(tier.subagentMaxDepth).toBe(3);
    expect(tier.subagentMaxConcurrency).toBe(8);
    expect(tier.subagentResultMaxChars).toBe(8000);
    expect(tier.taskStepBudgetSecs).toBe(3600);
    expect(tier.taskTotalBudgetSecs).toBe(0);
    expect(tier.taskTeamBudgetSecs).toBe(0);
    expect(tier.taskIdleTimeoutSecs).toBe(2400);
  });

  it('任务优先档即后端任务缺省(1.0 / 65536,流程 5/64,历史 16/128K,子代理 4/16/8000)', () => {
    expect(TASK_PARAM_DEFAULTS.temperature).toBe(1.0);
    expect(TASK_PARAM_DEFAULTS.topP).toBe(1.0);
    expect(TASK_PARAM_DEFAULTS.maxTokens).toBe(65536);
    expect(TASK_PARAM_DEFAULTS.maxFlowCallDepth).toBe(5);
    expect(TASK_PARAM_DEFAULTS.maxFlowCallsPerTask).toBe(64);
    expect(TASK_PARAM_DEFAULTS.toolHistoryKeepRounds).toBe(16);
    expect(TASK_PARAM_DEFAULTS.toolHistoryBudgetTokens).toBe(131072);
    expect(TASK_PARAM_DEFAULTS.subagentMaxDepth).toBe(4);
    expect(TASK_PARAM_DEFAULTS.subagentMaxConcurrency).toBe(16);
    expect(TASK_PARAM_DEFAULTS.subagentResultMaxChars).toBe(8000);
    expect(TASK_PARAM_DEFAULTS.taskTeamBudgetSecs).toBe(0);
  });

  it('极限档把输出/流程/历史/子代理拉到上限,保留步骤与空闲安全闸', () => {
    const tier = TASK_PARAM_TIERS.extreme;
    expect(tier.maxTokens).toBe(131072);
    expect(tier.maxFlowCallDepth).toBe(5);
    expect(tier.maxFlowCallsPerTask).toBe(64);
    expect(tier.toolHistoryKeepRounds).toBe(32);
    expect(tier.toolHistoryBudgetTokens).toBe(1048576);
    expect(tier.subagentMaxDepth).toBe(4);
    expect(tier.subagentMaxConcurrency).toBe(16);
    expect(tier.subagentResultMaxChars).toBe(8000);
    expect(tier.taskStepBudgetSecs).toBe(3600);
    expect(tier.taskTotalBudgetSecs).toBe(0);
    expect(tier.taskTeamBudgetSecs).toBe(0);
    expect(tier.taskIdleTimeoutSecs).toBe(2400);
  });

  it('识别三档与自定义;团队预算 >1200 归一为 0 后仍识别为任务优先档', () => {
    expect(identifyTaskParamTier(TASK_PARAM_TIERS.steady)).toBe('steady');
    expect(identifyTaskParamTier(TASK_PARAM_TIERS.task)).toBe('task');
    expect(identifyTaskParamTier(TASK_PARAM_TIERS.extreme)).toBe('extreme');
    expect(
      identifyTaskParamTier({ ...TASK_PARAM_TIERS.task, maxTokens: 1234 }),
    ).toBe('custom');
    expect(
      identifyTaskParamTier({ ...TASK_PARAM_TIERS.task, taskTeamBudgetSecs: 3600 }),
    ).toBe('task');
  });

  it('buildTaskParamTierPatch 输出完整档位字段(极限档取上限)', () => {
    const patch = buildTaskParamTierPatch('extreme');
    expect(patch.default_temperature).toBe(1.0);
    expect(patch.default_top_p).toBe(1.0);
    expect(patch.default_max_tokens).toBe(131072);
    expect(patch.max_flow_call_depth).toBe(5);
    expect(patch.max_flow_calls_per_task).toBe(64);
    expect(patch.default_node_max_context).toBe(0);
    expect(patch.tool_history_keep_rounds).toBe(32);
    expect(patch.tool_history_budget_tokens).toBe(1048576);
    expect(patch.subagent_max_depth).toBe(4);
    expect(patch.subagent_max_concurrency).toBe(16);
    expect(patch.subagent_result_max_chars).toBe(8000);
    expect(patch.task_team_budget_secs).toBe(0);
    expect(patch.task_step_budget_secs).toBe(3600);
    expect(patch.task_total_budget_secs).toBe(0);
    expect(patch.task_idle_timeout_secs).toBe(2400);
  });

  /**
   * 下拉的**待应用值**必须跟随当前识别结果,而不是恒为任务优先档。
   *
   * 缺陷形态(2026-11-07 修前):`pendingTier` 硬编码 `'task'` 且没有任何同步,
   * 用户即使当前是保守/极限档,下拉也停在「任务优先档（默认）」——看起来像「档位被
   * 锁死在任务优先档」,点「应用档位」还会把它悄悄降/升回任务优先档。
   * 自定义档不能硬塞进三档之一(那等于替用户猜),此时回落到默认档但保留提示。
   */
  it('待应用档位默认跟随当前识别档,不再恒为任务优先档', () => {
    expect(initialPendingTier('extreme')).toBe('extreme');
    expect(initialPendingTier('steady')).toBe('steady');
    expect(initialPendingTier('task')).toBe('task');
    // 自定义值不属于任何一档:下拉只能落在某个档上(否则 select 无选中项),
    // 此时回落到默认档,但「当前识别」文案会如实显示「自定义」。
    expect(initialPendingTier('custom')).toBe('task');
  });
});

describe('genSettings 剧情推演词条同步两档(RPFLOW-2)', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('store 默认值与后端缺省一致(角色档开 / 全局档关)', () => {
    const store = useGenSettingsStore();
    expect(store.worldbookSyncCharacterEnabled).toBe(true);
    expect(store.worldbookSyncGlobalEnabled).toBe(false);
  });

  it('loadSettings 回填服务端值;缺字段兜底 true / false', async () => {
    const store = useGenSettingsStore();
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({ worldbook_sync_character_enabled: false, worldbook_sync_global_enabled: true }),
    );
    await store.loadSettings();
    expect(store.worldbookSyncCharacterEnabled).toBe(false);
    expect(store.worldbookSyncGlobalEnabled).toBe(true);

    // 旧服务端/异常响应缺字段:回退默认(角色档开 / 全局档关,与后端缺省一致)
    getSettingsMock.mockReset().mockResolvedValue(
      withoutFields(makeSettings(), ['worldbook_sync_character_enabled', 'worldbook_sync_global_enabled']),
    );
    await store.loadSettings();
    expect(store.worldbookSyncCharacterEnabled).toBe(true);
    expect(store.worldbookSyncGlobalEnabled).toBe(false);
  });

  it('saveSettings 响应回填两个字段(与 loadSettings 同口径)', async () => {
    const store = useGenSettingsStore();
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({ worldbook_sync_character_enabled: false, worldbook_sync_global_enabled: true }),
    });
    await store.saveSettings({ worldbook_sync_character_enabled: false, worldbook_sync_global_enabled: true });
    expect(saveSettingsMock).toHaveBeenCalledWith(
      { worldbook_sync_character_enabled: false, worldbook_sync_global_enabled: true },
      'roleplay',
    );
    expect(store.worldbookSyncCharacterEnabled).toBe(false);
    expect(store.worldbookSyncGlobalEnabled).toBe(true);
  });
});

describe('genSettings 编码能力包开关(task_coding_bundle_enabled)', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('loadSettings 回填服务端值;缺字段兜底 false(默认关)', async () => {
    const store = useGenSettingsStore();
    getSettingsMock.mockReset().mockResolvedValue(makeSettings({ task_coding_bundle_enabled: true }));
    await store.loadSettings();
    expect(store.taskCodingBundleEnabled).toBe(true);

    // 旧服务端/异常响应缺字段:不得污染 store,回退默认关
    // (抹字段用 withoutFields,避免 `as unknown as` 推高 check-frontend-lint 的 ratchet 基线)
    getSettingsMock.mockReset().mockResolvedValue(
      withoutFields(makeSettings(), ['task_coding_bundle_enabled']),
    );
    await store.loadSettings();
    expect(store.taskCodingBundleEnabled).toBe(false);
  });

  it('saveSettings 响应回填 taskCodingBundleEnabled(与 loadSettings 同口径)', async () => {
    const store = useGenSettingsStore();
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({ task_coding_bundle_enabled: true }),
    });
    await store.saveSettings({ task_coding_bundle_enabled: true });
    expect(saveSettingsMock).toHaveBeenCalledWith({ task_coding_bundle_enabled: true }, 'roleplay');
    expect(store.taskCodingBundleEnabled).toBe(true);
  });
});

describe('genSettings 文学能力包双开关(LIT-1)', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('loadSettings 回填服务端值;缺字段兜底 false(默认关)', async () => {
    const store = useGenSettingsStore();
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({ literary_bundle_enabled: true, task_literary_bundle_enabled: true }),
    );
    await store.loadSettings();
    expect(store.literaryBundleEnabled).toBe(true);
    expect(store.taskLiteraryBundleEnabled).toBe(true);

    // 旧服务端/异常响应缺字段:不得污染 store,回退默认关
    getSettingsMock.mockReset().mockResolvedValue(
      withoutFields(makeSettings(), ['literary_bundle_enabled', 'task_literary_bundle_enabled']),
    );
    await store.loadSettings();
    expect(store.literaryBundleEnabled).toBe(false);
    expect(store.taskLiteraryBundleEnabled).toBe(false);
  });

  it('saveSettings 响应回填两个开关(与 loadSettings 同口径)', async () => {
    const store = useGenSettingsStore();
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({ literary_bundle_enabled: true, task_literary_bundle_enabled: false }),
    });
    await store.saveSettings({ literary_bundle_enabled: true });
    expect(saveSettingsMock).toHaveBeenCalledWith({ literary_bundle_enabled: true }, 'roleplay');
    expect(store.literaryBundleEnabled).toBe(true);
    expect(store.taskLiteraryBundleEnabled).toBe(false);
  });
});

describe('genSettings 授权模式三档(2026-09 授权改造)', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('loadSettings 读取 authorization_mode 三档', async () => {
    const store = useGenSettingsStore();
    for (const mode of ['strict', 'loose', 'bypass'] as const) {
      getSettingsMock.mockReset().mockResolvedValue(makeSettings({ authorization_mode: mode }));
      await store.loadSettings();
      expect(store.authorizationMode).toBe(mode);
    }
  });

  it('旧配置只有 bypass_mode 时映射:true→bypass,false→strict', async () => {
    const store = useGenSettingsStore();
    // 模拟旧服务端:authorization_mode 缺失,仅 bypass_mode
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({
        authorization_mode: undefined as unknown as 'loose',
        bypass_mode: true,
      }),
    );
    await store.loadSettings();
    expect(store.authorizationMode).toBe('bypass');

    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({
        authorization_mode: undefined as unknown as 'loose',
        bypass_mode: false,
      }),
    );
    await store.loadSettings();
    expect(store.authorizationMode).toBe('strict');
  });

  it('setAuthorizationMode 持久化 authorization_mode 并回填', async () => {
    const store = useGenSettingsStore();
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({ authorization_mode: 'strict' }),
    });
    await store.setAuthorizationMode('strict');
    expect(saveSettingsMock).toHaveBeenCalledWith({ authorization_mode: 'strict' }, 'roleplay');
    expect(store.authorizationMode).toBe('strict');
  });

  it('setAuthorizationMode 失败时回滚本地值', async () => {
    const store = useGenSettingsStore();
    store.authorizationMode = 'loose';
    saveSettingsMock.mockReset().mockRejectedValue(new Error('网络错误'));
    await store.setAuthorizationMode('bypass');
    expect(store.authorizationMode).toBe('loose');
  });

  it('loadSettings 回填始终需授权清单、超时与任务工具策略', async () => {
    const store = useGenSettingsStore();
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({
        bypass_blacklist: ['write', 'replace'],
        tool_authorization_timeout_secs: 120,
        task_tool_policy: 'all',
        task_tool_allowlist: ['read'],
      }),
    );
    await store.loadSettings();
    expect(store.authorizationAlwaysRequired).toEqual(['write', 'replace']);
    expect(store.toolAuthorizationTimeoutSecs).toBe(120);
    expect(store.taskToolPolicy).toBe('all');
    expect(store.taskToolAllowlist).toEqual(['read']);
  });
});

describe('genSettings 文学包选择型字段(LIT-6/LIT-7)', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('loadSettings 回填两个选择型字段;缺字段兜底空串(不注入 / 不改变)', async () => {
    const store = useGenSettingsStore();
    getSettingsMock.mockReset().mockResolvedValue(
      makeSettings({ literary_style_preset: 'hardboiled', literary_recommend_preset: 'long' }),
    );
    await store.loadSettings();
    expect(store.literaryStylePreset).toBe('hardboiled');
    expect(store.literaryRecommendPreset).toBe('long');

    // 旧服务端/异常响应缺字段:不得污染 store,回退空串(= 不注入 / 不改变)
    getSettingsMock.mockReset().mockResolvedValue(
      withoutFields(makeSettings(), ['literary_style_preset', 'literary_recommend_preset']),
    );
    await store.loadSettings();
    expect(store.literaryStylePreset).toBe('');
    expect(store.literaryRecommendPreset).toBe('');
  });

  it('saveSettings 响应回填两个选择型字段(与 loadSettings 同口径)', async () => {
    const store = useGenSettingsStore();
    saveSettingsMock.mockReset().mockResolvedValue({
      ok: true,
      settings: makeSettings({
        literary_style_preset: 'classical',
        literary_recommend_preset: 'medium',
      }),
    });
    await store.saveSettings({ literary_style_preset: 'classical' });
    expect(store.literaryStylePreset).toBe('classical');
    // 推荐档写入会顺带改压缩三项,故保存响应必须整份回填(否则 UI 与已落库值分叉)
    expect(store.literaryRecommendPreset).toBe('medium');
  });
});

describe('P0-8:saveSettings 模式守卫覆盖模型回写', () => {
  beforeEach(() => {
    memStorage.clear();
    setActivePinia(createPinia());
  });

  it('saveSettings 在飞期间切模式后,迟到响应不得覆盖当前模式 model', async () => {
    const task = useTaskStore();
    const modelConn = useModelConnStore();
    const store = useGenSettingsStore();

    task.appMode = 'roleplay';
    modelConn.model = 'current-task-model';
    const saveGate: { resolve: ((v: { ok: boolean; settings: RuntimeSettings }) => void) | null } = { resolve: null };
    saveSettingsMock.mockReset().mockReturnValueOnce(new Promise((r) => { saveGate.resolve = r; }));

    const p = store.saveSettings({ default_temperature: 0.7 }, 'roleplay');
    // 在飞期间切到 task 模式
    task.appMode = 'task';
    saveGate.resolve?.({ ok: true, settings: makeSettings({ model: 'stale-roleplay-model' }) });
    await p;

    expect(modelConn.model, '迟到的旧模式保存响应不得覆盖新模式模型').toBe('current-task-model');
  });
});
