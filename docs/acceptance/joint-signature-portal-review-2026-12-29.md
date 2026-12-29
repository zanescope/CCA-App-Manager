# CCA-App-Manager 验签与并行审查联合复核

起点为本地 `46fd782`。本次 P0–P3 是并行审查的优先级。[Phase 0–4 验收](phase-4-joint-acceptance-2026-12-29.md)、[调用链复核](phase-0-4-recovery-review-2026-12-29.md)和[重构蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)给出此前的范围。以下集中列出本次增量、测试及保留条件。测试路径省略相应 crate 的 `src/` 或 `tests/` 前缀。

## 首次验签与异常分类

- `11bdb71`、`1359c8a`、`6594d9b`。详见[事件时间、实测数据、再现命令和判断边界](signature-verification-2026-12-29.md)。三个客户端共用同一个进程内队列，同时最多两个平台探针。排队计入预算，仅默认策略下的首次超时或停滞允许整次重试。调用方指定的上限不翻倍。无有效结论时阻止新写入和接纳本机基线，既有可信备份的精确还原仍要核对完整性。
- 初次异常的 PowerShell 进程缺少正常结束事件。旧版 12 路复现实验中，Claude 四次、Antigravity 一次实际超时，Codex 同批四次通过。修复后同组两轮均为 12/12。不能从历史记录还原首轮的退出码，也不能把相同风险写成三个真实程序都测到了超时。
- 主要落点为 `electron-state/platform_signature/{probe,authenticode,store,macos}.rs`、`baseline.rs`、`workbench/coordinator`、`store_family.rs`、`installer_trust.rs` 和 `compatibility/reconcile.rs`。测试包括 `platform_signature/tests.rs`、`signature_tests.rs`、`suite_a_claude_antigravity.rs`、`reconcile_tests.rs`、`test-error-copy.mjs` 和 `phase3_matrix.rs`。商店注册、独立安装器、macOS 的 Gatekeeper 资源不足都要和已完成的拒绝区别处理。超时有独立错误，未完成状态不写入 v1 清单。

## 审查条目与证据

