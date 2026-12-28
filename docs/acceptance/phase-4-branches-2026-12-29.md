# CCA-App-Manager Phase 4 旧路径核销

对照 `015a10e`。下表按旧函数中的条件、失败与平台分支分组。同一行的条件指向同一类检查。文件均相对仓库根目录。保留测试消费的底层事务接口，前端命令和协调器方法分开核对。

## 归档与事务

| 旧位置及分支 | 现役落点 | 核对方式 |
|---|---|---|
| `crates/workbench/src/coordinator/installations.rs` 的 `execute_guarded_patch`。目标路径不符、进程占用、旧 WAL、锁冲突、额外文件共享声明失败 | `execute_guarded_archives` 仍先走 `begin_mutation` 和 `claim_for_writes`。共享用户目录的声明持有到事务结束 | `coordinator/tests.rs`、`tests/codex_localization.rs`、`tests/suite_a_claude_antigravity.rs` |
| 请求副包但不存在、只改主包、两包同时改、解析失败、组合后无法写入 | `composition.rs` 的 `ClientDriver::open/layers/bind` 按角色读取可信原件。副包缺失与角色不匹配拒绝。空层由 `ArchivePlan` 区分保留现有包、精确还原和重打包。最终视图仍经 `archive_guard::checked_pair` 及宿主检查 | `compatibility/reconcile_tests.rs`、`phase3_matrix.rs` 及双包精确还原样本 |
| 事务提交前取消、版本漂移、基准错误、签名与封印、额外文件、审计和收尾失败 | `commit_archives` 向 `execute_versioned_archive_plan_with_precommit` 传同一把锁的事务 ID、额外写、签名器、审计和 `bundle_sync`。提交回调、`baseline_error`、`enter_finishing` 保持在同一会话 | `coordinator/tests.rs`、`electron-state/src/tests/retention_signing.rs`、`electron-state/tests/multiprocess_lock.rs` |
| Codex `account_portal.rs` 的 `preserve_active_codex_sidebar_in_plan`。无标记、已移除、v1/v2、v3 缺主块、签名或布局不匹配 | `has_account_sidebar_in_parsed`、`needs_sidebar_stock_restore`、`verify_legacy_codex_input`、`ClientDriver::keep_plugin`。继续保留 `installed_sidebar_info`、`marker_build` 的 v1–v3 读取与缺失原件拒写 | `account_portal.rs` 旧版三件套、真实原版与渲染器绑定测试 |
| 旧主块无替换、有替换、UTF-8 错误、连接块缺失或未闭合、Windows 菜单存在或锚点失效 | `plan_on_view/reapply_on_view` 在最终视图重新定位主块。原件与活动块分开读取，解析连接参数和菜单，校验唯一锚点、标记边界和当前构建。去除只被旧合并调用的 `extract_connection_sentinel_block` 和 `has_windows_menu_sentinel_block` | `account_portal.rs` 的锚点、往返和 ESM 测试，`scripts/test-codex-account-portal.cjs` |
| App Server 主块有无替换、是否启用模型桥，多个预加载器、格式变化、标记缺损、已有与新增条目、写入失败 | `plan_model_host`、`Preload::resolve`、`extract_preload_sentinel_block`、`verify_route_addon` 以及 `AsarOverlay::apply`。主机入口与 ESM 身份变化会中止。保留仍被校验和移除调用的标记提取函数 | `scripts/test-codex-renderer.mjs` 和 Codex 组合事务 |
| Claude `preserve_live_preload_portal`。无块、已有块、重复、孤立尾标记、尾随代码和 UTF-8 错误 | `portal_patch.rs` 的 `strip_claude_portal_from_preload`、`probe_archive`、`reapply_on_view`、`render_preload`。从已验证配置渲染。独立处理 launcher、主视图、ESM、可选模型钩子与 ion 副包 | `subscription_from_dual_archive_keeps_live_portal` 改走真实叠层，保留原有五项断言。另见 `suite_f_portal_and_claude_portable.rs` |
| Antigravity `preserve_active_portal/preserve_portal`。无改动、预加载和主进程分支，UTF-8、孤立或多组标记、锚点异常、写入失败 | `has_portal_layer` 探测主进程、语言服务器、静态与解析出的预加载入口。经 `probe_archive` 校验及 `installed_config` 解析后，`plan_on_view` 重新计算启动点、桥和加载器。空计划由归档动作判定 | `portal_patch.rs`、`scripts/test-antigravity-portal.cjs`、`scripts/test-antigravity-dom-edge.mjs` |

## IPC 与前端

