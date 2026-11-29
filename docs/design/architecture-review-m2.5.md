# M1–M2 架构复盘与 M2.5 架构整固蓝图（实施顺序与验收条件已定稿）

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md) · [接口配置与发行版定制](connections.md) · [客户端快捷入口](client-portal.md)

> **统一执行基线（已定稿）**：M2.2–M2.4 已签收，M2.1 门控已关闭。本地 `main` 提交 `832777e` 收录签收范围内的实现、正式回归和文档。M2.5 按 **Slice 1A → Slice 1B → Slice 2 → Slice 3** 顺序独立验收，完成后进入 M3A。R9、R8、R3、R12 的验收条件沿用本蓝图。
> **前置完成说明**：R2 的 `oxc_parser` AST 迁移、单遍历补丁器与 `antigravity` 三模块拆分，以及 R4 的独立 `redaction.rs` 与跨语言黄金隐私夹具 `tests/fixtures/privacy_redaction_cases.json`，已在 M2.2–M2.4 复验修复中前置落地；下文仅将剩余工作计入 M2.5 范围。

---

## 一、现状画像与受保护资产

### 1.1 热点模块分布

| 区域 | 热点文件与前置演进 |
|---|---|
| `crates/workbench` | [suite_e_lifecycle.rs](../../crates/workbench/tests/suite_e_lifecycle.rs) · [codex_localization.rs](../../crates/workbench/tests/codex_localization.rs) · [portable.rs](../../crates/workbench/src/coordinator/portable.rs) · [lifecycle.rs](../../crates/workbench/src/coordinator/lifecycle.rs) · [codex.rs](../../crates/workbench/src/coordinator/codex.rs) · [audit_store.rs](../../crates/workbench/src/audit_store.rs) + 已独立拆出的 [redaction.rs](../../crates/workbench/src/redaction.rs) |
| `crates/engines` | [suite_e_offline.rs](../../crates/engines/installer/tests/suite_e_offline.rs) · [platform_signature.rs](../../crates/engines/electron-state/src/platform_signature.rs) · [baseline.rs](../../crates/engines/electron-state/src/baseline.rs) · [portable_publish.rs](../../crates/engines/installer/src/portable_publish.rs) · [uninstall.rs](../../crates/engines/installer/src/uninstall.rs) |
| `crates/adapters` | [antigravity/preload_resolver.rs](../../crates/adapters/antigravity/src/preload_resolver.rs) + [runtime.rs](../../crates/adapters/antigravity/src/runtime.rs) + [asar_patch.rs](../../crates/adapters/antigravity/src/asar_patch.rs)（已前置拆分并迁移 `oxc_parser`）· [locale_toml.rs](../../crates/adapters/codex/src/locale_toml.rs) · [launch.rs](../../crates/adapters/codex/src/launch.rs) |
| `crates/foundation` | [journal.rs](../../crates/foundation/tx-engine/src/journal.rs) · [js_patch.rs](../../crates/foundation/i18n-pack/src/js_patch.rs)（已前置迁至单遍历 `oxc_parser` AST，原手写 `js_lexer.rs` 已删除）· [i18n-pack/lib.rs](../../crates/foundation/i18n-pack/src/lib.rs) · [parser.rs](../../crates/foundation/asar-core/src/parser.rs) |
| `src-tauri` | [lifecycle_ipc.rs](../../src-tauri/tests/lifecycle_ipc.rs) · [commands.rs](../../src-tauri/src/commands.rs) · [m24_ipc.rs](../../src-tauri/tests/m24_ipc.rs) |
| `src/` + `scripts/` + `tests/` | [src/shared/ipc/index.ts](../../src/shared/ipc/index.ts) · [privacy.ts](../../src/shared/privacy.ts) · [test-privacy.mjs](../../scripts/test-privacy.mjs) · 跨语言黄金夹具 [privacy_redaction_cases.json](../../tests/fixtures/privacy_redaction_cases.json) |

### 1.2 核心架构资产（整固期间须持续守住）

- **四层单向依赖零污染**：`foundation` / `engines` / `adapters` / `workbench` / `src-tauri` 边界清晰，`verifier` 物理隔离本地写入，纯规则适配器无写盘权。
- **高覆盖安全回归网**：全量无头 Rust 测试（含套件 A/B/C/D 基础/E 崩溃故障注入与跨进程锁测试）+ 真实 Node.js 运行时/DOM 差分回归 + 跨语言黄金隐私夹具。

---

## 二、全景架构缺陷地图（R1–R13 · 明确状态与目标切片）