| 项目 | 提交 | 落点、保留行为与回归测试 |
|---|---|---|
| P0-1 | `83965ba` | `fs-guard` 统一重定向识别与句柄身份。ASAR、缓存、配置、下载、历史与扫描复用。真实目录联接点和文件替换均拒绝。过滤器标签模拟配合 `unpacked_tree_digest` 验证真实内容变更。 |
| P0-2 | `f78c6f2` | `coordinator/antigravity_portal.rs`、`connections/gateway.rs`、`commands.rs`。单独删除与完整还原在归档提交前核对目标配置、指针和同代密钥。热切后只重建有凭据证明的受管网关，保留个人插件及模型。见 `antigravity_restore_projection.rs`、`gateway_recovery.rs`。 |
| P1-1 | `7fe274c` | `switch/provider_library.rs`、`profiles/claude.rs`、`coordinator/connections.rs`。四类连接删空前要求官方，允许删除非最后的活动行并保留脱离标识。只清受管 UUID、元数据、槽位、休眠与待应用凭据。见 `switch/handoff.rs`、`connections_ipc.rs`、`portal_account_cases.rs`。 |
| P1-2 | `0ca64ef` | `codex-sidebar-native/portal.rs` 和 `coordinator/connections/tests.rs`。用户选择的商店版与便携版共存时，原生端核对自身未打包 Claude 宿主后再绑定配置目录。管理器仍需明确目标。 |
| P1-3 | `7fe274c` | `provider_library/portal_key.rs`、`switch/gateway_recovery.rs`。外部网关按作用域和原始构建标识的摘要命名，在凭据库内去重，最多五份，可只读查询。旧的密钥派生匿名项缺乏索引，无法可靠枚举，保留原状。 |
| P1-4 | `42be6c3` | `authenticode.rs` 要求实际产品标记，旁置清单不足以建立身份。`asar-core` 解析 XML 时只取同命名空间下唯一的直接 Identity 子节点。见 `platform_signature/tests.rs` 和 `baseline.rs`。 |
| P1-5 | `80fef23` | `installer/records.rs` 和 `uninstall.rs` 核对归档日志、Store 来源和已结算发布记录。L2 保留旧事务恢复、未结算及无归属材料。见 `suite_e_offline/uninstall.rs`。 |
| P1-6 | `42be6c3` | `bundle_signing/policy.rs` 对受限权限、未知权限、配置描述文件和悬空链接拒绝重签，保留可签的 Electron 权限。 |
| P1-7 | `5dd00a8` | `analysis_cache`、`i18n-pack/js_patch`、`claude/syntax.rs`。读取和后台分析不落盘，显式操作的缓存授权传至工作线程。见缓存测试与 `cold_scan_and_language_probe_leave_analysis_cache_absent`。 |
| P1-8 | `2aba294` | `process_guard/linux.rs`、`commands.rs`、`generated.ts` 和清理控制器。人工确认绑定清单、操作、PID 和启动身份，只复用同一次检查中仍不可读的候选。保留已知占用阻断。见 `ipc_contract.rs`、`process-review-ipc`、`deep-clean` 与 `client-controls`。 |
| P1-9、10 | `3e79ca9` | `ClientPortalPage`、`routeValidation.ts`、`endpoint-policy`。Windows ARM64 显示入口。回环草稿编辑保留占位密钥，提交仍核对协议、主机及有效端口。见前端门户和连接测试。 |
| P1-11 | `15f9dfc` | 验收脚本、历史记录与 macOS 夹具使用中性命名。`check-uninstall-history.mjs` 按实际目录和最高代 SQLite 检查。退役页面链接改至当前入口。 |
| P2-1、2 | `864e811` | `http-transport`、`downloader/network_tests.rs` 和 `portable_publish.rs`。核对请求标识、回环边界及公网时间来源。原位升级只认可自有启动器组合。见 `suite_e_offline/publication.rs`。 |
| P2-3、4 | `fd3dfa4` | 三端主进程、`portal-main-helpers.cjs` 和 `portal-widget.js` 保留隐私模式下的改密交互。进程内门户支持 CNY、USD 与负余额，负号前置。保留额度一致性、币种和数值检查。见三端门户、`test-portal-transition` 和 `test-portal-widget-layout`。管理器独立的货币格式沿用 `portal-currency.test.jsx`。 |
| P2-5 | `864e811` | `verifier/lib.rs`、`portal.rs` 和 `portal/tests.rs`。模型列表中的空 ID 不影响有效行。无有效行仍失败。 |
| P2-6、7 | `320e6f3` | `switch/codex_live`、`history.rs` 和 `coordinator/connections`。提交期阻止退出，批量变更用 `history-sync.json` 与单项计划恢复，保留 SQLite、JSONL 与通知顺序。见 `tests/switch/codex_live.rs` 和工作台连接测试。 |
| P2-8、10 | `864e811` | `deep_clean/roots.rs` 精确匹配包目录，`privacy_mode.rs` 只读打开既有文件。测试覆盖相似包与只读状态。 |
| P2-9、12 | `ffbd297` | macOS 连接入口与三处隐私显示。见前端连接、清理和门户测试。 |
| P2-11 | `30fe211` | `commands.rs`、`manager_update.rs` 和 `tickets.rs`。主窗口仅打开当前渠道允许的地址。见 `ipc_contract.rs`、`version-management.test.jsx`。 |
| P2-13 | `b65ffcd` | `config_health.rs`、`audit_actions.json`、`diagnostics.rs`。内部目录与已知操作不误报，保留未知项检查。 |
| P2-14 | `65e9147` | 构建脚本按配置文件解析相对资源。Windows 双目标检查已写入 CI，未触发远端工作流。见 `build_flavor.rs`、`test-privacy.mjs`。 |
| P3 客户端和显示 | `a6d1f45`、`530cfc8`、`872cf67` | 委派模板首选缺失时回退有效 v2，进度和审计按显示映射，退出策略与诊断不改写原始动作。双布局复用应用版本、目录和弹窗焦点。重复移除按实际汉化状态记录。已存密钥与输入预览共用字段检查。见 `workbench.test.jsx`、`test-codex-account-portal.cjs`、`diagnostics.rs`、`reconcile_tests.rs`、`suite_f_portal_and_claude_portable.rs`、`switch.rs`。 |
| P3 归档与登记 | `2dea8b6`、`5722549`、`0a2d553` | `electron-state/{tx,scratch}.rs` 回收规划与重包目录。CLI 安装回收输入，登记读取先检查路径。见引擎测试、`cli_native.rs`。版本比较文件原样移入 `binary-inspect`。镜像示例变量由 `test-mirror-kit.mjs` 检查。 |
| P3 Claude | `665ae58` | `reviewed/mod.rs` 分组判断哨兵，`syntax.rs`、`subscription.rs` 与 `js_patch/module_guard.rs` 解析真实 Electron 绑定，覆盖两种顺序、命名空间、别名、同名属性与局部遮蔽。 |
| P3 设计同步 | `8211daa` | 同步 README、架构、事务和交付边界、六份设计、未发布说明及本地引用。 |

## 补充的恢复验证

