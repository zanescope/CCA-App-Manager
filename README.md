# CCA-App-Manager

`CCA-App-Manager` 是一款面向非技术用户的开源桌面管理工具，用于统一管理 **Codex（Desktop / CLI）**、**Claude（Desktop / Code）** 和 **Antigravity（Desktop）**。

当前验收版本为 `0.1.0`。管理器自有数据只支持格式 1，不提供旧数据迁移。请先阅读[构建与数据边界](docs/release-notes-v0.1.0.md)。

项目目标是让不熟悉命令行和复杂网络配置的用户，也能通过直观的图形界面完成软件安装、版本更新、界面汉化、接口配置、模型核验与安全卸载。项目基于 Tauri v2、Rust、React 19 与 TypeScript 开发，采用 `AGPL-3.0-only` 协议开源，所有代码与本地文件改动均可审计。

## 核心功能

| 功能模块 | 能力说明 |
|---|---|
| 环境检测、备份与崩溃恢复 | 自动识别本机各客户端副本，提供跨进程文件锁、多文件写前日志（WAL）事务与崩溃恢复、版本绑定备份集，以及支持脱敏导出的本地审计日志。 |
| 三端版本兼容与自动恢复 | 检测到客户端升级后，按物理安装目录自动恢复此前启用的汉化与配置插件（两项可独立开关）。发行方可通过离线签名[发布兼容规则、词库与安装目录](docs/design/compatibility-feed.md)。 |
| Codex Desktop 汉化 | 支持从 Windows 微软商店版或本地压缩包创建可写便携副本，提供一键简/繁汉化、完整性校验与逐字节无损还原；macOS 自带原生中文词表的版本支持零改包直接启用。 |
| Claude / Antigravity 汉化 | Claude 支持主副双归档（`app.asar` + `ion-dist.asar`）联合汉化与订阅页对齐；Antigravity 支持纯 ASAR 运行时注入并严格隔离代码区、终端与聊天消息正文。两端均支持重复应用与逐字节还原。 |
| 软件安装、更新与分级卸载 | 支持开放软件清单与摘要信任分离、多源断点续传下载、离线压缩包导入、两代便携目录原子切换、受控同版重装与历史版本回退（`N-1..N-4`）、独立 CLI 安装与共享 `PATH` 引用计数，以及 L1–L4 分级安全卸载（默认保留个人配置与聊天记录）。 |
| Claude Desktop 运行组件 | 安装或更新 Claude Desktop 后，按客户端内嵌签名清单自动准备配套的 Claude Code 组件；受限网络环境下可在「更多安装操作」中导出或导入[签名离线包](docs/design/claude-code-runtime.md)。 |
| 接口配置与客户端快捷入口 | 「配置接口」（Tab 3）统一管理 Codex、Claude Code、Claude Desktop 与 Antigravity（支持 OpenAI 兼容与 Gemini/GenAI 双协议）的官方与第三方线路；开启自定义端点的构建支持手动配置本机回环 HTTP（`localhost` / `127.0.0.1` / `[::1]`），并支持 `cca://` 与 `ccswitch://` 深链预览导入。定制发行版可按需启用 Windows 进程内配置插件及跨平台宿主快捷入口，详见[接口配置](docs/design/connections.md)与[客户端快捷入口](docs/design/client-portal.md)。 |
| 模型核验与管理器自更新 | 「模型核验」（Tab 4）提供只读 L0–L3 [模型与接口核验](docs/design/verification.md)，深度核验运行前须确认请求预算。管理器支持按当前构建渠道、操作系统与架构检查更新，校验安装包大小与 SHA-256 后在无在途写操作时受控拉起安装程序。 |

详细的分层架构、模块职责与安全边界见[架构设计](docs/ARCHITECTURE.md)，自动化回归套件与跨平台交付门禁见[验证体系与跨平台交付标准](docs/TESTING.md)。

## 选择要安装的客户端版本

