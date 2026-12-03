#![cfg(test)]
use super::*;
use crate::models::types::ToolContext;
use crate::utils::test_support::TempDataDir;

fn context() -> ToolContext {
    ToolContext {
        session_id: "s".into(),
        character_id: "r".into(),
        agent_depth: 0,
        scope: None,
        budget: None,
    }
}

#[test]
fn failed_authorize_does_not_change_memory() {
    let root = TempDataDir::new("permission-fail");
    // 父路径故意做成一个「文件」而非目录:permissions.json 无法在其下创建,
    // 借此模拟落盘失败。放在 root 内一层是为了让 TempDataDir 仍能整体清理
    //(直接把 root 本身变成文件会让守卫的 remove_dir_all 静默失败、留下残留)。
    let blocked = root.join("blocked");
    std::fs::write(&blocked, "not a directory").unwrap();
    let manager = ToolPermissionManager::load(blocked.join("permissions.json"));
    assert!(manager.authorize("search", "session", "s").is_err());
    assert!(!manager.decide("search", &context()).allowed);
}

#[test]
fn failed_revoke_keeps_existing_memory_grant() {
    let root = TempDataDir::new("permission-revoke");
    let dir = root.join("cfg");
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("permissions.json");
    let manager = ToolPermissionManager::load(path.clone());
    manager.authorize("search", "session", "s").unwrap();
    std::fs::remove_file(&path).unwrap();
    // 把承载目录换成文件(同上一用例的机制),使 revoke 的落盘必然失败
    std::fs::remove_dir(&dir).unwrap();
    std::fs::write(&dir, "block directory").unwrap();
    assert!(manager.revoke("search", "session", "s").is_err());
    assert!(manager.decide("search", &context()).allowed);
}

// ==================== 三档授权模式矩阵 ====================

fn file_action(op: ToolOp, zone: PathZone, target: &str) -> ToolAction {
    ToolAction {
        op,
        zone,
        target: Some(target.into()),
        reason: format!("测试 {target}"),
        exec_risk: None,
        exec_command: None,
        exec_cwd: None,
    }
}

fn other_action() -> ToolAction {
    ToolAction {
        op: ToolOp::Other,
        zone: PathZone::Opaque,
        target: None,
        reason: String::new(),
        exec_risk: None,
        exec_command: None,
        exec_cwd: None,
    }
}

fn decide_with(
    manager: &ToolPermissionManager,
    tool: &str,
    mode: AuthorizationMode,
    action: &ToolAction,
) -> PermissionDecision {
    manager.decide_with_policy(tool, &context(), true, false, mode, action, false)
}

/// 严格模式:读/写/删文件一律需授权
#[test]
fn strict_mode_requires_auth_for_all_file_ops() {
    let m = ToolPermissionManager::in_memory();
    for (op, tool) in [
        (ToolOp::ReadFile, "read"),
        (ToolOp::WriteFile, "write"),
        (ToolOp::DeleteFile, "replace"),
    ] {
        let a = file_action(op, PathZone::Sandbox, "a.md");
        let d = decide_with(&m, tool, AuthorizationMode::Strict, &a);
        assert!(!d.allowed, "严格模式下 {tool} 应需授权");
        assert!(d.reason.contains("严格"), "理由应含模式名: {}", d.reason);
    }
}

/// 宽松模式:读/写放行,删需授权
#[test]
fn loose_mode_allows_read_write_but_not_delete() {
    let m = ToolPermissionManager::in_memory();
    let r = decide_with(
        &m,
        "read",
        AuthorizationMode::Loose,
        &file_action(ToolOp::ReadFile, PathZone::Sandbox, "a.md"),
    );
    assert!(r.allowed);
    let w = decide_with(
        &m,
        "write",
        AuthorizationMode::Loose,
        &file_action(ToolOp::WriteFile, PathZone::Sandbox, "a.md"),
    );
    assert!(w.allowed);
    let d = decide_with(
        &m,
        "replace",
        AuthorizationMode::Loose,
        &file_action(ToolOp::DeleteFile, PathZone::Sandbox, "a.md"),
    );
    assert!(!d.allowed, "宽松模式下删除仍需授权");
}

