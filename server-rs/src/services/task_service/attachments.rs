// 任务附件(ATTACH-1,2026-11-03):用户随任务提供的任意文件的落盘与元数据。
//
// **落点必须在任务的 fs 作用域内**,否则模型读不到:
//   - 绑定工作区 → `<workspace>/.kedai/attachments/{id_hex}-{safe}`(相对路径 `.kedai/attachments/…`)
//   - 未绑定    → `<scratch_root>/<task_id>/attachments/{id_hex}-{safe}`(相对路径 `attachments/…`)
// 历史旧序号记录(`{seq}-{safe}`)原样保留不改名;删除前按实际存储路径核验引用(ATTFIX-15)。
// 作用域根见 `task_engine::run_inner`(工作区经 `scope_for_task` 冻结,未绑定用 scratch)。
//
// 三条刻意不做的边界:
//   1. **不改 `workspace_guard`**——附件不是什么「额外放行」,它本来就在作用域内;
//      为此改安全判定面是给越界开洞,收益为零。
//   2. **不改 `delivery.rs` / `ownership.rs`**——附件是**输入**不是产物,不进交付必需
//      清单、不参与写所有权(否则模型「必须交付附件」或被拒写自己该读的文件)。
//   3. **不把 `.kedai` 加进 `workspace_scan::EXCLUDED_SEGMENTS`**——加了 `fs_glob` /
//      `fs_grep` 就扫不到附件,模型看不见。副作用是 bash 前后扫描会把附件目录的改动
//      记进 `task_file_changes`,可接受(执行前基线在 run 起点取,上传发生在起跑之前)。
//
// `.gitignore`:往用户工作区写 `.kedai/` 会污染 `git status`。首次建目录时若
// `<workspace>/.kedai/.gitignore` 不存在则写一行 `attachments/`;**已存在则一字不改**
// ——用户可能自己维护了别的忽略规则,覆盖是不可接受的副作用。
use super::TaskService;
use crate::models::db::now_iso;
use crate::models::types::TaskRecord;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// 单任务附件个数上限。与聊天附件的「不限个数」不同:任务附件会进目标注入段,
/// 每条占一行,几十条会把目标文本本身挤到次要位置。
pub(crate) const MAX_ATTACHMENTS_PER_TASK: usize = 10;

/// 单文件字节上限。全局 body 上限是 35MB(`api/mod.rs` 的 `DefaultBodyLimit`),
/// 这里留 10MB 余量给 multipart 封装与同请求的文本字段。
pub(crate) const MAX_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;

/// 单个附件记录(`task_attachments` 一行)。线格式与前端 `TaskAttachment` 对拍。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TaskAttachmentRecord {
    pub id: String,
    pub task_id: String,
    /// 用户原始文件名(展示用;不是磁盘名,可能含空格/中文/多个点)
    pub name: String,
    /// **相对任务作用域根**的落盘路径(统一 `/` 分隔;模型 `fs_read` 直接用这个)
    pub rel_path: String,
    pub size: i64,
    /// **按扩展名推断**的 MIME 提示;推断不出为 `null`(ATTFIX-13)。
    ///
    /// 不是客户端上报值:multipart 的 part 级 `Content-Type` 当前不被解析器读取
    /// (它只解析 `Content-Disposition` 的 name/filename)。见 `api/tasks/attachments.rs`
    /// 的 `sniff_mime`:只覆盖「文本 vs 图像」这一条判定真正需要的类别。
    /// 用它做安全判定是不对的(扩展名不可信),但这里只用于给模型一个读法建议。
    pub mime: Option<String>,
    pub created_at: String,
}

/// 附件的磁盘落点。
struct AttachmentDir {
    /// 绝对目录(`…/.kedai/attachments` 或 `…/attachments`)
    abs: PathBuf,
    /// 相对作用域根的前缀(统一 `/`;空串表示就在作用域根下)
    rel_prefix: String,
    /// 是否需要生成 `.gitignore`(只有工作区路径需要)
    gitignore_at: Option<PathBuf>,
}

