# CCA-App-Manager Phase 0–4 联合复核

本轮以 `4a52010` 为交付基线，回看 `2f73fd8` 的在途快照、`53f57e2` 的实机合流成果和各阶段提交。详细的原始需求与旧提交链见[设计蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)、[前次联合验收](phase-4-joint-acceptance-2026-12-29.md)及[旧分支记录](phase-4-branches-2026-12-29.md)。本轮按真实使用顺序补测，重点检查跨次启动、同版覆盖、异步重试、回执失效和跨平台条件编译。

## 条款与回归证据

| 蓝图 | 复核结果 | 现役实现与回归位置 |
|---|---|---|
| 3.1、3.2、4.2 | 同版重装可能保留用户的语言选择而没有实际语言层。单独恢复门户曾绕过当前汉化否决。现在先辨别现场和原版，预检和锁内组合使用同一判断，未安装的语言仍留在意图中。反方向单独恢复语言时也按实际门户记录修订。 | `compatibility/{config_plugin,language,preferences,mod}.rs`、`coordinator/composition.rs` 和三个门户调用方。见 `compatibility/reconcile_tests.rs` 的 `same_version_*`、Claude 双包及带前缀版本回归。 |
| 3.2、4.2、5.2 | 修复带 v/V 前缀的应用版本在预检与锁内不一致的问题。保留原始版本、安装根与已授权内容的绑定。Claude 上游双包自然变化也不能单独证明已汉化。 | `compatibility/{handoff,policy,reconcile,recovery}.rs`、`coordinator/claude_portal.rs`，`prefixed_application_versions_*` 和 `plugin_only_claude_upgrade_*`。 |
| 3.3、3.6、4.1、5.3 | 审批记录不再受界面 500 行截断影响。删除意图先发布，清空审计在同一账本锁下复核。确认删除及丢失密钥库响应后的重试，都必须能回读与配置根、事务、应用、快照和密文清单一致的审批。 | `audit_store.rs`、`coordinator/downgrade/deletion.rs`、`coordinator/recovery.rs`。删除恢复测试把审批轮转到历史段，再追加 501 行。另测同事件不同摘要、清空与受理中的冲突。 |
| 3.4、4.3、R6 | Codex 清除冲突前核对受管配置、原始还原记录及实际冲突状态。提交前复核外部写入，保留已提交事务的幂等重放。正常可还原、损坏或属于另一配置的记录均拒绝删除。 | `coordinator/codex.rs` 与 `crates/workbench/tests/codex_localization.rs`，包括正常语言还原、缺失原件、MCP 增量与 WAL 回放。 |
| 3.5、4.3 | 连接界面、手动预览和核验仍分别校验来源及代次。批准退出不授权切换、变更协议、跳过选桶或跳过 CLI 复核。 | `useConnectionPanel.ts`、`useConnectionProcessGuard.ts`、`connections.test.jsx`、`connections_ipc.rs`、`m24_verify_network.rs` 和两种回环主机输入。 |
| 3.6、4.1 | 深清原来丢失只读安装属性，L1 失败后仍可能继续处理其他层。现在预览和执行均核实挂载与归属，直接文件系统本体完成后才处理配置、缓存和凭据。受管卸载、深清和审计清空同时保护未结算的备份作业。 | `tx-engine/shared_state.rs`、`installer/uninstall.rs`、`deep_clean/{mod,platform,safety}.rs`、`coordinator/recovery.rs`，`joint_review_*` 和 `clearing_audit_must_check_*`。 |
| 3.6、4.1、4.3 | 深清敏感文件须先成功创建并回读私有恢复副本，再复核实际文件与备份一致。清洗发布与删除重试发现外部修改即保留，避免覆盖或删除新一代内容。 | `deep_clean/tests/acceptance.rs`，同长度替换、源消失、临时文件与已有备份占用测试。 |
| 3.6、4.1、5.1 | Linux 旧全局标志可能被后台预检提前消耗，卸载的第二次检查也会丢失许可。现由单次 IPC 请求持有批准的进程身份。已退出时正常重试，新增 PID、启动时间变化或重新可读的路径均继续核查。 | `process_guard/{linux.rs,connection_cli.rs}`、`process_guard.rs`、`commands.rs`。见 `review_tests` 和 Linux 真实子进程用例。 |
| 3.7、4.4 | 自更新、包来源、同架构选择、签名运行时、商店升级保护和受控退出沿用既有路径。本轮重点复查安装器的人工确认传递和快照创建、删除的审计动作。 | `manager_update.rs`、`installer_trust.rs`、`portal.rs`、`useArtifactInstall.ts`、`audit_actions.json`、`diagnostics.rs`，镜像与安装生命周期套件。 |
| 5.1–5.4、6.0 | 保留共享助手、独立宿主入口、审计分段、缓存授权边界及旧标记读端。8 条命令增加唯一可选参数 `processReview`。原有调用可不带该字段，关闭和重新扫描不继承批准。 | `ipc_contract.rs`、`generated.ts`、`wire-checks.ts`、`process-review-ipc.test.jsx`、`client-controls.test.jsx`，含批准取消、同一预览、版本接纳、卸载二次检查与无票据调用。 |

