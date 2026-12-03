import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createSSRApp, h, type Component } from 'vue';
import { renderToString } from 'vue/server-renderer';
import { createPinia, setActivePinia } from 'pinia';
import { useApiSettings } from '../../composables/useApiSettings';
import { useConnectionProfiles } from '../../composables/useConnectionProfiles';
import { useDataManager } from '../../composables/useDataManager';
import { useTaskStore } from '../../stores/task';
import { useGenSettingsStore } from '../../stores/genSettings';
import ConnectionProfilesSection from './ConnectionProfilesSection.vue';
import ConnectionSection from './ConnectionSection.vue';
import McpSection from './McpSection.vue';
import CodingBundleSection from './CodingBundleSection.vue';
import LiteraryBundleSection from './LiteraryBundleSection.vue';
import VisionScreenshotSection from './VisionScreenshotSection.vue';
import DataManagementSection from './DataManagementSection.vue';
import AgentSettingsSection from './AgentSettingsSection.vue';
import GenParamsSection from './GenParamsSection.vue';
import UiSection from './UiSection.vue';
import UserPersonaSection from './UserPersonaSection.vue';
import SettingsModal from '../SettingsModal.vue';

// 设置区组件冒烟测试:项目无 jsdom / @vue/test-utils,沿用 CacheHealthPanel.test.ts 的
// SSR 模式(createSSRApp + renderToString)。SSR 不触发 onMounted,因此各 section
// 的数据加载不会真正发请求;此处只验证「渲染不炸 + 关键文案存在 + show 开关生效」。

// node 环境无 localStorage,而 store 初始化即访问(HTML 渲染记忆 / 脚本授权存储),补内存桩
const memStorage = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (k: string) => memStorage.get(k) ?? null,
  setItem: (k: string, v: string) => void memStorage.set(k, String(v)),
  removeItem: (k: string) => void memStorage.delete(k),
  clear: () => memStorage.clear(),
  key: (i: number) => [...memStorage.keys()][i] ?? null,
  get length() { return memStorage.size; },
});

/** 以 pinia 上下文 SSR 渲染组件为 HTML 字符串(可传入共享 pinia:组件内部读 store
 *  的用例需要在渲染前设定 appMode 等状态,与 beforeEach 的活动 pinia 必须是同一个) */
async function render(
  comp: Component,
  props: Record<string, unknown> = {},
  pinia?: ReturnType<typeof createPinia>,
): Promise<string> {
  const app = createSSRApp({ render: () => h(comp, props) });
  app.use(pinia ?? createPinia());
  return renderToString(app);
}

/** 剥掉 SSR 输出里的 HTML 注释(dev 模式注释会进 HTML;断言「某块未渲染」时
 *  源码注释里的同名文案会误伤,先剥注释再断言) */
const stripComments = (html: string): string => html.replace(/<!--[\s\S]*?-->/g, '');

/** 连接能力位缺省档(2026-10-02 视觉能力包 D1;fixture 用,具体用例再按需覆盖) */
const noCaps = {
  supports_vision: false,
  supports_structured_output: false,
  supports_prefix_completion: false,
  supports_mid_conversation_system: false,
  image_auto_split: false,
} as const;

beforeEach(() => {
  // composable 在测试直接调用(构造 prop 状态)时需要活动 pinia
  setActivePinia(createPinia());
});

describe('ConnectionSection(后端连接区)', () => {
  it('渲染连接器信息与测试连接按钮(与 ApiSettingsSection 共享壳传入状态)', async () => {
    const state = useApiSettings();
    const html = await render(ConnectionSection, { state });
    expect(html).toContain('后端连接');
    expect(html).toContain('测试连接');
  });

  it('show=false 时根节点 display:none(embedded 模式按 activeSection 切换)', async () => {
    const state = useApiSettings();
    const html = await render(ConnectionSection, { state, show: false });
    expect(html).toMatch(/display:\s*none/);
  });
});

