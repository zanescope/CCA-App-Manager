# 验证体系与跨平台交付标准

[架构设计](ARCHITECTURE.md) · [安装生命周期](design/lifecycle.md) · [文件事务与恢复](design/transactions.md) · [接口配置与发行版定制](design/connections.md) · [客户端快捷入口](design/client-portal.md) · [模型核验](design/verification.md)

本文档定义 `CCA-App-Manager` 的持续集成质量门禁、五大核心自动化回归测试套件（套件 A–E）、测试代码拓扑以及跨平台可信发布流水线规范。所有自动化测试均在隔离临时目录与本机回环模拟服务中运行，绝不触碰开发者本机的真实客户端安装目录、用户配置或公网服务。

## 持续集成质量门禁

每次推送与合并请求均须通过 [.github/workflows/ci.yml](../.github/workflows/ci.yml) 定义的全链路门禁：

| 门禁维度 | 校验命令与覆盖范围 |
|---|---|
| 前端构建与组件测试 | `npm run build`（TypeScript 编译 + Vite 生产打包）与 `vitest`（`happy-dom` 双布局交互、下载队列、核验状态与并发恢复测试）。 |
| 隐私、门户、词库与镜像单测 | `npm run test:privacy`、三端门户运行时单测（Codex / Claude / Antigravity）、`scripts/test-regional-packs.mjs`（简中/台繁/港繁三地词库结构与 ICU 校验）、`scripts/test-compatibility.mjs` 与 `scripts/test-mirror-kit.mjs`。 |
| Rust 格式与双发行配置静态检查 | `cargo fmt --all -- --check`；默认开源配置与 `CCA_FLAVOR_CONFIG=src-tauri/tests/fixtures/portal-locked.json` 锁定定制配置分别执行 `cargo clippy --all-targets --locked -- -D warnings`。 |
| 全工作区单元与集成测试 | Ubuntu `24.04`、Windows、macOS Apple Silicon（`arm64`）与 Intel（`x86_64`）四套原生环境全量执行 `cargo test --workspace --locked --no-fail-fast`。 |
| 锁定配置与 IPC 契约锁死 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract`，逐字节核对 [generated.ts](../src/shared/ipc/generated.ts) 与真实 Tauri 分发器命令签名。 |
| Windows 双架构原生载荷与浏览器实测 | 同时校验 `x86_64-pc-windows-msvc` 与 `aarch64-pc-windows-msvc` 下的 `codex-launcher` 与 `codex-sidebar-native`；运行真实 WebView2 取消与窗口隔离测试、无头 Edge Antigravity Shadow DOM 隔离测试（`npm run test:dom-edge`）、分级卸载预览测试与 Codex 侧栏指针导航回归。 |
| macOS 原生双架构与包结构核验 | 在 `arm64` 与 `x86_64` Runner 上分别运行原生 WKWebView 核验界面测试、并发 SQLite 写入下的缓存清理保护测试，以及锁定配置 `.app` 构建与 `scripts/check-macos-bundle.mjs` URL 协议/架构核验（真机交接步骤见 [macOS 实机交接说明](acceptance/macos-handoff-2026-12-18.md)）。 |
| Linux 严格掩码打包与桌面协议校验 | 在 `umask 077` 严格环境下构建 `deb`、`rpm`、`appimage`，由 `scripts/verify-linux-package-modes.py` 校验包内 `022` 标准可执行权限与 `.desktop` 深链协议入口，并运行 Linux Antigravity App 插件安装集成测试。 |

## 桌面版本跨仓核对

三个桌面客户端的版本列表统一从所选线路的 `catalog.json` 读取。每个客户端和平台最多展示五个稳定版本。清单不足五个时按实显示，管理器不额外调用 GitHub Releases API 补齐，也不重写清单或下载源。历史包由镜像在发布前核对归档记录和附件，安装时仍按所选条目的版本、大小、摘要和签名执行检查。

在 CCA-App-Manager 根目录执行 `node scripts/check-mirror-parity.mjs ../cca-app-mirror`，最后一个参数指向已检出的 GitHub 镜像仓库。该[只读检查](../scripts/check-mirror-parity.mjs)只读取本地文件，不拉取分支、不执行镜像仓库脚本，也不发布清单。

检查先对照共享模块和版本比较样本，再用管理器的生成器读取镜像状态和历史，重建 GitHub 线路的桌面清单。版本字段、记录顺序、下载地址、历史数量、附件摘要或清单摘要不一致时，命令以非零状态退出。检查按当前公开镜像的 GitHub 线路配置运行，未覆盖自定义对象存储。

镜像负责给出每个安装包的应用版本、包版本和整包摘要。更新判断还依赖本机安装实例，另用 `npm run test:effects -- tests/frontend/client-version-governance.test.ts tests/frontend/catalog-versions.test.jsx tests/frontend/catalog-download.test.jsx` 验证。商店克隆的原始 ASAR 摘要不能与 MSIX 整包摘要比较。

本轮[合流复核与安装包验收](acceptance/merged-catalog-b3645ad.md)区分三个范围。清单一致性检查对照发布端和管理器使用的完整目录。实物检查按整包摘要核对该目录的 Windows x64 安装包，再读包内应用版本和 MSIX 身份。双轨回放复用固定官方样本，按其内嵌应用版本配对。文件名和夹具目录名都不能代替版本依据。

## Windows 实包双轨回放

[正式入口](../scripts/replay-packages.mjs)在 Windows 上运行 Tauri 单元测试中的[桌面策略检查](../src-tauri/tests/support/package_replay.rs)和[归档回放](../tests/package-replay/mod.rs)。使用独立副本，不启动客户端，不查询真实余额、凭据或服务商接口。日常 `cargo test --workspace --locked` 核对嵌入策略并运行防误用用例。完整回放须另行指定实包目录和轨道。

| 轨道 | 构建环境 | 写入和复验 |
|---|---|---|
| `default` | 不设置 `CCA_FLAVOR_CONFIG` | 默认桌面配置仅写入汉化层。核对汉化包头和定制门户缺席。 |
| `configured` | `CCA_FLAVOR_CONFIG` 指向实际格式 1 原文件 | 由桌面生产代码生成门户策略，按宿主架构选取原生模块，验证写入和回读。目标客户端未启用或缺少对应模块时停止。 |

原 `phase3_matrix` 示例仍可单独验证历史示例策略。它与正式入口区分统计，编译或运行时存在 `CCA_FLAVOR_CONFIG` 就拒绝运行。两条正式轨道仅在内存中保留示例规划作对照，不把示例策略写入客户端副本。

### 准备和执行

完成记录见[双轨独立复核](acceptance/dual-replay-review-43784c4.md)。普通测试会核对嵌入的策略，完整实包回放另需指定轨道和样本。回放使用独立测试目录，原件留在输入目录。

1. 准备 Windows 双架构工具链、前端依赖和 15 份独立解包的官方 Windows 原件。每端 5 个不同应用版本。每份原件在样本目录顶层对应一个 `*.result.json`，含 `app`、`version`、`path`、`asar` 与实际存在的 `webview.asar` 或 `ion-dist.asar` 的 SHA-256。`path` 是样本目录内主包的绝对路径，`version` 取包内应用版本。保留同目录副包、解包文件和对应宿主。
2. 在仓库根目录执行 `npm run build`。使用两个独立的 PowerShell 会话，分别设置 `CCA_REPLAY_INPUT` 为样本目录绝对路径。为两轨分别指定独立的 `CARGO_TARGET_DIR` 可以复用各自的构建缓存。缺少原生组件时，先按对应会话的配置构建 x64 和 ARM64 启动器，定制轨同时构建侧栏模块。
3. 默认会话不设外部配置。定制会话先将 `CCA_FLAVOR_CONFIG` 指向实际文件的绝对路径，保留其引用的图标和构建参数。避免遗留与命令参数冲突的 `CCA_REPLAY_TRACK`、`CCA_REPLAY_CLIENT` 或 `CCA_REPLAY_INPUT`。以下每段在对应的 PowerShell 7 会话执行，任一命令失败即停止。先确认输出目录存在，按批次另存旧回执。标准输出只保存 JSONL，构建日志和进度保留在标准错误中。

```powershell
# 默认会话
$ErrorActionPreference = "Stop"
if (Test-Path Env:CCA_FLAVOR_CONFIG) { throw "默认轨要求未设置外部配置" }
node scripts/prepare-codex-sidebar.mjs
if ($LASTEXITCODE) { throw "原生组件构建失败" }
node scripts/replay-packages.mjs --track default --input $env:CCA_REPLAY_INPUT | Set-Content -Encoding utf8NoBOM -LiteralPath "target/replay-default.jsonl"
if ($LASTEXITCODE) { throw "默认轨回放失败" }
```

```powershell
# 定制会话
$ErrorActionPreference = "Stop"
if (!$env:CCA_FLAVOR_CONFIG) { throw "定制轨缺少外部配置" }
node scripts/prepare-codex-sidebar.mjs
if ($LASTEXITCODE) { throw "原生组件构建失败" }
node scripts/replay-packages.mjs --track configured --input $env:CCA_REPLAY_INPUT | Set-Content -Encoding utf8NoBOM -LiteralPath "target/replay-configured.jsonl"
if ($LASTEXITCODE) { throw "定制轨回放失败" }
```

### 核对结果

两次命令均成功后再执行配对。两个文件都应是本次完整运行的结果。npm 的等价单轨入口是 `npm run --silent test:replay -- --track default --input $env:CCA_REPLAY_INPUT`，定制会话使用 `--track configured`。不要把两条轨道、不同客户端的单独运行或不同批次拼成一份回执。

```powershell
npm run test:replay:compare -- target/replay-default.jsonl target/replay-configured.jsonl
if ($LASTEXITCODE) { throw "两轨凭据不一致" }
```

[回执校验器](../scripts/replay-receipts.mjs)检查本轮标识、测试名、唯一成功摘要和收尾标记，再对齐样本索引及编译策略。双轨比对还要求同版同语言的词库摘要、配套包摘要、语言层和 Claude 副包头一致。Antigravity 示例策略包含临时路径，只比较其本轮内存规划与落盘内容。回执用于复核测试一致性，官方身份由实包签名校验确认。原始 JSONL 留在本机。

- 每轨输出 45 条逐行 JSON 记录。可追加 `--client codex`、`--client claude` 或 `--client antigravity` 单端定位，每次只认 15 条，不能记为全量通过。接口按轨道、客户端、应用版本、语言核对唯一性，并拒绝空跑、缺项和不一致的宿主或原件摘要。
- 两轨对齐同一客户端、应用版本和语言，核对 `languageHeader`、`restored`、`exe`、`secondaryEntries`、`secondaryHeader`、官方来源和备份格式。检查 `backupChecked` 与 `restoreChecked` 均为真。`header` 为本次写入的主包头，`controlHeader` 为示例对照。`added`、`changed` 和 `controlOnly` 分别列出相对示例的新增、变更和仅对照包含的条目。默认轨允许示例专有门户条目，定制轨不允许丢失对照条目。
- 定制配置的原始文件、本机路径和构建产物留在本机。公开验收记录只包含脱敏的核对结果。实际运行、系统授权和网络行为须另行取证。

## 核心自动化回归套件（套件 A–E）

1. **套件 A — 标准汉化、门户叠层与逐字节还原回环（Codex / Claude / Antigravity）**
   - 计算初始安装目录全量 SHA-256 快照 → 执行汉化（及 Windows 进程内门户叠层）→ 验证补丁生效、外置解包目录（`unpacked`）与符号链接无丢失、宿主可执行文件长度不变且内嵌摘要槽匹配（Antigravity 为纯 ASAR 注入且主程序字节零变更）、JS 结构关键字与用户内容区未被误改 → 重复执行验证幂等（不覆盖初始 `BackupSet` 与首次语言撤销记录）→ 执行完整还原 → 验证整个目录与初始快照 **100% 字节一致**。
2. **套件 B — 用户配置双向冲突保护与精准撤销**
   - 初始快照 → 执行汉化 → 模拟用户在 `config.toml` 中新增模型、服务商、项目配置和注释（覆盖用户手动改回 `"ja-JP"` 等其他语言、带空格表头 `[ desktop ]` 与带引号键名）→ 再次汉化（验证保留用户手动设置的语言值，不强行覆盖，且不破坏首次撤销基线）→ 执行还原 → 验证程序资源 100% 还原、未改过语言时精准撤销 `desktop.localeOverride`、改过语言时保留用户值并提示冲突、用户新增配置与注释完整保留。
3. **套件 C — 崩溃恢复、终态收尾、跨进程锁与七态基线**
   - **准备阶段（`PREPARING`）中断**：目标文件未改动时推进为 `ROLLED_BACK`、记审计并清理预像；目标文件已被外部修改时保留现场并转入 `RECOVERY_BLOCKED_EXTERNAL_CHANGE`。
   - **终态收尾幂等**：模拟已提交或已回滚后在写审计或清理前崩溃，连续重启验证目标文件零二次改动、跨轮转审计日志恰好记录一次、临时文件清空。
   - **升级中断与二次崩溃回滚**：已汉化版本 A 升级至版本 B 中断且回滚途中再次崩溃时，重启后准确恢复至操作前的版本 A，而非退回出厂备份或误判外部修改。
   - **锁内重读与跨进程互斥**：多进程并发争用同一目录锁时，后获锁进程通过锁内重读识别前序已提交状态而不误回滚；受阻状态持续拦截后续写操作直至人工解除。
   - **七态基线与签名分界**：覆盖官方已验签基线、官方升级、未验证本机基线、未验证版本变化（`UnverifiedVersionChange`，必须经用户确认才建立新本机基线）、更新不完整、已汉化及未知外部修改七种状态。
4. **套件 D — 四层模型与接口核验套件**
   - 基于本机回环模拟服务验证：① 远程明文 `http://` 在建连前即被拦截，仅放行公网 `https://` 与合规本机回环字面量；② OpenAI、Anthropic 与 Gemini 三协议默认拦截 3xx 重定向且绝不跨源转发鉴权头，并对跳转地址与上游错误回显脱敏；③ L0 模型列表严格拦截返回 HTTP 200 的 HTML 登录页、错误 JSON 与超限/截断响应体；④ Claude 命中提示词缓存（Prompt Cache）时按总输入 Token 口径准确核算；⑤ L1–L3 协议特征、三档长上下文海捞针、三态统计结论、请求预算确认、中途取消与密钥清空零残留全链路闭合。
