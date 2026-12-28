# 构建期客户端快捷入口与官方订阅无损互切设计（M3A）

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md) · [接口配置与发行版定制](connections.md) · [客户端适配与词库](localization.md)

管理器默认不添加客户端快捷入口。M3A 允许下游发行版通过 `CCA_FLAVOR_CONFIG`（`schemaVersion: 2`）为 Codex Desktop、Claude Desktop 和 Antigravity 配置快捷入口。已交付的入口由用户单独安装，官方订阅与第三方 API 切换复用管理器的预览与确认流程。管理器可按发行配置显示受管线路的余额与密钥状态，宿主内精确位置继续单独验收。

下文的“已实现”部分记录各版本实际使用的通道和宿主证据。用户仅在首次配置时打开完整管理器的目标，按[一次配置后的日常使用与验收](#一次配置后的日常使用与验收)独立签收。

三端桌面配置插件的线路切换、旧会话处理方式及界面验收见[三端插件交互审查](desktop-plugin-ux.md)。

### Antigravity App 的服务商面板

配置了账户连接器的发行版可从 Antigravity App 左侧「插件」打开服务商面板。仅配置公开链接时，打开插件详情查看链接。服务商启用右侧面板后，收起左栏时也可从右上角「⋯ → 插件（Plugins）」打开。安装时将解压后的插件文件夹放在 `~/.gemini/config/plugins/`，然后在「自定义 → 已安装」核对入口。Windows 实测中，若 MCP 持续显示「Starting…」且左侧入口未出现，在插件详情禁用再启用该插件可重新连接。卸载时使用该列表中的「移除（Remove）」。配置了公开服务链接的发行版可选导出 IDE 状态栏安装包。

Windows、Linux 和 macOS 用户可从 CCA 的服务商入口点选「安装到 Antigravity App」。原生命令从系统取得当前用户目录，并按定制发行版生成与 ZIP 相同的插件。`OperationCoordinator` 持有目标锁，将完整包暂存在插件扫描目录之外，再以无覆盖方式原子发布到 `~/.gemini/config/plugins/`。Windows 拒绝重解析点，Linux 和 macOS 通过已打开的目录发布并拒绝符号链接。macOS 暂存位置和插件目录跨卷时安装失败，仍可导出 ZIP。三端都能通过清单标识识别改过文件夹名的旧版手动安装。位置占用或已有插件时，使用者可在 App 内核对。首次授权和移除在 App 的「自定义 → 已安装」完成。ZIP 继续提供手动安装。[App 插件安装](https://antigravity.google/docs/plugins#manual-plugin-installation)

Windows App `2.38.0` 的三份隔离资料在启动前已装好插件，宿主上线后自动建立会话。另四份在主窗口打开后发布完整插件，均能在「已安装」找到插件，但进入已安装页和新建会话后仍未建立账户连接。两个对照的 MCP 页没有可选的服务器重启项，完整退出重开后四份资料都能查询。另两份用插件的「停用 → 重新启用」在原窗口建立连接，首次余额保持遮罩，随后六次刷新零新增宿主进程。管理器和导出说明给出首装处理步骤。[Windows 首次安装实测](../acceptance/windows-m3a-closeout.json#antigravityAppFirstInstallDiscovery)

Ubuntu WSLg 的真实 WebKit 窗口已验证点击前没有插件写入、点击后发布四份账户面板文件，以及重复点击保留全部字节。Google 官方 Linux 加载器识别了 CCA 安装的 `account` MCP 服务，严格校验通过。测试仅使用隔离配置和断网环境。Antigravity App `2.38.0` 的账户面板挂载、重启和日常查询仍需在完成官方登录的隔离宿主复验。官方登录支持 OAuth 或 Google Cloud ADC，本轮隔离环境未配置 ADC。[Linux 安装记录](../acceptance/linux-m3a-wslg.json) · [Antigravity App 登录方式](https://antigravity.google/docs/install/#application-default-credentials-adc)

Windows App `2.37.0` 已从正在运行的隔离窗口识别原生命令发布的插件，重复安装保留同一包。该宿主初次识别后显示 `Starting…`，在原生插件详情停用再启用后，左侧入口能打开账户面板。安装测试进程退出后，面板的 3 次合成查询通过，初始和再次遮罩时保持隐藏，稳定查询区间的 Windows Job 累计进程数保持 27。 [Windows 一次安装验收](../acceptance/antigravity-app-windows-plugin.json)

2026-12-04 在全新的隔离 Windows 配置中，原生安装命令在 Antigravity App 2.37.0 启动前发布插件，5 个文件与 ZIP 导出一致。Windows Job 首次采样后约 5.3 秒完成工具发现。使用者完成首次隐私确认后，可直接从左侧「插件」打开账户面板。本次 5 次合成查询覆盖首次遮罩、主动查看、再次遮罩、断线和重连。稳定查询区间的 Windows Job 累计进程数保持 27，22,140 个遮罩采样帧的金额误显为零。定制构建原生安装 IPC 专项通过。验毕清理了独立配置和回环服务。[Windows App 冷启动验收](../acceptance/antigravity-app-windows-plugin.json)

定制发行可选填 `clientPortal.antigravityAppMcpUrl`，指向服务商已有的 HTTPS MCP Apps 连接器。主机必须列入 `allowedPortalHosts`，地址使用无账号、查询串和片段的公开 URL。导出与一键安装使用同一份 `mcp_config.json`，将工具范围限定为 `account_status`。包内没有本地服务器、启动命令或密钥。默认构建不添加此入口。[App 插件安装](https://antigravity.google/docs/plugins#manual-plugin-installation) · [MCP Apps 面板契约](https://antigravity.google/docs/mcp-apps)

服务商使用预注册的公开 PKCE 客户端时，可同时填写 `clientPortal.antigravityAppOAuth.clientId`，并在授权服务器登记 App 的回调 `https://antigravity.google/oauth-callback`。该 ID 随插件配置导出，服务商使用客户端元数据文档或动态注册时可省略。首次授权从「自定义 → 已安装 → 插件详情 → Accounts（账户）」或「Go to Accounts」进入，按 App 提示在浏览器授权并填写授权码。令牌交换与续期由宿主处理，发行配置仅接受公开客户端 ID。服务商负责校验资源、只读权限和账户归属。[Antigravity MCP OAuth](https://antigravity.google/docs/mcp/#oauth) · [预注册客户端配置](https://antigravity.google/docs/build-plugins/#oauth-for-local-surfaces-and-remote-agents)

只启用 Antigravity App 并配置账户连接器时，`actions` 可以省略。Windows 和 Linux 可直接安装或保存 ZIP，包内包含插件清单、账户连接器和安装说明。IDE 状态栏仍以公开服务链接为前提。启用 Codex 或 Claude 的发行继续要求提供预览切回官方的动作。[插件清单与目录结构](https://antigravity.google/docs/build-plugins)

Windows App `2.38.0` 的隔离复验覆盖左侧全页、折叠态右侧面板和断连重连。冷启动对照复用了同一个原版宿主副本、隔离配置和合成连接器地址。带会话的 Streamable HTTP 连接器在宿主完全退出重启后自动查询，首次账户快照保持遮罩，三次刷新期间宿主作业累计进程数保持 `26 → 26`，CCA 全程关闭。无状态对照也恢复了缓存卡片，但刷新请求未到达账户工具。恢复会话模式后再次冷启动，查询自动恢复。[Windows 本机收尾记录](../acceptance/windows-m3a-closeout.json)

Windows App `2.38.0` 实测先以 `2026-07-28` 发送 `server/discover`。连接器支持新版时，宿主每次读取均携带两项 UI 扩展，完整退出重开三次均自动恢复首次遮罩。连接器进程完全退出并重新监听同一地址后，原窗口的同一面板点击刷新即可恢复。首次响应省略金额，随后三次刷新零新增宿主进程。旧协议对照保留了到期的会话标识，收到 HTTP 404 后未重新初始化。历史无会话对照使用旧版初始化。[Windows 协议实测](../acceptance/windows-m3a-closeout.json#antigravityAppMcpVersionNegotiation) · [MCP 版本与兼容性](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)

已建立新版连接时，宿主还可通过目录变更重新发现入口。隔离 App 初次拿到普通工具，左侧无账户入口。连接器在宿主请求的 `subscriptions/listen` 流发送 `notifications/tools/list_changed` 后，宿主自动重新读取工具目录，并在原窗口显示账户入口。打开面板的首次查询保持遮罩。触发通知时宿主已具备 UI 扩展，缺少扩展的启动故障仍待复现。[Antigravity 动态工具更新](https://antigravity.google/docs/mcp/#dynamic-tool-updates) · [Windows 目录变更实测](../acceptance/windows-m3a-closeout.json#antigravityAppMcpVersionNegotiation)

定制方在目标宿主上验证所部署协议的恢复表现。旧版按 `Mcp-Session-Id` 保存初始化能力。新版使用当前请求的界面能力。两个版本均逐次校验授权与账户归属。面板加载失败或无法刷新时，进入「插件 → 已安装 → 对应插件 → MCP」，在账户服务菜单选择「Restart（重启）」。随后从左侧重新进入全页面板。使用右侧面板时先关闭旧标签，再重新打开。找不到服务器重启项或问题仍存在时，可停用后重新启用插件。再次失败时完全退出 App 再打开。汉化沿用已验证版本和归档摘要门控。[MCP 会话管理](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports#session-management) · [Windows 服务器级重启验收](../acceptance/windows-m3a-closeout.json#antigravityBundledServerRestart)

定制方可以为同一个 `account_status`、同一个 `ui://` 资源同时声明 `global` 和 `aux_pane`。用户主动选择入口时，App 用空参数打开面板。服务商负责只读授权、脱敏和隐私默认值，密钥留在服务端。导出包的 `CONNECTOR.md` 提供入口声明、结果投影与遮罩参考代码。参考处理器先检查当前连接协商的面板能力，再读取已授权账户。会话和 CLI 路径收到通用提示，余额与密钥状态限于面板的 `_meta` 字段。客户端从私有字段读取结果，缺少字段时保持遮罩。宿主缓存隐藏 iframe 时，离开视口、失焦或页面隐藏会清空金额，并让在途金额回复失效。定制验收覆盖 App 私有字段转交、CLI 结果、授权、刷新、重开、隐私、断连重连及查询进程对比。服务商的余额契约在定制时确认。[Antigravity MCP Apps 入口与面板生命周期](https://antigravity.google/docs/mcp-apps/#entrypoints)

Windows App `2.37.0` 已通过临时插件注册、从原生 Plugins 打开面板和原生移除。退出 CCA 后，原窗口使用回环测试服务完成 9 次合成账户查询。首次打开和重连均隐藏余额。断线时清空旧金额并将密钥标为暂不可核验。重连后恢复密钥状态，用户主动显示金额后才读到新余额。迟到的一次金额回复被丢弃，隐私开启的 8,340 个展示层采样帧中金额误显为零。[Windows App 验收记录](../acceptance/antigravity-app-windows-plugin.json)

早先的 12,728 个 Windows 进程快照中，CCA 始终缺席，首次加载时观察到一个 App 自有进程。累计计数复验使用同一版本的隔离配置，在宿主开始运行前加入 Windows Job。装入合成插件前累计为 25，安装后为 26，首次打开面板后为 27。首次打开新增的是 App 自有 `Antigravity.exe` 渲染进程。13 次查询含断连和重连，累计始终为 27。隐私开启的 25,830 个展示层采样帧中金额误显为零。真实服务商的 HTTPS、授权、实额与隐私实现继续待验。[Windows App 验收记录](../acceptance/antigravity-app-windows-plugin.json) · [Windows Job 累计进程计数](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information)

Windows App `2.37.0` 的原生 Plugins 已通过公网 HTTPS 合成账户验收。初次挂载因传输 EOF 失败。测试服务关闭长连接并重启隔离 App 后，挂载和首次遮罩通过。稳定后 8 次查询覆盖延迟回复、线路断开、重连、新金额和无效密钥。Windows Job 累计进程数始终为 27。17,640 个遮罩采样帧的金额误显为零，丢弃一次迟到的金额回复。真实服务商授权、实额和独立 App 底部状态栏继续单独验收。[Windows 公网实机记录](../acceptance/windows-remote-account-live.json)

2026-12-04，Windows App `2.37.0` 在收起左栏后，从右上角「⋯ → Plugins」打开右侧账户面板，空白会话也可使用。同一连接器的左侧全页入口继续可用。旧合成面板重开时会显示缓存中的金额。使用导出包里的遮罩参考函数后，右侧面板关闭即清空，重开同一 iframe 后保持遮罩。左侧全页重开也默认遮罩。回归丢弃了一次迟到的金额回复，18,362 个遮罩采样帧的误显为零。右侧查询和重连的 Windows Job 累计进程数保持 27，左侧全页交互保持 28。真实连接器的接入与隐私表现随服务商联调验证。[Windows App 验收记录](../acceptance/antigravity-app-windows-plugin.json)

Windows Antigravity App `2.37.0` 的隔离安装通过主窗口汉化、重复应用和字节还原。收起左侧栏后，原生 Plugins 菜单仍可打开右侧面板，左侧全页入口也可用。10 次回环合成查询覆盖缓存重开、迟到回执、断连和重连。右侧查询期间 Windows Job 累计进程数保持 26，1,083 个遮罩采样帧内未观察到金额误显。App 固定底栏仍需可验证的独立挂载点。[Windows App 兼容性验收](../acceptance/native-bottom-windows.json)

Windows App `2.37.0` 已复验导出参考实现的私有账户结果。使用同一个隔离原版宿主，从左侧全页和收起左栏后的右侧面板读取 `_meta` 中的合成金额和密钥状态。模拟无 UI 客户端请求仅取得通用提示，账户读取次数为零。10 次合成查询中，9 次完成，1 次人为断线；遮罩响应未包含金额。两处面板累计核对 17,586 个遮罩采样帧，金额误显为零，丢弃 1 次迟到金额回复。重连后的状态刷新与右侧面板重开均保持金额遮罩。面板稳定后，全页断连重连区间及右侧显示刷新区间的 Windows Job 累计进程数各自保持不变。[Windows App 私有结果复验](../acceptance/antigravity-app-windows-plugin.json)

### Claude 的远程账户面板

定制方可在启用 Claude 的发行版中填写 `clientPortal.claudeAppMcpUrl`。地址使用 `allowedPortalHosts` 中的完整 DNS 主机名、标准 HTTPS 端口和公开 MCP 路径。入口默认选中「Claude 账户面板」，隐私开启时隐藏主机名。标准版用户复制地址，在 Claude Desktop 左侧打开「Plugins → Add → Add custom connector」，授权后从 Artifacts 打开面板。支持固定的账户可将面板固定到侧栏，位置由 Claude 布局管理。Anthropic 云端连接服务商，日常查询无需运行 CCA 或本机 MCP 服务。[远程连接要求](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp) · [固定入口条件](https://claude.com/docs/connectors/building/mcp-apps/entry-points)

Claude 第三方 API（3P）用户通过当前配置的 Connectors 添加 Streamable HTTP 连接器，在 Claude 中测试、应用并处理服务商授权。导出 ZIP 含安装说明和一项公开的 `managedMcpServers` 配置，字段为发行版唯一名称、HTTP 传输和同一个已批准的 HTTPS 地址。部署人员可将这一项追加到现行配置。CCA 只负责显示与导出，测试、应用及移除均在 Claude 中完成。公开地址应直接响应 MCP 请求，服务商授权另按部署契约配置。Windows 3P 会话查询已通过回环和公网合成验收。[Claude 3P 连接器配置](https://claude.com/docs/third-party/claude-desktop/extensions#managed-mcp-servers-admin) · [Windows Claude 3P 公网验收](../acceptance/windows-claude-3p-https.json)

Claude 3P 的账户面板依赖宿主的 MCP Apps 渲染服务。Windows `18.35363.2.0` 的两个隔离副本均能发现并调用合成连接器，且取得面板资源。关闭 `disableNonessentialServices` 时账户卡片和右侧面板成功显示，首次快照省略金额，稳定期三次刷新均保持遮罩，宿主累计进程保持 72。开启后，宿主的内容安全策略拦截 `*.claudemcpcontent.com` 的 iframe，会话显示加载错误，服务未收到任何账户查询。管理器与导出说明补充了相应的部署排查提示。[Claude MCP Apps 部署条件](https://claude.com/docs/third-party/claude-desktop/extensions#supported-mcp-servers) · [Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json#managedRenderingPolicyProbe)

使用预注册公开 OAuth 客户端的服务商，可在 `clientPortal.claudeAppOAuth` 配置必填的 `clientId`，按需填写以空格分隔的 `scope` 和 `authorizationServer` 签发者数组。签发者使用 `allowedPortalHosts` 中的公网 HTTPS 主机与标准端口，字符串须与签发者元数据一致。配置随 3P 连接器导出。添加连接器时选择「Bring your own client」。应用配置并重启后，打开「Customize → Connectors」，点对应连接器的「Connect」，在浏览器完成授权。默认回调为 `http://127.0.0.1:53280/callback`，由服务商注册。导出包仅包含公开注册信息。令牌由 Claude 获取和保存。[Claude 3P OAuth 配置](https://claude.com/docs/third-party/claude-desktop/extensions#oauth-sign-in)

Windows 3P 中首次打开账户面板后，可将会话命名为「账户状态」。左栏会话的「⋯」菜单提供 `Pin` 时，可将该会话放到 `Pinned` 组。同一次宿主运行中，从该组重开会话后，需要时点账户卡片的 `Expand view` 打开右侧面板，再点刷新。完全重启后若卡片未出现，可在原会话发送「请打开账户面板。」Windows 回环实机已通过这一回退流程，CCA 关闭时可重开并刷新。管理器和导出说明均提供操作步骤。[Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json)

服务商负责每个账户的只读授权和余额口径。可供模型发现的入口工具仅打开面板。金额和密钥状态通过仅面板可调用的工具返回，结果限于面板的 `_meta` 字段，避免进入对话正文和公共缓存。首次打开、传输中断和重连均默认遮罩，用户明确显示后才请求金额。面板丢弃上一轮尚未完成的显示请求。集成验收须在 Windows Claude Desktop 复核账户授权、面板显示与恢复、凭据脱敏和零增量进程。

Windows Claude Desktop `18.19841.1` 已实际添加合成连接器。原窗口在 Artifacts 列出面板，打开时按 Claude 要求执行单次授权。两次授权后均发出入口工具调用和资源请求，原始面板和官方 MCP Apps SDK `2.0.4` 面板都遇到渲染错误。服务端已返回面板资源，未收到面板发起的账户查询。关停入口后开启开发者模式时，Claude 自行重开窗口。重开前的控制台报错未能取得，历史日志未定位渲染根因。挂载、隐私遮罩、断连重连和查询进程计数继续待验。[Windows 公网实机记录](../acceptance/windows-remote-account-live.json)

后续复验在启动连接器前打开 DevTools。代理取得了资源，变更沙盒域名、使用无脚本 HTML 和官方 SDK 面板时仍报错。Claude 3P 的原生测试进一步指出合成服务的新版 MCP 目录缺少 `ttlMs` 和 `cacheScope`。补齐目录及资源响应的缓存字段后，同一连接器在已授权会话成功挂载。导出的公开目录工具按官方 SDK 同时声明两种 URI 字段。静态公开目录使用公开缓存，合成账户服务使用 `ttlMs: 0` 和 `cacheScope: private`。[Windows 宿主收尾复验](../acceptance/windows-m3a-host-follow-up.json) · [MCP 缓存契约](https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/changelog.mdx) · [MCP Apps SDK 服务端接口](https://github.com/modelcontextprotocol/ext-apps/blob/main/src/server/index.ts)

Windows Claude 标准版从 Artifacts 打开的右侧面板完成 9 次日常查询，遮罩采样 28,650 帧，金额误显为零，迟到金额回复丢弃一次。断线清值，重连恢复密钥状态并保持余额隐藏。实测期间 3,140 次进程快照的平均间隔为 42.4 ms，未观察到新增进程，CCA 及其本机助手未出现。固定入口位于展开侧栏的 Create 区，折叠后可从 Artifacts 页面重新找到入口。[Windows 宿主收尾复验](../acceptance/windows-m3a-host-follow-up.json)

### Codex 原侧栏查询原型

原型在经校验的 Windows Codex Desktop 便携副本中试验原侧栏账户查询。查询由现有主进程向既有本机 App Server 读取活动线路，并向发行配置绑定的同源只读端点发送固定请求。现有隔离 preload 负责将余额和密钥状态挂载到原侧栏。交给展示层的字段只有状态和已通过隐私门控的金额。该功能默认关闭。

原型限已取得原版摘要的 Windows 构建和隔离模拟服务。暂存例程使用仓库的 ASAR 暂存与完整性校验，输出到新的测试目录。[原型暂存例程](../../crates/adapters/codex/examples/stage_account_portal.rs)

Windows 商店包 `26.1120.6357.0` 在新配置中会先显示 ChatGPT 的首次使用引导。通过宿主自己的引导控件进入 Codex 模式后，正常侧栏显示在 `app-shell-sidebar`。旧探针使用的拖拽标记只在拖拽时出现。该版本在展开的 Codex 侧栏挂载，收起侧栏或离开 Codex 模式时撤下。

固定构建的 Windows 隔离原型已验收。一次性暂存工具退出后，真实侧栏可查询模拟余额与密钥状态，覆盖断连回退、恢复查询和独立确认密钥无效。两种隐私状态各四次点击期间，Windows Job Object 的累计进程数没有增加。隐私开启的冷启动和重连从入口挂载前开始观测，15,647 次逐帧采样和金额 DOM 变更均未检出金额。宿主自身的首次运行时安装另作记录，最终查询在它结束后执行。[Windows 原型验收记录](../acceptance/codex-in-process-prototype.json)

### Codex 原侧栏的一次配置

定制发行版通过 `clientPortal.codexInProcessSidebar: true` 编译此入口。配置须启用 Codex 的 `sidebar` 展示方式和独立的 `keyValidation` 探针。受管 API 线路须与密钥核验端点同源，锁定发行版的接口白名单须包含该主机。`liveBalance` 和 `codexInProcessBalance` 均可省略。此时原侧栏显示「核验密钥状态」，只查询独立核验端点，并保留已配置的 L1 网页入口。配置了余额探针时默认使用同源地址，专用余额端点的授权见[原侧栏的余额适配契约](#原侧栏的余额适配契约)。侧栏沿用管理器保存的隐私选择，首次配置时默认隐藏金额。未启用此字段时，构建产物不包含侧栏脚本。

启用此功能的 Windows x64 和 ARM64 定制构建，在服务商页选择 Codex Desktop 后，默认显示「Codex 原侧栏」。点击「前往设置 Codex 原侧栏」会在「汉化与备份管理」定位 Codex 卡片。商店版先用「创建便携副本」登记目标，已有受管副本可直接点击「预览安装账户侧栏」。核对目标并点击「确认安装」后才写入。兼容包和 macOS「服务」菜单仍可在「入口方式」中选取。

Windows `26.1120.6357.0` 核对 `app.asar` 和 `ChatGPT.exe` 的原版摘要。`26.1123.13983.0` 的界面移至 `webview.asar`，三个文件须与同一构建匹配。预览凭证有效五分钟，并绑定目标、操作、当前文件与发行策略。提交前再次校验只读界面归档。统一事务只写主进程归档和启动器，移除时从匹配版本的原版备份还原。已安装此入口的副本需要先移除入口，再对同一套文件执行汉化。

`26.1123.13983.0` 的 Windows 便携副本在展开侧栏时，将「账户」放在原生个人资料按钮上方。折叠后，在顶栏的侧栏开关旁显示「账户与线路」。定制构建同时请求 `clients.codex.injectNativeMenu` 时，主进程还向宿主的「视图」菜单增加同名入口。三处使用同一账户面板和现有线路预览确认。打开入口后由用户发起查询或预览，关闭面板会清空显示并取消未确认的票据。缺少唯一的个人资料挂载点时，展开侧栏继续使用内嵌面板。

隔离商店副本的顶栏和「视图」菜单已实测。展开与折叠均在同一窗口打开一个面板，Esc 和关闭按钮将焦点交回入口。首次运行和冷启动复验在隐私开启时共采样 13,462 帧，金额误显为零。宿主稳定后的 Windows Job 累计进程数分别保持 99 和 88。复验时关闭隐私可查看合成余额，重新开启后金额清空。安装、移除和外部界面归档变更的拒绝均通过 Tauri 验收。[新版 Codex 原生入口验收](../acceptance/windows-codex-native-entrypoints.json)

2026-12-06 隔离商店副本首次启动和完整重启均验证展开态的「账户」入口与原生头像相邻。两个按钮都可点击。面板在入口上方打开，Esc 返回入口焦点，折叠顶栏和「视图」菜单仍在同一窗口打开同一面板。八次遮罩状态下的合成查询覆盖断连和重连，稳定期进程数分别保持 `107 → 107` 和 `76 → 76`，1,596 个采样帧中未见金额误显。冷启动复验另确认关闭隐私后仍可查看合成余额，重新开启后金额清空。[Windows 原生账号区复验](../acceptance/windows-codex-native-entrypoints.json#expandedProfileFooter)

开启 Codex 原侧栏的 Windows x64 和 ARM64 定制构建通过 Tauri 的构建钩子打包 Node-API 模块。模块随原侧栏写入同一个 ASAR，在 Codex 主进程内调用现有 connections 引擎。用户先在管理器保存 API 线路，之后在原侧栏预览并确认新会话的默认线路。切回官方仍走预览和确认，恢复结果由现有活动槽位和受管配置共同核对。[运行中切换与恢复](connections.md#codex-原侧栏运行中切换)

2026-12-03 使用真实商店包和生产 Tauri 命令验证一次配置、旧预览与重复提交拦截、运行中阻断及字节级还原，预览拒绝将只读商店原件作为写入目标。以已完成宿主引导的隔离配置冷启动，安装进程退出后直接在真实原侧栏查询。四个查询场景在两种隐私状态下各执行一次，每次点击前观察 3.2 秒稳定窗口，八个查询窗口的 Windows Job 进程增量均为零。隐私开启时从挂载前开始观测，4,227 帧中金额写入和显示均为零。宿主退出后移除入口，两份目标文件的 SHA-256 与原版一致。[Windows 一次配置验收记录](../acceptance/codex-in-process-windows-install.json)

真实服务商、其他宿主版本与平台、Claude 和 Antigravity 继续分别验收。

#### 原侧栏的网页入口与密钥状态

定制构建已配置的余额、充值、用量和密钥管理网页可直接从原侧栏打开。侧栏只接收入口标识和标签，目标地址留在主进程，按发行配置的公开 HTTPS 主机许可重新核对。独立余额查询退回 L1 时，可继续使用这些网页入口。

官网入口仅在当前受管线路的密钥经独立核验确认无效，或确认未配置时显示。点击时重新核对线路和密钥，发现密钥已恢复、线路已切换或核验结果不明确就撤下入口。当前已显示的金额和条件官网入口随原宿主连接与线路失效，隐私变更会清空金额。界面检查只读本机状态，服务商请求仍由手动刷新和点击条件官网触发。

通用独立核验使用 HTTP 状态和 JSON 错误码共同判定。HTTP 401 携带 `error.code: "invalid_api_key"` 或 Sub2API 的 `INVALID_API_KEY`、`API_KEY_DISABLED`，以及 HTTP 403 携带 Sub2API 的 `API_KEY_EXPIRED`，可确认密钥失效。缺少明确错误码、额度耗尽或权限限制时，网关线路标注「（未验证）」。已确认在网关时，密钥缺失或失效仍可请求切回官方订阅。详见[三端插件线路判定](connections.md#三端插件线路判定)。配置专用 New API 额度读取时沿用两路同源复核。无余额探针的发行版不会将模型列表响应中的金额或错误正文传入界面。[Sub2API 密钥核验实现](https://github.com/Wei-Shaw/sub2api/blob/v0.2.27/backend/internal/server/middleware/api_key_auth.go) · [New API 令牌状态](https://github.com/QuantumNous/new-api/blob/v1.0.0-rc.52/model/token.go)

同一宿主进程中的窗口共享当前线路的密钥核验结论。另一个窗口取得新的密钥状态后，旧金额和旧官网入口随原结论失效。窗口仍须分别取得和展示当前状态，界面校验不会为清除其他窗口的旧值额外发送网络请求。

在 Windows `26.1123.13983.0` 隔离副本中，断连时官网保持隐藏，确认密钥无效后入口出现，密钥恢复后点击旧入口会重新核验并撤下入口。切换隐私时无需再请求服务商即可清空金额。复用同一隔离配置冷启动后，隐私开启期间采样 1,857 帧，金额写入和显示均为零。宿主稳定后的查询和重新核验期间，Windows Job 累计进程数保持 106。两次首次启动复制配置时观察到 2 个和 1 个新增进程，来源未确认。[Windows 本机收尾记录](../acceptance/windows-m3a-closeout.json)

同版本隔离副本只配置 L1 网页入口和独立密钥核验时，最终冷启动仅向合成 `/v1/models` 发出八次只读请求。隐私关闭后金额栏仍为空，隐私开启时的 9,803 帧采样和金额 DOM 监测均未检出金额。断连、无明确错误码的 401 和额度拒绝均保持待核验。明确无效时显示官网，密钥恢复后点击旧入口会重新核验并撤下官网。宿主稳定后的 Windows Job 累计进程数保持 87。首次启动复制配置时在最后一次查询后的采样中观察到一个新增进程，来源未确认。实际管理器可以预览该配置。正式进程保护在商店版 Codex 的后台进程仍运行时阻止确认，目标文件摘要保持原样。[Windows 本机收尾记录](../acceptance/windows-m3a-closeout.json)

隔离用例通过已注册的 Tauri IPC 和写前日志提交安装与移除，进程探针限定在测试副本中。用例覆盖目标运行中拒绝写入、界面归档在预览后发生变更时拒绝写入，以及移除后的三文件摘要、合成配置和历史逐字节一致。[Windows 本机收尾记录](../acceptance/windows-m3a-closeout.json)


#### Codex 原侧栏的正式 HTTPS 回归

侧栏和管理器默认对受管线路使用同源探针。侧栏校验 DNS 返回的全部 IPv4 和 IPv6 地址，在通过验证的地址上建立 TLS 连接，并校验证书和原始主机名。余额与密钥核验各请求配置中的原地址。两条探针遇到重定向均结束，余额响应超出 64 KiB 或无法完整解码时保持金额栏为空。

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

2026-12-05 更换测试密钥后，独立模型核验返回 HTTP 200，同一端点未带密钥时返回 HTTP 401。公开配置确认按人民币展示。兼容订阅与用量端点均返回 HTTP 200，其中订阅仍返回不限额占位值。New API 的只读令牌额度端点返回 HTTP 404。本次只读探针复验确认该线路继续采用 L1，人民币可用余额等待明确的服务商契约。

2026-12-06 从 Windows 直接复验新测试密钥。模型列表返回 9 项，省略密钥和使用合成无效密钥均返回 HTTP 401，错误类型为 `new_api_error` 且错误码为空。兼容订阅返回不限额占位值，兼容用量仅返回 `total_usage: 0`，New API 令牌额度端点有无末尾斜杠均返回 HTTP 404。用同一测试密钥通过隔离 App Server 复验 CCA 实际读取逻辑，首次和重连后均通过独立核验，断连时状态暂不可用，IPC 未返回金额或凭据。[Windows 只读复验记录](../acceptance/windows-m3a-closeout.json#codexLiveModelKeyVerification)

旧版 MCP 侧栏及按需 WebView2 窗口已有独立的历史验证。它们使用额外进程，已退出当前日常使用路线。

#### 原侧栏的余额适配契约

定制构建可选配置 `clientPortal.codexInProcessBalance`，指定 Codex 原侧栏专用的 `endpointUrl`、`format` 和 `refreshCooldownSec`。原有同源 `liveBalance` 仍接受 `balance` 与 `currency: "CNY"`。管理器继续使用它自己的余额策略。

| `format` | 响应字段 | 展示口径 |
| --- | --- | --- |
| `reportedBalance` | `balance` 数值、`currency` 为 `CNY` 或 `USD`、`scope` | `accountAvailable` 账户可用余额、`wallet` 钱包余额、`subscription` 订阅剩余额度、`rebate` 可用返佣余额、`keyBudget` 密钥剩余额度 |
| `usdKeyBudget` | 有限的 `budget` 和 `remaining` 数值 | 美元密钥剩余额度 |
| `usdKeyLimit` | 有限的 `limit` 和 `limit_remaining` 数值 | 美元密钥剩余额度 |
| `sub2ApiUsage` | Sub2API `v0.2.27` 的 `GET /v1/usage`。`mode`、`unit` 和对应的 `balance`、`subscription` 或 `quota` 共同确定口径 | 美元钱包余额、订阅剩余额度或密钥总额度的剩余量 |
| `newApiTokenUsage` | New API `GET /api/usage/token/` 的 `code: true` 和 `data.object: "token_usage"`。发行配置指定口径、币种与每货币单位对应的原始额度 | 指定的密钥剩余额度或钱包余额 |

已归一化的接口由服务端声明币种和余额口径。混合余额由服务端给出可用总额，客户端显示部署所选择的口径。缺失、空额度和超出所声明上限的密钥额度回退到 L1。OpenRouter 的当前密钥端点按美元限额契约读取，账户总余额需要独立的账户契约。New API 的令牌配额和账户钱包分开计算，原始配额需要核实账户权限及部署站点的币种和换算单位。采用兼容协议的网关由发行配置选择明确的余额契约。[OpenRouter 当前密钥](https://openrouter.ai/docs/api/api-reference/api-keys/get-current-key) · [New API 令牌查询](https://docs.newapi.ai/en/docs/api/management/token-management/usage-token-get) · [New API 计费配置](https://docs.newapi.ai/en/docs/guide/feature-guide/system-settings/settings-billing)

Sub2API 适配先独立核验模型密钥。余额接口只在模式、美元单位和额度字段一致时给出金额。钱包采用服务端的 `balance`，订阅采用服务端汇总的当前窗口剩余额度，密钥额度以显式总额度为准。模型接口返回 HTTP 403 `INSUFFICIENT_BALANCE` 或 HTTP 429 `API_KEY_QUOTA_EXHAUSTED` 时，仍可读取同源只读余额接口，密钥状态保持待核验。跨源仍要求模型核验通过。HTTP 401 或明确的 HTTP 403 `API_KEY_EXPIRED` 会标记密钥无效。缺少额度、只有速率窗口或口径冲突时回退 L1。[Sub2API v0.2.27 余额实现](https://github.com/Wei-Shaw/sub2api/blob/v0.2.27/backend/internal/handler/gateway_handler.go) · [密钥核验语义](https://github.com/Wei-Shaw/sub2api/blob/v0.2.27/backend/internal/server/middleware/api_key_auth.go)

上游 v0.2.27 原始发行程序在隔离网络中使用 PostgreSQL 和 Redis 跑通了 11 种合成账户状态。空钱包和耗尽的密钥额度均返回 0。用实际响应复验了 CCA 的生产 TLS 读取，以及隐私开启、断连重连和跨源凭据边界。已部署的服务商账户继续单独联调。[Sub2API 验收记录](../acceptance/windows-m3a-closeout.json)

New API 的 `format` 对象形如 `{"newApiTokenUsage":{"scope":"wallet","currency":"CNY","quotaUnitsPerCurrencyUnit":100000}}`。换算系数是示例值，由发行方根据部署方的币种与额度单位填写。选 `wallet` 时只采用获授权返回的 `data.user_quota.total_available`。选 `keyBudget` 时采用有限额度令牌的 `data.total_available`，并核对总量和已用量。所选额度缺失、令牌过期或数据不完整时保持 L1。配置地址使用站点实际提供的 HTTPS 路径，包含站点要求的末尾斜杠。[New API 令牌查询](https://docs.newapi.ai/en/docs/api/management/token-management/usage-token-get) · [v1.0.0-rc.52 配额实现](https://github.com/QuantumNous/new-api/blob/v1.0.0-rc.52/controller/token.go)

New API 先独立核验模型列表。模型端点的 HTTP 401 也可能表示令牌已耗尽或过期。同源只读额度端点同样返回 401 时才确认密钥失效。模型端点返回 403，或只读额度端点无法确认 401 时，保留待核验状态。金额只在独立核验通过后按选定口径发布，隐私模式继续在主进程遮罩。[New API v1.0.0-rc.52 令牌认证](https://github.com/QuantumNous/new-api/blob/v1.0.0-rc.52/middleware/auth.go)

直接联调通过已发布的 Sub2API v0.2.27 和 New API v1.0.0-rc.52 原始路由。当前 Codex 读取逻辑在 IPC 测试夹具中通过本机 TLS 发送只读请求，每次由隔离网关实际响应。18 种合成账户状态覆盖钱包权限、密钥上限、额度耗尽和密钥状态。另验通过余额请求中断时保留独立核验，以及换钥和重连后重新核验并按隐私设置显示。[通用网关直连记录](../acceptance/windows-m3a-closeout.json#standardGatewayLiveAccountReader)

DeRouter 的客户端密钥额度由 Client Key 调用 GET /sub-key/balance 读取。账户可用余额由 Account Key 调用 GET /balance 读取，所用凭据另有管理权限。已部署账户余额的联调需由部署方确认只读契约与授权。[DeRouter 管理接口](https://derouter.ai/docs/api)

专用余额域和模型核验域都必须列入 `allowedPortalHosts`。当两者不同，发行配置还须显式设置 `allowModelKeyOnBalanceOrigin: true`，安装预览会提示接收当前模型 Key 的余额域。侧栏先通过模型域独立核验当前密钥，重新确认活动线路后，只向固定余额地址发起 HTTPS GET。锁定版的模型线路白名单仍约束模型域。隐私开启时，主进程只返回状态和遮罩标记。

2026-12-03 在隔离 Windows Codex `26.1120.6357.0` 上复验一项独立模型域和余额域的服务。真实客户端密钥额度按美元显示。关闭隐私时，首次查询和重连后的显示与当次只读额度响应一致。测试在余额传输边界注入断线并触发宿主离线信号，旧金额随即清除，独立密钥核验仍可用。隐私开启的启动和重连期间采样 20,062 帧，金额写入和显示均为零。六次查询的 Windows Job 累计进程增量均为零，渲染层、诊断输出和 25 份本机日志的凭据扫描匹配数为零。预检使用经核对的公网 DNS 答案，原管理器窗口保留，临时配置已清理。

---

## Windows 进程内模块的选择

带原生能力的构建从 Cargo 的两个 MSVC 目标目录分别读取产物。构建时校验 PE 和策略标记，安装、预览与恢复按当前副本的宿主 PE 选择 `.node`。即使在 ARM64 Windows 上打开 x64 管理器，x64 宿主也只使用 x64 模块，ARM64 宿主只使用 ARM64 模块。未知、混合架构或校验失败时拒绝部署。独立启动器使用系统原生架构。此前记录里的 x64 实测结果保留原平台范围。

Antigravity 在已校验模块内同步读取凭据，每次都复核当前网关、协议和代次，不缓存密钥。失配时保持主窗和自救入口可用，阻止向外发送请求。受支持的宿主位置由配置与实际标记共同决定，编译成功不代表原生菜单或托盘的每个位置都已可用。

## 已实现的品牌与可选入口

构建时通过 `CCA_FLAVOR_CONFIG` 选择发行配置。`branding` 支持 `appName`、`subtitle`、`badgeText`、`footerText`、`themeAccent`（六位十六进制颜色）和 `supportLinks`。管理器从原生端读取公开配置。品牌 Logo 由 `CCA_FLAVOR_LOGO_PATH` 指定，入口图标由 `clientPortal.badgeIconSvgPath` 指定。相对图片路径从发行配置文件所在目录解析。构建器接受静态 SVG 几何图形及最大 512×512 的 PNG，单文件上限 512 KiB。安装包名称、系统窗口标题和安装图标可通过 Tauri 构建配置覆盖。

默认构建的 `clientPortal` 为 `null`，原生程序在编译时排除宿主扩展生成器，管理器不展示入口或创建下载文件。定制构建在导航中展示配置的入口名称。页面列出已启用且有可用动作的客户端和目的主机，只有用户点击「保存入口安装包」才会向系统下载目录写入新文件。重名导出另存为新文件。安装和卸载均由用户在对应宿主中执行，汉化、升级或切换连接不会隐式安装入口。

| 客户端 | 当前交付的入口 | 安装与使用 |
| --- | --- | --- |
| Codex Desktop | 本地插件市场 ZIP 和显式调用的快捷入口技能 | 解压到保留目录，在该目录执行 `codex plugin marketplace add .`，从插件列表选中本地市场并安装。 |
| Claude Desktop | 提供只读快捷入口列表的本地 MCP 提示词扩展 `.mcpb` | 在桌面设置的扩展管理里打开高级设置，选择「安装扩展」并选中导出的包。 |
| Antigravity | 本地插件 ZIP、起始提示和快捷入口技能 | 解压到保留目录，通过 `/plugin install <解压目录>` 安装后，从插件或技能入口打开。当前支持配置的公开网页动作。 |

宿主支持的包结构与安装说明见 [Codex 插件文档](https://developers.openai.com/plugins/build/plugins)、[Claude Desktop 本地扩展文档](https://support.claude.com/en/articles/10949351-getting-started-with-local-mcp-servers-on-claude-desktop) 和 [Antigravity 插件文档](https://antigravity.google/docs/plugins)。

公开网页动作在构建时校验 HTTPS 与精确主机白名单。管理器从原生动作表按 ID 查找目的地；导出的离线包展示生成时核准的静态链接。发行版变更网页地址后，需要重新导出并更新已安装的包。Codex 和 Claude 的「切回官方」链接绑定发行版、入口和目标客户端，接收方重新校验当前配置，再将请求送入 Tab 3。点击链接、查看预览或取消均不写入客户端配置。用户确认后原生端消费一次性票据。若宿主限制自定义协议，用户可从管理器直接进入同一预览流程。Antigravity 当前未实现官方连接槽位。

静态入口基线为 `8841b9a`。构建器校验探针的目标地址，公开静态动作排除 `visibleWhen: "key_invalid"` 项。Windows 与 Ubuntu WSLg Debian 包已通过系统级深链激活。macOS 继续待验。[Linux 安装包验收](../acceptance/linux-m3a-wslg.json)

### 可选的侧栏和状态栏安装包

发行配置可在 `clientPortal.clients.<客户端>` 明确指定 `presentation`。管理器默认选择静态包。配置 `clientPortal.claudeAppMcpUrl` 时，Claude 默认选择远程账户面板，可复制地址或保存连接器说明。默认构建不包含原生生成器。锁定版的原生命令核对目标客户端、可用动作和构建时启用的位置。导出、安装或固定入口均不提交连接变更。

| 目标与配置 | 人工验收路径 | 移除方式 |
| --- | --- | --- |
| Codex Desktop · `sidebar` | 在「安装包类型」选择 Codex 全局侧栏，解压 ZIP，按包内说明添加本地市场并安装插件。需要本地 Node.js 和支持全局入口的桌面版本。 | 卸载该插件并移除同名本地市场。 |
| Claude · `sidebar` | 配置公开账户连接器时，用户在 Claude 填入发行方提供的地址。采用静态服务目录时，发行方可将导出的目录服务部署到 HTTPS 地址。支持统一体验的账户从 Artifacts 打开并固定面板。 | 取消固定，再断开并移除连接器。 |
| Antigravity IDE · `ideStatusBar` | 在 IDE 扩展视图从 VSIX 安装，打开右侧状态栏入口并选择网页动作。若 `defaultOptIn` 为 `false`，先在扩展设置勾选「在右侧状态栏显示本发行版的服务入口」。 | 在扩展视图禁用或卸载。 |

Codex 与 Claude 静态包里的官方切换链接由当前构建生成。用户点击后，管理器重新验证发行版、入口和目标客户端，展示 Tab 3 预览，用户确认后才提交。限制自定义协议的宿主可从管理器走同一预览。Claude 远程账户面板只提供查询。Antigravity IDE 入口提供公开网页动作。[Codex 侧栏元数据](https://developers.openai.com/plugins/build/extensions) · [Claude 侧栏的远程连接器与账户要求](https://claude.com/docs/connectors/building/mcp-apps/entry-points) · [VS Code 状态栏 API](https://code.visualstudio.com/api/references/vscode-api#window.createStatusBarItem)

侧栏和 IDE 状态栏的基线为 `674146a`。蓝图中的账号区精确定位按宿主验收。Windows Codex 固定商店构建已验证折叠态顶栏，Antigravity App 已验证收起左栏后的右上角插件菜单，Claude 的折叠位置继续待验。IDE 扩展和独立 Desktop 插件分别安装。存量汉化事务、宿主原包还原、余额和密钥状态分别保留原验收条件。Claude 静态扩展的新旧协议验收见[Windows 本地扩展验收](#windows-本地扩展验收)。


### 侧栏中查看账户状态

| 入口 | 账户状态如何显示 |
| --- | --- |
| Codex 全局侧栏 | 在支持全局入口的桌面版中打开本地插件。启用了状态探针且匹配的管理器正在运行时，打开的面板直接显示当前官方、实时余额、L1 回退或已确认密钥无效状态。侧栏图标上的数字和账号区精确位置仍待宿主支持。 |
| Claude 固定侧栏 | 发行方可提供远程账户面板，用户经 Claude 授权后在面板内查询。已验收的本地 MCPB 和远程静态目录使用各自的安装路径，状态入口打开本机 Claude Desktop 状态页。 |

Codex 的账户读取工具只对插件界面可见，金额与状态仅通过工具结果的 `_meta` 传给该界面。公共 HTML 和工具目录可缓存，账户读取结果不进入会话正文或公共缓存。管理器隐私模式遮蔽金额和低余额提示。确认密钥无效时，侧栏可引导用户前往管理器，由管理器复核后提供官网。连接不可用时保留公开网页操作和只读管理器链接。[OpenAI 全局入口](https://developers.openai.com/plugins/build/extensions) · [OpenAI 工具可见性与结果](https://developers.openai.com/plugins/reference) · [Claude 远程侧栏条件](https://claude.com/docs/connectors/building/mcp-apps/entry-points)

本机通道的授权边界是操作系统用户。Windows 使用拒绝远程连接的命名管道，Unix 使用仅当前用户可访问的套接字目录。本机配对文件保存临时随机值，管道名绑定发行版和入口，每次读请求与对应响应分别使用 HMAC 认证，并绑定本次请求的随机数。文件中没有服务商凭据或余额。正式支持的读取只返回显示所需的模式、可选金额及布尔标志。隐私心跳不读钥匙串，也不发起服务商请求。面板失焦时清空个人状态，重新获焦后重新读取；若首次打开时焦点仍在宿主，可点「查看本机状态」。

### 原生菜单、托盘与 Desktop 状态栏

| 目标 | 当前实现与验收范围 |
| --- | --- |
| Codex、Claude 的 macOS 应用菜单 → 服务 | 在相应客户端设置 `injectNativeMenu: true` 可单独导出 `macServicesMenu`。ZIP 含一个限定到该客户端 bundle ID 的无输入快速操作。用户将其安装到 `~/Library/Services/` 后从应用的「服务」菜单打开切回官方预览。卸载时移走对应的 `.workflow`。Mac 上的实际显示、协议派发和移除待实测。[Apple Services 配置](https://developer.apple.com/library/archive/documentation/General/Reference/InfoPlistKeyReference/Articles/CocoaKeys.html) |
| Codex Windows 应用菜单 | 定制构建启用原侧栏并请求菜单后，受版本门控的 `26.1123.13983.0` 便携副本从宿主自己的「视图」菜单打开账户面板。 |
| Claude 的 Windows 应用菜单和现有托盘 | 发行配置可记录位置请求。`18.35363.0` 原生应用菜单未显示账户直达项，原包现有托盘提供宿主启动相关命令。接入账户入口仍需宿主注册能力。[Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json) |
| 独立 Antigravity Desktop 的底部状态栏 | Windows 2.37.0 的公开插件入口提供面板和 Plugins 全页。此次核对未找到底部状态栏注册接口，保留为待接入。Antigravity IDE 的 `ideStatusBar` 包独立验收。[官方入口位置](https://antigravity.google/docs/mcp-apps#where-mcp-apps-appear) · [插件 schema](https://antigravity.google/schemas/v1/plugin.json) |

汉化编排可以复用安装根加锁、原始字节备份、事务提交和恢复。注册菜单还需要宿主提供能够定位或创建菜单项的接口。当前 macOS 服务由系统发现，安装位置在宿主程序包之外；入口包导出与汉化事务保持独立。切换连接始终由管理器核对发行版、入口与客户端，并在预览后消费一次性确认票据。

Claude Desktop 的 macOS 自动发现覆盖 `/Applications` 和 `~/Applications`。CCA 用 `Info.plist` 中的 `com.anthropic.claudefordesktop` 校验产品身份。两处都有合法包时，优先选择含 ASAR 的安装，条件相同时保留系统目录优先。写入前还须通过代码签名校验。[Claude 官方安装位置](https://support.claude.com/en/articles/12611117-deploy-claude-desktop-for-macos)

### 余额与密钥状态

在定制构建的服务商入口选择 Codex Desktop 或 Claude Desktop。启用 `liveBalance` 或 `keyValidation` 后，页面首次打开、窗口重新获焦或用户手动刷新时，原生端查询当前线路。Codex 与 Claude 的静态入口可提供「在管理器查看余额与密钥状态」链接，链接绑定发行版、入口和客户端。macOS「服务」菜单可打开切回官方的预览。Antigravity App 在静态目录之外可选用 Plugins 账户面板，Claude 可选用远程账户面板。

| 原生端取得的证据 | 管理器的显示与后续行为 |
| --- | --- |
| 当前处于官方槽位 | 显示官方订阅，跳过服务商网络请求。 |
| 余额端点返回有效人民币金额 | 显示 L2 余额，金额低于发行配置的阈值时显示提醒。隐私模式隐藏金额及低额提示。 |
| 超时、限流、5xx、重定向、登录页、错误 JSON、未知货币或不可读的凭据库 | 回退到 L1 的查余额、充值等已配置网页入口。官网条件动作保持隐藏。瞬时失败按 60、120、240、300 秒退避，自动查询同时尊重发行配置的冷却期。 |
| 余额端点返回 404、405、501 | 本次管理器会话暂停该客户端的余额探测。有同源的独立验密钥端点时继续核验。 |
| 余额端点返回 401、403 | 有可用的独立探针时复核。独立核验成功则保留 L1 并暂停当前凭据的余额探测；仅有账务拒绝或复核结果不确定时保留 L1。 |
| 已确认受管线路的本地密钥缺失，或独立探针返回可识别的密钥失效错误 | 显示配置的官网入口，停止自动网络重试。用户可手动重新检测。密钥或槽位变化后重新判定，打开官网时原生端再次核对当前身份。 |

凭据只用于当前管理器登记的提供商线路。工作台比较实际使用的配置与凭据槽，分别按 HTTPS 源（含端口）授权每个编译期探针。未启用探针时跳过读取。失去绑定、切换中、外部替换为未经登记的密钥或钥匙串不可读时保留 L1。网络请求在连接锁外执行；第二次 GET 前和发布结果前都重新读取身份，过期响应被丢弃。

余额端点接受 `{"balance":12.34,"currency":"CNY"}` 或相同字段位于 `data` 对象内的响应。验密钥端点使用非空的模型列表，如 `{"data":[{"id":"example-model"}]}`。管理器和轻量状态页的独立探针按状态码和明确的 JSON 密钥错误码判断失效。两条探针都使用带 Bearer 头的只读 GET，限公网 HTTPS、禁止重定向、总超时 15 秒、响应体上限 1 MiB。探针返回有限状态和数值，界面、即时日志与审计导出均不接收上游响应体、认证头或密钥指纹。服务商首页的 URL 只留在原生策略中，离线包与公开配置均排除该动作。

### Windows 人工验收版

2026-12-05 更新的根目录人工验收 EXE 使用三端合成发行配置，包含 New API、Sub2API 只读额度和 Codex 原侧栏独立核验修复。Windows x64 本地未签名构建为 21,819,904 字节，SHA-256 为 `603e20d2e3ac0cdc0416586ac99842e530a2d610ec1d86f9e55f1e720735f521`。隔离 WebView2 实际导出 Codex 兼容包、Claude 连接器、Antigravity App 插件和 IDE VSIX。取消 Codex 原侧栏预览后三份目标文件摘要一致，导出期间 WebView2 外部请求为零。实际导出的 Codex 侧栏页面通过七项 Chromium 鼠标与焦点回归。另用省略余额端点的独立发行配置验收安装策略。[Windows 本机收尾记录](../acceptance/windows-m3a-closeout.json)

Windows 轻量状态页使用独立的临时配置目录。窗口销毁时先释放该页的单实例锁，用户可以立即重新打开。旧进程继续处理 WebView2 消息，收到 [`BrowserProcessExited`](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2environment5#add_browserprocessexited) 后才清理自己的目录。高负载时，窗口关闭和浏览器子进程全部退出可能相隔数十秒。监听失败或等待 45 秒后仍未确认释放，进程会记录错误并保留目录，避免误删仍在使用的文件。

原生窗口回归覆盖读取状态、取消预览、确认切回官方和切至保存的线路。每个子进程使用独立的临时目录和单实例标识，父测试在子进程退出后检查配置目录已删除。核验窗口另外通过本地回环服务并发显示两项可取消任务，确保只有选中的请求被取消。

前一版 Windows x64 人工验收 EXE 为 21,782,528 字节，SHA-256 为 `d6cd1c5a198d63114eafe2db943ca7bc303a95749f278620dbc0a9232180ab8a`，包含轻量状态页关闭修复。此前的 21,746,176 字节构建 SHA-256 为 `9914cff14bbf7056e9974d6606dd0546f1430a83b2fc8e68116ea39afef4c117`，包含 Antigravity App `2.38.0` 的面板入口和线路边界说明。更早一版的同体积产物 SHA-256 为 `2d715eb263ece925fb12bd72614b36a07d9d74db0ec1af6ff6f46db8e207175c`。[Windows 本机收尾记录](../acceptance/windows-m3a-closeout.json)

2026-12-04 的前一版人工验收 EXE 已包含 Claude 3P 的会话固定、返回和重启后重新打开面板的说明。Windows x64 本地未签名构建为 21,735,936 字节，SHA-256 为 `3ecb5ef3347e03066d25c5104fe9ec725989b9fd5518e12e934325a5feb54761`。隔离 WebView2 已核对页面和实际导出的连接器 ZIP，标准版继续使用 Artifacts。导出时 WebView2 无外部请求。Codex 原侧栏预览与取消、Codex 兼容 ZIP、Antigravity App 插件导出与 IDE 入口选择一并复验。[Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json)

前一版 Windows x64 人工验收 EXE 接入 Codex 原侧栏的一次配置导航，构建为 21,735,936 字节，SHA-256 为 `518a7e18dcef8d049386b970222b7e4dcab538fda847ef1e37d690154cd59af4`。真实 WebView2 默认显示原侧栏方式，点击后定位 Codex 卡片。对隔离登记的 `26.1123.13983.0` 便携副本通过原生 IPC 打开预览，隐私开启时目标路径保持隐藏。取消后，启动器、`app.asar` 和 `webview.asar` 的 SHA-256 与原始副本一致。前端 120 项、Node 30 项及真实 Chromium DOM 8 组回归通过。同一 EXE 复验了 Antigravity App 与 IDE 的入口选择和 Claude 3P 说明，并实际导出了 App 插件和 Claude 连接器说明。

本轮 Rust 工作区回归通过 434 项，定制构建桌面通过 112 项。默认构建与定制构建均通过工作区全目标严格 Clippy。依赖 ACL 和命名管道的用例在正常 Windows 用户临时目录复验通过。

先前的入口与导出验收 EXE 为 Windows x64 本地未签名构建，大小为 21,735,936 字节，SHA-256 为 `d2d90f8fb60cfa56427e3cb22257a918dbe3ea84cecfabb3c87b5e1728cec8e1`。独立 Cargo 构建目录离线重编通过，前端 114 项回归通过。该历史产物与当时隔离验收启动的 EXE 逐字节一致。

真实 WebView2 从该 EXE 加载生产前端。Antigravity 默认显示 App 插件和「安装到 Antigravity App」，选择 IDE 状态栏后切换到对应说明。Claude 默认显示账户面板，隐私开启时遮住地址，可展开第三方 API（3P）的 Streamable HTTP 接入步骤。通过实际窗口导出两份 ZIP，在隔离下载目录核对了 Antigravity 的 `account_status` 工具和面板参考代码，以及 Claude 的 `managed-mcp-server.json` 配置条目。测试连接器使用 `portal.example` 占位域名，验收覆盖管理器界面和导出。两端的后续宿主验收分别记录。[Antigravity App 原生安装验收](../acceptance/antigravity-app-windows-plugin.json) · [Windows Claude 3P 公网验收](../acceptance/windows-claude-3p-https.json)

保留当前窗口。下次正常退出管理器后，可从仓库根目录运行 `CCA-App-Manager-M3A-Acceptance.exe`。窗口内显示 **Fixture Studio**。进入 **Fixture Portal**，选择目标客户端和安装包类型，点击「保存入口安装包」后在系统下载目录取包。复核菜单包时，分别选择 Codex Desktop 和 Claude Desktop 的「macOS『服务』菜单」。在 Windows 可检查 ZIP 和安装说明；在 Mac 安装后，从对应应用的「服务」菜单打开预览并取消，再移走工作流确认菜单消失。示例发行版使用公开测试域名。Claude 的 HTTPS 连接器需要另行部署。直接运行此 EXE 时，可在管理器内点击「切回官方订阅」，查看 Tab 3 预览后取消。在官方槽位且已有保存线路时，也可点击「切至已保存的 API 线路」，核对目标后取消。若要从宿主点击同一链接，请先确认系统的 `cca://` 协议处理程序指向匹配的发行版。点击「确认切换」会写入所选客户端的实际配置。

验收管理器状态页时，在 **Fixture Portal** 选择 Codex Desktop 或 Claude Desktop，观察当前状态，再点「刷新状态」。测试版使用示例域名；它可验证官方槽位、L1 网页回退、隐私开关与宿主入口导航。为自己的服务商配置 `allowedPortalHosts`、`liveBalance.endpointUrl` 和 `keyValidation.endpointUrl` 重新构建后，可在受管的同源 API 线路上验收真实余额和独立鉴权结果。自动化回归使用隔离凭据与本地受控响应覆盖这两种结果。

验收 Codex 一次配置时，在 **Fixture Portal** 选择 Codex Desktop，再点「前往设置 Codex 原侧栏」。原生预览应显示受管便携副本的版本。核对后可取消，正式安装需要另点「确认安装」。如果要复验兼容包，在「入口方式」选择「Codex 全局侧栏（兼容包）」，导出并覆盖解压到已注册的市场目录，执行 `codex plugin add <插件名>@<市场名> --json`，再重新打开 Fixture Portal。导出包 README 中的侧栏名称同时用作插件名和市场名。管理器 EXE 与已安装的兼容包需要分别更新。若原面板仍显示旧版，先离开 Fixture Portal，在 Codex「插件」的已安装列表停用再启用该插件，然后从左侧重新打开。可通过「切回官方订阅」按钮下的版本号核对面板实际加载的资源。Claude 侧栏点击状态链接后应进入本机 Claude Desktop 状态页。真实服务商金额需使用与受管线路同源、由发行方配置的余额端点。

### 隐私模式持久化与侧栏重连

管理器无论使用哪种构建配置，都从当前用户的管理器状态目录读取同一项隐私偏好。管理器启动或界面重载时先遮住金额与低余额提示，读到已保存的关闭选择后才允许显示。旧版没有保存这项选择，因此首次升级与全新安装均默认隐藏。用户显式开启或关闭都会保存，关闭须等原生写入成功才可显示金额。读取损坏或保存失败时，当前进程保持遮罩并提示重试。遇到「隐私设置尚未保存」时，应在退出前确认重试成功；下次启动只能恢复最后一次成功写入的选择。读取失败也可以选择「保存为开启」恢复设置。

Codex 侧栏 0.1.1 首次打开、重新获焦或断连恢复后，先向当前管理器确认隐私状态，再读取账户。收到金额后，面板要再发起一次隐私查询，并收到同一管理器会话允许显示的有效回复，才同时呈现金额和低余额提示。失焦、检测到断连或管理器会话更换时，面板清除旧状态。若断连未触发事件，已有金额在 3.5 秒隐私有效期届满后的下一次每秒检查中收起。延迟到达的旧会话回复不能恢复旧金额。隐私心跳全程无需请求服务商。

原生回归在隔离状态目录中重新加载偏好，检查默认值、两种已保存选择及读写错误。管理器界面回归逐次检查渲染，覆盖设置加载、保存、重载与失败恢复。导出侧栏的交互回归控制账户与隐私回复顺序，覆盖启动、断连重连、管理器会话更换及过期回复。金额和低额提示使用受控 L2 响应验证。

Windows x64 本轮验收用两个新进程分别恢复已保存的开启与关闭选择。两者在读取偏好前返回的签名账户响应都隐藏金额。正式 IPC 导出的 8 个宿主包中仅 Codex 侧栏 ZIP 更新，SHA-256 为 `b26f5d9a67e41377849b4fdc7a3aedfb0a45b096f49088f7a17d5c59575477a2`。隔离 Edge 的 21 项检查全部通过。隐私开启的首次加载、断连、重新配对和旧金额迟到期间，页面写入金额或低额提示的次数为零；明确关闭后能显示测试金额。

Rust 工作区 394 项、锁定版专项 72 项通过，另行执行的 3 项真实宿主安装回归与 1 项系统凭据库回归通过。前端 Node 8 项、React 84 项、Antigravity Edge DOM 7 组及两种构建配置的全工作区严格 Clippy 均通过。根目录 `CCA-App-Manager-M3A-Acceptance.exe` 为 18,637,312 字节，SHA-256 为 `4710240d0c07752ce7deee692e0d057a068ec2c6d112137f7a85dab7d880bea0`。同版 NSIS 安装包 SHA-256 为 `2f162f414a99e4a995fb04ddff04b9ef6494ae21af55b126c1ff5cad2e96a8ad`，解包核对的管理器与根目录 EXE 逐字节一致。两份产物均为本地未签名构建。

**该版本当时安排的人工复验**

1. 本轮保留已开着隐私模式的旧版管理器窗口。等下次正常退出后，使用与新版匹配的安装版及其持久 `cca://` 关联，从实际导出包打开只读状态链接，核对冷启动的是安装目录中的管理器，且选中链接指定的客户端。首次升级应保持隐藏。
2. 在新版管理器中保存「开启」，保持已更新的 Codex 面板打开。依次观察管理器正常退出后的回退、重开后读取状态及手动刷新。有受管 L2 余额时，金额和低额提示在整个重连过程中都应保持隐藏。再显式关闭隐私，确认读取后金额可显示，并检查下次启动仍能恢复关闭选择。官方订阅可验证槽位与断连提示；金额与低额提示须在有余额的受管线路核对。
3. 当时待现场实测的范围包括安装版持久关联冷启动、Windows 真实 Codex 面板的 L2 金额与隐私遮罩、真实服务商账务与独立鉴权、Claude 远程侧栏点击及 macOS/Linux 系统激活。

### Windows 真实宿主验收

**侧栏 0.1.1 实装复验（基线 `4cf38da`）。** 在当前 Windows 用户已注册的本地市场原位升级后，Codex CLI 列出 0.1.1 已启用。市场中的 13 个文件和已安装缓存中的 11 个文件均与正式 ZIP 逐字节一致。宿主在线时，Windows 保留了 0.1.0 的空缓存目录。Codex App Server 读取的 9,074 字节页面与新版一致。该插件通过同一次配对读到了「官方订阅」和「隐私已开启」。

从已安装页面取出「在管理器查看余额与密钥状态」按钮绑定的只读链接，经 Windows 派发给运行中的便携管理器。原窗口从「汉化与备份管理」切到 Fixture Portal，目标客户端显示 Codex Desktop，页面显示「当前使用官方订阅」，隐私仍开启。系统热转发通过后，将原窗口切回「汉化与备份管理」作为真实侧栏点击的起点。

用户在 0.1.1 真实侧栏看到了「当前使用官方订阅」，并确认已点击管理器入口。点击后复核同一便携窗口，仍选中「① 汉化与备份管理」，可见「创建便携副本」，隐私模式开启。**侧栏官方订阅显示已签收；从真实侧栏打开 Codex Desktop 状态页本次未通过。** 安装版持久关联冷启动、真实服务商 L2 与跨平台宿主继续待验。

**0.1.2 的 Windows 状态页入口。** 0.1.1 将 `cca://portal` 交给 `ui/open-link`。实装 Codex Desktop `26.1120.6357.0` 的 MCP App 外链处理器在派发前检查协议，只接受 `https`、`codex` 和 `codex-dev`。输入 `cca:` 会在交给 Windows 前返回。该结论来自此版本的处理逻辑、已安装插件页面和同一链接的 Windows 热转发对照；当次点击的 RPC 回包未被捕获。[MCP Apps 外链请求](https://apps.extensions.modelcontextprotocol.io/api/classes/app.App.html#openlink)

0.1.2 的状态页按钮调用本地插件声明的 `open_codex_status_page`。工具只对插件界面可见，参数为空。它先确认导出的发行版、入口及动作匹配，再通过已有配对向正在运行的管理器验证一次签名心跳，最后用 Windows 已登记的协议打开固定的 Codex 只读状态页。首次加载、账户刷新和隐私心跳均不会触发导航。工具失败时保留提示，超时后由用户查看管理器窗口。验收从原管理器首页开始，点击真实侧栏后须在同一窗口看到 Fixture Portal、已选中的 Codex Desktop 及相应账户状态。工具回执仅代表已请求 Windows 派发。[本地桌面插件](https://developers.openai.com/plugins/deploy/desktop-only) · [插件工具可见性](https://developers.openai.com/plugins/reference)

**0.1.3 修复面板刚获得焦点时丢失点击。** 用 Windows Edge 加载 0.1.2 正式导出的页面时，在 12 次初次聚焦或再次聚焦的点击中，有 5 次按下时命中状态页按钮、松开时命中容器，页面没有发出工具请求。焦点变化会先隐藏账户控件，稍后收到隐私心跳才显示刷新按钮。0.1.3 将状态页入口放在动态账户内容之前，窄面板上的文字换行和控件显隐不会再把入口移出鼠标落点。0.1.3 侧栏的「切回官方订阅」仍依赖宿主支持自定义协议；当前 Windows Codex 可在管理器「接口配置」页执行预览和确认。

2026-11-29，原位安装的 0.1.3 侧栏 ZIP SHA-256 为 `ac90e19b4dc1e9a18760db5b6039c687a35b895bbaeb2f043763f82e1d79a750`。使用当前用户配置启动的 Codex App Server 已发现新版工具，返回的页面与安装缓存逐字节一致。实装插件读到了原管理器的官方订阅和已开启的隐私模式。Windows Edge 正式回归用真实指针分别覆盖首次聚焦、窄面板重聚焦后的长余额文案、失效密钥和条件入口。每次按下、松开和点击均命中同一个按钮，只发出一个工具请求。用户随后在已安装的 0.1.3 真实侧栏点击「在管理器查看余额与密钥状态」。点击前原窗口停在「汉化与备份管理」，点击后只读核对同一窗口，已进入 Fixture Portal，目标客户端为 Codex Desktop，服务商状态显示「当前使用官方订阅」，隐私模式仍开启。**Windows 真实 Codex 侧栏打开已运行管理器的 Codex Desktop 状态页已签收。**

本轮 Rust 工作区通过 395 项，锁定版专项通过 73 项。另行执行的 3 项真实 CLI 测试、Windows Edge 指针专项、前端 92 项及默认构建与锁定构建严格 Clippy 均通过。已生成可导出 0.1.3 的锁定版管理器；现场继续使用原窗口。安装版持久协议关联的冷启动留待正常退出后实测，真实服务商 L2 与跨平台宿主继续待验。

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

2026-12-03 从管理器未运行的状态，经当前用户既有持久协议关联派发导出包中的 Codex 只读状态链接。Windows 启动安装目录中与 `3893e36` 安装包同摘要的 EXE。新窗口直接打开 Fixture Portal，目标客户端为 Codex Desktop，显示「当前使用官方订阅」。复验期间未修改关联。[安装版冷启动记录](../acceptance/windows-installed-portal-cold-start.json)

该历史基线 `3893e36` 的 Windows x64 根目录人工验收 EXE 为 18,635,776 字节，SHA-256 为 `171bc3cad6724744635577486e8f7dd63dafe41ac59b9da265b7cc9b8f8b413b`，本地构建未签名。已核对当时根目录和 Release 文件的完整哈希，前端资源、账户策略与宿主模板也已和当时签收的侧栏版本逐项比对。从该版窗口重新导出的 Codex ZIP（13,579 字节）及 Claude ZIP（6,585 字节）均与上述实测下载包逐字节相同。macOS 和 Linux 系统激活与宿主显示继续待实测。

`3893e36` 的全量回归在 Windows x64 通过。Rust 工作区 391 项，锁定配置另 69 项，实际宿主安装与 Windows 凭据库另 4 项。两种配置均通过全目标严格 Clippy，`cargo fmt --all -- --check` 通过。前端生产构建、Node 8 项、React 80 项、Edge DOM 7 组和侧栏交互 15 项均通过。历史差分回放覆盖 Claude/Codex 102 个原例和 114 个扩展例、M2.1 门控 34+7 项，以及 Antigravity 内存与磁盘各 326 项，与签收基线一致。

#### 0.1.5 侧栏切回官方订阅

请先核对按钮下方显示「在管理器中预览，确认后切换 · Codex 侧栏 0.1.5」。0.1.4 在 210 像素宽的面板里出现过指针按下后滚动条挤窄按钮、松开时丢失点击的问题。0.1.5 为滚动条预留空间，两个本机导航按钮均已通过窄面板右缘的真实指针回归。

在 Codex 侧栏点击「切回官方订阅」时，插件调用 `open_codex_official_preview`。该工具仅对插件界面可见，参数为空，目标由发行版和已启用的操作固定。工具验证本机管理器的配对心跳，再由系统派发预览请求。关闭余额展示的发行版也可单独启用此入口。管理器默认不导出该插件。

新版管理器在「接口配置」页为通过发行版校验的 Codex 官方入口自动展示变更明细。普通导入仍按原流程发起预览。只有在管理器点「确认切换」才会提交，取消或被新请求取代的预览不能继续提交。若打开的是升级前已在运行的管理器，面板点击会将同一窗口切到「外部连接请求」，在该窗口点「预览变更」即可查看明细。

Windows 已原位安装 0.1.5。Codex 市场和缓存与正式导出包逐文件一致，ZIP 的 SHA-256 为 `21ad464dbdee8ca4f476aa212d87ed1eebf6433e6c9bfb9f8f15619dc4b17508`。新启动的官方 App Server 已读回带版本提示的页面。该次预览签收使用的根目录人工验收 EXE 的 SHA-256 为 `e179e3a6608357ed8093ec6a3cc01777e05fc7495c825a5a9ed1cd594f2f5c30`。替换后保留的原窗口停在 Codex Desktop 官方订阅状态页，隐私模式开启。

2026-11-29，用户点击真实 Codex 侧栏的「切回官方订阅」后，同一窗口进入「接口配置」，显示「外部连接请求」和「Codex Desktop / CLI · 官方订阅」。在这个升级前已运行的窗口点「预览变更」后，页面显示「官方订阅 → 官方订阅」「配置文件无需改动」，并提供「确认切换」和「取消预览」。现场停在预览，隐私模式仍开启。**Windows 真实 Codex 侧栏唤起原管理器的官方订阅预览已签收。**

Rust 工作区 397 项、锁定版专项 75 项、前端 94 项及两种构建配置的严格 Clippy 均通过，另行执行的 3 项真实 CLI 测试和 Edge 指针回归通过。隔离 Tauri IPC 验证打开和取消预览时第三方配置及凭据文件逐字节一致；提交需要有效的当前预览凭据。生产前端在隔离 Edge 中自动显示变更明细，取消后仍为第三方槽位，点击「确认切换」后才发出一次确认请求。

#### 恢复期间的预览失效

管理器正在恢复上次切换时，「可以切回官方」可能在面板显示期间发生变化。刷新状态或重新聚焦发现这项资格撤回后，管理器关闭已发起的外部预览，释放旧票据，并提示重新打开链接。迟到的预览结果也会释放，只能用新请求的票据确认。管理器内手动打开的预览同样失效，资格恢复后可重新预览。初次打开时尚无资格、还未发起预览的请求可等待首次获准。

Windows 已通过 4 项新增前端回归，覆盖已展示预览、迟到回执、管理器手动入口和初次资格判定。生产前端在隔离 Edge 中复验时，旧请求关闭，新请求在显式确认前提交次数为零。锁定版原生 IPC 另验证迟到的旧票据清理不会撤销新票据。Rust 工作区 397 项、锁定版专项 75 项和前端 98 项通过，默认构建及锁定构建严格 Clippy 通过。该次恢复修复的人工验收 EXE 的 SHA-256 为 `aedcc2206ba52fc8eb65de0a74db9f9f08a69e56be8cbc10b91ccb06d10415f9`。安装的侧栏插件沿用 0.1.5。

### 预览切到已保存的 API 线路

定制发行版可在 `clientPortal.actions` 的 `manager_deep_link` 中显式增加 `switch_saved_provider`，`route` 为 `switch-mode`。管理器和 Codex、Claude 的入口使用当前发行版、入口和客户端绑定的链接。链接不携带接口地址、密钥或确认票据。用户打开入口后，Tab 3 读取当前槽位，只在官方槽位、有已保存线路且没有待恢复事务时请求预览。原生端复核线路授权，确认时重新核对文件、凭据与历史。显式确认后才切换。缺少线路时可在接口配置中添加；取消或预览失效后，需要重新取得票据。

Codex 侧栏 0.1.6 通过已配对的本机管理器请求预览。静态目录和侧栏列出发行版启用的操作，实际能否切换由管理器判定。蓝图中按实时槽位只展示当前可用方向的宿主界面仍待验收。启用新动作的 Claude 静态扩展为 0.1.2，原 0.1.1 包继续单独验证。Antigravity 入口与 macOS「服务」菜单保留原范围。

从 Windows 锁定发行版的 Tauri 命令实际导出八份包。相较于基线 `181e8dc`，变化的是 Codex 和 Claude 的两份静态包及两份侧栏包。两份 macOS「服务」菜单包和两个 Antigravity 包逐字节一致。在 Windows Edge 加载导出的 Codex 面板时，180 和 210 像素宽度下点击新入口均只发出一次无参数工具调用。生产管理器前端用隔离 IPC 复验了旧票据失效和迟到回执，确认前提交为零，用户确认后新票据提交一次。

Windows 本地的已保存线路切换通过隔离验收。原生 IPC 覆盖了实际导出链接、取消、票据过期、锁定版拒绝未授权线路，以及目标主机无法安全展示时拒绝签发票据。全量 Rust 工作区 399 项、锁定版 80 项、前端 105 项和真实 Edge DOM 7 组通过，默认构建和锁定构建全目标严格 Clippy 通过。根目录 Windows 人工验收 EXE 为 18,699,776 字节，SHA-256 为 `ae5893ecbf87f0438206949fe0f489692195703622a996ae7d4747f4e0982793`。真实 Codex 宿主中 0.1.6 反向按钮的原位点击留待实测。

### Windows 本地扩展验收

**Claude 本地扩展 0.1.1。** 旧包在 MCP 2026-07-28 的服务发现和提示词列表响应中遗漏了缓存字段。新版为这两份公开、固定的目录返回 `ttlMs: 60000` 和 `cacheScope: "public"`。读取提示词正文、错误响应和旧协议响应均保留各自的格式。用户仍通过 `cca-portal` 读取发行版的公开链接。[MCP 缓存规范](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/caching)

Windows 锁定版经 Tauri 实际导出的八份包中，只有 Claude 本地扩展发生变化。该包为 2,409 字节，SHA-256 为 `183cae2ceb821396a565c0327413b8ad0a920e7d83a9b7384c821283a8431969`。官方 MCPB CLI 2.1.2 成功解包并校验清单。官方 MCP SDK 1.32.2 在含中文和空格的隔离目录调用系统 Node，读取到的提示词与清单逐字一致。另用实际扩展进程验证新版和四个旧协议、同一进程内新旧请求交错、重复握手以及未知工具和额外参数的拒绝。**Windows 本地扩展包与协议兼容已签收。** Claude Desktop 界面内的进度见[现场验收](#windows-claude-desktop-现场验收)，远程侧栏另需部署 HTTPS 连接器。[官方 MCPB 工具](https://github.com/modelcontextprotocol/mcpb/blob/main/CLI.md)

**Windows 编辑器状态栏。** 从锁定发行版导出的 VSIX 在 Microsoft VS Code 1.148.0 的隔离配置中启动后，右下角显示「Fixture Portal」。实际点击后，菜单只列出清单中的公开项「Account / accounts.example.org」。按 Esc 返回编辑器，未访问该地址。在同一窗口关闭扩展的状态栏设置，入口立即消失，重新启用后立即恢复。卸载并重开隔离配置后，扩展列表为空，状态栏入口已移除。安装与卸载前后 3,303 个宿主文件逐字节一致。**Windows VS Code 兼容宿主的状态栏交互已签收。** 本机登记的是独立 Antigravity Desktop 2.36.0，Antigravity IDE 原宿主的显示与交互仍待实测。独立 Desktop 底部状态栏仍待可用的宿主接口。

2026-12-04，Windows Antigravity IDE `2.9.0` 的原宿主状态栏已通过。使用已核签安装包解出的原版 IDE 和一次性配置，实际点击右下角入口后打开公开服务菜单。按 Esc 关闭菜单，开关设置即时隐藏和恢复入口。卸载后重开同一隔离环境，入口消失。隔离安装和卸载前后比对的 40,591 个宿主文件逐字节一致。[Windows 本机收尾验收](../acceptance/windows-m3a-closeout.json)

本轮 Windows x64 回归通过 Rust 工作区 397 项、锁定版专项 75 项、前端 98 项及真实 Edge DOM 7 组。默认构建和锁定构建均通过全工作区、全目标严格 Clippy。实际 Windows 凭据库、Codex CLI、编辑器安装卸载和 Edge 指针回归均通过。历史差分回放的 JS 操作键与菜单、41 个 Codex 门控用例、326 个 Antigravity 用例的内存和磁盘结果均与签收基线一致。根目录人工验收 EXE 为 18,663,936 字节，SHA-256 为 `2ac12702fa63c070d5a1ee1bc3ddbe18426d84dfbfd8c5b4a949396a87fb7ab6`。已核对内嵌前端和扩展模板，保留运行中的管理器。安装版持久关联的首次冷启动、真实服务商 L2 和跨平台宿主仍待实测。

#### Windows Claude Desktop 现场验收

Windows MSIX 版 Claude Desktop 6.28899.6.0 使用管理器实际导出的 `Fixture Portal` 0.1.1。基线 `181e8dc` 重新导出的八份包与上次验收逐字节一致。该机没有为 `.mcpb` 注册文件关联，手动选包从 Claude 的「设置 → 桌面应用 → 扩展管理 → 高级设置 → 安装扩展」进入。[Claude 本地扩展安装说明](https://support.claude.com/en/articles/10949351-getting-started-with-local-mcp-servers-on-claude-desktop)

2026-11-30 已启动实际 Claude Desktop，窗口显示「Claude for Windows／开始使用」，实际点击本机菜单「文件 → 设置」后仍停在欢迎页，未出现单独的设置窗口。该次停在登录前。

2026-12-02 使用已登录的 Windows Claude Desktop 18.19841.1 实测。扩展列表最初为空。在高级设置选择原始 0.1.1 导出包后，安装预览正确识别 Fixture Portal、版本 0.1.1、提示词 `cca-portal` 和三项入口，显示 `All requirements met`。用户确认安装后，宿主显示 `Enabled`，本地 MCP 服务显示 `Running`。从宿主列出的安装目录核对了 `manifest.json` 和 `server/index.cjs`，两份文件的 SHA-256 分别与正式导出包内的文件一致。

在空白新聊天中选择「+ → Plugins → Add from Fixture Portal → Cca-portal」，宿主把 `cca-portal_text` 加入草稿。其正文在归一化界面空白后与包清单一致，三个原始地址逐一匹配，分别为账户网页、切回官方订阅和 Claude 本机状态页。扩展专属日志中 `prompts/get` 从 0 次增至 1 次。检查后已移除草稿附件，未发送聊天消息。**0.1.1 在 Windows 真实宿主的安装、调用和卸载均已通过。** 用户确认后，在 Claude 自带的卸载框中移除 Fixture Portal。扩展设置显示 `No extensions installed`，本地 MCP 服务显示 `No servers added`。重新展开空白聊天的「+ → Plugins」，可见 `Manage plugins`，原先的 `Add from Fixture Portal` 和 `Cca-portal` 已消失。扩展父目录仍存在，先前核对过文件摘要的安装目录已移除。

同一份 0.1.1 导出包另在 Windows 隔离子进程中通过 stdio 验证。禁用外部网络、管理器管道及包外配置读取后，新旧两版 MCP 协议均能列出 `cca-portal`，正文和清单逐字相符。三个链接中，公开账户网页可直接交给浏览器，另两个只是本机状态页和切回官方订阅的动作地址。扩展未提供余额或密钥读取工具。这次进程级验证与上述 Claude 界面验收分别计证。[Windows 验收记录](../acceptance/claude-windows-extension-0.1.1.json)

本轮重新运行了 Rust 工作区 397 项、锁定发行版 75 项、前端 98 项、真实 Edge DOM 7 组及默认构建和锁定构建全目标严格 Clippy，均通过。Windows 根目录人工验收 EXE 由 `181e8dc` 的锁定配置重新构建并原子替换，SHA-256 为 `c6ad4eecd75c8335c4712c3c475e91c99da83dfc7d38c3b38bae20a01e261acd`。

### 本地验收记录

2026-11-29，Windows 上从锁定版的真实 Tauri 导出命令取得全部八份入口包。与 `3e4a740` 逐份比较，只有 Codex 和 Claude 两份侧栏 ZIP 发生变化，另外六份字节一致。Codex ZIP 的 SHA-256 为 `273f3e0f58479ed0ca03f3acfb0e079057101bd53b912d403fcf77f541abb345`，Claude ZIP 为 `1cee42e08e05a3767ed2bcba93e4baf8589f2a7ee67ab8f96d93da5f556d557c`。通过 9 项协议与权限检查和 15 项独立 Edge 面板交互检查。Edge 使用导出页面、本地 stdio、隔离的账户状态及远程连接器回环夹具，外部资源请求为 0。真实 Windows 命名管道另以生产 Node 读取器和 Rust 服务互通，确认查询途中开启隐私也会遮蔽结果。宿主 GUI 的现场位置和真实服务商联调继续待实测。

本次最终回归在 Windows x64 运行。Rust 工作区 390 项通过，锁定版另通过 68 项，两个配置的工作区全目标严格 Clippy 均通过。9 个默认忽略入口中，5 个由父测试拉起，其余 4 项通过了隔离的 Codex CLI、VS Code 安装卸载和 Windows 凭据库实测。前端生产构建、8 项 Node、80 项 React 和 7 组真实 Edge DOM 回归通过。JS 操作键和菜单、Codex 门控及 Antigravity 内存和磁盘入口的历史差分回放与基线一致。

侧栏基线 `245844b` 的历史根目录人工验收 EXE 为 Windows x64 未签名构建，18,635,264 字节，SHA-256 为 `1843917719da25abb025600ae7bb7aac96572ea4272a6e6a05c50dcbebd97088`。根目录与 Release 构建的哈希一致，已校验内嵌前端、锁定发行配置和导出包模板。另行检查默认配置生成的映像，确认原生探针策略为空，且排除了定制宿主模板。隔离 Windows 用户目录和下载目录通过预检。准备启动最终 EXE 时，同一会话的单实例互斥体已由另一个验收版进程持有。测试在创建进程前退出，保留了已有窗口。根 EXE 原生 WebView2、真实管道与宿主面板的整条链路仍待现场验收。

`3e4a740` 余额与密钥状态基线的历史 Windows x64 人工验收 EXE 为 18,468,864 字节，SHA-256 为 `71136fdb2fbf37afd1a5dc5e3f25a78681d03eee3c318b2923b165086ab666ae`。根目录文件与锁定发行配置的 Release 构建逐字节一致，本地构建未签名。示例配置使用公开测试域名，实际服务商的账务和认证响应仍需在对应发行版联调。

2026-11-29，Windows x64 工作区回归通过 381 项，锁定版另通过 59 项。9 个默认忽略入口中，5 个由父测试启动，其余 4 项分别通过真实 Codex CLI、VS Code 和 Windows 凭据库验收。默认构建和锁定构建均通过 `cargo clippy --workspace --all-targets --locked -- -D warnings`。前端生产构建、8 项 Node、77 项 React 和 7 组真实 Edge DOM 回归通过。历史回放中，JS 菜单与操作键、41 个 Codex 门控用例，以及 326 个 Antigravity 用例的内存与磁盘结果均与基线一致。

TLS 回环回归覆盖了余额解析、鉴权、超时、重定向和响应体上限。5 项 Tauri 账户状态命令回归使用隔离凭据与受控探针结果，验证 L2 回退 L1、仅独立核验拒绝或确认本地密钥缺失才显示官网、换线路后丢弃旧结果，以及界面返回值与审计记录的脱敏。另从实际导出的两种侧栏包提取状态链接，验证只读导航和伪造确认拒绝。按默认配置编译的 EXE 中，原生策略为空，公开配置、宿主模板和示例品牌均已核对。

运行 `3e4a740` 版本的 EXE 时，同一 Windows 会话已打开旧版管理器。单实例机制将请求转交给已有窗口，新版原生窗口的现场显示留待关闭旧版后复核。从根 EXE 提取的 HTML、JS、CSS 已在独立 Edge 中通过 7 项显示检查，使用模拟 IPC 响应覆盖两端官方状态、L1、低余额、隐私隐藏、确认密钥无效及恢复后的官网显隐，外部资源请求为 0。包导出与只读状态链接另经真实 Tauri 命令验证。

`c4d19a0` 的 macOS「服务」与配置还原切片用实际 Tauri 命令在临时安装目录中分别运行 Codex、Claude 和 Antigravity 的汉化与还原。对同一输入分别使用默认配置和锁定配置，对比汉化后所有安装文件的 SHA-256，并在还原后与原始目录逐文件比较。测试在第三方槽位已启用时执行，同时检查 Codex 配置、认证文件与测试凭据库。Codex 只编辑 `desktop.localeOverride` 的原文字节，覆盖 CRLF、混合换行、原始引号、末尾无换行和旧版字段撤销记录。

该基线于 2026-11-29 在 Windows x64 运行 Rust 工作区回归，365 项通过，0 项失败。9 个默认忽略入口中，5 个由父测试启动，其余 4 项在本机隔离环境另行通过（Codex CLI 两项、VS Code VSIX 安装卸载、Windows 凭据库）。锁定版额外验证 51 项，包含菜单包导出后通过真实 IPC 预览、拒绝伪造确认和重复确认。默认构建与锁定构建均通过工作区全目标严格 Clippy。前端生产构建、8 项 Node、67 项 React 和 7 组真实 Edge DOM 回归通过。历史差分回放中，JS 操作键与菜单、Codex 门控以及 Antigravity 的内存和磁盘入口选择均与签收基线一致。

`c4d19a0` 基线的历史人工验收 EXE 为 Windows x64 本地未签名构建，18,338,816 字节，SHA-256 为 `71312581d6a9eca3a7702197be68f500310b9673d27f309bff763345fb6b2099`。真实 WebView2 从该 EXE 加载的前端资源与生产构建逐字节相同。在隔离下载目录实际导出八份包，校验两份服务工作流的宿主作用域、固定预览链接及其余六份包的格式与内部条目。另行用默认配置编译 EXE，确认内嵌 `clientPortal: null`，且不含宿主包模板和示例品牌。真实 macOS 服务菜单的安装、点击、协议派发与移除保留待实测。

2026-11-29，侧栏与 IDE 状态栏基线 `674146a` 在 Windows x64 的 Rust 工作区回归通过 355 项，失败 0 项。9 个默认忽略入口中，5 个由父测试拉起，另外 4 个分别通过了真实 Codex CLI 的两次安装卸载、编辑器 VSIX 安装卸载和系统凭据库验收。默认构建、锁定构建各通过 27 项构建策略和 IPC 验证，以及工作区全目标严格 Clippy。前端生产构建、8 项 Node、65 项 React 和 7 组真实 Edge DOM 回归通过。真实 WebView2 从根目录的锁定版 EXE 加载内嵌前端，显示三个包类型。默认配置生成的 EXE 排除了宿主模板和示例品牌。该基线的历史 EXE 为本地无 Authenticode 签名构建，大小为 18,303,488 字节，SHA-256 为 `dc386621fd91392870a781718676e447cb58e9a193b06efbdab2b3b977674cc3`。

- Codex 26.1120.6357.0 在隔离配置完成安装、从实际插件缓存启动 MCP、卸载和移除市场。宿主主程序、`app.asar`、内置 CLI 和解压后的插件源文件逐字节一致。宿主管理的档案缓存及运行痕迹不在此哈希范围。
- Claude 的实际导出包通过本地 HTTP 回环完成新旧协议的目录发现、工具调用、资源读取和版本协商。通过真实 Tauri 指令核对从两份侧栏包取出的官方切换链接，Codex 的配置和 OAuth 在显式确认后恢复。Claude 的链接进入 Desktop 槽位，伪造票据被拒绝。
- 状态栏 VSIX 在 Microsoft VS Code 1.148.0 实际安装、枚举和卸载。安装目录 3,303 个文件共 1,196,210,830 字节，前后逐文件 SHA-256 全部一致。真实 Antigravity IDE 的可见状态栏、Codex 全局侧栏的桌面展示和 Claude 远程连接器的现场固定仍待实测。

2026-11-29 在 Windows x64 签收构建期品牌与可选静态入口切片。默认配置编译的二进制不含宿主扩展模板及定制配置，伪造入口配置或导出路径也不会生成文件。锁定版实编二进制包含预期模板。两种构建分别通过 13 项构建策略、11 项真实连接 IPC 和 2 项 IPC 契约测试。真实 IPC 从已启用的 Codex 第三方槽位开始，核对点击、预览和取消期间的文件字节，再显式确认并验证官方配置与 OAuth 恢复。Claude 的入口另外核对了 Desktop 槽位映射。

Rust 工作区 347 项通过，0 项失败。默认忽略的 7 个入口中，5 个由父测试启动，Windows 系统凭据库和真实 Codex CLI 分别另行通过。默认构建和锁定构建均通过工作区全目标严格 Clippy。前端生产构建、8 项 Node、64 项 React 和 7 组真实 Edge DOM 回归通过。两份实编公开配置在生产前端通过真实 Edge 检查，浏览器用隔离 IPC 验证用户交互，文件写入由原生测试覆盖。历史差分重放与深链基线一致。

Codex CLI 已在隔离配置中完成本地市场注册、插件安装、卸载及市场移除。Claude 包已通过实际 Node stdio 提示词交互，Antigravity 包已验证清单与技能入口。Claude 和 Antigravity 桌面 GUI 的安装、点击和卸载待实测。Windows 与 macOS CI 已加入定制发行版回归，使用[公开测试配置](../../src-tauri/tests/fixtures/portal-locked.json)。

以下为完整里程碑的目标设计。宿主内状态展示、哨兵、主进程钩子和入口精确位置须分别取得对应宿主及版本的验收证据。管理器状态页的验收范围见上文。

## 一、核心设计原则与三维正交解耦

1. **汉化界面 × 登录模式 × 快捷入口三者正交**：
   - 切回官方订阅登录（ChatGPT Plus/Pro、Claude Pro/Max 或 Google Antigravity 官方账号）时，**完整保留已应用的中文汉化界面**，无需卸载汉化。
   - 即使定制发行版启用 `allowCustomEndpoints: false`（仅限制写入第三方中转地址必须在白名单内），引擎层面**强制锁定 `alwaysAllowOfficialSubscription: true`（不可关闭）**，永远放行切回官方订阅登录。
2. **默认不添加快捷入口**
   - 未指定构建配置时，`clientPortal` 为 `null`，三大客户端汉化不注入任何额外菜单、按钮或运行时脚本。
3. **三端共享发行版动作与确认契约**：
   - Rust 按发行版和客户端生成动作。宿主扩展、系统服务和管理器入口复用同一条官方预览路由。未来支持的宿主内渲染位置可复用独立的 `portal-runtime` 和声明式 `PlacementProfile`；原生菜单、托盘的注册能力按目标宿主和版本逐项验证。
4. **透明可控与 100% 字节级无损还原**：
   - 需要写入宿主文件的入口单独显示预览，列出发行策略、目标版本与操作类型，用户确认后提交。Codex 原侧栏使用独立的安装和移除命令。
   - 写入宿主安装目录的改动纳入 `tx-engine` WAL 事务与版本化 `BackupSet`。审计记录操作及文件摘要，移除时使用匹配的版本备份做字节级还原。

### 一次配置后的日常使用与验收

CCA 负责首次配置和用户主动发起的维护。正常使用时，已启用的查询和界面交互由宿主执行。以同版本原版为基线，分别记录面板首次挂载和账户查询期间的进程变化。日常路径要求无新增 CCA、MCP stdio、脚本、协议派发进程、服务或额外窗口。

| 范围 | 验收条件 |
| --- | --- |
| Codex 原侧栏 | 以同版本、同隔离配置和同启动参数比较原版及候选。通过真实侧栏验证余额、独立验 Key、暂时断连、重连、无效密钥。采集进程基线和交互期间快照，记录观测粒度。API Key、原始响应和配置留在主进程。 |
| 隐私开启 | 启动前写入隐私开启值。首次加载、请求待完成、断连、重连及延迟响应不得向展示层发放金额。重复观察侧栏 DOM，包括金额节点插入后立即移除的情况。 |
| 配置与还原 | 验证测试实例只读取已配置的同源受管线路。未知构建拒绝暂存。正式接入沿用原版来源校验、写入前预览和既有备份事务，移除入口后复核原始文件摘要。 |
| Claude Desktop | Windows 标准版的公网合成面板通过挂载、隐私与重连，日常查询采样未发现进程增量。保留本机扩展验收。Windows 3P 的回环查询、公网合成会话和固定会话冷启动直达均已通过，面板稳定后的查询零新增进程。精确底部入口和真实服务商联调继续待验。[Windows Claude 3P 公网验收](../acceptance/windows-claude-3p-https.json) |
| Antigravity App | Windows 原生 Plugins 已完成 CCA 退出后的合成账户查询、隐私和重连，覆盖回环与公网 HTTPS。账户查询与重连的 Job 累计进程增量为零。真实服务商 HTTPS 继续待验。 |
| 线路切换 | 保留现有管理器内预览确认。客户端内切换待验证宿主提交能力，仍须满足用户确认、官方登录保全、历史保全和文件事务恢复。 |

历史热转发、Tab 3 预览和系统协议冷启动继续按各自版本记录。固定 Windows Codex 的原侧栏切换、账户查询和 M3B 核验引擎分别验收。Claude、Antigravity 的宿主内待验项独立跟踪。

#### 宿主内切换与账户查询的验收边界

| 宿主 | 已确认的能力与验收条件 |
| --- | --- |
| Codex Desktop | Windows `26.1120.6357.0` 内置的 App Server `0.171.0-alpha.13.2` 已验证新会话默认线路切换。原侧栏正式入口通过 `config/batchWrite` 原子更新线路与受管配置，凭用户配置版本拒绝并发旧写入。活动槽位、加密凭据和恢复状态由 connections 引擎统一维护。[Windows 实机验收](../acceptance/windows-codex-native-route-switch.json) |
| Claude Desktop | Windows `18.35363.0` 已复验原生模式选择。进入官方登录页与返回保存的网关都重启宿主。标准版与 3P 分别保存会话。已经验收的 `.mcpb` 使用本机 MCP 进程，官方状态行会执行外部程序，交互连接器可由远端服务承载。同窗口线路切换、真实登录往返的凭据与历史、原生菜单、托盘和真实服务商余额继续待验。[Windows 本机收尾记录](../acceptance/windows-m3a-closeout.json) · [3P 配置](https://claude.com/docs/third-party/claude-desktop/in-app-configuration) · [宿主数据目录](https://claude.com/docs/third-party/claude-desktop/data-storage#data-shared-with-standard-claude-desktop) · [状态行机制](https://claude.com/docs/third-party/claude-desktop/status-line) |
| Antigravity App | Windows 实机 `2.38.0` 复验通过左侧 Plugins 全页与折叠态右侧面板。Models 页提供模型选择、编排模型和 Google AI Studio 的 `Gemini API Key` 字段。第三方 API 线路切换及凭据保全仍需 App 级宿主契约。固定底栏继续待验，IDE 扩展独立验收。[Windows 宿主接口复验](../acceptance/windows-m3a-closeout.json) · [Antigravity MCP Apps](https://antigravity.google/docs/mcp-apps) |

Codex 固定版的隔离测试使用同一组 `config/batchWrite` 编辑返回官方线路并移除活跃 API 密钥。版本过期时，两项改动均被拒绝，配置字节一致。同时查询两条线路可读取两份合成会话，原始历史与官方凭据字节一致。省略 `modelProviders` 的 `thread/list` 在往返的三个阶段均只返回官方线路会话。固定 Windows 宿主的原生侧栏在同一轮实测中同时显示官方及 API 历史，会话内容与提供商归属保持原样。[固定版 App Server 契约](https://github.com/openai/codex/blob/rust-v0.171.0-alpha.13.2/codex-rs/app-server/README.md)

Windows 固定版的正式原侧栏切换已验收。隔离宿主从现有 Windows 凭据库加载已保存线路，通过预览和确认完成官方 → API → 官方。取消保持原配置，旧确认保留外部配置改动。夹具在首次 App Server 提交成功后丢弃回执，恢复入口核对磁盘并发布槽位，两次有效确认各提交一次。切回官方清除受管线路表和 API 密钥，真实 OAuth 登录可读取官方额度。宿主稳定后，五个交互阶段的 Windows Job 累计进程数保持 53，OAuth 文件与两条可见的合成历史逐阶段字节一致。侧栏和应用日志核对均未出现凭据。[Windows Codex 原侧栏切换验收](../acceptance/windows-codex-native-route-switch.json)

Ubuntu 26.04 WSLg 上验证了默认和锁定两种配置的 Debian 发布包。原包登记了协议 MIME 类型，但桌面入口的 `Exec` 缺少 URL 占位符。DEB 和 RPM 共用的模板现用 `%u`，让系统每次向原生接收器传入一个 URL。包内协议列表仍由发行配置生成。

在各自的隔离安装树中，GIO 从包内原样的 `.desktop` 发现协议。选择默认处理程序后，关闭 D-Bus 会话，再从新会话打开链接。默认配置只注册 `cca`，先后到达 Claude Desktop 和 Codex Desktop 的官方订阅请求。锁定版还注册 `cca-portal`，完整管理器关闭时可独立打开 Claude 状态页。两种构建配置的管理器热转发均保持同一 X11 窗口和 D-Bus 主进程。原生 Linux 实机与 macOS 保留待验。[Linux 安装包验收](../acceptance/linux-m3a-wslg.json)

在 Fedora 45 WSLg 用 DNF 实际安装时，旧 RPM 的可执行文件和桌面入口分别为 `0700` 和 `0600`，普通用户无法启动或注册协议。Linux 的 npm 打包入口现在使用 `022` 掩码，两种配置共用打包检查，CI 对 DEB、RPM 和 AppImage 核对可执行文件、桌面入口、图标和目录的包内权限。[Tauri RPM 打包实现](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.12.6/crates/tauri-bundler/src/bundle/linux/rpm.rs#L153-L211)

重建的两种 RPM 已用 DNF 安装和卸载，并在普通用户的独立 XDG 配置中验证冷启动和同窗口转发。默认配置只提供 `cca`。锁定版另通过 `cca-portal` 在完整管理器关闭时打开 Claude 轻量状态页。重建的两种 DEB 在 Ubuntu WSLg 用原样桌面入口复验了相同的协议路径。[Linux 安装包验收](../acceptance/linux-m3a-wslg.json)

AppImage 沿用同一桌面入口模板。桌面集成将 `Exec` 的程序路径指向实际 AppImage，保留单个 `%u` 和相应发行版的协议列表。私有 XDG 会话已复验路径含空格和中文时的 GIO 冷启动、同窗口转发及锁定版独立状态页，覆盖 FUSE 和解包运行。[AppImage 协议验收](../acceptance/linux-m3a-wslg.json#appImageActivation) · [Tauri AppImage 协议注册说明](https://v2.tauri.app/plugin/deep-linking/#registering-desktop-deep-links-at-runtime)

同一 Ubuntu WSLg 环境中，官方签名仓库提供的 Claude Desktop `18.35363.2` 使用独立用户目录进入 3P。原生配置器连接合成推理网关和 MCP 后，实际会话挂载了账户卡片和右侧面板。三次遮罩刷新期间，783 次进程树采样均未发现新增进程，推理请求数保持一致。完全退出前主动显示合成金额，重启后仅点击原固定会话，首张恢复卡片显示「余额已隐藏」和「合成密钥有效」。断连清空旧金额，重连时服务端响应仍无金额。测试只使用回环合成服务，真实服务商与独立 Linux 实机保留待验。[Linux Claude 3P 验收](../acceptance/linux-m3a-wslg.json) · [Claude Desktop Linux 安装说明](https://code.claude.com/docs/en/desktop-linux)

同一 Ubuntu WSLg 版本另用临时 HTTPS 连接合成 MCP。宿主在连接器发现阶段收到 401 时，账户工具未被调用。合成服务开放测试请求后，使用原生一次性工具授权挂载面板。正常、限流、恢复三次刷新依次收到 200、429、200，1,525 次进程采样未发现新增进程。完全退出前曾显示合成金额，重启后点击原固定会话即可恢复卡片，首个请求和响应均省略金额。冷启动后的三次遮罩刷新未增加推理请求，1,200 次进程采样未发现新增进程。临时入口、回环服务和隔离配置已清理。真实 OAuth 随服务商联调验收。部署配置的静态 `headers` 用于租户或路由标记，按宿主原生授权流程处理服务商凭据。[Ubuntu 公网验收](../acceptance/linux-m3a-wslg.json) · [Claude 连接器配置契约](https://claude.com/docs/third-party/claude-desktop/configuration#managedmcpservers)

Claude 3P 原生配置器的回环和公网 HTTPS 连接检测均已通过。旧 Pinggy 临时入口返回了缺少 `Content-Type` 的浏览器筛选页，Claude 报 `Unexpected content type: null`，测试服务未收到对应请求。Windows 默认请求的响应与带浏览器 User-Agent 的筛选页响应逐字节一致。同一草稿改用同一合成服务的 Cloudflare 临时 HTTPS 地址后，Claude 报告连接成功（822 ms），服务端收到 `server/discover` 和 `tools/list`，原生界面列出两个合成工具。定制部署要用 Claude 原生检测验证服务地址能直接返回 MCP 响应。该轮测试草稿已丢弃，临时入口已关闭。[3P 公网连接复验](../acceptance/windows-claude-3p-https.json) · [Pinggy 浏览器筛选页](https://pinggy.io/docs/http_tunnels/screening/) · [Claude 3P 连接器](https://claude.com/docs/third-party/claude-desktop/extensions#managed-mcp-servers-admin) · [Claude 宿主数据边界](https://claude.com/docs/third-party/claude-desktop/data-storage#data-shared-with-standard-claude-desktop)

随后在 Windows Claude `18.19841.1` 内新建独立合成 3P 配置，通过原生统一会话执行受管 MCP 工具。同一面板可在会话内显示和展开，首次打开时余额已遮罩并显示密钥有效。回环账户服务记录首次查询和 9 次日常查询，覆盖主动显示、无效密钥、清空断线旧值、重连后继续遮罩以及丢弃迟到金额。32,640 个遮罩采样帧内金额误显为零，遮罩和无效密钥响应均不含金额。面板挂载稳定后的 4,898 次 Windows Toolhelp32 快照平均间隔 33.5 ms，未观察到新增进程及 CCA 或本机助手。该次临时公网入口的创建请求两次返回 HTTP 429。本机合成 HTTP 与面板消息回放覆盖 200 → 429 → 200。限流时清空旧金额并显示密钥暂不可核验，恢复后保持遮罩。验毕恢复原配置指针和标准版登录，原会话可见且已有 3P 配置文件摘要一致。[Windows Claude 3P 回环会话验收](../acceptance/windows-claude-3p-session.json)

2026-12-05，Windows Claude 3P `18.35363.0` 通过公网 HTTPS 执行合成账户工具，完成会话内及右侧面板挂载、首次遮罩、HTTP 429、断连清值和重连。稳定查询区间宿主累计进程保持 `74 → 74`，合成模型请求保持 `5 → 5`。公网入口和隔离配置均已清理，原窗口保留。真实服务商授权、准确底部入口和宿主内线路切换分别验收。[Windows Claude 3P 公网验收](../acceptance/windows-claude-3p-https.json)

同日复验 Windows Store 版 `18.35363.2`。回环合成连接器可在右侧显示，断连时保留遮罩并标记密钥暂不可核验，重连后保持遮罩并恢复密钥有效状态。完全退出后，从 `Pinned` 打开原会话即可恢复账户卡片。重启和打开会话期间有宿主自己的启动与模型请求，四次后续刷新均未产生额外宿主进程或模型请求，其中一次在左侧栏折叠后执行。命令面板、展开态账号区和受管连接器详情未提供该账户的直接固定入口。[新版 Claude 回环验收](../acceptance/windows-claude-native-entries.json)

Windows 商店版 `18.35363.2.0` 的隔离宿主通过临时公网 HTTPS 复验预注册 OAuth。未授权的 MCP 请求返回 `401`，受保护资源和签发者元数据可直接读取。原生浏览器完成 S256 PKCE 回跳，宿主取得令牌并发现工具。完全退出宿主与测试浏览器，待访问令牌过期后重启，Claude 自动续期。从 `Pinned` 打开原会话即可恢复卡片，首次请求保持遮罩，首个响应省略金额。稳定期三次刷新和断连恢复中，宿主累计进程保持 35，模型请求保持 9，51,900 个遮罩采样帧内金额误显为零。较早的观察区间出现一次短时进程增量，发生在第一条刷新请求到达服务端前，来源未确认。两条临时入口已关闭，原 Claude、Antigravity 窗口和系统协议关联保留。真实服务商的账户授权和实额继续待验。[Windows 公网 OAuth 验收](../acceptance/windows-claude-3p-https.json#registeredOAuthWindows) · [Claude 3P OAuth 契约](https://claude.com/docs/third-party/claude-desktop/extensions#how-oauth-sign-in-works)

随后在 Windows Store `18.35363.2` 的另一隔离配置接入已授权的真实服务商测试密钥。受限回环 MCP 仅向服务商发出只读 HTTPS 请求，在独立模型列表核验通过后读取美元密钥剩余额度。宿主推理由本机合成网关提供。首次快照和故障恢复均保持遮罩。主动查看显示与当次额度响应相符的金额。模拟额度端点失效时，旧金额清除且模型核验保持有效。模拟连接器断开时，旧金额清除，密钥状态标为暂不可核验。核对完全退出前确有可见金额后，冷启动从原固定会话恢复时首次仍遮罩。启动稳定后三次刷新零新增宿主进程与推理请求，27,330 个冷启动遮罩采样帧中金额误显为零。已清理连接器和隔离配置。公网连接器的真实 OAuth、账户钱包余额和其他服务商分开验收。[Claude 真实服务商验收](../acceptance/windows-claude-native-entries.json)

同日在隔离的 Windows Claude `18.35363.0` 中，`deploymentMode: "3p"` 的合成网关退出并重启后，欢迎页仅提供返回网关。允许选择模式的合成配置 `deploymentMode: "any"` 显示 Claude.ai 登录入口。点选后宿主重启进入官方登录页，选择使用已保存的 Gateway 配置会再次重启。往返后网关配置与配置库元数据逐字节一致，原生连通性检查凭保存的合成静态密钥完成推理。原 Claude 窗口保留，隔离配置和服务已清理。[Windows 本机收尾记录](../acceptance/windows-m3a-closeout.json#claudeNativeModeSwitch) · [Claude 部署模式](https://claude.com/docs/third-party/claude-desktop/configuration#deploymentmode)

商店版 `18.35363.2.0` 的隔离副本已通过网关会话保全复验。合成网关生成一条会话，随后经原生退出及重启返回已保存的网关。从最近列表重新打开原会话时，会话 ID、提示和答复均一致，网关配置、配置库元数据、会话记录与审计记录也逐字节一致。测试窗口和回环服务已关闭，系统协议关联与原 Claude 窗口保留。真实官方 OAuth 往返及其凭据和历史保全仍待实测。[网关会话复验](../acceptance/windows-m3a-closeout.json#claudeNativeModeSwitch) · [Claude 双模式数据边界](https://claude.com/docs/third-party/claude-desktop/data-storage#data-shared-with-standard-claude-desktop)

---

## 二、三大客户端植入位置方案

| 客户端 | 蓝图目标位置 | 当前接入与剩余条件 |
| --- | --- | --- |
| **Antigravity App** | 主窗口底部状态栏右侧，以及折叠态入口 | Windows 已验收左侧 Plugins 全页和收起左栏后的右侧菜单入口。主窗口固定底栏继续待验。IDE 扩展的右侧状态栏独立验收。[App 的原生入口](https://antigravity.google/docs/mcp-apps) |
| **Codex Desktop** | 左侧边栏账号区上方、折叠态顶栏入口和原生应用菜单 | Windows `26.1123.13983.0` 便携副本已通过账号区上方入口、折叠态顶栏和可选「视图」菜单实测。macOS「服务」菜单继续待验。[Windows 原生入口验收](../acceptance/windows-codex-native-entrypoints.json#expandedProfileFooter) |
| **Claude Desktop（3P API）** | 左侧边栏底部账号区、折叠后侧栏底部、顶部原生菜单及现有系统托盘 | 从 Windows 3P 的 `Pinned` 组重开会话可回到已挂载的账户面板，同一宿主运行期间可独立查询合成账户。标准版使用 Artifacts，具体固定位置由 Claude 安排。Windows 已验收本地扩展安装、调用与移除。macOS 可导出「服务」菜单。底部入口、Windows 应用菜单与托盘需要宿主注册接口和版本验证。[Claude 的原生固定入口](https://claude.com/docs/connectors/building/mcp-apps/entry-points) |

发行配置的 `primaryPlacement` 和 `collapsedPlacement` 表达目标位置。侧栏底部与窗口状态栏分别以对应宿主的真实界面验收为准。

#### Windows 底部入口预检

Antigravity App `2.37.0` 的原版隔离窗口已检查展开侧栏、折叠侧栏和自定义页。首页底部是输入区，自定义页没有共用的底部状态栏。当前页面来自 App 自有 `language_server.exe` 提供的回环界面，`app.asar` 中没有打包 HTML。现有插件契约可接入侧面板或 Plugins 全页。底部入口仍需能绑定到目标版本、经页面切换验证的宿主挂载点。[App 的原生入口](https://antigravity.google/docs/mcp-apps)

Windows App `2.38.0` 的原版隔离副本在 MCP 初始化声明 `aux_pane`、`file` 和 `global`。展开侧栏的账户入口菜单提供隐藏、上移和下移。全页入口和折叠态右侧面板均查询到遮罩后的合成状态。首页、插件管理页和 View 菜单仍未发现固定底栏挂载点，继续保留原生 Plugins 入口。[Windows 宿主接口复验](../acceptance/windows-m3a-closeout.json) · [App 入口契约](https://antigravity.google/docs/mcp-apps/#entrypoints)

账户连接器导出的遮罩参考代码覆盖宿主保留 iframe 的收起场景。在 Chromium 中，面板完全被父容器裁切，或 iframe 宽度、高度收至零时，清除可见金额并作废在途回复。重新展开后保持遮罩，用户可再次主动显示金额。[浏览器回归与导出记录](../acceptance/windows-m3a-closeout.json#antigravityCollapsedPanelPrivacy)

Windows App `2.38.0` 的隔离复验使用了验收 EXE 导出的两段参考代码。收起并恢复右侧面板时，宿主复用了原资源，面板丢弃一份含合成金额的迟到回执。断连后密钥状态暂不可核验，恢复后密钥有效，余额保持遮罩。完全退出并用同一隔离资料重启后，App 自动重建连接并恢复首次遮罩查询。三次稳定期刷新和断连重连各自的宿主累计进程数均未增长。插件选项仍提供隐藏、上移和下移，固定底栏继续待验。[原生遮罩与冷启动记录](../acceptance/windows-m3a-closeout.json#antigravityCollapsedPanelPrivacy)

同版隔离宿主随后通过受限的回环连接器读取真实网关的美元密钥剩余额度。主动显示时读取实额。模拟额度接口失效时清除旧金额并保留独立核验，模拟全断连时回到待核验，恢复后继续遮罩。一次右侧面板冷启动恢复页面资源时，宿主未声明账户面板所需能力，手动刷新也未发出账户读取。完全退出再重开一次后，同一面板自动恢复，首次余额保持遮罩。稳定期三次刷新期间宿主累计进程 `26 → 26`，9,420 个遮罩采样帧未见金额闪现。首次冷启动稳定性、服务商托管的 HTTPS 和账户钱包余额继续待验。[真实密钥额度与冷启动回退记录](../acceptance/windows-m3a-closeout.json#antigravityProviderKeyQuota)

使用正式安装程序和两份独立资料进行会话对照时，失败的冷启动请求未声明标准 MCP Apps 扩展和 Antigravity UI 扩展。面板资源加载成功，刷新在宿主内返回错误，工具没有收到账户读取。辅助试验使一个已声明扩展的会话在读取资源时按 MCP 规范返回 HTTP 404，宿主显示加载错误，观察 207 秒仍未重新初始化。两类故障均可通过完全退出 App 再重开恢复，首个响应保持遮罩。恢复操作已加入管理器和安装包说明，首次冷启动稳定性仍待验。[会话验证记录](../acceptance/windows-m3a-closeout.json#antigravityAppSessionLifecycle) · [MCP 会话管理](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports#session-management)

Windows 私有桌面复验了停用再启用插件的回退。同一 App 进程和窗口内，宿主重新协商两项 UI 扩展，首份账户快照保持遮罩。重新挂载增加一个宿主进程，随后三次刷新累计进程保持 `26 → 26`，7,110 个隐藏状态采样帧中金额误显为零。[Windows 同窗口会话恢复](../acceptance/windows-m3a-closeout.json#antigravityPluginSessionRecovery)

随后用已安装的原版 App `2.38.0` 在两份隔离资料中复验插件级 MCP 管理。合成远程连接器返回 HTTP 404 后，插件详情的「MCP → account → ⋯ → Restart」在原进程和原窗口重建会话。左侧全页面板重新进入后即可查询，右侧旧面板须关闭再打开。两个入口的首份查询均请求遮罩，响应均省略金额。右侧重新挂载增加一个宿主进程。两处入口各执行三次稳定期刷新，累计进程分别保持 `26 → 26` 和 `28 → 28`，合计 7,620 个隐藏状态采样帧中金额误显为零。管理器和 App 导出包均提供服务器级重启及原有回退步骤。首次冷启动的自动恢复仍待验。[Windows 服务器级重启验收](../acceptance/windows-m3a-closeout.json#antigravityBundledServerRestart) · [Antigravity 插件 MCP 管理说明](https://antigravity.google/docs/mcp-apps/#iterating-on-local-plugins)

两份隔离资料各正常退出并重启四次，每次退出前均已显示合成金额。八次均使用声明两项 UI 扩展的新会话自动恢复右栏查询，首次响应省略金额。24 次稳定期刷新中宿主累计进程均保持 26，3,761 个遮罩采样帧内金额误显为零。另用两份资料关闭调试端口复验，均收到自动遮罩查询，并通过 Windows 原生无障碍接口确认右栏显示遮罩和有效密钥。还有一次新资料首次开启时，宿主未声明两项 UI 扩展，账户入口未出现。随后六份新资料的首次协商均成功。这类故障的自动恢复和服务器级重启回退仍待实机验证。[Windows 冷启动复验](../acceptance/windows-m3a-closeout.json#antigravityApp238ColdStartRepeat) · [Antigravity MCP Apps 能力要求](https://antigravity.google/docs/mcp-apps/#antigravity-extensions)

早期通用 preload 诊断无法在 55 秒内确认该归档的入口。内置词库现以 `2.38.0` 和完整 ASAR 摘要绑定主窗口 `dist/preload.js`。Windows 隔离副本通过应用、重复应用时不写归档、启动页运行时加载和字节级还原。正式窗口开启时，生产进程保护拒绝写入。隔离副本的写入和还原使用针对测试副本的进程探针。固定底栏仍需在登录后的主窗口验证挂载点。[2.38 入口和还原记录](../acceptance/windows-m3a-closeout.json)

早期预检使用 Claude Desktop `18.19841.1` 的 Windows MSIX。原始 `app.asar` 和 `ion-dist.asar` 属于受保护的软件包，管理器把该安装登记为只读。实机只读检查覆盖标准版的 Artifacts 入口。3P 的公开状态行位于输入框上方，并调用外部命令。[Windows MSIX 包保护](https://learn.microsoft.com/en-us/windows/msix/msix-containerization-overview) · [Claude 3P 状态行](https://claude.com/docs/third-party/claude-desktop/status-line)

两个底部入口进入发布前，需用对应宿主版本验证展开、折叠和页面切换，确认 CCA 退出后可独立查询并保持隐私。若采用可写的受管副本，安装和移除沿用 `OperationCoordinator` 的版本校验、预览确认和恢复事务，按同一原版摘要验证还原。Antigravity App 底部位置独立于已验收的左侧全页和右上角菜单查询路径。[Windows 底部入口预检记录](../acceptance/native-bottom-windows.json)

#### Windows Claude 3P 原生入口复验

Claude Desktop `18.35363.0` 使用原版程序和独立配置目录，经回环网关及受管 MCP 连接器运行合成会话。展开左栏时底部显示宿主账户行，收起时左栏整列隐藏。「Customize → Connectors」列出两个合成工具。实测的 Windows `File`、`Edit`、`View`、`Go`、`Help` 菜单中未发现账户面板入口，`View` 保留宿主的侧栏命令。[Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json)

会话内的面板可由宿主展开至右侧。展开和收起左栏均能保留该面板。初次挂载后执行 9 次合成查询，覆盖查询故障、恢复及无效密钥。仅查询的两段 Windows Job 累计进程数分别保持 `74` 和 `78`，采样期间无新增 CCA 或宿主子进程。打开桌面设置单独观察到 4 个进程启动。42,900 个遮罩展示帧中未观察到金额误显。[查询与进程记录](../acceptance/windows-claude-native-entries.json)

隔离版的「Desktop app → System tray」默认开启，关掉测试主窗口后同一 Claude 进程仍在后台运行。用户在托盘点击 `Show App` 后，Windows 记录确认同一隔离进程和主窗口重新出现，隐藏与唤回时的 Windows Job 累计进程数均为 17。原包托盘菜单还包含 Quick Entry、重启和退出操作。官方的「Install as app」可为单独安装的 Artifact 提供 `File → Apps` 和托盘权限，要求在线登录并使用自己的应用窗口。固定左栏底部和现有 Claude 托盘中的账户直达入口继续待验。[Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json) · [Claude 托盘与 Quick Entry](https://academy.claude.com/tutorials/navigating-the-claude-desktop-app) · [安装 Artifact 应用](https://support.claude.com/en/articles/18516354-install-an-artifact-as-an-app)

Claude 3P 的 `sessionStatusLine` 由宿主启动配置的程序，在会话输入框上方显示一行纯文本。账户直达仍需要宿主提供侧栏或现有托盘的原生注册接口，并验证日常查询零新增进程。[Claude 3P 状态行](https://claude.com/docs/third-party/claude-desktop/status-line)

2026-12-04，在同版隔离 3P 环境中，Claude 发现带 `entrypoints: [{ type: "global" }]` 的合成连接器。首页左栏和受管连接器详情未显示 Artifacts 或直接打开面板的入口。首次由模型打开账户面板后，通过会话菜单固定会话。离开并从 `Pinned` 重开，会话内自动挂载面板并请求遮罩快照。期间模型请求数未变，宿主累计进程数从 76 增至 77。展开右侧面板后执行 4 次查询，覆盖刷新、断连、重连和明确显示合成余额，模型请求数仍保持 5，宿主累计进程数保持 77。明确显示前采样 18,146 帧，未观察到金额误显。[Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json)

前次通过 `File → Exit` 让隔离宿主完全退出后，用同一隔离配置启动。连接器目录重新被发现，会话名称保留。用户点击固定会话后未找到卡片或刷新按钮，回环服务也未收到新的账户查询。当时未取得完整重启后面板挂载的实机证据。[Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json)

只读核对 `18.35363.0` 的宿主实现后，确认宿主在会话进程运行时向渲染器登记 MCP App，并在该进程退出时清理可调用状态。该生命周期与上轮固定会话保留、互动卡片未恢复的现场结果吻合。Claude 文档也将会话内请求打开面板列为无法使用全局入口时的路径。合成协议回放另验证了新面板在断连和重连时继续遮罩。[Windows Claude 实机记录](../acceptance/windows-claude-native-entries.json) · [Claude MCP Apps 入口说明](https://claude.com/docs/connectors/building/mcp-apps/entry-points)

2026-12-04，在 Windows Claude 3P `18.35363.0` 中，退出前先主动显示合成余额。`File → Exit` 后旧进程数归零，随后使用同一配置重启。原固定会话保留了工具调用及结果，保存的调用历史中没有面板资源 URI。用户从 `Pinned` 返回该会话并发送「请打开账户面板。」新卡片首次请求和响应均不含金额。整轮未观察到 CCA 进程。重开面板阶段宿主累计进程数从 `18` 增至 `59`，合成网关收到两次消息请求。面板稳定后，右侧刷新 3 次的宿主累计进程数保持 `59`，网关消息请求数保持 `9`，查询均遮罩。[Windows Claude 回环冷启动回退](../acceptance/windows-claude-native-entries.json)

2026-12-05，同一 Windows 版本使用公网 HTTPS 合成连接器。在明确显示合成余额后完全退出，并使用原隔离配置重启。从 `Pinned` 打开原会话后，账户卡片直接恢复，首次请求和响应均不含金额，期间无需再发送消息。宿主在启动及恢复会话阶段各向合成模型发送两次自动请求。面板展开后连续刷新 3 次，宿主累计进程保持 `36 → 36`，合成模型请求保持 `9 → 9`，CCA 全程关闭。[Windows Claude 3P 公网冷启动验收](../acceptance/windows-claude-3p-https.json)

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
| **Antigravity App** | 当前 Apps 插件提供只读账户查询。第三方线路切换需取得可验证的桌面 App 端点配置、提交和恢复接口。 | Windows `2.38.0` 原生 `Gemini API Key` 字段面向 Google AI Studio。第三方线路后续仍需在真实宿主核对预览确认、官方登录恢复和历史完整。[Windows 宿主接口复验](../acceptance/windows-m3a-closeout.json) |

Windows `2.38.0` 实机的 Environment 设置作用范围为云环境变量和网络密钥。App 的会话管理 API 覆盖本地会话操作。官方文档将自定义 Gemini 端点列在 CLI 的认证流程，`gateway` 认证列在 ACP 客户端接口，后续仍需验证独立 App 对账户插件开放的线路接口。[Antigravity 认证](https://antigravity.google/docs/install/) · [Antigravity 会话管理与 ACP 变更记录](https://antigravity.google/docs/changelog/)

Claude 3P 的原生配置器可验证网关端点，再应用设置并重启宿主。标准版与 3P 各有本机会话记录，部分 Claude Code 数据和配置目录由两种模式共享。宿主内切换仍须单独验收预览、确认、凭据与历史保全及中断恢复。[Claude 3P 应用内配置](https://claude.com/docs/third-party/claude-desktop/in-app-configuration) · [Claude 双模式数据边界](https://claude.com/docs/third-party/claude-desktop/data-storage#data-shared-with-standard-claude-desktop)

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

1. **公开仓零品牌污染**：所有源码、单测与文档严禁硬编码私有商业域名或品牌名；默认构建产物不包含任何快捷入口注入调用。
2. **杜绝 Electron `openExternal` RCE**：主进程 IPC 严禁接收渲染层传入的任意 URL 字符串，只接收固定枚举 `actionId`（含条件入口 `homepage`）并从编译期常量表查出白名单 `https://` URL 后才放行打开。
3. **零远程代码与零 `innerHTML`**：所有植入 UI 逻辑、样式与矢量图标均在编译期静态固化，全部采用 `document.createElement` / `textContent` / `createElementNS` + Shadow DOM 构造，彻底隔离页面 CSP 与 XSS。
4. **独立哨兵与完整事务保护**：使用 `/* CCA_PORTAL_BEGIN */ ... /* CCA_PORTAL_END */` 独立哨兵，支持幂等更新、单独关闭以及 100% 字节级还原；修改 `app.asar` 时复用既有 Windows EXE / macOS `Info.plist` + `Electron Framework` 完整性同步。
5. **最小凭据与零静默遥测**：未启用任何探针时零接触密钥；处于 `OfficialModeActive` 时不发起任何服务商网络请求；`liveBalance` 与 `keyValidation` 仅按需直连白名单服务商只读端点、禁止跟随 3xx 重定向、不向渲染层回传明文密钥，绝不采集或上报对话内容与使用行为。
