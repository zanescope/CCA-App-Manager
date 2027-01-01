# CCA-App-Manager 0.1.0 Linux 安装包启动与恢复复验

> **后续复验**　[Fedora 45 实装验收](fedora-rpm-2eaad10.md)已完成本文留下的双配置 RPM 安装、启动和卸载项。下文保留当时的 Ubuntu 验证范围与结果。

2027-01-01。基线 `636d2c8`，封装和验收脚本修复见 `c77f1fc`。双配置均使用 Windows 上一轮已核验的 8 份原件及本轮重建的 Linux x64 6 份成品。文件长度和 SHA-256 见[逐包证据](linux-packaging-636d2c8.json)。

**停止使用上轮两份 AppImage、默认 DEB 和默认 RPM。** 上轮的[体积测量](package-size-e7614af.md)保留作历史对照。只读挂载、权限检查、压缩前后成员相等都不足以证明能启动。当前成品仍按 15 MiB 计量，没有改变版本、锁文件、签名或发布策略。

## 缺陷复现与修复

| 现象 | 证据与根因 | 修复与回归 |
|---|---|---|
| AppImage 启动后直接退出 | 旧默认配置压缩前后、旧实际定制压缩后均在隔离显示会话中报 `WebKitNetworkProcess` 不存在。旧包内含 WebKitGTK 主库，却没有成套的网络、页面子进程与注入库。 | [打包入口](../../scripts/run-tauri.mjs)在封装前按目标架构、构建根目录和主库中的路径选择文件。使用 [Tauri 配置合并](../../scripts/appimage-webkit.mjs)补齐文件，同时保留门户配置、原始参数和签名路径。 |
| 默认 DEB 和 RPM 的主程序包类型均为 `APP` | 第一次生成 AppImage 失败，独立重试复现了 Tauri 在输入程序中留下 `APP` 的情况。直接复用这样的输入可能使其他包带错类型。 | [封装前钩子](../../scripts/check-portal-bundle.mjs)只接受单一的 `UNK` 初始标记。实测中断后重试被拦截，原文件保持不变。复验分别从干净编译输出开始。 |
| 临时目录影响输入权限 | 这次首次转存默认程序时，`umask 077` 下普通复制将源文件 `0755` 变成 `0700`。原有权限检查拒绝该 RPM。 | 复核两份输入的 SHA-256 相同后从编译目录保留权限复制，在新目录重新封装。最外层仍以 `077` 启动，项目脚本以 `022` 生成包。 |

