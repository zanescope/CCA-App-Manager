# 三端兼容规则的离线签发与远端同步

管理器内置兼容策略和签名公钥。启用同步后，它从发行版指定的固定地址下载一份带签名的 JSON 文件。发布者可以通过该文件暂停某个客户端版本的汉化或插件安装，记录已验证的构建，通知管理器重新应用内置插件，并更新安装目录与词库的摘要。

规则只能选择管理器已实现的功能。新的解析算法、插件代码、签名信任策略或公钥需要通过管理器升级交付。规则可以声明最低管理器版本并给出下载页，管理器不会自动下载或执行该页的程序。尚未包含兼容同步模块的旧安装需要先升级一次。

## 本地识别与恢复

规则可选填 `platform`，取值为 `windows-x64`、`windows-arm64`、`macos-x64`、`macos-arm64`、`linux-x64` 或 `linux-arm64`。这里按管理器进程的编译目标匹配，Rosetta 下的 x64 版使用 `macos-x64`。客户端的实际架构仍须单独核验。省略时原有跨平台禁用规则继续生效。Claude 还可在 `asarSha256` 之外填写 `secondaryAsarSha256`，绑定同一份安装中的副归档。优先选择双摘要、主摘要、版本、应用默认值，条件相同时优先选择指定平台的规则。

只有匹配 macOS 平台和主归档摘要的 `verified: true` 才能给 Mac 显示已验证，双归档还要匹配副摘要。每个文件分别核对当前补丁与备份。已验证标识不能绕过本地发布者、权限、结构和进程检查。旧管理器拒绝未知字段，发布新字段前应升级该渠道的管理器，或给新版本单独配置规则地址。

管理器按发行标识、应用和规范化安装路径分开保存选择。Claude 的 Squirrel 安装会将同一父目录下的数字版本目录视为连续升级。商店原目录只读，自动恢复作用于扫描选中的可写副本。窗口可见时每 15 分钟检查，回到前台有 60 秒冷却。完整扫描还会触发一次检查。管理器退出时没有驻留服务。

1. 从主 ASAR 的 `package.json` 核对内部版本。商店包版本和目录名可辅助显示，不能单独触发自动写入。升级比较使用数字分段，降级和未识别版本都不会自动跨版本套用旧选择。
2. 优先匹配原文件摘要，其次匹配版本和应用默认规则。只有当前主文件与最后提交的补丁摘要相符，才使用备份中的原始摘要。已验证标识表示发布者确认该构建，应用时仍检查本机实际结构。
3. 三端插件探测复用内置解析器，要求入口唯一且能识别当前补丁状态。汉化由对应客户端的完整规划器在写入前检查。已启用插件的用户可通过提高 `pluginRevision` 重装管理器自带的插件。签名词库有变化时仅重做使用该来源的汉化。单次指定的本地词库路径不会持久化。
4. 自动恢复要求有历史记录、官方基线或来源可信的补丁备份。旧版没有记录时，仅能从仍在本机且有对应备份的补丁推断选择，语言和品牌选项无法识别时采用简体中文与英文品牌。已被升级覆盖且未记录的选择需要重新启用一次。
5. 发现运行中的进程、未完成事务、并发修改、签名异常或版本不符时中止或推迟写入。取得安装锁后再次核对设置、版本和基线。先汉化再装插件，各自独立提交，插件失败时保留成功的汉化。旧版备份不会覆盖新版原件。显式还原、删除插件不受兼容禁用规则限制。

关闭自动同步仍会读取本地有效缓存，手动刷新可主动联网。配置了签名源却没有有效快照时，会暂停自动恢复。关闭自动恢复后仍可检查版本或手动操作。

## GitHub 兼容规则预检与同步

