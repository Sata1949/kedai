<script setup lang="ts">
// 单条消息渲染组件(前端性能优化·渲染缓存):
// 消息气泡模板与 assistant 渲染逻辑从 ChatWindow 迁入,渲染结果用 computed 按消息维度缓存,
// 依赖精确到 (消息 id/content/content_display/extra、正则脚本版本 hash、renderHtml 偏好);
// 流式 token 到达时仅当前生成中的消息重算,历史消息零重渲染。
// 注意:样式类名与 DOM 结构语义与迁入前完全一致(style.css 全局选择器依赖),不得随意改名。
import { computed, defineAsyncComponent, nextTick, onUnmounted, ref, watch } from 'vue';
import { useAppStore } from '../store';
import type { UiMessage } from '../sseReducer';
import type { RegexScript } from '../api';
import {
  renderScopedScripts,
  sanitizeMessageHtml,
  stripHiddenPlaceholders,
  hasStatusPlaceholderScript,
  buildMessageRenderText,
  extractBodyLoadUrl,
  buildRemoteResourceHtml,
  stableFrameNonce,
} from '../render';
import { renderMarkdown, renderMarkdownWithHtml, renderUserMarkdown, stripHtmlComments } from '../markdown';
import { isRenderCodeBlock } from '../renderPanel';
import { formatFencedYamlCards } from '../utils/htmlCompat';
import { messageHtmlCache, buildMessageRenderKey } from '../renderCache';
import { useUserPersona } from '../composables/useUserPersona';
const ThinkingBubble = defineAsyncComponent(() => import('./ThinkingBubble.vue'));

const { userName } = useUserPersona();

const props = defineProps<{
  /** 消息对象(store 响应式;流式期间 content 被就地追加) */
  m: UiMessage;
  /** 是否处于编辑态(同一时刻仅一条,单编辑语义由父组件 editingId 保证) */
  editing: boolean;
  /** 头像来源(优先角色头像;无则父组件传 null,显示角色名首字) */
  avatarUrl: string | null;
  characterName: string;
  /** HTML 渲染开关(scoped HTML / 纯 markdown 分流) */
  renderHtml: boolean;
  /** 当前角色正则脚本(渲染依赖;引用替换或字段变化都会使 computed 失效) */
  scripts: RegexScript[];
  /** 消息楼层深度(0 = 最新一条):脚本 min_depth/max_depth 过滤依据;缺省按 0 处理
   *  (2026-10-06 FE-4:此前键取 `?? 0`、渲染传原始 undefined,两者过滤语义不同) */
  depth?: number;
  /** 正则脚本内容版本 hash:作为缓存失效兜底依赖(脚本变化时必变) */
  scriptHash: string;
}>();

const emit = defineEmits<{
  (e: 'start-edit', m: UiMessage): void;
  (e: 'save-edit', payload: { id: number; text: string; resend: boolean }): void;
  (e: 'cancel-edit'): void;
  /** 本条消息内容被自身 UI 动作改变(目前为 swipe 切换):父组件据此重跑脚本调度与滚动签名 */
  (e: 'mutated'): void;
}>();

const store = useAppStore();

/** 复制回执:每条消息独立;2s 后自动回到「复制」,不改变消息内容。 */
const copied = ref(false);
/** 移动端渐进披露操作行展开态:默认仅显主动作,点「⋯ 更多」展开编辑/重发/分支/删除 */
const actionsExpanded = ref(false);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;
onUnmounted(() => {
  if (copiedTimer) clearTimeout(copiedTimer);
});

async function copyMessage(text: string): Promise<void> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
    } else {
      const area = document.createElement('textarea');
      area.value = text;
      area.style.position = 'fixed';
      area.style.opacity = '0';
      document.body.appendChild(area);
      area.select();
      document.execCommand('copy');
      area.remove();
    }
    copied.value = true;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => { copied.value = false; }, 2000);
  } catch {
    // 剪贴板不可用时不做虚假成功回执;保留原文在消息里,用户可手动选择复制。
  }
}

/** 角色卡是否含渲染 HTML 状态栏的脚本(命中 <StatusPlaceHolderImpl/> 占位符) */
const hasStatusScript = computed(() => hasStatusPlaceholderScript(props.scripts));

/** 消息显示文本:优先服务端宏展开后的 content_display({{char}}/{{getvar}} 等已展开),
 *  缺省回退原文。编辑消息时仍用 content(原文),避免污染存储。 */
function displayText(m: { content: string; content_display?: string }): string {
  return m.content_display ?? m.content;
}

/** 用户消息附带的图像引用(视觉能力包 D2;extra.image_refs = [{id,name,mime}])。
 *  只认 id 为字符串的条目(形状不符静默跳过,兼容旧消息与手改数据)。 */
function messageImages(m: UiMessage): Array<{ id: string; name: string }> {
  const refs = m.extra?.image_refs;
  if (!Array.isArray(refs)) return [];
  const out: Array<{ id: string; name: string }> = [];
  for (const r of refs) {
    if (typeof r === 'object' && r !== null) {
      const obj = r as Record<string, unknown>;
      if (typeof obj.id === 'string' && obj.id) {
        out.push({ id: obj.id, name: typeof obj.name === 'string' ? obj.name : '' });
      }
    }
  }
  return out;
}

