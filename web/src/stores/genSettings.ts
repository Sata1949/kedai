// 生成设置 store:生成参数(温度/Top-P/长度/上下文/工具轮次)、上下文压缩、记忆蒸馏、
// 子代理参数、Agent 设置草稿(系统提示词/搜索端点/变量注入位置/反思系列)、授权模式、
// 提示词注入配置、自定义 Agent 执行流程库,以及 loadSettings/saveSettings 读写服务端设置。
// 从 store.ts 按领域拆分。跨 store 依赖实况(2026-09-13 批次 5.1 核对):
//   - appMode 顶层 import useTaskStore 直读(loadSettings/saveSettings 按模式取覆盖层);
//     该边单向(task 不 import 本 store),storeBridge 无 appMode 桥;
//   - 对 uiPrefs 的两个写点(全局 render_html 默认值 + 生效值同步)改走回调桥
//     (storeBridge.ts 的 notifyRenderHtmlDefault),本 store 不 import uiPrefs;
//   - modelConn 是叶子 store(不反向引用本 store),保留直接引用。
import { defineStore } from 'pinia';
import { ref } from 'vue';
import * as api from '../api';
import { useModelConnStore } from './modelConn';
import { useTaskStore } from './task';
import {
  notifyRenderHtmlDefault,
  registerSettingsLoader,
  registerSettingsSaver,
} from './storeBridge';

/** 读取授权模式:新字段优先;旧配置只有 bypass_mode 时按 true→bypass / false→strict 映射 */
function readAuthorizationMode(s: api.RuntimeSettings): api.AuthorizationMode {
  const m = s.authorization_mode as api.AuthorizationMode | undefined;
  if (m === 'strict' || m === 'loose' || m === 'bypass') return m;
  return s.bypass_mode ? 'bypass' : 'strict';
}

/** 团队总预算可调下限(秒;与服务端 `TASK_TEAM_BUDGET_MIN_SECS` 同源) */
export const TASK_TEAM_BUDGET_MIN_SECS = 600;
/** 团队总预算可调上限(秒;超过即「不限」,与服务端 `TASK_TEAM_BUDGET_MAX_SECS` 同源) */
export const TASK_TEAM_BUDGET_MAX_SECS = 1200;
/** 团队总预算默认值(秒;TPROF-1 起 0 = 不限,服务端默认同值) */
export const TASK_TEAM_BUDGET_DEFAULT_SECS = 0;

/** 任务向缺省生成参数(与后端 `TASK_DEFAULT_TEMPERATURE/TOP_P/OUTPUT_TOKENS` 逐值对应) */
export const TASK_DEFAULT_TEMPERATURE = 1.0;
export const TASK_DEFAULT_TOP_P = 1.0;
export const TASK_DEFAULT_OUTPUT_TOKENS = 65536;

/** 任务参数档位(TPROF-2):默认任务优先,用户可切保守/极限;手动改过任一项即「自定义」 */
export type TaskParamTier = 'steady' | 'task' | 'extreme';
export type TaskParamTierOrCustom = TaskParamTier | 'custom';

/** 档位覆盖的任务参数集合(与设置页批量保存的字段一一对应) */
export interface TaskParamTierValues {
  temperature: number;
  topP: number;
  maxTokens: number;
  maxFlowCallDepth: number;
  maxFlowCallsPerTask: number;
  defaultNodeMaxContext: number;
  toolHistoryKeepRounds: number;
  toolHistoryBudgetTokens: number;
  subagentMaxDepth: number;
  subagentMaxConcurrency: number;
  subagentResultMaxChars: number;
  taskStepBudgetSecs: number;
  taskTotalBudgetSecs: number;
  taskTeamBudgetSecs: number;
  taskIdleTimeoutSecs: number;
}

/**
 * 三档任务参数(TPROF-2,2026-11-05)。
 *
 * - 保守档:旧任务优先档的取值,成本敏感/小模型可用;
 * - 任务优先档(默认):旧极限档的取值,后端默认值逐值等于本档;
 * - 极限档:输出、流程、历史与子代理拉到设置允许的上限,但**保留**步骤墙钟 3600 秒
 *   与空闲 2400 秒两个安全闸(防单步跑飞与僵尸任务);任务总预算/团队预算仍不限。
 * 空转熔断/单次 token 预算不进入档位:它们是成本安全阀,由用户单独控制。
 */
