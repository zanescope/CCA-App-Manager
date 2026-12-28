# 客户端适配规则与词库管理

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md)

本文档说明 Codex、Claude、Antigravity 三款客户端的适配规则及离线词库的质量控制标准。默认发布版只内嵌三端简体中文词库。详见[三端版本、验收范围与操作说明](../acceptance/client-lifecycle-localization-2026-12-13.md)。

在四层架构中，三个客户端适配器位于 [crates/adapters/](../../crates/adapters)，只负责安装探测、目录校验与内容变换规划，不直接持锁或写入磁盘；所有写盘、崩溃恢复和审计操作均由 [crates/workbench](../../crates/workbench) 统一调度。

## 开源参考项目与合规边界（2026-11-23 核对）

| 用途 | 参考仓库 | 核对提交 | 根目录协议 | 对应模块 | 借鉴思路与边界 |
|---|---|---|---|---|---|
| 桌面框架与重试策略 | `Wangnov/Codex-App-Manager` | `82887d8` | **MIT** | `tx-engine`、`asar-core`、`adapters/codex`、`workbench` | Tauri v2 工作区组织、Windows 微软商店版便携目录方案、Windows 文件锁 8 档退避重试与 macOS 签名思路 |
| 配置与深链格式 | `farion1231/cc-switch` | `721ca8e` | **MIT** | `engines/connections`、`adapters/claude`、`adapters/codex` | 不直接 Fork，仅参考 Claude Code 局部配置合并与热重载方案、Claude Desktop 第三方网关配置结构、`toml_edit` 无损改写与 `ccswitch://` 深链格式 |
| Codex 底层补丁 | `xqnode/codex-zh-CN` | `0e39c30` | **MIT** | `asar-core`、`adapters/codex` | ASAR 文件头 4 字节对齐重算、4 MiB 分块 SHA-256 完整性计算、`Codex.exe` 64 字节内嵌哈希原地同步与菜单补丁思路 |
| Codex 安全门控 | `turingcat/codex-zh-CN-portable-x64` | `82f0d1e` | **MIT** | `adapters/codex` | `enable_i18n` 开关特征的安全歧义检测（遇到未识别形态立即中止）；配置改写升级为 `toml_edit` 语义编辑与字段级冲突保护，避免整文件覆盖导致用户后续配置丢失 |
| Claude 桌面汉化 | `javaht/claude-desktop-zh-cn` | `65fb23f` | **MIT** | `adapters/claude`、`asar-core`、`i18n-pack` | Claude Desktop 第三方 API 模式下的 `app.asar` 与 `ion-dist.asar` 双包汉化、JS 结构标识符保护清单、`cowork-svc.exe` 进程检查与 macOS Electron 37+ 摘要槽位同步 |
| Antigravity 注入机制 | `qqxpee/antigravity2-cn` | `ae290fc` | **MIT** | `adapters/antigravity`、`asar-core`、`i18n-pack` | 纯 ASAR 运行时注入（不修改主程序文件、保留 `unpacked` 与符号链接）、Shadow DOM 穿透、多级字节码缓存清理与品牌标题选项 |
| Antigravity 质量保护 | `yiheng8023/antigravity-chinese` | `baa7b25` | **MIT** | `adapters/antigravity`、`asar-core`、`i18n-pack` | 外置 `unpacked` 一致性核对、缺备份中止机制、用户内容区域隔离规则（绝不改写代码区、终端、消息正文和文件树） |
| 无许可源码隔离 | `yin-yizhen/codex-api-switcher` | `c3421d2` | **无开源协议** | `adapters/codex`（仅黑盒数据结构） | **严禁阅读或复制其源码**；仅基于黑盒验证的数据库路径与表结构（`<CODEX_HOME>\sqlite\state_5.sqlite`、`threads.model_provider`、`has_user_event` 及会话 JSONL 首行），使用纯 Rust `rusqlite` 独立重写 |
| 明确排除 | `Win-Hao/ClaudeCN` / `BigPizzaV3/CodexPlusPlus` | — | 禁止商用 / 本地代理 | 无 | 不参考、不引入 |

## 三大客户端的差异化适配规则

### 1. Codex Desktop

