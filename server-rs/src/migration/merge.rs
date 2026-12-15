// 双库合并:schema 一致性比对、按外键依赖序逐表合并、非库文件树与 JSON 配置合并、合并后校验。
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, Transaction};
use serde::Serialize;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use super::backup::snapshot_database;
use super::conflict::{
    collision_path, find_equivalent_key, fresh_primary_key, quote_ident, remap_foreign_keys,
    same_file, scalar_text, select_by_key, value_key,
};
use super::ddl::{
    ensure_agent_subtasks_finished_at_column, ensure_characters_derived_json_column,
    ensure_cu_audit_table, ensure_llm_requests_usage_columns, ensure_memory_entries_pinned_column,
    ensure_skills_progressive_columns, ensure_task_attachments_table,
    ensure_task_context_packs_table, ensure_task_events_table, ensure_task_file_changes_table,
    ensure_task_llm_calls_finish_reason_column, ensure_task_messages_table,
    ensure_task_scan_marks_table, ensure_task_subtasks_finished_at_column, ensure_task_trace_table,
    ensure_tasks_executor_id_column, ensure_tasks_flow_columns, ensure_tasks_runtime_issues_column,
    ensure_tasks_task_mode_column, ensure_tool_calls_snapshot_id_column,
    ensure_undo_snapshots_restore_columns, CONTRACT_CHANGELOG_DDL, KALEIDO_STATE_DDL,
    LLM_REQUESTS_DDL, MEMORY_ENTRIES_DDL, MEMORY_ENTRIES_FTS_DDL, SCOPE_VARIABLES_DDL,
    SESSION_COMPACTIONS_DDL, USER_SCRIPTS_DDL,
};
use super::ddl_task_authorization::ensure_tasks_tool_authorization_column;
use super::ddl_task_cache::ensure_task_llm_calls_cache_columns;
use super::{DATABASE_FILE, SKIPPED_SIDECARS};
use crate::models::db::SCHEMA_VERSION;

