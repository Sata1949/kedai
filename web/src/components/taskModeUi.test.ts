import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createSSRApp, h, type Component } from 'vue';
import { renderToString } from 'vue/server-renderer';
import { createPinia, setActivePinia, type Pinia } from 'pinia';
import { useTaskStore } from '../stores/task';
import { useGenSettingsStore } from '../stores/genSettings';
import { useUiPrefsStore } from '../stores/uiPrefs';
import TaskBoard from './TaskBoard.vue';
import TaskModeSelect from './TaskModeSelect.vue';
import type { AgentFlowConfig, AgentFlowLibrary, TaskDetail, TaskRecord, TaskRunMode, TaskStep, TaskStatus } from '../api';

// 批次 4 六模式 UI 冒烟测试:项目无 jsdom / @vue/test-utils,沿用 settingsSections.test.ts 的
// SSR 模式(createSSRApp + renderToString)。SSR 不触发 onMounted,组件不发请求;
// 此处验证「渲染不炸 + 关键文案/结构存在」(批准区、分工卡、审计结论卡、模式选择器)。
// 注:Sidebar 引用的 /logo.png 静态资源在 vitest 下无法解析,故「下达目标」区的
// 模式选择器抽为 TaskModeSelect.vue 独立冒烟(Sidebar 内联渲染该组件)。

// node 环境无 localStorage,而 store 初始化即访问(appMode / taskRunMode / 渲染偏好等),补内存桩
const memStorage = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (k: string) => memStorage.get(k) ?? null,
  setItem: (k: string, v: string) => void memStorage.set(k, String(v)),
  removeItem: (k: string) => void memStorage.delete(k),
  clear: () => memStorage.clear(),
  key: (i: number) => [...memStorage.keys()][i] ?? null,
  get length() { return memStorage.size; },
});

function makeTask(status: TaskStatus, mode: TaskRunMode, plan: TaskStep[] = [], result = ''): TaskRecord {
  return {
    id: 't1',
    title: '调研并撰写季度报告',
    status,
    plan,
    result,
    error: '',
    task_mode: mode,
    created_at: '2026-08-29T00:00:00.000Z',
    updated_at: '2026-08-29T00:00:00.000Z',
  };
}

function makeDetail(task: TaskRecord): TaskDetail {
  return { task, subtasks: [], usage_total: { prompt_tokens: 0, completion_tokens: 0, reasoning_tokens: 0 } };
}

/** 快照闭包里的流程(只有 id/name 参与对比徽标的重算) */
function flowCfg(id: string, name: string): AgentFlowConfig {
  return { id, name, enabled: true, steps: [] };
}

/** 以 pinia 上下文 SSR 渲染组件为 HTML 字符串;seed 在渲染前对 task store 播种状态 */
async function render(comp: Component, seed?: (pinia: Pinia) => void): Promise<string> {
  const pinia = createPinia();
  setActivePinia(pinia);
  seed?.(pinia);
  const app = createSSRApp({ render: () => h(comp) });
  app.use(pinia);
  return renderToString(app);
}

/** 播种当前任务详情(选中态;供 TaskBoard 渲染) */
function seedCurrentTask(pinia: Pinia, detail: TaskDetail): void {
  void pinia;
  const task = useTaskStore();
  task.currentTask = detail;
  task.currentTaskId = detail.task.id;
}

beforeEach(() => {
  memStorage.clear();
});

