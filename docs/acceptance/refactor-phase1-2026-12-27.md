# CCA-App-Manager Phase 1 组合事务与门户一致性

基线为 `38a9989`。本阶段按架构评审第 3.1、3.4、4、5.1、6 章核对。表中 Rust 模块路径以 `crates/` 或所属 crate 为起点。

## 设计条款与验收位置

| 条款 | 实现文件 | 验证位置 |
| --- | --- | --- |
| 3.1、4.2、5.1、6.0 归档叠加 | `foundation/asar-core/src/{overlay,parser,patcher}.rs`、`engines/electron-state/src/tx.rs`、`tx/archive.rs` | `asar-core/tests/composition.rs` 与 `electron-state/src/tests.rs` 对照物化与内存视图、跨块数据、原版双包及中断恢复 |
| 3.1、4.2、Phase 1 三端组合 | `workbench/src/coordinator/{composition,code_cache,claude,antigravity,codex}.rs`、两端 `*_portal.rs` 和 `codex_account_sidebar.rs` | `workbench/tests/support/{composition,composition_matrix}.rs` 中三端黄金样本、三轮保留另一组件、重复安装零写入和完整还原 |
| 3.1、4.2、6.0 R4、R5 | `workbench/src/compatibility/{language,preferences,reconcile,recovery}.rs`、`coordinator/lifecycle.rs`、`adapter-codex` 的 `account_portal.rs` | `reconcile_tests.rs` 的单次审计、意图保留、缓存丢失、离线交接，`account_portal.rs` 与 `codex_account_sidebar.rs` 的原版三元组及歧义启动器 |
| 3.4、4.3、6.0 R6、R7 | `connections/src/{profiles/antigravity,switch/storage,switch/provider_library/portal_key,history,history/database,vault}.rs`、`coordinator/connections/gateway.rs` | `connections/tests/switch/portal_legacy.rs`、`scripts/test-portal-transition.cjs`、`scripts/test-antigravity-portal.cjs`、`tests/frontend/desktop-route-observation.test.jsx` |
| 3.4、5.1 门户内核 | `adapters/shared/{portal-main-helpers.cjs,portal-widget.js}`、三端门户、`verifier/src/portal.rs`、`src-tauri/src/portal_package/rpc.cjs` | 三端门户 Node 测试、`scripts/check-portal-bundle.mjs`、`verifier/src/portal/tests.rs` 及 Tauri 包测试 |
| 5.1、6.0、Phase 1 基础设施 | `foundation/binary-inspect`、`adapters/shared/src`、`adapters/codex-launcher`、`coordinator/store_portable.rs` | 两个共享库的 `src/tests.rs`、发布中断测试及 `suite_f_portal_and_claude_portable.rs` |
| 5.1、6.0、Phase 1 双布局 | `scan/capabilities.rs`、`src/shared/clientCapabilities.ts`、`ProcessCloseController.tsx`、`ModalDialog.tsx`、`BalanceReadout.tsx`、`MissingPackDialog.tsx` | `tests/frontend/{client-controls,workbench,client-compatibility}.test.jsx`、`src-tauri/tests/ipc_contract.rs` |
| 5.2、6.0 R2 | `operation_guard.rs` 与 Tauri 进度事件、`claude/src/portal_patch/model_hooks.rs` | `display_labels_preserve_internal_operation_identity`、原磁盘 v1 静态夹具、`each_hook_has_a_versioned_inverse_and_legacy_bytes_are_preserved` |

## 专项验证

| 条款 | 失败条件与改动 | 复验 |
| --- | --- | --- |
| 3.1、4.2 | 重复安装 Codex 侧栏仍有写入，改用核验后的空事务收据。Claude 单独关闭汉化时按副包角色恢复原版 | 三端各三轮，检查条目内容、文件摘要、时间戳、完整性槽、外部 TOML 及保留组件 |
| 3.1、4.2 | Claude Store 同步选错便携副本，或将 MSIX 包壳版本用于内部归档备份。按选中的物理根交接并读取实际包体版本。旧记录缺少词库或语种时要求显式选择 | `coordinator/claude_handoff_tests.rs` 的副本、版本、签名频道和自定义快照测试，`store_portable.rs` 的 Packages 双向目录关系测试 |
| 3.4、4.3 | Antigravity 完整还原前先确认原生网关可以重新接管，失配不写。单线程迁移未完成时拦截共享配置写入。地址相同但协议或外部凭据变化时拒绝接管 | `src-tauri/tests/antigravity_restore_projection.rs`、`connections/tests/switch/portal_legacy.rs` |
| 3.4、4.3 | Codex 排队后变更线路、隐私模式或进程内状态时丢弃旧投影。已确认的切线只能清理同物理目录、同内容摘要的旧草稿。旧凭据验证槽布局保持可读 | `scripts/test-codex-account-portal.cjs`、`coordinator/connections/portal_draft.rs`、`codex-sidebar-native/src/portal.rs` |
| 3.4、5.1 | 构建配置指定验证端点协议。旧配置保持 Bearer，独立余额端点保留其原有认证约定。隐私遮罩阻止模型编辑时明确提示 | `src-tauri/tests/support/flavor_presentation_cases.rs`、`verifier/src/portal/tests.rs`、`scripts/test-portal-widget-layout.cjs` |
| 4.3、5.1 | Antigravity App 单端账户状态链接在 Windows、Linux 使用本机协议，macOS 由主窗接收。保留 IDE 扩展公开链接与切线授权限制 | `scripts/check-portal-bundle.mjs`、`src-tauri/tests/build_flavor.rs`、`src-tauri/tests/support/local_portal_cases.rs`、`tests/frontend/local-portal.test.jsx` |
| 5.1、6.0 | 进程关闭公共函数改在应用层导入 IPC，独立 Edge 页面继续拦截真实进程访问 | `scripts/test-deep-clean-edge.mjs` 76 项检查、12 次合成预览、0 次执行，保留原隔离断言 |

