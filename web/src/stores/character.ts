// 角色 store:角色列表 CRUD、当前角色选择、搜索过滤、开场白派生、角色卡脚本授权。
//
// 代际: L2(中层·干 / Orchestration)——Pinia setup store,状态的唯一变更入口。
// 跨 store 引用(切角色时重置 chat 会话状态 / 同步 uiPrefs 的 HTML 渲染开关)均在
// action 运行时解析,setup 阶段不实例化其他 store(断环,见 storeBridge.ts)。
//
// 脚本授权双写(2026-09-14):本地 localStorage 台账(前端沙箱用)+ 后端台账
// (`api.grantScriptAuthorization`,后端脚本执行门用)。哈希**取后端下发的
// current_hash**,前端不自行计算,避免跨语言口径漂移导致永不匹配。
import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import * as api from '../api';
import { idleAgent } from '../sseReducer';
import { isInitVarEntry } from '../mvu/initvar';
import { collectCardScripts } from '../cardScripts';
import {
  LocalScriptAuthorizationStore,
  hashRegexScripts,
  type ScriptAuthorizationGrant,
} from '../scriptAuthorization';
import { mergedRegexScripts } from '../utils/regexMerge';
import { showToast } from '../composables/useFeedback';
import {
  readLastCharacterId,
  readLastSessionId,
  removeCharacterPosition,
  writeLastCharacterId,
  writeLastSessionId,
} from '../lastPosition';
// 跨 store 依赖(M5 断环):当前角色 id 经回调桥(storeBridge.ts)暴露给 chat/uiPrefs,
// 免去它们顶层 import 本 store;本 store 是这两条边的被依赖方。
// chat / uiPrefs 已不再指向本 store,故本 store 对它们的引用(会话重置、渲染开关
// 记忆/加载错误提示)不构成环,保持直接调用。
import { registerCharacterIdProvider } from './storeBridge';
import { useChatStore } from './chat';
import { useRegexScriptsStore } from './regexScripts';
import { useUiPrefsStore } from './uiPrefs';

