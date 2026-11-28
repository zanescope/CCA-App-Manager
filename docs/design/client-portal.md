# 构建期客户端快捷入口与官方订阅无损互切设计（M3A）

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md) · [接口配置与发行版定制](connections.md) · [客户端适配与词库](localization.md)

本文档定义 M3A 阶段的构建期可选扩展契约：**在保持开源社区版 100% 零植入与中立的前提下**，允许下游定制发行版通过外部 `CCA_FLAVOR_CONFIG`（`schemaVersion: 2`）配置，随汉化事务向 **Codex Desktop**、**Claude Desktop** 与 **Antigravity Desktop** 植入轻量服务商快捷入口（查余额、去充值、对账、管理密钥）以及**官方订阅 ⇄ 第三方 API 一键无损切换入口**。

---

## 一、核心设计原则与三维正交解耦

1. **汉化界面 × 登录模式 × 快捷入口三者正交**：
   - 切回官方订阅登录（ChatGPT Plus/Pro、Claude Pro/Max 或 Google Antigravity 官方账号）时，**完整保留已应用的中文汉化界面**，无需卸载汉化。
   - 即使定制发行版启用 `allowCustomEndpoints: false`（仅限制写入第三方中转地址必须在白名单内），引擎层面**强制锁定 `alwaysAllowOfficialSubscription: true`（不可关闭）**，永远放行切回官方订阅登录。
2. **公开社区版 100% 零植入**：
   - 默认构建（`flavorId: "community"`）中 `clientPortal` 恒为 `null`，三大客户端汉化不注入任何额外菜单、按钮或运行时脚本。
3. **三端共用一套 `portal-runtime`**：
   - 统一由 Rust 生成带独立哨兵 `/* CCA_PORTAL_BEGIN */ ... /* CCA_PORTAL_END */` 的运行时脚本（与汉化哨兵 `/* CCA_I18N_BEGIN */` 独立解耦），每个客户端仅提供一份声明式 `PlacementProfile`（锚点优先级、折叠态位置、主题变量映射）与原生菜单/托盘钩子。
4. **透明可控与 100% 字节级无损还原**：
   - 定制发行版在点击「一键汉化」前须透明展示将植入的快捷入口名称与白名单域名，支持默认勾选且允许用户手动取消（`defaultOptIn: true`、`allowUserToggle: true`）。
   - 全部改动纳入 `tx-engine` WAL 事务与版本化 `BackupSet`，审计日志明确记录 `portalInjected` 与白名单主机；用户点击「一键还原」后与官方原版 100% 字节一致，零残留。

---

## 二、三大客户端植入位置方案

| 客户端 | 默认主位置 | 保底位与折叠态适配 | 注入载体 | 视觉与隔离策略 |
|---|---|---|---|---|
| **Antigravity Desktop** | **底部状态栏右侧**（`.part.statusbar .right-items`） | L4 右下角可折叠微胶囊（备选：`title_bar_right`） | 复用 `app.asar` `preload.js` 独立哨兵（主程序二进制字节零变更） | 读取 `--vscode-statusBar-*` CSS 变量，22px 原生高度，含当前模式徽标 |
| **Codex Desktop** | **左侧边栏左下角**（紧贴设置/账号区上方） | **主进程原生应用菜单** + 侧边栏折叠时顶栏右侧 26×26 微图标（`-webkit-app-region: no-drag`） + L4 浮标 | `app.asar` 渲染层 `preload` 哨兵 + 主进程菜单模板钩子 | 跟随宿主题色自适应胶囊，不碰输入区与对话流 |
| **Claude Desktop（3P API）** | **左侧边栏左下角账号区**（紧贴套餐/设置卡片上方） | **系统托盘右键菜单 + 顶部原生菜单** + 侧边栏折叠态微图标 + L4 浮标 | `app.asar` `preload` 哨兵 + 主进程菜单/托盘钩子（零侵入 `ion-dist.asar` 业务组件） | 适配宿主暖米/深炭色系，全纯 DOM API + Shadow DOM 彻底免疫页面 CSP |

### 统一 Popover 面板结构（独立 Shadow DOM，宽约 260px）