/** 当前消息的图像(仅用户消息携带;独立于 html 渲染缓存) */
const userImages = computed(() => (props.m.role === 'user' ? messageImages(props.m) : []));

/** 消息状态栏文本(两步生成落库 extra.status_bar;无则 null) */
function statusBar(m: { extra?: Record<string, unknown> }): string | null {
  const bar = m.extra?.status_bar;
  return typeof bar === 'string' && bar.trim() ? bar : null;
}

/** 该消息是否被 max_tokens 截断(extra.truncated;后端按 finish_reason=length 写入,
 *  finish 事件到达时前端也会即时写入,两者同键,刷新前后表现一致) */
function truncated(m: { extra?: Record<string, unknown> }): boolean {
  return m.extra?.truncated === true;
}

/** 该消息是否为「中断保留的部分产出」(extra.interrupted;HB-3 后端写入)。
 *  与 truncated 同构:事件是暂态的,标记落库后刷新仍可见,前端据此渲染「已中断」 */
function interrupted(m: { extra?: Record<string, unknown> }): boolean {
  return m.extra?.interrupted === true;
}

/** 当前 swipe 版本序号(1-based;无多版本返回 0,供角标与切换按钮) */
function swipePosition(m: { extra?: Record<string, unknown> }): number {
  const idx = m.extra?.swipe_id;
  return typeof idx === 'number' && Number.isInteger(idx) ? idx + 1 : 0;
}

/** swipe 版本总数(无多版本返回 0,隐藏切换 UI) */
function swipeTotal(m: { extra?: Record<string, unknown> }): number {
  const arr = m.extra?.swipes;
  return Array.isArray(arr) ? arr.length : 0;
}

