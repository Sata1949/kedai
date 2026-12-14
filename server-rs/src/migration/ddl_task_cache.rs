// 任务 LLM 调用追踪表的 Prompt 缓存列幂等补列（CACHE-TRIM-2，2026-12-13；从 ddl.rs 拆出）。
//
// ddl.rs 已到 1000 行阈值，拆出独立短文件既守住 ratchet，也让任务缓存观测的 schema 变更集中在一处。
use rusqlite::Connection;

/// 为 `task_llm_calls` 补 `prompt_cache_hit_tokens` / `prompt_cache_miss_tokens` 两列
/// （`INTEGER NOT NULL DEFAULT 0`，旧行默认 0 = 未观测，不伪造命中率）。
///
/// 启动时（`Db::open`）与跨库合并前（`merge_databases` 两侧）各执行一次。
/// 列追加在表尾（`finish_reason` 之后），与新版 `CREATE_TABLES` 建表顺序一致（schema 归一化比对依赖）。
pub fn ensure_task_llm_calls_cache_columns(conn: &Connection) -> Result<(), String> {
    let mut existing: Vec<String> = Vec::new();
    {
        let mut stmt = conn
            .prepare("PRAGMA table_info(task_llm_calls)")
            .map_err(|e| format!("读取 task_llm_calls 列失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("遍历 task_llm_calls 列失败: {e}"))?;
        for name in rows.flatten() {
            existing.push(name.to_lowercase());
        }
    }
    // 表不存在（极旧快照/手工建库）时零列返回，交 CREATE_TABLES 或合并期比对负责，不得 ALTER 报错。
    if existing.is_empty() {
        return Ok(());
    }
    for (col, ddl_type) in [
        ("prompt_cache_hit_tokens", "INTEGER NOT NULL DEFAULT 0"),
        ("prompt_cache_miss_tokens", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if existing.iter().any(|c| c == col) {
            continue;
        }
        conn.execute(
            &format!("ALTER TABLE task_llm_calls ADD COLUMN {col} {ddl_type}"),
            [],
        )
        .map_err(|e| format!("为 task_llm_calls 补 {col} 列失败: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::merge::{normalize_sql, table_columns};
    use super::*;

    /// CACHE-TRIM-2:旧版 task_llm_calls（含 finish_reason 但无两列缓存统计）
    /// 补列成功、旧行默认 0、重复执行幂等、空库跳过不报错，且迁移后 schema 与新版一致。
    #[test]
    fn ensure_task_llm_calls_cache_columns_adds_and_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        // 空库无表时跳过不报错
        ensure_task_llm_calls_cache_columns(&conn).unwrap();

        conn.execute_batch(
            "CREATE TABLE tasks (
              id TEXT PRIMARY KEY, title TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending',
              plan TEXT NOT NULL DEFAULT '[]', result TEXT NOT NULL DEFAULT '',
              error TEXT NOT NULL DEFAULT '', character_id TEXT,
              created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE task_llm_calls (
              id                TEXT PRIMARY KEY,
              task_id           TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
              phase             TEXT NOT NULL,
              step_index        INTEGER,
              model             TEXT NOT NULL,
              prompt_summary    TEXT NOT NULL DEFAULT '',
              response_summary  TEXT NOT NULL DEFAULT '',
              prompt_tokens     INTEGER NOT NULL DEFAULT 0,
              completion_tokens INTEGER NOT NULL DEFAULT 0,
              reasoning_tokens  INTEGER NOT NULL DEFAULT 0,
              elapsed_ms        INTEGER NOT NULL DEFAULT 0,
              status            TEXT NOT NULL DEFAULT 'ok',
              created_at        TEXT NOT NULL,
              finish_reason     TEXT NOT NULL DEFAULT ''
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (id, title, created_at, updated_at) VALUES ('t1', '旧任务', 'c', 'u')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_llm_calls (id, task_id, phase, model, created_at) VALUES ('c1', 't1', 'agent', 'm', 'c')",
            [],
        )
        .unwrap();

        ensure_task_llm_calls_cache_columns(&conn).unwrap();
        ensure_task_llm_calls_cache_columns(&conn).unwrap();
        let (hit, miss): (i64, i64) = conn
            .query_row(
                "SELECT prompt_cache_hit_tokens, prompt_cache_miss_tokens FROM task_llm_calls WHERE id = 'c1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((hit, miss), (0, 0), "旧行缓存列应默认 0");

        let cols = table_columns(&conn, "main", "task_llm_calls").unwrap();
        assert_eq!(
            cols.iter()
                .filter(|c| c.name == "prompt_cache_hit_tokens")
                .count(),
            1
        );
        assert_eq!(
            cols.iter()
                .filter(|c| c.name == "prompt_cache_miss_tokens")
                .count(),
            1
        );

        let read_sql = |c: &Connection| {
            let s: String = c
                .query_row(
                    "SELECT sql FROM sqlite_schema WHERE type='table' AND name='task_llm_calls'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            normalize_sql(&s)
        };
        let fresh = Connection::open_in_memory().unwrap();
        fresh
            .execute_batch(crate::models::db::create_tables_sql())
            .unwrap();
        assert_eq!(
            read_sql(&conn),
            read_sql(&fresh),
            "补列后 task_llm_calls schema 应与新建库一致"
        );
    }
}
