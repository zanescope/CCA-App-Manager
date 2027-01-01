# CCA-App-Manager 0.1.0 验收记录

## 最新复核

2027-01-02。基线 `b3645ad`，修复提交 `0aa51d0`。[合流复核与安装包验收](merged-catalog-b3645ad.md)覆盖应用版本与安装包身份、缓存与目录原文、不同安装根、双配置构建及 Windows 与 Fedora 实装。Windows、Ubuntu WSL 各两套配置均通过 9/9。见[实装数据](merged-catalog-b3645ad.json)和[固定样本配对](dual-replay-0aa51d0.json)。

## 上轮接管与并发复核

2027-01-02。基线 `ffa0667`，修复提交 `ce17ba1`。[Windows 接管、卸载和 GNOME 时序复验](windows-keyring-ffa0667.md)在 `149793d` 完成合流，覆盖显式选择、同配置副本隔离、不同配置共存、带接管覆盖和卸载、快捷方式中断恢复及密钥环服务换主。Windows 和 Ubuntu WSL 双配置各 9/9。[验收证据](windows-keyring-ffa0667.json)含四组 Windows 实装和两组 Fedora 安装记录。

## 上轮 Windows 安装与密钥环复核

2027-01-01。基线 `3503ae3`，修复提交 `9ecf317`。[Windows 实装与 Linux 密钥环复验](windows-keyring-3503ae3.md)覆盖双配置 x64 NSIS 和 MSI、Fedora 安装与卸载、原地解锁及并发时序。Windows 和 Ubuntu WSL 双配置各 9/9。见[本轮证据](windows-keyring-3503ae3.json)。Windows ARM64 和 Mac 仍需另行实测。

## 上轮 Fedora 实装复核

2027-01-01。基线 `2eaad10`，隔离测试提交 `43ca648`。[Fedora 45 RPM 实装与 Windows 隔离方案](fedora-rpm-2eaad10.md)覆盖两个配置的 DNF 安装、桌面启动、密钥环恢复与卸载。24 个 RPM 场景、4 个 Fedora AppImage 场景和两项反例通过。Windows 与 Ubuntu 双配置各 9/9，8 次交叉检查通过。[证据清单](fedora-rpm-2eaad10.json)关联上轮同一批安装包。尚无 Windows 整机安装和 macOS 双架构实机结论。

## 上轮 Linux 启动复验

2027-01-01，以 `636d2c8` 为基线。[Linux 启动复验](linux-packaging-636d2c8.md)记录 `c77f1fc` 的修复、双配置九道门禁和 6 份重建成品。两份旧 AppImage 启动失败，旧默认 DEB 和 RPM 内部类型错误，停止使用这四份安装包。新 DEB 均在隔离环境安装、启动并卸载，AppImage 从只读挂载点运行，RPM 验证展开后的主程序。完整清单见[逐包证据](linux-packaging-636d2c8.json)。

## 上轮安装包体积复核

