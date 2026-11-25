# 路线图与验收标准

[架构设计](ARCHITECTURE.md) · [安装生命周期](design/lifecycle.md) · [文件事务与恢复](design/transactions.md) · [模型核验](design/verification.md)

## 自动化回归测试套件

套件 A、B、C 在隔离的临时目录中使用模拟的 Electron 客户端环境运行，绝不改动开发者本机的真实软件；套件 D、E 的联网与安装测试使用本机回环模拟服务，系统安装程序则使用可模拟不同退出状态的测试替身。各套件按对应里程碑逐步交付：

1. **套件 A — 标准汉化与完整还原回环（Codex / Claude / Antigravity 均已通过）**
   - 流程：计算初始目录全量 SHA-256 快照 → 一键汉化 → 验证补丁生效、外置解包目录（`unpacked`）与符号链接无丢失、可执行文件长度不变且内嵌哈希匹配（Antigravity 为纯 ASAR 注入且主程序字节零变更）、代码关键字未被误改 → 重复执行汉化（验证幂等，不覆盖初始备份集与首次语言撤销记录）→ 一键还原 → 验证整个目录与初始快照 **100% 字节一致**。
2. **套件 B — 用户后续修改的双向冲突保护与精准撤销（Codex 已通过）**
   - 流程：初始快照 → 一键汉化 → 模拟用户在 `config.toml` 中新增模型、服务商、项目配置和注释（同时覆盖手动改回其他语言如 `"ja-JP"`，以及带空格表头 `[ desktop ]` 与带引号键名）→ 再次汉化（验证保留用户手动设置的 `"ja-JP"`，不强行改回 `"zh-CN"`，且不破坏首次撤销基线）→ 一键还原 → 验证：① 程序与资源文件完全还原至初始状态；② 未手动改过语言时正确撤销 `desktop.localeOverride`，手动改过时保留用户值并提示冲突；③ 用户新增的全部配置与注释完整保留。
3. **套件 C — 崩溃恢复、终态收尾、跨进程锁与七态基线（M1 已通过）**
   - **准备阶段（`PREPARING`）中断**：① 目标文件未被修改时，先将日志更新为已回滚（`ROLLED_BACK`），再写入审计日志，最后清理临时文件与操作前快照；② 目标文件已被外部改动时，保留现场并转入人工处理状态（`RECOVERY_BLOCKED_EXTERNAL_CHANGE`）。
   - **终态已写入但审计或清理前崩溃（覆盖已提交与已回滚两种终态）**：模拟崩溃后连续重启两次，验证目标文件丝毫未动、审计日志中该事务恰好记录一次（不漏记也不重复），且残留临时文件全部清空。
   - **已汉化版本 A 升级到版本 B 时中断，且回滚途中再次中断**：验证回滚恢复到本次操作前的版本 A（而不是退回最原始的出厂备份），即使回滚中途再次崩溃，重启后仍能完整回到版本 A，且不会误判为外部修改。
   - **锁内重读消除并发误判**：实例 B 抢锁前看到实例 A 正在提交，等 B 拿到锁时 A 已提交完成；验证 B 重读日志后保留 A 的成果，不误回滚。
   - **受阻状态持续拦截**：崩溃后文件被外部升级改动时，恢复立即中止并持久记录受阻状态；后续重启与新写入操作持续拦截，直到用户确认并人工解除。
   - **跨进程、跨发行版互斥锁**：启动两个独立操作系统进程并发操作同一目录，验证内核文件锁互斥有效，且不同事务的临时文件互不干扰。
   - **七种基线状态与签名分界**：验证无官方签名安装完成“记录本机初始状态 → 汉化 → 还原 → 再汉化”闭环；验证新版本结构完整但签名未通过时，归入“未验证版本变化（`UnverifiedVersionChange`）”并保留旧备份集，只有用户明确确认后才建立新的本机初始基线；同时覆盖官方基线、官方升级、更新不完整和未知外部修改四种状态。
4. **套件 D — 模型与接口核验测试（基础传输与 L0 校验已前置，完整版在 M3B 验收）**
   - 使用本机回环 HTTP 服务验证：① 远程明文 `http://` 在联网前即被拦截，仅放行 `https://` 与本机回环；② OpenAI、Anthropic 与 Gemini 三协议遇到 3xx 跨源重定向均默认拦截且绝不发送鉴权头，同时对返回的重定向目标与上游错误正文脱敏；③ 三协议 L0 模型列表解析准确，遇到返回 HTTP 200 的 HTML 登录页、错误 JSON 或截断响应体一律判为无效；④ Claude 正常命中提示词缓存（Prompt Cache）时按总输入 Token 口径核算不误报；⑤ L1–L3 协议解析与三态统计结论映射准确。
