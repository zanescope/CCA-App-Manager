# CCA-App-Manager 架构重构验收记录

本记录按[重构蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)区分已验证范围和待验项。Windows 上的模拟应用包测试不能代替 Mac 签名和系统事件真机验收。

## Phase 0 开工现场

| 提交 | 内容 | 核查方法 |
| --- | --- | --- |
| `2f73fd8` | 从 `9dc8154` 冻结 102 个在途文件，含 9 个新增文件 | 暂存树和快照提交树一致，提交后工作区干净 |
| `6b77e13` | 合入 `53f57e2`，共同祖先为 `8dd616e` | 保留双亲。核对全部同改文件的新增行，逐段处理冲突，通过 Rust 导出器再生成 IPC，TypeScript 检查通过 |
| `38c41e7` | Claude 运行时准备失败时保留上次成功记录，按版本顺序提示 | `tests/frontend/claude-runtime.test.jsx` 新增失败升级、尾零等价和旧清单用例 |
| `061c54c` | 接通 Mac 交接补丁中的原生语言路径 | `crates/workbench/tests/codex_localization.rs` 先复现 preload 被改写，再验证首次、重复与还原时应用包摘要一致 |
| `110f549` | 文件祖先校验与 Windows 重解析点 | `crates/workbench/tests/path_ancestors.rs` 实际创建 Junction 验证已存在和未创建叶项。`fs-guard` 固定 WOF、云文件和危险标签 |
| `3e76e00` | 文件锁超时与有序加锁 | `tx-engine/src/shared_state.rs` 的倒序、重复根和部分获取失败测试，`file_lock.rs` 的定时争用测试 |
| `8c2676e` | 运行时清单、分架构校验、安装目录与退出预约 | `coordinator/claude_runtime/tests.rs` 及 `operation_guard.rs`。未提供实包时，条件执行的实包用例不能作为实包验收依据 |
| `ba3d19f` | 移除盘符根部测试目录 | `scripts/test-privacy.mjs` 禁止该类路径加入便携扫描 |
| `17e7fa4` | 老版磁盘协议夹具 | `tests/fixtures/disk-v1` + `crates/workbench/src/coordinator/tests.rs` |

## 合流核对

蓝图列出的九个文件均已复核。实际出现十个文本冲突，`useWorkbench.ts` 两边已有等效变化，另有两个前端文件需要手工合并。

| 模块 | 合并判据 |
| --- | --- |
| `installer_trust.rs` | 保留 Windows 安装器版本和签名校验，`plan_desktop_install` 在进程守卫前拦截降级或不可比版本，交互式同版只核实交接 |
| `test-codex-renderer.mjs` | 同时保留两套 Windows bootstrap 和 chunk 摘要、Mac 41890 bootstrap、原生三种中文词表与旧版离线 Provider 校验 |
| `deep_verification_webview.rs` | 保留生产进度监听、WebView2 独立目录、WKWebView 隔离连接和后台启动，两端在加载完成后再执行脚本 |
| `operationError.ts` | 保留凭据库错误映射、历史原因和 Claude 官方预览上下文 |
| `useWorkbench.ts` 与 `useLocalization.ts` | 透传持久警告，Mac 成功和警告都保留封印提示 |
| 两种主卡片与 `clientMetadata.ts` | Mac 查词、Windows 便携切换、操作中禁用条件同时生效 |
| `workbench.test.jsx` | 保留两种安装路径及两种 Mac 包名的状态提示断言 |
| `generated.ts` | 用 `cargo run -p cca-app-manager --locked --example export_ipc` 同时导出查词和自更新命令 |

### 双方同改的 43 个文件

