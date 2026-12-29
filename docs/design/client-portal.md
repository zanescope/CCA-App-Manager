# 客户端快捷入口、端内配置与官方订阅切换

[架构设计](../ARCHITECTURE.md) · [验证与交付标准](../TESTING.md) · [接口配置与发行版定制](connections.md) · [桌面插件交互](desktop-plugin-ux.md) · [模型支持规范](desktop-model-support.md) · [客户端适配与词库](localization.md)

`CCA-App-Manager` 默认开源构建保持纯净（`clientPortal: null`），不向任何客户端注入快捷入口或预置服务商模板；下游定制发行版可通过构建期配置文件 `CCA_FLAVOR_CONFIG`（`schemaVersion: 1`）按客户端启用公开服务链接、跨平台导出包、远程 MCP Apps 账户连接器或 Windows 进程内配置插件。

## 核心设计原则与三维正交解耦

| 入口形态 | 支持执行的操作 | 运行前提与安全边界 |
| --- | --- | --- |
| **管理器「配置接口」（Tab 3）** | 统一预览、保存、应用、无损还原与崩溃恢复四个连接目标的线路配置 | Codex（Desktop 与 CLI 共用）、Claude Desktop、Claude Code 与 Antigravity App（OpenAI 兼容 / GenAI 双协议）独立受管 |
| **Windows 进程内配置插件** | 在客户端窗口内查看当前线路、独立验 Key、更换密钥、同窗/重启切线；按构建配置开放多密钥分组模型目录与实时余额 | 目标副本须为可写安装（非只读 `WindowsApps`），且目标归档、宿主真实 PE ABI、原生 `.node` 模块、代码签名与兼容规则均核验通过 |
| **跨平台导出包 / 系统服务 / 远程连接器** | 打开编译期白名单网页、唤起管理器切线预览或轻量状态页，或在宿主授权面板内只读查询账户余额 | 各导出包严格遵守对应宿主原生扩展契约，导出包自身不直接改写本机客户端连接配置文件 |

1. **连接槽位、界面汉化与快捷入口三维正交**：切回官方订阅时完整保留已生效的界面汉化与进程内配置插件；`alwaysAllowOfficialSubscription` 在编译期强制锁定为 `true`，确保任何定制构建均不可封死返回官方订阅的通道。
2. **默认纯净、按能力独立门控**：公开服务网页、只读余额探针、独立验 Key 探针、受管模型目录与进程内入口各自拥有独立的编译期开关与主机白名单校验。
3. **显式确认、零后台常驻与 `AsarOverlay` 单事务可逆**：外部深链仅能唤起 Tab 3 预览；首次配置完成后管理器即可完全退出，日常查余额与端内切线均在宿主既有进程内完成，不引入常驻守护进程或 TLS 中间人代理。涉及归档改写的入口统一基于同版 `BackupSet` 原件通过 `AsarOverlay` 与 WAL 事务提交，单独移除插件时无损保留汉化，完整还原时逐字节对齐原厂归档。

---

## 三端植入位置与入口形态矩阵

发行配置通过 `primaryPlacement`、`collapsedPlacement`、`injectNativeMenu` 与 `injectTrayMenu` 声明期望位置，运行时按宿主平台实际开放的安全挂载点启用：