5. **套件 E — 桌面端与命令行工具全生命周期套件**
   - 验证：① 多源故障切换、`Range` 断点续传、SHA-256 摘要不匹配拦截与跨源重定向白名单；② 便携包首次安装、升级换代与自动恢复衔接；③ 独立 CLI 安装、升级、未提交 WAL 恢复与共享用户 `PATH` 引用计数；④ 目标目录尚不存在时的双进程并发安装抢锁，以及系统安装器退出状态丢失后的重启实际版本核查；⑤ L1–L4 分级卸载只读预览与执行（默认 L1+L2 100% 保留 L4 用户配置与会话历史，拦截重解析点越界删除，勾选 L4 强制二次确认）；⑥ 两代便携目录切换空窗期崩溃恢复；⑦ 清单摘要与安装包哈希信任分离防护。

## 测试代码分布

- **套件 A、B 与三端汉化/门户集成回归**：[codex_localization.rs](../crates/workbench/tests/codex_localization.rs) · [suite_a_claude_antigravity.rs](../crates/workbench/tests/suite_a_claude_antigravity.rs) · [suite_f_portal_and_claude_portable.rs](../crates/workbench/tests/suite_f_portal_and_claude_portable.rs) · [antigravity_app_windows.rs](../crates/workbench/tests/antigravity_app_windows.rs)
- **套件 C 状态机、WAL 与跨进程锁回归**：[electron-state/src/tests.rs](../crates/engines/electron-state/src/tests.rs) · [multiprocess_lock.rs](../crates/engines/electron-state/tests/multiprocess_lock.rs) · [tx-engine/src/journal.rs](../crates/foundation/tx-engine/src/journal.rs) · [tx-engine/src/shared_state.rs](../crates/foundation/tx-engine/src/shared_state.rs)
- **套件 D 模型核验与真实 WebView 回归**：[verifier/src/lib.rs](../crates/engines/verifier/src/lib.rs) · [verifier/tests/evidence.rs](../crates/engines/verifier/tests/evidence.rs) · [deep_verification_webview.rs](../src-tauri/tests/deep_verification_webview.rs) · [macos_verification_webview.rs](../src-tauri/tests/macos_verification_webview.rs)
- **套件 E 安装、更新、回退快照与分级卸载回归**：[suite_e_offline.rs](../crates/engines/installer/tests/suite_e_offline.rs) · [suite_e_network.rs](../crates/engines/installer/tests/suite_e_network.rs) · [suite_e_lifecycle.rs](../crates/workbench/tests/suite_e_lifecycle.rs) · [downgrade_snapshots.rs](../crates/workbench/tests/downgrade_snapshots.rs) · [suite_g_i18n_hot_update.rs](../crates/workbench/tests/suite_g_i18n_hot_update.rs)
- **桌面 IPC 契约、发行配置与门户交互测试**：[src-tauri/tests/](../src-tauri/tests) · [audit_store.rs](../crates/workbench/src/audit_store.rs)
- **Node 专项与跨平台打包校验脚本**：[scripts/test-privacy.mjs](../scripts/test-privacy.mjs) · [scripts/test-regional-packs.mjs](../scripts/test-regional-packs.mjs) · [scripts/test-compatibility.mjs](../scripts/test-compatibility.mjs) · [scripts/test-mirror-kit.mjs](../scripts/test-mirror-kit.mjs) · [scripts/test-macos-bundle.mjs](../scripts/test-macos-bundle.mjs) · [tests/macos-acceptance/](../tests/macos-acceptance)

