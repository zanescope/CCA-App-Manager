# 客户端适配规则与词库管理

[架构设计](../ARCHITECTURE.md) · [验证与交付标准](../TESTING.md) · [兼容规则与同步](compatibility-feed.md) · [文件事务与恢复](transactions.md)

本文档定义 Codex、Claude、Antigravity 三款客户端的本地化适配规范、四道写前安全护栏、三地区词条主库编译流水线以及跨模块 AST 保护分析缓存机制。默认 Release 构建仅内嵌三端简体中文（`zh-CN`）词库；显式启用 `traditional` 特性后可同时提供台湾正体（`zh-TW`）与香港繁体（`zh-HK`）。

在四层架构中，三个客户端适配器位于 [crates/adapters/](../../crates/adapters)，属于**纯规则规划层**：仅负责安装探测、目录校验与内容变换规划，自身不持有目标目录锁或写盘权限；一切加锁、暂存重打包、崩溃恢复与审计落盘均由 [crates/workbench](../../crates/workbench) 统一编排。

## 开源参考与洁净室合规边界

| 领域 | 参考仓库 | 许可证 | 对应模块与借鉴边界 |
|---|---|---|---|
| 桌面框架与重试策略 | `Wangnov/Codex-App-Manager`（`82887d8`） | **MIT** | `tx-engine`、`asar-core`、`adapters/codex`、`workbench`：Tauri v2 工作区组织、Windows 商店版便携克隆思路、文件锁 8 档退避重试与 macOS 重签流程 |
| 配置与深链格式 | `farion1231/cc-switch`（`721ca8e`） | **MIT** | `engines/connections`、`adapters/claude`、`adapters/codex`：Claude Code 局部配置合并、Claude Desktop 3P 配置结构、`toml_edit` 无损改写与 `ccswitch://` 深链格式 |
| Codex 底层补丁 | `xqnode/codex-zh-CN`（`0e39c30`） | **MIT** | `asar-core`、`adapters/codex`：ASAR 文件头 4 字节对齐重算、4 MiB 分块 SHA-256 计算、PE 64 字节内嵌摘要原地同步与助记符菜单补丁思路 |
| Codex 语言门控 | `turingcat/codex-zh-CN-portable-x64`（`82f0d1e`） | **MIT** | `adapters/codex`：`enable_i18n` 门控特征安全歧义检测与 `localeOverride` 语言覆盖机制（升级为 `toml_edit` 语法树双向冲突保护） |
| Claude 双归档汉化 | `javaht/claude-desktop-zh-cn`（`65fb23f`） | **MIT** | `adapters/claude`、`asar-core`、`i18n-pack`：`app.asar` + `ion-dist.asar` 双归档汉化、JS 结构标识符保护、`cowork-svc.exe` 进程检查与 macOS Electron 37+ 摘要槽同步 |
| Antigravity 运行时注入 | `qqxpee/antigravity2-cn`（`ae290fc`） | **MIT** | `adapters/antigravity`、`asar-core`、`i18n-pack`：纯 ASAR 运行时注入（零二进制修改、保留 `unpacked` 与软链）、Shadow DOM 穿透、多级字节码缓存清理与品牌标题开关 |
| Antigravity 内容区隔离 | `yiheng8023/antigravity-chinese`（`baa7b25`） | **MIT** | `adapters/antigravity`、`asar-core`、`i18n-pack`：外置 `unpacked` 一致性核对、缺备份中止机制与用户内容区（编辑器、终端、消息正文、文件树）隔离规则 |
| 黑盒数据结构核验 | `yin-yizhen/codex-api-switcher` | 无开源协议 | **严禁阅读或复制源码**；仅基于本机黑盒观测的 SQLite 表字段（`state_*.sqlite`、`threads.model_provider`）与会话 JSONL 首行格式，以纯 Rust `rusqlite` 洁净室实现 |
| 明确排除方案 | 非商用限制项目或常驻中间人代理方案 | — | 不参考、不引入 |

## 预探测分级与四道写前硬护栏

