# CCA-App-Manager · Phase 0 与 Phase 1 旧代码交叉复核

本次复核覆盖 Phase 0、Phase 1 已落地的功能及后续修补。九道门禁全部通过。对照旧入口、真实调用链、下列 25 个重点用例及三端黄金样本，未发现本轮修复范围内仍可复现的能力回退。未运行的真机路径与并行工作单独列在文末。Phase 2 保持暂停。

## 对照方式

- `2f73fd8` 保留原工作区快照。`6b77e13` 是合入 `53f57e2` 后的独立基线。首次验收见 [Phase 0](refactor-architecture-2026-12-26.md) 和 [Phase 1](refactor-phase1-2026-12-27.md)。
- 复核人员交叉检查彼此负责的模块。原先处理连接的人复核卸载，原先处理原生卸载的人复核门户与 UI，另外检查过归档、架构识别、权限、磁盘兼容与实际调用入口。分开比对本地提交和保留在工作区的并行功能。每次发现回退先固定失败场景，再核对修复后的行为。
- 用 Tree-sitter 对各轮变更的 Rust、JS、TS 和 TSX 生产文件做语法树对照，跟踪条件、分支模式、异常返回、错误传播、条件编译和函数迁移。排除测试、示例、静态夹具及生成的 IPC 文件。另行跑测试和 IPC 契约验证。条件文本相同也可能处于不同上下文，所以另外核对调用顺序、锁与文件写入位置。
- 审查编号及第一轮修补见 [AGY 审查核对表](agy-review-2026-12-27.md)。真实设备、外部签名源和未提供的原版二进制仍有单独验收边界。

## 旧入口与去向

| 旧入口或分支 | 现行入口和核对结果 |
| --- | --- |
| Phase 0 旧 `checked_path` 与 `PathGuard::normalize_for_prefix` | `tx-engine/src/shared_state.rs` 逐级核实再规范化最长存在前缀。保留相对路径、上级跳转、链接和错误拒绝，Windows 区分重定向与 WOF、云文件。不存在的目标也须校验其父路径。 |
| `try_acquire_codex_config_lock`、`acquire_l4_deletion_locks` | `coordinator/codex.rs`、`installer/src/uninstall.rs` 与 `acquire_ordered_locks` 按物理根去重后获取。相同根、外部配置文件授权、PATH、共享配置与挂起事务分别核对。 |
| `record_manager_installer_launch`、`reconcile_macos_handoffs` | `manager_update.rs::launch_manager_installer` 先排他预约、消费票据、复验、持久化审计再交接。macOS 扫描列出待处理项，由 `confirm_macos_installation` 对具体副本确认。扫描不自动写安装记录。 |
| `credentialCommand` 与旧缓存 | `antigravity/src/portal/main.cjs` 通过原生模块按代次读取凭据。失配时本机阻断，保留主窗口和门户。旧版直连余额与新版网关分别核对双栈 TUN，拒绝混入本地地址和孤立的保留 AAAA。 |
| `find_active_code_session_bucket` | `claude_history.rs` 和 `session_buckets.rs` 保留目录身份、UUID、链接、时序、墓碑、同 ID 合并与签名清洗。多个非空桶须显式选择。来源只有计划任务时仍处理选中目标已有会话。 |
| Phase 1 两个 `find_on_path` 及启动器路径判断 | `adapters/shared/src/lib.rs` 的 `cli_installed` 与 `bundled_codex_cli` 处理各平台路径及 `resources` 和 `resources/bin`。主程序与 CLI 分开判断。 |
| `pe_arch`、`fat_arch` | `binary-inspect::runtime_image`、`pe_abi`、`fat_mach` 和 `claude_runtime/payload.rs` 处理 PE、ELF、大小端 FAT32/FAT64 和薄片。核对表头、偏移、长度、重叠、切片 CPU、宿主架构偏好及异常返回。原生扩展单独要求真实 PE ABI 匹配。 |
| `TranslationInput::bind` 与手工门户保留 | `ClientDriver::open` 先验 live 分类、PE 和旧标记。`AsarOverlay` 合并同名替换与插入。`bind_view` 再验原版与现网摘要，按角色选择 KeepLive、精确还原或一次重包。双包、macOS 签名、故障注入及空事务审计仍有各自入口。 |
| `Change::language` 和离线交接 | `compatibility/language.rs` 存储校验后的快照。`with_archive_language`、`with_store_language` 重查原目录、偏好与版本。损坏或未缓存时提示双选，不推断用户语言。 |
| `cleanup_owned_staging`、两套克隆和注册 | `store_portable.rs` 处理暂存、发布与恢复。`portable_publish.rs` 依照未重命名、旧代转移、新代发布阶段分别处理。Codex 保留扁平布局与启动器，Claude 保留 app 子目录和双包。旧 v1 读取及在途备份保护仍在。 |
| Claude MCP 的 `dispatch`、`reply`、`error`，目录服务的 `isPlainObject`，后续的 `parseLine` | `portal_package/rpc.cjs` 共用请求验证、协商、错误和通知分支。两种 stdio 传输在读取原始字节时限流，旧协议、现代协议、无换行超限、CRLF 和下一帧恢复均有回归。 |
| 三个弹窗的 `handleKeyDown`、余额的 `read` 和 `balanceText` | `ModalDialog.tsx` 管焦点、Escape 和取消，`ProcessCloseController` 按请求生命周期隔离确认动作。`BalanceReadout.tsx` 区分隐藏、请求中、无效、旧值及币种。 |
| 第一轮 `verify_native_departure` | `native_departure`、`UninstallTxJournal::decode` 和 `lifecycle/native_recovery.rs` 处理已离场、原安装完整、证据不足三类情况。恢复驱动只有查询权限。核对后续清理前的物理根、计划、层级、L4 再确认、冲突和重新取得的锁。 |