export const useCharacterStore = defineStore('app.character', () => {
  // ===== 状态 =====
  const characters = ref<api.CharacterRecord[]>([]);
  const currentCharacterId = ref<string | null>(null);
  const searchQuery = ref('');

  // 注册给回调桥(M5 断环):chat/uiPrefs 读当前角色 id 经此取用本 store 实例。
  registerCharacterIdProvider(() => currentCharacterId.value);

  const scriptAuthorizationStore = new LocalScriptAuthorizationStore(localStorage);
  /** 当前角色脚本内容哈希；角色或脚本变化时重算。 */
  const currentScriptHash = ref('');
  /** 角色详情缓存(列表项无 data_raw;卡级脚本收集/initvar 兜底/授权哈希共用) */
  const characterDetails = new Map<string, api.CharacterRecord>();
  /** 详情拉取进行中去重(角色快速切换时避免并发重复请求) */
  const detailInflight = new Map<string, Promise<api.CharacterRecord | null>>();

  /** 拉详情并缓存(失败返回 null,缓存不记失败,下次重试) */
  function fetchCharacterDetail(id: string): Promise<api.CharacterRecord | null> {
    const cached = characterDetails.get(id);
    if (cached) return Promise.resolve(cached);
    const pending = detailInflight.get(id);
    if (pending) return pending;
    const task = api
      .getCharacter(id)
      .then((detail) => {
        characterDetails.set(id, detail);
        detailInflight.delete(id);
        return detail;
      })
      .catch(() => {
        detailInflight.delete(id);
        return null;
      });
    detailInflight.set(id, task);
    return task;
  }
  /**
   * 授权变更信号:grant/revoke/删卡时递增,驱动依赖 localStorage 的
   * currentScriptAuthorized 等 computed 重算。scriptAuthorizationStore 本身
   * 不是响应式对象,若不引入此信号,授权后按钮/面板不会刷新。
   */
  const scriptAuthVersion = ref(0);
  /** 授权列表快照，供设置页查看与逐卡撤销。 */
  const scriptAuthorizations = ref<ScriptAuthorizationGrant[]>(scriptAuthorizationStore.list());

  // ===== 派生状态 =====
  const currentCharacter = computed(() =>
    characters.value.find((c) => c.id === currentCharacterId.value) ?? null,
  );
  /**
   * 当前角色全部开场(多开场切换用):主开场 first_mes + 备用开场 alternate_greetings,均去空。
   * 空数组 = 无开场;下标即 greeting_index(0=主开场,1..=备用)。
   */
  const currentGreetings = computed<string[]>(() => {
    const c = currentCharacter.value;
    if (!c) return [];
    const list: string[] = [];
    if (c.first_mes?.trim()) list.push(c.first_mes);
    for (const g of c.alternate_greetings ?? []) {
      if (g.trim()) list.push(g);
    }
    return list;
  });
  const currentCharacterName = computed(
    () => currentCharacter.value?.chara_name ?? currentCharacter.value?.name ?? '未选择角色',
  );
  const currentScriptAuthorized = computed(() => {
    const id = currentCharacterId.value;
    // 引用授权变更信号,确保 grant/revoke 后本 computed 重新求值
    void scriptAuthVersion.value;
    return !!id && !!currentScriptHash.value && scriptAuthorizationStore.isAuthorized(id, currentScriptHash.value);
  });
  /** 角色列表按搜索词过滤,并按「置顶优先 → 选定排序(默认/名称/最近)」输出 */
  const filteredCharacters = computed(() => {
    const q = searchQuery.value.trim().toLowerCase();
    const list = q
      ? characters.value.filter((c) =>
          [c.chara_name, c.name, c.description].join(' ').toLowerCase().includes(q),
        )
      : [...characters.value];
    const prefs = useUiPrefsStore();
    const pinned = prefs.pinnedCharacterIds;
    const sortMode = prefs.characterSortMode;
    const pinnedIndex = new Map<string, number>();
    pinned.forEach((id, i) => pinnedIndex.set(id, i));
    const origIndex = new Map<string, number>();
    characters.value.forEach((c, i) => origIndex.set(c.id, i));

    list.sort((a, b) => {
      const pa = pinnedIndex.get(a.id) ?? Number.MAX_SAFE_INTEGER;
      const pb = pinnedIndex.get(b.id) ?? Number.MAX_SAFE_INTEGER;
      if (pa !== pb) return pa - pb;
      if (sortMode === 'name') {
        return a.chara_name.localeCompare(b.chara_name, 'zh-CN');
      }
      if (sortMode === 'recent') {
        const ta = Date.parse(a.created_at ?? '') || 0;
        const tb = Date.parse(b.created_at ?? '') || 0;
        if (ta !== tb) return tb - ta;
      }
      return (origIndex.get(a.id) ?? 0) - (origIndex.get(b.id) ?? 0);
    });
    return list;
  });

  // ===== 动作 =====
  async function loadCharacters(autoSelect = true): Promise<void> {
    try {
      characters.value = await api.listCharacters();
      useUiPrefsStore().dataLoadError = null;
      if (currentCharacterId.value && !characters.value.some((c) => c.id === currentCharacterId.value)) {
        currentCharacterId.value = null;
        const chat = useChatStore();
        chat.currentSessionId = null;
        chat.sessions = [];
        chat.messages = [];
      }
      if (autoSelect && !currentCharacterId.value && characters.value.length > 0) {
        // 恢复上次浏览位置:优先上次选中的角色;已删除则回退列表首位并清掉失效记忆
        const lastId = readLastCharacterId();
        const target = lastId && characters.value.some((c) => c.id === lastId)
          ? lastId
          : characters.value[0].id;
        await selectCharacter(target);
      }
    } catch (e) {
      console.error('加载角色失败', e);
      // 失败浮出水面:静默 catch 会让界面停在空数据且无感知(曾表现为「聊天记录丢失」)
      useUiPrefsStore().dataLoadError = `加载角色列表失败:${(e as Error).message ?? e}`;
    }
  }

  async function selectCharacter(id: string): Promise<void> {
    currentCharacterId.value = id;
    writeLastCharacterId(id);
    // HTML 渲染开关按角色卡记忆:有记忆用记忆,无记忆回退全局默认
    useUiPrefsStore().syncRenderHtmlToCurrent();
    const selected = characters.value.find((c) => c.id === id);
    // 全局正则库(IMPHUB ⑥):先确保已加载——授权哈希与渲染缓存键都必须覆盖它,
    // 否则「改了全局正则不重渲染」(缓存键闸门)。加载失败静默退化为无全局,不挡选角。
    const regexStore = useRegexScriptsStore();
    await regexStore.ensureRegexScriptsLoaded();
    // 无条件计算脚本哈希:无脚本卡也得到合法哈希(空数组 SHA-256),使
    // currentScriptAuthorized 与 authorizeCurrentCharacterScripts 对无脚本卡同样生效,
    // 顶栏 JS 授权按钮常驻可授权/撤销;执行层因脚本数组为空永不执行,无安全影响。
    // 先算 regex-only 哈希(立即可用);后台拉详情,若卡带酒馆助手卡级脚本则重算
    // 含卡级脚本的哈希——执行面变化使旧授权自动失效(需重新授权一次,安全语义如此)。
    // 合并顺序(全局在前、卡级在后)见 utils/regexMerge.ts。
    const regexHash = await hashRegexScripts(
      mergedRegexScripts(regexStore.regexScripts, selected?.regex_scripts ?? []),
    );
    // 迟到守卫:等待期间已切到别的角色则立刻丢弃,不得清空新角色已加载的会话与消息
    if (currentCharacterId.value !== id) return;
    currentScriptHash.value = regexHash;
    void fetchCharacterDetail(id).then(async (detail) => {
      if (!detail || currentCharacterId.value !== id) return;
      const cardScripts = collectCardScripts(detail.data_raw as Record<string, unknown> | undefined);
      if (cardScripts.length === 0) return;
      const next = await hashRegexScripts(
        mergedRegexScripts(regexStore.regexScripts, selected?.regex_scripts ?? []),
        cardScripts,
      );
      if (currentCharacterId.value === id && next !== currentScriptHash.value) {
        currentScriptHash.value = next;
      }
    });
    const chat = useChatStore();
    chat.abortActiveStream(true);
    chat.currentSessionId = null;
    chat.sessions = [];
    chat.messages = [];
    chat.lastUsage = null;
    chat.lastError = null;
    chat.contextTokens = 0;
    chat.sessionTotalTokens = 0;
    chat.cacheZeroStreak = 0;
    chat.stopping = false;
    chat.agent = idleAgent();
    chat.mvuVariables = { stat_data: {}, display_data: {} };
    // 加载该角色 [InitVar] 初始变量条目(mvu 初始化数据)
    try {
      const initVars = await api.fetchInitVars(id);
      // 迟到守卫:以下每个 await 之后都要先核对当前角色,已切走则停止本次加载
      if (currentCharacterId.value !== id) return;
      chat.initVarEntries = initVars;
      // 兜底:端点为空时拉详情从 data_raw 世界书前端侧再过滤(谓词与解析全在前端,
      // 覆盖旧后端谓词大小写敏感漏掉小写 [initvar] 标签的场景——碧蓝卡状态栏全兜底值)
      if (Object.keys(chat.initVarEntries).length === 0) {
        const detail = await fetchCharacterDetail(id);
        if (currentCharacterId.value !== id) return;
        const rawEntries = (detail?.data_raw as { character_book?: { entries?: unknown } } | undefined)
          ?.character_book?.entries;
        const list = Array.isArray(rawEntries)
          ? rawEntries
          : rawEntries && typeof rawEntries === 'object'
            ? Object.values(rawEntries)
            : [];
        const fallback: Record<string, string> = {};
        for (const e of list as Array<{ comment?: unknown; content?: unknown }>) {
          if (typeof e?.comment === 'string' && typeof e.content === 'string' && isInitVarEntry(e.comment)) {
            fallback[e.comment] = e.content;
          }
        }
        if (Object.keys(fallback).length > 0) chat.initVarEntries = fallback;
      }
    } catch {
      // 失败兜底为空表同样受守卫约束:已切走时不得把新角色的已加载值清掉
      if (currentCharacterId.value === id) chat.initVarEntries = {};
    }
    try {
      await chat.loadSessions(id);
      // 迟到守卫:已切走则停止(否则 A 的会话列表与 sessionId 会覆盖 B)
      if (currentCharacterId.value !== id) return;
      if (chat.sessions.length > 0) {
        // 优先恢复该角色上次打开的会话;已删除则回退最近会话并刷新记忆
        const lastSid = readLastSessionId(id);
        const target = chat.sessions.find((s) => s.id === lastSid) ?? chat.sessions[0];
        chat.currentSessionId = target.id;
        writeLastSessionId(id, target.id);
        await chat.loadHistory(target.id);
      } else if (characters.value.find((c) => c.id === id)?.first_mes) {
        // 角色带开场白:自动新建会话,由后端注入开场白并显示
        await chat.newSession();
      }
    } catch (e) {
      console.error('加载会话失败', e);
      // 已切走时不把旧角色的失败写到全局提示上(重新选中该角色时会再次暴露)
      if (currentCharacterId.value === id) {
        useUiPrefsStore().dataLoadError = `加载会话失败:${(e as Error).message ?? e}`;
      }
    }
  }

  async function uploadCharacter(file: File): Promise<api.CharacterRecord> {
    const record = await api.uploadCharacter(file);
    await loadCharacters(false);
    await selectCharacter(record.id);
    return record;
  }

  async function deleteCharacter(id: string): Promise<void> {
    await api.deleteCharacter(id);
    characterDetails.delete(id);
    useUiPrefsStore().removePinnedCharacter(id);
    detailInflight.delete(id);
    scriptAuthorizationStore.revoke(id);
    scriptAuthorizations.value = scriptAuthorizationStore.list();
    scriptAuthVersion.value += 1;
    // 一并清理该角色卡的 HTML 渲染开关记忆与浏览位置记忆(随卡删除,不留孤儿数据)
    useUiPrefsStore().removeRenderHtmlOverride(id);
    removeCharacterPosition(id);
    await loadCharacters();
  }

  /** 授权当前角色脚本。授权前确保卡级脚本(tavern_helper)已纳入哈希——
   *  否则详情到达后哈希变化会让刚写入的授权立即失效,用户被迫点两次。 */
  async function authorizeCurrentCharacterScripts(): Promise<void> {
    const id = currentCharacterId.value;
    if (!id) return;
    const regexStore = useRegexScriptsStore();
    await regexStore.ensureRegexScriptsLoaded();
    const detail = await fetchCharacterDetail(id);
    const selected = characters.value.find((c) => c.id === id);
    const cardScripts = detail
      ? collectCardScripts(detail.data_raw as Record<string, unknown> | undefined)
      : [];
    const hash = await hashRegexScripts(
      mergedRegexScripts(regexStore.regexScripts, selected?.regex_scripts ?? []),
      cardScripts,
    );
    const prevGrant = scriptAuthorizationStore.list().find((g) => g.characterId === id);
    if (currentCharacterId.value === id) currentScriptHash.value = hash;
    scriptAuthorizationStore.grant(id, hash);
    scriptAuthorizations.value = scriptAuthorizationStore.list();
    scriptAuthVersion.value += 1;
    // 同步后端授权台账(L12 后端授权门;P1-3 起后端同步失败时回滚本地授权并 toast 告警,
    // 避免前端显示「已授权」而后端实际拒执的静默分叉)。
    try {
      const status = await api.getScriptAuthorization(id);
      if (status.current_hash) {
        await api.grantScriptAuthorization(id, status.current_hash);
      }
    } catch (e) {
      if (prevGrant) {
        scriptAuthorizationStore.grant(id, prevGrant.scriptHash);
      } else {
        scriptAuthorizationStore.revoke(id);
      }
      scriptAuthorizations.value = scriptAuthorizationStore.list();
      scriptAuthVersion.value += 1;
      console.warn('[脚本授权] 后端授权同步失败,已回滚本地授权:', e);
      showToast(`脚本授权同步失败：${(e as Error).message}`, 'error');
    }
  }

  function revokeCharacterScripts(characterId: string): void {
    scriptAuthorizationStore.revoke(characterId);
    scriptAuthorizations.value = scriptAuthorizationStore.list();
    scriptAuthVersion.value += 1;
    // 同步撤销后端授权(本地已撤销保安全;后端失败时给非阻塞提示,不静默吞错)
    void api.revokeScriptAuthorization(characterId).catch((e) => {
      console.warn('[脚本授权] 后端撤销同步失败:', e);
      showToast(`后端撤销脚本授权失败：${(e as Error).message}`, 'error');
    });
  }

  function isCharacterScriptAuthorized(characterId: string, scriptHash: string): boolean {
    return scriptAuthorizationStore.isAuthorized(characterId, scriptHash);
  }

  /** 更新角色提示词/开场白(description/first_mes/alternate_greetings),并同步本地列表 */
  async function updateCharacterPrompt(
    id: string,
    patch: { description?: string; first_mes?: string; alternate_greetings?: string[] },
  ): Promise<void> {
    const updated = await api.updateCharacter(id, patch);
    characterDetails.delete(id);
    const idx = characters.value.findIndex((c) => c.id === id);
    if (idx !== -1) {
      characters.value[idx].description = updated.description;
      characters.value[idx].data_raw = updated.data_raw;
      if (updated.first_mes !== undefined) characters.value[idx].first_mes = updated.first_mes;
      if (updated.alternate_greetings !== undefined) {
        characters.value[idx].alternate_greetings = updated.alternate_greetings;
      }
    }
  }

  /** 角色搜索框写入(组件只读 + action 写入;纯 UI 草稿,无持久化)。 */
  function setSearchQuery(query: string): void {
    searchQuery.value = query;
  }

  return {
    characters,
    currentCharacterId,
    searchQuery,
    setSearchQuery,
    currentScriptHash,
    scriptAuthorizations,
    currentCharacter,
    currentGreetings,
    currentCharacterName,
    currentScriptAuthorized,
    filteredCharacters,
    loadCharacters,
    selectCharacter,
    uploadCharacter,
    deleteCharacter,
    authorizeCurrentCharacterScripts,
    revokeCharacterScripts,
    isCharacterScriptAuthorized,
    updateCharacterPrompt,
    fetchCharacterDetail,
  };
});