- **Windows 微软商店版便携副本保护**：检测到 `WindowsApps` 目录中的商店版时，绝不破坏系统权限去直接修改原目录，而是引导用户先复制一份到用户可写目录创建便携副本，避免微软商店自动更新覆盖汉化或触发权限锁冲突。
- **安全门控、菜单补丁与内置插件元数据汉化**：在修改 `app.asar` 前先检查 `enable_i18n` 开关形态——如果发现无法识别的用法则立即中止，防止改坏代码；同时使用纯 Rust JS 词法扫描器替换硬编码菜单文案与右键助记符菜单（自动跳过注释、正则、模块导入和结构属性名），并在同一 WAL 事务中原子汉化 `resources/plugins/openai-bundled/` 下的官方内置插件展示元数据（`displayName` / `shortDescription` / `longDescription` / `category` / `defaultPrompt`，绝不改动 `hooks`/`mcpServers`/`skills`，并按原始归档摘要隔离插件快照，还原前核对当前插件内容和备份），最后同步更新 `Codex.exe` 中的 64 字节内嵌哈希。
- **语义化 TOML 语言配置与双向冲突保护（`LocaleFieldPatch`）**：
  - 使用 `toml_edit` 按语法树精准读写 `[desktop] localeOverride = "zh-CN"`，正确兼容带空格的表头（如 `[ desktop ]`）、带引号键名和用户注释，绝不做正则硬替换或整文件覆盖。
  - **不可变的首次撤销记录**：仅在首次写入语言字段前，将配置原先的状态（`configExistedBefore`、`desktopTableExistedBefore`、`previousValue` 与 `writtenValue`）保存到跨发行版持久状态目录；重复执行汉化不会覆盖这份首次记录，只有完成干净还原或用户明确解除冲突后才清理。
  - **再次汉化前检查冲突**：如果用户后来把 `desktop.localeOverride` 手动改成了其他语言（例如 `"ja-JP"`），再次执行汉化时会保留用户的手动设置，不会强行改回 `"zh-CN"`，除非用户明确勾选强制覆盖。
  - **一键还原前检查冲突**：还原时只检查 `desktop.localeOverride` 这一项——如果它仍是本工具写入的 `"zh-CN"`，则恢复为原值或删除该键（仅当 `[desktop]` 表原本不存在且删除该键后已变为空表时才移除表头）；如果用户后来手动修改过该字段，则保留用户最新值并提示冲突，**绝不会影响用户后续新增的模型、服务商或项目配置**。

Codex Desktop 26.1209.22210 已移除旧语言开关。对带有官方中文原生菜单的构建，通过菜单资源和语言配置识别汉化能力。经核对的构建按消息 ID 补齐 53 个缺项，并复核侧边栏、刘海面板、画中画、迷你窗口、浏览器标签页和变更面板等 10 个已有 ID。语法树定位原生菜单显示文案，保留右键助记键。构建专用规则仅对已核对的归档摘要生效。

26.1212.32238 和 26.1212.42035 的原生菜单、预加载脚本和中文词典相同，主界面语言模块位于不同的 `webview.asar` 分块。已核对的主包按摘要选择分块。遇到新构建时，若常规识别未找到语言开关，管理器会只读检查相邻的 `webview.asar`。确认原生词典、桌面桥接入口、语言偏好和唯一语言模块后，按实际分块名、模块和依赖编号启用内置词典。这个路径保留客户端自己的词典内容和数字格式。识别有歧义时跳过该补丁。两条路径都不改写 `webview.asar`。

重复汉化从活动备份规划，提交时绑定当前文件并保留已安装的侧栏。归档回归测试可将 `CCA_CODEX_ASAR` 指向原包或活动备份中的 `primary_asar.bak`，用 `CCA_CODEX_WEBVIEW_ASAR` 指定原版渲染归档。

Windows MSIX 的包版本、应用内版本和镜像目录标称版本可能不同。例如包 26.1212.5555.0 内含应用 26.1212.42035。排查时先核对所启动副本的路径和应用内版本。菜单替换数只反映本次写入，检查主界面语言还要核对语言设置写入结果和渲染器的词典加载情况。

左下角用量菜单由行标签、数值和单独挂载的悬浮提示组成。`rows[].hover.text` 在菜单外渲染，鼠标切换行时可能复用文本节点。[用量补丁](../../crates/adapters/codex/src/usage_menu.js)识别两种入口。独立菜单需要数值和「管理用量」操作。账号菜单需要用量标题、已知行标签和同一行内的数值，只改写命中的明细行。两个入口均会同步更新可见提示和读屏副本。倒计时保留原始数字，按天、小时、分钟、秒顺序匹配。未识别的提示保留原文。可运行 `node --test scripts/test-codex-usage.mjs scripts/test-regional-packs.mjs` 检查延迟挂载、重复悬停、数值更新、受保护内容和地区词条。

