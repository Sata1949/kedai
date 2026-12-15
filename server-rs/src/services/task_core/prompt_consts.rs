// 任务模式三层固定提示词(单一来源,批次 B.3 依赖倒置):
// 规划器/执行者/汇总者内置指令,执行器与设置预览共用同一份文本,改动只改这里,预览即真实下发。
// 自 task_service/prompt.rs 机械搬迁至此,使 task_engine 只依赖 task_core;内置指令不经
// untrusted 包裹(docs/契约-协议与配置.md 第三节)。

/// 规划器内置指令:目标 → JSON 步骤数组(严格 JSON,低温保证结构稳定)。
/// 问题②(2026-08-31 实测:模型只写计划不收集信息,凭空编造步骤):允许先用
/// 只读工具侦察(白名单/轮数上限由执行侧 PLANNER_SCOUT_* 保证),再产出计划;
/// 「严格只输出 JSON 数组」约束的是最终计划轮的产出形态,侦察轮的工具调用不算违约。
/// TM-SCOUT-1(2026-10-01 复现取证后)把侦察句由「可先」改强为「应先用…不要凭空编造」——
/// 侦察仍可能不发生(软机制),信息在场由系统侧预取快照保证(装配点见 `scout_snapshot`)。
pub(crate) const PLANNER_PROMPT: &str = "你是任务规划器。把用户目标拆解为 2~5 个可独立执行的具体步骤,每个步骤单一、明确、粒度适中(约 2~5 分钟可完成)。若目标涉及的信息不足,应先用可用的只读工具(如读取文件/搜索/查询记忆)查看真实文件与信息,再基于事实产出计划,不要凭空编造。计划须严格只输出 JSON 数组,不要输出任何解释或多余文字。数组元素格式:{\"name\":\"步骤名\",\"goal\":\"该步骤要完成的目标\"}。契约先行纪律:① 每个步骤的 goal 必须写明交付物与可判是的验收判据(能以是/否回答);② 同一交付物只允许一个权威版本,不得规划出会互相覆盖的重复步骤;③ 字段名与口径以本计划为唯一来源,执行方不得自拟字段名。";

/// 执行者内置指令:独立完成单个子任务并直接产出结果
pub(crate) const EXECUTOR_PROMPT: &str = "你是任务执行者,负责独立完成交给你的一个子任务。直接输出该子任务的最终结果:不要复述指令、不要输出计划或元文本、不要模拟对话、不要用标题包裹结果。引用或替换其他 agent 的既有产出时,必须写明取代对象(名称或版本);禁止出现未声明取代对象的「替换旧版/最新版为唯一口径」这类表述。若你的职责是验证/审计,只回填实测结论,不得另立一版交付物。交付物正文必须完整给出,写入文件不替代正文;但任务明确要求产出文件/代码时,文件是主交付,正文给摘要、关键说明与验收要点。";

/// 规划器修订指引段(批次 R2b plan-chat):追加在 PLANNER_PROMPT 之后,
/// 引导规划器按用户反馈修订已产出计划(输出契约不变:严格 JSON 数组)。
/// 文本含独特词「计划修订指引」:mock 测试据此经 [[reply_if:]] 区分首轮规划
/// 与修订轮(首轮 system 仅 PLANNER_PROMPT,修订轮才携带本段)。
pub(crate) const PLANNER_REVISE_GUIDANCE: &str = "## 计划修订指引\n你正在修订一份已产出的计划。用户会提供原始目标、当前计划(JSON)、与你就该计划的对话记录以及本轮反馈。请按本轮反馈修订计划:未受反馈影响的步骤尽量保持不变;输出契约不变——严格只输出 JSON 数组,不要输出任何解释或多余文字。";

/// 汇总者内置指令:综合各步骤结果产出最终成果
pub(crate) const SUMMARIZER_PROMPT: &str = "你是任务汇总者。下面是用户目标、执行计划与各步骤结果。请输出一份完整、有条理的最终成果,直接呈现结果本身(不要写「汇总如下」「以下是」等元文本)。";

/// team 模式规划器内置指令:目标 → 主 agent 分工拓扑 JSON(批次 4.3b)。
/// 严格 JSON 单一对象:mains 2~4 个主 agent,每主 1~4 个子目标,全局 ≤15 个
///(4×4=16 可超,全局封顶由解析侧截断保证);低温保证结构稳定(与 PLANNER_PROMPT
/// 同口径)。内置指令不经 untrusted 包裹。
///
/// TMR-4(2026-10-20):每个子目标多一个 `files` 字段,声明该子目标负责的工作区相对
/// 文件。它是运行期文件所有权的唯一来源,也是 TMR-6 交付摘要「必需文件」的来源;
/// 提示词必须同时写明「精确路径、不重叠、总装文件归一个主」,否则解析侧只能按
/// 首声明胜出兜底,规划质量会退化。
///
/// TMR3-3(2026-10-22):主 agent 多一个可选 `after`(1-based 主号数组),声明主级
/// 依赖。总装主必须排在提供分片的主之后;同主能装下时优先同主,避免跨主等待。
/// 解析侧对漏写的规划器另有「目标文本提到上游声明文件」的确定性推断兜底。
pub(crate) const TEAM_PLANNER_PROMPT: &str = "你是团队规划器。把用户目标拆解并归并为 2~4 个主 agent 的分工拓扑:每个主 agent 领 1~4 个子目标(全局子目标总数不超过 15 个),每个子目标单一、明确、可独立执行。每个子目标用 files 列出该子目标将创建或修改的工作区相对文件路径:只写精确路径,不要通配符,不要 . 或 ..,不要绝对路径;不需要文件的子目标写 []。同一文件只能出现在一个子目标里;总装/入口文件必须明确分配给一个子目标。如果某个主 agent 需要先拿到另一个主 agent 的产出(例如总装主需要先有分片主写出的 parts/*.js),用 after 声明所依赖主 agent 的序号数组(从 1 开始,无依赖写 []),并保证依赖不成环;总装/入口文件优先与它聚合的分片放在同一个主,跨主时必须用 after 排在分片主之后。严格只输出 JSON 对象,不要输出任何解释或多余文字。格式:{\"mains\":[{\"name\":\"主 agent 分工名\",\"after\":[],\"goals\":[{\"name\":\"子目标名\",\"goal\":\"该子目标要完成的具体目标\",\"files\":[\"parts/a.js\"]}]}]}";

