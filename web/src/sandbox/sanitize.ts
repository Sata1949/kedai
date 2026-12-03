// sanitize.ts — 脚本注入 HTML 的白名单清洗配置(setter/append/游离元素落 DOM 共用)
import sanitizeHtml from 'sanitize-html';
import {
  applyKeyframeRename,
  sanitizeScopedCss,
  sanitizeStyleAttribute,
  scopeCss,
  stripStyleCloseTags,
} from '../cssSanitize';

/** 脚本注入 HTML 的白名单(setter/append 共用):含表格/图片/表单控件(角色卡界面结构所需);
 *  img/a 仅 https 与 data 协议,事件处理器仍剥离(脚本交互走 on() 绑定) */
const SCRIPT_HTML_WHITELIST: sanitizeHtml.IOptions = {
  allowedTags: [
    'span', 'b', 'strong', 'i', 'em', 'small', 'br', 'div', 'p',
    'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'ul', 'ol', 'li', 'dl', 'dt', 'dd',
    'table', 'thead', 'tbody', 'tfoot', 'tr', 'th', 'td',
    'img', 'a', 'button', 'label', 'select', 'option', 'optgroup', 'input', 'textarea',
    'details', 'summary', 'blockquote', 'code', 'pre', 'hr',
  ],
  allowedAttributes: {
    '*': ['class', 'aria-label', 'style', 'id', 'data-*', 'title', 'role'],
    th: ['colspan', 'rowspan', 'scope'],
    td: ['colspan', 'rowspan'],
    img: ['src', 'alt', 'width', 'height'],
    a: ['href', 'target', 'rel'],
    input: ['type', 'name', 'value', 'placeholder', 'checked', 'disabled', 'min', 'max', 'maxlength', 'size'],
    select: ['name', 'multiple', 'disabled', 'size'],
    option: ['value', 'selected', 'disabled'],
    optgroup: ['label', 'disabled'],
    textarea: ['name', 'rows', 'cols', 'placeholder', 'disabled', 'maxlength'],
    label: ['for'],
  },
  allowedSchemes: ['https'],
  allowedSchemesByTag: { img: ['https', 'data'] },
  allowProtocolRelative: false,
  transformTags: {
    '*': (tagName, attribs) => {
      if (typeof attribs.style !== 'string') return { tagName, attribs };
      const clean = sanitizeStyleAttribute(attribs.style);
      const next = { ...attribs };
      if (clean) next.style = clean;
      else delete next.style;
      return { tagName, attribs: next };
    },
    a: (_tagName, attribs) => {
      const next: sanitizeHtml.Attributes = { ...attribs, target: '_blank', rel: 'noopener noreferrer' };
      if (typeof next.style === 'string') {
        const clean = sanitizeStyleAttribute(next.style);
        if (clean) next.style = clean;
        else delete next.style;
      }
      return { tagName: 'a', attribs: next };
    },
  },
};

export function sanitizeScriptHtmlWithStyles(html: string, scopeId: string): string {
  const re = /<style\b[^>]*>([\s\S]*?)<\/style\s*>/gi;
  let out = '';
  let last = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(html)) !== null) {
    if (m.index > last) out += sanitizeHtml(html.slice(last, m.index), SCRIPT_HTML_WHITELIST);
    const scoped = scopeCss(sanitizeScopedCss(m[1]), scopeId);
    const css = stripStyleCloseTags(applyKeyframeRename(scoped.css, scoped.keyframes));
    if (css.trim()) out += `<style>${css}</style>`;
    last = m.index + m[0].length;
  }
  if (last < html.length) out += sanitizeHtml(html.slice(last), SCRIPT_HTML_WHITELIST);
  return out;
}

export { SCRIPT_HTML_WHITELIST };
