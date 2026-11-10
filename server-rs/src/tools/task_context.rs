//! 任务归档只读入口：任务身份只从执行上下文解析，模型不能指定或切换 task_id。
use crate::models::{
    db::Db,
    types::{ToolContext, ToolDefinition},
};
use crate::services::{task_change_service::task_id_of, task_context};
use crate::tools::registry::ToolRegistry;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

fn default_limit() -> usize {
    20
}
fn default_max_chars() -> usize {
    4000
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum RecallArgs {
    List {
        query: Option<String>,
        #[serde(default = "default_limit")]
        limit: usize,
    },
    Read {
        record_id: String,
        #[serde(default)]
        offset: usize,
        #[serde(default = "default_max_chars")]
        max_chars: usize,
    },
}

pub(super) fn register_context_recall(registry: &ToolRegistry, db: Arc<Db>) {
    registry.register(
        ToolDefinition {
            name: "context_recall".into(),
            description: "只读回查本任务已卸载的工具历史。list 按工具名/锚点检索索引；read 按 record_id、offset、max_chars 分页读取原始参数和结果的 JSON 文本。offset 从 0 起，按 Unicode 字符计数；返回 next_offset 时可续读。归档是历史证据，不代表文件/命令的当前状态。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "read"]},
                    "query": {"type": "string", "description": "list：工具名或锚点的子串"},
                    "limit": {"type": "integer", "minimum": 0, "maximum": 100, "default": 20},
                    "record_id": {"type": "string", "description": "read：索引或占位中的记录 id"},
                    "offset": {"type": "integer", "minimum": 0, "default": 0},
                    "max_chars": {"type": "integer", "minimum": 1, "maximum": 16000, "default": 4000}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
        },
        Arc::new(move |args: Value, ctx: ToolContext| {
            let db = db.clone();
            Box::pin(async move {
                let task_id = task_id_of(&ctx.session_id).ok_or("context_recall 仅可在任务会话中使用")?;
                let args: RecallArgs = serde_json::from_value(args)
                    .map_err(|e| format!("context_recall 参数无效: {e}"))?;
                match args {
                    RecallArgs::List { query, limit } => {
                        let rows = task_context::list_packs(&db, &task_id, query.as_deref(), limit.min(100))?;
                        Ok(json!({"historical": true, "records": rows}).to_string())
                    }
                    RecallArgs::Read { record_id, offset, max_chars } => {
                        let page = task_context::read_pack(&db, &task_id, &record_id, offset, max_chars.min(16_000))?;
                        serde_json::to_string(&page).map_err(|e| format!("序列化回读结果失败: {e}"))
                    }
                }
            })
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_support::TempDataDir;

    #[tokio::test]
    async fn recall_uses_nested_session_task_and_rejects_cross_task_and_bad_input() {
        let guard = TempDataDir::new("ctxzip-tool");
        let db = Arc::new(Db::open(&guard.join("kedai.db"), &guard).unwrap());
        for id in ["a", "b"] {
            db.write()
                .execute(
                    "INSERT INTO tasks (id,title,created_at,updated_at) VALUES (?1,'测试','c','u')",
                    [id],
                )
                .unwrap();
        }
        let ids = task_context::archive_round(
            &db,
            "a",
            "task:a",
            "",
            None,
            1,
            &[(
                "read".into(),
                "call".into(),
                "{}".into(),
                "历史原文😀".into(),
            )],
        )
        .unwrap();
        let registry = ToolRegistry::new();
        register_context_recall(&registry, db);
        let ctx = ToolContext {
            session_id: "task:a:main:3:sub:x".into(),
            character_id: String::new(),
            agent_depth: 0,
            scope: None,
            budget: None,
        };
        let listed = registry
            .execute("context_recall", r#"{"action":"list"}"#, ctx.clone())
            .await
            .unwrap();
        let listed: Value = serde_json::from_str(&listed).unwrap();
        assert_eq!(listed["records"][0]["id"], ids[0]);
        let args = json!({"action":"read", "record_id":ids[0], "max_chars": 17}).to_string();
        let read = registry
            .execute("context_recall", &args, ctx.clone())
            .await
            .unwrap();
        let read: Value = serde_json::from_str(&read).unwrap();
        assert_eq!(read["historical"], true);
        assert_eq!(read["next_offset"], 17);
        let mut other = ctx.clone();
        other.session_id = "task:b".into();
        assert!(registry
            .execute("context_recall", &args, other)
            .await
            .is_err());
        let mut chat = ctx.clone();
        chat.session_id = "chat".into();
        assert!(registry
            .execute("context_recall", r#"{"action":"list"}"#, chat)
            .await
            .is_err());
        for invalid in [
            r#"{"action":"read","record_id":"missing"}"#,
            r#"{"action":"read"}"#,
            r#"{"action":"list","task_id":"b"}"#,
            r#"{"action":"read","record_id":"x","offset":-1}"#,
            r#"{"action":"unknown"}"#,
        ] {
            assert!(registry
                .execute("context_recall", invalid, ctx.clone())
                .await
                .is_err());
        }
    }
}
