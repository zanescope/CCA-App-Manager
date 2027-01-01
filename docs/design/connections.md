# 客户端接口配置与发行版定制

[架构设计](../ARCHITECTURE.md) · [验证与交付标准](../TESTING.md) · [客户端快捷入口](client-portal.md) · [桌面插件交互](desktop-plugin-ux.md)

`CCA-App-Manager` 在「配置接口」（Tab 3）统一管理四个连接目标：**Codex（Desktop 与 CLI 共用一套配置）**、**Claude Desktop**、**Claude Code** 以及 **Antigravity App（支持 OpenAI 兼容协议与 Gemini/GenAI 协议）**。变更预览、档案保存、切换确认与崩溃恢复均由工作台调度 [connections 引擎](../../crates/engines/connections) 完成。

## 本机 HTTP 网关的四道检查

在开启自定义端点（`allowCustomEndpoints == true`）的构建中，用户可在 Tab 3 直连本机无 TLS 推理服务（如 Ollama、LM Studio、vLLM、llama.cpp），全链路受以下四道安全护栏保护：

1. **来源与授权隔离**：仅允许用户在 Tab 3 界面**手动录入并显式确认**本机 HTTP 地址；一切外部入口（编译预设、`cca://` 深链、`ccswitch://` 兼容导入及本机公开配置同步）一律强制维持公网 HTTPS，即便外部链接引用已存档案 ID 也绝不允许借此激活本机 HTTP。
2. **原始字面量校验与输入期防误清**：在交给 URL 解析器前先检查原始 `authority` 字面量——精确限定主机名为 `localhost`（大小写无关，严格拒绝带尾点的 `localhost.` 与 `*.localhost` 子域）、`127.0.0.1` 或 `[::1]`；省略端口等价于标准 `80` 端口，显式端口须为十进制 `1..=65535`，一律拦截变形 IP、局域网地址、URL 内嵌用户信息、查询串与 `#` 片段。前端支持逐字输入过渡态（如输入途中的 `http://local` 或 `http://localhost:`，提交时须补全合法地址）；**即便用户先填了 `local` 或 `localhost` 等本地占位密钥再逐键输入回环地址也不会触发误清空**，而写在 URL 路径段中的密钥（含多层 URL 编码）仍会被即时拦截。
3. **同源改路径免重输、跨源强制换钥**：按当前选定档案 ID 提取已存密钥——仅当新旧地址的**同源三元组 `(协议, 主机, 有效端口)` 完全一致**时，调整路径段才允许免重输复用密钥（例如 `http://LOCALHOST:80/v1` 改为 `http://localhost/proxy/v1`）；一旦变更协议、主机名或端口（`localhost` 与 `127.0.0.1` 视为不同来源），立即强制重新输入 API 密钥，且连接核验严格绑定当前档案代次与协议。
4. **直连回环传输、同源跳转放行与零后台嗅探**：本机回环请求强制绕过系统代理直连核准回环 IP；解析 `localhost` 时自动剔除 macOS `/etc/hosts` 默认附带的 `fe80::1%lo0` 链路本地地址，出现任何其他非回环解析结果立即判败。用户在界面主动发起的连接核验与模型列表读取允许同源路径重定向（如 FastAPI/vLLM 常见的补尾斜杠 `307`），跨源跳转一律阻断；**本机线路全面禁用后台静默端口嗅探与定时余额轮询**。

相关实现见[前端输入校验](../../src/features/connections/routeValidation.ts)、[字面量端点策略](../../crates/foundation/endpoint-policy/src/lib.rs)、[档案同源复用](../../crates/engines/connections/src/switch/provider_library.rs)与[固定地址传输层](../../crates/foundation/http-transport/src/lib.rs)。

## Antigravity 的官方与网关线路

Antigravity 的 `Official ⇄ Provider` 切换遵循单一事实源（SSOT）：`ProviderLibrary` 加上系统凭据库是所有已存第三方档案与密钥密文的唯一持久权威源，`current.json` 登记当前已提交槽位与受管字段恢复依据。用户在端内切换线路后，工作台读取连接状态时会实时联合校验门户路由指针与同代凭据，绝不只看静态收据或单凭 `config.json` 中的 `gateway.enabled` 猜测当前生效线路。

