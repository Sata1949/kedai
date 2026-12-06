<script setup lang="ts">
// 任务台空态（主画布主发起台，P1-1 收敛后）：
// 直接在主画布完成目标输入、附件队列管理、执行模式点选与全部执行设置（模式/流程/连接/授权/执行者/工作区），
// 桌面空态下左侧 TaskComposer 自动让位，消除双输入框同步跳字与主按钮冲突。
import { computed, ref, watch } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import { MODE_LABELS } from '../../api/labels';
import type { TaskRunMode } from '../../api';
import { useComposerDraftsStore } from '../../stores/composerDrafts';
import { useTaskAttachments } from '../../composables/useTaskAttachments';
import { formatAttachmentSize, useTaskWorkspace } from '../../composables/useTaskWorkspace';
import { projectHintTitle, projectKindLabel } from '../../utils/workspaceProfile';
import { showToast } from '../../composables/useFeedback';
import TaskFlowSelect from '../TaskFlowSelect.vue';
import TaskConnectionSelect from '../TaskConnectionSelect.vue';
import TaskAuthorizationSelect from '../TaskAuthorizationSelect.vue';

const store = useAppStore();
const { appMode, executors } = storeToRefs(store);
const drafts = useComposerDraftsStore();
const taskAttachments = useTaskAttachments();

const taskTitle = computed({
  get: () => drafts.taskDraft.title,
  set: (title: string) => drafts.setTaskDraft({ title }),
});
const executorId = computed({
  get: () => drafts.taskDraft.executorId,
  set: (executorId: string) => drafts.setTaskDraft({ executorId }),
});
const workspacePath = computed({
  get: () => drafts.taskDraft.workspace,
  set: (workspace: string) => drafts.setTaskDraft({ workspace }),
});
const creatingTask = computed({
  get: () => drafts.taskDraft.creating,
  set: (creating: boolean) => drafts.setTaskDraft({ creating }),
});

const {
  canPickDir,
  wsHintVisible,
  recentWorkspacesShown,
  rememberWorkspace,
  pickWorkspaceDir,
  wsProfile,
  wsProbeError,
} = useTaskWorkspace(workspacePath);

const fileInput = ref<HTMLInputElement | null>(null);
const dragOver = ref(false);
const submitError = ref('');

const MODE_ORDER: TaskRunMode[] = ['legacy', 'solo', 'multi', 'plan', 'team', 'custom'];

/** 附件区或提交失败错误统一呈现(避免静默吞错) */
const visibleError = computed(() => submitError.value || taskAttachments.lastError.value || '');

function openTaskHistory(): void {
  store.openSidebar();
}

async function pickWorkspace(): Promise<void> {
  submitError.value = '';
  try {
    await pickWorkspaceDir();
  } catch (err) {
    const msg = `选择目录失败：${(err as Error).message}`;
    submitError.value = msg;
    showToast(msg, 'error');
  }
}

function pickFiles(): void {
  taskAttachments.dismissError();
  fileInput.value?.click();
}

function onFilesPicked(e: Event): void {
  const input = e.target as HTMLInputElement;
  const files = Array.from(input.files ?? []);
  input.value = '';
  if (files.length > 0) taskAttachments.enqueue(files);
}

function onPaste(e: ClipboardEvent): void {
  const files = Array.from(e.clipboardData?.files ?? []);
  if (files.length > 0) taskAttachments.enqueue(files);
}

function onDrop(e: DragEvent): void {
  dragOver.value = false;
  const files = Array.from(e.dataTransfer?.files ?? []);
  if (files.length > 0) taskAttachments.enqueue(files);
}

function onKeydown(e: KeyboardEvent): void {
  if ((e.ctrlKey || e.metaKey) && e.key === 'Enter' && !e.isComposing) {
    e.preventDefault();
    void createAndRun();
  }
}

