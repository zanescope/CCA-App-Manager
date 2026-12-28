# 路线图与验收标准

[架构设计](ARCHITECTURE.md) · [安装生命周期](design/lifecycle.md) · [文件事务与恢复](design/transactions.md) · [接口配置与发行版定制](design/connections.md) · [客户端快捷入口](design/client-portal.md) · [M2.5 架构整固](design/architecture-review-m2.5.md) · [模型核验](design/verification.md)

M4 的下一步见 [macOS 实机交接（2026-12-18）](acceptance/macos-handoff-2026-12-18.md)。CCA 管理器 1.x.x 没有 Apple Developer ID，先验收真实下载、首启和升级。2.x.x 计划接入 Developer ID Application 签名、公证和装订，增验从 1.x.x 升级后的凭据访问。[初始盘点与 29 项用例](acceptance/macos-readiness-2026-12-18.md)保留处理前的依据。

## 架构重构验收

[Phase 0 至 Phase 4 联合记录](acceptance/phase-4-joint-acceptance-2026-12-29.md)汇总本地提交、九道门禁、样本与平台限制。[macOS 交接](acceptance/macos-handoff-2026-12-18.md#phase-4-联合复验)分开记录两种 CPU、真实 GUI、挂载与运行时。ARM64 Windows 的本机运行、Linux 桌面环境和平台签名验证保留独立回执。发布和兼容数据写入需单独授权。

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
4. **套件 D — 模型与接口核验测试（Windows 本机完整版已签收）**
   - 使用本机回环 HTTP 服务验证：① 远程明文 `http://` 在联网前即被拦截，仅放行 `https://` 与本机回环；② OpenAI、Anthropic 与 Gemini 三协议遇到 3xx 跨源重定向均默认拦截且绝不发送鉴权头，同时对返回的重定向目标与上游错误正文脱敏；③ 三协议 L0 模型列表解析准确，遇到返回 HTTP 200 的 HTML 登录页、错误 JSON 或截断响应体一律判为无效；④ Claude 正常命中提示词缓存（Prompt Cache）时按总输入 Token 口径核算不误报；⑤ L1–L3 协议解析、三档长上下文和三态统计结论映射准确；⑥ 两种构建配置均在 Windows WebView2 验证预算确认、真实命令、切页回看、清空密钥和脱敏审计。[套件 D 验收记录](acceptance/m3b-windows-suite-d.json)
5. **套件 E — 桌面端与命令行工具全生命周期回归（M2.2-L 已签收）**
   - 使用本地模拟下载源与模拟安装包验证：① 多源故障自动切换、断点续传、SHA-256 校验失败立即拦截以及跨源重定向拦截；② Codex 便携安装包首次安装 → 汉化 → 升级到新版本并衔接汉化；③ 配套命令行工具独立安装、升级与精准卸载（不污染用户全局配置）；④ 目标目录尚不存在时双实例并发首次安装抢锁；系统安装程序成功但本工具丢失退出状态时，重启先查系统实际版本而不重复执行；⑤ 多个命令行工具共用同一个用户 `PATH` 目录时，卸载其一保留该条目；⑥ 分级卸载预览与实际删除核验：默认模式（L1 + L2）完整删除程序本体与工具状态，100% 保留用户配置和聊天记录，拒绝通过符号链接越界删除，勾选 L4 必须二次确认；⑦ 旧目录移走后、新目录发布前崩溃时，重启可依据记录的指纹恢复可用版本；⑧ 镜像源同时伪造安装包与哈希时，依靠独立校验的清单摘要或签名将其拦截。

## 测试代码分布

- 套件 A、B 以及便携副本并发与共享配置锁测试：[workbench/tests/codex_localization.rs](../crates/workbench/tests/codex_localization.rs) · [workbench/tests/suite_a_claude_antigravity.rs](../crates/workbench/tests/suite_a_claude_antigravity.rs)
- 套件 E 全生命周期引擎回归测试：[installer/tests/suite_e_offline.rs](../crates/engines/installer/tests/suite_e_offline.rs) · [installer/tests/suite_e_network.rs](../crates/engines/installer/tests/suite_e_network.rs) · [workbench/tests/suite_e_lifecycle.rs](../crates/workbench/tests/suite_e_lifecycle.rs)
- 桌面端真实 Tauri IPC 契约测试：[src-tauri/tests/](../src-tauri/tests)
- 套件 C 状态机与跨进程移交测试：[electron-state/src/tests.rs](../crates/engines/electron-state/src/tests.rs) · [electron-state/tests/multiprocess_lock.rs](../crates/engines/electron-state/tests/multiprocess_lock.rs)
- 通用事务与路径锁边界测试：[tx-engine/src/journal.rs](../crates/foundation/tx-engine/src/journal.rs) · [tx-engine/src/shared_state.rs](../crates/foundation/tx-engine/src/shared_state.rs)
- 审计日志持久化写入、去重与损坏尾部修复测试：[workbench/src/audit_store.rs](../crates/workbench/src/audit_store.rs)
- 套件 D 模型核验：[L0 防重定向与响应结构](../crates/engines/verifier/src/lib.rs) · [L1–L3 回环协议与统计](../crates/engines/verifier/tests/evidence.rs) · [模型核验的 Windows WebView2 整链](../src-tauri/tests/deep_verification_webview.rs)

## 分阶段交付计划

| 里程碑 | 当前状态 | 交付内容 | 验收条件 |
|---|---|---|---|
| **M1：安全底座与统一编排层** | **已签收** | `tx-engine`、`asar-core`、`i18n-pack`、`electron-state` 与 `workbench` | `cargo test --workspace --locked` 与套件 C 全部通过（生产级系统代码签名接入另行验收） |
| **M2.1：Codex 单端汉化与便携副本闭环** | **已签收** | Codex 便携副本先锁后建、全目录复制前后一致性校验、`Codex.exe` 启动完整性校验、两阶段发布与重启后桌面路径自动收尾/冲突保留、自定义与默认目录并存时的扫描优先选择、防损坏安装清单覆盖、`enable_i18n` 与词法菜单补丁、`Codex.exe` 哈希同步、`toml_edit` 双向冲突保护、同根与独立 `CODEX_HOME` 跨安装共享配置事务阻断与 WAL 冲突清理、桌面 IPC | 套件 A、B、四文件崩溃恢复、同根共享配置四文件中断交接、便携副本并发首次创建/复制期防混版/发布后重启桌面路径恢复与冲突保留/损坏清单保护、自定义与默认副本并存重启闭环及桌面 IPC 全部通过并签收。`enable_i18n` 门控专项已关闭。正式回归覆盖 127/128/129 层转导、闭包后写与循环回边、解构和容器别名改写 `get`、删除自有方法后回落至原型缓存、来源不明时拒写，以及真门控与普通缓存并存 |
| **M2.2-L：全生命周期安装引擎（`engines/installer`）** | **已签收** | 新增 `crates/engines/installer`（开放清单与信任分离、多源断点续传下载器、流式限额离线导入、防越界 ZIP 解压、未受管非空目录与升级期受保护用户数据目录拒绝覆盖、两代目录切换与重命名空窗/同步回滚同内容包判定恢复、独立命令行工具单次读入校验/事务归属校验/未提交 WAL 恢复与共享 `PATH` 持久化引用计数、系统安装程序删包后与已完成标记先核后删、L1/L4 重合与并存安装及未登记待恢复副本拦截、L4 并发目录锁与锁内复核、登记锁内原子 `install_id` 归属绑定与跨根拒绝、锁内重算且绑定包摘要的 `plan_digest`、可重放卸载日志与首屏直接恢复、审计后原子语言撤销收尾）、`workbench` 跨层统一收尾（含共享语言配置 WAL 跨副本与进程守卫保护、`dest` 暂缺与嵌套目录及多安装优先扫描恢复）与升级衔接汉化、桌面 IPC 与 Tab 2 界面 | 套件 E 全部 8 项场景、ZIP 安全用例、全部多副本并存/共享配置 WAL/登记锁正反向顺序绑定/升级保护/CLI 单次读入与事务恢复/同内容异封装回滚/Tab 2 重启恢复回归、Codex 升级衔接汉化与桌面端 IPC 全部通过并签收（真实 OS 安装程序与注册表/壳层 `PATH` 绑定留待 M4 实机阶段接入） |
| **M2.2-H：实机前置工程加固** | **已签收** | Codex `26.915+` / `26.1120+` Windows 双 EXE 权威入口解析（优先 `AppxManifest.xml` `<Application Id="App" Executable>`，再按 `ChatGPT.exe` > `Codex.exe` 与内嵌 ASAR 哈希消歧，跳过 `.ccalnch`/`.camlnch` 包装器与 `OpenAI.CodexPrimaryRuntime.*`）、安全便携启动规划/命令（随包 `CODEX_CLI_PATH`、`CODEX_SPARKLE_ENABLED=false`、用户主目录 `CWD`、符号链接/越界阻断、已登记 GUI 消失时在直接规划与 `scan_all_apps(false)` 扫描后均保留登记冲突并拒绝回退辅助 `Codex.exe`、仅 Windows 便携版可见的 Tab 1「安全启动便携版」按钮，并在克隆与升级换目录前均强制校验 `codexWindowsAppContainedCore` 可启动性）；便携升级零丢失保全（兼容无 `cca-owned-files.txt` 的 M2.2-L 旧版与仅登记于 `registered-installations.json` 的旧版商店副本原位升级、处理 ZIP 内自带清单、保全中断重放幂等原子替换，MSIX 便携克隆同步登记 `ManagedInstallRecord`）；包级可信商店 `AppxBlockMap.xml` 溯源绑定（通用 ASAR 解析器默认禁用盘上 BlockMap，首次接纳须经 `verify_store_package_provenance` 绑定系统登记 `Get-AppxPackage` 包根、`SignatureKind=Store`/`Status=Ok` 与 `AppxMetadata\CodeIntegrity.cat` Marketplace 签名，单靠已签 EXE 拒信；PowerShell 5.1 验签与商店探针按 `%WINDIR%\System32\WindowsPowerShell\v1.0\Modules` 绝对路径导入系统模块并清除子进程 `PSModulePath` 免疫 PowerShell 7 `FormatXmlUpdateException`；克隆后核对目录外 `store-provenance.json` 摘要，旧版 `287e3b8` 商店副本在 `WindowsApps` 父目录不可枚举的普通账户下亦可通过系统登记的 `Get-AppxPackage` `InstallLocation` 直读定位官方商店源，支持只读 `has_compatible_backup` 验真启亮还原按钮并在汉化/备份/还原入口自动补建来源记录或给出重新克隆/原地升级指引；ZIP 升级及换目录中断恢复均在 `dir-publish` 可重放收尾删标记前清理旧来源记录并处理清理失败）；`SignatureVerifierRegistry` 生产/测试双模式默认接入 `AppState::production()`（Windows Authenticode 兼容带引号 DN 的 `OpenAI OpCo, LLC` + `Microsoft ID Verified CS AOC CA` 与商店 MSIX 发布者双剖面并锚定产品身份，macOS `codesign`+`spctl` 支持二进制 `bplist00` `Info.plist`）；目标根目录作用域与跨副本共享配置恢复前 `ChatGPT.exe` 进程守卫（任何副本运行均在首次恢复写入前阻断，共享 WAL 回滚期进入 `OperationPhase::Committing`，安装根与共享根在汉化/还原/备份/便携克隆/ZIP 升级预检与卸载预检的全部终态 WAL 审计收尾均统一进入 `OperationPhase::Finishing` 退出阻断）；多操作嵌套安全的 `OperationStateTracker` + `QuitPolicy`（接入 `CloseRequested` 与 `RunEvent::ExitRequested`，全阻塞 IPC 改为 `#[tauri::command(async)]`）；结构化 `IpcError { code, message }` 与前后端统一错误码/双层文案 | 实机前置护栏单测与集成回归（旧版无清单升级/旧版已登记商店副本原位升级/旧版 `287e3b8` 副本含「父目录不可枚举、系统登记 `InstallLocation` 可读」的只读 `has_compatible_backup` 与汉化/还原自动补建及指引/中断保全重试/ZIP 预置清单、官方商店双 EXE + 包级溯源 `AppxBlockMap.xml` 正反例/单签 EXE 拒信/篡改拒签、ZIP 换目录中断恢复清来源及清理失败重放、缺失已登记 GUI 经 `scan_all_apps(false)` 后仍拒退辅助 EXE、缺随包 CLI 克隆拒建、跨副本 `ChatGPT.exe` 运行阻断且共享 WAL 回滚期与汉化/ZIP 升级预检终态 WAL 审计收尾期均持有 `QuitPolicy::Block`、模拟 PowerShell 7 污染 `PSModulePath` 及本机 `ConstrainedLanguage` 实测真实商店包 `26.1120.5083.0` 与 `InstallLocation` 发现、`OpenAI OpCo, LLC` 验签、嵌套 `QuitPolicy` 与结构化 `IpcError` 桌面 IPC、前端双层文案测试）全通过并签收，`cargo fmt`/`cargo check`/`npm run build` 全绿 |
| **M2.2–M2.4：Claude / Antigravity 汉化与 Tab 1 完善** | **已签收** | `tx-engine` 防管道死锁有界子进程捕获（共享状态 + 条件变量严格受 `total_timeout` 约束，父进程先退而孙进程占管道时不丢已读字节并诚实报超时，含 Windows 代码页回退）；Layer 1 共享归档模块解析底座 `i18n-pack::js_module_resolver`（对齐 Node.js v24 默认条件集、JSON 声明序条件匹配、`exports` 无效首项跳过回退数组、`PATTERN_KEY_COMPARE` `*` 优先级、声明包作用域 `#imports`（含目标 `?query`/`#hash` 解析）与循环终止、包自引用、显式 `.jsx` 与隐式扩展名分离、包映射与直接相对路径的百分号解码边界、按目标模块格式区分的 `canonical_module_cache_key_for_format`（CJS 单例跨 `?query`/`#hash` 与 `createRequire` 共享、ESM 折叠空 `?`/`#` 并归一映射查询片段）、`require.resolve(spec, { paths })`、unpacked/symlink `package.json` 缺失登记及显式运行时加载边按需纳入），由 `i18n-pack::js_patch`（Claude/Codex 共享）与 `adapter-antigravity::preload_resolver` 共同复用；`js_patch` 支持 `export *` 传递 `'module.exports'`、共享 `require.cache`/`Module._cache` 实时写读、CJS 顶层 `arguments[1]` 与 `module.require.bind/call` 接收者目录绑定、2 参 `require.resolve({ paths })`、超 2 MiB 只读文件线性静态导入扫描（识别 `createRequire` 与动态边界，追踪导出函数或方法的返回值、回调实参及全局对象与未被遮蔽的同名变量，且对 `unpacked` 外部省略不误杀同模块无关局部菜单 `label`），同步完善 Codex `enable_i18n` AST 门控（只改写能确认接收者的门控，容器别名失效或写入来源不明确时拒绝归档，保留可确认的别名写与 `Array.prototype.push`、基于逆向依赖工作表的任意深度 CJS/ESM 转导与超预算未收敛模块 fail-closed 毒化、`!(touch(), 1)` 副作用保留）；Claude 数值版本号探测、双槽位 `Claude.exe` 哈希同步、`cowork-svc.exe` 进程守卫、macOS `.app` 二进制 `Info.plist` + `Electron Framework` 66 字节摘要槽事务同步与主副双 ASAR 联合规划；Antigravity 纯 ASAR 方案拆分为 `runtime.rs`（跨作用域同源异译词库冲突拒收、字面量 `$&` 安全替换、组合树祖先上限 4096、内置与自定义可挂载影子树宿主（`div`/`section`/`span`/`x-*` 等）对归属无法验证的插槽保留原文，外层对话框或开放影子树不能授权改写内层用户消息、开影子树内 `<slot>` 祖先保护属性动态变更经 `assignedNodes` 双向还原并保留用户手动编辑、宿主断连重挂重新登记、最迟触发 ShadowRoot 巡检及 `WeakSet`+`WeakRef` 零泄漏卸载回收）、`preload_resolver.rs`（按目标模块格式构建 CJS 单例与 ESM 规范 URL 缓存键、`export *` 跨来源 `'module.exports'` 冲突按规范省略且保留菱形同源、生成器参数默认值创建期同步求值、分段 `return`/`throw` 终止，按确定执行、可能执行和未执行处理回调与隐式迭代、`EventEmitter` `newListener`/`removeListener` 元事件派发、`Reflect.set` 写入全局对象、`switch`/`for..of`/`while` 常量与标签跳转终止传播）与薄协调层 `asar_patch.rs`；只读 `Antigravity.exe` 验签透传且主程序字节零改、macOS `PlistOnly` 校验活动 66 字节框架槽、`BrandTitleMode` 与防符号链接缓存清理；隐私与核验边界统一收口：`verifier` 在取得 `401`/`403` 及非 2xx 响应头后立即分类返回并剥离 `Content-Type` MIME 参数，`workbench::verification` 与 `redaction` 统一清洗结构化 URL 与自由文本嵌入 URL 并从已清洗跳转地址生成 `RedirectBlocked` 说明，`useVerification` 以凭据比较标记识别重新输入，清空后挂载状态无明文；`useWorkbench` 在审计读取失败返回时核对核验请求和工作台消息代次，允许落盘记录更新列表并保留较新的错误或退出提示 | Claude/Codex 跨文件与 Node.js v24 差分回归（覆盖 2 MiB −1、等于及 +1 字节的 `Object.assign` 跨函数回填、`Reflect.apply` 与 `forEach` 回调传参、操作键与独立菜单、全局属性与裸标识符，以及 `createRequire`/助手函数与方法返回/ESM 条件 `#data`/CJS `arguments[1]`、`#imports` `?query`/`#hash`、`exports` 无效首项回退、`module.require.bind/call`、`require.resolve({ paths })`、`.txt`/`.css`/`.cts`/`README` 显式加载边及 unpacked 元数据保局部菜单）、Codex M2.1 AST 门控回归（覆盖别名重绑定与间接写、`Array.push`、127/128/129 层 CJS/ESM 转导、未建模容器 fail-closed 与 `!(touch(), 1)` 副作用保留）、Antigravity 真实 Node.js 差分预加载预言机（覆盖 `Array.from`、数组与调用展开、声明与赋值解构的隐式迭代，含空输入、回调可达性与多窗口仲裁、CJS/ESM 缓存身份、星号 `'module.exports'` 冲突与菱形、生成器创建默认参数与分段终止、`newListener`/`removeListener`、`Reflect.set` 全局工厂与 `switch`/循环标签终止）、Windows CI 与仓内真实无头 Edge DOM 回归（`npm run test:dom-edge` 实测 `div`/`section`/`span`/`x-review-card` × `closed`/`open`/`none` 统一 fail-closed、对话框与外层开放影子树中的关闭式消息槽、开影子树 `<slot>` 祖先动态切换还原、同步投影变更还原同宿主兄弟、静置与无关变更时宿主零结构写入、手动插槽与整组替换、260 层保护、断连重挂、持续变更不饥饿与 0/30 GC 零残留）、Tauri MockRuntime 核验回环测试、组合 `useWorkbench`+`useVerification`+`useAuditLogs` 密钥清空、核验、隐私切换及生命周期刷新并发读取时的横幅归属与重试测试及 Windows/macOS 套件 A 与 IPC 全通过 |
| **M2.5：架构整固（Pre-M3A）** | **已签收（四个切片均通过 Windows 本地验收）** | 按[M2.5 架构整固蓝图](design/architecture-review-m2.5.md)在 M2.2–M2.4 签收后的 `main` 分四切片（Slice 1A/1B/2/3）收敛 R1–R13 剩余项：`tx-engine` WAL 流式预像/减半冗余 I/O/同级 `tx-archive/` 归档与双目录防重及按 `!needs_finalization()` 判定归档资格/去耦合、`asar-core` 路径索引与 PE 键序无关定位、流式重打包与流式 `AsarPatchSpec` + ZIP64 流式解压、`DownloadPolicy`（生产拒环回、测试独立传输）与 `VerifyPolicy`（默认禁 3xx、显式同源 HTTPS 受限放行、跨源拒绝、放行本机环回）双轨 HTTP 及 `operation_id` 取消仲裁、三路径扫描实测优化与 `AuditStore` 尾读及跨任意次数轮转去重、源头 crate 强类型错误 + `WorkbenchError`、`ts-rs` 契约与真实命令/参数断言 + 跨进程唯一 `next_tx_id`、纯脱敏引擎下沉公共基础层 + `SecretString`、`preloadEntryPath` 锚点与 Release 体积基准、`vitest` + `happy-dom` 真实前端测试、`GuardedMutationSession` + 编译期 `ClientAdapter` + 含 `publish_kind` 统一 `dir-publish.json`（兼容旧版 `schema_version = 1` 安装/升级恢复）、可审计备份 GC + 暂存期 `PreCommitBundleSigner`（真机 macOS 签收在 M4）、前端 `FlavorContext`/进度条/通知队列与 `clippy -D warnings` | 套件 A/B/C/D（基础与 L0）/E 零回退；三类大 ASAR 剖面与未改动大条目篡改拒收回归（峰值内存 `< 120 MB` 待实测目标预算）；`tx-archive/` 归档零虚假阻塞且按 ID 可回读 + **归档后重试相同 `tx_id` 写前拒绝** + **含提交后载荷的 `RolledBack` 事务正常归档回读** + 旧版合法 `tx_id = "archive"` 未决 WAL 可发现恢复；生产 `DownloadPolicy` 拒环回与独立测试传输验通续传/切换/篡改、`VerifyPolicy` 三态重定向与限速下载超 90s 及取消仲裁；「审计落盘 → 崩溃 → **连续两次轮转** → 重启」完整与脱敏导出均恰好 1 条且含历史；新格式 Store/ZIP 凭据崩溃恢复 + 旧版 `schema_version = 1` 安装/升级日志各验一次通过；`PreCommitBundleSigner` 失败中止/提交前崩溃回滚/提交后基线一致通过；`generated.ts` 及真实命令/参数契约零漂移、`vitest` 与 `cargo clippy --workspace --all-targets -- -D warnings` 全绿 |
| **M3A：多服务商接口配置与构建期发行版定制** | **已收口签收（Windows / Linux WSLg 主链路已签收；受限宿主未开放接口、具体服务商生产契约与 macOS / 原生 Linux 实机项明确划出边界，详见文末[M3A 边界收口说明](#m3a-边界收口说明)）** | 新建 `crates/engines/connections`（含 `OfficialProfile` / `ProviderProfile` 双槽位无损互切，引擎强制放行官方订阅登录）、构建期发行版配置与品牌注入（`schemaVersion: 2`）、Tab 3 前后端双层端点锁定、Claude Code / Claude Desktop / Codex 专项防错配置、系统钥匙串（Windows Credential Manager / Linux Secret Service / macOS Keychain 接口）、受限深链白名单（`cca://` 与锁定版轻量状态页）、Tab 3 界面，以及中立可选 `clientPortal` 三端快捷入口引擎（Codex 固定构建原侧栏账号区/折叠顶栏/可选「视图」菜单与主进程 L1↔L2 自适应额度/验 Key 及运行中线路切换、Claude 标准版/3P 远程账户连接器与本地 `.mcpb`、Antigravity IDE 状态栏 VSIX 与 App `2.38.0` Plugins 全页/右侧面板及一键安装，默认不添加快捷入口；详见[客户端快捷入口设计](design/client-portal.md)） | 默认和锁定两种配置的编译、越权拒绝、官方订阅无损互切、L1↔L2 自适应降级与会话级熔断、`InvalidKey` 密钥无效态条件显隐（含 `keyValidation` 复核防误报与恢复有效后自动隐藏）、三端哨兵幂等与 100% 字节级还原、SQLite/TOML 配置测试、Linux DEB/RPM/AppImage 权限与协议门控，以及[一次配置后的独立运行验收](#m3a-一次配置后的独立运行验收)均通过并收口签收（交接基线 `c9caa81`：默认配置下的工作区 Rust 450、锁定版桌面核心契约 61、Node 40、前端 123、Chromium DOM 9 组、导出侧栏指针及两种配置的严格 Clippy 全绿） |
| **M3B：四层模型核验引擎** | **已签收（Windows 本机完整套件 D）** | L0 模型列表与传输保持原语义。L1 协议一致性与缓存计量、L2 三层上下文定位、L3 独立基线统计与边界提示接入 Tab 4。两种构建配置均可只读核验用户指定的接口。 | 全工作区回归、锁定版桌面回归、两版 WebView2 联调及严格 Clippy 均通过。真实服务商和其他平台待实测。[Windows 验收记录](acceptance/m3b-windows-suite-d.json) |
| **M4：跨平台实机验证与可信发布** | **进行中（词库 SHA-256 热更新、Windows x64 NSIS/MSI 生产试构建与 `v0.1.0-rc.1` 发行文档已在 Windows 本机验通；macOS / 原生 Linux 物理真机验证及远端标签试跑待对应环境执行）** | macOS 实机签名与 Electron 37+ 摘要槽位验证（含三端发现/Services/协议/还原）、原生 Linux 实机验收、词库远程 SHA-256 热更新（已交付并经回环 HTTP 套件 G 与前端测试验通）、GitHub Actions 正式发布流程（多平台安装包、`SHA256SUMS.txt` 与构建来源证明，Windows x64 NSIS `5.10 MiB` + MSI `7.14 MiB` 已在本机验通产物路径并附[v0.1.0-rc.1 发行说明](release-notes-v0.1.0-rc.1.md)） | Windows / macOS / Linux CI 与发布构建全部通过，安全与致谢文档齐备 |

### M3A 一次配置后的独立运行验收

以隔离的同版本原版进程树为基线。首次配置后从 Codex 原侧栏查询余额和密钥状态，要求功能在宿主现有进程中执行。验证隐私开启时启动、断开和重连各阶段均不显示金额。[验收条件](design/client-portal.md#一次配置后的日常使用与验收)

Codex 固定 Windows 构建的隔离原型已通过真实侧栏验收。宿主自身初始化完成后，模拟余额、密钥状态、断连恢复和无效密钥复核的查询期间进程数增量均为零。隐私开启的冷启动与重连未检出金额。[Windows 原型验收记录](acceptance/codex-in-process-prototype.json)

**Codex Windows 固定构建一次配置已签收。** 包版本 `26.1120.6357.0` 通过受管便携副本登记、显式确认、安装、独立查询及字节级还原。宿主启动及重连期间通过隐私检查，八个查询窗口的进程增量均为零。其他宿主版本和平台继续待验。[Windows 一次配置验收记录](acceptance/codex-in-process-windows-install.json)

Codex 原侧栏的正式 HTTPS 自动回归覆盖证书、IPv4/IPv6 地址绑定、重定向、分块上限与换钥后的独立核验。隔离 Windows 真实侧栏已通过真实服务商独立核验、断连回退与重连，四次查询的进程增量均为零。补查确认兼容订阅限额与用量无法得到控制台可用余额，同一模型密钥暂未获得可用的账户余额响应。人民币可用余额及该口径的实额隐私遮罩继续待验。[HTTPS 回归与联调记录](design/client-portal.md#真实服务商联调)

跨域只读额度适配已在隔离 Windows Codex 验证真实美元密钥额度、实额隐私遮罩、断连清值和重连恢复。六次查询的进程增量均为零。账户可用余额、钱包、订阅和返佣接入时使用服务端明确声明的口径；人民币账户余额的接口联调继续待验。[原侧栏余额适配契约](design/client-portal.md#原侧栏的余额适配契约)

Windows 已通过[安装版持久关联冷启动](acceptance/windows-installed-portal-cold-start.json)。Sub2API 钱包、订阅和密钥额度通过隔离 TLS 回归。人民币账户余额接口排在 Windows 宿主能力验收之后。

固定版 Codex 的新会话默认线路 RPC 已通过隔离往返验证。Antigravity App 优先于 IDE。Windows 原生 Plugins 的合成账户验收通过，覆盖 CCA 退出后查余额和密钥状态、首次遮罩、迟到回复、断线清值、重连与 App 内移除。Windows Job 累计进程数在安装时从 25 增至 26，首次打开面板时因宿主渲染进程增至 27。13 次账户查询含断连重连，累计保持 27。[Windows App 验收记录](acceptance/antigravity-app-windows-plugin.json)

Windows Antigravity App 已从原生 Plugins 打开公网 HTTPS 合成面板。首次遮罩、迟到回复丢弃、断线清值和重连恢复均通过。稳定后的 8 次查询期间，Windows Job 累计进程数保持 27，17,640 个遮罩采样帧内金额误显为零。首轮 Windows Claude Desktop 公网测试从 Artifacts 调用入口并收到服务端资源，两版面板均遇到渲染错误。随后补齐 MCP 缓存字段并通过标准版复验。[Windows 公网实机记录](acceptance/windows-remote-account-live.json)

Claude Windows 标准版已签收公网合成面板。补齐新版 MCP 缓存字段后，同一连接器从 Artifacts 成功挂载。右侧面板 9 次查询覆盖隐私、丢弃迟到回复、断线和重连，3,140 次进程采样未见增量。Claude 3P 原生回环和公网连接检测均通过。换用能直接返回 MCP JSON 的临时 HTTPS 入口后，Claude 发现两个合成工具。[3P 公网连接复验](acceptance/windows-claude-3p-https.json)

Windows Claude 3P 回环会话已通过合成账户面板验收。首次打开默认遮罩，随后 9 次日常查询覆盖主动显示、迟到回复、断线清值、重连和无效密钥。32,640 个遮罩采样帧内金额误显为零，4,898 次进程快照未观察到新增进程。验毕移除临时配置，原标准版登录和会话可见，旧 3P 配置文件摘要一致。该次公网入口创建返回 HTTP 429，后续公网验收单独记录。[Windows Claude 3P 回环验收](acceptance/windows-claude-3p-session.json) · [Windows 公网验收](acceptance/windows-claude-3p-https.json)

Windows 固定版 Codex 原侧栏线路切换已签收。沿用现有 Windows 凭据库、活动槽位和恢复事务。预览取消与过期确认保持原配置或外部改动。首次提交丢回执后成功收尾，切回官方清除受管线路表及 API 密钥并通过真实 OAuth 读取官方额度。宿主稳定后，OAuth 文件和两条合成历史逐阶段字节一致，Windows Job 累计进程数保持 53。[Windows Codex 原侧栏切换验收](acceptance/windows-codex-native-route-switch.json)

Antigravity App 主窗口底部状态栏与 Claude 侧栏底部已完成 Windows 只读预检。Antigravity 固定底栏仍需可验证的宿主挂载点，Claude 3P 底部入口核对见下方。真实服务商 HTTPS、授权与实额隐私，以及 macOS、Linux 实机继续待验。M3B 独立实现和验收。[Windows 底部入口预检记录](acceptance/native-bottom-windows.json) · [宿主内切换与账户查询的验收边界](design/client-portal.md#宿主内切换与账户查询的验收边界) · [接口核验设计](design/verification.md)

公网收尾复验的 Windows 回归中，工作区 Rust 通过 420 项，锁定版桌面通过 111 项，Node 通过 21 项，前端通过 113 项。两版严格 Clippy、生产前端构建、Windows 凭据库和隔离 Codex 插件安装卸载专项均通过。Edge 在独立配置中提前退出，Codex 侧栏指针与 Antigravity DOM 7 组使用 Chrome `158` 复跑通过。[Windows 宿主收尾复验](acceptance/windows-m3a-host-follow-up.json)

2026-12-04，Windows 固定版 Codex 原侧栏切换提交为 `5f4d2f7`。独立源码快照通过切换与恢复回归及严格 Clippy。该基线拒绝商店版 `26.1123.13983.0`，暂存目录未生成。Windows WebView2 轻量窗口四个场景、原生协议冷启动与转发、一次性系统凭据项读写、Claude 本地扩展与回环连接器均通过。[Windows 本机收尾验收](acceptance/windows-m3a-closeout.json)

Windows Antigravity IDE `2.9.0` 原宿主状态栏通过隔离配置验收。右下角入口可点击打开服务菜单，退出菜单和开关即时生效。扩展安装和卸载后比对的 40,591 个宿主文件字节一致，卸载后入口消失。已验收的 Antigravity App `2.37.0` Plugins 路径继续适用，其底栏按独立目标验收。[Windows 本机收尾验收](acceptance/windows-m3a-closeout.json)

**Codex Windows 商店构建 `26.1123.13983.0` 的折叠态顶栏与应用菜单已签收。** 定制构建可从「视图」打开同一账户面板。折叠态、展开态、断连和重连均在隔离原宿主核对，重启后复验了隐私遮罩和合成余额显示。宿主稳定后查询期间零新增进程，隐私开启时金额误显为零。安装与还原通过原版主归档、启动器和界面归档的字节校验。全工作区回归和默认和定制两种构建的严格 Clippy 均通过。[新版 Codex 原生入口验收](acceptance/windows-codex-native-entrypoints.json)

**Windows x64 定制构建已接通 Codex 原侧栏首次配置入口。** 服务商页将原侧栏作为默认方式，跳转到现有的预览与确认流程。真实 WebView2 已验证指定版本的原生预览及取消，三个目标文件摘要一致。[人工验收版记录](design/client-portal.md#windows-人工验收版)

**Windows Antigravity App `2.37.0` 折叠态菜单入口通过合成账户验收。** 收起左栏后可从右上角「⋯ → Plugins」打开右侧面板，左侧全页入口继续可用。导出包附双入口契约与遮罩参考实现。复验覆盖缓存面板重开、迟到回执、断连和重连，右侧查询区间零新增宿主进程。真实服务商需验证各自的连接器。[Windows App 验收记录](acceptance/antigravity-app-windows-plugin.json)

**Windows Antigravity App `2.37.0` 的私有账户结果通过合成验收。** 左侧全页与折叠态右侧面板均可读取私有余额和密钥状态。无面板能力的模拟客户端仅收到通用提示，账户读取次数为零。合成断线、重连和面板重开均保持遮罩。定制发行包附通过复验的结果参考实现，真实服务商采用该契约后另验。[Windows App 私有结果复验](acceptance/antigravity-app-windows-plugin.json)

**Windows Antigravity App 的 CCA 一次安装通过隔离验收。** 原生命令发布与 ZIP 一致的用户插件，重复安装保留既有内容，旧版手动安装按清单标识识别。App 在原窗口的已安装列表发现新插件。MCP 停在 `Starting…` 时停用再启用，随后可直接读取合成余额和密钥状态。安装测试进程退出后的 3 次查询零新增宿主进程。 [Windows 一次安装验收](acceptance/antigravity-app-windows-plugin.json)

**Windows Antigravity App 2.37.0 的冷启动与首次查询通过合成账户验收。** App 在启动后自动发现预先安装的插件。用户完成宿主的首次隐私确认后，可直接打开面板。断连和重连保持余额遮罩，稳定查询期间零新增进程。[Windows App 冷启动验收](acceptance/antigravity-app-windows-plugin.json)

**Windows Antigravity App `2.37.0` 主窗口汉化兼容性通过。** 按版本和原始 ASAR 摘要选定主窗口入口。隔离副本通过安装、重复应用、真实主窗口显示、Plugins 双入口和字节级还原。App 设置中的模型选择已核对，第三方 API 线路切换仍需 App 级接口。[Windows App 兼容性验收](acceptance/native-bottom-windows.json) · [主窗口入口策略](design/localization.md#3-antigravity-desktop)

**Windows Claude Desktop `18.35363.0` 的 3P 会话内查询通过隔离复验。** 合成账户面板可在右侧展开并在收起左栏后继续使用。9 次日常查询未启动额外进程，查询故障和恢复均保持余额遮罩。托盘 `Show App` 已验证唤回同一隔离主窗口，唤回期间零新增进程。账户面板导出已补齐 3P 配置步骤和单项受管连接器，左栏底部、应用菜单和系统托盘的账户直达入口继续待验。[连接器交付](design/client-portal.md#claude-的远程账户面板) · [Windows Claude 原生入口与查询记录](acceptance/windows-claude-native-entries.json)

**Windows Claude 3P 已验证固定会话的日常返回路径。** 首次打开面板后固定会话。在同一次宿主运行中，从 `Pinned` 重开即可还原会话内的账户面板。重开时宿主累计进程数增加 1，随后的 4 次查询零新增进程。重开和查询期间无新增模型请求。该次完整重启后，回环服务未收到查询。管理器和连接器 ZIP 已补充会话固定步骤及重启后重新打开面板的提示。[Windows Claude 原生入口与查询记录](acceptance/windows-claude-native-entries.json)

**Windows Claude 3P 完全重启后的原会话回退已签收。** 通过 `File → Exit` 完全退出后，在同一隔离配置重开原固定会话，发送「请打开账户面板。」即可重新挂载卡片。新卡片首次快照保持遮罩，3 次刷新期间零新增宿主进程和模型请求，整轮未观察到 CCA 进程。重开面板本身会恢复宿主会话运行时，另有模型请求和宿主进程启动。[Windows Claude 回环冷启动回退](acceptance/windows-claude-native-entries.json)

**Windows Antigravity App 可单独交付只读账户面板。** 定制发行仅配置已批准的 HTTPS 账户连接器，也可原生安装和导出相同的四文件插件。公开链接和 IDE 状态栏按需配置。App 线路切换继续封闭，等待可验证的桌面宿主接口。官方自定义 Gemini 端点属于 CLI 认证流程。[账户面板交付](design/client-portal.md#antigravity-app-的服务商面板) · [Windows 打包验收](acceptance/antigravity-app-windows-plugin.json)

**Windows 本机复验已完成。** Antigravity App `2.38.0` 的全页和右侧面板通过合成账户验收，已验通在 App 内重新启用插件并重开面板的回退。Codex 商店版的隔离安装和还原通过，三个目标文件还原后与原包字节一致。[Windows 本机收尾记录](acceptance/windows-m3a-closeout.json)

**Antigravity App `2.38.0` 冷启动查询通过有状态连接器的合成验收。** CCA 关闭时，隔离宿主完整重启后自动恢复右侧面板查询。首个快照未返回金额，三次刷新期间零新增宿主进程。无状态对照只恢复缓存面板，刷新未到达账户工具。导出包记录 Streamable HTTP 会话要求，安装提示保留重新启用插件的回退。全量回归与两种发行配置的严格 Clippy 通过，根目录人工验收 EXE 已更新。[Windows 本机收尾记录](acceptance/windows-m3a-closeout.json)

**Antigravity App `2.38.0` 宿主接口已复核。** 隔离副本的 Plugins 全页和折叠态右侧面板继续通过合成查询。宿主声明 `aux_pane`、`file` 和 `global`，固定底栏仍缺挂载接口。Models 页提供 Google AI Studio 的 `Gemini API Key` 字段，第三方线路仍缺可验证的 App 配置、提交与恢复接口。全量回归与两种配置的严格 Clippy 通过，Windows 本机状态页清理的单独复跑通过，根目录人工验收 EXE 已更新。[Windows 宿主接口复验](acceptance/windows-m3a-closeout.json)

**Antigravity App `2.38.0` 的主窗口 preload 已纳入内置词库的精确版本门控。** Windows 隔离副本首次应用只改写 `dist/preload.js`，重复应用未写入归档。真实启动页加载了汉化运行时，还原后归档恢复到原始摘要，启动页正常打开。原窗口保留。工作区 444 项与锁定版 103 项回归通过，两种配置的严格 Clippy 通过。根目录人工验收 EXE 已更新，并通过真实 WebView2 启动与四种入口导出。固定底栏、App 内线路切换与登录后复验仍待完成。[2.38 入口和还原记录](acceptance/windows-m3a-closeout.json)

**Windows Claude 3P 公网合成整链和固定会话冷启动直达通过。** 隔离 `18.35363.0` 宿主通过公开 HTTPS 挂载账户面板，覆盖首次遮罩、HTTP 429、断连清值和重连。完全重启后打开原固定会话，卡片直接恢复且首次保持遮罩。宿主启动和恢复会话会发出自动模型请求，稳定后的查询零新增宿主进程和模型请求。原窗口保留，临时入口已关闭。[Windows Claude 3P 公网与冷启动验收](acceptance/windows-claude-3p-https.json)

**Windows Claude 的原生模式选择已复核。** 隔离 `18.35363.0` 在允许模式选择时可从合成网关进入官方登录页，再返回已保存的网关。往返两次都重启宿主，网关配置摘要保持一致，返回后凭保存的合成密钥通过推理连通性检测。同窗口确认、恢复事务及官方登录后凭据与历史保全仍待验。[Windows 本机收尾记录](acceptance/windows-m3a-closeout.json)

**Windows 轻量状态页修复了关闭时的目录清理竞态。** 状态页等待 WebView2 确认浏览器进程已释放配置目录后再清理。四条真实路径单跑一次、并发两轮均通过。Rust 工作区 439 项、锁定版桌面 117 项、Node 30 项、前端 121 项和 Chromium DOM 8 组通过，两种发行配置的严格 Clippy 通过。根目录人工验收 EXE 已更新，四份实际导出均通过。[Windows 本机收尾记录](acceptance/windows-m3a-closeout.json)

**New API 通用只读额度适配已通过本机联调。** 通过上游 `v1.0.0-rc.52` 的处理器验证了七种合成账户状态，并用实际响应复验 CCA 原侧栏的生产 HTTPS 读取逻辑。钱包和令牌额度按明确口径换算，耗尽和过期保持待核验，跨源额度端点不会收到独立核验已拒绝的模型密钥。真实服务商账户的授权与实额仍待宿主联调。Rust 工作区 440 项、锁定版桌面 118 项、Node 32 项、前端 121 项和 Chromium DOM 8 组通过，两种发行配置的严格 Clippy 通过。根目录人工验收 EXE 已更新。[余额适配契约](design/client-portal.md#原侧栏的余额适配契约) · [本机验收记录](acceptance/windows-m3a-closeout.json)

**Sub2API 通用只读额度已通过上游发行版联调。** 用隔离的 `v0.2.27` 发行程序复验了 11 种合成账户状态。空钱包与耗尽的密钥额度能从同源只读接口显示 0，密钥保持待核验。过期或禁用的密钥、跨源凭据边界和隐私重连均通过生产 TLS 读取复验。Windows Rust 工作区 441 项、锁定版 119 项、Node 34 项、前端 121 项和 Chromium DOM 8 组通过。两种发行配置的严格 Clippy 和根目录人工验收 EXE 的四项实际导出均通过。[余额适配契约](design/client-portal.md#原侧栏的余额适配契约) · [Sub2API 验收记录](acceptance/windows-m3a-closeout.json)

**Ubuntu WSLg 上的两种 Debian 安装包已通过协议验收。** 修复桌面入口丢弃 URL 的问题后，用包内原样入口验证了重新建立会话后的持久关联、冷启动和同窗口转发。默认配置仅登记 `cca`。锁定版的可选 `cca-portal` 在完整管理器关闭时打开了 Claude 轻量状态页。原生 Linux 实机和 macOS 继续待验。[Linux 安装包验收](acceptance/linux-m3a-wslg.json)

**Ubuntu WSLg 上的 Claude 3P 合成整链已通过。** 官方 Claude Desktop `18.35363.2` 完成回环合成网关、账户面板、固定会话冷启动直达和断连重连。首次与重连查询保持遮罩，三次日常刷新未观测到新增进程。Antigravity App `2.38.0` 的 Linux 隔离副本已运行到官方登录页，插件整链待具备隔离测试账号后再验。Windows 本次回归通过 Rust 工作区 441 项、锁定版 119 项、Node 32 项、前端 121 项和 Chromium DOM 8 组。默认和锁定两种配置均通过严格 Clippy 检查。[Linux 宿主与回归记录](acceptance/linux-m3a-wslg.json)

**Ubuntu WSLg 上的 Claude 3P 公网合成闭环已通过。** `18.35363.2` 的原生连接器收到 HTTP 401 时，合成服务的账户读取次数为零。允许测试请求后，账户卡片通过 HTTPS 挂载，刷新覆盖 200 → 429 → 200。退出前显示过合成金额，冷启动后仅点击原固定会话即可恢复遮罩卡片。冷启动后的三次刷新期间，1,200 次进程采样未发现新增进程，也没有新增推理请求。真实服务商 OAuth 与原生 Linux 实机继续待验。[Ubuntu 公网验收](acceptance/linux-m3a-wslg.json)

**Linux 双槽位的系统凭据与 Tab 3 本地验收通过。** 隔离 GNOME Keyring 50 已验证 8,193 字节凭据存取，以及 Claude Desktop 提交决定后的事务恢复。真实 Linux Tab 3 验证了预览取消、确认、管理器重启后的回切和复用已保存线路。合成官方配置、Cookies 和历史逐字节一致。[Linux 凭据验收](acceptance/linux-m3a-wslg.json) · [存储与恢复约定](design/connections.md#首个切片的事务与恢复)

**Ubuntu WSLg 上的 DEB 和 RPM 发布包通过协议验收。** 默认和锁定两种配置共四个发布包使用原样桌面入口，均通过持久关联冷启动和同窗口转发。默认配置仅注册 `cca`，锁定版可在完整管理器关闭时打开 Claude 状态页。锁定版 RPM 另通过真实入口、Tab 3 预览确认、重启后复用已保存线路和切回官方。本记录覆盖包内容和协议分派。后续原生包管理器的权限复验见 Fedora 验收。[Linux 发布包验收](acceptance/linux-m3a-wslg.json)

**Fedora 45 WSLg 的 RPM 原生安装通过。** 旧 RPM 把程序和桌面入口写成仅安装者可访问的模式。打包入口现固定生成权限，两种发行配置共用权限门控，CI 检查 DEB 和 RPM 的包内权限。用 DNF 分别安装了默认和锁定两种配置的 RPM，普通用户通过系统协议冷启动和同窗口转发。锁定版可在管理器关闭时打开 Claude 状态页。重新构建的两种 DEB 也在 Ubuntu WSLg 通过协议复验。原生 Linux 实机和 macOS 继续待验。[Linux 发布包验收](acceptance/linux-m3a-wslg.json)

**Ubuntu WSL 上两种配置的 AppImage 均通过协议验收。** 隔离桌面登记 AppImage 的实际路径后，FUSE 与解包运行均通过冷启动和同窗口转发。锁定版可在完整管理器关闭时打开 Claude 状态页。CI 已加入 AppImage 构建、归档权限和发行版协议核对。原生 Linux 实机继续待验。[AppImage 验收记录](acceptance/linux-m3a-wslg.json#appImageActivation)

**Windows Codex 原侧栏的 L1 网页入口和条件官网通过隔离复验。** 断连时保留已配置的 L1 入口，确认密钥无效时显示官网，密钥恢复后点击旧入口会重新核验并撤下官网。冷启动期间隐私遮罩无误显，宿主稳定后的查询和重核验零新增进程。全量回归、两种发行配置的严格 Clippy 与新人工验收 EXE 的四项实际导出通过。[本机验收记录](acceptance/windows-m3a-closeout.json)

**Windows Codex 原侧栏支持仅配置 L1 和独立核验。** 隔离 `26.1123.13983.0` 最终冷启动只发出八次 `/v1/models` 请求，9,803 帧未出现余额，查询和重核验期间零新增进程。明确的密钥失效证据才触发官网，另一窗口发现密钥状态变化后原有官网或金额自动失效。Sub2API 独立核验与只读额度、New API 只读额度均通过上游响应回放。隔离 IPC 通过安装与逐字节还原。Rust 工作区 445 项、锁定版 120 项、Node 40 项、前端 121 项和 Chromium DOM 8 组通过，两种发行配置的严格 Clippy 通过。根目录人工验收 EXE 已更新，四项实际导出通过。真实服务商继续待验。[本机验收记录](acceptance/windows-m3a-closeout.json)

**Antigravity App 插件已接入 Linux 首次安装。** Ubuntu WSLg 的安装引擎与锁定版 IPC 复验了拒绝符号链接、并发安装只发布一次、保留已有包、失败清理和安装内容与 ZIP 一致。真实 WebKit 窗口点击后发布插件，再次点击保留原文件。Google 官方 Linux 加载器严格校验并识别了 CCA 安装的包。App 界面内的账户面板与冷启动查询仍需在已登录的隔离宿主复验。[Linux 安装记录](acceptance/linux-m3a-wslg.json) · [App 插件安装契约](https://antigravity.google/docs/plugins#manual-plugin-installation)

**Windows Claude Store `18.35363.2` 通过 3P 回环冷启动复验。** 完全退出后，从 `Pinned` 点原会话即可恢复账户卡片。首次余额保持遮罩。重启前的断连和重连、重启后的三次刷新及折叠侧栏后的刷新均在 CCA 关闭时完成。刷新区间零新增宿主进程和模型请求。新版仍显示宿主账号行，检查的应用菜单和连接器详情中未见账户直达位置，托盘沿用已有验收范围。[新版 Claude 宿主复验](acceptance/windows-claude-native-entries.json)

**Windows Claude 3P 已通过一条真实服务商的美元密钥额度联调。** 使用专用测试密钥和受限回环连接器，独立请求模型列表与服务商只读额度。首次隐私遮罩、主动显示实额、模拟额度接口失效与完整断连后清除旧值均通过。模型接口可用时继续显示独立核验结果。完全退出后点击原固定会话，首个真实额度查询仍保持遮罩。启动稳定后的三次刷新零新增宿主进程和推理请求。公网连接器的真实 OAuth、账户钱包余额及其他服务商继续待验。[Claude 真实服务商验收](acceptance/windows-claude-native-entries.json)

**Ubuntu WSLg 两种配置的全量 Rust 回归及严格 Clippy 通过。** 修复侧栏测试替身在 Linux 强制使用 Windows 导航的问题，并逐项核对实际宿主的工具清单和状态页能力标记。Ubuntu WSLg 工作区通过 437 项，锁定版通过 118 项。Windows 工作区 445 项、锁定版 120 项，以及 Node 40 项、前端 122 项、Antigravity Chromium DOM 8 组和 Codex 导出侧栏点击 7 项完成复跑。[Linux 全量回归](acceptance/linux-m3a-wslg.json)

**Claude 3P 的远程账户连接器已支持导出预注册 OAuth 公开配置。** 锁定版可配置公开客户端 ID、授权范围和签发者。未配置 OAuth 的导出保持原有字段。Ubuntu 隔离宿主通过合成公网 HTTPS 完成 PKCE 授权和令牌交换。访问令牌过期后重启，Claude 自动续期，原固定会话直接恢复账户卡片。首次余额保持遮罩，三次刷新零新增宿主进程与推理请求。已授权连接器的 429 限流和恢复也已通过。真实服务商 OAuth 与原生 Linux 实机继续待验。Windows 工作区 446 项、锁定版 122 项、前端 123 项和两种配置的严格 Clippy 通过。根目录人工验收 EXE 已更新。真实 WebView2 核对了 OAuth 配置和首次授权步骤，两者随 Claude 连接器 ZIP 导出。[导出与回归记录](acceptance/windows-m3a-closeout.json) · [Claude 合成 OAuth 实测](acceptance/linux-m3a-wslg.json)

**通用网关余额读取通过直连复验。** Codex 原侧栏读取逻辑通过本机 TLS 请求隔离网关，由 Sub2API 发布程序和 New API 原始处理器分别返回 11 种与 7 种合成账户结果。初始遮罩、余额传输失败时清除旧金额、独立核验、换钥和重连均通过。已部署服务商的账户授权与实额仍待验。[通用网关直连记录](acceptance/windows-m3a-closeout.json#standardGatewayLiveAccountReader)

**Windows Claude 3P 预注册 OAuth 通过公网合成验收。** 商店版 `18.35363.2.0` 完成 PKCE 回跳、令牌交换与续期。宿主完全退出且访问令牌过期后重启，Claude 自动续期。从原固定会话直接恢复账户卡片，首次响应省略金额。稳定期三次刷新及断连恢复均保持遮罩，宿主累计进程 `35 → 35`，推理请求 `9 → 9`。早期观察到一次短时进程增量，时间早于第一条记录的刷新请求，来源未确认。测试入口和隔离配置已清理。真实服务商授权仍待联调。[Windows 公网 OAuth 验收](acceptance/windows-claude-3p-https.json#registeredOAuthWindows)

**Windows Claude 3P 网关会话保全通过合成验收。** 商店版 `18.35363.2.0` 经原生退出后重启，使用已保存的网关成功连通，从最近列表重新打开原会话并核对提示及答复。网关配置、配置库元数据、会话记录和审计记录逐字节一致。真实官方 OAuth 往返和同窗口切换仍待验。[网关会话复验](acceptance/windows-m3a-closeout.json#claudeNativeModeSwitch)

**Windows Claude 3P 已验证账户面板的部署策略边界。** 同一商店版的两个隔离副本均能发现合成连接器并取得面板资源。允许 MCP Apps 渲染时，账户面板首次保持遮罩，稳定期三次刷新零新增宿主进程。启用 `disableNonessentialServices` 时，宿主拦截面板 iframe，未发出账户查询。排查提示已加入管理器和导出说明。全量回归、两种配置的严格 Clippy 和真实 WebView2 四项导出均通过，根目录人工验收 EXE 已更新。[面板渲染与产物验收](acceptance/windows-claude-native-entries.json#managedRenderingPolicyProbe)

**Antigravity App 2.38.0 的合成账户原生遮罩复验通过。** 真实宿主使用根目录验收 EXE 导出 ZIP 的参考代码。收起并重开缓存面板时丢弃迟到金额，断连恢复后余额仍遮罩，完全退出并重启后自动恢复首次遮罩查询。稳定期三次刷新以及断连重连的宿主累计进程数均保持原值。Chromium 同时覆盖父容器完全裁切、宽度归零和高度归零。对应 EXE 的 Windows 默认配置下的工作区 446 项、锁定版 122 项和两种发行配置的严格 Clippy 通过，真实 WebView2 核对了四项导出。固定底栏、真实服务商与跨平台继续待验。[原生复验、回归与导出记录](acceptance/windows-m3a-closeout.json#antigravityCollapsedPanelPrivacy)

**Antigravity App 2.38.0 已核对真实网关的只读密钥额度。** 隔离宿主通过本机测试连接器完成真实 TLS 核验及主动显示美元密钥额度，并验证故障回退。首次冷启动时右侧面板虽已恢复，宿主未声明所需的面板能力。完全退出再重开一次后自动恢复查询，稳定期三次刷新零新增宿主进程，余额始终遮罩。首次冷启动稳定性、服务商托管连接器和账户钱包余额继续待验。[实额与回退验收](acceptance/windows-m3a-closeout.json#antigravityProviderKeyQuota)

**Antigravity App 2.38.0 的会话故障恢复已进入管理器和安装包说明。** 两份隔离资料复验确认，宿主缺少 UI 扩展时会拦截刷新。对已声明扩展的会话返回标准 HTTP 404，观察期内也未触发自动重新初始化。两类故障均在 App 完全退出再重开后恢复，首个快照保持遮罩。根目录人工验收 EXE 已更新，对应的全量回归、两种配置的严格 Clippy 和真实 WebView2 四项导出已通过。首次冷启动稳定性仍待验。[会话对照复验与产物校验](acceptance/windows-m3a-closeout.json#antigravityAppSessionLifecycle)

**Antigravity App 2.38.0 已验通同窗口的过期会话回退。** 合成连接器返回 HTTP 404 后，从「插件 → 已安装」停用并启用测试插件可建立新会话。首个快照保持遮罩，重新挂载增加一个宿主进程，稳定期三次刷新零新增进程。管理器在安装前即可查看该步骤，导出包同步更新。首次冷启动能否自动恢复仍待验。[Windows 同窗口会话恢复](acceptance/windows-m3a-closeout.json#antigravityPluginSessionRecovery)

**Antigravity App 2.38.0 已验通插件内的服务器级重启。** 合成远程连接返回 HTTP 404 后，可在插件详情的 MCP 标签重启 `account` 服务。左侧全页面板重新进入即可查询，右侧面板须先关闭旧标签再打开。两处入口均在原进程和窗口恢复，首次查询保持遮罩，各三次稳定期刷新零新增进程。管理器和 App 导出包补充了操作说明。全量回归、两种配置的严格 Clippy 和真实 WebView2 四项导出均已通过，根目录人工验收 EXE 已更新。首次冷启动自动恢复仍待验。[Windows 服务器级重启验收](acceptance/windows-m3a-closeout.json#antigravityBundledServerRestart)

**Antigravity App 2.38.0 正常退出后的自动查询已通过连续复验。** 两份资料各四次冷启动，均在首次查询时保持余额遮罩。24 次稳定期刷新零新增宿主进程，另两次无调试端口的冷启动也自动查询并通过原生遮罩检查。一次新资料首次开启时仍缺少两项 UI 扩展，账户入口未出现。缺失扩展时的恢复继续待验。[Windows 冷启动复验](acceptance/windows-m3a-closeout.json#antigravityApp238ColdStartRepeat)

**Windows Antigravity App 2.38.0 的首次安装回退通过原窗口验收。** 运行中安装后，四份隔离资料均在「已安装」列出插件，账户服务尚未初始化。另两份在原窗口停用再启用插件后建立连接，首次余额保持遮罩，六次稳定期刷新零新增宿主进程。安装指引和导出说明已同步。[Windows 首次安装实测](acceptance/windows-m3a-closeout.json#antigravityAppFirstInstallDiscovery)

**Windows Antigravity App 2.38.0 已验通新版 MCP 冷启动和连接器重启后的查询。** 支持 `2026-07-28` 的连接器通过三次完整冷启动，首次查询均遮罩。连接器进程重启后，原窗口的同一面板点击刷新即可继续查询，三次后续刷新零新增宿主进程。旧版对照仍需处理过期会话。新版另通过工具目录变更通知在原窗口自动出现账户入口。导出说明已更新，真实服务商部署和宿主缺失 UI 扩展时的恢复继续待验。[Windows 协议实测](acceptance/windows-m3a-closeout.json#antigravityAppMcpVersionNegotiation)

**已适配 macOS Codex 的新应用包名。** 官方 `26.1201.41126` 安装包使用 `ChatGPT.app`，bundle ID 仍为 `com.openai.codex`。自动发现和共享配置写入前的进程检查按该 ID 识别，回归覆盖排除 ChatGPT Classic。正式安装包的元数据通过识别校验。Windows 默认构建 448 项、锁定版 122 项和两种配置的严格 Clippy 均通过。菜单、系统协议、签名和还原仍需 Mac 实机验收。[安装包与回归记录](acceptance/windows-m3a-closeout.json#macosCodexBundleIdentity)

**macOS Claude 自动发现已覆盖用户目录。** CCA 按 bundle ID 识别 `/Applications` 和 `~/Applications` 的安装。两处并存时优先使用含 ASAR 的合法安装，条件相同时优先使用系统目录。专项回归以及 Apple Silicon 和 Intel 交叉编译已通过。安装发现、服务菜单、系统协议和签名写入与还原仍需 Mac 实机验收。[Claude 官方安装位置](https://support.claude.com/en/articles/12611117-deploy-claude-desktop-for-macos) · [发现与编译记录](acceptance/windows-m3a-closeout.json#macosClaudeBundleDiscovery)

**macOS Antigravity App 已补齐安装发现。** CCA 按官方包标识检查系统和用户的 Applications 目录，优先选含 ASAR 的 App。独立 IDE 沿用单独的扩展入口。官方 `2.38.0` Apple Silicon 和 Intel ASAR 与已核验的 Windows 归档一致，沿用同一精确摘要门控。两份归档均通过单入口替换和重复规划验证，两个 Rust 目标交叉编译通过。签名、实际运行和还原仍需 Mac 实机验收。[官方镜像与归档验收](acceptance/windows-m3a-closeout.json#macosAntigravityBundleDiscovery)

**Windows Codex 的原生账号区入口通过实测。** 固定商店版 `26.1123.13983.0` 在原生头像上方显示「账户」，折叠顶栏和「视图」菜单复用同一面板。初次启动和完整重启后，八次合成查询均保持遮罩并覆盖断连重连，宿主稳定后进程计数无增长。真实网关的最新测试密钥通过独立核验，继续使用 L1，人民币账户可用余额待正式接口契约。[Windows 原生入口](acceptance/windows-codex-native-entrypoints.json#expandedProfileFooter) · [真实密钥核验](acceptance/windows-m3a-closeout.json#codexLiveModelKeyVerification)

**根目录人工验收 EXE 已更新。** Windows 工作区 450 项、锁定版 122 项、Node 40 项、前端 123 项和 Chromium DOM 9 组通过，两种发行配置的严格 Clippy 通过。独立 Windows 桌面的真实 WebView2 核对了首次安装指引、Codex 预览取消及四项入口导出。Antigravity App ZIP 包含两版 MCP 接入和恢复说明，实际导出的 Codex 侧栏另通过七组指针回归。原系统协议关联通过复核，测试进程均已退出。[根目录产物与原生复验记录](acceptance/windows-codex-native-entrypoints.json#expandedProfileFooter)

### M3A 边界收口说明

2026-12-06 以交接基线 `c9caa81` 完成 M3A 阶段边界收口。核心双槽位引擎、构建期品牌/锁定发行策略、受限深链、轻量状态页、Linux 打包权限与 Secret Service 凭据库，以及三端在当前已验证宿主契约下的主要账户查询与配置能力均已完成自动化与隔离宿主验收。以下受限于第三方宿主未开放接口、具体下游服务商部署契约或物理真机环境的项目正式划出 M3A 签收边界，按对应归属独立跟进：

| 归类 | 明确划出 M3A 的项目 | 后续承接去向 |
|---|---|---|
| **第三方宿主未开放原生接口** | Antigravity App 主窗口固定底部状态栏挂载与 App 级第三方 API 线路切换；Claude Desktop 精确左栏底部入口、Windows 应用菜单/现有托盘直达与同窗口确认切换；Antigravity App 新资料首次冷启动偶发缺失 UI 扩展时的自动恢复 | 纳入后续架构演进专题（按宿主版本开放接口或非插件方案重新评估，见[宿主内切换与账户查询的验收边界](design/client-portal.md#宿主内切换与账户查询的验收边界)） |
| **具体服务商生产契约** | 已部署服务商人民币账户可用余额只读接口契约、Claude 3P 真实服务商公网 OAuth 与账户钱包实额、Antigravity App 服务商托管公网连接器生产联调 | 随下游定制发行版接入真实服务商时逐项联调验收（通用 New API / Sub2API / OpenAI 兼容探针基线已在 M3A 验通） |
| **跨平台物理真机验证** | macOS 真机上的三端发现、进程守卫、Services 服务菜单、系统协议、代码签名写入与还原；脱离 WSLg 的原生 Linux 桌面实机及已登录状态下的 Linux Antigravity App 账户面板整链 | 统一转入 **M4 跨平台实机验证与可信发布** 阶段验收 |

### M3A 后置架构核验与演进路线（2026-12-06）

2026-12-06 完成对 Codex / Claude / Antigravity 三端开源生态、宿主源码与本机二进制的独立复核，并针对前期划出边界的两项宿主能力完成隔离实测：

- **Antigravity App `2.38.0` 线路切换与固定底栏实测通过**（[探针记录](acceptance/windows-antigravity-gateway-and-portal-probe.json)）：
  - 原版 `language_server.exe` 内置 `AUTH_MODE_ENTERPRISE_GATEWAY`（`AGY_LLM_GATEWAY_URL` / `AGY_LLM_GATEWAY_API_KEY` / `AGY_LLM_GATEWAY_WIRE_PROTOCOL` 等环境变量），隔离回环实测 **OpenAI**（`GET /v1/models` + `POST /v1/chat/completions`）与 **GenAI**（`GET /v1beta/models` + `POST /v1beta/models/...:streamGenerateContent?alt=sse`）双协议均端到端通过，无需修改二进制、无需本地代理或 MITM、不触碰用户 Google OAuth。
  - Windows `Antigravity.exe` 关闭了 `EnableEmbeddedAsarIntegrityValidation` 与 `OnlyLoadAppFromAsar` Fuse，且 `dist/*.js` 为未混淆 CommonJS；可在不改 EXE、不破签名的前提下，将固定底栏（`dist/preload.js` + `wcv:set-portal-overlay-open`）、托盘（`dist/tray.js::insertTrayMenuItem`）与同窗口 `language_server` 重载切线（`dist/languageServer.js` + `dist/main.js::onPortChanged`）与既有汉化合并进单次 `app.asar` 补丁。macOS 继续保留原生插件。
- **Claude Desktop `18.35363.2.0` 底部/菜单/托盘与同窗口切换核验完成**（[源码核验记录](acceptance/windows-claude-surfaces-and-switch-probe.json)）：
  - 主进程 `index.chunk-DY4kCHeu.js` 的系统托盘（`uel`，含原生只读用量槽 `B7c()`）与应用菜单（`sel`/`lel`）在 1P/3P 均可用，`.vite/build/mainView.js` 可在 Windows 3P 便携副本上挂载精确侧栏底栏（需先将 Codex 商店便携克隆泛化至 Claude 并复用 PE Integrity 同步）。
  - 确认即使官方内置的 `signInWithAnthropicApiKey` / `setDeploymentMode` / `switchProfile` 也因 1P（`Claude`）与 3P（`Claude-3p`）启动期隔离而必须重启，但可通过 `skipWindowBoundsReset: true` 且跳过 `claude.ai` 登出实现同窗口位置一键无损重启切换；**macOS 严禁走 ASAR 重签注入**（会剥离 `com.apple.security.virtualization` 破坏 Cowork VM）。
- **四项既定架构边界确认**：
  1. **不倒退改槽**：Codex 坚守 `cca_managed` + `config/batchWrite`（拒绝劫持内置 `openai` 防 OAuth 泄漏）；Claude 坚守 CLI `settings.json` env 覆盖与 Desktop 3P 网关；Antigravity 同步补齐 App `AGY_LLM_GATEWAY_*` 与 `agy`/Gemini CLI 方案。
  2. **CLI 零补丁补强**：为 Claude Code 新增官方原生 `statusLine` 受管规划，为 Antigravity/Gemini CLI 新增官方端点配置规划。
  3. **Codex 抗升级路线**：长期保留「自包含原生 stdio MCP 插件（去 Node、去 CCA 常驻）」作为抗发版默认层，进程内注入向 AST 结构锚点与汉化合流演进。
  4. **默认坚持零常驻**：不默认引入本地回环代理或任何 TLS MITM；多服务商 429 自动故障转移与跨协议转译仅在后续强需求时作为显式 opt-in 模块评估。

### M3A 后置三大架构切片落地（2026-12-06）

在上述实测基础上，已完成三项核心架构切片的 Rust 底座、编排事务、桌面 IPC 契约与端到端回归：

1. **Antigravity 原生网关/固定底栏 + Claude Code 原生 `statusLine` 接入**：
   - `adapter-antigravity` 新增文件级纯 ASAR 门户规划/剥离（与既有 `CCA_I18N` 汉化哨兵安全共存，已通过本机原版 `Antigravity 2.38.0` `app.asar` 内存级双轮往返与回滚核验，不改 `Antigravity.exe`）；`workbench` 接入 `apply_antigravity_in_process_portal` / `remove_antigravity_in_process_portal` / `save_antigravity_gateway_route_state`（零明文密钥落盘）与 `apply_claude_code_statusline` / `remove_claude_code_statusline`（防符号链接与防覆盖用户自定义 `statusLine`），并同步开放 `cca-app-manager` 零 GUI 命令行入口 `--cca-claude-statusline`。
2. **Claude Desktop Windows Store MSIX 便携克隆泛化 + `18.35363+` 抗哈希表面锚点**：
   - `workbench` 新增 `prepare_claude_portable_copy`（校验商店 `AppxManifest.xml` 与包级溯源、`Claude.exe`、双归档 `app.asar` + `ion-dist.asar`、防越界/符号链接、进程守卫与 SHA-256 原子发布），并在 `scan_all_apps` 优先呈现便携副本及双 ASAR 注册；`adapter-claude` 新增无哈希依赖表面锚点规划器 `portal_patch`（明确拒绝 macOS），已通过本机原版 `Claude_18.35363.2.0`（117.5 MB `app.asar` + 250.9 MB `Claude.exe`）内存级表面锚点定位、ASAR 重打包、`Claude.exe` PE 完整性同步（保留 `ion-dist.asar` 哈希不变）与二次规划幂等验证。
3. **Codex 零依赖原生 Rust stdio MCP 服务**：
   - `cca-app-manager` 内置零 GUI 入口 `--cca-codex-mcp-stdio <server-dir>`，无需 Node.js 且不要求 CCA 主程序常驻，兼容 MCP `2026-07-28` 与 `2025-11-25..2024-11-05` 握手及 `_meta["openai/ui"]` 全局侧栏入口，结合 `adapter-codex::read_local_codex_route_summary` 实现离线零明文密钥只读查询与默认隐私遮罩。
- **本轮全量验收结果**：默认配置下的全工作区 Rust **466 通过 / 0 失败**（含新增 `suite_f_portal_and_claude_portable` 3/3）、锁定发行版桌面专项 **109 通过 / 0 失败**（lib 48 + `build_flavor` 28 + `connections_ipc` 31 + `ipc_contract` 2）、两种配置的 `cargo clippy -D warnings` 与 `cargo fmt --check`、Node 专项 **5/5**、前端生产构建与 Vitest **123/123**、真实原版 `Antigravity 2.38.0` 与 `Claude 18.35363.2.0` 内存级往返测试均通过。

### Claude Desktop 托盘/菜单/同窗口切线运行时与前端 Tab 1/Tab 3 接线（2026-12-06）

1. **Claude Desktop `18.35363+` 进程内托盘、应用菜单、3P 底栏与同窗口无损切线**：
   - 在 `.vite/build/launcher.js`（位于 V8 `.jsc` 编译缓存边界外、无 chunk 哈希）注入受管主进程运行时 `.vite/build/cca-claude-portal-main.cjs`，跨语种与跨版本稳定拦截 `Tray.prototype.setContextMenu`、`Menu.setApplicationMenu` 与 `BrowserWindow.prototype.setMenu`，并在原窗口位置保留 `window-state.json` 与 1P 会话 Cookie、通过更新 `<Claude-3p>/claude_desktop_config.json` 的 `deploymentMode` 与官方 `--claude-first-party-sign-in` / `--restarted-by-app` 参数完成显式确认后的同窗口 1P/3P 切线（零密钥读写）；`.vite/build/mainView.js` 仅在本地 3P 非 `https:` 渲染器挂载 Shadow DOM 底栏并与主进程 IPC 联动。
   - `workbench` 新增 `apply_claude_in_process_portal` / `remove_claude_in_process_portal`（仅限 Windows 可写安装或商店便携副本，严禁 macOS），通过 WAL 事务自动同步 `Claude.exe` PE 完整性哈希，移除时若并存双 ASAR 汉化则仅剥离门户哨兵并保留汉化，否则字节级还原原包；已通过本机原版 `Claude_18.35363.2.0`（117.5 MB `app.asar` + 250.9 MB `Claude.exe`）内存级双轮往返与剥离复核。
2. **Codex 免 Node 原生 stdio MCP 本机部署与前端 Tab 1 / Tab 3 全接线**：
   - 新增 `install_codex_native_mcp_plugin`（仅在定制配置中启用 Codex 侧栏后可用），保留导出 ZIP 的公共确定性，同时在本机一键生成指向 `<cca-app-manager> --cca-codex-mcp-stdio ./server` 的免 Node.js、免 CCA 常驻插件目录。
   - Tab 1 接通 Claude Desktop 商店版「创建便携副本」、Claude Code 官方「启用/移除原生状态栏」，以及按发行版与平台双门控（默认配置或 macOS 下自动隐藏，Windows 定制构建需二次确认并遮罩路径）的 Claude 与 Antigravity 进程内入口控制；Tab 3 接通 Codex「本机免 Node 部署原生 MCP 侧栏」。
- **本轮全量验收结果**：默认配置下的全工作区 Rust **469 通过 / 0 失败**（含 `suite_f` 4/4）、锁定发行版桌面专项 **110 通过 / 0 失败**（lib 49 + `build_flavor` 28 + `connections_ipc` 31 + `ipc_contract` 2）、两种配置的 `cargo clippy -D warnings` 与 `cargo fmt --check`、Node 专项 **8/8**（含 `scripts/test-claude-portal.cjs` 3/3）、前端生产构建与 Vitest **125/125**（7 个文件）、真实原版 `Claude_18.35363.2.0` 升级版内存级验证 **1/1** 全部通过。

### Windows 隔离真机冷启动验收与 M4 发布流水线起步（2026-12-06）

已完成四项 Windows 真机隔离联调并修复实机暴露的 Anthropic Developer MSIX 溯源缺口，详见[Windows 隔离真机验收记录](acceptance/windows-m3a-post-slices-live-verification.json)：

1. **原生零 GUI CLI 与 Codex 免 Node stdio MCP 实机子进程验收**：
   - 真实 `cca-app-manager.exe --cca-claude-statusline`：**39 ms** 退出码 0、零弹窗、默认隐私遮罩（`CCA: Provider | Claude Opus 4 | Key: Unverified | Bal: ****`）、零密钥泄漏。
   - 真实 `cca-app-manager.exe --cca-codex-mcp-stdio`：**45 ms** 完成 5 条 JSON-RPC 往返（`2026-07-28` 预握手、`2025-11-25` 握手、`resources/read`、`open_portal` 与离线私有 `_meta["cca/localRoute"]` 状态读取），`content: []` 不泄入模型上下文、零 Node.js、零 CCA 常驻、零密钥泄漏。
2. **Antigravity `2.38.0` 隔离副本真机冷启动验收**：
   - 通过生产 `apply_antigravity_in_process_portal` 纯 ASAR 注入，`Antigravity.exe` SHA-256 零变更，隔离 `--user-data-dir` 冷启动正常且 CDP 就绪（`cdp_ready=true`），清理测试进程树后 `remove_antigravity_in_process_portal` 100% 字节级还原 `app.asar`。
3. **Claude Desktop `18.35363.2.0` Developer MSIX 溯源、PE 完整性同步与真机冷启动验收**：
   - 实机发现 Anthropic 官方 Windows MSIX 采用 `SignatureKind=Developer`（`CN="Anthropic, PBC"` / `DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1`）且对 `app.asar.unpacked\...\claude-native-binding.node` 打包后追加签名（header `12,818,944` vs 盘上与 `AppxBlockMap.xml` `12,839,760` 字节）。
   - 已在 `electron-state` 新增硬件验真的 `OfficialPublisherPin::anthropic_claude_windows()`（仅在显式 `windows_allow_developer_msix = true` 时校验系统登记根 + `AppxSignature.p7x` + `Claude.exe` DigiCert 签名，Codex 仍严格限定微软商店 `CodeIntegrity.cat`）并在 `claude_portable.rs` 写入 `store-provenance.json`。
   - 复测实机通过：171 文件便携克隆 + `store_provenance_verified=true` + 进程内入口注入与 `Claude.exe` PE 完整性同步 + 真实 `Claude.exe` 冷启动通过 Electron `EnableEmbeddedAsarIntegrityValidation` 且正常生成无错 `main.log` + 移除入口后 `app.asar` 与 `Claude.exe` 100% 字节还原。
4. **M4 跨平台发布与 CI 门禁起步**：
   - 更新 `.github/workflows/ci.yml` 补齐 `npm run test:effects`、三端门户 Node 回归与 `cargo fmt --check`；新增 `.github/workflows/release.yml` 覆盖 Windows x64、macOS arm64/x64、Linux x64（含 `umask 077` 权限校验）、`SHA256SUMS.txt` 与 SLSA `actions/attest-build-provenance` 构建来源证明。
5. **真实窗口级交互与热切线实测闭环（2026-12-06 补测签收）**：
   - **Antigravity App `2.38.0` 固定底栏 + 窗口内热切线**：补齐 `defaultReadSecret`（直连 Windows Credential Manager `advapi32.dll::CredRead` 且严格限定 `cca-app-manager:*` 命名空间，切回官方时清空进程内密钥缓存）与回环网关白名单校验；在真实 `Antigravity.exe 2.38.0`（`PID 21928`）通过 CDP 实测固定底栏挂载（`195.84 × 28 px`）、点击展开隐私遮罩弹层（`274 × 103.14 px`，`Balance: ****`，DOM 零明文密钥）、窗口内点击 `Gateway` → 触发 `languageServer.ccaRestartForRoute()` 与盘上线路状态同步 → 再点 `Official` 无损回切，全程同一 Electron 进程不重启，`Antigravity.exe` SHA-256 零变更，卸除后 `app.asar` 100% 字节还原（注：未登录欢迎页不发模型 RPC，原生 OpenAI/GenAI 回环推理已在 `windows-antigravity-gateway-and-portal-probe.json` 单独验通）。
   - **Claude Desktop `18.35363.2.0` 菜单/托盘与同窗口 3P → 1P 重启实测**：实机定位到 Windows 版 Claude 托盘右键走 `Tray.prototype.popUpContextMenu`（而非 `setContextMenu`）、左上角汉堡菜单走 `Menu.getApplicationMenu()?.popup(...)`（且要求保留原 `Menu` 实例引用），以及 `index.pre.js` 启动期清理 `CLAUDE_USER_DATA_DIR` 后 3P 根目录落在 `%LOCALAPPDATA%\Claude-3p`。补齐 `MenuItem` 原地 `append` + `Menu.prototype.popup` + `Tray.prototype.popUpContextMenu` 挂钩后，在零调试开关的真实隔离 `Claude.exe 18.35363.2.0`（171 文件克隆、`store_provenance_verified=true`）实测通过：Boot 1（`3p`，`PID 8228`）实时注入应用菜单（`文件 / 编辑 / 视图 / 转到 / 帮助 / cca-claude-portal-menu`）与系统托盘（`显示应用 / 重置窗口位置 / 打开快速输入 / 重启 Claude / cca-claude-portal-tray / 退出`）→ 触发 `app.relaunch` 切至 Boot 2（`1p`，`PID 18008`，携带 `--claude-first-party-sign-in --restarted-by-app`），`claude_desktop_config.json` 原子翻转为 `"1p"`，无关 `mcpServers`、`configLibrary/_meta.json` 与 `window-state.json` 100% 保留，卸除后 `app.asar` 与 `Claude.exe` 100% 字节级还原（注：冷启动未登录态在 7s 等待窗内未渲染本地 `app://localhost` 3P 对话 DOM，且 preload 守卫按安全边界拒绝向远端 `https://claude.ai` 注入 DOM）。