两版的三套官方语言模块还按消息 ID 覆盖推理强度、用量重置、工作树弹窗、奖励通知和更新重启倒计时等文案。旧词库缺少新 ID 时使用相同地区的内置值。将 `CCA_CODEX_WEBVIEW_ASAR` 指向原版 webview.asar，运行 `node --test scripts/test-codex-renderer.mjs` 检查三地压缩词典及缺少远端设置时的加载结果。默认使用仓库内置词库，可通过 `CCA_PACK_DIR` 指定导出的九份词库目录。

### 2. Claude Desktop（订阅与网关）

网关从本地 `ion-dist.asar` 读取消息。订阅界面由 Claude 官方页面提供，语言由账号菜单单独选择。管理器在双归档客户端的 `.vite/build/mainView.js` 中写入独立的[订阅界面对齐脚本](../../crates/adapters/claude/src/subscription.js)，只在 `https://claude.ai` 顶层页面运行。它与线路切换组件分开，重新汉化会替换原有的对齐脚本。

脚本根据页面语言目录的版本标识，以 `only-if-cached` 模式查找同源静态中文资源，禁止带凭据、重定向和网络回退。缓存命中时，将官方中文和网关译文按消息 ID 配对。缓存不可用时，仍按复核过的常见原文和消息 ID 匹配。思考深度的档位需要模型菜单上下文，保留订阅页的用量倍率和套餐名。计数以实际显示为准，词库条数不代表在线页面的覆盖率。

带链接的说明与普通标签分开处理。脚本将整段说明拆分为正文和链接文字，核对原文、标签顺序和每个链接边界。隐私中心和隐私政策使用两个具名占位符，分别从当前地区的词库读取链接名。19.9903.1 的“直播模式”没有可复用的网关整句，使用三地分别校对过的补充说明，并复用名字、城市、记忆三个链接的词条。

设置页的外部帮助链接可能带有图标、读屏提示，或与开关共用容器。脚本跳过装饰节点，对复核过的设置行逐段检查正文与链接，只在整组匹配时替换。组织角色说明中的加粗文字、批准提示中的加号图标有独立的标签顺序，不能和链接互换。译文需要补字而原文没有对应文本节点时，只在位置明确的链接旁添加文本，页面复用控件时重新匹配并撤回失效的补字。脚本不解析 HTML，不重建链接，不改写链接地址或事件。

[动态链接清单](../../crates/adapters/claude/src/subscription_dynamic.json)的键是已复核的 154 个消息 ID。数组保存 19.9903.1 的英文原文和需要兼容的旧译。重新汉化时，本机双归档中的 en-US.json 可能已经被翻译，因此需要保留原版句式。管理器还会从本机归档和内置的其他地区词库提取同 ID 的模板。目标译文仍取自当前选区。页面已有语言缓存中的同 ID 模板也可作为匹配来源。

动态匹配支持具名变量、数字、换行和有限的 ICU `select`、`plural` 分支。脚本按分支键对照两侧的整句、链接边界和参数名，并复用页面已显示的值。它不会重新计算金额、时间或复数形式。两个零数量分支没有链接，按完整提示匹配。遇到未知 ID、未支持的结构、变量冲突或链接换序时放弃动态替换。可在导出九份词库后设置 `CCA_PACK_DIR` 并运行 `node --test scripts/test-claude-subscription.mjs`，以覆盖三地版本。

模型说明、输入框轮换提示、侧栏和设置项复用当前地区的网关词条。遇到“您”和“你”差异时，仅在整句匹配已有的网关短句、且该词库没有对应敬语原文时使用称呼规则。手工复核的固定词条和静态消息 ID 的匹配优先。聊天正文、项目名称和输入内容不参与替换。验证时应同时检查菜单重新挂载、悬浮提示复用和切换输入提示后的显示，参见[订阅界面回归测试](../../scripts/test-claude-subscription.mjs)。

