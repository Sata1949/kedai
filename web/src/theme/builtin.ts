// 内置主题:默认柔樱纸面 + 暗房构成夜境 + 教堂拼接玻璃。
// 主题只声明令牌/字体/按需资源,不持有 DOM;外部插件通过 window.KedaiUI 注册同形状的主题。
import type { ThemeDefinition } from './registry';

/**
 * 暗房构成 · 普朗夜境的视觉令牌（V4 校准：暖炭胶片 #121215 × 暖银象牙 #E6E0D5 零眩光）。
 */
const NOCTURNE_TOKENS: Record<string, string> = {
  '--sv-paper': '#121215',
  '--sv-surface': '#17171b',
  '--sv-surface-elevated': '#1d1d23',
  '--sv-white': '#1d1d23',
  '--sv-ink': '#e6e0d5',
  '--sv-ink-supreme': '#f2ece2',
  '--sv-ink-soft': '#bfb8ac',
  '--sv-ink-dim': '#a59e92',
  '--sv-ink-faint': '#938d84',
  '--sv-line': '#282831',
  '--sv-line-strong': '#464654',
  '--sv-pink': '#8a4354',
  '--sv-pink-light': '#23232c',
  '--sv-pink-medium': '#a45368',
  '--sv-pink-deep': '#d92d26',
  '--sv-pink-dark': '#ff665c',
  '--sv-pink-deep-rgb': '217, 45, 38',
  '--sv-red': '#d92d26',
  '--sv-red-deep': '#ff665c',
  '--sv-blue': '#3a68c8',
  '--sv-yellow': '#e3a82b',
  '--sv-yellow-deep': '#f0b846',
  '--sv-green': '#38b97b',
  '--sv-green-deep': '#49d18e',
  '--sv-purple': '#a569bd',
  '--sv-orange': '#eb984e',
  '--sv-on-ink-soft': 'rgba(230, 224, 213, 0.76)',
  '--shadow-proun': '5px 5px 0 #09090b',
  '--shadow-modal': '0 28px 72px rgba(0, 0, 0, 0.72)',
  '--shadow-ctx': '0 16px 40px rgba(0, 0, 0, 0.64)',
  '--sv-top-stripe':
    'linear-gradient(90deg, #e5322b 0 164px, #e3a82b 164px 206px, #e6e0d5 206px 294px, #3a68c8 294px 368px, transparent 368px)',
};

/**
 * 教堂拼接玻璃的视觉参数（2026-12-03 V3 重铸：沙特尔宝石窗楣 × 石室与光）。
 *
 * 参照真实教堂彩窗摄影（沙特尔主教堂 / 巴黎圣礼拜堂 / 玫瑰窗）提炼的三层光学模型：
 *   层 0 石室 —— 极深石灰岩暗场，四角暗角 + 窗口彩光漫射，只承载对比；
 *   层 1 窗   —— 暖象牙背光素玻璃（透射光 + 天光斜束，内容层零拼片）；
 *   层 2 窗楣 —— 四开间非对称沙特尔蓝宝石拼片，蓝/红宝石拼片严守三处合法结构位。
 */
