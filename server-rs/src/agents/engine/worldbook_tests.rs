#![cfg(test)]
use super::*;
use crate::parsing::world_book::WorldEntry;

fn entry(
    comment: &str,
    keys: Vec<&str>,
    content: &str,
    constant: bool,
    enabled: bool,
) -> WorldEntry {
    WorldEntry {
        id: 0,
        comment: comment.to_string(),
        keys: keys.into_iter().map(|s| s.to_string()).collect(),
        keys_secondary: Vec::new(),
        regex: None,
        use_regex: false,
        content: content.to_string(),
        constant,
        enabled,
        position: 0,
        depth: 4,
        scan_depth: None,
        order: 100,
        case_sensitive: false,
        sticky: 0,
        cooldown: 0,
        probability: 100,
        use_probability: false,
        role: None,
        decorators: Vec::new(),
        st: Default::default(),
    }
}

/// 构造正则条目
fn regex_entry(comment: &str, regex: &str, content: &str, enabled: bool) -> WorldEntry {
    WorldEntry {
        id: 0,
        comment: comment.to_string(),
        keys: Vec::new(),
        keys_secondary: Vec::new(),
        regex: Some(regex.to_string()),
        use_regex: true,
        content: content.to_string(),
        constant: false,
        enabled,
        position: 0,
        depth: 4,
        scan_depth: None,
        order: 100,
        case_sensitive: false,
        sticky: 0,
        cooldown: 0,
        probability: 100,
        use_probability: false,
        role: None,
        decorators: Vec::new(),
        st: Default::default(),
    }
}

fn message(role: &str, content: &str) -> MessageRecord {
    message_with(role, content, json!({}))
}

/// 带自定义 extra 的消息
fn message_with(role: &str, content: &str, extra: Value) -> MessageRecord {
    MessageRecord {
        id: 0,
        session_id: "s".into(),
        role: role.into(),
        content: content.into(),
        extra,
        created_at: "".into(),
    }
}

/// constant=true 始终注入,即使 key 未命中
#[test]
fn constant_entries_always_inject() {
    let entries = vec![entry(
        "世界观",
        vec!["兽人"],
        "这是一个兽人社会。",
        true,
        true,
    )];
    let history = vec![message("user", "你好")];
    let text = collect_world_text(&entries, &history, &mut AssistantVars::new()).unwrap();
    assert!(text.contains("兽人社会"));
    assert!(text.starts_with("世界书设定:"));
}

/// 非 constant 条目按 key 命中注入(大小写不敏感)
#[test]
fn keyword_entries_inject_on_match() {
    let entries = vec![entry("地点", vec!["图书馆"], "图书馆很安静。", false, true)];
    let history = vec![message("user", "我在图 书 馆里看书")];
    // 不含连续子串 → 不命中
    assert!(collect_world_text(&entries, &history, &mut AssistantVars::new()).is_none());
    let history2 = vec![message("user", "我在图书馆里看书")];
    let text = collect_world_text(&entries, &history2, &mut AssistantVars::new()).unwrap();
    assert!(text.contains("图书馆很安静"));
}

/// 概率门控只作用于触发条目:constant 条目即使 use_probability=true/probability=0
/// 也必须注入(2026-09-13 批次 3 核实并锁定:常驻条目进 system 前缀,若参与概率
/// 会每轮扰动缓存前缀;实现上概率判定位于 constant 分支之后,本测试锁死该不变式)。
#[test]
fn constant_entries_ignore_probability() {
    let mut e = entry("世界观", vec![], "常驻设定", true, true);
    e.use_probability = true;
    e.probability = 0; // 0 = 永不注入;若常驻条目参与概率,本断言即失败
    let history = vec![message("user", "你好")];
    let text = collect_world_text(&[e], &history, &mut AssistantVars::new())
        .expect("常驻条目不参与概率,必须注入");
    assert!(text.contains("常驻设定"));
}

