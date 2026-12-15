<script setup lang="ts">
// 任务头 / 状态矩阵 / 工作区与画像（C-2A，2026-10-25；原 TaskBoard 733-819）。
//
// 只做展示与"当前任务"级操作（执行/停止/删除）；数据由父组件传入详情，
// 执行动作统一走 useTaskActions（与 Sidebar 任务历史共用）。
import { computed, ref } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import { useTaskActions } from '../../composables/useTaskActions';
import { taskStatusClass as statusClass, taskStatusLabel as statusLabel } from '../../taskStatus';
import { badgeFlowSource } from '../../utils/flowNodeBadges';
import { callableFlows } from '../../utils/flowCallStats';
import { projectHintTitle, projectKindLabel } from '../../utils/workspaceProfile';
import { FLOW_MODE_LABELS, MODE_LABELS, TASK_AUTHORIZATION_TIER_LABELS } from '../../api/labels';
import type { TaskDetail, TaskRunMode } from '../../api';
import TitleText from '../TitleText.vue';

const props = defineProps<{
  /** 当前任务详情（父级已做 v-if 判空） */
  detail: TaskDetail;
  /** planning / running */
  running: boolean;
}>();

const store = useAppStore();
const { currentTaskUsage, agentFlowLibrary, taskToolPolicy, taskToolAllowlist } = storeToRefs(store);
const { runCurrent, stopCurrent, removeTask } = useTaskActions();

const task = computed(() => props.detail.task);
const taskMode = computed<TaskRunMode>(() => task.value.task_mode ?? 'legacy');
const taskModeLabel = computed(() => MODE_LABELS[taskMode.value]);
const isPlanned = computed(() => task.value.status === 'planned');
const isTerminal = computed(() =>
  task.value.status === 'done' ||
  task.value.status === 'partial' ||
  task.value.status === 'error' ||
  task.value.status === 'ended',
);
function scrollToApproval(): void {
  const el = document.querySelector<HTMLElement>('.sv-task-approve');
  el?.scrollIntoView({ behavior: 'smooth', block: 'start' });
}

/** 工具授权档位(2026-11-06):新任务恒有值;旧任务为 null/缺省 = 改动前的规则,
 *  此时不渲染该格(不把「旧行为」渲染成一行噪音)。 */
const taskAuthTier = computed(() => task.value.tool_authorization ?? null);
const taskAuthTierLabel = computed(() =>
  taskAuthTier.value ? TASK_AUTHORIZATION_TIER_LABELS[taskAuthTier.value] : '',
);
/** AUTHTIER-L2：策略为 allowlist 时即使授权档选「自动」也不放开白名单之外的工具，显式提示避免困惑 */
const taskAllowlistActive = computed(() => taskToolPolicy.value === 'allowlist');
const taskAllowlistCount = computed(() => taskToolAllowlist.value.length);
const taskAllowlistTitle = computed(() =>
  taskAllowlistCount.value > 0
    ? `当前任务工具策略为白名单模式，即使授权档位为「自动」也仅允许：${taskToolAllowlist.value.join('、')}`
    : '当前任务工具策略为白名单模式且白名单为空，即使授权档位为「自动」也不下发工具',
);

/** 当前任务累计 token(prompt + completion;由任务详情 usage_total 带出) */
const taskTotalTokens = computed(() => {
  const u = currentTaskUsage.value;
  return u ? u.prompt_tokens + u.completion_tokens : 0;
});

/**
 * 当前任务用的流程名(二维批次 5a):绑定流程后显示其名称,未绑定显示「跟随当前流程」。
 * 流程名从**快照**里查(与徽标同一份编排),快照缺失时才用当前库/流程 id 兜底。
 */
const taskFlowLabel = computed<string | null>(() => {
  if (taskMode.value !== 'custom') return null;
  const boundId = task.value.flow_id;
  if (!boundId) return '跟随当前流程';
  const source = badgeFlowSource(props.detail.flow_snapshot, agentFlowLibrary.value);
  const name = source?.flows.find((f) => f.id === boundId)?.name;
  return name && name.trim() ? name : boundId;
});

/**
 * 对比模式的实际可调用集(二维批次 7b 收口):名单 ∩ 冻结闭包 − 根流程,**与后端运行期
 * 取用同一口径**(`utils/flowCallStats::callableFlows`,对齐 `flow_call::callable_ids`)。
 */
