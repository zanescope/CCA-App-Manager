# 三端兼容规则的离线签发与远端同步

[架构设计](../ARCHITECTURE.md) · [验证与交付标准](../TESTING.md) · [安装生命周期](lifecycle.md) · [客户端适配与词库](localization.md)

`CCA-App-Manager` 通过编译期固化的同步地址与 Ed25519 验签公钥，拉取并校验离线签名的兼容清单（`compatibility.json`）。发行方无需重发管理器安装包，即可远端熔断特定客户端构建的汉化或插件写入、提高最低管理器版本要求、标记已实测构建，或同步更新软件目录与三地离线词库摘要。

> [!IMPORTANT]
> **远端兼容源的能力边界**：签名清单仅用于开关和调度本机已内置的适配能力，**绝不下发或执行任何外部解析脚本、插件二进制或新公钥**——新增 AST 解析算法、更新原生插件模块或轮换信任公钥，均须通过发布新版管理器构建完成。

## 本地识别与恢复机制

### 五步准入与兼容性裁决流程

1. **绑定物理副本与系统原生平台**：按客户端类型、当前选中的物理安装根目录、操作系统原生架构及主包 `app.asar` 内部应用版本号进行匹配。其中 `platform` 统一取 [host_platform](../../crates/workbench/src/installer_trust.rs) 识别的操作系统原生架构（Windows ARM64 上运行的 x64 WOW64 进程、macOS Apple Silicon 上通过 Rosetta 运行的进程均按原生 `arm64` 匹配规则；进程内原生插件在部署前会额外独立核验宿主二进制真实 ABI）。对于 Windows Codex，特定 MSIX 四段包版本证据**仅可叠加额外限制**，不能单独授予 `verified` 状态、充当应用版本区间或触发插件修订升级；即使无法提取版本号，所有可能命中的负面禁令仍会照常求值。
2. **还原原件摘要进行规则匹配**：仅当同客户端、同版本的活动备份集（`BackupSet`）中记录的「上次提交后归档摘要」与当前现网文件一致时，才取备份集中保存的**原版（`Stock`）归档摘要**去匹配兼容规则（主包与副包各自独立核对）；若无匹配的已提交备份证据，则直接按当前磁盘文件摘要匹配。
3. **全命中规则单调否决合并（取交集）**：对命中当前副本的全部规则执行**单调否决求交集**——`localization` 与 `plugin` 任一命中规则设为 `false` 即全局否决（即便另有更具体的精确版本或双摘要规则设为允许也无法解禁）；`minimumManagerVersion`（Rust `minimum_manager_version`）与 `pluginRevision`（Rust `plugin_revision`）分别取所有命中规则中的**最大值**。当本机管理器版本低于 `minimumManagerVersion` 时，汉化与插件写入一律暂停，但用户仍可正常执行一键还原或卸载已有插件。若要解除既有否决，发行方必须签发更高 `revision` 的完整新清单显式撤回或收窄对应限制。
4. **按具体程度读取正向 `verified` 范围**：在未被否决的前提下，按「副包摘要 → 主包摘要 → 精确版本 → 版本区间 → 平台」的具体程度排序，从最具体的一条命中规则读取 `verified` 标记（仅代表发行方已完成该构建的实测验证）。签发 macOS `verified` 规则必须明确指定平台与主包摘要，双归档客户端（Claude）还必须同时匹配副包摘要；未限定 `platform` 的跨平台负面禁令全局生效。
5. **执行本地零副作用预探测（Dry-Run Probe）**：
   - **`L0`（已验签全量通过）**：处于有效期内的签名快照精确覆盖全部目标归档，且本机结构与安全检查全部通过；
   - **`L1`（结构试探完整通过）**：核心入口、完整性槽与全部可选增强项均通过本地语义 AST 预探测；
   - **`L2`（降级可用）**：必改核心入口唯一命中且安全护栏通过，但部分可选增强项失配或被伴生 `.jsc` 遮蔽——自动原子跳过该增强组并在界面展示跳过明细；
   - **暂停写入（Fail-Closed）**：核心入口缺失或歧义、找不到可同步的完整性摘要槽、二进制 ABI 或签名不满足要求时立即中止，保持目标目录零写盘。未命中任何远端规则的未知新版构建同样须完整通过上述本地预探测。详见[规则合并](../../crates/workbench/src/compatibility_feed.rs)、[本地策略](../../crates/workbench/src/compatibility/policy.rs)与[预探测实现](../../crates/workbench/src/compatibility/probe.rs)。