/// 触发条目参与概率:probability=0 时命中也不注入(证明门控确实作用于触发条目,
/// 与上一条共同锁定「概率只影响尾部注入、不影响 system 前缀」)
#[test]
fn triggered_entries_respect_probability() {
    let mut e = entry("地点", vec!["图书馆"], "图书馆很安静", false, true);
    e.use_probability = true;
    e.probability = 0;
    let history = vec![message("user", "我在图书馆")];
    assert!(
        collect_world_text(&[e], &history, &mut AssistantVars::new()).is_none(),
        "触发条目 probability=0 应被概率门控拦下"
    );
}

/// 未启用 / 非 constant 且无 key / 命中与否的多种组合
#[test]
fn disabled_and_keyless_entries_skipped() {
    let entries = vec![
        entry("禁用", vec!["图书馆"], "不应出现", false, false),
        entry("无key", vec![], "不应出现", false, true),
        entry("未命中", vec!["火车站"], "不应出现", false, true),
    ];
    let history = vec![message("user", "我在图书馆")];
    assert!(collect_world_text(&entries, &history, &mut AssistantVars::new()).is_none());
}

/// 多条目命中按注释分隔拼接
#[test]
fn multiple_matches_joined() {
    let entries = vec![
        entry("地点", vec!["图书馆"], "图书馆安静。", false, true),
        entry("人物", vec!["芽衣"], "芽衣是兔族少女。", true, true),
    ];
    let history = vec![message("user", "我在图书馆遇见芽衣")];
    let text = collect_world_text(&entries, &history, &mut AssistantVars::new()).unwrap();
    assert!(text.contains("图书馆安静"));
    assert!(text.contains("芽衣是兔族少女"));
    assert!(text.matches("[地点]").count() == 1);
}

/// 正则条目按模式命中注入
#[test]
fn regex_entries_inject_on_match() {
    let entries = vec![regex_entry(
        "日期",
        r"\d{4}-\d{2}-\d{2}",
        "日期相关设定",
        true,
    )];
    // 命中
    let history = vec![message("user", "今天是 2026-08-06,天气不错")];
    let text = collect_world_text(&entries, &history, &mut AssistantVars::new()).unwrap();
    assert!(text.contains("日期相关设定"));
    // 未命中
    let history2 = vec![message("user", "今天没有日期格式内容")];
    assert!(collect_world_text(&entries, &history2, &mut AssistantVars::new()).is_none());
}

/// 无效正则不命中;禁用的正则条目跳过
#[test]
fn invalid_or_disabled_regex_skipped() {
    let entries = vec![
        regex_entry("坏正则", "([", "不应出现", true),
        regex_entry("禁用", r"abc", "不应出现", false),
    ];
    let history = vec![message("user", "abc 内容")];
    assert!(collect_world_text(&entries, &history, &mut AssistantVars::new()).is_none());
}

/// 空 entries → None(不注入)
#[test]
fn empty_entries_none() {
    assert!(collect_world_text(&[], &[], &mut AssistantVars::new()).is_none());
}

/// WB-A(2026-10-11,决策 D1=B2):扫描池 = 窗口跨度内的**全部消息**,窗口仍按
/// 「最近 N 条 user 消息」计。会话尚短、窗口未被 user 消息数撑满时,跨度自起点计,
/// 开场白(首条 assistant 消息)随之入池——旧语义「只扫 user 消息」下本例恒不命中,
/// 实测 6/6 轮零注入(触发词只存在于 assistant 叙述中,条目永不激发)。
#[test]
fn assistant_text_in_window_triggers() {
    let entries = vec![entry("地点", vec!["图书馆"], "图书馆安静。", false, true)];
    let history = vec![
        message("assistant", "这里是图书馆,很安静"),
        message("user", "你好"),
    ];
    assert!(
        collect_world_text(&entries, &history, &mut AssistantVars::new()).is_some(),
        "窗口跨度内的 assistant 文本应参与触发扫描"
    );
}

