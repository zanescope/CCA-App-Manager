# 三端兼容规则的离线签发与远端同步

CCA-App-Manager 使用构建时确定的地址和公钥，读取带 Ed25519 签名的兼容清单。发布者可以暂停特定客户端构建的汉化或插件安装、声明最低管理器版本、标记已验证构建，或更新安装目录和词库的摘要。规则只能选择本机已有能力。新增解析算法、插件代码和信任公钥需要交付新的管理器构建。

## 本地识别与恢复

### 如何决定某项操作是否可用

1. **识别副本。** 按客户端、当前物理安装根、系统平台和主 ASAR 中的内部版本匹配。`platform` 使用 [host_platform](../../crates/workbench/src/installer_trust.rs) 报告的系统架构。Windows ARM64 上的 x64 仿真进程和 macOS Apple Silicon 上识别为 Rosetta 的进程均按原生 arm64 匹配。进程内插件另行核对宿主 ABI。Windows Codex 的特定 MSIX 包版本证据只能追加限制，不能授予已验证状态、当作应用版本区间或触发插件更新。版本证据缺失时，可能命中的禁令仍须检查。
2. **核对原始文件。** 仅当同一客户端、同一版本的活动备份中，某个归档的最后提交摘要与现网文件一致时，才用该归档的原件摘要匹配规则。主包和副包分别判断。没有相应证据时使用当前文件摘要。
3. **合并所有命中规则。** `localization` 与 `plugin` 分别取交集。任一规则关闭该功能，精确版本或双摘要规则也无法解禁。`minimumManagerVersion` 和 `pluginRevision` 分别取最高值，对应 Rust 的 `minimum_manager_version` 和 `plugin_revision`。管理器低于最低版本时两项写入都暂停，用户仍可还原和移除插件。要解除否决，发布者必须在更高序号的完整清单中撤销或缩小对应限制。
4. **判定验证证据。** 按是否给出副摘要、主摘要、精确版本、版本区间、平台依次比较具体程度，从最具体的命中规则读取 `verified`。它只描述发布者的验证范围。macOS 要求匹配明确的平台与主摘要，双包安装还要匹配副摘要。旧版未指定平台的禁令继续生效。
5. **运行本地预探测。** 有效签名快照精确覆盖全部归档且本地检查通过时可显示 `L0`。结构完整通过可显示 `L1`。跳过不兼容增强项时显示 `L2` 并列出明细。核心入口、完整性槽或签名等关键条件不满足时暂停写入。没有命中规则的未知构建也要经过本地检查。详见[规则合并](../../crates/workbench/src/compatibility_feed.rs)、[本地策略](../../crates/workbench/src/compatibility/policy.rs)和[预探测](../../crates/workbench/src/compatibility/probe.rs)。

例如，全局规则暂停 Claude 插件，版本区间要求管理器至少为 `1.0.0`，某个精确构建声明 `verified` 并要求插件修订号 3。该构建仍禁止安装插件。满足管理器版本和本地检查后，汉化可单独进行。

### 用户选择、词库和组合恢复

