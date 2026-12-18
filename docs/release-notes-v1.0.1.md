# CCA-App-Manager v1.0.1 社区版

本版修复了分析缓存操作完成后，重复的文件句柄可能继续占用锁的问题。后续扫描可以及时复用缓存，清理过期和超限条目。升级无需清空缓存或重新配置客户端。

## 安装与升级

- Windows x64 请选择 EXE 或 MSI，Linux x64 请选择 DEB、RPM 或 AppImage。Mac 用户请按 Apple 芯片或 Intel 选择对应的 DMG。可用本页的 `SHA256SUMS.txt` 核对下载文件。
- 旧版首次升级到 1.0 系列时，请先执行完整扫描，再从「高级工具 → 版本兼容性」检查 Codex、Claude 和 Antigravity 的汉化及恢复设置。社区版内置 GitHub 签名同步，支持简体中文、台湾繁体和香港繁体。详见 [v1.0.0 功能说明](https://github.com/zanescope/CCA-App-Manager/releases/tag/v1.0.0)。
- macOS 版尚未使用 Apple Developer ID 签名和公证，系统可能阻止打开。Claude 和 Antigravity 的 macOS 包内修改及自动重做保持关闭。配置插件取决于平台、安装方式和发行版，社区版默认关闭定制版快捷入口。
