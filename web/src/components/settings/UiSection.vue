<script setup lang="ts">
// 设置区:界面(Agent 面板开关 / 安全 HTML 渲染 / 角色卡 JavaScript 授权管理)。
// 从 SettingsModal.vue 双模板合并而来:取 embedded 版本(授权说明与撤销列表更完整)。
import { useAppStore } from '../../store';
import { storeToRefs } from 'pinia';
import { onMounted, onUnmounted, ref } from 'vue';
import type { useDataManager } from '../../composables/useDataManager';
import {
  applyTheme,
  getActiveThemeId,
  listThemes,
  preloadTheme,
  subscribeThemes,
  type ThemeSummary,
} from '../../theme/registry';
import { TRANSCRIPT_MODE_LABELS, TRANSCRIPT_MODES, TRANSCRIPT_MODE_TITLES } from '../../utils/taskTranscript';

const props = withDefaults(defineProps<{
  /** useDataManager 的返回对象(壳共享实例,本区仅用 characterLabel / 撤销授权) */
  state: ReturnType<typeof useDataManager>;
  /** 是否显示(embedded 模式按 activeSection 切换;standalone 恒 true) */
  show?: boolean;
}>(), {
  show: true,
});

const { characterLabel, confirmRevokeScriptAuthorization } = props.state;

const store = useAppStore();
const { scriptAuthorizations } = storeToRefs(store);

// 外观主题与默认色彩阶段:注册表是纯前端扩展点,不写 settings.json
const SAKURA_STAGE_KEY = 'kedai.sakuraStage';
type SakuraStage = 'linen' | 'sakura' | 'mono';
const SAKURA_STAGES: Array<{ id: SakuraStage; label: string }> = [
  { id: 'linen', label: '樱宣构成' },
  { id: 'sakura', label: '柔樱版画' },
  { id: 'mono', label: '纯红黑墨' },
];
const readSakuraStage = (): SakuraStage => {
  try {
    const v = localStorage.getItem(SAKURA_STAGE_KEY);
    return v === 'sakura' || v === 'mono' ? v : 'linen';
  } catch { return 'linen'; }
};
const sakuraStage = ref<SakuraStage>(readSakuraStage());
function selectSakuraStage(stage: SakuraStage): void {
  sakuraStage.value = stage;
  try { localStorage.setItem(SAKURA_STAGE_KEY, stage); } catch { /* 隐私模式忽略 */ }
  if (stage === 'linen') document.documentElement.removeAttribute('data-sakura-stage');
  else document.documentElement.dataset.sakuraStage = stage;
}

const themes = ref<ThemeSummary[]>(listThemes());
const activeThemeId = ref(getActiveThemeId());
const switchingTheme = ref<string | null>(null);
let unsubscribeThemes: (() => void) | undefined;
onMounted(() => {
  unsubscribeThemes = subscribeThemes((snapshot) => {
    themes.value = snapshot.themes;
    activeThemeId.value = snapshot.activeId;
  });
});
onUnmounted(() => unsubscribeThemes?.());

/** 插件主题没有专用色板时用通用渐变,三套内置主题走各自结构缩略图。 */
function swatchClass(id: string): string {
  if (id === 'stained-glass') return 'swatch-glass';
  if (id === 'nocturne') return 'swatch-nocturne';
  if (id === 'default') return 'swatch-default';
  return 'swatch-generic';
}

/**
 * 先预载 CSS,再原子切换:避免 apply 先改令牌、CSS 后到造成的「半截主题」,
 * 也避免首次切到彩窗时把主题 CSS 的解析/重绘压在点击那一帧。
 */
async function selectTheme(id: string): Promise<void> {
  if (switchingTheme.value) return;
  switchingTheme.value = id;
  try {
    await preloadTheme(id);
    await applyTheme(id);
  } finally {
    switchingTheme.value = null;
  }
}
</script>