export const TASK_PARAM_TIERS: Record<TaskParamTier, TaskParamTierValues> = {
  steady: {
    temperature: TASK_DEFAULT_TEMPERATURE,
    topP: TASK_DEFAULT_TOP_P,
    maxTokens: 32768,
    maxFlowCallDepth: 3,
    maxFlowCallsPerTask: 24,
    defaultNodeMaxContext: 0,
    toolHistoryKeepRounds: 12,
    toolHistoryBudgetTokens: 65536,
    subagentMaxDepth: 3,
    subagentMaxConcurrency: 8,
    subagentResultMaxChars: 8000,
    taskStepBudgetSecs: 3600,
    taskTotalBudgetSecs: 0,
    taskTeamBudgetSecs: 0,
    taskIdleTimeoutSecs: 2400,
  },
  task: {
    temperature: TASK_DEFAULT_TEMPERATURE,
    topP: TASK_DEFAULT_TOP_P,
    maxTokens: TASK_DEFAULT_OUTPUT_TOKENS,
    maxFlowCallDepth: 5,
    maxFlowCallsPerTask: 64,
    defaultNodeMaxContext: 0,
    toolHistoryKeepRounds: 16,
    toolHistoryBudgetTokens: 131072,
    subagentMaxDepth: 4,
    subagentMaxConcurrency: 16,
    subagentResultMaxChars: 8000,
    taskStepBudgetSecs: 3600,
    taskTotalBudgetSecs: 0,
    taskTeamBudgetSecs: 0,
    taskIdleTimeoutSecs: 2400,
  },
  extreme: {
    temperature: TASK_DEFAULT_TEMPERATURE,
    topP: TASK_DEFAULT_TOP_P,
    maxTokens: 131072,
    maxFlowCallDepth: 5,
    maxFlowCallsPerTask: 64,
    defaultNodeMaxContext: 0,
    toolHistoryKeepRounds: 32,
    toolHistoryBudgetTokens: 1048576,
    subagentMaxDepth: 4,
    subagentMaxConcurrency: 16,
    subagentResultMaxChars: 8000,
    taskStepBudgetSecs: 3600,
    taskTotalBudgetSecs: 0,
    taskTeamBudgetSecs: 0,
    taskIdleTimeoutSecs: 2400,
  },
};

/** 任务优先档即后端缺省口径 */
export const TASK_PARAM_DEFAULTS: TaskParamTierValues = TASK_PARAM_TIERS.task;

export const TASK_PARAM_TIER_LABELS: Record<TaskParamTier, string> = {
  steady: '保守档',
  task: '任务优先档（默认）',
  extreme: '极限档',
};

/** 浮点比较容差:温度/Top-P 由后端 JSON 回传,避免 0.3 与 0.30000000000000004 误判 */
const TIER_EPSILON = 1e-9;

/**
 * 档位下拉的**默认待应用值**(2026-11-07 修复「档位看似锁死在任务优先档」)。
 *
 * 修前组件把 `pendingTier` 硬编码为 `'task'` 且从不与当前识别结果同步:用户的当前
 * 参数是保守档或极限档时,下拉仍显示「任务优先档（默认）」;更糟的是此时点「应用档位」
 * 会把他现有的档位悄悄改回任务优先档——用户视角就是「档位被锁死了」。
 *
 * `custom` 不属于任何一档,而下拉必须落在某个具体档上(否则 select 无选中项),
 * 故回落到默认档;「当前识别」徽标仍如实显示「自定义（手动改过任一项）」,
 * 不替用户猜他想要哪一档。
 */
export function initialPendingTier(current: TaskParamTierOrCustom): TaskParamTier {
  return current === 'custom' ? 'task' : current;
}

/**
 * 识别当前值属于哪一档;任一项不匹配即 `custom`(不猜、不四舍五入)。
 * 团队预算先走 `normalizeTaskTeamBudgetSecs`:>1200 的服务端语义是「不限」(0),
 * 不归一的话保存后的 0 会被误识别成自定义。
 */
export function identifyTaskParamTier(values: TaskParamTierValues): TaskParamTierOrCustom {
  const teamBudget = normalizeTaskTeamBudgetSecs(values.taskTeamBudgetSecs);
  for (const tier of ['steady', 'task', 'extreme'] as const) {
    const t = TASK_PARAM_TIERS[tier];
    if (
      Math.abs(values.temperature - t.temperature) < TIER_EPSILON &&
      Math.abs(values.topP - t.topP) < TIER_EPSILON &&
      values.maxTokens === t.maxTokens &&
      values.maxFlowCallDepth === t.maxFlowCallDepth &&
      values.maxFlowCallsPerTask === t.maxFlowCallsPerTask &&
      values.defaultNodeMaxContext === t.defaultNodeMaxContext &&
      values.toolHistoryKeepRounds === t.toolHistoryKeepRounds &&
      values.toolHistoryBudgetTokens === t.toolHistoryBudgetTokens &&
      values.subagentMaxDepth === t.subagentMaxDepth &&
      values.subagentMaxConcurrency === t.subagentMaxConcurrency &&
      values.subagentResultMaxChars === t.subagentResultMaxChars &&
      values.taskStepBudgetSecs === t.taskStepBudgetSecs &&
      values.taskTotalBudgetSecs === t.taskTotalBudgetSecs &&
      teamBudget === normalizeTaskTeamBudgetSecs(t.taskTeamBudgetSecs) &&
      values.taskIdleTimeoutSecs === t.taskIdleTimeoutSecs
    ) {
      return tier;
    }
  }
  return 'custom';
}

