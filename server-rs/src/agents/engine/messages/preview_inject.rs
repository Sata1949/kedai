// GENERATE / RENDER / @INJECT / injectPrompt 统一分离归类与只读预览收集（CARD-L1，2026-12-15）。
//
// 为什么抽为共享模块：
//   - 运行期（`context.rs`）与提示词预览端点（`api/settings/prompt.rs`）必须走同一套标签分离与
//     归类逻辑，避免两处各写一套导致预览与真实下发漂移；
//   - 预览入口严格只读：仅在内存克隆 `AssistantVars` 与临时 `ScopeVars`，绝不落库、不动
//     `world_timing`、不传入聊天正文 `history`（防 EJS 泄露聊天正文或产生变量持久化副作用）。
use super::{parse_inject_insertion, InjectAt, InjectInsertion};
use crate::parsing::assistant::{
    collect_generate_entries_with, collect_init_vars, render_assistant_content_with, AssistantVars,
    CharacterCtx, GenerateEntry, InjectTag, InjectedPrompt, RenderCtx, RenderCtxData,
};
use crate::parsing::world_book::WorldEntry;

/// 只读提示词预览用的注入层快照（CARD-L1）。
#[derive(Debug, Default)]
pub(crate) struct PreviewInjectLayers {
    /// `[GENERATE:BEFORE]` / `[RENDER:BEFORE]`（拼入 system 首部）
    pub generate_before: Vec<String>,
    /// `[GENERATE:AFTER]` / `[RENDER:AFTER]` 与 EJS `injectPrompt(...)`（拼入 system 尾部）
    pub generate_after: Vec<String>,
    /// `@INJECT` / `[GENERATE:idx]` / `[GENERATE:REGEX]` 精准消息插入：`(标签, role, 正文)`
    pub insertions: Vec<(String, String, String)>,
}

/// 从世界书条目中分离 `[GENERATE]`/`[RENDER]` 与 `@INJECT` 条目，返回 `(generate_entries, inject_insertions, world_entries)`。
pub(in crate::agents::engine) fn separate_inject_entries(
    entries: &[WorldEntry],
    render_ctx: &mut RenderCtx<'_>,
) -> (
    Vec<GenerateEntry>,
    Vec<(InjectInsertion, String)>,
    Vec<WorldEntry>,
) {
    let (generate_entries, mut normal_entries) = collect_generate_entries_with(entries, render_ctx);
    let mut inject_insertions: Vec<(InjectInsertion, String)> = Vec::new();
    let mut world_entries: Vec<WorldEntry> = Vec::new();
    for e in normal_entries.drain(..) {
        if let Some(spec) = parse_inject_insertion(&e.comment) {
            if !e.enabled {
                let rendered = render_assistant_content_with(&e.content, render_ctx);
                if !rendered.trim().is_empty() {
                    inject_insertions.push((spec, rendered));
                }
            }
            continue;
        }
        world_entries.push(e);
    }
    (generate_entries, inject_insertions, world_entries)
}

/// 将 `generate_entries` 与 `injectPrompt(...)` 清单按运行期口径归类到
/// `generate_before` / `generate_after` / `inject_insertions`。
pub(in crate::agents::engine) fn classify_inject_layers(
    generate_entries: &[GenerateEntry],
    inject_insertions: &mut Vec<(InjectInsertion, String)>,
    mut injected_prompts: Vec<InjectedPrompt>,
) -> (Vec<String>, Vec<String>) {
    let mut generate_before: Vec<String> = Vec::new();
    let mut generate_after: Vec<String> = Vec::new();
    for ge in generate_entries {
        if ge.rendered.trim().is_empty() {
            continue;
        }
        match &ge.tag {
            InjectTag::GenerateBefore | InjectTag::RenderBefore => {
                generate_before.push(ge.rendered.clone());
            }
            InjectTag::GenerateAfter | InjectTag::RenderAfter => {
                generate_after.push(ge.rendered.clone());
            }
            InjectTag::GenerateIndex { idx, before } => {
                let pos = if *before {
                    *idx as i64
                } else {
                    *idx as i64 + 1
                };
                inject_insertions.push((
                    InjectInsertion::Pos {
                        pos,
                        role: "user".into(),
                    },
                    ge.rendered.clone(),
                ));
            }
            InjectTag::GenerateRegex { pattern, .. } => {
                inject_insertions.push((
                    InjectInsertion::Regex {
                        pattern: pattern.clone(),
                        at: InjectAt::After,
                        role: "user".into(),
                    },
                    ge.rendered.clone(),
                ));
            }
            _ => {}
        }
    }
    injected_prompts.sort_by_key(|p| (p.order, p.position));
    for p in injected_prompts {
        if !p.prompt.trim().is_empty() {
            generate_after.push(p.prompt);
        }
    }
    (generate_before, generate_after)
}

