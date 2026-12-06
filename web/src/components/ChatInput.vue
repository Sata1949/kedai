<script setup lang="ts">
// 底部输入区:多行文本域,Enter 发送 / Shift+Enter 换行;
// slash 联想(输入 / 开头时下拉补全命令)+ 快速回复(快捷填入常用消息);
// 最底部工具栏:模式切换 + 授权模式 + 模型选择 + 文件上传
import { ref, computed, onMounted, onUnmounted, watch, nextTick } from 'vue';
import { useAppStore } from '../store';
import { storeToRefs } from 'pinia';
import * as api from '../api';
import type { AgentMode } from '../api';
import { filterCommands, wordBeforeCursor } from './slashSuggest';
import { useComposerDraftsStore } from '../stores/composerDrafts';
import { showToast } from '../composables/useFeedback';

const store = useAppStore();
const { generating, stopping, currentCharacterId, currentSessionId, agentMode, authorizationMode, model, models } = storeToRefs(store);
const drafts = useComposerDraftsStore();
const draft = computed(() => drafts.chatDraft(currentCharacterId.value, currentSessionId.value));

/** 授权三档:严格(读/写/删都需授权)/ 宽松(读/写放行,删需授权)/ 放行(仅系统路径写删需授权) */
const AUTH_MODES = [
  { key: 'strict' as const, label: '严格', title: '严格:读文件、写文件、删文件都需手动授权' },
  { key: 'loose' as const, label: '宽松', title: '宽松:读/写文件自动放行,删文件需授权' },
  { key: 'bypass' as const, label: '放行', title: '放行:仅写/删系统路径(如 C 盘)需授权,其余自动放行' },
];
const text = computed({ get: () => draft.value.text, set: (value: string) => drafts.setChatText(draft.value, value) });
const sending = computed(() => draft.value.sending);
const textareaRef = ref<HTMLTextAreaElement | null>(null);

/** 窄屏占位语(移动端观感复排 2026-11-06):桌面那句含 Enter/Shift+Enter 键盘语义,
 *  在手机上会折成两行长提示并占掉输入卡首屏高度;窄屏只保留发现性最强的 `/` 命令提示。 */
const narrowViewport = ref(false);
const composerPlaceholder = computed(() =>
  narrowViewport.value
    ? '输入消息…（/ 触发命令联想）'
    : '输入消息...(Enter 发送,Shift+Enter 换行;/ 触发命令联想)',
);
let narrowMq: MediaQueryList | null = null;
function syncNarrow(): void {
  narrowViewport.value = narrowMq?.matches ?? false;
}

/** 输入框自动增高:随内容撑开,上限 160px,超出后内部滚动;清空后回落 rows=2 初始高 */
function autoGrow(): void {
  const el = textareaRef.value;
  if (!el) return;
  el.style.height = 'auto';
  el.style.height = `${Math.min(el.scrollHeight, 160)}px`;
}
// watch 覆盖全部 text 变更入口(手动输入、发送清空、快速回复填入、slash 补全)
watch(text, () => void nextTick(autoGrow));
// 窄屏初始 rows 由 2 收到 1(桌面键盘语义在手机上只是两行空高);断点切换后
// 重新量一次高度,避免横竖屏切换留下上一次的内联 height。
watch(narrowViewport, () => void nextTick(autoGrow));

/** 四档模式按钮(自定义模式需先在设置中启用执行流程) */
const MODES: Array<{ key: AgentMode; label: string; title: string }> = [
  { key: 'fast', label: 'FAST', title: '快速模式:单步直接生成' },
  { key: 'deep', label: 'DEEP', title: '深度模式:草稿(隐藏)→ 正文 → 批判与修改 → 归档与词条同步' },
  {
    key: 'agent',
    label: 'AGENT',
    title:
      'Agent 模式:草稿(隐藏)→ 正文(完整工具调用 read/write/replace/agentgo/search 等,可多轮自主调用)→ 批判与修改 → 归档与词条同步',
  },
  { key: 'custom', label: 'CUSTOM', title: '自定义流程:按设置中的步骤序列执行(含步骤提示词/参数/工具)' },
];

/** 附件 */
const attachments = computed(() => draft.value.attachments);
const fileInput = ref<HTMLInputElement | null>(null);
const UNSUPPORTED_BINARY_EXT = /\.(?:pdf|docx?|xlsx?|pptx?|zip|rar|7z|exe|dll|bin)$/i;
const composing = ref(false);