describe('ConnectionProfilesSection(连接配置区)', () => {
  it('渲染连接列表:默认单选 / 密钥掩码占位 / 停用行不可选为默认', async () => {
    const state = useConnectionProfiles();
    state.drafts.value = [
      {
        id: 'c1', name: '主连接', connector_type: 'openai-compatible',
        base_url: 'https://a.example/v1', model: 'ma', api_style: 'chat-completions',
        api_key: '', clearApiKey: false, enabled: true, api_key_masked: '****1111', has_api_key: true,
        ...noCaps,
      },
      {
        id: 'c2', name: '备用', connector_type: 'mock',
        base_url: '', model: '', api_style: 'anthropic',
        api_key: '', clearApiKey: false, enabled: false, api_key_masked: '', has_api_key: false,
        ...noCaps,
      },
    ];
    state.activeIndex.value = 0;
    const html = await render(ConnectionProfilesSection, { state });
    expect(html).toContain('连接配置');
    expect(html).toContain('主连接');
    expect(html).toContain('****1111'); // 密钥只回显掩码
    expect(html).toContain('OpenAI 兼容'); // 类型文案来自 api/labels.ts
    expect(html).toContain('接口格式'); // 方言下拉(接口方言批次)
    expect(html).toContain('Anthropic Messages'); // 方言文案来自 api/labels.ts
    expect(html).toContain('新增连接');
    expect(html).toContain('保存连接配置');
    expect(html).toContain('连接信息全局共享'); // 本批只做配置管理,聊天/任务仍用默认连接
    // 默认连接单选:第一行选中,停用的第二行不可选
    expect(html).toMatch(/id="conn-default-0"[^>]*checked/);
    expect(html).toMatch(/id="conn-default-1"[^>]*disabled/);
  });

  it('show=false 时根节点 display:none(embedded 模式按 activeSection 切换)', async () => {
    const state = useConnectionProfiles();
    const html = await render(ConnectionProfilesSection, { state, show: false });
    expect(html).toMatch(/display:\s*none/);
  });

  it('任务模式渲染「任务模式默认连接」下拉;角色扮演模式不渲染(TM-SET-1)', async () => {
    // 角色扮演:任务模式专属块不得出现(先剥源码注释,防注释同名文案误伤)
    const rpState = useConnectionProfiles();
    const rpHtml = stripComments(await render(ConnectionProfilesSection, { state: rpState }));
    expect(rpHtml).not.toContain('任务模式默认连接');

    // 任务模式:渲染下拉(含「跟随默认连接」项)与回退链说明
    useTaskStore().appMode = 'task';
    const state = useConnectionProfiles();
    state.drafts.value = [
      {
        id: 'c1', name: '主连接', connector_type: 'openai-compatible',
        base_url: 'https://a.example/v1', model: 'ma', api_style: 'chat-completions',
        api_key: '', clearApiKey: false, enabled: true, api_key_masked: '****1111', has_api_key: true,
        ...noCaps,
      },
    ];
    state.taskDefaultConnectionId.value = 'c1';
    const html = stripComments(await render(ConnectionProfilesSection, { state }));
    expect(html).toContain('任务模式默认连接');
    expect(html).toContain('跟随默认连接');
    expect(html).toContain('逐任务');
  });

  it('渲染「模型能力」勾选组:功能项与预留项均在(预留项如实标注「已接入但无消费路径」)', async () => {
    const state = useConnectionProfiles();
    state.addDraft();
    const html = stripComments(await render(ConnectionProfilesSection, { state }));
    expect(html).toContain('模型能力');
    expect(html).toContain('视觉输入');
    expect(html).toContain('大图自动拆分');
    // VISION-L6 收口(2026-10-03):三项预留位接入引擎,唯一仍预留的是前缀续写;
    // tooltip 如实标注「已接入连接构建与指纹,无生成路径」
    expect(html).toContain('预留能力位：已接入连接构建与指纹');
    expect(html).not.toContain('当前版本仅记录');
    // 逐连接三件套(2026-10-03 API 设置补全)进入模板
    expect(html).toContain('测试连接');
    expect(html).toContain('从 API 加载');
  });

  it('勾选能力位写入 patch(布尔全量下发;新建草稿缺省 false)', () => {
    const state = useConnectionProfiles();
    state.addDraft();
    const d = state.drafts.value[0];
    if (!d) throw new Error('addDraft 应产生一行草稿');
    const before = state.buildPatch().connections?.[0];
    expect(before?.supports_vision).toBe(false);
    expect(before?.image_auto_split).toBe(false);
    d.supports_vision = true;
    d.image_auto_split = true;
    const row = state.buildPatch().connections?.[0];
    expect(row?.supports_vision).toBe(true);
    expect(row?.image_auto_split).toBe(true);
    // 仅声明能力位随行全量下发(缺省 false,不被省略)
    expect(row?.supports_structured_output).toBe(false);
    expect(row?.supports_prefix_completion).toBe(false);
    expect(row?.supports_mid_conversation_system).toBe(false);
  });
});

