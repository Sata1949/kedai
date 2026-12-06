// 界面偏好 store:各弹窗/面板开关、启动动画、安全 HTML 渲染开关(按角色卡记忆 + 全局默认)。
// 从 store.ts 按领域拆分。跨 store 依赖(M5 断环后)均为叶子模块:
//   - currentCharacterId 读回调桥(storeBridge.ts,owner 为 character store);
//   - 保存全局 render_html 走回调桥(storeBridge.ts,由 genSettings 注册队列保存);
//   - 反向注册两个 sink(renderHtml 默认值通知 / task 用的界面偏好能力)。
// 本 store 不顶层 import 任何其他 store,成为依赖图的汇点。
import { defineStore } from 'pinia';
import { computed, ref, watch } from 'vue';
import { LocalRenderHtmlPreferenceStore } from '../renderHtmlPreference';
import type { SettingsNavRequest, SettingsSectionKey, TutorialPanelKey } from '../onboarding';
import {
  readDefaultTaskTranscriptMode,
  writeDefaultTaskTranscriptMode,
} from '../utils/taskTranscriptPreference';
import type { TranscriptMode } from '../utils/taskTranscript';
import {
  currentCharacterIdValue,
  queueSettingsSave,
  registerRenderHtmlDefaultSink,
  registerUiPrefsSink,
} from './storeBridge';

/**
 * 双库分叉提示里的单条「另一套库」(DB-7)。
 *
 * 结构上与 `api/diagnostics.ts` 的 `SplitDataDir` 同形,但**刻意各自声明**:
 * 展示层(components, L3)只依赖 store(L2)手里的视图模型,不反向依赖 api 层的
 * 线格式类型;将来端点形状演进时,适配只发生在 `setSplitDataDirs` 这一处。
 */
export interface SplitDataDirItem {
  /** 另一套库的绝对路径(给用户定位用) */
  path: string;
  /** 判定依据的中文说明,如「settings.json + 数据库」 */
  evidence: string;
}

/** store 内的分叉提示载荷:当前目录 + 其它库(字段名用 camelCase 与前端惯例一致) */
export interface SplitDataDirsNotice {
  dataDir: string;
  others: SplitDataDirItem[];
}