## 第二轮实证修复

| 复现条件 | 修补与回归 |
| --- | --- |
| 未决连接或线程迁移遇到 L4 清理 | `84c93d5` 与 `01f428b`。同一套目标收集逻辑在只读预览和获得有序锁后执行。涵盖 Codex、Claude Code、Claude 桌面虚拟目录以及清理目标内的自定义 Claude 配置目录。未选择的配置不扩大删除范围。见 `deep_clean/tests/acceptance.rs` 的 `l4_*`。 |
| 原生向导交接期间崩溃，旧版可能误认已卸载 | `89d5957` 和 `6ab47ae`。先保存待核验记录再释放锁。冻结的旧读取逻辑曾接受未核验平铺记录，改用独立封装后明确拒绝。新版兼容 v1，混合、破损或伪完成记录不得清理。见 `suite_e_offline/uninstall.rs`、`native_recovery.rs`。 |
| 单会话迁移与历史共享写入标记共存 | `4145b7c`。两个恢复入口都先核实外层共享事务、档案发布与切线标记。未获授权前不改 JSONL，不清空步骤记录。见 `tests/switch/portal_legacy.rs`。 |
| Codex 旧标记在无有效原版备份时进入汉化管线 | `5ed049f`。安装、汉化和后台恢复共用原版检查。核验同根备份、原版三元组、原版 ASAR 完整性以及临时副本还原启动器槽后的字节摘要。保留无标记普通副本。见 `codex_account_sidebar.rs`、`account_portal.rs`。 |
| 同忙碌键的两个副本互相影响，旧按钮操作新副本 | `d8271ae`。身份随注册更新，确认前重新检查忙碌状态，取消和重试保持可达。见 `client-controls.test.jsx`。 |
| 空恢复、回滚、换 Key 或跨地址刷新覆盖实时槽位 | `5612f7b`。区分刷新、明确选线与密钥恢复，锁内判断事务是否真正提交。无收据的用户列表保留，有损坏或不匹配收据则拒绝。见 `gateway_refresh.rs` 和 `gateway_recovery.rs`。 |
| 只有目标桶存在会话时签名清洗失效 | `4d9117c`。恢复目标桶已有记录的处理，禁止静默选桶。见 `claude_history.rs` 的双向回归。 |
| 旧版 Antigravity 余额入口在双栈 TUN 下失败 | `11f591a`。以独立提交和当前工作树分别验证。旧入口使用受控地址配对，HTTPS 模拟源及回环 TLS 夹具覆盖合法配对、单独 AAAA 和混入其他地址。 |

## 首轮门禁后再次复核的结果

首次九道门禁全绿后，换人沿真实调用链再次检查，找到了已有单元测试未覆盖的调用边界。下列问题均补了能复现旧行为的回归测试，修复后再运行门禁。

