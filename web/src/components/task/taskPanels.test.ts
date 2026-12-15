// @vitest-environment jsdom
// C-2A（2026-10-25）TaskBoard 拆分后的面板级测试。
//
// 为什么一个文件覆盖 7 个组件：拆分后的面板共享同一套 store 播种与详情夹具，
// 分成 7 个文件只会重复 7 次 beforeEach；零测试 ratchet 只要求“测试直接 import 源码”，
// 本文件逐个直接 import，满足门禁。深度交互（改绑全量下发、详情回退等）仍由
// TaskBoard.bind.test.ts / stores/task.test.ts 那两张既有回归网覆盖。
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import type { TaskDetail, TaskRecord, TaskStep, TaskTrace } from '../../api';
import { useAppStore } from '../../store';
import { resetTaskTraceForTest } from '../../composables/useTaskTrace';
import MarkdownBlock from './MarkdownBlock.vue';
import TaskStatusPanel from './TaskStatusPanel.vue';
import TaskFlowBindPanel from './TaskFlowBindPanel.vue';
import TaskApprovalPanel from './TaskApprovalPanel.vue';
import TaskExecutionPanel from './TaskExecutionPanel.vue';
import TaskResultPanel from './TaskResultPanel.vue';
import TaskBoardEmpty from './TaskBoardEmpty.vue';
import taskBoardSource from '../TaskBoard.vue?raw';
import taskApprovalSource from './TaskApprovalPanel.vue?raw';
import taskExecutionSource from './TaskExecutionPanel.vue?raw';

const memStorage = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (k: string) => memStorage.get(k) ?? null,
  setItem: (k: string, v: string) => void memStorage.set(k, String(v)),
  removeItem: (k: string) => void memStorage.delete(k),
  clear: () => memStorage.clear(),
  key: (i: number) => [...memStorage.keys()][i] ?? null,
  get length() { return memStorage.size; },
});

function makeTask(overrides: Partial<TaskRecord> = {}): TaskRecord {
  return {
    id: 't1',
    title: '拆分后的任务',
    status: 'pending',
    plan: [],
    result: '',
    error: '',
    task_mode: 'solo',
    created_at: '2026-10-25T00:00:00.000Z',
    updated_at: '2026-10-25T00:00:00.000Z',
    ...overrides,
  };
}

function makeDetail(overrides: Partial<TaskDetail> = {}, task: Partial<TaskRecord> = {}): TaskDetail {
  return {
    task: makeTask(task),
    subtasks: [],
    usage_total: { prompt_tokens: 0, completion_tokens: 0, reasoning_tokens: 0 },
    messages: [],
    ...overrides,
  };
}

function seed(detail: TaskDetail): ReturnType<typeof useAppStore> {
  setActivePinia(createPinia());
  const store = useAppStore();
  store.currentTaskId = detail.task.id;
  store.currentTask = detail;
  store.currentTaskUsage = detail.usage_total;
  // FileChangesPanel 挂载会拉变更；这里统一挡掉真实请求
  store.loadTaskChanges = vi.fn().mockResolvedValue(undefined);
  return store;
}

/** 一条最小轨迹行(只为让「有轨迹」成立,内容不参与断言) */
function traceRow(seq: number): TaskTrace {
  return {
    id: seq,
    task_id: 't1',
    seq,
    phase: 'agent',
    step_index: null,
    kind: 'reasoning',
    name: null,
    content: `第 ${seq} 条`,
    truncated: false,
    created_at: '2026-11-01T00:00:00.000Z',
  };
}