function appendPickedFiles(files: File[]): void {
  if (!files.length) return;
  const accepted: File[] = [];
  for (const f of files) {
    if (f.size > 10 * 1024 * 1024) {
      showToast(`文件「${f.name}」超过 10MB 限制`, 'error');
      continue;
    }
    if (!isImage(f) && UNSUPPORTED_BINARY_EXT.test(f.name)) {
      showToast(`暂不支持直接读取二进制文档「${f.name}」，请先转为纯文本/Markdown 或图片后再发送`, 'error');
      continue;
    }
    accepted.push(f);
  }
  if (accepted.length) {
    drafts.setChatAttachments(draft.value, [...attachments.value, ...accepted]);
  }
}

function onFilePicked(e: Event): void {
  const input = e.target as HTMLInputElement;
  const files = Array.from(input.files ?? []);
  input.value = '';
  appendPickedFiles(files);
}

function onPaste(e: ClipboardEvent): void {
  const items = Array.from(e.clipboardData?.items ?? []);
  const imgs: File[] = [];
  for (const item of items) {
    if (item.kind === 'file' && item.type.startsWith('image/')) {
      const f = item.getAsFile();
      if (f) imgs.push(f);
    }
  }
  if (imgs.length) {
    e.preventDefault();
    appendPickedFiles(imgs);
  }
}

function onDropFiles(e: DragEvent): void {
  const files = Array.from(e.dataTransfer?.files ?? []);
  if (files.length) appendPickedFiles(files);
}

function removeAttachment(index: number): void {
  const removed = attachments.value[index];
  drafts.setChatAttachments(draft.value, attachments.value.filter((_, i) => i !== index));
  if (removed) releasePreviews([removed]);
}

function isImage(file: File): boolean {
  return file.type.startsWith('image/');
}

/** 附件预览 URL 缓存(2026-10-02 视觉能力包 D2 修 blob 泄漏):
 *  原实现每次 getFilePreview 都 createObjectURL、模板对同一图两次调用(双倍泄漏)且全程
 *  无 revoke —— 改为每附件缓存一个 URL,移除/发送/卸载时统一 revoke。 */
const previewUrls = new Map<File, string>();

function getFilePreview(file: File): string | null {
  if (!isImage(file)) return null;
  const cached = previewUrls.get(file);
  if (cached) return cached;
  const url = URL.createObjectURL(file);
  previewUrls.set(file, url);
  return url;
}

function releasePreviews(files: readonly File[]): void {
  for (const f of files) {
    const url = previewUrls.get(f);
    if (url) {
      URL.revokeObjectURL(url);
      previewUrls.delete(f);
    }
  }
}

// 迟到回执可能由已卸载的输入组件处理；当前组件也回收被移除附件的本地预览。
watch(attachments, (files, previous) => releasePreviews(previous.filter((file) => !files.includes(file))));

/** 读取非图片文件为文本(既有「[文件: 名称]+正文」内联形态不变) */
function readFileText(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = reject;
    reader.readAsText(file);
  });
}

/** 读取图片为 data URL(视觉能力包 D2:不再拼进正文,作为 attachments 载荷单独提交) */
function readImageDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = reject;
    reader.readAsDataURL(file);
  });
}

async function send(): Promise<void> {
  const source = draft.value;
  const originalText = source.text;
  const value = originalText.trim();
  const files = [...source.attachments];
  const characterId = currentCharacterId.value;
  const sessionId = currentSessionId.value;
  if ((!value && !files.length) || generating.value || source.sending || !characterId) return;
  drafts.setSending(source, true);
  try {
    const parts: string[] = [];
    const payload: api.ChatAttachment[] = [];
    const sentFiles: File[] = [];
    for (const f of files.filter(isImage)) {
      try {
        payload.push({ name: f.name, mime: f.type || 'application/octet-stream', data_url: await readImageDataUrl(f) });
        parts.push(`[图片: ${f.name}]`);
        sentFiles.push(f);
      } catch {
        showToast(`读取图片「${f.name}」失败，已中止发送并保留草稿与附件，请重试`, 'error');
        return;
      }
    }
    for (const f of files.filter((file) => !isImage(file))) {
      parts.push(`[文件: ${f.name}]\n${await readFileText(f)}`);
      sentFiles.push(f);
    }
    const content = [value, ...parts].filter(Boolean).join('\n\n');
    // 文件读取期间切换会话时不向新会话误发；原会话草稿仍保留。
    if (!content || characterId !== currentCharacterId.value || sessionId !== currentSessionId.value) return;
    const outcome = await store.sendMessage(content, payload);
    if (!outcome.accepted) return;
    drafts.acceptChatSend(source, originalText, sentFiles);
    releasePreviews(sentFiles);
  } catch (err) {
    showToast(`发送失败，草稿已保留：${err instanceof Error ? err.message : '读取附件或提交消息失败'}`, 'error');
  } finally {
    drafts.setSending(source, false);
  }
}

