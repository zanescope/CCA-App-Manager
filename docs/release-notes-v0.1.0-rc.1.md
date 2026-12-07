# CCA-App-Manager `v0.1.0-rc.1` 发行说明（预发布候选版）

[架构设计](ARCHITECTURE.md) · [路线图与验收标准](roadmap.md) · [安全说明与漏洞反馈](../SECURITY.md) · [第三方开源声明](../THIRD_PARTY_NOTICES.md)

## 1. 版本定位

`v0.1.0-rc.1` 是 `CCA-App-Manager` 面向 **Codex（Desktop / CLI）**、**Claude（Desktop / Code）** 与 **Antigravity（Desktop）** 的首个公开发行候选版本（AGPL-3.0-only）。

- **社区开源版（默认）**：完全零植入快捷入口、零后台常驻、零启动期静默联网；包含三端环境探测、跨进程安全锁与崩溃恢复、版本化备份与字节级还原、三端汉化、全生命周期安装/升级/分级卸载、双槽位服务商配置、四层只读模型核验，以及离线词库 SHA-256 手动热更新。
- **构建期定制/锁定发行版（可选）**：在构建期显式传入发行版配置启用，不改变社区版零植入基线；支持按平台门控的客户端快捷入口（Codex 免 Node 原生 stdio MCP 侧栏、Windows Claude `18.35363+` 进程内托盘/菜单/同窗口 1P↔3P 切换、Windows Antigravity `2.38+` 纯 ASAR 固定底栏与原生 `AGY_LLM_GATEWAY_*` 窗口内切线）。

## 2. 核心能力摘要

1. **安全事务底座与崩溃恢复（M1 / M2.5）**：跨进程路径独占锁、WAL 事务日志与归档防重、七态安装基线识别、版本化备份集、脱敏审计日志与进程退出门控。
2. **三端精准汉化与无损还原（M2.1–M2.4）**：
   - **Codex Desktop**：Windows 微软商店版受管便携副本克隆、AST 级 `enable_i18n` 门控、JS 词法菜单替换、`Codex.exe` 内嵌哈希同步与 `toml_edit` 语言字段双向冲突保护。
   - **Claude Desktop**：Windows Developer MSIX 硬件钉扎溯源 + 便携克隆、双 ASAR（`app.asar` + `ion-dist.asar`）结构陷阱免疫汉化与 PE 完整性同步。
   - **Antigravity Desktop**：纯 ASAR 注入（`Antigravity.exe` 零字节改动）、Shadow DOM 穿透与关闭式用户消息插槽 fail-closed 保护。
3. **全生命周期安装与分级卸载（M2.2-L / M2.2-H）**：开放清单与摘要信任分离、多源断点续传与重定向拦截、两代便携目录原子发布、独立 CLI 共享 `PATH` 引用计数，以及默认保全 L4 用户配置与聊天记录的分级卸载预览。
4. **双槽位配置与四层只读模型核验（M3A / M3B）**：Official / Provider 无损互切、系统钥匙串凭据存储、Claude Code 原生 `statusLine`、四层模型核验（L0 模型列表、L1 协议与缓存计量、L2 长上下文定位、L3 独立基线统计，深度核验前显式预算确认）。
5. **词库远程 SHA-256 热更新（M4）**：仅在用户手动触发时通过公网 HTTPS 拉取（禁止 3xx 重定向），强制校验 64 位清单 SHA-256 钉扎、逐包哈希与 `lint_pack` 质检后跨进程锁原子发布，并支持一键恢复内置离线词库（配套发布脚本见 [generate-i18n-pack-manifest.mjs](../scripts/generate-i18n-pack-manifest.mjs)）。
6. **桌面端双布局与双主题工作台（UI 重构）**：零额外运行期依赖且严格遵循 Tauri 离线 CSP；默认提供 **侧栏布局（5 页清晰导航：汉化与备份 / 安装与卸载 / 接口配置 / 模型核验 / 日志与词库）**，支持左下角一键切换 **顶栏布局（按客户端快速切换）**、**深色石墨 / 明亮浅色双主题** 以及直达 GitHub 开源仓库，配套零位移固定宽度隐私与扫描按钮、统一 MSIX 便携副本提示、可折叠路径/ASAR 抽屉与右下角自动淡出 Toast 通知。

