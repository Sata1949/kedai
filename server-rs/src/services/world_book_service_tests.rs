#![cfg(test)]
use super::*;
use crate::models::db::Db;
use crate::utils::test_support::TempDataDir;

/// 返回 (守卫, 服务):解构绑定按**逆序**析构,守卫在前才活到最后(见 test_support 模块头)
fn service() -> (TempDataDir, WorldBookService) {
    let dir = TempDataDir::new("wb");
    let db = Arc::new(Db::open(&dir.join("kedai.db"), &dir).unwrap());
    (dir, WorldBookService::new(db))
}

fn upload_book(svc: &WorldBookService, name: &str, key: &str, cid: Option<&str>) -> String {
    let raw = json!({
        "name": name,
        "entries": [
            { "uid": 0, "comment": "地点", "keys": [key], "content": "内容", "constant": false }
        ]
    });
    let bytes = serde_json::to_vec(&raw).unwrap();
    svc.upload(&bytes, "book.json", cid).unwrap().id
}

/// P3-2(2026-09-14):条目缓存的**失效正确性**。
/// 这是本优化唯一的风险点——漏失效会让生成读到旧世界书。
/// 断言:① 重复读取结果一致(缓存生效);② 上传新书后立即可见;
/// ③ 改 enabled 后立即可见;④ 改条目内容后立即可见;⑤ 删除后立即可见。
#[test]
fn entries_cache_invalidates_on_every_write_path() {
    let (_dir, svc) = service();
    // 全局世界书(character_id = None → 对所有角色生效,便于用同一角色观察)
    let first_id = upload_book(&svc, "书一", "关键词一", None);

    let before = svc.collect_entries_for_character("c1");
    assert_eq!(before.len(), 1, "初始应有一本有效世界书");
    assert_eq!(
        svc.collect_entries_for_character("c1").len(),
        1,
        "重复读取一致"
    );

    // ② 上传第二本 → 必须立即可见
    let _second_id = upload_book(&svc, "书二", "关键词二", None);
    let after_upload = svc.collect_entries_for_character("c1");
    assert_eq!(
        after_upload.len(),
        2,
        "上传新世界书后缓存必须失效,条目应变为 2"
    );
    assert!(
        after_upload
            .iter()
            .any(|e| e.keys.iter().any(|k| k == "关键词二")),
        "新书的条目必须出现在结果里"
    );

    // ③ 停用第一本 → 立即只剩一条
    svc.update(&first_id, Some(false), None, None).unwrap();
    assert_eq!(
        svc.collect_entries_for_character("c1").len(),
        1,
        "改 enabled 后缓存必须失效"
    );
    // 恢复启用
    svc.update(&first_id, Some(true), None, None).unwrap();
    assert_eq!(svc.collect_entries_for_character("c1").len(), 2);

    // ④ 改条目内容(经 save_data_raw,add_entry 亦走此路径)
    let raw = json!({
        "name": "书一",
        "entries": [
            { "uid": 0, "comment": "地点", "keys": ["改过的关键词"], "content": "新内容", "constant": false }
        ]
    });
    svc.save_data_raw(&first_id, &raw).unwrap();
    let after_edit = svc.collect_entries_for_character("c1");
    assert!(
        after_edit
            .iter()
            .any(|e| e.keys.iter().any(|k| k == "改过的关键词")),
        "改条目后缓存必须失效,应读到新关键词"
    );
    assert!(
        !after_edit
            .iter()
            .any(|e| e.keys.iter().any(|k| k == "关键词一")),
        "旧关键词不应残留"
    );

    // ⑤ 删除第一本 → 立即只剩一条
    assert!(svc.delete(&first_id), "删除应成功");
    assert_eq!(
        svc.collect_entries_for_character("c1").len(),
        1,
        "删除后缓存必须失效"
    );

    drop(svc);
}

/// 缓存按 character_id 隔离:不同角色互不污染
#[test]
fn entries_cache_is_per_character() {
    let (_dir, svc) = service();
    {
        let conn = svc.db.write();
        conn.execute(
            "INSERT INTO characters (id, name, chara_name, description, file_path, data_raw, created_at)
             VALUES ('c1','n','n','','','{}',''), ('c2','n','n','','','{}','')",
            [],
        )
        .unwrap();
    }
    upload_book(&svc, "给 c1", "只属于c1", Some("c1"));

    let c1 = svc.collect_entries_for_character("c1");
    let c2 = svc.collect_entries_for_character("c2");
    assert_eq!(c1.len(), 1, "c1 应有自己的世界书");
    assert_eq!(c2.len(), 0, "c2 不应看到 c1 的世界书");

    drop(svc);
}