async function createAndRun(): Promise<void> {
  const originalTitle = taskTitle.value;
  const t = originalTitle.trim();
  if (!t || creatingTask.value) return;
  creatingTask.value = true;
  submitError.value = '';
  const ws = workspacePath.value.trim();
  try {
    const task = await store.createTask(t, executorId.value || undefined, ws || undefined);
    if (ws) rememberWorkspace(ws);
    if (taskTitle.value === originalTitle) taskTitle.value = '';
    await taskAttachments.flushPending(task.id);
    await store.runTask(task.id);
  } catch (err) {
    const msg = `创建任务失败：${(err as Error).message}`;
    submitError.value = msg;
    showToast(msg, 'error');
  } finally {
    creatingTask.value = false;
  }
}

watch(
  () => appMode.value,
  (m) => {
    if (m === 'task' && executors.value.length === 0) void store.loadExecutors();
  },
  { immediate: true },
);
</script>

<template>
  <div class="sv-task-empty fill">
    <div class="sv-task-start">
      <div class="sv-task-start-grid">
        <div class="sv-task-start-copy">
          <div class="sv-task-start-kicker">
            <span class="sq" />任务工作台<span class="sv-task-start-kicker-en">WORKBENCH</span>
          </div>
          <h2 class="sv-task-start-title">把目标交给 Kedai</h2>
          <p class="sv-task-start-desc">
            直接在这里写下要完成的任务，粘贴或拖入参考文件<span class="sv-task-desktop-hotkey">，按 Ctrl+Enter 立即开跑</span>。
          </p>

          <div class="sv-task-hero-composer">
            <textarea
              v-model="taskTitle"
              class="sv-input sv-task-hero-input"
              :class="{ 'is-dragover': dragOver }"
              rows="4"
              placeholder="例如：先分析 web/ 和 server-rs/ 的性能与状态机问题，再输出按优先级排序的改造方案…"
              spellcheck="false"
              @keydown="onKeydown"
              @paste="onPaste"
              @dragover.prevent="dragOver = true"
              @dragleave="dragOver = false"
              @drop.prevent="onDrop"
            />
            <div v-if="taskAttachments.pendingFiles.value.length > 0" class="sv-hero-pending">
              <div class="sv-hero-pending-head">
                <span class="sv-hero-pending-title">将随任务提交的附件（{{ taskAttachments.pendingFiles.value.length }}）</span>
                <button
                  type="button"
                  class="sv-btn ghost sv-btn-sm"
                  :disabled="creatingTask"
                  @click="taskAttachments.clearPending()"
                >清空附件</button>
              </div>
              <div class="sv-hero-files">
                <span
                  v-for="p in taskAttachments.pendingFiles.value"
                  :key="p.localId"
                  class="sv-tag sv-tag-muted sv-hero-file"
                >
                  <span class="sv-hero-file-name" :title="p.file.name">{{ p.file.name }}</span>
                  <span class="sv-hero-file-size sv-tnum">{{ formatAttachmentSize(p.file.size) }}</span>
                  <button
                    type="button"
                    class="sv-hero-file-rm"
                    :aria-label="`移除「${p.file.name}」`"
                    :disabled="creatingTask"
                    @click="taskAttachments.removePending(p.localId)"
                  >✕</button>
                </span>
              </div>
            </div>
            <div v-if="visibleError" class="sv-feedback err sv-hero-err" role="alert">{{ visibleError }}</div>
            <div class="sv-task-hero-actions">
              <button
                type="button"
                class="sv-btn primary sv-btn-sm"
                title="创建并立即执行（Ctrl+Enter）"
                :disabled="creatingTask || !taskTitle.trim()"
                @click="createAndRun"
              >{{ creatingTask ? '创建中…' : '▶ 创建并执行' }}</button>
              <button
                type="button"
                class="sv-btn ghost sv-btn-sm"
                :disabled="creatingTask"
                @click="pickFiles"
              >＋ 添加附件</button>
              <button
                v-if="canPickDir"
                type="button"
                class="sv-btn ghost sv-btn-sm"
                :disabled="creatingTask"
                @click="pickWorkspace"
              >选择工作区…</button>
            </div>
            <input ref="fileInput" type="file" multiple class="hidden" @change="onFilesPicked" />
          </div>

          <div class="sv-task-start-modes" role="group" aria-label="执行模式一览">
            <span class="sv-task-start-modes-label">执行模式（点击切换）：</span>
            <button
              v-for="m in MODE_ORDER"
              :key="m"
              type="button"
              class="sv-task-start-mode"
              :class="{ active: store.taskRunMode === m }"
              :aria-pressed="store.taskRunMode === m"
              @click="store.setTaskRunMode(m)"
            >
              {{ MODE_LABELS[m] }}
            </button>
          </div>

          <div class="sv-task-start-actions">
            <button type="button" class="sv-btn ghost sv-btn-sm" @click="openTaskHistory">
              查看任务历史
            </button>
          </div>
        </div>

        <aside class="sv-task-start-spec" aria-labelledby="sv-task-spec-head">
          <div id="sv-task-spec-head" class="sv-task-start-spec-head">
            <span>执行设置</span><span>就地配置</span>
          </div>
          <div class="sv-task-spec-body">
            <TaskFlowSelect />
            <TaskConnectionSelect />
            <TaskAuthorizationSelect />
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
            <div class="sv-inp-row sv-ws-row">
              <input
                v-model="workspacePath"
                class="sv-input"
                placeholder="工作区：项目目录绝对路径"
                title="工作区：项目目录绝对路径（可选）；留空 = 未绑定，任务在草稿目录内工作"
                spellcheck="false"
                :disabled="creatingTask"
              />
              <button
                v-if="canPickDir"
                type="button"
                class="sv-btn ghost sv-btn-sm"
                title="从本机选择项目目录"
                :disabled="creatingTask"
                @click="pickWorkspace"
              >选择…</button>
              <button
                v-if="workspacePath"
                type="button"
                class="sv-btn ghost sv-btn-sm"
                title="清空工作区（将创建为未绑定任务）"
                :disabled="creatingTask"
                @click="workspacePath = ''"
              >清空</button>
            </div>
            <div v-if="recentWorkspacesShown.length > 0 && !workspacePath" class="sv-ws-recent">
              <span class="sv-note">最近：</span>
              <button
                v-for="p in recentWorkspacesShown"
                :key="p"
                type="button"
                class="sv-ws-recent-item"
                :title="p"
                @click="workspacePath = p"
              >{{ p }}</button>
            </div>
            <div v-if="wsProfile && wsProfile.detected.length > 0" class="sv-ws-profile">
              <span
                v-for="h in wsProfile.detected"
                :key="`${h.kind}:${h.marker}`"
                class="sv-tag sv-tag-muted"
                :title="projectHintTitle(h.kind, h.marker, h.suggested_command)"
              >{{ projectKindLabel(h.kind) }} · {{ h.suggested_command }}</span>
              <span
                v-if="wsProfile.truncated"
                class="sv-note"
                title="子目录过多，仅扫描了前若干个子目录——结果可能不全"
              >（未扫全）</span>
            </div>
            <p v-else-if="wsProbeError" class="sv-note sv-ws-hint">{{ wsProbeError }}</p>
            <p v-if="wsHintVisible" class="sv-note sv-ws-hint">
              编码能力包已启用：未绑定工作区的任务将在任务草稿目录内工作。
            </p>
          </div>
          <div class="sv-task-start-spec-foot">
            <span class="sv-task-start-spec-arrow" aria-hidden="true">→</span>
            上述配置将在本次任务创建时生效；历史任务可在左侧列表随时切换查看。
          </div>
        </aside>
      </div>
    </div>
  </div>
