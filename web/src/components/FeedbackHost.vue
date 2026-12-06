<script setup lang="ts">
// 全局非阻塞 Toast 与确认/输入弹窗宿主(挂载在 App.vue 最外层,z-index 高于所有业务模态)
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import {
  cancelActiveDialog,
  dismissToast,
  registerFeedbackHost,
  submitActiveDialog,
  useFeedbackState,
} from '../composables/useFeedback';
import { useDialogFocus } from '../composables/useDialogFocus';

const { toasts, activeDialog } = useFeedbackState();
const dialogMaskEl = ref<HTMLElement | null>(null);
const promptInputEl = ref<HTMLInputElement | null>(null);
const promptDraft = ref('');
let unregisterHost: (() => void) | null = null;

onMounted(() => {
  unregisterHost = registerFeedbackHost();
});

onBeforeUnmount(() => {
  unregisterHost?.();
  unregisterHost = null;
});

useDialogFocus(dialogMaskEl, () => {
  if (activeDialog.value) cancelActiveDialog();
});

watch(activeDialog, async (dlg) => {
  if (!dlg) return;
  promptDraft.value = dlg.defaultValue;
  await nextTick();
  if (dlg.kind === 'prompt' && promptInputEl.value) {
    promptInputEl.value.focus();
    promptInputEl.value.select();
  }
});

function onConfirm(): void {
  if (!activeDialog.value) return;
  if (activeDialog.value.kind === 'prompt') {
    submitActiveDialog(promptDraft.value);
  } else {
    submitActiveDialog();
  }
}
</script>

<template>
  <!-- Toast 浮层 -->
  <TransitionGroup
    v-if="toasts.length"
    name="kd-toast"
    tag="div"
    class="kd-toast-stack"
    role="status"
    aria-live="polite"
  >
    <div
      v-for="t in toasts"
      :key="t.id"
      class="kd-toast-item"
      :class="`kd-toast-${t.variant}`"
      @click="dismissToast(t.id)"
    >
      <span class="kd-toast-text">{{ t.message }}</span>
      <button type="button" class="kd-toast-close" aria-label="关闭提示">×</button>
    </div>
  </TransitionGroup>

  <!-- 确认 / 输入弹窗(带 sv-modal-mask 类以协同 useDialogFocus 最上层判定) -->
  <Transition name="sv-fade">
    <div
      v-if="activeDialog"
      ref="dialogMaskEl"
      class="sv-modal-mask kd-dialog-mask"
      role="dialog"
      aria-modal="true"
      @click.self="cancelActiveDialog"
    >
      <div class="kd-dialog-card">
        <div class="kd-dialog-head">
          <span class="kd-dialog-title">
            <span class="sv-supreme" :class="activeDialog.danger ? 'red' : 'pink'" aria-hidden="true" />
            {{ activeDialog.title }}
          </span>
          <button type="button" class="sv-icon-btn kd-dialog-close" aria-label="关闭" @click="cancelActiveDialog">✕</button>
        </div>
        <div class="kd-dialog-body">
          <p v-if="activeDialog.message" class="kd-dialog-msg">{{ activeDialog.message }}</p>
          <input
            v-if="activeDialog.kind === 'prompt'"
            ref="promptInputEl"
            v-model="promptDraft"
            type="text"
            class="sv-input kd-dialog-input"
            :placeholder="activeDialog.placeholder"
            @keydown.enter.prevent="onConfirm"
          />
        </div>
        <div class="kd-dialog-actions">
          <button type="button" class="sv-btn ghost sv-btn-sm" @click="cancelActiveDialog">
            {{ activeDialog.cancelText }}
          </button>
          <button
            type="button"
            class="sv-btn sv-btn-sm"
            :class="activeDialog.danger ? 'danger' : 'primary'"
            @click="onConfirm"
          >
            {{ activeDialog.confirmText }}
          </button>
        </div>
      </div>
    </div>
  </Transition>
</template>

