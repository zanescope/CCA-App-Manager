# CCA-App-Manager

`CCA-App-Manager` 是一款面向非技术用户的开源桌面管理工具，用于统一管理 **Codex（Desktop / CLI）**、**Claude（Desktop / Code）** 和 **Antigravity（Desktop）**。

项目目标是让不熟悉命令行和复杂网络配置的用户，也能通过直观的图形界面完成软件安装、版本更新、界面汉化、接口配置、模型核验与安全卸载。项目基于 Tauri v2、Rust、React 19 与 TypeScript 开发，采用 `AGPL-3.0-only` 协议开源，全部代码与文件改动均可审计。

当前管理器、内置词库与导出的插件版本统一为 `0.1.0`。本地数据采用格式 1。请使用与当前构建匹配的配置和独立测试目录。没有旧管理器数据迁移入口。详见[构建与数据边界](docs/release-notes-v0.1.0.md)。

## 当前能力与进度

| 功能模块 | 当前状态 |
|---|---|
| 环境检测、备份与崩溃恢复 | 已实现本机安装检测、跨进程文件锁、多文件事务与崩溃恢复、版本化备份，以及本地操作审计日志。 |
| 三端版本兼容与自动恢复 | 管理器检测到客户端升级后，按安装位置恢复先前启用的汉化和配置插件。支持独立关闭自动恢复或同步。发行方可[签发兼容规则、词库与安装目录](docs/design/compatibility-feed.md)。 |
| Codex Desktop 汉化 | 已支持从微软商店版或现有目录创建可写便携副本，并完成一键汉化、安全校验与无损还原。 |
| Claude / Antigravity 汉化 | M2.2–M2.4 自动化验收已签收。Claude 支持主副 ASAR 联合汉化，Antigravity 支持纯 ASAR 汉化并保护用户消息。套件 A 已验证两端重复汉化与逐字节还原。 |
| 软件安装、更新与分级卸载 | 已实现 `crates/engines/installer` 引擎、Tab 2 界面与桌面端 IPC，支持开放软件清单与摘要信任分离、多源断点续传下载、本地离线压缩包导入、两代便携目录安全切换与中断恢复、独立命令行工具安装与共享 `PATH` 引用计数、系统安装程序意图核对，以及 L1–L4 分级预览与安全卸载（默认保留用户个人配置与聊天记录）。 |
| Claude Desktop 运行组件 | 安装或更新后按客户端内嵌清单自动准备 Claude Code。受限网络可在「更多安装操作」里导出或导入[签名离线包](docs/design/claude-code-runtime.md)。 |
| 接口配置与模型核验 | Tab 3 分别管理 Codex、Claude Code、Claude Desktop 和 Antigravity 的官方与第三方线路。Antigravity 支持 OpenAI 兼容和 Gemini 协议。允许自定义地址的构建还可手动配置本机回环 HTTP。通过 `cca://` 导入时在桌面预览和输入密钥，确认后才应用。Tab 4 提供[模型核验](docs/design/verification.md)，深度核验前需确认预算。 |
| 管理器自更新 | 按当前构建渠道、系统和架构检查更新。用户确认下载后校验安装包摘要，启动前再次核对。无法自动交接时可打开已核对的发行页。 |

