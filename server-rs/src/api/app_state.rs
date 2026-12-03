// 应用共享状态(axum State):汇聚 DB、服务、连接器、引擎、工具
use crate::agents::engine::{AgentEngine, EngineCore, EngineExt, EnginePrompt, EngineStorage};
use crate::config::AppConfig;
use crate::mcp::McpManager;
use crate::models::db::Db;
use crate::services::agent_flow_service::AgentFlowService;
use crate::services::agent_session_service::AgentSessionService;
use crate::services::agent_subtask_service::AgentSubtaskService;
use crate::services::audio_service::AudioService;
use crate::services::character_service::CharacterService;
use crate::services::contract_changelog_service::ContractChangelogService;
use crate::services::executor_service::ExecutorService;
use crate::services::kaleido_state_service::KaleidoStateService;
use crate::services::memory_service::MemoryService;
use crate::services::prompt_inject_service::PromptInjectService;
use crate::services::quick_reply_service::QuickReplyService;
use crate::services::regex_service::RegexScriptService;
use crate::services::runtime_prompt_service::RuntimePromptService;
use crate::services::script_authorization_service::ScriptAuthorizationService;
use crate::services::session_service::SessionService;
use crate::services::settings_service::{AppMode, ConnectorPool, RuntimeSettings};
use crate::services::skill_service::SkillService;
use crate::services::task_service::TaskService;
use crate::services::token_service::TokenService;
use crate::services::undo_service::UndoService;
use crate::services::user_persona_service::UserPersonaService;
use crate::services::user_script_service::UserScriptService;
use crate::services::world_book_service::WorldBookService;
use crate::tools::agent_tools::ToolDeps;
use crate::tools::permissions::ToolPermissionManager;
use crate::tools::registry::ToolRegistry;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{watch, Mutex as AsyncMutex, RwLock};