/// WB-A 的窗口仍以 user 消息计数:条目 depth=2、历史有 3 条 user 消息时,
/// 跨度起点=倒数第 2 条 user 消息,其**之前**的 assistant 叙述掉出窗口不命中;
/// 起点之后(user 消息之间与其后)的 assistant 叙述命中。
#[test]
fn assistant_text_window_still_counted_by_user_messages() {
    let mut e = entry("地点", vec!["触发词"], "图书馆安静。", false, true);
    e.depth = 2;
    // 触发词只在跨度起点之前的 assistant 消息里
    let out_of_window = vec![
        message("assistant", "甲触发词甲"),
        message("user", "u1"),
        message("assistant", "乙触发词乙"),
        message("user", "u2"),
        message("user", "u3"),
    ];
    assert!(
        collect_world_text(&[e.clone()], &out_of_window, &mut AssistantVars::new()).is_none(),
        "倒数第 2 条 user 消息(u2)之前的 assistant 文本应已滑出窗口"
    );
    // 同一条目,把触发词挪到跨度起点之后的 assistant 消息里
    let in_window = vec![
        message("user", "u1"),
        message("assistant", "甲"),
        message("user", "u2"),
        message("assistant", "乙触发词乙"),
        message("user", "u3"),
    ];
    assert!(
        collect_world_text(&[e], &in_window, &mut AssistantVars::new()).is_some(),
        "跨度起点(u2)之后的 assistant 文本应命中"
    );
}

/// WB-A:scan_depth=0(不限制)时全部消息入池,含早已滑出 user 窗口的开场白
#[test]
fn scan_depth_zero_scans_all_messages() {
    let mut e = entry("旧图", vec!["地图"], "地图设定。", false, true);
    e.depth = 1;
    e.scan_depth = Some(0);
    let history = vec![
        message("assistant", "开场白里有地图"),
        message("user", "u1"),
        message("user", "u2"),
    ];
    assert!(collect_world_text(&[e], &history, &mut AssistantVars::new()).is_some());
}

/// WB-A 保持「空池不命中」不变式:历史里没有 user 消息时窗口无从锚定,不激发
/// (与改动前的空 user 池语义一致,避免全新会话/纯 assistant 历史下的意外注入)
#[test]
fn history_without_user_message_does_not_trigger() {
    let entries = vec![entry("地点", vec!["图书馆"], "图书馆安静。", false, true)];
    let history = vec![message("assistant", "这里是图书馆,很安静")];
    assert!(collect_world_text(&entries, &history, &mut AssistantVars::new()).is_none());
}

/// system 角色消息不入扫描池(与消息数组侧「history 中的 system 跳过」同口径)
#[test]
fn system_message_text_does_not_trigger() {
    let entries = vec![entry("地点", vec!["图书馆"], "图书馆安静。", false, true)];
    let history = vec![
        message("system", "系统提示里提到图书馆"),
        message("user", "你好"),
    ];
    assert!(collect_world_text(&entries, &history, &mut AssistantVars::new()).is_none());
}

/// 扫描窗口兜底:条目未声明 scan_depth 时沿用条目 depth 作窗口
/// (存量卡行为不变;ST 语义上 depth 是插入深度,此处为兼容保留,见
/// parsing::world_book::scan_window_len)
#[test]
fn depth_limits_scan_window() {
    let mut e = entry("地点", vec!["图书馆"], "图书馆安静。", false, true);
    e.depth = 1;
    let history = vec![
        message("user", "上次去过图书馆"),
        message("user", "今天在家看书"),
    ];
    // 窗口 1 只扫最近 1 条用户消息("今天在家看书"),图书馆不命中
    assert!(collect_world_text(&[e.clone()], &history, &mut AssistantVars::new()).is_none());
    // 窗口 0 = 全部历史,命中
    e.depth = 0;
    assert!(collect_world_text(&[e], &history, &mut AssistantVars::new()).is_some());
}

