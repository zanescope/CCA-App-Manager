# CCA-App-Manager Phase 2 联合验收

本次从本地提交 `809668761421c651e4fc0e9f7c9a3f52ee4b218f` 开始。沿用已冻结的工作树和单独完成的 macOS 合流。范围以[架构评审（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)第六章 Phase 2 为准。签名测试只用临时夹具，未签发正式快照、运行发布流程或写入远端。

## 功能和故障复核

| 蓝图条款 | 实现位置和行为 | 证据 |
| --- | --- | --- |
| §3.3.1，§4.4，Phase 2.1 | `mirror-kit/scripts/lib/{upstream-http,msstore,codex-msix,sparkle}.mjs`、`probe-upstream.mjs`。逐跳检查目标和 DNS 实际返回地址，限制 HTTP 例外、超时、流大小及响应释放。按架构核对包身份，隔离单目标故障，摘要冲突保持硬失败。 | `scripts/test-mirror-kit.mjs`、`scripts/test-mirror-kit-phase2.mjs`，覆盖本地响应、跳转、超时、架构、多个 Appcast 条目和旧响应。 |
| §3.3.1，Phase 2.1 | `desktop-history.mjs`、`catalog.mjs`、`scripts/{publish,sign}-compatibility.mjs`。同应用同平台按数值版本和摘要去重，最多五个稳定版。保留不足五版的真实数量。镜像来源由发布方配置，首发预检区分 404 与其他错误。 | `scripts/test-compatibility.mjs` 覆盖本地五版目录和验签，`test-mirror-kit-phase2.mjs` 覆盖陈旧响应和镜像历史。 |
| §3.3.1，Phase 2.1–2.2 | `download.rs`、`download/release_history.rs`、`useInstallerCatalog.ts`、`InstallerCatalogSection.tsx`、`clientUpdates.ts`。固定摘要目录保持原字节。公共单版目录识别数字刷新参数，GitHub API 直连，历史只用带摘要的已上传资产。Codex 同日应用标签和包标签不比较两套独立构建号。 | `release_history::tests`、`tests/frontend/catalog-history.test.ts`、`catalog-replacement.test.jsx`，结合签名、默认、代理和手动刷新路径。 |
| §3.3.1，Phase 2.2 | `crates/foundation/client_version.rs` 与 `mirror-kit/scripts/lib/client-version.mjs` 统一预发布数字段、稳定版、构建元数据和尾零。安装器、Claude 目录、管理器更新、兼容规则、目录历史及离线签名共用语义。MSIX 清单身份仍按四段整数核实。 | `tests/fixtures/client_versions.json`、`installer/src/version.rs`、`manager_update.rs`、`compatibility_feed/tests.rs`、`scripts/test-compatibility.mjs`。 |
| §3.2.1，§4.2，Phase 2.2 | `compatibility_feed.rs`、`compatibility_feed/retention.rs`、`compatibility/{policy,mod,recovery}.rs`。全部命中规则取交集，最低管理器版本取最高。资产前写入签名下界，断网保留禁令并可续取。按代次锁存过期，直连 HTTPS 时间样本仅作用于该代。过期时只保留负面规则和已验签词库，主动恢复确认不撤销禁令。 | `compatibility_feed/tests.rs` 覆盖旧缓存迁移、同代冲突、断网、过期、跨年回拨与更高代次。 `compatibility/reconcile_tests.rs` 覆盖过期与待下载并发、锁内复核。 |
| §4.2、§4.4，Phase 2.2 | `compatibility/{reconcile,config_plugin,handoff}.rs`、`scan/capabilities.rs`、`clientMetadata.ts`。预期门户配置与原生模块进入校验，按物理安装和多归档材料隔离报告。过期横幅、同步和部分汉化提示不写入偏好。 | `reconcile_tests.rs`、`tests/frontend/{client-compatibility,workbench}.test.jsx`、`suite_a_claude_antigravity.rs` 和 `claude_handoff_tests.rs`。 |
| §3.3.2，Phase 2.3 | `download/package_cache.rs`、`manager_update/tickets.rs`、`coordinator/claude_runtime/mod.rs`、`src-tauri/src/lib.rs`。缓存包总预算 1,500,000,000 字节，按客户端保留至多三包。正在传输、安装、已预约的内容暂免驱逐，启动和后台每五分钟复查，未完成下载不当成已验包。 | `package_cache::tests` 验证命中再排序、并发占用、租约释放后无新下载也能回收、重启和非缓存文件。 |
| §3.3.2–3，Phase 2.3 | `electron-state/src/{baseline,backup_gc}.rs`。同版本官方重包重验签名、结构和归档完整性，未结算事务阻断基线更换和清理。保留活动集和一个前代。 | `electron-state/src/tests/retention_signing.rs`、`coordinator/replacement/tests.rs`。 |
| §3.3.3，§3.6，Phase 2.3 | `coordinator/downgrade.rs` 和 `downgrade/{homes,archive,restore}.rs`。限定配置目录和文件，快照按块加密，凭据库访问在文件锁外。SQLite 只在临时副本中核验已提交 WAL、完整性与一致性。恢复重验清单、连接代次、进程、现场摘要并使用事务恢复。 | `downgrade/tests.rs`、`workbench/tests/downgrade_snapshots.rs`，含热日志、损坏归档、凭据跨代、写入中断、用户新增文件和最后一次探测中的竞争。 |
| §3.3.3，§4.4，Phase 2.3 | `coordinator/replacement.rs`、`coordinator/lifecycle.rs`、`store_upgrade.rs`、`installer_trust.rs`、`installer/src/native_installer.rs`。预览绑定来源、实包、选中根、版本和确认。程序卸载限定 Claude Squirrel L1。受控 MSIX 同验包及内层版本，提权超时留存，后续启动核实再清理。同版和回退均有健康确认。 | `replacement/tests.rs` 跑通 3.0.5 → 3.0.2 → 同版重装 → 3.0.5，并验证独立目录和原件不变。 `store_upgrade::tests`、`installer/tests/suite_e_offline/cli_native.rs` 验证超时、同版歧义、重入和事务归属。 |
| §3.3.3，Phase 2.3 | `scan/tracks.rs`、`claude_protocol.rs`、`active_installation.rs`、`src/features/lifecycle/{useCatalogReplacement,CatalogReplacementPanel}.*`、`src-tauri/src/{commands,portal,lib}.rs`。单副本兼容旧选择，多副本绑定实体。确认正常启动后重新探测，分层恢复 Intent。没有可信基线时不授予静默写入权限。 | `scan::tracks::tests`、`catalog-replacement.test.jsx`、`src-tauri/tests/ipc_contract.rs`、`reconcile_tests.rs`。 |
| §5、§6.0 | 保留三端专有路径、旧标记、曾用 IPC 和活跃测试消费者。本阶段未替换 ASAR 注入或 JS 匹配算法，未提前清退 §5.4 代码。 | 下方分支记录、重复行对照、九道门禁与同口径测试清点。 |