`5e33bd0` 和 `9787353` 修复了升级后恢复原生卸载时对 L2 范围的误判。旧预览会忽略空的 `tx`。新交接只在嵌套的原始预览记录归档清单类型，旧读端可以解析。向导已退出时原样沿用旧平铺日志。旧计划按旧路径重新枚举，禁止把新版增加的归档和来源文件纳入旧确认。若尺寸变化，仍须重新预览。覆盖空目录、非空目录、选中与未选中、清单变化，以及恢复不得再次启动向导。见 `native_handoff_rechecks_the_original_l2_layout_without_expanding_it` 和原有 `legacy_native_uninstall_revalidates_the_product_before_finishing_without_a_second_launch`。

在 `b9a80c6` 中，档案删除依照实际提交点回收草稿。游标改变时核对 `current.json`，游标不变时核对已发布的档案库摘要。只有加密的事务条目持有原草稿的比对信息。恢复时按同一配置目录和草稿身份核对，原生编辑锁采用非阻塞方式，持锁后再次比对。锁冲突保留重试材料，已有新草稿、旧稿已撤销或旧格式缺乏身份证据时不清理其他凭据。未把删除恢复当作已提交的线路切换，也不授权发布网关镜像。见 `switch/handoff.rs`、`coordinator/connections/tests.rs` 和 `support/portal_account_cases.rs`。

## 归档与脚本差异

在隔离的 `8211daa` 源码副本用新规划器读取同一批样本，把七份发生变化的门户脚本固定到 `11bdb71`。先逐份确认脚本字节确实存在于首轮回放程序，再用内存投影核对[基准](signed-baselines-2026-12-29-fixtures.json)。45 组的主包改写项数全部一致。Codex 和 Claude 的主包组合头共 30 项逐字节一致。Antigravity 的注入配置包含所选副本的绝对路径，跨临时目录的 15 个组合头均不同，不能据此宣称跨目录字节一致。实际写入测试在同一目录内比较每个变更条目的内容、主副包头与最终文件。绝对路径不写进验收报告。

## 分支与断言核销

以 `46fd782` 为起点，树形解析对比覆盖 138 个有变化的生产文件。17,443 个旧分支中 16,985 个可在原位置匹配，180 个移动，278 个因条件、调用或错误处理改变而需核对。解析错误为零。此计数是查漏线索，不表示动态分支覆盖率。按旧路径定位的 16 个函数差异与组件条件分别有如下去向。

| 旧实现 | 现有调用及分支 |
|---|---|
| 旧版只看元数据的链接判断 | `fs-guard` 在 Unix 核对符号链接，Windows 读取实际标签，目录枚举用路径与元数据，打开后用文件身份核对。保留不存在、不可读、超长、非普通文件、身份改变和清理忙碌时的分支。 |
| `store.rs` 字符串查找 Identity、手工实体解码 | `asar-core::appx_identity_attribute` 解析完整 XML，检查根节点、命名空间、唯一直接子项及所需属性，解析失败拒绝。主程序还要验证产品元数据。 |
| `client_version.rs` 的数字解析、后缀校验、分段解析、排序键及比较共五处 | 文件原样移入 `binary-inspect/src`，Git 识别为 100% 移动。保留前导、后缀、无效输入和数值排序分支，两个调用方复用同一模块。 |
| 组合补丁的两层转发 | 旧两层无条件分支。外层保留 `None`、`MacosBundleSyncMode::Disabled`、平台签名器、原有提交前回调与错误返回，直接调用 `execute_versioned_asar_patch_with_precommit`。带额外文件、预像、平台签名和真实提交检查的调用仍显式传参。 |
| `GatewayCredential::clear_flavor` 与旧的无作用域凭据写删 | `GatewayStore::clear_flavor` 按构建标识处理双槽，删除后检查。写入由 `store_in` 保留 trim、空值与控制字符检查，随 URL、协议及代次绑定并回读后再发布。非 Windows 明确拒绝，旧固定槽只保留有依据的读取。 |
| 两个呈现 Antigravity 门户的旧包装和 Extras | 保留桌面 IPC 命令。构建配置投影传入 `apply_antigravity_portal_config`，包含标题、图标、主题、网址、动作、余额、模型、验证协议、路由和自定义端点策略。配置和非 Windows 拒绝测试已迁移，清除旧固定值。 |
| 单一人民币格式化函数 | 统一到 `formatCcaPluginAmount`，覆盖数字、CNY、USD、负数与零值，保留非法币种、非有限数、计量差额、超界和遮蔽检查。 |
| 两套页面的恢复条件、菜单和托盘计数器 | 两种生产布局原来均关闭子页面的恢复分支。`App.tsx` 持有进程、未核验版本和缺词库提示，保留生命周期优先级。`ClientDialogs` 保留词库更新和运行组件。Claude 原生模板、进程标识、启动选项和页脚状态仍在。测试核对实际菜单项、托盘顺序与对象身份。 |