export const useUiPrefsStore = defineStore('app.uiPrefs', () => {  // ===== 弹窗/面板开关 =====
  // 弹窗开关(settingsOpen…chatRecordsOpen)与 web/src/modals.ts 的 MODALS 注册表一一对应:
  // 逐个声明的目的是保住 store.xxxOpen 的布尔类型与模板绑定;一致性由
  // web/src/modals.test.ts 元测试锁定(解析契约:弹窗开关均为 ref(false) 的具名声明)。
  const settingsOpen = ref(false);
  /** 提示词顺序管理面板开关 */
  const promptsOpen = ref(false);
  /** 右侧 Agent 面板开关(默认收起;唯一可见性来源,不再由生成状态强行覆盖) */
  const agentPanelOpen = ref(false);
  /**
   * Agent 面板「本会话内不再自动展开」抑制标记(仅内存态,不持久化)。
   * 用户主动收起后置位:本轮会话内生成不再自动弹出面板,尊重用户选择;
   * 新建/切换会话时复位,恢复「生成开始时自动展开一次」的便利。
   */
  const agentPanelAutoSuppressed = ref(false);
  /**
   * 左侧功能区抽屉开关(仅移动端有效:窄屏下 Sidebar 由常驻栏改为覆盖式抽屉)。
   * 桌面端恒为 false 且不影响布局——CSS 只在 max-width 断点内响应 .open 类。
   */
  const sidebarOpen = ref(false);
  /** 由任务空态等入口打开左侧抽屉(唯一状态变更入口;组件不直写 sidebarOpen)。 */
  function openSidebar(): void {
    sidebarOpen.value = true;
  }
  /** 移动端选定角色/任务后收起左侧抽屉(组件不直写 sidebarOpen)。 */
  function closeSidebar(): void {
    sidebarOpen.value = false;
  }
  /** 切换悬浮音频播放器面板(组件不直写 audioOpen)。 */
  function toggleAudio(): void {
    audioOpen.value = !audioOpen.value;
  }
  /** 打开任务执行者管理弹窗(组件不直写 taskExecutorsOpen)。 */
  function openTaskExecutors(): void {
    taskExecutorsOpen.value = true;
  }
  const worldBooksOpen = ref(false);
  const quickRepliesOpen = ref(false);
  const audioOpen = ref(false);
  /** 附件管理弹窗开关(IMPHUB 步骤 D) */
  const assetsOpen = ref(false);
  /** 综合导入 / 导出弹窗开关(IMPHUB 步骤 C) */
  const importBundleOpen = ref(false);
  const contractsOpen = ref(false);
  const scriptsOpen = ref(false);
  const macrosOpen = ref(false);
  const eventsOpen = ref(false);
  const optimizeOpen = ref(false);
  /** 记忆库弹窗开关(跨会话记忆检索/置顶/清理;侧边栏一级入口) */
  const memoryOpen = ref(false);
  /** 仓库索引面板开关(只读展示 .kedai-index 生成的代码索引) */
  const repoIndexOpen = ref(false);
  /** 聊天记录面板开关 */
  const chatRecordsOpen = ref(false);
  /** 任务执行者管理面板开关(执行者库 CRUD;任务创建下拉旁的「管理」入口打开) */
  const taskExecutorsOpen = ref(false);
  /**
   * 新手教程弹窗开关(首启引导;启动后由 App.vue 判定是否打开,关于页可重开)。
   * 教程关闭即写「已完成」标记(见 onboarding.ts),故本开关不需要持久化。
   */
  const onboardingOpen = ref(false);
  /**
   * 退出确认弹窗开关。打开时机:桌面壳下发 kedai://close-requested(用户点了窗口关闭),
   * 或 Android 返回键已无弹窗/抽屉可退。确认后发 kedai://exit-app 退出,
   * 取消则发 kedai://close-cancelled 让壳复位二次关闭兜底标记。
   */
  const exitConfirmOpen = ref(false);

  /**
   * 全部模态开关的汇总(不含悬浮音频面板——它不覆盖阅读区)。
   * App 级环境层据此暂停:模态/抽屉打开后背景冻结,避免 30fps 动画画布
   * 在遮罩下继续逐帧绘制与合成。
   */
  const modalFlags = [
    settingsOpen,
    promptsOpen,
    worldBooksOpen,
    quickRepliesOpen,
    assetsOpen,
    importBundleOpen,
    contractsOpen,
    scriptsOpen,
    macrosOpen,
    eventsOpen,
    optimizeOpen,
    memoryOpen,
    repoIndexOpen,
    chatRecordsOpen,
    taskExecutorsOpen,
    onboardingOpen,
    exitConfirmOpen,
  ];
  const overlayOpen = computed(
    () => modalFlags.some((flag) => flag.value) || sidebarOpen.value || agentPanelOpen.value,
  );

  /** 启动动画是否完成 */
  const splashDone = ref(false);
  /** 弹窗懒加载失败提示(defineAsyncComponent onError 写入;flag 为重试所需的面板开关键) */
  const modalLoadError = ref<{ name: string; flag: string } | null>(null);
  /** 启动/切换时的数据加载失败提示(角色/会话/历史加载 catch 写入;下次加载成功时清除) */
  const dataLoadError = ref<string | null>(null);
  /**
   * 全局未捕获异常提示(计划批次 5.1;写入方为 main.ts 注册的 globalErrorHandlers)。
   * 与 dataLoadError 分开的原因:后者的横幅挂着一个「重试 = 重载角色列表」按钮,
   * 而未捕获异常没有对应的重试动作——混用会让用户点到一个与错误无关的重试。
   * 仅内存态:下次异常覆盖、用户关闭即清除,不持久化。
   */
  const globalError = ref<string | null>(null);
  /**
   * 双库分叉提示(DB-7):启动期检测到「另一套数据目录也有用户数据」时的横幅内容
   * (`null` = 无提示)。
   *
   * 与上面两个错误条分开的理由是**语义不同**:dataLoadError/globalError 是故障,
   * 分叉不是——当前这套库是好的,只是另外还有一套也在被用,用户可能在那边写过东西。
   * 故它可关闭且不重试(没有「重试」可言,只能由用户决定用哪一套),关掉即置 null。
   * 仅内存态:下次启动重新检测,不持久化(持久化会让用户永远看不到第二次提示,
   * 而分叉状态可能变化)。
   */
  const splitDataDirs = ref<SplitDataDirsNotice | null>(null);
  /** 记录双库分叉检测结果(接收方 App.vue 启动时写入;`others` 为空时不设置) */
  function setSplitDataDirs(report: { data_dir: string; others: SplitDataDirItem[] } | null): void {
    splitDataDirs.value =
      report && report.others.length > 0
        ? { dataDir: report.data_dir, others: report.others }
        : null;
  }
  /** 关闭双库分叉提示(用户已确认;本会话不再显示,下次启动重新检测) */
  function dismissSplitDataDirs(): void {
    splitDataDirs.value = null;
  }

  // ===== 设置分区定位请求(新手教程「带我去设置」) =====
  /**
   * 「打开综合设置并落到某个二级项」的请求(`null` = 无请求)。
   *
   * 为什么用「状态 + watch」而不是让教程直接改 SettingsHub 内部的分区 ref:
   * 分区状态(activeDomain/activeSection)是 SettingsHub 的私有 ref,跨组件戳它等于把
   * 弹窗内部结构变成隐式契约;这里沿用仓库既有的「从别处触发另一处行为」惯例
   * (characterUploadRequested 计数器 → 接收方 watch),接收方自己认领并落到自己的状态。
   *
   * `request` 是判别联合(TUTSYNC OB-9):section 型切右侧内容区,panel 型执行 action 项
   * (打开独立面板并关掉 Hub)——IMPHUB 后的「综合导入 / 导出」「附件管理」只有 action 形态,
   * 只支持 section 的旧载荷讲不了它们。
   *
   * `nonce` 递增:连续两次请求同一目标也要各触发一次(值相同不会让 watch 跳过)。
   */
  const settingsNav = ref<{ request: SettingsNavRequest; nonce: number } | null>(null);
  let settingsNavNonce = 0;

  /** 打开综合设置并定位到指定分区(教程/引导用;目标分区不存在时接收方保持原分区) */
  function openSettingsAt(section: SettingsSectionKey): void {
    settingsNavNonce += 1;
    settingsNav.value = { request: { kind: 'section', section }, nonce: settingsNavNonce };
    settingsOpen.value = true;
  }

  /**
   * 打开综合设置并执行某个 action 型二级项(教程用)。
   * 接收方找不到同名 action 时**什么都不做、不报错**——指路失败不该把设置弹窗弄成异常态。
   */
  function openSettingsPanel(panel: TutorialPanelKey): void {
    settingsNavNonce += 1;
    settingsNav.value = { request: { kind: 'panel', panel }, nonce: settingsNavNonce };
    settingsOpen.value = true;
  }

  /**
   * 消费掉定位请求(接收方 SettingsHub 应用后调用)。
   *
   * 必须消费而不是留着:设置弹窗是 v-if + 懒加载,首次「带我去设置」时**请求先于挂载**,
   * 接收方靠挂载时的 immediate 认领才定位得到;若不清空,用户日后手动打开综合设置会被
   * 上一次的请求带着跳分区。
   */
  function clearSettingsNav(): void {
    settingsNav.value = null;
  }

  // ===== 合并面板内部分区记忆(原为批次 3 L3 独立「调用情况」面板开关;面板合并后改作 tab 记忆) =====
  // localStorage 键保持不变(kedai.call-trace-open.v1),旧偏好平滑迁移:
  // 之前开着调用面板的用户,升级后打开合并面板落在「调用情况」tab。
  const CALL_TRACE_KEY = 'kedai.call-trace-open.v1';
  /** Agent 合并面板内部分区:true = 打开面板时落在「调用情况」tab;false = 「Agent 状态」tab */
  const callTraceOpen = ref<boolean>(readStoredCallTrace());
  function readStoredCallTrace(): boolean {
    try {
      return localStorage.getItem(CALL_TRACE_KEY) === '1';
    } catch {
      return false;
    }
  }
  watch(callTraceOpen, (v) => {
    try {
      localStorage.setItem(CALL_TRACE_KEY, v ? '1' : '0');
    } catch {
      /* 忽略 */
    }
  });

  // ===== 任务模式「成果汇总」卡显示开关(实跑问题 1) =====
  // 逐轮对话记录区成为任务产出的权威视图后,单一「成果汇总」卡默认关闭(避免与
  // 各轮气泡重复);需要一眼看合并成果的用户可手动打开,选择持久化到 localStorage。
  const TASK_RESULT_SUMMARY_KEY = 'kedai.task-result-summary.v1';
  const taskResultSummaryOpen = ref<boolean>(readStoredTaskResultSummary());
  function readStoredTaskResultSummary(): boolean {
    try {
      return localStorage.getItem(TASK_RESULT_SUMMARY_KEY) === '1';
    } catch {
      return false;
    }
  }
  watch(taskResultSummaryOpen, (v) => {
    try {
      localStorage.setItem(TASK_RESULT_SUMMARY_KEY, v ? '1' : '0');
    } catch {
      /* 忽略 */
    }
  });

  // ===== 任务执行过程显示的默认档位(TMSHOW-3) =====
  // 这是**默认档**;任务详情顶栏写的是单任务覆盖(键 kedai.task-transcript-mode.v1.<taskId>,
  // 见 utils/taskTranscriptPreference.ts),未覆盖的任务跟随这里。
  // 刻意不入 settings.json:纯 UI 偏好,进设置链要改后端五处 + 取值域登记 + 双模式继承规则。
  const taskTranscriptMode = ref<TranscriptMode>(readStoredTaskTranscriptMode());
  function readStoredTaskTranscriptMode(): TranscriptMode {
    return readDefaultTaskTranscriptMode(localStorage);
  }
  watch(taskTranscriptMode, (v) => {
    writeDefaultTaskTranscriptMode(localStorage, v);
  });
  /**
   * 设置默认档位(设置页入口)。
   *
   * 白名单校验放在存储层(`readDefault...`/`isTranscriptMode`)而不是这里:
   * 非法值只可能来自外部写入的脏 localStorage,而这条链上唯一的写入方是本函数,
   * 参数类型已经是 `TranscriptMode`——重复校验只会让两处白名单慢慢漂开。
   */
  function setDefaultTaskTranscriptMode(next: TranscriptMode): void {
    taskTranscriptMode.value = next;
  }

  // ===== 安全 HTML 渲染开关 =====
  /**
   * 消息 HTML 渲染开关(只控制安全 HTML,与 JavaScript 授权独立)。
   * 按角色卡记忆:每张卡在 localStorage 记录各自的开关,无记忆时回退全局默认
   * (settings.json 的 render_html)。当前 ref 恒为「当前角色卡的生效值」。
   */
  const renderHtml = ref(false);
  /** 全局默认 HTML 渲染开关(设置面板;无角色卡记忆时生效) */
  const defaultRenderHtml = ref(false);
  /** 每张角色卡的 HTML 渲染开关记忆(characterId -> boolean) */
  const renderHtmlPreferenceStore = new LocalRenderHtmlPreferenceStore(localStorage);
  const renderHtmlOverrides = ref<Record<string, boolean>>(renderHtmlPreferenceStore.read());

  /**
   * 按当前角色卡同步 HTML 渲染开关生效值:有角色卡记忆用记忆,否则用全局默认。
   * 程序性赋值走 restoring 闩锁,不触发持久化写入(避免为默认值凭空生成记忆)。
   */
  function syncRenderHtmlToCurrent(): void {
    const cid = currentCharacterIdValue();
    const v = cid && cid in renderHtmlOverrides.value
      ? renderHtmlOverrides.value[cid]
      : defaultRenderHtml.value;
    if (renderHtml.value === v) return;
    if (renderHtmlSaveTimer) {
      clearTimeout(renderHtmlSaveTimer);
      renderHtmlSaveTimer = null;
    }
    restoringRenderHtml = true;
    renderHtml.value = v;  }

  /**
   * 程序性设置 HTML 渲染开关(引导条一键开启 / 顶栏与设置面板切换共用)。
   * 与 syncRenderHtmlToCurrent 的区别:后者是「按当前角色卡回读持久化值」,
   * 本函数是「用户显式改值」——赋值后由下方 watch 节流持久化(有卡写卡记忆,
   * 无卡写全局默认)。统一入口避免组件直接赋值绕过持久化闩锁与失败回滚。
   */
  function setRenderHtml(v: boolean): void {
    renderHtml.value = v;
  }

  /** 切换 HTML 渲染开关(等价于 setRenderHtml(!renderHtml)) */
  function toggleRenderHtml(): void {
    renderHtml.value = !renderHtml.value;
  }

  /** 删除角色卡时清理其 HTML 渲染开关记忆(随卡删除,不留孤儿数据) */
  function removeRenderHtmlOverride(characterId: string): void {
    if (!(characterId in renderHtmlOverrides.value)) return;
    const next = { ...renderHtmlOverrides.value };
    delete next[characterId];
    renderHtmlOverrides.value = next;
    renderHtmlPreferenceStore.write(next);
  }

  // renderHtml 变更时自动持久化(节流:300ms 内不重复保存)。
  // 有当前角色卡 → 写入该卡的 localStorage 记忆(不碰全局设置);
  // 无角色卡 → 写入全局默认(settings.json render_html)。
  let renderHtmlSaveTimer: ReturnType<typeof setTimeout> | null = null;
  let confirmedRenderHtml = renderHtml.value;
  let restoringRenderHtml = false;
  watch(renderHtml, (v) => {
    if (restoringRenderHtml) {
      restoringRenderHtml = false;
      return;
    }
    if (renderHtmlSaveTimer) clearTimeout(renderHtmlSaveTimer);
    renderHtmlSaveTimer = setTimeout(() => {
      const cid = currentCharacterIdValue();
      if (cid) {
        // 按角色卡记忆:仅写 localStorage,不改全局默认
        const next = { ...renderHtmlOverrides.value, [cid]: v };
        renderHtmlOverrides.value = next;
        renderHtmlPreferenceStore.write(next);
        confirmedRenderHtml = v;
      } else {
        void queueSettingsSave({ render_html: v })
          .then(() => { confirmedRenderHtml = v; })
          .catch((error) => {
            console.error('HTML 渲染设置保存失败', error);
            restoringRenderHtml = true;
            renderHtml.value = confirmedRenderHtml;
          });
      }
    }, 300);
  });

  // 注册给回调桥(M5 断环):genSettings 读到新的全局 render_html 默认值后通知这里。
  // 顺序与原实现一致:先写 defaultRenderHtml,再由 syncRenderHtmlToCurrent 按
  // 角色卡记忆重算生效值(有卡记忆优先,无卡才跟随全局默认)。
  registerRenderHtmlDefaultSink((v) => {
    defaultRenderHtml.value = v;
    syncRenderHtmlToCurrent();
  });

  // 注册给回调桥(M5 断环):task store 需要的界面操作,经桥调用免去
  // task → uiPrefs 的顶层 import。
  registerUiPrefsSink({
    collapseAgentPanel,
    hideAgentPanel,
    autoOpenAgentPanel,
    resetAgentPanelAutoSuppress,
    isCallTraceOpen: () => callTraceOpen.value,
  });

  // ===== Agent 面板开合动作 =====
  // 语义分层:一次性的自动展开(生成开始时)与用户显式开合分开,避免「生成中
  // 面板被强行撑开、关闭按钮无效」的锁死体验(详见 AgentPanel.showPanel 与
  // chat.startStream 的调用点)。
  /** 用户显式展开:清除自动展开抑制(下一次生成仍可自动展开) */
  function openAgentPanel(): void {
    agentPanelOpen.value = true;
    agentPanelAutoSuppressed.value = false;
  }
  /** 用户显式收起:记下抑制标记,本会话内生成不再自动展开 */
  function collapseAgentPanel(): void {
    agentPanelOpen.value = false;
    agentPanelAutoSuppressed.value = true;
  }
  /** 程序性收起(切换模式/移动端遮罩退让):只关闭面板,不置位用户主动抑制标记 */
  function hideAgentPanel(): void {
    agentPanelOpen.value = false;
  }
  /** 切换开合(桌面右缘竖条 / 顶栏开关 / 底部导航共用) */
  function toggleAgentPanel(): void {
    if (agentPanelOpen.value) collapseAgentPanel();
    else openAgentPanel();
  }
  /** 生成/任务开始时的自动展开:用户已收起过则不再打扰 */
  function autoOpenAgentPanel(): void {
    if (agentPanelAutoSuppressed.value) return;
    agentPanelOpen.value = true;
  }
  /** 复位自动展开抑制(新建/切换会话时调用,语义为「本会话内不再自动弹」) */
  function resetAgentPanelAutoSuppress(): void {
    agentPanelAutoSuppressed.value = false;
  }

  // ===== 角色库置顶与排序偏好(Phase 3) =====
  type CharacterSortMode = 'default' | 'name' | 'recent';
  const PINNED_CHARS_KEY = 'kedai.pinnedCharacters';
  const CHAR_SORT_KEY = 'kedai.characterSort';

  function readPinnedCharacters(): string[] {
    try {
      const raw = localStorage.getItem(PINNED_CHARS_KEY);
      if (!raw) return [];
      const parsed = JSON.parse(raw);
      return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === 'string') : [];
    } catch {
      return [];
    }
  }

  function readCharacterSortMode(): CharacterSortMode {
    try {
      const raw = localStorage.getItem(CHAR_SORT_KEY);
      if (raw === 'name' || raw === 'recent' || raw === 'default') return raw;
    } catch {
      // 忽略存储不可用
    }
    return 'default';
  }

  const pinnedCharacterIds = ref<string[]>(readPinnedCharacters());
  const characterSortMode = ref<CharacterSortMode>(readCharacterSortMode());

  function persistPinnedCharacters(ids: string[]): void {
    try {
      localStorage.setItem(PINNED_CHARS_KEY, JSON.stringify(ids));
    } catch {
      // 忽略存储配额错误
    }
  }

  function togglePinCharacter(characterId: string): void {
    if (!characterId) return;
    const exists = pinnedCharacterIds.value.includes(characterId);
    const next = exists
      ? pinnedCharacterIds.value.filter((id) => id !== characterId)
      : [characterId, ...pinnedCharacterIds.value];
    pinnedCharacterIds.value = next;
    persistPinnedCharacters(next);
  }

  function removePinnedCharacter(characterId: string): void {
    if (!pinnedCharacterIds.value.includes(characterId)) return;
    const next = pinnedCharacterIds.value.filter((id) => id !== characterId);
    pinnedCharacterIds.value = next;
    persistPinnedCharacters(next);
  }

  function setCharacterSortMode(mode: CharacterSortMode): void {
    characterSortMode.value = mode;
    try {
      localStorage.setItem(CHAR_SORT_KEY, mode);
    } catch {
      // 忽略存储不可用
    }
  }

  return {
    settingsOpen,
    promptsOpen,
    agentPanelOpen,
    agentPanelAutoSuppressed,
    openAgentPanel,
    collapseAgentPanel,
    hideAgentPanel,
    toggleAgentPanel,
    autoOpenAgentPanel,
    resetAgentPanelAutoSuppress,
    sidebarOpen,
    openSidebar,
    closeSidebar,
    toggleAudio,
    openTaskExecutors,
    worldBooksOpen,
    quickRepliesOpen,
    audioOpen,
    assetsOpen,
    importBundleOpen,
    contractsOpen,
    scriptsOpen,
    macrosOpen,
    eventsOpen,
    optimizeOpen,
    memoryOpen,
    repoIndexOpen,
    chatRecordsOpen,
    taskExecutorsOpen,
    onboardingOpen,
    exitConfirmOpen,
    overlayOpen,
    splashDone,
    modalLoadError,
    dataLoadError,
    globalError,
    splitDataDirs,
    setSplitDataDirs,
    dismissSplitDataDirs,
    settingsNav,
    openSettingsAt,
    openSettingsPanel,
    clearSettingsNav,
    callTraceOpen,
    taskResultSummaryOpen,
    taskTranscriptMode,
    setDefaultTaskTranscriptMode,
    renderHtml,
    defaultRenderHtml,
    renderHtmlOverrides,
    syncRenderHtmlToCurrent,
    setRenderHtml,
    toggleRenderHtml,
    removeRenderHtmlOverride,
    pinnedCharacterIds,
    characterSortMode,
    togglePinCharacter,
    removePinnedCharacter,
    setCharacterSortMode,
  };
});
