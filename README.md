# CCA-App-Manager

> 面向 **Codex、Claude 与 Antigravity** 三大 AI 桌面应用的一体化中文汉化、环境部署与可审计管理工具（Tauri v2 · Rust + React 19 · `AGPL-3.0-only`）。

## 为什么做这个工具？

市面上的 AI 客户端“一键汉化／管理器”大多以闭源 `.exe` 形式分发，用户既无法核查程序是否改动了敏感凭据，也容易在官方升级后因 `WindowsApps` 权限锁或哈希校验失效而反复折腾。

**CCA-App-Manager** 坚持 **100% 开源可审计（`AGPL-3.0-only`）**，将三大 Electron 桌面端收口到同一套零依赖纯 Rust 引擎：

- **Codex Desktop / CLI**：支持 MSIX 便携副本模式（绕过 `WindowsApps` 权限锁）、防杀软文件锁退避重试、`enable_i18n` 安全歧义检测补丁、`localeOverride = "zh-CN"` 快照回滚与 `Codex.exe` ASAR 哈希同步。
- **Claude Desktop / Code**：适配第三方 API 模式下的 `ion-dist.asar` / `app.asar` 汉化、JS 结构性词条保护（防误译图标名与键名致页面崩溃）、`cowork-svc` 进程清理与防 401/403 配置写入。
- **Antigravity Desktop**：统一 ASAR 补丁引擎（保留 `unpacked` 目录与软链）、`preload`/`menu`/`tray`/`utils` 注入校验与多级字节码缓存清理（`Cache`/`Code Cache`/`GPUCache`/`Partitions/hub-browser-*`）。
- **可审计与中立**：零遥测、内置文件级 **SHA-256 修改前后审计日志面板**、内置「直播隐私模式」开关；支持官方直连与任意 OpenAI／Anthropic 兼容端点，并内置纯 Rust 零成本模型连通性核验。

## 仓库架构（Cargo Workspace）

```text
CCA-App-Manager/
├── src/                        # React 19 + TypeScript + Vite 前端工作台
├── src-tauri/                  # Tauri v2 壳层、IPC 命令与审计日志状态
├── crates/
│   ├── asar-core/              # 纯 Rust Electron ASAR 解析/重包/4MB SHA-256/备份与哈希同步
│   ├── app-codex/              # Codex Desktop/CLI 探测、enable_i18n 与 localeOverride 引擎
│   ├── app-claude/             # Claude Desktop/Code 探测、JS 结构保护与布局探测
│   ├── app-antigravity/        # Antigravity Desktop 探测、补丁校验与多级缓存清理
│   └── model-verifier/         # 纯 Rust 零成本验 Key (GET /v1/models) 与最小连通测试
├── LICENSE                     # GNU AGPL v3.0 only
├── TRADEMARK.md                # 品牌与商标声明
├── THIRD_PARTY_NOTICES.md      # 上游 MIT 参考项目致谢与提交核对
└── SECURITY.md                 # 安全与可审计性声明
```

## 本地构建与测试

前置依赖：Node.js 20+、Rust (`rustup` stable)、Windows 需 Visual Studio C++ Build Tools + WebView2，macOS 需 Xcode Command Line Tools。

```bash
# 安装前端依赖
npm install

# 运行全部 Rust 单元测试（含 ASAR 编解码、哈希同步、enable_i18n 与结构保护回归）
cargo test --workspace

# 前端类型检查与构建
npm run build

# 启动 Tauri v2 桌面端开发模式
npm run tauri:dev
```

## 开源协议与免责声明

- 本项目以 **[GNU AGPL v3.0 only](LICENSE)** 发布；商标使用边界见 [TRADEMARK.md](TRADEMARK.md)；上游参考致谢见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
- 本工具为社区开源辅助软件，与 OpenAI、Anthropic、Google 无任何官方从属关系；不分发任何官方二进制或 `app.asar` 专有文件。
