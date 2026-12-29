# CCA-App-Manager · Phase 3 审查复核

基于 `7c5d3e2`，沿用[原 Phase 3 验收记录](phase-3-acceptance-2026-12-28.md)与[架构蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)。本轮核对 AGY 报告的 4 组 P1、3 组 P2 和 4 项 P3。只处理本阶段的具体问题，没有进入 Phase 4。

## 逐项结论

| 原编号 | 复核与处理 | 实现和测试 |
|---|---|---|
| P1-1 | 已复现 Claude Tab 3 误报。报告中的 `claude_desktop_slot_for_portal` 在当前代码中不存在。真实调用包括 `status`、`list_provider_profiles` 和 `claude_session_revision`。只对观察路径的受管网关及其选中记录忽略已知标量时间戳。Codex 兼容驼峰、下划线和原生 TOML 日期时间。还原、写回和未知路由字段仍严格校验。 | `connections/src/profiles/{mod,claude,codex}.rs`、`switch.rs`、`tests/switch.rs` 的 `agy_review_status_*` 和 `agy_review_codex_*` |
| P1-2 | 普通语法检查会放行 ESM 内的自由 CommonJS 标识符。新增 Oxc 作用域检查，区分局部绑定、对象属性、原有引用和新增引用。三端门户必须使用 CommonJS 的主进程入口遇到 ESM 时显式拒写，保留原生 ESM 预加载、嵌套 package 范围与 .cjs 例外。 | `i18n-pack/src/js_patch/module_guard.rs`、`shared/portal_compat.rs`、三端门户规划器、`agy_review_esm_*` |
| P1-3 | 已复现内联脚本漏验、未知挂载遗留旧 SRI 和主包锁定副包的 CSP 漏检。按实际变化的脚本体和原制式复验，排除外链和数据块。已定位本地 SRI 精确重算，无法定位且命中旧摘要的标签拒写。主副包共享摘要检查，文件定位仍限制在各自的包内。 | `coordinator/archive_guard{,/integrity}.rs`、`compatibility/probe.rs`、`composition.rs`、`installations.rs`。内联、未知协议、跨包与原文件不变用例 |
| P1-4 | 已复现同一 chunk 先发生通用改写后丢失审阅组和短消息的问题。按暂存字节重新定位并在同一视图应用，参与全包唯一性计数。两处候选保留前序改写，记录歧义，避免重复计数。 | `claude/src/reviewed/mod.rs`、`claude/tests/semantic.rs` 中的 `agy_review_display_group_*` 和 `agy_review_merged_chunks_*` |
| P2-1 | 已复现 Antigravity 不识别压缩别名。共享入口按导入来源和符号绑定识别 Electron 具名别名、命名空间和 CommonJS 解构，拒绝错误模块。 | `shared/portal_compat.rs`、`calls_module_export`、`antigravity/tests/phase3_semantics.rs` |
| P2-2 | 已复现插件失败污染汉化徽章。主卡片等级只反映汉化。插件失败和跳过项仍在插件状态或提示中展示。未核验的旧侧栏显示待核验，保留 R5 原版备份及授权条件。 | `compatibility/reconcile.rs`、`ProbeStatus.tsx`、`agy_review_plugin_failure_*`、旧标记恢复回归 |
| P2-3 | 存在重复调用。首次成功后 `i18n_gate.status` 已离开 Missing，原第二次调用会立即返回，未证实重复全包 AST 解析。现将预探测、写入、组件重放和矩阵收敛到一次安装规划，继续从活动副本定位 Webview。确认向导的同步重活占用异步执行线程，已移入 `spawn_blocking`。 | `codex/src/asar_patch.rs`、`compatibility/probe.rs`、`coordinator/{codex,composition}.rs`、`phase3_matrix.rs`、`src-tauri/src/commands.rs`、IPC 契约 |
| P3-1 | 短形参场景读取 `arguments[2]`，避免提前引用函数体后方的局部 options。原有形参绑定与重启全参数透传保留。 | Antigravity `portal_patch.rs`、`agy_review_short_parameter_*` |
| P3-2 | 识别“管理使用量”“管理使用情況”等标题，保留原操作按钮、正文与代码保护。 | Codex `usage_menu.js`、`scripts/test-codex-usage.mjs`、`split_renderer/golden.rs` |
| P3-3 | Windows 和 macOS 对桌面元数据文件名忽略 ASCII 大小写。仅排除未声明的普通文件，声明条目与链接继续核验。 | `asar-core/src/parser.rs` 的新旧两组元数据测试 |
| P3-4 | 原缓存的 stamp 能防串台，单槽仍会驱逐同一客户端的其他副本。改为客户端和物理根分开保存，每个根仅保留当前代，最多 12 份，淘汰最久未访问的副本。 | `RunState::probes`、`agy_review_cache_*` 和原摘要、新鲜度与本机模块回归 |

## 分支与兼容性

