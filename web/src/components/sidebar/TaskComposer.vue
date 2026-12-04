<script setup lang="ts">
// 任务模式「下达目标」+ 执行设置（C-2A，2026-10-25；原 Sidebar 553-657）。
// 表单草稿存当前应用内存，切模式不丢；创建与执行仍走 store action。工作区画像 debounce 探测随组件
// 生命周期清理，避免侧栏重建后留下悬空请求。
import { computed, ref, watch } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import { MODE_LABELS, TASK_AUTHORIZATION_TIER_LABELS } from '../../api/labels';
import { projectHintTitle, projectKindLabel } from '../../utils/workspaceProfile';
import TaskModeSelect from '../TaskModeSelect.vue';
import TaskFlowSelect from '../TaskFlowSelect.vue';
import TaskConnectionSelect from '../TaskConnectionSelect.vue';
import TaskAuthorizationSelect from '../TaskAuthorizationSelect.vue';
import { useTaskAttachments } from '../../composables/useTaskAttachments';
import { taskAuthorizationTierState } from '../../composables/useTaskAuthorizationTier';
import { useComposerDraftsStore } from '../../stores/composerDrafts';
import { formatAttachmentSize, useTaskWorkspace } from '../../composables/useTaskWorkspace';
import { showToast } from '../../composables/useFeedback';

const props = withDefaults(defineProps<{
  /** 主画布空态已展示居中发起台时让位折叠，避免同屏双输入框与双主按钮冲突 */
  yieldToStage?: boolean;
}>(), {
  yieldToStage: false,
});

const manualExpand = ref(false);
const collapsed = computed(() => props.yieldToStage && !manualExpand.value);
watch(() => props.yieldToStage, (yielding) => {
  if (yielding) manualExpand.value = false;
});

const store = useAppStore();
const { appMode, executors } = storeToRefs(store);
/** 待上传附件队列(ATTACH-1):用户没选中任务时先在这里攒着 */
const taskAttachments = useTaskAttachments();
const authTier = taskAuthorizationTierState();
const pendingFileInput = ref<HTMLInputElement | null>(null);
const dragOver = ref(false);

const drafts = useComposerDraftsStore();
const taskTitle = computed({ get: () => drafts.taskDraft.title, set: (title: string) => drafts.setTaskDraft({ title }) });
/** 所选执行者库 id(空 = 通用执行者)。执行者与角色扮演角色卡解耦,不再列 characters。 */
const executorId = computed({ get: () => drafts.taskDraft.executorId, set: (executorId: string) => drafts.setTaskDraft({ executorId }) });
const creatingTask = computed({ get: () => drafts.taskDraft.creating, set: (creating: boolean) => drafts.setTaskDraft({ creating }) });

/** 任务工作区(CODE-1;空 = 未绑定,任务在草稿目录工作)。绑定即冻结:创建期后端
 *  canonical 化并校验(不存在 / 指向数据目录 → 400 中文原因原样上屏)。 */
const workspacePath = computed({ get: () => drafts.taskDraft.workspace, set: (workspace: string) => drafts.setTaskDraft({ workspace }) });
const {
  canPickDir,
  wsHintVisible,
  recentWorkspacesShown,
  rememberWorkspace,
  pickWorkspaceDir,
  wsProfile,
  wsProbeError,
} = useTaskWorkspace(workspacePath);

/** 「执行设置」折叠行摘要:展示模式 + 授权档位 + 工作区/执行者,防粘性配置盲跑。 */
const taskSettingsSummary = computed(() => {
  const mode = MODE_LABELS[store.taskRunMode] ?? store.taskRunMode;
  const auth = TASK_AUTHORIZATION_TIER_LABELS[authTier.value] ?? authTier.value;
  const ws = workspacePath.value.trim();
  if (ws) {
    const seg = ws.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || ws;
    return `${mode} · ${auth} · ${seg}`;
  }
  const executor = executorId.value
    ? executors.value.find((e) => e.id === executorId.value)?.name ?? '自定义执行者'
    : '通用执行者';
  return `${mode} · ${auth} · ${executor}`;
});

function pickPendingFiles(): void {
  taskAttachments.dismissError();
  pendingFileInput.value?.click();
}

function onPendingFilesPicked(e: Event): void {
  const input = e.target as HTMLInputElement;
  const files = Array.from(input.files ?? []);
  input.value = '';
  if (files.length > 0) taskAttachments.enqueue(files);
}

