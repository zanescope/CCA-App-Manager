# CCA-App-Manager 228 文件独立交叉复核（重置前对照）

本页记录 `7bc38c7` 的故障复现和前置验证。当前 `0.1.0` 只使用单一格式 1，不提供历史数据迁移。请按[当前构建说明](../release-notes-v0.1.0.md)和[实机交接](macos-handoff-2026-12-18.md)验收。

起点为 `7139a02`。范围取 `git diff --name-only 46fd782 7139a02`，按重命名合并计算共 228 项。[逐文件清单](independent-review-7139a02-scope.csv)保存起点 Git 对象的内容 SHA-256、所属检查组和本轮源码差异。生产修复与测试截至 `7bc38c7`，覆盖清单内 37 个文件和调用链上另外 19 个文件。文档与回放凭据单独收录。

先在四份隔离源码副本上从用户动作、配置和持久化结果复核。对共享 CLI 卸载使用同一输入在两次提交分别执行，对其余问题记录了实际复现的基线，不据此推断所有问题都由上次差异引入。取证完成后再集中修复。测试中的档案、网关与账户均为合成输入。未启动原厂客户端。

复核依据包括[重构蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)、[上轮审查核销](joint-signature-portal-review-2026-12-29.md)和[验签实验](signature-verification-2026-12-29.md)。

## 控制流与复现证据

| 检查面 | 故障证据与修复 | 回归入口 |
|---|---|---|
| Windows 签名与产品 | `d2f665b`。合成的正确 Claude 发布者配错产品仍获官方结论。另用占用中的真实文件句柄取得 Windows 共享冲突 32，旧分支报签名失败。现在安装目录模式在主、备签名配置下均核对产品。采集状态未识别、临时文件读失败只提示重试。独立安装器与商店包仍分别核对自己的产品证据。 | [签名与身份](../../crates/engines/electron-state/src/platform_signature/tests.rs)、[商店状态](../../crates/engines/electron-state/src/platform_signature/store.rs) |
| macOS Services | `b7668a4`。相同前缀、不同动作被误记为匹配。校验完整且唯一的服务标题和目标宿主，兼容系统输出的 Unicode 转义。 | [Service 探针](../../tests/macos-acceptance/test_service_probe.py) |
| Claude 预加载 | `f938ad5`。来自其他模块的同名局部赋值可能触发汉化，Electron 的真实别名转赋值却被漏掉。Oxc 跟踪未被改写的符号、命名空间、直接别名及括号，旧版单条赋值和已加受管层的副本可重复应用。 | [订阅与别名](../../crates/adapters/claude/src/subscription.rs)、[模块绑定](../../crates/foundation/i18n-pack/src/js_patch/module_guard.rs) |
| 连接切换和恢复 | `d7800cf`。退出已删除的 Codex 档案，在提交决定后注入崩溃，数据库与配置已分开，旧版两次重试仍挂起。改从已验证的原游标预像核对旧代次和历史归属，处理新增记录。批量迁移恢复在配置锁内重查进程。 | [退订与重放](../../crates/engines/connections/tests/switch/retirement.rs)、[历史恢复](../../crates/engines/connections/tests/switch/codex_live.rs) |
| 凭据归属 | `d7800cf`。删除仅暂存的 B 曾清掉生效 A 的草稿。Claude 还会从 B 的官方快照恢复已删 A 的 UUID。按代次、受管内容与保留副本复核，事务可重复清退。保留不透明凭据、用户附加字段与其他档案。旧空库已回官方且 UUID 不存在时可以正常核对。 | [保留档案中的引用](../../crates/engines/connections/src/switch/provider_library/desktop.rs)、[清退测试](../../crates/engines/connections/tests/switch/handoff.rs) |
| Codex 进程内门户 | `ee60c3c`。独立核验在三种协议中都因一行空标识丢弃整份可用列表。现在先核对原始类型，至少一项有效才通过。委派保留首选及普通 v2 模板优先级，再尝试只含有效嵌套模板的 v2。 | [协议测试](../../scripts/test-codex-account-portal-https.cjs)、[模板及同组模型](../../scripts/test-codex-account-portal.cjs) |
| 更新与通知 | `60a2f80`。下载或启动成功后切换隐私状态，常驻提示仍显示文件名。旧来源打开失败的回调还可能覆盖新结果。显示时按实时隐私状态遮蔽，保留原通知身份，丢弃过期响应。 | [更新与通知回归](../../tests/frontend/version-management.test.jsx) |
| 回环地址 | `8c379e1`。首次输入无路径的回环地址后离开，再给端口追加数字仍保留占位密钥。完整地址失焦后结束初填状态，保留真正同源的路径变更。 | [连接页回归](../../tests/frontend/connections.test.jsx) |
| 两套桌面布局 | `387d9ee`。重扫后弹窗显示新副本版本，接受与重试仍针对旧路径。把提示与原扫描身份绑定，在关闭进程、接纳版本返回等异步边界复查。仅备份状态更新和不带归档的操作保留原流程。 | [工作台回归](../../tests/frontend/workbench.test.jsx) |
| 同根卸载 | `0abafff`。通用卸载同一目录下两款 CLI 中的一款，已存在与中断后新增另一款两种情况，旧版 2/2 通过，起点 0/2。另一款在 PATH 生效而登记未完成时也须保护。锁内复核共享根和未完成登记，保留其他所有者的归档与路径。 | [命令行生命周期](../../crates/engines/installer/tests/suite_e_offline/cli_native.rs) |
| L2 与深清 | `0abafff`。同一安装的深清和受管卸载预览曾分别列活动事务和归档目录。目标类型被替换后可能误删。Windows 阻止删除已结算预约时曾丢失本体、继续删除备份并报成功。统一清单和对象类型，先核对可删除的预约，失败时保留后续层级。 | [卸载矩阵](../../crates/engines/installer/tests/suite_e_offline/uninstall.rs)、[深清](../../crates/workbench/src/deep_clean/tests/acceptance.rs) |
| Antigravity 门户交接 | `0abafff`、`7bc38c7`。单独移除及完整还原后让凭据库暂时失败，重试声称成功但网关仍停用。交接回执与归档同一 WAL 写入，绑定已提交事务、安装、构建、路由和配置目录。只在核对通过后重试。活跃受保护线路缺指针时不移除门户。清理和 GC 保护待交接资料。 | [IPC 与重装](../../src-tauri/tests/antigravity_restore_projection.rs)、[三处事务中断](../../crates/workbench/tests/suite_a_claude_antigravity.rs)、[GC](../../crates/engines/electron-state/src/tests/retention_signing.rs) |