| 触发方式 | 旧分支的缺口 | 新分支与复验 |
| --- | --- | --- |
| IPC 调用空恢复、仅恢复历史或回滚未提交切线 | 单看成功返回就清理匹配的旧草稿 | 恢复回执将真实提交标志传至 IPC。预览未提交、无操作和回滚时保留草稿，真实切换后仍按 home 和内容摘要定向清理。见 `recovery_retains_unsubmitted_portal_drafts_until_a_switch_really_commits`。 |
| AGY 当前在使用 A，保存 B 后重新打开档案列表 | 为判断活动行误用了密钥编辑权限，合法列表触发冲突 | 列表只读路径在单次共享锁中投影已验证的活动档案与待更新行，不授权编辑。见 `gateway_profile_list_uses_the_committed_route_while_another_profile_is_staged`。 |
| 系统安装版中断后重新进入“卸载与清理” | 恢复 API 可用，原生登记却被便携版列表筛选器过滤 | 单独只读核对原生锚点，只展示已验证且匹配当前应用和选中 ID 的恢复计划，不新增 L1 目标。完成日志仍有原登记时只收尾登记，不重复清理、审计或启动向导。见 `native-uninstall-recovery.test.jsx`、`deep_clean/tests/acceptance.rs` 和 `suite_e_offline/uninstall.rs`。 |
| 经授权的旧版 Codex 侧栏遇到结构探测拒绝 | 普通探测器拒绝旧钩子，导致合法旧版无法到达原版校验 | 单独识别旧标记并检查插件意图、否决规则、原版及物理副本，再进入同一锁内复核。旧标记本身不授予写入许可。见 `legacy_codex_recovery_requires_explicit_intent_and_verified_stock_before_deployment`。 |
| 同地址、同协议、同一个已验证密钥被再次刷新 | 生成新代次会令运行中的旧指针失效 | `1d1611d` 先读回并核对完整绑定。只有全部一致才复用代次，密钥或元数据改变仍需重新发布。见 `unchanged_gateway_refresh_preserves_only_an_authenticated_generation`。 |
| 进程内网关使用 A，宿主的原生开关关闭，库中 B 排第一或 A 已编辑 | 按宿主开关判定状态会报告缺少密钥，余额可能选择其他行 | `b51a888` 在同一共享锁下读取已发布档案，核对路由与凭据后复查指针。账户状态只接受编译端点同源地址，代次变化使身份失效。官方状态读取不取密钥，官方模式下用户主动查询保存档案余额的原能力保留。见 `gateway_balance_uses_the_verified_active_revision_instead_of_the_first_or_edited_row`、`gateway_account_status_follows_the_verified_pointer_and_rechecks_identity`。 |

## 沿实际调用链集中复核

前几轮遗漏集中在不同入口使用了不同的状态。关闭进程时把扫描中的活跃副本当作清理的选中副本，保存档案时把磁盘上的槽位当作应用正在用的槽位，恢复时只检查旧记录指定的一个数据库。分别验证单个模块很容易漏掉这些组合。最后一次检查交叉覆盖以下两侧，既验证拒绝越界，又验证正常用户仍有可走的恢复路径。

| 蓝图条款与复现 | 修复及分支去向 | 证据 |
| --- | --- | --- |
| 3.4、4.3、6.0。旧版 Claude 已经发布 DesktopOfficialV3，缺少单独的休眠证明 | 仅用户明确保存且仍是官方槽、旧档案与完整宿主前像及按原密钥再渲染的结果均一致时，允许通过原有事务为新代次重建证明。读取失败、记录损坏或用户后来修改内容均拒绝。 | `switch/storage.rs::dormant_proof_for_save`、`switch.rs`、`tests/switch/gateway_recovery.rs::missing_v3_dormant_proof_is_replaced_only_by_an_explicit_exact_save` |
| 3.4、4.3、5.1。旧单会话记录还在，第二个 SQLite 布局新出现相同 ID 或另一 ID 使用相同 JSONL | `history/database.rs` 中新写入与恢复共享 `thread_binding`。先确认会话文件只有一份，在数据库事务内检查两种布局和路径别名。归属不唯一时保留 JSONL 与原步骤记录，消除冲突后可以继续。 | `tests/switch/portal_legacy.rs::thread_replay_requires_unique_database_and_rollout_ownership_for_both_entry_points`，同时覆盖普通恢复和运行中恢复 |
| 3.4、4.3。应用内热切到服务商而管理器还在官方槽，随后保存同源或跨源档案 | `switch/provider_library.rs`、`coordinator/connections/gateway.rs` 在同一物理锁中核验已发布路由和凭据。新增与编辑只暂存，保留正在使用的代次。余额响应身份包含路由代次。 | `coordinator/connections/gateway_refresh.rs`、`desktop-route-observation.test.jsx` |
| 3.4、4.3。更严格的构建拒绝已提交的旧服务商切换，或端内已切回官方但账本仍是服务商 | `switch.rs` 的受保护预览复用受限回切判断，单独的未完成发布仍阻止写入。后端确认双槽有差异才显示“同步官方线路”，沿用预览、确认和删除最后档案的既有规则。 | `connections.rs`、`connections/gateway.rs`、`useConnectionPanel.ts` 及上述两组测试 |
| 4.1、6.0。仅选 B 卸载却关 A，或预览后占用发生变化 | `deep_clean/mod.rs` 根据同一份进程快照、实际获选本体及物理安装目录返回 `runningInstallRoot`。在 `DeepCleanSection.tsx` 绑定此次预览，身份不明时提示手动退出。执行期间出现新占用则重新预览，不继承 L4 同意。禁用该错误通知上的推测关闭操作。仅便携本体卸载传入受审副本，原生锚点不授予关闭权限。 | `deep_clean/tests/acceptance.rs`、`native-uninstall-recovery.test.jsx`、`lifecycle-safety.test.jsx`、`workbench.test.jsx` |
| 4.1、4.3。无法定位已选择的 Claude 商店包配置，或自定义 Claude 配置在低层级清理目标之内 | `deep_clean/safety.rs` 在预览和锁内执行相同校验。无法确定虚拟化目录时阻止该包卸载。L1、L2 不能吞掉配置目录。仅清理 L3 时不能连带删除整个自定义配置。显式 L4 覆盖该目录才可复核其独立锁和待恢复状态，不新增删除目标。 | `deep_clean/tests/acceptance.rs` 中 `selected_claude_msix_*`、`lower_tier_cleanup_*`、`l4_*`，另验正常同级缓存和未选包 |
| 3.4、4.3、6.0。Windows Claude 已切换配置，进程重新占用等原因导致所选会话没有完成同步 | 旧账本未保留用户当时选的组织，不能据此恢复授权。新增“重新预览会话同步”，由用户重新选择并确认。确认只执行会话同步，沿用一次性票据，按当前副本、两侧目录、CLI、活动档案和桶清单复验，重取三目录锁并检查进程。普通同槽编辑不触发同步。 | `session_buckets.rs`、`claude_history.rs`、`commands.rs`、`useClaudeSessionRepair.tsx`、`claude-session-repair.test.jsx` 和 IPC 契约测试 |