| 运行模式 | 生效配置与凭据位置 | 切回官方订阅的行为 |
| --- | --- | --- |
| **Windows 已装进程内门户（绑定系统凭据库）** | `flavors/<hash>/antigravity-portal-route.json` 仅记录槽位、规范化 URL、`wireProtocol`、模型、凭据引用与代次等非机密路由元数据；**受管 `~/.gemini/config/config.json` 不留存明文 `gateway.apiKey`** | 门户经用户确认后重启 `language_server`，就绪后原子更新路由指针；切回官方后仍可在凭据库安全保留待用网关 |
| **无受保护门户的原生模式（含 macOS、Linux 及未装门户环境）** | 宿主直接读取 `~/.gemini/config/config.json` 中 `gateway` 对象的 `enabled`、`url`、`wireProtocol` 与明文 `apiKey` | 精确还原受管 `gateway` 字段以回到 Google 官方登录，100% 保留用户另装的插件与其他无关配置 |

- **同代绑定与失配零外发安全阻断（R1 / R7）**：网关 URL、`openai` / `genai` 协议与 API 密钥严格绑定同一代次（先写妥受保护凭据并回读确认可用，再发布路由指针；渠道目录哈希严格使用 `flavor_id` 原始字节派生）。Windows 冷启动时，宿主主进程核验 `portal-<sha256>.node` 摘要后同步调用 `readCredential`（Win32 `CredReadW`）读取同代密钥注入 `AGY_LLM_GATEWAY_*` 环境变量。**若当前选定网关但凭据缺失或代次失配，门户会将网关指向本地零外发阻断端点 `http://127.0.0.1:0`**——既不向旧第三方网关发包，也不静默剥离环境变量退回 Google 官方 OAuth，同时保持主窗口与门户面板正常渲染供用户一键重填密钥或切回官方。
- **卸载门户或完整还原前的原生配置平滑交接**：单独移除进程内门户或完整还原原版时，工作台在提交 `app.asar` 改写前预检路由指针、凭据与 `config.json` 结构（存在无法识别的外部网关篡改时立即在改包前阻断）。若用户此前在端内处于第三方网关（此时 `config.json` 中 `gateway.enabled` 仍为 `false`），仅在核验确属受管同代线路后，才会在退回原生模式时按同一笔 WAL 事务回执将 `gateway.enabled` 恢复为 `true`、写回同代 `apiKey` 并同步受管收据（提交阶段二次复核指针，现场一旦并发变化立即停止覆写）。
- **外部手写网关的确定性加密保全**：首次接管用户手写的外部 `config.json` 网关前，若其中含非空 `apiKey` 且不属于已提交的受管配置，引擎会将其加密备份至确定性非机密凭据槽并回读确认（按内容去重最多保留最近 **5 条**，可通过 `preserved_external_gateways` 核查）；点击「切回官方」时始终纯粹切回 Google 官方登录，绝不自动重开外部第三方网关。

相关实现见[门户路由发布](../../crates/workbench/src/coordinator/antigravity_portal.rs)、[移除前预检与交接](../../crates/workbench/src/coordinator/connections/gateway.rs)、[外部网关加密保全](../../crates/engines/connections/src/switch/provider_library/portal_key.rs)及[还原投影回归](../../src-tauri/tests/antigravity_restore_projection.rs)。

## 双槽位事务、凭据库分片与恢复协议

