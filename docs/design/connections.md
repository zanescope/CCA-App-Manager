# 客户端接口配置与发行版定制

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md) · [客户端快捷入口](client-portal.md)

M3A 的 [connections 引擎](../../crates/engines/connections) 覆盖 Codex Desktop / CLI、Claude Code 和 Claude Desktop。Tab 3 经 Tauri 调用工作台，工作台解析配置根、检查进程，并将编译进当前发行版的端点策略交给引擎执行。

## 首个切片的事务与恢复

预览返回槽位方向、目标主机、受影响的文件与字段、是否同步历史，以及绑定本次配置和历史的确认摘要。提交前在跨进程配置锁内重读。目标为第三方时，预览、确认和已提交事务的恢复均按调用方提供的端点策略核验 HTTPS 主机。返回官方时直接使用官方槽位。

每个客户端、配置根分别保存槽位身份。第三方密钥与配置快照保存在 Windows Credential Manager、macOS Keychain 或 Linux Secret Service。公开 WAL 只登记槽位指针、摘要与恢复标识。提交决定前中断可以回滚，提交决定持久化后，恢复入口按锁内的同一份意图补齐客户端写入，再完成审计和暂存清理。现场文件出现第三种内容时暂停恢复，保留外部改动。

Linux 通过当前用户的 D-Bus 会话访问凭据库。新条目写入已解锁的默认持久集合，查找既有条目时跨集合匹配应用标识和不透明记录标识，避免更换默认集合后丢失引用。条目锁定或存在重复匹配时返回错误，缺少持久默认集合时拒绝创建条目。各平台共用跨进程锁和两代快照发布机制。[Secret Service 接口](https://specifications.freedesktop.org/secret-service/latest-single/)

Codex 切出时保存官方凭据。API 使用独立提供商的 Bearer 凭据。切回时保留客户端已刷新的官方 OAuth，官方文件缺失时从受保护快照恢复。历史处理同时识别配置根与 `sqlite/` 下的 `state_5.sqlite`，使用 SQLite Backup API 保存本次所需备份，按会话身份修改 `threads.model_provider` 和活动、归档 JSONL 首行的提供商字段。已存在的其他提供商历史保留原归属，API 期间新建的本槽位会话随回切转入官方。完成后删除事务临时数据库副本。若客户端在管理器中断后重新运行，恢复时也会核对晚到的会话、移到归档目录的原会话及刷新的官方凭据。

API 激活期间，客户端从自身配置格式规定的字段读取第三方凭据。回官方时移除本工具写入的活跃明文密钥。Claude Desktop 使用独立的 `Claude-3p` 配置库，已由客户端原生加密的自有条目可保留为停用状态。工作台检查本机管理策略，以及 Windows 当前与历史数据目录；出现多个可能的配置根时提示核对。参见 [Claude Desktop 配置来源](https://claude.com/docs/third-party/claude-desktop/configuration-format) 和 [数据与凭据存储](https://claude.com/docs/third-party/claude-desktop/data-storage)。

## Codex 原侧栏运行中切换

固定 Windows 宿主的原侧栏通过已有本机 App Server 更新新会话的默认线路。管理器和侧栏共用配置根的协调锁、Windows Credential Manager 凭据库、`current.json` 活动槽位和 `pending.json` 恢复入口。运行中的切换保留登录文件和历史，后续管理器事务识别这类槽位并保留历史原有的提供商归属。[Windows 原侧栏切换验收](../acceptance/windows-codex-native-route-switch.json)

预览绑定配置根、宿主窗口、当前 App Server 连接、目标槽位和用户配置层版本。取消、重复确认和配置变更后的旧确认均无权提交。确认时重核发行版策略、活动线路和恢复状态，由 `config/batchWrite` 在用户配置层同批更新默认线路、模型和受管服务商表。切回官方按已保存的官方设置恢复模型及线路，并清除完整受管服务商表。API 密钥经宿主主进程交给现有 App Server。渲染侧只收线路标签、提示和当次预览凭证。[配置层读写契约](https://github.com/openai/codex/blob/rust-v0.171.0-alpha.13.2/codex-rs/app-server-protocol/src/protocol/v2/config.rs#L1111)

派发前在凭据库登记受管字段的变更前后值和目标槽位，持久化待恢复标记。回执丢失时，恢复比较磁盘上的受管字段，确认写入后发布活动指针并完成幂等审计。宿主仍运行且磁盘保留旧值时继续等待，宿主关闭后可通过管理器撤销未写入的准备。独立改动造成受管字段与两侧均不匹配时暂停恢复。清理前持久化最终槽位，保护已发布决定并支持再次清理。

## 引擎验收

2026-11-29 在 Windows 上以 `7649c6d` 为基线完成首个切片验收。工作区 Rust 回归通过 301 项，另行运行的原生凭据库测试通过。全部目标的严格 Clippy（`-D warnings`）、编译检查、格式检查、前端生产构建、8 项 Node 测试、38 项 React 测试和 7 组真实 Edge 回归均通过。历史差分中，Claude/Codex 的 216 个场景、Antigravity 两条入口各 326 个场景及 M2.1 的 41 个场景均与 Slice 3 基线一致。

正式回归通过引擎公开入口执行「官方 → API → 官方 → 已保存 API」。Codex 用真实 SQLite 和 JSONL 夹具核对凭据原始字节、历史归属、正文与归档，包括子进程在提交决定前后硬退出的恢复。Claude Code 与 Claude Desktop 分别核对用户配置、凭据或 Cookies、会话与历史文件。测试只使用合成账户资料。[切换回归](../../crates/engines/connections/tests/switch.rs) · [SQLite 与 JSONL 专项](../../crates/engines/connections/tests/history.rs)

Windows Credential Manager 的独立测试使用一次性应用条目，验证 8,193 字节的分块存取、覆盖、空值与删除。固定 Windows Codex 另已验证真实 OAuth 登录和切回官方后的额度读取。macOS Keychain 真机测试和其他宿主的真实账户登录按平台继续验收。[原生凭据库测试](../../crates/engines/connections/src/vault/tests.rs) · [Windows Codex 验收](../acceptance/windows-codex-native-route-switch.json)

Ubuntu WSLg 使用隔离的 GNOME Keyring 50 验证了原生二进制凭据的分块存取和清理。缺少默认集合、默认集合为临时会话集合或持久集合锁定时，写入均被拒绝，凭据库保持空白。Claude Desktop 事务验证了提交决定已落盘但审计未完成时的恢复、回切官方与重新启用已保存线路。合成官方配置、Cookies 和历史文件字节一致，公开事务文件和审计均通过脱敏检查。[Linux 原生事务专项](../../crates/engines/connections/tests/switch/linux_vault.rs) · [Linux WSLg 验收](../acceptance/linux-m3a-wslg.json)

## 桌面切换与验收

桌面切片以 `main` 的引擎提交 `f1b03b6` 为基线。打开 Tab 3 后，`get_build_flavor` 读取公开的发行版配置，`get_connection_status` 只读查询当前槽位、已保存的服务商与待恢复状态。现有客户端配置无法辨认时，界面显示「当前槽位尚未识别」。

Ubuntu WSLg 上以锁定版调试构建和真实 WebKit 窗口复验 Tab 3。取消预览保留文件，确认后才提交槽位。完全关闭管理器并重启后，可预览切回官方，也可直接预览已保存线路。测试对照合成 Claude Desktop 配置、Cookies 和历史，切回官方后逐字节一致。[Tab 3 实测记录](../acceptance/linux-m3a-wslg.json)

| 用户操作 | 桌面契约 |
| --- | --- |
| 保存配置 | 将配置保存到系统凭据库，保持客户端当前线路。保存成功后按返回的 `savedProfileId` 选中对应项，未生效的保存项在下拉列表中标为「待应用」。名称和地址相同的配置也按 ID 区分。 |
| 应用配置 | Claude、Codex 和 Antigravity 共用此入口。新建或编辑线路时，填写接口地址、模型和密钥后可直接应用。同一地址可复用所选配置的密钥。管理器检查客户端进程并验证配置，在同一事务内保存并应用，成功后选中生效的记录。表单不完整或所选配置已生效且无修改时禁用按钮。 |
| 无损还原 | 在「配置接口」右上角的「…」菜单中选择「无损还原」。确认后恢复客户端原有连接配置，保留已保存的网关配置。三端入口一致，未安装插件时仍可使用。 |
| 查询余额 | 已配置实时余额的 Windows 发行版可以在官方订阅下查询已保存的同源网关账户。工作台优先使用所选保存项，插件默认使用保存列表中首个符合条件的账户。网关生效时查询实际生效版本，尚未应用的修改不会改变查询账户。 |
| 预览变更 | `preview_connection_switch` 接受客户端和目标槽位。预览列出文件、动作、字段名称与是否同步历史。可显示的目标主机在隐私模式下隐藏。新密钥从密码框交给原生端后清空。 |
| 确认或取消 | `confirm_connection_switch` 只接受客户端和随机票据。原生端持有已预览的请求与摘要，并在配置锁内重新核对。每个客户端仅保留最新票据，确认消费一次，取消调用 `discard_connection_preview`，五分钟后自动释放。 |
| 恢复 | `recover_connection_switch` 检查客户端进程、配置一致性及当前发行版授权。界面根据结果重读状态，允许关闭进程或解决现场冲突后重试。 |

如果管理器在默认配置下提交了服务商切换，随后在配置或历史同步中断，锁定版会拒绝继续写入已失去授权的服务商。用户仍能点「预览切回官方」，查看影响并单独确认。引擎保留原事务，在独立恢复日志中登记这次官方切换，只将官方目标写入客户端。确认后再次中断时，恢复入口按持久化的提交决定回退或收尾。完成后保留已刷新的官方登录和应随槽位迁回的会话，并将被取代的旧切换记入审计。若中断发生在第三方线路 A 换到 B 期间，引擎核对两侧已记录的受管字段，保留用户同时编辑的主题和其他独立设置。

Claude Desktop 可用操作系统的安全存储对本地网关凭据重编码。回官方时，管理器保留停用条目的不透明凭据，并在系统凭据库中记录它的完整性证明。恢复第三方线路时会重验现场；凭据归属无法确认时，预览会列出 `inferenceGatewayApiKey` 字段，确认后写入所选线路的密钥。原值保存在受保护快照中，供下次回官方时还原。旧 V1 存档也能读取。新版本完成 Claude Desktop 回切后会写入带版本的槽位指针，旧引擎无法把依赖新完整性证明的休眠凭据当作已保存线路直接激活。[Claude Desktop 本地配置说明](https://claude.com/docs/third-party/claude-desktop/configuration-format)

`CCA_FLAVOR_CONFIG` 接受 schema v2 配置。Tab 3 使用 `flavorId`、`allowCustomEndpoints`、`alwaysAllowOfficialSubscription`、`allowedEndpointHosts`、`defaultPresetId` 和 `presets`。预设包含 `id`、`name`、`baseUrl` 和 `model`，可指定线路分组 `group` 及 Sonnet、Opus、Haiku、Subagent 模型。锁定版允许的主机由显式主机与预设 HTTPS 主机合并后精确匹配；构建拒绝关闭官方入口。打包配置中的其他功能段保留给后续切片，这次 IPC 只返回接口配置的公开字段。

正式回归入口包括 [Tab 3 组件测试](../../tests/frontend/connections.test.jsx)、[真实 Tauri 命令分派](../../src-tauri/tests/connections_ipc.rs)、[发行版构建测试](../../src-tauri/tests/build_flavor.rs)和[引擎恢复测试](../../crates/engines/connections/tests/switch.rs)。测试使用独立配置目录和合成凭据，核对预览、错误返回、审计记录与公开事务文件的可见内容。

2026-11-29 在 Windows 本地签收 Tab 3、六个桌面命令与构建期端点策略。冻结源码的 Rust 工作区全量回归通过 323 项，失败 0 项。默认忽略的 6 个入口中，5 个由父测试启动，Windows Credential Manager 一次性条目另行运行通过。`cargo fmt --all -- --check`、全部目标编译检查和 `cargo clippy --workspace --all-targets --locked --offline -- -D warnings` 均通过。

前端生产构建、8 项 Node 测试、50 项 React 测试（含 12 项 Tab 3）和 7 组真实 Edge DOM 回归通过。生产前端另在无头 Edge 中通过合成 IPC 走完双向预览和确认。默认配置和锁定配置分别编译，各通过 6 项发行策略回归。历史差分重放覆盖 Claude/Codex 的 216 个场景、Antigravity 两种入口各 326 个场景和 M2.1 门控的 41 个场景，均与已签收基线一致。

### 应用网关配置后的插件检查

Windows 定制构建工作台在 Claude Desktop、Codex 或 Antigravity 的网关配置成功生效后，只检查当前客户端。检查使用本地兼容策略、实际安装文件和工作台内置插件，同时比对助手路径与 SHA-256。插件缺失时安装，内容或绑定过期时更新，已一致时跳过写入。检查不会查询余额。记录的插件修订号更高、版本受限或无法可靠识别安装状态时，不自动覆盖。

在「高级工具」中可按客户端开关「插件自动更新」。默认开启，保留此前已关闭的选择。开启后，保存配置时仅安装缺失的插件，应用网关配置成功后检查插件并按需安装或更新。「配置接口」显示插件状态，右上角的「…」菜单保留手动安装、更新和卸载。主动卸载插件会关闭该客户端的自动更新，手动安装或更新不会覆盖这一偏好。还原官方订阅、事务恢复和外部导入不触发此检查。客户端重新运行时跳过写入。检查、安装或更新未完成时，工作台保留已生效的配置并给出单独提示。

### 余额刷新与隐私

工作台按当前配置 ID 请求余额。三端插件通过安装时固定路径和 SHA-256 的工作台助手查询，插件不能传入网址、配置路径或密钥。旧版配置沿用保存列表的只读映射，无需重新保存。构建内的余额端点须与网关配置同源，查询前后均核验账户与隐私状态，从不使用官方登录凭据。

插件初始化时查询一次，前台展开的面板每 5 分钟刷新一次。重新打开面板或切回窗口会复用间隔内的结果，查询失败也计入间隔。手动刷新最短间隔 5 秒。插件只在当前进程保留成功金额，右侧显示「充值」，悬停可查看更新时间。只有查询结果仍匹配同一账户时才复用上次金额。无可用余额时显示「查余额 · 充值」。移动或更换助手程序后需从新位置更新插件，重新绑定程序路径与摘要。

三端的 5 分钟间隔从主进程实际发起余额查询时算起。主进程在返回结果时告知面板还需等待多久。命中缓存、窗口重载或提前触发定时器时，面板沿用这次查询的截止时间，重试间隔最短为 1 秒。界面上的更新时间始终对应上次成功获取的金额。[余额定时刷新实测](../acceptance/portal-balance-timing-2026-12-23.md)

同一客户端的多个窗口共享查询。主进程记录每个窗口取得金额时对应的账户，账户标识只在本机主进程内比较。其他窗口查到不同账户时，旧窗口在下一次显示检查时隐藏原金额。隐私模式开启时不调用余额助手。解除隐私模式后，前台展开的面板按原定时限重新读取，用户也可手动刷新。

三端在前台检测到一轮对话结束后，等待至少 1.5 秒再刷新余额。插件面板可以保持关闭。连续完成的回合合并，距上次余额查询至少 15 秒。支持完成通知的 Codex 版本核对同一轮的开始和成功结束事件。Antigravity 观察唯一可见会话的主输入框从运行回到空闲。

Claude Desktop 在聊天或 Cowork 页面观察主输入框和回复状态。只有同一会话出现新回复、生成结束、回复操作栏出现且输入框恢复空闲时才刷新。检测只使用界面标记，不读取对话正文。主动停止、错误提示、输入草稿、切换会话或窗口失焦会取消等待。无法识别界面时仍可定时和手动刷新。[Windows 隔离实测](../acceptance/claude-turn-balance-2026-12-23.md)

三端定制插件启动时读取默认线路，之后按事件更新，没有固定的过期时间。配置不变时，重复展开、切回窗口和对话结束都不会重新查询默认线路。主进程监听配置目录，合并 120 毫秒内的连续写入，也能识别临时文件替换。切换线路或手动刷新会主动核对。监听不可用或读取失败时，下次展开会重试。余额请求和本机隐私检查仍按原有规则执行。

- Claude Desktop 监听桌面配置、网关配置库和接力文件。发起切换时重新核对可接力的对话和 Code 历史会话。
- Codex 监听本机配置、登录文件及 Windows 管理器的线路记录，收到账号变更或连接状态变化通知后重新核对。切换对话时单独更新会话信息。
- Antigravity 监听线路文件和用户网关配置。管理器保存了网关后，插件更新可用状态。正在运行的语言服务仍沿用原线路，直到切换成功。

详见[三端线路更新实测](../acceptance/portal-route-events-2026-12-23.md)。

工作台每次启动后仅在首次查看某个配置身份时自动查询一次。切换标签、恢复前台或重新显示余额时先核对当前账户，再读取进程缓存。没有定时查询，失败后由用户手动重试。手动刷新间隔 5 秒。没有成功记录且查询失败时显示「余额查询失败」。

### 三端插件切换进度

三端的切换确认、旧会话选择、切换进度和结果核对都以当前常规面板的实测高度为下限。底部操作栏靠下对齐。确认前的影响说明直接展示，窗口过小时可滚动查看全文。

常规面板把复制成功、待核对和错误反馈放在右上角，三个网页入口保持原位。带箭头的提示可展开查看完整说明，按 Esc 先收起说明。切换结果和余额查询分别处理，旧请求返回的失败不会覆盖新的操作结果。余额查询失败时保留当前账户上次核实的金额或网页入口。

确认后，线路栏显示目标线路。切换按钮在「正在切换，请勿关闭」前显示旋转图标，顶部徽标和侧栏入口显示「切换中」。在 Antigravity 中，鼠标悬停和读屏可了解密钥读取、语言服务重启及重试阶段。收起面板不取消操作。普通切换成功时只更新线路和徽标，不额外占用一行。

Antigravity 只有在宿主明确返回语言服务启动端口等待超时，且磁盘上的线路信息未改变时，才会重试一次。服务报告就绪后才保存新线路。若切换期间界面重新加载，新界面只读取本地切换状态，等待结束后恢复余额显示和线路操作。核对进度不发起余额请求。

工作台失焦或最小化后，余额文字、悬停提示和辅助功能信息一并隐藏。Windows 下每 500 毫秒补查一次本地窗口状态，不会因此请求余额接口。读取配置遇到短暂的目录锁冲突时，重试累计最多等待 430 毫秒。

## 受限深链导入

桌面安装包注册 `cca` 协议。打开链接会将一条外部请求送到 Tab 3。用户可以取消，也可以查看变更预览，并在核对客户端、目标主机、文件和影响字段后点击「确认切换」。导入新线路所需的 API 密钥在桌面的密码框中填写。浏览器历史和操作系统可能保留打开过的地址，生成链接时只填写下表中的公开线路参数。多个发行版共存时，由系统当前关联的应用接收链接并执行自身的发行策略。

| 操作 | 示例 |
| --- | --- |
| 切回官方 | `cca://switch-mode?app=codex&mode=official` |
| 使用已保存的服务商 | `cca://switch-mode?app=claude-code&mode=provider` |
| 导入发行版内的预设 | `cca://import?app=claude-desktop&preset=team-route` |
| 导入 HTTPS 接口和模型 | `cca://import?app=codex&baseUrl=https%3A%2F%2Fapi.example.com%2Fv1&model=example-model` |

`app` 指要修改连接槽位的目标客户端，支持 Codex、Claude Code 和 Claude Desktop。`claude` 兼容映射到 Claude Desktop。`preset` 引用当前发行版的公开预设 ID。自定义线路须同时提供 `baseUrl` 和 `model`。锁定版使用当前二进制内的主机白名单。重复字段、未知字段、片段、URL 内嵌认证信息和携带密钥或确认参数的链接按无效请求处理。

Windows Shell 在派发这些链接时会把空路径写成 `/`。原生接收器对 `portal`、`switch-mode` 和 `import` 接受原始空路径和单个根斜杠。接收时仍含子路径或多余斜杠的请求会被拒绝。`portal` 的查询串继续逐字匹配发行版为当前客户端生成的只读状态或切换动作。系统实际派发的复验见 [Windows 真实宿主验收](client-portal.md#windows-真实宿主验收)。

Windows 与 Linux 通过单实例转交接收热启动请求，macOS 使用系统的打开 URL 事件。原生端仅向主窗口发出空通知，首次打开和窗口已运行时都通过 `get_pending_connection_import` 读取最新请求。桌面事件不带参数。收件查询只提供原生生成的请求 ID、客户端、操作类型及发行配置中可公开的主机。用户自填地址的主机在正式预览中核对，避免链接借收件提示回显已有凭据。原始链接、模型及 URL 路径留在原生端。拒绝提示使用固定文案。

`preview_connection_import` 把该请求交给现有连接引擎，返回 Tab 3 使用的差分与一次性票据。`confirm_connection_switch` 在配置锁内重新验证现场和发行策略后才写入。外部链接不能携票据完成确认。导入请求从收件起有效五分钟。后到的链接、取消或过期会使旧请求及其确认票据失效。已保存线路按现行策略重新校验，官方槽位仍可单独预览和确认。

Windows 本地验收覆盖 MSI 中的 `cca` 注册和单 URL 启动命令、冷启动与双进程转交，以及原生 Tauri IPC 的白名单、票据撤销、切回官方和脱敏断言。生产前端使用隔离的 IPC 测试数据，在真实 Edge 中完成导入、预览、取消和确认。Ubuntu WSLg 已用默认和锁定两种配置的 DEB、RPM 包内入口验证协议冷启动及同窗口转发。锁定版 RPM 的入口也通过了 Tab 3 预览、确认和重启后的线路回切。重建后的两种 RPM 已在 Fedora 45 WSLg 通过 DNF 安装、普通用户协议启动和卸载。原生 Linux 实机和 macOS 的系统协议及宿主验收继续待验。[Linux 协议验收](../acceptance/linux-m3a-wslg.json)

2026-11-29 通过 Windows 本地切片验收。Rust 工作区通过 331 项，另通过独立的 Windows 双进程协议转交和系统凭据库专项。严格 Clippy、全目标编译检查和格式检查通过。前端通过 8 项 Node 测试、57 项 React 测试（含 7 项新增深链用例）和 7 组 Edge DOM 回归。默认配置和锁定配置分别编译，各通过 6 项发行策略测试。

### 同步已有配置

在「配置接口」右上角的「…」菜单中选择「同步已有配置」，默认勾选「本地配置文件」和「CC Switch兼容配置」。点一次「开始同步」即可。管理器只从勾选的来源提取当前客户端的 HTTPS 接口地址、协议和模型。两处相同的线路只列一次。若某个来源读取失败，其他来源的结果仍然可用。

若管理器中有唯一一条地址、协议、模型和角色映射完全一致的配置，可直接复用已保存的密钥。管理器不会自动从其他应用的数据库或认证文件提取密钥。其余线路显示为「待补密钥」，可在本次编辑中补齐并保存，离开面板会清除未保存项。同步不会写回来源，也不会切换正在使用的线路。

Claude Code、Claude 桌面和 Codex 可在同步窗口粘贴含 `apiKey` 的 `ccswitch://v1/import` 供应商链接，或选择含密钥的 JSON 配置包。点「开始同步」后会将密钥一起保存到系统凭据库，无需接管 CC Switch 配置导入。两项默认来源都可以取消勾选。JSON 文件最大 1 MiB，支持一个对象或同一客户端最多 32 个对象的数组。以下示例使用占位值。

```json
{"app":"codex","endpoint":"https://api.example.com/v1","model":"example-model","apiKey":"EXAMPLE_ONLY"}
```

重复导入完全相同的配置和密钥会复用已有记录。同一配置使用不同密钥时，分别保存，保留原账户。文件本身含有明文密钥，请妥善保管，勿上传到仓库或发给他人。批量操作逐条保存，取消或部分失败时，已保存的条目会保留。

本地来源读取 Claude 桌面配置库、Claude Code 的 settings.json、Codex 的 config.toml 或 Antigravity 的 config.json。兼容来源在 CC Switch 默认目录只读查询供应商配置，支持 Claude 直连线路、简单的 Codex TOML 模板和 Antigravity 网关。若 CC Switch 尚有未完成的写入，请完全退出后重试。自定义存储目录、缺少地址或模型的配置、需要代理转换的协议和未获发行版授权的线路无法同步。

### 导入 CC Switch 格式的服务商配置

在「配置接口」右上角的「…」菜单选择「CC Switch 配置导入」。打开弹窗只查看状态，点击「开启接管」后即可在弹窗内手动粘贴链接。接管默认关闭，按本机用户和发行版保存，适用于 Claude Desktop、Claude Code 和 Codex。

若显示「待设置默认应用」，点击「打开 Windows 设置」将当前管理器加入候选应用。在「默认应用」的链接类型中搜索 `CCSWITCH`（无空格），选择标题栏里的应用名并确认。无需更改 `CCA`。返回窗口后管理器会核对系统选择，确认匹配才显示「已接管」。

在同一弹窗点击「撤销接管」会停止接收导入链接并取消尚未确认的兼容导入，保留已保存的配置和当前连接。若 Windows 仍关联本管理器，请点「打开 Windows 设置」，为 `CCSWITCH` 改选 CC Switch 或其他应用。此时只打开系统设置，不重新注册或开启接管。系统选择影响整个协议，管理器只支持供应商导入。其他系统可使用手动粘贴。

开启接管后，每次启动管理器都会检查 Windows 中 CCSWITCH 的默认应用。如果当前管理器未被选中，系统通知区会提示「接管已失效」。点击「重新设置」，在 Windows 中选择本管理器。返回管理器后会重新检查，确认恢复后提醒自动消失。关闭提醒只对本次运行有效，撤销接管则停止后续启动提醒。

- 手动粘贴 `ccswitch://v1/import` 供应商链接时，若链接含明确的 `apiKey` 且与当前客户端匹配，点击「导入配置」会将配置与密钥一起保存，不切换当前线路。管理器不会主动读取剪贴板，也不会执行脚本、导入内嵌配置或按链接参数自动启用。含密钥的链接应当像密钥一样保密。
- 在 Windows 中选定本管理器后，点击网站原有的「一键导入 CC Switch」。若供应商链接含有效的 `apiKey`，核对目标客户端和来源，点「导入配置和密钥」即可自动保存，无需粘贴密钥或另点「保存配置」。相同配置和密钥会复用原记录，密钥不同则新增记录。当前线路保持不变，需要切换时再选择该配置并点「应用配置」。
- 网页导入时可在确认框填写密钥名称，例如填写 `Test-Server` 后保存为 `gateway.example · Test-Server`。留空时优先使用网站在链接中单独提供的 `keyName`（管理器扩展字段），缺失或无效时沿用「域名 · 模型名」。标准 `name` 表示供应商名。密钥名称只用于新记录的显示，重复导入保留已有名称。管理器不会为获取名称额外请求网站。
- 只有开启接管且 Windows 已选定当前发行版时，管理器才会接收链接中的 `apiKey`。原生端临时保管密钥，界面只获得是否带密钥的标记。主窗口确认时只提交一次性请求编号。取消、撤销接管、收到新请求或等待满五分钟后，旧请求失效。缺少密钥的链接沿用手动填写和预览流程。
- 管理器忽略脚本、内嵌配置、配置编号和自动启用参数。仅从可信网站导入。[CC Switch 供应商链接](https://github.com/farion1231/cc-switch/blob/main/docs/guides/deeplink-site-integration-guide-zh.md)的原文可能包含明文密钥，并出现在浏览器或系统启动参数中，请勿分享原始链接。
- 网站也可提供独立的「导入到管理器」按钮，向已安装并关联 `cca://` 的管理器发送公开参数。网站无法据此判断用户是否完成导入。

```text
ccswitch://v1/import?resource=provider&app=codex&name=Example&endpoint=https%3A%2F%2Fapi.example.com%2Fv1&model=example-model
cca://v1/import?resource=provider&app=claude-desktop&endpoint=https%3A%2F%2Fapi.example.com&model=example-sonnet&opusModel=example-opus&haikuModel=example-haiku
```

兼容入口按 CC Switch 的命名解释 `app`。其中 `claude` 表示 Claude Code，`claude-desktop` 表示 Claude Desktop，`codex` 表示 Codex。需提供单个 HTTPS `endpoint` 和默认模型 `model`。Claude 可用 `sonnetModel` 作为缺省主模型，同时支持 `opusModel`、`haikuModel`。Windows 网页导入带密钥的链接若省略主模型，只有在客户端、完整接口地址和协议匹配且预设模型唯一时，才会使用该预设模型。可选的 `apiFormat` 只接受与客户端匹配的 `anthropic` 或 `openai_responses`。`cca://v1/import` 可附带 `name`（忽略），不得包含密钥、脚本、内嵌配置或其他字段。请直接用公开参数构造链接，避免将含密钥的原链接替换协议后发送。

管理器按发行版策略校验接口。无密钥链接会生成导入草稿，在管理器内单独填写密钥，预览目标客户端和主机，确认后才切换。原有 `cca://import` 的参数和开关行为不变。

## 中立的多服务商接口配置与官方订阅无损互切规范

- **完全可选、透明可控**的接口配置（Tab 3）与安装、汉化、模型核验完全解耦。API 密钥与官方 OAuth 快照统一交给当前平台的系统凭据库。修改本地配置文件前须展示差异并获得用户确认。用户可填写可直连的接口地址和 API Key，无需手动编辑环境变量或配置系统代理。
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
   - 未设置该环境变量时，Tab 3 提供官方订阅与自定义 HTTPS 接口，不附带服务商预设，`clientPortal` 为 `null`。
   - 设置该环境变量时，编译期先校验接口配置，将其公开字段嵌入产物。当前 `get_build_flavor()` 和原生端使用同一份 Tab 3 配置。管理器读取同一份配置显示品牌和可选静态客户端入口。Tab 2 下载镜像按后续切片交付。详见[品牌与入口实现](client-portal.md#已实现的品牌与可选入口)。
2. **前后端双层接口锁定（仅作用于 Tab 3 接入配置，当 `allowCustomEndpoints` 为 `false` 时生效）**：
   - **界面层**：Tab 3 隐藏自定义接口地址输入框，只展示预置服务商、线路分组、推荐模型映射与「切回官方订阅」开关，用户只需粘贴 API Key 即可一键配置。
   - **后端强制校验**。预览、确认与中断恢复共用 `engines/connections` 的端点策略，第三方 `base_url` 的主机名必须精确命中 `allowedEndpointHosts` 或预设主机。切回官方使用独立的官方槽位。深链收件和预览使用同一后端策略。
   - **模型核验始终保持独立开放**：Tab 4 对应的模型核验引擎（`crates/engines/verifier`）**不受发行版接口锁定限制**，在任何版本中都允许用户自由测试任意接口地址或对照基线，且核验过程严格只读，绝不向本地客户端配置文件写入任何地址或密钥。
3. **品牌名称与图标替换（无需改动主仓库源码或图片）**：
   - **系统与安装包层（借助 Tauri v2 原生 `--config` 叠加配置）**：通过 `npm run tauri:build -- --config /path/to/flavor-tauri.conf.json` 覆盖 `productName`（应用与安装包名称）、`identifier`（独立应用标识，使定制构建与默认构建拥有各自独立的私有数据与审计目录；两者修改同一目标安装目录时，仍按[文件事务与恢复协议](transactions.md)共用跨发行版独占锁防冲突）、窗口标题以及 `.ico` / `.icns` / 托盘图标。
   - **界面品牌层（`branding` 配置 + `CCA_FLAVOR_LOGO_PATH`）**：前端标题、副标题、徽章文案、页脚说明、支持链接、内嵌 Logo（编译期读取 `CCA_FLAVOR_LOGO_PATH`）以及可选主题强调色（`themeAccent`）全部通过 `get_build_flavor()` 动态读取，源码中不散落硬编码品牌信息。

```json
{
  "schemaVersion": 2,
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
