// RTSPLIT-R1 端到端集成测试:双模式流程作用域(mode_scope)与默认流程隔离。
//
// 独立成文件的原因:本测试需要修改/删空全局流程库(data/agent_flows.json + current_flow_id)
// 以验证「无可用流程时明确 400」分支,独占进程与独立 `%TEMP%\kedai-test-<pid>` 避免污染其它用例。
use axum::http::StatusCode;
use serde_json::{json, Value};
mod common;
use common::{send_json, test_app};

async fn wait_terminal(app: &axum::Router, id: &str) -> (String, Value) {
    common::wait_terminal_with_attempts(app, id, 120).await
}

#[tokio::test]
async fn rtsplit_r1_dual_mode_flow_isolation_end_to_end() {
    let app = test_app();

    // 1) 全新安装初始库:含 builtin-coordination(roleplay)、builtin-task-general(task)、
    //    builtin-research-demo(通用省略序列化),且 current_flow_id 仍指向 builtin-coordination。
    let (status, lib_resp) = send_json(app, "GET", "/api/agent-flows", json!({})).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /api/agent-flows 失败: {lib_resp}"
    );
    assert_eq!(
        lib_resp["library"]["current_flow_id"],
        "builtin-coordination"
    );
    let flows = lib_resp["library"]["flows"].as_array().unwrap();
    let rp = flows
        .iter()
        .find(|f| f["id"] == "builtin-coordination")
        .expect("应含 builtin-coordination");
    let task_builtin = flows
        .iter()
        .find(|f| f["id"] == "builtin-task-general")
        .expect("全新安装应自动注入 builtin-task-general");
    let demo = flows
        .iter()
        .find(|f| f["id"] == "builtin-research-demo")
        .expect("应含 builtin-research-demo");
    assert_eq!(rp["mode_scope"], "roleplay");
    assert_eq!(task_builtin["mode_scope"], "task");
    assert!(
        demo.get("mode_scope").is_none(),
        "通用流程 mode_scope 应省略序列化: {demo}"
    );

    // 2) 全新安装未绑定流程的 custom 任务 → 自动跑 builtin-task-general,绝不跑「起草正文」
    let (status, created) = send_json(
        app,
        "POST",
        "/api/tasks",
        json!({
            "title": "[[reply:任务通用产出]] RTSPLIT-R1 未绑定 custom 任务",
            "task_mode": "custom"
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建未绑定 custom 任务失败: {created}"
    );
    let task_id = created["task"]["id"].as_str().unwrap().to_string();
    let (status, run_resp) =
        send_json(app, "POST", &format!("/api/tasks/{task_id}/run"), json!({})).await;
    assert_eq!(status, StatusCode::OK, "run 失败: {run_resp}");
    let (st, detail) = wait_terminal(app, &task_id).await;
    assert_eq!(st, "done", "未绑定 custom 任务应正常完成: {detail}");
    let plan_nodes: Vec<&str> = detail["task"]["plan"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["node_id"].as_str())
        .collect();
    assert_eq!(
        plan_nodes,
        vec!["execute", "review"],
        "未绑定 custom 任务应执行 builtin-task-general 而非文学创作流程: {detail}"
    );
    let plan_text = serde_json::to_string(&detail["task"]["plan"]).unwrap();
    assert!(
        plan_text.contains("调研与执行") && plan_text.contains("核对与汇总"),
        "任务计划应展示 builtin-task-general 步骤名称: {plan_text}"
    );
    let (_, calls) = send_json(
        app,
        "GET",
        &format!("/api/tasks/{task_id}/calls"),
        json!({}),
    )
    .await;
    let calls_text = serde_json::to_string(&calls).unwrap();
    assert!(
        !calls_text.contains("人称锚定") && !calls_text.contains("起草正文"),
        "任务调用上下文不得泄露角色扮演流程指令: {calls_text}"
    );

    // 3) API 直建 / 改绑 / 对比名单传纯 roleplay 流程 → 400 明确拒绝
    let (status, resp) = send_json(
        app,
        "POST",
        "/api/tasks",
        json!({
            "title": "尝试绑定创作流程",
            "task_mode": "custom",
            "flow_id": "builtin-coordination"
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "应拒绝绑定 roleplay 流程: {resp}"
    );
    assert!(
        resp["error"]
            .as_str()
            .unwrap_or("")
            .contains("仅限角色扮演模式"),
        "{resp}"
    );

    let (status, resp) = send_json(
        app,
        "POST",
        "/api/tasks",
        json!({
            "title": "尝试名单夹带创作流程",
            "task_mode": "custom",
            "flow_ids": ["builtin-coordination"]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "应拒绝名单含 roleplay 流程: {resp}"
    );
    assert!(
        resp["error"]
            .as_str()
            .unwrap_or("")
            .contains("仅限角色扮演模式"),
        "{resp}"
    );

    let (status, resp) = send_json(
        app,
        "POST",
        &format!("/api/tasks/{task_id}/bind"),
        json!({
            "flow_id": "builtin-coordination",
            "flow_ids": []
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "改绑应拒绝 roleplay 流程: {resp}"
    );
    assert!(
        resp["error"]
            .as_str()
            .unwrap_or("")
            .contains("仅限角色扮演模式"),
        "{resp}"
    );

    // 4) 非法 mode_scope 保存 → 400;无 mode_scope 的旧格式通用流程 → 200 且双侧可用
    let (status, resp) = send_json(
        app,
        "PUT",
        "/api/agent-flows",
        json!({
            "config": {
                "id": "",
                "name": "非法作用域",
                "enabled": false,
                "mode_scope": "bogus",
                "steps": []
            }
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "非法 mode_scope 应 400: {resp}"
    );

    let (status, saved_legacy) = send_json(
        app,
        "PUT",
        "/api/agent-flows",
        json!({
            "config": {
                "id": "",
                "name": "旧格式通用流程",
                "enabled": true,
                "steps": [{
                    "id": "s1",
                    "name": "通用步骤",
                    "enabled": true,
                    "goal": "完成用户请求",
                    "action": "direct",
                    "generates": true
                }]
            }
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧格式无 mode_scope 应保存成功: {saved_legacy}"
    );
    let legacy_id = saved_legacy["config"]["id"].as_str().unwrap().to_string();
    assert!(
        saved_legacy["config"].get("mode_scope").is_none(),
        "旧格式无 mode_scope 序列化时应保持省略: {saved_legacy}"
    );
    let (status, _) = send_json(
        app,
        "POST",
        "/api/tasks",
        json!({
            "title": "旧格式流程绑定",
            "task_mode": "custom",
            "flow_id": legacy_id
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "旧格式通用流程应允许绑定任务");

    // 5) 聊天 /api/agent/plan 选中纯 task 流程 → 自动回退 roleplay/all 流程,不跑任务步骤;
    //    删空所有 roleplay/all 流程后只留 builtin-task-general → 400 明确报错
    let (status, _) = send_json(
        app,
        "POST",
        "/api/agent-flows/select",
        json!({ "id": "builtin-task-general" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, plan_resp) = send_json(
        app,
        "POST",
        "/api/agent/plan",
        json!({ "message": "继续剧情", "agent_mode": "custom" }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "选中 task 流程时聊天 plan 应回退 roleplay 流程: {plan_resp}"
    );
    let step_names: Vec<&str> = plan_resp["plan"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert!(
        step_names.contains(&"起草正文") && !step_names.contains(&"调研与执行"),
        "聊天侧应回退到角色扮演流程而非任务流程: {step_names:?}"
    );

    // 删除所有非 task 流程,只保留 builtin-task-general
    for id in [
        "builtin-coordination",
        "builtin-research-demo",
        legacy_id.as_str(),
    ] {
        let (st, del) =
            send_json(app, "DELETE", &format!("/api/agent-flows/{id}"), json!({})).await;
        assert_eq!(st, StatusCode::OK, "删除 {id} 失败: {del}");
    }
    let (status, plan_err) = send_json(
        app,
        "POST",
        "/api/agent/plan",
        json!({ "message": "继续剧情", "agent_mode": "custom" }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "仅剩 task 流程时聊天 plan 应 400: {plan_err}"
    );
    assert!(
        plan_err["error"]
            .as_str()
            .unwrap_or("")
            .contains("仅限任务模式"),
        "{plan_err}"
    );

    // 聊天发送入口(/api/chat/send)同样拒绝纯 task 流程
    let (st_s, sess_resp) = send_json(
        app,
        "POST",
        "/api/chat/sessions",
        json!({ "character_id": "builtin-system", "title": "作用域测试" }),
    )
    .await;
    assert_eq!(st_s, StatusCode::CREATED, "建会话失败: {sess_resp}");
    let sess_id = sess_resp["id"].as_str().unwrap();
    let (status, send_err) = send_json(
        app,
        "POST",
        "/api/chat/send",
        json!({
            "session_id": sess_id,
            "character_id": "builtin-system",
            "message": "你好",
            "agent_mode": "custom"
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "仅剩 task 流程时 /api/chat/send 应 400: {send_err}"
    );
    assert!(
        send_err["error"]
            .as_str()
            .unwrap_or("")
            .contains("仅限任务模式"),
        "{send_err}"
    );
}