<template>
  <div v-show="props.show" class="sv-field">
    <div class="sv-field-label"><span class="sv-supreme yellow" /> 界面</div>

    <!-- 外观主题:内置主题与外部插件主题同一注册表;选中即应用并写入 localStorage -->
    <div class="sv-theme-block">
      <div class="sv-field-label"><span class="sv-supreme purple" /> 外观主题</div>
      <div class="sv-theme-grid" role="group" aria-label="外观主题">
        <button
          v-for="theme in themes"
          :key="theme.id"
          type="button"
          class="sv-theme-card"
          :class="{ active: theme.id === activeThemeId }"
          :aria-pressed="theme.id === activeThemeId"
          :aria-busy="switchingTheme === theme.id"
          :disabled="switchingTheme !== null"
          @click="selectTheme(theme.id)"
        >
          <span class="sv-theme-swatch" :class="swatchClass(theme.id)" aria-hidden="true" />
          <span class="sv-theme-copy">
            <b>
              {{ theme.name }}<em v-if="theme.builtin">内置</em><em v-if="switchingTheme === theme.id" class="sv-theme-active">切换中…</em><em v-else-if="theme.id === activeThemeId" class="sv-theme-active">使用中</em>
            </b>
            <span>{{ theme.description }}</span>
          </span>
        </button>
      </div>
      <div v-if="activeThemeId === 'default'" class="sv-data-row sv-mt8">
        <div class="info">
          <b>默认纸面色彩阶段</b>
          <span>在「樱宣构成（新默认）」「柔樱版画（经典粉调）」「纯红黑墨」三档间实时切换默认主题底色。</span>
        </div>
        <div class="flex items-center gap-2 shrink-0 whitespace-nowrap">
          <button
            v-for="s in SAKURA_STAGES"
            :key="s.id"
            type="button"
            class="sv-btn ghost sv-btn-sm"
            :class="{ 'sv-btn-on': sakuraStage === s.id }"
            :aria-pressed="sakuraStage === s.id"
            @click="selectSakuraStage(s.id)"
          >
            {{ s.label }}
          </button>
        </div>
      </div>
      <p class="sv-note sv-mt8">
        主题是前端扩展点：外部插件可通过 <code>window.KedaiUI.registerTheme()</code> 注册；
        字体 Cinzel / Cormorant Garamond 为 SIL OFL 1.1，中文回退系统宋体。
      </p>
    </div>

    <div class="sv-datalist">
      <!-- 默认模式(2026-09-27 首启引导批次):偏好决定每次启动进入的模式,
           未设置时沿用旧行为「按上次用过的模式进入」。放在本区首行——它比下面几项
           更基础(决定启动后落到哪个工作台),且与顶栏/底部导航的模式切换互为补充。 -->
      <div class="sv-data-row">
        <div class="info">
          <b>默认模式</b>
          <span>决定每次启动 Kedai 后默认进入的模式（未设置时按上次使用过的模式进入）。点击即切换并保存，首次启动的引导里选的也是这一项。</span>
        </div>
        <!-- 两按钮组:shrink-0 + nowrap 是必须的——行内说明文字会占满宽度,不给这两条则按钮被压成
             竖排折行(实测「角色扮演」折成 4 行);选中态用 sv-btn-on(粉底)表示,未设置过时两者都不高亮。 -->
        <div class="flex items-center gap-2 shrink-0 whitespace-nowrap">
          <button
            type="button"
            class="sv-btn ghost"
            :class="{ 'sv-btn-on': store.defaultAppMode === 'roleplay' }"
            :aria-pressed="store.defaultAppMode === 'roleplay'"
            @click="store.setDefaultAppMode('roleplay')"
          >
            角色扮演
          </button>
          <button
            type="button"
            class="sv-btn ghost"
            :class="{ 'sv-btn-on': store.defaultAppMode === 'task' }"
            :aria-pressed="store.defaultAppMode === 'task'"
            @click="store.setDefaultAppMode('task')"
          >
            任务
          </button>
        </div>
      </div>
      <div class="sv-data-row">
        <div class="info">
          <b>Agent 面板</b>
          <span>角色扮演与任务模式共用：生成或执行时自动展开，展示步骤、推理链、调用记录与工具授权</span>
        </div>
        <button class="sv-btn ghost" @click="store.toggleAgentPanel()">
          {{ store.agentPanelOpen ? '展开中' : '已折叠' }}
        </button>
      </div>
      <!-- 任务执行过程显示:默认档(TMSHOW-3)。任务详情顶栏的分段控件写的是**该任务**
           自己的覆盖,这里改的是「没单独设过的任务」的默认值——两者互不覆盖。
           三档文案直接取 TRANSCRIPT_MODE_LABELS/TITLES,不在模板里手写第二份:
           同一个档位名在控件与文案里不一致是这类分段控件最常见的漂移。 -->
      <div class="sv-data-row">
        <div class="info">
          <b>任务执行过程显示 <span class="sv-tag sv-mode-badge">任务模式</span></b>
          <span>没单独设过档位的任务按这里的默认值显示；任务详情顶栏可以只改当前任务，互不影响。</span>
        </div>
        <div class="flex items-center gap-2 shrink-0 whitespace-nowrap">
          <button
            v-for="m in TRANSCRIPT_MODES"
            :key="m"
            type="button"
            class="sv-btn ghost"
            :class="{ 'sv-btn-on': store.taskTranscriptMode === m }"
            :aria-pressed="store.taskTranscriptMode === m"
            :title="TRANSCRIPT_MODE_TITLES[m]"
            @click="store.setDefaultTaskTranscriptMode(m)"
          >
            {{ TRANSCRIPT_MODE_LABELS[m] }}
          </button>
        </div>
      </div>
      <div class="sv-data-row">
        <div class="info">
          <b>安全 HTML 渲染 <span class="sv-tag sv-mode-badge">角色扮演</span></b>
          <span>应用角色卡正则替换并清理 script/style 属性、事件处理器、javascript URL 与外部资源；不代表允许 JavaScript。开关按角色卡记忆，未设置的角色卡回退全局默认</span>
        </div>
        <button type="button" class="sv-btn ghost" :aria-pressed="store.renderHtml" @click="store.toggleRenderHtml()">
          {{ store.renderHtml ? '已开启' : '已关闭' }}
        </button>
      </div>
      <div class="sv-data-row" style="align-items: flex-start">
        <div class="info">
          <b>角色卡 JavaScript 授权 <span class="sv-tag sv-mode-badge">角色扮演</span></b>
          <span>默认禁用；按角色 ID 与脚本哈希授权，内容变化后自动失效。授权记录仅保存在当前浏览器配置中。</span>
          <div v-if="scriptAuthorizations.length" style="display: grid; gap: var(--space-2); margin-top: var(--space-2-5)">
            <div v-for="grant in scriptAuthorizations" :key="grant.characterId" class="flex items-center gap-2">
              <span>{{ characterLabel(grant.characterId) }} · {{ new Date(grant.authorizedAt).toLocaleString('zh-CN', { hour12: false }) }}</span>
              <button type="button" class="sv-btn ghost sv-btn-sm" @click="confirmRevokeScriptAuthorization(grant.characterId)">撤销</button>
            </div>
          </div>
          <span v-else>暂无已授权角色卡。</span>
        </div>
      </div>
      <!-- 退出应用(2026-09-17):此前界面上没有退出入口,只能靠 Android 返回键
           碰运气触发,或桌面关窗口。放在「界面」区末尾——危险操作不与其它设置项混排,
           且点击后走同一个退出确认弹窗(不直接退,误触不丢未保存内容)。 -->
      <div class="sv-data-row">
        <div class="info">
          <b>退出应用</b>
          <span>结束 Kedai 进程(正在生成或执行中的任务会被中断)。Android 上也可连按两次返回键退出。</span>
        </div>
        <button type="button" class="sv-btn danger" @click="store.exitConfirmOpen = true">退出 Kedai</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* 外观主题选择:主题卡只做识别色预览,真实样式由主题令牌/CSS 注入 */
