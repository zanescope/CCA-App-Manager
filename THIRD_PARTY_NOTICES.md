# 第三方开源声明

`CCA-App-Manager` 以 **AGPL-3.0-only** 协议开源发布。在架构设计、Electron ASAR 格式处理及客户端适配规则的实现过程中，本项目参考了以下采用 **MIT 协议** 的开源项目：

| 参考项目 | 许可证 | 参考基线 | 参考范围 |
|---|---|---|---|
| [Wangnov/Codex-App-Manager](https://github.com/Wangnov/Codex-App-Manager) | MIT（`Copyright (c) 2026 Wangnov`） | `82887d8` | Tauri v2 工作区组织方式、Windows 微软商店版便携目录方案、Windows 文件锁退避重试策略 |
| [Wangnov/agents-mirror-kit](https://github.com/Wangnov/agents-mirror-kit) | MIT（`Copyright (c) 2026 Wangnov`） | MIT 仓库主干 | 双层对象存储（R2 + 区域 S3 预签名 302）地域分流与 Cron 扇出同步的架构思路（洁净室自研 `mirror-kit/`，严禁内嵌或引用其在线公益镜像域名） |
| [router-for-me/EasyCLIProxyAPI](https://github.com/router-for-me/EasyCLIProxyAPI) | MIT | MIT 仓库主干 | 显式单选下载源不静默回退的交互模式、内置第三方 GitHub 镜像代理切换（`gh-proxy.com` / `ghfast.top`）、GitCode 国内源重定向白名单与无自定义端口校验思路 |
| [farion1231/cc-switch](https://github.com/farion1231/cc-switch) | MIT（`Copyright (c) 2025 Jason Young`） | `721ca8e` | Claude Code 局部配置合并与热重载方案、Claude Desktop 第三方网关配置结构、`ccswitch://` 深链格式 |
| [xqnode/codex-zh-CN](https://github.com/xqnode/codex-zh-CN) | MIT（`Copyright (c) 2026 xqnode`） | `0e39c30` | Codex Desktop ASAR 文件头重写、4 MiB 分块 SHA-256 完整性计算、`Codex.exe` 内嵌哈希同步、右键助记符菜单与官方内置插件元数据汉化思路 |
| [turingcat/codex-zh-CN-portable-x64](https://github.com/turingcat/codex-zh-CN-portable-x64) | MIT（`Copyright (c) 2026 xqnode` 等） | `82f0d1e` | `enable_i18n` 门控特征的安全歧义检测思路、`localeOverride` 语言覆盖机制 |
| [javaht/claude-desktop-zh-cn](https://github.com/javaht/claude-desktop-zh-cn) | MIT（`Copyright (c) 2025 javaht`） | `65fb23f`（`v1.4.32`） | Claude Desktop 第三方 API 模式汉化路径、`ion-dist.asar` 语言白名单解锁与消息 ID 词典结构、JS 结构标识符保护清单、macOS Electron 37+ 摘要槽位同步思路 |
| [qqxpee/antigravity2-cn](https://github.com/qqxpee/antigravity2-cn) | MIT（`Copyright (c) 2026 qqxpee`） | `ae290fc`（`v2.39.0_003`） | Antigravity 2.x 纯 ASAR 校验重包、Shadow DOM 隔离、运行时注入、多级字节码缓存清理方案及简/繁双语词库参考 |
| [yiheng8023/antigravity-chinese](https://github.com/yiheng8023/antigravity-chinese) | MIT（`Copyright (c) 2026 Antigravity Chinese Localization Contributors`） | `baa7b25`（`v3.3.71`） | 外置解包目录（`unpacked`）一致性保护、用户内容区域边界定义（46 条隔离规则）、动态模板规则与自动化回归测试思路 |

> 合规原则：对于未明确附带开源许可证的外部仓库，本项目绝不阅读或复制其任何源代码。

## 内置中文词库

内置中文词条在以下 MIT 开源词库基础上经过筛选、修订与三地区补译，原许可证适用于所引用的上游词条内容：

| 来源 | 提交 | 使用范围 |
| --- | --- | --- |
| [qqxpee/antigravity2-cn](https://github.com/qqxpee/antigravity2-cn/tree/750c69096e40ea13ef7e61bde928339a78ede073) | `750c69096e` | Antigravity 主窗口、设置及繁体中文 |
| [antigravity-cn-community/Antigravity-Chinese-Localization](https://github.com/antigravity-cn-community/Antigravity-Chinese-Localization/tree/c26332e5aa84399ce25718ee71b76ac626e511f2) | `c26332e5aa` | Antigravity 操作、工作区和对话框 |
| [yiheng8023/antigravity-chinese](https://github.com/yiheng8023/antigravity-chinese/tree/43a8c3827cc7bac8d03ce9735e0ed4a183687750) | `43a8c3827c` | Antigravity 词条与内容区保护 |
| [xqnode/codex-zh-CN](https://github.com/xqnode/codex-zh-CN/tree/314034c859ed850cdd9855690ccb2b6f8e54c2b4) | `314034c859` | Codex 菜单和快捷键助记符 |
| [javaht/claude-desktop-zh-cn](https://github.com/javaht/claude-desktop-zh-cn/tree/5771f872764e312847c8ebe759259986a3159fa9) | `5771f87276` | Claude 桌面、前端和动态消息 |
| [yiheng8023/claude-chinese](https://github.com/yiheng8023/claude-chinese/tree/030c2bd185ced04695aaa1830b47f61deff501a1) | `030c2bd185` | Claude 补充消息和界面文案 |

```text
MIT License

Copyright (c) 2026 qqxpee
Copyright (c) 2026 aabbWei
Copyright (c) 2026 antigravity-cn-community contributors
Copyright (c) 2026 Antigravity Chinese Localization Contributors
Copyright (c) 2026 xqnode
Copyright (c) 2025 javaht
Copyright (c) 2026 Claude Chinese Open Source Community

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Windows 安装模板

[WiX 模板](src-tauri/windows/main.wxs)来自 [Tauri CLI 2.12.6](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.12.6/crates/tauri-bundler/src/bundle/windows/msi/main.wxs)，按 [MIT 许可证](src-tauri/windows/LICENSE-MIT)使用。Copyright (c) 2017 - Present Tauri Apps Contributors。将 Media 的 CompressionLevel 设为 high，另在完整卸载前调用当前安装的工作台撤回本用户的 CC Switch 候选。升级打包工具时须复核上游模板、安装身份及升级行为。
