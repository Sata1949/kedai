<script setup lang="ts">
// 任务执行过程三档显示(TMSHOW-2 渲染 / TMSHOW-3 档位偏好)。
//
// 三档:
//   档 1 `legacy`    —— 计划步骤时间线精修(状态色带 + 长结果折叠),不显示中间过程;
//   档 2 `full`      —— 扁平全消息时间线,每条轨迹独立成卡,按 seq 排序;
//   档 3 `condensed` —— 按 phase + step_index 分组,每组一张卡,组内折叠 + 分类计数角标。
//
// 数据来自 TMSHOW-1 的 `task_trace`(经 composables/useTaskTrace 加载,SSE 增量并入)。
// **降级路径**:轨迹为空(旧任务 / 无工具循环的模式)时档 2 / 档 3 自动回退档 1 布局
// 并显示一行说明——绝不出现一片空白的时间线(那会被误读成「加载失败」)。
// **档位来源**见下方「档位」小节:本任务覆盖优先,未覆盖跟随设置页默认。
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import { renderMarkdownCached } from '../../utils/markdownCache';
import { badgeFlowSource, planRowBadges, type NodeBadge } from '../../utils/flowNodeBadges';
import { taskStatusClass as statusClass, taskStatusLabel as statusLabel } from '../../taskStatus';
import {
  flattenTrace,
  formatTraceCounts,
  groupTrace,
  requestedTranscriptMode,
  resolveTranscriptMode,
  type TranscriptMode,
} from '../../utils/taskTranscript';
import { bufferLabel } from '../../utils/phaseLabel';
import { createVirtualListState } from '../../composables/useVirtualMessages';
import { ensureTranscriptMode } from '../../composables/useTaskTrace';
import TaskTraceItem from './TaskTraceItem.vue';
import TitleText from '../TitleText.vue';
import type { TaskDetail, TaskRunMode, TaskStep } from '../../api';

const props = defineProps<{
  detail: TaskDetail;
}>();

const store = useAppStore();
const {
  agentFlowLibrary,
  taskTrace,
  taskTraceTruncated,
  taskTraceLoading,
  taskTraceError,
  taskTranscriptOverride,
  taskTranscriptMode,
} = storeToRefs(store);

const taskMode = computed<TaskRunMode>(() => props.detail.task.task_mode ?? 'legacy');
const taskId = computed(() => props.detail.task.id);

// ===== 档位(TMSHOW-3:单任务覆盖优先,未覆盖跟随设置页默认) =====
/**
 * 用户**选择的**档位(分段控件高亮用)。
 *
 * 与下面的 `mode` 分开是必须的:降级只改「实际渲染哪一档」,不能回写用户选择——
 * 否则持久化的 full 在空轨迹任务上会被洗成 legacy,换个任务回来就丢了。
 */
const requestedMode = computed<TranscriptMode>(() =>
  requestedTranscriptMode(taskTranscriptOverride.value, taskTranscriptMode.value),
);
const hasTrace = computed(() => taskTrace.value.length > 0);
const degraded = computed(() => !hasTrace.value && requestedMode.value !== 'legacy');
/** 实际渲染的档位(降级判定与 `TaskExecutionPanel.stepViewActive` 共用同一个纯函数) */
const mode = computed<TranscriptMode>(() =>
  resolveTranscriptMode(taskTranscriptOverride.value, taskTranscriptMode.value, hasTrace.value),
);

// ===== 拉取 =====
/**
 * 首次挂载时若 store 里还没有本任务的轨迹,拉一次。
 * selectTask 也会拉(那才是主要入口);这里兜底「组件晚挂载 / 状态被清过」的情形。
 * 已有轨迹时不重拉——重复拉全量在长任务上是几 MB 的浪费。
 *
 * **档位覆盖无论如何都要读一次**:轨迹已在时不会走 `loadTaskTrace`,而组件可能刚被
 * 重新挂载(档 1 ↔ 档 2 切换、切走再切回同一任务)。少了这一句,用户的档位记忆会表现为
 * 「刷新后回到默认档」。
 */
function ensureTrace(): void {
  const id = taskId.value;
  if (!id) return;
  const hasRows = taskTrace.value.length > 0;
  if (hasRows) {
    ensureTranscriptMode(id);
    return;
  }
  void store.loadTaskTrace(id);
}
onMounted(ensureTrace);
watch(taskId, ensureTrace);