/// 核心服务组(M4.3 归组):数据层 + 业务服务 + 引擎/工具。
/// 这些是请求处理的主干依赖,由 `AppState` 经 `Deref` 直接透出——
/// `state.db` / `state.sessions` / `state.engine` 等既有访问路径**零改动**,
/// 但结构上已与下面的「运行关注点」分组分离,职责边界可见。
pub struct CoreServices {
    pub config: AppConfig,
    pub engine: Arc<AgentEngine>,
    pub characters: Arc<CharacterService>,
    /// 契约变更历史(阶段 C):append-only 审计 + 回滚源
    pub contract_changelog: Arc<ContractChangelogService>,
    /// 契约注册表(引擎与多步工具共享同一实例;P7 起 HTTP 出口共用)
    pub contract_registry: Arc<crate::contracts::ContractRegistry>,
    /// 契约运行态(P5):KaleidoState 会话级事实源 + 领域 changelog
    pub kaleido_state: Arc<KaleidoStateService>,
    pub sessions: Arc<SessionService>,
    pub agent_sessions: Arc<AgentSessionService>,
    pub world_books: Arc<WorldBookService>,
    pub tool_registry: Arc<ToolRegistry>,
    pub token_service: Arc<Mutex<TokenService>>,
    /// SQLite 句柄(Token 累计统计)
    pub db: Arc<Db>,
    /// 技能库(提示词技能)
    pub skills: Arc<SkillService>,
    /// 子智能体任务(agentgo/agentend)
    pub agent_subtasks: Arc<AgentSubtaskService>,
    /// 当前生效模型(与 engine 内保持一致)
    pub model: Arc<Mutex<String>>,
    /// 运行期设置(API 连接 + 生成参数),前端可编辑并持久化到 data/settings.json
    pub settings: Arc<Mutex<RuntimeSettings>>,
    /// 提示词注入配置(简单模式 + 楼层系统),持久化到 data/prompt_floors.json
    pub prompt_inject: Arc<Mutex<PromptInjectService>>,
    /// 用户设定(角色扮演专属):DATA_DIR/user_persona.json;任务模式不消费
    pub user_persona: Arc<Mutex<UserPersonaService>>,
    /// 全局正则库(IMPHUB ⑥,2026-10-09):跨角色的**显示层**正则,
    /// 持久化到 data/regex_scripts.json;前端与卡级正则合并后应用(全局在前、卡级在后)
    pub regex: Arc<Mutex<RegexScriptService>>,
    /// 音频播放器状态(bgm/ambient 双通道),持久化到 data/audio.json
    pub audio: Arc<Mutex<AudioService>>,
    /// 快速回复(Quick Replies):getqr 的渲染数据源,SQLite 持久化
    pub quick_replies: Arc<QuickReplyService>,
    /// 用户脚本(ScriptTree,阶段三):global 存 SQLite,character 存角色卡 extensions.tavern_helper
    pub user_scripts: Arc<UserScriptService>,
    /// 角色卡脚本授权台账(2026-09-14):后端脚本执行门(fail-closed;known-limitations L12)
    pub script_authorizations: Arc<ScriptAuthorizationService>,
    /// 跨会话记忆蒸馏(落地项 2):按角色维度共享的长期记忆条目
    pub memory: Arc<MemoryService>,
    /// 回退快照(批次 6.1「undo」):写工具逆操作快照的暂存/列表/恢复
    pub undo: Arc<UndoService>,
    /// MCP stdio 客户端(批次 6.2,L3 隔离;默认关)
    pub mcp: Arc<McpManager>,
    /// 任务模式(task 工作台):任务主表 + 子任务 + 后台执行引擎
    pub tasks: Arc<TaskService>,
    /// slash 命令注册表(阶段四 4a)
    pub slash: Arc<crate::slash::SlashRegistry>,
    /// 运行时主 Agent 提示词文件服务(角色扮演:`AGENTS_RUNTIME.md`)
    pub runtime_prompt: Arc<RuntimePromptService>,
    /// 任务模式运行时主提示词文件服务(`AGENTS_RUNTIME.task.md`,RTSPLIT-1)
    pub runtime_prompt_task: Arc<RuntimePromptService>,
    /// 自定义 Agent 执行流程(custom 模式),持久化到 data/agent_flows.json
    pub flow: Arc<Mutex<AgentFlowService>>,
    /// 任务执行者库(任务模式的执行者,与角色扮演角色卡解耦),
    /// 持久化到 data/task_executors.json
    pub executors: Arc<Mutex<crate::services::executor_service::ExecutorService>>,
    /// 图像通道(DATA_DIR/images;视觉能力包 D2):聊天附件落盘、
    /// /api/images 路由与引擎历史图像解析共用同一实例
    pub images: Arc<crate::services::image_service::ImageService>,
    /// 数据位置(盘符选择):状态查询、旧数据迁移与指针写入(2026-11 批次)
    pub data_location: Arc<crate::services::data_location_service::DataLocationService>,
}

/// 并发与限流脚手架(M4.3 归组):只服务于「串行化 / 取消 / 防滥用」,
/// 不承载业务语义。与 CoreServices 分组的价值在于:排查并发问题时看这一组即可。
pub struct ConcurrencyGuards {
    /// 设置更新事务锁:串行化读取、校验、持久化和内存替换,避免部分更新互相覆盖。
    pub settings_update: Arc<AsyncMutex<()>>,
    /// chat/send 在进入异步引擎前的原子占位及取消标志,stop 可取消消息写入/启动前请求。
    pub pending_runs: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    /// bootstrap 令牌桶限频(每对端 IP 一窗口计数),防本地恶意网页/脚本高频枚举 token。
    pub bootstrap_limiter: Arc<Mutex<HashMap<String, (std::time::Instant, u32)>>>,
    /// 电脑操作急停开关(CU-1,2026-10-06):与 ToolDeps 同源同一实例。
    /// 放本组(setting「取消类」脚手架)而非 Core 的理由:它是运行期控制位,不承载业务语义——
    /// 与 pending_runs(取消生成)同类;业务侧只有一个消费者(screenshot 执行侧闸门)。
    pub cu_control: Arc<crate::services::computer_use::ComputerUseControl>,
}

