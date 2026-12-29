# 安装状态与文件事务恢复协议

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md)

本协议适用于修改已存在的客户端安装文件和受管配置文件。写入、崩溃恢复以及清理共享配置记录时，都必须按一致的顺序获取安装目录锁和共享配置锁；路径白名单仅决定允许访问的目录边界。首次安装时的目录发布、系统安装程序调度与共享 `PATH` 恢复规则另见[安装生命周期设计](lifecycle.md)。

在四层架构中，[tx-engine](../../crates/foundation/tx-engine) 提供通用的跨进程路径锁、Windows 文件锁重试、原子替换与写前日志状态机；[electron-state](../../crates/engines/electron-state) 在此之上实现 Electron 应用的七态基线分类、版本化备份集与 ASAR/可执行文件补丁事务；[workbench](../../crates/workbench) 负责把路径白名单、进程检查、事务执行与审计账本组合成完整的用户操作。

## 跨进程、跨发行版的持久协调目录与独占锁

管理器的所有实例和定制构建共用持久化协调目录，避免并发修改同一个物理安装目录，也防止系统缓存清理工具误删事务日志。

- **目录位置（绝不存放在系统临时或缓存目录）**：
  - 锁的唯一标识取规范化物理路径的 SHA-256 哈希：`root_id = sha256(canonical_install_root)`（Windows 下先统一转为小写，消除盘符和路径大小写差异）。
  - 如果目标目录尚未创建，从已验证的最近父目录拼接剩余路径段并拒绝符号链接或目录联接，确保目录创建前后计算出完全相同的 `root_id`。
  - Windows：`%LOCALAPPDATA%\CCA-Shared-State\<root_id>\`
  - macOS：`~/Library/Application Support/CCA-Shared-State/<root_id>/`（遵循系统规范，绝不放在 `~/Library/Caches`）。
- **操作系统级文件独占锁（`TargetLockGuard`）**：通过操作系统原生文件锁（Windows `LockFileEx` / Unix `flock`）独占持有，同时记录持有者进程号（`pid`）、发行版标识、事务编号（`tx_id`）与操作类型便于诊断提示。若进程异常崩溃，操作系统会自动释放锁句柄，不会留下永久死锁。
- **全流程加锁、跨安装共享事务声明与临时文件隔离**：备份、汉化、还原、便携目录复制、崩溃恢复以及共享配置冲突清理均须先持锁再操作（其中共享配置冲突清理同样纳入写前日志事务）；涉及多个安装实例共用配置文件（如 Codex `config.toml`）时，在共享配置协调目录写入 `active-shared-tx.json` 关联当前事务，即使原进程崩溃导致操作系统释放锁，其他安装也能识别未恢复事务并立即拦截，直到原安装完成恢复；所有临时文件均附带事务编号命名（`<target>.cca.<tx_id>.tmp`、`<target>.cca.<tx_id>.prev`、`<target>.cca.<tx_id>.rb.tmp`），杜绝跨事务互踩。

## 事务状态机、锁内重读与可重入崩溃恢复

### 事务状态划分

- **未完成状态（启动发现与持锁重读时均会扫描这 4 种状态；只要存在任意一条，就持续阻止对该目录的一切新写入）**：
  - `PREPARING`：正在生成并校验候选文件，尚未改动线上目标文件；
  - `COMMITTING`：正在逐个执行原子替换；
  - `ROLLING_BACK`：正在执行崩溃回滚，支持中断后继续重试；
  - `RECOVERY_BLOCKED_EXTERNAL_CHANGE`：检测到目标文件被外部程序修改，已保留现场，等待人工确认处理。
- **终态（必须完整闭环：先写入终态、再按 `tx_id` 幂等补齐审计日志、最后清理临时文件）**：
  - `COMMITTED`（已提交）、`ROLLED_BACK`（已回滚）、`RESOLVED_MANUALLY`（已由人工确认解除受阻状态）。
  - WAL 以 `auditCommitted`、`tempCleaned`、`postCommitSynced` 记录收尾状态。业务引擎通过 `TxRequest::post_commit` 提供可选载荷和同步回调，载荷序列化为 `postCommitPayload`。仅 `COMMITTED` 且携带载荷的事务需要完成该回调。读取旧 WAL 时兼容 `postCommitPatchedHashes` 和 `backupStateSynced`。即使在写入终态后崩溃，下次持锁重读仍会幂等补齐适用的收尾步骤。
  - 收尾完成后，持锁将事务从 `tx/<tx_id>/` 原子移入同级的 `tx-archive/<tx_id>/`。发现待恢复事务只扫描热目录，按 ID 回读同时支持两处。创建事务前在锁内检查两处是否已占用该 ID。旧事务名 `archive` 仍按普通热目录条目发现和恢复。

### 单次操作前快照（`preimages`）与长期备份集（`BackupSet`）分离

- **长期备份集（`BackupSet`）**：保存某个客户端版本的初始基线，**只用于用户主动点击「一键还原」**。
- **单次操作前快照（`<shared>/<root_id>/tx/<tx_id>/preimages/`）**：每次事务在进入 `COMMITTING` 之前，为本次涉及的每个文件单独保存其操作前的原始内容（或记录 `existed: false` 表示原文件不存在）与哈希值 `expectedBeforeSha256`。
- **分离原因**：假如用户已安装汉化版 A，在更新到汉化版 B 的中途程序崩溃，崩溃回滚应当恢复到本次操作前的**汉化版 A**（`expectedBeforeSha256`），而不是退回到最原始的出厂备份集。这样无论在提交途中还是回滚途中再次崩溃，磁盘上的文件哈希始终只会落在 `{ expectedBeforeSha256, expectedAfterSha256 }`（或原不存在）范围内，恢复流程可反复重入，且绝不会把中途状态误判为外部篡改。

### 两阶段恢复流程与「锁内重读」原则

1. **阶段 A — 无锁只读发现（启动或界面展示，零磁盘写入）**：
   - 只读扫描 `<shared>/<root_id>/tx/` 目录，检查是否存在未完成状态或尚未完成审计/清理收尾的终态记录，仅用于界面提示和前置拦截，**绝不直接据此执行回滚**。
2. **阶段 B — 持锁重读、终态收尾与受控恢复（先拿锁、再重读、再安检、最后写盘）**：
   - ① 按统一顺序获取目标安装目录锁（若涉及共享配置如 Codex `config.toml`，同时获取共享配置目录锁）；
   - ② **持锁后重新从磁盘读取事务日志**，避免“实例 B 抢锁前看到实例 A 正在 `COMMITTING`，等 B 拿到锁时 A 已经成功提交，却被 B 误回滚”的竞态问题：
     - 如果重读发现已处于终态且收尾全部完成，直接放行；
     - 如果重读发现已处于终态但尚有未完成的备份状态同步、审计记录或临时文件清理，在不改动目标文件的前提下按 `tx_id` 幂等补齐收尾，随后放行；
     - 如果处于 `RECOVERY_BLOCKED_EXTERNAL_CHANGE`，持续拦截新写入并返回人工处理说明；
     - 如果仍处于 `PREPARING` / `COMMITTING` / `ROLLING_BACK`，继续进入受控恢复：
   - ③ 通过路径白名单复核日志中的所有路径，并通过进程检查确认目标客户端已完全退出；
   - ④ **校验磁盘现状与操作前快照**：
     - **`PREPARING` 分支**：逐个核对线上文件是否仍与 `expectedBeforeSha256` 一致（原不存在的文件是否仍不存在）。若全部匹配，**先将日志原子更新为 `ROLLED_BACK`**，再按 `tx_id` 写入恢复审计日志，最后清理临时文件与快照目录；若任意文件已被外部改动，**完整保留现场**，将事务更新为 `RECOVERY_BLOCKED_EXTERNAL_CHANGE` 并持续阻止新写入。
     - **`COMMITTING` / `ROLLING_BACK` 分支**：逐个核对线上文件哈希是否属于 `{ expectedBeforeSha256, expectedAfterSha256 }`（或原不存在），同时核对 `preimages/` 自身哈希是否与 `expectedBeforeSha256` 一致。只要有任意一项不符，立即中止恢复、保留现场并持久化标记为 `RECOVERY_BLOCKED_EXTERNAL_CHANGE`。
   - ⑤ **执行可重入回滚**（针对校验通过的 `COMMITTING` / `ROLLING_BACK` 分支）：
     1. 先将日志持久化标记为 `ROLLING_BACK`；
     2. 逐个将操作前快照通过 `.cca.<tx_id>.rb.tmp` 校验后原子替换回原路径（原本不存在的新建文件则删除）；
     3. 复核全部目标文件与 `expectedBeforeSha256`（或不存在状态）完全一致；
     4. 先将 `ROLLED_BACK` 终态原子写入日志；
     5. 按 `tx_id` 幂等写入恢复审计记录并置 `auditCommitted = true`；
     6. 清理本次事务的临时文件与快照目录，置 `tempCleaned = true`，释放锁。

## 正常汉化与还原事务流程

```mermaid
sequenceDiagram
    participant UI as 桌面界面
    participant COORD as OperationCoordinator
    participant LOCK as 跨进程独占锁
    participant JRN as 事务日志 (WAL)
    participant BAK as BackupSet 与操作前快照
    participant FS as 校验后原子替换
    participant AUD as JSONL 审计账本

    UI->>COORD: 发起汉化或还原请求
    COORD->>LOCK: 1. 按统一顺序获取安装锁与共享配置锁
    COORD->>JRN: 2. 锁内重读日志（有未完成事务则拦截并引导恢复）
    COORD->>COORD: 3. 路径白名单与目标进程退出检查
    COORD->>BAK: 4. 执行七种基线状态分类
    alt UnknownModified / UpgradeIncomplete / UnverifiedVersionChange
        COORD->>AUD: 记录拒绝操作审计日志（不改动文件，保留旧备份）
        COORD->>LOCK: 释放锁并返回原因说明
    else 允许继续操作
        COORD->>BAK: 5. 创建或复用长期 BackupSet，记录本次操作前哈希
        COORD->>JRN: 6. 写入 PREPARING 日志（含 tx_id 与操作前哈希）
        COORD->>FS: 7. 流式保存并核对操作前快照，暂存候选文件并校验 SHA-256
        alt 候选校验失败或存在补丁歧义
            COORD->>JRN: 先写入 ROLLED_BACK 终态
            COORD->>AUD: 幂等写入失败审计记录
            COORD->>FS: 清理本次临时文件与快照（原文件零改动）
        else 候选校验全部通过
            COORD->>JRN: 8. 更新日志为 COMMITTING
            COORD->>FS: 9. 逐文件执行原子替换（含 Windows 防杀软退避重试）
            COORD->>FS: 10. 复核全部目标文件最终 SHA-256
            COORD->>JRN: 11. 先写入 COMMITTED 终态
            COORD->>AUD: 12. 同步备份集状态并幂等写入前后 SHA-256 审计记录
            COORD->>FS: 13. 清理本次临时文件与快照，归档终态日志
        end
        COORD->>LOCK: 释放独占锁
    end