/// 放行模式:沙箱内读写删全放行
#[test]
fn bypass_mode_allows_all_sandbox_file_ops() {
    let m = ToolPermissionManager::in_memory();
    for op in [ToolOp::ReadFile, ToolOp::WriteFile, ToolOp::DeleteFile] {
        let d = decide_with(
            &m,
            "replace",
            AuthorizationMode::Bypass,
            &file_action(op, PathZone::Sandbox, "a.md"),
        );
        assert!(d.allowed, "放行模式下沙箱 {op:?} 应放行");
    }
}

/// 系统路径(C 盘)写/删:三档模式一律需授权(硬底线)
#[test]
fn system_path_write_delete_requires_auth_in_all_modes() {
    let m = ToolPermissionManager::in_memory();
    for mode in [
        AuthorizationMode::Strict,
        AuthorizationMode::Loose,
        AuthorizationMode::Bypass,
    ] {
        let a = file_action(ToolOp::WriteFile, PathZone::SystemPath, "C:\\Windows\\x");
        let d = decide_with(&m, "my_plugin", mode, &a);
        assert!(!d.allowed, "{mode:?} 下写系统路径应需授权");
        let a = file_action(ToolOp::DeleteFile, PathZone::SystemPath, "C:\\Windows\\x");
        let d = decide_with(&m, "my_plugin", mode, &a);
        assert!(!d.allowed, "{mode:?} 下删系统路径应需授权");
    }
}

/// 外部工具参数含系统路径但操作未知(Other):三档一律需授权
#[test]
fn opaque_external_with_system_path_requires_auth_in_all_modes() {
    let m = ToolPermissionManager::in_memory();
    let a = ToolAction {
        op: ToolOp::Other,
        zone: PathZone::SystemPath,
        target: Some("C:\\x".into()),
        reason: "外部工具参数含系统路径 C:\\x".into(),
        exec_risk: None,
        exec_command: None,
        exec_cwd: None,
    };
    for mode in [
        AuthorizationMode::Strict,
        AuthorizationMode::Loose,
        AuthorizationMode::Bypass,
    ] {
        let d = decide_with(&m, "my_plugin", mode, &a);
        assert!(!d.allowed, "{mode:?} 下外部工具系统路径调用应需授权");
    }
}

/// 非文件操作(写对话气泡、查世界书)不受文件规则影响,走原风险裁决
#[test]
fn non_file_ops_follow_risk_policy() {
    let m = ToolPermissionManager::in_memory();
    // write target=bubble → Other + Safe 风险(read 是 Safe;write 是 Dangerous)
    let safe = decide_with(&m, "read", AuthorizationMode::Strict, &other_action());
    assert!(safe.allowed, "安全工具在严格模式下仍自动执行");
    // Dangerous 工具在严格/宽松下等待授权,放行模式下放行
    let strict = decide_with(
        &m,
        "memory_write",
        AuthorizationMode::Strict,
        &other_action(),
    );
    assert!(!strict.allowed);
    let bypass = decide_with(
        &m,
        "memory_write",
        AuthorizationMode::Bypass,
        &other_action(),
    );
    assert!(bypass.allowed);
}

/// 「始终需授权」清单对三档都生效,即使显式授权之前
#[test]
fn always_required_overrides_mode() {
    let m = ToolPermissionManager::in_memory();
    let a = file_action(ToolOp::WriteFile, PathZone::Sandbox, "a.md");
    for mode in [
        AuthorizationMode::Strict,
        AuthorizationMode::Loose,
        AuthorizationMode::Bypass,
    ] {
        let d = m.decide_with_policy("write", &context(), true, false, mode, &a, true);
        assert!(!d.allowed, "{mode:?} 下始终需授权清单应拦截");
        assert!(d.reason.contains("始终需授权"));
    }
}

/// 显式授权优先于文件规则:严格模式下已授权 read 可直接读文件
#[test]
fn explicit_grant_beats_strict_file_rule() {
    let m = ToolPermissionManager::in_memory();
    m.authorize("read", "session", "s").unwrap();
    let a = file_action(ToolOp::ReadFile, PathZone::Sandbox, "a.md");
    let d = decide_with(&m, "read", AuthorizationMode::Strict, &a);
    assert!(d.allowed);
    assert!(d.reason.contains("显式授权"));
}

