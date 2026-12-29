# CCA-App-Manager · Phase 3 验收

范围为 [2026-12-25 架构蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md) 的 1.2、1.3、3.2.2 和第六章 Phase 3。基线 `d359ba1`。保留 Phase 0 合流、Phase 1 的组合事务、Phase 2 的否决规则和 Phase 2.1 的应用版本口径。本次没有进入 Phase 4，没有改动管理器版本、创建标签、发布或签发兼容快照。

## 设计与实现对照

| 蓝图条款 | 实现与边界 | 回归入口 |
|---|---|---|
| 1.2 R1–R4、R6–R8 | 不变更原始 flavor 哈希、动作名、便携恢复及 v1 备份协议。探测不写 Intent、凭据、词库、事务或客户端。自定义快照仍受原大小限制。写入阶段保留活动副本、进程、签名、原版备份、锁和 WAL 检查。 | 原磁盘夹具、`connections/tests/switch.rs`、`compatibility/reconcile_tests.rs`、`composition_matrix.rs`、IPC 与隐私门禁 |
| 1.2 R5、3.2.2 Codex | `account_portal.rs`、`preload.rs` 和工作台 `codex_account_sidebar.rs` 同步识别 JS、MJS、CJS。保留 v1–v3 标记读端，旧标记必须验证原版归档、PE、Webview 与可用备份。动态探测只适用于允许走结构识别的分支。 | `legacy_codex_recovery_requires_explicit_intent_and_verified_stock_before_deployment`、`test-codex-account-portal.cjs` |
| 1.3、4、5.2、6 变异 ④⑤ | `connections/src/profiles/{codex,claude}.rs` 在识别时接受标量时间戳。企业 MDM、写入和还原的字段边界保持原样。`history.rs` 和 `history/database.rs` 按数值选择根与 sqlite 子目录中的最高代，保持同代双布局和旧收据回滚。切线、单条同步、审计和深清保护提示共享选择规则。 | `readonly_codex_route_*`、`readonly_claude_route_*`、`connections/tests/history.rs` 与 `switch/codex_live.rs` |
| 3.2.2、6 变异 ①②③ | `claude/src/{language,subscription,token_count}.rs`、`reviewed/mod.rs`、`portal_patch/model_hooks` 及 `portal/models.cjs` 用语法和上下文定位，保留 zh-HK 官方键、双包分工和 launcher 的上游注入。Antigravity 的 `preload_resolver.rs`、`standalone_preload.rs`、`native_menu.rs`、`portal_patch.rs`、`runtime.rs` 分离主辅窗口、逐文件检查、保留参数、正文和代码。 | `claude/tests/semantic.rs`、`antigravity/tests/phase3_semantics.rs`、三端门户脚本、Antigravity DOM 回归 |
| 3.2.2、6 变异 ①⑥ | `codex/src/split_renderer/{factories,inventory}.rs` 定位 Provider、加载器、语言模块和英文原句。`renderer_locale.js` 与 `i18n-pack/src/message.rs` 比较消息树、分支作用域、富文本、自闭合标签、引号及变量，单条不符时保留英文。 | `split_renderer/{fixtures,golden,matrix}.rs`、`test-codex-renderer.mjs`、`test-codex-usage.mjs`、词库单测 |
| 3.2、6 变异 ⑦⑧ | `compatibility/{policy,probe,reconcile,config_plugin}.rs` 与 `src-tauri/src/commands.rs` 在阻塞线程检查真实计划。L0 要求新鲜、精确、主副匹配的已审核规则。未知或过期且无否决的构建按结构评为 L1 或 L2，自动恢复仍独立核验授权、到期确认与签名。 | `compatibility/reconcile_tests.rs`、`compatibility_feed` 历史禁令、签名与过期回归 |
| 3.2.2、6 变异 ⑨⑩ | `coordinator/archive_guard.rs`、`archive_guard/integrity.rs`、`i18n-pack/src/js_patch.rs` 校验宿主与 Framework 的 Fuse、实际受改脚本字节码、模块制式和静态 SRI。插件本机模块发布前复核 ABI。声明的 unpacked 条目和签名证明保持强制，`asar-core/src/parser.rs` 只剔除未声明的普通桌面元数据。 | `archive_guard::tests`、`same_version_fuse_change_*`、`only_undeclared_desktop_metadata_*`、`binary-inspect`、`electron-state` |
| 3.2、4、6 双布局 | `ProbeStatus.tsx`、两个主卡片、兼容性面板和生成的 IPC 契约。按物理副本和版本显示，跳过明细使用预定义名称，不回传归档路径。支持保留插件关闭汉化和完整还原。 | `client-controls.test.jsx`、`client-compatibility.test.jsx`、`ipc_contract.rs` |
| 5.4、6.0 | 保留旧余额查询、归档导入、IPC、安装页、冲突恢复、手工兼容入口和旧标记消费者。既有偏移数据继续供基准测试读取。 | `release_localization.rs`、`test-regional-packs.mjs`、原桌面 IPC 和卸载套件 |

