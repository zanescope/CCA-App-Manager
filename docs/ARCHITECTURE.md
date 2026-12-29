# CCA-App-Manager 架构设计

`CCA-App-Manager` 用于统一管理 **Codex（Desktop / CLI）**、**Claude（Desktop / Code）** 和 **Antigravity（Desktop）**。用户可以通过图形界面完成环境检测、软件安装、版本更新、界面汉化、接口配置、模型核验与分级卸载。

整个系统的核心工程约束是：每一次会修改本机文件或配置的操作，都必须清楚回答三个问题——**目标目录归谁管理、用户提前确认了哪些变更、如果中途崩溃如何安全恢复**。

## Phase 4 平台与事务边界

- Windows 的系统原生架构决定同版商店包的优先级和独立启动器。管理器自更新使用管理器编译目标。进程内插件依据选中副本的 PE 与加载配置匹配，未知、混合 ABI 或策略不符时拒绝部署。编译时按 Cargo 目标目录取双份原生文件。
- Linux 先区分挂载镜像、系统包和便携副本，再复核写入条件。只对同一有效用户、同一安装范围的桌面进程提示占用。无法读取路径时，人工确认只针对同一批进程用一次。解锁系统钥匙串和启用本地加密库均由用户触发。没有持久集合时可在日志页选择本地库，密钥与记录保存在同一用户私有目录，同一账户的其他程序仍可访问。
- 归档写入使用 `ClientDriver` 和 `AsarOverlay`。主包和副包分别保留、精确还原或从可信原件重新打包。扫描的分块记录与外部树分开失效。只有保存摘要才会写扫描缓存，写入检查不使用缓存作为授权。
- 审计同一事务可以有多种动作。内存索引只筛选候选行，仍核对原始动作、安装和旧回滚记录。轮转、外部替换及冷启动时重新读取。展示与诊断共用 `crates/workbench/src/audit_actions.json`，保留旧落盘动作。
- 见[联合验收](acceptance/phase-4-joint-acceptance-2026-12-29.md)和[旧分支去向](acceptance/phase-4-branches-2026-12-29.md)。

## 产品能力与实现进展