fn describe_insertion(spec: &InjectInsertion) -> (String, String) {
    match spec {
        InjectInsertion::Pos { pos, role } => (format!("pos={pos}"), role.clone()),
        InjectInsertion::Target {
            target_role,
            index,
            at,
            role,
        } => {
            let side = match at {
                InjectAt::Before => "before",
                InjectAt::After => "after",
            };
            (format!("target={target_role}#{index}:{side}"), role.clone())
        }
        InjectInsertion::Regex { pattern, at, role } => {
            let side = match at {
                InjectAt::Before => "before",
                InjectAt::After => "after",
            };
            let short: String = pattern.chars().take(24).collect();
            (format!("regex={short}:{side}"), role.clone())
        }
        InjectInsertion::Depth { depth, role } => (format!("depth={depth}"), role.clone()),
    }
}

/// 严格只读收集角色扮演预览所需的 `GENERATE`/`RENDER`/`@INJECT`/`injectPrompt` 层。
///
/// 安全与无副作用保证：
/// - 克隆 `assistant_vars` 与局部 `ScopeVars`，绝不写库；
/// - `history: None`，防止不可信模板经 `getChatMessage` 把聊天正文回显进预览。
pub(crate) fn collect_preview_injects(
    entries: &[WorldEntry],
    assistant_vars: &AssistantVars,
    character_name: &str,
    character_description: &str,
    personality: &str,
    scenario: &str,
    mes_example: &str,
) -> PreviewInjectLayers {
    if entries.is_empty() {
        return PreviewInjectLayers::default();
    }
    let mut vars = assistant_vars.clone();
    if vars.is_empty() {
        vars = collect_init_vars(entries);
    }
    let mut scopes = crate::parsing::scopes::ScopeVars::new();
    scopes.sync_chat_tree(&vars);
    let char_ctx = CharacterCtx {
        name: character_name.to_string(),
        description: character_description.to_string(),
        personality: personality.to_string(),
        scenario: scenario.to_string(),
        avatar_url: None,
        mes_example: mes_example.to_string(),
        first_mes: String::new(),
    };
    let mut render_ctx = RenderCtx {
        vars: &mut vars,
        data: RenderCtxData {
            character: Some(&char_ctx),
            world_entries: Some(entries),
            history: None,
            quick_replies: None,
            preset_prompts: None,
            scopes: Some(&mut scopes),
            injected: Vec::new(),
        },
    };
    let (generate_entries, mut inject_insertions, world_entries) =
        separate_inject_entries(entries, &mut render_ctx);
    // 常驻启用条目中的 EJS（如 injectPrompt(...)）在只读副本上求值一次，捕获其注册的注入片段
    for e in &world_entries {
        if e.enabled && e.constant {
            let _ = render_assistant_content_with(&e.content, &mut render_ctx);
        }
    }
    let injected_prompts = std::mem::take(&mut render_ctx.data.injected);
    let (generate_before, generate_after) =
        classify_inject_layers(&generate_entries, &mut inject_insertions, injected_prompts);
    let insertions = inject_insertions
        .into_iter()
        .map(|(spec, content)| {
            let (label, role) = describe_insertion(&spec);
            (label, role, content)
        })
        .collect();
    PreviewInjectLayers {
        generate_before,
        generate_after,
        insertions,
    }
}