describe('SettingsModal(壳 · 单模式)', () => {
  // IMPHUB 步骤 E:standalone 模态分支已删(生产无入口,原为旧深链接兜底),
  // 壳只保留供 SettingsHub 嵌入的一种形态。
  it('只渲染内容区:无遮罩无头部,首屏分区可见', async () => {
    const html = stripComments(await render(SettingsModal, { activeSection: 'api' }));
    expect(html).toContain('sv-settings-embedded');
    expect(html).not.toContain('sv-modal-mask');
    expect(html).toContain('API 设置');
    expect(html).not.toContain('预设导入 / 导出');
  });

  it('按 activeSection 只显示对应分区,常驻分区由 v-show 隐藏', async () => {
    const html = await render(SettingsModal, { activeSection: 'data' });
    expect(html).toContain('数据管理');
    // 首屏 API 分区同步挂载后常驻,切走时 display:none(不丢编辑态)
    expect(html).toMatch(/display:\s*none/);
  });

  it('装配:MCP 分区挂进壳(懒加载分区首次切到才挂载)', async () => {
    const html = await render(SettingsModal, { activeSection: 'mcp' });
    expect(html).toContain('sv-settings-embedded');
    expect(html).toContain('MCP 服务');
    expect(html).toContain('「重连」即生效');
  });

  it('API 分区含生成参数(2026-11-07 分区合并):连接三段与生成参数同屏', async () => {
    const html = stripComments(await render(SettingsModal, { activeSection: 'api' }));
    // 连接侧(API 设置 / 后端连接 / 生成参数)三块都在同一分区里
    expect(html).toContain('API 设置');
    expect(html).toContain('BASE URL');
    expect(html).toContain('生成参数');
    expect(html).toContain('随机性(Temperature)');
    // 合并后旧的 `model` 分区键不再单独挂载生成参数——它已被重定向到 api
    const viaRetiredKey = stripComments(await render(SettingsModal, { activeSection: 'model' }));
    expect(viaRetiredKey).not.toContain('随机性(Temperature)');
  });

  it('装配:能力包分区按 activeSection 挂载(编码 / 文学;LIT-1)', async () => {
    const coding = await render(SettingsModal, { activeSection: 'coding' });
    expect(coding).toContain('编码能力包');
    const literary = await render(SettingsModal, { activeSection: 'literary' });
    expect(literary).toContain('文学能力包');
  });

  it('装配:提示词注入分区挂进壳(位置4 编辑面唯一入口,废弃楼层位置选择器已删)', async () => {
    const html = stripComments(await render(SettingsModal, { activeSection: 'prompt' }));
    expect(html).toContain('提示词注入');
    expect(html).not.toContain('对话开头');
    expect(html).not.toContain('深度 N');
  });

  it('装配:用户设定分区挂进壳(USERPERSONA-1,角色扮演专属)', async () => {
    const html = await render(SettingsModal, { activeSection: 'userPersona' });
    expect(html).toContain('用户设定');
    expect(html).toContain('保存用户设定');
  });
});