- `.github/workflows/ci.yml`
- `Cargo.lock`
- `crates/adapters/antigravity/src/lib.rs`
- `crates/adapters/codex/src/lib.rs`
- `crates/engines/connections/tests/switch.rs`
- `crates/workbench/src/compatibility/reconcile_tests.rs`
- `crates/workbench/src/installer_trust.rs`
- `crates/workbench/tests/codex_localization.rs`
- `crates/workbench/tests/release_localization.rs`
- `docs/design/client-portal.md`
- `scripts/test-codex-account-portal.cjs`
- `scripts/test-codex-renderer.mjs`
- `scripts/test-error-copy.mjs`
- `scripts/test-portal-widget-layout.cjs`
- `src-tauri/src/commands.rs`
- `src-tauri/src/lib.rs`
- `src-tauri/src/local_portal.rs`
- `src-tauri/src/portal.rs`
- `src-tauri/tests/connections_ipc.rs`
- `src-tauri/tests/deep_verification_webview.rs`
- `src-tauri/tests/ipc_contract.rs`
- `src-tauri/tests/support/ipc_contract.rs`
- `src-tauri/tests/support/portal_cases.rs`
- `src-tauri/tests/support/verification_desktop.js`
- `src-tauri/tests/support/verification_desktop.rs`
- `src/app/App.tsx`
- `src/app/WorkbenchHeader.tsx`
- `src/app/useWorkbench.ts`
- `src/features/advanced/AdvancedToolsPage.tsx`
- `src/features/connections/ConnectionsPage.tsx`
- `src/features/connections/PortalInstallSection.tsx`
- `src/features/connections/operationError.ts`
- `src/features/connections/useConnectionPanel.ts`
- `src/features/localization/ClientLocalizationCard.tsx`
- `src/features/localization/SidebarClientHeroCard.tsx`
- `src/features/localization/clientMetadata.ts`
- `src/features/localization/localization.css`
- `src/features/localization/useLocalization.ts`
- `src/shared/errorCopy.ts`
- `src/shared/ipc/generated.ts`
- `src/shared/ipc/localization.ts`
- `tests/frontend/connections.test.jsx`
- `tests/frontend/workbench.test.jsx`

## 三端保留行为

| 客户端 | 原版和归档 | 安装与连接 |
| --- | --- | --- |
| Codex | 切换原版视图前核对现网主程序完整性，保留旧侧栏标记读取，Mac 原生语言模式不改预加载脚本 | 扁平化商店包的 app 目录，保留 LaunchCodex.exe。同锁处理 SQLite、JSONL，运行中的 app-server 需确认重载 |
| Claude | 主副包分开判断还原，保留 launcher.js 上游钩子和权限限制 | 保留 app 子目录，区分 Desktop 和 CLI，跨模式清洗 thinking 签名，多个非空会话桶须显式选择 |
| Antigravity | 单主包与 Shadow DOM 正文、代码保护 | 分开识别物理副本。OpenAI、GenAI 两种协议都绑定同代凭据，失配时阻止外发并允许用户自救 |

## 分支迁移记录

| 原逻辑 | 新位置和行为 |
| --- | --- |
| `checked_path` 就近向上寻找父目录，`normalize_for_prefix` 另行处理已存在路径 | `tx-engine/src/shared_state.rs` 从根检查所有已存在组件。空路径、相对路径、父跳转、名称代理和未知标签拒绝，叶项缺失时解析最近已有祖先再追加后缀。Windows 尾点、尾空格和数据流别名拒绝 |
| `try_acquire_codex_config_lock` 的空配置、同一根、跨根与连接刷新分支 | `acquire_install_and_shared_locks` 在获取锁前确定资源集合，配置未提供时只锁安装目录，同一根按物理键去重，跨根按序获取并绑定外部文件，锁后重核身份。争用统一限时等待，失败释放整个集合 |
| `lock_publish_parents` 的嵌套目录处理 | 目标等于或包含受保护目录时仍拒绝。目标位于受保护目录内时将父子根一起提交给有序锁，独立目标只锁自身 |
| `send_unix_signal` 和 Unix 内误植的 UAC 分支 | `process_guard.rs` 在信号前逐个检查进程身份，正 PID 才会进入 `libc::kill`。原有 TERM 等待与 KILL 兜底保留，ESRCH 由复查处理，EPERM 仍报权限不足。Windows 路径仅在 Windows 编译 |
| 关进程时扩大到默认便携副本、无路径目标无法提权核对 | `coordinator/mod.rs` 限定单一安装目录，`process_guard/ticket.rs` 按创建时间核实进程身份。Windows 窗口关闭和强制结束前核对同一生命周期，受保护进程仅可由提权脚本复核映像和时间。共享配置写入仍需独立检测全部副本 |
| 卸载和 CLI 的顺序锁 | `installer/src/uninstall.rs`、`cli_manager.rs` 与 `coordinator/lifecycle.rs` 在删文件前获取整组锁，涵盖 L4、共享配置和 PATH。恢复时保留原有计划摘要、所有权、用户增加文件保护和审计后收尾 |
| 审计清空与重放 | `audit_store.rs` 先结算历史升级，保存清除代次和事务指纹。相同事务在其他安装根的合法事件仍然可写。`coordinator/recovery.rs` 复核未扫描的状态目录和未决连接 |
| 端内改钥和回切官方 | `switch/provider_library/portal_key.rs` 和 `profiles/{codex,claude}.rs` 保留受管字段之外的后增配置。旧凭据槽回放与崩溃恢复分别由 `portal_legacy.rs` 和切线测试覆盖 |