| 客户端 | Windows 可写副本（进程内插件） | 跨平台原生扩展 / 远程连接器 / CLI 入口 |
| --- | --- | --- |
| **Codex Desktop / CLI** | 展开侧栏底部（原生个人资料按钮上方）、折叠态顶栏侧栏开关旁，以及可选的「视图」应用菜单入口 | 免 Node.js 原生 Rust stdio MCP 侧栏（`--cca-codex-mcp-stdio`）、本地插件市场全局侧栏 ZIP、快捷入口技能包，以及 macOS `~/Library/Services/` 服务工作流（`.workflow`） |
| **Claude Desktop / Code** | 本地 3P 模式渲染器 Shadow DOM 底栏、主进程应用菜单与系统托盘菜单（支持保留窗口位置与 1P Cookie 的同窗口 `1P ⇄ 3P` 重启切线） | 标准版自定义 HTTPS 连接器（Artifacts 侧栏固定）、3P `managedMcpServers` Streamable HTTP 连接器（支持预注册 PKCE OAuth）、本地 `.mcpb` 提示词扩展、macOS 服务工作流，以及 Claude Code 原生 `statusLine`（`--cca-claude-statusline`） |
| **Antigravity App / IDE** | 主窗口固定底栏与系统托盘入口，直连 `languageServer` 实现同一 Electron 进程内免重启热切线 | 跨平台 `~/.gemini/config/plugins/` 原生 App 插件（支持一键原子安装与 ZIP 导出，提供左侧 `global` 全页与右上角折叠态 `aux_pane` 右侧账户面板），以及 Antigravity IDE / VS Code 兼容状态栏 `.vsix` 扩展 |

- **共享面板规格与封闭密钥编辑**：三端进程内插件共用 [portal-widget.js](../../crates/adapters/shared/portal-widget.js)，完整配置尺寸固定为 **244 × 233 CSS 像素**（网页动作少于三项时自适应收缩，空间不足可滚动，按 `Esc` 或关闭按钮将键盘焦点归还触发入口）。开启隐私模式时立即遮蔽金额与模型详情；密钥输入框封装在预加载脚本的封闭 Shadow DOM 内，永不回填已保存的明文密钥。详细的日常操作与多密钥分组交互见[桌面插件交互说明](desktop-plugin-ux.md)与[模型支持规范](desktop-model-support.md)。

---

## Windows 进程内配置插件架构

Codex 只接受当前格式 1 的完整侧栏标记。活动标记同时绑定应用版本与实际主入口，缺少模块、标记不完整或身份不符时拒写。对已安装侧栏的副本执行汉化，须先验证原始归档与启动器，释放核验占用的临时目录后再规划译文。

### 双架构原生载荷与宿主 PE ABI 精确匹配

启用 Windows 原生门户能力的构建同时编译并内嵌 `x86_64-pc-windows-msvc` 与 `aarch64-pc-windows-msvc` 两套原生载荷：

- **严格匹配宿主真实 PE ABI**：在预览、安装与升级后自动恢复全链路解析目标宿主二进制的 PE 头、加载配置（含 `ARM64EC` 识别）与编译策略戳——`x64` 宿主（包括在 Windows ARM64 上通过 WOW64 运行的 `x64` 客户端）仅投递 `x64` `.node` 模块，原生 `ARM64` 宿主仅投递 `ARM64` `.node` 模块；遇到未知架构、混合 ABI 或摘要失配一律 Fail-Closed 拒绝部署。独立启动器 `LaunchCodex.exe` 按操作系统原生架构投递，管理器自更新则按管理器自身编译目标选包。
- **摘要绑定部署与非打包目录隔离**：[安装与恢复流程](../../src-tauri/src/commands.rs)将匹配的原生模块发布至 `<SharedStateRoot>/portal-native/portal-<sha256>.node`，由客户端主进程按固定路径与 SHA-256 校验加载；运行在非打包 Claude Desktop / Portable 进程内的模块显式绑定非打包 `Claude-3p` 配置目录，杜绝在商店版与便携版并存时误读或串写 MSIX 虚拟化 `LocalCache`。

### 三端进程内接入边界