describe('C-2A 任务面板拆分', () => {
  beforeEach(() => {
    memStorage.clear();
    vi.restoreAllMocks();
    vi.stubGlobal('confirm', vi.fn(() => true));
    vi.stubGlobal('alert', vi.fn());
  });

  it('MarkdownBlock:把已渲染 html 放进 hero 容器,并允许追加类名', () => {
    const wrapper = mount(MarkdownBlock, {
      props: { html: '<p>成果 <strong>正文</strong></p>' },
      attrs: { class: 'sv-task-audit' },
    });
    expect(wrapper.find('.sv-task-result.sv-task-audit').exists()).toBe(true);
    expect(wrapper.find('strong').text()).toBe('正文');
  });

  it('TaskStatusPanel:渲染头/状态/工作区,执行与停止按钮按 running 切换', async () => {
    const detail = makeDetail(
      { workspace_profile: { root: '/w', detected: [{ kind: 'rust', marker: 'Cargo.toml', suggested_command: 'cargo test', depth: 0 }], scanned_dirs: 0, truncated: false } },
      { status: 'running', workspace: 'D:/work', task_mode: 'solo' },
    );
    const store = seed(detail);
    store.stopTask = vi.fn().mockResolvedValue(undefined);
    store.runTask = vi.fn().mockResolvedValue(undefined);
    const wrapper = mount(TaskStatusPanel, { props: { detail, running: true } });
    expect(wrapper.find('.sv-task-head-title').text()).toContain('拆分后的任务');
    expect(wrapper.text()).toContain('模式：');
    expect(wrapper.find('.sv-task-workspace-path').text()).toBe('D:/work');
    expect(wrapper.text()).toContain('cargo test');
    await wrapper.find('button[title="停止执行"]').trigger('click');
    expect(store.stopTask).toHaveBeenCalledWith('t1');
    await wrapper.setProps({ running: false });
    await wrapper.find('button[title="执行(重新)此任务"]').trigger('click');
    expect(store.runTask).toHaveBeenCalledWith('t1');
  });

  it('TaskStatusPanel:表头 / 状态矩阵 / 档位插槽同块 sticky(UIFIX-8 常驻表头)', () => {
    const detail = makeDetail();
    seed(detail);
    const wrapper = mount(TaskStatusPanel, {
      props: { detail, running: false },
      slots: { modes: '<div class="stub-modes">档位</div>' },
    });
    // 三者必须在同一个 sticky 容器内:分开 sticky 只能钉住最上面一块,插槽会随内容滚走
    const sticky = wrapper.find('.sv-task-sticky');
    expect(sticky.exists()).toBe(true);
    expect(sticky.find('.sv-task-head').exists()).toBe(true);
    expect(sticky.find('.sv-task-status-line').exists()).toBe(true);
    expect(wrapper.find('.sv-task-sticky-modes .stub-modes').exists()).toBe(true);
  });

  it('TaskStatusPanel:未传 modes 插槽时不渲染空的档位行(空占位会白吃一段高度)', () => {
    const detail = makeDetail();
    seed(detail);
    const wrapper = mount(TaskStatusPanel, { props: { detail, running: false } });
    expect(wrapper.find('.sv-task-sticky-modes').exists()).toBe(false);
  });

  it('TaskStatusPanel:删除走 useTaskActions 的确认与 store.deleteTask', async () => {
    const detail = makeDetail();
    const store = seed(detail);
    store.deleteTask = vi.fn().mockResolvedValue(undefined);
    const wrapper = mount(TaskStatusPanel, { props: { detail, running: false } });
    await wrapper.find('button[title="删除任务"]').trigger('click');
    await flushPromises();
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining('拆分后的任务'));
    expect(store.deleteTask).toHaveBeenCalledWith('t1');
  });

  it('TaskStatusPanel:AUTHTIER-L2 allowlist 策略下显示受白名单限制提示,其他策略不显示', async () => {
    const detail = makeDetail({}, { tool_authorization: 'auto', status: 'running' });
    const store = seed(detail);
    store.taskToolPolicy = 'allowlist';
    store.taskToolAllowlist = ['fs_read', 'fs_grep'];
    const wrapper = mount(TaskStatusPanel, { props: { detail, running: true } });
    expect(wrapper.text()).toContain('授权：自动');
    expect(wrapper.text()).toContain('受白名单限制（仅 2 个工具）');

    store.taskToolPolicy = 'deny_dangerous';
    await flushPromises();
    expect(wrapper.text()).not.toContain('受白名单限制');
  });

  it('TaskFlowBindPanel:custom 非运行态给入口,点击展开内联入选区', async () => {
    const detail = makeDetail({}, { task_mode: 'custom', status: 'done' });
    const store = seed(detail);
    store.agentFlowLibrary = { current_flow_id: null, flows: [] };
    const wrapper = mount(TaskFlowBindPanel, { props: { detail } });
    const entry = wrapper.find('button[title^="改绑本任务执行的流程"]');
    expect(entry.exists()).toBe(true);
    await entry.trigger('click');
    expect(wrapper.find('.sv-task-flow-bind-panel').exists()).toBe(true);
    expect(wrapper.text()).toContain('流程库为空');
  });

  it('TaskFlowBindPanel:进行中不给入口', () => {
    const detail = makeDetail({}, { task_mode: 'custom', status: 'running' });
    seed(detail);
    const wrapper = mount(TaskFlowBindPanel, { props: { detail } });
    expect(wrapper.find('.sv-task-flow-bind').exists()).toBe(false);
  });

  it('TaskFlowBindPanel:RTSPLIT-R1 改绑面板隐藏纯 roleplay 流程,保留 task 与通用流程', async () => {
    const detail = makeDetail({}, { task_mode: 'custom', status: 'done' });
    const store = seed(detail);
    store.agentFlowLibrary = {
      current_flow_id: 'builtin-coordination',
      flows: [
        { id: 'builtin-coordination', name: '文学创作协调流程', enabled: true, steps: [], mode_scope: 'roleplay' },
        { id: 'builtin-task-general', name: '通用任务执行流程', enabled: true, steps: [], mode_scope: 'task' },
        { id: 'builtin-research-demo', name: '多路调研示范流程', enabled: true, steps: [] },
      ],
    };
    const wrapper = mount(TaskFlowBindPanel, { props: { detail } });
    await wrapper.find('button[title^="改绑本任务执行的流程"]').trigger('click');
    const panelText = wrapper.find('.sv-task-flow-bind-panel').text();
    expect(panelText).not.toContain('文学创作协调流程');
    expect(panelText).toContain('通用任务执行流程');
    expect(panelText).toContain('多路调研示范流程');
  });

  it('TaskApprovalPanel:planned 态渲染批准区,批准调用 store.approveTask', async () => {
    const plan: TaskStep[] = [{ name: '第一步', goal: '做调研', status: 'pending', result: '' }];
    const detail = makeDetail({}, { task_mode: 'plan', status: 'planned', plan });
    const store = seed(detail);
    store.approveTask = vi.fn().mockResolvedValue(undefined);
    const wrapper = mount(TaskApprovalPanel, { props: { detail } });
    expect(wrapper.text()).toContain('计划待批准');
    expect(wrapper.text()).toContain('与规划器对话');
    const approve = wrapper.findAll('button').find((b) => b.text().includes('批准执行'));
    expect(approve).toBeTruthy();
    if (!approve) throw new Error('批准按钮应存在');
    await approve.trigger('click');
    await flushPromises();
    expect(store.approveTask).toHaveBeenCalledWith('t1', undefined, 'approved_plan');
  });

  it('TaskApprovalPanel:非 planned 态整块不渲染', () => {
    const detail = makeDetail({}, { status: 'running' });
    seed(detail);
    const wrapper = mount(TaskApprovalPanel, { props: { detail } });
    expect(wrapper.find('.sv-task-approve').exists()).toBe(false);
  });

  it('TaskExecutionPanel:team 空轨迹降级档 1 → 分工卡 + 计划步骤 + 流式文本都可见', async () => {
    const plan: TaskStep[] = [
      { name: '【主Agent-1】调研', goal: '调研', status: 'done', result: '**调研完成**' },
      { name: '【主Agent-2】撰写', goal: '撰写', status: 'running', result: '' },
    ];
    const detail = makeDetail({}, { task_mode: 'team', status: 'running', plan });
    const store = seed(detail);
    store.liveBuffers = new Map([['step:1', '正在写出第一段']]);
    // 默认档是 full,但该任务没有轨迹(旧任务 / 无工具循环)→ 降级到档 1 布局
    const wrapper = mount(TaskExecutionPanel, { props: { detail } });
    expect(wrapper.text()).toContain('主 Agent 分工');
    expect(wrapper.text()).toContain('【主Agent-1】');
    expect(wrapper.find('.sv-task-step-result').html()).toContain('<strong>');
    expect(wrapper.text()).toContain('本任务没有可展示的执行轨迹');
    // team 模式档 1 不渲染「计划步骤」区（与分工卡互斥）
    expect(wrapper.text()).not.toContain('计划步骤');
    // 流式块在 TaskTranscript 内,三档都保留(它是活动指示)
    expect(wrapper.find('.sv-task-live-text').text()).toContain('正在写出第一段');
  });

  it('TaskExecutionPanel:solo 模式渲染调用情况入口与计划步骤', () => {
    const plan: TaskStep[] = [{ name: '第一步', goal: '做调研', status: 'done', result: '已完成' }];
    const detail = makeDetail({}, { task_mode: 'solo', status: 'done', plan });
    seed(detail);
    // 空轨迹 → 降级档 1,计划步骤区可见
    const wrapper = mount(TaskExecutionPanel, { props: { detail } });
    expect(wrapper.text()).toContain('查看调用情况');
    expect(wrapper.text()).toContain('计划步骤');
  });

  it('TaskExecutionPanel:档位覆盖与默认档都参与步骤视图判定(与 TaskTranscript 同一函数)', () => {
    const plan: TaskStep[] = [
      { name: '【主Agent-1】调研', goal: '调研', status: 'done', result: '成果' },
    ];
    const detail = makeDetail({}, { task_mode: 'team', status: 'running', plan });
    // 三个场景共用同一测试函数:轨迹与档位是**模块级**状态(跨 pinia 实例),
    // 每个场景都必须显式复位,否则上一个场景写的覆盖键会让下一个场景走错分支。
    const reset = () => {
      memStorage.clear();
      resetTaskTraceForTest();
    };

    // ① 有轨迹 + 任务覆盖为档 1 → 步骤视图(分工卡出)
    reset();
    let store = seed(detail);
    store.taskTrace = [traceRow(1)];
    store.setTaskTranscriptMode('legacy');
    let wrapper = mount(TaskExecutionPanel, { props: { detail } });
    expect(wrapper.text()).toContain('主 Agent 分工');

    // ② 有轨迹 + 未覆盖 + 默认档为档 2 → 时间线视图(分工卡不出)
    reset();
    store = seed(detail);
    store.taskTrace = [traceRow(1)];
    wrapper = mount(TaskExecutionPanel, { props: { detail } });
    expect(wrapper.text()).not.toContain('主 Agent 分工');

    // ③ 未覆盖 + 默认档为档 2 + 轨迹为空 → 降级,分工卡回来
    reset();
    seed(detail);
    wrapper = mount(TaskExecutionPanel, { props: { detail } });
    expect(wrapper.text()).toContain('主 Agent 分工');
  });

  it('TaskResultPanel:成果汇总/交付校验/文件变更/对话记录/追加指令全集', () => {
    const detail = makeDetail(
      {
        messages: [
          { id: 'm1', task_id: 't1', role: 'user', kind: 'goal', content: '目标', created_at: '' },
          { id: 'm2', task_id: 't1', role: 'assistant', kind: 'result', content: '**产出**', created_at: '' },
        ],
      },
      { status: 'done', task_mode: 'team', result: '主体成果\n\n## 审计结论\n审计通过' },
    );
    seed(detail);
    const wrapper = mount(TaskResultPanel, { props: { detail } });
    expect(wrapper.text()).toContain('成果汇总');
    expect(wrapper.text()).toContain('交付校验');
    expect(wrapper.text()).toContain('文件变更');
    expect(wrapper.text()).toContain('对话记录');
    expect(wrapper.text()).toContain('追加指令');
    expect(wrapper.html()).toContain('<strong>产出</strong>');
  });

  it('TaskResultPanel:执行中追加输入框禁用并给出下一步提示', () => {
    const detail = makeDetail({}, { status: 'running' });
    seed(detail);
    const wrapper = mount(TaskResultPanel, { props: { detail } });
    const textarea = wrapper.find('.sv-task-followup textarea');
    expect((textarea.element as HTMLTextAreaElement).disabled).toBe(true);
    expect(wrapper.text()).toContain('任务执行中');
  });

  it('TaskStatusPanel:planned 态展示去审批，终态展示重跑并二次确认', async () => {
    const planned = makeDetail({}, { status: 'planned', task_mode: 'plan' });
    seed(planned);
    const wPlanned = mount(TaskStatusPanel, { props: { detail: planned, running: false } });
    expect(wPlanned.text()).toContain('去审批');
    expect(wPlanned.find('button[title="执行(重新)此任务"]').exists()).toBe(false);

    const done = makeDetail({}, { status: 'done', task_mode: 'solo' });
    const store = seed(done);
    store.runTask = vi.fn().mockResolvedValue(undefined);
    const wDone = mount(TaskStatusPanel, { props: { detail: done, running: false } });
    const rerun = wDone.findAll('button').find((b) => b.text().includes('重跑'));
    expect(rerun).toBeTruthy();
    await rerun?.trigger('click');
    await flushPromises();
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining('从头重新执行'));
    expect(store.runTask).toHaveBeenCalledWith('t1');
  });

  it('TaskBoardEmpty:渲染空态与执行设置,按钮打开侧栏', async () => {
    setActivePinia(createPinia());
    const store = useAppStore();
    store.taskRunMode = 'custom';
    store.taskFlowId = 'f1';
    store.agentFlowLibrary = { current_flow_id: 'f1', flows: [{ id: 'f1', name: '我的流程', enabled: true, steps: [] }] };
    store.openSidebar = vi.fn();
    const wrapper = mount(TaskBoardEmpty);
    expect(wrapper.text()).toContain('把目标交给 Kedai');
    expect(wrapper.text()).toContain('我的流程');
    await wrapper.find('.sv-task-start-actions button').trigger('click');
    expect(store.openSidebar).toHaveBeenCalled();
  });

  it('TaskBoardEmpty:居中发起台可直接创建并执行任务', async () => {
    setActivePinia(createPinia());
    const store = useAppStore();
    store.createTask = vi.fn().mockResolvedValue({ id: 't-new' });
    store.runTask = vi.fn().mockResolvedValue(undefined);
    const wrapper = mount(TaskBoardEmpty);
    const ta = wrapper.find('.sv-task-hero-input');
    await ta.setValue('重构登录模块');
    await wrapper.find('.sv-task-hero-actions .sv-btn.primary').trigger('click');
    await flushPromises();
    expect(store.createTask).toHaveBeenCalledWith('重构登录模块', undefined, undefined);
    expect(store.runTask).toHaveBeenCalledWith('t-new');
  });

  it('P0-1:TaskStatusPanel 点击「去审批」滚动到真实 .sv-task-approve 且留出 sticky 偏移', async () => {
    const planned = makeDetail({}, { status: 'planned', task_mode: 'plan' });
    seed(planned);
    const host = document.createElement('div');
    document.body.appendChild(host);
    const wStatus = mount(TaskStatusPanel, { props: { detail: planned, running: false }, attachTo: host });
    const wApproval = mount(TaskApprovalPanel, { props: { detail: planned }, attachTo: host });
    const targetEl = wApproval.find('.sv-task-approve').element as HTMLElement;
    const scrollSpy = vi.fn();
    targetEl.scrollIntoView = scrollSpy;
    try {
      const btn = wStatus.findAll('button').find((b) => b.text().includes('去审批'));
      expect(btn).toBeTruthy();
      await btn?.trigger('click');
      expect(scrollSpy).toHaveBeenCalledTimes(1);
      expect(taskApprovalSource).toMatch(/\.sv-task-approve\s*\{[^}]*scroll-margin-top:/);
    } finally {
      wStatus.unmount();
      wApproval.unmount();
      host.remove();
    }
  });

  it('P0-2:TaskBoard 与 TaskExecutionPanel 的 .sv-task-error 不使用负上边距遮挡内容', () => {
    expect(taskBoardSource).not.toMatch(/\.sv-task-error\s*\{[^}]*calc\(-1\s*\*/);
    expect(taskExecutionSource).not.toMatch(/\.sv-task-error\s*\{[^}]*calc\(-1\s*\*/);
  });

  it('P1-1:TaskBoardEmpty 升级为完整可配置主发起台（模式可点切、工作区/执行者可改、记录最近工作区、展示附件错误与清空）', async () => {
    setActivePinia(createPinia());
    const store = useAppStore();
    store.appMode = 'task';
    store.executors = [{ id: 'e1', name: '代码专家', instruction: '', created_at: '', updated_at: '' }];
    store.createTask = vi.fn().mockResolvedValue({ id: 't-hero' });
    store.runTask = vi.fn().mockResolvedValue(undefined);
    store.loadExecutors = vi.fn().mockResolvedValue(undefined);
    const { resetTaskAttachmentsForTest, useTaskAttachments } = await import('../../composables/useTaskAttachments');
    resetTaskAttachmentsForTest();
    const att = useTaskAttachments();
    att.enqueue([new File(['abc'], 'plan.md', { type: 'text/markdown' })]);
    att.enqueue([new File([], 'empty.txt')]); // 触发 lastError

    const wrapper = mount(TaskBoardEmpty);
    await flushPromises();

    // 模式药丸支持点击切换
    const soloBtn = wrapper.findAll('.sv-task-start-mode').find((b) => b.text().includes('单 Agent'));
    expect(soloBtn?.element.tagName).toBe('BUTTON');
    await soloBtn?.trigger('click');
    expect(store.taskRunMode).toBe('solo');

    // 右侧执行设置可就地修改执行者与工作区
    await wrapper.find('.sv-task-start-spec select[title="选择任务执行者"]').setValue('e1');
    await wrapper.find('.sv-task-start-spec .sv-ws-row input').setValue('D:\\hero-ws');

    // 待传附件展示大小、一键清空与 lastError
    expect(wrapper.text()).toContain('plan.md');
    expect(wrapper.text()).toContain('清空附件');
    expect(wrapper.find('.sv-feedback.err').exists()).toBe(true);

    // 底部打开任务面板退化为次级 ghost 入口（不再与主提交争 primary）
    const openBtn = wrapper.find('.sv-task-start-actions button');
    expect(openBtn.classes()).toContain('ghost');
    expect(openBtn.classes()).not.toContain('primary');

    // 创建任务时携带执行者与工作区，并记忆最近工作区
    await wrapper.find('.sv-task-hero-input').setValue('完成重构');
    await wrapper.find('.sv-task-hero-actions .sv-btn.primary').trigger('click');
    await flushPromises();
    expect(store.createTask).toHaveBeenCalledWith('完成重构', 'e1', 'D:\\hero-ws');
    expect(memStorage.get('kedai.taskWorkspace.recent.v1')).toBe(JSON.stringify(['D:\\hero-ws']));
  });

  it('P1-3:TaskApprovalPanel 规划对话支持 Ctrl+Enter 发送且失败时发非阻塞 toast', async () => {
    const { resetFeedbackState, useFeedbackState } = await import('../../composables/useFeedback');
    resetFeedbackState();
    const plan: TaskStep[] = [{ name: '第一步', goal: '做调研', status: 'pending', result: '' }];
    const detail = makeDetail({}, { task_mode: 'plan', status: 'planned', plan });
    const store = seed(detail);
    store.planChatTask = vi.fn().mockRejectedValueOnce(new Error('服务繁忙'));
    const wrapper = mount(TaskApprovalPanel, { props: { detail } });
    const ta = wrapper.find('.sv-task-plan-chat textarea');
    await ta.setValue('补充竞品对比');
    await ta.trigger('keydown', { key: 'Enter', ctrlKey: true });
    await flushPromises();
    expect(store.planChatTask).toHaveBeenCalledWith('t1', '补充竞品对比');
    expect(alert).not.toHaveBeenCalled();
    expect(useFeedbackState().toasts.value.some((t) => t.message.includes('修订失败'))).toBe(true);
    resetFeedbackState();
  });
});