运行 `node --test scripts/test-claude-subscription.mjs` 检查菜单重开、动态更新、受保护区域、缓存缺失和来源限制。设置 `CCA_PACK_DIR` 指向导出的九份词库目录时，测试包含港繁。切换线路或提交对话均非测试前提。

- **按数值版本号探测安装目录**：拒绝按文件夹名称字母顺序排序（防止 `app-1.0.9` 排在 `app-1.0.10` 之后导致选中旧版）；优先识别当前活动安装目标，对 `app-*` 目录按数值语义版本号排序，并核验目录内是否存在有效的 `Claude.exe` 和 `resources/(app|ion-dist).asar`。
- **双包安全替换、官方 JSON 词典合并、前端语言白名单解锁与后台进程拦截**：操作前检查 `Claude.exe` 和 `cowork-svc.exe` 均已完全退出；对 `app.asar`（主进程与菜单）和 `ion-dist.asar`（4.29+ 前端资源包）使用纯 Rust JS 词法扫描器替换文案，严格跳过纯小写标识符、共享保护列表中的图标/枚举名以及 `icon:`、`glyph:`、`role:`、`type:` 等结构上下文；当 `app.asar` 内置官方 `resources/i18n/zh-Hans.json`（或 `zh-Hant.json`）与 `en-US.json` 时，自动幂等合并官方中文壳层词典；在 `ion-dist.asar` 中支持按消息 ID 读取词库的 `jsonCatalog`（各语言内置 53,164 个消息 ID，其中 444 个是主进程单独提供的短 ID）、自动向 `index.html` 与 `assets/v1/*.js` 的 11 语种白名单幂等补入 `zh-Hans`/`zh-Hant` 并同步输出 `i18n/zh-Hans.json`/`i18n/zh-Hant.json` 与 `i18n/en-US.json`；随后同步更新 `Claude.exe` 双哈希槽位（macOS 同步 `Info.plist` 与 Electron 37+ 摘要槽位）。

每条消息以当前构建中的英文资源为准，核对占位符、ICU 参数类型、复数与选择分支及标签。遇到不兼容的译文会保留原文并报告消息 ID。

