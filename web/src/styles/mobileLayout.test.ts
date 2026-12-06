// ANDUI 批移动端窄屏布局源码契约(2026-10-13)。jsdom 无布局引擎、vitest `css:false`
// 不加载样式,尺寸/遮挡类回归无法用组件测试断言;沿用 UIP 批同一口径
// (components/sidebarTaskLayout.test.ts),用源码文本守住「一改就悄悄回退」的几条移动端规则。
// 本轮实证:411×914 下任务列表塌成 12px / 「已关闭」按钮竖排 / 模态底部被底导航遮挡,
// 修复要求见 ANDROID-UI-FIX-PLAN.md(ANDUI-1~6)。注意 `.css` 的 `?raw` 在本仓返回空串,
// 故样式一律走 node:fs 读取。
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import sidebarSource from '../components/Sidebar.vue?raw';
import contractsSource from '../components/ContractsModal.vue?raw';
import appSource from '../App.vue?raw';
import chatMessageSource from '../components/ChatMessageItem.vue?raw';
import chatInputSource from '../components/ChatInput.vue?raw';
import chatWindowSource from '../components/ChatWindow.vue?raw';
import chatTopbarSource from '../components/ChatTopbar.vue?raw';
import taskBoardSource from '../components/TaskBoard.vue?raw';
import taskResultSource from '../components/task/TaskResultPanel.vue?raw';
import taskTranscriptSource from '../components/task/TaskTranscript.vue?raw';
import markdownBlockSource from '../components/task/MarkdownBlock.vue?raw';

/** 读取相对本测试文件的源码文本(readFileSync 直接接受 file: URL)。 */
const readText = (rel: string): string => readFileSync(new URL(rel, import.meta.url), 'utf8');

const mobileCss = readText('./mobile.css');