| 编号 | 级别 | 当前状态 | 剩余痛点与 M2.5 改造范围 | 目标切片 |
|---|:---:|---|---|---|
| **R12** | **P0** | 已实现，见实测记录 | WAL 流式预像与回滚、同级 `tx-archive/` 归档、冷热双查重、通用提交后载荷与 `TxRequest`。保留提交及恢复所需的文件完整性复核。 | Slice 1A |
| **R13** | **P0** | 已实现，见实测记录 | ASAR 一次建索引、按需取条目、重包时完整校验。PE 按命名资源定位，XML 与 Mach-O 按格式作用域定位，哨兵由调用方指定。 | Slice 1A |
| **R7** | **P0** | 已实现，见实测记录 | 文件载体贯通替换规划、重包与 WAL 暂存。ZIP 与 ZIP64 通过分块解压校验实际字节数与 CRC。 | Slice 1A |
| **R8** | **P0** | 已实现，实测见下文 | 移除 `reqwest .timeout(60s)` 强杀、抽离 `DownloadPolicy`（生产拒环回，测试走独立测试传输）与 `VerifyPolicy`（默认禁 3xx、显式同源 HTTPS 受限放行、跨源拒绝、放行本机环回）双轨安全 HTTP 底座、`OperationProgress` 与按 `operation_id` 仲裁的 `cancel_operation` | Slice 1B |
| **R9** | **P1** | 已实现，冷启动深验耗时见下文 | 先基准实测「无备份 / 有备份 / 手动刷新」三条扫描路径，再做并发探测与 `(path, len, mtime)` 缓存、`ProcessGuard` 循环外预规范化、`AuditStore` 尾读与**跨任意次数轮转**去重（保留既有匹配语义） | Slice 1B |
| **R1** | **P0** | 已实现 | 先从源头 crate（`installer` / `electron-state` / `tx-engine`）消除 `PreconditionFailed(String)` 等字符串错误，再以 `WorkbenchError` 彻底删除 `classify_error_code` | Slice 2 |
| **R5** | **P1** | 已实现 | `ts-rs` 自动生成 `generated.ts` 并配套断言**真实 Tauri 命令名/参数键名与向后兼容**；跨进程、跨重启全局唯一 `next_tx_id` | Slice 2 |
| **R4** | **P1** | 公共脱敏层已实现 | `redaction.rs` 与 `privacy_redaction_cases.json` 已在 M2.2–M2.4 落地；M2.5 将**纯文本脱敏引擎下沉至 `workbench` 之下的公共基础层**（供 `verifier`/`connections` 复用，`AuditRecord` 投影留于 `workbench`）并引入 `SecretString` | Slice 2 |
| **R2** | **P0** | 锚点已实现，体积见实测 | `oxc_parser` 替换 `js_lexer`、统一单遍历 AST 补丁器与 `antigravity` 拆分已落地；M2.5 仅补「客户端版本 + ASAR SHA-256 显式 `preloadEntryPath` 锚点」并实测 Release 体积增量 | Slice 2 |
| **R6** | **P2** | 已签收（Slice 2 / 3） | **前端 `vitest` + `happy-dom` 前移至 Slice 2** 替代脆弱手工 `new Function` 假 Hook 测试；Slice 3 收敛公共原语、拆分巨石文件与启用 `clippy -D warnings` | Slice 2 / 3 |
| **R3** | **P1** | 已通过 Windows 本地验收 | `GuardedMutationSession` + 编译期 `ClientAdapter` 静态注册表 + 统一 `dir-publish.json`（显式持久化 `publish_kind` 与来源凭据载荷以兼顾 Store 克隆写凭据与 ZIP 发布清凭据） | Slice 3 |
| **R10** | **P1** | 已通过 Windows 本地验收 | 可审计归档备份留存 GC、**提交前暂存重签钩子 `PreCommitBundleSigner`**（严禁在不可变 `Committed` 后重签；真实 macOS 签收在 M4）、`ReplaceFileW` TOCTOU 修复 | Slice 3 |
| **R11** | **P2** | 已通过 Windows 本地验收 | 前端 `FlavorContext`、分级通知队列、`OperationProgressBar`、按钮级 `busyKey` 防连点、`refreshAll` 乱序保护与长任务重连（`useOperationReattach`） | Slice 3 |

---

## 三、逐项源码实证、目标设计与强制验收条件

### R12（P0 · Slice 1A）：`tx-engine` WAL 流式预像、I/O 减半与历史归档恢复

- **源码实证**：
  1. [journal.rs](../../crates/foundation/tx-engine/src/journal.rs) 使用 `pending_preimages: Vec<(String, Vec<u8>, String)>` 在落盘 `PREPARING` 前把全部原文件整份缓存于 RAM；崩溃回滚时再次全量 `fs::read(&pre_path)`。
  2. 单次事务对同一批大文件依次执行 7 遍磁盘全量哈希（读原文件 → 验 preimage → 验 staged → `verify_before_commit` → 提交循环内重验 staged 与 target → 提交后复核）。
  3. 历史终态事务永不移出 `tx/` 目录，每次持锁枚举全部历史目录；同时 [shared_state.rs](../../crates/foundation/tx-engine/src/shared_state.rs) 的 `validate_id` 允许合法事务名 `tx_id = "archive"`，若占用 `tx/archive/` 并跳过该目录名，将漏检旧版同名未决事务。
  4. 第 1 层 `TxJournal` 硬编码 Electron 字段 `backup_state_synced` / `post_commit_patched_hashes`，5 条件终态判断公式在 `journal.rs` 与 [portable_publish.rs](../../crates/engines/installer/src/portable_publish.rs) 多处重复；3 层 12 参数包装函数与 `CrashPoint` 侵入生产公开签名。
- **目标设计**：
  1. 先流式哈希写 `PREPARING` 再流式 `BufReader -> BufWriter` 边拷贝边校验写入 `preimages/`（回滚同理，内存恒定 `< 256 KiB` 目标预算）；单趟合并拷贝哈希并消除背靠背重复核验，保持提交前防外部修改不变量。
  2. 归档资格严格按 `!journal.needs_finalization()` 判定（仅校验当前终态适用的收尾步骤：终态审计已提交、临时文件已清理，且**仅当终态为 `Committed` 且存在提交后载荷时**才要求 `post_commit_synced == true`；`RolledBack` 不受限于未触发的提交后同步标志），满足后将终态事务目录原子移入与 `tx/` **同级**的独立归档根 `tx-archive/<tx_id>`；**锁内创建新事务须同时检查 `tx/<tx_id>` 与 `tx-archive/<tx_id>`**，任一存在即在写目标文件前拒绝重复 ID；热目录 `tx/` 无需保留字跳过规则，按 `tx_id` 回读接口同时支持热目录 `tx/` 与同级 `tx-archive/`。
  3. 提取 `TxJournal::is_blocking()` / `needs_finalization()`，泛化提交后不透明载荷（向后兼容旧 JSON），用 `TxRequest` builder 取代 12 参数函数并将故障注入移出生产签名。
