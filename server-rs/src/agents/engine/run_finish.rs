// 收尾落库:发送/接收统计(ST-Prompt-Template 兼容)、重生成原地更新(swipes 版本
// 数组)、Token 累计统计落库(record_usage/record_usage_sync)、run 登记表清理
// (finish_run/finish_run_generation)。自 engine/mod.rs 拆分迁入,纯代码移动,逻辑不变。
// 依赖经 `use super::*` 取自 engine/mod.rs(与 executor/mvu 等子模块同一约定)。
use super::*;

impl AgentEngine {
    /// 发送统计(ST-Prompt-Template 兼容):LAST_SEND_TOKENS / LAST_SEND_CHARS 写入会话
    /// 宏变量并落库,供模板 `{{getvar::LAST_SEND_TOKENS}}` 读取。写入宏表而非变量树,
    /// 避免污染 {{format_message_variable}} 的状态输出(原版即「不参与树渲染的特殊变量」)。
    /// 对应 run_body 内「发送统计」段;L2 中层定位:SSE 链路旁路的状态落库封装。
    pub(super) fn record_send_stats(
        &self,
        session_vars: &mut HashMap<String, String>,
        context_tokens: i64,
        send_chars: usize,
        session_id: &str,
    ) {
        session_vars.insert("LAST_SEND_TOKENS".to_string(), context_tokens.to_string());
        session_vars.insert("LAST_SEND_CHARS".to_string(), send_chars.to_string());
        self.sessions.save_session_vars(session_id, session_vars);
    }

    /// 接收统计(ST-Prompt-Template 兼容):LAST_RECEIVE_TOKENS / LAST_RECEIVE_CHARS 写入
    /// 会话宏变量并落库,下一轮模板可用 {{getvar::LAST_RECEIVE_TOKENS}} 读取。
    /// 先重新加载最新宏表再写回,与运行时序保持一致。
    /// 对应 run_body 内「接收统计」段;L2 中层定位:SSE 链路旁路的状态落库封装。
    pub(super) fn record_receive_stats(
        &self,
        session_id: &str,
        completion_tokens: i64,
        clean_content: &str,
    ) {
        let mut vars = self.sessions.load_session_vars(session_id);
        vars.insert(
            "LAST_RECEIVE_TOKENS".to_string(),
            completion_tokens.to_string(),
        );
        vars.insert(
            "LAST_RECEIVE_CHARS".to_string(),
            clean_content.chars().count().to_string(),
        );
        self.sessions.save_session_vars(session_id, &vars);
    }

    /// 为本次 run 装载初始变量树(P0-1):
    /// - 普通生成:直接读 `session_assistant_vars`;
    /// - 重生成(`Some(regen_id)`):回滚到 `m.id < regen_id` 中最近一条含 `extra.mvu.stat_data`
    ///   的消息快照(不存在则返回空树,由 `collect_context` 从 `[InitVar]` 重新初始化),
    ///   防止重生成时基于旧回复已变更过的变量树重复累加好感等数值。
    pub(super) fn load_assistant_vars_for_run(
        &self,
        session_id: &str,
        regenerate_assistant_id: Option<i64>,
    ) -> AssistantVars {
        let Some(regen_id) = regenerate_assistant_id else {
            return self.sessions.load_assistant_vars(session_id);
        };
        let msgs = self.sessions.get_messages(session_id);
        for m in msgs.iter().rev() {
            if m.id >= regen_id {
                continue;
            }
            if let Some(sd) = m
                .extra
                .get("mvu")
                .and_then(|v| v.get("stat_data"))
                .filter(|v| !v.is_null())
            {
                return AssistantVars::from_value(sd.clone());
            }
        }
        AssistantVars::new()
    }

