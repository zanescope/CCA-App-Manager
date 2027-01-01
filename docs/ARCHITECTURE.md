# CCA-App-Manager 架构设计

`CCA-App-Manager` 用于统一管理 **Codex（Desktop / CLI）**、**Claude（Desktop / Code）** 和 **Antigravity（Desktop）**。用户可以通过图形界面完成环境检测、软件安装、版本更新、界面汉化、接口配置、模型核验与分级卸载。

整个系统的核心工程约束是：每一次会修改本机文件或配置的操作，都必须清楚回答三个问题——**目标目录归谁管理、用户提前确认了哪些变更、如果中途崩溃如何安全恢复**。

## 系统能力与子系统规范索引

| 产品能力域 | 核心职责摘要 | 子系统设计规范 |
|---|---|---|
| 安装检测、备份、汉化与兼容恢复 | 跨进程有序资源锁、写前日志（WAL）事务、版本绑定备份集、三端语义 AST 汉化与 `AsarOverlay` 单事务组合管线；离线签名兼容规则同步、未知新版 `L0–L2` 只读预探测与升级后自动恢复。 | [客户端适配与词库](design/localization.md) · [兼容规则与同步](design/compatibility-feed.md) · [文件事务协议](design/transactions.md) |
| 安装、受控回退、自更新与分级卸载 | 多源断点续传、`1.5 GB` 有界安装包缓存、本地离线归档导入、两代便携目录原子切换、同版重装与 `N-1..N-4` 历史回退（带加密配置与 SQLite 快照）、Claude 运行组件离线修复、管理器按渠道自更新交接，以及 L1–L4 分级安全卸载。 | [安装生命周期设计](design/lifecycle.md) · [Claude 运行组件](design/claude-code-runtime.md) |
| 接口配置、进程内门户与发行版定制 | Tab 3 支持 Codex、Claude Code、Claude Desktop 与 Antigravity（`openai` / `genai` 双协议）的官方与第三方线路无损互切，并在开启自定义端点的构建中支持本机回环 HTTP。定制构建通过 `CCA_FLAVOR_CONFIG` 生成品牌策略、受限 `cca://` 深链、跨平台导出包/连接器及 Windows 双架构进程内配置插件。 | [接口配置与发行版定制](design/connections.md) · [客户端快捷入口](design/client-portal.md) · [插件交互](design/desktop-plugin-ux.md) · [模型支持清单](design/desktop-model-support.md) |
| 模型核验与分段审计 | Tab 4 提供只读 L0 模型列表连通性校验、L1 协议特征与缓存计量、L2 长上下文海捞针与 L3 独立基线统计对照（深度核验前须在本地确认请求预算）。审计账本采用内存分段候选索引与脱敏 JSONL 存储。 | [模型核验设计](design/verification.md) · [验证体系与交付标准](TESTING.md) |

## 跨平台与核心事务边界

- **Windows 四重架构身份隔离**：严格区分①操作系统原生架构（决定同版本 MSIX 商店包优先级与独立 `LaunchCodex.exe` 选型）、②管理器自身编译目标（用于管理器自更新选包）、③目标客户端宿主二进制真实 ABI（解析 PE 头与加载配置识别 `x64` / `ARM64` / `ARM64EC`，进程内 `.node` 模块必须与宿主 ABI 精确一致，遇到未知、混合 ABI 或策略不符一律 Fail-Closed 拒绝部署）。Windows 构建按 Cargo 目标目录同时编译并内嵌 `x64` 与 `ARM64` 双份原生载荷。
- **Linux 桌面挂载、进程与加密凭据边界**：扫描时结合挂载类型、只读标志与包管理器归属区分只读 AppImage、系统包与可写便携目录；进程检查仅针对同一有效用户（`euid`）且命中目标安装范围的桌面进程提示占用（当沙箱或权限导致 `/proc/<pid>/exe` 不可读时，人工退出确认票据 `processReview` 仅在单次操作内对同一批 `(pid, 启动时间)` 生效）。解锁系统钥匙串（D-Bus Secret Service）与启用本地加密库均在文件锁外由用户显式触发；缺少持久钥匙串环境时，可在日志页确认启用用户私有目录（`0700`/`0600`）下的 `ChaCha20-Poly1305` 本地加密凭据库（同账户本地进程可读，绝不回退明文）。
- Linux Secret Service 在同一私有连接上先确认服务响应，再建立加密会话。进程内只串行初始化，用户提示和数据读写不占用初始化锁。保留按槽位的总线租约。建连、集合判定和解锁时核对服务归属，服务异常不视作缺少持久凭据库。详见[异常与恢复测试](acceptance/windows-keyring-3503ae3.md)。
- **单事务归档叠层与只读缓存隔离**：归档修改统一经 `ClientDriver` 与 `AsarOverlay` 在可信原件（`Stock`）视图上按序叠加语言层与插件层，主包和副包各自独立执行「保留现场（`KeepLive`）」「精确还原原版（`RestoreExactStock`）」或「单次流式重包（`RepackStock`）」。扫描缓存将 ASAR 分块摘要与外置 `unpacked` 目录树分开校验失效，且仅在显式保存扫描摘要时落盘；一切写盘前核验均直接读取现场文件，绝不将展示缓存当作写入授权。
- **分段审计索引与动作兼容**：同一事务可记录多条生命周期动作。内存分段索引仅用于快速定位候选文件偏移，命中后仍回读原始 JSONL 行核对事务 ID、安装标识与逐文件回滚记录，并在日志轮转、文件被外部替换或冷启动时自动重扫。界面展示与诊断导出共享 [audit_actions.json](../crates/workbench/src/audit_actions.json) 标签映射，已落盘动作名保持稳定兼容。