## 九道门禁

在 Windows x64 宿主按顺序执行。使用已有的 Codex Webview 和 Claude 运行时夹具。Cargo 工作区测试使用独立的本地目标目录并关闭测试调试信息。以下通过项均返回退出码 0。

| 顺序 | 命令 | 实测 |
| --- | --- | --- |
| 1 | `npm run build` | TypeScript、Vite 构建和 9 个词库清单通过 |
| 2 | `npm run test:privacy` | Node 三组分别通过 8、15、468 项，4 项原有跳过。前端 27 个文件、755 项通过 |
| 3 | `npm run test:dom-edge` | 12 组真实浏览器回归通过 |
| 4 | `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 4/4。深度清理检查 76 项、合成预览 12 次、执行 0 次。Claude 阻断对照返回预期 403，冷镜像、导出、离线安装和复扫通过 |
| 5 | `cargo fmt --all -- --check` | 格式检查通过 |
| 6 | `cargo check --workspace --all-targets --locked` | 工作区全部目标通过 |
| 7 | `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 零警告通过 |
| 8 | `cargo test --workspace --locked --no-fail-fast` | 78 组，1,188 项通过、0 失败、47 项原有忽略 |
| 9 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 构建配置 32 项、连接 44 项、IPC 3 项通过。1 项原有正式签名源测试忽略 |

