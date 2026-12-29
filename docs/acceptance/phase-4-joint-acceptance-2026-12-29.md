# CCA-App-Manager Phase 0 至 Phase 4 联合验收

本轮以 [架构审查蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md) 的第 3 至 6 章验收。起点为 `015a10e`，执行分支为 `codex/refactor-architecture-2026-12-26`。本记录区分源码与本机实测、旧版样本回放和需要平台现场签收的项目。未启动发布流程、未推送任何分支或标签、未签发兼容快照。

## 本地基线和验收索引

| 阶段 | 关键提交和完整核对记录 |
|---|---|
| Phase 0 | `2f73fd8` 原样冻结，`6b77e13` 单独合流 `53f57e2`，`38a9989` 基线修复。[同改区间、红线夹具及完整提交链](refactor-architecture-2026-12-26.md) |
| Phase 1 | `0a744e7` [组合事务](refactor-phase1-2026-12-27.md)，`95e5295` [交叉复核](phase-0-1-cross-review-2026-12-27.md)，`8096687` [并行成果联合验收](phase-1-joint-acceptance-2026-12-28.md) |
| Phase 2 | `84e3ecc` [五版目录、否决与回退](phase-2-acceptance-2026-12-28.md) |
| Phase 2.1 | `6e4b7e4` [应用和包版本治理](phase-2-1-version-governance-2026-12-28.md)，`d359ba1` [审查修复](phase-2-1-agy-review-2026-12-28.md) |
| Phase 3 | `7c5d3e2` [语义适配、预探测和实包样本](phase-3-acceptance-2026-12-28.md)，`015a10e` [复核与回放](phase-3-agy-review-2026-12-28.md) |
| Phase 4 平台、性能与迁移 | `5be207a` 平台与存储，`c22faf8` 审计与模型索引，`16df7b4` 调用方迁移 |
| Phase 4 清退与复核 | `ffda4aa` 单独退役旧路径，`240fe61` 补齐挂载副本，`4559c84` 优化版本清单，`1dc30d5` [逐条投影与还原证据](phase-4-windows-fixtures.json) |

## 第 3 至 6 章核对表

表内的 Rust 模块相对各 crate 的 `src`。具体归档、锁和 IPC 迁移分支见[逐项核销记录](phase-4-branches-2026-12-29.md)。早期阶段的同改文件、故障重放、性能口径与全部子提交见上表的原始记录。