5. **套件 E — 桌面端与命令行工具全生命周期回归（M2.2-L 已签收）**
   - 使用本地模拟下载源与模拟安装包验证：① 多源故障自动切换、断点续传、SHA-256 校验失败立即拦截以及跨源重定向拦截；② Codex 便携安装包首次安装 → 汉化 → 升级到新版本并衔接汉化；③ 配套命令行工具独立安装、升级与精准卸载（不污染用户全局配置）；④ 目标目录尚不存在时双实例并发首次安装抢锁；系统安装程序成功但本工具丢失退出状态时，重启先查系统实际版本而不重复执行；⑤ 多个命令行工具共用同一个用户 `PATH` 目录时，卸载其一保留该条目；⑥ 分级卸载预览与实际删除核验：默认模式（L1 + L2）完整删除程序本体与工具状态，100% 保留用户配置和聊天记录，拒绝通过符号链接越界删除，勾选 L4 必须二次确认；⑦ 旧目录移走后、新目录发布前崩溃时，重启可依据记录的指纹恢复可用版本；⑧ 镜像源同时伪造安装包与哈希时，依靠独立校验的清单摘要或签名将其拦截。

## 测试代码分布

- 套件 A、B 以及便携副本并发与共享配置锁测试：[workbench/tests/codex_localization.rs](../crates/workbench/tests/codex_localization.rs) · [workbench/tests/suite_a_claude_antigravity.rs](../crates/workbench/tests/suite_a_claude_antigravity.rs)
- 套件 E 全生命周期引擎回归测试：[installer/tests/suite_e_offline.rs](../crates/engines/installer/tests/suite_e_offline.rs) · [installer/tests/suite_e_network.rs](../crates/engines/installer/tests/suite_e_network.rs) · [workbench/tests/suite_e_lifecycle.rs](../crates/workbench/tests/suite_e_lifecycle.rs)
- 桌面端真实 Tauri IPC 契约测试：[src-tauri/tests/](../src-tauri/tests)
- 套件 C 状态机与跨进程移交测试：[electron-state/src/tests.rs](../crates/engines/electron-state/src/tests.rs) · [electron-state/tests/multiprocess_lock.rs](../crates/engines/electron-state/tests/multiprocess_lock.rs)
- 通用事务与路径锁边界测试：[tx-engine/src/journal.rs](../crates/foundation/tx-engine/src/journal.rs) · [tx-engine/src/shared_state.rs](../crates/foundation/tx-engine/src/shared_state.rs)
- 审计日志持久化写入、去重与损坏尾部修复测试：[workbench/src/audit_store.rs](../crates/workbench/src/audit_store.rs)
- 模型核验防重定向与严格响应结构测试：[verifier/src/lib.rs](../crates/engines/verifier/src/lib.rs)

## 分阶段交付计划