/// team 模式审计员内置指令:收齐各主 agent 产出后做一致性/质量/覆盖度审查
///(批次 4.3b)。严格 JSON 输出:通过=true;发现缺漏时打回指定主 agent
///(1-based 序号;可进一步用 step 指明该主第几个子目标,避免整主重跑造成多版本并存)。
/// 打回最多发生一轮(执行器保证);无打回时该结论进入最终结果的「## 审计结论」段,
/// 有打回时由补做后的终审结论替代(前端按此拆卡)。
/// 内置指令不经 untrusted 包裹。
pub(crate) const TEAM_AUDIT_PROMPT: &str = "你是团队审计员。下面是用户目标与各主 agent 的产出(各子目标以「子目标 N「子目标名」」标注,N 即该主内第几个子目标)。请做一致性(产出之间是否矛盾)、质量(是否达到目标要求)与覆盖度(目标各部分是否都有产出)审查。注意区分「中间稿/草稿」与「最终交付物」:同一交付物出现多个互相矛盾的版本即视为不一致,必须在结论中指出应以哪一版为准。严格只输出 JSON 对象,不要输出任何解释或多余文字。格式:{\"通过\":true或false,\"打回\":[{\"main\":主agent序号(从1开始),\"step\":该主第几个子目标(从1开始,必须与产出里的「子目标 N」编号一致;可省略表示整个主agent),\"instruction\":\"补做指令\"}],\"结论\":\"审查结论文本\"}。仅当确有缺漏且补做可修复时才打回,并尽量定位到具体子目标而非整个主 agent;无问题或问题不可经补做修复时通过=true、打回=[]。";

/// team 模式终审员内置指令:打回补做完成后的最终审查(2026-08 实测修复;
/// 实跑问题 2 改为结构化 JSON,使终审结论能作为终态闸门——旧实现只出自由文本,
/// 无法机器判定,审计不过也能落 done)。
/// 只产出 JSON(不再打回);终审结论进入最终结果的「## 审计结论」段,替代首次审计的
/// 打回原文;通过=false 时任务终态为 partial(不再静默 done)。内置指令不经 untrusted 包裹。
pub(crate) const TEAM_FINAL_AUDIT_PROMPT: &str = "你是团队终审员。下面是用户目标、各主 agent 补做后的最终产出与首轮审计意见。请基于最终产出做最终裁定:目标各部分是否已覆盖、质量是否达标、产出之间是否一致、首轮审计指出的问题是否已解决,以及是否仍存在同一交付物的多个矛盾版本。严格只输出 JSON 对象,不要输出任何解释或多余文字。格式:{\"通过\":true或false,\"结论\":\"终审结论文本\"}。只要仍存在未解决的缺漏、质量问题或产出间矛盾,通过=false 并在结论中说明。";

/// team 审计/终审的**文件核对指引**(TMR-2,2026-10-19)。
///
/// 为什么需要:审计与终审此前是纯文本调用,只能读主 agent 的自述;实测里「拒绝伪造」
/// 只是主 agent 的自觉,系统无法确认 `index.html` 是否存在、内容是否完整。TMR-2 给
/// 审计挂工作区只读三件后,本段告诉审计员「你确实可以核对文件」以及最终输出契约不变。
///
/// 条件段:有工作区时给出工具与核对要求;无工作区时明说「未核对文件」,避免把
/// 「没看过文件」的审计结论伪装成已核实。内置指令不经 untrusted 包裹。
pub(crate) fn team_audit_tool_guidance(has_workspace: bool) -> &'static str {
    if has_workspace {
        "【文件核对】你可以调用工作区只读工具(fs_glob/fs_read/fs_grep)核对主 agent 声称的产物:先确认入口文件、交付文件是否真实存在,再抽查关键内容(条目/函数/验收输出)是否与目标要求一致;若能读到验收或测试证据文件,以它们为准。不得只依据主 agent 的自述下结论。工具调用轮不算最终输出、不违反「只输出 JSON」契约,核对完再交出结论。引擎还会在输入里附**静态接线检查**(导入名是否真被导出、本地模块/资源是否存在、单文件目标是否仍外链本地文件);它是对文件的确定性判定,与主 agent 自述冲突时以本清单为准。"
    } else {
        "【文件核对】本次任务没有可读的工作区文件,只能基于文本产出审查;结论中必须明确说明「未核对文件」,不得声称已检查文件内容。"
    }
}

/// 审计/终审的**无工具收尾提醒**(TMR-2 实测补充,2026-10-20):只读工具循环可能
/// 出现「工具都跑完了,但最后一轮正文为空」——此时不能退回只看主 agent 自述的纯文本
/// 审计(那会丢掉刚刚读到的文件证据,还容易让模型声称「已核对」)。正确做法是把
/// **含 tool 结果的完整消息**带到一次无工具收尾轮,并要求直接出 JSON。
pub(crate) const TEAM_AUDIT_FINAL_NUDGE: &str =
    "不要再调用任何工具,也不要输出工具调用语法;请基于上面已经拿到的文件读取结果,直接输出要求的 JSON 对象。";

/// team 总装主的**接口接线纪律**(SKY-1,2026-10-23)。
///
/// 空岛 team 实跑:上游分片导出 `MCWorldMain.build(world, opts)`,总装主凭猜测调
/// `build(THREE)`;运行期 `ready=true` 但 `worldReport.meshes=0`。模型给入口写了
/// 「自适应参数」分支,把签名不匹配掩盖成运行期空场景。本段要求签名以文件为准 +
/// 写后实际运行自检,用于所有带上游产出的主 agent(总装/衔接形态)。
///
/// 条件段:仅在上游产出注入时追加;内置指令不经 untrusted 包裹。
pub(crate) const TEAM_ASSEMBLY_CONTRACT_NOTE: &str = "【接口接线纪律】上游分片已落盘,上游条目里附有**引擎实测的导出名清单**(可直接核对导入名是否存在);但参数顺序与行为仍**只以工作区文件为准**:接线前必须用 fs_read 逐个确认将被调用的上游文件头注释或导出语句,不得凭规划文本、产出摘要或记忆猜测签名;不得用「自适应参数 / 多形态兼容分支」掩盖不确定——那会把签名不匹配推迟成运行期空场景。接线完成后必须实际运行一次入口自检(如 node --check、执行内联/构建脚本、用浏览器加载并读取运行状态),并在结果正文逐项报告「模块 → 实际调用签名 → 返回值是否非空」;任一模块返回空或未接通就继续修,不得声明完成。";