1. **状态头**：当前接入模式徽标（`● 当前：API 线路` 或 `● 当前：官方订阅`）+ 余额摘要行（L2 激活时展示余额与刷新按钮）。
2. **主动作区（双主按钮）**：`查余额 / 套餐` 与 `去充值 / 买套餐`（统一经主进程白名单 `shell.openExternal` 在系统默认浏览器中打开）。
3. **模式切换与工具区**：
   - 显眼切换按钮：`⇄ 切回官方订阅登录`（API 模式下）/ `⇄ 切至服务商 API 线路`（官方模式下）；
   - 辅助入口：`使用记录对账` · `API 密钥与分组` · `打开管理工具`。

### 抗改版四层定位链与宿主保护

- 定位按 **L1 语义地标 → L2 结构锚点 → L3 主题自适应 → L4 可折叠角落浮标** 降级；任何锚点未命中或运行时异常均 `try/catch` 静默退化，绝不阻塞原客户端启动与会话。
- 宿主容器强制挂载独立 open Shadow DOM 并带 `data-cca-no-i18n="true"` 属性，**严禁**插入编辑器、终端、文件树、聊天消息区，也**绝不隐藏、遮挡或篡改客户端原生 Sign in / Log out / OAuth 登录表单**。

---

## 三、官方订阅 ⇄ 第三方 API 无损一键互切架构

客户端内点击「切回官方订阅 / 切至服务商 API」时，**绝不在客户端 JS 进程内直接读写配置文件或正在被占用的 SQLite 数据库**，而是经白名单深链（受限枚举参数，如 `app ∈ {codex, claude, antigravity}`、`route = switch-mode`）唤起 `CCA-App-Manager`，由 `engines/connections` 执行受保护的事务切换：

1. **展示简洁确认页与变更 Diff**；
2. **`ProcessGuard` 检查并引导安全退出目标客户端**（避免 SQLite / 文件锁冲突）；
3. **走 `tx-engine` WAL 事务在双配置槽位间原子切换**并记录 SHA-256 审计日志；
4. **提示切换完成并一键重新启动客户端（保留中文汉化）**。

### 三端双槽位无损保护细则

| 客户端 | 切至第三方 API 槽位（`ProviderProfile`） | 切回官方订阅槽位（`OfficialProfile`）的无损保障 |
|---|---|---|
| **Codex Desktop / CLI** | `toml_edit` 写入 `model_provider`、`base_url`、`wire_api = "responses"`；必要时用 SQLite Backup API 备份并同步 `state_5.sqlite` | 首次切出前先将原官方 `config.toml` 字段与 `~/.codex/auth.json`（含 OAuth token）安全快照并托管于系统钥匙串；切回时精准移除自定义 `model_provider` 覆盖并还原官方 OAuth 快照，**完整保留 `localeOverride`、审批策略、MCP 与用户注释** |
| **Claude Desktop & Claude Code** | Desktop 启用独立 `configLibrary/<uuid>.json`；Code 写入 `~/.claude/settings.json` 并清理残留 `apiKeyHelper` | Desktop 切出第三方网关恢复 `claude.ai` 直连，**零触碰官方 Session / Cookie**；Code 精准移除 `ANTHROPIC_BASE_URL` / `ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_API_KEY` / 模型覆写及旧 `apiKeyHelper`，**保留用户 MCP、hooks 与权限设置** |
| **Antigravity Desktop** | 如由管理器写入第三方兼容配置或环境变量覆写 | 快捷入口零侵入 Google 官方登录与原生配额界面；切回时仅清除管理器施加的自定义覆写，恢复原生直连配置，**保留中文汉化** |

---

## 四、L1 ↔ L2 自适应余额弹性显示状态机

为兼顾零报错体验与实时查余额便利，运行时采用 **「L1 为稳态底座 + L2 按能力弹性激活 + 失败静默降级」** 状态机：