> **求值示例**：假设全局规则暂停了 Claude 插件（`plugin: false`），某版本区间规则要求 `minimumManagerVersion: "0.1.0"`，而某精确构建规则声明了 `verified: true` 与 `pluginRevision: 3`——合并后该构建**依然禁止安装插件**；在满足管理器版本 `>= 0.1.0` 且本地预探测通过时，汉化可单独正常执行。

### 用户意图、自定义词库快照与单事务组合恢复

- **按物理实例与原始渠道字节隔离意图**：用户偏好保存在 `client-compatibility/<渠道状态标识>/<app>-<root_id>.json`。派生渠道目录哈希时严格保留 `flavor_id` **原始字节**；Windows Claude Squirrel 同一父目录下的版本目录 `app-X.Y.Z` 自动延续同一份偏好，只读商店目录与可写便携副本彼此独立；偏好记录不存在时，只读扫描绝不会猜测默认语种落盘。
- **自定义词库编译快照与 `8 KiB` 意图上限**：用户导入并确认外部自定义词库后，管理器将通过质检并完成地区处理的词库原子缓存至 `<SharedStateRoot>/custom-packs/<app>-<sha256>.json`；`Intent` 文件仅记录词库摘要、语种、品牌标题与配置开关（写入前强制校验序列化总大小 `< 8192` 字节，不保存原始导入路径，也不落盘每次动态预探测跳过的增强项）。自动恢复时会重新核验快照摘要、客户端、地区与词库质量；若自定义记录缺少缓存快照或快照损坏，管理器保留原偏好并弹窗提供**「重新选择自定义词库目录」或「切换为内置词库」**双选项（可独立恢复的插件不受阻塞，照常恢复），详见[语言快照读写](../../crates/workbench/src/compatibility/language.rs)。
- **只读预检零写盘与自动恢复前置门控**：只读扫描与预探测会联合校验安装路径、版本号、主副归档、外置 `unpacked` 目录树、插件配置、词库摘要及兼容源状态；其间 JS 跨模块分析**仅查询已有磁盘缓存并更新有界内存 LRU**，只有用户确认执行的补丁写操作才允许持久化分析缓存。开启自动恢复后，仅同时具备「可信基线 + 可核验原件备份 + 已存启用意图」的副本才会进入写入阶段；客户端仍在运行、存在未结算 WAL、系统签名验证器暂不可用或现场文件已漂移时，自动恢复会自动推迟或中止。
- **`AsarOverlay` 单事务叠层与三态归档提交**：同时恢复汉化与配置插件时，[ClientDriver](../../crates/workbench/src/coordinator/composition.rs) 以校验通过的原版（`Stock`）为底包构建内存 `AsarOverlay`，先叠加语言层，再在其输出视图上叠加插件层；随后主包与副包各自独立决策执行 **`KeepLive`（与现网一致，零重写）**、**`RestoreExactStock`（原样退回原版，如关闭 Claude 汉化仅留主包插件时还原 `ion-dist.asar`）** 或 **`RepackStock`（从原版单次流式重打包）**。归档替换与 PE / Mach-O / `Info.plist` 完整性槽同步在同一笔 WAL 事务内原子提交（崩溃回滚预像 `preimages/` 始终绑定变更前的现网文件）。当汉化与插件仅有一项兼容且获授权时，只单独提交兼容项并完整保留另一项的用户原始偏好。
- **重装与回退后的启动确认衔接**：执行同版重装或历史版本受控回退后，须先完成[安装后的健康启动确认](lifecycle.md)；确认通过后管理器重新核对实际版本、物理安装根、基线与用户偏好，并按实际生效的归档层更新收据。自动恢复全程不会强关运行中的客户端，也不会静默接纳未经核实的本机初始基线。