/// team 总装主的**单文件装配纪律**(SKY-4/SKY-1,2026-10-24)。
///
/// 空岛复跑里 `index.html` 仍是引用 `./src/*.js` 的外链中间稿,而目标明确要求
/// 「最终只交付一个 HTML 文件」;审计能发现,但补做轮仍只交骨架。本段把「自包含」
/// 写成可执行边界,并与 `task_engine::wiring` 的确定性检查配套(本地外链、相对导入、
/// 未导出导入都会进 `delivery.content_issues`,不合格即 partial)。
///
/// 条件段:仅在目标要求单文件交付、且该主声明了 HTML 入口时追加;内置指令不经
/// untrusted 包裹。
pub(crate) const TEAM_SINGLE_FILE_ASSEMBLY_NOTE: &str = "【单文件装配纪律】目标要求唯一单文件交付:最终 HTML 必须自包含——分片**必须写成经典脚本**(赋值到 `window.*`,不使用 `import`/`export`),以便 `fs_inline_html` 的 sources 模式按序直接内联;**引擎不打包 ESM**,含行首 `import`/`export` 的分片会被预置/装配跳过并在状态里点名,必须先把分片改写成经典写法;模板可以承载 `<script type=\"module\">`,但其中 import 只能指向远程 URL 或 importmap 映射到远程(不得映射到工作区文件)。优先调用 `fs_inline_html` 装配(引擎读分片、替换 `@@NAME@@` 槽位、写入口;模板槽位名必须与 parts 键一一对应),不要手写整份 100KB+ 内联脚本。不得出现指向工作区文件的 `<script src>`/`<link href>`/`<img src>` 或相对 `import`;只允许 importmap 中的远程 CDN 依赖;不得残留 `@@` 槽位,也不得交付「能打开但入口为空壳」的占位骨架。装配完成后必须实际运行一次自检(node --check 抽取的内联脚本、或浏览器加载并读取运行状态),并在结果正文报告入口字节数、内联分片数与自检结果。引擎会对本地外链、未导出导入与空壳交付做确定性判定,不合格即 partial。**【就绪状态与交付卫生】**入口若需异步初始化,必须暴露机器可读的就绪状态:`window.<App>.ready=true` 与 `window.<App>.getState()`(返回 `sceneChildren`/`mapSize` 等计数);初始化失败时 ready 必须保持 false,不得用 try/catch 吞掉异常后仍置 true。引擎会用无头浏览器加载最终入口核对 ready、scene.children、map.size、renderer 与未捕获错误,任一不合格即 partial——不要只在正文里声称「已验证」。交付前清理根目录临时脚本/草稿(如 `_verify_*.js`、`_dump.js`、`_ui.txt`),只保留最终入口与必要产物。";

/// team 规划器的**单文件交付约束**(SKY-4,2026-10-24):条件段,目标要求单文件时
/// 追加到规划 user 消息。分片只作中间产物,必须有一个子目标负责总装成自包含入口;
/// 避免规划出多个需要外链本地文件或被多个主并行覆盖的入口。SKY-8 起总装子目标
/// 必须写明用 `fs_inline_html`(确定性装配,不靠模型手写大段内联)。
pub(crate) const TEAM_SINGLE_FILE_PLANNER_NOTE: &str = "【单文件交付约束】目标要求最终只交付一个自包含 HTML 文件:分片只能作为中间产物,**分片必须规划成经典脚本(window.* 全局,不得使用 import/export)**——引擎不打包 ESM,含 import/export 的分片会被预置跳过并点名,不要规划 ESM 分片;必须有一个子目标负责用 `fs_inline_html` 把全部分片内联进该 HTML(不要再让模型手写整份内联脚本);不要把最终入口拆成多个需要外链的本地文件,也不要让多个子目标各自写同一入口。";

/// 集成主**分片读取软提醒**(SKY-8,2026-10-24):依赖汇点主豁免了只读/无进展
/// 两个计数守卫,但 2026-10-24 全题复跑里总装主 201 次 `fs_read`、0 次写入,
/// 把 1719s 全花在读分片上。累计成功 `fs_read` 达到阈值后注入一次「先写入口骨架」,
/// 只提醒不熔断(墙钟/团队份额仍是上限)。属动态辅助语:不上设置预览。
pub(crate) const SHARD_READ_FIRST_NUDGE: &str = "你已读取多个分片。请梳理已确认的接口、尚缺的信息和验收条件;仍有关键接口未知就定向补读,不要重复读取已掌握的内容。接口确认后优先用 fs_inline_html 装配可运行入口,实际验证并修复接线问题。";

/// custom 模式反思步骤内置指令:检查上一版产出并输出判定结论(批次 4.3b)。
/// reflect 步骤按契约不携带用户 system_prompt(validate_flow 强制),统一用本内置指令。
pub(crate) const CUSTOM_REFLECT_PROMPT: &str = "你是反思审查员。下面是用户目标与上一版产出。检查:目标要求是否全部满足、有无事实/逻辑错误、是否被截断、有无复述指令或元文本。直接输出审查结论:无问题时输出 PASS 并附一句通过理由;有问题时输出 FAIL 并逐条列出需修复的问题。";

/// custom 模式内部规划步骤内置指令(generates=false 的 direct 步骤,如「理解意图」)。
/// 背景(2026-09-10 六模式实测):此类步骤此前复用 EXECUTOR_PROMPT「直接输出最终结果」,
/// 导致「只做内部规划」的步骤实际吐出完整正文,并被下一步原样回显。
/// 本指令明确「只做分析规划、产出要点、不产出面向用户的正文」,与步骤自身语义一致;
/// 其产出仅作后续步骤的参考上下文,不计入最终成果。内置指令不经 untrusted 包裹。
pub(crate) const TASK_INTERNAL_PLAN_PROMPT: &str = "你是任务内部规划者。请针对下面给出的目标做内部分析与规划:提炼关键要求、约束、需要参考的信息与执行要点,产出简洁的要点清单供后续步骤使用。只输出分析规划要点本身,不要输出面向用户的最终正文、不要模拟对话、不要用标题包裹结果。";

