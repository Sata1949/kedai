//! CTXZIP-1：任务工具循环的无损归档与按需回读。
use crate::models::db::{now_iso, Db};
use crate::services::task_change_service::{hash_hex, task_id_of};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Serialize)]
pub struct PackSummary {
    pub id: String,
    pub seq: i64,
    pub tool: String,
    pub anchor: String,
    pub chars: usize,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct PackContent {
    pub id: String,
    pub tool: String,
    pub anchor: String,
    pub content: String,
    pub chars: usize,
    pub historical: bool,
    pub next_offset: Option<usize>,
}

#[allow(clippy::too_many_arguments)]
pub fn archive_round(
    db: &Arc<Db>,
    task_id: &str,
    session_id: &str,
    phase: &str,
    step_index: Option<usize>,
    loop_round: usize,
    records: &[(String, String, String, String)],
) -> Result<Vec<String>, String> {
    if task_id_of(session_id).as_deref() != Some(task_id) {
        return Err("归档任务与运行会话身份不一致".into());
    }
    let mut conn = db.write();
    let result = (|| -> rusqlite::Result<Vec<String>> {
        // 一轮原子提交：序号分配、去重和幂等检查共用写锁/事务，部分失败不能卸载半轮。
        let tx = conn.transaction()?;
        let mut ids = Vec::with_capacity(records.len());
        let mut seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq),0) FROM task_context_packs WHERE task_id=?1",
            [task_id],
            |r| r.get(0),
        )?;
        for (tool, call_id, arguments, result) in records {
            // 两个原始字符串作为 JSON 字符串封装，不解析/重排 arguments，转义也能无损还原。
            // 去重以整个归档正文为单位；结果相同但参数不同的调用仍各保留完整证据。
            let content = serde_json::json!({"arguments": arguments, "result": result}).to_string();
            let sha256 = hash_hex(content.as_bytes());
            // 兼容网关的 call_0 等默认 id 会跨轮重复，只有 id 与完整正文都相同才是重试。
            let existing_id: Option<String> = tx.query_row(
                "SELECT id FROM task_context_packs WHERE task_id=?1 AND call_id=?2 AND sha256=?3",
                params![task_id, call_id, sha256], |r| r.get(0),
            ).optional()?;
            if let Some(id) = existing_id {
                ids.push(id);
                continue;
            }
            let chars = content.chars().count();
            let dedup_of: Option<String> = tx.query_row(
                "SELECT id FROM task_context_packs WHERE task_id=?1 AND sha256=?2 AND dedup_of IS NULL ORDER BY seq LIMIT 1",
                params![task_id, sha256], |r| r.get(0),
            ).optional()?;
            let anchor = crate::agents::engine::anchor_of(tool, arguments)
                .map(|(key, value)| format!("{key}={value}"))
                .unwrap_or_default();
            let id = uuid::Uuid::new_v4().to_string();
            seq += 1;
            tx.execute(
                "INSERT INTO task_context_packs
                 (id,task_id,session_id,phase,step_index,loop_round,seq,tool,call_id,anchor,sha256,content,dedup_of,chars,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                params![id, task_id, session_id, phase, step_index.map(|v| v as i64), loop_round as i64,
                    seq, tool, call_id, anchor, sha256, if dedup_of.is_some() { "" } else { &content },
                    dedup_of, chars as i64, now_iso()],
            )?;
            ids.push(id);
        }
        tx.commit()?;
        // 与 records 逐条同序（包括复用的 id），调用方按消息位置关联，不能再按 call_id 反查。
        Ok(ids)
    })();
    result.map_err(|e| format!("任务工具上下文归档失败: {e}"))
}