function retryLoad(): void {
  const id = taskId.value;
  if (id) void store.loadTaskTrace(id);
}

// ===== 档 1:计划步骤(原 TaskExecutionPanel 的步骤区语义原样保留)=====
interface RenderedStep {
  step: TaskStep;
  html: string;
  /** 结果是否超过折叠阈值(超过则默认收起) */
  collapsible: boolean;
}

/** 长结果折叠阈值(字符):超过即默认收起,由用户点开 */
const STEP_RESULT_COLLAPSE = 800;

const planRendered = computed<RenderedStep[]>(() =>
  (props.detail.task.plan ?? []).map((s) => ({
    step: s,
    html: s.result ? renderMarkdownCached(s.result) : '',
    collapsible: (s.result ?? '').length > STEP_RESULT_COLLAPSE,
  })),
);

/** 已展开的步骤下标(仅对那些超过阈值的步骤有意义) */
const expandedSteps = ref<Set<number>>(new Set());
function toggleStep(index: number): void {
  const next = new Set(expandedSteps.value);
  if (next.has(index)) next.delete(index);
  else next.add(index);
  expandedSteps.value = next;
}

/** 逐行编排徽标(下标与 plan 对齐;空数组 = 该行不显示),逻辑与原 TaskExecutionPanel 一致 */
const planBadges = computed<NodeBadge[][]>(() => {
  const rows = props.detail.task.plan ?? [];
  const source = badgeFlowSource(props.detail.flow_snapshot, agentFlowLibrary.value);
  if (taskMode.value !== 'custom' || !source) {
    return rows.map(() => []);
  }
  return rows.map((s) => planRowBadges(source.flows, source.rootId, s.node_id));
});

/** planned 态计划清单已渲染于批准区时隐藏步骤区(视觉去重;与批准区同口径) */
const plannedPlanHtml = computed(() => {
  if (props.detail.task.status !== 'planned' || taskMode.value !== 'plan') return '';
  const result = props.detail.task.result ?? '';
  return result ? renderMarkdownCached(result) : '';
});

/**
 * 档 1 是否渲染计划步骤区。
 *
 * **team 模式排除**:team 的步骤由 TaskExecutionPanel 的「主 Agent 分工」卡呈现
 * (按【主Agent-N】前缀分组),两处都渲染同一批 plan 行就是同一份内容出现两次
 * ——这是原 C-2A 拆分时用 `v-if`/`v-else-if` 保证的互斥关系,档 1 必须原样继承。
 * 档 2/3 没有这个问题(它们渲染的是轨迹,不是 plan)。
 */
const showPlan = computed(
  () =>
    (props.detail.task.plan ?? []).length > 0 &&
    !plannedPlanHtml.value &&
    taskMode.value !== 'team',
);
const planTitle = computed(() => (taskMode.value === 'custom' ? '流程步骤进度' : '计划步骤'));
// 部分完成仍有未交付内容，不算进「已完成」。
const completedPlanSteps = computed(() =>
  planRendered.value.filter(({ step }) => step.status === 'done').length,
);

// ===== 档 2:扁平时间线(>阈值时窗口化)=====
/**
 * 虚拟化阈值:超过这么多条才窗口化。
 *
 * 取值理由:一屏大约能显示 5~8 条轨迹卡;120 条是「用户已经开始滚很久」的量,
 * 低于这个数真实挂载的开销可以忽略,而窗口化本身有占位抖动。
 */
const VIRTUAL_THRESHOLD = 120;
/** 尾部常驻挂载条数(最新轨迹总在尾部,与聊天侧同口径) */
const VIRTUAL_TAIL_KEEP = 30;

const scrollArea = ref<HTMLElement | null>(null);

/**
 * 档 2 的窗口化状态。
 *
 * 行 id 用 `trace.seq`(数字):轨迹在任务内唯一且稳定,**不能用数组下标**——
 * 增量并入会让下标整体位移,窗口会跟着乱跳。
 */
/**
 * 档 2 的行序列。
 *
 * **必须过 `flattenTrace`**:store 里的数组通常已有序,但组件不能依赖上游的排序承诺
 * ——补拉帧与实时帧拼接、以及任何一次外部写入都可能让顺序失真,而「时间线顺序错乱」
 * 是用户第一眼就能看出、却极难自查的缺陷。`flattenTrace` 同时负责按 seq 去重。
 */