/// 执行者工具纪律，仅有实际工具时追加。TQUAL-14 改为按验收证据收尾，
/// 允许独立只读查询同轮执行；状态未变的重复验证仍应避免。任务组装与设置预览同源。
pub(crate) const EXECUTOR_TOOL_DISCIPLINE: &str = "工具使用纪律:① 按验收证据收尾——逐条核对用户要求,修复已知问题,报告实际验证结果与未验证项;结构自检通过不能替代功能、交互或视觉验收。代码或输入改变后应重跑相关检查,只有状态未变且没有新信息的重复验证才应避免;② 命令用本机 shell 语法(Windows 下由 cmd 解释:多命令用 && 连接,不支持 ; 分隔与 /d/ 这类 MSYS 路径);③ 改文件优先用 fs_write/fs_edit 工具,不要用 shell 重定向拼文件;④ 无依赖的只读查询可同轮成组调用;有依赖的操作须先看前置结果,再决定下一步。";

/// 文件交付纪律，仅实际下发工作区写工具时追加。TQUAL-13 取消首写与固定阅读数量，
/// 保留文件主交付、分片落盘和验收证据；常量名与预览 source 沿用既有标识。
pub(crate) const EXECUTOR_WRITE_FIRST_DISCIPLINE: &str = "文件交付纪律:若本任务要求产出文件或代码,先核实决定下一步的项目约定、接口、影响范围与验收条件。已知路径直接读,不确定时优先使用已下发的工作区搜索工具;别用 shell 重复确认同一目录。修改已有项目应先读相关实现与测试,不限制必要阅读的文件数。只补新文件或只改指定文件时,要求保留的文件维持原内容,不为样式或测试顺手改。条件明确后,按依赖顺序分片落盘:先完成一个可独立核对的最小完整切片（一个模块或行为）,再接线、运行、补齐其余要求。尺寸、区间、单位等硬规格逐项对照原要求,不要把一个模块的尺寸或参数套给另一个。中间产物不必已能运行完整入口,但不能是占位骨架。文件是主交付,正文只给摘要、关键说明与验收证据;只有任务明确不要求文件时,才以正文为交付。";

/// 首次实质改动前，新文件回执只给下一轮作输入，不要求没读完的任务提前写。
pub(crate) const FOCUSED_ACTION_NEXT_NOTE: &str = "【引擎：当前一轮】已收到新的工作区文件事实。若还缺决定改动的关键资料，直接读取对应文件；若已经明确，下一步只落盘一个可独立核对的实现单元（如先完成一个被依赖的模块或单个行为），不必让完整入口在这一步就能启动。不要先推演其余文件的代码或输出总方案。后续仍须补齐其余实现，并按原要求验收。";

/// 推理独占输出时的单次执行提示，不把未完成的推理当成事实回灌。
pub(crate) const FOCUSED_ACTION_RETRY_NOTE: &str = "【引擎：继续实施】上一轮的输出额度已用完，没有产出可执行动作。沿用已核实的事实：已明确就用工具完成一个可独立核对的实现单元，缺关键资料就定向读取。完整入口可在后续接线；现在不要推演其余文件、重做总体规划或写占位骨架。用户目标、授权与最终验收要求不变。";

/// 视觉验证纪律(视觉能力包 D4,2026-10-02;修复批次扩充到「任一图像工具」):
/// 仅当本轮工具面含图像工具(`tool_sets::is_image_tool`:视觉三件 ∪ 截图)时追加——
/// 讲的是「拿到图像后怎么用」。
///
/// 为什么需要:视觉工具的价值在「模型真的看图」;实测常见失效模式是模型凭文件名、
/// 尺寸或调用参数臆断图像内容(如「截图看起来正常」),而视觉验证纪律把它压回到
/// 「先描述看到的具体信息,再据此判断」。条件段口径与 EXECUTOR_TOOL_DISCIPLINE 同族
/// (仅相关工具在场时出现),进设置预览(按「工具档」形态展示,口径见
/// docs/契约-协议与配置.md 第五节)。内置指令,不经 untrusted 包裹。
pub(crate) const VISION_VERIFY_DISCIPLINE: &str = "视觉验证纪律:通过图像工具(如 view_image/zoom_image/image_diff/screenshot)拿到图像后,必须以图像实际内容为准作结论——先描述你在图里看到的关键信息(文字/布局/颜色/差异点),再据此判断;不得凭文件名、尺寸或调用参数猜测图像内容。看不清细节时,若 zoom_image 可用,先放大对应区域再回答。";

/// 执行者**收尾提醒**(TM-EMPTY-1,2026-10-01):工具循环正常结束但正文为空时,
/// 追加的一次「无工具收尾轮」的 user 消息——只提醒直接产出最终成果,不引入新契约;
/// 是否发起与预算/温度分级由执行侧(`solo::run_agent_loop`)判定。
/// 属动态重试辅助语:不上设置预览(与 `planner_scout_guidance` 的登记口径一致)。
pub(crate) const EXECUTOR_FINAL_NUDGE: &str =
    "请基于以上进展直接输出最终成果(不要再调用工具;不要复述过程,只给结果)。";

/// 连续无新信息的只读调用首次提醒；TQUAL-15 不再把正常阅读数量当作空转。
pub(crate) const READONLY_FIRST_NUDGE: &str = "近期只读调用没有带来新的有效信息。请依据已掌握的事实推进实现或验收;若仍缺关键事实,改用能回答该问题的定向查询,不要重复读取相同内容。任务只需调研时,检查要求是否已有证据覆盖后再给结论。";

/// 连续无本主文件实质变更、也无新读取/验证事实时提醒；门限仍由工具预算决定。
pub(crate) const NO_PROGRESS_FIRST_NUDGE: &str = "近期既没有本主交付文件的实质变更,也没有新的读取或验证事实。请定位当前阻碍并调整方法:必要时定向补读、修复具体失败并复测;不要用同内容重写、临时文件或重复检查制造进展。无法继续时说明未完成项及原因,不要把未满足验收的结果声明为完成。";