#[derive(Debug, Default, Clone, Serialize)]
pub struct MergeReport {
    pub tables: BTreeMap<String, TableReport>,
    pub copied_files: usize,
    pub deduplicated_files: usize,
    pub renamed_files: usize,
    pub settings_conflicts_kept_baseline: usize,
    pub integrity_check: String,
    pub foreign_key_errors: usize,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct TableReport {
    pub baseline: usize,
    pub source: usize,
    pub inserted: usize,
    pub deduplicated: usize,
    pub remapped: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Column {
    pub(super) name: String,
    pub(super) pk_position: i64,
}

#[derive(Debug, Clone)]
pub(super) struct ForeignKey {
    pub(super) from: String,
    pub(super) parent_table: String,
    pub(super) to: String,
}

/// 非外键的**逻辑引用**(UNDOFIX2-L2):列值指向另一表主键,但 schema 刻意不声明
/// `REFERENCES`(undo_snapshots 要能容纳没有 sessions 行的 `task:*` 虚拟会话,
/// 故不能加外键)。合并时它们与真实外键一样必须重映射,否则分叉副本的旧 id 会挂到
/// 基线同名行上,或快照主键被换掉后 `tool_calls.snapshot_id` 指向不存在的快照。
///
/// 元组语义:`(子表, 子表列, 父表, 父表主键列)`。父表必须先于子表合并
/// (见 [`dependency_order`]),否则 `id_maps` 里还没有父表的重映射结果。
pub(super) const LOGICAL_REFERENCES: &[(&str, &str, &str, &str)] = &[
    ("undo_snapshots", "session_id", "sessions", "id"),
    ("tool_calls", "snapshot_id", "undo_snapshots", "id"),
];

/// 该表的逻辑父表(合并顺序约束用)。
fn logical_parents(table: &str) -> Vec<&'static str> {
    LOGICAL_REFERENCES
        .iter()
        .filter(|(child, ..)| *child == table)
        .map(|(_, _, parent, _)| *parent)
        .collect()
}

/// 该表的真实外键 + 逻辑引用(一并交给 `remap_foreign_keys` 重映射)。
fn references_for(table: &str, foreign_keys: &[ForeignKey]) -> Vec<ForeignKey> {
    let mut refs = foreign_keys.to_vec();
    for (child, column, parent_table, parent_column) in LOGICAL_REFERENCES {
        if *child != table {
            continue;
        }
        refs.push(ForeignKey {
            from: column.to_string(),
            parent_table: parent_table.to_string(),
            to: parent_column.to_string(),
        });
    }
    refs
}

pub fn merge_data_dirs(
    baseline_dir: &Path,
    source_dir: &Path,
    work_dir: &Path,
) -> Result<MergeReport, String> {
    if work_dir.exists() {
        fs::remove_dir_all(work_dir).map_err(|e| format!("清理工作目录失败: {e}"))?;
    }
    fs::create_dir_all(work_dir).map_err(|e| format!("创建工作目录失败: {e}"))?;

    let mut initial_report = MergeReport::default();
    copy_non_database_tree(baseline_dir, work_dir, false, &mut initial_report)?;
    let work_db = work_dir.join(DATABASE_FILE);
    snapshot_database(&baseline_dir.join(DATABASE_FILE), &work_db)?;
    let source_snapshot = work_dir.join(".source-snapshot.db");
    snapshot_database(&source_dir.join(DATABASE_FILE), &source_snapshot)?;
    let source_signature = logical_database_signature(&source_snapshot)?;
    rewrite_known_paths(&work_db, baseline_dir, baseline_dir, work_dir)?;
    rewrite_known_paths(&source_snapshot, source_dir, source_dir, work_dir)?;

    let marker = work_dir.join(".kedai-merged-sources.json");
    let mut signatures = read_merge_signatures(&marker)?;
    let mut report = if signatures.contains(&source_signature) {
        report_existing_counts(&work_db)?
    } else {
        let report = merge_databases(&work_db, &source_snapshot)?;
        signatures.insert(source_signature);
        fs::write(
            &marker,
            serde_json::to_vec_pretty(&signatures)
                .map_err(|e| format!("序列化合并来源标记失败: {e}"))?,
        )
        .map_err(|e| format!("写入合并来源标记失败: {e}"))?;
        report
    };
    fs::remove_file(&source_snapshot).map_err(|e| format!("移除临时源快照失败: {e}"))?;
    report.copied_files += initial_report.copied_files;
    copy_non_database_tree(source_dir, work_dir, true, &mut report)?;
    merge_json_configs(baseline_dir, source_dir, work_dir, &mut report)?;
    rewrite_known_paths(&work_db, baseline_dir, source_dir, work_dir)?;
    validate_database(&work_db, &mut report)?;
    Ok(report)
}

fn logical_database_signature(db: &Path) -> Result<String, String> {
    let conn = Connection::open(db).map_err(|e| format!("打开源快照计算签名失败: {e}"))?;
    let schema = schema_map(&conn, "main")?;
    let mut hash = 0xcbf29ce484222325u64;
    for (table, sql) in schema {
        hash_bytes(&mut hash, table.as_bytes());
        hash_bytes(&mut hash, sql.as_bytes());
        let columns = table_columns(&conn, "main", &table)?;
        let names = columns
            .iter()
            .map(|column| quote_ident(&column.name))
            .collect::<Vec<_>>()
            .join(", ");
        let order = columns
            .iter()
            .filter(|column| column.pk_position > 0)
            .map(|column| quote_ident(&column.name))
            .collect::<Vec<_>>();
        let mut query = format!("SELECT {names} FROM {}", quote_ident(&table));
        if !order.is_empty() {
            query.push_str(&format!(" ORDER BY {}", order.join(", ")));
        }
        let mut stmt = conn
            .prepare(&query)
            .map_err(|e| format!("读取表 {table} 计算签名失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                (0..columns.len())
                    .map(|index| row.get::<_, Value>(index))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| format!("遍历表 {table} 计算签名失败: {e}"))?;
        for row in rows {
            for value in row.map_err(|e| format!("读取表 {table} 签名行失败: {e}"))? {
                hash_bytes(&mut hash, value_key(&value).as_bytes());
            }
        }
    }
    Ok(format!("{hash:016x}"))
}

fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn read_merge_signatures(path: &Path) -> Result<HashSet<String>, String> {
    if !path.is_file() {
        return Ok(HashSet::new());
    }
    serde_json::from_slice(&fs::read(path).map_err(|e| format!("读取合并来源标记失败: {e}"))?)
        .map_err(|e| format!("解析合并来源标记失败: {e}"))
}

fn report_existing_counts(db: &Path) -> Result<MergeReport, String> {
    let conn = Connection::open(db).map_err(|e| format!("打开幂等校验数据库失败: {e}"))?;
    let schema = schema_map(&conn, "main")?;
    let mut report = MergeReport::default();
    for table in schema.keys() {
        report.tables.insert(
            table.clone(),
            TableReport {
                baseline: count_rows(&conn, "main", table)?,
                ..TableReport::default()
            },
        );
    }
    Ok(report)
}

fn merge_databases(baseline: &Path, source: &Path) -> Result<MergeReport, String> {
    let mut conn = Connection::open(baseline).map_err(|e| format!("打开工作数据库失败: {e}"))?;
    conn.pragma_update(None, "foreign_keys", "OFF")
        .map_err(|e| format!("关闭合并期外键检查失败: {e}"))?;
    // 合并前对齐 schema:基线库与源快照各补一次 scope_variables DDL(同一文本,
    // 均不带 schema 前缀,保证两侧 sqlite_schema 存储形式一致),避免新旧版本
    // 数据库合并不因新增表报「基线缺少源表/表 schema 冲突」(§4.3)。
    conn.execute_batch(SCOPE_VARIABLES_DDL)
        .map_err(|e| format!("补齐基线库 scope_variables 表失败: {e}"))?;
    conn.execute_batch(USER_SCRIPTS_DDL)
        .map_err(|e| format!("补齐基线库 user_scripts 表失败: {e}"))?;
    conn.execute_batch(SESSION_COMPACTIONS_DDL)
        .map_err(|e| format!("补齐基线库 session_compactions 表失败: {e}"))?;
    conn.execute_batch(LLM_REQUESTS_DDL)
        .map_err(|e| format!("补齐基线库 llm_requests 表失败: {e}"))?;
    // llm_requests usage 缓存列:旧库 ALTER 补齐,保证两侧 schema 一致(比对在 DDL 补齐之后)
    ensure_llm_requests_usage_columns(&conn)
        .map_err(|e| format!("补齐基线库 llm_requests 缓存列失败: {e}"))?;
    // skills 渐进披露列:旧库 ALTER 补齐,保证两侧 schema 一致(比对在 DDL 补齐之后)
    ensure_skills_progressive_columns(&conn)
        .map_err(|e| format!("补齐基线库 skills 渐进披露列失败: {e}"))?;
    // tasks task_mode 列(批次 4 六模式):旧库 ALTER 补齐,保证两侧 schema 一致
    ensure_tasks_task_mode_column(&conn)
        .map_err(|e| format!("补齐基线库 tasks task_mode 列失败: {e}"))?;
    // tasks executor_id 列(执行者库):旧库 ALTER 补齐,保证两侧 schema 一致
    ensure_tasks_executor_id_column(&conn)
        .map_err(|e| format!("补齐基线库 tasks executor_id 列失败: {e}"))?;
    // tasks flow_id/flow_snapshot 列(二维批次 5a 任务绑定流程):旧库 ALTER 补齐
    ensure_tasks_flow_columns(&conn).map_err(|e| format!("补齐基线库 tasks flow 列失败: {e}"))?;
    // tasks runtime_issues 列(SKY-9-L1):旧库 ALTER 补齐,保证两侧 schema 一致
    ensure_tasks_runtime_issues_column(&conn)
        .map_err(|e| format!("补齐基线库 tasks runtime_issues 列失败: {e}"))?;
    // tasks tool_authorization 列(2026-11-06 三档授权):旧库 ALTER 补齐
    ensure_tasks_tool_authorization_column(&conn)
        .map_err(|e| format!("补齐基线库 tasks tool_authorization 列失败: {e}"))?;
    // task_llm_calls finish_reason 列(可观测性问题①):旧库 ALTER 补齐
    ensure_task_llm_calls_finish_reason_column(&conn)
        .map_err(|e| format!("补齐基线库 task_llm_calls finish_reason 列失败: {e}"))?;
    // task_llm_calls prompt 缓存两列(CACHE-TRIM-2):旧库 ALTER 补齐
    ensure_task_llm_calls_cache_columns(&conn)
        .map_err(|e| format!("补齐基线库 task_llm_calls 缓存列失败: {e}"))?;
    // 子任务 finished_at 列(批次 4 终态语义):两张子任务表都要补,漏一张会报「基线缺少列」
    ensure_agent_subtasks_finished_at_column(&conn)
        .map_err(|e| format!("补齐基线库 agent_subtasks finished_at 列失败: {e}"))?;
    ensure_task_subtasks_finished_at_column(&conn)
        .map_err(|e| format!("补齐基线库 task_subtasks finished_at 列失败: {e}"))?;
    conn.execute_batch(CONTRACT_CHANGELOG_DDL)
        .map_err(|e| format!("补齐基线库 contract_changelog 表失败: {e}"))?;
    conn.execute_batch(KALEIDO_STATE_DDL)
        .map_err(|e| format!("补齐基线库 kaleido 契约运行态表失败: {e}"))?;
    conn.execute_batch(MEMORY_ENTRIES_DDL)
        .map_err(|e| format!("补齐基线库 memory_entries 表失败: {e}"))?;
    // 记忆 pinned 列(B2 分层注入)+ FTS 索引:旧库补齐,保证两侧 schema 一致
    // (FTS 虚拟表本身不参与比对,但补齐后主表 trigger 才能同步索引)
    ensure_memory_entries_pinned_column(&conn)
        .map_err(|e| format!("补齐基线库 memory_entries pinned 列失败: {e}"))?;
    conn.execute_batch(MEMORY_ENTRIES_FTS_DDL)
        .map_err(|e| format!("补齐基线库 memory_entries FTS 索引失败: {e}"))?;
    // 任务消息表(批次 R2):旧库缺失才建,保证两侧 schema 一致(比对在 DDL 补齐之后)
    ensure_task_messages_table(&conn)
        .map_err(|e| format!("补齐基线库 task_messages 表失败: {e}"))?;
    // 任务文件变更台账(批次 4):两侧 schema 一致,漏本侧即报「基线缺少表」
    ensure_task_file_changes_table(&conn)
        .map_err(|e| format!("补齐基线库 task_file_changes 表失败: {e}"))?;
    // 任务扫描标记(批次 4b):与上一条同款,两侧各建一次
    ensure_task_scan_marks_table(&conn)
        .map_err(|e| format!("补齐基线库 task_scan_marks 表失败: {e}"))?;
    // 任务事件表(PRODCAP-1):与上两条同款,两侧各建一次(漏一侧即报「缺少表」)
    ensure_task_events_table(&conn).map_err(|e| format!("补齐基线库 task_events 表失败: {e}"))?;
    // 任务轨迹表(TMSHOW-1):与上一条同款,两侧各建一次
    ensure_task_trace_table(&conn).map_err(|e| format!("补齐基线库 task_trace 表失败: {e}"))?;
    ensure_task_context_packs_table(&conn)
        .map_err(|e| format!("补齐基线库 task_context_packs 表失败: {e}"))?;
    // 电脑操作审计表(CU-1):与上两条同款,两侧各建一次
    ensure_cu_audit_table(&conn).map_err(|e| format!("补齐基线库 cu_audit 表失败: {e}"))?;
    // characters derived_json 列(P-11 派生列):旧库 ALTER 补齐,保证两侧 schema 一致;
    // merge_table 按「源表全列」取数,该列缺席会让合并报「基线缺少列」
    ensure_characters_derived_json_column(&conn)
        .map_err(|e| format!("补齐基线库 characters derived_json 列失败: {e}"))?;
    // 回退快照恢复列 + 工具调用快照绑定列(codex 复审 P1-4):旧库合并时两侧都要
    // 先补齐,否则 schema_map 比对报「schema 冲突」或产物缺列(启动迁移覆盖不到
    // merge 直接开 SQLite 的路径);排序索引在第一条 ensure 内一并创建。
    ensure_undo_snapshots_restore_columns(&conn)
        .map_err(|e| format!("补齐基线库 undo_snapshots 恢复列失败: {e}"))?;
    ensure_tool_calls_snapshot_id_column(&conn)
        .map_err(|e| format!("补齐基线库 tool_calls snapshot_id 列失败: {e}"))?;
    // 任务附件表(ATTACH-1):与 task_trace 同款,两侧各建一次(漏一侧即报缺少表)
    ensure_task_attachments_table(&conn)
        .map_err(|e| format!("补齐基线库 task_attachments 表失败: {e}"))?;
    align_schema_version(&conn, "工作库")?;
    // 预补 DDL 完成后把工作库标到当前 schema 版本:合并把两侧结构对齐到当前形态,
    // 版本号必须同步(否则合并产物带着旧版本号,「库比代码新」检测与升级判断失真)。
    let source_conn =
        Connection::open(source).map_err(|e| format!("打开源快照补齐 schema 失败: {e}"))?;
    source_conn
        .execute_batch(SCOPE_VARIABLES_DDL)
        .map_err(|e| format!("补齐源快照 scope_variables 表失败: {e}"))?;
    source_conn
        .execute_batch(USER_SCRIPTS_DDL)
        .map_err(|e| format!("补齐源快照 user_scripts 表失败: {e}"))?;
    source_conn
        .execute_batch(SESSION_COMPACTIONS_DDL)
        .map_err(|e| format!("补齐源快照 session_compactions 表失败: {e}"))?;
    source_conn
        .execute_batch(LLM_REQUESTS_DDL)
        .map_err(|e| format!("补齐源快照 llm_requests 表失败: {e}"))?;
    ensure_llm_requests_usage_columns(&source_conn)
        .map_err(|e| format!("补齐源快照 llm_requests 缓存列失败: {e}"))?;
    ensure_skills_progressive_columns(&source_conn)
        .map_err(|e| format!("补齐源快照 skills 渐进披露列失败: {e}"))?;
    ensure_tasks_task_mode_column(&source_conn)
        .map_err(|e| format!("补齐源快照 tasks task_mode 列失败: {e}"))?;
    // tasks executor_id 列(执行者库):源快照侧同样补齐(与基线侧成对,漏一侧即报缺少列)
    ensure_tasks_executor_id_column(&source_conn)
        .map_err(|e| format!("补齐源快照 tasks executor_id 列失败: {e}"))?;
    // tasks flow_id/flow_snapshot 列(二维批次 5a):源快照侧同样补齐(与基线侧成对)
    ensure_tasks_flow_columns(&source_conn)
        .map_err(|e| format!("补齐源快照 tasks flow 列失败: {e}"))?;
    // tasks runtime_issues 列(SKY-9-L1):源快照侧同样补齐(与基线侧成对)
    ensure_tasks_runtime_issues_column(&source_conn)
        .map_err(|e| format!("补齐源快照 tasks runtime_issues 列失败: {e}"))?;
    // tasks tool_authorization 列(2026-11-06 三档授权):源快照侧同样补齐
    ensure_tasks_tool_authorization_column(&source_conn)
        .map_err(|e| format!("补齐源快照 tasks tool_authorization 列失败: {e}"))?;
    ensure_task_llm_calls_finish_reason_column(&source_conn)
        .map_err(|e| format!("补齐源快照 task_llm_calls finish_reason 列失败: {e}"))?;
    ensure_task_llm_calls_cache_columns(&source_conn)
        .map_err(|e| format!("补齐源快照 task_llm_calls 缓存列失败: {e}"))?;
    ensure_agent_subtasks_finished_at_column(&source_conn)
        .map_err(|e| format!("补齐源快照 agent_subtasks finished_at 列失败: {e}"))?;
    ensure_task_subtasks_finished_at_column(&source_conn)
        .map_err(|e| format!("补齐源快照 task_subtasks finished_at 列失败: {e}"))?;
    source_conn
        .execute_batch(CONTRACT_CHANGELOG_DDL)
        .map_err(|e| format!("补齐源快照 contract_changelog 表失败: {e}"))?;
    source_conn
        .execute_batch(KALEIDO_STATE_DDL)
        .map_err(|e| format!("补齐源快照 kaleido 契约运行态表失败: {e}"))?;
    source_conn
        .execute_batch(MEMORY_ENTRIES_DDL)
        .map_err(|e| format!("补齐源快照 memory_entries 表失败: {e}"))?;
    ensure_memory_entries_pinned_column(&source_conn)
        .map_err(|e| format!("补齐源快照 memory_entries pinned 列失败: {e}"))?;
    source_conn
        .execute_batch(MEMORY_ENTRIES_FTS_DDL)
        .map_err(|e| format!("补齐源快照 memory_entries FTS 索引失败: {e}"))?;
    ensure_task_messages_table(&source_conn)
        .map_err(|e| format!("补齐源快照 task_messages 表失败: {e}"))?;
    // 任务文件变更台账(批次 4):源快照侧同样补齐(与基线侧成对,漏一侧即报缺少表)
    ensure_task_file_changes_table(&source_conn)
        .map_err(|e| format!("补齐源快照 task_file_changes 表失败: {e}"))?;
    // 任务扫描标记(批次 4b):源快照侧同样补齐(与基线侧成对)
    ensure_task_scan_marks_table(&source_conn)
        .map_err(|e| format!("补齐源快照 task_scan_marks 表失败: {e}"))?;
    // 任务事件表(PRODCAP-1):源快照侧同样补齐(与基线侧成对,漏一侧即报缺少表)
    ensure_task_events_table(&source_conn)
        .map_err(|e| format!("补齐源快照 task_events 表失败: {e}"))?;
    // 任务轨迹表(TMSHOW-1):源快照侧同样补齐(与基线侧成对)
    ensure_task_context_packs_table(&source_conn)
        .map_err(|e| format!("补齐源库 task_context_packs 表失败: {e}"))?;
    ensure_task_trace_table(&source_conn)
        .map_err(|e| format!("补齐源快照 task_trace 表失败: {e}"))?;
    // 电脑操作审计表(CU-1):源快照侧同样补齐(与基线侧成对)
    ensure_cu_audit_table(&source_conn).map_err(|e| format!("补齐源快照 cu_audit 表失败: {e}"))?;
    // characters derived_json 列(P-11):源快照侧同样补齐(与基线侧成对,漏一侧即报缺少列)
    ensure_characters_derived_json_column(&source_conn)
        .map_err(|e| format!("补齐源快照 characters derived_json 列失败: {e}"))?;
    // 回退快照恢复列 + 工具调用快照绑定列(codex 复审 P1-4):源快照侧同样补齐(与基线成对)
    ensure_undo_snapshots_restore_columns(&source_conn)
        .map_err(|e| format!("补齐源快照 undo_snapshots 恢复列失败: {e}"))?;
    ensure_tool_calls_snapshot_id_column(&source_conn)
        .map_err(|e| format!("补齐源快照 tool_calls snapshot_id 列失败: {e}"))?;
    // 任务附件表(ATTACH-1):源快照侧同样补齐(与基线侧成对,漏一侧即报缺少表)
    ensure_task_attachments_table(&source_conn)
        .map_err(|e| format!("补齐源快照 task_attachments 表失败: {e}"))?;
    // 源快照同样对齐版本(两侧结构一致才允许合并;版本号也随之一致)
    align_schema_version(&source_conn, "源快照")?;
    drop(source_conn);
    conn.execute(
        "ATTACH DATABASE ?1 AS src",
        [source.to_string_lossy().as_ref()],
    )
    .map_err(|e| format!("附加源快照失败: {e}"))?;

    let baseline_schema = schema_map(&conn, "main")?;
    let source_schema = schema_map(&conn, "src")?;
    for (table, sql) in &source_schema {
        match baseline_schema.get(table) {
            Some(existing) if normalize_sql(existing) != normalize_sql(sql) => {
                return Err(format!(
                    "表 {table} 的 schema 冲突,已停止合并并保留两份原数据"
                ));
            }
            None => {
                return Err(format!("基线缺少源表 {table},已停止合并并保留两份原数据"));
            }
            _ => {}
        }
    }

    let order = dependency_order(&conn, source_schema.keys().cloned().collect())?;
    let tx = conn
        .transaction()
        .map_err(|e| format!("开始合并事务失败: {e}"))?;
    let mut report = MergeReport::default();
    let mut id_maps: HashMap<(String, String), HashMap<String, String>> = HashMap::new();
    for table in order {
        merge_table(&tx, &table, &mut id_maps, &mut report)?;
    }
    // UNDOFIX2-L2:两侧 `seq` 各自从 1 开始,原样搬入会让同会话出现并列值,
    // 令「回退到此处」按 `seq >= target` 界定范围时行为不确定。合并事务内按
    // (会话, created_at, 原 seq, id) 重排为全局唯一递增序列——保留相对顺序,
    // 同时保持「seq 是全局单调序号」这一写入侧不变式。
    renumber_undo_snapshot_seq(&tx)?;
    tx.commit().map_err(|e| format!("提交合并事务失败: {e}"))?;
    conn.execute_batch("DETACH DATABASE src; PRAGMA foreign_keys=ON;")
        .map_err(|e| format!("结束数据库合并失败: {e}"))?;
    Ok(report)
}

/// 合并后按会话重排 `undo_snapshots.seq`(UNDOFIX2-L2)。
///
/// 两侧各自从 1 开始分配 seq,合并后同一会话会出现两个 seq=1、两个 seq=2……
/// `load_restore_batch` 用 `COALESCE(seq, rowid) >= target_seq` 界定「目标及其后续」,
/// 并列值会让回退范围多撤或少撤。这里在合并事务内一次性重排:
/// - 排序键 `(session_id, created_at, 原 seq, id)`:同会话内保持原有相对顺序,
///   跨会话按会话聚合(seq 的语义是全局单调,不必与会话交错);
/// - 重排后仍全局唯一递增,写入侧 `MAX(seq)+1` 的分配逻辑不受影响。
///
/// 表或 `seq` 列不存在(极旧库/该批之前的快照)时直接跳过。
fn renumber_undo_snapshot_seq(tx: &Transaction<'_>) -> Result<(), String> {
    let columns = table_columns(tx, "main", "undo_snapshots")?;
    if columns.is_empty() || !columns.iter().any(|column| column.name == "seq") {
        return Ok(());
    }
    let rows: Vec<(String, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT id, session_id FROM main.undo_snapshots \
                 ORDER BY session_id, created_at, COALESCE(seq, rowid), id",
            )
            .map_err(|e| format!("准备快照重排查询失败: {e}"))?;
        let mapped = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| format!("查询快照重排顺序失败: {e}"))?;
        let mut out = Vec::new();
        for row in mapped {
            out.push(row.map_err(|e| format!("读取快照重排行失败: {e}"))?);
        }
        out
    };
    for (index, (id, _session_id)) in rows.iter().enumerate() {
        tx.execute(
            "UPDATE main.undo_snapshots SET seq = ?1 WHERE id = ?2",
            rusqlite::params![(index + 1) as i64, id],
        )
        .map_err(|e| format!("重排快照序号失败: {e}"))?;
    }
    Ok(())
}