```

## 版本绑定备份集与七种安装基线状态

系统按安装实例和构建指纹维护长期备份集（`BackupSet`）及清单 `backup-manifest.json`，记录基线来源（`baselineProvenance`）、客户端版本号、核心文件初始 SHA-256、`app.asar` 文件头哈希、`unpacked` 目录摘要以及最近一次汉化后的文件哈希。

设计的核心原则是**诚实区分“已验证官方原版”与“已记录本机初始状态”**，绝不对无法核验官方签名的目录虚假承诺“可还原为官方原版”：

| 基线状态 | 判定条件 | 备份承诺与允许操作 |
|---|---|---|
| **`VerifiedOfficialBaseline`** | 首次建档，或与已有官方来源备份集指纹一致，且满足：① 版本号、ASAR 与 `unpacked` 完整；② 可执行文件内嵌哈希（或 macOS `Info.plist`）匹配当前 ASAR 文件头且无补丁痕迹；③ **通过系统官方代码签名校验**（Windows Authenticode / macOS `codesign`）。 | 标注为**「已验证官方原版」**；允许汉化、还原及还原后再次汉化，承诺可无损还原为官方原版。 |
| **`RecordedLocalInitialBaseline`** | ① 首次建档时内部结构完整、版本有效、内嵌哈希匹配且无补丁痕迹，但未具备或未通过官方代码签名校验；**或** ② 还原后与已有本机初始备份集指纹完全一致。 | 沿用原来源标记，标注为**「已记录本机初始状态（未验证官方来源）」**；允许汉化与还原后再次汉化，明确仅承诺还原至首次操作前的本机状态。 |
| **`PatchedByCca`** | 全部核心文件与当前活动备份集记录的最近一次汉化哈希一致，且 `unpacked` 目录摘要未变化。 | 允许幂等重新汉化（不覆盖原备份集和首次语言撤销基线；崩溃回滚回到本次操作前快照）或一键还原至对应备份集。 |
| **`VerifiedUpstreamUpgrade`** | **同时满足 4 项条件**：① 版本号与旧备份集不同；② ASAR 与 `unpacked` 完整；③ 可执行文件内嵌哈希匹配且无补丁痕迹；④ **系统官方代码签名校验通过**。 | 封存旧版备份集（禁止再用于还原新版本），为新版本建立官方来源的新备份集。 |
| **`UnverifiedVersionChange`** | 版本号与旧备份集不同且内部结构完整、无补丁痕迹，但**官方代码签名校验失败或不可用**。 | **绝不归入官方升级**：默认保留旧备份集不变，拦截自动汉化与盲目还原；只有在用户显式确认接纳新版本后，才为新版本建立标注为 `RecordedLocalInitialBaseline` 的新备份集。 |
| **`UpgradeIncomplete`** | ASAR 文件头哈希与可执行文件内嵌哈希不一致、`unpacked` 缺文件或存在残缺更新产物。 | 拒绝汉化、拒绝还原、拒绝建立新基线；提示用户等待客户端更新完成或重新安装。 |
| **`UnknownModified`** | 既不匹配原基线也不匹配最近汉化哈希，且不符合上述合法版本变化条件（例如已被第三方工具改写或文件损坏）。 | 默认拒绝自动建立基线与盲目还原，引导用户恢复干净安装，绝不将异常文件当作原版备份。 |

- **原子还原要求**：用户点击「一键还原」时同样走上述完整事务流程——先保存本次操作前快照，再校验活动备份集的版本兼容性和备份文件自身的 SHA-256，随后复制到 `.cca.<tx_id>.tmp` 校验并原子替换，**绝不使用普通文件拷贝直接覆盖线上文件**。

### 暂存签名与备份留存

工作台在已登记的目标上取得 `GuardedMutationSession`，持有目标锁和退出保护。需要重签的 bundle 先在隔离副本应用 ASAR、Info.plist 和 Electron Framework 摘要更新，随后由 `PreCommitBundleSigner` 签名并验签。WAL 使用签名后的最终文件计算目标哈希。签名失败或取消发生在 Preparing；进入 Committing 后由 WAL 完成提交或恢复。Apple Silicon 的系统签名及首次建立签名布局由 M4 真机验收。

可审计清理在安装锁内保留活跃备份和最近一份归档。清理入口先检查未决事务和目录发布标记；删除更早归档时记录待清理状态，审计与清理可以在中断后重试。

## 审计分段索引与扫描缓存

审计写入在原有稳定锁内进行。每段索引按文件身份、长度、修改和变更时间判断能否复用。事务指纹只指向候选行偏移，仍以实际行内的事务、安装和动作判断重复。普通事件可多次追加。命中活动段后仍检查历史段，避免漏掉跨段的旧逐文件回滚记录。缺少索引、轮转、身份无法确认或内容改变时走完整扫描。审计清除仍保留防重放水位。

扫描结果只为展示提供摘要。Windows 沿用 DPAPI，macOS 和 Linux 通过独立的 0600 密钥和 ChaCha20-Poly1305 保存。普通扫描和预览只读取，用户主动保存扫描摘要时才刷新持久缓存。归档内的分块记录和 `unpacked` 目录树使用独立的失效条件。变更安装、还原、签名及备份核验仍从现场文件计算。

## 需要保留的清理证据

删除回退快照时，先写删除意图，再按事务、目标、配置根及密文摘要核对实际审计记录。即使幂等追加成功，已有事件也必须匹配本次授权才能退役密钥。密钥已删除但回执丢失时，从同一把锁下的完整分段账本查询审批，不依赖界面最近 500 行。正在结算的删除、原生交接、备份准备、GC 与签名备份工作会阻止清空审计。

深度清理和受管卸载共用备份工作检查。直接移除所选应用本体时，先确认本体删除成功，再清理后续层级。清洗或删除敏感文件前，先建立可验证的恢复副本，按其摘要复核当前文件。发现外部变化时保留新文件。
