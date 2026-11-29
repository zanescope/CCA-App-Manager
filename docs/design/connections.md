# 客户端接口配置与发行版定制

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md) · [客户端快捷入口](client-portal.md)

M3A 首个切片实现了 [connections 引擎](../../crates/engines/connections) 和 Rust 工作台入口，覆盖 Codex Desktop / CLI、Claude Code 和 Claude Desktop。工作台解析本机配置根、检查进程并调用预览、确认或恢复。后续由桌面壳层接入 Tab 3、深链和构建期发行版配置。

## 首个切片的事务与恢复

预览返回槽位方向、目标主机、受影响的文件与字段、是否同步历史，以及绑定本次配置和历史的确认摘要。提交前在跨进程配置锁内重读。目标为第三方时，预览、确认和已提交事务的恢复均按调用方提供的端点策略核验 HTTPS 主机。返回官方时直接使用官方槽位。

每个客户端、配置根分别保存槽位身份。Windows Credential Manager 或 macOS Keychain 保存第三方密钥与配置快照。公开 WAL 只登记槽位指针、摘要与恢复标识。提交决定前中断可以回滚，提交决定持久化后，恢复入口按锁内的同一份意图补齐客户端写入，再完成审计和暂存清理。现场文件出现第三种内容时暂停恢复，保留外部改动。

Codex 切出时保存官方凭据。API 使用独立提供商的 Bearer 凭据。切回时保留客户端已刷新的官方 OAuth，官方文件缺失时从受保护快照恢复。历史处理同时识别配置根与 `sqlite/` 下的 `state_5.sqlite`，使用 SQLite Backup API 保存本次所需备份，按会话身份修改 `threads.model_provider` 和活动、归档 JSONL 首行的提供商字段。已存在的其他提供商历史保留原归属，API 期间新建的本槽位会话随回切转入官方。完成后删除事务临时数据库副本。若客户端在管理器中断后重新运行，恢复时也会核对晚到的会话、移到归档目录的原会话及刷新的官方凭据。

API 激活期间，客户端从自身配置格式规定的字段读取第三方凭据。回官方时移除本工具写入的活跃明文密钥。Claude Desktop 使用独立的 `Claude-3p` 配置库，已由客户端原生加密的自有条目可保留为停用状态。工作台检查本机管理策略，以及 Windows 当前与历史数据目录；出现多个可能的配置根时提示核对。参见 [Claude Desktop 配置来源](https://claude.com/docs/third-party/claude-desktop/configuration-format) 和 [数据与凭据存储](https://claude.com/docs/third-party/claude-desktop/data-storage)。

## 引擎验收

2026-11-29 在 Windows 上以 `7649c6d` 为基线完成首个切片验收。工作区 Rust 回归通过 301 项，另行运行的原生凭据库测试通过。全部目标的严格 Clippy（`-D warnings`）、编译检查、格式检查、前端生产构建、8 项 Node 测试、38 项 React 测试和 7 组真实 Edge 回归均通过。历史差分中，Claude/Codex 的 216 个场景、Antigravity 两条入口各 326 个场景及 M2.1 的 41 个场景均与 Slice 3 基线一致。

正式回归通过引擎公开入口执行「官方 → API → 官方 → 已保存 API」。Codex 用真实 SQLite 和 JSONL 夹具核对凭据原始字节、历史归属、正文与归档，包括子进程在提交决定前后硬退出的恢复。Claude Code 与 Claude Desktop 分别核对用户配置、凭据或 Cookies、会话与历史文件。测试只使用合成账户资料。[切换回归](../../crates/engines/connections/tests/switch.rs) · [SQLite 与 JSONL 专项](../../crates/engines/connections/tests/history.rs)

Windows Credential Manager 的独立测试使用一次性应用条目，验证 8,193 字节的分块存取、覆盖、空值与删除。macOS Keychain 真机测试和桌面客户端真实账户登录保留为平台联调项目。[原生凭据库测试](../../crates/engines/connections/src/vault/tests.rs)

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
