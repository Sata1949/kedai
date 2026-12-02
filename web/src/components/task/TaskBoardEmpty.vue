<script setup lang="ts">
// 任务台空态（主画布居中发起台）：直接写目标、贴图/拖文件、确认工作区与授权档位后回车开跑，
// 与侧栏 TaskComposer 共用 composerDrafts / useTaskAttachments，不再逼用户挤在窄栏里输入。
import { computed, nextTick, ref } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import { MODE_LABELS, TASK_AUTHORIZATION_TIER_LABELS } from '../../api/labels';
import type { TaskRunMode } from '../../api';
import { useComposerDraftsStore } from '../../stores/composerDrafts';
import { useTaskAttachments } from '../../composables/useTaskAttachments';
import { taskAuthorizationTierState } from '../../composables/useTaskAuthorizationTier';
import { inTauri, isAndroidTauri } from '../../platform';

const store = useAppStore();
const { agentFlowLibrary, executors } = storeToRefs(store);
const drafts = useComposerDraftsStore();
const taskAttachments = useTaskAttachments();
const authTier = taskAuthorizationTierState();

const taskTitle = computed({
  get: () => drafts.taskDraft.title,
  set: (title: string) => drafts.setTaskDraft({ title }),
});
const workspacePath = computed({
  get: () => drafts.taskDraft.workspace,
  set: (workspace: string) => drafts.setTaskDraft({ workspace }),
});
const creatingTask = computed({
  get: () => drafts.taskDraft.creating,
  set: (creating: boolean) => drafts.setTaskDraft({ creating }),
});
const canPickDir = inTauri && !isAndroidTauri;
const fileInput = ref<HTMLInputElement | null>(null);
const dragOver = ref(false);
const submitError = ref('');

const MODE_ORDER: TaskRunMode[] = ['legacy', 'solo', 'multi', 'plan', 'team', 'custom'];

const emptyModeLabel = computed(() => MODE_LABELS[store.taskRunMode]);
const emptyAuthLabel = computed(() => TASK_AUTHORIZATION_TIER_LABELS[authTier.value] ?? authTier.value);
const emptyExecutorLabel = computed(() => {
  const id = drafts.taskDraft.executorId;
  if (!id) return '通用执行者';
  return executors.value.find((e) => e.id === id)?.name ?? '自定义执行者';
});
const emptyWorkspaceLabel = computed(() => workspacePath.value.trim() || '未绑定（任务草稿目录）');
const emptyFlowLabel = computed(() => {
  if (store.taskRunMode !== 'custom') return '按模式编排';
  const id = store.taskFlowId;
  if (!id) return '跟随当前流程';
  const flow = agentFlowLibrary.value?.flows.find((f) => f.id === id);
  return flow?.name?.trim() || id;
});

function openTaskComposer(): void {
  store.openSidebar();
  void nextTick(() => {
    const input = document.querySelector<HTMLTextAreaElement>('.sv-task-new textarea');
    input?.focus();
    input?.scrollIntoView({ block: 'center', behavior: 'smooth' });
  });
}

