//! 数据位置(盘符选择)的编排层:状态汇总、目录创建、旧数据迁移与指针写入。
//!
//! 迁移是**复制**语义:旧目录永不删除,失败不写指针。数据库用 SQLite Online Backup
//! 生成一致性快照(与 `migration::snapshot_database` 同源),其余文件尽力复制;
//! 有运行中任务时拒绝迁移(409),避免搬走正在写的目录。
use crate::config::{self, AppConfig};
use crate::data_location::{
    self, DataLocationPointer, DATA_DIR_NAME, IMPORTS_DIR_NAME, MIGRATED_MARKER, OUTPUTS_DIR_NAME,
    TASK_RECORDS_DIR_NAME,
};
use crate::migration::snapshot_database;
use crate::models::data_activity::DataActivity;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 状态接口返回的盘符项(只列存在的盘;可写性在 POST 时由实际创建验证)。
#[derive(Debug, Clone, Serialize)]
pub struct DriveInfo {
    pub letter: String,
}

/// `GET /api/data-location` 的响应体。
#[derive(Debug, Clone, Serialize)]
pub struct DataLocationStatus {
    /// 是否由本功能管理(显式 KEDAI_DATA_ROOT / DATA_DIR 时为 false)。
    pub managed: bool,
    /// 是否需要用户选择(无指针,或指针根不可用)。
    pub pending: bool,
    pub root: Option<String>,
    pub data_dir: String,
    pub images_dir: String,
    pub task_records_dir: String,
    pub imports_dir: String,
    pub default_drive: Option<String>,
    pub drives: Vec<DriveInfo>,
    /// 当前数据目录是否已有用户数据(老用户升级判定)。
    pub legacy_data: bool,
    pub pointer: Option<String>,
    pub error: Option<String>,
    /// 运行平台:`android` 走路径模式(无盘符),`desktop` 走盘符模式。
    pub platform: String,
    /// 平台建议的数据根:Android = `/storage/emulated/0/Download/Kedai-Data`;桌面为 null。
    pub suggested_root: Option<String>,
    /// Android 专用:建议根当前不可写(通常缺少「所有文件访问」权限)。
    /// 桌面恒为 false。前端据此展示授权入口,而不是只给一个报错的按钮。
    pub needs_permission: bool,
}

