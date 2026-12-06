/**
 * 前端性能档位:只做保守的能力判定,供 CSS(模糊强度)与 WebGL(帧率/分辨率)共用。
 *
 * GLASS-C1(2026-12-03):支持响应视口断点变化动态重算(窄窗启动再拉宽不再永久锁死 low)。
 */
export type PerfTier = 'high' | 'low';

export interface PerfTierInput {
  cores?: number;
  /** Chromium 的 navigator.deviceMemory(GB);其它浏览器可能缺失 */
  deviceMemory?: number;
  /** 视口是否为窄屏/移动端(<768px) */
  mobile?: boolean;
}

export function resolvePerfTier(input: PerfTierInput = {}): PerfTier {
  if (input.mobile === true) return 'low';
  if (typeof input.cores === 'number' && input.cores > 0 && input.cores <= 4) return 'low';
  if (typeof input.deviceMemory === 'number' && input.deviceMemory > 0 && input.deviceMemory <= 4) return 'low';
  return 'high';
}

/** 写到 <html> 上,供主题 CSS 的 [data-perf-tier] 规则读取;null 时静默跳过。 */
export function applyPerfTier(root: HTMLElement | null, tier: PerfTier): void {
  if (!root) return;
  root.dataset.perfTier = tier;
}

export interface PerfMediaQueryLike {
  readonly matches: boolean;
  addEventListener?: (type: 'change', listener: (ev: { matches: boolean }) => void) => void;
  removeEventListener?: (type: 'change', listener: (ev: { matches: boolean }) => void) => void;
}

export interface PerfMediaHostLike {
  matchMedia: (query: string) => PerfMediaQueryLike;
}

/**
 * 监听窄屏媒体查询变化并在桌面拉宽时自动升级档位(GLASS-C1)。
 * 返回清理函数，便于测试或卸载时解绑。
 */
export function installPerfTierSync(
  root: HTMLElement | null,
  hardware: Omit<PerfTierInput, 'mobile'>,
  win: PerfMediaHostLike | undefined = typeof window !== 'undefined' ? window : undefined,
): { tier: PerfTier; stop: () => void } {
  const mql = typeof win?.matchMedia === 'function' ? win.matchMedia('(max-width: 767px)') : null;
  const compute = (mobile: boolean): PerfTier => {
    const next = resolvePerfTier({ ...hardware, mobile });
    applyPerfTier(root, next);
    return next;
  };
  const tier = compute(mql?.matches ?? false);
  const onChange = (ev: { matches: boolean }): void => {
    compute(ev.matches);
  };
  if (mql && typeof mql.addEventListener === 'function') {
    mql.addEventListener('change', onChange);
  }
  return {
    tier,
    stop: () => {
      if (mql && typeof mql.removeEventListener === 'function') {
        mql.removeEventListener('change', onChange);
      }
    },
  };
}