## 安装包体积与完整性

在仓库根目录用项目脚本打包。先安装锁定依赖。默认配置不设置 `CCA_FLAVOR_CONFIG`。定制配置指向本机格式 1 文件的绝对路径，保留它引用的资源。各配置用独立的 `CARGO_TARGET_DIR`，同一目录内不要并发打包。以下为默认配置的复验命令，实际定制配置如需注册门户协议，在 `--ci` 之前加 `--config src-tauri/tauri.portal.conf.json`。入口会检查协议选择，macOS 保持平台自身的配置。

```sh
# Windows，需两种架构的 MSVC 工具链
npm run tauri:build -- --target x86_64-pc-windows-msvc --bundles nsis,msi --ci -- --locked
npm run tauri:build -- --target aarch64-pc-windows-msvc --bundles nsis,msi --ci -- --locked

# Linux x64，在原生文件系统中检出，保留源文件权限
(umask 077 && npm run tauri:build -- --bundles deb,rpm,appimage --ci -- --locked)
```

1. Windows 的构建钩子自动准备双架构启动器和配置启用的模块，输出到 `<target-dir>/<triple>/cca-native`。分步构建时，准备原生载荷、编译和封装须使用同一配置。若旧 `release` 目录残留 `codex_sidebar_native.dll`，换用全新目标目录后重建。不要把手工构建的 DLL 放到 MSI 主程序旁。封装前核对日志中的前端资源数量。若提示资源损坏，请在新目标目录重建前端与主程序。
2. Linux 的未签名 x64 AppImage 可使用 Python 3.9 及以上、`unsquashfs` 和指定摘要的 Tauri 缓存插件复验并压缩。检查 `AppImage verified` 日志和文件长度，记录原包保留原因。签名或更新构建保留原打包路径。用 [Linux 成品检查](../scripts/verify-linux-package-modes.py) 核对三种包的内部类型、模式、图标、桌面入口及协议，并核对 AppImage 的 WebKit 辅助文件，再做[挂载和桌面检查](../scripts/check-linux-desktop.py)。
3. Linux 分步构建时，确认主程序和 AppImage 所需的 WebKitGTK 4.1 组件来自同一架构与依赖目录。若使用系统以外的构建根目录，按实际环境设置 `PKG_CONFIG_SYSROOT_DIR` 或在封装时通过 `LD_LIBRARY_PATH` 解析系统缺少的库。优先使用系统已安装的库，逐项核对组件及版权文件。不要混用不同根目录的同名库和子进程。复制构建输入时保留权限。
4. 封装中断后若提示 Linux 包类型错误，请在新的 `CARGO_TARGET_DIR` 编译，再封装。不要直接改写二进制标记。真实启动复验应覆盖只读挂载点的 `AppRun`、DEB 安装后的桌面入口和 RPM 对应平台的安装入口。检查窗口中是否确实出现三个客户端，不能以文件列表或进程存活代替。
5. 记录配置类型、目标架构、格式、签名状态、文件长度、SHA-256 及同条件的差值。分别核对安装内容与分发包体积。复现记录见[Linux 启动复验](acceptance/linux-packaging-636d2c8.md)和[双配置体积报告](acceptance/package-size-e7614af.md)。`npm run test:privacy` 包含目录隔离、模板一致性、Windows 资源核验和 AppImage 保护测试，其中 Python 用例仅在 Linux 执行。

