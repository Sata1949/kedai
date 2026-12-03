// lodash-zod-shim.test.ts — C3 沙箱 ESM 剥离 + Lodash 扩展子集 + registerMvuSchema / Zod 桩回归
import { describe, expect, it } from 'vitest';
import vm from 'node:vm';
import { sandboxScript } from './boot-script';
import { stripEsmSyntax } from '../utils/htmlCompat';

function runInSandbox(
  code: string | Array<{ name: string; code: string }>,
  statData: Record<string, unknown> = {},
): Promise<{ messages: Array<Record<string, unknown>>; ctx: Record<string, unknown> }> {
  const nonce = 'nonce-c3';
  const script = sandboxScript(code, nonce, { stat_data: statData, display_data: {} });
  const messages: Array<Record<string, unknown>> = [];
  const listeners: Array<(ev: { data: unknown }) => void> = [];
  const sandboxWindow: Record<string, unknown> = {};
  const ctx: Record<string, unknown> = {
    parent: { postMessage: (m: Record<string, unknown>) => void messages.push(m) },
    addEventListener: (_t: string, fn: (ev: { data: unknown }) => void) => void listeners.push(fn),
    console,
    structuredClone: (v: unknown) => JSON.parse(JSON.stringify(v)),
    queueMicrotask,
    Promise,
    setTimeout,
    clearTimeout,
    setInterval: () => 0,
    clearInterval: () => {},
    window: sandboxWindow,
    navigator: {},
    document: {
      getElementById: () => null,
      head: {
        appendChild: (node: { textContent?: string }) => {
          if (node?.textContent) new vm.Script(node.textContent).runInContext(ctx);
        },
      },
      createElement: () => ({ textContent: '' }),
    },
  };
  vm.createContext(ctx);
  new vm.Script(script).runInContext(ctx);
  return new Promise((resolve) => setTimeout(() => resolve({ messages, ctx }), 20));
}

describe('C3 stripEsmSyntax(ESM import/export 剥离)', () => {
  it('剥离多种 import/export 形态且不误伤字符串与注释', () => {
    const src = [
      `import 'https://cdn.example/side.js';`,
      `import z from 'zod';`,
      `import { registerMvuSchema, type Foo } from "https://cdn.example/mvu.js";`,
      `import * as _ from 'lodash';`,
      `export const Schema = z.object({ hp: z.number().default(100) });`,
      `export function helper() { return "export const untouched = 1; import x from 'y'"; }`,
      `export default { ok: true };`,
      `export { Schema };`,
    ].join('\n');
    const stripped = stripEsmSyntax(src);
    expect(() => new vm.Script(stripped)).not.toThrow();
    expect(stripped).toContain('const Schema = z.object');
    expect(stripped).toContain('function helper()');
    expect(stripped).toContain(`"export const untouched = 1; import x from 'y'"`);
    expect(stripped).toContain('globalThis.__kdDefaultExport = { ok: true };');
  });
});

