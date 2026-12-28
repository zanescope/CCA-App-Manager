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
    ACT -->|轨道 2 · 阶段 1: \$0 流量费| R2["Cloudflare R2<br/>(10 GB 免费 / 零出站费)"]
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

## 桌面客户端的版本选择

Windows Codex 的 `codex-msix` 目标从 [OpenAI 官方离线部署文档](https://learn.chatgpt.com/docs/enterprise/windows-deployment)列出的 x64 和 Arm64 地址获取原包。已有镜像仓升级时，请同步 `scripts/`（含 `lib/`）及镜像工作流模板，将配置中旧的 Windows Codex 目标替换为示例里的两条 `codex-msix` 记录，保留原有 `state/manifest-state.json`。

- 每次探测都检查包标识、架构、包版本、大小与 ETag。只有版本源的构建号匹配时才采用应用版本，否则沿用已确定的同一包版本标签或使用四段 MSIX 包版本。下载期间文件发生变化时会停止本轮同步。
- `entries` 记录当前版本，`history` 按客户端和平台保存之前的安装包。`desktopVersionLimit` 可设为 1 到 5，默认 5，包含当前版本。Sparkle 每次从新到旧选取稳定版完整包，跳过增量包、预发布通道和重复内容。每次最多检查 20 个候选，归档链接返回 404 或 410 时继续检查更旧版本。只提供当前包的其他上游随每次同步积累历史。命令行工具和 Claude Code 运行组件沿用单版策略。
- `catalog.json` 保持 `schemaVersion: 1`。桌面条目保留原来的 `version` 标签，另按已核验的上游信息提供 `appVersion`、`packageVersion` 和小写 `packageFormat`。无法确认的字段省略。Windows Codex 的三段标签对应应用版本，四段标签对应 MSIX 包版本。Sparkle 分别使用短版本和构建号。旧管理器可忽略这些可选字段，清单摘要仍覆盖完整原始字节。
- 每个客户端和平台列出最多五个独立稳定版，相同 SHA-256 只保留一条。已知应用版本优先，按应用版本降序排列，同一应用版本只展示最高包修订。应用版本未知的条目填补余下名额，使用可比较的包版本排序，旧目录同一天混用两种构建号时保留发布顺序。某个平台不足五版时，顶层可选的 `desktopHistory` 数组列出其 `id`、`platform`、`available`、`limit` 和 `note`。历史包仅使用按版本归档的镜像路径，启用 `--include-official-fallback` 也不会把滚动更新的官方直链写入历史项。
- 应用和包版本均已确认且标签使用应用版本时，首次发布即在镜像文件名附加包修订号。旧对象保持不变，同一修订若变更摘要，探测器拒绝覆盖。滚动源短暂回到已淘汰的旧包修订时不重复下载，检查和下载之间升级或传输中断时仅重试受影响的目标。
- 请保留清单中引用的 Release 附件和存储对象。若删除旧文件或迁移镜像，请同步调整 `history` 后重建清单。已记录的同版本文件摘要变化时，探测器会停止，以免覆盖旧包。
- 探测器逐跳检查 HTTPS 地址，并在建立连接时验证解析出的全部地址。仅允许有摘要的 Microsoft Store 交付请求使用指定交付主机的 HTTP 地址。元数据每次限 2 MiB，Store 数据限 4 MiB，下载超时 15 分钟，单包最大 2 GiB。临时网络错误写入结果的 `failed`，保留原槽位并继续其他目标。全部失败、离线 MSIX 架构或摘要校验异常时返回错误。

### 兼容源的镜像授权

管理器的兼容预检默认仅接受指定 GitHub 镜像仓。若需要 GitCode 或 Worker 分发，需在管理器仓库单独设置与镜像构建端一致的 `MIRROR_GITCODE_REPO` 或 `MIRROR_WORKER_BASE_URL`。使用国内对象存储跳转时，还需设置 `CN_S3_ENDPOINT`、`CN_S3_BUCKET` 和 `CN_S3_ADDRESSING_STYLE`，寻址方式默认 `virtual-host`。脚本验证仓库、路径和精确跳转主机。修改上述配置不会启用签发。仅在首次预检的兼容清单地址返回 404 时，本地预览序号 1，已有签名的资源缺失仍会中止。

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
