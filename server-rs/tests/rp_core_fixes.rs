// P0-1 / P0-3 核心集成测试:
// 1. 重生成允许空 message、隔离旧回复上下文、回滚 assistant_vars(不重复累加);
// 2. swipe 切换还原 mvu/status_bar/truncated 并同步 session_assistant_vars,update_message 回写 swipe;
// 3. truncate 清理陈旧 compaction,clear 与 regreet 清理 compaction/vars/assistant_vars/kaleido_state;
// 4. 活跃生成期间 7 个会话变更端点统一返回 409 Conflict。
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use kedai_server::contracts::KaleidoMeta;
use kedai_server::parsing::assistant::AssistantVars;
use kedai_server::services::kaleido_state_service::KaleidoStateService;
use kedai_server::services::session_service::SessionService;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::watch;
use tower::ServiceExt;

mod common;
use common::{send_json, test_lock};

struct TestHandles {
    sessions: Arc<SessionService>,
    kaleido_state: Arc<KaleidoStateService>,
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
                kaleido_state: state.kaleido_state.clone(),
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
async fn regenerate_allows_empty_message_and_rolls_back_assistant_vars() {
    let _guard = test_lock().await;
    let (app, state) = app_with_state();
    let cid = upload_card(
        app,
        json!({
            "spec": "chara_card_v2",
            "spec_version": "2.0",
            "data": {
                "name": "雪芽",
                "description": "测试角色",
                "first_mes": "你好，{{user}}。",
                "character_book": {
                    "entries": [
                        { "id": 1, "comment": "[InitVar]", "content": "{\"affection\": 10}", "enabled": true }
                    ]
                }
            }
        }),
    )
    .await;
    let (_, sess) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": cid }),
    )
    .await;
    let sid = sess["id"].as_str().unwrap().to_string();

    // 无锚点且空消息仍应返回 400
    let (st_empty, _) = post_sse(
        app,
        json!({ "session_id": sid, "character_id": cid, "message": "" }),
    )
    .await;
    assert_eq!(st_empty, StatusCode::BAD_REQUEST);

