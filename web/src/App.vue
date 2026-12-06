<script setup lang="ts">
// 根组件:左侧功能区 + 中间消息区 + 右侧 Agent 抽屉 + 启动动画
// 弹窗懒加载(前端性能优化):模态弹窗组件统一在 web/src/modals.ts 注册表声明,
// 首屏 bundle 不再包含其实现,首次打开对应弹窗时才加载 chunk;
// <Transition name="sv-modal"> 包裹与开合过渡语义不变(由注册表 v-for 派生)。
import { computed, defineAsyncComponent, nextTick, onMounted, onUnmounted, watch } from 'vue';
import { useAppStore } from './store';
import { getDataDirs } from './api/diagnostics';
import { lazyModal } from './asyncModal';
import { lazyMain } from './asyncMain';
import { MODALS, MODAL_FLAGS } from './modals';
import { shouldShowOnboarding } from './onboarding';
import { inTauri } from './platform';
import { useActiveThemeId } from './composables/useActiveTheme';
import { useExternalLinks } from './composables/useExternalLinks';
import { useKeepAlive } from './composables/useKeepAlive';
import { useUserPersona } from './composables/useUserPersona';
import { useTaskToolAuth } from './composables/useTaskToolAuth';
import { showToast } from './composables/useFeedback';
import Sidebar from './components/Sidebar.vue';
import AgentPanel from './components/AgentPanel.vue';
import SplashScreen from './components/SplashScreen.vue';
import SplitDataDirsHint from './components/SplitDataDirsHint.vue';
import FeedbackHost from './components/FeedbackHost.vue';

// 主区两模式(UIVIS-3/UI-C2):此前是静态 import,首屏 bundle 里含着任务台的整块实现;
// 改为按模式懒加载 + 统一的加载骨架,chunk 未到位时主区不再是纯空白。
// 注意:两者仍由 <Transition mode="out-in"> 切换,key 保持不变(切换语义不变)。
const ChatWindow = lazyMain(() => import('./components/ChatWindow.vue'));
const TaskBoard = lazyMain(() => import('./components/TaskBoard.vue'));

// 音频播放器:右下角浮层,非首屏(默认收起为开关按钮),一并懒加载。
// 它是常驻浮层而非模态弹窗,故不进 modals.ts 注册表。
const AudioPlayer = lazyModal(() => import('./components/AudioPlayer.vue'), '音频播放器', 'audioOpen');
/** 彩窗主题的整窗环境层:懒加载,默认主题不下载该 chunk。 */
const AmbientField = defineAsyncComponent(() => import('./components/AmbientField.vue'));
/** 老用户升级后的数据位置强制弹窗(新用户由教程第二步选择;教程打开时本组件让位)。 */
const DataLocationGate = defineAsyncComponent(() => import('./components/DataLocationGate.vue'));

const store = useAppStore();
const activeThemeId = useActiveThemeId();
const { pendingCountByTask } = useTaskToolAuth();

/** 移动端底栏「02 任务」角标:运行中、待批准或有待确认工具授权的任务总数 */
const activeTaskBadgeCount = computed(() =>
  store.tasks.filter(
    (t) =>
      t.status === 'running' ||
      t.status === 'planning' ||
      t.status === 'planned' ||
      (pendingCountByTask.value[t.id] ?? 0) > 0,
  ).length,
);

/** 任务执行态(planning/running):环境层与任务执行抢帧时暂停。 */
const taskExecuting = computed(() => {
  const status = store.currentTask?.task.status;
  return status === 'planning' || status === 'running';
});
/** 移动端底栏「03 追踪」活性绿点:聊天生成中或任务执行中 */
const traceActive = computed(() => store.generating || taskExecuting.value);
/**
 * 整窗环境层的暂停条件:
 * - 启动动画期间只画 t=0 静态帧;
 * - 生成/任务执行期间让出主线程;
 * - 任一模态/抽屉打开时冻结背景,避免动画画布在遮罩下继续逐帧绘制/合成。
 */
const ambientPaused = computed(
  () => !store.splashDone || store.generating || taskExecuting.value || store.overlayOpen,
);
const ambientVariant = computed<'paper' | 'draft'>(() =>
  store.appMode === 'task' ? 'draft' : 'paper',
);
const ambientIntensity = computed(() => {
  if (store.appMode === 'task') return store.currentTask ? 0.14 : 0.8;
  return store.messages.length ? 0.22 : 0.85;
});