## 门禁回归

| 现场 | 原因及修复 | 保护测试 |
| --- | --- | --- |
| 深度清理浏览器验收误加载 IPC | 进程关闭封装移到应用层，修复隔离页面的依赖边界 | `scripts/test-deep-clean-edge.mjs` 的打包依赖检查及 76 个页面检查 |
| 单端打包误要求本机协议 | 按有效入口区分本机账户状态和公开网站，独立检查构建配置、协议来源及请求动作 | `build_flavor.rs` 的单端矩阵、`local_portal_cases.rs` 和 `local-portal.test.jsx` |
| 重复汉化固定检查 dist/preload.js | 在读取门户专用入口前识别已部署模块或钩子。未安装门户的版本允许已核验词库指定其他入口，残缺钩子仍进入严格检查 | `custom_preload_needs_no_portal_layout_but_damaged_hooks_are_not_discarded` 与 `version_pinned_preload_uses_verified_override_and_survives_relocalization` |
| 取消时 Idle 可能抢先于上一代进度 | 在同一操作内部有序投递，不占用全局状态锁执行回调。不同操作能并发推进 | `operation_guard.rs` 的并发栅栏、重入取消，`src-tauri/tests/operation_cancel.rs` 的真实回环请求与 IPC |

## 旧分支与新落点

| 原有分支 | 现有落点与约束 |
| --- | --- |
| `TranslationInput::bind` 的备份摘要检查、已存在插入项、排除相同内容、绑定原始文件 | `bind_view` 再验原始摘要，`AsarOverlay` 合并覆盖项和插入项，`ArchivePlan` 用目标头与完整性校验决定零重写，实际 WAL 前像固定为 live。无覆盖且与原版不同的角色直接按原版字节还原 |
| 五处幂等复核中的已修改基线、缺备份、备份损坏、macOS 摘要、PE 槽、故障注入、空事务审计 | `ClientDriver::open` 和 `verified_noop` 共用核验与日志。签名失败、未知修改与缺失备份继续进入 `baseline_error`。各入口保留故障注入分支、状态转换、外部配置写集和 Antigravity 缓存选项 |
| 五处 Antigravity 只写主包 | `archive_target` 统一去掉可执行文件和副包写角色，`ReadOnlyExeFallbackVerifier` 保留原厂签名验证 |
| Claude 原有双包与入口钩子 | 从已验证原版重建启用层。关闭汉化时副包独立精确还原，保留主包门户。已知旧模型钩子按完整旧表达式可逆迁移，新版逐对检查注释边界 |
| Codex 侧栏安装、选择性移除、完整移除 | 安装与选择性移除保留预览摘要和提交前 webview 复核。旧标记核对原版归档、PE、独立渲染器，验证还原 PE 槽后与原版完全一致。完整移除保留 restore WAL，配置字段和内置插件沿用外部写集 |
| Store 发布、回滚与失败清理 | `StorePortablePublisher` 共用父锁、预检、内容快照、暂存和发布。Codex 选择扁平化目录并保留启动器，Claude 保留包目录和 CLI、Desktop 路径保护。v1 只读恢复和在途备份保护仍有效 |
| 门户请求、worker、监听器、MCP 请求 | `pinnedJsonRequest` 保留各类响应码、上限和严格解析，监听器及 worker 保留超时与资源释放。共有 JSON-RPC 分派继续由各传输入口处理各自的帧、生命周期和能力 |

## 度量与复验边界

