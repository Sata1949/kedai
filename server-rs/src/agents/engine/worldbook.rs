// 世界书注入:条目匹配与分组(常态·激发)、状态块构建与随机注入概率
use super::*;

/// 世界书条目匹配并拼接注入文本。
/// 规则:
///   - constant=true 的条目始终注入
///   - 非 constant 条目:enabled 前提下按 keys / keys_secondary(副关键词)/ regex 命中;
///     窗口长度按条目 depth 限制为最近 N 条**用户消息**(0 = 全部历史,缺省 4),
///     匹配池取该窗口跨度内的全部消息(user + assistant,WB-A / 决策 D1=B2)
///   - case_sensitive=true 时大小写敏感匹配
///   - use_probability 时按 probability% 随机决定命中后是否注入
///   - 注入顺序:entries 已按 position → order → id 排序,输出保持该顺序
///
/// 每条命中/常驻条目的 content 先经酒馆助手渲染(EJS 模板 + {{format_message_variable}} 等)。
/// 单条世界书注入(6 层规范):role 为注入消息角色
#[derive(Debug, Clone)]
pub(crate) struct WorldInjection {
    pub role: String,
    pub text: String,
    /// 本条目是**引擎生成的变量状态块**,而非用户世界书条目。
    pub state_block: bool,
    /// ST `@D`（position=4）精确插入深度:Some(d) 时按距末尾 d 条非 system 消息插入;
    /// None = 走常规 system / user_tail 注入。
    pub at_depth: Option<i64>,
}

/// 会话级世界书条目粘性/冷却状态(按 user 消息轮次计数,重生成/回滚自动失效)
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WorldTimingState {
    pub triggered_at: usize,
    pub sticky_until: usize,
    pub cooldown_until: usize,
}

/// 世界书扫描高级选项(递归深度、粘性/冷却状态表、激发条目字符预算)
pub(crate) struct WorldScanOptions<'a> {
    pub max_recursion_depth: usize,
    pub timing: Option<&'a mut HashMap<i64, WorldTimingState>>,
    pub max_triggered_chars: Option<usize>,
}

impl Default for WorldScanOptions<'_> {
    fn default() -> Self {
        Self {
            max_recursion_depth: 3,
            timing: None,
            max_triggered_chars: None,
        }
    }
}

/// 世界书收集结果(6 层规范):按注入位置分为两组——
/// constant(常态,位置3)与 triggered(激发,位置1),每组内每条带注入角色
/// (条目显式 role 优先;缺省:常驻 → system,激发 → user)。
#[derive(Debug, Default)]
pub(crate) struct WorldText {
    /// 常态条目(位置3):role=system 拼入 system 文本;role=user/assistant 作独立消息紧跟 system
    pub constant: Vec<WorldInjection>,
    /// 激发条目(位置1):role=user 追加最新用户消息尾部;role=assistant 作独立消息;
    /// role=system 在尾部钳制为 user
    pub triggered: Vec<WorldInjection>,
}

impl WorldInjection {
    /// 用户世界书条目(角色卡内嵌 character_book + 独立世界书)
    pub(crate) fn entry(role: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
            state_block: false,
            at_depth: None,
        }
    }

    /// ST `@D`（position=4）深度注入条目
    pub(crate) fn entry_at_depth(
        role: impl Into<String>,
        text: impl Into<String>,
        depth: i64,
    ) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
            state_block: false,
            at_depth: Some(depth.max(0)),
        }
    }

    /// 引擎生成的变量状态块(见 [`WorldInjection::state_block`] 字段说明)
    pub(crate) fn state_block(role: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
            state_block: true,
            at_depth: None,
        }
    }

    /// 解析条目注入角色:显式 role 优先;缺省 constant → system,激发 → user
    fn from_entry(e: &crate::parsing::world_book::WorldEntry, default_role: &str) -> String {
        e.role.as_deref().unwrap_or(default_role).to_string()
    }
}

/// 分组建世界书文本:常态(constant=true → 位置3)与激发(触发命中 → 位置1)各一组。
/// 每组内部保持 entries 传入顺序(collect_entries 已按 position→order→id 排序)。
/// 兼容入口:空渲染上下文(无 getwi/getqr 等外部数据,仅变量树)。
pub(crate) fn collect_world_text_grouped(
    entries: &[crate::parsing::world_book::WorldEntry],
    history: &[crate::models::types::MessageRecord],
    assistant_vars: &mut AssistantVars,
) -> WorldText {
    let mut ctx = crate::parsing::assistant::RenderCtx::new(assistant_vars);
    collect_world_text_grouped_with(entries, history, &mut ctx)
}