## R1–R8 复核索引

| 红线 | 保护点 | 复核证据 |
| --- | --- | --- |
| R1 | 发行配置比较与目录摘要分开，按原始字节派生发行配置目录。物理根统一由 `canonical_install_root_id` 解析，不在调用方改写 ID。 | `coordinator/tests.rs::disk_contracts_preserve_flavor_bytes_raw_actions_and_generation_one_recovery` 和 `tests/fixtures/disk-v1` |
| R2 | 操作标签只在 IPC 进度副本中归一化，历史日志和审计 action 可原样读写。 | 同一磁盘夹具以及 `operation_guard.rs::display_labels_preserve_internal_operation_identity` |
| R3 | 旧便携暂存记录继续只读恢复。已有锁和未结算标记不能被绕过，清理不删除待恢复记录。 | `coordinator/portable.rs`、`store_portable.rs`、`deep_clean/safety.rs`、`connections/tests/switch/portal_legacy.rs` |
| R4 | 原版备份结构仍为 v1。新增的首选项具有反序列化默认值。达到 8192 字节拒绝替换上次可读记录，词库明细保存在独立文件。 | `compatibility/preferences.rs`、`compatibility/language.rs`、`writing_at_or_over_the_legacy_limit_preserves_the_last_readable_file` |
| R5 | 保留三代标记读端。v1、v2 接入组合事务前先核对真实备份、现网 PE 及原版三元组。重建失败不写回旧安装。 | `historical_sidebar_marker_readers_preserve_all_three_generations`、`legacy_marker_never_enters_a_stock_view_without_a_verified_backup`、`legacy_plan_requires_the_exact_original_triplet_before_accepting_a_new_layer` |
| R6 | 只还原管理器受管字段。保留后来添加的 TOML、MCP、OAuth 和用户模型目录，未知或冲突证据拒绝写入。 | `portal_edit_never_adopts_post_switch_configuration_or_oauth`、`gateway_user_catalog_needs_no_receipt_and_survives_key_changes_projection_and_return`，另核对并行的 Codex 上下文窗口恢复 |
| R7 | 地址、协议、凭据和代次绑定。区分无操作、回滚、端内改钥与真正发布的切换。失败时不切换到其他密钥。 | `connections/gateway_refresh.rs`、`switch/gateway_recovery.rs`、`test-portal-transition.cjs` 与三端门户脚本 |
| R8 | 扫描、状态读取、预览和探测不创建状态目录或主动恢复。只有明确执行才取得写锁和迁移旧记录。 | `a_vault_read_never_creates_its_coordination_directory`、`startup_models_recover_only_with_a_matching_receipt_without_preview_writes`、`l4_cannot_remove_a_home_while_its_connection_or_thread_publication_is_unsettled` |

## 三端特例与影子对比

- Codex 仍区分桌面启动器和 CLI、扁平化便携布局、独立 webview 及主程序摘要。保留 SQLite 和 JSONL 一致性、运行中配置通知及撤销受管字段。
- Claude 主副包独立规划和恢复，保留 `launcher.js` 的入口、CLI 与 Desktop 各自配置、已选会话桶的签名清洗。未以临时 HOME 启动原厂 macOS 应用。
- Antigravity 保留纯 ASAR 写入模式、只读主程序签名检查、Shadow DOM 正文与代码保护、按协议绑定的同步本地读取和失败时的本地阻断。
- 对照 `asar-core/tests/composition.rs`、`workbench/tests/support/composition.rs`、`composition_matrix.rs`、`electron-state/src/tests.rs` 的黄金样本、连续三轮组件矩阵以及中断恢复结果。对实际写入的 JS、归档和完整性槽作比较。已知的模型哨兵差异另有旧展开字节与可逆性测试。