`workbench` 在后台线程对当前副本与活动备份执行纯只读预探测：除主动覆盖每个支持平台最近 **5 个稳定版本（`N .. N-4`）**外，超出目录窗口的任意未知新版、热修构建或重打包客户端均可不限跨度地自动试探。探测结果按就绪度分为 **`L0`（签名快照精确覆盖全量通过）**、**`L1`（本地语义结构完整通过）** 与 **`L2`（核心可用，自动跳过不兼容可选增强项并展示明细）**；正式写盘前还会在锁内二次复核物理路径、运行进程、代码签名、基线来源与原件摘要。

写入前必须依次通过以下**四道硬护栏**（核心失守立即 Fail-Closed 零写盘）：

1. **Electron Fuses 与平台完整性槽对齐检查**：扫描宿主二进制与 Framework 的 `@electron/fuses` 校验位及目标平台完整性记录——凡开启嵌入式归档完整性校验（`EnableEmbeddedAsarIntegrityValidation = 1`）却无法定位可同步更新的摘要槽时，立即拒绝改写归档以防启动闪退。
2. **受改目标级伴生 `.jsc`、SRI/CSP 哈希与模块制式适配**：严格按本次计划实际改写的脚本条目逐一核查——① 可选增强条目若存在同名 `.jsc` V8 字节码遮蔽则仅跳过该增强组（`L2`），仅在必改核心入口被遮蔽且无安全上游钩子时才整包中止；② 未触碰的第三方脚本带 SRI/CSP 哈希一律放行，指向本地受改脚本的静态 HTML `integrity` 属性在暂存重包时同步重算，仅在受不可重算的外部约束锁定时阻断写入；③ 预加载脚本按原文件制式自动生成 CommonJS 或 ESM 兼容代码。
3. **`app.asar.unpacked` 声明条目与重解析点校验**：结合 ASAR 文件头声明的 `unpacked: true` 清单核验外置原生模块的路径、长度与完整性——操作系统自动生成的未声明桌面元数据文件（如 `.DS_Store`、`Thumbs.db`）不会误判为第三方篡改；严格拒绝符号链接与目录联接重定向，而由操作系统过滤驱动管理的无重定向普通文件（如 Windows WOF 压缩或云盘同步文件）仍按真实文件字节计算 SHA-256。
4. **保留原 `SourceType` 的 Oxc 语法树复验**：所有生成或改写后的 JS 均按原脚本的 `SourceType`（CJS / ESM）经 `oxc_parser` 重新解析，强制要求零语法错误且不意外引入越界模块全局引用；任何规划阶段出现的多锚点歧义均中止提交。

对于 macOS 上自带原生中文词表的 Codex 构建，仅需写入 `$CODEX_HOME/config.toml` 的 `desktop.localeOverride` 即可启用中文，**全程零归档修改、零重签**（100% 保留原厂签名与公证）；因受限系统权限暂停改包的 macOS 客户端则可直接打开内置[离线中英对照查词](../../src/features/localization/ChineseReference.tsx)，同样不会触碰应用包。

## 三大客户端的差异化适配规则

### 1. Codex Desktop

