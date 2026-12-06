<script setup lang="ts">
// 马列维奇 1916《至上主义构图：红梁上的蓝矩形》× 利西茨基 1919《红楔击白 / 普朗 19D》纯内联矢量画幅。
// 仅在角色扮演首屏空态展示，进入对话后主动退让至边框与输入台，保证 78% 静阅读面零干扰。
defineProps<{
  /** 主题变体：dark = 暗房构成红楔光绘，light = 樱宣至上主义矿石构成 */
  variant?: 'light' | 'dark';
  /** 移动端紧凑印章模式 */
  compact?: boolean;
}>();
</script>

<template>
  <div class="sv-proun-host" aria-hidden="true">
  <!-- 移动端紧凑普朗几何印章 -->
  <svg
    v-if="compact"
    viewBox="0 0 180 132"
    xmlns="http://www.w3.org/2000/svg"
    class="sv-proun-svg sv-proun-compact"
    aria-hidden="true"
  >
    <template v-if="variant === 'dark'">
      <circle cx="118" cy="54" r="36" fill="none" stroke="#e6e0d5" stroke-opacity="0.22" stroke-width="1" stroke-dasharray="2 3" />
      <polygon points="56,16 146,8 154,74 64,82" fill="#262632" fill-opacity="0.92" stroke="#474756" stroke-width="1" />
      <circle cx="136" cy="40" r="19" fill="#e3a82b" stroke="none" />
      <circle cx="136" cy="40" r="10" fill="#121215" stroke="none" />
      <polygon points="18,92 122,46 44,108" fill="#e5322b" stroke="none" />
      <g transform="rotate(-28 106 48)">
        <rect x="74" y="32" width="54" height="20" fill="#e6e0d5" stroke="none" />
      </g>
      <rect x="108" y="80" width="36" height="36" fill="#1a1a20" stroke="#e6e0d5" stroke-width="1.8" />
      <rect x="114" y="86" width="12" height="12" fill="#e5322b" stroke="none" />
    </template>
    <template v-else>
      <circle cx="118" cy="54" r="36" fill="none" stroke="#141113" stroke-opacity="0.22" stroke-width="1" stroke-dasharray="2 3" />
      <polygon points="56,16 146,8 154,74 64,82" fill="#e6b8c3" fill-opacity="0.80" stroke="none" />
      <circle cx="136" cy="40" r="20" fill="#d9a02b" stroke="none" />
      <g transform="rotate(-28 96 66)">
        <rect x="16" y="60" width="148" height="15" fill="#d42a23" stroke="none" />
        <rect x="34" y="82" width="90" height="3.5" fill="#141113" stroke="none" />
      </g>
      <g transform="rotate(-28 106 48)">
        <rect x="74" y="32" width="54" height="22" fill="#1b408c" stroke="none" />
      </g>
      <rect x="108" y="80" width="38" height="38" fill="#141113" stroke="none" />
      <rect x="114" y="86" width="10" height="2.5" fill="#fcf9f5" stroke="none" />
      <rect x="114" y="91" width="6" height="2.5" fill="#d42a23" stroke="none" />
    </template>
  </svg>

  <!-- 桌面端暗房普朗 · 红楔光绘 -->
  <svg
    v-else-if="variant === 'dark'"
    viewBox="0 0 420 320"
    xmlns="http://www.w3.org/2000/svg"
    class="sv-proun-svg"
    aria-hidden="true"
  >
    <line x1="20" y1="244" x2="398" y2="244" stroke="#e6e0d5" stroke-opacity="0.16" stroke-width="1" />
    <line x1="274" y1="12" x2="274" y2="306" stroke="#e6e0d5" stroke-opacity="0.16" stroke-width="1" />
    <circle cx="246" cy="168" r="106" fill="none" stroke="#e6e0d5" stroke-opacity="0.22" stroke-width="1.1" stroke-dasharray="3 4" />
    <circle cx="246" cy="168" r="66" fill="none" stroke="#e5322b" stroke-opacity="0.38" stroke-width="1" />
    <polygon points="154,50 302,30 318,154 170,174" fill="#262632" fill-opacity="0.92" stroke="#474756" stroke-width="1" />
    <circle cx="318" cy="104" r="42" fill="#e3a82b" stroke="none" />
    <circle cx="318" cy="104" r="22" fill="#121215" stroke="none" />
    <polygon points="54,220 278,116 112,254" fill="#e5322b" stroke="none" />
    <g transform="rotate(-29 236 138)">
      <rect x="172" y="94" width="124" height="44" fill="#e6e0d5" stroke="none" />
      <rect x="180" y="102" width="38" height="4" fill="#121215" stroke="none" />
    </g>
    <rect x="242" y="190" width="76" height="76" fill="#1a1a20" stroke="#e6e0d5" stroke-width="2" />
    <rect x="254" y="202" width="24" height="24" fill="#e5322b" stroke="none" />
    <rect x="284" y="202" width="22" height="5" fill="#e6e0d5" stroke="none" />
    <rect x="284" y="212" width="14" height="3" fill="#e3a82b" stroke="none" />
    <rect x="342" y="208" width="22" height="22" fill="#3a68c8" stroke="none" transform="rotate(14 353 219)" />
    <circle cx="132" cy="244" r="6" fill="#e6e0d5" stroke="none" />
    <circle cx="152" cy="244" r="3.5" fill="#e5322b" stroke="none" />
    <rect x="74" y="266" width="68" height="2.5" fill="#e6e0d5" fill-opacity="0.7" stroke="none" />
    <text x="398" y="288" text-anchor="end" fill="#938d84" stroke="none" font-family="Cascadia Code, monospace" font-size="9" letter-spacing="2.2">DARKROOM · PROUN № 02</text>
  </svg>

  <!-- 桌面端樱宣至上主义 · 马列维奇 1916 红梁悬蓝 -->
  <svg
    v-else
    viewBox="0 0 420 320"
    xmlns="http://www.w3.org/2000/svg"
    class="sv-proun-svg"
    aria-hidden="true"
  >
    <line x1="20" y1="244" x2="398" y2="244" stroke="#141113" stroke-opacity="0.18" stroke-width="1" />
    <line x1="274" y1="12" x2="274" y2="306" stroke="#141113" stroke-opacity="0.18" stroke-width="1" />
    <circle cx="246" cy="168" r="106" fill="none" stroke="#141113" stroke-opacity="0.22" stroke-width="1.1" stroke-dasharray="3 4" />
    <path d="M 148 110 A 118 118 0 0 1 348 136" fill="none" stroke="#141113" stroke-width="1.6" stroke-opacity="0.52" />
    <polygon points="154,50 302,30 318,154 170,174" fill="#e6b8c3" fill-opacity="0.78" stroke="none" />
    <circle cx="318" cy="104" r="44" fill="#d9a02b" stroke="none" />
    <g transform="rotate(-29 220 172)">
      <rect x="44" y="160" width="336" height="32" fill="#d42a23" stroke="none" />
      <rect x="82" y="204" width="194" height="6" fill="#141113" stroke="none" />
      <rect x="288" y="204" width="52" height="6" fill="#d42a23" stroke="none" />
    </g>
    <g transform="rotate(-29 236 138)">
      <rect x="172" y="98" width="116" height="48" fill="#1b408c" stroke="none" />
    </g>
    <rect x="242" y="190" width="76" height="76" fill="#141113" stroke="none" />
    <rect x="252" y="200" width="20" height="3.5" fill="#fcf9f5" stroke="none" />
    <rect x="252" y="208" width="11" height="3.5" fill="#d42a23" stroke="none" />
    <polygon points="84,74 190,128 138,146" fill="#141113" stroke="none" />
    <polygon points="118,82 176,112 151,121" fill="#d42a23" stroke="none" />
    <rect x="342" y="210" width="22" height="22" fill="#1b408c" stroke="none" transform="rotate(14 353 221)" />
    <rect x="334" y="248" width="44" height="5" fill="#d9a02b" stroke="none" />
    <circle cx="132" cy="244" r="7" fill="#141113" stroke="none" />
    <circle cx="152" cy="244" r="3.5" fill="#d42a23" stroke="none" />
    <rect x="74" y="266" width="68" height="2.5" fill="#141113" stroke="none" />
    <text x="398" y="288" text-anchor="end" fill="#5b4d50" stroke="none" font-family="Cascadia Code, monospace" font-size="9" letter-spacing="2.2">PROUN · № 01 / 1916–2026</text>
  </svg>
  </div>
</template>

<style scoped>
.sv-proun-svg {
  display: block;
  width: 100%;
  max-width: 396px;
  height: auto;
  margin-left: auto;
}
.sv-proun-compact {
  width: 148px;
  max-width: 148px;
  height: auto;
  flex: none;
}
</style>