function onKeydown(e: KeyboardEvent): void {
  // slash 联想菜单打开:↑↓ 导航、Enter/Tab 补全、Esc 关闭(补全命中前不触发发送)
  if (slashMenuOpen.value) {
    const list = slashFiltered.value;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      slashIndex.value = (slashIndex.value + 1) % list.length;
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      slashIndex.value = (slashIndex.value - 1 + list.length) % list.length;
      return;
    }
    if (e.key === 'Escape') {
      slashMenuOpen.value = false;
      return;
    }
    if (e.key === 'Enter' || e.key === 'Tab') {
      const hit = list[slashIndex.value];
      if (hit) {
        e.preventDefault();
        applySlash(hit.name);
        return;
      }
    }
  }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && !composing.value && e.keyCode !== 229) {
    e.preventDefault();
    void send();
  }
}

// ===== 快速回复(阶段四 4b):快捷填入常用消息 =====
const quickMenuOpen = ref(false);
/** 移动端单行控制带的模式/权限向上弹出面板开关 */
const modeSheetOpen = ref(false);
const currentModeMeta = computed(() => {
  const idx = MODES.findIndex((m) => m.key === agentMode.value);
  const found = MODES[idx] ?? MODES[0];
  return { idx: String((idx >= 0 ? idx : 0) + 1).padStart(2, '0'), label: found.label };
});
const currentAuthLabel = computed(
  () => AUTH_MODES.find((a) => a.key === authorizationMode.value)?.label ?? '宽松',
);
function toggleModeSheet(): void {
  modeSheetOpen.value = !modeSheetOpen.value;
  if (modeSheetOpen.value) quickMenuOpen.value = false;
}
function pickMobileMode(key: AgentMode): void {
  store.setAgentMode(key);
  if (key !== 'agent' && key !== 'custom') modeSheetOpen.value = false;
}
const quickReplies = ref<api.QuickReplyRecord[]>([]);
/** 快捷列表:仅启用且内容非空的条目 */
const enabledQuickReplies = computed(() => quickReplies.value.filter((r) => r.enabled && r.content.trim()));

function toggleQuickMenu(): void {
  quickMenuOpen.value = !quickMenuOpen.value;
}

/** 点击条目:填入输入框(空则替换,非空则追加换行);不自动发送,用户确认后 Enter 发送 */
function fillQuickReply(r: api.QuickReplyRecord): void {
  const content = r.content.trim();
  text.value = text.value.trim() ? `${text.value}\n\n${content}` : content;
  quickMenuOpen.value = false;
  textareaRef.value?.focus();
}

// ===== slash 输入联想(阶段四 4c):/ 开头下拉补全命令 =====
const slashCommands = ref<api.SlashCommandMeta[]>([]);
const slashMenuOpen = ref(false);
const slashFiltered = ref<api.SlashCommandMeta[]>([]);
const slashIndex = ref(0);

/** 输入时按光标前单词更新联想菜单(仅当该词以 / 开头且有匹配时打开) */
function updateSlashMenu(): void {
  const cursor = textareaRef.value?.selectionStart ?? text.value.length;
  const word = wordBeforeCursor(text.value, cursor);
  if (word.startsWith('/')) {
    const filtered = filterCommands(word.slice(1), slashCommands.value);
    if (filtered.length) {
      slashFiltered.value = filtered;
      slashIndex.value = 0;
      slashMenuOpen.value = true;
      return;
    }
  }
  slashMenuOpen.value = false;
}

function closeSlashMenu(): void {
  slashMenuOpen.value = false;
}

/** 补全:用 /命令名 替换光标前单词,光标移到补全后 */
function applySlash(name: string): void {
  const cursor = textareaRef.value?.selectionStart ?? text.value.length;
  const prefix = text.value.slice(0, cursor).replace(/(\S+)$/, '');
  const tail = text.value.slice(cursor);
  text.value = `${prefix}/${name}${tail}`;
  slashMenuOpen.value = false;
  requestAnimationFrame(() => {
    const el = textareaRef.value;
    if (el) {
      el.focus();
      const pos = prefix.length + name.length + 1;
      el.setSelectionRange(pos, pos);
    }
  });
}

