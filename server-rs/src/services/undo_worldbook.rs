// 世界书更新(worldbook_update)的回退快照构装、预检与逆操作(自 undo_service.rs 拆分以守基线)。
// - updated:恢复命中条目的原始内容(原子采集自 worldbook_update 写锁闭包)
// - created:从独立世界书或角色卡内嵌 character_book 中移除新建的绿灯条目(幂等)
use crate::models::db::{now_iso, Db};
use crate::services::world_book_service::WorldBookService;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::{truncate_chars, MAX_SNAPSHOT_FILE_BYTES};

/// 执行前暂存占位负载(此时尚未命中具体世界书/条目,commit 阶段按工具输出回填)。
pub(super) fn build_payload(args: &Value) -> Option<(Value, String)> {
    let topic = args.get("topic").and_then(Value::as_str)?.trim();
    let content = args.get("content").and_then(Value::as_str)?.trim();
    if topic.is_empty() || content.is_empty() {
        return None;
    }
    let label = format!("更新世界书 {}", truncate_chars(topic, 24));
    Some((json!({ "kind": "worldbook_update" }), label))
}

/// commit 阶段补记真实写入目标与逆操作数据;skipped/error 返回 false(丢弃快照不落库)。
pub(super) fn finalize_payload(payload: &mut Value, label: &mut String, tool_output: &str) -> bool {
    let Ok(out) = serde_json::from_str::<Value>(tool_output) else {
        return false;
    };
    if out.get("error").is_some() {
        return false;
    }
    let action = out.get("action").and_then(Value::as_str).unwrap_or("");
    if action != "updated" && action != "created" {
        return false;
    }
    let Some(entry_id) = out.get("entry_id").and_then(Value::as_i64) else {
        return false;
    };
    let Some(meta) = out.get("_undo").and_then(Value::as_object) else {
        return false;
    };
    let Some(target_kind) = meta.get("target_kind").and_then(Value::as_str) else {
        return false;
    };
    let Some(target_id) = meta.get("target_id").and_then(Value::as_str) else {
        return false;
    };
    let comment = out.get("comment").and_then(Value::as_str).unwrap_or("");
    payload["target_kind"] = json!(target_kind);
    payload["target_id"] = json!(target_id);
    payload["entry_id"] = json!(entry_id);
    if action == "updated" {
        payload["op"] = json!("restore_content");
        let old = meta.get("old_content").and_then(Value::as_str);
        match old {
            Some(s) if s.len() <= MAX_SNAPSHOT_FILE_BYTES => {
                payload["old_content"] = json!(s);
                payload["truncated"] = json!(false);
            }
            Some(_) => {
                payload["old_content"] = Value::Null;
                payload["truncated"] = json!(true);
            }
            None => return false,
        }
        if !comment.is_empty() {
            *label = format!("更新世界书条目 {}", truncate_chars(comment, 24));
        }
    } else {
        payload["op"] = json!("delete_entry");
        if !comment.is_empty() {
            *label = format!("新建世界书条目 {}", truncate_chars(comment, 24));
        }
    }
    true
}

/// 恢复前预检:字段类型与截断标记必须齐备。
pub(super) fn precheck(snapshot_id: &str, payload: &Value) -> Result<(), String> {
    let op = payload
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("快照 {snapshot_id} 缺世界书逆操作类型"))?;
    if op != "restore_content" && op != "delete_entry" {
        return Err(format!("快照 {snapshot_id} 世界书逆操作非法({op})"));
    }
    let target_kind = payload
        .get("target_kind")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("快照 {snapshot_id} 缺世界书目标类型"))?;
    if target_kind != "world_book" && target_kind != "character_book" {
        return Err(format!(
            "快照 {snapshot_id} 世界书目标类型非法({target_kind})"
        ));
    }
    let target_id = payload
        .get("target_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if target_id.is_empty() {
        return Err(format!("快照 {snapshot_id} 缺世界书目标 id"));
    }
    if payload.get("entry_id").and_then(Value::as_i64).is_none() {
        return Err(format!("快照 {snapshot_id} 缺世界书条目 entry_id"));
    }
    if op == "restore_content" {
        if payload.get("truncated").and_then(Value::as_bool) != Some(false) {
            return Err(format!(
                "快照 {snapshot_id} 世界书旧内容超限被截断,无法回退"
            ));
        }
        match payload.get("old_content").and_then(Value::as_str) {
            Some(s) if s.len() <= MAX_SNAPSHOT_FILE_BYTES => {}
            _ => return Err(format!("快照 {snapshot_id} 缺合法的世界书 old_content")),
        }
    }
    Ok(())
}