- **验收条件（Slice 1A 独立验收）**：套件 C 100% 绿；终态事务归档至 `tx-archive/<tx_id>` 后重启扫描零虚假阻塞且按 `tx_id` 仍能回读；**归档后重试相同 `tx_id` 必须在写任何目标文件之前拒绝且不新增冷热双份 WAL**；**含提交后载荷的事务回滚至 `RolledBack` 并完成审计清理后能够归档至 `tx-archive/<tx_id>` 并按 `tx_id` 回读（不永久滞留热目录）**；**构造旧版合法事务名 `tx_id = "archive"`（`tx/archive/tx-journal.json`）的未决 WAL，验证升级后仍能准确发现并恢复**。（注：与 R9 审计多次轮转联动的跨组件恢复回归归属 Slice 1B。）

### R13 + R7（P0 · Slice 1A）：`asar-core` 索引/PE 键序无关与全链路流式内存管道（四维拆解）

- **源码实证与维度拆解**：
  1. **格式兼容**：[installer/src/archive.rs](../../crates/engines/installer/src/archive.rs) 现已兼容带/不带签名的 32-bit General Purpose Bit 3 Data Descriptor，**真正缺失的是 ZIP64 扩展块**；[integrity.rs](../../crates/foundation/asar-core/src/integrity.rs) 对 Windows PE 盲扫 6 遍且硬编码 JSON 键序 `{"file":"...","alg":"SHA256","value":"`，XML `Info.plist` 用脆性 `.find` 未限定 `ElectronAsarIntegrity` 作用域，第 1 层 [parser.rs](../../crates/foundation/asar-core/src/parser.rs) 硬编码 `"CCA_I18N_BEGIN"` 与 `"CCA_APP_MANAGER_PATCH"`。
  2. **磁盘 I/O 与算法复杂度**：`read_entry_bytes` 每次读单文件都重走整棵 JSON 树（O(N²) 节点克隆）；[baseline.rs](../../crates/engines/electron-state/src/baseline.rs) 与 [electron-state/src/tx.rs](../../crates/engines/electron-state/src/tx.rs) 多次整读主 ASAR。
  3. **哈希计算量**：`parse_asar_bytes` 每次只读打开无条件对 100% 文件重算「整文件 + 4 MiB 分块」双哈希；`asar-core::file_sha256_hex` 整文件 `fs::read`。需明确：**多块条目自身仍须产出整文件与 4 MiB 分块两种摘要**，单趟双算减少的是磁盘二次读取与缓存抖动，真正消减的是只读打开期对未改动静态资源的无条件重算。
  4. **峰值内存**：`parse_asar_bytes(Vec<u8>)` 强制整包 `.to_vec()` 克隆；[patcher.rs](../../crates/foundation/asar-core/src/patcher.rs) 复制未改条目进 `Vec<Vec<u8>>`；**`AsarPatchSpec` 将全部替换正文以 `Vec<u8>` 常驻内存**；`StagedFileWrite` 同时捏住主副 ASAR + EXE + Framework；ZIP 整包 `fs::read` + `read_to_end`。
- **目标设计**：
  - 打开 ASAR 时构建一次性 `BTreeMap<String, AsarEntryMeta>` 路径索引（O(log N)），只读头部 + `File::seek` 按需读取待补丁条目，拆分 `open_header()` 与按需 `verify_integrity()`，全仓统一流式 `tx_engine::file_sha256_hex`；
  - `patch_asar_to_staged_file` 流式拷贝未改条目并边写边算块哈希，**同步改造 `AsarPatchSpec` 支持流式/临时文件替换载体**，`StagedFileWrite` 升级为 `StagedPayload::Bytes | TempFile(PathBuf)`；
  - ZIP 解压改为 `File + Seek` 分块流式读取、边解压边更新 CRC32 与防炸弹计数器并补齐 **ZIP64**；
  - Windows PE 优先解析 Win32 资源节实现键序与空白无关 JSON 定位（配 `memchr::memmem` 回退）；XML `Info.plist` 严格限定在 `ElectronAsarIntegrity` 字典内；Mach-O 槽位改 `memchr::memmem` + 段边界校验；哨兵列表由调用方传入 `&[&str]`。
- **验收条件**：覆盖三类基准剖面（① 大量未改动静态资源 + 少量小 JS；② 单个大体积修改 JS；③ 多个大体积修改 JS）并对照峰值内存 `< 120 MB`（**待实测目标预算**）；新增「未改动大条目被篡改后，按需/提交前完整性校验准确拒收」回归；PE JSON 键序重排与 ZIP64 流式解压测试全通过。

### R8（P0 · Slice 1B）：双轨安全 HTTP 底座、超时修正与 `operation_id` 取消仲裁

- **改造前的源码实证**：基线 [downloader.rs](../../crates/engines/installer/src/downloader.rs) 使用整请求 `.timeout(Duration::from_secs(60))`，会强杀超 60 秒的健康大包下载；缺 DNS 私网拦截与 IP Pinning；长任务无进度与取消机制。
- **目标设计**：
  1. 下载改为 `connect_timeout(15s)` + `read_timeout(30s)`（单块停滞超时）。
  2. 共享传输基元但**显式分轨策略**：
     - **`DownloadPolicy`**（下载器 / 未来 M4 词库热更新）：生产默认仅 `https://`，严格拒绝一切私网/环回（`127.0.0.1` / `::1` / `localhost`）/链路本地/云元数据/ULA/IPv4-mapped IPv6 IP；若允许白名单 CDN 跳转，**每一跳**均须独立重跑协议、主机白名单、DNS 过滤与 `resolve` IP 固定，且绝不携带鉴权头。同步更新 [suite_e_network.rs](../../crates/engines/installer/tests/suite_e_network.rs) 中生产策略断言（断言生产默认拒绝环回 HTTP），下载测试改经独立测试传输/策略运行，绝不为测试放宽生产策略。
     - **`VerifyPolicy`**（[verifier](../../crates/engines/verifier/src/lib.rs)，严格对齐 [verification.md](verification.md) 契约）：**默认严格拒绝全部 3xx 重定向**防凭据泄漏；仅在调用方显式开启受限同源模式时允许跳转到**完全相同的 HTTPS 源**（协议 `https` + 同主机 + 同端口 + 跳转上限，同源降级 `http://` 仍拒）；**跨源 3xx 重定向一律拒绝**；同时显式放行本机环回（`127.0.0.1` / `::1` / `localhost`）以支持本地模型服务，拦截非环回私网与元数据段，复用长连接池。
  3. `OperationProgress` + 绑定唯一 `operation_id` 的 `CancelToken`：接入 Tauri 事件 `cca://operation-progress` 与 `cancel_operation(operation_id)`；取消仅在下载/预检/核验/`Preparing` 写盘前生效，**进入 `OperationPhase::Committing` 或 `Finishing` 后显式拒绝/无副作用忽略**，保证已提交操作必完成台账登记与终态审计。
