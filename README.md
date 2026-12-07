# CCA-App-Manager

`CCA-App-Manager` 是一款面向非技术用户的开源桌面管理工具，用于统一管理 **Codex（Desktop / CLI）**、**Claude（Desktop / Code）** 和 **Antigravity（Desktop）**。

项目目标是让不熟悉命令行和复杂网络配置的用户，也能通过直观的图形界面完成软件安装、版本更新、界面汉化、接口配置、模型核验与安全卸载。项目基于 Tauri v2、Rust、React 19 与 TypeScript 开发，采用 `AGPL-3.0-only` 协议开源，全部代码与文件改动均可审计。

## 当前能力与进度

| 功能模块 | 当前状态 |
|---|---|
| 环境检测、备份与崩溃恢复 | 已实现本机安装检测、跨进程文件锁、多文件事务与崩溃恢复、版本化备份，以及本地操作审计日志。 |
| Codex Desktop 汉化 | 已支持从微软商店版或现有目录创建可写便携副本，并完成一键汉化、安全校验与无损还原。 |
| Claude / Antigravity 汉化 | M2.2–M2.4 自动化验收已签收。Claude 支持主副 ASAR 联合汉化，Antigravity 支持纯 ASAR 汉化并保护用户消息。套件 A 已验证两端重复汉化与逐字节还原。 |
| 软件安装、更新与分级卸载 | 已实现 `crates/engines/installer` 引擎、Tab 2 界面与桌面端 IPC，支持开放软件清单与摘要信任分离、多源断点续传下载、本地离线压缩包导入、两代便携目录安全切换与中断恢复、独立命令行工具安装与共享 `PATH` 引用计数、系统安装程序意图核对，以及 L1–L4 分级预览与安全卸载（默认保留用户个人配置与聊天记录）。 |
| 接口配置与模型核验 | 在桌面 Tab 3 可预览、确认和恢复 Codex、Claude Code、Claude Desktop 的官方订阅与第三方 API 切换。安装桌面版后，可用 `cca://` 深链将线路送到 Tab 3 预览，密钥在桌面输入，切换由用户确认。系统钥匙串保管槽位凭据，锁定发行版只允许指定服务商主机，保留切回官方的入口。Tab 4 提供模型列表、协议与缓存计量、长上下文以及独立基线核验。深度核验须先确认请求预算。[模型核验设计](docs/design/verification.md) |

定制发行版可导出客户端入口（社区版默认关闭快捷入口）。M3A 核心链路已完成收口签收（覆盖 Windows Codex 固定版原侧栏一次配置与线路切换、Claude 远程连接器与 `.mcpb`、Antigravity IDE 状态栏与 App Plugins 账户面板及 Linux WSLg 打包与凭据库），受限宿主未开放接口与跨平台真机边界见[M3A 边界收口说明](docs/roadmap.md#m3a-边界收口说明)。[客户端入口设计与验收](docs/design/client-portal.md#codex-原侧栏的一次配置)

详细架构、模块职责与边界说明见[架构设计](docs/ARCHITECTURE.md)，分阶段计划与验收条件见[路线图与验收标准](docs/roadmap.md)。

## 仓库目录结构

- **桌面前端**：[src/app](src/app) 负责整体布局、导航与会话状态；[src/features](src/features) 按汉化、安装管理、接口配置、模型核验与审计日志拆分功能页面，并通过 [src/shared/ipc](src/shared/ipc) 调用后端命令。
- **桌面外壳**：[src-tauri](src-tauri) 是 Tauri v2 桌面入口，只依赖 `workbench`，负责注册并转发前端命令。
- **应用编排层**：[crates/workbench](crates/workbench) 负责安装扫描、路径白名单检查、进程状态检查、流程编排与审计记录，不依赖桌面框架即可独立测试。
- **通用基础设施（`crates/foundation`）**：
  - [tx-engine](crates/foundation/tx-engine)：跨进程路径锁、Windows 文件锁重试、原子替换、通用事务日志与审计数据结构；
  - [asar-core](crates/foundation/asar-core)：Electron ASAR 解析与重包、分块 SHA-256 完整性计算、可执行文件摘要同步与测试辅助工具；
  - [privacy-redact](crates/foundation/privacy-redact)：文本和 URL 脱敏、凭据遮蔽与内存清零；
  - [i18n-pack](crates/foundation/i18n-pack)：内置离线词库、外部词库清单校验与质量检查规则。
- **核心能力引擎（`crates/engines`）**：
  - [electron-state](crates/engines/electron-state)：Electron 应用的七种状态基线识别、版本化备份集与受保护的补丁/还原事务；
  - [installer](crates/engines/installer)：开放软件清单与摘要校验、多源断点续传下载器、防越界 ZIP 解压、两代目录切换发布、命令行工具与共享 `PATH` 引用计数、系统安装程序意图核对与 L1–L4 分级安全卸载；
  - [verifier](crates/engines/verifier)：完全只读的模型与接口核验引擎，与本地配置写入模块物理隔离。
- **客户端适配器（`crates/adapters`）**：[codex](crates/adapters/codex)、[claude](crates/adapters/claude)、[antigravity](crates/adapters/antigravity) 分别负责各自客户端的安装探测、目录结构校验与内容变换规则，不直接执行持锁写盘操作。
- **自建双轨镜像套件（`mirror-kit`）**：[mirror-kit/README.md](mirror-kit/README.md) 提供零外部依赖的官方上游定时同步脚本、`catalog.json` / `SHA256SUMS.txt` 生成器、兼容 R2 / OSS / COS 的 AWS SigV4 上传器以及 Cloudflare Worker 地域分流路由模板（\$0 起步、平滑扩容，不绑定任何第三方在线镜像域名）。

## 本地构建与测试

构建环境需要 Node.js（CI 使用 24）与稳定版 Rust。Windows 平台需要安装 Visual Studio C++ Build Tools 和 WebView2，macOS 平台需要安装 Xcode Command Line Tools。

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

本项目为独立开源社区工具，与 OpenAI、Anthropic、Google 均无任何官方从属或合作关系。公开仓库不存储、也不分发任何第三方商业安装包或客户端专有文件。

[开源许可证](LICENSE) · [商标与品牌声明](TRADEMARK.md) · [第三方开源致谢](THIRD_PARTY_NOTICES.md) · [安全说明与漏洞反馈](SECURITY.md) · [v0.1.0-rc.1 发行说明](docs/release-notes-v0.1.0-rc.1.md)