- **Windows 微软商店版便携副本保护**：检测到 `WindowsApps` 只读目录中的商店版时，绝不破坏系统权限直接改写原目录，而是引导用户克隆至用户可写目录创建受管便携副本（校验包级微软商店 `CodeIntegrity.cat` 溯源与 `codexWindowsAppContainedCore` 可启动性，自动选定权威主程序并配套双架构 `LaunchCodex.exe`）。排查 Windows 版本时严格区分 MSIX 四段包版本号与应用内部三段版本号。
- **语义 AST 菜单、语言开关与外置内置插件保护**：使用 Oxc AST 解析语言开关、菜单项与快捷键助记符的真实语法语义（跳过注释、正则字面量、模块导入路径与结构属性键名；自带原生中文菜单的构建按消息 ID 增量补齐缺漏词条并保留助记符）。外置 `openai-bundled` 插件展示元数据与归档变更纳入同一笔事务，按原件摘要隔离备份快照，完整保留 `hooks`、`mcpServers` 与 `skills`；Windows 改写归档后同步更新主程序 PE 内嵌完整性摘要槽。
- **主渲染分离架构（`webview.asar` 只读桥接）与逐条 ICU 签名复验**：针对主进程 `app.asar` 与渲染层 `webview.asar` 分离的客户端架构，管理器以**纯只读方式**解析同级 `webview.asar`，通过 Oxc AST 属性集动态定位语言 Provider、模块依赖编号及简中/台繁/港繁三套语言分块，在主包预加载脚本中以版本化独立哨兵注入桥接逻辑（`webview.asar` 保持零字节修改，覆盖推理强度、用量重置、工作树弹窗、通知与更新重启倒计时等词条；可通过 `CCA_CODEX_WEBVIEW_ASAR` 运行 `node --test scripts/test-codex-renderer.mjs` 验证）。**覆盖任意 `catalog[key]` 前，均会逐条比对现网英文原句与译文的完整 ICU 语法树（占位变量、`plural`/`select` 分支、富文本标签、`<br/>` 换行与 `''` 单引号转义）——单条签名不兼容即自动回退英文原句**，杜绝 FormatJS 渲染白屏。
- **左下角用量菜单与外置悬浮提示（`usage_menu.js`）**：[用量补丁](../../crates/adapters/codex/src/usage_menu.js)同时识别独立用量菜单（含数值与「管理用量」操作）和账号内嵌用量菜单（含用量标题、已知行标签及同行数值），在鼠标切换行复用菜单外 `rows[].hover.text` 文本节点时同步更新可见提示与无障碍读屏副本，保留倒计时原始数字并按天/时/分/秒顺序匹配（未识别提示保留原文，由 `scripts/test-codex-usage.mjs` 回归覆盖）。
- **语义化 TOML 语言配置与双向冲突保护（`LocaleFieldPatch`）**：
  - 使用 `toml_edit` 按语法树精准读写 `[desktop] localeOverride = "zh-CN"`，兼容带空格表头（`[ desktop ]`）、带引号键名与用户注释。
  - **不可变的首次撤销记录**：仅在首次写入前将原始状态（`configExistedBefore`、`desktopTableExistedBefore`、`previousValue`、`writtenValue`）持久化至共享状态目录；重复汉化不覆盖该记录，仅在干净还原或人工解除冲突后清理。
  - **双向冲突检测**：若用户后续将 `desktop.localeOverride` 手动改为其他语言（如 `"ja-JP"`），再次汉化默认保留用户设置（除非显式勾选强制覆盖）；一键还原时仅检查该单字段——未被外部改写则精确恢复原值或删除空键，已被用户改写则保留用户值并提示冲突，100% 保全用户新增的模型、服务商与项目配置。

### 2. Claude Desktop（网关与官方订阅双界面）