const fullRows = computed(() => flattenTrace(taskTrace.value));
const vmRows = computed(() => fullRows.value.map((t) => ({ id: t.seq, role: 'assistant' as const })));
const vmState = createVirtualListState({
  threshold: VIRTUAL_THRESHOLD,
  tailKeep: VIRTUAL_TAIL_KEEP,
  overscanPx: 900,
});

const vmEnabled = computed(() => vmState.isEnabled(vmRows.value.length));
/** 行 id → 下标映射:窗口判定要用(按数组引用记忆化,避免逐行重建) */
let orderOwner: unknown = null;
function syncOrderIfNeeded(): void {
  if (orderOwner === vmRows.value) return;
  orderOwner = vmRows.value;
  vmState.syncOrder(vmRows.value.map((r) => r.id));
}

const observedRows = new Map<number, HTMLElement>();
let observer: IntersectionObserver | null = null;

/** 行是否真实挂载:窗口外降级为等高占位 */
function rowActive(seq: number, index: number): boolean {
  syncOrderIfNeeded();
  return vmState.isActive(seq, index, vmRows.value.length, null);
}

function placeholderStyle(seq: number): { height: string } {
  return { height: `${vmState.placeholderHeight(seq, 'assistant')}px` };
}

/** 行元素登记(占位与真实行都登记;IO 据此上报进出缓冲区) */
function bindRow(seq: number, el: unknown): void {
  const prev = observedRows.get(seq);
  if (prev) {
    observer?.unobserve(prev);
    observedRows.delete(seq);
  }
  const target = el as HTMLElement | null;
  if (!target) return;
  target.dataset.kdVmId = `n:${seq}`;
  observedRows.set(seq, target);
  observer?.observe(target);
}

/**
 * IO 的 root 必须是**真正在滚的那个元素**。
 *
 * 任务详情区的滚动发生在 `.sv-task-detail`(全局 CSS `overflow-y: auto`),
 * 而 `.sv-transcript-scroll` 只是本组件的包裹 div、自己并不滚。若把 root 绑在包裹 div 上,
 * IntersectionObserver 会以「该 div 的可见区域」为观察窗口——它不随页面滚动变化,
 * 于是占位行永远等不到「进入视口」的上报,窗口化退化成「尾部 30 条 + 291 个死占位」。
 * 这里从包裹 div 向上找第一个可滚动的祖先,找不到才退回视口(root=null)。
 */
function resolveScrollRoot(el: HTMLElement | null): HTMLElement | null {
  let node: HTMLElement | null = el?.parentElement ?? null;
  while (node) {
    const style = getComputedStyle(node);
    if (/(auto|scroll)/.test(style.overflowY)) return node;
    node = node.parentElement;
  }
  return null; // 退回视口:整页滚动时 IO 默认行为正确
}

let alive = true;
let observerEpoch = 0;

function setupObserver(): void {
  observer?.disconnect();
  observer = null;
  if (!alive || typeof IntersectionObserver === 'undefined' || mode.value !== 'full' || !scrollArea.value) return;
  const boundTaskId = taskId.value;
  observer = new IntersectionObserver(
    (entries) => {
      if (!alive || taskId.value !== boundTaskId) return;
      for (const entry of entries) {
        const el = entry.target as HTMLElement;
        const seq = Number((el.dataset.kdVmId ?? '').replace('n:', ''));
        if (!Number.isFinite(seq)) continue;
        if (entry.isIntersecting) {
          vmState.markVisible(seq);
        } else if (vmState.visible.has(seq)) {
          vmState.markHidden(seq, el.offsetHeight || Math.round(entry.boundingClientRect.height));
        }
      }
    },
    { root: resolveScrollRoot(scrollArea.value), rootMargin: '900px 0px' },
  );
  for (const el of observedRows.values()) observer.observe(el);
}

/** ATTFIX-L8:await nextTick 后按 epoch 与存活态校验归属(taskId/mode/unmount 均推进 epoch) */
async function scheduleObserver(): Promise<void> {
  const epoch = ++observerEpoch;
  await nextTick();
  if (alive && epoch === observerEpoch) setupObserver();
}

/** 上提手动展开态(按 seq),避免虚拟滚动卸载行后把用户手动点开的卡片洗回折叠态 */
const traceExpandedOverride = ref<Map<number, boolean>>(new Map());
function isTraceExpanded(row: { seq: number; kind: string; content: string }): boolean {
  const custom = traceExpandedOverride.value.get(row.seq);
  if (custom !== undefined) return custom;
  return row.kind === 'reasoning' && row.content.length <= 600;
}
function toggleTraceItem(seq: number, row: { seq: number; kind: string; content: string }): void {
  const next = new Map(traceExpandedOverride.value);
  next.set(seq, !isTraceExpanded(row));
  traceExpandedOverride.value = next;
}