## 快照生命周期、资产落盘与防回拨时间校准

兼容源本地缓存位于 `<SharedStateRoot>/compatibility-<渠道缓存标识>`（默认渠道使用固定 `cacheId`，独立密钥渠道按公钥字节与原始 `flavorId` 隔离）。每次读取均重新验签（仅含 `active.json` 的目录同样可派生序号下界保护，且只读扫描与预览绝不改写磁盘文件），详见[缓存与过期锁存实现](../../crates/workbench/src/compatibility_feed/retention.rs)。

| 快照状态 | 磁盘已持久化证据 | 允许生效的能力边界 |
|---|---|---|
| **已激活（`Fresh`）** | `active.json` 与 `veto_floor.json` 指向同一已验签 `revision`，且当前处于有效期内 | 完整启用当前规则、软件目录引用与该批签名词库；后台自动恢复在满足本机准入条件时正常放行 |
| **等待附属词库（`PendingAssets`，字段 `pendingAssets`）** | 新清单验签通过后已先行写入 `veto_floor.json`；`active.json` 仍指向上一批可用快照（首次同步时可为空） | **立即合并执行新旧两批负面禁令与最高最低管理器版本要求**；继续保留上一批已校验词库，暂停自动恢复与新快照的正向 `verified` 放行 |
| **已过期（`Expired`）** | `expired_latch` 已持久化锁存当前观察到过期的 `revision`（可与 `PendingAssets` 同时存在） | **永久保留已验签负面否决、最低管理器版本要求与上一批完整本地词库**；撤回正向 `verified` 自动放行、远端插件修订升级提示及过期软件目录引用，暂停后台静默恢复 |
| **校验失败** | 本地签名、序号下界或资产载荷校验不通过 | 立即暂停关联写入并提示重新同步；绝不依据未通过验签的数据解除任何既有禁令 |

### 三步原子同步与发布顺序

1. **先落盘否决下界（`veto_floor.json`）**：在跨进程文件锁内依次校验 Ed25519 签名、渠道 `flavorId`、Schema 版本、有效期与单调递增 `revision`（严格拒绝低于已知下界的旧序号，以及同序号但字节不同的篡改载荷）。校验通过后**第一时间原子写入 `veto_floor.json`**，确保即便后续词库下载因断网失败，紧急熔断禁令也已持久生效。
2. **按摘要隔离校验词库资产（`packs-<manifestSha256>`）**：当清单包含词库引用时，在独立目录 `packs-<hash>` 下逐一校验词库清单与每份词库文件的字节摘要、元数据及质量门禁。若主清单请求临时断网，允许复用本地已验签且未过期的待完成清单续取缺失词库；若下载耗时跨越了清单 `expiresAt`，则自动阻止激活为 `Fresh`。
3. **资源齐备后切换活动指针（`active.json`）**：全部词库核验落盘后原子替换 `active.json`，并按「当前活动 + 上一份可用备份」保留策略清理更早的词库目录。软件安装目录（`catalog.json`）由安装模块按 `catalogUrl` 与 `catalogSha256` 按需拉取校验。

### 防时钟回拨锁存与可自愈时间校准

- **按代次单向锁存过期状态**：只读检查可即时报告过期；同步流程或显式过期观测会在锁内将该 `revision` 记入 `expired_latch`——一旦锁存，即便用户手动将系统时钟往回调拨或重下同一序号清单，该代快照也绝不会复活为有效状态。
- **高版本快照时间自愈校准**：拉取到更高 `revision` 的合法新清单时重新评估时间基线。仅**无重定向的公网直连 HTTPS 响应**可提供可信 `Date` 头样本（镜像代理跳转与本机回环响应一律不参与时间校准）。若本机系统时钟曾被短暂调快导致误越过新清单有效期，在结合此前可信时间观测佐证后可安全向后校准时间基线（保留真实流逝时长），避免用户修正系统日期后仍被错误的未来时间永久锁死。
- **过期状态下的一次性手动确认恢复**：当用户开启了自动恢复、本地仍持有完整已验签快照与词库证据但快照已过期时，顶部横幅提供**一次性手动确认恢复**入口。该确认精确绑定「当前否决下界序号 + 已发布快照序号 + 词库摘要」（任一变化均须重新确认），执行时依然严格遵守全部负面禁令与本地四道安全护栏，且不会篡改渠道过期状态或用户原始偏好。