/// DC-3 / L8:`classifications` 是保留字段——无 API/UI 写入入口,但手改磁盘仍生效。
/// 双向钉死:① 别以为它死了而删字段(手改配置的用户会静默变回 Dangerous);
/// ② 别以为它已可配而按它写 UI(生产永远拿不到值)。
#[test]
fn classifications_is_read_from_disk_but_has_no_write_entry() {
    let root = TempDataDir::new("permission-classifications");
    let path = root.join("permissions.json");
    std::fs::write(
        &path,
        r#"{"classifications":{"my_custom_tool":"safe"},"session_grants":{},"role_grants":{}}"#,
    )
    .unwrap();
    let m = ToolPermissionManager::load(path);
    assert_eq!(
        m.risk_for("my_custom_tool"),
        ToolRisk::Safe,
        "手改 classifications 应被 risk_for 读到(保留字段仍然生效)"
    );
    assert_eq!(
        m.risk_for("some_unlisted_plugin_tool"),
        ToolRisk::Dangerous,
        "未登记工具恒为危险级——插件/MCP 工具在生产中即走这一支"
    );
}

/// 匿名会话(character_id 为空)不命中角色授权,防止串权。
/// 场景:历史配置或手改的 tool_permissions.json 里存在 role_grants[""]。
#[test]
fn anonymous_session_does_not_match_role_grants() {
    let root = TempDataDir::new("permission-anon");
    let path = root.join("permissions.json");
    std::fs::write(
        &path,
        r#"{"classifications":{},"session_grants":{},"role_grants":{"":["memory_write"]}}"#,
    )
    .unwrap();
    let m = ToolPermissionManager::load(path);
    let anon = ToolContext {
        session_id: "s1".into(),
        character_id: String::new(),
        agent_depth: 0,
        scope: None,
        budget: None,
    };
    let d = m.decide("memory_write", &anon);
    assert!(!d.allowed, "空角色不应命中 role_grants[\"\"]");
}

/// authorize 拒绝空 scope_id(旧实现会写入 role_grants[""],造成跨匿名会话串权)
#[test]
fn authorize_rejects_empty_scope_id() {
    let m = ToolPermissionManager::in_memory();
    assert!(m.authorize("read", "role", "").is_err());
    assert!(m.authorize("read", "session", "  ").is_err());
}

/// revoke_scope 幂等且清空整段
#[test]
fn revoke_scope_is_idempotent() {
    let m = ToolPermissionManager::in_memory();
    m.authorize("search", "session", "s").unwrap();
    m.authorize("read", "session", "s").unwrap();
    m.revoke_scope("session", "s").unwrap();
    let d = m.decide("search", &context());
    assert!(!d.allowed);
    // 再次调用仍成功(幂等)
    m.revoke_scope("session", "s").unwrap();
}

/// 孤儿会话授权清理
#[test]
fn prune_orphan_session_grants_removes_stale_entries() {
    let m = ToolPermissionManager::in_memory();
    m.authorize("search", "session", "alive").unwrap();
    m.authorize("search", "session", "dead").unwrap();
    let mut existing = std::collections::HashSet::new();
    existing.insert("alive".to_string());
    assert_eq!(m.prune_orphan_session_grants(&existing).unwrap(), 1);
    let alive = ToolContext {
        session_id: "alive".into(),
        character_id: "r".into(),
        agent_depth: 0,
        scope: None,
        budget: None,
    };
    assert!(m.decide("search", &alive).allowed);
    let dead = ToolContext {
        session_id: "dead".into(),
        character_id: "r".into(),
        agent_depth: 0,
        scope: None,
        budget: None,
    };
    assert!(!m.decide("search", &dead).allowed);
}

// ==================== 命令执行(Exec)授权矩阵 ====================