const compareCallable = computed(() => {
  if (taskMode.value !== 'custom') return null;
  const ids = task.value.flow_ids ?? [];
  if (ids.length === 0) return null;
  const source = badgeFlowSource(props.detail.flow_snapshot, agentFlowLibrary.value);
  return source ? callableFlows(ids, source.flows, source.rootId) : null;
});

/** 对比模式徽标:有快照按实际可调用集显示，否则回退名单条数。 */
const taskCompareLabel = computed<string | null>(() => {
  if (taskMode.value !== 'custom') return null;
  const ids = task.value.flow_ids ?? [];
  if (ids.length === 0) return null;
  const declared = new Set(ids.map((s) => s.trim()).filter((s) => s !== '')).size;
  const callable = compareCallable.value;
  const head = FLOW_MODE_LABELS.compare;
  if (callable === null) return `${head} · 可调用 ${declared} 个流程`;
  const base = `${head} · 可调用 ${callable.length} 个流程`;
  const missing = declared - callable.length;
  return missing > 0 ? `${base}(名单 ${declared} 个,${missing} 个本轮不可用)` : base;
});

/** 对比模式徽标的悬停说明:列出本轮**实际**可调用流程名(取不到名则退回 id) */
const taskCompareTitle = computed<string>(() => {
  const head =
    `${FLOW_MODE_LABELS.compare}模式:根流程照常执行,名单内流程作为工具释放给流程节点,由模型在工具循环里自主调用并取回成果`;
  const callable = compareCallable.value;
  if (!callable || callable.length === 0) return head;
  const names = callable
    .slice(0, 6)
    .map((f) => f.name?.trim() || f.id || '')
    .filter((n) => n !== '');
  const more = callable.length > names.length ? ` 等 ${callable.length} 个` : '';
  return `${head}。本轮可调用:${names.join('、')}${more}`;
});

/** 任务工作区(CODE-1):创建期冻结的 canonical 绝对路径;未绑定为 null/空 → 该行不渲染 */
const taskWorkspace = computed(() => task.value.workspace ?? '');
/** 工作区画像(CODE-4):后端在详情读取时实时探测;未绑定/旧服务端为 null → 该行不渲染 */
const taskWorkspaceProfile = computed(() => props.detail.workspace_profile ?? null);
/** 复制成功的短暂回执(1.5s 自动复位;失败保持原文案,不虚报「已复制」) */
const workspaceCopied = ref(false);
async function copyWorkspacePath(): Promise<void> {
  const p = taskWorkspace.value;
  if (!p) return;
  try {
    await navigator.clipboard.writeText(p);
    workspaceCopied.value = true;
    setTimeout(() => (workspaceCopied.value = false), 1500);
  } catch {
    // 剪贴板不可用(权限/非安全上下文):不做任何声称成功的改文案
  }
}
</script>

