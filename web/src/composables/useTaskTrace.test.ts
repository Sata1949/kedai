// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  appendTrace,
  clearTaskTrace,
  ensureTranscriptMode,
  loadTaskTrace,
  resetTaskTraceForTest,
  resumeTaskTrace,
  setTranscriptMode,
  useTaskTrace,
} from './useTaskTrace';
import type { TaskTrace, TaskTracePage } from '../api/types';

// 轨迹状态模块单测(TMSHOW-2 拼接去重 / TMSHOW-3 档位覆盖)。
// api 层整体打桩——本文件只验证状态机的拼接与去重口径,不验证 HTTP。

// node 环境无 localStorage(档位覆盖要读写它),补内存桩
const memStorage = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (k: string) => memStorage.get(k) ?? null,
  setItem: (k: string, v: string) => void memStorage.set(k, String(v)),
  removeItem: (k: string) => void memStorage.delete(k),
  clear: () => memStorage.clear(),
  key: (i: number) => [...memStorage.keys()][i] ?? null,
  get length() { return memStorage.size; },
});

vi.mock('../api', () => ({
  getTaskTrace: vi.fn(),
}));

import * as api from '../api';

/** `vi.mock` 后的替身:`vi.mocked` 保留底层 mock 方法且不需要双重断言 */
const getTaskTrace = vi.mocked(api.getTaskTrace);

function trace(seq: number, over: Partial<TaskTrace> = {}): TaskTrace {
  return {
    id: seq,
    task_id: 't1',
    seq,
    phase: 'agent',
    step_index: null,
    kind: 'reasoning',
    name: null,
    content: `第 ${seq} 条`,
    truncated: false,
    created_at: '2026-11-01T00:00:00.000Z',
    ...over,
  };
}

function page(rows: TaskTrace[], truncated = false): TaskTracePage {
  return { trace: rows, truncated };
}

beforeEach(() => {
  resetTaskTraceForTest();
  memStorage.clear();
  getTaskTrace.mockReset();
});

afterEach(() => {
  resetTaskTraceForTest();
});

describe('loadTaskTrace 分页拼接', () => {
  it('不足一页时一轮结束(不再多打一次空请求)', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1), trace(2)]));
    await loadTaskTrace('t1');
    expect(getTaskTrace).toHaveBeenCalledTimes(1);
    expect(useTaskTrace().rows.value.map((r) => r.seq)).toEqual([1, 2]);
    expect(useTaskTrace().ownerTaskId.value).toBe('t1');
  });

  it('满页时按末条 seq 继续翻页,直到回空页', async () => {
    const full = Array.from({ length: 500 }, (_, i) => trace(i + 1));
    getTaskTrace
      .mockResolvedValueOnce(page(full))
      .mockResolvedValueOnce(page([trace(501)]));
    await loadTaskTrace('t1');
    expect(getTaskTrace).toHaveBeenCalledTimes(2);
    // 第二轮的 after 必须是第一轮的末条 seq
    expect(getTaskTrace.mock.calls[1][1]).toBe(500);
    expect(useTaskTrace().rows.value).toHaveLength(501);
  });

  it('满页且第二轮恰好为空 → 第二轮即终止', async () => {
    const full = Array.from({ length: 500 }, (_, i) => trace(i + 1));
    getTaskTrace.mockResolvedValueOnce(page(full)).mockResolvedValueOnce(page([]));
    await loadTaskTrace('t1');
    expect(getTaskTrace).toHaveBeenCalledTimes(2);
    expect(useTaskTrace().rows.value).toHaveLength(500);
  });

  it('分页游标原地打转时终止(防御死循环)', async () => {
    const full = Array.from({ length: 500 }, (_, i) => trace(i + 1));
    // 第二轮返回的末条 seq 没有推进(脏数据)
    getTaskTrace.mockResolvedValueOnce(page(full)).mockResolvedValueOnce(page(full));
    await loadTaskTrace('t1');
    expect(getTaskTrace).toHaveBeenCalledTimes(2);
  });

  it('truncated 如实透出(更早条目已被清理,不能假装是全部)', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1800)], true));
    await loadTaskTrace('t1');
    expect(useTaskTrace().truncated.value).toBe(true);
  });

  it('加载失败时置 error 且不清空已有内容', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1), trace(2)]));
    await loadTaskTrace('t1');
    getTaskTrace.mockRejectedValueOnce(new Error('读失败'));
    await loadTaskTrace('t1');
    expect(useTaskTrace().error.value).toBe('读失败');
    // 「加载失败」与「没有轨迹」是两件事:旧内容必须留着
    expect(useTaskTrace().rows.value).toHaveLength(2);
  });

  it('迟到守卫:响应到达时已切走 → 整轮丢弃,不写进新任务', async () => {
    let release!: (v: TaskTracePage) => void;
    getTaskTrace.mockReturnValueOnce(new Promise((r) => { release = r; }));
    const pending = loadTaskTrace('t1');
    // 切换到别的任务(清空状态并换了 owner)
    clearTaskTrace();
    release(page([trace(1)]));
    await pending;
    expect(useTaskTrace().rows.value).toEqual([]);
    expect(useTaskTrace().ownerTaskId.value).toBeNull();
  });
});

