// 取消信号与执行 token:NEXT_RUN_TOKEN 自增分配,register_cancel/signal_cancel/
// is_current_run/remove_cancel_if/remove_cancel_entry 管理「任务 id → (取消通道, token)」表,
// 供 stop 取消与「stop 后立即重跑」时区分新旧执行。
// 自 task_service.rs 拆分迁入,纯代码移动,逻辑不变;依赖经 `use super::*` 取自 mod.rs。
use super::*;

/// 每次 run 分配自增 token,识别「同一任务的当前执行」。
static NEXT_RUN_TOKEN: AtomicU64 = AtomicU64::new(1);

impl TaskService {
    // ===== 取消信号 =====

    /// 注册本次执行:总是新建 watch 通道并用新 token 覆盖旧条目(重跑语义),
    /// 覆写前先向旧通道发 `true` 立即通知遗留执行退出(避免旧执行仅因 drop 仍继续跑完改文件)。
    pub(super) fn register_cancel(&self, id: &str) -> (watch::Receiver<bool>, u64) {
        let token = NEXT_RUN_TOKEN.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = watch::channel(false);
        let prev = self
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string(), (tx, token));
        if let Some((old_tx, _)) = prev {
            let _ = old_tx.send(true);
        }
        // 活动心跳起点(提交 3 · D7):本轮执行从此刻起算「活着」,空闲看守据此
        // 不会把刚启动、还没产出任何事件的任务误判为空闲。
        self.touch_activity(id);
        (rx, token)
    }

    /// 原子抢占 run(CAS):仅当任务处于非 planning/running/planned 态时重置并推进为 planning,
    /// 防止并发双击触发双跑。返回 true = 抢占成功;false = 已被并发启动或状态已变更。
    pub(super) fn try_claim_reset_task(&self, id: &str) -> bool {
        crate::utils::blocking::park_worker(|| {
            let conn = self.db.write();
            self.exec_with_event(
                &conn,
                Some(id),
                "UPDATE tasks SET status = 'planning', plan = '[]', result = '', error = '', \
                 runtime_issues = '[]', updated_at = ?1 \
                 WHERE id = ?2 AND status NOT IN ('planning', 'running', 'planned')",
                params![now_iso(), id],
                TaskEventKind::Status,
                None,
                Some(TaskStatus::Planning),
                Some("任务进入规划阶段".into()),
            )
        })
    }

    /// 原子抢占 approve(CAS):仅当任务仍为 planned 时置为 planning 并清空预览 result/runtime_issues。
    pub(super) fn try_claim_approve(&self, id: &str) -> bool {
        crate::utils::blocking::park_worker(|| {
            let conn = self.db.write();
            self.exec_with_event(
                &conn,
                Some(id),
                "UPDATE tasks SET status = 'planning', result = '', runtime_issues = '[]', \
                 updated_at = ?1 WHERE id = ?2 AND status = 'planned'",
                params![now_iso(), id],
                TaskEventKind::Status,
                None,
                Some(TaskStatus::Planning),
                Some("任务状态更新为 planning".into()),
            )
        })
    }

    /// 原子抢占 followup(CAS):仅当任务处于终态(done/partial/error/ended)时推进为 running。
    pub(super) fn try_claim_followup(&self, id: &str) -> bool {
        crate::utils::blocking::park_worker(|| {
            let conn = self.db.write();
            self.exec_with_event(
                &conn,
                Some(id),
                "UPDATE tasks SET status = 'running', runtime_issues = '[]', updated_at = ?1 \
                 WHERE id = ?2 AND status IN ('done', 'partial', 'error', 'ended')",
                params![now_iso(), id],
                TaskEventKind::Status,
                None,
                Some(TaskStatus::Running),
                Some("任务状态更新为 running".into()),
            )
        })
    }

    pub(super) fn signal_cancel(&self, id: &str) {
        if let Some((tx, _)) = self
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
        {
            let _ = tx.send(true);
        }
    }

    /// 指定 token 是否仍是该任务当前的执行(旧执行在重跑后返回 false)。
    pub(super) fn is_current_run(&self, id: &str, token: u64) -> bool {
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|(_, t)| *t == token)
            .unwrap_or(false)
    }

    /// 仅当条目仍归属本次 token 时移除(旧执行不得删掉新执行刚注册的条目)。
    pub(super) fn remove_cancel_if(&self, id: &str, token: u64) {
        let mut cancels = self.cancels.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, t)) = cancels.get(id) {
            if *t == token {
                cancels.remove(id);
            }
        }
    }

    /// 无条件移除条目(仅任务已删除等终态路径使用)。
    pub(super) fn remove_cancel_entry(&self, id: &str) {
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }
}