## 旧分支与磁盘约束

- R1、R2 保留原始字节派生、历史 action 和目录身份。新增展示标签只用于审计与诊断。R3 继续识别原暂存记录，又增加 GC、备份准备、签名备份计划和未完成原生安装的保护。只有空准备目录不会阻止操作。
- R4 保留备份 schema 和意图上限。门户单独恢复时只修改本次生效收据的投影。R5 继续由旧标记与已验证原版决定是否能重打包。R6–R8 保留用户新增配置、同代凭据和纯读取约束。确认票据只保存在内存，不写到意图、配置、审计或磁盘缓存。
- 从 `2f73fd8` 到本轮，在 363 个有改动的生产路径中解析了旧树 25,436 项和新树 32,799 项分支及错误传播表达式。22,370 项原位匹配，1,405 项移位匹配，1,661 项语法不同。解析没有报错。历史迁移按原阶段核销表和现役调用链复核。语法匹配不等于功能等价，也不声称逐行人工穷尽所有历史差异。
- 从 `4a52010` 到本轮，在 43 个变动生产路径中检出旧表达式 4,109 项、新表达式 4,285 项。4,060 项原位、5 项移位、44 项需按语义复核。下面按原分支行号和去向列出。测试、示例、生成文件不纳入该计数。

| 基线文件和原行号 | 条件及当前落点 |
|---|---|
| `compatibility/config_plugin.rs` 99、`compatibility/mod.rs` 401、648 | 活动语言探测和错误传播先检查当前基线，门户单独生效和保留已安装语言分开记录。 |
| `compatibility/reconcile.rs` 831、`recovery.rs` 216、`coordinator/claude_portal.rs` 215 | 构建版本比较共用去前缀逻辑。保留授权和已安装语言保护，不能因副包自然变动误判。 |
| `downgrade/deletion.rs` 180、201–202 | 保留审批写入错误、缺失证据和密文不匹配拒绝，新增账本全段查询和退役密钥前的实读检查。 |
| `deep_clean/mod.rs` 970–986、1048–1067、1085–1104 | 父目录和文件创建、写入和替换失败均由受检私有写入和原子替换处理。保留类型和链接拒绝，删除重试绑定已备份内容。 |
| `deep_clean/mod.rs` 1705–1719、1765–1783、1980 | 原备份或 JSON 清洗错误进入失败清单。物理本体删除单独排序并先结算。保留部分失败、注销、恢复清单和后续停止分支。 |
| `process_guard.rs` 1908、1930，`process_guard/linux.rs` 137–163、193 | 旧 `uncertain` 和 `consume` 由 `review`、`Permits`、`OperationProbe` 与 `Reviewed::observed` 接替。枚举错误保持阻断，同一调用多次复查相同进程，后台请求得不到许可。 |
| `commands.rs` 1507、`closeConfirmedProcesses.ts` 14、`RunningProcessDialog.tsx` 82 | 安装器继续执行原来源、目标和文件检查。对单次重试显式传入核验结果。仅当用户确认特定入口时才创建例外。 |
| `useConnectionPanel.ts` 897、1029，`useArtifactInstall.ts` 635–636、1005–1006，`useCleanupActions.ts` 166–167 | 保留错误提示、取消、刷新及二次确认。审批随同一预览或当前重试传递，取消与切换后不能复用。 |

