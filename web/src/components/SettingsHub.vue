<script setup lang="ts">
// 综合设置弹窗:左侧两级导航(功能域 → 分区/工具) + 右侧内容区(嵌入 SettingsModal 全部功能)
// 2026-09 入口整合:侧边栏底部原 4 个工具按钮(脚本管理/宏调试/记忆库/仓库索引)全部收进
// 「界面与工具」功能域,与既有 quickActions 去重;左栏由「9 分区 + 14 快速操作」共 23 项
// 压平列表改为「5 功能域 → 二级项」两层结构,降低视觉密度。
import { ref, computed, watch, onMounted } from 'vue';
import { useAppStore } from '../store';
import { health, type HealthInfo } from '../api/health';
// 独立面板 flag 的类型取弹窗注册表(web/src/modals.ts 单点定义,新增弹窗此处零改动)
import type { ModalFlag } from '../modals';
import type { SettingsSectionKey } from '../onboarding';
import SettingsModal from './SettingsModal.vue';
import { useDialogFocus } from '../composables/useDialogFocus';
import { askConfirm } from '../composables/useFeedback';

const store = useAppStore();

// 版本与构建指纹:展示在导航底部,测试版/便携版的指纹一致即两版同步(服务端编译期注入)
const buildInfo = ref<HealthInfo | null>(null);
onMounted(async () => {
  try {
    buildInfo.value = await health();
  } catch {
    buildInfo.value = null; // 服务不可达时不显示,不影响设置功能
  }
});

const buildInfoText = computed(() => {
  const b = buildInfo.value;
  if (!b?.version) return '';
  const time = b.build_time
    ? new Date(Number(b.build_time) * 1000).toLocaleString('zh-CN', { hour12: false })
    : '未知时间';
  return `v${b.version} · 构建 ${time} · 指纹 ${b.build_id ? b.build_id.slice(0, 8) : '--------'}`;
});

const close = (): void => {
  store.settingsOpen = false;
};
const dialogEl = ref<HTMLElement | null>(null);
useDialogFocus(dialogEl, close);

/** 设置分区键(与 SettingsModal 的 activeSection 一一对应)。
 *  字面量联合的单一来源在 `web/src/onboarding.ts`(L1):该键同时被 stores(L2) 的
 *  openSettingsAt 使用,定义若留在本组件(L3)会让 L2 反向依赖 L3(check-arch 规则 J)。 */
type SectionKey = SettingsSectionKey;

/** 二级项:section 切右侧内容区;action 打开独立面板/执行操作后关闭 */
type HubItem =
  | { type: 'section'; key: SectionKey; label: string }
  | { type: 'action'; key: string; label: string; run: () => void };

interface Domain {
  key: string;
  label: string;
  dot: string;
  items: HubItem[];
}

/** 打开独立面板的统一写法:设开关后关闭 Hub,避免两层弹窗叠着 */
function openPanel(flag: ModalFlag): () => void {
  return () => { store[flag] = true; close(); };
}

/**
 * 五大功能域(左栏一级;dot 用 .sv-supreme 几何色块,与至上主义黑白风格一致)。
 *
 * **解析契约(`tools/check-tutorial.mjs` 依赖,改格式先改那个脚本)**:
 *   功能域头写成单独一行 `key: '…', label: '…', dot: '…',`;
 *   二级项写成单独一行 `{ type: 'section', key: '…', label: '…' }` 或
 *   `{ type: 'action', key: '…', label: '…', run: … }`。
 *   门禁按行解析本表来校验「新手教程的每个跳转落点与位置名是否还存在」——
 *   拆成多行、换引号或换字段顺序都会让教程防漂移机检失明。
 */