## 官方 GitHub 兼容源预检与发布流水线

默认构建在编译期从 [default.json](../../compatibility/default.json) 嵌入官方兼容源地址（[compatibility.json](https://raw.githubusercontent.com/zanescope/CCA-App-Manager/compatibility-feed/compatibility.json)）与 Ed25519 公钥；定制发行版需配置自有同步地址与独立验签公钥（将地址与公钥同时置为空字符串即可编译纯离线版）。默认渠道使用 [policy.json](../../compatibility/policy.json) 定义的 `"default"` 标识、目录摘要（`stateId` / `cacheId`）及可选前序载荷链校验字段 `previousPayloadSha256`（仅内置公钥与默认渠道可用，先验 Ed25519 原始签名再校验载荷摘要链）。

- **输入与换行规范**：在主分支更新 [policy.json](../../compatibility/policy.json) 或提交重新编译的九份词库及 `manifest.json`（仅在完成实包验证后才可标记 `verified: true`）；所有纳入摘要计算的文件必须保持 **LF 换行**。
- **双触发定时预检**：[publish-compatibility.yml](https://github.com/zanescope/CCA-App-Manager/actions/workflows/publish-compatibility.yml) 在兼容策略、签名脚本、工作流或词库合入主分支时触发，并每 6 小时定时巡检[上游镜像目录](https://github.com/zanescope/cca-app-mirror/blob/main/catalog/catalog.json)（仅接受发布端白名单允许的镜像源；目录时间戳倒退、签名无效、词库缺失或摘要不符均立即中止）。
- **只读预检门控（`CCA_COMPATIBILITY_PUBLISH`）**：当仓库变量 `CCA_COMPATIBILITY_PUBLISH` 未设置、为 `paused` 或为其他非 `enabled` 值时，工作流**仅运行只读预检**（核验密钥、线上快照与全部资产并试算下一序号，手动触发与 `renew` 均不可绕过）。仅按 [AGENTS.md](../../AGENTS.md) 获得明确授权并将变量设为 `enabled` 且预检全绿后，才会向数据分支执行快进提交。
- **120 天有效期与续期规则**：每批签名有效期为 **120 天**；输入未变且剩余有效期 `> 30 天` 时仅复验线上已发布内容，需提前续期可在 Actions 手动勾选 `renew` 分配新 `revision` 签发。严禁强制重置数据分支、删除历史序号目录或回退分支指针。
- **私钥隔离与发布后回读核验**：GitHub Actions `signed-compatibility` 环境仅向主分支的离线密钥自检（一次性随机挑战，不打印任何签名值）与离线签发两步注入 `CCA_COMPATIBILITY_PKCS8`（Base64 编码的 Ed25519 PKCS#8 DER），严禁将私钥写入代码库、普通变量或日志。发布完成后工作流自动从公网 URL 回读逐项校验（GitHub Raw CDN 节点可能存在约 5 分钟缓存延迟，已收到高序号快照的客户端会自动拒绝旧序号回包；如需回滚策略，请修正输入后以更高 `revision` 重新签发）。

## 为定制发行版配置独立签名源

> [!NOTE]
> 启用远端发布开关、签发正式快照或写入发布分支前，须按 [AGENTS.md](../../AGENTS.md) 单独征得确认（与管理器本体发布分开确认）。

准备一个公网只读 HTTPS 静态站点及渠道专属的 Ed25519 密钥对（私钥保存在仓库外的受控签发机并收紧文件权限，`keygen` 遇到同名文件会自动拒绝覆盖）：

```powershell
$env:CCA_COMPATIBILITY_PRIVATE_KEY_FILE = Join-Path $HOME 'cca-example-signing.pem'
$env:CCA_COMPATIBILITY_PUBLIC_KEY = node scripts/sign-compatibility.mjs keygen $env:CCA_COMPATIBILITY_PRIVATE_KEY_FILE
$env:CCA_COMPATIBILITY_PUBLIC_KEY
```

随后在构建管理器时，配合[定制构建配置](connections.md)的 `CCA_FLAVOR_CONFIG` 传入同步地址与上一步生成的 64 位十六进制公钥（编译管理器无需接触私钥）：

```powershell
$env:CCA_FLAVOR_CONFIG = Join-Path $HOME 'flavor.json'
$env:CCA_COMPATIBILITY_URL = 'https://updates.example.org/example/compatibility.json'
$env:CCA_COMPATIBILITY_PUBLIC_KEY = '<替换为 64 位十六进制公钥>'
npm run tauri:build
```

源站 `CCA_COMPATIBILITY_URL` 必须支持无重定向公网 HTTPS 直连，且 URL 中不得包含用户信息、查询参数或 `#` 片段（定制构建未配置这两个编译变量时自动退回内置离线规则，零兼容源网络请求）。

## 适配规则清单格式（`release.json`）

以下为签发工具的输入模板（签发脚本会自动读取随附的 `catalog.json` 与词库 `manifest.json` 填入对应 `Sha256` 字段；每次签发——包括单纯续期或撤回规则——都必须递增 `revision`，且 `flavorId` 必须与目标定制构建完全一致）：

```json
{
  "schemaVersion": 1,
  "flavorId": "example",
  "revision": 7,
  "expiresAt": "2027-12-01T00:00:00Z",
  "managerUrl": "https://updates.example.org/example/releases",
  "catalogUrl": "https://updates.example.org/example/7/catalog.json",
  "manifestUrl": "https://updates.example.org/example/7/packs/manifest.json",
  "rules": [
    { "app": "codex", "version": "26.1212.32238", "verified": true },
    { "app": "claude", "minVersion": "19.0.0-beta.2", "maxVersion": "19.9903.1", "pluginRevision": 2 },
    { "app": "antigravity", "version": "2.41.0", "plugin": false },
    { "app": "antigravity", "version": "2.42.0", "minimumManagerVersion": "0.2.0" }
  ]
}
```

| 字段 | 约束与求值语义 |
|---|---|
| `schemaVersion` / `flavorId` / `revision` | `schemaVersion` 固定为 `1`；`flavorId` 须精确匹配渠道标识；`revision` 为 `> 0` 的 `u32` 单调递增序号，同序号签名载荷必须逐字节一致 |
| `expiresAt` | 带时区的 RFC 3339 时间戳；到期后按 `revision` 锁存，继续保留全部负面禁令与本地已验证词库 |
| `managerUrl` | 可选的公网 HTTPS 管理器下载/发布页，仅在用户主动点击升级提示时经当前渠道规则校验后打开 |
| `catalogUrl` / `catalogSha256` | 成对提供的软件安装目录地址与原始字节 SHA-256；实际下载安装包时仍独立校验包大小、SHA-256 与官方发布者签名 |
| `manifestUrl` / `manifestSha256` | 成对提供的远端词库清单地址与原始字节 SHA-256；清单引用的各端词库须同源并逐文件核验 |
| `rules[].app` / `platform` | `app` 取 `codex`、`claude` 或 `antigravity`；可选 `platform` 取 `windows-x64`、`windows-arm64`、`macos-x64`、`macos-arm64`、`linux-x64`、`linux-arm64`（省略 `platform` 表示跨平台生效） |
| `version` | 精确客户端版本号（按共享语义版本比较器判等），与 `minVersion` / `maxVersion` 互斥 |
| `minVersion` / `maxVersion` | 闭区间应用版本范围（可单设下限或上限，要求 `minVersion <= maxVersion`） |
| `asarSha256` / `secondaryAsarSha256` | 原版主包与副包的 64 位小写十六进制 SHA-256（`secondaryAsarSha256` 仅适用于 Claude 且须同时声明 `asarSha256`）；同一规则内声明的版本、平台与摘要条件须同时满足 |
| `localization` / `plugin` | 布尔开关，缺省为 `true`；对所有命中规则逐项取交集（任一 `false` 即否决） |
| `verified` | 缺省为 `false`；设为 `true` 时须提供精确 `version` 或 `asarSha256`（macOS `verified` 规则须含 `asarSha256`，Claude 还须含 `secondaryAsarSha256`） |
| `pluginRevision` | 正整数（缺省按 `1` 处理），所有命中规则取最大值，用于提示已装低修订号插件的客户端执行更新（不包含任何可执行代码） |
| `minimumManagerVersion` | 所有命中规则取最高版本；本机管理器低于该版本时自动暂停汉化与插件写入 |

- **统一版本号比较规则**：版本字符串最长 64 字符，支持可选 `v`/`V` 前缀、1–4 段十进制整数、`-beta.2` / `-rc.1` 等预发布标签及 `+build.7` 构建元数据。数字段按数值大小比较，预发布版早于同号正式版，尾随零段与 `+build` 元数据不影响排序（例如 `v2.4.0-beta.2 < 2.4.0-rc.1 < 2.4.0`，且 `2.4.0+build.7 == 2.4`），Rust 端与签发脚本共用同一规范（见 [client_version.rs](../../crates/foundation/binary-inspect/src/client_version.rs) 与 [sign-compatibility.mjs](../../scripts/sign-compatibility.mjs)）。
- **规则唯一性校验**：每条规则的选择器元组 `(app, platform, version/range, asarSha256, secondaryAsarSha256)` 不得重复（重复即整批拒签），不同粒度的规则允许正常重叠；如需清空全部规则，须在更高 `revision` 中显式签发 `rules: []` 并完成激活。

## 一键暂存与静态目录发布

当同步地址以固定的 `/compatibility.json` 结尾时，可在 `release.json` 中省略 `catalogUrl` 与 `manifestUrl`，由 `compatibility:stage` 按固定根地址与 `revision` 自动推导目录布局（首次签发可省略 `--previous`，后续签发传入上一版线上 `compatibility.json` 以强制校验渠道一致性与序号递增）：

```powershell
$env:CCA_COMPATIBILITY_PRIVATE_KEY_FILE = Join-Path $HOME 'cca-example-signing.pem'
npm run i18n:remote -- --out target/packs
node scripts/generate-catalog-manifest.mjs catalog-input.json target/catalog.json
npm run compatibility:stage -- release.json target/public-7 --previous target/public-6/compatibility.json --catalog target/catalog.json --manifest target/packs/manifest.json
node scripts/sign-compatibility.mjs verify target/public-7/compatibility.json
```

若仅调整兼容规则而不改动软件目录或词库，可在 `release.json` 中原样保留上一批不可变资源的 URL 与 SHA-256；若需下线某类附属清单，则在新 `revision` 中同时移除对应的 URL 与摘要并省略命令行参数。暂存脚本全程离线运行，自动拦截路径穿越、符号链接、重复语种及超限文件，并输出到全新目录（拒绝覆盖既有目录）：

```text
target/public-7/
  compatibility.json
  7/
    catalog.json
    packs/
      manifest.json
      ...（清单列出的各客户端地区词库文件）
```

部署时仅将该目录下的生成物增量上传至静态服务器（保留历史序号子目录不删；输出物不含私钥、输入草稿或商业安装包本体）。

## 独立手动签发与上线核对步骤

也可分别调用 [generate-catalog-manifest.mjs](../../scripts/generate-catalog-manifest.mjs)、[build-remote-i18n-packs.mjs](../../scripts/build-remote-i18n-packs.mjs) 与 `sign-compatibility.mjs` 独立签发：

```powershell
$env:CCA_COMPATIBILITY_PRIVATE_KEY_FILE = Join-Path $HOME 'cca-example-signing.pem'
node scripts/sign-compatibility.mjs sign release.json compatibility.json --catalog catalog.json --manifest packs/manifest.json
node scripts/sign-compatibility.mjs verify compatibility.json
```

签名原文格式固定为 `"CCA compatibility feed v1\n" + payload_raw_utf8`，输出 JSON 仅含 `payload` 与十六进制 `signature` 两项，整文件体积上限为 **256 KiB**。上线时按以下顺序操作：

1. **先传不可变资产**：将安装包上传至 `catalog.json` 声明的 HTTPS 地址，再将词库与 `catalog.json`、`manifest.json` 上传至按 `revision` 隔离的只读目录（保持原始字节与文件名不变）。
2. **最后更新入口清单**：核对线上附属清单摘要无误后，最后覆盖固定地址的 `compatibility.json`（建议为该入口文件配置较短的 CDN 缓存 TTL）。
3. **客户端实测验签**：使用同渠道管理器点击「立即同步」，核对展示的序号、到期时间与三端兼容状态（如需回滚，将目标策略以更高 `revision` 重新签发即可）。
4. **到期前平滑续签与版本隔离**：在 `expiresAt` 到期前签发下一版；需要引入不兼容的新 Schema 或轮换公钥时，保留原地址继续服务存量 `schemaVersion: 1` 构建，并为新构建配置独立的新同步地址。

## 轮询节流、失败回退与隐私边界

- **前端轮询与退避节奏**：窗口可见期间每 **15 分钟**检查一次，切回前台设 **60 秒**冷却，每次完整扫描后也会触发复查；首次同步或处于 `PendingAssets` 时，前端按 `1 → 2 → 4 → 8 分钟` 指数退避安排重试，退出管理器后零后台轮询。
- **后端独立限频**：完整有效的快照在成功检查后 **6 小时**内直接复用；已有活动快照且无待续取词库时，失败重试间隔至少 **15 分钟**（尚无活动快照或处于 `PendingAssets` 时为 **60 秒**）；用户手动点击「立即同步」可随时绕过冷却立即联网。
- **离线与词库优先级保护**：关闭自动同步仍正常读取本地已验签缓存；已配置签名源但尚未取得首个可核验快照时，保留用户意图并暂停自动静默恢复。每次加载已激活词库前均复核完整性（损坏则要求重取）；手动导入词库、远端签名词库与内置离线词库按 `(客户端, 语言)` 独立择优，缺失或版本更低的手导入词库不会遮蔽更高版本的签名词库。
- **零遥测与本机安全底线**：拉取静态兼容清单全程不向服务端上传本机安装路径、客户端版本或账号信息；远端规则与摘要放行永远不能跳过本机的 AST 语法复验、备份核对、路径守卫、进程检查与代码签名门禁。

## 本地验证命令

```powershell
node --test scripts/test-compatibility.mjs
cargo test --locked -p workbench --lib -- compatibility pack_updates
cargo test --locked -p workbench --test plugin_compatibility -- --nocapture
# 在线拉取正式签名源到隔离临时目录，核验签名、目录、九份词库、篡改拦截与离线缓存
cargo test --locked -p workbench --lib github_signed_compatibility_roundtrip -- --ignored --nocapture --test-threads=1
```

- **跨代防回退在线复验**：将 `CCA_TEST_COMPATIBILITY_PREVIOUS_URL` 设为数据分支前一提交的完整 SHA Raw 清单地址、`CCA_TEST_COMPATIBILITY_REVISION` 设为期望的新序号后运行上述 `--ignored` 用例，可在临时目录完整验证「初始化 → 正式源升级 → 拒绝低序号真签名回退与伪造高序号覆盖」。
- **Windows 真包升级恢复校验**：在配置了签名渠道的构建中，将 `CCA_TEST_ANTIGRAVITY_STOCK` 与 `CCA_TEST_ANTIGRAVITY_UPGRADE` 指向两份原版安装根目录（后者内部版本更高），运行 `cargo test --locked -p cca-app-manager --test ipc_contract first_install::signed_upgrade -- --ignored --nocapture`，可在临时用户目录自动走完「断网首装 → 升级 → 联网同步 → 自动恢复 → 离线重启 → 手动还原」全链路。
- **原版 ASAR 零副作用预探测校验**：默认回归使用合成归档；设置 `CCA_TEST_CODEX_ASAR`、`CCA_TEST_CLAUDE_ASAR`、`CCA_TEST_ANTIGRAVITY_ASAR` 指向本机原版归档绝对路径后，测试会额外比对预探测前后原文件 SHA-256 100% 零变化。
