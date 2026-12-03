<script setup lang="ts">
// arch-allow-file: 设置表单以 v-model 直写 store 草稿,保存统一走 queueSettingsSave;逐字段 action 只增加转发层。
// 设置区:生成参数(温度/Top-P/长度/上下文窗口/工具轮次 + 压缩/记忆/子代理参数)。
// 从 SettingsModal.vue 双模板合并而来:取 standalone 超集版本(embedded 分支缺失
// 压缩模式/记忆蒸馏/子代理等字段,属模板漂移,合并后两模式一致)。
// 数值字段的默认值由 stores/genSettings.ts 的 loadSettings 集中 `?? 默认` 兜底,
// 本组件不再逐个兜(onMounted 里曾只兜 3 个字段,既冗余又误导)。
import { computed, ref, watch } from 'vue';
import { useAppStore } from '../../store';
import { storeToRefs } from 'pinia';
import { useGenerationParams } from '../../composables/useDataManager';
import {
  initialPendingTier,
  TASK_PARAM_TIER_LABELS,
  TASK_TEAM_BUDGET_MAX_SECS,
  TASK_TEAM_BUDGET_MIN_SECS,
  type TaskParamTier,
  type TaskParamTierOrCustom,
} from '../../stores/genSettings';

withDefaults(
  defineProps<{
    /** 是否显示(embedded 模式按 activeSection 切换;standalone 恒 true) */
    show?: boolean;
  }>(),
  {
    show: true,
  },
);

const store = useAppStore();
// 生成参数直接绑定 store(storeToRefs),与 useGenerationParams 内部保存逻辑读写同一 store
const {
  temperature,
  topP,
  maxTokens,
  maxContextTokens,
  maxToolRounds,
  maxFlowCallDepth,
  maxFlowCallsPerTask,
  defaultNodeMaxContext,
  toolHistoryKeepRounds,
  toolHistoryBudgetTokens,
  sessionTokenBudget,
  sessionBudgetAction,
  loopGuardSemanticWindow,
  loopGuardSemanticMinCalls,
  loopGuardSemanticMaxDistinct,
  taskStepBudgetSecs,
  taskTotalBudgetSecs,
  taskTeamBudgetSecs,
  taskIdleTimeoutSecs,
  compactionMode,
  compactionThreshold,
  compactionKeepRecent,
  compactionSnipBytes,
  memoryDistillEnabled,
  memoryInjectLimit,
  memoryInjectCharBudget,
  memoryMaxEntries,
  worldbookSyncCharacterEnabled,
  worldbookSyncGlobalEnabled,
  subagentMaxDepth,
  subagentMaxConcurrency,
  subagentResultMaxChars,
} = storeToRefs(store);

const {
  tempLabel,
  topPLabel,
  ctxLabel,
  saveParams,
  paramsMsg,
  saveParamsNow,
  taskRecSaving,
  taskRecMsg,
  currentTaskTier,
  applyTaskTier,
} = useGenerationParams();

/**
 * 任务参数档位下拉的**待应用值**(不写 store:避免直写基线增长)。
 *
 * 初值必须跟随当前识别结果,不能恒为 `'task'`——否则当前是保守/极限档时下拉仍显示
 * 「任务优先档（默认）」,点「应用档位」还会把用户的档位悄悄改回任务优先档
 * (2026-11-07 修复「档位看似锁死在任务优先档」)。
 */
const pendingTier = ref<TaskParamTier>(initialPendingTier(currentTaskTier.value));

/**
 * 用户在**别处**改了参数(手动微调、「保存为默认参数」、切模式重载)后,让下拉重新
 * 对齐识别结果——但**不覆盖用户刚在下拉里做出的、尚未点击应用的临时选择**。
 *
 * 判据:`pendingTier` 仍等于「上次同步时的识别档」即认为用户没动过下拉,可以跟随;
 * 一旦用户主动选了别的档,两者不相等,就保留他的选择直到应用或下次对齐。
 * `custom` 期间不推进 `lastSyncedTier`(基准仍是上一个具体档),这样从 custom 回到
 * 某个具体档时,「用户有没有动过下拉」的判断仍以他最后一次看到的档位为准。
 */
let lastSyncedTier: TaskParamTierOrCustom = currentTaskTier.value;
watch(currentTaskTier, (next) => {
  if (next === 'custom') return; // 自定义档不往三档之一硬塞(见 initialPendingTier)
  if (pendingTier.value === initialPendingTier(lastSyncedTier)) {
    pendingTier.value = next;
  }
  lastSyncedTier = next;
});

