# CCA-App-Manager 自建双轨镜像套件（`mirror-kit`）

本目录提供一套**零第三方 npm 依赖（纯 Node.js 20+ 与 Cloudflare Worker WebCrypto）**的自建镜像同步与边缘地域分流套件，帮助你用最低成本（起步 **\$0/月**）为 **Codex Desktop / Claude Desktop / Antigravity Desktop** 提供原样、可校验、国内外高速可达的安装包下载服务，并原生兼容 `CCA-App-Manager` 的 `CatalogManifest` 安全协议。

> **合规红线**：
> 1. 所有同步的安装包**一字节不改**，保留官方原厂数字签名，并随 `catalog.json` 生成 `SHA256SUMS.txt` 与 `catalog.sha256`。
> 2. 切勿在自建清单中引用或反代他人声明为非商用/公益性质的在线镜像域名（例如科研公益带宽节点）；本套件仅在架构思路上参考 MIT 协议的 `Wangnov/agents-mirror-kit`，全部脚本与 Worker 均为独立洁净实现，只指向你自己部署的存储与域名。

---

## 架构总览（双轨并行，\$0 起步、平滑扩容）

```mermaid
flowchart LR
    UP["官方上游<br/>(Anthropic / OpenAI / Google)"] -->|定时探测 + 流式 SHA-256| ACT["公开 GitHub 镜像仓<br/>GitHub Actions (免费)"]
    ACT -->|轨道 1: 原样归档| GHR["GitHub Releases + catalog.json<br/>(管理器直连 / 第三方 GitHub 代理前缀)"]
    ACT -->|轨道 2 · 阶段 1: $0 流量费| R2["Cloudflare R2<br/>(10 GB 免费 / 零出站费)"]
    ACT -.->|轨道 2 · 阶段 2: 可选放量| CNS3["国内 S3 兼容存储<br/>(阿里云 OSS / 腾讯云 COS)"]

    CLIENT["CCA-App-Manager 客户端"] -->|/catalog.json (200 OK 直出)| WORKER["Cloudflare Worker<br/>download-router.mjs"]
    CLIENT -->|/dl/app/ver/file| WORKER
    WORKER -->|全球 / 未配国内 S3: 200 & 206 Range| R2
    WORKER -.->|CF-IPCountry == CN 且已配密钥: 302 预签名 15min| CNS3
```

---

## 目录说明

| 文件 | 用途 |
|---|---|
| `upstream-sources.example.json` | 上游探测配置模板，支持 Windows Codex 离线 MSIX、HTTPS 重定向、Sparkle、JSON、Electron 更新清单及固定直链 |
| `scripts/probe-upstream.mjs` | 官方上游探测 + 流式下载 + SHA-256 指纹去重（版本未变化不重复发布/上传） |
| `scripts/build-catalog.mjs` | 从 `state/manifest-state.json` 生成严格符合 `CCA-App-Manager` Schema 的 `catalog.json`、`SHA256SUMS.txt` 与 `catalog.sha256`，自动写入 `allowedRedirectHosts` |
| `scripts/sync-s3.mjs` | 零依赖 AWS SigV4 对象上传器，同时兼容 **Cloudflare R2**（`path` 模式）与 **阿里云 OSS / 腾讯云 COS**（`virtual-host` 模式），按 `x-amz-meta-sha256` 自动跳过已上传对象 |
| `worker/download-router.mjs` | 边缘分流 Worker：`200 OK` 无重定向直出 `/catalog.json` 与 `/SHA256SUMS.txt`；`/dl/<key>` 按 `CF-IPCountry` 智能分流（大陆 302 预签名 / 全球 R2 流式传输并完整支持 `Range` 断点续传）；`/r2/<key>` 强制 R2 直出；`/health` 只读健康检查 |
| `worker/github-dispatcher.mjs` | 可选 Cloudflare Cron Worker：按固定 15/30 分钟节奏精确触发 GitHub `workflow_dispatch` |
| `worker/wrangler.example.jsonc` | Wrangler 部署配置模板 |
| `workflows/sync-mirror.example.yml` | 公开镜像仓开箱即用的 GitHub Actions 同步工作流 |

---

## 桌面客户端版本选取与归档规则