## 语法树差异清单复核

“同处”指条件和所在文件、函数都匹配。“异处”只指在变更集中找到了相同条件文本。“需复核”包括改写、拆分、提取、删去重复校验与收紧边界。节点数量不能单独证明功能等价。上表按模块列出主要迁移和实际缺口，历史完整核销按两份阶段记录追溯。此次没有开展 Phase 4 清退。

| 对比 | 变动文件 | 旧分支 | 新分支 | 同处 | 异处 | 需复核 | 消失的原位置函数名 | 解析异常 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 6b77e13 → 38a9989 | 138 | 13033 | 14029 | 12500 | 190 | 343 | 6 | 0 |
| 38a9989 → 0a744e7 | 122 | 9417 | 10475 | 8528 | 413 | 476 | 16 | 0 |
| 0a744e7 → a762df6 | 57 | 6229 | 6590 | 6128 | 21 | 80 | 1 | 0 |
| a762df6 → 796c3d2 | 44 | 4552 | 5085 | 4188 | 275 | 89 | 1 | 0 |
| 796c3d2 → 工作区 | 32 | 4375 | 4603 | 4234 | 17 | 124 | 14 | 0 |

## 本轮旧条件与新入口对照

以 `a762df6` 为旧代码定位点。同一行的条件、错误返回与错误传播各计一个节点。按文件和语法树遍历顺序连续编号，位置均指旧版。相同条件异处出现的迁移另见前文。

| 序号 | 旧文件与行号 | 现行处理及不变量 |
| --- | --- | --- |
| 1 | `portal/main.cjs` 1197 | Antigravity 旧门户保留公网拒绝逻辑。虚拟网卡 IPv6 地址必须有匹配的 IPv4 配对。见旧入口的双栈回归。 |
| 2–7 | `history/database.rs` 140, 143, 158, 161, 208 | `history/database.rs::thread_binding` 将单行查询、路径比较和 provider 缺省值放在共用函数中。首次更新继续要求原 provider 匹配。回放另外核对两个库与唯一文件，确认后才调用 `settle_header`。 |
| 8–12 | `src/switch.rs` 388, 418, 424, 516, 1220 | `switch.rs::save_with_live_provider` 保留明确改钥和只保存两个入口。只有明确改钥或确实没有运行中的 Provider 时可以重建活动档案，旧槽仅在指针真正替换后删除。旧证明缺失经 `dormant_proof_for_save` 核实，普通提交不获得热切编辑权限。 |
| 13–19 | `src/switch.rs` 1401, 1402、`switch/codex_live.rs` 217, 218 | `switch/storage.rs::settle_thread_if_idle` 同时服务 `recover` 和 `recover_codex_live`。先核实外层、库和当前切换的在途状态，再按唯一归属重放。 |
| 20 | `switch/gateway_overlay.rs` 68 | `gateway_overlay.rs` 在没有临时收据时保留用户目录。收据存在时继续核对文件身份及内容，不忽略损坏或冲突。 |
| 21–26 | `switch/provider_library.rs` 242, 296, 500, 563、`switch/storage.rs` 204 | `provider_library.rs` 的 `profile_rows` 保留核验版本计算，`authorized_gateway_profile` 区分旧库缺席与已清空库。普通导入不授予活动编辑，明确的已验证热切才保留待更新行。`require_other_idle` 和 `require_outer_idle` 共同检查未决记录。 |
| 27–32 | `src/native_installer.rs` 141、`src/uninstall.rs` 198, 290, 308, 311, 312 | `native_installer.rs` 注销前新增卸载记录检查。`uninstall.rs` 中 `decode`、`validate_replay`、`inspect_pending_uninstall_plan` 及 `has_unfinished_uninstall_tx` 对 v1 和待核验外层分别处理，链接、残缺或状态冲突不清理。已完成但仍有原登记时仅完成注销。 |
| 33–46 | `src/uninstall.rs` 1034, 1039, 1081, 1102, 1106, 1135, 1145, 1168, 1192, 1193, 1197, 1207, 1208, 1268 | `execute_uninstall_plan_with_shared_hook` 在向导前保存待核验记录。释放锁、执行结果、重新加锁、原登记变化、选择和摘要变化分别校验。`native_departure` 将已离场、原安装仍在和无法证实分开处理，恢复不派发向导，重试不重复审计。 |
| 47–51 | `compatibility/reconcile.rs` 323, 421, 490, 512, 513 | `compatibility/reconcile.rs::check_client` 允许授权的旧标记走专门预检，仍要求策略、意图、原版、PE、插件资源与现网状态。常规单组件和组合恢复保留，旧标记未通过预检时延后，不消耗不安全的降级路径。 |
| 52–54 | `coordinator/antigravity_portal.rs` 352, 353, 373 | `write_antigravity_route` 按切换、刷新和恢复区分槽位。只有相同端点、协议、密钥且回读认证通过才保留原代次。 |
| 55–59 | `coordinator/codex_account_sidebar.rs` 379, 380, 385, 386, 413 | `codex_account_sidebar.rs` 的 `verify_legacy_codex_input`、`review_legacy_codex_recovery` 与组合驱动完成备份、ASAR 和启动器检查。旧格式不进入普通的增量补丁分支。 |
| 60–63 | `coordinator/connections.rs` 440, 466, 518 | `publish_saved_gateway` 与 `mirror_committed_antigravity_profile` 按实际操作决定发布策略。`gateway_status` 保留槽位观测、代次校验与官方对齐入口。 |
| 64–69 | `coordinator/connections.rs` 541, 592, 597, 601, 642 | `gateway_profile_rows`、`gateway_probe`、`gateway_balance` 通过共享锁投影已验证的运行中档案。无插件的路径保留原有调用。确认密钥权限与只读展示不再混用。 |
| 70–74 | `coordinator/connections.rs` 723, 726, 844, 847、`connections/gateway.rs` 61 | `save_gateway_profile` 区分热切与账本，`recover_connection_with_commit` 返回真实是否提交。`observed_gateway` 保留对已发布档案、路由与凭据的绑定检查。 |
| 75–80 | `coordinator/lifecycle.rs` 356, 366, 367, 749, 763, 919 | `lifecycle.rs` 与 `native_recovery.rs` 只允许符合原登记的原生恢复计划。便携路径按原权限复核，原生锚点只用于核对身份和加锁。 |
| 81 | `deep_clean/safety.rs` 261 | `profile_targets_in` 先解析已选 L4、虚拟目录和嵌套自定义配置，`lock_targets` 获得相同物理目录的锁后再次核对。额外受保护目录没有加入删除清单。 |
| 82 | `src/commands.rs` 2280 | `switch_and_retire_draft` 同时要求切换真实提交、物理目录及草稿摘要相同。会话单独重试不走草稿清退。 |
| 83–89 | `lifecycle/DeepCleanSection.tsx` 112, 501、`lifecycle/useCleanupActions.ts` 165, 166, 248、`lifecycle/useProcessPromptQueue.ts` 114, 122 | `DeepCleanSection` 和 `useCleanupActions` 重验当前清单并传递物理目录。占用变化只重取预览。`useProcessPromptQueue` 保留关闭失败与重试失败两处提示，清理的错误通知不可从活跃行猜测目录。 |

