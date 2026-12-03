// 消息列表轻量虚拟滚动(零依赖,IntersectionObserver 实现)
// 设计:
// - 消息数超过阈值才启用;以下全部真实挂载(短会话零开销)。
// - 尾部 tailKeep 条常驻真实挂载(流式生成目标与「思考中」占位总在尾部,保证自动吸底)。
// - 其余消息按 IntersectionObserver(root=滚动容器,rootMargin=上下各 overscanPx)上报:
//   进入缓冲区 → 真实挂载;离开缓冲区 → 记录实测高度后降级为等高占位 div。
// - 占位高度:渲染过的用实测缓存,未渲染过的按角色估算;会话切换时整体重置。
// DOM 结构语义不变:占位 div 与真实消息平级,不引入包裹层(style.css 无相关层级选择器)。

import { computed, onBeforeUnmount, onMounted, reactive, watch, nextTick } from 'vue';
import type { Ref } from 'vue';

/** 虚拟滚动可调参数 */
export interface VirtualListOptions {
  /** 消息总数超过该值才启用虚拟化(默认 80) */
  threshold?: number;
  /** 尾部常驻真实挂载条数(默认 30;流式目标与最新上下文总在尾部) */
  tailKeep?: number;
  /** 视口上下缓冲区像素(IntersectionObserver rootMargin,默认 1200) */
  overscanPx?: number;
  /**
   * 条数窗口(默认上下各 8 条,0 关闭):与像素窗口**取较大者**。
   * 固定像素窗口对超高卡片(整页 HTML 状态栏、长图表)覆盖不足——单条高度就可能吃掉整个
   * overscanPx,导致滚动时相邻条目频繁挂载/卸载抖动。条数窗口保证视口内的行其近邻也常驻。
   */
  rowWindow?: number;
}

/**
 * 行的唯一标识。
 *
 * 泛化到 `string | number` 是因为两个消费方的 id 类型不同:聊天消息用数据库自增
 * `number` id,任务执行轨迹用 `seq`(number 也可以)但预留字符串键的空间——
 * 一旦某批引入带前缀的合成行 id(如 `trace:12`),改这里比改消费方便宜。
 * 泛型化是**加性**改动:既有 number 调用点零修改。
 */
export type RowId = string | number;

/** 未渲染消息的占位高度估算(按角色;assistant 通常含 markdown 卡片,偏高) */
export const ESTIMATED_HEIGHTS: Record<string, number> = {
  user: 72,
  assistant: 180,
  system: 64,
};

/** 占位估算兜底(未知角色) */
export const ESTIMATED_HEIGHT_FALLBACK = 96;

/**
 * 虚拟滚动核心状态(纯逻辑,无 DOM 依赖,便于单测)。
 * visible/heights 为 Vue reactive 集合:模板按 isActive 读取,集合变化精准触发对应行重渲染。
 */