- **按数值语义版本号探测安装目录**：对 `app-*` 目录按数值语义版本号排序（杜绝字母序将 `app-1.0.9` 排在 `app-1.0.10` 之后），优先识别活动安装目标并核验 `Claude.exe` 与 `resources/(app|ion-dist).asar`。
- **主副双归档联合规划与动态语言白名单**：确认主程序与配套 `cowork-svc.exe` 等后台服务完全退出后，联合规划 `app.asar`（主进程与原生菜单）与 `ion-dist.asar`（前端渲染资源）。通过 Oxc AST 动态定位 BCP-47 语言白名单数组，按所选地区增量合并壳层词典、前端 `jsonCatalog` 及港繁差异词条（完整保留官方独有键、图标、枚举、结构属性与密钥字段），同步更新 Windows `Claude.exe` 双 PE 摘要槽或 macOS `Info.plist` / `Electron Framework` 66 字节摘要槽。
- **字节码上游钩子、多制式预加载与带哨兵语义复核规则**：主进程入口存在 `.jsc` 字节码时自动经上游明文 `launcher.js` 介入；预加载脚本同时识别来自 `electron` 与 `electron/renderer` 的具名、别名与命名空间导入并核对真实调用接收者。每条 `jsonCatalog` 译文均核对现网英文原句的完整 ICU 签名（不兼容自动回退英文并记录 ID）；[手工复核规则](../../crates/adapters/claude/src/reviewed)通过兄弟字段、特征字面量（如 `"secret:*"`）与语法上下文动态定位，常规显示组与条件门控组各自持有独立版本化哨兵，令牌计数与模型桥接钩子同样精确可逆。
- **官方订阅页无凭据缓存对齐（`subscription.js` + `subscription_dynamic.json`）**：网关界面直接读取本地 `ion-dist.asar` 消息，而官方订阅界面运行在 `https://claude.ai` 顶层页面。管理器在 `.vite/build/mainView.js` 写入与门户完全独立的[订阅界面对齐脚本](../../crates/adapters/claude/src/subscription.js)：
  - 仅以 `only-if-cached` 模式读取同源静态语言资源（禁止携带凭据、禁止重定向与网络回退），结合消息 ID、复核原文与模型菜单上下文匹配译文，保留套餐名与用量倍率，绝不触碰聊天正文、项目名与用户输入。
  - 带链接段落与设置行拆分为正文与链接边界逐段核对（跳过装饰图标，保留加粗标签与图标顺序，不解析 `innerHTML`、不重建 `<a>` 节点、不改写 `href` 或事件监听器；复用控件时自动撤回失效补字）。
  - [动态链接清单](../../crates/adapters/claude/src/subscription_dynamic.json)维护经核对的 154 个消息 ID 句式模板（支持具名变量、数字、换行及有限 ICU `select`/`plural` 分支，直接复用页面已渲染的金额与时间值，遇到未知结构或链接换序立即放弃替换；可通过 `node --test scripts/test-claude-subscription.mjs` 覆盖三地词库回归）。

### 3. Antigravity Desktop

- **滑动预加载锚点快路径与主窗口 AST 自动回退**：词库 `preloadAnchors` 内嵌已知版本的 `(版本, ASAR 摘要, 预加载入口)` 快路径；遇到未知新构建时，自动通过 Oxc AST 追踪窗口构造器传入的 `webPreferences.preload`，精确区分主工作台窗口与辅助弹窗（强制要求目标入口唯一且为包内可修改脚本，拒绝外置文件、软链与 `node_modules` 路径），10 类原生菜单模块逐文件按 AST 显示上下文无副作用核验。
- **纯 ASAR 表驱动运行时注入与闭合 Shadow DOM 防护**：**主程序二进制零字节改动**，在 `app.asar` 稳定入口处以幂等起止哨兵注入表驱动运行时。运行时穿透开放 Shadow DOM（组合树祖先深度上限 4096，内置与自定义宿主对归属无法验证的 `<slot>` 插槽统一 Fail-Closed 保留原文，`<slot>` 祖先保护属性动态切换时经 `assignedNodes` 双向还原并保留用户手动编辑，使用 `WeakSet` + `WeakRef` 零泄漏回收），严格隔离 `<pre>`、`<code>`、Monaco 编辑器、xterm 终端、聊天消息正文、文件树与路径面包屑；仅在 `toast-notification` 更新公告中开放完整句式 Markdown 版本号加粗匹配。
- **多副本隔离、品牌标题三态开关与字节码缓存清理**：macOS 同时识别 `/Applications` 与 `~/Applications` 下的 `com.google.antigravity` 应用包（IDE `com.google.antigravity-ide` 独立走 VSIX 通道）。提供品牌标题三态选项（默认保留英文 `Antigravity`，可选隐藏或中文化）；汉化与还原完成后自动清理 `Cache`、`Code Cache`、`GPUCache` 及 `Partitions/hub-browser-*` 等多级 Electron 缓存使界面即时生效。

## 离线词库与质量门禁（`crates/foundation/i18n-pack`）

### 词条主库与编译