构建管理器时，默认从 [default.json](../../compatibility/default.json) 读取并嵌入公开地址和验签公钥。正式源为[签名兼容清单](https://raw.githubusercontent.com/zanescope/CCA-App-Manager/compatibility-feed/compatibility.json)。定制构建需单独配置验签公钥。显式设置编译变量可覆盖内置配置，将地址和公钥同时设置为空字符串可构建离线版。

默认渠道使用 [policy.json](../../compatibility/policy.json) 的 `default` 标识。原有 `stateId` 和 `cacheId` 是已安装设备的目录摘要，分别用于恢复偏好、CC Switch 导入选择和系统关联，以及签名缓存和版本下限。改名时保留这些目录，无需复制或重置用户数据。定制渠道和使用独立密钥的缓存继续单独存储。

切换期间先验证原始 Ed25519 签名，再比对 `previousPayloadSha256` 中 r1、r2 的原始载荷摘要。只有内置公钥和默认渠道可以使用这两份历史清单。缓存保留原始签名字节，过期规则不可生效，旧序号仍参与防回退。即使规则和词库没有变化，切换标识也需要递增序号。只识别旧标识的管理器需要升级一次才能接收切换后的快照。

- 在主分支修改 [policy.json](../../compatibility/policy.json) 中的兼容选择，或者提交已重新编译的九份词库和清单。仅在完成对应构建验证后添加 `verified` 规则。文件内容按原始字节计算摘要，须保留 LF 换行。
- [同步工作流](https://github.com/zanescope/CCA-App-Manager/actions/workflows/publish-compatibility.yml) 在兼容配置、签名脚本、工作流或词库合入主分支后执行，也会每六小时检查 [安装目录](https://github.com/zanescope/cca-app-mirror/blob/main/catalog/catalog.json)。仅接收指定镜像仓库的下载地址。目录时间回退、签名无效、词库缺失或摘要不一致都会中止发布。
- 仓库变量 `CCA_COMPATIBILITY_PUBLISH` 缺失、值为 `paused` 或其他未识别值时，仅执行只读预检。预检验证密钥、已有快照和全部资源，计算下一个序号。手动运行和 `renew` 均无法越过此开关。只有该变量等于 `enabled` 且预检通过，写入数据分支的任务才会运行。迁移上线须先取得明确确认。
- 签名有效期 120 天。输入不变且剩余有效期超过 30 天时只验收已发布内容。需要提前续期时，在 Actions 手动运行工作流并勾选 `renew`。发布会分配新序号，单次快进提交切换清单和全部资源。切勿重建数据分支、删除已签发的目录或回退分支指针。
- GitHub Actions 的 `signed-compatibility` 环境仅允许主分支使用密钥 `CCA_COMPATIBILITY_PKCS8`（Ed25519 PKCS#8 DER 的 Base64）。密钥只注入离线密钥校验及签名步骤。校验使用独立于清单格式的一次性随机挑战，不输出签名。禁止把私钥写入仓库、构建日志或普通变量。更新签名脚本及工作流前应审核差异。
- 发布后工作流从公开地址逐项校验。GitHub Raw 的地区缓存节点可能在约 5 分钟内继续返回上一个签名版本。管理器会保留可用的已签名快照，已经接收新版的设备拒绝旧序号。若线上内容不正确，恢复正确的策略、词库或镜像配置，再以更高序号签发。维护者应关注定时工作流运行情况和过期提示。

## 为定制构建配置独立签名源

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

这两个变量在 Rust 编译时读取。定制构建未配置时使用内置规则，不产生兼容规则网络请求。地址必须直接返回响应，禁用跳转。不要附加用户信息、查询参数或片段。构建时不需要私钥。

## 为已发布管理器更新适配规则

以下 `release.json` 是演示数据，发行前需改为对应的 `flavorId`、版本和验证结果。生产构建的发行标识必须与签名内容完全一致。每次发布都要提高 `revision`，包括单纯延长有效期或撤销规则。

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
    { "app": "claude", "version": "19.9903.1", "pluginRevision": 2 },
    { "app": "antigravity", "version": "2.41.0", "plugin": false },
    { "app": "antigravity", "version": "2.42.0", "minimumManagerVersion": "1.1.0" }
  ]
}
```

| 字段 | 约束和含义 |
| --- | --- |
| `schemaVersion`、`revision` | 格式固定为 1。发布序号为大于零的 32 位无符号整数。同序号必须保持签名载荷逐字节一致 |
| `expiresAt` | 带时区的 RFC 3339 时间。到期后停用规则、签名目录和该批签名词库，保留序号防止回退 |
| `managerUrl` | 可选的管理器升级页面，由用户主动打开 |
| `catalogUrl`、`catalogSha256` | 可选的一对安装目录地址与原始文件摘要。安装程序仍须通过完整性和发布者检查 |
| `manifestUrl`、`manifestSha256` | 可选的一对词库清单地址与原始文件摘要。清单中的词库文件必须同源，每份分别校验摘要和内容 |
| `rules[].app` | `codex`、`claude` 或 `antigravity` |
| `version`、`asarSha256` | 可选的精确客户端版本和原版主 ASAR 的 SHA-256，均指定时必须同时匹配。填写客户端内部版本，避免误用商店包版本 |
| `localization`、`plugin` | 两个独立开关，默认均为真。关闭可暂时阻止相应补丁。打开仍需通过本机结构检测和事务保护 |
| `verified` | 默认假。标记为真时必须指定版本或摘要。仅在验证过对应构建后使用 |
| `pluginRevision` | 正整数，默认 1。用于触发重新应用管理器内置的插件，不能传递可执行资源 |
| `minimumManagerVersion` | 需要管理器升级时设置。版本号是 1 到 4 段十进制整数，用点分隔 |

每条规则独立生效，不继承其他规则的字段。按「版本与摘要同时匹配 → 仅摘要匹配 → 仅版本匹配 → 客户端默认规则」选取唯一一条。重复选择条件会导致整批拒绝。若须暂停整个产品的某项功能，应同步更新该产品的所有精确规则。删除全部规则可通过更高序号发布空数组。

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

- 自动同步按渠道限频，成功后 6 小时内复用缓存。已有快照时，失败后至少间隔 15 分钟。首次启动没有快照时，最短重试间隔为 60 秒。手动刷新可以立即重试。只读加载不会发起下载。
- 已配置签名渠道但没有有效规则时，保留用户选择，暂停自动写入。窗口可见、空闲且启用了同步时，首次失败后按 1、2、4、8 分钟的间隔重试，再按常规周期检查。恢复联网时也会尝试检查，仍受限频约束。关闭同步后不再自动下载。
- 缓存按发行标识和公钥隔离。每次读取时重新验签。同步失败时仍可使用未过期的旧缓存。文件损坏时可执行手动刷新重新获取有效快照。
- 使用跨进程锁，同步进程先暂存通过校验的词库，再原子切换活动清单，保留上一代。每个应用和语言独立选择词库，手动覆盖优先于签名渠道，缺失或早于内置版本的手动项不会遮挡签名项。清除手动覆盖后回到当前有效签名词库或内置词库。
- 自动刷新时重新检查本机签名词库的文件摘要，损坏时重新下载。管理器只在清单、词库摘要、内容及元数据都通过校验后启用新批次，单个词库失败也不会提前启用新规则。
- 全局开关、精确版本和签名摘要均不能绕开本机的代码结构、备份、路径、进程及证书校验。使用同一签名源无需上报客户端安装路径、版本或账户信息。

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

## 同版本重装

收到语言或门户单项否决时，用户原选择需要保留，恢复结果按实际生效组件记录。相同版本号不足以证明新安装已经加载上一份语言。已验证的活动备份和归档角色摘要共同约束生效收据。门户单独恢复不能带回被禁语言，语言单独恢复也不能把未安装的门户标为已生效。版本比较统一处理可选的 v/V 前缀，保留原件和授权凭证中的原始值。