describe('TaskBoard 批次 4:plan 模式批准区', () => {
  it('status=planned 时渲染批准区(批准执行 / 修改后批准 / 放弃)与模式徽标', async () => {
    const plan: TaskStep[] = [
      { name: '搜集资料', goal: '收集季度数据', status: 'pending', result: '' },
      { name: '撰写正文', goal: '输出报告初稿', status: 'pending', result: '' },
    ];
    const html = await render(TaskBoard, (p) => seedCurrentTask(p, makeDetail(makeTask('planned', 'plan', plan))));
    expect(html).toContain('计划待批准');
    expect(html).toContain('批准执行');
    expect(html).toContain('修改后批准');
    expect(html).toContain('放弃');
    expect(html).toContain('待批准');
    expect(html).toContain('模式：先规划后批准');
    // 计划步骤仍展示(供批准前审阅)
    expect(html).toContain('搜集资料');
  });

  it('planned 状态完整显示计划清单:步骤名 + 目标(批准前可审阅计划内容)', async () => {
    const plan: TaskStep[] = [
      { name: '搜集资料', goal: '收集季度数据与竞品信息', status: 'pending', result: '' },
      { name: '撰写正文', goal: '输出 2000 字报告初稿', status: 'pending', result: '' },
    ];
    const html = await render(TaskBoard, (p) => seedCurrentTask(p, makeDetail(makeTask('planned', 'plan', plan))));
    expect(html).toContain('计划待批准');
    // 目标文本必须渲染(实测反馈「不显示最终计划」的回归锁定:旧渲染只出步骤名)
    expect(html).toContain('收集季度数据与竞品信息');
    expect(html).toContain('输出 2000 字报告初稿');
    expect(html).toContain('sv-task-step-goal');
  });

  it('非 planned 状态不渲染批准区', async () => {
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'plan'))),
    );
    expect(html).not.toContain('计划待批准');
  });
});

describe('TaskBoard plan 模式：批准后/完成后计划清单持续可见(实测回归)', () => {
  const planBase: TaskStep[] = [
    { name: '搜集资料', goal: '收集季度数据', status: 'pending', result: '' },
    { name: '撰写正文', goal: '输出报告初稿', status: 'pending', result: '' },
  ];

  it('running:步骤状态徽标(done/running)与已完成步骤 result 实时反映', async () => {
    const plan: TaskStep[] = [
      { ...planBase[0], status: 'done', result: '资料摘要:三季度销量环比上升' },
      { ...planBase[1], status: 'running' },
    ];
    const html = await render(TaskBoard, (p) => seedCurrentTask(p, makeDetail(makeTask('running', 'plan', plan))));
    expect(html).toContain('计划步骤');
    expect(html).not.toContain('计划待批准');
    // 每步状态徽标
    expect(html).toContain('已完成');
    expect(html).toContain('执行中');
    // 已完成步骤的 result 与目标同屏
    expect(html).toContain('资料摘要:三季度销量环比上升');
    expect(html).toContain('输出报告初稿');
  });

  it('done:计划清单(全部 done + 各步 result)与成果汇总并存,互不顶掉', async () => {
    const plan: TaskStep[] = [
      { ...planBase[0], status: 'done', result: '资料摘要……' },
      { ...planBase[1], status: 'done', result: '初稿……' },
    ];
    // 实跑问题 1:「成果汇总」卡默认收起,断言其内容前先打开开关(持久化偏好)
    memStorage.set('kedai.task-result-summary.v1', '1');
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('done', 'plan', plan, '最终成果:完整季度报告'))),
    );
    expect(html).toContain('计划步骤');
    expect(html).toContain('资料摘要……');
    expect(html).toContain('初稿……');
    expect(html).toContain('成果汇总');
    expect(html).toContain('最终成果:完整季度报告');
  });

  it('partial:失败步骤(error + 错误文本)保留在清单中,部分成果照常显示', async () => {
    const plan: TaskStep[] = [
      { ...planBase[0], status: 'done', result: '资料摘要……' },
      { ...planBase[1], status: 'error', result: '模型超时,该步未完成' },
    ];
    memStorage.set('kedai.task-result-summary.v1', '1');
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('partial', 'plan', plan, '部分成果:仅有资料摘要'))),
    );
    expect(html).toContain('计划步骤');
    expect(html).toContain('出错');
    expect(html).toContain('模型超时,该步未完成');
    expect(html).toContain('成果汇总');
    expect(html).toContain('部分成果:仅有资料摘要');
  });

  it('partial:任务级 error 原因在状态行可见(实跑问题 2:不再只显示黄标不说话)', async () => {
    const task = {
      ...makeTask('partial', 'team', [], '成果正文\n\n## 审计结论\n审计未通过'),
      error: '审计/终审未通过,未达交付标准(详见「审计结论」)',
    };
    const html = await render(TaskBoard, (p) => seedCurrentTask(p, makeDetail(task)));
    expect(html).toContain('部分完成');
    expect(html).toContain('审计/终审未通过,未达交付标准(详见「审计结论」)');
  });
});