[词条主库索引](../../crates/foundation/i18n-pack/catalog/index.json)在顶层统一维护单一词库版本号 `packVersion`（`clientVersions` 仅记录参考适配版本），按客户端与地区编译生成 [packs/](../../crates/foundation/i18n-pack/packs) 下的九份离线词库文件与清单。修改译文时直接编辑 [catalog/](../../crates/foundation/i18n-pack/catalog) 下对应客户端的 JSONL（每行以唯一键同时维护 `zh-CN`、`zh-TW`、`zh-HK` 三列；不同客户端同名键彼此独立）：

| 分区 | 匹配依据 | 三地分别维护的内容 |
| --- | --- | --- |
| `entries` | 键、英文原文、作用域、`staticJs` 标记 | 界面静态显示译文 |
| `jsonCatalog` | 官方消息 ID（可附已核实 `source`） | 含 ICU 参数与富文本链接标记的译文 |
| `dynamicPatterns` | 键、正则表达式、作用域 | 保留捕获组引用的动态输出模板 |
| `pluginMetadata` | 内置插件 ID | 显示名、描述、分类与等长提示词数组 |

离线编译产物随源码入库供 Rust 编译期直接嵌入；`npm run build` 与 CI `npm run test:privacy` 均会在内存中重编译并逐字节校验九包与清单，手改生成文件或漏跑编译均会直接阻断门禁：

| 命令 | 用途 |
| --- | --- |
| `npm run i18n:build` | 从主库重新编译生成 `packs/` 九包与清单（可通过 `-- --app codex\|claude\|antigravity` 单编某端至 `target/i18n-packs/<app>`） |
| `npm run i18n:check` | 在内存中重新编译并逐字节核对九包与清单一致性 |
| `npm run test:i18n` | 运行三地结构对齐、港繁差异、ICU 分支、助记符、叠词拦截与对比工具回归测试 |
| `npm run i18n:remote` | 在 `target/packs`（或 `-- --out <目录>`）生成紧凑格式热更新九包与远端清单 |
| `node scripts/compare-i18n-packs.mjs before after --out report.json` | 对比两份同格式九包快照的内容、顺序、摘要与清单差异（仅忽略 `publishedAt`） |

### 地区选择、叠词拦截与 SHA-256 钉扎热更新

| 地区代码 | 离线词库 | Codex 原生菜单 | Claude 资源目录 | Antigravity |
| --- | --- | --- | --- | --- |
| `zh-CN` | 简体中文 | `zh-CN.json` | `zh-Hans` | 简中静态与动态规则 |
| `zh-TW` | 台湾正体 | `zh-TW.json` | `zh-Hant` | 台繁静态与动态规则 |
| `zh-HK` | 香港繁体 | `zh-HK.json` | `zh-Hant`（壳层与前端注入港繁词条） | 港繁静态与动态规则 |

- **构建特性门控**：命令、词库解析、热更新与升级自动恢复统一由 [PackLocale::bundled](../../crates/foundation/i18n-pack/src/lib.rs) 裁决。默认简中构建拒绝手动选择繁体并在自动恢复时归一为 `zh-CN`；使用 `cargo build -p cca-app-manager --release --features traditional` 构建后，「更多汉化操作 → 更新词库」开放按客户端切换下次汉化语言（外部清单有独立 `zh-HK` 包时优先核验采用，缺失时校验同应用 `zh-TW` 包后结合[香港用语转换表](../../crates/foundation/i18n-pack/regions/zh-HK.json)派生兼容结果）。
- **连续叠词与语法质检**：编译与热更新打包期间，[重复词检查器](../../scripts/i18n-repetitions.mjs)逐条扫描三地译文、动态模板与插件提示词，一旦检出非原文固有的 2–16 字连续重复词组（如“电子电邮”“资料资料夹”），立即输出文件名与键名并中止构建。
- **公网 HTTPS 钉扎热更新**：独立词库热更新强制要求公网 HTTPS、禁止任何 `3xx` 重定向，先核对用户传入的 64 位清单 SHA-256，再逐包校验文件 SHA-256、客户端、语种与版本号（低于内置版本的托管包不覆盖内置译文，同版本修订可生效），全部通过 `lint_pack` 占位符、结构标识符、动态捕获组与冲突检查后，在跨进程锁内先落盘摘要命名文件再原子替换清单（中途失败完整保留旧快照）。