## 旧分支与兼容性

对 39 个有变更的生产源码文件按语法树对照。5,142 个旧分支中，5,043 个原位匹配，23 个移动，76 个因表达式或逻辑变化需复核，解析错误为零。这是静态差异计数，无法代表实际运行时覆盖率。

| 旧分支 | 当前落点与保留条件 |
|---|---|
| 签名产品、清单和无结论状态（21） | `authenticode.rs` 中的 `product_file` 和 `check_product` 区分路径、元数据、暂时读失败和产品不符。旧 `store.rs::incomplete_signature` 合入共同判断，原有明确拒绝、未签名、未知状态及商店目录、P7X 必要字段仍分别检查。 |
| 归档绑定和模型核验（7） | `module_guard.rs` 与 `subscription.rs` 保留全局单赋值、显式导入和 CommonJS，核对作用域及后续改写。Codex 主进程保留协议的独立字段与错误封装检查。 |
| 连接、游标和草稿（16） | `provider_library.rs` 保留已发布、重试、清退及原有错误传播，按代次判断草稿。`switch.rs` 复核旧休眠证据。`storage.rs` 与 `storage/tail.rs` 从恢复上下文取得旧游标，保留历史写入顺序与用户新增配置。 |
| Antigravity 和事务恢复（13） | 保留无门户时不读取无关路线、单独移除保留汉化、完整还原、重装、同一代次校验和平台开关。回滚授权仅新增同一安装锁下的交接记录和该事务的暂存文件。准备完毕、提交第一项、提交第二项分别注入中断。 |
| 安装与卸载（10） | 预约检查、移除和父目录同步保留。仅随已授权 L1 目标移除来源证明，备份与完成的事务按物理归属处理。旧计划仍按原确认范围重放。 |
| Windows 原子替换（1） | 统一的退避循环新增操作级复核。现有 5、32、33 的重试不变，1175 只在原子替换时检查文件对，其他操作不扩大重试范围。 |
| 提示和自更新（8） | `useLocalizationRecovery.ts` 继续按队列处理进程与版本提示。更新通知保留超时、取消和原通知身份，异步动作额外核对所属请求。 |

