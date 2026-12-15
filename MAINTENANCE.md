# Kedai 维护指南(MAINTENANCE)

> 面向后续维护者的技术文档。涵盖架构、构建、启动、API 契约、数据库、日志与已知坑位。
> 版本:v0.4.5(前端 Vue3 + 后端 Rust + Tauri 桌面壳) 最后更新:2026-11-05

---

## 0. 架构治理(三结合梯队架构)

**总纲**:借鉴「老中青三结合」组织原则,代码分三层——L1 老层·稳(Anchored Core:parsing/ 兼容解析、models 数据契约、测试套件、SillyTavern 兼容承诺)、L2 中层·干(Orchestration:agents/、services/、api/)、L3 青层·活(Frontier:tools/、skills/、沙箱、新能力)。四种机制:优势互补、传帮带晋升、梯队衔接、动态循环。**详见 `docs/契约-架构与数据.md`(结构性改动先读它再动代码)**。

关键纪律:
- **改 L1 契约**须先写失败测试、声明兼容影响、过评审;协议翻译集中在中层。
- **Mutex 纪律**:全项目锁中毒一律恢复(`.lock().unwrap_or_else(|e| e.into_inner())`),不 panic;**禁止持 std::sync::Mutex guard 跨 `.await`**(Clippy `await_holding_lock` 防护)。
- **DB 并发纪律**:api handler 的同步 DB 调用必须经 `db_call/db_read/db_write`(spawn_blocking),禁止 async 上下文直接持锁;细则见 §7「DB 并发纪律」。
- **渲染性能纪律(前端)**:消息渲染必须走 ChatMessageItem 的缓存 computed,禁止在 v-for 里直接调渲染方法。
- **样式分层纪律(前端,2026-09 D-5 起;2026-09-27 起按域拆分为目录)**:样式在 `web/src/styles/` 下按域分文件(`tokens` 层① 设计变量 / `base` 层② 全局基础层 / `shell` / `panels` / `content` / `task` / `mobile`),`web/src/style.css` 只剩**清单**——`@import "tailwindcss"` + 7 条相对 import,**顺序即级联顺序(`mobile` 必须最后)**;新增组件样式一律 `<style scoped>` 或 Tailwind 工具类,**禁止再往 `styles/` 里加新域**;修改存量组件时顺手把该组件样式搬进 scoped(「改到谁拆谁」,`styles/` 各文件头注释为准);新增样式不得引入 `!important`(存量 13 处,2026-09-27 实测;原写 11 处为 stale,漂移记录见 `FRONTEND-REPORT.md` §3.6)。
- **跨端协议**(前后端 mvu)以 `docs/契约-协议与配置.md` 锁定双端一致,防行为漂移。
- **EJS 自研解释器冻结纪律**:`parsing/assistant/ejs/`(自研迷你 JS 引擎,约 4000 行)**只接受安全修复,不再扩展新能力**。任何新模板能力必须在 `scripts/runtime.rs` 的 rquickjs 沙箱侧实现(rquickjs 自带内存/中断/栈上限,见该文件 `set_memory_limit`/`set_interrupt_handler`)。理由:自研解释器缺引擎级沙箱限额,长期维护成本与风险高于复用;**已加固**(循环步数+墙钟预算、解析深度守卫,见 §10 踩坑记录),但债务不再增长。
- **门禁纪律(2026-09-13 起;2026-09-26 起三处均生效;2026-09-29~10-11 云端两档停用,2026-10-11 恢复)**:`tools/check-all.ps1` 是唯一的本地 CI 入口,现已接三处触发——
  ① `build.ps1` 在构建前跑 `check-all -Quick`,失败即中止构建(`-SkipChecks` 仅限本地应急,
  **交付/试用前必须补跑一次完整 `check-all`**);② `tools/hooks/pre-push` 在推送前跑同一检查
  (装一次:`npm run hooks:install`;紧急可 `git push --no-verify`,同样须事后补跑);
  ③ `.github/workflows/ci.yml`(2026-09-13 落盘,2026-09-26 随远端配置而激活,**2026-09-29~10-11 服务端停用(账号计费阻断),2026-10-11 实测解除并恢复 active**):
  windows-latest 跑同一套 `check-all.ps1`,触发面**刻意收窄**为 `push` 到 `main` + PR +
  手动 `workflow_dispatch`——平台分支与 `main` 逐字节同源(见「平台分支契约」),给它们
  各跑一遍只会重复烧额度(私有仓时代免费档 2000 分钟/月、Windows runner 按 2 倍计费;2026-09-29 转公开后按公共仓口径)。
  ④ `.github/workflows/ci-linux.yml`(2026-09-27 增,QUALITY-FIX Q4):**平台可移植性档**,
  `ubuntu-latest`、按 1 倍计费。`check-ubuntu` 只跑平台无关的几段(fmt / clippy / cargo test /
  前端 typecheck+vitest+bundle budget,**不重复**纯 Node 的文档与架构门禁),用来捕获
  `cfg(windows)` 之外的可移植性回归;`android-smoke` 仅手动(`workflow_dispatch` 选
  `target=android`,默认 `none`)——NDK + `cargo-ndk` 对 `aarch64-linux-android` 交叉编译
  `server-rs` 并自证产物是 `ARM aarch64` + `/system/bin/linker64`,覆盖 Android cfg 路径
  (JNI / bindgen / 平台执行层)。**它不替代 ③**:③ 仍是唯一权威档(全量档;阶段数与开关语义以 §2 与 `tools/check-all.ps1` 为准);本档红同样当门禁处理。
  分档理由(为何独立文件而非同文件加 job)见 `经验.md` E66。
  **恢复态(2026-10-11 起)**:③④ 两档已 `gh workflow enable` 回 active——2026-09-29 起的停用系
  账号计费阻断,解除经实测(见 `遗留.md` CI-BILL-1 追注)。**main 分支保护同日首次开启**
  (require PR + required checks `check`/`check-ubuntu` + `enforce_admins`;见 CI-PROT-1 追注)。
  **不要依赖 CI 兜底(2026-10-11 修订)**:CI 恢复 + 分支保护开启后,`main` 有**合并前强制**(required
  checks `check`/`check-ubuntu` + 禁直推,见 `遗留.md` CI-PROT-1 追注)——但仍有覆盖不到的面:CI 触发面
  **不含平台分支推送**;PR 流程之外,本机钩子(`build.ps1 -Quick` 与 `pre-push`)也仍可 `--no-verify`
  绕过;**绕过后的唯一兜底依旧是本机全量 `npm run check`**。
  变更 `tools/check-*.mjs` 的检查规则时,同步更新本节与本文件的检查项清单。
- **性能门禁(2026-09-14 起,可选)**:`tools/perf-baseline.mjs` 支持 p95 阈值判定
  (`--max-p95-factor`,默认 1.25),基线值存 `tools/perf-baseline.json`;
  经 `check-all.ps1 -Perf` 并入总门禁(**默认关闭**——需服务已在运行,
  避免把「没起服务」误报成门禁失败;服务不可用时 fail-closed 而非静默跳过)。
  判定口径 `p95 <= 基线 × 倍数` 且 `errors == 0`,`p95 < 5ms` 的端点跳过。
  基线是**本机 release 口径**,只作回归对比基准、不是跨机 SLA;换机器或数据量
  变化后须重采样。数据与用法见 `docs/功能-变更史.md` 的「2026-09-14 实测」小节。
  **跳过必须显式可见(2026-09-17 P-12 起)**:未开 `-Perf` 时 `check-all.ps1` 会单独打印
  「性能门禁:未运行」并说明开启方式——此前静默跳过,收尾的「全部通过」容易被误读为
  「性能也通过了」。
- **前端体积预算门禁(2026-09-17 P-12 起)**:`tools/check-bundle.mjs`(纯 Node 零依赖,
  与 `check-frontend-lint.mjs` 同体例:基线常量 + ratchet 只降不升 + `--verbose`)。
  断言四件事:① `web/dist/index.html` 的 modulepreload **不含** `modal-*`
  (2026-09-17 P-8 的固化护栏:弹窗一旦被首屏静态引用即等于懒加载失效);
  ② 首屏集合(entry + 预载 js/css)的 **gzip 总量**;③ 各 chunk gzip 体积(按去哈希名索引,
  哈希会变);④ 全部资产 gzip 总量。按 **gzip** 判定(收益口径贴近用户传输量),
  `--verbose` 同时打印 raw。
  **fail-closed**:`web/dist` 或 `index.html` 缺失即 FAIL,产物不在不等于通过。
  超预算时**先确认增长是否有正当理由**:有则上调预算到实测值 + 10%,无则修代码。
  已知局限:高度可压缩的增长(如重复字节填充)在 gzip 下几乎不涨,可能逃过判定。
- **代际归属与跨代依赖门禁(规则 I/J,2026-09-14 起)**:`tools/check-arch.mjs` 新增两条护栏,
  其唯一机器可读事实源(SSOT)是 **`tools/arch-layers.json`**——
  - **规则 I(代际归属完整性)**:`server-rs/src` 的每个顶层模块/根文件、`web/src` 的每个顶层目录/根文件
    **必须**在 `arch-layers.json` 登记代际(L1/L2/L3/entry)与职责,**未登记即 FAIL**。
    新增或改名顶层模块时先补登记再动代码——没有代际归属的模块无从按分层纪律评审,是「分层叙事的静默失效点」。
  - **规则 J(跨代依赖方向)**:按登记代际与允许方向校验实测 import 图。**新增未登记的越代边即 FAIL**;
    存量越代边必须在 `arch-layers.json` 的 `registeredEdges`(后端)/`frontendRegisteredEdges`(前端)登记,
    写明 `reason`(为何存在)与 `remediation`(收口路径)。登记表**只减不增**:还清一条删一条,
    **禁止为过检查而加条目**(那等同于关掉护栏)。
  - **前后端方向规则不同(务必区分)**:后端是**隔离模型**——L3(工具/沙箱)与 L2(编排)双向互斥,
    青层反向依赖骨干层会让「隔离」名存实亡;前端是**层次模型**——L3(展示)→ L2(状态编排)→ L1(纯契约)
    是严格向下的正常依赖(组件读 store、store 调 composable),故前端**额外允许 L3→L2**。
    配置分别见 `arch-layers.json` 的 `dependencyRules.backendAllowed` / `frontendAllowed`。
  - **修复纪律(2026-09-14 教训)**:规则 I 的前端分支曾误写入后端失败桶,而汇总在后端违规时立即 `exit(1)`,
    导致**前端规则 J 的结论永不打印**(护栏静默失效,且当时 26 项未登记使构建被阻断)。
    现已改为两个失败桶都打印后再统一退出。修改任何门禁脚本的失败聚合逻辑时,
    **必须验证两侧报告都能输出**,并确认退出码仍非 0。
- **依赖供应链纪律(2026-09-13 批次 1 起)**:三把闸已进 `check-all`——
  ① `deps: check-lock-sync`(双 Cargo.lock 漂移检查:src-tauri 内嵌 server-rs 时 cargo 会
  重新解析依赖树,同一后端源码可能编出不同版本依赖;**0 漂移为基线**,新增即 FAIL,
  例外登记在 `tools/lock-sync-baseline.json`);
  ② `cargo audit` 默认**硬门禁**(server-rs 锁历史 0 洞;仅 advisory DB 拉取失败时降级 WARN,
  `-LooseAudit` 可临时降档);**2026-09-30 追注**:当日依赖安全批双锁同步升 `rustls` 0.23.44→0.23.45
  (RUSTSEC-2026-0285,方案 `>=0.23.45`),audit 双锁转绿;
  ③ `npm audit --omit=dev` 警告档(历史 2 洞——sanitize-html 存储型 XSS / nanoid——已修复)。
  **2026-09-30 追注**:现行口径为**硬门禁**(批次 6.1 复核 0 告警后提升,见 `tools/check-all.ps1:14`),
  本行「警告档」为历史层;同日又修复 `markdown-it` 15.0.0→15.0.2(GHSA-253c-mchw-3w2r)。
- 新能力默认进 L3 隔离验证,成熟后按晋升通道(测试通过 + 不破坏协议 + 评审)升级。

### 新能力晋升状态(三结合梯队)

| 能力 | 当前代际 | 状态 |
|---|---|---|
| GENERATE/RENDER 内容注入([GENERATE:BEFORE/AFTER]、{idx}、REGEX) | L3 → 拟 L2 | 已在 engine 挂载,测试覆盖;协议文档见 docs/契约-协议与配置.md |
| @INJECT 精确消息插入(pos/target/regex) | L3 | messages/inject.rs 测试覆盖;协议文档见 docs/契约-协议与配置.md |
| @@ 装饰器解析(parse_decorators/EntryDecorators) | L1 | 已入 world_book.rs 兼容解析 |
| EJS 读取 API(getwi/getchar/injectPrompt 等 15 个) | L3 | ejs 层 10 个测试;injectPrompt 为兼容占位(engine 注入清单未接入) |
| **EJS 自研解释器本体** | **L3·冻结** | **仅接受安全修复,新能力一律走 rquickjs 沙箱**;已加固循环步数/墙钟预算 + 解析深度守卫(5 个新测试) |
| LAST_SEND/LAST_RECEIVE 统计变量 | L2 | engine 收尾写入会话宏,测试覆盖 |
| <#escape-ejs> 作用域转义 | L1 | ejs/mod.rs 占位符方案 + 测试 |
| PatchOp.reason / 转义还原 / delta 无效跳过 / Insert 并入 Replace | L1 | mvu 协议对齐,见 docs/契约-协议与配置.md |

---

## 1. 项目概览与架构

**定位**:本地运行的通用 LLM 智能体 harness(**KedaiAgent**)——双顶层模式(角色扮演 / 文学创作会话 + 任务工作台),内置 Agent 引擎(计划 → 执行 → 反思)与工具 / 授权层,垂直能力以**官方能力包**形态交付(默认关、显式启用);SillyTavern 生态原生兼容落在解析层。
**许可**:MIT(根 `LICENSE`);本应用免费分发,不存在针对软件本体的收费项目。**版本后缀**:`Alpha` 测试版(可能有恶性 BUG)/ `Beta` 预览版 / 大写字母 修复版 / 无后缀 稳定版。

```
kedai/
├── server-rs/                  # 后端:Rust + axum + tokio + rusqlite(核心,可单独交付)
│   ├── src/
│   │   ├── main.rs             # 命令行入口(健康自检 + run_server)
│   │   ├── lib.rs              # 库入口(run_server 供 main/Tauri 复用,build_test_app)
│   │   ├── config.rs           # 配置加载(环境变量 + .env,支持 DATA_DIR/LOG_DIR 注入)
│   │   ├── api/                # 路由层:mod.rs(组装/CORS/SPA 回退)+ routes/ 五域(chat/settings/agent/content/misc)
│   │   │   │                   #   + static_files.rs(静态文档/SPA 回退)+ util.rs(WithStatus/db_err)
│   │   │   │                   #   + errors.rs(结构化错误码 ErrorCode/err_with_code)
│   │   ├── agents/
│   │   │   ├── engine/         # 目录模块(拆分自原 engine.rs):mod.rs(主流程)+ run_loop/run_finish/run_scripts
│   │   │   │                   #   + messages/ 目录(build/inject/trim)+ worldbook/executor/mvu/compaction/reflector_integration
│   │   │   ├── state_machine.rs# 8 状态 + 迁移表(幂等迁移)
│   │   │   ├── planner.rs      # fast/deep 计划 + 算式识别
│   │   │   └── reflector.rs    # 质量反思(空/截断/未答疑问 3 规则)
│   │   ├── connectors/         # LLM 后端适配(openai_compatible/ 目录模块 + mock)
│   │   ├── tools/              # 工具系统(registry / calculator / memory / agent_tools)
│   │   ├── models/             # db/ 目录(schema 建表/backfill 迁移)/ types.rs(契约类型)
│   │   ├── parsing/            # character_card.rs + assistant/(ejs/ 目录模块:mvu 变量渲染)
│   │   ├── services/           # character / session / agent_session / token 服务
│   │   └── utils/logging.rs    # tracing 日志:PinoFormat JSON + non-blocking 双 channel(按天归档)
│   └── tests/                  # API 集成测试(api_integration/assistant/agent_flows/prompt_inject/settings_connector/security/world_books)
├── web/                        # 前端:Vue 3 + Vite + Tailwind v4 + Pinia
│   └── src/
│       ├── api/                # 目录模块(拆分自 api.ts):client/types/characters/sessions/worldbooks/... + index 聚合
│       ├── stores/             # Pinia 七子 store(character/chat/genSettings/modelConn/resources/task/uiPrefs)
│       ├── store.ts            # 全局状态门面(facade,聚合七子 store 保持原引用路径)
│       ├── sseReducer.ts       # SSE 事件纯函数(拆分自 store)
│       ├── mvu/                # 前端 mvu 变量系统(parser/variables/host/mvuStore)
│       └── components/         # Sidebar / ChatWindow / ChatInput / AgentDock / SettingsModal
│           └── settings/       # 设置弹窗十一 section(Api/Connection/GenParams/PromptInject/Agent/AgentFlow/PresetImportExport/DataManagement/Ui/Mcp/Embedding)
├── src-tauri/                  # Tauri 2 桌面壳:窗口加载 http://127.0.0.1:3001,进程内复用 run_server
│   ├── src/lib.rs              # 数据目录注入(%APPDATA%\com.kedai.app)+ 服务自检/启动
│   └── tauri.conf.json         # 窗口 1280×800、NSIS 打包、图标
├── tools/make-icons.ps1        # 品牌图标生成脚本(圆角 + 透明背景,零依赖)
├── tools/watch.ps1             # 开发期增量编译:监听前后端源码,保留 target,不跑门禁
├── start.ps1                   # 智能启动:默认测试版(浏览器模式),-Portable 启动便携版;按 mtime 选最新产物
├── build.ps1                   # 全量构建(默认双端同步:前端 + Rust release + 便携版;-TestOnly 仅测试版;-Tauri 追加 NSIS)
├── Kedai.exe / Kedai.lnk       # 图形启动器(双击正式入口;源码在 launcher/,由 build.ps1 幂等维护)
├── logs/                       # 运行日志(自动清理 3 天前;桌面场景在 %APPDATA%\com.kedai.app\logs)
├── data/                       # SQLite + 角色卡原图 + avatars(勿删)
└── docs/                       # 技术文档(活文档 + archive/ 历史归档;索引见 docs/README.md)
```

### 请求数据流

```
浏览器 → /api/xxx → api/mod.rs 路由 → services → SQLite(rusqlite)
                                        └→ connectors(LLM)→ SSE 流回推
```

### Agent 引擎状态机

`idle → planning → executing ⇄ tool_call → reflecting → finished`,可 `interrupted`/`error`。
中断通过 `watch::channel<bool>` 中止标志贯穿全链路。

---

## 2. 快速命令速查