/** 当前识别结果的中文标签;custom 明确说明原因 */
const currentTierLabel = computed(() => {
  const tier = currentTaskTier.value;
  return tier === 'custom' ? '自定义（手动改过任一项）' : TASK_PARAM_TIER_LABELS[tier];
});

/** 任务模式缺省块(TM-SET-1)仅任务模式显示;角色扮演侧缺省不同(0.8 / 0.9 / 扁平输出上限) */
const isTaskMode = computed(() => store.appMode === 'task');

/** 团队总预算「不限」态:0 与 >1200 都是服务端的不限语义(>1200 会在写入时归一为 0) */
const teamBudgetUnlimited = computed(
  () => taskTeamBudgetSecs.value === 0 || taskTeamBudgetSecs.value > TASK_TEAM_BUDGET_MAX_SECS,
);

/** 输入框只在明确的「不限」(0)时禁用;>1200 仍在编辑中,需保留输入以便 change 归一 */
const teamBudgetInputDisabled = computed(() => taskTeamBudgetSecs.value === 0);

/** 失焦/变更时归一(写入逻辑在 store action 内,组件只转发事件) */
function onTeamBudgetChange(): void {
  store.normalizeTaskTeamBudget();
}

/** 勾选「不限」= 0;取消勾选回到可调上限(默认值),而不是回退到某个隐藏的旧值 */
function onTeamBudgetUnlimitedChange(event: Event): void {
  store.setTaskTeamBudgetUnlimited((event.target as HTMLInputElement).checked);
}
</script>