/// 构造一个命令执行类 ToolAction(风险级由 classify 内部判定)。
fn exec_action(cmd: &str) -> ToolAction {
    crate::tools::action_class::classify(
        "bash",
        &format!(r#"{{"command":"{cmd}"}}"#),
        crate::tools::action_class::ToolOrigin::Builtin,
    )
}

/// **核心安全契约**:破坏性/提权命令在**任何**授权模式下都不被放行
/// (含 Bypass)——否则放行模式等于「静默执行任意命令」。
/// KEDAI-03(审查修复批 C,2026-10-16):Windows 删除族(del/erase/rd)并入本契约。
#[test]
fn destructive_and_admin_commands_never_auto_allowed() {
    let m = ToolPermissionManager::in_memory();
    for cmd in [
        "rm -rf /tmp/x",
        "sudo reboot",
        "dd if=/dev/zero of=/dev/sda",
        "pm list packages",
        "del /q disposable.txt",
        "erase /q disposable.txt",
        "rd /s /q build",
    ] {
        let a = exec_action(cmd);
        assert!(a.is_exec_op(), "{cmd} 应归类为 Exec");
        for mode in [
            AuthorizationMode::Strict,
            AuthorizationMode::Loose,
            AuthorizationMode::Bypass,
        ] {
            let d = decide_with(&m, "bash", mode, &a);
            assert!(
                !d.allowed,
                "{cmd} 在 {mode:?} 下不应自动放行(高危命令硬门);理由:{}",
                d.reason
            );
            assert!(
                d.reason.contains("逐条确认"),
                "理由应说明需确认:{}",
                d.reason
            );
        }
    }
}

/// 只读命令:严格/宽松下需授权,放行模式下放行(非高危,不制造确认疲劳)。
#[test]
fn safe_command_follows_three_mode_matrix() {
    let m = ToolPermissionManager::in_memory();
    let a = exec_action("ls -la");
    assert!(!decide_with(&m, "bash", AuthorizationMode::Strict, &a).allowed);
    assert!(!decide_with(&m, "bash", AuthorizationMode::Loose, &a).allowed);
    assert!(decide_with(&m, "bash", AuthorizationMode::Bypass, &a).allowed);
}

/// 写入类命令(非高危):放行模式放行,严格模式需授权。
#[test]
fn sensitive_command_not_treated_as_destructive() {
    let m = ToolPermissionManager::in_memory();
    let a = exec_action("mkdir -p build");
    assert!(!decide_with(&m, "bash", AuthorizationMode::Strict, &a).allowed);
    assert!(decide_with(&m, "bash", AuthorizationMode::Bypass, &a).allowed);
}

/// bash 的风险级恒为 Dangerous(显式登记,不依赖通配兜底)。
#[test]
fn bash_registered_as_dangerous() {
    let m = ToolPermissionManager::in_memory();
    assert_eq!(m.risk_for("bash"), ToolRisk::Dangerous);
}

/// ★ 回归测试(2026-09-13 冒烟实测发现的缺口):
/// **工具级显式授权不得豁免命令级高危硬门**。
/// 背景:bash 是单一工具名,用户授权 bash 后,同一工具既能跑 ls 也能跑 rm -rf;
/// 修复前 explicitly_allowed 在 exec 硬门之前判定,导致授权 bash 后 rm -rf 直接执行。
#[test]
fn explicit_tool_grant_does_not_bypass_destructive_command_gate() {
    let m = ToolPermissionManager::in_memory();
    // 授予会话级 bash 授权(模拟用户点过「本次授权」)
    m.authorize("bash", "session", "s").unwrap();
    let a = exec_action("rm -rf /important");
    for mode in [
        AuthorizationMode::Strict,
        AuthorizationMode::Loose,
        AuthorizationMode::Bypass,
    ] {
        let d = decide_with(&m, "bash", mode, &a);
        assert!(
            !d.allowed,
            "会话已授权 bash,但高危命令仍必须逐条确认(而非直接执行);模式 {mode:?}"
        );
    }
    // 提权命令同理
    let a2 = exec_action("sudo rm -rf /");
    assert!(!decide_with(&m, "bash", AuthorizationMode::Bypass, &a2).allowed);
    // KEDAI-03:Windows 删除族同样不被工具级授权豁免
    let a3 = exec_action("del /q disposable.txt");
    assert!(
        !decide_with(&m, "bash", AuthorizationMode::Bypass, &a3).allowed,
        "已授权 bash 亦不得静默执行 del;理由:{}",
        decide_with(&m, "bash", AuthorizationMode::Bypass, &a3).reason
    );
}

/// ★ 任务模式白名单(custom_authorized=true,即 ToolGate 名单内工具)不得豁免
/// 命令级高危硬门:无人值守任务没有 UI 确认通道,rm -rf/sudo 必须直接拒绝;
/// 普通命令仍经白名单放行(证明硬化断言非恒真)。
/// KEDAI-03:Windows 删除族(del/erase)同样走硬门拒绝,不落地为「任务里能静默删文件」。
#[test]
fn task_whitelist_does_not_bypass_destructive_command_gate() {
    let m = ToolPermissionManager::in_memory();
    let ctx = ToolContext {
        session_id: "task:s1".into(),
        character_id: String::new(),
        agent_depth: 0,
        scope: None,
        budget: None,
    };
    for cmd in [
        "rm -rf /important",
        "sudo reboot",
        "del /q disposable.txt",
        "erase /q disposable.txt",
    ] {
        let a = exec_action(cmd);
        let d = m.decide_with_policy(
            "bash",
            &ctx,
            true,
            true,
            AuthorizationMode::Loose,
            &a,
            false,
        );
        assert!(
            !d.allowed,
            "任务白名单不得放行高危命令 {cmd};理由:{}",
            d.reason
        );
    }
    let a = exec_action("ls -la");
    let d = m.decide_with_policy(
        "bash",
        &ctx,
        true,
        true,
        AuthorizationMode::Loose,
        &a,
        false,
    );
    assert!(d.allowed, "普通命令应经任务白名单放行:{}", d.reason);
}

/// ★ CU-1(2026-10-06):屏幕/输入类命令提级的核心契约——任何授权模式都不自动放行,
/// 含 Bypass、任务白名单(custom_authorized=true)与工具级显式授权;
/// 理由须带「屏幕/输入」类别标签与后果说明(确认卡据此展示)。
#[test]
fn screen_input_commands_never_auto_allowed_in_any_mode() {
    let m = ToolPermissionManager::in_memory();
    for cmd in ["screencap -p /sdcard/a.png", "input tap 100 200"] {
        let a = exec_action(cmd);
        assert!(a.is_exec_op(), "{cmd} 应归类为 Exec");
        assert_eq!(
            a.exec_risk,
            Some(crate::tools::command_risk::CommandRisk::ScreenInput),
            "{cmd} 应判为屏幕/输入类"
        );
        for mode in [
            AuthorizationMode::Strict,
            AuthorizationMode::Loose,
            AuthorizationMode::Bypass,
        ] {
            let d = decide_with(&m, "bash", mode, &a);
            assert!(
                !d.allowed,
                "{cmd} 在 {mode:?} 下不应自动放行;理由:{}",
                d.reason
            );
            assert!(
                d.reason.contains("屏幕/输入"),
                "理由应含类别标签:{}",
                d.reason
            );
            assert!(
                d.reason.contains("逐条确认"),
                "理由应说明需确认:{}",
                d.reason
            );
            assert!(
                d.reason.contains("代替用户操作真实设备"),
                "理由应含后果说明:{}",
                d.reason
            );
        }
        // 任务白名单(无人值守)→ 直接拒绝,不得放行
        let ctx = ToolContext {
            session_id: "task:s1".into(),
            character_id: String::new(),
            agent_depth: 0,
            scope: None,
            budget: None,
        };
        let d = m.decide_with_policy(
            "bash",
            &ctx,
            true,
            true,
            AuthorizationMode::Loose,
            &a,
            false,
        );
        assert!(
            !d.allowed,
            "任务白名单不得放行屏幕/输入类命令 {cmd};理由:{}",
            d.reason
        );
        // 工具级显式授权不得豁免(与 rm -rf 同款回归)
        m.authorize("bash", "session", "s").unwrap();
        let d = decide_with(&m, "bash", AuthorizationMode::Loose, &a);
        assert!(!d.allowed, "已授权 bash 亦不得放行 {cmd};理由:{}", d.reason);
    }
}

/// 非高危命令仍受工具级授权放行(授权 bash 后 ls 不再重复问)。
#[test]
fn explicit_tool_grant_still_applies_to_safe_commands() {
    let m = ToolPermissionManager::in_memory();
    m.authorize("bash", "session", "s").unwrap();
    let a = exec_action("ls -la");
    assert!(
        decide_with(&m, "bash", AuthorizationMode::Strict, &a).allowed,
        "只读命令在已授权后应放行,避免每次都弹确认"
    );
}

/// 「始终需授权」清单对 bash 同样生效(用户可再加一道锁)。
#[test]
fn bash_respects_always_required_list() {
    let m = ToolPermissionManager::in_memory();
    let a = exec_action("ls");
    let d = m.decide_with_policy(
        "bash",
        &context(),
        true,
        false,
        AuthorizationMode::Bypass,
        &a,
        true,
    );
    assert!(!d.allowed, "在始终需授权清单中即使放行模式也不得放行");
}
