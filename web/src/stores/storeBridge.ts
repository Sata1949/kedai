// stores/storeBridge.ts — store 间依赖的**类型化注册桥**(断环机制)。
//
// 代际: L2(中层·干 / Orchestration)。
// 为什么存在: 前端 store 曾构成一个强连通分量(character/chat/genSettings/uiPrefs/task
//   互相可达),顶层 import 成环会让初始化顺序变成隐式契约、且无法单独替换任一 store。
//   `tools/check-arch.mjs` 规则 A 对此**硬 FAIL**。
// 机制: 被依赖方在 setup 期**注册回调**,依赖方在 action 运行期取值——依赖方向强制
//   单向指向叶子模块,环被拆解。`KNOWN_CYCLES` 因此为空数组,规则 A 实测 0 环。
// 纪律: 新增跨 store 调用必须走本桥(owner 必填 + 显式降级 + 配对测试),不得直接 import。
import type * as api from '../api';
import { removeTaskTranscriptOverride } from '../utils/taskTranscriptPreference';

// ---------- 桥的通用结构 ----------

/** 类型化回调桥:一个注册口 + 一个取用口。 */
export interface StoreBridge<T> {
  /**
   * 注册实现。owner 必填(如 'character' / 'genSettings'):
   * 同一 owner 重复注册 = 幂等覆盖;不同 owner 覆盖 = 桥的 owner 约定被打破,
   * 打印警告便于定位误注册(仍以最后一次注册为准)。
   */
  register(owner: string, fn: T): void;
  /** 取用实现;未注册时返回构造时声明的显式降级实现。 */
  get(): T;
}

/** 造一条桥。name 仅用于诊断日志;fallback 是未注册时的显式降级行为。 */
function createBridge<T>(name: string, fallback: T): StoreBridge<T> {
  let impl: T | null = null;
  let owner: string | null = null;
  return {
    register(nextOwner: string, fn: T): void {
      if (owner !== null && owner !== nextOwner) {
        console.warn(`[kedai] storeBridge「${name}」被不同 owner 重复注册:${owner} → ${nextOwner}(后者生效)`);
      }
      impl = fn;
      owner = nextOwner;
    },
    get(): T {
      return impl ?? fallback;
    },
  };
}

// ---------- 六条桥的定义 ----------

/** 读当前选中角色 id。 */
export type CharacterIdProvider = () => string | null;

/** 队列化保存运行期设置(genSettings.queueSettingsSave)。 */
export type SettingsSaver = (patch: api.RuntimeSettingsPatch) => Promise<void>;

/** 重新加载运行期设置(genSettings.loadSettings)。 */
export type SettingsLoader = () => Promise<void>;

/**
 * 「全局 render_html 默认值已变更」的通知口。
 * 由 uiPrefs 注册:收到后写 defaultRenderHtml 并按角色卡记忆重算生效值。
 */
export type RenderHtmlDefaultSink = (renderHtmlDefault: boolean) => void;

/** 聊天侧 SSE 事件上报口(chat.onSseEvent):任务事件原样透传事件监控面板。 */
export type ChatEventSink = (ev: api.SseEvent) => void;

/**
 * uiPrefs 侧能力(task store 需要的三个界面操作)。
 * 以整体注册而非三组函数,便于 uiPrefs 一处声明、语义集中。
 */
export type UiPrefsSink = {
  /** 用户显式收起 Agent 面板(记抑制标记) */
  collapseAgentPanel: () => void;
  /** 程序性收起 Agent 面板(切换模式等退让动作,不置抑制标记) */
  hideAgentPanel: () => void;
  /** 新建/切换任务时自动展开 Agent 面板(受用户抑制标记约束) */
  autoOpenAgentPanel: () => void;
  /** 复位自动展开抑制(切换任务时恢复自动展开语义) */
  resetAgentPanelAutoSuppress: () => void;
  /** 调用追踪面板是否展开(决定 llm_call 事件是否触发重拉) */
  isCallTraceOpen: () => boolean;
};

