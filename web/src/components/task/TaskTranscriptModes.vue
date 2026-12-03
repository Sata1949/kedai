<script setup lang="ts">
// 执行过程三档切换条（TMSHOW-2 渲染 / UIFIX-8 抽为常驻表头件）。
//
// 为什么独立成组件：档位条原先埋在 TaskTranscript 内部，上面还隔着标题、状态矩阵、
// 批准区、主 Agent 分工卡——一滚就消失，用户看不到自己正在看哪一档，也点不到切换。
// UIFIX-8 把它提到 TaskStatusPanel 的 sticky 表头里，与任务身份同屏常驻。
//
// **职责边界**：这里只管「用户选了哪一档」与计数角标。降级判定（轨迹为空回退档 1）
// 仍留在 TaskTranscript 的 `mode`——那个才是「实际渲染哪一档」，两者刻意不同源：
// 回退若写回选择，持久化的档位会在空轨迹任务上被洗掉。
//
// **档位来源**（TMSHOW-3）：本任务覆盖优先，未覆盖跟随设置页默认档。写入只改本任务的
// 覆盖键，不改设置页的默认——「这个任务用压缩看」与「我以后都默认压缩」是两件事。
import { computed } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import {
  countTrace,
  formatTraceCounts,
  requestedTranscriptMode,
  TRANSCRIPT_MODE_LABELS,
  TRANSCRIPT_MODES,
  TRANSCRIPT_MODE_TITLES,
  type TranscriptMode,
} from '../../utils/taskTranscript';

const store = useAppStore();
const { taskTrace, taskTranscriptOverride, taskTranscriptMode } = storeToRefs(store);

/** 用户选择的档位（分段控件高亮用；不跟着降级走） */
const requestedMode = computed<TranscriptMode>(() =>
  requestedTranscriptMode(taskTranscriptOverride.value, taskTranscriptMode.value),
);

/** 全量角标（一行总览：思考 N · 工具 N · bash N） */
const totalBadge = computed(() => formatTraceCounts(countTrace(taskTrace.value)));

/** 写本任务覆盖（设置页的默认档不在这里改） */
function pickMode(next: TranscriptMode): void {
  store.setTaskTranscriptMode(next);
}
</script>

<template>
  <div class="sv-transcript-bar">
    <div class="sv-transcript-modes" role="group" aria-label="执行过程显示档位">
      <button
        v-for="m in TRANSCRIPT_MODES"
        :key="m"
        type="button"
        class="sv-transcript-mode"
        :class="{ active: requestedMode === m }"
        :aria-pressed="requestedMode === m"
        :title="TRANSCRIPT_MODE_TITLES[m]"
        @click="pickMode(m)"
      >
        {{ TRANSCRIPT_MODE_LABELS[m] }}
      </button>
    </div>
    <span v-if="totalBadge" class="sv-transcript-badge">{{ totalBadge }}</span>
  </div>
</template>

<style scoped>
/* 档位条：与任务台既有控件同高（VIS 纪律：移动端 44px 触达，桌面 32px）。
   外层不再自带下边距——它住在 sticky 表头里，间距归表头的 padding。 */
.sv-transcript-bar {
  display: flex;
  align-items: center;
  gap: var(--space-3);
}
.sv-transcript-modes {
  display: inline-flex;
  gap: var(--space-2);
}
.sv-transcript-mode {
  min-height: var(--control-h-sm);
  padding: var(--space-1) var(--space-2);
  border: 0;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--sv-ink-dim);
  font: 500 var(--text-sm)/var(--lh-ui) var(--font-reading-body);
  white-space: nowrap;
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease-standard), color var(--dur-fast) var(--ease-standard);
}
.sv-transcript-mode:hover { background: var(--sv-pink-light); }
.sv-transcript-mode.active { border-bottom-color: var(--sv-accent); color: var(--sv-ink); font-weight: 650; }
@media (max-width: 767px) {
  .sv-transcript-mode { min-width: 44px; min-height: 44px; }
}
.sv-transcript-badge {
  margin-left: auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font: 500 var(--text-xs)/var(--lh-ui) var(--font-reading-body);
  font-variant-numeric: tabular-nums;
  color: var(--sv-ink-faint);
}
</style>