/** 壳事件监听的注销句柄(listen 返回的 unlisten;未注册成功时为 null) */
let unlistenCloseRequested: (() => void) | null = null;

/** 动态 flag 访问的统一收口:ModalDecl.flag 是运行期字符串,无法静态索引 store,
 *  故只在此处做一次类型放宽(而非每个使用点各自断言);合法 flag 集合由
 *  web/src/modals.ts 单点定义,并由 web/src/modals.test.ts 元测试锁定。 */
const storeFlags = store as unknown as Record<string, boolean | undefined>;

/** 按 flag 名读弹窗开关(渲染与返回键共用同一来源)。 */
function isModalOpen(flag: string): boolean {
  return storeFlags[flag] === true;
}

/** 窄屏(<768px)判定:抽屉与底部导航仅在窄屏有意义。
 *  用 matchMedia 而非 CSS 之外的 UA 嗅探:桌面端该查询恒为 false,行为与改动前一致。 */
const narrowViewport = typeof window !== 'undefined' && typeof window.matchMedia === 'function'
  ? window.matchMedia('(max-width: 767px)')
  : null;

/** 收起全部移动端抽屉(遮罩点击、切换模式、打开设置时调用)。
 *  Agent 面板走 hideAgentPanel(程序性退让,不置用户主动抑制标记,不锁死后续自动展开)。 */
function closeDrawers(): void {
  store.sidebarOpen = false;
  store.hideAgentPanel();
}

/** 底部导航抽屉互斥开合:开一个时收起另一个,避免两层抽屉叠加。
 *  Agent 抽屉走 toggleAgentPanel(收起时记抑制,生成不会再自动弹);左栏为程序性退让。 */
function toggleDrawer(which: 'sidebar' | 'agent'): void {
  if (which === 'sidebar') {
    const next = !store.sidebarOpen;
    store.hideAgentPanel();
    store.sidebarOpen = next;
  } else {
    store.sidebarOpen = false;
    store.toggleAgentPanel();
  }
}

/** 底部导航切到指定顶层模式(切换后收起抽屉与设置,直达工作区) */
function selectMobileMode(mode: 'roleplay' | 'task'): void {
  closeDrawers();
  if (store.appMode !== mode) store.setAppMode(mode);
}

/** 从底部导航打开综合设置:先收起抽屉,避免抽屉叠在弹窗下 */
function openSettingsFromNav(): void {
  closeDrawers();
  store.settingsOpen = true;
}

/**
 * 请求退出应用(Android 侧:发 kedai://exit-app,壳收到后结束进程)。
 * 桌面侧不使用本函数(桌面退出走壳的窗口关闭流程 + ExitGuard 兜底)。
 */
async function requestExit(): Promise<void> {
  try {
    const { emit } = await import('@tauri-apps/api/event');
    await emit('kedai://exit-app');
  } catch (e) {
    // 事件送不出去时如实告知,而不是留一个点了没反应的退出
    console.warn('[kedai] 退出请求发送失败', e);
    showToast('退出请求发送失败，请手动关闭应用', 'error');
  }
}

/**
 * Android 返回键处理(桌面端不触发)。
 *
 * 曾有的问题:壳的初始 URL 是 about:blank,导航到 http://127.0.0.1:<port>/ 后
 * WebView 历史里有两条记录,系统返回键会退回 about:blank —— 表现为整页白屏且无法恢复。
 *
 * 处理顺序(符合 Android 习惯):
 *   0) **退出确认弹窗已打开 → 直接退出**(2026-09-17 新增:对齐桌面 ExitGuard 的
 *      「再按一次即退出」兜底;此前弹窗开着时再按返回键只是关掉弹窗,想退出必须
 *      重新按两次,且没有任何提示告诉用户「再按一次就能退」);
 *   1) 有其它打开的弹窗 → 关掉最上层的那个(MODAL_FLAGS 按渲染逆序,先关最上层);
 *   2) 有打开的抽屉 → 收起;
 *   3) 都没有 → 弹出退出确认弹窗(与桌面端「关闭窗口」同一个弹窗,两平台语义一致;
 *      此前是直接退出,误触返回键即丢未保存内容)。
 *
 * 注意第 0 步必须在逆序循环**之前**:exitConfirmOpen 本身也在 MODAL_FLAGS 里,
 * 若先进循环就只会关掉弹窗(旧行为)。
 *
 * 注册本监听后,壳不再自行处理返回键(见 AppPlugin 的 hasListener 分支)。
 */