## Phase 0 条款与测试索引

下表标明交付范围和对应证据。需另一个阶段验收的内容列在该阶段，实机验证与工作台夹具分开记录。

| 蓝图条款 | 实现 | 验证位置 | 本地提交 |
| --- | --- | --- | --- |
| 2.3、4.1、6.0 | 合流、编译与原生语言路径 | `tests/macos-acceptance`、`crates/workbench/tests/codex_localization.rs`、`scripts/test-codex-renderer.mjs` | `2f73fd8`、`6b77e13`、`061c54c`、`8c2676e` |
| 3.6、4.1 | `tx-engine/src/shared_state.rs`、`installer/src/{records,portable_publish,cli_manager,uninstall}.rs` | `path_ancestors.rs`、`suite_e_offline/{publication,uninstall,cli_native}.rs`、`suite_e_lifecycle/{recovery,uninstall}.rs` | `110f549`、`3e76e00`、`ecc082a`、`095ec46` |
| 3.6、4.1 | `process_guard.rs`、`process_guard/ticket.rs`、`deep_clean`、`deepCleanState.ts` | 进程生命周期、双应用目录、权限拒绝、向导取消、并存副本占用、`tests/frontend/deep-clean.test.jsx` | `d70e551`、`f3161ea`、`483946c` |
| 3.7、4.4、5.2 | `manager_update.rs`、`manager_update/tickets.rs`、`operation_guard.rs`、`download/transfer.rs`、`src/features/updates` | 更新票据、安装前刷审计、跨渠道、退出互斥、`tests/frontend/version-management.test.jsx` | `ebb3271`、`3668594` |
| 3.4、4.3、5.1、5.2 | `portal-main-helpers.cjs`、三端门户、`codex-sidebar-native/src`、`connections/src/vault.rs` | `scripts/test-*-portal*.cjs`、`test-portal-widget-layout.cjs`、`vault/tests.rs`、原生 Pending 测试 | `531340b`、`cd63a32` |
| 3.4、4.3、6.0 R6–R8 | `connections/src/switch`、`claude_history.rs`、`connections/session_buckets.rs`、`ClaudeSessionPicker.tsx` | `tests/fixtures/portal-official-roundtrip.json`、`connections/tests/switch/portal_legacy.rs`、`tests/frontend/connections.test.jsx` | `f3e7c69`、`59c13ce`、`d9ed14f`、`d38a6ad` |
| 3.5、4.3 | `endpoint-policy`、`http-transport`、`privacy-redact`、`verifier`、`routeValidation.ts`、导入处理、原生扩展 | 字面地址、默认端口、同源密钥重用、307、显式模型列表、外部导入隔离，见各模块单测和连接 IPC | `1e066b7`、`d38a6ad`、`531340b` |
| 4.2、4.4、5.2 | `compatibility`、`useArtifactInstall.ts`、`commands.rs`、`claude_runtime`、`store_family.rs` | `tests/fixtures/intent-v1.json`、`reconcile_tests.rs`、`tests/frontend/claude-runtime.test.jsx`、`scripts/test-compatibility.mjs` | `38c41e7`、`8c2676e`、`ba3d19f`、`c484588`、`d9ed14f` |
| 4.1、6.0 R8 | `scan.rs`、`scan/macos.rs`、`audit_store.rs`、`coordinator/recovery.rs` | 扫描不落盘、明确保存扫描记录、Mac 两份副本、跨根未决事务和清除重放 | `feae72f`、`3a7c2db`、`a10f798` |