| 里程碑 | 当前状态 | 交付内容 | 验收条件 |
|---|---|---|---|
| **M1：安全底座与统一编排层** | **已完成** | `tx-engine`、`asar-core`、`i18n-pack`、`electron-state` 与 `workbench` | `cargo test --workspace --locked` 与套件 C 全部通过（生产级系统代码签名接入另行验收） |
| **M2.1：Codex 单端汉化与便携副本闭环** | **已签收** | Codex 便携副本先锁后建、全目录复制前后一致性校验、`Codex.exe` 启动完整性校验、两阶段发布与重启后桌面路径自动收尾/冲突保留、自定义与默认目录并存时的扫描优先选择、防损坏安装清单覆盖、`enable_i18n` 与词法菜单补丁、`Codex.exe` 哈希同步、`toml_edit` 双向冲突保护、同根与独立 `CODEX_HOME` 跨安装共享配置事务阻断与 WAL 冲突清理、桌面 IPC | 套件 A、B、四文件崩溃恢复、同根共享配置四文件中断交接、便携副本并发首次创建/复制期防混版/发布后重启桌面路径恢复与冲突保留/损坏清单保护、自定义与默认副本并存重启闭环及桌面 IPC 全部通过并签收 |
| **M2.2-L：全生命周期安装引擎（`engines/installer`）** | **已签收** | 新增 `crates/engines/installer`（开放清单与信任分离、多源断点续传下载器、流式限额离线导入、防越界 ZIP 解压、未受管非空目录与升级期受保护用户数据目录拒绝覆盖、两代目录切换与重命名空窗/同步回滚同内容包判定恢复、独立命令行工具单次读入校验/事务归属校验/未提交 WAL 恢复与共享 `PATH` 持久化引用计数、系统安装程序删包后与已完成标记先核后删、L1/L4 重合与并存安装及未登记待恢复副本拦截、L4 并发目录锁与锁内复核、登记锁内原子 `install_id` 归属绑定与跨根拒绝、锁内重算且绑定包摘要的 `plan_digest`、可重放卸载日志与首屏直接恢复、审计后原子语言撤销收尾）、`workbench` 跨层统一收尾（含共享语言配置 WAL 跨副本与进程守卫保护、`dest` 暂缺与嵌套目录及多安装优先扫描恢复）与升级衔接汉化、桌面 IPC 与 Tab 2 界面 | 套件 E 全部 8 项场景、ZIP 安全用例、全部多副本并存/共享配置 WAL/登记锁正反向顺序绑定/升级保护/CLI 单次读入与事务恢复/同内容异封装回滚/Tab 2 重启恢复回归、Codex 升级衔接汉化与桌面端 IPC 全部通过并签收（真实 OS 安装程序与注册表/壳层 `PATH` 绑定留待 M4 实机阶段接入） |
| **M2.2-H：实机前置工程加固** | **已完成（待复验）** | Codex `26.915+` / `26.1120+` Windows 双 EXE 权威入口解析（优先 `AppxManifest.xml` `<Application Id="App" Executable>`，再按 `ChatGPT.exe` > `Codex.exe` 与内嵌 ASAR 哈希消歧，跳过 `.ccalnch`/`.camlnch` 包装器与 `OpenAI.CodexPrimaryRuntime.*`）、安全便携启动规划/命令（随包 `CODEX_CLI_PATH`、`CODEX_SPARKLE_ENABLED=false`、用户主目录 `CWD`、符号链接/越界阻断、已登记 GUI 消失时在直接规划与 `scan_all_apps(false)` 扫描后均保留登记冲突并拒绝回退辅助 `Codex.exe`、仅 Windows 便携版可见的 Tab 1「安全启动便携版」按钮，并在克隆与升级换目录前均强制校验 `codexWindowsAppContainedCore` 可启动性）；便携升级零丢失保全（兼容无 `cca-owned-files.txt` 的 M2.2-L 旧版与仅登记于 `registered-installations.json` 的旧版商店副本原位升级、处理 ZIP 内自带清单、保全中断重放幂等原子替换，MSIX 便携克隆同步登记 `ManagedInstallRecord`）；包级可信商店 `AppxBlockMap.xml` 溯源绑定（通用 ASAR 解析器默认禁用盘上 BlockMap，首次接纳须经 `verify_store_package_provenance` 绑定系统登记 `Get-AppxPackage` 包根、`SignatureKind=Store`/`Status=Ok` 与 `AppxMetadata\CodeIntegrity.cat` Marketplace 签名，单靠已签 EXE 拒信；克隆后核对目录外 `store-provenance.json` 摘要，旧版 `287e3b8` 副本可与本机已验真商店包核对补建来源记录或给出重新克隆/原地升级指引；ZIP 升级及换目录中断恢复均在 `dir-publish` 可重放收尾删标记前清理旧来源记录并处理清理失败）；`SignatureVerifierRegistry` 生产/测试双模式默认接入 `AppState::production()`（Windows Authenticode 兼容带引号 DN 的 `OpenAI OpCo, LLC` + `Microsoft ID Verified CS AOC CA` 与商店 MSIX 发布者双剖面并锚定产品身份，macOS `codesign`+`spctl` 支持二进制 `bplist00` `Info.plist`）；目标根目录作用域与跨副本共享配置恢复前 `ChatGPT.exe` 进程守卫（任何副本运行均在首次恢复写入前阻断且共享 WAL 回滚期自身进入 `OperationPhase::Committing` 退出阻断）；多操作嵌套安全的 `OperationStateTracker` + `QuitPolicy`（接入 `CloseRequested` 与 `RunEvent::ExitRequested`，全阻塞 IPC 改为 `#[tauri::command(async)]`）；结构化 `IpcError { code, message }` 与前后端统一错误码/双层文案 | 实机前置护栏单测与集成回归（旧版无清单升级/旧版已登记商店副本原位升级/旧版 `287e3b8` 副本可信补建与指引/中断保全重试/ZIP 预置清单、官方商店双 EXE + 包级溯源 `AppxBlockMap.xml` 正反例/单签 EXE 拒信/篡改拒签、ZIP 换目录中断恢复清来源及清理失败重放、缺失已登记 GUI 经 `scan_all_apps(false)` 后仍拒退辅助 EXE、缺随包 CLI 克隆拒建、跨副本 `ChatGPT.exe` 运行阻断且共享 WAL 回滚期持有 `QuitPolicy::Block`、本机 `ConstrainedLanguage` 实测真实商店包 `26.1120.5083.0`、`OpenAI OpCo, LLC` 验签、嵌套 `QuitPolicy` 与结构化 `IpcError` 桌面 IPC、前端双层文案测试）全通过，`cargo fmt`/`cargo check`/`npm run build` 全绿 |
| **M2.2–M2.4：Claude / Antigravity 汉化与 Tab 1 完善** | **已完成（待复验）** | `tx-engine` 防管道死锁有界子进程捕获（共享状态 + 条件变量严格受 `total_timeout` 约束，父进程先退而孙进程占管道时不丢已读字节并诚实报超时，含 Windows 代码页回退）；Claude 数值版本号探测（`app-1.0.10 > app-1.0.9` 并按含 `Claude.exe` 完整目录优先排序）、双包词法安全替换（保护常规下标、可选链与带括号下标 `map?.[("...")]`、计算属性/方法/解构键、`in` 运算符及无初值计算类字段 `class C { ["..."]; }` 与引号键结构陷阱，配真实 Node.js 运行时回归）、双槽位 `Claude.exe` 哈希同步、`cowork-svc.exe` 进程守卫与 macOS `.app` 二进制 `Info.plist` + `Electron Framework` 66 字节摘要槽事务同步、旧版 `e49ecb9` 双 ASAR 备份在原版未改时无损归档并升级为完整包元数据备份及 100% 字节级还原；Antigravity 纯 ASAR 哨兵运行时注入（多 `preload.js` 仅按显式 `package.json` `"main"` 目录消歧、缺 `main` 或歧义一律拒改；内置不可覆盖的 `[data-testid="user-input-step"]`/`[data-testid="planner-response-text"]`/开放 `ShadowRoot` 直系文本/`contenteditable=""`/`role="textbox"` 与消息区隔离并配真实 Node.js DOM 回归；只读 `Antigravity.exe` 验签透传且主程序字节零改；macOS `PlistOnly` 首次写入与幂等重跑清缓存前均检测活动 `Electron Framework` 66 字节摘要槽并零写入拒绝；`BrandTitleMode` 与防符号链接多级缓存清理）；与恢复逻辑共用 `PortableStagingRecord::validate_for_recovery` 的只读 `ConfigHealth`（缺恢复必需字段的 `portable-staging.json` 报 `corrupt_publish_marker` 错误、前端 `Promise.allSettled` 容错刷新）；16 KiB 严格尾读与拒收 `+build` 元数据的严格数值版本白名单诊断包导出；前后端一致支持含空格、撇号、单/双引号终止与 JSON 双反斜杠用户名的隐私脱敏及 Tab 1 全量桌面 IPC | Claude 版本排序、两客户端 Windows/macOS `.app` 套件 A（含双包哈希同步、二进制 plist + 66 字节框架槽同步、纯 ASAR 首次与幂等重跑遇活动框架槽拒绝且保缓存、旧版 `e49ecb9` 双 ASAR 备份手动备份与直接汉化无损升级、只读 exe 验签透传、故障回滚与幂等重跑）、真实 Node.js 运行时（含带括号下标与无初值类字段）/DOM（含 `[data-testid="user-input-step"]` 与 `[data-testid="planner-response-text"]`）测试、5 MiB 与孙进程管道超时测试、16 KiB 诊断防 `+build` 泄密测试、`ConfigHealth` 截断暂存标记测试、桌面 IPC 与 10 项前端构建/隐私（含单引号含空格用户名）/容错刷新测试全通过 |
| **M3A：多服务商接口配置与构建期发行版定制** | **待启动** | 新建 `crates/engines/connections`、构建期发行版配置与品牌注入、Tab 3 前后端双层端点锁定、Claude Code / Claude Desktop / Codex 专项防错配置、系统钥匙串、深链白名单与 Tab 3 界面 | 社区版与锁定版双形态编译及越权拒绝测试、SQLite/TOML 配置测试全部通过 |
| **M3B：四层模型核验引擎** | **基础防泄密与 L0 已前置加固，L1–L3 待启动** | 扩展 `crates/engines/verifier`（L1 协议一致性与缓存计量、L2 三层上下文海捞针、L3 独立基线统计对照与客观边界提示）及 Tab 4 界面（任意发行版均保持只读与自由测点） | 套件 D 完整版测试全部通过 |
| **M4：跨平台实机验证与可信发布** | **待启动** | macOS 实机签名与 Electron 37+ 摘要槽位验证、词库远程 SHA-256 热更新、GitHub Actions 正式发布流程（双平台安装包、`SHA256SUMS.txt` 与构建来源证明） | Windows / macOS CI 与发布构建全部通过，安全与致谢文档齐备 |
