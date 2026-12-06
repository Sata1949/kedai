<script setup lang="ts">
// 角色模式中栏:搜索 / 空态 / 角色列表 / 长按与右键菜单（C-2A，2026-10-25）。
// 点击选中、长按等价右键；提示词编辑交给 CharacterPromptEditor，删除仍走 store action。
import { computed, onUnmounted, ref } from 'vue';
import { storeToRefs } from 'pinia';
import { useAppStore } from '../../store';
import { askConfirm, showToast } from '../../composables/useFeedback';
import CharacterPromptEditor from './CharacterPromptEditor.vue';
import type { CharacterRecord } from '../../api';

const store = useAppStore();
const { filteredCharacters, characters, currentCharacterId, pinnedCharacterIds, characterSortMode } = storeToRefs(store);

const pinnedSet = computed(() => new Set(pinnedCharacterIds.value));
const SORT_LABELS: Record<'default' | 'name' | 'recent', string> = {
  default: '默认排序',
  name: '按名称',
  recent: '最近导入',
};
const sortOrderCycle: Array<'default' | 'name' | 'recent'> = ['default', 'name', 'recent'];
function cycleSortMode(): void {
  const idx = sortOrderCycle.indexOf(characterSortMode.value);
  const next = sortOrderCycle[(idx + 1) % sortOrderCycle.length];
  store.setCharacterSortMode(next);
}

function togglePinChar(c: CharacterRecord): void {
  store.togglePinCharacter(c.id);
  closeCtx();
}

onUnmounted(() => {
  cancelLongPress();
});

/** 角色搜索框只读 store + action 写入;纯 UI 过滤草稿,无持久化。 */
function onSearchInput(ev: Event): void {
  store.setSearchQuery((ev.target as HTMLInputElement).value);
}

function avatarFile(avatarPath: string | null): string {
  if (!avatarPath) return '';
  return avatarPath.split(/[\\/]/).pop() ?? '';
}

function avatarClass(id: string, index: number): string {
  const n = (id.charCodeAt(0) || 0) + index;
  const mod = n % 4;
  if (mod === 1) return 'alt-blue glyph-cobalt';
  if (mod === 2) return 'alt-red glyph-cinnabar';
  if (mod === 3) return 'glyph-charcoal';
  return 'glyph-ink';
}

function padIdx(i: number): string {
  return String(i + 1).padStart(2, '0');
}

// ===== 右键菜单(编辑提示词 / 删除) =====
const ctxMenu = ref<{ x: number; y: number; char: CharacterRecord } | null>(null);

/** 长按菜单的坐标基准:「右键」在触屏上不存在,以长按等价替代。
 *  长按触发后需吞掉随后到来的 click,否则会连带选中该角色(用户本意只是开菜单)。 */
let longPressTimer: ReturnType<typeof setTimeout> | null = null;
let longPressOrigin: { x: number; y: number } | null = null;
let suppressClick = false;

const LONG_PRESS_MS = 500;
/** 手指位移超过此阈值视为滚动/拖拽,取消长按(避免滑动列表时误弹菜单) */
const LONG_PRESS_MOVE_TOLERANCE = 10;

function openCtxMenuAt(x: number, y: number, c: CharacterRecord): void {
  const clampedX = Math.min(x, window.innerWidth - 168);
  const clampedY = Math.min(y, window.innerHeight - 96);
  ctxMenu.value = { x: clampedX, y: clampedY, char: c };
}

function openCtxMenu(e: MouseEvent, c: CharacterRecord): void {
  e.preventDefault();
  openCtxMenuAt(e.clientX, e.clientY, c);
}

function cancelLongPress(): void {
  if (longPressTimer) {
    clearTimeout(longPressTimer);
    longPressTimer = null;
  }
  longPressOrigin = null;
}

function onCharTouchStart(e: TouchEvent, c: CharacterRecord): void {
  const touch = e.touches[0];
  if (!touch) return;
  longPressOrigin = { x: touch.clientX, y: touch.clientY };
  cancelLongPressTimerOnly();
  longPressTimer = setTimeout(() => {
    longPressTimer = null;
    const origin = longPressOrigin;
    longPressOrigin = null;
    if (!origin) return;
    suppressClick = true;
    openCtxMenuAt(origin.x, origin.y, c);
  }, LONG_PRESS_MS);
}

function onCharTouchMove(e: TouchEvent): void {
  if (!longPressTimer || !longPressOrigin) return;
  const touch = e.touches[0];
  if (!touch) return;
  const moved = Math.abs(touch.clientX - longPressOrigin.x) + Math.abs(touch.clientY - longPressOrigin.y);
  if (moved > LONG_PRESS_MOVE_TOLERANCE) cancelLongPressTimerOnly();
}

function cancelLongPressTimerOnly(): void {
  if (longPressTimer) {
    clearTimeout(longPressTimer);
    longPressTimer = null;
  }
}

