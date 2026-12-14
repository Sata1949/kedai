// 建表 SQL:与 Node 版(node:sqlite)建表完全一致,兼容现有 kedai.db(自 db.rs 迁入)

/// 数据库 schema 版本(落盘于 SQLite `PRAGMA user_version`,即数据库头的 4 字节整数,
/// 不需要额外表;方案见 docs/契约-架构与数据.md §四)。
/// 0 = 未标记的旧库(与 SQLite 默认值一致,天然区分「从未写过版本」)。
/// 写入时机在 `Db::open` 升级链**全部成功之后**;失败不抬版本,下次启动重跑补迁。
/// 语义:库内值 > 本值 = 库由更新版本的 Kedai 写入 → `Db::open` 拒绝启动(宁可明确报错)。
pub const SCHEMA_VERSION: i32 = 1;

/// 全量建表语句(IF NOT EXISTS 幂等;含索引、种子行与表级注释)
pub(super) const CREATE_TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS characters (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  chara_name  TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  file_path   TEXT NOT NULL,
  avatar_path TEXT,
  data_raw    TEXT NOT NULL,
  created_at  TEXT NOT NULL,
  derived_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS sessions (
  id           TEXT PRIMARY KEY,
  character_id TEXT NOT NULL REFERENCES characters(id) ON DELETE CASCADE,
  title        TEXT NOT NULL DEFAULT '新会话',
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL
);
-- 会话按角色列表查询(list_by_character:WHERE character_id ORDER BY updated_at DESC):
-- 此前无索引 → 全表扫描 + 排序(2026-09-13 批次 3 补;旧库经 ensure_perf_indexes 补建)
CREATE INDEX IF NOT EXISTS idx_sessions_character ON sessions(character_id, updated_at DESC);
CREATE TABLE IF NOT EXISTS messages (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  role       TEXT NOT NULL CHECK (role IN ('user','assistant','system')),
  content    TEXT NOT NULL,
  extra      TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, id);
CREATE TABLE IF NOT EXISTS agent_sessions (
  id         TEXT PRIMARY KEY,
  session_id TEXT NOT NULL UNIQUE REFERENCES sessions(id) ON DELETE CASCADE,
  state      TEXT NOT NULL,
  plan       TEXT NOT NULL DEFAULT '[]',
  steps      TEXT NOT NULL DEFAULT '[]',
  step_index INTEGER NOT NULL DEFAULT 0,
  agent_mode TEXT NOT NULL DEFAULT 'fast',
  started_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS tool_calls (
  id               TEXT PRIMARY KEY,
  agent_session_id TEXT NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
  name             TEXT NOT NULL,
  input            TEXT NOT NULL,
  output           TEXT NOT NULL,
  duration_ms      INTEGER NOT NULL,
  created_at       TEXT NOT NULL,
  -- 本次调用成功落库的回退快照 id(批 D-1,可空:非写工具/开关关/旧行 → NULL);
  -- 供历史重载后「回退到此处」按调用精确绑定快照(不再按工具名+锚点启发式猜测)。
  snapshot_id      TEXT
);
CREATE INDEX IF NOT EXISTS idx_tool_calls_agent ON tool_calls(agent_session_id);
CREATE TABLE IF NOT EXISTS world_books (
  id           TEXT PRIMARY KEY,
  name         TEXT NOT NULL,
  character_id TEXT REFERENCES characters(id) ON DELETE CASCADE,
  enabled      INTEGER NOT NULL DEFAULT 1,
  source       TEXT NOT NULL DEFAULT 'upload',
  entry_count  INTEGER NOT NULL DEFAULT 0,
  data_raw     TEXT NOT NULL,
  created_at   TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_world_books_character ON world_books(character_id);
CREATE TABLE IF NOT EXISTS skills (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE,
  description TEXT NOT NULL DEFAULT '',
  content     TEXT NOT NULL DEFAULT '',
  enabled     INTEGER NOT NULL DEFAULT 1,
  created_at  TEXT NOT NULL,
  allowed_tools TEXT NOT NULL DEFAULT '[]',
  run_as_subagent INTEGER NOT NULL DEFAULT 0,
  model       TEXT NOT NULL DEFAULT '',
  folder      TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS agent_subtasks (
  id           TEXT PRIMARY KEY,
  session_id   TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  character_id TEXT NOT NULL DEFAULT '',
  name         TEXT NOT NULL DEFAULT '',
  instruction  TEXT NOT NULL DEFAULT '',
  status       TEXT NOT NULL DEFAULT 'pending',
  result       TEXT NOT NULL DEFAULT '',
  error        TEXT NOT NULL DEFAULT '',
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL,
  -- 终态(done/error/ended)首次达成时刻;pending/running 期间为空串。
  -- 旧库经 migration::ensure_agent_subtasks_finished_at_column 幂等补列;
  -- 必须列在表尾(ALTER ADD COLUMN 只能追加,列序要与之逐位一致,否则迁移元测试会抓)
  finished_at  TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_subtasks_session ON agent_subtasks(session_id);
-- 任务模式(task 工作台):任务主表 + 子任务表。
-- 子任务独立于 agent_subtasks(后者的 session_id 外键指向 sessions 表,任务 id 不在其中)。
CREATE TABLE IF NOT EXISTS tasks (
  id           TEXT PRIMARY KEY,
  title        TEXT NOT NULL,
  status       TEXT NOT NULL DEFAULT 'pending',
  plan         TEXT NOT NULL DEFAULT '[]',
  result       TEXT NOT NULL DEFAULT '',
  error        TEXT NOT NULL DEFAULT '',
  character_id TEXT,
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL,
  -- 执行模式(批次 4 六模式):legacy|solo|multi|plan|team|custom;旧库经
  -- migration::ensure_tasks_task_mode_column 幂等补列,旧行默认 'legacy'
  task_mode    TEXT NOT NULL DEFAULT 'legacy',
  -- 执行者库 id(NULL = 通用执行者):指向 data/task_executors.json 中的执行者。
  -- 旧库经 migration::ensure_tasks_executor_id_column 幂等补列;列在表尾以对齐
  -- ALTER ADD COLUMN 的追加顺序(schema 指纹比对依赖)。
  -- 不建索引:当前无按 executor_id 过滤的查询(对照 idx_tasks_character 属过滤列;
  -- 且本表 CREATE INDEX 语句先于 ensure_* 补列执行,给新列建索引会让旧库升级报
  -- 「no such column」——CREATE_TABLES 与补列在同一批次里,顺序不可调换)
  executor_id  TEXT,
  -- 任务绑定的流程 id(NULL = 跟随当前流程);旧库经 migration::ensure_tasks_flow_columns
  -- 幂等补列。两列同样追加在表尾以对齐 ALTER ADD COLUMN 的顺序(schema 指纹比对依赖)
  flow_id      TEXT,
  -- 任务用的流程快照(JSON:入口流程 + 可达子流程闭包),绑定任务在创建时冻结、
  -- 未绑定任务在执行开始时捕获;NULL = 尚无快照(旧任务/未跑过的未绑定任务)。
  -- 有意**不建索引**也不进列表查询的列清单——快照是 O(流程库) 体积,详情接口按需单读。
  flow_snapshot TEXT,
  -- 对比模式的可调用流程名单(JSON 字符串数组,二维批次 7b;NULL = 强制模式)。
  -- 非空即「根流程照常跑 + 名单内流程作为 run_flow 工具释放给宽松节点」;
  -- 旧库经 migration::ensure_tasks_flow_columns 幂等补列(同属表尾追加)。
  flow_ids     TEXT,
  -- 任务级连接的 id(NULL = 跟随设置的默认连接;A 批 B1)。语义:该任务所有 LLM 调用的
  -- **缺省连接**(节点级 connection_id 优先);指向 settings.json 的 connections[].id。
  -- 旧库经 migration::ensure_tasks_flow_columns 幂等补列(同属表尾追加,顺序不可调换)。
  connection_id TEXT,
  -- 任务绑定的工作区绝对路径(NULL = 未绑定工作区;编码通道批次)。语义:创建期
  -- canonicalize 后冻结,绑定后任务获得工作区文件工具族(fs_*)且 bash 缺省 cwd 落在
  -- 其内。旧库经 migration::ensure_tasks_workspace_column 幂等补列;列追加在表尾以对齐
  -- ALTER ADD COLUMN 的追加顺序(schema 指纹比对依赖)。
  workspace    TEXT,
  -- 最近一次终态运行期自检的问题(JSON 字符串数组;SKY-9-L1,2026-10-25)。
  -- 空数组 = 未执行自检或自检通过;重跑/批准/追加指令起跑时清空,避免陈旧问题残留。
  -- 详情 `delivery.runtime_issues` 读这一列(读时不再重跑浏览器)。
  -- 旧库经 migration::ensure_tasks_runtime_issues_column 幂等补列,列在表尾。
  runtime_issues TEXT NOT NULL DEFAULT '[]',
  -- 任务模式工具授权档位(2026-11-06 三档授权):step|workspace|auto;
  -- NULL = 旧任务/旧客户端,保持改动前的 deny_dangerous 行为(旧行零回填)。
  -- 旧库经 migration::ensure_tasks_tool_authorization_column 幂等补列,列在表尾。
  tool_authorization TEXT
);
CREATE INDEX IF NOT EXISTS idx_tasks_created ON tasks(created_at);
-- 任务列表按角色 / 状态过滤(2026-09-13 批次 3 补;旧库经 ensure_perf_indexes 补建)
CREATE INDEX IF NOT EXISTS idx_tasks_character ON tasks(character_id);
CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
CREATE TABLE IF NOT EXISTS task_subtasks (
  id           TEXT PRIMARY KEY,
  task_id      TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  name         TEXT NOT NULL DEFAULT '',
  instruction  TEXT NOT NULL DEFAULT '',
  status       TEXT NOT NULL DEFAULT 'pending',
  result       TEXT NOT NULL DEFAULT '',
  error        TEXT NOT NULL DEFAULT '',
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL,
  -- 终态首次达成时刻(与 agent_subtasks 同口径;legacy 路径的等价表,形状必须一致)。
  -- 旧库经 migration::ensure_task_subtasks_finished_at_column 幂等补列,列在表尾
  finished_at  TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_task_subtasks_task ON task_subtasks(task_id);
-- 任务模式 token 用量:每次 LLM 调用(规划/步骤/汇总)一行;任务删除随外键级联清除。
-- 不复用 llm_requests 表:其 session_id 外键指向 sessions(id),任务 id 不在其中。
CREATE TABLE IF NOT EXISTS task_usage (
  id                TEXT PRIMARY KEY,
  task_id           TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  phase             TEXT NOT NULL,
  step_index        INTEGER,
  model             TEXT NOT NULL,
  prompt_tokens     INTEGER NOT NULL DEFAULT 0,
  completion_tokens INTEGER NOT NULL DEFAULT 0,
  reasoning_tokens  INTEGER NOT NULL DEFAULT 0,
  created_at        TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_task_usage_task ON task_usage(task_id);
-- 任务模式 LLM 调用追踪(批次 3「调用情况」面板):每次任务侧 LLM 调用一行
--(planner/step/summarize/agent/subagent/audit),含提示词/响应摘要与耗时;
-- 任务删除随外键级联清除。与 task_usage 并存:usage 管 token 口径,本表管可观测性。
-- finish_reason(可观测性问题①):上游 finish_reason(stop/length/content_filter 等),
-- '' = 未知/未下发(旧行默认值,避免旧数据被误读为正常 stop 收尾);
-- length 即 max_tokens 截断的直接证据——修复前截断与正常完成在面板上无从区分。
-- 旧库由 migration::ensure_task_llm_calls_finish_reason_column 幂等补列;
-- 注意:列定义处不得写行内注释,否则 sqlite_schema 存储文本与 ALTER 补列的
-- 旧库 normalize 后不一致,跨库合并 schema 比对会误报冲突。
CREATE TABLE IF NOT EXISTS task_llm_calls (
  id                TEXT PRIMARY KEY,
  task_id           TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  phase             TEXT NOT NULL,
  step_index        INTEGER,
  model             TEXT NOT NULL,
  prompt_summary    TEXT NOT NULL DEFAULT '',
  response_summary  TEXT NOT NULL DEFAULT '',
  prompt_tokens     INTEGER NOT NULL DEFAULT 0,
  completion_tokens INTEGER NOT NULL DEFAULT 0,
  reasoning_tokens  INTEGER NOT NULL DEFAULT 0,
  elapsed_ms               INTEGER NOT NULL DEFAULT 0,
  status                   TEXT NOT NULL DEFAULT 'ok',
  created_at               TEXT NOT NULL,
  finish_reason            TEXT NOT NULL DEFAULT '',
  prompt_cache_hit_tokens  INTEGER NOT NULL DEFAULT 0,
  prompt_cache_miss_tokens INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_task_llm_calls_task ON task_llm_calls(task_id, created_at);
-- 任务消息(批次 R2 多轮用户输入):任务全程的用户输入与助手产出按行落库。
-- role: user | assistant;kind: normal | followup(终态追加指令)| plan_chat(批准环节对话);
-- 任务删除随外键级联清除。旧库由 migration::ensure_task_messages_table 幂等建表;
-- 注意:列定义处不得写行内注释(同 task_llm_calls 教训,跨库合并 schema 比对会误报)。
CREATE TABLE IF NOT EXISTS task_messages (
  id         TEXT PRIMARY KEY,
  task_id    TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  role       TEXT NOT NULL CHECK (role IN ('user','assistant')),
  kind       TEXT NOT NULL DEFAULT 'normal',
  content    TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_task_messages_task ON task_messages(task_id, created_at);

-- 命令执行审计(阶段 B/C):每次尝试执行(含被拒绝的)落一行,root/ADB 级命令
-- 不可逆,这是唯一回溯依据。旧库由 migration::ensure_exec_audit_table 幂等建表;
-- risk_flag(D1 审计增强,2026-09-26):'' | data_dir_touch | parent_climb,只标记不拦截
-- (有 shell 就能读进程可读的任意路径,封堵在进程内做不到);旧库由
-- migration::ensure_exec_audit_risk_flag_column 幂等补列。
-- 注意:列定义处不得写行内注释(同 task_llm_calls 教训,跨库合并 schema 比对会误报)。
CREATE TABLE IF NOT EXISTS exec_audit (
  id             INTEGER PRIMARY KEY AUTOINCREMENT,
  ts             TEXT NOT NULL,
  source         TEXT NOT NULL DEFAULT 'chat',
  task_id        TEXT,
  session_id     TEXT,
  command        TEXT NOT NULL,
  shell          TEXT NOT NULL DEFAULT '',
  tier           TEXT NOT NULL DEFAULT 'sandbox',
  risk           TEXT NOT NULL DEFAULT 'sensitive',
  decision       TEXT NOT NULL DEFAULT 'allowed',
  exit_code      INTEGER,
  stdout_summary TEXT NOT NULL DEFAULT '',
  stderr_summary TEXT NOT NULL DEFAULT '',
  risk_flag      TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_exec_audit_ts ON exec_audit(ts DESC);
CREATE TABLE IF NOT EXISTS session_vars (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  key        TEXT NOT NULL,
  value      TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL,
  PRIMARY KEY (session_id, key)
);
CREATE TABLE IF NOT EXISTS session_assistant_vars (
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  data_raw   TEXT NOT NULL DEFAULT '{}',
  updated_at TEXT NOT NULL
);
-- 7 作用域变量通用表(计划二):scope=global|chat|character|preset|message|script|extension。
-- chat 作用域以 session_assistant_vars 为规范存储,本表为兼容镜像(启动幂等回填);
-- 其余作用域以本表为规范存储。message 作用域 scope_id = messages.id(字符串)。
CREATE TABLE IF NOT EXISTS scope_variables (
  scope      TEXT NOT NULL,
  scope_id   TEXT NOT NULL DEFAULT '',
  data_raw   TEXT NOT NULL DEFAULT '{}',
  updated_at TEXT NOT NULL,
  PRIMARY KEY (scope, scope_id)
);
CREATE TABLE IF NOT EXISTS quick_replies (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  name       TEXT NOT NULL,
  label      TEXT NOT NULL DEFAULT '',
  content    TEXT NOT NULL DEFAULT '',
  enabled    INTEGER NOT NULL DEFAULT 1,
  position   INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 100,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_quick_replies_name ON quick_replies(name);
-- 用户脚本(ScriptTree,阶段三):scope=global 或 character。
-- 角色级脚本亦可存于角色卡 data_raw.extensions.tavern_helper(兼容 ST 卡导出),
-- 本表仅承载「非随卡导出」的全局脚本;角色级以角色卡为规范存储(见 user_script_service)。
CREATE TABLE IF NOT EXISTS user_scripts (
  id         TEXT PRIMARY KEY,
  scope      TEXT NOT NULL,
  owner_id   TEXT NOT NULL DEFAULT '',
  data_json  TEXT NOT NULL DEFAULT '[]',
  updated_at TEXT NOT NULL,
  UNIQUE (scope, owner_id)
);
CREATE INDEX IF NOT EXISTS idx_user_scripts_owner ON user_scripts(scope, owner_id);
CREATE TABLE IF NOT EXISTS session_usage (
  session_id        TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  total_prompt      INTEGER NOT NULL DEFAULT 0,
  total_completion  INTEGER NOT NULL DEFAULT 0,
  total_tokens      INTEGER NOT NULL DEFAULT 0,
  updated_at        TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS global_usage (
  id                INTEGER PRIMARY KEY CHECK (id = 1),
  total_prompt      INTEGER NOT NULL DEFAULT 0,
  total_completion  INTEGER NOT NULL DEFAULT 0,
  total_tokens      INTEGER NOT NULL DEFAULT 0,
  updated_at        TEXT NOT NULL
);
INSERT OR IGNORE INTO global_usage (id, total_prompt, total_completion, total_tokens, updated_at)
VALUES (1, 0, 0, 0, '');
CREATE TABLE IF NOT EXISTS session_compactions (
  session_id      TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  upto_message_id INTEGER NOT NULL,
  summary         TEXT NOT NULL DEFAULT '',
  model           TEXT NOT NULL DEFAULT '',
  created_at      TEXT NOT NULL,
  PRIMARY KEY (session_id, upto_message_id)
);
CREATE INDEX IF NOT EXISTS idx_session_compactions ON session_compactions(session_id);
CREATE TABLE IF NOT EXISTS llm_requests (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id  TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  run_id      TEXT NOT NULL,
  seq         INTEGER NOT NULL,
  payload     TEXT NOT NULL,
  model       TEXT NOT NULL DEFAULT '',
  created_at  TEXT NOT NULL,
  prompt_cache_hit_tokens   INTEGER NOT NULL DEFAULT 0,
  prompt_cache_miss_tokens  INTEGER NOT NULL DEFAULT 0,
  prompt_tokens             INTEGER NOT NULL DEFAULT 0,
  completion_tokens         INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_llm_requests_session ON llm_requests(session_id, seq);
-- 契约变更历史(阶段 C):append-only 审计 + 回滚源。
-- op_kind: replace(整体替换)| remove(移除);before/after 为契约 JSON 文本或 NULL。
CREATE TABLE IF NOT EXISTS contract_changelog (
  seq          INTEGER PRIMARY KEY AUTOINCREMENT,
  character_id TEXT NOT NULL,
  source       TEXT NOT NULL,
  op_kind      TEXT NOT NULL,
  path         TEXT NOT NULL DEFAULT 'contract',
  before_json  TEXT,
  after_json   TEXT,
  rationale    TEXT,
  created_at   TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_contract_changelog_char ON contract_changelog(character_id, seq);
-- 契约运行态(P5):KaleidoState 落库,每会话一行(会话级唯一事实源)。
-- meta_json 为 KaleidoMeta(pending/confidence 等);revision_hash 预留(sha2 未引入,先空串)。
CREATE TABLE IF NOT EXISTS kaleido_state (
  session_id       TEXT PRIMARY KEY,
  contract_version INTEGER NOT NULL,
  stat_data        TEXT NOT NULL,
  meta_json        TEXT NOT NULL,
  revision_seq     INTEGER NOT NULL DEFAULT 0,
  revision_hash    TEXT NOT NULL DEFAULT '',
  updated_at       TEXT NOT NULL
);
-- 契约运行态变更日志(P5):append-only 领域 changelog(§7-ChangelogEntry 逐 op 落账)。
-- entry_json 为 ChangelogEntry(回填真实 seq 后序列化);revision_seq 取本会话最大 seq。
CREATE TABLE IF NOT EXISTS kaleido_changelog (
  seq        INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL,
  turn_id    INTEGER NOT NULL,
  entry_json TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_kaleido_changelog_session ON kaleido_changelog(session_id, seq);
-- 跨会话记忆蒸馏(2026-08 落地项 2):按角色维度共享的长期记忆条目。
-- kind: distilled(LLM 蒸馏)/ tool(agent memory_write 工具写入)/ manual(手动添加);
-- selected: 是否参与注入候选(0/1);usage_count/last_usage 为衰减精选排序键。
-- character_id 不设外键:记忆须活过会话生命周期由用户显式管理(删角色不级联清记忆),
-- 与 agent_subtasks.character_id 同策略;source_session_id 记录来源会话(可空)。
-- pinned: 分层注入的最高优先级(1 = 常驻置顶,排序键首位);旧库经 ALTER 补列。
CREATE TABLE IF NOT EXISTS memory_entries (
  id                INTEGER PRIMARY KEY AUTOINCREMENT,
  character_id      TEXT NOT NULL,
  source_session_id TEXT,
  kind              TEXT NOT NULL CHECK (kind IN ('distilled','tool','manual')),
  content           TEXT NOT NULL,
  usage_count       INTEGER NOT NULL DEFAULT 0,
  last_usage        TEXT,
  selected          INTEGER NOT NULL DEFAULT 1,
  created_at        TEXT NOT NULL,
  updated_at        TEXT NOT NULL,
  pinned            INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_memory_entries_character ON memory_entries(character_id, selected);
-- 记忆全文检索(升级工作流 B1):FTS5 外部内容表(content='memory_entries'),
-- trigram 分词器支持中文子串匹配(<3 字符查询由服务层回退 LIKE);
-- 3 个同步 trigger 保持索引与主表一致;旧库首次建表后由 ensure_memory_entries_fts
-- 执行一次 rebuild 回填(backfill_meta 记标记,避免每次启动重跑)。
CREATE VIRTUAL TABLE IF NOT EXISTS memory_entries_fts USING fts5(
  content,
  content='memory_entries',
  content_rowid='id',
  tokenize='trigram'
);
CREATE TRIGGER IF NOT EXISTS memory_entries_ai AFTER INSERT ON memory_entries BEGIN
  INSERT INTO memory_entries_fts(rowid, content) VALUES (new.id, new.content);
END;
CREATE TRIGGER IF NOT EXISTS memory_entries_ad AFTER DELETE ON memory_entries BEGIN
  INSERT INTO memory_entries_fts(memory_entries_fts, rowid, content)
    VALUES('delete', old.id, old.content);
END;
CREATE TRIGGER IF NOT EXISTS memory_entries_au AFTER UPDATE ON memory_entries BEGIN
  INSERT INTO memory_entries_fts(memory_entries_fts, rowid, content)
    VALUES('delete', old.id, old.content);
  INSERT INTO memory_entries_fts(rowid, content) VALUES (new.id, new.content);
END;
-- 记忆向量索引元信息(升级工作流 Phase 3):记录当前 vec0 表的维度与来源模型。
-- vec0 虚拟表的维度必须建表时确定,故不写进静态 DDL,由 memory_service 在首次
-- 写入/检索时按配置懒建;本表用于检测「换模型/换维度」并提示需要重建索引。
CREATE TABLE IF NOT EXISTS memory_vec_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
-- 回填游标元表(2026-08 DB 并发改造):记录启动幂等回填的增量进度。
-- 当前唯一 key:message_scope_last_id(messages.id 已回填边界,含 extra='{}' 的跳过行)。
CREATE TABLE IF NOT EXISTS backfill_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
-- 回退快照(批次 6.1「undo」):写工具(write/replace/create/update_variables/memory_write)
-- 执行前取逆操作负载落本表,供「回退到此处」恢复。payload 为 JSON 逆操作集
-- (文件原内容内嵌,单文件超 256KB 截断并标 truncated=true,restore 拒绝);
-- anchor_message_id = 快照时该会话 max(messages.id)(无消息为 NULL)。
-- 不设外键:快照生命周期独立于消息清理(truncate/删除),恢复语义由 undo_service 校验。
-- 批 D-1/D-2(2026-10-16 审查修复 03~05):seq = 持久排序字段(写锁内 max+1 分配,
-- 恢复按 seq 逆序界定「目标及其后续」,不再用毫秒时间戳——同毫秒不再误伤);
-- call_id/run_id = 产生快照的工具调用身份(可空:旧行与身份缺失场景为 NULL,不伪造)。
CREATE TABLE IF NOT EXISTS undo_snapshots (
  id                TEXT PRIMARY KEY,
  session_id        TEXT NOT NULL,
  anchor_message_id INTEGER,
  tool_name         TEXT NOT NULL,
  label             TEXT NOT NULL DEFAULT '',
  payload           TEXT NOT NULL,
  created_at        TEXT NOT NULL,
  seq               INTEGER,
  call_id           TEXT,
  run_id            TEXT
);
CREATE INDEX IF NOT EXISTS idx_undo_snapshots_session ON undo_snapshots(session_id, created_at);
-- 注意:`idx_undo_snapshots_session_seq` **不在建表批创建**——旧库的 undo_snapshots 里
-- 没有 seq 列(建表批的 CREATE INDEX 会在 ensure 补列之前执行,旧库升级直接炸
-- 「no such column: seq」);该索引由 `ensure_undo_snapshots_restore_columns` 在补列后
-- 创建(fresh 与升级两路径同函数同结果,2026-10-16 批 D 实测修复 + schema_migration_meta 把关)。

-- 角色卡脚本授权台账(2026-09-14,known-limitations L12 后端授权门)。
-- 语义:character_id → 该卡**当前被授权执行的脚本内容哈希**。
-- 哈希绑定脚本正文,卡更新脚本后旧授权自动失效(与前端 localStorage 台账同一模型)。
-- 默认无行 = 未授权 = 后端不执行该卡脚本(fail-closed);global 脚本属用户自有,不受此表约束。
CREATE TABLE IF NOT EXISTS script_authorizations (
  character_id  TEXT PRIMARY KEY,
  script_hash   TEXT NOT NULL,
  authorized_at TEXT NOT NULL
);

-- 任务文件变更台账(2026-09-30 批次 4,PRODCAP-4「交付可审计」)。
-- 语义:任务执行期间工作区文件每被改动一次记一行,供任务详情回答「改了什么」、
-- 查看 unified diff、并按需回滚单个文件。
-- before_blob 存**改动前正文**(上限 256KB,超限只记长度并置 truncated=1):
-- 台账原案只有 before_hash/after_hash,但「看 diff」与「回滚」都需要正文,哈希不可还原内容;
-- 故按 undo_snapshots 的先例存正文,哈希仅用于判等与「基线是否可用」的展示。
-- truncated=1 的行,diff 与回滚端点都返回「基线不可用」,不假装能恢复。
CREATE TABLE IF NOT EXISTS task_file_changes (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id      TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  step_index   INTEGER,
  path         TEXT NOT NULL,
  op           TEXT NOT NULL CHECK (op IN ('create','modify','delete','rollback')),
  source       TEXT NOT NULL CHECK (source IN ('tool','bash','rollback')),
  before_hash  TEXT,
  after_hash   TEXT NOT NULL,
  before_bytes INTEGER NOT NULL DEFAULT 0,
  after_bytes  INTEGER NOT NULL DEFAULT 0,
  before_blob  BLOB,
  truncated    INTEGER NOT NULL DEFAULT 0,
  created_at   TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_task_file_changes_task ON task_file_changes(task_id, id);

-- 任务扫描标记(2026-09-30 批次 4b,PRODCAP-4「交付可审计」):bash 侧启发式树扫描
-- **单次未能完整检出**时记一行(reason 为中文说明),供任务详情说清「不可检测 ≠ 没有变更」。
-- 为什么不塞进 task_file_changes:那条台账的一行 = 一个**文件改动**,扫描缺项不是改动;
-- 且「命令改了文件但扫描没扫完」与「命令什么都没改」都可能**零行**,把标记混进改动行
-- 会同时污染清单长度语义与回滚定位(见 docs/契约.md「任务文件变更台账」小节)。
CREATE TABLE IF NOT EXISTS task_scan_marks (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id    TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  reason     TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_task_scan_marks_task ON task_scan_marks(task_id, id);

-- 任务事件持久化(PRODCAP-1,2026-10-05「进度可续」):任务生命周期事件按任务内单调
-- seq 落库,支持断点补拉与 SSE 回放——断开/重连/通道拥挤后前端仍能拿到权威完整进度,
-- 不再依赖「5s 兜底轮询 + 丢帧容忍」。
-- 语义:一行 = 一条已广播的事件(kind/status/detail/finish_reason/phase/step_index 与
-- SseEvent::Task 载荷逐字段同源);kind=delta 为暂态流式增量**不落库**(80 字/批会灌满表)。
-- 保留窗口:每任务 2000 条,写事务末尾按 seq 删除最旧(window 外补拉返回 truncated 标记)。
CREATE TABLE IF NOT EXISTS task_events (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id       TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  seq           INTEGER NOT NULL,
  kind          TEXT NOT NULL,
  title         TEXT,
  status        TEXT,
  detail        TEXT,
  finish_reason TEXT,
  phase         TEXT,
  step_index    INTEGER,
  created_at    TEXT NOT NULL,
  UNIQUE(task_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_task_events_task_seq ON task_events(task_id, seq);

-- 任务执行轨迹(TMSHOW-1,2026-11-01):任务模式**中间过程**的结构化落库。
-- 此前的可见性只有三类残缺形态:思考正文被直接丢弃(只数字符数)、工具调用与结果被压成
-- 一行 200 字中文状态(无入参无出参)、bash 输出只回灌模型不入库。前端「全消息显示」
-- 与「压缩 + 计数」两档因此无数据可渲染,本表是这两档的唯一数据源。
-- 语义:一行 = 一条执行轨迹条目;`phase` + `step_index` 与 `task_llm_calls` **同口径**,
-- 前端据已有 utils/phaseLabel 归组,不另立归属体系。
-- kind 四值:reasoning=一轮思考正文(整轮一条,不逐块) / tool_call=工具入参 /
--   tool_result=工具出参 / step_result=流程节点正文产出。
-- 截断:正文在**写入侧**硬截断(见 task_service::trace::TRACE_CONTENT_MAX_CHARS),
--   超限置 truncated=1 —— 不设闸门时单任务可膨胀到几十 MB(fs_read 可返回整文件)。
-- 保留窗口:每任务 TRACE_KEEP_PER_TASK 条,写事务末尾按 seq 删最旧(同 task_events 口径)。
CREATE TABLE IF NOT EXISTS task_trace (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id    TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  seq        INTEGER NOT NULL,
  phase      TEXT NOT NULL,
  step_index INTEGER,
  kind       TEXT NOT NULL,
  name       TEXT,
  content    TEXT NOT NULL,
  truncated  INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_task_trace_task_seq ON task_trace(task_id, seq);

-- 电脑操作审计(CU-1,2026-10-06「安全前提」批):每次 cu 类工具调用尝试落一行
-- (成功/被拒都落),回答「模型看了几次屏幕、什么时候被急停/未启用拦下」。
-- 与 exec_audit 分表而非合并:那份是**命令执行**审计(含命令原文与输出摘要),
-- 本表是**屏幕/输入类动作**审计,字段与保留口径同型但语义不同;
-- **屏幕像素一律不入库**:只记范围描述/字节数/sha256/图像引用名(frame_id)。
-- 保留窗口:最近 2000 行(写事务末尾按 id 删除最旧,与 exec_audit 同口径)。
CREATE TABLE IF NOT EXISTS cu_audit (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  ts         TEXT NOT NULL,
  source     TEXT NOT NULL DEFAULT 'chat',
  task_id    TEXT,
  session_id TEXT,
  platform   TEXT NOT NULL DEFAULT '',
  action     TEXT NOT NULL DEFAULT '',
  target     TEXT NOT NULL DEFAULT '',
  decision   TEXT NOT NULL DEFAULT 'allowed',
  result     TEXT NOT NULL DEFAULT '',
  error_code TEXT NOT NULL DEFAULT '',
  image_ref  TEXT NOT NULL DEFAULT '',
  png_bytes  INTEGER,
  sha256     TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_cu_audit_ts ON cu_audit(ts DESC);

-- 任务附件(ATTACH-1,2026-11-03):用户随任务提供的任意文件(不再限于角色卡)。
-- 语义:一行 = 一个已落盘的附件;`rel_path` 是**相对任务 fs 作用域根**的路径
-- (绑定工作区 = `<workspace>/.kedai/attachments/{seq}-{safe}`,未绑定 = scratch 子目录),
-- 模型侧经 `fs_read` / `view_image` 按同一相对路径读取。
-- `name` 保留用户原始文件名(展示用),落盘名另做 sanitize 防覆盖/防穿越。
-- 不参与交付门槛与写所有权:它是**输入**,不是产物(见 delivery.rs / ownership.rs 的边界注释)。
CREATE TABLE IF NOT EXISTS task_attachments (
  id         TEXT PRIMARY KEY,
  task_id    TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  name       TEXT NOT NULL,
  rel_path   TEXT NOT NULL,
  size       INTEGER NOT NULL,
  mime       TEXT,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_task_attachments_task ON task_attachments(task_id, created_at);

-- 任务工具上下文无损卸载(CTXZIP-1):参数与结果原文封装归档,随任务删除。
-- 正文仅首份保存;同任务相同 sha256 的后续记录通过 dedup_of 回读首份。
CREATE TABLE IF NOT EXISTS task_context_packs (
  id         TEXT PRIMARY KEY,
  task_id    TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  session_id TEXT NOT NULL,
  phase      TEXT NOT NULL DEFAULT '',
  step_index INTEGER,
  loop_round INTEGER NOT NULL DEFAULT 0,
  seq        INTEGER NOT NULL,
  tool       TEXT NOT NULL,
  call_id    TEXT NOT NULL DEFAULT '',
  anchor     TEXT NOT NULL DEFAULT '',
  sha256     TEXT NOT NULL DEFAULT '',
  content    TEXT NOT NULL DEFAULT '',
  dedup_of   TEXT,
  chars      INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_task_context_packs_task ON task_context_packs(task_id, seq);
CREATE UNIQUE INDEX IF NOT EXISTS idx_task_context_packs_call ON task_context_packs(task_id, call_id, sha256);
"#;

/// 暴露建表 SQL 供迁移一致性测试比对(旧库 ALTER 补列后应与新建表 schema normalize 一致)
pub fn create_tables_sql() -> &'static str {
    CREATE_TABLES
}