onMounted(() => {
  void nextTick(autoGrow);
  // 联想数据与快速回复列表:加载失败静默(输入功能不受影响)
  void api.listSlashCommands().then((cmds) => (slashCommands.value = cmds)).catch(() => {});
  void api.listQuickReplies().then((rs) => (quickReplies.value = rs)).catch(() => {});
  // 窄屏占位语:监听断点变化(桌面缩窗/手机横竖屏切换都可跟随)
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    narrowMq = window.matchMedia('(max-width: 767px)');
    syncNarrow();
    narrowMq.addEventListener('change', syncNarrow);
  }
});

onUnmounted(() => {
  // 卸载时回收未发送附件的预览 URL(视觉能力包 D2 的 blob 泄漏收口)
  releasePreviews([...previewUrls.keys()]);
  narrowMq?.removeEventListener('change', syncNarrow);
  narrowMq = null;
});

/** 模型切换 */
const switchingModel = ref(false);
async function onModelChange(e: Event): Promise<void> {
  const value = (e.target as HTMLSelectElement).value;
  if (!value || value === model.value) return;
  switchingModel.value = true;
  try {
    await store.switchModel(value);
  } catch (err) {
    showToast(`切换模型失败：${(err as Error).message}`, 'error');
  } finally {
    switchingModel.value = false;
  }
}
</script>

