#![cfg(test)]

use super::*;
use crate::utils::test_support::TempDataDir;

#[test]
fn audit_root_siblings_block_migration_without_overwrite() {
    for dir in [IMPORTS_DIR_NAME, OUTPUTS_DIR_NAME, TASK_RECORDS_DIR_NAME] {
        for with_data in [false, true] {
            let source = TempDataDir::new("audit-source");
            let target = TempDataDir::new("audit-target");
            let pointer = TempDataDir::new("audit-pointer");
            let mut cfg = crate::config::test_config();
            cfg.data_dir = source.path().to_path_buf();
            cfg.imports_dir = source.join("imports");
            cfg.images_dir = source.join("images");
            cfg.task_scratch_dir = source.join("scratch");
            std::fs::write(source.join("settings.json"), "新设置").unwrap();
            if with_data {
                std::fs::create_dir_all(target.join("data")).unwrap();
            }
            let existing = target.join(dir).join("preserve.json");
            std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
            std::fs::write(&existing, "原有数据").unwrap();
            let pointer_path = pointer.join("pointer.json");
            let svc =
                DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());
            assert!(
                matches!(
                    svc.apply_to_root(target.path()),
                    Err(DataLocationError::BadRequest(_))
                ),
                "{dir}, data={with_data}"
            );
            assert_eq!(std::fs::read_to_string(existing).unwrap(), "原有数据");
            assert!(!target.join("data/settings.json").exists());
            assert!(!pointer_path.exists());
            assert!(!source.join(MIGRATED_MARKER).exists());
        }
    }
}

#[test]
fn audit_import_archives_keep_database_like_names() {
    let source = TempDataDir::new("audit-archives");
    let target = TempDataDir::new("audit-archives-target");
    let pointer = TempDataDir::new("audit-archives-pointer");
    let mut cfg = crate::config::test_config();
    cfg.data_dir = source.path().to_path_buf();
    cfg.imports_dir = source.join("imports");
    cfg.images_dir = source.join("images");
    cfg.task_scratch_dir = source.join("scratch");
    let archive = cfg.imports_dir.join("20261109-120000");
    std::fs::create_dir_all(&archive).unwrap();
    let names = [
        "preset.bak-202611.json",
        "kedai.db",
        "notes-wal",
        "notes-shm",
        ".verify-card",
        "notes.log",
        MIGRATED_MARKER,
    ];
    for name in names {
        std::fs::write(archive.join(name), name).unwrap();
    }
    let svc = DataLocationService::with_pointer_path(cfg, pointer.join("p.json"), Arc::default());
    svc.apply_to_root(target.path()).unwrap();
    for name in names {
        assert_eq!(
            std::fs::read_to_string(target.join("imports/20261109-120000").join(name)).unwrap(),
            name
        );
        assert_eq!(std::fs::read_to_string(archive.join(name)).unwrap(), name);
    }
    assert!(!target.join("data/imports").exists());
}

/// 构造真实首启空壳（与 `AppState::new` 落盘的库、默认角色、默认流程库、空产物目录完全同源，
/// 避免 `AppState` 内部的 `OnceLock` 循环引用在 Windows 测试进程内锁住目标 `kedai.db` 句柄）。
fn seed_real_first_start_empty_shell(target_root: &Path) {
    data_location::ensure_root_layout(target_root).unwrap();
    let derived = data_location::derived_paths(target_root);
    let db = Arc::new(
        crate::models::db::Db::open(&derived.data_dir.join("kedai.db"), &derived.data_dir)
            .expect("建目标首启库失败"),
    );
    let characters = crate::services::character_service::CharacterService::new(
        db.clone(),
        derived.data_dir.clone(),
    );
    characters.seed_default_character();
    let _images = crate::services::image_service::ImageService::new_in(derived.images_dir);
    let _flows = crate::services::agent_flow_service::AgentFlowService::new(
        derived.data_dir,
        Vec::new(),
        false,
        false,
    );
}

