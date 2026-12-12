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

/** 本任务是否处于单任务覆盖态（TMSHOW-L2/L3：null = 跟随设置页默认） */
const isOverridden = computed(() => taskTranscriptOverride.value !== null);

/** 按钮提示文案：激活项注明来源（本任务覆盖 vs 跟随默认） */
function modeTitle(m: TranscriptMode): string {
  const base = TRANSCRIPT_MODE_TITLES[m];
  if (requestedMode.value !== m) return base;
  return isOverridden.value ? `${base}（本任务已单独覆盖）` : `${base}（跟随默认）`;
}

/** 全量角标（一行总览：思考 N · 工具 N · bash N） */
const totalBadge = computed(() => formatTraceCounts(countTrace(taskTrace.value)));

/** 写本任务覆盖（设置页的默认档不在这里改） */
function pickMode(next: TranscriptMode): void {
  store.setTaskTranscriptMode(next);
}

/** 恢复跟随设置页默认档（TMSHOW-L2：删单任务覆盖键并清内存态） */
function resetToDefault(): void {
  store.setTaskTranscriptMode(null);
}
</script>

<template>
  <div class="sv-transcript-bar">
    <div
      class="sv-transcript-modes"
      :class="{ overridden: isOverridden }"
      role="group"
      aria-label="执行过程显示档位"
    >
      <button
        v-for="m in TRANSCRIPT_MODES"
        :key="m"
        type="button"
        class="sv-transcript-mode"
        :class="{ active: requestedMode === m }"
        :aria-pressed="requestedMode === m"
        :title="modeTitle(m)"
        @click="pickMode(m)"
      >
        {{ TRANSCRIPT_MODE_LABELS[m] }}
      </button>
    </div>
    <button
      v-if="isOverridden"
      type="button"
      class="sv-transcript-reset"
      :title="`当前仅本任务覆盖为「${TRANSCRIPT_MODE_LABELS[requestedMode]}」，点击恢复跟随设置页默认（${TRANSCRIPT_MODE_LABELS[taskTranscriptMode]}）`"
      @click="resetToDefault"
    >
      跟随默认
    </button>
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
  position: relative;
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
/* TMSHOW-L3：本任务已单独覆盖时，在激活档位右上角缀 5px 原色圆点区分「覆盖中」与「跟随默认」 */
.sv-transcript-modes.overridden .sv-transcript-mode.active::after {
  content: '';
  position: absolute;
  top: var(--space-1);
  right: 0;
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: var(--sv-accent);
}
.sv-transcript-reset {
  min-height: var(--control-h-sm);
  padding: 0 var(--space-2);
  border: 1px solid var(--sv-line);
  border-radius: var(--radius-xs);
  background: transparent;
  color: var(--sv-ink-dim);
  font: 500 var(--text-xs)/var(--lh-ui) var(--font-reading-body);
  white-space: nowrap;
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease-standard), color var(--dur-fast) var(--ease-standard), border-color var(--dur-fast) var(--ease-standard);
}
.sv-transcript-reset:hover {
  background: var(--sv-pink-light);
  border-color: var(--sv-accent);
  color: var(--sv-ink);
}
@media (max-width: 767px) {
  .sv-transcript-mode { min-width: 44px; min-height: 44px; }
  .sv-transcript-reset { min-height: 44px; }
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