/// 执行世界书逆操作:恢复旧条目正文或删除新建的绿灯条目。
pub(super) fn apply_inverse(
    db: &Db,
    world_books: Option<&WorldBookService>,
    payload: &Value,
) -> Result<(), String> {
    let op = payload.get("op").and_then(Value::as_str).unwrap_or("");
    let target_kind = payload
        .get("target_kind")
        .and_then(Value::as_str)
        .unwrap_or("");
    let target_id = payload
        .get("target_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let entry_id = payload
        .get("entry_id")
        .and_then(Value::as_i64)
        .ok_or_else(|| "快照缺少世界书 entry_id".to_string())?;

    match op {
        "restore_content" => {
            let old = payload
                .get("old_content")
                .and_then(Value::as_str)
                .ok_or_else(|| "快照缺少世界书 old_content".to_string())?
                .to_string();
            match target_kind {
                "world_book" => {
                    if let Some(wb) = world_books {
                        let _ = wb.update_entry_content(target_id, entry_id, move |_| old);
                        Ok(())
                    } else {
                        mutate_standalone_book(db, target_id, |entries| {
                            set_entry_content_by_uid(entries, entry_id, &old);
                        })
                    }
                }
                "character_book" => {
                    if let Some(wb) = world_books {
                        let _ = wb.update_character_book_entry_content(
                            target_id,
                            entry_id,
                            move |_| old,
                        );
                        Ok(())
                    } else {
                        mutate_character_book(db, target_id, |entries| {
                            set_entry_content_by_uid(entries, entry_id, &old);
                        })
                    }
                }
                other => Err(format!("未知世界书目标类型: {other}")),
            }
        }
        "delete_entry" => match target_kind {
            "world_book" => mutate_standalone_book(db, target_id, |entries| {
                remove_entry_by_uid(entries, entry_id);
            }),
            "character_book" => mutate_character_book(db, target_id, |entries| {
                remove_entry_by_uid(entries, entry_id);
            }),
            other => Err(format!("未知世界书目标类型: {other}")),
        },
        other => Err(format!("未知世界书逆操作: {other}")),
    }
}

fn entry_matches_uid(item: &Value, uid: i64) -> bool {
    let from_num = |k: &str| {
        item.get(k).and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
        })
    };
    from_num("uid") == Some(uid) || from_num("id") == Some(uid)
}

fn set_entry_content_by_uid(entries: &mut Value, uid: i64, content: &str) {
    match entries {
        Value::Object(map) => {
            if let Some(v) = map.get_mut(&uid.to_string()) {
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("content".into(), json!(content));
                    return;
                }
            }
            for v in map.values_mut() {
                if entry_matches_uid(v, uid) {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("content".into(), json!(content));
                    }
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                if entry_matches_uid(v, uid) {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("content".into(), json!(content));
                    }
                    return;
                }
            }
        }
        _ => {}
    }
}

fn remove_entry_by_uid(entries: &mut Value, uid: i64) {
    match entries {
        Value::Object(map) => {
            let key_str = uid.to_string();
            if map.remove(&key_str).is_some() {
                return;
            }
            let found = map
                .iter()
                .find(|(_, v)| entry_matches_uid(v, uid))
                .map(|(k, _)| k.clone());
            if let Some(k) = found {
                map.remove(&k);
            }
        }
        Value::Array(arr) => {
            arr.retain(|v| !entry_matches_uid(v, uid));
        }
        _ => {}
    }
}

fn mutate_standalone_book<F>(db: &Db, book_id: &str, mutator: F) -> Result<(), String>
where
    F: FnOnce(&mut Value),
{
    let mut conn = db.write();
    let tx = conn
        .transaction()
        .map_err(|e| format!("开启世界书回退事务失败: {e}"))?;
    let raw_str: Option<String> = tx
        .query_row(
            "SELECT data_raw FROM world_books WHERE id = ?1",
            params![book_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("读取世界书 {book_id} 失败: {e}"))?
        .flatten();
    let Some(raw_str) = raw_str else {
        return Ok(());
    };
    let mut raw: Value =
        serde_json::from_str(&raw_str).map_err(|e| format!("世界书 JSON 损坏: {e}"))?;
    if let Some(entries) = raw.get_mut("entries") {
        mutator(entries);
    }
    let next = serde_json::to_string(&raw).map_err(|e| format!("序列化世界书失败: {e}"))?;
    tx.execute(
        "UPDATE world_books SET data_raw = ?1, updated_at = ?2 WHERE id = ?3",
        params![next, now_iso(), book_id],
    )
    .map_err(|e| format!("写回世界书 {book_id} 失败: {e}"))?;
    tx.commit()
        .map_err(|e| format!("提交世界书回退事务失败: {e}"))?;
    Ok(())
}

fn mutate_character_book<F>(db: &Db, character_id: &str, mutator: F) -> Result<(), String>
where
    F: FnOnce(&mut Value),
{
    crate::services::character_data::update_data_raw(db, character_id, |raw| {
        // 与 world_book_service::character_book_mut 同序:优先顶层 character_book(V2/已展平 V3),
        // 其次 data.character_book
        let top_level = raw.get("character_book").is_some();
        let entries = if top_level {
            raw.get_mut("character_book")
                .and_then(|b| b.get_mut("entries"))
        } else {
            raw.get_mut("data")
                .and_then(|d| d.get_mut("character_book"))
                .and_then(|b| b.get_mut("entries"))
        };
        if let Some(entries) = entries {
            mutator(entries);
        }
        Ok(())
    })?;
    Ok(())
}