- **验收条件**：限速下载超 90s 不断连；下载/预检期取消干净释放、`Committing`/`Finishing` 与旧 `operation_id` 取消不中断提交/登记/审计；**Slice 1B 必须同步跑通套件 D（基础传输与 L0 核验）与更新后的套件 E 网络回归**：生产 `DownloadPolicy` 拒绝环回/私网/重绑定、独立测试传输验通续传/多源切换/篡改/跨源重定向阻断；`VerifyPolicy` 验收默认拒绝 3xx、显式同源 HTTPS 受限放行、跨源 3xx 拒绝与本机环回放行。

### R9（P1 · Slice 1B）：先测量再优化热路径、`ProcessGuard` 预规范化与 `AuditStore` 跨任意轮转去重

- **改造前的源码实证（已纠偏）**：
  1. 源码确认 [installations.rs](../../crates/workbench/src/coordinator/installations.rs) 的 `has_compatible_backup` 已优先通过 `load_active_backup` 检查 `backups/active.json`，无备份时不会白跑全量基线验签（故不再设立“新增 `active-backup.json` 快路径”任务）。真实开销集中在有备份/全量扫描路径的串行 PowerShell 验签与大文件摘要、以及多端串行扫描。
  2. [process_guard.rs](../../crates/workbench/src/process_guard.rs) 遍历系统进程循环内对同一 `root` 重复 `canonicalize`。
  3. [audit_store.rs](../../crates/workbench/src/audit_store.rs) 每次 `list()` 与 `persist()` 从字节 0 全扫描 `audit.jsonl`，缺少滚动归档。
- **目标设计**：
  1. 先对 **① 无备份冷启动、② 有活跃备份启动/刷新、③ 手动刷新** 三条路径建立可复现基准，再按实测瓶颈接入三端并发探测、按 `(path, len, mtime)` 的进程内缓存及首屏/深度验签解耦（`< 300 ms` 为**待实测目标预算**）。
  2. `ProcessGuard` 在循环外一次性预规范化目录与目标程序路径。
  3. `AuditStore::list()` 改尾部反向分块读；`audit.jsonl` 超 10 MB 自动滚动为历史段 `audit-YYYYMM-NNN.jsonl`；**去重必须跨越任意次数的历史轮转（严禁只查活跃段或仅查最近一段）**，无论采用持久化索引还是归档段兜底扫描，均须完整保留现有 [audit_store.rs](../../crates/workbench/src/audit_store.rs) 对 `root_id` / 旧 `target_path` 与 `files` 目标、`tx_id`、`action` 及 `legacy_rollback`（含旧多行升级替换）的匹配语义；`export_json(false)` 与 `export_json(true)` 均合并全部历史段与活跃段。
- **验收条件（Slice 1B 跨组件集成门禁）**：注入「审计落盘 → 未写 `audit_committed` 崩溃 → **连续触发两次审计日志轮转** → 重启恢复」，断言完整 `export_json(false)` 与脱敏 `export_json(true)` 两种导出中该终态记录**均恰好 1 条**、全部历史记录无丢失，且既有安装目标/旧回滚匹配语义不退化。

### R1 / R5 / R4（剩余）/ R2（剩余）/ R6（前置）（Slice 2）

- **R1（源头强类型错误 + `WorkbenchError`）**：先在源头 crate（如 `installer` 增加 `InstallIdConflict` 等明确变体替代 `PreconditionFailed(String)`）消除字符串错误分类，再新增 `crates/workbench/src/error.rs`（`ErrorCode` + `WorkbenchError`）并彻底删除 [operation_guard.rs](../../crates/workbench/src/operation_guard.rs) 的 `classify_error_code` 关键词反推。
- **R5（`ts-rs` 契约 + 命令/参数断言 + 跨进程唯一 `next_tx_id`）**：为全部 IPC DTO 与 `ErrorCode` 标注 `#[derive(TS)]` 并断言 `src/shared/ipc/generated.ts` 零漂移，**同时补充校验真实 `#[tauri::command]` 命令名、参数名（camelCase 映射）与既有契约向后兼容的测试**；`tx-engine::next_tx_id(prefix)` 采用 `prefix-<epoch_ms>-<pid>-<atomic_seq>-<rand_hex>` 保证跨进程并发与重启后全局唯一。
- **R4 剩余（脱敏下沉 + `SecretString`）**：因 `workbench` 依赖 `verifier`，将**纯文本脱敏引擎**（URL/凭据/路径/Token 掩码）与 `SecretString` / `Redacted<T>`（`Debug`/`Display` 恒 `***`，`Drop` 自动清零）下沉至 `workbench` 之下的公共基础层（如 `crates/foundation/privacy-redact`），供 `verifier`、`connections` 与 `workbench` 共用；`AuditRecord` 字段投影保留在 `workbench`。
- **R2 剩余（显式锚点 + 体积基准）**：在词库/适配清单中补齐按「客户端版本 + ASAR SHA-256」显式声明 `preloadEntryPath` 的逃生阀，并实测 `oxc_parser` 的 Release 二进制体积增量（`< 1–1.5 MB` 为**待实测目标预算**）。
- **R6 前置（`vitest` + `happy-dom`）**：在 Slice 2 提前引入 `vitest` + `happy-dom`（仅 `devDependencies`，零打包进桌面产物），替代 [test-privacy.mjs](../../scripts/test-privacy.mjs) 手工 `new Function` 假 Hook 测试，用真实 React Effect 验证隐私模式切换竞态与 UI 状态。