<template>
  <div v-show="show" class="sv-field">
    <div class="sv-field-label"><span class="sv-supreme pink" /> 生成参数</div>
    <div class="sv-stack">
      <div>
        <div class="sv-range-label">
          随机性(Temperature) <span class="sv-range-val">{{ tempLabel }}</span>
        </div>
        <div class="sv-range-row">
          <input
            v-model.number="temperature"
            type="range"
            min="0"
            max="2"
            step="0.05"
            class="sv-range"
          />
          <output>{{ (temperature ?? 0).toFixed(2) }}</output>
        </div>
        <div class="sv-range-hints"><span>稳定 · 严谨</span><span>多样 · 创意</span></div>
      </div>
      <div>
        <div class="sv-range-label">
          核采样(Top-P) <span class="sv-range-val">{{ topPLabel }}</span>
        </div>
        <div class="sv-range-row">
          <input v-model.number="topP" type="range" min="0" max="1" step="0.01" class="sv-range" />
          <output>{{ (topP ?? 0).toFixed(2) }}</output>
        </div>
        <div class="sv-range-hints"><span>严格 · 确定</span><span>宽松 · 多样</span></div>
      </div>
      <div>
        <div class="sv-range-label">最大生成长度</div>
        <div class="sv-range-row">
          <!-- 上限与后端 `default_max_tokens` 校验区间(1..=131072)一致。
               超大区间下拖动精度有限,故同排保留数字输入用于精确录入。 -->
          <input
            v-model.number="maxTokens"
            type="range"
            min="128"
            max="131072"
            step="1"
            class="sv-range"
          />
          <input
            v-model.number="maxTokens"
            type="number"
            min="1"
            max="131072"
            step="1"
            class="sv-input inject-num"
            title="单次生成的最大输出 token 数(含推理模型的 reasoning 消耗)"
          />
        </div>
        <div class="sv-range-hints"><span>128 · 省钱</span><span>131072 · 上限</span></div>
      </div>
      <!-- 最大上下文窗口 / 压缩 / 记忆:仅角色扮演(聊天)消费;任务模式下隐藏(TM-SET-3),
           避免「改了在任务里不生效」的死写(批量保存路径同步按模式过滤,见 useDataManager)。 -->
      <template v-if="!isTaskMode">
        <div>
          <div class="sv-range-label">
            最大上下文窗口(Token) <span class="sv-range-val">{{ ctxLabel }}</span>
          </div>
          <div class="sv-range-row">
            <input
              v-model.number="maxContextTokens"
              type="range"
              min="65536"
              max="1048576"
              step="1024"
              class="sv-range"
            />
            <output>{{ (maxContextTokens ?? 0).toLocaleString() }}</output>
          </div>
          <div class="sv-range-hints"><span>64k · 最低</span><span>1M · 上限</span></div>
          <p class="sv-note">超出上限时按时间裁剪最旧的历史消息(角色设定始终保留)。</p>
        </div>
      </template>
      <template v-if="!isTaskMode">
        <div class="sv-inp-row">
          <label class="sv-inp-tag" title="聊天 AGENT 工具轮次上限">聊天 AGENT 工具轮次上限</label>
          <input
            v-model.number="maxToolRounds"
            type="number"
            min="1"
            max="200"
            step="1"
            class="sv-input inject-num"
            title="聊天 AGENT 模式工具循环轮次上限(每轮可执行多个工具调用;默认 32)。任务模式已取消默认轮次限制,本项不再生效"
          />
          <span class="sv-note">仅聊天 AGENT 生效（1-200，默认 32）；任务模式默认不限轮次</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag" title="仅聊天侧生效">聊天工具历史保留轮数</label>
          <input
            v-model.number="toolHistoryKeepRounds"
            type="number"
            min="1"
            max="32"
            step="1"
            class="sv-input inject-num"
            title="仅聊天侧按此轮数处理工具历史；任务侧按输入预算做阶段压缩，不逐轮改写中段历史"
          />
          <span class="sv-note">仅聊天侧生效（1-32，默认 16）；任务侧不使用轮数裁剪</span>
        </div>
      </template>
      <!-- 流程调用闸与节点默认上下文(A 批 A3/A4):三者都是**任务侧**设置,仅任务模式显示(P1-2) -->
      <template v-if="isTaskMode">
        <div class="sv-inp-row">
          <label class="sv-inp-tag">流程调用深度</label>
          <input
            v-model.number="maxFlowCallDepth"
            type="number"
            min="1"
            max="5"
            step="1"
            class="sv-input inject-num"
            title="任务里节点用 run_flow 工具逐层调用流程的嵌套深度上限(1-5,默认 5);静态子流程(sub_flow_id)的嵌套上限另有 3 层的结构限制"
          />
          <span class="sv-note">任务侧：流程动态调用嵌套深度（1-5，默认 5）</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag" title="每任务调用上限">每任务调用上限</label>
          <input
            v-model.number="maxFlowCallsPerTask"
            type="number"
            min="1"
            max="64"
            step="1"
            class="sv-input inject-num"
            title="单个任务内流程调用(run_flow)的次数上限(1-64,默认 64);达到后该任务不再允许新的流程调用"
          />
          <span class="sv-note">任务侧：单个任务的流程调用次数上限（1-64，默认 64）</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag" title="节点默认上下文">节点默认上下文</label>
          <input
            v-model.number="defaultNodeMaxContext"
            type="number"
            min="0"
            max="1048576"
            step="1"
            class="sv-input inject-num"
            placeholder="0 = 不裁剪"
            title="节点自己没写「上下文上限」时用的默认 token 上限(0 = 不裁剪,默认;否则 256-1048576);节点级配置优先"
          />
          <span class="sv-note"
            >任务侧：节点未单独设置时的输入 token 上限（0 = 不裁剪，否则 256-1048576）</span
          >
        </div>
      </template>
      <div class="sv-inp-row">
        <label class="sv-inp-tag" title="工具历史 token 预算">工具历史 token 预算</label>
        <input
          v-model.number="toolHistoryBudgetTokens"
          type="number"
          min="0"
          max="1048576"
          step="1024"
          class="sv-input inject-num"
          title="聊天侧限制工具历史；任务侧取非零值与上下文窗口较小者作为输入预算，80%触发阶段压缩。0只解除额外历史预算，不解除任务输入窗口"
        />
        <span class="sv-note"
          >0 = 不额外收紧；否则 1024-1048576（默认 131072）。任务仍受输入窗口约束</span
        >
      </div>
      <div class="sv-inp-row">
        <label class="sv-inp-tag" title="单次生成 token 预算">单次生成 token 预算</label>
        <input
          v-model.number="sessionTokenBudget"
          type="number"
          min="0"
          max="1000000000"
          step="1024"
          class="sv-input inject-num"
          title="单次生成内工具循环累计 token(prompt+completion)上限;0 = 关闭(默认)。达到上限按下一项的动作处置"
        />
        <span class="sv-note">0 = 关闭；否则 1024-1000000000(默认 0)</span>
      </div>
      <div class="sv-inp-row">
        <label class="sv-inp-tag">预算超限动作</label>
        <select
          v-model="sessionBudgetAction"
          class="sv-select"
          title="warn = 只在推理链提示一次并继续;stop = 提示后停止本轮工具循环(已生成正文与用量照常保留)"
        >
          <option value="warn">warn · 只提示</option>
          <option value="stop">stop · 停止工具循环</option>
        </select>
        <span class="sv-note">默认 warn;stop 用于硬性控成本(长工具循环提前收尾)</span>
      </div>
      <div class="sv-inp-row">
        <label class="sv-inp-tag" title="空转熔断次数下限">空转熔断次数下限</label>
        <input
          v-model.number="loopGuardSemanticMinCalls"
          type="number"
          min="0"
          max="64"
          step="1"
          class="sv-input inject-num"
          title="同一工具在窗口内被调用达到该次数、且输出实质无变化时熔断空转;0 = 关闭本闸门"
        />
        <span class="sv-note">0 = 关闭；否则 4-64(默认 12)</span>
      </div>
      <div class="sv-inp-row">
        <label class="sv-inp-tag" title="空转熔断窗口 / 输出去重上限"
          >空转熔断窗口 / 输出去重上限</label
        >
        <input
          v-model.number="loopGuardSemanticWindow"
          type="number"
          min="4"
          max="64"
          step="1"
          class="sv-input inject-num"
          title="近多少次工具调用内做空转判定(默认 16)"
        />
        <input
          v-model.number="loopGuardSemanticMaxDistinct"
          type="number"
          min="1"
          max="8"
          step="1"
          class="sv-input inject-num"
          title="窗口内同工具输出指纹去重后不超过该值即判空转(默认 2)"
        />
        <span class="sv-note">窗口 4-64(默认 16);去重上限 1-8(默认 2)</span>
      </div>
      <template v-if="isTaskMode">
        <div class="sv-inp-row">
          <label class="sv-inp-tag">步骤墙钟预算</label>
          <input
            v-model.number="taskStepBudgetSecs"
            type="number"
            min="0"
            max="86400"
            step="1"
            class="sv-input inject-num"
            title="任务模式**单步工具循环**的墙钟上限(秒):到点带着已有产出收尾并记完成,不判失败;0 = 关闭本闸门"
          />
          <span class="sv-note">任务侧：单步工具循环上限（默认 3600；0 = 关；建议 ≥300）</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">任务总预算</label>
          <input
            v-model.number="taskTotalBudgetSecs"
            type="number"
            min="0"
            max="86400"
            step="1"
            class="sv-input inject-num"
            title="任务模式:一次任务执行(含多步/多节点/多子目标)的总墙钟上限(秒):到点后不再启动新步骤,以已完成部分收尾并说明原因;0 = 关闭本闸门(默认关)"
          />
          <span class="sv-note">任务侧：整任务上限（默认 0 = 关；0 或 1-86400）</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">团队总预算</label>
          <div class="sv-budget-ctrl">
            <input
              v-model.number="taskTeamBudgetSecs"
              type="number"
              :min="TASK_TEAM_BUDGET_MIN_SECS"
              :max="TASK_TEAM_BUDGET_MAX_SECS"
              step="60"
              class="sv-input inject-num"
              :disabled="teamBudgetInputDisabled"
              title="团队模式:规划完成后的执行阶段总墙钟上限(秒);可调 600-1200,超过 1200 = 不限(不设团队闸门);从规划完成后起算"
              @change="onTeamBudgetChange"
            />
            <label
              class="sv-budget-check"
              title="不限团队执行阶段时长(等价于输入 0 或任意 >1200 的值)"
            >
              <input
                type="checkbox"
                :checked="teamBudgetUnlimited"
                @change="onTeamBudgetUnlimitedChange"
              />
              <span class="sv-note">不限</span>
            </label>
          </div>
          <span class="sv-note"
            >团队侧：执行阶段上限（600-1200 秒；超过 1200 或勾选「不限」= 不设限；默认 0 = 不限）</span
          >
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">任务空闲超时</label>
          <input
            v-model.number="taskIdleTimeoutSecs"
            type="number"
            min="0"
            max="86400"
            step="1"
            class="sv-input inject-num"
            title="任务模式:运行中的任务连续该秒数既无模型调用也无事件时,由看守自动收尾(与手动停止同源,原因写入任务错误栏);0 = 关闭看守"
          />
          <span class="sv-note"
            >任务侧：无活动自动收尾（默认 2400；0 = 关；下限 2101 = 命令上限 + 调用上限 + 1）</span
          >
        </div>
        <div class="sv-inp-row">
          <span class="sv-note">
            任务模式不限轮次；实际停止条件 = 模型收尾 / 单步墙钟 / 空闲超时 / 语义或只读熔断 /
            手动停止 / 总预算（可选）。
          </span>
        </div>
      </template>
      <p v-else class="sv-note">
        流程调用限制、节点上下文与任务墙钟预算仅任务模式使用，已在角色扮演模式下隐藏；如需调整请切到任务模式。
      </p>
      <!-- 压缩 + 记忆:仅角色扮演(聊天)消费,任务模式隐藏(TM-SET-3) -->
      <template v-if="!isTaskMode">
        <div class="sv-inp-row">
          <label class="sv-inp-tag">压缩模式</label>
          <select
            v-model="compactionMode"
            class="sv-select"
            title="上下文压缩模式:off 不压缩 / manual 手动触发 / auto token 超阈值自动压缩"
          >
            <option value="off">off · 不压缩</option>
            <option value="manual">manual · 手动触发</option>
            <option value="auto">auto · 自动压缩</option>
          </select>
          <span class="sv-note"
            >压缩较早对话为摘要(原文保留可恢复);manual 需在优化面板手动触发</span
          >
        </div>
        <div>
          <div class="sv-range-label">
            压缩触发阈值
            <span class="sv-range-val">{{ Math.round(compactionThreshold * 100) }}%</span>
          </div>
          <div class="sv-range-row">
            <input
              v-model.number="compactionThreshold"
              type="range"
              min="0.5"
              max="0.95"
              step="0.05"
              class="sv-range"
            />
            <output>{{ Math.round(compactionThreshold * 100) }}%</output>
          </div>
          <div class="sv-range-hints"><span>50% · 更早压缩</span><span>95% · 更晚压缩</span></div>
          <p class="sv-note">仅 auto 模式生效：历史 token 达到该占比时自动压缩。</p>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">压缩保留条数</label>
          <input
            v-model.number="compactionKeepRecent"
            type="number"
            min="2"
            max="200"
            step="1"
            class="sv-input inject-num"
            title="压缩后仍保留的最近消息条数(2-200;默认 4,越界由后端钳回默认)"
          />
          <span class="sv-note">压缩后保留的最近消息条数(2-200,默认 4)</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">超长裁剪阈值</label>
          <input
            v-model.number="compactionSnipBytes"
            type="number"
            min="0"
            max="1048576"
            step="1"
            class="sv-input inject-num"
            title="snip 零成本裁剪的超长消息长度阈值(字节;0 = 禁用,上限 1MB;默认 8192)"
          />
          <span class="sv-note">超长消息裁剪阈值(字节；0 = 禁用，默认 8192)</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">记忆蒸馏</label>
          <label
            style="display: flex; gap: var(--space-1-5); align-items: center; cursor: pointer"
            title="开启后允许在优化面板把当前会话蒸馏为角色跨会话记忆"
          >
            <input v-model="memoryDistillEnabled" type="checkbox" style="flex-shrink: 0" />
            <span class="sv-note">开启跨会话记忆蒸馏(优化面板 → 记忆库)</span>
          </label>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">记忆注入条数</label>
          <input
            v-model.number="memoryInjectLimit"
            type="number"
            min="0"
            max="50"
            step="1"
            class="sv-input inject-num"
            title="每次注入提示词的记忆条数上限(0-50;0 = 不注入,默认 8,越界由后端钳回默认)"
          />
          <span class="sv-note">注入提示词的记忆条数上限(0-50,默认 8)</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">记忆字符预算</label>
          <input
            v-model.number="memoryInjectCharBudget"
            type="number"
            min="0"
            max="20000"
            step="100"
            class="sv-input inject-num"
            title="每次注入的记忆内容总字符预算(0-20000;0 = 不限制,默认 2000):按精选排序累积到预算即停"
          />
          <span class="sv-note">注入记忆的字符预算(0-20000,0 = 不限制，默认 2000)</span>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag">记忆容量上限</label>
          <input
            v-model.number="memoryMaxEntries"
            type="number"
            min="0"
            max="10000"
            step="10"
            class="sv-input inject-num"
            title="每角色记忆容量上限(0-10000;0 = 不淘汰,默认 200):超出后最低分条目置为已归档(不删除)"
          />
          <span class="sv-note">每角色记忆条数上限(0-10000,0 = 不限制，默认 200)</span>
        </div>
        <!-- 剧情推演词条同步两档(RPFLOW-2):deep/agent 流程「归档步」改写世界书词条的放行开关。
           拆两档是因为全局书常服务多个角色(默认关,影响面更大);仅聊天侧消费,随记忆组隐藏。 -->
        <div class="sv-inp-row">
          <label class="sv-inp-tag" title="剧情推演同步角色词条">剧情推演同步角色词条</label>
          <label
            style="display: flex; gap: var(--space-1-5); align-items: center; cursor: pointer"
            title="deep/agent 归档时把剧情变化写入角色绑定/卡内嵌世界书的绿灯(触发)词条;蓝灯(常驻)条目不改写、只新建绿灯条目。默认开启。"
          >
            <input v-model="worldbookSyncCharacterEnabled" type="checkbox" style="flex-shrink: 0" />
            <span class="sv-note">归档步同步角色绑定与卡内嵌世界书(默认开)</span>
          </label>
        </div>
        <div class="sv-inp-row">
          <label class="sv-inp-tag" title="剧情推演同步全局词条">剧情推演同步全局词条</label>
          <label
            style="display: flex; gap: var(--space-1-5); align-items: center; cursor: pointer"
            title="deep/agent 归档时把剧情变化写入全局世界书(未绑定角色)的绿灯(触发)词条;蓝灯(常驻)条目不改写、只新建绿灯条目。可能影响多个角色,默认关闭。"
          >
            <input v-model="worldbookSyncGlobalEnabled" type="checkbox" style="flex-shrink: 0" />
            <span class="sv-note">同上，作用范围为全局世界书(默认关)</span>
          </label>
        </div>
      </template>
      <p v-if="isTaskMode" class="sv-note">
        最大上下文窗口、压缩与记忆参数仅角色扮演(聊天)使用，已在任务模式下隐藏；如需调整请切到角色扮演模式。
      </p>
      <div class="sv-inp-row">
        <label class="sv-inp-tag">子代理深度</label>
        <input
          v-model.number="subagentMaxDepth"
          type="number"
          min="1"
          max="4"
          step="1"
          class="sv-input inject-num"
          title="子智能体最大嵌套深度(1-4;默认 4,超限时提示主智能体直接处理)"
        />
        <span class="sv-note">子智能体嵌套深度上限(1-4,默认 4)</span>
      </div>
      <div class="sv-inp-row">
        <label class="sv-inp-tag">子代理并发</label>
        <input
          v-model.number="subagentMaxConcurrency"
          type="number"
          min="1"
          max="16"
          step="1"
          class="sv-input inject-num"
          title="子智能体最大并发数(1-16;默认 16,占满时新派发被拒并提示稍后重试)"
        />
        <span class="sv-note">子智能体并发上限(1-16,默认 16)</span>
      </div>
      <div class="sv-inp-row">
        <label class="sv-inp-tag" title="子代理结果上限">子代理结果上限</label>
        <input
          v-model.number="subagentResultMaxChars"
          type="number"
          min="500"
          max="8000"
          step="100"
          class="sv-input inject-num"
          title="子智能体结果最大字符数(500-8000;默认 8000,超出截断并附原长尾注)"
        />
        <span class="sv-note">子智能体结果字符上限(500-8000,默认 8000)</span>
      </div>
      <!-- 子代理三参数与回退快照为**全局字段**(TM-SET-3 直写扁平):两模式共用一份,
           任务模式下编辑立即生效(此前经覆盖层是静默死写)。 -->
      <p v-if="isTaskMode" class="sv-note">
        子代理参数为全局设置(角色扮演与任务共用一份),修改立即对两者生效。
      </p>
      <!-- 任务参数档位(TPROF-2):仅任务模式显示。档位是一次性批量写入的快捷方式,
           不是新的持久化字段;当前值匹配哪一档由 currentTaskTier 派生。
           UIFIX-8 重排:改前是「小标题 → 两行说明 → 三列挤一行的下拉 → 单独占一行的
           全宽 ghost 按钮 → 又一段说明」,视觉重心落在一个纯辅助的全宽按钮上。
           现在下拉与其唯一的动作同行,说明合并为一段,「当前识别」退为行尾次级徽标。 -->
      <div v-if="isTaskMode" class="sv-separator">
        <div class="sv-field-label sub sv-tier-title">任务参数档位</div>
        <div class="sv-tier-row">
          <select
            v-model="pendingTier"
            class="sv-select"
            title="保守档=旧任务优先参数;任务优先档=默认推荐;极限档=输出/流程/历史/子代理拉满,保留步骤墙钟与空闲安全闸"
          >
            <option value="steady">保守档</option>
            <option value="task">任务优先档（默认）</option>
            <option value="extreme">极限档</option>
          </select>
          <button
            class="sv-btn primary sv-tier-apply"
            :disabled="taskRecSaving"
            title="把所选档位一次写入任务参数(含任务覆盖层与全局字段);可在应用后继续手动微调"
            @click="applyTaskTier(pendingTier)"
          >
            {{ taskRecSaving ? '应用中...' : '应用档位' }}
          </button>
        </div>
        <p class="sv-tier-note">
          <span class="sv-tier-current"
            >当前识别：<b>{{ currentTierLabel }}</b></span
          >
          任务未单独设置时使用：温度 1.0 · Top-P 1.0 · 输出上限 65536（只抬不压，更大时保持）；
          显式保存的值优先于缺省，应用档位会覆盖当前任务参数（含降低）。极限档把输出/流程/历史/子代理
          拉到设置上限，但仍保留步骤墙钟 3600 秒与空闲 2400 秒两个安全闸。
          工具预算与子代理为全局参数，应用任务档位不会改动聊天侧的工具历史保留轮数。空转熔断任务侧仍按
          8/4/2 收紧。
        </p>
        <div v-if="taskRecMsg" class="sv-feedback ok sv-feedback-flex">{{ taskRecMsg }}</div>
      </div>
      <div class="sv-btn-row">
        <button class="sv-btn ghost sv-btn-fill" :disabled="saveParams" @click="saveParamsNow">
          {{ saveParams ? '保存中...' : '保存为默认参数' }}
        </button>
        <div v-if="paramsMsg" class="sv-feedback ok sv-feedback-flex">{{ paramsMsg }}</div>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* 任务参数档位区(UIFIX-8)。
   本组件此前没有 style 块、全部样式来自全局 panels.css;新增规则一律写在这里,
   不进全局域(全局域行数有只降不升的 ratchet)。 */