/** 点击角色:长按已弹菜单时吞掉本次 click(仅吞一次) */
function onCharClick(c: CharacterRecord): void {
  if (suppressClick) {
    suppressClick = false;
    return;
  }
  void store.selectCharacter(c.id);
  if (typeof window !== 'undefined' && window.innerWidth <= 767) store.closeSidebar();
}

function closeCtx(): void {
  ctxMenu.value = null;
  cancelLongPress();
  suppressClick = false;
}

// ===== 编辑角色提示词 / 开场白 =====
const editingChar = ref<CharacterRecord | null>(null);

function openPromptEditor(c: CharacterRecord): void {
  editingChar.value = c;
  closeCtx();
}

// ===== 删除角色 =====
async function deleteChar(c: CharacterRecord): Promise<void> {
  closeCtx();
  const ok = await askConfirm({
    title: '删除角色',
    message: `确定删除角色「${c.chara_name}」？其会话与消息将一并删除。`,
    confirmText: '删除',
    danger: true,
  });
  if (!ok) return;
  try {
    await store.deleteCharacter(c.id);
  } catch (e) {
    showToast(`删除角色失败：${(e as Error).message}`, 'error');
  }
}
</script>

<template>
  <div class="min-h-0 flex-1 flex flex-col">
    <div class="sv-char-toolbar">
      <input
        :value="store.searchQuery"
        type="text"
        placeholder="搜索角色..."
        class="sv-search sv-char-search"
        @input="onSearchInput"
      />
      <button
        type="button"
        class="sv-char-sort-btn"
        :title="`切换排序（当前：${SORT_LABELS[characterSortMode]}）`"
        @click="cycleSortMode"
      >
        {{ SORT_LABELS[characterSortMode] }}
      </button>
    </div>

    <div v-if="characters.length === 0" class="sv-empty compact">
      <div class="sv-empty-geo mb10">
        <span class="sq black" />
        <i class="diag" />
      </div>
      <p class="sub">暂无角色</p>
      <p class="hint">点击下方「导入角色卡」开始</p>
    </div>

    <div v-if="characters.length > 0" class="sv-char-idx-head" aria-hidden="true">
      <span>INDEX // 角色目录</span>
      <span class="sv-tnum">{{ String(filteredCharacters.length).padStart(2, '0') }}</span>
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto sv-char-scroll">
      <button
        v-for="(c, idx) in filteredCharacters"
        :key="c.id"
        class="sv-char-item"
        :class="{ active: c.id === currentCharacterId }"
        @click="onCharClick(c)"
        @contextmenu="openCtxMenu($event, c)"
        @touchstart.passive="onCharTouchStart($event, c)"
        @touchmove.passive="onCharTouchMove($event)"
        @touchend="cancelLongPress"
        @touchcancel="cancelLongPress"
      >
        <span class="sv-char-idx sv-tnum" aria-hidden="true">{{ padIdx(idx) }}</span>
        <span class="sv-avatar small char" :class="avatarClass(c.id, idx)">
          <img v-if="c.avatar_path" :src="`/api/avatars/${avatarFile(c.avatar_path)}`" alt="" />
          <template v-else>{{ c.chara_name.charAt(0) }}</template>
        </span>
        <span class="min-w-0 flex-1">
          <span class="sv-char-name-row">
            <span class="sv-char-name">{{ c.chara_name }}</span>
            <span v-if="pinnedSet.has(c.id)" class="sv-char-pin" title="已置顶">置顶</span>
          </span>
          <span class="sv-char-desc">{{ c.description || '无提示词' }}</span>
        </span>
      </button>

      <!-- 列表下方引导(UIPOL-2/A4):角色只有一两张时,角色区剩下 400 余 px 没有任何内容的
           粉色空地,一张卡孤零零贴在顶部,观感像「没排完」。这里补一条低调的引导语,
           与任务历史空态的 01/02/03 三步引导同一套语气(次级灰 + 12px,不用装饰色块),
           内容归零时不重复——上面的「暂无角色」空态已经讲清楚了。 -->
      <p v-if="characters.length > 0 && !store.searchQuery.trim()" class="sv-char-empty">
        更多角色可从下方「导入角色卡」继续添加 · 右键或长按可编辑提示词
      </p>
      <p v-else-if="characters.length > 0 && filteredCharacters.length === 0" class="sv-char-empty">没有匹配的角色</p>
    </div>

    <!-- 角色操作菜单(编辑提示词 / 删除)。
         Teleport 到 body 是必需的:移动端侧栏抽屉带 transform + overflow-y:auto,
         而 transform 祖先会成为 position:fixed 后代的包含块,导致菜单定位偏移、
         遮罩只盖住侧栏、且被 overflow 裁切。挂到 body 后按视口坐标正常定位。 -->
    <Teleport to="body">
      <div v-if="ctxMenu" class="sv-ctx-mask" @click="closeCtx" @contextmenu.prevent="closeCtx">
        <div class="sv-ctx-menu" :style="{ left: `${ctxMenu.x}px`, top: `${ctxMenu.y}px` }" @click.stop>
          <div class="sv-ctx-title">{{ ctxMenu.char.chara_name }}</div>
          <button class="sv-ctx-item" @click="openPromptEditor(ctxMenu.char)">
            <svg viewBox="0 0 24 24">
              <path d="M12 20h9" />
              <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z" />
            </svg>
            编辑提示词
          </button>
          <button class="sv-ctx-item" @click="togglePinChar(ctxMenu.char)">
            <svg viewBox="0 0 24 24">
              <path d="M12 17v5" />
              <path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16h14v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
            </svg>
            {{ pinnedSet.has(ctxMenu.char.id) ? '取消置顶' : '置顶角色' }}
          </button>
          <button class="sv-ctx-item danger" @click="deleteChar(ctxMenu.char)">
            <svg viewBox="0 0 24 24">
              <path d="M3 6h18" />
              <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6" />
              <path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
              <path d="M10 11v6" />
              <path d="M14 11v6" />
            </svg>
            删除角色
          </button>
        </div>
      </div>
    </Teleport>

    <!-- 编辑角色提示词模态框(同样 Teleport:见上,侧栏 transform 会破坏 fixed 定位) -->
    <CharacterPromptEditor
      v-if="editingChar"
      :character="editingChar"
      @close="editingChar = null"
    />
  </div>