onMounted(() => {
  void scheduleObserver();
});

/** 档位由 legacy 切入 full 或 scrollArea 晚就位时自动重建观察器 */
watch([mode, scrollArea], () => {
  void scheduleObserver();
});

/** 切任务时整体重置窗口与展开态(旧任务的折叠/高度缓存对新任务无意义) */
watch(taskId, () => {
  vmState.reset();
  observedRows.clear();
  expandedSteps.value = new Set();
  expandedGroups.value = new Set();
  collapsedGroupsByUser.clear();
  traceExpandedOverride.value = new Map();
  observer?.disconnect();
  observer = null;
  void scheduleObserver();
});

// ===== 档 3:分组折叠 =====
/** 步骤名解析器(把 step 类阶段补上可读步骤名) */
function stepNameAt(index: number): string | null {
  return props.detail.task.plan?.[index]?.name ?? null;
}

const groups = computed(() => groupTrace(taskTrace.value, stepNameAt));

/** 已展开的组(最新一组默认自动展开,用户手动收起后尊重其选择) */
const expandedGroups = ref<Set<string>>(new Set());
const collapsedGroupsByUser = new Set<string>();
function toggleGroup(key: string): void {
  const next = new Set(expandedGroups.value);
  if (next.has(key)) {
    next.delete(key);
    collapsedGroupsByUser.add(key);
  } else {
    next.add(key);
    collapsedGroupsByUser.delete(key);
  }
  expandedGroups.value = next;
}
const isTaskActive = computed(
  () => props.detail.task.status === 'running' || props.detail.task.status === 'planning',
);
watch(
  () => groups.value[groups.value.length - 1]?.key,
  (latestKey, prevKey) => {
    // 初始打开/切换 condensed 档保持各组整齐收起；执行中增量推进到新分组时自动展开该组
    if (
      isTaskActive.value &&
      latestKey &&
      prevKey !== undefined &&
      latestKey !== prevKey &&
      !collapsedGroupsByUser.has(latestKey) &&
      !expandedGroups.value.has(latestKey)
    ) {
      const next = new Set(expandedGroups.value);
      next.add(latestKey);
      expandedGroups.value = next;
    }
  },
);

// ===== 「正在生成」活动指示(沿用 store 的流式缓冲) + 智能吸底 =====
const liveRaw = computed(() => {
  const entries = [...store.liveBuffers.entries()];
  if (entries.length === 1) return entries[0][1];
  const plan = props.detail.task.plan ?? [];
  const stepName = (i: number) => plan[i]?.name || null;
  return entries.map(([k, t]) => `【${bufferLabel(k, stepName)}】\n${t}`).join('\n\n');
});

const liveText = ref(liveRaw.value);
let liveTimer: ReturnType<typeof setTimeout> | null = null;
function followBottomIfNear(): void {
  const root = resolveScrollRoot(scrollArea.value);
  if (!root) return;
  const dist = root.scrollHeight - root.scrollTop - root.clientHeight;
  if (dist < 120) {
    root.scrollTop = root.scrollHeight;
  }
}
watch(liveRaw, (v) => {
  if (liveTimer) return;
  liveText.value = v;
  void nextTick(followBottomIfNear);
  liveTimer = setTimeout(() => {
    liveTimer = null;
    if (liveRaw.value !== liveText.value) {
      liveText.value = liveRaw.value;
      void nextTick(followBottomIfNear);
    }
  }, 100);
});
watch(() => fullRows.value.length, () => {
  void nextTick(followBottomIfNear);
});