describe('TaskBoard 批次 4:team 模式分工卡与审计结论', () => {
  it('按「【主Agent-N】」前缀分组为分工卡;result 尾部「## 审计结论」单独成卡', async () => {
    const plan: TaskStep[] = [
      { name: '【主Agent-1】搜集资料', goal: '收集数据', status: 'done', result: '' },
      { name: '【主Agent-2】撰写正文', goal: '输出初稿', status: 'done', result: '' },
      { name: '汇总成果', goal: '合并产出', status: 'done', result: '' },
    ];
    const task = makeTask('done', 'team', plan, '季度报告正文\n\n## 审计结论\n两位主 Agent 产出一致,审计通过。');
    const html = await render(TaskBoard, (p) => seedCurrentTask(p, makeDetail(task)));
    expect(html).toContain('主 Agent 分工');
    expect(html).toContain('【主Agent-1】');
    expect(html).toContain('【主Agent-2】');
    // 无前缀步骤归入未分工组;卡内步骤名不再重复前缀
    expect(html).toContain('未分工');
    expect(html).toContain('汇总成果');
    expect(html).toContain('审计结论');
    expect(html).toContain('模式：团队协作');
  });
});

describe('TaskBoard 批次 4:solo/multi 调用情况入口与 custom 步骤进度', () => {
  it('solo 模式渲染「查看调用情况」入口(面板合并后指向 Agent 面板「调用情况」tab)', async () => {
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'solo'))),
    );
    expect(html).toContain('查看调用情况');
    expect(html).toContain('Agent 面板「调用情况」');
    expect(html).toContain('模式：单 Agent');
  });

  it('custom 模式计划区标题为「流程步骤进度」且带步骤状态徽标', async () => {
    const plan: TaskStep[] = [{ name: '生成草稿', goal: '生成', status: 'done', result: '' }];
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'custom', plan))),
    );
    expect(html).toContain('流程步骤进度');
    expect(html).toContain('已完成');
  });

  it('custom 任务的对比模式徽标:带名单才显示「对比 · 可调用 N 个流程」', async () => {
    // 带名单 → 徽标 + 数量
    const compareTask = makeTask('running', 'custom');
    compareTask.flow_ids = ['f-1', 'f-2'];
    const html = await render(TaskBoard, (p) => seedCurrentTask(p, makeDetail(compareTask)));
    expect(html).toContain('对比 · 可调用 2 个流程');

    // 强制模式(无名单):不显示该徽标
    const forceHtml = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'custom'))),
    );
    expect(forceHtml).not.toContain('对比 · 可调用');

    // 非 custom 模式即使带了字段也不显示(字段只对自定义流程有意义)
    const soloTask = makeTask('running', 'solo');
    soloTask.flow_ids = ['f-1'];
    const soloHtml = await render(TaskBoard, (p) => seedCurrentTask(p, makeDetail(soloTask)));
    expect(soloHtml).not.toContain('对比 · 可调用');
  });

  it('对比徽标按**本轮实际**可调用集显示:快照闭包外的成员被扣掉并把差额一并说明', async () => {
    // 未绑定任务:成员在创建后被删/停用 → 已从快照闭包剔除(后端宽松口径),
    // 旧口径(直接用名单长度)会显示 3 个,与实际可调用的 2 个不符(遗留.md IFW-12 边界 2)
    const task = makeTask('running', 'custom');
    task.flow_ids = ['f-1', 'f-2', 'gone'];
    const detail = makeDetail(task);
    detail.flow_snapshot = {
      root_id: 'root',
      flows: [flowCfg('root', '根流程'), flowCfg('f-1', '甲'), flowCfg('f-2', '乙')],
    };
    const html = await render(TaskBoard, (p) => seedCurrentTask(p, detail));
    expect(html).toContain('对比 · 可调用 2 个流程(名单 3 个,1 个本轮不可用)');
    // 悬停说明列出实际可调用流程名(取不到名才退回 id)
    expect(html).toContain('本轮可调用:甲、乙');
  });

  it('名单含根流程时同样扣掉:徽标数字即运行期实际可调用集', async () => {
    // 未绑定任务 + 跟随当前流程:根是哪一份开跑才定,名单里重复的根流程由运行期扣除
    const task = makeTask('running', 'custom');
    task.flow_ids = ['root', 'f-1'];
    const detail = makeDetail(task);
    detail.flow_snapshot = { root_id: 'root', flows: [flowCfg('root', '根流程'), flowCfg('f-1', '甲')] };
    const html = await render(TaskBoard, (p) => seedCurrentTask(p, detail));
    expect(html).toContain('对比 · 可调用 1 个流程(名单 2 个,1 个本轮不可用)');
  });

  it('custom 模式渲染「查看调用情况」入口(收口批 2026-09-24:此前只给 solo/multi)', async () => {
    // 对比模式花的是真金白银(被调流程 token 已在调用面板单列),却没有入口指引
    const plan: TaskStep[] = [{ name: '生成草稿', goal: '生成', status: 'done', result: '' }];
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'custom', plan))),
    );
    expect(html).toContain('查看调用情况');
    expect(html).toContain('各流程节点调用,对比模式下含被调流程');
  });

  it('solo 入口文案仍指主/子 Agent(纳入 custom 未造成文案漂移)', async () => {
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'solo'))),
    );
    expect(html).toContain('主/子 Agent 调用');
    expect(html).not.toContain('各流程节点调用');
  });

  it('未列入的模式(plan)不渲染该入口', async () => {
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'plan'))),
    );
    expect(html).not.toContain('查看调用情况');
  });

  it('legacy 模式渲染保持现状(无批准区/分工卡/调用面板入口)', async () => {
    const plan: TaskStep[] = [{ name: '步骤一', goal: '目标一', status: 'pending', result: '' }];
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'legacy', plan))),
    );
    expect(html).toContain('计划步骤');
    expect(html).toContain('模式：三段式');
    expect(html).not.toContain('计划待批准');
    expect(html).not.toContain('主 Agent 分工');
    expect(html).not.toContain('查看调用情况面板');
  });
});