const domains: Domain[] = [
  {
    key: 'conn', label: '连接与模型', dot: 'red',
    items: [
      // 「模型与生成」并入本区(2026-11-07 设置分区合并):BASE URL / KEY / MODEL 与
      // 温度 / 输出上限 / 任务参数档位讲的是同一件事——「用哪个模型、怎么生成」。
      // 分成两个二级项时用户要在两处来回跳:改完模型再去找生成参数,而生成参数页
      // 顶部又只有生成参数没有模型。合并后旧分区键 `model` 仍被接受(路由到 `api`),
      // 教程历史落点与深链接不失效。
      { type: 'section', key: 'api', label: 'API 与模型' },
      { type: 'section', key: 'connections', label: '连接配置' },
      { type: 'section', key: 'mcp', label: 'MCP 服务' },
    ],
  },
  {
    key: 'dialog', label: '对话与提示词', dot: 'orange',
    items: [
      // 综合导入 / 综合导出(IMPHUB 步骤 C):两模式可见(任务模式按段过滤,①⑥ 不适用)
      { type: 'action', key: 'importBundle', label: '综合导入 / 导出', run: openPanel('importBundleOpen') },
      // 附件管理(IMPHUB 步骤 D):技能 / 流程 / 插件 / 预设正则 的统一组织面
      { type: 'action', key: 'assets', label: '附件管理', run: openPanel('assetsOpen') },
      { type: 'section', key: 'prompt', label: '提示词注入' },
      // 用户设定(USERPERSONA-1):角色扮演专属的全局用户角色配置
      { type: 'section', key: 'userPersona', label: '用户设定' },
    ],
  },
  {
    key: 'agent', label: 'Agent 与任务', dot: 'blue',
    items: [
      { type: 'section', key: 'agent', label: 'Agent 设置' },
      { type: 'section', key: 'flow', label: '执行流程' },
      // 授权与命令执行独立成二级项(2026-09-17):此前它嵌在「Agent 设置」内部,
      // 用户找不到 root/Shizuku 授权入口。移动端为主的场景下,授权是需要被
      // 主动发现的设置项,不应埋在 Agent 设置的长表单里。
      { type: 'section', key: 'exec', label: '授权与命令执行' },
      // 编码能力包(默认关):任务模式执行者的默认系统提示词模板开关
      { type: 'section', key: 'coding', label: '编码能力包' },
      // 文学能力包(默认关;LIT-1):角色扮演侧与任务侧各一个开关,两模式可见(各带模式标注)
      { type: 'section', key: 'literary', label: '文学能力包' },
      // 视觉与截图(默认关;视觉能力包):截图工具总开关 + 与连接「视觉输入」能力位的配合说明
      { type: 'section', key: 'vision', label: '视觉与截图' },
    ],
  },
  {
    key: 'data', label: '数据与记忆', dot: 'yellow',
    items: [
      { type: 'section', key: 'data', label: '数据管理' },
      { type: 'section', key: 'embedding', label: '向量化模型' },
      { type: 'action', key: 'memory', label: '记忆库', run: openPanel('memoryOpen') },
    ],
  },
  {
    key: 'tools', label: '界面与工具', dot: 'blue',
    items: [
      { type: 'section', key: 'ui', label: '界面' },
      { type: 'action', key: 'records', label: '聊天记录', run: openPanel('chatRecordsOpen') },
      { type: 'action', key: 'worldbooks', label: '世界书', run: openPanel('worldBooksOpen') },
      { type: 'action', key: 'contracts', label: '契约编辑', run: openPanel('contractsOpen') },
      { type: 'action', key: 'prompts', label: '提示词管理', run: openPanel('promptsOpen') },
      { type: 'action', key: 'scripts', label: '脚本管理', run: openPanel('scriptsOpen') },
      { type: 'action', key: 'quickReplies', label: '快速回复', run: openPanel('quickRepliesOpen') },
      { type: 'action', key: 'macros', label: '宏调试', run: openPanel('macrosOpen') },
      { type: 'action', key: 'events', label: '事件监控', run: openPanel('eventsOpen') },
      { type: 'action', key: 'optimize', label: '优化面板', run: openPanel('optimizeOpen') },
      { type: 'action', key: 'repoIndex', label: '仓库索引', run: openPanel('repoIndexOpen') },
      {
        type: 'action',
        key: 'clear',
        label: '清空会话',
        run: () => {
          void askConfirm({
            title: '清空当前会话',
            message: '确定清空当前会话全部消息？',
            confirmText: '清空',
            danger: true,
          }).then((ok) => {
            if (!ok) return;
            void store.clearCurrentChat();
            close();
          });
        },
      },
    ],
  },
  {
    key: 'about', label: '关于', dot: 'red',
    items: [
      { type: 'section', key: 'about', label: '关于与教程' },
    ],
  },
];

