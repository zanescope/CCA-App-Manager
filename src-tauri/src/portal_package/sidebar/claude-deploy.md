# Claude 侧栏连接器

发行方需要 Node.js 20 或更高版本、自己管理的 HTTPS 域名，以及能将请求转发给本机服务的反向代理。导出的文件仅包含发行版的公开服务目录。

1. 将包解压到服务器，设置环境变量 `PUBLIC_ORIGIN` 为对外的 HTTPS 来源（例如 `https://portal.example.org`），运行 `node claude_http.cjs`。服务默认监听 `127.0.0.1:3847`，可用 `PORT` 指定其他端口。
2. 将该来源的 `/mcp` 反向代理到 `http://127.0.0.1:3847/mcp`，保留 HTTP Host 及 MCP 请求头。用户在 Claude 中手动添加这个 HTTPS 地址作为自定义连接器，也可通过经过 Verified 的目录连接器接入。
3. 在已开通全局入口和统一 Claude 体验的账号中，启用连接器，刷新工具列表，在 Artifacts 中打开服务目录并固定到侧栏。用户或组织的权限设置会影响入口可见性。本地 MCPB 仍提供独立的静态提示。
4. 点击切回官方打开本机管理器预览，再确认切换。若宿主拦截该协议，管理器的「接口配置」页也可预览切回官方。
5. 取消固定，移除连接器。发行方可停止 Node 进程并撤下此目录的代理配置。部署、连接和固定均由使用者分别执行。

[Claude 侧栏接入条件与固定步骤](https://claude.com/docs/connectors/building/mcp-apps/entry-points)
