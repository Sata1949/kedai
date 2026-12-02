// cardScriptButtons.ts — TavernHelper 卡级脚本按钮注册表与事件派发（C9, L1）。
//
// 来源：
//   1. 角色卡 tavern_helper 静态声明的 `script.button.buttons`（随卡级沙箱启动载入）
//   2. 沙箱运行期调用 `appendInexistentScriptButtons` / `replaceScriptButtons` 动态登记
// 触发：点击按钮 → broadcastCardEvent(getScriptButtonEventName(name), { name })，
// 沙箱内通过 `eventOn(getButtonEvent(name), handler)` 接收。
import { computed, ref, type ComputedRef } from 'vue';
import { broadcastCardEvent } from './sandboxBroadcast';

export interface ScriptButtonEntry {
  name: string;
  visible: boolean;
  scriptName?: string;
}

const staticButtons = ref<ScriptButtonEntry[]>([]);
const dynamicButtons = ref<ScriptButtonEntry[]>([]);

/** 对齐 TavernHelper `getButtonEvent(name)` 的标准事件键 */
export function getScriptButtonEventName(buttonName: string): string {
  return `script_button_${String(buttonName ?? '')}`;
}

function normalizeButtons(raw: unknown): ScriptButtonEntry[] {
  if (!Array.isArray(raw)) return [];
  const out: ScriptButtonEntry[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const o = item as { name?: unknown; visible?: unknown; scriptName?: unknown };
    const name = typeof o.name === 'string' ? o.name.trim() : '';
    if (!name) continue;
    out.push({
      name,
      visible: o.visible !== false,
      scriptName: typeof o.scriptName === 'string' ? o.scriptName : undefined,
    });
  }
  return out;
}

/** 载入当前角色卡静态声明的脚本按钮（重建沙箱时重置动态按钮） */
export function setStaticCardScriptButtons(buttons: ScriptButtonEntry[]): void {
  staticButtons.value = normalizeButtons(buttons);
  dynamicButtons.value = [];
}

/** 响应沙箱 `appendInexistentScriptButtons`: 仅追加尚不存在的同名按钮 */
export function appendDynamicCardScriptButtons(raw: unknown): void {
  const incoming = normalizeButtons(raw);
  if (incoming.length === 0) return;
  const existing = new Set<string>([
    ...staticButtons.value.map((b) => b.name),
    ...dynamicButtons.value.map((b) => b.name),
  ]);
  const added: ScriptButtonEntry[] = [];
  for (const b of incoming) {
    if (existing.has(b.name)) continue;
    existing.add(b.name);
    added.push(b);
  }
  if (added.length > 0) {
    dynamicButtons.value = [...dynamicButtons.value, ...added];
  }
}

/** 响应沙箱 `replaceScriptButtons`: 整体替换动态按钮清单 */
export function replaceDynamicCardScriptButtons(raw: unknown): void {
  dynamicButtons.value = normalizeButtons(raw);
}

/** 切角/撤授权/销毁卡级沙箱时清空按钮条 */
export function clearCardScriptButtons(): void {
  staticButtons.value = [];
  dynamicButtons.value = [];
}

/** 合并并去重后的可见按钮列表（供聊天 UI 按钮栏订阅） */
export function useCardScriptButtons(): ComputedRef<ScriptButtonEntry[]> {
  return computed(() => {
    const merged = new Map<string, ScriptButtonEntry>();
    for (const b of staticButtons.value) merged.set(b.name, b);
    for (const b of dynamicButtons.value) merged.set(b.name, b);
    return Array.from(merged.values()).filter((b) => b.visible);
  });
}

/** 点击按钮: 向所有存活沙箱广播对应脚本按钮事件 */
export function triggerCardScriptButton(buttonName: string): void {
  const name = buttonName.trim();
  if (!name) return;
  broadcastCardEvent(getScriptButtonEventName(name), { name });
}