</template>

<style scoped>
.sv-task-empty.fill {
  min-height: 100%;
  align-items: stretch;
  justify-content: flex-start;
  padding: var(--space-5) 0;
  text-align: left;
  color: var(--sv-ink);
}
.sv-task-start {
  position: relative;
  width: 100%;
  max-width: 1220px;
  margin: auto;
  padding: var(--space-5) 0 var(--space-6);
  border-top: var(--bw) solid var(--sv-ink);
  background: transparent;
  box-shadow: none;
  text-align: left;
}
.sv-task-start-grid {
  display: grid;
  grid-template-columns: minmax(0, 1.22fr) minmax(350px, 0.88fr);
  gap: clamp(var(--space-8), 5.5vw, calc(var(--space-8) * 2.5));
  align-items: start;
}
.sv-task-start-copy { min-width: 0; }
.sv-task-start-kicker {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin-top: var(--space-4);
  font-size: var(--text-2xs);
  letter-spacing: 0.18em;
  color: var(--sv-ink-dim);
  text-transform: uppercase;
}
.sv-task-start-kicker .sq { width: 10px; height: 10px; background: var(--sv-red); display: inline-block; flex: none; }
.sv-task-start-kicker-en { margin-left: var(--space-1); color: var(--sv-ink-faint); letter-spacing: 0.2em; }
.sv-task-start-title {
  margin: var(--space-4) 0 var(--space-3-5);
  font: 650 var(--text-2xl)/var(--lh-tight) var(--font-reading-body);
  text-wrap: balance;
}
.sv-task-start-desc {
  max-width: 38em;
  margin: 0;
  font: 400 var(--text-md)/var(--lh-prose) var(--font-reading-body);
  line-break: strict;
  text-wrap: pretty;
  color: var(--sv-ink-dim);
}
.sv-task-start-modes {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2-5);
  margin-top: clamp(var(--space-6), 4vh, calc(var(--space-8) * 1.5));
  padding-top: var(--space-5);
  border-top: 1px solid var(--sv-line);
}
.sv-task-start-modes-label { flex-basis: 100%; font-size: var(--text-xs); color: var(--sv-ink-faint); margin-bottom: var(--space-1); }
.sv-task-start-mode {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: var(--space-2) var(--space-3-5);
  border: var(--bw-thin) solid var(--sv-line-strong);
  background: transparent;
  font-size: var(--text-xs);
  line-height: 1.2;
  color: var(--sv-ink-dim);
  letter-spacing: 0.04em;
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease-standard), color var(--dur-fast) var(--ease-standard),
    border-color var(--dur-fast) var(--ease-standard);
}
.sv-task-start-mode:hover {
  border-color: var(--sv-ink);
  color: var(--sv-ink);
}
.sv-task-start-mode.active {
  border-color: var(--sv-ink);
  background: var(--sv-ink);
  color: var(--sv-white);
  font-weight: 700;
  box-shadow: inset 0 -2px 0 var(--sv-red);
}
.sv-task-hero-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-3);
  margin-top: var(--space-4);
}
.sv-task-start-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
  margin-top: var(--space-3);
  padding-top: var(--space-2-5);
  border-top: 1px solid var(--sv-line);
}
@media (min-width: 768px) {
  /* 桌面端侧栏常驻显示历史列表，隐藏冗余抽屉唤起钮 */
  .sv-task-start-actions { display: none; }
}
.sv-task-hero-composer {
  margin-top: var(--space-6);
}
.sv-task-hero-input {
  width: 100%;
  min-height: 148px;
  resize: vertical;
  border: var(--bw) solid var(--sv-ink);
  background: var(--sv-white);
  padding: var(--space-4) var(--space-5);
  font-family: var(--font-body);
  font-size: var(--text-sm);
  line-height: var(--lh-prose);
  outline: none;
}
.sv-task-hero-input:focus,
.sv-task-hero-input:focus-visible {
  border-color: var(--sv-ink);
  box-shadow: inset 0 3px 0 0 var(--sv-red);
}
.sv-task-hero-input.is-dragover {
  border-style: dashed;
  border-color: var(--sv-red);
}
.sv-hero-pending {
  margin-top: var(--space-2);
  padding: var(--space-2);
  border: var(--bw-thin) dashed var(--sv-line-strong);
}
.sv-hero-pending-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2);
  margin-bottom: var(--space-1-5);
}
.sv-hero-pending-title {
  font-size: var(--text-2xs);
  font-weight: 800;
  letter-spacing: 0.08em;
  color: var(--sv-ink-soft);
}
.sv-hero-files {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1-5);
}
.sv-hero-file {
  display: inline-flex;
  align-items: center;
  gap: var(--space-1-5);
  max-width: 100%;
}
.sv-hero-file-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 180px;
}
.sv-hero-file-size {
  color: var(--sv-ink-faint);
  font-size: var(--text-2xs);
}
.sv-hero-file-rm {
  border: 0;
  background: none;
  padding: 0;
  color: inherit;
  cursor: pointer;
}
.sv-hero-err {
  margin-top: var(--space-2);
}

