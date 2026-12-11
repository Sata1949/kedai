#![cfg(test)]

use super::*;
use crate::utils::test_support::TempDataDir;
use rusqlite::Connection;

fn service_for(source: &TempDataDir, pointer: &Path) -> DataLocationService {
    let mut cfg = crate::config::test_config();
    cfg.data_dir = source.path().to_path_buf();
    cfg.images_dir = source.path().join("images");
    cfg.imports_dir = source.path().join("imports");
    cfg.task_scratch_dir = source.path().parent().unwrap().join("scratch-in-test");
    cfg.data_location_pending = true;
    cfg.data_location_managed = true;
    DataLocationService::with_pointer_path(cfg, pointer.to_path_buf(), Arc::default())
}

#[test]
fn status_reports_pending_and_drives() {
    let source = TempDataDir::new("dl-status");
    let pointer_dir = TempDataDir::new("dl-status-ptr");
    let svc = service_for(&source, &pointer_dir.join("data-location.json"));
    let status = svc.status();
    assert!(status.pending, "测试配置默认 pending");
    assert!(!status.legacy_data);
    // 盘符枚举只在 Windows 有意义(`drive_exists` 探 `X:\`);Linux 档明确返回 None。
    #[cfg(windows)]
    assert!(status.default_drive.is_some(), "至少应给出默认盘");
    #[cfg(not(windows))]
    assert!(status.default_drive.is_none());
}

#[test]
fn rejects_invalid_drive() {
    let source = TempDataDir::new("dl-bad");
    let pointer_dir = TempDataDir::new("dl-bad-ptr");
    let svc = service_for(&source, &pointer_dir.join("p.json"));
    assert!(matches!(
        svc.apply("not-a-drive"),
        Err(DataLocationError::BadRequest(_))
    ));
    assert!(matches!(
        svc.apply("1"),
        Err(DataLocationError::BadRequest(_))
    ));
}

/// 用真实存在的临时盘符不现实,故只测「目标冲突」与目录/指针路径的纯逻辑。
#[test]
fn migration_copy_tree_skips_db_and_preserves_source() {
    let source = TempDataDir::new("dl-copy-src");
    let target = TempDataDir::new("dl-copy-dst");
    std::fs::write(source.join("settings.json"), "{}").unwrap();
    std::fs::write(source.join("kedai.db"), b"db").unwrap();
    std::fs::write(source.join("kedai.db-wal"), b"wal").unwrap();
    std::fs::create_dir_all(source.join("characters")).unwrap();
    std::fs::write(source.join("characters").join("c.json"), "{}").unwrap();
    std::fs::create_dir_all(source.join("images")).unwrap();
    std::fs::write(source.join("images").join("a.png"), b"png").unwrap();

    copy_tree(source.path(), target.path(), true).expect("复制失败");
    assert!(target.join("settings.json").is_file());
    assert!(!target.join("kedai.db").exists(), "DB 由快照单独写");
    assert!(!target.join("kedai.db-wal").exists());
    assert!(target.join("characters").join("c.json").is_file());
    assert!(!target.join("images").exists(), "skip_images 应排除 images");
    assert!(source.join("kedai.db").is_file(), "源必须保留");
    assert!(source.join("images").join("a.png").is_file());
}