/// DATA-LOC-2：真实首启空壳（建库、builtin-system 角色、global_usage 零行、
/// backfill_meta、默认流程库及空子目录）必须被识别为可安全迁移的空壳，而不是误判成已有用户数据。
#[test]
fn data_loc_2_allows_real_first_start_empty_shell() {
    let source = TempDataDir::new("dl2-shell-src");
    let target_parent = TempDataDir::new("dl2-shell-dst");
    let pointer_dir = TempDataDir::new("dl2-shell-ptr");
    let target_root = target_parent.join("Kedai-Data");

    seed_real_first_start_empty_shell(&target_root);

    // 源目录放真实用户数据
    std::fs::write(source.join("settings.json"), r#"{"model":"from-src"}"#).unwrap();
    {
        let conn = rusqlite::Connection::open(source.join("kedai.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY);\
             INSERT INTO sessions (id) VALUES ('src-sess-1');",
        )
        .unwrap();
    }

    let mut cfg = crate::config::test_config();
    cfg.data_dir = source.path().to_path_buf();
    cfg.images_dir = source.join("images");
    cfg.imports_dir = source.join("imports");
    cfg.task_scratch_dir = source.path().parent().unwrap().join("dl2-shell-scratch");
    let pointer_path = pointer_dir.join("data-location.json");
    let svc = DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());

    let outcome = svc
        .apply_to_root(&target_root)
        .expect("真实首启空壳应当允许迁移");
    assert!(outcome.migrated);
    assert_eq!(
        std::fs::read_to_string(target_root.join("data/settings.json")).unwrap(),
        r#"{"model":"from-src"}"#
    );
    let check = rusqlite::Connection::open(target_root.join("data/kedai.db")).unwrap();
    let count: i64 = check
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE id = 'src-sess-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1, "源库数据必须迁入目标库");
    assert!(data_location::read_pointer_from(&pointer_path).is_some());
}

/// DATA-LOC-2：未知 schema、未列举的业务表数据、损坏库、未识别文件与纯 settings.json
/// 一律不得放行覆盖，且拒绝时原目标、指针与源标记全部不变。
#[test]
fn data_loc_2_rejects_unknown_schema_corrupt_db_and_extra_files() {
    // 1) 未知 schema 表（哪怕 0 行）→ 拒绝(BadRequest)
    {
        let source = TempDataDir::new("dl2-unk-src");
        let target_parent = TempDataDir::new("dl2-unk-dst");
        let pointer_dir = TempDataDir::new("dl2-unk-ptr");
        let target_root = target_parent.join("Kedai-Data");
        std::fs::write(source.join("settings.json"), "{}").unwrap();
        let target_data = target_root.join(DATA_DIR_NAME);
        std::fs::create_dir_all(&target_data).unwrap();
        let db_path = target_data.join("kedai.db");
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch("CREATE TABLE third_party_custom (id INTEGER PRIMARY KEY);")
                .unwrap();
        }
        let before = std::fs::read(&db_path).unwrap();
        let mut cfg = crate::config::test_config();
        cfg.data_dir = source.path().to_path_buf();
        cfg.images_dir = source.join("images");
        cfg.imports_dir = source.join("imports");
        cfg.task_scratch_dir = source.join("scratch");
        let pointer_path = pointer_dir.join("p.json");
        let svc = DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());
        let res = svc.apply_to_root(&target_root);
        assert!(
            matches!(res, Err(DataLocationError::BadRequest(_))),
            "未知 schema 表必须拒绝覆盖，实际: {res:?}"
        );
        assert_eq!(std::fs::read(&db_path).unwrap(), before);
        assert!(!pointer_path.exists());
        assert!(!source.join(MIGRATED_MARKER).exists());
    }

    // 2) 未在旧 13 表名单内的 Kedai 持久化业务表（如 user_scripts）→ 拒绝(BadRequest)
    {
        let source = TempDataDir::new("dl2-tbl-src");
        let target_parent = TempDataDir::new("dl2-tbl-dst");
        let pointer_dir = TempDataDir::new("dl2-tbl-ptr");
        let target_root = target_parent.join("Kedai-Data");
        std::fs::write(source.join("settings.json"), "{}").unwrap();
        let target_data = target_root.join(DATA_DIR_NAME);
        std::fs::create_dir_all(&target_data).unwrap();
        let db_path = target_data.join("kedai.db");
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE user_scripts (id TEXT PRIMARY KEY, scope TEXT NOT NULL);\
                 INSERT INTO user_scripts VALUES ('u1', 'global');",
            )
            .unwrap();
        }
        let mut cfg = crate::config::test_config();
        cfg.data_dir = source.path().to_path_buf();
        cfg.images_dir = source.join("images");
        cfg.imports_dir = source.join("imports");
        cfg.task_scratch_dir = source.join("scratch");
        let pointer_path = pointer_dir.join("p.json");
        let svc = DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());
        let res = svc.apply_to_root(&target_root);
        assert!(
            matches!(res, Err(DataLocationError::BadRequest(_))),
            "含 user_scripts 业务记录的目标库必须拒绝覆盖，实际: {res:?}"
        );
        assert!(!pointer_path.exists());
    }

    // 3) 损坏的非 SQLite 数据库文件 → 按 500(Internal) 拒绝，绝不当空壳覆盖
    {
        let source = TempDataDir::new("dl2-corrupt-src");
        let target_parent = TempDataDir::new("dl2-corrupt-dst");
        let pointer_dir = TempDataDir::new("dl2-corrupt-ptr");
        let target_root = target_parent.join("Kedai-Data");
        std::fs::write(source.join("settings.json"), "{}").unwrap();
        let target_data = target_root.join(DATA_DIR_NAME);
        std::fs::create_dir_all(&target_data).unwrap();
        let db_path = target_data.join("kedai.db");
        std::fs::write(&db_path, b"corrupted-not-a-sqlite-header").unwrap();
        let mut cfg = crate::config::test_config();
        cfg.data_dir = source.path().to_path_buf();
        cfg.images_dir = source.join("images");
        cfg.imports_dir = source.join("imports");
        cfg.task_scratch_dir = source.join("scratch");
        let pointer_path = pointer_dir.join("p.json");
        let svc = DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());
        let res = svc.apply_to_root(&target_root);
        assert!(
            matches!(res, Err(DataLocationError::Internal(_))),
            "损坏库读库失败必须按 500 拒绝覆盖，实际: {res:?}"
        );
        assert_eq!(
            std::fs::read(&db_path).unwrap(),
            b"corrupted-not-a-sqlite-header"
        );
        assert!(!pointer_path.exists());
        assert!(!source.join(MIGRATED_MARKER).exists());
    }

    // 4) data/ 下未识别用户文件（无 DB 无 settings.json）、修改过的 agent_flows.json 与非内置角色 → 拒绝
    for (rel_path, content) in [
        ("AGENTS_RUNTIME.md", "自定义主提示词"),
        ("characters/custom-card.json", "{}"),
        ("settings.json", "{}"),
        (
            "agent_flows.json",
            r#"{"current_flow_id":"user-flow","flows":[{"id":"user-flow","name":"用户流程","enabled":true,"steps":[]}],"seeded_pack_ids":[]}"#,
        ),
    ] {
        let source = TempDataDir::new("dl2-file-src");
        let target_parent = TempDataDir::new("dl2-file-dst");
        let pointer_dir = TempDataDir::new("dl2-file-ptr");
        let target_root = target_parent.join("Kedai-Data");
        std::fs::write(source.join("settings.json"), "src").unwrap();
        let existing = target_root.join(DATA_DIR_NAME).join(rel_path);
        std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
        std::fs::write(&existing, content).unwrap();
        let mut cfg = crate::config::test_config();
        cfg.data_dir = source.path().to_path_buf();
        cfg.images_dir = source.join("images");
        cfg.imports_dir = source.join("imports");
        cfg.task_scratch_dir = source.join("scratch");
        let pointer_path = pointer_dir.join("p.json");
        let svc = DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());
        let res = svc.apply_to_root(&target_root);
        assert!(
            matches!(res, Err(DataLocationError::BadRequest(_))),
            "目标含 {rel_path} 时必须拒绝覆盖，实际: {res:?}"
        );
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), content);
        assert!(!pointer_path.exists());
        assert!(!source.join(MIGRATED_MARKER).exists());
    }
}