async function pickWorkspace(): Promise<void> {
  submitError.value = '';
  try {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const picked = await open({ directory: true, multiple: false, title: '选择任务工作区' });
    if (typeof picked === 'string') workspacePath.value = picked;
  } catch (err) {
    submitError.value = `选择目录失败:${(err as Error).message}`;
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
    const task = await store.createTask(t, drafts.taskDraft.executorId || undefined, ws || undefined);
    if (taskTitle.value === originalTitle) taskTitle.value = '';
    await taskAttachments.flushPending(task.id);
    await store.runTask(task.id);
  } catch (err) {
    submitError.value = `创建任务失败:${(err as Error).message}`;
  } finally {
    creatingTask.value = false;
  }
}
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
            直接在这里写下要完成的任务，粘贴或拖入参考文件，按 Ctrl+Enter 立即开跑。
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
            <div v-if="taskAttachments.pendingFiles.value.length > 0" class="sv-hero-files">
              <span
                v-for="p in taskAttachments.pendingFiles.value"
                :key="p.localId"
                class="sv-tag sv-tag-muted sv-hero-file"
              >
                {{ p.file.name }}
                <button
                  type="button"
                  class="sv-hero-file-rm"
                  :disabled="creatingTask"
                  @click="taskAttachments.removePending(p.localId)"
                >✕</button>
              </span>
            </div>
            <div v-if="submitError" class="sv-feedback err" role="alert">{{ submitError }}</div>
            <div class="sv-task-hero-actions">
              <button
                type="button"
                class="sv-btn primary sv-btn-sm"
                title="创建并立即执行(Ctrl+Enter)"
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

          <div class="sv-task-start-modes" aria-label="执行模式一览">
            <span class="sv-task-start-modes-label">可用执行模式（在左侧任务面板切换）：</span>
            <span v-for="m in MODE_ORDER" :key="m" class="sv-task-start-mode">
              {{ MODE_LABELS[m] }}
            </span>
          </div>

          <div class="sv-task-start-actions">
            <button type="button" class="sv-btn primary sv-btn-sm" @click="openTaskComposer">
              打开任务面板
            </button>
          </div>
        </div>

        <aside class="sv-task-start-spec" aria-labelledby="sv-task-spec-head">
          <div id="sv-task-spec-head" class="sv-task-start-spec-head">
            <span>执行设置</span><span>运行前可改</span>
          </div>
          <dl class="sv-task-start-spec-list">
            <div><dt>模式</dt><dd>{{ emptyModeLabel }}</dd></div>
            <div><dt>授权</dt><dd>{{ emptyAuthLabel }}</dd></div>
            <div><dt>流程</dt><dd>{{ emptyFlowLabel }}</dd></div>
            <div><dt>执行者</dt><dd>{{ emptyExecutorLabel }}</dd></div>
            <div><dt>工作区</dt><dd :title="emptyWorkspaceLabel">{{ emptyWorkspaceLabel }}</dd></div>
          </dl>
          <div class="sv-task-start-spec-foot">
            <span class="sv-task-start-spec-arrow" aria-hidden="true">←</span>
            更多高级编排与连接配置可在左侧「执行设置」调整。
          </div>
        </aside>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* ===== 空态:两栏「工作台开场」 =====
   UIPOL-2/A3:内容在可用高度内垂直居中。原为 justify-content:flex-start,实测 1440×900
   下容器高 790、内容高 383,上方留 54px 而下方空出 353px(1 : 6.5),重心严重偏上。
   两个必改点(实测):①改全局 task.css 的 .sv-task-empty 无效——本块 scoped 规则的
   specificity 更高,必须在这里改;②只加居中不够,.sv-task-start 自带的
   margin-top clamp(24px,6vh,72px) 会把居中后的内容继续下推 24~72px,必须同时去掉。 */
.sv-task-empty.fill {
  height: 100%;
  align-items: stretch;
  justify-content: center;
  padding: 0;
  text-align: left;
  color: var(--sv-ink);
}
.sv-task-start {
  position: relative;
  width: 100%;
  max-width: 1060px;
  margin: 0 auto;
  padding: 0 0 var(--space-5);
  border-top: var(--bw) solid var(--sv-ink);
  background: transparent;
  box-shadow: none;
  text-align: left;
}
.sv-task-start::before {
  content: '';
  position: absolute;
  right: 6px;
  top: 26px;
  width: 18px;
  height: 18px;
  background: var(--sv-ink-supreme);
}
.sv-task-start-grid {
  display: grid;
  grid-template-columns: minmax(0, 1.15fr) minmax(290px, 0.85fr);
  gap: clamp(var(--space-8), 5vw, calc(var(--space-8) * 2));
  align-items: start;
}
/* 纵向节奏（UIPOL-4）：改前内容高 361 而容器 730（1440×900 实测），所有间距都是
   16/16/20px 的固定档，整块读作一条密实的窄带。
   分散**必须有上限**：第一版用 `margin-top: auto` 把模式清单推到容器底部，
   实测出现 440px 的空缝，比原问题更糟。故左栏用 clamp 封顶，只让右栏的
   页脚提示贴底（页脚贴底是版式惯例，且右栏内容本身更短）。 */
