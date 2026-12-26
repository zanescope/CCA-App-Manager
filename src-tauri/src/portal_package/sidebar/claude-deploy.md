# Claude 侧栏连接器

发行方需要 Node.js 20 或更高版本、自己管理的 HTTPS 域名，以及能将请求转发给本机服务的反向代理。导出的文件仅包含发行版的公开服务目录。

1. 将包解压到服务器，设置环境变量 `PUBLIC_ORIGIN` 为对外的 HTTPS 来源（例如 `https://portal.example.org`），运行 `node claude_http.cjs`。服务默认监听 `127.0.0.1:3847`，可用 `PORT` 指定其他端口。
2. 将该来源的 `/mcp` 反向代理到 `http://127.0.0.1:3847/mcp`，保留 HTTP Host 及 MCP 请求头。用户在 Claude 中手动添加这个 HTTPS 地址作为自定义连接器，也可通过经过 Verified 的目录连接器接入。
3. 在已开通全局入口和统一 Claude 体验的账号中，启用连接器，刷新工具列表，在 Artifacts 中打开服务目录并固定到侧栏。用户或组织的权限设置会影响入口可见性。本地 MCPB 仍提供独立的静态提示。
4. 连接器只提供服务目录。Mac 上请先打开一次对应的管理器。本机链接会请求打开管理器主窗口。若 Claude 拦截链接，在管理器「高级工具」中选择服务商（侧栏布局直接选择服务商），再选「Claude Desktop」和对应操作。切回官方时点「预览变更」，核对后再确认。Windows 上支持本机入口的发行版会打开独立的预览窗口。
5. 取消固定，移除连接器。发行方可停止 Node 进程并撤下此目录的代理配置。部署、连接和固定均由使用者分别执行。

自行部署账户面板时，MCP `2026-07-28` 的目录和资源响应须同时返回 `ttlMs` 和 `cacheScope`。包含用户或授权范围信息的响应应使用私有缓存范围。要求每次读取最新状态时，可声明 `ttlMs: 0`。[MCP 缓存契约](https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/changelog.mdx)

[Claude 侧栏接入条件与固定步骤](https://claude.com/docs/connectors/building/mcp-apps/entry-points)