保持构建与安装根原字节派生、审计和日志动作原文、旧暂存恢复、未结算备份保护、v1 备份与意图限制、Codex 旧标记读端、受管字段回切、凭据代次及只读扫描等约束。未改变 IPC 命令、项目版本、现有 Cargo 依赖及安装配置。原有网关测试继续逐值断言个人插件，新增场景额外核对中断后添加的字段。

## 门禁中发现的文件替换故障

首次用 `dd352e6` 在本机回放，Antigravity 2.41.1 三种语言通过，2.41.3 的首次官方验签也已通过。随后 Windows 原子替换返回 1175，回放按要求以失败结束。日志未标明具体哪个交换目标，也无法确认占用者。普通读取锁对照得到 32，不能据此把 1175 归因于某一进程。

[微软对 ReplaceFileW 失败后的文件状态说明](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew)区分了 1175 和可能已经移动文件的 1176、1177。旧版注入 1175 后只调用一次，即使两个文件均未变动也不会再次尝试。

`7bc38c7` 保留原来的退避次数上限。仅 Windows 替换操作在 1175 时复查原件和暂存件的卷、文件身份、长度和最后写入时间。无法取得身份、文件被替换或发生变化时返回错误。1176 和 1177 不重试，继续走原有事务恢复。未改用先删后移的流程。新增[注入测试](../../crates/foundation/tx-engine/src/fs_retry.rs)覆盖成功、耗尽、其他错误和文件变更。注入用例复现了错误处理分支，未能稳定制造同一系统错误的底层诱因。

## 实包和并发复测

最终在 `7bc38c7` 的生产代码上从头执行全矩阵。使用 `cargo run --release --locked -p workbench --features traditional --example phase3_matrix -j 1 -- .git/phase3-matrix` 和已准备的 15 份 Windows 原件。版本取自包内应用，每端五份，每份执行 zh-CN、zh-TW、zh-HK 三轮，不启动客户端。

[45 组回放结果](independent-review-7139a02-fixtures.json)逐项对照[上次实包记录](joint-signature-portal-review-2026-12-29-fixtures.json)。确认 15 份首次验签通过，45 份实际备份均为官方来源、清单 v1。每轮都核对安装根、版本、备份标识、改写条目字节、主副包头、宿主与原件还原摘要，以及 unpacked 内容。Antigravity 主程序保持只读。

| 客户端 | 应用版本 | 结果 |
|---|---|---|
| Codex | 26.1209.32027、26.1212.21740、26.1212.32238、26.1212.42035、26.1215.22330 | 15/15 |
| Claude | 19.39161.1、19.39161.7、19.56994.1、20.3155.1、20.3155.2 | 15/15 |
| Antigravity | 2.41.1、2.41.3、2.42.0、2.43.0、2.43.1 | 15/15 |

Claude 全部 15 个主包组合头与上轮相同。Codex 更新了进程内核验和模型委派脚本，15 个组合头随内容改变。Antigravity 的脚本包含临时副本的绝对路径，不能用跨目录的组合头相等判断是否正确。其 15 组均按实际目标核对内存规划与写盘字节。三端的原件、宿主、主包改写项数均与旧记录一致。

在实包回放及其他目标编译并行期间再次运行 [signature_load](../../crates/engines/electron-state/examples/signature_load.rs)。Codex 26.1215.22330、Claude 19.56994.1 和 Antigravity 2.43.1 各一次串行与四次并发均通过。并发十二项含队列的最长时间为 43,695 毫秒。该时间只表示本次机器实测，超过总预算仍须中止。
