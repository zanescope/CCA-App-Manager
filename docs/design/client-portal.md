# 构建期客户端快捷入口与官方订阅无损互切设计（M3A）

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md) · [接口配置与发行版定制](connections.md) · [客户端适配与词库](localization.md)

M3A 的目标是在社区版保持零植入的前提下，让下游发行版通过 `CCA_FLAVOR_CONFIG`（`schemaVersion: 2`）为 Codex Desktop、Claude Desktop 和 Antigravity 配置快捷入口。已交付的入口由用户单独安装，官方订阅与第三方 API 切换复用管理器的预览与确认流程。管理器可按发行配置显示受管线路的余额与密钥状态，宿主内精确位置继续单独验收。

下文的“已实现”部分记录各版本实际使用的通道和宿主证据。用户仅在首次配置时打开完整管理器的目标，按[一次配置后的日常使用与验收](#一次配置后的日常使用与验收)独立签收。

### Antigravity App 的服务商面板

独立 Antigravity App 是面向普通用户的首选入口。导出的 App 插件从左侧「插件」打开服务商面板。若发行版配置了公开服务链接，插件详情也会显示链接。服务商启用右侧面板后，收起左栏时也可从右上角「⋯ → 插件（Plugins）」打开。安装时将解压后的插件文件夹放在 `~/.gemini/config/plugins/`，然后在「自定义 → 已安装」核对入口。Windows 实测中，若 MCP 持续显示「Starting…」且左侧入口未出现，在插件详情禁用再启用该插件可重新连接。卸载时使用该列表中的「移除（Remove）」。配置了公开服务链接的发行版可选导出 IDE 状态栏安装包。

Windows 的 App 插件可从 CCA 的服务商入口点选「安装到 Antigravity App」。原生命令从系统取得当前用户目录，并按定制发行版生成与 ZIP 相同的插件。`OperationCoordinator` 持有目标锁，将完整包暂存在插件扫描目录之外，再以无覆盖方式原子发布到 `~/.gemini/config/plugins/`。原生端拒绝重解析点，并通过清单标识识别改过文件夹名的旧版手动安装。位置占用或已有插件时，使用者可在 App 内核对。首次授权和移除在 App 的「自定义 → 已安装」完成。ZIP 继续提供手动安装。 [App 插件安装](https://antigravity.google/docs/plugins#manual-plugin-installation)

Windows App `2.37.0` 已从正在运行的隔离窗口识别原生命令发布的插件，重复安装保留同一包。该宿主初次识别后显示 `Starting…`，在原生插件详情停用再启用后，左侧入口能打开账户面板。安装测试进程退出后，面板的 3 次合成查询通过，初始和再次遮罩时保持隐藏，稳定查询区间的 Windows Job 累计进程数保持 27。 [Windows 一次安装验收](../acceptance/antigravity-app-windows-plugin.json)

2026-12-04 在全新的隔离 Windows 配置中，原生安装命令在 Antigravity App 2.37.0 启动前发布插件，5 个文件与 ZIP 导出一致。Windows Job 首次采样后约 5.3 秒完成工具发现。使用者完成首次隐私确认后，可直接从左侧「插件」打开账户面板。本次 5 次合成查询覆盖首次遮罩、主动查看、再次遮罩、断线和重连。稳定查询区间的 Windows Job 累计进程数保持 27，22,140 个遮罩采样帧的金额误显为零。定制版原生安装 IPC 专项通过。验毕清理了独立配置和回环服务。[Windows App 冷启动验收](../acceptance/antigravity-app-windows-plugin.json)

定制发行可选填 `clientPortal.antigravityAppMcpUrl`，指向服务商已有的 HTTPS MCP Apps 连接器。主机必须列入 `allowedPortalHosts`，地址使用无账号、查询串和片段的公开 URL。导出包提交给 App 的配置只声明服务地址和 `account_status` 工具，首次授权由 App 完成。包内没有本地服务器、启动命令或密钥。社区版保持零植入。[App 插件安装](https://antigravity.google/docs/plugins#manual-plugin-installation) · [MCP Apps 面板契约](https://antigravity.google/docs/mcp-apps)

只启用 Antigravity App 并配置账户连接器时，`actions` 可以省略。Windows 可直接安装或保存 ZIP，包内包含插件清单、账户连接器和安装说明。IDE 状态栏仍以公开服务链接为前提。启用 Codex 或 Claude 的发行继续要求提供预览切回官方的动作。[插件清单与目录结构](https://antigravity.google/docs/build-plugins)

定制方可以为同一个 `account_status`、同一个 `ui://` 资源同时声明 `global` 和 `aux_pane`。用户主动选择入口时，App 用空参数打开面板。服务商负责只读授权、脱敏和隐私默认值，密钥留在服务端。导出包的 `CONNECTOR.md` 提供入口声明、结果投影与遮罩参考代码。参考处理器先检查当前连接协商的面板能力，再读取已授权账户。会话和 CLI 路径收到通用提示，余额与密钥状态限于面板的 `_meta` 字段。客户端从私有字段读取结果，缺少字段时保持遮罩。宿主缓存隐藏 iframe 时，离开视口、失焦或页面隐藏会清空金额，并让在途金额回复失效。定制验收覆盖 App 私有字段转交、CLI 结果、授权、刷新、重开、隐私、断连重连及查询进程对比。服务商的余额契约在定制时确认。[Antigravity MCP Apps 入口与面板生命周期](https://antigravity.google/docs/mcp-apps/#entrypoints)

Windows App `2.37.0` 已通过临时插件注册、从原生 Plugins 打开面板和原生移除。退出 CCA 后，原窗口使用回环测试服务完成 9 次合成账户查询。首次打开和重连均隐藏余额。断线时清空旧金额并将密钥标为暂不可核验。重连后恢复密钥状态，用户主动显示金额后才读到新余额。迟到的一次金额回复被丢弃，隐私开启的 8,340 个展示层采样帧中金额误显为零。[Windows App 验收记录](../acceptance/antigravity-app-windows-plugin.json)

早先的 12,728 个 Windows 进程快照中，CCA 始终缺席，首次加载时观察到一个 App 自有进程。累计计数复验使用同一版本的隔离配置，在宿主开始运行前加入 Windows Job。装入合成插件前累计为 25，安装后为 26，首次打开面板后为 27。首次打开新增的是 App 自有 `Antigravity.exe` 渲染进程。13 次查询含断连和重连，累计始终为 27。隐私开启的 25,830 个展示层采样帧中金额误显为零。真实服务商的 HTTPS、授权、实额与隐私实现继续待验。[Windows App 验收记录](../acceptance/antigravity-app-windows-plugin.json) · [Windows Job 累计进程计数](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information)

2026-12-04，Windows App `2.37.0` 在收起左栏后，从右上角「⋯ → Plugins」打开右侧账户面板，空白会话也可使用。同一连接器的左侧全页入口继续可用。旧合成面板重开时会显示缓存中的金额。使用导出包里的遮罩参考函数后，右侧面板关闭即清空，重开同一 iframe 后保持遮罩。左侧全页重开也默认遮罩。回归丢弃了一次迟到的金额回复，18,362 个遮罩采样帧的误显为零。右侧查询和重连的 Windows Job 累计进程数保持 27，左侧全页交互保持 28。真实连接器的接入与隐私表现随服务商联调验证。[Windows App 验收记录](../acceptance/antigravity-app-windows-plugin.json)

Windows Antigravity App `2.37.0` 的隔离安装通过主窗口汉化、重复应用和字节还原。收起左侧栏后，原生 Plugins 菜单仍可打开右侧面板，左侧全页入口也可用。10 次回环合成查询覆盖缓存重开、迟到回执、断连和重连。右侧查询期间 Windows Job 累计进程数保持 26，1,083 个遮罩采样帧内未观察到金额误显。App 固定底栏仍需可验证的独立挂载点。[Windows App 兼容性验收](../acceptance/native-bottom-windows.json)

Windows App `2.37.0` 已复验导出参考实现的私有账户结果。使用同一个隔离原版宿主，从左侧全页和收起左栏后的右侧面板读取 `_meta` 中的合成金额和密钥状态。模拟无 UI 客户端请求仅取得通用提示，账户读取次数为零。10 次合成查询中，9 次完成，1 次人为断线；遮罩响应未包含金额。两处面板累计核对 17,586 个遮罩采样帧，金额误显为零，丢弃 1 次迟到金额回复。重连后的状态刷新与右侧面板重开均保持金额遮罩。面板稳定后，全页断连重连区间及右侧显示刷新区间的 Windows Job 累计进程数各自保持不变。[Windows App 私有结果复验](../acceptance/antigravity-app-windows-plugin.json)

### Codex 原侧栏查询原型

原型在经校验的 Windows Codex Desktop 便携副本中试验原侧栏账户查询。查询由现有主进程向既有本机 App Server 读取活动线路，并向发行配置绑定的同源只读端点发送固定请求。现有隔离 preload 负责将余额和密钥状态挂载到原侧栏。交给展示层的字段只有状态和已通过隐私门控的金额。社区版默认关闭。

原型限已取得原版摘要的 Windows 构建和隔离模拟服务。暂存例程使用仓库的 ASAR 暂存与完整性校验，输出到新的测试目录。[原型暂存例程](../../crates/adapters/codex/examples/stage_account_portal.rs)

Windows 商店包 `26.1120.6357.0` 在新配置中会先显示 ChatGPT 的首次使用引导。通过宿主自己的引导控件进入 Codex 模式后，正常侧栏显示在 `app-shell-sidebar`。旧探针使用的拖拽标记只在拖拽时出现。原型现只在展开的 Codex 侧栏挂载，收起侧栏或离开 Codex 模式时撤下。

固定构建的 Windows 隔离原型已验收。一次性暂存工具退出后，真实侧栏可查询模拟余额与密钥状态，覆盖断连回退、恢复查询和独立确认密钥无效。两种隐私状态各四次点击期间，Windows Job Object 的累计进程数没有增加。隐私开启的冷启动和重连从入口挂载前开始观测，15,647 次逐帧采样和金额 DOM 变更均未检出金额。宿主自身的首次运行时安装另作记录，最终查询在它结束后执行。[Windows 原型验收记录](../acceptance/codex-in-process-prototype.json)

### Codex 原侧栏的一次配置

定制发行版通过 `clientPortal.codexInProcessSidebar: true` 编译此入口。配置须启用 Codex 的 `sidebar` 展示方式和余额、密钥两条探针。两条探针使用同源的公开 HTTPS 地址，锁定发行版的接口白名单须包含同一主机。侧栏在受管 API 线路同源时才查询，沿用管理器保存的隐私选择。首次配置时默认隐藏金额。社区版与未启用此字段的发行版不打包侧栏脚本。

Tab 1 先使用「创建便携副本」登记目标，再预览安装及确认。原包版本固定为 Windows `26.1120.6357.0`，安装前核对 `app.asar` 与 `ChatGPT.exe` 的双摘要。预览凭证有效五分钟，并绑定目标、操作、当前文件与发行策略。确认后经统一事务写入两份文件，移除时从匹配的原版版本备份还原。已安装此入口的副本需要先移除入口，再对同一套文件执行汉化。正常使用时从便携副本直接打开 Codex 原侧栏。

开启 Codex 原侧栏的 Windows x64 定制构建通过 Tauri 的构建钩子打包 Node-API 模块。模块随原侧栏写入同一个 ASAR，在 Codex 主进程内调用现有 connections 引擎。用户先在管理器保存 API 线路，之后在原侧栏预览并确认新会话的默认线路。切回官方仍走预览和确认，恢复结果由现有活动槽位和受管配置共同核对。[运行中切换与恢复](connections.md#codex-原侧栏运行中切换)

2026-12-03 使用真实商店包和生产 Tauri 命令验证一次配置、旧预览与重复提交拦截、运行中阻断及字节级还原，预览拒绝将只读商店原件作为写入目标。以已完成宿主引导的隔离配置冷启动，安装进程退出后直接在真实原侧栏查询。四个查询场景在两种隐私状态下各执行一次，每次点击前观察 3.2 秒稳定窗口，八个查询窗口的 Windows Job 进程增量均为零。隐私开启时从挂载前开始观测，4,227 帧中金额写入和显示均为零。宿主退出后移除入口，两份目标文件的 SHA-256 与原版一致。[Windows 一次配置验收记录](../acceptance/codex-in-process-windows-install.json)

Windows 固定版的正式原侧栏切换已验收。隔离宿主从现有 Windows 凭据库加载已保存线路，通过预览和确认完成官方 → API → 官方。取消保持原配置，旧确认保留外部配置改动。夹具在首次 App Server 提交成功后丢弃回执，恢复入口核对磁盘并发布槽位，两次有效确认各提交一次。切回官方清除受管线路表和 API 密钥，真实 OAuth 登录可读取官方额度。宿主稳定后，五个交互阶段的 Windows Job 累计进程数保持 53，OAuth 文件与两条可见的合成历史逐阶段字节一致。侧栏和应用日志核对均未出现凭据。[Windows Codex 原侧栏切换验收](../acceptance/windows-codex-native-route-switch.json)

真实服务商、其他宿主版本与平台、Claude、Antigravity 继续分别验收。

#### Codex 原侧栏的正式 HTTPS 回归

侧栏与管理器对受管线路使用同源探针。侧栏校验 DNS 返回的全部 IPv4 和 IPv6 地址，在通过验证的地址上建立 TLS 连接，并校验证书和原始主机名。余额与密钥核验各请求配置中的原地址。两条探针遇到重定向均结束，余额响应超出 64 KiB 或无法完整解码时保持金额栏为空。

余额端点拒绝鉴权、不支持查询，或返回结构完整的业务对象且缺少可用人民币金额时，通过独立的模型列表探针核验密钥。回退 L1 时金额栏留空。冷却期内沿用当前线路的密钥结论，每次展示余额都使用本次完整响应。更换密钥、切换端点或更换连接后，下一次查询按当前线路重新核验。线路变化、窗口导航或取消请求时丢弃旧结果。

本机 TLS 回归使用合成密钥、测试证书和本地服务，覆盖证书与主机名失败、公网及混合 DNS 答案、两路重定向、分块越限、换钥、断连重连、窗口导航和取消。真实服务商的金额、鉴权语义和响应格式以联调结果为准。

新增回归覆盖余额端点返回 HTTP 200 订阅限额结构时的独立核验。单独验证模型列表成功、核验暂时不可用、明确拒绝鉴权和冷却期，并检查这些状态下传给界面的字段。

2026-12-03 在固定 Windows 构建 `26.1120.6357.0` 上用新版脚本复测真实侧栏。首轮点击时观察到宿主启动 Git 和 `node_repl`，暂未确认另外两个短进程。复验在宿主启动稳定后进行，八个回环查询窗口的 Windows Job 累计进程增量均为零。隐私开启的冷启动和重连共采样 8,976 帧，金额写入和显示均为零。

#### 真实服务商联调

2026-12-03 使用专用测试凭据只读预检。独立核验端点以 HTTP 200 返回了有效的模型列表。余额候选端点以 HTTP 200 返回订阅限额结构，缺少可用人民币余额，另一个候选额度接口返回 HTTP 404。实时余额及带真实金额的隐私遮罩继续待验。

隔离宿主首次运行时，系统 DNS 返回 `198.18.0.0/15` 保留地址，公网地址校验拒绝该路由。后续复验只在测试副本内提供经独立核对的公开 DNS 答案，继续使用正式的地址检查和域名证书验证。

使用真实 App Server、正式账户查询脚本和测试 IPC 边界，验证了独立核验成功、模拟断连时退回 L1、重连核验成功以及关闭隐私时金额仍为空。有效核验窗口的余额与密钥探针均取得真实 HTTP 200，四份本机日志的凭据扫描匹配数为零。

固定 Windows 构建 `26.1120.6357.0` 的真实原侧栏通过四个场景。隐私开启时独立核验成功，模拟传输中断时回退 L1，重连后恢复核验状态，关闭隐私后仍按 L1 显示密钥状态。三次在线查询均收到余额与核验端点的真实 HTTP 200。四次查询的 Windows Job 累计进程增量均为零。从挂载前开始观察，隐私开启期间采样 4,742 帧，金额写入和显示均为零。渲染层、诊断输出和 25 份本机日志的凭据扫描匹配数为零。管理器保持原窗口和进程，验收临时配置已清理。

2026-12-03 以控制台已知的人民币可用余额补查同一模型密钥能访问的接口。兼容订阅接口返回不限额占位值，结合 HTTP 200 的用量接口也无法还原控制台余额。账户资料接口返回 HTTP 401，候选令牌额度路径的两种尾斜杠形式均返回 HTTP 404，同一密钥的模型列表核验仍返回 HTTP 200。该线路在侧栏保持 L1，待确认模型密钥可读的余额契约后再验收实时余额、实额隐私遮罩和有金额时的断连重连。

旧版 MCP 侧栏及按需 WebView2 窗口已有独立的历史验证。它们使用额外进程，已退出当前日常使用路线。

---

## 已实现的品牌与可选入口

构建时通过 `CCA_FLAVOR_CONFIG` 选择发行配置。`branding` 支持 `appName`、`subtitle`、`badgeText`、`footerText`、`themeAccent`（六位十六进制颜色）和 `supportLinks`。管理器从原生端读取公开配置。品牌 Logo 由 `CCA_FLAVOR_LOGO_PATH` 指定，入口图标由 `clientPortal.badgeIconSvgPath` 指定。相对图片路径从发行配置文件所在目录解析。构建器接受静态 SVG 几何图形及最大 512×512 的 PNG，单文件上限 512 KiB。安装包名称、系统窗口标题和安装图标可通过 Tauri 构建配置覆盖。

默认社区构建的 `clientPortal` 为 `null`，原生程序在编译时排除宿主扩展生成器，管理器不展示入口或创建下载文件。定制版在导航中展示配置的入口名称。页面列出已启用且有可用动作的客户端和目的主机，只有用户点击「保存入口安装包」才会向系统下载目录写入新文件。重名导出另存为新文件。安装和卸载均由用户在对应宿主中执行，汉化、升级或切换连接不会隐式安装入口。

| 客户端 | 当前交付的入口 | 安装与使用 |
| --- | --- | --- |
| Codex Desktop | 本地插件市场 ZIP 和显式调用的快捷入口技能 | 解压到保留目录，在该目录执行 `codex plugin marketplace add .`，从插件列表选中本地市场并安装。 |
| Claude Desktop | 提供只读快捷入口列表的本地 MCP 提示词扩展 `.mcpb` | 在桌面设置的扩展管理里打开高级设置，选择「安装扩展」并选中导出的包。 |
| Antigravity | 本地插件 ZIP、起始提示和快捷入口技能 | 解压到保留目录，通过 `/plugin install <解压目录>` 安装后，从插件或技能入口打开。当前支持配置的公开网页动作。 |

宿主支持的包结构与安装说明见 [Codex 插件文档](https://developers.openai.com/plugins/build/plugins)、[Claude Desktop 本地扩展文档](https://support.claude.com/en/articles/10949351-getting-started-with-local-mcp-servers-on-claude-desktop) 和 [Antigravity 插件文档](https://antigravity.google/docs/plugins)。

公开网页动作在构建时校验 HTTPS 与精确主机白名单。管理器从原生动作表按 ID 查找目的地；导出的离线包展示生成时核准的静态链接。发行版变更网页地址后，需要重新导出并更新已安装的包。Codex 和 Claude 的「切回官方」链接绑定发行版、入口和目标客户端，接收方重新校验当前配置，再将请求送入 Tab 3。点击链接、查看预览或取消均不写入客户端配置。用户确认后原生端消费一次性票据。若宿主限制自定义协议，用户可从管理器直接进入同一预览流程。Antigravity 当前未实现官方连接槽位。

静态入口基线为 `8841b9a`。构建器校验探针的目标地址，公开静态动作排除 `visibleWhen: "key_invalid"` 项。macOS、Linux 的系统级深链激活继续保留待实测状态。

### 可选的侧栏和状态栏安装包

发行配置可在 `clientPortal.clients.<客户端>` 明确指定 `presentation`。省略该字段时保留原有静态包。管理器默认选择静态包，用户选择其他类型并点击「保存入口安装包」后才生成文件。社区版排除原生生成器。锁定版的原生命令核对目标客户端、可用动作和构建时启用的位置。导出、安装或固定入口均不提交连接变更。

| 目标与配置 | 人工验收路径 | 移除方式 |
| --- | --- | --- |
| Codex Desktop · `sidebar` | 在「安装包类型」选择 Codex 全局侧栏，解压 ZIP，按包内说明添加本地市场并安装插件。需要本地 Node.js 和支持全局入口的桌面版本。 | 卸载该插件并移除同名本地市场。 |
| Claude · `sidebar` | 选择 Claude 侧栏连接器，解压后由发行方将只读服务部署到自己的 HTTPS 地址。在启用统一 Claude 体验的账户添加并连接自定义远程连接器，再固定到侧栏。 | 取消固定、断开连接器；发行方可停止服务。 |
| Antigravity IDE · `ideStatusBar` | 在 IDE 扩展视图从 VSIX 安装，打开右侧状态栏入口并选择网页动作。若 `defaultOptIn` 为 `false`，先在扩展设置勾选「在右侧状态栏显示本发行版的服务入口」。 | 在扩展视图禁用或卸载。 |

Codex 与 Claude 侧栏里的官方切换链接由当前构建生成。用户点击后，管理器重新验证发行版、入口和目标客户端，展示 Tab 3 预览，用户确认后才提交。限制自定义协议的宿主可从管理器走同一预览。Antigravity IDE 入口提供公开网页动作。[Codex 侧栏元数据](https://developers.openai.com/plugins/build/extensions) · [Claude 侧栏的远程连接器与账户要求](https://claude.com/docs/connectors/building/mcp-apps/entry-points) · [VS Code 状态栏 API](https://code.visualstudio.com/api/references/vscode-api#window.createStatusBarItem)

侧栏和 IDE 状态栏的基线为 `674146a`。蓝图中的账号区左下角和折叠态精确定位仍待适配与真机验收。IDE 扩展和独立 Desktop 插件分别安装。存量汉化事务、宿主原包还原、余额和密钥状态分别保留原验收条件。Claude 静态扩展的新旧协议验收见[Windows 本地扩展验收](#windows-本地扩展验收)。


### 侧栏中查看账户状态

| 入口 | 账户状态如何显示 |
| --- | --- |
| Codex 全局侧栏 | 在支持全局入口的桌面版中打开本地插件。启用了状态探针且匹配的管理器正在运行时，打开的面板直接显示当前官方、实时余额、L1 回退或已确认密钥无效状态。侧栏图标上的数字和账号区精确位置仍待宿主支持。 |
| Claude 固定侧栏 | Claude 要求全局入口使用远程连接器。目录中的状态链接打开本机管理器，并选中 Claude Desktop。该远程服务只接收公开目录请求。本地 MCPB 可以单独安装，但不具备远程连接器的侧栏固定能力。 |

Codex 的账户读取工具只对插件界面可见，金额与状态仅通过工具结果的 `_meta` 传给该界面。公共 HTML 和工具目录可缓存，账户读取结果不进入会话正文或公共缓存。管理器隐私模式遮蔽金额和低余额提示。确认密钥无效时，侧栏可引导用户前往管理器，由管理器复核后提供官网。连接不可用时保留公开网页操作和只读管理器链接。[OpenAI 全局入口](https://developers.openai.com/plugins/build/extensions) · [OpenAI 工具可见性与结果](https://developers.openai.com/plugins/reference) · [Claude 远程侧栏条件](https://claude.com/docs/connectors/building/mcp-apps/entry-points)

本机通道的授权边界是操作系统用户。Windows 使用拒绝远程连接的命名管道，Unix 使用仅当前用户可访问的套接字目录。本机配对文件保存临时随机值，管道名绑定发行版和入口，每次读请求与对应响应分别使用 HMAC 认证，并绑定本次请求的随机数。文件中没有服务商凭据或余额。正式支持的读取只返回显示所需的模式、可选金额及布尔标志。隐私心跳不读钥匙串，也不发起服务商请求。面板失焦时清空个人状态，重新获焦后重新读取；若首次打开时焦点仍在宿主，可点「查看本机状态」。

### 原生菜单、托盘与 Desktop 状态栏

| 目标 | 当前实现与验收范围 |
| --- | --- |
| Codex、Claude 的 macOS 应用菜单 → 服务 | 在相应客户端设置 `injectNativeMenu: true` 可单独导出 `macServicesMenu`。ZIP 含一个限定到该客户端 bundle ID 的无输入快速操作。用户将其安装到 `~/Library/Services/` 后从应用的「服务」菜单打开切回官方预览。卸载时移走对应的 `.workflow`。Mac 上的实际显示、协议派发和移除待实测。[Apple Services 配置](https://developer.apple.com/library/archive/documentation/General/Reference/InfoPlistKeyReference/Articles/CocoaKeys.html) |
| Codex、Claude 的 Windows 应用菜单和 Claude 现有托盘 | 核对了本机 Codex 26.1120.6357.0、Claude 6.28899.6.0 的 MSIX 清单。未找到向现有菜单或托盘登记插件项的扩展点。Electron 的菜单与托盘归宿主主进程管理。发行配置可记录这些位置请求，界面显示待接入状态。[Electron Menu](https://www.electronjs.org/docs/latest/api/menu) · [Electron Tray](https://www.electronjs.org/docs/latest/api/tray) |
| 独立 Antigravity Desktop 的底部状态栏 | 2.36.0.0 对应公开插件入口列出面板等位置。此次核对未找到底部状态栏注册接口，保留为待接入。Antigravity IDE 的 `ideStatusBar` 包独立验收。[官方入口位置](https://antigravity.google/docs/mcp-apps#where-mcp-apps-appear) · [插件 schema](https://antigravity.google/schemas/v1/plugin.json) |

汉化编排可以复用安装根加锁、原始字节备份、事务提交和恢复。注册菜单还需要宿主提供能够定位或创建菜单项的接口。当前 macOS 服务由系统发现，安装位置在宿主程序包之外；入口包导出与汉化事务保持独立。切换连接始终由管理器核对发行版、入口与客户端，并在预览后消费一次性确认票据。

### 余额与密钥状态

在定制版的服务商入口选择 Codex Desktop 或 Claude Desktop。启用 `liveBalance` 或 `keyValidation` 后，页面首次打开、窗口重新获焦或用户手动刷新时，原生端查询当前线路。Codex 与 Claude 导出的静态插件和侧栏包提供「在管理器查看余额与密钥状态」链接。该链接绑定发行版、入口和客户端，只打开状态页。macOS「服务」菜单继续只提供切回官方的预览。Antigravity 当前提供静态网页入口。

| 原生端取得的证据 | 管理器的显示与后续行为 |
| --- | --- |
| 当前处于官方槽位 | 显示官方订阅，跳过服务商网络请求。 |
| 余额端点返回有效人民币金额 | 显示 L2 余额，金额低于发行配置的阈值时显示提醒。隐私模式隐藏金额及低额提示。 |
| 超时、限流、5xx、重定向、登录页、错误 JSON、未知货币或不可读的凭据库 | 回退到 L1 的查余额、充值等已配置网页入口。官网条件动作保持隐藏。瞬时失败按 60、120、240、300 秒退避，自动查询同时尊重发行配置的冷却期。 |
| 余额端点返回 404、405、501 | 本次管理器会话暂停该客户端的余额探测。有同源的独立验密钥端点时继续核验。 |
| 余额端点返回 401、403 | 有可用的独立探针时复核。独立核验成功则保留 L1 并暂停当前凭据的余额探测；仅有账务拒绝或复核结果不确定时保留 L1。 |
| 已确认受管线路的本地密钥缺失，或独立探针返回 401、403 | 显示配置的官网入口，停止自动网络重试。用户可手动重新检测。密钥或槽位变化后重新判定；打开官网时原生端再次核对当前身份。 |

凭据只用于当前管理器登记的提供商线路。工作台比较实际使用的配置与凭据槽，分别按 HTTPS 源（含端口）授权每个编译期探针。未启用探针时跳过读取。失去绑定、切换中、外部替换为未经登记的密钥或钥匙串不可读时保留 L1。网络请求在连接锁外执行；第二次 GET 前和发布结果前都重新读取身份，过期响应被丢弃。

余额端点接受 `{"balance":12.34,"currency":"CNY"}` 或相同字段位于 `data` 对象内的响应。验密钥端点使用非空的模型列表，如 `{"data":[{"id":"example-model"}]}`。两者都使用带 Bearer 头的只读 GET，限公网 HTTPS、禁止重定向、总超时 15 秒、响应体上限 1 MiB。探针返回有限状态和数值，界面、即时日志与审计导出均不接收上游响应体、认证头或密钥指纹。服务商首页的 URL 只留在原生策略中，离线包与公开配置均排除该动作。

### Windows 人工验收版

保留当前窗口。下次正常退出管理器后，可从仓库根目录运行 `CCA-App-Manager-M3A-Acceptance.exe`。窗口内显示 **Fixture Studio**。进入 **Fixture Portal**，选择目标客户端和安装包类型，点击「保存入口安装包」后在系统下载目录取包。复核菜单包时，分别选择 Codex Desktop 和 Claude Desktop 的「macOS『服务』菜单」。在 Windows 可检查 ZIP 和安装说明；在 Mac 安装后，从对应应用的「服务」菜单打开预览并取消，再移走工作流确认菜单消失。示例发行版使用公开测试域名。Claude 的 HTTPS 连接器需要另行部署。直接运行此 EXE 时，可在管理器内点击「切回官方订阅」，查看 Tab 3 预览后取消。在官方槽位且已有保存线路时，也可点击「切至已保存的 API 线路」，核对目标后取消。若要从宿主点击同一链接，请先确认系统的 `cca://` 协议处理程序指向匹配的发行版。点击「确认切换」会写入所选客户端的实际配置。

验收管理器状态页时，在 **Fixture Portal** 选择 Codex Desktop 或 Claude Desktop，观察当前状态，再点「刷新状态」。测试版使用示例域名；它可验证官方槽位、L1 网页回退、隐私开关与宿主入口导航。为自己的服务商配置 `allowedPortalHosts`、`liveBalance.endpointUrl` 和 `keyValidation.endpointUrl` 重新构建后，可在受管的同源 API 线路上验收真实余额和独立鉴权结果。自动化回归使用隔离凭据与本地受控响应覆盖这两种结果。

验收当前 Codex 侧栏时，使用包含 **0.1.6** 的正式导出包，覆盖解压到已注册的市场目录，执行 `codex plugin add <插件名>@<市场名> --json`，再重新打开 Fixture Portal。导出包 README 中的侧栏名称同时用作插件名和市场名。管理器 EXE 与已安装的侧栏包需要分别更新。若原面板仍显示旧版，先离开 Fixture Portal，在 Codex「插件」的已安装列表停用再启用该插件，然后从左侧重新打开。可通过「切回官方订阅」按钮下的版本号核对面板实际加载的资源。Claude 侧栏点击状态链接后应进入本机 Claude Desktop 状态页。真实服务商金额需使用与受管线路同源、由发行方配置的余额端点。

### 隐私模式持久化与侧栏重连

社区版和定制版从当前用户的管理器状态目录读取同一项隐私偏好。管理器启动或界面重载时先遮住金额与低余额提示，读到已保存的关闭选择后才允许显示。旧版没有保存这项选择，因此首次升级与全新安装均默认隐藏。用户显式开启或关闭都会保存，关闭须等原生写入成功才可显示金额。读取损坏或保存失败时，当前进程保持遮罩并提示重试。遇到「隐私设置尚未保存」时，应在退出前确认重试成功；下次启动只能恢复最后一次成功写入的选择。读取失败也可以选择「保存为开启」恢复设置。

Codex 侧栏 0.1.1 首次打开、重新获焦或断连恢复后，先向当前管理器确认隐私状态，再读取账户。收到金额后，面板要再发起一次隐私查询，并收到同一管理器会话允许显示的有效回复，才同时呈现金额和低余额提示。失焦、检测到断连或管理器会话更换时，面板清除旧状态。若断连未触发事件，已有金额在 3.5 秒隐私有效期届满后的下一次每秒检查中收起。延迟到达的旧会话回复不能恢复旧金额。隐私心跳全程无需请求服务商。

原生回归在隔离状态目录中重新加载偏好，检查默认值、两种已保存选择及读写错误。管理器界面回归逐次检查渲染，覆盖设置加载、保存、重载与失败恢复。导出侧栏的交互回归控制账户与隐私回复顺序，覆盖启动、断连重连、管理器会话更换及过期回复。金额和低额提示使用受控 L2 响应验证。

Windows x64 本轮验收用两个新进程分别恢复已保存的开启与关闭选择。两者在读取偏好前返回的签名账户响应都隐藏金额。正式 IPC 导出的 8 个宿主包中仅 Codex 侧栏 ZIP 更新，SHA-256 为 `b26f5d9a67e41377849b4fdc7a3aedfb0a45b096f49088f7a17d5c59575477a2`。隔离 Edge 的 21 项检查全部通过。隐私开启的首次加载、断连、重新配对和旧金额迟到期间，页面写入金额或低额提示的次数为零；明确关闭后能显示测试金额。

Rust 工作区 394 项、锁定版专项 72 项通过，另行执行的 3 项真实宿主安装回归与 1 项系统凭据库回归通过。前端 Node 8 项、React 84 项、Antigravity Edge DOM 7 组及两种发行版的全工作区严格 Clippy 均通过。根目录 `CCA-App-Manager-M3A-Acceptance.exe` 为 18,637,312 字节，SHA-256 为 `4710240d0c07752ce7deee692e0d057a068ec2c6d112137f7a85dab7d880bea0`。同版 NSIS 安装包 SHA-256 为 `2f162f414a99e4a995fb04ddff04b9ef6494ae21af55b126c1ff5cad2e96a8ad`，解包核对的管理器与根目录 EXE 逐字节一致。两份产物均为本地未签名构建。

**下次正常退出后的人工复验**

1. 本轮保留已开着隐私模式的旧版管理器窗口。等下次正常退出后，使用与新版匹配的安装版及其持久 `cca://` 关联，从实际导出包打开只读状态链接，核对冷启动的是安装目录中的管理器，且选中链接指定的客户端。首次升级应保持隐藏。
2. 在新版管理器中保存「开启」，保持已更新的 Codex 面板打开。依次观察管理器正常退出后的回退、重开后读取状态及手动刷新。有受管 L2 余额时，金额和低额提示在整个重连过程中都应保持隐藏。再显式关闭隐私，确认读取后金额可显示，并检查下次启动仍能恢复关闭选择。官方订阅可验证槽位与断连提示；金额与低额提示须在有余额的受管线路核对。
3. 安装版持久关联冷启动、Windows 真实 Codex 面板的 L2 金额与隐私遮罩、真实服务商账务与独立鉴权、Claude 远程侧栏点击及 macOS/Linux 系统激活仍待现场实测。

### Windows 真实宿主验收

**侧栏 0.1.1 实装复验（基线 `4cf38da`）。** 在当前 Windows 用户已注册的本地市场原位升级后，Codex CLI 列出 0.1.1 已启用。市场中的 13 个文件和已安装缓存中的 11 个文件均与正式 ZIP 逐字节一致。宿主在线时，Windows 保留了 0.1.0 的空缓存目录。Codex App Server 读取的 9,074 字节页面与新版一致。该插件通过同一次配对读到了「官方订阅」和「隐私已开启」。

从已安装页面取出「在管理器查看余额与密钥状态」按钮绑定的只读链接，经 Windows 派发给运行中的便携管理器。原窗口从「汉化与备份管理」切到 Fixture Portal，目标客户端显示 Codex Desktop，页面显示「当前使用官方订阅」，隐私仍开启。系统热转发通过后，将原窗口切回「汉化与备份管理」作为真实侧栏点击的起点。

用户在 0.1.1 真实侧栏看到了「当前使用官方订阅」，并确认已点击管理器入口。点击后复核同一便携窗口，仍选中「① 汉化与备份管理」，可见「创建便携副本」，隐私模式开启。**侧栏官方订阅显示已签收；从真实侧栏打开 Codex Desktop 状态页本次未通过。** 安装版持久关联冷启动、真实服务商 L2 与跨平台宿主继续待验。

**0.1.2 的 Windows 状态页入口。** 0.1.1 将 `cca://portal` 交给 `ui/open-link`。实装 Codex Desktop `26.1120.6357.0` 的 MCP App 外链处理器在派发前检查协议，只接受 `https`、`codex` 和 `codex-dev`。输入 `cca:` 会在交给 Windows 前返回。该结论来自此版本的处理逻辑、已安装插件页面和同一链接的 Windows 热转发对照；当次点击的 RPC 回包未被捕获。[MCP Apps 外链请求](https://apps.extensions.modelcontextprotocol.io/api/classes/app.App.html#openlink)

0.1.2 的状态页按钮调用本地插件声明的 `open_codex_status_page`。工具只对插件界面可见，参数为空。它先确认导出的发行版、入口及动作匹配，再通过已有配对向正在运行的管理器验证一次签名心跳，最后用 Windows 已登记的协议打开固定的 Codex 只读状态页。首次加载、账户刷新和隐私心跳均不会触发导航。工具失败时保留提示，超时后由用户查看管理器窗口。验收从原管理器首页开始，点击真实侧栏后须在同一窗口看到 Fixture Portal、已选中的 Codex Desktop 及相应账户状态。工具回执仅代表已请求 Windows 派发。[本地桌面插件](https://developers.openai.com/plugins/deploy/desktop-only) · [插件工具可见性](https://developers.openai.com/plugins/reference)

**0.1.3 修复面板刚获得焦点时丢失点击。** 用 Windows Edge 加载 0.1.2 正式导出的页面时，在 12 次初次聚焦或再次聚焦的点击中，有 5 次按下时命中状态页按钮、松开时命中容器，页面没有发出工具请求。焦点变化会先隐藏账户控件，稍后收到隐私心跳才显示刷新按钮。0.1.3 将状态页入口放在动态账户内容之前，窄面板上的文字换行和控件显隐不会再把入口移出鼠标落点。0.1.3 侧栏的「切回官方订阅」仍依赖宿主支持自定义协议；当前 Windows Codex 可在管理器「接口配置」页执行预览和确认。

2026-11-29，原位安装的 0.1.3 侧栏 ZIP SHA-256 为 `ac90e19b4dc1e9a18760db5b6039c687a35b895bbaeb2f043763f82e1d79a750`。使用当前用户配置启动的 Codex App Server 已发现新版工具，返回的页面与安装缓存逐字节一致。实装插件读到了原管理器的官方订阅和已开启的隐私模式。Windows Edge 正式回归用真实指针分别覆盖首次聚焦、窄面板重聚焦后的长余额文案、失效密钥和条件入口。每次按下、松开和点击均命中同一个按钮，只发出一个工具请求。用户随后在已安装的 0.1.3 真实侧栏点击「在管理器查看余额与密钥状态」。点击前原窗口停在「汉化与备份管理」，点击后只读核对同一窗口，已进入 Fixture Portal，目标客户端为 Codex Desktop，服务商状态显示「当前使用官方订阅」，隐私模式仍开启。**Windows 真实 Codex 侧栏打开已运行管理器的 Codex Desktop 状态页已签收。**

本轮 Rust 工作区通过 395 项，锁定版专项通过 73 项。另行执行的 3 项真实 CLI 测试、Windows Edge 指针专项、前端 92 项及社区版与锁定版严格 Clippy 均通过。已生成可导出 0.1.3 的锁定版管理器；现场继续使用原窗口。安装版持久协议关联的冷启动留待正常退出后实测，真实服务商 L2 与跨平台宿主继续待验。

2026-11-29，在 Windows x64 上复验侧栏基线 `245844b`。从运行中的根目录 EXE 点击「保存入口安装包」，取得 Codex 和 Claude 下载包。两份 ZIP 的 SHA-256 分别为 `273f3e0f58479ed0ca03f3acfb0e079057101bd53b912d403fcf77f541abb345` 和 `1cee42e08e05a3767ed2bcba93e4baf8589f2a7ee67ab8f96d93da5f556d557c`。

实机首次通过 Windows Shell 打开 Claude 的 `account_status` 链接时，旧版管理器显示「外部连接请求无效或未获此发行版授权」。用独立测试协议捕获启动参数后，确认 Shell 将 `cca://portal?…` 序列化为 `cca://portal/?…`。接收端现接受这个等价的根路径，同时保留查询串的发行版、入口、客户端与动作绑定。正式回归包括 Win32 生成的 URI 在冷启动、单实例转发中的目标客户端，以及未确认写入、额外路径、重复参数和错误发行版的拒绝。

| 验收项 | 实际观察 | 现场补充与待验项 |
| --- | --- | --- |
| Codex 桌面侧栏 | Windows 桌面版 `26.1120.6357.0` 随附的官方 CLI 将 Fixture Portal 0.1.0 装入当前用户配置。缓存的 11 个文件与导出物逐字节相同。官方 App Server 发现全局入口，读取的 8,042 字节页面与导出包相同。用户的真实桌面截图显示 Fixture Portal、「当前使用官方订阅。」、「刷新账户状态」和管理器入口，与原生槽位及插件读取值一致。 | 真实侧栏中的金额、低额提示和隐私遮罩。 |
| Codex 状态与断连 | 在真实 Codex 面板保持打开时正常退出管理器，插件读到断连，用户确认同一面板显示「可在管理器查看账户状态。」。重开最终 EXE 后，实际插件又经 Windows 管道读到官方状态。 | 另在隔离 Edge 宿主结束测试插件的 stdio 进程，同一面板回退 L1，保留公开入口及本机管理器入口，隐藏条件官网。重连后画面自动恢复，外部资源请求为零。 |
| 余额和隐私 | 已导出包的 Edge 回归用配对测试响应验证了金额、低额提示、开启隐私后的遮罩、失焦和失联后的清除。示例版锁定公开测试域名，官方订阅状态本身没有金额。 | 真实服务商的同源 L2 余额和独立密钥认证仍需联调。 |
| Claude 本机状态页 | 从实际 ZIP 提取只读状态链接，临时登记空闲的当前用户 `cca://` 后经 Windows Shell 冷启动最终 EXE，窗口选中了 Claude Desktop。随后在同一窗口切到 Codex，再次经 Shell 派发该链接，窗口回到 Claude Desktop 并显示「实时余额暂不可用」。两次均已撤回测试登记。 | 发行方尚未部署公开 HTTPS 连接器，Claude 侧栏内的点击留待部署后验收。 |

**人工复验。** 在 Codex 中打开 Fixture Portal 后，若界面提示聚焦，请点面板内的按钮。官方订阅时，隐私开关前后均可显示「当前使用官方订阅」。有 L2 金额时，打开隐私模式后应显示「已隐藏余额」，低额提示也应消失。

Claude 本机状态页可直接从管理器的 Fixture Portal 选择「Claude Desktop」打开。要从 Claude 侧栏进入，发行方须先按导出包中的部署说明提供公开 HTTPS `/mcp` 地址，再由用户在支持全局入口的 Claude 账号中添加连接器。Windows 用户可安装同版 NSIS 包，将 `cca://` 持久关联到管理器。直接运行便携 EXE 不会建立该关联。[Claude 侧栏接入条件](https://claude.com/docs/connectors/building/mcp-apps/entry-points)

**持久协议关联。** 在没有旧安装或 `cca://` 处理程序的 Windows 账户上，使用 `3893e36` 对应的 NSIS 安装包完成当前用户安装。核对了安装目录中的程序与根目录 EXE 的 SHA-256，以及 Windows 实际采用的带引号的程序路径和单个 URL 参数。分别从导出的 Claude、Codex ZIP 取出只读状态链接，经系统登记的安装版转发到同一便携版窗口，先显示 Claude Desktop「实时余额暂不可用」，随后显示 Codex Desktop「当前使用官方订阅」。开着隐私模式完成两次转发，真实插件读到的签名隐私响应仅含 `hidden: true`。锁定配置的 20 项连接 IPC 回归及 Windows 冷启动、单实例转发专项再次通过。

`3893e36` 的隐私开关仅对当次运行生效，重启后默认关闭。该版本的持久关联现场验收保留了已经开启隐私模式的窗口。临时关联验证了同一二进制冷启动后的目标页面；安装目录中的程序经持久关联冷启动仍待现场复验。新版的启动行为与复验步骤见[隐私模式持久化与侧栏重连](#隐私模式持久化与侧栏重连)。

该历史基线 `3893e36` 的 Windows x64 根目录人工验收 EXE 为 18,635,776 字节，SHA-256 为 `171bc3cad6724744635577486e8f7dd63dafe41ac59b9da265b7cc9b8f8b413b`，本地构建未签名。已核对当时根目录和 Release 文件的完整哈希，前端资源、账户策略与宿主模板也已和当时签收的侧栏版本逐项比对。从该版窗口重新导出的 Codex ZIP（13,579 字节）及 Claude ZIP（6,585 字节）均与上述实测下载包逐字节相同。macOS 和 Linux 系统激活与宿主显示继续待实测。

`3893e36` 的全量回归在 Windows x64 通过。Rust 工作区 391 项，锁定配置另 69 项，实际宿主安装与 Windows 凭据库另 4 项。两种配置均通过全目标严格 Clippy，`cargo fmt --all -- --check` 通过。前端生产构建、Node 8 项、React 80 项、Edge DOM 7 组和侧栏交互 15 项均通过。历史差分回放覆盖 Claude/Codex 102 个原例和 114 个扩展例、M2.1 门控 34+7 项，以及 Antigravity 内存与磁盘各 326 项，与签收基线一致。

#### 0.1.5 侧栏切回官方订阅

请先核对按钮下方显示「在管理器中预览，确认后切换 · Codex 侧栏 0.1.5」。0.1.4 在 210 像素宽的面板里出现过指针按下后滚动条挤窄按钮、松开时丢失点击的问题。0.1.5 为滚动条预留空间，两个本机导航按钮均已通过窄面板右缘的真实指针回归。

在 Codex 侧栏点击「切回官方订阅」时，插件调用 `open_codex_official_preview`。该工具仅对插件界面可见，参数为空，目标由发行版和已启用的操作固定。工具验证本机管理器的配对心跳，再由系统派发预览请求。关闭余额展示的发行版也可单独启用此入口。社区版默认不导出该插件。

新版管理器在「接口配置」页为通过发行版校验的 Codex 官方入口自动展示变更明细。普通导入仍按原流程发起预览。只有在管理器点「确认切换」才会提交，取消或被新请求取代的预览不能继续提交。若打开的是升级前已在运行的管理器，面板点击会将同一窗口切到「外部连接请求」，在该窗口点「预览变更」即可查看明细。

Windows 已原位安装 0.1.5。Codex 市场和缓存与正式导出包逐文件一致，ZIP 的 SHA-256 为 `21ad464dbdee8ca4f476aa212d87ed1eebf6433e6c9bfb9f8f15619dc4b17508`。新启动的官方 App Server 已读回带版本提示的页面。该次预览签收使用的根目录人工验收 EXE 的 SHA-256 为 `e179e3a6608357ed8093ec6a3cc01777e05fc7495c825a5a9ed1cd594f2f5c30`。替换后保留的原窗口停在 Codex Desktop 官方订阅状态页，隐私模式开启。

2026-11-29，用户点击真实 Codex 侧栏的「切回官方订阅」后，同一窗口进入「接口配置」，显示「外部连接请求」和「Codex Desktop / CLI · 官方订阅」。在这个升级前已运行的窗口点「预览变更」后，页面显示「官方订阅 → 官方订阅」「配置文件无需改动」，并提供「确认切换」和「取消预览」。现场停在预览，隐私模式仍开启。**Windows 真实 Codex 侧栏唤起原管理器的官方订阅预览已签收。**

Rust 工作区 397 项、锁定版专项 75 项、前端 94 项及两种发行版的严格 Clippy 均通过，另行执行的 3 项真实 CLI 测试和 Edge 指针回归通过。隔离 Tauri IPC 验证打开和取消预览时第三方配置及凭据文件逐字节一致；提交需要有效的当前预览凭据。生产前端在隔离 Edge 中自动显示变更明细，取消后仍为第三方槽位，点击「确认切换」后才发出一次确认请求。

#### 恢复期间的预览失效

管理器正在恢复上次切换时，「可以切回官方」可能在面板显示期间发生变化。刷新状态或重新聚焦发现这项资格撤回后，管理器关闭已发起的外部预览，释放旧票据，并提示重新打开链接。迟到的预览结果也会释放，只能用新请求的票据确认。管理器内手动打开的预览同样失效，资格恢复后可重新预览。初次打开时尚无资格、还未发起预览的请求可等待首次获准。

Windows 已通过 4 项新增前端回归，覆盖已展示预览、迟到回执、管理器手动入口和初次资格判定。生产前端在隔离 Edge 中复验时，旧请求关闭，新请求在显式确认前提交次数为零。锁定版原生 IPC 另验证迟到的旧票据清理不会撤销新票据。Rust 工作区 397 项、锁定版专项 75 项和前端 98 项通过，社区版及锁定版严格 Clippy 通过。该次恢复修复的人工验收 EXE 的 SHA-256 为 `aedcc2206ba52fc8eb65de0a74db9f9f08a69e56be8cbc10b91ccb06d10415f9`。安装的侧栏插件沿用 0.1.5。

### 预览切到已保存的 API 线路

定制发行版可在 `clientPortal.actions` 的 `manager_deep_link` 中显式增加 `switch_saved_provider`，`route` 为 `switch-mode`。管理器和 Codex、Claude 的入口使用当前发行版、入口和客户端绑定的链接。链接不携带接口地址、密钥或确认票据。用户打开入口后，Tab 3 读取当前槽位，只在官方槽位、有已保存线路且没有待恢复事务时请求预览。原生端复核线路授权，确认时重新核对文件、凭据与历史。显式确认后才切换。缺少线路时可在接口配置中添加；取消或预览失效后，需要重新取得票据。

Codex 侧栏 0.1.6 通过已配对的本机管理器请求预览。静态目录和侧栏列出发行版启用的操作，实际能否切换由管理器判定。蓝图中按实时槽位只展示当前可用方向的宿主界面仍待验收。启用新动作的 Claude 静态扩展为 0.1.2，原 0.1.1 包继续单独验证。Antigravity 入口与 macOS「服务」菜单保留原范围。

从 Windows 锁定发行版的 Tauri 命令实际导出八份包。相较于基线 `181e8dc`，变化的是 Codex 和 Claude 的两份静态包及两份侧栏包。两份 macOS「服务」菜单包和两个 Antigravity 包逐字节一致。在 Windows Edge 加载导出的 Codex 面板时，180 和 210 像素宽度下点击新入口均只发出一次无参数工具调用。生产管理器前端用隔离 IPC 复验了旧票据失效和迟到回执，确认前提交为零，用户确认后新票据提交一次。

Windows 本地的已保存线路切换通过隔离验收。原生 IPC 覆盖了实际导出链接、取消、票据过期、锁定版拒绝未授权线路，以及目标主机无法安全展示时拒绝签发票据。全量 Rust 工作区 399 项、锁定版 80 项、前端 105 项和真实 Edge DOM 7 组通过，社区及锁定版全目标严格 Clippy 通过。根目录 Windows 人工验收 EXE 为 18,699,776 字节，SHA-256 为 `ae5893ecbf87f0438206949fe0f489692195703622a996ae7d4747f4e0982793`。真实 Codex 宿主中 0.1.6 反向按钮的原位点击留待实测。

### Windows 本地扩展验收

**Claude 本地扩展 0.1.1。** 旧包在 MCP 2026-07-28 的服务发现和提示词列表响应中遗漏了缓存字段。新版为这两份公开、固定的目录返回 `ttlMs: 60000` 和 `cacheScope: "public"`。读取提示词正文、错误响应和旧协议响应均保留各自的格式。用户仍通过 `cca-portal` 读取发行版的公开链接。[MCP 缓存规范](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/caching)

Windows 锁定版经 Tauri 实际导出的八份包中，只有 Claude 本地扩展发生变化。该包为 2,409 字节，SHA-256 为 `183cae2ceb821396a565c0327413b8ad0a920e7d83a9b7384c821283a8431969`。官方 MCPB CLI 2.1.2 成功解包并校验清单。官方 MCP SDK 1.32.2 在含中文和空格的隔离目录调用系统 Node，读取到的提示词与清单逐字一致。另用实际扩展进程验证新版和四个旧协议、同一进程内新旧请求交错、重复握手以及未知工具和额外参数的拒绝。**Windows 本地扩展包与协议兼容已签收。** Claude Desktop 界面内的进度见[现场验收](#windows-claude-desktop-现场验收)，远程侧栏另需部署 HTTPS 连接器。[官方 MCPB 工具](https://github.com/modelcontextprotocol/mcpb/blob/main/CLI.md)

**Windows 编辑器状态栏。** 从锁定发行版导出的 VSIX 在 Microsoft VS Code 1.148.0 的隔离配置中启动后，右下角显示「Fixture Portal」。实际点击后，菜单只列出清单中的公开项「Account / accounts.example.org」。按 Esc 返回编辑器，未访问该地址。在同一窗口关闭扩展的状态栏设置，入口立即消失，重新启用后立即恢复。卸载并重开隔离配置后，扩展列表为空，状态栏入口已移除。安装与卸载前后 3,303 个宿主文件逐字节一致。**Windows VS Code 兼容宿主的状态栏交互已签收。** 本机登记的是独立 Antigravity Desktop 2.36.0，Antigravity IDE 原宿主的显示与交互仍待实测。独立 Desktop 底部状态栏仍待可用的宿主接口。

本轮 Windows x64 回归通过 Rust 工作区 397 项、锁定版专项 75 项、前端 98 项及真实 Edge DOM 7 组。社区版和锁定版均通过全工作区、全目标严格 Clippy。实际 Windows 凭据库、Codex CLI、编辑器安装卸载和 Edge 指针回归均通过。历史差分回放的 JS 操作键与菜单、41 个 Codex 门控用例、326 个 Antigravity 用例的内存和磁盘结果均与签收基线一致。根目录人工验收 EXE 为 18,663,936 字节，SHA-256 为 `2ac12702fa63c070d5a1ee1bc3ddbe18426d84dfbfd8c5b4a949396a87fb7ab6`。已核对内嵌前端和扩展模板，保留运行中的管理器。安装版持久关联的首次冷启动、真实服务商 L2 和跨平台宿主仍待实测。

#### Windows Claude Desktop 现场验收

Windows MSIX 版 Claude Desktop 6.28899.6.0 使用管理器实际导出的 `Fixture Portal` 0.1.1。基线 `181e8dc` 重新导出的八份包与上次验收逐字节一致。该机没有为 `.mcpb` 注册文件关联，手动选包从 Claude 的「设置 → 桌面应用 → 扩展管理 → 高级设置 → 安装扩展」进入。[Claude 本地扩展安装说明](https://support.claude.com/en/articles/10949351-getting-started-with-local-mcp-servers-on-claude-desktop)

2026-11-30 已启动实际 Claude Desktop，窗口显示「Claude for Windows／开始使用」，实际点击本机菜单「文件 → 设置」后仍停在欢迎页，未出现单独的设置窗口。该次停在登录前。

2026-12-02 使用已登录的 Windows Claude Desktop 18.19841.1 实测。扩展列表最初为空。在高级设置选择原始 0.1.1 导出包后，安装预览正确识别 Fixture Portal、版本 0.1.1、提示词 `cca-portal` 和三项入口，显示 `All requirements met`。用户确认安装后，宿主显示 `Enabled`，本地 MCP 服务显示 `Running`。从宿主列出的安装目录核对了 `manifest.json` 和 `server/index.cjs`，两份文件的 SHA-256 分别与正式导出包内的文件一致。

在空白新聊天中选择「+ → Plugins → Add from Fixture Portal → Cca-portal」，宿主把 `cca-portal_text` 加入草稿。其正文在归一化界面空白后与包清单一致，三个原始地址逐一匹配，分别为账户网页、切回官方订阅和 Claude 本机状态页。扩展专属日志中 `prompts/get` 从 0 次增至 1 次。检查后已移除草稿附件，未发送聊天消息。**0.1.1 在 Windows 真实宿主的安装、调用和卸载均已通过。** 用户确认后，在 Claude 自带的卸载框中移除 Fixture Portal。扩展设置显示 `No extensions installed`，本地 MCP 服务显示 `No servers added`。重新展开空白聊天的「+ → Plugins」，可见 `Manage plugins`，原先的 `Add from Fixture Portal` 和 `Cca-portal` 已消失。扩展父目录仍存在，先前核对过文件摘要的安装目录已移除。

同一份 0.1.1 导出包另在 Windows 隔离子进程中通过 stdio 验证。禁用外部网络、管理器管道及包外配置读取后，新旧两版 MCP 协议均能列出 `cca-portal`，正文和清单逐字相符。三个链接中，公开账户网页可直接交给浏览器，另两个只是本机状态页和切回官方订阅的动作地址。扩展未提供余额或密钥读取工具。这次进程级验证与上述 Claude 界面验收分别计证。[Windows 验收记录](../acceptance/claude-windows-extension-0.1.1.json)

本轮重新运行了 Rust 工作区 397 项、锁定发行版 75 项、前端 98 项、真实 Edge DOM 7 组及社区版和锁定版全目标严格 Clippy，均通过。Windows 根目录人工验收 EXE 由 `181e8dc` 的锁定配置重新构建并原子替换，SHA-256 为 `c6ad4eecd75c8335c4712c3c475e91c99da83dfc7d38c3b38bae20a01e261acd`。

### 本地验收记录

2026-11-29，Windows 上从锁定版的真实 Tauri 导出命令取得全部八份入口包。与 `3e4a740` 逐份比较，只有 Codex 和 Claude 两份侧栏 ZIP 发生变化，另外六份字节一致。Codex ZIP 的 SHA-256 为 `273f3e0f58479ed0ca03f3acfb0e079057101bd53b912d403fcf77f541abb345`，Claude ZIP 为 `1cee42e08e05a3767ed2bcba93e4baf8589f2a7ee67ab8f96d93da5f556d557c`。通过 9 项协议与权限检查和 15 项独立 Edge 面板交互检查。Edge 使用导出页面、本地 stdio、隔离的账户状态及远程连接器回环夹具，外部资源请求为 0。真实 Windows 命名管道另以生产 Node 读取器和 Rust 服务互通，确认查询途中开启隐私也会遮蔽结果。宿主 GUI 的现场位置和真实服务商联调继续待实测。

本次最终回归在 Windows x64 运行。Rust 工作区 390 项通过，锁定版另通过 68 项，两个配置的工作区全目标严格 Clippy 均通过。9 个默认忽略入口中，5 个由父测试拉起，其余 4 项通过了隔离的 Codex CLI、VS Code 安装卸载和 Windows 凭据库实测。前端生产构建、8 项 Node、80 项 React 和 7 组真实 Edge DOM 回归通过。JS 操作键和菜单、Codex 门控及 Antigravity 内存和磁盘入口的历史差分回放与基线一致。

侧栏基线 `245844b` 的历史根目录人工验收 EXE 为 Windows x64 未签名构建，18,635,264 字节，SHA-256 为 `1843917719da25abb025600ae7bb7aac96572ea4272a6e6a05c50dcbebd97088`。根目录与 Release 构建的哈希一致，已校验内嵌前端、锁定发行配置和导出包模板。社区版实编映像另行确认原生探针策略为空，且排除了定制宿主模板。隔离 Windows 用户目录和下载目录通过预检。准备启动最终 EXE 时，同一会话的单实例互斥体已由另一个验收版进程持有。测试在创建进程前退出，保留了已有窗口。根 EXE 原生 WebView2、真实管道与宿主面板的整条链路仍待现场验收。

`3e4a740` 余额与密钥状态基线的历史 Windows x64 人工验收 EXE 为 18,468,864 字节，SHA-256 为 `71136fdb2fbf37afd1a5dc5e3f25a78681d03eee3c318b2923b165086ab666ae`。根目录文件与锁定发行配置的 Release 构建逐字节一致，本地构建未签名。示例配置使用公开测试域名，实际服务商的账务和认证响应仍需在对应发行版联调。

2026-11-29，Windows x64 工作区回归通过 381 项，锁定版另通过 59 项。9 个默认忽略入口中，5 个由父测试启动，其余 4 项分别通过真实 Codex CLI、VS Code 和 Windows 凭据库验收。社区与锁定发行版均通过 `cargo clippy --workspace --all-targets --locked -- -D warnings`。前端生产构建、8 项 Node、77 项 React 和 7 组真实 Edge DOM 回归通过。历史回放中，JS 菜单与操作键、41 个 Codex 门控用例，以及 326 个 Antigravity 用例的内存与磁盘结果均与基线一致。

TLS 回环回归覆盖了余额解析、鉴权、超时、重定向和响应体上限。5 项 Tauri 账户状态命令回归使用隔离凭据与受控探针结果，验证 L2 回退 L1、仅独立核验拒绝或确认本地密钥缺失才显示官网、换线路后丢弃旧结果，以及界面返回值与审计记录的脱敏。另从实际导出的两种侧栏包提取状态链接，验证只读导航和伪造确认拒绝。社区版实编 EXE 的原生策略为空，公开配置、宿主模板和示例品牌均已核对。

运行 `3e4a740` 版本的 EXE 时，同一 Windows 会话已打开旧版管理器。单实例机制将请求转交给已有窗口，新版原生窗口的现场显示留待关闭旧版后复核。从根 EXE 提取的 HTML、JS、CSS 已在独立 Edge 中通过 7 项显示检查，使用模拟 IPC 响应覆盖两端官方状态、L1、低余额、隐私隐藏、确认密钥无效及恢复后的官网显隐，外部资源请求为 0。包导出与只读状态链接另经真实 Tauri 命令验证。

`c4d19a0` 的 macOS「服务」与配置还原切片用实际 Tauri 命令在临时安装目录中分别运行 Codex、Claude 和 Antigravity 的汉化与还原。同一输入分别使用社区与锁定发行配置，对比汉化后所有安装文件的 SHA-256，并在还原后与原始目录逐文件比较。测试在第三方槽位已启用时执行，同时检查 Codex 配置、认证文件与测试凭据库。Codex 只编辑 `desktop.localeOverride` 的原文字节，覆盖 CRLF、混合换行、原始引号、末尾无换行和旧版字段撤销记录。

该基线于 2026-11-29 在 Windows x64 运行 Rust 工作区回归，365 项通过，0 项失败。9 个默认忽略入口中，5 个由父测试启动，其余 4 项在本机隔离环境另行通过（Codex CLI 两项、VS Code VSIX 安装卸载、Windows 凭据库）。锁定版额外验证 51 项，包含菜单包导出后通过真实 IPC 预览、拒绝伪造确认和重复确认。社区版与锁定版均通过工作区全目标严格 Clippy。前端生产构建、8 项 Node、67 项 React 和 7 组真实 Edge DOM 回归通过。历史差分回放中，JS 操作键与菜单、Codex 门控以及 Antigravity 的内存和磁盘入口选择均与签收基线一致。

`c4d19a0` 基线的历史人工验收 EXE 为 Windows x64 本地未签名构建，18,338,816 字节，SHA-256 为 `71312581d6a9eca3a7702197be68f500310b9673d27f309bff763345fb6b2099`。真实 WebView2 从该 EXE 加载的前端资源与生产构建逐字节相同。在隔离下载目录实际导出八份包，校验两份服务工作流的宿主作用域、固定预览链接及其余六份包的格式与内部条目。另行编译的社区 EXE 校验了内嵌的 `clientPortal: null`、宿主包模板和示例品牌的排除。真实 macOS 服务菜单的安装、点击、协议派发与移除保留待实测。

2026-11-29，侧栏与 IDE 状态栏基线 `674146a` 在 Windows x64 的 Rust 工作区回归通过 355 项，失败 0 项。9 个默认忽略入口中，5 个由父测试拉起，另外 4 个分别通过了真实 Codex CLI 的两次安装卸载、编辑器 VSIX 安装卸载和系统凭据库验收。社区版、锁定版各通过 27 项构建策略和 IPC 验证，以及工作区全目标严格 Clippy。前端生产构建、8 项 Node、65 项 React 和 7 组真实 Edge DOM 回归通过。真实 WebView2 从根目录的锁定版 EXE 加载内嵌前端，显示三个包类型。社区版实编 EXE 排除了宿主模板和示例品牌。该基线的历史 EXE 为本地无 Authenticode 签名构建，大小为 18,303,488 字节，SHA-256 为 `dc386621fd91392870a781718676e447cb58e9a193b06efbdab2b3b977674cc3`。

- Codex 26.1120.6357.0 在隔离配置完成安装、从实际插件缓存启动 MCP、卸载和移除市场。宿主主程序、`app.asar`、内置 CLI 和解压后的插件源文件逐字节一致。宿主管理的档案缓存及运行痕迹不在此哈希范围。
- Claude 的实际导出包通过本地 HTTP 回环完成新旧协议的目录发现、工具调用、资源读取和版本协商。通过真实 Tauri 指令核对从两份侧栏包取出的官方切换链接，Codex 的配置和 OAuth 在显式确认后恢复。Claude 的链接进入 Desktop 槽位，伪造票据被拒绝。
- 状态栏 VSIX 在 Microsoft VS Code 1.148.0 实际安装、枚举和卸载。安装目录 3,303 个文件共 1,196,210,830 字节，前后逐文件 SHA-256 全部一致。真实 Antigravity IDE 的可见状态栏、Codex 全局侧栏的桌面展示和 Claude 远程连接器的现场固定仍待实测。

2026-11-29 在 Windows x64 签收构建期品牌与可选静态入口切片。社区版实编二进制不含宿主扩展模板及定制配置，伪造入口配置或导出路径也不会生成文件。锁定版实编二进制包含预期模板。两个发行版分别通过 13 项构建策略、11 项真实连接 IPC 和 2 项 IPC 契约测试。真实 IPC 从已启用的 Codex 第三方槽位开始，核对点击、预览和取消期间的文件字节，再显式确认并验证官方配置与 OAuth 恢复。Claude 的入口另外核对了 Desktop 槽位映射。

Rust 工作区 347 项通过，0 项失败。默认忽略的 7 个入口中，5 个由父测试启动，Windows 系统凭据库和真实 Codex CLI 分别另行通过。社区与锁定发行版均通过工作区全目标严格 Clippy。前端生产构建、8 项 Node、64 项 React 和 7 组真实 Edge DOM 回归通过。两份实编公开配置在生产前端通过真实 Edge 检查，浏览器用隔离 IPC 验证用户交互，文件写入由原生测试覆盖。历史差分重放与深链基线一致。

Codex CLI 已在隔离配置中完成本地市场注册、插件安装、卸载及市场移除。Claude 包已通过实际 Node stdio 提示词交互，Antigravity 包已验证清单与技能入口。Claude 和 Antigravity 桌面 GUI 的安装、点击和卸载待实测。Windows 与 macOS CI 已加入定制发行版回归，使用[公开测试配置](../../src-tauri/tests/fixtures/portal-locked.json)。

以下为完整里程碑的目标设计。宿主内状态展示、哨兵、主进程钩子和入口精确位置须分别取得对应宿主及版本的验收证据。管理器状态页的验收范围见上文。

## 一、核心设计原则与三维正交解耦

1. **汉化界面 × 登录模式 × 快捷入口三者正交**：
   - 切回官方订阅登录（ChatGPT Plus/Pro、Claude Pro/Max 或 Google Antigravity 官方账号）时，**完整保留已应用的中文汉化界面**，无需卸载汉化。
   - 即使定制发行版启用 `allowCustomEndpoints: false`（仅限制写入第三方中转地址必须在白名单内），引擎层面**强制锁定 `alwaysAllowOfficialSubscription: true`（不可关闭）**，永远放行切回官方订阅登录。
2. **公开社区版 100% 零植入**：
   - 默认构建（`flavorId: "community"`）中 `clientPortal` 恒为 `null`，三大客户端汉化不注入任何额外菜单、按钮或运行时脚本。
3. **三端共享发行版动作与确认契约**：
   - Rust 按发行版和客户端生成动作。宿主扩展、系统服务和管理器入口复用同一条官方预览路由。未来支持的宿主内渲染位置可复用独立的 `portal-runtime` 和声明式 `PlacementProfile`；原生菜单、托盘的注册能力按目标宿主和版本逐项验证。
4. **透明可控与 100% 字节级无损还原**：
   - 需要写入宿主文件的入口单独显示预览，列出发行策略、目标版本与操作类型，用户确认后提交。Codex 原侧栏使用独立的安装和移除命令。
   - 写入宿主安装目录的改动纳入 `tx-engine` WAL 事务与版本化 `BackupSet`。审计记录操作及文件摘要，移除时使用匹配的版本备份做字节级还原。

### 一次配置后的日常使用与验收

CCA 负责首次配置和用户主动发起的维护。正常使用时，已启用的查询和界面交互在客户端已有进程内完成。以同版本原版为基线验证进程树，日常路径要求无新增 CCA、MCP stdio、脚本、协议派发进程、服务或额外窗口。

| 范围 | 验收条件 |
| --- | --- |
| Codex 原侧栏 | 以同版本、同隔离配置和同启动参数比较原版及候选。通过真实侧栏验证余额、独立验 Key、暂时断连、重连、无效密钥。采集进程基线和交互期间快照，记录观测粒度。API Key、原始响应和配置留在主进程。 |
| 隐私开启 | 启动前写入隐私开启值。首次加载、请求待完成、断连、重连及延迟响应不得向展示层发放金额。重复观察侧栏 DOM，包括金额节点插入后立即移除的情况。 |
| 配置与还原 | 验证测试实例只读取已配置的同源受管线路。未知构建拒绝暂存。正式接入沿用原版来源校验、写入前预览和既有备份事务，移除入口后复核原始文件摘要。 |
| Claude、Antigravity | 既有插件和兼容宿主验证保留。纯客户端账户查询、准确宿主位置及进程树分别待验。 |
| 线路切换 | 保留现有管理器内预览确认。客户端内切换待验证宿主提交能力，仍须满足用户确认、官方登录保全、历史保全和文件事务恢复。 |

历史热转发、Tab 3 预览和系统协议冷启动继续按各自版本记录。Codex 查询与 M3B 核验引擎分别验收，Claude、Antigravity 和客户端内切换的待验项独立跟踪。

---

## 二、三大客户端植入位置方案

| 客户端 | 蓝图目标位置 | 当前接入与剩余条件 |
| --- | --- | --- |
| **Antigravity Desktop** | 底部状态栏右侧，以及折叠态入口 | 独立 Desktop 需要可验证的宿主状态栏接口。Antigravity IDE 已使用扩展 API 创建右侧状态栏项，按 IDE 单独验收。 |
| **Codex Desktop** | 左侧边栏账号区上方、折叠态顶栏入口和原生应用菜单 | 全局侧栏走本地插件。macOS「服务」菜单由系统登记。精确账号区、折叠态与 Windows 应用菜单需要对应的宿主接口和版本验证。 |
| **Claude Desktop（3P API）** | 左侧边栏账号区、折叠态入口、顶部原生菜单及现有系统托盘 | 侧栏走远程连接器，macOS 可导出「服务」菜单。Windows 应用菜单与现有托盘需要宿主注册接口和版本验证。 |

### 统一 Popover 面板结构（独立 Shadow DOM，宽约 260px）

1. **状态头**：当前接入模式徽标（`● 当前：API 线路`、`● 当前：API 线路（密钥未生效）` 或 `● 当前：官方订阅`）+ 余额摘要行（L2 激活时展示余额与刷新按钮；处于 `InvalidKey` 态时仅展示中性/琥珀提示与手动「重新检测」按钮，不暴露明文密钥或底层报错堆栈）。
2. **主动作区**：
   - **常规态（`LiveBalanceL2` / `DirectPortalL1` / `OfficialModeActive`）**：展示双主按钮 `查余额 / 套餐` 与 `去充值 / 买套餐`（统一经主进程白名单 `shell.openExternal` 在系统默认浏览器中打开）；`visibleWhen: "key_invalid"` 类入口保持隐藏。
   - **密钥无效态（`InvalidKey`）**：在主动作区置顶显示条件动作 `访问官网首页`（`id: "homepage"`，`visibleWhen: "key_invalid"`），方便未注册、未配置或密钥失效的客户一键前往服务商首页获取指引与新密钥；同时保留 `去充值 / 买套餐`、`API 密钥与分组` 与「重新检测」入口。
3. **模式切换与工具区**：
   - 显眼切换按钮：`⇄ 切回官方订阅登录`（API 模式下）/ `⇄ 切至服务商 API 线路`（官方模式下）；
   - 辅助入口：`使用记录对账` · `API 密钥与分组` · `打开管理工具`。
4. **原生菜单与托盘菜单联动（Codex / Claude）**：主进程同步持有当前状态机状态，对带 `visibleWhen: "key_invalid"` 的菜单项动态控制 `visible`（或重建菜单模板），仅在 `InvalidKey` 态显示，密钥恢复有效或切回官方订阅后自动隐藏。

### 抗改版四层定位链与宿主保护

- 定位按 **L1 语义地标 → L2 结构锚点 → L3 主题自适应 → L4 可折叠角落浮标** 降级；任何锚点未命中或运行时异常均 `try/catch` 静默退化，绝不阻塞原客户端启动与会话。
- 宿主容器强制挂载独立 open Shadow DOM 并带 `data-cca-no-i18n="true"` 属性，**严禁**插入编辑器、终端、文件树、聊天消息区，也**绝不隐藏、遮挡或篡改客户端原生 Sign in / Log out / OAuth 登录表单**。

---

## 三、官方订阅 ⇄ 第三方 API 无损一键互切架构

Codex 或 Claude 入口只能申请预览。发行版生成的 `cca://portal` 链接绑定发行版、入口、客户端以及 `switch_official` 或 `switch_saved_provider` 动作。按需原生组件验证这些字段后展示本机确认界面。客户端 JS 不接触配置、SQLite、凭据或确认票据。Antigravity 的切换入口须待对应配置槽位和宿主能力落地后单独验收。

1. **展示简洁确认页与变更 Diff**；
2. **`ProcessGuard` 检查并引导安全退出目标客户端**（避免 SQLite / 文件锁冲突）；
3. **走 `tx-engine` WAL 事务在双配置槽位间原子切换**并记录 SHA-256 审计日志；
4. **提示切换完成并一键重新启动客户端（保留中文汉化）**。

### 客户端线路切换与原有配置保全

| 客户端 | 切至第三方 API 槽位（`ProviderProfile`） | 切回官方订阅槽位（`OfficialProfile`）的无损保障 |
|---|---|---|
| **Codex Desktop / CLI** | `toml_edit` 写入 `model_provider`、`base_url`、`wire_api = "responses"`；必要时用 SQLite Backup API 备份并同步 `state_5.sqlite` | 首次切出前先将原官方 `config.toml` 字段与 `~/.codex/auth.json`（含 OAuth token）安全快照并托管于系统钥匙串；切回时精准移除自定义 `model_provider` 覆盖并还原官方 OAuth 快照，**完整保留 `localeOverride`、审批策略、MCP 与用户注释** |
| **Claude Desktop & Claude Code** | Desktop 启用独立 `configLibrary/<uuid>.json`；Code 写入 `~/.claude/settings.json` 并清理残留 `apiKeyHelper` | Desktop 切出第三方网关恢复 `claude.ai` 直连，**零触碰官方 Session / Cookie**；Code 精准移除 `ANTHROPIC_BASE_URL` / `ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_API_KEY` / 模型覆写及旧 `apiKeyHelper`，**保留用户 MCP、hooks 与权限设置** |
| **Antigravity App** | 当前 Apps 插件只提供账户查询。线路切换需取得可验证的桌面 App 配置接口和事务边界。 | 通过 App 自有登录维持 Google 会话。后续切换验收须在真实宿主核对预览确认、官方登录恢复和历史完整。自定义 Gemini 端点按 CLI 独立验收。[Antigravity 认证](https://antigravity.google/docs/install/) |

---

## 四、L1 ↔ L2 自适应余额显示与密钥有效性状态机

为兼顾零报错体验、实时查余额便利与**客户密钥无效时的官网首页引导**，运行时采用 **「L1 为稳态底座 + L2 按能力弹性激活 + 零成本验 Key 识别无效密钥 + 瞬时故障静默降级」** 状态机：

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

  ProbingBalance --> LiveBalanceL2: 200 OK 且为有效的 CNY 余额
  ProbingBalance --> ProbingKey: 404/405/501 (余额接口会话熔断) 或 401/403 (交由 keyValidation 复核)
  ProbingBalance --> DirectPortalL1: 401/403 (没有可用的独立核验结果)
  ProbingBalance --> DirectPortalL1: 404/405/501 (未配置 keyValidation) 或 超时/429/5xx/3xx拦截

  ProbingKey --> DirectPortalL1: 200 OK 且返回有效的非空模型列表
  ProbingKey --> InvalidKey: 401/403 AuthRejected (明确鉴权失败)
  ProbingKey --> DirectPortalL1: 超时/429/5xx/3xx拦截/非鉴权异常 (不误判无效)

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

### 运行态呈现与抗风暴守则

| 运行态 | 客户端紧凑胶囊展示 | 条件入口（`visibleWhen: "key_invalid"`） | 关键约束 |
|---|---|---|---|
| **`LiveBalanceL2`** | `⚡ ¥128.50 · 充值`（低于 `lowBalanceWarnCny` 时圆点微亮预警） | **隐藏** | 按需原生组件复用 Rust 探针发起只读 GET，私有界面仅接收隐私策略允许展示的金额与状态 |
| **`DirectPortalL1`** | `⚡ <品牌名> · 查余额 / 充值`（**零红字、零 `NaN`、零报错噪点**） | **隐藏** | 若余额端点返回 `404/405/501`，本会话内自动熔断余额探测；瞬时超时/`429`/`5xx` 按 60s→300s 冷却退避，**绝不将网络或限流故障误判为 `InvalidKey`** |
| **`InvalidKey`** | `⚡ <品牌名> · 官网首页`（中性/琥珀提示点，无刺眼红字、无弹窗阻断） | **显示**（Popover 置顶展示 + 原生菜单/托盘菜单同步显示） | 仅在已确认受管且启用同源探针的线路上，本地密钥缺失或只读验 Key 探针返回 `401`/`403`（`AuthRejected`）时进入；进入后**停止自动网络重试**，仅在内存密钥 SHA-256 指纹变化或用户手动点「重新检测」时复探，密钥恢复有效后自动隐藏首页入口 |
| **`OfficialModeActive`** | `⚡ 官方订阅 · 切换` | **隐藏** | 处于官方订阅模式时不发起任何服务商余额或验 Key 请求，Popover 内一键切回 API 线路 |

### 密钥无效判定的防误报与安全约束

1. **余额接口与验 Key 探针解耦**：部分服务商未向 API 密钥开放账务接口（可能返回 `404` 或 `403`）。当 `liveBalance` 返回 `404/405/501` 或 `401/403` 且已配置 `keyValidation`（如零成本只读 `GET /v1/models`）时，必须由 `keyValidation` 二次复核：若 `keyValidation` 返回 `200 OK` 和有效的非空模型列表，则保留 `DirectPortalL1` 并隐藏首页入口。余额端点返回 `404/405/501` 时暂停该客户端本会话的余额查询，余额端点拒绝当前密钥而独立核验成功时仅暂停该凭据的余额查询；仅当 `keyValidation` 返回 `401`/`403` 时才判定为 `InvalidKey`。
2. **严格对齐 `engines/verifier` L0 判定口径**：`liveBalance` 与 `keyValidation` 均禁用自动跟随 `3xx` 重定向（防止鉴权头跨源泄露），且拒绝将返回 HTTP 200 的 HTML 登录页或错误 JSON 误判为有效。
3. **内存密钥指纹去重与防风暴**：主进程仅在内存中计算当前配置密钥的不可逆 SHA-256 摘要用于检测配置变更（不落盘、不写审计日志、不传给渲染层），防止在 `InvalidKey` 态持续对服务端发送无效 `401` 请求。

---

## 五、中立 `CCA_FLAVOR_CONFIG` 扩展契约（`schemaVersion: 2`）

`src-tauri/build.rs` 在编译期对 `clientPortal` 执行强校验：拒绝非 `https://`、拒绝未命中 `allowedPortalHosts` 的 URL（同时覆盖 `actions[*].url`、`liveBalance.endpointUrl` 与 `keyValidation.endpointUrl`）、清洗或拒绝含 `<script>`/`on*` 的 SVG、限制动作数 ≤ 6、校验 `actions[*].visibleWhen` 仅允许 `"always"`（省略时的默认值）或 `"key_invalid"`，并强制要求 `switch_official` 保持 `"always"`（不可条件隐藏）：

```json
{
  "schemaVersion": 2,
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

## 六、工程安全不变量

1. **公开仓零品牌污染**：所有源码、单测与文档严禁硬编码私有商业域名或品牌名；默认 `community` 发行版编译产物不包含任何快捷入口注入调用。
2. **杜绝 Electron `openExternal` RCE**：主进程 IPC 严禁接收渲染层传入的任意 URL 字符串，只接收固定枚举 `actionId`（含条件入口 `homepage`）并从编译期常量表查出白名单 `https://` URL 后才放行打开。
3. **零远程代码与零 `innerHTML`**：所有植入 UI 逻辑、样式与矢量图标均在编译期静态固化，全部采用 `document.createElement` / `textContent` / `createElementNS` + Shadow DOM 构造，彻底隔离页面 CSP 与 XSS。
4. **独立哨兵与完整事务保护**：使用 `/* CCA_PORTAL_BEGIN */ ... /* CCA_PORTAL_END */` 独立哨兵，支持幂等更新、单独关闭以及 100% 字节级还原；修改 `app.asar` 时复用既有 Windows EXE / macOS `Info.plist` + `Electron Framework` 完整性同步。
5. **最小凭据与零静默遥测**：未启用任何探针时零接触密钥；处于 `OfficialModeActive` 时不发起任何服务商网络请求；`liveBalance` 与 `keyValidation` 仅按需直连白名单服务商只读端点、禁止跟随 3xx 重定向、不向渲染层回传明文密钥，绝不采集或上报对话内容与使用行为。