[Tauri CLI 2.12.6 的 Linux 打包逻辑](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.12.6/crates/tauri-bundler/src/bundle/linux/appimage/linuxdeploy.rs#L111-L138)按宿主系统目录查找 WebKit 文件。此处 WSL 编译使用独立依赖目录，系统目录下没有对应文件。只核对压缩后的内容是否与原包相同，会保留原包的遗漏。

- 打包时优先使用显式的 `PKG_CONFIG_SYSROOT_DIR`。分步封装时也能识别 `LD_LIBRARY_PATH` 指向的独立 `usr/lib` 目录。核对 ELF 位数、架构、路径归属及同名宿主文件，拒绝混用。系统自带的三项由 Tauri 处理。源目录有 `WebKitGPUProcess` 时也保留该进程。不强制所有 WebKit 版本提供它。
- [成品验证](../../scripts/verify-linux-package-modes.py)对 DEB、RPM、AppImage 分别核对可执行文件内唯一的 `DEB`、`RPM`、`APP` 标记。对 AppImage 从包内主库定位实际子进程目录，要求网络进程、页面进程、注入库同目录成套存在，检查模式和 ELF 架构。旧四份异常包逐份验证均被拒绝。
- [Node 测试](../../scripts/test-bundle-layout.mjs)覆盖中断后残留、配置合并、目标平台和必需文件。[Python 测试](../../scripts/test-compact-appimage.py)覆盖包类型缺失、重复、错配和 WebKit 文件缺失、错位、权限及架构。发布流程未运行。

## 封装和启动证据

本轮检查 CCA-App-Manager 本身。默认配置未设置 `CCA_FLAVOR_CONFIG`，定制轨核对了格式 1 配置及两份引用资源的摘要，两轨使用各自的干净主程序和封装目录。默认主程序从源码重编。定制轨复用上轮相同生产源码的未封装编译输出。两份输入均校验为 `UNK`，以各自 DEB 和 RPM 展开后的程序回读验证，差异仅为 Tauri 填入的包类型。AppImage 的主程序与各自基线包逐字节相同。

| Linux x64 | DEB | RPM | AppImage 原始 | AppImage 压缩后 |
|---|---:|---:|---:|---:|
| 默认 | 13.502 | 13.508 | 87.604 | 82.049 |
| 实际定制 | 13.672 | 13.678 | 87.760 | 82.198 |

单位为 MiB。原始和压缩两列都使用已补齐 WebKit 的成品。压缩前后分别核对 405 项内容、权限、链接和扩展属性。启动器除 appimagetool 重算的内容摘要外一致。14 份里 10 份低于 15 MiB，两份定制 MSI 和两份 AppImage 超出。原有预算未放宽。

另一次封装因独立依赖目录优先于系统目录，缺少了 6 份原有组件版权说明。该组未作为交付件。最终封装恢复宿主库优先顺序，缺少的 WebKit 则从同一构建根目录补齐。两轨都保留上轮 398 个路径和 76 份版权说明，增加 WebKit 目录树的 7 项。旧路径里仅 `usr/lib/libsqlite3.so.0` 内容有变化。已核对 Ubuntu 包日志和 ELF Build ID，系统在两轮打包之间将 `libsqlite3-0` 从 `3.46.1-9ubuntu0.5` 更新到 `3.46.1-9ubuntu0.7`，两个新包都匹配系统库。

### 实际启动范围

六份 Linux 成品均使用 WSL Ubuntu 26.04 的独立网络命名空间、只读程序目录、临时用户数据、Xvfb 和私有 D-Bus。每次启动都确认 WebKit 网络、页面子进程仍在运行，窗口多处有可见内容，并通过 AT-SPI 在窗口中找到 Codex、Claude、Antigravity 三个入口。未启动这三个客户端或使用真实账号。

| 格式 | 两种配置的结果 | 仍需实机验证 |
|---|---|---|
| DEB | 在独立文件系统和包数据库安装真实依赖，用 `dpkg -i` 安装后核对包状态、主程序及桌面文件，普通用户经 `gio launch` 启动。用 `dpkg -r` 卸载后检查程序、桌面文件、图标和 `dpkg --audit`。 | 原生桌面登录、重启与系统协议注册。 |
| RPM | 校验包内标记、权限及桌面协议，展开实际 RPM，在提供 GTK 和 WebKit 的隔离环境运行主程序。 | 原 Fedora 实验环境缺少虚拟磁盘。仍需 Fedora 的 DNF 安装、桌面启动和卸载。 |
| AppImage | 挂载成品，直接运行只读挂载点的 `AppRun`，不向系统库目录补装 WebKit 子进程。独立验证挂载分类、Secret Service 解锁和测试项读写删除、D-Bus 交付及重复拒绝。 | 目标桌面的完整启动、Wayland、冷缓存和真实密钥环拒绝恢复。 |

### 启动耗时

每种配置交替运行 128 KiB 原包和 512 KiB 压缩包。两组包都包含修复后的 WebKit 文件。编译与九道门禁全部结束后，每个样本重新挂载并使用新的 Xvfb 会话和空配置目录。共 16 次，首轮预热，表内为其余三轮的中位数。

| 配置 | 原包 | 压缩包 | 中位数之差 |
|---|---:|---:|---:|
| 默认 | 7,989 ms | 8,346 ms | +357 ms |
| 实际定制 | 7,248 ms | 7,177 ms | -71 ms |

计时从运行挂载点的 `AppRun` 开始，到首个符合多区域颜色阈值且连续两次可见的非空画面。挂载时间另存。之后还检查三端入口。该指标不能代表桌面完全可交互的时间。未清空主机文件缓存，样本量小，不据此承诺冷启动性能。

## 门禁结果

本轮按下列顺序执行，每组构建后额外运行严格 TypeScript 检查。两套环境的实际定制轨均直接使用本机外部配置。Windows 另用本轮生成的前端复核上轮四份主程序的 9 个内嵌资源。未重建 Windows 安装程序，未重新执行三端 90 组客户端回放。

```sh
npm run build
npx tsc --noEmit --strict --noUnusedLocals --noUnusedParameters
npm run test:privacy
npm run test:dom-edge
node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings
cargo test --workspace --locked --no-fail-fast
cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract
```

| 配置 | 九道门禁 | Node | Rust 工作区 | IPC 专项 |
|---|---:|---:|---:|---:|
| Windows 默认 | 9/9 | 541 / 4 | 1,541 / 47 | 85 / 1 |
| Windows 实际定制 | 9/9 | 541 / 4 | 1,546 / 48 | 90 / 1 |
| WSL 默认 | 9/9 | 543 / 3 | 1,437 / 32 | 83 / 0 |
| WSL 实际定制 | 9/9 | 543 / 3 | 1,442 / 32 | 88 / 0 |

数字分别为通过和原有跳过或忽略。没有增加跳过项。前端各 942 项，DOM 真实浏览器各 12 组，单列四脚本各 4 项。Linux 的 Node 结果包含执行 7 项 Python 测试的入口。IPC 是工作区的子集，没有累计计数。

## 继续验收

余项按[实机清单](dual-replay-review-43784c4.md#剩余验收清单)处理。Windows Sandbox 在此主机不可用，没有改动日常 Windows 的程序、协议或卸载注册。Windows x64 和 ARM64 仍须实际安装、运行、升级回滚和卸载。Mac 见[交接说明](macos-handoff-2026-12-18.md)。未进行正式签名、公证、发布或兼容源写入。
