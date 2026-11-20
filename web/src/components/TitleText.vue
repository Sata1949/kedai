<script setup lang="ts">
import { computed } from 'vue';

const props = defineProps<{ text: string }>();

// 题名优先在冒号、竖线或长破折号后折行。只绑定短编号与数字单位，任意长文本仍能折行。
const clauses = computed(() => props.text.split(/(?<=[：｜]|——)(?=.)/u).map(
  (clause) => clause.split(/(第[ \t]*\d{1,6}[ \t]*[章节期封号]|\b[A-Z]{1,10}-\d{1,6}\b|\b\d{1,2}:\d{2}\b)/u),
));
</script>

<template>
  <template v-for="(clause, index) in clauses" :key="index">
    <wbr v-if="index > 0" />
    <span :class="{ 'sv-title-phrase': clauses.length > 1 }"><template
      v-for="(part, i) in clause"
      :key="i"
    ><span v-if="i % 2" class="sv-title-unit">{{ part }}</span><template v-else>{{ part }}</template></template></span>
  </template>
</template>

<style scoped>
.sv-title-phrase {
  display: inline-block;
  max-inline-size: 100%;
  vertical-align: baseline;
  text-wrap: pretty;
}
.sv-title-unit {
  /* 在 320px 等常见窄屏内保持一组；极端窄容器仍可用 overflow-wrap 折行。 */
  display: inline-block;
  max-inline-size: 100%;
  font-variant-numeric: lining-nums tabular-nums;
}
</style>