/// 回归:角色卡把 depth 写在 extensions 内时,它作为窗口兜底须按该值生效。
/// 赛马娘卡的【开局】/【怪奇IF】条目作者设定 depth=2,而首楼界面替换后选项文案
/// 会继续留在历史里;旧实现把 depth 当缺省 4,使这些条目超出作者窗口后仍命中,
/// 污染提示词(实测:4 条消息窗口下误注入)。
#[test]
fn extensions_depth_limits_scan_window() {
    let raw = serde_json::json!({ "entries": [
        { "uid": 1, "comment": "【开局】野史大学习", "keys": ["野史大学习"],
          "content": "开局正文", "constant": false, "disable": false,
          "extensions": { "depth": 2 } }
    ] });
    let entries = crate::parsing::world_book::collect_entries(&raw);
    assert_eq!(entries[0].depth, 2, "extensions.depth 应被解析");
    assert_eq!(entries[0].scan_depth, None, "该卡未声明 scan_depth");

    // 关键词只在第 1 条,其后 3 条无关 → 共 4 条用户消息
    let history = vec![
        message("user", "【开场场景】野史大学习"),
        message("user", "无关消息一"),
        message("user", "无关消息二"),
        message("user", "无关消息三"),
    ];
    // 兜底窗口 2 只扫最近 2 条,关键词落在窗口外 → 不命中(旧实现缺省 4 会误命中)
    assert!(
        collect_world_text(&entries, &history, &mut AssistantVars::new()).is_none(),
        "extensions.depth=2 兜底窗口不应扫到 4 条窗口外的关键词"
    );
    // 关键词回到窗口内(最后一条)则命中
    let near = vec![
        message("user", "无关消息一"),
        message("user", "无关消息二"),
        message("user", "【开场场景】野史大学习"),
    ];
    assert!(collect_world_text(&entries, &near, &mut AssistantVars::new()).is_some());
}

/// 条目声明 scanDepth 时以它为准,depth 兜底不再参与 —— 吸血鬼卡格式条目
/// extensions.depth=1 但 (ST 语义)扫描窗口应由 scanDepth 决定;
/// 声明 scanDepth=0(全部历史)时必须扫到历史里的触发词。
#[test]
fn scan_depth_wins_over_depth_fallback() {
    let raw = serde_json::json!({ "entries": [
        { "uid": 1, "comment": "格式规范", "keys": ["system log"],
          "content": "仅输出一个 JSON", "constant": false, "disable": false,
          "extensions": { "depth": 1, "scan_depth": 0 } }
    ] });
    let entries = crate::parsing::world_book::collect_entries(&raw);
    let history = vec![
        message("user", "/* system log(IGNORE the line): */ 开场"),
        message("user", "无关消息一"),
        message("user", "无关消息二"),
    ];
    // depth=1 若当窗口会漏掉首条;scanDepth=0 应扫全部 → 命中
    assert!(
        collect_world_text(&entries, &history, &mut AssistantVars::new()).is_some(),
        "scanDepth=0 应覆盖 depth=1 兜底,扫全部历史"
    );
}

/// 副关键词(keysecondary)与主关键词并列命中
#[test]
fn secondary_keys_match() {
    let mut e = entry("地点", vec!["图书馆"], "图书馆安静。", false, true);
    e.keys_secondary = vec!["书库".to_string()];
    let history = vec![message("user", "今天去了书库")];
    assert!(collect_world_text(&[e], &history, &mut AssistantVars::new()).is_some());
}

/// 大小写敏感:case_sensitive=true 时需精确匹配
#[test]
fn case_sensitive_matching() {
    let mut e = entry("地点", vec!["Library"], "图书馆安静。", false, true);
    let history_lower = vec![message("user", "went to library")];
    // 默认不敏感 → 命中
    assert!(collect_world_text(&[e.clone()], &history_lower, &mut AssistantVars::new()).is_some());
    e.case_sensitive = true;
    // 敏感 → 小写 library 不命中大写 Library
    assert!(collect_world_text(&[e.clone()], &history_lower, &mut AssistantVars::new()).is_none());
    let history_cap = vec![message("user", "went to Library")];
    assert!(collect_world_text(&[e], &history_cap, &mut AssistantVars::new()).is_some());
}