- `client-compatibility/<渠道状态标识>/<app>-<root_id>.json` 记录用户选择。定制渠道目录哈希保留 `flavor_id` 原始字节。Claude Squirrel 同一父目录下的数字 `app-X.Y.Z` 目录延续同一份选择。只读商店目录和可写便携副本分别判断。旧记录缺失时不会在扫描阶段猜测语言并写入。
- 用户确认使用外部词库后，管理器将已验证且按地区处理的词库序列化，原子保存到 `<SharedStateRoot>/custom-packs/<app>-<sha256>.json`。`Intent` 保存摘要、语种、品牌与配置选项，写入前限制为小于 8192 字节。原导入路径及每次跳过的增强项不写入该记录。恢复时重新核对摘要、客户端、地区和词库质量。旧记录没有快照或快照损坏时，保留选择，提示重新选择目录或显式切换内置词库。可独立恢复的插件仍可处理。[快照读写](../../crates/workbench/src/compatibility/language.rs)
- 只读检查会复核安装位置、版本、主副包及外部树、插件配置、词库与兼容状态。JS 分析只读取已有磁盘缓存并更新有界内存缓存。只有已确认的补丁操作才可保存分析结果。用户启用自动恢复后，只有具备可信基线、可核验原件和历史选择的副本才进入写入阶段。运行中、未结算事务、签名验证器暂不可用或文件变化都会使恢复推迟或停止。
- 同时恢复汉化和插件时，[ClientDriver](../../crates/workbench/src/coordinator/composition.rs) 从校验过的原件建立 `AsarOverlay`，先规划语言层，再在其结果上规划插件层。主副包各自选择 `KeepLive`、`RestoreExactStock` 或 `RepackStock`。每个需重包的归档最多重包一次，归档及关联的完整性变更由同一事务提交。事务预像绑定操作前的现网文件。仅一项兼容且获授权时可单独恢复，另一项偏好保留。Codex 侧栏要求完整的安装标记与匹配的已核验原件，未满足条件时禁止重写。
- 同版重装和受控回退须先完成[安装后的启动确认](lifecycle.md)。管理器重新核对版本、安装根、基线及选择，按实际生效的组件记录结果。自动恢复不会主动关闭客户端或采纳新的本机初始基线。

## 快照、资产与时间

缓存目录为 `<SharedStateRoot>/compatibility-<渠道缓存标识>`。默认渠道沿用历史 `cacheId`。独立密钥按公钥字节及原始发行标识隔离。读取时复验签名，旧版仅有 `active.json` 的缓存也能提供序号下限。扫描和预览不会为此迁移文件。[缓存与过期处理](../../crates/workbench/src/compatibility_feed/retention.rs)

| 状态 | 已持久化的证据 | 允许使用的内容 |
|---|---|---|
| 已激活 | `active.json` 和当前下限对应同一已验签序号，且仍在有效期内 | 当前规则、目录引用及完整词库。自动恢复还需满足本地准入条件 |
| 等待词库（`PendingAssets`，报告字段 `pendingAssets`） | 新清单先写入 `veto_floor.json`。`active.json` 仍指向上一批，首次同步时可能为空 | 合并新旧两批禁令和最低管理器版本。保留上次已验证词库，暂停自动恢复和正向验证授权 |
| 已过期 | `expired_latch` 记录已观察到过期的 `revision`。过期与等待资产可以同时发生 | 保留否决、最低管理器版本及上一批完整的本地词库。停用正向验证、插件升级提示所用的远端修订要求和过期目录引用。自动恢复暂停 |
| 校验失败 | 本地签名、下限或载荷无法核验 | 暂停相关写入并提示重新同步。不会根据未验证的内容解除禁令 |

### 发布顺序

1. 同步在跨进程锁内校验签名、渠道、格式、有效期和序号。拒绝低于已知下限的序号，以及同序号不同原始载荷。通过检查后先原子写入 `veto_floor.json`，其中保存签名原文和序号下限。词库下载中断后，禁令仍有效。
2. 存在词库引用时，以 `manifestSha256` 命名 `packs-<hash>`，核对清单及每个文件的摘要、内容和元数据。若主清单请求遇到网络故障，仍可用本地已验签且未过期的待完成清单重试获取资源。下载期间跨过有效期会阻止激活。
3. 资源全部可用后原子替换 `active.json`，再清理旧目录，保留当前和上一份词库。安装目录由安装流程按 `catalogUrl` 和 `catalogSha256` 另行取用。旧版本只记录单份活动清单，读取时仍保留其防回退作用。

### 时钟回拨与过期确认

- 纯读取可以报告过期。同步或显式的过期观察会在锁内把观察结果写入当前序号的 `expired_latch`。即使手动回拨系统时间或再次下载同一清单，该序号也不能重新取得有效状态。
- 新序号按当次时间重新评估。只有无跳转的公网 HTTPS 请求可提供 `Date` 样本。镜像转发和回环测试响应不能校准时间。同一序号沿用已有样本。系统时钟过快且已越过新清单有效期时，向后校准还需要此前可信观察支持。校准保留经过的时间，错误的未来时间不会成为跨序号的永久下限。
- 已开启自动恢复、仍有已发布快照且词库证据完整时，界面可提供一次性过期恢复确认。确认绑定下限序号、已发布序号及词库摘要。任一项变化都需重新确认。该操作仍执行禁令和本地检查，不会刷新渠道、重置过期状态或更改用户偏好。