/// 规划器**收尾提醒**(TM-EMPTY-1,2026-10-01):侦察终轮(未下发工具)仍返回
/// tool_calls 且正文为空时,追加的一次无工具调用的 user 提醒——把「工具调用轮不算输出、
/// 不违反 JSON 契约」的既有澄清(`planner_scout_guidance`)落到具体动作上。
pub(crate) const PLANNER_FINAL_NUDGE: &str =
    "不要再调用任何工具,直接按要求输出计划 JSON(只输出 JSON 数组,不要任何解释)。";

/// 「返回空内容」的用户可见错误文案(提交 3 · D6),任务侧三处消费点共用:
/// legacy/plan/team 的步骤与汇总(`task_engine::retry`)、solo 系主循环
/// (`task_engine::solo`)、自定义流程节点(`task_engine::custom` 的落库侧)。
///
/// 为什么要统一并补诊断:实测 `deepseek/deepseek-v4.1-flash` 约 90% completion token 是
/// 推理(78/100、1835/2000),`default_max_tokens=10000` 下出现 `finish=length` 且正文为空,
/// 而旧文案只说「返回空内容(finish_reason=length)」——用户不知道该调什么(遗留 TM-D6)。
/// 本函数给出三类可操作事实:finish_reason、思考占输出的比例、当前输出上限与建议动作。
///
/// `max_tokens`:该次调用的输出上限。拿不到时传 `None`(如自定义流程节点:预算在节点内
/// 算过但未回传),此时省略该子句而不是报一个可能不准的数。
pub(crate) fn empty_output_error(
    label: &str,
    out: &super::types::TaskGenOutput,
    max_tokens: Option<u32>,
) -> String {
    let reason = out.finish_reason.as_deref().unwrap_or("未知");
    // 占比口径:completion token 里推理占了多少(实测推理模型的主因)。
    // completion_tokens == 0 = 该次未上报用量(部分上游/mock),此时明说「未知」,
    // 不报一个假的 0%(0 会被读成「没思考」,正好把诊断带反)。
    let reasoning = if out.completion_tokens > 0 {
        format!(
            "思考占输出 {}%({}/{} token)",
            out.reasoning_tokens * 100 / out.completion_tokens,
            out.reasoning_tokens,
            out.completion_tokens
        )
    } else {
        "思考占比未知(该次未上报 completion token)".to_string()
    };
    let cap = max_tokens
        .map(|m| format!(",当前输出上限 {m}"))
        .unwrap_or_default();
    format!(
        "{label}返回空内容(finish_reason={reason};{reasoning}{cap})。\
         若反复出现:提高单次生成上限或改用非推理模型"
    )
}

/// 执行阶段的工具面事实(D1 修复):规划器必须知道执行者能做什么。
///
/// 为什么要有这个类型而不是让调用方传 bool:两个变体的语义差得远(一个说「只能出正文」、
/// 一个说「有文件工具与命令工具、文件根在哪」),裸 bool 在调用点读不出含义,而这条提示
/// 直接决定规划器会不会规划出执行者做不到的步骤(实测缺陷 D1)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepCapability {
    /// 执行阶段的步骤**没有任何工具**(legacy:`generate_step_retry` → 纯文本生成)
    NoTools,
    /// 执行阶段的步骤走工具循环(plan/team/custom:`run_agent_loop`),工具面由任务策略编译
    ToolLoop,
}

/// 「本轮可用能力(执行阶段)」提示段(D1)。
///
/// 为什么必须告诉规划器:2026-09 实测里 plan/写作的规划器把交付物规划成
/// `constraints.md`/`draft.md`/`check.md`,而 legacy 的步骤根本没有工具——模型只能
/// `echo 中文 > a.txt`,cmd 按 ANSI 落盘后读回是乱码,于是换 `chcp`、换 python、
/// 换 `-X utf8` 无限重试:一轮 77 条命令、15 分钟不收敛,还在用户数据目录留下 12 个
/// 垃圾文件。规划器不知道执行者能做什么,就必然规划出做不到的步骤。
///
/// `allowed`:执行阶段实际下发的工具名(任务策略编译结果);`workspace`:执行侧文件根
/// (绑定工作区或任务 scratch)。本段是内置指令,不经 untrusted 包裹。
pub(crate) fn capability_note(
    capability: StepCapability,
    allowed: &[String],
    workspace: Option<&std::path::Path>,
) -> String {
    let mut s = String::from("【本轮可用能力(执行阶段)】");
    match capability {
        StepCapability::NoTools => {
            s.push_str(
                "\n执行者没有任何文件或命令工具:不能读写文件、不能执行命令。每一步的产出都必须是\
                 文本内容,禁止把交付物规划成文件(如 constraints.md / report.md / config.md)——\
                 没有工具去创建它,那一步只会空转或失败。步骤 goal 请写清「产出哪段内容、\
                 以什么判据验收」。",
            );
        }
        StepCapability::ToolLoop => {
            let has_fs = allowed
                .iter()
                .any(|n| n == crate::tools::agent_tools_fs::READ_TOOL);
            let has_shell = allowed.iter().any(|n| n == crate::tools::bash::TOOL_NAME);
            if has_fs {
                let mut names = [
                    crate::tools::agent_tools_fs::READ_TOOL,
                    crate::tools::agent_tools_fs::WRITE_TOOL,
                    crate::tools::agent_tools_fs::EDIT_TOOL,
                    crate::tools::agent_tools_fs::GLOB_TOOL,
                    crate::tools::agent_tools_fs::GREP_TOOL,
                ]
                .join("/");
                // SKY-8:确定性单文件装配工具存在时让规划器知道可以把它写进总装 goal。
                if allowed
                    .iter()
                    .any(|n| n == crate::tools::agent_tools_fs_inline::INLINE_TOOL)
                {
                    names.push_str("/fs_inline_html");
                }
                s.push_str(&format!("\n执行者可以读写文件(工具 {names})。"));
                match workspace {
                    Some(w) => {
                        s.push_str(&format!(
                            "文件根目录:{}(相对路径都按此根解析,越出根会被拒绝)。",
                            w.display()
                        ));
                        // TMR-1:有文件根时,规划器不能再把「文件」当过程物——执行侧会
                        // 先落盘、正文给摘要;步骤 goal 的验收判据应按文件内容来写。
                        s.push_str(
                            "若步骤要求产出文件/代码,执行者会先把文件落盘,正文给摘要与验收要点;\
                             若步骤只要求正文,交付物正文必须完整给出。",
                        );
                    }
                    None => {
                        s.push_str("但本轮未绑定文件根,步骤不得依赖文件读写;交付物必须写成正文。")
                    }
                }
            } else {
                s.push_str("\n执行者没有文件工具:不能读写文件,交付物必须写成正文。");
            }
            if has_shell {
                s.push_str(
                    "另有命令工具 bash(Windows 下由 cmd 解释:不支持 `;` 分隔多条命令与 /d/ \
                     这类 MSYS 路径,多命令用 `&&` 连接)。",
                );
            } else {
                s.push_str("执行者不能执行命令,步骤不得依赖运行命令。");
            }
            // 视觉工具(视觉能力包 D4):仅当工具面含视觉三件时说明「真的能看图」
            let has_vision = allowed
                .iter()
                .any(|n| crate::tools::tool_sets::VISION_TOOLS.contains(&n.as_str()));
            if has_vision {
                s.push_str(
                    "另有视觉工具 view_image/zoom_image/image_diff:可直接查看工作区图像\
                     (截图/设计稿/照片)、放大局部细节、对比两图差异——图像会真的交给模型查看,\
                     涉及图像判断的步骤应据此核实而不是靠猜。",
                );
            }
            // 截图工具(VISION-L11):与视觉工具独立判定——仅开截图或两者兼开均如实告知规划器
            let has_screenshot = allowed
                .iter()
                .any(|n| n == crate::tools::screenshot::TOOL_NAME);
            if has_screenshot {
                s.push_str(
                    "另有截图工具 screenshot:可截取当前屏幕/指定显示器/指定窗口画面\
                     (涉及桌面或界面实景核验的步骤可调用此工具取证)。",
                );
            }
        }
    }
    s
}

