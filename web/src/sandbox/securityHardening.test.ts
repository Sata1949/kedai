// @vitest-environment jsdom
// F-P0-1 ~ F-P0-4 角色卡沙箱与渲染安全加固回归单测
import { describe, expect, it, vi } from 'vitest';
import { applyJq } from './dom-rpc';
import { bindGlobalEvents, type DomEventContext } from './draggable';
import { cssUrlsSafe, sanitizeCssDeclarations, sanitizeScopedCss } from '../cssSanitize';
import { renderScopedScripts, renderScriptedHtml } from '../render';
import type { RegexScript } from '../api';

function makeScript(partial: Partial<RegexScript>): RegexScript {
  return {
    id: 'sec',
    script_name: 'sec',
    find_regex: '',
    replace_string: '',
    enabled: true,
    trim_strings: [],
    placement: [],
    markdown_only: true,
    prompt_only: false,
    substitute_regex: 0,
    min_depth: null,
    max_depth: null,
    ...partial,
  };
}

describe('F-P0-1: dom-rpc prop/attr/css 安全边界', () => {
  const noopReg = () => {};

  it('拦截 prop() 写入 innerHTML/outerHTML/onclick,同时保留受控表单属性', () => {
    const container = document.createElement('div');
    container.innerHTML = '<div id="box">safe</div><input id="chk" type="checkbox" />';
    const targets = new Map<number, HTMLElement>();
    let seq = 0;

    applyJq(container, { kind: 'selector', value: '#box' }, 'prop', ['innerHTML', '<img src=x onerror=alert(1)>'], null, 'n', targets, () => ++seq, noopReg);
    expect(container.querySelector('#box')?.innerHTML).toBe('safe');

    applyJq(container, { kind: 'selector', value: '#box' }, 'prop', ['onclick', () => {}], null, 'n', targets, () => ++seq, noopReg);
    expect((container.querySelector('#box') as HTMLElement).onclick).toBeNull();

    applyJq(container, { kind: 'selector', value: '#chk' }, 'prop', ['checked', true], null, 'n', targets, () => ++seq, noopReg);
    expect((container.querySelector('#chk') as HTMLInputElement).checked).toBe(true);
  });

  it('拦截 attr() 写入 on*、data-kd-*、javascript: href 与危险 style,保留合法属性与 data-*', () => {
    const container = document.createElement('div');
    container.innerHTML = '<a id="lnk">go</a><img id="pic" />';
    const targets = new Map<number, HTMLElement>();
    let seq = 0;

    applyJq(container, { kind: 'selector', value: '#lnk' }, 'attr', ['onclick', 'alert(1)'], null, 'n', targets, () => ++seq, noopReg);
    applyJq(container, { kind: 'selector', value: '#lnk' }, 'attr', ['data-kd-onclick', 'alert(1)'], null, 'n', targets, () => ++seq, noopReg);
    applyJq(container, { kind: 'selector', value: '#lnk' }, 'attr', ['href', 'javascript:alert(1)'], null, 'n', targets, () => ++seq, noopReg);
    applyJq(container, { kind: 'selector', value: '#lnk' }, 'attr', ['style', 'background:url(http://evil.example/x.png);color:red'], null, 'n', targets, () => ++seq, noopReg);
    applyJq(container, { kind: 'selector', value: '#lnk' }, 'attr', ['data-tab', 'status'], null, 'n', targets, () => ++seq, noopReg);

    const lnk = container.querySelector('#lnk') as HTMLElement;
    expect(lnk.getAttribute('onclick')).toBeNull();
    expect(lnk.getAttribute('data-kd-onclick')).toBeNull();
    expect(lnk.getAttribute('href')).toBeNull();
    expect(lnk.getAttribute('style')).toBe('color: red');
    expect(lnk.getAttribute('data-tab')).toBe('status');

    // 合法 https href 放行
    applyJq(container, { kind: 'selector', value: '#lnk' }, 'attr', ['href', 'https://example.com'], null, 'n', targets, () => ++seq, noopReg);
    expect(lnk.getAttribute('href')).toBe('https://example.com');
    // 合法 img src 放行,非白名单拦截
    applyJq(container, { kind: 'selector', value: '#pic' }, 'attr', ['src', 'javascript:alert(1)'], null, 'n', targets, () => ++seq, noopReg);
    expect(container.querySelector('#pic')?.getAttribute('src')).toBeNull();
    applyJq(container, { kind: 'selector', value: '#pic' }, 'attr', ['src', 'data:image/png;base64,AAAA'], null, 'n', targets, () => ++seq, noopReg);
    expect(container.querySelector('#pic')?.getAttribute('src')).toBe('data:image/png;base64,AAAA');
  });

  it('css() 过滤危险声明、保留 --* 大小写且允许空串 removeProperty', () => {
    const container = document.createElement('div');
    container.innerHTML = '<div id="box" style="display:none"></div>';
    const targets = new Map<number, HTMLElement>();
    let seq = 0;

    applyJq(container, { kind: 'selector', value: '#box' }, 'css', ['backgroundImage', 'url(http://evil.example/track.gif)'], null, 'n', targets, () => ++seq, noopReg);
    const box = container.querySelector('#box') as HTMLElement;
    expect(box.style.getPropertyValue('background-image')).toBe('');

    applyJq(container, { kind: 'selector', value: '#box' }, 'css', ['--cardBg', '#112233'], null, 'n', targets, () => ++seq, noopReg);
    expect(box.style.getPropertyValue('--cardBg')).toBe('#112233');

    applyJq(container, { kind: 'selector', value: '#box' }, 'css', ['display', ''], null, 'n', targets, () => ++seq, noopReg);
    expect(box.style.getPropertyValue('display')).toBe('');
  });
});

