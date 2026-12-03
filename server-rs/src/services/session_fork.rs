// 会话重命名与分支创建(Phase 3:Fork/Branch + Rename)
// 单事务原子复制消息、摘要、变量与契约楼层快照,事务提交后 best-effort 拷贝会话隔离文件。
use crate::models::db::{now_iso, Db};
use crate::models::types::SessionRecord;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use uuid::Uuid;

/// 标题最大字符数(防过长标题撑爆侧栏/顶栏)
const MAX_TITLE_CHARS: usize = 120;

#[derive(Debug)]
pub enum SessionOpError {
    NotFound(String),
    BadRequest(String),
    Internal(String),
}

#[derive(Debug, Clone)]
pub struct ForkOutcome {
    pub session: SessionRecord,
    pub message_count: usize,
}

fn sanitize_title(raw: &str) -> Result<String, SessionOpError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SessionOpError::BadRequest("会话标题不能为空".into()));
    }
    let clean: String = trimmed
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TITLE_CHARS)
        .collect();
    let clean = clean.trim().to_string();
    if clean.is_empty() {
        return Err(SessionOpError::BadRequest("会话标题不能为空".into()));
    }
    Ok(clean)
}

/// FNV-1a 64 位指纹(与 `kaleido_state_service::commit_turn` 保持完全一致)
fn compute_kaleido_hash(stat_data: &Value, contract_version: i64, seq: u64) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in stat_data.to_string().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    for b in contract_version.to_string().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    for b in seq.to_string().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn safe_session_dir_name(session_id: &str) -> String {
    session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// 更新会话标题(PATCH /api/chat/sessions/{id})
pub fn rename_session(
    db: &Db,
    session_id: &str,
    raw_title: &str,
) -> Result<SessionRecord, SessionOpError> {
    let title = sanitize_title(raw_title)?;
    let now = now_iso();
    let conn = db.write();
    let affected = conn
        .execute(
            "UPDATE sessions SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title, now, session_id],
        )
        .map_err(|e| SessionOpError::Internal(format!("更新会话标题失败: {e}")))?;
    if affected == 0 {
        return Err(SessionOpError::NotFound("会话不存在".into()));
    }
    conn.query_row(
        "SELECT id, character_id, title, created_at, updated_at FROM sessions WHERE id = ?1",
        params![session_id],
        |row| {
            Ok(SessionRecord {
                id: row.get(0)?,
                character_id: row.get(1)?,
                title: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        },
    )
    .map_err(|e| SessionOpError::Internal(format!("读取重命名后的会话失败: {e}")))
}

/// 从指定楼层(或会话末尾)创建分支会话(POST /api/chat/sessions/{id}/fork):
/// - 单事务内原子复制 `sessions`、`messages`(<= upto)、`scope_variables`(message 作用域重映射)、
///   `session_compactions`(<= upto 且重映射 upto_message_id)、`session_vars`、
///   `session_assistant_vars`(按楼层 MVU 快照回滚)、`kaleido_state`(按楼层快照重算 hash, seq=0);
/// - 事务提交后 best-effort 复制 `character_files/{cid}/sessions/{safe_sid}/` 隔离文件。
pub fn fork_session(
    db: &Db,
    data_dir: &Path,
    source_session_id: &str,
    upto_message_id: Option<i64>,
    custom_title: Option<&str>,
) -> Result<ForkOutcome, SessionOpError> {
    let custom_title = match custom_title {
        Some(t) if !t.trim().is_empty() => Some(sanitize_title(t)?),
        _ => None,
    };
    let now = now_iso();
    let new_id = Uuid::new_v4().to_string();

    let (session, message_count, character_id) = {
        let mut conn = db.write();
        let tx = conn
            .transaction()
            .map_err(|e| SessionOpError::Internal(format!("开启分支事务失败: {e}")))?;

        let source: Option<(String, String)> = tx
            .query_row(
                "SELECT character_id, title FROM sessions WHERE id = ?1",
                params![source_session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| SessionOpError::Internal(format!("查询源会话失败: {e}")))?;
        let Some((character_id, orig_title)) = source else {
            return Err(SessionOpError::NotFound("源会话不存在".into()));
        };

        // 校验分支锚点消息归属
        if let Some(target_id) = upto_message_id {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT id FROM messages WHERE session_id = ?1 AND id = ?2",
                    params![source_session_id, target_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| SessionOpError::Internal(format!("校验分支消息失败: {e}")))?;
            if exists.is_none() {
                return Err(SessionOpError::BadRequest(
                    "分支锚点消息不存在或不属于该会话".into(),
                ));
            }
        }

        let new_title = match custom_title {
            Some(t) => t,
            None => {
                let base: String = orig_title.chars().take(MAX_TITLE_CHARS - 6).collect();
                format!("{base} (分支)")
            }
        };

        tx.execute(
            "INSERT INTO sessions (id, character_id, title, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![new_id, character_id, new_title, now],
        )
        .map_err(|e| SessionOpError::Internal(format!("创建分支会话失败: {e}")))?;

        // 1. 按 id ASC 读取待复制消息
        let source_msgs: Vec<(i64, String, String, String, String)> = {
            fn parse_msg_row(
                r: &rusqlite::Row<'_>,
            ) -> rusqlite::Result<(i64, String, String, String, String)> {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            }
            let sql = if upto_message_id.is_some() {
                "SELECT id, role, content, extra, created_at FROM messages
                 WHERE session_id = ?1 AND id <= ?2 ORDER BY id ASC"
            } else {
                "SELECT id, role, content, extra, created_at FROM messages
                 WHERE session_id = ?1 ORDER BY id ASC"
            };
            let mut stmt = tx
                .prepare(sql)
                .map_err(|e| SessionOpError::Internal(format!("读取源消息失败: {e}")))?;
            let rows = if let Some(limit) = upto_message_id {
                stmt.query_map(params![source_session_id, limit], parse_msg_row)
            } else {
                stmt.query_map(params![source_session_id], parse_msg_row)
            }
            .map_err(|e| SessionOpError::Internal(format!("扫描源消息失败: {e}")))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(
                    row.map_err(|e| SessionOpError::Internal(format!("解析源消息行失败: {e}")))?,
                );
            }
            out
        };

        // 2. 插入新消息并建立 old_id -> new_id 映射,同时逆序定位楼层 MVU 快照
        let mut id_map: HashMap<i64, i64> = HashMap::with_capacity(source_msgs.len());
        let mut ordered_ids: Vec<(i64, i64)> = Vec::with_capacity(source_msgs.len());
        let mut latest_mvu_stat: Option<Value> = None;
        for (old_id, role, content, extra, created_at) in &source_msgs {
            tx.execute(
                "INSERT INTO messages (session_id, role, content, extra, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![new_id, role, content, extra, created_at],
            )
            .map_err(|e| SessionOpError::Internal(format!("复制消息失败: {e}")))?;
            let mapped_id = tx.last_insert_rowid();
            id_map.insert(*old_id, mapped_id);
            ordered_ids.push((*old_id, mapped_id));
            if let Ok(parsed) = serde_json::from_str::<Value>(extra) {
                if let Some(sd) = parsed
                    .get("mvu")
                    .and_then(|v| v.get("stat_data"))
                    .filter(|v| !v.is_null())
                {
                    latest_mvu_stat = Some(sd.clone());
                }
            }
        }

        // 3. 复制 message 作用域变量(重映射 scope_id)
        for (old_id, mapped_id) in &ordered_ids {
            let old_key = old_id.to_string();
            let raw: Option<String> = tx
                .query_row(
                    "SELECT data_raw FROM scope_variables WHERE scope = 'message' AND scope_id = ?1",
                    params![old_key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| SessionOpError::Internal(format!("读取消息作用域变量失败: {e}")))?;
            if let Some(data_raw) = raw {
                tx.execute(
                    "INSERT INTO scope_variables (scope, scope_id, data_raw, updated_at)
                     VALUES ('message', ?1, ?2, ?3)",
                    params![mapped_id.to_string(), data_raw, now],
                )
                .map_err(|e| SessionOpError::Internal(format!("复制消息作用域变量失败: {e}")))?;
            }
        }

        // 4. 复制有效摘要(upto_message_id <= 分支最高旧消息 id,并映射为新消息 id)
        if let Some((max_old_id, _)) = ordered_ids.last().copied() {
            let compactions: Vec<(i64, String, String, String)> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT upto_message_id, summary, model, created_at FROM session_compactions
                         WHERE session_id = ?1 AND upto_message_id <= ?2 ORDER BY upto_message_id ASC",
                    )
                    .map_err(|e| SessionOpError::Internal(format!("读取会话摘要失败: {e}")))?;
                let rows = stmt
                    .query_map(params![source_session_id, max_old_id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })
                    .map_err(|e| SessionOpError::Internal(format!("扫描会话摘要失败: {e}")))?;
                let mut out = Vec::new();
                for row in rows {
                    out.push(
                        row.map_err(|e| SessionOpError::Internal(format!("解析摘要行失败: {e}")))?,
                    );
                }
                out
            };
            for (old_upto, summary, model, created_at) in compactions {
                let mapped_upto = id_map.get(&old_upto).copied().or_else(|| {
                    ordered_ids
                        .iter()
                        .rev()
                        .find(|(oid, _)| *oid <= old_upto)
                        .map(|(_, nid)| *nid)
                });
                if let Some(new_upto) = mapped_upto {
                    tx.execute(
                        "INSERT OR REPLACE INTO session_compactions
                         (session_id, upto_message_id, summary, model, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![new_id, new_upto, summary, model, created_at],
                    )
                    .map_err(|e| SessionOpError::Internal(format!("复制会话摘要失败: {e}")))?;
                }
            }
        }

        // 5. 复制 session_vars(宏变量无楼层快照,整表复制)
        tx.execute(
            "INSERT INTO session_vars (session_id, key, value, updated_at)
             SELECT ?1, key, value, ?2 FROM session_vars WHERE session_id = ?3",
            params![new_id, now, source_session_id],
        )
        .map_err(|e| SessionOpError::Internal(format!("复制会话宏变量失败: {e}")))?;

        // 6. 按楼层回滚结果写入 session_assistant_vars(无快照则留空待下次 [InitVar])
        if let Some(stat_data) = &latest_mvu_stat {
            let raw = serde_json::to_string(stat_data)
                .map_err(|e| SessionOpError::Internal(format!("序列化 MVU 变量失败: {e}")))?;
            tx.execute(
                "INSERT INTO session_assistant_vars (session_id, data_raw, updated_at)
                 VALUES (?1, ?2, ?3)",
                params![new_id, raw, now],
            )
            .map_err(|e| SessionOpError::Internal(format!("写入分支 MVU 变量失败: {e}")))?;
        }

        // 7. 复制契约运行态(kaleido_state):用楼层回滚快照重算 FNV-1a hash, revision_seq 归 0,
        // 不复制 kaleido_changelog(避免携带分支之后的未来变更历史)。
        let kaleido: Option<(i64, String)> = tx
            .query_row(
                "SELECT contract_version, meta_json FROM kaleido_state WHERE session_id = ?1",
                params![source_session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| SessionOpError::Internal(format!("读取契约运行态失败: {e}")))?;
        if let Some((contract_version, meta_json)) = kaleido {
            let stat_val = latest_mvu_stat
                .clone()
                .unwrap_or_else(|| Value::Object(Default::default()));
            let hash = compute_kaleido_hash(&stat_val, contract_version, 0);
            tx.execute(
                "INSERT INTO kaleido_state
                 (session_id, contract_version, stat_data, meta_json, revision_seq, revision_hash, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
                params![
                    new_id,
                    contract_version,
                    stat_val.to_string(),
                    meta_json,
                    hash,
                    now
                ],
            )
            .map_err(|e| SessionOpError::Internal(format!("写入分支契约运行态失败: {e}")))?;
        }

        tx.commit()
            .map_err(|e| SessionOpError::Internal(format!("提交分支事务失败: {e}")))?;

        let record = SessionRecord {
            id: new_id.clone(),
            character_id: character_id.clone(),
            title: new_title,
            created_at: now.clone(),
            updated_at: now,
        };
        (record, source_msgs.len(), character_id)
    };

    // 8. 事务提交后 best-effort 拷贝会话隔离文件(大纲.md / 人物关系.md 等)
    copy_session_scoped_files(data_dir, &character_id, source_session_id, &session.id);

    Ok(ForkOutcome {
        session,
        message_count,
    })
}

fn copy_session_scoped_files(
    data_dir: &Path,
    character_id: &str,
    source_session_id: &str,
    new_session_id: &str,
) {
    let old_dir_name = safe_session_dir_name(source_session_id);
    let new_dir_name = safe_session_dir_name(new_session_id);
    if old_dir_name.is_empty() || new_dir_name.is_empty() {
        return;
    }
    let sessions_root = data_dir
        .join("character_files")
        .join(character_id)
        .join("sessions");
    let src_dir = sessions_root.join(old_dir_name);
    if !src_dir.is_dir() {
        return;
    }
    let dst_dir = sessions_root.join(new_dir_name);
    if let Err(e) = std::fs::create_dir_all(&dst_dir) {
        tracing::warn!(error = %e, "创建分支会话隔离目录失败");
        return;
    }
    let Ok(entries) = std::fs::read_dir(&src_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let src_path = entry.path();
        if src_path.is_file() {
            let dst_path = dst_dir.join(entry.file_name());
            if let Err(e) = std::fs::copy(&src_path, &dst_path) {
                tracing::warn!(error = %e, file = ?entry.file_name(), "复制会话隔离文件失败");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session_service::SessionService;
    use crate::utils::test_support::TempDataDir;
    use serde_json::json;
    use std::sync::Arc;

    fn setup_db(tag: &str) -> (TempDataDir, Arc<Db>, SessionService) {
        let dir = TempDataDir::new(&format!("fork-{tag}"));
        let db = Arc::new(Db::open(&dir.join("kedai.db"), &dir).unwrap());
        {
            let conn = db.write();
            conn.execute(
                "INSERT INTO characters (id, name, chara_name, description, file_path, data_raw, created_at)
                 VALUES ('c1', 'Alice', 'Alice', '', '', '{}', '')",
                [],
            )
            .unwrap();
        }
        let svc = SessionService::new(db.clone());
        (dir, db, svc)
    }

    #[test]
    fn rename_session_updates_title_and_rejects_empty() {
        let (_dir, db, svc) = setup_db("rename");
        let s = svc.create("c1", Some("旧标题")).unwrap();
        let renamed = rename_session(&db, &s.id, "  星河线  ").unwrap();
        assert_eq!(renamed.title, "星河线");
        assert_eq!(svc.get(&s.id).unwrap().title, "星河线");
        assert!(matches!(
            rename_session(&db, &s.id, "   "),
            Err(SessionOpError::BadRequest(_))
        ));
        assert!(matches!(
            rename_session(&db, "missing", "新标题"),
            Err(SessionOpError::NotFound(_))
        ));
    }

    #[test]
    fn fork_session_copies_prefix_rolls_back_mvu_remaps_compaction_and_files() {
        let (dir, db, svc) = setup_db("full");
        let s = svc.create("c1", Some("主线")).unwrap();
        let m1 = svc
            .add_message(
                &s.id,
                "assistant",
                "开场",
                json!({"mvu": {"stat_data": {"hp": 100}}}),
            )
            .unwrap();
        let m2 = svc.add_message(&s.id, "user", "出发", json!({})).unwrap();
        let m3 = svc
            .add_message(
                &s.id,
                "assistant",
                "遇袭",
                json!({"mvu": {"stat_data": {"hp": 70}}}),
            )
            .unwrap();
        let _m4 = svc
            .add_message(
                &s.id,
                "assistant",
                "团灭",
                json!({"mvu": {"stat_data": {"hp": 0}}}),
            )
            .unwrap();

        // 源会话当前变量已被 m4 改脏为 hp=0
        let mut dirty_vars = HashMap::new();
        dirty_vars.insert("mood".to_string(), "tense".to_string());
        svc.save_session_vars(&s.id, &dirty_vars);
        svc.save_compaction(&s.id, m2.id, "早段摘要", "mock")
            .unwrap();
        svc.save_scope_variables_batch(vec![(
            "message".into(),
            m3.id.to_string(),
            r#"{"hp":70}"#.into(),
        )]);
        {
            let conn = db.write();
            conn.execute(
                "INSERT INTO session_assistant_vars (session_id, data_raw, updated_at) VALUES (?1, ?2, 't')",
                params![s.id, r#"{"hp":0}"#],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO kaleido_state (session_id, contract_version, stat_data, meta_json, revision_seq, revision_hash, updated_at)
                 VALUES (?1, 2, ?2, '{}', 9, 'oldhash', 't')",
                params![s.id, r#"{"hp":0}"#],
            )
            .unwrap();
        }
        // 会话隔离文件
        let src_archive_dir = dir
            .join("character_files")
            .join("c1")
            .join("sessions")
            .join(safe_session_dir_name(&s.id));
        std::fs::create_dir_all(&src_archive_dir).unwrap();
        std::fs::write(src_archive_dir.join("大纲.md"), "# 卷一").unwrap();

        // 从 m3 分叉(不含 m4)
        let outcome = fork_session(&db, &dir, &s.id, Some(m3.id), None).unwrap();
        assert_eq!(outcome.message_count, 3);
        assert_eq!(outcome.session.title, "主线 (分支)");

        let forked_msgs = svc.get_messages(&outcome.session.id);
        assert_eq!(forked_msgs.len(), 3);
        assert_eq!(forked_msgs[0].content, m1.content);
        assert_eq!(forked_msgs[2].content, m3.content);

        // MVU 变量已回滚到 m3 的 hp=70(绝非 m4 的 hp=0)
        let av = svc.load_assistant_vars(&outcome.session.id);
        assert_eq!(av.tree()["hp"], 70);

        // session_vars 已复制
        assert_eq!(
            svc.load_session_vars(&outcome.session.id)
                .get("mood")
                .map(String::as_str),
            Some("tense")
        );

        // message 作用域变量已重映射到新 m3 id
        let new_m3_id = forked_msgs[2].id;
        let scope_val = svc.load_scope_variables("message", &new_m3_id.to_string());
        assert_eq!(scope_val.unwrap()["hp"], 70);

        // compaction 的 upto_message_id 已重映射到新 m2 id
        let comp = svc.get_compaction(&outcome.session.id).unwrap();
        assert_eq!(comp.0, forked_msgs[1].id);
        assert_eq!(comp.1, "早段摘要");

        // kaleido_state 已回滚到 hp=70 且 seq 归 0
        let (k_stat, k_seq): (String, i64) = db
            .read()
            .unwrap()
            .query_row(
                "SELECT stat_data, revision_seq FROM kaleido_state WHERE session_id = ?1",
                params![outcome.session.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&k_stat).unwrap()["hp"], 70);
        assert_eq!(k_seq, 0);

        // 会话隔离文件已拷贝
        let dst_outline = dir
            .join("character_files")
            .join("c1")
            .join("sessions")
            .join(safe_session_dir_name(&outcome.session.id))
            .join("大纲.md");
        assert_eq!(std::fs::read_to_string(dst_outline).unwrap(), "# 卷一");
    }
}