## 四层模块架构与依赖方向

`workbench` 作为应用层唯一编排入口组合下层能力；Windows 便携启动器与原生门户模块独立编译为双架构载荷供宿主进程加载，三端适配器仅在内存与受管暂存区生成内容变换计划。

```text
src/ (React 19 双布局界面)  ──▶  src-tauri/ (桌面命令分发、窗口权限与系统交接)
                                      │
                                      ▼
                            crates/workbench/          (第 4 层：应用编排、路径/进程守卫、审计存储)
                             ├── crates/adapters/      (第 3 层：客户端规则与宿主组件)
                             │     ├── codex/ · claude/ · antigravity/
                             │     ├── shared/         (adapter-shared 共享探测与门户辅助内核)
                             │     └── codex-launcher/ · codex-sidebar-native/ (Windows 双架构载荷)
                             ├── crates/engines/       (第 2 层：按产品能力划分的垂直引擎，彼此独立)
                             │     ├── electron-state/ (依赖 tx-engine + asar-core + binary-inspect)
                             │     ├── installer/      (依赖 tx-engine + http-transport + binary-inspect)
                             │     ├── connections/    (双槽位状态机、系统/本地加密凭据库、会话历史同步)
                             │     └── verifier/       (依赖 http-transport + privacy-redact，纯只读核验)
                             └── crates/foundation/    (第 1 层：无业务耦合的通用安全底座)
                                   ├── fs-guard/       (路径无跟随检查、重解析点标签分类与句柄身份)
                                   ├── binary-inspect/ (PE/Mach-O/ELF/Fuses 检查与客户端版本比较)
                                   ├── tx-engine/      (跨进程有序锁、退避重试、原子替换、WAL 与私有存储)
                                   ├── asar-core/      (ASAR 解析、AsarOverlay、分块哈希与宿主摘要槽同步)
                                   ├── endpoint-policy/ (API 路径、回环 HTTP 字面量与公网目标策略，零网络 I/O)
                                   ├── http-transport/ (逐跳地址核验、连接 IP 固定、Fake-IP 过滤与连接池)
                                   ├── privacy-redact/ (URL/路径/凭据脱敏与敏感密钥内存清零)
                                   └── i18n-pack/      (三地离线词库、ICU 质检与 Oxc 跨模块保护分析)
```