### R3 / R10 / R11 / R6（剩余）（Slice 3）

- **R3（`GuardedMutationSession` + 编译期 `ClientAdapter` 静态注册表 + 统一 `dir-publish.json`）**：
  - 封装唯一写入门票 `coordinator.begin_mutation(...) -> Result<GuardedMutationSession, WorkbenchError>`（内置 RAII `enter_committing` / `enter_finishing`）消灭 6 处重复 7 步安全前置；建立编译期 `ClientAdapter` 静态注册表收敛 12 处 `if app == ...`（坚持零运行期动态插件）。
  - 统一 `dir-publish.json`（`schema_version = 2`）显式持久化 `publish_kind: StoreClone { provenance_payload } | PortableZipInstall | PortableZipUpgrade`：Store 克隆恢复在删标记前原子写入已验真的 `store-provenance.json`，ZIP 发布恢复在删标记前清理旧 `store-provenance.json`（保留失败可重放语义）；**同时必须兼容读取已发布旧版留下的 `schema_version = 1`、不含 `publish_kind` 的 `dir-publish.json`（[portable_publish.rs](../../crates/engines/installer/src/portable_publish.rs)）**——缺省 `publish_kind` 按旧 ZIP 语义推断（`had_previous_install == false` → `PortableZipInstall`，`had_previous_install == true` → `PortableZipUpgrade`），历史 `portable-staging.json` 留作只读/收尾兼容。
  - **验收条件**：① 分别注入「重命名后、写/清来源凭据前崩溃 → 重启恢复」，验证新格式 Store 克隆凭据完好且验真通过、ZIP 发布旧 Store 凭据已彻底清理；② **使用旧版 `schema_version = 1`（无 `publish_kind`）遗留的待恢复「首次安装」与「原地升级」两份 `dir-publish.json` 各验证一次重启恢复**。
- **R10（可审计备份 GC + `PreCommitBundleSigner` + `ReplaceFileW` TOCTOU）**：
  - 默认保留「活跃基线 + 最近 1 个归档」，更早归档提供带未决事务校验与审计留痕的清理入口；
  - 将 macOS Apple Silicon 本地 ad-hoc 重签钩子定型为 **`PreCommitBundleSigner`**（因 `Committed` 是不可变终态，重签与验签必须在暂存副本同步完 `Info.plist`/`Electron Framework` 摘要槽后、**进入 `Committing` 和计算最终提交哈希之前**完成；真实 macOS `codesign` 实机验证放 **M4 签收**）；
  - **验收条件**：① 重签失败在 `Preparing` 阶段中止且原始目录零变更；② 重签成功后、提交替换前崩溃，重启回滚干净且基线与磁盘一致；③ 提交后磁盘与基线哈希完全一致，可还原与再次汉化。
  - [fs_retry.rs](../../crates/foundation/tx-engine/src/fs_retry.rs) 直接尝试 `ReplaceFileW`，仅在 `ERROR_FILE_NOT_FOUND` 时原子降级 `MoveFileExW` 消除 TOCTOU 窗口。
- **R11 & R6 剩余**：前端接入 `FlavorContext`、分级通知队列、`OperationProgressBar`、按钮防连点、`refreshAll` 乱序保护与 `useOperationReattach`；收敛重复路径/无链删除/尾读原语、拆分 `platform_signature.rs` 与超 3,000 行集成测试套件、启用 `cargo clippy --workspace --all-targets -- -D warnings`。

---

## 四、守“外部不变量”与重“内部实现债”的明确边界

| 模块 / 主题 | 必须死守的外部不变量 | 纳入 M2.5 重构的内部实现债 |
|---|---|---|
| **`tx-engine` WAL 与锁** | 目标锁→共享锁顺序、崩溃可重入语义、终态幂等审计、`Committed` 不可变终态、套件 C 全部故障注入测试、`tx-journal.json` 旧日志与合法旧 `tx_id = "archive"` 向后兼容 | **R12**：流式预像与回滚、减半冗余 I/O、同级归档 `tx-archive/<tx_id>`（不占用热目录任何事务名 + 按 ID 双查）、抽离 `is_blocking()`、去 Electron 耦合、`TxRequest` builder 与故障注入解耦 |
| **`asar-core` 格式与摘要槽** | Electron 二进制规范（4 MiB 块摘要算法、EXE 等长覆写、Mach-O 66 字节槽布局与 UTF-16 `NSLiteralSearch` 字典排序） | **R13 + R7**：路径索引消灭 O(N²)、按需校验与单趟双算器、流式 `AsarPatchSpec` 与重打包、ZIP64 + 流式解压、Windows PE 资源节键序无关定位 + `memmem`、XML `Info.plist` 作用域收敛、移除第 1 层业务哨兵硬编码 |
| **扩展性模型** | **坚持零运行期动态插件（不加载外部 DLL/WASM/脚本）**，守住可审计与低供应链风险 | **R3**：将 12 处散落 `if app == ...` 收敛为编译期强类型 `ClientAdapter` 静态注册表 |
| **执行基线与时机** | **统一在 M2.2–M2.4 复验签收后的 `main` 上顺序推进**，不提前从历史提交分叉并行分支 | 按 Slice 1A → Slice 1B → Slice 2 → Slice 3 四切片渐进落地，每切片独立跑全量回归门禁 |

---

## 五、M2.5 四切片落地路线与验收门禁

### Slice 1A 实测记录（2026-11-28）

