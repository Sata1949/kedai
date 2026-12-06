<script setup lang="ts">
// 侧栏顶部:品牌 / 连接状态 / Token 统计 / 顶层模式切换（C-2A，2026-10-25）。
import { computed } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import { useTaskToolAuth } from '../../composables/useTaskToolAuth';

const store = useAppStore();
const {
  sessionTotalTokens, globalTotalTokens,
  appMode, currentTaskUsage, globalTaskUsage, tasks,
} = storeToRefs(store);
const { pendingCountByTask } = useTaskToolAuth();

const connColor = computed(() => store.connStatus);
const connLabel = computed(() => {
  switch (store.connStatus) {
    case 'ok': return '已连接';
    case 'fail': return '未连接';
    default: return '检测中';
  }
});

/** 跨模式状态感知(P1-4):运行中、待批准或有待确认工具授权的任务总数 */
const activeTaskBadgeCount = computed(() =>
  tasks.value.filter(
    (t) =>
      t.status === 'running' ||
      t.status === 'planning' ||
      t.status === 'planned' ||
      (pendingCountByTask.value[t.id] ?? 0) > 0,
  ).length,
);

function onConnRetry(): void {
  void store.testConnection();
  store.openSettingsAt('api');
}

/** 任务模式统计块数据源:当前任务/全部任务累计 token(prompt + completion)。 */
const currentTaskTotalTokens = computed(() => {
  const u = currentTaskUsage.value;
  return u ? u.prompt_tokens + u.completion_tokens : 0;
});
const globalTaskTotalTokens = computed(() => {
  const u = globalTaskUsage.value;
  return u ? u.prompt_tokens + u.completion_tokens : 0;
});

</script>

<template>
  <!-- 顶部:品牌 + Token 状态区 -->
  <div class="sv-side-head">
    <div class="sv-brand">
      <img class="logo" src="/logo.png" alt="Kedai" draggable="false" />
      <h1>KEDAI</h1>
      <span class="sv-supreme sm" aria-hidden="true" />
      <button
        v-if="connColor === 'fail'"
        type="button"
        class="sv-conn sv-conn-action sv-ml-auto"
        title="连接失败，点击重测并打开 API 连接设置"
        @click="onConnRetry"
      >
        <span class="dot" :class="connColor" />
        {{ connLabel }}
      </button>
      <span v-else class="sv-conn sv-ml-auto">
        <span class="dot" :class="connColor" />
        {{ connLabel }}
      </span>
      <!-- 抽屉关闭键:仅移动端显示(桌面端由 CSS 隐藏) -->
      <button
        class="sv-sidebar-close"
        title="收起角色库"
        aria-label="收起角色库"
        @click="store.sidebarOpen = false"
      >✕</button>
    </div>

    <!-- 侧栏只放累计用量；上下文、本轮和命中率统一由聊天顶栏展示。 -->
    <div class="sv-tokens two">
      <template v-if="appMode === 'task'">
        <div class="sv-token-cell">
          <span class="sv-supreme pink" />
          <div>
            <b class="sv-tnum">{{ currentTaskTotalTokens.toLocaleString() }}</b>
            <span>当前任务累计</span>
          </div>
        </div>
        <div class="sv-token-cell">
          <span class="sv-supreme pink-deep" />
          <div>
            <b class="sv-tnum">{{ globalTaskTotalTokens.toLocaleString() }}</b>
            <span>全部任务累计</span>
          </div>
        </div>
      </template>
      <template v-else>
        <div class="sv-token-cell">
          <span class="sv-supreme pink" />
          <div>
            <b class="sv-tnum">{{ sessionTotalTokens.toLocaleString() }}</b>
            <span>本会话累计</span>
          </div>
        </div>
        <div class="sv-token-cell">
          <span class="sv-supreme pink-deep" />
          <div>
            <b class="sv-tnum">{{ globalTotalTokens.toLocaleString() }}</b>
            <span>全局累计</span>
          </div>
        </div>
      </template>
    </div>
  </div>

  <!-- 顶层模式切换:角色扮演 / 任务 -->
  <div class="sv-appmode">
    <button
      :class="{ active: appMode === 'roleplay' }"
      title="角色扮演模式:与角色进行沉浸式对话与文学创作"
      @click="store.setAppMode('roleplay')"
    >
      <span class="sv-appmode-idx sv-tnum">01</span>角色扮演
    </button>
    <button
      :class="{ active: appMode === 'task' }"
      title="任务模式：下达目标，自动拆解计划并派子智能体执行"
      @click="store.setAppMode('task')"
    >
      <span class="sv-appmode-idx sv-tnum">02</span>任务
      <span
        v-if="activeTaskBadgeCount > 0"
        class="sv-appmode-badge sv-tnum"
        :title="`有 ${activeTaskBadgeCount} 个运行中或待处理任务`"
      >{{ activeTaskBadgeCount }}</span>
    </button>
  </div>
</template>

<style scoped>
.sv-conn-action {
  border: 0;
  background: transparent;
  padding: 0;
  font: inherit;
  cursor: pointer;
  text-decoration: underline;
  text-underline-offset: 2px;
}
.sv-conn-action:hover {
  color: var(--sv-red);
}
.sv-appmode-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 16px;
  height: 16px;
  margin-left: var(--space-1);
  padding: 0 var(--space-1);
  background: var(--sv-red);
  color: var(--sv-white);
  font-size: var(--text-2xs);
  font-weight: 800;
  line-height: 1;
}
@media (max-width: 1099px) and (min-width: 768px) {
  .sv-brand { gap: var(--space-1-5); }
  .sv-brand .sv-supreme.sm { display: none; }
}
/* V4 移动端抽屉精简:底栏已承载「01 对话 · 02 任务」,隐藏抽屉内重复模式切换并压扁遥测条 */
@media (max-width: 767px) {
  .sv-side-head {
    padding: var(--space-3) var(--space-4) var(--space-2-5);
  }
  .sv-appmode { display: none; }
  .sv-tokens {
    margin-top: var(--space-2-5);
  }
  .sv-token-cell {
    padding: var(--space-1-5) var(--space-2-5);
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
  }
  .sv-token-cell .sv-supreme { display: none; }
  .sv-token-cell > div {
    display: flex;
    align-items: baseline;
    gap: var(--space-1-5);
  }
  .sv-token-cell b { font-size: var(--text-xs); }
  .sv-token-cell span { margin-top: 0; font-size: 10px; }
}
</style>