async function handleAndroidBack(): Promise<void> {
  // 0) 退出确认已打开:第二次返回键 = 确认退出(与桌面二次关闭同语义)
  if (store.exitConfirmOpen) {
    void requestExit();
    return;
  }
  // 弹窗 flag 集合单点定义在 web/src/modals.ts;逆序即「后声明者在上层」
  for (let i = MODAL_FLAGS.length - 1; i >= 0; i--) {
    const key = MODAL_FLAGS[i];
    if (storeFlags[key]) {
      storeFlags[key] = false;
      return;
    }
  }
  if (store.sidebarOpen || store.agentPanelOpen) {
    closeDrawers();
    return;
  }
  if (store.audioOpen) {
    store.audioOpen = false;
    return;
  }
  // 无处可退 → 打开退出确认弹窗(与桌面端「关闭窗口」走同一个弹窗,两平台语义一致)。
  // 此前是直接 emit 退出,误触返回键即丢未保存内容,且与桌面需二次确认的行为不一致。
  store.exitConfirmOpen = true;
}

/**
 * 监听壳下发的「用户点了窗口关闭」(仅桌面)。
 *
 * 这是本仓库前端第一处 `listen`(其余原生桥都是「前端 emit → 原生执行」单向):
 * 关闭确认要出前端至上主义样式,而 Tauri 的 window.dialog() 是 Windows MessageBox,
 * 外观不受前端 CSS 影响,故改为「壳 prevent_close + 下发事件 → 前端自绘弹窗」。
 * 必须在 onUnmounted 注销:否则热更新/重挂载会累积监听器,一次关闭弹出多个确认框。
 */
async function registerCloseRequestListener(): Promise<void> {
  if (!inTauri) return;
  try {
    const { listen } = await import('@tauri-apps/api/event');
    unlistenCloseRequested = await listen('kedai://close-requested', () => {
      store.exitConfirmOpen = true;
    });
  } catch (e) {
    // 非桌面平台或 API 不可用时静默忽略:桌面壳另有二次关闭兜底,窗口仍关得掉
    console.debug('[kedai] 关闭确认事件监听未注册', e);
  }
}

/** 注销壳事件监听(存在才注销;未注册成功时为 null) */
function unregisterCloseRequestListener(): void {
  const off = unlistenCloseRequested;
  unlistenCloseRequested = null;
  if (!off) return;
  try {
    off();
  } catch (e) {
    console.warn('[kedai] 关闭确认事件注销失败', e);
  }
}

/** 仅在 Android WebView 内注册返回键监听(桌面端该事件不会触发,注册本身也无副作用) */
async function registerBackButton(): Promise<void> {
  if (!inTauri) return;
  try {
    const { onBackButtonPress } = await import('@tauri-apps/api/app');
    await onBackButtonPress(() => {
      void handleAndroidBack();
    });
  } catch (e) {
    // 非 Android 平台或 API 不可用时静默忽略:返回键走系统默认行为即可
    console.debug('[kedai] 返回键监听未注册(非 Android 或不可用)', e);
  }
}

/** 弹窗懒加载失败后的手动重试:关掉再重开对应面板开关,触发 chunk 重新加载 */
async function retryModalLoad(): Promise<void> {
  const err = store.modalLoadError;
  if (!err) return;
  store.modalLoadError = null;
  storeFlags[err.flag] = false;
  await nextTick();
  storeFlags[err.flag] = true;
}

/** 面板 chunk 加载失败后的兜底恢复:整页刷新重新拉取 index.html(带最新 chunk hash)。
 *  旧页面缓存引用已不存在的旧 chunk 时,「重试」必然继续失败,只有整页刷新能恢复。 */
function reloadPage(): void {
  store.modalLoadError = null;
  if (typeof window !== 'undefined') window.location.reload();
}

/** 数据加载失败后的手动重试:重新拉角色列表(内部会级联恢复会话与历史) */
async function retryDataLoad(): Promise<void> {
  store.dataLoadError = null;
  await store.loadCharacters();
}

