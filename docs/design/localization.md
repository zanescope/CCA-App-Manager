# 客户端适配规则与词库管理

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md)

本文档说明 Codex、Claude、Antigravity 三款客户端的适配规则及离线词库的质量控制标准。三端简繁体词库均随程序分发。详见[三端版本、验收范围与操作说明](../acceptance/client-lifecycle-localization-2026-12-13.md)。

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

Codex Desktop 26.1209.22210 已移除旧语言开关。对带有官方中文原生菜单的构建，通过菜单资源和语言配置识别汉化能力。经核对的构建还会按消息 ID 补齐 53 个缺项，并根据语法树定位原生菜单文案。构建专用规则仅对已核对的归档摘要生效。

### 2. Claude Desktop（第三方 API 模式）

- **按数值版本号探测安装目录**：拒绝按文件夹名称字母顺序排序（防止 `app-1.0.9` 排在 `app-1.0.10` 之后导致选中旧版）；优先识别当前活动安装目标，对 `app-*` 目录按数值语义版本号排序，并核验目录内是否存在有效的 `Claude.exe` 和 `resources/(app|ion-dist).asar`。
- **双包安全替换、官方 JSON 词典合并、前端语言白名单解锁与后台进程拦截**：操作前检查 `Claude.exe` 和 `cowork-svc.exe` 均已完全退出；对 `app.asar`（主进程与菜单）和 `ion-dist.asar`（4.29+ 前端资源包）使用纯 Rust JS 词法扫描器替换文案，严格跳过纯小写标识符、共享保护列表中的图标/枚举名以及 `icon:`、`glyph:`、`role:`、`type:` 等结构上下文；当 `app.asar` 内置官方 `resources/i18n/zh-Hans.json`（或 `zh-Hant.json`）与 `en-US.json` 时，自动幂等合并官方中文壳层词典；在 `ion-dist.asar` 中支持按消息 ID 读取词库的 `jsonCatalog`（各语言内置 52,628 个消息 ID）、自动向 `index.html` 与 `assets/v1/*.js` 的 11 语种白名单幂等补入 `zh-Hans`/`zh-Hant` 并同步输出 `i18n/zh-Hans.json`/`i18n/zh-Hant.json` 与 `i18n/en-US.json`；随后同步更新 `Claude.exe` 双哈希槽位（macOS 同步 `Info.plist` 与 Electron 37+ 摘要槽位）。

每条消息以当前构建中的英文资源为准，核对占位符、ICU 参数类型、复数与选择分支及标签。遇到不兼容的译文会保留原文并报告消息 ID。

### 3. Antigravity Desktop

Antigravity 词库支持 `preloadAnchors` 数组。每项包含 `clientVersion`、`asarSha256` 和 `preloadEntryPath`。版本取自 ASAR 根目录的 `package.json`，摘要取整个归档，入口为大小写精确、使用正斜杠的内嵌 JavaScript 文件路径。每个版本与摘要组合只能声明一个入口，外置文件、符号链接和依赖包路径均被拒绝。对含有 `dist/desktopHost/main.js` 和 `dist/mcpAppViews.js` 的独立 App 布局，词库必须有匹配项，否则返回前置条件错误。其他布局继续使用既有入口分析。已匹配的入口无效时，操作中止。

内置词库包含 Antigravity App `2.37.0` 至 `2.40.0` 的已核验归档入口。Windows `2.38.0` 隔离副本通过应用汉化、重复应用和字节级还原，并在真实启动页验证运行时载入。登录后的界面仍按宿主版本单独核对。[2.38 入口和还原记录](../acceptance/windows-m3a-closeout.json)

macOS 自动发现会在系统和用户的 Applications 目录中查找 Antigravity App，并校验包标识 `com.google.antigravity`。两处并存时优先选含 `app.asar` 的合法包，条件相同时选系统目录。Antigravity IDE 使用独立包标识 `com.google.antigravity-ide` 和解包资源，沿用独立的 IDE 扩展入口。

