# CCA-App-Manager 0.1.0 验收记录

## 本轮范围

以 `7139a02` 为起点。原始 [228 项清单](independent-review-7139a02-scope.csv)、[控制流复现记录](independent-review-7139a02.md)及[重置前实包凭据](independent-review-7139a02-fixtures.json)保留为前置对照。本页分列首次验收与[外部定制配置复验](#外部定制配置复验)。历史报告中的通过数、旧格式恢复条件和实机结果不计入本轮。

本轮按用户确认的范围仅使用格式 1。放弃旧管理器数据迁移，包括历史事务、安装标记和凭据记录。格式编号相同也须满足当前结构与身份要求。拒绝处理异常记录时保留原始资料。第三方应用版本、商店包号、来源、便携副本、协议版本与签名源修订号维持独立含义。请按[构建说明](../release-notes-v0.1.0.md)使用独立测试目录。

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

本次复验未启动原厂客户端。下节实包数据沿用原有回放记录。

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

[最终 45 组凭据](terminal-0.1.0-fixtures.json)按客户端、版本和语言逐一关联。两轮主包改写项数、宿主摘要、还原原件摘要、备份格式和来源一致。Codex 和 Claude 的 30 个组合包头跨两轮一致。Antigravity 的路径包含临时副本位置，按本次目录生成的规划和实际写入字节核对。重置前的组合包头不作为重置后插件的预期值。

## macOS 补充证据

- 本轮交接以[格式 1 清单](macos-handoff-2026-12-18.md#本轮-010-核对)为准。Services 同版测试从 Tauri 读取当前版本，在 Windows 和 WSL 通过。Windows 额外运行整套 macOS Services 脚本有 2 个路径断言失败和 6 个错误，涉及 POSIX 路径、目录句柄及符号链接权限。相同脚本在 WSL 通过 14 项，实际 Services 注册检查依赖 macOS。
- Python 3.14 提示 Q9 在清理代码中返回结果。模拟执行失败及回执写入失败，复现 3 条失败断言。改为先收尾再返回，保留中断、失败和待清理结果。Windows Python 3.12 及 WSL Python 3.14 各通过 4 项隔离测试，另有 20 项依赖 macOS。未安装插件，未启动原厂应用。
- 真实系统签名、公证、钥匙串、服务菜单、登录与重启、Windows ARM64 和 Linux 桌面原生行为仍按实机记录核验。未生成发行包、发布标签、签发快照或写入兼容源。