/** Tauri(桌面/exe)环境检测:WebView2 中 location.hash 赋值会触发导航事件,
 * 深链接仅服务浏览器场景;桌面端跳过 hash 写入与清理(见 platform.ts)。 */

/** 消息正文/资源卡外链统一交给系统浏览器(Android 走原生桥,桌面走系统 opener)。
 *  内部自行 onMounted 注册 / onUnmounted 注销捕获阶段委托。 */
useExternalLinks();

/** 长任务前台服务保活(仅 Android):生成/任务进行中启停,防止切后台被冻结 */
useKeepAlive();

function shouldOpenSettings(): boolean {
  // 支持 #settings 与 ?settings=1 两种深链接(仅浏览器)
  return (
    window.location.hash === '#settings' ||
    new URLSearchParams(window.location.search).get('settings') === '1'
  );
}

function onHashChange(): void {
  if (shouldOpenSettings()) store.settingsOpen = true;
}

onMounted(() => {
  // 启动加载竞态修复:loadTasks 依赖 loadSettings 按 appMode 写入的运行期设置,
  // 显式串行(loadSettings 完成后再 loadTasks),消除「并行发射后不管」的时序竞争。
  // 其余 4 个 load 保持并行;聚合错误提示:任一失败在 console 汇总(连接失败同时由
  // testConnection 落入 connStatus,UI 已有展示机制,不新增 UI),不阻塞其余加载。
  const parallelLoads = [store.loadCharacters(), store.testConnection(), store.loadModel(), store.loadModels()];
  // 用户设定(USERPERSONA-1):启动懒加载,供显示层 {{user}} 展开;失败静默回退「用户」。
  void useUserPersona().ensureLoaded();
  void Promise.allSettled(parallelLoads).then((results) => {
    const failed = results.filter((r): r is PromiseRejectedResult => r.status === 'rejected');
    if (failed.length > 0) {
      console.error(`[kedai] 启动加载 ${failed.length}/${parallelLoads.length} 项失败`, failed.map((f) => f.reason));
    }
  });
  void store.loadSettings().then(() => {
    // 刷新后停留在任务模式时,补齐任务列表加载(loadSettings 已按 appMode 读对应设置),
    // 并启动任务事件 SSE 订阅(WP5:取代轮询;setAppMode 路径同样会启动,此处幂等)。
    // 实跑问题 4:列表就绪后恢复上次选中的任务,Agent 面板/调用记录才有入口加载。
    if (store.appMode === 'task') {
      void store.loadTasks().then(() => store.restoreSelectedTask());
      void store.loadGlobalTaskUsage();
      store.startTaskEvents();
    }
  });
  // DB-7 双库分叉提示:后端仅在启动日志里 warn,用户界面此前完全没有线索——
  // 「聊天记录没了」只能靠用户自己猜。这里独立拉一次探测(不并入上面的并行组:
  // 它失败**不该**计入启动失败数,分叉检测挂掉不影响正常使用)。
  void getDataDirs()
    .then((report) => store.setSplitDataDirs(report))
    .catch((e: unknown) => {
      // 静默降级但留痕:旧版后端没有该端点(404),不该在控制台制造噪声级错误
      console.warn('[kedai] 数据目录分叉检测不可用', e);
    });
  if (shouldOpenSettings()) store.settingsOpen = true;
  window.addEventListener('hashchange', onHashChange);
  void registerBackButton();
  void registerCloseRequestListener();
});

onUnmounted(() => {
  window.removeEventListener('hashchange', onHashChange);
  unregisterCloseRequestListener();
});

watch(
  () => store.settingsOpen,
  (open) => {
    if (inTauri) return;
    if (open) {
      window.location.hash = 'settings';
    } else if (window.location.hash === '#settings') {
      // 关闭时清除残留 hash(replaceState 不触发导航),避免刷新/重启后强制重开设置
      history.replaceState(null, '', window.location.pathname + window.location.search);
    }
  },
);

/** 移动端:选中角色后自动收起角色库抽屉(角色已切好,继续占屏反而挡住对话) */
watch(
  () => store.currentCharacterId,
  () => {
    if (narrowViewport?.matches) store.sidebarOpen = false;
  },
);