/** iframe srcdoc 注入用:HTML 属性转义(资源页原文仅作 srcdoc 字符串,不拼接进本页面) */
function escapeAttr(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

/**
 * 消息渲染面板占位 HTML(TH-render 等价物,阶段五 5b):消息正文含整页 HTML
 * 代码块(含 <html 与 <head/<body 标记)时,包面板壳(标题栏 + 折叠按钮 +
 * iframe 宿主文档 + 说明),面板 HTML 由 ChatWindow 的 hydrateRenderPanels 经 postMessage 投递。
 * code 存入 data-kd-render-code 属性(HTML 转义),宿主用 textContent 取回原文。
 * seed 用于生成稳定容器 id(同一消息重渲染复用,避免 iframe 重复创建)。
 */
function buildRenderPanelHtml(code: string, seed: string): string {
  const id = `sv-rp-${seed}`;
  const escCode = code
    .replace(/&/g, '&amp;')
    .replace(/"/g, '&quot;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
  // 稳定 nonce(放 URL fragment,不随 HTTP 请求发送):同一消息重渲染产出相同 HTML,
  // v-html 不变则 iframe 不被重建(随机 nonce 会导致每次重算都重建面板)
  const nonce = stableFrameNonce(`panel${seed}`);
  return (
    `<div class="sv-render-panel" id="${escapeAttr(id)}" data-kd-render-panel="1" data-kd-render-nonce="${escapeAttr(nonce)}" data-kd-render-code="${escCode}">` +
    `<div class="sv-render-panel-head">` +
    `<span class="sv-render-panel-title">渲染面板</span>` +
    `<button type="button" class="sv-render-panel-toggle" title="折叠回代码块">收起 ▾</button>` +
    `</div>` +
    `<iframe class="sv-render-panel-frame" data-kd-render-frame="1" sandbox="allow-scripts" ` +
    `referrerpolicy="no-referrer" src="/render-frame.html#${escapeAttr(nonce)}" title="渲染面板"></iframe>` +
    `<div class="sv-render-panel-note">面板 HTML 由消息正文代码块渲染,已隔离加载(无网络、无宿主访问)。</div>` +
    `</div>`
  );
}

/**
 * 流式渲染节流(批次 G.1):
 *
 * 问题:后端逐 token 推送、sseReducer 逐 token 就地追加 `m.content`,若 `html` computed
 * 直接依赖 content,则每个 token 都对**整条增长中的消息**重跑 markdown + 重设 `v-html`,
 * 长回复呈 O(n²)(渲染成本随累计长度线性增长 × token 数)。
 *
 * 处置(不改数据层,内容仍逐 token 累积,不丢字):
 *   渲染**只读 `paintText`**,它是一份「按帧推进的文本快照」——
 *   - 非流式(streaming !== true):`paintText` 恒等于最新渲染文本,行为与节流前一致;
 *   - 流式中:content 变化只**记录**待绘文本并排期一帧(rAF 合帧),帧到达时统一推进
 *     `paintText`。一帧内到达的多个 token 因此只触发一次 markdown 重算。
 *
 * 关键取舍:必须让 computed **不直接依赖 content**——否则 Vue 的依赖追踪会因 content
 * 变化立即失效并重算,ref 节拍无法阻止(这正是初版 `void renderTick.value` 写法无效的原因)。
 * 故此处以「快照 + 按文本内容缓存」实现:computed 依赖 paintText(节拍变量),
 * 非流式时 paintText 与 content 同步,语义不变。
 *
 * rAF 在 node 测试环境不存在,退化用 16ms 定时器。
 */
const renderTextSource = computed(() => {
  void props.scriptHash; // 脚本版本变化时强制重算依赖链
  return buildMessageRenderText(
    displayText(props.m),
    statusBar(props.m),
    hasStatusScript.value,
  );
});

/** 实际参与渲染的文本:非流式直通;流式按帧推进(见上方说明) */
const paintText = ref('');

// 可变状态须全部声明在下方 immediate watch **之前**:immediate 会立即执行回调,
// 若用 let 声明在 watch 之后会命中 TDZ(ReferenceError)。
let pendingText: string | null = null;
/** 待执行的绘制句柄:rAF 与 setTimeout 返回类型不同,但此处置为同一数值槽位,
 *  两种环境互不混用(分支内独立赋值/取消),无需断言。 */
let paintHandle: number | null = null;

function paint(): void {
  paintHandle = null;
  if (pendingText !== null) {
    paintText.value = pendingText;
    pendingText = null;
  }
}

/** 排期一次绘制(同帧内重复调用被合并;rAF 缺失时退化 16ms 定时器) */
function schedulePaint(): void {
  if (paintHandle !== null) return;
  if (typeof requestAnimationFrame === 'function') {
    paintHandle = requestAnimationFrame(paint);
  } else {
    paintHandle = setTimeout(paint, 16);
  }
}

function cancelScheduledPaint(): void {
  if (paintHandle !== null) {
    if (typeof cancelAnimationFrame === 'function') cancelAnimationFrame(paintHandle);
    else clearTimeout(paintHandle);
    paintHandle = null;
  }
  pendingText = null;
}

watch(
  renderTextSource,
  (next) => {
    if (!props.m.streaming) {
      cancelScheduledPaint();
      paintText.value = next; // 非流式:立即同步并取消挂起帧,防终态被旧帧回滚
      return;
    }
    pendingText = next;
    schedulePaint();
  },
  { immediate: true },
);

watch(
  () => props.m.streaming,
  (streaming) => {
    if (!streaming) {
      cancelScheduledPaint();
      paintText.value = renderTextSource.value;
    }
  },
);

onUnmounted(() => {
  cancelScheduledPaint();
});

/**
 * assistant 消息渲染(缓存于 computed,键见下):
 *  - 远程资源界面优先:消息含 `$('body').load('https://…')` → 沙箱 iframe 资源卡片,独立于 HTML 开关。
 *  - 渲染面板:消息正文含整页 HTML 代码块 → 面板壳(与 scoped 注入互斥,独立 iframe 隔离执行)。
 *  - HTML 渲染开启:脚本命中走 scoped HTML(样式作用域化 + 脚本受控执行);
 *    脚本未命中走 HTML 子集路径(酒馆式:白名单放行结构标签,剥样式/事件,见 renderMessageHtml)。
 *  - HTML 渲染关闭:先剥隐藏占位符(<StatusPlaceHolderImpl/> 等),再 markdown。
 *
 * 缓存键(被读取即成为依赖):**paintText**(按帧推进的渲染文本快照,见上方节流说明;
 * 非流式时它同步跟随 content/content_display/extra.status_bar)、
 * props.scripts(渲染时逐字段读取)、props.scriptHash(版本兜底)、props.renderHtml。
 * swipe 切换由 store 改写 content(新对象)→ renderTextSource 变化 → 同步进 paintText
 * (非流式)或下一帧进(流式),渲染随之更新。
 */
const html = computed<string>(() => {
  void props.scriptHash; // 脚本版本变化时强制重算(即便 scripts 引用与字段未触发)
  // 渲染只读按帧推进的 paintText(不直接依赖 m.content):见上方节流说明
  const text = paintText.value;
  const scopeId = `m${props.m.id}`;
  // depth 一处归一化,缓存键与渲染同源:此前键取 `?? 0`、渲染传原始 undefined,
  // 而两者对脚本 min_depth/max_depth 的过滤语义不同(undefined=不过滤),
  // 键与渲染输入不等价(同一键可能命中不同渲染结果)
  const depth = props.depth ?? 0;
  // 流式中的每一帧都是「前缀」:逐帧入缓存会以每帧一条的速度把 500 容量全换成
  // 该消息的历史前缀(流式期间每帧一个新的键),稳定历史条目被挤光、P-9 缓存
  // 在生成时段完全失效;终态帧(m.streaming=false)才入缓存。
  // 流式帧本就不查表,提前返回可免去每帧构造超长键与 Map 查找。
  if (props.m.streaming) return renderMessageHtml(text, scopeId, depth);
  // 模块级缓存(2026-09-17 P-9):虚拟滚动卸载重挂时组件内 computed 缓存随之销毁,
  // 同一条消息来回滚动会反复重付 markdown / scoped 脚本 / sanitize 成本,故提到模块级。
  const key = buildMessageRenderKey({
    text,
    renderHtml: props.renderHtml,
    scriptHash: props.scriptHash,
    depth,
    scopeId,
    charName: store.currentCharacterName,
    userName: userName.value,
  });
  const cached = messageHtmlCache.get(key);
  if (cached !== undefined) return cached;
  const result = renderMessageHtml(text, scopeId, depth);
  messageHtmlCache.set(key, result);
  return result;
});

/**
 * 实际渲染(缓存未命中时执行)。分支优先级见上方说明;
 * 提取为独立函数是为了让缓存命中路径**完全不触碰** sanitize/脚本解析。
 */
function renderMessageHtml(text: string, scopeId: string, depth: number): string {
  const resourceUrl = extractBodyLoadUrl(text);
  if (resourceUrl) {
    return buildRemoteResourceHtml(resourceUrl, scopeId);
  }
  if (isRenderCodeBlock(text)) {
    return buildRenderPanelHtml(text, scopeId);
  }
  // 两条 markdown 路径共用的清洗文本:先剥隐藏类脚本命中片段(<StatusPlaceHolderImpl/>
  // 等),再剥 HTML 注释,最后把社区卡无语言标记/YAML 场景围栏转为自然排版卡片(C10)
  const placement = props.m.role === 'user' ? 1 : 2;
  const clean = formatFencedYamlCards(
    stripHtmlComments(stripHiddenPlaceholders(text, props.scripts, depth, placement)),
  );
  if (props.renderHtml) {
    if (props.scripts.length > 0) {
      // 脚本替换串新引入的 {{user}}/{{char}} 宏随渲染展开(对齐 ST substituteParams;
      // userName 缺省「用户」,与后端 content_display 展开一致)
      const scoped = renderScopedScripts(text, props.scripts, `msg-${props.m.id}`, depth, {
        charName: store.currentCharacterName,
        userName: userName.value,
        placement,
      });
      if (scoped) return scoped.html;
    }
    // HTML 子集路径(酒馆式,RPFLOW 提交 3):脚本未命中的消息正文按 HTML 白名单渲染
    // (renderMarkdownWithHtml 保留原始标签 → sanitizeMessageHtml 剥样式/事件/未知标签);
    // 产出为空(如正文仅 style 块/注释,被白名单剥空)时回退 markdown,避免气泡空白
    const subset = sanitizeMessageHtml(renderMarkdownWithHtml(clean));
    if (subset.trim()) return subset;
  }
  const md = renderMarkdown(clean);
  if (!md.trim() && text.trim()) {
    return '<p class="sv-note">（此消息仅包含状态栏占位符或系统注释，开启 HTML 渲染可查看完整界面）</p>';
  }
  return md;
}

/** 状态栏是否以纯文本气泡展示:HTML 渲染开启且角色卡有状态栏脚本时,
 *  状态栏已由 HTML 卡片承载,隐藏纯文本气泡避免重复。 */
const statusBarVisible = computed<boolean>(() => {
  if (!statusBar(props.m)) return false;
  if (props.renderHtml && hasStatusScript.value) return false;
  return true;
});

/** 纯文本展示(system 消息) */
function messagePlain(content: string): string {
  return content || ' ';
}

/**
 * 用户消息的 markdown HTML(UIVIS-2/UI-A3)。
 *
 * 改前:用户气泡用 `{{ }}` 插值,同一会话里「用户写 `- 第一条` 是字面文本、助手写同样的
 * 是 `<ul><li>`」——两种排版并存,读起来像回复坏了。现改与助手同走 markdown,
 * 但按用户输入的语义差异收窄两处(见 `renderUserMarkdown` 注释):关 linkify、不剥协议块。
 *
 * 安全基线不变:html:false 使原始标签一律转义,故**不需要**再过 sanitizeHtml 白名单
 * (免掉一次 sanitiser 成本,也不会误伤用户粘贴的代码片段)。
 *
 * 缓存复用 `messageHtmlCache`:键里 renderHtml 位在本路径恒为 false、scriptHash 位传固定
 * 标记 `user-md`,因此用户条目不会被助手条目命中(两条路径的渲染器不同,键必须可分)。
 */
const userHtml = computed<string>(() => {
  void props.scriptHash; // 脚本版本变化时同样强制重算(正则脚本也作用于用户消息)
  const text = paintText.value;
  const scopeId = `m${props.m.id}`;
  const key = buildMessageRenderKey({
    text,
    renderHtml: false,
    scriptHash: 'user-md',
    depth: 0,
    scopeId,
    charName: store.currentCharacterName,
    userName: userName.value,
  });
  const cached = messageHtmlCache.get(key);
  if (cached !== undefined) return cached;
  const result = renderUserMarkdown(text);
  if (!props.m.streaming) messageHtmlCache.set(key, result);
  return result;
});

// ===== 编辑态(文本本地管理,击键不触发父组件重渲染;保存时经事件上抛) =====
const editText = ref('');

/** 编辑框高度下限(与 shell.css .sv-edit-box textarea 的 min-height 对齐) */
const EDIT_BOX_MIN_HEIGHT = 110;

/**
 * 编辑框自适应高度:按内容撑高(下限 110px、上限视口 60%,超出后内部滚动)。
 * 固定 rows 的小窗只能看到长消息一角,滚动态易被误认为「内容缺失」;此处
 * 进入编辑态与击键时重算,resize: vertical 保留供手动拖拽覆盖。
 * 高度按 border-box 计(全局 * 规则),需补上边框厚,否则恒差几像素出滚动条。
 */
function autosizeEditBox(el: EventTarget | null): void {
  if (typeof HTMLTextAreaElement === 'undefined' || !(el instanceof HTMLTextAreaElement)) return;
  el.style.height = 'auto';
  const max = Math.round(window.innerHeight * 0.6);
  const borders = el.offsetHeight - el.clientHeight;
  el.style.height = `${Math.min(Math.max(el.scrollHeight + borders, EDIT_BOX_MIN_HEIGHT), max)}px`;
}

watch(
  () => props.editing,
  async (on) => {
    editText.value = on ? props.m.content : '';
    if (!on) return;
    // 文本写入 DOM 后再量内容高度(覆盖虚拟滚动重挂时 editing 已为 true 的场景)
    await nextTick();
    autosizeEditBox(rootEl.value?.querySelector('textarea') ?? null);
  },
  { immediate: true },
);

/** swipe 版本切换:store 替换消息对象(新引用),渲染缓存自动失效;
 *  完成后通知父组件重跑脚本调度(中部消息变更不在 O(1) 签名内)。 */
async function onSwipe(target: number): Promise<void> {
  await store.swipeMessage(props.m.id, target);
  emit('mutated');
}

import { askConfirm, showToast } from '../composables/useFeedback';

/** 存在更早的 user 消息时才允许「生成新版本」(开场白无前序用户消息,重生成必然无输入) */
const canRegenerate = computed<boolean>(() => {
  const list = store.messages;
  const idx = list.findIndex((x) => x.id === props.m.id);
  if (idx < 0) return true; // 独立挂载/单测场景未入列表时保留默认可见
  for (let i = idx - 1; i >= 0; i--) {
    if (list[i].role === 'user') return true;
  }
  return false;
});

/** 末条已落库 assistant 允许「继续生成」 */
const canContinue = computed<boolean>(() => {
  if (props.m.role !== 'assistant' || props.m.id <= 0) return false;
  const list = store.messages;
  return list.length > 0 && list[list.length - 1]?.id === props.m.id;
});

/** 截断/中断提示条数据(合并同构模板以保持轻量) */
const truncNotice = computed<{ tag: string; text: string } | null>(() => {
  if (truncated(props.m)) {
    return { tag: '截断', text: '回复达到输出上限被截断，可直接继续生成或调大最大生成长度后重发。' };
  }
  if (interrupted(props.m)) {
    return { tag: '已中断', text: '本次生成被手动停止，以上为已生成部分；可继续生成或生成新版本重试。' };
  }
  return null;
});

/** 任意已落库消息均支持从该楼层创建分支会话 */
const canFork = computed<boolean>(() => props.m.id > 0 && !props.m.streaming);

/** 计算本楼之后会被丢弃的后续楼层数(中楼重发/重生成防误删) */
function followingCount(): number {
  const list = store.messages;
  const idx = list.findIndex((x) => x.id === props.m.id);
  return idx >= 0 ? Math.max(0, list.length - 1 - idx) : 0;
}

async function runWithToast(label: string, fn: () => Promise<void>): Promise<void> {
  try {
    await fn();
  } catch (e) {
    showToast(`${label}失败：${(e as Error).message}`, 'error');
  }
}

async function confirmAndRun(title: string, message: string, confirmText: string, fn: () => Promise<void>): Promise<void> {
  if (!(await askConfirm({ title, message, confirmText, danger: true }))) return;
  await runWithToast(title, fn);
}

async function onResend(): Promise<void> {
  const drop = followingCount();
  if (drop > 0) return confirmAndRun('重发此消息', `重发将丢弃本条之后的 ${drop} 条消息并重新生成，确定继续？`, '重发', () => store.resendMessage(props.m.id));
  await runWithToast('重发消息', () => store.resendMessage(props.m.id));
}

async function onRegenerate(): Promise<void> {
  const drop = followingCount();
  if (drop > 0) return confirmAndRun('生成新版本', `从此楼重新生成将丢弃之后的 ${drop} 条消息，确定继续？`, '生成新版本', () => store.regenerateMessage(props.m.id));
  await runWithToast('生成新版本', () => store.regenerateMessage(props.m.id));
}

const onRemove = (): Promise<void> => confirmAndRun('删除消息', '确定删除这条消息吗？删除后无法撤销。', '删除', () => store.removeMessage(props.m.id));

async function onContinue(): Promise<void> {
  try { await store.continueMessage(props.m.id); } catch (e) { showToast(`继续生成失败：${(e as Error).message}`, 'error'); }
}

async function onFork(): Promise<void> {
  try {
    const forked = await store.forkFromMessage(props.m.id);
    if (forked) showToast(`已创建分支「${forked.title}」并切换`, 'success');
  } catch (e) {
    showToast(`创建分支失败：${(e as Error).message}`, 'error');
  }
}

/** 思考过程文本:流式期优先取临时 reasoning,历史回填取落库 extra.thinking(不参与正文 HTML 缓存键) */
const thinkingText = computed<string>(() => {
  if (typeof props.m.reasoning === 'string' && props.m.reasoning.trim()) {
    return props.m.reasoning.trim();
  }
  const persisted = props.m.extra?.thinking;
  return typeof persisted === 'string' ? persisted.trim() : '';
});

/** 三分支各自的根元素(v-if 同时仅一个挂载),供虚拟滚动观察器定位 */
const rootEl = ref<HTMLElement | null>(null);
defineExpose({ rootEl });
</script>

<template>
  <!-- 用户消息 -->
  <div v-if="m.role === 'user'" ref="rootEl" class="sv-msg user" :data-kd-vm-id="m.id">
    <!-- 编辑态 -->
    <div v-if="editing" class="sv-edit-box">
      <div class="sv-edit-label">编辑用户消息</div>
      <textarea v-model="editText" rows="5" @input="autosizeEditBox($event.target)"></textarea>
      <div class="sv-edit-actions">
        <button class="sv-btn ghost sv-btn-sm" @click="emit('cancel-edit')">取消</button>
        <button class="sv-btn ghost sv-btn-sm" @click="emit('save-edit', { id: m.id, text: editText, resend: false })">保存</button>
        <button
          class="sv-btn primary sv-btn-sm"
          title="保存修改并丢弃其后所有消息,重新生成"
          @click="emit('save-edit', { id: m.id, text: editText, resend: true })"
        >
          保存并重发
        </button>
      </div>
    </div>
    <!-- 展示态 -->
    <template v-else>
      <div class="sv-msg-name">你</div>
      <!-- UIVIS-2/UI-A3:用户正文改走 markdown(与助手同一排版语言)。
           html:false 保证原始标签转义,故可直接 v-html,不经 sanitizeHtml 白名单。
           图像附件仍留在气泡内、文本之后(不能与 v-html 同元素,故文本单独一层)。 -->
      <div class="sv-msg-bubble sv-msg-md sv-chat-reply" :class="{ 'sv-stream-cursor': m.streaming }">
        <div v-html="userHtml" />
        <!-- 图像附件(视觉能力包 D2):extra.image_refs 只存引用,渲染走 /api/images(免 Bearer)。
             放在气泡内、文本之后;模板层渲染,不进 v-html 渲染缓存(缓存键不含 extra)。 -->
        <div v-if="userImages.length" class="sv-msg-images">
          <a
            v-for="img in userImages"
            :key="img.id"
            :href="`/api/images/${img.id}`"
            target="_blank"
            rel="noopener"
            :title="img.name"
          >
            <img :src="`/api/images/${img.id}`" :alt="img.name" loading="lazy" />
          </a>
        </div>
      </div>
      <div v-if="!m.streaming" class="sv-msg-actions" :class="{ expanded: actionsExpanded }">
        <button class="sv-msg-action" @click="copyMessage(displayText(m))">{{ copied ? '已复制' : '复制' }}</button>
        <button class="sv-msg-action sv-msg-action-extra" :disabled="store.generating" @click="emit('start-edit', m)">编辑</button>
        <button class="sv-msg-action sv-msg-action-extra" :disabled="store.generating" title="丢弃其后所有消息,以本条内容重新生成" @click="onResend">
          重发
        </button>
        <button v-if="canFork" class="sv-msg-action sv-msg-action-extra" :disabled="store.generating" title="保留至本楼并创建新分支会话" @click="onFork">
          从此分支
        </button>
        <button class="sv-msg-action sv-msg-action-extra" :disabled="store.generating" @click="onRemove">删除</button>
        <button
          type="button"
          class="sv-msg-action sv-msg-action-more"
          :aria-expanded="actionsExpanded"
          @click="actionsExpanded = !actionsExpanded"
        >{{ actionsExpanded ? '收起' : '⋯ 更多' }}</button>
      </div>
    </template>
  </div>

  <!-- assistant 消息 -->
  <div v-else-if="m.role === 'assistant'" ref="rootEl" class="sv-msg assistant" :data-kd-vm-id="m.id">
    <span class="sv-avatar char">
      <img v-if="avatarUrl" :src="avatarUrl" alt="" />
      <template v-else>{{ characterName.charAt(0) }}</template>
    </span>
    <div class="min-w-0">
      <div class="sv-msg-name">{{ characterName }}</div>

      <!-- 编辑态 -->
      <div v-if="editing" class="sv-edit-box">
        <div class="sv-edit-label">编辑消息 · {{ characterName }}</div>
        <textarea v-model="editText" rows="6" @input="autosizeEditBox($event.target)"></textarea>
        <div class="sv-edit-actions">
          <button class="sv-btn ghost sv-btn-sm" @click="emit('cancel-edit')">取消</button>
          <button class="sv-btn primary sv-btn-sm" @click="emit('save-edit', { id: m.id, text: editText, resend: false })">保存</button>
        </div>
      </div>

      <!-- 展示态 -->
      <template v-else>
        <ThinkingBubble
          v-if="thinkingText"
          :text="thinkingText"
          :streaming="Boolean(m.streaming)"
          :has-content="Boolean(displayText(m).trim())"
        />
        <div
          v-if="!m.streaming || displayText(m).length > 0 || !thinkingText"
          class="sv-msg-bubble sv-msg-md"
          :class="{
            'sv-stream-cursor': m.streaming,
            'sv-chat-prose': !renderHtml,
            'sv-msg-html': renderHtml,
          }"
          v-html="html"
        ></div>
        <!-- 截断提示(可观测性问题①,2026-09-15):上游 finish_reason=length 表示
             触达 max_tokens、正文被腰斩。任务模式的调用情况面板早有「截断」徽标,
             聊天此前完全静默,用户会把半截回复当完整内容。标记取自 extra.truncated
             (finish 事件即时写入 + 后端落库,刷新后仍在)。 -->
        <div v-if="truncNotice" class="sv-trunc-note">
          <span class="sv-badge trunc">{{ truncNotice.tag }}</span>
          <span class="sv-trunc-text">{{ truncNotice.text }}</span>
          <button
            v-if="canContinue && !store.generating"
            type="button"
            class="sv-btn primary sv-btn-sm sv-trunc-act"
            @click="onContinue"
          >继续生成</button>
        </div>
        <div v-if="statusBarVisible" class="sv-status-bar">{{ statusBar(m) }}</div>
        <div v-if="!m.streaming" class="sv-msg-actions" :class="{ expanded: actionsExpanded }">
          <!-- 阶段六 6f:多版本切换(◀ n/N ▶)+ 生成新版本;单版本不显示切换 -->
          <template v-if="swipeTotal(m) > 1">
            <button
              class="sv-swipe-btn"
              :disabled="swipePosition(m) <= 1"
              title="上一个版本"
              @click="onSwipe(swipePosition(m) - 2)"
            >◀</button>
            <span class="sv-swipe-count">{{ swipePosition(m) }}/{{ swipeTotal(m) }}</span>
            <button
              class="sv-swipe-btn"
              :disabled="swipePosition(m) >= swipeTotal(m)"
              title="下一个版本"
              @click="onSwipe(swipePosition(m))"
            >▶</button>
          </template>
          <button class="sv-msg-action" @click="copyMessage(displayText(m))">{{ copied ? '已复制' : '复制' }}</button>
          <button
            v-if="canContinue"
            class="sv-msg-action"
            :disabled="store.generating"
            title="紧接本条末尾继续生成"
            @click="onContinue"
          >继续生成</button>
          <button
            v-if="canRegenerate"
            class="sv-msg-action sv-msg-action-extra"
            :disabled="store.generating"
            title="保留本条,生成新版本(原内容并入版本列表)"
            @click="onRegenerate"
          >生成新版本</button>
          <button
            v-if="canFork"
            class="sv-msg-action sv-msg-action-extra"
            :disabled="store.generating"
            title="保留至本楼并创建新分支会话"
            @click="onFork"
          >从此分支</button>
          <button class="sv-msg-action sv-msg-action-extra" :disabled="store.generating" @click="emit('start-edit', m)">编辑</button>
          <button class="sv-msg-action sv-msg-action-extra" :disabled="store.generating" @click="onRemove">删除</button>
          <button
            type="button"
            class="sv-msg-action sv-msg-action-more"
            :aria-expanded="actionsExpanded"
            @click="actionsExpanded = !actionsExpanded"
          >{{ actionsExpanded ? '收起' : '⋯ 更多' }}</button>
        </div>
      </template>
    </div>
  </div>

  <!-- system 消息 -->
  <div v-else ref="rootEl" class="sv-msg system" :data-kd-vm-id="m.id">
    <div class="sv-msg-bubble">{{ messagePlain(displayText(m)) }}</div>
  </div>
</template>

<style scoped>
/* 截断提示条(可观测性问题①,2026-09-15)。按 style.css 的设计纪律,新增组件样式
   写在组件 scoped 块内(非 style.css)。视觉沿用至上主义 token:海报红细描边 +
   白底小牌,与调用情况面板的 .sv-badge.trunc 同一语言,左侧红竖线做几何分隔。 */
.sv-trunc-note {
  display: flex;
  align-items: flex-start;
  gap: var(--space-2);
  margin-top: var(--space-2);
  padding: var(--space-1-5) var(--space-2-5);
  border-left: var(--bw) solid var(--sv-red);
  background: var(--sv-white);
  box-shadow: var(--shadow-card);
}
.sv-trunc-note .sv-trunc-text {
  font-size: var(--text-sm);
  line-height: 1.5;
  color: var(--sv-ink-soft);
  min-width: 0;
  flex: 1;
}
.sv-trunc-note .sv-trunc-act {
  flex-shrink: 0;
}
.sv-trunc-note .sv-badge {
  flex-shrink: 0;
  margin-top: 1px;
}

/* 用户消息图像附件(视觉能力包 D2):引用式渲染(extra.image_refs → GET /api/images),
   多图换行、限高缩略;点击/新窗口打开原图 */
.sv-msg-images {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1-5);
  margin-top: var(--space-1-5);
}
.sv-msg-images img {
  display: block;
  max-width: 220px;
  max-height: 220px;
  border: var(--bw-thin) solid var(--sv-line-strong);
  background: var(--sv-white);
}