/* 小标题沿用 .sv-field-label.sub 的字级,补一枚粉色记号与 .sv-inp-tag 的记号语言对齐 */
.sv-tier-title::before {
  content: '';
  display: inline-block;
  width: 8px;
  height: 8px;
  margin-right: var(--space-1-5);
  background: var(--sv-pink);
  vertical-align: 1px;
}

/* 下拉 + 应用按钮同行:按钮是这一区唯一的动作,就该贴着它的输入同排。
   下拉弹性占满、按钮取自然宽(不再用 .sv-btn-fill 撑成整行——那会让纯辅助动作
   看起来像页面的主操作)。 */
.sv-tier-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-2-5);
  margin-top: var(--space-2);
}
.sv-tier-row .sv-select {
  flex: 1 1 180px;
  min-width: 180px;
}
.sv-tier-apply {
  flex: none;
}

/* 说明与「当前识别」合并为一段:识别结果是这一段的**结论**,用加粗把它从说明里拎出来,
   而不是另起一列挤在行尾(窄栏下那一列最先被压没)。 */
.sv-tier-note {
  margin: var(--space-2) 0 0;
  font-size: var(--text-xs);
  line-height: var(--lh-body);
  color: var(--sv-ink-faint);
}
.sv-tier-current {
  display: inline-block;
  margin-right: var(--space-2);
  padding: 0 var(--space-1-5);
  border: var(--bw-thin) solid var(--sv-line-strong);
  background: var(--sv-white);
  color: var(--sv-ink-dim);
}
.sv-tier-current b {
  color: var(--sv-ink);
  font-weight: 800;
}
.sv-budget-ctrl {
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
  flex: none;
}
.sv-budget-ctrl .inject-num {
  width: 96px;
  flex: none;
}
.sv-budget-check {
  display: inline-flex;
  align-items: center;
  gap: var(--space-1-5);
  white-space: nowrap;
  flex: none;
  cursor: pointer;
}
.sv-budget-check input {
  flex-shrink: 0;
}
</style>
