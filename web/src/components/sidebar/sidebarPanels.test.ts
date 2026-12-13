// @vitest-environment jsdom
// C-2A（2026-10-25）Sidebar 拆分后的面板级测试。
// 直接 import 6 个新组件，满足零测试 ratchet；深度交互（建任务全链路、工作区探测）
// 仍由既有 Sidebar.test.ts 覆盖，这里只锁「拆出去后各自仍能独立渲染/触发动作」。
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import type { CharacterRecord, TaskRecord } from '../../api';
import { useAppStore } from '../../store';
import SidebarTop from './SidebarTop.vue';
import CharacterListPanel from './CharacterListPanel.vue';
import CharacterPromptEditor from './CharacterPromptEditor.vue';
import TaskComposer from './TaskComposer.vue';
import TaskHistoryList from './TaskHistoryList.vue';
import SidebarFooter from './SidebarFooter.vue';
import { formatAttachmentSize } from '../../composables/useTaskWorkspace';

// 三个选择器子组件各自带连接/流程加载;本文件只测版式与父级动作,统一替换为空壳。
vi.mock('../TaskModeSelect.vue', () => ({ default: { render: () => null } }));
vi.mock('../TaskFlowSelect.vue', () => ({ default: { render: () => null } }));
vi.mock('../TaskConnectionSelect.vue', () => ({ default: { render: () => null } }));

const memStorage = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (k: string) => memStorage.get(k) ?? null,
  setItem: (k: string, v: string) => void memStorage.set(k, String(v)),
  removeItem: (k: string) => void memStorage.delete(k),
  clear: () => memStorage.clear(),
  key: (i: number) => [...memStorage.keys()][i] ?? null,
  get length() { return memStorage.size; },
});

function makeCharacter(overrides: Partial<CharacterRecord> = {}): CharacterRecord {
  return {
    id: 'c1',
    name: 'c1.png',
    chara_name: '小春',
    description: '一位编辑',
    file_path: 'c1.png',
    avatar_path: null,
    created_at: '2026-10-25T00:00:00.000Z',
    ...overrides,
  };
}

function makeTask(overrides: Partial<TaskRecord> = {}): TaskRecord {
  return {
    id: 't1',
    title: '写季度报告',
    status: 'pending',
    plan: [],
    result: '',
    error: '',
    created_at: '2026-10-25T00:00:00.000Z',
    updated_at: '2026-10-25T00:00:00.000Z',
    ...overrides,
  };
}

function freshStore(): ReturnType<typeof useAppStore> {
  setActivePinia(createPinia());
  return useAppStore();
}

