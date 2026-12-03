// 角色扮演 Phase 3 后端端到端集成测试:
// 1. Continue 续写(continue_assistant_id):不插新 user、原地拼接正文与 active swipe、
//    清除 truncated/interrupted、锚点互斥 400、非末条 409;
// 2. Fork 分支会话(POST /api/chat/sessions/{id}/fork):按楼层复制历史/摘要/回滚 MVU、生成中 409;
// 3. Rename 会话重命名(PATCH /api/chat/sessions/{id}):更新标题、空标题 400、不存在 404;
// 4. compaction_keep_recent 下限放开到 2 真正生效(不再被 DEFAULT=4 钳死)。
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use kedai_server::agents::engine::AgentEngine;
use kedai_server::services::session_service::SessionService;
use kedai_server::services::settings_service::RuntimeSettings;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::watch;
use tower::ServiceExt;

mod common;
use common::{send_json, test_lock};

struct TestHandles {
    sessions: Arc<SessionService>,
    settings: Arc<Mutex<RuntimeSettings>>,
    engine: Arc<AgentEngine>,
    pending_runs: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
}

fn app_with_state() -> &'static (axum::Router, TestHandles) {
    static INSTANCE: OnceLock<(axum::Router, TestHandles)> = OnceLock::new();
    INSTANCE.get_or_init(|| {
        let holder: Arc<Mutex<Option<TestHandles>>> = Arc::new(Mutex::new(None));
        let holder_c = holder.clone();
        let app = kedai_server::build_test_app_configured(move |state| {
            *holder_c.lock().unwrap() = Some(TestHandles {
                sessions: state.sessions.clone(),
                settings: state.settings.clone(),
                engine: state.engine.clone(),
                pending_runs: state.guards.pending_runs.clone(),
            });
        })
        .expect("构建测试应用失败");
        let handles = holder.lock().unwrap().take().expect("未捕获 TestHandles");
        (app, handles)
    })
}