export function createVirtualListState(options: VirtualListOptions = {}) {
  const threshold = options.threshold ?? 80;
  const tailKeep = options.tailKeep ?? 30;
  const rowWindow = Math.max(0, options.rowWindow ?? 8);

  /** 当前处于「真实挂载」集合内的消息 id(IO 上报进入缓冲区的非尾部消息) */
  const visible = reactive(new Set<RowId>());
  /** 已渲染消息的实测高度缓存(离开缓冲区时记录,占位等高) */
  const heights = reactive(new Map<RowId, number>());
  /** 可见集下标的 min/max(条数窗口的 O(1) 快路径;边界移除时重算) */
  let visibleMin = Number.POSITIVE_INFINITY;
  let visibleMax = Number.NEGATIVE_INFINITY;

  /**
   * 当前列表的 id → 下标映射(条数窗口判定用)。
   * 由宿主每次渲染前经 `syncOrder` 同步;未同步时条数窗口退化为不生效(安全降级)。
   */
  let order = new Map<RowId, number>();

  /**
   * 同步当前列表顺序。宿主在每次取列表快照时调用(按数组引用记忆化,避免逐行重建)。
   * 下标会随消息增删而变,故必须与列表同源更新,不能只在挂载时算一次。
   */
  function syncOrder(ids: readonly RowId[]): void {
    const next = new Map<RowId, number>();
    for (let i = 0; i < ids.length; i++) next.set(ids[i], i);
    order = next;
    // 下标整体位移后,可见集的 min/max 也必须按新顺序重算(一次 O(visible))。
    recomputeVisibleBounds();
  }

  /** 按当前 order 重算可见集下标边界;无可用下标时保持空边界。 */
  function recomputeVisibleBounds(): void {
    visibleMin = Number.POSITIVE_INFINITY;
    visibleMax = Number.NEGATIVE_INFINITY;
    for (const vid of visible) {
      const vi = order.get(vid);
      if (vi === undefined) continue;
      if (vi < visibleMin) visibleMin = vi;
      if (vi > visibleMax) visibleMax = vi;
    }
  }

  /** 是否启用虚拟化(未超阈值全部真实挂载) */
  function isEnabled(count: number): boolean {
    return count > threshold;
  }

  /**
   * 该行是否真实挂载。
   * @param id 消息 id;@param index 在列表中的下标;@param count 列表总长;@param pinnedId 强制挂载 id(编辑中)
   */
  function isActive(id: RowId, index: number, count: number, pinnedId: RowId | null = null): boolean {
    if (!isEnabled(count)) return true;
    if (id === pinnedId) return true;
    if (index >= count - tailKeep) return true;
    if (visible.has(id)) return true;
    return isWithinRowWindow(index);
  }

  /**
   * 条数窗口:任一已在缓冲区内的行与本行相距不超过 rowWindow 时,本行也挂载。
   *
   * 快路径用可见集的 [min, max] 区间做**充分条件**判定:可见集足够稠密时,
   * 区间内任一下标必与某个可见行相距不超过 rowWindow,直接返回 true。
   * `span <= rowWindow + visible.size` 是充分条件(不必要):它保证相邻可见行的
   * 最大间隔不超过 `rowWindow + 2`,对 `rowWindow >= 1` 必有半距 <= rowWindow。
   * 区间过宽(稀疏多段,如跳转后残留两簇)才回退逐项,避免跨空档误挂载。
   * 旧实现每次都对整个可见集逐项遍历。
   */
  function isWithinRowWindow(index: number): boolean {
    if (rowWindow <= 0 || visible.size === 0 || !Number.isFinite(visibleMin)) return false;
    if (index < visibleMin - rowWindow || index > visibleMax + rowWindow) return false;
    if (visibleMax - visibleMin <= rowWindow + visible.size) return true;
    for (const vid of visible) {
      const vi = order.get(vid);
      if (vi !== undefined && Math.abs(vi - index) <= rowWindow) return true;
    }
    return false;
  }

  /** IO 上报:进入视口缓冲区 → 真实挂载 */
  function markVisible(id: RowId): void {
    visible.add(id);
    const vi = order.get(id);
    if (vi !== undefined) {
      if (vi < visibleMin) visibleMin = vi;
      if (vi > visibleMax) visibleMax = vi;
    }
  }

  /** IO 上报:离开视口缓冲区 → 记录实测高度并降级为占位 */
  function markHidden(id: RowId, measuredHeight: number): void {
    if (measuredHeight > 0) heights.set(id, measuredHeight);
    const vi = order.get(id);
    visible.delete(id);
    if (vi !== undefined && (vi === visibleMin || vi === visibleMax)) {
      recomputeVisibleBounds();
    }
  }

  /** 占位高度:优先实测缓存,否则按角色估算 */
  function placeholderHeight(id: RowId, role: string): number {
    return heights.get(id) ?? ESTIMATED_HEIGHTS[role] ?? ESTIMATED_HEIGHT_FALLBACK;
  }

  /** 会话切换等场景整体重置 */
  function reset(): void {
    visible.clear();
    heights.clear();
    order = new Map();
    recomputeVisibleBounds();
  }

  return { threshold, tailKeep, rowWindow, visible, heights, isEnabled, isActive, markVisible, markHidden, placeholderHeight, reset, syncOrder };
}

export type VirtualListState = ReturnType<typeof createVirtualListState>;

/** 行宿主元素解析目标:模板 ref 回调收到的组件实例(取 expose 的 rootEl)或原生元素 */
type RowRefTarget = { rootEl?: HTMLElement | null } | HTMLElement | null;

function resolveRowEl(target: RowRefTarget): HTMLElement | null {
  if (!target) return null;
  if (target instanceof HTMLElement) return target;
  return target.rootEl ?? null;
}

export interface UseVirtualMessagesOptions extends VirtualListOptions {
  /** 消息列表(store 响应式引用) */
  messages: Ref<Array<{ id: RowId; role: string }>>;
  /** 滚动容器元素 ref */
  scrollArea: Ref<HTMLElement | null>;
  /** 强制真实挂载的消息 id(编辑中的消息;无则传 Ref<null>) */
  pinnedId: Ref<RowId | null>;
  /** 行挂载状态变化(占位↔真实)后的回调:父组件用于补跑资源水合/脚本执行 */
  onRowsChanged?: () => void;
  /** 会话标识:变化时重置高度缓存与可见集 */
  resetKey?: Ref<string | null | undefined>;
}

/**
 * 消息列表虚拟滚动 composable:模板配合 `v-if="!vm.isActive(...)"` 渲染占位 div,
 * 并通过 `:ref="(el) => vm.bindRow(m.id, el)"` 登记行元素(占位与真实行都登记)。
 */