/// DATA-LOC-2：非终态任务拦截(409)发生在清理目标 WAL/SHM 之前，拒绝时目标文件零变更；
/// 同根重复请求保持幂等。
#[test]
fn data_loc_2_busy_rejection_preserves_target_wal_and_same_root_is_idempotent() {
    let source = TempDataDir::new("dl2-busy-src");
    let target_parent = TempDataDir::new("dl2-busy-dst");
    let pointer_dir = TempDataDir::new("dl2-busy-ptr");
    let target_root = target_parent.join("Kedai-Data");

    // 目标为真实首启空壳：先 checkpoint 刷盘再放一个 0 字节合法空 WAL，验证 409 前不被删除
    seed_real_first_start_empty_shell(&target_root);
    {
        let conn =
            rusqlite::Connection::open(target_root.join(DATA_DIR_NAME).join("kedai.db")).unwrap();
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    let wal_sentinel = target_root.join(DATA_DIR_NAME).join("kedai.db-wal");
    std::fs::write(&wal_sentinel, b"").unwrap();

    // 源库存在运行中任务
    {
        let conn = rusqlite::Connection::open(source.join("kedai.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (id TEXT PRIMARY KEY, status TEXT NOT NULL);\
             INSERT INTO tasks VALUES ('t-run', 'running');",
        )
        .unwrap();
    }

    let mut cfg = crate::config::test_config();
    cfg.data_dir = source.path().to_path_buf();
    cfg.images_dir = source.join("images");
    cfg.imports_dir = source.join("imports");
    cfg.task_scratch_dir = source.join("scratch");
    let pointer_path = pointer_dir.join("p.json");
    let svc =
        DataLocationService::with_pointer_path(cfg.clone(), pointer_path.clone(), Arc::default());

    let res = svc.apply_to_root(&target_root);
    assert!(
        matches!(res, Err(DataLocationError::Busy(_))),
        "有运行中任务必须返回 409 Busy，实际: {res:?}"
    );
    assert!(wal_sentinel.is_file(), "409 拒绝前不得删除目标 WAL");
    assert!(!pointer_path.exists());

    // 同一根幂等：即使已有用户数据也返回 Ok(migrated=false)
    let mut same_cfg = cfg;
    same_cfg.data_root = Some(target_root.clone());
    same_cfg.data_dir = target_root.join(DATA_DIR_NAME);
    std::fs::write(same_cfg.data_dir.join("settings.json"), r#"{"keep":true}"#).unwrap();
    let same_svc = DataLocationService::with_pointer_path(same_cfg, pointer_path, Arc::default());
    let out = same_svc.apply_to_root(&target_root).expect("同根必须幂等");
    assert!(!out.migrated);
    assert_eq!(
        std::fs::read_to_string(target_root.join("data/settings.json")).unwrap(),
        r#"{"keep":true}"#
    );
}

/// DATA-LOC-3：归档复制遇到目标同名文件时必须拒绝覆盖并保留既有文件内容；
/// 迁移复制中途失败时，旧指针与源迁移标记都保持不变。
#[test]
fn data_loc_3_archive_copy_never_overwrites_and_failure_keeps_pointer_intact() {
    // 1) 同名碰撞：目标目录已有 clash.json，归档复制必须报错且绝不覆盖
    let src = TempDataDir::new("dl3-clash-src");
    let dst = TempDataDir::new("dl3-clash-dst");
    std::fs::write(src.join("clash.json"), b"new-from-src").unwrap();
    std::fs::write(dst.join("clash.json"), b"existing-must-keep").unwrap();

    let err = copy_tree_inner(src.path(), dst.path(), false, false, true)
        .expect_err("目标已存在同名归档时必须拒绝覆盖");
    assert!(
        err.contains("已存在") || err.contains("存在"),
        "错误原因应指明目标文件已存在: {err}"
    );
    assert_eq!(
        std::fs::read(dst.join("clash.json")).unwrap(),
        b"existing-must-keep",
        "碰撞时既有目标文件字节绝不得被覆盖"
    );

    // 2) 注入归档复制失败：旧指针指向旧根，迁移失败后旧指针与源迁移标记均不变
    let source = TempDataDir::new("dl3-fail-src");
    let imports = TempDataDir::new("dl3-fail-imp");
    let pointer_dir = TempDataDir::new("dl3-fail-ptr");
    let target_parent = TempDataDir::new("dl3-fail-dst");
    let target_root = target_parent.join("Kedai-Data");

    std::fs::write(source.join("settings.json"), r#"{"ok":1}"#).unwrap();
    let locked_file = imports.join("locked.json");
    std::fs::write(&locked_file, b"archive-bytes").unwrap();

    // 预置旧指针
    let pointer_path = pointer_dir.join("data-location.json");
    let old_root = source.path().parent().unwrap().join("old-Kedai-Data");
    let old_pointer = data_location::DataLocationPointer::new(old_root.clone());
    data_location::write_pointer_to(&pointer_path, &old_pointer).unwrap();
    let pointer_before = std::fs::read(&pointer_path).unwrap();

    // 在 Windows 用 share_mode(0) 独占锁制造读取失败；在 Unix 用 chmod 000（root 下跳过此子断言）
    #[cfg(windows)]
    let _lock_guard = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked_file)
            .expect("独占锁住源归档文件")
    };
    #[cfg(unix)]
    let should_assert_io_fail = {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&locked_file, std::fs::Permissions::from_mode(0o000));
        // 若以 root 运行（如某些容器）chmod 000 仍可读，检查是否确实不可读
        std::fs::File::open(&locked_file).is_err()
    };
    #[cfg(windows)]
    let should_assert_io_fail = true;

    if should_assert_io_fail {
        let mut cfg = crate::config::test_config();
        cfg.data_dir = source.path().to_path_buf();
        cfg.images_dir = source.join("images");
        cfg.imports_dir = imports.path().to_path_buf();
        cfg.task_scratch_dir = source.join("scratch");
        let svc = DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());
        let res = svc.apply_to_root(&target_root);
        assert!(
            matches!(res, Err(DataLocationError::Internal(_))),
            "归档复制失败必须中止迁移并返回 Internal，实际: {res:?}"
        );
        assert_eq!(
            std::fs::read(&pointer_path).unwrap(),
            pointer_before,
            "迁移失败时旧指针内容不得被改写"
        );
        assert!(
            !data_location::has_migrated_marker(source.path()),
            "迁移失败时不得写入源迁移标记"
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&locked_file, std::fs::Permissions::from_mode(0o644));
    }
}