与同一工作区的 Phase 1 联合验收日志逐名对照，原有 1,128 条 Rust 通过用例和 47 条忽略用例都在本次名单中，净增 60 条通过用例。第九道的 79 条通过用例单独计数。Node 的跳过包括 3 项 macOS 专用用例和 1 项宿主无法创建链接的用例。没有新增跳过或忽略标记。

- 已重新导出 `src/shared/ipc/generated.ts` 并通过契约核验。九个新增命令均经 Tauri 真实分发测试，主窗口验证参数和拒绝路径，辅助窗口无权读取或丢弃确认信息。
- Linux x64 和 macOS ARM64 均用本地交叉工具链运行 `cargo check --workspace --all-targets --locked` 并指定对应目标。最终复验无警告。
- 按 Phase 1 相同的 jscpd 5.4.4 参数 `--min-tokens 50 --min-lines 5 --max-lines 10000 --max-gap-lines 0 --mode mild`对提交源码归档取样，`coordinator` 375 行、`src/features` 150 行重复，分别比 Phase 0 的 515、255 行低 27.2% 和 41.2%。对比联合验收的 368、150 行，协调层增加 7 行，均满足降低 25% 的要求。
- 根工作区、前端、Tauri 与锁文件中的版本均维持 1.0.0。Cargo.lock 的 598 个包逐项比对名称、版本、来源和校验值一致，仅新增 3 条引用现有依赖的关系。
- 使用本地现有 `CCA_FLAVOR_CONFIG` 加跑第九道，84 项通过、1 项原有忽略。默认配置的 79 项全部保留，多出的 5 项由门户开关启用。构建脚本提示 Codex 的固定 Windows 便携版本支持选装侧栏，Claude 直接原生菜单与托盘注册、Antigravity 桌面状态栏仍有宿主能力边界。没有通过更换品牌或版本绕过限制。

## 红线与保留能力

| 约束 | 本轮核对和用例 |
| --- | --- |
| R1 | 读写分别沿用 `flavor_state_id` 与 `canonical_install_root_id` 的原始字节。新恢复授权额外绑定实体根和构建。见 `disk_contracts_preserve_flavor_bytes_raw_actions_and_generation_one_recovery`、`separate_replacement_uses_the_selected_prior_physical_intent_only_after_health`。 |
| R2 | 没有重写既有事务或审计的 action。原始动作和展示层分离，保留 `display_labels_preserve_internal_operation_identity` 与旧磁盘夹具。 |
| R3 | 保留旧便携暂存恢复入口，待结算事务阻止备份清理。见 `portable_clone_concurrent_first_creation_and_interrupted_staging_recovery`、`retention_protects_unresolved_work_and_retries_interrupted_audit`。 |
| R4 | BackupSet 清单仍为 v1。Intent 写入必须小于 8192 字节。安装交接、恢复授权、过期锁存以及动态提示均独立保存或仅在内存传递。见 `writing_at_or_over_the_legacy_limit_preserves_the_last_readable_file`。 |
| R5 | 保留 Codex v1–v3 标记读端和旧版先还原原件的前提。见 `historical_sidebar_marker_readers_preserve_all_three_generations`、`legacy_plan_requires_the_exact_original_triplet_before_accepting_a_new_layer`。 |
| R6 | 用户切线和改 Key 的受管字段边界不变。显式快照回放另需预览和确认，核验预览后的改动，保留未纳入清单的新文件。见 `portal_edit_never_adopts_post_switch_configuration_or_oauth`、`a_database_only_snapshot_preserves_a_later_user_created_profile`。 |
| R7 | 连接、凭据与路由的代次不能拼接。见 `credentials_and_configuration_cannot_be_recombined_across_restore_generations`、`a_connection_revision_changed_during_the_last_probe_blocks_the_restore` 和三端门户切换回归。 |
| R8 | 查看和预览不触发同步、创建快照、更新 LRU 或写用户配置。到期锁存由同步或明确状态更新执行。见 `expired_keeps_vetoes_and_signed_packs_without_writing_on_read`、`downgrade_snapshots.rs` 和只读探测用例。 |