/** 移动端:打开任意模态弹窗时收起抽屉,避免抽屉残留在弹窗之下 */
watch(
  () => store.settingsOpen,
  (open) => {
    if (open && narrowViewport?.matches) closeDrawers();
  },
);

/**
 * 首启引导(2026-09-27):启动动画结束后判定一次,无「已完成」标记即弹新手教程。
 *
 * 挂点选 splash 之后而不是 onMounted:`splashDone` 是**纯内存态**(uiPrefs 里不持久化),
 * 每次启动都会重放,故这里是天然的「每次启动判一次」位置;教程也因此不与启动动画叠加。
 * 与设置深链接(`#settings`)同日出现时**教程优先**:它在 modals.ts 里声明在 settingsOpen
 * 之后 = 渲染在上层,展开态盖住设置,用户看完教程再露出设置。
 */
watch(
  () => store.splashDone,
  (done) => {
    if (done && shouldShowOnboarding(localStorage)) store.onboardingOpen = true;
  },
  { once: true },
);
</script>

<template>
  <!-- 启动动画 -->
  <SplashScreen v-if="!store.splashDone" />

  <!-- 主界面:启动动画期间也预挂载/预绘制,splash 只负责遮住它;
       否则 glass 主题的整套重型图层会在揭幕瞬间才首次挂载,形成启动卡顿。
       inert + aria-hidden 防止键盘/读屏在 splash 期间进入主界面。 -->
  <div
    class="sv-frame-col sv-app-enter"
    :inert="!store.splashDone"
    :aria-hidden="!store.splashDone"
  >
    <!-- V4 马列维奇 1916 比例原色梁(桌面 5px / 手机 4px;彩窗主题由 CSS 隐藏以保留实景石室窗楣) -->
    <div class="sv-sup-lintel" aria-hidden="true" />
    <!-- 彩窗主题:整窗一层环境层,放在 .sv-body 之下,面板半透明后才能透出动态彩光 -->
    <div v-if="activeThemeId === 'stained-glass'" class="sv-app-ambient-layer" aria-hidden="true">
      <AmbientField
        :variant="ambientVariant"
        :intensity="ambientIntensity"
        :paused="ambientPaused"
      />
    </div>
    <!-- 全局错误条:数据加载失败(角色/会话/历史)与弹窗懒加载失败,均可重试 -->
    <div v-if="store.dataLoadError" class="sv-global-error" role="alert">
      <span class="sv-global-error-text">{{ store.dataLoadError }}</span>
      <button class="sv-btn ghost sv-btn-sm" @click="retryDataLoad">重试</button>
      <button class="sv-btn ghost sv-btn-sm" @click="store.dataLoadError = null">关闭</button>
    </div>
    <!-- 未捕获异常兜底(计划批次 5.1):只给「关闭」——异常没有对应的重试动作,
         给重试按钮会让用户以为点一下能修复,而实际只有刷新页面可能有用 -->
    <div v-if="store.globalError" class="sv-global-error" role="alert">
      <span class="sv-global-error-text">界面出现未捕获异常：{{ store.globalError }}</span>
      <button class="sv-btn ghost sv-btn-sm" @click="store.globalError = null">关闭</button>
    </div>
    <div v-if="store.modalLoadError" class="sv-global-error" role="alert">
      <span class="sv-global-error-text">「{{ store.modalLoadError.name }}」面板加载失败(前端已更新，需刷新页面)</span>
      <button class="sv-btn ghost sv-btn-sm" @click="reloadPage">刷新页面</button>
      <button class="sv-btn ghost sv-btn-sm" @click="retryModalLoad">重试</button>
      <button class="sv-btn ghost sv-btn-sm" @click="store.modalLoadError = null">关闭</button>
    </div>
    <!-- 双库分叉提示(DB-7):另一套数据目录也有用户数据。
         用 info 条而非错误条——当前这套库本身是好的,只是同一台机器上还有另一套
         在写,用户在那边写的聊天在本实例里**看不到**。展示细节见组件内注释。 -->
    <SplitDataDirsHint
      v-if="store.splitDataDirs"
      :notice="store.splitDataDirs"
      @dismiss="store.dismissSplitDataDirs()"
    />
    <div class="sv-body">
      <!-- 左侧功能区(桌面常驻;移动端为覆盖式抽屉,由底部导航「角色」开合) -->
      <Sidebar />
      <!-- 中间消息区(固定,不可关闭):角色扮演模式 = 聊天,任务模式 = 任务工作台。
           用 <Transition mode="out-in"> 让两模式切换先淡出旧视图再淡入新视图。 -->
      <div class="sv-main">
        <Transition name="sv-mode" mode="out-in">
          <ChatWindow v-if="store.appMode === 'roleplay'" key="roleplay" />
          <TaskBoard v-else key="task" />
        </Transition>
      </div>
      <!-- 右侧 Agent 区(抽屉,默认收起;两种模式共用,内容按模式映射:角色扮演 = 推理链/工具,任务 = 计划/子任务;
           面板合并:原独立「调用情况」面板收编为其内部 tab,由 AgentPanel 内嵌 CallTracePanel 承载) -->
      <AgentPanel />

      <!-- 移动端抽屉遮罩:点击空白处收起当前抽屉(桌面端由 CSS 隐藏)。
           2026-10-02 UIP-9:遮罩随抽屉一起淡入淡出(原为瞬时出现)。
           **必须放在 .sv-body 内**(2026-11-06 修复):.sv-body 带 z-index:1 形成层叠上下文,
           抽屉(z=52)被困在其中;遮罩若留在 .sv-body 外,其 z=51 会压在整个 .sv-body 之上,
           表现为抽屉虽然可见却完全无法点击(点哪儿都命中遮罩并立即收起)。
           同层后 z 序恢复为「主内容 < 遮罩(51) < 抽屉(52)」。 -->
      <Transition name="sv-fade">
        <div
          v-if="store.sidebarOpen || store.agentPanelOpen"
          class="sv-drawer-backdrop"
          aria-hidden="true"
          @click="closeDrawers"
        />
      </Transition>
    </div>

    <!-- V4 移动端 4 槽机械编号底栏(桌面端 CSS 隐藏):01 对话 · 02 任务 · 03 追踪 · 04 设置
         角色/任务抽屉回归顶栏左上角 ☰,音频播放器收进聊天顶栏 ⋯ 菜单 -->
    <nav class="sv-mobile-nav" aria-label="主导航">
      <button
        type="button"
        class="sv-mobile-nav-item"
        :class="{ active: store.appMode === 'roleplay' && !store.agentPanelOpen && !store.settingsOpen }"
        :aria-current="store.appMode === 'roleplay' ? 'page' : undefined"
        @click="selectMobileMode('roleplay')"
      >
        <span class="sv-mnav-ico-wrap">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M3 4h18v12H9l-6 4V4z" />
            <rect x="7" y="8.5" width="10" height="2" fill="currentColor" stroke="none" />
          </svg>
        </span>
        <span class="sv-mnav-label"><em class="sv-mnav-idx sv-tnum">01</em>对话</span>
      </button>
      <button
        type="button"
        class="sv-mobile-nav-item"
        :class="{ active: store.appMode === 'task' && !store.agentPanelOpen && !store.settingsOpen }"
        :aria-current="store.appMode === 'task' ? 'page' : undefined"
        @click="selectMobileMode('task')"
      >
        <span class="sv-mnav-ico-wrap">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <rect x="3.5" y="3.5" width="17" height="17" />
            <rect x="7" y="7.5" width="4" height="4" fill="currentColor" stroke="none" />
            <path d="M13 9.5h4.5M7 15.5h10.5" />
          </svg>
          <span
            v-if="activeTaskBadgeCount > 0"
            class="sv-mnav-badge sv-tnum"
            :aria-label="`${activeTaskBadgeCount} 个进行中或待处理任务`"
          >{{ activeTaskBadgeCount > 9 ? '9+' : activeTaskBadgeCount }}</span>
        </span>
        <span class="sv-mnav-label"><em class="sv-mnav-idx sv-tnum">02</em>任务</span>
      </button>
      <button
        type="button"
        class="sv-mobile-nav-item"
        :class="{ active: store.agentPanelOpen }"
        @click="toggleDrawer('agent')"
      >
        <span class="sv-mnav-ico-wrap">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <polygon points="12,3 21,19 3,19" />
            <rect x="10.2" y="11" width="3.6" height="3.6" fill="currentColor" stroke="none" />
          </svg>
          <span v-if="traceActive" class="sv-mnav-dot" aria-hidden="true" />
        </span>
        <span class="sv-mnav-label"><em class="sv-mnav-idx sv-tnum">03</em>追踪</span>
      </button>
      <button
        type="button"
        class="sv-mobile-nav-item"
        :class="{ active: store.settingsOpen }"
        @click="openSettingsFromNav"
      >
        <span class="sv-mnav-ico-wrap">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M3 7.5h18M3 16.5h18" />
            <rect x="6" y="4.5" width="5" height="6" fill="currentColor" stroke="none" />
            <rect x="13" y="13.5" width="5" height="6" fill="currentColor" stroke="none" />
          </svg>
        </span>
        <span class="sv-mnav-label"><em class="sv-mnav-idx sv-tnum">04</em>设置</span>
      </button>
    </nav>

    <!-- 各模态弹窗:统一 <Transition name="sv-modal"> 开合过渡。
         列表/组件/顺序均来自 web/src/modals.ts 单点注册表(声明顺序 = 渲染顺序,
         后声明者叠在上层);Android 返回键按同表逆序关闭。 -->
    <Transition v-for="modal in MODALS" :key="modal.flag" name="sv-modal">
      <component :is="modal.component" v-if="isModalOpen(modal.flag)" />
    </Transition>

    <!-- 音频播放器(阶段五 5a):右下角悬浮 -->
    <template v-if="!store.audioOpen">
      <button
        class="sv-audio-toggle"
        title="音频播放器"
        @click="store.audioOpen = true"
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="square" stroke-linejoin="miter" aria-hidden="true"><path d="M9 18V6l10-2v12" /><circle cx="6.5" cy="18" r="2.5" /><circle cx="16.5" cy="16" r="2.5" /></svg>
      </button>
    </template>
    <AudioPlayer v-else class="sv-audio-float" />

    <!-- 数据位置强制弹窗:老用户升级后/教程跳过时接管;新用户由教程第二步负责。
         放在所有模态之后,保证遮罩在最上层(不可关闭,必须选择)。 -->
    <DataLocationGate />
    <!-- 全局非阻塞 Toast 与确认/输入弹窗 -->
    <FeedbackHost />
  </div>