async fn upload_card(app: &axum::Router, card: Value) -> String {
    let body = format!(
        "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"card.json\"\r\nContent-Type: application/json\r\n\r\n{}\r\n--B--\r\n",
        card
    );
    let req = Request::builder()
        .method("POST")
        .uri("/api/characters/upload")
        .header("content-type", "multipart/form-data; boundary=B")
        .body(Body::from(body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    v["id"].as_str().unwrap().to_string()
}

async fn post_sse(app: &axum::Router, body: Value) -> (StatusCode, String) {
    let req = Request::builder()
        .method("POST")
        .uri("/api/chat/send")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn continue_assistant_appends_in_place_updates_swipe_and_clears_flags() {
    let _guard = test_lock().await;
    let (app, state) = app_with_state();
    let cid = upload_card(
        app,
        json!({
            "name": "ContinueTester",
            "description": "测试续写角色",
            "first_mes": "你好，开始冒险吧。"
        }),
    )
    .await;
    let session = state.sessions.create(&cid, Some("续写会话")).unwrap();
    let u1 = state
        .sessions
        .add_message(&session.id, "user", "讲一个长故事", json!({}))
        .unwrap();
    let a1 = state
        .sessions
        .add_message(
            &session.id,
            "assistant",
            "夜雨拍打着窗棂，",
            json!({
                "truncated": true,
                "interrupted": true,
                "swipe_id": 0,
                "swipes": [{ "swipe_id": 0, "content": "夜雨拍打着窗棂，", "ts": 100 }]
            }),
        )
        .unwrap();

    // 互斥校验: 同时传 continue 与 regenerate → 400
    let (st_conflict_anchors, _) = post_sse(
        app,
        json!({
            "session_id": session.id,
            "continue_assistant_id": a1.id,
            "regenerate_assistant_id": a1.id,
        }),
    )
    .await;
    assert_eq!(st_conflict_anchors, StatusCode::BAD_REQUEST);

    // 锚点非末条 assistant(指向 user) → 409
    let (st_wrong_anchor, _) = post_sse(
        app,
        json!({
            "session_id": session.id,
            "continue_assistant_id": u1.id,
        }),
    )
    .await;
    assert_eq!(st_wrong_anchor, StatusCode::CONFLICT);

    // 合法续写: 空 message 放行,原地拼接
    let (status, sse) = post_sse(
        app,
        json!({
            "session_id": session.id,
            "continue_assistant_id": a1.id,
            "agent_mode": "deep",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "续写应返回 200 SSE: {sse}");
    assert!(
        sse.contains("\"type\":\"finish\""),
        "应包含 finish 事件: {sse}"
    );

    let msgs = state.sessions.get_messages(&session.id);
    assert_eq!(msgs.len(), 2, "续写不得新增 user 或 assistant 消息行");
    let updated = &msgs[1];
    assert_eq!(updated.id, a1.id);
    assert!(
        updated.content.starts_with("夜雨拍打着窗棂，"),
        "续写后必须保留原文前缀: {}",
        updated.content
    );
    assert!(
        updated.content.len() > "夜雨拍打着窗棂，".len(),
        "续写后必须追加新内容: {}",
        updated.content
    );
    assert!(
        updated.extra.get("truncated").is_none(),
        "正常续写完成后应清除 truncated"
    );
    assert!(
        updated.extra.get("interrupted").is_none(),
        "正常续写完成后应清除 interrupted"
    );
    assert_eq!(
        updated.extra["swipes"][0]["content"].as_str(),
        Some(updated.content.as_str()),
        "激活 swipe 应同步更新为合并后正文"
    );
    // Finish SSE 内的 content 亦应是合并后的完整正文(供前端直接校齐)
    assert!(
        sse.contains("夜雨拍打着窗棂，"),
        "Finish SSE content 应包含合并后完整正文"
    );
}

#[tokio::test]
async fn fork_and_rename_session_http_endpoints_work_and_guard_active_runs() {
    let _guard = test_lock().await;
    let (app, state) = app_with_state();
    let cid = upload_card(
        app,
        json!({
            "name": "ForkTester",
            "description": "测试分支角色",
            "first_mes": "序幕"
        }),
    )
    .await;
    let session = state.sessions.create(&cid, Some("原线")).unwrap();
    let m1 = state
        .sessions
        .add_message(
            &session.id,
            "assistant",
            "第一楼",
            json!({"mvu": {"stat_data": {"aff": 10}}}),
        )
        .unwrap();
    let m2 = state
        .sessions
        .add_message(&session.id, "user", "选择A", json!({}))
        .unwrap();
    let _m3 = state
        .sessions
        .add_message(
            &session.id,
            "assistant",
            "坏结局",
            json!({"mvu": {"stat_data": {"aff": -50}}}),
        )
        .unwrap();

    // 1. 重命名
    let (st, v) = send_json(
        app,
        "PATCH",
        &format!("/api/chat/sessions/{}", session.id),
        json!({ "title": "主线·改" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "重命名失败: {v}");
    assert_eq!(v["session"]["title"], "主线·改");

    let (st_empty, _) = send_json(
        app,
        "PATCH",
        &format!("/api/chat/sessions/{}", session.id),
        json!({ "title": "   " }),
    )
    .await;
    assert_eq!(st_empty, StatusCode::BAD_REQUEST);

    // 2. 生成中 fork 返回 409
    {
        let (tx, _rx) = watch::channel(false);
        state
            .pending_runs
            .lock()
            .unwrap()
            .insert(session.id.clone(), tx);
    }
    let (st_busy, _) = send_json(
        app,
        "POST",
        &format!("/api/chat/sessions/{}/fork", session.id),
        json!({ "upto_message_id": m2.id }),
    )
    .await;
    state.pending_runs.lock().unwrap().remove(&session.id);
    assert_eq!(st_busy, StatusCode::CONFLICT);

    // 3. 正常从 m2 分叉(丢掉 m3 的坏结局与 aff=-50)
    let (st_fork, fv) = send_json(
        app,
        "POST",
        &format!("/api/chat/sessions/{}/fork", session.id),
        json!({ "upto_message_id": m2.id }),
    )
    .await;
    assert_eq!(st_fork, StatusCode::OK, "fork 失败: {fv}");
    assert_eq!(fv["message_count"], 2);
    assert_eq!(fv["session"]["title"], "主线·改 (分支)");
    let forked_id = fv["session"]["id"].as_str().unwrap();
    let forked_msgs = state.sessions.get_messages(forked_id);
    assert_eq!(forked_msgs.len(), 2);
    assert_eq!(forked_msgs[0].content, m1.content);
    assert_eq!(forked_msgs[1].content, m2.content);
    assert_eq!(
        state.sessions.load_assistant_vars(forked_id).tree()["aff"],
        10
    );
}

#[tokio::test]
async fn compaction_keep_recent_allows_floor_two() {
    let _guard = test_lock().await;
    let (app, state) = app_with_state();
    let cid = upload_card(
        app,
        json!({
            "name": "CompactFloorTester",
            "description": "测试压缩保留下限",
            "first_mes": "开场"
        }),
    )
    .await;
    let session = state.sessions.create(&cid, Some("压缩下限")).unwrap();
    for i in 1..=3 {
        state
            .sessions
            .add_message(
                &session.id,
                if i % 2 == 1 { "user" } else { "assistant" },
                &format!("第{i}条"),
                json!({}),
            )
            .unwrap();
    }
    let (prev_mode, prev_keep) = {
        let mut s = state.settings.lock().unwrap();
        let prev = (s.compaction_mode.clone(), s.compaction_keep_recent);
        s.compaction_mode = "manual".into();
        s.compaction_keep_recent = 2;
        prev
    };
    let compacted = state.engine.compact_session(&session.id).await;
    {
        let mut s = state.settings.lock().unwrap();
        s.compaction_mode = prev_mode;
        s.compaction_keep_recent = prev_keep;
    }
    assert!(
        compacted.unwrap(),
        "3 条历史 + compaction_keep_recent=2 必须能触发压缩(旧实现被锁死在 4)"
    );
}