本轮没有更换 AsarOverlay、Oxc 或受改 JS 的生成路径。沿用现有三端样本与完整性回归。Codex 保留便携布局、启动器及同步路径。Claude 主副归档分开处理，现有增强项无法完整翻译时提示保留原文。Antigravity 保留单归档、正文保护、两种模型协议以及原生凭据读取。此次没有执行 Phase 3 的语义改写和新版变异测试。

## 验收范围与后续时间

- 本轮验证本地镜像目录聚合、临时签名夹具、真实镜像的 Claude 运行时下载和离线复用。没有签发或公开正式五版目录。某个平台上游不足五份可核验包时，界面显示已取得的版本。不能从本地夹具推断每个线上平台已有五份可下载原件。
- 下次 Windows 候选包验收时，在独立测试环境核对原生模型菜单快速切换后的显示、CLI 恢复委派、Squirrel 取消和实际 L1、MSIX 管理员交互与超时恢复。需要实际 v1/v2 安装件与对应 BackupSet 才能复验历史标记原地升级。若同版部署超时且没有足以确认进程退出的证据，保留暂存目录。
- Linux x64 和 macOS ARM64 交叉编译覆盖类型和条件分支。Phase 4 的真机验收仍须核验系统钥匙串、桌面安装、应用启动、Windows ARM64、macOS 双应用目录与 Linux 多实例行为。未用临时 HOME 启动原厂 Claude。
- 实际模型推理、计费、压缩、工具往返和跨组委派待获得专门的真实调用授权后验证。本轮不访问真实密钥。旧 V4 缺少归属证据及宿主未提供 SDK 绑定的情况继续保守处理。
- 只读核对定制构建仓库 `76c913d7`，其上游仍固定在 `434751f`。待构建端可以取得获准的源提交后再对齐，并重新验收该候选包。没有变更该仓库或任何发布开关。

## 本地提交链

| SHA | 任务 |
| --- | --- |
| `8096687` | 已验收的 Phase 1 联合基线 |
| `977132f` | 镜像传输边界、历史聚合、发布预检与离线签名夹具 |
| `81b79d0` | 安装器进程身份、原生交接与共用版本比较 |
| `3a4b73f` | 同版官方重包验证、备份保留与未结算保护 |
| `d2f4a24` | 稳定版窗口、同日 MSIX 标签顺序和签名端版本一致性 |
| `73adbd7` | 否决下界、资产续取、按代次锁存过期 |
| `91040a6` | 工作台快照、恢复、缓存、安装轨道与兼容策略 |
| `524abd7` | Tauri 主窗口、健康交接、IPC 契约和生成类型 |
| `22a2b8e` | 副本选择、二次确认、词库提示和恢复交互 |

本文件作为独立的 Phase 2 验收提交，代码终点为 `22a2b8e`。

## 旧分支与消费者核销

对 `8096687` 与 `22a2b8e` 的 78 个变更生产源文件，用 Tree-sitter 比对 Rust、JS 和 TS 的条件、分支、错误返回、传播、异常和条件编译。剔除测试、夹具及生成的 IPC 定义。旧代码共 5,220 个节点，其中 4,763 个同函数同条件，288 个在其他位置找到相同类型和条件，另有 169 个改写节点。新代码有 6,480 个节点。下表按原文件列出改写行和行为核对结果，同一行多个节点重复计数。语法匹配用于定位复核范围，行为以代码和测试为依据。