1. **Codex Desktop（受管便携副本）**：Windows 商店原目录保持只读，用户先创建受管便携副本后再启用原侧栏。主归档、启动器与同级只读 `webview.asar` 统一纳入预览指纹并在提交前复核。日常余额与验 Key 直接在宿主主进程内按 DNS 全地址公网校验建立 TLS 请求（禁止重定向、响应体上限 `64 KiB`）；运行中切线通过宿主既有的本机 `codex app-server` `config/batchWrite` 原子更新默认线路与受管提供商表。
2. **Claude Desktop（官网可写版或商店便携克隆）**：管理器支持校验官方 MSIX 签名溯源并克隆包含 `app.asar` 与 `ion-dist.asar` 的可写便携副本。门户主进程运行时挂载于 V8 `.jsc` 字节码缓存边界外的 `.vite/build/launcher.js`，原地挂钩应用菜单与系统托盘弹窗，并在用户确认后携带官方启动参数执行同窗口位置 `1P ⇄ 3P` 重启切换；预加载脚本严格限定仅向本地 3P 非 `https:` 视图挂载底栏，绝不向远端 `https://claude.ai` 页面注入 DOM。macOS 严禁对 Claude 执行 ASAR 改包重签，以完整保留 `com.apple.security.virtualization` Cowork 虚拟机权限。
3. **Antigravity App（纯 ASAR 注入）**：Windows `Antigravity.exe` 二进制零字节修改，门户与汉化通过 `AsarOverlay` 单次合成写入 `app.asar`。主进程通过已校验 `.node` 模块直连 Windows Credential Manager（`CredReadW`，严格限定 `cca-app-manager:*` 命名空间）读取同代密钥注入 `AGY_LLM_GATEWAY_*` 环境变量，并调用 `languageServer` 重载接口在同一 Electron 进程内热切换官方与网关线路。

---

## 跨平台导出包、远程账户连接器与 CLI 状态入口

### 1. Antigravity App 原生插件与 IDE 状态栏扩展

- **一键原子安装与 ZIP 导出**：配置 `clientPortal.antigravityAppMcpUrl`（须命中 `allowedPortalHosts` 且不含用户信息、查询串或片段）后，Windows、macOS 与 Linux 用户均可在管理器点击「安装到 Antigravity App」或导出一致的 ZIP 包。`OperationCoordinator` 持锁在扫描目录外完成暂存，校验无路径重定向与符号链接后以无覆盖方式原子发布至 `~/.gemini/config/plugins/`（可通过清单标识识别改名后的手动安装；跨卷暂存不可原子移动时自动提示改用 ZIP 手动安装）。IDE 状态栏 `.vsix` 独立安装于 IDE 扩展视图，仅提供编译期白名单网页入口。
- **MCP 协议协商、预注册 PKCE OAuth 与私有元数据隔离**：
  - `mcp_config.json` 将工具范围严格收敛至只读 `account_status`，包内不含本地可执行服务或密钥。采用预注册公开 PKCE 客户端时，可在 `clientPortal.antigravityAppOAuth.clientId` 填入公开客户端 ID 并在授权服务器登记 `https://antigravity.google/oauth-callback`，由宿主完成浏览器授权、令牌交换与自动续期。
  - 连接器同时兼容逐请求协议 `2026-07-28`（从 `params._meta["io.modelcontextprotocol/clientCapabilities"]` 逐次校验 `io.modelcontextprotocol/ui` 与 `com.google.antigravity/ui` 面板扩展，支持通过 `notifications/tools/list_changed` 动态发现入口）与会话协议 `2025-11-25`（绑定 `Mcp-Session-Id`，会话过期返回 HTTP 404 时可在「插件 → 已安装 → MCP → Restart」或停用重启用插件重建会话）。
  - **防 CLI 与对话上下文泄露**：由于 CLI 可能忽略 `visibility: ["app"]`，工具对无 UI 面板能力的调用方一律不读取账户、仅在 `content` 返回通用文本提示；已核验面板的 `keyStatus` 与十进制 `balance { amount, currency }` 仅通过 `_meta["org.cca-app-manager/account"]` 私密下发。
  - **缓存 iframe 可见性遮罩**：宿主收起右侧面板时可能保留存活 iframe；参考前端辅助模块通过 `IntersectionObserver`（监听父容器裁切或宽高归零）、`visibilitychange`、`blur` 与 `pagehide` 同步清空已显金额并递增请求代次作废在途回包，确保重开面板时始终默认隐藏余额。