describe('TaskBoard 批次 R1:plan 模式最终计划输出', () => {
  it('planned 态:批准区内渲染 result 计划清单(markdown),下方计划步骤区隐藏(视觉去重)', async () => {
    const plan: TaskStep[] = [
      { name: '搜集资料', goal: '收集季度数据', status: 'pending', result: '' },
      { name: '撰写正文', goal: '输出报告初稿', status: 'pending', result: '' },
    ];
    // 批次 R1:planned 态 result = 待批准的计划清单(server-rs task_engine plan 模式写入)
    const result = '计划已产出,共 2 步:\n1. 搜集资料:收集季度数据\n2. 撰写正文:输出报告初稿';
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('planned', 'plan', plan, result))),
    );
    expect(html).toContain('计划待批准');
    expect(html).toContain('计划已产出,共 2 步');
    expect(html).toContain('收集季度数据');
    // result 计划卡与下方步骤区不重复渲染(planned 态步骤全 pending,徽标无信息量)。
    // SSR 会保留模板注释，只看步骤清单的实际 DOM 标记。
    expect(html).not.toContain('class="sv-task-plan-list"');
  });

  it('旧任务:done 态 result 含「## 最终计划」段时仍拆卡(向后兼容,新任务不再产出该段)', async () => {
    const plan: TaskStep[] = [
      { name: '搜集资料', goal: '收集季度数据', status: 'done', result: '资料摘要' },
      { name: '撰写正文', goal: '输出报告初稿', status: 'done', result: '初稿内容' },
    ];
    const result =
      '最终成果:完整季度报告\n\n## 最终计划\n1. 搜集资料(done):资料摘要\n2. 撰写正文(done):初稿内容';
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('done', 'plan', plan, result)));
      // 「成果汇总」卡默认收起(实跑问题 1:与逐轮对话重复),本用例要断言卡内内容。
      // 必须写 store 而不是 localStorage:uiPrefs 的 ref 只在 store **首次创建**时读一次
      // localStorage,之后再改无效——此前本用例是靠「同文件更早的用例已建过 store 且当时
      // memStorage 被设过」偶然通过的。TMSHOW-2 调整组件树后初始化顺序变化,这个顺序依赖
      // 就暴露成一条红。显式写 store 消除依赖。
      useUiPrefsStore(p).taskResultSummaryOpen = true;
    });
    expect(html).toContain('成果汇总');
    expect(html).toContain('最终成果');
    // 独立卡标题(section-title div),非 markdown 正文里的 h2
    expect(html).toContain('最终计划</div>');
    expect(html).toContain('资料摘要');
    // 顺序:最终成果卡在上、最终计划卡在下
    expect(html.indexOf('最终成果')).toBeLessThan(html.indexOf('最终计划</div>'));
  });

  it('approve 后过渡窗口:running 态 result 仍持计划清单时不渲染成果卡(终态门控)', async () => {
    const plan: TaskStep[] = [
      { name: '搜集资料', goal: '收集季度数据', status: 'running', result: '' },
    ];
    // approve 后到续跑完成前,result 仍是 planned 态写入的计划清单文本
    const result = '计划已产出,共 1 步:\n1. 搜集资料:收集季度数据';
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('running', 'plan', plan, result))),
    );
    // 精确匹配卡标题 div 收尾:SSR 输出保留模板注释,纯文本断言会被注释文本污染
    expect(html).not.toContain('最终成果</div>');
    expect(html).not.toContain('最终计划</div>');
    // 步骤区照常显示执行进度
    expect(html).toContain('class="sv-task-plan-list"');
  });
});

