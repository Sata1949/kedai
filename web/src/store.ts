// 全局状态兼容门面(Pinia setup store,id 保持 'app')。
// 实现已按领域拆分到 stores/ 子 store:chat(会话/消息/SSE 流)、character(角色与脚本授权)、
// modelConn(模型与连接)、genSettings(生成参数/Agent 设置/注入/流程)、task(任务模式)、
// uiPrefs(弹窗开关/渲染偏好)、resources(世界书/快速回复/音频/技能)。
// 本门面组合各子 store,导出与原单一 store 完全相同的键集合,全部调用方零改动。
// 状态/派生经 storeToRefs 转发(同一响应式源),动作按函数引用转发(与子 store 同一函数)。

import { defineStore, storeToRefs } from 'pinia';
import { useChatStore } from './stores/chat';
import { useCharacterStore } from './stores/character';
import { useModelConnStore } from './stores/modelConn';
import { useGenSettingsStore } from './stores/genSettings';
import { useTaskStore } from './stores/task';
import { useExecutorStore } from './stores/executor';
import { useUiPrefsStore } from './stores/uiPrefs';
import { useResourcesStore } from './stores/resources';
import { useRegexScriptsStore } from './stores/regexScripts';

// 类型别名:保持 store 对外的类型导出(AgentActivity / UiMessage)不变
export type { AgentActivity, UiMessage } from './sseReducer';