### 2. Claude 远程账户连接器、本地 `.mcpb` 与 CLI `statusLine`

- **标准版与 3P 远程 Streamable HTTP 连接器**：配置 `clientPortal.claudeAppMcpUrl` 后，标准版用户通过「Plugins → Add custom connector」接入并从 Artifacts 打开或固定侧栏；3P 用户可将导出 ZIP 中的 `managedMcpServers` 条目合并至网关配置（注意企业策略须保持 `disableNonessentialServices` 关闭以允许 `*.claudemcpcontent.com` 沙盒面板渲染；首次打开后可将对应会话 `Pin` 以便重启后直达恢复）。预注册公开 OAuth 客户端通过 `clientPortal.claudeAppOAuth`（`clientId`、可选 `scope` 与 `authorizationServer` 白名单签发者）随包导出，默认本地回调为 `http://127.0.0.1:53280/callback`。连接器在 MCP `2026-07-28` 下必须返回 `ttlMs` 与 `cacheScope`（静态公开目录设为 `cacheScope: "public"`，含用户状态的账户响应强制设为 `ttlMs: 0` 与 `cacheScope: "private"`，且金额仅置于面板专属工具的 `_meta` 字段）。
- **本地 `.mcpb` 扩展与 Claude Code 原生状态栏**：导出的 `.mcpb` 本地扩展仅向宿主提供静态公开服务链接与管理器预览深链（兼容新旧 MCP 握手与公开目录缓存字段，零密钥访问）。终端 Claude Code 支持在 Tab 1 一键启用或移除受管 `statusLine`（指向 `cca-app-manager --cca-claude-statusline`，防符号链接且绝不覆盖用户自定义 `statusLine`，离线毫秒级输出遮罩线路与模型状态）。

### 3. Codex 免 Node 原生 stdio MCP、兼容市场包与本机隐私配对

- **免 Node.js 原生 stdio MCP（`--cca-codex-mcp-stdio`）**：在启用 Codex 侧栏的定制构建中，Tab 3 支持一键部署指向管理器自身 `--cca-codex-mcp-stdio <server-dir>` 的原生插件目录，无需安装 Node.js 且不要求管理器后台常驻，兼容 MCP `2026-07-28` 与 `2025-11-25..2024-11-05` 握手及 `_meta["openai/ui"]` 全局侧栏入口，`content: []` 零上下文污染，直接离线只读展示本地线路摘要并默认开启隐私遮罩。
- **市场兼容包与本机 HMAC 配对通道**：导出的标准市场 ZIP 可通过 `codex plugin marketplace add .` 安装。当匹配发行版的管理器处于运行态时，兼容侧栏通过仅限当前操作系统用户访问的本机通道（Windows 拒绝远程连接的命名管道 / Unix 私有权限套接字目录）读取状态：配对文件仅存临时随机秘密，管道名绑定 `(发行版, 入口)`，每次请求与响应均绑定当次 Nonce 执行双向 HMAC 认证，并在展示金额前二次复核同一管理器会话的签名隐私心跳（失焦、断连或超过 `3.5 秒` 心跳有效期立即收起金额）。由于部分宿主外链接口仅放行 `https:` / `codex:`，面板通过仅 UI 可见的无参本地工具（如 `open_codex_status_page`、`open_codex_official_preview`）验证配对心跳后，交由操作系统协议处理器唤起管理器主窗口或独立轻量状态页（Windows 轻量状态页使用独立临时 WebView2 目录，监听 `BrowserProcessExited` 确认子进程完全退出后再安全回收目录）。
- **macOS 服务菜单（`.workflow`）**：启用 `injectNativeMenu` 时可导出限定目标宿主 Bundle ID 的 `macServicesMenu` 工作流，安装至 `~/Library/Services/` 后可从客户端顶栏「应用菜单 → 服务」一键唤起官方订阅切换预览。

---

## 官方订阅与第三方线路无损切换