**Windows 本地验收通过**。以 `832777e` 为基线，冻结源码运行 `cargo test --workspace --locked --offline --no-fail-fast`，217 项通过、0 项失败。另有 4 个标记为 ignored 的子进程入口，由父测试单独启动。套件 C、套件 E 离线 25 项和网络 2 项通过。全目标编译检查、前端构建及 22 项前端测试通过，真实 Edge 的 7 组 DOM 回归通过。macOS 系统签名的实机验收仍按 M4 执行。

历史样本另行重放。Claude/Codex 的 102 个预算边界结果与基线相同（96 个完整汉化、6 个保守处理），114 个扩展场景的操作键和菜单无偏差。Antigravity 用 326 个 Node 原始结果比对内存与磁盘两个规划入口，两个入口均接受 108 个、拒绝 218 个，入口错选为零。M2.1 的 34 个原始样例和 7 个相邻样例保持既有判定。

**ASAR 峰值内存**。Windows Release，每个剖面的夹具生成、核心重打包、Claude 工作台汉化分别在新进程中运行。工作台经真实 JS 规划、备份、WAL 和审计，平台验签和进程检测使用夹具。各包原始载荷均为 128 MiB。下表记录进程峰值工作集，预算按十进制 120,000,000 字节比较。

| 修改 JS 的分布 | 核心重打包峰值 | 工作台峰值 |
|---|---:|---:|
| 大量静态资源，1 × 8 KiB JS | 5.28 MiB | 7.85 MiB |
| 1 × 12 MiB JS | 5.18 MiB | 43.18 MiB |
| 3 × 8 MiB JS | 5.17 MiB | 47.26 MiB |
| 1 × 3 MiB 高密度 JS，9,042 个菜单命令 | 5.29 MiB | 100.89 MiB |

前三档每 32 KiB 包含一条菜单声明，另以高密度档测量 AST 节点数量增加时的开销。八个测量值均低于预算，最高为 105,791,488 字节。可运行 `cargo run --release -p workbench --example slice_1a_profile` 复测。[内存测量例程](../../crates/workbench/examples/slice_1a_profile.rs)

**WAL I/O**。以 `832777e` 与本切片的 Windows Release 构建各执行三轮完整事务。三个已有文件分别为 32、16、4 MiB，替换前后长度相同。取得目标锁后读取进程 I/O 计数器，包含事务日志及清理，排除夹具生成与输入摘要预计算。下表为逻辑读写量，按 MiB 取整。

| 载荷 | 读取 | 写入 | 相对基线的总读写降幅 |
|---|---:|---:|---:|
| 基线内存载荷 | 364 MiB | 104 MiB | — |
| Slice 1A 内存载荷 | 260 MiB | 104 MiB | 22.22% |
| Slice 1A 文件载荷 | 312 MiB | 104 MiB | 11.11% |

预像和候选文件均在复制时计算摘要，省去两次独立的整文件回读。文件载荷还要读取一次外部输入。WAL 保留写入 `PREPARING` 前的原始摘要、提交前保存预像时的整组核对、逐文件替换前对候选和目标的核对及全部替换后的终态核对。这组实测未实现总 I/O 减半。可用 `cargo run --release -p tx-engine --example wal_io -- bytes` 或将末参换为 `tempfile` 复测。[WAL 测量例程](../../crates/foundation/tx-engine/examples/wal_io.rs)

### Slice 1B 实测记录（2026-11-28）

基线为本地 `main` 上已验收的 Slice 1A 提交 `fef6141`。Windows 本地全量验收通过。Rust 工作区 240 项通过，4 个标为 ignored 的子进程辅助入口由父测试调用。全目标编译、格式检查、前端生产构建、25 项前端测试和 7 组真实 Edge 回归通过。另行重放 Claude/Codex 的 102 + 114 个样本、Antigravity 的 326 个双入口样本和 M2.1 的 34 + 7 个样本，均与已签收基线一致。

R9 先测基线，再在同一台 Windows 机器上用 Release 构建复测。三个客户端各使用 16 MiB ASAR，冷启动每轮新建协调器，手动刷新复用已完成首次扫描的协调器。下表为每条路径五轮的中位数。首屏报告已找到的安装，完整校验后才报告可用备份。[可复现的扫描例程](../../crates/workbench/examples/scan_profile.rs)

| 扫描路径 | 基线完整结果 | Slice 1B 首屏 | Slice 1B 完整结果 |
|---|---:|---:|---:|
| 无备份冷启动 | 63 ms | 31 ms | 33 ms |
| 有活跃备份冷启动 | 3,142 ms | 39 ms | 990 ms |
| 同一实例手动刷新 | 3,168 ms | 70 ms | 114 ms |

全部 15 次首屏低于 108 ms，手动刷新最慢为 275 ms。有备份冷启动首次完整校验为 927–1,748 ms，仍超过蓝图的 300 ms 目标。独立分段测量中，单个 Codex 夹具的文件摘要、ASAR 条目校验和备份内容校验分别为 279、494、259 ms（各三轮中位数）。可用 `cargo run --release -p workbench --example scan_profile` 复测。缓存用文件身份和系统记录的变更时间识别同长、同修改时间的内容改写，实际还原会重读目标和备份。若新扫描在首份报告到达前失败，界面会清除上次的恢复资格。若已发现安装但深验失败，界面保留安装路径并关闭恢复入口。延迟返回的旧扫描不会覆盖新结果。

R8 的安装包下载默认仅允许同源公网 HTTPS 跳转，经摘要校验的清单可显式授权 CDN。核验默认拒绝全部 3xx，调用方可为当次请求显式允许同源 HTTPS 跳转。两类请求每跳都重新验证地址并固定连接，最多跟随三跳。套件 E 保留 92 秒持续传输的真实慢流回归。本机 TLS 回归同时覆盖下载向受信 CDN 仅传 Range、核验跨源与降级拒绝，以及取消对等待中连接的释放。[下载回归](../../crates/engines/installer/tests/suite_e_network.rs) · [核验回归](../../crates/engines/verifier/src/transport_tests.rs)

