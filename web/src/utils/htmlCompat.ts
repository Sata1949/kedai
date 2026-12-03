// htmlCompat.ts — L1 纯文本/HTML 兼容工具(ESM 剥离 + display:none 隐藏块剔除)
// 供 render.ts(L1) 与 sandbox/boot-script.ts(L3) 共享,无外部依赖。

/**
 * 剥离经典沙箱不支持的 ESM 语法(import / export),保留绑定与可执行语句:
 * - 字符串/模板字符串/注释内文本原样不动;
 * - 顶层 `import ...` 语句整条剥除;动态 `import(...)` 降级为 `Promise.resolve({})`;
 * - `export const/let/var/function/async function/class` 仅去 `export `;
 * - `export default function Name / class Name` 去 `export default `;
 * - 其余 `export default <expr>` 改写为 `globalThis.__kdDefaultExport = <expr>`;
 * - `export { ... }` / `export * from '...'` 整条剥除。
 */
export function stripEsmSyntax(code: string): string {
  const n = code.length;
  let out = '';
  let i = 0;
  let braceDepth = 0;
  let atStmtStart = true;

  const isIdentChar = (c: string | undefined): boolean => !!c && /[A-Za-z0-9_$]/.test(c);
  const skipWsAndComments = (pos: number): number => {
    let p = pos;
    while (p < n) {
      if (/\s/.test(code[p])) { p++; continue; }
      if (code[p] === '/' && code[p + 1] === '/') {
        p += 2;
        while (p < n && code[p] !== '\n') p++;
        continue;
      }
      if (code[p] === '/' && code[p + 1] === '*') {
        const end = code.indexOf('*/', p + 2);
        p = end === -1 ? n : end + 2;
        continue;
      }
      break;
    }
    return p;
  };
  const skipString = (pos: number): number => {
    const q = code[pos];
    let p = pos + 1;
    while (p < n) {
      if (code[p] === '\\') { p += 2; continue; }
      if (code[p] === q) return p + 1;
      p++;
    }
    return n;
  };
  const consumeStaticImport = (pos: number): number | null => {
    let p = skipWsAndComments(pos + 6);
    if (p >= n) return null;
    if (code[p] === '"' || code[p] === "'") {
      p = skipString(p);
      p = skipWsAndComments(p);
      if (code[p] === ';') p++;
      return p;
    }
    let depth = 0;
    while (p < n) {
      const ch = code[p];
      if (ch === '"' || ch === "'") { p = skipString(p); continue; }
      if (ch === '/' && code[p + 1] === '/') {
        p += 2;
        while (p < n && code[p] !== '\n') p++;
        continue;
      }
      if (ch === '/' && code[p + 1] === '*') {
        const end = code.indexOf('*/', p + 2);
        p = end === -1 ? n : end + 2;
        continue;
      }
      if (ch === '{') { depth++; p++; continue; }
      if (ch === '}') { depth = Math.max(0, depth - 1); p++; continue; }
      if (depth === 0 && code.startsWith('from', p) && !isIdentChar(code[p - 1]) && !isIdentChar(code[p + 4])) {
        const q = skipWsAndComments(p + 4);
        if (code[q] === '"' || code[q] === "'") {
          let end = skipString(q);
          const after = skipWsAndComments(end);
          if (code[after] === ';') end = after + 1;
          return end;
        }
      }
      if (depth === 0 && ch === ';') return null;
      p++;
    }
    return null;
  };

  while (i < n) {
    const ch = code[i];
    if (ch === '"' || ch === "'" || ch === '`') {
      const end = skipString(i);
      out += code.slice(i, end);
      i = end;
      atStmtStart = false;
      continue;
    }
    if (ch === '/' && code[i + 1] === '/') {
      let end = i + 2;
      while (end < n && code[end] !== '\n') end++;
      out += code.slice(i, end);
      i = end;
      continue;
    }
    if (ch === '/' && code[i + 1] === '*') {
      const idx = code.indexOf('*/', i + 2);
      const end = idx === -1 ? n : idx + 2;
      out += code.slice(i, end);
      i = end;
      continue;
    }
    if (/\s/.test(ch)) {
      out += ch;
      if (ch === '\n' && braceDepth === 0) atStmtStart = true;
      i++;
      continue;
    }
    if (ch === '{') { braceDepth++; out += ch; i++; atStmtStart = false; continue; }
    if (ch === '}') { braceDepth = Math.max(0, braceDepth - 1); out += ch; i++; atStmtStart = braceDepth === 0; continue; }
    if (ch === ';') { out += ch; i++; atStmtStart = braceDepth === 0; continue; }

    if (code.startsWith('import', i) && !isIdentChar(code[i - 1]) && !isIdentChar(code[i + 6])) {
      const after = skipWsAndComments(i + 6);
      if (code[after] === '.') {
        const metaStart = skipWsAndComments(after + 1);
        if (code.startsWith('meta', metaStart) && !isIdentChar(code[metaStart + 4])) {
          out += '({url:""})';
          i = metaStart + 4;
          atStmtStart = false;
          continue;
        }
      }
      if (code[after] === '(') {
        let p = after + 1;
        let depth = 1;
        while (p < n && depth > 0) {
          if (code[p] === '"' || code[p] === "'" || code[p] === '`') { p = skipString(p); continue; }
          if (code[p] === '(') depth++;
          else if (code[p] === ')') depth--;
          p++;
        }
        if (atStmtStart && braceDepth === 0) {
          const tail = skipWsAndComments(p);
          i = code[tail] === ';' ? tail + 1 : p;
        } else {
          out += 'Promise.resolve({})';
          i = p;
          atStmtStart = false;
        }
        continue;
      }
      if (braceDepth === 0 && atStmtStart) {
        const end = consumeStaticImport(i);
        if (end !== null) {
          i = end;
          atStmtStart = true;
          continue;
        }
      }
    }

    if (
      braceDepth === 0 &&
      atStmtStart &&
      code.startsWith('export', i) &&
      !isIdentChar(code[i - 1]) &&
      !isIdentChar(code[i + 6])
    ) {
      const after = skipWsAndComments(i + 6);
      const rest = code.slice(after);
      if (/^default(?![A-Za-z0-9_$])/.test(rest)) {
        const nextPos = skipWsAndComments(after + 7);
        const nextRest = code.slice(nextPos);
        if (/^(?:(?:async\s+)?function|class)\s+[A-Za-z_$]/.test(nextRest)) {
          i = nextPos;
          atStmtStart = false;
          continue;
        }
        out += 'globalThis.__kdDefaultExport = ';
        i = nextPos;
        atStmtStart = false;
        continue;
      }
      if (/^(?:const|let|var|class|(?:async\s+)?function)(?![A-Za-z0-9_$])/.test(rest)) {
        i = after;
        atStmtStart = false;
        continue;
      }
      if (code[after] === '{' || code[after] === '*') {
        let p = after;
        if (code[p] === '{') {
          let d = 1;
          p++;
          while (p < n && d > 0) {
            if (code[p] === '"' || code[p] === "'") { p = skipString(p); continue; }
            if (code[p] === '{') d++;
            else if (code[p] === '}') d--;
            p++;
          }
        } else {
          p++;
        }
        let q = skipWsAndComments(p);
        if (code.startsWith('as', q) && !isIdentChar(code[q + 2])) {
          q = skipWsAndComments(q + 2);
          while (q < n && isIdentChar(code[q])) q++;
          q = skipWsAndComments(q);
        }
        if (code.startsWith('from', q) && !isIdentChar(code[q + 4])) {
          const strStart = skipWsAndComments(q + 4);
          if (code[strStart] === '"' || code[strStart] === "'") {
            q = skipWsAndComments(skipString(strStart));
          }
        }
        i = code[q] === ';' ? q + 1 : q;
        atStmtStart = true;
        continue;
      }
    }

    if (isIdentChar(ch)) {
      let end = i + 1;
      while (end < n && isIdentChar(code[end])) end++;
      out += code.slice(i, end);
      i = end;
      atStmtStart = false;
      continue;
    }

    out += ch;
    i++;
    atStmtStart = false;
  }
  return out;
}