describe('UserPersonaSection(用户设定区,角色扮演专属;USERPERSONA-1)', () => {
  it('渲染启用开关 / 称呼 / 角色设定与三处口径说明(默认未启用)', async () => {
    const html = await render(UserPersonaSection);
    expect(html).toContain('用户设定');
    expect(html).toContain('已关闭'); // 默认 enabled=false
    expect(html).toContain('称呼');
    expect(html).toContain('角色设定');
    // 三处口径必须在界面上说清:仅角色扮演生效、宏替换、system 追加
    expect(html).toContain('仅角色扮演模式生效');
    expect(html).toContain('任务模式不注入、不替换称呼');
    expect(html).toContain('系统提示词追加【用户角色】段');
  });

  it('show=false 时根节点 display:none(embedded 模式按 activeSection 切换)', async () => {
    const html = await render(UserPersonaSection, { show: false });
    expect(html).toMatch(/display:\s*none/);
  });
});

describe('LiteraryBundleSection(文学能力包区,默认关;LIT-1)', () => {
  it('渲染两开关与语义说明(默认「已关闭」;两模式各自生效 / 只影响默认值)', async () => {
    const html = await render(LiteraryBundleSection);
    expect(html).toContain('文学能力包');
    expect(html).toContain('启用文学能力包(角色扮演)');
    expect(html).toContain('任务模式启用文学能力包');
    expect(html).toContain('已关闭'); // 默认 literary_bundle_enabled / task_literary_bundle_enabled 均 false
    expect(html).toContain('以自定义值为准');
    expect(html).toContain('只影响角色扮演模式');
    expect(html).toContain('只影响任务模式');
  });

  it('show=false 时根节点 display:none(embedded 模式按 activeSection 切换)', async () => {
    const html = await render(LiteraryBundleSection, { show: false });
    expect(html).toMatch(/display:\s*none/);
  });
});

describe('CodingBundleSection(编码能力包区,默认关)', () => {
  it('渲染开关与语义说明(默认「已关闭」;仅任务模式生效 / 不影响角色扮演)', async () => {
    const html = await render(CodingBundleSection);
    expect(html).toContain('编码能力包');
    expect(html).toContain('启用编码能力包');
    expect(html).toContain('已关闭'); // 默认 task_coding_bundle_enabled=false
    expect(html).toContain('编码执行者模板');
    expect(html).toContain('不影响角色扮演模式');
  });

  it('show=false 时根节点 display:none(embedded 模式按 activeSection 切换)', async () => {
    const html = await render(CodingBundleSection, { show: false });
    expect(html).toMatch(/display:\s*none/);
  });
});

describe('McpSection(MCP 服务区,批次 6.2 / PLGM 3.2)', () => {
  it('渲染总开关/新增表单/「重连」生效提示(默认关)', async () => {
    const html = await render(McpSection);
    expect(html).toContain('MCP 服务');
    expect(html).toContain('启用 MCP 服务');
    expect(html).toContain('已关闭'); // 默认 mcp_enabled=false
    expect(html).toContain('新增服务器');
    expect(html).toContain('「重连」即生效');
    expect(html).toContain('保存 MCP 设置');
  });

  it('show=false 时根节点 display:none(embedded 模式按 activeSection 切换)', async () => {
    const html = await render(McpSection, { show: false });
    expect(html).toMatch(/display:\s*none/);
  });
});