取消按唯一操作 ID 仲裁。预检取消后无安装登记或审计，进入提交或收尾后拒绝取消，完成后的旧 ID 无法取消新的操作。Store 便携副本在目录重命名后中断，恢复登记和审计时仍受相同边界保护。R9 另用真实子进程在审计已落盘、WAL 尚未标记时中断，连续轮转两次后恢复。完整和脱敏导出均保留全部历史，终态审计各一条。[桌面 IPC 回归](../../src-tauri/tests/operation_cancel.rs) · [安装与取消回归](../../crates/workbench/tests/suite_e_lifecycle.rs) · [审计中断恢复回归](../../crates/workbench/src/audit_store.rs) · [轮转边界回归](../../crates/workbench/src/audit_store/tests/rotation.rs)

### Slice 2 实测记录（2026-11-29）

本切片从已签收的 `1eac4d0` 实施，已通过 Windows 本地全量验收。Rust 工作区 250 项通过、0 项失败，另有 5 个由父测试启动的子进程辅助入口。前端 11 项 Node 测试、30 项 Vitest 测试和 7 组真实 Edge 回归通过。全目标编译、前端生产构建、格式检查与生成契约漂移检查通过。Claude/Codex 的 102 + 114 个样本、Antigravity 双入口各 326 个样本及 M2.1 的 34 + 7 个样本均与已签收基线一致。Slice 1B 的三路径实测见上节，有备份冷启动的完整校验仍保留 990 ms 中位数。

- **错误传播**。源头错误经过工作台映射为 `ErrorCode`，Tauri 返回 `{ code, message }`。测试将相同的诊断文字用于不同错误变体，并验证前端接收结构化错误时服从后端代码。旧客户端留下的纯文本展示仍单独兼容。[错误映射及回归](../../crates/workbench/src/error.rs)
- **桌面 IPC**。维护命令为 `cargo run -p cca-app-manager --example export_ipc`。CI 校对 `generated.ts`，通过真实 Tauri 分发器验证 32 个既有命令和 camelCase 参数。58 个类型声明覆盖 Rust 数据结构，卸载命令另有一个输入类型，允许旧调用省略由 Serde 补齐的三个字段。返回类型仍要求后端实际返回的字段。137 次真实分发验证了必填字段、可选参数与嵌套卸载参数的兼容性。`ts-rs` 编译时会提示忽略旧 WAL 的两个读取别名，生成文件使用规范输出字段。Serde 继续读取 `backupStateSynced` 和 `postCommitPatchedHashes`，旧 WAL 恢复用例覆盖这两个别名。[生成契约](../../src/shared/ipc/generated.ts) · [真实命令回归](../../src-tauri/tests/ipc_contract.rs)
- **事务 ID**。桌面与工作台使用同一个生成器。两批各四个独立进程在同一前缀下各生成 512 个 ID，合计 4,096 个均唯一。另将时间戳、PID 和原子序号固定，验证模拟 PID 复用后仍产生独立随机后缀。[跨进程回归](../../crates/foundation/tx-engine/tests/tx_ids.rs)
- **凭据和 UI**。`privacy-redact` 负责核验器和工作台的 URL、路径、Token 与文本脱敏，请求密钥用 `SecretString` 持有。工作台保留审计字段投影。前端用 `npm run test:effects` 在 happy-dom 中真实挂载 React，覆盖脱敏切换、剪贴板、核验竞态、错误横幅归属与扫描恢复资格。[公共脱敏层](../../crates/foundation/privacy-redact) · [前端 Effect 回归](../../tests/frontend/privacy.test.jsx)
- **Antigravity 入口**。外部词库可按客户端版本和整包 ASAR SHA-256 声明显式入口。已匹配但无效的入口会中止操作。工作台重复汉化时同时核对已提交的补丁身份与原备份身份。[入口契约](localization.md)

**Release 体积**。Windows x64、同一组前端资源、相同 Rust Release 配置。保留 `oxc_parser` 的桌面可执行文件为 15,985,664 字节。在独立对照目录中关闭三处解析调用、保留下游 AST 消费代码后，可执行文件为 15,279,104 字节。链接解析器的实测增量为 **706,560 字节（690 KiB）**，低于蓝图的 1–1.5 MB 参考预算。运行 `npm run build` 后可用 `node scripts/measure-parser-size.mjs` 复测。[体积对照例程](../../scripts/measure-parser-size.mjs)

### Slice 3 实测记录（2026-11-29）

Slice 2 的实现、正式回归与文档已提交至本地 `main`，提交为 `aeec2e6`。提交前逐文件核对了 187 个文件。Slice 3 从此提交开始。

| 核对项 | 可复验的场景 |
|---|---|
| 写入编排 | 客户端注册表提供进程、签名与 bundle 策略。安装目标授权、持锁复读、未决事务、基线与进程检查纳入写会话。通用与客户端专用入口共享提交门控，Codex 跨安装配置写入保留持久化登记，未完成的卸载阻止新还原。回归从真实工作台入口同时检查操作阶段、共享配置锁和退出保护。[写会话](../../crates/workbench/src/coordinator/mutation.rs) · [客户端注册表](../../crates/workbench/src/client_adapter.rs) |
| 两代发布与恢复 | 父目录同步失败会停在可重放的日志阶段。Store 重命名后中断，重启补写已核验凭据；凭据写入或后续审计失败时保留标记，再次重放使用同一登记时间。ZIP 升级中断后清除旧 Store 凭据。v1 首次安装与原地升级分别在改名后中断，移走原 ZIP，再从无 `publish_kind` 的历史日志恢复。[Store 与 ZIP](../../crates/workbench/tests/suite_e_lifecycle/store.rs) · [历史格式](../../crates/engines/installer/tests/suite_e_offline/publication.rs) |
| 暂存签名与备份 | 签名失败时核对原目录；签名成功后用独立进程中断并重启恢复；提交后逐文件核对最终摘要，再还原、再次汉化。GC 保留活跃备份和最近归档，验证未决事务阻断及审计失败后重放。[签名与 GC 回归](../../crates/engines/electron-state/src/tests/retention_signing.rs) |
| 工作台与工程门禁 | 分级通知按来源清除，异步按钮跨页共享进行中的操作键。重连读取后端快照，提交阶段持续显示进度。新扫描使旧扫描、登记、健康结果和审计响应失效。工作区的 Windows/macOS CI 配置均启用严格 Clippy。[工作台回归](../../tests/frontend/workbench.test.jsx) · [竞态回归](../../tests/frontend/privacy.test.jsx) · [CI](../../.github/workflows/ci.yml) |