/// 把库的 `PRAGMA user_version` 对齐到 `SCHEMA_VERSION`。/// 合并前两侧都会补跑预补 DDL(schema 对齐到当前形态),版本号必须同步;否则合并
/// 产物带着旧版本号,「库比代码新」检测与后续升级判断都会失真(L18 补齐路径)。
/// 合并期只做对齐,不做降级拒绝——拒绝启动是 `Db::open` 启动路径的职责。
fn align_schema_version(conn: &Connection, side: &str) -> Result<(), String> {
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)
        .map_err(|e| format!("标记{side} schema 版本失败: {e}"))
}

fn merge_table(
    tx: &Transaction<'_>,
    table: &str,
    id_maps: &mut HashMap<(String, String), HashMap<String, String>>,
    report: &mut MergeReport,
) -> Result<(), String> {
    let columns = table_columns(tx, "main", table)?;
    if columns.is_empty() {
        return Ok(());
    }
    // 真实外键 + 非外键逻辑引用一并重映射(UNDOFIX2-L2)
    let references = references_for(table, &foreign_keys(tx, "main", table)?);
    let pk_indices: Vec<usize> = columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| (column.pk_position > 0).then_some(index))
        .collect();
    let quoted_columns = columns
        .iter()
        .map(|column| quote_ident(&column.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut source_stmt = tx
        .prepare(&format!(
            "SELECT {quoted_columns} FROM src.{}",
            quote_ident(table)
        ))
        .map_err(|e| format!("读取源表 {table} 失败: {e}"))?;
    let source_rows = source_stmt
        .query_map([], |row| {
            (0..columns.len())
                .map(|index| row.get::<_, Value>(index))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| format!("遍历源表 {table} 失败: {e}"))?;

    let stats = report.tables.entry(table.to_string()).or_default();
    stats.baseline = count_rows(tx, "main", table)?;
    stats.source = count_rows(tx, "src", table)?;
    for source_row in source_rows {
        let original = source_row.map_err(|e| format!("读取源表 {table} 行失败: {e}"))?;
        let mut row = original.clone();
        remap_foreign_keys(&mut row, &columns, &references, id_maps);

        let existing = if pk_indices.is_empty() {
            None
        } else {
            select_by_key(tx, table, &columns, &pk_indices, &row)?
        };
        if let Some(existing) = existing {
            if existing == row {
                stats.deduplicated += 1;
                continue;
            }
            if pk_indices.len() != 1 {
                if table == "scope_variables" {
                    // 作用域变量按 (scope, scope_id) 复合主键冲突:保守保留基线并跳过,
                    // 与 global_usage 同策略,保证合并幂等且不停止(§4.3)。
                    stats.deduplicated += 1;
                    continue;
                }
                return Err(format!("表 {table} 的复合主键发生内容冲突,已保守停止"));
            }
            let pk_index = pk_indices[0];
            let old_key = value_key(&original[pk_index]);
            if table == "global_usage" {
                // 全局统计无法判断两侧是否有重叠来源,保守保留基线可保证幂等。
                stats.deduplicated += 1;
                continue;
            }
            if let Some(equivalent_key) = find_equivalent_key(tx, table, &columns, pk_index, &row)?
            {
                id_maps
                    .entry((table.to_string(), columns[pk_index].name.clone()))
                    .or_default()
                    .insert(old_key, equivalent_key);
                stats.deduplicated += 1;
                continue;
            }
            row[pk_index] = fresh_primary_key(tx, table, &columns[pk_index], &row[pk_index])?;
            let new_key = scalar_text(&row[pk_index])?;
            id_maps
                .entry((table.to_string(), columns[pk_index].name.clone()))
                .or_default()
                .insert(old_key, new_key);
            stats.remapped += 1;
        }

        let placeholders = (1..=columns.len())
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        tx.execute(
            &format!(
                "INSERT INTO {} ({quoted_columns}) VALUES ({placeholders})",
                quote_ident(table)
            ),
            params_from_iter(row),
        )
        .map_err(|e| format!("插入表 {table} 失败: {e}"))?;
        stats.inserted += 1;
    }
    Ok(())
}

fn schema_map(conn: &Connection, schema: &str) -> Result<BTreeMap<String, String>, String> {
    // FTS5 虚拟表与其影子表不参与合并:旧库无索引表不应报「基线缺少源表」,
    // 且逐行 INSERT 时由主表 trigger 自动同步索引,无需(也不应)按表搬运。
    let skipped = non_mergeable_tables(conn, schema)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT name, sql FROM {schema}.sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
        ))
        .map_err(|e| format!("读取 {schema} schema 失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("遍历 {schema} schema 失败: {e}"))?;
    let all = rows
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()
        .map_err(|e| format!("解析 {schema} schema 失败: {e}"))?;
    Ok(all
        .into_iter()
        .filter(|(name, _)| !skipped.contains(name))
        .collect())
}

/// 列出不应参与合并的表名:虚拟表(virtual)与其影子表(shadow)。
/// 依赖 `PRAGMA table_list`(SQLite 3.37+,bundled 版本满足),按 schema 列过滤;
/// 极旧引擎不支持该 pragma 时返回空集(退化为按建表 SQL 前缀跳过)。
fn non_mergeable_tables(conn: &Connection, schema: &str) -> Result<HashSet<String>, String> {
    let mut stmt = match conn.prepare("PRAGMA table_list") {
        Ok(stmt) => stmt,
        Err(_) => return Ok(HashSet::new()),
    };
    // 列序:schema, name, type, ncol, wr, strict
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| format!("遍历表清单失败: {e}"))?;
    let mut out = HashSet::new();
    for row in rows {
        let (row_schema, name, kind) = row.map_err(|e| format!("解析表清单失败: {e}"))?;
        if row_schema != schema {
            continue;
        }
        if kind.eq_ignore_ascii_case("virtual") || kind.eq_ignore_ascii_case("shadow") {
            out.insert(name);
        }
    }
    Ok(out)
}

/// schema 比对前的 SQL 归一:标点(逗号/括号)两侧空白归一 + 空白折叠 + 小写。
/// 标点归一是为 ALTER TABLE ADD COLUMN 补列后的旧库与新版建表的 sql 兼容——
/// SQLite 追加列时存储为「旧列定义 , 新列…新列定义)」,逗号/右括号前的空白
/// 与新建表「旧列定义,\n新列…新列\n)」不同;把标点独立成 token 后两者一致。
/// (schema sql 的字符串字面量仅见空串默认值 '',不含括号,替换无误伤。)
pub(super) fn normalize_sql(sql: &str) -> String {
    sql.replace(',', " , ")
        .replace('(', " ( ")
        .replace(')', " ) ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn dependency_order(conn: &Connection, tables: Vec<String>) -> Result<Vec<String>, String> {
    let table_set: HashSet<_> = tables.iter().cloned().collect();
    let mut remaining: HashSet<_> = table_set.clone();
    let mut result = Vec::new();
    while !remaining.is_empty() {
        let mut ready = remaining
            .iter()
            .filter(|table| {
                let fk_ready = foreign_keys(conn, "main", table)
                    .map(|keys| {
                        keys.iter().all(|key| {
                            !table_set.contains(&key.parent_table)
                                || key.parent_table == **table
                                || result.contains(&key.parent_table)
                        })
                    })
                    .unwrap_or(false);
                // 逻辑引用同样构成顺序约束(UNDOFIX2-L2):父表必须先合并,否则
                // `id_maps` 里还没有它的重映射结果,子表引用会漏改。
                let logical_ready = logical_parents(table).iter().all(|parent| {
                    !table_set.contains(*parent)
                        || *parent == table.as_str()
                        || result.contains(&parent.to_string())
                });
                fk_ready && logical_ready
            })
            .cloned()
            .collect::<Vec<_>>();
        ready.sort();
        if ready.is_empty() {
            let mut rest = remaining.iter().cloned().collect::<Vec<_>>();
            rest.sort();
            result.extend(rest);
            break;
        }
        for table in ready {
            remaining.remove(&table);
            result.push(table);
        }
    }
    Ok(result)
}

pub(super) fn table_columns(
    conn: &Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<Column>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "PRAGMA {schema}.table_info({})",
            quote_ident(table)
        ))
        .map_err(|e| format!("读取表 {table} 列失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(Column {
                name: row.get(1)?,
                pk_position: row.get(5)?,
            })
        })
        .map_err(|e| format!("遍历表 {table} 列失败: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("解析表 {table} 列失败: {e}"))
}

fn foreign_keys(conn: &Connection, schema: &str, table: &str) -> Result<Vec<ForeignKey>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "PRAGMA {schema}.foreign_key_list({})",
            quote_ident(table)
        ))
        .map_err(|e| format!("读取表 {table} 外键失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ForeignKey {
                parent_table: row.get(2)?,
                from: row.get(3)?,
                to: row.get(4)?,
            })
        })
        .map_err(|e| format!("遍历表 {table} 外键失败: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("解析表 {table} 外键失败: {e}"))
}

fn count_rows(conn: &Connection, schema: &str, table: &str) -> Result<usize, String> {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM {schema}.{}", quote_ident(table)),
        [],
        // rusqlite 0.34 起移除了 usize 的 FromSql 实现;COUNT(*) 恒为 INTEGER,读 i64 后转换
        |row| row.get::<_, i64>(0).map(|n| n as usize),
    )
    .map_err(|e| format!("统计表 {table} 失败: {e}"))
}