| 模块路径 | 核心职责 | 架构与安全边界 |
|---|---|---|
| [src/app](../src/app) | 顶层壳层、双布局导航、进程关闭弹窗控制与跨页会话状态 | 组合各业务模块，切换页面时保留未提交的表单草稿与扫描快照。 |
| [src/features](../src/features) | `localization`、`lifecycle`、`connections`、`verification`、`audit`、`updates`、`advanced` 七个业务特性模块 | 双布局共用 [src/shared/ipc](../src/shared/ipc) 强类型命令层；最终路径白名单、资源锁与写入授权一律由后端裁决。 |
| [src-tauri](../src-tauri) | Tauri v2 桌面入口、命令注册、窗口来源校验与操作系统集成 | 业务逻辑统一收口至 `workbench`；`ipc_contract` 集成测试逐字节锁死前后端命令与字段兼容性。 |
| [crates/workbench](../crates/workbench) | 安装扫描、路径/进程守卫、兼容规则求值、跨引擎事务编排与审计账本 | 应用层唯一业务入口，无需启动桌面窗口即可运行完整工作区测试套件。 |
| [crates/foundation/fs-guard](../crates/foundation/fs-guard) | 路径重定向检查、文件类型校验与打开句柄身份核对 | Windows 按重解析标签精确拦截符号链接与目录联接，放行 WOF 压缩与云盘过滤普通文件并在哈希前后复核身份。 |
| [crates/foundation/binary-inspect](../crates/foundation/binary-inspect) | PE / Mach-O / ELF 架构识别、Electron Fuses 扫描与客户端版本排序 | 供安装器、签名预检与三端适配器共用同一套二进制检查与语义版本比较规则。 |
| [crates/foundation/endpoint-policy](../crates/foundation/endpoint-policy) | 端点 URL 规范化、本机回环 HTTP 字面量护栏、同源判定与公网 IP 规则 | 纯内存语法与策略计算；DNS 解析、套接字连接与逐跳重定向校验交由 `http-transport` 执行。 |
| [crates/foundation/tx-engine](../crates/foundation/tx-engine) | 跨进程有序路径锁、原子替换、流式预像回滚、终态 WAL 归档与私有存储 | 写入方通过 `TxRequest` 声明变更载荷，锁内核对事务 ID，并在终态收尾阶段幂等执行提交后回调。 |
| [crates/foundation/asar-core](../crates/foundation/asar-core) | ASAR 索引解析、`AsarOverlay` 叠层、流式重包、4 MiB 分块哈希及宿主摘要槽同步 | 负责归档结构与输出完整性；流式重包期间对未修改条目同样执行完整性核验。 |
| [crates/foundation/privacy-redact](../crates/foundation/privacy-redact) | URL、本机路径、凭据回显脱敏及敏感内存清零（`Zeroize`） | `verifier` 与 `workbench` 共用脱敏规则，由 `workbench` 控制审计与诊断导出的脱敏字段范围。 |
| [crates/foundation/http-transport](../crates/foundation/http-transport) | 逐跳 DNS 解析校验、IP 固定（Pinning）、双栈 Fake-IP 剔除与连接池复用 | 由上层下载器或核验器显式指定地址策略（纯公网 HTTPS 或允许本机回环服务）及重定向规则。 |
| [crates/foundation/i18n-pack](../crates/foundation/i18n-pack) | 内置三地离线词库、编译期与加载期质检、Oxc AST 跨模块保护求解 | 只读扫描、预览与预探测仅查询已有缓存并更新内存 LRU；仅在显式写操作中才允许创建锁并持久化分析缓存。 |
| [crates/engines/electron-state](../crates/engines/electron-state) | Electron 七态基线分类、版本绑定 `BackupSet`、三态归档事务与代码签名核验 | 组合 `tx-engine` 与 `asar-core`，通过提交后回调原子推进备份集状态与 macOS 包重签验证。 |
| [crates/engines/installer](../crates/engines/installer) | 清单摘要校验、多源续传、安全解压、两代便携目录发布、CLI `PATH` 引用计数与 L1–L4 卸载 | 依赖 `tx-engine` 与 `http-transport`；客户端专属的产品身份与归属校验由 `workbench` 注入。 |
| [crates/engines/connections](../crates/engines/connections) | 四端官方/第三方线路预览与确认、凭据库分片加密、受管字段还原与会话历史同步 | 复用跨进程锁与文件守卫；凭据按发行配置隔离，Linux 无钥匙串环境支持显式启用本地加密库。 |
| [crates/engines/verifier](../crates/engines/verifier) | 接口连通性与模型行为核验引擎（L0–L3） | **100% 纯只读**，仅使用当次请求传入的内存凭据，物理隔离一切具备本地配置写入能力的模块。 |
| [codex](../crates/adapters/codex) · [claude](../crates/adapters/claude) · [antigravity](../crates/adapters/antigravity) | 三端安装探测、语义 AST 汉化变换与进程内门户补丁规划 | **纯规则规划层**：仅向 `workbench` 持锁创建的受管暂存接收器输出替换项，自身不持有目标目录写权限。 |
| [crates/adapters/shared](../crates/adapters/shared) | 跨客户端共享的系统架构检测、CLI 发现与门户 JS/Rust 安全内核 | 收敛公共安全原语，同时完整保留三端各自独立的归档拓扑、宿主入口与会话迁移特例。 |
| [codex-launcher](../crates/adapters/codex-launcher) · [codex-sidebar-native](../crates/adapters/codex-sidebar-native) | Windows 便携环境隔离启动器与进程内原生门户 Node-API 模块 | 按目标架构分派 `x64` 或 `ARM64` 载荷；`CredReadW` 同步取钥与端内切线均受编译期发行策略约束。 |