describe('TaskBoard 提交 2:部分成果兜底展示(失败/取消不再藏起已完成的工作)', () => {
  const plan: TaskStep[] = [
    { name: '步骤一', goal: '写第一段', status: 'done', result: '已完成产出' },
    { name: '步骤二', goal: '写第二段', status: 'error', result: '返回空内容(finish_reason=length)' },
  ];
  const salvageResult = '## 步骤一\n\n已完成产出\n\n> 未完成的步骤:步骤二';

  it('error 态 result 非空:渲染成果汇总卡 + 「任务未完成」标注', async () => {
    memStorage.set('kedai.task-result-summary.v1', '1');
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('error', 'legacy', plan, salvageResult))),
    );
    // 卡标记类唯一标识成果汇总卡(纯文本断言会被模板注释污染)
    expect(html).toContain('sv-task-summary-toggle');
    expect(html).toContain('任务未完成,以下为已完成部分的成果');
    expect(html).toContain('已完成产出');
  });

  it('ended 态 result 非空:同样渲染并标注(取消不再丢已完成步骤的产出)', async () => {
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('ended', 'legacy', plan, salvageResult))),
    );
    expect(html).toContain('sv-task-summary-toggle');
    expect(html).toContain('任务未完成,以下为已完成部分的成果');
  });

  it('error 态 result 为空:不渲染成果卡、无标注(不造假成果)', async () => {
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('error', 'legacy', plan, ''))),
    );
    expect(html).not.toContain('sv-task-summary-toggle');
    expect(html).not.toContain('任务未完成,以下为已完成部分的成果');
    // 计划步骤区照常显示各步状态(失败原因在步骤 result 里)
    expect(html).toContain('class="sv-task-plan-list"');
  });

  it('planned 态 result 持计划清单时不渲染成果卡(批次 R1 门控未被放宽抹掉)', async () => {
    const pendingPlan: TaskStep[] = [
      { name: '搜集资料', goal: '收集季度数据', status: 'pending', result: '' },
    ];
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, makeDetail(makeTask('planned', 'plan', pendingPlan, '计划已产出,共 1 步:'))),
    );
    expect(html).not.toContain('sv-task-summary-toggle');
  });
});

