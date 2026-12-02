<script setup lang="ts">
import { computed, ref, watch } from 'vue';

const props = defineProps<{
  text: string;
  streaming: boolean;
  hasContent: boolean;
}>();

/** 用户手动切换后锁定开合偏好;否则流式纯思考阶段自动展开、正文到来或结束后自动收起 */
const manualChoice = ref<boolean | null>(null);

const isThinkingLive = computed(() => props.streaming && !props.hasContent);
const expanded = computed(() => manualChoice.value ?? isThinkingLive.value);
const charCount = computed(() => props.text.trim().length);

watch(
  () => props.streaming,
  (active, prev) => {
    if (prev && !active && manualChoice.value === null) {
      // 生成结束且用户未手动锁定时保持收起(expanded 自动变为 false)
      manualChoice.value = null;
    }
  },
);

function toggle(): void {
  manualChoice.value = !expanded.value;
}
</script>

<template>
  <div class="sv-thinking-box" :class="{ open: expanded, live: isThinkingLive }">
    <button
      type="button"
      class="sv-thinking-toggle"
      :aria-expanded="expanded"
      @click="toggle"
    >
      <span class="sv-thinking-caret" aria-hidden="true">{{ expanded ? '▾' : '▸' }}</span>
      <span v-if="isThinkingLive" class="sv-thinking-dot" aria-hidden="true" />
      <span class="sv-thinking-title">
        {{ isThinkingLive ? '思考中…' : '思考过程' }}
      </span>
      <span class="sv-thinking-meta">{{ charCount }} 字</span>
    </button>
    <div v-if="expanded" class="sv-thinking-body">
      <pre class="sv-thinking-pre">{{ text }}</pre>
    </div>
  </div>
</template>

<style scoped>
.sv-thinking-box {
  margin-bottom: var(--space-2);
  border: var(--bw-thin) solid var(--sv-line-strong);
  border-left: var(--bw) solid var(--sv-ink-faint);
  background: var(--sv-surface);
}
.sv-thinking-box.live {
  border-left-color: var(--sv-accent);
}
.sv-thinking-toggle {
  display: flex;
  align-items: center;
  gap: var(--space-1-5);
  width: 100%;
  padding: var(--space-1-5) var(--space-2-5);
  border: 0;
  background: transparent;
  color: var(--sv-ink-dim);
  font-size: var(--text-xs);
  text-align: left;
  cursor: pointer;
  transition: color var(--dur-fast) var(--ease-standard), background var(--dur-fast) var(--ease-standard);
}
.sv-thinking-toggle:hover {
  color: var(--sv-ink);
  background: var(--sv-white);
}
.sv-thinking-caret {
  flex-shrink: 0;
  font-size: var(--text-xs);
}
.sv-thinking-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--sv-accent);
  flex-shrink: 0;
  animation: sv-think-pulse var(--dur-pulse) var(--ease-standard) infinite;
}
.sv-thinking-title {
  font-weight: 600;
}
.sv-thinking-meta {
  margin-left: auto;
  color: var(--sv-ink-faint);
  font-variant-numeric: tabular-nums;
}
.sv-thinking-body {
  max-height: 280px;
  overflow-y: auto;
  padding: var(--space-2) var(--space-2-5);
  border-top: var(--bw-thin) solid var(--sv-line);
  background: var(--sv-white);
}
.sv-thinking-pre {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-word;
  font-family: inherit;
  font-size: var(--text-xs);
  line-height: 1.6;
  color: var(--sv-ink-soft);
}
@keyframes sv-think-pulse {
  0%, 100% { opacity: 0.35; }
  50% { opacity: 1; }
}
</style>
