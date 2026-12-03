// Agent 工具最终裁决:按授权模式(严格/宽松/放行)、操作类型与会话/角色授权决定是否允许执行。
use crate::models::types::ToolContext;
use crate::tools::action_class::{PathZone, ToolAction, ToolOp};
use crate::tools::command_risk::CommandRisk;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;

/// 工具风险等级与授权模式**已下沉到 L1**（`crate::models::tool_policy`，2026-09-14），
/// 此处仅重导出以保持 `tools/` 内部既有 `use` 路径可用。
///
/// **下沉理由**：`services/`（L2）需要读授权档位与风险等级，若词汇留在 `tools/`（L3），
/// 就形成 L2→L3 的越代依赖。详见 `models/tool_policy.rs` 头部与
/// `docs/契约-架构与数据.md` §2.2。
///
/// **L2 代码请直接 `use crate::models::tool_policy::{...}`**，不要经本模块转发——
/// 转发仍会构成跨代依赖边（规则 J 会如实检出）。本重导出只服务 `tools/` 内部。
pub use crate::models::tool_policy::{AuthorizationMode, ToolRisk};
use crate::tools::tool_risk::default_risk;

#[derive(Debug, Clone, Serialize)]
pub struct PermissionDecision {
    pub allowed: bool,
    pub risk: ToolRisk,
    pub reason: String,
    /// 机器可读原因码（`step_confirm` / `workspace_escape` / `tool_policy_denied` 等）。
    /// 前端与任务事件按它区分「该弹确认卡」与「永久拒绝」，不靠中文文案匹配。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl PermissionDecision {
    /// 构造自动放行的决策(白名单工具用)
    pub fn allowed(risk: ToolRisk, reason: String) -> Self {
        Self {
            allowed: true,
            risk,
            reason,
            code: None,
        }
    }

    /// 构造需要用户确认的决策（逐步档 / 工作区内越界）。
    pub fn confirm(risk: ToolRisk, reason: String, code: &str) -> Self {
        Self {
            allowed: false,
            risk,
            reason,
            code: Some(code.into()),
        }
    }

    /// 构造带原因码的拒绝决策。
    pub fn denied_with_code(risk: ToolRisk, reason: String, code: &str) -> Self {
        Self {
            allowed: false,
            risk,
            reason,
            code: Some(code.into()),
        }
    }
}

/// 授权配置的磁盘形态(`<data_dir>/permissions.json`)。
///
/// **`classifications` 是保留字段,当前没有任何写入入口**(无 API、无 UI):`risk_for` 会读它,
/// 但全仓没有代码往里写,生产中等价于恒空——插件 / MCP 工具的最终风险级恒由 `default_risk`
/// 的未知分支给出(Dangerous)。手改本文件里的 `classifications` **确实生效**(`risk_for` 照读),
/// 只是界面没有入口;补入口会放开「把危险工具降级即自动执行」,需独立安全设计(见 `遗留.md`
/// L8 / `计划.md` DC-3,这是既定口径而非漏做)。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PermissionConfig {
    /// **保留字段**:只被 `risk_for` 读取,无写入通路(见上)。手工编辑文件可用。
    #[serde(default)]
    classifications: BTreeMap<String, ToolRisk>,
    #[serde(default)]
    session_grants: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    role_grants: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingAuthorizationDecision {
    AllowOnce,
    AllowSession,
    AllowRole,
    Deny,
}

pub struct ToolPermissionManager {
    path: Option<PathBuf>,
    config: Mutex<PermissionConfig>,
    pub(crate) pending:
        Mutex<HashMap<(String, String), crate::tools::permissions_pending::PendingAuthorization>>,
}