Codex 与 Claude 导出包中的 `cca://portal` 切换深链严格绑定 `(发行版标识, 入口类型, 目标客户端, 动作标识)`（Windows Shell 派发时附加的单个根斜杠 `cca://portal/?...` 等价兼容，任何含子路径、重复参数、未知动作或伪造确认票据的链接一律拒绝）；可选动作 `switch_saved_provider` 仅在当前处于官方槽位、存在已获授权的保存档案且无未决恢复事务时生成预览。当客户端恢复资格在预览展示期间发生变化时，管理器自动作废旧预览票据，严禁过期提交。

本机回环 HTTP 线路遵守[四道安全护栏](connections.md#本机-http-网关的四道检查)（仅限 `allowCustomEndpoints == true` 构建在 Tab 3 手动录入 `localhost` / `127.0.0.1` / `[::1]`，同源改路径免重输、跨源强制换钥，绕过代理直连回环并全面跳过公网余额轮询）。

| 客户端 | 切至第三方 API 槽位（`ProviderProfile`） | 切回官方订阅槽位（`OfficialProfile`）的无损保障 |
|---|---|---|
| **Codex Desktop / CLI** | 维护 `cca_managed` 提供商与 `wire_api = "responses"`；勾选同步历史时自动扫描 `$CODEX_HOME` 与 `sqlite/` 下最高数字代次的 `state_*.sqlite` 及会话 JSONL 首行 | 仅回写受管字段，优先保留宿主已刷新的最新 OAuth 令牌及用户注释、MCP、项目配置与语言偏好；运行中改默认线路与批量迁移旧会话分开确认 |
| **Claude Desktop / Code** | Desktop 管理 `Claude-3p/configLibrary` 与部署模式；Code 管理 `~/.claude/settings.json` 认证与模型映射 | 官方登录态与本地 Code 历史分层保全；Windows 检出多账号/多组织会话桶时强制弹窗显式指定来源与目标桶 |
| **Antigravity App** | 支持 `openai` 与 `genai` 双协议；Windows 受保护门户通过同代系统凭据注入环境变量（`config.json` 零明文密钥），无门户原生模式写入 `config.json` | 回到 Google 官方登录并完整保留用户自装插件；首次接管前的外部手写网关加密备份仅供核查，切回官方绝不自动重开旧外部网关 |

- **Antigravity 零外发安全阻断与卸载同事务交接**：在受保护门户模式下，若当前选定网关但系统凭据缺失或代次失配，宿主主进程会将网关指向本地零外发阻断地址 `http://127.0.0.1:0`（既不向旧网关发包，也不静默退回官方 OAuth），同时保留门户栏供重填密钥或切回官方。单独移除门户或完整还原原版前，工作台先预检路由指针与 `config.json`（存在未知外部网关篡改时阻断改包），并将原生配置交接回执与 `app.asar` 改写纳入**同一笔 WAL 事务**：归档提交前中断一并回滚；归档提交后若凭据库暂不可用，重试时严格核对同一安装实例、已提交归档摘要、路由指针与凭据代次，确认无误后将同代密钥合并写回原生 `config.json` 并置 `gateway.enabled = true`。

---

## 自适应余额契约与密钥有效性状态机

### 余额适配格式契约

编译期门户支持通过 `liveBalance`（管理器与状态页通用）及 `codexInProcessBalance`（支持多网关账务方言、独立余额域名与冷却配置）声明只读额度契约。当专用余额域名与模型域名不同源时，两个域名均须列入 `allowedPortalHosts`，且必须显式开启 `allowModelKeyOnBalanceOrigin: true`（安装预览会明确披露接收模型密钥的余额域名，且仅在模型域独立核验通过后才发起固定路径 HTTPS GET）。

受支持的余额响应按服务端明确声明的 `CNY` 或 `USD` 原币种展示（不做汇率换算，人民币低额预警阈值 `lowBalanceWarnCny` 仅对 `CNY` 生效），支持零值与透支负数（如 `-¥5.20`、`-$5.20`）：

| `format` | 响应核验字段 | 展示口径与判定规则 |
| --- | --- | --- |
| `reportedBalance` | 有限数值 `balance`、`currency`（`CNY` 或 `USD`）与 `scope`（顶层或 `data` 对象内） | 按 `scope` 展示 `accountAvailable`（账户可用余额，Antigravity 直读强制要求此项）、`wallet`、`subscription`、`rebate` 或 `keyBudget`；字段缺失或越界自动回退 L1 |
| `usdKeyBudget` / `usdKeyLimit` | 有限数值 `budget` + `remaining` 或 `limit` + `limit_remaining`（如 OpenRouter 当前密钥接口） | 展示美元密钥剩余额度（支持保留高精度小数位） |
| `sub2ApiUsage` | Sub2API `GET /v1/usage` 的 `mode`、`unit`（美元）及匹配的 `balance` / `subscription` / `quota` | 先独立核验模型密钥；模型端返回 `403 INSUFFICIENT_BALANCE` 或 `429 API_KEY_QUOTA_EXHAUSTED` 时仍允许读取同源只读余额（密钥标为待核验）；仅 `401` 或 `403 API_KEY_EXPIRED` 判为密钥无效 |
| `newApiTokenUsage` | New API `GET /api/usage/token/` 的 `code: true` 与 `data.object: "token_usage"`，配合编译期指定的 `scope`（`wallet` / `keyBudget`）、`currency` 与 `quotaUnitsPerCurrencyUnit` | 由于 New API 模型端 `401` 也可能代表配额耗尽，必须同源只读额度端同样返回 `401` 才判密钥失效；选 `wallet` 读取 `data.user_quota.total_available`，选 `keyBudget` 核对有限令牌 `data.total_available` |

### 状态转移与独立验钥解耦

```mermaid
stateDiagram-v2
  [*] --> OfficialModeActive: 当前处于官方订阅模式
  [*] --> InvalidKey: 已启用同源探针，受管 API 线路的本地密钥缺失
  [*] --> ProbingBalance: API 模式且有本地密钥并启用 liveBalance
  [*] --> ProbingKey: API 模式且仅启用 keyValidation
  [*] --> DirectPortalL1: API 模式且未启用任何探针

  OfficialModeActive --> InvalidKey: 切至受管 API 线路，启用同源探针且本地密钥缺失
  OfficialModeActive --> ProbingBalance: 切至服务商 API 模式并启用 liveBalance
  OfficialModeActive --> ProbingKey: 切至服务商 API 模式且仅启用 keyValidation
  OfficialModeActive --> DirectPortalL1: 切至服务商 API 模式且未启用探针

  ProbingBalance --> LiveBalanceL2: 200 OK 且金额与 CNY 或 USD 契约匹配
  ProbingBalance --> ProbingKey: 404/405/501 (余额接口会话熔断) 或 401/403 (交由 keyValidation 复核)
  ProbingBalance --> DirectPortalL1: 401/403 (无独立核验结果) 或 404/405/501 (未配 keyValidation) 或 超时/429/5xx/3xx拦截

  ProbingKey --> DirectPortalL1: 200 OK 且返回有效的非空模型列表
  ProbingKey --> InvalidKey: 401/403 明确密钥错误码 (确认鉴权失败)
  ProbingKey --> DirectPortalL1: 超时/429/5xx/3xx拦截/无明确失效码 (保持未验证，不误报失效)

  LiveBalanceL2 --> ProbingBalance: 窗口聚焦且超过冷却期 或 手动刷新
  LiveBalanceL2 --> InvalidKey: 本地密钥被清空
  LiveBalanceL2 --> OfficialModeActive: 切回官方订阅模式

  DirectPortalL1 --> ProbingBalance: 手动重试 (余额接口未熔断)
  DirectPortalL1 --> ProbingKey: 手动重试 (余额接口已熔断) 或 本地密钥指纹变更
  DirectPortalL1 --> InvalidKey: 本地密钥被清空
  DirectPortalL1 --> OfficialModeActive: 切回官方订阅模式

  InvalidKey --> ProbingBalance: 本地密钥指纹变更 或 手动重试 (已启用且未熔断 liveBalance)
  InvalidKey --> ProbingKey: 本地密钥指纹变更 或 手动重试 (liveBalance 已熔断或未启用、已启用 keyValidation)
  InvalidKey --> DirectPortalL1: 本地密钥已填入 (未启用任何探针)
  InvalidKey --> OfficialModeActive: 切回官方订阅模式
```

1. **防账务接口拒绝误报密钥失效**：当服务商未向推理模型 Key 开放账务接口（返回 `404/405/501` 或账务权限 `401/403`）时，引擎自动调用同源零 Token `keyValidation`（`GET /v1/models`）独立复核——只要返回至少含 1 个有效非空模型 `id` 的 JSON 列表，即保持 `DirectPortalL1` 公开网页入口并熔断无效的余额轮询。仅当受管本地密钥缺失，或独立核验返回明确密钥失效错误码（如 `error.code == "invalid_api_key"`、Sub2API `INVALID_API_KEY` / `API_KEY_DISABLED` / `403 API_KEY_EXPIRED`，或 New API 双路同源 `401`）时，才进入 `InvalidKey` 并展示 `visibleWhen: "key_invalid"` 条件官网入口（用户点击该条件官网入口前还会实时重核一次身份，一旦密钥已恢复立即自动撤下）。
2. **退避限流、零重定向与同代身份隔离**：公网探针仅直连核准 HTTPS 源、禁止跟随任何 `3xx` 重定向，并拒绝 HTML 登录页或畸形 JSON；瞬时网络故障按 `60 → 120 → 240 → 300 秒` 退避。同一宿主多窗口共享密钥核验结论但各自按账户身份隔离显示，换线、换钥或开启隐私模式时立即清空旧金额并丢弃在途迟到响应。

---

## 编译期 CCA_FLAVOR_CONFIG 契约（schemaVersion: 1）

[编译期策略校验器](../../src-tauri/build_support/flavor_presentation.rs)在构建阶段对 `clientPortal` 执行严格静态核验：强制要求全部动作与探针 URL 使用 `https://`、无内嵌凭据/查询串/片段且精确命中 `allowedPortalHosts`；校验静态几何 SVG 或 `<= 512×512` PNG（`<= 512 KiB`，拒绝 `<script>` 与 `on*` 事件属性，相对路径统一按 `CCA_FLAVOR_CONFIG` 所在目录解析）；限制 `actions` 数量并强制 `switch_official` 为 `visibleWhen: "always"`（公开静态导出包自动剔除 `"key_invalid"` 条件动作）；启用 `managedModelDiscovery` 时强制要求配套 `/v1/models` `keyValidation`。以下为完整配置示例：

```json
{
  "schemaVersion": 1,
  "flavorId": "example-flavor",
  "allowCustomEndpoints": false,
  "alwaysAllowOfficialSubscription": true,
  "allowedEndpointHosts": ["example-provider.com"],
  "clientPortal": {
    "enabled": true,
    "portalId": "provider-portal",
    "displayName": "服务商账户",
    "badgeIconSvgPath": "/abs/path/outside-repo/portal-icon.svg",
    "allowedPortalHosts": ["example-provider.com"],
    "defaultOptIn": true,
    "allowUserToggle": true,
    "showOfficialSwitchAction": true,
    "clients": {
      "antigravity": {
        "enabled": true,
        "primaryPlacement": "status_bar_right",
        "fallbackFloating": true,
        "injectNativeMenu": false
      },
      "codex": {
        "enabled": true,
        "primaryPlacement": "sidebar_bottom",
        "collapsedPlacement": "title_bar_right",
        "fallbackFloating": true,
        "injectNativeMenu": true
      },
      "claude": {
        "enabled": true,
        "primaryPlacement": "sidebar_bottom",
        "collapsedPlacement": "sidebar_collapsed_bottom",
        "fallbackFloating": true,
        "injectNativeMenu": true,
        "injectTrayMenu": true
      }
    },
    "actions": [
      {
        "id": "homepage",
        "label": "访问官网首页",
        "kind": "open_url",
        "url": "https://example-provider.com/",
        "visibleWhen": "key_invalid"
      },
      {
        "id": "balance",
        "label": "查余额 / 套餐",
        "kind": "open_url",
        "url": "https://example-provider.com/console/topup",
        "visibleWhen": "always"
      },
      {
        "id": "recharge",
        "label": "去充值 / 买套餐",
        "kind": "open_url",
        "url": "https://example-provider.com/console/topup",
        "visibleWhen": "always"
      },
      {
        "id": "usage",
        "label": "使用记录对账",
        "kind": "open_url",
        "url": "https://example-provider.com/console/log",
        "visibleWhen": "always"
      },
      {
        "id": "keys",
        "label": "API 密钥与分组",
        "kind": "open_url",
        "url": "https://example-provider.com/console/token",
        "visibleWhen": "always"
      },
      {
        "id": "switch_official",
        "label": "切回官方订阅 / 切换线路",
        "kind": "manager_deep_link",
        "route": "switch-mode",
        "visibleWhen": "always"
      }
    ],
    "keyValidation": {
      "enabled": true,
      "endpointUrl": "https://example-provider.com/v1/models",
      "authHeader": "bearer",
      "cooldownSec": 60
    },
    "liveBalance": {
      "enabled": true,
      "mode": "adaptive",
      "endpointUrl": "https://example-provider.com/v1/account/balance",
      "refreshCooldownSec": 60,
      "lowBalanceWarnCny": 10.0,
      "fallbackToDirectPortal": true
    }
  }
}
```

---

## 工程安全不变量

1. **公开仓零品牌污染与默认纯净构建**：所有源码、单测、脚本与文档严禁硬编码下游私有商业域名或品牌名；默认构建（`clientPortal: null`）不包含定制门户模板与探针策略，一切服务商域名、图标、显示名称与能力开关均由仓库外 `CCA_FLAVOR_CONFIG` 在编译期注入。
2. **固定 `actionId` 查表防 `openExternal` 任意地址打开**：主进程 IPC 严禁接收渲染层传入的任意 URL 字符串，仅接受固定动作枚举 `actionId`（含条件动作 `homepage`），在主进程编译期白名单表中查出核准的 `https://` 地址并复核当前身份后才交由系统浏览器打开。
3. **编译期静态固化、零 `innerHTML` 与封闭 Shadow DOM**：所有植入面板逻辑、样式与矢量图标均随构建静态固化，全面通过 `createElement` / `textContent` / `createElementNS` 等安全 DOM 接口填充文本，并将密钥输入框隔离在封闭 Shadow DOM 内（永不回填已存密钥，彻底隔离宿主页面脚本与 XSS）。
4. **可逆独立哨兵、`AsarOverlay` 单事务与受限包零写盘**：插件标记与汉化层分开识别，统一在已校验同版 `BackupSet` 原件上通过 `AsarOverlay` 与文件 WAL 事务一次性核对改包及 PE / Mach-O / `Info.plist` 完整性摘要槽；遇到开启受限权限（如 Cowork 虚拟化、动态库验证或受限 Profile）的 macOS 应用包一律 Fail-Closed 零写盘并保留外部服务/连接器入口。
5. **最小凭据接触、零对话遥测与公私探针隔离**：只读余额与独立验 Key 请求绝不采集或发送任何对话正文与用户行为遥测，严格受当前活动来源、用户显式操作与隐私模式门控约束；本机回环 HTTP 线路与编译期预设的公网 HTTPS 探针严格隔离授权，绝不将本机密钥发往公网探针。