    // 首轮发送
    let (st, text) = post_sse(
        app,
        json!({ "session_id": sid, "character_id": cid, "message": "初见问候", "agent_mode": "fast" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{text}");
    let msgs = state.sessions.get_messages(&sid);
    assert_eq!(msgs.len(), 3);
    let aid = msgs[2].id;

    // 模拟旧回复把 affection 改成了 25 并挂在旧消息 extra.mvu 与 session_assistant_vars
    state.sessions.update_message_full(
        &sid,
        aid,
        "旧回复正文",
        json!({ "mvu": { "stat_data": { "affection": 25 } }, "status_bar": "好感 25", "truncated": true }),
    );
    state
        .sessions
        .save_assistant_vars(&sid, &AssistantVars::from_value(json!({ "affection": 25 })))
        .unwrap();

    // 以空 message 触发重生成:应自动恢复上一条 user 消息并把变量树回滚至 [InitVar](affection=10)
    let (st2, text2) = post_sse(
        app,
        json!({ "session_id": sid, "character_id": cid, "message": "", "agent_mode": "fast", "regenerate_assistant_id": aid }),
    )
    .await;
    assert_eq!(st2, StatusCode::OK, "重生成应允许空 message: {text2}");
    assert!(text2.contains("\"finish\""), "应正常 finish: {text2}");

    let msgs_after = state.sessions.get_messages(&sid);
    assert_eq!(msgs_after.len(), 3, "重生成不得新增消息行");
    let regen_msg = &msgs_after[2];
    assert_eq!(regen_msg.id, aid);
    let swipes = regen_msg.extra["swipes"].as_array().expect("应有 swipes");
    assert_eq!(swipes.len(), 2);
    assert_eq!(swipes[0]["mvu"]["stat_data"]["affection"], json!(25));
    assert_eq!(swipes[0]["status_bar"], json!("好感 25"));
    assert_eq!(swipes[0]["truncated"], json!(true));
    assert_eq!(
        state
            .sessions
            .load_assistant_vars(&sid)
            .get_value("affection"),
        Some(&json!(10)),
        "重生成不得保留旧回复已变更的 affection=25,应回滚至 InitVar=10"
    );
}

#[tokio::test]
async fn swipe_restores_metadata_syncs_vars_and_update_writes_back_active_swipe() {
    let _guard = test_lock().await;
    let (app, state) = app_with_state();
    let cid = upload_card(
        app,
        json!({ "spec": "chara_card_v2", "name": "C", "description": "d" }),
    )
    .await;
    let (_, sess) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": cid }),
    )
    .await;
    let sid = sess["id"].as_str().unwrap().to_string();

    let msg = state
        .sessions
        .add_message(
            &sid,
            "assistant",
            "版本一",
            json!({
                "swipe_id": 1,
                "mvu": { "stat_data": { "hp": 50 } },
                "status_bar": "HP 50",
                "truncated": true,
                "swipes": [
                    { "swipe_id": 0, "content": "版本零", "ts": 1, "mvu": { "stat_data": { "hp": 100 } }, "status_bar": "HP 100" },
                    { "swipe_id": 1, "content": "版本一", "ts": 2, "mvu": { "stat_data": { "hp": 50 } }, "status_bar": "HP 50", "truncated": true }
                ]
            }),
        )
        .unwrap();

    // 编辑激活 swipe(1),应同步回写 extra.swipes[1].content
    let (st, edited) = send_json(
        app,
        "PUT",
        &format!("/api/chat/messages/{}?session_id={sid}", msg.id),
        json!({ "content": "版本一(已编辑)" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{edited}");
    assert_eq!(
        edited["extra"]["swipes"][1]["content"],
        json!("版本一(已编辑)")
    );

    // 切到 swipe 0:还原 mvu/status_bar、清除 truncated、同步 session_assistant_vars
    let (st0, _) = send_json(
        app,
        "POST",
        &format!("/api/chat/messages/{}/swipe?session_id={sid}", msg.id),
        json!({ "swipe_id": 0 }),
    )
    .await;
    assert_eq!(st0, StatusCode::OK);
    let m0 = state.sessions.get_message(&sid, msg.id).unwrap();
    assert_eq!(m0.content, "版本零");
    assert_eq!(m0.extra["mvu"]["stat_data"]["hp"], json!(100));
    assert_eq!(m0.extra["status_bar"], json!("HP 100"));
    assert!(
        m0.extra.get("truncated").is_none(),
        "swipe 0 无 truncated 应清除"
    );
    assert_eq!(
        state.sessions.load_assistant_vars(&sid).get_value("hp"),
        Some(&json!(100))
    );

    // 切回 swipe 1:保留之前的编辑,还原 hp=50 / status_bar / truncated
    let (st1, _) = send_json(
        app,
        "POST",
        &format!("/api/chat/messages/{}/swipe?session_id={sid}", msg.id),
        json!({ "swipe_id": 1 }),
    )
    .await;
    assert_eq!(st1, StatusCode::OK);
    let m1 = state.sessions.get_message(&sid, msg.id).unwrap();
    assert_eq!(m1.content, "版本一(已编辑)", "切走再切回不得覆盖编辑");
    assert_eq!(m1.extra["mvu"]["stat_data"]["hp"], json!(50));
    assert_eq!(m1.extra["status_bar"], json!("HP 50"));
    assert_eq!(m1.extra["truncated"], json!(true));
    assert_eq!(
        state.sessions.load_assistant_vars(&sid).get_value("hp"),
        Some(&json!(50))
    );
}

#[tokio::test]
async fn truncate_clear_and_regreet_clean_compactions_and_session_state() {
    let _guard = test_lock().await;
    let (app, state) = app_with_state();
    let cid = upload_card(
        app,
        json!({ "spec": "chara_card_v2", "name": "C", "description": "d", "first_mes": "开场0", "alternate_greetings": ["开场1"] }),
    )
    .await;
    let (_, sess) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": cid }),
    )
    .await;
    let sid = sess["id"].as_str().unwrap().to_string();

    let m1 = state.sessions.get_messages(&sid)[0].id;
    let m2 = state
        .sessions
        .add_message(&sid, "user", "u1", json!({}))
        .unwrap()
        .id;
    let m3 = state
        .sessions
        .add_message(&sid, "assistant", "a1", json!({}))
        .unwrap()
        .id;
    state
        .sessions
        .save_compaction(&sid, m1, "早摘要", "m")
        .unwrap();
    state
        .sessions
        .save_compaction(&sid, m2, "含锚点摘要", "m")
        .unwrap();
    state
        .sessions
        .save_compaction(&sid, m3, "更晚摘要", "m")
        .unwrap();

    // truncate anchor=m2:删掉 m3 及 upto >= m2 的陈旧摘要,保留 upto = m1 的早摘要
    let (st, _) = send_json(
        app,
        "POST",
        &format!("/api/chat/sessions/{sid}/truncate"),
        json!({ "anchor_id": m2 }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(state.sessions.get_messages(&sid).len(), 2);
    assert_eq!(
        state.sessions.get_compaction(&sid),
        Some((m1, "早摘要".into()))
    );

    // 写入 session_vars / session_assistant_vars / kaleido_state,验证 clear 全清
    let mut vars = HashMap::new();
    vars.insert("k".into(), "v".into());
    state.sessions.save_session_vars(&sid, &vars);
    state
        .sessions
        .save_assistant_vars(&sid, &AssistantVars::from_value(json!({ "x": 1 })))
        .unwrap();
    state
        .kaleido_state
        .commit_turn(
            &sid,
            1,
            &json!({ "x": 1 }),
            &KaleidoMeta::default(),
            &mut [],
        )
        .unwrap();

    let (st_c, _) = send_json(app, "POST", "/api/chat/clear", json!({ "session_id": sid })).await;
    assert_eq!(st_c, StatusCode::OK);
    assert!(state.sessions.get_messages(&sid).is_empty());
    assert!(state.sessions.get_compaction(&sid).is_none());
    assert!(state.sessions.load_session_vars(&sid).is_empty());
    assert!(state.sessions.load_assistant_vars(&sid).is_empty());
    assert!(state.kaleido_state.load_state(&sid).unwrap().is_none());

    // 再次写入全部状态并调用 regreet:清空伴生状态且播种新开场
    state
        .sessions
        .save_compaction(&sid, 1, "摘要", "m")
        .unwrap();
    state.sessions.save_session_vars(&sid, &vars);
    state
        .sessions
        .save_assistant_vars(&sid, &AssistantVars::from_value(json!({ "y": 2 })))
        .unwrap();
    state
        .kaleido_state
        .commit_turn(
            &sid,
            1,
            &json!({ "y": 2 }),
            &KaleidoMeta::default(),
            &mut [],
        )
        .unwrap();

    let (st_r, _) = send_json(
        app,
        "POST",
        &format!("/api/chat/sessions/{sid}/regreet"),
        json!({ "greeting_index": 1 }),
    )
    .await;
    assert_eq!(st_r, StatusCode::OK);
    let msgs = state.sessions.get_messages(&sid);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].content, "开场1");
    assert!(state.sessions.get_compaction(&sid).is_none());
    assert!(state.sessions.load_session_vars(&sid).is_empty());
    assert!(state.sessions.load_assistant_vars(&sid).is_empty());
    assert!(state.kaleido_state.load_state(&sid).unwrap().is_none());
}

#[tokio::test]
async fn session_mutations_return_409_while_generating() {
    let _guard = test_lock().await;
    let (app, state) = app_with_state();
    let cid = upload_card(
        app,
        json!({ "spec": "chara_card_v2", "name": "C", "description": "d", "first_mes": "hi" }),
    )
    .await;
    let (_, sess) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": cid }),
    )
    .await;
    let sid = sess["id"].as_str().unwrap().to_string();
    let mid = state.sessions.get_messages(&sid)[0].id;

    // 标记会话正在生成(pending_runs)
    let (cancel_tx, _cancel_rx) = tokio::sync::watch::channel(false);
    state
        .pending_runs
        .lock()
        .unwrap()
        .insert(sid.clone(), cancel_tx);

    let cases = [
        (
            "POST",
            format!("/api/chat/sessions/{sid}/regreet"),
            json!({ "greeting_index": 0 }),
        ),
        (
            "PUT",
            format!("/api/chat/messages/{mid}?session_id={sid}"),
            json!({ "content": "x" }),
        ),
        (
            "POST",
            format!("/api/chat/messages/{mid}/swipe?session_id={sid}"),
            json!({ "swipe_id": 0 }),
        ),
        (
            "DELETE",
            format!("/api/chat/messages/{mid}?session_id={sid}"),
            json!({}),
        ),
        (
            "POST",
            "/api/chat/clear".into(),
            json!({ "session_id": sid }),
        ),
        (
            "POST",
            format!("/api/chat/sessions/{sid}/truncate"),
            json!({ "anchor_id": mid }),
        ),
        ("DELETE", format!("/api/chat/sessions/{sid}"), json!({})),
    ];
    for (method, path, body) in cases {
        let (st, res) = send_json(app, method, &path, body).await;
        assert_eq!(
            st,
            StatusCode::CONFLICT,
            "{method} {path} 应返回 409: {res}"
        );
    }

    state.pending_runs.lock().unwrap().remove(&sid);
}