describe('ANDUI 批移动端源码级布局契约', () => {
  it('ANDUI-1/L3 升级(V4):全屏 Sheet 抬至 z=55 覆盖底栏(z=48),根治弹窗穿透并只让位 safe-bottom', () => {
    // V4 拍板解决 ANDUI-L3:原方案底栏 z=53 恒压在弹窗上导致点击底栏在弹窗背后静默切换;
    // 升级后底栏降为 z=48、全屏 Sheet 抬至 z=55 覆盖底栏,底部仅需让位 safe-bottom 并释放 +54px。
    expect(mobileCss).toMatch(/\.sv-mobile-nav \{[^}]*?z-index: 48;/);
    expect(mobileCss).toMatch(/\.sv-modal-mask \{[^}]*?z-index: 55;/);
    expect(mobileCss).toMatch(
      /\.sv-modal-mask \.sv-modal,[^}]*?height: 100dvh;[^}]*?padding-bottom: var\(--safe-bottom\);/,
    );
  });

  it('ANDUI-2 升级(V4):左侧抽屉 z=52 盖过底栏(z=48),全高直达底边且「退出 Kedai」可达', () => {
    expect(mobileCss).toMatch(
      /\.sv-sidebar,\s*\.sv-sidebar\.wide \{[^}]*?z-index: 52;[^}]*?padding-bottom: var\(--safe-bottom\);/,
    );
  });

  it('ANDUI-3:数据行/按钮行的按钮不被窄屏压缩(不再逐字竖排、不再折行)', () => {
    // MCP「已关闭」实测被压成 56×80(white-space:normal 逐字换行);照 .sv-inp-row
    // 的既有豁免先例给行内按钮 nowrap + 不收缩
    expect(mobileCss).toMatch(
      /\.sv-data-row > \.sv-btn:not\(\.sv-btn-fill\) \{\s*flex: 0 0 auto;\s*white-space: nowrap;\s*\}/,
    );
    expect(mobileCss).toMatch(/\.sv-btn-row \{ flex-wrap: wrap; \}/);
    expect(mobileCss).toMatch(/\.sv-btn-row > \.sv-btn \{ white-space: nowrap; \}/);
  });

  it('ANDUI-4:任务中部不再被压缩(抽屉整滚;UIP-4 两条规则保留防回退)', () => {
    // wrapper 的 grow-不缩钩子只在任务模式挂(Sidebar.vue);实测中部双重可缩时
    // 列表被压成 12px(3 条任务后两条全不可见)
    expect(sidebarSource).toContain("'sv-side-body-task': appMode === 'task'");
    expect(mobileCss).toMatch(/\.sv-side-body-task \{ flex: 1 0 auto; \}/);
    // UIP-4 既有规则必须保留:中部不另开内滚、列表让出内部滚动
    expect(mobileCss).toContain('.sv-task-scroll { overflow-y: visible; }');
    expect(mobileCss).toMatch(
      /\.sv-task-scroll \.sv-task-list \{\s*flex: 1;\s*min-height: 0;\s*overflow-y: auto;\s*\}/,
    );
  });

  it('ANDUI-5:会话/条目行窄屏竖排(标题不再被压成 0 宽、标签不再压按钮)', () => {
    expect(mobileCss).toMatch(
      /\.sv-modal-mask \.sv-wb-row \{\s*flex-direction: column;\s*align-items: stretch;\s*\}/,
    );
  });

  it('ANDUI-6:契约编辑双栏窄屏竖排(编辑器不再被 diff 固定宽挤成一列字)', () => {
    expect(contractsSource).toContain('sv-contract-split');
    expect(contractsSource).toMatch(
      /@media \(max-width: 767px\) \{[\s\S]*?\.sv-contract-split \{ flex-direction: column; \}[\s\S]*?\.sv-contract-diff \{ width: auto; max-height: 40%; \}[\s\S]*?\.sv-contract-editor \{ min-height: 180px; \}/,
    );
  });

  it('2026-11-06 抽屉可交互:遮罩必须在 .sv-body 内(否则被 z-index:1 层叠上下文困住抽屉)', () => {
    // 遮罩 z=51 若留在 .sv-body 外,会盖住整个 .sv-body(抽屉 z=52 在里层),
    // 表现为「抽屉展开后点哪儿都没反应」。断言 DOM 顺序:AgentPanel 之后、</div> 之前。
    expect(appSource).toMatch(
      /<AgentPanel \/>[\s\S]*?<Transition name="sv-fade">[\s\S]*?sv-drawer-backdrop[\s\S]*?<\/Transition>\s*<\/div>/,
    );
  });

  it('2026-11-06 任务内容不横向截断:看板 min-width:0 + 长 token 就地折行', () => {
    expect(taskBoardSource).toMatch(/\.sv-taskboard \{[^}]*?min-width: 0;/);
    expect(taskTranscriptSource).toMatch(
      /\.sv-transcript \.sv-task-step-name,\s*\.sv-transcript \.sv-task-step-goal,\s*\.sv-transcript \.sv-task-step-result \{ overflow-wrap: anywhere; \}/,
    );
    expect(markdownBlockSource).toMatch(/\.sv-task-result \{[^}]*?overflow-wrap: anywhere;/);
  });

  it('移动端普通台词不套框，HTML 内容仍有独立容器，发送键保持内嵌', () => {
    expect(chatMessageSource).toMatch(/\.sv-msg\.assistant \.sv-chat-prose \{[^}]*?border: 0;/);
    expect(chatMessageSource).toMatch(
      /@media \(max-width: 767px\) \{[\s\S]*?\.sv-msg\.assistant \.sv-msg-html \{[^}]*?border-width: var\(--bw-thin\);/,
    );
    expect(chatInputSource).toMatch(
      /@media \(max-width: 767px\) \{[\s\S]*?\.sv-inputbox \{ display: block; position: relative; \}/,
    );
    expect(chatInputSource).toMatch(
      /\.sv-btn-send \{[^}]*?position: absolute;[^}]*?right: 4px;[^}]*?bottom: 4px;/,
    );
    // 文本域必须块级:inline-block 的基线缝隙会让绝对定位的发送键低 5.73px
    expect(chatInputSource).toMatch(/\.sv-inputbox textarea \{[^}]*?display: block;/);
  });

  it('2026-11-06 触屏操作行不挤气泡:用户消息换行 + 按钮 44px 横向命中区', () => {
    // hover:none 时整行可见。正文、署名和操作各占一行，不能回到并列抢宽。
    expect(chatMessageSource).toMatch(/\.sv-msg\.user \{[^}]*?flex-direction: column;/);
    expect(chatMessageSource).toMatch(/\.sv-msg-actions \{[^}]*?flex-wrap: wrap;/);
    expect(chatMessageSource).toMatch(/\.sv-msg\.user \.sv-msg-actions \{ justify-content: flex-end; \}/);
    expect(chatMessageSource).toMatch(
      /\.sv-msg \.sv-msg-action \{[^}]*?min-width: 44px;[^}]*?white-space: nowrap;/,
    );
  });

  it('移动端会话题名让出头像槽位，可折行而不挤消息计数；输入区保持紧凑', () => {
    expect(chatWindowSource).toMatch(/\.sv-chat-masthead \{[^}]*?grid-template-columns: minmax\(0, 1fr\) auto;/);
    expect(chatWindowSource).toMatch(/padding-inline-start: calc\(var\(--chat-avatar-size\) \+ var\(--chat-avatar-gap\)\);/);
    expect(chatWindowSource).toMatch(/\.sv-chat-masthead-title \{[^}]*?overflow-wrap: anywhere;/);
    // 初始两行空高改为窄屏一行;模型下拉的全局 height:40px 必须显式覆盖。
    expect(chatInputSource).toContain(':rows="narrowViewport ? 1 : 2"');
    expect(chatInputSource).toMatch(/\.sv-model-select \{[^}]*?height: 30px;[^}]*?min-height: 30px;/);
  });

  it('2026-11-06 移动端呼吸感:元信息一行、双列主动作、工具条去框、顶栏只留一个 ⋯', () => {
    // 空态不再用三栏表格与 2px 黑杠;两个主动作并排、低频提示收起。
    expect(chatWindowSource).toMatch(/\.sv-start-meta \{[^}]*?display: flex;/);
    expect(chatWindowSource).toMatch(
      /\.sv-start-actions \{ display: grid; grid-template-columns: 1fr 1fr;/,
    );
    expect(chatWindowSource).toMatch(/\.sv-start-hint \{ display: none; \}/);
    // 工具条:模式/授权/模型去框,只有选中态保留墨块/粉块。
    expect(chatInputSource).toMatch(
      /\.sv-mode button \{[^}]*?background: transparent;[^}]*?color: var\(--sv-ink-faint\);/,
    );
    expect(chatInputSource).toMatch(
      /\.sv-model-select \{[^}]*?border: 0;[^}]*?background-color: transparent;/,
    );
    // 顶栏:蓝方块收起、会话下拉与图标按钮去框。
    expect(chatTopbarSource).toMatch(
      /\.sv-topbar-identity \.sv-supreme\.blue \{ display: none; \}/,
    );
    expect(chatTopbarSource).toMatch(
      /\.sv-session-select \{[^}]*?border: 0;[^}]*?background-color: transparent;/,
    );
  });

  it('V4 移动端体验守卫:解除任务非终态底吸截断、渐进披露操作行与 4 槽机械底栏', () => {
    // P0 任务双重吸顶修复:窄屏解除底部 sticky,防止非终态大灰框拦腰截断「文件变更」
    expect(taskResultSource).toMatch(
      /@media \(max-width: 767px\) \{[\s\S]*?\.sv-task-followup-sticky \{[^}]*?position: static;/,
    );
    // 手机消息操作行渐进披露:未展开时隐藏次要操作,由「⋯ 更多」原地展开
    expect(chatMessageSource).toMatch(
      /\.sv-msg-actions:not\(\.expanded\) \.sv-msg-action-extra \{ display: none; \}/,
    );
    // 4 槽机械底栏:01 对话 · 02 任务 · 03 追踪 · 04 设置,抽屉入口移至顶栏
    expect(appSource).toContain('01</em>对话');
    expect(appSource).toContain('02</em>任务');
    expect(appSource).toContain('03</em>追踪');
    expect(appSource).toContain('04</em>设置');
    expect(chatTopbarSource).toContain('sv-topbar-drawer-btn');
    // 手机单行模式芯片控制带
    expect(chatInputSource).toContain('sv-mobile-mode-chip');
  });
});