- **打开版本选择器**：在默认布局「开始使用」中切换到 Claude、Codex 或 Antigravity，点击第 1 步的「版本选择」；侧栏布局可从「更多客户端操作 → 版本选择 / 重新安装」打开同一弹窗，也可直接点击「安装与更新」安装包卡片上的版本号。
- **锁定或恢复目标版本**：默认跟随最新可用稳定版。选中某一版本并点击「设为目标版本」后，首页与侧栏的一键安装/更新都会按客户端和安装方式持久化绑定该目标（重启后自动恢复）；点击「恢复最新」仅清除当前副本锁定的目标版本，单纯浏览列表、点击「仅下载」或关闭弹窗均不会改动目标。启动时若目标状态显示「待核对」，打开弹窗刷新清单即可；当锁定版本下架、摘要变更或安装方式失效时，管理器会明确提示重选，绝不会静默改装最新版。
- **更新、同版重装与受控回退（`N-1..N-4`）**：目标选择以应用内部版本号为准（MSIX 包版本号仅用于核对安装包与系统登记，商店原件与便携克隆副本分开管理）。常规更新仅推荐更高版本；在受支持的安装轨道上，用户可显式选择**同版重装**或**回退至最近 4 个历史稳定版（`N-1..N-4`）**。执行前管理器会先校验包来源、版本号、可用备份与加密配置快照，不满足自动替换条件时仍可单独下载安装包，详见[安装生命周期](docs/design/lifecycle.md)。
- **三端安装轨道说明**：Windows 下 Codex 默认采用官方离线 MSIX；Claude 官网版调用官方安装程序、商店版由 Microsoft Store 管理、便携副本可从本机商店版克隆或同步更新；Antigravity 仅开放当前来源支持的安装方式。切换下载/安装方式选项不会改变当前「启动」和「汉化」所绑定的已安装副本。
- **多副本切换与共享数据边界**：当本机并存多个副本时，可通过左下角切换当前操作副本——启动应用、汉化、检查更新、一键更新与进程内插件均严格跟随当前选中副本（切换副本后，尚未提交的连接预览需重新生成）。数据目录方面，Claude 官网版与便携版共用用户配置、商店版使用独立虚拟化容器；Codex 与 Antigravity 的多个版本各自共用同一套用户配置目录与用户级插件。若同时存在多份 Antigravity 且原生安装程序无法指定物理安装目录，管理器仅提供检查更新与下载，由用户手动核对安装位置。

## 下载不稳定时怎么选线路

- **断点续传与跨重启恢复**：首页「切换线路」与「版本选择」弹窗共用同一套三端全局下载线路设置。下载卡片实时展示进度百分比与字节数：「暂停下载」保留已下载分片，「继续下载」从磁盘已存偏移处发起 `Range` 续传；「保留进度并停止」释放当前任务，重启管理器后右下角会自动恢复上次未完成的任务，直接点击「继续下载」即可续传（若目标安装副本已变化会先提示确认，也可改为「仅下载」）；「取消并清除」则会删除对应的未完成临时文件。
- **清单缓存与智能选线**：右下角下载面板支持随时收起或展开。版本清单按下载源缓存 **6 小时**（首页显示上次成功检查时间，过期后先展示缓存并在空闲时后台刷新，点击「检查更新」或「刷新版本」可立即拉取）。「自动选择线路」会综合最近 **24 小时**内各站点的传输速度、成功率、近期失败与可续传记录动态排序。
- **失败回退与重下保护**：自动模式下遇到断连或超时会先原路重试，已有下载进度时优先轮询支持续传的同包备用镜像；若用户手动指定了固定线路或镜像节点，切换备用线路前会先征求同意。仅当所有可用线路均无法提供合法续传响应时，才会询问是否「从头重新下载」。切换下载线路不会影响接口配置、目标版本或安装目录，且所有下载文件落盘后均须通过文件大小与 SHA-256 双重校验。

## 客户端更新后怎么办

在默认布局「高级工具 → 版本兼容性」（侧栏布局为「应用管理 → 版本兼容性」）中，可统一查看三端兼容状态并管理恢复与远端同步开关。首次使用前请先完成一次完整扫描；此后管理器会在每次完整扫描、窗口回到前台以及窗口可见期间定期复查（退出管理器后无后台驻留进程，下次打开时自动续查）。