/// 分组建世界书文本(带渲染上下文,默认开启有界递归深度 3,无粘性/预算限制)
pub(crate) fn collect_world_text_grouped_with(
    entries: &[crate::parsing::world_book::WorldEntry],
    history: &[crate::models::types::MessageRecord],
    ctx: &mut crate::parsing::assistant::RenderCtx<'_>,
) -> WorldText {
    collect_world_text_grouped_with_opts(entries, history, ctx, WorldScanOptions::default())
}

/// 完整 ST 语义世界书分组收集(C7):
/// - 支持有界递归扫描(深度上限 `max_recursion_depth`,尊重 `exclude_recursion`/`prevent_recursion`/`delay_until_recursion`)
/// - 支持会话级 `sticky` / `cooldown` 状态跟踪(按 user 回合数,回滚自动清理)
/// - 支持 `@D`（`position == 4`）深度标注与角色保留
/// - 支持激发条目总字符预算裁剪(按 `(order, id)` 优先级保留高优条目)
pub(crate) fn collect_world_text_grouped_with_opts(
    entries: &[crate::parsing::world_book::WorldEntry],
    history: &[crate::models::types::MessageRecord],
    ctx: &mut crate::parsing::assistant::RenderCtx<'_>,
    mut opts: WorldScanOptions<'_>,
) -> WorldText {
    use crate::parsing::assistant::{apply_entry_decorators, render_assistant_content_with};
    use crate::parsing::world_book::{entry_matches_texts, entry_probability_pass};
    use crate::services::prompt_kit::{world_entry_roll, world_entry_text, WorldScanPool};
    let mut world = WorldText::default();
    if entries.is_empty() {
        return world;
    }
    let mut scan_texts: Vec<String> = Vec::new();
    let mut scan_is_user: Vec<bool> = Vec::new();
    for m in history {
        if m.role == "user" {
            scan_texts.push(m.content.clone());
            scan_is_user.push(true);
        } else if m.role == "assistant" {
            scan_texts.push(m.content.clone());
            scan_is_user.push(false);
        }
    }
    let user_turn = scan_is_user.iter().filter(|u| **u).count();
    if let Some(timing) = opts.timing.as_deref_mut() {
        // 历史回滚/重生成/清空时自动清理未来回合的残留粘性/冷却记录
        timing.retain(|_, st| st.triggered_at <= user_turn);
    }

    let needs_lowered = entries
        .iter()
        .any(|e| e.enabled && !e.constant && crate::parsing::world_book::entry_needs_lowered(e));
    let scan_pool = WorldScanPool::new(&scan_texts, &scan_is_user);
    let scan_pool = if needs_lowered {
        scan_pool.with_lowered()
    } else {
        scan_pool
    };

    let mut constant_parts: Vec<WorldInjection> = Vec::new();
    let mut allowed = vec![false; entries.len()];
    let mut activated: Vec<Option<String>> = vec![None; entries.len()];
    let mut recursion_sources: Vec<String> = Vec::new();

    // 第 0 轮:按原顺序执行 @@ 装饰器(保留 var/set 副作用顺序),同步处理常驻与首轮激发
    for (idx, e) in entries.iter().enumerate() {
        if !e.enabled {
            continue;
        }
        if !apply_entry_decorators(e, ctx) {
            continue;
        }
        allowed[idx] = true;
        if e.constant {
            let rendered = render_assistant_content_with(&e.content, ctx);
            if !rendered.trim().is_empty() {
                if !e.st.prevent_recursion {
                    recursion_sources.push(rendered.clone());
                }
                let formatted = world_entry_text(&e.comment, &rendered, true);
                let inj = if e.position == 4 {
                    WorldInjection::entry_at_depth(
                        WorldInjection::from_entry(e, "system"),
                        formatted,
                        e.depth,
                    )
                } else {
                    WorldInjection::entry(WorldInjection::from_entry(e, "system"), formatted)
                };
                constant_parts.push(inj);
            }
            continue;
        }

        // 检查会话级粘性/冷却状态(仅在有 user 回合时生效)
        let mut sticky_hit = false;
        if user_turn > 0 {
            if let Some(st) = opts.timing.as_deref().and_then(|t| t.get(&e.id)) {
                if e.sticky > 0 && user_turn > st.triggered_at && user_turn <= st.sticky_until {
                    sticky_hit = true;
                } else if e.cooldown > 0
                    && user_turn > st.triggered_at
                    && user_turn <= st.cooldown_until
                {
                    // 冷却期中,跳过本轮(含递归阶段)
                    allowed[idx] = false;
                    continue;
                }
            }
        }
        if !sticky_hit && e.st.delay_until_recursion {
            continue;
        }
        // @D(position=4) 的 depth 是插入深度而非扫描窗口,未声明 scan_depth 时兜底 4;
        // 其余位置沿用 e.depth 兼容存量卡行为。
        let window_fallback = if e.position == 4 { 4 } else { e.depth };
        let hit = sticky_hit || scan_pool.triggered_hits(e, window_fallback, world_entry_roll());
        if !hit {
            continue;
        }
        if !e.content.trim().is_empty() {
            let rendered = render_assistant_content_with(&e.content, ctx);
            if !rendered.trim().is_empty() {
                if !e.st.prevent_recursion {
                    recursion_sources.push(rendered.clone());
                }
                if !sticky_hit && user_turn > 0 && (e.sticky > 0 || e.cooldown > 0) {
                    if let Some(timing) = opts.timing.as_deref_mut() {
                        let s = e.sticky.max(0) as usize;
                        let c = e.cooldown.max(0) as usize;
                        timing.insert(
                            e.id,
                            WorldTimingState {
                                triggered_at: user_turn,
                                sticky_until: user_turn + s,
                                cooldown_until: user_turn + s + c,
                            },
                        );
                    }
                }
                activated[idx] = Some(rendered);
            }
        }
    }

    // 有界递归扫描(深度 1..=max_recursion_depth,防循环,仅在有非空触发源且存在 user 历史时运行)
    if user_turn > 0 && opts.max_recursion_depth > 0 {
        for _step in 0..opts.max_recursion_depth {
            if recursion_sources.is_empty() {
                break;
            }
            let mut next_sources: Vec<String> = Vec::new();
            for (idx, e) in entries.iter().enumerate() {
                if !allowed[idx] || e.constant || activated[idx].is_some() || e.st.exclude_recursion
                {
                    continue;
                }
                if !entry_matches_texts(e, &recursion_sources)
                    || !entry_probability_pass(e, world_entry_roll())
                {
                    continue;
                }
                if !e.content.trim().is_empty() {
                    let rendered = render_assistant_content_with(&e.content, ctx);
                    if !rendered.trim().is_empty() {
                        if !e.st.prevent_recursion {
                            next_sources.push(rendered.clone());
                        }
                        if e.sticky > 0 || e.cooldown > 0 {
                            if let Some(timing) = opts.timing.as_deref_mut() {
                                let s = e.sticky.max(0) as usize;
                                let c = e.cooldown.max(0) as usize;
                                timing.insert(
                                    e.id,
                                    WorldTimingState {
                                        triggered_at: user_turn,
                                        sticky_until: user_turn + s,
                                        cooldown_until: user_turn + s + c,
                                    },
                                );
                            }
                        }
                        activated[idx] = Some(rendered);
                    }
                }
            }
            recursion_sources = next_sources;
        }
    }

    // Token/字符预算裁剪:超出预算时按 (order, id) 优先级保留高优激发条目,输出仍保原始序
    let keep_mask: Vec<bool> = if let Some(budget) = opts.max_triggered_chars {
        let mut candidates: Vec<(i64, i64, usize, usize)> = activated
            .iter()
            .enumerate()
            .filter_map(|(idx, r)| {
                r.as_ref().map(|text| {
                    (
                        entries[idx].order,
                        entries[idx].id,
                        idx,
                        text.chars().count(),
                    )
                })
            })
            .collect();
        candidates.sort_by_key(|(order, id, _, _)| (*order, *id));
        let mut used = 0usize;
        let mut mask = vec![false; entries.len()];
        for (_, _, idx, len) in candidates {
            if used == 0 || used + len <= budget {
                used += len;
                mask[idx] = true;
            }
        }
        mask
    } else {
        activated.iter().map(|r| r.is_some()).collect()
    };

    let mut triggered_parts: Vec<WorldInjection> = Vec::new();
    for (idx, rendered_opt) in activated.into_iter().enumerate() {
        if !keep_mask[idx] {
            continue;
        }
        let Some(rendered) = rendered_opt else {
            continue;
        };
        let e = &entries[idx];
        let formatted = world_entry_text(&e.comment, &rendered, true);
        let inj = if e.position == 4 {
            WorldInjection::entry_at_depth(
                WorldInjection::from_entry(e, "system"),
                formatted,
                e.depth,
            )
        } else {
            WorldInjection::entry(WorldInjection::from_entry(e, "user"), formatted)
        };
        triggered_parts.push(inj);
    }

    world.constant = constant_parts;
    world.triggered = triggered_parts;
    world
}