/**
 * 任务附件侧的缓存失效口(ATTFIX-12,2026-11-04)。
 *
 * 为什么需要:`useTaskAttachments` 的清单缓存在模块级单例里,任务被删除后不会自动
 * 离开。留着的后果是孤儿数据长期驻留(每个任务一份清单,进程生命周期内不复用 id 时
 * 永不命中但也永不释放)。`forgetTask` 一直存在却**零调用**,本批把它接上。
 *
 * 为什么走桥而不是直接在 store 里 import composable:`stores/task.ts` 已经在文件
 * 大小基线里只降不升,且 store 依赖 composable 会破坏既有单向分层(composable 是
 * 消费 store 的那一侧)。桥的形态与 `uiPrefs` 同款:composable 注册,store 调用。
 */
export type TaskAttachmentSink = {
  /** 丢弃某任务的附件清单缓存 */
  forgetTask: (taskId: string) => void;
};

/**
 * 六条桥(owner 与降级行为集中登记;业务调用点走下方具名包装,owner 已固定)。
 *
 * 降级语义一览(未注册时 get() 的行为):
 *   - characterId → () => null(等同「未选角色」);
 *   - settingsSaver → reject(调用方本就有 catch,走既有「保存失败回滚」分支,
 *     与网络失败同路径,不会静默丢数据);
 *   - settingsLoader → no-op;
 *   - renderHtmlDefault → no-op(仅影响该展示值);
 *   - chatEvent → no-op;
 *   - uiPrefs → 安全空实现(不崩、不误展开面板,isCallTraceOpen 恒 false);
 *   - taskAttachment → no-op(只是少释放几份内存,不影响任何可见行为)。
 */
export const storeBridges = {
  /** 读当前角色 id(owner:character store;读取方:chat / uiPrefs) */
  characterId: createBridge<CharacterIdProvider>('characterId', () => null),
  /** 设置保存(owner:genSettings;调用方:uiPrefs / task) */
  settingsSaver: createBridge<SettingsSaver>('settingsSaver', () =>
    Promise.reject(new Error('设置服务尚未就绪(genSettings store 未初始化),已跳过保存')),
  ),
  /** 设置重载(owner:genSettings;调用方:task 切换顶层模式后) */
  settingsLoader: createBridge<SettingsLoader>('settingsLoader', async () => {}),
  /** 全局 render_html 默认值通知(owner:uiPrefs;通知方:genSettings) */
  renderHtmlDefault: createBridge<RenderHtmlDefaultSink>('renderHtmlDefault', () => {}),
  /** 聊天事件上报(owner:chat;调用方:task 的 SSE 分发) */
  chatEvent: createBridge<ChatEventSink>('chatEvent', () => {}),
  /** 界面偏好能力(owner:uiPrefs;调用方:task) */
  uiPrefs: createBridge<UiPrefsSink>('uiPrefs', {
    collapseAgentPanel: () => {},
    hideAgentPanel: () => {},
    autoOpenAgentPanel: () => {},
    resetAgentPanelAutoSuppress: () => {},
    isCallTraceOpen: () => false,
  }),
  /** 任务附件缓存失效(owner:useTaskAttachments;调用方:task 删除任务时) */
  taskAttachment: createBridge<TaskAttachmentSink>('taskAttachment', {
    forgetTask: () => {},
  }),
} as const;

// ---------- 具名包装(向后兼容:调用点名字与签名不变,owner 在此固定) ----------

/** 由 character store 在 setup 阶段注册(传入读自己 currentCharacterId 的闭包)。 */
export function registerCharacterIdProvider(fn: CharacterIdProvider): void {
  storeBridges.characterId.register('character', fn);
}

/** 当前选中角色 id;未注册(character store 未初始化)时为 null(等同「未选角色」)。 */
export function currentCharacterIdValue(): string | null {
  return storeBridges.characterId.get()();
}

/** 由 genSettings store 在 setup 阶段注册(同一 owner 重复注册为幂等覆盖)。 */
export function registerSettingsSaver(fn: SettingsSaver): void {
  storeBridges.settingsSaver.register('genSettings', fn);
}

