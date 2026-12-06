<script setup lang="ts">
// 侧栏任务历史（C-2A，2026-10-25；原 Sidebar 659-684）。
// 两个根节点（标题 + 列表）保持为 .sv-task-scroll 的直接子项，避免包一层 div 破坏
// UIP-4 的单滚动区 flex 布局；删除走 useTaskActions 的单一出口。
import { computed, ref } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import { useTaskActions } from '../../composables/useTaskActions';
import { useTaskToolAuth } from '../../composables/useTaskToolAuth';
import { taskStatusClass as statusClass, taskStatusLabel as statusLabel } from '../../taskStatus';
import type { TaskRecord } from '../../api';

const store = useAppStore();
const { tasks, currentTaskId } = storeToRefs(store);
const { removeTask } = useTaskActions();
const { pendingCountByTask } = useTaskToolAuth();

type FilterTab = 'all' | 'active' | 'attention' | 'done';
const filterTab = ref<FilterTab>('all');
const query = ref('');

function pendingAuthCount(taskId: string): number {
  return pendingCountByTask.value[taskId] ?? 0;
}

function needsAttention(t: TaskRecord): boolean {
  return t.status === 'planned' || pendingAuthCount(t.id) > 0;
}

const filteredTasks = computed(() => {
  const kw = query.value.trim().toLowerCase();
  return tasks.value.filter((t) => {
    if (filterTab.value === 'active' && t.status !== 'running' && t.status !== 'planning') return false;
    if (filterTab.value === 'attention' && !needsAttention(t)) return false;
    if (
      filterTab.value === 'done' &&
      t.status !== 'done' &&
      t.status !== 'partial' &&
      t.status !== 'error' &&
      t.status !== 'ended'
    ) {
      return false;
    }
    if (kw && !t.title.toLowerCase().includes(kw) && !(t.workspace ?? '').toLowerCase().includes(kw)) {
      return false;
    }
    return true;
  });
});

function startNewTask(): void {
  store.clearSelectedTask();
  if (typeof window !== 'undefined' && window.innerWidth <= 767) store.closeSidebar();
}
function onSelectTask(id: string): void {
  void store.selectTask(id);
  if (typeof window !== 'undefined' && window.innerWidth <= 767) store.closeSidebar();
}
</script>

<template>
  <div class="sv-task-list-head sv-task-list-head-row">
    <span>任务历史</span>
    <button
      type="button"
      class="sv-btn ghost sv-btn-sm sv-task-new-btn"
      title="回到主画布新建任务(清空当前历史选中)"
      @click="startNewTask"
    >＋ 新建</button>
  </div>
  <div class="sv-task-list">
    <div v-if="store.taskListError" class="sv-feedback err sv-task-list-err" role="alert">
      <span>{{ store.taskListError }}</span>
      <button type="button" class="sv-btn ghost sv-btn-sm" @click="store.loadTasks()">重试</button>
    </div>
    <div v-if="tasks.length > 0" class="sv-task-filter">
      <input
        v-model="query"
        class="sv-input sv-task-filter-input"
        placeholder="筛选任务或工作区…"
        spellcheck="false"
      />
      <div class="sv-task-filter-tabs" role="tablist" aria-label="任务状态筛选">
        <button type="button" class="sv-task-filter-tab" :class="{ on: filterTab === 'all' }" @click="filterTab = 'all'">全部</button>
        <button type="button" class="sv-task-filter-tab" :class="{ on: filterTab === 'active' }" @click="filterTab = 'active'">执行中</button>
        <button type="button" class="sv-task-filter-tab" :class="{ on: filterTab === 'attention' }" @click="filterTab = 'attention'">待处理</button>
        <button type="button" class="sv-task-filter-tab" :class="{ on: filterTab === 'done' }" @click="filterTab = 'done'">已结束</button>
      </div>
    </div>
    <button
      v-for="t in filteredTasks"
      :key="t.id"
      class="sv-task-item"
      :class="{ active: t.id === currentTaskId }"
      @click="onSelectTask(t.id)"
    >
      <span :key="t.status" class="sv-supreme xs sv-dot-flash" :class="statusClass(t.status)" />
      <span class="sv-task-item-title">{{ t.title }}</span>
      <span
        v-if="pendingAuthCount(t.id) > 0"
        class="sv-task-auth-pill sv-tnum"
        :title="`该任务有 ${pendingAuthCount(t.id)} 项工具调用等待确认`"
      >待确认 {{ pendingAuthCount(t.id) }}</span>
      <span class="sv-task-item-meta">{{ statusLabel(t.status) }}</span>
      <span class="sv-task-item-del" title="删除任务" @click.stop="removeTask(t)">✕</span>
    </button>
    <p v-if="tasks.length > 0 && filteredTasks.length === 0" class="sv-task-list-empty">
      没有匹配当前筛选条件的任务
    </p>
    <div v-if="tasks.length === 0" class="sv-empty-geo sm mb10">
      <span class="sq black" />
      <span class="diag" />
    </div>
    <p v-if="tasks.length === 0" class="sv-task-list-empty">
      暂无任务，输入目标创建第一个任务
    </p>
    <p v-if="tasks.length === 0" class="sv-task-list-empty-hint">
      01 写目标 · 02 展开执行设置 · 03 创建并执行
    </p>
  </div>
</template>

<style scoped>
.sv-task-list-head-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2);
}
.sv-task-new-btn {
  min-height: 24px;
  padding: 0 var(--space-2);
  font-size: var(--text-2xs);
}
.sv-task-list-err {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2);
  margin-bottom: var(--space-2);
}
.sv-task-filter {
  display: flex;
  flex-direction: column;
  gap: var(--space-1-5);
  margin-bottom: var(--space-2);
}
.sv-task-filter-input {
  width: 100%;
  min-height: 30px;
  padding: var(--space-1) var(--space-2);
  font-size: var(--text-xs);
}
.sv-task-filter-tabs {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1);
}
.sv-task-filter-tab {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: var(--space-1) var(--space-1-5);
  border: var(--bw-thin) solid var(--sv-line);
  background: transparent;
  color: var(--sv-ink-dim);
  font-size: var(--text-2xs);
  line-height: 1.2;
  cursor: pointer;
}
.sv-task-filter-tab.on {
  border-color: var(--sv-ink);
  background: var(--sv-ink);
  color: var(--sv-white);
}
.sv-task-auth-pill {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  padding: 0 var(--space-1-5);
  border: var(--bw-thin) solid var(--sv-red);
  background: var(--sv-pink-light);
  color: var(--sv-red-deep);
  font-size: var(--text-2xs);
  line-height: 1.2;
  font-weight: 700;
}
.sv-task-list-empty,
.sv-task-list-empty-hint {
  text-align: center;
}
.sv-task-list-empty-hint {
  margin: var(--space-1) 0 0;
  font-size: var(--text-xs);
  line-height: var(--lh-body);
  color: var(--sv-ink-faint);
}
.sv-task-list .sv-empty-geo.sm {
  justify-content: center;
  margin-left: auto;
  margin-right: auto;
}
</style>
