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
        let inserted = Self::blocking(|| {
            let conn = self.db.write();
            conn.execute(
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
            )
        });
        if let Err(e) = inserted {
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
        let deleted = Self::blocking(|| {
            let conn = self.db.write();
            conn.execute(
                "DELETE FROM task_attachments WHERE id = ?1 AND task_id = ?2",
                params![attachment_id, task.id],
            )
        })
        .map_err(|e| format!("附件记录删除失败: {e}"))?;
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
#[path = "attachments_tests.rs"]
mod tests;