## 桌面 IPC 契约与写会话守卫

- **统一错误契约**：底层引擎在故障源头判定精确错误类别，`workbench` 统一收敛映射为 [WorkbenchError](../crates/workbench/src/error.rs)，Tauri 命令层向前端返回稳定的 `{ code, message }` 结构供界面按 `code` 呈现修复指引。
- **自动生成与契约门禁**：全部 IPC 命令参数与返回值类型自动导出至 [generated.ts](../src/shared/ipc/generated.ts)。Tab 3 切换确认命令绑定客户端标识与一次性预览票据，恢复命令绑定客户端标识；涉及进程检查的命令统一支持可选的 Linux 单次人工确认字段 `processReview`。修改 Rust IPC 类型后执行 `cargo run -p cca-app-manager --example export_ipc` 更新绑定，`cargo test -p cca-app-manager --test ipc_contract` 会逐字节校验生成文件并通过真实 Tauri 分发器核验全部命令签名与参数兼容性。
- **防碰撞事务 ID 与写会话守卫**：全仓统一调用 [tx_engine::next_tx_id](../crates/foundation/tx-engine/src/tx_id.rs) 生成由「操作前缀 + 毫秒时间戳 + PID + 进程内原子序号 + 随机后缀」组成的事务编号（崩溃恢复沿用 WAL 中持久化的原 `tx_id`）。一切安装目录写操作均通过 `GuardedMutationSession` 同时持有目标独占锁与不可中断操作阶段（阻止提交期被关窗或自更新强退打断），并由编译期 `ClientAdapter` 注册表统一注入各端进程与包重签策略（详见[安装生命周期](design/lifecycle.md)与[文件事务协议](design/transactions.md)）。

## 客户端快捷入口的零常驻运行边界

- **Windows 进程内配置插件**：在启用客户端门户的 Windows 定制构建中，管理器完成首次安装与线路配置后即可完全退出。Codex 原侧栏、Claude 便携/可写副本（3P 侧栏底栏、应用菜单与系统托盘）及 Antigravity 固定底栏均在宿主自身进程内运行，通过受保护原生模块或系统凭据库按需读取密钥、执行 `L1 ↔ L2` 余额查询与线路切换，不引入后台常驻守护进程或本地中间人代理。所有归档与二进制改动均纳入同版 `BackupSet` 与 WAL 事务保护。
- **跨平台原生连接器与 CLI 状态入口**：macOS 与标准只读宿主通过各自官方扩展机制接入——Antigravity App 通过 `~/.gemini/config/plugins/` 加载 HTTPS MCP Apps 账户面板（IDE 独立使用 VSIX 状态栏扩展），Claude Desktop 通过远程 Streamable HTTP 连接器或本地 `.mcpb` 接入，Codex 支持免 Node.js 原生 Rust stdio MCP（`--cca-codex-mcp-stdio`）及 macOS `~/Library/Services` 服务菜单，Claude Code 支持官方 `statusLine` 零 GUI 状态输出（`--cca-claude-statusline`）。详见[客户端快捷入口设计](design/client-portal.md)与[桌面插件交互说明](design/desktop-plugin-ux.md)。

## 一次写操作如何跨越各层