Windows Codex 的两条 `codex-msix` 目标分别对应 [OpenAI 官方离线部署文档](https://learn.chatgpt.com/docs/enterprise/windows-deployment)列出的 `x64` 与 `Arm64` 官方安装包源。

- **元数据与一致性核验**：每次探测都会核对包标识、架构、包版本、体积与 `ETag`。只有当版本源的构建号匹配时才采用内部应用版本号，否则采用已确认的同包版本标签或四段 MSIX 包版本号；下载期间若远端文件发生变化，立即中止本轮同步。
- **当前版与历史版（`desktopVersionLimit`）**：`entries` 记录各平台当前推荐版本，`history` 按客户端和平台归档历史稳定版（`desktopVersionLimit` 取值 `1..=5`，默认 `5`，含当前版本）。Sparkle 源从新到旧选取完整稳定版安装包，自动跳过增量包、预发布通道与重复摘要（单轮最多检查 20 个候选，归档地址返回 `404`/`410` 时继续向后探测）；仅暴露当前包的上游源随历次同步自动沉淀历史版本。命令行工具与 Claude Code 运行组件保持单版策略。
- **`catalog.json` 字段规范（`schemaVersion: 1`）**：桌面条目除 `version` 标签外，按已核验的上游元数据输出可选的 `appVersion`、`packageVersion` 与小写 `packageFormat`（无法确认时省略；Windows Codex 三段标签对应应用版本、四段标签对应 MSIX 包版本；Sparkle 分别对应短版本与构建号）。清单摘要始终覆盖完整的 `catalog.json` 原始字节。
- **五版本去重与排序**：每个客户端与平台最多保留 5 个不同 SHA-256 的独立稳定版。已知应用版本的条目优先并按应用版本降序排列（同一应用版本仅保留最高包修订号）；未知应用版本的条目按可比较的包版本排序补齐剩余槽位（不可比较时保留归档发布顺序）。某平台可用稳定版不足上限时，顶层 `desktopHistory` 数组会记录其 `id`、`platform`、`available`、`limit` 与 `note`。历史条目仅引用按版本归档的镜像地址，即使启用 `--include-official-fallback` 也不会向 `history` 写入滚动更新的官方直链。
- **包修订隔离与防覆盖保护**：当应用版本与包版本均已确认且主标签采用应用版本时，镜像对象名自动附加包修订号；同一修订若出现摘要变化，探测器立即报错停止，绝不静默覆盖既有归档对象。上游滚动源短暂回退至已淘汰的旧包修订时自动跳过；探测与下载间隙发生上游发版或网络中断时，仅重试受影响的目标。清理存储桶对象或 GitHub Release 附件前，请同步裁剪 `state/manifest-state.json` 中的 `history` 并重建清单。
- **传输安全与限额护栏**：探测器逐跳校验 HTTPS 地址并在连接阶段核验解析出的全部 IP（仅对带摘要的 Microsoft Store 交付请求放行指定交付主机的 HTTP 地址）。单次元数据上限 2 MiB、Store 元数据上限 4 MiB、单包下载超时 15 分钟、单包体积上限 2 GiB。单目标临时网络故障记入 `failed` 并保留原槽位；全部目标失败或离线 MSIX 架构/摘要校验异常时以非零退出码告警。

### 兼容源的镜像授权

管理器的兼容预检脚本默认仅信任指定 GitHub 镜像仓。如需同时授权 GitCode 或 Cloudflare Worker 分发域名，可在管理器仓库配置与镜像构建端一致的 `MIRROR_GITCODE_REPO` 或 `MIRROR_WORKER_BASE_URL`；启用国内对象存储 302 跳转时，同步配置 `CN_S3_ENDPOINT`、`CN_S3_BUCKET` 与 `CN_S3_ADDRESSING_STYLE`（默认 `virtual-host`）。预检脚本会严格校验仓库路径与跳转主机白名单。配置上述环境变量不会自动开启正式签发；仅当首次预检时远端兼容清单返回 `404` 才会以序号 `1` 生成本地预览，已签名源出现资源缺失仍会立即中止。

---

## 快速部署步骤

### 轨道 1：\$0 搭建公开 GitHub 镜像搬运仓

1. 在你的 GitHub 账号下新建一个**公开仓库**（例如 `your-org/cca-app-mirror`——公开仓享有免费不限分钟的标准 GitHub Actions 与单文件 ≤ 2 GiB 的 Releases 免费托管）。
2. 将本目录（`mirror-kit/`）中的 `scripts/`、`worker/`、`upstream-sources.example.json`（改名为 `upstream-sources.json`）与 `workflows/sync-mirror.example.yml`（放到 `.github/workflows/sync-mirror.yml`）复制到新仓。
3. 在 `upstream-sources.json` 中核对并启用你需要镜像的目标端。
4. 在新仓的 **Actions** 页手动触发一次 `Sync Official Installers Mirror`，仓库会自动：
   - 拉取官方包并计算精确体积与 SHA-256；
   - 发布原样安装包到 **GitHub Releases**；
   - 生成并提交 `catalog/catalog.json`、`catalog/SHA256SUMS.txt` 与 `catalog/catalog.sha256`。
5. 在 `CCA-App-Manager` 中默认已内置：
   - **GitHub 官方源**（`https://raw.githubusercontent.com/<owner>/cca-app-mirror/main/catalog/catalog.json`）
   - **GitHub 镜像 · `gh-proxy.com`**（第三方 GitHub 代理前缀，国内用户无需手动填代理地址即可下拉切换；下载后强制校验精确体积与 SHA-256，失败绝不静默切换）
   - 如需接入 **GitCode 国内源**（适合 `CCA-App-Manager` 本体或中小体积安装包；注意 Codex Windows MSIX 约 694 MB，可能超出 GitCode 单附件上限，超大包推荐走 GitHub 镜像代理或下方轨道 2 R2/OSS/COS），`build-catalog.mjs` 的 `gitcodeRepo` 参数会自动生成 `api.gitcode.com` 附件下载链接并把 `api.gitcode.com` / `gitcode.com` / `file-cdn.gitcode.com` 加入 `allowedRedirectHosts`。

---

### 轨道 2（阶段 1）：\$0 接入 Cloudflare R2 + Worker（零流量费直出）

1. 在 Cloudflare 控制台创建一个 R2 存储桶（免费额度 10 GB 存储、1000 万次/月读取、**\$0 出站流量费**）并生成 R2 S3 API Token。
2. 在公开镜像仓的 **Settings → Secrets and variables → Actions** 配置：
   - **Variables**：`MIRROR_WORKER_BASE_URL`（你的自定义域名，如 `https://dl.example.com`）、`R2_ENDPOINT`（`https://<account-id>.r2.cloudflarestorage.com`）、`R2_BUCKET`
   - **Secrets**：`R2_ACCESS_KEY_ID`、`R2_SECRET_ACCESS_KEY`
3. 复制 `worker/wrangler.example.jsonc` 为 `wrangler.jsonc`，填好 `bucket_name` 并绑定自定义域名，执行 `npx wrangler deploy`。
4. 验证接口：
   - `GET https://dl.example.com/health` → 返回 `{"ok":true,"r2Bound":true,"cnS3Configured":false,...}`
   - `GET https://dl.example.com/catalog.json` → **必须返回 `200 OK`（无 302 重定向）**
5. 在 `CCA-App-Manager` 中添加自定义源，只需填写 `https://dl.example.com/`（客户端会自动补全 `/catalog.json`），或在下游定制发行版的 `CCA_FLAVOR_CONFIG` 中配置：
   ```json
   {
     "catalogManifestUrl": "https://dl.example.com/catalog.json",
     "mirrorBaseUrls": ["https://dl.example.com"]
   }
   ```

---

### 轨道 2（阶段 2）：流量放大后接入国内阿里云 OSS / 腾讯云 COS（客户端零改动）

当中国大陆下载量提升、希望进一步拉满大陆直连速度时：

1. 在阿里云 OSS 或腾讯云 COS 创建私有读写存储桶（开启 S3 兼容接口，默认保持**私有桶**，不要公网匿名读以防被盗刷）。
2. 在公开镜像仓配置 `CN_S3_ENDPOINT`（如 `https://oss-cn-hangzhou.aliyuncs.com`）、`CN_S3_BUCKET`、`CN_S3_REGION`、`CN_S3_ADDRESSING_STYLE=virtual-host` 及对应密钥 Secret；`build-catalog.mjs` 会自动把 `<bucket>.<endpoint-host>` 写入 `catalog.json` 的 `allowedRedirectHosts`，满足 `CCA-App-Manager` 严格的跨源重定向白名单。
3. 在 Cloudflare Worker 同步配置 `CN_S3_*` 变量与密钥（密钥用 `wrangler secret put` 写入）：
   - 大陆访客请求 `/dl/<key>` 时，Worker 自动按 `CF-IPCountry == "CN"` 签发 **15 分钟有效期的 AWS SigV4 预签名 URL（302 跳转）**，客户端直连国内高速桶并严格复验 `sizeBytes` + `SHA-256`；
   - 海外访客继续走 Cloudflare R2，保持零出站流量费；
   - 已分发的 `CCA-App-Manager` 客户端**无需发新版本、零代码改动**即可自动生效。