describe('任务模式隐藏清单(TM-SET-3)', () => {
  /** 以任务模式的 pinia 渲染组件(组件内部读 store.appMode,必须共享同一实例) */
  async function renderTask(comp: Component, props: Record<string, unknown> = {}): Promise<string> {
    const pinia = createPinia();
    setActivePinia(pinia);
    useTaskStore().appMode = 'task';
    return stripComments(await render(comp, props, pinia));
  }

  it('生成参数:任务模式隐藏最大上下文窗口/压缩/记忆;保留子代理与任务参数档位块', async () => {
    const taskHtml = await renderTask(GenParamsSection);
    expect(taskHtml).not.toContain('最大上下文窗口(Token)');
    expect(taskHtml).not.toContain('压缩模式');
    expect(taskHtml).not.toContain('记忆蒸馏');
    expect(taskHtml).not.toContain('记忆容量上限');
    // 剧情推演词条同步两档(RPFLOW-2)随记忆组隐藏(deep/agent 流程为聊天侧专属)
    expect(taskHtml).not.toContain('剧情推演同步角色词条');
    expect(taskHtml).not.toContain('剧情推演同步全局词条');
    expect(taskHtml).toContain('子代理深度');
    expect(taskHtml).toContain('任务参数档位');
    expect(taskHtml).toContain('已在任务模式下隐藏');

    // 角色扮演视图照常
    const rpHtml = stripComments(await render(GenParamsSection));
    expect(rpHtml).toContain('最大上下文窗口(Token)');
    expect(rpHtml).toContain('压缩模式');
    expect(rpHtml).toContain('记忆蒸馏');
    expect(rpHtml).toContain('剧情推演同步角色词条');
    expect(rpHtml).toContain('剧情推演同步全局词条');
  });

  it('Agent 设置:任务模式隐藏变量组与反思提示词;保留系统提示词与搜索端点', async () => {
    const taskHtml = await renderTask(AgentSettingsSection);
    expect(taskHtml).not.toContain('变量状态注入位置');
    expect(taskHtml).not.toContain('变量生成模型');
    expect(taskHtml).not.toContain('留空 = 内置规则检查'); // 反思提示词 placeholder
    expect(taskHtml).toContain('搜索端点');
    expect(taskHtml).toContain('系统提示词');

    const rpHtml = stripComments(await render(AgentSettingsSection));
    expect(rpHtml).toContain('变量状态注入位置');
    expect(rpHtml).toContain('反思提示词');
  });

  it('数据管理:任务模式隐藏导出/导入/清空;保留回退快照;角色扮演视图照常', async () => {
    // 任务模式:state 的 pinia 与渲染 pinia 必须同一个(isTaskMode 由它求值)
    const pinia = createPinia();
    setActivePinia(pinia);
    useTaskStore().appMode = 'task';
    const state = useDataManager();
    const taskHtml = stripComments(await render(DataManagementSection, { state }, pinia));
    expect(taskHtml).not.toContain('导出聊天');
    expect(taskHtml).not.toContain('导入聊天');
    expect(taskHtml).not.toContain('清空当前会话');
    expect(taskHtml).toContain('回退快照');

    const rpPinia = createPinia();
    setActivePinia(rpPinia);
    const rpState = useDataManager();
    const rpHtml = stripComments(await render(DataManagementSection, { state: rpState }, rpPinia));
    expect(rpHtml).toContain('导出聊天');
    expect(rpHtml).toContain('清空当前会话');
  });
});

