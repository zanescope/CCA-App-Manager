# CCA-App-Manager 全仓深度审查与分阶段重构蓝图

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md) · [M2.5 架构整固](architecture-review-m2.5.md) · [客户端适配与词库](localization.md) · [客户端快捷入口](client-portal.md) · [兼容源协议](compatibility-feed.md) · [接口配置与发行版定制](connections.md) · [安装生命周期](lifecycle.md)

- **定稿日期**：`2026-12-26`（基于 `HEAD 9dc8154` + 当前工作区在途修改文件 + `origin/macos-acceptance-wip` `53f57e2` 实机验收分支交叉复核定稿）
- **前置铁律**：严格遵守 [AGENTS.md](../../AGENTS.md)——未经用户明确指定目标版本，绝不修改工作区、前端、Tauri、锁文件或安装包中的管理器版本号；兼容数据签发与管理器发布分别独立确认；文档与代码统一使用项目名称 `CCA-App-Manager`，按构建配置、平台或已启用功能区分差异。

---

## 导读：核心结论与五阶段路线速览

当前代码库的核心事务底座（WAL 日志、Windows 官方双签溯源、AST 汉化框架、DNS 固定传输）已经成型，但在**多能力叠加、跨版本演进、多端状态同步和跨平台落地**上存在五处结构性瓶颈：

1. **汉化与配置插件互相覆盖**：汉化和进程内插件各自基于现网 `app.asar` 改写再手工拼接字符串，重汉化会冲掉插件钩子，单独关汉化或卸插件容易误伤另一方或残留副包修改。
2. **单版本硬编码阻碍跨版本兼容**：多处逻辑绑定了单一版本的字节偏移、打包哈希或压缩变量名，既无法稳定覆盖最近 **5 个稳定版本（`N .. N-4`）**，遇到任何未收录的未知新版（`N+k`，不限版本跨度）也缺少安全的自动试探与熔断保留机制。
3. **管理器与端内插件状态分叉（脑裂）**：Antigravity 的网关配置、Codex 的运行中 `app-server` 以及门户的「待应用密钥（Pending）」在管理器和客户端内部各写各的，切线、改 Key 或回滚时容易报冲突甚至丢配置。
4. **多副本识别与安全边界存在漏洞**：父目录软链/联接点检查在目标文件已存在时被提前跳过；多安装副本在卸载和关进程时未精确绑定物理目录，可能误关或误卸另一份副本。
5. **在途新功能与跨平台分支尚未闭环**：工作区新增的「管理器自更新」「Claude 模型桥接（`models.cjs`）」「Claude 内置运行时准备」存在编译报错、国内代理拼错域名、流式响应无内存上限等阻塞缺陷；`origin/macos-acceptance-wip` 已在 Mac 实机跑通的加固成果也需无损合入主线。

### 五阶段推进全景图

```mermaid
flowchart LR
    P0["Phase 0 · 基线止血与分支合流<br/>修编译阻断 / 补路径与内存漏洞<br/>合入 Mac 已验成果 / 打通自更新与本机回环"] --> P1["Phase 1 · 共享底座与状态统一<br/>落地 AsarOverlay 单事务组合<br/>统一实例锁与卸载 / 收口 Antigravity 与门户状态"]
    P1 --> P2["Phase 2 · 五版本目录与受控回退<br/>内嵌 5 版目录与有界包缓存<br/>兼容源单调否决保留 / 配置与 SQLite 快照回退"]
    P2 --> P3["Phase 3 · 五版兼容与新版自动试探<br/>全面语义 AST 化解绑固定哈希<br/>Fuses/.jsc/SRI/ICU 校验与 L0-L2 预探测"]
    P3 --> P4["Phase 4 · 跨架构补齐与清退提速<br/>Windows ARM64 原生支持 / Linux 桌面收口<br/>缓存与审计提速 / 迁移测试后清退死代码"]
```

---

## 一、实施基线与八条不可破坏的红线

### 1.1 代码与跨分支合并基线

1. **当前工作区基线**：`HEAD`（`9dc8154`）叠加工作区约 **100 个在途修改与新增文件**（涵盖 `manager_update.rs`、`src/features/updates/*`、`claude/src/portal/models.cjs`、`claude/src/portal_patch/model_hooks.rs`、`portal-main-helpers.cjs`、`claude_runtime/*`、`ClaudeRuntimeDialog.tsx` 等）。重构必须在保留在途业务功能的前提下就地修复，严禁丢弃未提交成果。
2. **macOS 实机分支合流基线**：远端 `origin/macos-acceptance-wip`（`53f57e2`，与当前分支自 `8dd616ef` 分叉）已完成 147 个文件的 Mac 实机加固并通过 15/29 项真机验收。两边共有 **43 个同改文件**（其中 **9 个文件存在同区间改动**：`installer_trust.rs`、`test-codex-renderer.mjs`、`deep_verification_webview.rs`、`useWorkbench.ts`、`ClientLocalizationCard.tsx`、`clientMetadata.ts`、`useLocalization.ts`、`workbench.test.jsx` 及需重新生成的 `generated.ts`）。Phase 0 须按 **2.3 节清单**逐项吸收其成果，避免重复造轮子或合并回退。

### 1.2 八条磁盘兼容与数据安全红线（R1–R8）

以下红线直接关系到老用户升级后备份、钥匙串、配置和会话数据能否正常读取，任何阶段均不得违反：