<template>
  <footer class="sv-inputbar">
    <!-- 附件预览条 -->
    <div v-if="attachments.length" class="sv-attach-bar">
      <div v-for="(f, i) in attachments" :key="i" class="sv-attach-chip">
        <img v-if="getFilePreview(f)" :src="getFilePreview(f)!" alt="" />
        <span class="name">{{ f.name }}</span>
        <button class="remove" title="移除" @click="removeAttachment(i)">✕</button>
      </div>
    </div>

    <!-- V4 双端同源「普朗错层输入控制台」:2px 承重墨框 + 左上朱红脊 + 暖纸静偏移 -->
    <div class="sv-input-console">
      <!-- 输入框 -->
      <div class="sv-inputbox" @dragover.prevent @drop.prevent="onDropFiles">
      <textarea
        ref="textareaRef"
        v-model="text"
        :rows="narrowViewport ? 1 : 2"
        :placeholder="composerPlaceholder"
        @input="updateSlashMenu"
        @blur="closeSlashMenu"
        @compositionstart="composing = true"
        @compositionend="composing = false"
        @paste="onPaste"
        @keydown="onKeydown"
      />

      <!-- slash 命令联想下拉(向上弹出) -->
      <div
        v-if="slashMenuOpen && slashFiltered.length"
        class="sv-slash-menu sv-popover"
      >
        <button
          v-for="(c, i) in slashFiltered"
          :key="c.name"
          class="sv-slash-item"
          :class="{ active: i === slashIndex }"
          title="Enter/Tab 补全,↑↓ 选择,Esc 关闭"
          @mousedown.prevent="applySlash(c.name)"
        >
          <b>/{{ c.name }}</b>
          <span class="sv-slash-desc">{{ c.description }}</span>
        </button>
      </div>

      <!-- 停止 / 发送(SENDFIX-2:「停止中」为等服务端收尾的过渡态,期间不可发送) -->
      <button
        v-if="generating"
        class="sv-btn-send stop"
        :disabled="stopping"
        :title="stopping ? '正在停止…' : '停止生成'"
        :aria-label="stopping ? '正在停止' : '停止生成'"
        @click="store.stop()"
      >
        <svg v-if="stopping" viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
          <circle cx="12" cy="12" r="5" opacity="0.45" />
        </svg>
        <svg v-else viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
          <rect x="6" y="6" width="12" height="12" />
        </svg>
      </button>
      <button
        v-else
        class="sv-btn-send"
        :disabled="sending || (!text.trim() && !attachments.length) || !currentCharacterId"
        :title="sending ? '正在发送…' : '发送'"
        :aria-label="sending ? '正在发送' : '发送'"
        @click="send()"
      >
        <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
          <polygon points="5,3 19,12 5,21 5,3" />
        </svg>
      </button>
    </div>

    <!-- 最底部工具栏 -->
    <div class="sv-input-toolbar">
      <!-- 移动端紧凑模式芯片 + 向上弹出结构化模式/权限面板(桌面端 CSS 隐藏) -->
      <div class="sv-rel sv-mobile-mode-wrap">
        <button
          type="button"
          class="sv-mobile-mode-chip"
          :aria-expanded="modeSheetOpen"
          aria-haspopup="menu"
          title="切换模式与文件工具权限"
          @click="toggleModeSheet"
        >
          <span class="sv-mchip-idx sv-tnum">{{ currentModeMeta.idx }}</span>
          <span>{{ currentModeMeta.label }}</span>
          <span v-if="agentMode === 'agent' || agentMode === 'custom'" class="sv-mchip-auth">· {{ currentAuthLabel }}</span>
          <span class="sv-mchip-caret" aria-hidden="true">▾</span>
        </button>
        <div v-if="modeSheetOpen" class="sv-mode-sheet sv-popover" role="menu" @mousedown.stop>
          <div class="sv-mode-sheet-head">
            <span>执行模式</span>
            <button type="button" class="sv-mode-sheet-close" aria-label="关闭模式选择" @click="modeSheetOpen = false">✕</button>
          </div>
          <div class="sv-mode-sheet-grid">
            <button
              v-for="(m, i) in MODES"
              :key="`m-${m.key}`"
              type="button"
              class="sv-mode-sheet-btn"
              :class="{ active: agentMode === m.key }"
              @click="pickMobileMode(m.key)"
            >
              <em class="sv-tnum">{{ String(i + 1).padStart(2, '0') }}</em>{{ m.label }}
            </button>
          </div>
          <template v-if="agentMode === 'agent' || agentMode === 'custom'">
            <div class="sv-mode-sheet-sub">文件工具权限</div>
            <div class="sv-mode-sheet-auth">
              <button
                v-for="a in AUTH_MODES"
                :key="`ma-${a.key}`"
                type="button"
                class="sv-mode-sheet-btn"
                :class="{ active: authorizationMode === a.key }"
                @click="store.setAuthorizationMode(a.key)"
              >{{ a.label }}</button>
            </div>
          </template>
        </div>
      </div>

      <!-- 模式选择(最左) -->
      <div class="sv-mode">
        <button
          v-for="(m, i) in MODES"
          :key="m.key"
          :class="{ active: agentMode === m.key }"
          :title="m.title"
          @click="store.setAgentMode(m.key)"
        >
          <span class="sv-mode-idx">{{ (i + 1).toString().padStart(2, '0') }}</span>{{ m.label }}
        </button>
      </div>

      <!-- 文件工具权限(三档;P1-4 仅 AGENT/CUSTOM 模式展示，与顶栏「JS 授权」去歧义) -->
      <div v-if="agentMode === 'agent' || agentMode === 'custom'" class="sv-auth-mode">
        <span class="sv-auth-mode-label">工具权限</span>
        <div class="sv-auth-toggle">
          <button
            v-for="m in AUTH_MODES"
            :key="m.key"
            :class="{ active: authorizationMode === m.key }"
            :title="m.title"
            @click="store.setAuthorizationMode(m.key)"
          >
            {{ m.label }}
          </button>
        </div>
      </div>

      <!-- 模型选择 -->
      <select
        class="sv-select sv-model-select"
        :value="model"
        :disabled="switchingModel"
        @change="onModelChange"
      >
        <option value="" disabled>— 模型 —</option>
        <option v-for="m in [...new Set([model, ...models])].filter(Boolean)" :key="m" :value="m">{{ m }}</option>
      </select>

      <!-- 两个快捷入口整体换行，避免附件单独掉到下一行。 -->
      <div class="sv-composer-actions">
        <div class="sv-rel">
          <button class="sv-btn-attach" aria-label="快速回复" title="快速回复:选择常用回复填入输入框(不自动发送)" @click="toggleQuickMenu">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
              <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
            </svg>
            <span class="sv-btn-label">回复</span>
          </button>
          <!-- 快速回复下拉(向上弹出) -->
          <div
            v-if="quickMenuOpen"
            class="sv-slash-menu sv-popover sv-popover-right"
            @mousedown.stop.prevent
          >
            <button
              v-for="r in enabledQuickReplies"
              :key="r.id"
              class="sv-slash-item"
              title="点击填入输入框"
              @mousedown.prevent="fillQuickReply(r)"
            >
              <b>{{ r.label || r.name }}</b>
              <span class="sv-slash-desc">{{ r.content }}</span>
            </button>
            <div v-if="enabledQuickReplies.length === 0" class="sv-slash-empty">
              <span>暂无启用的快速回复(可在「快速回复」管理中创建)</span>
            </div>
          </div>
        </div>

        <!-- 选择文件按钮(最右) -->
        <button class="sv-btn-attach" aria-label="选择文件" title="选择文件发送给模型" @click="fileInput?.click()">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
            <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" />
          </svg>
          <span class="sv-btn-label">附件</span>
        </button>
        <input
          ref="fileInput"
          type="file"
          multiple
          accept="image/*,.txt,.md,.json,.js,.ts,.py,.html,.css,.pdf,.doc,.docx"
          class="hidden"
          @change="onFilePicked"
        />
      </div>
    </div>
    </div>
  </footer>