/* 右栏:可就地修改的执行设置面板（建筑纵线分隔 + 充沛分组呼吸） */
.sv-task-start-spec {
  min-width: 0;
  border-left: 1px solid var(--sv-line-strong);
  padding: var(--space-4) 0 0 clamp(var(--space-6), 3vw, calc(var(--space-8) + var(--space-3)));
}
.sv-task-start-spec-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  padding-bottom: var(--space-3-5);
  border-bottom: 1px solid var(--sv-line-strong);
  font-size: var(--text-2xs);
  font-weight: 800;
  letter-spacing: 0.14em;
  color: var(--sv-ink-soft);
  text-transform: uppercase;
}
.sv-task-start-spec-head span:last-child { color: var(--sv-ink-faint); letter-spacing: 0.04em; }
.sv-task-spec-body {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
  padding-top: var(--space-5);
}
.sv-task-spec-body > * { flex: none; }
.sv-task-spec-body .sv-inp-row .sv-btn-sm {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: var(--control-h);
}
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
}
.sv-ws-recent-item {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: 24px;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  padding: 0 var(--space-1-5);
  font-size: var(--text-xs);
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
.sv-ws-profile {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-1-5);
}
.sv-ws-hint { margin: 0; }
.sv-task-start-spec-foot {
  display: flex;
  align-items: flex-start;
  gap: var(--space-2-5);
  margin-top: clamp(var(--space-6), 4vh, calc(var(--space-8) + var(--space-5)));
  padding-top: var(--space-4);
  border-top: 1px solid var(--sv-line);
  font-size: var(--text-xs);
  line-height: var(--lh-body);
  color: var(--sv-ink-dim);
}
.sv-task-start-spec-arrow {
  flex: none;
  font-family: var(--font-display);
  font-size: var(--text-base);
  color: var(--sv-red);
}

