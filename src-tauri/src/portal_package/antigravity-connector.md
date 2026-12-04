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

### 状态响应和访问范围

Antigravity CLI 会忽略工具的 `visibility: ["app"]`，同一插件可能被 CLI 发现。入口打开时统一返回通用提示。读取快照前，从当前协议连接检查 MCP Apps 的 MIME 类型和 Antigravity 的面板入口能力，并由服务商独立校验只读授权与账户归属。客户端能力只用于选择呈现方式。密钥及账户凭据留在服务端。

下方的 `antigravityAccountResult` 接收工具参数、当前连接协商的客户端能力及已绑定授权账户的读取函数。读取函数返回 `keyStatus`，取值为 `valid`、`invalid` 或 `unverified`。可选的 `balance` 只包含十进制字符串 `amount` 和三位大写币种 `currency`。读取函数应依据 `showBalance` 决定是否读取余额。

对话可见的 `content` 始终使用通用提示。面板数据通过 `_meta["org.cca-app-manager/account"]` 传输。面板用 `readAntigravityAccountDisplay` 读取响应，缺少面板字段时按密钥暂不可核验显示。独立校验余额、密钥与会话归属，公共工具结果、日志和对话上下文仅保留通用信息。定制验收覆盖 App 与 CLI 两端，重点核对目标 App 版本能否完整转交该私有字段。

### Windows 冷启动与 MCP 会话

Windows Antigravity App 2.38.0 的隔离验收中，带会话的 Streamable HTTP 连接器可以在 App 完全退出后自动恢复右侧面板查询。无状态对照中，缓存面板仍能打开，但刷新请求没有到达账户工具。目标发行需要在实际服务商的连接器上复验冷启动。

使用 MCP SDK 的会话模式。在 `initialize` 响应中发放 `Mcp-Session-Id`，后续请求按该标识找到同一会话的初始化能力与授权账户。过期或已结束的会话按 MCP 规范返回 HTTP 404，由客户端重新初始化。为每个会话单独保存能力，避免将 App 的能力赋给 CLI 或其它连接。每次快照仍需校验只读授权与账户归属。参见 [Streamable HTTP 会话管理](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports#session-management)。

如果重启后面板无法查询，可在「自定义 → 已安装」打开插件详情，停用后重新启用，再打开账户面板。首次查询保持余额遮罩。

### 面板遮罩

Antigravity App 可能保留已隐藏的面板。从右侧菜单重新打开时，有机会复用同一个 iframe。将下面的参考函数加入面板，传入同步清空金额并使在途请求失效的函数。设置遮罩时同时递增请求序号。收到结果时，只有序号仍匹配且用户仍选择显示，才能更新金额。恢复可见时保留遮罩。

首次显示、切换面板、关闭重开和恢复连接都应验证。快速关闭时尚未完成的金额请求也要覆盖。服务商部署自己的面板 HTML，并根据该服务的授权和余额口径完成联调。

[Antigravity MCP Apps 入口与面板生命周期](https://antigravity.google/docs/mcp-apps/) · [MCP Apps 能力与结果约定](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)