### 跨模块保护分析与加密增量缓存

对 Claude 等大型归档进行静态 JS 替换前，[模块批次分析器](../../crates/foundation/i18n-pack/src/js_patch/archive.rs)基于对齐 Node.js v24 模块解析规范的 `js_module_resolver` 构建全归档跨文件依赖图（[graph.rs](../../crates/foundation/i18n-pack/src/js_patch/graph.rs)、[calls.rs](../../crates/foundation/i18n-pack/src/js_patch/calls.rs)、[properties.rs](../../crates/foundation/i18n-pack/src/js_patch/properties.rs) 采用分页紧凑索引与 65,536 节点分区队列传播，建图完成后无候选替换的只读依赖模块可提前释放源码内存，超 `2 MiB` 只读文件执行线性静态导入扫描，未收敛或动态未知路径一律保守保护）。

大于 `1 MiB` 的 JS 批次依次查询[进程内有界 LRU 缓存](../../crates/foundation/i18n-pack/src/js_patch/cache.rs)（逐模块扫描上限 `16,384` 项 / `24 MiB`，整包保护求解上限 `4` 项 / `32 MiB`，独立扫描最多 3 线程并行并按原序归并）与管理器[本地加密磁盘缓存](../../crates/workbench/src/analysis_cache.rs)（缓存不存完整源文件、AST 或译文，每次命中后仍重验源码 SHA-256 并用当前词典实时生成补丁）：

- **严守 R8 只读零写盘纪律**：只读扫描、变更预览与后台兼容性预探测**仅查询已存在的磁盘缓存条目，未命中时仅在内存计算，绝不创建目录、密钥或 `cache.lock` 锁文件**；仅在用户显式发起补丁写操作时才允许向 `<SharedStateRoot>/js-analysis-cache` 持久化分析结果。缓存键同时绑定记录类别、格式版本与[分析引擎构建指纹](../../crates/foundation/i18n-pack/build.rs)，解析器或求解器升级后旧缓存自动失效。
- **跨平台 AEAD 加密密封与有界配额**：磁盘缓存统一加密（Windows 使用当前用户 DPAPI，macOS 与 Linux 使用私有目录下 `0600` 独立密钥加 `ChaCha20-Poly1305`，[seal.rs](../../crates/workbench/src/analysis_cache/seal.rs) 将 AAD 绑定预期文件键，[codec.rs](../../crates/foundation/i18n-pack/src/js_patch/codec.rs) 二次校验长度、词典槽位与 UTF-8 字符边界；校验失败或锁争用自动退回内存实时重析）。单对象原始载荷上限 **32 MiB**，磁盘最多保留 **32 个**加密文件、总容量上限 **128 MiB**，写缓存时自动清理超 **30 天**条目与异常暂存并按写入时间淘汰旧项。

## 单事务叠层写入与语言冲突恢复

- **单事务 `AsarOverlay` 叠层与组件解耦**：汉化与进程内配置门户统一在经 SHA-256 校验的同版 `BackupSet` 原件视图上按序分层规划，主包与副包各自独立决策执行 `KeepLive`、`RestoreExactStock` 或 `RepackStock`，经四道写前护栏对合成视图整体复核后在同一笔 WAL 事务内原子提交。「单独关闭汉化（保留插件）」「单独移除插件（保留汉化）」与「完整还原原版」严格正交解耦。
- **双布局可达的 Codex 语言冲突处理**：当外部手动修改 Codex `config.toml` 的 `desktop.localeOverride` 触发双向保护提示时，用户可在默认布局「高级工具 → 词库与路径」或侧栏布局对应副本的词库面板点击「处理 Codex 语言设置冲突」——执行前精确核对当前选定副本与冲突状态，确认解除后保留用户当前自选语言并安全结清首次撤销基线。
