// 角色扮演 Phase 2 端到端集成测试:
// 1. RP Flow 延迟归档在 Finish 之后异步执行(Finish 先于「归档与词条同步中…」到达),
//    且 worldbook_update 写入产生回退快照,调用 undo restore 可准确撤销新建与更新;
// 2. 大纲.md / 人物关系.md 按会话自动隔离(sessions/{sid}/),平行会话互不污染;
// 3. 思考模型流式 reasoning / extra.thinking 持久化与 swipe 还原;
// 4. mvu_vars_position 与 emit_reasoning 默认值校验。
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use kedai_server::models::types::ToolContext;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, OnceLock};
use tower::ServiceExt;

mod common;
use common::{send_json, test_lock};

struct Handles {
    tools: Arc<kedai_server::tools::registry::ToolRegistry>,
    sessions: Arc<kedai_server::services::session_service::SessionService>,
}

fn app_with_handles() -> &'static (axum::Router, Handles) {
    static INSTANCE: OnceLock<(axum::Router, Handles)> = OnceLock::new();
    INSTANCE.get_or_init(|| {
        let holder: Arc<Mutex<Option<Handles>>> = Arc::new(Mutex::new(None));
        let hc = holder.clone();
        let app = kedai_server::build_test_app_configured(move |state| {
            *hc.lock().unwrap() = Some(Handles {
                tools: state.tool_registry.clone(),
                sessions: state.sessions.clone(),
            });
        })
        .expect("构建测试应用失败");
        let h = holder.lock().unwrap().take().unwrap();
        (app, h)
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

async fn sse_events(
    app: &axum::Router,
    sid: &str,
    cid: &str,
    message: &str,
    mode: &str,
) -> Vec<Value> {
    let body = json!({
        "session_id": sid,
        "character_id": cid,
        "message": message,
        "agent_mode": mode,
    });
    let req = Request::builder()
        .method("POST")
        .uri("/api/chat/send")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let raw = String::from_utf8_lossy(&bytes);
    raw.lines()
        .filter_map(|l| l.strip_prefix("data:").map(str::trim))
        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
        .collect()
}

/// Phase 2 默认设置:mvu_vars_position 默认为 user_tail,emit_reasoning 默认为 true。
#[tokio::test]
async fn phase2_default_settings_enable_cache_friendly_mvu_and_reasoning() {
    let _g = test_lock().await;
    let (app, _) = app_with_handles();
    let (status, payload) = send_json(app, "GET", "/api/settings", json!(null)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(payload["mvu_vars_position"], json!("user_tail"));
    assert_eq!(payload["emit_reasoning"], json!(true));
}

/// Phase 2 Block 2:deep 模式归档延后到 Finish 之后异步执行,且 worldbook_update 支持回退快照。
#[tokio::test]
async fn deferred_archive_runs_after_finish_and_worldbook_update_is_undoable() {
    let _g = test_lock().await;
    let (app, _) = app_with_handles();
    let card = json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "name": "异步归档角色",
        "description": "测试异步归档与世界书回退",
        "first_mes": "你好",
        "data": {
            "name": "异步归档角色",
            "description": "测试异步归档与世界书回退",
            "character_book": {
                "entries": [{
                    "id": 0,
                    "comment": "营地状态",
                    "content": "营地风平浪静",
                    "constant": false,
                    "enabled": true,
                    "position": 0,
                    "order": 100,
                    "keys": ["营地"]
                }]
            }
        }
    });
    let cid = upload_card(app, card).await;
    let (s, sess) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": cid }),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let sid = sess["id"].as_str().unwrap().to_string();

    let events = sse_events(
        app,
        &sid,
        &cid,
        "暴风雨袭击了营地。\
         [[reply_if_any:本步指令·草稿|草稿]] [[reply_if_any:本步指令·正文|暴风雨袭来！]]\
         [[reply_if_any:反思纪律|PASS]]\
         [[tool_if:归档与同步|worldbook_update {\"topic\":\"营地\",\"content\":\"营地遭到暴风雨袭击\"}]]",
        "deep",
    )
    .await;

    let finish_idx = events
        .iter()
        .position(|e| e["type"] == "finish")
        .expect("应发出 finish 事件");
    let archive_idx = events
        .iter()
        .position(|e| e["type"] == "step" && e["step"] == "归档与词条同步中…")
        .expect("应发出后台归档步事件");
    assert!(
        finish_idx < archive_idx,
        "Finish({finish_idx}) 必须先于归档步({archive_idx})到达以立即释放前端"
    );

    // 验证 worldbook_update 工具返回已剥离 _undo 且携带 snapshot_id
    let tr = events
        .iter()
        .find(|e| e["type"] == "tool_result" && e["name"] == "worldbook_update")
        .expect("应有 worldbook_update 的 tool_result");
    assert!(
        tr["output"].get("_undo").is_none(),
        "内部 _undo 元数据不得泄露到 SSE"
    );
    let snap_id = tr["snapshot_id"]
        .as_str()
        .expect("worldbook_update 应生成回退 snapshot_id")
        .to_string();

    // 确认世界书已被更新
    let (st, wb) = send_json(
        app,
        "GET",
        &format!("/api/characters/{cid}/world-entries"),
        json!(null),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let content_after = wb["entries"][0]["content"].as_str().unwrap();
    assert!(content_after.contains("营地遭到暴风雨袭击"));

    // 调用回退快照接口 → 精准恢复原内容
    let (st, restored) = send_json(
        app,
        "POST",
        &format!("/api/undo/{snap_id}/restore"),
        json!({}),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "worldbook_update 回退应成功: {restored}"
    );

    let (_, wb_restored) = send_json(
        app,
        "GET",
        &format!("/api/characters/{cid}/world-entries"),
        json!(null),
    )
    .await;
    assert_eq!(
        wb_restored["entries"][0]["content"],
        json!("营地风平浪静"),
        "回退后应恢复原始世界书正文"
    );

    // 蓝灯/新建路径也可通过回退彻底移除新建条目
    let events2 = sse_events(
        app,
        &sid,
        &cid,
        "发现了遗迹入口。\
         [[reply_if_any:本步指令·草稿|草稿2]] [[reply_if_any:本步指令·正文|遗迹现身！]]\
         [[reply_if_any:反思纪律|PASS]]\
         [[tool_if:归档与同步|worldbook_update {\"topic\":\"古代遗迹\",\"content\":\"北坡发现遗迹入口\"}]]",
        "deep",
    )
    .await;
    let tr2 = events2
        .iter()
        .find(|e| e["type"] == "tool_result" && e["name"] == "worldbook_update")
        .expect("新建路径应有 tool_result");
    assert_eq!(tr2["output"]["action"], json!("created"));
    let snap2 = tr2["snapshot_id"].as_str().expect("新建路径应产生回退快照");
    let (_, wb_created) = send_json(
        app,
        "GET",
        &format!("/api/characters/{cid}/world-entries"),
        json!(null),
    )
    .await;
    assert_eq!(wb_created["entries"].as_array().unwrap().len(), 2);

    let (st2, _) = send_json(
        app,
        "POST",
        &format!("/api/undo/{snap2}/restore"),
        json!({}),
    )
    .await;
    assert_eq!(st2, StatusCode::OK);
    let (_, wb_after_delete) = send_json(
        app,
        "GET",
        &format!("/api/characters/{cid}/world-entries"),
        json!(null),
    )
    .await;
    assert_eq!(
        wb_after_delete["entries"].as_array().unwrap().len(),
        1,
        "回退新建的世界书条目后应被删除"
    );
}

/// Phase 2 Block 2:大纲.md / 人物关系.md 在平行会话间自动隔离,互不覆写。
#[tokio::test]
async fn outline_and_relations_files_are_isolated_per_session() {
    let _g = test_lock().await;
    let (app, handles) = app_with_handles();
    let cid = upload_card(
        app,
        json!({ "name": "双线角色", "description": "隔离测试", "first_mes": "你好" }),
    )
    .await;
    let (_, s1) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": cid }),
    )
    .await;
    let (_, s2) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": cid }),
    )
    .await;
    let sid1 = s1["id"].as_str().unwrap().to_string();
    let sid2 = s2["id"].as_str().unwrap().to_string();

    let ctx1 = ToolContext {
        session_id: sid1.clone(),
        character_id: cid.clone(),
        agent_depth: 0,
        scope: None,
        budget: None,
    };
    let ctx2 = ToolContext {
        session_id: sid2.clone(),
        character_id: cid.clone(),
        agent_depth: 0,
        scope: None,
        budget: None,
    };

    // 授权两个会话执行 write 工具(write 为危险工具,默认需显式会话授权)
    for sid in [&sid1, &sid2] {
        let (st, _) = send_json(
            app,
            "POST",
            "/api/agent/tool-permissions",
            json!({ "session_id": sid, "tool": "write", "scope": "session" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    // 会话 1 写入 大纲.md
    let out1 = handles
        .tools
        .execute(
            "write",
            &json!({ "target": "file", "path": "大纲.md", "content": "会话一主线" }).to_string(),
            ctx1.clone(),
        )
        .await
        .unwrap();
    assert!(out1.contains(&format!("sessions/{sid1}/大纲.md")));

    // 会话 2 写入自己的 大纲.md,不会覆写会话 1
    let _ = handles
        .tools
        .execute(
            "write",
            &json!({ "target": "file", "path": "大纲.md", "content": "会话二主线" }).to_string(),
            ctx2.clone(),
        )
        .await
        .unwrap();

    let r1 = handles
        .tools
        .execute(
            "read",
            &json!({ "queries": [{ "type": "file", "name": "大纲.md" }] }).to_string(),
            ctx1,
        )
        .await
        .unwrap();
    let r2 = handles
        .tools
        .execute(
            "read",
            &json!({ "queries": [{ "type": "file", "name": "大纲.md" }] }).to_string(),
            ctx2,
        )
        .await
        .unwrap();
    assert!(r1.contains("会话一主线") && !r1.contains("会话二主线"));
    assert!(r2.contains("会话二主线") && !r2.contains("会话一主线"));
    let _ = &handles.sessions;
}

/// Phase 2 Block 4:swipe 切换准确还原 thinking 并返回 extra。
#[tokio::test]
async fn swipe_restores_thinking_and_returns_extra() {
    let _g = test_lock().await;
    let (app, handles) = app_with_handles();
    let cid = upload_card(
        app,
        json!({ "name": "思考卡", "description": "d", "first_mes": "hi" }),
    )
    .await;
    let (_, s) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": cid }),
    )
    .await;
    let sid = s["id"].as_str().unwrap().to_string();

    let m = handles
        .sessions
        .add_message(
            &sid,
            "assistant",
            "版本二",
            json!({
                "thinking": "第二版思考",
                "swipe_id": 1,
                "swipes": [
                    { "swipe_id": 0, "content": "版本一", "ts": 1, "thinking": "第一版思考" },
                    { "swipe_id": 1, "content": "版本二", "ts": 2, "thinking": "第二版思考" }
                ]
            }),
        )
        .unwrap();

    let (st, res) = send_json(
        app,
        "POST",
        &format!("/api/chat/messages/{}/swipe?session_id={sid}", m.id),
        json!({ "swipe_id": 0 }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res["content"], json!("版本一"));
    assert_eq!(res["extra"]["thinking"], json!("第一版思考"));
}