export function useVirtualMessages(opts: UseVirtualMessagesOptions) {
  const state = createVirtualListState(opts);
  const overscanPx = opts.overscanPx ?? 1200;

  const enabled = computed(() => state.isEnabled(opts.messages.value.length));

  // 条数窗口需要 id → 下标映射,而下标随消息增删变化。按 (长度, 首id, 尾id) 签名记忆化:
  // 此前仅比对数组引用(orderOwner === opts.messages.value),store 原地 push 新消息时引用不变,
  // 导致 order 永不更新、新行条数窗口与边界重算失效。
  let orderSig = '';
  function syncOrderIfNeeded(): void {
    const arr = opts.messages.value;
    const len = arr.length;
    const sig = len === 0 ? '0' : `${len}:${String(arr[0].id)}:${String(arr[len - 1].id)}`;
    if (orderSig === sig) return;
    orderSig = sig;
    state.syncOrder(arr.map((m) => m.id));
  }

  /** 该行是否真实挂载(模板每行调用;依赖 reactive visible 集合,精准重渲染) */
  function isActive(id: RowId, index: number): boolean {
    syncOrderIfNeeded();
    return state.isActive(id, index, opts.messages.value.length, opts.pinnedId.value);
  }

  /** 占位 div 内联样式:等高 + 与 .sv-msg 相同的下间距(28px),不新增全局样式 */
  function placeholderStyle(m: { id: RowId; role: string }): { height: string; marginBottom: string } {
    return { height: `${state.placeholderHeight(m.id, m.role)}px`, marginBottom: '28px' };
  }

  // ===== IntersectionObserver 接线(DOM 侧薄胶水,核心逻辑在 createVirtualListState) =====
  let observer: IntersectionObserver | null = null;
  /** 已观察的行元素(按消息 id) */
  const observed = new Map<RowId, HTMLElement>();
  /**
   * DOM 上的字符串键 → 原始 RowId 反查表。
   *
   * `dataset` 只能存字符串,而 id 可能是 `number`(聊天消息)也可能是 `string`(轨迹的
   * 合成键)。**不能**直接 `Number(dataset.kdVmId)` —— 字符串 id 会被解成 `NaN` 而被
   * 静默跳过,虚拟化于是「看起来在跑但一行都不挂载」。故 bindRow 时登记本表,
   * IO 回调只经它反查。
   */
  const idByToken = new Map<string, RowId>();

  /** RowId → dataset 字符串键(纯数字与字符串都稳定;加前缀避免 `1` 与 `'1'` 撞键) */
  function tokenOf(id: RowId): string {
    return typeof id === 'number' ? `n:${id}` : `s:${id}`;
  }

  function handleEntries(entries: IntersectionObserverEntry[]): void {
    const scroller = opts.scrollArea.value;
    const prevScrollHeight = scroller ? scroller.scrollHeight : 0;
    const prevScrollTop = scroller ? scroller.scrollTop : 0;
    const pinnedBottom = scroller
      ? scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= 80
      : false;
    let changed = false;
    for (const entry of entries) {
      const el = entry.target as HTMLElement;
      const id = idByToken.get(el.dataset.kdVmId ?? '');
      if (id === undefined) continue;
      if (entry.isIntersecting) {
        if (!state.visible.has(id)) {
          state.markVisible(id);
          changed = true;
        }
      } else if (state.visible.has(id)) {
        // 离开缓冲区:此时真实元素仍挂载,记录实测高度供占位等高
        state.markHidden(id, el.offsetHeight || Math.round(entry.boundingClientRect.height));
        changed = true;
      }
    }
    // 占位↔真实切换后:若用户在上方阅读且上方高度变化,补偿 scrollTop 防画面跳动,再补跑脚本/面板水合
    if (changed) {
      void nextTick(() => {
        if (scroller && !pinnedBottom && prevScrollTop > 0 && prevScrollHeight > 0) {
          const delta = scroller.scrollHeight - prevScrollHeight;
          if (delta !== 0) scroller.scrollTop = Math.max(0, prevScrollTop + delta);
        }
        opts.onRowsChanged?.();
      });
    }
  }

  /** 模板行 ref 回调:登记/注销行元素并纳入观察(占位与真实行共用) */
  function bindRow(id: RowId, target: RowRefTarget): void {
    const prev = observed.get(id);
    if (prev) {
      observer?.unobserve(prev);
      observed.delete(id);
    }
    const el = resolveRowEl(target);
    if (!el) return;
    const token = tokenOf(id);
    el.dataset.kdVmId = token;
    idByToken.set(token, id);
    observed.set(id, el);
    observer?.observe(el);
  }

  onMounted(() => {
    if (typeof IntersectionObserver === 'undefined') return;
    observer = new IntersectionObserver(handleEntries, {
      root: opts.scrollArea.value ?? null,
      rootMargin: `${overscanPx}px 0px`,
    });
    // 挂载前已登记的行(ref 回调先于 onMounted)统一补观察
    for (const el of observed.values()) observer.observe(el);
  });

  onBeforeUnmount(() => {
    observer?.disconnect();
    observer = null;
    observed.clear();
    idByToken.clear();
  });

  // 会话切换:重置可见集与高度缓存(旧 id 的实测高度对新会话无意义)
  if (opts.resetKey) {
    watch(opts.resetKey, () => state.reset());
  }

  return {
    enabled,
    isActive,
    placeholderStyle,
    bindRow,
    /** 内部状态(测试与调试可见) */
    state,
  };
}