onUnmounted(() => {
  alive = false;
  observerEpoch += 1;
  if (liveTimer) clearTimeout(liveTimer);
  observer?.disconnect();
  observer = null;
});
</script>
<template>
  <div class="sv-transcript" :data-mode="mode">
    <!-- 档位切换与轨迹总览已迁到常驻表头（UIFIX-8 的 TaskTranscriptModes）：它住在
         TaskStatusPanel 的 sticky 区，一滚不消失。本组件只回答「实际渲染哪一档」，
         用户选择（TMSHOW-3 的单任务覆盖）在那边写，这边只读。 -->

    <!-- 降级说明:轨迹为空时档 2/3 回退档 1,不让用户看到一片空白时间线 -->
    <div v-if="degraded" class="sv-transcript-note" role="status">
      本任务没有可展示的执行轨迹（旧任务或本次运行未产生工具调用），已回退为步骤视图。
    </div>

    <!-- 加载失败:与「没有轨迹」严格区分,给重试入口 -->
    <div v-if="taskTraceError" class="sv-transcript-error" role="alert">
      <span>执行轨迹加载失败：{{ taskTraceError }}</span>
      <button type="button" class="sv-btn ghost sv-btn-sm" @click="retryLoad">重试</button>
    </div>

    <!-- 窗口截断:更早的轨迹已被清理,如实告知 -->
    <div v-if="taskTraceTruncated" class="sv-transcript-note">
      轨迹保留窗口已清理更早的条目，以下为仍可回看的部分。
    </div>

    <!-- ===== 档 2:扁平全消息时间线 ===== -->
    <div v-if="mode === 'full'" class="sv-transcript-full">
      <div v-if="taskTraceLoading && !hasTrace" class="sv-transcript-note">正在加载执行轨迹…</div>
      <div ref="scrollArea" class="sv-transcript-scroll">
        <template v-for="(row, i) in fullRows" :key="row.seq">
          <!-- 占位与真实行**都必须登记** ref:占位 div 也要能被 IO 观察到,
               否则滚进占位区时没有任何元素上报「进入视口」,占位永远换不回真实条目
               (首轮实现漏了这一条,实测滚动后 items 恒为 30)。 -->
          <div
            v-if="vmEnabled && !rowActive(row.seq, i)"
            :ref="(el) => bindRow(row.seq, el)"
            :style="placeholderStyle(row.seq)"
            class="sv-transcript-placeholder"
          />
          <div v-else :ref="(el) => bindRow(row.seq, el)">
            <TaskTraceItem
              :trace="row"
              :step-name="stepNameAt"
              :expanded="isTraceExpanded(row)"
              @toggle="(seq) => toggleTraceItem(seq, row)"
            />
          </div>
        </template>
      </div>
    </div>

    <!-- ===== 档 3:按 phase + step_index 分组折叠 ===== -->
    <div v-else-if="mode === 'condensed'" class="sv-transcript-condensed">
      <div v-for="g in groups" :key="g.key" class="sv-transcript-group">
        <button
          type="button"
          class="sv-transcript-group-head"
          :aria-expanded="expandedGroups.has(g.key)"
          @click="toggleGroup(g.key)"
        >
          <span class="sv-transcript-caret" :class="{ open: expandedGroups.has(g.key) }" aria-hidden="true">▸</span>
          <span class="sv-transcript-group-label">{{ g.label }}</span>
          <span class="sv-transcript-group-count sv-tnum">{{ formatTraceCounts(g.counts) }}</span>
        </button>
        <div v-if="expandedGroups.has(g.key)" class="sv-transcript-group-body">
          <TaskTraceItem
            v-for="row in g.rows"
            :key="row.seq"
            :trace="row"
            :step-name="stepNameAt"
            :expanded="isTraceExpanded(row)"
            @toggle="(seq) => toggleTraceItem(seq, row)"
          />
        </div>
      </div>
    </div>

    <!-- 档 1：编号、名称、状态分列，长名称与流程徽标不占状态列。 -->
    <div v-if="mode === 'legacy' && showPlan" class="sv-transcript-steps">
      <div class="sv-task-plan-heading">
        <h3>{{ planTitle }}</h3>
        <span class="sv-task-plan-progress">
          <progress :value="completedPlanSteps" :max="planRendered.length" aria-hidden="true" />
          <span>{{ completedPlanSteps }} / {{ planRendered.length }} 已完成</span>
        </span>
      </div>
      <ol class="sv-task-plan-list" role="list">
        <li
          v-for="(rs, i) in planRendered"
          :key="i"
          class="sv-task-step"
          :class="statusClass(rs.step.status)"
        >
          <span class="sv-task-step-idx" aria-hidden="true">{{ String(i + 1).padStart(2, '0') }}</span>
          <div class="sv-task-step-body">
            <div class="sv-task-step-name">
              <span class="sv-task-step-title"><TitleText :text="rs.step.name" /></span>
              <span class="sv-task-step-status" :class="statusClass(rs.step.status)">{{ statusLabel(rs.step.status) }}</span>
            </div>
            <div v-if="planBadges[i].length" class="sv-task-step-badges">
              <span
                v-for="(badge, bi) in planBadges[i]"
                :key="bi"
                class="sv-tag sm flow-node-tag"
                :class="badge.kind"
              >{{ badge.text }}</span>
            </div>
            <div v-if="rs.step.goal" class="sv-task-step-goal">{{ rs.step.goal }}</div>
            <template v-if="rs.step.result">
              <div
                v-if="!rs.collapsible || expandedSteps.has(i)"
                class="sv-task-step-result"
                v-html="rs.html"
              />
              <button
                v-else
                type="button"
                class="sv-transcript-expand"
                @click="toggleStep(i)"
              >展开步骤结果（{{ rs.step.result.length }} 字）</button>
              <button
                v-if="rs.collapsible && expandedSteps.has(i)"
                type="button"
                class="sv-transcript-expand"
                @click="toggleStep(i)"
              >收起步骤结果</button>
            </template>
          </div>
        </li>
      </ol>
    </div>

    <!-- 正在生成:活动指示,三档都保留(它是「还在动」的证据,不是中间过程) -->
    <div v-if="liveText" class="sv-task-section sv-task-live">
      <div class="sv-task-section-title">正在生成</div>
      <div class="sv-task-live-text sv-stream-cursor">{{ liveText }}</div>
    </div>
  </div>