describe('TaskModeSelect 批次 4:六档模式选择器(Sidebar「下达目标」区)', () => {
  it('渲染六档执行模式选项,v-model 绑定 store.taskRunMode', async () => {
    const html = await render(TaskModeSelect, (p) => {
      void p;
      useTaskStore().taskRunMode = 'team';
    });
    expect(html).toContain('模式：三段式（默认）');
    expect(html).toContain('模式：单 Agent');
    expect(html).toContain('模式：多 Agent');
    expect(html).toContain('模式：先规划后批准');
    expect(html).toContain('模式：团队协作');
    expect(html).toContain('模式：自定义流程');
    // 绑定生效:当前选中值落在 team 选项上
    expect(html).toMatch(/value="team"[^>]*selected|selected[^>]*value="team"/);
  });
});

describe('TaskBoard 批次 R4:「正在生成」流式块', () => {
  it('liveBuffers 非空时渲染流式块(纯文本 + 光标类),缓冲为空不渲染', async () => {
    // 运行中任务 + 流式缓冲 → 块出现,含攒批文本与流式光标类
    let html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('running', 'legacy')));
      useTaskStore().liveBuffers = new Map([['step:0', '正在流出的正文第一段']]);
    });
    expect(html).toContain('正在生成');
    expect(html).toContain('正在流出的正文第一段');
    expect(html).toContain('sv-stream-cursor');

    // 流式期间纯文本:markdown 标记原样显示,绝不渲染为 HTML(防每 token 重跑 renderMarkdown)
    html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('running', 'legacy')));
      useTaskStore().liveBuffers = new Map([['agent:', '**加粗**标记']]);
    });
    expect(html).toContain('**加粗**标记');
    expect(html).not.toContain('<strong>');

    // 缓冲清空(llm_call 落库对齐后)→ 块消失,权威文本由计划/成果区 markdown 接管
    html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('running', 'legacy')));
      useTaskStore().liveBuffers = new Map();
    });
    expect(html).not.toContain('sv-task-live');
  });

  it('多缓冲(team 并行)时带 key 前缀区分各调用(标签中文化,不裸露内部 key)', async () => {
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('running', 'team')));
      useTaskStore().liveBuffers = new Map([
        ['agent:0', '甲主的产出'],
        ['agent:1', '乙主的产出'],
      ]);
    });
    expect(html).toContain('甲主的产出');
    expect(html).toContain('乙主的产出');
    // 前缀 = 中文阶段标签 + 该主 agent 的步骤下标(遗留.md IFW-7③):
    // 两条缓冲仍可区分,而用户看到的是「主Agent #1 / #2」而非内部 key
    expect(html).toContain('【主Agent #1】');
    expect(html).toContain('【主Agent #2】');
    expect(html).not.toContain('【agent:0】');
    expect(html).not.toContain('【agent:1】');
  });
});

// ==================== 2026-09-10 六模式实跑修复:F7 子任务区去重 ====================