### 实包夹具来源

Windows x64 的 Claude 桌面安装包版本为 `20.3155.1`，SHA-256 为 `cf6de227d08983f21944e3df51c447c1789e523f9f5f5ca0bf7205ad8d5ae93a`。下载后比对目录中的大小与摘要，并检查 Authenticode 状态为 Valid、签名主体为 Anthropic。只读取安装包资源内的 ZIP 和完整 nupkg，提取 `lib/net45/resources/app.asar`，未运行安装器。原厂归档 SHA-256 为 `85406a33c468e7bf06709cc4f2f058d6ac0e447b0d4d912aa2c94d9b274abd71`，绑定运行时 `2.1.358`。实包只在本机被 Git 忽略的 `target/fixtures/claude-runtime` 下供测试使用。镜像测试仍要求真实签名、全新缓存、导出和离线安装，并拒绝直连运行时上游。

### 阶段内其他修复

| 条款 | 变更与复验 |
| --- | --- |
| 3.5、4.3 | `d38a6ad` 连接预览弹窗与轻量切换页都需要显式选桶，已生成 IPC 类型。外部深链不获得本机 HTTP 的许可 |
| 3.6、4.1 | `3668594` 让工作台写入和核验入口传播退出预约的拒绝结果。`80a914f` 为多写入者同时争用 10 MB 审计轮转设置 15 秒总等待上限，其他资源的限时锁仍为 2 秒 |
| 3.7、4.4 | `0643fa0` 拦截格式不符的 GitHub API 地址和通过专属源分发默认仓库安装包的票据。`7bd1bff` 在下载目录和审计目录中核对父路径，离线归档在同一缓存锁下验包后再写收据 |
| 4.4 | `11ea041` 保留目录中运行时发行清单的完整签名数据，新增 `runtimeOnly` 区分专门的组件刷新与普通桌面目录请求。新增 `history_augmentation_preserves_the_exact_runtime_release` 复验 |
| 6.0 | `d0572d3` 检查两个 Windows 提权脚本的 UTF-16 编码无残余字节，保留原来的安全断言 |

### 门禁失败后的处理

| 项目 | 复现和处理 |
| --- | --- |
| 连接导入 | `de49753` 修复新增测试未开启兼容入口的问题。先用公网正例验证入口已开启，再验证兼容协议拒绝本机路由、不能取代现有提示、不能预览且凭据零写。原生导入仍返回拒绝提示 |
| IPC 契约 | `de49753` 为 `import_local_codex_archive` 和 `fetch_catalog_manifest` 增补 `deferRelocalize?` 和 `runtimeOnly?` 的类型及省略参数验证 |
| Junction 与路径遍历 | `4f70090` 保留两种错误边界。路径遍历沿用事务错误，链接成员和链接祖先返回安装器 UnsafePath。网络套件与离线套件的原断言均未变 |
| 快捷方式并发 | `25eddd3` 在 Windows 读写快捷方式时串行化 COM 初始化、接口存取和反初始化。保留线程已处在 MTA 时不调用 CoUninitialize 的分支。原并发用例复现异常退出，新增四线程压力用例在第 9 轮复现，修复后 25 个独立进程共 75 项通过。测试仍并行运行 |
| 测试缓存 | 对照副本和当前目录曾使用相同 Cargo 输出目录，导致工作区命令选中早于修复的卸载测试程序。后续工作区测试使用独立的 `target/architecture-windows`。使用 `CARGO_PROFILE_TEST_DEBUG=0` 关闭调试符号，保留调试断言、测试选择和签名校验 |
| 并行编辑 | 测试期间，原工作区的 Antigravity 门户与预加载脚本、适配器、共享模型助手、门户脚本测试及模型说明有额外在途修改，含 `model-icons.js`。保留这些文件在用户工作区，不将其增量计入本次提交。复验时区分原工作区和 `11ea041` 修复前对照副本 |