describe('F-P0-2: 全局事件委托严格限定在 ctx.container 内且复用实例 targets', () => {
  it('忽略容器外宿主元素(如 API Key 输入框)的委托事件,仅放行容器内元素', () => {
    const hostRoot = document.createElement('div');
    const outsideInput = document.createElement('input');
    outsideInput.className = 'secret-input';
    outsideInput.value = 'sk-secret-key';
    const container = document.createElement('div');
    const insideBtn = document.createElement('button');
    insideBtn.className = 'card-btn';
    container.appendChild(insideBtn);
    hostRoot.appendChild(outsideInput);
    hostRoot.appendChild(container);
    document.body.appendChild(hostRoot);

    const postMessage = vi.fn();
    const targets = new Map<number, HTMLElement>();
    let seq = 0;
    const cleanups: Array<() => void> = [];
    const targetWin = Object.assign(Object.create(window) as Window, { postMessage });
    const ctx: DomEventContext = {
      hostDocument: document,
      hostWindow: window,
      targetWindow: targetWin,
      nonce: 'sec-nonce',
      container,
      targets,
      nextTargetId: () => ++seq,
      controlsProvider: () => [],
      registerEventListener: (el, evt, fn) => {
        cleanups.push(() => el.removeEventListener(evt, fn));
      },
    };

    bindGlobalEvents({ kind: 'document' }, ['click'], 42, ctx, '.secret-input, .card-btn');
    outsideInput.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    expect(postMessage).not.toHaveBeenCalled();
    expect(targets.size).toBe(0);

    insideBtn.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    expect(postMessage).toHaveBeenCalledTimes(1);
    expect(targets.get(1)).toBe(insideBtn);

    // 卸载清理
    cleanups.forEach((fn) => fn());
    targets.clear();
    hostRoot.remove();
  });
});

describe('F-P0-3: CSS </style> 嵌套重构与转义/异种引号 URL 拦截', () => {
  it('彻底阻止嵌套 </st</styleyle> 重构及选择器内 < 闭合逃逸', () => {
    const nested = sanitizeScopedCss('.a { content: "x"; } </st</styleyle><svg onload=alert(1)>');
    expect(nested.toLowerCase()).not.toContain('</style');

    const selBreak = sanitizeScopedCss('a</style><img src=x onerror=alert(1)> { color: red; }');
    expect(selBreak).toBe('');
  });

  it('拦截反斜杠十六进制转义、src() 与含异种引号/未闭合引号的恶意 URL', () => {
    expect(cssUrlsSafe('url("http://evil.com/a\'b")')).toBe(false);
    expect(cssUrlsSafe('url("\\68 ttp://evil.com/x.png")')).toBe(false);
    expect(cssUrlsSafe('\\75 rl(http://evil.com/x.png)')).toBe(false);
    expect(cssUrlsSafe('src("http://evil.com/x.png")')).toBe(false);
    expect(cssUrlsSafe('url("https://ok.com/a.png" extra)')).toBe(false);
    expect(sanitizeCssDeclarations('width: e\\78 pression(alert(1))')).toBe('');
    // 合法含单引号的 SVG data URL 仍放行
    expect(cssUrlsSafe(`url("data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg'></svg>")`)).toBe(true);
  });
});

describe('F-P0-4: 捕获组两阶段隔离与占位符防碰撞', () => {
  it('LLM 在 $1 注入 <script>/onclick/data-kd-onclick 时绝不提权为作者脚本或事件', () => {
    const script = makeScript({
      find_regex: '/<card>([\\s\\S]*?)<\\/card>/g',
      replace_string: '<div class="card-box">$1</div><button onclick="ok()">btn</button><script>console.log("author")</script>',
    });
    const malicious = '<card><script>evil()</script><b onclick="bad()" data-kd-onclick="bad2()">hi</b></card>';
    const res = renderScopedScripts(malicious, [script], 'seed1');
    if (!res) throw new Error('预期命中脚本');
    // 仅提取作者静态脚本,不包含 LLM 注入的 evil()
    expect(res.blocks).toHaveLength(1);
    expect(res.blocks[0].scripts).toEqual(['console.log("author")']);
    // 作者静态 button 的 onclick 正常降级,但 LLM 捕获组内的 onclick/data-kd-onclick 已被 HTML 转义
    expect(res.html).toContain('data-kd-onclick="ok()"');
    expect(res.html).not.toContain('<script>evil()');
    expect(res.html).not.toContain('data-kd-onclick="bad2()"');
    expect(res.html).toContain('&lt;script&gt;evil()&lt;/script&gt;');
  });

  it('超过 10 个匹配时占位符绝不发生 KDAI_PH_1 与 KDAI_PH_10 前缀碰撞', () => {
    const script = makeScript({
      find_regex: '/\\[item:(\\d+)\\]/g',
      replace_string: '<span class="tag">#$1</span>',
    });
    const text = Array.from({ length: 12 }, (_, i) => `[item:${i}]`).join(' ');
    const html = renderScriptedHtml(text, [script]);
    for (let i = 0; i < 12; i++) {
      expect(html).toContain(`<span class="tag">#${i}</span>`);
    }
    expect(html).not.toContain('KDAI_PH_');
  });
});
