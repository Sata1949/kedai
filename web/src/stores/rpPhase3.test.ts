import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createPinia, setActivePinia } from 'pinia';
import { useAppStore } from '../store';
import * as api from '../api';

vi.mock('../api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../api')>();
  return {
    ...actual,
    fetchHistory: vi.fn(),
    listSessions: vi.fn(),
    forkSession: vi.fn(),
    renameSession: vi.fn(),
    fetchAgentTrace: vi.fn().mockResolvedValue(null),
    fetchTokenTotals: vi.fn().mockResolvedValue({ session: { total_tokens: 0 }, global: { total_tokens: 0 } }),
    streamChat: vi.fn(),
  };
});

const memStorage = new Map<string, string>();
vi.stubGlobal('localStorage', {
  getItem: (k: string) => memStorage.get(k) ?? null,
  setItem: (k: string, v: string) => void memStorage.set(k, String(v)),
  removeItem: (k: string) => void memStorage.delete(k),
  clear: () => memStorage.clear(),
  key: (i: number) => [...memStorage.keys()][i] ?? null,
  get length() { return memStorage.size; },
});

function makeMsg(id: number, role: 'user' | 'assistant', content: string, extra: Record<string, unknown> = {}): api.ChatMessage {
  return { id, session_id: 's1', role, content, extra, created_at: '2026-12-02T00:00:00Z' };
}

function makeChar(id: string, charaName: string, createdAt: string): api.CharacterRecord {
  return {
    id,
    name: id,
    chara_name: charaName,
    description: '',
    file_path: '',
    avatar_path: null,
    first_mes: '',
    alternate_greetings: [],
    created_at: createdAt,
  };
}

beforeEach(() => {
  memStorage.clear();
  vi.clearAllMocks();
  setActivePinia(createPinia());
});

describe('角色扮演 Phase 3: Continue / Fork / Rename / 角色置顶排序', () => {
  it('continueMessage 保留原正文与思考、清除 truncated/interrupted 并携带 continue_assistant_id', async () => {
    const app = useAppStore();
    app.currentCharacterId = 'c1';
    app.currentSessionId = 's1';
    vi.mocked(api.fetchHistory)
      .mockResolvedValueOnce([
        makeMsg(1, 'user', '讲下去'),
        makeMsg(2, 'assistant', '雨越下越大，', { truncated: true, interrupted: true, thinking: '先铺垫' }),
      ])
      .mockResolvedValue([
        makeMsg(1, 'user', '讲下去'),
        makeMsg(2, 'assistant', '雨越下越大，远方亮起一盏灯。', { thinking: '先铺垫' }),
      ]);
    let capturedPayload: api.ChatStreamPayload | null = null;
    vi.mocked(api.streamChat).mockImplementation((payload, onEvent) => {
      capturedPayload = payload;
      onEvent({ type: 'token', text: '远方亮起一盏灯。' });
      onEvent({
        type: 'finish',
        content: '雨越下越大，远方亮起一盏灯。',
        usage: {
          prompt_tokens: 10,
          completion_tokens: 5,
          total_tokens: 15,
          context_tokens: 10,
          prompt_cache_hit_tokens: 0,
          prompt_cache_miss_tokens: 10,
        },
      });
      return {
        controller: new AbortController(),
        accepted: Promise.resolve({ accepted: true }),
        abortLocal: vi.fn(),
      };
    });

    await app.continueMessage(2);
    const payload: api.ChatStreamPayload | null = capturedPayload;
    if (!payload) throw new Error('未捕获流式请求载荷');
    expect((payload as api.ChatStreamPayload).continue_assistant_id).toBe(2);
    expect((payload as api.ChatStreamPayload).message).toBe('');
    expect(app.messages).toHaveLength(2);
    expect(app.messages[1].content).toBe('雨越下越大，远方亮起一盏灯。');
    expect(app.messages[1].extra.truncated).toBeUndefined();
    expect(app.messages[1].extra.interrupted).toBeUndefined();
  });

  it('forkFromMessage 创建分支并自动刷新会话列表与切换入新分支', async () => {
    const app = useAppStore();
    app.currentCharacterId = 'c1';
    app.currentSessionId = 's1';
    const forked: api.SessionInfo = {
      id: 's2',
      character_id: 'c1',
      title: '原线 (分支)',
      created_at: '2026-12-02T00:00:00Z',
      updated_at: '2026-12-02T00:00:00Z',
    };
    vi.mocked(api.forkSession).mockResolvedValue({ ok: true, session: forked, message_count: 2 });
    vi.mocked(api.listSessions).mockResolvedValue([forked]);
    vi.mocked(api.fetchHistory).mockResolvedValue([makeMsg(11, 'assistant', '开场')]);

    const res = await app.forkFromMessage(2);
    expect(res?.id).toBe('s2');
    expect(api.forkSession).toHaveBeenCalledWith('s1', { upto_message_id: 2 });
    expect(app.currentSessionId).toBe('s2');
  });

  it('renameSession 原地更新会话列表中的标题', async () => {
    const app = useAppStore();
    app.sessions = [
      { id: 's1', character_id: 'c1', title: '旧标题', created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z' },
    ];
    vi.mocked(api.renameSession).mockResolvedValue({
      ok: true,
      session: { id: 's1', character_id: 'c1', title: '星河线', created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-02T00:00:00Z' },
    });

    await app.renameSession('s1', '星河线');
    expect(app.sessions[0].title).toBe('星河线');
  });

  it('角色置顶优先于排序模式，且支持按名称与最近导入排序', () => {
    const app = useAppStore();
    app.characters = [
      makeChar('c1', '布丁', '2026-01-01T00:00:00Z'),
      makeChar('c2', '阿狸', '2026-03-01T00:00:00Z'),
      makeChar('c3', '澄空', '2026-02-01T00:00:00Z'),
    ];

    app.setCharacterSortMode('recent');
    expect(app.filteredCharacters.map((c) => c.id)).toEqual(['c2', 'c3', 'c1']);

    app.togglePinCharacter('c1');
    expect(app.filteredCharacters.map((c) => c.id)).toEqual(['c1', 'c2', 'c3']);

    app.setCharacterSortMode('name');
    expect(app.filteredCharacters[0].id).toBe('c1');
    expect(app.filteredCharacters.slice(1).map((c) => c.id)).toEqual(['c2', 'c3']);

    app.togglePinCharacter('c1');
    expect(app.pinnedCharacterIds).toEqual([]);
  });
});
