// CTXZIP-1：沿用 attachments_ddl 的物理拆分，保持 ddl.rs 在千行门禁内。
use rusqlite::Connection;

/// CTXZIP-1：与新库 DDL 逐字等价；重复执行也会补齐索引，不留下半升级态。
pub fn ensure_task_context_packs_table(conn: &Connection) -> Result<(), String> {
    // CREATE INDEX IF NOT EXISTS 不会替换旧的两列唯一键，已有归档库也必须解除跨轮误去重。
    let columns = (|| -> rusqlite::Result<Vec<String>> {
        let mut stmt = conn.prepare("PRAGMA index_info('idx_task_context_packs_call')")?;
        let rows = stmt.query_map([], |r| r.get(2))?;
        rows.collect()
    })()
    .map_err(|e| format!("读取 task_context_packs 幂等索引失败: {e}"))?;
    if columns == ["task_id", "call_id"] {
        conn.execute_batch("DROP INDEX idx_task_context_packs_call;")
            .map_err(|e| format!("替换 task_context_packs 幂等索引失败: {e}"))?;
    }
    conn.execute_batch(r#"
CREATE TABLE IF NOT EXISTS task_context_packs (
  id         TEXT PRIMARY KEY,
  task_id    TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  session_id TEXT NOT NULL,
  phase      TEXT NOT NULL DEFAULT '',
  step_index INTEGER,
  loop_round INTEGER NOT NULL DEFAULT 0,
  seq        INTEGER NOT NULL,
  tool       TEXT NOT NULL,
  call_id    TEXT NOT NULL DEFAULT '',
  anchor     TEXT NOT NULL DEFAULT '',
  sha256     TEXT NOT NULL DEFAULT '',
  content    TEXT NOT NULL DEFAULT '',
  dedup_of   TEXT,
  chars      INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_task_context_packs_task ON task_context_packs(task_id, seq);
CREATE UNIQUE INDEX IF NOT EXISTS idx_task_context_packs_call ON task_context_packs(task_id, call_id, sha256);
"#).map_err(|e| format!("创建 task_context_packs 表失败: {e}"))
}

#[cfg(test)]
mod tests {
    use super::ensure_task_context_packs_table;
    use crate::migration::merge::normalize_sql;
    use rusqlite::Connection;

    #[test]
    fn task_context_migration_is_idempotent_and_matches_fresh_table_and_indexes() {
        let migrated = Connection::open_in_memory().unwrap();
        migrated
            .execute_batch("CREATE TABLE tasks (id TEXT PRIMARY KEY);")
            .unwrap();
        ensure_task_context_packs_table(&migrated).unwrap();
        ensure_task_context_packs_table(&migrated).unwrap();
        // R1：模拟已运行上一版的数据库，不能因旧索引同名而继续保留错误的唯一约束。
        migrated.execute_batch(
            "DROP INDEX idx_task_context_packs_call;
             CREATE UNIQUE INDEX idx_task_context_packs_call ON task_context_packs(task_id,call_id);"
        ).unwrap();
        ensure_task_context_packs_table(&migrated).unwrap();
        let fresh = Connection::open_in_memory().unwrap();
        fresh
            .execute_batch(crate::models::db::create_tables_sql())
            .unwrap();
        for name in [
            "task_context_packs",
            "idx_task_context_packs_task",
            "idx_task_context_packs_call",
        ] {
            let sql = |conn: &Connection| -> String {
                conn.query_row("SELECT sql FROM sqlite_schema WHERE name=?1", [name], |r| {
                    r.get(0)
                })
                .unwrap()
            };
            assert_eq!(
                normalize_sql(&sql(&migrated)),
                normalize_sql(&sql(&fresh)),
                "新旧库不一致: {name}"
            );
        }
        // 即使表已存在，也要补回缺失的索引，避免重复升级跳过唯一约束。
        migrated
            .execute_batch("DROP INDEX idx_task_context_packs_call;")
            .unwrap();
        ensure_task_context_packs_table(&migrated).unwrap();
        let unique: i64 = migrated.query_row(
            "SELECT \"unique\" FROM pragma_index_list('task_context_packs') WHERE name='idx_task_context_packs_call'",
            [], |r| r.get(0),
        ).unwrap();
        assert_eq!(unique, 1);
    }
}
