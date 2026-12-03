// @vitest-environment jsdom
// C9 & C10 回归测试:
//   - TavernHelper 脚本按钮注册/去重/组件渲染/事件触发 + 扩展沙箱桥(updateVariablesWith / getLastMessageId / SillyTavern.getContext / getCharLorebooks)
//   - FontAwesome 离线图标字形兜底 + 爱托邦 fenced-YAML 场景卡渲染 + placement 过滤
import vm from 'node:vm';
import { mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import CardScriptButtonsBar from '../components/CardScriptButtonsBar.vue';
import { collectCardScripts, visibleCardScriptButtonsOf } from '../cardScripts';
import {
  appendDynamicCardScriptButtons,
  clearCardScriptButtons,
  getScriptButtonEventName,
  setStaticCardScriptButtons,
  triggerCardScriptButton,
  useCardScriptButtons,
} from '../utils/cardScriptButtons';
import { registerSandboxSink, unregisterSandboxSink } from '../utils/sandboxBroadcast';
import { formatFencedYamlCards, injectFontAwesomeFallbackIcons } from '../utils/htmlCompat';
import { renderScopedScripts } from '../render';
import { sandboxScript } from './boot-script';
import { LODASH_ZOD_SHIM_JS } from './lodash-zod-shim';
import { TAVERN_COMPAT_SHIM_JS } from './tavern-compat-shim';

describe('C9: TavernHelper 脚本按钮注册表与事件派发', () => {
  beforeEach(() => {
    clearCardScriptButtons();
  });

  it('从角色卡 tavern_helper 解析 script.button.buttons 并过滤隐藏项', () => {
    const scripts = collectCardScripts({
      extensions: {
        tavern_helper: {
          0: {
            type: 'script',
            id: 's1',
            name: '剧情逻辑',
            enabled: true,
            content: 'console.log(1);',
            button: {
              enabled: true,
              buttons: [
                { name: '📖 剧情控制台', visible: true },
                { name: '隐藏调试', visible: false },
              ],
            },
          },
          1: {
            type: 'script',
            id: 's2',
            name: '禁用按钮组',
            enabled: true,
            content: 'console.log(2);',
            button: {
              enabled: false,
              buttons: [{ name: '不应出现', visible: true }],
            },
          },
        },
      },
    });
    const visible = visibleCardScriptButtonsOf(scripts);
    expect(visible).toEqual([{ name: '📖 剧情控制台', visible: true, scriptName: '剧情逻辑' }]);
  });

  it('静态按钮与运行期动态 appendInexistentScriptButtons 合并去重并派发标准事件', () => {
    const postMessage = vi.fn();
    registerSandboxSink('nonce-btn', { postMessage });
    try {
      const list = useCardScriptButtons();
      setStaticCardScriptButtons([{ name: '📖 剧情控制台', visible: true }]);
      appendDynamicCardScriptButtons([
        { name: '📖 剧情控制台', visible: true },
        { name: '🌊 世界书控制', visible: true },
      ]);
      expect(list.value.map((b) => b.name)).toEqual(['📖 剧情控制台', '🌊 世界书控制']);

      triggerCardScriptButton('🌊 世界书控制');
      expect(postMessage).toHaveBeenCalledWith(
        expect.objectContaining({
          type: 'card-event',
          name: getScriptButtonEventName('🌊 世界书控制'),
          payload: { name: '🌊 世界书控制' },
        }),
        '*',
      );
    } finally {
      unregisterSandboxSink('nonce-btn');
    }
  });

  it('沙箱 boot 脚本内置 C9 扩展桥(getButtonEvent/updateVariablesWith/SillyTavern.getContext/getCharLorebooks)', async () => {
    const sent: Array<Record<string, unknown>> = [];
    const code = sandboxScript(
      `
      const evName = getButtonEvent('飞讯');
      let fired = false;
      eventOn(evName, () => { fired = true; });
      appendInexistentScriptButtons([{ name: '飞讯', visible: true }]);
      await updateVariablesWith((v) => { v.stat_data.gold = 99; return v; });
      const ctx = SillyTavern.getContext();
      const lb = TavernHelper.getCharLorebooks();
      const tok = await TavernHelper.getTokenCountAsync('abcdef');
      await eventEmit(evName, { name: '飞讯' });
      await Promise.resolve();
      send('probe', { evName, fired, gold: getVariables().stat_data.gold, lb, tok, hasEventSource: !!ctx.eventSource });
      `,
      'nonce-1',
      { stat_data: { gold: 10 }, display_data: { gold: 10 } },
      {},
      {},
      undefined,
      {},
      'WuWa 主世界书',
    );
    const sandboxWin: Record<string, unknown> = {
      parent: {
        postMessage(msg: Record<string, unknown>) {
          sent.push(msg);
        },
      },
      addEventListener() {},
      removeEventListener() {},
      document: { body: {}, documentElement: {}, execCommand: () => false },
      navigator: {},
      setInterval: () => 0,
      clearInterval: () => {},
      console,
      Promise,
      Object,
      Array,
      Map,
      Set,
      Proxy,
      Error,
      JSON,
      RegExp,
      Number,
      String,
      Boolean,
      Math,
      structuredClone,
      parseInt,
      parseFloat,
      isNaN,
      isFinite,
      decodeURIComponent,
      encodeURIComponent,
      URL,
    };
    sandboxWin.window = sandboxWin;
    sandboxWin.globalThis = sandboxWin;
    vm.runInContext(code, vm.createContext(sandboxWin));
    await new Promise((r) => setTimeout(r, 20));

    const btnMsg = sent.find((m) => m.type === 'script-buttons');
    expect(btnMsg).toBeTruthy();
    expect(btnMsg?.op).toBe('append');

    const probe = sent.find((m) => m.type === 'probe');
    expect(probe?.evName).toBe('script_button_飞讯');
    expect(probe?.fired).toBe(true);
    expect(probe?.gold).toBe(99);
    expect(probe?.lb).toEqual({ primary: 'WuWa 主世界书', additional: [] });
    expect(probe?.tok).toBe(2);
    expect(probe?.hasEventSource).toBe(true);
  });
});

describe('C9/C10: FontAwesome 离线兜底、placement 过滤与 fenced-YAML 场景卡', () => {
  it('为空白 FontAwesome 图标补充可读字形且不覆写已有内容', () => {
    const out = injectFontAwesomeFallbackIcons(
      '<button><i class="fas fa-heart"></i> 喜欢 <i class="fa-solid fa-anchor"></i><span>已有</span></button>',
    );
    expect(out).toContain('data-kd-fa-fallback="1">♥</i>');
    expect(out).toContain('data-kd-fa-fallback="1">⚓</i>');
    expect(out).toContain('<span>已有</span>');
  });

  it('placement=[2] 的词替换正则只作用于 AI 输出,不误替换用户发言', () => {
    const scripts = [
      {
        id: '1',
        script_name: 'baka',
        find_regex: '/笨蛋/g',
        replace_string: 'baka',
        markdown_only: true,
        enabled: true,
        placement: [2],
      },
    ];
    const asUser = renderScopedScripts('你才是笨蛋', scripts, 'u1', 0, { placement: 1 });
    expect(asUser).toBeNull();
    const asAi = renderScopedScripts('你才是笨蛋', scripts, 'a1', 0, { placement: 2 });
    expect(asAi?.html).toContain('baka');
  });

  it('爱托邦式无语言标记 YAML 场景围栏转为自然排版卡片,真实代码块保持原样', () => {
    const aitopia = [
      '```',
      '',
      '    事件: "在家中醒来"',
      '    地点: "爱情公寓"',
      '    开场: "阳光透过窗帘的缝隙，在铺着木地板的房间内画出一条光带。"',
      '```',
      '此开局未经玩家同意，禁止加入任何组织。',
    ].join('\n');
    const converted = formatFencedYamlCards(aitopia);
    expect(converted).toContain('**事件**：在家中醒来');
    expect(converted).toContain('**地点**：爱情公寓');
    expect(converted).not.toContain('```');

    const realCode = '```ts\nconst a: number = 1;\nfunction foo() { return a; }\n```';
    expect(formatFencedYamlCards(realCode)).toBe(realCode);
  });

  it('CardScriptButtonsBar 组件按按钮列表渲染并触发沙箱按钮事件(含 shim 导出核验)', async () => {
    expect(LODASH_ZOD_SHIM_JS).toContain('registerMvuSchema');
    expect(TAVERN_COMPAT_SHIM_JS).toContain('appendInexistentScriptButtons');
    const postMessage = vi.fn();
    registerSandboxSink('nonce-bar', { postMessage });
    try {
      clearCardScriptButtons();
      setStaticCardScriptButtons([{ name: '📖 剧情控制台', visible: true, scriptName: '剧情逻辑' }]);
      const wrapper = mount(CardScriptButtonsBar);
      const btn = wrapper.find('button');
      expect(btn.exists()).toBe(true);
      expect(btn.text()).toBe('📖 剧情控制台');
      await btn.trigger('click');
      expect(postMessage).toHaveBeenCalledWith(
        expect.objectContaining({
          type: 'card-event',
          name: 'script_button_📖 剧情控制台',
        }),
        '*',
      );
      wrapper.unmount();
    } finally {
      clearCardScriptButtons();
      unregisterSandboxSink('nonce-bar');
    }
  });
});
