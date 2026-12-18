# macOS 实机交接 · 2026-12-18

**第一阶段 1.x.x 的 CCA 管理器没有 Apple Developer ID。第二阶段 2.x.x 计划接入 Developer ID Application 签名、公证和装订。** 定制构建也遵循这一计划。第一阶段先验证用户拿到发行包后能否安装、启动、升级和恢复数据。

**当前 29 项实机用例均待验。** 先在 Apple Silicon 标准用户下做只读采样，之后只对可丢弃副本做写入和还原。Claude 与 Antigravity 的 Mac 发布者尚未核定，保持包内修改与自动重做关闭。已有备份保留还原路径。Codex 可优先做第一轮完整测试。

本页只列在 Mac 上收尾的工作。编号沿用[原始用例 A1–E4](macos-readiness-2026-12-18.md)。原盘点第 2、3 节中的代码现状是修复前快照。交接时使用含本轮工作区文件、词库和测试夹具的同一份源码，记录提交及未提交差异。工作区版本为 `1.0.0`，仅取旧标签 `v0.2.0-rc.16` 会漏掉改动。

## 一、拿到真实样本后才能定下来的改动

| 优先级 | 取证与处理 | 放行条件 |
| --- | --- | --- |
| P0 发布者与权限 | 从独立可信的官方渠道获取三端原件，用下方命令记录 ID、Team、架构、版本、签名链、系统评估和归档摘要。交叉核对两个版本与两种架构。核实 Codex 的 `2DC432GLL2`，核实后再向 [发布者配置](../../crates/engines/electron-state/src/platform_signature.rs) 填入 Claude、Antigravity 的 Team ID，补实样正反例。 | 同名异物、同 Team 不同产品、不同 Team、损坏签名、系统评估失败均拒绝。Claude 单独核对 Cowork 权限，发现虚拟化权限或无法解析时继续拒写。不得为通过本轮测试关闭检查。 |
| P0 包结构与还原 | 逐端核实真实可执行名、双归档、plist 完整性字典、Framework 版本目录和活动槽、嵌套签名、链接、执行位、扩展属性。对照 [签名流程](../../crates/engines/electron-state/src/bundle_signing.rs) 与 [基线](../../crates/engines/electron-state/src/baseline.rs) 补实际布局差异。 | 原件 → 修改 → 冷启动 → 完整还原 → 再启动均通过，原签名与数据恢复。任何一架构只有静态检查通过都不算可发布。 |
| P1 目录和版本 | 逐项核对实际镜像与官方源的架构、签名、摘要、短版本、构建号和 ASAR 版本。单查 Codex Intel 是否有官方源、Claude 通用包和 Antigravity 两架构。若版本语义不同，在 [安装发现](../../crates/workbench/src/scan/macos.rs) 加有真实样本的产品规则。 | 现状按唯一安装、短版本与可读 ASAR 核对，构建号独立记录。缺包或版本冲突保留待核验。ZIP 走访达手动安装，可信且架构匹配的 DMG/PKG 交系统打开。 |
| P1 会话和网关 | 在隔离测试账户下确认 Claude Desktop 的 1P、3P、组织、项目与索引布局，核实 Antigravity App 原生网关字段及读写路径，确认 CLI 配置和历史目录。 | 当前 1P、3P 历史分开。只有证实归属并验证冲突、删除、并发追加和回退后，才考虑开放同步。Antigravity 使用普通网关，Mac 不写进程内插件专用凭据。 |
| P1 分发与升级 | 1.x.x 从实际渠道下载两种架构的 DMG，验证最低目标系统、Intel 原生和转译运行。默认构建与定制构建共用标识和协议，分开安装后再测共存与错版拒绝。保留最后一个 1.x.x 发行包和隔离用户数据，供 2.x.x 覆盖升级。 | 1.x.x 按实际首启路径记录可用范围。2.x.x 增验发布者身份、公证、离线首启和从 1.x.x 升级后的凭据延续。 |

### 判断签名结果时先确认对象