describe('C3 沙箱 Lodash 扩展子集 + registerMvuSchema / Zod 桩', () => {
  it('覆盖全部 16 个 lodash 方法并保留 stat_data [val, reason] 自动解包', async () => {
    const code = `
      const r = {};
      r.leaf = _.get(variables.stat_data, '角色.好感', 0);
      r.missing = _.get(variables.stat_data, '角色.未知', 99);
      const obj = { a: { b: 1 }, c: 2, d: 3 };
      _.set(obj, 'a.x[0]', 42);
      r.setOk = obj.a.x[0] === 42;
      r.hasTrue = _.has(obj, 'a.b');
      r.hasFalse = _.has(obj, 'a.nope');
      r.unsetOk = _.unset(obj, 'c') && !_.has(obj, 'c');
      const items = [];
      _.forEach([10, 20], (v, i) => items.push(i + ':' + v));
      _.forEach({ k1: 'v1', k2: 'v2' }, (v, k) => items.push(k + '=' + v));
      r.forEach = items.join(',');
      r.empty = [_.isEmpty(null), _.isEmpty([]), _.isEmpty({}), _.isEmpty(''), _.isEmpty([1]), _.isEmpty({ a: 1 })];
      r.clamp = [_.clamp(-5, 0, 10), _.clamp(15, 0, 10), _.clamp(5, 0, 10)];
      const cloned = _.cloneDeep({ nested: { arr: [1, 2] } });
      cloned.nested.arr.push(3);
      r.cloneDeep = !_.isEqual(cloned, { nested: { arr: [1, 2] } }) && _.isEqual({ a: [1, 2] }, { a: [1, 2] });
      r.merged = _.merge({ a: { x: 1 }, b: 1 }, { a: { y: 2 }, c: 3 });
      r.picked = _.pick({ a: 1, b: 2, c: 3 }, ['a', 'c']);
      r.omitted = _.omit({ a: 1, b: 2, c: 3 }, 'b');
      r.plain = [_.isPlainObject({}), _.isPlainObject([]), _.isPlainObject(null)];
      r.nil = [_.isNil(null), _.isNil(undefined), _.isNil(0), _.isNil('')];
      let calls = 0;
      const deb = _.debounce(() => { calls++; }, 5);
      deb(); deb.flush();
      const thr = _.throttle(() => { calls += 10; }, 50);
      thr(); thr();
      r.calls = calls;
      globalThis.__res = r;
    `;
    const { messages, ctx } = await runInSandbox(code, { 角色: { 好感: [88, '初见'] } });
    expect(messages.filter((m) => m.type === 'error')).toHaveLength(0);
    const r = ctx.__res as Record<string, unknown>;
    expect(r.leaf).toBe(88);
    expect(r.missing).toBe(99);
    expect(r.setOk).toBe(true);
    expect(r.hasTrue).toBe(true);
    expect(r.hasFalse).toBe(false);
    expect(r.unsetOk).toBe(true);
    expect(r.forEach).toBe('0:10,1:20,k1=v1,k2=v2');
    expect(r.empty).toEqual([true, true, true, true, false, false]);
    expect(r.clamp).toEqual([0, 10, 5]);
    expect(r.cloneDeep).toBe(true);
    expect(r.merged).toEqual({ a: { x: 1, y: 2 }, b: 1, c: 3 });
    expect(r.picked).toEqual({ a: 1, c: 3 });
    expect(r.omitted).toEqual({ a: 1, c: 3 });
    expect(r.plain).toEqual([true, false, false]);
    expect(r.nil).toEqual([true, true, false, false]);
    expect(r.calls).toBe(11);
  });

  it('MVU Zod 卡级脚本(含 ESM import/export + z 链式 schema + registerMvuSchema)在多段沙箱零报错执行', async () => {
    const zodSeg = `
      import { registerMvuSchema } from 'https://testingcf.jsdelivr.net/gh/StageDog/tavern_resource/dist/util/mvu_zod.js';
      export const StatusSchema = z.object({
        好感度: z.coerce.number().min(0).max(100).int().default(50).describe('角色好感'),
        称号: z.string().optional().nullable().default('旅人').transform((s) => s),
        标记: z.boolean().default(false),
        背包: z.array(z.string()).default([]),
        属性: z.record(z.string(), z.number()).default({}),
        阵营: z.enum(['黑海岸', '今州']).catch('今州'),
        模式: z.union([z.literal('正常'), z.literal('战斗')]).refine(() => true),
        其他: z.any(),
        未知: z.unknown(),
      });
      registerMvuSchema(StatusSchema);
      globalThis.__parsed = StatusSchema.safeParse({ 好感度: '75' });
    `;
    const { messages, ctx } = await runInSandbox([{ name: 'MVU Zod 脚本', code: zodSeg }]);
    expect(messages.filter((m) => m.type === 'error' || m.type === 'warn')).toHaveLength(0);
    const parsed = ctx.__parsed as { success: boolean; data: Record<string, unknown> };
    expect(parsed.success).toBe(true);
    expect(parsed.data.好感度).toBe(75);
    expect(parsed.data.称号).toBe('旅人');
    expect(parsed.data.标记).toBe(false);
  });

  it('Zod v4 .prefault() 支持(兼容碧蓝/WuWa 社区卡变量脚本)', async () => {
    const { messages, ctx } = await runInSandbox(`
      const s = z.object({ phase: z.enum(['Daily', 'Combat']).prefault('Daily') });
      globalThis.__res = s.parse({});
    `);
    expect(messages.filter((m) => m.type === 'error')).toHaveLength(0);
    expect((ctx.__res as Record<string, unknown>).phase).toBe('Daily');
  });
});