fn copy_non_database_tree(
    source: &Path,
    target: &Path,
    merge: bool,
    report: &mut MergeReport,
) -> Result<(), String> {
    for entry in
        fs::read_dir(source).map_err(|e| format!("读取目录 {} 失败: {e}", source.display()))?
    {
        let entry = entry.map_err(|e| format!("读取目录项失败: {e}"))?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if name_text == DATABASE_FILE || SKIPPED_SIDECARS.contains(&name_text.as_ref()) {
            continue;
        }
        let from = entry.path();
        let mut to = target.join(&name);
        if from.is_dir() {
            fs::create_dir_all(&to).map_err(|e| format!("创建目录 {} 失败: {e}", to.display()))?;
            copy_non_database_tree(&from, &to, merge, report)?;
            continue;
        }
        if to.exists() {
            if same_file(&from, &to)? {
                if merge {
                    report.deduplicated_files += 1;
                }
                continue;
            }
            if merge && is_structured_config(&name_text) {
                continue;
            }
            if merge {
                to = collision_path(&to, &from)?;
                report.renamed_files += 1;
            }
        }
        fs::copy(&from, &to).map_err(|e| format!("复制 {} 失败: {e}", from.display()))?;
        report.copied_files += 1;
    }
    Ok(())
}

fn merge_json_configs(
    baseline: &Path,
    source: &Path,
    work: &Path,
    report: &mut MergeReport,
) -> Result<(), String> {
    for name in [
        "settings.json",
        "prompt_floors.json",
        "agent_flows.json",
        "task_executors.json",
        "tool_permissions.json",
        "user_persona.json",
    ] {
        let baseline_file = baseline.join(name);
        let source_file = source.join(name);
        if !source_file.is_file() {
            continue;
        }
        if !baseline_file.is_file() {
            fs::copy(&source_file, work.join(name))
                .map_err(|e| format!("复制配置 {name} 失败: {e}"))?;
            continue;
        }
        let baseline_value: JsonValue = serde_json::from_slice(
            &fs::read(&baseline_file).map_err(|e| format!("读取基线配置 {name} 失败: {e}"))?,
        )
        .map_err(|e| format!("解析基线配置 {name} 失败: {e}"))?;
        let source_value: JsonValue = serde_json::from_slice(
            &fs::read(&source_file).map_err(|e| format!("读取源配置 {name} 失败: {e}"))?,
        )
        .map_err(|e| format!("解析源配置 {name} 失败: {e}"))?;
        let merged = merge_json_values(baseline_value, source_value, report);
        fs::write(
            work.join(name),
            serde_json::to_vec_pretty(&merged)
                .map_err(|e| format!("序列化配置 {name} 失败: {e}"))?,
        )
        .map_err(|e| format!("写入配置 {name} 失败: {e}"))?;
    }
    Ok(())
}