### 本地复验条件

Windows x64 主机使用 Rust 1.100.0、Node.js 24.18.0 和系统浏览器。并发编译限制为两个任务。使用独立目标目录和本地 Zig C 编译驱动，先后对 `aarch64-apple-darwin` 和 `x86_64-unknown-linux-gnu` 完成 `cargo check --locked --target <target> --workspace --all-targets -j 1`，覆盖工作台、Tauri 和测试目标。Linux 交叉工具使用从 101 个已核对摘要的 Debian amd64 包中提取的开发文件，隔离目录中的 pkg-config 读取实际 GTK、WebKitGTK 和 libsoup 元数据。仍需在真实系统复验桌面窗口、权限、签名、系统凭据和进程交互。未在临时用户目录启动 Claude.app。

| 依次执行的门禁 | 结果 |
| --- | --- |
| `npm ci` | 通过，安装 107 个包 |
| `npm run build` | 通过。九份内置词库及清单验证、TypeScript、Vite 完成 |
| `npm run test:privacy` | 通过。Node 三组共 406 项通过，5 项按原有平台和实包条件未运行。Vitest 20 个文件 651 项通过 |
| `npm run test:dom-edge` | 12 组真实浏览器测试通过，含三种中文区域和观察对象回收 |
| `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 4 项通过，含 76 项深度清理检查、12 次模拟预览、0 次真实卸载及运行时冷下载和离线复扫 |
| `cargo fmt --all -- --check` | 通过 |
| `cargo check --workspace --all-targets --locked` | 通过 |
| `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过 |
| `cargo test --workspace --locked --no-fail-fast` | 通过。71 组测试结果汇总 992 项通过，0 项失败，47 项沿用既有忽略条件 |
| `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 通过。分别 31、39、3 项通过，原有 1 项在线签名升级测试未运行 |

Windows 九道门禁均已通过。该轮公开镜像首试网络失败，原命令重试成功。原工作区保留并行编辑，门禁按各自执行时的文件状态记录。本地夹具与构建缓存均不随仓库发布。Windows 提权关进程、实际安装器交接、Mac 的 Cmd+Q 与 WKWebView、Linux 原生桌面和 ARM64 Windows 的硬件行为仍需实机验证。

## Phase 0 本地提交链

下列清单按第一父提交顺序列出实现和测试提交。合流时的另一父提交为 `53f57e2b7b7efa001c588412e3d49f0e9b7880ef`。

- `2f73fd8f82a3de5bf34df2fb58d44699298fd97a` chore(wip): freeze pre-refactor working tree snapshot
- `6b77e1381dd4c0416982595e5c7a3956a27e4dd4` merge: integrate macOS acceptance 53f57e2 and regenerate shared IPC bindings
- `38c41e7a9a20ea9cdb270bed4497f15b0b8d2299` fix(runtime): preserve successful preparation receipts across failed or cancelled upgrades
- `061c54cf678d36f81c01a6d54061c0fab60901bb` fix(codex): apply the accepted macOS native locale path without modifying the preload
- `110f5495a197471d5129968ae2adb04c33d57ac0` fix(paths): reject redirected ancestors and ambiguous Win32 names while accepting cloud filters
- `3e76e00df99720fcf51a337db858296d3093205b` fix(tx-engine): bound file lock waits and acquire physical resources in one stable order
- `8c2676e665aaa70e78cbbaf55d2b28d7d45ef073` fix(runtime): register guarded operations, verify universal slices and repair only the selected Claude runtime
- `ba3d19f73d9acba466cf32d75a3174ea1167d95b` fix(scan): exclude drive-root test folders from portable Codex discovery
- `17e7fa40fd2ea4c01d354879249bc1544e454d58` test(compat): pin mixed-case flavor bytes, audit actions, staging, backups and Codex markers
- `d70e551b20572cd8afe8e288ade3a48b52fc17e2` fix(process): confine closure to one scanned installation and recheck image, PID and creation time
- `3a7c2dba465edd771d274691c72dc6f39c1360f2` fix(audit): settle terminal work and reject cleared transaction replays across restarts
- `ecc082a66e96ac7ef290d614e143e48b631498b6` fix(installer): reserve portable identities across crashes and order shared locks before mutations
- `095ec46f694501ec713f71cb280ef29c8f34612a` fix(installer): bind interactive native handoffs to the selected physical root
- `cd63a325be48f50d3cad45d9fc8f2d19a11585f5` fix(credentials): avoid writes on read and bind gateway keys to the immutable route generation
- `ebb3271e4abf0f6fd04f21b64eb9e3a652f804f4` fix(updates): separate metadata and asset routes and require a verified exit reservation
- `1e066b76cea2ef879fe85123ffbb777ce0589052` fix(endpoints): bind local HTTP to explicit input and constrain origins, redirects and model lookup
- `f3e7c693984d31d584ebece59e5af6a176c2b6ef` fix(connections): keep user additions through key edits, legacy receipts and official restore
- `59c13ce24a567350af3fed1e029c028d5070591a` fix(connections): keep previews read-only and bind credential reuse and session selection
- `d9ed14fe801268d8ea854183b182696f373aeb0e` fix(workbench): derive Store profiles from verified families and validate Claude session choices
- `531340b92f59150239a2b2358253f420a52943a1` fix(portals): bound discovery streams, pin route secrets and verify live key transitions
- `c48458806aede8fb76b98088e24aa2e1ad61aaf7` fix(preferences): defer recovery without losing locale and enforce the serialized intent limit
- `483946cac98ba929871b75462c75bfdc1176e9e3` fix(uninstall): isolate physical copies, hold the shared home and verify native removal
- `feae72f10ca9e016393373924b70ffeece212c44` fix(scan): select verified application copies and move handoff and audit writes to explicit actions
- `d38a6ad9e8033a28eff0502ff65e79f62b0db05c` fix(ipc): require explicit session buckets and preserve local-only route authorization
- `f3161ea9c774355ead2ebe5e15590a45215a33bb` fix(process): preserve native Unix paths and verify process lifetime at WM_CLOSE delivery
- `a10f798ef34068468308a3800f0f53afc15e25a0` fix(audit): reserve exclusive admission and check pending state beyond the latest scan
- `36685946efbe918273252e2c9e072d3f0a821ec4` fix(workbench): propagate refused operation admission through writes and verification
- `0643fa0706bbc5cb63158224073ae7a575814d21` fix(updates): reject malformed repository metadata and upstream binaries on dedicated channels
- `7bd1bffd12ace0b0bef498f21e365227c9f45b97` fix(download): guard export ancestors and publish verified runtime receipts under the cache lock
- `d0572d3f47acf2b3f5cd384b25f57373185e71e0` test(windows): require complete UTF-16 units in elevated helper scripts
- `80a914f2354395a4b350c4e2711eb3748a7bc388` fix(audit): bound writer wait across competing full-size segment rotations
- `11ea04148ab504785f971ceb73284a8106337b3b` fix(catalog): retain signed Claude releases and isolate runtime checks from desktop history
- `4f700906a57bb910bc9b56e30403e769201e6666` fix(uninstall): preserve typed rejection for redirected ancestors and parent traversal
- `de49753d4b9d9868b5acfc6beea367669dd353d2` test(ipc): exercise compatibility link rejection and both new optional parameters
- `25eddd32478cbedd7466f3faec610f34fdeebbb7` fix(windows): guard ShellLink COM lifetimes across concurrent shortcut operations

## Phase 1 验收记录

[组合事务、门户一致性、条款核对、分支去向与本地提交链](refactor-phase1-2026-12-27.md)

## 其余阶段的验收范围

| 阶段 | 条款 | 尚需独立验收的内容 |
| --- | --- | --- |
| 2 | 3.2.1、3.3、4.2、4.4、5.2 | 版本目录、否决下界、过期锁存、有限缓存、快照与回退 |
| 3 | 3.2.2、4.2、5.2 | 语义探测、ICU 校验、受改目标安全检查、五版实包与未知构建矩阵 |
| 4 | 2.2、4.4、5.2–5.4 | 双架构、Linux 桌面、缓存与审计性能、消费者迁移与分支清退 |
