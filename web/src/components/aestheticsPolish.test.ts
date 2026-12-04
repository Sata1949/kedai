// AES 批前端审美与双主题一致性源码契约（2026-12-03）。
// 口径同 uipolVisual.test.ts / stainedGlassCss.test.ts：jsdom 无布局与真实主题渲染引擎，
// 用源码与令牌级断言锁住 P0/P1/P2 修复后的硬边界，防止后续改动静默回退。
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';

const readText = (rel: string): string => readFileSync(new URL(rel, import.meta.url), 'utf8');

describe('AES-P0 主题断层、对比度崩塌与明显视觉硬瑕疵止血', () => {
  it('AES-P0-1: FeedbackHost 回归构成主义顶栏、z-index 阶梯、语义绿与彩窗适配', () => {
    const src = readText('./FeedbackHost.vue');
    // 不再裸写 11500 / 12000 越过 tokens.css 层叠阶梯
    expect(src).not.toMatch(/z-index:\s*(11500|12000)\b/);
    expect(src).toMatch(/z-index:\s*calc\(var\(--z-splash\)/);
    // 确认框顶栏与全站 .sv-modal-head 同源：印刷黑反色 + 粉红回声底线
    expect(src).toMatch(/\.kd-dialog-head \{[^}]*background: var\(--sv-ink\);[^}]*color: var\(--sv-white\);/);
    expect(src).toMatch(/\.kd-dialog-head \{[^}]*border-bottom: var\(--bw\) solid var\(--sv-pink-deep\);/);
    // Toast 成功态用语义绿，不再与默认墨黑冲突
    expect(src).toMatch(/\.kd-toast-success \{[^}]*border-left-color: var\(--sv-green\);/);
    // Toast 具备 TransitionGroup 令牌动效
    expect(src).toContain('<TransitionGroup');
    expect(src).toMatch(/var\(--dur-(fast|normal)\)/);
    // 彩窗主题覆盖确认框与 Toast
    const glass = readText('../theme/stained-glass.css');
    expect(glass).toContain('.kd-dialog-card');
    expect(glass).toContain('.kd-dialog-head');
    expect(glass).toContain('.kd-dialog-input');
    expect(glass).toContain('.kd-toast-item');
  });

  it('AES-P0-2: 彩窗两处告警对比度修复、--kg-ink-faint 同步与死规则清理', () => {
    const glass = readText('../theme/stained-glass.css');
    const code = glass.replace(/\/\*[\s\S]*?\*\//g, '');
    // 次级墨色同步 builtin.ts 的 #655850（4.69:1 AA），告别 4.07:1 的 #6f6159
    expect(code).toContain('--kg-ink-faint: #655850;');
    expect(code).not.toContain('--kg-ink-faint: #6f6159;');
    // 任务顶栏断连徽标不再白字压浅粉（1.02:1）
    expect(code).toMatch(/\.sv-topbar \.sv-task-sse-badge \{[^}]*background-color:\s*rgba\(/);
    // 全局错误条在暗石室底翻暗红玻璃 + 暖白字（告别 2.46:1）
    expect(code).toMatch(/\.sv-global-error \{[^}]*background-color:\s*rgba\(/);
    expect(code).toMatch(/\.sv-global-error \{[^}]*color:\s*#f/);
    // 清理过时死规则腾出 gzip 预算
    expect(code).not.toContain('.sv-task-start-steps');
    expect(code).not.toContain('.sv-start-cast::before');
    expect(code).not.toContain('backdrop-filter: none');
  });

  it('AES-P0-3: 任务主发起台安全居中防顶栏切头，且并入彩窗单一玻璃内凹块与设置彩窗去粉', () => {
    const empty = readText('./task/TaskBoardEmpty.vue');
    expect(empty).toMatch(/\.sv-task-empty\.fill \{[^}]*min-height: 100%;/);
    expect(empty).not.toMatch(/\.sv-task-empty\.fill \{[^}]*justify-content: center;/);
    expect(empty).toMatch(/\.sv-task-start \{[^}]*margin: auto;/);

    const glass = readText('../theme/stained-glass.css').replace(/\/\*[\s\S]*?\*\//g, '');
    // 玻璃内凹合并覆盖任务主发起台输入与下拉
    expect(glass).toContain('.sv-task-empty textarea.sv-input');
    expect(glass).toContain('.sv-task-empty select.sv-select');
    expect(glass).toContain('.sv-task-empty input.sv-input');
    // 设置中心模式上下文条、引导卡与子导航彩窗化（去默认浅粉残留）
    expect(glass).toContain('.sv-hub-context-bar');
    expect(glass).toContain('.sv-hub-action-card');
    expect(glass).toMatch(/\.hub-sub-item\.active \{[^}]*background-color:/);
  });

  it('AES-P0-4: 角色索引水平内边距防序号裁切，task.css 清零破直角圆角与幽灵变量', () => {
    const chatWin = readText('./ChatWindow.vue');
    expect(chatWin).toMatch(/\.sv-start-char \{[^}]*padding: var\(--space-2-5\) var\(--space-2-5\);/);

    const taskCss = readText('../styles/task.css').replace(/\/\*[\s\S]*?\*\//g, '');
    expect(taskCss).not.toContain('border-radius');
    expect(taskCss).not.toContain('--sv-line-soft');
    expect(taskCss).not.toContain('--sv-amber');
  });
});

describe('AES-P1 对齐精度、设置表单重构与键盘焦点/防抖统一', () => {
  it('AES-P1-1: 侧栏搜索与排序等高、空态中文名防劈断、彩窗未连接按钮可读', () => {
    const charList = readText('./sidebar/CharacterListPanel.vue');
    expect(charList).toMatch(/\.sv-char-toolbar \{[^}]*align-items: stretch;/);
    expect(charList).toMatch(/\.sv-char-search \{[^}]*height: var\(--control-h-sm\);[^}]*margin: 0;/);
    expect(charList).toMatch(/\.sv-char-sort-btn \{[^}]*height: var\(--control-h-sm\);/);

    const chatWin = readText('./ChatWindow.vue');
    expect(chatWin).toContain('sv-start-name');
    expect(chatWin).toMatch(/\.sv-start-name \{[^}]*display: inline-block;/);

    const glass = readText('../theme/stained-glass.css');
    expect(glass).toMatch(/\.sv-side-head \.sv-conn-action \{[^}]*color:\s*#f/);
  });

  it('AES-P1-2: 团队总预算防四列挤压、设置上下文条主次反色且单主按钮不过宽', () => {
    const gen = readText('./settings/GenParamsSection.vue');
    expect(gen).toContain('sv-budget-ctrl');
    expect(gen).toMatch(/\.sv-budget-check \{[^}]*white-space: nowrap;/);

    const hub = readText('./SettingsHub.vue');
    expect(hub).toMatch(/\.sv-hub-mode-switch \.sv-btn-on \{[^}]*background: var\(--sv-ink\);[^}]*color: var\(--sv-white\);/);
    expect(hub).toMatch(/\.sv-hub-action-card:hover \{[^}]*box-shadow: var\(--shadow-card\);/);

    const panelsCss = readText('../styles/panels.css');
    expect(panelsCss).toMatch(/\.sv-btn-row > \.sv-btn\.primary:only-child \{[^}]*max-width:/);
  });

  it('AES-P1-3: 恢复滑块与输入控件键盘焦点环、消除三大输入框 1px 抖动与残余对比度硬编码', () => {
    const panelsCss = readText('../styles/panels.css');
    const rangeRule = panelsCss.match(/input\[type="range"\]\.sv-range \{[^}]*\}/)?.[0] ?? '';
    expect(rangeRule).not.toContain('outline: none');
    expect(panelsCss).toContain('.sv-note.flow-tool-warn { color: var(--sv-yellow-deep); }');
    expect(panelsCss).toMatch(/\.sv-tool-panel-card \.tool-status\.done \{[^}]*background: var\(--sv-green-deep\);/);

    const shellCss = readText('../styles/shell.css');
    for (const sel of ['.sv-session-select', '.sv-edit-box textarea', '.sv-search']) {
      const escaped = sel.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      const block = shellCss.match(new RegExp(`${escaped} \\{[^}]*\\}`))?.[0] ?? '';
      expect(block, `${sel} 不应吞掉键盘 :focus-visible 焦点环`).not.toContain('outline: none');
    }

    for (const rel of ['./ChatInput.vue', './sidebar/TaskComposer.vue', './task/TaskBoardEmpty.vue']) {
      const src = readText(rel);
      expect(src, `${rel} 聚焦态不应增厚 border-top 引发 1px 抖动`).not.toContain('border-top: 3px solid var(--sv-red)');
      expect(src, `${rel} 聚焦态应使用 inset 顶线投影`).toContain('inset 0 3px 0 0 var(--sv-red)');
    }

    const auth = readText('./settings/AuthorizationSection.vue');
    expect(auth).not.toContain('#111');
    expect(auth).toMatch(/\.sv-auth-mode-card\.active \{[^}]*var\(--sv-ink\)/);
  });
});

describe('AES-P2 短板弹窗精修、音频入口彩窗化与令牌清洁', () => {
  it('AES-P2-1: AgentPanel 按钮等高、AssetsModal 窄屏单栏与 hover、WorldBooksModal 语义与折叠说明', () => {
    const agent = readText('./AgentPanel.vue');
    const authBtnsBlock = agent.match(/<div v-if="!isGranted\(t\)" class="tool-auth-btns">[\s\S]*?<\/div>/)?.[0] ?? '';
    const btnClasses = [...authBtnsBlock.matchAll(/<button class="([^"]+)"/g)].map((m) => m[1]);
    expect(btnClasses).toHaveLength(4);
    for (const cls of btnClasses) {
      expect(cls, '授权动作行同排按钮须统一 sv-btn-sm 高度档').toContain('sv-btn-sm');
    }

    const assets = readText('./AssetsModal.vue');
    expect(assets).toMatch(/\.asset-item:hover \{[^}]*border-color: var\(--sv-ink\);/);
    expect(assets).toMatch(/@media \(max-width: 767px\) \{[\s\S]*?\.asset-grid \{[^}]*grid-template-columns: minmax\(0, 1fr\);/);
    expect(assets).toContain('font-family: var(--font-mono);');
    expect(assets).not.toContain('ui-monospace, Consolas');

    const wb = readText('./WorldBooksModal.vue');
    expect(wb).toContain('role="dialog"');
    expect(wb).toContain('aria-modal="true"');
    expect(wb).toContain('<details class="sv-wb-guide">');
    expect(wb).not.toContain('<b>内嵌世界书</b>:');
    expect(wb).not.toContain('<b>独立世界书</b>:');
  });

  it('AES-P2-2: 桌面音频浮钮与面板在彩窗下避让石框拐角并同源材质', () => {
    const glass = readText('../theme/stained-glass.css');
    expect(glass).toContain('.sv-audio-toggle');
    expect(glass).toContain('.sv-audio-float');
  });

  it('AES-P2-3: 统一等宽字体令牌并移除任务主发起台重复的模式下拉', () => {
    const contentCss = readText('../styles/content.css');
    const panelsCss = readText('../styles/panels.css');
    expect(contentCss).not.toMatch(/font-family:\s*ui-monospace,/);
    expect(panelsCss).not.toMatch(/font-family:\s*ui-monospace,/);

    const empty = readText('./task/TaskBoardEmpty.vue');
    expect(empty).not.toContain('<TaskModeSelect');
  });
});