1. **只读扫描与变更预览（零副作用）**：只读返回本机安装副本、版本号、未决事务、兼容预探测分级与可执行动作（卸载预览完整列出删除项与默认保留项）。后台自动恢复作为独立受控操作另行核验策略、进程、签名与事务状态，绝不在扫描或预览阶段顺手写缓存、改配置或落盘审计。
2. **白名单核验、有序加锁与锁内重读**：用户确认执行后，`workbench` 先核验目标完整祖先路径无非法重定向且处于白名单内，再按规范化物理路径全局排序获取目标目录锁及共享资源锁（如共用用户配置目录或 `PATH` 锁），持锁后立即重读磁盘版本、WAL 状态与运行中客户端进程，杜绝预览到提交之间的竞态漂移。
3. **原子执行与崩溃可重入恢复**：
   - **修改既有文件**：先写入 WAL 日志与单次操作前文件预像（`preimages/`），校验暂存产物后逐文件原子替换；长期 `BackupSet` 仅用于用户主动发起的一键还原；
   - **发布或升级便携目录**：先在同一文件系统的受管暂存目录完成解压、复制与完整性核验，再通过两代目录切换协议原子发布，自动保全用户额外放入的自有文件；
   - **交接原生安装/卸载向导**：调用系统安装器前先持久化产品身份、目标版本与操作意图并释放本地文件锁；若等待超时或管理器中途退出，下次启动先核查系统实际安装/卸载结果，再决定收尾或重试。
4. **分项反馈与脱敏审计**：界面如实区分主程序更新结果与汉化/插件恢复结果（若新版客户端已安装成功但部分可选增强项暂不兼容，完整保留可正常启动的新版客户端并清晰提示跳过明细）。终态审计日志记录目标实例、版本、变更前后 SHA-256 摘要与结果，并支持一键脱敏导出。

## 平台信任锚点与系统边界

| 模块 | 现行机制与安全边界 |
|---|---|
| [platform_signature.rs](../crates/engines/electron-state/src/platform_signature.rs) | Windows 直装主程序共用受控并发 Authenticode 探针，同时核对官方发布者证书链与包内 `app.asar/package.json` 产品身份（MSIX 独立校验 `AppxSignature.p7x` 与微软商店 `CodeIntegrity.cat` 或 Anthropic 开发者证书链）；macOS 同时核验 `CodeResources` 封印、Bundle ID、Team ID 与 Gatekeeper；Linux 桌面无统一系统级应用包官方签名锚点，统一按未验签安装策略如实分级。系统验签服务超时或暂不可用时仅返回内存态 `VerificationUnavailable` 推迟新写入，绝不降级建立本机未验证基线。 |
| [engines/verifier](../crates/engines/verifier) | L0 执行模型列表连通性与结构核验；L1–L3 复用地址策略与 DNS IP 固定，生成类请求强制禁用重定向与自动重试，支持通过 `operation_id` 即时取消在途探测。 |
| [engines/installer](../crates/engines/installer) | Windows 支持离线 MSIX、原生安装器、便携克隆/两代发布、用户 `PATH` 引用计数与快捷方式管理；macOS 通过系统打开 DMG/PKG 后在产品锁内重扫确认目标副本与实际版本，深度清理按实例移入系统废纸篓并默认保留钥匙串。 |
| [engines/connections](../crates/engines/connections) | 统一管理四端官方与服务商双槽位配置、本机回环 HTTP 字面量护栏、构建期端点白名单、受限 `cca://` 与 `ccswitch://` 深链导入及跨会话历史同步。 |

macOS 在 `CodeResources` 封印完整性与 Gatekeeper 通过的基础上，精确核对以下三组官方身份，且任何改包写入均逐架构切片预检不含 Cowork 虚拟化权限（`com.apple.security.virtualization`）、强制动态库验证或受限 Provisioning Profile 权限（`arm64` 与 `x86_64` 统一走暂存副本重签与校验，一键还原则直接回写原厂备份）：

| 客户端 | 官方 Team ID | Bundle ID |
|---|---|---|
| Codex | `2DC432GLL2` | `com.openai.codex` |
| Claude | `Q6L2SF6YDW` | `com.anthropic.claudefordesktop` |
| Antigravity | `EQHXZ8M8AV` | `com.google.antigravity` |

## 开源与发行边界

公开仓库仅分发管理器源码与离线词库，不存储或分发任何第三方商业软件安装包。编译期 `CCA_FLAVOR_CONFIG` 决定默认品牌、可选快捷入口、允许的服务商主机与自更新渠道；涉及可能产生费用的深度模型核验或 L4 个人数据清理均须经用户显式二次确认；兼容源同步与客户端升级后自动恢复均支持用户在界面中随时独立开关。