| 产品能力 | 当前实现状态 | 详细设计与验收标准 |
|---|---|---|
| 安装检测、备份、崩溃恢复与汉化 | 已实现跨进程文件锁、多文件事务与恢复、版本化备份，以及 Codex Desktop 汉化与还原闭环。Claude 与 Antigravity 已通过汉化、备份及还原回归。 | [客户端适配与词库](design/localization.md) · [文件事务与恢复协议](design/transactions.md) · 套件 A/B/C |
| 桌面端与命令行工具的安装、更新与卸载 | 已实现 `crates/engines/installer`、`workbench` 升级衔接汉化编排、桌面端 IPC 与 Tab 2 界面，覆盖多源断点续传下载、本地离线压缩包导入、两代目录切换恢复、命令行工具与共享 `PATH` 引用计数、系统安装意图核对及 L1–L4 分级安全卸载，通过套件 E 全部回归验证。 | [安装生命周期设计](design/lifecycle.md) · 套件 E |
| 接口配置与发行版定制 | M3A 核心链路已完成收口签收（基线 `c9caa81`）。Tab 3 经 Tauri IPC 调用工作台和 connections 引擎，原生端绑定预览、凭据与一次性确认票据，按构建期主机白名单校验第三方切换；Codex 配置与历史在同一配置目录锁内同步；切回官方支持接管受新发行版限制的未决提交。桌面原生端接收 `cca://` 深链与独立轻量状态页请求，Windows/Linux（WSLg DEB/RPM/AppImage + GNOME Keyring）已通过持久关联与冷启动转发验收。管理器品牌和可选快捷入口由同一构建期配置生成。默认构建不添加快捷入口。Windows Codex 固定商店版原侧栏已验收账号区上方入口、折叠顶栏、可选「视图」菜单、L1↔L2 通用网关额度/独立验 Key 与运行中线路切换；Claude Desktop 已验收本地 `.mcpb`、标准版 Artifacts 与 3P 固定会话冷启动/预注册 OAuth；Antigravity 已验收 IDE 状态栏 VSIX、App `2.38.0` Plugins 双入口与精确 `preload` 锚点。受限于第三方宿主未开放接口的固定位置/同窗口切换、具体服务商生产契约及 macOS / 原生 Linux 物理真机验收已明确划出 M3A 边界，见[M3A 边界收口说明](roadmap.md#m3a-边界收口说明)。 | [接口配置与发行版定制](design/connections.md) · [客户端快捷入口](design/client-portal.md) · M2.5 / M3A |
| 模型核验与操作审计 | Tab 4 提供 L0 模型列表结构校验、L1 协议一致性与缓存计量、L2 长上下文定位和 L3 独立基线统计。深度核验通过本地预算预览取得用户确认，报告与 JSONL 审计使用脱敏证据。 | [模型核验设计](design/verification.md) · 套件 D |

各阶段里程碑与具体验收条件见[路线图与验收标准](roadmap.md)。

## 四层模块架构与依赖方向

为了避免通用文件系统能力与 Electron 专属逻辑耦合，Rust 后端按严格的四层单向依赖划分（上层依赖下层，同层引擎互不依赖）：

```text
src/ (React 19)  ──▶  src-tauri/ (薄壳命令入口，仅依赖 workbench)
                            │
                            ▼
                  crates/workbench/          (第 4 层：应用编排、路径/进程守卫、审计存储)
                   ├── crates/adapters/      (第 3 层：纯规则适配器，无写盘权，不依赖 tx-engine)
                   │     ├── codex/
                   │     ├── claude/
                   │     └── antigravity/
                   ├── crates/engines/       (第 2 层：按产品能力划分的垂直引擎，彼此独立)
                   │     ├── electron-state/ (依赖 tx-engine + asar-core)
                   │     ├── installer/      (依赖 tx-engine + http-transport)
                   │     ├── verifier/       (依赖 http-transport + privacy-redact，只读核验)
                   │     └── connections/    [双槽位、系统钥匙串、历史同步]
                   └── crates/foundation/    (第 1 层：无业务语义的通用底座)
                         ├── fs-guard/       (符号链接与 Windows 重解析点识别，只读)
                         ├── tx-engine/      (跨进程锁、重试、原子替换、通用 WAL、审计结构)
                         ├── asar-core/      (ASAR 格式、分块哈希、可执行文件/plist 摘要槽)
                         ├── endpoint-policy/ (API 版本路径、门户主机与公网 IP 规则，无网络请求)
                         ├── http-transport/ (逐跳地址校验、固定 IP 和连接池)
                         ├── privacy-redact/ (文本脱敏、凭据遮蔽和内存清零)
                         └── i18n-pack/      (词库格式、内置离线词库、SHA-256 校验与质检)
```

| 目录 | 核心职责 | 架构边界 |
|---|---|---|
| [src/app](../src/app) | 顶部栏、标签导航与跨标签会话状态 | 组合各功能页面，切换标签时保留未完成的输入和扫描状态。 |
| [src/features](../src/features) | `localization`、`lifecycle`、`connections`、`verification`、`audit` 五个功能模块 | 通过 [src/shared/ipc](../src/shared/ipc) 调用后端；所有路径权限、锁和写入决策均由 Rust 后端最终把关。 |
| [src-tauri](../src-tauri) | Tauri v2 桌面入口、命令注册与桌面端 IPC 集成测试 | **仅依赖 `workbench` 与 `tauri`**，不直接调用底层引擎或适配器，保证命令名与字段向后兼容。 |
| [crates/workbench](../crates/workbench) | 本机安装扫描、路径白名单检查、进程检查、流程编排与审计账本 | 应用层唯一入口，不依赖桌面窗口环境即可运行全部核心测试。 |
| [crates/foundation/tx-engine](../crates/foundation/tx-engine) | 跨进程路径锁、原子发布、流式预像与回滚、终态 WAL 归档 | 写入引擎通过 `TxRequest` 声明内存或文件载荷。锁内检查事务 ID，并在终态收尾时调用业务方提供的同步回调。 |
| [crates/foundation/asar-core](../crates/foundation/asar-core) | ASAR 头部索引、按需读取、流式重包、整项与 4 MiB 分块校验，PE、Mach-O 与 plist 摘要同步 | 负责格式解析和输出完整性。重包时也会校验未改动条目。 |
| [crates/foundation/privacy-redact](../crates/foundation/privacy-redact) | URL、路径、凭据与文本脱敏，持有并清零请求密钥 | 核验器与工作台共享文本策略。工作台负责选择审计记录中需要脱敏的字段。 |
| [crates/foundation/http-transport](../crates/foundation/http-transport) | 逐跳解析地址、检查解析结果、固定连接 IP 与复用连接 | 下载器与核验器分别决定允许的目标、环回访问和重定向。 |
| [crates/foundation/i18n-pack](../crates/foundation/i18n-pack) | 词库格式定义、内置离线词库、外部词库 SHA-256 校验、质量检查、受保护 JS 词条清单及共享 JS 词法/结构保护引擎 | 独立数据包与词法底座模块，无磁盘写入，供各客户端适配器复用。 |
| [crates/engines/electron-state](../crates/engines/electron-state) | Electron 应用七种状态基线分类、版本绑定备份集、版本化补丁与还原事务 | 组合 `tx-engine` 与 `asar-core`，通过提交后回调同步备份集状态。 |
| [crates/engines/installer](../crates/engines/installer) | 开放清单校验、多源断点续传下载、防越界 ZIP 解压、两代目录切换、命令行工具与 `PATH` 引用计数、系统安装意图核对与 L1–L4 分级卸载 | 依赖 `tx-engine` 和 `http-transport`。客户端特有的安装校验由 `workbench` 注入。 |
| [crates/engines/connections](../crates/engines/connections) | 官方订阅与 API 槽位的配置预览、确认、历史同步与恢复 | 复用 `tx-engine` 与 `fs-guard`，通过原生系统钥匙串隔离配置快照与凭据。 |
| [crates/engines/verifier](../crates/engines/verifier) | 接口连通性与模型核验引擎（L0–L3） | 严格只读，仅使用本次输入的凭据；**不得依赖任何具备本地配置写入能力的模块**。 |
| [codex](../crates/adapters/codex) · [claude](../crates/adapters/claude) · [antigravity](../crates/adapters/antigravity) | 各客户端的安装路径探测、目录校验、补丁变换规则与配置修改计划 | **纯规则层**。适配器向调用方注入的回调提交替换内容。工作台持锁并指定暂存位置，适配器没有输出路径或安装目录写入权限。 |

## 桌面 IPC 契约与事务身份

业务层在判定错误的位置选择错误类型。工作台将引擎错误映射为 `WorkbenchError`，桌面命令返回稳定的 `{ code, message }`。前端按 `code` 选择提示，并可展示原始上下文。[错误类型与映射](../crates/workbench/src/error.rs)

IPC 的数据类型、命令参数和返回值生成到 [generated.ts](../src/shared/ipc/generated.ts)。Tab 3 的确认命令接收客户端标识和一次性预览票据，恢复命令接收客户端标识。两条命令均可另带 Linux 桌面的单次进程确认票据，原有调用仍可省略该字段。发行版策略由原生端注入。修改 Rust 端后运行 `cargo run -p cca-app-manager --example export_ipc`。运行 `cargo test -p cca-app-manager --test ipc_contract` 会逐字节核对生成文件，并通过真实 Tauri 分发器检查既有命令名、参数拼写、必填项和可选项。

桌面命令和工作台统一使用 `tx_engine::next_tx_id`。ID 由操作前缀、毫秒时间戳、进程 ID、进程内原子序号和随机后缀组成。重启后即使时钟、PID 和序号重复，生成器仍会获取新的随机后缀。恢复既有事务时使用 WAL 中保存的原 ID。[事务 ID 生成器](../crates/foundation/tx-engine/src/tx_id.rs)

安装目标写入统一由 `GuardedMutationSession` 持有目标锁和操作阶段。编译期 `ClientAdapter` 注册表为三种客户端提供进程和 bundle 策略。目录发布的来源恢复与文件事务的签名、备份留存分别见[生命周期设计](design/lifecycle.md)和[事务协议](design/transactions.md)。

### M3A 一次配置后的运行边界

CCA 完成首次配置后可退出。Codex 原侧栏查询复用现有主进程、本机 App Server 和界面进程。主进程调用固定的只读探针，按当前线路、发行策略与隐私状态投影余额和密钥状态。 发行版配置的 L1 网页入口由主进程按固定标识打开。主进程在打开条件官网前重新核验活动线路与密钥，并在宿主连接或线路变化时清除侧栏旧状态。定制构建通过构建选项启用入口，用户预览确认后，由 `OperationCoordinator` 将固定 Windows 构建的资源与启动器变更纳入版本绑定备份和 WAL。纯客户端运行以同版本原版进程树为基线验收。[一次配置设计](design/client-portal.md#codex-原侧栏的一次配置)

Antigravity App 通过原生 Plugins 加载定制构建配置的 HTTPS MCP Apps 面板，由服务商承担账户授权、只读查询和隐私控制。Windows 已通过 CCA 退出后的合成账户及累计进程复验，账户查询和重连期间进程增量为零。Windows Claude 标准版与 3P 均已通过公网合成会话面板验收，3P 另通过固定会话冷启动恢复。真实服务商、原生固定位置与同窗口线路切换继续独立验收。[Antigravity App 的服务商面板](design/client-portal.md#antigravity-app-的服务商面板) · [Claude 3P 公网及冷启动验收](acceptance/windows-claude-3p-https.json)

## 一次写操作如何跨越各层

1. **扫描与预览**：只读扫描返回各客户端的安装位置、版本与可用操作。启动扫描可发现未完成的事务日志，但不会自动修改磁盘；只有用户主动操作后才执行恢复或写入审计记录。卸载前必须生成包含目标路径、归属权和默认保留项的预览清单。
2. **校验与加锁**：用户确认后，`workbench` 校验目标路径是否在白名单内，按统一顺序获取目标目录及共享资源（如共用配置文件或用户 `PATH`）的跨进程独占锁，并在持锁后重新读取当前版本、事务日志与运行中的客户端进程。
3. **执行与恢复**：
   - 修改现有文件时，采用写前日志、单次操作前文件快照与逐文件原子替换，长期备份集仅用于用户主动发起的一键还原；
   - 创建或替换整个便携目录时，先在同磁盘临时目录完成复制与校验，确认无误后再原子发布到目标路径；
   - 调用系统安装程序时，先记录安装意图与目标版本；若意外丢失退出状态，重启后先查询系统实际安装结果，再决定是否重试。
4. **结果反馈与审计**：向界面清晰展示安装、汉化、配置与核验各自的结果。如果客户端更新成功但当前词库尚未兼容新版本，应保留可正常启动的新版本客户端，单独提示汉化跳过。审计日志记录操作目标、版本、文件前后 SHA-256 摘要和结果，并支持脱敏导出。

## 已知边界与演进项

| 模块 | 当前边界 | 后续验收目标 |
|---|---|---|
| [electron-state/src/platform_signature.rs](../crates/engines/electron-state/src/platform_signature.rs) | Codex、Claude 和 Antigravity 的 Windows 主程序共用 Authenticode 探针，按客户端分别校验发布者和产品。macOS 使用封印、应用标识、Team ID 和 Gatekeeper。验证器暂时不可用时推迟新写入，不据此建立本机基线。 | 见[并发验签复核](acceptance/signature-verification-2026-12-29.md)与[实机交接](acceptance/macos-handoff-2026-12-18.md)。Linux 没有等价的官方桌面签名验证器。 |
| [engines/verifier](../crates/engines/verifier) | L0 执行模型列表与响应结构核验。L1–L3 复用地址校验和 DNS 固定，生成请求禁用重定向与自动重试。 | 套件 D 覆盖三协议传输、计量、长上下文、统计结论、预算与取消边界。 |
| [engines/installer](../crates/engines/installer) | 核心安装、下载、两代目录切换、命令行工具与 L1–L4 卸载引擎及套件 E 已落地；系统级安装程序驱动与用户 `PATH` 存储采用可替换接口，当前测试使用隔离实现。 | 在后续阶段对接 Windows / macOS 真实系统安装程序、注册表/壳层 `PATH` 及快捷方式创建。 |
| `engines/connections` | 已接入工作台、Tauri IPC、Tab 3、构建期端点策略及受限深链导入。 | 构建期品牌与可选静态入口已接入；余额与密钥核验已接入，宿主原生位置验收见 [M3A 路线图](roadmap.md)。 |

Mac 的安装、写入及回退边界见 [M4 实机交接](acceptance/macos-handoff-2026-12-18.md)。DMG/PKG 交给系统后，完整扫描才在产品锁内核对唯一的已安装应用与目标版本。确认版本不会授予官方签名状态。升级和汉化分别执行本地检查。新写入要求发布者已核验，Claude 还要检查受限权限。arm64 和 x64 统一使用暂存签名与最终校验，精确还原仍使用原版备份。深度清理单独选择实际应用包，使用系统废纸篓并保留钥匙串。

## 开源与发行边界

公开仓库仅分发本工具的源码与词库，不附带任何第三方商业软件安装包，也不硬编码私有商业镜像域名。所有联网下载、模型核验与用户数据清理均需用户显式触发。如果下游组织需要打包带有自定义品牌、预置国内下载镜像或锁定接入地址的定制发行版，可通过外部构建参数注入，无需改动主仓库源码。目标桌面安装包体积控制在 10–15 MB，实际体积、文件校验清单与构建来源证明将在 M4 阶段统一测量并发布。