</template>

<style scoped>
.sv-composer-actions { display: flex; align-items: center; gap: var(--space-1-5); flex: none; margin-left: auto; }
.sv-mobile-mode-wrap { display: none; }
/* V4 桌面普朗错层输入控制台:居中 748px + 2px 承重墨框 + 左上朱红脊 + 暖纸偏移 */
@media (min-width: 768px) {
  .sv-inputbar {
    padding: var(--space-2) clamp(var(--space-5), 4vw, var(--space-8)) var(--space-4);
    border-top: 0;
    background: var(--sv-paper);
  }
  .sv-input-console {
    width: 100%;
    max-width: var(--measure-chat);
    margin: 0 auto;
    background: var(--sv-surface-elevated);
    border: 2px solid var(--sv-ink);
    box-shadow: var(--shadow-proun);
    position: relative;
  }
  .sv-input-console::before {
    content: '';
    position: absolute;
    left: -2px;
    top: -2px;
    width: 96px;
    height: 3px;
    background: var(--sv-red);
    pointer-events: none;
  }
  .sv-inputbox { gap: 0; }
  .sv-inputbox textarea {
    border: 0;
    background: transparent;
    padding: var(--space-3) var(--space-4) var(--space-2-5);
  }
  .sv-btn-send {
    min-width: 76px;
    border: 0;
    border-left: 1px solid var(--sv-line);
    background: var(--sv-red);
    color: var(--sv-white);
  }
  .sv-input-toolbar {
    padding: var(--space-1-5) var(--space-3);
    border-top: 1px solid var(--sv-line);
    background: transparent;
    gap: var(--space-2);
  }
  .sv-mode, .sv-auth-toggle { border-width: var(--bw-thin); border-color: var(--sv-line-strong); box-shadow: none; }
  .sv-mode button, .sv-auth-toggle button { min-height: 28px; }
  .sv-mode button:not(.active), .sv-auth-toggle button:not(.active) { background: transparent; color: var(--sv-ink-faint); }
  .sv-mode button.active { box-shadow: inset 0 -2px 0 var(--sv-red); }
  .sv-mode-idx {
    display: inline;
    margin-right: var(--space-1);
    font-family: var(--font-mono);
    font-size: 9.5px;
    opacity: 0.6;
  }
  .sv-mode button.active .sv-mode-idx { color: var(--sv-yellow); opacity: 1; }
  .sv-composer-actions .sv-btn-attach { border-color: var(--sv-line-strong); box-shadow: none; }
}
/* ===== 输入卡(UIQ-4):白色 composer + 2px 黑框;聚焦时顶线转红 =====
   输入区整体仍是粉色平面(surface),但真正的输入面是一张白卡;
   这样文字、光标、发送键都在同一张「纸」上,不再与粉色底混层。 */
.sv-inputbox {
  align-items: stretch;
  gap: var(--space-3);
  position: relative;
}
.sv-inputbox textarea {
  border: 1px solid var(--sv-line-strong);
  background: var(--sv-white);
  line-height: var(--lh-ui);
  padding: var(--space-3) var(--space-4);
  transition: border-color var(--dur-fast) var(--ease-standard),
    box-shadow var(--dur-fast) var(--ease-standard);
}
.sv-inputbox textarea:focus,
.sv-inputbox textarea:focus-visible {
  border-color: var(--sv-ink);
  box-shadow: inset 0 3px 0 0 var(--sv-red);
  outline: none;
}
.sv-inputbox textarea::placeholder {
  color: var(--sv-ink-faint);
}
/* 发送键:通高精密机械行动块(零位移动画抖动,悬停切构成绯红) */
.sv-btn-send {
  box-shadow: none;
  transition: background var(--dur-fast) var(--ease-standard),
    border-color var(--dur-fast) var(--ease-standard);
}
.sv-btn-send:hover:not(:disabled) {
  background: var(--sv-red);
  border-color: var(--sv-red);
  box-shadow: none;
  transform: none;
}
.sv-btn-send:active:not(:disabled) {
  background: var(--sv-red-deep);
  box-shadow: none;
  transform: none;
}