**M2.5 签收结论**。Windows 本地冻结源码的全量工作区回归通过 263 项，0 项失败。另有 5 个标记为 ignored 的子进程辅助入口，由父测试调用。严格 Clippy 和编译检查覆盖工作区全部目标，Rust 格式、前端生产构建、8 项 Node 测试、38 项 React 测试与 7 组真实 Edge 回归均通过。历史差分另行重放，Claude/Codex 的 102 + 114 个场景、Antigravity 内存和磁盘入口各 326 个场景、M2.1 的 34 + 7 个场景均与签收基线一致。可进入 M3A。

此前性能实测保留在 Slice 1A、1B。首次有备份完整校验中位数为 990 ms，高于 300 ms 参考目标；WAL 总读写量实测降幅为 11.11%–22.22%。本轮签名回归验证暂存、WAL 和恢复，覆盖已有签名成员的替换。签名工具改变文件集合时在准备阶段中止。Apple Silicon 真机 `codesign`、首次签名布局以及生产发布仍在 M4 验收。

### 四切片验收门禁

| 切片 | 包含项 | 预计工期 | 核心验收门禁 |
|---|---|---:|---|
| **Slice 1A · 存储、WAL 与格式流式化** | **R12**（`tx-engine` WAL 流式化/减半 I/O/同级 `tx-archive/` 归档与双查重及按终态适用收尾判定/去耦合）+ **R13**（`asar-core` 路径索引/按需校验/PE 键序无关/`memmem`）+ **R7**（流式重打包/流式 `AsarPatchSpec`/`StagedPayload::TempFile`/ZIP64 + 流式解压） | 3–4 天 | 套件 C/E 离线 100% 绿；`tx-archive/` 归档后启动扫描零虚假阻塞且按 ID 可回读；**归档后重试相同 `tx_id` 在写目标前拒绝**；**含提交后载荷的 `RolledBack` 事务完成审计清理后正常归档并可回读**；旧版合法 `tx_id = "archive"` 未决 WAL 升级后仍可发现并恢复；三类基准剖面实测对照峰值内存 `< 120 MB`（待实测目标预算）；未改动大条目篡改拒收；PE JSON 键序重排与 ZIP64 流式解压通过 |
| **Slice 1B · 双轨安全 HTTP 与热路径性能** | **R8**（`DownloadPolicy` 生产拒环回与独立测试传输 + `VerifyPolicy` 三态重定向 + SSRF 逐跳 IP 固定 + `OperationProgress` 与 `operation_id` 取消仲裁）+ **R9**（三路径基准实测 + 并发缓存 + `ProcessGuard` 预规范化 + `AuditStore` 尾读与跨任意次数轮转去重） | 2–3 天 | **套件 D（基础传输与 L0 核验）与更新后的套件 E 网络回归 100% 绿**；生产 `DownloadPolicy` 拒绝环回/私网、测试传输验通续传/多源切换/篡改/重定向；`VerifyPolicy` 验通默认拒 3xx、显式同源 HTTPS 受限放行、跨源 3xx 拒绝与本机环回；限速下载超 90s 不断连与取消仲裁；「审计落盘 → 崩溃 → **连续两次轮转** → 重启」完整与脱敏导出均恰好 1 条且含历史；扫描三路径实测对照 `< 300 ms`（待实测目标预算） |
| **Slice 2 · 强类型契约、脱敏下沉与前端测试底座** | **R1**（源头 crate 强类型错误 + `WorkbenchError`）+ **R5**（`ts-rs` + 真实命令/参数契约断言 + 跨进程唯一 `next_tx_id`）+ **R4 剩余**（纯脱敏下沉至 `foundation` + `SecretString`）+ **R2 剩余**（`preloadEntryPath` 锚点 + Release 体积基准）+ **R6 前置**（`vitest` + `happy-dom`） | 2–3 天 | 零 `classify_error_code` 子串反推；`generated.ts` 零漂移且命令/参数契约测试全绿；跨进程唯一 `next_tx_id`；`verifier` 与 `workbench` 复用公共脱敏层；Release 体积增量实测对照 `< 1–1.5 MB`（待实测目标预算）；`vitest` + `happy-dom` 真实 Effect 测试全绿 |
| **Slice 3 · 编排收敛、GC、提交前重签与工作台** | **R3**（`GuardedMutationSession` + 编译期 `ClientAdapter` + 含 `publish_kind` 统一 `dir-publish.json` 与 v1 升级兼容）+ **R10**（可审计备份 GC + `PreCommitBundleSigner` + `ReplaceFileW` TOCTOU）+ **R11**（`FlavorContext`/通知队列/进度条/防连点/重连）+ **R6 剩余**（公共原语/大文件拆分/`clippy -D warnings`） | 3–4 天 | 新格式 Store 写凭据与 ZIP 清凭据崩溃恢复双通过 + **旧版 `schema_version = 1`（无 `publish_kind`）待恢复安装与升级日志各验一次通过**；备份 GC 审计回归通过；`PreCommitBundleSigner` 失败中止/提交前崩溃回滚/提交后基线一致三用例通过（真机 macOS 签收在 M4）；`cargo clippy --workspace --all-targets -- -D warnings` 与全量 Rust/前端测试全绿 |
