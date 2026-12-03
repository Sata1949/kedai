// 任务工作区与附件尺寸共享组合式(P1-1):TaskBoardEmpty 与 TaskComposer 共用最近工作区、
// 原生目录选择与 CODE-4 防抖画像探测,避免双发起台维护两套漂移逻辑。
import { computed, onBeforeUnmount, ref, watch, type WritableComputedRef } from 'vue';
import { probeWorkspace } from '../api/workspace';
import type { WorkspaceProfile } from '../api';
import { inTauri, isAndroidTauri } from '../platform';
import { useAppStore } from '../store';

export const WS_RECENT_KEY = 'kedai.taskWorkspace.recent.v1';
const WS_RECENT_MAX = 8;
const WS_RECENT_SHOW = 3;

export function loadRecentWorkspaces(): string[] {
  try {
    const raw = localStorage.getItem(WS_RECENT_KEY);
    if (!raw) return [];
    const arr: unknown = JSON.parse(raw);
    if (!Array.isArray(arr)) return [];
    return arr
      .filter((x): x is string => typeof x === 'string' && x.trim() !== '')
      .slice(0, WS_RECENT_MAX);
  } catch {
    return [];
  }
}

/** 待上传附件展示大小(与任务详情附件清单同口径) */
export function formatAttachmentSize(bytes: number): string {
  const kb = 1024;
  if (bytes < kb) return `${bytes} B`;
  if (bytes < kb * kb) return `${(bytes / kb).toFixed(1)} KB`;
  if (bytes < kb * kb * kb) return `${(bytes / (kb * kb)).toFixed(1)} MB`;
  return `${(bytes / (kb * kb * kb)).toFixed(1)} GB`;
}

export function useTaskWorkspace(workspacePath: WritableComputedRef<string>) {
  const store = useAppStore();
  const canPickDir = inTauri && !isAndroidTauri;
  const wsHintVisible = computed(
    () => store.taskCodingBundleEnabled && !workspacePath.value.trim(),
  );

  const recentWorkspaces = ref<string[]>(loadRecentWorkspaces());
  const recentWorkspacesShown = computed(() => recentWorkspaces.value.slice(0, WS_RECENT_SHOW));

  function rememberWorkspace(p: string): void {
    const trimmed = p.trim();
    if (!trimmed) return;
    const next = [trimmed, ...recentWorkspaces.value.filter((x) => x !== trimmed)].slice(0, WS_RECENT_MAX);
    recentWorkspaces.value = next;
    try {
      localStorage.setItem(WS_RECENT_KEY, JSON.stringify(next));
    } catch {
      // 隐私模式等写入失败:不影响任务创建
    }
  }

  async function pickWorkspaceDir(): Promise<string | null> {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const picked = await open({ directory: true, multiple: false, title: '选择任务工作区' });
    if (typeof picked === 'string') {
      workspacePath.value = picked;
      return picked;
    }
    return null;
  }

  const wsProfile = ref<WorkspaceProfile | null>(null);
  const wsProbeError = ref('');
  let wsProbeSeq = 0;
  let wsProbeTimer: ReturnType<typeof setTimeout> | null = null;

  function clearWsProbe(): void {
    if (wsProbeTimer) {
      clearTimeout(wsProbeTimer);
      wsProbeTimer = null;
    }
  }

  async function runWsProbe(p: string): Promise<void> {
    const seq = ++wsProbeSeq;
    try {
      const profile = await probeWorkspace(p);
      if (seq !== wsProbeSeq) return;
      wsProfile.value = profile;
      wsProbeError.value = '';
    } catch (err) {
      if (seq !== wsProbeSeq) return;
      wsProfile.value = null;
      wsProbeError.value = (err as Error).message;
    }
  }

  watch(
    workspacePath,
    () => {
      clearWsProbe();
      wsProbeSeq += 1;
      wsProfile.value = null;
      wsProbeError.value = '';
      const p = workspacePath.value.trim();
      if (!p) return;
      wsProbeTimer = setTimeout(() => void runWsProbe(p), 300);
    },
    { immediate: true },
  );

  onBeforeUnmount(() => {
    clearWsProbe();
    wsProbeSeq += 1;
  });

  return {
    canPickDir,
    wsHintVisible,
    recentWorkspaces,
    recentWorkspacesShown,
    rememberWorkspace,
    pickWorkspaceDir,
    wsProfile,
    wsProbeError,
  };
}