| 原消费者或条件 | 新位置与保留行为 |
|---|---|
| `codex_m2_1.rs`、`desktop_ipc.rs` 的通用还原 | `restore_codex_localization`、`restore_claude_localization` 后以真实事务 ID 核对 `get_audit_logs`，语言冲突与还原分别核销。失效备份、升级、双副本和用户 TOML 的断言保留。 |
| `antigravity_restore_projection.rs` 的通用与专用还原 | 通用协调器仍用 `execute_versioned_restore_with_gateway` 对照专用 IPC。覆盖有门户的坏指针拒写、修复后成功、无门户时保留无关状态和 EXE。 |
| `lifecycle_ipc.rs` 退出策略的正常、提交中、强退和可执行程序的嵌套路径、CLI、禁用更新器 | 保留真实 `get_operation_snapshot` 和 `launch_codex_portable` 命令。窗口关闭与启动分别核对 `coordinator.evaluate_quit_policy` 和 `plan_codex_portable_launch`，未授权路径仍经 IPC 拒绝。保留 `QuitPolicy` 事件类型和阻止退出监听。 |
| `privacy_mode_cases.rs` 的旧启动推送，隐藏与读取两个分支 | 启动默认隐藏，`PrivacyMode::reset_sidebar/read`、`get_privacy_mode` 与 `set_privacy_mode` 处理真实状态。重启、损坏、外部改写和保存失败保持隐藏。 |
| 门户安装的两个可选参数及无门户构建的拒绝路径 | 由编译配置决定。UI 和恢复入口均只传归档，后端仍检查授权、当前实例与功能开关。工作台测试按新命令形状核实仅调用一次。 |
| `InstallationPage` 的目录、清理、托管卸载、导入 | 两个布局直接引用独立的 `CodexArchiveImportSection`。目录和深度清理继续由现役页面挂载。`uninstall.test.jsx` 直接验证 `ManagedUninstallSection` 的中断、L4、清理后收尾和错误。语言冲突入口在路径检查和侧栏词库面板，确认绑定具体目录，隐私模式隐藏路径。 |
| CSS 运行时拼接 | 清点字面量和动态类名。`custom-select--sm` 由 `Select.tsx` 生成，保留。只移除无调用的旧按钮、分组、间距、预设、危险区和空状态等选择器，其他选择器仍保留焦点样式。 |
| 无分支、无引用的图标与常量 | `Icons.tsx` 的 `PlayIcon`、`DownloadIcon` 没有引用。移除 `catalogSources.ts` 多余的发布页常量，Rust 更新器及校验过的发布页仍由 `manager_update.rs` 提供。 |
| 仍有消费者 | `cli_helpers.rs` 的三端余额命令、`verify_endpoint_models` 的绑定及网络契约、`generate-i18n-pack-manifest.mjs` 的手工校验和旧版本标记读取保持可用。 |

## 平台与存储

| 旧条件 | 处理 |
|---|---|
| 发布或调试、缺失文件、策略戳、输出写入错误、非 Windows 构建 | `build_support/native_payload.rs` 校验两份 PE 与策略戳。缺件的调试构建不暴露能力。Release 缺少必需载荷时失败。通过 `TARGET`、`CARGO_TARGET_DIR` 区分跨架构产物。 |
| Windows 系统架构、管理器目标、客户端 ABI、商店包同版比较 | `adapter-shared`、`installer_trust.rs`、`active_installation.rs`、`binary-inspect` 分开处理。拒绝未经支持的混合 ABI、越界安装或不相符的插件。安装检查和写入边界均核对。 |
| Linux 进程读路径、读不到、UID 不同、启动时间变化 | `process_guard/linux.rs` 先按有效 UID 过滤，核对启动时间，降级只认双重桌面特征。复核同一组 PID、启动时间和根，单次消费。信号发送仍走物理路径与进程票据。连接用的独立 CLI 识别单列。 |
| 多挂载副本与版本清单 | `linux_install::include_mounts` 汇集全部不同挂载点，`select_antigravity` 与 `client_track` 使用同一路径指纹，切换时按所选根复验。前端不暴露隐私路径。三个客户端分别读来源信息，按输入顺序合并。每个客户端的路径比较键只在本次清单中复用。 |
| 进程间通信与本地加密 | `protocol_activation.rs` 仅接收单一 URL，对齐插件 D-Bus 对象路径，激活令牌不发给页面。`vault/linux.rs` 保留总线租约和系统集合，显式解锁不持文件锁。`vault/local.rs` 复用原槽位协议。标记已损坏且有槽位时拒绝自动换库。 |
| 审计普通追加、事务重放、升级、轮转、截尾、清空、文件失效 | `audit_store/index.rs` 的指纹只选择候选偏移，命中后仍回读 JSON 并调用 `same_event`。旧版逐文件回滚、未结束升级、水位、损坏历史和缺换行仍由原扫描器处理。 |
| 扫描缓存缺失、过期、同大小改写、签名树和分块 | Windows 仍为 DPAPI。Unix 仅在显式持久化时写私有记录。归档块和外部树分开判断，原件写入、备份与还原不采纳展示缓存。 |