2026-12-31，以 `e7614af` 为起点。[安装包体积复核](package-size-e7614af.md)涵盖 `0203fa7` 的双架构目录隔离、MSI 和 AppImage 压缩，以及 `481a161` 的 Windows 前端资源校验。上轮两个 ARM64 主程序包含损坏的入口页，停止使用上轮 ARM64 安装包。本轮重建 14 份，按原 15 MiB 目标有 10 份达标，定制 MSI 和 AppImage 各两份超标。[逐包计量与摘要](package-sizes-e7614af.json)和[门禁结果](package-size-e7614af.md#门禁结果)分开记录。实机安装及正式分发尚未验收。

## 上轮双轨复核

2026-12-31，以 `43784c4` 为起点。[独立复核报告](dual-replay-review-43784c4.md)记录了配置冲突、错误回执、遗漏的磁盘断言与独立实包测试的修复。回放实现为 `797cbdb`，Codex 补充测试为 `f6f3f61`。Windows 默认和实际定制两轨各通过 45 组，按应用版本和语言配成 [45 对](dual-replay-797cbdb.json)。常规门禁、交叉检查、额外本机验证和[未结事项](dual-replay-review-43784c4.md#剩余验收清单)分别计数。

## 本轮范围

以 `7139a02` 为起点。原始 [228 项清单](independent-review-7139a02-scope.csv)、[控制流复现记录](independent-review-7139a02.md)及[重置前实包凭据](independent-review-7139a02-fixtures.json)保留为前置对照。首次双轨接入及其结果见[正式接入](#双轨实包回放正式接入)和[上轮 90 组回放](#双轨回放结果)。复跑请使用[最新命令](../TESTING.md#windows-实包双轨回放)。首次验收、[外部定制配置门禁](#外部定制配置复验)和[隔离副本回放](#实际外部配置的三端实包回放)单独保留。历史报告中的通过数、旧格式恢复条件和实机结果不计入本轮。

本轮按用户确认的范围仅使用格式 1。放弃旧管理器数据迁移，包括历史事务、安装标记和凭据记录。格式编号相同也须满足当前结构与身份要求。拒绝处理异常记录时保留原始资料。第三方应用版本、商店包号、来源、便携副本、协议版本与签名源修订号维持独立含义。请按[构建说明](../release-notes-v0.1.0.md)使用独立测试目录。

## 双轨实包回放正式接入

2026-12-30。以 `199ba04` 为起点，测试实现为 `4fcaa84`。今后使用[双轨命令](../TESTING.md#windows-实包双轨回放)，无需导出源码或应用隔离补丁。下文保留此前验收所用的示例命令和补丁，供核对历史记录。

### 误用复现与修复

旧版 `phase3_matrix` 在存在外部配置时仍会走示例规划。复现时给旧程序设置实际配置并传入空样本目录，程序进入了样本数量检查。新程序在读取样本前就拒绝该组合。

- [正式入口](../../scripts/replay-packages.mjs)要求明确指定 `default` 或 `configured`。默认轨必须没有 `CCA_FLAVOR_CONFIG`，定制轨必须提供真实配置。两个入口都不清空调用方的配置。通过实际命令验证了默认轨带外部配置、定制轨缺配置、示例程序在编译或运行时带配置均报错。
- [Tauri 测试桥接](../../src-tauri/tests/support/package_replay.rs)从生产构造函数取得已嵌入的桌面策略。回放前后分别核对输入路径、公开配置和账户策略。将两个测试程序与相反的运行环境配对，均在读取样本前以非零状态退出。定制轨另外核对真实宿主的架构、原生模块和图标，临时部署只写到本轮隔离目录。
- [共用回放逻辑](../../tests/package-replay/mod.rs)保留官方基线、备份、每条写入内容、主副包完整性、可执行文件、解包目录和还原摘要的检查。示例策略用作内存对照。默认轨验证仅有汉化层且无定制门户，定制轨验证三端的实际门户及其绑定。指定客户端时必须取得 15 条记录，整轨必须取得 45 条。
- [防误用测试](../../scripts/test-package-replay.mjs)已纳入 `npm run test:privacy`。零项执行、重复或缺失语言、版本或轨道混淆、错误的官方来源、同版原件不一致和无效的门户状态均不能通过。常规 `cargo test --workspace` 运行嵌入策略比对、策略变化反例、轨道与输入组合测试以及示例入口的保护检查。

### 旧分支与测试落点

| 原来入口 | 正式落点和验证方式 |
|---|---|
| [工作台示例](../../crates/workbench/examples/phase3_matrix.rs)的主包、配套包、签名验证和还原 | `tests/package-replay/mod.rs` 中的 `Matrix::verify`。复制受限样本，基线验证通过后才处理定制模块。逐语言核对备份清单版本、归属、签名、落盘字节、还原摘要和活动备份。 |
| 三端示例策略与原有安装条件 | `fixture_portal` 保留内存对照，`project` 显式区分默认汉化、真实门户和历史示例。旧示例保留单端与整批调用，遇外部配置直接报错。 |
| 隔离补丁的临时依赖导出及测试挂载 | `src-tauri` 的测试依赖与仅在测试时编译的命令子模块。复用工作区已有包，未向产品库增加公开接口，锁文件中的 603 个包版本不变。 |
| 原临时补丁的 `compiled_plugin`、`paired`、`check_installed` | 由正式测试取得配置与模块，共用规划代码比较示例层与实际层，写盘后按客户端回读已安装策略。支持按编译策略有条件提供的图标、动作和余额选项。 |
| 数据安全核对 | 生产事务、恢复、凭据、标记和扫描代码无变化。实际配置名称、业务地址、图标和本机路径不进入公开凭据。外部配置沿用上轮的格式 1 工作区原文件与在途门户设置。 |

### 本轮九项门禁

按[原顺序](#门禁)在四组环境执行，另跑严格 TypeScript 检查。各组构建、格式、全目标检查、Clippy 均通过。双数分别为通过与既有跳过或忽略，IPC 与 Rust 全量有重叠。

| 环境 | 隐私等 Node | 前端 | 浏览器 DOM | 四脚本 | Rust 全量 | IPC 三组 |
|---|---|---|---|---|---|---|
| Windows x64 默认 | 527 / 4 | 942 | 12 | 4 | 1,537 / 47 | 85 / 1 |
| Windows x64 外部配置 | 527 / 4 | 942 | 12 | 4 | 1,542 / 48 | 90 / 1 |
| WSL Ubuntu x64 默认 | 528 / 3 | 942 | 12 | 4 | 1,433 / 32 | 83 / 0 |
| WSL Ubuntu x64 外部配置 | 528 / 3 | 942 | 12 | 4 | 1,438 / 32 | 88 / 0 |

另在默认及相同外部配置下，完成 Windows ARM64、Linux ARM64 和 macOS 两种架构共 8 次全目标交叉检查。macOS 检查启用了 `macos-webview-test`。未执行跨平台实机启动。

### 双轨回放结果

使用 [15 份 Windows 应用原件](#三端实包)，三端各 5 个应用版本，每份依次验证 zh-CN、zh-TW 和 zh-HK。通过 [正式脚本](../../scripts/replay-packages.mjs) 分别指定 `--track default` 和 `--track configured`，两轨各 15 次首次验签和 45 组回放全部通过。定制轨直接使用格式 1 的实际外部配置，核对了引用的图标、Tauri 编译策略、两种 Windows 架构的启动器与原生模块。

| 客户端 | 默认轨 | 定制轨 | 每组主包改写项数（默认 / 定制） |
|---|---|---|---|
| Codex | 15/15 | 15/15 | 9 / 14 |
| Claude | 15/15 | 15/15 | 12 / 20 或 13 / 21 |
| Antigravity | 15/15 | 15/15 | 11 / 13 |
| 合计 | 45/45 | 45/45 | 主包分别核对 489 和 714 项，Claude 副包各 516 项 |

[45 对实包凭据](dual-replay-4fcaa84.json)按客户端、应用版本和语言关联。两轨共用字段只在逐项比对一致后提取。每对的汉化层包头、主包与宿主还原摘要、配套包原件摘要、备份来源和格式均一致。两轨各回读 45 次门户状态，默认轨无定制门户，定制轨与真实编译策略匹配。Claude `19.56994.1` 两轨均首次验签成功。

- 默认轨的最终包头与本组汉化层完全一致。对照示例专有的 180 个门户条目没有写入默认副本。
- 定制轨与 [`4d2ea92` 隔离验收凭据](real-flavor-4d2ea92-fixtures.json)逐项比较，所有改写项数、新增与变化的路径均一致。示例规划中的 669 个主包改写项全部保留，另有 45 个新增项。Codex 与 Claude 共 30 组最终包头与上轮相同。
- Antigravity 包含临时状态目录的绝对路径。15 组在不同目录中的包头发生变化，但每组均与本次内存规划逐条匹配。归档、门户、备份、还原和宿主只读检查全部通过。

本轮在上述覆盖范围内未发现能力回退。未启动原厂应用或访问真实服务商。实机窗口、账户授权、在线模型与余额、原生模块加载和跨平台运行仍按[实机交接](macos-handoff-2026-12-18.md)单独核验。

## 提交和验证入口

| 范围 | 最终行为与提交 | 证据 |
|---|---|---|
| 独立复核 | `d2f665b` 至 `7bc38c7` 涵盖产品身份、门户、档案、原生路由交接、卸载、通知、回环与竞态。 `019fc6f` 和 `710a079` 收录清单和重置前证据。 | [问题与测试对照](independent-review-7139a02.md#控制流与复现证据) |
| 管理器、插件和词库 | `fc00d26` 和 `437af94`。Cargo 工作区及锁文件中的 20 个本地包、前端、Tauri、导出与握手使用 0.1.0。核对 9 份词库及清单 SHA-256。 | [构建契约](../../src-tauri/tests/build_flavor.rs)、[插件导出](../../src-tauri/src/portal_package/tests.rs)、[词库清单](../../crates/foundation/i18n-pack/packs/manifest.json) |
| R1、R2、R4 | 构建配置只接收当前格式。安装根与构建标识按原字节派生。保留日志与审计动作、备份清单版本和意图大小限制。 | [配置解析](../../src-tauri/build_support/flavor_config.rs)、[静态夹具](../../tests/fixtures/disk-v1)、[事务边界](../../crates/foundation/tx-engine/src/journal.rs) |
| R3 范围调整 | `437af94` 用统一目录发布记录收口。保留本轮暂存、两代目录切换中断恢复与未结算保护。`bcbcca0` 修复手工处理孤立目录的误拦截。只在确认的活动目录内允许处理缺失日志。损坏的已有文件原样保留。 | [发布与重启](../../crates/engines/installer/tests/suite_e_offline/publication.rs)、[孤立目录](../../crates/engines/electron-state/src/tests.rs)、[事务日志](../../crates/foundation/tx-engine/src/journal.rs) |
| R5 范围调整 | `437af94` 删除按历史代次升级的标记读端和多代样本。只保留[完整标记](../../tests/fixtures/disk-v1/marker.json)。在当前样本上变造缺字段、错误格式和冲突身份验证拒写。`0b055f4` 先完成启动器核验，再取得汉化规划目录，保留两种操作顺序。 | [标记校验及反例](../../crates/adapters/codex/src/account_portal.rs)、[组合操作](../../crates/workbench/src/coordinator/codex.rs)、[双向组合](../../crates/workbench/tests/suite_f_portal_and_claude_portable.rs)、[三轮切换](../../crates/workbench/tests/support/composition_matrix.rs) |
| R6、R7 | `437af94` 以操作类型区分切线、官方回切与休眠。凭据与受管字段按当前结构和代次核对。移除历史格式猜测，保留恢复后用户新增配置。`c31b463` 修正可空上下文限额序列化。 | [用户配置与历史](../../crates/engines/connections/tests/switch/codex_live.rs)、[网关恢复](../../crates/engines/connections/tests/switch/gateway_recovery.rs)、[凭据快照](../../crates/engines/connections/src/vault/tests/snapshots.rs) |
| R8、清理与兼容源 | 预览和探测不写入。只按已确认的实际安装根和当前卸载计划处理。保留签名规则、按应用版本否决与词库选择。 | [卸载回归](../../crates/engines/installer/tests/suite_e_offline/uninstall.rs)、[深清保护](../../crates/workbench/src/deep_clean/tests/acceptance.rs)、[兼容源](../../crates/workbench/src/compatibility/reconcile_tests.rs) |
| 文档与实机 | `07c0d62`、`1f25bd2` 合入并行任务原文及全部五项删除。19 份历史验收记录的 20 处引用指向 `019fc6f` 的对应文件。 `d3aae88` 和 `7bed168` 校准当前实机判据与 Q9 失败退出。 | [macOS 交接](macos-handoff-2026-12-18.md)、[Services 测试](../../tests/macos-acceptance/test_service_probe.py)、[Q9 测试](../../tests/macos-acceptance/test_q9_session.py) |

**L2 验收判据**　[生命周期设计](../design/lifecycle.md)与[卸载实现](../../crates/engines/installer/src/uninstall.rs)共用同一范围。核对[受管卸载续跑](../../crates/engines/installer/tests/suite_e_offline/uninstall.rs)和[深度清理预览](../../crates/workbench/src/deep_clean/tests/acceptance.rs)时，L2 只允许该实例的 `backups/`、`tx-archive/` 两个目录和普通文件 `store-provenance.json`。活动目录 `tx/` 不进入预览。待重放计划中的 L2 路径超出清单时，无论是否勾选 L2，都应拒绝执行并保留卸载日志和现场。

## 门禁

按下列顺序执行九项门禁，在构建后加跑严格 TypeScript 检查。Windows 在独立工作树中执行。WSL Ubuntu 从 Git 归档在隔离目录执行。四组结果分别核对进程退出码和测试汇总。全量 Rust 与后续 IPC 的用例有重叠，不能相加。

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

| 配置 | 构建、严格类型、fmt、check、Clippy | 隐私等 Node | 前端 | 浏览器 DOM | 四脚本 | Rust 全量 | IPC 三组 |
|---|---|---|---|---|---|---|---|
| Windows x64 默认 | 通过 | 522 / 4 | 942 | 12 | 4 | 1,532 / 47 | 85 / 1 |
| Windows x64 定制 | 通过 | 522 / 4 | 942 | 12 | 4 | 1,537 / 48 | 90 / 1 |
| WSL x64 默认 | 通过 | 523 / 3 | 942 | 12 | 4 | 1,428 / 32 | 83 / 0 |
| WSL x64 定制 | 通过 | 523 / 3 | 942 | 12 | 4 | 1,433 / 32 | 88 / 0 |

表中双数依次为通过和既有跳过或忽略。四组均无失败。Node 有三项依赖 macOS，Windows 另有一项无法创建链接。未新增跳过、忽略或放宽断言。上表记录首次验收。该轮 Windows 定制使用隔离配置副本，WSL 定制使用[仓库夹具](../../src-tauri/tests/fixtures/portal-locked.json)。前端使用 Codex 26.1212.42035 的 webview 资源，四脚本使用 Claude 20.3155.1 的运行时样本。

- Windows 默认首轮全量测试有三项失败。孤立目录阻止手工解除，已补一条损坏文件及预像不变的反例，状态和日志定向复测共 9 项通过。Codex 已有侧栏的两项组合测试遇到同名 `asar-plan` 工作目录占用，调整核验与规划次序后两项均通过。重新运行 Rust 格式、检查、Clippy、全量及 IPC。定制配置随后从构建开始跑完全部门禁。
- 较早的前端运行出现一次用例超时。未改超时上限或断言，单工作线程复跑 93 项通过，最终四组各 942 项均通过。不能据此确定超时底层原因。
- 生产代码截至 `0b055f4`。Windows 默认前端早于最后两处 Rust 修复，后端已重跑。WSL 默认和定制最终均使用 `d3aae88`。该提交与 `7bed168` 仅相差独立 Q9 脚本、单测与交接文档。
- 生产代码修正后，在默认和定制两种配置下各执行 Windows ARM64、Linux ARM64、macOS ARM64 和 macOS x86_64 的全目标 `cargo check`，共 8 项通过。macOS 带 `cca-app-manager/macos-webview-test`。仅代表交叉编译检查，未生成实机验收结论。

## 外部定制配置复验

2026-12-30，以 `98e713d` 为起点，最终复验包含 `e55f670` 的测试夹具修复。外部配置原文件与配套说明已统一为格式 1。此次直接使用实际工作区的配置，保留其中已有的门户设置。外部仓库的本地提交只包含两处格式号变更。实际输入还包含未提交的门户设置，单独检出该提交不能复现全部输入。

Windows x64 和 WSL Ubuntu x64 通过各自的原生路径把 `CCA_FLAVOR_CONFIG` 指向同一个原文件。每次执行前核对配置和配套图标的摘要，结束后再次比对。检查 Cargo 的构建记录，确认配置、徽标路径和生成时间，再核对生成的格式号、发行标识、受限主机、预设标识、门户选项与规范化后的 SVG。未把外部配置、机器路径或业务参数写入本仓库。

| 实际配置复验 | 构建、严格类型、fmt、check、Clippy | 隐私等 Node | 前端 | 浏览器 DOM | 四脚本 | Rust 全量 | IPC 三组 |
|---|---|---|---|---|---|---|---|
| Windows x64 | 通过 | 522 / 4 | 942 | 12 | 4 | 1,538 / 48 | 90 / 1 |
| WSL x64 | 通过 | 523 / 3 | 942 | 12 | 4 | 1,434 / 32 | 88 / 0 |

两端均按上节顺序跑完九项门禁和额外的严格类型检查，失败数为 0。表中双数沿用上节的统计口径。以下用例均包含在全量结果中。

- [卸载计划重放](../../crates/engines/installer/src/uninstall.rs)在勾选和未勾选 L2 两种情况下插入 `tx/`，重新计算计划摘要。检查和继续执行均拒绝该计划，卸载记录、活动目录和已结算历史保留。
- [离线卸载矩阵](../../crates/engines/installer/tests/suite_e_offline/uninstall.rs)覆盖对象类型、未决操作和续跑。合法计划可清理已结算历史及普通来源文件。
- [深度清理对照](../../crates/workbench/src/deep_clean/tests/acceptance.rs)确认同一便携副本在受管卸载与深度清理中的 L2 清单一致。

Windows 首轮 Rust 全量测试有一个 Codex 夹具失败。根据进程号和同一个时钟值分配两次目录，复现了系统错误 183。无法从首次日志还原碰撞双方。现在[夹具分配目录](../../crates/adapters/codex/src/split_renderer/fixtures.rs)时只对已存在的候选路径换名重试，其他错误立即失败。新增同一时刻分配两份样本的回归，核对一份样本清理后另一份的内容保持不变。5 项相关测试在 Windows 用 8 个线程连续跑 20 轮，100 次全部通过。未修改产品代码、版本、依赖或原有测试断言。上表为修复后两端从头运行的结果。WSL 首轮也已通过，当时的 Rust 全量为 1,433 项，复验增加了同一时钟值分配目录的用例。

门禁复验未启动原厂客户端。下节保留示例策略回放记录，实际外部配置的独立回放列在其后。

## 三端实包

使用 [phase3_matrix](../../crates/workbench/examples/phase3_matrix.rs) 和 Windows 原件的临时副本。以包内应用版本分组。每端五个版本，每份分别验证 zh-CN、zh-TW、zh-HK。执行官方签名与产品身份核验、归档规划和写入、已落盘备份清单及来源核对、归档完整性与改写条目逐字节比对、还原后的宿主和原包摘要及 unpacked 内容核对。整个过程不启动客户端。

第一轮在 `c31b463` 构建的程序上完成。为包含孤立事务和 Codex 规划目录修复，又在 `7bed168` 重新构建，按客户端分组执行。两轮各有 15 份首次官方验签和 45 组完整结果。下列为 Windows 仓库根目录的复现命令，需预先备妥本地原件及摘要索引。

```powershell
cargo build --locked --release -p workbench --features traditional --example phase3_matrix -j 1
foreach ($app in 'codex','claude','antigravity') {
    & .\target\release\examples\phase3_matrix.exe .git\phase3-matrix $app
    if ($LASTEXITCODE) { throw "回放失败 $app" }
}
```

| 客户端 | 应用版本 | 最终结果 |
|---|---|---|
| Codex | 26.1209.32027、26.1212.21740、26.1212.32238、26.1212.42035、26.1215.22330 | 15/15 |
| Claude | 19.39161.1、19.39161.7、19.56994.1、20.3155.1、20.3155.2 | 15/15 |
| Antigravity | 2.41.1、2.41.3、2.42.0、2.43.0、2.43.1 | 15/15 |

[示例策略的 45 组凭据](terminal-0.1.0-fixtures.json)按客户端、版本和语言逐一关联。两轮主包改写项数、宿主摘要、还原原件摘要、备份格式和来源一致。Codex 和 Claude 的 30 个组合包头跨两轮一致。Antigravity 的路径包含临时副本位置，按本次目录生成的规划和实际写入字节核对。重置前的组合包头不作为重置后插件的预期值。

## 实际外部配置的三端实包回放

2026-12-30，在 Windows x64 上对 `4d2ea92` 的隔离副本执行。三端各 5 个应用版本，版本清单同上，每份依次验证 zh-CN、zh-TW、zh-HK。15 份宿主首次检查均通过官方签名与产品身份核验，45 组均通过写入、回读和还原。见[逐组凭据](real-flavor-4d2ea92-fixtures.json)。

### 实际使用的配置

原来的 `phase3_matrix` 为三端分别构造示例策略。仅设置 `CCA_FLAVOR_CONFIG` 不会替换这些策略。本轮保留原规划作为内存对照，使用[仅供隔离副本使用的验收补丁](real-flavor-4d2ea92.patch)接入 Tauri 编译的配置和原生模块。补丁只用于测试。项目工作区的程序、测试源码、依赖和版本均未改变。

- 直接读取外部工作区的格式 1 原文件，包含此前保留的在途门户设置。配置和图标与上次门禁使用的文件一致。核对 Cargo 的文件依赖、编译后的发行标识、主机限制、预设、入口和 SVG 内容。公开凭据不包含配置原文、本机路径或端点信息。
- 构建 Windows x64 和 ARM64 启动器及侧栏模块。核对 PE 架构、两套原生模块的策略摘要和 Tauri 嵌入字节。按实包宿主架构选取模块，在临时状态目录写入并核对模块摘要。未向日用账户的插件目录部署。
- 每组在同一份语言补丁上分别叠加示例策略与实际策略，只将实际策略写入临时副本。检查原规划的条目是否有遗漏，逐项对比两份规划，再比对实际写入的每一项内容和包头。用三端适配器按实际策略回读，要求门户已安装且与当前策略匹配。

### 差异核对

| 客户端 | 通过 | 单组主包改写项数 | 对照结果 |
|---|---:|---|---|
| Codex | 15/15 | 11 → 14 | 入口脚本和预加载脚本随策略变化。新增模型发现脚本 `app-server-host.js`、路由脚本 `cca-route-switch.cjs` 和原生模块 `cca-route-switch.node`。另逐字节核对包内原生模块。 |
| Claude | 15/15 | 20 或 21，前后一致 | 主包只有门户配置和 `mainView.js` 的内容变化。独立核对 `ion-dist.asar` 每组 33、34 或 36 项的写入内容、完整性、宿主绑定和还原摘要。`19.56994.1` 三种语言均通过。 |
| Antigravity | 15/15 | 13，前后一致 | 变化限于 `dist/main.js` 和 `dist/preload.js`。核对门户、路由文件位置和凭据读取模块的绑定。宿主可执行文件保持原样。 |

对照中的 669 个主包改写项均保留。实际主包共核对 714 项，其中 45 项为新增，90 项与对照内容不同。Claude 副包另核对 516 项。45 组的还原主包和宿主摘要、备份来源及清单格式都与[上轮凭据](terminal-0.1.0-fixtures.json)一致。Codex 和 Claude 的 30 组**示例策略**包头也与上轮逐项一致。Antigravity 的示例策略含临时副本路径，按本轮规划验字节。实际策略含本机模块及路由路径，不用跨机器包头相等作为通过条件。

Codex 的示例策略显式打开 Windows 菜单，本次实际配置走侧栏。对照 `7bed168` 与 `4d2ea92` 的[生产策略构造](../../src-tauri/src/codex_sidebar.rs)，两者均未启用该示例菜单选项。此差异不代表菜单从生产配置中消失。三个客户端在本次覆盖的归档、门户绑定、备份与还原链路上未发现回退。

### 复跑条件

以下步骤只用于复现 `4d2ea92` 的历史记录。当前分支使用[正式双轨入口](../TESTING.md#windows-实包双轨回放)，不需要应用补丁。

在 Windows 上将 `4d2ea92` 导出至全新目录，在导出副本中用 `git apply` 应用上方补丁。请勿将补丁应用到日常开发分支或安装包源码。准备前端构建产物、双架构工具链和 15 份带原件摘要索引的 Windows 样本。将 `CCA_FLAVOR_CONFIG` 指向外部配置原文件，`CCA_REPLAY_INPUT` 指向样本目录，两者均使用绝对路径。外部配置与图标需另行提供。下列命令在导出目录执行。

```powershell
$env:CARGO_TARGET_DIR = Join-Path $PWD 'target'
foreach ($triple in 'x86_64-pc-windows-msvc','aarch64-pc-windows-msvc') {
    cargo build --locked --release --target $triple -p codex-launcher -p codex-sidebar-native
    if ($LASTEXITCODE) { throw "模块构建失败 $triple" }
}
foreach ($app in 'codex','claude','antigravity') {
    $env:CCA_REPLAY_CLIENT = $app
    $log = cargo test -p cca-app-manager --locked --release --lib --features traditional -- --exact commands::acceptance_matrix::configured_replay --nocapture --test-threads=1 2>&1
    if ($LASTEXITCODE -or !($log -match 'test result: ok\. 1 passed')) { throw "回放未通过 $app" }
    $log
}
```

实际执行先用 `--no-run` 编译、枚举确认唯一测试入口，再按客户端运行该测试。每端必须有 5 份互不重复的官方基线与 15 组完整记录，另按[逐组凭据](real-flavor-4d2ea92-fixtures.json)的客户端、应用版本和语言键复核结果。仅构建成功或筛选得到零项都不计通过。

未启动原厂客户端，未使用真实账户或向服务商发请求。菜单和侧栏实际交互、模型列表与余额请求、真实凭据读写及其他平台运行情况仍须分别实测。

## macOS 补充证据

- 本轮交接以[格式 1 清单](macos-handoff-2026-12-18.md#本轮-010-核对)为准。Services 同版测试从 Tauri 读取当前版本，在 Windows 和 WSL 通过。Windows 额外运行整套 macOS Services 脚本有 2 个路径断言失败和 6 个错误，涉及 POSIX 路径、目录句柄及符号链接权限。相同脚本在 WSL 通过 14 项，实际 Services 注册检查依赖 macOS。
- Python 3.14 提示 Q9 在清理代码中返回结果。模拟执行失败及回执写入失败，复现 3 条失败断言。改为先收尾再返回，保留中断、失败和待清理结果。Windows Python 3.12 及 WSL Python 3.14 各通过 4 项隔离测试，另有 20 项依赖 macOS。未安装插件，未启动原厂应用。
- 真实系统签名、公证、钥匙串、服务菜单、登录与重启、Windows ARM64 和 Linux 桌面原生行为仍按实机记录核验。未生成发行包、发布标签、签发快照或写入兼容源。