## 3. Windows x64 本机生产构建实证

在 `2026-12-07` 于 Windows x64 本地执行与 [.github/workflows/release.yml](../.github/workflows/release.yml) 完全一致的社区版构建命令：

```powershell
npm run tauri:build -- --target x86_64-pc-windows-msvc --bundles nsis,msi --ci -- --locked --offline
```

- **实测产物与校验摘要（本地候选构建）**：

| 文件名 | 大小 | SHA-256 |
|---|---|---|
| `CCA-App-Manager_0.1.0_x64-setup.exe` | 5,341,824 字节（5.09 MiB） | `03df6851dab11e627d25af4fd1dd33ebc47ed9802dc592814ee45d79d7221f91` |
| `CCA-App-Manager_0.1.0_x64_en-US.msi` | 7,471,104 字节（7.12 MiB） | `1c8dc6f3a257cdbd07c56b61dd3a92838913e504cc16030300c583dac8e4bfef` |
| `cca-app-manager.exe`（Release 主程序） | 19,572,736 字节（18.67 MiB） | `2b0c271739b4ff63af585a396346df7dbf3e9a2bae89e3e98a902e88d867bfc6` |

- **Release 主程序零 GUI 冒烟**：
  - `--cca-claude-statusline`：退出码 0，输出 `CCA: Official | Claude Opus 4INJECT | Key: Unverified | Bal: ****`（含 CSI 转义注入清洗、零密钥泄漏、零 GUI 弹窗）。
  - `--cca-codex-mcp-stdio`（社区版零植入硬门禁）：退出码 2，stderr 返回 `Codex native MCP helper is unavailable in community builds.`，零 GUI 弹窗；构建期锁定版 `cli_helpers` 集成测试单独验证免 Node 原生 stdio MCP 往返通过。
- **产物路径一致性**：实证工作区打包输出目录为 `target/x86_64-pc-windows-msvc/release/bundle/{nsis,msi}`，与 `release.yml` 收集路径完全一致。

## 4. 正式发布前验证与用户核验指南

### 正式打标签前（GA 阻断检查项）

- [x] Windows x64 社区版 / 锁定版双构建编译、严格 Clippy、前端构建与 Vitest / Node / Rust 自动化套件全绿
- [x] Windows x64 隔离真机验证（Antigravity `2.38.0` 固定底栏与窗口内切线、Claude Desktop `18.35363.2.0` Developer MSIX 溯源 / 托盘菜单 / 同窗口 3P→1P 重启及字节级还原）
- [x] Windows x64 生产安装包（NSIS + MSI）实机试构建与 Release 二进制零 GUI 冒烟通过
- [ ] macOS 物理真机验收（`codesign` / `spctl` 签名写入、Electron 37+ 摘要槽位、三端发现 / Services / 协议与还原）
- [ ] 原生 Linux 桌面实机验收（脱离 WSLg 的桌面协议激活与已登录态 Antigravity App 插件整链）
- [x] 经授权推送 `v0.1.0-rc.1` 标签，触发 GitHub Actions 四目标发布与 SLSA 构建来源证明

### 最终用户校验步骤（正式 GitHub Release 发布后）

> [!NOTE]
> `v0.1.0-rc.1` 预发布候选包尚未配置商业 Apple Developer 公证（Notarization）或 Windows EV 代码签名。在 macOS 上首次打开未公证 `.dmg` 应用时，Gatekeeper 可能会提示无法验证开发者；请先核对下方 `SHA256SUMS.txt` 与 GitHub SLSA 构建来源证明后，再在「系统设置 → 隐私与安全性」中选择允许打开。

```bash
# 1. 核对下载包 SHA-256
sha256sum -c SHA256SUMS.txt

# 2. 核对 GitHub SLSA 构建来源证明
gh attestation verify CCA-App-Manager_0.1.0_x64-setup.exe --owner zanescope
```