/// 兼容合并视图(旧行为:常态与激发混为一段文本;运行时请用 collect_world_text_grouped
/// 分组注入,本函数仅测试用)
#[cfg(test)]
fn collect_world_text(
    entries: &[crate::parsing::world_book::WorldEntry],
    history: &[crate::models::types::MessageRecord],
    assistant_vars: &mut AssistantVars,
) -> Option<String> {
    let g = collect_world_text_grouped(entries, history, assistant_vars);
    let mut parts: Vec<String> = Vec::new();
    if !g.constant.is_empty() {
        parts.push(
            g.constant
                .iter()
                .map(|i| i.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
        );
    }
    if !g.triggered.is_empty() {
        parts.push(
            g.triggered
                .iter()
                .map(|i| i.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
        );
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("世界书设定:\n{}", parts.join("\n\n")))
    }
}

/// 变量树状态块文本(供 make_state_block_with_contract / 测试使用)
fn state_block_text(vars: &AssistantVars) -> String {
    format!(
        "[当前状态]\n{}\n\n[状态更新协议]\n状态变化时必须在本轮输出 <UpdateVariable> 块\
         (JSONPatch 数组,支持 replace / delta / addvar / remove,路径对应当前状态的键);\
         无变化则不要输出。示例:\n\
         <UpdateVariable><JSONPatch>[{{\"op\":\"replace\",\"path\":\"/hp\",\"value\":88}}]</JSONPatch></UpdateVariable>\n\
         除该块外不要输出任何自定义标签。",
        vars.to_json()
    )
}

/// 契约驱动的状态块注入(P5):契约存在时状态文本经 build_state_prompt 裁剪
/// (dueFields + observe,只暴露到期字段与依赖,替代整树 to_json —— G4 增量裁剪),
/// 且本轮无到期字段时不再注入状态块(变量本轮不更新,正文也不承载状态)。
/// 无契约(存量卡)走整树兼容路径(文档 D-2)。
pub(super) fn make_state_block_with_contract(
    vars: &AssistantVars,
    role: &str,
    contract: Option<&crate::contracts::Contract>,
    turn_id: u64,
) -> Option<WorldInjection> {
    if vars.is_empty() {
        return None;
    }
    let text = match contract {
        Some(c) => {
            let (state_text, _due) =
                crate::contracts::build_state_prompt(Some(c), vars.tree(), turn_id);
            if state_text.is_empty() {
                // 本轮无到期字段:变量不更新,正文也不注入状态块
                return None;
            }
            format!(
                "[当前状态]\n{state_text}\n\n[状态更新协议]\n状态变化时必须在本轮输出 <UpdateVariable> 块\
                 (JSONPatch 数组,支持 replace / delta / addvar / remove,路径对应当前状态的键);\
                 无变化则不要输出。示例:\n\
                 <UpdateVariable><JSONPatch>[{{\"op\":\"replace\",\"path\":\"/hp\",\"value\":88}}]</JSONPatch></UpdateVariable>\n\
                 除该块外不要输出任何自定义标签。"
            )
        }
        // 无契约(存量卡):整树兼容路径,与历史 make_state_block 行为逐字一致
        None => state_block_text(vars),
    };
    Some(WorldInjection::state_block(role, text))
}

/// 兼容视图(测试用):状态块并入既有世界书文本末尾
#[cfg(test)]
fn append_state_block(world_text: Option<String>, vars: &AssistantVars) -> Option<String> {
    if vars.is_empty() {
        return world_text;
    }
    let state_block = state_block_text(vars);
    Some(match world_text {
        Some(existing) => format!("{existing}\n\n{state_block}"),
        None => state_block,
    })
}

/// 注:本文件原有的 `simple_roll()` 已于 2026-09-14 移除——激发概率的 roll 来源统一收敛到
/// `crate::services::prompt_kit::world_entry_roll()`(此前与 generate-raw 侧各自实现,
/// 来源不同导致同轮行为不可复现地分叉)。若需随机 roll,请调用该单点函数,勿再写一份。
#[cfg(test)]
#[path = "worldbook_tests.rs"]
mod tests;