describe('AgentSettingsSection(Agent 设置区)', () => {
  it('两开关退役后不再渲染(TM-SET-2);其余字段照常(系统提示词 / 搜索端点 / 反思提示词)', async () => {
    const html = stripComments(await render(AgentSettingsSection));
    // 退役控件不得再出现
    expect(html).not.toContain('执行者人设');
    expect(html).not.toContain('任务继承提示词注入');
    // 其余 Agent 设置仍在
    expect(html).toContain('系统提示词');
    expect(html).toContain('搜索端点');
    expect(html).toContain('反思提示词');
    expect(html).toContain('保存 Agent 设置');
  });

  // ===== RTSPLIT-1/2:运行时主提示词按模式分两份 + 切换可见性 =====

  it('运行时主提示词区随模式标注归属,并说明两份文件(RTSPLIT-1)', async () => {
    const rpHtml = stripComments(await render(AgentSettingsSection));
    expect(rpHtml).toContain('主 Agent 提示词(运行时，注入模型)');
    expect(rpHtml).toContain('AGENTS_RUNTIME.md');
    // 徽标跟着模式走(两个模式各一处:系统提示词 + 运行时主提示词)
    expect(rpHtml.match(/角色扮演专属/g)?.length).toBe(2);

    const pinia = createPinia();
    setActivePinia(pinia);
    useTaskStore().appMode = 'task';
    const taskHtml = stripComments(await render(AgentSettingsSection, {}, pinia));
    expect(taskHtml).toContain('AGENTS_RUNTIME.task.md');
    expect(taskHtml.match(/任务模式专属/g)?.length).toBe(2);
    // 任务侧必须点明「缺省为空 = 不额外注入」,否则用户会以为留空等于坏了;
    // 且 textarea 的占位符要按模式换成任务语义(SSR 下 placeholder 进属性)
    expect(taskHtml).toContain('任务模式不额外注入');
    expect(taskHtml).toContain('留空 = 任务模式不额外注入运行时主提示词');
  });

  it('设置仍属于上一模式时渲染切换中提示(RTSPLIT-2)', async () => {
    const pinia = createPinia();
    setActivePinia(pinia);
    const store = useTaskStore();
    store.appMode = 'task';
    useGenSettingsStore().settingsMode = 'roleplay';

    const html = stripComments(await render(AgentSettingsSection, {}, pinia));
    expect(html).toContain('正在切换为任务模式');
  });

  it('设置加载失败时渲染错误条,而非静默(RTSPLIT-2)', async () => {
    const pinia = createPinia();
    setActivePinia(pinia);
    useGenSettingsStore().settingsError = '设置加载失败:网络断开';
    useGenSettingsStore().settingsMode = 'roleplay';

    const html = stripComments(await render(AgentSettingsSection, {}, pinia));
    expect(html).toContain('设置加载失败:网络断开');
  });

  // RTSPLIT-4:说明文案必须按模式分叉——任务侧是**追加**,不是替换
  it('系统提示词说明按模式分叉:角色扮演说「替换」,任务说「追加」(RTSPLIT-4)', async () => {
    const rpHtml = stripComments(await render(AgentSettingsSection));
    expect(rpHtml).toContain('会完整替换内置模板，不是追加');
    expect(rpHtml).not.toContain('任务模式是追加，不是替换');

    const pinia = createPinia();
    setActivePinia(pinia);
    useTaskStore().appMode = 'task';
    const taskHtml = stripComments(await render(AgentSettingsSection, {}, pinia));
    expect(taskHtml).toContain('任务模式是追加，不是替换');
    // 角色扮演那句绝不得出现在任务模式(它把语义说反了)
    expect(taskHtml).not.toContain('会完整替换内置模板，不是追加');
    // 任务侧应点名内置指令保留 + 支持的占位符
    expect(taskHtml).toContain('内置指令始终保留');
    expect(taskHtml).toContain('{{lastUserMessage}}');
  });
});

describe('GenParamsSection(生成参数区:记忆槽预算/容量上限)', () => {
  it('渲染剧情推演词条同步两档开关(RPFLOW-2;角色档默认勾选、全局档默认不勾选)', async () => {
    const html = await render(GenParamsSection);
    expect(html).toContain('剧情推演同步角色词条');
    expect(html).toContain('剧情推演同步全局词条');
    // 默认态由 store 缺省值决定(角色档 true / 全局档 false);SSR 输出里 v-model
    // 的 checkbox 以 checked 属性体现,按「标签行内紧跟的 input」定位
    expect(html).toMatch(/剧情推演同步角色词条[\s\S]*?<input checked type="checkbox"/);
    expect(html).toMatch(/剧情推演同步全局词条[\s\S]*?<input type="checkbox"/);
  });

  it('渲染记忆字符预算与容量上限两个 number 输入(0 = 不限制说明)', async () => {
    const html = await render(GenParamsSection);
    expect(html).toContain('记忆字符预算');
    expect(html).toContain('记忆容量上限');
    expect(html).toContain('0 = 不限制');
    expect(html).toMatch(/max="20000"/);
    expect(html).toMatch(/max="10000"/);
  });

  it('show=false 时根节点 display:none(embedded 模式按 activeSection 切换)', async () => {
    const html = await render(GenParamsSection, { show: false });
    expect(html).toMatch(/display:\s*none/);
  });

  it('任务模式渲染「任务参数档位」下拉与应用按钮;角色扮演模式不渲染(TPROF-2)', async () => {
    const rpHtml = stripComments(await render(GenParamsSection));
    expect(rpHtml).not.toContain('任务参数档位');

    // 组件内部读 store.appMode:pinia 必须与设定状态的实例同一个
    const pinia = createPinia();
    setActivePinia(pinia);
    useTaskStore().appMode = 'task';
    const html = stripComments(await render(GenParamsSection, {}, pinia));
    expect(html).toContain('任务参数档位');
    expect(html).toContain('保守档');
    expect(html).toContain('任务优先档（默认）');
    expect(html).toContain('应用档位');
    expect(html).toContain('温度 1.0');
    expect(html).toContain('输出上限 65536');
    expect(html).not.toContain('写入任务推荐值');
  });

  it('档位区是同排布局:下拉与应用按钮同属一行,不再是全宽按钮独占一段(UIFIX-8)', async () => {
    const pinia = createPinia();
    setActivePinia(pinia);
    useTaskStore().appMode = 'task';
    const html = stripComments(await render(GenParamsSection, {}, pinia));
    // 下拉与按钮在同一容器内(按内容而非整段 HTML 结构断言,避免被 SSR 空白干扰)
    expect(html).toContain('sv-tier-row');
    const rowStart = html.indexOf('sv-tier-row');
    const buttonAt = html.indexOf('应用档位');
    expect(buttonAt).toBeGreaterThan(rowStart);
    // 档位区的按钮不再用 sv-btn-fill 撑成整行(页面下方「保存为默认参数」仍可用它,
    // 故只断言档位区那一段)
    const tierBlock = html.slice(rowStart, html.indexOf('sv-feedback', rowStart) + 200);
    expect(tierBlock).not.toContain('sv-btn-fill');
    // 说明合并为一段,「当前识别」作为该段的结论而不是行尾第三列
    expect(html).toContain('sv-tier-current');
    expect(html).toContain('当前识别');
  });
});

