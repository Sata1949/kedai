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