| 原文件 | 原行号 | 核对结果 |
| --- | --- | --- |
| `crates/adapters/claude/src/lib.rs` | 201、204、205、209、210、219、220、225、226、227 | Claude 的 app-* 目录继续返回原数值元组，比较进入 client_version::parse 和 compare_dotted_versions。非法目录排在有效目录之后，平局仍按路径文字排序。 |
| `crates/engines/electron-state/src/baseline.rs` | 1226、1375 | classify_baseline 仅在版本确实变化、无标记且已验签时允许重定向框架。相同版本额外要求原布局和主副包完整性。 |
| `crates/engines/installer/src/native_installer.rs` | 426、481、491、524×2 | run_or_reconcile_native_installer、prior_satisfies、settle_reviewed_desktop_handoff。旧意图先结算，保留同版拖拽防误认和降级拒绝。仅经复核的事务例外。执行成功和异常均在重获锁并核对意图后处理。 |
| `crates/engines/installer/src/version.rs` | 46、47 | crates/foundation/client_version.rs 保留纯数值补零、预发布两向排序、任意长度预发布编号和非法输入拒绝。旧模块继续导出比较接口。 |
| `crates/workbench/src/compatibility/config_plugin.rs` | 61 | inspect_config_plugin 与 Policy::resolve 使用同一份本地规则，过期、待下载和健康待确认都阻止自动部署。 |
| `crates/workbench/src/compatibility/mod.rs` | 158 | refresh_with_mirror 保留原缓存警告，有有效旧版时报告同步失败，空缓存仍暂停写入。 |
| `crates/workbench/src/compatibility/policy.rs` | 111 | enforce 同时查 restrictions 中的当前规则和保留禁令，坏缓存拒写。无相关规则时保持原路径。 |
| `crates/workbench/src/compatibility/reconcile.rs` | 248、514、582 | RunState::check_client 的探测键包括物理根、主副归档、原生模块和预期配置。汉化、插件分开调用 recovery::apply，按层保留没完成的授权。 |
| `crates/workbench/src/compatibility/recovery.rs` | 157 | verify_locked 再验当前代次、资源、设置、健康状态与一次性授权。用户确认不能绕过负面规则。 |
| `crates/workbench/src/compatibility_feed.rs` | 262、305、427、456、459、468、479、484、495、506、517、528、533、534、538、552、563、569、719 | Release::validate 核验版本区间。retention::Source::snapshot 兼容旧 active 文件并拒绝冲突，保留显式修复。Source::sync_with_mirror 保留直连、镜像、限流、错误和重试分支。Snapshot::accept 先验签名下界和过期状态，再取资产、再验时效，成功才发布 active。view 与 active_pack_dir 在过期时只沿用已验资源。 |
| `crates/workbench/src/coordinator/claude.rs` | 113 | ClaudeLocalizeResult 在已有审计和双归档结果上区分主词库缺失与参数不符。跳过结构陷阱不触发主词库缺失提示。 |
| `crates/workbench/src/coordinator/lifecycle.rs` | 1573 | publish_codex_archive 保留导入、暂存校验、提交、清理和语言交接。仅已确认重装将自动恢复延后至健康确认。 |
| `crates/workbench/src/download.rs` | 735 | fetch_catalog_for_request 仅给未固定摘要的公共目录补旧历史，公共 URL 允许数字刷新参数。固定摘要原件不重写。 |
| `crates/workbench/src/download/release_history.rs` | 130、207 | with_history 在截断前按版本等价和摘要去重，expand 的 API 请求直连。二进制下载仍按选定镜像路由。 |
| `crates/workbench/src/installer_trust.rs` | 321、327、336、337、511 | discover_native_target 保留 macOS 指定包、Windows Codex 商店、Claude 官网及 Antigravity 副本分流。launch_catalog_with_review 复用原验签与普通安装规则。 |
| `crates/workbench/src/manager_update.rs` | 441、446、447、448、449、453 | is_newer_version 仅在共享比较器明确判定有新版本时返回真。无效、相同、较低均不提示升级。 |
| `crates/workbench/src/process_guard/ticket.rs` | 37 | installer/src/process_identity.rs 共享 Linux stat、macOS proc_pidinfo、Windows 句柄时间与其他 Unix ps 逻辑。保留原进程关闭票据校验和 Windows 受保护进程回读。 |
| `crates/workbench/src/store_upgrade.rs` | 543、664、675、720、910、982、1025、1030、1042、1051 | run_elevated_powershell 无句柄、等待失败或超时不报告成功。deploy_windows_package 保留权限判断、回退、错误码和摘要复核。codex_portable_roots 优先用户选中根。deploy_store_package 保留通常同版跳过、低版拒绝及安装后复验，单独校验审批与暂存清理。 |
| `mirror-kit/scripts/lib/catalog.mjs` | 16、17、19、20、46、47、86、103、106、107、117、120 | normalizeBaseUrl、computeCnS3RedirectHost 继续校验协议、用户信息和 URL 组成。buildCatalogArtifacts 搭配 stableHistory 校验归属，独立保留非桌面项，稳定版与包摘要去重。 |
| `mirror-kit/scripts/lib/codex-msix.mjs` | 16、52 | packageMetadata、checkCodexMsixDownload 在限流获取的基础上继续检查架构、响应元数据及传输期间包是否变化。 |
| `mirror-kit/scripts/lib/msstore.mjs` | 79、80、83、84、173、174、329、330、332、333、335、336 | postSoap 与 fetchDisplayCatalogPackage 统一走有界响应读取。resolveMsStorePackageDownload 和 upstream-http 共同约束微软交付域、协议、原生架构和摘要。 |
| `mirror-kit/scripts/lib/sparkle.mjs` | 47、64、78 | 版本比较改由 client-version.mjs 提供。parseSparkleAppcast 逐项提取可下载 enclosure 和平台属性，不可用条目不影响其他历史。 |
| `mirror-kit/scripts/probe-upstream.mjs` | 40、44、46、47、48、49、50、65、66、68、69、71、72、182、183、186、187、205、211、214、218、220、226×2、235、251、252、256、257、273、417、422、424×2、431、432、437×2、470、473、476、482、490、494、526×2、536、539、545、561、585、586、598、625 | upstream-http.mjs 的 validateUpstreamUrl、upstreamLookup 保留私网、回环、凭据和非 HTTPS 拒绝，限定测试和受信交付例外。openUpstream 处理状态码、逐跳重定向、缺 Location、环路及关闭响应。候选解析保留版本、平台、无可用条目错误。downloadAndHashFile、validateDownload 和 syncCandidate 保留文件清理、长度、摘要和已发布不可变性。runProbeCycle 保留筛选、未变化、验证失败和历史分支，按目标隔离暂时故障。 |
| `mirror-kit/scripts/sync-s3.mjs` | 130 | uploadFileToS3 对非成功写入保留失败信号，经上限检查后读取响应并释放资源。 |
| `src/features/lifecycle/ClientCompatibilityPanel.tsx` | 23 | 原有状态仍按过去含义显示，已应用但有部分内容保留原文的情况单独提示。 |
| `src/features/lifecycle/InstallerCatalogSection.tsx` | 178 | CatalogContent 和 clientUpdates 的版本投影保留所选平台筛选，按客户端给出有效的版本窗口。 |
| `src/features/lifecycle/activeInstallation.ts` | 8、12、20 | 保留 Windows、macOS 的安装类型判断。Linux 只对受支持的可验证副本启用受控操作。 |
| `src/features/lifecycle/clientUpdates.ts` | 137、367、425、455 | client-version.mjs 复用旧数值、预发布、尾零和非法输入比较。clientInstallations 识别 Linux 系统包。选择和更新判断仍按客户端、轨道和平台过滤。 |
| `src/features/lifecycle/useClientCompatibility.ts` | 41、45、56、57 | 保留镜像前缀和扫描代次校验。过期恢复不复用同步选项。手动失败提示独立保留，过时扫描结果不能覆盖现有副本。 |