## 最终门禁

在 Windows x64 本地分支 `codex/refactor-architecture-2026-12-26` 的 `796c3d2` 和保留的并行改动上依次执行。此前一批旧二进制校验新的 `DeepCleanPlan` 报错，差异仅在 `runningInstallRoot`，同批还复现了清理副本选择错误。仓库生成器核对新命令与字段后，从构建起重新运行下表全部命令。未通过删除断言或添加忽略处理失败。

| 顺序 | 命令 | 结果 |
| --- | --- | --- |
| 1 | `npm run build` | 通过，TypeScript 与 Vite 生产构建完成 |
| 2 | `npm run test:privacy` | 通过，Node 合计 420 项，5 项按既有条件跳过。Vitest 25 个文件共 713 项通过 |
| 3 | `npm run test:dom-edge` | 通过，12 组真实浏览器回归 |
| 4 | `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 通过，4 个脚本。清理模拟检查 76 项，预览 12 次，实际执行 0 次。签名镜像在隔离路径中验证缓存、离线部署与幂等重扫 |
| 5 | `cargo fmt --all -- --check` | 通过 |
| 6 | `cargo check --workspace --all-targets --locked` | 通过 |
| 7 | `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过，警告视为错误 |
| 8 | `cargo test --workspace --locked --no-fail-fast` | 通过，1116 项通过，47 项既有忽略，0 失败 |
| 9 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 通过，78 项通过，1 项既有忽略，0 失败。与全量测试重叠，不叠加计数 |

<details>
<summary>最终全量测试中逐名核对的 25 个用例，全部通过</summary>