/**
 * 队列化保存设置(uiPrefs 持久化 render_html 默认值用)。
 * 未注册(genSettings 从未被实例化)时返回 reject —— 调用方本就有 catch,
 * 走既有的「保存失败回滚」分支,与网络失败同路径,不会静默丢数据。
 */
export function queueSettingsSave(patch: api.RuntimeSettingsPatch): Promise<void> {
  return storeBridges.settingsSaver.get()(patch);
}

/** 由 genSettings store 在 setup 阶段注册。 */
export function registerSettingsLoader(fn: SettingsLoader): void {
  storeBridges.settingsLoader.register('genSettings', fn);
}

/** 重新加载设置(切换顶层模式后按新模式覆盖层刷新)。未注册时静默跳过。 */
export function reloadSettings(): void {
  void storeBridges.settingsLoader.get()();
}

/** 由 uiPrefs store 在 setup 阶段注册。 */
export function registerRenderHtmlDefaultSink(fn: RenderHtmlDefaultSink): void {
  storeBridges.renderHtmlDefault.register('uiPrefs', fn);
}

/** 通知全局 render_html 默认值变更。未注册时静默跳过(仅影响该展示值)。 */
export function notifyRenderHtmlDefault(renderHtmlDefault: boolean): void {
  storeBridges.renderHtmlDefault.get()(renderHtmlDefault);
}

/** 由 chat store 在 setup 阶段注册。 */
export function registerChatEventSink(fn: ChatEventSink): void {
  storeBridges.chatEvent.register('chat', fn);
}

/** 上报聊天侧 SSE 事件。未注册时静默跳过。 */
export function reportChatEvent(ev: api.SseEvent): void {
  storeBridges.chatEvent.get()(ev);
}

/** 由 uiPrefs store 在 setup 阶段注册。 */
export function registerUiPrefsSink(fn: UiPrefsSink): void {
  storeBridges.uiPrefs.register('uiPrefs', fn);
}

/** 取 uiPrefs 能力;未注册时返回安全的空实现(不崩、不误展开面板)。 */
export function uiPrefsBridge(): UiPrefsSink {
  return storeBridges.uiPrefs.get();
}

/** 由 `useTaskAttachments` 在模块加载期注册(见该文件末尾)。 */
export function registerTaskAttachmentSink(fn: TaskAttachmentSink): void {
  storeBridges.taskAttachment.register('useTaskAttachments', fn);
}

/** 通知某任务的附件缓存失效。未注册时静默跳过(只是少释放一点内存)。 */
export function forgetTaskAttachments(taskId: string): void {
  storeBridges.taskAttachment.get().forgetTask(taskId);
}

/**
 * 任务已不存在时清掉它的全部任务级缓存(ATTFIX-12,2026-11-04)。
 *
 * 收在这里而不是 `stores/task.ts` 里:那个文件卡在「超千行只降不升」的 ratchet 上,
 * 而这段逻辑只是三行 `delete` 的组合、没有任何 store 内部耦合——除了两个 Map,
 * 由调用方传进来。`deleted`(SSE)与 `deleteTask`(本地动作)两处共用同一份。
 *
 * 三处各有理由:事件 seq 断点在行已级联删除后再补拉只会空转(PRODCAP-1);
 * 附件清单缓存在模块级单例里、任务没了就再也不会被读到。
 */
export function forgetTaskCaches(
  taskId: string,
  seqCaches: { last: Map<string, number>; pullAfter: Map<string, number> },
): void {
  seqCaches.last.delete(taskId);
  seqCaches.pullAfter.delete(taskId);
  forgetTaskAttachments(taskId);
  // TMSHOW-L1:任务删除(deleteTask 与 SSE deleted)时一并清理单任务档位覆盖键;
  // 切任务走 resetCurrentTaskState 不经本入口,原任务记忆完好保留。
  if (typeof localStorage !== 'undefined') {
    removeTaskTranscriptOverride(localStorage, taskId);
  }
}