.sv-theme-block {
  margin-bottom: var(--space-4);
  padding-bottom: var(--space-4);
  border-bottom: 1px solid var(--sv-line);
}
.sv-theme-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
  gap: var(--space-2);
}
.sv-theme-card {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  padding: var(--space-2);
  border: 1px solid var(--sv-line-strong);
  background: var(--sv-surface-elevated);
  text-align: left;
  cursor: pointer;
}
.sv-theme-card:hover { border-color: var(--sv-ink); }
.sv-theme-card.active {
  border-color: var(--sv-ink);
  box-shadow: inset 0 0 0 1px var(--sv-ink);
}
.sv-theme-swatch {
  display: block;
  height: 52px;
  border: 1px solid var(--sv-ink);
}
.swatch-default {
  background:
    linear-gradient(90deg, #141113 0 22%, #d42a23 22% 52%, #d9a02b 52% 62%, #1b408c 62% 82%, #e6b8c3 82% 94%, transparent 94%) top / 100% 4px no-repeat,
    linear-gradient(#1b408c, #1b408c) right 16px top 13px / 18px 8px no-repeat,
    linear-gradient(#141113, #141113) right 12px bottom 8px / 14px 14px no-repeat,
    linear-gradient(#e6b8c3, #e6b8c3) right 24px top 9px / 20px 18px no-repeat,
    linear-gradient(90deg, #d42a23 0 4px, #ece3dc 4px 32%, #141113 32% 33.5%, #f5eee8 33.5%);
}
.swatch-nocturne {
  background:
    linear-gradient(90deg, #e5322b 0 34%, #e3a82b 34% 46%, #e6e0d5 46% 68%, #3a68c8 68% 84%, transparent 84%) top / 100% 4px no-repeat,
    linear-gradient(#e6e0d5, #e6e0d5) right 10px top 12px / 14px 12px no-repeat,
    linear-gradient(-28deg, transparent 42%, #e5322b 42% 56%, transparent 56%) right 12px top 24px / 28px 14px no-repeat,
    linear-gradient(90deg, #e5322b 0 4px, #17171b 4px 32%, #464654 32% 33.5%, #121215 33.5%);
}
/* 彩窗主题缩略图：石室暗场 + 沙特尔蓝窗楣 + 背光暖象牙窗 + 红宝石行动舱 */
.swatch-glass {
  background-color: #07050c;
  background-image:
    linear-gradient(#841a33, #841a33),
    linear-gradient(90deg, #1244ba 0 38%, #c41838 38% 58%, #e2a82e 58% 72%, #1244ba 72%),
    linear-gradient(180deg, #fdf8ec 0%, #ece5d5 52%, #ddd4c0 100%);
  background-size: 16% 24%, 64% 16%, 64% 72%;
  background-position: right 10% bottom 12%, right 10% top 14%, right 10% center;
  background-repeat: no-repeat;
}
.swatch-generic {
  background: linear-gradient(135deg, var(--sv-pink-light), var(--sv-pink-deep), var(--sv-ink));
}
.sv-theme-copy {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  min-width: 0;
}
.sv-theme-copy b {
  display: flex;
  align-items: center;
  gap: var(--space-1-5);
  font-size: var(--text-xs);
}
.sv-theme-copy b em {
  font-style: normal;
  font-size: 10px;
  letter-spacing: 0.08em;
  color: var(--sv-ink-faint);
  border: 1px solid var(--sv-line-strong);
  padding: 0 var(--space-1);
}
.sv-theme-copy b em.sv-theme-active {
  border-color: var(--sv-ink);
  background: var(--sv-ink);
  color: var(--sv-white);
}
.sv-theme-copy span {
  font-size: var(--text-2xs);
  line-height: var(--lh-body);
  color: var(--sv-ink-faint);
}
.sv-mode-badge {
  margin-left: var(--space-1-5);
  vertical-align: middle;
}
</style>