<style scoped>
.kd-toast-stack {
  position: fixed;
  top: var(--space-4);
  right: var(--space-4);
  z-index: calc(var(--z-splash) + 20);
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  max-width: 360px;
  pointer-events: none;
}
.kd-toast-item {
  pointer-events: auto;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2);
  padding: var(--space-2-5) var(--space-3);
  border-radius: var(--radius);
  background: var(--sv-white);
  color: var(--sv-ink);
  border: var(--bw) solid var(--sv-ink);
  border-left-width: 4px;
  box-shadow: var(--shadow-card);
  font-size: var(--text-sm);
  line-height: 1.45;
  cursor: pointer;
  transition: transform var(--dur-fast) var(--ease-out), opacity var(--dur-fast) var(--ease-out);
}
.kd-toast-enter-active,
.kd-toast-leave-active {
  transition: transform var(--dur-normal) var(--ease-out), opacity var(--dur-normal) var(--ease-out);
}
.kd-toast-enter-from,
.kd-toast-leave-to {
  opacity: 0;
  transform: translateX(var(--space-4));
}
.kd-toast-info { border-left-color: var(--sv-blue); }
.kd-toast-success { border-left-color: var(--sv-green); }
.kd-toast-error { border-left-color: var(--sv-red); }
.kd-toast-text { min-width: 0; word-break: break-word; }
.kd-toast-close {
  flex: none;
  min-width: 24px;
  min-height: 24px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: 0;
  background: transparent;
  color: var(--sv-ink-soft);
  font-size: var(--text-base);
  line-height: 1;
  padding: 0;
  cursor: pointer;
  transition: color var(--dur-fast) var(--ease-standard), background var(--dur-fast) var(--ease-standard);
}
.kd-toast-close:hover {
  color: var(--sv-ink);
  background: var(--sv-pink-light);
}
.kd-dialog-mask {
  z-index: calc(var(--z-splash) + 10);
}
.kd-dialog-card {
  width: min(440px, calc(100vw - var(--space-8)));
  border-radius: var(--radius);
  background: var(--sv-surface-elevated);
  border: var(--bw-heavy) solid var(--sv-ink);
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
}
.kd-dialog-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  padding: var(--space-3) var(--space-4);
  background: var(--sv-ink);
  color: var(--sv-white);
  border-bottom: var(--bw) solid var(--sv-pink-deep);
}
.kd-dialog-title {
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
  font-weight: 800;
  font-size: var(--text-base);
  letter-spacing: 0.04em;
}
.kd-dialog-close {
  color: var(--sv-white);
  border-color: var(--sv-on-ink-soft);
  background: transparent;
}
.kd-dialog-close:hover {
  background: var(--sv-pink-deep);
  border-color: var(--sv-pink-deep);
  color: var(--sv-white);
}
.kd-dialog-head :focus-visible {
  outline-color: var(--sv-white);
}
.kd-dialog-body {
  padding: var(--space-4);
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
}
.kd-dialog-msg {
  margin: 0;
  font-size: var(--text-sm);
  line-height: var(--lh-body);
  white-space: pre-line;
  color: var(--sv-ink);
}
.kd-dialog-input {
  width: 100%;
  padding: var(--space-2) var(--space-2-5);
  border: var(--bw) solid var(--sv-ink);
  background: var(--sv-white);
  color: var(--sv-ink);
  font-size: var(--text-sm);
}
.kd-dialog-actions {
  display: flex;
  justify-content: flex-end;
  gap: var(--space-2);
  padding: var(--space-3) var(--space-4);
  background: var(--sv-pink-light);
  border-top: var(--bw-thin) solid var(--sv-line-strong);
}
@media (max-width: 767px) {
  .kd-toast-stack {
    top: var(--space-3);
    left: var(--space-3);
    right: var(--space-3);
    max-width: none;
  }
  .kd-dialog-mask {
    padding-bottom: calc(var(--mobile-nav-h, 56px) + var(--safe-bottom, 0px));
  }
}
</style>
