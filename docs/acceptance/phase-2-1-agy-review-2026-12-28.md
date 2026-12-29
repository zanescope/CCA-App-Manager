# CCA-App-Manager Phase 2.1 审查复核

2026-12-28，对照 `6e4b7e4`、[蓝图（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/design/architecture-review-2026-12-25.md)和[版本治理交付](phase-2-1-version-governance-2026-12-28.md)，逐项检查审查报告的 8 组 P1、5 组 P2 和 4 组 P3。下表区分复现条件、原有防护、修复及需要现场验证的部分。测试用合成应用、隔离目录、临时签名样本和测试凭据库。

## 逐项结论

| 编号 | 复核与处理 | 代码和验证 |
| --- | --- | --- |
| P1.1 | 慢钟经过偏差中点时会丢失流逝时间，收到同代异常 Date 也可能错误锁存。保留同代首次时间样本，快钟回调单独处理。新代矫正过去时间需已有观测佐证，不把本地历史最大值当作永久下界。已锁存代次不能被同代响应解锁。 | `compatibility_feed/retention.rs` 和 `compatibility_feed/tests.rs` |
| P1.2 | 新禁令已落盘但新词库未就绪时，仍在使用旧资源。现在合并生效代和待下载代的负面限制，新资源激活后才释放旧限制。 | `Snapshot::view`、兼容源断网及代次测试 |
| P1.3 | Windows 中仅验证旁边的宿主程序不能证明当前纯 ASAR 字节来自官方。同版重包需要归档绑定证明，缺少证明的变化保留为未知修改。macOS 同时核对包封印。 | `electron-state/src/baseline.rs`、`baseline/macos_seal.rs`、`tests/retention_signing.rs` |
| P1.4 | 已移除提权脚本向普通用户临时路径写日志的动作，失败经 HRESULT 返回。普通和确认部署均保留超时进程身份，健康交接不能提前放行。进程确已退出时可清理身份、摘要、内容和目录成员都匹配的暂存，即使安装没有完成。无进程证明的同版部署继续保守留存。 | `store_upgrade.rs`、`coordinator/replacement.rs`、Tauri 后台维护与超时测试 |
| P1.5 | 区分已退出、运行中、无法查询。明确取消已核对的过期请求只结算对应意图，不认领用户后来安装的其它版本。旧的严格确认路径继续拒绝不同交易、签名来源、摘要或根。macOS 交接统一由受检物理路径派生。 | `installer/src/{process_identity,native_installer}.rs`、`installer_trust.rs`、`suite_e_offline/cli_native.rs` |
| P1.6 | 切换后失效最近扫描，消费前核对当前实体，自动写入期间保护选择。macOS 同步更新活动根，Linux 显示可用副本。显式切换一个客户端不替换其它客户端的根。 | `compatibility/{mod,reconcile}.rs`、`coordinator/mod.rs`、`scan.rs`、`scan/tracks.rs`、`ClaudeTrackNotice.tsx` |
| P1.7 | 包修订独立命名，对已知较旧包、同摘要别名和标签补齐避免重复下载。流中断与 HEAD/GET 期间正常发版按目标隔离，已知摘要冲突和不可变对象冲突仍拒绝。 | `mirror-kit/scripts/probe-upstream.mjs`、`lib/{codex-msix,desktop-history}.mjs`、镜像测试 |
| P1.8 | 隐私开关作用于已打开的运行组件弹窗。过期横幅保留本次手动失败反馈，覆盖错误返回和回退缓存，不再被正常后台扫描抹掉。 | `ClaudeRuntimeDialog.tsx`、`ClientDialogs.tsx`、`useClientCompatibility.ts` 和两个前端套件 |
| P2.1 | 无法解析的版本不能绕过相关负面约束。处理单个版本前缀和原始备份追溯。Windows Codex 明确四段包号仅可补充否决，不能据此授予应用版本许可或替代应用范围。 | `compatibility/{policy,config_plugin,reconcile_tests}.rs` |
| P2.2 | 复现了整份内层归档装入内存的问题。为满足 R8，以有界管道连接 ZIP 解压与顺序 ASAR 读取，保留条目范围、整文件、分块和容器检查。预览不产生临时文件。 | `asar-core/src/parser.rs`、`store_upgrade.rs`、`download/metadata.rs`，完整解析对照、截断、损坏和大文件测试 |
| P2.3 | Claude 还原核对选中配置与库的绑定，保留不相关用户新增项。按实体校验路径，处理空库、WAL、PERSIST 遗留日志。已能识别归属的损坏快照按客户端、原始配置身份和根隔离。无法确定来源的旧损坏目录保留，不据此授权恢复。 | `coordinator/downgrade.rs` 和 `downgrade/{homes,archive,restore,tests}.rs` |
| P2.4 | Unix 缓存加锁后复查 inode。管理器别名纳入缓存维护。缺架构的 MSIX 拒绝导出，便携预览在快照前检查 MSIX 目标架构，真实主程序 PE 在暂存发布前单独校验。 | `download/package_cache.rs`、`manager_update.rs`、`coordinator/{replacement,lifecycle}.rs`、归档与旧生命周期测试 |
| P2.5 | 加强新签发的公网地址和 macOS Claude 双摘要检查。旧 Claude 顶层字段按旧契约保留，真实四段号来自实体证据。汉化提示与运行组件使用应用版本。已提交且带提示的 Codex 恢复结清授权。原弹窗在无源时已可渲染本地面板，新增非弹窗入口和关闭后的待确认提醒。运行组件按实体保存预期和准备状态。 | `sign-compatibility.mjs`、`useClaudeRuntime.ts`、`useArtifactInstall.ts`、`useLocalization.ts`、`InstallerCatalogSection.tsx`、恢复测试及门户布局测试 |
| P3.1 | 目录识别系统原生架构，管理器自更新仍使用其自身编译架构，主程序与安装包分别检查。未替代 Phase 4 双架构原生产物和真实转译宿主验证。 | `installer_trust.rs`、`manager_update.rs`、`store_upgrade.rs`、`scan.rs` |
| P3.2 | macOS 的构建号重置不能一概否决应用升版。Windows 包和来源包仍按各自规则检查。 | `versionDecision.ts`、`client-version-governance.test.ts` |
| P3.3 | 去除选择器的重复排序，让镜像、历史投影和前端对已知应用、未知标签与同版修订使用相同原则。两个下载入口对明确声明的格式进行只读检查。能识别的 Electron 应用归档及商店包另核实版本或身份。通用安装器只做容器层检查，不挂载、不执行，不能由此证明发布者或内层应用版本。 | `download/{release_history,metadata}.rs`、`installer/src/archive.rs`、前端排序和镜像对照测试 |
| P3.4 | 增加快照容量汇总及逐份确认删除，未决恢复与安装交接受保护。旧连接代次不允许覆盖当前线路。中断建档仅清理有创建回执且验证通过的未发布部分。旧 Codex 克隆在预览只读核验，执行时才迁移。占用确认后只重新预览，不自动重放风险确认。 | `downgrade/deletion.rs`、`backup_gc/preparing.rs`、`coordinator/{lifecycle,replacement}.rs`、`useCatalogReplacement.ts`、`catalog-replacement.test.jsx` |