    /// 中断部分产出落库(P0-1 + Phase 3 Continue):先剥离完整或半截未闭合协议标签;
    /// 续写模式追加到原消息末尾防丢原文;重生成模式原地更新;普通模式新增一行。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_interrupted_partial(
        &self,
        session_id: &str,
        regenerate_assistant_id: Option<i64>,
        continue_assistant_id: Option<i64>,
        content: &str,
        thinking: &str,
        custom_vars_snapshot: Option<&Value>,
        total_usage: &TokenUsage,
    ) -> bool {
        let cleaned = strip_protocol_tags_lossy(content);
        let partial = cleaned.trim();
        let thinking = thinking.trim();
        if partial.is_empty() && thinking.is_empty() {
            return false;
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut extra = json!({
            "ts": ts,
            "completion_tokens": total_usage.completion_tokens,
            "total_tokens": total_usage.total_tokens,
            "interrupted": true,
        });
        if !thinking.is_empty() {
            extra["thinking"] = json!(thinking);
        }
        if let Some(tree) = custom_vars_snapshot {
            extra["mvu"] = json!({ "stat_data": tree });
        }
        let res = if let Some(continue_id) = continue_assistant_id {
            self.append_continued_message(
                session_id,
                continue_id,
                partial,
                thinking,
                &mut extra,
                ts,
                true,
            )
            .map(|(rec, _)| rec)
        } else if let Some(regen_id) = regenerate_assistant_id {
            self.upsert_regenerated_message(session_id, regen_id, partial, &mut extra, ts)
        } else {
            self.sessions
                .add_message(session_id, "assistant", partial, extra)
        };
        if let Err(e) = res {
            tracing::warn!(error = e, "中断部分产出落库失败");
        }
        true
    }

    /// Phase 3 Continue:续写收尾原地拼接到原 assistant 消息末尾,合并 thinking、累计 token、
    /// 刷新激活 swipe 快照,清除或保留 truncated/interrupted 标记。返回 `(更新后记录, 合并后全文)`。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn append_continued_message(
        &self,
        session_id: &str,
        continue_id: i64,
        delta_content: &str,
        delta_thinking: &str,
        new_extra: &mut Value,
        ts: i64,
        interrupted: bool,
    ) -> Result<(MessageRecord, String), String> {
        let original = self
            .sessions
            .get_message(session_id, continue_id)
            .ok_or_else(|| "续写锚点消息不存在".to_string())?;
        let merged_content = format!("{}{}", original.content, delta_content);
        let mut extra = original.extra.as_object().cloned().unwrap_or_default();
        extra.insert("ts".into(), json!(ts));
        // 累加 token 用量
        let prev_comp = extra
            .get("completion_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let prev_total = extra
            .get("total_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let add_comp = new_extra
            .get("completion_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let add_total = new_extra
            .get("total_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        extra.insert("completion_tokens".into(), json!(prev_comp + add_comp));
        extra.insert("total_tokens".into(), json!(prev_total + add_total));
        // 合并 thinking
        let prev_thinking = extra
            .get("thinking")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let next_thinking = delta_thinking.trim();
        if !next_thinking.is_empty() {
            let combined = if prev_thinking.is_empty() {
                next_thinking.to_string()
            } else {
                format!("{prev_thinking}\n\n{next_thinking}")
            };
            extra.insert("thinking".into(), json!(combined));
        }
        // 更新 mvu / status_bar / truncated / interrupted / budget_exceeded
        for key in ["mvu", "status_bar", "budget_exceeded"] {
            if let Some(v) = new_extra.get(key).filter(|v| !v.is_null()) {
                extra.insert(key.into(), v.clone());
            }
        }
        if new_extra.get("truncated").and_then(|v| v.as_bool()) == Some(true) {
            extra.insert("truncated".into(), json!(true));
        } else {
            extra.remove("truncated");
        }
        if interrupted {
            extra.insert("interrupted".into(), json!(true));
        } else {
            extra.remove("interrupted");
        }
        let mut final_extra = Value::Object(extra);
        // 若已有 swipes 数组,同步覆写激活项的 content 与元数据快照
        let active_swipe = final_extra
            .get("swipe_id")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize);
        let entry_snapshot =
            build_swipe_entry(active_swipe.unwrap_or(0), &merged_content, &final_extra, ts);
        if let Some(swipes) = final_extra.get_mut("swipes").and_then(|v| v.as_array_mut()) {
            if !swipes.is_empty() {
                let idx = active_swipe
                    .unwrap_or(swipes.len() - 1)
                    .min(swipes.len() - 1);
                let mut updated = entry_snapshot;
                updated["swipe_id"] = json!(idx);
                swipes[idx] = updated;
            }
        }
        *new_extra = final_extra.clone();
        let rec = self
            .sessions
            .update_message_full(session_id, continue_id, &merged_content, final_extra)
            .ok_or_else(|| "续写消息更新失败".to_string())?;
        Ok((rec, merged_content))
    }

    /// 统一收尾落库(continue / regenerate / normal 三路合一)并同步 message 作用域镜像。
    /// 返回最终用于 Finish SSE 与统计的正文(续写模式为合并全文,其余为 clean_content)。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn persist_assistant_output(
        &self,
        req: &AgentRunRequest,
        session_id: &str,
        clean_content: &str,
        default_finish_content: String,
        vars_snapshot: &Option<Value>,
        status_bar: &Option<String>,
        truncated: bool,
        rctx: &mut RunContext<'_>,
    ) -> String {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut extra = json!({
            "ts": ts,
            "completion_tokens": rctx.total_usage.completion_tokens,
            "total_tokens": rctx.total_usage.total_tokens,
        });
        if let Some(tree) = vars_snapshot.clone() {
            extra["mvu"] = json!({ "stat_data": tree });
        }
        if let Some(bar) = status_bar.clone() {
            extra["status_bar"] = json!(bar);
        }
        if !rctx.last_thinking.is_empty() {
            extra["thinking"] = json!(rctx.last_thinking);
        }
        if truncated {
            extra["truncated"] = json!(true);
        }
        if rctx.budget_stopped {
            extra["budget_exceeded"] = json!(true);
        }
        let mut finish_content = default_finish_content;
        let stored = if let Some(continue_id) = req.continue_assistant_id {
            self.append_continued_message(
                session_id,
                continue_id,
                clean_content,
                &rctx.last_thinking,
                &mut extra,
                ts,
                false,
            )
            .map(|(rec, merged)| {
                finish_content = merged;
                rec
            })
        } else if let Some(regenerate_id) = req.regenerate_assistant_id {
            self.upsert_regenerated_message(
                session_id,
                regenerate_id,
                clean_content,
                &mut extra,
                ts,
            )
        } else {
            self.sessions
                .add_message(session_id, "assistant", clean_content, extra.clone())
        };
        match stored {
            Ok(rec) => {
                if let Some(tsv) = vars_snapshot.clone() {
                    rctx.scopes
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .with_scope(
                            crate::parsing::scopes::Scope::Message,
                            &rec.id.to_string(),
                            tsv,
                        );
                }
            }
            Err(e) => {
                tracing::warn!(error = e, "assistant 消息落库失败");
            }
        }
        finish_content
    }

    /// 阶段六 6f + P0-3:重生成时原地更新原 assistant 消息行,不新增行。
    /// 旧内容并入 extra.swipes 版本数组(含激活版本,元素快照 {swipe_id, content, ts, mvu?, status_bar?, truncated?}),
    /// swipe_id 指向新版本;与最后一条版本相同则不重复追加(但刷新元数据保持一致)。
    /// 返回更新后的消息记录;锚点不存在或更新失败返回 Err。
    pub(super) fn upsert_regenerated_message(
        &self,
        session_id: &str,
        regenerate_id: i64,
        content: &str,
        extra: &mut Value,
        ts: i64,
    ) -> Result<MessageRecord, String> {
        let original = self
            .sessions
            .get_message(session_id, regenerate_id)
            .ok_or_else(|| "重生成锚点消息不存在".to_string())?;
        // 已有版本数组则沿用(可能来自更早的重生成),否则以原内容及元数据快照为首版本
        let orig_ts = original
            .extra
            .get("ts")
            .and_then(|v| v.as_i64())
            .unwrap_or(ts);
        let mut swipes: Vec<Value> = match original.extra.get("swipes").and_then(|s| s.as_array()) {
            Some(arr) if !arr.is_empty() => arr.clone(),
            _ => vec![build_swipe_entry(
                0,
                &original.content,
                &original.extra,
                orig_ts,
            )],
        };
        let last_content = swipes
            .last()
            .and_then(|s| s.get("content"))
            .and_then(|c| c.as_str())
            .unwrap_or("");
        if last_content != content {
            swipes.push(build_swipe_entry(swipes.len(), content, extra, ts));
        } else {
            let sid = swipes.len() - 1;
            if let Some(last) = swipes.last_mut() {
                *last = build_swipe_entry(sid, content, extra, ts);
            }
        }
        let swipe_id = swipes.len() - 1;
        extra["swipes"] = json!(swipes);
        extra["swipe_id"] = json!(swipe_id);
        self.sessions
            .update_message_full(session_id, regenerate_id, content, extra.clone())
            .ok_or_else(|| "重生成消息更新失败".to_string())
    }

    /// Token 累计统计落库:会话级 session_usage 累加 + 全局 global_usage 累加,
    /// 与 Node 版 usage 持久化语义一致。
    /// 对应 run_body 内「Token 累计统计」段;L2 中层定位:落库侧的单一职责封装。
    /// 同步 SQLite 写入经 spawn_blocking 挪进阻塞线程池(DB 并发改造),逻辑不变。
    pub(super) async fn record_usage(&self, session_id: &str, total_usage: &TokenUsage) {
        let db = self.db.clone();
        let sid = session_id.to_string();
        let usage = total_usage.clone();
        // 阻塞任务失败(线程池关闭/任务 panic)此前被 `let _ =` 吞掉:用量静默丢失,
        // 调用方无从察觉。改为留痕(不阻断生成收尾;2026-09-13 批次 3.7)。
        if let Err(e) = crate::models::data_activity::spawn_blocking(move || {
            Self::record_usage_sync(&db, &sid, &usage);
        })
        .await
        {
            tracing::warn!(
                session_id,
                error = e.to_string(),
                "Token 用量落库阻塞任务失败"
            );
        }
    }

    /// record_usage 的同步实现(阻塞线程内执行)。
    ///
    /// 两条累加 SQL 必须**同事务**(2026-09-13 批次 3.7):此前各自独立提交且都用
    /// `let _ =` 吞错,第二条(global_usage)失败时会留下「会话用量已加、全局未加」的
    /// 永久偏差,且无任何日志。现在开事务→两条 SQL→commit,任一步失败即回滚并留痕,
    /// 保证会话用量与全局用量始终同进同退。
    fn record_usage_sync(db: &Db, session_id: &str, total_usage: &TokenUsage) {
        let total = total_usage.prompt_tokens + total_usage.completion_tokens;
        let now = crate::models::db::now_iso();
        // transaction() 需要 &mut Connection,故写连接取 mut 守卫
        let mut conn = db.write();
        let tx = match conn.transaction() {
            Ok(tx) => tx,
            Err(e) => {
                tracing::warn!(
                    session_id,
                    error = e.to_string(),
                    "Token 用量落库开启事务失败,本次用量未记录"
                );
                return;
            }
        };
        if let Err(e) = tx.execute(
            "INSERT INTO session_usage (session_id, total_prompt, total_completion, total_tokens, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(session_id) DO UPDATE SET
               total_prompt = total_prompt + ?2,
               total_completion = total_completion + ?3,
               total_tokens = total_tokens + ?4,
               updated_at = ?5",
            rusqlite::params![
                session_id,
                total_usage.prompt_tokens,
                total_usage.completion_tokens,
                total,
                now
            ],
        ) {
            // tx 在此处 drop → 默认回滚行为,不会留下半截用量
            tracing::warn!(
                session_id,
                error = e.to_string(),
                "会话用量写入失败(事务已回滚)"
            );
            return;
        }
        if let Err(e) = tx.execute(
            "UPDATE global_usage SET
               total_prompt = total_prompt + ?1,
               total_completion = total_completion + ?2,
               total_tokens = total_tokens + ?3,
               updated_at = ?4
             WHERE id = 1",
            rusqlite::params![
                total_usage.prompt_tokens,
                total_usage.completion_tokens,
                total,
                now
            ],
        ) {
            tracing::warn!(
                session_id,
                error = e.to_string(),
                "全局用量写入失败(事务已回滚)"
            );
            return;
        }
        if let Err(e) = tx.commit() {
            tracing::warn!(
                session_id,
                error = e.to_string(),
                "Token 用量落库提交失败(事务已回滚)"
            );
        }
    }

    pub(super) fn finish_run(&self, session_id: &str, run_id: uuid::Uuid) {
        finish_run_generation(
            &mut self.runs.lock().unwrap_or_else(|e| e.into_inner()),
            session_id,
            run_id,
        );
    }
}

/// 构造单个 swipe 快照条目:除 content/ts 外,一并快照 mvu/status_bar/truncated 供切换还原。
pub(super) fn build_swipe_entry(
    swipe_id: usize,
    content: &str,
    src_extra: &Value,
    ts: i64,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("swipe_id".into(), json!(swipe_id));
    obj.insert("content".into(), json!(content));
    obj.insert("ts".into(), json!(ts));
    for key in ["mvu", "status_bar", "truncated", "thinking"] {
        if let Some(val) = src_extra.get(key).filter(|v| !v.is_null()) {
            obj.insert(key.into(), val.clone());
        }
    }
    Value::Object(obj)
}

/// 剥离完整及截断/未闭合的 `<UpdateVariable>` 与 `<StatusBar>` 协议标签(中断保存兜底)。
pub(super) fn strip_protocol_tags_lossy(text: &str) -> String {
    static UNCLOSED_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let (after_uv, _) = parse_update_variable(text);
    let after_sb = strip_status_bar_tag(&after_uv);
    let re = UNCLOSED_RE.get_or_init(|| {
        regex::Regex::new(r"(?is)<\s*(?:UpdateVariable|StatusBar)\b[\s\S]*$")
            .expect("未闭合协议标签正则为常量")
    });
    re.replace(&after_sb, "").trim().to_string()
}

// finish_run 的纯函数内核;pub(super) 供 engine/mod.rs 的 run_generation_tests 复用
pub(super) fn finish_run_generation(
    runs: &mut HashMap<String, RunHandle>,
    session_id: &str,
    run_id: uuid::Uuid,
) {
    if runs.get(session_id).is_some_and(|run| run.run_id == run_id) {
        runs.remove(session_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::db::Db;
    use crate::models::types::TokenUsage;
    use crate::utils::test_support::TempDataDir;

    /// 临时库:预置 characters + sessions(session_usage 有 FK 约束,必须先有会话行)。
    /// 返回 (守卫, 库):解构绑定按**逆序**析构,守卫在前才活到最后(见 test_support 模块头)
    fn test_db(tag: &str) -> (TempDataDir, Db) {
        let dir = TempDataDir::new(&format!("usage-{tag}"));
        let db = Db::open(&dir.join("kedai.db"), &dir).unwrap();
        {
            let conn = db.write();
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
        (dir, db)
    }

    /// 失败回滚(2026-09-13 批次 3.7):第二条 SQL(global_usage)失败时,
    /// session_usage 不得新增行——此前两条独立提交 + `let _ =` 吞错会留下
    /// 「会话已加、全局未加/半截」的不可观测偏差。
    /// 制造失败的方式:删掉 global_usage 表(UPDATE 必然报 no such table)。
    #[test]
    fn record_usage_sync_rolls_back_when_global_update_fails() {
        let (_dir, db) = test_db("rollback");
        {
            let conn = db.write();
            conn.execute_batch("DROP TABLE global_usage").unwrap();
        }
        let usage = TokenUsage {
            prompt_tokens: 10,
            completion_tokens: 5,
            ..Default::default()
        };
        AgentEngine::record_usage_sync(&db, "s1", &usage);

        let conn = db.write();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_usage WHERE session_id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            n, 0,
            "global_usage 写入失败 → session_usage 必须一并回滚,不得留半截用量"
        );
        drop(conn);
    }

    /// 成功路径一致性:连续两次落库后 session_usage 与 global_usage 累加值相等
    #[test]
    fn record_usage_sync_keeps_session_and_global_in_step() {
        let (_dir, db) = test_db("ok");
        let usage = TokenUsage {
            prompt_tokens: 12,
            completion_tokens: 8,
            ..Default::default()
        };
        AgentEngine::record_usage_sync(&db, "s1", &usage);
        AgentEngine::record_usage_sync(&db, "s1", &usage);

        let conn = db.write();
        let s: (i64, i64, i64) = conn
            .query_row(
                "SELECT total_prompt, total_completion, total_tokens FROM session_usage WHERE session_id = 's1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let g: (i64, i64, i64) = conn
            .query_row(
                "SELECT total_prompt, total_completion, total_tokens FROM global_usage WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(s, (24, 16, 40), "两次累加后的会话用量");
        assert_eq!(g, (24, 16, 40), "全局用量与会话用量同进同退");
        drop(conn);
    }

    /// P0-1:中断剥离同时清除完整与截断/未闭合的 UpdateVariable / StatusBar 标签
    #[test]
    fn strip_protocol_tags_lossy_handles_complete_and_unclosed_tags() {
        assert_eq!(
            strip_protocol_tags_lossy("正文A<UpdateVariable>_.set('a',1,2)</UpdateVariable>正文B"),
            "正文A正文B"
        );
        assert_eq!(
            strip_protocol_tags_lossy("正文<UpdateVariable>_.set('aff', 10, 20"),
            "正文"
        );
        assert_eq!(strip_protocol_tags_lossy("正文<StatusBar>HP: 80"), "正文");
        assert_eq!(strip_protocol_tags_lossy("正文<UpdateVariable"), "正文");
        assert_eq!(strip_protocol_tags_lossy("<StatusBar>仅状态栏未闭合"), "");
    }

    /// P0-3:build_swipe_entry 快照 mvu / status_bar / truncated
    #[test]
    fn build_swipe_entry_snapshots_metadata() {
        let extra = json!({
            "mvu": { "stat_data": { "hp": 80 } },
            "status_bar": "HP 80",
            "truncated": true,
            "other": "ignored"
        });
        let entry = build_swipe_entry(1, "新版正文", &extra, 12345);
        assert_eq!(entry["swipe_id"], 1);
        assert_eq!(entry["content"], "新版正文");
        assert_eq!(entry["ts"], 12345);
        assert_eq!(entry["mvu"]["stat_data"]["hp"], 80);
        assert_eq!(entry["status_bar"], "HP 80");
        assert_eq!(entry["truncated"], true);
        assert!(entry.get("other").is_none());
    }
}