function onComposerKeydown(e: KeyboardEvent): void {
  if ((e.ctrlKey || e.metaKey) && e.key === 'Enter' && !e.isComposing) {
    e.preventDefault();
    void createAndRun();
  }
}

function onComposerPaste(e: ClipboardEvent): void {
  const files = Array.from(e.clipboardData?.files ?? []);
  if (files.length > 0) taskAttachments.enqueue(files);
}

function onComposerDrop(e: DragEvent): void {
  dragOver.value = false;
  const files = Array.from(e.dataTransfer?.files ?? []);
  if (files.length > 0) taskAttachments.enqueue(files);
}

/** 原生目录选择(仅桌面 Tauri 渲染该按钮;取消返回 null = 不改动输入) */
async function pickWorkspace(): Promise<void> {
  try {
    await pickWorkspaceDir();
  } catch (err) {
    showToast(`选择目录失败：${(err as Error).message}`, 'error');
  }
}

/** 待上传附件的展示大小(与任务详情附件清单同口径) */
const pendingSize = formatAttachmentSize;

/** 新建并立即执行 */
async function createAndRun(): Promise<void> {
  const originalTitle = taskTitle.value;
  const t = originalTitle.trim();
  if (!t || creatingTask.value) return;
  creatingTask.value = true;
  const ws = workspacePath.value.trim();
  try {
    const task = await store.createTask(t, executorId.value || undefined, ws || undefined);
    if (ws) rememberWorkspace(ws);
    if (taskTitle.value === originalTitle) taskTitle.value = '';
    // 待上传附件必须在**起跑之前**刷上去(ATTACH-1):目标文本在 run 起点组装,
    // 晚一步传的附件这一轮就进不了注入段,模型看不到。失败不阻断执行——附件没上去
    // 不该让任务跑不起来,但错误留在 composable 的 lastError 里由侧栏显示。
    await taskAttachments.flushPending(task.id);
    await store.runTask(task.id);
  } catch (err) {
    showToast(`创建任务失败：${(err as Error).message}`, 'error');
  } finally {
    creatingTask.value = false;
  }
}

// 任务模式进入时拉执行者库(下拉数据源);失败仅记错误,不影响创建任务(可选通用执行者)
watch(
  () => appMode.value,
  (m) => {
    if (m === 'task' && executors.value.length === 0) void store.loadExecutors();
  },
  { immediate: true },
);
</script>