## 与旧实现逐分支对照

对 `d359ba1` 与交付代码按 Rust、JS、TS 语法树核对分支条件、错误返回、传播路径、平台条件和函数消费者。语法树工具检查 64 份变化的生产文件，解析错误为 0。基线的 11,971 个判定中，11,673 个在原函数匹配，88 个在其他位置匹配。其余 210 个判定和 11 个原方法按下表分组复核。计数衡量的是条件文本的对应关系，语义等价另由基准样本和回归测试确认。只记录适配改写，5.4 专项退役仍留在 Phase 4。

| 原位置及判定 | 新位置及处理 |
|---|---|
| Claude `patch_claude_language_whitelist` 的固定前缀、尾项顺序、截断、命中计数、已存在目标语言 | `language.rs` 解析数组、验证语言标签与所在上下文，按缺失项增量处理。保留无候选、已有、歧义及不能解析分支，排除示例、注释、正则与 HTML 属性提示。 |
| Claude `reviewed::{verify,verify_pair,apply,apply_gated_messages}` 的主副包 SHA、偏移、原文、已占用替换项、有效字典与 JSON 编码 | `reviewed/mod.rs`、`groups.json`、`messages.json` 与主副包规划器按组计算字段、数量和原文，验证短消息 ID、译文签名与修改后语法。组不全时不提交局部命中。旧 SHA/偏移仅用于基准对照，保留失败传播和非目标内容。 |
| Claude `token_count::{calls,patch}` 逐个 chunk 及旧压缩名、共享格式校验、调用参数、已注入和计数 | `token_count.rs` 根据 preset 的精确属性和导入绑定确定可改调用。不匹配的币值、百分比和其他数量继续走原格式。旧版各文件以改写字节复验。 |
| Claude `subscription::align`、`model_hooks`、`schemaBase` 及主窗 preload 的读取、注入、复验、重放和剥离 | `subscription.rs`、`portal_patch/model_hooks/semantic.rs`、`portal/models.cjs` 和 `portal_patch.rs` 对照宿主特征、声明与哨兵，拒绝歧义。保留 CLI 与 Desktop 分开配置、签名内容保护和 launcher 位于编译缓存之前的执行顺序。 |
| Codex `account_portal.rs` 原 PRELOAD 的嵌入、边界检查、安装、保留、重放、移除，工作台对脚本与 JSON 的比较 | `preload.rs` 统一确定物理条目和加载器，所有读写路径对应同一条目。保留源包、PE、旧标记与 Webview 绑定，`codex_account_sidebar.rs` 同步扩展脚本类型。 |
| Codex `reviewed_menu` 的单版 SHA、文件与具体 chunk、Usage 与 Renderer 的独立条件、状态和统计 | `native_menu::{split_baseline,semantic_menu}`、`split_renderer::adapt_split_renderer` 识别原生目录与分离布局，分别核对脚本属性、注入范围与实包词条。保留原生单包与 macOS 不改包分支。 |
| Codex `provider`、`discover` 的工具函数、配置来源、选项取值、语言初始化、重复命中、加载器与 chunk 过滤 | `split_renderer/{factories,inventory}.rs` 提取工厂数据流，保持依赖、开关、加载与唯一性约束，校验重混淆后的真实调用关系，不依赖版本和 minifier 的固定编号。 |
| Codex Renderer 原 Provider 检查、`O/get` 包装、各类 token 计数模块、语言 chunk 和可写 catalog 条件 | `split_renderer` 生成唯一参数集合，`renderer_locale.js` 限定宿主、入口、依赖、开关、目标 chunk 和可写属性。原封保留不识别的模块、不可扩展对象及无关设置。单条翻译不兼容时回退当前英文。 |
| Antigravity 归档固定 SHA、原生菜单文件过滤、无变化分支、启动与环境对象、主辅窗口、固定 preload 的读写和移除 | `asar_patch.rs`、`native_menu.rs`、`standalone_preload.rs`、`preload_resolver.rs` 和 `portal_patch.rs` 逐文件验证显示字段及语法，保留路径、大小、链接、参数、调用位置和环境约束。二次识别只剥离经验证的自身注入，外来同级主窗口仍拒绝。 |
| ICU 原格式参数、占位符、标签栈、转义、复数完整性、Claude 两个 compact 例外 | `message.rs` 按作用域比较类型、偏移、选择臂、标签嵌套与次数，保留既有格式例外和非 ICU 占位符。 |
| 连接记录旧字段总数、`NAMES` 两布局、`backup_path`、单会话唯一性、未完成计划与备份哈希 | 仅放行只读时间戳。受控名称动态选择，不允许任意路径。v5 仍使用原备份文件名。保留受保护行、空值、竞争检查、SQLite 单行比较写入、JSONL 和旧事务回滚。 |
| 树摘要直接相等、旧 `probe_stamp` 字段与命中、通用写入口、原生插件先行部署 | 先核 Header 和签名，再做规范化摘要或 v1 原摘要精确比对。探测仍核对主副包、Webview、宿主、配置、词库与来源，加入签名、ABI、备份和缺省词库指纹。实际重包、保留单层和原生部署均独立检查。精确还原保留可达。 |
| 前端旧识别标签和应用时校验提示 | 有探测报告时显示等级和跳过项。旧报告沿用原提示。物理根或版本不符时丢弃过期结果。 |