/// `POST /api/data-location` 的结果。
#[derive(Debug, Clone, Serialize)]
pub struct ApplyOutcome {
    pub root: String,
    pub migrated: bool,
    pub restart_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataLocationError {
    /// 盘符非法 / 盘不存在 / 目标已有用户数据(400)
    BadRequest(String),
    /// 有任务在跑(409)
    Busy(String),
    /// IO / 数据库失败(500)
    Internal(String),
}

impl DataLocationError {
    pub fn message(&self) -> &str {
        match self {
            Self::BadRequest(m) | Self::Busy(m) | Self::Internal(m) => m,
        }
    }
}

pub struct DataLocationService {
    config: AppConfig,
    activity: Arc<DataActivity>,
    /// 指针落点;生产为 `%APPDATA%\com.kedai.app\data-location.json`,测试可注入。
    pointer_path: Option<PathBuf>,
}

impl DataLocationService {
    pub fn new(config: AppConfig, activity: Arc<DataActivity>) -> Self {
        let pointer_path = data_location::pointer_path();
        Self {
            config,
            activity,
            pointer_path,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_pointer_path(
        config: AppConfig,
        pointer_path: PathBuf,
        activity: Arc<DataActivity>,
    ) -> Self {
        Self {
            config,
            activity,
            pointer_path: Some(pointer_path),
        }
    }

    pub fn status(&self) -> DataLocationStatus {
        // 维护态只读状态；Android 的权限探针需要写临时文件，必须持有活动租约。
        let probe_lease = self.activity.enter().ok();
        let drives = data_location::available_drives()
            .into_iter()
            .map(|letter| DriveInfo {
                letter: letter.to_string(),
            })
            .collect();
        let suggested_root = data_location::suggested_root();
        // 可写/可读探测只在 Android 且尚未选定根时做:已选定且可用的根不需要权限提示,
        // 而每次打开设置都建目录/写探针也没有必要。
        // 除可写外还要验已有 kedai.db 能否打开:旧 UID/其它安装留下的公共库在未授权
        // 「所有文件访问」时不可读,只测「能新建文件」会给出假的 needs_permission=false。
        let needs_permission = probe_lease.is_some()
            && suggested_root.as_ref().is_some_and(|root| {
                self.config.data_root.is_none()
                    && (!data_location::probe_writable(root)
                        || probe_sqlite_support(&root.join(DATA_DIR_NAME)).is_err())
            });
        DataLocationStatus {
            managed: self.config.data_location_managed,
            pending: self.config.data_location_pending,
            root: self
                .config
                .data_root
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            data_dir: self.config.data_dir.to_string_lossy().into_owned(),
            images_dir: self.config.images_dir.to_string_lossy().into_owned(),
            task_records_dir: self.config.task_scratch_dir.to_string_lossy().into_owned(),
            imports_dir: self.config.imports_dir.to_string_lossy().into_owned(),
            default_drive: data_location::default_drive().map(|c| c.to_string()),
            drives,
            legacy_data: config::dir_has_user_data(&self.config.data_dir),
            pointer: self
                .pointer_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            error: self.config.data_location_error.clone(),
            platform: data_location::platform().to_string(),
            suggested_root: suggested_root.map(|p| p.to_string_lossy().into_owned()),
            needs_permission,
        }
    }

    /// 校验盘符 → 建目录 → 迁移 → 写指针。同步阻塞 IO,调用方放 spawn_blocking。
    pub fn apply(&self, drive: &str) -> Result<ApplyOutcome, DataLocationError> {
        let letter = data_location::normalize_drive(drive).ok_or_else(|| {
            DataLocationError::BadRequest(format!("盘符无效:{drive}(只接受单个字母)"))
        })?;
        let root = data_location::root_for_drive(letter).ok_or_else(|| {
            DataLocationError::BadRequest(format!("{letter} 盘不存在或不可访问,请选择其它盘"))
        })?;
        self.apply_to_root(&root)
    }

    /// Android 路径模式:直接选择绝对路径根(默认 `/storage/emulated/0/Download/Kedai-Data`)。
    ///
    /// 与 `apply(盘符)` 共用同一套目录创建/迁移/冲突判定;额外只做路径形态校验
    /// (绝对、末段 `Kedai-Data`、父目录存在),避免手滑路径在磁盘深处建出数据根。
    pub fn apply_root_path(&self, input: &str) -> Result<ApplyOutcome, DataLocationError> {
        let root =
            data_location::normalize_custom_root(input).map_err(DataLocationError::BadRequest)?;
        self.apply_to_root(&root)
    }

    /// 迁移到指定根(测试直接给临时目录;生产只经 `apply` 从盘符拼 `X:\Kedai-Data`)。
    fn apply_to_root(&self, root: &Path) -> Result<ApplyOutcome, DataLocationError> {
        let moving = self
            .activity
            .begin_move()
            .map_err(|e| DataLocationError::Busy(e.into()))?;
        let root_text = root.to_string_lossy().into_owned();

        // 幂等:已选择同一根,只确保目录齐全
        if self.config.data_root.as_deref() == Some(root) {
            data_location::ensure_root_layout(root).map_err(DataLocationError::Internal)?;
            moving.commit();
            return Ok(ApplyOutcome {
                root: root_text,
                migrated: false,
                restart_required: true,
            });
        }

        let target_data = root.join(DATA_DIR_NAME);
        // DATA-LOC-2:`config::dir_has_user_data` 只认「设置 / 非内置角色 / 会话」,
        // 只有已完成任务、附件记录或导入归档的目标会被误判成空壳并整盘覆盖。
        // 迁移是不可逆的破坏性操作,这里用更宽的专用判据:认不出是空壳就一律拒绝。
        if let Some(reason) =
            describe_target_root_user_data(root).map_err(DataLocationError::Internal)?
        {
            return Err(DataLocationError::BadRequest(format!(
                "{} 已存在 Kedai 用户数据({reason}),不能直接覆盖;请换一个盘,或先备份/清理该目录",
                root.display()
            )));
        }

        if self.config.data_dir != target_data
            && has_active_tasks(&self.config.data_dir).map_err(DataLocationError::Internal)?
        {
            return Err(DataLocationError::Busy(
                "还有任务在运行,请先停止任务后再更改数据位置".to_string(),
            ));
        }

        if target_data.join("kedai.db").is_file() {
            // 已确认是空壳且无在跑任务：删掉残留 WAL/SHM，避免与即将写入的快照拼接成坏库
            for suffix in ["kedai.db-wal", "kedai.db-shm"] {
                let _ = fs::remove_file(target_data.join(suffix));
            }
        }

        data_location::ensure_root_layout(root).map_err(DataLocationError::Internal)?;
        let source_data = self.config.data_dir.clone();
        let source_images = self.config.images_dir.clone();
        let source_scratch = self.config.task_scratch_dir.clone();
        let source_imports = self.config.imports_dir.clone();
        // DATA-LOC-3:旧布局的归档就住在 <data>/imports 里。通用复制必须排除它，
        // 否则归档会落到 data/imports（不是有效目录）且下面还会再搬一次。
        let legacy_imports_inside_data = same_path(&source_imports, &source_data.join("imports"));
        let legacy_images_inside_data = same_path(&source_images, &source_data.join("images"));
        let mut migrated = false;

        if source_data.is_dir() && source_data != target_data {
            copy_tree_with(
                &source_data,
                &target_data,
                legacy_images_inside_data,
                legacy_imports_inside_data,
            )
            .map_err(DataLocationError::Internal)?;
            let source_db = source_data.join("kedai.db");
            if source_db.is_file() {
                snapshot_database(&source_db, &target_data.join("kedai.db"))
                    .map_err(|e| DataLocationError::Internal(format!("数据库迁移失败: {e}")))?;
            }
            migrated = true;
        }

        // DATA-LOC-3:归档单独按 `imports_dir` 搬进新根的有效归档目录。
        // 归档名是用户原文件名，不适用数据库、日志与备份残留过滤，不跟随符号链接、不覆盖同名文件。
        let target_imports = root.join(IMPORTS_DIR_NAME);
        if source_imports.is_dir()
            && !is_symlink_path(&source_imports)
            && !same_path(&source_imports, &target_imports)
        {
            copy_tree_inner(&source_imports, &target_imports, false, false, true)
                .map_err(DataLocationError::Internal)?;
            migrated = true;
        }

        let target_images = root.join(OUTPUTS_DIR_NAME).join("images");
        if source_images.is_dir() && source_images != target_images {
            copy_tree(&source_images, &target_images, false)
                .map_err(DataLocationError::Internal)?;
            migrated = true;
        }

        let target_records = root.join(TASK_RECORDS_DIR_NAME);
        if source_scratch.is_dir() && source_scratch != target_records {
            copy_tree(&source_scratch, &target_records, false)
                .map_err(DataLocationError::Internal)?;
            migrated = true;
        }

        let mut pointer = DataLocationPointer::new(root.to_path_buf());
        pointer.chosen_at = chrono::Local::now().to_rfc3339();
        if source_data != target_data {
            pointer.migrated_from.push(source_data.clone());
        }
        self.write_pointer(&pointer)
            .map_err(DataLocationError::Internal)?;

        // 指针提交后才标记旧根；失败重试仍以原根为权威。
        if source_data.is_dir() && source_data != target_data {
            if let Err(error) = data_location::write_migrated_marker(&source_data, root) {
                tracing::warn!(%error, "数据位置已提交，旧目录迁移标记写入失败");
            }
        }

        moving.commit();

        Ok(ApplyOutcome {
            root: root_text,
            migrated,
            restart_required: true,
        })
    }

    fn write_pointer(&self, pointer: &DataLocationPointer) -> Result<(), String> {
        match &self.pointer_path {
            Some(path) => data_location::write_pointer_to(path, pointer),
            None => {
                data_location::write_pointer(pointer)?;
                Ok(())
            }
        }
    }
}

/// 递归复制;跳过数据库文件/WAL/SHM/日志/备份残留/迁移标记/符号链接。
/// `skip_images` 用于旧布局(data 内含 images):图像要搬到 outputs/images,不能留在 data。
fn copy_tree(source: &Path, target: &Path, skip_images: bool) -> Result<u64, String> {
    copy_tree_with(source, target, skip_images, false)
}

/// 同 `copy_tree`，旧布局的 imports 单独迁移到新根，不能留在 data。
fn copy_tree_with(
    source: &Path,
    target: &Path,
    skip_images: bool,
    skip_imports: bool,
) -> Result<u64, String> {
    copy_tree_inner(source, target, skip_images, skip_imports, false)
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

fn is_symlink_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// 归档文件独占复制：先打开源文件再以 `create_new` 创建目标，遇同名绝不覆盖；
/// 中途拷贝失败则清理本请求新建的残件。
fn copy_file_no_overwrite(from: &Path, to: &Path) -> Result<(), String> {
    let mut src =
        fs::File::open(from).map_err(|e| format!("读取源归档 {} 失败: {e}", from.display()))?;
    let mut dst = match fs::OpenOptions::new().write(true).create_new(true).open(to) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!("目标归档文件已存在,拒绝覆盖: {}", to.display()));
        }
        Err(e) => return Err(format!("创建目标归档 {} 失败: {e}", to.display())),
    };
    if let Err(e) = std::io::copy(&mut src, &mut dst) {
        drop(dst);
        let _ = fs::remove_file(to);
        return Err(format!(
            "复制 {} → {} 失败: {e}",
            from.display(),
            to.display()
        ));
    }
    Ok(())
}

fn copy_tree_inner(
    source: &Path,
    target: &Path,
    skip_images: bool,
    skip_imports: bool,
    archive_files: bool,
) -> Result<u64, String> {
    if !source.is_dir() || is_symlink_path(source) {
        return Ok(0);
    }
    fs::create_dir_all(target).map_err(|e| format!("创建目录 {} 失败: {e}", target.display()))?;
    let entries =
        fs::read_dir(source).map_err(|e| format!("读取目录 {} 失败: {e}", source.display()))?;
    let mut copied = 0u64;
    for entry in entries {
        let entry = entry.map_err(|e| format!("遍历目录 {} 失败: {e}", source.display()))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("读取路径类型 {} 失败: {e}", entry.path().display()))?;
        // 不跟随符号链接/junction:既防循环,也避免把链接指向的外部数据复制进来
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if (!archive_files
            && (name == "kedai.db"
                || name.ends_with("-wal")
                || name.ends_with("-shm")
                || name.ends_with(".log")
                || name.contains(".bak-")
                || name.starts_with(".verify")
                || name == MIGRATED_MARKER))
            || (skip_images && name == "images")
            || (skip_imports && name == "imports")
        {
            continue;
        }
        let from = entry.path();
        let to = target.join(&name);
        if file_type.is_dir() {
            copied += copy_tree_inner(&from, &to, false, false, archive_files)?;
        } else if archive_files {
            copy_file_no_overwrite(&from, &to)?;
            copied += 1;
        } else {
            fs::copy(&from, &to)
                .map_err(|e| format!("复制 {} → {} 失败: {e}", from.display(), to.display()))?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// 验证目录能承载 SQLite(建库 + WAL + 读写)。
///
/// Android 公共目录(默认 `/storage/emulated/0/Download/Kedai-Data/data`)位于 FUSE,
/// scoped storage 下隐藏探针可能成功、真实的 `kedai.db` 却建不出来(2026-11-06 实测:
/// 未授予「所有文件访问」时 `.kedai-sqlite-probe.db` 可写,`kedai.db` 返回
/// `unable to open database file`,随后启动失败)。因此这里直接使用服务端将要打开的
/// **真实库路径**:
/// - 不存在:建一个空库并执行 WAL/CREATE/DROP,然后删除(不污染真实数据);
/// - 已存在:只读打开并验证可读,不删除、不迁移;打不开/损坏则报错。
pub fn probe_sqlite_support(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let db = data_dir.join("kedai.db");
    if db.exists() {
        let conn =
            rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| format!("已有数据库无法打开: {e}"))?;
        conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |_| Ok(()))
            .map_err(|e| format!("已有数据库无法读取: {e}"))?;
        return Ok(());
    }
    let result = (|| -> Result<(), String> {
        let conn = rusqlite::Connection::open(&db)
            .map_err(|e| format!("SQLite 无法在目标目录建库: {e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE probe (id INTEGER PRIMARY KEY, value TEXT);
             INSERT INTO probe(value) VALUES ('ok');
             DROP TABLE probe;",
        )
        .map_err(|e| format!("SQLite 探针执行失败: {e}"))?;
        Ok(())
    })();
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{}", db.display(), suffix));
    }
    result
}

/// 目标盘里「认得出是用户数据」的判据集合（DATA-LOC-2）。
///
/// 返回 `Ok(Some(说明))` 表示**不能覆盖**（400）；`Ok(None)` 表示新目录或可确认的
/// 首启空壳；`Err(...)` 表示 IO/读库失败（500，同样绝不放行覆盖）。
///
/// 取舍是「白名单空壳，认不出就拒绝」：迁移会整盘覆盖且不可逆，误拒只让用户换个空盘，
/// 误放则丢失目标盘数据。
fn describe_target_root_user_data(root: &Path) -> Result<Option<String>, String> {
    if !root.exists() {
        return Ok(None);
    }
    if !root.is_dir() {
        return Ok(Some("目标路径已存在且不是目录".to_string()));
    }
    let entries =
        fs::read_dir(root).map_err(|e| format!("读取目标根目录 {} 失败: {e}", root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目标根目录项失败: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|e| format!("读取目标路径类型 {} 失败: {e}", path.display()))?;
        if file_type.is_symlink() {
            return Ok(Some(format!("目标根目录含符号链接: {name}")));
        }
        match name.as_str() {
            DATA_DIR_NAME => {
                if !file_type.is_dir() {
                    return Ok(Some("目标 data 路径不是目录".to_string()));
                }
            }
            IMPORTS_DIR_NAME => {
                if !file_type.is_dir() || dir_has_any_entry(&path)? {
                    return Ok(Some("导入归档目录非空".to_string()));
                }
            }
            TASK_RECORDS_DIR_NAME => {
                if !file_type.is_dir() || dir_has_any_entry(&path)? {
                    return Ok(Some("任务记录目录非空".to_string()));
                }
            }
            OUTPUTS_DIR_NAME => {
                if !file_type.is_dir() || outputs_dir_has_user_files(&path)? {
                    return Ok(Some("产物目录非空".to_string()));
                }
            }
            _ => return Ok(Some(format!("目标根目录含未识别条目: {name}"))),
        }
    }
    describe_target_user_data(&root.join(DATA_DIR_NAME))
}

/// `outputs/` 在空壳态下允许为空，或仅含一个空的 `images/` 子目录（首启 `ImageService` 创建）。
fn outputs_dir_has_user_files(dir: &Path) -> Result<bool, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let ft = entry
            .file_type()
            .map_err(|e| format!("读取路径类型 {} 失败: {e}", entry.path().display()))?;
        if name == "images" && ft.is_dir() && !ft.is_symlink() && !dir_has_any_entry(&entry.path())?
        {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}

fn describe_target_user_data(target_data: &Path) -> Result<Option<String>, String> {
    if !target_data.exists() {
        return Ok(None);
    }
    if !target_data.is_dir() {
        return Ok(Some("目标 data 路径不是目录".to_string()));
    }
    let db_path = target_data.join("kedai.db");
    let has_db = db_path.is_file();
    let entries = fs::read_dir(target_data)
        .map_err(|e| format!("读取目标数据目录 {} 失败: {e}", target_data.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目标数据目录项失败: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let ft = entry
            .file_type()
            .map_err(|e| format!("读取路径类型 {} 失败: {e}", path.display()))?;
        if ft.is_symlink() {
            return Ok(Some(format!("数据目录含符号链接: {name}")));
        }
        match name.as_str() {
            "settings.json" => return Ok(Some("已有设置文件".to_string())),
            "kedai.db" => {
                if !ft.is_file() {
                    return Ok(Some("kedai.db 不是常规文件".to_string()));
                }
            }
            "kedai.db-wal" | "kedai.db-shm" => {
                if !has_db || !ft.is_file() {
                    return Ok(Some(format!("数据目录含残留数据库文件: {name}")));
                }
            }
            "characters" => {
                if !ft.is_dir() || characters_dir_has_user_files(&path)? {
                    return Ok(Some("角色卡目录非空".to_string()));
                }
            }
            "agent_flows.json" => {
                if !ft.is_file() || !is_default_agent_flows_file(&path)? {
                    return Ok(Some("已有自定义流程配置".to_string()));
                }
            }
            "avatars" | "images" | "plugins" | "imports" | "outputs" | "task-records" => {
                if !ft.is_dir() || dir_has_any_entry(&path)? {
                    return Ok(Some(format!("{name} 目录非空")));
                }
            }
            _ => return Ok(Some(format!("数据目录含已有文件: {name}"))),
        }
    }
    if has_db {
        return describe_target_db_user_data(&db_path);
    }
    Ok(None)
}

/// `characters/` 在首启空壳态允许为空或仅含默认 `builtin-system.json`。
fn characters_dir_has_user_files(dir: &Path) -> Result<bool, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let ft = entry
            .file_type()
            .map_err(|e| format!("读取路径类型 {} 失败: {e}", entry.path().display()))?;
        if name == "builtin-system.json" && ft.is_file() && !ft.is_symlink() {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}

/// 首启 `AgentFlowService` 会在 `data/agent_flows.json` 落盘默认内置流程库；
/// 只有内容严格等于默认首启库时才视为空壳，任何自定义或修改过的流程配置都拒绝覆盖。
fn is_default_agent_flows_file(path: &Path) -> Result<bool, String> {
    use crate::services::agent_flow_service::{is_default_shell_library, AgentFlowLibrary};
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("读取目标流程配置 {} 失败: {e}", path.display()))?;
    let Ok(parsed) = serde_json::from_str::<AgentFlowLibrary>(&raw) else {
        return Ok(false);
    };
    Ok(is_default_shell_library(&parsed))
}

/// 检查目标 `kedai.db` 是否为可确认的首启空壳：
/// 仅允许已知 Kedai 表结构与默认初始行（`builtin-system`、零值 `global_usage`、`backfill_meta` 等）；
/// 未知表、更高版本 schema、非空业务表一律拒绝(400)，读库/损坏错误一律返回 `Err`(500)。
fn describe_target_db_user_data(db: &Path) -> Result<Option<String>, String> {
    crate::models::db::register_sqlite_vec();
    let conn =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("打开目标数据库检查用户数据失败: {e}"))?;
    let user_version: i32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| format!("读取目标数据库版本失败: {e}"))?;
    if user_version > crate::models::db::SCHEMA_VERSION {
        return Ok(Some(format!("目标数据库版本过新(v{user_version})")));
    }
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .map_err(|e| format!("读取目标数据库表结构失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("遍历目标数据库表结构失败: {e}"))?;
    let mut tables = Vec::new();
    for row in rows {
        tables.push(row.map_err(|e| format!("读取表名失败: {e}"))?);
    }
    if tables.is_empty() {
        return Ok(Some("目标数据库不是可识别的空壳".to_string()));
    }
    const SHELL_META_TABLES: &[&str] = &[
        "backfill_meta",
        "memory_vec_meta",
        "memory_entries_fts",
        "memory_entries_fts_data",
        "memory_entries_fts_idx",
        "memory_entries_fts_content",
        "memory_entries_fts_docsize",
        "memory_entries_fts_config",
    ];
    const KNOWN_USER_TABLES: &[&str] = &[
        "sessions",
        "messages",
        "agent_sessions",
        "tool_calls",
        "world_books",
        "skills",
        "agent_subtasks",
        "tasks",
        "task_subtasks",
        "task_usage",
        "task_llm_calls",
        "task_messages",
        "exec_audit",
        "session_vars",
        "session_assistant_vars",
        "scope_variables",
        "quick_replies",
        "user_scripts",
        "session_usage",
        "session_compactions",
        "llm_requests",
        "contract_changelog",
        "kaleido_state",
        "kaleido_changelog",
        "memory_entries",
        "undo_snapshots",
        "script_authorizations",
        "task_file_changes",
        "task_scan_marks",
        "task_events",
        "task_trace",
        "cu_audit",
        "task_attachments",
        "task_context_packs",
    ];
    for table in &tables {
        let name = table.as_str();
        if SHELL_META_TABLES.contains(&name)
            || name == "memory_vectors"
            || name.starts_with("memory_vectors_")
        {
            continue;
        }
        if name == "characters" {
            let has_custom: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM characters WHERE id <> 'builtin-system')",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| format!("检查目标库角色表失败: {e}"))?;
            if has_custom {
                return Ok(Some("已有非内置角色".to_string()));
            }
            continue;
        }
        if name == "global_usage" {
            let has_usage: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM global_usage WHERE total_prompt <> 0 OR total_completion <> 0 OR total_tokens <> 0)",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| format!("检查目标库用量表失败: {e}"))?;
            if has_usage {
                return Ok(Some("已有全局用量记录".to_string()));
            }
            continue;
        }
        if let Some(known) = KNOWN_USER_TABLES.iter().find(|&&t| t == name) {
            let has_rows: bool = conn
                .query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM {known})"),
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| format!("检查目标库表 {known} 失败: {e}"))?;
            if has_rows {
                return Ok(Some(format!("目标库表 {known} 已有数据")));
            }
            continue;
        }
        return Ok(Some(format!("目标数据库含未识别表({name})")));
    }
    Ok(None)
}

/// 目录是否含任意条目（不递归）；IO 失败上抛，不当成空目录放行。
fn dir_has_any_entry(dir: &Path) -> Result<bool, String> {
    let mut iter =
        fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败: {e}", dir.display()))?;
    match iter.next() {
        Some(Ok(_)) => Ok(true),
        Some(Err(e)) => Err(format!("读取目录 {} 项失败: {e}", dir.display())),
        None => Ok(false),
    }
}

/// 是否有非终态任务(pending/planning/running/planned)。
/// 表不存在/查询失败按「没有」处理:迁移不能被诊断查询反向阻断。
fn has_active_tasks(data_dir: &Path) -> Result<bool, String> {
    let db = data_dir.join("kedai.db");
    if !db.is_file() {
        return Ok(false);
    }
    let conn =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("打开数据库检查任务失败: {e}"))?;
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE status IN ('pending','planning','running','planned')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    Ok(count > 0)
}

#[cfg(test)]
#[path = "data_location_service_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "data_location_service_audit_tests.rs"]
mod audit_regressions;