/** 档位 → PUT /api/settings 的 patch(一次整批提交,后端原子应用) */
export function buildTaskParamTierPatch(tier: TaskParamTier): api.RuntimeSettingsPatch {
  const v = TASK_PARAM_TIERS[tier];
  return {
    default_temperature: v.temperature,
    default_top_p: v.topP,
    default_max_tokens: v.maxTokens,
    max_flow_call_depth: v.maxFlowCallDepth,
    max_flow_calls_per_task: v.maxFlowCallsPerTask,
    default_node_max_context: v.defaultNodeMaxContext,
    tool_history_keep_rounds: v.toolHistoryKeepRounds,
    tool_history_budget_tokens: v.toolHistoryBudgetTokens,
    subagent_max_depth: v.subagentMaxDepth,
    subagent_max_concurrency: v.subagentMaxConcurrency,
    subagent_result_max_chars: v.subagentResultMaxChars,
    task_step_budget_secs: v.taskStepBudgetSecs,
    task_total_budget_secs: v.taskTotalBudgetSecs,
    task_team_budget_secs: v.taskTeamBudgetSecs,
    task_idle_timeout_secs: v.taskIdleTimeoutSecs,
  };
}

/**
 * 归一团队总预算:`0` = 不限;`600..=1200` = 有限值;`>1200` 归为 `0`(不限);
 * `1..599` 抬到下限 `600`。输入框失焦、保存前与 loadSettings 共用同一判据,
 * 保证界面显示值与服务端实际值一致(服务端对 >1200 也做同样的归一)。
 */
export function normalizeTaskTeamBudgetSecs(value: number): number {
  if (!Number.isFinite(value)) return TASK_TEAM_BUDGET_DEFAULT_SECS;
  if (value === 0) return 0;
  if (value > TASK_TEAM_BUDGET_MAX_SECS) return 0;
  return Math.max(TASK_TEAM_BUDGET_MIN_SECS, Math.round(value));
}

