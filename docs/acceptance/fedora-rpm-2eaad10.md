# CCA-App-Manager 0.1.0 Fedora 安装验收与 Windows 隔离方案

> [后续复验](windows-keyring-3503ae3.md)已完成 Windows Sandbox x64 双配置安装以及 GNOME 系统弹窗原地解锁。本文保留上轮环境状态和当时的待验事项。

2027-01-01。基线 `2eaad10`，测试脚本提交 `43ca648`。使用[上轮清单](linux-packaging-636d2c8.json)的安装包。14 份文件的 SHA-256 已复核，没有重新编译或重新签发安装包。正式分发仍需单独验收。

**Fedora 45 x86_64 的两份 RPM 已完成 DNF 安装、实际启动与卸载。** 24 个 RPM 场景、4 个额外 AppImage 场景和两项反例分别核对，详见[机器可读证据](fedora-rpm-2eaad10.json)。本轮改动限于验收脚本和文档。

## Fedora 客体恢复

旧注册仍在，位于 Cargo 构建目录下的虚拟磁盘缺失。未注销旧注册，也没有尝试恢复原盘中的用户资料。以 [Fedora 45 官方镜像目录](https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Container/x86_64/images/)的 WSL Base 45-1.4 x86_64 重新建立独立的 WSL 2 客体。使用 Fedora 发布密钥核对签名清单，核对镜像 SHA-256 与[微软的 WSL 分发清单](https://github.com/microsoft/WSL/blob/master/distributions/DistributionInfo.json)和[历史镜像记录](linux-m3a-wslg.json)一致。镜像与虚拟磁盘保存在仓库及构建目录之外。旧注册及其缺失磁盘不是本轮验收环境。

- 禁用 Windows 盘自动挂载、Windows 程序互操作和宿主 PATH 继承。测试专用用户无管理员权限。安装使用 DNF，图形验收在隔离的进程、挂载、IPC、离线网络和会话总线内执行。每个场景都使用临时主目录，`/proc` 启用 `hidepid=2`。
- 依赖从 Fedora 的 `fedora`、`updates` 仓库准备。两个项目 RPM 是本地未签名验收件，通过独立 SHA-256 清单核对来源。只对本次安装验证 DNF、RPM 和桌面行为，不把摘要或 `rpm -V` 当作发行签名。
- 运行环境包含 GTK 3.24.52、WebKitGTK 2.54.5、Weston 15.0.2。纯无头 Weston 首测缺少输入座席，GTK 输出键盘告警。最终让 Weston 使用 Xvfb 提供的输入座席，Wayland 客户端只收到 `WAYLAND_DISPLAY`，没有 `DISPLAY` 可供回落。X11 直接使用 Xvfb。两种后端均实际运行，真实硬件和登录桌面另验。
- [复现步骤](../TESTING.md#fedora-45-隔离安装与桌面验收)说明安装和卸载命令。[隔离入口](../../tests/linux-acceptance/check-fedora-rpm.sh)拒绝意外的宿主盘映射。[显示会话](../../tests/linux-acceptance/display.sh)提供两个图形后端。[桌面检查](../../tests/linux-acceptance/rpm-desktop.py)核对 GIO、AT-SPI 与主程序 PID。[凭据库检查](../../tests/linux-acceptance/rpm_vault.py)只使用临时合成数据。

## 安装与卸载结果

| 配置 | 最终安装 → 卸载事务 | 注册协议 | X11 | Wayland |
|---|---|---|---:|---:|
| 默认 | 16 → 17 | `cca` | 5/5 | 5/5 |
| 实际定制 | 14 → 15 | `cca`、`cca-portal` | 7/7 | 7/7 |

每轮先确认未安装同名程序。核对 `cca-app-manager-0.1.0-1.x86_64`、`rpm -V`、原包与已安装文件的一致性及桌面入口语法。主程序为 `root:root 0755`，桌面文件与两份图标为 `root:root 0644`。桌面入口为 `cca-app-manager %u`，每次启动传递单个 URL。每次卸载后复查包数据库、4 个文件和两种 GIO 协议关联。最后确认管理器未安装，并仅停止新建的测试客体。

| 场景 | 通过条件 |
|---|---|
| 常规启动和二次激活 | 经桌面文件启动，看到 Codex、Claude、Antigravity 三端入口。出现目标为 Codex 官方订阅的待确认请求，只有一个主程序，进程号与可访问性窗口标识保持不变。未确认切换。 |
| 冷启动 | 管理器未运行时直接经 GIO 打开 `cca://`，确认客户端、目标及取消请求按钮。 |
| 定制独立门户 | 分别从冷态启动 Codex 和 Claude 账户窗口。逐一核对客户端名称、刷新入口和主窗口未打开。只向临时会话提供两个公开标识。没有使用示例策略或真实账户。 |
| 无持久密钥环 | 核对按钮初始不可用，单独勾选同意不会落盘。让测试目录不可写，操作失败后保持无文件状态。恢复权限后重试成功，密钥及启用标记均属当前用户、模式为 `0600`。 |
| 持久密钥环锁定 | 新建并锁定测试集合，取消真实系统解锁提示。确认系统仍锁定，申请本地库也不会覆盖原有选择。重启独立的密钥环服务、重新打开原测试集合，在原管理器进程内重试，确认未新建本地库。 |
| 服务意外退出后重新激活 | 主界面打开后停止本次测试启动的 Secret Service，在私有总线上让 D-Bus 重新激活它。核对进程确已改变且原集合保持锁定，再验证取消、恢复与重试。 |

一次定制 X11 复跑时，GNOME Keyring 输出内部会话断言错误后退出，私有 D-Bus 重新激活了另一实例。旧测试只检查服务名是否存在，等待原集合重开时超时。已把本轮测试启动的子进程与 D-Bus 上的服务 PID 对照，正常重启和主动触发的重新激活分开验收。私有会话内只允许交接给已核验的 GNOME 测试实例。不能确定最初服务异常的内部原因，未把它归为已修复的上游缺陷，最终用例不接受该类告警。

前期测试中，直接向 GNOME 解锁弹窗自动输入合成值时提示密码不正确。最终测试覆盖取消、服务重启和管理器重试。真实桌面直接输入后原地解锁仍待用户交互验收。`hidepid=2` 只证明受限进程目录下的启动及上述操作，仍需用实际运行中的客户端验证占用识别和人工确认路径。

反例单列。把实际定制包按默认包验收，协议注册不符时被拒绝。隔离挂载命名空间内临时模拟额外盘符，也被入口拒绝。卸载 RPM 后又分别直接启动两种配置的 AppImage，核对只读 FUSE 挂载、三端入口和第二次启动的请求转发。两种后端共 4 项，未把直接传参计为系统协议关联。

## Windows 隔离方案

本次为 Windows Pro x64。主机启用了 Virtual Machine Platform，Windows Sandbox 和完整 Hyper-V 未启用，当前会话无管理员权限。没有启用可选组件、重启宿主、改动个人账户或运行安装包。

**优先选择已有的独立 Windows 虚拟机或专用测试机。** 四个 MSI 均为整机安装，使用相同的升级标识。逐包测试从同架构的干净检查点开始，避免前一配置的安装状态影响后一配置。升级测试另建含已安装基线的检查点。应用安装与卸载结束后回到各自基线。[Hyper-V 检查点说明](https://learn.microsoft.com/en-us/windows-server/virtualization/hyper-v/checkpoints)介绍了保存和还原过程。

| 路径 | 适用范围 | 限制 |
|---|---|---|
| 已授权的独立虚拟机或测试机 | NSIS、MSI 安装，登录重启，离线启动，升级、回滚、卸载与残留检查 | x64 与 ARM64 分开。ARM64 需补原生与 x64 仿真宿主。 |
| 后续启用 Windows Sandbox | 快速检查 x64 单包安装、首次启动、协议注册和同会话卸载 | [启用组件](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-install)需要管理员，可能需要重启。关闭沙箱后不能沿用其中状态做跨会话验收。 |
| 当前宿主的只读核对和隔离测试窗口 | 文件、格式、架构、前端和协议传递检查 | 临时用户目录、单独账户或解包不能隔离整机安装，不用于替代 Windows Installer 真实验收。 |

本地按原生架构、配置和格式准备 8 个独立目录，每个仅含一份安装包及其校验清单。另备 4 个 x64 `.wsb`。按[微软配置说明](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-configure-using-wsb-file)静态核对只读映射、网络与剪贴板禁用、没有自动执行命令。配置包含本机目录，未随源码提交，也未在 Sandbox 中运行。

- 已核对 8 份 Windows 成品摘要。只读查看四份 MSI 的包架构、文件、协议和安装条件。默认只注册 `cca`，定制还注册 `cca-portal`。核对上一轮从同一 MSI 释放的主程序。另从四份 NSIS 的 LZMA 流取出主程序，均与对应编译输出和预期包类型标识一致。
- 测试前禁用共享剪贴板和宿主可写目录，只把本场景材料送入来宾系统。MSI 含缺少 WebView2 时下载引导程序的条件。离线主流程应使用已装 WebView2 的基线。另行验证缺少运行库和下载失败的情况。
- 每份记录安装日志、主程序版本与架构、快捷方式、首次启动、关闭后二次唤醒、协议与卸载前后的变化。升级测试记录数据保留、失败恢复和回滚。不同架构和配置的结果分开，不在宿主上试装。

## 门禁结果

每组从头按以下顺序执行九道门禁，第一道后另跑严格 TypeScript 检查。普通门禁对应基线生产代码。新增独立脚本在恢复的 Fedora 内单独执行，已核对运行文件与提交的 SHA-256 相同。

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

| 环境 | 九道门禁 | Node | Rust 工作区 | IPC 专项 |
|---|---:|---:|---:|---:|
| Windows 默认 | 9/9 | 541 / 4 | 1,541 / 47 | 85 / 1 |
| Windows 实际定制 | 9/9 | 541 / 4 | 1,546 / 48 | 90 / 1 |
| Ubuntu WSL 默认 | 9/9 | 543 / 3 | 1,437 / 32 | 83 / 0 |
| Ubuntu WSL 实际定制 | 9/9 | 543 / 3 | 1,442 / 32 | 88 / 0 |

数字为通过数和原有跳过或忽略数。各组前端 942 项、真实浏览器 12 组、单列四脚本 4 项通过。IPC 为工作区子集。没有新增忽略项或放宽旧断言。

- 两种配置的 Windows ARM64、Linux ARM64、macOS ARM64 与 Intel 共 8 次工作区全目标交叉检查通过。Windows ARM64 首次未找到 C 编译器，指定本地已有 MSVC ARM64 工具链和 SDK 后两轨重跑通过。未在这些目标上安装和运行。
- Windows 额外执行独立实例的协议投递、WebView2 深度核验窗口和独立门户窗口测试。WebView2 使用 CI 锁定夹具，含 4 个门户子进程，未用其代替实际定制门禁。Ubuntu WSL 两种配置额外复核 AppImage 只读挂载、临时 Secret Service 和 D-Bus 单链接交付、重复拒绝。

## 尚未覆盖

[macOS 交接](macos-handoff-2026-12-18.md)保留 Apple Silicon 与 Intel 双配置实机项。Windows 实际安装、原生 Linux 登录与重启、真实桌面焦点和受保护系统弹窗、三端实际账户与外部服务、可信更新与正式签名仍须独立验收。体积沿用原清单，15 MiB 预算仍有四项超出。本轮没有重跑 90 组客户端回放，没有发布或写入兼容数据。