- **插件自动更新**（适用于启用配置插件的 Windows 构建）：按客户端独立开关，默认开启并记忆历史选择。开启后，保存网关配置时会自动补装缺失插件，应用网关配置成功后会检查并按需更新过期插件；关闭后仍可手动安装或更新。主动卸载某客户端插件会同步关闭其自动更新。
- **升级后自动恢复**：独立开关，默认开启。管理器仅恢复本地曾明确启用且通过当前版本兼容性检查的汉化与插件，**绝不主动强关正在运行的客户端**（若客户端正在运行，退出后点「重新扫描」即可触发恢复）。单独移除插件会取消插件恢复偏好，执行「完整还原」则会同时清空该副本的汉化与插件恢复偏好。
- **安全准入边界**：Windows 商店原目录始终保持只读；配置插件同时受操作系统、安装轨道与构建配置约束。当官方签名来源、内部版本、宿主入口结构或备份基线无法确认时，管理器会自动暂停写入并列出待核查项。
- **离线运行与兼容源同步**：未配置签名源的构建可完全离线运行；已配置签名源的发行版支持自动同步或手动刷新兼容规则与词库。若新版客户端需要新的 AST 解析算法或新版原生插件模块，管理器会按规则提示先升级管理器版本。

## 仓库目录结构