/** 角色扮演专属分区:任务模式下隐藏。'flow'(执行流程)不在此列——任务模式的 custom 依赖
 *  流程库(后端 TaskFlowAccess::current_flow 读不到已启用流程即报错),必须两种模式下都可见
 *  (IFW-3 入口错位修复,见 docs/遗留.md §九 已封堵项索引)。
 *  'preset'(预设导入)随 IMPHUB 步骤 C 删除:能力并入「综合导入」①;「对话与提示词」
 *  域的 action(综合导入/导出)两模式可见,故任务模式下本域不再整域隐藏。 */
const ROLEPLAY_ONLY: ReadonlySet<SectionKey> = new Set<SectionKey>(['prompt', 'userPersona']);

/** 角色扮演专属 action:任务模式下隐藏（防误清后台聊天或露出纯角色工具；世界书保留作资料库） */
const ROLEPLAY_ONLY_ACTIONS: ReadonlySet<string> = new Set([
  'records',
  'contracts',
  'prompts',
  'scripts',
  'quickReplies',
  'macros',
  'events',
  'optimize',
  'clear',
]);

const ACTION_DESCRIPTIONS: Partial<Record<string, string>> = {
  importBundle: '批量导入或导出技能、执行流程、世界书与配置包（任务模式自动过滤角色专属段）。',
  assets: '统一管理技能、自定义流程、插件与预设正则等资产。',
};

/** 按顶层模式过滤二级 section 与 action 项;过滤后为空的功能域整域隐藏 */
const visibleDomains = computed<Domain[]>(() =>
  domains
    .map((d) => ({
      ...d,
      items: d.items.filter((it) => {
        if (store.appMode !== 'task') return true;
        if (it.type === 'section') return !ROLEPLAY_ONLY.has(it.key);
        return !ROLEPLAY_ONLY_ACTIONS.has(it.key);
      }),
    }))
    .filter((d) => d.items.length > 0),
);

const activeDomain = ref<string>('conn');
const activeSection = ref<SectionKey>('api');
const activeDomainLabel = computed(() => visibleDomains.value.find((d) => d.key === activeDomain.value)?.label ?? '设置分区');
const switchingMode = computed(
  () => store.settingsMode !== null && store.settingsMode !== store.appMode,
);
const targetModeLabel = computed(() => (store.appMode === 'task' ? '任务模式' : '角色扮演模式'));

/**
 * 已并入其他分区的**旧分区键** → 现分区键(2026-11-07 设置分区合并)。
 *
 * `model`(模型与生成)并入 `api`(现名「API 与模型」):生成参数与模型选择是同一件事,
 * 分成两个二级项只是让用户在两处来回跳。迁移只做**入口重定向**,不删数据、不动设置字段:
 * 教程历史落点、`uiPrefs.settingsNav` 里残留的目标、以及任何按旧键写死的深链接,
 * 都必须仍能落到内容上,而不是「设置打开了但空白」。
 */
const RETIRED_SECTION_ALIAS: Partial<Record<string, SectionKey>> = { model: 'api' };

/** 把(可能已退役的)分区键解析成现分区键;未知键原样返回,交由可达性判定处理 */
function resolveSectionKey(key: string): string {
  return RETIRED_SECTION_ALIAS[key] ?? key;
}

/** 当前功能域的二级项(左栏下半部分渲染) */
const currentItems = computed<HubItem[]>(
  () => visibleDomains.value.find((d) => d.key === activeDomain.value)?.items ?? [],
);

/** 当前功能域是否存在内嵌 section(纯 action 域不显示上一个域的 SettingsModal，防止图文错位) */
const activeDomainHasSection = computed(() =>
  currentItems.value.some((it) => it.type === 'section'),
);

/** 纯 action 域的动作列表(供右侧动作引导卡展示) */
const currentActionItems = computed(() =>
  currentItems.value.filter((it): it is Extract<HubItem, { type: 'action' }> => it.type === 'action'),
);