/// 完整迁移:data(含 DB 快照) / outputs/images / task-records 分流入位,
/// 源保留 + 迁移标记,指针写入注入路径。
#[test]
fn migrates_into_root_layout_and_writes_pointer() {
    let source = TempDataDir::new("dl-migrate-src");
    let scratch = TempDataDir::new("dl-migrate-scratch");
    let pointer_dir = TempDataDir::new("dl-migrate-ptr");
    let root_parent = TempDataDir::new("dl-migrate-root");
    let root = root_parent.join("Kedai-Data");

    std::fs::write(source.join("settings.json"), "{}").unwrap();
    {
        let conn = Connection::open(source.join("kedai.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY);\
             INSERT INTO sessions (id) VALUES ('s1');",
        )
        .unwrap();
    }
    std::fs::create_dir_all(source.join("images")).unwrap();
    std::fs::write(source.join("images").join("a.png"), b"png").unwrap();
    std::fs::create_dir_all(scratch.join("t1").join("parts")).unwrap();
    std::fs::write(scratch.join("t1").join("parts").join("x.txt"), b"x").unwrap();

    let mut cfg = crate::config::test_config();
    cfg.data_dir = source.path().to_path_buf();
    cfg.images_dir = source.join("images");
    cfg.imports_dir = source.join("imports");
    cfg.task_scratch_dir = scratch.path().to_path_buf();
    let pointer_path = pointer_dir.join("data-location.json");
    let svc = DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());

    let out = svc.apply_to_root(&root).expect("迁移失败");
    assert!(out.migrated && out.restart_required);
    assert!(root.join("data").join("settings.json").is_file());
    assert!(
        !root.join("data").join("images").exists(),
        "images 应搬到 outputs"
    );
    assert!(root.join("outputs").join("images").join("a.png").is_file());
    assert!(root
        .join("task-records")
        .join("t1")
        .join("parts")
        .join("x.txt")
        .is_file());
    assert!(root.join("imports").is_dir(), "四目录必须齐全");

    let pointer = data_location::read_pointer_from(&pointer_path).expect("指针未写");
    assert_eq!(pointer.root, root);
    assert!(pointer.migrated_from.contains(&source.path().to_path_buf()));

    assert!(source.join("kedai.db").is_file(), "源必须保留");
    assert!(data_location::has_migrated_marker(source.path()));

    let check = Connection::open(root.join("data").join("kedai.db")).unwrap();
    let n: i64 = check
        .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(n, 1, "快照必须包含源库数据");
}

/// Android 路径模式:apply_root_path 与盘符模式共用迁移逻辑,只多一层路径校验。
#[test]
fn apply_root_path_migrates_and_writes_pointer() {
    let source = TempDataDir::new("dl-root-src");
    let pointer_dir = TempDataDir::new("dl-root-ptr");
    let root_parent = TempDataDir::new("dl-root-parent");
    let root = root_parent.join("Kedai-Data");
    std::fs::write(source.join("settings.json"), "{}").unwrap();
    std::fs::create_dir_all(source.join("images")).unwrap();
    std::fs::write(source.join("images").join("a.png"), b"png").unwrap();

    let mut cfg = crate::config::test_config();
    cfg.data_dir = source.path().to_path_buf();
    cfg.images_dir = source.join("images");
    cfg.imports_dir = source.join("imports");
    cfg.task_scratch_dir = source.path().parent().unwrap().join("scratch-root-test");
    let pointer_path = pointer_dir.join("data-location.json");
    let svc = DataLocationService::with_pointer_path(cfg, pointer_path.clone(), Arc::default());

    let out = svc
        .apply_root_path(&root.to_string_lossy())
        .expect("路径模式迁移失败");
    assert!(out.migrated && out.restart_required);
    assert!(root.join("data").join("settings.json").is_file());
    assert!(root.join("outputs").join("images").join("a.png").is_file());
    let pointer = data_location::read_pointer_from(&pointer_path).expect("指针未写");
    assert_eq!(pointer.root, root);

    // 非法路径走 BadRequest,不落盘
    assert!(matches!(
        svc.apply_root_path("relative/Kedai-Data"),
        Err(DataLocationError::BadRequest(_))
    ));
}

