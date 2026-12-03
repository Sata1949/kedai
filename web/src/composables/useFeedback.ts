// 全局非阻塞反馈状态机(Phase 3:替代阻塞式 window.alert / window.confirm / window.prompt)
import { readonly, ref } from 'vue';

export type ToastVariant = 'info' | 'success' | 'error';

export interface ToastItem {
  id: number;
  message: string;
  variant: ToastVariant;
}

export interface ConfirmOptions {
  title?: string;
  message: string;
  confirmText?: string;
  cancelText?: string;
  danger?: boolean;
}

export interface PromptOptions {
  title: string;
  message?: string;
  defaultValue?: string;
  placeholder?: string;
  confirmText?: string;
  cancelText?: string;
}

export interface ActiveDialog {
  kind: 'confirm' | 'prompt';
  title: string;
  message: string;
  confirmText: string;
  cancelText: string;
  danger: boolean;
  defaultValue: string;
  placeholder: string;
}

interface PendingDialogEntry {
  dialog: ActiveDialog;
  resolveConfirm?: (ok: boolean) => void;
  resolvePrompt?: (value: string | null) => void;
}

const toasts = ref<ToastItem[]>([]);
const activeDialog = ref<ActiveDialog | null>(null);
const dialogQueue: PendingDialogEntry[] = [];
let currentEntry: PendingDialogEntry | null = null;
let toastSeq = 0;
let mountedHostCount = 0;
const toastTimers = new Map<number, ReturnType<typeof setTimeout>>();

/** 由 FeedbackHost 挂载/卸载时登记:宿主在场时 100% 走非阻塞弹窗,离屏单测无宿主时兼容 window.confirm/prompt 桩 */
export function registerFeedbackHost(): () => void {
  mountedHostCount += 1;
  return () => {
    mountedHostCount = Math.max(0, mountedHostCount - 1);
  };
}

/** 弹出轻量非阻塞 Toast 提示(默认 3.2 秒自动消失) */
export function showToast(
  message: string,
  variant: ToastVariant = 'info',
  durationMs = 3200,
): number {
  const id = ++toastSeq;
  // 最多同时保留 4 条,避免连续触发刷屏
  const next = [...toasts.value.slice(-3), { id, message, variant }];
  toasts.value = next;
  if (durationMs > 0) {
    const timer = setTimeout(() => dismissToast(id), durationMs);
    toastTimers.set(id, timer);
  }
  return id;
}

/** 关闭指定 Toast */
export function dismissToast(id: number): void {
  const timer = toastTimers.get(id);
  if (timer) {
    clearTimeout(timer);
    toastTimers.delete(id);
  }
  toasts.value = toasts.value.filter((t) => t.id !== id);
}

function pumpDialogQueue(): void {
  if (currentEntry || dialogQueue.length === 0) return;
  currentEntry = dialogQueue.shift() ?? null;
  activeDialog.value = currentEntry ? currentEntry.dialog : null;
}

/** 弹出非阻塞确认弹窗(替代 window.confirm;无宿主挂载的独立单测回退 confirm 桩,兼容 node/jsdom) */
export function askConfirm(input: string | ConfirmOptions): Promise<boolean> {
  const opts: ConfirmOptions = typeof input === 'string' ? { message: input } : input;
  const fallbackConfirm =
    typeof window !== 'undefined'
      ? window.confirm
      : typeof globalThis.confirm === 'function'
        ? globalThis.confirm
        : undefined;
  if (mountedHostCount === 0 && typeof fallbackConfirm === 'function') {
    return Promise.resolve(fallbackConfirm(opts.message));
  }
  return new Promise<boolean>((resolve) => {
    dialogQueue.push({
      dialog: {
        kind: 'confirm',
        title: opts.title ?? '请确认',
        message: opts.message,
        confirmText: opts.confirmText ?? '确定',
        cancelText: opts.cancelText ?? '取消',
        danger: Boolean(opts.danger),
        defaultValue: '',
        placeholder: '',
      },
      resolveConfirm: resolve,
    });
    pumpDialogQueue();
  });
}

/** 弹出非阻塞文本输入弹窗(替代 window.prompt;无宿主挂载的独立单测回退 prompt 桩,兼容 node/jsdom) */
export function askPrompt(opts: PromptOptions): Promise<string | null> {
  const fallbackPrompt =
    typeof window !== 'undefined'
      ? window.prompt
      : typeof globalThis.prompt === 'function'
        ? globalThis.prompt
        : undefined;
  if (mountedHostCount === 0 && typeof fallbackPrompt === 'function') {
    return Promise.resolve(fallbackPrompt(opts.message ? `${opts.title}\n${opts.message}` : opts.title, opts.defaultValue ?? ''));
  }
  return new Promise<string | null>((resolve) => {
    dialogQueue.push({
      dialog: {
        kind: 'prompt',
        title: opts.title,
        message: opts.message ?? '',
        confirmText: opts.confirmText ?? '确定',
        cancelText: opts.cancelText ?? '取消',
        danger: false,
        defaultValue: opts.defaultValue ?? '',
        placeholder: opts.placeholder ?? '',
      },
      resolvePrompt: resolve,
    });
    pumpDialogQueue();
  });
}

/** 提交当前确认/输入弹窗结果 */
export function submitActiveDialog(inputValue?: string): void {
  const entry = currentEntry;
  if (!entry) return;
  currentEntry = null;
  activeDialog.value = null;
  if (entry.dialog.kind === 'confirm') {
    entry.resolveConfirm?.(true);
  } else {
    entry.resolvePrompt?.(inputValue ?? '');
  }
  pumpDialogQueue();
}

/** 取消当前确认/输入弹窗 */
export function cancelActiveDialog(): void {
  const entry = currentEntry;
  if (!entry) return;
  currentEntry = null;
  activeDialog.value = null;
  if (entry.dialog.kind === 'confirm') {
    entry.resolveConfirm?.(false);
  } else {
    entry.resolvePrompt?.(null);
  }
  pumpDialogQueue();
}

/** 供测试复位全局反馈状态 */
export function resetFeedbackState(): void {
  for (const t of toastTimers.values()) clearTimeout(t);
  toastTimers.clear();
  toasts.value = [];
  while (currentEntry) cancelActiveDialog();
  while (dialogQueue.length > 0) {
    const item = dialogQueue.shift();
    item?.resolveConfirm?.(false);
    item?.resolvePrompt?.(null);
  }
}

export function useFeedbackState() {
  return {
    toasts: readonly(toasts),
    activeDialog: readonly(activeDialog),
  };
}
