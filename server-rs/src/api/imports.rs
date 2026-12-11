//! 综合导入文件归档:把用户加载的原始 bundle/预设文件落到 `<root>/imports/`。
//!
//! 为什么由前端在「解析并导入成功」后回调:现有综合导入是前端按段分发到各业务端点,
//! 后端没有「整包」入口;若在后端另建解析路径,会出现两套导入语义。本端点只负责
//! **留档**,不参与解析,失败也不影响导入本身(前端只记提示)。
//!
//! multipart 解析复用 `api/characters.rs` 的全仓唯一实现(与角色卡/世界书/插件上传同源)。
use crate::api::app_state::AppState;
use crate::api::characters::{parse_boundary, parse_multipart};
use crate::api::{internal, validation};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::sync::Arc;

/// 单个归档文件上限(与前端综合导入件的实际量级匹配;超过直接拒绝,避免塞满磁盘)
const MAX_IMPORT_ARCHIVE_BYTES: usize = 20 * 1024 * 1024;
/// 最终归档文件名 UTF-8 字节上限（低于 Linux ext4 255 字节与 Windows 255 UTF-16 限额）。
const MAX_ARCHIVE_FILENAME_BYTES: usize = 180;

/// 按字符数与 UTF-8 字节预算裁剪文件名可读部分，不截断多字节字符，也不丢弃合法扩展名。
fn trim_preserving_ext(name: &str, max_chars: usize, max_bytes: usize) -> String {
    let (stem, ext_with_dot) = match name.rsplit_once('.') {
        Some((s, e))
            if !s.is_empty()
                && !e.is_empty()
                && e.len() <= 16
                && e.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            (s, format!(".{e}"))
        }
        _ => (name, String::new()),
    };
    let ext_chars = ext_with_dot.chars().count();
    let ext_bytes = ext_with_dot.len();
    if name.chars().count() <= max_chars && name.len() <= max_bytes {
        return name.to_string();
    }
    let char_budget = max_chars.saturating_sub(ext_chars);
    let byte_budget = max_bytes.saturating_sub(ext_bytes);
    let mut trimmed = String::new();
    let mut used_chars = 0usize;
    for ch in stem.chars() {
        if used_chars + 1 > char_budget || trimmed.len() + ch.len_utf8() > byte_budget {
            break;
        }
        trimmed.push(ch);
        used_chars += 1;
    }
    let trimmed = trimmed.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        format!("import{ext_with_dot}")
    } else {
        format!("{trimmed}{ext_with_dot}")
    }
}

/// 文件名清洗:只留最后一段,替换 Windows 非法字符,限长 120 字符并保留扩展名。
pub(crate) fn sanitize_import_name(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("import.json")
        .trim();
    let mut out = String::with_capacity(base.len());
    for ch in base.chars() {
        let keep = ch.is_alphanumeric() || matches!(ch, '.' | '-' | '_' | '(' | ')' | ' ' | '·');
        out.push(if keep { ch } else { '_' });
    }
    let out = out.trim_matches([' ', '.']).to_string();
    if out.is_empty() {
        return "import.json".to_string();
    }
    trim_preserving_ext(&out, 120, 120 * 4)
}

/// POST /api/imports/archive(multipart,字段 `file` 或任意带 filename 的 part)
pub async fn archive(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(boundary) = parse_boundary(content_type) else {
        return validation("缺少文件字段(file)");
    };
    let parts = match parse_multipart(&body, &boundary) {
        Ok(parts) => parts,
        Err(e) => return validation(e),
    };
    let Some(part) = parts
        .into_iter()
        .find(|p| p.field == "file" || p.filename.is_some())
    else {
        return validation("缺少文件字段(file)");
    };
    if part.content.is_empty() {
        return validation("导入文件为空");
    }
    if part.content.len() > MAX_IMPORT_ARCHIVE_BYTES {
        return validation("导入文件超过 20MB 上限,未归档");
    }
    let original = part.filename.unwrap_or_else(|| "import.json".to_string());
    let safe = sanitize_import_name(&original);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dir = state.config.imports_dir.clone();
    // DATA-LOC-4 + ARCH-P1-4：在数据活动租约保护下（state.db_call → spawn_blocking）
    // 以 create_new 独占落盘，同秒同名不覆写，且与数据目录迁移互斥。
    let content = part.content.clone();
    let saved = state
        .db_call(move || {
            std::fs::create_dir_all(&dir).map_err(|e| format!("创建导入归档目录失败: {e}"))?;
            write_archive_with_stamp(&dir, &safe, &content, &stamp)
                .map_err(|e| format!("写导入归档失败: {e}"))
        })
        .await;
    let written = match saved {
        Ok(Ok(name)) => name,
        Ok(Err(error)) | Err(error) => return internal(error),
    };
    Json(json!({ "ok": true, "name": written })).into_response()
}