fn merge_json_values(
    baseline: JsonValue,
    source: JsonValue,
    report: &mut MergeReport,
) -> JsonValue {
    match (baseline, source) {
        (JsonValue::Object(mut baseline), JsonValue::Object(source)) => {
            for (key, value) in source {
                match baseline.remove(&key) {
                    Some(existing) => {
                        baseline.insert(key, merge_json_values(existing, value, report));
                    }
                    None => {
                        baseline.insert(key, value);
                    }
                }
            }
            JsonValue::Object(baseline)
        }
        (JsonValue::Array(mut baseline), JsonValue::Array(source)) => {
            for value in source {
                if !baseline.contains(&value) {
                    baseline.push(value);
                }
            }
            JsonValue::Array(baseline)
        }
        (baseline, source) if baseline == source => baseline,
        (baseline, _) => {
            report.settings_conflicts_kept_baseline += 1;
            baseline
        }
    }
}

fn rewrite_known_paths(
    db: &Path,
    baseline: &Path,
    source: &Path,
    work: &Path,
) -> Result<(), String> {
    let conn = Connection::open(db).map_err(|e| format!("打开工作数据库修正路径失败: {e}"))?;
    let columns = table_columns(&conn, "main", "characters")?;
    if !columns.iter().any(|column| column.name == "file_path")
        || !columns.iter().any(|column| column.name == "avatar_path")
    {
        return Ok(());
    }
    for old in [baseline, source] {
        let old = old.to_string_lossy();
        let new = work.to_string_lossy();
        conn.execute(
            "UPDATE characters SET file_path=replace(file_path, ?1, ?2), avatar_path=replace(avatar_path, ?1, ?2) WHERE file_path LIKE ?3 OR avatar_path LIKE ?3",
            rusqlite::params![old.as_ref(), new.as_ref(), format!("{}%", old)],
        )
        .map_err(|e| format!("修正数据库文件路径失败: {e}"))?;
    }
    Ok(())
}

