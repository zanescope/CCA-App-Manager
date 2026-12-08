# 第三方开源声明

`CCA-App-Manager` 以 **AGPL-3.0-only** 协议开源发布。在架构设计、Electron ASAR 格式处理及客户端适配规则的调研过程中，本项目参考了以下经核对采用 **MIT 协议** 的开源项目（均于 2026-11-23 核对对应仓库根目录的 `LICENSE` 文件）：

| 参考项目 | 许可证 | 核对提交 | 参考范围 |
|---|---|---|---|
| [Wangnov/Codex-App-Manager](https://github.com/Wangnov/Codex-App-Manager) | MIT（`Copyright (c) 2026 Wangnov`） | `82887d8` | Tauri v2 工作区组织方式、Windows 微软商店版便携目录方案、Windows 文件锁退避重试策略 |
| [Wangnov/agents-mirror-kit](https://github.com/Wangnov/agents-mirror-kit) | MIT（`Copyright (c) 2026 Wangnov`） | 2026-12-08 核对 | 双层对象存储（R2 + 区域 S3 预签名 302）地域分流与 Cron 扇出同步的架构思路（洁净室自研 `mirror-kit/`，严禁内嵌或引用其在线公益镜像域名） |
| [router-for-me/EasyCLIProxyAPI](https://github.com/router-for-me/EasyCLIProxyAPI) | MIT | 2026-12-08 核对 | 显式单选下载源不静默回退的交互模式、内置第三方 GitHub 镜像代理切换（`gh-proxy.com` / `ghfast.top`）、GitCode 国内源重定向白名单与无自定义端口校验思路 |
| [farion1231/cc-switch](https://github.com/farion1231/cc-switch) | MIT（`Copyright (c) 2025 Jason Young`） | `721ca8e` | Claude Code 局部配置合并与热重载方案、Claude Desktop 第三方网关配置结构、`ccswitch://` 深链格式 |
| [xqnode/codex-zh-CN](https://github.com/xqnode/codex-zh-CN) | MIT（`Copyright (c) 2026 xqnode`） | `0e39c30` | Codex Desktop ASAR 文件头重写、4 MiB 分块 SHA-256 完整性计算与 `Codex.exe` 内嵌哈希同步方法 |
| [turingcat/codex-zh-CN-portable-x64](https://github.com/turingcat/codex-zh-CN-portable-x64) | MIT（`Copyright (c) 2026 xqnode` 等） | `82f0d1e` | `enable_i18n` 门控特征的安全歧义检测思路、`localeOverride` 语言覆盖机制 |
| [javaht/claude-desktop-zh-cn](https://github.com/javaht/claude-desktop-zh-cn) | MIT（`Copyright (c) 2025 javaht`） | `65fb23f` | Claude Desktop 第三方 API 模式汉化路径、JS 结构标识符保护清单、macOS Electron 37+ 摘要槽位同步思路 |
| [qqxpee/antigravity2-cn](https://github.com/qqxpee/antigravity2-cn) | MIT（`Copyright (c) 2026 qqxpee`） | `ae290fc` | Antigravity 2.x 纯 ASAR 校验重包、Shadow DOM 隔离、运行时注入与多级字节码缓存清理方案 |
| [yiheng8023/antigravity-chinese](https://github.com/yiheng8023/antigravity-chinese) | MIT（`Copyright (c) 2026 Antigravity Chinese Localization Contributors`） | `baa7b25` | 外置解包目录（`unpacked`）一致性保护、用户内容区域隔离规范与自动化回归测试思路 |

> 合规原则：对于未明确附带开源许可证的外部仓库，本项目绝不阅读或复制其任何源代码。