pub fn list_packs(
    db: &Arc<Db>,
    task_id: &str,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<PackSummary>, String> {
    let conn = db.read()?;
    let result = (|| -> rusqlite::Result<Vec<PackSummary>> {
        let mut stmt = conn.prepare(
            "SELECT id,seq,tool,anchor,chars,created_at FROM task_context_packs
             WHERE task_id=?1 AND (?2 IS NULL OR instr(tool,?2)>0 OR instr(anchor,?2)>0)
             ORDER BY seq LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            params![task_id, query, limit.min(i64::MAX as usize) as i64],
            |r| {
                Ok(PackSummary {
                    id: r.get(0)?,
                    seq: r.get(1)?,
                    tool: r.get(2)?,
                    anchor: r.get(3)?,
                    chars: r.get::<_, i64>(4)? as usize,
                    created_at: r.get(5)?,
                })
            },
        )?;
        rows.collect()
    })();
    result.map_err(|e| format!("读取任务上下文索引失败: {e}"))
}

pub fn read_pack(
    db: &Arc<Db>,
    task_id: &str,
    record_id: &str,
    offset: usize,
    max_chars: usize,
) -> Result<PackContent, String> {
    if max_chars == 0 {
        return Err("max_chars 必须大于 0".into());
    }
    let conn = db.read()?;
    let (tool, anchor, mut content, mut dedup_of, chars): (String, String, String, Option<String>, i64) = conn.query_row(
        "SELECT tool,anchor,content,dedup_of,chars FROM task_context_packs WHERE task_id=?1 AND id=?2",
        params![task_id, record_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    ).map_err(|e| format!("本任务中不存在该上下文记录或读取失败: {e}"))?;
    // 每一跳也限制 task_id，去重引用绝不构成跨任务读取通道。
    while let Some(id) = dedup_of {
        (content, dedup_of) = conn
            .query_row(
                "SELECT content,dedup_of FROM task_context_packs WHERE task_id=?1 AND id=?2",
                params![task_id, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| format!("读取归档原始载荷失败: {e}"))?;
    }
    let chars = chars as usize;
    if offset > chars {
        return Err(format!("offset 超出归档正文范围: {offset} > {chars}"));
    }
    let end = offset.saturating_add(max_chars).min(chars);
    Ok(PackContent {
        id: record_id.into(),
        tool,
        anchor,
        content: content.chars().skip(offset).take(end - offset).collect(),
        chars,
        historical: true,
        next_offset: (end < chars).then_some(end),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_support::TempDataDir;

    fn setup() -> (TempDataDir, Arc<Db>) {
        let guard = TempDataDir::new("ctxzip-service");
        let db = Arc::new(Db::open(&guard.join("kedai.db"), &guard).unwrap());
        for id in ["a", "b"] {
            db.write().execute(
                "INSERT INTO tasks (id,title,created_at,updated_at) VALUES (?1,'归档测试','c','u')",
                [id],
            ).unwrap();
        }
        (guard, db)
    }

    fn record(call: &str, result: &str) -> (String, String, String, String) {
        (
            "bash".into(),
            call.into(),
            "{\"command\":\"echo 测试\"}".into(),
            result.into(),
        )
    }

    #[test]
    fn same_call_id_with_different_content_archives_both() {
        let (_guard, db) = setup();
        let first_record = record("call_0", "第 1 轮正文");
        let second_record = record("call_0", "第 2 轮正文");
        let first = archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            1,
            std::slice::from_ref(&first_record),
        )
        .unwrap();
        let second = archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            2,
            std::slice::from_ref(&second_record),
        )
        .unwrap();
        assert_eq!(list_packs(&db, "a", None, 20).unwrap().len(), 2);
        assert_ne!(first[0], second[0]);
        // 同批混入重复 id 和重试时，返回向量也必须逐条对齐输入，不能按 id 合并或重排。
        let repeated = archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            3,
            &[
                second_record.clone(),
                first_record.clone(),
                second_record.clone(),
            ],
        )
        .unwrap();
        assert_eq!(
            repeated,
            vec![second[0].clone(), first[0].clone(), second[0].clone()]
        );
        assert_eq!(list_packs(&db, "a", None, 20).unwrap().len(), 2);
        for (id, record) in [(&first[0], first_record), (&second[0], second_record)] {
            let page = read_pack(&db, "a", id, 0, usize::MAX).unwrap();
            let payload: serde_json::Value = serde_json::from_str(&page.content).unwrap();
            assert_eq!(payload["arguments"], record.2);
            assert_eq!(payload["result"], record.3);
            let dedup_of: Option<String> = db
                .read()
                .unwrap()
                .query_row(
                    "SELECT dedup_of FROM task_context_packs WHERE id=?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(dedup_of, None);
        }
    }

    #[test]
    fn same_call_id_and_content_is_idempotent() {
        let (_guard, db) = setup();
        let records = [record("call_0", "完全相同的正文")];
        let first = archive_round(&db, "a", "task:a", "", None, 1, &records).unwrap();
        let second = archive_round(&db, "a", "task:a", "", None, 2, &records).unwrap();
        assert_eq!(list_packs(&db, "a", None, 20).unwrap().len(), 1);
        assert_eq!(first[0], second[0]);
    }

    #[test]
    fn archive_round_is_idempotent_and_lossless() {
        let (_guard, db) = setup();
        let records = vec![record("call-1", "原文\n\"引号\"\u{0}尾😀")];
        let first = archive_round(&db, "a", "task:a:main:3:sub:x", "", None, 1, &records).unwrap();
        let second = archive_round(&db, "a", "task:a:main:3:sub:x", "", None, 2, &records).unwrap();
        assert_eq!(first, second);
        assert_eq!(list_packs(&db, "a", None, 20).unwrap().len(), 1);
        let page = read_pack(&db, "a", &first[0], 0, 20_000).unwrap();
        let payload: serde_json::Value = serde_json::from_str(&page.content).unwrap();
        assert_eq!(payload["arguments"], records[0].2);
        assert_eq!(payload["result"], records[0].3);
        assert_eq!(page.anchor, "command=echo 测试");
        assert!(page.historical);
    }

    #[test]
    fn archive_round_deduplicates_payload_and_read_resolves_original() {
        let (_guard, db) = setup();
        let ids = archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            1,
            &[record("first", "相同正文"), record("second", "相同正文")],
        )
        .unwrap();
        let row: (String, String, String) = db
            .read()
            .unwrap()
            .query_row(
                "SELECT content,dedup_of,sha256 FROM task_context_packs WHERE id=?1",
                [&ids[1]],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!(row.0.is_empty());
        assert_eq!(row.1, ids[0]);
        assert_eq!(row.2.len(), 64);
        let first = read_pack(&db, "a", &ids[0], 0, 1000).unwrap();
        let second = read_pack(&db, "a", &ids[1], 0, 1000).unwrap();
        assert_eq!(first.content, second.content);
        assert_eq!(second.id, ids[1]);
    }

    #[test]
    fn packs_are_task_scoped_and_missing_id_is_an_error() {
        let (_guard, db) = setup();
        let ids = archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            1,
            &[record("same-call", "私有证据")],
        )
        .unwrap();
        assert!(read_pack(&db, "b", &ids[0], 0, 100).is_err());
        assert!(read_pack(&db, "a", "missing", 0, 100).is_err());
        assert!(list_packs(&db, "b", None, 20).unwrap().is_empty());
        let other = archive_round(
            &db,
            "b",
            "task:b",
            "",
            None,
            1,
            &[record("same-call", "私有证据")],
        )
        .unwrap();
        assert_ne!(ids[0], other[0]);
        let root: Option<String> = db
            .read()
            .unwrap()
            .query_row(
                "SELECT dedup_of FROM task_context_packs WHERE id=?1",
                [&other[0]],
                |r| r.get(0),
            )
            .unwrap();
        assert!(root.is_none(), "不得跨任务共享载荷");
    }

    #[test]
    fn read_pack_pages_large_unicode_payload_at_character_boundaries() {
        let (_guard, db) = setup();
        let ids = archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            1,
            &[record("large", &"中文😀\n".repeat(2000))],
        )
        .unwrap();
        let id = &ids[0];
        let full = read_pack(&db, "a", id, 0, 100_000).unwrap();
        let mut rebuilt = String::new();
        let mut offset = 0;
        loop {
            let page = read_pack(&db, "a", id, offset, 137).unwrap();
            assert!(page.content.chars().count() <= 137);
            assert_eq!(page.chars, full.chars);
            rebuilt.push_str(&page.content);
            match page.next_offset {
                Some(next) => {
                    assert!(next > offset);
                    offset = next;
                }
                None => break,
            }
        }
        assert_eq!(rebuilt, full.content);
        let end = read_pack(&db, "a", id, full.chars, 137).unwrap();
        assert!(end.content.is_empty());
        assert_eq!(end.next_offset, None);
        assert!(read_pack(&db, "a", id, full.chars + 1, 10).is_err());
        assert!(read_pack(&db, "a", id, 0, 0).is_err());
        assert_eq!(
            read_pack(&db, "a", id, 1, usize::MAX).unwrap().content,
            full.content.chars().skip(1).collect::<String>()
        );
    }

    #[test]
    fn list_packs_filters_orders_and_limits() {
        let (_guard, db) = setup();
        archive_round(
            &db,
            "a",
            "task:a",
            "execute",
            Some(2),
            7,
            &[record("one", "第一"), record("two", "第二")],
        )
        .unwrap();
        let rows = list_packs(&db, "a", Some("echo 测试"), 1).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].seq, 1);
        assert_eq!(rows[0].tool, "bash");
        assert!(!rows[0].created_at.is_empty());
        assert!(rows[0].chars > 0);
        assert!(list_packs(&db, "a", Some("不存在的锚点"), 20)
            .unwrap()
            .is_empty());
        assert!(list_packs(&db, "a", None, 0).unwrap().is_empty());
    }

    #[test]
    fn archive_round_rolls_back_partial_write_and_task_deletion_cascades() {
        let (_guard, db) = setup();
        db.write().execute_batch(
            "CREATE TRIGGER reject_pack BEFORE INSERT ON task_context_packs WHEN NEW.call_id='bad'
             BEGIN SELECT RAISE(ABORT,'测试归档失败'); END;"
        ).unwrap();
        assert!(archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            1,
            &[record("ok", "完整"), record("bad", "失败")]
        )
        .is_err());
        assert!(list_packs(&db, "a", None, 20).unwrap().is_empty());
        archive_round(&db, "a", "task:a", "", None, 1, &[record("ok", "完整")]).unwrap();
        db.write()
            .execute("DELETE FROM tasks WHERE id='a'", [])
            .unwrap();
        assert!(list_packs(&db, "a", None, 20).unwrap().is_empty());
    }

    #[test]
    fn different_arguments_are_distinct_evidence_and_session_identity_is_enforced() {
        let (_guard, db) = setup();
        let mut second = record("two", "相同结果");
        second.2 = "{ \"command\" : \"echo 不同参数\" }".into();
        let ids = archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            1,
            &[record("one", "相同结果"), second.clone()],
        )
        .unwrap();
        let dedup: Option<String> = db
            .read()
            .unwrap()
            .query_row(
                "SELECT dedup_of FROM task_context_packs WHERE id=?1",
                [&ids[1]],
                |r| r.get(0),
            )
            .unwrap();
        assert!(dedup.is_none());
        let page = read_pack(&db, "a", &ids[1], 0, 1000).unwrap();
        let original: serde_json::Value = serde_json::from_str(&page.content).unwrap();
        assert_eq!(original["arguments"], second.2);
        assert!(
            archive_round(&db, "b", "task:a", "", None, 1, &[record("x", "不应写入")]).is_err()
        );
        assert!(list_packs(&db, "b", None, 20).unwrap().is_empty());
    }

    #[test]
    fn offload_setting_defaults_false_for_new_and_existing_settings() {
        let settings = crate::services::settings_service::RuntimeSettings::from_config(
            &crate::config::test_config(),
        );
        assert!(!settings.task_context_offload_enabled);
        let mut saved = serde_json::to_value(settings).unwrap();
        saved
            .as_object_mut()
            .unwrap()
            .remove("task_context_offload_enabled");
        let loaded: crate::services::settings_service::RuntimeSettings =
            serde_json::from_value(saved).unwrap();
        assert!(!loaded.task_context_offload_enabled);
    }
}