## 按旧版本行号逐组复核

以 `015a10e` 为对照，对 77 个变动的生产源码路径解析 Rust、JavaScript 和 TypeScript 语法树，排除测试、示例和生成文件。旧控制分支与错误检查共 5,448 个，新树 5,734 个。5,223 个在原位置匹配，81 个在其他位置匹配。下表列出无法直接按表达式匹配的 144 个检查。一个源码行可以包含多个错误传播点。语法树用于定位，行为以调用链和回归结果核实。

| 原文件及行号（在 `015a10e` 中） | 检查数 | 当前实现或退役依据 |
|---|---:|---|
| `antigravity/src/asar_patch.rs:163,165,166,168` | 5 | composition.rs → ClientDriver::keep_plugin，live 读取与探测错误向上传递 |
| `antigravity/src/asar_patch.rs:171,173,174` | 3 | portal_patch.rs → reapply_on_view / plan_on_view，AsarOverlay::apply 承接写入和空改动 |
| `antigravity/src/portal_patch.rs:591,594,597` | 3 | has_portal_layer / probe_archive / installed_config，未安装、孤立和重复标记分别处理 |
| `antigravity/src/portal_patch.rs:604,605,606` | 3 | plan_on_view → patch_main / startup 和预加载计划，保留桥探测 |
| `claude/src/lib.rs:385` | 1 | detect_claude_installation_with_registered_store_roots，对每个系统程序目录分别保留枚举失败分支 |
| `claude/src/portal/models.cjs:246` | 1 | allows → active.routes.get(id)?.kind，未激活时仍读取当前配置 |
| `claude/src/portal/models.cjs:283` | 1 | options → usesHandbackOverride，仍只处理 GPT 且显式设置优先 |
| `claude/src/portal_patch.rs:512` | 1 | surface_report，安装时检查启动器指定或 index 主块，诊断时保留全量搜寻 |
| `claude/src/portal_patch.rs:804,806,807,813` | 4 | strip_claude_portal_from_preload / probe_archive / render_preload，保留异常边界拒绝 |
| `codex-sidebar-native/src/lib.rs:4,7` | 2 | 原生模块和入口的 Windows x64、ARM64 条件及依赖同步 |
| `codex-sidebar-native/src/portal.rs:252` | 1 | antigravity_credential_flavor，OnceLock 仅缓存编译配置的解析结果，解析失败仍拒绝 |
| `codex/src/account_portal.rs:1590` | 1 | installed_binding / probe_archive，连接标记必须闭合 |
| `codex/src/account_portal.rs:1632,1633,1636,1639,1640,1642` | 6 | has_account_sidebar_in_parsed / needs_sidebar_stock_restore / ClientDriver::open，保留移除与旧版原件校验 |
| `codex/src/account_portal.rs:1644,1645,1647,1648,1649,1651,1652,1654` | 10 | reapply_on_view → inspect_sidebar_layout_in_parsed / installed_binding / replace_anchor |
| `codex/src/account_portal.rs:1659,1660,1661,1663` | 4 | reapply_on_view → flags.windows_menu / menu_replacement / spec.replace |
| `codex/src/account_portal.rs:1666,1667,1668,1669,1670,1672,1673,1674,1675` | 10 | plan_model_host / flags.wants_host / verify_route_addon，继承模型桥和宿主校验 |
| `codex/src/account_portal.rs:1678,1679,1680,1681,1682,1684,1685,1687` | 9 | Preload::resolve / extract_preload_sentinel_block / strip_codex_portal_preload_sentinels / spec.replace |
| `shared/portal-main-helpers.cjs:903` | 1 | modelSections → productIndex，未登记产品线仍排在已登记产品线后 |
| `connections/src/vault.rs:70,84,112` | 3 | with_store_lock / lock_error，加入 Linux 私有库分支。读取缺锁不创建，写入独占，缺锁读后复核 |
| `electron-state/src/scan_cache.rs:309` | 1 | archive → BlockIndex::matches，要求文件戳、头与块范围同时匹配 |
| `scan_cache/persistent.rs:99,145` | 3 | decrypt / read_snapshot / save_encrypted，Windows DPAPI、Unix 私有记录分流，共用时效和上限 |
| `workbench/src/audit_store.rs:65` | 1 | scan_offsets，保留未终结尾行与损坏完整行的不同处理 |
| `workbench/src/audit_store.rs:541,545` | 2 | LedgerIndex::inspect 逐段处理归档与活动文件，冷启动、失效和未知身份完整扫描 |
| `workbench/src/claude_protocol.rs:201` | 1 | client_track，按客户端和前缀匹配，只接受 64 位小写十六进制物理标识 |
| `compatibility/reconcile.rs:214` | 1 | probe_stamp，原实例、版本及摘要与选中的原生插件一起绑定，序列化错误继续上抛 |
| `workbench/src/config_health.rs:393,399` | 2 | inspect_config_health_with_preloaded_tail，排除重定向和服务目录，继续查看历史安装根 |
| `antigravity_plugin/unix.rs:188,193` | 2 | install_antigravity_app_plugin，保留提取限额与无链接树检查，在前后追加目录身份复核 |
| `coordinator/installations.rs:199,200,202,208,210` | 5 | ClientDriver::open / layers / bind → archive_guard::checked_pair，缺副包与读失败继续拒绝 |
| `coordinator/installations.rs:219` | 1 | commit_archives，提交前回调、审计及签名保持在统一会话中 |
| `workbench/src/diagnostics.rs:154,163` | 2 | sanitize_action_token / sanitize_app_token，只有受控清单可进入诊断，其余归类 other |
| `workbench/src/installer_trust.rs:259` | 1 | adapter_shared::windows_native_arch，保留 0xaa64、0x8664 及未知值 |
| `workbench/src/process_guard.rs:770,1511,1514,1520,1568,1733` | 7 | Linux 使用 linux::entries / sample，按有效 UID 与两次启动时间核实。非 Linux Unix 仍用 ps，Windows 仍用独立枚举 |
| `workbench/src/scan/tracks.rs:186` | 1 | select_antigravity，选中副本与活动标志按物理挂载区分 |
| `scripts/prepare-codex-sidebar.mjs:7,13,17,19` | 4 | nativeBuilds 与入口循环，非 Windows、无门户、两目标和构建失败分别处理 |
| `src-tauri/build.rs:26,28,39,40,43,44` | 6 | write_connection_flavor → native_payload::embed，双架构插件与策略戳检查 |
| `src-tauri/build.rs:199,202,204,207,208,211,212` | 7 | embed_codex_portable_launcher → native_payload::embed，检查两份启动器、输出目录、复制和 Release 缺件 |
| `src-tauri/src/codex_sidebar.rs:149` | 1 | installation_policy → pinned_balance_helper，使用该宿主对应的原生载荷 |
| `src-tauri/src/commands.rs:230,253` | 3 | recovery_plugin / prepare_recovery，插件关闭、校验失败和准备失败向调用方返回 |
| `src-tauri/src/commands.rs:372,410` | 2 | antigravity_portal_config / claude_portal_config，按当前载荷生成绑定 |
| `src-tauri/src/commands.rs:461,462,478,481,484,485` | 7 | inspect_config_plugin_blocking，先选 ABI，继续检查目标、完整性、策略及三端入口 |
| `src-tauri/src/commands.rs:595,635,651` | 3 | preview_codex_account_sidebar / apply_checked_codex_sidebar，共用当前宿主的策略和载荷，重新校验确认票据 |
| `src-tauri/src/commands.rs:1891,1894` | 2 | PrivacyMode::reset_sidebar / read，启动及读取不改持久偏好 |
| `src-tauri/src/commands.rs:2754,2764,2769,2773` | 4 | install_portal_native / publish_portal_native，按构建条件分流，校验通过后才发布 |
| `src-tauri/src/commands.rs:2911,2999` | 2 | apply_antigravity_in_process_portal / apply_claude_in_process_portal，配置读取失败阻止部署 |
| `src-tauri/src/portal.rs:519,573` | 2 | system_launch_verified_installer / system_reveal_file，PATH 查找 xdg-open，保留参数边界与启动错误 |
| `src-tauri/src/protocol_activation.rs:112` | 1 | single_instance → receive_arguments，不合规参数不唤醒。仅通过后转交令牌 |
| `src/shared/ipc/diagnostics.ts:122` | 1 | 取消无调用的退出策略查询。普通预览环境无原生退出，桌面窗口仍检查策略并发送阻止退出事件 |