## 回归与交付边界

| 对照 | 复核内容 |
| --- | --- |
| §3.2.1、§4.2 | 慢钟、快钟纠正、同代 Date、双代禁令、旧词库可用、错误版本、物理副本、同版归档、已提交状态的恢复清理。 |
| §3.3、§3.6、§4.1、§4.4 | 缓存预约、版本策略、架构、镜像、安装进程、回退授权、显式单条删除。没有改变历史快照的密钥或在恢复时推断跨代凭据。 |
| §5、§6.0 | 旧命令签名和回读、逐分支核销、条件编译、测试清单及重复行对照。没有触发后续阶段退役。 |

R1–R2 沿用原始物理根、配置标识和落盘动作。R3–R4 保留旧暂存、BackupSet v1、未结算阻断和 Intent 长度限制。R5 保留旧标记还原要求。R6–R7 只在身份、受管配置和代次一致时回放，明确删除旧快照不会授予跨代恢复权限。R8 的扫描和预览不访问真实凭据或写临时归档。保留三端专有归档处理，无替换 JS 注入算法。管理器版本仍为 1.0.0，锁文件中全部 598 个包的版本、来源和校验值未变。Windows Rust 清单只为已有依赖启用系统架构读取功能。所有 120 个既有 IPC 命令签名不变，增加一个主窗口确认的删除命令。