fn validate_database(db: &Path, report: &mut MergeReport) -> Result<(), String> {
    let conn = Connection::open(db).map_err(|e| format!("打开合并数据库校验失败: {e}"))?;
    report.integrity_check = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| format!("integrity_check 失败: {e}"))?;
    if report.integrity_check != "ok" {
        return Err("合并数据库 integrity_check 未通过".into());
    }
    let mut stmt = conn
        .prepare("PRAGMA foreign_key_check")
        .map_err(|e| format!("foreign_key_check 失败: {e}"))?;
    report.foreign_key_errors = stmt
        .query_map([], |_| Ok(()))
        .map_err(|e| format!("读取 foreign_key_check 失败: {e}"))?
        .count();
    if report.foreign_key_errors != 0 {
        return Err(format!(
            "合并数据库存在 {} 个外键错误",
            report.foreign_key_errors
        ));
    }
    Ok(())
}

fn is_structured_config(name: &str) -> bool {
    matches!(
        name,
        "settings.json"
            | "prompt_floors.json"
            | "agent_flows.json"
            | "task_executors.json"
            | "tool_permissions.json"
            | "user_persona.json"
    )
}

/// SDC 批(2026-10-31):合并逻辑引用重映射与 seq 重排的回归网。
/// 声明在 merge 模块下(而非 mod.rs)是为了让 mod.rs 保持在体积基线以内。
#[cfg(test)]
#[path = "sdc_tests.rs"]
mod sdc_tests;