export const useGenSettingsStore = defineStore('app.genSettings', () => {
  // ===== 生成参数 =====
  const temperature = ref(0.8);
  const topP = ref(0.9);
  const maxTokens = ref(1024);
  /** 上下文窗口上限(token):历史超出后按时间裁剪(服务端执行;最低 64K,上限 1M) */
  const maxContextTokens = ref(65536);
  /** AGENT/CUSTOM 模式工具循环轮次上限(服务端默认 32,1..=200) */
  const maxToolRounds = ref(32);
  /** 流程动态调用嵌套深度上限(**任务侧**,A 批 A3;TPROF-2 起服务端默认 5,1..=5) */
  const maxFlowCallDepth = ref(5);
  /** 单任务内流程调用次数上限(**任务侧**,A 批 A3;TPROF-2 起服务端默认 64,1..=64) */
  const maxFlowCallsPerTask = ref(64);
  /** 节点默认上下文上限(**任务侧**,A 批 A4;服务端默认 0 = 不裁剪,否则 256..=1048576) */
  const defaultNodeMaxContext = ref(0);
  /** 工具循环历史保留的最近完整轮数(TPROF-2 起服务端默认 16,1..=32) */
  const toolHistoryKeepRounds = ref(16);
  /** 工具循环历史 token 预算(TPROF-2 起服务端默认 131072;0 = 禁用预算闸门) */
  const toolHistoryBudgetTokens = ref(131072);
  /** 单次生成的 token 预算(服务端默认 0 = 关闭;HB-1 成本护栏) */
  const sessionTokenBudget = ref(0);
  /** 预算超限动作:warn(只提示一次,默认)/ stop(停止本轮工具循环) */
  const sessionBudgetAction = ref<'warn' | 'stop'>('warn');
  /** 语义熔断窗口(服务端默认 16) */
  const loopGuardSemanticWindow = ref(16);
  /** 语义熔断同工具调用次数下限(服务端默认 12;0 = 关闭) */
  const loopGuardSemanticMinCalls = ref(12);
  /** 语义熔断输出指纹去重上限(服务端默认 2) */
  const loopGuardSemanticMaxDistinct = ref(2);
  /** 任务步骤墙钟预算秒数(服务端默认 3600 = 开;0 = 关闭本闸门) */
  const taskStepBudgetSecs = ref(3600);
  /** 任务级总预算秒数(PRODCAP-2;服务端默认 0 = 关;0 = 关闭,否则 1..=86400) */
  const taskTotalBudgetSecs = ref(0);
  /** 团队任务执行阶段总预算秒数(TMR3-4;TPROF-1 起服务端默认 0 = 不限,否则 600..=1200) */
  const taskTeamBudgetSecs = ref(TASK_TEAM_BUDGET_DEFAULT_SECS);
  /** 任务空闲超时秒数(服务端默认 2400;0 = 关闭看守) */
  const taskIdleTimeoutSecs = ref(2400);
  /** 变量两步生成独立模型(空串 = 与正文共用;HB-7) */
  const mvuModel = ref('');
  /** 变量两步生成独立温度输入(空串 = 跟随内置 0.3;保存时映射为清除哨兵) */
  const mvuTemperatureInput = ref('');
  /** 上下文压缩模式(off / manual / auto;服务端默认 off) */
  const compactionMode = ref<'off' | 'manual' | 'auto'>('off');
  /** 上下文压缩触发阈值(0.5..=0.95;服务端默认 0.8) */
  const compactionThreshold = ref(0.8);
  /** 压缩后保留的最近消息条数(2..=200;服务端默认 4,越界钳回默认) */
  const compactionKeepRecent = ref(4);
  /** snip 零成本裁剪的超长消息阈值(字节;0 = 禁用,上限 1MB;服务端默认 8192) */
  const compactionSnipBytes = ref(8192);
  /** 跨会话记忆蒸馏开关(服务端默认 false;关闭时蒸馏端点返回 400 带指引) */
  const memoryDistillEnabled = ref(false);
  /** 每次注入提示词的记忆条数上限(0..=50;服务端默认 8) */
  const memoryInjectLimit = ref(8);
  /** 记忆槽字符预算(0..=20000;0 = 不限制;服务端默认 2000):按精选排序累积到预算即停 */
  const memoryInjectCharBudget = ref(2000);
  /** 每角色记忆容量上限(0..=10000;0 = 不淘汰;服务端默认 200):超出后最低分条目置 selected=0 */
  const memoryMaxEntries = ref(200);
  /** 剧情推演词条同步·角色档(RPFLOW-2;服务端默认 true):deep/agent 归档步可更新
   *  「绑定到当前角色的世界书 + 角色卡内嵌条目」中的绿灯(触发)词条;
   *  命中蓝灯(常驻)条目时不改写,改为新建绿灯条目 */
  const worldbookSyncCharacterEnabled = ref(true);
  /** 剧情推演词条同步·全局档(RPFLOW-2;服务端默认 false = 关闭):同上,作用范围为
   *  全局世界书(未绑定角色);默认关——全局书常服务多个角色,改动影响面更大 */
  const worldbookSyncGlobalEnabled = ref(false);
  /** 技能渐进披露开关(服务端默认 true):system 只注入「名称:用途」清单,正文按需 read */
  const skillProgressiveDisclosure = ref(true);
  /** 子智能体最大嵌套深度(1..=4;TPROF-2 起服务端默认 4) */
  const subagentMaxDepth = ref(4);
  /** 子智能体最大并发数(1..=16;TPROF-2 起服务端默认 16) */
  const subagentMaxConcurrency = ref(16);
  /** 子智能体结果最大字符数(500..=8000;TPROF-1 起服务端默认 8000,超出截断带尾注) */
  const subagentResultMaxChars = ref(8000);
  /** 回退快照(undo)开关(批次 6.1b;服务端默认 true):开时写工具执行前自动存档 */
  const undoEnabled = ref(true);
  /** MCP stdio 客户端总开关(批次 6.2;服务端默认 false;仅启动时装配,改后重启生效) */
  const mcpEnabled = ref(false);
  /** MCP 服务器列表(全量替换语义;服务端默认空) */
  const mcpServers = ref<api.McpServerConfig[]>([]);
  /** 命令执行总开关(阶段 E;服务端默认 false = 关闭,须用户显式开启) */
  const execEnabled = ref(false);
  /** Android 执行层档位放行(默认全关;仅 Android 有意义,桌面恒走沙箱档) */
  const execAllowRoot = ref(false);
  const execAllowShizuku = ref(false);
  const execAllowSandbox = ref(false);
  /** 「视觉与截图」总开关(视觉能力包;默认 false = 关闭,须用户显式开启;全局字段) */
  const visionScreenshotEnabled = ref(false);
  /** 授权模式三档(服务端默认 loose):strict=读/写/删都需授权;loose=读/写放行、删需授权;bypass=除系统路径写删外全放行 */
  const authorizationMode = ref<api.AuthorizationMode>('loose');
  /** 「始终需授权」清单(名单内工具在三档模式下都需授权) */
  const authorizationAlwaysRequired = ref<string[]>([]);
  /** 授权等待超时(秒;30..=1800) */
  const toolAuthorizationTimeoutSecs = ref(300);
  /** 任务模式工具策略 */
  const taskToolPolicy = ref<'all' | 'deny_dangerous' | 'allowlist'>('deny_dangerous');
  /** 任务模式工具白名单 */
  const taskToolAllowlist = ref<string[]>([]);

  // ===== Agent 设置(编辑区草稿,保存时随 patch 提交) =====
  const agentSystemPrompt = ref('');
  /**
   * 当前已回填到 store 的设置属于哪个模式(RTSPLIT-2)。
   *
   * 与 `appMode` 不一致 = 正在切换中(请求在飞或刚失败)。设置页据此提示「正在切换为 X 模式」,
   * 避免用户把切换窗口里的旧文本当成「提示词不随模式切换」。
   */
  const settingsMode = ref<'roleplay' | 'task' | null>(null);
  /** 设置加载失败信息(空 = 无错误)。此前 catch 全静默,失败与「切模式没生效」在界面上无法区分。 */
  const settingsError = ref('');
  const searchEndpoint = ref('');
  /** mvu 变量状态注入位置(user_tail 默认缓存友好 / system 兼容) */
  const mvuVarsPosition = ref<'system' | 'user_tail'>('user_tail');
  /** 反思提示词(空 = 机械规则检查;非空 = 反思步骤调用 LLM 判定) */
  const reflectPrompt = ref('');
  /** 复杂模式预设尾部提示词(空 = 禁用;位置0 尾部) */
  const presetTailPrompt = ref('');
  /** 预设尾部提示词注入角色(user / assistant) */
  const presetTailRole = ref<'user' | 'assistant'>('user');
  /** 反思失败建议的可选补充说明(主体建议由引擎自动生成,注入位置0 内预设尾部之前;空 = 仅自动建议) */
  const reflectAdvicePrompt = ref('');
  /** 反思失败建议注入角色(user / assistant) */
  const reflectAdviceRole = ref<'user' | 'assistant'>('user');

  /** 任务模式编码能力包开关(服务端默认 false = 关闭)。
   *  开启后任务执行者**未自定义**系统提示词时,默认值改用「编码执行者模板」
   *  (先读后写/遵循既有风格/改完跑验证/最小改动);自定义值优先。不影响角色扮演模式。 */
  const taskCodingBundleEnabled = ref(false);

  /** 文学能力包开关(服务端默认 false = 关闭;LIT-1)。仅角色扮演模式生效:
   *  开启后角色扮演侧**缺省**提示词取文学增强版、并追加两段文学注入;
   *  用户在提示词框自定义过则自定义值优先,本开关只影响默认值。纯扁平字段。 */
  const literaryBundleEnabled = ref(false);

  /** 任务模式文学能力包开关(服务端默认 false = 关闭;LIT-1)。对称编码包:
   *  开启后任务执行者**未自定义**系统提示词时,默认值改用文学向变体;
   *  自定义值优先。不影响角色扮演模式。 */
  const taskLiteraryBundleEnabled = ref(false);

  /** 文学包文风预设(LIT-6;空串 = 不注入)。取值见服务端常量清单(四档);
   *  未知取值服务端 400,故前端只经下拉常量给值。纯扁平字段、仅角色扮演模式生效。 */
  const literaryStylePreset = ref('');

  /** 文学包长程一致性推荐档(LIT-7;空串 = 不改变)。选档会写入压缩三项数值,
   *  选回空串由服务端按写入前快照恢复(与「恢复默认值」不同)。 */
  const literaryRecommendPreset = ref('');

  /** 任务模式默认连接(TM-SET-1;空串 = 跟随默认连接)。
   *  任务连接回退链:逐任务/节点显式连接 → 本项 → 默认连接;仅任务模式消费。 */
  const taskDefaultConnectionId = ref('');

  // ===== 提示词注入(简单模式 + 楼层系统;全局配置) =====
  const promptInject = ref<api.PromptInjectConfig | null>(null);
  // ===== 自定义 Agent 执行流程(custom 模式;全局配置) =====
  const agentFlowLibrary = ref<api.AgentFlowLibrary | null>(null);

  /**
   * 把整份运行期设置回填到 store(load 与 save 响应用同一条路径)。
   *
   * 数值/枚举字段统一兜底默认值:后端异常响应(缺字段/null)不得污染 store 打崩渲染。
   * `model` 不在本函数内:load 只在为空时回填、save 无条件覆盖,两种语义由调用方各自处理。
   */
  function applyRuntimeSettings(s: api.RuntimeSettings): void {
    temperature.value = s.default_temperature ?? 0.8;
    topP.value = s.default_top_p ?? 0.9;
    maxTokens.value = s.default_max_tokens ?? 1024;
    maxContextTokens.value = s.max_context_tokens ?? 65536;
    maxToolRounds.value = s.max_tool_rounds ?? 32;
    maxFlowCallDepth.value = s.max_flow_call_depth ?? 5;
    maxFlowCallsPerTask.value = s.max_flow_calls_per_task ?? 64;
    defaultNodeMaxContext.value = s.default_node_max_context ?? 0;
    toolHistoryKeepRounds.value = s.tool_history_keep_rounds ?? 16;
    toolHistoryBudgetTokens.value = s.tool_history_budget_tokens ?? 131072;
    sessionTokenBudget.value = s.session_token_budget ?? 0;
    sessionBudgetAction.value = s.session_budget_action === 'stop' ? 'stop' : 'warn';
    loopGuardSemanticWindow.value = s.loop_guard_semantic_window ?? 16;
    loopGuardSemanticMinCalls.value = s.loop_guard_semantic_min_calls ?? 12;
    loopGuardSemanticMaxDistinct.value = s.loop_guard_semantic_max_distinct ?? 2;
    taskStepBudgetSecs.value = s.task_step_budget_secs ?? 3600;
    taskTotalBudgetSecs.value = s.task_total_budget_secs ?? 0;
    taskTeamBudgetSecs.value = normalizeTaskTeamBudgetSecs(
      s.task_team_budget_secs ?? TASK_TEAM_BUDGET_DEFAULT_SECS,
    );
    taskIdleTimeoutSecs.value = s.task_idle_timeout_secs ?? 2400;
    mvuModel.value = s.mvu_model ?? '';
    mvuTemperatureInput.value =
      typeof s.mvu_temperature === 'number' ? String(s.mvu_temperature) : '';
    agentSystemPrompt.value = s.agent_system_prompt ?? '';
    searchEndpoint.value = s.search_endpoint ?? '';
    mvuVarsPosition.value = (s.mvu_vars_position ?? 'user_tail') as 'system' | 'user_tail';
    reflectPrompt.value = s.reflect_prompt ?? '';
    presetTailPrompt.value = s.preset_tail_prompt ?? '';
    presetTailRole.value = s.preset_tail_role === 'assistant' ? 'assistant' : 'user';
    reflectAdvicePrompt.value = s.reflect_advice_prompt ?? '';
    reflectAdviceRole.value = s.reflect_advice_role === 'assistant' ? 'assistant' : 'user';
    taskCodingBundleEnabled.value = s.task_coding_bundle_enabled ?? false;
    literaryBundleEnabled.value = s.literary_bundle_enabled ?? false;
    taskLiteraryBundleEnabled.value = s.task_literary_bundle_enabled ?? false;
    literaryStylePreset.value = s.literary_style_preset ?? '';
    literaryRecommendPreset.value = s.literary_recommend_preset ?? '';
    taskDefaultConnectionId.value = s.task_default_connection_id ?? '';
    authorizationMode.value = readAuthorizationMode(s);
    authorizationAlwaysRequired.value = Array.isArray(s.bypass_blacklist)
      ? s.bypass_blacklist
      : [];
    toolAuthorizationTimeoutSecs.value = s.tool_authorization_timeout_secs ?? 300;
    taskToolPolicy.value = s.task_tool_policy ?? 'deny_dangerous';
    taskToolAllowlist.value = Array.isArray(s.task_tool_allowlist) ? s.task_tool_allowlist : [];
    // 全局默认变更经回调桥通知 uiPrefs(其内部写 defaultRenderHtml 并按卡记忆重算生效值)
    notifyRenderHtmlDefault(s.render_html ?? false);
    compactionMode.value = (s.compaction_mode as 'off' | 'manual' | 'auto') ?? 'off';
    compactionThreshold.value = s.compaction_threshold ?? 0.8;
    compactionKeepRecent.value = s.compaction_keep_recent ?? 4;
    compactionSnipBytes.value = s.compaction_snip_bytes ?? 8192;
    memoryDistillEnabled.value = s.memory_distill_enabled ?? false;
    memoryInjectLimit.value = s.memory_inject_limit ?? 8;
    memoryInjectCharBudget.value = s.memory_inject_char_budget ?? 2000;
    memoryMaxEntries.value = s.memory_max_entries ?? 200;
    // 剧情推演词条同步两档(RPFLOW-2):角色档缺字段兜底 true(与后端默认一致)
    worldbookSyncCharacterEnabled.value = s.worldbook_sync_character_enabled ?? true;
    worldbookSyncGlobalEnabled.value = s.worldbook_sync_global_enabled ?? false;
    skillProgressiveDisclosure.value = s.skill_progressive_disclosure ?? true;
    subagentMaxDepth.value = s.subagent_max_depth ?? 4;
    subagentMaxConcurrency.value = s.subagent_max_concurrency ?? 16;
    subagentResultMaxChars.value = s.subagent_result_max_chars ?? 8000;
    undoEnabled.value = s.undo_enabled ?? true;
    mcpEnabled.value = s.mcp_enabled ?? false;
    mcpServers.value = Array.isArray(s.mcp_servers) ? s.mcp_servers : [];
    execEnabled.value = s.exec_enabled ?? false;
    execAllowRoot.value = s.exec_allow_root ?? false;
    execAllowShizuku.value = s.exec_allow_shizuku ?? false;
    execAllowSandbox.value = s.exec_allow_sandbox ?? false;
    visionScreenshotEnabled.value = s.vision_screenshot_enabled ?? false;
  }

  /**
   * 加载运行期设置(API 连接 + 生成参数),仅回填本地默认值;按当前 appMode 读取对应合并值。
   *
   * 模式时效(RTSPLIT-2,2026-11-02):请求发出前快照 appMode,响应回来若模式已变则**丢弃**。
   * 此前直接 `applyRuntimeSettings(s)` 且 catch 全静默——快速切模式时后到的旧模式响应会覆盖
   * 新模式的值(提示词框停在上一模式文本),请求失败时更是毫无痕迹。两种都要可见。
   */
  async function loadSettings(): Promise<void> {
    const requestedMode = useTaskStore().appMode;
    settingsError.value = '';
    try {
      const s = await api.getSettings(requestedMode);
      // 期间切了模式:这份结果属于旧模式,丢弃(切模式那次会自己再拉)
      if (useTaskStore().appMode !== requestedMode) return;
      applyRuntimeSettings(s);
      settingsMode.value = requestedMode;
      const modelConn = useModelConnStore();
      if (!modelConn.model) modelConn.model = s.model;
    } catch (e) {
      if (useTaskStore().appMode !== requestedMode) return;
      // 不再静默:调用方(设置页)据此显示错误条,用户不会把「没加载出来」当成「模式没切」
      settingsError.value = `设置加载失败:${(e as Error).message}`;
    }
  }

  /** 保存运行期设置；直接调用取当前模式，排队保存显式传入提交时的模式。 */
  async function saveSettings(
    patch: api.RuntimeSettingsPatch,
    requestedMode = useTaskStore().appMode,
  ): Promise<void> {
    const res = await api.saveSettings(patch, requestedMode);
    const s = res.settings;
    // 模式时效:写入本身落在发起时的覆盖层(正确);但模型与界面回填只在该模式仍是当前模式时做。
    // 否则会把旧模式的值写进已切到新模式的界面——与 loadSettings 同一类覆盖。
    if (useTaskStore().appMode !== requestedMode) return;
    useModelConnStore().model = s.model;
    applyRuntimeSettings(s);
    settingsMode.value = requestedMode;
  }

  // 设置写入统一串行,避免 renderHtml 自动保存与设置面板保存交错回写旧响应。
  let settingsSaveQueue: Promise<void> = Promise.resolve();
  function queueSettingsSave(patch: api.RuntimeSettingsPatch): Promise<void> {
    const requestedMode = useTaskStore().appMode;
    const queued = settingsSaveQueue.then(() => saveSettings(patch, requestedMode));
    settingsSaveQueue = queued.catch(() => { /* 保持队列可继续使用 */ });
    return queued;
  }

  // 注册给回调桥(M5 断环):uiPrefs 保存全局 render_html 时经 queueSettingsSave 走
  // 同一串行队列——「设置写入统一串行」口径不变,同时免去 uiPrefs → genSettings 的
  // 顶层 import。
  registerSettingsSaver(queueSettingsSave);

  /**
   * 请求 Shizuku 权限(阶段 E):经 Tauri 事件转 Rust → JNI → Kotlin
   * (与 openExternal/shareFile 同一模式,绕开 remote origin 下的自定义命令 ACL)。
   * 仅 Android 有效;桌面/浏览器调用会得到明确错误(便于面板给出可读提示)。
   */
  async function requestShizukuPermission(): Promise<void> {
    const { isAndroidTauri } = await import('../platform');
    if (!isAndroidTauri) {
      throw new Error('Shizuku 仅在 Android 上可用');
    }
    const { emit } = await import('@tauri-apps/api/event');
    await emit('kedai://shizuku-request');
  }
  // 切换顶层模式后 task store 需按新模式覆盖层重载设置(经桥调用)
  registerSettingsLoader(loadSettings);

  /** 切换授权模式并持久化(输入框底部三档开关;失败回滚本地值) */
  async function setAuthorizationMode(mode: api.AuthorizationMode): Promise<void> {
    const prev = authorizationMode.value;
    if (prev === mode) return;
    authorizationMode.value = mode;
    try {
      await queueSettingsSave({ authorization_mode: mode });
    } catch {
      authorizationMode.value = prev;
    }
  }

  /** 团队预算输入失焦/变更时归一(组件直接写 store 会被架构门禁计数,故收为 action) */
  function normalizeTaskTeamBudget(): void {
    taskTeamBudgetSecs.value = normalizeTaskTeamBudgetSecs(taskTeamBudgetSecs.value);
  }

  /** 「不限」开关:勾选 → 0;取消 → 回到可调上限(默认值) */
  function setTaskTeamBudgetUnlimited(unlimited: boolean): void {
    taskTeamBudgetSecs.value = unlimited ? 0 : TASK_TEAM_BUDGET_MAX_SECS;
  }

  // ===== 提示词注入 =====

  /** 加载注入配置(简单模式 + 楼层);失败保持 null,区块显示加载失败 */
  async function loadPromptInject(): Promise<void> {
    try {
      promptInject.value = await api.getPromptInject();
    } catch (e) {
      console.error('加载提示词注入配置失败', e);
    }
  }

  /** 全量保存注入配置(服务端持久化到 data/prompt_floors.json) */
  async function savePromptInjectConfig(config: api.PromptInjectConfig): Promise<void> {
    promptInject.value = await api.savePromptInject(config);
  }

  // ===== 自定义 Agent 执行流程(流程库:多流程 + 当前选择) =====

  /** 加载流程库;失败保持 null,设置区块显示加载失败 */
  async function loadAgentFlow(): Promise<void> {
    try {
      const { library } = await api.getAgentFlow();
      agentFlowLibrary.value = library;
    } catch (e) {
      console.error('加载执行流程配置失败', e);
    }
  }

  /** 保存(创建或更新)流程并设为当前选中(服务端校验,失败抛错由调用方提示) */
  async function saveAgentFlowConfig(config: api.AgentFlowConfig): Promise<void> {
    agentFlowLibrary.value = await api.saveAgentFlow(config);
  }

  /** 切换当前选中流程 */
  async function selectAgentFlow(id: string): Promise<void> {
    agentFlowLibrary.value = await api.selectAgentFlow(id);
  }

  /** 删除流程(删除当前流程时服务端回退到第一个) */
  async function deleteAgentFlow(id: string): Promise<void> {
    agentFlowLibrary.value = await api.deleteAgentFlow(id);
  }

  /**
   * 导入搬运包(二维批次 7a):只新增(同内容跳过 / 同 id 异内容分配新 id),
   * 服务端校验在候选库上一次性完成——失败抛错且**本库不变**。返回报告供调用方提示。
   * B 批 B4:`onConflict='replace'` 走**覆盖**模式(覆盖同 id 且内容不同的那份,
   * 不可逆;UI 侧负责二次确认),缺省 = 现状 rename。
   */
  async function importAgentFlows(
    flows: api.AgentFlowConfig[],
    rootId?: string,
    onConflict?: api.FlowImportConflict,
  ): Promise<api.FlowImportReport> {
    const { library, report } = await api.importAgentFlows(flows, rootId, onConflict);
    agentFlowLibrary.value = library;
    return report;
  }

  return {
    temperature,
    topP,
    maxTokens,
    maxContextTokens,
    maxToolRounds,
    maxFlowCallDepth,
    maxFlowCallsPerTask,
    defaultNodeMaxContext,
    toolHistoryKeepRounds,
    toolHistoryBudgetTokens,
    sessionTokenBudget,
    sessionBudgetAction,
    loopGuardSemanticWindow,
    loopGuardSemanticMinCalls,
    loopGuardSemanticMaxDistinct,
    taskStepBudgetSecs,
    taskTotalBudgetSecs,
    taskTeamBudgetSecs,
    taskIdleTimeoutSecs,
    mvuModel,
    mvuTemperatureInput,
    compactionMode,
    compactionThreshold,
    compactionKeepRecent,
    compactionSnipBytes,
    memoryDistillEnabled,
    memoryInjectLimit,
    memoryInjectCharBudget,
    memoryMaxEntries,
    worldbookSyncCharacterEnabled,
    worldbookSyncGlobalEnabled,
    skillProgressiveDisclosure,
    subagentMaxDepth,
    subagentMaxConcurrency,
    subagentResultMaxChars,
    undoEnabled,
    mcpEnabled,
    mcpServers,
    execEnabled,
    execAllowRoot,
    execAllowShizuku,
    execAllowSandbox,
    visionScreenshotEnabled,
    authorizationMode,
    authorizationAlwaysRequired,
    toolAuthorizationTimeoutSecs,
    taskToolPolicy,
    taskToolAllowlist,
    requestShizukuPermission,
    setAuthorizationMode,
    normalizeTaskTeamBudget,
    setTaskTeamBudgetUnlimited,
    agentSystemPrompt,
    settingsMode,
    settingsError,
    searchEndpoint,
    mvuVarsPosition,
    reflectPrompt,
    presetTailPrompt,
    presetTailRole,
    reflectAdvicePrompt,
    reflectAdviceRole,
    taskCodingBundleEnabled,
    literaryBundleEnabled,
    taskLiteraryBundleEnabled,
    literaryStylePreset,
    literaryRecommendPreset,
    taskDefaultConnectionId,
    promptInject,
    agentFlowLibrary,
    loadSettings,
    saveSettings,
    queueSettingsSave,
    loadPromptInject,
    savePromptInjectConfig,
    loadAgentFlow,
    saveAgentFlowConfig,
    selectAgentFlow,
    deleteAgentFlow,
    importAgentFlows,
  };
});