- 对照 `38a9989` 和 `9a8cdaf` 的 Git 导出目录，采用 jscpd 5.4.4，参数为 `--min-tokens 50 --min-lines 5 --max-lines 10000 --max-gap-lines 0 --mode mild`。保留模块目录中的测试。协调层 515 / 15311 → 346 / 16895，重复行减少 32.8%。前端功能目录 255 / 23250 → 144 / 22973，减少 43.5%。未将工作区的其他变更计入。
- 已知三端组合包和 R5 交叉错配使用仓库测试包和静态摘要。真实历史 Codex v1、v2 旧版安装的升级仍需在对应实包上复验。Claude 运行时另有真实签名镜像冷下载、导出、离线安装及再次扫描测试。
- 单独导出 `fd6c945` 的门户脚本、适配器和测试夹具，七套 Node 脚本共 302 项通过。此检查独立于用户正在编辑的模型排序、图标、模型桥和上下文窗口。
- 未暂存的并行编辑继续保留。工作区内对并行逻辑做了少量集成调整，涉及模型排序中上下文变体和日期后缀的先后次序、模型桥失配时的本地阻断与隐私复核、两处多余借用和测试格式。它们依赖并行任务新增内容，未计入本阶段提交。后续复核以并行任务完成时的状态为准。
- 未调整管理器版本，未写入远端、执行发布、修改发布开关或签发正式兼容快照。协议测试使用模拟构建配置和非生产凭据。操作系统账户、桌面开窗、安装器协议唤起及跨平台签名信任仍需在真机上核验。

## 测试方式和版本核对

- 版本基准为 `38a9989`。Cargo 工作区、前端、锁文件和 Tauri 的 CCA-App-Manager 版本均为 `1.0.0`。对比 Cargo.lock，既有 18 个工作区包的版本未变，新增 `adapter-shared` 和 `binary-inspect`。
- Windows 主机使用 PowerShell。Rust 测试使用单独的 `target/architecture-windows` 和 `CARGO_PROFILE_TEST_DEBUG=0`，减少调试符号占用。最后一次前端测试使用 `VITEST_MAX_WORKERS=1`。未禁用或放宽任何既有断言。
- 取消事件按确定性同步测试复现，旧版输出过 `[1,3,2]` 和 `[2,1,3]`。修复后工作台进度测试 10/10 通过，原始 IPC 取消用例通过，同一二进制独立单线程重复 20/20 通过。
- macOS ARM64 与 Linux x64 均经 `cargo check --workspace --all-targets --locked` 交叉检查。交叉检查使用本地 Zig、目标标准库和 Linux 的 pkgconf/sysroot。没有启动 macOS 原厂应用，也没有生成或声称完成 Windows ARM64 真机验证。

## 九道门禁

本轮在 Windows 当前工作区按顺序执行。第八道首次全量运行暴露了自定义预加载入口和取消事件顺序问题。两处 Rust 修复后从第五道重新检查，以下记录各门禁最终退出状态。专项属于重复核验，不能与全量数字相加。

| 顺序 | 命令 | 退出码 | 结果 |
| --- | --- | --- | --- |
| 1 | `npm run build` | 0 | 9 份词库与清单一致，TypeScript 与生产构建通过 |
| 2 | `npm run test:privacy` | 0 | Node 443 通过、5 条条件跳过，Vitest 22 套共 666 通过 |
| 3 | `npm run test:dom-edge` | 0 | Edge 12 套通过，含三种中文区域和内容保护 |
| 4 | `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 0 | 4/4。真实 Claude 2.1.358 镜像、导出、离线安装和复扫通过，直连原厂的控制请求被拒绝 |
| 5 | `cargo fmt --all -- --check` | 0 | 格式一致 |
| 6 | `cargo check --workspace --all-targets --locked` | 0 | Windows 工作区与全部目标通过 |
| 7 | `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 0 | 无警告 |
| 8 | `cargo test --workspace --locked --no-fail-fast` | 0 | 工作区 1057 通过、0 失败、47 条既有忽略。另通过 Windows 冷启动及转发协议验收 |
| 9 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 0 | 三组重复核验 76 通过、0 失败、1 条既有忽略 |

Node 条件项是三个 macOS 测试、一个无法创建符号链接的 Windows 测试和一个需要原始 Codex webview.asar 的测试。Rust 既有忽略项主要依赖原厂安装、真实凭据库、图形桌面或联网环境。专项中未运行的是需要真实签名源及两个已签名安装版本的首次安装升级用例。没有把这些条件项统计为已通过。

## Phase 1 本地提交链

范围从 Phase 0 里程碑之后至最后一笔代码修复。验收文档随阶段里程碑提交。

