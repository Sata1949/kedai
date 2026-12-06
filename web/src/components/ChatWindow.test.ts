// @vitest-environment jsdom
// ChatWindow 组件测试(阶段 A 补测):424 行,消息画布宿主,此前无测试。
// 覆盖:空态渲染、有消息时的渲染、以及 store 状态驱动的结构变化。
// 组件 onMounted 会 installMvuGlobals + 挂 message 监听,故需 jsdom 环境;
// 脚本沙箱相关模块整体 mock(不启 iframe)。
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';

const memStorage = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (k: string) => memStorage.get(k) ?? null,
  setItem: (k: string, v: string) => void memStorage.set(k, String(v)),
  removeItem: (k: string) => void memStorage.delete(k),
  clear: () => memStorage.clear(),
  key: (i: number) => [...memStorage.keys()][i] ?? null,
  get length() { return memStorage.size; },
});

vi.mock('../api', async (importOriginal) => {
  const orig = await importOriginal<typeof import('../api')>();
  return {
    ...orig,
    listModels: vi.fn().mockResolvedValue([]),
    listSlashCommands: vi.fn().mockResolvedValue([]),
    listQuickReplies: vi.fn().mockResolvedValue([]),
    listRegexScripts: vi.fn().mockResolvedValue([]),
  };
});

// 脚本沙箱:避免真实创建 iframe / 沙箱 realm
vi.mock('../cardScriptHost', () => ({
  ensureCardScriptSandbox: vi.fn().mockResolvedValue(undefined),
  cleanupCardScriptSandbox: vi.fn(),
  makeCardScriptRpcExtensions: vi.fn(() => ({})),
}));
vi.mock('../chatMessageScriptScheduler', () => ({
  executeCurrentMessageScripts: vi.fn().mockResolvedValue(undefined),
}));

import { useAppStore } from '../store';
import ChatWindow from './ChatWindow.vue';
import SuprematistProunArt from './SuprematistProunArt.vue';

function mountWindow() {
  setActivePinia(createPinia());
  const store = useAppStore();
  // ChatInput 挂载会触发 loadPromptInject → 真实 fetch(jsdom 无 base URL 报 ERR_INVALID_URL)。
  // 用不到该数据,替换为 no-op 消除噪声与偶发失败。
  store.loadPromptInject = vi.fn().mockResolvedValue(undefined) as never;
  return { store, wrapper: mount(ChatWindow) };
}

describe('ChatWindow 组件(阶段 A 补测)', () => {
  beforeEach(() => {
    memStorage.clear();
  });

  it('无消息时渲染空态引导卡', () => {
    const { wrapper } = mountWindow();
    expect(wrapper.find('.sv-start').exists()).toBe(true);
    expect(wrapper.text()).toContain('先选一个角色');
    expect(wrapper.text()).toContain('导入角色卡');
  });

  it('无消息时切会话不吸底,空态从顶部开始(移动端标题不被滚出视口)', async () => {
    const { store, wrapper } = mountWindow();
    const canvas = wrapper.find('.sv-canvas').element as HTMLElement;
    canvas.scrollTop = 320;

    store.currentSessionId = 'next-empty-session';
    await flushPromises();
    expect(canvas.scrollTop).toBe(0);
    wrapper.unmount();
  });

  it('有消息时不再显示空态', async () => {
    const { store, wrapper } = mountWindow();
    const before = wrapper.find('.sv-start').exists();

    store.messages = [
      { id: 1, role: 'user', content: '你好', extra: {}, streaming: false },
    ] as never;
    await wrapper.vm.$nextTick();

    // 空态消失(无角色时消息区可能仍受其他条件约束,故断言「与初始不同」而非绝对不存在)
    expect(before).toBe(true);
    expect(wrapper.text()).not.toContain('先选一个角色');
  });

  it('完整显示中英混排的会话标题，代码和数字单位不被拆开', async () => {
    const { store, wrapper } = mountWindow();
    const title = '雾汀岛观测日记：北岸灯塔第 07 封回信（TIDE-07）';
    const when = '2026-01-01T00:00:00Z';
    store.sessions = [{
      id: 'tide', character_id: 'fixture', title, created_at: when, updated_at: when,
    }];
    store.currentSessionId = 'tide';
    store.messages = [{ id: 1, role: 'assistant', content: '北岸回信', extra: {} }];
    await wrapper.vm.$nextTick();

    const heading = wrapper.get('h2');
    expect(heading.text()).toBe(title);
    expect(heading.classes()).not.toContain('truncate');
    expect(heading.findAll('.sv-title-unit').map((unit) => unit.text())).toEqual(['第 07 封', 'TIDE-07']);
    expect(heading.find('wbr').exists()).toBe(true);
    wrapper.unmount();
  });

  it('渲染输入栏与顶栏(主交互链路常驻)及 V4 普朗内联矢量画幅', () => {
    const { wrapper } = mountWindow();
    // ChatInput / ChatTopbar 均在画布内
    expect(wrapper.find('.sv-inputbar').exists()).toBe(true);
    expect(wrapper.findComponent(SuprematistProunArt).exists()).toBe(true);
    const darkArt = mount(SuprematistProunArt, { props: { variant: 'dark', compact: true } });
    expect(darkArt.find('svg.sv-proun-compact').exists()).toBe(true);
    darkArt.unmount();
  });
});