/** 弹窗内切模式预览与配置(仅改当前工作模式，不改写 defaultAppMode 启动偏好) */
function switchSettingsMode(mode: 'roleplay' | 'task'): void {
  store.setAppMode(mode);
}

/** 一级切换:自动落到该域第一个 section 项,保证右侧始终有内容可显示 */
function selectDomain(key: string): void {
  activeDomain.value = key;
  const items = visibleDomains.value.find((d) => d.key === key)?.items ?? [];
  const firstSection = items.find((it) => it.type === 'section');
  if (firstSection && firstSection.type === 'section') {
    activeSection.value = firstSection.key;
  }
}

/** 二级项点击:section 切内容区;action 执行后关闭 */
function onItemClick(item: HubItem): void {
  if (item.type === 'section') {
    activeSection.value = item.key;
  } else {
    item.run();
  }
}

// 切换模式后若当前激活分区被隐藏,回退到第一个可见分区的首个 section;
// 若当前域从纯 action 域恢复了 section(如任务→角色扮演时的「对话与提示词」),落到该域首个 section
watch(
  () => store.appMode,
  () => {
    const visible = visibleDomains.value;
    if (!visible.length) return;
    const curDomain = visible.find((d) => d.key === activeDomain.value);
    const curDomainFirstSection = curDomain?.items.find((it) => it.type === 'section');
    const stillVisibleInCurDomain = curDomain?.items.some(
      (it) => it.type === 'section' && it.key === activeSection.value,
    );
    if (curDomain && curDomainFirstSection && curDomainFirstSection.type === 'section' && !stillVisibleInCurDomain) {
      activeSection.value = curDomainFirstSection.key;
      return;
    }
    const stillVisible = visible.some((d) =>
      d.items.some((it) => it.type === 'section' && it.key === activeSection.value),
    );
    if (!stillVisible) {
      const first = visible[0];
      activeDomain.value = first.key;
      const firstSection = first.items.find((it) => it.type === 'section');
      if (firstSection && firstSection.type === 'section') activeSection.value = firstSection.key;
    }
  },
);

/**
 * 「带我去设置」定位请求(新手教程,2026-09-27;action 型目标见 TUTSYNC OB-9,2026-10-10):
 * 把请求里的落点落到本组件的两级导航状态上。
 *
 * **必须 `immediate: true` 且应用后消费掉请求**:设置弹窗是 `v-if` + 懒加载,首次点
 * 「带我去设置」时请求先于本组件挂载(点击 → 置开关 + 置请求 → chunk 加载完才 mount),
 * 不带 immediate 的 watch 在挂载时不会触发,表现为「设置打开了但没定位」。
 * 消费(清空)则避免用户日后手动打开综合设置又被上一次的请求带着跳分区。
 *
 * 两类落点:
 *   - `section`:反查所属功能域后切内容区;目标分区在当前模式下不可见(如任务模式下的
 *     「提示词注入」是角色扮演专属)时**保持原分区、不报错**——教程只是指路,定位失败不该
 *     把设置弹窗弄成异常态。
 *   - `panel`:执行同名 action 项(`item.run()` = 打开独立面板 + 关掉 Hub),复用 `openPanel`
 *     的既有语义,不另开一条通往 store 开关的路;找不到时同样什么都不做。
 */
watch(
  () => store.settingsNav,
  (req) => {
    if (!req) return;
    const request = req.request;
    store.clearSettingsNav();
    if (request.kind === 'panel') {
      const item = visibleDomains.value
        .flatMap((d) => d.items)
        .find((it) => it.type === 'action' && it.key === request.panel);
      if (item && item.type === 'action') item.run();
      return;
    }
    const domain = visibleDomains.value.find((d) =>
      d.items.some((it) => it.type === 'section' && it.key === resolveSectionKey(request.section)),
    );
    if (!domain) return;
    activeDomain.value = domain.key;
    activeSection.value = resolveSectionKey(request.section) as SectionKey;
  },
  { immediate: true },
);