- `coordinator::tests::disk_contracts_preserve_flavor_bytes_raw_actions_and_generation_one_recovery`
- `operation_guard::display_labels_preserve_internal_operation_identity`
- `compatibility::preferences::tests::writing_at_or_over_the_legacy_limit_preserves_the_last_readable_file`
- `coordinator::tests::historical_sidebar_marker_readers_preserve_all_three_generations`
- `coordinator::codex_account_sidebar::tests::legacy_marker_never_enters_a_stock_view_without_a_verified_backup`
- `account_portal::tests::legacy_plan_requires_the_exact_original_triplet_before_accepting_a_new_layer`
- `portal_legacy::portal_edit_never_adopts_post_switch_configuration_or_oauth`
- `portal_legacy::gateway_recovery::gateway_user_catalog_needs_no_receipt_and_survives_key_changes_projection_and_return`
- `vault::tests::a_vault_read_never_creates_its_coordination_directory`
- `portal_legacy::gateway_recovery::startup_models_recover_only_with_a_matching_receipt_without_preview_writes`
- `deep_clean::tests::acceptance::l4_cannot_remove_a_home_while_its_connection_or_thread_publication_is_unsettled`
- `compatibility::reconcile::tests::legacy_codex_recovery_requires_explicit_intent_and_verified_stock_before_deployment`
- `portal_account_cases::recovery_retains_unsubmitted_portal_drafts_until_a_switch_really_commits`
- `coordinator::connections::gateway_refresh::gateway_profile_list_uses_the_committed_route_while_another_profile_is_staged`
- `coordinator::antigravity_portal::tests::unchanged_gateway_refresh_preserves_only_an_authenticated_generation`
- `deep_clean::tests::acceptance::native_pending_uninstall_is_discoverable_without_authorizing_the_product_anchor`
- `coordinator::connections::gateway_refresh::gateway_balance_uses_the_verified_active_revision_instead_of_the_first_or_edited_row`
- `coordinator::connections::gateway_refresh::gateway_account_status_follows_the_verified_pointer_and_rechecks_identity`
- `deep_clean::tests::acceptance::running_survivor_does_not_block_an_unrelated_native_uninstall`
- `portal_legacy::gateway_recovery::missing_v3_dormant_proof_is_replaced_only_by_an_explicit_exact_save`
- `portal_legacy::thread_replay_requires_unique_database_and_rollout_ownership_for_both_entry_points`
- `coordinator::connections::session_buckets::tests::explicit_session_retry_requires_a_fresh_pair_even_for_single_buckets`
- `deep_clean::tests::acceptance::selected_claude_msix_requires_local_app_data_before_preview_or_locking`
- `generated_types_and_command_signatures_match_the_checked_in_file`
- `legacy_names_required_keys_and_omitted_options_dispatch_through_tauri`

</details>

## 独立性与并行改动

- 导出 `796c3d2`，用仅含提交源码的副本执行 `cargo check --offline --workspace --all-targets --locked`、`tsc --noEmit`，以及三个客户端和共享组件的七组门户脚本，310 项通过，0 跳过。
- 工作区有 53 个另外保留的源码、脚本和相关文件。九道门禁运行期间，另一任务更新了 `package.json` 的测试清单、`claude/src/portal/models.cjs` 与 `scripts/test-claude-portal.cjs`。新清单包含 Codex 选择器重启记录验证器的测试。测试只读合成输入，不调用实际重启命令。对应差异不在本次提交内。
- 该变化发生后补跑 `npm run test:privacy`，Node 合计 437 项通过、5 项既有条件跳过，Vitest 25 个文件共 713 项通过。另跑 `cargo test -p adapter-claude --locked --lib`，33 项通过、1 项既有忽略。工作台两个集成套件按 `claude` 筛选后 11 项通过、2 项既有忽略、17 项未选中。补测不重复计入上表。
- 复验后的语法树对照确认提交范围四组统计未变。工作区组还包含并行的模型路由与上下文窗口改动，独立核对。旧模型选择器的轨迹查询、重新打开会话等逻辑改由并行任务的请求路由接管，禁止混用会话和草稿的边界由两套测试分别覆盖。

## 证据边界

- Rust 对照 `0a744e7` 的测试清单核对到用例名。原有 47 项未启用用例保持原集合。余额币种测试改名并覆盖美元，仍核验人民币和非法币种。Node 的既有 5 项条件跳过涉及 macOS、创建链接权限与未指定原版 Codex webview。
- 当前工作区保留另一任务的模型路由、上下文窗口和客户端重启等改动。旧的 Antigravity 模型选择器用例在单独导出的提交代码中执行，工作区改为验证当前对话的模型观察与草稿保护。依赖并行工作的代码留在原位，不能把未提交工作区的额外能力当成本地提交已独立包含的能力。
- 交叉编译检查使用本机已有的 x86_64-unknown-linux-gnu、aarch64-apple-darwin 工具链。检查了未在 Windows 激活的导入、类型和错误路径。未生成 Windows ARM64 成品。未实际操作 macOS 应用、Linux Secret Service、Windows 系统凭据或真实厂商卸载向导。
- 旧版 Codex 已验证不具备授权、证据不足、标记不符和备份不匹配的拒绝分支，以及现有黄金样本的组合恢复。尚缺与旧版受支持原版摘要匹配的完整 v1/v2 安装副本来验证真实升级成功路径。旧 Claude 会话若没有原选择记录，只能由用户重新确认，不能推定过去的选择。
- 本次核对截至 Phase 1。尚未进入 Phase 2，没有执行签发、发布或后续代码清退。管理器版本及锁文件包版本未改，未写远端。
## 本地修复提交链