.sv-task-start-copy { min-width: 0; }
.sv-task-start-kicker {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin-top: var(--space-3);
  font-size: var(--text-2xs);
  letter-spacing: 0.18em;
  color: var(--sv-ink-dim);
  text-transform: uppercase;
}
.sv-task-start-kicker .sq { width: 10px; height: 10px; background: var(--sv-red); display: inline-block; flex: none; }
.sv-task-start-kicker-en { margin-left: var(--space-1); color: var(--sv-ink-faint); letter-spacing: 0.2em; }
.sv-task-start-title {
  max-width: 16ch;
  margin: var(--space-4) 0 var(--space-3);
  font-family: var(--font-display);
  font-size: clamp(28px, 3.4vw, 38px);
  line-height: 1.12;
  letter-spacing: -0.01em;
}
.sv-task-start-desc {
  max-width: 52ch;
  margin: 0;
  font-size: var(--text-base);
  line-height: var(--lh-prose);
  color: var(--sv-ink-dim);
}
.sv-task-start-modes {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
  margin-top: var(--space-4);
}
.sv-task-start-mode {
  font-size: var(--text-xs);
  color: var(--sv-ink-dim);
  letter-spacing: 0.04em;
}
.sv-task-start-modes-label { flex-basis: 100%; font-size: var(--text-xs); color: var(--sv-ink-faint); }
.sv-task-start-mode + .sv-task-start-mode::before { content: '·'; margin-right: var(--space-2); color: var(--sv-ink-faint); }
.sv-task-hero-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
  margin-top: var(--space-3);
}
.sv-task-start-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
  margin-top: var(--space-3);
  padding-top: var(--space-2-5);
  border-top: 1px solid var(--sv-line);
}
.sv-task-hero-composer {
  margin-top: var(--space-4);
}
.sv-task-hero-input {
  width: 100%;
  min-height: 112px;
  resize: vertical;
  border: var(--bw) solid var(--sv-ink);
  background: var(--sv-white);
  padding: var(--space-3);
  font-family: var(--font-body);
  font-size: var(--text-sm);
  line-height: var(--lh-body);
  outline: none;
}
.sv-task-hero-input:focus {
  border-color: var(--sv-ink);
  border-top: 3px solid var(--sv-red);
}
.sv-task-hero-input.is-dragover {
  border-style: dashed;
  border-color: var(--sv-red);
}
.sv-hero-files {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1-5);
  margin-top: var(--space-2);
}
.sv-hero-file {
  display: inline-flex;
  align-items: center;
  gap: var(--space-1-5);
}
.sv-hero-file-rm {
  border: 0;
  background: none;
  padding: 0;
  color: inherit;
  cursor: pointer;
}

/* 右栏:执行设置清单(发丝表) */
.sv-task-start-spec {
  min-width: 0;
  border-top: var(--bw) solid var(--sv-ink);
  padding-top: var(--space-2-5);
}
.sv-task-start-spec-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  padding-bottom: var(--space-2-5);
  border-bottom: 1px solid var(--sv-line-strong);
  font-size: var(--text-2xs);
  font-weight: 800;
  letter-spacing: 0.14em;
  color: var(--sv-ink-soft);
  text-transform: uppercase;
}
.sv-task-start-spec-head span:last-child { color: var(--sv-ink-faint); letter-spacing: 0.04em; }
.sv-task-start-spec-list { margin: 0; }
.sv-task-start-spec-list > div {
  display: grid;
  grid-template-columns: 70px minmax(0, 1fr);
  gap: var(--space-3);
  /* 行距 20px → 24px:四行挤成一张密集表格读不出层次(UIPOL-4 实测)。 */
  padding: var(--space-3) 0;
  border-bottom: 1px solid var(--sv-line);
}
.sv-task-start-spec-list dt {
  font-size: var(--text-2xs);
  letter-spacing: 0.08em;
  color: var(--sv-ink-faint);
}
.sv-task-start-spec-list dd {
  margin: 0;
  font-size: var(--text-sm);
  color: var(--sv-ink);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sv-task-start-spec-foot {
  display: flex;
  align-items: flex-start;
  gap: var(--space-2);
  /* 分散断点②：页脚提示与上方清单之间同样用带上限的间隔。 */
  margin-top: clamp(var(--space-5), 3.5vh, calc(var(--space-8) + var(--space-4)));
  padding-top: var(--space-3);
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
  .sv-task-start-spec { max-width: 560px; }
}
@media (max-width: 900px) {
  .sv-task-start::before { display: none; }
}
@media (max-width: 767px) {
  /* 窄屏内容本身已接近满高,居中会顶掉首屏的可读起点;保持贴顶并收紧外边距 */
  .sv-task-empty.fill { justify-content: flex-start; }
  .sv-task-start { margin: var(--space-3) 0 0; padding-bottom: var(--space-4); }
  .sv-task-start-title { font-size: var(--text-xl); }
  .sv-task-start-spec-list > div { padding: var(--space-2) 0; }
  /* 窄屏内容已接近满高：还原紧凑节奏，否则 clamp 的下限也会在手机上撑出空缝。 */
  .sv-task-start-modes { margin-top: var(--space-4); }
  .sv-task-start-spec-foot { margin-top: var(--space-3); padding-top: 0; border-top: 0; }
}
</style>