| 条款 | 实现与保留条件 | 测试与证据 |
|---|---|---|
| 3.1 | `asar-core/overlay.rs`、`workbench/coordinator/composition.rs`、`electron-state/tx/archive.rs`，原版、组合视图、独立副包和三态执行 | `crates/workbench/tests/support/composition_matrix.rs`、`codex_localization.rs`、`suite_a_claude_antigravity.rs`、Phase 1 双序组合回放 |
| 3.2 | 三端语义入口、`archive_guard`、`compatibility/probe.rs`、`ProbeStatus.tsx`。未知构建不限制跨度。完整性、字节码和 SRI 仅对实际改写项生效，前端按实例显示 L0/L1/L2 | [Phase 3 十类变异](phase-3-acceptance-2026-12-28.md)、`reconcile_tests.rs`、`scripts/test-codex-renderer.mjs`、`test-claude-portal.cjs` 和真实浏览器 DOM |
| 3.3 | `mirror-kit`、`installer_trust.rs`、`download`、`coordinator/downgrade`。区分应用版本、包修订、来源与副本。1.5 GB 缓存及配置、数据库一致性回退 | `test-mirror-kit.mjs`、`downgrade_snapshots.rs` 和 Phase 2.1 同版包与旧管理器兼容记录 |
| 3.4 | `connections/switch`、`vault.rs`、`antigravity_portal.rs`、三端门户和 `portal-main-helpers.cjs`。同代线路、主组优先、失配阻断外发和可恢复界面 | `vault/tests.rs`、`antigravity_restore_projection.rs`、`test-antigravity-portal.cjs`、`test-codex-route-switch.cjs` |
| 3.5 | `endpoint-policy`、`http-transport`、`verifier`、`verification.rs`。本机回环、省略默认端口、跨源换钥、同源重定向与显式取模型 | `connections_ipc.rs`、`m24_verify_network.rs`、`deep-verification.test.jsx`、`deep_verification_webview.rs` |
| 3.6 | `tx-engine/shared_state.rs`、`path_guard.rs`、`process_guard`、`installer/uninstall.rs`。绑定物理实例、有序锁、进程身份与卸载级别 | `multiprocess_lock.rs`、`lifecycle_ipc.rs`、`uninstall.test.jsx`、`test-deep-clean-edge.mjs` |
| 3.7 | `manager_update.rs`、`manager_update/tickets.rs`、`operation_guard.rs`、`portal.rs`。按管理器编译目标选更新包，交接前复核路径、摘要、完成与退出条件 | 更新器单测、`test-macos-bundle.mjs` 及 [Mac 现场步骤](macos-handoff-2026-12-18.md#phase-4-联合复验) |
| 4.1 编译、文件和目录 | 条件编译、链接与占用保护、暂存目录身份和原子发布。Linux 插件使用受持有的目录句柄，实际路径在提取前后复核 | `coordinator/antigravity_plugin.rs` 的并发安装、祖先链接和失败清理测试，`fs-guard` 与 `tx-engine` |
| 4.1 进程、卸载、多锁和审计 | `process_guard/{ticket,linux,connection_cli}.rs`、`coordinator/mutation.rs`、`deep_clean`、`audit_store`，保留 PID 复用保护、取消与 L4 二次确认 | `client-controls.test.jsx`、`uninstall.test.jsx`、`audit_store/tests/rotation.rs`、跨进程崩溃重放 |
| 4.2 归档、插件和语言 | `composition.rs` 的原版视图、`compatibility/reconcile.rs` 的自定义词库重放、安装原生插件前的主程序 ABI 复核 | `compatibility/reconcile_tests.rs`、`subscription_from_dual_archive_keeps_live_portal`、`codex_m2_1.rs` |
| 4.2 否决与预探测 | `compatibility_feed.rs`、`compatibility/policy.rs`、`compatibility/probe.rs`。全命中否决保留、按修订锁存到期、实例和文件身份分开 | Phase 2 时钟、掉线与快照回退测试，Phase 3 分级、歧义和版本变化回归 |
| 4.3 线路、配置和历史 | `connections/history`、`connections/switch/official_return.rs`、`claude_history.rs`、`coordinator/connections`。仅还原受管项，保留新增 TOML、MCP 和 OAuth。SQLite、JSONL、会话桶和通知继续受同一操作约束 | `connections_ipc.rs`、`gateway_refresh`、`connection_import_cases.rs` 及 Phase 0、1 跨会话恢复记录 |
| 4.3 门户与回环 | `portal-main-helpers.cjs`、`models.cjs`、`codex-sidebar-native` 和三端适配器。模型目录索引只作用于展示，未对凭据顺序排序。原生函数地址和编译配置可复用，密钥不缓存 | 三端门户、订阅、路由、真实 DOM 与 `test-sidebar-status-pointer.mjs` |
| 4.4 更新器、运行时、镜像和商店 | `manager_update`、`coordinator/claude_runtime`、`store_upgrade.rs`、镜像脚本。保留按轨道修复、校验后交接、旧目录保护与取消路径 | `test-claude-runtime-mirror.mjs`、`test-mirror-kit.mjs`、`macos_bundle_payload_verifies_both_architectures_before_publication_without_launching` |
| 4.4 体验和可观察性 | `useClientCompatibility.ts`、`App.tsx`、`useDesktopShortcuts.ts`、`audit_actions.json`、`diagnostics.rs`、`config_health.rs`，两个布局保留 ⌘/Ctrl+6，旧动作只在读取时归一 | `workbench.test.jsx`、`client-controls.test.jsx`、`diagnostics_only_allow_known_ledger_tokens`、`services_do_not_hide_old_installation_markers` |
| 5.1 | `adapter-shared`、`binary-inspect`、共享门户助手、`ClientDriver`、`StorePortablePublisher`、`ProcessCloseController` 和能力描述符 | Phase 1 逐分支对照、`test-native-builds.mjs`、`client-controls.test.jsx` |
| 5.2 | 受管站点、分组、镜像重试、主程序、MSIX、架构、UA 和活动数据库按编译策略或实际元数据解析。登记与商店扫描补齐系统目录 | `test-privacy.mjs`、`build_flavor.rs`、`platform_signature/store.rs`、`installer_trust.rs`、`test-mirror-kit.mjs` 和历史数据库测试 |
| 5.3 | `audit_store/index.rs`、`scan_cache/persistent.rs`、`private_store.rs`、`portal_patch.rs`、`models.cjs`，包括档案失效、分块与外部树独立缓存及主进程候选定位 | `audit_profile.rs`、`scan_profile.rs`、扫描缓存重启、破损、同大小替换和原生读取夹具 |
| 5.4 | 先迁移测试、导入区块、还原命令及冲突解决，保留活跃命令、CLI 和历史读端，再单独清退 | [旧代码核销](phase-4-branches-2026-12-29.md)、`ipc_contract.rs` 和 `src/shared/ipc/generated.ts` |
| 6.0 与阶段退出 | 各阶段冻结点见上表。按实际调用方核对差异，分别保留三端打包方式与可逆性，先跑消费迁移再单独清理 | 各阶段门禁、旧代码去向、静态红线、五版样本及下方验证记录 |

## 八条兼容性红线

- R1 保留原始字节派生目录与 `root_id`。R2 日志映射只在内存中归一，历史动作不重写。
- R3 继续读取 v1 暂存记录，未结算事务阻止 GC。R4 备份格式仍为 v1，意图体积上限和旧字段默认值保持不变。
- R5 原版恢复和旧标记校验先于旧侧栏重新安装。R6 还原按受管字段执行，保留新增用户配置。
- R7 同代绑定、组顺序、拒绝回落与保留自救界面继续由路由和凭据测试核对。R8 读取、预览、扫描和预探测不预建锁、缓存或凭据文件。扫描摘要的保存使用独立命令。

## 清退前的验证

`5be207a` 引入双架构构建与投递、Unix 私有存储、Linux 桌面路径与进程处理。`c22faf8` 加入审计索引与动作映射，收窄 Claude 安装时读取的主进程候选。`16df7b4` 迁移归档、IPC 与界面测试消费者。这三次提交一起完成切换。此时旧入口仍保留，便于核实前后行为。

| 环境 | 清退前记录 |
|---|---|
| Windows x64 | 九道门禁均已通过。Node 主套件 483，前端 832，真实浏览器 12 组。Rust 工作区 1,330 通过、47 个既有忽略。对照上轮 1,317 个通过项，逐项保留。第九道 32、44、3 项通过，1 个原有的在线签名源测试未启用。 |
| Ubuntu x64，WSL | 九道门禁均已通过。工作区 1,263 通过、32 个既有忽略，第九道共 78 通过。使用独立目录、临时账户数据、实际 GTK 与 WebKitGTK 库和 Chrome for Testing。 |
| Windows WebView2 | 单独用 `tauri/custom-protocol` 运行 `windows_verification_uses_native_budget_confirmation_and_report`，数字回环和 `CCA_TEST_WEBVIEW_LOCALHOST=1` 均通过，沿用相同确认、计数、进度和报告断言。 |
| 交叉编译 | Windows ARM64 定制工作区、macOS ARM64 和 Intel 工作区（含 WKWebView 验收代码）通过检查。Linux ARM64 的工作台、启动器与原生插件通过检查，未验证 ARM64 Linux GUI 链接。 |

在 Linux 复现并处理了进程有效 UID 类型不符、人工确认被刷新条件挡住、D-Bus 对象路径与单实例插件不一致，以及插件暂存目录被通用链接检查拒绝的问题。Windows 独立适配器编译补全 `windows-sys` 所需特性。迁移后测试发现同一恢复事务会同时记录语言冲突和还原；现在分别核对两条记录。原生载荷选择夹具现先证明未授权根会被拒绝，再只授权该临时目录。并行复跑时有一次 Windows 链接器遇到尚未退出的测试程序，待其退出后重跑通过。所有修复均保留原验证要求。

## 性能测量

使用 `015a10e` 作为对照，两个源码目录用相同的 Release 配置构建。结果针对本机和合成负载。后台编译会改变绝对值，数据不作为其他设备的延迟保证。

| 路径 | 原版 | Phase 4 | 口径 |
|---|---:|---:|---|
| Windows 没有备份 | 86.35 ms | 78.48 ms | 三个 16 MiB 客户端，完整扫描 |
| Windows 有活动备份 | 315.34 ms | 290.19 ms | 包括确认备份状态 |
| Windows 手动刷新 | 90.31 ms | 73.62 ms | 先做一次扫描再刷新 |
| Windows 有活动备份的首条预览 | 75.64 ms | 63.16 ms | 只到首个展示回调 |
| Windows 审计追加 | 50.15 / 42.09 ms | 9.66 / 11.98 ms | 两个相反次序对照，每轮预写 3 段共 15,000 行，排除首次建索引后的 21 次写入中位数 |
| Linux 重开进程读取文件摘要 | 480.50 ms | 0.36 ms | 调试构建，3 个 16 MiB 文件，分别未保存和已保存缓存，各 5 个新进程取中位数。另核对相同长度改写后摘要变化 |

初测发现 Windows 没有备份时的总时长上升，随后把三个客户端版本清单分开并行读取，同一次清单内复用相同路径的比较键。复测按旧、新、新、旧、新、旧、旧、新运行 `scan_profile`，每类每版 20 个样本取中位数。扫描不复用写入授权。审计使用 `audit_profile`，首次写仍完整读取历史，两个顺序下新版首次分别为 57.01 和 70.91 ms，旧版为 60.76 和 46.20 ms。改进集中于后续追加。

在不接触实际凭据的内存夹具中，`synchronous_gateway_read_binds_the_fixture_without_mutating_the_store` 验证了解码、代次校验、成功取值和没有写操作。首次 0.226 ms，101 次样本的中位数 0.055 ms、P95 0.203 ms。没有测量真实桌面宿主首次 N-API 取钥。该项小于 1 ms 的实机目标仍待验证。

## 清退前的本地构建和体积

以下是清退前的本地工程测量，不提供发行包。两种 Windows 定制管理器均由真实 MSVC 工具链生成。对编译输出按 PE 机器类型、文件长度和完整字节复核，每个管理器各有一份 x64 插件、一份 ARM64 插件以及两种架构各一份启动器。x64 两份载荷合计 9,235,968 字节，ARM64 两份合计 8,478,720 字节。后者是额外嵌入的原始字节，不等于压缩安装包的增量。

| 平台和配置 | 包大小 | 边界 |
|---|---|---|
| Windows x64 默认 | NSIS 9.02 MiB，MSI 12.99 MiB | 两种格式都低于 15 MiB，未包含定制的账户插件。 |
| Windows x64 定制 | NSIS 14.13 MiB，MSI 20.39 MiB | NSIS 在原定范围内。独立试验 WiX 高压缩后 MSI 15.96 MiB，仍超出目标，未改默认安装配置。 |
| Windows ARM64 定制 | NSIS 13.31 MiB，MSI 19.75 MiB | 两种格式均已生成，尚需设备上运行。 |
| Linux x64 默认 | DEB 13.38 MiB，RPM 13.39 MiB，AppImage 87.49 MiB | `verify-linux-package-modes.py` 核对了目录、可执行文件、图标、桌面入口和协议。携带桌面运行库的 AppImage 超出原预算。 |

保留了 Windows MSI 与 Linux AppImage 的安装能力及平台依赖，体积仍需单独处理。没有改变版本号、取消校验或触发发布。

## 实包投影和原件核对

使用与 [Phase 3 复核](phase-3-agy-review-2026-12-28.md) 相同的 15 个 Windows 原件。独立临时目录只运行 CCA-App-Manager 的测试程序，未启动上游客户端。矩阵运行期间首次未选繁体编译特性，首项简体通过后在繁体处明确报错。按原有回放命令启用该特性后，重新跑完整矩阵。

```sh
cargo run --release --locked -p workbench --features traditional --example phase3_matrix -- ./target/phase3-fixtures
```

| 客户端 | 应用版本 | 结果 |
|---|---|---|
| Antigravity | 2.41.1、2.41.3、2.42.0、2.43.0、2.43.1 | 15 轮。保留纯归档改写，核对门户双入口与 EXE 不变 |
| Claude | 19.39161.1、19.39161.7、19.56994.1、20.3155.1、20.3155.2 | 15 轮。主包和存在的副包分别核对，宿主完整性槽匹配 |
| Codex | 26.1209.32027、26.1212.21740、26.1212.32238、26.1212.42035、26.1215.22330 | 15 轮。核对主包、宿主、WebView 和原件恢复 |

每个版本的生产签名基线均为 `VerifiedOfficialBaseline`。每个区域核对虚拟归档头与实际归档头相同，逐个比较替换和新增条目的字节，回读完整性并精确还原，对照原版文件和外置树。45 轮中的主包修改数、原件和宿主哈希全部与 [上轮记录](phase-3-agy-windows-fixtures.json) 相符。

两次执行的组合头摘要均有变动。三端注入的共享助手加入产品线索引，Claude 模型路由预存产品类型，Antigravity 路由还含本次隔离目录。旧版本的组合头不能当成本次输入的预期值。新版每次均先生成本次实际输入对应的内存投影，再进行文件级比较。[逐轮结果](phase-4-windows-fixtures.json)只保存版本、区域、基线、计数和摘要。

## 复验命令

以下顺序分别应用于默认配置和设置 `CCA_FLAVOR_CONFIG` 的定制配置。工作区每个平台先执行 `npm ci`。浏览器和 Claude 运行时样本准备见 [macOS 交接](macos-handoff-2026-12-18.md#phase-4-联合复验)。Windows 构建按目标三元组选择同一编译策略下的真实原生载荷。回放测试未签发任何兼容源数据。

```sh
npm run build
npm run test:privacy
npm run test:dom-edge
node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings
cargo test --workspace --locked --no-fail-fast
cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract
```

## 清退后的联合门禁

代码与测试提交为 `1dc30d5`，最后的里程碑只增加和修订文档。Windows 为 x64 宿主，定制使用工作区外的构建配置。Linux 是 Ubuntu x64 WSL，定制使用仓库的 `src-tauri/tests/fixtures/portal-locked.json`。两端分别执行了 `npm ci`。下表每列按上面的命令顺序记录，计数均为真实运行结果。Rust 两行中斜线前为通过数，斜线后为原有的显式忽略数。四列均为零失败。

| 门禁 | Windows 默认 | Windows 定制 | Linux 默认 | Linux 定制 |
|---|---|---|---|---|
| 1 前端构建 | 通过 | 通过 | 通过 | 通过 |
| 2 隐私、门户及界面 | Node 主套件 483，Vitest 833 | Node 主套件 483，Vitest 833 | Node 主套件 482，Vitest 833 | Node 主套件 482，Vitest 833 |
| 3 真实浏览器 DOM | 12 组 | 12 组 | 12 组 | 12 组 |
| 4 独立脚本 | 4 | 4 | 4 | 4 |
| 5 Rust 格式 | 通过 | 通过 | 通过 | 通过 |
| 6 工作区全部目标检查 | 通过 | 通过 | 通过 | 通过 |
| 7 Clippy 拒绝告警 | 通过 | 通过 | 通过 | 通过 |
| 8 Rust 工作区 | 1,333 / 47 | 1,338 / 48 | 1,266 / 32 | 1,271 / 32 |
| 9 配置、连接、IPC 契约 | 79 / 1 | 84 / 1 | 78 / 0 | 83 / 0 |

- 第二道含 8 项词库预检。macOS 脚本在 Windows 通过 16、跳过 4，在 Linux 通过 17、跳过 3。Linux 的 Node 主套件另有 1 个平台条件跳过。全部前端用例在 30 个文件内。第四道通过真实受限镜像获取测试运行时，拒绝对照请求并复验离线修复及幂等重扫。
- 第九道是第八道中指定套件的独立复跑，不能把通过数相加。Windows 的在线签名源用例保持原条件。对照 `015a10e` 默认配置的 1,317 个 Rust 通过项，两种 Windows 构建均没有丢项。默认忽略清单完全一致。定制构建多出的 1 项来自原有 `local_portal_webview.rs` 的编译开关。没有新增 `ignore` 或跳过标记。
- 额外执行 TypeScript 两项未使用检查，零告警。按声明和引用复查未发现孤立的前端导出。CSS 中非字面量命中的 `custom-select--sm` 由 `Select.tsx` 动态生成。Windows 构建脚本和 macOS 检查脚本补充运行共 10 项通过、3 个平台条件跳过。静态核对工作流仍只允许手动触发，权限未扩大，没有运行该工作流。
- 清退后分别通过 `aarch64-pc-windows-msvc` 定制配置工作区、`aarch64-apple-darwin` 和 `x86_64-apple-darwin` 带 WKWebView 验收目标的工作区交叉检查。另通过 `aarch64-unknown-linux-gnu` 下的工作台、原生插件、独立启动器及其依赖检查。没有用 Linux x64 的图形库代替 ARM64 库链接。
- npm 报告了 esbuild 安装脚本许可提示，Vite 报告主资源大于 500 kB。未改变阈值。编译配置仍会提示 Claude 原生菜单和托盘、Antigravity 桌面状态栏的实际支持边界。Windows ARM64 原生库链接时，MSVC 创建导入库和导出表的标准输出被 Rust 记作链接消息。以上均保留在命令记录中。

## 清退后的安装包复核

| 实测构建 | NSIS | MSI | DEB | RPM | AppImage |
|---|---:|---:|---:|---:|---:|
| Windows x64 定制 | 14.10 MiB | 20.41 MiB | — | — | — |
| Windows ARM64 定制 | 13.24 MiB | 19.77 MiB | — | — | — |
| Linux x64 默认 | — | — | 13.38 MiB | 13.38 MiB | 87.51 MiB |
| Linux x64 定制 | — | — | 13.55 MiB | 13.56 MiB | 87.66 MiB |

最终 x64 和 ARM64 管理器分别为 54,398,976、51,571,712 字节。ARM64 模块重建后重新链接了 x64 管理器。在打包前的两个管理器和打包目录中的两个管理器各验证了一遍 PE 机器类型和嵌入内容，四份载荷各出现一次且字节完全一致。下表按未压缩字节单列增量。

| 载荷架构 | 启动器 | 原生插件 | 合计 |
|---|---:|---:|---:|
| x64 | 264,704 | 8,985,600 | 9,250,304 |
| ARM64 | 247,296 | 8,245,248 | 8,492,544 |

Linux 两种配置的 DEB、RPM 和 AppImage 均重新运行权限校验，包含桌面入口、协议、图标、目录和可执行文件。定制配置另检查附加协议。RPM 用独立的用户数据库访问本地包。AppImage 在打包阶段使用实际安装的 GTK 运行库目录。

## 真机与交接边界

Windows 使用已有 SDK 和目录中校验过的 MSVC ARM64 工具，按编译目标分别准备两种载荷。主机补装 Rust 的 ARM64 Windows、Intel macOS 和 ARM64 Linux 目标。Linux 工具、图形依赖和测试数据放在独立的 Ubuntu 工作区。没有以临时用户目录启动原厂 Claude.app。编译门禁与受限环境能确认的行为以本记录为准。

- Windows WebView2 在默认与定制构建下分别通过数字回环和 localhost 两种完整预算确认及报告测试。另用 `portal-locked.json` 运行 `isolated_local_portal_windows` 通过。将最终四份目标载荷逐字节对齐到测试目录后，定制配置的第九道和两项回环 WebView2 再次通过。测试使用受控回环响应和隔离凭据。
- ARM64 Windows 尚需在设备上实际安装并交叉检查 x64 仿真宿主、ARM64 宿主、快捷方式、商店选择、原生模块加载和更新。真实 Antigravity 首次成功取钥耗时需在获授权的隔离设备上验证。
- Linux 仍需验证实际的 AppImage 挂载、受限进程目录、Wayland 激活和真实 Secret Service 解锁。WSL 的合成夹具、无界面浏览器与打包检查没有覆盖完整桌面交互。
- macOS 保留 Q30 的原验收口径。双架构交叉检查无法验证 WKWebView、AppKit 唤醒、真实 DMG 打开、离线运行时样本、系统钥匙串、签名及恢复。按 [Phase 4 交接](macos-handoff-2026-12-18.md#phase-4-联合复验)补充实机回执。
- 版本号仍为 `1.0.0`。锁文件仅新增 7 条已有依赖关系，603 个包的名称、版本、来源和校验值与 `015a10e` 一致。没有改动兼容数据发布开关。

本地源码和两套可运行环境的联合门禁通过。真机交互、实际取钥延迟和超预算的安装格式未签收，不能据此作出发布决定。