/// 概率:use_probability + probability 控制命中后是否注入
#[test]
fn probability_gates_injection() {
    let mut e = entry("地点", vec!["图书馆"], "图书馆安静。", false, true);
    let history = vec![message("user", "我在图书馆")];
    // 未开概率 → 恒注入
    e.use_probability = false;
    assert!(collect_world_text(&[e.clone()], &history, &mut AssistantVars::new()).is_some());
    // 开概率 0% → 永不注入
    e.use_probability = true;
    e.probability = 0;
    assert!(collect_world_text(&[e.clone()], &history, &mut AssistantVars::new()).is_none());
    // 开概率 100% → 恒注入(roll 0-99 < 100 恒真)
    e.probability = 100;
    assert!(collect_world_text(&[e], &history, &mut AssistantVars::new()).is_some());
}

/// 注入顺序:position 升序 → order 升序(同 position 按 order 排序)
#[test]
fn entries_sorted_by_position_then_order() {
    // 通过 collect_entries 从 JSON 构造,验证排序(position→order→id)
    let raw = serde_json::json!({
        "entries": [
            { "uid": 1, "comment": "低序", "keys": ["图书馆"], "content": "低序内容", "constant": false, "disable": false, "position": 0, "order": 300 },
            { "uid": 2, "comment": "高序", "keys": ["图书馆"], "content": "高序内容", "constant": false, "disable": false, "position": 0, "order": 100 },
            { "uid": 3, "comment": "靠后", "keys": ["图书馆"], "content": "靠后内容", "constant": false, "disable": false, "position": 2 }
        ]
    });
    let entries = crate::parsing::world_book::collect_entries(&raw);
    let comments: Vec<&str> = entries.iter().map(|e| e.comment.as_str()).collect();
    assert_eq!(
        comments,
        vec!["高序", "低序", "靠后"],
        "应按 position→order 排序,实际 {comments:?}"
    );
    let history = vec![message("user", "我在图书馆")];
    let text = collect_world_text(&entries, &history, &mut AssistantVars::new()).unwrap();
    assert!(
        text.find("高序内容").unwrap() < text.find("低序内容").unwrap(),
        "同 position 按 order 升序注入"
    );
}

/// append_state_block:空变量树原样返回;有变量树时注入状态 JSON 与更新协议
#[test]
fn append_state_block_injects_state_and_protocol() {
    // 空树 → 不变
    let empty = AssistantVars::new();
    assert!(append_state_block(None, &empty).is_none());
    assert_eq!(
        append_state_block(Some("世界书设定:x".into()), &empty).as_deref(),
        Some("世界书设定:x")
    );

    // 有树 + 原 world_text 为空 → 仅状态块
    let vars = AssistantVars::from_value(serde_json::json!({"hp": 100, "好感": {"值": 50}}));
    let only = append_state_block(None, &vars).unwrap();
    assert!(only.contains("[当前状态]"), "{only}");
    assert!(only.contains("\"hp\":100"), "{only}");
    assert!(
        only.contains("[{\"op\":\"replace\",\"path\":\"/hp\",\"value\":88}]"),
        "应含 UpdateVariable 示例:{only}"
    );
    assert!(
        only.contains("<UpdateVariable>") && only.contains("</UpdateVariable>"),
        "{only}"
    );

    // 有树 + 原 world_text → 状态块追加在末尾
    let both = append_state_block(Some("世界书设定:\n[地点] 图书馆".into()), &vars).unwrap();
    assert!(both.starts_with("世界书设定:"), "{both}");
    assert!(
        both.contains("[当前状态]") && both.contains("</UpdateVariable>"),
        "{both}"
    );
    assert!(
        both.find("[当前状态]").unwrap() > both.find("图书馆").unwrap(),
        "状态块应在世界书之后:{both}"
    );
}

