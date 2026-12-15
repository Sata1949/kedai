//! 主 Agent 提示词读写与分层预览端点。
use crate::api::app_state::AppState;
use crate::api::json_body::JsonBody;
use crate::api::{internal, not_found, validation};
use crate::services::pov::{parse_pov_mode, pov_anchor};
use crate::services::settings_service::AppMode;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;

use super::ModeQuery;

/// 按模式取运行时主提示词文件服务(RTSPLIT-1)。
///
/// 两模式各一份文件:`AGENTS_RUNTIME.md`(角色扮演,创作向) /
/// `AGENTS_RUNTIME.task.md`(任务,缺省为空 = 不注入)。取错文件就等于把创作指令
/// 塞进任务执行,故读写与预览三处统一走本函数,不在调用点各写一次 match。
fn runtime_prompt_for(
    state: &AppState,
    mode: AppMode,
) -> &std::sync::Arc<crate::services::runtime_prompt_service::RuntimePromptService> {
    match mode {
        AppMode::Task => &state.runtime_prompt_task,
        AppMode::Roleplay => &state.runtime_prompt,
    }
}

fn mode_wire(mode: AppMode) -> &'static str {
    match mode {
        AppMode::Task => "task",
        AppMode::Roleplay => "roleplay",
    }
}

/// GET /api/settings/agent-prompt?mode=roleplay|task:读取对应模式的运行时主 Agent 提示词。
/// 新文件缺失时由共享文件服务兼容读取/迁移旧 AGENTS_RUNTIME.md(仅角色扮演侧)。
///
/// 用 `read_optional` 而非 `read`:**文件不存在不是错误**。任务侧刻意没有内置默认
/// (`new_task` 的 `builtin_default = false`),首次打开设置页时该文件必然还不存在——
/// 若走 `read` 就会回 404,前端把它显示成「读取失败」,而这其实是「还没配置」。
/// 角色扮演侧行为不变:文件缺失会先回退旧文件迁移、再回退内置默认,故一般不会走到 None。
pub async fn get_agent_prompt(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ModeQuery>,
) -> Response {
    let mode = query.app_mode();
    let service = runtime_prompt_for(&state, mode);
    let path = service.path().display().to_string();
    match service.read_optional() {
        Ok(content) => Json(json!({
            "ok": true,
            "path": path,
            "mode": mode_wire(mode),
            "content": content.unwrap_or_default(),
        }))
        .into_response(),
        Err(e) => not_found(e),
    }
}

#[derive(Deserialize)]
pub struct SaveAgentPromptBody {
    pub content: String,
}

#[derive(Deserialize, Default)]
pub struct PromptPreviewQuery {
    pub session_id: Option<String>,
    pub character_id: Option<String>,
    /// 预览按哪个模式的合并设置:roleplay(缺省,兼容旧客户端)| task
    pub mode: Option<String>,
}

#[derive(Serialize)]
struct PromptPreviewLayer {
    source: String,
    role: String,
    layer: u8,
    order: usize,
    content: String,
}

/// 预览响应的线格式载体(WB-E 批 2,遗留 L31):此前响应由 `json!` 手工拼,字段集合与
/// `web/src/api/types.ts` 的 `PromptPreview` 无机器比对——后端加字段、前端漏改不报错。
/// 改为结构体后即可登记进 `tools/check-contract.mjs`(该脚本按 `pub struct` 取字段集合)。
/// `warnings` 恒下发数组(空集也带),内容是**结构化码**,中文文案在
/// `web/src/utils/promptWarnings.ts` 单一出处映射。
#[derive(Serialize)]
pub struct PromptPreviewResponse {
    ok: bool,
    /// 本份预览属于哪个模式(RTSPLIT-2):前端在异步响应回来时据此判断
    /// 「这份结果是不是我已经切走的那个模式的」,不匹配就丢弃并重拉。
    /// 缺这个字段时前端无从自证,切模式瞬间的旧响应会静默覆盖新模式的预览。
    mode: &'static str,
    note: &'static str,
    layers: Vec<PromptPreviewLayer>,
    warnings: Vec<&'static str>,
}