/** 右侧标题:功能域 · 分区名(让用户知道自己在哪一层) */
const activeLabel = computed(() => {
  const domain = visibleDomains.value.find((d) => d.key === activeDomain.value);
  const item = currentItems.value.find(
    (it) => it.type === 'section' && it.key === activeSection.value,
  );
  if (!domain) return '';
  return item ? `${domain.label} · ${item.label}` : domain.label;
});
</script>

<template>
  <div class="sv-modal-mask" @click.self="close">
    <div ref="dialogEl" class="sv-modal sv-hub-modal" role="dialog" aria-modal="true" aria-labelledby="sv-settings-title" tabindex="-1">
      <div class="sv-modal-head">
        <h2 id="sv-settings-title" class="flex items-center gap-2">
          <span class="sv-supreme pink" /> 综合设置
        </h2>
        <button class="sv-btn ghost sv-btn-square" aria-label="关闭综合设置" @click="close">✕</button>
      </div>

      <!-- 模式上下文条(P1-2):放在头部之后，既保证首个可聚焦元素仍是关闭键，又让当前编辑模式一目了然 -->
      <div class="sv-hub-context-bar" role="region" aria-label="设置编辑模式">
        <span class="sv-hub-context-label">当前配置模式</span>
        <div class="sv-hub-mode-switch" role="group" aria-label="切换配置模式">
          <button
            type="button"
            class="sv-btn ghost sv-btn-sm"
            :class="{ 'sv-btn-on': store.appMode === 'roleplay' }"
            :aria-pressed="store.appMode === 'roleplay'"
            @click="switchSettingsMode('roleplay')"
          >角色扮演</button>
          <button
            type="button"
            class="sv-btn ghost sv-btn-sm"
            :class="{ 'sv-btn-on': store.appMode === 'task' }"
            :aria-pressed="store.appMode === 'task'"
            @click="switchSettingsMode('task')"
          >任务</button>
        </div>
        <span class="sv-hub-context-hint">切换仅用于预览与配置该模式设置，不修改启动默认模式</span>
      </div>

      <div class="sv-hub-body">
        <!-- 左侧导航:一级功能域 + 二级分区/工具(2026-09 两层结构;手机端单行横滑) -->
        <div class="sv-hub-nav">
          <div class="sv-hub-domains">
            <button
              v-for="(d, idx) in visibleDomains"
              :key="d.key"
              class="sv-hub-nav-item"
              :class="{ active: activeDomain === d.key }"
              @click="selectDomain(d.key)"
            >
              <span class="sv-hub-nav-idx">{{ String(idx + 1).padStart(2, '0') }}</span>
              <span class="sv-supreme" :class="d.dot" style="width: 10px; height: 10px; flex: none" />
              <span class="sv-hub-nav-label">{{ d.label }}</span>
            </button>
          </div>

          <!-- 二级:当前功能域下的分区与工具(缩进区分层级) -->
          <div class="hub-sub">
            <div class="hub-sub-label">{{ activeDomainLabel }}</div>
            <button
              v-for="it in currentItems"
              :key="`${it.type}-${it.key}`"
              class="hub-sub-item"
              :class="{
                active: it.type === 'section' && activeSection === it.key,
                tool: it.type === 'action',
              }"
              @click="onItemClick(it)"
            >
              <span class="hub-sub-mark" />
              <span>{{ it.label }}</span>
              <span
                v-if="store.appMode === 'task' && it.type === 'action' && it.key === 'worldbooks'"
                class="hub-sub-badge"
              >资料库</span>
              <span v-if="it.type === 'action'" class="hub-sub-arrow">→</span>
            </button>
          </div>

          <!-- 版本与构建指纹:测试版/便携版指纹一致即两版同步 -->
          <div
            v-if="buildInfoText"
            :title="'构建指纹 = 内嵌前端的内容哈希;两端一致即同步'"
            style="margin-top: auto; padding: var(--space-2) var(--space-3) var(--space-2-5); font-size: var(--text-2xs); color: var(--sv-ink-faint); letter-spacing: 0.02em; user-select: text"
          >{{ buildInfoText }}</div>
        </div>

        <!-- 右侧内容区:嵌入 SettingsModal(完整设置功能) -->
        <div class="sv-hub-content">
          <div v-if="switchingMode" class="sv-feedback info sv-hub-status" role="status">
            正在切换为{{ targetModeLabel }}…当前显示的可能仍是上一模式的设置。
          </div>
          <div v-if="store.settingsError" class="sv-feedback err sv-hub-status" role="alert">
            {{ store.settingsError }}
          </div>
          <Transition name="sv-fade" mode="out-in">
            <h3 :key="activeDomainHasSection ? activeSection : `domain:${activeDomain}`" class="sv-hub-content-title">{{ activeLabel }}</h3>
          </Transition>

          <!-- 纯动作域引导视图(P1-2):当该域在当前模式下只剩 action 时，不再误显上一个域的 SettingsModal -->
          <div v-if="!activeDomainHasSection" class="sv-hub-action-stage">
            <p class="sv-note">
              当前模式（{{ targetModeLabel }}）下本分区仅包含以下独立工具入口；如需调整角色专属的提示词注入或用户设定，可点击上方切回「角色扮演」。
            </p>
            <div class="sv-hub-action-cards">
              <button
                v-for="act in currentActionItems"
                :key="act.key"
                type="button"
                class="sv-hub-action-card"
                @click="onItemClick(act)"
              >
                <span class="sv-hub-action-card-head">
                  <b>{{ act.label }}</b>
                  <span aria-hidden="true">打开 →</span>
                </span>
                <span v-if="ACTION_DESCRIPTIONS[act.key]" class="sv-hub-action-card-desc">
                  {{ ACTION_DESCRIPTIONS[act.key] }}
                </span>
              </button>
            </div>
          </div>

          <!-- 嵌入原 SettingsModal 全部内容(单模式壳,按 activeSection 切换分区) -->
          <SettingsModal v-show="activeDomainHasSection" :active-section="activeSection" />
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.hub-sub-label { padding: var(--space-2) var(--space-2-5) var(--space-1); color: var(--sv-ink-faint); font-size: var(--text-xs); }
.sv-hub-domains { display: contents; }
@media (max-width: 767px) {
  .hub-sub-label,
  .sv-hub-context-hint,
  .sv-hub-content-title { display: none; }
  .sv-hub-context-bar {
    padding: var(--space-1-5) var(--space-3-5);
    justify-content: space-between;
  }
  .sv-hub-domains {
    display: flex;
    flex-wrap: nowrap;
    overflow-x: auto;
    scrollbar-width: none;
    gap: var(--space-1);
    padding: var(--space-1-5) var(--space-3) 0;
    border-bottom: 1px solid var(--sv-line);
  }
  .sv-hub-domains::-webkit-scrollbar { display: none; }
}
/* 二级导航(2026-09 两级结构):缩进 + 左侧细线区分层级。
   样式写在 scoped 内(MAINTENANCE D-5:新增组件样式禁止进 style.css)。 */