describe('C-2A 侧栏面板拆分', () => {
  beforeEach(() => {
    memStorage.clear();
    vi.restoreAllMocks();
    vi.stubGlobal('confirm', vi.fn(() => true));
    vi.stubGlobal('alert', vi.fn());
  });

  it('SidebarTop:连接状态、Token 统计与模式切换', async () => {
    const store = freshStore();
    store.connStatus = 'ok';
    store.appMode = 'task';
    store.currentTaskUsage = { prompt_tokens: 10, completion_tokens: 5, reasoning_tokens: 0 };
    store.globalTaskUsage = { prompt_tokens: 100, completion_tokens: 20, reasoning_tokens: 0 };
    store.setAppMode = vi.fn();
    const wrapper = mount(SidebarTop);
    expect(wrapper.text()).toContain('KEDAI');
    expect(wrapper.text()).toContain('已连接');
    expect(wrapper.text()).toContain('15');
    expect(wrapper.text()).toContain('120');
    expect(wrapper.text()).toContain('全部任务累计');
    const roleplay = wrapper.findAll('.sv-appmode button').find((b) => b.text().includes('角色扮演'));
    if (!roleplay) throw new Error('角色扮演按钮应存在');
    await roleplay.trigger('click');
    expect(store.setAppMode).toHaveBeenCalledWith('roleplay');
  });

  it('CharacterListPanel:列表渲染、搜索 action 与点击选中', async () => {
    const store = freshStore();
    store.characters = [makeCharacter(), makeCharacter({ id: 'c2', chara_name: '阿岚' })];
    store.currentCharacterId = 'c1';
    store.selectCharacter = vi.fn().mockResolvedValue(undefined);
    store.setSearchQuery = vi.fn();
    const wrapper = mount(CharacterListPanel);
    expect(wrapper.text()).toContain('小春');
    expect(wrapper.text()).toContain('阿岚');
    await wrapper.find('.sv-search').setValue('岚');
    expect(store.setSearchQuery).toHaveBeenCalledWith('岚');
    const second = wrapper.findAll('.sv-char-item')[1];
    await second.trigger('click');
    expect(store.selectCharacter).toHaveBeenCalledWith('c2');
  });

  it('CharacterListPanel:右键菜单打开后可进入提示词编辑', async () => {
    const store = freshStore();
    store.characters = [makeCharacter()];
    const wrapper = mount(CharacterListPanel, { attachTo: document.body });
    await wrapper.find('.sv-char-item').trigger('contextmenu', { clientX: 10, clientY: 10 });
    await flushPromises();
    const menu = document.body.querySelector('.sv-ctx-menu');
    expect(menu).not.toBeNull();
    const edit = document.body.querySelector<HTMLButtonElement>('.sv-ctx-item');
    if (!edit) throw new Error('编辑提示词入口应存在');
    edit.click();
    await flushPromises();
    expect(document.body.querySelector('.pm-edit')).not.toBeNull();
    wrapper.unmount();
  });

  it('CharacterPromptEditor:编辑草稿并保存到 store.updateCharacterPrompt', async () => {
    const store = freshStore();
    store.updateCharacterPrompt = vi.fn().mockResolvedValue(undefined);
    const wrapper = mount(CharacterPromptEditor, {
      props: { character: makeCharacter({ first_mes: '你好', alternate_greetings: ['早'] }) },
      attachTo: document.body,
    });
    await flushPromises();
    expect(document.body.textContent).toContain('编辑提示词');
    const textareas = document.body.querySelectorAll<HTMLTextAreaElement>('textarea');
    if (!textareas[0]) throw new Error('提示词输入框应存在');
    textareas[0].value = '新提示词';
    textareas[0].dispatchEvent(new Event('input'));
    await flushPromises();
    const save = [...document.body.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.textContent?.includes('保存'));
    if (!save) throw new Error('保存按钮应存在');
    save.click();
    await flushPromises();
    expect(store.updateCharacterPrompt).toHaveBeenCalledWith('c1', expect.objectContaining({ description: '新提示词', first_mes: '你好' }));
    wrapper.unmount();
  });

  it('TaskComposer:输入目标后创建并执行', async () => {
    const store = freshStore();
    store.appMode = 'task';
    store.createTask = vi.fn().mockResolvedValue(makeTask());
    store.runTask = vi.fn().mockResolvedValue(undefined);
    store.loadExecutors = vi.fn().mockResolvedValue(undefined);
    const wrapper = mount(TaskComposer);
    expect(wrapper.find('textarea').attributes('placeholder')).toContain('描述要完成的任务');
    // RTSPLIT-R4(2026-11-02):示例必须是任务向的。任务台是通用 harness 的工作模式,
    // 用「科幻短篇 + 大纲」这类创作示例会把角色扮演语义泄漏回任务入口。
    const placeholder = wrapper.find('textarea').attributes('placeholder') ?? '';
    for (const creative of ['科幻', '短篇', '小说', '大纲']) {
      expect(placeholder).not.toContain(creative);
    }
    await wrapper.find('textarea').setValue('写一份周报');
    const submit = wrapper.findAll('button').find((b) => b.text().includes('创建并执行'));
    if (!submit) throw new Error('创建按钮应存在');
    await submit.trigger('click');
    await flushPromises();
    expect(store.createTask).toHaveBeenCalledWith('写一份周报', undefined, undefined);
    expect(store.runTask).toHaveBeenCalledWith('t1');
  });

  it('TaskComposer:待上传附件在起跑前刷到新任务(ATTACH-1 时序)', async () => {
    const store = freshStore();
    store.appMode = 'task';
    store.createTask = vi.fn().mockResolvedValue(makeTask());
    store.runTask = vi.fn().mockResolvedValue(undefined);
    store.loadExecutors = vi.fn().mockResolvedValue(undefined);
    const { resetTaskAttachmentsForTest, useTaskAttachments } = await import('../../composables/useTaskAttachments');
    const api = await import('../../api/tasks');
    resetTaskAttachmentsForTest();
    const attachments = useTaskAttachments();
    // 队列里先放一个附件(模拟「没选中任务时先导入」);上传本身打桩,本用例只测时序
    attachments.enqueue([new File(['x'], 'spec.txt', { type: 'text/plain' })]);
    const uploadSpy = vi.spyOn(api, 'uploadTaskAttachments').mockResolvedValue([]);
    const order: string[] = [];
    uploadSpy.mockImplementation(async () => { order.push('upload'); return []; });
    (store.runTask as ReturnType<typeof vi.fn>).mockImplementation(async () => { order.push('run'); });
    const wrapper = mount(TaskComposer);
    await wrapper.find('textarea').setValue('整理附件');
    const submit = wrapper.findAll('button').find((b) => b.text().includes('创建并执行'));
    if (!submit) throw new Error('创建按钮应存在');
    await submit.trigger('click');
    await flushPromises();
    // **关键时序**:附件必须在 run 之前上传——目标文本在 run 起点组装,
    // 晚一步传的附件这一轮就进不了注入段。
    expect(uploadSpy).toHaveBeenCalledWith('t1', [expect.any(File)]);
    expect(order).toEqual(['upload', 'run']);
    expect(attachments.pendingFiles.value).toHaveLength(0);
    uploadSpy.mockRestore();
  });

  // ATTFIX-6(2026-11-04):`pendingFiles` / `removePending` / `clearPending` 三个 API
  // 此前**零 UI 消费**——用户未选中任务时选的附件完全不可见、不可移除。看得到才谈得上
  // 「提交前确认一下自己要带上什么」。
  it('TaskComposer:待上传附件可见且可逐个移除(ATTFIX-6)', async () => {
    const store = freshStore();
    store.appMode = 'task';
    store.loadExecutors = vi.fn().mockResolvedValue(undefined);
    const { resetTaskAttachmentsForTest, useTaskAttachments } = await import('../../composables/useTaskAttachments');
    resetTaskAttachmentsForTest();
    const attachments = useTaskAttachments();
    attachments.enqueue([
      new File(['x'], '规格说明.txt', { type: 'text/plain' }),
      new File(['y'], 'shot.png', { type: 'image/png' }),
    ]);

    const wrapper = mount(TaskComposer);
    await flushPromises();

    // 清单可见:两个文件名都上屏
    expect(wrapper.text()).toContain('规格说明.txt');
    expect(wrapper.text()).toContain('shot.png');
    expect(wrapper.findAll('.sv-pending-attachment')).toHaveLength(2);

    // 逐个移除:点第一个的移除按钮,只剩第二个
    const removeBtns = wrapper.findAll('.sv-pending-remove');
    expect(removeBtns).toHaveLength(2);
    await removeBtns[0].trigger('click');
    await flushPromises();
    expect(attachments.pendingFiles.value.map((p) => p.file.name)).toEqual(['shot.png']);
    expect(wrapper.text()).not.toContain('规格说明.txt');
    expect(wrapper.findAll('.sv-pending-attachment')).toHaveLength(1);
  });

  it('TaskComposer:待上传队列为空时不渲染该区块(不占版面)', async () => {
    const store = freshStore();
    store.appMode = 'task';
    store.loadExecutors = vi.fn().mockResolvedValue(undefined);
    const { resetTaskAttachmentsForTest } = await import('../../composables/useTaskAttachments');
    resetTaskAttachmentsForTest();

    const wrapper = mount(TaskComposer);
    await flushPromises();
    expect(wrapper.findAll('.sv-pending-attachment')).toHaveLength(0);
    expect(wrapper.find('.sv-pending-list').exists()).toBe(false);
  });

  it('TaskComposer:清空按钮清掉整个待上传队列(ATTFIX-6)', async () => {
    const store = freshStore();
    store.appMode = 'task';
    store.loadExecutors = vi.fn().mockResolvedValue(undefined);
    const { resetTaskAttachmentsForTest, useTaskAttachments } = await import('../../composables/useTaskAttachments');
    resetTaskAttachmentsForTest();
    const attachments = useTaskAttachments();
    attachments.enqueue([
      new File(['x'], 'a.txt', { type: 'text/plain' }),
      new File(['y'], 'b.txt', { type: 'text/plain' }),
    ]);

    const wrapper = mount(TaskComposer);
    await flushPromises();
    const clear = wrapper.findAll('button').find((b) => b.text() === '清空附件');
    if (!clear) throw new Error('清空附件按钮应存在');
    await clear.trigger('click');
    await flushPromises();
    expect(attachments.pendingFiles.value).toHaveLength(0);
    expect(wrapper.findAll('.sv-pending-attachment')).toHaveLength(0);
  });

  it('TaskComposer:工作区 placeholder 与清空入口保留(源契约的 DOM 侧)', async () => {    const store = freshStore();
    store.appMode = 'task';
    store.loadExecutors = vi.fn().mockResolvedValue(undefined);
    const wrapper = mount(TaskComposer);
    const ws = wrapper.find('input[placeholder="工作区:项目目录绝对路径"]');
    expect(ws.exists()).toBe(true);
    await ws.setValue('D:/work');
    const clear = wrapper.findAll('button').find((b) => b.text() === '清空');
    if (!clear) throw new Error('清空按钮应存在');
    await clear.trigger('click');
    expect((ws.element as HTMLInputElement).value).toBe('');
  });

  it('TaskHistoryList:任务行、状态文案与删除动作', async () => {
    const store = freshStore();
    store.tasks = [makeTask(), makeTask({ id: 't2', title: '第二件事', status: 'done' })];
    store.currentTaskId = 't1';
    store.deleteTask = vi.fn().mockResolvedValue(undefined);
    store.selectTask = vi.fn().mockResolvedValue(true);
    const wrapper = mount(TaskHistoryList);
    expect(wrapper.text()).toContain('写季度报告');
    expect(wrapper.text()).toContain('已完成');
    const del = wrapper.findAll('.sv-task-item-del')[1];
    await del.trigger('click');
    await flushPromises();
    expect(confirm).toHaveBeenCalled();
    expect(store.deleteTask).toHaveBeenCalledWith('t2');
    const first = wrapper.findAll('.sv-task-item')[0];
    await first.trigger('click');
    expect(store.selectTask).toHaveBeenCalledWith('t1');
  });

  it('SidebarFooter:角色扮演模式仍是「导入角色卡」(ATTACH-1 未改动该路径)', async () => {
    const store = freshStore();
    store.appMode = 'roleplay';
    const wrapper = mount(SidebarFooter);
    expect(wrapper.text()).toContain('导入角色卡');
    expect(wrapper.text()).not.toContain('导入附件');
    expect(wrapper.text()).toContain('综合设置');
    expect(wrapper.text()).toContain('退出 Kedai');
    const settings = wrapper.findAll('button').find((b) => b.text().includes('综合设置'));
    const exit = wrapper.findAll('button').find((b) => b.text().includes('退出 Kedai'));
    if (!settings || !exit) throw new Error('底部入口应存在');
    await settings.trigger('click');
    expect(store.settingsOpen).toBe(true);
    await exit.trigger('click');
    expect(store.exitConfirmOpen).toBe(true);
    // 隐藏 file input 用于导入(事件通道由 ChatWindow 空态复用)
    expect(wrapper.find('input[type="file"]').exists()).toBe(true);
  });

  // ==================== ATTACH-1(2026-11-03)任务附件入口 ====================

  it('SidebarFooter:任务模式改附件入口,input 无 accept 且支持多选', async () => {
    const store = freshStore();
    store.appMode = 'task';
    const wrapper = mount(SidebarFooter);
    expect(wrapper.text()).toContain('添加待传附件');
    expect(wrapper.text()).not.toContain('导入角色卡');
    expect(formatAttachmentSize(1536)).toBe('1.5 KB');
    // 两个 file input 同时存在(角色卡那份保留,切回角色扮演即用)
    const inputs = wrapper.findAll('input[type="file"]');
    expect(inputs).toHaveLength(2);
    const taskInput = inputs[1];
    expect(taskInput.attributes('accept')).toBeUndefined();
    expect(taskInput.attributes('multiple')).toBeDefined();
  });

  it('SidebarFooter:任务模式无选中任务时附件进待上传队列', async () => {
    const store = freshStore();
    store.appMode = 'task';
    store.currentTaskId = null;
    const { resetTaskAttachmentsForTest, useTaskAttachments } = await import('../../composables/useTaskAttachments');
    resetTaskAttachmentsForTest();
    const wrapper = mount(SidebarFooter);
    const input = wrapper.findAll('input[type="file"]')[1];
    const file = new File(['abc'], 'spec.txt', { type: 'text/plain' });
    Object.defineProperty(input.element, 'files', { value: [file], configurable: true });
    await input.trigger('change');
    await flushPromises();
    expect(useTaskAttachments().pendingFiles.value.map((p) => p.file.name)).toEqual(['spec.txt']);
  });

  it('P0-5:CharacterListPanel 搜索命中时不显示「没有匹配的角色」,仅无命中时显示', async () => {
    const store = freshStore();
    store.characters = [makeCharacter({ id: 'c1', chara_name: '小春' }), makeCharacter({ id: 'c2', chara_name: '秋明' })];
    store.setSearchQuery('小春');
    const wrapper = mount(CharacterListPanel);
    expect(wrapper.text()).toContain('小春');
    expect(wrapper.text()).not.toContain('没有匹配的角色');

    store.setSearchQuery('不存在的名字');
    await flushPromises();
    expect(wrapper.text()).toContain('没有匹配的角色');
  });

  it('P0-7:SidebarFooter 切换模式时清空跨模式残留的附件错误提示(ATTFIX-L7)', async () => {
    const store = freshStore();
    store.appMode = 'task';
    const { resetTaskAttachmentsForTest, useTaskAttachments } = await import('../../composables/useTaskAttachments');
    resetTaskAttachmentsForTest();
    const att = useTaskAttachments();
    att.enqueue([new File([], 'empty.txt')]); // 空文件触发 lastError
    const wrapper = mount(SidebarFooter);
    expect(wrapper.find('.sv-feedback.err').exists()).toBe(true);

    store.appMode = 'roleplay';
    await flushPromises();
    expect(wrapper.find('.sv-feedback.err').exists()).toBe(false);
  });

  it('ATTFIX-L7:SidebarFooter 按当前模式隔离错误显示（角色扮演不串显附件错误，任务模式不串显角色卡错误）', async () => {
    const store = freshStore();
    store.appMode = 'roleplay';
    const { resetTaskAttachmentsForTest, useTaskAttachments } = await import('../../composables/useTaskAttachments');
    resetTaskAttachmentsForTest();
    const att = useTaskAttachments();
    const wrapper = mount(SidebarFooter);

    // 在角色扮演模式下，即使任务附件单例存在错误，也不得串显到侧栏底部
    att.enqueue([new File([], 'empty.txt')]);
    await flushPromises();
    expect(att.lastError.value).toBeTruthy();
    expect(wrapper.find('.sv-feedback.err').exists()).toBe(false);

    // 切到任务模式后，附件错误正常显示；外部角色卡导入失败不得覆盖任务模式显示
    store.appMode = 'task';
    await flushPromises();
    att.enqueue([new File([], 'empty2.txt')]);
    await flushPromises();
    expect(wrapper.find('.sv-feedback.err').exists()).toBe(true);
    expect(wrapper.find('.sv-feedback.err').text()).toBe(att.lastError.value);
    wrapper.unmount();
  });

  it('P1-1:TaskComposer 让位态默认折叠冗余大输入框，点击可展开快捷表单', async () => {
    const store = freshStore();
    store.appMode = 'task';
    store.loadExecutors = vi.fn().mockResolvedValue(undefined);
    const wrapper = mount(TaskComposer, { props: { yieldToStage: true } });
    expect(wrapper.find('.sv-task-new textarea').exists()).toBe(false);
    expect(wrapper.find('.sv-task-yield').exists()).toBe(true);
    await wrapper.find('.sv-task-yield-toggle').trigger('click');
    expect(wrapper.find('.sv-task-new textarea').exists()).toBe(true);
  });

  it('P1-1:SidebarFooter 任务模式下按是否选中任务区分附件入口文案', async () => {
    const store = freshStore();
    store.appMode = 'task';
    store.currentTaskId = null;
    const wrapper = mount(SidebarFooter);
    expect(wrapper.text()).toContain('添加待传附件');

    store.currentTaskId = 't1';
    await flushPromises();
    expect(wrapper.text()).toContain('加到当前任务');
  });

  it('P1-3:CharacterListPanel 删除角色失败时弹出错误 toast（不再静默吞错）', async () => {
    const { resetFeedbackState, useFeedbackState } = await import('../../composables/useFeedback');
    resetFeedbackState();
    const store = freshStore();
    store.characters = [makeCharacter()];
    store.deleteCharacter = vi.fn().mockRejectedValueOnce(new Error('权限不足'));
    const wrapper = mount(CharacterListPanel, { attachTo: document.body });
    await wrapper.find('.sv-char-item').trigger('contextmenu', { clientX: 10, clientY: 10 });
    await flushPromises();
    const delBtn = [...document.body.querySelectorAll<HTMLButtonElement>('.sv-ctx-item')].find((b) => b.textContent?.includes('删除'));
    if (!delBtn) throw new Error('删除角色菜单项应存在');
    delBtn.click();
    await flushPromises();
    expect(useFeedbackState().toasts.value.some((t) => t.variant === 'error' && t.message.includes('删除角色失败'))).toBe(true);
    wrapper.unmount();
    resetFeedbackState();
  });

  it('P1-4:SidebarTop 任务按钮显示运行中/待处理计数点，未连接时支持点击重测并跳连接设置', async () => {
    const store = freshStore();
    store.connStatus = 'fail';
    store.tasks = [
      makeTask({ id: 't1', status: 'running' }),
      makeTask({ id: 't2', status: 'planned' }),
      makeTask({ id: 't3', status: 'done' }),
    ];
    store.testConnection = vi.fn().mockResolvedValue(undefined);
    store.openSettingsAt = vi.fn();
    const wrapper = mount(SidebarTop);

    const badge = wrapper.find('.sv-appmode-badge');
    expect(badge.exists()).toBe(true);
    expect(badge.text()).toBe('2');

    const connBtn = wrapper.find('button.sv-conn');
    expect(connBtn.exists()).toBe(true);
    await connBtn.trigger('click');
    expect(store.testConnection).toHaveBeenCalledTimes(1);
    expect(store.openSettingsAt).toHaveBeenCalledWith('api');
  });
});
