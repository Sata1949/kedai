<script setup lang="ts">
// 卡级脚本按钮栏（C9）：展示角色卡 tavern_helper 静态声明与运行期动态注册的可见按钮，
// 点击后向沙箱派发标准 `script_button_<name>` 事件。
import { triggerCardScriptButton, useCardScriptButtons } from '../utils/cardScriptButtons';

const buttons = useCardScriptButtons();
</script>

<template>
  <div v-if="buttons.length > 0" class="kd-script-buttons" role="toolbar" aria-label="角色卡脚本按钮">
    <span class="kd-script-buttons-label">卡脚本</span>
    <button
      v-for="btn in buttons"
      :key="btn.name"
      type="button"
      class="sv-btn ghost sv-btn-sm kd-script-btn"
      :title="btn.scriptName ? `${btn.scriptName} · ${btn.name}` : btn.name"
      @click="triggerCardScriptButton(btn.name)"
    >
      {{ btn.name }}
    </button>
  </div>
</template>

<style scoped>
.kd-script-buttons {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-1-5);
  padding: var(--space-1-5) var(--space-3);
  border-top: var(--bw-thin) solid var(--sv-line);
  background: var(--sv-surface);
}
.kd-script-buttons-label {
  font-size: var(--text-2xs);
  color: var(--sv-ink-faint);
  user-select: none;
}
.kd-script-btn {
  max-width: 220px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
