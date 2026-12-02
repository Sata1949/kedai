// cssSanitize.ts — CSS 声明级清洗与容器作用域化(从 render.ts 抽出,供静态渲染管道
// 与沙箱运行期 <style> 通道共用;sandbox/sanitize.ts 的 sanitizeScriptHtmlWithStyles 依赖本模块)
//
// 管线分工:sanitizeScopedCss 做声明级清洗(剥 expression()/@import/危险 url),
// scopeCss 做作用域化(选择器加 [data-kd-scope] 祖先前缀、keyframes 重命名),
// applyKeyframeRename 把 keyframes 映射回写到引用处(animation/animation-name)。

/**
 * 样式清洗(renderHtml 逐卡信任模型下的保真版)。
 *
 * renderHtml 是用户逐卡主动开启的渲染开关(与 JS 授权同属信任模型),角色卡界面
 * (悬浮球/弹窗/全屏遮罩/状态栏定位)依赖 position/z-index/url() 等声明,过度清洗
 * 会让卡片「只有文字没有界面」(wuwa 卡 bug)。放行:position/z-index/inset/四向
 * 偏移/pointer-events/cursor/content、vw/vh 视口单位、https 与 data:image 的 url()。
 * 仍禁:behavior/binding(IE 脚本绑定)、expression()、@import、javascript:,
 * 以及非白名单的 url()(http 混合内容、data: 文档、file: 本地读取)。
 */
/** F-P0-3:循环剥离 `</style` 闭合序列(杜绝 `</st</styleyle>` 单次替换重构逃逸) */
export function stripStyleCloseTags(input: string): string {
  let out = input;
  while (/<\/\s*style/i.test(out)) {
    out = out.replace(/<\/\s*style/gi, '');
  }
  return out;
}

/** F-P0-3:解码 CSS 反斜杠/十六进制转义,仅用于安全检测视图(不篡改合法原声明如 content:"\2022") */
function decodeCssEscapes(input: string): string {
  if (!input.includes('\\')) return input;
  return input.replace(/\\([0-9a-fA-F]{1,6})[\t\r\n\f ]?|\\([^\r\n\f])/g, (_m, hex?: string, ch?: string) => {
    if (hex) {
      const code = Number.parseInt(hex, 16);
      if (code === 0 || code > 0x10ffff) return '\uFFFD';
      try {
        return String.fromCodePoint(code);
      } catch {
        return '\uFFFD';
      }
    }
    return ch ?? '';
  });
}