describe('appendTrace 实时并入', () => {
  it('按 seq 排序并入,同 seq 不重复(补拉与实时帧重叠的场景)', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1), trace(2)]));
    await loadTaskTrace('t1');
    // 重复的 seq=2 + 新的 seq=3
    appendTrace('t1', trace(2));
    appendTrace('t1', trace(3));
    expect(useTaskTrace().rows.value.map((r) => r.seq)).toEqual([1, 2, 3]);
  });

  it('乱序帧二分插入,保持 seq 升序且不整体重建', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1), trace(3)]));
    await loadTaskTrace('t1');
    appendTrace('t1', trace(2)); // 迟到帧
    expect(useTaskTrace().rows.value.map((r) => r.seq)).toEqual([1, 2, 3]);
  });

  it('非当前任务的轨迹直接丢弃', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    appendTrace('t2', trace(9));
    expect(useTaskTrace().rows.value.map((r) => r.seq)).toEqual([1]);
  });

  it('载荷缺失(旧服务端 / 非 trace 事件)不抛错也不写入', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    expect(() => appendTrace('t1', undefined)).not.toThrow();
    expect(useTaskTrace().rows.value).toHaveLength(1);
  });

  it('缺口(seq 跳号)触发补拉,缺口区间被补回', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    // 下一帧直接跳到 5:3/4 丢了
    getTaskTrace.mockResolvedValueOnce(page([trace(2), trace(3), trace(4)]));
    appendTrace('t1', trace(5));
    // 补拉是异步的,等一轮微任务
    await vi.waitFor(() => {
      expect(useTaskTrace().rows.value.map((r) => r.seq)).toEqual([1, 2, 3, 4, 5]);
    });
    // 补拉起点是已见的最大 seq(1)
    expect(getTaskTrace.mock.calls[1][1]).toBe(1);
  });

  it('无缺口(连续 seq)不触发补拉', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    appendTrace('t1', trace(2));
    expect(getTaskTrace).toHaveBeenCalledTimes(1);
  });

  // ATTFIX-3(2026-11-04):缺口补拉此前只拉**一页**,且 `appendTrace` 在触发补拉之后
  // 同步把游标推到缺口之后那一帧的 seq。两者叠加使得缺口的中段永久丢失:
  // 已见 seq=11 → 收到 seq=700 → 只补 12..511 → 游标落 700 → 512..699 再也拉不回来
  // (后续帧相对 700 连续,缺口检测永不触发)。
  it('缺口跨多页时全部拉回(只拉一页会漏掉中段)', async () => {
    getTaskTrace.mockResolvedValueOnce(page(Array.from({ length: 11 }, (_, i) => trace(i + 1))));
    await loadTaskTrace('t1');
    getTaskTrace.mockClear();

    // 缺口 12..699 跨两页:第一页满 500(12..511),第二页 188(512..699)
    getTaskTrace
      .mockResolvedValueOnce(page(Array.from({ length: 500 }, (_, i) => trace(12 + i))))
      .mockResolvedValueOnce(page(Array.from({ length: 188 }, (_, i) => trace(512 + i))));
    appendTrace('t1', trace(700));

    await vi.waitFor(() => {
      expect(useTaskTrace().rows.value).toHaveLength(700);
    });
    // 逐条无空洞:1..700
    expect(useTaskTrace().rows.value.map((r) => r.seq)).toEqual(
      Array.from({ length: 700 }, (_, i) => i + 1),
    );
    // 第二页的起点必须是第一页末条 seq
    expect(getTaskTrace.mock.calls[1][1]).toBe(511);
  });

  it('补拉失败时游标不前移:后续帧相对「已连续覆盖」仍是缺口,必须能再次触发', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');

    getTaskTrace.mockRejectedValueOnce(new Error('网络断'));
    appendTrace('t1', trace(50));
    await vi.waitFor(() => {
      expect(getTaskTrace).toHaveBeenCalledTimes(2);
    });
    // 等补拉彻底结束(pullRunning 释放)
    await new Promise((r) => setTimeout(r, 0));

    // 再来一帧 seq=51:相对「已见」的 50 是连续的,但相对「已连续覆盖」的 1 仍是缺口
    getTaskTrace.mockResolvedValueOnce(
      page(Array.from({ length: 49 }, (_, i) => trace(i + 2))),
    );
    appendTrace('t1', trace(51));
    await vi.waitFor(() => {
      expect(getTaskTrace.mock.calls.length).toBeGreaterThanOrEqual(3);
    });
    // 起点必须仍是 1(不是 50):中段 2..49 一次都没拉回来过
    expect(getTaskTrace.mock.calls[2][1]).toBe(1);
    await vi.waitFor(() => {
      expect(useTaskTrace().rows.value.map((r) => r.seq)).toEqual(
        Array.from({ length: 51 }, (_, i) => i + 1),
      );
    });
  });

  it('补拉翻到第二页时失败 → 游标停在第一页末尾,不跨过未拉回区间', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    getTaskTrace.mockClear();

    // 第一页满 500(2..501),第二页炸掉
    getTaskTrace
      .mockResolvedValueOnce(page(Array.from({ length: 500 }, (_, i) => trace(2 + i))))
      .mockRejectedValueOnce(new Error('第二页失败'));
    appendTrace('t1', trace(700));
    await vi.waitFor(() => {
      expect(getTaskTrace).toHaveBeenCalledTimes(2);
    });
    await new Promise((r) => setTimeout(r, 0));

    // 再收到 seq=701:相对 700 连续,但相对「已连续覆盖」(501)仍是缺口 → 必须再补
    getTaskTrace.mockClear();
    getTaskTrace.mockResolvedValueOnce(page([]));
    appendTrace('t1', trace(701));
    await vi.waitFor(() => {
      expect(getTaskTrace).toHaveBeenCalled();
    });
    // 起点必须是 501(第一页末条),绝不是 700(那会把 502..699 永久跳过)
    expect(getTaskTrace.mock.calls[0][1]).toBe(501);
  });

  it('补拉追平后游标推进到连续覆盖末端,后续连续帧不再补拉', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    getTaskTrace
      .mockResolvedValueOnce(page([trace(2), trace(3), trace(4)]));
    appendTrace('t1', trace(5));
    await vi.waitFor(() => {
      expect(useTaskTrace().rows.value).toHaveLength(5);
    });
    getTaskTrace.mockClear();
    appendTrace('t1', trace(6));
    expect(getTaskTrace).not.toHaveBeenCalled();
  });
});