管理器默认关闭客户端快捷入口。定制构建可启用并导出这些入口。M3A 核心链路已完成收口签收（覆盖 Windows Codex 固定版原侧栏一次配置与线路切换、Claude 远程连接器与 `.mcpb`、Antigravity IDE 状态栏与 App Plugins 账户面板及 Linux WSLg 打包与凭据库），受限宿主未开放接口与跨平台真机边界见[M3A 边界收口说明](docs/roadmap.md#m3a-边界收口说明)。[客户端入口设计与验收](docs/design/client-portal.md#codex-原侧栏的一次配置)

详细架构、模块职责与边界说明见[架构设计](docs/ARCHITECTURE.md)，分阶段计划与验收条件见[路线图与验收标准](docs/roadmap.md)。

## 选择要安装的客户端版本

在「开始使用」切换到 Claude、Codex 或 Antigravity，点击第 1 步的「版本选择」。侧栏布局可从「更多客户端操作」里的「版本选择」或「重新安装」打开同一弹窗，也可以点击「安装与更新」里安装包卡片上的版本号。

默认跟随最新可用版本。选中本机版本并点击「设为目标版本」后，首页和侧栏的一键安装、更新会使用该目标。管理器按客户端和安装类型保存目标版本，重启后自动恢复。点击「恢复最新」只清除当前副本的指定版本。浏览、仅下载或关闭弹窗都不会更改目标。

启动时管理器用本地缓存核对目标。若显示「待核对」，请打开「版本选择」刷新清单。指定版本下架、安装包摘要变化或安装方式失效时，管理器会提示重新选择，不会自动改装最新版。

按应用版本选择目标。包版本用于核对安装包和系统登记，商店来源与由它创建的便携副本分别管理。普通更新只推荐更高版本。在支持的安装轨道，用户可明确选择同版重装或回退至最近四个较早的稳定版本（`N-1..N-4`）。管理器先检查来源、版本、可用备份和配置快照。条件不满足时可仅下载，具体限制见[安装生命周期](docs/design/lifecycle.md)。

Windows 上的 Codex 默认使用官方离线 MSIX。Claude 官网版使用官方安装程序，商店版由 Microsoft Store 管理，便携副本可以从本机商店版创建或更新。Antigravity 仅开放当前来源支持的安装方式。选择安装方式不会更改当前启动和汉化的对象。

Windows 上安装了多个版本时，用左下角切换当前副本。打开应用、汉化、检查更新、一键更新和应用内插件都跟随选择。切换后需要重新预览尚未应用的配置。Claude 官网版与便携版共享用户配置，商店版使用独立目录。Codex 和 Antigravity 的用户配置由各自的多个版本共享。用户级插件也由同一客户端的各版本共享。若同时检测到多份 Antigravity，管理器仍可检查更新和下载，安装时请手动核对目标目录。

## 下载不稳定时怎么选线路

首页的「切换线路」和「版本选择」弹窗使用同一个下载线路设置，三个客户端共用。下载卡片会显示百分比、已下载大小和总大小。点击「暂停下载」会保留文件，点击「继续下载」会从已经保存的位置请求剩余部分。「保留进度并停止」会释放当前任务。重启管理器后，右下角自动显示上次保存的任务和实际进度。点击「继续下载」即可续传，无需重新选择版本。目标副本变化时请先确认，也可选择「仅下载」。「取消并清除」会删除未完成的文件。

右下角可收起或展开下载任务。自动选择线路会参考最近 24 小时的速度、成功率、失败和续传记录。版本列表按下载源缓存 6 小时，首页显示上次检查时间。过期后先显示已有结果，空闲时后台刷新。要立即获取最新清单，可点击「检查更新」或「刷新版本」。

自动模式下，网络中断或超时会先原路重试。已有进度时，管理器会逐条尝试同一安装包的备用线路，优先续传。手动指定线路或节点后，尝试其他线路前会征求同意。仅当所有可用线路都无法提供正确的续传数据时，才会询问是否「从头重新下载」。如果有线路暂时无法连接，可稍后继续。更换线路不会改变接口配置、已选版本或安装目录。下载完成后仍须校验文件大小和 SHA-256。

## 客户端更新后怎么办

打开管理器，在「高级工具 → 版本兼容性」查看三个客户端的状态并设置恢复与同步。侧栏布局的入口在「应用管理 → 版本兼容性」。首次启用前请先让管理器扫描已汉化或已安装插件的客户端。管理器在完整扫描后检查，也会在回到前台和窗口可见期间定期复查。退出管理器后会在下次打开时继续。

- 「插件自动更新」在启用配置插件的 Windows 构建中按客户端独立设置，默认开启并保留此前的选择。保存配置时安装缺少的插件，应用配置时检查并按需安装或更新。关闭后仍可手动更新。
- 客户端升级后的「自动恢复」单独设置，默认开启。管理器只恢复有本地记录的功能，不会关闭正在运行的客户端。退出客户端后可重新扫描。移除插件会取消它的自动恢复，完整还原会清除该安装的两项选择。
- 商店原目录保持只读。配置插件还需要操作系统、安装类型和发行版支持。无法确认官方来源、版本、入口结构或备份状态时，管理器会提示需要检查的项目。
- 未配置签名源的构建可离线使用。已配置的发行版可自动同步，也可手动刷新。需要新解析算法或插件程序时，请按提示升级管理器。

## 仓库目录结构

- **桌面前端**的 [src/app](src/app) 负责导航与会话状态。[src/features](src/features) 包含汉化（`localization`）、安装（`lifecycle`）、连接（`connections`）、核验（`verification`）、审计（`audit`）、高级工具（`advanced`）和管理器更新（`updates`），通过 [src/shared/ipc](src/shared/ipc) 调用后端。
- **桌面外壳**由 [src-tauri](src-tauri) 注册 Tauri 命令，校验调用窗口并衔接系统能力，业务编排交给工作台。
- **应用编排层**：[crates/workbench](crates/workbench) 负责安装扫描、路径白名单检查、进程状态检查、流程编排与审计记录，不依赖桌面框架即可独立测试。
- **八个基础库**位于 `crates/foundation`
  - [fs-guard](crates/foundation/fs-guard) 检查路径、重解析点和文件身份。[binary-inspect](crates/foundation/binary-inspect) 检查二进制格式并统一比较客户端版本。
  - [tx-engine](crates/foundation/tx-engine)：跨进程路径锁、Windows 文件锁重试、原子替换、通用事务日志与审计数据结构；
  - [asar-core](crates/foundation/asar-core)：Electron ASAR 解析与重包、分块 SHA-256 完整性计算、可执行文件摘要同步与测试辅助工具；
  - [endpoint-policy](crates/foundation/endpoint-policy) 统一处理 API 版本路径、门户主机与公网地址判断，[http-transport](crates/foundation/http-transport) 负责请求时的地址校验和连接复用；
  - [privacy-redact](crates/foundation/privacy-redact)：文本和 URL 脱敏、凭据遮蔽与内存清零；
  - [i18n-pack](crates/foundation/i18n-pack) 管理[三地区词条主库](crates/foundation/i18n-pack/catalog)、离线词库和热更新校验。修改译文后运行 `npm run i18n:build`，详见[编译与验证说明](docs/design/localization.md#词条主库与编译)。
- **四个引擎**位于 `crates/engines`
  - [connections](crates/engines/connections) 管理线路、凭据、历史同步与恢复。
  - [electron-state](crates/engines/electron-state)：Electron 应用的七种状态基线识别、版本化备份集与受保护的补丁/还原事务；
  - [installer](crates/engines/installer)：开放软件清单与摘要校验、多源断点续传下载器、防越界 ZIP 解压、两代目录切换发布、命令行工具与共享 `PATH` 引用计数、系统安装程序意图核对与 L1–L4 分级安全卸载；
  - [verifier](crates/engines/verifier)：完全只读的模型与接口核验引擎，与本地配置写入模块物理隔离。
- **六个适配与宿主模块**位于 `crates/adapters`。[adapter-shared](crates/adapters/shared) 提供共享检测与门户规则。[codex](crates/adapters/codex)、[claude](crates/adapters/claude) 和 [antigravity](crates/adapters/antigravity) 各自识别安装并生成内容变换计划。Windows 便携启动器与原生模块分别见 [codex-launcher](crates/adapters/codex-launcher) 和 [codex-sidebar-native](crates/adapters/codex-sidebar-native)。
- **自建双轨镜像套件（`mirror-kit`）**：[mirror-kit/README.md](mirror-kit/README.md) 提供零外部依赖的官方上游定时同步脚本、`catalog.json` / `SHA256SUMS.txt` 生成器、兼容 R2 / OSS / COS 的 AWS SigV4 上传器以及 Cloudflare Worker 地域分流路由模板（\$0 起步、平滑扩容，不绑定任何第三方在线镜像域名）。

## 本地构建与测试

构建环境需要 Node.js（CI 使用 24）与稳定版 Rust。Windows 需要 Visual Studio C++ Build Tools、x64 与 ARM64 链接工具及 WebView2。运行 `rustup target add x86_64-pc-windows-msvc aarch64-pc-windows-msvc` 准备双架构载荷。macOS 需要 Xcode Command Line Tools。

```bash
npm ci
npm run build
npm run test:privacy
cargo test --workspace --locked
cargo check --workspace --all-targets --locked
npm run tauri:dev
```

在 Linux 上构建 DEB 和 RPM 时，使用项目的 npm 入口。打包进程会使用标准的 `022` 文件权限掩码，安装后普通用户可以启动程序和读取桌面入口。使用专用的发布构建目录可以避免复用其他掩码创建的二进制。CI 会检查包内权限。

```bash
CARGO_TARGET_DIR="$PWD/target/linux-release" npm run tauri:build -- --bundles deb,rpm -- --locked
```

## 开源合规与安全反馈

本项目为独立开源工具，与 OpenAI、Anthropic、Google 均无任何官方从属或合作关系。公开仓库不存储、也不分发任何第三方商业安装包或客户端专有文件。

[开源许可证](LICENSE) · [商标与品牌声明](TRADEMARK.md) · [第三方开源致谢](THIRD_PARTY_NOTICES.md) · [安全说明与漏洞反馈](SECURITY.md) · [0.1.0 构建说明](docs/release-notes-v0.1.0.md)