## 真实样本与回放方法

- [Windows 样本索引](phase-3-windows-fixtures.json) 只保存发布标签、包内应用版本和摘要。以原始包 SHA-256 去重，再独立确认每端五个应用版本。Codex 的发布标签与包内版本存在差异，例如标签 26.1218.51550 对应应用 26.1215.22330。不能将这些标签当作 Store 包版本或管理器版本。
- [Antigravity 四平台清单](../../crates/adapters/antigravity/tests/fixtures/desktop-archives.json) 逐项登记 Windows x64、macOS x64、macOS arm64 和 Linux x64 的包和归档摘要。共 20 份包、8 份不同 ASAR。前三个平台覆盖 2.43.1、2.43.0、2.42.0、2.41.3、2.41.1。Linux 镜像可用的最近五版为 2.41.3、2.41.1、2.40.1、2.40.0、2.39.0。菜单逐文件检查、门户及三个区域的叠加和拆解由 `adapter-antigravity` 的 `compare_plans` 验证。
- Codex 五版英文候选词条分别为 96、100、101、101、95 个。最早两版各 5 条含额外的 ultra 或 persistent 分支，按键回退当前英文。其余三版无签名差异。缺席的 ID 不得合成。Token 工厂数分别为 11、10、10、10、12。分别保留 Usage、语言加载器和门户的作用域约束。
- Claude 19.9903.1 复验主包 14、副包 39、门户 8 项。逐项核对新增哨兵与已锁定的模型协商、模型菜单和繁体锚点差异，归一后比对受改脚本、整包、头、合成 PE、Info.plist 和 Framework 摘要。保留原始基准 [19.9903.1.golden.json](../../crates/adapters/claude/tests/fixtures/19.9903.1.golden.json)。真实 Windows PE 槽与 macOS 合成控制件分开记录。
- Codex 的旧基准为 26.1212.32238，Webview 摘要以 e40eeadc 开头，三种区域均对照 [原计划](../../crates/adapters/codex/src/split_renderer/26.1212.golden.json) 校验。Antigravity 使用 [原始脚本清单](../../crates/adapters/antigravity/tests/fixtures/pre-phase3-checksums.json) 评估新增菜单、参数透传、DOM 和繁体锚点差异。
- 真实包不会随源码交接。先在独立目录（示例使用 ./target/phase3-fixtures）按索引校验每份安装包，只解包不启动，保留 ASAR 及其 unpacked 目录和宿主程序相对路径。MSIX 部件名需按 OPC 解码。将索引中每一项保存为单独的 `<app>-desktop-<label>.result.json`，增加 `path` 指向该目录内对应的原始 app.asar。Windows 下从仓库根运行以下命令，目录为参数。程序仅在新的临时副本上执行真实事务，退出后释放副本。