- **跨进程配置锁与两阶段提交恢复**：变更预览完整列出目标槽位、目标主机、受影响文件、受管字段与会话历史同步范围，签发绑定本次配置与历史快照的一次性确认票据。提交前在跨进程配置目录独占锁内重读磁盘并复核当前发行版端点策略。每个 `(客户端, 物理配置根)` 独立维护槽位身份；第三方密钥与配置恢复快照存入操作系统凭据库（或 Linux 用户显式启用的本地加密库），公开 WAL 仅记录槽位指针、摘要与恢复标识。提交决定落盘前中断可完整回滚；提交决定持久化后中断，恢复入口在锁内按同一份已授权意图幂等补齐配置写入、审计与暂存清理（若现场文件已被外部改成第三种状态则暂停恢复并完整保留外部改动；若在锁定配置下已失去原服务商授权，用户仍可单独预览并确认切回官方槽位）。
- **凭据库分片存储与 Zstandard 自适应压缩**：[凭据库分片器](../../crates/engines/connections/src/vault/bank.rs)采用固定目录格式 `version: 1`，按每片 **2,560 字节**切分存储。对体积超过 1 片且 `<= 64 MiB` 的槽位快照与切换意图，引擎使用 Zstandard 试压缩，仅当压缩后总分片数确实减少时才在对应代次记录 `zstd` 压缩元数据（档案列表、独立密钥等小条目保持原始未压缩分片；读取时严格校验分片序号、压缩帧、原始长度与 SHA-256，还原一律输出原始字节；Windows 凭据库返回空间不足错误码 `8` 时明确报错提示，**绝不降级转存明文文件**）。
- **Linux Secret Service 与本地 `0700`/`0600` 加密凭据库**：Linux 默认通过当前用户 D-Bus 会话连接 [Secret Service](https://specifications.freedesktop.org/secret-service/latest-single/)（新建条目写入已解锁的默认持久集合，读取既有条目时跨集合匹配应用标识与不透明记录 ID；集合锁定、匹配歧义或缺少持久默认集合时拒绝写入系统库）。用户可在日志页点击「解锁系统钥匙串」（在文件锁外显式发起 D-Bus 解锁）；当无头环境、WSLg 或平铺窗口管理器缺少持久系统钥匙串时，勾选确认即可启用 `$XDG_DATA_HOME`（默认 `~/.local/share/CCA-Shared-State/linux-vault`）下的**本地加密凭据库**——目录权限 `0700`、独立主密钥与记录文件权限 `0600`，采用绑定槽位 AAD 的 `ChaCha20-Poly1305` 认证加密（同系统账户全权限本地进程可读；启用本地库不迁移或删除原钥匙串数据，遇到启用标记损坏、缺标记却有密文槽、权限异常、符号链接或解密失败时一律 Fail-Closed 停用并保留现场，详见 [vault/local.rs](../../crates/engines/connections/src/vault/local.rs) 与 [private_store.rs](../../crates/foundation/tx-engine/src/private_store.rs)）。
- **Codex 受管字段还原、最高代次 `state_*.sqlite` 发现与批量历史日志**：
  - **OAuth 与用户增量保护（R6）**：首次从官方切出时备份官方凭据，切回官方时优先保留宿主已自动刷新的最新 OAuth 令牌（仅在原文件缺失时才从受保护快照恢复）；跨会话切回官方或端内改 Key/改模型**仅回写受管字段**，100% 保留用户后增的 TOML 配置与注释、MCP 服务、插件及其他无关设置。
  - **动态最高代次 SQLite 与会话同步**：同步 Codex 会话归属时，[数据库选择器](../../crates/engines/connections/src/history/database.rs)同时扫描 `$CODEX_HOME` 根目录与 `sqlite/` 子目录，按无前导零正整数（`u64`）自动选取最高代次的 `state_<N>.sqlite`（两处存在同最高代次时一并同步；最高代数据库损坏时立即中止，绝不退回低代次旧库绕过检查），通过 SQLite Backup API 建立一致性快照后同步 `threads.model_provider` 与活动/归档 JSONL 会话首行。
  - **批量同步步骤日志**：[批量历史迁移器](../../crates/engines/connections/src/switch/codex_live/batch.rs)在配置根锁内先写入 `history-sync.json`，将 `plan.json` 与临时数据库快照落盘至 `sync-work/<tx>/` 后再改写 SQLite 与 JSONL 首行；崩溃重启后按已记录阶段自动前滚收尾或回滚并清理暂存目录。
- **Claude Desktop 商店虚拟化目录、休眠凭据完整性与多会话桶选择**：
  - Claude Desktop 在独立的 `Claude-3p/configLibrary` 管理第三方网关配置。管理器按当前选中副本精确隔离 Windows MSIX 商店版虚拟化 `LocalCache` 目录与官网/便携非打包目录（尚未选定副本且检出多套目录时强制先核对副本）；运行在非打包 `Claude.exe` 进程内的原生门户模块严格绑定非打包配置目录。
  - 切回官方时，管理器保留停用条目的操作系统密封凭据并在系统凭据库记录其完整性证明；切回第三方线路时重验现场，归属无法确认时在预览中显式列出 `inferenceGatewayApiKey` 字段交由用户确认。
  - Windows 跨官方与网关模式同步本地 Code 会话时，管理器按单侧非空候选列出账号/组织会话桶；存在多个候选时在「选择 Claude 会话同步范围」中显式指定来源与目标桶（唯一候选自动选定，目录变动后须重新预览，绝不盲猜；macOS 各模式独立保留各自的 Code 历史）。
- **四端统一删除档案与休眠凭据清退规则（严守 R6 / R7）**：
  - **禁在第三方激活态删空最后档案**：四个连接目标在删除**最后一条**已存档案前均须处于（或先切回）官方槽位。库中仍存在其他档案时，删除当前活动档案会记录脱离代次 `detached_revision`——既完整保留切回官方所需的受管字段收据（R6），又严禁将当前会话悄悄借用给同地址或同模型的其他档案密钥（R7；Windows 受保护门户仍在使用该档案时直接提示先切回官方或切至其他档案）。
  - **官方态彻底退订与防复活清理**：在官方槽位下退订已删除或已脱离的关联档案时，四端统一从凭据库擦除对应的 `slot`、休眠网关记录（`dormant-gateway`）及匹配的待应用草稿槽（`-pending`）；**Claude Desktop 同时原子删除 `Claude-3p/configLibrary` 下受管 UUID 配置文件及其 `_meta.json` 索引项**（完整保留其他非受管条目），彻底杜绝端内点击 `1P → 3P` 复活已删档案与密钥。
  - **仅暂存档案删除与脱离态中断重放**：删除仅处于暂存态的档案不干扰其他存活档案及其在途草稿。当已脱离档案的 Codex 执行切回官方并在游标更新后中断时，恢复流程校验原事务游标预像、摘要与前后代次，按原历史归属完成收尾并保留切线后新增对话（批量历史重放拿锁后二次复核宿主进程已退出），详见[连接清退回归](../../crates/engines/connections/tests/switch/retirement.rs)。

## 桌面操作契约与运行中切线

打开 Tab 3 后，`get_build_flavor` 读取公开的发行版配置，`get_connection_status` 只读查询当前槽位、已保存的服务商与待恢复状态（现有客户端配置无法辨认时显示「当前槽位尚未识别」）。

| 用户操作 | 桌面契约与事务保证 |
| --- | --- |
| **保存配置** | 将配置存入系统凭据库并保持客户端当前生效线路不变；成功后按返回的 `savedProfileId` 选中该项，未生效项在下拉列表标为「待应用」（同名同地址档案亦按唯一 ID 区分）。 |
| **应用配置** | 四端共用入口（同源改路径免重输密钥，跨源强制重输）；核验客户端进程与配置合法性后在同一事务内完成保存与应用。Windows 定制构建开启「插件自动更新」时，保存配置会补装缺失插件，应用网关配置成功后会按本地兼容策略与 SHA-256 自动补装或更新过期插件（主动卸载插件会同步关闭该客户端的自动更新；还原官方、事务恢复与外部导入不触发自动装插件）。 |
| **无损还原** | 在右上角「…」菜单选择「无损还原」，确认后精确还原客户端原有受管连接配置，同时保留系统凭据库中已保存的网关档案。 |
| **查询余额** | 配置实时余额的发行版可在官方订阅下只读查询已保存的同源网关账户（工作台优先查当前所选保存项，每次启动首次查看该身份时自动查一次，手动刷新冷却 5 秒；网关激活时固定查询实际生效代次）。 |
| **预览与确认切换** | `preview_connection_switch` 返回文件动作、受管字段差分与 5 分钟有效的一次性随机票据（新密钥送入后端后前端立即清空密码框）；`confirm_connection_switch` 消费最新匹配票据并在锁内重核进程与磁盘，检查失败同样作废票据；取消调用 `discard_connection_preview`。 |
| **崩溃恢复** | `recover_connection_switch` 复核客户端进程、现场配置一致性及当前发行版授权，按持久化提交决定回滚或幂等收尾。 |

- **Codex 原侧栏运行中无重启切线**：Windows 定制构建的 Codex 原侧栏与管理器共用同一配置根协调锁、系统凭据库、`current.json` 活动槽位与 `pending.json` 恢复入口。端内预览绑定配置根、窗口、当前 `app-server` 连接与用户配置层版本；确认后先在凭据库持久化受管字段前后值与待恢复标记，再通过 `config/batchWrite` 原子更新新会话的默认线路、模型与受管提供商表（切回官方时清除受管表并恢复原模型设置；若回执丢失，恢复流程自动比对磁盘受管字段完成幂等收尾）。
- **Linux 单次进程确认（`processReview`）与退出互斥守卫**：当 Linux 桌面进程路径因沙箱不可读时，切换确认与恢复支持附带 90 秒有效期的单次 `processReview` 票据（提交前若进程已退出则走常规流程，出现新 PID 或路径变可读立即恢复拦截）。用户在界面切换安装副本时，未派发的联动同步与自动装插件立即取消；管理器自更新排他退出预约与档案保存、导入、删除、切线及恢复严格互斥。

## 端内插件余额刷新、线路判定与密钥管理

### 余额定时/回合刷新与统计请求头

- **刷新节奏与多窗口缓存共享**：Windows 进程内插件初始化时查询一次，前台展开面板每 **5 分钟**（从主进程实际发包时刻起算，向面板返回剩余等待时长，最小重试间隔 1 秒）刷新一次，手动刷新最短间隔 **5 秒**；前台检测到一轮对话正常生成结束且主输入框恢复空闲后，延迟至少 **1.5 秒**自动刷新一次（距上次查询至少间隔 **15 秒**；主动停止、报错、草稿非空、切换会话或窗口失焦均取消等待，全程仅检查界面状态标记，绝不读取对话正文）。同进程多窗口按账户身份共享结果，工作台或客户端失焦/最小化（Windows 下每 500 ms 本地补查窗口状态，零网络请求）或开启隐私模式时立即隐藏余额文字、悬停提示与读屏属性。
- **配置目录事件驱动更新**：三端插件启动时读取默认线路，随后监听配置目录文件变更（合并 120 ms 内连续写入与原子替换），重复展开面板、切回窗口或对话结束均不重复轮询磁盘配置。
- **插件余额统计请求头**：仅端内插件发起的余额 GET 请求携带以下三个固定统计头（管理器自身余额查询与模型核验均不携带；命中缓存不发包，并发合并仅记录实际触发原因）：

| 请求头 | 取值范围 |
| --- | --- |
| `X-CCA-Source` | `plugin` |
| `X-CCA-Client` | `codex`、`claude`、`antigravity` |
| `X-CCA-Refresh-Reason` | `startup`（初始化）、`open`（展开面板）、`focus`（回到前台）、`timer`（定时）、`turn`（对话完成）、`manual`（手动）、`switch`（切线后主动查询）、`auto`（未细分自动查询） |

### 三端插件线路判定

面板右上角状态徽标固定展示五种状态之一，严格以客户端实时生效配置为准（已保存档案有余额不代表当前正处于网关线路；仅当客户端明确处于未登录态时，官方线路后附「（未登录）」）：

| 客户端实时状态 | 右上角徽标 | 当前线路文案 | 底部主切换按钮 |
| --- | --- | --- | --- |
| 官方模式，确认无已存网关档案 | `未配置` | `官方订阅` | `切换至网关`（禁用） |
| 官方模式，已有保存网关档案（含密钥缺失或失效） | `未启用` | `官方订阅` | `切换至网关` |
| 网关模式，同源验证记录匹配且有效 | `使用中` | `<品牌名> 网关` | `切回官方订阅` |
| 网关模式，密钥尚未核验或验证服务暂不可达 | `使用中` | `<品牌名> 网关（未验证）` | `切回官方订阅` |
| 网关模式，确认本地密钥缺失或经独立核验确认失效 | `密钥无效` | `<品牌名> 网关（不可用）` | `切回官方订阅` |
| 无法读取实时线路，或实时状态与切换记录冲突 | `线路未知` | `—` | `切换线路`（禁用） |

首次配置或换钥验证通过提交后，网关地址与密钥指纹按 `(客户端, 定制配置, 验证接口)` 隔离保存在系统凭据库（切回官方不清除，再次切回同地址同密钥网关时直接复用；同源核验明确拒绝密钥时立即撤销指纹并清除旧缓存金额，临时超时则保留内存中上次成功金额与原更新时间）。

### 在插件内首次配置或更换密钥

点击状态徽标左侧齿轮可在原面板封闭 Shadow DOM 内展开「网关配置」（5 分钟编辑凭证绑定发起窗口、操作模式与配置摘要，预加载脚本无权指定验证地址或写盘路径）：

- **首次配置与待应用暂存**：未配置态自动选用当前客户端唯一匹配的预设或显式默认预设（Antigravity 双协议并存且未指定默认项时优先选唯一 OpenAI 兼容预设），保存至待用档案而不打断当前官方线路。网关使用中换钥或改模型时，验证通过的新凭据先暂存至系统凭据库，当前会话继续使用原凭据；用户可在「待应用」中选择立即应用、下次冷启动自动应用或一键撤销（详见[共享面板日常操作](desktop-plugin-ux.md#共享面板日常操作与待应用机制)）。
- **细粒度验证分类与并发配置保护**：提交新密钥时严格区分密钥明确无效、无分组访问权限与网络暂不可验（三种异常均不写盘）；若开启隐私模式打开编辑框、随后解除遮罩收到模型 `not-listed`，面板完整保留已输入的新密钥并将焦点移至确认按钮。Codex 换钥完整保留宿主并发更新的市场、插件与 MCP 设置，仅对「已提交、纯改密钥且无需迁移历史」的未结事务支持在核对时自动补写。

## 受限深链导入与外部配置同步

### 1. 原生 `cca://` 受限深链

桌面安装包注册 `cca` 协议（Windows / Linux 通过单实例热转交，macOS 通过系统 Open URL 事件；原生端仅向主窗口发送无参唤醒通知，前端统一调 `get_pending_connection_import` 拉取脱敏摘要，请求有效期 **5 分钟**，外部链接永不可携带 API 密钥或确认票据）：

| 操作类型 | 标准深链示例 |
| --- | --- |
| 切回官方订阅 | `cca://switch-mode?app=codex&mode=official` |
| 切至已保存服务商 | `cca://switch-mode?app=claude-code&mode=provider` |
| 导入发行版公开预设 | `cca://import?app=claude-desktop&preset=team-route` |
| 导入公开 HTTPS 接口与模型 | `cca://import?app=codex&baseUrl=https%3A%2F%2Fapi.example.com%2Fv1&model=example-model` |
| 公开参数供应商导入 | `cca://v1/import?resource=provider&app=claude-desktop&endpoint=https%3A%2F%2Fapi.example.com&model=example-sonnet&opusModel=example-opus&haikuModel=example-haiku` |

`app` 支持 `codex`、`claude-code`、`claude-desktop`（兼容别名 `claude`）与 `antigravity`（兼容别名 `agy`）；任何携带密钥、脚本、内嵌配置、URL 用户信息、片段、未知/重复参数或非根路径的请求均按无效请求拒绝。用户须在管理器密码框内补填密钥并通过 `preview_connection_import` → `confirm_connection_switch` 显式确认后才落盘生效。

### 2. 同步本地已有配置与 CC Switch 兼容导入

- **只读同步已有配置**：右上角「… → 同步已有配置」支持从本机四端配置文件及 CC Switch 默认目录只读提取已获当前发行版授权的公网 HTTPS 接口地址、协议与模型（不从外部应用数据库提取密钥；若与管理器内唯一一条同地址、同协议、同模型映射档案完全匹配可直接复用已存密钥，其余标为「待补密钥」）。Codex、Claude Desktop 与 Claude Code 还支持在此粘贴含 `apiKey` 的 `ccswitch://v1/import` 链接或选择 `<= 1 MiB` 的 JSON 配置包（单对象或同客户端最多 32 条数组）一键存入系统凭据库而不改变当前生效线路：

```json
{"app":"codex","endpoint":"https://api.example.com/v1","model":"example-model","apiKey":"EXAMPLE_ONLY"}
```

- **可选 `ccswitch://` 协议接管**：「… → CC Switch 配置导入」默认关闭，按本机用户与发行版独立持久化（适用于 Codex、Claude Desktop 与 Claude Code，其中 `app=claude` 按 CC Switch 规范映射为 Claude Code）。用户在弹窗点击「开启接管」并在 Windows 默认应用中将 `CCSWITCH` 关联到本管理器后（每次启动自动复核系统默认关联状态，失效时在通知区温和提醒；点击「撤销接管」即停止接收并清除提醒）：
  - 在 Windows 上，“开启接管”只打开本发行版的接收偏好。“打开 Windows 设置”才登记候选。Windows 可能直接选定唯一候选，也可能要求用户手动选择。界面同时核对系统选择的 ProgID 和可执行文件路径。同一发行版的另一目录副本不会因此显示已接管，也不能改指或撤销现存持有者。需要换目录时，先在原副本撤销接管。
  - 撤销会清除待确认的兼容导入，并撤下可验证为本发行版、本路径所有的候选。完整卸载也请求清理当前用户下的同一登记。保留 Windows 用户选择、其他应用的打开命令与其他副本，应用不主动把默认值写成任何程序。原处理程序有效时由 Windows 重新解析，原先没有处理程序时允许回到未关联。若系统仍有显式指定的无效项，请由用户在默认应用设置中确认。
  - 点击受信任网站的「一键导入 CC Switch」链接（如 `ccswitch://v1/import?resource=provider&app=codex&name=Example&endpoint=https%3A%2F%2Fapi.example.com%2Fv1&model=example-model`）时，若携带有效 `apiKey`，密钥由原生端隔离暂存（前端仅获知布尔标记，有效期 5 分钟），用户可在确认框自定义密钥显示名称（留空优先采用扩展字段 `keyName`，否则按「域名 · 模型名」命名）并一键保存至系统凭据库，当前活动线路保持不变；
  - 管理器严格忽略任何外部脚本、内嵌配置文件、编号覆盖及自动启用参数。

## 四端无损互切矩阵与发行版定制配置

| 客户端 | 切至第三方网关时的受管改动 | 切回官方订阅时保留与清理的内容 |
| --- | --- | --- |
| **Claude Code** | 在 `~/.claude/settings.json` 受管认证、端点地址与模型角色映射，自动识别拦截 `apiKeyHelper` 冲突 | 100% 保留用户配置的 MCP、`hooks` 与权限策略 |
| **Claude Desktop** | 受管 `Claude-3p` 部署模式与 `configLibrary` 网关档案 | 保留官方登录与存活档案；已退订档案同步擦除受管 UUID 文件、`_meta.json` 索引与凭据槽 |
| **Codex Desktop / CLI** | 在 `config.toml` 受管 `cca_managed` 提供商与 `wire_api = "responses"`，按确认范围同步最高代 `state_*.sqlite` 与 JSONL 会话归属 | 优先保留最新 OAuth 令牌，完整保留语言偏好、项目配置、MCP 与 TOML 注释 |
| **Antigravity App** | 端点、`openai` / `genai` 协议与密钥同代绑定生效（受保护门户零明文落盘，原生模式写入 `config.json`） | 回到 Google 官方登录，完整保留用户安装的其他插件与无关配置 |

构建时未指定 `CCA_FLAVOR_CONFIG` 即生成默认中立构建（开放官方槽位、自定义公网 HTTPS 与手动本机回环 HTTP，不含预置服务商，且 `clientPortal` 为 `null`）。当 `allowCustomEndpoints` 设为 `false` 时，前后端在预览、确认与恢复全阶段严格校验 `allowedEndpointHosts` 与预设 HTTPS 主机白名单；`CCA_FLAVOR_LOGO_PATH` 相对路径统一相对于 `CCA_FLAVOR_CONFIG` 所在目录解析。以下为最小中立 `schemaVersion: 1` 配置模板：

```json
{
  "schemaVersion": 1,
  "flavorId": "example",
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
