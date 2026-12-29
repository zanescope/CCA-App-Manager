# CCA-App-Manager 三端模型功能与 Phase 1 联合验收

2026-12-28 · Windows x64 · 本地分支 `codex/refactor-architecture-2026-12-26`

## 范围与结论

**Phase 1 联合源码验收通过。** 在核对范围内，没有发现仍可复现的实现遗漏、设计冲突或能力回退。九道门禁全部通过。重复行较 Phase 0 分别减少 28.5% 和 41.2%。此次没有签收真实上游能力或新的安装包。交接遗留事项和实机边界见文末。

本次对照[重构蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)第 1.2、3、4、5、6 章、[上次交叉复核](phase-0-1-cross-review-2026-12-27.md)和[三端模型支持设计](../design/desktop-model-support.md)验收 Phase 0、Phase 1 与并行功能的交集。未进入 Phase 2。后续版本目录、兼容签发、通用语义探测、ARM64 交付和旧代码退役未计入本轮完成范围。

- 基线为 `95e5295`，包含此前 `2f73fd8` 在途冻结、`6b77e13` 独立 macOS 合流（含 `53f57e2`）、`38a9989` Phase 0 和 `0a744e7` Phase 1。原有两个阶段的验收表见 [Phase 0](refactor-architecture-2026-12-26.md) 及 [Phase 1](refactor-phase1-2026-12-27.md)。
- `446dfab` 单独保留交接时的 51 个已跟踪改动、11 个新增文件。核对了 62 份内容摘要，原始文件未被覆盖。随后补到的[候选包交接事项](desktop-candidate-2026-12-28.md#待解决问题与交接)另行收录。文档中的下游标识统一改为构建配置及功能开关。
- 以真实调用路径检查代码和设计。问题复现覆盖不同身份、失败时点、权限和平台组合，先用合成数据得到失败，再验证修复。结构整理另行提交。最后重新运行全部九道门禁，核对旧分支和测试清单。结果仅对下面列出的源码、样本和运行环境有效。

## 设计与实现核对表

| 设计条款 | 实际入口及处理 | 验证位置 |
| --- | --- | --- |
| 3.1、4.2、6.0 组合归档 | 保留 `AsarOverlay` 和 `ClientDriver` 的三态写入及 Stock 验证。Codex 读取新旧模型宿主绑定，Claude 按完整且唯一的 V1 或 V19 接入点决定是否启用模型能力。缺少可选能力保留基础面板。AGY 冷启动附加逻辑只在当前启动函数的可执行语句中生效。 | `crates/adapters/{codex/src/account_portal.rs,claude/src/portal_patch/model_hooks.rs,antigravity/src/portal_patch.rs}`、`crates/workbench/tests/support/composition*.rs`、下文真实归档验证 |
| 3.4、4.3、5.1 目录和分组 | `crates/adapters/shared/portal-main-helpers.cjs` 共享认证、解码上限、DNS、有效期和同名优先级。存储超过上限导致历史归属缺失时，不能让后面的组接管无法证明归属的模型。失效组已知名称保留，未知归属暂停合成别名。高优先级已核验真实型号保持可用。 | `scripts/test-portal-transition.cjs` 的大目录、缺失历史、旧版无菜单记录、失效与恢复。另见 `scripts/test-codex-account-portal-https.cjs` |
| 3.4、4.3 分组反馈 | 对 401 仅凭有界的结构化明确拒绝标识提示密钥无效，其他认证失败单列。403 不推断密钥失效。无兼容模型与暂不可达分开。有效默认模型不遮蔽其他组的失败提示。无服务端原始消息回显。 | `portal-main-helpers.cjs`、`portal-widget.js`、`test-portal-transition.cjs`、`test-portal-widget-layout.cjs` |
| 3.4、4.3 Antigravity | `portal/main.cjs`、`model-gateway.cjs` 在既有回环服务按单条请求复核 URL、协议、代次、组别、真实名称和档位。空档位、无交集、目录冲突或权限变化禁止错误转发。无别名、无桥、单主组、自有目录各自保留原生路径，路由冲突进入本地阻断，UI 可用。 | `test-antigravity-routing.cjs`、`test-antigravity-portal.cjs`。旧的逐次重启、重开页面方式已由原生选模替代。仍保留明确切换官方与网关时的撤销路径 |
| 3.4、4.3 Claude | `portal/models.cjs` 按实际 SDK 绑定核对密钥指纹、有效窗口与子代理设置。目录刷新时独立投影各调用者的偏好，按字段识别用户改动，避免标签编辑恢复已经撤销的档位。已运行会话不被自动中断。 | `scripts/test-claude-portal.cjs` 覆盖同名模型换组、相同窗口、忙碌、缺少暂停接口、并发投影及权限收紧和恢复 |
| 3.4、4.3、6.0 Codex 窗口 | `profiles/codex.rs`、`switch/codex_live.rs` 兼容旧 V4 两侧均未记窗口的收据。新收据区分未记录、明确缺省与已填数值。仅接管预算时拦截选中 profile 的同名覆盖。按实际生效侧和档案判断窗口归属。 | `crates/engines/connections/src/profiles/tests.rs`、`tests/switch/{codex_live,portal_legacy}.rs`。同时检查相同地址、相同密钥及两种写入时点，验证用户预算、MCP、OAuth 保留 |
| 3.4、3.5、4.3 IPC 与两布局 | `ProviderFields.tsx`、`useConnectionPanel.ts`、`routeValidation.ts` 和公开导入对齐可选上下文。直接保存和切换的 IPC 在读取受管密钥前检查客户端。预览只展示变更字段，明确确认后才写整数。保留回环直连、同源和手动核验边界。 | `tests/frontend/connections.test.jsx`、`src-tauri/tests/connections_ipc.rs`、`ipc_contract.rs`、`build_flavor.rs` |
| 4.1、4.3、5.1 Codex 启动和委派 | `process_guard/codex_restart.rs` 只查询已知共享内存文件的占用。启动与重新激活分开，重新核对所选根。委派读取实际 CLI 内含目录，保留显式覆盖、旧 bin 路径、用户禁用与角色限制。不可确认时仅暂停委派。节标题和内联表使用一致限制。 | `crates/workbench/tests/suite_e_lifecycle/store.rs`、`scripts/test-codex-account-portal.cjs`、`test-codex-picker-restart.cjs`、`tests/frontend/claude-track.test.jsx` |
| 4.4、5.2 构建边界 | 功能依照 `CCA_FLAVOR_CONFIG` 和平台决定。原生目录发现和设置页选模是两个开关。保留旧版安全迁移、原有连接器及受限发行版规则。未修改安装器版本或更新、发布工作流。 | `src-tauri/tests/support/flavor_presentation_cases.rs`、`scripts/check-portal-bundle.mjs`、签名镜像专项 |
| 5.1、6.0 重复代码 | 三套测试共用隔离凭据库，统一网关临时环境、已确认档案、配置前像与提交后故障注入。结构提交 `365a123` 仅改变测试支撑代码。三个文件共有 153 个断言和显式失败宏，逐条比较语法树节点原文及次序一致。 | `crates/workbench/src/coordinator/connections/{tests,gateway_refresh,portal_draft}.rs`。定向测试 24 项通过，度量见下表 |

## 防退化与设计指标

| 项目 | 核对结果 | 证据 |
| --- | --- | --- |
| R1、R2 | 不改配置目录和物理根的原始字节摘要，不改事务和审计持久化动作。显示名称只在展示层处理。 | `disk_contracts_preserve_flavor_bytes_raw_actions_and_generation_one_recovery`、`display_labels_preserve_internal_operation_identity` |
| R3、R4 | 保留 v1 暂存、未决发布与备份保护、v1 清单和 Intent 8192 字节拒绝边界。预算证据放在连接收据，未塞入安装 Intent。 | `portable_clone_concurrent_first_creation_and_interrupted_staging_recovery`、`writing_at_or_over_the_legacy_limit_preserves_the_last_readable_file` |
| R5 | 不修改受信任的原版摘要、旧三代读端和备份还原前置条件。新模型目录不能为旧标记授权。 | `historical_sidebar_marker_readers_preserve_all_three_generations`、`legacy_plan_requires_the_exact_original_triplet_before_accepting_a_new_layer` |
| R6 | 旧门户曾把整份现网配置存入 applied。现在结合档案、受管字段和当前落盘侧判断，不用整份旧文件覆盖用户偏好。 | `codex_context_window_captured_by_a_legacy_slot_is_not_managed`、`codex_context_window_interrupted_same_gateway_preserves_new_user_limits`、`portal_edit_never_adopts_post_switch_configuration_or_oauth` |
| R7 | 不用旧 URL 搭配新凭据。目录失效、跨代、别名抢占和权限收紧时不自动重试其他组。明确切换、编辑、回放和读取各自核对授权。 | `gateway_refresh.rs`、`gateway_recovery.rs`、三端门户与 `test-portal-transition.cjs` |
| R8 | 预览不替换凭据、不创建恢复记录、不改写客户配置。实际宿主主动发现与只读安装探测区分。 | `only_codex_can_stage_a_context_window_and_the_preview_is_read_only`、`plugin_compatibility.rs` 的原件前后摘要、`a_vault_read_never_creates_its_coordination_directory` |

测试保持三端差异。Codex 按便携布局、启动器、主程序、独立 WebView 及会话存储分别校验。Claude 的主副包、桌面与 CLI、签名清理和显式选桶保持独立。Antigravity 保留纯单包、原生同步凭据读取、双协议和 Shadow DOM 正文保护。本轮没有切换通用归档引擎。复跑了三端组合和还原黄金样本，按现有测试逐项验证受改脚本、哈希、三轮正交矩阵与失败恢复。

### 重复代码

按[首次 Phase 1 验收](refactor-phase1-2026-12-27.md)相同参数运行 jscpd 5.4.4。两个目录分别统计，不排除内部测试。参数为 `--min-tokens 50 --min-lines 5 --max-lines 10000 --max-gap-lines 0 --mode mild`。降幅按重复行的绝对数计算。

| 目录 | Phase 0 的重复行 / 总行 | 联合整理前 | 最终重复行 / 总行 | 相对 Phase 0 降幅 |
| --- | --- | --- | --- | --- |
| `crates/workbench/src/coordinator` | 515 / 15311 | 616 / 19315 | 368 / 19190 | 28.5% |
| `src/features` | 255 / 23250 | 150 / 23404 | 150 / 23404 | 41.2% |

### 旧测试的业务覆盖

- 旧 Antigravity 的主动换组、等待换页、主动压缩、恢复旧会话这条操作链已经退出。新版由原生菜单切换，插件不再为模型选择重启语言服务。原先针对“重启之后页面是否一致”的断言改为核对发出请求、窗口提示、历史、权限与草稿，另有启动偏好、旧指令拒绝和服务端取消的独立断言。缺少桥接时不承诺跨组热切换。
- Codex 针对 Ultra 的单项测试扩展为同模型、宿主兼容及原生档位的恢复矩阵。明确覆盖、用户偏好和活动时间仍受保护。
- 旧配置和本次交接代码单独保存。结构整理没有移动重复代码到度量目录以外，没有新增忽略或放宽超时。

## 旧分支逐项去向

以 Tree-sitter 对比 Git 对象。统计 Rust、JS、TS、TSX 中条件、模式、错误分支和传播、条件编译等节点。按文件路径排除常规测试、示例、夹具及生成的 IPC，保留与业务同目录的测试辅助模块。先比较相同位置的相同条件，再找异处相同条件，其他差异按旧文件及行号分组核查。计数用于定位，业务去向和可运行的断言另行验证。门禁前后两次统计一致，解析异常为零。

| 比较范围 | 文件 | 原节点 | 新节点 | 同处匹配 | 异处匹配 | 逐项核对 | 原位置消失的具名函数 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 95e5295 → 446dfab | 38 | 4964 | 5353 | 4761 | 30 | 173 | 15 |
| 446dfab → 0f4e607 | 15 | 2503 | 2611 | 2450 | 9 | 44 | 3 |

### 95e5295 到 446dfab

旧版位置按文件名排序，再按语法树深度优先顺序从 1 开始编号。同一行可含多个条件。表内行号属于左侧提交。

| 序号 | 旧文件与行号 | 新入口及设计取舍 |
| --- | --- | --- |
| 1–8 | `crates/adapters/antigravity/src/portal/main.cjs` 219, 223, 225, 226, 227, 231, 236, 239 | Antigravity `view`、`receive`、`poll`、`finish` 只用于重启后寻找原可见页面。逐请求选组不再通过这些回调定位对话。`preload.js` 的会话观察保留单窗口、当前页面、焦点及变化检查。只读提示不点击或替换草稿。 |
| 9–12 | `crates/adapters/antigravity/src/portal/main.cjs` 268, 272, 289, 315 | `idleTrajectory`、`unchangedTrajectory`、`checkTargetWindow` 的会话、空闲、检查点、压缩、90% 余量核验进入 `checkTargetWindow` 的只读提示。无法可靠确认时不猜测，也不自动压缩。 |
| 13–18 | `crates/adapters/antigravity/src/portal/main.cjs` 478, 480, 481, 501, 509, 514 | `withNativeModels` 复核用户目录、清单指纹和原值。损坏证据隔离，原样保留用户手工目录。临时清单只叠加到明确受管的目标上，确认加载后回退。 |
| 19–27 | `crates/adapters/antigravity/src/portal/main.cjs` 546, 559, 591, 595, 597, 601, 610, 616, 617 | `prepareModels` 与 `applyLsEnv` 区分已核验路由、仅主组原生配置和本地阻断。真实选组、凭据、端点或代次无法确认时不切官方，也不把次组模型转给主组。 |
| 28–38 | `crates/adapters/antigravity/src/portal/main.cjs` 909, 914, 926, 931, 933, 936, 939, 941 | 旧 `changeModel`、`reopen` 中的作用域、页面、模型和历史检查，按职责分到 `managedRoute`、`authorized`、`routingPlan.map` 与原生会话。路由以该条请求的模型为准，不改变活动页面或复用前一轮模型。 |
| 39–47 | `crates/adapters/antigravity/src/portal/main.cjs` 945, 948, 950, 956, 957, 961, 962 | 原先由插件选组、写启动偏好及重启进程的链路已拆分。原生菜单选择当前模型，`groups(select)` 只保存下次启动偏好。过期编辑、路由变化、冲突和未授权条目均拒绝。 |
| 48–60 | `crates/adapters/antigravity/src/portal/main.cjs` 967, 968, 969, 970, 971, 972, 977, 979, 983, 987, 993, 1007 | 因选模型取消语言服务重启，原 `attempted/restarted` 回退不再触发。旧 `switch` 请求明确拒绝。订阅与网关之间的用户主动切线仍独立核验、重启和恢复，`undoGatewayChange` 保留并行的用户编辑。 |
| 61–65 | `crates/adapters/antigravity/src/portal/main.cjs` 1193, 1200, 1205, 1206, 1207 | AGY `pinnedLookup` 迁入 `gatewayLookup`。保留地址格式与类型检查、双栈 TUN 配对、地址族筛选、空结果拒绝和多地址调用。 |
| 66–71 | `crates/adapters/antigravity/src/portal/preload.js` 61, 430, 460, 625, 627, 628 | `inspectConversation`、`refresh`、`watchTurnEnd` 在原生菜单变化时只观察当前页面和空闲轨迹。新提示与其他窗口、进行中的消息、草稿隔离，移除了主动换页。 |
| 72–75 | `crates/adapters/claude/src/portal/main.cjs` 671, 672, 735, 737 | Claude `switchClaudeModeAndRelaunch` 在写入前验证配置索引、部署模式和必要的重启方法。仅显式跳过重启时可没有重启接口。 |
| 76–83 | `crates/adapters/claude/src/portal/models.cjs` 41, 44, 46, 67, 79, 81, 94 | `schemaBase`、`effortLevels`、`nativeEffort` 和 `capabilities` 逐字段核实声明。`discover` 共享同代目录，单独投影各调用者偏好。`project` 在单组无目录时保留原生条目。 |
| 84–94 | `crates/adapters/claude/src/portal/models.cjs` 105, 111, 114, 119, 120, 127, 130, 134, 139, 142, 149 | `manualDefault` 尊重显式选择。`options` 验证同源认证字段并保留自定义头，`issued` 按 SDK 绑定记录有效窗口和密钥摘要。`switching` 不能从新目录反推旧会话。`settings` 复核首选项与对象归属。 |
| 95–104 | `crates/adapters/claude/src/portal/models.cjs` 156, 161, 164, 168, 171, 177, 180, 194 | `classify` 和原本分散在 `picker` 的排序迁入共享 `modelSections`。保留数字版本、快照、禁用和历史分组。`pickerAsset` 对未知结构、非目标文件拒绝改写。 |
| 105–110 | `crates/adapters/claude/src/portal_patch.rs` 389, 528, 540, 639、`crates/adapters/claude/src/portal_patch/model_hooks.rs` 47, 90 | `model_hooks::plan` 替代 `changes`。分开判断完整可用性及是否有差异。两组入口互斥、损坏哨兵拒绝、未知能力保留面板，安装、探测、卸载沿用同一判断。 |
| 111–118 | `crates/adapters/codex/src/account_portal.rs` 1078, 1196, 1197, 1208, 1217, 1219, 1225, 1317 | Codex `installed_binding` 兼容旧参数，`model_host_patch` 识别唯一可执行目标，`model_host_update` 跳过不适用的可选增强。安装保持原版三元组验证。 |
| 119–127 | `crates/adapters/codex/src/account_portal.rs` 1386, 1391, 1416, 1419, 1547, 1551, 1552, 1558, 1559 | `reapply_on_view`、`preserve_active_codex_sidebar_in_plan` 与 `model_host_source` 共同处理留存、还原与重装。按已确认策略和目标归档复验主入口、原生模块与可选模型宿主。 |
| 128–133 | `crates/adapters/codex/src/account_portal/main.cjs` 86, 87, 100, 104, 105, 106 | Codex `publicAddress`、`allowedDnsAnswer`、`pinLookup` 并入共享公网地址校验及 `gatewayLookup`。不允许用户直接指定保留网段。仅认可受管 HTTPS 主机的合法 DNS 结果。 |
| 134–142 | `crates/adapters/codex/src/account_portal/main.cjs` 506, 527, 531, 544, 560, 568, 589, 612, 628 | `installThreadRoutes` 与 `createThreadHandoff` 复验会话、模型、用量、窗口、分组及委派范围。`compatibleEffort` 与原生档位相交。运行中、超时、压缩失败或跨会话时不继续换组。 |
| 143–149 | `crates/adapters/codex/src/account_portal/main.cjs` 708, 729, 753, 763, 765, 775, 931 | `installModelList`、`project` 核对本机宿主、队列、完整分页和投影代次。目录失效不得交付旧模型，缺少可选接口保留原生页面。 |
| 150–157 | `crates/adapters/shared/portal-main-helpers.cjs` 343, 727, 779, 838, 839, 842, 969 | `pinnedLookup`、`fetchModelRows`、`modelRows`、`modelStorage` 与 `active` 保留分端期限、流式上限、明确禁用及受保护存储。目录异常按证据提示，不记录原始响应。 |
| 158–168 | `crates/adapters/shared/portal-main-helpers.cjs` 1015、`crates/adapters/shared/portal-widget.js` 1405, 1445, 1470, 1666, 1668, 1673, 1676, 1677 | `groups`、`refreshGroups`、`saveGroup`、`updateKeyPage` 不再提供会重启服务的换组按钮。当前对话让宿主选模，附加组编辑和启动偏好保留，离线分组提示不被正常选择覆盖。 |
| 169–172 | `src-tauri/src/connections.rs` 79、`src-tauri/src/connections/connection_import.rs` 507、`src/features/connections/connectionFormHelpers.ts` 70, 84 | `ConnectionRequest`、公开导入、`buildProviderSelection` 对齐可选 Codex 上下文、范围、同源和隐私校验。其他客户端不得借该字段取得错误保存票据。 |
| 173 | `src/features/localization/ClientActions.tsx` 53 | `ClientLaunchButton` 保留原有可用性及禁用逻辑，增加等待提示。Windows 两个启动入口均串行等待，原版和其他平台继续使用原有路径。 |

按原文件定位的具名函数如下。

- `crates/adapters/antigravity/src/portal/main.cjs` 中的 `view`（211–243）、`finish`（215–221）、`receive`（222–233）、`poll`（234–237）、`idleTrajectory`（265–274）、`unchangedTrajectory`（276–279）、`changeModel`（907–995）、`sameScope`（918–919）、`reopen`（920–942）、`pinnedLookup`（1191–1213）
- `crates/adapters/claude/src/portal/models.cjs` 中的 `classify`（158–166）
- `crates/adapters/claude/src/portal_patch/model_hooks.rs` 中的 `changes`（31–103）
- `crates/adapters/codex/src/account_portal/main.cjs` 中的 `publicAddress`（85–89）、`allowedDnsAnswer`（91–95）、`pinLookup`（97–109）

### 446dfab 到 0f4e607

旧版位置按文件名排序，再按语法树深度优先顺序从 1 开始编号。同一行可含多个条件。表内行号属于左侧提交。

| 序号 | 旧文件与行号 | 新入口及设计取舍 |
| --- | --- | --- |
| 1–4 | `crates/adapters/antigravity/src/portal/main.cjs` 246, 585, 777, 804 | `nativeRows` 与 `withNativeModels` 保留用户模型目录、显式档位限制和单主组原生加载。`applyLsEnv` 区分原生退回、用户列表和确认失败，凭据冲突仍本地阻断。 |
| 5–7 | `crates/adapters/antigravity/src/portal/model-gateway.cjs` 28, 72, 81 | `routingPlan` 和 `map` 在启动、发送两处核对保留 ID、离线组证据、别名和档位交集。保留真实分组和密钥匹配。 |
| 8–11 | `crates/adapters/antigravity/src/portal_patch.rs` 311, 313, 314, 343 | `cold_timer_hook` 只接受启动函数及其返回的 Promise 中的真实语句。`cancels_launch_timer` 识别取消事件，排除注释、字符串、对象同名属性和嵌套假锚点。写前重新解析。 |
| 12–19 | `crates/adapters/claude/src/portal/models.cjs` 108, 137, 141, 151, 154, 155, 158, 160 | Claude `load` 只合并目录。`reconcile` 和 `project` 逐调用保留偏好和删除操作，限制用户偏好不能突破最新能力。`discover` 检查代次及对象变化。 |
| 20–21 | `crates/adapters/claude/src/portal/models.cjs` 225, 256 | Claude `switching` 以实际 SDK 绑定判定是否同组、同窗口，必要时先暂停。`probeModels` 仅在相同投影所有者下使用主组做健康检查。 |
| 22–24 | `crates/adapters/codex/src/account_portal/delegation.cjs` 87, 93, 158 | Codex `readCodexRole` 继续检查后续表，拒绝不能确认的路由键及等价内联表。`delegationCli` 对齐实际启动器，`materialize` 检查文件身份，出错保留主对话。 |
| 25–31 | `crates/adapters/shared/portal-main-helpers.cjs` 769, 828, 1049, 1051, 1131、`crates/adapters/shared/portal-widget.js` 1672 | `directoryRejection` 对 401、小型结构化错误、403 分别处理。`catalog` 按第一个失效分组检查排他证据，`groups` 和 `updateKeyPage` 展示受影响范围，不向界面传递上游错误正文。 |
| 32–33 | `crates/engines/connections/src/profiles/codex.rs` 229, 535 | `selected_profile` 共用原有选择器检查。`provider` 只在显式接管预算时检查预算覆盖。`official` 按归属恢复或保持用户值。 |
| 34–36 | `crates/engines/connections/src/switch.rs` 973, 974, 983 | `plan_gateway` 向 `restore_interrupted_profile` 传递原事务和意图，对普通恢复使用 `RestoreContext` 传入档案。维持 Claude、Antigravity 的独立逻辑。 |
| 37–42 | `crates/engines/connections/src/switch/codex_live.rs` 97, 103, 144, 145, 287, 386 | `RecordedLimit` 标识 V4 旧记录的字段缺席。新请求、历史同步与双侧部分缺省的过渡记录保持严格检查，只有旧格式回放不解释未记载预算。 |
| 43 | `crates/engines/connections/src/switch/official_return.rs` 151 | `use_previous_codex_limits` 核对同网关前后两档的可信窗口证据。异网关、首次进入以及错误拒绝仍走对应的独立分支。 |
| 44 | `crates/workbench/src/coordinator/connections/gateway_refresh.rs` 29 | `MemoryVault` 保留原有读取、写入、删除及按一次性标记模拟删除失败。三份测试复用同一实现。测试支撑文件也参与统计。 |

按原文件定位的具名函数如下。

- `crates/workbench/src/coordinator/connections/gateway_refresh.rs` 中的 `TestVault/CredentialVault::get`（13–21）、`TestVault/CredentialVault::put`（23–26）、`TestVault/CredentialVault::remove`（28–34）

## 九道门禁

验收提交为 `0f4e60781ecb46c8ea55fcde4ab4a00721d68580`。最终版本在干净源码上按顺序执行。此前一轮在新增测试仍在编写时遇到格式差异，修复并完成结构整理后从头复跑。本次没有删减用例或调整错误判断来获得通过。

| 顺序 | 命令 | 验收结果 |
| --- | --- | --- |
| 1 | `npm run build` | 通过，词库一致性检查、TypeScript 与 Vite 均成功 |
| 2 | `npm run test:privacy` | 通过。Node 473 项通过，4 项既有条件跳过。Vitest 25 个文件、713 项通过 |
| 3 | `npm run test:dom-edge` | 通过，真实浏览器 12 组 |
| 4 | `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 通过，4 个脚本。清理模拟 76 个检查点、12 次预览、实际删除 0 次。签名运行时镜像 2.1.358 验证离线安装和重复扫描 |
| 5 | `cargo fmt --all -- --check` | 通过 |
| 6 | `cargo check --workspace --all-targets --locked` | 通过 |
| 7 | `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过，警告按错误处理 |
| 8 | `cargo test --workspace --locked --no-fail-fast` | 通过，1128 项通过，0 失败，47 项既有忽略 |
| 9 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 通过，构建配置 32 项、连接 IPC 44 项、契约 3 项。合计 79 项通过、1 项既有忽略，与全量测试重叠 |

- 比对上次验收日志，原有 1116 个 Rust 通过用例仍全数通过，47 个忽略用例集合不变，新增 12 项通过。Node 的 4 项条件跳过为三个 macOS 条件及一个本机无法创建所需链接的测试。Windows 目录联接相关 Rust 回归正常执行。
- Windows 使用 `target/architecture-windows` 和 `CARGO_PROFILE_TEST_DEBUG=0` 运行第八、第九道门禁。第二、第八道门禁提供原版 `CCA_CODEX_WEBVIEW_ASAR`。Vitest 按接收时的脚本使用 4 个 worker，断言、错误码及超时阈值保持。
- 补充交叉编译分别对 `x86_64-unknown-linux-gnu` 与 `aarch64-apple-darwin` 执行 `cargo check --locked --workspace --all-targets`，使用已有标准库、Zig 和本机 sysroot。两次均通过。
- 另用定制 `CCA_FLAVOR_CONFIG` 执行第九道命令，84 项通过，1 项既有忽略。输出中关于 macOS 直接应用菜单、Claude 托盘菜单和 Antigravity 桌面状态栏注册的提示保留，不作为已启用能力。
- 工作区、前端、Tauri 版本均为 1.0.0。Cargo.lock 的 598 个包版本不变。已核对发布配置无差异。

## 真实归档与构建边界

以下均为本地只读或内存测试。没有启动真实桌面客户端。最初 Rust 样本参数相对测试 crate 解析而找不到文件，改用绝对路径。第一次用于 Claude 校验的 EXE 经文件元数据确认为安装器。通过安装包自带的完整软件包取出真实桌面 PE 数据，先逐字节摘要核对原归档与包内归档相同，再执行未修改的完整性测试。没有补造哈希或伪造安装物。

- 三轮 `cargo test -p workbench --locked --test plugin_compatibility`，每轮三个客户端，9 项通过。包括未知结构夹具和下表 7 个不同版本的可选本地样本。三轮有重复版本。测试比较探测前后的文件哈希。返回未安装状态仅说明未检测到现有插件，不能据此推断全部运行能力。
- Codex 26.1212.32238 的 WebView 用固定源码摘要核对三个中文区域，Node 和 Rust 两端均启用样本。旧版侧栏 v1/v2 到新标记的成功升级仍缺完整对应安装和备份，不将本次新版只读探测视为旧版升级。
- Claude Desktop 20.3155.1 的 `real_stock_claude_18_in_memory_surfaces_and_pe_sync` 按 `full` 运行。验证主模块、加载器、预加载、重复安装、卸载时恢复原脚本、PE 主包槽同步及 ion-dist 槽未变。该项对应的宿主 SHA-256 为 `9bf5fc27fb8c5ce6292e215400859c16073fe69c1572be621216f83f3669580f`。
- Antigravity 2.40.0 与 2.43.0 的 `real_stock_antigravity_asar_in_memory_roundtrip` 和 `real_language_server_model_hooks_roundtrip` 在原版样本通过。另用已带旧插件的 2.43.0 归档验证覆盖安装、宿主源码不变、计时器增强仅一次。未实际等待语言服务超时。

| 客户端 | 版本 | 原始归档 SHA-256 |
| --- | --- | --- |
| Codex | 26.1201.41126 | `3637cf86f724b539ba16b15e633e7f509426eaef9924a9afae46060a4cd48094` |
| Codex | 26.1212.32238 | `3037e1c0b361f13e5150af8fc0d64c103a85c821971f241eaa36a46a83ef8023` |
| Codex | 26.1215.22330 | `636b51878dab139640cfa0ec43fec228f7db9db53ced572a3db8e188374afee0` |
| Claude | 19.9903.1 | `85c7ed7770a4ccd6fe24ce6f4daffc78106717f267ad9fd986f5862fa4162201` |
| Claude | 20.3155.1 | `85406a33c468e7bf06709cc4f2f058d6ac0e447b0d4d912aa2c94d9b274abd71` |
| Antigravity | 2.40.0 | `2b9919d7afadf9209fecbdff9ec967cd601a68fc562a14521ad866a99270e396` |
| Antigravity | 2.43.0 | `817d08c3ddaf271b6f024dab73c15f6f2b05b65a6e88f840603c5c2a3b3b850f` |
| Codex webview.asar | 26.1212.32238 | `e40eeadcdb710dd4539e6dba7d788191008dccb8251019291da2c30e8db407da` |

## 交接与未覆盖范围

- 定制配置仓库基线为 `76c913d7537c1307fd34d6c4854aa96cc199c216`，工作树另有改动。只读核实两项模型开关均已启用。三个目标平台的打包模式预检通过。该仓库的 `upstream.json` 仍指向 `434751f`。当前提交仅本地可见，不把定制打包入口更新为构建端取不到的提交。此次未修改该仓库、未生成或签发发行包，不得将此前候选包的 SHA-256 套到新代码上。
- [此前 Windows 候选包](desktop-candidate-2026-12-28.md)和[上游样本](desktop-upstream-sample-2026-12-27.md)仅作交接记录。Codex 快速切换时输入框偶发显示上一模型，旧样本只核实了会话设置和实际请求。尚未用最终源码在真实原生菜单复现该现象。没有证据表明问题已消失。Codex 原生链接重开、Claude 自动恢复与 Antigravity 从历史点回三种恢复动作分别记录。
- 旧版 CLI 不提供可验证目录时，委派降级保留主会话。真实宿主若跨启动记住委派禁用状态，还需实测 CLI 恢复可用后能否恢复委派。当前程序优先保留用户显式禁用。
- 旧 V4 前后两侧都省略预算字段时，无法区分从未记录过窗口的早期格式和都未设置窗口的过渡格式。按早期格式处理。用户手动填入与受管收据完全相同的两项数值时，旧记录不能进一步证明填写者。Claude 若不暴露 SDK 绑定，已变更归属的模型保守处理，不承诺未实测宿主上的无缝切换。
- 本次未使用真实模型密钥或调用付费生成。未验证上游计费、最终采用的推理强度、真实长上下文压缩、跨组自主委派及工具往返。不以目录可见推断生成权限。Linux 与 macOS 只有交叉编译和模拟夹具，不能替代桌面环境实测。未运行真实卸载、Windows ARM64 构建或发布工作流。没有改动兼容数据发布开关、签发正式快照或写入远端。

## 本地提交链

下表截至最后一次验收的代码提交。本文作为独立验收提交收尾。

| 本地 SHA | 变更 |
| --- | --- |
| `446dfaba70922e0cb89aa4ec0e369e2076518dd7` | chore(integration): freeze desktop model work against the reviewed Phase 1 baseline |
| `c6f385bc9cf4b71aa5529c11f62fdae409b0821d` | fix(portals): reserve unverified group ownership and distinguish directory failures |
| `16eeb6f7ea92b89d4fd6bc4b6b5ee410c9299d73` | fix(antigravity): protect native catalog fallback and verify timer and model bindings |
| `73fcb509f97d8787816371255f4a97ac92127f7d` | fix(claude): preserve per-session bindings and preferences across catalog refreshes |
| `f397ff139d57dfbbed4943231917e241f88f5b89` | fix(codex): use the selected CLI identity for delegation and review all role tables |
| `e0d9d79bc0ed36f8eaecf1bc626ff5aa2bedce2e` | fix(connections): reconcile V4 limit evidence and restore only owned Codex preferences |
| `daec0c2cd9f467208e6a95d22ef4709e2bb513cd` | fix(ipc): scope context windows to Codex before resolving credentials |
| `94592d2b7a6cc9c67bd1eab071b3ae368c615cc4` | docs(integration): reconcile the desktop handoff with ownership and fallback rules |
| `365a12399852fc9ebef88e846dba0acb5c3eac4f` | refactor(tests): share gateway fixtures and the in-memory connection vault |
| `7bc7816f8f2de998bf58b72927121c17109555d4` | fix(codex): distinguish same-gateway budget ownership during interrupted return |
| `7d5eb5a911077c9a900e1c19f055b7145217d4a5` | fix(claude): isolate concurrent catalogs and reconcile changes field by field |
| `410c41377ee7a9d76d7a388f4554a65629c02fef` | fix(codex): honor inline routing tables in delegation roles |
| `0f4e60781ecb46c8ea55fcde4ab4a00721d68580` | fix(portals): reserve unknown group aliases and narrow the native startup hook |
