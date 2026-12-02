<script setup lang="ts">
// 渲染面板宿主(消息画布容器,阶段五 5b,TH-render 等价物):
// 承载 v-html 注入的渲染面板所需的宿主侧行为——
//  1) 水合:面板 iframe 加载后,宿主经 postMessage 投递面板 HTML(ready/boot 双向认证 +
//     超时兜底);面板内 parent.postMessage 上报 {type:'kd-panel-resize', height} 时调整
//     iframe 高度;{type:'kd-panel-event'} 走 console 记录(扩展位)。
//  2) 折叠/展开:收起 = 隐藏 iframe 并展示代码块原文,展开 = 恢复 iframe(已注入的宿主
//     文档保留,无需重新投递)。
// 面板 DOM 由 ChatMessageItem 以 v-html 字符串注入,无法逐按钮模板绑定,故点击处理
// 以 @click 绑定在本组件根元素上(closest 委托):随组件卸载自动移除,重渲染不丢。
// (自 ChatWindow 拆出:原为 scrollArea 上手动 addEventListener 的全局委托,语义不变。)
import { onBeforeUnmount, onMounted, ref } from 'vue';
import { buildRenderDocument, RENDER_PANEL_CHANNEL } from '../renderPanel';

/** 消息画布根元素(ChatWindow 经 expose 取用:滚动容器、脚本容器与资源卡片扫描的根) */
const el = ref<HTMLElement | null>(null);

interface ActivePanel {
  frame: HTMLIFrameElement;
  nonce: string;
  html: string;
  ready: boolean;
  injected: boolean;
  fallbackTimer: ReturnType<typeof setTimeout> | null;
}

/** 单例消息分发表(按 nonce 索引):避免每个渲染面板各挂一份永不卸载的 window message 监听,
 *  同时兼容 WebView2 opaque sandbox iframe 上 ev.source 与 frame.contentWindow 不全等的场景。 */
const activePanels = new Map<string, ActivePanel>();
const retryTimers = new Set<ReturnType<typeof setTimeout>>();

function injectPanel(rec: ActivePanel): void {
  if (rec.injected || !rec.frame.isConnected) return;
  const win = rec.frame.contentWindow;
  if (!win) return;
  rec.injected = true;
  if (rec.fallbackTimer !== null) {
    clearTimeout(rec.fallbackTimer);
    rec.fallbackTimer = null;
  }
  win.postMessage({ channel: RENDER_PANEL_CHANNEL, nonce: rec.nonce, type: 'boot', html: rec.html }, '*');
}

function handlePanelMessage(ev: MessageEvent): void {
  const m = ev.data as Record<string, unknown> | null;
  if (!m || m.channel !== RENDER_PANEL_CHANNEL || typeof m.nonce !== 'string') return;
  const rec = activePanels.get(m.nonce);
  if (!rec) return;
  if (!rec.frame.isConnected) {
    if (rec.fallbackTimer !== null) clearTimeout(rec.fallbackTimer);
    activePanels.delete(m.nonce);
    return;
  }
  if (ev.source && rec.frame.contentWindow && ev.source !== rec.frame.contentWindow) return;
  if (m.type === 'ready' && !rec.ready) {
    rec.ready = true;
    injectPanel(rec);
  } else if (m.type === 'kd-panel-resize' && typeof m.height === 'number') {
    const h = Math.min(Math.max(Math.round(m.height), 80), 3000);
    if (rec.frame.style.height !== `${h}px`) rec.frame.style.height = `${h}px`;
  } else if (m.type === 'kd-panel-event') {
    console.info('[kedai-render-panel]', m.message ?? '');
  }
}

onMounted(() => {
  window.addEventListener('message', handlePanelMessage);
});

onBeforeUnmount(() => {
  window.removeEventListener('message', handlePanelMessage);
  for (const rec of activePanels.values()) {
    if (rec.fallbackTimer !== null) clearTimeout(rec.fallbackTimer);
  }
  activePanels.clear();
  for (const t of retryTimers) clearTimeout(t);
  retryTimers.clear();
});

/**
 * 透明画布:UIQ-4 环境层需要看到 stage 背后的 WebGL 背景。
 * 只让出 background-color,保留顶端红黑段带(background-image);
 * 不传时行为与旧版逐字一致。
 */
withDefaults(defineProps<{ transparent?: boolean }>(), { transparent: false });