<template>
  <!-- 让位态(P1-1):主画布空态已展示完整发起台时，侧栏默认折叠冗余大输入框，专注承载任务历史 -->
  <div v-if="collapsed" class="sv-task-yield">
    <div class="sv-task-yield-copy">
      <span class="sv-task-yield-label">主画布发起台就绪</span>
      <span class="sv-task-yield-state" :title="taskSettingsSummary">{{ taskSettingsSummary }}</span>
    </div>
    <button
      type="button"
      class="sv-btn ghost sv-btn-sm sv-task-yield-toggle"
      title="在侧栏展开快捷下达表单"
      @click="manualExpand = true"
    >快捷表单</button>
  </div>
  <!-- 下达目标:首屏主件;执行设置收进 <details>,收起时仍显示当前模式/执行者 -->
  <div v-else class="sv-task-new">
    <div class="sv-task-new-title">
      <span>下达目标</span>
      <button
        v-if="yieldToStage"
        type="button"
        class="sv-btn ghost sv-btn-sm sv-task-yield-close"
        title="收起侧栏表单，回到主画布发起台"
        @click="manualExpand = false"
      >收起</button>
    </div>
    <p class="sv-task-new-lede">写清楚要交付什么；执行设置可稍后改。</p>
    <textarea
      v-model="taskTitle"
      class="sv-input sv-task-new-input"
      :class="{ 'is-dragover': dragOver }"
      rows="4"
      placeholder="描述要完成的任务（Ctrl+Enter 创建并执行，支持粘贴/拖拽文件作附件）…"
      spellcheck="false"
      @keydown="onComposerKeydown"
      @paste="onComposerPaste"
      @dragover.prevent="dragOver = true"
      @dragleave="dragOver = false"
      @drop.prevent="onComposerDrop"
    />
    <div class="sv-task-new-bar">
      <button
        type="button"
        class="sv-btn ghost sv-btn-sm sv-task-new-attach"
        title="给即将创建的新任务添加附件(不会误传给已选中的历史任务)"
        :disabled="creatingTask"
        @click="pickPendingFiles"
      >＋ 附件</button>
      <button
        class="sv-btn primary sv-task-new-submit"
        title="创建并立即执行(Ctrl+Enter)"
        :disabled="creatingTask || !taskTitle.trim()"
        @click="createAndRun"
      >
        {{ creatingTask ? '创建中…' : '▶ 创建并执行' }}
      </button>
    </div>
    <input
      ref="pendingFileInput"
      type="file"
      multiple
      class="hidden"
      @change="onPendingFilesPicked"
    />

    <!-- 待上传附件(ATTFIX-6):未选中任务时导入的文件此前完全不可见、不可移除。
         这里是它们唯一的可见面;创建任务时由 createAndRun 一并刷上去。 -->
    <div v-if="taskAttachments.pendingFiles.value.length > 0" class="sv-pending-list">
      <div class="sv-pending-head">
        <span class="sv-pending-title">将随任务提交的附件</span>
        <button
          class="sv-btn ghost sv-btn-sm"
          :title="'清空待上传的 ' + taskAttachments.pendingFiles.value.length + ' 个附件'"
          :disabled="creatingTask"
          @click="taskAttachments.clearPending()"
        >清空附件</button>
      </div>
      <ul class="sv-pending-items">
        <li
          v-for="p in taskAttachments.pendingFiles.value"
          :key="p.localId"
          class="sv-pending-attachment"
        >
          <span class="sv-pending-name" :title="p.file.name">{{ p.file.name }}</span>
          <span class="sv-pending-size sv-tnum">{{ pendingSize(p.file.size) }}</span>
          <button
            type="button"
            class="sv-btn ghost sv-btn-sm sv-pending-remove"
            :title="`移除「${p.file.name}」`"
            :disabled="creatingTask"
            @click="taskAttachments.removePending(p.localId)"
          >移除</button>
        </li>
      </ul>
    </div>

    <details class="sv-task-advanced">
      <summary class="sv-task-advanced-summary">
        <span class="sv-task-advanced-label">执行设置</span>
        <span class="sv-task-advanced-state">{{ taskSettingsSummary }}</span>
        <span class="sv-task-advanced-caret" aria-hidden="true">▾</span>
      </summary>
      <div class="sv-task-advanced-body">
        <!-- 执行模式(批次 4 六模式;独立子组件,选择持久化在 task store) -->
        <TaskModeSelect />
        <!-- 绑定流程(二维批次 5a;仅自定义流程模式可见,空 = 跟随当前流程) -->
        <TaskFlowSelect />
        <!-- 逐任务选用连接(B 批 B1;与执行模式无关,故六模式都可见,空 = 跟随设置的默认连接) -->
        <TaskConnectionSelect />
        <!-- 三档授权(2026-11-06;逐步/工作区内/自动,缺省工作区内 = 旧行为) -->
        <TaskAuthorizationSelect />
        <!-- 执行者(独立执行者库;与角色扮演角色卡解耦,故不列 characters) -->
        <div class="sv-inp-row">
          <select v-model="executorId" class="sv-select" title="选择任务执行者">
            <option value="">执行者：通用执行者</option>
            <option v-for="e in executors" :key="e.id" :value="e.id">
              执行者：{{ e.name }}
            </option>
          </select>
          <button
            type="button"
            class="sv-btn ghost sv-btn-sm"
            title="管理执行者（新建/编辑/删除）"
            @click="store.openTaskExecutors()"
          >管理</button>
        </div>
        <!-- 工作区(CODE-1;可选,空 = 未绑定,任务在草稿目录工作;绑定即冻结) -->
        <div class="sv-inp-row sv-ws-row">
          <input
            v-model="workspacePath"
            class="sv-input"
            placeholder="工作区:项目目录绝对路径"
            title="工作区:项目目录绝对路径(可选);留空 = 未绑定,任务在草稿目录内工作"
            spellcheck="false"
            :disabled="creatingTask"
          />
          <button
            v-if="canPickDir"
            class="sv-btn ghost sv-btn-sm"
            title="从本机选择项目目录"
            :disabled="creatingTask"
            @click="pickWorkspace"
          >选择…</button>
          <button
            v-if="workspacePath"
            class="sv-btn ghost sv-btn-sm"
            title="清空工作区(将创建为未绑定任务)"
            :disabled="creatingTask"
            @click="workspacePath = ''"
          >清空</button>
        </div>
        <div v-if="recentWorkspacesShown.length > 0 && !workspacePath" class="sv-ws-recent">
          <span class="sv-note">最近：</span>
          <button
            v-for="p in recentWorkspacesShown"
            :key="p"
            class="sv-ws-recent-item"
            :title="p"
            @click="workspacePath = p"
          >{{ p }}</button>
        </div>
        <!-- 工作区画像(CODE-4):探测到项目类型才渲染;未命中不占位(不把「没有」渲染成噪音) -->
        <div
          v-if="wsProfile && wsProfile.detected.length > 0"
          class="sv-ws-profile"
        >
          <span
            v-for="h in wsProfile.detected"
            :key="`${h.kind}:${h.marker}`"
            class="sv-tag sv-tag-muted"
            :title="projectHintTitle(h.kind, h.marker, h.suggested_command)"
          >{{ projectKindLabel(h.kind) }} · {{ h.suggested_command }}</span>
          <span
            v-if="wsProfile.truncated"
            class="sv-note"
            title="子目录过多,仅扫描了前若干个子目录——结果可能不全"
          >(未扫全)</span>
        </div>
        <!-- 探测失败:把后端中文原因原样上屏(与创建时的 400 同一套文案,前端不另造) -->
        <p v-else-if="wsProbeError" class="sv-note sv-ws-hint">{{ wsProbeError }}</p>
        <p v-if="wsHintVisible" class="sv-note sv-ws-hint">
          编码能力包已启用：未绑定工作区的任务将在任务草稿目录内工作。
        </p>
      </div>
    </details>
  </div>