有 20 项旧函数定义在原文件原名称下消失，以下逐项列出旧符号与承接位置。没有进入 Phase 4 的废弃代码清退。

| 旧符号及行号 | 现有承接位置 |
| --- | --- |
| `crates/engines/installer/src/version.rs` 第 4–9 行 `number` | crates/foundation/client_version.rs，经 installer/src/version.rs 复用 |
| `crates/engines/installer/src/version.rs` 第 11–15 行 `valid_suffix` | crates/foundation/client_version.rs，经 installer/src/version.rs 复用 |
| `crates/engines/installer/src/version.rs` 第 17–33 行 `parse` | crates/foundation/client_version.rs，经 installer/src/version.rs 复用 |
| `crates/engines/installer/src/version.rs` 第 41–62 行 `compare_dotted_versions` | crates/foundation/client_version.rs，经 installer/src/version.rs 复用 |
| `crates/engines/installer/src/version.rs` 第 51–58 行 `key` | crates/foundation/client_version.rs，经 installer/src/version.rs 复用 |
| `crates/workbench/src/compatibility_feed.rs` 第 228–235 行 `numeric_version` | compatibility_feed.rs 的版本语法与 installer::compare_dotted_versions |
| `crates/workbench/src/compatibility_feed.rs` 第 602–608 行 `manifest_matches` | compatibility_feed.rs 的资源清单摘要和已签缓存校验 |
| `crates/workbench/src/process_guard/ticket.rs` 第 38–46 行 `linux_start_ticks` | installer/src/process_identity.rs，经 process_guard/ticket.rs 复用 |
| `crates/workbench/src/process_guard/ticket.rs` 第 49–51 行 `creation_time` | installer/src/process_identity.rs，经 process_guard/ticket.rs 复用 |
| `crates/workbench/src/process_guard/ticket.rs` 第 54–78 行 `creation_time` | installer/src/process_identity.rs，经 process_guard/ticket.rs 复用 |
| `crates/workbench/src/process_guard/ticket.rs` 第 81–88 行 `handle_time` | installer/src/process_identity.rs，经 process_guard/ticket.rs 复用 |
| `crates/workbench/src/process_guard/ticket.rs` 第 91–104 行 `creation_time` | installer/src/process_identity.rs，经 process_guard/ticket.rs 复用 |
| `crates/workbench/src/process_guard/ticket.rs` 第 162–171 行 `creation_time` | installer/src/process_identity.rs，经 process_guard/ticket.rs 复用 |
| `mirror-kit/scripts/lib/msstore.mjs` 第 30–33 行 `isTrustedMsDeliveryHost` | mirror-kit/scripts/lib/upstream-http.mjs 的微软交付域检查 |
| `mirror-kit/scripts/lib/sparkle.mjs` 第 34–50 行 `compareVersions` | mirror-kit/scripts/lib/client-version.mjs 的共享比较器 |
| `mirror-kit/scripts/probe-upstream.mjs` 第 38–53 行 `isPrivateOrLoopbackHost` | mirror-kit/scripts/lib/upstream-http.mjs，校验主机、协议和 DNS 结果 |
| `mirror-kit/scripts/probe-upstream.mjs` 第 55–75 行 `validateUpstreamUrl` | mirror-kit/scripts/lib/upstream-http.mjs，校验主机、协议和 DNS 结果 |
| `src/features/lifecycle/clientUpdates.ts` 第 136–144 行 `parseVersion` | mirror-kit/scripts/lib/client-version.mjs，经 clientUpdates.ts 导入和导出 |
| `src/features/lifecycle/clientUpdates.ts` 第 151–158 行 `compareVersions` | mirror-kit/scripts/lib/client-version.mjs，经 clientUpdates.ts 导入和导出 |
| `src/features/lifecycle/clientUpdates.ts` 第 160–192 行 `compareParsedVersions` | mirror-kit/scripts/lib/client-version.mjs，经 clientUpdates.ts 导入和导出 |
