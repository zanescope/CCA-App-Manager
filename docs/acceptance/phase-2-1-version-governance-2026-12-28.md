# CCA-App-Manager Phase 2.1 版本治理验收

基线为本地 `84e3ecc`。本轮沿用[架构评审（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)的 §1.2、§3.2.1、§3.3、§3.6、§4.2、§4.4、§5、§6.0 和[上一轮验收](phase-2-acceptance-2026-12-28.md)。本轮只处理版本、安装来源、更新与回退决策。没有改写三端注入管线或启动 Phase 3。

## 如何读版本

打开三端任一客户端的安装区域。主版本表示所选副本的应用版本。展开“查看版本来源”或“对照多个安装实例”，核对当前副本、包版本与来源。打开版本选择中的“安装包详情”，可以核对目录标签、平台、包格式、目录发布时间、来源、摘要及签名状态。目录固定摘要和安装时的发布者验证分开显示。

| 客户端 | 夹具中的应用版本 | 其他数字 | 解释 |
| --- | --- | --- | --- |
| Codex | 26.1209.32027 | 26.1209.2770.0 | Windows 注册包的版本。两个数字属于同一份安装。 |
| Claude | 18.35363.2 | 18.35363.2.0 | 样本中应用版本恰好少一个尾零。其他构建不能用这一规律推断。 |
| Antigravity | 2.40.0 | 未取得包号 | 缺少包版本不会生成一个虚构的 MSIX 号。用户版和系统版按实际安装位置分开。 |

样本来自 `tests/fixtures/client_version_governance.json`，不代表线上最新版本。商店版指安装渠道。商店已安装包版本来自本机注册，不能据此断定线上商店的最高可用版本。便携版来源包是创建或同步该副本时的记录，后续更新商店原版不会替换此记录。

### 选择操作

| 应用和包的变化 | 管理器处理 |
| --- | --- |
| 有明确的应用升级，包方向相容 | 按当前安装轨道升级。Windows 商店部署核对实际包和内层应用。 |
| 应用相同、包升高 | 显示包修订，须主动确认。Claude 可从本机商店版同步到选中便携副本。 |
| 应用与包相同、可比的原始安装包摘要改变 | 提示同版包变化。只有通过原有验证和用户确认后才允许重装。 |
| 同版且未发现变化 | 保留显式重装入口。 |
| 应用降低，或同应用下包降低 | 禁止静默覆盖。支持回退的轨道走风险确认、配置和 SQLite 一致性快照。Claude 本机商店同步不承担降级。 |
| 应用升高但包降低、证据冲突、内层无法核实 | 不自动部署。保留下载或重新核验入口。新目录声明与实包不一致会停止导出。 |

## 核销表

| 工作 | 实现位置 | 主要验证 |
| --- | --- | --- |
| 2.1-A，§6.0 | `040cc90` 固定五个客户端安装样本及八种 Codex 迁移方向。保留既有旧目录、旧单包和双副本用例。 | `store_upgrade.rs`、`tests/frontend/client-version-governance.test.ts` 共用向量。 |
| 2.1-B，§3.3、§4.2 | `workbench/src/scan/{versions,claude}.rs`、`scan.rs`、`coordinator/{portable,claude_portable}.rs`。应用版本、包版本、来源包、架构、格式、依据和冲突按实际根记录。macOS 的短版本与构建号分开。 | `scan/version_tests.rs` 复核旧记录、双副本、Linux 安装位置、macOS、已汉化副本及新旧来源冲突。 |
| 2.1-C，§3.3.1、§4.4 | `mirror-kit/scripts/lib/{catalog-entry,desktop-history,codex-msix,sparkle}.mjs`、`probe-upstream.mjs`、离线签名和发布预检脚本、`installer/src/manifest.rs`、`download/release_history.rs`。目录保持 v1 与原查找键。已知应用按版本选最高包修订，未知应用保留可追溯标签。 | `scripts/test-{compatibility,mirror-kit,mirror-kit-phase2}.mjs`、`manifest::package_metadata_tests`、`release_history::tests`、`catalog-version-order.test.ts`。 |
| 2.1-D，§4.2、§4.4 | `ClientVersionDetails.tsx`、`clientMetadata.ts`、`LocalizationPage.tsx`、`SidebarClientHeroCard.tsx`、`CatalogVersionCard.tsx` 和 `CatalogReplacementPanel.tsx` 共用证据，显示包修订、普通更新与回退差异。 | `catalog-versions.test.jsx`、`workbench.test.jsx`、`catalog-download.test.jsx` 覆盖两套布局、未知、缓存、隐私和多副本。 |
| 2.1-E，§3.3.3、§3.6 | `versionDecision.ts`、`clientUpdates.ts`、`catalogTargets.ts`、`useArtifactInstall.ts`、`useCatalogReplacement.ts`、`useClaudeRuntime.ts`。原标签用于下载、保存选择和缓存。只有应用版本能满足运行组件等待条件。 | `version-actions.test.tsx`、`claude-runtime.test.jsx`、`catalog-replacement.test.jsx` 核对过期票据、旧标签、更新后重读、并存副本和确认边界。 |
| 2.1-E，§3.3.3、§4.4 | `download.rs`、`installer_trust.rs`、`store_upgrade.rs`、`coordinator/{lifecycle,replacement,claude_portable}.rs`。导出核验实包，普通部署和回退审批重新核对实体、版本、包身份与架构。 | `download/artifact_format_tests.rs`、`store_upgrade::tests`、`coordinator/replacement/tests.rs`、`claude_handoff_tests.rs`，含应用升包降、应用降包升、ZIP 带旧商店清单、确认后目录被移走。 |
| 2.1-F，§5、§6 | `src-tauri/src/{commands,lib}.rs`、`src/shared/ipc/{generated,lifecycle}.ts`。119 个旧命令的参数和返回类型声明逐项比对未变。新增 `sync_claude_portable_release` 校验主窗口、选择锁、活动根和预期商店包号。 | `src-tauri/tests/ipc_contract.rs`、默认和定制构建用例、下方门禁与分支清点。 |