@media (max-width: 1099px) {
  .sv-task-start-grid { grid-template-columns: minmax(0, 1fr); gap: var(--space-6); }
  .sv-task-start-spec { max-width: 560px; border-left: 0; border-top: var(--bw) solid var(--sv-ink); padding: var(--space-4) 0 0; }
}
@media (max-width: 767px) {
  .sv-task-empty.fill { justify-content: flex-start; padding: var(--space-3) 0; }
  .sv-task-start { margin: var(--space-3) 0 0; padding-top: 0; padding-bottom: var(--space-4); }
  .sv-task-start-title { font-size: var(--text-xl); }
  .sv-task-desktop-hotkey { display: none; }
  .sv-task-hero-composer { margin-top: var(--space-4); }
  .sv-task-hero-input { min-height: 112px; padding: var(--space-3); }
  .sv-task-start-modes { margin-top: var(--space-4); }
  /* V4 手机端 6 种执行模式改 3×2 等宽瑞士网格 */
  .sv-task-start-modes {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--space-1-5);
  }
  .sv-task-start-modes-label { grid-column: 1 / -1; }
  .sv-task-start-mode {
    width: 100%;
    min-height: 36px;
    padding: 0 var(--space-1);
    justify-content: center;
    text-align: center;
  }
  .sv-task-start-spec-foot { margin-top: var(--space-3); padding-top: 0; border-top: 0; }
}
</style>