impl ToolPermissionManager {
    pub fn in_memory() -> Self {
        Self {
            path: None,
            config: Mutex::new(PermissionConfig::default()),
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub fn load(path: PathBuf) -> Self {
        let config = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        Self {
            path: Some(path),
            config: Mutex::new(config),
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub fn risk_for(&self, tool: &str) -> ToolRisk {
        let config = self.config.lock().unwrap_or_else(|e| e.into_inner());
        config
            .classifications
            .get(tool)
            .copied()
            .unwrap_or_else(|| default_risk(tool))
    }

    pub fn decide(&self, tool: &str, ctx: &ToolContext) -> PermissionDecision {
        // 无操作分类信息时的保守回退:按宽松模式 + 非文件操作裁决
        let action = ToolAction {
            op: ToolOp::Other,
            zone: PathZone::Opaque,
            target: None,
            reason: String::new(),
            exec_risk: None,
            exec_command: None,
            exec_cwd: None,
        };
        self.decide_with_policy(
            tool,
            ctx,
            true,
            false,
            AuthorizationMode::Loose,
            &action,
            false,
        )
    }

    /// 最终权限裁决。优先级固定为:未注册拒绝 > 白名单授权 > 显式授权(会话/角色)
    /// > 始终需授权清单 > 三档文件规则 > 原风险裁决(安全工具 > 放行模式 > 等待授权)。
    ///
    /// `custom_authorized`:调用方传入的白名单命中(聊天 custom 步骤 / 任务策略闸门)。
    /// `mode`:三档授权模式;`action` 为本次调用的操作/区域分类;`always_required` 表示
    /// 该工具位于「始终需授权」清单(settings.bypass_blacklist,重定义后对三档都生效)。
    #[allow(clippy::too_many_arguments)] // 裁决输入维度天然多(工具/上下文/三档/清单),拆分反而降低可读性
    pub fn decide_with_policy(
        &self,
        tool: &str,
        ctx: &ToolContext,
        registered: bool,
        custom_authorized: bool,
        mode: AuthorizationMode,
        action: &ToolAction,
        always_required: bool,
    ) -> PermissionDecision {
        let risk = self.risk_for(tool);
        // 任务三档授权（2026-11-06）：在命令高危硬门之前判定，并尊重本任务已授的 session_grants。
        if registered {
            let key = crate::tools::task_authorization::task_grant_key(&ctx.session_id);
            let granted = self
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .session_grants
                .get(key)
                .is_some_and(|s| s.contains(tool));
            if let Some(d) = crate::tools::task_authorization::decide_task_mode_with_grant(
                tool, ctx, action, risk, granted,
            ) {
                return d;
            }
        }
        // ★★ 命令执行高危硬门(必须在任何自动放行之前判定)★★
        // 为什么优先级最高:bash 是**单一工具名**,工具级授权(白名单/会话授权/角色授权)
        // 无法区分「同一工具这次跑的是 ls 还是 rm -rf」。若让工具级授权先放行,用户一旦
        // 授权过 bash,高危命令就会静默执行(2026-09-13 冒烟实测复现过该缺口)。
        // 故 Destructive/Admin 命令一律返回未授权,强制走引擎的授权等待:
        //   - 聊天模式:弹确认卡(展示命令原文 + 风险级),逐条由用户决定;
        //   - 任务模式:no_ui_authorization=true → 直接拒绝(无 UI 通道,不能假装问过);
        //   - 「放行」模式与「始终需授权」清单在此都不适用(硬门在它们之前)。
        if action.is_exec_op() {
            let cmd_risk = action.exec_risk.unwrap_or(CommandRisk::Admin);
            if cmd_risk.requires_explicit_confirm() {
                // 屏幕/输入类单列措辞(CU-1,2026-10-06):它的后果既非「破坏数据」也非
                // 「提权」,而是代替用户操作真实设备/读取屏幕——确认卡与审计需能区分。
                let reason = if cmd_risk == CommandRisk::ScreenInput {
                    "屏幕/输入类命令需逐条确认(会代替用户操作真实设备/读取屏幕),\
                     不受任何授权豁免;任务模式不支持"
                        .to_string()
                } else {
                    format!(
                        "高危命令({})需逐条确认,不受任何授权豁免;任务模式不支持高危命令",
                        cmd_risk.label()
                    )
                };
                return PermissionDecision::denied_with_code(risk, reason, "high_risk_denied");
            }
        }
        if !registered {
            return PermissionDecision {
                allowed: false,
                risk,
                reason: "工具未注册,永久拒绝".into(),
                code: Some("unregistered".into()),
            };
        }
        if custom_authorized {
            return PermissionDecision::allowed(risk, "白名单授权".into());
        }
        let config = self.config.lock().unwrap_or_else(|e| e.into_inner());
        // 匿名会话(character_id 为空)不查角色授权:否则多个无角色会话会共享同一份
        // role_grants[""] 而互相串权。
        let explicitly_allowed = config
            .session_grants
            .get(&ctx.session_id)
            .is_some_and(|set| set.contains(tool))
            || (!ctx.character_id.trim().is_empty()
                && config
                    .role_grants
                    .get(&ctx.character_id)
                    .is_some_and(|set| set.contains(tool)));
        drop(config);
        if explicitly_allowed {
            return PermissionDecision::allowed(risk, "已获得显式授权".into());
        }
        // 「始终需授权」清单:对三档模式一律拦截(用户在设置中显式钉死的高危工具)
        if always_required {
            return PermissionDecision {
                allowed: false,
                risk,
                reason: "该工具位于「始终需授权」清单,需手动授权".into(),
                code: Some("always_required".into()),
            };
        }
        // 非高危命令执行(只读/写入类):按三档常规处理
        // (高危已在函数开头硬门拦截,能到这里说明是 safe/sensitive 命令)
        if action.is_exec_op() {
            let cmd_risk = action.exec_risk.unwrap_or(CommandRisk::Admin);
            if mode == AuthorizationMode::Bypass {
                return PermissionDecision::allowed(
                    risk,
                    format!("放行模式:{}命令已放行", cmd_risk.label()),
                );
            }
            return PermissionDecision {
                allowed: false,
                risk,
                reason: format!("{}命令需授权", cmd_risk.label()),
                code: Some("command_authorization_required".into()),
            };
        }
        // 三档文件规则(仅对文件操作或外部工具的系统路径调用生效)
        if let Some(decision) = self.file_rule(mode, action, risk) {
            return decision;
        }
        // 非文件操作:沿用原风险裁决(安全工具自动执行;放行模式放行其余)
        if risk == ToolRisk::Safe {
            return PermissionDecision::allowed(risk, "安全工具自动执行".into());
        }
        if mode == AuthorizationMode::Bypass {
            return PermissionDecision::allowed(risk, "放行模式自动授权".into());
        }
        let reason = match risk {
            ToolRisk::Sensitive => "敏感工具等待用户授权",
            ToolRisk::Dangerous => "危险工具需要显式授权,等待用户决定",
            ToolRisk::Safe => unreachable!(),
        };
        PermissionDecision {
            allowed: false,
            risk,
            reason: reason.into(),
            code: Some("tool_authorization_required".into()),
        }
    }

    /// 三档文件规则:返回 Some(决策) 表示该调用由文件规则裁定;None 表示非文件操作,
    /// 交回原风险裁决。规则见 AuthorizationMode 文档注释与 docs。
    fn file_rule(
        &self,
        mode: AuthorizationMode,
        action: &ToolAction,
        risk: ToolRisk,
    ) -> Option<PermissionDecision> {
        let op = action.op;
        // 命令执行不适用文件矩阵:已由 decide_with_policy 的 Exec 分支处理。
        // 此处显式返回 None 而非落入下方 match,是为了让「Exec 不走文件规则」这一
        // 契约在类型层面可见(而非依赖 zone 恰好是 Opaque 的偶然性)。
        if action.is_exec_op() {
            return None;
        }
        if !action.is_file_op() {
            // 外部工具(插件/MCP)参数中出现系统路径,但无法判定读写:按最严处理,
            // 三档一律要求授权(宁可多拦,不可静默写删系统文件)。
            if action.zone == PathZone::SystemPath {
                return Some(self.needs_auth(mode, action, risk));
            }
            return None;
        }
        match action.zone {
            PathZone::SystemPath => match op {
                // 读系统路径:严格模式需授权;宽松/放行放行
                ToolOp::ReadFile => {
                    if mode == AuthorizationMode::Strict {
                        Some(self.needs_auth(mode, action, risk))
                    } else {
                        Some(PermissionDecision::allowed(
                            risk,
                            "读取系统路径已放行".into(),
                        ))
                    }
                }
                // 写/删系统路径:三档硬底线,一律需授权
                _ => Some(self.needs_auth(mode, action, risk)),
            },
            // 内置工具受角色文件区沙箱约束,恒为 Sandbox;Opaque 也按沙箱口径处理
            PathZone::Sandbox | PathZone::Opaque => match op {
                ToolOp::ReadFile | ToolOp::WriteFile => match mode {
                    AuthorizationMode::Strict => Some(self.needs_auth(mode, action, risk)),
                    AuthorizationMode::Loose | AuthorizationMode::Bypass => Some(
                        PermissionDecision::allowed(risk, "该操作在当前授权模式下已放行".into()),
                    ),
                },
                ToolOp::DeleteFile => match mode {
                    AuthorizationMode::Strict | AuthorizationMode::Loose => {
                        Some(self.needs_auth(mode, action, risk))
                    }
                    AuthorizationMode::Bypass => Some(PermissionDecision::allowed(
                        risk,
                        "放行模式已放行删除".into(),
                    )),
                },
                ToolOp::Other => None,
                // Exec 已在上方提前返回;此 arm 仅为 match 穷尽性
                ToolOp::Exec => None,
            },
        }
    }

    /// 需要授权:理由优先用分类器给出的具体操作描述(如「写入角色文件 笔记/a.md」),
    /// 否则回退风险级别的通用文案。
    fn needs_auth(
        &self,
        mode: AuthorizationMode,
        action: &ToolAction,
        risk: ToolRisk,
    ) -> PermissionDecision {
        let reason = if !action.reason.trim().is_empty() {
            format!("{}({}模式需授权)", action.reason, mode_label(mode))
        } else {
            format!("{}模式需授权", mode_label(mode))
        };
        PermissionDecision {
            allowed: false,
            risk,
            reason,
            code: Some("tool_authorization_required".into()),
        }
    }

    pub fn authorize(&self, tool: &str, scope: &str, scope_id: &str) -> Result<(), String> {
        if tool.trim().is_empty() || scope_id.trim().is_empty() {
            return Err("tool 与 scope_id 不能为空".into());
        }
        let mut current = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = current.clone();
        let grants = match scope {
            "session" => &mut next.session_grants,
            "role" => &mut next.role_grants,
            _ => return Err("scope 仅支持 session 或 role".into()),
        };
        grants
            .entry(scope_id.into())
            .or_default()
            .insert(tool.into());
        self.save(&next)?;
        *current = next;
        Ok(())
    }

    pub fn revoke(&self, tool: &str, scope: &str, scope_id: &str) -> Result<(), String> {
        let mut current = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = current.clone();
        let grants = match scope {
            "session" => &mut next.session_grants,
            "role" => &mut next.role_grants,
            _ => return Err("scope 仅支持 session 或 role".into()),
        };
        if let Some(set) = grants.get_mut(scope_id) {
            set.remove(tool);
            if set.is_empty() {
                grants.remove(scope_id);
            }
        }
        self.save(&next)?;
        *current = next;
        Ok(())
    }

    /// 整段撤销某个授权作用域的全部授权(会话删除/角色清理时调用)。
    /// 幂等:作用域不存在时直接成功(无需清理)。
    pub fn revoke_scope(&self, scope: &str, scope_id: &str) -> Result<(), String> {
        if scope_id.trim().is_empty() {
            return Ok(()); // 空作用域 id 本就查不到授权,视为无操作
        }
        let mut current = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = current.clone();
        let grants = match scope {
            "session" => &mut next.session_grants,
            "role" => &mut next.role_grants,
            _ => return Err("scope 仅支持 session 或 role".into()),
        };
        if grants.remove(scope_id).is_none() {
            return Ok(()); // 幂等:无该作用域授权
        }
        self.save(&next)?;
        *current = next;
        Ok(())
    }

    /// 清理指向已不存在会话的孤儿会话授权(启动装配时调用,返回清理条数)。
    /// 只清理会话授权;角色授权随角色生命周期,不在启动时判定。
    pub fn prune_orphan_session_grants(
        &self,
        existing_session_ids: &std::collections::HashSet<String>,
    ) -> Result<usize, String> {
        let mut current = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = current.clone();
        let before = next.session_grants.len();
        next.session_grants
            .retain(|sid, _| existing_session_ids.contains(sid));
        let removed = before - next.session_grants.len();
        if removed == 0 {
            return Ok(0);
        }
        self.save(&next)?;
        *current = next;
        Ok(removed)
    }

    pub fn grants_for(&self, session_id: &str, role_id: &str) -> serde_json::Value {
        let config = self.config.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::json!({
            "session": config.session_grants.get(session_id).cloned().unwrap_or_default(),
            "role": config.role_grants.get(role_id).cloned().unwrap_or_default(),
        })
    }

    fn save(&self, config: &PermissionConfig) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let raw =
            serde_json::to_string_pretty(config).map_err(|e| format!("序列化权限配置失败: {e}"))?;
        // 统一原子写(utils::fs_atomic):写临时文件 + 原子替换,崩溃不留半截配置
        crate::utils::fs_atomic::write_atomic(path, raw.as_bytes())
            .map_err(|e| format!("保存权限配置失败: {e}"))
    }
}

fn mode_label(mode: AuthorizationMode) -> &'static str {
    match mode {
        AuthorizationMode::Strict => "严格",
        AuthorizationMode::Loose => "宽松",
        AuthorizationMode::Bypass => "放行",
    }
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;