/* 模型选择:沿用全站 .sv-select 原生下拉箭头,不再叠画第二枚自绘 SVG 三角
   (2026-12-03 真渲染实测:原 appearance:none + SVG 背景在内置 Chromium/WebView 下
   出现双三角 ▾▼,且与顶栏/设置/任务台的原生 .sv-select 观感不一)。 */
.sv-model-select {
  height: calc(var(--control-h-sm) + 2px);
  line-height: var(--control-h-sm);
  border: var(--bw-thin) solid var(--sv-ink);
  background-color: var(--sv-white);
  padding: 0 var(--space-2);
  font-size: var(--text-xs);
  color: var(--sv-ink);
  cursor: pointer;
  /* UIVIS-2/UI-B1:工具栏里唯一可让位的控件——吃掉剩余宽,最小 180px。
     改前 `flex: none` 使它在窄主区下也被钉在原宽,只能整块掉行,把工具栏拆成三行。
     180px 是模型名的可读下限(少于它就只能看到几个字符,等于没有选择器)。 */
  flex: 1 1 180px;
  min-width: 0;
  width: auto;
}
.sv-model-select:focus-visible {
  border-color: var(--sv-red);
}

/* 窄屏(<768px):工具栏拥挤,模型名限宽 */
@media (max-width: 767px) {
  .sv-model-select {
    max-width: 132px;
  }
}

/* 移动端输入区观感复排(2026-11-06):实机反馈「输入框与发送键各占一块硬框、
   工具条三层黑边叠在一起」。只改窄屏:
   ① 输入卡是唯一的主表面(1px 墨线);发送键压在卡内右下,不再单独长一个框;
      窄屏初始只留一行高度,输入后再由 autoGrow 撑开;
   ② 工具条只留一条发丝顶线:模式/授权/模型/附件都去边框,选中态才落墨块/粉块;
      这样第二行不再是「仪表盘」,而是一条安静的设置行;
   ③ 模型下拉的 40px 来自全局 .sv-select 的 height,必须显式覆盖。
   放在组件 scoped 块:输入区 DOM 全部由本组件渲染,不占全局域行数。 */
