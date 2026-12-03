import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  askConfirm,
  askPrompt,
  cancelActiveDialog,
  dismissToast,
  resetFeedbackState,
  showToast,
  submitActiveDialog,
  useFeedbackState,
} from './useFeedback';

afterEach(() => {
  resetFeedbackState();
  vi.useRealTimers();
});

describe('useFeedback 全局非阻塞 Toast/确认/输入状态机', () => {
  it('Toast 自动定时消失、手动关闭且最多保留 4 条', () => {
    vi.useFakeTimers();
    const { toasts } = useFeedbackState();
    for (let i = 1; i <= 5; i++) showToast(`msg-${i}`, 'info', 2000);
    expect(toasts.value.map((t) => t.message)).toEqual(['msg-2', 'msg-3', 'msg-4', 'msg-5']);

    const firstId = toasts.value[0].id;
    dismissToast(firstId);
    expect(toasts.value).toHaveLength(3);

    vi.advanceTimersByTime(2100);
    expect(toasts.value).toHaveLength(0);
  });

  it('askConfirm 与 askPrompt 按 FIFO 排队并准确 resolve 结果', async () => {
    const { activeDialog } = useFeedbackState();
    const p1 = askConfirm({ title: '删除', message: '确认删除？', danger: true });
    const p2 = askPrompt({ title: '重命名', defaultValue: '旧标题' });

    expect(activeDialog.value?.kind).toBe('confirm');
    expect(activeDialog.value?.danger).toBe(true);
    submitActiveDialog();
    expect(await p1).toBe(true);

    expect(activeDialog.value?.kind).toBe('prompt');
    expect(activeDialog.value?.defaultValue).toBe('旧标题');
    submitActiveDialog('新标题');
    expect(await p2).toBe('新标题');
    expect(activeDialog.value).toBeNull();
  });

  it('取消确认返回 false，取消输入返回 null', async () => {
    const p1 = askConfirm('要继续吗？');
    cancelActiveDialog();
    expect(await p1).toBe(false);

    const p2 = askPrompt({ title: '输入名称' });
    cancelActiveDialog();
    expect(await p2).toBeNull();
  });

  it('P1-3:生产源码零残留原生阻塞 window.alert / window.confirm（useFeedback 回退与 sandbox 除外）', () => {
    const sources = import.meta.glob<string>(
      ['../*.{ts,vue}', '../{api,components,composables,contracts,mvu,stores,theme,utils,visual}/**/*.{ts,vue}', '!**/*.test.ts'],
      { query: '?raw', import: 'default', eager: true },
    );
    const entries = Object.entries(sources);
    expect(entries.length).toBeGreaterThan(50);
    const hits: string[] = [];
    for (const [rel, text] of entries) {
      if (rel === './useFeedback.ts' || rel.endsWith('/composables/useFeedback.ts')) continue;
      const lines = text.split(/\r?\n/);
      lines.forEach((line, idx) => {
        const trimmed = line.trim();
        if (trimmed.startsWith('//') || trimmed.startsWith('*')) return;
        if (/\b(?:window\.)?(?:alert|confirm)\s*\(/.test(line) && !/\bfunction\s+confirm\s*\(/.test(line)) {
          hits.push(`${rel}:${idx + 1}: ${trimmed}`);
        }
      });
    }
    expect(hits).toEqual([]);
  });
});