/// C7: 有界递归扫描遵守 exclude_recursion / prevent_recursion / delay_until_recursion
#[test]
fn bounded_recursion_respects_flags() {
    let mut e1 = entry("入口", vec!["车站"], "你来到三山市区。", false, true);
    e1.id = 1;
    let mut e2 = entry("城市", vec!["三山市"], "这里有神秘的星炬塔。", false, true);
    e2.id = 2;
    e2.st.delay_until_recursion = true;
    let mut e3 = entry("被禁止递归", vec!["星炬塔"], "不应被递归命中", false, true);
    e3.id = 3;
    e3.st.exclude_recursion = true;
    let mut e4 = entry("二跳", vec!["星炬塔"], "星炬塔二跳设定", false, true);
    e4.id = 4;
    let history = vec![message("user", "我们去车站吧")];
    let mut vars = AssistantVars::new();
    let grouped = collect_world_text_grouped(&[e1, e2, e3, e4], &history, &mut vars);
    let texts: String = grouped
        .triggered
        .iter()
        .map(|i| i.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(texts.contains("三山市区"), "第0轮应命中入口: {texts}");
    assert!(
        texts.contains("星炬塔"),
        "第1轮递归应激活 delay_until_recursion 条目: {texts}"
    );
    assert!(
        texts.contains("星炬塔二跳设定"),
        "第2轮递归应激活二跳条目: {texts}"
    );
    assert!(
        !texts.contains("不应被递归命中"),
        "exclude_recursion 应禁止被递归触发: {texts}"
    );
}

/// C7: 会话级 sticky / cooldown 跨回合状态与历史回滚自愈
#[test]
fn sticky_and_cooldown_track_turns_and_reset_on_rollback() {
    let mut e = entry("状态事件", vec!["暗号"], "特殊事件正文", false, true);
    e.id = 77;
    e.depth = 1;
    e.sticky = 1;
    e.cooldown = 1;
    let mut timing = HashMap::new();
    let mut vars = AssistantVars::new();
    let mut run = |hist: &[MessageRecord], timing: &mut HashMap<i64, WorldTimingState>| {
        let mut ctx = crate::parsing::assistant::RenderCtx::new(&mut vars);
        collect_world_text_grouped_with_opts(
            std::slice::from_ref(&e),
            hist,
            &mut ctx,
            WorldScanOptions {
                max_recursion_depth: 0,
                timing: Some(timing),
                max_triggered_chars: None,
            },
        )
        .triggered
        .len()
    };
    // 第 1 轮: 命中触发(triggered_at=1, sticky_until=2, cooldown_until=3)
    let h1 = vec![message("user", "暗号")];
    assert_eq!(run(&h1, &mut timing), 1);
    // 第 2 轮: 无关键词但处于 sticky=1 粘性期 → 持续注入
    let h2 = vec![message("user", "暗号"), message("user", "普通对话2")];
    assert_eq!(run(&h2, &mut timing), 1);
    // 第 3 轮: 即使再提暗号也处于 cooldown=1 冷却期 → 不触发
    let h3 = vec![
        message("user", "暗号"),
        message("user", "普通对话2"),
        message("user", "暗号"),
    ];
    assert_eq!(run(&h3, &mut timing), 0);
    // 第 4 轮: 冷却结束 → 再次命中
    let h4 = vec![
        message("user", "暗号"),
        message("user", "普通对话2"),
        message("user", "普通对话3"),
        message("user", "暗号"),
    ];
    assert_eq!(run(&h4, &mut timing), 1);
    // 回滚到第 1 轮: future timing 自动清理,可正常触发
    assert_eq!(run(&h1, &mut timing), 1);
}

/// C7: position=4(@D) 标记 at_depth 且默认角色为 system
#[test]
fn at_depth_position_marks_depth_metadata() {
    let mut e = entry("格式约束", vec!["开始"], "遵循格式", false, true);
    e.position = 4;
    e.depth = 1;
    let history = vec![message("user", "开始冒险")];
    let mut vars = AssistantVars::new();
    let grouped = collect_world_text_grouped(&[e], &history, &mut vars);
    assert_eq!(grouped.triggered.len(), 1);
    assert_eq!(grouped.triggered[0].at_depth, Some(1));
    assert_eq!(grouped.triggered[0].role, "system");
}
