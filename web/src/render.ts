// 消息 HTML 渲染工具
// 流程:先在原始文本上把角色卡正则脚本(regex_scripts)命中的片段替换为唯一占位符,
//       再对整段做 HTML 转义(LLM 输出不可信,防注入),最后把占位符还原为脚本自带的
//       replaceString(作者可信 HTML)。
// 排版修复:v1 无脑剥离 <script> 且注入 <style> 为全局作用域,导致状态栏脚本不执行、
//           @keyframes 等命名污染整个页面。本版:
//           - 样式作用域化:每条规则加祖先前缀(等效 @scope 降级),keyframes 重命名
//           - 脚本受控执行:提取 <script> 源码(剥 import),由调用方在容器挂载后执行
//           - <UpdateVariable> 块由 mvu 解析器剥离,不进入渲染
import sanitizeHtml from 'sanitize-html';
import type { RegexScript } from './api';
import { parseUpdateVariable } from './mvu/parser';
import { renderMarkdown } from './markdown';
import {
  applyKeyframeRename,
  sanitizeScopedCss,
  sanitizeStyleAttribute,
  scopeCss,
  stripStyleCloseTags,
} from './cssSanitize';
import {
  injectFontAwesomeFallbackIcons,
  stripDisplayNoneElements,
  stripEsmSyntax,
} from './utils/htmlCompat';

export { stripEsmSyntax } from './utils/htmlCompat';

// CSS 清洗/作用域化实现已抽至 ./cssSanitize(沙箱运行期 <style> 通道复用同一管线);
// 此处 re-export 保持对外导入面不变
export {
  applyKeyframeRename,
  cssUrlsSafe,
  sanitizeCssDeclarations,
  sanitizeScopedCss,
  sanitizeStyleAttribute,
  scopeCss,
  stripCssComments,
} from './cssSanitize';

/** HTML 转义(防注入) */
export function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

/** JS 风格正则拆分为 (pattern, flags);非 /.../ 形式按普通字符串处理 */
export function splitJsRegex(input: string): { pattern: string; flags: string } | null {
  const t = input.trim();
  if (t.length >= 2 && t.startsWith('/')) {
    const m = /^\/([\s\S]*)\/([gimsuy]*)$/.exec(t);
    if (m) return { pattern: m[1], flags: m[2] };
  }
  return { pattern: t, flags: '' };
}

/**
 * 展开 replace_string 中的捕获组引用,与 String.prototype.replace 语义一致:
 * `$&` 匹配全文、`$1`..`$n` 捕获组、`$$` 字面量 $、`` $` `` 匹配前文本、`$'` 匹配后文本。
 * 函数式 replace 回调的返回值不会做 $ 展开,角色卡脚本 find:/...(\d+).../ replace:'<b>$1</b>'
 * 会原样输出 $1——这里补上标准展开。args 为回调原始参数(match, ...groups, offset, input)。
 */
export function expandReplaceRefs(replaceString: string, args: unknown[]): string {
  // 对齐 SillyTavern regex 引擎(engine.js runRegexScript):替换串经函数返回值插入,
  // 引擎只手工展开 {{match}}/$0、$n、$<name>;其余 $ 序列($$、$&、$`、$')一律字面保留——
  // 作者模板字面量里的 `$` 组合(如 wuwa 卡 `(.*)$\``)不会被吞,且 $& 在 ST 中也是字面量。
  const withMatch = replaceString.replace(/{{match}}/gi, '$0');
  const match = args[0] as string;
  // String.replace 回调参数:[match, p1..pn, offset, input] 或带命名组时尾部再跟 groups
  const maybeGroups = args[args.length - 1];
  const namedGroups =
    maybeGroups !== null && typeof maybeGroups === 'object'
      ? (maybeGroups as Record<string, string | undefined>)
      : undefined;
  const offsetIndex = namedGroups ? args.length - 3 : args.length - 2;
  const groupCount = offsetIndex - 1;
  return withMatch.replaceAll(/\$(\d+)|\$<([^>]+)>/g, (_m, num: string | undefined, name: string | undefined) => {
    if (name !== undefined) return namedGroups?.[name] ?? '';
    const i = Number(num);
    if (i === 0) return match;
    return i <= groupCount ? ((args[i] as string | undefined) ?? '') : '';
  });
}

/** 显示层身份宏上下文:charName 当前角色名,userName 用户名,placement(1=用户输入,2=AI输出) */
export interface DisplayMacroCtx {
  charName?: string;
  userName?: string;
  placement?: number;
}

/**
 * 展开脚本 replace_string 注入的身份宏({{user}}/{{char}} 等,大小写不敏感)。
 * 对齐 SillyTavern:显示层 substituteParams 作用于脚本替换后的完整文本——脚本输出里
 * 新引入的宏(含 <script> 源码内的 '{{user}}',如 wuwa 状态栏 sex-monitor)也会展开。
 * 只处理身份宏;变量类宏({{getvar}} 等)由后端 content_display 或 mvu 宿主负责。
 */
export function expandDisplayMacros(text: string, ctx: DisplayMacroCtx): string {
  const charName = ctx.charName ?? '';
  const userName = ctx.userName ?? '用户';
  return text
    .replace(/\{\{\s*(?:user|user_name)\s*\}\}/gi, userName)
    .replace(/\{\{\s*(?:char|char_name|character_name)\s*\}\}/gi, charName);
}

/** 判断 <script ...> 的 type 属性是否为可执行 JavaScript(缺省/空/JS MIME/module) */
function isExecutableScriptType(attrs: string): boolean {
  const m = /\btype\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(attrs);
  if (!m) return true;
  const raw = (m[1] ?? m[2] ?? m[3] ?? '').split(';')[0].trim().toLowerCase();
  if (!raw) return true;
  return raw === 'module' || /^(?:text|application)\/(?:x-)?(?:java|ecma)script$/.test(raw);
}

/** 从惰性数据 <script type="text/plain"|"application/json"> 提取安全标识属性(class/id/data-*) */
function extractInertScriptAttrs(attrs: string): string {
  const kept: string[] = [];
  const re = /\s([a-zA-Z][\w-]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(attrs)) !== null) {
    const name = m[1].toLowerCase();
    const val = m[2] ?? m[3] ?? m[4] ?? '';
    if (name === 'class' || name === 'id' || name.startsWith('data-')) {
      kept.push(`${name}="${escapeHtml(val)}"`);
    }
  }
  return kept.length ? ' ' + kept.join(' ') : '';
}