const VOID_HTML_TAGS = new Set([
  'area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr',
]);

/** 剥除内联 style 显式声明 display:none 的整棵元素(防 AI 指导块在剥 style 后泄露可见) */
export function stripDisplayNoneElements(html: string): string {
  if (!/display\s*:\s*none/i.test(html)) return html;
  const tagRe = /<(\/?)([a-zA-Z][a-zA-Z0-9-]*)((?:"[^"]*"|'[^']*'|[^>"'])*)(\/?)>/g;
  let out = '';
  let last = 0;
  let skipTag: string | null = null;
  let skipDepth = 0;
  let m: RegExpExecArray | null;
  while ((m = tagRe.exec(html)) !== null) {
    const isClose = m[1] === '/';
    const tag = m[2].toLowerCase();
    const attrs = m[3] ?? '';
    const selfClose = m[4] === '/' || VOID_HTML_TAGS.has(tag);
    if (skipTag) {
      if (tag === skipTag) {
        if (isClose) {
          skipDepth--;
          if (skipDepth <= 0) {
            skipTag = null;
            last = m.index + m[0].length;
          }
        } else if (!selfClose) {
          skipDepth++;
        }
      }
      continue;
    }
    if (!isClose) {
      const styleM = /\bstyle\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(attrs);
      const styleVal = styleM ? (styleM[1] ?? styleM[2] ?? styleM[3] ?? '') : '';
      if (styleVal && /(?:^|;)\s*display\s*:\s*none(?:\s*!important)?\s*(?:;|$)/i.test(styleVal)) {
        out += html.slice(last, m.index);
        if (selfClose) {
          last = m.index + m[0].length;
        } else {
          skipTag = tag;
          skipDepth = 1;
        }
      }
    }
  }
  if (!skipTag) out += html.slice(last);
  return out;
}

/** 常用 FontAwesome 图标离线字形兜底表(C9:避免剥离外链 CDN CSS 后状态栏图标全变方框/空白) */
const FA_FALLBACK_GLYPHS: Record<string, string> = {
  heart: '♥',
  star: '★',
  user: '👤',
  users: '👥',
  'user-group': '👥',
  cog: '⚙',
  gear: '⚙',
  gears: '⚙',
  sliders: '☰',
  bars: '☰',
  times: '✕',
  xmark: '✕',
  check: '✓',
  'check-circle': '✓',
  plus: '+',
  minus: '−',
  'chevron-down': '▾',
  'chevron-up': '▴',
  'chevron-right': '▸',
  'chevron-left': '◂',
  'angle-down': '▾',
  'angle-up': '▴',
  'arrow-left': '←',
  'arrow-right': '→',
  home: '⌂',
  house: '⌂',
  book: '📖',
  'book-open': '📖',
  scroll: '📜',
  bag: '🎒',
  'shopping-bag': '🎒',
  briefcase: '💼',
  backpack: '🎒',
  box: '📦',
  boxes: '📦',
  coins: '🪙',
  gem: '💎',
  crown: '👑',
  trophy: '🏆',
  shield: '🛡',
  'shield-halved': '🛡',
  sword: '⚔',
  khanda: '⚔',
  bolt: '⚡',
  fire: '🔥',
  flame: '🔥',
  clock: '🕒',
  calendar: '📅',
  'calendar-days': '📅',
  'map-marker-alt': '📍',
  'location-dot': '📍',
  compass: '🧭',
  globe: '🌐',
  envelope: '✉',
  comment: '💬',
  comments: '💬',
  bell: '🔔',
  music: '♪',
  'volume-up': '🔊',
  'volume-high': '🔊',
  'volume-mute': '🔇',
  play: '▶',
  pause: '⏸',
  lock: '🔒',
  unlock: '🔓',
  key: '🔑',
  eye: '👁',
  'eye-slash': '🙈',
  search: '🔍',
  'magnifying-glass': '🔍',
  'sync-alt': '↻',
  rotate: '↻',
  redo: '↻',
  trash: '🗑',
  'trash-alt': '🗑',
  edit: '✎',
  pen: '✎',
  info: 'ℹ',
  'info-circle': 'ℹ',
  'circle-info': 'ℹ',
  exclamation: '!',
  'exclamation-triangle': '⚠',
  'triangle-exclamation': '⚠',
  question: '?',
  anchor: '⚓',
  ship: '⚓',
  plane: '✈',
  gift: '🎁',
  gamepad: '🎮',
  magic: '✦',
  sparkles: '✦',
  moon: '☾',
  sun: '☀',
  cloud: '☁',
  battery: '🔋',
  signal: '📶',
  wifi: '📶',
  mobile: '📱',
  'mobile-alt': '📱',
  phone: '📞',
  list: '☰',
  'list-check': '☑',
  tasks: '☑',
  clipboard: '📋',
  'chart-bar': '📊',
  'chart-line': '📈',
  tag: '🏷',
  tags: '🏷',
  image: '🖼',
  images: '🖼',
  camera: '📷',
};

const FA_PREFIX_CLASSES = new Set(['fa', 'fas', 'far', 'fab', 'fal', 'fat', 'fad', 'fa-solid', 'fa-regular', 'fa-brands', 'fa-light', 'fa-thin', 'fa-duotone']);

/**
 * 为空内容的 FontAwesome `<i class="fas fa-heart"></i>` / `<span>` 注入离线可读字形兜底。
 * 仅作用于内部完全空白的元素,绝不覆盖作者已手写的文字或嵌套 SVG。
 */
export function injectFontAwesomeFallbackIcons(html: string): string {
  if (!/\bfa[srbldt]?[\s-]/i.test(html)) return html;
  return html.replace(
    /<(i|span)(\s[^>]*\bclass\s*=\s*(?:"([^"]*)"|'([^']*)')[^>]*)>\s*<\/\1>/gi,
    (full, tag: string, attrs: string, dq: string | undefined, sq: string | undefined) => {
      const clsStr = dq ?? sq ?? '';
      const classes = clsStr.split(/\s+/).filter(Boolean);
      const hasFaBase = classes.some((c) => FA_PREFIX_CLASSES.has(c.toLowerCase()));
      if (!hasFaBase) return full;
      let glyph: string | undefined;
      for (const c of classes) {
        const lower = c.toLowerCase();
        if (!lower.startsWith('fa-') || FA_PREFIX_CLASSES.has(lower)) continue;
        const name = lower.slice(3);
        if (FA_FALLBACK_GLYPHS[name]) {
          glyph = FA_FALLBACK_GLYPHS[name];
          break;
        }
      }
      if (!glyph) glyph = '•';
      return `<${tag}${attrs} data-kd-fa-fallback="1">${glyph}</${tag}>`;
    },
  );
}

/**
 * C10: 友好转换社区卡常见的无语言标记/YAML 场景围栏（如「爱托邦」8 条开场白）:
 *   ```
 *       事件: "在家中醒来"
 *       地点: "爱情公寓"
 *       开场: "阳光透过窗帘..."
 *   ```
 * 仅在围栏无语言或为 yaml/yml、所有非空行均为短键冒号键值、至少 2 条且不含典型代码符号时转换，
 * 避免误伤真实代码片段。
 */
export function formatFencedYamlCards(text: string): string {
  if (!text || !text.includes('```')) return text;
  const fenceRe = /^```([a-zA-Z0-9_-]*)[ \t]*\r?\n([\s\S]*?)^```[ \t]*$/gm;
  return text.replace(fenceRe, (full, langRaw: string, body: string) => {
    const lang = (langRaw ?? '').trim().toLowerCase();
    if (lang !== '' && lang !== 'yaml' && lang !== 'yml') return full;
    const rawLines = body.split(/\r?\n/).map((l) => l.trim()).filter((l) => l.length > 0);
    if (rawLines.length < 2) return full;
    // 代码特征快速排异
    if (rawLines.some((l) => /[;{}]|=>|\bfunction\b|\bconst\s+\w+\s*=|\bimport\s+/.test(l))) {
      return full;
    }
    const pairs: Array<{ key: string; value: string }> = [];
    for (const line of rawLines) {
      const m = /^([\u4e00-\u9fa5A-Za-z0-9_ -]{1,20})\s*[:：]\s*(.+)$/.exec(line);
      if (!m) return full;
      let val = m[2].trim();
      if (
        (val.startsWith('"') && val.endsWith('"') && val.length >= 2) ||
        (val.startsWith("'") && val.endsWith("'") && val.length >= 2)
      ) {
        val = val.slice(1, -1);
      }
      pairs.push({ key: m[1].trim(), value: val });
    }
    // 至少包含一个含中文键名或长段叙事值(>=20字),进一步避免误伤纯配置块
    const looksLikeStoryCard = pairs.some(
      (p) => /[\u4e00-\u9fa5]/.test(p.key) || p.value.length >= 24,
    );
    if (!looksLikeStoryCard) return full;
    return pairs.map((p) => `**${p.key}**：${p.value}`).join('\n\n');
  });
}