const STAINED_GLASS_TOKENS: Record<string, string> = {
  '--sv-paper': '#ece5d5',
  '--sv-surface': '#ddd4c0',
  '--sv-surface-elevated': '#faf5e8',
  '--sv-white': '#fdf8ec',
  '--sv-ink': '#201926',
  '--sv-ink-supreme': '#05040a',
  '--sv-ink-soft': '#4b4048',
  '--sv-ink-dim': '#5c504b',
  '--sv-ink-faint': '#655850',
  '--sv-line': '#a08c70',
  '--sv-line-strong': '#786349',
  '--sv-pink': '#d9929e',
  '--sv-pink-light': '#f4e3e2',
  '--sv-pink-medium': '#c46576',
  '--sv-pink-deep': '#9c2540',
  '--sv-pink-dark': '#6d1429',
  '--sv-pink-deep-rgb': '156, 37, 64',
  '--sv-red': '#9e1933',
  '--sv-red-deep': '#7a1228',
  '--sv-blue': '#14387d',
  '--sv-yellow': '#dda534',
  '--sv-yellow-deep': '#78570f',
  '--sv-green': '#196b4e',
  '--sv-green-deep': '#13523b',
  '--sv-purple': '#4c2a6e',
  '--sv-orange': '#b5651d',
  '--bw': '1px',
  '--bw-heavy': '2px',
  '--bw-thin': '1px',
  '--bw-hair': '1px',
  '--font-display': '"Cinzel", "Noto Serif SC", "Songti SC", "STSong", "SimSun", serif',
  '--font-body': '"Cormorant Garamond", "Noto Serif SC", "Songti SC", "STSong", "SimSun", serif',
  '--shadow-sm': 'none',
  '--shadow-card': 'none',
  '--shadow-pink': 'inset 0 0 0 1px rgba(182, 141, 56, 0.55)',
  '--shadow-pink-strong': 'inset 0 0 0 2px rgba(182, 141, 56, 0.75)',
  '--shadow-hover': 'none',
  '--shadow-raise': 'none',
  '--shadow-sunk': 'none',
  '--shadow-card-soft': 'none',
  '--shadow-modal': '0 32px 84px rgba(0, 0, 0, 0.84)',
  '--shadow-ctx': '0 14px 36px rgba(0, 0, 0, 0.58)',
  '--shadow-hard': 'none',
  '--sv-top-stripe':
    'linear-gradient(90deg, #841a33 0 54px, #dda534 54px 76px, #14387d 76px 112px, transparent 112px)',
};

let nocturneCss: Promise<unknown> | undefined;
let stainedGlassCss: Promise<unknown> | undefined;
let stainedGlassFonts: Promise<unknown> | undefined;

function loadNocturne(): Promise<unknown> {
  nocturneCss ??= import('./nocturne.css');
  return nocturneCss;
}

/**
 * 首次激活/预载时加载主题 CSS 与 OFL 字体。
 * CSS 是切换是否「完整」的判据,字体只影响字形:两者拆开,CSS 就绪即可切主题,
 * 字体在后台加载并由 font-display: swap 接管,避免字体拖住主题切换。
 */
function loadStainedGlass(): Promise<unknown> {
  stainedGlassCss ??= import('./stained-glass.css');
  stainedGlassFonts ??= Promise.all([
    import('@fontsource/cinzel/latin-600.css'),
    import('@fontsource/cormorant-garamond/latin-400.css'),
  ]).catch((err) => {
    console.warn('[KedaiUI] 彩窗主题字体加载失败:', err);
  });
  return stainedGlassCss;
}

export const DEFAULT_THEME: ThemeDefinition = {
  id: 'default',
  name: '樱宣纸面 · 至上主义',
  description: '马列维奇温润樱宣亚麻底布、5px 矿石原色梁、利西茨基阶梯拇指索引与罗德琴科黑牌；支持樱宣/柔樱/纯墨三档。',
};

export const NOCTURNE_THEME: ThemeDefinition = {
  id: 'nocturne',
  name: '暗房构成 · 普朗夜境',
  description: '胶片暖炭黑基底配暖银象牙墨与利西茨基红楔，零眩光护眼，绝对零圆角零霓虹。',
  tokens: NOCTURNE_TOKENS,
  load: loadNocturne,
};

export const STAINED_GLASS_THEME: ThemeDefinition = {
  id: 'stained-glass',
  name: '教堂拼接玻璃',
  description: '参照沙特尔与圣礼拜堂真窗重铸：深暗石室托起背光暖象牙素玻璃，四开间蓝宝石窗楣、玫瑰窗圆龛与发光红宝石行动舱。',
  tokens: STAINED_GLASS_TOKENS,
  load: loadStainedGlass,
};

export const BUILTIN_THEMES: ThemeDefinition[] = [DEFAULT_THEME, NOCTURNE_THEME, STAINED_GLASS_THEME];