fn push_preview_layer(
    layers: &mut Vec<PromptPreviewLayer>,
    source: impl Into<String>,
    role: impl Into<String>,
    layer: u8,
    content: impl Into<String>,
) {
    let content = content.into();
    if content.trim().is_empty() {
        return;
    }
    layers.push(PromptPreviewLayer {
        source: source.into(),
        role: role.into(),
        layer,
        order: layers.len(),
        content,
    });
}

fn stable_history_hash(text: &str) -> String {
    // 非加密用途：只用于预览中识别“内容是否变化”，不返回原文。
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// GET /api/settings/prompt-preview：按最终注入顺序输出来源层。
/// 历史层仅含 role/字符长度/稳定哈希，绝不返回聊天正文或连接密钥。
pub async fn prompt_preview(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PromptPreviewQuery>,
) -> Response {
    let mut layers = Vec::new();
    // WB-E 提示层(遗留 L31):告警以**结构化码**输出,中文文案在前端单一出处映射
    // (`web/src/utils/promptWarnings.ts`),避免提示词面文案在两侧分叉。
    let mut warnings: Vec<&'static str> = Vec::new();
    // 角色卡里是否有「会进 system 的常驻条目」:None = 本次预览没带角色卡上下文(无从判定)。
    let mut constant_system_entry: Option<bool> = None;
    // 模式解析提前到取运行时提示词之前(RTSPLIT-1):两份文件,取错就等于把创作指令
    // 塞进任务执行。缺省/未知值按 roleplay(旧客户端零变化)。
    let mode = match query.mode.as_deref() {
        Some("task") => AppMode::Task,
        _ => AppMode::Roleplay,
    };
    match runtime_prompt_for(&state, mode).read_optional() {
        Ok(Some(runtime)) => {
            push_preview_layer(&mut layers, "runtime_prompt", "system", 5, runtime)
        }
        Ok(None) => {}
        Err(error) => return internal(error),
    }

    // 预览按模式走 for_mode 合并值(docs/契约-协议与配置.md 第五节):
    // task 为覆盖层合并后的有效设置,agent_system_prompt 经类型级隔离转换
    // (None 已注入内置任务默认词)。
    let settings = state.settings_snapshot().for_mode(mode);
    // 用户设定快照(USERPERSONA-1):角色扮演专属;task 预览不 push。
    let user_persona = state
        .user_persona
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get()
        .clone();
    let user_persona_block = user_persona.block();
    // 文学能力包(LIT-3):两段值取自设置层方法(开关判定 + 文本单一出处)。此处先取好——
    // 下方若干 push 会按值移动 settings 的字段(如 reflect_advice_prompt),之后再借用会编译错。
    let literary_tail = settings.literary_system_tail();
    let literary_note = settings.literary_user_note();
    // 文学能力包(LIT-6):位置 0 文风素材段(开关关或预设为空 → None)
    let literary_style = settings.literary_style_note();
    // 自定义模板缺 `{{world_info}}` → 角色卡常驻条目按「Custom Prompt 完整替换」契约不注入
    // (引擎状态块除外)。判据与引擎侧 `messages/build.rs` 的 `has_world_placeholder` 同一占位符字面;
    // 契约不改,只补可见性。任务模式不适用(世界书由引擎拼装,不经模板占位符)。
    let template_missing_world_info = matches!(mode, AppMode::Roleplay)
        && !settings.agent_system_prompt.0.trim().is_empty()
        && !settings.agent_system_prompt.0.contains("{{world_info}}");

    // agent_system_prompt 为 RoleplayPromptConfig(WP7),.0 取字符串
    if settings.agent_system_prompt.0.trim().is_empty() {
        // 空值回退文案按模式区分:roleplay 空 = 用内置人设模板;
        // task 走到这里 = 覆盖层 Some("") 显式清空(None 已被 for_mode 注入任务默认词)
        let fallback = match mode {
            AppMode::Task => "任务模式 Agent 系统提示词已显式清空,执行时仅注入下方三层固定提示词",
            AppMode::Roleplay => "内置默认角色扮演 / 文学创作模板（运行时按角色展开）",
        };
        push_preview_layer(&mut layers, "default_template", "system", 5, fallback);
    } else {
        push_preview_layer(
            &mut layers,
            "custom_template",
            "system",
            5,
            settings.agent_system_prompt.0.clone(),
        );
    }

    // USERPERSONA-1:【用户角色】段在模板之后、simple/complex 注入之前;
    // 与真实 build 的拼装位置一致(block() 单一出处)。
    if matches!(mode, AppMode::Roleplay) {
        if let Some(block) = user_persona_block.as_deref() {
            push_preview_layer(&mut layers, "user_persona", "system", 3, block);
        }
    }

    // task 模式追加规划器/执行者/汇总者三层固定提示词(单一来源 task_service/prompt.rs)
    if matches!(mode, AppMode::Task) {
        use crate::services::task_service::prompt as task_prompts;
        push_preview_layer(
            &mut layers,
            "task_planner_prompt",
            "system",
            5,
            task_prompts::PLANNER_PROMPT,
        );
        push_preview_layer(
            &mut layers,
            "task_executor_prompt",
            "system",
            5,
            task_prompts::EXECUTOR_PROMPT,
        );
        // 执行者工具纪律段(提交 3 · D3-c):**条件注入**——只有本轮真的下发了工具时
        // 才追加在 EXECUTOR_PROMPT 之后(legacy 的步骤没有工具,不发这一段)。
        // 预览无「本轮有没有工具」的概念,故按「工具档」形态展示;口径写进
        // docs/契约-协议与配置.md 第五节,避免读者以为它恒在。
        push_preview_layer(
            &mut layers,
            "task_executor_tool_discipline",
            "system",
            5,
            task_prompts::EXECUTOR_TOOL_DISCIPLINE,
        );
        // 写盘优先纪律段(TMR-1):同样是**条件注入**——仅当本轮实际下发工作区写工具
        // (`fs_write`/`fs_edit`/`fs_patch`)时追加。预览按「工具档」形态展示,与上一条
        // 同口径(见 docs/契约-协议与配置.md 第五节)。
        push_preview_layer(
            &mut layers,
            "task_executor_write_first_discipline",
            "system",
            5,
            task_prompts::EXECUTOR_WRITE_FIRST_DISCIPLINE,
        );
        // 视觉验证纪律段(视觉能力包 D4;修复批次扩充到「任一图像工具」):同样是
        // **条件注入**——仅当本轮工具面含图像工具(视觉三件 ∪ screenshot)时追加在
        // 工具纪律之后。预览按「工具档」形态展示(与上一条同口径)。
        push_preview_layer(
            &mut layers,
            "task_executor_vision_discipline",
            "system",
            5,
            task_prompts::VISION_VERIFY_DISCIPLINE,
        );
        push_preview_layer(
            &mut layers,
            "task_summarizer_prompt",
            "system",
            5,
            task_prompts::SUMMARIZER_PROMPT,
        );
    }

    // 任务模式注入**恒隔离**(TM-SET-2):task 模式一律不推送注入层——预览必须与真实
    // 下发一致(docs/契约-协议与配置.md 第五节)。该行为原由 task_prompt_inject_enabled
    // 门控(2026-09-10 F2 实跑修复的默认侧);开关退役后固定为「不注入」,无恢复通道。
    let inject_gated = matches!(mode, AppMode::Task);
    if !inject_gated {
        let inject = state
            .prompt_inject
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get()
            .clone();
        match inject.mode {
            crate::services::prompt_inject_service::InjectMode::Simple => push_preview_layer(
                &mut layers,
                "simple_inject",
                "system",
                4,
                inject.simple_inject_text(),
            ),
            crate::services::prompt_inject_service::InjectMode::Complex => {
                for floor in inject.enabled_floors_sorted() {
                    push_preview_layer(
                        &mut layers,
                        format!("complex_floor:{}", floor.name),
                        floor.role.as_str(),
                        4,
                        floor.content.clone(),
                    );
                }
            }
        }
    }

    // 文学能力包(LIT-3):位置 4(system 尾)增强段——在注入层之后(真实下发顺序:
    // 简单注入/楼层 → 禁词提示 → 文学增强段 → system 压入消息)。判据与文本单一出处
    // 在设置层方法;角色扮演侧专属(task 模式不经引擎装配点,不推送)。
    if matches!(mode, AppMode::Roleplay) {
        if let Some(tail) = literary_tail {
            push_preview_layer(&mut layers, "literary_enhancement", "system", 4, tail);
        }
    }

    // POV-1:角色卡上下文提前读取——锚定文案需要角色名,而锚定层必须排在角色卡层之前;
    // 推送顺序保持 runtime → 模板 → 注入 → 文学 → 锚定 → 角色卡 → 世界书。
    let (preview_character, preview_entries) = match query.character_id.as_deref() {
        Some(character_id) => {
            // 角色卡 + 世界书条目读取(同步 SQLite)合并进同一阻塞任务(DB 并发改造)
            let cid = character_id.to_string();
            let characters = state.characters.clone();
            let world_books = state.world_books.clone();
            let (character, wb_entries) = state
                .db_call(move || {
                    let character = characters.get(&cid);
                    let entries = character
                        .as_ref()
                        .map(|_| world_books.collect_entries_for_character(&cid))
                        .unwrap_or_default();
                    (character, entries)
                })
                .await
                .unwrap_or((None, Vec::new()));
            match character {
                Some(character) => {
                    let mut entries = character
                        .data_raw
                        .as_ref()
                        .map(crate::parsing::world_book::character_book_entries)
                        .unwrap_or_default();
                    entries.extend(wb_entries);
                    (Some(character), entries)
                }
                None => (None, Vec::new()),
            }
        }
        None => (None, Vec::new()),
    };

    // 人称锚定(POV-1):与引擎 build 层同判据、同 helper;简单/复杂模式都展示。
    // 未知视角值同时给结构化告警码(前端文案映射在 utils/promptWarnings.ts)。
    if matches!(mode, AppMode::Roleplay) {
        let pov_inject = state
            .prompt_inject
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get()
            .clone();
        let pov_mode = if pov_inject.simple.perspective_enabled {
            parse_pov_mode(&pov_inject.simple.perspective)
        } else {
            None
        };
        if pov_inject.simple.perspective_enabled && pov_mode.is_none() {
            warnings.push("perspective_unknown");
        }
        let char_name = preview_character
            .as_ref()
            .map(|c| c.chara_name.as_str())
            .unwrap_or("角色");
        push_preview_layer(
            &mut layers,
            "pov_anchor",
            "system",
            4,
            pov_anchor(pov_mode, char_name, user_persona.user_name()),
        );
    }

    // 角色卡层(位置 3):仅在带角色卡上下文时展示。
    if let Some(character) = &preview_character {
        // 常驻条目中真正会被 {{world_info}} 带走的子集(role 缺省即 system,与引擎 sys_world 同判据)
        constant_system_entry = Some(preview_entries.iter().any(|entry| {
            entry.enabled && entry.constant && entry.role.as_deref().unwrap_or("system") == "system"
        }));
        // CARD-1:角色卡层改为 metadata——不再冒充 system 层。模板是否真把
        // description/personality/scenario/mes_example 送进 system,取决于模板占位符;
        // 内容原样展示供用户对照,不在这里二次拼装成一条假 system。
        let mut card_text = format!(
            "角色名：{}\n角色描述：{}",
            character.chara_name, character.description
        );
        let raw = character.data_raw.as_ref();
        for (label, key) in [
            ("性格", "personality"),
            ("场景", "scenario"),
            ("对话示例", "mes_example"),
        ] {
            if let Some(value) = raw
                .and_then(|r| r.get(key))
                .and_then(|v| v.as_str())
                .filter(|v| !v.trim().is_empty())
            {
                card_text.push_str(&format!("\n{label}：{value}"));
            }
        }
        card_text.push_str(
            "\n（供 {{character_description}} / {{personality}} / {{scenario}} / {{mes_example_block}} 宏展开；是否进入 system 取决于模板）",
        );
        push_preview_layer(
            &mut layers,
            "character_card_metadata",
            "metadata",
            3,
            card_text,
        );
        let summary = preview_entries
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| {
                format!(
                    "[{}] kind={} role={} length={} hash={}",
                    entry.comment,
                    if entry.constant {
                        "constant"
                    } else {
                        "triggered"
                    },
                    entry
                        .role
                        .as_deref()
                        .unwrap_or(if entry.constant { "system" } else { "user" }),
                    entry.content.chars().count(),
                    stable_history_hash(&entry.content),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        push_preview_layer(&mut layers, "world_book", "metadata", 3, summary);

        // CARD-L1：角色扮演预览严格只读收集 [GENERATE:BEFORE/AFTER]、[RENDER:*]、@INJECT 与
        // EJS injectPrompt，与引擎运行期共用归类实现，绝不落库且不触碰聊天正文。
        if matches!(mode, AppMode::Roleplay) && !preview_entries.is_empty() {
            let vars_snapshot = match query.session_id.as_deref() {
                Some(sid) => {
                    let sessions = state.sessions.clone();
                    let sid = sid.to_string();
                    state
                        .db_call(move || sessions.load_assistant_vars(&sid))
                        .await
                        .unwrap_or_default()
                }
                None => crate::parsing::assistant::AssistantVars::new(),
            };
            let raw_str = |k: &str| {
                raw.and_then(|r| r.get(k))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
            };
            let inject_layers = crate::agents::engine::collect_preview_injects(
                &preview_entries,
                &vars_snapshot,
                &character.chara_name,
                &character.description,
                raw_str("personality"),
                raw_str("scenario"),
                raw_str("mes_example"),
            );
            if !inject_layers.generate_before.is_empty() {
                push_preview_layer(
                    &mut layers,
                    "generate_before",
                    "system",
                    4,
                    inject_layers.generate_before.join("\n\n"),
                );
            }
            if !inject_layers.generate_after.is_empty() {
                push_preview_layer(
                    &mut layers,
                    "generate_after",
                    "system",
                    4,
                    inject_layers.generate_after.join("\n\n"),
                );
            }
            for (label, role, content) in inject_layers.insertions {
                push_preview_layer(
                    &mut layers,
                    format!("inject_insertion:{label}"),
                    role,
                    2,
                    content,
                );
            }
        }
    }

    // 带角色卡上下文时以「确有常驻条目会被静默丢弃」为准,避免在全激发卡上报无信号的警;
    // 裸预览(设置页不选角色)无从判定条目集合,保守告警。
    if template_missing_world_info && constant_system_entry.unwrap_or(true) {
        warnings.push("template_missing_world_info");
    }

    if let Some(session_id) = query.session_id.as_deref() {
        // 历史摘要读取(同步 SQLite)挪进阻塞线程池(DB 并发改造)
        let sessions = state.sessions.clone();
        let sid = session_id.to_string();
        let history = state
            .db_call(move || sessions.get_messages(&sid))
            .await
            .unwrap_or_default();
        let summary = history
            .iter()
            .map(|message| {
                format!(
                    "role={} length={} hash={}",
                    message.role,
                    message.content.chars().count(),
                    stable_history_hash(&message.content)
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        push_preview_layer(&mut layers, "history_summary", "metadata", 2, summary);
    }

    // CARD-1:步骤指令不再以 layer 0 的假层展示——真实下发是运行时追加到 system 末尾,
    // 且 deep/agent 用 planner 步骤(完全不来自当前 flow)。这里只给结构化告警,
    // 避免用户把预览里的顺序当成真实顺序。
    let has_runtime_step_prompt = state
        .flow
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get()
        .filter(|flow| flow.enabled)
        .is_some_and(|flow| {
            flow.steps.iter().any(|step| {
                step.enabled
                    && step
                        .system_prompt
                        .as_deref()
                        .is_some_and(|p| !p.trim().is_empty())
            })
        });
    if matches!(mode, AppMode::Roleplay) && has_runtime_step_prompt {
        warnings.push("step_instruction_runtime_only");
    }

    // 反思提示词 / 反思建议 / 预设尾部:三层都是**角色扮演专属**消费点。
    // 此前没有 mode 门控,而 `for_mode(Task)` 的 reflect_prompt 会从扁平值继承
    // (from_config 默认非空),于是任务预览恒多出一条执行期根本不下发的层——直接
    // 违反本端点自述的「预览即真实下发」。同函数里 literary_* 与 user_persona 早已
    // 有 mode 门控,这三处是漏网(RTSPLIT-4,2026-11-02)。
    if matches!(mode, AppMode::Roleplay) {
        if !settings.reflect_prompt.trim().is_empty() {
            push_preview_layer(
                &mut layers,
                "reflection",
                "system",
                0,
                settings.reflect_prompt,
            );
        }
        if !settings.reflect_advice_prompt.trim().is_empty() {
            push_preview_layer(
                &mut layers,
                "reflection_advice",
                settings.reflect_advice_role.clone(),
                0,
                settings.reflect_advice_prompt,
            );
        }
        // 文学能力包(LIT-3/LIT-6):位置 0 文风段与 Author's Note 段——都在反思建议之后、
        // 预设尾部之前,且**文风段在 AN 段之前**(与真实拼装同序);随尾部角色
        // (preset_tail_role,与真实下发同判据);按 untrusted_boundary 包裹展示
        // (「预览即真实下发」:真实拼装侧即按此包裹)。
        if let Some(style) = literary_style {
            push_preview_layer(
                &mut layers,
                "literary_style",
                settings.preset_tail_role.clone(),
                0,
                crate::services::prompt_kit::untrusted_boundary("literary_style", style),
            );
        }
        if let Some(note) = literary_note {
            push_preview_layer(
                &mut layers,
                "literary_note",
                settings.preset_tail_role.clone(),
                0,
                crate::services::prompt_kit::untrusted_boundary("literary_note", note),
            );
        }
        // 预设尾部提示词(位置 0):同为角色扮演专属
        if !settings.preset_tail_prompt.trim().is_empty() {
            push_preview_layer(
                &mut layers,
                "preset_tail",
                settings.preset_tail_role.clone(),
                0,
                settings.preset_tail_prompt.clone(),
            );
        }
    }

    // 说明文案按模式分叉:任务侧**没有**全量宏系统,只做占位符替换
    // ({{char}}/{{user}}/{{lastUserMessage}} 等),说成「宏在发送时展开」是过度承诺。
    let note = match mode {
        AppMode::Roleplay => {
            "历史仅显示角色、长度与哈希；预览不包含聊天正文或 API Key。模板与注入层按原文展示，宏在发送时展开；步骤指令与工具指南在运行时追加，不在预览层中展示。"
        }
        AppMode::Task => {
            "预览不包含聊天正文或 API Key。任务模式仅展开声明过的占位符({{char}} / {{user}} / {{lastUserMessage}} 等)，其余原样保留；执行者身份、世界书与运行时主提示词按实际下发顺序展示；工具指南与收尾提醒在运行时追加，不在预览层中展示。"
        }
    };

    Json(PromptPreviewResponse {
        ok: true,
        mode: mode_wire(mode),
        note,
        layers,
        warnings,
    })
    .into_response()
}

/// PUT /api/settings/agent-prompt?mode=roleplay|task:原子保存对应模式的运行时主 Agent 提示词。
pub async fn save_agent_prompt(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ModeQuery>,
    JsonBody(body): JsonBody<SaveAgentPromptBody>,
) -> Response {
    let mode = query.app_mode();
    let service = runtime_prompt_for(&state, mode);
    let path = service.path().display().to_string();
    match service.write(&body.content) {
        Ok(_) => Json(json!({ "ok": true, "path": path, "mode": mode_wire(mode) })).into_response(),
        Err(e) => validation(e),
    }
}