@media (max-width: 767px) {
  /* V4 手机错层雕塑输入台(~94px):合并为单行 32px 精简控制带,模式芯片向上弹面板 */
  .sv-inputbar {
    padding: var(--space-2) var(--space-3) var(--space-2-5);
    border: 0;
    border-top: 1px solid var(--sv-line-strong);
    background: var(--sv-paper);
  }
  .sv-input-console {
    background: var(--sv-surface-elevated);
    border: 2px solid var(--sv-ink);
    box-shadow: var(--shadow-proun);
    position: relative;
  }
  .sv-input-console::before {
    content: '';
    position: absolute;
    left: -2px;
    top: -2px;
    width: 64px;
    height: 3px;
    background: var(--sv-red);
    pointer-events: none;
  }
  .sv-inputbox { display: block; position: relative; }
  .sv-inputbox textarea {
    display: block;
    width: 100%;
    min-height: 46px;
    padding: var(--space-2-5) calc(var(--space-6) * 2) var(--space-2-5) var(--space-3);
    border: 0;
    background: transparent;
    font-size: 16px;
    line-height: 1.45;
  }
  .sv-inputbox textarea:focus,
  .sv-inputbox textarea:focus-visible {
    border: 0;
    box-shadow: inset 0 2px 0 0 var(--sv-red);
  }
  .sv-btn-send {
    position: absolute;
    right: 4px;
    bottom: 4px;
    width: 38px;
    height: 38px;
    min-height: 38px;
    padding: 0;
    border: 1px solid var(--sv-red);
    background: var(--sv-red);
    color: var(--sv-white);
    box-shadow: none;
  }
  .sv-btn-send:disabled {
    background: transparent;
    border-color: var(--sv-line-strong);
    color: var(--sv-ink-faint);
  }
  .sv-input-toolbar {
    display: flex;
    flex-wrap: nowrap;
    align-items: center;
    padding: var(--space-1) var(--space-2);
    gap: var(--space-1-5);
    border-top: 1px solid var(--sv-line);
    background: transparent;
  }
  .sv-mobile-mode-wrap { display: block; flex: none; }
  .sv-mobile-mode-chip {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    height: 28px;
    padding: 0 var(--space-2);
    border: 0;
    background: var(--sv-ink);
    color: var(--sv-white);
    font-family: var(--font-mono);
    font-size: var(--text-2xs);
    font-weight: 800;
    letter-spacing: 0.04em;
    white-space: nowrap;
    cursor: pointer;
    box-shadow: inset 0 -2px 0 var(--sv-red);
  }
  .sv-mchip-idx { color: var(--sv-yellow); font-size: 10px; }
  .sv-mchip-auth { color: var(--sv-pink); font-weight: 700; }
  .sv-mchip-caret { opacity: 0.72; }
  .sv-mode-sheet {
    position: absolute;
    left: 0;
    bottom: calc(100% + var(--space-2));
    width: 248px;
    padding: var(--space-2-5);
    border: 2px solid var(--sv-ink);
    background: var(--sv-surface-elevated);
    box-shadow: var(--shadow-ctx);
    z-index: var(--z-popover);
  }
  .sv-mode-sheet-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding-bottom: var(--space-1-5);
    border-bottom: 1px solid var(--sv-line);
    font-size: var(--text-2xs);
    font-weight: 800;
    letter-spacing: 0.1em;
    color: var(--sv-ink-dim);
  }
  .sv-mode-sheet-close {
    border: 0;
    background: transparent;
    color: var(--sv-ink-faint);
    font-size: var(--text-xs);
    cursor: pointer;
    padding: 0 var(--space-1);
  }
  .sv-mode-sheet-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-1-5);
    margin-top: var(--space-2);
  }
  .sv-mode-sheet-sub {
    margin-top: var(--space-2-5);
    padding-top: var(--space-2);
    border-top: 1px solid var(--sv-line);
    font-size: var(--text-2xs);
    font-weight: 700;
    color: var(--sv-ink-faint);
  }
  .sv-mode-sheet-auth {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--space-1);
    margin-top: var(--space-1-5);
  }
  .sv-mode-sheet-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-1);
    min-height: 34px;
    padding: 0 var(--space-1-5);
    border: 1px solid var(--sv-line-strong);
    background: transparent;
    color: var(--sv-ink);
    font-family: var(--font-mono);
    font-size: var(--text-2xs);
    font-weight: 700;
    cursor: pointer;
  }
  .sv-mode-sheet-btn em { font-style: normal; opacity: 0.55; }
  .sv-mode-sheet-btn.active {
    background: var(--sv-ink);
    border-color: var(--sv-ink);
    color: var(--sv-white);
    box-shadow: inset 0 -2px 0 var(--sv-red);
  }
  .sv-mode-sheet-btn.active em { color: var(--sv-yellow); opacity: 1; }
  /* 窄屏隐藏旧双行展开条,由上方芯片面板承接 */
  .sv-mode,
  .sv-auth-mode { display: none; }
  .sv-mode button { min-height: 30px; padding: 0 var(--space-2); border: 0; background: transparent; color: var(--sv-ink-faint); font-size: var(--text-xs); letter-spacing: 0.04em; }
  .sv-mode button.active { background: var(--sv-ink); color: var(--sv-white); }
  .sv-auth-toggle { border: 0; box-shadow: none; }
  .sv-auth-toggle button { min-height: 30px; padding: 0 var(--space-2); background: transparent; color: var(--sv-ink-faint); }
  .sv-auth-toggle button.active { background: var(--sv-pink-dark); color: var(--sv-white); }
  /* 全局 .sv-select 固定 height:40px,只写 min-height 压不住 */
  .sv-model-select {
    flex: 1 1 0;
    max-width: none;
    height: 30px;
    min-height: 30px;
    line-height: 30px;
    padding: 0 var(--space-4) 0 var(--space-1);
    border: 0;
    background-color: transparent;
    font-size: var(--text-xs);
    color: var(--sv-ink-soft);
  }
  .sv-input-toolbar .sv-btn-attach {
    min-width: 30px;
    min-height: 30px;
    height: 30px;
    border: 0;
    background: transparent;
    color: var(--sv-ink-soft);
  }
}
</style>