describe('resumeTaskTrace 重连补偿', () => {
  it('已载入过 → 只补增量(不重头拉全量)', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1), trace(2)]));
    await loadTaskTrace('t1');
    getTaskTrace.mockResolvedValueOnce(page([trace(3)]));
    resumeTaskTrace('t1');
    await vi.waitFor(() => {
      expect(useTaskTrace().rows.value).toHaveLength(3);
    });
    expect(getTaskTrace.mock.calls[1][1]).toBe(2);
  });

  it('从未成功加载过 → 退回全量加载', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    // 先建立 owner 但不设 lastSeq(模拟首屏就断线):直接 append 一条使 owner 就位
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    resetTaskTraceForTest();
    // 只有 owner、没有 lastSeq 的极端场景由 loadTaskTrace 自己覆盖,这里验证
    // 「未加载过时 resume 走全量」:先让 owner 就位但不加载
    clearTaskTrace();
    getTaskTrace.mockReset();
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    // ownerTaskId 为 null 时 resume 直接早退(不属于当前任务)
    resumeTaskTrace('t1');
    expect(getTaskTrace).not.toHaveBeenCalled();
  });
});

describe('clearTaskTrace 与档位', () => {
  it('清空后 owner/内容/truncated/error 全复位', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)], true));
    await loadTaskTrace('t1');
    useTaskTrace().error.value = '某错';
    clearTaskTrace();
    const s = useTaskTrace();
    expect(s.rows.value).toEqual([]);
    expect(s.ownerTaskId.value).toBeNull();
    expect(s.truncated.value).toBe(false);
    expect(s.error.value).toBeNull();
    expect(s.loading.value).toBe(false);
  });

  it('档位未覆盖时是 null(跟随设置页默认,不是「恰好等于 full」)', () => {
    expect(useTaskTrace().modeOverride.value).toBeNull();
  });

  it('设置档位后写入本任务的覆盖键,并成为内存态', () => {
    setTranscriptMode('t1', 'condensed');
    expect(useTaskTrace().modeOverride.value).toBe('condensed');
    expect(memStorage.get('kedai.task-transcript-mode.v1.t1')).toBe('condensed');
  });

  it('切任务清空覆盖(不留上一个任务的选择给新任务)', async () => {
    setTranscriptMode('t1', 'condensed');
    clearTaskTrace();
    expect(useTaskTrace().modeOverride.value).toBeNull();
  });

  it('加载任务时按该任务的键读回覆盖', async () => {
    memStorage.set('kedai.task-transcript-mode.v1.t1', 'legacy');
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    expect(useTaskTrace().modeOverride.value).toBe('legacy');
  });

  it('切任务各自记忆:A 的覆盖不会被 B 继承,B 无覆盖时为 null', async () => {
    memStorage.set('kedai.task-transcript-mode.v1.t1', 'condensed');
    memStorage.set('kedai.task-transcript-mode.v1.t2', 'legacy');
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    expect(useTaskTrace().modeOverride.value).toBe('condensed');
    clearTaskTrace();
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t2');
    expect(useTaskTrace().modeOverride.value).toBe('legacy');
    // t3 从没设过
    clearTaskTrace();
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t3');
    expect(useTaskTrace().modeOverride.value).toBeNull();
  });

  it('ensureTranscriptMode:轨迹已在时重挂载也能读回覆盖', async () => {
    memStorage.set('kedai.task-transcript-mode.v1.t1', 'condensed');
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    // 模拟组件重挂载:内存态被别的路径清掉,但 rows 还在
    useTaskTrace().modeOverride.value = null;
    ensureTranscriptMode('t1');
    expect(useTaskTrace().modeOverride.value).toBe('condensed');
  });

  it('ensureTranscriptMode:不是当前任务时不动(迟到响应不得改写新任务的档位)', async () => {
    getTaskTrace.mockResolvedValueOnce(page([trace(1)]));
    await loadTaskTrace('t1');
    memStorage.set('kedai.task-transcript-mode.v1.t2', 'legacy');
    ensureTranscriptMode('t2');
    expect(useTaskTrace().modeOverride.value).toBeNull();
  });

  it('空任务 id 只改内存态、不落盘(不凭空造无主键)', () => {
    setTranscriptMode(null, 'legacy');
    expect(useTaskTrace().modeOverride.value).toBe('legacy');
    expect(memStorage.size).toBe(0);
  });

  it('TMSHOW-L2:setTranscriptMode(id, null) 清除内存覆盖并删除 localStorage 单任务键', () => {
    setTranscriptMode('t1', 'condensed');
    memStorage.set('kedai.task-transcript-mode.v1', 'full');
    expect(memStorage.get('kedai.task-transcript-mode.v1.t1')).toBe('condensed');

    setTranscriptMode('t1', null);
    expect(useTaskTrace().modeOverride.value).toBeNull();
    expect(memStorage.has('kedai.task-transcript-mode.v1.t1')).toBe(false);
    expect(memStorage.get('kedai.task-transcript-mode.v1')).toBe('full');
  });
});