</template>

<style scoped>
.sv-char-toolbar {
  display: flex;
  align-items: stretch;
  gap: var(--space-1-5);
  margin-bottom: var(--space-2);
}
.sv-char-search {
  flex: 1;
  min-width: 0;
  height: var(--control-h-sm);
  padding: 0 var(--space-2-5);
  margin: 0;
}
.sv-char-sort-btn {
  flex-shrink: 0;
  height: var(--control-h-sm);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0 var(--space-2);
  border: var(--bw) solid var(--sv-line-strong);
  background: var(--sv-white);
  color: var(--sv-ink-soft);
  font-size: var(--text-xs);
  line-height: 1;
  white-space: nowrap;
  cursor: pointer;
}
.sv-char-sort-btn:hover {
  border-color: var(--sv-ink);
  color: var(--sv-ink);
}
.sv-char-name-row {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  min-width: 0;
}
.sv-char-pin {
  flex-shrink: 0;
  font-size: var(--text-xs);
  padding: 0 var(--space-1);
  border: 1px solid var(--sv-ink);
  color: var(--sv-ink);
  line-height: 1.3;
}
/* 角色区引导(UIPOL-2/A4):只在列表有内容时出现,补住「角色区下半截一片空地」的失重感。
   语气与任务历史空态一致——次级灰 + 12px,不做卡片、不加边框,避免与真实条目抢注意力。 */
.sv-char-empty {
  margin: var(--space-3) 0 var(--space-2);
  padding-top: var(--space-3);
  border-top: 1px dashed var(--sv-line-strong);
  font-size: var(--text-xs);
  line-height: var(--lh-body);
  color: var(--sv-ink-faint);
}
/* V4 利西茨基《为声音而作》档案索引头、几何印章与实体右凸拇指索引 */
.sv-char-idx-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0 var(--space-1) var(--space-2);
  border-bottom: 1px solid var(--sv-line);
  font-family: var(--font-mono);
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.14em;
  color: var(--sv-ink-faint);
}
.sv-char-scroll { padding-right: 0; }
.sv-char-idx {
  flex: none;
  width: 20px;
  font-family: var(--font-mono);
  font-size: var(--text-2xs);
  font-weight: 700;
  color: var(--sv-ink-faint);
}
.sv-char-item { position: relative; }
.sv-char-item.active::after {
  content: '';
  position: absolute;
  right: 0;
  top: 0;
  bottom: 0;
  width: 6px;
  background: var(--sv-red);
}
.sv-char-item.active .sv-char-idx { color: var(--sv-yellow); }
.sv-char-item.active .sv-char-pin {
  border-color: var(--sv-yellow);
  color: var(--sv-yellow);
}
/* 4 款马列维奇/利西茨基几何印章头像(无图片时呈现馆藏构成几何记号) */
.sv-avatar.small.char {
  position: relative;
  font-family: var(--font-reading-title);
  font-weight: 700;
}
.sv-avatar.small.char.glyph-ink {
  box-shadow: inset 0 3px 0 var(--sv-red), inset -7px -7px 0 var(--sv-blue);
}
.sv-avatar.small.char.glyph-cobalt {
  box-shadow: inset 0 -3px 0 var(--sv-red), inset -6px 6px 0 var(--sv-yellow);
}
.sv-avatar.small.char.glyph-cinnabar {
  box-shadow: inset 0 3px 0 var(--sv-yellow), inset -7px -7px 0 #141113;
}
.sv-avatar.small.char.glyph-charcoal {
  background: #2c2629;
  box-shadow: inset 4px 0 0 var(--sv-pink), inset -6px 6px 0 var(--sv-yellow);
}
</style>