| 对象 | 第一阶段 1.x.x | 第二阶段 2.x.x |
| --- | --- | --- |
| CCA 管理器及 DMG | 无 Developer ID。记录实包是否使用本地签名（ad hoc）。Developer ID、公证、装订记为「本阶段不适用」，管理器检查不加 `--distribution`。 | 接入正式身份后，核对批准的 Team ID、签名链、系统评估和公证票据。对最终 DMG 及其中的 App 分别验收。 |
| Codex、Claude、Antigravity 官方原件 | 核对各自的 Bundle ID、发布者 Team ID、签名和系统评估，来源不明时禁止新写入。 | 沿用原件检查。CCA 取得证书后也不能替第三方客户端证明来源。 |
| 汉化后的客户端及其备份 | 在暂存副本完成本地重签和校验。还原后复核原厂签名与原始摘要。 | 沿用本地重签和精确还原，CCA 的发布证书仅用于自有发行物。 |

## 二、第一台 Mac 的执行顺序

使用独立标准用户、合成历史和测试凭据。先 Apple Silicon 原生，再 Intel 原生和 Apple Silicon 上的 x64 管理器。记录系统版本、物理架构、管理器进程架构与客户端二进制架构。系统和个人 Applications 目录、区分大小写的卷及带中文空格的路径各测一次。深清涉及整个账户，复制一个应用包不足以隔离数据。

### 1. 编译并检查两种构建配置

在仓库根目录执行。默认配置只注册 `cca`，Mac 定制构建也不叠加 `tauri.portal.conf.json`。先保存默认构建的检查结果，再用定制配置构建同名应用。

```sh
sw_vers
uname -m
ulimit -n 8192 || true
unset CCA_FLAVOR_CONFIG
npm ci
npm run build
npm run test:privacy
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
npm run tauri:build -- --bundles dmg --ci -- --locked
node scripts/check-macos-bundle.mjs --arch "$(uname -m)" target/release/bundle/dmg/*.dmg
(
  export CCA_FLAVOR_CONFIG="$PWD/src-tauri/tests/fixtures/portal-locked.json"
  cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract
  npm run tauri:build -- --bundles app --ci -- --locked
  node scripts/check-macos-bundle.mjs --arch "$(uname -m)" target/release/bundle/macos/*.app
)
```

如目录中有多个产物，参数传单个实际路径。交叉构建检查显式传 `--arch arm64` 或 `--arch x86_64`。当前[持续集成](../../.github/workflows/ci.yml)检查定制构建 App，[发布流程](../../.github/workflows/release.yml)检查管理器的双架构 DMG。以上命令适用 1.x.x，正式签名流程留给 2.x.x。

#### 1.x.x 无 Developer ID 的首启验收