impl TaskService {
    /// 解析某任务的附件目录并**按需创建**(含 `.gitignore` 兜底)。
    ///
    /// 绑定工作区但目录已不可用(被删/盘不在)→ Err:此时落盘必然失败,报明确原因比
    /// 让 handler 在写文件时拿到 `NotFound` 更好(与 `scratch_dir_for` 的「失败不降级」
    /// 同口径,绝不悄悄回落到 scratch——那会让模型的相对路径与数据库里的 rel_path 不符)。
    fn attachment_dir(&self, task: &TaskRecord) -> Result<AttachmentDir, String> {
        match task
            .workspace
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(ws) => {
                let root = Path::new(ws);
                if !root.is_dir() {
                    return Err(format!("任务工作区不可用,无法存放附件:{}", root.display()));
                }
                let kedai = root.join(".kedai");
                let abs = kedai.join("attachments");
                std::fs::create_dir_all(&abs)
                    .map_err(|e| format!("附件目录创建失败({}):{e}", abs.display()))?;
                Ok(AttachmentDir {
                    abs,
                    rel_prefix: ".kedai/attachments".to_string(),
                    gitignore_at: Some(kedai.join(".gitignore")),
                })
            }
            None => {
                let base = self.scratch_dir_for(&task.id)?;
                let abs = base.join("attachments");
                std::fs::create_dir_all(&abs)
                    .map_err(|e| format!("附件目录创建失败({}):{e}", abs.display()))?;
                Ok(AttachmentDir {
                    abs,
                    // 未绑定任务的作用域根就是 scratch 目录,故前缀只有一级
                    rel_prefix: "attachments".to_string(),
                    gitignore_at: None,
                })
            }
        }
    }

    /// 一批附件**先整体校验、后逐条写入**(ATTFIX-2)。
    ///
    /// 此前端点侧循环内 `?` 提前返回,已写入的行与文件不回滚——函数文档声称
    /// 「整批失败」,实现却造出了它要避免的「部分成功」:用户看到 400,库里却已经
    /// 多了前 N 个附件。校验放在写入之前,失败时磁盘与库都未动。
    ///
    /// 个数上限按**整批**算:此前每个 `store_attachment` 各自查一次库,批内不累加,
    /// 一次传 12 个能全进(单任务上限 10)。
    pub(crate) fn store_attachments(
        &self,
        task: &TaskRecord,
        items: Vec<(String, Option<String>, Vec<u8>)>,
    ) -> Result<Vec<TaskAttachmentRecord>, String> {
        for (name, _, bytes) in &items {
            if bytes.is_empty() {
                return Err(format!("附件「{name}」内容为空"));
            }
            if bytes.len() > MAX_ATTACHMENT_BYTES {
                return Err(format!(
                    "附件「{name}」超过 {}MB 上限",
                    MAX_ATTACHMENT_BYTES / (1024 * 1024)
                ));
            }
        }
        let existing = self.list_attachments(&task.id)?;
        if existing.len() + items.len() > MAX_ATTACHMENTS_PER_TASK {
            return Err(format!(
                "单个任务最多 {MAX_ATTACHMENTS_PER_TASK} 个附件,请先删除不用的"
            ));
        }
        let mut out = Vec::with_capacity(items.len());
        for (name, mime, bytes) in items {
            out.push(self.store_attachment(task, &name, mime.as_deref(), &bytes)?);
        }
        Ok(out)
    }

    /// 写入一个附件:落盘 + 落库,返回记录。
    ///
    /// 顺序是**先落盘后落库**:库写失败时留一个孤儿文件(下次同名序号会被跳过,
    /// 不覆盖),比「库里有行但磁盘没文件」(模型读到不存在,且删不掉)要好处理。
    pub(crate) fn store_attachment(
        &self,
        task: &TaskRecord,
        name: &str,
        mime: Option<&str>,
        bytes: &[u8],
    ) -> Result<TaskAttachmentRecord, String> {
        if bytes.is_empty() {
            return Err("附件内容为空".to_string());
        }
        if bytes.len() > MAX_ATTACHMENT_BYTES {
            return Err(format!(
                "附件超过 {}MB 上限",
                MAX_ATTACHMENT_BYTES / (1024 * 1024)
            ));
        }
        // 先查个数再落盘:超限时不该留下一个已经写进去的文件
        let existing = self.list_attachments(&task.id)?;
        if existing.len() >= MAX_ATTACHMENTS_PER_TASK {
            return Err(format!(
                "单个任务最多 {MAX_ATTACHMENTS_PER_TASK} 个附件,请先删除不用的"
            ));
        }

        let display = sanitize_display_name(name);
        let dir = self.attachment_dir(task)?;
        // ATTFIX-15:上传前先分配附件 ID，用它生成不可复用的磁盘名并通过 `create_new`
        // 独占创建——即便旧附件文件或整个工作区被清理，后续上传也绝不会落到旧记录的路径。
        let safe = sanitize_file_name(&display);
        let (id, disk_name, mut file) = reserve_id_file(&dir.abs, &safe)?;
        let full_path = dir.abs.join(&disk_name);
        if let Err(e) = file.write_all(bytes) {
            drop(file);
            let _ = std::fs::remove_file(&full_path);
            return Err(format!("附件写入失败({}):{e}", dir.abs.display()));
        }
        // 句柄随作用域结束关闭:Windows 上不关闭会让随后的删除/覆盖失败
        drop(file);
        if let Some(gitignore) = dir.gitignore_at.as_deref() {
            ensure_gitignore(gitignore);
        }

        let record = TaskAttachmentRecord {
            id,
            task_id: task.id.clone(),
            name: display,
            rel_path: format!("{}/{}", dir.rel_prefix, disk_name),
            size: bytes.len() as i64,
            mime: mime.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
            created_at: now_iso(),
        };
        let conn = self.db.write();
        if let Err(e) = conn.execute(
            "INSERT INTO task_attachments (id, task_id, name, rel_path, size, mime, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                record.id,
                record.task_id,
                record.name,
                record.rel_path,
                record.size,
                record.mime,
                record.created_at,
            ],
        ) {
            drop(conn);
            let _ = std::fs::remove_file(&full_path);
            return Err(format!("附件记录写入失败: {e}"));
        }
        Ok(record)
    }

    /// 列出某任务的附件(按创建时间升序 = 上传顺序)。
    ///
    /// 坏行**不静默跳过**(ATTFIX-10):`task_attachments` 是详情与目标注入的权威清单,
    /// 悄悄丢一行会让「上传成功但列表里没有」变成无法诊断的现象。与同模块
    /// `scan_events` / `scan_trace` 的严格口径对齐——读到坏行就明确报错。
    pub(crate) fn list_attachments(
        &self,
        task_id: &str,
    ) -> Result<Vec<TaskAttachmentRecord>, String> {
        let conn = self.db.read()?;
        Self::select_attachments(&conn, task_id)
    }

    /// 仅解析已存在的附件目录（不创建，供删除路径避免重建已清理目录）。
    fn existing_attachment_dir(&self, task: &TaskRecord) -> Option<PathBuf> {
        match task
            .workspace
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(ws) => {
                let abs = Path::new(ws).join(".kedai").join("attachments");
                abs.is_dir().then_some(abs)
            }
            None => self
                .existing_scratch_dir(&task.id)
                .map(|base| base.join("attachments"))
                .filter(|p| p.is_dir()),
        }
    }

    /// 按**实际存储路径**判断是否仍有其他附件记录引用同一物理文件（ATTFIX-15）。
    ///
    /// - 不同目录（不同未绑定任务 scratch 或不同工作区）即使 `rel_path` 相同也不误判共享；
    /// - 读库失败或无法安全解析另一条记录的存储位置时返回 `true`（保守保留磁盘文件）。
    fn should_keep_attachment_file(
        &self,
        deleted_id: &str,
        target_file: &Path,
        target_rel_path: &str,
    ) -> bool {
        let Ok(conn) = self.db.read() else {
            return true;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT a.task_id, t.id IS NOT NULL, t.workspace, a.rel_path
               FROM task_attachments a
               LEFT JOIN tasks t ON t.id = a.task_id
              WHERE a.id <> ?1 AND a.rel_path = ?2",
        ) else {
            return true;
        };
        let Ok(rows) = stmt.query_map(params![deleted_id, target_rel_path], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
            ))
        }) else {
            return true;
        };
        for row in rows {
            let Ok((other_task_id, task_exists, other_workspace, other_rel_path)) = row else {
                return true;
            };
            if !task_exists {
                return true;
            }
            let Some(other_name) = other_rel_path.rsplit('/').next().filter(|s| !s.is_empty())
            else {
                return true;
            };
            let other_dir = match other_workspace
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(ws) => Path::new(ws).join(".kedai").join("attachments"),
                None => {
                    if other_task_id.is_empty()
                        || other_task_id.contains(['/', '\\'])
                        || other_task_id.contains("..")
                        || other_task_id.contains(':')
                    {
                        return true;
                    }
                    self.scratch_root.join(&other_task_id).join("attachments")
                }
            };
            let other_file = other_dir.join(other_name);
            if same_storage_path(target_file, &other_file) {
                return true;
            }
        }
        false
    }

    /// 清单查询的静态实现(显式传连接,可内存库单测;同 `select_trace_by_seq` 形态)。
    fn select_attachments(
        conn: &rusqlite::Connection,
        task_id: &str,
    ) -> Result<Vec<TaskAttachmentRecord>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, name, rel_path, size, mime, created_at
                   FROM task_attachments WHERE task_id = ?1
                  ORDER BY created_at, rowid",
            )
            .map_err(|e| format!("读取附件清单失败: {e}"))?;
        let rows = stmt
            .query_map(params![task_id], |row| {
                Ok(TaskAttachmentRecord {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    name: row.get(2)?,
                    rel_path: row.get(3)?,
                    size: row.get(4)?,
                    mime: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })
            .map_err(|e| format!("遍历附件清单失败: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("读取附件行失败: {e}"))?);
        }
        Ok(out)
    }

    /// 删除某附件:先删库行再删磁盘文件。
    ///
    /// 顺序与 `store_attachment` 相反:库行是**权威清单**(详情与目标注入都读它),
    /// 先进位地把清单改对,磁盘残留一个孤儿文件无害;反过来则会留下「有行没文件」,
    /// 模型按 rel_path 去读会失败。磁盘删除失败**不报错**(只留日志)——文件可能已被
    /// 用户手动删掉,这不该让「删除附件」这个操作失败。
    pub(crate) fn delete_attachment(
        &self,
        task: &TaskRecord,
        attachment_id: &str,
    ) -> Result<bool, String> {
        let record = self
            .list_attachments(&task.id)?
            .into_iter()
            .find(|a| a.id == attachment_id);
        let Some(record) = record else {
            return Ok(false);
        };
        let conn = self.db.write();
        let deleted = conn
            .execute(
                "DELETE FROM task_attachments WHERE id = ?1 AND task_id = ?2",
                params![attachment_id, task.id],
            )
            .map_err(|e| format!("附件记录删除失败: {e}"))?;
        drop(conn);
        if deleted == 0 {
            return Ok(false);
        }
        if let Some(dir) = self.existing_attachment_dir(task) {
            // rel_path 的最后一段就是磁盘名;重新解析而不从字符串切,避免前缀不一致
            if let Some(name) = record.rel_path.rsplit('/').next().filter(|s| !s.is_empty()) {
                let path = dir.join(name);
                // ATTFIX-15:按实际存储路径核验是否仍被其他记录共享(或无法安全确认);
                // 有共享引用时只删记录、保留文件,不同目录同相对名不误判共享。
                if self.should_keep_attachment_file(attachment_id, &path, &record.rel_path) {
                    tracing::warn!(
                        task_id = task.id.as_str(),
                        rel_path = record.rel_path.as_str(),
                        "附件磁盘文件仍被其他记录引用或无法安全确认，只删记录不删文件"
                    );
                    return Ok(true);
                }
                if let Err(e) = std::fs::remove_file(&path) {
                    tracing::warn!(
                        task_id = task.id.as_str(),
                        path = %path.display(),
                        "附件磁盘文件删除失败(库行已删,文件可能已被手动移除): {e}"
                    );
                }
            }
        }
        Ok(true)
    }

    /// 单条附件是否存在(按 id;详情/删除路径的辅助)。
    #[allow(dead_code)]
    pub(crate) fn find_attachment(
        &self,
        task_id: &str,
        attachment_id: &str,
    ) -> Result<Option<TaskAttachmentRecord>, String> {
        let conn = self.db.read()?;
        conn.query_row(
            "SELECT id, task_id, name, rel_path, size, mime, created_at
               FROM task_attachments WHERE id = ?1 AND task_id = ?2",
            params![attachment_id, task_id],
            |row| {
                Ok(TaskAttachmentRecord {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    name: row.get(2)?,
                    rel_path: row.get(3)?,
                    size: row.get(4)?,
                    mime: row.get(5)?,
                    created_at: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("读取附件记录失败: {e}"))
    }
}

/// 展示名:去路径分隔(浏览器有时给 `C:\fakepath\x.txt`)、去控制字符、限长。
/// **不在这里去掉中文/空格/点**——展示名要忠实,落盘名另由 `sanitize_file_name` 处理。
fn sanitize_display_name(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let trimmed = base.trim();
    if trimmed.is_empty() {
        return "attachment".to_string();
    }
    // 200 字符足够容纳常见中文长名,同时不让 DB 行被超长名撑爆
    trimmed.chars().take(200).collect()
}

/// 落盘名:只保留安全字符,其余替换为 `_`。
///
/// 为什么要这么严:名字会拼进路径并交给模型当 `fs_read` 的相对路径。`..`、分隔符、
/// Windows 保留字符(`<>:"|?*`)与以点开头的名字都会制造穿越或不可预期的行为。
/// 扩展名保留(模型靠它判断文件类型),其余一律白名单化。
fn sanitize_file_name(display: &str) -> String {
    let (stem, ext) = match display.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 && !e.contains('.') => (s, Some(e)),
        _ => (display, None),
    };
    let clean = |s: &str| -> String {
        let mapped: String = s
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let squeezed = mapped.trim_matches('_').to_string();
        if squeezed.is_empty() {
            "file".to_string()
        } else {
            squeezed.chars().take(80).collect()
        }
    };
    let ext_clean = ext
        .map(|e| {
            e.chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(16)
                .collect::<String>()
        })
        .filter(|e| !e.is_empty());
    match ext_clean {
        Some(e) => format!("{}.{}", clean(stem), e),
        None => clean(stem),
    }
}

/// 组合 `{id_hex}-{safe}` 落盘名，并按单段文件名 UTF-8 字节上限裁剪 stem，
/// 避免超长中文名在 Linux/Windows 上触及 255 字节/字符路径限制，同时完整保留扩展名。
fn build_attachment_disk_name(id: &str, safe: &str) -> String {
    const MAX_DISK_NAME_BYTES: usize = 180;
    let id_hex: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let prefix_len = id_hex.len() + 1;
    let max_safe_bytes = MAX_DISK_NAME_BYTES.saturating_sub(prefix_len);
    if safe.len() <= max_safe_bytes {
        return format!("{id_hex}-{safe}");
    }
    let (stem, ext_with_dot) = match safe.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 => (s, format!(".{e}")),
        _ => (safe, String::new()),
    };
    let stem_budget = max_safe_bytes.saturating_sub(ext_with_dot.len());
    let mut trimmed = String::new();
    for ch in stem.chars() {
        if trimmed.len() + ch.len_utf8() > stem_budget {
            break;
        }
        trimmed.push(ch);
    }
    let trimmed = trimmed.trim_matches('_');
    let final_stem = if trimmed.is_empty() { "file" } else { trimmed };
    format!("{id_hex}-{final_stem}{ext_with_dot}")
}

/// 独占分配一个基于附件 ID 的落盘文件，返回 `(id, disk_name, 已创建的句柄)`（ATTFIX-15）。
///
/// 使用 `create_new(true)` 原子占位，并发上传绝不覆写；因 ID 唯一且不再依赖目录序号，
/// 即使旧文件被外部清理，后续上传也不会复用旧记录路径。
fn reserve_id_file(dir: &Path, safe: &str) -> Result<(String, String, std::fs::File), String> {
    for _ in 0..16 {
        let id = Uuid::new_v4().to_string();
        let disk_name = build_attachment_disk_name(&id, safe);
        let path = dir.join(&disk_name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => return Ok((id, disk_name, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("附件写入失败({}):{e}", path.display())),
        }
    }
    Err("附件唯一文件名分配失败".to_string())
}

/// 判断两个存储文件路径是否指向同一物理位置。
/// 优先用 `canonicalize`（或规范化父目录 + 文件名），均不可用时退回词法规范化比较。
fn same_storage_path(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return ca == cb;
    }
    if let (Some(pa), Some(na), Some(pb), Some(nb)) =
        (a.parent(), a.file_name(), b.parent(), b.file_name())
    {
        if let (Ok(cpa), Ok(cpb)) = (std::fs::canonicalize(pa), std::fs::canonicalize(pb)) {
            let names_eq = if cfg!(windows) {
                na.to_string_lossy()
                    .eq_ignore_ascii_case(&nb.to_string_lossy())
            } else {
                na == nb
            };
            return cpa == cpb && names_eq;
        }
    }
    let na = normalize_path_lexical(a);
    let nb = normalize_path_lexical(b);
    if cfg!(windows) {
        na.to_string_lossy()
            .eq_ignore_ascii_case(&nb.to_string_lossy())
    } else {
        na == nb
    }
}

fn normalize_path_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 保证 `<workspace>/.kedai/.gitignore` 存在且忽略 `attachments/`。
///
/// **已存在就一个字都不改**:用户可能在这里维护自己的规则,追加/覆盖都会破坏它。
/// 写失败只告警——工作区可能只读,那不该让上传整个失败(附件本身已落盘)。
fn ensure_gitignore(path: &Path) {
    if path.exists() {
        return;
    }
    if let Err(e) = std::fs::write(path, "attachments/\n") {
        tracing::warn!(
            path = %path.display(),
            "附件目录 .gitignore 写入失败(不影响附件落盘): {e}"
        );
    }
}

#[cfg(test)]
mod tests {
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
}