/** 带子任务的详情(legacy 的 subtasks 与 plan 步骤同源;multi 为子 agent 记录) */
function detailWithSubtasks(task: TaskRecord): TaskDetail {
  return {
    task,
    subtasks: [
      {
        id: 'st1',
        task_id: task.id,
        name: '开场白',
        instruction: '写开场白',
        status: 'done',
        result: '开场白成果',
        error: '',
        created_at: '2026-08-29T00:00:00.000Z',
        updated_at: '2026-08-29T00:00:00.000Z',
        finished_at: '2026-08-29T00:00:00.000Z',
      },
    ],
    usage_total: { prompt_tokens: 0, completion_tokens: 0, reasoning_tokens: 0 },
  };
}

describe('TaskBoard F7:legacy 子任务区去重', () => {
  const plan: TaskStep[] = [
    { name: '搜集资料', goal: '收集数据', status: 'done', result: '摘要' },
  ];

  it('legacy:子任务区不渲染(与计划步骤同源重复),计划步骤区保留', async () => {
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, detailWithSubtasks(makeTask('done', 'legacy', plan))),
    );
    expect(html).not.toContain('子任务执行');
    // 计划步骤区仍在(信息以该区为准)
    expect(html).toContain('计划步骤');
    expect(html).toContain('搜集资料');
  });

  it('multi:子任务区照常渲染(子 agent 记录,不与计划步骤重复)', async () => {
    const html = await render(TaskBoard, (p) =>
      seedCurrentTask(p, detailWithSubtasks(makeTask('done', 'multi'))),
    );
    expect(html).toContain('子任务执行');
    expect(html).toContain('开场白');
  });
});

// ==================== 运行态节点徽标(遗留.md IFW-5)====================

/** 二维流程库:两源 → 合并(严格 + 显式成果) */
function seedFlowLib(library: AgentFlowLibrary | null): void {
  useGenSettingsStore().agentFlowLibrary = library;
}

/**
 * 抽出 HTML 里全部节点徽标的 kind 类(按出现顺序)。
 * 渲染形态是 `<span class="<kind> sv-tag sm flow-node-tag">`(Vue 把 `:class` 的动态值
 * 排在静态 class 之前),故按整段 class 属性匹配,不依赖类名顺序之外的写法。
 */
function nodeBadgeKinds(html: string): string[] {
  return [...html.matchAll(/class="([^"]*flow-node-tag[^"]*)"/g)].map((m) =>
    m[1].split(/\s+/).find((c) => c !== 'sv-tag' && c !== 'sm' && c !== 'flow-node-tag') ?? '',
  );
}

function badgeLib(): AgentFlowLibrary {
  return {
    current_flow_id: 'f1',
    flows: [
      {
        id: 'f1',
        name: '主流程',
        enabled: true,
        steps: [
          { id: 'n-a', name: '起头', enabled: true, goal: 'g', action: 'direct', generates: true },
          { id: 'n-b', name: '收尾', enabled: true, goal: 'g', action: 'direct', generates: true, kind: 'strict', is_output: true, inputs: ['n-a'] },
        ],
      },
    ],
  };
}