/* 头像槽位和页眉缩进由 ChatWindow 共用；这里不另设一组手机尺寸。 */
.sv-msg { margin-bottom: var(--space-5); }
.sv-msg.assistant { gap: var(--chat-avatar-gap); }
.sv-msg .sv-avatar.char {
  width: var(--chat-avatar-size);
  height: var(--chat-avatar-size);
  font: 700 var(--text-base)/1 var(--font-reading-title);
  border-top: 3px solid var(--sv-red);
}
.sv-msg-name {
  color: var(--sv-ink);
  font: 600 var(--text-sm)/1.5 var(--font-reading-body);
  letter-spacing: .02em;
  margin: 0 0 var(--space-1);
}
/* 去框只用于普通 Markdown。HTML 模式的自定义内容仍保留原容器和尺寸规则。 */
.sv-msg.assistant .sv-chat-prose {
  max-width: min(100%, 35em);
  padding: 0;
  border: 0;
  background: transparent;
  font: 400 var(--text-lg)/var(--lh-prose) var(--font-reading-body);
  line-break: strict;
  word-break: normal;
  overflow-wrap: anywhere;
}
.sv-msg.user {
  flex-direction: column;
  align-items: flex-end;
  gap: 0;
}
.sv-msg.user .sv-msg-name { color: var(--sv-ink-faint); }
.sv-msg.user .sv-chat-reply {
  position: relative;
  max-width: min(84%, 35em);
  padding: var(--space-3) var(--space-4);
  border: 1px solid var(--sv-line-strong);
  border-inline-end: 4px solid var(--chat-reply-accent);
  box-shadow: 4px 4px 0 var(--sv-line);
  background: var(--sv-surface-elevated);
  color: var(--sv-ink);
  font: 400 1rem/var(--lh-body) var(--font-reading-body);
  line-break: strict;
}
.sv-msg.user .sv-chat-reply::before {
  content: '';
  position: absolute;
  right: 0;
  top: 0;
  width: 8px;
  height: 8px;
  background: var(--sv-red);
}
.sv-chat-reply { --chat-reply-accent: var(--sv-ink); }
.sv-chat-prose :deep(> p), .sv-chat-reply :deep(> div > p) { margin: 0; text-wrap: pretty; }
.sv-chat-prose :deep(> p + p), .sv-chat-reply :deep(> div > p + p) { margin-block-start: .55em; }
.sv-msg-actions { margin-block-start: var(--space-1); }
.sv-msg-action-more { display: none; }
.sv-msg:focus-within .sv-msg-actions { opacity: 1; }