| 操作 | 命令 | 说明 |
|---|---|---|
| 一键启动(桌面) | 双击 `Kedai.lnk` 或 `.\start.ps1 -Portable` | lnk 指向项目根 `Kedai.exe` 图形启动器(过期/漂移自动询问重建);`.\start.ps1` 默认启动测试版浏览器模式 |
| 桌面安装包 | `.\build.ps1 -Tauri` | 双端同步之外追加 NSIS 安装程序(需 `@tauri-apps/cli`);安装后从开始菜单启动 |
| 全量构建(升版/交付) | `.\build.ps1` | **版本号更新后、发布/交付前跑这条**:默认双端同步产出前端 web/dist + Rust release(测试版)+ 便携版 + 构建指纹;`-TestOnly` 仅测试版(不刷新便携版)、`-Dev` 只编 debug(保留 target)、`-NoWeb` 仅 Rust、`-Tauri` 追加 NSIS 打包。**日常改代码不要每次全量,用下一行增量** |
| 兼容别名 | `npm run build:all` / `npm run build:rs` | 均等价 `.\build.ps1`(双端同步);`npm run build:test` 等价 `.\build.ps1 -TestOnly` |
| 发布归档(7z) | `.\tools\pack-7z.ps1 [-Build]` | 便携版 → `dist\Kedai-<版本>-win64-portable.7z`(命名与归档内结构对齐历史体例;`-Build` 则先跑一次全量双端构建);出包前校验 sidecar 版本与源码一致 + 测试版/便携版 `dist_hash` 一致;7z.exe 按 参数/PATH/注册表/常见目录 探测,缺失时回退系统 bsdtar(`--format=7zip`) |
| 统一改版本号 | `npm run version:bump -- x.y.z` | **9 个文件一次改全**(2 个 package.json、3 个 Cargo.toml、tauri.conf.json、package-lock.json 全部自身版本、`AboutSection.vue` 的 `FALLBACK_VERSION`、本文档版本行);其中 **8 处声明由 `build.ps1::Assert-VersionConsistency` 校验**(改漏即构建报错);支持 `-DryRun` 预览。**改完版本号后必须接着跑一次完整 `.\build.ps1`**(增量 `watch.ps1` 不刷新 `dist\`、便携版与 sidecar 指纹) |
| 后端测试 | `cd server-rs && cargo test -j 8` | **2509 个测试(1955 单测 + 554 集成),96 个集成文件**,**需在 vcvars64 环境**;前端 `npm test -w web` **2166 个(201 文件;静态计数，运行时用例以 Vitest 输出为准)**。数字由 `node tools/count-tests.mjs` 自动统计,勿手抄——`npm run count:tests` 查看当前值,`npm run check:tests` 校验文档是否漂移(**2026-09-26 起逐行扫描本节与根 `README.md` 的全部复写处,并校验集成文件数**;其余由代码/脚本派生的计数——表数、`ensure_*` 个数、映射组数、规则字母、ratchet 基线、枚举变体数、门禁阶段数、工具链版本——由 `npm run check:doc-claims` 守护) |


| 全量检查(本地 CI) | `npm run check` | `tools/check-all.ps1`——**本行是本仓库门禁阶段清单的唯一展开处**,其余文档只写「见本节」。顺序:fmt → clippy → cargo test → **cargo audit(硬门禁,双 Cargo.lock)** → docs: check-docs → docs: check-doc-claims(计数类硬口径;**GATE-1,2026-10-06:与 check-docs 同段,不再受 `-SkipRust`/`-SkipWeb` 影响**) → docs: check-tutorial(新手教程防漂移,**2026-10-10 TUTSYNC OB-12 新增**:步骤 id↔文案、跳转落点与界面名词表、退役名、速览覆盖、步数派生;与文档两段同档,只被 `-AuditOnly` 跳过) → lock-sync(双锁漂移)→ contract → settings parity(设置字段三组对拍,C-2B 新增;**C-2F-5 增类型类别与取值域**——类型按 bool/number/string/string[]/enum/object/unknown 跨侧比对,取值域从 `patch/*.rs` 的 PatchError 派生并与脚本内 `VALUE_RULES` 登记表逐条对拍,新增受限字段不登记即 FAIL)→ arch self-test(check-arch 检测逻辑 fixture 自测,**2026-10-24 C-2-0 新增**)→ tools: logdigest / task-quality self-test(摘要的失败识别、窗口合并、退出码、编码与字节预算；任务质量评测的独立断言、配对分母和盲审映射自测，不调用模型)→ arch(规则集以 `tools/check-arch.mjs` 为准,A–M;已登记依赖按 wiring/debt 分栏;组件直改 state 总量 ratchet 基线 112)→ arch file-size(超千行非测试源文件只降不升,C-2E 新增;基线见 `tools/file-size-baseline.json`)→ count: tests → 类型 ratchet → 零测试 ratchet(test-ratchet,**2026-10-06 FE-11 新增**:新增源码文件无测试 import 即 FAIL) → 样式纪律 ratchet(css-discipline,2026-10-02 UIP-8 新增;UIP-10 增第 4 条间距裸值 ratchet)→ 文案标点纪律(**text-punct,2026-10-31 UIVIS-3/UI-B4 新增**:`.vue` 的 `<template>` 内、标签外、`{{ }}` 之外的文本节点里汉字后不得跟半角 `, ; : ? !`，另扫两张登记文案表（`api/labels.ts` / `utils/tutorialCopy.ts`）;基线 **0**,一次清零防回流)→ eslint → **npm audit(硬门禁)** → vue-tsc(**硬门禁**)→ vitest → vite build → bundle budget(体积预算)→ perf(-Perf 才跑)。**已接入 build.ps1 与 pre-push hook**;云端为 GitHub Actions 两档(权威档 `ci.yml` = 本清单全量,平台档 `ci-linux.yml` = 任务质量评测自测/fmt/clippy/cargo test/前端三段 + 手动 Android 交叉编译冒烟;2026-09-26 激活,**2026-09-29~10-11 停用,2026-10-11 恢复**,见 §0 门禁纪律);`-Quick` 跳 vite build 与 bundle budget,**`-Bundle`(2026-10-06 FE-10)即便在 `-Quick` 下也运行这两段——pre-push 用 `-Quick -Bundle`,把体积预算纳入推送前路径;build.ps1 的 `-Quick` 不带它,避免与 `[1/3]` 重复构建**,`-SkipWeb` 跳 web 与契约段(**文档三段不在其中**——GATE-1 后它们与审计段同档,只被 `-AuditOnly` 跳过);**`-StaticOnly`(2026-11-01 CI 提效批)只跑「与编译产物无关」的检查**——文档三段 + 全部 12 段纯 Node 静态检查(契约/架构/计数/两个 ratchet/css/标点)+ 审计两段,跳过 fmt/clippy/cargo test 与前端四段;它**优先于 `-SkipWeb`**(后者会连带跳过那 12 段静态检查,不足以支撑「跳编译、保口径」的场景,CI 的 main 轻量档 `check-main` 即用此档),`-AuditOnly` 只跑两段 audit(并跳过文档段、全部编译/测试/构建)。 **工具链口径(2026-09-27 起,见 `经验.md` E60/E63)**:真值源是仓库根 **`rust-toolchain.toml`**——仓库内任何 rustup 代理调用(`cargo`/`rustc`/`rustfmt`/`clippy`)都解析到它的 `channel`,换机、换会话、`rustup update stable` 都不再改变口径。CI 各 workflow 里的 `dtolnay/rust-toolchain@<版本>` 是**必须逐处手写同步处**(该 action 明确不支持读 toolchain 文件;2026-09-27 起 `check-doc-claims` 扫 `.github/workflows` 下**每一处**取值与 toml 比对,不再只看第一处),它与本文档工具链行一起被 `npm run check:doc-claims` 逐条钉死——版本漂移**先在门禁转红**,而不是等 CI 炸。升版按 `rust-toolchain.toml` 头注释的五步走(改 channel → 装新工具链 → 同步各 workflow 与本文档 → 本地 `npm run check` 复现并修掉新 lint → 一起提交),别拿 CI 当选 lint 的地方。 |`check-arch` 规则自 2026-09-14 起含 C/D/E/G/H/I/J(代际归属与跨代方向以 `tools/arch-layers.json` 为 SSOT),**2026-09-17 起增规则 L**(JNI 按名调用桥类的登记完整性)、**2026-10-05 起增规则 M**(PRODCAP-5:测试专用构造器 `build_test_app` 不得被生产入口引用——集成测试链接非 test 构建的 lib,`#[cfg(test)]` 门控不可行,改由脚本扫 `main.rs`/`bin/*.rs`/`src-tauri/src` 断言零引用);`check-bundle` 自 2026-09-17 起(基线在脚本内,ratchet 只降不升) |

- **文件大小与直写 ratchet（2026-10-25 C-2E 起）**：`tools/check-file-size.mjs` 对 22 个超千行非测试源文件做只降不升（基线 `tools/file-size-baseline.json`）；`check-arch` 的组件直改 state 总量基线 113。两者都在 `check-all` 内，新增超限即 FAIL。
| 开发模式 | `cd server-rs && cargo run` + `npm run dev -w web` | 后端 3001 / 前端 5173(代理到 3001) |
| 增量构建(日常开发) | `.\tools\watch.ps1` 或 `npm run watch` | **正常开发内循环用这条**:监听前后端源码,变更后自动增量编译——后端 `cargo build`(debug,保留 target)、前端 `npm run build -w web`;`-Once` 单次、`-RustOnly`/`-WebOnly` 分侧、`-Check` 只检查、`-Release` 增量 release、`-MainBinOnly` 只编 `kedai-server`(省两条无关 bin 的链接)、`-EmbedWeb` 刷新编译期内嵌 dist、`-DryRun` 只打印命令。不跑门禁、不产便携版;升版/交付前仍须完整 `.\build.ps1`。**调试信息按档分设:`profile.dev` 为 `debug = 1`(line-tables-only,保留 panic 行号)、`profile.test` 为 `debug = 0`(测试 PDB 11GB→3.2GB 且编译快 28%)**,两档结论相反的理由见 §10 条目 34 |
| Headless 单次任务(开发/评测) | `cargo build --manifest-path server-rs/Cargo.toml --bin kedai-agent` → `server-rs\target\debug\kedai-agent.exe --prompt-file <题面> --workspace <沙箱目录> --out <结果 JSON>` | HARNESS3-5(2026-10-01):进程内直跑一个 solo 任务,**不起服务、不依赖 web/dist、不装 MCP**;`--workspace` 与界面创建任务**同一把校验**;退出码 0(done)/1(partial/error/ended/timeout)/2(参数或环境错误);命令执行在本进程内存态默认开(**不写用户设置文件**);`--timeout-secs`(缺省 3600,0=不限)超时对任务发 stop 后按 `timeout` 收尾;结果 JSON `{task_id,status,summary,files_changed[],usage}`。它**不进产品面叙事**——开发/评测入口,随 `cargo build` 即得;详细边界见 `功能-变更史.md` 2026-10-01 章 |
| 前端构建 | `npm run build -w web` | 产出 web/dist(编译进 exe 用) |

> **⚠️ 关键**:本机 cargo 编译必须先加载 VS 环境,否则报 `link.exe not found`:
> ```
> cmd /c "call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" && cd server-rs && cargo build --release"
> ```
> `build.ps1` 内部已做此处理,直接 `.\build.ps1` 最省事。

---

## 3. 环境依赖(本机已配置,新机器需重装)

| 依赖 | 版本 | 安装方式 | 备注 |
|---|---|---|---|
| Rust 工具链 | 1.97.1 stable | `rustup`(本机经清华镜像安装) | **口径真值源 = 仓库根 `rust-toolchain.toml`**(2026-09-27 起,见 §4 的「工具链口径」);rustup/cargo/rustc 在 `~/.cargo/bin`(可能不在 PATH,用全路径或加 PATH)。Android 交叉目标不在 toml 声明,按需 `rustup target add --toolchain 1.97.1 <target>` |
| VS2022 Build Tools | 17.14(C++ 工作负载) | winget | 提供 MSVC 链接器 `link.exe` 与 cl.exe(必需) |
| Node.js | ≥ 18(验证 24) | 已有 | 仅前端构建需要;发布 exe 运行时**不需要** Node |
| cargo-audit | 0.22.2 | `cargo install cargo-audit --locked` | `check-all` 的依赖审计阶段(**硬门禁**;未安装时该阶段提示跳过)。advisory DB 当前经 Gitee 镜像拉取 |

### 原生依赖说明(Phase 3 起)

| 依赖 | 形式 | 备注 |
|---|---|---|
| `sqlite-vec` 0.1.9 | C 源码静态编译(`cc` + `cl.exe`) | 记忆库向量检索的 `vec0` 虚拟表扩展;走 `sqlite3_auto_extension` 全局注册(`models/db/mod.rs::register_sqlite_vec`),产物仍为**单 exe**,便携版无需附带 dll。仅需已有 MSVC 工具链,不引入 cmake/clang/nasm。 |

### crates 国内镜像(已配置 `~/.cargo/config.toml`)

```toml
[source.crates-io]
replace-with = "ustc"
[source.ustc]
registry = "sparse+https://mirrors.ustc.edu.cn/crates.io-index/"
[net]
git-fetch-with-cli = true
```

若官方源可用,可改回 `crates-io` 直连。

---

## 4. 构建与发布

### 单二进制原理

`kedai-server.exe` 通过 `include_dir!` **内嵌** `web/dist`(编译期快照,见 `server-rs/src/api/static_files.rs`)。
运行时默认只服务内嵌版本;仅显式设置环境变量 `KEDAI_WEB_DIST` 指向磁盘目录时才用磁盘版覆盖
(开发调试用,见 `server-rs/src/config.rs`)。

因此**交付产物 exe 必须重新构建**才会带上新界面;开发期可用 `KEDAI_WEB_DIST=web/dist` 直接读磁盘版
(或由 `watch.ps1` 持续刷新 `web/dist`),不必每次重编 exe。`server-rs/build.rs` 的
`rerun-if-changed=../web/dist` 保证 cargo 感知前端变化,构建脚本另有 mtime 兜底检测。

### 增量构建与全量构建(怎么选)

两条链解决两个问题,不要混用:

| 路径 | 脚本 | 何时用 | 行为与产物 |
|---|---|---|---|
| 增量构建 | `.\tools\watch.ps1`(或 `npm run watch`) | **日常开发**:改一行就想看结果 | 监听源码变更,后端 `cargo build`(debug)+ 前端 `npm run build -w web`;**保留 `target`**、不跑门禁、不产 release/便携版 |
| 全量构建 | `.\build.ps1` | **版本号更新后**、发布/交付前、需要双端同步产物时 | 门禁(`check-all -Quick`)→ 前端 → Rust release → 便携版 → 构建指纹 sidecar;默认收尾删除 `target` 释放磁盘 |

- **日常开发不要反复跑 `.\build.ps1`**:它每次都跑门禁并重建双端,收尾还会删 `target`,下一次等于全量重编。改代码的验收用 `watch.ps1` + `start.ps1`(测试版识别最新 debug 产物,并以磁盘 `web/dist` 启动),或直接用 `npm run dev -w web` 做前端热更新。
- **版本号更新后必须跑一次完整 `.\build.ps1`**:`npm run version:bump -- x.y.z` 只改源码/配置里的 9 个文件,**不会刷新** `dist\`、便携版、根 `Kedai.exe` 与 `<exe>.build.json`;全量构建才会用 `Assert-VersionConsistency` 校验 8 处声明,并产出同指纹的两端产物。
- 只想验证能否编译:`watch.ps1 -Once`(或 `-Check`);只想出测试版 exe(不刷新便携版):`build.ps1 -TestOnly`,但交付前仍须补一次完整全量构建。

### 构建流程

```powershell
.\build.ps1            # 全量双端同步:版本号更新后 / 发布 / 交付前
.\build.ps1 -TestOnly  # 只产出测试版(不刷新便携版;交付前补完整全量)
```

> **本机环境提示(2026-08 批次构建时验证)**:裸 shell 里没有 cargo——MSVC toolchain 需先
> `call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"`,
> 再在同一 shell 里执行 build.ps1(脚本内部直接调 cargo/npm,继承环境)。
> Git Bash 里用 `cmd //c "<包装.bat>"` 嵌套调用。另外:构建只跑 debug 不代表 exe 版已更新,
> 交付前必须跑 `.\build.ps1`(详见 AGENTS.md「构建提醒」)。

产物:`dist\kedai-server.exe`(测试版)+ `dist\Kedai-portable\Kedai.exe`(便携版),各自约 20~30MB。
双端全量构建约 5~10 分钟(便携版含 Tauri 全量编译)。**日常内循环用 `.\tools\watch.ps1`**,
不要用 `-TestOnly` 反复跑全量;`-Dev` 只编 debug 且保留 `target`,适合需要 debug 产物又不想跑发布链时。

### 开发期自动增量编译(tools/watch.ps1)

交付构建(`build.ps1`)会跑完整门禁,并在收尾删除 `target` 释放磁盘,不适合「改一行等半天」的内循环。
`tools/watch.ps1` 只做增量编译:监听 `server-rs\src` / `web\src` 等源码,变更后分别执行
`cargo build`(debug)或 `npm run build -w web`——**保留 `target`、不跑门禁、不产出 release/便携版**。

```powershell
.\tools\watch.ps1            # 监听两端,Ctrl+C 退出(日常开发)
npm run watch                # 同上(npm 别名)
.\tools\watch.ps1 -Once      # 只编译一次后退出
.\tools\watch.ps1 -Check     # 后端只做 cargo check(最快)
.\tools\watch.ps1 -Release   # 后端用 release profile 增量编译(仍不产 dist/便携版)
.\tools\watch.ps1 -MainBinOnly  # 只编 kedai-server(不链 kedai-agent / kedai-data-merge)
.\tools\watch.ps1 -EmbedWeb  # 前端构建后顺带重编后端(刷新编译期内嵌的 web/dist)
```

`-MainBinOnly` 的适用面:三个 bin 共享同一个库,但**各自独立链接**(2026-10-31 实测单文件
增量 15.6s,其中约 6s 是三条链接)。日常改后端只会起 `kedai-server` 验证,故可省下两条。
**用 headless 评测(`kedai-agent`)前不要加**,否则 `kedai-agent.exe` 会落后于源码;
不加该开关时的行为与改前完全一致。

前端改动默认只重建 `web\dist`。若后端以 `KEDAI_WEB_DIST=web\dist` 启动(`start.ps1` 测试版已自动这样做),
前端刷新无需重编后端;否则(使用内嵌 dist)需要 `-EmbedWeb` 或手动重编。该脚本面向开发,交付/发布前仍须跑
`.\build.ps1`(门禁 + 双端同步)。

**边界**:`watch.ps1` 只监听 `server-rs\src`、`web\src` / `web\public` 及两端配置文件;`src-tauri\src`、
`launcher\src` 的改动不会触发它(改这些目录请跑全量 `.\build.ps1`),`server-rs\tests` 的改动也不会触发
(测试需另行执行)。它只负责编译,不重启正在运行的服务;前端要即时生效仍需 `KEDAI_WEB_DIST` 或 `start.ps1`。

### 版本号更新后的全量构建(固定顺序)

1. `npm run version:bump -- x.y.z`(可先加 `-DryRun` 预览;一次改 9 个文件)
2. `.\build.ps1`(默认全量双端;开头的 `Assert-VersionConsistency` 校验 8 处声明,随后 `check-all -Quick` 门禁、前端、release、便携版一条链)
3. 验收:两端 `<exe>.build.json` 的 `version` 均为新号且 `dist_hash` 一致;`/api/health` 与设置中心底部显示新版本与构建时间
4. 发版需要安装包/归档时再执行 `.\build.ps1 -Tauri` 或 `.\tools\pack-7z.ps1`

> **不要**在升版后用 `watch.ps1` 代替:增量链不刷新 `dist\`、便携版、根 `Kedai.exe` 和指纹 sidecar,
> 版本号表面改了、交付产物仍是旧版。

### 两版同步机制(构建指纹)

测试版与便携版是两条独立编译链,各自把编译那一刻的 `web/dist` 冻结进二进制——分开构建必然漂移。
根治手段是「默认双端同步 + 指纹可查 + 启动对齐」三层:

1. **构建层**:`build.ps1` 默认一次产出两端;每个 dist 产物旁边写 `<exe>.build.json`
   (`{version, build_time, dist_hash}`,算法见 `tools/Write-BuildStamp.ps1`)。
2. **运行时层**:`server-rs/build.rs` 把 `KEDAI_DIST_HASH`/`KEDAI_BUILD_TIME` 编进二进制,
   `GET /api/health` 返回 `{ok, ts, version, build_id, build_time, data_dir, dependencies:{db}}`;设置中心底部常驻显示
   「版本 · 构建时间 · 指纹前 8 位」,两端各开一次对比即可肉眼确认同步。
3. **启动层**:`start.ps1` 的测试版按 mtime 选最新 server 产物(含 `server-rs\target\debug`),统一以磁盘
   `web/dist` 为准,两端指纹不一致只提示不重建;`-Portable` 分支与图形启动器(`Kedai.exe`,源码 `launcher/`)
   在便携版过期/指纹漂移时才执行 `build.ps1` 双端重建。`Kedai.lnk` 指向图形启动器,
   双击自带过期/漂移检测(直接双击 dist 里的裸便携版 exe 没有这层保障)。

### 部署方式

把整个 `kedai/` 目录(或仅 `exe + data + logs`)拷到目标机即可。exe 通过向上遍历定位项目根(找 `web` 目录),因此 **exe 需放在 `server-rs/target/release/` 原路径,或保证其上级存在 `web` 目录**。若想单独分发,保持目录结构即可。

---

## 5. 启动与配置

### 启动器(start.ps1,推荐)

统一 PowerShell 启动脚本(旧 C# `kedai.exe` / `启动Kedai.bat` 已废弃删除):
- 测试版(默认 `.\start.ps1`):在 `dist\kedai-server.exe`、`server-rs\target\{release,debug}`、`src-tauri\target\release` 中按 mtime 选最新产物启动,并自动打开浏览器;debug 产物自动以 `KEDAI_WEB_DIST=web/dist` 启动。`-NoBrowser` 不开浏览器,`-Build` 强制先执行全量 `build.ps1`。
- 正式版(`.\start.ps1 -Portable`):启动 `dist\Kedai-portable\Kedai.exe` 便携版桌面应用(数据存 `%APPDATA%\com.kedai.app`);双击入口是项目根 `Kedai.lnk`(指向 `Kedai.exe` 图形启动器,自带过期/漂移询问重建)。
- 自动重建:启动前**分源**比较——web 源码只比 `web/dist`,Rust/壳源码只比 server 产物;只有对应产物过期才执行 `build.ps1`(默认双端同步),`watch.ps1` / `build.ps1 -Dev` 产出的新鲜增量不会被误判。`-NoRebuild` 跳过。
- **同步纪律**:测试版与便携版是两条独立编译链的产物,`build.ps1` 默认双端同步产出;`-TestOnly`/`-Dev`/`watch.ps1` 只刷新测试侧。测试版以磁盘 `web/dist` 为准,两端 sidecar 指纹(`<exe>.build.json`)不一致只提示;`-Portable` 分支与图形启动器才会自动触发双端重建。
- 两版共用端口 3001 与同一数据目录,勿同时运行。

### 配置(.env,复制自 `.env.example`)

| 变量 | 默认 | 说明 |
|---|---|---|
| HOST / PORT | 127.0.0.1 / 3001 | 监听地址(3001 是前端代理硬契约) |
| DATA_DIR | ./data | SQLite + 角色卡 + avatars |
| CONNECTOR | openai-compatible | `openai-compatible` \| `mock`(未知回退 mock) |
| OPENAI_BASE_URL | https://api.openai.com/v1 | 兼容 Oobabooga/vLLM/Ollama 等 |
| OPENAI_API_KEY | (空) | 无 Key 时自动 mock 演示 |
| OPENAI_MODEL | gpt-4o-mini | 默认模型(可在设置中运行时切换) |
| DEFAULT_TEMPERATURE / DEFAULT_MAX_TOKENS | 0.8 / 1024 | 生成默认参数 |
| LOG_LEVEL | info | debug/info/warn/error |

> `.env` 加载:`dotenvy` 从当前工作目录向上搜索。启动器/直接运行 exe 时 cwd 为项目根,配置正常。

---

## 6. API 契约(维护红线)

> 前端 `api.ts` 与后端 `types.rs` 的字段必须保持逐一对应;改任何响应结构需两端同步,否则前端渲染异常。
> 这是本节唯一保留在此的红线说明——**其余正文已迁出**。

**正文位置(2026-09-16 迁出)**:

| 原小节 | 现位置 |
|---|---|
| 路由总表(全部端点请求/响应字段) | `docs/契约.md` §HTTP API |
| SSE 事件格式(chat/send 与任务事件) | `docs/契约.md` §SSE 线格式 |
| 约定(错误体 `{error:{code,...}}` 七值、状态码、ISO 8601) | `docs/契约.md` §错误体与状态码契约 |
| 线格式冻结清单与机检状态 | `docs/契约.md` §线格式冻结清单 / §机检状态总表 |

修改任一端点前**先读 `docs/契约.md`**,改完跑 `node tools/check-contract.mjs`(37 组 MAPPINGS;未登记的类型不校验)。

---

## 7. 数据库(data/kedai.db)

rusqlite(bundled,零原生依赖),**WAL 模式 + foreign_keys ON**。共 38 张表(定义见 `server-rs/src/models/db/schema.rs`;另有 FTS5 虚拟表 `memory_entries_fts` 与其同步 trigger,不计入表数),核心表:

| 表 | 关键字段/约束 |
|---|---|
| characters | id PK, name, chara_name, description, file_path, avatar_path, data_raw(JSON 字符串), created_at |
| sessions | id PK, character_id **FK→characters ON DELETE CASCADE**, title, created_at, updated_at |
| messages | id INTEGER PK AUTOINCREMENT, session_id FK→sessions CASCADE, role CHECK(user/assistant/system), content, extra(JSON), created_at;索引(session_id, id) |
| agent_sessions | id PK, session_id **UNIQUE** FK→sessions CASCADE, state, plan/steps(JSON), step_index, agent_mode, started_at, updated_at |
| tool_calls | id PK, agent_session_id FK→agent_sessions CASCADE, name, input/output(JSON), duration_ms, created_at;索引(agent_session_id) |
| world_books | 独立世界书:原始 JSON(data_raw)、绑定角色、启用状态、条目统计 |
| skills / agent_subtasks | 技能库 / Agent 子任务 |
| session_vars / session_assistant_vars | 会话宏变量 / 酒馆助手变量树(stat_data) |
| session_usage / global_usage | 会话级 / 全局 token 用量统计 |
| tasks / task_subtasks / task_usage / task_llm_calls / task_messages | 任务模式:任务/子任务/token 用量/LLM 调用追踪/阶段消息 |
| memory_entries | 跨会话记忆蒸馏条目(按角色维度,含 selected/pinned) |
| scope_variables / backfill_meta | 7 作用域变量 / 增量回填游标 |
| contract_changelog / kaleido_state / kaleido_changelog | 契约变更历史 / kaleido 状态与历史 |
| llm_requests / session_compactions / undo_snapshots / user_scripts / quick_replies | LLM 请求缓存诊断 / 压缩记录 / 撤销快照 / 用户脚本 / 快速回复 |

> 迁移逻辑见 `server-rs/src/migration/`(backup/conflict/ddl/merge/mod 目录模块),表结构定义见 `server-rs/src/models/db/`(mod/schema/backfill)。

### 维护注意

- **数据兼容**:表结构与原 Node 版完全一致,旧 `kedai.db` 可直接使用(已验证)
- **备份**:复制 `data/` 目录即可(SQLite WAL 模式建议先停服再拷,或同时拷 `-wal`/`-shm`)
- **⭐ 代码约定**:`Db::write()` 返回 `MutexGuard<Connection>`,**必须在其作用域结束后再调用其他取写锁方法**,否则 std::sync::Mutex 重入死锁(曾踩坑,详见 §10);只读查询用 `Db::read()`(连接池,无此约束)

### DB 并发纪律(2026-08 改造)

- **两类句柄**:`Db::read()` 返回只读连接池句柄(`PooledRead`),**SELECT 专用**,可并发多连接;`Db::write()` 返回全局唯一写连接的 `MutexGuard`,一切写 SQL 与「读+写同事务」的混合场景走它。
- **handler 必须过阻塞池**:api handler 禁止在 async 上下文直接执行同步 DB 调用(会卡住 tokio worker);一律经 `AppState::db_call`(任意 services 同步方法)/ `db_read`(只读闭包)/ `db_write`(写闭包),三者内部均为 `spawn_blocking`。
- **db_write 非重入**:闭包执行期间已持有唯一写连接,**闭包内不得再调用会重新获取写锁的 services 写方法**(Mutex 非重入 → 自死锁);需要走 services 写方法时用 `db_call`(连接由服务内部按需获取)。
- **失败出口**:阻塞任务 JoinError / 连接池错误 / 服务内 String 错误统一由 api 层 `db_err` 转 500 + `code: "DB"`;锁中毒一律恢复(`.lock().unwrap_or_else(|e| e.into_inner())`),不 panic。

---

## 8. 日志

- 位置:`logs/kedai-YYYY-MM-DD.log`,按天归档(自研 DailyFileWriter,命名与旧 logger 时代一致)
- 格式:pino 风格 JSON 行:`{"level":"info","time":"...","msg":"...",...自定义字段}`(2026-09 D-4 起键序非字母序:level/time/msg 在前;离线比对脚本注意)
- 实现:tracing + tracing-subscriber(PinoFormat)+ non-blocking 双 channel(stdout/文件),热路径无锁;`RUST_LOG` 环境变量覆盖级别(默认取 LOG_LEVEL/info,白名单压制第三方库 debug 噪音)
- 双写:控制台 + 文件;启动时清理 3 天前的旧日志
- 新增日志字段约定(见 utils/logging.rs 头部):字符串走 record_str 绝不回解析;复合 JSON 值经 `%JsonField(v)` 透传
- 排查问题先看 `logs/` 当天文件

---

## 9. 常见维护操作

| 场景 | 操作 |
|---|---|
| 换 LLM 后端 | 改 `.env` 的 OPENAI_BASE_URL / API_KEY,重启 |
| 换默认模型 | 改 OPENAI_MODEL;或运行中在设置界面切换(持久化于内存,重启失效) |
| 改默认系统提示词 | 改 `data/settings.json` 的 `agent_system_prompt`(优先级最高,保存即生效);运行中的服务需重启才读取;代码内置默认在 `server-rs/src/services/settings_service/params.rs`(default_roleplay_agent_prompt,新装/空值回填用);显式清空时另由引擎兜底模板兜底:`server-rs/src/agents/engine/messages/build.rs`(build_llm_messages_with_position),均需重编译 |
| 演示模式 | CONNECTOR=mock 或清空 API Key,启动即演示 |
| 端口被占 | `netstat -ano \| findstr ":3001"` → `taskkill /f /pid <pid>`;注意可能残留 Node 旧服务 |
| 前端改了没生效 | 开发期先确认 `watch.ps1` 在跑、且由 `start.ps1`/`KEDAI_WEB_DIST` 指向磁盘 `web/dist`;交付 exe 需重新 `.\build.ps1`(exe 内嵌的是编译期快照) |
| 数据迁移/备份 | 停服后复制 `data/` |
| 磁盘瘦身 | 见下方「空间清理与数据布局」:可安全删除 `server-rs/target`、`node_modules`、`sandbox`、`dist`、`logs` 等可再生目录 |
| 跑测试 | vcvars64 环境 + `cargo test` |
| 深链设置 | 浏览器访问 `http://127.0.0.1:3001/#settings` 直接开设置 |
| **改了用户可见入口 / 界面名 / 设置分区** | 新手教程与关于页速览会跟着失效(2026-10-10 实测:IMPHUB 删掉「预设导入」后教程仍向用户承诺它,而当时全仓无此信号)。现由 `docs: check-tutorial` 硬门禁盯着:`node tools/check-tutorial.mjs` 红了就改 `web/src/utils/tutorialCopy.ts`(步骤表 + 关于页速览**同一份**来源);若界面确实改名,还要同步该脚本顶部的 `UI_NOUNS` 名词表 |

### 空间清理与数据布局(磁盘瘦身)

> 项目主要占用来自**构建缓存**(可安全删除、随构建自动重建);用户数据集中在 `data/`,**切勿删除**。

| 目录 | 典型大小 | 可否删 | 恢复方式 |
|---|---|---|---|
| `server-rs/target/` | 数 GB~11GB | ✅ | `cargo build/test`(vcvars64 环境,全量重编) |
| `src-tauri/target/` | ~2.3GB | ✅ | `build.ps1 -Tauri` 重打桌面包 |
| `node_modules/`(根) | ~112MB | ✅ | `npm install`(根目录,npm workspace 自动装 `web/`) |
| `sandbox/` | ~65MB | ✅ | 需参考插件源码时从 GitHub 重新下载 |
| `dist/` | ~28MB | ✅ | `build.ps1 -Tauri` 重建便携版 |
| `data-backup-before-v3fix/` | ~20MB | ✅ | 一次性旧备份,删后不可恢复 |
| `launcher/target/` | ~10MB | ✅ | 编译启动器时重建 |
| `logs/` | ~1MB | ✅ | 运行日志,启动时自动重建(桌面场景在 `%APPDATA%\com.kedai.app\logs`) |
| **`data/`** | — | ❌ | **用户数据**:`kedai.db`(SQLite)、`characters/`(角色卡原图+JSON)、`avatars/`、`settings.json`、`prompt_floors.json`、`agent_flows.json`、`AGENTS_RUNTIME.md`(角色扮演运行时主提示词)、`AGENTS_RUNTIME.task.md`(任务模式运行时主提示词;缺省不存在 = 不注入,RTSPLIT-1) |
| `web/dist/` | — | ❌(建议保留) | 前端产物,exe 编译期内嵌;删除后仅影响「磁盘优先」调试路径,内嵌版本仍可用 |
| `.env` / `src/` / 文档 | — | ❌ | 源码与配置 |

- **清理命令**(PowerShell,应用停止时执行):
  ```powershell
  Remove-Item server-rs\target, src-tauri\target, launcher\target, node_modules, sandbox, dist, logs, data-backup-before-v3fix -Recurse -Force
  npm install   # 恢复依赖(如不删除 node_modules 可跳过)
  ```
- **实测记录(2026-08-12)**:删除上述全部目录回收约 **13.5GB**(server-rs/target 11.3G + src-tauri/target 2.3G + node_modules 112M + sandbox 65M + dist 28M + data-backup 20M + launcher/target 10M + logs 1.2M)。`data/`(角色卡、数据库、设置)与 `web/dist` 未动,应用数据完整。
- **注意**:删除 `server-rs/target` 后,首次 `cargo build/test` 需全量重编(集成测试编译约 2~5 分钟量级);删除 `node_modules` 后必须 `npm install` 才能构建/开发前端。

---

## 10. 已知问题与注意事项(踩坑记录)

> **正文已迁出**(2026-09-16 文档整合):条目 1~32 的完整「现象 / 根因 / 做法」见
> `docs/经验.md`(分布在其 §一 环境与工具链、§二 构建与发布、§三 测量与实验、
> §五 并发与资源、§六 测试与门禁各组)。本节原位保留**编号与标题索引**。
>
> **编号纪律**:条目编号是全仓引用锚点——源码注释与文档按「`MAINTENANCE.md` §10 条目 N」
> 引用(现存量引用如条目 22、条目 29)。**编号不得重编、不得复用**;新增踩坑请追加到
> `docs/经验.md`,并回到本表追加一行索引(编号继续递增)。
>
> 注:源文档中**编号 11 出现两次**(一个关于便携版 `README.txt` 的 BOM,一个关于 mvu
> 来源澄清),系历史编号重复,照录保留,勿当笔误「修正」。

| 编号 | 标题 | 现位置 |
|---|---|---|
| 1 | cargo 必须 vcvars64 环境 | `docs/经验.md` |
| 2 | std::sync::Mutex 不可重入 | `docs/经验.md` |
| 3 | PowerShell 5.1 中文乱码 | `docs/经验.md` |
| 4 | PowerShell 里 `curl` 是别名 | `docs/经验.md` |
| 5 | axum 0.8 路由语法 | `docs/经验.md` |
| 6 | 端口残留 | `docs/经验.md` |
| 7 | tiktoken-rs 首次运行需联网下载 BPE 词表 | `docs/经验.md` |
| 8 | history 注入 | `docs/经验.md` |
| 9 | `.env` 修改即时性 | `docs/经验.md` |
| 10 | 日志编码 | `docs/经验.md` |
| 11 | 便携版 README.txt 保留 UTF-8 BOM(有意) | `docs/经验.md` |
| 11 | mvu 系统来源澄清(重要) | `docs/经验.md` |
| 12 | 导入 ST 预设的空楼层过滤 | `docs/经验.md` |
| 13 | 变量协议示例不要写进恒存在的 system 提示词 | `docs/经验.md` |
| 14 | 沙箱 realm 与酒馆不同:同卡脚本共享 window 需显式机制 | `docs/经验.md` |
| 15 | 悬浮窗脚本依赖的 jQuery 面比想象宽 | `docs/经验.md` |
| 16 | 改完必须重跑 `build.ps1` 才进 exe | `docs/经验.md` |
| 17 | 16GB 内存 + 11GB 页面文件下禁止全并行 debug 链接 | `docs/经验.md` |
| 18 | 世界书条目的 depth/role 在角色卡里常放在 `extensions` | `docs/经验.md` |
| 19 | 卡内 CSS 注释会吞掉紧随的声明 | `docs/经验.md` |
| 20 | 压缩 / 备份仓库报「系统找不到指定的路径」= jniLibs 里的 .so 符号链接悬空 | `docs/经验.md` |
| 21 | 压缩工具会「跟随」junction,把外置目录的体积一起装进压缩包 | `docs/经验.md` |
| 22 | `server-rs\target` 下新建的 exe 可能被安全软件拦截执行 | `docs/经验.md` |
| 23 | src-tauri 内嵌 server-rs 时,两份 Cargo.lock 会静默漂移 | `docs/经验.md` |
| 24 | API Key 解密失败曾在一次保存后被静默清空 | `docs/经验.md` |
| 25 | schema.rs 加列漏写 `ensure_*` 迁移只在老用户机器上炸 | `docs/经验.md` |
| 26 | 外置产物目录不能整删:会连带删掉同目录下的 Android 构建目录 | `docs/经验.md` |
| 27 | 构建/门禁报 `failed to remove file ... os error 5`,先查是不是 exe 还在跑 | `docs/经验.md` |
| 28 | 世界书 `depth` 是「插入深度」不是「关键词扫描窗口」,两者混用会让条目永不触发 | `docs/经验.md` |
| 29 | 见到「依赖 rlib 缺失」先降并发,不要改依赖 | `docs/经验.md` |
| 30 | `target\debug\deps\` 里只有 `.rmeta` 没有同名 `.rlib` 的孤立产物 | `docs/经验.md` |
| 31 | 360 安全卫士拦截 cargo 新生成的 build script 可执行文件 | `docs/经验.md` |
| 32 | 测试临时数据目录从不清理,会把 %TEMP% 撑爆 | `docs/经验.md` |
| 33 | MSVC 本地化 linker 进度消息被 `linker_messages` 报为告警(含 cdylib 的 crate) | `docs/经验.md` |
| 34 | 编译效率瓶颈是调试信息体积与单 crate 无边界,不是链接器或 build.rs(dev=`debug 1`/test=`debug 0`,两档结论相反) | `docs/经验.md` |

条目 32 末尾的「本批次后的实测残留」(约 30 个测试临时目录残留、`kedai-tool-test-*` 3 个为
已知有界残留)属**遗留登记**,见 `docs/遗留.md`。

---

## 11. 测试

```bash
cd server-rs && cargo test -j 8
```

- 单元测试(源文件内 `#[test]`/`#[tokio::test]`，**1955 个**，以 `tools/count-tests.mjs` 为准):**VISION-L11 / PERF-3 / CARD-L1 收口批（2026-12-15，单测 1953→1955 即本批 +2：`services::task_core::prompt_consts::tests::capability_note_reports_screenshot_independently_and_with_vision` 四象限锁定规划器能力段如实反映 `screenshot`、`services::task_service::audit_tests::perf3_task_write_paths_yield_worker_under_write_lock_contention` 判别性锁定 `record_trace`/`set_runtime_issues` 在写锁竞争下经 `Self::blocking` 让出 tokio worker）**。**任务原子性与遗留精修批（2026-12-15，单测 1951→1953 即本批 +2：`services::task_service::audit_tests::batch73_create_task_and_created_event_are_atomic` 锁定 `create_task` 与 `created` 首帧同事务落库、`env4_planned_mode_run_commits_status_result_and_approval_atomically` 锁定 `status=planned` 与计划清单及 `approval_required` 单事务提交；同批 `agents::state_machine::tests::test_best_effort_invalid_transition_emits_warn_log` 改经 `transition_best_effort_with` 消除 ENV-5 并行 tracing 缓存竞态）**。**CACHE-TRIM-2 任务侧缓存诊断（2026-12-14，单测 1950→1951 即本批 +1：`migration::ddl_task_cache::tests::ensure_task_llm_calls_cache_columns_adds_and_is_idempotent` 锁定 `task_llm_calls` 补 `prompt_cache_hit_tokens`/`prompt_cache_miss_tokens` 两列及幂等性）**。**运行时精修批（2026-12-13，单测 1948→1950 即本批 +2：`services::task_engine::sink::tests::bounded_reasoning_buf_caps_memory_and_preserves_truncation_boundary` 锁定 ATTFIX-L3 思考缓冲有界上限与截断边界、`tools::agent_tools_agent::tests::subagent_tools_fork_descriptions_for_task_path_and_stay_verbatim_in_chat` 锁定 RTSPLIT-R3-L2 任务侧子 agent 工具描述分叉）**。**RTSPLIT-R2 档二（2026-12-12，单测 1946→1948 即本批 +2：`settings_service::tests::rtsplit_r2_legacy_zero_consumption_task_overlay_keys_are_ignored_and_pruned` 与 `api::settings::patch::tests::rtsplit_r2_task_patch_writes_zero_consumption_fields_flat` 锁定 21 个零消费字段从 `ModeSettings` 剥离并直写扁平、旧配置残留静默剔除及 `max_context_tokens` 覆盖保留）**。**遗留精修批（2026-12-12，单测 1945→1946 即本批 +1：`task_service::trace::tests::scan_trace_clamps_negative_after_without_false_truncated` 锁定 ATTFIX-L4 服务层负 `after` 夹取不误报截断）**。**RTSPLIT-R1 双模式流程作用域（2026-12-12，单测 1938→1945 即本批 +7：`agent_flow_service::tests` 新增 `default_mode_scope_keeps_fingerprint_bytewise_stable` / `validate_flow_rejects_unknown_mode_scope_even_when_disabled` / `builtin_flows_carry_expected_mode_scopes` / `current_task_snapshot_falls_back_from_roleplay_or_errors_when_no_task_flow` / `snapshot_for_and_validate_members_reject_roleplay_only_flows` / `resolve_roleplay_flow_falls_back_from_task_or_errors_when_no_roleplay_flow` / `builtin_task_flow_respects_delete_and_edit_like_packs`）**。**数据完整性四项遗留收口（2026-12-11，单测 1935→1938 即净增 +3：`data_location_service_audit_tests` 新增 DATA-LOC-2 首启空壳允许/未知 schema 与损坏库拒绝/409 保留 WAL 与同根幂等 3 例 + DATA-LOC-3 归档碰撞防覆盖与失败保指针 1 例；`task_service::attachments` 新增 ATTFIX-15 ID 独占命名与物理路径防误删 1 例、替换旧序号测试净 -3；`api::imports` 新增 DATA-LOC-4 长中文 UTF-8 裁剪与固定时钟并发唯一标识 1 例）**。**ATTFIX 提交 1 批（2026-11-04，单测 1714→1720 即本批 +6：`task_service::attachments` 5 例——`reserve_seq_never_hands_out_the_same_name_twice`（ATTFIX-9 序号占位原子性，句柄全持有下 5 次占位必须 5 个不同名）、`list_attachments_rejects_bad_rows_instead_of_skipping`（ATTFIX-10 坏行报错，替换 `flatten` 静默跳过）、`list_attachments_returns_good_rows`（严格化未改坏正常路径）；`task_service::legacy_attachments` 3 例——`attachment_section_is_separated_by_blank_line`（ATTFIX-8 两换行分隔）、`no_attachments_returns_step_goal_verbatim`、`multi_line_step_goal_is_preserved`；其中两例已在缺陷形态下做过变异验证）**。**TMSHOW-4 批（2026-11-04，单测 1713→1714 即本批 +1：`services::task_service::trace::tests::scan_trace_marks_truncated_before_retention_window`——保留窗口按 seq 删最旧、`truncated` 如实标记「起点早于窗口下界」；此前置真分支无机检，三条既有测试只覆盖「窗口内不截断」与「正文超限截断」；同批 `task_event_kind_as_str_matches_serde_wire` 补上漏列的 `TaskEventKind::Trace` 并加 `all` 长度自检）**。**RTSPLIT-R3/R4 批（2026-11-02，单测 1679→1691 即本批 +12：`tools::tool_description` 8 例——角色扮演侧逐字节不变、任务侧无角色扮演词汇、未知工具两模式原样返回、agentgo 契约模板保留、read/memory 的任务语义、revise/censor 去创作词、role 中性化、`with_mode` 只改已知工具；`task_engine::tool_policy` 1 例——`compile` 出口确实换上任务向描述；`services::prompt_kit` 3 例——世界书前缀分叉（旧函数逐字节等于角色扮演前缀、任务侧正文与拼接规则一致、空条目不留残壳））**、**TMSHOW-1 批（2026-11-01，单测 1661→1668 即本批 +7：`services::task_service::trace::tests`——字符安全截断两例、`TaskTraceKind` 的 `as_str`/`from_wire` 互逆、空表空页、seq 排序与 after 过滤、超限截断标记）**、：**DC-3 批（2026-10-31，单测 1660→1661 即本批 +1：`classifications_is_read_from_disk_but_has_no_write_entry`——手写 `permissions.json` 的 `classifications` 仍被 `risk_for` 读到，而未登记工具恒 `Dangerous`，双向钉死「字段没死 / 生产拿不到值」）**、**PC-4 批（2026-10-31，`launcher` 与 `src-tauri` 各 +5 例：`netstat` 解析的本地化状态列 / 英文回归 / 连接态跳过 / UDP+IPv6 / 空与畸形输入；**这两个 crate 不在本表 1660 的口径内**——`count-tests.mjs` 只扫 `server-rs/src` 与 `server-rs/tests`，缺口登记为 `遗留.md` §三 TESTCOV-1，其中 `launcher` 已接入 `check-all.ps1`）**、**T3 批（2026-10-31，单测 1652→1660 即本批 +8：`services::exec::wire` 6 例（请求/回执含 US 的往返、空 cwd 语义、版本不匹配双向拒绝、非法 base64 点名字段、非法 timeout）+ `services::exec::android` 净 +2（新增「输出含 US 不错位」「旧 v1 格式显式拒绝」两例，原 3 例改走 v2 编码器））**、**RESIDUAL 批（2026-10-31，单测 1647→1652 即本批 +5：`execute_fact_surfaces_sql_errors`（事实写 SQL 错误不折叠成 false）、`scan_events_surfaces_query_failure`（读失败不伪装空列表）、`scan_events_rejects_malformed_rows`（坏行不静默跳过）、`check_invariants_reports_unimplemented_kinds`（range/require_if 显式报告未参与判定）、`parse_contract_keeps_unimplemented_invariants`（含未实现不变量的存量卡仍可解析））**、**LOGLV 调级单测合并（2026-10-31，两例合并为一例 `set_level_validates_and_normalizes`，覆盖原两例断言、消除进程级 `CURRENT_LEVEL` 并行竞争；净增 +1）**、**SUBFIX 批（2026-10-31，单测 1645→1646 即本批 +1：`config_tests` 补「settings.json 单独存在」的 DB-7 判据用例；`registry_meta_tests` 名单扩面与 `public_ip` 地址表扩面不增用例数）**、**USERPERSONA-1 用户设定(2026-10-28,单测 1612→1624 即本批 +12:`services::user_persona_service` 10 例(缺失/损坏回退默认、保存往返与原子写、空白归一、上限校验与 load 侧截断、称呼判据仅在启用且非空时生效、`block()` 三态与 untrusted 包裹、service 拒绝超长且不落盘不改内存、set 归一化后落盘)、`messages::build_tests` 2 例(用户角色段在模板之后注入之前、三个用户宏展开;未启用时回退「用户」且不注入))**、**TPROF-1 任务参数默认值(2026-10-27,单测 1591→1592 即本批 +1:`connectors::mock::tests` 1 例——`TOOL_RAW_MIN_BUDGET` 严格落在任务首轮 32768 与翻倍 65536 之间,防止改默认值静默破坏四个截断自愈用例)**、**团队预算设置项(2026-10-26,单测 1588→1591 即本批 +3:`api::settings::patch::tests` 1 例(600..=1200 接受、>1200 归一为 0/不限)、`settings_service::tests` 1 例(默认值 = 可调上限)、`settings_service::secret::tests` 1 例(旧值 300→600、3600→0、900 原样);另在非法值表增 599 一例)**、**C-2F-4 任务详情结构体(2026-10-26,单测 1587→1588 即本批 +1:`api::tasks::detail` 1 例——全局累计响应线格式冻结)**、**SKY-10 单文件 ESM 边界(2026-10-26,单测 1576→1587 即本批 +11:`task_engine::esm_boundary` 10 例(经典 script 的 import/export、importmap 本地目标、未映射裸说明符、本地绝对路径四类命中;远程 importmap/前缀映射/`data:`/注释不误伤;非法 importmap;`has_top_level_esm` 形态)、`agent_tools_fs_inline` 1 例(全 ESM 预置返回 `skipped_esm` 且失败原因指向经典脚本))**、**SKY-9-L1 运行期问题持久化(2026-10-25,单测 1573→1576 即本批 +3:task_service::runtime_issues 三例——写读清空往返、空项丢弃与上限、缺失任务与脏 JSON 容错)**、**C-2D team/custom 目录化与去重(2026-10-25,单测 1570→1573 即本批 +3:`task_engine::executor::tests` 三例——`terminal_status` partial 保留原因 / partial 允许无原因 / done 强制清空原因;team 39 个既有单测随代码搬到 `team/tests.rs`,数量不变、无新增)**、**SKY-9 运行期闸门与命名接线(2026-10-25,单测 1544→1570 即本批 +26:runtime_check 16〔含 1 条 #[ignore] 真实浏览器用例:注入/解码/判定/路径脱敏/健康与坏入口〕/ wiring 8〔requireGlobal 未导出与 MC_ 前缀近似名、注释与比较不误判、HTML 内联脚本扫描、单文件落盘前检查〕/ delivery 2〔卫生清单、单文件入口回退〕)**、**C-2C 工具循环守卫管线(2026-10-25,单测 1533→1544 即本批 +11:`agents::engine::tool_loop::guard` 10 例(7 类停止条件各一 + 优先级/健康负样例/flag 分类/同轮提醒+stop)、`agents::engine::executor::tests` 1 例(`ExecutorResult::stopped` 由 kind 派生 budget_stopped 且仅 4 个空转守卫透出 guard_stopped);`split_parallel_groups` 4 例与取消闸门 4 例随代码移动到 `tool_loop::round`,数量不变、无新增)**、**SKY-8 总装确定性与步骤终态(2026-10-24,单测 1513→1533 即本批 +20:delivery 2 / team step_outcome 6 / agent_tools_fs_inline 9 / wiring 1 / prompt 1 / tool_sets 1)**、**C-2B 设置域化(2026-10-25,单测 1507→1513 即本批 +6:`api::settings::patch::tests` 六例——roleplay 扁平写入 / task 覆盖层且不污染扁平 / 17 个非法字段点名字段(含 C-2B 收口的 6 个静默字段) / 空 patch 零改写 / 连接 `clear_api_key` 名单 / 任务默认连接须存在且启用)**、**SKY-7 守卫边界与预算份额(2026-10-24,单测 1503→1507 即本批 +4:全在 `task_engine::team::tests`——集成主必须是依赖 DAG 汇点(链式/两主/并行/环/越界)、`fair_share` 按步数比例且不超池、`post_exec_reserve` 阈值与 10..=180s 上限、`main_pool_deadline` 预留审计窗口)**、**SKY-1 确定性交付检查(2026-10-24,单测 1488→1503 即本批 +15:`task_engine::wiring` 12 例(单文件目标识别与否定语境 / 多声明与 export * 导出 / 注释伪导入忽略 / 命名导入未导出 / 缺失模块与本地资源 / 健康接线不误伤 / HTML 内联导入核对 / 单文件外链 / CDN 与 data URL 放行 / default 导入缺失 / CommonJS 形态跳过)、`task_engine::delivery` 2 例(静态接线进入内容体检 / 单文件策略只对单文件目标生效)、`task_core::prompt_consts` 1 例(单文件装配与规划约束钉子))**、**SKY-6 第 2/3 项(2026-10-24,单测 1482→1488 即本批 +6:`task_engine::delivery` 4 例(内容体检命中 `@@`/空文件/仅空白且健康文件不误报;内容问题单独降级;截断步骤强制 partial 且原因不重复;文件缺失+内容问题+截断三类原因合并)、`task_engine::team::tests` 1 例(partial 步骤进审计产出与原因清单)、`task_core::assemble` 1 例(partial 步骤纳入兜底成果并列入未完成清单))**、**SKY-6 第 4 项(2026-10-23 晚,单测 1477→1482 即本批 +5:`utils::loop_guard` 4 例(纯读整窗 7 次不熔断 / 第 8 次熔断、4/8/2 交替不误伤、整窗 2 种输出仍熔断、非纯读工具第 4 次不变)、`task_engine::team_audit::tests` 1 例(审计语义熔断落 `min_calls=0` 关闭位,`None` 不是关闭))**、**SKY 批(2026-10-23,单测 1472→1477 即本批 +5:`services::token_service` 1 例(`reasoning_content` 计入消息 token 估算,单条/数组口径一致)、`task_engine::team::tests` 3 例(工作区声明文件实况清单按全类型枚举 + 缺失标注 + 进审计输入且在自述之前;`extract_exports` 覆盖 ESM 与经典脚本形态;依赖摘要附引擎实测导出名)、`task_core::prompt_consts` 1 例(总装接线纪律钉子:fs_read 确认真实签名 / 禁止自适应参数掩盖 / 入口自检 / 返回值非空项报告))**、**守卫误伤修复(2026-10-23,单测 1468→1472 即本批 +4:`loop_guard` 3 例(不同参数 fs_edit 不熔断 / 同参数同输出熔断 / bash 恒定输出熔断)、`task_engine::team::tests` 1 例(after 名称/数字字符串混用解析))**、**TMR3-L1~L4 收口(2026-10-23,单测 1462→1468 即本批 +6:`agents::engine::executor::usage_live_tests` 3 例(超时 drop future 外部累加器保留 / Usage 分块双写 / 失败补记字段齐全)、`task_service::events::tests` 1 例(`delta_reset` 丢弃缓冲并携带调用归属)、`task_engine::team::tests` 2 例(否定语境与自身声明不计依赖边))**。**TMR3 残余收口(2026-10-22,单测 1456→1462 即本批 +6:`tools::shell_write_targets` 5 例(重定向与引号/heredoc 正文不是命令/常见写命令与参数位置/不可靠目标跳过/Windows 副本 flag)、`agents::engine::executor::no_progress_tests` 1 例(台账增量命中声明文件才算进展))**、**任务编排可靠性补强 TMR3(2026-10-22,单测 1445→1456 即本批 +11:`executor::transport_retry_tests` 5 例(可重试三类一次重试/聊天路径不重试/不可重试四类/已取消/截断错误不走传输重试)、`task_engine::team::tests` 4 例(1-based after 过滤后重映射、Kahn 分波与无依赖单波、成环降级并行、文件路径推断与成环跳过)、`task_engine::tests` 2 例(`team_deadline` 0 = 关与取更早并标记绑定))**、**P0 任务编排修复(2026-10-22,单测 1443→1445 即本批 +2,全在 `agents::engine::executor::no_progress_tests`:声明文件写入算进展(含 `./` 与 Windows 分隔符)/ 临时文件·bash·越界路径·空声明不算进展)**、**任务模式轮次与产物 TMR 批(2026-10-19,单测 1413→1424 即本批 +11:`prompt_consts` 写盘优先段/审计核对指引/只读提醒钉子 4 例、`tool_sets` 只读探测与写类判据 1 例 + 常量锁扩列、`loop_guard` 短数字指纹 1 例、`agent_tools_agent` 子 agent 轮次纯函数 1 例、`task_engine::delivery` 文件交付门槛 5 例(降级/有产物/不适用/Partial 保留原因/非 Complete 不碰))**、**任务模式轮次限制取消(2026-10-19,单测 1410→1413 即本批 +3,全在 `agents::engine::executor::round_limit_tests`:None=聊天默认 32 / Some(0)=任务模式不限 / 显式正数保留)**、**世界书并发批 WBCONC 提交 2(2026-10-18,单测 1407→1410 即本批 +3,全在 `parsing::world_book::tests`:显式 removed 才删除 / 未列出条目保留(对象与数组两种形态)/ added 与窗口期条目撞号时重分配且两者存活)**、**世界书并发批 WBCONC 提交 1(2026-10-15,单测 1404→1407 即本批 +3,全在 `services::world_book_service::tests`:并发 create 80 次全部存活且 uid 唯一、`save_data_raw` 对已删除的书返回 None、缓存代际计数拒绝写交错期间的旧快照)**、**回退快照硬化批(2026-10-17,单测 1400→1404 即本批 +4,全在 `services::undo_service::tests`:memory_write 快照绑定工具回传 id(窗口期他人插入时不再按 max(id) 绑错)、去重命中 created=false 不产快照、气泡/记忆删除失败上抛且保留快照(旧实现吞错后清快照))**、**代码审查修复批 E(2026-10-17,单测 1392→1400 即本批 +8,全在 `api::resource::tests`:有界读取 8 例——经原始 TCP 上游注入传输层〔不为测试放开生产 SSRF〕:低于上限完整读取 / 恰好上限通过(边界含等号) / 无 Content-Length 按实计数且挂住连接下超限即时中止(等 EOF 会超时失败) / 声明超限零读取预拒(体一个字节都不发) / chunked 恰好与超限(不写终止块) / 截断响应报错(非静默短读) / 慢响应客户端超时上抛(超时仍生效))**、**代码审查修复批 C/D 二轮复审闭合(2026-10-17,单测 1389→1392 即本批 +3,全在 `services::undo_service::tests`:会话锁争用拒绝恢复(与生成侧同一把锁,持锁=busy、释放后同快照可恢复)、锁表机会性回收(空闲条目超阈值被清、被持有的锁不误清、回收后同 id 再取即新建)、污染气泡 `before` 预检拒绝(缺 extra / 缺 role / `before.id` 与外层不一致,三类都零改动))**、**代码审查修复批 C/D(2026-10-16,单测 1386→1389 即本批 +3:`tools::command_risk` Windows 删除族 1 例(del/erase/rd 的表驱动——基础/大小写/绝对路径/串联取最高危;修复前实测落 Sensitive)、`migration` 2 例(undo_snapshots 补 seq/call_id/run_id 且 seq 按 rowid 回填与索引幂等 / tool_calls 补 snapshot_id 幂等))**、**代码审查修复批 B(2026-10-15,单测 1381→1386 即本批 +5,全在 `services::exec::desktop`:stdout 约 1 MiB 正常完成且保留量有界、stderr 约 1 MiB 正常完成、双通道各约 1 MiB 两者都被消费、大输出下 1s 超时在预算内返回、Unix 子孙持写端时有界收尾(宽限 1s + 保留已读输出)——修复前前三条实测「阻塞到超时(20000 ms)已终止」)**、**世界书契约缓存写钩子修复批(2026-10-14,单测 1378→1381 即本批 +3:`services::world_book_service` 写钩子 1 例(5 条写路径各触发一次;只读/失败写/内嵌卡书写入不触发)、`tools::worldbook` 工具路径触发 1 例(worldbook_update 的 updated/created 两条写路径都必须触发契约失效——修复前不走 API 就漏)、`api::contracts` 接线级 1 例(服务层直写后 registry 缓存必须失效;摘掉 app_state 接线即红,验证过抓漏能力)),**WB-D/WB-E/L32 批 2(2026-10-11,单测 1373→1378 即本批 +5:`parsing::world_book` 视图 roundtrip 1 例、`messages::build_tests` 常驻说明头 2 例、`settings_service` 默认词与逐字迁移 2 例)。**前一批 **WB-A/WB-C 批(2026-10-11,单测 1365→1373 即本批 +8):`agents/engine/worldbook` 5 例(跨度内 assistant 文本命中 / 窗口仍按 user 消息数滚动 / `scan_depth=0` 全扫 / 无 user 消息不命中 / system 不入池)、`services/prompt_kit` 1 例(scoped 原语的跨度锚点+撑满即自起点+概率闸顺序+空池不变式)、`messages/build_tests` 3 例(说明头在包裹之外·条目同在单个 world_book 块内·assistant 侧不套头 / 状态块落在块外且排在条目之后 / 仅状态块时不出现说明头)——原锁定旧语义的 `assistant_text_does_not_trigger` 翻转为 `assistant_text_in_window_triggers`,既有窗口断言 `depth_limits_scan_window` 与 `extensions_depth_limits_scan_window` 未改动即通过;IMPHUB 批(2026-10-10,单测 1346→1365 即本批 +19,其余为同批配套用例):`services/regex_service` 5 例(全局正则库整体读写 / 宽进跳过计数 / 启用态先认 `enabled` 再认 `disabled` / 归一形状 / 空库)、`utils/folder_path` 3 例(按 `/` 切段规整 / 非法字符 / 禁环)、`parsing/regex_script` 本机形态「读—归一—写回」不复活停用条目、`AgentFlowConfig.folder` 空值省略序列化与 `flow_fingerprint` 逐字节不变、`api/import_export` 侧 bundle 信封与段序与模式裁剪(端点级段序另见下方集成行)**、**默认提示词冲突修复批(2026-10-09,单测 1340→1346 即本批 +6):运行时提示词「工具使用原则」段条件省略 3 例(逐字节包含判据 / 无工具模式整段省略且其余段落逐字保留 / 逐字判据的诚实边界——用户改过一字即原样保留)、变量状态块兜底 3 例(`build_tests`:模板漏 `{{world_info}}` 时补回 system 尾部且世界书条目按契约仍不注入 / 占位符路径不多补一次 / `user_tail` 位置不受兜底影响)(文学反思增强段对齐为改既有断言,不新增用例)**、**RPFLOW 批(2026-10-09,单测 1327→1340 即本批 +13):反思判定解析容错 1 例(「**PASS**」「判定:FAIL」「结论:不通过」等变体不再回退机械规则)、旧版反思提示词 v1 迁移 1 例(逐字等于旧版默认才重物化,自定义不动)、词条同步两档开关默认值与落盘往返 1 例、`worldbook_update` 工具 8 例(绿灯命中追加/替换、蓝灯不改写+同书新建绿灯、未命中在首选书新建、两档作用域差异含卡内嵌、全关 skipped、无可写目标 skipped、参数与寻址错误形状)、反思工具 `text` 参数覆写为当前正文 1 例、草稿步推理耗尽提额判定 `draft_heal_budget` 1 例(空正文+已消耗 token 才提额、达封顶返回 None;真实模型实测抓出:推理模型在 512 预算下草稿静默为空)**、**预设适配批(PAD,2026-10-08):楼层装配 `build_messages_skips_empty_system_floor` 1 例(空/纯注释 system 楼层不得改变系统提示词,对照法)**、任务模式空回与生成配置(TM-EMPTY-1 / TM-GEN-1 / TM-SET-1~3,2026-10-01:`settings_service` 任务向缺省生成参数与模式层治理——`None` 取任务缺省(温度 0.3 / Top-P 1.0 / 输出上限 max(扁平,8192) 只抬不压)/ `Some` 逐字优先 / roleplay 读扁平权威值 1 例;任务模式默认连接软回退与覆盖层优先级 1 例;退役两开关残留键静默忽略 1 例;`prompt_consts` 收尾提醒两条钉子 1 例——`EXECUTOR_FINAL_NUDGE` 含「不要再调用工具」、`PLANNER_FINAL_NUDGE` 含停用工具指令与「计划 JSON」;`agent_flow_service` 内置画布示范流程 2 例——常量自检(真实工具集过 `validate_flow` / 五节点坐标齐备 / 拓扑序 / `output_index`=显式 `is_output` / strict 终稿 / reflect 约束 / 内部规划节点)与并入生命周期(删过不复活 / 改过不覆盖))、侦察鲁棒增强(TM-SCOUT-1,2026-10-01:`workspace_profile` 快照 6 例——排序清单与目录尾斜杠且隐藏/忽略集不进与两次调用逐字节相同(幂等)、条目上限 120 截断留痕且超限条目确不在、字符上限 2400 先于条目数触顶且清单段长度有界、空目录与只有隐藏项与根不可读三形态显式留痕、入口文档 600 截段与白名单外与不存在与非文本跳过与白名单序、项目类型行含 probe 子目录截断留痕;`prompt_consts` 侦察指引与提示词加固 2 例——指引四要素齐备(工具名/工作区根/「不违反 JSON 契约」澄清/建议首动作)、PLANNER_PROMPT「应先用…不要凭空编造」且旧措辞不残留)、编码包收口三件(2026-10-01:`agent_tools_fs_patch` 8 例——多文件增改删移一次补丁全落盘且五笔台账 / 任一问题整条拒绝且零落盘零台账(含新增文件也不得出现)/ 先读后写 / 越界 + 二进制 + 不唯一三负例 / CRLF 保持与新增 LF / 解析行级报错(未知操作行/空行/Move 位置/End 后内容)/ 上限(操作数超限与空补丁)/ 值制锚点取值(≤3 路径去重);`tool_policy` 编码包闸门 1 例——关包三档全不可见且 `allowed` 同源剔除 + 开包按名例外 + `fs_patch2` 形近名不外溢;`messages::trim` 值制锚点 2 例——摘要句(`files=…`,不是「*** Begin Patch」)与参数回收占位两处消费;`kedai-agent` headless 参数解析 7 例——缺省值/缺项点名/未知参数/缺取值/超时解析/帮助优先)、接口方言批次(2026-10-01:端点后缀剥离 `strip_endpoint_suffix_covers_full_endpoint_paste` 与 sanitize 推断幂等 `sanitize_infers_api_style_and_is_idempotent` 2 例;连接器 `tests_dialects.rs` 三方言请求映射/端点路径/鉴权头/流式夹具 10 例,形态取自百炼 workspace 真实流;`ConnectorPool` 方言入指纹 1 例)、视觉能力包 D1(2026-10-02:`ConnectorPool` 能力位(vision/大图拆分)入指纹与仅声明三项不入指纹 1 例;`secret.rs` 旧 JSON 连接条目缺 5 能力位键 → 默认 false 1 例)、视觉能力包 D2(2026-10-02:`utils::image_sniff` 白名单四种 + BMP + 垃圾/空序列 2 例;`services::image_service` data URL 解码(白名单/魔数/单张上限/错误文案可操作)与 save+resolve 往返(文件名白名单)与 `resolve_recent` 只留最近 4 张 4 例;`compaction::project_history` 图像列与 tuples 逐条对齐(含压缩过滤)1 例;`build_tests` 图像按历史下标挂载且 system 不携带 1 例;连接器 `tests_dialects` 三方言图像映射(chat `image_url` / responses `input_image` / anthropic 裸 base64 剥前缀;能力位关闭逐字节不变;纯图消息)3 例)、视觉能力包 D3(2026-10-02:`image` crate 引入;`image_service::split_plan` 网格数学 1 例(1300 直通 / 2600×1300→2 / 2000²→4 / 3840×2160→6 / 8192² 先缩到 ≤12 块);`split_large_image` 总览+行列标注端到端 1 例;派生块磁盘缓存命中复用(篡改块文件后二次拆分读缓存)1 例;小图/坏图/无 data_url 原样不拆且不落缓存 1 例;连接器标注序列化 2 例(chat text part / anthropic text 块,紧贴图像之前))、视觉能力包 D4(2026-10-02:`vision_tools` 4 例——view_image 成功返回约定形状且引用可解析回 data URL / 越界牢笼拒绝 / 坏图可操作报错;未绑定 workspace 三件统报错;zoom_image 裁剪+放大+越界钳制注明+导出长边 ≤2048;image_diff 相同图 0% 差异、改一块差异>0 且差异图随附、缺参报错;`tool_policy` 视觉闸门 1 例(未开视觉位整族剔除且 defs/allowed 同源、开位下发、精确名匹配不误伤对照项);`tool_sets` 视觉族并入工作区族判据 1 例;`image_service::parse_tool_output` 约定式 `{text,images}` 解析/非约定回退/引用失败跳过 1 例)、视觉能力包 D5(2026-10-02:截图工具参数校验 1 例(全屏/显示器/区域默认与互斥、负值拒绝、空白标题缺省)、窗口匹配 1 例(精确优先于子串、忽略大小写、多候选列出、零命中)、BGRA→RGBA 与单色检测 1 例、开关默认关时执行侧兜底拒绝 1 例、`tool_policy` 截图闸门 1 例(关位剔除/开位下发/对照项 screenshot2 不受影响/不属工作区族)、`tool_sets::filter_screenshot` 精确名过滤 1 例;真机 `--ignored` 用例 1 条(主显示器实截留证,默认不跑))、命令执行可中止与进程树清理(2026-09-30 批次 1 HARNESS3-1:`await_or_cancel` 四态 4 例 + Job Object 两出口 2 例,后两条做过负向验证)、任务闸门默认值与命令上限的耦合(批次 2 HARNESS3-4:看守下限派生 1 例 + 两个默认值容得下「满时长命令 + 一次模型调用」1 例 + 空闲判据 1 例 + 输出保头保尾 3 例)、压缩与工具历史保留编码工作状态(批次 3 HARNESS3-3:写类/命令类锚点 3 例 + 回收力度与幂等 1 例 + 摘要指令条件式 1 例)、任务文件变更台账(批次 4 PRODCAP-4:`task_id_of` 收敛根 id / 哈希稳定 / diff 大小文件与超预算 3 例;**批次 4b PRODCAP-4 bash 侧检出:`tools::workspace_scan` 的差集分类/前扫描不完整不做差集/后扫描截断不判删除/超上限不逐行记/驻留预算打满只丢正文/忽略集与三档预算/记账行数上限 8 例**;**批次 A2 CODE-2:`git_hunk` 计数语义/起点前移/两类不进正文 3 例**;端点与端到端侧另见 `tests/task_file_changes.rs` 19 例（批次 A2 增 5 例:整任务回滚三项恢复/部分跳过逐项报告/再调可逆/空台账空报告/git apply 校验）、`tests/schema_migration_meta.rs` 的「合并预补两侧各建一次」1 例)、状态机迁移、planner(fast/deep/算式识别)、reflector(3 规则)、calculator(白名单解析)、censor(禁词同义替换)、token 编码映射与估算、工具注册表、世界书转换、世界书注入(`scan_depth` 扫描窗口:`scan_window_len` 优先/兜底/0/封顶、`scan_depth` 三来源解析、显式 scanDepth 覆盖 depth 兜底)、提示词注入(含禁词库)、mvu 变量系统(含 JSONPatch 转义/reason/delta 容错)、EJS 渲染器(含读取 API、escape-ejs 与**循环预算/解析深度守卫 5 例**)、角色卡解析、正则脚本、@INJECT 解析/应用、GENERATE 注入、运行时提示词内置默认回退、角色扮演默认提示词内置(from_config + load 空值回填)、结构化错误码(api/errors.rs)、任务编排工具契约(agentgo 逐项校验/子任务截断判失败/read subtask 多键命中/todo 跨 agent 可见/agentend interrupted)、任务工具策略(deny_dangerous 的 bash 例外不外溢:含 `bash2`/`mcp_x_bash` 精确匹配护栏)、**工作区机制(编码通道批次:路径闸门 `safe_workspace_path` 的符号链接/junction/UNC/盘符/`..` 越界/空路径/NUL/DATA_DIR 双向包含 10 例;`fs_*` 工具族的行号分页、先读后写、唯一性替换三态、glob/grep 排除表与稳定排序 7 例;工作区工具策略闸门「三档位未绑定即整族不下发 / 绑定时写类按名例外且 `defs` 与 `allowed` 同源」2 例;`bash` 的 `resolve_cwd` jail 分支 1 例;`ExecScope` 先读后写与标志 2 例;`CreateTaskBody.workspace` 校验 1 例;任务模式 D1 批:审计 `risk_flag` 分类器与往返落库 2 例、侦察白名单两档 `scout_tools` 1 例、规划器能力段两套文案 1 例;**任务模式提交 2 批:部分成果拼装器 `assemble_from_plan` 去空产出/保序与失败步清单/无成果返回 None/名称折叠假标题防回归/`fallback_terminal` 两分支 5 例;重启孤儿兜底补写成果 1 例(扩既有用例)**)**、任务白名单不豁免命令级高危硬门(custom_authorized + rm -rf/sudo 必须拒绝)、generate-raw 结构化预算下限与截断自愈(含显式值钳制)、**generate-raw 世界书窗口不认条目 depth(回归护栏)+ 吸血鬼卡真实形状格式条目必注入**、**密钥保留策略(批次 2:解密失败不覆盖磁盘密文 3 例)**、**pending_runs RAII 守卫(drop 与 panic 路径)**、**db writer 锁中毒回滚(未完成事务 ROLLBACK)**、**世界书概率门控不变式(常驻条目不参与概率 / 触发条目参与,2 例)**、**system 前缀不被概率扰动(构建侧锁定)**、**截断自愈预算四路合一(utils::retry 纯函数 8 例:翻倍/精确命中封顶/已封顶返回 None/饱和不溢出/零边界/带下限抬升小预算/仅 length 且轮次内触发/单轮限制;task_service 封顶回退 1 例见 [抽象收敛与残余修复-变更说明.md](docs/功能-变更史.md))**、**用量落库事务化(global_usage 写入失败回滚 1 例、会话与全局同进同退 1 例)**、**消息删除的 message 作用域变量清理(单条/截断/清空 3 例)**、mvu 变量系统(含 JSONPatch 转义/reason/delta 容错)、EJS 渲染器(含读取 API、escape-ejs 与**循环预算/解析深度守卫 5 例**)、角色卡解析、正则脚本、@INJECT 解析/应用、GENERATE 注入、运行时提示词内置默认回退、角色扮演默认提示词内置(from_config + load 空值回填)、结构化错误码(api/errors.rs)、任务编排工具契约(agentgo 逐项校验/子任务截断判失败/read subtask 多键命中/todo 跨 agent 可见/agentend interrupted)、任务工具策略(deny_dangerous 的 bash 例外不外溢:含 `bash2`/`mcp_x_bash` 精确匹配护栏)、任务白名单不豁免命令级高危硬门(custom_authorized + rm -rf/sudo 必须拒绝)、generate-raw 结构化预算下限与截断自愈(含显式值钳制)、**密钥保留策略(批次 2:解密失败不覆盖磁盘密文 3 例)**、**pending_runs RAII 守卫(drop 与 panic 路径)**、**db writer 锁中毒回滚(未完成事务 ROLLBACK)**、**世界书概率门控不变式(常驻条目不参与概率 / 触发条目参与,2 例)**、**system 前缀不被概率扰动(构建侧锁定)**、**截断自愈预算四路合一(utils::retry 纯函数 8 例:翻倍/精确命中封顶/已封顶返回 None/饱和不溢出/零边界/带下限抬升小预算/仅 length 且轮次内触发/单轮限制;task_service 封顶回退 1 例见 [抽象收敛与残余修复-变更说明.md](docs/功能-变更史.md))**、**用量落库事务化(global_usage 写入失败回滚 1 例、会话与全局同进同退 1 例)**、**消息删除的 message 作用域变量清理(单条/截断/清空 3 例)**、**工作区画像(CODE-4,2026-09-30):`workspace_profile` 探测 8 例(空目录零命中 / 根命中 depth=0 / 本仓形态根+子目录并存且按表序 / 忽略集与隐藏目录不下降 / 子目录超上限截断留痕且被截目录确未扫 / `*.csproj` 扩展名匹配回真实文件名 / 同类多标记首命中者胜 / 零命令执行源码钉子 / 链接分支先于目录分支的判型顺序钉子(Windows junction 同时带目录属性))**、**能力包流程并入(CODE-5,2026-09-30;FLOW-DEMO-1 起并入缝同载内置示范流程):`agent_flow_service/tests.rs` 8 例(关包内置集 = 协调 + 示范两条且库文件账目只记示范 id、不含包 id / 开包 2+2 且既有条目序列化形态逐字不变与 `current_flow_id` 不变 / 已有库文件升级路径注入并落盘 / 同步幂等 + 删过不复活 + 关包不回收 / 用户改过不被覆盖 / 三条常量过 `validate_flow` 且工具面分工:审查只读、实现含 bash、示范只读三件 / 示范并入生命周期:删过不复活、改过不覆盖)、**视觉能力包修复批次(2026-10-02:方言工具图像落位 5 例——chat 工具消息恒纯文本+图像在本轮工具组末尾收一条 user(并行组不插其它角色)、responses 图像随后以 user 输入项承载、anthropic 图像内嵌 tool_result 块数组、连发 user 上一条为纯文本时升级合并;图像工具判据与纪律追加 4 例——`has_image_tools` 含截图且精确名负例对照(screenshot2/view_image2)、`VISION_TOOLS` 与注册常量一致性锁、`append_vision_discipline_if_needed` 只对图像工具追加且无图像工具时 system 逐字节不变、`tool_sets` 聊天面(经 exclude_workspace)语义锁;解码尺寸上限 3 例——超尺寸头部在分配像素前即拒/附件入口拒绝/`split_plan` 块数 ≤12 保证域;截图区域钳制 1 例——屏内不变/部分越界钳制并标注/完全屏外 None/负原点屏兼容/极端坐标不 panic)**、**移动端视觉能力包 A3(2026-10-02:`screen_capture_android` status 解析 2 例——合法形状(enabled/disabled)与空串·缺分隔符·未知前缀一律按未启用(裸 `enabled` 不算启用,宁严勿宽);PNG 魔数与 IHDR 头部尺寸 1 例(截断/零尺寸拒);非安卓桩恒不可用 1 例;`screenshot::platform_capture_available` 宿主恒真 1 例)**、**文学能力包骨架(LIT-1,2026-10-05:`literary_bundle_switch_skeleton` 1 例——`task_literary_bundle_enabled` 覆盖层 serde 三态 / 旧 `settings.json` 缺两键零迁移读为 false / 骨架期开关全开**无消费点**(任务缺省词不因此改变,消费随 LIT-2)/ 角色扮演侧 `for_mode(Roleplay)` 逐字段等于扁平、不受任务开关影响)**、**文学包缺省词文本与优先级(LIT-2,2026-10-05:`literary_default_prompts_text_constraints_and_priority` 1 例——文学增强版 = 现行缺省词逐字节前缀 + 增强段且四占位符齐全 / 任务向变体含「任务执行智能体」且不含 `{{char}}` / 优先级 coding > literary > general / 用户自定义逐字优先 / load 空值回填经唯一判据入口(开关开物化文学版、关则现行版对照);`fallback_template_appends_literary_enhancement` 1 例(build.rs)——兜底模板传入增强段才追加、不传逐字节不变、自定义提示词路径不受该参数影响;**LIT-3 注入段 2 例(2026-10-05):`literary_tail_and_note_land_at_positions`(位置 4 段在 system 末尾且计入 `protected_tail`、位置 0 AN 段顺序 激发<反思建议<AN<预设尾部且经 untrusted 包裹、不新增消息、assistant 侧尾部角色对称落 assistant 消息)/ `literary_tail_survives_extreme_trim_while_note_can_be_cut`(极端裁剪后位置 4 段保留、位置 0 AN 段随消息被切——诚实边界的机器可见断言))**、**任务事件持久化(PRODCAP-1 提交 1,2026-10-05:`task_event_kind_as_str_matches_serde_wire` 1 例(枚举 `as_str` 与 serde 线格式逐变体一致,含新变体 `file_changed`)/ `persist_event_allocates_seq_and_prunes_window` 1 例(seq 任务内单调 1/2/3 且字段逐字入库、跨任务 seq 独立、2001 条后窗口恰剩 2000 且最旧 seq=2))、**事件补拉与回放(PRODCAP-1 提交 2,2026-10-05:`scan_events_filters_orders_and_marks_truncation` 1 例(after 过滤与 seq 升序、limit 截断、after 超最新 seq 回空且不标截断、起点早于保留窗口标 `truncated` 且首条=窗口最旧、恰在窗口边缘不标);`task_event_kind_as_str_matches_serde_wire` 增 `from_wire` 全变体互逆与未知分类回 `None` 断言)**、**任务执行体与草稿(PRODCAP-2/3/5,2026-10-06:`task_engine` 总预算纯函数 `effective_step_budget` 两例(min/None 与截止期取小、已过饱和 0)与 `deadline_exhausted` 一例(关/未到/已过);`task_service::db` 孤儿恢复收编未完成子任务 + 二次调用幂等 + done/已 finished 行逐字不变一例;`task_service::scratch` 递归清单与截断标记、只删「过期且非活跃」目录(含幂等复跑)、任务 id 防御与不创建目录三例)**、**CU-1 安全前提(2026-10-07,共 12 例):`command_risk` 2 例(Android 五命令 input/screencap/uiautomator/dumpsys/ime 判 ScreenInput 且绝对路径/`ime` 变体不漏;多段串联屏幕/输入类胜出——`ls && screencap` / `echo start; input tap` / `dumpsys window | grep`)+ `tool_policy` 词汇 1 例扩(ScreenInput 入 `requires_explicit_confirm` 与序在最右)+ `permissions` 1 例(屏幕/输入类四档全拒:Strict/Loose/Bypass/custom_authorized=true 与工具级显式授权,理由含「屏幕/输入」标签与「代替用户操作真实设备」后果说明);`services::computer_use` 5 例(急停默认未置位与置位/恢复往返;`task:` 前缀来源推断同 bash 审计口径;审计写入→倒序查询→清空往返;sha256 稳定且内容敏感;保留上限常量为正)+ `tools::stop_control` 1 例(急停工具按 Safe 恒可调、置位幂等)+ `screenshot` 3 例(急停置位→CONTROL_STOPPED 且审计恰一条 denied/refused 不落图像痕迹、恢复后同一调用不再走急停分支;开关关→审计记 CAPTURE_DISABLED/refused 且任务虚拟会话落 task_id、失败行用参数级 target 提示;`target_hint` 四形态优先序)**、**插件与 MCP 治理(PLGM,2026-10-07,共 18 例):插件全量同步(sync 差集注销 / 批内重名先到者 / 同名覆盖自己 / 内置防劫持 1 例)与求值器 v2(多级链与下标 / 语句序列 / 混合拼接 / 缺失一级短路与嵌套显式报错 / 校验器语料双向交叉 / parse_file 加载期校验共 6 例)+ `ToolRegistry::names_by_origin` 1 例;MCP 客户端 5 例(分页游标跟随 / 协商存档与降级容忍 / 通知回调派发 / EOF 退出回调且 close 不触发 / 结构化与占位提取)+ 管理器 5 例(stop 注销与停止态不被死亡回调翻改 / 死亡注销 L16① / list_changed diff 单飞尾随 / 服务器名冲突预检 / **注册表注入与总开关解耦回归——真实模型实测抓出,`120c02c`**)**
- API 集成测试(`tests/` 96 个文件,**554 个**,以 `tools/count-tests.mjs` 为准,mock 连接器 + 临时数据目录):**VISION-L11 / PERF-3 / CARD-L1 收口批（2026-12-15，集成 553→554 即本批 +1：`tests/api_misc_assets.rs::prompt_preview_surfaces_generate_render_inject_and_inject_prompt_without_side_effects` 锁定 `prompt-preview` 展示 `[GENERATE:BEFORE]`、`[RENDER:AFTER]`、`@INJECT` 与常驻 EJS `injectPrompt` 且不泄露聊天正文、不写回 `session_assistant_vars`、不串入 `mode=task`）**。**任务原子性与遗留精修批（2026-12-15，集成 551→553 即本批 +2：`tests/task_child_context.rs::plan_planner_tools_use_selected_connection_vision_capability` 双向锁定 TQUAL-20 规划器能力段跟随任务实际连接视觉位、`tests/tasks_modes_plan.rs::env4_plan_planned_status_and_result_commit_before_approval_event` 锁定 ENV-4 计划态状态/清单先于 `approval_required` 落库；同批 `settings_connector::mock_auto_switches_to_openai_on_save` 补 Windows 共享读退避消除 ENV-1）**。**CACHE-TRIM-2 任务侧缓存诊断（2026-12-14，集成 550→551 即本批 +1：`tests/api_memory_diagnostics.rs::diagnostics_cache_task_scope_reads_task_llm_calls` 端到端验证 `GET /api/diagnostics/cache?scope=task` 与 `task_id` 过滤聚合、任务侧水位基线及聊天默认作用域隔离）**。**RTSPLIT-R2 档二（2026-12-12，集成 549→550 即本批 +1：`tests/settings_connector.rs` 新增 `rtsplit_r2_task_put_writes_flat_for_non_task_fields_and_preserves_max_context_overlay` 端到端验证 `?mode=task` 直写扁平与 `max_context_tokens` 覆盖隔离）**。**遗留精修批（2026-12-12，集成 548→549 即本批 +1：`tests/task_trace.rs` 新增 `trace_negative_after_returns_400` 锁定 ATTFIX-L4 负 `after` 返回 400 VALIDATION）**。**RTSPLIT-R1 双模式流程作用域（2026-12-12，集成 547→548 即本批 +1：新增独立文件 `tests/rtsplit_mode_scope.rs` 覆盖全新安装未绑定 custom 任务自动走 `builtin-task-general`、API 直建/改绑/对比名单传纯 roleplay 流程 400、旧格式无 `mode_scope` 兼容与非法值 400、聊天 `/api/agent/plan` 与 `/api/chat/send` 遇到纯 task 流程回退与 400）**。**数据完整性四项遗留收口（2026-12-11，集成 545→547 即本批 +2：`tests/task_attachments.rs` 新增 `attfix_15_shared_workspace_cleanup_never_reuses_old_path_or_deletes_new_file`、`tests/data_location.rs` 新增 `imports_archive_concurrent_same_name_and_limits`）**。**ATTFIX 提交 1 批（2026-11-04，集成 508→513 即本批 +5，全在 `tests/task_attachments.rs`：`crlf_content_is_not_truncated_by_parser`（ATTFIX-1：CRLF front matter 与正文 `\r\n--` 都不得截断，落盘字节逐字节比对）、`content_containing_real_boundary_is_rejected`（真实 boundary 出现在内容里必须 400 且不落库）、`batch_with_invalid_file_inserts_nothing`（ATTFIX-2：含空文件的批次一条都不落库）、`batch_over_task_limit_inserts_nothing`（批内累计个数上限，含合法批次对照）、`concurrent_uploads_never_collide_on_disk`（ATTFIX-9：8 并发 = 8 行 8 文件）；前 3 例已做变异验证，ATTFIX-9 缺陷形态下实测只落 3 个不同文件）**。


  **TMSHOW-4 批（2026-11-04，集成 501→508 即本批 +7，新文件 `tests/task_trace.rs`）：`GET /api/tasks/{id}/trace` 自 TMSHOW-1 落地以来**零端点级测试**——服务层 `scan_trace` 有单测，但「路由是否注册 / 404 语义 / limit 夹取 / 响应信封形状 / 任务隔离」完全无机检（同形的 `/events` 一直有完整端点测试）。七例：未知任务 404 / 空轨迹 200 + `{trace:[],truncated:false}`（非 404）/ seq 升序 + 十个线格式字段逐个存在 / `after` 增量过滤 / `after` 越过最新回空数组 / `limit=0` 夹取到 1 / 轨迹按任务隔离**。
  **RTSPLIT-R4 世界书前缀分叉(2026-11-02,集成 489→490 即本批 +1,新文件 `task_world_prefix_split`):任务执行者 system 的世界书段落必须用中性前缀「世界书资料」、不得出现角色扮演侧「世界书设定」(经 mock `[[floors]]` 回显真实下发的消息序列;纯函数层的「只在前缀、正文逐字节一致」另见 `services::prompt_kit::tests`)。R-3 的工具描述分叉由 `task_engine::tool_policy::tests::compile_returns_task_oriented_descriptions` 覆盖——该路径的 `compile` 与 `ToolDeps::dummy_for_test` 都是 `pub(crate)`,集成测试够不着****USERPERSONA-1 用户设定(2026-10-28,集成 474→476 即本批 +2,新文件 `user_persona`):CRUD 与校验(GET 默认、PUT 往返并 trim、`enabled=false` 仍保留文本、超长 name/description 400 且点名字段)、预览与任务隔离(roleplay 预览含 `user_persona` 层且设定经 untrusted 包裹、未启用不注入、task 预览无该层)**、**SKY-10 单文件 ESM 边界(2026-10-26,集成 468→472 即本批 +4:`task_delivery_wiring` 3 例(本地 importmap / 未映射裸说明符 / 经典脚本 export 均 partial 且点名)、`task_pre_seed` 1 例(全 ESM 上游不生成入口,但事件点名分片并说明「引擎不打包 ESM」))**、**SKY-9-L1 运行期问题持久化(2026-10-25,集成 467→468 即本批 +1,新文件 task_delivery_runtime):直接写库 → 详情 delivery.runtime_issues 下发 → 重跑起跑清空**、**C-2D team/custom 目录化与去重(2026-10-25,集成 467→467 即本批 ±0:custom/team 18 个测试文件 69 例零修改全绿,作为拆分前后行为一致的回归网;未新增集成用例)**、**SKY-9 运行期闸门与命名接线(2026-10-25,集成 465→467 即本批 +2,均在新文件 task_delivery_wiring 追加:全局命名不一致 → partial 且同时点名消费者/生产者、根目录 _check.js 只进 delivery.hygiene_issues 与 Status 事件不降终态)**、**SKY-8 总装确定性与步骤终态(2026-10-24,集成 460→465 即本批 +5,三个新文件:task_step_terminal_state 3 / task_inline_tool 1 / task_pre_seed 1;task_team_integration_guards 第 8 次提醒;task_team_budget(_share) 预算收尾改 partial)**、**C-2C 工具循环管线(2026-10-25,集成 465→465 即本批 ±0:`api_agent_loop` / `task_loop_budget` / `task_no_progress_guard` / `task_guard_truncation` / `task_team_guard_scope` / `task_team_integration_guards` 共 28 例零修改全绿(SKY-8 在同文件新增 1 例,本批未改),作为拆分前后事件序列/终态一致的回归网;未新增集成用例)**、**SKY-7 守卫边界与预算份额(2026-10-24,集成 458→460 即本批 +2,两个新文件):`task_team_guard_scope` 1 例(链式三主:中段主 bash 16 轮被无进展守卫截断并 partial、汇点主 20 轮只读豁免且 done、事件含第 8 轮提醒)、`task_team_budget_share` 1 例(3 主链 12s 预算:主 1 两子目标份额用尽后第二子目标报份额用尽、主 2/主 3 仍启动 done、事件含两波分配)**、**SKY-1 确定性交付检查(2026-10-24,集成 454→458 即本批 +4,新文件 `task_delivery_wiring`):未导出命名导入 → partial 且 error/交付摘要点名 / 单文件目标仍 `<script src>` 本地分片 → partial / 健康单文件内联(仅 CDN)→ done / 补做后仍留 `@@` → partial 且跳过终审(调用记录无 `final_audit`)**、**SKY-6 第 2/3 项(2026-10-24,集成 451→454 即本批 +3,两个新文件):`task_guard_truncation` 1 例(team 步骤被只读守卫截断 → partial + result 带 `[守卫截断]` + 任务 partial + 审计 prompt 含标记)、`task_delivery_content` 2 例(声明文件保留 `@@` 槽位 → partial 且 error/交付摘要点名;健康文件保持 done)**、**SKY-6 第 4 项纯读 HB-2(2026-10-23 晚,集成 449→451 即本批 +2,`task_loop_budget`):6 次同文件 fs_read 不触发 HB-2(旧口径第 4 次熔断)、12 次同文件读恰在第 8 次熔断(整窗阈值;两例在旧实现下均红)**、**SKY-6 集成主守卫豁免(2026-10-23,集成 448→449 即本批 +1,新文件 `task_team_integration_guards`):集成主(有上游依赖)连续 20 轮 fs_read 不触发只读提醒/熔断/无进展收尾(修复前第 16 轮被截断;判别力已临时回退验证),非集成主既有守卫用例全部保持绿**、**守卫误伤修复(2026-10-23,集成 446→448 即本批 +2:`task_loop_budget` 新增「6 轮 fs_edit 不同参数不熔断」与「followup 20 轮 fs_read 不触发只读提醒/熔断」)**、**TMR3 残余收口(2026-10-22,集成 445→446 即本批 +1,新文件 `task_bash_write`):bash 连跑 20 轮写声明文件不被 16 轮无进展守卫收尾;跨主 bash 覆盖被所有权拒绝且内容保持归属者版本**、**任务编排可靠性补强 TMR3(2026-10-22,集成 440→445 即本批 +5,4 个新文件):`task_upstream_retry` 2 例(timeout 一次后重试成功并透出「上游重试」事件 / auth_failed 不重试)、`task_self_heal_usage_on_failure` 1 例(自愈后重发失败仍落 `(截断自愈)` 行与 usage)、`task_team_dependency` 1 例(规划器 `after:[1]` → 两波调度、总装主 prompt 含上游产出、两步 done)、`task_team_budget` 1 例(1s 团队预算 → 主 1 带产出收尾、主 2 标「团队总预算用尽(未执行)」、任务 partial)**、**P0 任务编排修复(2026-10-22,集成 438→440 即本批 +2):`task_usage_on_failure` 1 例(工具循环先跑 3 轮再上游失败,`usage_total` 与 error 调用行都必须非零)、`task_no_progress_guard` 1 例(关闭语义熔断,主 agent 连续写未声明临时文件,第 16 轮触发「无文件进展收尾」)**、**任务模式轮次与产物 TMR 批(2026-10-19,集成 430→435 即本批 +5:`task_loop_budget` 4 例(连续只读 8 提醒/16 熔断、绑定工作区零产物→partial、fs_write 产物→done、bash 产物→done)、`tasks_modes_team` 1 例(审计阶段真实发出 fs_read 工具调用事件);`coding_pack_patch_tool` 关包零产物改判 partial)**、**世界书并发批 WBCONC 提交 2(2026-10-18,集成 427→430 即本批 +3,全在 `tests/world_books.rs`:窗口期模型写入不被旧快照 PUT 删除 / removed 与 added 撞号时两者都存活 / 角色卡内嵌数组形态保留未列出条目)**、**回退快照硬化批(2026-10-17,集成 426→427 即本批 +1,在 `undo.rs`:memory_write 端到端写入→快照→restore 删除记忆行)**、**代码审查修复批 C/D 三轮复审闭合(2026-10-17,集成 425→426 即本批 +1,同在 `undo_conflict.rs`):反向真实争用——确定性布点(测试持 db 写锁把真 restore 钉在「已持会话锁、阻塞于 vars 逆操作写点」)期间 `chat/send` 409「回退进行中」(全仓唯一文案),放行后真 restore 走完全程(回执 1 条、快照被清理);判别力对照:提前放行→send 实跑返回 200→断言如期转红;前向用例补 `!engine.is_active` 钉死 409 归属**、**代码审查修复批 C/D 二轮复审闭合(2026-10-17,集成 424→425 即本批 +1,新文件 `undo_conflict.rs`):端点级 409 争用(自建 AppState 取会话锁)——持锁期间 restore 409 且零改动(快照保留)、`chat/send` 也 409(回退占位文案,区别于「生成中」gate);释放后同一快照 200 恢复且记录被清理**、**代码审查修复批 C/D(2026-10-16,集成 417→424 即本批 +7,全在 `undo.rs`):快照绑定三处一致(列表 `call_id`↔SSE `snapshot_id`↔trace 落库同 id)、回退旧快照整体恢复(含文件状态断言与 404 收口)、同毫秒并列按 seq 确定性处理、预检拒绝零副作用(文件与快照都不动)、中途 IO 失败保留全部快照且清障后可原样重试、文件与变量混合恢复;对旧语义复跑 **6/6 红**、既有 5 例保持绿(判别力对照);**codex 复审后补 2 例**:跨会话(同角色共享文件区)快照与文件不受清、污染 payload(缺 old)预检拒绝零副作用**、**代码审查修复批 A(2026-10-15,集成 414→417 即本批 +3,全在 `api_character_session.rs`):导入原子替换——第二条 role 非法 400 且旧消息与 message 作用域变量原样保留(修复前实测「400 但原记录已被删、只剩半截新消息」)、中间正文为空 400 且不残留任何新消息且原消息 id 不变、成功导入与空数组=清空的契约锁定**、**WB-D/WB-E 批 2(2026-10-11,集成 412→414 即本批 +2:`tests/world_books.rs` scan_depth 往返 1 例、`tests/settings_connector.rs` 预览告警 1 例)。**前一批 **IMPHUB 批(2026-10-10,集成 406→412 即本批 +6,全在新文件 `imphub_endpoints.rs`,端点级):正则整体读写与宽进、插件导入→列表→导出→移动→未分组→同名覆盖→404/400、批量原子拒绝(无效项 + 内置重名不劫持)、流程移动不改选中、bundle roleplay 段序 / task 取段(**段序契约必须在端点级钉死——`json!`/`Value` 折返会按字母序静默重排,单测抓不到**)、floors 归一(排序 + 重编 order)**、**RPFLOW 批(2026-10-09,集成 400→406 即本批 +6,全部在 `engine_characterization`):草稿步默认隐藏(draft 事件携带草稿正文,且草稿不经 token/finish 进正文)、反思步定点修改(`[[tool_if:]]` 门控投喂 revise_passage,修订文本收口到 finish 且 text 参数被引擎覆写)、归档步执行且产物不进气泡、归档步调 `worldbook_update` 命中蓝灯不改写+新建绿灯(端到端回读角色卡内嵌词条)、反思回退重生成保留草稿注记(正文以中间标点结尾触发机械闸回退,「内部草稿」门控短语证明注记未随 `truncate(base_len)` 丢失)、空草稿可见化(`[[empty_if:本步指令·草稿]]` 令草稿步空输出——发「草稿为空」step 事件、无 draft 事件、正文步照常收口)**、任务模式空回与生成配置 + 示范流程(TM-EMPTY-1 / TM-GEN-1 / TM-SET-1~3 / FLOW-DEMO-1,2026-10-01:`tasks_modes_solo_multi` 3 例——截断自愈+收尾提醒救回(3 行调用:自愈标注+空+成功)、无 length 空提醒救回(2 行)、提醒后仍空走原错误路径(2 行,`[[empty_any]]` 跨提醒轮持续命中);`tasks_modes_plan` 1 例——侦察终轮「空+tool_call」提醒一次(planner 恰 4 行,9→4 条放大对照,`[[reply_if_any:]]` 提醒轮出计划);`tasks_crud` 1 例——执行者建议温度接通(solo 主 agent 与 legacy 步骤双路径回显 `温度=0.42` 且无 f32 噪声、无执行者任务缺省 0.3(TM-SET-1));`task_custom_demo` 1 例(**独立进程**)——内置示范流程端到端(plan 5 行 node_id 对齐、汇合输入两路分段按 inputs 下标升序、成果=严格终稿);`settings_connector` 4 例(TM-SET-1~3:任务向缺省取值在 task 视图可见且 roleplay 视图不受影响 / 任务默认连接 API 往返与无效引用 400 / 退役键被设置 API 静默忽略 / 全局字段从任务模式写入后两视图同值))、侦察鲁棒增强(TM-SCOUT-1,2026-10-01:`tasks_modes_plan` 增 1 例——绑定工作区任务规划器输入含「工作区侦察快照」五要素(段标头 / untrusted 包裹 `workspace_snapshot` / 可见清单 / 入口文档摘要 / 项目类型,经 `prompt_summary` 断言),未绑定任务 scratch 空目录注入「当前无可见文件」形态且计划照常产出)、编码包收口三件(2026-10-01:headless_agent 4 例——子进程真跑 `kedai-agent`(`CARGO_BIN_EXE`)成功路径含真实 `fs_write` 工具调用、工作区落盘与 `files_changed/create/tool` 断言 + 工作区不存在 / 缺 `--out` / 非 solo 三类退出码 2 负路径;coding_pack_patch_tool 1 例——**关包时** `[[tool:fs_patch]]` 钩子不命中(任务照常 done、零文件零台账)、**开包后**同一题面真跑一次结构化补丁并记账(两用例均独立进程,设置/开关是进程级共享态))、接口方言连接配置(2026-10-01,并入 `settings_connections.rs`:`api_style` 落盘往返 + 端点后缀剥离推断 + 缺省沿用已有值 1 例)、视觉能力包连接能力位(2026-10-02,`settings_connections.rs` 1 例——能力位落盘往返 / 缺省沿用不清空 / 显式 false 清空)、聊天图像附件(视觉能力包 D2,2026-10-02,`chat_attachments.rs` **独立进程** 3 例——能力闸门 400 指路且不落消息 / 附件落盘 + extra 只存引用 + 历史不含 base64 + `GET /api/images` 魔数内容类型与字节一致 + 不存在 404 / 张数·类型·魔数·重发路径四类非法载荷 400)、视觉工具三件(视觉能力包 D4,2026-10-02,`vision_tools_e2e.rs` **独立进程** 1 例——未开「视觉输入」时 `[[tool:view_image]]` 不命中工具循环且零图像落盘;开位后同一题面真跑并落 DATA_DIR/images;连接能力位翻转故单独拆文件)、api_character_session、api_chat_sse、api_agent_loop、api_tools_permissions、api_memory_diagnostics、api_misc_assets、api_errors_codes(后 7 份由原 `api_integration.rs` 按 `/api/*` 路由域拆分,2026-09-27)、assistant、agent_flows、tasks_crud、tasks_prompt、tasks_modes_solo_multi、tasks_modes_plan、tasks_modes_team、tasks_followup(后 6 份由原 `tasks.rs` 按 API 域拆分,2026-09-27;**每个测试文件是独立进程、各自持有 `%TEMP%\kedai-test-<pid>` 与单例 app,故不要把用例合回一个文件**;含部分成果兜底批:汇总失败降级 partial/拼装成果、无成果不伪造、plan 去「## 最终计划」、取消保成果、plan 续跑取消保成果 5 例,2026-09-26)、task_events(含 `task_solo_offers_bash_tool`:任务模式确实下发 bash;**`workspace_less_task_binds_scratch_and_offers_fs_tools`:未绑定工作区的任务建任务级 scratch 且 `fs_*` 确实下发,2026-09-26**;**PRODCAP-1 提交 2 增 3 例(2026-10-05):`task_events_pull_returns_tail_and_empty_after_max`(补拉帧与 SSE 同形且 seq 升序、limit 生效、after 超界回空非 404、未知任务 404)、`task_events_pull_reports_truncated_window`(起点早于保留窗口标 `truncated` 且首条=窗口最旧,边缘不标;直写测试库 2100 行 + 同款窗口 SQL)、`task_events_sse_replays_history_before_live`(`?task_id=&after=0` 先回放 created…终态且 seq 严格升序,删除后 `deleted` 经实时流到达)**)、**task_custom_gate(工具闸门空名单 = 拒绝一切:空集拒臆造 / 非空名单不误伤 2 例,2026-09-24)**、generate_raw(自愈成功且 injected 保留 / 重发失败回退半截 / 自愈用尽返回末次文本 / max_tokens=0 400)、**schema_migration_meta(老库升级结构一致性,冻结基线见 `tests/fixtures/schema_baseline_v0_3_0_beta.sql`;批次 4b 起含「N-1 库 ↔ N 库合并时新表两侧各预补一次」1 例)**、**task_file_changes(变更台账五端点 + 批次 4b bash 侧检出端到端 19 例(批次 A2 CODE-2 增 5 例:整任务回滚逐项报告/部分跳过不整体否决/再调可逆/空台账空报告/patch 在临时 git 仓库 `git apply --check` 通过):create/modify/delete、双来源不重复、回滚取最新一行、超上限记标记不记行、聊天路径零记账)**、prompt_inject、world_books、settings_connector、security、contracts_e2e、scripts_e2e、scripts_import、swipe_regenerate、undo、user_scripts、variables_scopes、db_concurrency、macros、repo_index、memory_embedding(P-5 记忆向量批量语义)、workspace_profile(CODE-4 工作区画像:`GET /api/workspace/profile` 的 200 与三类 400(缺 path / 不存在 / 数据目录)+ 任务详情带画像与未绑定为 null,6 例)、coding_pack_flows(CODE-5 能力包流程并入,**独立进程**避免「开过包」的状态漏给别的用例:关包 = 协调 + 示范 2 条 → `PUT /api/settings?mode=task` 开包 → 立刻 4 条(运行期钩子)→ 幂等 → 关包仍 4 条 → 删一条再开包不复活;另一个文件另起一例:开包后绑定 `builtin-code-impl` 建 custom 任务真跑到底——五步全 done、结果取末个生成步骤(2 例,拆两个文件是为避免共享流程库/开关的两个用例在同一进程内互相踩)——health、角色 CRUD(multipart 上传)、会话/消息/导入导出、设置与 token、agent plan、SSE 聊天流、任务引擎六模式、计算器工具 SSE、世界书/角色卡、提示词注入与酒馆预设导入、鉴权；**`settings_connector` 增 2 例(LIT-1/LIT-3,2026-10-05:双开关写入语义——角色扮演侧纯扁平不落覆盖层 / 任务侧走覆盖层不泄漏进 roleplay 视图；文学包预览同步——开关开时 roleplay 预览含 `literary_enhancement`(layer 4)与 `literary_note`(layer 0,经 untrusted 包裹)两层、task 预览不含；现场值 + 卫生复位)**、**插件与 MCP 治理(PLGM,2026-10-07,2 例):`api_mcp_management`(**独立进程**)管理面顺序自洽 1 例(空态重置 → 形状与派生 → 未知 404 → 手动 start 失败如实落状态 → stop)+ `api_misc_assets::plugin_reload_removes_deleted_tool` 1 例(上传可见(带 `origin`/`file`)→ 盘上直删 + reload → 工具消失且 `removed` ≥ 1 → DELETE API 路径同收敛)**  - **已知 flaky**:`settings_connector::mock_auto_switches_to_openai_on_save` 偶发因 Windows 文件占用失败
    (`settings.json 应已持久化: Os { code: 32 }`;另实测全量负载下的 `Os { code: 2 } NotFound` 变体),
    隔离重跑即通过——非代码缺陷:PUT 保存是 `db_call` 同步 await(`api/settings.rs:657-662`),返回 200 时
    文件必已落盘,失败属环境文件锁/时序竞争。CI 接入时给该断言加重试或改经 API 校验(**CI 两档 2026-10-11 已恢复,校验面就绪、可落此重试/API 化**,见 `遗留.md` CI-BILL-1 的 2026-10-11 追注)。
  - **已知 flaky（2026-09-24 复核）**：同文件的 `roleplay_default_prompt_visible_on_fresh_install` 也会
    在 `-j 8` 全量下偶发失败——那是上文 **TEST-ISO-1**（用例共享可变设置 / 顺序依赖）的另一条断言，
    **不是新条目**（2026-09-24 曾一度误登记为 ENV-4，已撤销）；判别同 ENV-1：先
    `cargo test --test settings_connector <用例名> -- --exact` 隔离复跑，不要改代码或依赖。
- 前端 `npm test -w web`(Vitest,**2166 个 / 201 文件**,数字以 `tools/count-tests.mjs` 为准；运行时还包含循环生成的用例，以 Vitest 输出为准，例如 `parser.contract.test.ts:68` 对 `mvu_patch_cases.json` 的 19 个 fixture 用例循环生成(静态计 1)+ `contrast.test.ts` 的 18 对令牌对比度循环生成(静态计 1)；**任务原子性与遗留精修批（2026-12-15，静态计数 2165→2166 即本批 +1：`taskPanels.test.ts` 新增 AUTHTIER-L2 `allowlist` 策略下任务详情展示「受白名单限制（仅 N 个工具）」及非白名单隐藏断言）**；**CACHE-TRIM-2 任务侧缓存诊断（2026-12-14，静态计数 2163→2165 即本批 +2：`api/diagnostics.test.ts` +1 例锁定 `scope`/`taskId` 查询参数与默认聊天不追加、`CacheHealthPanel.test.ts` +1 例锁定聊天/任务数据源切换与 `initialScope='task'` 首屏直切）**；**运行时精修批（2026-12-13，静态计数 2162→2163 即本批 +1：`sidebarPanels.test.ts` 新增 ATTFIX-L7 侧栏底部按模式严格隔离错误显示断言）**；**TMSHOW-L2/L3 档位覆盖交互（2026-12-12，前端静态 2160→2162 即本批 +2：`useTaskTrace.test.ts` +1 例锁定 `setTranscriptMode(id, null)` 删键清态、`taskTranscript.test.ts` +1 例锁定顶栏「覆盖中」标识与「跟随默认」一键恢复链路）**；**遗留精修批（2026-12-12，前端静态 2156→2160 即本批 +4：`taskTranscriptPreference.test.ts` +1 例与 `stores/task.test.ts` +1 例锁定 TMSHOW-L1 删除任务清理档位覆盖键、`taskTranscript.test.ts` +2 例锁定 ATTFIX-L9 轨迹补全跟随折叠与 ATTFIX-L8 卸载/切任务 observer 归属校验）**；**RTSPLIT-R1 双模式流程作用域（2026-12-12，前端静态 2148→2156 / 200→201 文件即本批 +8：新增 `utils/flowCandidates.test.ts` 4 例覆盖归一化/双侧过滤/模式解析/失效保位、`TaskFlowSelect.test.ts` +1 例、`taskPanels.test.ts` TaskFlowBindPanel +1 例、`AgentFlowSection.test.ts` +2 例覆盖双模式切换过滤与适用模式编辑保存）**；**ATTFIX 提交 2 批（2026-11-04，前端静态 1930→1934 即本批 +4，全在 `composables/useTaskTrace.test.ts`：`缺口跨多页时全部拉回(只拉一页会漏掉中段)`（ATTFIX-3 一半：补拉必须分页，缺陷形态下 700 条只得 512 条）、`补拉失败时游标不前移`（另一半：失败后缺口仍可见、下次帧能再触发）、`补拉翻到第二页时失败 → 游标停在第一页末尾`（部分进度保留 + 不得跨过未拉回区间）、`补拉追平后游标推进到连续覆盖末端`（追平后不重复补拉）；四条全部做过变异验证）**、**ATTFIX 提交 4 批（2026-11-04，集成 513→514 即本批 +1：`tests/task_attachment_injection.rs` 的 `legacy_followup_is_told_it_has_read_tools`——ATTFIX-5 能力位改为按执行器传入后，legacy 任务的 followup（走 `run_agent_loop`，工具齐全）不得再被告知「本模式没有文件读取工具」，附件段须提示 `fs_read`；用 `[[floors]]` 回显完整消息取证，因为 `prompt_summary` 的 800 字/条截断会把 goal 末尾的附件段切掉；已做变异验证）**。**ATTFIX 提交 3 批（2026-11-04，前端静态 1934→1948 即本批 +14）：`useTaskAttachments` 7 例（ATTFIX-11 配额只算本任务已有附件、自身超限仍拒；ATTFIX-4 hasLoaded 区分「已加载且为空」与「从未加载」，refresh/uploadTo 后为真、forgetTask 后复原；ATTFIX-12 经桥回调清缓存、不影响别的任务、未注册不抛错）+ `TaskAttachmentList` 2 例（删除唯一附件后不再回落详情快照 / 从未加载过仍回落）+ `sidebarPanels` TaskComposer 3 例（ATTFIX-6 待上传清单可见且可逐个移除 / 空队列不渲染区块 / 清空附件按钮）+ 修正既有 2 例夹具（清单端点与详情读同一张表，须返回同内容）；new 的 3 条主修复全部做过变异验证）**、主题注册表 15 例(静态计 8):**UIPOL 前端美感批(2026-10-31,前端静态 1722→1730 即本批 +8 / 文件 167→168):新文件 `components/uipolVisual.test.ts` 8 例(A1 顶栏三开关同规格 / A2 标签列定宽 96px 且超长走省略号 / A2 截断标签逐条补 title / B3 输入区右侧给浮钮留位 64px / C2 气泡内边距回令牌档 / A3 任务台空态居中且 scoped 与 margin 同改 / A4 角色列表引导条与零角色不重复 / B1 消息表格整宽+固定列宽+表头分底色)**、**USERPERSONA-1 用户设定(2026-10-28,前端静态 1706→1721 即本批 +15 / 文件 165→167):`useUserPersona` 7 例(ensureLoaded 只加载一次、启用且有称呼才生效的判据与关闭/空称呼回退「用户」、保存成功同步与失败保留草稿、读取失败不抛只记 error、resetDraft 只清草稿)、`scriptBlocksRender` 3 例(命中缓存不重算且把称呼传进宏上下文、null 是有效结果、称呼/脚本指纹/深度/文本各自换键)、`settingsSections` 3 例(用户设定区渲染三处口径文案与 show=false、挂进设置壳)、`renderCache` 2 例(消息渲染键与脚本块键都含称呼、缺省按「用户」)**、**TPROF-1 任务参数档位(2026-10-27,前端静态 1699→1704 即本批 +5:`genSettings.test.ts` 3 例(三档定义与后端默认值一致 / 三档识别与团队预算 >1200 归一 / buildTaskParamTierPatch 完整字段)、`useDataManager.test.ts` 2 例(档位一次 patch 写入并按响应识别极限档 / 角色扮演模式拒绝应用;`settingsSections.test.ts` 只改文案不增计数))**、**团队预算设置项(2026-10-26,前端静态 1697→1699 即本批 +2:`genSettings.test.ts` 增 1 例(600-1200 归一:>1200→0、<600→600)、`useDataManager.test.ts` 增 1 例(保存前归一))**、**SKY-9-L1 交付卡运行期自检行(2026-10-25,前端静态 1687→1688 即本批 +1:TaskDeliveryPanel 增「运行期自检独立展示、旧服务端缺字段静默」)**、**SKY-9 交付卫生提示(2026-10-25,前端静态 1686→1687 即本批 +1:TaskDeliveryPanel 新增「交付卫生提示只展示提示、不冒充内容校验失败」)**、**C-2A 前端任务台拆分批(2026-10-25,前端静态 1645→1686 即本批 +41 / 文件 156→163)**:`api/types/index` 2 例(各域代表类型可解析 + 新旧出口零运行期导出)+ `components/task/taskPanels` 12 例 + `useTaskActions` 4 例 + `markdownCache` 3 例 + `components/sidebar/sidebarPanels` 8 例 + `WorldBookEntryEditor` 5 例 + `ToolIoPane` 5 例 + `stores/task` 增「仅用量变化保持详情引用、用量更新」1 例 + `WorldBooksModal` 增「角色卡内嵌编辑器保存」1 例:**C-2-0 先修批(2026-10-24,前端静态 1641→1645 即本批 +4:`stores/task.test.ts` 增「selectTask 详情加载失败回退到上一个任务」「deleteTask 清空 lastAgentStatus 与持久化选择」「同 id 在途请求失败时 selectTask 也回退」,`TaskBoard.test.ts` 增「taskLoadError 渲染为可见错误条并可关闭」**。**SKY-6 第 2/3 项(2026-10-24,前端静态 1639→1641 即本批 +2:`TaskDeliveryPanel` 增「旧服务端缺 `content_issues`/`truncated` 字段按无问题容错」与「内容体检项 + 守卫截断子目标逐项展示」两例)**。**TMR3-L1~L4 收口(2026-10-23,前端静态 1638→1639 即本批 +1:`stores/task.test.ts` 新增 `delta_reset` 只清对应 key 的用例)**。**P2 收口(2026-10-22,前端静态 1633→1638 即本批 +5):`CallTracePanel` 2 例(工具循环徽标只给 `agent`/`subagent` 汇总行;失败且 0 token 显示「未记录」而非 0)+ `CodingBundleSection` 3 例(默认不显示联动警示 / 编码包开且命令执行关显示 / 命令执行开不显示)**、**世界书并发批 WBCONC 提交 2(2026-10-18,前端 1615→1628 即本批 +13:`utils/worldBookEntryDiff` 5 例 + resources store 错误态 2 例 + api removed/added 2 例 + WorldBooksModal 删除/新增/空行保留/加载失败 4 例)**、**回退快照硬化批(2026-10-17,前端 1575→1580 即本批 +5,`AgentPanel.undo.test.ts`:失败后刷新历史 / 跨会话清理反馈与标记 / 批量标记同批卡 / 全局单飞禁用 / 404 标记已失效且不显示红色失败)**、**代码审查修复批 C/D(2026-10-16,前端 1565→1575 即本批 +10,末例为 codex 复审补的同名历史卡不连坐):`sseReducer` 的 `snapshot_id` 透传 1 例(旧事件缺省不误设)、`stores/chat` 历史重载映射 1 例(`snapshot_id`→`snapshotId`,旧记录 undefined)、`api/undo` 新参数与新回执与旧服务端缺字段兜底 1 例、`AgentPanel` 无绑定禁用并解释与生成中禁用 2 例、新文件 `AgentPanel.undo.test.ts` 真实点击链路 4 例(点较早调用恢复其绑定 id 不选更新同名 / 绑定失效不调恢复 API 并解释 / 无绑定禁用且点击零请求 / 生成中禁用)**、**IMPHUB 批(2026-10-10,前端 1498→1543 即本批净 +45 = 新增 50 例 − 随旧窗删除的用例;新增文件 6 个):`utils/importBundle` 20 例(形状嗅探与归一全形状:bundle v1 / 酒馆预设含顶层 `extensions.regex_scripts` 提取 / kedai 注入 / 四种流程形态 / 三种技能形态 / 插件 / md 歧义 / 版本键拒绝 / **模式过滤 ①⑥** / 未知段计入回执)、`utils/assetFolders` 19 例(虚拟文件夹树构建 / 路径规整 / 移动校验:禁环、非法字符、重名)、`components/AssetsModal` 5 例(四页签与移动落盘调用、旧窗删除后无残留引用)、`utils/regexMerge` 3 例(**全局在前、卡级在后**的合并顺序与空库返回原引用——授权哈希与渲染缓存键的闸门同源)、`api/plugins` 3 例(⑦ 段线格式:import/move 请求体键名与 `errors` 缺省归一;收口跑全量门禁时按零测试 ratchet 补)、`composables/usePromptInject` 7 例;步骤 E 另把 `settingsSections.test.ts` 的 SettingsModal 壳用例改写为**单模式**(无遮罩 + 按 `activeSection` 挂载 + 废弃楼层位置选择器不再出现)**、**任务模式默认与设置面治理(TM-SET-1~3,2026-10-01):连接配置区任务默认连接(任务模式渲染 / 角色扮演不渲染 / 切换即存与失败回滚 / 悬空引用提示,5 例)+ 生成参数任务缺省块与写入推荐值(2 例)+ 隐藏清单(生成参数 / Agent 设置 / 数据管理三区按模式渲染,3 例)+ 保存过滤(useDataManager 与 useAgentSettings 各 2 例)+ genSettings 任务默认连接回填(2 例)+ Agent 设置退役控件不再渲染(1 例)**、**连接配置区模型能力位(2026-10-02 视觉能力包 D1:勾选组渲染 + patch 布尔全量下发与新建缺省 false,2 例)**、**聊天图像附件(2026-10-02 视觉能力包 D2:ChatInput 图片只留 [图片: 名称] 标记不拼 base64 + attachments 载荷提交 + 预览 URL 单次创建与用完回收;ChatMessageItem 按 extra.image_refs 渲染 /api/images、无引用与形状不符不渲染,2 例)**、**视觉工具与设置分区(2026-10-02 视觉能力包 D4:AgentPanel 约定式出参 `{text,images}` 渲染 /api/images 缩略图且普通出参不渲染;VisionScreenshotSection 开关与隐私提示渲染 + show 开关 + 挂进 SettingsModal 壳,共 4 例)**、**Base URL 端点后缀与归一化(接口方言批次 2026-10-01):`stripEndpointSuffix`/`normalizeUrl` 与后端逐例对齐 3 例**、stores(**storeBridge 注册/降级/owner 诊断 14 例**)、**弹窗注册表单点派生三方一致(flag 无重复/label/组件已定义/MODAL_FLAGS 对应;registry ↔ uiPrefs 双向;App.vue v-for 派生且无硬编码残留,共 9 例)**、api client(含 ApiError 错误码分类)、**api stream(SSE 读循环跨 chunk 帧重组/CRLF/残留帧、非 JSON 错误体、上传成功失败与 401 重试,12 例)**、**任务工作区入口(CODE-1):api「仅非空才下发」1 例 + store 透传 1 例 + Sidebar 表单 5 例(携带/不下发/最近列表回填/包开提示/清空)+ TaskBoard 详情展示与复制 2 例**、**整任务回滚与 patch 导出(CODE-2):api 4 例(逐项报告原样返回/缺 results 形状闸门/409 原文透传/patch 文本通道)+ 面板 jsdom 5 例(确认后逐项汇总与重拉/取消不发请求/409 原文/导出经保存通道/取消不报成功)+ SSR 类名断言(空清单不渲染动作行)**、**工作区画像(CODE-4):Sidebar 3 例(debounce 探测后渲染 chips / 探测失败原样上屏后端中文原因 / 清空即撤下且连续改路径只发最后一次)+ TaskBoard 2 例(带画像渲染 chips 含未登记类型原样回显与截断留痕 / 画像为 null 或未命中不渲染该行)+ 展示辅助 2 例(`projectKindLabel` 未登记类型回显、tooltip 文案)**、**编码能力包开关刷新流程库(CODE-5):切换成功后调 `loadAgentFlow` 1 例 + 保存失败**不**刷新 1 例(收尾复核发现:流程库缓存在 store 且各消费点只在「未加载」时拉,不刷新则「绑定流程」下拉要重开设置才看得到新并入的流程)**、组件与 composables(**文件变更卡片(批次 4c PRODCAP-4):四态文案 SSR 4 例 + jsdom 交互 5 例(点开/收起 diff、回滚成功后重拉出 rollback 行、取消确认不发请求、失败显示原因原文且不重拉、禁用态无死按钮);api 层三端点路径与编码(含 requireBoolField)、store 层「打开详情与进终态各拉一次 + 失败静默保留旧值 + 切任务/删除清空」各有用例**、**任务事件断点补拉(PRODCAP-1,2026-10-05):api「after 必带 / limit 可选 / 事件与 truncated 原样带出」与 id 编码 2 例 + 形状闸门(缺 events / 缺 truncated)1 例;store 5 例——seq 缺口触发补拉(after=已见 seq)且补拉帧走同一分发并推进断点、连续/重复/缺失 seq 不补拉、重连 settle 按 lastSeq 补偿、truncated 记 warn 仍分发、补拉失败只告警不重试**)、**自定义流程二维图(线性兼容 / 有效上游与层级 / 成环拦截 / 成果选拔 17 例)**、**画布数据层(节点连线产出、连线拦截、拖拽坐标写回、重新布局 17 例)**、**画布组件(真实挂载 @vue-flow:节点渲染、连线拦截、Inspector、重排确认 11 例)**、**执行流程区(默认列表视图、异步画布切换、列表编辑未回归 6 例)**、**步骤表单数值区间(输出上限 1~32768、上下文上限 256~1048576,与后端同口径,7 例)**、CSS 清洗(含注释处理)与沙箱回归、**UIP 批次源码级布局契约(2026-10-02):行内豁免规则/工作区 placeholder 与 170px 下限/禁用态显式压平/单滚动区与移动端还原/无效变量名,5 例**、**UIP-9 动效词汇源码契约(2026-10-02):唯一 `sv-list-in` 与六类消费者/`sv-pulse-scale` 共用与状态点 `:key` 闪点/`--transition-*` 别名收口与 `--ease-in-out`/reduced-motion 补 delay 归零/抽屉遮罩 `sv-fade`,7 例**、**UIP-10 令牌级对比度契约(2026-10-02):15 对强制对(ink-faint 于 paper/surface/pink-light/white、白字于黑底与蓝/灰块、ink 于黄/绿块、pink-dark 白底、on-ink-soft 黑底)WCAG ≥ 4.5:1 循环断言 + 旧 #6b6b6b 不达标可复算,静态计 2 例(运行时 16)**、**UIP-12 输入模态标记(2026-10-02):未安装不写标记 / 指针与键盘双向切换 / 卸载后不响应(jsdom 真实派发)3 例;CSS 消费点(指针模态收窄 select 焦点且只收窄 select)并入 motion.test.ts 第 8 例**、**UIP-13~15(2026-10-02):SkeletonBlock 行数/aria/末行收窄结构 2 例 + 骨架脉冲、splash 令牌化与 sv-list 试点契约并入 motion.test.ts 3 例**、**移动端视觉能力包 A4(2026-10-02):VisionScreenshotSection 安卓块 6 例——非 Android 不渲染/不探测(不发请求)、Android 首读走缓存(refresh=false)并渲染未启用状态与开启入口、已启用时不渲染开启入口、点「刷新」强制重探(refresh=true)、点「前往系统设置开启」调用跳转端点并给回程指引、切换总开关走 queueSettingsSave(新独立测试文件,vi.mock platform 是文件级生效,与 SSR 冒烟分开)**;类型门禁 `npm run typecheck -w web`(vue-tsc,**硬门禁**,存量 168 已于 2026-09-08 清偿归零,清偿记录见 docs/功能.md 附录 D);类型逃逸 ratchet `node tools/check-frontend-lint.mjs`(as never / as unknown as / 非空断言 / any,**只降不升**,基线见脚本内 BASELINE;2026-09-13 批次 5.2 后 as unknown as 71→70);**文学能力包双开关(LIT-1,2026-10-05):`LiteraryBundleSection` 6 例(两开关默认关与语义文案 / show 显隐 / 各自补丁字段名逐字与再次关闭携带 false / 保存失败回滚且不波及另一开关)+ `settingsSections` 增 2 例(分区文案与 show)+ `SettingsModal` 装配 1 例(standalone 渲染与 embedded activeSection=literary)+ `genSettings` 增 2 例(两开关缺字段兜底 false 与保存响应回填)**、**任务执行体与草稿(PRODCAP-2/3/5,2026-10-06):api 层 `cleanupTaskScratch` 路径/方法与形状解析 1 例;`genSettings` 增总预算默认 0 与 loadSettings 往返断言(夹具补 `task_total_budget_secs` 字段——vue-tsc 曾因此拦下);`useDataManager` 装配断言增总预算字段 1 条**、**前端修复线批次 1(FE-1~4,2026-10-06):迟到响应守卫 8 例(chat/character/task 四处守卫各配「迟到丢弃 + 正常仍刷新」两条)+ ChatInput 附件预览移除/卸载回收 2 例 + resourceStore 快照并发同一对象与冲突新值胜出 2 例 + ChatMessageItem 流式不污染缓存与 depth 缺省等价 2 例**、**前端修复线收口批(FE-5~FE-8,2026-10-06):`cssSanitize.test.ts` 新建 8 例(FE-7 越界选择器的 jsdom 最小复现——`[attr] ~ .out` 命中容器外兄弟而 `>` 不会——与拒绝/合法不受影响;FE-8 `image-set` 裸字符串 URL 白名单)+ `sandbox/sanitize.test.ts` 增 5 例(FE-6 style 属性声明级清洗:canonical 逐条保真、https/data:image 保留、非白名单 url/expression/behavior 整条剥、无 scope 回退路径同清洗)+ `resourceDomains.test.ts` 新建 4 例(域名记忆小写归一/幂等/域名与端口隔离/脏数据容错)+ `useResourceFrames.test.ts` 新建 6 例(FE-5 A:新域名只出确认不预拉取、批准后按域名放行且第二张同域名卡不再确认、已确认域名 ready 照常投递 boot;C:窗口内第 7 次 generate 被拒且不回上游、认不出的来源回显式 error 与 `phase:'unmatched'` 日志、非 generate 与空消息分支不回归)**、**CU-1 安全前提(2026-10-07,共 7 例):`AndroidExecSection` 增 1 例(`screen_input` 审计行渲染中文标签「屏幕/输入」且被拒行带 denied 样式)+ `AgentPanel` 增 1 例(面板头渲染「停止操作电脑」急停入口,默认未停止形态与完整 title)+ `VisionScreenshotSection` 增 5 例(挂载即读状态与审计列表;点「停止操作电脑」调 stop 端点且标签切「恢复操作电脑」、再点走 resume;审计行渲染——错误码转中文标签、被拒行带 denied、图像引用行只显示哈希前 12 位且完整哈希不进 DOM;清空调 clear 端点并清列表;状态读取失败给出反馈且不清空按钮)**、**插件与 MCP 治理(PLGM,2026-10-07,10 例):PluginsModal 4 例(按来源文件分组 / 空态文案 / 重载反馈含注销计数 / 删除链路)+ McpSection 5 例(运行·失败·已禁用徽章与失败原因、重连调用与刷新、保存文案)+ sseReducer origin 透传 1 例(旧服务端缺省不误标)**、**发送失败可见性与停止竞态(SENDFIX-1/2,2026-10-08,静态计数 1441→1453 即本批 +12):chatStreamService 6 例(start 透传 HTTP 受理结果 / stop 只通知不中止本地流 / 无 sessionId 不发通知 / abortLocal 兜底中止 / error 亦为终态并释放控制器 / 旧流迟到终态不清理新流)+ chat store 14 例(错误条写入与成功 finish 清除 / **历史回拉不得把已落 error 的终态擦成空闲** / 在途残留态仍空闲化 / HTTP 未受理时 rejected 且不给重试 / 受理成功无错误条 / 停止中保持生成态至服务端 interrupted / 兜底计时器到点收尾并中止本地流;另含既有 7 例)+ ChatInput 11 例(未被受理时原文留输入框 / 受理成功才清空 / 停止中按钮禁用并标注「正在停止…」;另含既有 8 例)**、**酒馆预设导入判定(STIMP-1/2,2026-10-08,静态计数 1453→1463 即本批 +10):`usePromptInject` 新测试文件 10 例——形状判定 6(真 ST 形状判 st / `prompts: []` 仍判 st 交后端给精确错误 / mode+simple 判 kedai / floors-only 判 unknown / 空对象 unknown / null 与字符串 unknown)+ 导入流程 3(st 走 `importPromptPreset` 且草稿与 store 整体替换 / kedai 走 `savePromptInject` 且含禁词迁移 / 无法识别形状时两条 API 零调用且错误文案只对该文件出现)+ 仓库示例回归 1(`examples/presets/可待精华增强楼层.json` 判定为 st,自 v0.2.0 起不可导入的缺陷锚点)**、**悬浮窗移植批(PAD-3 追注,2026-10-09,静态计数 1463→1466 即本批 +3):`cardScriptHost` 楼层 RPC 2 例——`floors-get` 摘要形状(顺序原样、只给字数**不含正文**)/`floors-set-enabled` 落库并回读新列表且未知 id 不写不报成功;`sandbox` 生成物契约 1 例——`globalThis.Kedai` 命名空间与 `floors-get`/`floors-set-enabled` 两 op 名不得被静默摘除**、**RPFLOW 批(2026-10-09,静态计数 1466→1478 即本批 +12):sseReducer `draft` 事件 2 例(写入 agent.draft 且不产生消息气泡 / idleAgent 初值)+ chat store 聊天档位持久化 4 例(默认 fast、非法值回退、创建时还原、setAgentMode 写回并在「重启」后还原)+ AgentPanel 草稿折叠 2 例(有草稿渲染折叠标题且默认收起不输出正文 / 无草稿不渲染)+ 设置两项开关 4 例(genSettings 默认值与 load/save 回填 3 例 + settingsSections 渲染与任务模式隐藏 1 例;另补 useDataManager 模式过滤断言)**、**RPFLOW 提交 3 酒馆式消息 HTML 渲染(2026-10-09,静态计数 1478→1498 即本批 +20):`markdown.test.ts` 6 例(`stripHtmlComments` 配对注释剥除与未闭合尾注释剥到结尾 2 例 + `renderMarkdownWithHtml` 原始标签保留/注释先剥/markdown 语法与协议块仍生效/链接新窗口 4 例)+ `render.test.ts` 的 `sanitizeMessageHtml` 7 例(结构标签放行含 details/表格/colspan、style/class/id/事件全剥、XSS 向量丢弃、StatusBlock 映射与大小写、div 非注入类名剥除、a 仅 https+新窗口与 img 仅 data:/https:、注释剥除与 s 标签)+ `ChatMessageItem.test.ts` 酒馆式 HTML 子集渲染 7 例(开启态结构标签真元素、关闭态转义字面基线、StatusBlock 状态块容器、XSS 剥除、sv-msg-html 类挂载点、注释两条路径都不进渲染、脚本命中仍走 scoped 不抢渲染)**
- **C-2F-3 沙箱广播下沉(2026-10-26,前端静态 1688→1697 即本批 +9 / 文件 163→165)**:`utils/sandboxBroadcast` 6 例(注册→投递/注销/空表/1MB 跳过/克隆语义/单沙箱抛错隔离)+ `utils/sandboxProtocol` 3 例(协议常量/深拷贝/UTF-8 字节口径);`stores/chat` 改从 L1 导入广播函数,`arch-layers.json` 的前端 debt 边归零。
  - **新手教程收口批(TUTSYNC OB-7~OB-12,2026-10-10,静态计数 1543→1553 即本批 +10)**:
  `onboarding.test.ts` +5 例(**步骤表完整性不变量**——步数 13/13/19 与 Android +1、每条文案与每个 id
  一一对应、正文非空、有 nav 必有 navLabel、共同段顺序固定)、
  `SettingsHub.test.ts` +4 例(action 型落点:独立面板打开且 Hub 关闭、三种 panel 键各自可达、请求被消费、
  **穷尽遍历教程 10 个落点**——section 型要求右栏标题与 `navLabel` 逐字相同,panel 型要求对应开关置起)、
  `OnboardingModal.test.ts` 增至 16 例:把「8 / 14 / 第 3 步」这类硬编码改为**由 `buildTutorialPlan` 派生**
  (旧断言等于在复读旧步数,增减步骤时它会假红/假绿),并新增 panel 型跳转与「结束时关掉教程开过的面板」断言。
  另:本批的真实信号增量在门禁而不在用例数——`tools/check-tutorial.mjs` 七类机检(见 §2 门禁清单),
  判别性已实测:把「预设导入」塞回标题、改 `SettingsHub` 的 section 标签、改 action 键名、
  改顶栏「开场」按钮文字四种变异均让门禁转红。
  另 **安卓窄屏布局修复批(ANDUI,2026-10-13,静态计数 1559→1565 即本批 +6,提交 1 +3 / 提交 2 +3)**:
  `styles/mobileLayout.test.ts` 新建 6 例源码级守卫——模态 Sheet 底部让位底导航 / 左侧抽屉同款让位 /
  数据行与按钮行的按钮不被窄屏压缩 / 任务中部 grow-不缩(含 UIP-4 两条防回退断言)/
  会话条目行窄屏竖排 / 契约编辑双栏窄屏竖排。批背景 = 用户 2026-10-13 四张安卓实机截图,
  经 411×914 隔离实例复现逐条定位与修复后复测(证据 `D:\kedai-bench-run\androidui-evidence\`
  含 after/ 与 SMOKE-2026-10-13.md),见 `功能-变更史.md` 2026-10-13 章。
  > **并发注意**:一次全量跑过 14 个文件报 `[vitest-pool] Failed to start forks worker ... spawn UNKNOWN`(worker 起不来,与用例无关,同后端全并行的资源现象同族);`npm test -w web -- --maxWorkers=3` 复跑即全绿。
- **后端全量构建的同类注意(2026-09-24 二维批次 8 实测)**:本机全量 `cargo test` 曾两度报
  `error[E0463] can't find crate for kedai_server` / `crate X required to be available in rlib format`
  (**每次缺的 crate 都不同**,如 `time`/`deranged`、`uuid`/`rand`;单独跑 `--lib` / 单个 `--test` 却正常)。
  按 `docs/经验.md` 条目 17/29/30 处置:① 成对清理 `target/debug/deps` 里**孤立 `.rmeta`**(无同名 `.rlib`)
  与 `.fingerprint/*-<hash>` 目录(`cargo check`/`clippy` 与 `cargo test` 交替执行会持续累积,2026-09-24 一次清出 155 对、
  clippy 后又一次 196 对);② 设 `CARGO_PROFILE_DEV_DEBUG=0`(rlib 由 ~775MB 降到数十 MB,直接消掉内存侧压力);
  ③ 并发取 `-j 4`。三项齐备后 **39 个测试二进制 / 1375 passed 全绿**(运行时通过数;与 §11 的静态计数 1407
  之差属「静态计数 vs 运行时输出」口径差,同前端 1192/1210 的机理,不是缺测)——**这是环境/产物问题,不是代码回归**,勿照报错改依赖。

  ```bat
  rem 推荐的完整命令(走仓库自带包装器;debuginfo=0 是本机规避,不改仓库任何配置)
  set CARGO_PROFILE_DEV_DEBUG=0
  tools\cargo-vcvars.cmd cargo test -j 4
  ```
  > Git Bash 里:`export CARGO_PROFILE_DEV_DEBUG=0 && MSYS_NO_PATHCONV=1 cmd /c "tools\cargo-vcvars.cmd cargo test -j 4"`
  > (注意 `//c` 会被 MSYS 处理成字面 `//c` 并让 cmd 起交互式 shell,必须 `MSYS_NO_PATHCONV=1` + `/c`)。
- 新增接口建议同步补集成测试;测试环境变量 `CONNECTOR=mock` 强制隔离
- **真实模型实测(2026-10-06 起:批次收口强制)**:所有批次的收口验收一律以**真实模型实测**为准,
  mock / 桩只是回归网、不构成验收证据(母源见 `AGENTS.md`「真实模型实测」节,机制与坑见
  `docs/经验.md` E76)。要点:provider 固定 commandcode 网关 + `deepseek/deepseek-v4.1-flash`;
  **凭据只存本机仓外**(`D:\kedai-bench-run\realmodel.env` 与各隔离实例 `settings.json`,禁止入仓);
  隔离实例一律环境变量前缀启动并**先验 `data_dir` 日志行**(E75);证据落
  `D:\kedai-bench-run\<批次>-evidence\`,提交正文带「真实模型实测通过 + 证据路径 + 关键结论」。
  配置回退链注意:**目标 DATA_DIR 已有 `settings.json` 时,`.env` 的 `OPENAI_*` 不生效**。

---

## 12. Roadmap(未实现)

> **正文已迁出**(2026-09-16 文档整合):未实现的方向条目见 `docs/展望.md` §三「平台与连接器」——
> RD-1 Oobabooga / KoboldAI 连接器适配、RD-2 知识库向量检索工具、RD-3 工具执行沙箱隔离。
> 已有明确改动方案(有验收断言)的未实现项见 `docs/计划.md`;已实测证伪、不要再提的方向见
> `docs/展望.md` §六。

原条目照录(便于旧引用可寻):

- Oobabooga / KoboldAI 连接器适配(世界书按 key 注入、Tauri 桌面化已完成)→ 展望 RD-1
- 工具执行沙箱隔离(角色卡脚本已有 iframe 沙箱,工具侧未做)→ 展望 RD-3
- 知识库向量检索工具 → 展望 RD-2
- (2026-08 已完成项移出:智能上下文压缩、自定义工具注册、缓存感知压缩管线、跨会话记忆蒸馏、
  技能渐进披露与子代理调度守卫——现见 `docs/功能.md`)
- (2026-09 已完成项移出:LLM 原生 function calling 全链路——下发 `tools`/`tool_choice` 并按
  index 聚合 `delta.tool_calls`,见 `connectors/openai_compatible/mod.rs`)

---

## 13. 相关文件对照

| 关注点 | 文件 |
|---|---|
| 启动 | `start.ps1`(统一启动器;Rust 启动器工程见 `launcher/`) |
| 构建 | `build.ps1` |
| 配置示例 | `.env.example` |
| API 文档 | `API.md`(与代码基本一致;`/api/settings/info` 实际含 `models` 字段) |
| 用户指南 | `README.md` |
| 原 Node 后端(参照) | 已归档删除(历史版本存于代码历史,不在仓库内) |

---

## 14. 新模块速览

> **正文已迁出**(2026-09-16 文档整合):各模块的维护入口、职责与设计要点见 `docs/功能.md`。
> 本节原位保留**模块清单索引**,便于旧引用可寻。

| 模块 | 代码入口 | 现位置 |
|---|---|---|
| 万花筒契约 DSL(contracts) | `server-rs/src/contracts/` + `services/kaleido_state_service.rs` | `docs/功能.md` §变量与契约引擎 |
| 任务工作台(task) | `services/task_service/` + `services/task_engine/` | `docs/功能.md` §六模式任务引擎 |
| 上下文压缩(compaction) | `agents/engine/compaction.rs` | `docs/功能.md` §上下文工程与压缩 |
| 缓存感知压缩管线 | `services/cache_diagnostics.rs` + `api/diagnostics.rs` | `docs/功能.md` §上下文工程与压缩 |
| 跨会话记忆蒸馏 | `services/memory_service/` + `api/memory.rs` | `docs/功能.md` §记忆 |
| 技能渐进披露与子代理守卫 | `services/skill_service.rs` + `tools/agent_tools_agent.rs` | `docs/功能.md` §技能与 MCP |
| 可观测性与错误面收口 | `api/request_id.rs` + `utils/logging.rs` + `models/llm_error.rs` | `docs/功能.md` §可观测性与错误面 |

契约类细节(线格式、双模式设置字段、DB schema 版本纪律)见 `docs/契约.md` 与
`docs/契约-架构与数据.md`。
