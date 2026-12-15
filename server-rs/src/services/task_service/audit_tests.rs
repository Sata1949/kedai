#![cfg(test)]

use crate::api::app_state::AppState;
use crate::models::types::{
    TaskApproveExecMode, TaskFollowupMode, TaskRunMode, TaskStatus, TaskStep,
};
use crate::services::task_core::terminal::TaskTerminal;
use crate::services::task_service::TaskService;
use crate::utils::test_support::TempDataDir;
use std::sync::{Arc, Barrier};

fn service() -> (TempDataDir, Arc<TaskService>) {
    let guard = TempDataDir::new("audit-task");
    let mut config = crate::config::test_config();
    config.data_dir = guard.path().to_path_buf();
    config.task_scratch_dir = guard.join("scratch");
    let state = AppState::new(config).unwrap();
    (guard, state.tasks.clone())
}

fn task(svc: &TaskService) -> String {
    svc.create(
        "并发回归",
        None,
        None,
        TaskRunMode::Solo,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap()
    .id
}

// 当前线程运行时在断言前不 poll 后台执行器，避免 mock 提前完成而允许合法重跑。
#[tokio::test(flavor = "current_thread")]
async fn audit_concurrent_starts_claim_exactly_one_run() {
    let (_guard, svc) = service();
    for operation in ["run", "approve", "followup"] {
        for _ in 0..8 {
            let id = task(&svc);
            match operation {
                "approve" => {
                    svc.set_plan(
                        &id,
                        &[TaskStep {
                            name: "步骤".into(),
                            goal: "测试".into(),
                            ..Default::default()
                        }],
                    );
                    svc.set_status(&id, TaskStatus::Planned);
                }
                "followup" => {
                    svc.set_status(&id, TaskStatus::Done);
                }
                _ => {}
            }
            let barrier = Arc::new(Barrier::new(16));
            let handle = tokio::runtime::Handle::current();
            let successes = std::thread::scope(|scope| {
                let joins: Vec<_> = (0..16)
                    .map(|_| {
                        let svc = svc.clone();
                        let id = id.clone();
                        let barrier = barrier.clone();
                        let handle = handle.clone();
                        scope.spawn(move || {
                            let _entered = handle.enter();
                            barrier.wait();
                            match operation {
                                "run" => svc.run(&id),
                                "approve" => {
                                    svc.approve(&id, None, TaskApproveExecMode::ApprovedPlan)
                                }
                                _ => svc.followup(&id, "继续", TaskFollowupMode::Append),
                            }
                            .is_ok()
                        })
                    })
                    .collect();
                joins
                    .into_iter()
                    .map(|j| usize::from(j.join().unwrap()))
                    .sum::<usize>()
            });
            assert_eq!(successes, 1, "{operation} 只能认领一次");
            if operation == "followup" {
                assert_eq!(svc.followup_count(&id), 1, "失败的认领不得追加用户消息");
            }
            svc.stop(&id);
        }
    }
}

#[test]
fn audit_cancelled_complete_keeps_ended_and_token_semantics() {
    let (_guard, svc) = service();
    for (status, cancel_snapshot) in [
        (TaskStatus::Done, true),
        (TaskStatus::Partial, true),
        (TaskStatus::Done, false),
        (TaskStatus::Partial, false),
    ] {
        let id = task(&svc);
        let (cancel, token) = svc.register_cancel(&id);
        svc.set_result_with_error(&id, "停止前成果", TaskStatus::Running, None);
        assert!(svc.stop(&id));
        assert!(svc.is_current_run(&id, token), "stop 不提前移除 token");
        assert!(*cancel.borrow());
        svc.finalize_terminal(
            &id,
            token,
            TaskTerminal::Complete {
                result: "延迟自检后的结果".into(),
                status,
                error: None,
            },
            cancel_snapshot,
        );
        let stored = svc.get(&id).unwrap();
        assert_eq!(stored.status, TaskStatus::Ended);
        assert_eq!(stored.result, "停止前成果");
        assert!(!svc.is_current_run(&id, token));
        assert!(!svc
            .list_task_messages(&id)
            .iter()
            .any(|m| m.kind == "result"));

        let (_, old) = svc.register_cancel(&id);
        let (_, current) = svc.register_cancel(&id);
        svc.set_status(&id, TaskStatus::Running);
        svc.finalize_terminal(
            &id,
            old,
            TaskTerminal::Complete {
                result: "旧轮".into(),
                status,
                error: None,
            },
            true,
        );
        assert_eq!(svc.get(&id).unwrap().status, TaskStatus::Running);
        assert!(svc.is_current_run(&id, current));
        svc.finalize_terminal(
            &id,
            current,
            TaskTerminal::Complete {
                result: "新轮".into(),
                status,
                error: None,
            },
            false,
        );
        assert_eq!(svc.get(&id).unwrap().status, status);
        assert_eq!(svc.get(&id).unwrap().result, "新轮");
    }
}

#[test]
fn audit_replacing_cancel_signals_old_receiver() {
    let (_guard, svc) = service();
    let id = task(&svc);
    let (old_rx, old) = svc.register_cancel(&id);
    let (new_rx, new) = svc.register_cancel(&id);
    assert!(*old_rx.borrow(), "旧轮必须收到取消，不能只丢弃 sender");
    assert!(!*new_rx.borrow());
    svc.remove_cancel_if(&id, old);
    assert!(svc.is_current_run(&id, new));
}

#[test]
fn runtime_probe_cannot_overwrite_a_new_run_or_a_stopped_run() {
    use crate::services::task_core::TaskStore;
    let (_guard, svc) = service();
    let id = task(&svc);
    let (_old_rx, old) = svc.register_cancel(&id);
    let (_new_rx, new) = svc.register_cancel(&id);
    assert!(TaskStore::set_runtime_issues(
        svc.as_ref(),
        &id,
        new,
        &["新轮".into()]
    ));
    assert!(!TaskStore::set_runtime_issues(
        svc.as_ref(),
        &id,
        old,
        &["旧探针".into()]
    ));
    assert_eq!(svc.runtime_issues(&id), vec!["新轮"]);
    svc.stop(&id);
    assert!(!TaskStore::set_runtime_issues(
        svc.as_ref(),
        &id,
        new,
        &["停止后的探针".into()]
    ));
    assert_eq!(svc.runtime_issues(&id), vec!["新轮"]);
}

#[test]
fn plan_chat_claim_waits_for_lifecycle_before_reading_planned() {
    let (_guard, svc) = service();
    let id = task(&svc);
    svc.set_status(&id, TaskStatus::Planned);
    let (_rx, token) = svc.register_cancel(&id);
    let claim = svc.lifecycle.lock().unwrap();
    let (started, ready) = std::sync::mpsc::channel();
    let (polled, progress) = std::sync::mpsc::channel();
    let worker_svc = svc.clone();
    let worker_id = id.clone();
    let worker = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                let mut revision = Box::pin(worker_svc.plan_chat(&worker_id, "修订计划"));
                started.send(()).unwrap();
                let first = futures::poll!(&mut revision);
                polled.send(()).ok();
                match first {
                    std::task::Poll::Ready(result) => result,
                    std::task::Poll::Pending => revision.await,
                }
            })
    });
    ready.recv().unwrap();
    let entered_while_locked = progress
        .recv_timeout(std::time::Duration::from_secs(1))
        .is_ok();
    // 模拟 approve 已在同一临界区完成状态更新；修订不能拿旧 planned 快照起跑。
    svc.set_status(&id, TaskStatus::Planning);
    let kept_token = svc.is_current_run(&id, token);
    drop(claim);
    let result = worker.join().unwrap();
    assert!(!entered_while_locked, "plan_chat 越过了启动认领临界区");
    assert!(kept_token, "plan_chat 替换了批准轮的取消通道");
    assert!(result.is_err());
    assert_eq!(svc.get(&id).unwrap().status, TaskStatus::Planning);
}