</template>

<style scoped>
/* 工作区行(CODE-1;UIP-2):输入框占满剩余宽度;窄栏下整行可折行,
   输入框保 170px 下限——让 placeholder 完整可读优先于一行塞下全部控件 */
.sv-ws-row {
  flex-wrap: wrap;
  row-gap: var(--space-1-5);
}
.sv-ws-row .sv-input {
  flex: 1 1 170px;
  min-width: 170px;
}
.sv-ws-recent {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-1-5);
  margin-top: var(--space-1-5);
}
.sv-ws-recent-item {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  padding: 1px var(--space-1-5);
  font-size: 11px;
  line-height: 1.2;
  background: transparent;
  border: var(--bw-thin) solid var(--sv-line-strong);
  color: var(--sv-ink-soft);
  cursor: pointer;
}
.sv-ws-recent-item:hover {
  border-color: var(--sv-ink);
  color: var(--sv-ink);
}
.sv-ws-hint {
  margin-top: var(--space-1-5);
}
/* 工作区画像(CODE-4):chips 与「(未扫全)」留痕同排;宽度不够时换行 */
.sv-ws-profile {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-1-5);
  margin-top: var(--space-1-5);
}

/* ===== UIQ-4:任务下达区(首屏主件) =====
   本节是 .sv-task-new 的**唯一 CSS 所有者**：原先全局 task.css 里还有一份基础块，
   与 Sidebar scoped 覆盖值不同且实际生效的是后者；C-2A 把基础属性一并收进本组件，
   全局块已删除（只保留 task.css 里跨组件的 .sv-task-new 后代布局规则）。 */
