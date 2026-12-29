# CCA-App-Manager 跨模块与异常恢复复核

以 `27944014f5bebc6e172b620ef0327fc6d12f3bfd` 为对照。[原设计（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)、[上一轮核销及测试](phase-0-4-cross-review-2026-12-29.md)、[历史分支迁移](phase-4-branches-2026-12-29.md)和[本轮 macOS 交接](macos-handoff-2026-12-18.md#调用链与中断恢复复验)共同记录验收边界。原始快照为 `2f73fd8`，Mac 合流为 `6b77e13`。本次保留此前提交链。

## 本地提交链

| 提交 | 交付内容 |
|---|---|
| `b9cd17f` | 生效语言、模型钩子、共享配置与重装恢复 |
| `2ab24ba` | 档案归属、跨目录写保护、受管字段与门户重放 |
| `c94c9f7` | 快照、回退、部署和审计收尾 |
| `7eac410` | 连接交互、进程复核、IPC 契约、更新打开与退出 |
| 本文所在里程碑 | 实包记录、跨平台证据与 macOS 源码交接。用 `git log -1 -- docs/acceptance/phase-0-4-recovery-review-2026-12-29.md` 取得该提交。 |

## 取证方法与根因

1. 从页面事件追到 Tauri 分发、工作台、引擎、锁、磁盘和再次显示。举例来说，原有 `Fixture::inspect_with` 从归档直接填入 `localized`，能证明适配器工作，无法发现生产扫描把历史偏好当成已安装语言。本次另走 `scan_results_inner` 和 `CompatibilityRuntime::reconcile`。
2. 同时比较意图、实际归档、备份角色摘要、凭据库、活动游标及展示。分别改变一项，控制其他输入不变。覆盖收据缺失、损坏、旧代、不可写，以及同路径同版本重装。
3. 在替换文件中、终态审计前、清理前和归档前注入中断。对尚有未结日志的情形重复执行恢复，对已结算的情形重建运行状态。另用等价磁盘残留模拟删除最后几步中断。
4. 用可控时钟、延迟的 IPC 返回、进程身份变化、提交阶段观察器和第二个协调器排列顺序。明确哪些检查只在预览有效，哪些必须持续到实际提交。
5. 对照各阶段旧分支及同一份 Windows 实包之前的逐项记录，保留每个客户端独有的宿主约束。仅以同一安装副本中的实际结果判断功能。
6. 检查原测试能否在故障版本上失败。先在独立源码或未修复的调用点复现，再引入修复和正向对照。独立复核还把初始的单项恢复扩展到跨版本回退、反向恢复和共享配置。

反复漏检集中在三类假设。历史记录被当作现场事实，一次预览被当成跨整个异步任务的授权，以及成功回调成为恢复必要步骤的唯一入口。以下记录把每项失败与可重复执行的判据放在一起。路径以仓库根为准，工作台路径以 `crates/workbench/src/` 为准。

## 条款与证据

| 蓝图 | 原有失败与修复 | 实现和验证 |
|---|---|---|
| 3.1、3.2、4.2 | 同版重装仅恢复门户后，生效收据丢失会误报汉化，移除门户还会写回受否决的语言。扫描、探测、组合按实际层判断，保留原偏好。旧扫描在同根同版重装后不再压制恢复。 | `compatibility/{language,mod,reconcile}.rs`、`scan.rs`。见 `compatibility/reconcile_tests.rs` 中 `chain_receipt_loss`、`chain_recent_scan` 和旧 `same_version_*`。 |
| 3.1、4.2、5.1 | Claude 的模型桥接会改动入口以外的脚本，曾被当成独立汉化。只在已有模型钩子的逆变换精确还原相应原文时排除此差异，继续独立检查副包。 | `coordinator/claude_portal.rs`、`crates/adapters/claude/src/portal_patch.rs`。原模型测试和 `chain_model_hooks` 共用 `tests/fixtures/claude-models`。 |
| 3.1、3.4、4.2、5.4 | Codex 共享配置的撤销记录不能证明该副本的 ASAR 有汉化。原版、侧栏、共享配置与外置插件分别核对。保留旧标记迁移和 PE 校验。 | `coordinator/codex_account_sidebar.rs`、`compatibility/reconcile.rs`、`crates/workbench/tests/support/composition_matrix.rs`。检查纯侧栏卸载、归档还原和外置记录逐字节保留。 |
| 3.2、3.3、4.2 | 安装锁释放后重新读盘可能把许可交给重新出现的原件。提交完成到记录选择之间中断又会让合法重试永久失败。现由安装锁内的 WAL 预期输出、安装根、备份、授权批次和原选择共同约束交接。只承认该事务已结算的提交，已回滚沿用原授权，未结算不能推进。 | `compatibility/{handoff,preferences,recovery,policy}.rs`、`coordinator/{composition,codex_account_sidebar}.rs`，见 `chain_partial_reinstall`、`chain_same_version_replacement`、`chain_automatic_restore`、`chain_reinstall_replays`。 |
| 3.3、3.6、4.1 | 快照生成后配置改变或密文丢失，原来只看清单便继续降级。现同时复核密文集合、用户配置和活跃安装归属，覆盖健康交接和最后部署。 | `coordinator/{downgrade,replacement}.rs`、`coordinator/downgrade/archive.rs`、`coordinator/lifecycle.rs`、`store_upgrade.rs`、`installer_trust.rs`，见 `coordinator/{replacement,downgrade}/tests.rs`。 |
| 3.3、3.4、4.3 | Windows 大小写不同的 SQLite WAL 漏备。恢复中断后热日志也可能被忽视。现按文件身份成套处理并在重试前重查。Claude 主目录事务涉及的其他配置目录同时阻止冲突写入。 | `coordinator/downgrade/{homes,restore,tests}.rs`、`crates/engines/connections/src/switch/{storage,provider_library}.rs`，覆盖真实隔离 SQLite 与未结算日志。 |
| 3.3、3.6、5.3 | 删除末尾只剩标记或空目录曾被列为损坏。显式收尾核对同应用、同物理根、同 ID 的批准和完成记录。未知文件或无证明残留继续保护。清审计须检查其他管理器正在使用的凭据。 | `coordinator/downgrade/{deletion,tests}.rs`、`coordinator/{recovery,replacement}.rs`，读列表前后对照磁盘，核对二次删除与正常快照。 |
| 3.4、4.3 | 同值副本重命名可误清活动编辑，删除档案后旧游标可重新激活。以行身份、待用状态、受保护发布记录和实际游标联动结算。端内同时改钥与模型后重放只合并受管改动，保留 MCP。Claude Code 历史清理也由提交恢复路径执行。 | `crates/engines/connections/src/switch.rs`、`switch/{provider_library,provider_library/portal_key,storage}.rs`，见 `crates/engines/connections/tests/switch/handoff.rs`。 |
| 3.4、3.5、4.3、4.4 | 切换副本后旧的成功或失败回执会改动新草稿，可能继续派发联动写入。失效旧输入与异步归属，收尾释放忙碌状态。掩码相同的凭据轮换只触发本地档案核对，撤下旧余额，等待用户主动显示。 | `src/features/connections/useConnectionPanel.ts`、`tests/frontend/connections.test.jsx`。覆盖保存、删除、切换、导入、恢复和延迟回包。 |
| 3.6、4.1、5.1 | Linux 人工确认等待超过进程票据寿命后，旧预览仍可能重放。前端在失效时重新检查，后端先领取且只消费匹配预览。恢复也有人工确认入口。 | `src/app/closeConfirmedProcesses.ts`、`RunningProcessDialog.tsx`、`useConnectionProcessGuard.ts`、`src-tauri/src/commands.rs`、`connections_ipc.rs`、`tests/frontend/{client-controls,process-review-ipc,connections}.test.jsx`。 |
| 3.7、4.4、5.1 | 管理器预约退出后仍能导入、删除，切线与草稿收尾之间也有间隙。现对相应写入登记阶段。Unix 打开安装器的助手必须限时明确成功，失败和超时均解除预约，不重用执行票据。 | `coordinator/connections.rs`、`coordinator/connections/portal_draft.rs`、`manager_update.rs`、`src-tauri/src/portal.rs`、`useManagerUpdate.ts`、`OperationProgressBar.tsx` 和对应测试。 |
| 3.4、4.3、R7 | 删除活动 A 后，即使 B 与 A 的模型和地址相同也不准借用 B 的密钥。删除休眠 A 同时退役它的镜像，删除无关 B 则保留 A。损坏的候选不再被显示为可用。旧 Claude 迁移同样核对资格。 | `switch/{provider_library,provider_library/portal_key}.rs`、`switch.rs`，见 `tests/switch/handoff.rs` 及 `coordinator/connections/gateway_refresh.rs`。 |
| 3.3、3.6、4.1 | Claude 的 WAL 只写主配置时，仍需保护同一快照覆盖的空目录。安装收尾还要处理另一个管理器短暂持有审计读锁的情况。 | `switch/storage.rs`、`coordinator/replacement.rs`，见 `chain_claude_1p_only_restore_preserves_the_bound_empty_3p_generation` 和 `coordinator/replacement/tests.rs`。 |

## 磁盘契约和旧分支去向

- R1 与 R2 继续使用原始字节派生物理身份与发行配置身份。仅给界面增加操作说明。已持久化的动作名、日志格式、审计键都保留。
- R3 继续读取旧暂存屏障，未结算事务、活跃部署和未完成删除各有保护。R4 保留备份清单 v1 和意图写入上限。授权上的可选字段有旧值默认处理。每个偏好键只有一份最近的交接步骤，记录摘要和事务身份。该记录不含词库内容、凭据、可执行路径或动态跳过项。旧用户没有该记录时仍按旧授权核对。
- R5 保留 Codex v1–v3 读端、旧标记的原版核验以及 PE 槽检查。R6 保留整文件崩溃预像与长期受管字段分离。R7 不自动切换账号、线路或协议。R8 只读扫描、列表、探测和预览不清理收据、不补写偏好、不请求网关。明确授权的恢复和显式清理另有写入口。
- 5.2、5.4 和 6.0 延续构建参数及平台开关。既有 CLI、两处归档入口、词库工具和旧标记读端均保留。未换用新补丁生成器。模型脚本的既有测试输入抽到共用夹具，断言继续使用同一原文。

| `2794401` 分支 | 当前处理 |
|---|---|
| `compatibility/mod.rs` 494–524、`language.rs` 162 | 意图、插件版本和收据曾可单独决定汉化状态。现按归档和备份核对，旧侧栏保留保守分流。自定义快照不可用仍提示用户选择。 |
| `claude_portal.rs` 93–110、`portal_patch.rs` 776 | 原有系统条目、链接、门户自有文件和无完整性元数据分支仍在。仅额外辨认可逆的模型钩子。缺失、反向变换失败或无法验证的差异仍受到保护。 |
| `codex_account_sidebar.rs` 165–181、487–502 | 移除“外置记录存在即判定 ASAR 已汉化”的推断，保留有效原件比较、主入口与 preload 剥离后核对。共享 TOML 和内置插件撤销记录继续由完整还原或单独关闭语言处理。 |
| `handoff.rs` 92–93、`recovery.rs` 215–222、`policy.rs` 239、`reconcile.rs` 435 | 取消离锁后按版本接纳新内容的分支。新旧选择分界、根、宿主、未打包树和渲染器仍须匹配。自动操作在 WAL 替换前再校验用户授权和规则。 |
| `switch.rs` 329、456、1038、1423 和 `switch/storage.rs` 273、555 | 待用行由实际身份判断，用户取消和回到官方仍保留。历史收尾随已提交事务重放。旧单钥及新模型同时变更分别校验，其他路由冲突继续停止。 |
| `provider_library.rs` 141、178、983–1010 和 `portal_key.rs` 219 | 原有库写入、游标重置和凭据退休移入可重复结算的发布流程。受保护记录绑定前后游标，未提交不得撤销旧凭据。活动代次与已脱离档案的代次不按端点借用另一账号，仍保留旧库唯一匹配的合法换钥。 |
| `downgrade.rs` 333–367、`deletion.rs` 185–272 | 密钥取得、锁后核对和审计失败继续向上传递。删除清单、标记、目录与父目录同步支持有证明的收尾重试，无证明或遗留未知文件不能清理。 |
| `homes.rs` 455–459、`restore.rs` 138、264 | 保留数据库发现、热日志、排他锁、配置代次与终态只收尾的区分。追加同文件异名及跨配置目录保护。 |
| `lifecycle.rs` 1558、`replacement.rs` 353、810、863–923 | 便携发布、Store 部署和原生安装各自保留路径、版本、来源、进程、取消和交接结果检查。分别加验本次快照。只在清审计时检查跨配置活跃归属，正常操作仍核对原构建配置。安装收尾短暂竞争时限时等待后重验。 |
| `connections.rs` 743、`portal_draft.rs` 50–89 | 草稿捕获和退休函数增加守卫生命周期。路径、归属、内容摘要和锁内重读继续生效。导入、删除、保存与草稿收尾不被退出打断。 |
| `commands.rs` 2626–2635、`useConnectionProcessGuard.ts` 33–111、`RunningProcessDialog.tsx` 92–93 | Claude 双桶 ID 格式校验保留，匹配预览提前领取。过期需重新检查，检查失败保留报错、取消和真正退出后的重试入口。 |
| `useConnectionPanel.ts` 488–496、729–735、814、1045–1080 | 删除、插件检查、保存、同伴操作、应用和错误回包绑定操作与当前副本。当前任务继续收到成功或失败提示，旧任务只能释放自己的忙碌状态。 |
| `manager_update.rs` 589、`portal.rs` 496–538、`useManagerUpdate.ts` 295 | 保留 macOS 固定路径、Linux 系统助手查找和非零退出失败处理。超时单独提示，原有 Windows 和 AppImage 动作保留。 |

在本次变动的 44 个生产路径中，语法树抽取出旧表达式 5,339 项和新表达式 5,664 项。旧项中 5,173 项原位匹配、77 项移位匹配，另 89 项按上表的行为去向核对。两个看似消失的函数为 `PortalDraft::capture` 和 `retire`，仍由带生命周期的 `PortalDraft` 提供。没有整项清退旧入口。

从 `2f73fd8` 对照至本轮，在 364 条变动生产路径中抽取旧表达式 25,483 项和新表达式 33,171 项。22,359 项原位匹配、1,428 项移位匹配，另 1,696 项存在语法差异。两轮解析均无报错。计数排除测试、示例和生成文件，覆盖分支、条件编译和错误传播等表达式。跨阶段部分沿用此前核销记录，匹配数量不能证明全部执行路径等价。

## 九道门禁

Windows x64 与 Ubuntu WSL x64 各先执行一次 `npm ci`。Windows 使用本机定制配置，Linux 使用 `src-tauri/tests/fixtures/portal-locked.json`。下表按执行顺序列出最后的有效结果，数字为通过数，括号内为原有忽略数。四组全部零失败。第九道为单独复跑，不重复累计。

| 命令 | Windows 默认 | Windows 定制 | Linux 默认 | Linux 定制 |
|---|---|---|---|---|
| `npm run build` | 通过 | 通过 | 通过 | 通过 |
| `npm run test:privacy` | Node 483，界面 872 | Node 483，界面 872 | Node 482，界面 872 | Node 482，界面 872 |
| `npm run test:dom-edge` | 12 组 | 12 组 | 12 组 | 12 组 |
| `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 4 | 4 | 4 | 4 |
| `cargo fmt --all -- --check` | 通过 | 通过 | 通过 | 通过 |
| `cargo check --workspace --all-targets --locked` | 通过 | 通过 | 通过 | 通过 |
| `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过 | 通过 | 通过 | 通过 |
| `cargo test --workspace --locked --no-fail-fast` | 1,389（47） | 1,394（48） | 1,308（32） | 1,313（32） |
| `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 81（1） | 86（1） | 80（0） | 85（0） |

第二道还跑了词库 8 项和 macOS 工具脚本。Windows 脚本 16 通过、4 项按平台跳过，Linux 脚本 17 通过、3 项按平台跳过。Linux 的 Node 主套件另有 1 项平台跳过。没有新增跳过项或忽略项。对照前轮四组工作区测试名、结果和重复次数，原通过项与忽略项完整保留，Windows 每组多 38 项、Linux 每组多 28 项。界面每组多 29 项。保留 npm 依赖脚本授权提示、Vite 主资源大小提示及定制版宿主入口支持范围提示。

Linux 默认配置首次严格 Clippy 检出非 Windows 条件编译展开后多余的布尔分支。修复后从第五道起复跑通过，Unix 直接采用路径组件比较，Windows 保留大小写别名复核。曾有两份隔离测试争用同一 Windows 测试二进制导致链接失败，改为顺序运行后在旧源码上复现了审计前中断，最终用例通过。没有放宽任何校验或更改原测试断言。

## 补充验证和边界

- Windows 实际 WebView2 窗口在默认及定制配置分别运行数字回环和 localhost。四次 `windows_verification_uses_native_budget_confirmation_and_report` 全部通过。受限配置的独立门户窗口也通过。测试使用隔离资料、内存凭据和本地服务。没有启动原厂客户端或真实安装器。
- Apple Silicon 和 Intel macOS 的工作区与所有目标交叉检查包含 `cca-app-manager/macos-webview-test`。Windows ARM64 定制构建和 Linux ARM64 全工作区交叉检查也通过，后者包含桌面 GUI。TypeScript 未使用变量和参数检查、工作流入口检查及文档本地链接检查均通过。
- macOS 的 AppKit、WKWebView、系统钥匙串、签名、DMG、离线运行时和两种架构的实际安装仍按交接清单验证。Windows ARM64 和 Linux ARM64 仍缺目标机运行证据。Ubuntu WSL 不能覆盖物理桌面焦点、锁定的系统密码提示和全部受限进程目录行为。门户实际成功读取系统凭据的首次耗时和既有安装包体积预算继续单列，本轮没有重打安装包。

## 三端五版三语言实包

使用以下命令运行已在本地备妥的 Windows 夹具。原件和用户数据均不进入 Git。安装目标是本轮新建的隔离目录，原厂应用保持关闭。

```sh
cargo run --release --locked -p workbench --features traditional --example phase3_matrix -j 1 -- .git/phase3-matrix
```

| 客户端 | 应用版本 | zh-CN | zh-TW | zh-HK |
|---|---|---|---|---|
| Antigravity | 2.41.1、2.41.3、2.42.0、2.43.0、2.43.1 | 5/5 | 5/5 | 5/5 |
| Claude | 19.39161.1、19.39161.7、19.56994.1、20.3155.1、20.3155.2 | 5/5 | 5/5 | 5/5 |
| Codex | 26.1209.32027、26.1212.21740、26.1212.32238、26.1212.42035、26.1215.22330 | 5/5 | 5/5 | 5/5 |

第一轮所有归档均完成往返，但 Claude 19.56994.1 仅返回本机初始基线。Windows 独立签名检查返回有效，没有据此替代产品验证，也没有修改超时或放宽签名条件。在全部修复合并后重新执行完整矩阵，生产验证器对 15 份原件均返回 `VerifiedOfficialBaseline`。第一次未达到该标准的确切原因未确定。

[本轮 45 项回执](phase-0-4-recovery-review-fixtures.json)逐项对照[上一轮](phase-0-4-cross-review-fixtures.json)。每条修改或插入内容和归档头均在安装后与计划值比较，完整还原后主包、适用的副包、宿主与外置树按原始摘要核验。两轮记录的主包编辑数、还原摘要和宿主摘要全部相同。Claude 与 Codex 的 30 个组合头与上次完全相同。Antigravity 的 15 个组合头含运行时临时路径，按每轮独立的计划值复核。组合矩阵验证归档和事务，对原生宿主运行、焦点或钥匙串交互不作推断。

管理器各处均为 `1.0.0`，603 个锁定包的版本、来源与校验值未变。没有操作标签、远端、发布或正式兼容快照。
