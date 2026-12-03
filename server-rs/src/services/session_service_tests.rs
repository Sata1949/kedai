#![cfg(test)]
use super::*;
use crate::models::db::Db;
use crate::utils::test_support::TempDataDir;

/// 返回 (守卫, 服务):解构绑定按**逆序**析构,守卫在前才活到最后(见 test_support 模块头)
fn service() -> (TempDataDir, SessionService) {
    let dir = TempDataDir::new("session");
    let db = Arc::new(Db::open(&dir.join("kedai.db"), &dir).unwrap());
    let svc = SessionService::new(db);
    // llm_requests/session_compactions 均外键引用 sessions,测试需先建 character + session
    {
        let conn = svc.db.write();
        conn.execute(
            "INSERT INTO characters (id, name, chara_name, description, file_path, data_raw, created_at)
             VALUES ('c1', 'c', 'c', '', '', '{}', '')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id, character_id, title, created_at, updated_at)
             VALUES ('s1', 'c1', 't', '', '')",
            [],
        )
        .unwrap();
    }
    (dir, svc)
}

#[test]
fn save_llm_request_persists_payload() {
    let (_dir, svc) = service();
    svc.save_llm_request("s1", "run1", 0, r#"{"role":"system"}"#, "m")
        .unwrap();

    let db = svc.db.clone();
    let conn = db.write();
    let (payload, model): (String, String) = conn
        .query_row(
            "SELECT payload, model FROM llm_requests WHERE session_id='s1' AND seq=0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(payload, r#"{"role":"system"}"#);
    assert_eq!(model, "m");
    drop(conn);
}

#[test]
fn prune_llm_requests_keeps_only_recent() {
    let (_dir, svc) = service();
    // 插入 seq 0..4 共 5 条
    for seq in 0..5 {
        svc.save_llm_request("s1", "run1", seq, "x", "m").unwrap();
    }
    svc.prune_llm_requests("s1", 2).unwrap();

    let db = svc.db.clone();
    let conn = db.write();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM llm_requests WHERE session_id='s1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 2, "应仅保留最近 2 条");
    // 保留的应是 seq 最大的两条(3、4)
    let max_seq: i64 = conn
        .query_row(
            "SELECT MAX(seq) FROM llm_requests WHERE session_id='s1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let min_seq: i64 = conn
        .query_row(
            "SELECT MIN(seq) FROM llm_requests WHERE session_id='s1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(max_seq, 4);
    assert_eq!(min_seq, 3);
    drop(conn);
}

/// 缓存 usage 落库:已有请求快照行(seq 匹配)时 UPDATE 缓存列,payload 不被覆盖
#[test]
fn save_llm_cache_usage_updates_existing_row() {
    let (_dir, svc) = service();
    svc.save_llm_request("s1", "run1", 0, r#"{"role":"system"}"#, "m")
        .unwrap();
    svc.save_llm_cache_usage("s1", "run1", 0, "m", 1000, 200, 700, 300)
        .unwrap();

    let db = svc.db.clone();
    let conn = db.write();
    let (hit, miss, prompt, completion, payload): (i64, i64, i64, i64, String) = conn
        .query_row(
            "SELECT prompt_cache_hit_tokens, prompt_cache_miss_tokens, prompt_tokens, completion_tokens, payload
             FROM llm_requests WHERE session_id='s1' AND run_id='run1' AND seq=0",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!((hit, miss, prompt, completion), (700, 300, 1000, 200));
    assert_eq!(
        payload, r#"{"role":"system"}"#,
        "缓存列更新不应覆盖 payload"
    );
    drop(conn);
}

/// 缓存 usage 落库:快照开关关闭(无既有行)时插入轻量行(payload 为空串),
/// 保证缓存观测数据不依赖 llm_request_log 调试开关
#[test]
fn save_llm_cache_usage_inserts_light_row_when_missing() {
    let (_dir, svc) = service();
    svc.save_llm_cache_usage("s1", "run2", 3, "m", 500, 80, 0, 500)
        .unwrap();

    let db = svc.db.clone();
    let conn = db.write();
    let (hit, miss, payload): (i64, i64, String) = conn
        .query_row(
            "SELECT prompt_cache_hit_tokens, prompt_cache_miss_tokens, payload
             FROM llm_requests WHERE session_id='s1' AND run_id='run2' AND seq=3",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!((hit, miss), (0, 500));
    assert_eq!(payload, "", "无快照开关时应插入轻量行(payload 空)");
    drop(conn);
}

/// 再建一个会话(FK 指向同一 character),供「跨会话不受影响」断言
fn add_second_session(svc: &SessionService) {
    let conn = svc.db.write();
    conn.execute(
        "INSERT INTO sessions (id, character_id, title, created_at, updated_at)
         VALUES ('s2', 'c1', 't2', '', '')",
        [],
    )
    .unwrap();
}

/// 3.1 单条删除:仅该消息的 message 作用域变量被清,同会话其它消息与其它作用域保留
#[test]
fn delete_message_cleans_its_message_scope_variables() {
    let (_dir, svc) = service();
    let m1 = svc
        .add_message("s1", "assistant", "一", serde_json::json!({}))
        .unwrap();
    let m2 = svc
        .add_message("s1", "user", "二", serde_json::json!({}))
        .unwrap();
    svc.save_scope_variables(
        "message",
        &m1.id.to_string(),
        &serde_json::json!({ "好感度": 1 }),
    );
    svc.save_scope_variables(
        "message",
        &m2.id.to_string(),
        &serde_json::json!({ "好感度": 2 }),
    );
    // 同名数据的 chat 作用域:不得被顺手清掉(只清 message)
    svc.save_scope_variables("chat", "s1", &serde_json::json!({ "好感度": 3 }));

    assert!(svc.delete_message("s1", m1.id), "删除应命中一行");
    assert!(
        svc.load_scope_variables("message", &m1.id.to_string())
            .is_none(),
        "被删消息的 message 变量应清理(否则成孤儿)"
    );
    assert_eq!(
        svc.load_scope_variables("message", &m2.id.to_string()),
        Some(serde_json::json!({ "好感度": 2 })),
        "同会话其它消息的变量保留"
    );
    assert_eq!(
        svc.load_scope_variables("chat", "s1"),
        Some(serde_json::json!({ "好感度": 3 })),
        "chat 作用域不受影响"
    );
}

/// 3.1 截断:anchor 之后的消息变量被清,anchor 自身保留
#[test]
fn truncate_messages_after_cleans_later_message_scope_variables() {
    let (_dir, svc) = service();
    let m1 = svc
        .add_message("s1", "assistant", "一", serde_json::json!({}))
        .unwrap();
    let m2 = svc
        .add_message("s1", "user", "二", serde_json::json!({}))
        .unwrap();
    let m3 = svc
        .add_message("s1", "assistant", "三", serde_json::json!({}))
        .unwrap();
    for id in [m1.id, m2.id, m3.id] {
        svc.save_scope_variables(
            "message",
            &id.to_string(),
            &serde_json::json!({ "轮次": id }),
        );
    }

    assert_eq!(
        svc.truncate_messages_after("s1", m1.id),
        2,
        "应删 anchor 之后两条"
    );
    assert!(
        svc.load_scope_variables("message", &m1.id.to_string())
            .is_some(),
        "anchor 自身的变量保留"
    );
    assert!(
        svc.load_scope_variables("message", &m2.id.to_string())
            .is_none(),
        "anchor 之后的消息变量应清理"
    );
    assert!(
        svc.load_scope_variables("message", &m3.id.to_string())
            .is_none(),
        "anchor 之后的消息变量应清理(最末条)"
    );
}

/// 3.1 清空:该会话 message 变量清空,其它会话的 message 变量保留
#[test]
fn clear_messages_cleans_only_that_session_scope_variables() {
    let (_dir, svc) = service();
    add_second_session(&svc);
    let m1 = svc
        .add_message("s1", "assistant", "甲", serde_json::json!({}))
        .unwrap();
    let m2 = svc
        .add_message("s2", "assistant", "乙", serde_json::json!({}))
        .unwrap();
    svc.save_scope_variables(
        "message",
        &m1.id.to_string(),
        &serde_json::json!({ "v": 1 }),
    );
    svc.save_scope_variables(
        "message",
        &m2.id.to_string(),
        &serde_json::json!({ "v": 2 }),
    );

    svc.clear_messages("s1");
    assert!(
        svc.load_scope_variables("message", &m1.id.to_string())
            .is_none(),
        "被清空会话的 message 变量应清理"
    );
    assert_eq!(
        svc.load_scope_variables("message", &m2.id.to_string()),
        Some(serde_json::json!({ "v": 2 })),
        "其它会话的 message 变量不受影响"
    );
}