```sh
cargo run --release --locked -p workbench --features traditional --example phase3_matrix -- ./target/phase3-fixtures
```

复验按 zh-CN、zh-TW、zh-HK 分轮执行。每轮计算计划、叠加门户、写入和校验修改后的归档、执行完整还原，再逐文件比较原始摘要。Codex 额外比对 Webview，Claude 同时比对副包，Antigravity 程序字节始终保持。适配器层另行检查只装语言、只装门户、重放与切换。未启动真实客户端，不能据此声称图形界面、真实账号和系统安全提示均已验收。

## 本地提交链

| 提交 | 范围 |
|---|---|
| `6c053ce` | 只读识别主机时间戳、动态 SQLite、历史同步与旧收据恢复 |
| `40b1f7f` | 未声明桌面元数据与既有备份树摘要 |
| `af82c34` | Antigravity 主辅窗、原生菜单、门户、词库与跨平台锚点 |
| `fbcf65a` | Codex 模块提取、现网 ICU、门户及词库检查 |
| `0e525d2` | Claude 语义分组、三地语言、模型协商及门户 |
| `6556b00` | 组合归档的最终 JS、SRI、字节码与宿主完整性检查 |
| `48c7781` | 只读预探测、分级、签名及 ABI、两种布局与 IPC 契约 |
| `e375631` | 隔离 Windows 实包的工作台事务复验工具 |

## Windows 实包结果

共 15 个不同的应用版本，45 轮真实文件事务均已通过。下表按内层应用版本列出。详见[逐版摘要和各区域结果](phase-3-windows-fixtures.json)。`combinedHeader` 是该轮的实际观察值。门户载荷可能包含隔离副本的配置路径，换目录时要比较同一输入的输出和还原后的原件，不能将一次生成的头摘要当成今后的运行许可。

| 客户端 | 应用版本 | 已通过轮数 | 差异 |
|---|---|---:|---|
| Antigravity | 2.41.1、2.41.3、2.42.0、2.43.0、2.43.1 | 15 | 纯归档修改，每版 10 个原生菜单脚本通过独立检查，主程序未写入 |
| Codex | 26.1209.32027、26.1212.21740、26.1212.32238、26.1212.42035、26.1215.22330 | 15 | 每轮组合归档头均与独立适配器输出一致。最早两版逐条执行 ICU 安全回退 |
| Claude | 19.39161.1、19.39161.7、19.56994.1、20.3155.1、20.3155.2 | 15 | 后三版缺少 `ion-dist.asar/i18n/en-US.json`，只有动态小词库。按 L2 显示部分汉化，保留原厂内容。15 轮模型组均通过 |