.sv-task-new {
  padding: var(--space-4) 0 var(--space-3);
  border-bottom: var(--bw) solid var(--sv-ink);
}
.sv-task-new-title {
  display: flex;
  align-items: center;
  gap: var(--space-1-5);
  font-size: var(--text-2xs);
  font-weight: 800;
  letter-spacing: 0.16em;
  margin-bottom: var(--space-2);
  color: var(--sv-ink-soft);
}
.sv-task-new-title::before {
  content: '';
  width: 8px;
  height: 8px;
  background: var(--sv-ink-supreme);
  display: inline-block;
}
.sv-task-new-lede {
  margin: 0 0 var(--space-2-5);
  font-size: var(--text-xs);
  line-height: var(--lh-body);
  color: var(--sv-ink-faint);
}
.sv-task-new-input {
  width: 100%;
  min-height: 96px;
  resize: vertical;
  border: var(--bw) solid var(--sv-ink);
  background: var(--sv-white);
  padding: var(--space-3);
  font-family: var(--font-body);
  font-size: var(--text-sm);
  line-height: var(--lh-body);
  outline: none;
}
.sv-task-new-input:focus,
.sv-task-new-input:focus-visible {
  border-color: var(--sv-ink);
  box-shadow: inset 0 3px 0 0 var(--sv-red);
}
.sv-task-new-input.is-dragover {
  border-style: dashed;
  border-color: var(--sv-red);
}
.sv-task-new-bar {
  display: flex;
  align-items: stretch;
  gap: var(--space-2);
  margin-top: var(--space-2-5);
}
.sv-task-new-bar .sv-task-new-attach {
  flex: none;
  width: auto;
  margin-top: 0;
  min-height: 44px;
}
.sv-task-new-bar .sv-task-new-submit {
  flex: 1;
  width: auto;
  min-height: 44px;
  margin-top: 0;
}
.sv-task-advanced {  margin-top: var(--space-3);
  border-top: 1px solid var(--sv-line);
}
.sv-task-advanced-summary {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  min-height: var(--control-h-sm);
  padding: var(--space-2) 0;
  cursor: pointer;
  list-style: none;
  font-size: var(--text-xs);
  color: var(--sv-ink);
}
.sv-task-advanced-summary::-webkit-details-marker { display: none; }
.sv-task-advanced-label { flex: none; font-weight: 800; letter-spacing: 0.08em; }
.sv-task-advanced-state {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--sv-ink-faint);
}
.sv-task-advanced-caret {
  flex: none;
  color: var(--sv-ink-faint);
  transition: transform var(--dur-fast) var(--ease-standard);
}
.sv-task-advanced[open] .sv-task-advanced-caret { transform: rotate(180deg); }
.sv-task-advanced-body {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  padding: var(--space-1) 0 var(--space-2-5);
}
/* ===== UIFIX-8:四行控件等高 =====
   改前四行白框高矮不齐,四个成因各自独立:
   ① 模式下拉是 column flex 的**直接子项**,继承了 panels.css 的 `flex: 1`
      (即 basis 0%),而 flex-basis 在纵轴上压过 `height: var(--control-h)`,
      高度只剩内容最小高,比其余三项矮一截;
   ② 连接下拉多包了一层匿名 div(结构与其它的 .sv-inp-row 不一致);
   ③ 执行者行的「管理」按钮是 sv-btn-sm(34px),与同排 40px 的 select 不等高;
   ④ 工作区行用 `flex: 1 1 170px`(basis 170px),与其余 `flex: 1`(basis 0)不同源。

   修法逐条对应:下面第一条钉死「本区的直接子项一律不参与拉伸」,② 在
   TaskConnectionSelect 里拆掉匿名 div,③ 由本节末尾把行内小按钮抬到控件档,
   ④ **保留不动**——那两条 170px 是 UIP-2 的回归网(sidebarTaskLayout.test.ts 用
   正则钉住),窄栏折行不裁字优先于四行绝对一致。 */
.sv-task-advanced-body > * { flex: none; }
/* 行内小按钮与同排下拉同档高度(34px → 40px)。不改 padding:sv-btn-sm 的紧凑
   左右内边距是有意的,只把高度补齐;居中交给 inline-flex 而不是靠行高。 */
.sv-task-advanced-body .sv-inp-row .sv-btn-sm {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: var(--control-h);
}
.sv-ws-recent-item { font-size: var(--text-xs); }

/* ===== 待上传附件(ATTFIX-6) =====
   块本身是「提交前确认」的可见面,故贴着「创建并执行」放;队列为空时整块不渲染。 */
.sv-pending-list {
  margin-top: var(--space-2);
  padding: var(--space-2);
  border: var(--bw-thin) dashed var(--sv-line-strong);
}
.sv-pending-head {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin-bottom: var(--space-1-5);
}
.sv-pending-title {
  flex: 1;
  min-width: 0;
  font-size: var(--text-2xs);
  font-weight: 800;
  letter-spacing: 0.08em;
  color: var(--sv-ink-soft);
}
.sv-pending-items {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  margin: 0;
  padding: 0;
  list-style: none;
}
.sv-pending-attachment {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  font-size: var(--text-xs);
}
.sv-pending-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sv-pending-size {
  flex: none;
  color: var(--sv-ink-faint);
  font-variant-numeric: tabular-nums;
}
.sv-pending-attachment .sv-btn { flex: none; }
.sv-task-yield {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  padding: var(--space-3-5) var(--space-3);
  border-bottom: var(--bw) solid var(--sv-ink);
}
.sv-task-yield-copy {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  min-width: 0;
}
.sv-task-yield-label {
  font-size: var(--text-xs);
  font-weight: 800;
  color: var(--sv-ink);
  letter-spacing: 0.06em;
}
.sv-task-yield-state {
  font-size: var(--text-2xs);
  color: var(--sv-ink-faint);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sv-task-yield-toggle { flex: none; white-space: nowrap; }
.sv-task-yield-close { margin-left: auto; }
</style>
