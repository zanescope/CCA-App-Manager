# macOS 待处理与实机验收清单 · 2026-12-18

> 这是 Windows 侧修复前的盘点快照。第 2、3 节记录当时的代码，后续已处理多项问题。执行时以 [macOS 实机交接](macos-handoff-2026-12-18.md) 的支持范围、验收条件和顺序为准。下方 A1–E4 用例保留作详细对照。当前进度见[Q30 三端清理与 SQLite 历史核验](macos-acceptance-2026-12-20.md#q30-三端清理与-sqlite-历史核验)、[Q29 公开构建与 Codex 48034](macos-acceptance-2026-12-20.md#q29-公开构建与-codex-48034)、[Q28 连接器回执与镜像核对](macos-acceptance-2026-12-20.md#q28-连接器回执与镜像核对)、[Q27 自动构建与修复版 12](macos-acceptance-2026-12-20.md#q27-自动构建与修复版-12)、[Q26 自动构建与公开主分支合并核验](macos-acceptance-2026-12-20.md#q26-自动构建与公开主分支合并核验)、[Q25 原厂语言控件与导出件交互](macos-acceptance-2026-12-20.md#q25-原厂语言控件与导出件交互)、[R5 修复版 11](macos-acceptance-2026-12-20.md#r5-修复版-11)、[Q24 Antigravity 内容保护与缓存隔离](macos-acceptance-2026-12-20.md#q24-antigravity-内容保护与缓存隔离)、[Q23 插件入口与菜单说明复验](macos-acceptance-2026-12-20.md#q23-插件入口与菜单说明复验)、[Q22 双架构候选与回退复验](macos-acceptance-2026-12-20.md#q22-双架构候选与回退复验)、[Q21](macos-acceptance-2026-12-20.md#q21-本账户安装与连接器实测)、[Q20 本账户插件与菜单补验](macos-acceptance-2026-12-20.md#q20-本账户插件与菜单补验)、[Q19 归档路径与清理复验](macos-acceptance-2026-12-20.md#q19-归档路径与清理复验)及[14 项复验条件](macos-acceptance-2026-12-20.md#剩余-14-项的复验条件)。早期记录见[Q8 双账户验收结果](macos-acceptance-2026-12-20.md#q8-双账户验收结果)、[R5 修复版 8](macos-acceptance-2026-12-20.md#r5-修复版-8)及[当时余下的 19 项](macos-acceptance-2026-12-20.md#后续验收需要的环境)。此前回执摘要、安装包及回归数据见[修复版 6 标准账户结果](macos-acceptance-2026-12-20.md#修复版-6-标准账户结果)及[R5 修复版 6](macos-acceptance-2026-12-20.md#r5-修复版-6)。
>
> A1、E4 中 CCA 管理器的 Developer ID、公证和装订仅在 2.x.x 验收。1.x.x 记录实际签名与首启结果。两个阶段都要验证三端官方原件的发布者和签名。

[路线图 M4（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/roadmap.md) · [安装生命周期](../design/lifecycle.md) · [汉化](../design/localization.md) · [兼容与自动恢复](../design/compatibility-feed.md) · [连接](../design/connections.md) · [客户端入口](../design/client-portal.md) · [模型核验](../design/verification.md)

**建议第一轮在 Apple Silicon 上做只读取证、管理器安装和系统集成测试。** 暂缓在日用客户端上写入汉化、自动恢复、删除应用或清理钥匙串。最先要解决的是官方发布者识别、重签的架构差异、Claude 权限检查和卸载目标识别。每项按受影响功能单独放行，其他模块可以并行验证。

本清单有 **6 项 P0、9 项 P1、1 项 P2 和 29 项实机用例**。优先级按影响范围建议划分。可以在 Windows 上先补权限探测失败、未知发布者、双安装选择、协议生成和平台按钮的自动化回归。Mac 到位后先采样，再决定各版本是否开放修改。

盘点范围为本地 `main` 的 `801a890` 加 12 月 18 日工作区改动，包含未跟踪的源码、词库和验收记录。当前工作区版本配置为 `1.0.0`，HEAD 标签为 `v0.2.0-rc.16`。Mac 接手时先固定包含这些文件的可复现快照，记录提交、构建配置和产物摘要。仅检出这个标签会漏掉本轮 Windows 改动。本次没有在 Mac 上编译、安装或操作真实账号。下文所有实机项均待验。

## 1. 已有证据能说明什么

| 范围 | 已有依据 | 仍需补的证据 |
| --- | --- | --- |
| Codex Desktop | [12 月 6 日记录](windows-m3a-closeout.json)中的 `macosCodexBundleIdentity` 验过 `26.1201.41126` 的 `ChatGPT.app` 元数据。新旧包名共用 `com.openai.codex` | 当前 Mac 安装包、真实进程和 Helper、与 `com.openai.chat` 共存、菜单及完整写入和还原 |
| Claude Desktop | 同记录的 `macosClaudeBundleDiscovery` 覆盖系统和用户目录夹具。部分 Rust 包曾在 WSL 上检查两个 Darwin 目标 | 官方 Mac 包实样、双归档实际布局、Team ID、受限权限、Cowork、1P 和 3P 的真实数据目录 |
| Antigravity | 同记录的 `macosAntigravityBundleDiscovery` 在 Windows 上解包过两架构的 App `2.38.0`，两份 ASAR 摘要相同，做过离线补丁规划 | 当前两架构 App 的摘要、Framework、实际启动、网关和已登录插件面板。IDE 单列 |
| 最新 Windows 工作 | [桌面译文](desktop-localization-audit-2026-12-17.md)、[界面复核](desktop-localization-surfaces-2026-12-17.md)、[增量缓存](client-persistent-analysis-2026-12-17.md)、[安装与更新](client-architecture-2026-12-16.md)、[卸载保护](uninstall-clean-2026-12-18.md) | Windows 的 Codex 26.1209 / 26.1212、Claude 19.9903.1、Antigravity 2.40.0 仅作对照。Mac 对同版本也要重取原包摘要、启动证据和数据保留结果 |
| CCA 自身 | [CI](../../.github/workflows/ci.yml) 包含 macos-latest 工作区及定制构建契约。[发布流程](../../.github/workflows/release.yml) 配置了 arm64 和 x64 两种 DMG，汇总校验和与来源证明 | 当前快照的双架构构建和运行、定制构建实际打包、Apple 签名与公证策略、下载后首次启动。工作流定义不能证明构建已通过 |

## 2. 写入前优先处理

P0 表示在开放对应操作前应先补保护或明确禁用。最后一项取决于实际资源布局。下表的验收标准是建议目标，未计作通过。

| 编号 | 现状与影响 | 完成条件 |
| --- | --- | --- |
| P0-1 官方来源 | [三端注册](../../crates/workbench/src/client_adapter.rs#L31)都使用生产校验。[发布者配置](../../crates/engines/electron-state/src/platform_signature.rs#L103)只为 Codex 固定了 `2DC432GLL2`。Claude 与 Antigravity 的 Team ID 为 `None`，[Mac 校验](../../crates/engines/electron-state/src/platform_signature/macos.rs#L44)会跳过 Team 比对，其他检查通过仍可给出 `VerifiedOfficial`。这与[架构说明（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/ARCHITECTURE.md#已知边界与演进项)的“保守未验证”有出入 | 用各端可信原件核对 Bundle ID、Team、签名链和系统评估。未取证、缺失或不符的 Team 不得标官方或触发自动写入。补同 Team 不同产品、同 ID 不同 Team、签名损坏、离线或超时的回归 |
| P0-2 Intel 及转译运行 | [生产签名器](../../crates/engines/electron-state/src/bundle_signing.rs#L30)只在 `macos + aarch64` 启用。[签名判断](../../crates/engines/electron-state/src/bundle_signing.rs#L173)在 x86_64 直接返回无需签名。x64 CCA 在 Apple Silicon 上转译运行也走此分支 | 未验通前对 x64 版的包内修改和自动重做明确拒写，保留安全恢复路径。若支持写入，补齐暂存签名、最终包深验、启动及还原。分别记录管理器运行架构和客户端二进制架构 |
| P0-3 Claude 权限 | [汉化预检](../../crates/workbench/src/coordinator/claude.rs#L55)在拿锁前通过 PATH 找 `codesign`，仅输出命中 `com.apple.security.virtualization` 时拒绝。执行异常、非零退出或无法解析时仍可能继续。[进程内入口](../../crates/adapters/claude/src/portal_patch.rs#L464)另有明确的 Mac 禁令 | 在锁内核对同一目标，用系统绝对路径、退出状态和结构化权限结果判断。发现受限权限或无法判明时，手动及自动汉化均零改动，提示替代入口。即使本地重签成功，也要独立验证登录和 Cowork |
| P0-4 应用删除范围 | [清理候选](../../crates/workbench/src/deep_clean/roots.rs#L605)按文件名枚举两个 Applications 目录，三个应用各自的多份安装共用 `official` 组。[Codex 列表](../../crates/workbench/src/deep_clean/roots.rs#L1003)仅列 `Codex.app`，漏新名。未按发现时的 Bundle ID 逐一核对。[Claude 界面](../../src/features/lifecycle/deepCleanState.ts#L94)也漏掉 `macos-app`。[执行](../../crates/workbench/src/deep_clean/mod.rs#L803)会递归删除，与设计里的废纸篓语义不同 | 对每个物理安装独立预览、选择、锁定并在执行前复核身份和路径。排除 Classic、IDE、同名异物、换包及链接。确定废纸篓或其他可恢复的卸载方式，写明失败和取消行为。未选中的另一份应用、备份和历史均应不变 |
| P0-5 钥匙串清理 | [深度清理](../../crates/workbench/src/deep_clean/platform.rs#L640)用服务名查找和删除，无法区分同服务多账号，查询失败也可能表现为找不到。与 [CCA 凭据库](../../crates/engines/connections/src/vault/macos.rs)分属两条路径 | 区分未找到、拒绝、锁定及多匹配，无法唯一定位就跳过。单独确认后只清明确选中的测试项。保护其他账号、CCA 线路和未选客户端。另验保留数据在清理后仍可读取 |
| P0-6 Codex 包内插件译文，条件性 | [插件扫描](../../crates/adapters/codex/src/plugins.rs#L95)写死小写 `resources`。实际是 `Contents/Resources`。大小写敏感卷可能漏扫，若命中译文则[编排层](../../crates/workbench/src/coordinator/codex.rs#L648)放进 `extra_writes`，[事务预检](../../crates/engines/electron-state/src/tx.rs#L147)会拒绝包内额外写入，可能阻断整次汉化 | 先确认实包是否有命中的 `plugins/openai-bundled`。处理时将受封印资源纳入同一签名、备份和恢复流程，或显式跳过该部分并告知。保留事务拦截，补两种卷上有、无目标文件的用例 |

## 3. 还需开发或明确支持范围

P1 影响对应用户流程。建议先保证入口准确、操作可撤销，再决定是否新增原生功能。P2 用于完善回归与交付。

| 编号 | 代码核对结果 | 建议处理与验证 |
| --- | --- | --- |
| P1-1 下载与安装 | [镜像示例](../../mirror-kit/upstream-sources.example.json)里的 Codex 只有 arm64 ZIP，Antigravity 两架构均是 ZIP，Claude 两架构指向同一 universal DMG。示例不代表线上库存。[动作策略](../../crates/workbench/src/installer_trust.rs#L111)和[扩展名](../../crates/workbench/src/download.rs#L209)仅让匹配架构、可信固定清单的原生 DMG/PKG 进入[系统打开](../../src-tauri/src/portal.rs#L400) | 核对实际发布目录、平台与包内架构、产品、版本、摘要和签名。ZIP 目前按下载后手动安装验，明确 Intel 缺项。若要一键更新，另补保留链接、可执行位、来源属性及回滚的包级发布。分清下载完成、已打开、安装已确认 |
| P1-2 安装后对账 | [Codex 版本查询](../../crates/workbench/src/installer_trust.rs#L278)无条件查 Windows Store，[非 Windows 为空](../../crates/workbench/src/store_upgrade.rs#L551)。[扫描](../../crates/workbench/src/scan.rs#L94)主要用 ASAR 内部版本。原生[安装意图](../../crates/engines/installer/src/native_installer.rs#L155)在再次发起时对账 | 增加 Mac 原生发现，核对 `CFBundleShortVersionString`、`CFBundleVersion`、ASAR 与源版本。补取消拖装、只挂载、安装后重扫、重启、旧版拒绝、多安装及升级后的状态收尾。防止把同名旧包当新包 |
| P1-3 原生卸载与路径 | [受管卸载](../../crates/workbench/src/coordinator/lifecycle.rs#L867)没传[原生驱动](../../crates/engines/installer/src/uninstall.rs#L1068)。深清另走文件列表。部分 [Windows 目录规则](../../crates/workbench/src/deep_clean/roots.rs#L95)和[注册表文案](../../src/features/lifecycle/DeepCleanSection.tsx#L389)仍可出现在 Mac 路径上 | 区分受管、外部安装及单独 CLI 的卸载入口。按平台筛选候选，核对 Library 内 1P、3P、IDE、缓存、VM、历史和自定义目录归属。默认保留个人数据，避免把备份一起清掉 |
| P1-4 定制构建轻量入口 | [打包检查](../../scripts/check-portal-bundle.mjs#L23)仅 Win/Linux 允许 portal 配置。Mac 的 [Opened](../../src-tauri/src/lib.rs#L312) 进入[只接受 cca 的收件箱](../../src-tauri/src/connections.rs#L271)。[静态包](../../src-tauri/src/portal_package.rs#L46)、[Node 侧栏](../../src-tauri/src/portal_package/sidebar/navigation.cjs#L9)及[原生 MCP](../../src-tauri/src/cli_helpers.rs#L413)仍可能提供 `cca-portal://` 链接 | 首版可改为经过发行版校验的 `cca://` 主窗口预览，并隐藏没有接收端的动作。若要求独立轻窗，则连同打包、分发、事件路由和窗口生命周期一起补齐。既有 Services 走 `cca://`，可独立验 |
| P1-5 Claude 会话 | [连接编排](../../crates/workbench/src/coordinator/connections.rs#L585)只在 Windows 定位 1P 根，Mac 不会运行 Desktop 1P ↔ 3P 的 Code 会话同步 | 实机确认账户、组织、项目目录和索引格式，补冲突、删除标记、并发追加与失败可见性，或明确两边历史分开。Claude Code CLI 自身的会话续接单独验 |
| P1-6 Antigravity 状态 | [普通网关](../../crates/engines/connections/src/profiles/antigravity.rs)的依据是 Windows 2.40.0。[状态与切换](../../crates/workbench/src/coordinator/connections.rs#L346)还会尝试同步[注入插件元数据](../../crates/workbench/src/coordinator/antigravity_portal.rs#L134)，[插件专用密钥](../../crates/engines/connections/src/vault.rs#L119)的非 Windows 写删为空操作 | 给插件专用同步加平台与能力判断，避免生成无效密钥引用。单独验常规 Keychain 与客户端网关。另查[默认缓存根](../../crates/adapters/antigravity/src/lib.rs#L218)同时含 App 和 IDE 时，汉化、还原是否越过用户选择 |
| P1-7 版本兼容 | [规则](../../crates/workbench/src/compatibility_feed.rs#L47)按应用、版本和可选主 ASAR 摘要匹配，没有 OS、架构或 Claude 副包字段。[恢复](../../crates/workbench/src/compatibility/reconcile.rs#L176)仅限制进程内插件为 Windows，语言自动恢复仍可运行 | 分开记录平台实测结论，防止 Windows 的版本级“已验证”在 Mac 被误读。必要时细化规则，保留本机签名、权限和结构检查。验证同版本不同包、升级覆盖、移位、改名、禁用恢复和手动还原 |
| P1-8 CLI 与界面 | [Codex CLI](../../crates/adapters/codex/src/lib.rs#L111)只查 PATH，[Claude Code](../../crates/adapters/claude/src/lib.rs#L190)有用户目录和 Homebrew 回退。[入口页摘要](../../src/features/connections/ClientPortalPage.tsx#L237)只看进程内标记，可能显示“未装配置插件” | 以 Finder 启动的正式包验证可执行位置、权限、配置根与实际调用一致。列清 CLI 发现、下载和安装各自支持范围。分开显示平台不支持、未安装、外部插件无法检测 |
| P1-9 对外分发 | [发布工作流](../../.github/workflows/release.yml)构建管理器的双架构 DMG，仓库中未见该流程配置 Developer ID 签名、公证、装订及下载后的系统验收。[默认配置](../../src-tauri/tauri.conf.json)共用应用标识和协议 | 确定最低系统版本、Intel 支持等级、默认构建与定制构建能否并存。独立核验 CCA 的签名、公证、图标、版本和升级。内部试验包明确渠道限制。发布证明、CCA 分发签名、第三方原包验签和本地修改后的重签分别留证 |
| P2-1 自动化覆盖 | [恢复用例](../../crates/workbench/src/compatibility/reconcile.rs#L5)、[桌面深度核验](../../src-tauri/tests/deep_verification_webview.rs)、[轻窗](../../src-tauri/tests/local_portal_webview.rs)、[协议派发](../../src-tauri/tests/desktop_protocol_delivery.rs)、[历史核验脚本](../../scripts/check-uninstall-history.mjs)均有 Windows 专项 | 补 Mac 恢复夹具、WKWebView、签名包、历史前缀校验和性能脚本。临时目录遇到系统路径别名时，先正规化测试根，保留业务路径校验。将实际运行数和跳过项一起记录 |

## 4. Mac 首轮环境与执行顺序

| 轮次 | 环境 | 退出条件 |
| --- | --- | --- |
| A 原件与管理器 | Apple Silicon 原生 arm64，独立标准用户，当前系统，分别安装默认构建和锁定配置的测试包。先用系统工具采样，再启动 CCA | 记录两种配置的构建与首次启动结果、三端原包清单、进程样本及所有阻断原因。没有历史偏好、旧备份和真实凭据参与 |
| B 隔离验证 | 仅用可丢弃的客户端、合成历史和测试凭据。覆盖 `~/Applications`、`/Applications`、两处并存、不可写目录、带空格及中文路径、区分与不区分大小写的卷 | P0 按功能解决后再开相应写入，逐端证明成功路径可还原、拒绝路径零改动。测试卸载时隔离整个用户环境，仅换一个应用副本不足以隔离 Library 和钥匙串 |
| C 跨版本复测 | 同一安装位置准备前一可用版与当前版。另测 Intel 原生 x64、Apple Silicon 上的 x64 CCA，以及决定支持的最低系统版本 | 逐架构列明可安装、只读、可写、可还原的范围。缺物理 Intel 或缺某端官方包时标为未验或不提供，不用转译结果替代原生结果 |
| D 发布候选 | 用实际分发渠道下载的 DMG，在新的标准用户环境安装。联网服务使用获授权的测试端点和限定预算 | Gatekeeper、首启、升级、协议、凭据延续、客户端升级恢复、卸载和隐私全部有对应结果。对外说明列明不支持项和未验项 |

**原件采样**。对每个候选包重复以下只读检查，先记录退出码和结果，再做下一项。示例路径需替换为实际路径。只保存脱敏摘要，不提交客户端原包、完整权限输出或账号数据。

```sh
sw_vers
uname -m
app="/Applications/ChatGPT.app"
plist="$app/Contents/Info.plist"
for key in CFBundleIdentifier CFBundleExecutable CFBundleShortVersionString CFBundleVersion
do
  /usr/bin/plutil -extract "$key" raw -o - "$plist"
done
exe="$(/usr/bin/plutil -extract CFBundleExecutable raw -o - "$plist")"
/usr/bin/file "$app/Contents/MacOS/$exe"
/usr/bin/codesign -dv --verbose=4 "$app"
/usr/bin/codesign --verify --deep --strict --verbose=2 "$app"
/usr/sbin/spctl --assess --type execute --verbose=4 "$app"
/usr/bin/codesign -d --entitlements - --xml "$app"
for item in "$plist" "$app/Contents/Resources/app.asar" "$app/Contents/Resources/ion-dist.asar" \
  "$app/Contents/Resources/webview.asar" "$app/Contents/Resources/default_app.asar" \
  "$app/Contents/MacOS/$exe" "$app/Contents/_CodeSignature/CodeResources" \
  "$app/Contents/Frameworks/Electron Framework.framework/Versions/Current/Electron Framework" \
  "$app/Contents/Frameworks/Codex Framework.framework/Versions/Current/Codex Framework"
do
  if test -f "$item"
  then
    /usr/bin/shasum -a 256 "$item"
  fi
done
```

上述摘要用于定位差异。正式写入前还要保存整个包的相对路径、文件类型、内容摘要、执行位和链接目标，另记所有者、ACL、扩展属性及隔离属性变化。记录实际 Framework 版本目录、各架构切片和摘要槽数量。预检自身失败时记录失败，不据此判定没有受限权限。

## 5. 实机验收表

2026-12-20 的 Mac 实测请查[逐项验收](macos-acceptance-2026-12-20.md#逐项验收)及[安装与升级复验](macos-acceptance-2026-12-20.md#安装与升级复验)。本表保留交接时的详细测试要求。

每行按实际构建和宿主版本分别打勾。建议结果值为通过、失败、受阻、未测、按设计不支持。对于明确拒写的场景，通过标准是操作被拒且原件完整，不计入成功汉化的版本。

### A. 管理器、发现与系统行为

- [ ] **A1 安装与升级**。两种构建配置分别检查 DMG、拖入 Applications、首次启动、离线重启、覆盖旧版、移除应用后残留。核对架构、图标、菜单、版本、Bundle ID、URL Types、签名、系统评估和公证结果。保持系统默认保护设置。若两种配置同时安装，确认由谁接收链接，配置不匹配时须拒绝请求。
- [ ] **A2 安装识别**。分别放置 `Codex.app` 和 `ChatGPT.app`、`Claude.app`、`Antigravity.app`。测试两处均完整、系统包残缺、仅用户包、空目录、同名错误 ID、Classic 与 `com.google.antigravity-ide`。区分缺失和不完整，核对实际启动位置、备份归属及选中路径。另测旧 `CODEX_HOME/zh-cn-patched` 残留。
- [ ] **A3 进程守卫**。核对[实际使用的 ps 输出](../../crates/workbench/src/process_guard.rs#L1198)和 UI。覆盖主窗口关闭但未退出、只剩 Helper、Cowork、语言服务、原生 CLI、Node/Bun、多个安装、无法获取路径和权限不足。运行中拒绝冲突写入，取消关闭不修改文件。明确同意后只关闭匹配的隔离目标，复查新进程，保护其他副本与无关进程。
- [ ] **A4 桌面与隐私**。正式包 WKWebView 验侧栏和底栏、最小窗口、缩放、深浅色、中文输入法、弹窗焦点、键盘导航、⌘ 数字键、⌘⇧P、输入框不抢键、⌘Q、红色关闭按钮、Dock 再打开。提交中拦截退出，取消与进度一致。隐私模式检查路径、端点、密钥、余额、模型、错误和导出日志。
- [ ] **A5 管理器协议**。从 Finder、浏览器或系统打开单条合法 `cca://`，覆盖冷启动、已运行、最小化、窗口关闭后、重启系统后。只唤醒主窗口并出现一次预览。拒绝多 URL、非法参数、错误客户端、错误发行版、重放和过期确认。取消前后配置摘要一致。保留官方客户端及 `ccswitch://` 原有关联。
- [ ] **A6 下载与升级**。逐端逐架构测目录默认选择、固定与未固定来源、镜像切换、断网续传、取消、校验失败、文件被替换、Finder 定位、跨架构和同版/降级。ZIP 不进入 Windows 导入器。分别验证 DMG/PKG 打开后取消、安装后重扫与重启，记录实际安装版本。

### B. 三端汉化、签名与还原

先做三端共有的 B1，再执行对应客户端专项及 B5–B7。每个可写客户端至少用一份真实原件完整跑通一轮。不同架构或签名布局单列。

- [ ] **B1 共同流程**。校验发布者和基线 → 首次备份 → 汉化 → 最终落盘包深验 → 冷启动和核心操作 → 重复同语言 → 切换简中、台繁、港繁 → 完整还原 → 再启。核对备份不被覆盖、无重复注入、无误译用户内容，配置的无关项保留。区分本地重签与原厂签名。还原后全包字节、链接、执行位、原签名和系统评估回到原件状态。
- [ ] **B2 Codex**。核对[按版本和摘要启用的专项](../../crates/adapters/codex/src/native_menu.rs#L80)是否命中。逐项查 macOS 菜单、快捷键、用量与额度、渲染语言、侧栏、设置、插件市场和对话。测包内插件元数据有无命中、`desktop.localeOverride` 原值及用户中途修改。还原不得覆盖后改的模型、项目、注释和语言值。
- [ ] **B3 Claude**。先验受限权限或探测失败的零写入，原版登录和 Cowork 仍可用。只有允许修改的版本再验[主副包专项](../../crates/adapters/claude/src/reviewed/mod.rs)、单包或双包布局、菜单、语言白名单、设置、订阅信息、Token 计数、Code、Cowork 及 3P。禁止进程内门户注入，受限版本转验外部入口。
- [ ] **B4 Antigravity**。区分 App 和 IDE，核对[精确锚点与结构回退](../../crates/adapters/antigravity/src/asar_patch.rs#L108)。检查菜单、独立窗口、动态 DOM、输入框、用户消息与代码块。同版本摘要未命中时不得套用固定入口或专用菜单补丁，结构分析无法唯一定位时拒写。纯 ASAR 模式遇活动 Framework 槽要拒写，重复执行也要拒绝。成功时 Framework 保持原样，本地重签涉及的主程序和资源封印单列。核对清缓存范围。
- [ ] **B5 完整性与故障**。[Framework 探测](../../crates/engines/electron-state/src/baseline.rs#L523)目前查 `Versions/A`。实测 XML / 二进制 plist、无完整性字典、活动槽、通用二进制多槽、其他版本目录、包内相对链接和越界链接。模拟磁盘不足、签名失败、只读、准备中断、提交中断、恢复中再中断、外部换包及跨发行版争锁。重启两次验证回滚或收尾、冲突保留现场、每笔审计恰好一次。
- [ ] **B6 升级恢复与热更新**。实际走一次官方更新或原包覆盖。运行中延后，退出重扫后只恢复有历史且允许的语言，Mac 不自动注入 Windows 插件。验证兼容规则禁用、最低版本、签名源损坏、离线、过期、关闭同步、关闭恢复、还原后不再恢复。改名和跨目录安装不得误套旧备份。主副包任一变化要重检。
- [ ] **B7 性能和缓存**。同一台 Mac 分别记录冷启动、完整扫描、重复扫描、重启后复用、首次与重复汉化、还原的耗时、峰值内存和临时空间，分开计签名和拷贝时间。[缓存密钥](../../crates/workbench/src/analysis_cache/seal.rs#L96)须为当前用户私有的 0600 普通文件。损坏、权限不符或换包后回退到重新分析，不复用陈旧结果。核对 `~/Library/Application Support/CCA-Shared-State` 中的事务和备份不被缓存清理波及。

### C. 连接、历史与模型核验

- [ ] **C1 钥匙串**。在独立用户下对 CCA 的 `org.cca-app-manager.connections` 验首次授权、大记录分块、覆盖、空值、删除、锁定、拒绝、注销重登、升级或更换签名后的读写。失败时不丢官方槽、不误报成功。检查客户端必需配置的权限，审计、备份清单、诊断和导出包不得泄露密钥。
- [ ] **C2 四个配置目标**。Codex、Claude Desktop、Claude Code、Antigravity 分别执行官方 → A → 同地址不同密钥 B → 官方 → 已保存 A。覆盖只保存、立即应用、取消、保存后编辑、删除、客户端运行、预览后外部修改、提交中断和恢复。重启后以真实客户端请求目标与历史可读性确认，锁定版验证主机限制与切回官方。
- [ ] **C3 Codex**。比较 Finder、Dock、终端下的 `CODEX_HOME`、`config.toml`、`auth.json` 存在与缺失、真实登录与凭据刷新。验证 SQLite、活动与归档 JSONL、索引、fork / resume、离线回切及并发追加。与 Desktop 共用目录时 CLI 也要纳入写入保护。
- [ ] **C4 Claude**。Desktop 查 `~/Library/Application Support/Claude` 和 `Claude-3p/configLibrary`、用户与机器 [MDM 策略](../../crates/engines/connections/src/desktop_policy.rs#L163)、他人配置保留、重启后实际模式、账号与会话可见性。Code 查 `CLAUDE_CONFIG_DIR`、模型映射、环境变量、原有 helper、会话续接和索引冲突。P1-5 单独记录。
- [ ] **C5 Antigravity**。在 `~/.gemini/config/config.json` 验原生网关的 OpenAI / GenAI、模型发现、默认模型、Google OAuth 回切。保留插件、会话、分组、技能和其他设置。检查无多余进程内插件状态。
- [ ] **C6 导入和余额**。分别验本地公开配置及 CC Switch 数据库只读发现、手动粘贴链接或 JSON、受开关控制的 `cca://v1/import`。测试活动数据库、重复线路、禁用、取消、无密钥预览和授权边界。验余额、独立验 Key、低额、超时、401、失焦遮罩、切线后的迟到响应和只显示公开链接的降级状态。
- [ ] **C7 模型核验**。先用回环服务覆盖 OpenAI Responses、Claude、Gemini 的 L0 列表、L1 缓存计量、L2 长上下文、L3 独立基线。核对预算确认前零请求、取消、重定向拦截、目标和基线凭据隔离、切页、清空密钥及脱敏审计。经授权的服务商 HTTPS、真实额度与账务另记，示例域名不作为线上通过证据。

### D. 客户端入口与替代方案

[前端插件判断](../../src/features/connections/configPlugin.ts#L75)和[恢复逻辑](../../crates/workbench/src/compatibility/reconcile.rs#L176)明确把三端进程内配置插件限定在 Windows。Mac 先验外部入口。原侧栏注入、注入式余额助手、Windows 托盘和进程内热切换如需移植，应另立需求。使用默认配置时，确认没有定制入口。使用定制配置时，只验证配置开启的功能。

- [ ] **D1 系统服务**。按[导出逻辑](../../src-tauri/src/portal_package/mac_services.rs)分别生成 Codex、Claude 的 `.workflow`，在隔离用户的 `~/Library/Services` 安装并启用。只在对应宿主显示，冷、热启动均只进入切回官方预览，取消无写入。移除后重开宿主确认菜单消失。
- [ ] **D2 Codex**。分开验静态市场、Node 兼容侧栏和[原生 stdio MCP](../../crates/workbench/src/coordinator/codex_native_mcp.rs#L105)。运行市场添加命令并在宿主实际安装，验证管理器关闭后的可用范围、Unix socket 和配对文件权限、失焦清空、隐私心跳及不可用时的提示。移动或升级 CCA 后重验 `.mcp.json` 的绝对路径，验证重复部署、移除插件和本地市场。
- [ ] **D3 Claude**。标准版验本地 `.mcpb`、公开链接、远程 MCP 和账户面板。3P 单列连接器预注册、OAuth 回调、重启和会话入口。Claude Code 验 [statusLine](../../crates/workbench/src/coordinator/claude_statusline.rs#L83) 安装、重复、升级、移除与保留用户自定义命令。含空格路径和离线启动都要覆盖。
- [ ] **D4 Antigravity**。[App 主动安装](../../src-tauri/src/portal.rs#L656)在修复版 8 已支持 Mac。验主动安装、重复保护、导出 ZIP、手动放入 `~/.gemini/config/plugins`、首装、启停、重启、已登录时的全页面与右侧面板。配置了真实测试连接器才验账户查询。IDE 用单独的 VSIX 验状态栏、重载和卸载，互不影响。
- [ ] **D5 链接闭环**。逐个点击实际导出包里的余额、官网、切回官方、已保存线路等可见动作。P1-4 未处理前，依赖 `cca-portal://` 的动作记为受阻。处理后验无重复窗口、授权前不写、失效请求不执行，隐藏入口也不能通过 IPC 越权安装。

### E. 卸载、清理与证据

- [ ] **E1 只读预览**。对三端分别预览仅缓存、清理痕迹、卸载并清理、L4。核对 L1 每个安装与 CLI、L2 备份和事务、L3 缓存、登录状态与钥匙串、L4 个人数据。预览不得实施清理。切换客户端、更换选择或刷新后旧确认失效，L4 单独二次确认。
- [ ] **E2 隔离执行**。P0-4、P0-5 对应能力通过后，仅用测试副本执行。构造软链、换包、重叠根、未完成事务、权限拒绝、进程重启和局部失败。执行列表不得扩大，失败停止相关后续删除，显示可恢复状态，复扫和审计与实际删除一致。
- [ ] **E3 数据保留**。逐端比较执行前后的历史数量、缺失数、原长度范围内字节摘要和仅追加数。Codex 查活动、归档、索引和数据库，Claude 查项目、文件历史、1P、3P 与本地会话，Antigravity 查 conversations、brain、knowledge 和 IDE 历史。活动数据库另做一致性与重启可读性验证。凭据清理和 L4 仅用可丢弃样本，核对其他账号和未选应用不变。
- [ ] **E4 报告与发布**。验证审计轮转、隐私导出、配置健康和诊断。复核两份 DMG 文件名、架构、SHA256SUMS 与来源证明。用最终下载产物重跑 A1、A5 及已开放的关键操作，避免只验开发包。

## 6. 可复用命令与签收记录

**当日 Windows 定向回归**。下列命令在当前工作区共通过 24 项 Rust 测试和 11 项前端测试。仅统计指定目录和过滤条件的结果，包含跨平台对照用例。未运行全工作区回归。模拟签名器、模拟 Opened 事件、Services 包结构和 happy-dom 都无法证明 macOS 实际行为。

```sh
cargo test --offline --locked -p asar-core -p adapter-codex -p adapter-claude -p adapter-antigravity -p electron-state -p workbench --lib -- macos retention_signing parses_unix_ps
cargo test --offline --locked -p workbench --test suite_a_claude_antigravity -- macos
cargo test --locked --offline -p cca-app-manager --lib -- mac_services protocol_activation::tests::packaged_scheme
cargo test --locked --offline -p cca-app-manager --test build_flavor -- installers_register_the_runtime_protocol_only_for_supported_portal_builds
node node_modules/vitest/vitest.mjs run --environment happy-dom --dir tests/frontend -t 'macOS|ARM64|ASAR in-process|config plugin' --reporter=default
```

**Mac 构建基线，待执行**。在包含本轮全部源码的独立检出目录，从仓库根运行。按 CI 使用 Node 24、稳定版 Rust 和 Xcode Command Line Tools。两种发行配置用不同输出目录，避免同名 DMG 互相覆盖。下列命令默认生成本机架构的测试包。Mac 锁定版目前也用默认打包配置。

```sh
unset CCA_FLAVOR_CONFIG CCA_FLAVOR_LOGO_PATH
ulimit -n 8192 || ulimit -n
npm ci
npm run build
npm run test:privacy
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo check --workspace --all-targets --locked
npm run tauri:build -- --bundles dmg --ci -- --locked

(
  export CCA_FLAVOR_CONFIG="$PWD/src-tauri/tests/fixtures/portal-locked.json"
  export CARGO_TARGET_DIR="$PWD/target/mac-locked"
  cargo clippy -p cca-app-manager --all-targets --locked -- -D warnings
  cargo test --locked -p cca-app-manager --test build_flavor --test connections_ipc --test ipc_contract
  npm run tauri:build -- --bundles dmg --ci -- --locked
)
```

**原生专项，待执行**。仅限隔离用户。第一项会创建、覆盖和删除临时 Keychain 条目。后两项要求对应的真实 CLI 绝对路径，Claude 还需 Node。使用合成回环服务，Codex 用文件凭据，真实登录另验。每条都核对实际运行数，零用例不能算通过。

```sh
cargo test --locked -p connections --lib native_credential_store_roundtrips_binary_overwrites_and_deletes_disposable_entry -- --ignored --test-threads=1
CCA_TEST_CODEX_BIN="$(command -v codex)" cargo test --locked -p connections --test switch native_codex_fork_and_offline_return -- --ignored --test-threads=1
CCA_TEST_CLAUDE_BIN="$(command -v claude)" cargo test --locked -p connections --test switch native_claude_resume_through_both_route_changes -- --ignored --test-threads=1
```

**每轮记录模板**。按用例和环境各留一行。证据使用脱敏截图、退出状态、汇总数字与原包摘要，避免包含用户目录、会话内容、原始深链、凭据或私有发行配置。

| 用例 | 系统与硬件 / 进程架构 | CCA 快照、发行版与 DMG 摘要 | 客户端版本、架构与安装位置类型 | 实测结果及差异 | 证据 / 问题 / 复测 |
| --- | --- | --- | --- | --- | --- |
| 待填 | 待填 | 待填 | 待填 | 未测 | 待填 |

建议先交付三端原包清单、两种 CCA 安装记录和每项 P0 的复现结果，再按客户端分别决定开放哪些写入。签收时将“可安全拒绝”“可成功写入并还原”“可公开分发”分列。