/// DATA-LOC-3（P2）：切盘后历史归档必须出现在新根的有效归档目录。
///
/// 旧实现只搬 data / outputs-images / task-records 三路，`imports_dir` 完全没处理：
/// 旧布局的归档随 `data/` 一起被搬到 `data/imports/`（不是有效目录），
/// 而从已选数据根切盘时归档留在原盘。两种情况新根 `imports/` 都是空的。
#[test]
fn migration_moves_imports_into_effective_archive_dir() {
    // 情形一：旧布局 —— 归档在 <data>/imports/ 里
    let source = TempDataDir::new("dl-imp-legacy-src");
    let pointer_dir = TempDataDir::new("dl-imp-legacy-ptr");
    let root_parent = TempDataDir::new("dl-imp-legacy-root");
    let root = root_parent.join("Kedai-Data");
    std::fs::write(source.join("settings.json"), "{}").unwrap();
    std::fs::create_dir_all(source.join("imports")).unwrap();
    std::fs::write(source.join("imports").join("conv.json"), b"legacy").unwrap();
    // 归档目录里允许出现 .log,不能套用数据目录的日志后缀过滤
    std::fs::write(source.join("imports").join("trace.log"), b"logfile").unwrap();

    let mut cfg = crate::config::test_config();
    cfg.data_dir = source.path().to_path_buf();
    cfg.images_dir = source.join("images");
    cfg.imports_dir = source.join("imports");
    cfg.task_scratch_dir = source.path().parent().unwrap().join("scratch-imp-legacy");
    let svc =
        DataLocationService::with_pointer_path(cfg, pointer_dir.join("p.json"), Arc::default());
    svc.apply_to_root(&root).expect("旧布局迁移失败");

    let target_imports = root.join("imports");
    assert_eq!(
        std::fs::read(target_imports.join("conv.json")).unwrap(),
        b"legacy",
        "旧布局归档必须落到新根的有效归档目录"
    );
    assert_eq!(
        std::fs::read(target_imports.join("trace.log")).unwrap(),
        b"logfile",
        "归档里的 .log 不能被日志过滤规则丢掉"
    );
    assert!(
        !root.join("data").join("imports").join("conv.json").exists(),
        "旧布局归档不得重复落到 data/imports"
    );
    assert!(
        source.join("imports").join("conv.json").is_file(),
        "源归档必须保留"
    );

    // 情形二：已选数据根 —— 归档在 data 目录之外
    let source2 = TempDataDir::new("dl-imp-selected-src");
    let imports2 = TempDataDir::new("dl-imp-selected-archive");
    let pointer_dir2 = TempDataDir::new("dl-imp-selected-ptr");
    let root_parent2 = TempDataDir::new("dl-imp-selected-root");
    let root2 = root_parent2.join("Kedai-Data");
    std::fs::write(source2.join("settings.json"), "{}").unwrap();
    std::fs::write(imports2.join("outside.json"), b"outside").unwrap();

    let mut cfg2 = crate::config::test_config();
    cfg2.data_dir = source2.path().to_path_buf();
    cfg2.images_dir = source2.join("images");
    cfg2.imports_dir = imports2.path().to_path_buf();
    cfg2.task_scratch_dir = source2
        .path()
        .parent()
        .unwrap()
        .join("scratch-imp-selected");
    let svc2 =
        DataLocationService::with_pointer_path(cfg2, pointer_dir2.join("p.json"), Arc::default());
    svc2.apply_to_root(&root2).expect("已选根迁移失败");

    assert_eq!(
        std::fs::read(root2.join("imports").join("outside.json")).unwrap(),
        b"outside",
        "data 目录之外的归档也必须搬进新根 imports"
    );
    assert!(imports2.join("outside.json").is_file(), "源归档必须保留");
}

#[test]
fn active_tasks_are_detected_from_db() {
    let source = TempDataDir::new("dl-active");
    let conn = Connection::open(source.join("kedai.db")).unwrap();
    conn.execute_batch("CREATE TABLE tasks (id TEXT PRIMARY KEY, status TEXT NOT NULL);")
        .unwrap();
    assert!(!has_active_tasks(source.path()).unwrap());
    conn.execute("INSERT INTO tasks (id, status) VALUES ('t1','running')", [])
        .unwrap();
    assert!(has_active_tasks(source.path()).unwrap());
    conn.execute("UPDATE tasks SET status='done' WHERE id='t1'", [])
        .unwrap();
    assert!(!has_active_tasks(source.path()).unwrap());
}