- 7e03a1b89db0399cdae7caf84e9b26eda41921e8 feat(foundation): introduce bounded binary inspection and shared adapter policies
- 1d77b5f90b317184416e5772be0c4212b058ed75 feat(asar): compose immutable indexed layers against one stock input
- b5a93372ddcaf3d8645f229078674fa114ec9a92 feat(electron-state): bind stock archive actions to live WAL preconditions
- 51700ce8cb8f6d896b0a786999005cccf48eb28d refactor(adapters): share native checks, CLI resolution and reversible portal sentinels
- 3955d0166d57989cb7362099dd8e030b673b38be refactor(ui): drive both layouts from client capabilities and one process-close controller
- 69f898c9bfdc718affd7881c70d3bc9408552659 refactor(ui): share balance rendering and visible account request lifetimes
- e8f5f54061712e60f984c98a734983873b63d69a refactor(workbench): share locked Store publication and preserve client-specific layouts
- f046870612c077295d69b0f26f85b3b402a382ae fix(ui): poll the selected desktop route across all three clients
- 822eed2db6b3405f28b8b87515bf3941811f27fa feat(ui): separate language and plugin recovery with explicit custom pack choices
- a48da1d64c0c57ebec2108266731c13b7efc4866 chore(ipc): export per-installation capabilities and launch routes
- 3217a258d1d6c1efc09e420f103ca269e01d1ae8 fix(connections): project the active gateway and preserve independent configuration across recovery
- fd1ee403ec0872b844d847e5d821c3220cab7db3 refactor(portals): share network policy, route rollback and process lifetimes
- 938cb80e9fc0bfe05ad3d5d02e0818a3f2cce6dc refactor(mcp): use one bounded JSON-RPC dispatcher for the three transports
- eb48f1309c2e794779e034b5a671e515d2b872ff feat(adapters): compose portals directly on immutable archive views
- 254ee862d49e78f8ade7a590695407513eb94b0e fix(ui): require a pack choice when background recovery cannot read the original
- f5ee1974886a4c0fbf74370fb1df25eabfd55aaf fix(progress): normalize portal display labels while retaining internal and journal identities
- a00769f12d954ee05b17f12e4d1d91fd10e5c835 test(workbench): pin archive golden masters and repeat all three composition matrices
- 361ba4f7dcae3bf22485601ca0ab210a5635f6f2 fix(claude): delimit reversible model hooks and verify their legacy expansions
- 816042853257cbd4e8313cb13b082e1aa57ec78e feat(workbench): compose verified stock layers, separate language removal and audit zero writes
- c80ceddace7a2afec0355f3361a0718462b2749b fix(codex): prove legacy stock recovery before planning a replacement sidebar
- d75eb3fb281f7d2763c3bf9afc5e0c4eedce06b5 feat(compatibility): cache validated custom packs and reconcile authorized layers in a single transaction
- ca497ab6814dd2e577f25858c80b5f2ef1fe7e6d fix(codex): discard queued catalog projections after route or privacy changes
- 877a28ad3c3c2f8b452f09ee1cd62eafb81e8c5c fix(antigravity): validate the portal route and project the native gateway on full restore
- dda72742e622cf3dab3d0a56dd1b460ac36a789c fix(ipc): pass the selected gateway projection to archive recovery
- 5b4bd9a2e385edacb01e9f8ce6591990e15e5b98 fix(ui): keep process IPC behind the application boundary in isolated clean previews
- 8af576f283a239749a3f73a016b75e79a0596580 fix(connections): fence unfinished thread migrations and validate gateway ownership on every projection
- 51f4fafaeb09b56661f0130ebee7acab6938fbc8 fix(recovery): retain the custom pack prompt through cooldown and plugin failures
- ac0369adeba2ae012d639c7a1a55efbaab1a68e7 fix(portals): retire only the unchanged draft for the switched physical home
- 88fd9f84ef1ce5e7d7dca69072caea4d71bf6692 test(portals): run transaction, worker and JSON-RPC regressions in the privacy gate
- eb0c6931978b75c95d8f7203331e83622651e11a fix(verifier): bind validation to the configured protocol and distinguish private model edits
- 70239a5c9955fbec635b324a6b39275684ea9b5a fix(store): replay the selected copy’s verified language and preserve profile locks
- 609a197aa7dc3d531cda55e92ba96db77af662e7 fix(portal): authorize account-only Antigravity App links while keeping IDE bundles web-only
- fd6c9455b224236054a00a48574e890c58b5fc12 fix(portals): carry declared model discovery protocols through desktop and validation requests
- 1808631380dbbfe47a2cf9046768bfea6d650db0 fix(antigravity): accept verified custom preloads while refusing partial portals
- 9a8cdafc80e4aa28b3d4d400aebc9f7ca1fb39d8 fix(workbench): preserve per-operation progress order through cancellation and reentrant delivery