官方 macOS App `2.38.0` 的 Apple Silicon 和 Intel ASAR 均与各自镜像内的 CodeResources 摘要一致，也与已核验的 Windows ASAR 逐字节一致。两个 macOS 构建沿用现有的精确摘要与 `dist/preload.js` 入口。在解包副本上验证了单入口替换、其余归档内容保留、重复规划无改动，以及拒绝相同版本的未知摘要。macOS 上的实际启动、签名校验、写入和还原继续待验。[Antigravity 官方下载](https://antigravity.google/download/) · [macOS 镜像和 ASAR 验收记录](../acceptance/windows-m3a-closeout.json#macosAntigravityBundleDiscovery)

重复汉化和切换品牌标题时，工作台在目标锁内核对活动备份的原始摘要及上次提交后的摘要。当前 ASAR 与已记录的提交结果一致时，从原始归档重新规划，并保留正在使用的入口补丁。安装目录发生独立改写后需重新核对构建。

Windows App 2.40.0 的主窗口使用 `dist/preload.js`。入口分析会跟踪窗口构造时实际使用的 `webPreferences.preload`。针对已核验的 2.40.0 归档，还会在 10 个原生模块中替换菜单、按钮及对话框等显示字段。简繁体每版有 9,684 条静态词条和 104 条动态规则。运行时覆盖已识别的标题菜单、导航按钮、设置、工具栏、弹窗和提示。会话标题、自动化名称、输入值、正文、文件树和代码区受保护。[早期版本的安装、启动与还原记录](../acceptance/native-bottom-windows.json)

- **纯 ASAR 运行时注入**：不修改主程序二进制文件，在 `app.asar` 的稳定入口处以幂等起止标记注入表驱动的本地化运行时。运行时支持 Shadow DOM 穿透，并严格隔离用户内容区域（跳过 `<pre>`、`<code>`、Monaco 编辑器、xterm 终端、聊天消息正文、文件树和路径面包屑）。
- **品牌标题选项与缓存清理**：提供品牌标题三态开关（默认保留英文 `Antigravity`，可选隐藏或中文化）；汉化与还原完成后自动清理 `Cache`、`Code Cache`、`GPUCache` 及 `Partitions/hub-browser-*` 等多级 Electron 字节码缓存，确保界面变更即时生效。

## 离线词库与质量门禁（`crates/foundation/i18n-pack`）

- **内置离线基线（`zh-CN` / `zh-TW`）+ 手动 SHA-256 远程热更新双轨**：软件自带三端简体（`zh-CN`）与繁体（`zh-TW`）离线基线词库，无需联网即可完成汉化；同时通过 `workbench::pack_updates` 与「中文词库更新」面板支持由用户显式触发的远程热更新（启动期绝不静默联网）。生产传输强制走公网 `https://` 且禁止 3xx 重定向，要求提供 64 位清单 `SHA-256` 钉扎摘要；全部词库通过校验后再于跨进程锁内原子写入共享覆盖目录（`manifest.json` 最后落盘），托管词库的文件名包含内容摘要，发布过程中旧清单仍指向完整文件。损坏或版本号低于内置版的托管词库会回退到内置版，同版本修订继续生效。显式指定目录时按指定路径校验并加载，也支持一键恢复内置离线词库（配套发布辅助脚本见 [generate-i18n-pack-manifest.mjs](../../scripts/generate-i18n-pack-manifest.mjs) 与远程全量词库构建脚本 [build-remote-i18n-packs.mjs](../../scripts/build-remote-i18n-packs.mjs)）。
- **双层质检门禁**：任何外部词库在加载前必须通过两道检查：
  1. **清单 SHA-256 校验**：核对词库文件哈希与清单声明的元数据（应用名、语言标识、版本号）完全一致；
  2. **自动化质量检查（`lint_pack`）**：校验 `%s`、`{0}`、`{{var}}`、`${expr}` 等占位符数量与名称完全守恒，禁止静态 JS 替换规则触碰受保护结构标识符，校验 `dynamicPatterns` 锚定正则语法与零环视限制、校验 `jsonCatalog`/`pluginMetadata` 哨兵边界，同时拦截重复词条与规则冲突。