## 本地提交与复验

| 提交 | 对应修改 |
|---|---|
| `ea7d9ac` | 本体先行、未结算备份保护、只读副本与敏感文件复核 |
| `8264ecf` | 完整账本审批、审计清空和快照动作映射 |
| `024b541` | 同版重装、单项否决与生效收据 |
| `5db7ca8` | Codex 语言冲突与首次基线保护 |
| `c35ddf9` | Linux 进程确认在 IPC、页面和重试间的传递与单次消费 |
| `b714344` | AppImage、Secret Service 和单实例 D-Bus 验收工具 |

### 九道门禁

两端分别执行 `npm ci`。Windows 使用本地定制构建配置，Ubuntu WSL 使用 `src-tauri/tests/fixtures/portal-locked.json`。各列按表中顺序执行，结果为通过数，斜线后为既有忽略数。第九道复跑第八道中的三个套件，不能重复计入总数。

| 命令 | Windows 默认 | Windows 定制 | Linux 默认 | Linux 定制 |
|---|---|---|---|---|
| `npm run build` | 通过 | 通过 | 通过 | 通过 |
| `npm run test:privacy` | Node 483、界面 843 | Node 483、界面 843 | Node 482、界面 843 | Node 482、界面 843 |
| `npm run test:dom-edge` | 12 组 | 12 组 | 12 组 | 12 组 |
| `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 4 | 4 | 4 | 4 |
| `cargo fmt --all -- --check` | 通过 | 通过 | 通过 | 通过 |
| `cargo check --workspace --all-targets --locked` | 通过 | 通过 | 通过 | 通过 |
| `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过 | 通过 | 通过 | 通过 |
| `cargo test --workspace --locked --no-fail-fast` | 1,351 / 47 | 1,356 / 48 | 1,280 / 32 | 1,285 / 32 |
| `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 79 / 1 | 84 / 1 | 78 / 0 | 83 / 0 |

四组均零失败。按测试名及重复次数比对前一轮的工作区结果，四组原有通过项及忽略清单均完整保留。Windows 每组增加 18 个 Rust 通过项，Linux 每组增加 14 个，界面每组增加 10 个。第二道还包含 8 项词库预检、Windows 上的 16 项和 Linux 上的 17 项 macOS 脚本测试。两端原平台条件分别跳过 4 和 3 项，Linux 另有 1 项 Node 平台跳过。没有启用正式签名源测试。

复核中先记录失败，再验证修复。快照测试分别复现了审批滑出列表、未结算时仍能清空、相同事件已有错误审批时仍能丢失密钥。Linux 旧全局消费函数退役后，原未知确认应失败的断言迁到单次领取接口，并加测不同根、不同应用、新 PID 代次、路径重新可读、同一请求多次检查、后台拒绝和连接请求隔离。TypeScript 精确键集合和原生 IPC 契约显式增加可选字段，保留省略参数的旧调用测试。

### 能在当前环境补做的验证

- Windows ARM64 定制构建、Intel macOS、Apple Silicon macOS 工作区均通过交叉检查。两种 macOS 目标包含 `macos-webview-test`。通过 Debian ARM64 软件包索引校验目标开发文件后，`aarch64-unknown-linux-gnu` 的完整工作区和所有目标也通过交叉检查，包含 GTK、WebKitGTK 和桌面应用。没有通过替代架构的库伪造链接结果。
- 在 Ubuntu WSL 中重新编译本轮默认 Linux x64 版本。DEB 与 RPM 均为 13.40 MiB，AppImage 为 87.52 MiB。三种格式的权限和协议脚本通过。在只读 FUSE 挂载中实际调用分类器并验证卸载挂载完成。测试覆盖真实临时子进程删除可执行文件后的路径和启动时间。
- 独立 D-Bus 会话中启动临时 GNOME Keyring，运行管理器的系统库接口。核对可用持久集合阻止本地回退、合成记录写入、回读和删除。另用独立 D-Bus 接收方核对激活令牌和原始参数，再用生产单实例处理逻辑核对多 URL 拒绝、单 URL 接受、令牌不进入界面收件箱。
- 在 Linux 上用 `python3 scripts/check-linux-desktop.py target/release/bundle/appimage/*.AppImage` 复跑。参数须指向本地可信构建。需要 FUSE、dbus-run-session、gdbus 和 gnome-keyring-daemon。该程序创建独立临时主目录与总线，不操作个人账户。TypeScript 未使用变量和参数检查通过。

- Windows WebView2 单独运行实际前端与回环服务。默认和定制配置的数字回环与 localhost 共四次通过。受限测试配置的 `isolated_local_portal_windows` 也单独通过，覆盖原生消息、临时客户端数据和内存凭据。
- npm 提示 esbuild 脚本授权，Vite 提示主资源超过 500 kB，定制构建提示原生菜单、托盘和状态栏的实际支持范围。未改脚本许可、阈值或支持声明来消除提示。

### 真实归档和验收结论

使用 `cargo run --release --locked -p workbench --features traditional --example phase3_matrix -- .git/phase3-matrix` 回放已有的 15 份 Windows 原件，每端 5 个版本，分别验证 zh-CN、zh-TW、zh-HK。全部为生产签名验证通过的原版基线。未启动任何上游客户端。复跑时可把命令末尾参数替换为按[原样本说明](phase-3-acceptance-2026-12-28.md)准备的本地目录。

[本轮 45 条记录](phase-0-4-cross-review-fixtures.json)与[上轮记录](phase-4-windows-fixtures.json)逐项比较，修改条目数、还原后原件哈希和宿主哈希全部一致。Codex 与 Claude 的 30 个组合头摘要完全一致。Antigravity 的 15 个组合头含各次临时目录中的配置路径，跨运行值不同。每次均验证投影与安装结果的归档头、逐条新增与替换字节和完整性，最终回读原件与外置树。此次没有修改三个适配器、归档底层或 Electron 写入引擎。

本轮已对复现的问题完成修复。在列出的用例及样本范围内没有发现尚可复现的功能回退。管理器各处仍为 `1.0.0`，全部 603 个锁定包的版本和来源保持不变。未启用兼容数据发布，未签发正式快照，未操作远端或触发发布。

### 待现场签收

- [macOS 本次联合复核交接](macos-handoff-2026-12-18.md#本次联合复核)仍保留 Intel 与 Apple Silicon 的 AppKit、WKWebView、钥匙串、签名、DMG 和离线运行时验证。Windows ARM64 仍需硬件上的安装和实际宿主加载。Linux ARM64 的 GUI 本轮已做完整跨目标检查，未做目标机链接运行。
- Linux 已经验证真实挂载、D-Bus 和已解锁的隔离系统集合。真实桌面锁定时的交互密码框、Wayland 合成器对焦、受限进程目录中的真实桌面客户端仍需现场确认。临时子进程和票据状态机只覆盖各自的路径。
- 真实 Antigravity 首次成功调用原生凭据接口的耗时仍未签收。此前的内存夹具不能替代这一测量。保留原有体积预算，当前 Linux AppImage 与上轮 Windows 定制 MSI 仍超预算。本轮未重打 Windows 安装包，不将旧体积记为新测量。