describe('VisionScreenshotSection(视觉与截图区,默认关)', () => {
  it('渲染开关与隐私提示(默认「已关闭」;未开视觉位时图像不会随请求发送)', async () => {
    const html = await render(VisionScreenshotSection);
    expect(html).toContain('视觉与截图');
    expect(html).toContain('允许截图工具取屏');
    expect(html).toContain('已关闭'); // 默认 vision_screenshot_enabled=false
    expect(html).toContain('视觉输入'); // 与连接能力位的配合说明
    expect(html).toContain('隐私提示');
  });

  it('show=false 时根节点 display:none(embedded 模式按 activeSection 切换)', async () => {
    const html = await render(VisionScreenshotSection, { show: false });
    expect(html).toMatch(/display:\s*none/);
  });
});

describe('SettingsModal 装配 · 视觉与截图', () => {
  it('切到 vision 分区时渲染「视觉与截图」(挂进壳)', async () => {
    const html = await render(SettingsModal, { activeSection: 'vision' });
    expect(html).toContain('视觉与截图');
  });
});

describe('P1-2 双模式字段分流与界面角标', () => {
  it('GenParamsSection:任务模式隐藏聊天专属轮次/保留轮数，角色模式隐藏任务专属流程与墙钟预算', async () => {
    const rpHtml = stripComments(await render(GenParamsSection));
    expect(rpHtml).toContain('聊天 AGENT 工具轮次上限');
    expect(rpHtml).toContain('聊天工具历史保留轮数');
    expect(rpHtml).not.toContain('流程调用深度');
    expect(rpHtml).not.toContain('每任务调用上限');
    expect(rpHtml).not.toContain('节点默认上下文');
    expect(rpHtml).not.toContain('步骤墙钟预算');
    expect(rpHtml).not.toContain('任务总预算');
    expect(rpHtml).not.toContain('团队总预算');
    expect(rpHtml).not.toContain('任务空闲超时');

    const pinia = createPinia();
    setActivePinia(pinia);
    useTaskStore().appMode = 'task';
    const taskHtml = stripComments(await render(GenParamsSection, {}, pinia));
    expect(taskHtml).not.toContain('聊天 AGENT 工具轮次上限');
    expect(taskHtml).not.toContain('聊天工具历史保留轮数');
    expect(taskHtml).toContain('流程调用深度');
    expect(taskHtml).toContain('步骤墙钟预算');
    expect(taskHtml).toContain('团队总预算');
  });

  it('UiSection:标注模式角标并明确 Agent 面板为双模式通用', async () => {
    const state = useDataManager();
    const html = stripComments(await render(UiSection, { state }));
    expect(html).toContain('角色扮演与任务模式共用');
    expect(html).toContain('sv-mode-badge');
  });
});