## 兼容和数据安全

- 目录仍为 `schemaVersion: 1`。新字段 `appVersion`、`packageVersion` 和 `packageFormat` 可省略，`version` 保持旧查找语义。原始清单字节用于摘要验证，版本投影与摘要校验分离。旧读端对未知字段的处理用源码及兼容夹具核对。没有在本机安装历史发行版。
- R1–R2 的物理根、配置原始字节和持久化动作没有更名。R3–R4 的旧暂存读端、未结算保护、BackupSet v1 和 Intent 长度限制不变。新证据存于扫描报告、可选登记字段或健康交接，未塞入 Intent。
- R5 保留三代标记读取及先还原原件的前提。R6–R7 没有变更线路、用户配置或凭据归属规则。R8 保留只读扫描，显示缓存不能授予安装权，执行路径复核实体和实际字节。
- 复用 Phase 1 的 jscpd 5.4.4 参数。按提交归档统计，协调层与前端功能目录为 375、150 行重复，和 Phase 2 相同，较 Phase 0 分别降低 27.2% 和 41.2%。未排除内部测试。
- Codex 继续校验受管目录、扁平化副本与启动器，Claude 主副归档和商店来源绑定分开，Antigravity 保留用户版、系统版及 Linux 发行版识别。原三端安全、回退、语言与模型相关回归照常运行。

## 九道门禁

Windows x64 下按表中顺序完整复跑。首轮第八道有 7 项 MSIX 集成测试失败。排查发现两组模拟包没有处理器架构声明，且一项测试把包号截断作为内层版本，与模拟安装后的回读值矛盾。`1d2cfea` 把夹具改成分别提供架构、包号和内层应用版本。两份测试文件的旧断言逐条保留，新增测试拒绝缺架构、异架构和较低的内层应用。没有降低产品校验。定向复验 48 项通过、1 项旧忽略，随后从第一道重新执行。

| 顺序 | 命令 | 结果 |
| --- | --- | --- |
| 1 | `npm run build` | 通过。9 个词库、TypeScript 和 Vite 构建完成。主脚本 524.15 kB，Vite 提示超过 500 kB，保留原阈值 |
| 2 | `npm run test:privacy` | 通过。Node 三组通过 8、15、475 项。前端 30 个文件、809 项通过。原有 3 项 macOS 专项及 1 项依赖创建链接权限的测试未运行 |
| 3 | `npm run test:dom-edge` | 通过。12 组真实浏览器测试，含三种中文区域 |
| 4 | `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 通过。4/4，镜像冷下载、离线复用和重复扫描通过。深度清理 76 项检查，12 次合成预览，0 次真实删除 |
| 5 | `cargo fmt --all -- --check` | 通过 |
| 6 | `cargo check --workspace --all-targets --locked` | 通过 |
| 7 | `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过，零警告 |
| 8 | `cargo test --workspace --locked --no-fail-fast` | 通过。78 组，1,217 项通过，0 失败，47 项原有忽略 |
| 9 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 通过。构建配置、连接与 IPC 专项合计 79 项通过，1 项原有签名源测试忽略 |

对照 `84e3ecc` 的同口径执行记录，原 1,188 条 Rust 通过用例全部仍通过，新增 29 条，47 条忽略名单完全一致。前端从 755 条增至 809 条。第九道的专项复验不累加到工作区总数。macOS ARM64 和 Linux x64 各自运行了带目标参数的全工作区 `cargo check --all-targets --locked`，更新夹具后再次通过。