@media (max-width: 767px) {
  .sv-msg { margin-bottom: var(--space-3-5); }
  .sv-msg.assistant .sv-chat-prose { font-size: 1rem; }
  .sv-msg.user .sv-chat-reply { max-width: 92%; padding: var(--space-2-5) var(--space-3); }
  .sv-msg.assistant .sv-msg-html, .sv-msg.system .sv-msg-bubble {
    max-width: none;
    padding: var(--space-3) var(--space-3-5);
    font-size: var(--text-md);
  }
  .sv-msg.assistant .sv-msg-html {
    border-width: var(--bw-thin);
    border-top-width: 2px;
  }
  /* V4 渐进披露触屏操作条:默认仅露主动作与「⋯ 更多」,齐左紧凑不刷屏 */
  .sv-msg-actions { align-items: center; flex-wrap: wrap; gap: var(--space-2); }
  .sv-msg.user .sv-msg-actions { justify-content: flex-end; }
  .sv-msg-actions:not(.expanded) .sv-msg-action-extra { display: none; }
  .sv-msg-action-more { display: inline-flex; }
  .sv-msg .sv-msg-action {
    display: inline-flex;
    align-items: center;
    min-width: 44px;
    min-height: 28px;
    padding: 0 var(--space-1);
    justify-content: flex-start;
    white-space: nowrap;
    line-height: 1;
    font-size: var(--text-2xs);
  }
  .sv-msg-images img { max-width: 100%; max-height: 260px; }
}
</style>