<template>
  <!-- 常驻表头(UIFIX-8):任务身份 + 状态矩阵 + 档位切换同块 sticky。
       之前只有标题区 sticky,档位条埋在 TaskTranscript 内部随内容滚走——用户看不到
       自己正在看哪一档,想切档还得先滚回去。合块后三者同屏常驻。 -->
  <div class="sv-task-sticky">
    <div class="sv-task-head">
      <div class="sv-task-head-copy">
        <span class="sv-task-head-kicker">任务详情</span>
        <h2 class="sv-task-head-title"><TitleText :text="task.title" /></h2>
      </div>
      <div class="sv-task-head-actions">
        <button
          v-if="isPlanned"
          class="sv-btn primary sv-btn-sm"
          title="前往审批区批准或修订计划"
          @click="scrollToApproval"
        >↓ 去审批</button>
        <button
          v-else-if="!running && isTerminal"
          class="sv-btn ghost sv-btn-sm"
          title="清空当前进度与结果并从头重跑(需确认)"
          @click="runCurrent(true)"
        >↺ 重跑</button>
        <button
          v-else-if="!running"
          class="sv-btn primary sv-btn-sm"
          title="执行(重新)此任务"
          @click="runCurrent(false)"
        >▶ 执行</button>
        <button
          v-else
          class="sv-btn sv-btn-sm stop"
          title="停止执行"
          @click="stopCurrent"
        >■ 停止</button>
        <button
          class="sv-btn ghost sv-btn-sm"
          title="删除任务"
          @click="removeTask(task)"
        >删除</button>
      </div>
    </div>

    <!-- 状态矩阵:状态 / 模式 / 流程 / 累计 token;错误单独成行,不混进矩阵 -->
    <div class="sv-task-status-line">
      <span class="sv-tag sv-task-status-tag" :class="statusClass(task.status)">
        状态：{{ statusLabel(task.status) }}
      </span>
      <span class="sv-tag sv-task-status-tag" title="任务执行模式(批次 4 六模式)">模式：{{ taskModeLabel }}</span>
      <!-- 工具授权档位(2026-11-06):创建时随任务冻结;旧任务无此字段,不占一格 -->
      <span
        v-if="taskAuthTier"
        class="sv-tag sv-task-status-tag"
        title="工具授权档位(创建时冻结):逐步 = 写/执行类工具逐条确认;工作区内 = 区内自动放行、越界转确认;自动 = 任务策略内全部执行,屏幕/输入类仍拒"
      >授权：{{ taskAuthTierLabel }}</span>
      <span
        v-if="taskAllowlistActive"
        class="sv-tag sv-task-status-tag sv-task-allowlist-tag"
        :title="taskAllowlistTitle"
      >受白名单限制（仅 {{ taskAllowlistCount }} 个工具）</span>
      <!-- 本任务用的流程(二维批次 5a):绑定流程显示其名,未绑定显示「跟随当前流程」。
           名字取自任务快照(与徽标同一份编排),故跑完任务后再改流程这里也不会变 -->
      <span
        v-if="taskFlowLabel"
        class="sv-tag sv-task-status-tag"
        title="本任务绑定/使用的流程(绑定即冻结:创建时的编排;未绑定 = 跟随当前流程)"
      >流程：{{ taskFlowLabel }}</span>
      <span
        v-else
        class="sv-tag sv-task-status-tag"
        title="非自定义流程任务按执行模式自身的编排运行"
      >流程：按模式编排</span>
      <!-- 对比模式(二维批次 7b):根流程照常执行,名单内流程额外作为 run_flow 工具
           释放给宽松节点,由模型自主调用、取回成果。数字按**本轮实际**可调用集显示 -->
      <span
        v-if="taskCompareLabel"
        class="sv-tag sv-task-status-tag"
        :title="taskCompareTitle"
      >{{ taskCompareLabel }}</span>
      <span class="sv-task-usage sv-task-status-tag">
        累计 token：<b>{{ taskTotalTokens.toLocaleString() }}</b>
      </span>
    </div>

    <!-- 执行过程档位(步骤 / 全消息 / 压缩):由父级注入 TaskTranscriptModes。
         用插槽而不是直接 import,是为了让本面板保持「只展示任务状态」的职责边界——
         档位偏好属于执行过程的渲染配置,不是任务状态的一部分。 -->
    <div v-if="$slots.modes" class="sv-task-sticky-modes">
      <slot name="modes" />
    </div>
  </div>

  <div v-if="task.error" class="sv-task-error" role="alert">{{ task.error }}</div>

  <!-- 工作区(CODE-1):创建期冻结;未绑定不显示该行(不把「没有」渲染成一行噪音) -->
  <div v-if="taskWorkspace" class="sv-task-workspace">
    <span class="sv-note">工作区：</span>
    <span class="sv-task-workspace-path" :title="taskWorkspace">{{ taskWorkspace }}</span>
    <button
      class="sv-btn ghost sv-btn-sm"
      title="复制工作区路径"
      @click="copyWorkspacePath"
    >{{ workspaceCopied ? '已复制' : '复制' }}</button>
  </div>
  <!-- 工作区画像(CODE-4):只读展示,后端实时探测;未命中不渲染 -->
  <div
    v-if="taskWorkspaceProfile && taskWorkspaceProfile.detected.length > 0"
    class="sv-task-workspace-profile"
  >
    <span
      v-for="h in taskWorkspaceProfile.detected"
      :key="`${h.kind}:${h.marker}`"
      class="sv-tag sv-tag-muted"
      :title="projectHintTitle(h.kind, h.marker, h.suggested_command)"
    >{{ projectKindLabel(h.kind) }} · {{ h.suggested_command }}</span>
    <span
      v-if="taskWorkspaceProfile.truncated"
      class="sv-note"
      title="子目录过多,仅扫描了前若干个子目录——结果可能不全"
    >(未扫全)</span>
  </div>
</template>

<style scoped>
/* 工作区行(CODE-1):状态行下方一行;长路径单行省略(完整值在 title 与复制里),
   复制按钮固定宽度不参与压缩。样式纪律同下:只写 scoped、只复用既有令牌。 */