这里列出 Phase 1 里程碑之后、该报告提交之前的本地更改。更早的基线、合流及阶段提交见文首原验收记录。

- `e370c79b262816f454684231814a5de5fb45308f` fix(mcp): bound both stdio transports before allocating an entire line
- `8e4a3f6692c164c7b0f7efb8091623af7d685e6a` fix(portals): align managed keys, paired TUN answers, profile overrides and retry consent
- `4d69d086e0dadaa2593efb91aba342792ee2543c` fix(linux): serialize native credential snapshots on their session bus connection
- `f01714a59e1b73cdf671917ab697b9835b4a2d22` fix(codex): verify embedded addon ABI for new and replayed sidebars and distinguish filesystem redirects
- `2825be32b7d7d45d53924c883547417ce7a27b5a` fix(codex): settle interrupted single-thread history before live recovery
- `ddb49e4fefbc97b9c57c9c25285a8e7faf18a3e9` test(binary-inspect): distinguish removed and inherited fuse states from explicit disable
- `2d66c5c3543215694076a933db56bb69d53ae729` fix(uninstall): release local guards during vendor UI and verify departure before cleanup
- `2209ca8553b75d6e7b5f23f4b3e8bb472fae7667` fix(connections): journal dormant publication and preserve live Antigravity routing across saves and recovery
- `5cba1b6648f8a8b4465df272d452f0ff80412257` fix(balance): preserve USD through IPC, saved profiles and private portal views
- `bbb317a9d74851c7e48e42ffbe941340b0efbc08` fix(scan): retain alternate installations and expose stock restore on plugin-only copies
- `65bb917d916e1af0240d6eeb51acaf2705787c74` fix(cache): bind LocalAppData and packaged code cache cleanup to verified installations
- `a762df6c9863c77f1fb8dda8452bf9b9690687ac` fix(windows): verify native uninstall completion and audit all confirmed process exits
- `84c93d54254e8bbdf073c3bfe0f56a2ac9d02d32` fix(cleanup): protect unsettled profile and conversation transactions in previews and under lock
- `89d5957d0858334aa73d903a187ab3df315ef3f2` fix(uninstall): persist native handoff before dispatch and resume without rerunning a wizard
- `4145b7cbf5337018182f5e39d7f1429a9e5858b2` fix(history): fence legacy thread replay behind active profile and publication checks
- `5ed049f9881628370fb1aeb30fa299661cee51a1` fix(codex): reject unbound legacy inputs before localization or recovery opens a stock view
- `d8271ae2a18ccc48dec09dd292c49e41954cbe31` fix(ui): preserve cancellation and isolate close prompts across physical copies
- `5612f7b27166e9d10126311e10cc6c23718c2451` fix(gateway): preserve live slots and user catalogs across idle, rollback and key recovery
- `4d9117c44662601bebbf77bd668935046dffed99` fix(claude): reconcile signatures in selected destination-only session buckets
- `11f591a741bf8982d4fe909da6f9403b0e8bfc09` fix(antigravity): preserve paired TUN answers in direct legacy balance lookup
- `6ab47ae7004185e53fab9e76af3b868086121978` fix(uninstall): fence pre-dispatch records from legacy cleanup and revalidate old receipts
- `01f428b14f76eb2c78273577cc3120e33e94d27a` fix(cleanup): protect nested Claude configuration homes without extending deletion scope
- `6aa078cdb83b7c2ff353b692aed9ba0978e27483` style(history): format pending transaction assertions
- `e4f5176be6b00c4deee0d37b6704cc0a8ec9a6c6` fix(recovery): preserve portal drafts on idle replay and project saved gateway rows under a read lock
- `6244dc78088c94221a1aaec1659ad6eb4d9cae95` fix(uninstall): surface verified native recovery in the workbench and settle interrupted registration only
- `1d1611d171d22164873433749d4a3c6a2fd60e71` fix(gateway): retain the running generation when profile refresh verifies the same binding
- `fc073e1f277b7298a63571623ed977da9b8b56e0` fix(codex): recover authorized legacy sidebars only after a verified stock preflight
- `b51a888bc455903aa3497ec10337d3f1062f0f8d` fix(gateway): bind balance and account status to the verified running route
- `00cf27288e8ca64389564892970d5b271a9beef6` fix(connections): protect reverse hot switches and validate historical replay ownership
- `04e1a18e98c4e1d7e6aea033ff751c9803a83c6d` fix(cleanup): fence nested profiles and close only the reviewed blocking copy
- `796c3d248bef2a541e0552fb25a8bd57aa24853d` fix(claude): let users retry an interrupted session transfer without switching profiles