/// 批次 7.3 残余：create_task 的 INSERT INTO tasks 与 TaskEventKind::Created 必须同事务落库，
/// 否则事件写入失败会留下无 created 首帧的孤儿任务（导致回放首帧变成 planning seq=1）。
#[test]
fn batch73_create_task_and_created_event_are_atomic() {
    let (_guard, svc) = service();
    {
        let conn = svc.db.write();
        conn.execute_batch(
            "CREATE TRIGGER test_abort_created_event \
             BEFORE INSERT ON task_events WHEN NEW.kind = 'created' \
             BEGIN SELECT RAISE(ABORT, 'injected created failure'); END;",
        )
        .unwrap();
    }
    let failed = svc.create(
        "原子创建失败测试",
        None,
        None,
        TaskRunMode::Solo,
        None,
        None,
        None,
        None,
        None,
    );
    assert!(
        failed.is_err(),
        "created 事件落库失败时 create 必须回滚报错"
    );
    assert!(
        svc.list().is_empty(),
        "created 事件失败后不得留下孤儿任务行"
    );

    {
        let conn = svc.db.write();
        conn.execute_batch("DROP TRIGGER test_abort_created_event;")
            .unwrap();
    }
    let ok = svc
        .create(
            "原子创建成功测试",
            None,
            None,
            TaskRunMode::Solo,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let conn = svc.db.read().unwrap();
    let (events, truncated) = TaskService::scan_events(&conn, &ok.id, 0, 10).unwrap();
    assert!(!truncated);
    assert_eq!(events.len(), 1);
    match &events[0] {
        crate::models::types::SseEvent::Task { seq, kind, .. } => {
            assert_eq!(*seq, Some(1));
            assert_eq!(*kind, Some(crate::models::types::TaskEventKind::Created));
        }
        other => panic!("预期 Task 事件,实际: {other:?}"),
    }
}

/// ENV-4：plan 模式的 status='planned'、result 计划清单与 approval_required 事件必须单事务落库，
/// 消除「status 已是 planned 但 result 仍为空串」的并发读窗。
#[test]
fn env4_planned_mode_run_commits_status_result_and_approval_atomically() {
    use crate::models::types::{SseEvent, TaskEventKind};

    let (_guard, svc) = service();
    let id = task(&svc);
    svc.set_status(&id, TaskStatus::Planning);
    let (_rx, token) = svc.register_cancel(&id);
    let plan_text = "计划已产出,共 1 步:\n1. 甲步:完成任务";

    svc.planned_mode_run(&id, token, plan_text);

    let rec = svc.get(&id).unwrap();
    assert_eq!(
        rec.status,
        TaskStatus::Planned,
        "planned_mode_run 必须同事务将 status 置为 planned"
    );
    assert_eq!(rec.result, plan_text);
    let conn = svc.db.read().unwrap();
    let (events, _) = TaskService::scan_events(&conn, &id, 0, 20).unwrap();
    let pairs: Vec<(Option<TaskEventKind>, Option<TaskStatus>)> = events
        .iter()
        .map(|ev| match ev {
            SseEvent::Task { kind, status, .. } => (*kind, *status),
            other => panic!("预期 Task 事件,实际: {other:?}"),
        })
        .collect();
    assert_eq!(
        pairs.last().and_then(|p| p.0),
        Some(TaskEventKind::ApprovalRequired),
        "approval_required 必须是计划清单与 planned 状态落库后的收尾事件，实际: {pairs:?}"
    );
    let approval_pos = pairs
        .iter()
        .position(|p| p.0 == Some(TaskEventKind::ApprovalRequired))
        .unwrap();
    assert!(
        pairs[..approval_pos]
            .iter()
            .any(|p| p.0 == Some(TaskEventKind::Status) && p.1 == Some(TaskStatus::Planned)),
        "status=planned 事件必须先于 approval_required: {pairs:?}"
    );
}

/// PERF-3：task_service 的高频写库路径（record_trace / set_runtime_issues / set_flow_snapshot 等）
/// 必须经 `Self::blocking` (`park_worker`) 让出 tokio async worker，单 worker 池下写锁争用不得饿死同池任务。
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn perf3_task_write_paths_yield_worker_under_write_lock_contention() {
    use crate::models::types::TaskTraceKind;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let (_guard, svc) = service();
    let id = task(&svc);

    for op in ["record_trace", "set_runtime_issues"] {
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let released_by_tokio = Arc::new(AtomicBool::new(false));
        let holder_db = svc.db.clone();
        let holder = std::thread::spawn(move || {
            let _write_guard = holder_db.write();
            locked_tx.send(()).unwrap();
            // 仅当 tokio 池能调度新任务发信号时才会提前解锁，否则 300ms 超时退出
            let _ = release_rx.recv_timeout(Duration::from_millis(300));
        });
        locked_rx.recv().unwrap();

        let writer_svc = svc.clone();
        let writer_id = id.clone();
        let writer = tokio::spawn(async move {
            started_tx.send(()).unwrap();
            match op {
                "record_trace" => {
                    let _ = writer_svc.record_trace(
                        &writer_id,
                        "agent",
                        None,
                        TaskTraceKind::Reasoning,
                        None,
                        "写锁争用下的轨迹写入",
                    );
                }
                _ => {
                    let _ = writer_svc.set_runtime_issues(&writer_id, &["探针问题".into()]);
                }
            }
        });

        // 等 writer 确实跑进唯一 worker 并进入 db.write() 阻塞点
        started_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(30));

        // 唯有 worker 被让出时，这个 spawned 任务才能在 300ms 窗口内抢到调度并放锁
        let flag = released_by_tokio.clone();
        let releaser = tokio::spawn(async move {
            flag.store(true, Ordering::SeqCst);
            let _ = release_tx.send(());
        });

        holder.join().unwrap();
        let unblocked_in_time = released_by_tokio.load(Ordering::SeqCst);
        writer.await.unwrap();
        releaser.await.unwrap();
        assert!(
            unblocked_in_time,
            "{op} 阻塞了唯一的 tokio worker 线程（未走 Self::blocking，同池任务无法在锁持有期被调度）"
        );
    }
}