Windows x64 宿主首次执行，第八道有 5 项 `lifecycle_ipc` 测试因旧模拟 EXE 无法识别架构而失败。其它套件未报错。`207ca8b` 为两个成功路径的夹具提供可识别的模拟 PE 头，旧标记文件另作拒绝输入。原 71 处断言全部保留，新增 2 处核对错误及目标目录。定向复验 7/7 后从第一道完整复跑。Linux x64、macOS ARM64 用本地交叉工具链执行带目标参数的 `cargo check --workspace --all-targets --locked`，修正夹具后再次通过。

## 九道门禁

| 顺序 | 命令 | 复跑结果 |
| --- | --- | --- |
| 1 | `npm run build` | 通过。9 个词库和清单一致，TypeScript 和 Vite 构建完成。主脚本 529.20 kB，保留 Vite 的 500 kB 提示 |
| 2 | `npm run test:privacy` | 通过。Node 3 组分别通过 8、15、478 项。前端 30 个文件、824 项通过，较上一轮增加 15 项。原有 3 项 macOS 专项与 1 项链接权限测试未运行 |
| 3 | `npm run test:dom-edge` | 通过。12 组真实浏览器测试，覆盖三种中文区域 |
| 4 | `node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs` | 通过。4/4。Claude 运行时镜像冷下载、导出、离线安装和复扫通过。清理专项 76 项检查、12 次模拟预览、0 次真实卸载 |
| 5 | `cargo fmt --all -- --check` | 通过 |
| 6 | `cargo check --workspace --all-targets --locked` | 通过 |
| 7 | `cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings` | 通过，零警告 |
| 8 | `cargo test --workspace --locked --no-fail-fast` | 通过。78 组，1,254 项通过、0 失败、47 项原有忽略 |
| 9 | `cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract` | 通过。默认构建配置 32 项、连接 44 项、IPC 3 项成功，1 项依赖正式签名源的旧测试未运行 |

对照上一轮日志，原 1,217 条通过的 Rust 测试均通过，净增 37 条，47 条忽略用例集合一致。第九道为单独复核，不累加进工作区总数。另运行 TypeScript 未使用变量和参数检查。对 `207ca8b` 使用原 jscpd 参数复测，协调层和前端功能目录各有 380、150 行重复，较 Phase 0 的 515、255 行分别下降 26.2% 和 41.2%。

用本地已有的 `CCA_FLAVOR_CONFIG` 加跑第九道，84 项通过，1 项原有忽略。包含默认构建的全部 79 项及 5 项门户用例。定制构建仍提示原生菜单、托盘及桌面状态栏受宿主能力限制。没有更改配置或签发发布材料。

## 本地提交链

| 本地提交 | 范围 |
| --- | --- |
| `6e4b7e4` | Phase 2.1 验收基线 |
| `1f70820` | 同版原件绑定及中断备份回收 |
| `958d9c2` | 流式归档核验、进程生命周期及原生交接 |
| `31f686c` | 镜像修订、传输隔离和新签发条件 |
| `798908f` | 兼容策略、物理副本、架构与包缓存 |
| `74d9e82` | 快照一致性、归属和单份删除 |
| `d1edbb1` | 实际安装包校验、旧副本迁移和 MSIX 进程交接 |
| `3512410` | 离线恢复面板、运行组件、隐私、状态及 IPC |
| `207ca8b` | IPC 安装夹具显式携带主机 CPU，新增旧无架构标记的拒绝断言 |

## 证据边界

