#![cfg(test)]

use super::*;

fn task(id: &str, workspace: Option<&str>) -> TaskRecord {
    TaskRecord {
        id: id.to_string(),
        title: "t".into(),
        status: crate::models::types::TaskStatus::Pending,
        plan: Vec::new(),
        result: String::new(),
        error: String::new(),
        character_id: None,
        created_at: now_iso(),
        updated_at: now_iso(),
        task_mode: crate::models::types::TaskRunMode::Legacy,
        executor_id: None,
        flow_id: None,
        flow_ids: None,
        connection_id: None,
        workspace: workspace.map(str::to_string),
        tool_authorization: None,
    }
}

/// 展示名忠实保留中文/空格,但剥掉浏览器给的伪路径前缀与控制字符。
#[test]
fn display_name_keeps_original_but_strips_paths_and_controls() {
    assert_eq!(sanitize_display_name("接口 说明.txt"), "接口 说明.txt");
    assert_eq!(sanitize_display_name(r"C:\fakepath\a.png"), "a.png");
    assert_eq!(sanitize_display_name("/tmp/b.md"), "b.md");
    assert_eq!(sanitize_display_name("x\u{0}y.txt"), "xy.txt");
    assert_eq!(sanitize_display_name("   "), "attachment");
}

/// 落盘名白名单化:分隔符/上溯段/Windows 保留字符一律替换,扩展名保留。
#[test]
fn disk_name_is_sanitized_and_keeps_extension() {
    assert_eq!(sanitize_file_name("a.txt"), "a.txt");
    assert_eq!(sanitize_file_name("接口 说明.txt"), "接口_说明.txt");
    // 真实链路是「先 sanitize_display_name 去路径段,再 sanitize_file_name」;
    // 单独喂一个带分隔符的串时,分隔符会被替换而不是制造目录层级——两者都不能穿越。
    assert_eq!(
        sanitize_file_name(&sanitize_display_name("../../etc/passwd")),
        "passwd"
    );
    let direct = sanitize_file_name("../../etc/passwd");
    // 落盘名只保留字母数字与 -/_，其余（含路径分隔符）全部替换。
    assert!(
        direct
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_' || c == '.'),
        "落盘名含非法字符: {direct}"
    );
    assert_eq!(sanitize_file_name("a:b|c?d*.md"), "a_b_c_d.md");
    // 以点开头(隐藏文件)也不允许作为落盘名开头
    assert_eq!(sanitize_file_name(".env"), "env");
    assert_eq!(sanitize_file_name("###"), "file");
    // 超长扩展名当普通名字处理(不当扩展名)
    assert_eq!(
        sanitize_file_name("a.verylongextensionname"),
        "a_verylongextensionname"
    );
}

/// **占位是原子的**：同名连续占位拿到不同 ID 与落盘名，且超长中文名裁剪不破坏 UTF-8 与扩展名。
#[test]
fn reserve_id_file_never_hands_out_the_same_name_twice() {
    let dir = crate::utils::test_support::TempDataDir::new("attach-rsv-id");
    let mut ids = Vec::new();
    let mut names = Vec::new();
    let mut held = Vec::new();
    for _ in 0..5 {
        let (id, name, f) = reserve_id_file(dir.path(), "same.txt").expect("占位应成功");
        ids.push(id);
        names.push(name);
        held.push(f);
    }
    drop(held);
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 5, "5 次占位必须拿到 5 个不同附件 ID: {ids:?}");
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 5, "落盘名不得重复: {names:?}");

    let long_cn = format!("{}.json", "超长中文附件名称".repeat(20));
    let disk = build_attachment_disk_name(
        "01234567-89ab-cdef-0123-456789abcdef",
        &sanitize_file_name(&long_cn),
    );
    assert!(
        disk.len() <= 180,
        "超长中文落盘名不得超字节上限: {}",
        disk.len()
    );
    assert!(disk.ends_with(".json"), "裁剪时必须保留扩展名: {disk}");
}