export function sanitizeScopedCss(css: string): string {
  const cleanBlocks = (input: string, keyframe = false): string => splitCssBlocks(input)
    .map(({ head, inner, isAt }) => {
      const name = head.trim();
      const decodedHead = decodeCssEscapes(name);
      if (isAt) {
        if (/^@(?:-webkit-)?keyframes\s+[\w-]+$/i.test(name)) {
          const body = cleanBlocks(inner, true);
          return body ? `${name}{${body}}` : '';
        }
        const badAt = /url\s*\(|src\s*\(|expression\s*\(|@import|javascript:|<|<!--|;/i;
        if (/^@(?:media|supports|container)\b/i.test(name) && !badAt.test(name) && !badAt.test(decodedHead)) {
          const body = cleanBlocks(inner, false);
          return body ? `${name} { ${body} }` : '';
        }
        return '';
      }
      // F-P0-3:普通选择器禁止含 `<`(保留 `>` 子代组合器),防止选择器段提前闭合 `<style>`
      if (name.includes('<') || decodedHead.includes('<')) return '';
      const body = sanitizeCssDeclarations(inner);
      if (!body) return '';
      if (keyframe && !/^(?:from|to|(?:\d{1,3}(?:\.\d+)?)%)(?:\s*,\s*(?:from|to|(?:\d{1,3}(?:\.\d+)?)%))*$/i.test(name)) return '';
      return `${name} { ${body} }`;
    })
    .filter(Boolean)
    .join('\n');

  // 注释必须先剥:注释内若含 {} 会破坏 splitCssBlocks 的顶层块切分;返回前再循环兜底清除 </style
  return stripStyleCloseTags(cleanBlocks(stripCssComments(stripStyleCloseTags(css))));
}

/**
 * 剥离 CSS 注释(引号感知)。作者卡常把说明写在声明之间:
 *   `background-color: #fce8e6;\n/* 信纸质感 *\/\nbackground-image: radial-gradient(…)`
 * 注释文本会被并入下一条声明的属性名,导致该声明整条被清洗丢弃(赛马娘卡纸纹背景
 * 与 .select-item 的 gap 就是这样丢的)。这里把注释替换为一个空格再走声明切分。
 *
 * 引号内的 `/*` 不清:url("https://a/*.png") 这类合法值不能被误伤;反斜杠转义按
 * CSS 语义跳过下一个字符,避免 `content: "\\"` 这类写法提前结束引号态。
 */
export function stripCssComments(css: string): string {
  if (!css.includes('/*')) return css;
  let out = '';
  let quote: string | null = null;
  for (let i = 0; i < css.length; i++) {
    const ch = css[i];
    if (quote) {
      out += ch;
      if (ch === '\\') {
        if (i + 1 < css.length) out += css[++i];
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      out += ch;
      continue;
    }
    if (ch === '/' && css[i + 1] === '*') {
      const end = css.indexOf('*/', i + 2);
      // 未闭合注释:按 CSS 容错语义吞到末尾
      i = end === -1 ? css.length : end + 1;
      out += ' ';
      continue;
    }
    out += ch;
  }
  return out;
}

/** 读取从 index 起(位于开引号)的转义感知字符串,返回 [内容, 闭引号后索引] 或 null */
function readCssQuoted(s: string, start: number): [string, number] | null {
  const quote = s[start];
  let i = start + 1;
  let buf = '';
  while (i < s.length) {
    const c = s[i];
    if (c === '\\' && i + 1 < s.length) {
      buf += s[i + 1];
      i += 2;
    } else if (c === quote) {
      return [buf, i + 1];
    } else {
      buf += c;
      i++;
    }
  }
  return null;
}

/** 提取声明值中全部 url(...) / src(...) 参数(引号感知 + fail-closed:未闭合引号或闭合后杂项返回 null) */
function extractCssUrls(value: string): string[] | null {
  const urls: string[] = [];
  const re = /(?:^|[\s,:;(])(?:url|src)\s*\(/gi;
  let m: RegExpExecArray | null;
  while ((m = re.exec(value)) !== null) {
    let i = m.index + m[0].length;
    while (i < value.length && /\s/.test(value[i])) i++;
    if (i >= value.length) return null;
    const ch = value[i];
    if (ch === '"' || ch === "'") {
      const parsed = readCssQuoted(value, i);
      if (!parsed) return null;
      let j = parsed[1];
      while (j < value.length && /\s/.test(value[j])) j++;
      if (j >= value.length || value[j] !== ')') return null;
      urls.push(parsed[0]);
    } else {
      const end = value.indexOf(')', i);
      if (end === -1) return null;
      const raw = value.slice(i, end).trim();
      if (!raw || /["'\s(]/.test(raw)) return null;
      urls.push(raw);
    }
  }
  return urls;
}

/** 引号+反斜杠转义感知地提取字符串字面量(F-P0-3:未闭合返回 null) */
function extractQuotedStrings(input: string): string[] | null {
  const out: string[] = [];
  for (let i = 0; i < input.length; i++) {
    if (input[i] !== '"' && input[i] !== "'") continue;
    const parsed = readCssQuoted(input, i);
    if (!parsed) return null;
    out.push(parsed[0]);
    i = parsed[1] - 1;
  }
  return out;
}

/** url()/src()/image-set() 逐条白名单(原文与 CSS 转义解码视图双检):仅 https、data:image 与 #id */
export function cssUrlsSafe(value: string): boolean {
  const views = value.includes('\\') ? [value, decodeCssEscapes(value)] : [value];
  for (const view of views) {
    const urls = extractCssUrls(view);
    if (urls === null) return false;
    for (const u of urls) {
      if (!cssUrlAllowed(u) || !cssUrlAllowed(decodeCssEscapes(u))) return false;
    }
    for (const arg of imageSetArgs(view)) {
      const quoted = extractQuotedStrings(arg);
      if (quoted === null) return false;
      for (const q of quoted) {
        if (!cssUrlAllowed(q) || !cssUrlAllowed(decodeCssEscapes(q))) return false;
      }
    }
  }
  return true;
}

/** 单条 URL 白名单:仅 https、data:image 与同文档片段 #id(供 filter:url(#...) / clip-path 用)。 */
function cssUrlAllowed(raw: string): boolean {
  const u = raw.trim();
  return /^https:\/\//i.test(u) || /^data:image\//i.test(u) || /^#[\w-]+$/.test(u);
}

/** 取所有 `image-set(…)` / `-webkit-image-set(…)` 的括号内文本(引号+转义感知的括号配平)。 */
function imageSetArgs(value: string): string[] {
  const args: string[] = [];
  const re = /(?:-webkit-)?image-set\s*\(/gi;
  let m: RegExpExecArray | null;
  while ((m = re.exec(value)) !== null) {
    let depth = 1;
    let i = m.index + m[0].length;
    let quote: string | null = null;
    const start = i;
    for (; i < value.length && depth > 0; i++) {
      const ch = value[i];
      if (quote) {
        if (ch === '\\') i++;
        else if (ch === quote) quote = null;
      } else if (ch === '"' || ch === "'") quote = ch;
      else if (ch === '(') depth++;
      else if (ch === ')') depth--;
    }
    args.push(value.slice(start, depth === 0 ? i - 1 : i));
  }
  return args;
}

/**
 * CSS 声明清洗(规则体与 style 属性共用):
 * 先剥注释,再对原文+转义解码视图双检 behavior/binding、expression()/@import/javascript:/</style 与 URL 白名单;
 * 属性名限小写字母/连字符或 -- 自定义属性。
 */
export function sanitizeCssDeclarations(input: string): string {
  const deniedProperties = new Set(['behavior', 'binding', '-moz-binding']);
  const unsafeValue = /expression\s*\(|@import|javascript:|<\/\s*style/i;
  return splitCssDeclarations(stripCssComments(input))
    .map((declaration) => {
      const colon = declaration.indexOf(':');
      if (colon <= 0) return '';
      const rawProp = declaration.slice(0, colon).trim();
      const property = rawProp.startsWith('--') ? rawProp : rawProp.toLowerCase();
      const value = declaration.slice(colon + 1).trim();
      if (!/^--[\w-]+$|^[a-z-]+$/.test(property)) return '';
      const decodedVal = decodeCssEscapes(value);
      if (deniedProperties.has(property) || unsafeValue.test(value) || unsafeValue.test(decodedVal)) return '';
      if (!cssUrlsSafe(value)) return '';
      return `${property}: ${value}`;
    })
    .filter(Boolean)
    .join('; ');
}

/** style 属性清洗(声明级,与规则体同一管线;供 sanitizeVisibleHtml 的 transformTags 用) */
export function sanitizeStyleAttribute(style: string): string {
  return sanitizeCssDeclarations(style);
}

function splitCssDeclarations(input: string): string[] {
  const declarations: string[] = [];
  let start = 0;
  let quote: string | null = null;
  let parentheses = 0;
  for (let index = 0; index <= input.length; index++) {
    const char = input[index];
    if (quote) {
      if (char === '\\') index++;
      else if (char === quote) quote = null;
    } else if (char === '"' || char === "'") quote = char;
    else if (char === '(') parentheses++;
    else if (char === ')') parentheses = Math.max(0, parentheses - 1);
    else if ((char === ';' || index === input.length) && parentheses === 0) {
      declarations.push(input.slice(start, index).trim());
      start = index + 1;
    }
  }
  return declarations;
}

/**
 * 单条选择器作用域化。作者 CSS 按整文档思维常以前导 :root/html/body 为根(如
 * `:root { --accent: ... }`、`body.theme-blue .tide-card`,wuwa 状态栏 35 处)——
 * 作用域容器就是「文档根」:前导 :root/html/body 重写为容器自身,紧邻其后的
 * 类/伪类/属性选择器落到容器上(与沙箱 $('body') → 容器的特判对称)。
 */
function scopeSelector(s: string, attr: string): string {
  if (!s || s.startsWith(attr)) return s;
  const m = /^(?::root|html(?![\w-])(?:\s+body(?![\w-]))?|body(?![\w-]))((?:[.:#][\w-]+(?:\([^)]*\))?|\[[^\]]*\])*)([\s\S]*)$/.exec(s);
  if (m) return `${attr}${m[1] ?? ''}${m[2] ?? ''}`;
  return `${attr} ${s}`;
}

/** 按顶层逗号拆分选择器列表(括号/方括号/引号内的逗号不切分,保真 :is(.a, .b) 等伪类) */
function splitSelectorList(sel: string): string[] {
  const parts: string[] = [];
  let start = 0;
  let paren = 0;
  let bracket = 0;
  let quote: string | null = null;
  for (let i = 0; i <= sel.length; i++) {
    const ch = sel[i];
    if (quote) {
      if (ch === '\\') i++;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") quote = ch;
    else if (ch === '(') paren++;
    else if (ch === ')') paren = Math.max(0, paren - 1);
    else if (ch === '[') bracket++;
    else if (ch === ']') bracket = Math.max(0, bracket - 1);
    else if ((ch === ',' || i === sel.length) && paren === 0 && bracket === 0) {
      const part = sel.slice(start, i).trim();
      if (part) parts.push(part);
      start = i + 1;
    }
  }
  return parts;
}

/**
 * 越界守卫(FE-7):前缀拼接后,`~`(后继兄弟)/ `+`(相邻兄弟)/ `||`(列)组合器
 * 的效果落在**容器的兄弟节点**上——即作用域之外(`[attr] ~ .x` 的匹配集不属于
 * `[attr]` 子树),配合放行的 position:fixed / z-index 可做界面遮挡与点击劫持
 * (例:盖住「停止生成」按钮)。这类选择器一律拒绝。
 *
 * `>`(子)不越界:`[attr] > .x` 仍是容器自身的子元素,原样保留。
 * 注意 `body ~ .x` 这类形态经 scopeSelector 的 body 重写后同样会变成
 * `[attr] ~ .x`,故本守卫检查的是**重写后**的文本,而非原始选择器。
 */
function escapesScope(scoped: string, attr: string): boolean {
  const rest = scoped.startsWith(attr) ? scoped.slice(attr.length) : scoped;
  return /^\s*(?:[~+]|\|\|)/.test(rest);
}

/**
 * CSS 作用域化:每条规则加祖先前缀 `[data-kd-scope="scopeId"]`。
 * - 普通规则:选择器加前缀(已是前缀则跳过;前导 body/html 重写为容器,见 scopeSelector)
 * - @media/@supports:内部规则递归加前缀
 * - @keyframes:名字重命名(前缀 + 原哈希),并记录映射供引用替换
 * - @font-face/@import 等:原样保留
 */
export function scopeCss(css: string, scopeId: string): { css: string; keyframes: Map<string, string> } {
  const attr = `[data-kd-scope="${scopeId}"]`;
  const kfMap = new Map<string, string>();
  const out: string[] = [];

  // 按顶层块切分:selector{...} / @rule{...} / 顶层声明
  const blocks = splitCssBlocks(css);
  for (const block of blocks) {
    const { head, inner, isAt } = block;
    if (isAt) {
      const name = head.trim();
      if (/^@(media|supports|container|layer)\b/i.test(name)) {
        const sub = scopeCss(inner, scopeId);
        sub.keyframes.forEach((v, k) => kfMap.set(k, v));
        out.push(`${name}{${sub.css}}`);
      } else if (/^@(?:-webkit-)?keyframes\b/i.test(name)) {
        // 重命名 keyframes 名字(兼顾 @-webkit-keyframes)
        const prefix = /^@-webkit-keyframes\b/i.test(name) ? '@-webkit-keyframes' : '@keyframes';
        const orig = name.replace(/^@(?:-webkit-)?keyframes\s+/i, '').trim();
        const renamed = `kd-${scopeId}-${orig}`;
        kfMap.set(orig, renamed);
        out.push(`${prefix} ${renamed}{${inner}}`);
      } else {
        // @font-face / @import / @page / @charset 等原样
        out.push(inner ? `${name}{${inner}}` : name);
      }
    } else {
      const sel = head.trim();
      if (!sel) continue;
      const scopedSel = splitSelectorList(sel)
        .map((s) => scopeSelector(s, attr))
        // FE-7:越界守卫(见 escapesScope)。全被剔除则整条规则丢弃。
        .filter((s) => !escapesScope(s, attr))
        .join(', ');
      if (!scopedSel) continue;
      out.push(`${scopedSel} {${inner}}`);
    }
  }
  return { css: out.join('\n'), keyframes: kfMap };
}

/** 应用 keyframes 重命名到 CSS 文本(animation/animation-name 中的名字)。
 *  负向断言排除已带前缀的 keyframes 定义名,避免双重前缀。 */
export function applyKeyframeRename(css: string, map: Map<string, string>): string {
  if (map.size === 0) return css;
  let s = css;
  for (const [orig, renamed] of map) {
    const re = new RegExp(`(?<![\\w-])${escapeRegex(orig)}(?![\\w-])`, 'g');
    s = s.replace(re, renamed);
  }
  return s;
}

function escapeRegex(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** 切分 CSS 为顶层块:[{head, inner, isAt}] */
function splitCssBlocks(css: string): Array<{ head: string; inner: string; isAt: boolean }> {
  const blocks: Array<{ head: string; inner: string; isAt: boolean }> = [];
  let i = 0;
  const n = css.length;
  while (i < n) {
    // 跳过注释与空白
    if (css.startsWith('/*', i)) {
      const end = css.indexOf('*/', i + 2);
      i = end < 0 ? n : end + 2;
      continue;
    }
    if (/\s/.test(css[i])) {
      i++;
      continue;
    }
    // 收集 head(直到 '{' 或 ';',跳过引号内的分号)
    const headStart = i;
    let j = i;
    let headQuote: string | null = null;
    while (j < n) {
      const ch = css[j];
      if (headQuote) {
        if (ch === '\\') { j += 2; continue; }
        if (ch === headQuote) headQuote = null;
      } else if (ch === '"' || ch === "'") {
        headQuote = ch;
      } else if (ch === '{' || ch === ';') {
        break;
      }
      j++;
    }
    if (j >= n) break;
    if (css[j] === ';') {
      // 顶层声明(如 @import 分号结尾)或空规则,原样保留
      blocks.push({ head: css.slice(headStart, j + 1), inner: '', isAt: css[headStart] === '@' });
      i = j + 1;
      continue;
    }
    // 有 '{':扫描匹配的 '}'(注意字符串与反斜杠转义)
    let depth = 1;
    let k = j + 1;
    let quote: string | null = null;
    while (k < n && depth > 0) {
      const ch = css[k];
      if (quote) {
        if (ch === '\\') { k += 2; continue; }
        if (ch === quote) quote = null;
      } else if (ch === '"' || ch === "'") {
        quote = ch;
      } else if (ch === '{') {
        depth++;
      } else if (ch === '}') {
        depth--;
      }
      k++;
    }
    blocks.push({
      head: css.slice(headStart, j),
      inner: css.slice(j + 1, depth === 0 ? k - 1 : k),
      isAt: css[headStart] === '@',
    });
    i = depth === 0 ? k : k + 1;
  }
  return blocks;
}