## GitHub 兼容规则预检与同步

构建管理器时，默认从 [default.json](../../compatibility/default.json) 读取并嵌入公开地址和验签公钥。正式源为[签名兼容清单](https://raw.githubusercontent.com/zanescope/CCA-App-Manager/compatibility-feed/compatibility.json)。定制构建需单独配置验签公钥。显式设置编译变量可覆盖内置配置，将地址和公钥同时设置为空字符串可构建离线版。

默认渠道使用 [policy.json](../../compatibility/policy.json) 的 `default` 标识。原有 `stateId` 和 `cacheId` 是已安装设备的目录摘要，分别用于恢复偏好、CC Switch 导入选择和系统关联，以及签名缓存和版本下限。改名时保留这些目录，无需复制或重置用户数据。定制渠道和使用独立密钥的缓存继续单独存储。

切换期间先验证原始 Ed25519 签名，再比对 `previousPayloadSha256` 中 r1、r2 的原始载荷摘要。只有内置公钥和默认渠道可以使用这两份历史清单。缓存保留原始签名字节，已过期清单仍约束否决和防回退下限。即使规则和词库没有变化，切换标识也需要递增序号。只识别旧标识的管理器需要升级一次才能接收切换后的快照。

- 在主分支修改 [policy.json](../../compatibility/policy.json) 中的兼容选择，或者提交已重新编译的九份词库和清单。仅在完成对应构建验证后添加 `verified` 规则。文件内容按原始字节计算摘要，须保留 LF 换行。
- [同步工作流](https://github.com/zanescope/CCA-App-Manager/actions/workflows/publish-compatibility.yml) 在兼容配置、签名脚本、工作流或词库合入主分支后执行，也会每六小时检查 [安装目录](https://github.com/zanescope/cca-app-mirror/blob/main/catalog/catalog.json)。仅接收发布端许可的来源。目录时间回退、签名无效、词库缺失或摘要不一致都会中止发布。
- 仓库变量 `CCA_COMPATIBILITY_PUBLISH` 缺失、值为 `paused` 或其他未识别值时，仅执行只读预检。预检验证密钥、已有快照和全部资源，计算下一个序号。手动运行和 `renew` 均无法越过此开关。只有该变量等于 `enabled` 且预检通过，写入数据分支的任务才会运行。迁移上线须先取得明确确认。
- 签名有效期 120 天。输入不变且剩余有效期超过 30 天时只验收已发布内容。需要提前续期时，在 Actions 手动运行工作流并勾选 `renew`。发布会分配新序号，单次快进提交切换清单和全部资源。切勿重建数据分支、删除已签发的目录或回退分支指针。
- GitHub Actions 的 `signed-compatibility` 环境仅允许主分支使用密钥 `CCA_COMPATIBILITY_PKCS8`（Ed25519 PKCS#8 DER 的 Base64）。密钥只注入离线密钥校验及签名步骤。校验使用独立于清单格式的一次性随机挑战，不输出签名。禁止把私钥写入仓库、构建日志或普通变量。更新签名脚本及工作流前应审核差异。
- 发布后工作流从公开地址逐项校验。GitHub Raw 的地区缓存节点可能在约 5 分钟内继续返回上一个签名版本。管理器会保留可用的已签名快照，已经接收新版的设备拒绝旧序号。若线上内容不正确，恢复正确的策略、词库或镜像配置，再以更高序号签发。维护者应关注定时工作流运行情况和过期提示。

## 为定制构建配置独立签名源

以下命令说明独立渠道的准备流程。兼容数据迁移期间仅运行只读预检。启用平台写入、签发正式快照或写入 `compatibility-feed` 前，须按 [AGENTS.md](../../AGENTS.md) 另行取得明确确认。管理器发布单独确认。

准备一个只读的公网 HTTPS 静态文件地址和独立的 Ed25519 发行密钥。每个渠道单独保管密钥。以下 PowerShell 示例使用保存在仓库外的密钥文件。生成命令只运行一次，已存在的文件会被拒绝覆盖。

```powershell
$env:CCA_COMPATIBILITY_PRIVATE_KEY_FILE = Join-Path $HOME 'cca-example-signing.pem'
$env:CCA_COMPATIBILITY_PUBLIC_KEY = node scripts/sign-compatibility.mjs keygen $env:CCA_COMPATIBILITY_PRIVATE_KEY_FILE
$env:CCA_COMPATIBILITY_PUBLIC_KEY
```

公钥是 64 位十六进制字符串，保留在构建配置中。私钥仅放在签发端，限制文件访问权限，禁止提交到仓库、构建目录或上传到静态服务器。以下示例沿用[定制构建配置](connections.md)中的 `flavorId`，在构建端额外设置同步地址和公钥。

```powershell
$env:CCA_FLAVOR_CONFIG = Join-Path $HOME 'flavor.json'
$env:CCA_COMPATIBILITY_URL = 'https://updates.example.org/example/compatibility.json'
$env:CCA_COMPATIBILITY_PUBLIC_KEY = '<替换成上一步输出的公钥>'
npm run tauri:build
```

这两个变量在 Rust 编译时读取。定制构建未配置时使用内置规则，不产生兼容规则网络请求。源站直连须直接返回响应。支持镜像的 GitHub 资源按所选镜像的跳转白名单逐跳校验。不要附加用户信息、查询参数或片段。构建时不需要私钥。

## 为已发布管理器更新适配规则

以下 `release.json` 是签发工具的示例输入。工具根据随附的安装目录和词库清单补齐两份 SHA-256。发行前需改为对应的 `flavorId`、版本和验证结果。生产构建的发行标识必须与签名内容完全一致。每次发布都要提高 `revision`，包括单纯延长有效期或撤销规则。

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
    { "app": "antigravity", "version": "2.42.0", "minimumManagerVersion": "1.1.0" }
  ]
}
```

| 字段 | 约束和含义 |
| --- | --- |
| `schemaVersion`、`flavorId`、`revision` | 格式为 1，发行标识须匹配渠道。序号为大于零的 32 位无符号整数。同序号的签名载荷须逐字节一致 |
| `expiresAt` | 带时区的 RFC 3339 时间。到期后按序号锁存，继续执行禁令，保留本地已验证词库 |
| `managerUrl` | 可选的公网 HTTPS 管理器升级页面。由用户主动打开，仍须通过当前构建的渠道检查 |
| `catalogUrl`、`catalogSha256` | 安装目录地址与原始文件摘要，成对提供。安装包另行检查大小、摘要和发布者 |
| `manifestUrl`、`manifestSha256` | 词库清单地址与原始文件摘要，成对提供。清单中的词库文件同源并分别核验 |
| `rules[].app`、`platform` | 客户端为 `codex`、`claude` 或 `antigravity`。可选平台为 `windows-x64`、`windows-arm64`、`macos-x64`、`macos-arm64`、`linux-x64`、`linux-arm64`。省略平台的规则跨平台匹配 |
| `version` | 精确客户端版本，按版本比较器判等。与 `minVersion`、`maxVersion` 互斥 |
| `minVersion`、`maxVersion` | 含两端的应用版本区间，可只设置下限或上限。下限不能高于上限 |
| `asarSha256`、`secondaryAsarSha256` | 原版主包与副包的 64 位十六进制 SHA-256。副摘要只适用于 Claude 且须同时提供主摘要。填写的版本、平台和摘要需全部匹配 |
| `localization`、`plugin` | 两项分别默认允许，所有命中规则逐项取交集 |
| `verified` | 默认关闭。启用时需给出精确版本或主摘要。新签发的 macOS 验证规则必须包含主摘要，Claude 还须包含副摘要 |
| `pluginRevision` | 正整数，未指定时按 1 处理。命中项取最大值，用于检查现有插件是否需要重新应用。清单不包含可执行插件代码 |
| `minimumManagerVersion` | 命中项取最高版本。低于该版本时暂停汉化和插件写入 |

版本字段最长 64 个字符，允许单个 `v` 或 `V` 前缀，主体含 1 至 4 段十进制数字，可带 `-beta.2`、`-rc.1` 等预发布后缀和 `+build.7` 等构建信息。数字分段按数值比较，预发布版早于同号稳定版，末尾零段和构建信息不改变顺序。例如 `v2.4.0-beta.2 < 2.4.0-rc.1 < 2.4.0`，`2.4.0+build.7` 与 `2.4` 比较相等。详见[共享比较器](../../crates/foundation/binary-inspect/src/client_version.rs)和[签发校验](../../scripts/sign-compatibility.mjs)。

选择条件由应用、平台、版本或区间、主副摘要组成。重复条件会导致整批拒绝。不同条件可以重叠。清空规则需在更高序号的完整清单中发布空数组，并完成该批资源激活。

## 一键准备静态发布目录

发布端设置与构建端一致的 `CCA_COMPATIBILITY_URL` 和 `CCA_COMPATIBILITY_PUBLIC_KEY`，并设置私钥文件位置。此流程使用以 `/compatibility.json` 结尾的固定地址。在上面的示例里，可以省略 `catalogUrl` 和 `manifestUrl`，脚本会从固定地址和序号推导这两个地址。

以下命令在本地生成第 7 批数据。首次发布可省略 `--previous`，以后传入上一次实际发布的签名文件。即使该文件已经过期，工具也会先验证签名、发行标识及序号，阻止误用其他渠道、复用旧序号或回退版本。

```powershell
$env:CCA_COMPATIBILITY_PRIVATE_KEY_FILE = Join-Path $HOME 'cca-example-signing.pem'
npm run i18n:remote -- --out target/packs
node scripts/generate-catalog-manifest.mjs catalog-input.json target/catalog.json
npm run compatibility:stage -- release.json target/public-7 --previous target/public-6/compatibility.json --catalog target/catalog.json --manifest target/packs/manifest.json
node scripts/sign-compatibility.mjs verify target/public-7/compatibility.json
```

`catalog-input.json` 是安装目录生成器的输入配置。已有正式的安装目录和词库清单时，可以直接传入它们的路径。只更新规则时，保留上一批完整的地址和摘要即可继续引用原来的不可变资源。如果要撤下特定资源，请在新序号中同时移除其地址和摘要，省略对应参数。

工具只在本地操作。它检查安装目录、词库元数据和文件摘要，拒绝路径穿越、符号链接文件、重复语言项和超过客户端大小限制的文件。验签成功后写入一个新目录，拒绝覆盖已有目录。上例的目录结构如下。

```text
target/public-7/
  compatibility.json
  7/
    catalog.json
    packs/
      manifest.json
      ...清单列出的各端词库