/// 应用共享状态(axum State):核心服务 + 并发脚手架。
/// 字段访问经 `Deref` 透出到两个分组,故 `state.db` / `state.settings_update` 等
/// 既有写法保持不变。
pub struct AppState {
    pub core: CoreServices,
    pub guards: ConcurrencyGuards,
}

impl std::ops::Deref for AppState {
    type Target = CoreServices;
    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl AppState {
    pub fn new(config: AppConfig) -> Result<Arc<AppState>, String> {
        let db = Arc::new(Db::open(
            &config.data_dir.join("kedai.db"),
            &config.data_dir,
        )?);

        let characters = Arc::new(CharacterService::new(db.clone(), config.data_dir.clone()));
        let contract_changelog = Arc::new(ContractChangelogService::new(db.clone()));
        let kaleido_state = Arc::new(KaleidoStateService::new(db.clone()));
        let sessions = Arc::new(SessionService::new(db.clone()));
        let agent_sessions = Arc::new(AgentSessionService::new(db.clone()));
        // 图像通道(根模式为 <root>/outputs/images;旧模式为 DATA_DIR/images):附件落盘 /
        // 历史解析 / 图像路由共用同一实例。目录由配置派生,服务本身仍按文件名白名单读。
        let images = Arc::new(crate::services::image_service::ImageService::new_in(
            config.images_dir.clone(),
        ));
        // 数据位置服务:持有配置快照(数据目录/图像/任务草稿的当前来源),迁移在
        // spawn_blocking 里跑(见 api/data_location.rs);此处只需装配。
        let data_location = Arc::new(
            crate::services::data_location_service::DataLocationService::new(
                config.clone(),
                db.data_activity.clone(),
            ),
        );
        let world_books = Arc::new(WorldBookService::new(db.clone()));
        let skills = Arc::new(SkillService::new(db.clone()));
        // Skill 库加载情况(供启动器/控制台确认;与下方工具插件日志保持一致)
        {
            let all = skills.list(false);
            let enabled = all.iter().filter(|s| s.enabled).count();
            if !all.is_empty() {
                eprintln!("[Skill] 已加载 {} 个(启用 {} 个)", all.len(), enabled);
            } else {
                eprintln!("[Skill] 技能库为空,可通过 POST /api/skills 导入");
            }
        }
        let agent_subtasks = Arc::new(AgentSubtaskService::new(db.clone()));
        // 跨会话记忆蒸馏(落地项 2):记忆槽注入 / memory 工具写入 / 蒸馏 API 共用
        let memory = Arc::new(MemoryService::new(db.clone()));
        // 快速回复(getqr 渲染数据源)
        let quick_replies = Arc::new(QuickReplyService::new(db.clone()));
        // 用户脚本(ScriptTree,阶段三)
        let user_scripts = Arc::new(UserScriptService::new(db.clone()));
        let script_authorizations = Arc::new(ScriptAuthorizationService::new(db.clone()));
        // slash 命令注册表(阶段四 4a):注册内置命令;engine 与 API 共享同一实例
        let slash = crate::slash::SlashRegistry::new();

        // 注入默认「系统助手」角色(无提示词)
        characters.seed_default_character();

        // 运行期设置:优先 data/settings.json,否则回退环境配置。
        // 构造期尚无并发,先持有值再入 Mutex,避免「刚创建即加锁读出」的往返
        let loaded_settings = RuntimeSettings::load(&config.data_dir, &config);

        // 构建连接器:优先使用运行期设置(settings.json)中的 Base URL / Key / 模型,
        // 否则用户保存的 API 配置在重启后会丢失,界面模型显示回退为 .env 默认值。
        let (base_url, api_key, initial_model) = (
            loaded_settings.openai_base_url.clone(),
            loaded_settings.openai_api_key.clone(),
            loaded_settings.model.clone(),
        );
        // 目标连接器类型由**默认连接**解析(多套连接批次):与 PUT /api/settings 的重建共用
        // 同一个函数,保证「重启后的类型」与「保存后立即生效的类型」口径一致 ——
        // 显式 mock 用 mock、无可用连接用 mock、有凭据则 openai-compatible,
        // 否则用户「退出演示模式」后一旦重启又回到 mock,设置里填的 API 配置永远不生效。
        let connector_type = crate::services::settings_service::resolve_connector_target(
            loaded_settings.active_connection(),
            &config.connector,
        );
        // 接口方言随默认连接(与 PUT 重建同一来源);无可用连接时用默认档
        let api_style = loaded_settings
            .active_connection()
            .map(|p| p.api_style.clone())
            .unwrap_or_else(|| crate::connectors::openai_compatible::API_STYLE_CHAT.to_string());
        // 能力位随默认连接(视觉能力包 D1;与 PUT 重建同一来源),无可用连接时全关
        let connector_caps = loaded_settings
            .active_connection()
            .map(|p| p.connector_capabilities())
            .unwrap_or_default();
        let settings = Arc::new(Mutex::new(loaded_settings));
        // 记忆服务接入运行期设置(淘汰容量/字符预算阈值来源;OnceLock 幂等注入)
        memory.attach_settings(settings.clone());
        let connector = crate::connectors::build_connector(
            connector_type,
            &base_url,
            &api_key,
            &initial_model,
            &api_style,
            connector_caps,
        );
        let connector = Arc::new(RwLock::new(connector));

        // 工具注册(calculator / memory / agent 强化工具集)
        let tool_registry = Arc::new(ToolRegistry::with_permissions(ToolPermissionManager::load(
            config.data_dir.join("tool_permissions.json"),
        )));
        // 电脑操作急停开关(CU-1):AppState(端点/按钮)与 ToolDeps(工具执行侧)同源同一实例
        let cu_control = Arc::new(crate::services::computer_use::ComputerUseControl::new());
        let deps = Arc::new(ToolDeps {
            sessions: sessions.clone(),
            characters: characters.clone(),
            world_books: world_books.clone(),
            agent_sessions: agent_sessions.clone(),
            subtasks: agent_subtasks.clone(),
            skills: skills.clone(),
            settings: settings.clone(),
            connector: connector.clone(),
            data_dir: config.data_dir.clone(),
            // 图像通道(视觉能力包 D4 视觉工具):与引擎/路由共用同一实例
            images: images.clone(),
            memory: memory.clone(),
            // bash 工具审计落库用(exec_audit);与 AppState 同源同一 Arc<Db>
            db: db.clone(),
            // engine/tasks 尚不存在(构造顺序在其后),由下方 OnceLock 注入(批次 4.3b)
            engine: std::sync::OnceLock::new(),
            tasks: std::sync::OnceLock::new(),
            // 电脑操作急停开关(CU-1):与 AppState 同源同一实例(见上方构造)
            cu_control: cu_control.clone(),
        });
        crate::tools::register_builtin_tools(&tool_registry, deps.clone());

        // 启动清理:移除指向已不存在会话的孤儿授权(会话可能在历史版本中被删除而
        // 未清理授权;失败仅告警,不影响启动)。
        {
            let existing: std::collections::HashSet<String> =
                sessions.list_all().iter().map(|s| s.id.clone()).collect();
            match tool_registry
                .permissions()
                .prune_orphan_session_grants(&existing)
            {
                Ok(0) => {}
                Ok(n) => tracing::info!(removed = n, "清理孤儿会话授权"),
                Err(e) => tracing::warn!(error = e, "孤儿会话授权清理失败"),
            }
        }

        // 回退快照(批次 6.1「undo」):与 SessionService 共用同一 Arc<Db> 句柄
        // (ToolDeps 上没有 db 连接池,直接同源构造是最小侵入路径);注入注册表供
        // run_tool 两段式收口(执行前快照/成功 commit/失败 discard),API 经 state.undo 访问。
        let undo = Arc::new(UndoService::new(
            db.clone(),
            sessions.clone(),
            memory.clone(),
            settings.clone(),
            config.data_dir.clone(),
        ));
        undo.set_world_books(world_books.clone());
        tool_registry.set_undo(undo.clone());

        // 契约注册表:引擎与多步工具共享同一实例(缓存一致;改卡后写路径 invalidate)。
        // 批次 B.6:注册表不再依赖服务类型,注入两个取数据闭包(角色卡 data_raw / 世界书条目)。
        let contract_registry = Arc::new(crate::contracts::ContractRegistry::new(
            {
                let characters = characters.clone();
                move |id: &str| characters.get(id).and_then(|c| c.data_raw)
            },
            {
                let world_books = world_books.clone();
                move |id: &str| world_books.collect_entries_for_character(id)
            },
        ));
        // 世界书写路径 → 契约缓存失效钩子(2026-10-14 修复批):独立世界书是
        // [nlkaleido_contract] 契约来源之一,而 worldbook_update 归档工具与脚本
        // importRawWorldbook 都绕过 API 端点直写 WorldBookService——钩子挂在服务层
        // 唯一写汇聚点,这些路径自动覆盖,防止「改世界书后引擎继续用旧契约直到重启」。
        // 全局书影响任意角色,无法定位单条 → 整体清空(与 API 层原口径一致)。
        {
            let registry = contract_registry.clone();
            world_books.set_write_hook(Arc::new(move || registry.clear()));
        }
        // P4:多步模式工具(get_state/apply_patch)。契约经共享 registry(与引擎同缓存);
        // 不进入 agent 正文模式的默认下发列表(chat.rs 过滤)。P6:apply_patch 契约生效时
        // 经 kaleido 服务留痕(changelog + meta.pending 维护)。
        crate::tools::multistep::register_multistep_tools(
            &tool_registry,
            sessions.clone(),
            contract_registry.clone(),
            kaleido_state.clone(),
        );

        // 工具插件加载:data/plugins/tools/*.json(白名单脚本)
        // 两段式:L3 plugins/ 负责解析,本层负责注册——全量同步(差集注销 + 冲突三查),
        // 与 reload/upload/delete 同一条路径(见 api::plugins::sync_plugins)。
        {
            let loader = crate::plugins::ToolPluginLoader::new(
                config.data_dir.join("plugins").join("tools"),
            );
            let (loaded, mut errors) = loader.parse_all();
            let (count, _removed, reg_errors) =
                crate::api::plugins::sync_plugins(loaded, &tool_registry);
            errors.extend(reg_errors);
            if !errors.is_empty() {
                eprintln!("[工具插件] 加载部分失败: {}", errors.join("; "));
            }
            if count > 0 {
                eprintln!("[工具插件] 已加载 {count} 个");
            }
        }

        // 提示词注入配置(简单模式 + 楼层系统);先于 engine 创建以便注入引擎
        let prompt_inject = Arc::new(Mutex::new(PromptInjectService::new(
            config.data_dir.clone(),
        )));

        // 用户设定(角色扮演专属;任务模式不消费);同样先于 engine 创建
        let user_persona = Arc::new(Mutex::new(UserPersonaService::new(config.data_dir.clone())));

        // 全局正则库(IMPHUB ⑥):跨角色的显示层正则;渲染侧消费点在前端
        // (与卡级脚本合并后应用),后端只负责整体读写与落盘
        let regex = Arc::new(Mutex::new(RegexScriptService::new(config.data_dir.clone())));

        // 音频播放器状态(bgm/ambient 双通道);仅 URL 播放,播放列表/设置持久化到 data/audio.json
        let audio = Arc::new(Mutex::new(AudioService::new(config.data_dir.clone())));

        // 运行时主 Agent 提示词固定落在 DATA_DIR。旧版项目根文件仅作一次性兼容迁移来源；
        // 运行路径不依赖编译期 CARGO_MANIFEST_DIR。
        let legacy_runtime_prompt = std::env::var_os("KEDAI_LEGACY_RUNTIME_PROMPT")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|p| p.join("AGENTS_RUNTIME.md"))
            });
        let runtime_prompt = Arc::new(match std::env::var_os("KEDAI_RUNTIME_PROMPT_DIR") {
            // 显式指定目录:只从该目录读,不回退内置默认(测试隔离与自定义部署)
            Some(dir) => {
                RuntimePromptService::with_dir(std::path::PathBuf::from(dir), legacy_runtime_prompt)
            }
            // 默认:DATA_DIR;文件与旧文件都缺失时回退内置默认提示词
            None => RuntimePromptService::new(config.data_dir.clone(), legacy_runtime_prompt),
        });
        // 任务模式运行时主提示词(RTSPLIT-1):独立文件(AGENTS_RUNTIME.task.md)+ **无**内置默认
        // + 不迁移角色扮演的旧文件(那份是创作向文本,迁过去会污染任务执行)。
        // 与上面那份同受 KEDAI_RUNTIME_PROMPT_DIR 约束,测试隔离语义对两者一致。
        let runtime_prompt_task = Arc::new(match std::env::var_os("KEDAI_RUNTIME_PROMPT_DIR") {
            Some(dir) => RuntimePromptService::with_dir_task(std::path::PathBuf::from(dir)),
            None => RuntimePromptService::new_task(config.data_dir.clone()),
        });

        // 自定义 Agent 执行流程(custom 模式);保存时按当前已注册工具校验白名单
        let registered_tools = tool_registry
            .list_definitions()
            .into_iter()
            .map(|definition| definition.name)
            .collect();
        // 编码能力包开关(CODE-5):按**有效值**读(扁平值 + task 覆盖层合并后的口径,
        // 与任务侧读法同源——见 `settings_service::params::RuntimeSettings::for_mode`)。
        // 文学包流程(LIT-5)取**两侧开关的并**:流程库是双模式共用设施(聊天侧与任务侧都消费),
        // 任一侧显式启用即视为需要包内容——只按任务侧会漏掉「只想在聊天里用预设流程」的用户。
        // 构造期并入一次,运行期开关翻转由 `api/settings.rs` 的写入钩子补(无需重启)。
        let (coding_bundle_enabled, literary_bundle_enabled) = {
            let s = settings.lock().unwrap_or_else(|e| e.into_inner());
            let task = s.for_mode(AppMode::Task);
            (
                task.task_coding_bundle_enabled,
                s.literary_bundle_enabled || task.task_literary_bundle_enabled,
            )
        };
        let flow = Arc::new(Mutex::new(AgentFlowService::new(
            config.data_dir.clone(),
            registered_tools,
            coding_bundle_enabled,
            literary_bundle_enabled,
        )));

        // 任务执行者库(执行者与角色扮演角色卡解耦);空库即「只有通用执行者」
        let executors = Arc::new(Mutex::new(ExecutorService::new(config.data_dir.clone())));

        // 聊天引擎:先于 TaskService 构造(engine 不依赖 tasks,无循环;
        // 批次 4.2 起 TaskService 注入 Arc<AgentEngine> 供六模式执行器复用工具循环)
        let engine = Arc::new(
            AgentEngine::new(
                EngineCore {
                    connector: connector.clone(),
                    // 连接器池(二维批次 5b):进程内唯一一份,引擎与任务服务共用
                    // (计划改动点 1 明令不在 TaskService 里另建缓存,否则数据源分裂)。
                    connector_pool: std::sync::Arc::new(ConnectorPool::new()),
                    settings: settings.clone(),
                    db: db.clone(),
                    initial_model: initial_model.clone(),
                },
                EngineStorage {
                    characters: characters.clone(),
                    sessions: sessions.clone(),
                    agent_sessions: agent_sessions.clone(),
                    world_books: world_books.clone(),
                    contract_registry: contract_registry.clone(),
                    kaleido_state: kaleido_state.clone(),
                    images: images.clone(),
                },
                EnginePrompt {
                    prompt_inject: prompt_inject.clone(),
                    user_persona: user_persona.clone(),
                    quick_replies: quick_replies.clone(),
                    runtime_prompt: runtime_prompt.clone(),
                    memory: memory.clone(),
                    skills: skills.clone(),
                },
                EngineExt {
                    tool_registry: tool_registry.clone(),
                    user_scripts: user_scripts.clone(),
                    script_authorizations: script_authorizations.clone(),
                    slash: slash.clone(),
                },
            )
            .with_regex_service(regex.clone()),
        );
        let engine_model = engine.model();
        // 批次 4.3b:引擎弱引用注入 ToolDeps(子 agent 工具化经 run_tool_loop 跑
        // 白名单工具循环);OnceLock 仅此处 set 一次,set 失败说明重复装配(不应发生)
        let _ = deps.engine.set(Arc::downgrade(&engine));

        // 任务模式(task 工作台):复用 connector/characters/db + 聊天引擎(六模式)
        let tasks = Arc::new(TaskService::new(
            db.clone(),
            characters.clone(),
            settings.clone(),
            world_books.clone(),
            engine.clone(),
            flow.clone(),
            agent_subtasks.clone(),
            executors.clone(),
            runtime_prompt_task.clone(),
            // 未绑定工作区的任务在此根下按任务 id 建 scratch(任务模式 D1)
            config.task_scratch_dir.clone(),
        ));
        // 任务服务弱引用注入 ToolDeps(任务模式子 agent 的事件桥/调用追踪/usage 落库)
        let _ = deps.tasks.set(Arc::downgrade(&tasks));

        let token_service = Arc::new(Mutex::new(TokenService::new()));

        Ok(Arc::new(AppState {
            core: CoreServices {
                config,
                contract_registry,
                engine,
                characters,
                contract_changelog,
                kaleido_state,
                sessions,
                agent_sessions,
                world_books,
                tool_registry,
                token_service,
                db,
                skills,
                agent_subtasks,
                model: Arc::new(Mutex::new(engine_model)),
                settings,
                prompt_inject,
                user_persona,
                regex,
                audio,
                quick_replies,
                user_scripts,
                script_authorizations,
                memory,
                undo,
                // MCP 默认空管理器;AppState::new 是同步函数,进程装配(异步握手)
                // 由 run_server 在 serve 之前调 start_mcp 完成(批次 6.2)
                mcp: Arc::new(McpManager::empty()),
                slash,
                runtime_prompt,
                runtime_prompt_task,
                flow,
                executors,
                images,
                data_location,
                tasks,
            },
            guards: ConcurrencyGuards {
                settings_update: Arc::new(AsyncMutex::new(())),
                pending_runs: Arc::new(Mutex::new(HashMap::new())),
                bootstrap_limiter: Arc::new(Mutex::new(HashMap::new())),
                // 与 ToolDeps 注入的是同一个 Arc(上方构造后 clone 两处)
                cu_control,
            },
        }))
    }

    /// 运行期设置快照:lock 后立即 clone 返回,锁中毒时 into_inner 恢复取值。
    /// 快照语义:不留锁跨 await —— 调用方拿到独立副本,锁在本函数内即释放,
    /// async 读路径一律走本方法而不是散点 .lock();写路径仍由 settings.rs 的
    /// settings_update 事务锁串行化后直接替换内存值。
    pub fn settings_snapshot(&self) -> RuntimeSettings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 失效契约缓存(角色卡写路径调用:契约来源之一变化)。
    /// 世界书写路径不再经此方法——契约缓存随 WorldBookService 的写钩子整体清空
    /// (见 AppState::new 的接线;工具/脚本写路径同样覆盖)。
    pub fn invalidate_contracts_for_character(&self, character_id: &str) {
        self.engine.invalidate_character_contract(character_id);
    }

    /// 在阻塞线程池执行只读 DB 闭包(2026-08 DB 并发改造:把同步 rusqlite 调用
    /// 移出 tokio worker,避免阻塞事件循环)。闭包收到只读池连接;
    /// 闭包内亦可调用持 Db 的 services 只读方法(它们各自从池取连接,互不冲突)。
    pub async fn db_read<T, F>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
    {
        let db = self.db.clone();
        crate::models::data_activity::spawn_blocking(move || {
            let conn = db.read()?;
            f(&conn)
        })
        .await
        .map_err(|e| format!("只读任务执行失败: {e}"))?
    }

    /// 在阻塞线程池执行写 DB 闭包。注意:闭包执行期间持有唯一写连接,
    /// 不得再调用会重新获取写锁的 services 写方法(Mutex 非重入,会自死锁);
    /// services 写方法请用 db_call(连接由服务内部按需获取)。
    pub async fn db_write<T, F>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
    {
        let db = self.db.clone();
        crate::models::data_activity::spawn_blocking(move || {
            let conn = db.write();
            f(&conn)
        })
        .await
        .map_err(|e| format!("写库任务执行失败: {e}"))?
    }

    /// 装配 MCP stdio 服务器(批次 6.2,L3 隔离):mcp_enabled=false 时完全跳过
    /// (零进程、零注册)。读扁平权威设置,不按模式合并——MCP 是进程级全局能力,
    /// 不随请求模式切换;启动装配失败单台隔离(状态与原因落台账,GET /api/mcp/servers 可见),
    /// 运行期改配置经 `POST /api/mcp/servers/{name}/restart` 一键生效(PLGM 3)。
    /// 由 run_server 在 serve 之前调用。
    pub async fn start_mcp(&self) {
        // 注册表注入与总开关**无关**:运行期「改配置 → 重连」(PLGM 3)可能发生在启动时
        // mcp_enabled=false 的实例上,那时 restart/start 仍需注册表引用(2026-10-07 实测抓出)。
        self.mcp.install_registry(self.tool_registry.clone());
        // 快照语义:不留锁跨 await(读开关与服务器清单用同一快照,避免锁守卫进入异步装配)
        let snapshot = self.settings_snapshot();
        if !snapshot.mcp_enabled {
            return;
        }
        // 宿主负责过滤 enabled 并传参:L3 的 mcp 模块不读 L2 的 RuntimeSettings,
        // 只收 McpServerConfig 列表与 L1 的 Arc<dyn ToolRegistrar>(依赖倒置,见 mcp/mod.rs 头部;
        // Arc 供死亡注销/list_changed 重列的异步回调复用)。
        let servers: Vec<crate::models::tool_policy::McpServerConfig> = snapshot
            .mcp_servers
            .iter()
            .filter(|s| s.enabled)
            .cloned()
            .collect();
        let n_before = self.tool_registry.list_definitions().len();
        self.mcp.start(servers, self.tool_registry.clone()).await;
        let servers = self.mcp.server_count();
        if servers > 0 {
            let added = self.tool_registry.list_definitions().len() - n_before;
            eprintln!("[MCP] 已装配 {servers} 台服务器,注册 {added} 个工具(mcp_ 前缀)");
        }
    }

    /// 在阻塞线程池执行任意持 Db 的 services 同步调用(读或写不限;
    /// 连接由服务方法内部按需获取,故无 db_write 的重入死锁约束)。
    pub async fn db_call<T, F>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        crate::models::data_activity::spawn_blocking(f)
            .await
            .map_err(|e| format!("DB 任务执行失败: {e}"))
    }
}
