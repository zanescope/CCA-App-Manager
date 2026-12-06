# Antigravity App 账户连接器接入

在服务商的 HTTPS MCP 连接器中，给已经允许的 `account_status` 工具配置同一个 `ui://` 资源。下面是这个工具的 `_meta` 示例。

```json
{
  "ui": {
    "resourceUri": "ui://account/status.html",
    "visibility": ["app"]
  },
  "com.google.antigravity/ui": {
    "entrypoints": [
      { "type": "global", "title": "服务商账户" },
      { "type": "aux_pane", "title": "服务商账户" }
    ]
  }
}
```

两处入口均用空参数打开。初次打开、重新进入和断连重连时，默认隐藏余额。面板通过同一工具刷新状态，参数为 `{"action":"snapshot","showBalance":false}`。用户明确点击显示后，面板才把 `showBalance` 设为 `true`。

### 服务商授权

服务商使用受保护资源元数据声明授权服务器。采用预注册的公开 PKCE 客户端时，发行方在 `clientPortal.antigravityAppOAuth.clientId` 填写公开客户端 ID，在授权服务器登记 `https://antigravity.google/oauth-callback`。导出的 `mcp_config.json` 在 `mcpServers.account.oauth` 下声明该 ID。支持客户端元数据文档或动态注册的服务商可省略此项。宿主负责浏览器授权、令牌交换和续期。服务商应逐次校验令牌的有效期、资源和只读范围。[Google Antigravity MCP OAuth](https://antigravity.google/docs/mcp/#oauth) · [插件的公开 PKCE 客户端](https://antigravity.google/docs/build-plugins/#oauth-for-local-surfaces-and-remote-agents)

### Windows App 挂载与线路

Windows App 2.38.0 实测可从左侧「插件」打开全页面板，也可在收起左栏后从「⋯ → 插件」打开右侧面板。宿主声明了 `global`、`aux_pane` 和用于文件查看的 `file`。主窗口固定底栏仍需宿主提供挂载接口。[Antigravity MCP Apps 入口](https://antigravity.google/docs/mcp-apps/#entrypoints)

插件的 `serverUrl` 指向只读账户工具。App 的「Models → API Keys → Gemini API Key」用于 Google AI Studio 密钥。接入第三方模型线路需要 App 提供可验证的端点配置与提交接口。

### 状态响应和访问范围

Antigravity CLI 会忽略工具的 `visibility: ["app"]`，同一插件可能被 CLI 发现。入口打开时统一返回通用提示。读取快照前，从本次请求或其有效会话检查 MCP Apps 的 MIME 类型和 Antigravity 的面板入口能力，并由服务商独立校验只读授权与账户归属。客户端能力只用于选择呈现方式。密钥及账户凭据留在服务端。

下方的 `antigravityAccountResult` 接收工具参数、已校验的客户端能力及已绑定授权账户的读取函数。读取函数返回 `keyStatus`，取值为 `valid`、`invalid` 或 `unverified`。可选的 `balance` 只包含十进制字符串 `amount` 和三位大写币种 `currency`。读取函数应依据 `showBalance` 决定是否读取余额。

对话可见的 `content` 始终使用通用提示。面板数据通过 `_meta["org.cca-app-manager/account"]` 传输。面板用 `readAntigravityAccountDisplay` 读取响应，缺少面板字段时按密钥暂不可核验显示。独立校验余额、密钥与会话归属，公共工具结果、日志和对话上下文仅保留通用信息。定制验收覆盖 App 与 CLI 两端，重点核对目标 App 版本能否完整转交该私有字段。

### Windows 冷启动与 MCP 会话

Windows Antigravity App 2.38.0 先尝试 `2026-07-28` 的 `server/discover`，连接器仅支持旧协议时回退到 `2025-11-25` 初始化。使用与服务商部署相符的 MCP SDK，并在目标宿主和实际连接器上复验冷启动与断连。[MCP 版本与兼容性](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)

- **逐请求协议 `2026-07-28`**。版本和请求头通过校验后，从当前请求的 `params._meta["io.modelcontextprotocol/clientCapabilities"]` 取得界面能力。发现请求的能力只用于那一次请求。隔离验收中，宿主完整退出重开后自动恢复遮罩查询。连接器进程重启后，在原面板点击刷新即可继续遮罩查询。
- **会话协议 `2025-11-25`**。在 `initialize` 响应中发放 `Mcp-Session-Id`。按该标识查找同一有效会话的初始化能力与授权账户。会话过期按规范返回 HTTP 404。该版 App 在连接器重启后可能继续发送旧会话请求，需使用下方的重启或重新启用步骤。[Streamable HTTP 会话管理](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports#session-management)

每次快照都要独立校验只读授权与账户归属。两项 UI 扩展缺失时仅返回通用提示。已建立的旧会话缺少扩展时，面板可能保留，刷新请求仍可能无法到达账户工具。

首次安装后，若「已安装」列出插件但左侧账户入口尚未出现，从插件的「⋯」菜单停用后重新启用。

账户面板加载失败或无法刷新时，请在「插件 → 已安装」打开此插件，进入「MCP」，从账户服务的「⋯」菜单选择「Restart（重启）」。重启后，从左侧重新打开全页面板。右侧面板需先关闭旧标签再打开。Windows App 2.38.0 已验通两处入口，可在原窗口为远程连接器重新协商会话。

找不到重启项或重启后仍无法查询时，从插件的「⋯」菜单停用后重新启用，再打开面板。入口仍未出现、连接一直显示 Starting… 或重试后仍无法查询时，请完全退出 Antigravity App 再打开。恢复后的首次查询应保持余额遮罩。

### 面板遮罩

Antigravity App 可能保留已隐藏的面板。从右侧菜单重新打开时，有机会复用同一个 iframe。将下面的参考函数加入面板，传入同步清空金额并使在途请求失效的函数。设置遮罩时同时递增请求序号。收到结果时，只有序号仍匹配且用户仍选择显示，才能更新金额。恢复可见时保留遮罩。

首次显示、切换面板、关闭重开和恢复连接都应验证。快速关闭时尚未完成的金额请求也要覆盖。服务商部署自己的面板 HTML，并根据该服务的授权和余额口径完成联调。

[Antigravity MCP Apps 入口与面板生命周期](https://antigravity.google/docs/mcp-apps/) · [MCP Apps 能力与结果约定](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)