/// 归档一次导入文件，返回实际落盘的文件名（DATA-LOC-4）。
///
/// 保留秒级时间戳与可读文件名，并附加 8 位十六进制唯一标识，使用 `create_new` 独占创建并在
/// 碰撞时有限重试；可读部分按最终文件名字节上限裁剪，不破坏 UTF-8 与扩展名。
fn write_archive_with_stamp(
    dir: &std::path::Path,
    safe: &str,
    content: &[u8],
    stamp: &str,
) -> std::io::Result<String> {
    write_archive_with_token_gen(dir, safe, content, stamp, || {
        uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
    })
}

fn write_archive_with_token_gen<F>(
    dir: &std::path::Path,
    safe: &str,
    content: &[u8],
    stamp: &str,
    mut next_token: F,
) -> std::io::Result<String>
where
    F: FnMut() -> String,
{
    for _ in 0..64u32 {
        let token = next_token();
        let prefix = format!("{stamp}-{token}-");
        let readable_budget = MAX_ARCHIVE_FILENAME_BYTES
            .saturating_sub(prefix.len())
            .max(16);
        let readable = trim_preserving_ext(safe, 120, readable_budget);
        let name = format!("{prefix}{readable}");
        let path = dir.join(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                use std::io::Write as _;
                if let Err(e) = f.write_all(content) {
                    // 只清理本请求新建的残件，不碰既有文件。
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(name);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "同秒同名归档过多,放弃落盘",
    ))
}

#[cfg(test)]
mod tests {
    use super::{sanitize_import_name, write_archive_with_stamp};
    /// 测试用唯一后缀（不引入新依赖）：进程内计数 + 纳秒时间。
    fn next_test_id() -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        format!("{nanos}-{n}")
    }

    #[test]
    fn sanitize_strips_paths_and_illegal_chars() {
        assert_eq!(sanitize_import_name("C:\\tmp\\a.json"), "a.json");
        assert_eq!(sanitize_import_name("../evil.json"), "evil.json");
        assert_eq!(sanitize_import_name("a<b>c:d.json"), "a_b_c_d.json");
        assert_eq!(sanitize_import_name("  "), "import.json");
        assert_eq!(sanitize_import_name("角色 卡.json"), "角色 卡.json");
    }

    /// DATA-LOC-4：同秒归档两个同名文件，两次都必须成功且各自落成独立文件。
    ///
    /// 缺陷形态：`{秒级时间戳}-{清洗名}` 直接 `fs::write`，同秒同名必然覆盖，
    /// 两次都返回 200 却只剩一份，丢失的是用户导入的原始归档。
    #[test]
    fn same_second_same_name_archives_are_kept_separately() {
        let dir = std::env::temp_dir().join(format!("kedai-import-dup-{}", next_test_id()));
        std::fs::create_dir_all(&dir).expect("建临时目录");

        let stamp = "20260101-120000";
        let first = write_archive_with_stamp(&dir, "report.json", b"first payload", stamp)
            .expect("第一次归档应成功");
        let second = write_archive_with_stamp(&dir, "report.json", b"second payload", stamp)
            .expect("第二次归档应成功");

        assert_ne!(first, second, "同秒同名归档必须落到两个不同文件");
        assert_eq!(
            std::fs::read(dir.join(&first)).expect("读第一份"),
            b"first payload"
        );
        assert_eq!(
            std::fs::read(dir.join(&second)).expect("读第二份"),
            b"second payload",
            "第二次归档不得覆盖第一次"
        );
        assert!(first.contains("20260101-120000"), "时间戳应保留: {first}");
        assert!(first.contains("report.json"), "可读原名应保留: {first}");
        assert!(second.contains("report.json"), "可读原名应保留: {second}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 预置的碰撞文件不得被改写（确定性 token 撞名重试，原有字节保持不变）。
    #[test]
    fn colliding_archive_file_is_left_intact() {
        let dir = crate::utils::test_support::TempDataDir::new("import-clash");
        let stamp = "20260101-130000";
        let preset_name = format!("{stamp}-deadbeef-a.txt");
        std::fs::write(dir.join(&preset_name), b"external edit").expect("预置碰撞文件");
        let mut tokens = vec!["deadbeef", "cafebabe"].into_iter();
        let written =
            super::write_archive_with_token_gen(dir.path(), "a.txt", b"new content", stamp, || {
                tokens.next().unwrap_or("fallback").to_string()
            })
            .expect("碰撞重试后应落盘成功");
        assert_eq!(written, format!("{stamp}-cafebabe-a.txt"));
        assert_eq!(
            std::fs::read(dir.join(&preset_name)).expect("读回预置文件"),
            b"external edit",
            "预置碰撞文件不得被新归档覆盖"
        );
        assert_eq!(
            std::fs::read(dir.join(&written)).expect("读回新归档"),
            b"new content"
        );
    }

    #[test]
    fn sanitize_limits_length() {
        let long = format!("{}.json", "a".repeat(300));
        let out = sanitize_import_name(&long);
        assert_eq!(out.chars().count(), 120);
        assert!(
            out.ends_with(".json"),
            "裁剪长文件名时必须保留扩展名: {out}"
        );
    }

    /// DATA-LOC-4：长中文文件名按最终文件名 UTF-8 字节上限裁剪，不破坏字符边界与扩展名且可真实落盘；
    /// 固定时钟并发归档（含清洗后同名）各自落成含唯一标识的独立文件。
    #[test]
    fn data_loc_4_long_chinese_name_and_concurrent_fixed_clock_archives() {
        use crate::utils::test_support::TempDataDir;
        use std::sync::{Arc, Barrier};

        let dir = TempDataDir::new("dl4-cn-conc");
        let stamp = "20261107-120000";

        // 1) 超长中文文件名：120 个汉字 = 360 UTF-8 字节，旧实现会超过 Linux 255 字节上限并截断 .json
        let long_cn = format!("{}.json", "超长中文综合导入原始归档文件".repeat(12));
        let safe_cn = sanitize_import_name(&long_cn);
        assert!(
            safe_cn.ends_with(".json"),
            "长中文清洗后必须保留 .json: {safe_cn}"
        );
        let written_cn = write_archive_with_stamp(dir.path(), &safe_cn, b"cn-payload", stamp)
            .expect("长中文文件名必须可落盘");
        assert!(
            written_cn.len() <= 200,
            "最终归档文件名 UTF-8 字节数应受控(≤200)以兼容跨平台文件系统，实际 {} 字节: {written_cn}",
            written_cn.len()
        );
        assert!(
            written_cn.ends_with(".json"),
            "最终落盘名必须保留扩展名: {written_cn}"
        );
        assert_eq!(
            std::fs::read(dir.join(&written_cn)).expect("读回长中文归档"),
            b"cn-payload"
        );

        // 2) 固定时钟下 8 线程并发归档同名/清洗后同名文件，各自携带独立唯一标识，互不覆盖
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::new();
        for i in 0..8usize {
            let b = barrier.clone();
            let dir_path = dir.path().to_path_buf();
            let raw_name = if i % 2 == 0 {
                "a<b>c.json"
            } else {
                "a_b_c.json"
            };
            let safe = sanitize_import_name(raw_name);
            handles.push(std::thread::spawn(move || {
                let payload = format!("payload-{i}").into_bytes();
                b.wait();
                let name = write_archive_with_stamp(&dir_path, &safe, &payload, stamp)
                    .expect("并发归档应成功");
                (name, payload)
            }));
        }
        let mut names = Vec::new();
        for h in handles {
            let (name, payload) = h.join().expect("并发线程不应 panic");
            assert!(
                name.starts_with(&format!("{stamp}-")),
                "应保留时间戳前缀: {name}"
            );
            assert!(name.ends_with("-a_b_c.json"), "应保留可读清洗名: {name}");
            // 除 stamp 与可读文件名外必须含唯一标识段（不能是 bare `{stamp}-a_b_c.json`）
            let mid = name
                .strip_prefix(&format!("{stamp}-"))
                .and_then(|s| s.strip_suffix("-a_b_c.json"))
                .unwrap_or("");
            assert!(
                mid.len() >= 8 && mid.chars().all(|c| c.is_ascii_hexdigit()),
                "同秒归档名应含唯一十六进制标识以防碰撞，实际: {name}"
            );
            assert_eq!(std::fs::read(dir.join(&name)).unwrap(), payload);
            names.push(name);
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 8, "8 次并发归档必须产生 8 个独立文件");
    }
}