.hub-sub {
  margin: 2px 0 var(--space-2) var(--space-3);
  padding-left: var(--space-2-5);
  border-left: var(--bw-thin) solid var(--sv-line);
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.hub-sub-item {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  width: 100%;
  padding: var(--space-1-5) var(--space-2-5);
  border: var(--bw-thin) solid transparent;
  background: transparent;
  font-size: var(--text-sm);
  color: var(--sv-ink-dim);
  text-align: left;
  cursor: pointer;
  /* 二级标签同样不折行:最长是「授权与命令执行」(7 个全角字 ≈98px),在 180px 导航下
     可用宽约 99px —— 与一级的「连接与模型」是同一类边缘问题(2026-09-27 UIFIX-3) */
  white-space: nowrap;
  /* 2026-09 动效:二级项随功能域切换逐条淡入;UIP-6 起逐项延迟走 --stagger-step 令牌,
     UIP-9 起入场走全局唯一 sv-list-in(方向与消息/列表统一为纵向 4px) */
  animation: sv-list-in var(--dur-normal) var(--ease-out) backwards;
  transition: background var(--dur-fast) var(--ease-standard), color var(--dur-fast) var(--ease-standard),
    border-color var(--dur-fast) var(--ease-standard);
}
.hub-sub-item:nth-child(1) { animation-delay: 0ms; }
.hub-sub-item:nth-child(2) { animation-delay: var(--stagger-step); }
.hub-sub-item:nth-child(3) { animation-delay: calc(var(--stagger-step) * 2); }
.hub-sub-item:nth-child(4) { animation-delay: calc(var(--stagger-step) * 3); }
.hub-sub-item:nth-child(n + 5) { animation-delay: calc(var(--stagger-step) * 4); }
.hub-sub-item:hover {
  background: var(--sv-white);
  border-color: var(--sv-pink);
  color: var(--sv-ink);
}
/* 当前分区用浅底与左侧标线，区别于一级功能域的整块深底。 */
.hub-sub-item.active {
  background: var(--sv-pink-light);
  color: var(--sv-ink);
  border-color: var(--sv-line-strong);
  box-shadow: inset 3px 0 0 var(--sv-pink-dark);
  font-weight: 700;
}
/* 工具项:虚线段标记 + 尾部箭头,提示「点开是独立面板」而非切换内容区 */
.hub-sub-mark {
  width: 8px;
  height: 2px;
  flex: none;
  background: var(--sv-ink-faint);
}
.hub-sub-item.active .hub-sub-mark { background: var(--sv-red); }
.hub-sub-item.tool .hub-sub-mark {
  background: repeating-linear-gradient(
    90deg,
    var(--sv-ink-faint) 0 2px,
    transparent 2px 4px
  );
}
.hub-sub-arrow {
  margin-left: auto;
  font-size: var(--text-2xs);
  color: var(--sv-ink-faint);
}
.hub-sub-badge {
  padding: 0 var(--space-1);
  border: var(--bw-thin) solid var(--sv-line-strong);
  font-size: var(--text-2xs);
  color: var(--sv-ink-faint);
}
.sv-hub-context-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-2);
  padding: var(--space-2) var(--space-4);
  border-bottom: 1px solid var(--sv-line);
  background: var(--sv-surface-elevated);
}
.sv-hub-context-label {
  font-size: var(--text-2xs);
  font-weight: 800;
  letter-spacing: 0.08em;
  color: var(--sv-ink-soft);
}
.sv-hub-mode-switch {
  display: inline-flex;
  align-items: center;
  gap: var(--space-1);
}
.sv-hub-mode-switch .sv-btn {
  border: var(--bw-thin) solid var(--sv-line-strong);
  box-shadow: none;
}
.sv-hub-mode-switch .sv-btn-on {
  background: var(--sv-ink);
  color: var(--sv-white);
  border-color: var(--sv-ink);
  font-weight: 700;
}
.sv-hub-context-hint {
  font-size: var(--text-xs);
  color: var(--sv-ink-faint);
}
.sv-hub-status {
  margin-bottom: var(--space-3);
}
.sv-hub-action-stage {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
}
.sv-hub-action-cards {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
  gap: var(--space-3);
}
.sv-hub-action-card {
  display: flex;
  flex-direction: column;
  gap: var(--space-1-5);
  padding: var(--space-3);
  border: var(--bw-thin) solid var(--sv-line-strong);
  background: var(--sv-white);
  text-align: left;
  cursor: pointer;
  transition: transform var(--dur-fast) var(--ease-standard), box-shadow var(--dur-fast) var(--ease-standard),
    border-color var(--dur-fast) var(--ease-standard), background var(--dur-fast) var(--ease-standard);
}
.sv-hub-action-card:hover {
  transform: translate(-1px, -1px);
  border-color: var(--sv-ink);
  background: var(--sv-pink-light);
  box-shadow: var(--shadow-card);
}
.sv-hub-action-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2);
  font-size: var(--text-sm);
  color: var(--sv-ink);
}
.sv-hub-action-card-desc {
  font-size: var(--text-xs);
  line-height: var(--lh-body);
  color: var(--sv-ink-dim);
}
@media (max-width: 767px) {
  .sv-hub-context-hint { display: none; }
}
</style>