## Fedora 45 隔离安装与桌面验收

[复验记录](acceptance/fedora-rpm-2eaad10.md)和[逐项结果](acceptance/fedora-rpm-2eaad10.json)对应 x86_64 的两份本地 RPM。通过解包测试后仍须真实安装。每次安装前核对 SHA-256、包名、版本和架构。仅在专用测试客体内运行以下命令。

### 准备客体

1. 将测试虚拟磁盘放在构建目录之外。例如 WSL 2 使用独立发行版名和专用目录。新建时按 [WSL 导入说明](https://learn.microsoft.com/en-us/windows/wsl/use-custom-distro)导入已核验 Fedora 签名与摘要的镜像。不要注销或覆盖其他同名客体。不要将宿主的账户或配置目录共享给测试用户。WSL 内的 `/etc/wsl.conf` 可在 `[automount]` 下设置 `enabled=false`，在 `[interop]` 下设置 `enabled=false` 和 `appendWindowsPath=false`。重启该测试客体使设置生效。
2. 使用 Fedora 自身的受信仓库安装工具。示例在新建的独立 Fedora 45 中执行。保留系统默认的仓库签名检查。首次安装建议使用全新的测试目录。按需要准备 Xvfb、Weston、D-Bus、AT-SPI、GNOME Keyring、GIO、字体和软件渲染依赖。

```sh
dnf install xorg-x11-server-Xvfb xorg-x11-xauth weston dbus-daemon dbus-tools \
  python3-dbus python3-gobject at-spi2-core gobject-introspection gawk \
  xdg-utils xdg-dbus-proxy desktop-file-utils mesa-dri-drivers libglvnd-gles \
  google-noto-sans-cjk-vf-fonts gnome-keyring bubblewrap libX11 glib2
id ccaqa >/dev/null 2>&1 || useradd --create-home --shell /bin/bash ccaqa
```

3. 将 [Fedora 验收脚本](../tests/linux-acceptance/)放到客体的 `/opt/cca-qa`，脚本目录由 root 管理，普通用户可读、不可写。把两份已核验 RPM 分别命名为 `default.rpm`、`configured.rpm`，放到 root 专用的 `/var/lib/cca-acceptance`。不要让两份同名、同版本的包互相覆盖。首次运行前确认客体未安装 CCA-App-Manager，且两种协议均未关联。不要把本地未签名包当作发行包。
4. 对应本次定制策略的账户门户测试只需要包含 `flavorId` 和 `portalId` 两个公开标识的 JSON 对象，后者来自 `clientPortal.portalId`。通过标准输入传递，或放在仅 root 可读的 `/run/cca-acceptance/ids.json`。不传配置正文、URL、API Key 或令牌。客体重启后重新提供标识。只有实际启用对应入口的定制配置才能使用以下两项门户测试。

### 分配置执行

用 root 在专用客体中运行下面的 Bash 流程。先执行默认包，确认卸载完成后再运行定制包。若中途失败，保留现场，检查日志并确认对应安装记录后再处理。不要据此卸载日常系统的同名程序。

```bash
set -euo pipefail
cd /var/lib/cca-acceptance
track=default  # 第二轮改用 configured
rpm="./$track.rpm"
if rpm -q cca-app-manager >/dev/null; then exit 1; fi
rpm -qp --qf '%{NAME} %{VERSION}-%{RELEASE} %{ARCH}\n' "$rpm"
dnf install "$rpm"
rpm -V cca-app-manager
rpm -Vp "$rpm"
rpm -ql cca-app-manager >"$track.paths"
desktop-file-validate /usr/share/applications/CCA-App-Manager.desktop
probe=/opt/cca-qa/check-fedora-rpm.sh
for backend in x11 wayland; do
  for scenario in cold forward vault-lock vault-reconnect vault-in-place vault-local; do
    timeout 215 bash "$probe" "$track" "$backend" "$scenario"
  done
  if [[ "$track" == configured ]]; then
    for client in codex claude; do
      timeout 215 bash "$probe" "$track" "$backend" "portal-$client" \
        </run/cca-acceptance/ids.json
    done
  fi
done
rpm -V cca-app-manager
dnf remove --no-autoremove cca-app-manager
if rpm -q cca-app-manager >/dev/null; then exit 1; fi
while IFS= read -r path; do
  [[ ! -e "$path" && ! -L "$path" ]]
done <"$track.paths"
```

最后用干净的普通用户会话查询 `gio mime x-scheme-handler/cca` 和 `gio mime x-scheme-handler/cca-portal`，核对卸载后关联回到安装前状态。保留 DNF 事务号、文件权限、每个场景的结果和错误输出。启动脚本只验证已安装程序，没有自动安装、卸载或修改宿主的步骤。每个场景必须正常退出并输出对应配置、后端、用例和 `passed=true`。

[桌面探针](../tests/linux-acceptance/rpm-desktop.py)验证桌面入口与窗口内容。[凭据库测试](../tests/linux-acceptance/rpm_vault.py)仅操作私有临时目录中的合成测试资料。普通重启与 D-Bus 重新激活各自验证服务进程归属。若会话出现非预期的进程更换，必须先检查服务日志。桌面运行于专用用户、单独的显示服务、会话总线和离线网络命名空间，并启用 `hidepid=2`。测试不会确认切线或访问真实账户。

`vault-in-place` 保持原管理器和 GNOME 密钥环进程不变，先取消提示，再向同一测试集合的系统提示输入当次合成值。探针只允许隔离环境中 GCR 提示程序的唯一可见且启用的输入控件。隐藏确认控件也可能响应输入，不能用输入长度判定解锁。须检查原服务中的集合已解锁、提示已关闭且没有本地回退。

在 Linux 检出目录执行 `python3 tests/linux-acceptance/check-bus-fallback.py`，区分没有提供者与服务激活出错。执行 `python3 scripts/check-linux-desktop.py <AppImage 路径>`，使用测试会话验证四槽并发读写及回收。另用安装了 python3-dbus 和 python3-gi 的解释器执行 `python3 -B tests/linux-acceptance/check-service-order.py`，验证属性调用的接口、调用方一致性、拒绝和服务换主。见[接管与时序复验](acceptance/windows-keyring-ffa0667.md)及[首次故障分析](acceptance/windows-keyring-3503ae3.md)。


## 跨平台打包与可信发布流水线

正式发布由 [.github/workflows/release.yml](../.github/workflows/release.yml) 承载，严格执行以下交付约束：

1. **手动触发与提交锁定**：仅允许通过 `workflow_dispatch` 手动传入已存在的版本标签（`release_tag`）与经人工批准的 40 位完整提交哈希（`approved_commit`）。流水线在构建前与汇总发布前两次核对标签指向的 `HEAD` 与 `approved_commit` 完全一致。
2. **预发布双发行配置全检**：在 Ubuntu、Windows 与 macOS 三平台上先通过前端构建、隐私测试、原生构建脚本单测、`cargo fmt`、双配置 `clippy -D warnings`、全工作区测试及锁定发行契约测试，任一失败立即阻断打包。
3. **五目标跨平台产物矩阵**：
   - `windows-x64`（`x86_64-pc-windows-msvc`）：NSIS `.exe` 与 MSI 安装包（内嵌 `x64` + `ARM64` 双架构原生辅助载荷）；
   - `windows-arm64`（`aarch64-pc-windows-msvc`）：NSIS `.exe` 与 MSI 安装包（内嵌 `x64` + `ARM64` 双架构原生辅助载荷）；
   - `macos-arm64`（`aarch64-apple-darwin`）：Apple Silicon DMG 磁盘映像（构建后经 `check-macos-bundle.mjs` 只读挂载复验架构与包结构）；
   - `macos-x64`（`x86_64-apple-darwin`）：Intel DMG 磁盘映像（构建后经只读挂载复验架构与包结构）；
   - `linux-x64`（`x86_64-unknown-linux-gnu`）：DEB、RPM 与 AppImage（在 `umask 077` 外壳下构建并经 `verify-linux-package-modes.py` 校验 `022` 包内权限与桌面协议）。
4. **摘要清单、SLSA 溯源与草稿门禁**：发布任务在隔离目录汇总五目标产物，生成按文件名排序的 `SHA256SUMS.txt`，调用 `actions/attest-build-provenance` 签发 SLSA 构建来源证明，并固定以 `draft: true` 生成 GitHub Release 草稿，由维护者人工复核并单独确认后方可公开。