| 红线 | 直白规则说明 | 关键代码位置 |
|---|---|---|
| **R1 · 状态目录哈希不变** | 比较 `flavor_id` 时可忽略大小写，但**派生 `<SharedStateRoot>/flavors/<sha256>` 目录名和旧 `root_id` 时必须保留原始字节**，绝不能先转小写再算哈希，否则已上线定制版的备份与钥匙串会全部失联。 | [workbench/src/lib.rs:14-20](../../crates/workbench/src/lib.rs#L14-L20)<br>[compatibility_feed.rs:375-413](../../crates/workbench/src/compatibility_feed.rs#L375-L413) |
| **R2 · 落盘事务动作名不变** | 修复 `"claude-claude-portal-*"` 双重前缀时，**只改内存进度条标签与前端展示映射**，不改 `TxJournal.action` 和 `AuditRecord.action` 的落盘字符串，保证未完结日志和历史审计可读。 | [journal.rs:497-525](../../crates/foundation/tx-engine/src/journal.rs#L497-L525)<br>[electron-state/src/tx.rs:35-45](../../crates/engines/electron-state/src/tx.rs#L35-L45) |
| **R3 · 旧版便携暂存屏障兼容** | 清理 M2.1 遗留写入逻辑前，保留对 `portable-staging.json` v1 屏障文件的只读识别与恢复入口；存在未结算事务时严禁清理关联备份或缓存。 | [portable_publish.rs:103-170, 964-1008](../../crates/engines/installer/src/portable_publish.rs#L103-L170) |
| **R4 · 备份清单与 8KiB 意图上限** | `BackupSetManifest` 保持 `schema_version == 1`；`Intent` JSON 新增字段一律加 `#[serde(default)]` 并在写入前校验总大小 `< 8192` 字节，**动态探测的降级跳过明细只存内存报告，不塞进 `Intent` 文件**。 | [baseline.rs:1219-1279](../../crates/engines/electron-state/src/baseline.rs#L1219-L1279)<br>[preferences.rs:85-99](../../crates/workbench/src/compatibility/preferences.rs#L85-L99) |
| **R5 · 旧版 Codex 侧栏升级必先还原** | 现网检测到 Codex `InstallMarker` v1/v2 时，必须先从有效 `BackupSet` 还原出干净的原版 ASAR，核验通过后再应用 v3+ 补丁，严禁在旧残片上直接叠打。 | [account_portal.rs:1181-1202](../../crates/adapters/codex/src/account_portal.rs#L1181-L1202)<br>[codex_account_sidebar.rs:205-221](../../crates/workbench/src/coordinator/codex_account_sidebar.rs#L205-L221) |
| **R6 · 切回官方不得抹除用户自增配置** | 事务崩溃回滚使用整文件预像（`preimages/`）；但长期跨会话的「切回官方」或「端内改 Key」**只能记录并还原管理器受管字段**，绝不能把用户切线后自行添加的 TOML 配置、MCP 或 OAuth 凭据吞入快照并在回切时删掉。 | [portal_key.rs:194-222](../../crates/engines/connections/src/switch/provider_library/portal_key.rs#L194-L222)<br>[profiles/codex.rs:421-447](../../crates/engines/connections/src/profiles/codex.rs#L421-L447) |
| **R7 · 网关地址与密钥同代绑定** | 网关 URL、协议与 API Key 必须绑定同一版本号（代次）成套生效：严禁在更新凭据槽中断时把新 Key 发往旧 URL，也严禁主线路探测失败时悄悄用备用分组 Key 接管当前对话。 | [antigravity_portal.rs:269-288](../../crates/workbench/src/coordinator/antigravity_portal.rs#L269-L288)<br>[models.cjs:116-138](../../crates/adapters/claude/src/portal/models.cjs#L116-L138) |
| **R8 · 只读扫描与预探测零副作用** | 扫描客户端、读取连接状态、预览变更和后台兼容性试探必须是 **100% 纯只读操作**——不得顺手改写配置文件、猜测写入默认 `ZhCn` `Intent`、替换凭据或清理缓存。 | [connections.rs:448-468](../../crates/workbench/src/coordinator/connections.rs#L448-L468)<br>[reconcile.rs:196-225](../../crates/workbench/src/compatibility/reconcile.rs#L196-L225) |

### 1.3 企业受管策略与前向兼容边界

- **企业 MDM 策略保持严格闭集白名单**：[desktop_policy.rs:1-190](../../crates/engines/connections/src/desktop_policy.rs#L1-L190) 检查的是操作系统级企业策略（Windows `Policies\Claude` 注册表、macOS `Managed Preferences`、Linux `/etc/claude-desktop/managed-settings.json`），其 15 键非推理策略白名单**维持 fail-closed 不变**，遇到未知企业路由限制立即拒绝本地改写。
- **宿主配置文件放宽只读元数据容忍度**：仅在 [profiles/codex.rs:154-182](../../crates/engines/connections/src/profiles/codex.rs#L154-L182)（`[model_providers.cca_managed]`）与 [profiles/claude.rs:218-257](../../crates/engines/connections/src/profiles/claude.rs#L218-L257)（受管 `configLibrary/<UUID>.json`）的**只读识别阶段**，容忍客户端升级后自动补充的 `updatedAt` 等非路由元数据字段（不再因死板的字段总数断言误报配置冲突；未知认证/代理/Header 字段仍继续拦截）。

---

## 二、三端与跨平台架构边界

### 2.1 三端（Codex / Claude / Antigravity）核心差异对照

| 维度 | Codex | Claude | Antigravity |
|---|---|---|---|
| **安装轨道** | Windows：`msix-store`（只读）、`portable`（扁平化 `app/` + `LaunchCodex.exe` 环境隔离 + `.zip`/`.msix` 离线导入）；macOS：`.app`（无 Linux 桌面版） | Windows：`official-installer`（Squirrel `app-*`）、`msix-store`、`portable`（保留 `app/` 子目录）；macOS：`.app`；另含内置 Code Runtime 与独立 CLI | Windows：`windows-user`、`windows-system`（无便携克隆，多副本并存时禁应用内覆盖更新）；macOS：`.app`；Linux：`linux-portable`（区分独立 App 与 IDE） |
| **归档与完整性** | 主包 `app.asar` + 只读渲染包 `webview.asar` + 外置 `openai-bundled` 插件清单；Windows PE 64B 哈希槽；macOS 原生词表版零改包，旧版 `PlistAndFramework` | **主副双包** `app.asar` + `ion-dist.asar` 跨包符号联合分析；Windows `Claude.exe` 双 PE 槽；macOS 普遍含 Cowork 虚拟化权限受限 | **纯单包 `app.asar`**（当前 `exe_path = None` 零主程序改动，须补 Electron Fuses 预检防新版开启校验崩溃；macOS 遇活动框架槽或动态库验证即拒写） |
| **汉化机制** | ① 4 版本固定 SHA 快路径；② 通用 AST `enable_i18n` 与菜单替换；③ `split_renderer` 预加载桥接 `webview.asar`；④ `config.toml` `desktop.localeOverride` 双向合并（macOS `26.1215+` 原生词表版仅需写此项） | ① 双包跨模块 AST 替换；② `resources/i18n/` 壳层词表合并 + 5.3 万条 `jsonCatalog` + 语言白名单解锁；③ `mainView.js` 订阅页脚本；④ 单版 `reviewed` 偏移与 `token_count` | ① 4 版本 `preloadAnchors` 快路径 + `standalone_preload` AST 回退；② 注入 Shadow DOM 运行时翻译器（含代码与正文保护区）；③ 10 个原生模块菜单 AST 汉化；④ 多级缓存清理 |
| **配置插件与外部入口** | Windows 便携版进程内原侧栏（`account_portal` + `portal-<sha>.node` 两步确认）；跨平台市场 ZIP 与免 Node 原生 stdio MCP | Windows 进程内入口（`launcher.js` 顶层钩子绕过 `.jsc` + `mainView.js` + 1P↔3P 同窗重启 + `model_hooks`）；跨平台远程 HTTPS MCP、`.mcpb`、CLI `statusLine` 与 macOS Services | Windows 进程内底栏/侧栏（钩入 `main.js` 与 `languageServer.js` 热重启）；Windows / Linux / macOS 原生 `~/.gemini/config/plugins/` 一键安装、macOS Services 与 IDE VSIX |
| **连接切线与历史** | 改写 `config.toml` 与 `auth.json`，同锁同步 `state_*.sqlite` `threads.model_provider` 与 `sessions/**/*.jsonl` | 分管 CLI（`~/.claude/settings.json`）与 Desktop（`config.json` + `configLibrary/`），跨官方/第三方切线清洗/归档签名 `thinking` 块 | 改写 `~/.gemini/config/config.json` `gateway`（`openai`/`genai` 双协议），Windows 门户通过 `AGY_LLM_GATEWAY_*` 环境变量与系统钥匙串协同 |

---

### 2.2 跨平台（Windows / macOS / Linux）准入与运行边界

#### 1. Windows（`x64` 与 `arm64`）
- **严格区分四种架构身份**：① 操作系统原生架构（ARM64 Windows 上运行 x64 管理器属 WOW64/仿真场景）；② 管理器自身编译目标（用于管理器自更新选包）；③ 目标客户端宿主二进制真实 ABI（解析 PE COFF `Machine` **及 `IMAGE_LOAD_CONFIG_DIRECTORY64.CHPEMetadataPointer` 识别 `ARM64EC`/`ARM64X`**，与宿主同进程加载的 `.node` 必须 ABI 精确一致，不匹配立即 fail-closed 拒写；独立子进程 `LaunchCodex.exe` 按可用架构投递）；④ MSIX 包架构（同版本优先匹配系统原生 `_arm64__`，消除字典序 `'x' > 'a'` 恒选错 `_x64__` 的缺陷）。
- **构建与系统目录兼容**：构建脚本 [prepare-codex-sidebar.mjs:7-24](../../scripts/prepare-codex-sidebar.mjs#L7-L24) 与 [src-tauri/build.rs:23-43, 192-248](../../src-tauri/build.rs#L23-L43) 统一读取 Rust `TARGET` 与 `CARGO_TARGET_DIR`（禁用 `process.arch` 与硬编码 `../target/release`）；x64 进程禁用仅 32 位可见的 `Sysnative`，注册表与安装扫描补齐 `KEY_WOW64_64KEY`、`ProgramFiles` 与 `ProgramW6432`。

#### 2. macOS（`arm64` 与 `x86_64`）
- **官方发布者锚点与逐切片安全预检（Fail-Closed）**：三端官方 Team ID 固定为 Codex `2DC432GLL2`、Claude `Q6L2SF6YDW`、Antigravity `EQHXZ8M8AV`。在 `bundle_signing/policy.rs` 中对单架构及 Universal 双架构的**每一个切片**执行 `/usr/bin/codesign --architecture <arch>` 预检：凡含 Cowork 虚拟化权限（`com.apple.security.virtualization`）、强制动态库验证（`CS_REQUIRE_LV` / `CS_FORCED_LV`）、未声明 `disable-library-validation` 的强化运行时（`CS_RUNTIME`）或受限 Provisioning Profile 权限者，**一律拒绝改包重签**（绝不剥离强化运行时或改签第三方 `Electron Framework`；已有旧备份保留完整还原能力）。
- **零重签原生汉化与离线查词双轨体验**：自带三语原生词表的 `ChatGPT.app`（`26.1215+`）仅写 `$CODEX_HOME/config.toml` `desktop.localeOverride`，实现**零归档改动、零重签**（100% 保留原厂 Developer ID 与公证）；受限拒写的 `Claude.app` 与 `Antigravity.app 2.42+` 提供内置词库离线中英对照查词（`ChineseReference.tsx`）与宿主原生语言设置指引。
- **包封印与测试红线**：通过 `macos_seal.rs` 绑定原厂 `CodeResources` `files2` 封印兼容签名后原生 Mach-O，并拦截访达半截拖拽副本、`AppTranslocation`（`nullfs`）临时运行路径与只读 DMG 挂载卷；**非独立测试虚拟机严禁以临时 `HOME` / `CFFIXED_USER_HOME` 启动原厂 `Claude.app`**，防止触发系统默认钥匙串弹窗。

#### 3. Linux（`x64` 与 `arm64`）
- **挂载属性与目录规范**：结合文件系统挂载标志（`ST_RDONLY` / FUSE / SquashFS）与包管理器归属识别只读 AppImage 和系统包，不再把所有 Linux 路径一概标为可写 `linux-portable`；`PathGuard` 对齐 XDG `~/.config/Antigravity`。
- **进程枚举、深链与钥匙串**：
  - **同 UID 精确进程识别与人工确认兜底**：进程枚举先按当前有效用户（`euid`）过滤系统/他人进程；优先读取 `/proc/<pid>/exe`（自动剥离包升级后的 `" (deleted)"` 后缀）并绑定进程启动时间戳。当同 UID 进程因 `PR_SET_DUMPABLE(0)` 沙箱或 `hidepid=2` 导致 `exe` 不可读时，仅在 `/proc/<pid>/comm` 与 `/proc/<pid>/cmdline` 命中目标桌面端包特征（排除终端独立 `codex`/`claude` CLI 及无关浏览器沙箱）时才提示占用，并在路径无法 100% 核实时提供显式的「我已确认客户端已退出，继续执行」人工放行选项，避免把正常桌面环境锁死；
  - **深链与无 Keyring 环境加密保险箱兜底**：深链解析兼容 Chromium/Wayland 附加启动标志并转发 `XDG_ACTIVATION_TOKEN`，按 `PATH` 查找 `xdg-open`；`vault/linux.rs` 在文件锁外支持触发 D-Bus Secret Service `Unlock`，当 WSLg、平铺窗口管理器（i3/Sway/Hyprland）或无头桌面缺少持久 Secret Service 时，支持经用户确认后启用 `~/.local/share/...` 下 `0600` 权限的本地 `ChaCha20-Poly1305` 加密凭据保险箱（不锁死连接管理，且绝不回退明文落盘）。

---

### 2.3 `origin/macos-acceptance-wip`（`53f57e2`）已验收成果迁入清单

| 迁入模块 | 具体合入内容 | 合入后复核标准 |
|---|---|---|
| **应用包识别与封印** | `macos_bundle.rs`、`macos_seal.rs`、`platform_signature.rs`（三端 Team ID）、`bundle_signing/policy.rs`（逐切片 `CS_RUNTIME` 与 Cowork 预检）、`scan/macos.rs`（访达半拷贝封印与 Mach-O 检查），并统一 `claude/src/lib.rs:647` 与 `scan/macos.rs` 双 `Applications` 目录策略（`/Applications` 与 `~/Applications` 同时存在时不报错阻断，并列展示为可切换实例并默认选中 `/Applications` 或高版本副本）。 | 原件、有效备份、半拷贝样本、双目录多实例切换与受限签名包分别判定准确，受限包 100% 零写盘。 |
| **Codex 原生零重签路径** | 对照 `r510-native-locale.patch` 与 `macos_codex_split_renderer_uses_native_locale_without_rewriting_the_preload`，确保含原生中文词表的 macOS `ChatGPT.app` 不改写 `preload.js`、不触发重签。 | 首次汉化、重复执行与还原全流程 `.app` 摘要与原厂签名零变化，且不影响 Windows `split_renderer` 路径。 |
| **原生生命周期与外部入口** | `macos_quit.rs`（补齐 `Tao 0.37.3` 缺失的 `applicationShouldTerminate:` 拦截提交期 `Cmd+Q`）、`macos_focus.rs`（全屏/样式切换恢复 WKWebView 焦点）、`MacOpenBatch`（`120ms` 窗口拦截多链接拆包连发）、`ChineseReference.tsx`、`antigravity_plugin/unix.rs`（`openat` 防软链一键安装）、`AppTranslocation` 拦截与 `claude-navigation.js` 单飞防连点回执。 | 事务提交期按 `Cmd+Q` 不中断写盘；深链冷热启动仅弹一次预览；Mac 一键安装 Antigravity 插件与离线查词正常可用。 |
| **双栈网络、历史软链预检与回归工具** | `http-transport` 双栈 TUN Fake-IP `198.18.0.0/15 + 2001:2::/48` 剔除、`connections/src/history.rs` 会话归档目录软链快照前预检（`Q19`）、`check-uninstall-history.mjs --codex-sqlite`（`Q30`）以及 `q16`/`q29`/`q30`/`r58` 测试夹具。 | 9 个同区间重叠文件逐行合并后重新生成 `src/shared/ipc/generated.ts`，全套前端与 Rust 契约测试零回退。 |

---

## 三、七大核心机制终态设计

### 3.1 汉化 × 插件同事务叠加（`AsarOverlay` + 三态归档动作）

**解决的问题**：消除汉化与插件在同一客户端上「后装覆盖先装、单卸误伤另一方、副包残留修改、自动恢复做两次 600 MB 重打包」的全部冲突。

1. **规划前先在现网（`live`）完成前置核验**：
   - 核验 `live` 基线身份（`VerifiedOfficialBaseline` / `RecordedLocalInitialBaseline` / `PatchedByCca` / `VerifiedUpstreamUpgrade`）；
   - Codex 必须在切入原版视图前，先核验现网 Electron 主程序内嵌哈希与 `live` `app.asar` 一致，并检查是否存在 `R5` 旧版 v1/v2 侧栏标记。
2. **内存中从原版（`Stock`）按序叠加，最多只做一次流式重打包**：
   - 在 `asar-core` 提供零拷贝内存叠加视图 `AsarOverlay`：以经过 SHA-256 校验的同代 `Stock Backup`（首次未打补丁时即 `live`）为底包，先运行 `LocalizePlan`，再在其输出视图上运行 `ActivePortalPlan`，在内存中直接归并出最终相对于 `Stock` 的完整 `AsarPatchSpec`（不做任何中间 ASAR 落盘或二次解包）。
   - **自定义词库自动快照缓存与双选兜底**：用户导入外部自定义词库目录通过校验时，自动在 `<SharedStateRoot>/custom-packs/<app>-<sha256>.json` 缓存一份编译后词库快照并在 `Intent` 记录摘要；后续单独安装或卸载插件时直接走 `Stock -> 缓存自定义词库 -> ActivePortalPlan` 无感合成（即使原下载目录已删也不受影响）。仅针对升级前未缓存的历史自定义状态，禁止静默用内置词库覆盖，提供「重新选择自定义词库目录」或「切换为内置词库并继续」双选项。
3. **每个归档角色显式执行三态动作（解决 Claude 副包残留）**：
   - 主包（`app.asar`）与副包（`ion-dist.asar`）在对比最终目标状态与现网 `live` 后，各自独立选择动作：
     - `KeepLive`：目标内容与现网 `live` 完全一致，仅列入事务只读校验集，**零重写**；
     - `RestoreExactStock`：目标状态不再修改该包（例如 Claude 关闭汉化、仅保留主包插件时，副包 `ion-dist.asar` 需要退回原版），直接从已校验 `Stock Backup` 复制还原该包（补齐当前 `secondary_spec = None` 无法还原副包的缺口）；
     - `RepackStock(spec)`：以 `Stock` 为输入底包流式重包生成暂存包，一次性同步 PE / `Info.plist` / `Electron Framework` 完整性槽。
   - **事务回滚与收据绑定**：重包输入取自 `Stock`，但 **`TxRequest.expected_sources` 与 `preimages/` 崩溃回滚预像始终绑定变更前的现网 `live`**；提交成功后写入带代次的完整核心角色哈希表并清理目标客户端 `Code Cache`。
4. **意图（`DesiredIntent`）、生效收据（`AppliedReceipt`）与单组件解耦**：
   - 明确区分「关闭汉化（保留插件）」（执行 `Stock -> ActivePortalPlan` + 还原外部 `LocaleFieldPatch`/内置插件备份 + `Change::ForgetLanguage`）与「完整还原原版」（两项均关闭，走 `execute_versioned_restore` + `Change::Reset`）；
   - 后台自动恢复（`reconcile.rs`）合并为单次组合调用：若新版中汉化暂不兼容而插件兼容（或反之），只提交兼容且已授权的一项，绝不因一项失败提前退出而饿死另一项，也不篡改失败项的用户原始偏好（如繁中地区选择）。

---

### 3.2 向下兼容 5 个稳定版本（`N .. N-4`）+ 未知构建（`N+k` 不限跨度）自动试探

**解决的问题**：主动维护并回归验证每个支持平台最近 **5 个独立稳定版本（`N, N-1, N-2, N-3, N-4`，对齐 `HISTORY_LIMIT = 5`）**；同时对超出已知窗口的**任意未知构建（无论连升多少版的 `N+1`/`N+k`、同版本号重打包热修，还是更早的 `< N-4` 旧版）不做任何版本个数或跨度限制**——只要未被兼容源熔断且通过本地结构预探测与四道安全硬护栏，即自动放行。

#### 1. 兼容源单调否决保留（Monotonic Veto Retention）与防时钟回拨
- **规则求值改为「否决取交集」**：修复 [compatibility_feed.rs:106-131](../../crates/workbench/src/compatibility_feed.rs#L106-L131) 只取单条最具体规则（缺省字段默认 `true`）的漏洞——对所有命中当前客户端/平台/版本区间的规则，**任一规则标记 `localization: false` 或 `plugin: false` 即否决，`minimum_manager_version` 取最高值**；高版本专属禁令按版本区间精确限定，避免用户回退到 `N-3` 等旧版时被误杀。
- **先落盘否决令，过期保留熔断与已验签词库，防回拨且可自愈**：
  - 兼容源同步验签通过后，**先原子落盘负面否决规则与最高 `revision` 下界（`veto_floor`）**，再下载词库等附属资产（词库未下完时标记 `PendingAssets`，防止词库下载失败连带丢失紧急熔断令）；
  - 当本地快照过期（`Expired`）时，**永久保留最后一次已验签的负面否决规则与本地已校验落盘的 `packs-<manifest_sha256>` 词库目录**，仅撤回过期的正向自动放行（暂停后台静默写盘，在顶部展示一键确认恢复横幅）；
  - **按 `revision` 锁存过期状态 + 高版本快照时间自愈**：针对当前快照代次持久化 `expired_latch`（一旦判定过期，即使回调系统时钟，该代快照也绝不复活为 `Fresh`）；但**不设不可逆的全局未来时间下界**——只要在线拉取到更高 `revision` 的合法签名快照（或经 HTTPS 响应 `Date` 头交叉佐证），立即重置并校准本地时间基线，避免双系统时区偏移或用户曾短暂调快系统日期后被永久误锁为 `Expired`。

#### 2. 语义 AST 化改造与四道写入前硬护栏

```mermaid
flowchart LR
    SCAN["检测到任意客户端版本<br/>(已知 N..N-4 或任意未知构建 N+k / 重打包)"] --> VETO{"兼容源单调否决检查<br/>(合并全部命中禁令 + 按代次防回拨)"}
    VETO -->|"命中禁用或低于最低管理器版本"| BLOCK["Blocked · 阻断修改，100% 保留原版"]
    VETO -->|"Fresh 快照精确匹配已验构建"| L0["L0 Verified · 全量补丁 (自动恢复)"]
    VETO -->|"任意未知构建 (不限跨度) / 快照过期无禁令"| PROBE["后台线程只读预探测 Dry-Run Probe (零写盘)"]
    PROBE -->|"核心入口 + Fuses/ABI + 目标级 .jsc/SRI + 增强项全部通过"| L1["L1 ProbedFull · 结构完整通过<br/>(Fresh 自动恢复 / Expired 横幅确认恢复)"]
    PROBE -->|"核心唯一命中，可选增强组失配或被伴生 .jsc 遮蔽"| L2["L2 ProbedDegraded · 核心可用 + 增强组原子跳过<br/>(透出跳过明细与一键还原)"]
    PROBE -->|"核心入口歧义 / ABI 失配 / Fuse 槽未知 / 核心被 .jsc 遮蔽 / 外部锁定 SRI / 语法错误"| SKIP["Unsupported · Fail-Closed 零写入"]
```

- **解绑三端单版本硬编码**：
  - **Claude**：用 Oxc AST 动态定位 BCP-47 语言白名单数组（替代 11 语种固定前缀）并修复 `zh-HK` 对 `zh-Hant.json` 的保留官方键合并；用 AST 扫描 `"secret:*"` 短消息字典替代 `gated.json` 字节偏移；`subscription.rs`、`token_count.rs` 与 `model_hooks.rs` 改用语义上下文特征组 + 版本化哨兵定位；`models.cjs` 从宿主 Schema 动态协商最高可用 `behavesAs` 基座模型。
  - **Codex**：`split_renderer.rs` 改用 AST 按属性集定位语言 Provider 并动态提取 `webview.asar` 三地语言 chunk 映射表（消除 `"72216192"` 与单版 chunk 哈希），注入块补齐哨兵；`usage_menu.js` 与 `ui.renderer.*` 向全版本开放，**但在写入或运行期覆盖 `catalog[key]` 前，必须用 ICU AST 比对译文与现网 `webview.asar` 英文原句的 `{变量}/复数分支/<富文本标签>`（含 `<br/>` 与 `''` 转义），单条签名不兼容立即回退英文原句，彻底杜绝 FormatJS 渲染白屏**。
  - **Antigravity**：词库补齐滑动 5 版跨平台 `preloadAnchors`；解绑 `native_menu` 对固定 SHA 的门控改为逐文件 AST 无副作用校验；`standalone_preload` 区分主窗口与辅助弹窗；`portal_patch.rs` 复用 `preload_resolver` 并以 `...args` 透传参数；`runtime.rs` 禁止在普通 HTML 元素内持久遗留 `<template>` 节点，并将 `.agy-shell` 放宽为 `body.theme-standalone > #root`；三端 `portal/preload.js` 补齐繁体中文 DOM 锚点。
- **四道硬护栏（精准锚定受改目标，核心失守立即 Fail-Closed 零写盘）**：
  1. **Electron Fuses 与二进制 ABI 校验**：跨平台扫描宿主与 Framework 的 `@electron/fuses` 哨兵 `dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX`——凡开启 `EnableEmbeddedAsarIntegrityValidation = 1` 而当前目标无法定位并同步对应完整性槽（如纯 ASAR 模式目标突然开启校验）者，立即拒写防 C++ 启动闪退；`.node` 注入前严格匹配宿主 PE/ARM64EC ABI。
  2. **目标级伴生 `.jsc` 字节码、HTML SRI 与 Preload 模块制式适配**：严格按**本次计划实际改写的目标条目**检查，不做全包无差别误杀——① 未被修改的第三方脚本带 `<script integrity="...">` 或 CSP Hash 一律放行，指向本地受改 bundle 的静态 HTML `integrity` 属性可在暂存重包时同步重算（仅在被外部响应头或不可重算签名锁定时 fail-closed）；② 可选增强条目存在同名 `.jsc` 字节码时仅将该增强组降级跳过（`L2`），仅在**必改核心入口**本身被 `.jsc` 遮蔽且无上游钩子（如 Claude `launcher.js` 已在 `index.pre.jsc` 上游）时才整包拒写；③ Preload 若迁入 ESM（`.mjs` / `"type": "module"`），自动切换生成 ESM 兼容注入语法而非直接判死。
  3. **`app.asar.unpacked` 声明条目校验**：保留 `R4` 兼容的同时，结合 ASAR Header 声明的 `unpacked: true` 条目与 `macos_seal` 核验原生模块完整性，避免 Finder 生成 `.DS_Store` 或 Windows `Thumbs.db` 把正常安装误锁为 `UnknownModified`。
  4. **保留原始 `SourceType` 的语法树复验与完备缓存键**：改写后的每个 JS 按原 CJS/ESM 类型经 `oxc_parser` 零错误复验；后台 `ProbeReport` 缓存键绑定 `物理根 + 版本 + 主/副/webview 归档摘要 + unpacked + 签名/ABI + 词库摘要 + 插件配置摘要 + 兼容源代次与新鲜度`，任何输入变化立即失效重算。

---

### 3.3 五版本目录、有界包缓存与分轨道受控回退

1. **五版本目录聚合**：
   - `mirror-kit` 在签发 `catalog.json` 前为每个 `(app, platform)` 聚合最近 **5 个不同稳定版本**（同步启用 Sparkle Appcast 多 `<item>` 历史采集，相同 SHA-256 的重复标签自动去重；历史发布总数不足 5 版的组合按实有版本列出并标注说明）；
   - `release_history.rs` 请求 `api.github.com` 时强制直连（不拼 `gh-proxy.com`），匹配公共源时自动忽略 `?refresh=` 查询参数；
   - 统一升级 Rust（5 处）与离线签名脚本 [scripts/sign-compatibility.mjs:69-73](../../scripts/sign-compatibility.mjs#L69-L73) 的版本号解析器，完整支持 `-beta`/`-rc` 预发布版本比较并共用 [client_versions.json](../../tests/fixtures/client_versions.json) 测试向量。
2. **存储预算**：`electron-state::backup_gc` 维持 `active + 1`（同版还原基线）；`<SharedStateRoot>/downloads` 实施压缩安装包 LRU 缓存（建议每客户端最多保留 3 包、总上限 `1.5 GB`，正在使用或已预约回退的安装包免于驱逐）。
3. **分轨道回退与轻量高价值快照**：
   - **受管便携版**：支持「安装到独立版本目录 `<base>/<Client>Portable-<ver>`」或「原位暂存覆盖回退」；
   - **原生安装器（Squirrel / EXE / MSI / DMG / DEB / RPM）**：
     - 降级前先确认目标客户端与后台服务完全退出，自动在 `<SharedStateRoot>/downgrade-snapshots/<op-id>/` 生成**轻量核心配置与会话索引快照**——包含 Codex `$CODEX_HOME/{config.toml, auth.json, state_*.sqlite}`（连同配套 `-wal`/`-shm` 一致性备份）、Claude `claude_desktop_config.json` + `configLibrary/`、Antigravity `~/.gemini/config/config.json`（不复制数 GB 的 `antigravity/brain` 或浏览器缓存，但保留原目录不删并在弹窗明确提示跨大版本 Chromium 存储单向升级风险）；
     - Claude Windows Squirrel 版提供一键「L1 仅卸载程序本体（清理高版本 `app-<N>`，保留 `%APPDATA%\Claude`）」后再拉起旧版安装器；受控离线 MSIX 回退经包身份与内部版本双重核验后才允许显式传入 `ForceUpdateFromAnyVersion`；
     - 客户端同版官方重打包重装通过官方验签后平滑刷新 `BackupSet`；用户主动确认的同版重装或回退在健康启动确认后，按保存的 `Intent` 自动重探测恢复兼容的汉化与插件。

---

### 3.4 Antigravity 单一事实源（SSOT）与三端门户切线/改钥一致性

**解决的问题**：根治管理器与端内插件双写 `~/.gemini/config/config.json`、明文残留 `apiKey`、`language_server` 并发刷新 `plugins` 导致切线回滚丢 Key、端内改 Key 吞掉用户配置以及 Codex 改 Key 不通知运行中 `app-server` 的状态错乱。

| 状态层 | 唯一权威职责与同步规则 |
|---|---|
| **`ProviderLibrary` + 系统凭据库** | 所有已保存第三方档案与密钥密文的**唯一持久权威源**。门户活跃凭据槽与路由文件按 `flavor_id` 隔离（同物理 home 仍共用同一把 `TargetLock`）；先写入新凭据槽并回读确认可用，再发布路由指针；删除最后一条档案前先切回官方并彻底擦除门户凭据槽与路由镜像。 |
| **`current.json`（恢复账本）** | 记录当前提交的槽位/档案代次及受管字段的 `before / after`（严守 `R6`：端内改 Key 只更新受管密钥与模型字段，绝不把整份现网文件吞入 `applied`）。管理器读取状态时对三端统一启用实时槽位观测（`observed_desktop_slot`）与活跃连接页轻量轮询。 |
| **Windows 进程内门户模式** | 由已提交代次派生非机密的 `antigravity-portal-route.json`；冷启动通过 `portal-<sha256>.node` 纯本地无网络同步 N-API `readCredential`（Win32 `CredReadW`，`< 0.2 ms`，零子进程）读取同代密钥注入 `AGY_LLM_GATEWAY_*`，不在 `config.json` 重复留存明文 `apiKey`。若路由与凭据代次失配，**严禁静默剥离环境变量退回官方 Google OAuth 裸跑，也严禁直接阻断 `language_server` 启动导致主窗口卡死无界面**——改为注入本地零外发安全阻断端点启动（既不向旧网关也不向官方发包），保持主界面与进程内门户栏正常渲染并弹出醒目横幅引导用户一键重填 Key 或切回官方。 |
| **无门户 / macOS / Linux / CLI 共享模式** | `~/.gemini/config/config.json` 为唯一宿主配置源。端内或管理器接管用户手写外部 `config.json` Key 前，必须先将该外部 Key 备份到独立受保护凭据槽并校验可读，再清理明文。 |

- **并发安全的字段级回滚与合并**：
  - `antigravity/src/portal/main.cjs` 的 `undoGatewayChange()` 废弃整文件字符串比对（会被 `language_server` 启动时自动改写的 `plugins` 字段击穿），改为重读最新 JSON 树后**仅对受管 `gateway` 子字段做三方比较与原地恢复**；
  - `profiles/antigravity.rs::official` 容忍 `gateway` 已处于受管关闭态/已移除态及用户在端内切换 `models.defaultModelId` 的漂移；`switch/storage.rs` 补齐与 `merge_codex_key` 对称的 `merge_antigravity_key`。
- **端内草稿（`Pending`）、进程重启与历史双写一致性**：
  - `Pending` 待应用记录补齐物理 home、进程创建时间（`GetProcessTimes` 防 PID 复用）与代次绑定；`app.relaunch()` 新进程支持短暂等待旧父进程退出避免自锁；`Discard` 清理分支移至反序列化之前，确保损坏或切回官方遗留的 `-pending` 槽随时可清除；
  - Codex 端内或启动应用新 Key/模型后，必须向运行中 `codex app-server` 触发配置重载/重连确认，消除「磁盘已换新 Key、内存仍用旧 Key」的脑裂；
  - `portal-widget.js` 在同时改 Key + 改模型遭遇网络超时/502（`"unverified"`）时，严禁清空输入框后自动退化为 `reuse = true`（复用旧 Key 保存新模型），必须要求重新输入或保留原输入重试；
  - Codex SQLite 与 JSONL 会话迁移补齐单线程步骤日志（先在快照前校验 `archived_sessions` 等路径无软链越界，中断重放时对齐两侧且不覆盖新追加对话）；Claude 会话同步在检出 `>= 2` 个非空 `<account_uuid>/<org_uuid>` 会话桶时**严禁后台静默猜测目标桶**，改为在预览弹窗中列出各非空会话桶（脱敏标识、最近活跃时间与会话数）由用户显式勾选目标桶后再同步（同时补齐 Windows MSIX `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude` 虚拟化目录发现）。

---

### 3.5 Tab 3 本机回环 HTTP（`127.0.0.1` / `[::1]` / `localhost`）全链路四道护栏

**解决的问题**：在启用自定义端点（`allow_custom_endpoints == true`）的构建中，让本机 Ollama / LM Studio / vLLM / llama.cpp / 本地 Nginx 等无 TLS 本地推理网关从「Tab 3 录入 → 核验 → 写配置 → 宿主发包 → 端内门户展示」全链路顺畅工作，同时严防密钥外泄与本地盲 SSRF。

1. **护栏一（来源与授权隔离）**：仅限 `allow_custom_endpoints == true` 的构建由用户在本机 UI 显式录入确认；所有外部导入入口（`cca://import`、`ccswitch://`、`public_import.rs`、`compatible_profiles.rs` 及仅传档案 ID 的深链）一律维持严格公网 HTTPS。
2. **护栏二（原始字面量校验、默认 `:80` 等价兼容与前端防呆）**：
   - 在 `endpoint-policy` 中**先执行 `trim()` 并将协议头统一转为小写**（兼容用户粘贴 `HTTP://`），再在 `Url::parse` 前校验原始 `authority` 字面量：精确主机 `"127.0.0.1"` / `"[::1]"` / `"localhost"` + **省略端口（等价标准 `80` 端口）或显式十进制端口 `1..=65535`**（消除 WHATWG URL 序列化自动剥离 `:80` 后二次回读自锁的问题，同时严格拦截 `:0`、`> 65535`、`http://2130706433:8080` 等变形 IP、`127.0.0.2..254`、`[::ffff:127.0.0.1]`、`*.localhost` 及内网 LAN IP）；
   - 前端 `routeValidation.ts` 允许 `"http://"` 逐键输入过渡态（不再敲到第 3 个字符 `htt` 就清空输入框），并补全 IPv6 `[::1]` 闭合括号与端口范围校验；
   - 「URL 不得内嵌 API Key」防呆仅检查 URL 的 `userinfo` / `path` / `query` / `fragment` 段，豁免固定回环主机名与端口号跟 `"local"` / `"localhost"` / `"1234"` 等本地占位 Key 的子串偶合。
3. **护栏三（同源改路径免重输，跨源强制重绑凭据）**：将 [provider_library.rs:348-400](../../crates/engines/connections/src/switch/provider_library.rs#L348-L400)（`checked_profile_key`）的已存密钥复用条件从「完整 `base_url` 字符串全等」收敛为**「`(scheme, host, effective_port)` 同源（Origin）一致」**——在同一域名和端口下增删尾斜杠或调整 `/v1` 等路径段时可直接复用钥匙串已存密钥；一旦修改协议（如 HTTPS 改 HTTP）、主机名或端口，则强制重新输入 API Key，彻底杜绝把公网生产 `sk-...` 密钥改向发往其他主机或本机端口。
4. **护栏四（直连传输、同源重定向放行、macOS `fe80::1%lo0` 过滤与门户适配）**：
   - 本机回环请求强制直连（绕过系统代理、禁止跨 `(scheme, host, effective_port)` 重定向但**放行 FastAPI/vLLM 常见的同源路径尾斜杠 `307` 重定向**；禁止后台静默端口嗅探与余额轮询，但**放行用户在界面/门户主动点击的连接核验与 `/v1/models` 模型列表拉取**，兼顾安全与易用）；
   - `http-transport` 在 `PublicHttpsOrLocalService` 下对 `"localhost"` 过滤掉 macOS 原厂 `/etc/hosts` 默认自带的 `fe80::1%lo0` 链路本地地址，仅连接核准的回环地址（UI 提示优先填精确绑定的 `127.0.0.1` 或 `[::1]`，防双栈跨栈端口抢注）；
   - 同步打通 `antigravity/src/gateway.rs`、`portal-main-helpers.cjs`、`antigravity/src/portal/main.cjs`、`codex/src/account_portal/main.cjs` 与 `codex-sidebar-native/src/portal.rs:320`（透传 `allow_custom_endpoints` 替代写死 `false`）：命中本机回环线路时正常注入环境变量，门户统一展示 `"本机网关（余额不可用）"` 并跳过仅限公网 HTTPS 的 `https.request` 后台余额轮询。

---

### 3.6 统一安装实例、有序资源锁、进程关闭票据与精准卸载（L1–L4）

1. **先校验整条祖先路径，再按固定全局顺序加锁**：
   - 修复 `checked_path` 与 `PathGuard` 在叶文件已存在时第 0 步提前返回、漏检父目录 NTFS Junction/Symlink 的漏洞：**从根到叶逐级 `symlink_metadata`**；Windows 仅拦截名称代理型重解析点（`IO_REPARSE_TAG_SYMLINK` / `IO_REPARSE_TAG_MOUNT_POINT`）及未知高危标签，放行合法无重定向的 OneDrive 云文件与 WOF 压缩文件；
   - 全仓所有跨资源操作（安装目录、共享 `$CODEX_HOME`、Squirrel family、便携发布目录）统一去重排序后限时获取锁（失败全部释放并返回占用方），消除 `codex.rs` 与 `deep_clean/safety.rs` 的加锁顺序反转；将 `SystemVault`、`AuditStore` 等无限阻塞 `.lock()` 改为带超时退避的短临界区锁，**严禁持有本地文件锁等待 OS 钥匙串弹窗、D-Bus 解锁或 UAC 交互**；便携发布新增 `install_id + physical_root + tx_id` 持久预约消除并发抢注窗口。
2. **一次性进程关闭票据（`ProcessCloseTicket`）**：
   - 关闭进程前由后端签发绑定「目标物理安装目录 + 映像路径 + PID + 进程创建时间」的票据，防止 Store 升级受阻时连带误关正在运行的便携版副本；
   - Windows 提权运行的目标客户端（普通权限 `OpenProcess` 报 `ACCESS_DENIED` 致路径为空）不再被 Stage 3 UAC 提权强关过滤漏掉，改由提权脚本内部核实真实进程路径与启动时间后精确关闭，解除关进程死锁。
3. **按物理实例精准卸载（统一受管卸载与深度清理）**：
   - 废除将 Windows 用户版、系统版与 Linux `/opt` 版 Antigravity 混编进同一个 `"official"` 组的做法，改为按每个物理安装实例独立分配目标 ID、预览和选择；
   - L1 卸载器返回退出码 `0` 后**必须复扫确认该程序目录确实已移除**（防止用户在官方卸载向导点「取消」返回 `0` 时误删后续状态与缓存）；单副本卸载默认保留其他并存副本仍在共用的配置、CLI、IDE 和用户插件；L4 个人数据默认关闭并需独立二次确认。

---

### 3.7 管理器自更新、代理分流与受控退出交接

1. **按域名职责分流下载代理**：将 `download.rs` 的 `is_github_hosted_url` 拆分为元数据与二进制资产两类——`api.github.com` Release JSON 元数据请求**一律直连**（超时可回退请求经代理的 `github.com/<owner>/<repo>/releases/latest` 302 Location 解析版本号），仅对 `github.com/.../releases/download/...` 下的安装包与 `SHA256SUMS.txt` 应用 `gh-proxy.com` 等合法镜像前缀；断点续传保留用户配置的全部合法镜像前缀回退链。
2. **渠道隔离与短期执行票据**：定制发行版（`flavor_id != "default"`）在未配置专属更新源时停用自动检查，**严禁回退到上游默认仓库地址导致跨发行版误覆盖**；检查、下载与启动安装器之间通过后端持有的短期票据绑定已校验的 `(flavor, platform, arch, version, size, sha256)`，前端切换更新源或重检无匹配资产时立即作废旧下载状态；macOS `arm64`/`x64` 同时兼容 `_universal.dmg`，Linux `.AppImage` 下载后主动作固定为「打开所在目录」。
3. **独占退出预约（`QuitPolicy`）**：启动管理器自更新安装器前，必须先取得全局排他退出预约（阻止新事务并确认无 `Committing`/`Finishing` 在途写盘），**先同步刷盘审计日志**，再从受控校验路径拉起安装器并触发管理器受控退出，释放可执行文件与 WebView2 目录锁。

---

## 四、全仓与在途改动问题清单（按模块与 P0 / P1 / P2 归类）

> 本章汇总全部已核实的代码缺陷（含当前工作区 100 个在途文件的专项审计）。每条均按「问题现象与根因 → 精确代码位置 → 修复方法」直白列出。

### 4.1 构建编译、路径安全、并发锁、进程与卸载

- **[P0 · 非 Windows 编译报错与测试目标断编]**
  - **现象与根因**：① `process_guard.rs` 的 Unix 分支误粘入 Windows UAC 代码与未定义变量，导致 macOS/Linux 无法编译；② 在途 `claude_runtime/tests.rs` 调用了不存在的 `verify_and_record` 与 `CatalogSourceTrust`，导致 `workbench` 测试目标编译失败。
  - **位置**：[process_guard.rs:1368-1378, 1419-1421, 1476-1496](../../crates/workbench/src/process_guard.rs#L1368-L1496)、[claude_runtime/tests.rs:200-250](../../crates/workbench/src/coordinator/claude_runtime/tests.rs#L200-L250)。
  - **改法**：清理 Unix 分支误粘代码并改为单 PID `libc::kill` + 启动时间核验；测试改调 [installer_trust.rs:596-606](../../crates/workbench/src/installer_trust.rs#L596-L606) 的 `verify_and_parse_manifest` + `remember_manifest`。
- **[P0 · 已存在文件的父目录联接点绕过 & 云盘文件误杀 & 发布抢注窗口]**
  - **现象与根因**：`checked_path` 与 `PathGuard` 遍历 `ancestors()` 时第 0 项即为叶文件本身，叶文件存在即提前 `return` 跳过全部父目录 Junction/Symlink 检查；同时 `fs-guard` 将所有 `0x400` 属性一刀切封杀（误杀 OneDrive/WOF 文件）；`installer/records.rs` 预检后释放锁存在并发改绑窗口。
  - **位置**：[tx-engine/src/shared_state.rs:68-100](../../crates/foundation/tx-engine/src/shared_state.rs#L68-L100)、[path_guard.rs:43-59](../../crates/workbench/src/path_guard.rs#L43-L59)、[fs-guard/src/lib.rs:6-17](../../crates/foundation/fs-guard/src/lib.rs#L6-L17)、[installer/src/records.rs:136-175](../../crates/engines/installer/src/records.rs#L136-L175)。
  - **改法**：按 **3.6 节**从根到叶全路径校验名称代理解析点，并增加 `install_id + physical_root + tx_id` 持久预约。
- **[P0 · 关进程范围扩大与 Windows 提权进程关闭死锁]**
  - **现象与根因**：① Store 升级遇进程占用时走通用按客户端关进程逻辑，会连带强关并存的便携版副本；② Windows 提权启动的目标客户端因 `executable_path == None` 既阻塞写盘，又被 `matching_target_process_entries`（要求 `is_some()`）挡在 Stage 3 UAC 关闭列表之外，形成死锁。
  - **位置**：[store_upgrade.rs:1021-1030](../../crates/workbench/src/store_upgrade.rs#L1021-L1030)、[useArtifactInstall.ts:383-396](../../src/features/lifecycle/useArtifactInstall.ts#L383-L396)、[process_guard.rs:369-378, 646-669, 1091, 1177-1248](../../crates/workbench/src/process_guard.rs#L369-L378)。
  - **改法**：落地 `ProcessCloseTicket` 精确绑定目标实例，并将提权阻塞进程纳入 Stage 3 脚本内核实路径后关闭。
- **[P0 · 多副本卸载指错目录 & 取消卸载后误删状态缓存]**
  - **现象与根因**：① 前端将 Antigravity 用户版、系统版与 `/opt` 版统统映射为 `"official"`，后端只按首选用户目录生成该组或只取首项，导致选系统版却卸了用户版；② 官方卸载器点取消返回退出码 `0` 后未复扫确认离场就继续清删 `L2/L3` 数据。
  - **位置**：[deepCleanState.ts:144-188](../../src/features/lifecycle/deepCleanState.ts#L144-L188)、[deep_clean/roots.rs:1158-1181](../../crates/workbench/src/deep_clean/roots.rs#L1158-L1181)、[deep_clean/mod.rs:954-979, 1209-1268](../../crates/workbench/src/deep_clean/mod.rs#L954-L979)、[deep_clean/platform.rs:768-795](../../crates/workbench/src/deep_clean/platform.rs#L768-L795)。
  - **改法**：按物理安装实例生成独立 ID，L1 执行后复扫确认本体消失再推进后续层级，并对齐 [ManagedUninstallSection.tsx:61-76](../../src/features/lifecycle/ManagedUninstallSection.tsx#L61-L76) 与 [lifecycle.rs:856-901](../../crates/workbench/src/coordinator/lifecycle.rs#L856-L901) 两条卸载入口（解决 `P1` 双入口能力不一致）。
- **[P1 · 多锁顺序不一致、未创建目录锁分裂、锁内无限等待与审计清除重放]**
  - **位置**：[coordinator/codex.rs:155-174](../../crates/workbench/src/coordinator/codex.rs#L155-L174) vs [deep_clean/safety.rs:249-265](../../crates/workbench/src/deep_clean/safety.rs#L249-L265)；[shared_state.rs:87-117](../../crates/foundation/tx-engine/src/shared_state.rs#L87-L117)；[connections/src/vault.rs:50-65](../../crates/engines/connections/src/vault.rs#L50-L65)；[audit_store.rs:316-362, 471-504](../../crates/workbench/src/audit_store.rs#L316-L362)。
  - **改法**：统一字典序多锁获取、折叠路径尾点/大小写歧义、OS 交互移出本地文件锁外；`AuditStore` 清除前先结算在途事务并记录清除代次防 WAL 重放复活已删记录。

---

### 4.2 汉化、插件组合、兼容源与自动恢复

- **[P0 · 汉化与插件互踩、副包无法还原、单独关汉化误清插件及 `model_hooks` 无哨兵不可剥离]**
  - **位置**：[electron-state/src/tx.rs:448-505](../../crates/engines/electron-state/src/tx.rs#L448-L505)、[claude/src/portal_patch/model_hooks.rs:13-88](../../crates/adapters/claude/src/portal_patch/model_hooks.rs#L13-L88)、[coordinator/claude.rs:80-178, 281-292](../../crates/workbench/src/coordinator/claude.rs#L80-L178)、[claude_portal.rs:85-121](../../crates/workbench/src/coordinator/claude_portal.rs#L85-L121)、[codex.rs:1091](../../crates/workbench/src/coordinator/codex.rs#L1091)、[antigravity_portal.rs:529-580](../../crates/workbench/src/coordinator/antigravity_portal.rs#L529-L580)、[reconcile.rs:343-390](../../crates/workbench/src/compatibility/reconcile.rs#L343-L390)。
  - **改法**：按 **3.1 节**落地 `AsarOverlay` + `KeepLive / RestoreExactStock / RepackStock` 三态提交、`Change::ForgetLanguage` 单组件撤销及 `model_hooks` 版本化哨兵。
- **[P0 · Codex 后台自动恢复插件漏部署原生 `.node` & 升级/离线导入丢失原语言选择]**
  - **现象与根因**：① `commands.rs` 后台 `PluginHost::install` 未像手动安装那样调用 `install_portal_native` 部署新 `.node`；② `useArtifactInstall.ts` 将挂起/错误状态折成 `false`，离线归档导入未带原语言且 IPC 默认落回 `zh-CN`，导致升级或导入后丢失繁体或插件恢复选择。
  - **位置**：[src-tauri/src/commands.rs:187-209, 475-492](../../src-tauri/src/commands.rs#L187-L209)、[useArtifactInstall.ts:120-132, 227-232](../../src/features/lifecycle/useArtifactInstall.ts#L120-L132)、[ipc/lifecycle.ts:78-87](../../src/shared/ipc/lifecycle.ts#L78-L87)、[coordinator/lifecycle.rs:1467-1499](../../crates/workbench/src/coordinator/lifecycle.rs#L1467-L1499)。
  - **改法**：提取统一的 Codex 插件预检与原生模块部署函数供手动/后台共用；升级交接与离线导入完整透传原 `Intent` 语种与挂起状态。
- **[P0 · 兼容源单规则覆盖冲掉全局禁令、过期清空熔断与卸载已验签词库]**
  - **位置**：[compatibility_feed.rs:106-131, 303-322, 545-580, 713-721](../../crates/workbench/src/compatibility_feed.rs#L106-L131)。
  - **改法**：按 **3.2.1 节**改为全命中规则否决取交集、先落盘否决下界、过期保留禁令与本地已验签 `packs-<hash>` 词库，并按 `revision` 锁存过期状态（收到更高 `revision` 合法签名快照或 HTTPS `Date` 佐证时自动校准时间基线，防回拨且不被短暂未来时间漂移永久锁死）。
- **[P1 · 跨版本探测缺口、同版本多副本缓存串台与部分汉化误报完成]**
  - **现象与根因**：① `reconcile.rs` 调用无参 `probe_plugin` 拿旧配置自比（管理器升级后旧插件永不报 `outdated`），且探测缓存键缺物理安装根与 `ion-dist.asar` 摘要；② [scan.rs:331-337, 834](../../crates/workbench/src/scan.rs#L331-L337) 与 [clientMetadata.ts:13-22](../../src/features/localization/clientMetadata.ts#L13-L22) 仅按 `(app, version)` 匹配兼容报告，同版本双副本切换时串用旧报告；③ [coordinator/claude.rs:33-42, 136-152](../../crates/workbench/src/coordinator/claude.rs#L33-L42) 与 [useLocalization.ts:206-244](../../src/features/localization/useLocalization.ts#L206-L244) 在主词库缺失退化时仍向用户只报「汉化完成」。
  - **改法**：`reconcile.rs` 统一传入预期 `PortalConfig` 并补全多归档+物理根缓存键（对齐 `config_plugin.rs:23-34` 插件修订下界）；前端按实例 ID 绑定兼容报告并如实展示部分汉化/跳过明细。

---

### 4.3 连接切线、会话历史与三端进程内门户

- **[P0 · Antigravity 双网关脑裂、回滚被 `plugins` 击穿丢 Key、改钥吞用户配置与 Claude 休眠档案证明滞后]**
  - **位置**：[profiles/antigravity.rs:44-75, 124-174](../../crates/engines/connections/src/profiles/antigravity.rs#L44-L174)、[antigravity/src/portal/main.cjs:129-151, 499-591](../../crates/adapters/antigravity/src/portal/main.cjs#L129-L151)、[antigravity_portal.rs:198-288](../../crates/workbench/src/coordinator/antigravity_portal.rs#L198-L288)、[portal_key.rs:194-222](../../crates/engines/connections/src/switch/provider_library/portal_key.rs#L194-L222)、[switch.rs:396-495, 534-585](../../crates/engines/connections/src/switch.rs#L396-L495)、[switch/storage.rs:125-179, 413-431](../../crates/engines/connections/src/switch/storage.rs#L125-L179)。
  - **改法**：按 **3.4 节**落地字段级 `gateway` 回滚与合并、外部 Key 接管前备份、按 `flavor_id` 隔离门户凭据、受管字段差量记录（不吞用户后增配置），以及 Claude 写宿主文件前先持久化恢复计划与校验凭据保存结果。
- **[P0 · Claude 多账号会话串桶泄漏 & Codex SQLite/JSONL 双写中断失步]**
  - **位置**：[claude_history.rs:212-279](../../crates/engines/connections/src/claude_history.rs#L212-L279)、[coordinator/connections.rs:703-722](../../crates/workbench/src/coordinator/connections.rs#L703-L722)、[connections/src/history.rs:203-237, 430-468](../../crates/engines/connections/src/history.rs#L203-L237)、[codex_live.rs:359-419](../../crates/engines/connections/src/switch/codex_live.rs#L359-L419)。
  - **改法**：Claude 存在多非空账号/组织桶时禁止后台静默猜测，改为预览并在弹窗由用户显式勾选目标会话桶后执行（补齐 MSIX `LocalCache\Roaming\Claude`）；Codex 迁移前先校验路径无软链并记录单线程双侧步骤日志支持中断前滚/补偿。
- **[P0 · `models.cjs` 与 `portal-main-helpers.cjs` Chunked 响应无界内存 OOM、模型凭据串用与 `portal-widget.js` 重试丢新 Key]**
  - **现象与根因**：① [models.cjs:38-66](../../crates/adapters/claude/src/portal/models.cjs#L38-L66) 与在途新增的 [portal-main-helpers.cjs:494-505](../../crates/adapters/shared/portal-main-helpers.cjs#L494-L505) `createModelDiscovery` 均只检查 `Content-Length > 1048576` 后直接 `await response.json()`，面对默认 `Transfer-Encoding: chunked` 无界缓冲可致 Electron 主进程 OOM（且后者第 499 行硬编码了 `"https://lampapi.com/v1/models"`）；② `models.cjs` 冷启动断网或换主 Key 后 `active` 永不刷新、主查询失败时同名模型可滑落到备用分组 Key、`.replaceAll(active.primary, ...)` 破坏自定义 Header、`groups()` 遇损坏文件或换号可能自锁或覆盖他人分组；③ [portal-widget.js:1815-1850](../../crates/adapters/shared/portal-widget.js#L1815-L1850) 改 Key + 改模型遇网络失败清空输入却触发 `reuse = true`，点重试静默丢弃新 Key。
  - **改法**：统一走带 `1 MiB` 实际解码字节流硬上限与 `pinnedLookup` 的共享请求器，剥离硬编码域名；`models.cjs` 按所有者与主凭据代次隔离快照、禁止自动滑落备用 Key、仅替换精确认证字段；`portal-widget.js` 核验未通过时强制保留或要求重输新 Key。
- **[P1 · 进程内门户运行期可靠性、本机回环阻断与跨端细节缺口]**
  - **清单与位置**：
    1. `Pending` 在 `app.relaunch()` 下旧 PID 未退自锁、`portal.rs:552` 锁前预读 TOCTOU、Codex 改 Key 不通知 `app-server`、`-pending` 槽不随切线清理（[codex-sidebar-native/src/portal.rs:82-114, 478-570, 610-655](../../crates/adapters/codex-sidebar-native/src/portal.rs#L478-L655)、[codex/account_portal/main.cjs:608-619](../../crates/adapters/codex/src/account_portal/main.cjs#L608-L619)）；
    2. `invokePlugin` Worker 无超时与 `terminate()`、Codex/Antigravity 重复 `ipcMain.handle` 抛错、`createRouteEvents` `fs.watch` 报错触发 8Hz 无限 IPC 风暴、Antigravity `secretCache` 外部换 Key 不清空、Codex 排队响应投递前未复核路由/隐私代次（[portal-main-helpers.cjs:96-158, 328-385](../../crates/adapters/shared/portal-main-helpers.cjs#L96-L158)、[antigravity/portal/main.cjs:204-210, 546-580](../../crates/adapters/antigravity/src/portal/main.cjs#L204-L210)、[codex/account_portal/main.cjs:409-543](../../crates/adapters/codex/src/account_portal/main.cjs#L409-L543)）；
    3. 负余额冻结旧正数缓存、`verifier/src/portal.rs` 锁死 `ApiProtocol::OpenAi` 与 `currency == "CNY"` 且单条空模型 `id` 连坐整包失败、隐私锁定时改模型误报 `"invalid-model"`、Claude 未填入输入框即删 1.2 万字接力文件且裸写 `el.textContent` 破坏 ProseMirror、Codex `trustedWindow` 拒绝 `/local/<id>` 路由（[verifier/src/portal.rs:97, 135-271](../../crates/engines/verifier/src/portal.rs#L97-L271)、[claude/portal/preload.js:194-206, 748-760](../../crates/adapters/claude/src/portal/preload.js#L194-L206)、[codex/account_portal/main.cjs:296](../../crates/adapters/codex/src/account_portal/main.cjs#L296)）；
    4. Tab 3 本机回环 6 处拦截（见 **3.5 节**）以及 Antigravity 深链路由与单端打包遗漏（[useWorkbenchNavigation.ts:52-66](../../src/app/useWorkbenchNavigation.ts#L52-L66)、[check-portal-bundle.mjs:23-29](../../scripts/check-portal-bundle.mjs#L23-L29)）。

---

### 4.4 管理器自更新、Claude 运行时、镜像工具与界面反馈

- **[P0 · 管理器自更新 `gh-proxy.com` 拼入 `api.github.com` 必败、Linux `.AppImage` 启动必败与无退出预约强杀事务]**
  - **位置**：[manager_update.rs:180-210, 314-433, 443-478, 702-745](../../crates/workbench/src/manager_update.rs#L443-L478)、[download.rs:195-219, 345-353](../../crates/workbench/src/download.rs#L345-L353)、[commands.rs:1404-1443](../../src-tauri/src/commands.rs#L1404-L1443)、[portal.rs:358-408](../../src-tauri/src/portal.rs#L358-L408)、[useManagerUpdate.ts:91-267](../../src/features/updates/useManagerUpdate.ts#L91-L267)、[VersionManagementPage.tsx:168-202, 300-348](../../src/features/updates/VersionManagementPage.tsx#L168-L202)。
  - **改法**：按 **3.7 节**拆分 `api.github.com` 直连与资产代理、接入短期校验票据与排他退出预约、Linux `.AppImage` 改为打开目录、定制版禁回退上游默认源，并修复前端陈旧 `downloaded` 未清空、输入框删不空、取消下载误报红错与 `defaultUpdateUrl` 字段错位。
- **[P1 · `claude_runtime` 泄漏数百 MB `.tmp*.previous` 目录、跨轨道落错目录、Fat Mach-O 误判与缺进程守卫/审计]**
  - **位置**：[claude_runtime/payload.rs:32-55, 192-218](../../crates/workbench/src/coordinator/claude_runtime/payload.rs#L32-L55)、[claude_runtime/mod.rs:80-125, 343-374, 446-468](../../crates/workbench/src/coordinator/claude_runtime/mod.rs#L80-L125)、[useClaudeRuntime.ts:81-105](../../src/features/lifecycle/useClaudeRuntime.ts#L81-L105)、[ClaudeRuntimeDialog.tsx:54-57](../../src/features/localization/ClaudeRuntimeDialog.tsx#L54-L57)。
  - **改法**：替换成功后清理已结算的 `.previous` 暂存目录；解析真实 Universal Mach-O `fat_arch` 切片；统一 MSIX Store `LocalCache` 目录判定防止落入官网版目录；接入 `ProcessGuard`、`AuditStore` 与离线包 `.verified` 缓存登记；前端下载成功后再记 `localStorage` 并按语义版本号比较提示升级。
- **[P1 · `store_upgrade.rs` 超时删暂存 & `mirror-kit` IPv6 SSRF / 无超时全量入堆 / 重定向漏关流]**
  - **位置**：[store_upgrade.rs:515-545, 640-677](../../crates/workbench/src/store_upgrade.rs#L515-L545)、[probe-upstream.mjs:36-72, 176-216, 305-315, 400-425](../../mirror-kit/scripts/probe-upstream.mjs#L36-L72)、[msstore.mjs:69-87, 169-178, 284-297](../../mirror-kit/scripts/lib/msstore.mjs#L69-L87)、[publish-compatibility.mjs:63-74, 114-147](../../scripts/publish-compatibility.mjs#L63-L74)。
  - **改法**：Store 部署 300s 超时保留暂存目录交下次启动核销并改用退出码回传 `HRESULT`；`mirror-kit` 剥离 IPv6 方括号拦截全部非公网段，全链路加 `AbortSignal.timeout`、流式字节限流、安全重定向循环、`resp.body?.cancel()` 与单目标隔离；`publish-compatibility.mjs` 支持多轨镜像白名单与首发 `preflight` 404 初始化。
- **[P2 · 体验、并发提示吞错与可观测性细节]**
  - 修复 [useClientCompatibility.ts:29-62](../../src/features/lifecycle/useClientCompatibility.ts#L29-L62) 并发扫描吞掉手动「立即同步」错误；修复版本页占位版本号、隐私模式路径遮蔽与审计刷新报错混淆业务结果；补齐 `Ctrl/Cmd+6` 导航快捷键、[AuditLogPanel.tsx:26-46](../../src/features/audit/AuditLogPanel.tsx#L26-L46)、[diagnostics.rs:31-63](../../crates/workbench/src/diagnostics.rs#L31-L63) 与 [config_health.rs:421-426](../../crates/workbench/src/config_health.rs#L421-L426) 的动作与目录清单；动态识别最高版本 `state_*.sqlite`。

---

## 五、公共代码收敛、硬编码清理、性能优化与安全退役

### 5.1 公共模块分层抽离（先模块内验证等价，再统一替换）

```mermaid
flowchart TD
    UI["React 双布局 (由后端 ClientCapabilityDescriptor 统一驱动按钮与禁用原因)"] --> IPC["src-tauri 薄命令层与类型契约"]
    IPC --> WB["workbench 统一编排层 (ClientDriver +StorePortablePublisher + 实例锁/卸载计划)"]
    WB --> AD["三端适配器 (Codex / Claude / Antigravity 专属归档与宿主契约)"]
    WB --> EN["核心引擎 (electron-state / installer / connections / verifier)"]
    AD --> SH["adapter-shared 内部共享库 (配置校验 / 哨兵管理 / CLI 探测 / 启动器解析)"]
    EN --> FN["foundation 基础层 (tx-engine / asar-core + AsarOverlay / fs-guard / endpoint-policy / binary-inspect)"]
    SH --> FN
```

1. **`foundation` 与 `adapter-shared` 收拢**：统一名称代理解析点检查、`binary-inspect`（PE/ARM64EC、Mach-O Thin/Fat、ELF 架构与 `@electron/fuses` 解析）、哨兵块幂等注入/剥离、门户配置校验、跨平台 CLI 路径探测，以及 `codex-launcher` 与管理器共用的 `resources/{,bin/}codex.exe` 启动解析。
2. **Portal JS 唯一安全内核（`portal-main-helpers.cjs` + `portal-preload-helpers.js`）**：合并三端门户与 `models.cjs` 中 4 套各自为政的网络请求为**唯一 `pinnedJsonRequest`（流式 `1 MiB` 硬上限 + DNS 固定 + 可选回环直连）**；统一带超时终止的 Worker 调用、幂等 `ipcMain.handle` 注册、Windows 文件锁退避原子写、`fs.realpathSync.native` 路径规范化、监听退避防风暴、多币种/负余额状态机、简繁 DOM 锚点以及 3 套 MCP JSON-RPC 模板。
3. **工作台与前端双布局收敛**：合并 5 处 ~75 行重复的零重写快路径（补齐 Codex macOS bundle 校验）、5 处 Antigravity `pure_target` 组装、`portable.rs` + `claude_portable.rs` 商店转便携引擎；前端合并双布局重复的 `StepMoreMenu`、5 套 `RunningProcessDialog`（收敛为全局 `ProcessCloseController`）、3 套词库更新表单、3 套余额组件及 3 个手写弹窗背景（统一迁入带焦点陷阱的 `ModalDialog.tsx`）。

### 5.2 高风险硬编码清理表

| 位置 | 当前硬编码 | 替换规则 |
|---|---|---|
| [model_hooks.rs:6](../../crates/adapters/claude/src/portal_patch/model_hooks.rs#L6)、[models.cjs:9-30](../../crates/adapters/claude/src/portal/models.cjs#L9-L30)、[claude/portal/main.cjs:813-823](../../crates/adapters/claude/src/portal/main.cjs#L813-L823)、[portal-main-helpers.cjs:499](../../crates/adapters/shared/portal-main-helpers.cjs#L499) | 硬编码特定下游品牌名、`https://lampapi.com/v1/models`、`cca-lampapi-groups.bin`、固定 `claude-sonnet-5-6` | 统一由 `CCA_FLAVOR_CONFIG` 编译期注入受管 `origin` 与开关；文件名中立化为 `cca-model-groups.bin`（兼容校验所有者后迁移旧文件）；`behavesAs` 从宿主 Schema 动态协商 |
| [codex/src/lib.rs:342](../../crates/adapters/codex/src/lib.rs#L342) | `C:\CodexZhPlain` 默认扫描路径 | 移除盘符根目录测试路径，消除低权限目录抢注风险 |
| [download/transfer.rs:48](../../crates/workbench/src/download/transfer.rs#L48) | 仅保留 `"https://gh-proxy.com/"` 参与续传回退 | 放行全部经策略校验的合法镜像前缀 |
| [src-tauri/build.rs:24-28, 215](../../src-tauri/build.rs#L24-L28)、[prepare-codex-sidebar.mjs:7-20](../../scripts/prepare-codex-sidebar.mjs#L7-L20)、[codex-sidebar-native/src/portal.rs:320](../../crates/adapters/codex-sidebar-native/src/portal.rs#L320) | 写死 `x86_64`、`../target/release`、`allow_custom_endpoints: false` | 透传 `TARGET`、`CARGO_TARGET_DIR` 与请求中的 `allow_custom_endpoints` |
| [connections.rs:31, 677](../../crates/workbench/src/coordinator/connections.rs#L31)、[claude_runtime/mod.rs:66, 84](../../crates/workbench/src/coordinator/claude_runtime/mod.rs#L66)、[store_upgrade.rs:593](../../crates/workbench/src/store_upgrade.rs#L593) | 硬编码 `Claude_pzs8sxrjxfjjc`、`OpenAI.Codex_2p2nqsd0c76g0` | 统一按已验证发布者身份 + 包名家族前缀动态发现 |
| [codex_account_sidebar.rs:91](../../crates/workbench/src/coordinator/codex_account_sidebar.rs#L91)、[database.rs:15](../../crates/engines/connections/src/history/database.rs#L15)、[http-transport/src/lib.rs:499](../../crates/foundation/http-transport/src/lib.rs#L499) | 仅认 `ChatGPT.exe`、写死 `state_5.sqlite`、UA 写死 `0.1.0` | 共用主程序身份解析、按受管规则识别活动 `state_*.sqlite`、UA 读取 `env!("CARGO_PKG_VERSION")`（不改包版本号） |

### 5.3 性能优化目标（不削弱完整性校验）

1. **`AuditStore` 提交去全盘扫描**：[audit_store.rs:435-451](../../crates/workbench/src/audit_store.rs#L435-L451) 维护可重建的轻量分段去重索引（索引缺失或轮转异常时自动回退全量核对），消除每次写审计都在独占锁内反序列化全部历史归档的 O(N) 开销。
2. **跨平台 `ScanDigestCache` 持久化与分块索引隔离**：为 macOS/Linux 补齐基于 `0600` 密钥 + ChaCha20-Poly1305 的持久化扫描缓存（仅用于加速冷扫描展示，真正写盘前仍做完整哈希核验）；`asar-core` 分块索引与 `unpacked` 树分设独立缓存键。
3. **宿主与扫描减负**：`models.cjs` 预建模型产品线索引避免嵌套全表遍历；移除 `claude/src/portal_patch.rs:407-449` 每次安装门户无消费的全包 `.vite/build/*.js` 遍历；Windows 冷扫描优先走注册表直读替代高频拉起 `powershell.exe`；Antigravity 冷启动凭据读取由子进程降为 `< 1 ms` 同步 N-API 调用。

### 5.4 废弃代码安全退役顺序（严禁未核查消费者直接硬删）

> [!IMPORTANT]
> **交叉复核保留项（先迁移消费者，再清理旧包装）**
> - `--cca-{codex,claude,antigravity}-portal-balance`（[cli_helpers.rs:58-64, 93-123, 1192-1209](../../src-tauri/src/cli_helpers.rs#L58-L64)）目前仍有 CLI 参数解析与测试覆盖；
> - [InstallationPage.tsx:16-31](../../src/features/lifecycle/InstallationPage.tsx#L16-L31) 内部导出的 `CodexArchiveImportSection` 仍被 `AdvancedToolsPage.tsx:121` 与 `SidebarAppManagementPage.tsx:519` 实际挂载（仅第 182 行外层 `InstallationPage` 外壳未挂载，且仍被 `uninstall.test.jsx:225` 引用）；
> - `verify_endpoint_models`（[src/shared/ipc/connections.ts:140](../../src/shared/ipc/connections.ts#L140)）仍有前端 IPC 绑定，`scripts/generate-i18n-pack-manifest.mjs` 仍见于 [localization.md:152](localization.md#L152)；
> - Codex `account_portal.rs` 中的 `installed_sidebar_info` / `marker_build` 承担 `R5` 旧 v1–v3 标记兼容读取职责，必须保留读端。

- **退役执行三步走**：
  1. 先将 `src-tauri/tests/{codex_m2_1,desktop_ipc,lifecycle_ipc}.rs`、`privacy_mode_cases.rs` 与 `tests/frontend/uninstall.test.jsx` 迁移到现役命令与实际挂载页面，并在高级工具中保留 `resolve_codex_locale_conflict` 可达恢复入口；
  2. 在 `AsarOverlay` 组合事务覆盖全部旧样本后，退役手工字符串保留函数（`preserve_live_preload_portal` 等）、`execute_guarded_patch` 包装、`InstallationPage` 孤立外壳、冗余忽略参数及未引用死代码/死样式；
  3. 同步更新 `ipc_contract`、`generated.ts` 及 `docs/` 设计文档，用未使用符号检查与全量测试确认零破坏。

---

## 六、分阶段执行计划与验收标准（Phase 0 – Phase 4）

### 6.0 重构执行防退化铁律（六道防丢细节保险）

所有阶段（`Phase 0 – Phase 4`）在改动代码、抽离公共层与清理旧函数时，必须严格遵守以下六条防退化纪律，确保原有保命细节 **100% 零丢失**：

1. **先冻结脏工作区基线，绝不在未提交改动上直接叠改**：动手前先把当前工作区约 100 个在途文件原样固化为本地基线提交（不改任何版本号）；合入 `origin/macos-acceptance-wip` 时单独作为一个**纯合流提交**，对 9 个同区间重叠文件逐段比对双边分支，严禁整文件单边覆盖。
2. **新旧管线「同输入比输出」影子等价校验（Golden Master）**：将手工字符串保留切换为 `AsarOverlay`、或将固定 SHA/偏移切换为 Oxc AST 时，先对当前已知基准版本的同一份原版 `app.asar`（含 `ion-dist.asar` / `webview.asar`）并行跑新旧两套逻辑，断言产出的受改 JS 条目与 PE/Mach-O 完整性哈希**字节级一致**（仅允许预期新增的版本化哨兵差异并逐行人工核准），确认等价后才允许切流。
3. **先立「三端特例核销清单」，严禁把真实业务差异当重复抹平**：抽离 `ClientDriver`、`StorePortablePublisher`、`portal-main-helpers.cjs` 与前端双布局控制器时，必须将真实差异显式建模为策略枚举或 Trait 钩子逐项核销——重点锁死：便携目录结构（Codex 扁平化 `app/` + `LaunchCodex.exe` vs Claude 保留 `app/`）、改包前置条件（Codex 先验 `.exe` 哈希 + `R5` 旧标记还原、Claude 主副双包 + `launcher.js` 绕过 `.jsc`、Antigravity 纯单包 + 代码/正文保护区）及切线副作用（Codex 同锁同步 SQLite/JSONL + 通知 `app-server`、Claude 分管 CLI/Desktop + 清洗签名 `thinking` 块、Antigravity 双协议 + `.node` 同步读凭据）。
4. **结构重构与测试断言严禁同提交同改（红绿分离）**：纯结构重构提交中**严禁顺手修改现有任何一条测试断言**——`src-tauri/tests/`（15 个集成套件）与 `tests/frontend/`（21 个前端套件）及 `scripts/test-*` 必须原封不动全绿；修 Bug 或改行为必须「先补测试见红 → 再改代码变绿」；清退死代码必须「先在独立提交迁移测试并跑绿 → 下一个提交再删旧包装」。
5. **用静态夹具（Fixture Pinning）在单测中钉死 `R1–R8` 老用户磁盘契约**：在 Phase 0 即以固定夹具锁死含大写字符 `flavor_id` 的 `<SharedStateRoot>/flavors/<sha256>` 与 `root_id` 哈希断言（`R1`）、历史 `BackupSetManifest` v1、`TxJournal` 原始落盘动作名（`R2`）、`portable-staging.json` v1（`R3`）、Codex `InstallMarker` v1–v3（`R5`）、带用户自增 TOML/MCP 配置的 `current.json` 往返恢复（`R6`），以及 `ipc_contract`、`test:privacy` 路径脱敏与错误文案映射。
6. **小步原子提交 + 删旧代码前「逐分支核销审查（Branch Accounting）」**：严格按「新增模块自测 → 逐调用点切流 → 全套门禁跑绿 → 独立提交删旧代码」四步推进；执行删除提交前，必须对着 `git diff` 中被删旧函数的每一个 `if / match / Err / #[cfg(...)]` 分支逐一核对在新代码中的精确落点（如 Windows `ERROR_SHARING_VIOLATION` 退避、macOS `fe80::1%lo0` 过滤、特定错误码降级与焦点恢复），确认“已等价迁移”或“属有意修复的旧 Bug”，存在任何未对齐分支一律暂缓删除。

---

### Phase 0：在途基线止血、macOS 实机成果合流、自更新与本机回环闭环
- **阶段目标**：解决所有编译阻断、越界写盘、主进程 OOM 与在途新模块核心 bug，无损合入 `origin/macos-acceptance-wip` 已验收成果，使工作区在三平台全量编译测试全绿并建立干净 Git 基线。
- **执行清单**：
  1. **合入 Mac 交接成果与修复编译阻断**：按 **2.3 节**核对 43 个同改文件（重点逐行合并 9 个同区间重叠文件并重生成 `generated.ts`），迁入 Mac Team ID、逐切片签名预检、`macos_seal`、Codex 原生语言零重签分流、`macos_quit`/`macos_focus`/`MacOpenBatch`、`ChineseReference`、`antigravity_plugin/unix.rs` 与 `history.rs` 软链预检；修复 `process_guard.rs` Unix 编译错误与 `claude_runtime/tests.rs` 测试断编。
  2. **路径、多锁、关进程与卸载安全止血**：修复 `checked_path` 与 `PathGuard` 父目录 Junction/Symlink 第 0 步提前返回漏洞（放行无重定向云文件/WOF）；落地全局有序多锁、`install_id` 持久预约、`ProcessCloseTicket`（含修复 Windows 提权进程关闭死锁）与按物理实例绑定的卸载复扫核验。
  3. **在途新模块阻塞漏洞就地根治**：
     - **自更新**：`api.github.com` 直连不拼 `gh-proxy.com`（资产与 `SHA256SUMS.txt` 走镜像）；接入短期校验票据与排他退出预约（`QuitPolicy`），先刷审计再启动并退出；Linux `.AppImage` 改打开目录；定制版禁回退默认源；修复前端 `useManagerUpdate.ts` / `VersionManagementPage.tsx` 状态同步与 `.git`/`_universal.dmg` 匹配。
     - **Claude 模型与运行时**：`models.cjs` 与 `portal-main-helpers.cjs` 统一接入 `1 MiB` 解码字节流硬上限 + `pinnedLookup`，剥离特定发行版域名硬编码并动态协商 `behavesAs`；修复 `models.cjs` 断网/换 Key 锁死、禁止滑落备用 Key、精确替换认证头与防软链覆写；修复 `claude_runtime/payload.rs` 清理 `.tmp*.previous` 百 MB 泄漏、解析真实 Fat Mach-O 切片、统一 Store `LocalCache` 路径并接入 `ProcessGuard`/`AuditStore`。
     - **门户与升级偏好保护**：补齐 `commands.rs` 后台恢复 Codex 插件时的 `install_portal_native` 调用；修复 `useArtifactInstall.ts` 升级/导入丢失语言偏好；修复 `portal-widget.js` 网络失败重试丢新 Key、`Pending` `app.relaunch()` 自锁与损坏清除、Codex `app-server` 通知及 `claude/preload.js` 未填入不删接力文件；移除 `C:\CodexZhPlain` 与 `transfer.rs` 单一代理硬过滤；Antigravity 冷启动切换 `.node` 同步 `readCredential` 且代次失配进入零外发本地安全阻断态（保留主界面与门户栏可自救）；Claude 多账号会话桶禁止静默猜测改为弹窗显式选桶。
  4. **Tab 3 本机回环 HTTP 全链路同步打通**：按 **3.5 节**一次性打通前端输入与占位 Key 防碰撞、`endpoint-policy` 原始字面量校验（兼容大小写协议头与省略 `:80` 默认端口防回读自锁）、同源改路径免重输 Key（跨源强制重输）、同源 `307` 重定向与用户主动点击 `/v1/models` 放行、`http-transport` macOS `fe80::1%lo0` 过滤及三端门户/`gateway.rs`/`codex-sidebar-native` `"本机网关"` 识别。
- **阶段验收标准**：
  - Windows / macOS / Linux 三平台生产与测试目标 `cargo check --workspace --all-targets --locked`、`cargo clippy -- -D warnings`、`cargo test --workspace --locked`、`npm run build`、`npm run test:privacy` 全绿；
  - 专项回归验证通过：① 父目录 Junction 100% 拦截且云文件可读；② 多副本并存时卸载/关进程绝不误伤未选副本，取消卸载返回 0 不删缓存；③ `models.cjs` 面对无 `Content-Length` 超大 Chunked 流自动在 `1 MiB` 截断不崩主进程；④ 默认 `gh-proxy.com` 下自更新检查正常、写事务期间阻断拉起安装器；⑤ `http://localhost:<port>` 与无显式端口 `http://127.0.0.1/v1`（含保存回读、同源 `307` 重定向、手动拉取 `/v1/models`、`apiKey = "local"` 与模拟 `fe80::1%1`）全链路可用，同源改路径免重输 Key、跨源改地址强制重输且变形 IP 被拒；⑥ Mac 原生语言样本零重签、双 `Applications` 副本可并列切换、提交期 `Cmd+Q` 被成功拦截。

---

### Phase 1：共享底座、`AsarOverlay` 单事务组合、Antigravity SSOT 与双布局收敛
- **阶段目标**：彻底消灭汉化与插件互踩、Antigravity 双源脑裂及前后端大面积重复代码。
- **执行清单**：
  1. 抽离 `adapter-shared` 与 `binary-inspect`（含 PE/`ARM64EC`、Mach-O、ELF 识别与哨兵管理），并在插件注入前强制核验宿主 ABI。
  2. 落地 **3.1 节** `AsarOverlay` + `KeepLive / RestoreExactStock / RepackStock` 单事务组合管线与 `ClientDriver` 接口，接入三端汉化与插件共存、单独关汉化（`Change::ForgetLanguage`）、单独卸插件（Claude 副包精确回退 `Stock`）、自定义词库导入快照缓存（`custom-packs/<app>-<sha256>.json`）与旧态双选兜底及 `R5` 旧版侧栏先还原再升级；合并 `StorePortablePublisher` 便携克隆引擎与 3 套 MCP JSON-RPC 模板。
  3. 落地 **3.4 节** Antigravity SSOT 与门户加固：`undoGatewayChange` 字段级 `gateway` 回滚、外部 Key 接管前备份、`profiles/antigravity.rs::official` 容忍受管关闭态与默认模型漂移、`merge_antigravity_key`、按 `flavor_id` 隔离门户凭据并在删空档案时擦除、`portal_key.rs` 严守 `R6` 差量记录不吞用户自增配置、三端 `observed_desktop_slot` 实时观测、Codex SQLite/JSONL 迁移步骤恢复，以及补齐 `useWorkbenchNavigation.ts` 与 `check-portal-bundle.mjs` 的 `antigravity` 分支。
  4. 加固统一 `portal-main-helpers.cjs` / `portal-preload-helpers.js`（唯一 `pinnedJsonRequest`、Worker 超时终止、幂等 IPC 注册、Windows 原子写退避、`fs.watch` 指数退避防风暴、`secretCache` 自动清理、`GetProcessTimes` 防 PID 复用、多币种/负余额与多协议 `verifier/src/portal.rs` 对齐、Codex `/local/` 路由对齐）；后端输出 `ClientCapabilityDescriptor` 收敛前端双布局控制器与全局 `ProcessCloseController`。
- **阶段验收标准**：
  - 三端分别跑通正反向正交矩阵：`原版 → 汉化 → 装插件 → 单独关汉化（插件完好，Claude 副包字节级回 Stock）→ 重开汉化 → 单独卸插件（汉化完好）→ 完整还原（字节级回 Stock）`，连续重复执行三次零重写；
  - 模拟 Antigravity `ccaRestartForRoute` 超时且并发改写 `plugins`，验证回滚零丢 Key 且回到管理器切回官方零 `Conflict`；模拟 Codex 切线后用户自增 TOML 配置再端内改 Key 并切回官方，验证用户自增项 100% 保留；
  - `crates/workbench/src/coordinator/` 与 `src/features/` 重复代码净减 `>= 25%`。

---

### Phase 2：五版本（`N .. N-4`）目录、单调否决保留与受控回退闭环
- **阶段目标**：让每个支持平台稳定获取最近 5 个稳定版本，支持有界缓存与带核心数据快照的安全回退，并堵死兼容源过期或时钟回拨导致的安全漏洞。
- **执行清单**：
  1. 加固 `mirror-kit`（修复 IPv6 方括号 SSRF、补齐 `AbortSignal.timeout` + 流式限流 + 安全重定向 + `body.cancel()`、单目标隔离、MS Store 架构区分、Appcast 历史采集），签发内嵌最近 5 版的 `catalog.json`；升级 `publish-compatibility.mjs` 多轨镜像白名单与首发 `preflight` 404 初始化；修复 `release_history.rs` `?refresh=` 剥离与 `api.github.com` 直连。
  2. 统一 6 处版本解析器（含 `sign-compatibility.mjs`）支持预发布号比较；落地 **3.2.1 节**全命中规则否决取交集、先落盘否决下界、`PendingAssets` 续取、过期保留负面规则与本地已验签 `packs-<hash>` 词库及按 `revision` 过期锁存与高版本快照时间自愈校准；修复 `reconcile.rs` 传入预期 `PortalConfig` 探测旧 `.node` 过时并补全多归档缓存键。
  3. 落地 `<SharedStateRoot>/downloads` `1.5 GB` 有界 LRU 包缓存（`BackupSet` 维持 `active + 1`）与 **3.3 节**分轨道受控回退：开放前端重装当前版与二次确认回退历史版，回退前自动生成配置与 `$CODEX_HOME/state_*.sqlite[-wal|-shm]` 一致性快照、提供 Claude Squirrel L1 清理引导与受控离线 MSIX `ForceUpdateFromAnyVersion`；修复 `store_upgrade.rs` 300s 超时保留暂存目录；支持同版官方重打包平滑刷新基线及重装/回退健康确认后自动按 `Intent` 恢复。
- **阶段验收标准**：
  - 签名源、默认源、镜像代理源及手动点击「刷新版本」4 种场景下，版本选择器稳定展示最近最多 5 个不同稳定版本（重复摘要自动去重）；
  - 自动化跑通 `v(N) → 回退 v(N-3) → 同版重装 v(N-3) → 升级 v(N)` 全闭环，`BackupSet` 不膨胀，SQLite WAL 与配置快照可完整恢复，管理器升级后旧 `.node` 能被自动检出更新；
  - 模拟全局禁令叠加单版规则、词库下载中途断网、快照过期、系统时钟回拨 1 年以及短暂跳至未来时间后再拉取更高 `revision` 新快照，验证禁令永不漏失、本代过期不复活、未来时钟漂移不永久锁死新快照、已验签词库不卸载。

---

### Phase 3：三端「五版本向下兼容 + 新版本三级自动试探」引擎升级
- **阶段目标**：消除三端单版本字节偏移和压缩变量名耦合，配齐 Fuses / 目标级 `.jsc` 与 SRI / ICU 现网签名四道试探硬护栏。
- **执行清单**：
  1. 按 **3.2.2 节**完成三端语义 AST 升级：Claude 动态语言白名单、`zh-HK` 增量合并、`"secret:*"` AST 扫描、多特征 `subscription`、分组带哨兵 `reviewed`/`token_count`/`model_hooks`；Codex `split_renderer` AST 动态提取语言 chunk、预加载哨兵、`renderer_locale.js` 现网 ICU 占位符/复数/富文本标签逐条校验回退、`i18n-pack` 增强 `json_catalog` 校验；Antigravity 滑动 5 版跨平台锚点、逐文件 AST 原生菜单解锁、主/辅窗口消歧、`portal_patch` 复用 `preload_resolver` + `...args`、`runtime.rs` 移除普通元素持久 `<template>` 并放宽 `.agy-shell`；补齐三端插件繁中锚点与 `profiles/{codex,claude}.rs` 只读元数据容忍。
  2. 落地后台 `spawn_blocking` 只读预探测（`probe_localization` & `probe_plugin`）：集成 `@electron/fuses` 校验位扫描、受改目标级伴生 `.jsc` 检测（可选增强项降级 `L2`、核心被遮蔽拒写）、受改脚本级 HTML SRI/CSP Hash 检测（未触碰脚本放行、本地静态 SRI 可重算）、Preload CJS/ESM 自动语法适配、`app.asar.unpacked` Header 条目校验与 `oxc_parser` 保留 `SourceType` 零错误复验；前端主卡片清晰展示 `L0/L1/L2` 试探状态、跳过增强项明细与一键还原按钮。
- **阶段验收标准**：
  - **5 版本向下兼容实包夹具矩阵**：三端各自最近稳定版（`N .. N-4`）简中与繁中汉化、插件、共存切换与 100% 字节级还原全绿；
  - **未知构建（`N+k` 不限跨度）10 类变异压力测试**：① 全量重算 chunk 哈希并混淆局部压缩名（含跨多版大跳升模拟）；② 语言白名单增删乱序；③ 形参混淆且 `env` 新增展开项；④ 受管连接记录新增 `updatedAt`；⑤ `state_6.sqlite` 演进；⑥ `webview.asar` 某词条 ICU 变量或富文本标签改变；⑦ 过期兼容源含历史禁令；⑧ 核心入口被移除；⑨ `EnableEmbeddedAsarIntegrityValidation = 1` 且无对应完整性槽；⑩ 必改核心入口被伴生 `.jsc` 遮蔽或被不可重算的外部 SRI/CSP Hash 锁定（对比：未触碰第三方脚本带 SRI、可选增强 chunk 带 `.jsc` 或 Preload 迁入 ESM）——验证 ①～⑤ 及 ⑩ 的对比组自动试探放行（或 `L2` 降级）且零语法错误，⑥ 单条变异词条安全回退英文其余正常汉化且零白屏，⑦～⑩ 核心失守组 100% fail-closed 零写盘；`app.asar.unpacked/` 放入 `.DS_Store`/`Thumbs.db` 不误判 `UnknownModified`。

---

### Phase 4：Windows ARM64 原生支持、跨平台收口、性能提速与废弃代码清退
- **阶段目标**：补齐 Windows ARM64 双架构原生投递与 Linux 桌面边界，兑现扫描/审计性能优化，并在迁移全部消费者后干净清退历史包袱。
- **执行清单**：
  1. **Windows ARM64 与 Linux/macOS 跨平台收口**：`prepare-codex-sidebar.mjs`、`src-tauri/build.rs` 与 `release.yml` 编译并内嵌 `x86_64` + `aarch64-pc-windows-msvc` 双架构 `codex-sidebar-native`（`.node`）与 `LaunchCodex.exe`；落地原生架构优先 MSIX 选择、`KEY_WOW64_64KEY` 与 `ProgramW6432`；落地 Linux 只读 FUSE AppImage 识别、同 UID 桌面包特征级 `/proc` 占用检测与人工确认放行兜底、多参数深链与 `XDG_ACTIVATION_TOKEN` 转发、`PATH` 查找 `xdg-open` 及 D-Bus Keyring 锁外 `Unlock` + 无 Keyring 环境经用户确认的 `0600` 本地加密凭据库兜底；补齐 macOS 实机新增功能验收（`claude_runtime` `claude.app.tar.zst`、自更新 `.dmg` 挂载、本机 `localhost` 回环及 `antigravity` 主窗深链）。
  2. **性能优化与可观测性补齐**：按 **5.3 节**落地 `AuditStore` 分段去重索引、macOS/Linux 持久化 `ScanDigestCache`、`models.cjs` 预建索引与 Windows 注册表优先扫描；补齐 `AuditLogPanel.tsx`、`diagnostics.rs` 与 `config_health.rs` 全量映射。
  3. **测试迁移与废弃代码清退**：按 **5.4 节**先完成集成测试与前端卸载测试迁移、保留活跃消费者与旧标记读端，再清退死代码、孤立页面外壳与冗余参数，全面同步 `docs/` 文档。
- **公共回归与结项命令（每阶段退出前在三平台执行）**：
  ```sh
  npm ci
  npm run build
  npm run test:privacy
  npm run test:dom-edge
  node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs
  cargo fmt --all -- --check
  cargo check --workspace --all-targets --locked
  cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings
  cargo test --workspace --locked --no-fail-fast
  cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract
  ```
- **最终结项标准**：
  - 默认与定制配置下全量 Rust、前端 `vitest`、DOM/深清边缘脚本、Windows WebView2、macOS WKWebView（严守非独立虚拟机不以临时 `HOME` 拉起原厂 `Claude.app`）及 Linux 打包权限检查 100% 全绿；
  - 未使用符号检查与 `tsc --noUnusedLocals --noUnusedParameters` 零告警；Release 安装包体积控制在预算范围内（双架构增量单列核对），冷扫描与审计写入延迟显著下降，Antigravity 冷启动凭据注入 `< 1 ms`。