/**
 * 渲染面板水合:面板占位 HTML 随消息渲染注入(渲染缓存见 ChatMessageItem),
 * 本函数扫描画布内未投递的面板 iframe 并投递面板 HTML(仿 hydrateRemoteResources
 * 的 ready/boot 双向认证 + 超时兜底;面板 HTML 直接内嵌于 data-kd-render-code,
 * 无后端代理)。重复调用幂等(kdLoaded 闩锁)。
 */
async function hydrate(): Promise<void> {
  if (!el.value) return;
  for (const [key, rec] of activePanels) {
    if (!rec.frame.isConnected) {
      if (rec.fallbackTimer !== null) clearTimeout(rec.fallbackTimer);
      activePanels.delete(key);
    }
  }
  const panels = el.value.querySelectorAll<HTMLElement>('[data-kd-render-panel="1"]');
  for (const panel of panels) {
    const frame = panel.querySelector<HTMLIFrameElement>('[data-kd-render-frame="1"]');
    if (!frame || frame.dataset.kdLoaded) continue;
    const nonce = panel.dataset.kdRenderNonce;
    const code = panel.dataset.kdRenderCode;
    if (!nonce || code === undefined) continue;
    const html = buildRenderDocument(code, RENDER_PANEL_CHANNEL, nonce);
    const win = frame.contentWindow;
    if (!win) {
      const retry = (attempt: number): void => {
        if (frame.dataset.kdLoaded || !frame.isConnected) return;
        if (frame.contentWindow) void hydrate();
        else if (attempt < 50) {
          const t = setTimeout(() => {
            retryTimers.delete(t);
            retry(attempt + 1);
          }, 300);
          retryTimers.add(t);
        }
      };
      const t = setTimeout(() => {
        retryTimers.delete(t);
        retry(1);
      }, 300);
      retryTimers.add(t);
      continue;
    }
    frame.dataset.kdLoaded = '1';
    const rec: ActivePanel = {
      frame,
      nonce,
      html,
      ready: false,
      injected: false,
      fallbackTimer: null,
    };
    const prev = activePanels.get(nonce);
    if (prev?.fallbackTimer !== null && prev?.fallbackTimer !== undefined) {
      clearTimeout(prev.fallbackTimer);
    }
    activePanels.set(nonce, rec);
    rec.fallbackTimer = setTimeout(() => {
      rec.fallbackTimer = null;
      if (!rec.ready) injectPanel(rec);
    }, 12000);
  }
}

/** 渲染面板折叠切换:绑定在画布根元素上(面板由 v-html 注入,closest 委托命中按钮) */
function onToggle(e: MouseEvent): void {
  const btn = (e.target as HTMLElement).closest<HTMLElement>('.sv-render-panel-toggle');
  if (!btn) return;
  const panel = btn.closest<HTMLElement>('[data-kd-render-panel="1"]');
  const code = panel?.dataset.kdRenderCode;
  if (!panel || code === undefined) return;
  const frame = panel.querySelector<HTMLElement>('[data-kd-render-frame="1"]');
  const note = panel.querySelector<HTMLElement>('.sv-render-panel-note');
  if (panel.dataset.kdFolded === '1') {
    // 展开回面板
    panel.dataset.kdFolded = '';
    if (frame) frame.style.display = '';
    if (note) note.style.display = '';
    panel.querySelector<HTMLElement>('[data-kd-render-code-text]')?.remove();
    btn.textContent = '收起 ▾';
    void hydrate();
  } else {
    // 收起为代码块原文
    panel.dataset.kdFolded = '1';
    if (frame) frame.style.display = 'none';
    if (note) note.style.display = 'none';
    const codeEl = document.createElement('pre');
    codeEl.dataset.kdRenderCodeText = '1';
    codeEl.textContent = code;
    panel.appendChild(codeEl);
    btn.textContent = '展开 ▸';
  }
}

defineExpose({ el, hydrate });
</script>

<template>
  <!-- 消息画布(原 ChatWindow 的 scrollArea 容器;DOM 类名与结构语义不变) -->
  <div
    ref="el"
    class="sv-canvas"
    :class="{ 'sv-canvas--ambient': transparent }"
    @click="onToggle"
  >
    <slot />
  </div>
</template>

<style scoped>
/* 环境层可见时只让出底色;顶层段带仍由全局 .sv-canvas 的 background-image 提供。 */
.sv-canvas--ambient {
  background-color: transparent;
}
</style>