/** 提取可执行 <script> 源码(跳过 text/plain、application/json 等非 JS 数据块,并剥掉 ESM import/export) */
export function extractScripts(s: string): string[] {
  const out: string[] = [];
  const re = /<script(\b[^>]*)>([\s\S]*?)<\/script\s*>/gi;
  let m: RegExpExecArray | null;
  while ((m = re.exec(s)) !== null) {
    if (!isExecutableScriptType(m[1])) continue;
    const raw = m[2].trim();
    if (!raw) continue;
    const code = stripEsmSyntax(raw).trim();
    if (code) out.push(code);
  }
  return out;
}

/** 提取并移除 <style> 内容 */
export function extractStyles(s: string): string[] {
  const out: string[] = [];
  const re = /<style\b[^>]*>([\s\S]*?)<\/style\s*>/gi;
  let m: RegExpExecArray | null;
  while ((m = re.exec(s)) !== null) {
    if (m[1].trim()) out.push(m[1].trim());
  }
  return out;
}

/**
 * 内联事件处理器降级为数据属性(onclick="fn(this)" → data-kd-onclick="fn(this)")。
 * 宿主文档绝不执行卡内 inline 代码(安全边界不变:真实 on* 属性仍被清洗);
 * 宿主按属性生成监听,触发时把代码串 postMessage 回该块脚本所属沙箱,在沙箱内求值
 * (见 characterScriptSandbox 的 inline-event 分支;sandbox.html CSP 含 unsafe-eval,
 * 求值对象仅限作者自己的代码,与已授权执行的卡脚本同信任级)。
 * wuwa 状态栏 72 处 onclick(标签页切换等)依赖此链路。
 */