</template>

<style scoped>
/* 整窗环境层定位:帧容器是定位上下文,内容层抬到环境层之上。
   放在 App scoped 块里,不增加全局域行数。 */
.sv-frame-col { position: relative; }
.sv-body { position: relative; z-index: 1; }
/* V4 马列维奇 1916 比例原色梁 */
.sv-sup-lintel {
  height: 5px;
  width: 100%;
  flex: none;
  background-color: var(--sv-surface);
  background-image: var(--sv-top-stripe);
  background-repeat: no-repeat;
  background-size: 100% 100%;
  z-index: 2;
}
.sv-mnav-ico-wrap {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
.sv-mnav-label {
  display: inline-flex;
  align-items: baseline;
  gap: var(--space-1);
  line-height: 1.1;
}
.sv-mnav-idx {
  font-family: var(--font-mono);
  font-size: 9px;
  font-style: normal;
  font-weight: 800;
  opacity: 0.58;
}
.sv-mobile-nav-item.active .sv-mnav-idx {
  color: var(--sv-yellow);
  opacity: 1;
}
.sv-mnav-badge {
  position: absolute;
  top: -4px;
  right: -11px;
  min-width: 14px;
  height: 14px;
  padding: 0 var(--space-1);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  background: var(--sv-red);
  color: var(--sv-white);
  font-family: var(--font-mono);
  font-size: 9px;
  font-weight: 800;
  line-height: 1;
}
.sv-mnav-dot {
  position: absolute;
  top: -2px;
  right: -6px;
  width: 6px;
  height: 6px;
  background: var(--sv-green);
}
@media (max-width: 767px) {
  /* 窄屏解除 .sv-body 层叠上下文,让全高抽屉(z=52)与遮罩(z=51)正常压过底栏(z=48) */
  .sv-body { z-index: auto; }
  .sv-sup-lintel { height: 4px; }
}
.sv-app-ambient-layer {
  position: absolute;
  inset: 0;
  z-index: 0;
  pointer-events: none;
  /* 石壳的拼片仍要从动态玻璃光下透出来;0.5 是观感与可读性的折中 */
  opacity: 0.5;
}
</style>