/// DATA-LOC-2（P1）：目标盘已有用户数据时必须拒绝迁移。
///
/// `config::dir_has_user_data` 只认「设置 / 非内置角色 / 会话」，因此「只有已完成任务」
/// 的库会被判成空壳并整盘覆盖。本测试锁住四条独立的拒绝判据。
#[test]
fn rejects_migration_over_target_with_user_data() {
    /// 一种「目标盘已有用户数据」的形态。
    struct Case {
        label: &'static str,
        /// 目标库建表与插数的 SQL（空串表示不建库）。
        sql: &'static str,
        /// 额外在目标数据目录里造的文件（不建库的形态用）。
        make_files: fn(&Path),
    }

    let no_files: fn(&Path) = |_| {};
    let cases = [
        Case {
            label: "只有已完成任务",
            sql: "CREATE TABLE tasks (id TEXT PRIMARY KEY, status TEXT NOT NULL);\
                  INSERT INTO tasks (id, status) VALUES ('done-1','done');",
            make_files: no_files,
        },
        Case {
            label: "只有任务附件记录",
            sql: "CREATE TABLE task_attachments (id TEXT PRIMARY KEY, rel_path TEXT NOT NULL);\
                  INSERT INTO task_attachments (id, rel_path) VALUES ('a1','x.txt');",
            make_files: no_files,
        },
        Case {
            label: "只有任务事件",
            sql: "CREATE TABLE task_events (id INTEGER PRIMARY KEY, payload TEXT);\
                  INSERT INTO task_events (id, payload) VALUES (1,'{}');",
            make_files: no_files,
        },
        Case {
            label: "只有导入归档文件",
            sql: "",
            make_files: |data| {
                std::fs::create_dir_all(data.join("imports")).unwrap();
                std::fs::write(data.join("imports").join("old.txt"), b"user file").unwrap();
            },
        },
    ];

    for Case {
        label,
        sql,
        make_files,
    } in cases
    {
        let source = TempDataDir::new("dl-cover-src");
        let pointer_dir = TempDataDir::new("dl-cover-ptr");
        let root_parent = TempDataDir::new("dl-cover-root");
        let root = root_parent.join("Kedai-Data");
        std::fs::write(source.join("settings.json"), "{}").unwrap();

        // 在目标盘预先放一套「有用户数据」的数据目录
        let target_data = root.join(DATA_DIR_NAME);
        std::fs::create_dir_all(&target_data).unwrap();
        if !sql.is_empty() {
            let conn = Connection::open(target_data.join("kedai.db")).unwrap();
            conn.execute_batch(sql).unwrap();
        }
        make_files(&target_data);

        let mut cfg = crate::config::test_config();
        cfg.data_dir = source.path().to_path_buf();
        cfg.images_dir = source.join("images");
        cfg.imports_dir = source.join("imports");
        cfg.task_scratch_dir = source.path().parent().unwrap().join("scratch-cover");
        let svc =
            DataLocationService::with_pointer_path(cfg, pointer_dir.join("p.json"), Arc::default());

        let outcome = svc.apply_to_root(&root);
        assert!(
            matches!(outcome, Err(DataLocationError::BadRequest(_))),
            "目标有用户数据（{label}）时必须拒绝迁移,实际: {outcome:?}"
        );

        // 拒绝时目标内容与指针都不得改变
        assert!(
            target_data.join("kedai.db").is_file() || target_data.join("imports").is_dir(),
            "拒绝时不得删除目标已有内容（{label}）"
        );
        assert!(
            data_location::read_pointer_from(&pointer_dir.join("p.json")).is_none(),
            "拒绝时不得写指针（{label}）"
        );
    }
}

#[test]
fn sqlite_probe_detects_usable_directory_and_rejects_blocked_path() {
    let dir = TempDataDir::new("dl-sqlite-probe");
    let data = dir.path().join("data");
    probe_sqlite_support(&data).expect("临时目录应可承载 SQLite");
    assert!(!data.join("kedai.db").exists(), "探针文件必须清理");

    // 真实库路径被一个目录占住 → SQLite 无法建库
    let blocked = dir.path().join("blocked");
    std::fs::create_dir_all(blocked.join("kedai.db")).unwrap();
    assert!(
        probe_sqlite_support(&blocked).is_err(),
        "不可建库的目录必须报错"
    );
}

#[test]
fn sqlite_probe_keeps_existing_database_untouched() {
    let dir = TempDataDir::new("dl-sqlite-existing");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    Connection::open(data.join("kedai.db"))
        .unwrap()
        .execute_batch("CREATE TABLE keep(id INTEGER); INSERT INTO keep VALUES (7);")
        .unwrap();

    probe_sqlite_support(&data).expect("已有库应可读");
    let n: i64 = Connection::open(data.join("kedai.db"))
        .unwrap()
        .query_row("SELECT id FROM keep", [], |row| row.get(0))
        .unwrap();
    assert_eq!(n, 7, "探针不得改动已有库");
}
