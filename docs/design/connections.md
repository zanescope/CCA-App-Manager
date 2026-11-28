# 客户端接口配置与发行版定制

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md) · [客户端快捷入口](client-portal.md)

本文档定义 M3A 阶段的目标设计契约。接口配置引擎（`crates/engines/connections`）将在 M3A 新建，由 `workbench` 将配置变更预览、用户确认、系统钥匙串凭据管理、**官方订阅 ⇄ 第三方 API 双槽位无损互切**与审计日志整合为统一操作；构建期读取发行版配置由桌面壳层负责，端点白名单策略在 Rust 后端写入入口强制执行。

## 中立的多服务商接口配置与官方订阅无损互切规范

- **完全可选、透明可控**：接口配置功能（Tab 3）与安装、汉化、模型核验完全解耦。API 密钥与官方 OAuth 快照统一交给操作系统钥匙串（Windows Credential Manager / macOS Keychain）管理，修改本地配置文件前必须先向用户展示变更对比（Diff 预览）并获得确认。国内非技术用户只需填写国内可直连的接口地址和 API Key，即可直接启用各客户端，无需手动编辑环境变量或配置系统代理。
- **官方订阅 ⇄ 第三方 API 双槽位无损互切（强制放行）**：
  - 汉化界面与接入模式解耦：用户切回官方订阅登录时完整保留已应用的中文汉化。
  - 引擎强制保留 `alwaysAllowOfficialSubscription: true`（不可由发行版配置关闭）：即便在 `allowCustomEndpoints: false` 的锁定发行版中，后端仅禁止写入未授权的第三方中转地址，永远允许用户一键无损切回官方订阅槽位（`OfficialProfile`），且不清理官方 OAuth 凭据或浏览器会话。
- **针对各客户端的防错配置规则**：
  - **Claude Code**（`~/.claude/settings.json`）：自动去掉 `ANTHROPIC_BASE_URL` 末尾多余的 `/v1`，自动清理切换服务商后残留的 `apiKeyHelper` 字段以避免 401 鉴权冲突，同时完整写入 Sonnet、Opus、Haiku 与 Subagent 模型映射防止后台子任务触发 403；支持可选的短暂空配置写入以触发热重载；切回官方订阅时精准移除自定义环境变量与模型覆写，保留 MCP、hooks 与权限设置。
  - **Claude Desktop**：写入独立的第三方网关配置文件 `configLibrary/<uuid>.json`，并自动将带 `[1m]` 标记的模型转换为 `supports1m: true`；切回官方订阅时仅停用第三方网关条目，零触碰官方会话。
  - **Codex（Desktop / CLI）**：使用 `toml_edit` 无损保留用户注释，自动规范末尾 `/v1` 与 `wire_api = "responses"`；首次切入第三方 API 前先快照官方配置字段与 `~/.codex/auth.json` OAuth 凭据；在确认客户端已退出后，使用 `rusqlite` SQLite Backup API 先备份，再通过独立实现的同步逻辑更新 `<CODEX_HOME>\sqlite\state_5.sqlite` 及会话 JSONL 首行（自动剥离 Windows `\\?\` 扩展路径前缀）。

## 构建期发行版定制机制（零侵入主仓库源码）

为了既保持公开仓库 100% 开源中立，又支持下游团队按需打包带有**独立品牌、预置国内直连下载源、专属接口配置或可选客户端快捷入口**的定制发行版，系统设计了三层构建期注入机制：

1. **编译期注入发行版配置（`CCA_FLAVOR_CONFIG`）**：
   - `src-tauri/build.rs` 在编译阶段读取环境变量 `CCA_FLAVOR_CONFIG=/path/to/flavor.json`（该文件保存在仓库外部的打包目录中，不提交到公开仓库）。
   - 未设置该环境变量时，默认构建 `community` 社区中立版：仅提供官方直连模板，允许用户自由填写任意接口地址、自定义软件清单和深链导入，且 `clientPortal` 为 `null`（三大客户端零额外入口植入）。
   - 设置该环境变量时，编译期先校验配置格式，再将其嵌入编译产物，由只读命令 `get_build_flavor()` 统一驱动前端品牌展示、Tab 2 国内下载镜像清单、Tab 3 后端的接口白名单校验，以及可选的三大客户端快捷入口（详见[构建期客户端快捷入口与官方订阅无损互切设计](client-portal.md)）。
2. **前后端双层接口锁定（仅作用于 Tab 3 接入配置，当 `allowCustomEndpoints` 为 `false` 时生效）**：
   - **界面层**：Tab 3 隐藏自定义接口地址输入框，只展示预置服务商、线路分组、推荐模型映射与「切回官方订阅」开关，用户只需粘贴 API Key 即可一键配置。
   - **后端强制校验（防止绕过界面）**：`workbench` 在执行配置写入和深链导入时，使用同一套注入到 `engines/connections` 的端点策略，强制校验第三方 `base_url` 的主机名必须精确命中 `allowedEndpointHosts` 或预置列表，拒绝向任何未授权地址写入配置；同时始终放行切回官方订阅模式。
   - **模型核验始终保持独立开放**：Tab 4 对应的模型核验引擎（`crates/engines/verifier`）**不受发行版接口锁定限制**，在任何版本中都允许用户自由测试任意接口地址或对照基线，且核验过程严格只读，绝不向本地客户端配置文件写入任何地址或密钥。
3. **品牌名称与图标替换（无需改动主仓库源码或图片）**：
   - **系统与安装包层（借助 Tauri v2 原生 `--config` 叠加配置）**：通过 `npm run tauri:build -- --config /path/to/flavor-tauri.conf.json` 覆盖 `productName`（应用与安装包名称）、`identifier`（独立应用标识，使定制版与社区版拥有各自独立的私有数据与审计目录；两者修改同一目标安装目录时，仍按[文件事务与恢复协议](transactions.md)共用跨发行版独占锁防冲突）、窗口标题以及 `.ico` / `.icns` / 托盘图标。
   - **界面品牌层（`branding` 配置 + `CCA_FLAVOR_LOGO_PATH`）**：前端标题、副标题、徽章文案、页脚说明、支持链接、内嵌 Logo（编译期读取 `CCA_FLAVOR_LOGO_PATH`）以及可选主题强调色（`themeAccent`）全部通过 `get_build_flavor()` 动态读取，源码中不散落硬编码品牌信息。

```json
{
  "schemaVersion": 2,
  "flavorId": "community",
  "allowCustomEndpoints": true,
  "alwaysAllowOfficialSubscription": true,
  "allowedEndpointHosts": [],
  "defaultPresetId": null,
  "catalogManifestUrl": null,
  "catalogVerifySha256": null,
  "mirrorBaseUrls": [],
  "branding": {
    "appName": "CCA-App-Manager",
    "subtitle": "Codex · Claude · Antigravity 安装、更新、卸载、汉化与模型核验工作台",
    "badgeText": "AGPL-3.0-only · 开源可审计",
    "themeAccent": null,
    "supportLinks": []
  },
  "presets": [],
  "remotePresetManifestUrl": null,
  "remotePresetVerifySha256": null,
  "clientPortal": null
}
```
