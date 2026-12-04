// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { applyPerfTier, installPerfTierSync, resolvePerfTier, type PerfMediaHostLike } from './perfTier';

describe('perfTier 性能档位', () => {
  it('桌面高配走 high', () => {
    expect(resolvePerfTier({ cores: 8, deviceMemory: 8, mobile: false })).toBe('high');
  });

  it('低核数 / 低内存 / 移动端走 low', () => {
    expect(resolvePerfTier({ cores: 4, deviceMemory: 8, mobile: false })).toBe('low');
    expect(resolvePerfTier({ cores: 8, deviceMemory: 4, mobile: false })).toBe('low');
    expect(resolvePerfTier({ cores: 16, deviceMemory: 16, mobile: true })).toBe('low');
  });

  it('缺失能力信息时按高配处理,不误伤桌面', () => {
    expect(resolvePerfTier({})).toBe('high');
    expect(resolvePerfTier({ cores: 8 })).toBe('high');
  });

  it('applyPerfTier 写 html[data-perf-tier]', () => {
    const root = document.createElement('html');
    applyPerfTier(root, 'low');
    expect(root.dataset.perfTier).toBe('low');
    applyPerfTier(null, 'high');
    expect(root.dataset.perfTier).toBe('low');
  });

  it('GLASS-C1:窄窗启动判 low,拉宽跨过 767px 后自动升回 high', () => {
    let matches = true;
    const listeners: Array<(e: { matches: boolean }) => void> = [];
    const fakeWin: PerfMediaHostLike = {
      matchMedia: () => ({
        get matches() { return matches; },
        addEventListener: (_type, fn) => { listeners.push(fn); },
        removeEventListener: (_type, fn) => {
          const idx = listeners.indexOf(fn);
          if (idx >= 0) listeners.splice(idx, 1);
        },
      }),
    };
    const root = document.createElement('html');

    const handle = installPerfTierSync(root, { cores: 16, deviceMemory: 8 }, fakeWin);
    expect(handle.tier).toBe('low');
    expect(root.dataset.perfTier).toBe('low');

    matches = false;
    listeners.forEach((fn) => fn({ matches: false }));
    expect(root.dataset.perfTier).toBe('high');

    handle.stop();
    expect(listeners).toHaveLength(0);
  });

  it('GLASS-C1:硬件本身低配时即使拉宽跨过 767px 仍维持 low', () => {
    const listeners: Array<(e: { matches: boolean }) => void> = [];
    const fakeWin: PerfMediaHostLike = {
      matchMedia: () => ({
        matches: true,
        addEventListener: (_type, fn) => { listeners.push(fn); },
        removeEventListener: () => {},
      }),
    };
    const root = document.createElement('html');
    installPerfTierSync(root, { cores: 4, deviceMemory: 8 }, fakeWin);
    expect(root.dataset.perfTier).toBe('low');
    listeners.forEach((fn) => fn({ matches: false }));
    expect(root.dataset.perfTier).toBe('low');
  });
});