加跑现有 `CCA_FLAVOR_CONFIG` 的第九道，84 项通过、1 项原有忽略。默认配置的 79 项均保留，另有 5 项门户开关用例。定制构建提示 Codex 侧栏有选装条件，Claude 直连原生菜单、托盘及 Antigravity 桌面状态栏仍需宿主提供支持。没有更改构建配置。

## 本地提交与验收边界

| 本地提交 | 变更 |
| --- | --- |
| `84e3ecc` | Phase 2 已验收基线 |
| `040cc90` | 固定三端版本号样本与版本变化矩阵 |
| `bd817b4` | 旧目录兼容、双版本字段及离线签名约束 |
| `c13251a` | 本机扫描、便携来源证明与 Claude 受控同步 |
| `861cd03` | 导出、架构、包与应用版本校验及回退保护 |
| `401b2ff` | 新增明确绑定版本和目标根的 IPC，保留旧命令 |
| `f411336` | 双布局、安装实例对照、历史选择与用户确认 |
| `1d2cfea` | 修正模拟 MSIX 的身份信息并增加缺失、错误架构及内层降级拒绝验证 |

[macOS 实机交接](macos-handoff-2026-12-18.md#phase-21-版本治理交接)已列明源码核对方法、只读检查、必须隔离的操作和交回字段。未获得 Apple Silicon 或 Intel 真机的新回执，保留 Q30 的原计数。交接包只包含本地提交的源码与文档，没有发布到远端。

Windows 的真实安装向导、管理员授权、商店更新、原生应用菜单与回退后启动仍需在独立候选环境验证。Linux 与 macOS 的桌面、钥匙串和 Windows ARM64 原生投递按后续平台计划处理。付费模型调用、正式兼容快照、线上目录发布及定制仓库的来源固定未执行。管理器版本维持 1.0.0，Cargo.lock、前端清单、安装包配置及发布工作流未改。

## 逐分支核销

用 Tree-sitter 对照 `84e3ecc` 和 `f411336`，涵盖 46 个有变化的 Rust、JS、TS 生产源文件，排除测试、样本与生成的 IPC。统计条件、循环、匹配、错误、异常、结果传播和条件编译节点。旧版共 3,545 个，其中 3,352 个在原函数匹配，61 个在其他位置同类型同条件匹配，132 个需人工核销的改写节点列在下表。新代码 4,003 个节点，解析错误为零。相同行号可能对应多个节点。语法比对用于定位，行为另以回归测试核对。

| 原文件 | 原行 | 新落点与保留行为 |
| --- | --- | --- |
| `crates/workbench/src/coordinator/claude_portable.rs` | 259、260、283、536、540、620×2、759 | 保留只更新已登记便携目标、语言和插件交接、来源阻断及中断恢复。新路径核对当前实体、预期应用、预期包、暂存应用。目标被移走则终止。旧入口不授予同版修订权。 |
| `crates/workbench/src/coordinator/lifecycle.rs` | 1419、1426 | Codex 暂存后复核发布者、应用、来源包与架构。旧三段标签也不能绕过来源包回退检查，目录包修订只走确认流程，用户手动导入保持独立。 |
| `crates/workbench/src/coordinator/portable.rs` | 617 | 按原事务恢复并发布 Codex 副本，登记时保留来源证据。扁平化布局、启动器与原件校验不变。 |
| `crates/workbench/src/coordinator/replacement.rs` | 270、436、444、681 | 预览与提交按实体目录和原件摘要重新核对。应用和包两个方向分别参与决策，快照沿用实际发生回退的版本对，IPC 以应用为主。原用户授权、进程退出和健康确认仍有效。 |
| `crates/workbench/src/download.rs` | 450、834、963、1044 | 保留标签、应用、平台三元查找及多解拒绝。镜像附件解析只在受支持路径生效。校验新声明、包架构和实际内容后再导出及发放下载记录。 |
| `crates/workbench/src/download/release_history.rs` | 105、203、272 | 旧目录仍按原规则识别同日标签、公开资产及同包别名。显式元数据按独立应用排序和修订去重，补全公共源历史时保留同摘要的原证据。 |
| `crates/workbench/src/installer_trust.rs` | 259、499×2、523、524 | 记录读取收敛到 reviewed_entry，保留文件、摘要、平台和原生发布者校验。启动以目标应用版本复核，不能凭包号授权。 |
| `crates/workbench/src/scan.rs` | 293、352、360、364、530、531、534、577、679 | 发现过程保留系统注册、便携清单、可执行文件绑定、异常警告及活动根排序。只在无应用材料的旧根目录显示入口保留旧回读。新扫描分开保存应用、包和推断证据。 |
| `crates/workbench/src/scan/claude.rs` | 26、30、102、289 | 优先主归档，保留副归档与不可用分支。商店包原始四段值独立记录，官网、商店和便携轨道继续按原选择优先级切换。 |
| `crates/workbench/src/store_upgrade.rs` | 908、971、972、1061、1083、1111、1251、1254、1259、1264、1333、1359 | 包降与应用降均需用户确认。普通部署两轴都核对，未知与冲突阻断。重装后核实实际应用和包，保留权限、超时、错误及审计处理。回执不再把包号写成应用号。 |
| `mirror-kit/scripts/lib/codex-msix.mjs` | 12 | 保留架构、响应元数据和构建关联检查。仅同构建的版本源可以补全应用标签。 |
| `mirror-kit/scripts/lib/desktop-history.mjs` | 13、16、31 | 保留稳定性、摘要、旧标签与不可变对象约束。相同已知应用按最高修订去重，缺少应用证据时保留旧标签位置。 |
| `mirror-kit/scripts/probe-upstream.mjs` | 222 | 保留上游候选解析、历史、完整性和目标隔离。包修订独立保留对象名，避免覆盖旧资产。 |
| `scripts/publish-compatibility.mjs` | 115 | 原稳定版、数量、版本与摘要限制迁入 acceptDesktopRelease，并增加应用版本与包号的独立限制。离线签名与发布预检使用同一个校验器。 |
| `src/features/connections/ClientPortalPage.tsx` | 213 | 门户沿用实际安装状态和插件信息，版本从当前选中的应用证据读取。 |
| `src/features/lifecycle/CatalogVersionCard.tsx` | 78、81、85、86×2 | 版本列表以应用为主，原始标签仍用于选择、下载与缓存。包号、架构、来源、摘要和签名状态另列。可疑或未知版本保留受限下载核验。 |
| `src/features/lifecycle/catalogTargets.ts` | 45 | 保存目标仍绑定旧查找键与摘要。重新评估更新方向，失效目标不自动选择其它包。 |
| `src/features/lifecycle/clientUpdates.ts` | 34、35、67、70、71、76、82、83、85、88、91、97、310、350、367、386、397、398、399、401、404、606、607×2、611、612 | 比较、同日混排、已安装副本、实测版本和 Claude 本机同步分别接入 versionDecision、clientVersionEvidence 及按应用去重的窗口。普通安装、修订、回退、冲突和未知分流。 |
| `src/features/lifecycle/useArtifactInstall.ts` | 148、510、798、926 | 保留原生、商店、便携的执行差异及进程重试。未决包只核验，Claude 运行时只接受实际应用版本，同应用修订须单独确认。 |
| `src/features/lifecycle/useCatalogReplacement.ts` | 56、61、71×2、74、76、81、83×2、84、86、224 | 原手写同版或更低判断由 decideVersion 接管。保留受管目录与下载实物一致、主轨道选择、二次确认和过期票据回收。新票据的应用与包均须一致。 |
| `src/features/lifecycle/useClaudeRuntime.ts` | 60、104 | 仅按当前 Claude 实例与真实应用版本判断等待是否完成，避免另一个商店副本提前满足条件。 |
| `src/features/lifecycle/useInstallerCatalog.ts` | 223 | 目录更新提示按实际决策生成。包修订、重打包和冲突不会显示普通升级提示。 |
| `src/features/localization/ClaudeTrackNotice.tsx` | 128 | 网站、商店、便携及系统实例的标签使用各自证据，保留路径隐私与切换限制。 |
| `src/features/localization/LocalizationPage.tsx` | 131、134、138、280、281、284、285、286、287、294、340 | 保留原检测、选中目标、安装、刷新和缓存动作。已安装应用和包号分区展示，旧扫描缺证据时提示复核。 |
| `src/features/localization/SidebarAppManagementPage.tsx` | 168、307、320 | 三端入口统一取实际应用版本，保留安装状态、语言和 CLI 提示。 |
| `src/features/localization/SidebarClientHeroCard.tsx` | 158、174、176、262、265 | 主标题使用应用版本，安装包单列。保留旧包状态和检查更新入口，同步提示区别于在线下载。 |
| `src/features/localization/clientMetadata.ts` | 98、101 | 两布局共用按当前实体核对的版本来源。旧 Codex 商店扫描缺少专用应用证据时不再把包号当作应用号。 |

原生产代码中两处旧函数有变化。原 `CatalogEvidence::remember_download` 的运行时登记改由 `record_download` 保存额外的目录证据，旧测试适配入口仍调用同一实现。原 `useCatalogReplacement.ts::sameOrOlder` 的同版及降级比较迁至 `versionDecision.ts::decideVersion`，预览后另核对两组版本。未启动 Phase 4 清退。
