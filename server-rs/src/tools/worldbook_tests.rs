    use super::*;
    use crate::tools::permissions::{PermissionDecision, ToolRisk};
    use crate::utils::test_support::TempDataDir;
    use serde_json::json;

    /// 测试角色 id
    const CHAR: &str = "charW";

    /// 测试夹具:临时数据目录 + 空依赖(内存库) + 已注册工具的注册表。
    /// 返回 (守卫, 注册表, 依赖):解构绑定按**逆序**析构,守卫在前才活到最后
    /// (见 `utils::test_support` 模块头)。
    fn setup() -> (TempDataDir, ToolRegistry, Arc<ToolDeps>) {
        let (dir, deps) = ToolDeps::dummy_for_test();
        let deps = Arc::new(deps);
        let registry = ToolRegistry::new();
        register_worldbook_tool(&registry, deps.clone());
        (dir, registry, deps)
    }

    /// 播种角色卡(内嵌 character_book 由 card 提供)
    fn seed_character(deps: &ToolDeps, card: Value) {
        let conn = deps.db.write();
        conn.execute(
            "INSERT OR REPLACE INTO characters (id, name, chara_name, description, file_path, data_raw, created_at) \
             VALUES (?1, 'w', '文文', '', '', ?2, '')",
            rusqlite::params![CHAR, card.to_string()],
        )
        .unwrap();
        drop(conn);
    }

    /// 上传一本世界书(entries 为原始条目数组),返回世界书 id
    fn upload(deps: &ToolDeps, name: &str, entries: Value, cid: Option<&str>) -> String {
        let raw = json!({ "name": name, "entries": entries });
        let bytes = serde_json::to_vec(&raw).unwrap();
        deps.world_books
            .upload(&bytes, "book.json", cid)
            .unwrap()
            .id
    }

    /// 开关两档(deps.settings 是共享快照,测试直接改)
    fn set_gates(deps: &ToolDeps, character: bool, global: bool) {
        let mut s = deps.settings.lock().unwrap();
        s.worldbook_sync_character_enabled = character;
        s.worldbook_sync_global_enabled = global;
    }

    fn ctx() -> ToolContext {
        ToolContext {
            session_id: "sessW".into(),
            character_id: CHAR.into(),
            agent_depth: 0,
            scope: None,
            budget: None,
        }
    }

    /// 以已裁决放行路径调用工具(风险级 Dangerous,测试直接给放行裁决)并解析结果
    async fn call(registry: &ToolRegistry, args: Value) -> Value {
        let decision = PermissionDecision {
            allowed: true,
            risk: ToolRisk::Dangerous,
            reason: "测试放行".into(),
            code: None,
        };
        let out = registry
            .execute_with_decision(TOOL_NAME, &args.to_string(), ctx(), &decision)
            .await
            .unwrap();
        serde_json::from_str(&out).unwrap()
    }

    /// 读独立世界书条目视图
    fn views(deps: &ToolDeps, book_id: &str) -> Vec<WorldBookEntryView> {
        deps.world_books.entries(book_id).unwrap()
    }

    /// ① 命中绿灯:append 追加「【更新】」段、replace 整段替换;其余字段与兄弟条目不变
    #[tokio::test]
    async fn green_hit_appends_then_replaces() {
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        let book = upload(
            &deps,
            "角色书",
            json!([
                { "uid": 0, "comment": "码头", "keys": ["码头", "港口"], "content": "旧码头", "constant": false },
                { "uid": 1, "comment": "别的", "keys": ["别处"], "content": "别处内容", "constant": false }
            ]),
            Some(CHAR),
        );
        set_gates(&deps, true, false);

        // append(默认)
        let out = call(
            &registry,
            json!({ "topic": "码头", "content": "新码头已建成" }),
        )
        .await;
        assert_eq!(out["action"], json!("updated"));
        assert_eq!(out["book"], json!("角色书"));
        assert_eq!(out["comment"], json!("码头"));
        assert_eq!(out["entry_id"], json!(0));
        assert_eq!(out["scope"], json!("character"));
        let vs = views(&deps, &book);
        let hit = vs.iter().find(|v| v.id == 0).unwrap();
        assert_eq!(hit.content, "旧码头\n\n【更新】新码头已建成");
        assert_eq!(hit.keys, vec!["码头".to_string(), "港口".to_string()]);
        assert_eq!(
            vs.iter().find(|v| v.id == 1).unwrap().content,
            "别处内容",
            "兄弟条目不得受影响"
        );

        // replace:整段替换
        let out = call(
            &registry,
            json!({
                "topic": "港口", "content": "三次重建后的码头", "mode": "replace"
            }),
        )
        .await;
        assert_eq!(out["action"], json!("updated"));
        assert_eq!(out["entry_id"], json!(0), "keys 交集命中同一条目");
        assert_eq!(
            views(&deps, &book)
                .iter()
                .find(|v| v.id == 0)
                .unwrap()
                .content,
            "三次重建后的码头"
        );
        drop(registry);
    }

    /// ② 命中蓝灯:不改写原条目;在同一本书新建绿灯条目(keys = keywords 或 [topic])
    #[tokio::test]
    async fn blue_hit_keeps_origin_and_creates_green_entry() {
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        let book = upload(
            &deps,
            "角色书",
            json!([
                { "uid": 0, "comment": "世界观", "keys": ["世界"], "content": "原著设定:大陆只有两块", "constant": true }
            ]),
            Some(CHAR),
        );
        set_gates(&deps, true, false);

        let out = call(
            &registry,
            json!({
                "topic": "世界观", "content": "新大陆被发现了", "keywords": ["大陆", "新大陆"]
            }),
        )
        .await;
        assert_eq!(out["action"], json!("created"));
        assert_eq!(out["book"], json!("角色书"));
        assert_eq!(out["comment"], json!("世界观"));
        assert_eq!(out["scope"], json!("character"));
        let vs = views(&deps, &book);
        assert_eq!(vs.len(), 2, "蓝灯条目不改写,应新增一条绿灯条目: {vs:?}");
        let origin = vs.iter().find(|v| v.id == 0).unwrap();
        assert_eq!(
            origin.content, "原著设定:大陆只有两块",
            "蓝灯(常驻)条目不得被改写"
        );
        assert!(origin.constant, "原条目仍为常驻");
        let created = vs.iter().find(|v| v.id == 1).unwrap();
        assert_eq!(created.comment, "世界观");
        assert_eq!(created.keys, vec!["大陆".to_string(), "新大陆".to_string()]);
        assert_eq!(created.content, "新大陆被发现了");
        assert!(!created.constant, "新建条目必须是绿灯(非常驻)");
        assert!(created.enabled, "新建条目必须是启用态");
        drop(registry);
    }

    /// ③ 未命中:在首选书(角色绑定世界书)新建绿灯条目,关键词缺省 = [topic]
    #[tokio::test]
    async fn miss_creates_green_entry_in_preferred_book() {
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        let bound = upload(
            &deps,
            "角色书",
            json!([
                { "uid": 0, "comment": "码头", "keys": ["码头"], "content": "旧", "constant": false }
            ]),
            Some(CHAR),
        );
        let global = upload(
            &deps,
            "全局书",
            json!([
                { "uid": 0, "comment": "无关", "keys": ["无关"], "content": "x", "constant": false }
            ]),
            None,
        );
        set_gates(&deps, true, false);

        let out = call(
            &registry,
            json!({ "topic": "新主题", "content": "新主题内容" }),
        )
        .await;
        assert_eq!(out["action"], json!("created"));
        assert_eq!(out["book"], json!("角色书"), "首选 = 角色绑定世界书");
        let vs = views(&deps, &bound);
        let created = vs.iter().find(|v| v.comment == "新主题").unwrap();
        assert_eq!(
            created.keys,
            vec!["新主题".to_string()],
            "缺省关键词 = [topic]"
        );
        assert!(!created.constant, "新建条目是绿灯");
        assert!(created.enabled);
        assert_eq!(created.content, "新主题内容");
        assert_eq!(views(&deps, &global).len(), 1, "全局档关:全局书不得被写入");
        drop(registry);
    }

    /// ③b `book` 指定:新建落到指定书(按 id 或名称);指定书不在生效范围 → error
    #[tokio::test]
    async fn book_param_pins_creation_target() {
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        let book_a = upload(
            &deps,
            "书甲",
            json!([{ "uid": 0, "comment": "甲", "keys": ["甲"], "content": "x", "constant": false }]),
            Some(CHAR),
        );
        let book_b = upload(
            &deps,
            "书乙",
            json!([{ "uid": 0, "comment": "乙", "keys": ["乙"], "content": "y", "constant": false }]),
            Some(CHAR),
        );
        let global = upload(
            &deps,
            "全局书",
            json!([{ "uid": 0, "comment": "全局", "keys": ["全局"], "content": "z", "constant": false }]),
            None,
        );
        set_gates(&deps, true, false);

        // 按名称指定第二本绑定书
        let out = call(
            &registry,
            json!({
                "topic": "指定主题", "content": "写入书乙", "book": "书乙"
            }),
        )
        .await;
        assert_eq!(out["action"], json!("created"));
        assert_eq!(out["book"], json!("书乙"));
        assert!(views(&deps, &book_b)
            .iter()
            .any(|v| v.comment == "指定主题"));
        assert!(views(&deps, &book_a)
            .iter()
            .all(|v| v.comment != "指定主题"));

        // 按 id 指定同一本
        let out = call(
            &registry,
            json!({
                "topic": "指定主题2", "content": "写入书乙", "book": book_b
            }),
        )
        .await;
        assert_eq!(out["action"], json!("created"));
        assert_eq!(out["book"], json!("书乙"));

        // 指定不在生效范围的书(全局档关)→ error 形状
        let out = call(
            &registry,
            json!({
                "topic": "指定主题3", "content": "x", "book": "全局书"
            }),
        )
        .await;
        assert!(out["error"].as_str().unwrap().contains("未找到世界书"));
        assert!(views(&deps, &global)
            .iter()
            .all(|v| v.comment != "指定主题3"));
        drop(registry);
    }

    /// ④ 两个开关的作用域差异:仅角色档开 / 仅全局档开(含内嵌卡书的可写性)
    #[tokio::test]
    async fn scope_follows_the_two_gates() {
        let (_dir, registry, deps) = setup();
        seed_character(
            &deps,
            json!({
                "name": "卡",
                "character_book": {
                    "name": "卡内书",
                    "entries": [
                        { "id": 0, "comment": "内嵌主题", "keys": ["内嵌主题"], "content": "内嵌旧", "constant": false }
                    ]
                }
            }),
        );
        let bound = upload(
            &deps,
            "角色书",
            json!([{ "uid": 0, "comment": "码头", "keys": ["码头"], "content": "角色书·旧", "constant": false }]),
            Some(CHAR),
        );
        let global = upload(
            &deps,
            "全局书",
            json!([{ "uid": 0, "comment": "码头", "keys": ["码头"], "content": "全局书·旧", "constant": false }]),
            None,
        );

        // ---- 仅角色档开(默认):只写角色绑定书 + 卡内嵌书 ----
        set_gates(&deps, true, false);
        let out = call(
            &registry,
            json!({ "topic": "码头", "content": "角色档改写" }),
        )
        .await;
        assert_eq!(out["action"], json!("updated"));
        assert_eq!(out["scope"], json!("character"));
        assert_eq!(out["book"], json!("角色书"));
        assert_eq!(
            views(&deps, &bound)[0].content,
            "角色书·旧\n\n【更新】角色档改写"
        );
        assert_eq!(
            views(&deps, &global)[0].content,
            "全局书·旧",
            "全局档关:全局书不得被写入"
        );

        // 卡内嵌书(角色档)命中并更新
        let out = call(
            &registry,
            json!({ "topic": "内嵌主题", "content": "内嵌新" }),
        )
        .await;
        assert_eq!(out["action"], json!("updated"));
        assert_eq!(out["scope"], json!("character"));
        assert!(out["book"].as_str().unwrap().contains("内嵌世界书"));
        let card = deps.world_books.character_book_views(CHAR).unwrap();
        assert_eq!(card[0].content, "内嵌旧\n\n【更新】内嵌新");

        // ---- 仅全局档开:只能写全局书;绑定书与内嵌书都不可写 ----
        set_gates(&deps, false, true);
        let out = call(
            &registry,
            json!({ "topic": "码头", "content": "全局档改写" }),
        )
        .await;
        assert_eq!(out["action"], json!("updated"));
        assert_eq!(out["scope"], json!("global"));
        assert_eq!(out["book"], json!("全局书"));
        assert_eq!(
            views(&deps, &global)[0].content,
            "全局书·旧\n\n【更新】全局档改写"
        );
        assert_eq!(
            views(&deps, &bound)[0].content,
            "角色书·旧\n\n【更新】角色档改写",
            "角色档关:绑定书不得再被写入"
        );
        // 内嵌书同样不可写:未命中 → 回落到全局书新建
        let out = call(
            &registry,
            json!({ "topic": "内嵌主题", "content": "不该写进卡内书" }),
        )
        .await;
        assert_eq!(out["action"], json!("created"));
        assert_eq!(out["book"], json!("全局书"), "角色档关时内嵌卡书不可写");
        let card = deps.world_books.character_book_views(CHAR).unwrap();
        assert_eq!(
            card[0].content, "内嵌旧\n\n【更新】内嵌新",
            "角色档关:内嵌书不得被写入"
        );
        drop(registry);
    }

    /// ⑤ 两档全关 → skipped,且不写任何东西
    #[tokio::test]
    async fn both_gates_off_skips_without_writing() {
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        let bound = upload(
            &deps,
            "角色书",
            json!([{ "uid": 0, "comment": "码头", "keys": ["码头"], "content": "旧", "constant": false }]),
            Some(CHAR),
        );
        let global = upload(
            &deps,
            "全局书",
            json!([{ "uid": 0, "comment": "码头", "keys": ["码头"], "content": "旧", "constant": false }]),
            None,
        );
        set_gates(&deps, false, false);

        let out = call(&registry, json!({ "topic": "码头", "content": "不该写入" })).await;
        assert_eq!(out["action"], json!("skipped"));
        assert!(out["reason"].as_str().unwrap().contains("关闭"));
        assert_eq!(views(&deps, &bound)[0].content, "旧");
        assert_eq!(views(&deps, &global)[0].content, "旧");
        drop(registry);
    }

    /// ⑤b 开关开着但无任何可写目标(角色作用域无书 + 全局档关)→ skipped,不报硬错
    #[tokio::test]
    async fn no_writable_target_skips() {
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        // 只有一本全局书,且全局档关(默认)
        let global = upload(
            &deps,
            "全局书",
            json!([{ "uid": 0, "comment": "码头", "keys": ["码头"], "content": "旧", "constant": false }]),
            None,
        );
        set_gates(&deps, true, false);

        let out = call(&registry, json!({ "topic": "码头", "content": "x" })).await;
        assert_eq!(out["action"], json!("skipped"));
        assert!(out["reason"].as_str().unwrap().contains("没有可写目标"));
        assert_eq!(views(&deps, &global)[0].content, "旧");
        drop(registry);
    }

    /// 参数与寻址错误一律返回 {"error": ...} 形状(与既有工具一致),且不写入
    #[tokio::test]
    async fn arg_errors_return_error_json() {
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        set_gates(&deps, true, false);

        let out = call(&registry, json!({ "content": "x" })).await;
        assert!(
            out["error"].as_str().unwrap().contains("topic"),
            "缺 topic: {out}"
        );
        let out = call(&registry, json!({ "topic": "t" })).await;
        assert!(
            out["error"].as_str().unwrap().contains("content"),
            "缺 content: {out}"
        );
        let out = call(
            &registry,
            json!({ "topic": "t", "content": "x", "mode": "patch" }),
        )
        .await;
        assert!(
            out["error"].as_str().unwrap().contains("mode"),
            "非法 mode: {out}"
        );
        // book 指定但角色作用域没有任何书 → 未命中路径报错,信息含「未找到世界书」
        let out = call(
            &registry,
            json!({ "topic": "t", "content": "x", "book": "不存在的书" }),
        )
        .await;
        assert!(
            out["error"].as_str().unwrap().contains("未找到世界书"),
            "book 寻址失败: {out}"
        );
        drop(registry);
    }

    /// 修复批回归(2026-10-14):worldbook_update 不经 API 层,必须经服务层写钩子触发
    /// 契约缓存失效——修复前 updated 路径不会清契约缓存,工具改到承载
    /// [nlkaleido_contract] 的绿灯条目时,引擎会一直用旧契约直到重启或下次 API 写入。
    /// 本测试锁定「updated / created 两条写路径都触发钩子」。
    #[tokio::test]
    async fn writes_fire_contract_invalidation_hook() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        upload(
            &deps,
            "角色书",
            json!([
                { "uid": 0, "comment": "码头", "keys": ["码头"], "content": "旧", "constant": false }
            ]),
            Some(CHAR),
        );
        set_gates(&deps, true, false);
        // 钩子在播下世界书之后挂,计数器只反映工具写入
        let count = Arc::new(AtomicUsize::new(0));
        {
            let c = count.clone();
            deps.world_books.set_write_hook(Arc::new(move || {
                c.fetch_add(1, Ordering::SeqCst);
            }));
        }
        let hits = || count.load(Ordering::SeqCst);

        // 绿灯命中 → update_content 写路径
        let out = call(&registry, json!({ "topic": "码头", "content": "新码头" })).await;
        assert_eq!(out["action"], json!("updated"));
        assert_eq!(hits(), 1, "updated 路径必须触发契约失效钩子");

        // 未命中 → 在首选书新建绿灯条目
        let out = call(&registry, json!({ "topic": "新主题", "content": "内容" })).await;
        assert_eq!(out["action"], json!("created"));
        assert_eq!(hits(), 2, "created 路径必须触发契约失效钩子");
        drop(registry);
    }

    /// Phase 2 Block 2:跳过已禁用条目 + append 空原文/去重/长度上限保护
    #[tokio::test]
    async fn skips_disabled_entries_and_caps_append_length() {
        let (_dir, registry, deps) = setup();
        seed_character(&deps, json!({ "name": "卡" }));
        let book_id = upload(
            &deps,
            "角色书",
            json!([
                { "uid": 1, "comment": "酒馆", "keys": ["酒馆"], "content": "已禁用旧设定", "constant": false, "enabled": false }
            ]),
            Some(CHAR),
        );
        set_gates(&deps, true, false);

        // 禁用条目必须跳过 → 新建一条绿灯条目而不是覆写被禁用的 uid=1
        let out = call(&registry, json!({ "topic": "酒馆", "content": "酒馆重新开业" })).await;
        assert_eq!(out["action"], json!("created"));
        let views = deps.world_books.entries(&book_id).unwrap();
        let disabled = views.iter().find(|v| v.id == 1).unwrap();
        assert_eq!(disabled.content, "已禁用旧设定", "禁用条目不得被改写");

        // compose_append_content:空原文不带前导换行,重复追加去重,超长裁剪上限
        assert_eq!(compose_append_content("", "首条", 100), "首条");
        assert_eq!(compose_append_content("旧内容", "旧内容", 100), "旧内容");
        let base = "初始设定";
        let mut cur = base.to_string();
        for i in 0..20 {
            cur = compose_append_content(&cur, &format!("第{i}轮事件：{}", "x".repeat(30)), 180);
        }
        assert!(cur.chars().count() <= 180, "append 长度必须受上限约束: {}", cur.chars().count());
        assert!(cur.contains("第19轮事件"), "裁剪必须保留最新一次追加");
        drop(registry);
    }