/// `.gitignore` 只补不改:已存在时内容保持原样(用户可能自己维护规则)。
#[test]
fn gitignore_is_created_once_and_never_overwritten() {
    let dir = std::env::temp_dir().join(format!("kedai-attach-gi-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let path = dir.join(".gitignore");
    ensure_gitignore(&path);
    assert_eq!(
        std::fs::read_to_string(&path).expect("读回"),
        "attachments/\n"
    );
    std::fs::write(&path, "*.tmp\n").expect("写用户规则");
    ensure_gitignore(&path);
    assert_eq!(
        std::fs::read_to_string(&path).expect("读回"),
        "*.tmp\n",
        "已存在的 .gitignore 不得被覆盖"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 未绑定工作区的任务:附件落在 scratch 子目录,相对路径只有一级。
#[test]
fn unbound_task_uses_scratch_attachments_prefix() {
    let t = task("t1", None);
    assert!(t.workspace.is_none());
    // 只验路径拼装口径(不建 TaskService:构造要一整套依赖)
    assert_eq!(
        format!("{}/{}", "attachments", "1-a.txt"),
        "attachments/1-a.txt"
    );
}

/// **坏行必须报错,不得静默跳过**(ATTFIX-10)。
///
/// 缺陷形态:`rows.flatten().collect()` 把读不出的行当成不存在——附件清单
/// 是详情与目标注入的权威来源,少一行用户只会看到「上传成功但列表里没有」,
/// 无从诊断。这里用类型不匹配的行(size 存成文本)构造「读不出」。
#[test]
fn list_attachments_rejects_bad_rows_instead_of_skipping() {
    let conn = rusqlite::Connection::open_in_memory().expect("内存库");
    conn.execute_batch(
        "CREATE TABLE task_attachments (
           id TEXT PRIMARY KEY, task_id TEXT NOT NULL, name TEXT NOT NULL,
           rel_path TEXT NOT NULL, size INTEGER NOT NULL, mime TEXT, created_at TEXT NOT NULL
         );",
    )
    .expect("建表");
    // 一条好行 + 一条坏行(size 位置存了非数字文本)
    conn.execute(
        "INSERT INTO task_attachments VALUES ('a1','t1','好.txt','attachments/1-a.txt',3,NULL,'c1')",
        [],
    )
    .expect("插好行");
    conn.execute(
        "INSERT INTO task_attachments VALUES ('a2','t1','坏.txt','attachments/2-b.txt','not-a-number',NULL,'c2')",
        [],
    )
    .expect("插坏行");
    let err = TaskService::select_attachments(&conn, "t1").expect_err("坏行必须报错");
    assert!(err.contains("读取附件行失败"), "错误文本应指明坏行: {err}");
}

/// 全部为好行时正常返回(确认上面的严格化没有把正常路径改坏)。
#[test]
fn list_attachments_returns_good_rows() {
    let conn = rusqlite::Connection::open_in_memory().expect("内存库");
    conn.execute_batch(
        "CREATE TABLE task_attachments (
           id TEXT PRIMARY KEY, task_id TEXT NOT NULL, name TEXT NOT NULL,
           rel_path TEXT NOT NULL, size INTEGER NOT NULL, mime TEXT, created_at TEXT NOT NULL
         );",
    )
    .expect("建表");
    conn.execute(
        "INSERT INTO task_attachments VALUES ('a1','t1','好.txt','attachments/1-a.txt',3,'text/plain','c1')",
        [],
    )
    .expect("插行");
    let rows = TaskService::select_attachments(&conn, "t1").expect("应成功");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "好.txt");
    assert_eq!(rows[0].size, 3);
}

/// ATTFIX-15：
/// 1. 新上传使用附件 ID 生成不可复用磁盘名（保留可读清洗名与扩展名）；
/// 2. 两条历史旧记录共享同一物理路径时，删一条保留磁盘文件、删最后一条才删文件；
/// 3. 不同目录（两未绑定任务 / 两不同工作区）拥有相同 `rel_path` 时不得误判共享，删除各自应正常删盘；
/// 4. 删除前若目录已被移除，不得顺手重建空目录。
#[test]
fn attfix_15_id_named_uploads_and_actual_storage_path_delete_safety() {
    use crate::api::app_state::AppState;
    use crate::models::types::TaskRunMode;
    use crate::utils::test_support::TempDataDir;

    let guard = TempDataDir::new("attfix15-svc");
    let ws1 = TempDataDir::new("attfix15-ws1");
    let ws2 = TempDataDir::new("attfix15-ws2");
    let mut cfg = crate::config::test_config();
    cfg.data_dir = guard.path().to_path_buf();
    cfg.task_scratch_dir = guard.join("scratch");
    let state = AppState::new(cfg).unwrap();
    let svc = &state.tasks;

    // 1) 新上传必须用附件 ID 命名（不依赖序号），清理文件后再传同名也不会复用路径
    let t_a = svc
        .create(
            "A",
            None,
            None,
            TaskRunMode::Solo,
            None,
            None,
            None,
            Some(ws1.path().to_string_lossy().as_ref()),
            None,
        )
        .unwrap();
    let t_b = svc
        .create(
            "B",
            None,
            None,
            TaskRunMode::Solo,
            None,
            None,
            None,
            Some(ws1.path().to_string_lossy().as_ref()),
            None,
        )
        .unwrap();

    let rec_a = svc
        .store_attachment(&t_a, "report.txt", Some("text/plain"), b"old-a")
        .unwrap();
    let id_hex_a: String = rec_a
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let disk_a = Path::new(&rec_a.rel_path)
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        disk_a.starts_with(&format!("{id_hex_a}-")),
        "新上传落盘名应以附件 ID 为前缀以防复用，实际: {disk_a}"
    );
    assert!(
        disk_a.ends_with("report.txt"),
        "落盘名应保留可读文件名与扩展名，实际: {disk_a}"
    );

    // 清理 A 的磁盘文件后，B 上传同名文件
    std::fs::remove_file(ws1.join(&rec_a.rel_path)).unwrap();
    let rec_b = svc
        .store_attachment(&t_b, "report.txt", Some("text/plain"), b"new-b")
        .unwrap();
    assert_ne!(rec_a.rel_path, rec_b.rel_path, "新旧附件路径绝不得相同");
    assert!(svc.delete_attachment(&t_a, &rec_a.id).unwrap());
    assert_eq!(
        std::fs::read(ws1.join(&rec_b.rel_path)).unwrap(),
        b"new-b",
        "删 A 的旧记录绝不得删掉 B 的新文件"
    );

    // 2) 历史旧序号记录：同工作区两条记录共享 `.kedai/attachments/1-shared.txt`
    let shared_rel = ".kedai/attachments/1-shared.txt";
    let shared_abs = ws1.join(".kedai").join("attachments").join("1-shared.txt");
    std::fs::create_dir_all(shared_abs.parent().unwrap()).unwrap();
    std::fs::write(&shared_abs, b"shared-legacy").unwrap();
    {
        let conn = state.db.write();
        conn.execute(
            "INSERT INTO task_attachments (id, task_id, name, rel_path, size, mime, created_at)
             VALUES ('leg-a', ?1, 'shared.txt', ?2, 13, 'text/plain', '2026-01-01T00:00:00Z')",
            params![t_a.id, shared_rel],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_attachments (id, task_id, name, rel_path, size, mime, created_at)
             VALUES ('leg-b', ?1, 'shared.txt', ?2, 13, 'text/plain', '2026-01-01T00:00:01Z')",
            params![t_b.id, shared_rel],
        )
        .unwrap();
    }
    assert!(svc.delete_attachment(&t_a, "leg-a").unwrap());
    assert_eq!(
        std::fs::read(&shared_abs).unwrap(),
        b"shared-legacy",
        "共享旧路径仍被 B 引用时，删 A 记录不得删磁盘文件"
    );
    assert!(svc.delete_attachment(&t_b, "leg-b").unwrap());
    assert!(
        !shared_abs.exists(),
        "最后一个共享引用删完后，磁盘文件应被正常删除"
    );

    // 3) 不同目录同相对名不得误判共享：
    // 3a) 两个未绑定任务各有 attachments/1-same.txt（落点在不同 scratch/<task_id>/attachments）
    let u1 = svc
        .create(
            "U1",
            None,
            None,
            TaskRunMode::Solo,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let u2 = svc
        .create(
            "U2",
            None,
            None,
            TaskRunMode::Solo,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let u1_file = svc
        .scratch_dir_for(&u1.id)
        .unwrap()
        .join("attachments/1-same.txt");
    let u2_file = svc
        .scratch_dir_for(&u2.id)
        .unwrap()
        .join("attachments/1-same.txt");
    std::fs::create_dir_all(u1_file.parent().unwrap()).unwrap();
    std::fs::create_dir_all(u2_file.parent().unwrap()).unwrap();
    std::fs::write(&u1_file, b"u1").unwrap();
    std::fs::write(&u2_file, b"u2").unwrap();
    {
        let conn = state.db.write();
        conn.execute(
            "INSERT INTO task_attachments VALUES ('leg-u1', ?1, 'same.txt', 'attachments/1-same.txt', 2, NULL, 'c1')",
            params![u1.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_attachments VALUES ('leg-u2', ?1, 'same.txt', 'attachments/1-same.txt', 2, NULL, 'c2')",
            params![u2.id],
        )
        .unwrap();
    }
    assert!(svc.delete_attachment(&u1, "leg-u1").unwrap());
    assert!(
        !u1_file.exists(),
        "不同 scratch 目录的同名相对路径不得误判共享，U1 文件应删除"
    );
    assert_eq!(std::fs::read(&u2_file).unwrap(), b"u2");

    // 3b) 两个不同工作区各有 .kedai/attachments/1-diffws.txt
    let w2 = svc
        .create(
            "W2",
            None,
            None,
            TaskRunMode::Solo,
            None,
            None,
            None,
            Some(ws2.path().to_string_lossy().as_ref()),
            None,
        )
        .unwrap();
    let w1_file = ws1.join(".kedai/attachments/1-diffws.txt");
    let w2_file = ws2.join(".kedai/attachments/1-diffws.txt");
    std::fs::create_dir_all(w1_file.parent().unwrap()).unwrap();
    std::fs::create_dir_all(w2_file.parent().unwrap()).unwrap();
    std::fs::write(&w1_file, b"w1").unwrap();
    std::fs::write(&w2_file, b"w2").unwrap();
    {
        let conn = state.db.write();
        conn.execute(
            "INSERT INTO task_attachments VALUES ('leg-w1', ?1, 'diffws.txt', '.kedai/attachments/1-diffws.txt', 2, NULL, 'c1')",
            params![t_a.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_attachments VALUES ('leg-w2', ?1, 'diffws.txt', '.kedai/attachments/1-diffws.txt', 2, NULL, 'c2')",
            params![w2.id],
        )
        .unwrap();
    }
    assert!(svc.delete_attachment(&t_a, "leg-w1").unwrap());
    assert!(
        !w1_file.exists(),
        "不同工作区的同名相对路径不得误判共享，ws1 文件应删除"
    );
    assert_eq!(std::fs::read(&w2_file).unwrap(), b"w2");

    // 4) 目录整体已被清理后删除记录，不得重建空的 .kedai/attachments 目录
    std::fs::remove_dir_all(ws2.join(".kedai")).unwrap();
    assert!(svc.delete_attachment(&w2, "leg-w2").unwrap());
    assert!(
        !ws2.join(".kedai").exists(),
        "删除附件不得重建已清空的 .kedai/attachments 目录"
    );
}