```

只向静态站点发布该目录中的文件，保留原有的版本目录。私钥、输入配置和安装程序本身均不在这些输出文件中。建议仅在受控签发机执行该步骤，构建和上传环境只接触公钥及发布文件。不要把私钥以命令行参数、环境变量值或 CI 日志的形式传递。

## 独立签发与部署

先生成安装目录和词库清单，可参考 [安装目录生成工具](../../scripts/generate-catalog-manifest.mjs) 和 [远端词库构建工具](../../scripts/build-remote-i18n-packs.mjs)。以下命令计算清单文件的真实字节摘要，写入签名载荷。无需下发某份清单时，删除对应地址和参数。仅发布规则可以省略两个参数。

```powershell
$env:CCA_COMPATIBILITY_PRIVATE_KEY_FILE = Join-Path $HOME 'cca-example-signing.pem'
node scripts/sign-compatibility.mjs sign release.json compatibility.json --catalog catalog.json --manifest packs/manifest.json
node scripts/sign-compatibility.mjs verify compatibility.json
```

验签命令需要 `CCA_COMPATIBILITY_PUBLIC_KEY`。签发时若配置了公钥，会检查其与私钥一致。签名对象为固定前缀 `CCA compatibility feed v1`、一个 LF 字节和 `payload` 原始 UTF-8 字符串。输出仅含 `payload` 与十六进制 `signature`，总大小不能超过 256 KiB。

1. 将安装包放在安装目录声明的 HTTPS 地址。将词库和两份清单发布到按序号分隔的只读目录，保留原始字节和文件名。
2. 核对线上清单的摘要与签发输入一致。将 `compatibility.json` 最后发布到固定地址，建议为该文件配置短缓存。
3. 用同渠道管理器手动同步并检查序号、到期时间及三个客户端的结果。需要回滚时将原内容以更高序号重新签发。
4. 在到期前发布下一份签名文件。旧客户端仍需要格式 1，遇到不支持的字段或格式会拒绝新文件。需要新格式时保留现有地址供旧管理器使用，并给新版本配置独立地址。轮换公钥需要发布包含新公钥的管理器，并为仍受支持的旧版本继续维护原渠道。

## 失败与离线行为

- 窗口可见时每 15 分钟检查，回到前台有 60 秒冷却，完整扫描后也会检查。首次同步或等待资产时，界面按 1、2、4、8 分钟的间隔安排重试。退出管理器后没有驻留轮询。
- 后端独立限频。完整有效快照在成功检查后 6 小时内复用。已有活动快照且未等待资产时，失败重试通常间隔至少 15 分钟。没有活动快照或仍等待资产时为 60 秒。手动刷新可立即重试。
- 关闭自动同步后仍会读取本地缓存。手动刷新可以主动联网。未配置签名渠道的构建使用内置策略。已配置渠道却尚无可核验的活动快照时，保留用户选择，暂停自动恢复。关闭自动恢复后仍可检查兼容状态和手动操作。
- 当同步请求失败时，继续按本地已验签状态执行。已激活的词库在使用前须通过完整性检查，损坏时需要重新获取。手动覆盖、签名渠道和内置词库按应用与语言分别选择。缺失或过旧的手动词库不会遮挡可用的签名词库。
- 同步同一渠道无需上传本机安装路径、客户端版本或账户信息。全局开关、规则和摘要验证无法绕过本机的结构、备份、路径、进程与签名检查。

## 本地验证

```powershell
node --test scripts/test-compatibility.mjs
cargo test --locked -p workbench --lib -- compatibility pack_updates
cargo test --locked -p workbench --test plugin_compatibility -- --nocapture
# 从正式地址下载到临时目录，检查签名、安装目录、九份词库、篡改拒绝和离线缓存
cargo test --locked -p workbench --lib github_signed_compatibility_roundtrip -- --ignored --nocapture --test-threads=1
```

跨版本验收时，将 `CCA_TEST_COMPATIBILITY_PREVIOUS_URL` 设置为数据分支上一次发布提交对应的 GitHub Raw 清单地址（URL 中使用完整提交 SHA），并将 `CCA_TEST_COMPATIBILITY_REVISION` 设置为期望的新序号。等本地缓存节点显示新版本后运行上面的正式源测试。它会先在临时目录初始化旧版，按正式渠道更新，再确认旧版真签名和伪造的高序号都无法覆盖当前缓存。不指定这两个变量时只检查最新发布。

Windows 可在有签名渠道的构建中运行原版升级验收。将 `CCA_TEST_ANTIGRAVITY_STOCK` 和 `CCA_TEST_ANTIGRAVITY_UPGRADE` 分别指向两个原版安装根目录，新版内部版本必须更高。运行 `cargo test --locked -p cca-app-manager --test ipc_contract first_install::signed_upgrade -- --ignored --nocapture`。测试只复制客户端文件到临时用户目录，通过 Tauri 命令完成断网首装、升级、联网验签、恢复、离线重启和手动还原。启用插件的构建还会检查插件恢复。只为测试子进程设置离线代理，不启动客户端或安装器。

测试使用临时密钥、本地回环响应及跨语言公开验签样本，不依赖真实发布凭据。三端结构回归默认使用未知版本的模拟归档。需要验证原版文件时，可设置 `CCA_TEST_CODEX_ASAR`、`CCA_TEST_CLAUDE_ASAR`、`CCA_TEST_ANTIGRAVITY_ASAR` 为对应归档的绝对路径。测试会对比探测前后的文件摘要。