`ab71722`、`984c205`、`2dea8b6` 先完成调用与测试迁移。清退前九项及严格类型检查通过，Rust 工作区 1,479 项通过，三个 IPC 目标合计 83 项通过。随后 `7f9bab2` 删除旧入口，`26be311` 只移除测试渲染器的无效参数。对比旧断言逐行复核了七个文件的 11 行变化。凭据、门户安装、菜单和托盘改验现役接口与真实内容。网关删除与 IPC 先断言最后一个档案仍在三方时拒绝，再检查官方回切、清空与原配置不变。完整还原继续比对原件，新增单独移除比对汉化件。透支金额明确要求 `-¥1.50`。未新增跳过、忽略或未实现代码。

清退后用 `26be311` 的生产代码重新执行完整回放。[45 组结果](joint-signature-portal-review-2026-12-29-fixtures.json)中的应用、版本、语言、改写项数、宿主和原件摘要均逐项对上原基准。七份门户资源的预期修订涉及三端 `main.cjs`、Codex 的 `delegation.cjs`、`preload.js` 与共享的两份助手脚本。使用新资源时三个客户端的组合头都已改变。每份原件首次通过官方验签，45 个已写入备份的来源均为官方，清单均为 v1，验证了对应安装根、标识与签名状态。所有实写条目与各自计划一致，完整还原后宿主与归档哈希一致。Antigravity 只写归档。额外 12 路压力复测最长等待与验证合计 26.629 秒。

## 门禁命令

每轮依次执行下列命令。Windows 默认构建和本机定制配置分别执行，WSL Ubuntu 使用独立工作目录，定制构建使用仓库内的受限配置夹具。Windows 前端测试设置已核对的本地 Codex 渲染归档，浏览器测试使用实际 Edge 或 Chromium。

```sh
npm run build
npx tsc --noEmit --noUnusedLocals --noUnusedParameters
npm run test:privacy
npm run test:dom-edge
node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings
cargo test --workspace --locked --no-fail-fast
cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract
```

### 结果

| 平台及构建 | 完成 | Rust 工作区通过 / 原有忽略 | build_flavor、connections_ipc、ipc_contract 通过 | IPC 原有忽略 |
|---|---:|---:|---:|---:|
| Windows x64 默认 | 10/10 | 1,479 / 47 | 33 + 47 + 3 | 1 |
| Windows x64 本机定制 | 10/10 | 1,484 / 48 | 33 + 52 + 3 | 1 |
| WSL Linux x64 默认 | 10/10 | 1,385 / 32 | 33 + 45 + 3 | 0 |
| WSL Linux x64 定制夹具 | 10/10 | 1,390 / 32 | 33 + 50 + 3 | 0 |

各轮前端 31 套 922 项通过。隐私门禁内的 Node 测试在 Windows 上为 8 + 18 + 493 项，在 Linux 上为 8 + 19 + 492 项，各有 4 项原有条件跳过。浏览器 DOM 12 组与四脚本 4 项均通过。没有把忽略、过滤或条件跳过记作成功。专项重跑与工作区有重叠，表格分列统计。构建仍提示部分前端分块体积较大。定制构建保留宿主未提供直接菜单、托盘或状态栏注册的提示。

- 另用 Windows WebView2 在默认和本机定制构建各测数值回环地址和 localhost，覆盖请求前预算确认及报告。受限配置另测独立门户窗口。共五次专项调用，全部通过。
- 默认和本机定制配置分别按 `--workspace --all-targets --locked` 检查 `aarch64-pc-windows-msvc`、`aarch64-apple-darwin`、`x86_64-apple-darwin` 和 `aarch64-unknown-linux-gnu`，八项通过。两个 macOS 目标均含 `cca-app-manager/macos-webview-test`。Windows ARM64 使用 MSVC 交叉工具，Linux ARM64 含图形依赖的目标 sysroot。未把检查结果记为真机运行。
- 与起点核对 Cargo 锁文件 603 个包的名称、版本、来源和校验值，增加的依赖关系只引用已存在的工作区模块。项目版本保持 `1.0.0`。检查发布工作流手动触发及权限未变，未签发兼容快照、上传或发布。跟踪文件中下游标识和旧的纯元数据链接判断均为零。Markdown 逐一检查本地路径、标题、源码行范围与 JSON 字段。未发现失效引用。

## 保留的验收边界

[macOS 实机交接](macos-handoff-2026-12-18.md)覆盖 Gatekeeper、受限重签、双 Applications、弹窗、主窗口权限与用户配置。ARM64 Windows 仍需原生宿主加载，Linux 桌面仍需真实钥匙串与进程占用。Windows 文件系统测试用真实联接点、替换和文件内容，WOF 与云文件标签使用模拟输入。本机压缩未呈现可直接验证的相应标签。三端实包回放使用隔离副本，未启动第三方应用。