1. 在干净标准账户中通过浏览器下载正式渠道的 DMG。核对架构、SHA256SUMS 和构建来源，保留下载隔离属性。将应用拖入「应用程序」，从访达启动，分别记录第一次提示和再次启动结果。
2. 对下载件运行 `node scripts/check-macos-bundle.mjs --arch arm64 "$dmg"`，将 `$dmg` 换成实包路径，Intel 包改用 `x86_64`。[检查脚本](../../scripts/check-macos-bundle.mjs)的普通模式会记录管理器的 `observedTeam` 和 `strictSignature`，不调用管理器的 `spctl`。用 `/usr/bin/codesign -dv --verbose=4 "/Applications/CCA-App-Manager.app"` 查看实际签名类型。Team 为空时还需区分本地签名、未签名和损坏。若构建采用本地签名，严格验签失败须排查。
3. 若系统仅提示无法验证开发者，在确认来源和完整性后，按 [Apple 的单个应用确认流程](https://support.apple.com/zh-cn/102445)验证「系统设置 → 隐私与安全性 → 仍要打开」。记录为「需用户确认后可启动」，与「直接启动」分开统计。若策略禁止、包损坏、出现恶意软件警报或摘要不符，停止并记为受阻。不得关闭 Gatekeeper、批量清除隔离属性或现场重签下载件来取得通过结果。
4. 重新登录、离线重启和覆盖安装下一版，复查 Keychain 授权、已保存线路、`cca://` 预览及备份可读性。发布说明写清无 Developer ID、未公证、实际首启步骤和已测系统。无法完成首启的组合保留为受阻。

#### 2.x.x 正式签名与迁移验收

按 [Apple 公证要求](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)和 [Tauri macOS 签名说明](https://v2.tauri.app/distribute/sign/macos/)接入 Developer ID Application。完成签名、公证和装订后，在真实下载的最终产物上执行下列检查。替换路径及目标架构。

```sh
dmg="$HOME/Downloads/CCA-App-Manager.dmg"
node scripts/check-macos-bundle.mjs --distribution --arch arm64 "$dmg"
/usr/bin/codesign --verify --verbose=2 "$dmg"
/usr/bin/codesign -dv --verbose=4 "$dmg"
/usr/sbin/spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
/usr/bin/xcrun stapler validate "$dmg"
```

`--distribution` 校验镜像内 App 的 Team 是否存在、严格签名、系统评估和装订状态。它不比对指定 Team，也不检查外层 DMG 的签名与票据。逐一核对两层发布者和批准的 Team，留存公证结果、最终摘要及离线首启证据。正式签名失败时暂停 2.x.x 发布，不自动退回 1.x.x 流程。

离线首启单独使用未打开或评估过该版本的干净系统。保留浏览器下载隔离属性，核对摘要后，在首次挂载 DMG 前断网。记录挂载、拖入安装、首次启动的提示和结果，避免先在该环境中联网运行上述检查。

迁移要用**原有 1.x.x 用户**覆盖安装一次，再用新用户全新安装一次。记录 Keychain 是否再次请求授权、拒绝后是否保留原数据、重新授权能否恢复线路，以及协议归属、历史、备份和还原是否正常。测试升级前先保存可回退副本。

### 2. 采集三端未修改原件

按实包替换路径和架构，Codex 也可能叫 `Codex.app`。只记录脱敏摘要，不上传原包、完整权限、证书转储或用户配置。

```sh
node scripts/check-macos-bundle.mjs --product codex --arch arm64 "/Applications/ChatGPT.app"
node scripts/check-macos-bundle.mjs --product claude --arch arm64 "/Applications/Claude.app"
node scripts/check-macos-bundle.mjs --product antigravity --arch arm64 "/Applications/Antigravity.app"
/usr/bin/codesign --display --entitlements - "/Applications/Claude.app" | /usr/bin/plutil -p -
```

对原件要求 `strictSignature` 与 `systemAssessment` 均为真，另核对可信来源和 Team。修改后预期为本地签名，不能据此认定为官方。保留前后对照，恢复后重跑。

### 3. 在图形登录会话中运行自动化

```sh
cargo test --locked -p cca-app-manager --features macos-webview-test --test macos_verification_webview -- --run-wkwebview
node scripts/check-uninstall-history.mjs
```

第一条在主线程用 WKWebView 操作实际前端和回环服务。确认预算前请求数为零，确认后恰好两次，切页后可见核验报告，输入和审计不留密钥。第二条在做 E3 前单独启动，准备好三端合成历史并保持进程运行，操作后按回车。要求 `missing`、`changed`、`errors` 均为零，单列新增、追加和跳过的链接。空样本、数据库一致性和重启后的可读性仍须人工核对。

只用与 [release_localization](../../crates/workbench/tests/release_localization.rs) 断言相符的未修改样本测补丁规划，分别设置 `CCA_CODEX_ASAR`、`CCA_AG_ASAR` 或含两归档的 `CCA_CLAUDE_DIR`。每次执行 `node scripts/measure-localization-macos.mjs codex`，客户端参数可换为 `antigravity` 或 `claude`。核对 cold、warm、restart 的输入及输出摘要、耗时、RSS 和缓存命中。其他版本先留样校准。规划数据不含应用复制、签名或启动。

## 三、逐项实机验收

以下每项都需要记录环境、结果和证据。标记通过、失败、受阻或不适用，失败时附最短复现和最后一个安全状态。每个客户端和架构单独给结论。

### A 管理器和系统

- [ ] **A1** 从实际下载的 DMG 安装，核对图标、架构、菜单、版本、升级和两版边界。1.x.x 区分直接启动、确认后启动、受阻。2.x.x 另验签名身份、公证和离线首启。
- [ ] **A2** 两处 Applications 分别安装、并存、缺件、旧名和新名，排除 ChatGPT Classic、Antigravity IDE 和旧便携残留。扫描、写入、备份及启动均指向同一个目标。
- [ ] **A3** 关闭窗口但保留进程，仅剩 Helper、CLI、语言服务或 Cowork，再测权限失败和重启竞态。只处理用户确认的目标，未退出前不修改。
- [ ] **A4** WKWebView 验中文输入、缩放、深浅色、键盘焦点、⌘ 快捷键、Dock、关闭和退出，以及提交中退出、取消、隐私遮罩与错误提示。
- [ ] **A5** 冷启动、已运行、最小化和重启后打开 `cca://`，只出现一次预览。错误发行版、多链接、过期、重放和取消均无写入。
- [ ] **A6** 三端下载、切源、断点、替换、校验失败、跨架构、同版和降级。只挂载、取消、残缺包和多份安装不能记成功。实际安装后重扫或重启只确认一次，版本确认与官方验签分开。

### B 汉化与还原

- [ ] **B1** 仅在发布者、权限和基线都合格时，备份、写入、深验、冷启动、重复、切换语言、还原、再启动。逐文件比较原签名、链接、权限、无关配置。受阻版本验证零写入及原备份还原。
- [ ] **B2** Codex 两包名、菜单、用量、插件市场、设置和语言覆盖。两种卷均保留包内插件清单原文且有提示，用户后改配置保留。
- [ ] **B3** Claude 验主副归档、受限权限或权限读取失败、官方登录、3P、Code、Cowork 和订阅。受限版本使用外部入口。
- [ ] **B4** Antigravity App 与 IDE 并存，验动态界面、代码块和用户内容、Framework 活动槽拒写及 App 缓存隔离。
- [ ] **B5** 模拟磁盘不足、只读、签名失败、换包、链接越界、跨发行版争锁及提交和恢复中断。重启两次，检查事务和审计只收尾一次。
- [ ] **B6** 原包升级、覆盖、移动、改名、降级、主副归档变更、离线或规则失效。仅对已选择且符合条件的版本恢复语言，退出客户端后再做，手动还原或关闭后不再自动做。Mac 不自动注入进程内插件。
- [ ] **B7** 分开记录启动、扫描、规划、复制、签名、还原的时间和空间，验缓存密钥权限、损坏回退与重启复用。不可清掉备份或事务。

### C 连接与核验

- [ ] **C1** CCA Keychain 首次授权、长记录、覆盖、删除、锁定、拒绝、重新登录及同阶段升级。2.x.x 增验从 1.x.x 更换签名身份后读取旧凭据。失败时保留旧槽，日志无凭据。
- [ ] **C2** 四种配置目标分别做官方 → A → 同地址不同密钥 B → 官方 → 已保存 A，覆盖只保存、取消、外部编辑、并发、提交中断及重启。由真实客户端验证生效。
- [ ] **C3** Finder、Dock、终端比较 Codex CLI 可执行路径、配置根、登录刷新、SQLite、活动和归档会话、分支与续接。
- [ ] **C4** Claude Desktop 的 MDM、1P 和 3P 目录及分开保留历史。另测 Claude Code 的 Homebrew 与自定义目录、helper、环境变量、索引和续接。
- [ ] **C5** Antigravity 真机网关、模型发现、默认模型、Google 回切，确认未写无效专用凭据引用，插件与历史仍可用。
- [ ] **C6** CC Switch 活动数据库只读导入、链接和 JSON 预览、余额、验 Key、超时、失焦和切换后的迟到响应。保留原协议关联。
- [ ] **C7** 三协议 L0–L3 先跑回环，验证预算、取消、跨页、重定向、基线隔离和脱敏。外部端点另用已授权账户及额度。

### D 定制构建外部入口

- [ ] **D1** Codex、Claude 分别安装并移除 Services，菜单只在对应宿主显示，冷热启动均走官方切换预览。
- [ ] **D2** Codex 静态市场、Node 侧栏与原生 MCP 分开测。验 Unix socket、配对文件权限、失焦、升级移位、重复部署与卸载。
- [ ] **D3** Claude 本地扩展、远程 MCP、OAuth、3P 连接器和 Claude Code 状态栏。保留用户原自定义命令。
- [ ] **D4** Antigravity App 导出 ZIP 后手动安装并验证已登录面板、停用和卸载。IDE 的 VSIX 独立验收。
- [ ] **D5** 点遍导出包可见动作。Mac 仅交给 `cca://` 主窗预览或明确的外部网页，禁止依赖未注册的 `cca-portal://`。取消、错版和失效请求无写入。

### E 卸载、数据保留和发布

- [ ] **E1** 各清理级别预览，逐份选择物理应用。独立 CLI、IDE 和钥匙串保留，L4 个人数据单独确认，切换选择后旧确认失效。
- [ ] **E2** 两份并存只移动选中副本至废纸篓并实际放回，核对复扫、受管记录和审计。换包、链接、权限不足、运行中、废纸篓失败时停止，不回退递归删除。
- [ ] **E3** 前后运行历史核验并重启三端。检查未选客户端、其他账号、项目、数据库和 VM。L4 只在另一组可丢弃数据上单测。
- [ ] **E4** 核对日志轮转、隐私导出、诊断、最终 DMG 摘要和来源证明。1.x.x 核对首启说明与实测相符，2.x.x 增验内外两层签名和票据。以实际分发件复跑 A1、A5、B1、C1、C2 和 E2。

## 四、同类开源项目实现参考

以下链接固定到具体提交或发布标签。第二列记录上游做法，第三列给出 CCA 的实机验证建议。这里只对照源码和说明，未运行第三方脚本。客户端兼容性和发布者身份仍以本机官方样本为准。

| 阶段与用例 | 上游实现 | CCA 在 Mac 上如何验证 |
| --- | --- | --- |
| 1.x.x · A1、B2、E4 | [Codex 中文启动器的 macOS 说明](https://github.com/shibaweidu/codex-desktop-zh/blob/fd5a4c2601708715876bcf234c65e6aaa8baa4d3/docs/MACOS.md#L9-L32)列出 arm64、x64、SHA256SUMS 和本地签名，说明没有 Developer ID 和公证。它在运行时汉化，保留原应用。 | 分架构记录下载摘要、实际签名和首次打开提示。分开验收网页界面与原生菜单。CCA 会修改客户端副本，还须完成 B1 的整包还原。 |
| 1.x.x · B3、B5 | Claude Desktop 中文补丁的 [prepare_frontend_target](https://github.com/javaht/claude-desktop-zh-cn/blob/02ce4ffca24a873cc5d155247e886700ddda3763/scripts/patch_claude_zh_cn.py#L1398-L1423)区分占位目录和包含脚本的目录，遇到两套有效前端时停止。[verify_electron_asar_integrity](https://github.com/javaht/claude-desktop-zh-cn/blob/02ce4ffca24a873cc5d155247e886700ddda3763/scripts/patch_claude_zh_cn.py#L2662-L2692)核对主归档及已声明的副归档摘要。 | 分别准备空目录、目录与 `ion-dist.asar` 同时含脚本、副归档摘要不符的样本。遇到冲突应原样保留。即使摘要正确，仍须独立检查 Cowork 权限。 |
| 1.x.x · A2、B4、E2 | [Antigravity ZH Patcher 的 appInfo](https://github.com/Layrow/antigravity-zh-patcher/blob/f05e96b615c7e81102c7bc5f077fdc3b59a2658b/scripts/probe-antigravity.js#L11-L40)分开探测 App 与 IDE，读取 Bundle ID、产品名、短版本和可执行文件。 | 让 App 和 IDE 分处系统与用户 Applications 目录，再交换位置。扫描、启动、汉化、卸载须指向同一份选中副本，IDE 缓存不变。 |
| 1.x.x · B1、B6 | [Antigravity 简中补丁的 installPatch](https://github.com/contile/antigravity-zh-cn/blob/058c0a99d29ad6c451b18ab353eafddac92e9555/src/patcher.js#L255-L284)区分升级后的新原件和已打补丁的文件，发现原备份缺失或已被打补丁时停止。 | 测首次、重复、官方覆盖升级和备份损坏。以版本、原件摘要和签名核对基线，避免用已修改包覆盖可用备份。 |
| 1.x.x · A5、C6 | [CC Switch 的导入字段](https://github.com/farion1231/cc-switch/blob/23b86b1d6a3356563d7b19ef60ee845de031a9e1/docs/guides/deeplink-site-integration-guide-zh.md#L79-L96)区分 `claude`（Claude Code）和 `claude-desktop`，Codex 使用 `openai_responses`。链接可含密钥。 | 用假密钥在导入界面粘贴链接，核对目标、协议、取消与脱敏。Mac 保留原有 `ccswitch://` 关联，禁止将密钥转发到 `cca://` 或写进日志。 |
| 1.x.x · E1、E2 | [Homebrew Cask 的 trash_paths](https://github.com/Homebrew/brew/blob/318b9209920a2feb5f1622b80f540dace808675d/Library/Homebrew/cask/artifact/abstract_uninstall.rb#L714-L738)分别处理已移入废纸篓和无法移入的路径，提示用户处理失败项。 | 模拟选中副本无权移入废纸篓。报告具体失败项，停止后续清理，保留其他副本和用户数据，禁止回退到递归删除。 |
| 1.x.x → 2.x.x · A1、C1、E4 | CodexBar [显式选择本地签名或证书身份](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/Scripts/package_app.sh#L4-L50)，拒绝身份不唯一的情况。[正式签名参数](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/Scripts/package_app.sh#L589-L598)包含时间戳与强化运行时。 | 2.x.x 构建指定获批身份，缺失、歧义或 Team 不符时停止。用 1.x.x 已存测试凭据验证换签后的 Keychain 授权、拒绝和恢复。 |
| 仅 2.x.x · E4 | CC Switch v3.17.0 的 [Tauri 发布流程](https://github.com/farion1231/cc-switch/blob/v3.17.0/.github/workflows/release.yml#L308-L380)先处理 App，再签名、公证并装订 DMG，最后[分别检查两层产物](https://github.com/farion1231/cc-switch/blob/v3.17.0/.github/workflows/release.yml#L412-L433)。 | 对最终下载件按第二节分别核对 App 与 DMG 的签名、Team、系统评估和装订票据。在独立环境验离线首启。 |

## 五、交回记录

A1、E4 附上发行阶段、下载来源、实际签名类型和首次打开原文。1.x.x 的 Developer ID、公证与装订栏填「本阶段不适用」。2.x.x 分列 App 和 DMG 的 Team 与票据结果，另附 C1 从 1.x.x 覆盖升级的授权与恢复记录。所有截图和日志先脱敏。

| 用例 | 系统与设备 | 管理器版本、发行版、运行架构 | 客户端版本、架构、原件摘要 | 实际结果与证据 | 回滚状态或阻断原因 |
| --- | --- | --- | --- | --- | --- |
| 待填 | | | | | |

任何拒写、签名或数据保留异常都应停止对应操作，保留脱敏证据和可恢复副本。分别写明哪些组合只读、可写可还原、不可用或未验。