- P1.8 已复现隐私开关变化、软失败与后台扫描覆盖手动失败。P2.5 关于签名目录未就绪的判断需按入口区分。原版本选择弹窗的本地面板已独立渲染，原安装列表却没有本地入口，主页面也缺少重新进入交接的提醒。两处均已补齐。
- P2.2 的建议是写临时文件。为遵守 R8，采用进程内受限读取与匿名管道，测试包含分块完整性、损坏和截断。没有以实测 900 MB 峰值为结论。
- P2.5 的 Claude 顶层旧字段属于兼容契约，原有读端和三个数字段的旧断言继续保留。严格同步走独立四段证据，旧报告不携带伪造的第四段。
- P3.4 中换线使旧快照不能直接回放是 R7 的必要保护。新版本可显式删除不再需要的旧代快照。没有设置未经授权的自动快照淘汰策略。归属不明的历史损坏件保守留存。若密钥已移除而密文清理中断，重试须匹配原审批记录和剩余密文摘要，证据丢失时拒绝误删。
- 超时进程退出只证明暂存包可以安全核销，不代表安装成功。对于没有进程凭据又无法从安装结果证明完成的同版旧记录，继续保留暂存件。无创建回执的旧备份不推定为垃圾。
- Windows 上使用进程和隔离安装样本，不进行真实提权部署、系统卸载或外部模型调用。实际 UAC、日用安装、系统钥匙串、Windows ARM64 和转译宿主需另行复验。macOS 交接见[原有交接清单的新增部分](macos-handoff-2026-12-18.md#phase-21-审查修复复验)。没有运行原厂 Claude、发布或写远端。没有启动 Phase 3 或交付 Phase 4 原生产物。

## 旧分支核销

对照 `6e4b7e4` 与 `3512410` 共 58 个变化的生产源文件。Tree-sitter 检查条件、循环、匹配、错误返回、异常、传播及条件编译。旧版 5,287 个节点中 5,039 个同函数同条件，136 个在其他位置同类型同条件，余 112 个按下表复核。新代码 5,830 个节点。语法比对排除测试、生成文件和夹具，不代替行为验证。

| 原文件 | 原行号 | 保留或调整的行为 |
| --- | --- | --- |
| `crates/engines/electron-state/src/baseline.rs` | 1591、1592 | 创建前先登记预期角色与摘要。复制结果仍须与原值一致，未知文件和未结算事务不能回收。 |
| `crates/engines/installer/src/archive.rs` | 179、203、215、222、255 | 共用有界 ZIP 迭代，保留链接、重复、实际解压长度、CRC、声明长度和路径检查。MSIX 保留必需归档分支，其他分发格式分别识别。 |
| `crates/engines/installer/src/native_installer.rs` | 359、384 | 原 Confirm 和 Abandon 的严格匹配继续生效。显式 DismissReviewed 复核完整身份后只释放该次旧意图，未知安装不登记。 |
| `crates/engines/installer/src/process_identity.rs` | 4×2、14、24、39、72、76、84、95 | 统一以 Running、Exited 和 Unknown 表示。Windows 同句柄查等待状态及出生时间，Unix 区分僵尸及权限不足，PID 复用不能继承所有权。 |
| `crates/workbench/src/compatibility/config_plugin.rs` | 95 | 手动和配置插件共用版本证据及否决求值，保留后台受限条件。 |
| `crates/workbench/src/compatibility/mod.rs` | 263 | 最近扫描在选择变化后清空，缓存命中还要校验当前实体。 |
| `crates/workbench/src/compatibility/policy.rs` | 122 | 单个版本前缀统一比较，补充未知条件的负面规则和精确包禁令，原件摘要仍需匹配。 |
| `crates/workbench/src/compatibility/reconcile.rs` | 665 | 实际写入前获取选择保护并检查活动根。已提交且含提醒的汉化结清，不重复恢复。 |
| `crates/workbench/src/compatibility_feed/retention.rs` | 30 | 慢钟按经过的时间推进，快钟回调单列。保留同代样本及过期锁存，待下载时保留生效代的限制。 |
| `crates/workbench/src/coordinator/downgrade.rs` | 384、402 | 损坏提示按应用、配置和根过滤，未决事务继续优先。旧无归属条目不能授权操作。 |
| `crates/workbench/src/coordinator/downgrade/archive.rs` | 203、221 | 副本内核验 WAL 帧序、累加校验及数据库备份一致性，空库单独处理。 |
| `crates/workbench/src/coordinator/downgrade/homes.rs` | 275、369×2 | 保持路径祖先和成员范围限制，按物理路径检查大小写，区分残留零头日志和热日志。 |
| `crates/workbench/src/coordinator/downgrade/restore.rs` | 48×2、49、52 | 保留 Codex 成对恢复规则并补 Claude 3P 选择绑定。不能恢复出不同代组合。 |
| `crates/workbench/src/coordinator/lifecycle.rs` | 1209、1211、1215、1235、1243、1244、1248、1264、1265、1270 | 原旧版迁移检查提取到 legacy_codex_record。保留非空目录、注册、只读、配置根、未决标记、归档、主程序完整性槽和来源核对。预览不迁移。 |
| `crates/workbench/src/coordinator/mod.rs` | 848、853、856、860 | 按平台切换，刷新并核对选中根。保留其他应用在内存中的清单。 |
| `crates/workbench/src/coordinator/replacement.rs` | 388、441、442×2、598、831 | 旧受管副本和经确认的旧登记走同一预览。归档流式读取。快照与当前交易在锁内复核，提权超时移交进程身份。 |
| `crates/workbench/src/download.rs` | 935、939、943、1122、1123、1133、1134、1140 | 直接下载与导出共用 metadata::inspect，保持旧行行为和独立摘要，新增声明必须与可读取证据匹配。 |
| `crates/workbench/src/download/package_cache.rs` | 24、202 | 复验打开的文件与路径，管理器别名按身份和使用状态检查，保持预约和在用文件。 |
| `crates/workbench/src/installer_trust.rs` | 251、453、503 | 系统 CPU 和管理器编译 CPU 分离。原生挂载、确认和回读使用同一个受检路径标识。 |
| `crates/workbench/src/manager_update.rs` | 545、561 | 安装别名仍绑定摘要，生命周期和清理复用包租约。 |
| `crates/workbench/src/store_upgrade.rs` | 94、119、145、146、147、148、369、767、771、772、774、806、808、999、1000×2、1089、1090、1093、1100、1142、1143、1145、1146 | 生产脚本统一由 appx_command 构建，旧 build_elevated_add_appx_encoded_command 留作测试检查不含日志路径。移除提权落盘输出，保留退出码、强制标志权限、进程及回读检查。署名包和应用版本各自验证。 |
| `mirror-kit/scripts/lib/codex-msix.mjs` | 54 | HEAD 与 GET 间发生版本切换视为当前目标需要重试，实际摘要或架构冲突仍拒绝。 |
| `mirror-kit/scripts/probe-upstream.mjs` | 374、449、528、531、534、556 | 包对象名、重复探测、历史和传输异常分别处理。失败目标不覆盖原记录，其他成功目标可继续。 |
| `src/features/lifecycle/clientUpdates.ts` | 425、431 | 按同一窗口组合排序、去重，保留安装方式过滤和未知证据限制。 |
| `src/features/lifecycle/useArtifactInstall.ts` | 194 | 本机商店同步后跟踪实际运行组件版本。精确包号仅来自具备独立版本证据的副本。 |
| `src/features/lifecycle/useCatalogReplacement.ts` | 66、173、306 | 受管或有明确旧登记提示才发起预览，后端重新确认。占用只重试预览，放弃和删除分别确认。 |
| `src/features/lifecycle/useClaudeRuntime.ts` | 109、110、111 | 按实例保存预期和准备完成状态，活跃版本复核后才执行，保留失败重试及旧记录读取。 |
| `src/features/lifecycle/useClientCompatibility.ts` | 81 | 手动失败和后台过期结果独立处理，保持用户手动动作不得重放。 |
| `src/features/lifecycle/versionDecision.ts` | 119 | 保留 Windows 包方向约束，允许非商店包构建号随应用跨版本重新编号。 |
| `src/features/localization/ClaudeTrackNotice.tsx` | 47 | 保留 Windows、macOS 入口，增加 Linux 登记轨道，按可用实例绑定。 |