.sv-task-workspace {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin: 0 0 var(--space-5);
}
.sv-task-workspace .sv-btn {
  flex: none;
}
.sv-task-workspace-path {
  flex: 1; /* UIP-10:与「复制」键同行时吃掉余量,长路径走省略号而不顶出按钮 */
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
  color: var(--sv-ink-soft, #666);
}

/* 工作区画像行(CODE-4):与工作区行同段、更轻;chips 由全局 .sv-tag 提供外观 */
.sv-task-workspace-profile {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-1-5);
  margin: calc(-1 * var(--space-3-5)) 0 var(--space-5);
}

/* 常驻表头保留实色。标题可换行，状态与档位保持紧凑，尽量不挤占步骤的视口。 */
.sv-task-sticky {
  position: sticky;
  top: 0;
  z-index: 2;
  padding: var(--space-1-5) 0 var(--space-2);
  border-top: var(--bw-thin) solid var(--sv-line-strong);
  border-bottom: 1px solid var(--sv-line);
  background: var(--sv-paper);
}
.sv-task-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2) var(--space-4);
  margin-bottom: var(--space-2);
}
.sv-task-head-copy { flex: 1; min-width: 0; }
.sv-task-head-kicker {
  color: var(--sv-ink-faint);
  font: 550 var(--text-xs)/var(--lh-ui) var(--font-reading-body);
  letter-spacing: .06em;
}
.sv-task-head-title {
  margin: var(--space-1) 0 0;
  font: 650 var(--text-xl)/var(--lh-tight) var(--font-reading-body);
  line-break: strict;
  overflow-wrap: anywhere;
  text-wrap: balance;
}
.sv-task-head-actions { display: flex; gap: var(--space-2); flex: none; }
.sv-task-head-actions .sv-btn { min-height: var(--control-h-sm); }
.sv-task-head-actions .ghost, .sv-task-head-actions .stop {
  border: var(--bw-hair) solid var(--sv-line-strong);
  background: var(--sv-surface-elevated);
  box-shadow: none;
}
.sv-task-head-actions .stop { border-color: var(--sv-red-deep); color: var(--sv-red-deep); }
.sv-task-status-line {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: var(--space-1) var(--space-3);
}
.sv-task-status-tag {
  display: inline;
  min-width: 0;
  max-width: 100%;
  margin: 0;
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--sv-ink-faint);
  font: 450 var(--text-sm)/var(--lh-ui) var(--font-reading-body);
  letter-spacing: normal;
  overflow-wrap: anywhere;
}
.sv-task-status-tag:first-child { color: var(--sv-ink); font-weight: 650; }
.sv-task-status-tag:first-child::before {
  content: '';
  display: inline-block;
  width: .45em;
  height: .45em;
  margin-inline-end: var(--space-1-5);
  background: var(--sv-ink-faint);
  vertical-align: .15em;
}
.sv-task-status-tag.active::before { background: var(--sv-yellow-deep); }
.sv-task-status-tag.done::before { background: var(--sv-green-deep); }
.sv-task-status-tag.error::before { background: var(--sv-red-deep); }
.sv-task-allowlist-tag { color: var(--sv-yellow-deep); font-weight: 550; }
.sv-task-usage { font-variant-numeric: lining-nums tabular-nums; }
.sv-task-usage b { margin-inline-start: .2em; font-weight: 650; color: var(--sv-ink); }
.sv-task-error { margin: 0 0 var(--space-5); }
.sv-task-sticky-modes { margin-top: var(--space-1); }

@media (max-width: 767px) {
  /* V4 压缩手机端常驻任务头至 ~114px:隐去冗余 kicker,标题限两行,元数据收为单行横滑条 */
  .sv-task-sticky { padding: var(--space-2) 0 var(--space-1-5); }
  .sv-task-head { flex-wrap: nowrap; align-items: flex-start; gap: var(--space-2); margin-bottom: var(--space-1-5); }
  .sv-task-head-kicker { display: none; }
  .sv-task-head-copy { flex: 1 1 0; min-width: 0; }
  .sv-task-head-title {
    margin: 0;
    font-size: var(--text-md);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .sv-task-head-actions { margin-inline-start: 0; gap: var(--space-1); flex: none; }
  .sv-task-head-actions .sv-btn { min-width: 36px; min-height: 34px; padding: 0 var(--space-2-5); }
  .sv-task-status-line {
    flex-wrap: nowrap;
    overflow-x: auto;
    scrollbar-width: none;
    gap: var(--space-2);
    white-space: nowrap;
  }
  .sv-task-status-line::-webkit-scrollbar { display: none; }
  .sv-task-status-tag { flex: none; font-size: var(--text-2xs); }
}
</style>