19.9903.1 的主包和前端另有 187 个经核对的显示位置，分布在 28 个模块。仅当整个归档 SHA-256 匹配，才按[位置表](../../crates/adapters/claude/src/reviewed)核对模块、原始字节位置、英文原文和静态词条。已由通用扫描器改写的文件跳过位置替换。另外 444 条短 ID 按位置和完整英文键值对核验，包括会话侧栏的「指令」「添加」「记忆」、新任务页的「添加指令」，以及重启、切换模型、用量重置、文件夹重连、删除确认和定时任务的提示及操作。重新汉化时读取活动备份，已逐字节核验该备份的 12 个主包模块与 17 个前端模块均与原版相同。用 `CCA_CLAUDE_BACKUP` 指向包含两个 `.bak` 的目录可运行 `claude_relocalization` 测试。新构建须重新核对，禁止直接沿用旧位置。详见[首轮交叉检查](../acceptance/desktop-localization-audit-2026-12-17.md)及 [517 个 ID 的逐条复核](../acceptance/desktop-localization-audit-2026-12-17.md#517-个-id-的逐条复核)。

### 3. Antigravity Desktop

2.40 的更新公告可以独立挂载到窗口，还可能用 Markdown 加粗版本号。通知正文按完整句子匹配，保留版本号、预发布后缀及构建号。仅在 `toast-notification` 中对更新公告开放 Markdown 文本匹配，代码、聊天和输入区仍受保护。停止任务、删除录音、导入 Cookie、推送分支和达到用量上限等弹窗使用独立规则。浏览器回归测试覆盖反复挂载、已打开公告的版本更新和保护区内的相同文案。

Antigravity 词库支持 `preloadAnchors` 数组。每项包含 `clientVersion`、`asarSha256` 和 `preloadEntryPath`。版本取自 ASAR 根目录的 `package.json`，摘要取整个归档，入口为大小写精确、使用正斜杠的内嵌 JavaScript 文件路径。每个版本与摘要组合只能声明一个入口，外置文件、符号链接和依赖包路径均被拒绝。对含有 `dist/desktopHost/main.js` 和 `dist/mcpAppViews.js` 的独立 App 布局，词库必须有匹配项，否则返回前置条件错误。其他布局继续使用既有入口分析。已匹配的入口无效时，操作中止。

内置词库包含 Antigravity App `2.37.0` 至 `2.40.0` 的已核验归档入口。Windows `2.38.0` 隔离副本通过应用汉化、重复应用和字节级还原，并在真实启动页验证运行时载入。登录后的界面仍按宿主版本单独核对。[2.38 入口和还原记录](../acceptance/windows-m3a-closeout.json)

macOS 自动发现会在系统和用户的 Applications 目录中查找 Antigravity App，并校验包标识 `com.google.antigravity`。两处并存时优先选含 `app.asar` 的合法包，条件相同时选系统目录。Antigravity IDE 使用独立包标识 `com.google.antigravity-ide` 和解包资源，沿用独立的 IDE 扩展入口。

官方 macOS App `2.38.0` 的 Apple Silicon 和 Intel ASAR 均与各自镜像内的 CodeResources 摘要一致，也与已核验的 Windows ASAR 逐字节一致。两个 macOS 构建沿用现有的精确摘要与 `dist/preload.js` 入口。在解包副本上验证了单入口替换、其余归档内容保留、重复规划无改动，以及拒绝相同版本的未知摘要。macOS 上的实际启动、签名校验、写入和还原继续待验。[Antigravity 官方下载](https://antigravity.google/download/) · [macOS 镜像和 ASAR 验收记录](../acceptance/windows-m3a-closeout.json#macosAntigravityBundleDiscovery)

重复汉化和切换品牌标题时，工作台在目标锁内核对活动备份的原始摘要及上次提交后的摘要。当前 ASAR 与已记录的提交结果一致时，从原始归档重新规划，并保留正在使用的入口补丁。安装目录发生独立改写后需重新核对构建。

Windows App 2.40.0 的主窗口使用 `dist/preload.js`。入口分析会跟踪窗口构造时实际使用的 `webPreferences.preload`。针对已核验的 2.40.0 归档，还会在 10 个原生模块中替换菜单、按钮及对话框等显示字段。[主库](../../crates/foundation/i18n-pack/catalog/index.json)每个地区有 9,739 条静态词条和 164 条动态规则。运行时覆盖已识别的标题菜单、导航按钮、设置、工具栏、弹窗和提示。会话标题、自动化名称、输入值、正文、文件树和代码区受保护。[早期版本的安装、启动与还原记录](../acceptance/native-bottom-windows.json)

- **纯 ASAR 运行时注入**：不修改主程序二进制文件，在 `app.asar` 的稳定入口处以幂等起止标记注入表驱动的本地化运行时。运行时支持 Shadow DOM 穿透，并严格隔离用户内容区域（跳过 `<pre>`、`<code>`、Monaco 编辑器、xterm 终端、聊天消息正文、文件树和路径面包屑）。
- **品牌标题选项与缓存清理**：提供品牌标题三态开关（默认保留英文 `Antigravity`，可选隐藏或中文化）；汉化与还原完成后自动清理 `Cache`、`Code Cache`、`GPUCache` 及 `Partitions/hub-browser-*` 等多级 Electron 字节码缓存，确保界面变更即时生效。

## 离线词库与质量门禁（`crates/foundation/i18n-pack`）

### 词条主库与编译

[主库索引](../../crates/foundation/i18n-pack/catalog/index.json)只在顶层维护一个词库版本 `packVersion`。三端共用这个版本，按客户端和地区输出九份文件。`clientVersions` 记录适配的客户端版本，仅供维护时查阅。各客户端还可配置保护选择器和输出分区。

修改译文时，直接编辑 [catalog](../../crates/foundation/i18n-pack/catalog) 下对应客户端的 JSONL。每行用同一个键标识一条记录，简中、台繁、港繁三列都必须填写。不同客户端的同名键彼此独立。主库只保留当前内容，历史修订由 Git 管理。

| 分区 | 匹配依据 | 三地分别维护的内容 |
| --- | --- | --- |
| `entries` | 键、原文、作用域、是否匹配静态 JS | 显示译文 |
| `jsonCatalog` | 官方消息 ID | 含 ICU 参数和链接标记的译文 |
| `dynamicPatterns` | 键、正则、作用域 | 动态输出模板 |
| `pluginMetadata` | 插件 ID | 显示名、描述、分类、提示词 |

匹配原文由静态条目保存。仅以 ID 查找的消息可以补充已核实的 `source`，没有原文时保留 ID。各客户端专用的脚本、兼容句式、归档摘要及代码保护由适配器管理。

在仓库根目录执行下列命令。离线编译结果随源码提交，Rust 构建直接读取这些文件。改动主库后重新编译并一起提交生成结果。`npm run build` 和 CI 的隐私测试都会先核对主库与生成结果，手改生成文件或遗漏重新编译会失败。

| 命令 | 用途 |
| --- | --- |
| `npm run i18n:build` | 重新生成 [packs](../../crates/foundation/i18n-pack/packs) 九包和清单 |
| `npm run i18n:build -- --app claude` | 只编译一个客户端的三个地区到 `target/i18n-packs/claude`。客户端还可选 `codex` 或 `antigravity` |
| `npm run i18n:check` | 在内存重新编译并逐字节核对九包与清单 |
| `npm run test:i18n` | 运行一致性检查、独立改译、错误输入、发布兼容及对比工具测试 |
| `npm run i18n:remote` | 在固定目录 `target/packs` 覆盖生成紧凑九包和热更新清单。另存时可指定 `-- --out <目录>` |
| `node scripts/compare-i18n-packs.mjs before after --out report.json` | 比较两份同格式九包快照，检查内容、顺序、文件摘要及清单，仅忽略清单发布时间 |

离线和标准热更新清单共用索引的 `publishedAt`。相同主库重复编译时，各自的清单摘要保持不变。发布时更新索引的日期与版本。显式改版、补词或使用外部目录时，热更新清单采用实际构建时间。离线文件和紧凑文件的排版不同，发布时应使用对应清单的摘要。

编译时会检查缺失地区、键冲突、叠词、链接标记、参数和动态规则的捕获组。有原文的记录还会检查原文中的参数与标记。客户端归档测试另行核对实际消息 ID 及 ICU 参数。

[首次迁移对照记录](../acceptance/i18n-catalog-migration-2026-12-18.json)保留了旧版和新版九包的逐文件摘要、各类词条数量、离线清单变化及三端原版归档的补丁比对结果。

### 构建与地区选择

默认 Release 仅提供 `zh-CN`。仓库保留三端九份编译结果，调试构建或显式启用 `i18n-pack/traditional` 的测试构建支持以下三种请求。命令、词库解析、热更新和升级后的自动汉化共用 [PackLocale::bundled](../../crates/foundation/i18n-pack/src/lib.rs)。旧配置与清单中的繁体标识仍可读取，简中构建明确拒绝手动选择不支持的地区，自动重汉化使用简中。

| 请求 | 离线词库 | Codex 原生菜单 | Claude 资源 | Antigravity |
| --- | --- | --- | --- | --- |
| `zh-CN` | 简中 | `zh-CN.json` | `zh-Hans` | 简中规则 |
| `zh-TW` | 台繁 | `zh-TW.json` | `zh-Hant` | 繁中规则 |
| `zh-HK` | 香港用语 | `zh-HK.json` | `zh-Hant`（壳层与前端使用港繁） | 港繁静态与动态规则 |

桌面端可用 `cargo build -p cca-app-manager --release --features traditional` 启用繁体资源。支持繁体的构建在「更多汉化操作 → 更新词库」中按客户端选择下次汉化语言。本次运行期间保留选择，关闭弹窗后用「一键汉化」或「重新汉化」应用。默认简中发布构建不显示选择器。

内嵌港繁直接读取主库编译出的独立文件。外部清单有港繁包时优先校验并采用，校验失败则终止。旧清单缺少港繁包时，校验同应用台繁包后才使用[香港用语表](../../crates/foundation/i18n-pack/regions/zh-HK.json)生成兼容结果。两者均缺少时读取内嵌港繁。Claude 官方壳层原有繁体文案仍沿用地区转换，主库港繁译文不会再转换。

### 差异词条与热更新

生成内嵌词库清单和构建远程地区包时，[重复词检查](../../scripts/i18n-repetitions.mjs)逐一核对目标文案，包括地区转换后的消息、动态模板和插件提示词。出现连续重复的 2 至 16 字词组时，脚本给出文件名和键并停止写入。结合英文和界面上下文改写译文。确实需要重复的用法按消息 ID 和原句限定，避免全局豁免或自动删字。

远程编译默认直接使用主库。可选的 `--hk-overrides <文件路径>` 只修改本次发布的独立港繁包。传入 `--builtin-dir` 自定义目录时保留旧行为，只有显式提供差异且译文变化时才从台繁新增香港包。差异 JSON 最外层使用 `codex`、`claude`、`antigravity` 中的一个或多个应用名。每个应用按下表指定要替换的文字。

| 字段 | 允许修改的内容 |
| --- | --- |
| `entries` | 按已有词条键替换目标文字 |
| `jsonCatalog` | 按已有消息 ID 替换译文 |
| `dynamicPatterns` | 按已有规则键替换输出模板，保留正则和捕获引用 |
| `pluginMetadata` | 按插件 ID、字段名覆盖已有显示文案，提示词数组保持等长 |

[远程构建脚本](../../scripts/build-remote-i18n-packs.mjs)保留原有的外部补词参数。Claude 的消息 ID 和 Antigravity 的英文原文均以主库为准，只有新增的上游台繁补词需要为港繁生成兼容译文。已维护的港繁条目不随台繁值联动。编译时检查重复键、地区缺失、变量、动态引用、插件结构及重复词。可用[清单脚本](../../scripts/generate-i18n-pack-manifest.mjs)复核文件摘要。

词库更新由用户手动触发。生产环境使用公网 HTTPS，禁止重定向。先验证指定的清单 SHA-256 和完整索引，再下载当前构建支持的语言。对每份文件核对 SHA-256、应用、语言和版本，执行 `lint_pack` 检查占位符、结构标识符、动态规则、保留标记和冲突。全部通过后才在跨进程锁内发布。先保存按摘要命名的文件，最后原子替换清单，更新失败时保留旧快照。低于内嵌版本的托管包不会覆盖内嵌译文，同版本修订可以生效。

### 跨模块保护分析

Claude 加载归档时，通过[模块批次](../../crates/foundation/i18n-pack/src/js_patch/archive.rs)复用普通 JS 的首次解析结果，同时提取依赖、模块语法和候选替换。TypeScript 文件仍按扩展名选择语法。所有模块注册后再构建跨文件依赖，建图完成的模块若无候选替换，且适配器无需原文，可以提前释放其源字符串。只读依赖仍参与保护分析。

[依赖图](../../crates/foundation/i18n-pack/src/js_patch/graph.rs)按模块连续记录节点归属。每 255 个节点共用一页，节点用一个字节指向页内非空集合，单值内联，多值才分配列表。邻接表仅为非空行存储偏移，按实际范围选择索引宽度。传播时每 65,536 个节点为一分区，本地队列只保存 16 位偏移。跨区边会调度对应分区，已有分区可再次入队。

[函数调用](../../crates/foundation/i18n-pack/src/js_patch/calls.rs)和[属性读写](../../crates/foundation/i18n-pack/src/js_patch/properties.rs)按插入顺序紧凑存储，超出紧凑表示范围时保留原始宽度。若初始边已达到增量预算，求解器仍执行完整的首轮传播，按需为该轮会读取的属性写入建索引。引用解析、预算和保护状态覆盖整个归档，动态导入和无法完全求解的路径仍按保守规则处理。

构图时，短标识符、小作用域的前三个绑定和常见参数列表采用内联存储。函数结束后释放局部绑定，闭包仍持有分析节点之间的边。对普通标识符参数，值和静态键查询共用一次作用域查找。只有需要常量键的调用才分配对应列表，保留参数位置与展开语义。

[函数签名及数组元素](../../crates/foundation/i18n-pack/src/js_patch/storage.rs)按连续区间保存，容器类别每节点占两位。单值集合直接沿边传播，遇到多个值仍按原有顺序合并并检查传播预算。超出紧凑编码范围时切换到完整宽度，保留数组空位、展开参数和嵌套结构。

### 增量分析缓存

小于 1 MiB 的 JS 批次直接分析。其余批次优先查[进程内缓存](../../crates/foundation/i18n-pack/src/js_patch/cache.rs)，再查管理器提供的[本地缓存](../../crates/workbench/src/analysis_cache.rs)。磁盘命中后将结果放回内存。未接入管理器存储的库调用仅使用内存。下表为内存上限，按最近使用顺序淘汰。

| 层级 | 复用条件 | 保留内容及上限 |
| --- | --- | --- |
| [逐模块扫描](../../crates/foundation/i18n-pack/src/js_patch/prepass.rs) | 模块路径、完整源字节、只读标志、扫描模式、结构属性列表、词典槽位及角色一致 | 语法标志、显式依赖、候选位置和角色。最多 16,384 项，载荷最多 24 MiB |
| 整包保护 | 所有模块内容、路径、只读标志和顺序一致，且包元数据、遗漏路径、受限导入、动态加载与降级信息一致 | 受保护的位置和保守导出标志。最多 4 项，载荷最多 32 MiB |

大批次的独立扫描最多使用 3 个线程，解析器的临时内存由各线程独立复用。结果按原始顺序交还调用线程。需要动态选择第三方依赖时仍按原有顺序收集完整包提示。显式依赖和模块语法解析继续分别遵循 JS 和对应文件扩展名的规则。

缓存不保存整份源文件、AST、译文、回调返回值或依赖图。每次都用当前词典重新生成补丁并执行当前保护回调。即使只有一个只读消费者发生变化，也会重新分析整包的跨文件引用。可复用的局部扫描结果不会替代跨模块保护。

Claude 在完整加载第三方依赖、需要解析显式导入的批次中，达到缓存阈值且首个模块命中时逐个读取和回放。每个模块仍校验归档条目并计算源码摘要。除适配器需要的原文外，回放后仅保留依赖、候选、摘要和 UTF-8 边界等信息。整包保护命中后，先过滤受保护位置，再重读需要修改的源码。整包未命中则恢复所有已释放的源码并重新求解。所有重读均须在发出首份 JS 补丁前通过摘要比对。

归档中只有一个数据块的文件可共用一次 SHA-256 计算，仍分别比对整文件和分块声明。Claude 的两份归档独立并行计算完整 SHA-256，线程不可用时顺序计算。[人工复核位置](../../crates/adapters/claude/src/reviewed/mod.rs)仍要求归档摘要、位置和原字面量全部匹配，打包时继续校验来源。

管理器将分析数据写入当前用户的共享状态目录 `js-analysis-cache`。每种扫描策略的最近一批模块合成一个文件，读取时按模块的 SHA-256 独立匹配。整包保护结果按完整输入另存。文件键包含记录种类、格式版本和[分析引擎构建指纹](../../crates/foundation/i18n-pack/build.rs)，解析器、模块解析规则、求解器、编解码或锁定依赖变化都会使旧记录失效。旧记录按相同配额和期限自然淘汰。

显式依赖可能包含本地路径。Windows 使用当前用户 DPAPI，macOS 和 Linux 使用私有目录下的 0600 密钥和 ChaCha20-Poly1305。[密封层](../../crates/workbench/src/analysis_cache/seal.rs)将认证绑定到预期文件键。[解码器](../../crates/foundation/i18n-pack/src/js_patch/codec.rs)再校验长度、槽位、UTF-8 边界和保护区间。认证失败、损坏、过期、锁冲突或目录不可用时重新分析。跨进程锁仅覆盖短暂的文件操作，不覆盖建图、求解或汉化写入。

每个对象原始载荷最多 32 MiB。已发布的加密文件最多 32 个，合计不超过 128 MiB。启动和写入时清除超过 30 天、异常大小及中断遗留的暂存文件，容量不足按写入时间从旧到新淘汰。命中不续期。同目录暂存并原子替换，遇到不认识的文件名、目录或链接保持原样。

用 `scripts/measure-localization.ps1 -SimplifiedOnly -MeasureRestart -OutputDir <新目录>` 复测。每端用空目录启动，原进程再执行一次，然后新进程复用同一目录。报告分别保存在输出目录、`warm/` 和 `restart/`。以模块和整包的实际内存命中、磁盘命中及重算计数辨别复用，非分析路径只能比较重复执行开销。

## 组合写入与冲突处理

汉化和门户使用同一份已核验的原版视图分层规划。主包和副包分别选择保留现场、原样还原或重新打包，最终视图统一复核后进入事务。关闭汉化和完全还原是两个独立动作。旧版 Codex 侧栏保留标记读端，必须有可信原件才可重新应用。

Codex 用户手动修改语言后，可在「高级工具 → 词库与路径」选择 Codex，或在侧栏相应安装位置的词库区域点击「处理 Codex 语言设置冲突」。确认前核对实际安装位置。取消或切换副本不会清除旧还原记录，确认后保留当前语言。