- **桌面前端（`src/`）**：[src/app](src/app) 负责顶层导航、双布局切换与跨页会话状态；[src/features](src/features) 按业务划分为汉化（`localization`）、安装生命周期（`lifecycle`）、接口连接（`connections`）、模型核验（`verification`）、操作审计（`audit`）、高级工具（`advanced`）与管理器自更新（`updates`）七个模块，统一经 [src/shared/ipc](src/shared/ipc) 调用后端命令。
- **桌面外壳（`src-tauri/`）**：[src-tauri](src-tauri) 负责注册 Tauri v2 命令、校验调用窗口权限并衔接操作系统原生能力（深链激活、钥匙串交互、安装器拉起与 macOS/Linux 生命周期守卫），核心业务全部委派给工作台层。
- **应用编排层（`crates/workbench`）**：[crates/workbench](crates/workbench) 负责本机安装扫描、路径白名单守卫、进程占用核验、跨引擎事务编排与审计账本存储，脱离桌面 GUI 环境即可独立运行全套集成测试。
- **基础底座层（`crates/foundation`，8 个无业务耦合通用库）**：
  - [fs-guard](crates/foundation/fs-guard)：路径链无跟随检查、Windows 重解析点标签甄别（放行 WOF/云同步过滤文件、拦截符号链接与目录联接）及句柄文件身份核对；
  - [binary-inspect](crates/foundation/binary-inspect)：PE / `ARM64EC`、Thin/Universal Mach-O、ELF 二进制架构检查、Electron Fuses 校验位扫描与统一客户端语义版本比较器；
  - [tx-engine](crates/foundation/tx-engine)：跨进程有序路径锁、Windows 文件占用退避重试、原子替换、通用写前日志（WAL）状态机与私有加密存储；
  - [asar-core](crates/foundation/asar-core)：Electron ASAR 解析、零拷贝内存叠层（`AsarOverlay`）、流式重打包、4 MiB 分块哈希及 PE / Mach-O / `Info.plist` 完整性摘要槽同步；
  - [endpoint-policy](crates/foundation/endpoint-policy)：API 版本路径规范化、本机回环 HTTP 字面量校验、同源判定与公网 IP 策略（纯解析无网络 I/O）；
  - [http-transport](crates/foundation/http-transport)：逐跳 DNS 地址安全核验、连接 IP 固定（防 DNS 重绑定）、双栈 Fake-IP 过滤与连接池复用；
  - [privacy-redact](crates/foundation/privacy-redact)：URL、本机路径、回显凭据与诊断文本脱敏，以及敏感密钥内存自动清零；
  - [i18n-pack](crates/foundation/i18n-pack)：管理[三地区词条主库](crates/foundation/i18n-pack/catalog)、内置离线词库、Oxc 跨模块保护分析与 ICU 消息质检（修改译文后需运行 `npm run i18n:build`，详见[词条主库与编译](docs/design/localization.md#词条主库与编译)）。
- **核心引擎层（`crates/engines`，4 个彼此独立的垂直能力引擎）**：
  - [electron-state](crates/engines/electron-state)：Electron 客户端七态基线识别、版本绑定备份集、三态归档提交事务与官方代码签名校验；
  - [installer](crates/engines/installer)：开放软件清单与摘要校验、多源断点续传下载、防越界解压、两代便携目录原子发布、CLI 与共享 `PATH` 引用计数、系统安装器交接及 L1–L4 分级安全卸载；
  - [connections](crates/engines/connections)：四端官方与第三方线路切换预览/确认、系统凭据库分片存储、受管字段无损回退及 Codex / Claude 会话历史同步；
  - [verifier](crates/engines/verifier)：严格只读的 L0–L3 模型与接口核验引擎，与一切本地配置写入模块物理隔离。
- **客户端适配与宿主层（`crates/adapters`，6 个模块）**：
  - [adapter-shared](crates/adapters/shared)：三端共享的系统架构检测、CLI 定位与进程内门户 JS/Rust 安全辅助内核；
  - [codex](crates/adapters/codex)、[claude](crates/adapters/claude)、[antigravity](crates/adapters/antigravity)：各客户端专属的安装探测、语义 AST 汉化规划与进程内门户补丁规则（纯规划层，不直接持锁写盘）；
  - [codex-launcher](crates/adapters/codex-launcher)、[codex-sidebar-native](crates/adapters/codex-sidebar-native)：Windows 双架构（`x64` + `ARM64`）便携隔离启动器与进程内原生门户 Node-API 模块。
- **自建双轨镜像套件（`mirror-kit/`）**：[mirror-kit/README.md](mirror-kit/README.md) 提供零外部依赖的官方上游定时探测同步脚本、五版本 `catalog.json` / `SHA256SUMS.txt` 生成器、兼容 R2 / OSS / COS 的 AWS SigV4 上传器及 Cloudflare Worker 地域分流模板（\$0 起步，不绑定任何第三方镜像域名）。

## 本地构建与测试

- **通用前置**：Node.js（CI 使用 v24）与稳定版 Rust 工具链。
- **Windows 前置**：Visual Studio C++ Build Tools（含 `x64` 与 `ARM64` MSVC 编译链接组件）及 WebView2 运行时；构建前执行 `rustup target add x86_64-pc-windows-msvc aarch64-pc-windows-msvc` 以准备双架构原生载荷。
- **macOS 前置**：Xcode Command Line Tools。

```bash
npm ci
npm run build
npm run test:privacy
cargo test --workspace --locked
cargo check --workspace --all-targets --locked
npm run tauri:dev
```

在 Linux 上打包 DEB、RPM 与 AppImage 时，请通过项目封装的 npm 脚本执行。打包入口会自动应用标准 `022` 权限掩码，确保安装后普通用户具备可执行权限并能正常读取桌面协议入口；建议配合独立 `CARGO_TARGET_DIR` 避免复用非标准掩码生成的旧构建产物（CI 会自动核验包内文件权限）：

```bash
CARGO_TARGET_DIR="$PWD/target/linux-release" npm run tauri:build -- --bundles deb,rpm,appimage -- --locked
```

## 开源合规与安全反馈

本项目为独立开源工具，与 OpenAI、Anthropic、Google 均无任何官方从属或合作关系。公开仓库不存储、也不分发任何第三方商业软件安装包或客户端专有文件。

[开源许可证](LICENSE) · [商标与品牌声明](TRADEMARK.md) · [第三方开源致谢](THIRD_PARTY_NOTICES.md) · [安全说明与漏洞反馈](SECURITY.md)