describe('TaskBoard 流程步骤的节点徽标(IFW-5)', () => {
  it('custom 任务按 node_id 对回节点,显示层级/档位/成果', async () => {
    const plan: TaskStep[] = [
      { name: '起头', goal: 'g', status: 'done', result: '', node_id: 'n-a' },
      { name: '收尾', goal: 'g', status: 'running', result: '', node_id: 'n-b' },
    ];
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('running', 'custom', plan)));
      seedFlowLib(badgeLib());
    });
    expect(html).toContain('流程步骤进度');
    // 四类徽标文案都在,且 kind 类真拼进了 class 属性(kindBadges 抽的是类名;
    // 只断言文案会漏掉「kind 没上去 → 样式不生效」)
    expect(html).toContain('第 1 层');
    expect(html).toContain('第 2 层');
    expect(html).toContain('严格');
    expect(nodeBadgeKinds(html)).toEqual(['level', 'level', 'strict', 'out']);
  });

  it('node_id 对不上(节点已删除)时不显示任何编排徽标', async () => {
    const plan: TaskStep[] = [
      { name: '幽灵步', goal: 'g', status: 'done', result: '', node_id: 'gone' },
    ];
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('done', 'custom', plan)));
      seedFlowLib(badgeLib());
    });
    expect(html).toContain('流程步骤进度');
    // 按徽标 class 断言,而不是页面上的任意文案(「最终成果」区块标题也含「成果」二字)
    expect(nodeBadgeKinds(html)).toEqual([]);
  });

  it('旧任务没有 node_id(且流程库未加载)时零噪音:只有状态徽标', async () => {
    const plan: TaskStep[] = [
      { name: '旧步骤', goal: 'g', status: 'done', result: '' },
    ];
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('done', 'custom', plan)));
      seedFlowLib(null);
    });
    expect(html).toContain('流程步骤进度');
    expect(nodeBadgeKinds(html)).toEqual([]);
  });

  it('非 custom 模式即便带了 node_id 也不显示(徽标属流程专属)', async () => {
    const plan: TaskStep[] = [
      { name: '步骤一', goal: 'g', status: 'done', result: '', node_id: 'n-a' },
    ];
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('done', 'solo', plan)));
      seedFlowLib(badgeLib());
    });
    expect(html).toContain('计划步骤');
    expect(nodeBadgeKinds(html)).toEqual([]);
  });

  // ===== 二维批次 5a:徽标与流程名改读**任务快照**(收口裁定 19 的连带口径)=====

  /** 带绑定与快照的任务详情(计划行 node_id 指向 `badgeLib` 的节点) */
  function boundDetail(plan: TaskStep[], snapshotFlows = badgeLib().flows): TaskDetail {
    const detail = makeDetail(makeTask('done', 'custom', plan));
    detail.task.flow_id = 'f1';
    detail.flow_snapshot = { root_id: 'f1', flows: snapshotFlows };
    return detail;
  }

  const boundPlan: TaskStep[] = [
    { name: '起头', goal: 'g', status: 'done', result: '', node_id: 'n-a' },
    { name: '收尾', goal: 'g', status: 'done', result: '', node_id: 'n-b' },
  ];

  it('快照优先:当前库已换成另一份流程,徽标仍按快照对齐', async () => {
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, boundDetail(boundPlan));
      // 当前库指向另一份流程(节点 id 全不同):读当前库的话一个徽标都对不上
      seedFlowLib({
        current_flow_id: 'f9',
        flows: [
          {
            id: 'f9',
            name: '另一份流程',
            enabled: true,
            steps: [
              { id: 'x', name: '别处节点', enabled: true, goal: 'g', action: 'direct', generates: true, is_output: true },
            ],
          },
        ],
      });
    });
    expect(nodeBadgeKinds(html)).toEqual(['level', 'level', 'strict', 'out']);
    expect(html).toContain('第 2 层');
    // 流程名同样取自快照(读当前库会显示「另一份流程」)
    expect(html).toContain('流程：主流程');
  });

  it('快照在手时不需要流程库(库未加载照常出徽标与流程名)', async () => {
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, boundDetail(boundPlan));
      seedFlowLib(null);
    });
    expect(nodeBadgeKinds(html)).toEqual(['level', 'level', 'strict', 'out']);
    expect(html).toContain('流程：主流程');
  });

  it('无快照的旧任务回退当前流程库(本批之前的降级路径保留)', async () => {
    const html = await render(TaskBoard, (p) => {
      seedCurrentTask(p, makeDetail(makeTask('done', 'custom', boundPlan)));
      seedFlowLib(badgeLib());
    });
    expect(nodeBadgeKinds(html)).toEqual(['level', 'level', 'strict', 'out']);
    // 未绑定 → 如实显示「跟随当前流程」
    expect(html).toContain('流程：跟随当前流程');
  });
});
