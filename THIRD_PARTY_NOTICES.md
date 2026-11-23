# 第三方开源声明（Third-Party Notices）

`CCA-App-Manager` 以 **AGPL-3.0-only** 发布，在架构设计与底层 Electron ASAR / 汉化规则适配过程中参考或借鉴了以下经核对为 **MIT License** 的优秀开源项目（均于 2026-11-23 核对根目录 `LICENSE`）：

| 上游项目 | 许可证 | 参考提交 | 借鉴／参考范围 |
|---|---|---|---|
| [Wangnov/Codex-App-Manager](https://github.com/Wangnov/Codex-App-Manager) | MIT (`Copyright (c) 2026 Wangnov`) | `82887d8` | Tauri v2 Workspace 分层、Windows MSIX 便携目录设计、Windows 文件锁退避重试策略 |
| [farion1231/cc-switch](https://github.com/farion1231/cc-switch) | MIT (`Copyright (c) 2025 Jason Young`) | `721ca8e` | Claude Code 配置局部补丁与墓碑热重载理念、Claude Desktop 3P 网关配置结构、`ccswitch://` 深链格式 |
| [xqnode/codex-zh-CN](https://github.com/xqnode/codex-zh-CN) | MIT (`Copyright (c) 2026 xqnode`) | `0e39c30` | Codex Desktop ASAR Pickle 头改写、4 MB SHA-256 块完整性与 `Codex.exe` 哈希同步逻辑 |
| [turingcat/codex-zh-CN-portable-x64](https://github.com/turingcat/codex-zh-CN-portable-x64) | MIT (`Copyright (c) 2026 xqnode` 等) | `82f0d1e` | `enable_i18n` 安全歧义检测补丁规则、`localeOverride = "zh-CN"` Base64 快照回滚设计 |
| [javaht/claude-desktop-zh-cn](https://github.com/javaht/claude-desktop-zh-cn) | MIT (`Copyright (c) 2025 javaht`) | `65fb23f` | Claude Desktop 第三方 API 模式汉化路径、JS 结构性词条保护清单与正则、macOS Electron 37+ 摘要槽位同步思路 |
| [qqxpee/antigravity2-cn](https://github.com/qqxpee/antigravity2-cn) | MIT (`Copyright (c) 2026 qqxpee`) | `ae290fc` | Antigravity 2.x ASAR 校验重包、Shadow DOM 隔离、`preload`/`menu`/`tray`/`utils` 注入与多级字节码缓存清理机制 |
| [yiheng8023/antigravity-chinese](https://github.com/yiheng8023/antigravity-chinese) | MIT (`Copyright (c) 2026 Antigravity Chinese Localization Contributors`) | `baa7b25` | Antigravity 外置 `unpacked` 文件保护、用户内容边界隔离规范与自动化回归质检思路 |

> 说明：凡上游仓库未明确附带开源许可证的项目（如仅含无许可源码的个人脚本仓库），本项目**绝不复制其任何源代码**。