签名和字节恢复分开记录。15 个原件的 Windows Authenticode 独立检查均为 Valid。初轮 Antigravity 2.42.0 曾落入本机初始基线，最终五版实包重跑均确认为官方基线。Claude 20.3155.2 的一次事务准备读取到本机初始基线，单独复现时 PowerShell 校验超过原有 20 秒上限。负载降低后，对同一归档和宿主调用生产校验器只读重检，结果为 `VerifiedOfficialBaseline`。未加长超时、替换验签结果或用本机基线授权静默升级。保留原始分类与复检结果。

## 门禁与复核记录

九道门禁按下列顺序执行。首轮全部通过后对冻结代码复跑。环境切换中断过一次第八道复跑，重新从第八道开始，未将中断当作通过。下表列最终完整结果。各套件有重复用例，不把第九道和定制配置叠加到工作区总数中。

| 顺序 | 命令 | 结果 |
|---|---|---|
| 1 | `npm run build` | 通过，含词库生成一致性、TypeScript 和 Vite |
| 2 | `npm run test:privacy` | 通过。词库 8、平台预检 15、Node 482、前端 30 个套件 828 项。平台预检沿用 4 个环境跳过项 |
| 3 | `npm run test:dom-edge` | 通过，真实浏览器 12 组 |
| 4 | `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 4 项通过，含阻断上游后的镜像冷安装、导出、离线安装、复扫 |
| 5 | `cargo fmt --all -- --check` | 通过 |
| 6 | `cargo check --workspace --all-targets --locked` | 通过 |
| 7 | `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过 |
| 8 | `cargo test --workspace --locked --no-fail-fast` | 通过，1,300 项通过、0 失败、47 项原有忽略 |
| 9 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 默认配置 32 + 44 + 3 项通过、1 项原有忽略。另以 CCA_FLAVOR_CONFIG 复验，32 + 49 + 3 项通过、1 项原有忽略 |

- 将第八道的测试名按重数与基线比较，1,254 个原通过项全部保留，新增 46 个。忽略清单没有增删。第九道未运行的用例依赖正式签名源和两个签名发行件。Node 预检未运行 3 项 macOS 专属动作和 1 项需要创建文件链接的测试。另在隔离实包上显式运行 Antigravity 两个原有实包用例，均通过。
- `aarch64-apple-darwin` 与 `x86_64-unknown-linux-gnu` 的 `cargo check --workspace --all-targets --locked` 通过。没有构造非宿主二进制或替代真机验收。Windows ARM64 编译与硬件复验留在下一阶段。
- 对照 Git 基线，Cargo、前端、Tauri 的管理器版本均保持 1.0.0，锁文件 598 个包条目无变化。未改动工作流。交接包由最终本地里程碑导出，附 SHA-256 文件。

## 交接边界

- 实包验证在 Windows 隔离目录完成，没有启动原厂应用、读取日用登录态或向模型网关发送请求。原厂界面首启、长期使用、系统菜单和签名弹窗按 [macOS 交接](macos-handoff-2026-12-18.md#phase-3-语义适配与预探测复验) 另验。Apple Silicon 和 Linux 为编译验证，Antigravity 的跨平台包为离线资源验证。
- 保留已有选择性运行的旧实包烟测和断言。`workbench/tests/release_localization.rs` 中的部分预期描述 `d359ba1` 的旧计划，例如 2.42/2.43 仅改 preload、旧分离布局不装 Renderer。它们可用于历史基线对照，未把这些已变更行为的旧预期计入本轮通过数。新行为由同输入的影子对照、逐区域实包适配器测试和独立事务复验工具覆盖。
- Windows ARM64、Linux 桌面交互、macOS 真机签名及启动、正式渠道和 5.4 的旧消费者退役未纳入本次交付。保留原有恢复入口和安装前授权规则。没有触发工作流、远端写入、安装包发布或兼容源写入。