```mermaid
stateDiagram-v2
  [*] --> OfficialModeActive: 当前处于官方订阅模式
  [*] --> ProbingBalance: 当前处于 API 模式且已启用 liveBalance
  [*] --> DirectPortalL1: liveBalance 未开启或无端点配置

  OfficialModeActive --> ProbingBalance: 切至服务商 API 模式
  ProbingBalance --> LiveBalanceL2: 200 OK 且 JSON 数值合法
  ProbingBalance --> DirectPortalL1: 404/405/501 (会话级熔断，停止自动重试)
  ProbingBalance --> DirectPortalL1: 无可用 Key / 超时 / 5xx (指数冷却退避)

  LiveBalanceL2 --> ProbingBalance: 窗口聚焦且超过冷却期 或 手动刷新
  LiveBalanceL2 --> OfficialModeActive: 切回官方订阅模式
  DirectPortalL1 --> ProbingBalance: 用户在 Popover 手动点重试
  DirectPortalL1 --> OfficialModeActive: 切回官方订阅模式
```

### 运行态呈现与抗风暴守则

| 运行态 | 客户端紧凑胶囊展示 | 关键约束 |
|---|---|---|
| **`LiveBalanceL2`** | `⚡ ¥128.50 · 充值`（低于 `lowBalanceWarnCny` 时圆点微亮预警） | 仅由主进程 `net.fetch`（绕过渲染层 CSP）或管理器 `127.0.0.1` 一次性 Token 桥接发起只读 GET；**绝不向渲染层回传明文 API Key** |
| **`DirectPortalL1`** | `⚡ <品牌名> · 查余额 / 充值`（**零红字、零 `NaN`、零报错噪点**） | 若端点返回 `404/405/501`，本会话内自动熔断不再探测；瞬时超时/5xx 按 60s→300s 冷却退避，绝不后台高频轮询 |
| **`OfficialModeActive`** | `⚡ 官方订阅 · 切换` | 处于官方订阅模式时不发起服务商余额请求，Popover 内一键切回 API 线路 |

---

## 五、中立 `CCA_FLAVOR_CONFIG` 扩展契约（`schemaVersion: 2`）

`src-tauri/build.rs` 在编译期对 `clientPortal` 执行强校验（拒绝非 `https://`、拒绝未命中 `allowedPortalHosts` 的 URL、清洗或拒绝含 `<script>`/`on*` 的 SVG、限制动作数 ≤ 6）：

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
        "id": "balance",
        "label": "查余额 / 套餐",
        "kind": "open_url",
        "url": "https://example-provider.com/console/topup"
      },
      {
        "id": "recharge",
        "label": "去充值 / 买套餐",
        "kind": "open_url",
        "url": "https://example-provider.com/console/topup"
      },
      {
        "id": "usage",
        "label": "使用记录对账",
        "kind": "open_url",
        "url": "https://example-provider.com/console/log"
      },
      {
        "id": "keys",
        "label": "API 密钥与分组",
        "kind": "open_url",
        "url": "https://example-provider.com/console/token"
      },
      {
        "id": "switch_official",
        "label": "切回官方订阅 / 切换线路",
        "kind": "manager_deep_link",
        "route": "switch-mode"
      }
    ],
    "liveBalance": {
      "enabled": true,
      "mode": "adaptive",
      "endpointUrl": "https://example-provider.com/v1/dashboard/billing/subscription",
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
2. **杜绝 Electron `openExternal` RCE**：主进程 IPC 严禁接收渲染层传入的任意 URL 字符串，只接收固定枚举 `actionId` 并从编译期常量表查出白名单 `https://` URL 后才放行打开。
3. **零远程代码与零 `innerHTML`**：所有植入 UI 逻辑、样式与矢量图标均在编译期静态固化，全部采用 `document.createElement` / `textContent` / `createElementNS` + Shadow DOM 构造，彻底隔离页面 CSP 与 XSS。
4. **独立哨兵与完整事务保护**：使用 `/* CCA_PORTAL_BEGIN */ ... /* CCA_PORTAL_END */` 独立哨兵，支持幂等更新、单独关闭以及 100% 字节级还原；修改 `app.asar` 时复用既有 Windows EXE / macOS `Info.plist` + `Electron Framework` 完整性同步。
5. **最小凭据与零静默遥测**：L1 零接触任何密钥；L2 仅按需直连白名单服务商只读余额端点，绝不采集或上报对话内容与使用行为。