export function demoteInlineHandlers(html: string): string {
  return html.replace(
    /<([a-zA-Z][a-zA-Z0-9-]*)((?:"[^"]*"|'[^']*'|[^>"'])+)>/g,
    (whole: string, tag: string, attrs: string): string => {
      const rewritten = attrs.replace(
        /\s(on[a-zA-Z]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/g,
        (_m, name: string, dq?: string, sq?: string, bare?: string): string => {
          const value = dq ?? sq ?? bare ?? '';
          // 只转义双引号:& 必须原样透传,否则值内已有实体(&quot; 等)会被二次转义,
          // 浏览器属性解析只解码一次,二次转义后沙箱拿到的是未解码的残串
          const escaped = value.replace(/"/g, '&quot;');
          return ` data-kd-${name.toLowerCase()}="${escaped}"`;
        },
      );
      return `<${tag}${rewritten}>`;
    },
  );
}

/**
 * 可见 HTML 白名单:不允许事件处理器、外部媒体或 javascript URL。
 * 链接与图片仅放行 https(与资源界面一致):角色卡作者 HTML 中的外链图(如
 * WuWa 开场界面的 Logo)与站外链接需要保留;data: 仍允许(状态栏内联图)。
 * style 属性放行(值过 sanitizeStyleAttribute 声明级清洗):作者界面的内联定位/
 * 显隐依赖它,整段剥掉会破坏布局(renderHtml 为逐卡主动开启的信任模型)。
 * 表单控件(input/select/textarea/option)放行:角色卡开场界面(如 WuWa 开场
 * 身份/版本/区域选择)依赖表单交互;disabled/checked/selected/value 等状态
 * 属性保留,事件处理器一律剥离(交互经 jQuery 子集绑定)。
 */
const SVG_COMMON_ATTRS = [
  'id', 'class', 'style', 'fill', 'stroke', 'stroke-width', 'stroke-linecap', 'stroke-linejoin',
  'stroke-dasharray', 'stroke-dashoffset', 'opacity', 'fill-opacity', 'stroke-opacity',
  'transform', 'aria-hidden', 'aria-label', 'role', 'data-*',
];

function cleanStyleAttrib(attribs: sanitizeHtml.Attributes): sanitizeHtml.Attributes {
  if (typeof attribs.style !== 'string') return attribs;
  const clean = sanitizeStyleAttribute(attribs.style);
  const next = { ...attribs };
  if (clean) next.style = clean;
  else delete next.style;
  return next;
}

function restoreSvgAttrs(attribs: sanitizeHtml.Attributes, renames: Record<string, string>): sanitizeHtml.Attributes {
  const next = { ...cleanStyleAttrib(attribs) };
  for (const [lower, camel] of Object.entries(renames)) {
    if (lower in next && !(camel in next)) {
      next[camel] = next[lower];
      delete next[lower];
    }
  }
  return next;
}

export function sanitizeVisibleHtml(html: string): string {
  return sanitizeHtml(html, {
    allowedTags: [
      'div', 'span', 'p', 'br', 'hr', 'strong', 'em', 'b', 'i', 'u', 's', 'small',
      'ul', 'ol', 'li', 'dl', 'dt', 'dd', 'table', 'thead', 'tbody', 'tfoot', 'tr', 'th', 'td',
      'details', 'summary', 'blockquote', 'code', 'pre', 'a', 'img', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6',
      // button 保留:状态栏脚本的标签页切换依赖 <button>(事件经 jQuery 子集绑定,属性被清洗)
      'button',
      // 表单控件:开场界面(身份/版本/区域选择、协议勾选)依赖输入交互
      'form', 'label', 'input', 'select', 'option', 'optgroup', 'textarea', 'fieldset', 'legend',
      // 安全静态 SVG 图形子集(绝不放行 script/foreignObject/animate/set)
      'svg', 'g', 'path', 'circle', 'ellipse', 'rect', 'line', 'polyline', 'polygon',
      'defs', 'linearGradient', 'radialGradient', 'lineargradient', 'radialgradient',
      'stop', 'symbol', 'use', 'title',
    ],
    allowedAttributes: {
      // id 必须保留:状态栏脚本(jQuery 子集)用 #id 选择器定位元素,剥离后脚本静默空转;
      // style 值经 transformTags 清洗(声明级,与规则体同一管线)。
      // width/height 属性保留(实跑问题 5):酒馆状态栏常用 <table width="100%"> 或
      // <div width=…> 排版,旧白名单只放行 img,表格宽度属性被剥后塌成内容宽,
      // 表现为「状态栏文案显示不全/错位」。
      '*': ['class', 'title', 'aria-label', 'aria-hidden', 'role', 'data-*', 'id', 'style'],
      div: ['style', 'class', 'id', 'width', 'height', 'align'],
      table: ['style', 'class', 'id', 'width', 'height', 'border', 'cellpadding', 'cellspacing', 'align'],
      thead: ['style', 'class', 'id', 'align'],
      tbody: ['style', 'class', 'id', 'align'],
      tfoot: ['style', 'class', 'id', 'align'],
      tr: ['style', 'class', 'id', 'align'],
      a: ['href', 'title', 'target', 'rel', 'class', 'aria-label', 'style'],
      img: ['src', 'alt', 'title', 'class', 'width', 'height', 'style'],
      th: ['colspan', 'rowspan', 'scope', 'class', 'style', 'width', 'height', 'align', 'valign'],
      td: ['colspan', 'rowspan', 'class', 'style', 'width', 'height', 'align', 'valign'],
      button: ['type', 'disabled', 'value', 'name', 'class', 'id', 'style', 'title', 'aria-label'],
      form: ['action', 'method', 'class', 'id', 'style'],
      label: ['for', 'class', 'id', 'style'],
      input: ['type', 'name', 'value', 'placeholder', 'checked', 'disabled', 'min', 'max', 'maxlength', 'size', 'class', 'id', 'style'],
      select: ['name', 'multiple', 'disabled', 'size', 'class', 'id', 'style'],
      option: ['value', 'selected', 'disabled', 'class', 'id', 'style'],
      optgroup: ['label', 'disabled', 'class', 'id', 'style'],
      textarea: ['name', 'rows', 'cols', 'placeholder', 'disabled', 'maxlength', 'class', 'id', 'style'],
      fieldset: ['disabled', 'class', 'id', 'style'],
      svg: [...SVG_COMMON_ATTRS, 'viewBox', 'viewbox', 'xmlns', 'width', 'height', 'preserveAspectRatio', 'preserveaspectratio', 'x', 'y'],
      g: SVG_COMMON_ATTRS,
      path: [...SVG_COMMON_ATTRS, 'd', 'fill-rule', 'clip-rule'],
      circle: [...SVG_COMMON_ATTRS, 'cx', 'cy', 'r'],
      ellipse: [...SVG_COMMON_ATTRS, 'cx', 'cy', 'rx', 'ry'],
      rect: [...SVG_COMMON_ATTRS, 'x', 'y', 'rx', 'ry', 'width', 'height'],
      line: [...SVG_COMMON_ATTRS, 'x1', 'y1', 'x2', 'y2'],
      polyline: [...SVG_COMMON_ATTRS, 'points'],
      polygon: [...SVG_COMMON_ATTRS, 'points', 'fill-rule'],
      defs: ['id', 'class', 'style'],
      linearGradient: ['id', 'class', 'x1', 'y1', 'x2', 'y2', 'gradientUnits', 'gradientunits', 'gradientTransform', 'gradienttransform', 'spreadMethod', 'spreadmethod'],
      lineargradient: ['id', 'class', 'x1', 'y1', 'x2', 'y2', 'gradientUnits', 'gradientunits', 'gradientTransform', 'gradienttransform', 'spreadMethod', 'spreadmethod'],
      radialGradient: ['id', 'class', 'cx', 'cy', 'r', 'fx', 'fy', 'gradientUnits', 'gradientunits', 'gradientTransform', 'gradienttransform', 'spreadMethod', 'spreadmethod'],
      radialgradient: ['id', 'class', 'cx', 'cy', 'r', 'fx', 'fy', 'gradientUnits', 'gradientunits', 'gradientTransform', 'gradienttransform', 'spreadMethod', 'spreadmethod'],
      stop: ['offset', 'stop-color', 'stop-opacity', 'class', 'style'],
      symbol: ['id', 'class', 'viewBox', 'viewbox', 'preserveAspectRatio', 'preserveaspectratio', 'width', 'height'],
      use: [...SVG_COMMON_ATTRS, 'href', 'x', 'y', 'width', 'height'],
      title: ['id', 'class'],
    },
    // img 额外放行 http(2026-11-06 实机取证):角色卡插图大量使用 http 图床,
    // 旧白名单只剩 data/https 时整张图被 sanitizer 丢弃,表现为「插图消失」。
    // 脚本/链接仍只放行 https,http 图片无法执行脚本。
    allowedSchemes: ['data', 'https'],
    allowedSchemesByTag: { img: ['data', 'https', 'http'] },
    allowProtocolRelative: false,
    transformTags: {
      // style 属性声明级清洗(与 <style> 规则体同一管线:剥 expression/javascript:/
      // 非白名单 url() 与 behavior 绑定;position 等布局声明放行,见 sanitizeScopedCss)
      '*': (tagName, attribs) => ({ tagName, attribs: cleanStyleAttrib(attribs) }),
      a: (_tagName, attribs) => ({
        tagName: 'a',
        attribs: { ...cleanStyleAttrib(attribs), target: '_blank', rel: 'noopener noreferrer' },
      }),
      svg: (_tagName, attribs) => ({
        tagName: 'svg',
        attribs: restoreSvgAttrs(attribs, { viewbox: 'viewBox', preserveaspectratio: 'preserveAspectRatio' }),
      }),
      symbol: (_tagName, attribs) => ({
        tagName: 'symbol',
        attribs: restoreSvgAttrs(attribs, { viewbox: 'viewBox', preserveaspectratio: 'preserveAspectRatio' }),
      }),
      lineargradient: (_tagName, attribs) => ({
        tagName: 'linearGradient',
        attribs: restoreSvgAttrs(attribs, { gradientunits: 'gradientUnits', gradienttransform: 'gradientTransform', spreadmethod: 'spreadMethod' }),
      }),
      radialgradient: (_tagName, attribs) => ({
        tagName: 'radialGradient',
        attribs: restoreSvgAttrs(attribs, { gradientunits: 'gradientUnits', gradienttransform: 'gradientTransform', spreadmethod: 'spreadMethod' }),
      }),
      use: (_tagName, attribs) => {
        const next = { ...cleanStyleAttrib(attribs) };
        const rawHref = (next.href ?? next['xlink:href'] ?? '').trim();
        delete next['xlink:href'];
        // <use> 仅放行同文档 #id 片段引用,拒绝外链/脚本 URL
        if (/^#[\w-]+$/.test(rawHref)) next.href = rawHref;
        else delete next.href;
        return { tagName: 'use', attribs: next };
      },
    },
    disallowedTagsMode: 'discard',
  });
}

/**
 * 消息专用 HTML 白名单(酒馆式消息渲染,RPFLOW 提交 3)。
 * 与 sanitizeVisibleHtml(角色卡 scoped 信任模型:style/id/class/表单全放行)不同,
 * 本 profile 面向「未命中角色卡脚本的消息正文」:只放行核心结构标签,卡片自带的
 * 样式一律剥除(口径:style/class/id/事件全剥),细节观感由 Kedai 统一定义
 * (content.css 的 .sv-msg-bubble.sv-msg-html 段)。
 *  - 标签:结构/标题/列表/表格/details+summary + a/img;
 *  - 属性:仅 a(href/title)、img(src/alt/title/width/height)、details(open)、
 *    th/td(colspan/rowspan);class 只为注入的 sv-status-block 开门(余者剥除);
 *  - 协议:a 仅 https;img 仅 data:/https:(与 sanitizeVisibleHtml 同口径);
 *  - <statusblock> 映射为 div.sv-status-block(酒馆无此核心标签,按「卡片自带
 *    约定标签」对待,映射为 Kedai 状态面板);
 *  - 未知标签与注释整体丢弃(disallowedTagsMode: discard)。
 */
export function sanitizeMessageHtml(html: string): string {
  // 1) 在剥 style 之前整块剔除 display:none 元素,防 AI-only 隐藏指导泄露到可见正文
  // 2) 保护独立占位标签 <USER>/<user>,避免被 discard 吞掉(宅女日志等卡)
  const prepared = stripDisplayNoneElements(html).replace(/<(USER|user)>/g, '&lt;$1&gt;');
  return sanitizeHtml(prepared, {
    allowedTags: [
      'div', 'span', 'p', 'br', 'hr',
      'strong', 'em', 'b', 'i', 'u', 's', 'small', 'sub', 'sup', 'mark',
      'h1', 'h2', 'h3', 'h4', 'h5', 'h6',
      'ul', 'ol', 'li', 'dl', 'dt', 'dd',
      'blockquote', 'code', 'pre',
      'table', 'caption', 'thead', 'tbody', 'tfoot', 'tr', 'th', 'td',
      'details', 'summary',
      'a', 'img',
    ],
    allowedAttributes: {
      a: ['href', 'title', 'target', 'rel'],
      img: ['src', 'alt', 'title', 'width', 'height'],
      details: ['open'],
      th: ['colspan', 'rowspan'],
      td: ['colspan', 'rowspan'],
      // class 仅为 transformTags 注入的 sv-status-block 开门(allowedClasses 逐个白名单)
      div: ['class'],
    },
    allowedClasses: { div: ['sv-status-block'] },
    // img 额外放行 http:同 sanitizeVisibleHtml,http 图床的角色卡插图不能整张消失
    allowedSchemes: ['https'],
    allowedSchemesByTag: { a: ['https'], img: ['data', 'https', 'http'] },
    allowProtocolRelative: false,
    transformTags: {
      // 卡片约定标签 <StatusBlock> → Kedai 状态面板(原属性全丢,只留注入类名)
      statusblock: () => ({ tagName: 'div', attribs: { class: 'sv-status-block' } }),
      // 链接:新窗口 + rel 安全属性(href 协议白名单在属性过滤阶段把关)
      a: (_tagName, attribs) => ({
        tagName: 'a',
        attribs: { ...attribs, target: '_blank', rel: 'noopener noreferrer' },
      }),
    },
    disallowedTagsMode: 'discard',
  });
}

/** 移除 head/可执行 script/style 骨架,仅保留 body 内部可见内容;
 *  非 JS 数据型 <script type="text/plain"|"application/json"> 转为隐藏 <div>(内容 HTML 转义,零执行、保选择器与 textContent) */
function extractBody(s: string): string {
  let t = s;
  const headMatch = /<head\b[\s\S]*?<\/head>/i.exec(t);
  if (headMatch) {
    const bodyMatch = /<body\b[^>]*>([\s\S]*?)<\/body>/i.exec(t);
    t = bodyMatch ? bodyMatch[1] : t.slice(headMatch[0].length);
  }
  t = t.replace(/<script(\b[^>]*)>([\s\S]*?)<\/script\s*>/gi, (_whole, attrs: string, inner: string) => {
    if (isExecutableScriptType(attrs)) return '';
    const safeAttrs = extractInertScriptAttrs(attrs);
    return `<div${safeAttrs} data-kd-raw-script="1" style="display:none">${escapeHtml(inner)}</div>`;
  });
  t = t.replace(/<style\b[\s\S]*?<\/style\s*>/gi, '');
  return t.trim();
}

export interface ScopedScriptHtml {
  /** 可渲染 HTML(含作用域化 style 内联 + body 内容) */
  html: string;
  /** 需执行的脚本源码(已剥 import) */
  scripts: string[];
  /** 容器唯一 scopeId */
  scopeId: string;
}

let scopeSeq = 0;

/**
 * 把脚本的 replaceString 转成作用域化 HTML + 待执行脚本。
 * 生成结构:
 *   <div data-kd-scope="{scopeId}">
 *     <style>{作用域化样式}</style>
 *     {body 可见内容}
 *   </div>
 * 脚本调用方在容器挂载后执行(先 setMvuHostContext,再 flushJqReady)。
 * seed 可选:传入后 scopeId 稳定为 `k{seed}`(消息渲染复用同一容器,避免脚本重复执行)。
 */
export function buildScopedScriptHtml(replaceString: string, seed?: string): ScopedScriptHtml {
  let s = replaceString;
  // 1) 剥 markdown 代码围栏
  const fence = /^```(?:html|html\.handlebars)?\s*\r?\n?/i;
  const fenceEnd = /\r?\n?```\s*$/;
  if (fence.test(s)) s = s.replace(fence, '');
  if (fenceEnd.test(s)) s = s.replace(fenceEnd, '');

  const styles = extractStyles(s);
  const scripts = extractScripts(s);
  // inline 事件先降级为 data-kd-on*(可存活过白名单),宿主绑监听转发沙箱求值;
  // 再对空白 FontAwesome 图标标签补离线可读字形(C9,防外链 CSS 剥离后状态栏图标全空白)
  const body = injectFontAwesomeFallbackIcons(sanitizeVisibleHtml(demoteInlineHandlers(extractBody(s))));
  // 替换值经清洗后无可见内容且无脚本(如「状态栏代码块」把占位符包成围栏,
  // 围栏内标签被白名单丢弃)时返回空,调用方跳过注入,避免消息尾部出现空容器
  if (!body.trim() && scripts.length === 0) {
    return { html: '', scripts, scopeId: '' };
  }
  const scopeId = seed ? `k${seed}` : `k${Date.now().toString(36)}${(scopeSeq++).toString(36)}`;

  let cssText = '';
  for (const css of styles) {
    const scoped = scopeCss(sanitizeScopedCss(css), scopeId);
    cssText += stripStyleCloseTags(applyKeyframeRename(scoped.css, scoped.keyframes)) + '\n';
  }
  cssText = stripStyleCloseTags(cssText);

  const html = `<div data-kd-scope="${scopeId}">${cssText.trim() ? `<style>${cssText}</style>` : ''}${body}</div>`;
  return { html, scripts, scopeId };
}

/** 生成每次渲染独立的不可预测占位符 nonce(消除 KDAI_PH_1/KDAI_PH_10 前缀碰撞与 LLM 字面伪造) */
function makeRenderNonce(): string {
  return `${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 10)}`;
}

/**
 * F-P0-4 两阶段捕获组隔离:
 * 将静态模板中的 `{{match}}`/`$0`/`$1..$n`/`$<name>` 替换为不可伪造私有区占位符,
 * 先对纯静态模板提取 <script>/<style> 与降级 onclick,最后再把安全转义后的捕获值还原回 HTML。
 * 这样 LLM 输出中的 `<script>`/`onclick`/`data-kd-onclick` 永远不可能被提权为作者脚本或事件!
 */
function isolateReplaceRefs(
  replaceString: string,
  args: unknown[],
  nonce: string,
): { template: string; captures: Array<{ token: string; raw: string }> } {
  const withMatch = replaceString.replace(/{{match}}/gi, '$0');
  const match = args[0] as string;
  const maybeGroups = args[args.length - 1];
  const namedGroups =
    maybeGroups !== null && typeof maybeGroups === 'object'
      ? (maybeGroups as Record<string, string | undefined>)
      : undefined;
  const offsetIndex = namedGroups ? args.length - 3 : args.length - 2;
  const groupCount = offsetIndex - 1;
  const captures: Array<{ token: string; raw: string }> = [];
  const template = withMatch.replaceAll(
    /\$(\d+)|\$<([^>]+)>/g,
    (_m, num: string | undefined, name: string | undefined) => {
      let raw: string;
      if (name !== undefined) {
        raw = namedGroups?.[name] ?? '';
      } else {
        const i = Number(num);
        raw = i === 0 ? match : i <= groupCount ? ((args[i] as string | undefined) ?? '') : '';
      }
      const token = `\uE002KDAI_CAP_${captures.length}_${nonce}\uE003`;
      captures.push({ token, raw });
      return token;
    },
  );
  return { template, captures };
}

/** 将隔离的捕获组占位符以 HTML 转义后的纯文本安全还原到已清洗 HTML 中 */
function restoreIsolatedCaptures(
  html: string,
  captures: Array<{ token: string; raw: string }>,
): string {
  let out = html;
  for (const { token, raw } of captures) {
    if (out.includes(token)) out = out.split(token).join(escapeHtml(raw));
  }
  return out;
}

/**
 * 对消息文本应用角色卡正则脚本,返回可渲染 HTML。
 * 兼容旧签名(纯 HTML,不含脚本执行)——ChatWindow 改用 buildScopedScriptHtml 以获得脚本。
 * 1) 原文上按脚本链顺序把命中片段替换为占位符(控制字符,不受转义影响)
 * 2) 整体 HTML 转义(LLM 输出不可信)
 * 3) 占位符还原为脚本 replaceString(作者可信,清洗后保留 HTML)
/**
 * 酒馆楼层深度过滤:depth 0 = 最新一条消息,向历史递增。脚本带 min_depth/max_depth
 * 时仅对范围内楼层生效(如 wuwa 卡「删除远楼层开场标记」minDepth=2,只清理历史
 * 楼层,当前开场的占位符须留给渲染脚本)。depth 未传表示不过滤(兼容旧调用)。
 */
export function scriptAppliesAtDepth(script: RegexScript, depth: number | undefined): boolean {
  if (depth === undefined) return true;
  if (script.min_depth != null && depth < script.min_depth) return false;
  if (script.max_depth != null && depth > script.max_depth) return false;
  return true;
}

/** 判断脚本是否仅作用于发往 LLM 的提示词(显示层应跳过) */
function isPromptOnlyDisplaySkip(script: RegexScript): boolean {
  return script.prompt_only === true && !script.markdown_only;
}

/** ST placement 过滤:placement 未传或脚本未声明 placement 数组时默认放行 */
export function scriptAppliesAtPlacement(script: RegexScript, placement: number | undefined): boolean {
  if (placement === undefined) return true;
  if (!Array.isArray(script.placement) || script.placement.length === 0) return true;
  return script.placement.includes(placement);
}

const BLOCK_HTML_RE =
  /<\/?(?:div|p|table|thead|tbody|tfoot|tr|td|th|ul|ol|li|dl|dt|dd|h[1-6]|details|summary|form|hr|blockquote|pre|section|header|footer|nav|article|aside|main|figure|figcaption|svg|iframe|br|head|body|html|style|script)\b/i;

/** 行内替换判定:不含围栏、<style>、<script> 及任何块级 HTML 标签(避免把词替换拆断成独立 <div data-kd-scope>) */
function isInlineReplacement(value: string): boolean {
  if (/^\s*```/.test(value)) return false;
  return !BLOCK_HTML_RE.test(value);
}

/**
 * 无效正则 / 空替换串 / 禁用的脚本跳过。
 */
export function renderScriptedHtml(text: string, scripts: RegexScript[], depth?: number, macros?: DisplayMacroCtx): string {
  // 第 1 步:原文占位符化(带私有区定界符 + 随机 nonce,杜绝 KDAI_PH_1/KDAI_PH_10 前缀碰撞)
  const nonce = makeRenderNonce();
  const placeholders: Array<{ ph: string; value: string }> = [];
  let source = text;
  for (const script of scripts) {
    if (!scriptAppliesAtDepth(script, depth)) continue;
    if (!scriptAppliesAtPlacement(script, macros?.placement)) continue;
    if (!script.enabled) continue;
    if (isPromptOnlyDisplaySkip(script)) continue;
    if (!script.replace_string) continue;
    const parsed = splitJsRegex(script.find_regex);
    if (!parsed || !parsed.pattern) continue;
    let re: RegExp;
    try {
      re = new RegExp(parsed.pattern, parsed.flags.includes('g') ? parsed.flags : parsed.flags + 'g');
    } catch {
      continue; // 无效正则跳过
    }
    source = source.replace(re, (...args: unknown[]) => {
      const ph = `\uE000KDAI_PH_${placeholders.length}_${nonce}\uE001`;
      const { template, captures } = isolateReplaceRefs(script.replace_string, args, nonce);
      let tpl = template;
      if (macros) tpl = expandDisplayMacros(tpl, macros);
      const cleaned = restoreIsolatedCaptures(cleanScriptHtml(tpl), captures);
      placeholders.push({ ph, value: cleaned });
      return ph;
    });
  }
  if (placeholders.length === 0) {
    // 无脚本命中:直接转义输出(纯文本)
    return escapeHtml(text);
  }
  // 第 2 步:整体转义(占位符为私有区字符,不受转义影响)
  let html = escapeHtml(source);
  // 第 3 步:还原占位符(不二次转义)
  for (const { ph, value } of placeholders) {
    html = html.split(ph).join(value);
  }
  return html;
}

export interface ScopedRenderResult {
  /** 完整可 v-html 的 HTML(含全部作用域容器) */
  html: string;
  /** 待执行脚本块:scopeId 对应容器,scripts 为源码 */
  blocks: Array<{ scopeId: string; scripts: string[] }>;
}

/**
 * 状态栏「渲染脚本」判定:启用、有替换串、正则应 <StatusPlaceHolderImpl/>,
 * 且替换串里不含占位符本身(不含 = 直接把占位符渲染成界面;含 = 只是把占位符
 * 包回代码围栏的「包裹脚本」,如碧蓝卡「状态栏代码块」,不应抢在渲染脚本前)。
 * 渲染脚本必须排在包裹脚本之前执行,否则占位符先被包裹脚本吞掉,渲染脚本
 * 永远匹配不到(碧蓝卡「ui」手机界面空白)。
 */
function isStatusRenderScript(s: RegexScript): boolean {
  return (
    s.enabled &&
    !!s.replace_string &&
    /StatusPlaceHolderImpl/i.test(s.find_regex) &&
    !/StatusPlaceHolderImpl/i.test(s.replace_string)
  );
}

/**
 * 应用脚本后返回渲染结果:完整 html + 待执行脚本块。
 * 未命中任何脚本返回 null(由调用方走 markdown 渲染)。
 * seed 可选:稳定 scopeId(同消息重渲染复用同一容器,避免脚本重复执行)。
 * ChatWindow 一次性 v-html html;DOM 挂载后逐块 setMvuHostContext 并执行 scripts。
 */
export function renderScopedScripts(
  text: string,
  scripts: RegexScript[],
  seed?: string,
  depth?: number,
  macros?: DisplayMacroCtx,
): ScopedRenderResult | null {
  // 先剥离 mvu <UpdateVariable> 块(仅用于变量更新,不进入任何渲染)
  const { cleaned } = parseUpdateVariable(text);
  let source = cleaned;
  // 1) 隐藏类脚本(空替换串 + markdown_only)先剥除命中片段:<thinking>/剧情/信息/摘要等
  //    块不显示给用户,只保留开场剧情。仅处理 markdown_only=true 的脚本——markdown_only=false
  //    的「对AI隐藏状态栏」等仅注入提示词,显示层剥掉会把渲染脚本要用的
  //    <StatusPlaceHolderImpl/> 占位符一并移除,导致界面不渲染。
  for (const script of scripts) {
    if (!scriptAppliesAtDepth(script, depth)) continue;
    if (!scriptAppliesAtPlacement(script, macros?.placement)) continue;
    if (!script.enabled) continue;
    if (isPromptOnlyDisplaySkip(script)) continue;
    if (script.replace_string && script.replace_string.trim()) continue; // 只处理隐藏类
    if (!script.markdown_only) continue; // 显示层只应用 markdown_only 脚本
    const parsed = splitJsRegex(script.find_regex);
    if (!parsed || !parsed.pattern) continue;
    let re: RegExp;
    try {
      re = new RegExp(parsed.pattern, parsed.flags.includes('g') ? parsed.flags : parsed.flags + 'g');
    } catch {
      continue;
    }
    source = source.replace(re, '');
  }
  // 2) 渲染脚本(非空替换):渲染脚本优先,避免被包裹脚本抢占
  //   (渲染脚本把 <StatusPlaceHolderImpl/> 渲染成界面;包裹脚本只把它包回围栏)
  const ordered = [...scripts].sort(
    (a, b) => Number(isStatusRenderScript(b)) - Number(isStatusRenderScript(a)),
  );
  const nonce = makeRenderNonce();
  const placeholders: Array<{
    ph: string;
    template: string;
    captures: Array<{ token: string; raw: string }>;
    plainExpanded: string;
    isPlainTextTemplate: boolean;
  }> = [];
  for (const script of ordered) {
    if (!scriptAppliesAtDepth(script, depth)) continue;
    if (!scriptAppliesAtPlacement(script, macros?.placement)) continue;
    if (!script.enabled) continue;
    if (isPromptOnlyDisplaySkip(script)) continue;
    if (!script.replace_string) continue;
    const parsed = splitJsRegex(script.find_regex);
    if (!parsed || !parsed.pattern) continue;
    let re: RegExp;
    try {
      re = new RegExp(parsed.pattern, parsed.flags.includes('g') ? parsed.flags : parsed.flags + 'g');
    } catch {
      continue;
    }
    source = source.replace(re, (...args: unknown[]) => {
      const ph = `\uE000KDAI_PH_${placeholders.length}_${nonce}\uE001`;
      const { template: rawTpl, captures } = isolateReplaceRefs(script.replace_string, args, nonce);
      const template = macros ? expandDisplayMacros(rawTpl, macros) : rawTpl;
      const isPlainTextTemplate = isInlineReplacement(template) && !/<[a-zA-Z!/]/.test(template);
      let plainExpanded = '';
      if (isPlainTextTemplate) {
        plainExpanded = expandReplaceRefs(script.replace_string, args);
        if (macros) plainExpanded = expandDisplayMacros(plainExpanded, macros);
      }
      placeholders.push({ ph, template, captures, plainExpanded, isPlainTextTemplate });
      return ph;
    });
  }
  if (placeholders.length === 0) return null;
  // 区分行内替换(纯文本/行内标签,不拆段落)与块级组件(scoped <div> 容器 + 样式/脚本);
  // F-P0-4:HTML/脚本替换仅从静态 template 提取 <script> 与降级 onclick,捕获组最后以 escapeHtml 还原。
  const inlineHtmlMap = new Map<string, string>();
  const built: Array<{ index: number; scoped: ScopedScriptHtml }> = [];
  for (let i = 0; i < placeholders.length; i++) {
    const p = placeholders[i];
    if (p.isPlainTextTemplate) {
      // 纯文本词替换(如赛马娘「不行了→牡蛎」「笨蛋→baka」):直接回填正文再走单一 markdown(html:false)
      source = source.split(p.ph).join(p.plainExpanded);
      continue;
    }
    if (isInlineReplacement(p.template)) {
      const token = `\uE000KDAIINL_${i}_${nonce}\uE001`;
      const cleanInline = restoreIsolatedCaptures(
        sanitizeVisibleHtml(demoteInlineHandlers(p.template)),
        p.captures,
      );
      inlineHtmlMap.set(token, cleanInline);
      source = source.split(p.ph).join(token);
      continue;
    }
    const scoped = buildScopedScriptHtml(p.template, seed ? `${seed}-${i}` : undefined);
    // 仅向已清洗 HTML 还原转义后的捕获组;绝不向可执行 scripts 注入 LLM 捕获内容!
    const safeScripts = scoped.scripts.map((code) => {
      let cleanCode = code;
      for (const { token } of p.captures) {
        if (cleanCode.includes(token)) cleanCode = cleanCode.split(token).join('');
      }
      return cleanCode;
    });
    built.push({
      index: i,
      scoped: {
        ...scoped,
        html: restoreIsolatedCaptures(scoped.html, p.captures),
        scripts: safeScripts,
      },
    });
  }
  // 过滤空容器:替换值经清洗后为空(如包裹脚本把占位符包成围栏后,围栏内标签被
  // 白名单丢弃)时不再注入,避免消息尾部出现空 div;也不产生脚本块
  const valid = built.filter((b) => b.scoped.html.trim().length > 0);
  const blocks: Array<{ scopeId: string; scripts: string[] }> = valid.map((b) => ({
    scopeId: b.scoped.scopeId,
    scripts: b.scoped.scripts,
  }));
  const builtByIndex = new Map(valid.map((b) => [b.index, b.scoped]));
  for (const b of valid) {
    source = source.split(placeholders[b.index].ph).join(`\u0000KDAI_BLOCK_${b.index}\u0000`);
  }
  // 空容器占位符剥除,避免占位符裸露在正文中
  for (const b of built) {
    if (!builtByIndex.has(b.index)) {
      source = source.split(placeholders[b.index].ph).join('');
    }
  }
  // 正文段(非脚本)走 markdown 渲染,保留换行;脚本占位符按段拆分后独立注入 scoped 容器
  const segments = source.split(/(\u0000KDAI_BLOCK_\d+\u0000)/g);
  let html = '';
  for (const seg of segments) {
    const m = /^\u0000KDAI_BLOCK_(\d+)\u0000$/.exec(seg);
    if (m) {
      const scoped = builtByIndex.get(Number(m[1]));
      if (scoped && scoped.html.trim().length > 0) html += scoped.html;
    } else if (seg) {
      let rendered = renderMdSegment(seg);
      for (const [token, inlineHtml] of inlineHtmlMap) {
        if (rendered.includes(token)) rendered = rendered.split(token).join(inlineHtml);
      }
      html += rendered;
    }
  }
  return { html, blocks };
}

/** 正文段渲染:markdown 渲染,保留换行段落;剥离残留脚本占位符 */
function renderMdSegment(seg: string): string {
  let s = seg;
  // 占位符若残留(替换异常)则静默丢弃,避免控制字符进入页面
  s = s.replace(/\u0000/g, '');
  if (!s.trim()) return '';
  return renderMarkdown(s);
}

/** 兼容旧调用:清洗脚本 HTML(不含 script,样式作用域化由 buildScopedScriptHtml 负责) */
export function cleanScriptHtml(replaceString: string): string {
  return buildScopedScriptHtml(replaceString).html;
}

/**
 * 角色卡脚本中是否存在把 <StatusPlaceHolderImpl/> 渲染为 HTML 状态栏的脚本
 * (启用、有替换串、正则应占位符)。存在时状态栏文本可借此渲染为 HTML 卡片。
 */
export function hasStatusPlaceholderScript(scripts: RegexScript[]): boolean {
  return scripts.some((s) => s.enabled && !!s.replace_string && /StatusPlaceHolderImpl/i.test(s.find_regex));
}

/**
 * 组装消息渲染文本:带状态栏且角色卡存在 HTML 状态栏脚本时,在正文后追加占位符,
 * 使状态栏被「状态栏」正则脚本识别渲染为 HTML 卡片(脚本用变量树填充动态数据);
 * 否则原样返回正文(状态栏走纯文本气泡 extra.status_bar)。
 * 正文已含 <StatusPlaceHolderImpl/>(如备用开场自带界面占位符)时不再追加,避免双卡片重复渲染。
 */
export function buildMessageRenderText(
  text: string,
  statusBarText: string | null | undefined,
  hasStatusScript: boolean,
): string {
  if (statusBarText && hasStatusScript && !/<StatusPlaceHolderImpl/i.test(text)) {
    return `${text}\n<StatusPlaceHolderImpl/>`;
  }
  return text;
}

/**
 * 应用「隐藏类」脚本(replace_string 为空的脚本,如「对 AI 隐藏状态栏」):
 * 把命中片段替换为空,用于 HTML 渲染关闭时剥掉 `<StatusPlaceHolderImpl/>` 等占位符,
 * 避免其裸露在 markdown 正文中。
 */
export function stripHiddenPlaceholders(
  text: string,
  scripts: RegexScript[],
  depth?: number,
  placement?: number,
): string {
  let out = text;
  for (const script of scripts) {
    if (!scriptAppliesAtDepth(script, depth)) continue;
    if (!scriptAppliesAtPlacement(script, placement)) continue;
    if (!script.enabled) continue;
    if (isPromptOnlyDisplaySkip(script)) continue;
    if (script.replace_string && script.replace_string.trim()) continue; // 只处理隐藏类
    const parsed = splitJsRegex(script.find_regex);
    if (!parsed || !parsed.pattern) continue;
    let re: RegExp;
    try {
      re = new RegExp(parsed.pattern, parsed.flags.includes('g') ? parsed.flags : parsed.flags + 'g');
    } catch {
      continue;
    }
    out = out.replace(re, '');
  }
  return out;
}

/**
 * 从消息文本提取「远程资源界面」加载目标。
 * 兼容酒馆角色卡常见开场模式 —— `$('body').load('https://…')` /
 * `$("body").load("https://…")`(作者把资源下载界面挂到开场消息):
 * 原版酒馆助手直接注入 body 执行,kedai 改为沙箱 iframe 隔离加载。
 * 仅接受 https URL(拒绝 http/javascript:/data: 等,防本地读取与注入)。
 * 返回 URL;未命中返回 null。
 */
export function extractBodyLoadUrl(text: string): string | null {
  if (!text) return null;
  // $('body').load('URL') / $("body").load("URL") / body.load(...) / #id.load(...):
  // 兼容 jQuery 选择器写法与引号变体,URL 一律经 isSafeResourceUrl(https) 把关
  const re = /\.load\s*\(\s*['"]([^'"]+)['"]\s*\)/i;
  const m = re.exec(text);
  if (!m) return null;
  const url = m[1].trim();
  return isSafeResourceUrl(url) ? url : null;
}

/** 资源界面 URL 白名单:仅 https,拒绝本地/数据/脚本协议 */
export function isSafeResourceUrl(url: string): boolean {
  try {
    const u = new URL(url);
    return u.protocol === 'https:' && !u.username && !u.password;
  } catch {
    return false;
  }
}

/**
 * 构建「远程资源界面」卡片 HTML(下载资源界面)。
 *
 * 加载流程(绕开作者服务器的 X-Frame-Options / CSP frame-ancestors 与父页面
 * CSP 对内联脚本的拦截):
 *   1) 父页面(带 API token)经后端 /api/resource/proxy 取作者页面 HTML
 *      (后端 https + SSRF 防护 + 禁重定向;服务端 fetch 不受 XFO 限制);
 *   2) iframe 用 src 加载独立宿主文档 /resource-frame.html(不继承父 CSP,
 *      允许作者页面脚本执行,见后端 resource_frame_headers);父页面把抓取的
 *      HTML 通过 postMessage 投递,宿主文档用 DOM 重建(appendChild)触发脚本
 *      执行——srcdoc/blob 都会继承父 CSP、document.write 会丢 module script,
 *      独立文档 + appendChild 是已验证可行的组合;
 *   3) iframe sandbox="allow-scripts" 无 allow-same-origin → opaque origin,
 *      作者页面脚本可运行(界面功能所需),但拿不到父页面 DOM/localStorage/token。
 * 本函数只生成卡片壳(标题栏 + iframe + 说明),投递由调用方 hydrate 完成。
 * seed 用于生成稳定容器 id(同一消息重渲染复用,避免 iframe 重复创建)。
 */
/**
 * 资源/面板 iframe nonce 稳定派生:同一 (url + seed) 每次渲染得到同一 nonce。
 * 早期用 Date.now+Math.random 生成,消息 computed 每次重算都会产出不同的
 * iframe src → v-html 变化 → iframe 被重建,资源页(吸血鬼卡 1.25MB)反复重新
 * 下载、下载进度全部丢失。稳定 nonce 使重渲染产出相同 HTML,v-html 不变则不
 * 触 DOM,iframe 得以存活;nonce 同时是 ready/boot 双向认证令牌。
 * (非安全随机:认证强度依赖父页面隔离,而非不可猜测性。)
 */
export function stableFrameNonce(input: string): string {
  // FNV-1a 64bit(拆两个 32bit 累加,避免 BigInt 依赖)
  let h1 = 0x811c9dc5;
  let h2 = 0x01000193;
  for (let i = 0; i < input.length; i++) {
    const c = input.charCodeAt(i);
    h1 = Math.imul(h1 ^ (c & 0xff), 0x01000193);
    h2 = Math.imul(h2 ^ (c >>> 8), 0x85ebca6b);
    h1 >>>= 0;
    h2 >>>= 0;
  }
  return `kd${h1.toString(36)}${h2.toString(36)}`;
}

export function buildRemoteResourceHtml(url: string, seed?: string): string {
  const id = seed ? `sv-res-${seed}` : `sv-res-${Date.now().toString(36)}${(scopeSeq++).toString(36)}`;
  const escUrl = escapeHtml(url);
  const urlAttr = encodeURIComponent(url);
  // nonce 按 (url+seed) 稳定派生(见 stableFrameNonce);放 URL fragment(不随 HTTP 请求发送)
  const nonce = stableFrameNonce(`${url}${seed ?? ''}`);
  return (
    `<div class="sv-resource-card" id="${escapeHtml(id)}" data-kd-resource="1" data-kd-resource-url="${escapeHtml(urlAttr)}" data-kd-resource-nonce="${escapeHtml(nonce)}">` +
    `<div class="sv-resource-card-head">` +
    `<span class="sv-resource-card-title">角色卡资源界面</span>` +
    `<span class="sv-resource-card-side">` +
    // 宽屏切换:作者页(如吸血鬼卡)的游戏界面为全屏设计,沙箱 iframe 无法把
    // 撑满样式注入宿主文档(见 resource_frame_template 的 parent shim),由宿主
    // 侧把整卡 fixed 撑满视口来补足;点击委托在 ChatWindow(scrollArea 全局委托)。
    `<button type="button" class="sv-resource-card-wide" data-kd-resource-wide="1">宽屏</button>` +
    `<a class="sv-resource-card-open" href="${escUrl}" target="_blank" rel="noopener noreferrer">在新窗口打开</a>` +
    `</span>` +
    `</div>` +
    `<iframe class="sv-resource-card-frame" data-kd-resource-frame="1" sandbox="allow-scripts allow-popups allow-forms allow-modals" ` +
    `referrerpolicy="no-referrer" src="/resource-frame.html#${escapeHtml(nonce)}" title="角色卡资源界面"></iframe>` +
    `<div class="sv-resource-card-note">资源页面由角色卡作者提供,已隔离加载;若未显示,请使用上方链接在新窗口打开。</div>` +
    `</div>`
  );
}