/// 写钩子(2026-10-14 修复批):契约缓存失效必须跟随**所有**世界书写路径。
///
/// 背景:契约来源之一是独立世界书的 [nlkaleido_contract] 条目,但失效此前只在
/// API 端点显式调用——worldbook_update 归档工具与脚本 importRawWorldbook 都
/// 绕过 API 直写本服务,改到契约条目时契约缓存会继续供应旧契约直到重启。
/// 断言:5 条写路径各触发一次;只读不触发;失败写不触发;内嵌卡书写入不触发
/// (内嵌书不是契约来源:注册表只读独立书 collect_entries_for_character)。
#[test]
fn write_hook_fires_on_every_write_path_only() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (_dir, svc) = service();
    let count = Arc::new(AtomicUsize::new(0));
    {
        let c = count.clone();
        svc.set_write_hook(Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
    }
    let hits = || count.load(Ordering::SeqCst);

    // 只读路径:一次都不触发
    let _ = svc.list();
    let _ = svc.collect_entries_for_character("c1");
    assert_eq!(hits(), 0, "只读路径不得触发写钩子");

    // ① upload
    let id = upload_book(&svc, "书一", "关键词一", None);
    assert_eq!(hits(), 1, "upload 应触发");

    // ② update;失败写(不存在的 id)不触发
    svc.update(&id, Some(false), None, None).unwrap();
    assert_eq!(hits(), 2, "update 应触发");
    assert!(svc.update("不存在的书", Some(true), None, None).is_none());
    assert_eq!(hits(), 2, "失败的 update 不得触发");

    // ③ save_data_raw(条目回写接口;update_entry_content/create_trigger_entry 均经此路)
    let raw = json!({ "name": "书一", "entries": [] });
    svc.save_data_raw(&id, &raw).unwrap();
    assert_eq!(hits(), 3, "save_data_raw 应触发");

    // ④ add_entry(经 save_data_raw 落库)
    svc.add_entry(&id).unwrap();
    assert_eq!(hits(), 4, "add_entry 应触发");

    // ⑤ delete;失败的删除不触发
    assert!(!svc.delete("不存在的书"));
    assert_eq!(hits(), 4, "失败的 delete 不得触发");
    assert!(svc.delete(&id));
    assert_eq!(hits(), 5, "delete 应触发");

    // 内嵌卡书(save_character_book)写的是 characters.data_raw,不是契约来源,
    // 也不被条目缓存覆盖——不触发
    {
        let conn = svc.db.write();
        conn.execute(
            "INSERT INTO characters (id, name, chara_name, description, file_path, data_raw, created_at) \
             VALUES ('c1','n','n','','', ?1, '')",
            params![json!({ "character_book": { "entries": {} } }).to_string()],
        )
        .unwrap();
    }
    svc.save_character_book("c1", &[], &[], &[]).unwrap();
    assert_eq!(hits(), 5, "内嵌卡书写入不属于契约来源,不得触发写钩子");

    drop(svc);
}

/// ③ 失败测试(2026-10-15 并发修复批):并发新建条目不得撞 uid/丢条目。
/// 旧实现 get(只读池) → 算 max_uid → save_data_raw(写锁)三步分离,两个写者
/// 从同一 max 出发必然算出同一 uid,对象形态 map.insert 直接覆盖(静默丢更新)。
#[test]
fn concurrent_creates_do_not_collide_or_lose() {
    let (_dir, svc) = service();
    let svc = Arc::new(svc);
    let id = upload_book(&svc, "并发书", "关键词", None);
    let threads = 8usize;
    let per = 10usize;
    std::thread::scope(|s| {
        for t in 0..threads {
            let svc = svc.clone();
            let id = id.clone();
            s.spawn(move || {
                for i in 0..per {
                    assert!(
                        svc.create_trigger_entry(&id, &format!("t{t}-{i}"), &["k".into()], "c")
                            .is_some(),
                        "create_trigger_entry 不得失败"
                    );
                }
            });
        }
    });
    let entries = svc.entries(&id).expect("书应存在");
    // 基数 1(upload_book 的初始条目)+ threads*per,一条都不能少
    assert_eq!(
        entries.len(),
        1 + threads * per,
        "并发 create 不得丢条目(撞 uid 会静默覆盖)"
    );
    let mut uids: Vec<i64> = entries.iter().map(|e| e.id).collect();
    uids.sort_unstable();
    uids.dedup();
    assert_eq!(uids.len(), 1 + threads * per, "uid 必须唯一");
    drop(svc);
}

/// ⑤ 失败测试(2026-10-15 并发修复批):对不存在的书落盘必须报失败。
/// 原实现忽略影响行数:get 与 update 之间书被删除时,0 行 UPDATE 仍返回 Some(())。
#[test]
fn save_data_raw_missing_book_returns_none() {
    let (_dir, svc) = service();
    let raw = json!({ "name": "不存在", "entries": [] });
    assert!(
        svc.save_data_raw("不存在的书", &raw).is_none(),
        "目标书不存在时不得把 0 行更新当成功"
    );
    drop(svc);
}

/// ④ 竞态交错测试(2026-10-15 并发修复批):缓存填充与写入交错时,
/// 旧快照不得落缓存。手工构造时序——「构建(写前数据) → 写入(代际+1) → 落缓存」:
/// 原实现无代际判定会把 1 条旧快照写进刚清空的缓存,此后读到旧世界书。
#[test]
fn stale_snapshot_is_not_cached_across_write_interleave() {
    use std::sync::atomic::Ordering;
    let (_dir, svc) = service();
    upload_book(&svc, "书一", "关键词一", None);

    // 1) T1 未命中缓存:读代际 + 构建(此刻内容 = 1 本)
    let gen_before = svc.entries_gen.load(Ordering::SeqCst);
    let stale = Arc::new(svc.build_entries("c1"));
    assert_eq!(stale.len(), 1);

    // 2) T2 完成一次写入:代际自增、缓存清空
    upload_book(&svc, "书二", "关键词二", None);

    // 3) T1 尝试落缓存:代际已变,必须拒绝
    assert!(
        !svc.try_cache_entries("c1", gen_before, &stale),
        "代际变化后不得落缓存"
    );

    // 4) 后续读取必须是新数据(缓存未被旧快照污染)
    assert_eq!(
        svc.collect_entries_for_character("c1").len(),
        2,
        "缓存不得残留旧快照"
    );

    // 正例:代际未变时正常落缓存
    let gen = svc.entries_gen.load(Ordering::SeqCst);
    let built = Arc::new(svc.build_entries("c1"));
    assert!(svc.try_cache_entries("c1", gen, &built), "代际未变应落缓存");
    drop(svc);
}