export const useAppStore = defineStore('app', () => {
  const chat = useChatStore();
  const character = useCharacterStore();
  const modelConn = useModelConnStore();
  const genSettings = useGenSettingsStore();
  const task = useTaskStore();
  const executor = useExecutorStore();
  const uiPrefs = useUiPrefsStore();
  const resources = useResourcesStore();
  const regexScriptsStore = useRegexScriptsStore();

  return {
    // ===== 状态与派生(storeToRefs 转发,读写穿透到子 store 同一响应式源) =====
    ...storeToRefs(character),
    ...storeToRefs(chat),
    ...storeToRefs(modelConn),
    ...storeToRefs(genSettings),
    ...storeToRefs(task),
    ...storeToRefs(executor),
    ...storeToRefs(uiPrefs),
    ...storeToRefs(resources),
    // 全局正则库(IMPHUB ⑥)
    ...storeToRefs(regexScriptsStore),

    // ===== 动作(函数引用转发) =====
    // 角色
    loadCharacters: character.loadCharacters,
    selectCharacter: character.selectCharacter,
    setSearchQuery: character.setSearchQuery,
    uploadCharacter: character.uploadCharacter,
    deleteCharacter: character.deleteCharacter,
    authorizeCurrentCharacterScripts: character.authorizeCurrentCharacterScripts,
    revokeCharacterScripts: character.revokeCharacterScripts,
    isCharacterScriptAuthorized: character.isCharacterScriptAuthorized,
    updateCharacterPrompt: character.updateCharacterPrompt,
    fetchCharacterDetail: character.fetchCharacterDetail,
    // 会话与消息
    loadSessions: chat.loadSessions,
    newSession: chat.newSession,
    switchGreeting: chat.switchGreeting,
    switchSession: chat.switchSession,
    loadHistory: chat.loadHistory,
    loadTokenTotals: chat.loadTokenTotals,
    updateContextTokens: chat.updateContextTokens,
    sendMessage: chat.sendMessage,
    startStream: chat.startStream,
    onSseEvent: chat.onSseEvent,
    clearEventLog: chat.clearEventLog,
    setAgentMode: chat.setAgentMode,
    stop: chat.stop,
    abortActiveStream: chat.abortActiveStream,
    /** 关闭发送/生成失败条(SENDFIX-1) */
    dismissLastError: chat.dismissLastError,
    removeMessage: chat.removeMessage,
    updateMessage: chat.updateMessage,
    resendMessage: chat.resendMessage,
    regenerateMessage: chat.regenerateMessage,
    continueMessage: chat.continueMessage,
    forkFromMessage: chat.forkFromMessage,
    renameSession: chat.renameSession,
    swipeMessage: chat.swipeMessage,
    clearCurrentChat: chat.clearCurrentChat,
    exportCurrentChat: chat.exportCurrentChat,
    compactCurrentChat: chat.compactCurrentChat,
    clearCurrentCompaction: chat.clearCurrentCompaction,
    // 模型与连接
    testConnection: modelConn.testConnection,
    loadModel: modelConn.loadModel,
    loadModels: modelConn.loadModels,
    switchModel: modelConn.switchModel,
    // 运行期设置 / 提示词注入 / 执行流程
    loadSettings: genSettings.loadSettings,
    saveSettings: genSettings.saveSettings,
    queueSettingsSave: genSettings.queueSettingsSave,
    setAuthorizationMode: genSettings.setAuthorizationMode,
    normalizeTaskTeamBudget: genSettings.normalizeTaskTeamBudget,
    setTaskTeamBudgetUnlimited: genSettings.setTaskTeamBudgetUnlimited,
    requestShizukuPermission: genSettings.requestShizukuPermission,
    loadPromptInject: genSettings.loadPromptInject,
    savePromptInjectConfig: genSettings.savePromptInjectConfig,
    loadAgentFlow: genSettings.loadAgentFlow,
    saveAgentFlowConfig: genSettings.saveAgentFlowConfig,
    selectAgentFlow: genSettings.selectAgentFlow,
    deleteAgentFlow: genSettings.deleteAgentFlow,
    importAgentFlows: genSettings.importAgentFlows,
    // 全局正则库(IMPHUB ⑥):整体读写(启停/删除/导入都走整体写)
    loadRegexScripts: regexScriptsStore.loadRegexScripts,
    ensureRegexScriptsLoaded: regexScriptsStore.ensureRegexScriptsLoaded,
    saveRegexScripts: regexScriptsStore.saveRegexScripts,
    // 任务模式
    setAppMode: task.setAppMode,
    setDefaultAppMode: task.setDefaultAppMode,
    setTaskRunMode: task.setTaskRunMode,
    setTaskFlowId: task.setTaskFlowId,
    setTaskFlowMode: task.setTaskFlowMode,
    setTaskFlowIds: task.setTaskFlowIds,
    setTaskConnectionId: task.setTaskConnectionId,
    // 三档授权(2026-11-06;逐任务参数,缺省 workspace = 旧行为)
    setTaskAuthorizationTier: task.setTaskAuthorizationTier,
    loadTasks: task.loadTasks,
    loadGlobalTaskUsage: task.loadGlobalTaskUsage,
    loadTaskCalls: task.loadTaskCalls,
    loadTaskChanges: task.loadTaskChanges,
    // 执行轨迹(TMSHOW-2/3):独立端点的拉取 + 三档切换(本任务覆盖 + 设置页默认档)
    loadTaskTrace: task.loadTaskTrace,
    setTaskTranscriptMode: task.setTaskTranscriptMode,
    setDefaultTaskTranscriptMode: uiPrefs.setDefaultTaskTranscriptMode,
    createTask: task.createTask,
    selectTask: task.selectTask,
    clearSelectedTask: task.clearSelectedTask,
    dismissTaskLoadError: task.dismissTaskLoadError,
    restoreSelectedTask: task.restoreSelectedTask,
    loadTaskDetail: task.loadTaskDetail,
    runTask: task.runTask,
    stopTask: task.stopTask,
    bindTask: task.bindTask,
    approveTask: task.approveTask,
    followupTask: task.followupTask,
    planChatTask: task.planChatTask,
    deleteTask: task.deleteTask,
    startTaskEvents: task.startTaskEvents,
    stopTaskEvents: task.stopTaskEvents,
    startTaskPolling: task.startTaskPolling,
    stopTaskPolling: task.stopTaskPolling,
    // 任务执行者库(执行者与角色扮演角色卡解耦)
    loadExecutors: executor.loadExecutors,
    saveExecutor: executor.saveExecutor,
    deleteExecutor: executor.deleteExecutor,
    // 界面偏好(渲染开关按角色记忆等动作)
    syncRenderHtmlToCurrent: uiPrefs.syncRenderHtmlToCurrent,
    setRenderHtml: uiPrefs.setRenderHtml,
    toggleRenderHtml: uiPrefs.toggleRenderHtml,
    removeRenderHtmlOverride: uiPrefs.removeRenderHtmlOverride,
    togglePinCharacter: uiPrefs.togglePinCharacter,
    removePinnedCharacter: uiPrefs.removePinnedCharacter,
    setCharacterSortMode: uiPrefs.setCharacterSortMode,
    // 设置二级项定位(新手教程「带我去设置」:打开综合设置并落到指定分区/独立面板)
    openSettingsAt: uiPrefs.openSettingsAt,
    openSettingsPanel: uiPrefs.openSettingsPanel,
    clearSettingsNav: uiPrefs.clearSettingsNav,
    // Agent 面板开合(自动展开一次 + 用户主动收起后不再打扰)
    openSidebar: uiPrefs.openSidebar,
    closeSidebar: uiPrefs.closeSidebar,
    toggleAudio: uiPrefs.toggleAudio,
    openTaskExecutors: uiPrefs.openTaskExecutors,
    openAgentPanel: uiPrefs.openAgentPanel,
    collapseAgentPanel: uiPrefs.collapseAgentPanel,
    hideAgentPanel: uiPrefs.hideAgentPanel,
    toggleAgentPanel: uiPrefs.toggleAgentPanel,
    autoOpenAgentPanel: uiPrefs.autoOpenAgentPanel,
    resetAgentPanelAutoSuppress: uiPrefs.resetAgentPanelAutoSuppress,
    // 双库分叉提示(DB-7:启动期检测到「另一套库也有用户数据」时置位/关闭)
    setSplitDataDirs: uiPrefs.setSplitDataDirs,
    dismissSplitDataDirs: uiPrefs.dismissSplitDataDirs,
    // 世界书
    loadWorldBooks: resources.loadWorldBooks,
    uploadWorldBook: resources.uploadWorldBook,
    updateWorldBook: resources.updateWorldBook,
    deleteWorldBook: resources.deleteWorldBook,
    // 快速回复(阶段四 4b)
    loadQuickReplies: resources.loadQuickReplies,
    // 音频播放器(阶段五 5a)
    loadAudio: resources.loadAudio,
    saveAudioSettings: resources.saveAudioSettings,
    saveAudioPlaylist: resources.saveAudioPlaylist,
    // 技能库
    loadSkills: resources.loadSkills,
    importSkillsFile: resources.importSkillsFile,
    toggleSkill: resources.toggleSkill,
    removeSkill: resources.removeSkill,
  };
});