</template>

<style scoped>
.sv-transcript { display: block; }

/* 2026-11-06 长 token 折行:计划步骤的 name/goal/result 常含长 URL、Windows 路径或
   base64 片段;窄屏不折行会把整张步骤卡撑宽,右侧内容被 .sv-task-stage 裁掉。 */
.sv-transcript .sv-task-step-name,
.sv-transcript .sv-task-step-goal,
.sv-transcript .sv-task-step-result { overflow-wrap: anywhere; }

.sv-transcript-note {
  margin-bottom: var(--space-3);
  padding: var(--space-2) var(--space-3);
  border-left: 2px solid var(--sv-line-strong);
  background: var(--sv-surface-elevated);
  font-size: var(--text-xs);
  line-height: var(--lh-body);
  color: var(--sv-ink-dim);
}
.sv-transcript-error {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  margin-bottom: var(--space-3);
  padding: var(--space-2) var(--space-3);
  border-left: 2px solid var(--sv-red);
  background: var(--sv-white);
  font-size: var(--text-xs);
  color: var(--sv-ink);
}

.sv-transcript-scroll { max-height: none; }

/* 档 3 分组卡 */
.sv-transcript-group {
  border: var(--bw-thin) solid var(--sv-line-strong);
  background: var(--sv-white);
  margin-bottom: var(--space-2);
}
.sv-transcript-group-head {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  width: 100%;
  padding: var(--space-2-5) var(--space-3);
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.sv-transcript-group-label { flex: 1; min-width: 0; font-size: var(--text-sm); font-weight: 700; }
.sv-transcript-group-count { flex: none; font-size: var(--text-xs); color: var(--sv-ink-faint); }
.sv-transcript-caret {
  flex: none;
  font-size: var(--text-2xs);
  color: var(--sv-ink-faint);
  transition: transform var(--dur-fast) var(--ease-standard);
}
.sv-transcript-caret.open { transform: rotate(90deg); }
.sv-transcript-group-body { padding: 0 var(--space-3) var(--space-2); }

.sv-transcript-expand {
  padding: 0;
  border: 0;
  background: none;
  color: var(--sv-pink-dark);
  font-size: var(--text-xs);
  cursor: pointer;
}
.sv-transcript-expand:hover { text-decoration: underline; }

/* 步骤清单以发丝线分隔，只让正在执行的一行占用底色。 */
.sv-transcript-steps {
  --step-inline-inset: var(--space-4);
  --step-index-width: 2rem;
  font-family: var(--font-reading-body);
}
.sv-task-plan-heading {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: var(--space-2);
  padding: var(--space-3) var(--step-inline-inset) var(--space-3) 0;
  border-bottom: var(--bw-hair) solid var(--sv-line);
}
.sv-task-plan-heading h3 { margin: 0; font: 650 var(--text-lg)/var(--lh-tight) var(--font-reading-body); }
.sv-task-plan-progress {
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
  color: var(--sv-ink-faint);
  font-size: var(--text-sm);
  font-variant-numeric: lining-nums tabular-nums;
  white-space: nowrap;
}
.sv-task-plan-progress progress {
  width: calc(var(--space-8) + var(--space-4));
  height: var(--space-1);
  appearance: none;
  border: 0;
  background: var(--sv-line);
}
.sv-task-plan-progress progress::-webkit-progress-bar { background: var(--sv-line); }
.sv-task-plan-progress progress::-webkit-progress-value { background: var(--sv-green-deep); }
.sv-task-plan-progress progress::-moz-progress-bar { background: var(--sv-green-deep); }
.sv-task-plan-list { list-style: none; margin: 0; padding: 0; }
.sv-task-plan-list .sv-task-step {
  display: grid;
  grid-template-columns: var(--step-index-width) minmax(0, 1fr);
  align-items: baseline;
  gap: var(--space-2);
  margin: 0;
  padding: var(--space-3) var(--step-inline-inset);
  border: 0;
  border-bottom: var(--bw-hair) solid var(--sv-line);
  background: transparent;
}
.sv-task-plan-list .sv-task-step::before { content: none; }
.sv-task-plan-list .sv-task-step.active {
  background: color-mix(in srgb, var(--sv-yellow) 12%, var(--sv-surface-elevated));
  box-shadow: inset 3px 0 0 var(--sv-yellow-deep);
}
.sv-task-plan-list .sv-task-step-idx {
  width: auto;
  height: auto;
  display: block;
  background: none;
  color: var(--sv-ink-faint);
  font: 600 var(--text-md)/var(--lh-ui) var(--font-reading-body);
  font-variant-numeric: lining-nums tabular-nums;
}
.sv-task-plan-list .active .sv-task-step-idx { color: var(--sv-yellow-deep); }
.sv-task-plan-list .sv-task-step-name {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: baseline;
  gap: var(--space-2);
  font: 620 1rem/var(--lh-ui) var(--font-reading-body);
  line-break: strict;
}
.sv-task-step-title { min-width: 0; overflow-wrap: anywhere; text-wrap: pretty; }
.sv-task-step-status {
  color: var(--sv-ink-faint);
  font: 550 var(--text-sm)/var(--lh-ui) var(--font-reading-body);
  white-space: nowrap;
  text-align: end;
}
.sv-task-step-status.active { color: var(--sv-yellow-deep); }
.sv-task-step-status.done { color: var(--sv-green-deep); }
.sv-task-step-status.error { color: var(--sv-red-deep); }
.sv-task-step-status.partial { color: var(--sv-yellow-deep); }
.sv-task-step-badges { display: flex; flex-wrap: wrap; gap: var(--space-1); margin-block-start: var(--space-1); }
.sv-task-plan-list .sv-task-step-goal {
  margin-block-start: var(--space-1);
  font-size: var(--text-base);
  line-height: var(--lh-body);
  text-wrap: pretty;
}
.sv-task-plan-list .sv-task-step-result { font-size: var(--text-sm); line-height: var(--lh-body); }
@media (max-width: 767px) {
  .sv-transcript-steps { --step-inline-inset: var(--space-2); --step-index-width: 1.5rem; }
  .sv-task-plan-list .sv-task-step-name { font-size: var(--text-md); }
}

/* 自定义流程的运行态节点徽标(遗留.md IFW-5;C-2A 时在 TaskExecutionPanel,C-2A→TMSHOW-2
   随计划步骤模板一并迁入本文件 = CSS 单一所有者)。与画布节点卡片的 .flow-tag 同一套
   配色语义(层级灰、严格虚线、子流程实底粉、成果粉线、停用淡),但类名独立——
   那边 scoped 到 AgentFlowNodeCard,跨组件复用会被样式隔离挡掉。 */
.flow-node-tag.level {
  border-color: transparent;
  color: var(--sv-ink-faint);
}
.flow-node-tag.strict {
  border-style: dashed;
  color: var(--sv-ink-dim);
}
.flow-node-tag.sub {
  border-color: var(--sv-pink-dark);
  background: var(--sv-pink-light);
  color: var(--sv-ink);
}
.flow-node-tag.out {
  border-color: var(--sv-pink-dark);
  color: var(--sv-pink-dark);
  font-weight: 700;
}
.flow-node-tag.off {
  border-color: var(--sv-ink-faint);
  color: var(--sv-ink-faint);
}
</style>
