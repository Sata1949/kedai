import { describe, expect, it } from 'vitest';
import type { AgentFlowConfig, AgentFlowLibrary } from '../api/types';
import {
  filterFlowsForMode,
  flowAllowsMode,
  flowCandidates,
  normalizeFlowModeScope,
  resolveFlowForMode,
} from './flowCandidates';

function flow(id: string, name: string, opts: Partial<AgentFlowConfig> = {}): AgentFlowConfig {
  return {
    id,
    name,
    enabled: true,
    steps: [],
    ...opts,
  };
}

describe('flowCandidates: RTSPLIT-R1 双模式流程过滤与解析', () => {
  const rp = flow('builtin-coordination', '文学创作协调流程', { mode_scope: 'roleplay' });
  const task = flow('builtin-task-general', '通用任务执行流程', { mode_scope: 'task' });
  const shared = flow('builtin-research-demo', '多路调研示范流程');
  const explicitAll = flow('custom-all', '显式通用流程', { mode_scope: 'all' });

  it('normalizeFlowModeScope 将缺省/空串/未知值归一为 all,专属值原样保留', () => {
    expect(normalizeFlowModeScope(undefined)).toBe('all');
    expect(normalizeFlowModeScope('')).toBe('all');
    expect(normalizeFlowModeScope('all')).toBe('all');
    expect(normalizeFlowModeScope('roleplay')).toBe('roleplay');
    expect(normalizeFlowModeScope('task')).toBe('task');
    expect(normalizeFlowModeScope('unknown')).toBe('all');
  });

  it('filterFlowsForMode 两侧互不出现对方专属流程,通用流程双侧可见', () => {
    const all = [rp, task, shared, explicitAll];
    expect(flowAllowsMode(rp, 'task')).toBe(false);
    expect(flowAllowsMode(rp, 'roleplay')).toBe(true);
    expect(flowAllowsMode(task, 'roleplay')).toBe(false);
    expect(flowAllowsMode(task, 'task')).toBe(true);

    expect(filterFlowsForMode(all, 'task').map((f) => f.id)).toEqual([
      'builtin-task-general',
      'builtin-research-demo',
      'custom-all',
    ]);
    expect(filterFlowsForMode(all, 'roleplay').map((f) => f.id)).toEqual([
      'builtin-coordination',
      'builtin-research-demo',
      'custom-all',
    ]);
  });

  it('resolveFlowForMode 在当前选中属于对方专属时自动改选本模式首个启用流程', () => {
    const lib: AgentFlowLibrary = {
      current_flow_id: 'builtin-coordination',
      flows: [rp, task, shared],
    };
    expect(resolveFlowForMode(lib, 'roleplay')?.id).toBe('builtin-coordination');
    expect(resolveFlowForMode(lib, 'task')?.id).toBe('builtin-task-general');

    const taskSelected: AgentFlowLibrary = {
      current_flow_id: 'builtin-task-general',
      flows: [rp, task, shared],
    };
    expect(resolveFlowForMode(taskSelected, 'task')?.id).toBe('builtin-task-general');
    expect(resolveFlowForMode(taskSelected, 'roleplay')?.id).toBe('builtin-coordination');
  });

  it('任务侧过滤后传入 flowCandidates:不列出纯 roleplay 流程,已持久化旧选中则保位为失效项', () => {
    const taskFlows = filterFlowsForMode([rp, task, shared], 'task');
    const cands = flowCandidates(taskFlows, 'builtin-task-general', ['builtin-coordination']);
    expect(cands.map((c) => c.id)).toEqual([
      'builtin-task-general',
      'builtin-research-demo',
      'builtin-coordination',
    ]);
    expect(cands[2].stale).toBe(true);
  });
});