对照基线逐项核对 26 个生产文件，语法树解析无错误。原 6,943 个分支条件中 6,853 个在原函数匹配，37 个在其他位置匹配。其余 53 个条件涉及受管记录检查、门户入口、读取暂存内容、模块制式、双包完整性、探测分级和缓存生命周期。按上表的业务条件、失败路径和回归用例复核。

- 原 `Inputs::project` 的单归档检查迁入 `Inputs::verify`。原 `checked_overlay` 的受改路径、空计划、同字节、字节码、制式、源摘要和 HTML 重算分别由 `project`、`Projection::bind`、`checked_pair` 和 `AsarOverlay::apply` 承接。只有测试使用的单包入口也委托给同一实现。未移除精确还原和插件单独撤销。
- 展示等级与写入授权分开，保留过期和否决规则、旧标记及备份原件校验。只读观察忽略的时间戳不会被写回或用于放宽还原。选择锁在阻塞线程内获取并释放，IPC 请求仍只接收 client 和 asarPath。
- 语义分析复用 Oxc 0.160.0。锁文件增加 `oxc_semantic`、`oxc_ast_visit`、`either`、`itertools` 和 `self_cell`，原 598 项的名称、版本、来源和校验值保持不变。管理器版本、安装配置、工作流与发布渠道未改动。

## 本地提交

| 提交 | 内容 |
|---|---|
| `0a93535` | 只读时间戳判定及未声明元数据大小写 |
| `e659e08` | 模块绑定、三端门户、合包翻译、菜单及定向回归 |
| `c890349` | 双包投影、HTML 内联脚本和策略校验、唯一 Codex 规划路径 |
| `6eafb7e` | 副本缓存、分级、异步向导及工作台回归 |

## 验收

针对报告先运行失败用例，再修正实现。新加入 17 个 Rust 回归和 1 个 Node 菜单回归。首次工作区检查检出 Tauri 异步命令缺少 Manager 导入，补齐后从格式检查继续并通过余下门禁。第八道按测试名及重数与 `7c5d3e2` 的结果比对，原 1,300 项通过用例和 47 个忽略项均保留。

| 顺序 | 命令 | 结果 |
|---|---|---|
| 1 | `npm run build` | 通过 |
| 2 | `npm run test:privacy` | 词库 8、平台预检 15、Node 483、前端 30 套件 828 项通过。沿用 4 个环境跳过项 |
| 3 | `npm run test:dom-edge` | 真实浏览器 12 组通过 |
| 4 | `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 4 项通过，含镜像冷安装和离线复扫 |
| 5 | `cargo fmt --all -- --check` | 通过 |
| 6 | `cargo check --workspace --all-targets --locked` | 通过 |
| 7 | `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过 |
| 8 | `cargo test --workspace --locked --no-fail-fast` | 1,317 通过，0 失败，47 个原有忽略 |
| 9 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 默认配置 79 通过，另以 CCA_FLAVOR_CONFIG 启用门户后 84 通过。两次各保留 1 个原有联网忽略项 |

- Apple Silicon 和 Linux x86-64 的全工作区、全目标交叉检查通过。Windows 中的 macOS 专属自动化与链接创建条件仍按原有环境边界记录。
- Codex 26.1212.32238 的三个中文区域均通过影子对照。对照器仅还原此次明确增加的用量标题分支，保留逐条哈希和归档头断言。实际新分支由独立 DOM 测试验证。
- Claude 19.9903.1 的主包 14、副包 39、门户 8 个受改项通过既有影子校验，覆盖脚本、整包、头、合成 PE、Info.plist 和 Framework。

## Windows 隔离实包回放

三端沿用[原始样本索引](phase-3-windows-fixtures.json)，按包内应用版本核对每端五版，每版分别执行 zh-CN、zh-TW、zh-HK。通过生产验签、组合改写、完整性复验及原版还原的结果见[本轮 45 条事务记录](phase-3-agy-windows-fixtures.json)。记录中的 stock 与 host 分别是还原后逐一与原件比对过的主包及主程序 SHA-256。Claude 另逐字节核对副包，Codex 另核对 Webview。组合头摘要记录该次真实输入，包含临时目录配置的门户不使用跨目录恒等断言。

- Antigravity 15 轮均通过，始终保持纯归档写入。隔离副本路径影响门户配置和归档头。
- Codex 15 轮均通过。新增用量菜单文字会改变预加载脚本及组合头。保留原有版本的语言层校验和 ICU 单条回退策略。
- Claude 15 轮均通过。对照原始索引，原有五版在三个区域的组合归档头均保持一致。新增合包与多候选场景另由构造夹具覆盖。原有三个缺主词库的版本继续显示部分汉化。

未启动原厂客户端，未触碰用户的登录态或真实凭据。macOS 原生签名、界面交互与重启仍按[实机交接](macos-handoff-2026-12-18.md#phase-3-审查后追加验证)执行。原有可选实包烟测和 Phase 4 消费者不在本次退役范围。所有提交仅在本地，未发布或写入兼容源。