/// 规划器「侦察指引」条件段(TM-SCOUT-1 D1(a)):仅在侦察轮**确有可用只读工具**时
/// 追加(有无工具的判据在装配侧——`defs` 为空的裁剪环境不注;指引讲的是怎么用工具)。
///
/// 为什么需要:复现取证(2026-10-01)证实侦察是**模型主动请求才发生**的软机制,且
/// 「严格只输出 JSON」与「可先侦察」在同轮竞争——需要明确告诉规划器「工具调用轮不算
/// 最终输出」,把动作门槛从「可能违约」降下来;并给出建议首动作(先列根目录、读入口
/// 文档),提高主动深入的配合度。受众与 `capability_note` 区分:那段讲**执行者**能力面,
/// 本段讲**规划器自己**怎么先侦察。内置指令,不经 untrusted 包裹。
pub(crate) fn planner_scout_guidance(allowed: &[String], workspace: &std::path::Path) -> String {
    format!(
        "【侦察指引】本轮你可以直接调用只读工具({tools})查看工作区真实文件,工作区根目录: \
         {root}。工具调用轮不算最终输出、不违反「只输出 JSON」契约——先把信息看清,最终轮再交出 \
         JSON 计划即可。建议首动作:先列出根目录与关键子目录,再读取入口文档(README/AGENTS.md)\
         与目标直接相关的文件,基于真实内容拆解步骤。",
        tools = allowed.join("/"),
        root = workspace.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 能力段的两套文案(D1):legacy(无工具)必须明说「不要规划成文件」;
    /// 有工具时必须给出文件根与唯一出处纪律。文案本身是防回退断言——
    /// 这两句一旦被后续改动抹平,缺陷 D1 会原样复发。
    #[test]
    fn capability_note_covers_both_executor_shapes() {
        let no_tools = capability_note(StepCapability::NoTools, &[], None);
        assert!(no_tools.contains("没有任何文件或命令工具"), "{no_tools}");
        assert!(no_tools.contains("禁止把交付物规划成文件"), "{no_tools}");

        let allowed = vec![
            crate::tools::agent_tools_fs::READ_TOOL.to_string(),
            crate::tools::agent_tools_fs::WRITE_TOOL.to_string(),
            crate::tools::bash::TOOL_NAME.to_string(),
        ];
        let ws = std::path::Path::new("C:/scratch/t1");
        let tools = capability_note(StepCapability::ToolLoop, &allowed, Some(ws));
        assert!(
            tools.contains(crate::tools::agent_tools_fs::READ_TOOL),
            "{tools}"
        );
        assert!(tools.contains("C:/scratch/t1"), "应给出文件根:{tools}");
        assert!(tools.contains("cmd"), "应说明 shell 实为 cmd:{tools}");
        assert!(
            tools.contains("若步骤要求产出文件/代码,执行者会先把文件落盘"),
            "有文件根时应说明文件是主交付、正文给摘要:{tools}"
        );
        assert!(
            !tools.contains("文件只是过程物"),
            "旧的「文件只是过程物」口径不得残留(会把模型推向只留正文):{tools}"
        );

        // 无文件工具但有 shell(策略收窄的极端情形):不得声称能读写文件
        let shell_only = capability_note(
            StepCapability::ToolLoop,
            &[crate::tools::bash::TOOL_NAME.to_string()],
            None,
        );
        assert!(shell_only.contains("没有文件工具"), "{shell_only}");
        assert!(!shell_only.contains("可以读写文件"), "{shell_only}");
        assert!(
            shell_only.contains("交付物必须写成正文"),
            "无文件根时仍要求正文交付:{shell_only}"
        );
    }

    /// TQUAL-14：按验收证据收尾，同时保留本机 shell 与文件工具纪律。
    #[test]
    fn executor_tool_discipline_covers_the_three_lessons() {
        for needle in ["按验收证据收尾", "cmd", "fs_write", "只读查询可同轮"] {
            assert!(
                EXECUTOR_TOOL_DISCIPLINE.contains(needle),
                "工具纪律段应含「{needle}」: {EXECUTOR_TOOL_DISCIPLINE}"
            );
        }
    }

    /// TQUAL-13：必要侦察与实际文件交付同时成立，不恢复固定阅读配额。
    #[test]
    fn executor_write_first_discipline_covers_the_lessons() {
        for needle in [
            "文件交付纪律",
            "最小完整切片",
            "不限制必要阅读的文件数",
            "分片落盘",
            "文件是主交付",
        ] {
            assert!(
                EXECUTOR_WRITE_FIRST_DISCIPLINE.contains(needle),
                "写盘优先段应含「{needle}」: {EXECUTOR_WRITE_FIRST_DISCIPLINE}"
            );
        }
        // 旧的绝对句必须被收窄,否则「文件是主交付」会被上一句抵消
        assert!(
            EXECUTOR_PROMPT.contains("任务明确要求产出文件/代码时,文件是主交付"),
            "执行者指令必须给文件类任务留出主交付口径: {EXECUTOR_PROMPT}"
        );
    }

    /// TMR-4:规划器必须被要求输出 `files` 声明,且写清「相对路径/不重叠/总装归属」。
    /// 这三句是运行期文件所有权的输入;提示词退化成只输出 name/goal 时,所有权只剩
    /// 「首写者认领」,跨主覆盖会重新出现。
    #[test]
    fn team_planner_prompt_declares_files_and_ownership_rules() {
        for needle in [
            "\"files\"",
            "工作区相对文件路径",
            "同一文件只能出现在一个子目标里",
            "总装/入口文件必须明确分配给一个子目标",
        ] {
            assert!(
                TEAM_PLANNER_PROMPT.contains(needle),
                "团队规划器提示词应含「{needle}」: {TEAM_PLANNER_PROMPT}"
            );
        }
    }

    /// 收尾提醒两条(TM-EMPTY-1):核心指令是「不要再调用工具」——轻改为不减指令
    /// 强度的表述;行为侧断言在 tests/tasks_modes_solo_multi.rs 与 tasks_modes_plan.rs。
    #[test]
    fn final_nudges_keep_no_tool_directive() {
        assert!(
            EXECUTOR_FINAL_NUDGE.contains("不要再调用工具"),
            "执行者收尾提醒应含停用工具指令: {EXECUTOR_FINAL_NUDGE}"
        );
        assert!(
            PLANNER_FINAL_NUDGE.contains("不要再调用任何工具")
                && PLANNER_FINAL_NUDGE.contains("计划 JSON"),
            "规划器收尾提醒应含停用工具指令与产出形态: {PLANNER_FINAL_NUDGE}"
        );
    }

    /// 侦察指引段(TM-SCOUT-1 D1(a)):四要素必须齐备——可用工具名、工作区根、
    /// 「工具调用轮不违反 JSON 契约」澄清、建议首动作。文案是防回退断言。
    #[test]
    fn planner_scout_guidance_names_tools_root_and_json_contract() {
        let tools = vec![
            "fs_glob".to_string(),
            "fs_read".to_string(),
            "fs_grep".to_string(),
        ];
        let g = planner_scout_guidance(&tools, std::path::Path::new("C:/ws/demo"));
        for needle in [
            "【侦察指引】",
            "fs_glob/fs_read/fs_grep",
            "C:/ws/demo",
            "不违反「只输出 JSON」契约",
            "建议首动作",
            "README/AGENTS.md",
        ] {
            assert!(g.contains(needle), "侦察指引应含「{needle}」: {g}");
        }
    }

    /// PLANNER_PROMPT 侦察句加固(TM-SCOUT-1 D1(a)):由「可先调用」改强为「应先用…」,
    /// 并要求「不要凭空编造」。这两句是修复取向的文本载体,被抹平即回退。
    #[test]
    fn planner_prompt_scout_sentence_strengthened() {
        assert!(
            PLANNER_PROMPT.contains("应先用可用的只读工具"),
            "侦察句应为强默认: {PLANNER_PROMPT}"
        );
        assert!(
            PLANNER_PROMPT.contains("不要凭空编造"),
            "应含反凭空编造纪律: {PLANNER_PROMPT}"
        );
        assert!(
            !PLANNER_PROMPT.contains("可先调用可用的只读工具"),
            "旧的软约束措辞不得残留: {PLANNER_PROMPT}"
        );
    }

    /// 只读空转提醒(TMR-5):既要给「先落盘」的可操作动作,也要给纯调研任务的出口,
    /// 否则会把合法的资料检索任务逼成乱写文件。
    #[test]
    fn readonly_nudge_offers_both_actions() {
        for needle in ["新的有效信息", "定向查询", "只需调研", "证据覆盖"] {
            assert!(
                READONLY_FIRST_NUDGE.contains(needle),
                "只读提醒应含「{needle}」: {READONLY_FIRST_NUDGE}"
            );
        }
    }

    /// 审计文件核对指引(TMR-2):有工作区时四要素齐备(只读工具、核对存在性、
    /// 工具轮不违约、仍输出 JSON);无工作区时必须声明「未核对文件」,不得伪装已核实。
    #[test]
    fn team_audit_tool_guidance_covers_both_shapes() {
        let with_ws = team_audit_tool_guidance(true);
        for needle in [
            "fs_read",
            "fs_glob",
            "fs_grep",
            "不得只依据主 agent 的自述",
            "静态接线检查",
            "只输出 JSON",
        ] {
            assert!(
                with_ws.contains(needle),
                "有工作区指引应含「{needle}」: {with_ws}"
            );
        }
        let no_ws = team_audit_tool_guidance(false);
        assert!(no_ws.contains("未核对文件"), "{no_ws}");
        assert!(!no_ws.contains("你可以调用"), "{no_ws}");
        // 收尾轮必须明确「不再调用工具 + 直接出 JSON」,否则模型会在空轮后继续发工具调用
        for needle in ["不要再调用任何工具", "JSON"] {
            assert!(
                TEAM_AUDIT_FINAL_NUDGE.contains(needle),
                "审计收尾提醒应含「{needle}」: {TEAM_AUDIT_FINAL_NUDGE}"
            );
        }
    }

    /// SKY-1:总装主按上游真实签名接线 + 写后运行自检,不得用自适应参数掩盖不匹配。
    #[test]
    fn team_assembly_contract_note_pins_signature_source_and_self_check() {
        for needle in [
            "fs_read",
            "只以工作区文件为准",
            "不得凭规划文本",
            "不得用「自适应参数",
            "入口自检",
            "返回值是否非空",
        ] {
            assert!(
                TEAM_ASSEMBLY_CONTRACT_NOTE.contains(needle),
                "总装接线纪律应含「{needle}」: {TEAM_ASSEMBLY_CONTRACT_NOTE}"
            );
        }
    }

    /// SKY-4/SKY-1:单文件目标必须在装配期为「自包含」、规划期为「唯一入口」,
    /// 且把确定性判定项(本地外链/相对导入/槽位)说清。
    #[test]
    fn team_single_file_notes_pin_self_contained_delivery() {
        for needle in [
            "自包含",
            "经典脚本",
            "window.*",
            "fs_inline_html",
            "槽位名必须与 parts 键一一对应",
            "不得出现指向工作区文件的",
            "相对 `import`",
            "不得残留 `@@` 槽位",
            "空壳",
            "确定性判定",
            // SKY-9(2026-10-25):运行期闸门依赖入口自报就绪状态,交付目录要干净。
            "就绪状态",
            "getState()",
            "无头浏览器",
            "临时脚本",
            // SKY-10(2026-10-26):ESM 硬边界——引擎不打包,跳过必须点名。
            "引擎不打包 ESM",
            "跳过",
            "点名",
        ] {
            assert!(
                TEAM_SINGLE_FILE_ASSEMBLY_NOTE.contains(needle),
                "单文件装配纪律应含「{needle}」: {TEAM_SINGLE_FILE_ASSEMBLY_NOTE}"
            );
        }
        for needle in [
            "一个自包含",
            "经典脚本",
            "fs_inline_html",
            "内联",
            "不要",
            "外链",
            "不要规划 ESM 分片",
        ] {
            assert!(
                TEAM_SINGLE_FILE_PLANNER_NOTE.contains(needle),
                "单文件规划约束应含「{needle}」: {TEAM_SINGLE_FILE_PLANNER_NOTE}"
            );
        }
    }

    /// SKY-8:集成主软提醒必须同时指向「先写入口骨架」与确定性装配工具。
    #[test]
    fn shard_read_nudge_pins_interfaces_and_inline_tool() {
        for needle in ["可运行入口", "关键接口", "fs_inline_html", "验收条件"] {
            assert!(
                SHARD_READ_FIRST_NUDGE.contains(needle),
                "分片读取提醒应含「{needle}」: {SHARD_READ_FIRST_NUDGE}"
            );
        }
    }

    /// 空产出错误文案(提交 3 · D6):三类可操作事实必须齐备。
    /// 用合成用量钉住**占比口径**(mock 永远上报 0,无法端到端检验百分比)。
    #[test]
    fn empty_output_error_carries_actionable_diagnostics() {
        use crate::services::task_core::types::TaskGenOutput;
        let mk = |reason: Option<&str>, rt: i64, ct: i64| TaskGenOutput {
            text: String::new(),
            finish_reason: reason.map(str::to_string),
            prompt_tokens: 100,
            completion_tokens: ct,
            reasoning_tokens: rt,
            prompt_cache_hit_tokens: 0,
            prompt_cache_miss_tokens: 0,
            reasoning_chars: 0,
            tool_calls: Vec::new(),
            dropped_tool_calls: 0,
        };

        let msg = empty_output_error("子任务", &mk(Some("length"), 78, 100), Some(10_000));
        assert!(
            msg.starts_with("子任务返回空内容(finish_reason=length;"),
            "{msg}"
        );
        assert!(msg.contains("思考占输出 78%(78/100 token)"), "{msg}");
        assert!(msg.contains("当前输出上限 10000"), "{msg}");
        assert!(msg.contains("提高单次生成上限"), "{msg}");
        assert!(msg.contains("非推理模型"), "{msg}");

        // 未上报用量(completion 0):明说「未知」,不得报一个假的 0%(会把诊断带反)
        let unknown = empty_output_error("汇总", &mk(None, 0, 0), None);
        assert!(unknown.contains("思考占比未知"), "{unknown}");
        assert!(!unknown.contains("思考占输出"), "{unknown}");
        assert!(
            !unknown.contains("当前输出上限"),
            "拿不到上限时应整句省略:{unknown}"
        );
        assert!(unknown.contains("finish_reason=未知"), "{unknown}");

        // 下限兜底:思考占比不得除零(completion 为 0 走未知分支;此处钉住不 panic)
        let _ = empty_output_error("步骤", &mk(Some("stop"), 5, 0), Some(1));
    }

    /// VISION-L11：规划器能力段必须如实反映 `screenshot` 截图工具（四象限：无/仅视觉/仅截图/两者兼有）。
    #[test]
    fn capability_note_reports_screenshot_independently_and_with_vision() {
        let ws = std::path::Path::new("D:/work");
        let base = vec!["fs_read".to_string()];

        let none = capability_note(StepCapability::ToolLoop, &base, Some(ws));
        assert!(!none.contains("view_image"), "{none}");
        assert!(!none.contains("screenshot"), "{none}");

        let vision_only = capability_note(
            StepCapability::ToolLoop,
            &["fs_read".into(), "view_image".into()],
            Some(ws),
        );
        assert!(vision_only.contains("view_image"), "{vision_only}");
        assert!(!vision_only.contains("screenshot"), "{vision_only}");

        let screenshot_only = capability_note(
            StepCapability::ToolLoop,
            &["fs_read".into(), "screenshot".into()],
            Some(ws),
        );
        assert!(
            screenshot_only.contains("screenshot"),
            "仅开截图时能力段必须列出 screenshot: {screenshot_only}"
        );
        assert!(!screenshot_only.contains("view_image"), "{screenshot_only}");

        let both = capability_note(
            StepCapability::ToolLoop,
            &["fs_read".into(), "view_image".into(), "screenshot".into()],
            Some(ws),
        );
        assert!(both.contains("view_image"), "{both}");
        assert!(both.contains("screenshot"), "{both}");
    }
}
