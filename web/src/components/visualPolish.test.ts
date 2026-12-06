// @vitest-environment jsdom
// UIREFINE：视觉减法不改变发送、模式切换或设置导航的行为。
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { readFileSync } from 'node:fs';
import { useAppStore } from '../store';
import ChatInput from './ChatInput.vue';
import SidebarTop from './sidebar/SidebarTop.vue';
import SettingsHub from './SettingsHub.vue';
import TaskBoardEmpty from './task/TaskBoardEmpty.vue';

vi.mock('../api', async (original) => ({
  ...await original<typeof import('../api')>(),
  listSlashCommands: vi.fn().mockResolvedValue([]),
  listQuickReplies: vi.fn().mockResolvedValue([]),
}));
vi.mock('../api/health', () => ({ health: vi.fn().mockResolvedValue({ ok: true }) }));
vi.mock('./SettingsModal.vue', () => ({ default: { template: '<div>设置内容</div>' } }));
const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');
enableAutoUnmount(afterEach);
beforeEach(() => { localStorage.clear(); setActivePinia(createPinia()); });
afterEach(() => vi.restoreAllMocks());

describe('UIREFINE 视觉层级与入口', () => {
  it('附件与快速回复保持同一操作组，工具权限仅在 AGENT/CUSTOM 下展示(P1-4)', async () => {
    const store = useAppStore();
    const wrapper = mount(ChatInput);
    await flushPromises();
    const actions = wrapper.get('.sv-composer-actions');
    expect(actions.findAll('button')).toHaveLength(2);
    expect(actions.get('[aria-label="选择文件"]').text()).toBe('附件');
    await actions.get('[aria-label="快速回复"]').trigger('click');
    expect(wrapper.get('.sv-slash-empty').text()).toContain('暂无启用');
    expect(wrapper.findAll('.sv-mode button')).toHaveLength(4);
    // 默认 FAST 档隐藏文件工具权限三档，切到 AGENT 后才显示并标「工具权限」
    expect(wrapper.find('.sv-auth-mode').exists()).toBe(false);
    store.setAgentMode('agent');
    await flushPromises();
    expect(wrapper.get('.sv-auth-mode-label').text()).toBe('工具权限');
    expect(wrapper.findAll('.sv-auth-toggle button')).toHaveLength(3);
  });

  it('侧栏只保留累计用量，上下文与命中率由顶栏承载', () => {
    const store = useAppStore();
    store.sessionTotalTokens = 120; store.globalTotalTokens = 450;
    const wrapper = mount(SidebarTop);
    expect(wrapper.findAll('.sv-token-cell')).toHaveLength(2);
    expect(wrapper.text()).toContain('120'); expect(wrapper.text()).toContain('450');
    expect(wrapper.text()).not.toContain('上下文 TOKEN');
    expect(wrapper.text()).not.toContain('缓存命中率');
  });

  it('正文页眉只显示会话，不重复顶栏角色和输入区模型', () => {
    const source = read('./ChatWindow.vue');
    const header = source.slice(source.indexOf('<div v-else class="sv-chat-masthead">'), source.indexOf('<!-- 消息列表'));
    expect(header).toContain('<h2 class="sv-chat-masthead-title"><TitleText :text="currentSessionTitle" /></h2>');
    expect(header).not.toContain('truncate');
    expect(header).not.toContain('currentCharacterName');
    expect(header).not.toContain('{{ model');
    expect(read('./ChatTopbar.vue')).not.toContain('v-if="model"');
  });

  it('移动端任务面板与模式切换具有不同名称且显式标出当前模式(P1-4)', () => {
    const source = read('../App.vue');
    const nav = source.slice(source.indexOf('<nav class="sv-mobile-nav"'), source.indexOf('</nav>'));
    // V4 4 槽机械底栏:双顶层模式拆为独立平级槽位(01 对话 / 02 任务),无伪选中态
    expect(nav).toContain("selectMobileMode('roleplay')");
    expect(nav).toContain("selectMobileMode('task')");
    expect(nav).toContain('<em class="sv-mnav-idx sv-tnum">01</em>对话');
    expect(nav).toContain('<em class="sv-mnav-idx sv-tnum">02</em>任务');
    expect(nav).toContain('<em class="sv-mnav-idx sv-tnum">03</em>追踪');
    expect(nav).toContain('<em class="sv-mnav-idx sv-tnum">04</em>设置');
    expect(nav).toContain(':aria-current="store.appMode === \'roleplay\' ? \'page\' : undefined"');
    expect(nav).toContain(':aria-current="store.appMode === \'task\' ? \'page\' : undefined"');
    expect(nav).not.toContain(':class="{ active: true }"');
  });

  it('设置子导航明确所属域，切换一级时同步更新分组名', async () => {
    const wrapper = mount(SettingsHub);
    expect(wrapper.get('.hub-sub-label').text()).toBe('连接与模型');
    await wrapper.findAll('.sv-hub-nav-item')[2].trigger('click');
    expect(wrapper.get('.hub-sub-label').text()).toBe('Agent 与任务');
    expect(wrapper.get('.hub-sub-item.active').text()).toContain('Agent 设置');
  });

  it('任务空态模式支持点击切换且次级入口仍可打开历史抽屉(P1-1)', async () => {
    const store = useAppStore();
    const open = vi.spyOn(store, 'openSidebar').mockImplementation(() => {});
    const wrapper = mount(TaskBoardEmpty);
    const modes = wrapper.get('[aria-label="执行模式一览"]');
    const btns = modes.findAll('button.sv-task-start-mode');
    expect(btns).toHaveLength(6);
    await btns[1].trigger('click');
    expect(store.taskRunMode).toBe('solo');
    expect(btns[1].classes()).toContain('active');
    await wrapper.get('.sv-task-start-actions button').trigger('click');
    expect(open).toHaveBeenCalledOnce();
  });
});
