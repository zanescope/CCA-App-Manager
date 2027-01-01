# CCA-App-Manager 0.1.0 macOS 实机交接

## 当前验收入口

2027-01-02。候选分支为 `origin/codex/review-0.1.0-7139`，从 `b3645ad` 复核至 `0aa51d0`。见[本轮合流验收](merged-catalog-b3645ad.md)和[上轮显式接管及密钥环复核](windows-keyring-ffa0667.md)。请记录实际检出的完整提交号并保留原有工作区和实机记录。

**本轮优先验证目录和实际安装实例。** Apple Silicon、Intel 分别用默认和实际外部格式 1 配置测试。区分应用版本、包版本和安装来源。清单缺少某个平台时保持缺项，短目录按实有版本展示，不能据另一架构推断可安装。检查重复精确键不占可选名额，显式目标失效后不能静默重绑。用隔离数据核对目录缓存重启、来源切换、锁定摘要和应用版本显示。系统与用户 Applications 目录并存时，切换根后重新扫描，验证其他副本的安装回执不能改变当前操作。在区分大小写的卷上另测仅路径大小写不同的目录。

保留上轮共用界面回归。请在隔离测试用户下，用两套配置分别打开 CC Switch 配置导入，核对开启、手动粘贴合成链接、取消和撤销。Mac 不应显示 Windows 的副本冲突或跳转默认应用操作。确认撤销后待确认导入失效，重启后偏好保持。复核原有钥匙串授权及取消路径。Windows 清理和 Linux 服务握手均有平台限定，未改动 Mac 钥匙串和打包参数。未在本机启动原厂 Claude.app。

```sh
git fetch --no-tags origin refs/heads/codex/review-0.1.0-7139
git worktree add --detach ../CCA-App-Manager-macos-0.1.0 FETCH_HEAD
cd ../CCA-App-Manager-macos-0.1.0
git rev-parse HEAD
git merge-base --is-ancestor 0aa51d0 HEAD
```

**本轮要新增两组 Mac 安装包实测。** Apple Silicon 和 Intel 分别按默认与实际定制配置生成本机 DMG。先核对 `0aa51d0` 已合入，再记录芯片、签名与公证状态、DMG 文件字节数和 SHA-256、挂载后应用大小、入口页与门户页加载、首次启动和卸载。只与同配置、同架构和同签名状态的历史结果比较。若缺少基线，先记录本次绝对值。新 WiX 模板仅用于 Windows，AppImage 压缩仅用于 Linux，Mac 不使用这两条路径。Windows ARM64 的历史安装包存在入口页损坏，请勿再用上轮包作为参考件。

[本轮门禁](merged-catalog-b3645ad.md#门禁结果)在 Windows 和 Ubuntu WSL 双配置通过。macOS ARM64 与 Intel 双轨工作区交叉检查已通过，尚未在本机验证 DMG、WKWebView、Services、启动、签名公证或钥匙串。Windows 端[固定样本回放](dual-replay-0aa51d0.json)仅覆盖 Windows 原件。请用项目入口验证默认和实际定制两种 DMG，检查 WKWebView 实际显示的三端入口，并核对没有执行 Linux WebKit 专用检查。请先按[本轮版本核对](#本轮-010-核对)处理独立测试环境和样本。

[正式双轨命令](../TESTING.md#windows-实包双轨回放)已接入仓库，仅用于 Windows 样本。Mac 不需要旧补丁。常规测试会核对嵌入的桌面配置，执行 Mac 门禁时请勿设置 `CCA_REPLAY_INPUT`、`CCA_REPLAY_TRACK`、`CCA_REPLAY_CLIENT` 或 `CCA_REPLAY_RUN_ID`。默认与定制构建分别使用独立会话，记录完整提交号、芯片架构、应用版本、语言和配置类型。

- 默认构建不设置 `CCA_FLAVOR_CONFIG`，核对汉化入口和还原，并确认没有出现定制门户。
- 定制构建将 `CCA_FLAVOR_CONFIG` 指向实际格式 1 文件。先复核构建与运行环境是否一致，再按本机支持的门户入口逐项取证。配置缺失或与编译结果不匹配时停止定制验收，不能改用示例结果。

[本轮门禁](package-size-e7614af.md#门禁结果)已在 Windows 和 WSL 直接使用实际配置通过。外部配置单独管理，未随此分支分发。macOS 定制验收前请核对本机实际配置和相对路径引用的图标。Windows 回放使用的外部工作区含在途门户设置，单独检出外部仓库的格式号提交不足以确认输入相同。没有对应配置时只记录已验证的范围。

上轮 Windows 回放在临时副本中验证写入、按实际策略回读和还原。实包使用 Windows x64 原件。另有 WebView2 和隔离 MSIX 测试，尚未验证真实客户端中的账号与网络操作。Mac 无需应用 Windows 验收补丁，也不要套用 Windows 包头或原生模块摘要。实机按可用入口核对以下项目。

- 记录芯片、构建配置、包内应用版本及语言。分别核对三端的门户入口、图标、动作、官方切回选项和受保护内容。Codex 以实际支持的 Services 与菜单为准，不把示例策略的 Windows 菜单列为 Mac 必选项。
- Claude 分别记录主包和实际存在的副包。Antigravity 记录主程序与归档。核对写入前和还原后原件摘要、应用签名和备份归属。门户绑定验证与实际启动、钥匙串、联网操作分开记证，后者按下述账户限制执行。

### 本轮 Mac 复验重点

- 打开和关闭 CC Switch 配置导入窗口，核对无额外系统注册，启用和撤销后再分别重启，确认偏好、手动导入入口和待确认请求状态。不要在 Mac 上期待 Windows 默认应用选择界面，或改动个人默认关联。

- 在隔离测试账户确认锁定后取消、同一系统弹窗重试、管理器不重启以及四个客户端槽位并发读写的结果。分别记录钥匙串依然锁定、已解锁、不可用和记录不存在。仅用合成数据，核对取消后不写入、每个槽位只读回自己的值、清理后记录消失。原地解锁与重新登录恢复单独计数。不要在 Mac 套用 Linux 的 D-Bus 或 GCR 脚本。

- 在专用测试账户用合成记录验证钥匙串锁定、取消授权、原数据不变、恢复后重试。拒绝授权和真正的凭据缺失分开记录。不要在个人账户中替换或重启凭据服务。
- 经 Launch Services 测试冷启动和已打开窗口的二次激活。核对 Codex 官方订阅预览落在原窗口，确认之前不写配置。Mac 只按实际支持的 Services 和菜单入口验收，无需运行 Fedora 测试脚本或注册 Windows 和 Linux 专用的独立门户协议。
- 分开记录 Apple Silicon 和 Intel 的默认及定制结果。核对系统与用户 Applications 下的副本选择、DMG 安装、应用身份、首次启动、WKWebView、Services、深链唤醒和卸载范围。按[剩余验收清单](dual-replay-review-43784c4.md#剩余验收清单)补交实机证据，不用交叉检查代替真机结论。
- Codex 的独立测试改为检查实际模块、语言加载器和 ICU 参数。已复核的 Mac 原生词典免改写分支仍按原件摘要判定。请记录实际语言词条、保留英文的原因及原包还原摘要，勿套用 Windows 菜单项数或入口文件名。
- 对实际存在的副包和各自的解包目录，保存清洁原件摘要并核对操作后与还原后状态。模拟中断时核对日志身份、备份、审计和收尾，保留未知记录。请把测试输入和结果脱敏，避免附原始配置和凭据。

当前格式为 1，不迁移先前的管理器数据。用独立测试账户或虚拟机的全新状态目录，先保存真实配置和钥匙串。遇到无法解析的资料请保持原样并停止对应的写操作。**非独立虚拟机严禁用临时 HOME 或 CFFIXED_USER_HOME 启动原厂 Claude.app。** 仅使用隔离夹具时无需运行客户端。


**本机执行范围（2026-12-25 更新）**　按最新要求，仅在当前账户执行不接触钥匙串、个人配置或现有登录态的检查。可用隔离副本、只读应用资源和合成数据。不得借临时 HOME 启动可能访问真实凭据的客户端。原标准账户流程已停用。下文登录、重启、卸载等操作保留为历史记录或完整发布条件。每轮清理测试产物。

**Claude 测试注意事项**　[Q21](macos-acceptance-2026-12-20.md#q21-本账户安装与连接器实测) 使用临时 HOME 和 CFFIXED_USER_HOME 启动原厂 Claude，仍触发了系统钥匙串弹窗。日用会话中不要用这种方式启动原厂客户端。若出现“找不到用于储存 Claude Key 的钥匙串”，取消并停止该项，不执行“还原为默认”。保留已有配置和登录状态。

**本轮待验**　先按[源码接收步骤](#取得本轮源码)准备环境，再按 [Phase 0 和 Phase 1 回归交接](#phase-0-和-phase-1-回归交接)、[Phase 2 和版本治理](#phase-21-版本治理交接)、[上轮审查修复](#phase-21-审查修复复验)、[Phase 3 语义适配与预探测](#phase-3-语义适配与预探测复验)、[Phase 3 审查追加验证](#phase-3-审查后追加验证)、[Phase 4 联合复验](#phase-4-联合复验)、[本次联合复核](#本次联合复核)、[调用链与中断恢复复验](#调用链与中断恢复复验)、[签名中断复验](#签名中断复验)、[并行审查后的场景](#并行审查后的场景)、[独立交叉复核追加验证](#独立交叉复核追加验证)的顺序复验。历史实测计数保持不变。

最新结果见 [Q30 三端清理与 SQLite 历史核验](macos-acceptance-2026-12-20.md#q30-三端清理与-sqlite-历史核验)。三端隔离清理、活动数据库和重新打开后的索引已复验。真实桌面重启与完整虚拟机恢复仍需补验。

[Q29 公开构建与 Codex 48034](macos-acceptance-2026-12-20.md#q29-公开构建与-codex-48034)。公开基线第三次构建 6 项均成功。私有预览缺云端回执。新版 Codex 三套原生中文资源已复核，实机结论仍为 15 项本机通过、14 项部分验证。

[Q28 连接器回执与镜像核对](macos-acceptance-2026-12-20.md#q28-连接器回执与镜像核对)。修复版 12 补验包包含 Claude 连接器重复点击修复及八类导出件，双架构镜像已验证。仍为 15 项本机通过、14 项部分验证。

[Q27 自动构建与修复版 12](macos-acceptance-2026-12-20.md#q27-自动构建与修复版-12)。两个架构的本地验收包均已生成，私有仓库自动构建尚未上线。本机通过 15 项，部分验证 14 项。

[Q26 自动构建与公开主分支合并核验](macos-acceptance-2026-12-20.md#q26-自动构建与公开主分支合并核验)。两个源码候选已在新仓库重放，合并演练版未打包。正式渠道仍缺发行件。

[Q25 原厂语言控件与导出件交互](macos-acceptance-2026-12-20.md#q25-原厂语言控件与导出件交互)。原厂语言控件和两个导出件的 12 个入口已在离线浏览器验证，完整宿主证据仍缺。

[R5 修复版 11](macos-acceptance-2026-12-20.md#r5-修复版-11)。双架构本地验收包已生成，B3 与 B4 保留拒写，新增中文对照及原生设置指引。自动构建已在本地修复并验证，云端状态待核实。

[Q24 Antigravity 内容保护与缓存隔离](macos-acceptance-2026-12-20.md#q24-antigravity-内容保护与缓存隔离)。三种语言已验证正文保护，App 与 IDE 并存的缓存操作已在临时样本通过。仍需可安全汉化的原厂版本完成客户端复验。

[Q23 插件入口与菜单说明复验](macos-acceptance-2026-12-20.md#q23-插件入口与菜单说明复验)。修正导出包的手动操作入口及 macOS 服务菜单名称。两种布局已通过模拟交互，Codex、Claude 的真实宿主点击仍待验。旧安装和镜像保持原样。

[Q22 双架构候选与回退复验](macos-acceptance-2026-12-20.md#q22-双架构候选与回退复验)。两架构候选已合入归档及预览修复，三组本地回退通过。日用安装仍为修复版 10，正式分发及实机首启待验。

**日用会话的钥匙串保护**　临时 HOME 或 CFFIXED_USER_HOME 无法隔离系统弹窗。不要用它们启动 Claude 复测连接器。遇到“找不到用于储存 Claude Key 的钥匙串”时取消本次请求，结束对应测试进程并核对清理。不要还原默认钥匙串。离线回归使用测试凭据库。

[Q21](macos-acceptance-2026-12-20.md#q21-本账户安装与连接器实测)。手动 ZIP 与工作台安装均已在已登录 App 验证。Claude Desktop 两个本地测试连接器已连通，临时主目录触发系统钥匙串提示，已结束测试，日用会话不再沿用该启动方式。

[Q20 本账户插件与菜单补验](macos-acceptance-2026-12-20.md#q20-本账户插件与菜单补验)。Antigravity 实点 3 个网页入口。Claude 菜单冷启触发网关保护，已修复源码中取消后残留的提示。日用安装仍为修复版 10。

[Q19 归档路径与清理复验](macos-acceptance-2026-12-20.md#q19-归档路径与清理复验)。Codex 切线恢复已增加写入前检查，本地安装未变。

[Q18 构建来源与连接器实测](macos-acceptance-2026-12-20.md#q18-构建来源与连接器实测)。原厂 Claude Code 本机两轮装卸通过。三份镜像经本地检查，远端构建仍未启动。菜单复验见 [Q17 原版菜单与网关监测](macos-acceptance-2026-12-20.md#q17-原版菜单与网关监测)。Claude 原版服务冷启送达，预览触发网关冲突保护，已取消。候选包见 [Q16 旧版 Codex 与汉化提示](macos-acceptance-2026-12-20.md#q16-旧版-codex-与汉化提示)。15 项本机通过，[14 项部分验证](macos-acceptance-2026-12-20.md#剩余-14-项的复验条件)。已修复 Mac 汉化警告漏提示，两个旧版因语言开关无法确认而拒写。三端安装及 Claude 冷启见 [Q15](macos-acceptance-2026-12-20.md#q15-安装交接与菜单冷启)。日用安装仍为 R5 修复版 10，Q16 候选包另存。

此前记录见[三端左下角控件](macos-acceptance-2026-12-20.md#三端左下角控件)和[逐项缺口](macos-acceptance-2026-12-20.md#修复版-9-逐项复核)。Mac 外部插件加载成功不代表窗口内有 Windows 固定控件。无需为找按钮重复装插件。[Q10 回执](macos-acceptance-2026-12-20.md#q10-标准账户结果)已核。修复版 8 首启、复启、最小化和定向冷启取消通过。[Q11](macos-acceptance-2026-12-20.md#q11-清理与服务补验) 补齐两端菜单可见、热预览取消和移除重开观察，清理完毕。后续冷启和跨宿主可见性见 [Q13](macos-acceptance-2026-12-20.md#q13-重启后实测) 和 Q14。

**当前候选未做 Apple Developer ID 签名、公证或装订。** 分别验证默认和定制构建能否安装、启动和恢复当前格式的数据。

**交接当日共 29 项实机用例待验。** 截至 2026-12-25，本机范围完成 A2、A3、A4、A5、A6、B1、B5、B6、B7、C5、C6、C7、D2、E1、E2 共 15 项。A2、A6、D2 使用分层证据，仍列出完整窗口观察的限制。当前缺口见[14 项复验条件](macos-acceptance-2026-12-20.md#剩余-14-项的复验条件)。此前记录见[修复版 9 的 19 项复核](macos-acceptance-2026-12-20.md#修复版-9-逐项复核)。[Q8 双账户验收结果](macos-acceptance-2026-12-20.md#q8-双账户验收结果)显示修复版 7 确认后首启、免二次放行复启及三次取消通过。Q8 期间日用三端未加载插件。[R5 修复版 8](macos-acceptance-2026-12-20.md#r5-修复版-8)已补 Mac 外部插件入口和隔离装卸。[Q9 日用账户三端插件结果](macos-acceptance-2026-12-20.md#q9-日用账户三端插件结果)确认 Codex 侧栏、Claude 网关适配插件和 Antigravity App 插件均已加载，测试文件已撤下。

[修复版 6 本机补验](macos-acceptance-2026-12-20.md#修复版-6-本机补验)新增 3 项。[Q7 标准账户中断与补验](macos-acceptance-2026-12-20.md#q7-标准账户中断与补验)记录启动工具修复及定制清单从 r3 升至 r4。[Q7 续跑结果](macos-acceptance-2026-12-20.md#q7-续跑结果与取消按钮修复)确认三端各启动两次，操作员报告三端均显示登录页，10 次跳过。[修复版 7](macos-acceptance-2026-12-20.md#r5-修复版-7)已区分取消请求与取消预览。另有 [17 项部分验证](macos-acceptance-2026-12-20.md#修复版-9-逐项复核)，详见[逐项记录](macos-acceptance-2026-12-20.md#逐项验收)。两种架构和三种配置见[构建记录](macos-acceptance-2026-12-20.md#最新源码打包与补验)。早期定制包及新旧原厂客户端复测见[安装与升级复验](macos-acceptance-2026-12-20.md#安装与升级复验)。2026-12-21 [R2 隔离复验](macos-acceptance-2026-12-20.md#r2-隔离复验)补充双副本、切线与历史证据。[R3 本机验收](macos-acceptance-2026-12-20.md#r3-本机验收)记录新主线、侧栏移位修复和双架构候选件。[R4 本机验收](macos-acceptance-2026-12-20.md#r4-本机验收)补充 R3 标准账户回执、跨平台配置核对及启用 Services 的双架构复测。[R5 本机验收](macos-acceptance-2026-12-20.md#r5-本机验收)补充两版双架构发布者、四份 Antigravity 汉化还原、Claude 只读规划及安装包回归。带隔离属性的下载副本未通过系统评估，R5 arm64 本地副本在标准账户单独确认后可启动，复启无需再次放行。勾选仅对应列明的样本与环境。

2026-12-23 [修复版 5 标准账户结果](macos-acceptance-2026-12-20.md#修复版-5-标准账户结果)记录了首启工具故障和 55 项隔离回归。[修复版 6](macos-acceptance-2026-12-20.md#r5-修复版-6)已修正打包时的定制兼容清单公钥。两架构本地检查通过。[修复版 6 标准账户结果](macos-acceptance-2026-12-20.md#修复版-6-标准账户结果)记录 arm64 实际首启、复启、全屏中文选词、最小化唤醒和预览取消。首次放行后侧栏配对未确认，复启和冷启动均成功。

2026-12-22 更新见[标准账户回执与修复版 2](macos-acceptance-2026-12-20.md#标准账户回执与修复版-2)。修复版 1 的 arm64 已从安装位置完成首启和复启。修复版 2 在预检时拒绝不安全的重签。[标准账户复验](macos-acceptance-2026-12-20.md#修复版-2-标准账户复验)已核对钥匙串人工拒绝、保留旧值和删除，[补验](macos-acceptance-2026-12-20.md#修复版-2-首启补验)确认工作台获单独放行，复启未执行。[修复版 3](macos-acceptance-2026-12-20.md#修复版-3-标准账户复启)标准账户经单独确认后首启，复启免再次确认，人工全屏输入跳过。[修复版 4 标准账户结果](macos-acceptance-2026-12-20.md#修复版-4-标准账户结果)确认单独放行后首启、免二次确认复启、测试窗口键盘和 Dock 退出保护及钥匙串新身份允许读取。全屏选词与最小化唤醒跳过。[R5 修复版 5](macos-acceptance-2026-12-20.md#r5-修复版-5)已增加隐私模式编辑提示，实机输入前先关闭顶部隐私遮罩，确认空白名称可编辑。新版 Codex 已补验配置与还原，真实窗口与服务菜单仍待核对。

本机只读采样，写入和还原限于隔离副本。R5 已核定 Claude 和 Antigravity App 的 Mac 发布者。Claude 两份通用包均有 Cowork 虚拟化权限，保持拒写。Antigravity 2.42.0 arm64 副本重签后无法通过动态库验证，禁止用旧构建继续汉化。先用修复版 2 还原可信备份，不对 IDE 操作。已有备份保留还原路径。

本页只列在 Mac 上收尾的工作。编号沿用[原始用例 A1–E4](macos-readiness-2026-12-18.md)。原盘点第 2、3 节中的代码现状是修复前快照。交接时使用含本轮工作区文件、词库和测试夹具的同一份源码，记录提交及未提交差异。本轮管理器、插件和内置词库均为 `0.1.0`。以本轮源码包的提交号为准。

## Phase 0 和 Phase 1 回归交接

**2026-12-28 补交接，以下均待本轮 Mac 复验。** 建议在下节所列的同一份最新源码上按顺序跑完，使用旧提交号定位回归即可。无需为每个阶段分别安装旧候选。先检查原件和双目录，再跑合成回归，最后在独立设备或虚拟机里补齐涉及钥匙串、重启、安装和卸载的项目。原清单上已勾选的项目保留当时的结果。

### 对照基线和已有证据

| 检查点 | 可追溯记录 | 当时已通过的自动化范围 |
| --- | --- | --- |
| Phase 0，`38a9989` | [合流记录及条款](refactor-architecture-2026-12-26.md)。`2f73fd8` 冻结，`6b77e13` 单独合入 Mac 已验收的 `53f57e2`。 | Windows 九道门禁，Rust 992 项，前端 651 项。另有 macOS ARM64 交叉检查。 |
| Phase 1，`0a744e7` | [归档组合、门户和双布局](refactor-phase1-2026-12-27.md)。保留三端差异与组合还原路径。 | Rust 1,057 项，前端 666 项。已知样本的三轮组合操作及摘要比对。 |
| 补充复核，`95e5295` | [Phase 0–1 交叉复核](phase-0-1-cross-review-2026-12-27.md)。旧事务、清理保护、网关槽位和旧标记恢复。 | Rust 1,116 项，前端 713 项。并行改动的独立性限制见原报告。 |
| Phase 1 联合验收，`8096687` | [联合验收及未覆盖范围](phase-1-joint-acceptance-2026-12-28.md)。另一个任务已在 `446dfab` 留存，后续修复已纳入联合基线。 | Rust 1,128 项，前端 713 项。模型目录、三端偏好、会话恢复和默认及定制入口已合并验证。 |

以上数字按各轮独立统计，不累加。后续代码已包含 Q30 的历史核验改动，不要再对新源码重放 Q29、Q30 的旧补丁。Windows 专有的 MSIX、Squirrel 或原生侧栏测试不计入 Mac 实测。

### Phase 0 的现场回归

| 原用例 | Mac 侧继续验证的场景 | 必须观察到的结果 |
| --- | --- | --- |
| A1、A4、A6、E4 | 用独立候选检查管理器自更新、DMG 挂载后取消、文件被替换、退出和审计刷新。两套布局都检查下载、取消、重试、未完成退出。 | 安装凭证和选中构建一致，替换后旧凭证无效。仅挂载或取消不能算安装成功。提交中不能被强制退出，审计报错不改写业务结果。 |
| A2、A3、B5、E1、E2 | 用隔离样本覆盖两个 Applications 路径、祖先符号链接、只读卷、并发操作、Helper 残留和 PID 重用。先预览清理，切换副本再核对旧确认。 | 扫描无写入，异常路径拒绝修改。只关闭已确认的进程，只处理目标安装。未选副本、独立 CLI、IDE、共享配置和数据保留，L4 另行确认。实际移入废纸篓和放回应在可丢弃环境执行。 |
| B1、B5–B7、E3 | 用格式 1 的暂存、备份和未结算事务夹具模拟中断，重启恢复两次。比对原始文件、签名、完整性槽、活动备份和审计。 | 本次产生的事务可重复恢复，未结算不得清备份。未知记录必须拒绝并保留现场。配置标识原始字节、落盘动作和 v1 清单不变。失败时保留恢复材料。 |
| A5、C1、C2、C6、C7 | 在合成账户检查导入、只保存、取消、回环 HTTP、默认端口、同源改路径、307、跨源换钥和迟到响应。使用 `localhost`、`127.0.0.1`、`[::1]`，单独检查 `fe80::1%lo0`。 | 预览不写盘、不自动请求模型。用户主动检查才请求。拒绝非回环 HTTP、跨源复用密钥及不安全跳转。切换目标后旧响应不得覆盖当前选择。真实钥匙串授权、拒绝及重启另验。 |
| B3、C4、D3 | 核实 Claude Desktop 与 Code 的不同配置根、多个非空会话桶、运行组件包和架构切片。用测试资源检查 `claude.app.tar.zst`、冷下载、离线复用和再次扫描。 | 需要时显式选桶，不能覆盖其他桶或用户新增项。桌面和 CLI 不串写。只清理已结算的暂存文件。不得借临时主目录启动原厂 Claude。 |

### Phase 1 与联合验收的现场回归

| 原用例 | Mac 侧继续验证的场景 | 必须观察到的结果 |
| --- | --- | --- |
| B1–B7 | 对每端的安全可写隔离样本依次做仅汉化、仅插件、叠加、重复执行、单独撤销、完整还原。对照 `KeepLive`、`RestoreExactStock`、`RepackStock`。 | 再次执行不改未触碰的条目，撤销一层保留另一层。完整还原后逐项核对文件、Info.plist、Framework、签名和权限。受限构建拒写或给出官方语言指引，不能计作可写通过。 |
| B2、C3、D2 | Codex 分别检查新旧包名、菜单、用量、语言与插件入口。合成会话检查 SQLite、JSONL、归档历史及 app-server 通知。补录快速切换模型时的输入框、会话设置和实际请求。 | 历史与受管配置一致，用户新增 TOML、MCP 和会话内容保留。只用[当前格式 1 的标记](../../tests/fixtures/disk-v1/marker.json)核对安装与移除。缺字段、身份冲突或未知格式时必须拒写并保留原件。核验 CLI 恢复后委派是否可用及显式禁用是否保留。 |
| B3、C4、D3 | Claude 检查主副归档分别保留和还原、启动入口、缺词库提示、连接器、会话模型绑定和思考签名清理。 | 缺主词库时明确提示部分汉化。切回官方保留用户新增 OAuth 和 MCP。历史桶不明时不得自动指定。SDK 未提供绑定证据的情况单列待验。 |
| B4、C5、D4 | Antigravity App 与 IDE 并存，检查正文、代码和 Shadow DOM 区域；用合成凭据模拟双协议、路由与密钥代次失配，并核对主窗口深链。 | 用户内容原样保留。失配时模型请求零外发，主界面和门户仍可打开并手动恢复。不得静默切回 Google 或改用备用分组。 |
| A4、A5、C1、C2、C6、C7、D1–D5 | 核验双布局、焦点与退出、Services 冷热启动、各端已启用的导出入口、模型目录和侧栏失焦。覆盖旧连接记录、同网关换钥、同名分组、断网和回切。 | 入口只送达正确主窗口一次，用户确认后才切换。模型可见性和实际调用权限分开记录。URL、协议和密钥同代，异常后不采用备用槽。外部真实调用须另获授权。 |
| E1–E4 | 重试当前格式下先前确认的清理和回退计划，验证并存副本、共享历史、未决备份、只读审计和脱敏导出。对照 Q30 的 SQLite 活动库和重开索引结果。 | 原本未选项继续保留。过时确认不能重放。记录恢复前后摘要、进程状态和清理结果。带登录重启、完整虚拟机恢复及正式分发仍按原边界单独验证。 |

### 当前账户可先做的回归

在下节的独立源码目录中，准备好现有依赖后执行。以下命令只跑仓库测试和合成样本，不使用旧的真实客户端启动脚本。旧版本实包、系统菜单与真实钥匙串各自需要另外的现场证据。

```sh
cargo test --locked -p workbench --lib -- process_guard:: compatibility::reconcile::tests:: coordinator::downgrade::tests::
cargo test --locked -p workbench --test client_lifecycle_safety --test suite_e_lifecycle
node node_modules/vitest/vitest.mjs run --environment happy-dom --dir tests/frontend --maxWorkers=2 tests/frontend/workbench.test.jsx tests/frontend/client-compatibility.test.jsx tests/frontend/deep-clean.test.jsx tests/frontend/claude-runtime.test.jsx
```

收到回执后按下节所列字段为每条注明阶段、原用例编号和具体构建。只更新取证范围内的结论。交叉编译、模拟窗口、签名拒写、真实应用正常启动分别记录。

## Phase 2.1 版本治理交接

**2026-12-28 待实机验证。** 本轮以 [Phase 2.1 验收记录](phase-2-1-version-governance-2026-12-28.md) 和 [Phase 2 验收记录](phase-2-acceptance-2026-12-28.md) 为增量。上一个 macOS 回执仍是 [Q30](macos-acceptance-2026-12-20.md#q30-三端清理与-sqlite-历史核验)，29 项中 15 项本机通过、14 项部分验证。Windows 的测试和 Apple Silicon 交叉编译没有改变该计数。请从以下顺序继续，完成后把实际结果追加到实测记录，保留原 29 项的编号和证明范围。

### 本轮 0.1.0 核对

在独立目录检查源码包与同目录的 SHA-256 清单。记录归档的完整提交号、芯片架构和构建配置。使用格式 1 的 `CCA_FLAVOR_CONFIG`，不再提供历史格式转换。下文原有各轮验收的版本和摘要只用于辨识历史证据。

1. 核对 Cargo、前端、Tauri、插件清单与内嵌侧栏握手版本。核对九份内置词库的版本和清单摘要。保持 MCP 协议版本、应用版本、商店包版本和渠道修订号各自独立。
2. 在空状态目录创建当前事务、备份和档案。对准备、提交、配置移交与收尾阶段逐一注入中断。确认操作可重复恢复，未知格式和不完整标记被拒，已有数据与明文配置不会被覆盖。不要在个人状态目录测试旧数据。
3. Q9 只使用已独立核对的本轮导出包。按实际包设置 `CCA_MAC_Q9_CODEX_SHA256`、`CCA_MAC_Q9_CLAUDE_SHA256`、`CCA_MAC_Q9_ANTIGRAVITY_SHA256`。任一缺失或不匹配均停止。核对侧栏市场名称、插件名与缓存路径。执行失败或中断返回 1，仍有待处理项时返回 2。回执写入失败应报告错误。退出码 0 也可能仅表示取消或收尾完成，须核对本轮 `run.completed`、`end` 和各分项结果。保持原有模板校验和用户授权边界。
4. macOS 真实启动、系统授权与服务菜单必须另行取证。非独立虚拟机禁止用临时 `HOME` 或 `CFFIXED_USER_HOME` 启动原厂 `Claude.app`。

### 取得本轮源码

本轮基于 `7139a02`，已完成版本重置。先阅读[当前构建说明](../release-notes-v0.1.0.md)，再核对[独立复核](independent-review-7139a02.md)和[228 个文件清单](independent-review-7139a02-scope.csv)。比对[签名中断复核](signature-verification-2026-12-29.md)、[调用链复核](phase-0-4-recovery-review-2026-12-29.md)、[上轮联合复核](phase-0-4-cross-review-2026-12-29.md)与[Phase 4 验收](phase-4-joint-acceptance-2026-12-29.md)。已用 Git 检出本轮分支时跳过压缩包接收。离线交接使用本地导出的 `CCA-App-Manager-0.1.0-terminal-macos-source.tar.gz` 和同目录的 `.sha256`。在独立目录校验摘要，执行 `gzip -dc CCA-App-Manager-0.1.0-terminal-macos-source.tar.gz | git get-tar-commit-id` 记录归档内的完整提交号，再解包。保留 [Phase 3 验收记录](phase-3-acceptance-2026-12-28.md) 和 [AGY 复核记录](phase-3-agy-review-2026-12-28.md) 作对照。不要把旧候选的安装包、签名或校验值沿用到本轮。

```sh
shasum -a 256 -c CCA-App-Manager-0.1.0-terminal-macos-source.tar.gz.sha256
tar -xzf CCA-App-Manager-0.1.0-terminal-macos-source.tar.gz
cd CCA-App-Manager-0.1.0-terminal
```

在独立源码目录准备现有构建工具和依赖。已有依赖时先执行以下只用样本的检查。使用原有构建配置，保留管理器版本号，不启用兼容数据发布。没有本轮可核实的源码或候选时，不把旧包截图记为新版本验证结果。

```sh
npm run build
node node_modules/vitest/vitest.mjs run --environment happy-dom --dir tests/frontend --maxWorkers=2 tests/frontend/client-version-governance.test.ts tests/frontend/catalog-version-order.test.ts tests/frontend/catalog-versions.test.jsx tests/frontend/claude-runtime.test.jsx
cargo test --locked -p workbench --lib scan::version_tests
cargo test --locked -p workbench --test downgrade_snapshots
cargo test --locked -p cca-app-manager --test ipc_contract
```

### 按风险分开执行

| 原项目 | 在当前账户只读或用隔离样本核对 | 通过依据 |
| --- | --- | --- |
| A1、A2 | 用下文的原件检查命令，逐个记录 Codex、Claude、Antigravity 的 `CFBundleIdentifier`、`CFBundleShortVersionString`、`CFBundleVersion` 和可执行文件架构。对照主 `app.asar` 内的版本。 | 主版本、构建号和渠道分开。主归档不可读时仅允许使用已核实身份的短版本。仅有构建号时显示待核实。主归档和短版本矛盾时停止自动操作。 |
| A2、B 组 | 用两个 Applications 位置的隔离样本核对同版、不同版、缺件及旧名。切换副本，并在两套布局展开版本来源和安装包详情。 | 选中标记、安装目录、版本、架构、更新来源和兼容报告都跟随同一实体。扫描和预览不改客户文件、偏好、凭据或备份。包号不能被误用作应用号。 |
| A6、B 组 | 用本地 v1 与带双版本的目录样本，检查最近五个稳定版本、同应用多修订、同摘要别名、版本冲突、离线缓存和手动刷新。 | 应用优先，修订单列。切换平台、来源或副本后旧确认失效。仅有包号时可核对，不自动安装。取消预览不启动安装器。 |
| A6、B6、B7 | 在合成目录中叠加全局禁令和版本例外，模拟词库中断、同代过期及更新至更高代次。使用测试时钟，保持系统时间不变。 | 先保留禁令，旧的已验签词库仍可用。同代回拨不复活，合法新代可恢复。预览期间不清理正在使用的包或未结算备份。 |
| B 组、E3 | 仅在合成配置和测试凭据库内检查快照恢复、SQLite WAL 未检查点记录、过期兼容源与重装后授权。 | 恢复前再次核对当前副本和来源。过期负面禁令仍生效。确认前不恢复汉化或插件。无可用测试凭据库则保留待验。 |

**独立测试虚拟机或获准的隔离设备待测。** 真实 DMG 安装和覆盖、取消后重开、原生菜单与深链、Claude 运行组件与自动恢复、钥匙串拒绝和重试、客户端带登录重启、完整虚拟机恢复，继续按原项目分别取证。Apple Silicon 与 Intel 分开记录。日用账户不触碰个人配置、真实凭据和登录态。禁止以临时 `HOME` 或 `CFFIXED_USER_HOME` 启动原厂 Claude。任何钥匙串意外提示按本文顶部约束停止。

每项交回源码提交、系统版本、芯片和执行架构、客户端、安装位置类别、应用版本、构建号、所选副本、动作、预期和实际结果、脱敏证据、清理状态。分别标明通过、部分验证、阻断或未测。未取得真实样本、授权或图形会话时注明原因，不补造结果。

## Phase 2.1 审查修复复验

2026-12-28 补充。Phase 2 基线为 `84e3ecc`，前一轮版本治理交付为 `6e4b7e4`。应用代码为 `3512410`，`207ca8b` 仅补充 IPC 的架构夹具和拒绝验证。本轮变更和验收证据见[审查复核](phase-2-1-agy-review-2026-12-28.md)。以下场景为新增回归，沿用原编号，不改变 Q30 的实机统计。

| 用例 | 当前账户可以做的隔离检查 | 预期结果 |
| --- | --- | --- |
| A2、A3、B5 | 两个 Applications 位置并存，完成扫描后立即切换，30 秒内触发兼容检查。再让另一客户端同时刷新。用隔离子进程核对运行、已退出、僵尸和 PID 重用。 | 只核对选中根。原副本及其它客户端权限不变。已退出进程不阻塞，新生同 PID 不能继承旧授权，无法核实时保持阻断。 |
| A6、B6 | 用独立样本检查仅构建号升高、跨版本构建号重置、目录与 ZIP 内层版本矛盾、多个镜像附件，以及安装取消后版本已被用户替换。 | 主版本升级与构建号修订分开。受信任来源、实体根和当前版本在确认时再次核实。手动取消只结束所选交接，不删除其它安装。 |
| B1、B3、B5、B7 | 在合成包上分别核对 Info.plist 的归档槽和 CodeResources 的封印。保留一份同版本但归档已变化且没有可信绑定的样本。 | 缺少归档绑定时不把变化自动认作官方原件。待处理事务、没有创建回执或含额外文件的备份不得清理。 |
| A4、B6、D3 | 分别打开两套布局的版本页，断开测试源。模拟规则过期、资产未就绪和手动同步失败。开关隐私模式，切换 Claude 实例并重开管理器。 | 原禁令继续生效，错误提示保留。无需获取目录即可查看本地恢复。运行组件等待只属于原目标，路径和镜像地址不会通过弹窗透出。 |
| C2、C4、E3 | 仅用合成配置、测试凭据库及可丢弃快照。模拟选中 Claude 3P 配置库变更、SQLite 非空 WAL、PERSIST 零头、删除中断和恢复中断。 | 不重组不同代凭据，保留无关新增项。快照删除逐份确认。未决恢复或仍被安装引用的快照必须保留。 |

Apple Silicon 需要分别记录原生和转译进程，Intel 另行取证。核对目录目标架构与管理器自更新架构的区别，不用转译测试替代 Intel 真机。真实钥匙串、用户安装、重启和删除仅在原文允许的隔离环境操作。不得在日用会话以临时主目录启动原厂 Claude。原厂 DMG 只读格式检查不能替代挂载后核实签名和包内应用版本。

## Phase 3 语义适配与预探测复验

以 [Phase 3 验收记录](phase-3-acceptance-2026-12-28.md) 和本轮源码为准。保持 Q30 原 29 项编号和结果，15 项本机通过、14 项部分验证。以下项目等待新的 macOS 实测回执。Windows 离线样本与交叉编译只说明对应测试范围。

### 当前账户的只读回归

在独立源码目录运行。测试只用临时合成数据或只读副本，关闭自动恢复与在线同步后再做手工扫描。不得在日用账户借临时 `HOME` 或 `CFFIXED_USER_HOME` 启动原厂 Claude，不访问真实钥匙串、模型、会话和登录态。不要将原始包、账号、路径或凭据连同验收记录交回。

```sh
cargo test --locked -p workbench --lib -- compatibility:: coordinator::archive_guard::
cargo test --locked -p connections --test history
cargo test --locked -p asar-core --lib only_undeclared_desktop_metadata
cargo test --locked -p adapter-antigravity -p adapter-codex -p adapter-claude --features i18n-pack/traditional
node node_modules/vitest/vitest.mjs run --environment happy-dom --dir tests/frontend --maxWorkers=2 tests/frontend/client-controls.test.jsx tests/frontend/client-compatibility.test.jsx
```

| 原编号 | 操作与判据 |
|---|---|
| A1–A4 | 在 Apple Silicon 和 Intel 分别记录 CPU、系统、构建配置、源码提交、客户端包内版本和 CFBundleVersion。对 /Applications 和用户 Applications 的同版副本切换，核对两种布局中的探测结果跟随物理根。切换后旧报告不得短暂授权另一份安装。 |
| B1–B4 | 从只读副本记录主副归档头和文件摘要、外置树、Info.plist、宿主及物理 Framework 的完整性槽。检查已开启完整性校验却缺少匹配槽时拒写，受保护的签名包继续保留原有限制。未声明的 .DS_Store 不应改变受管判定。声明的原生模块、链接和签名仍须通过原检查。 |
| B1–B4、D1–D4 | 对每端最近五个不同应用版本分别核对简中、台湾繁中、香港繁中。Codex 保留原生菜单与外部语言设置路径。Claude 分别核对主包、ion-dist.asar、官方繁体键与 launcher.js。Antigravity 验主窗、辅助窗、菜单及正文保护区。macOS 不支持的插件入口保持禁用。缺少原包或受系统保护的操作逐项记为待验或拒写。 |
| B1–B4 | 用隔离夹具分别去掉核心入口、增加同名 .jsc、修改 CSP 或静态 SRI、迁移 ESM、改动单条 ICU 标签。在未授权写入时比对前后摘要及管理器状态目录，确认无新意图、备份、凭据、修补文件。对照未触及的三方 SRI、可重算本地 SRI 和可选菜单字节码。 |
| B1–B4 | 仅用已存在的测试快照或自动化夹具核对 L0 精确命中、L1 完整通过、L2 跳过明细、过期确认及负面禁令。两套布局对已安装且有备份的 L2 副本均可完整还原。保留插件与完整还原分别验证。 |
| C1–C4、E3 | 使用合成目录让 state_5.sqlite 和 state_6.sqlite 并存，含 WAL、SHM、嵌套 sqlite 目录和 JSONL。活动代次按数字选择。同代两种布局都核验。校验中出现更新代次需重新预览。格式 1 的未结算事务按原收据核对。升级添加 updatedAt 时只读识别应通过，未知代理、鉴权和 Header 仍阻断。 |

### Phase 3 审查后追加验证

本轮以 [AGY 复核记录](phase-3-agy-review-2026-12-28.md) 为增量。沿用 Q30 统计与前面的隔离要求。先在源码目录执行以下定向测试，实机回执另记平台、架构和所选安装。

```sh
cargo test --locked --no-fail-fast -p connections -p adapter-codex -p adapter-claude -p adapter-antigravity -p workbench -p asar-core --lib --test switch --test semantic --test phase3_semantics -- agy_review
node --test scripts/test-codex-usage.mjs
```

| 对应原编号 | 追加判据 |
|---|---|
| A2、B6、B7 | 在可识别的同版双副本之间往返切换。汉化等级不应随插件单独失败而下降，旧侧栏未核验时不授权写入。更换同一根下的归档后须重新检查。检查插件时主窗口保持响应。 |
| B2–B4 | 用合成归档验证 ESM 具名别名、命名空间和 CJS 解构。需要 CommonJS 主进程接口的门户遇到 ESM 主入口时拒写。保留 .cjs 及原生语言设置路径。真实签名包的原有限制不变。 |
| B3、B5 | 在合成双包中让主包响应策略锁定副包内联脚本摘要，确认预探测和提交均拒绝，备份及原件不变。对照不相关 CSP、可重算本地 SRI、无法定位且命中旧摘要的自定义协议、同分包短消息与多处歧义。 |
| B4、C2–C4 | 以模拟数据在选中网关和元数据记录加入时间戳，核对 Tab 3 的线路与模型。未知鉴权和代理字段仍拒绝。补测大小写不同的 Finder 元数据、声明的外置文件及软链接。 |

### 需要独立测试虚拟机的项目

仅在可整体回滚、与个人数据隔离的测试系统中执行真实客户端启动、重启和恢复。每次使用同一来源的原版和独立可写副本。记录首次启动与重新打开后的画面、菜单、输入区、门户是否可用及授权状态。对可写且受支持的副本验证组件共存和移除顺序，逐个比对还原前后的主包、副包、程序、Info.plist、Framework、原生模块与签名。任一核心检查失败均应保留原件，并单列错误和可恢复性。完成后把摘要与现场结论追加到 [macOS 实测记录](macos-acceptance-2026-12-20.md)，区分夹具、实机、未验证三类结果。

## Phase 4 联合复验

沿用 Q30 的 29 项历史口径。15 项通过、14 项部分验证，以下新增项目单独记账。Apple Silicon、Intel 及 Rosetta 分栏。默认配置和允许的定制配置分别记录归档提交、操作系统、CPU、客户端应用版本、包版本、来源与副本身份。对外回执不得带账户、凭据、个人路径、深链全文或未脱敏截图。

### 平台基础与界面

1. 按[联合验收记录](phase-4-joint-acceptance-2026-12-29.md)的顺序执行 `npm ci` 和九道门禁。设置 `CCA_BROWSER_BIN` 和 `EDGE_PATH` 为隔离测试浏览器，第四道使用本地已提取的 Claude 桌面归档，见下文。补跑 `node --test scripts/test-native-builds.mjs` 和 `node node_modules/typescript/bin/tsc --noEmit --noUnusedLocals --noUnusedParameters`。图形回归保留既有主线程、用户确认和焦点规则。
2. 两套布局分别按 ⌘6 打开版本管理。输入框、选择框和可编辑正文内按键不得切页。保留原门户快捷键。检查两处 Applications 的选择、路径遮罩、Codex 语言冲突取消、切换副本后旧确认失效、语言还原和手工导入。只在隔离副本验证写入。
3. 退出重开前后各扫一次。未保存摘要前没有新缓存目录。主动保存后，检查共享目录下 `scan-cache` 为 0700，密钥和密文为 0600。单独改变未打包树，再保持归档长度与修改时间不变改动副本，分别确认失效。写入前校验必须读真实文件。轮转审计后重放同一事务不增行。语言冲突和归档还原两种动作可以共用事务 ID。
4. 对每个 Mach-O 切片复核 Team ID、权限、强化运行时、签名和原始封印。只读卷、AppTranslocation、半拷贝拒写。原生 Codex 只修改受管语言项，受限 Claude 和 Antigravity 保留离线查词与已验证备份还原。不得剥离权限或重签框架。

### 运行时和更新包

```sh
cargo test --locked -p workbench --lib macos_bundle_payload_verifies_both_architectures -- --nocapture
cargo test --locked -p electron-state --lib scan_cache
cargo test --locked -p tx-engine --lib private_store
cargo test --locked -p workbench --lib audit_store
```

合成 Mach-O 回归会检查两种架构、损坏、重新读取及拒绝错误目标，不执行归档内程序。实包验证另备合法的 `app.asar`、签名清单及 `stock_runtime_offline_roundtrip` 所需六个离线文件。仅在该条命令中传入完整样本目录。核对日志里 Darwin 两项确实出现所测版本的 `claude.app.tar.zst`，只有测试退出码不足以证明用到了正式样本。第四道的 `test-claude-runtime-mirror.mjs` 需要可访问只读镜像，放入 `target/fixtures/claude-runtime/app.asar` 即可。

```sh
CCA_CLAUDE_RUNTIME_FIXTURES="$RUNTIME_FIXTURES" cargo test --locked -p workbench --lib stock_runtime_offline_roundtrip -- --nocapture
node scripts/check-macos-bundle.mjs --arch "$ARCH" --update-sha256 "$EXPECTED_SHA256" "$DMG"
```

`ARCH` 使用 `arm64` 或 `x86_64`。从独立可信的更新记录取得预期摘要。变更摘要应在挂载前被拒绝。合法样本由系统只读挂载，不自动打开，核对管理器标识、版本、架构和签名，检查卸载卷成功。另在允许交接的测试机上，通过管理器更新页验证取消不挂载、替换文件后拒绝、确认后系统能打开正确卷、完成前不抢先退出。挂载脚本不代替用户交接测试。**非独立虚拟机严禁用临时 HOME 或 CFFIXED_USER_HOME 启动原厂 Claude.app。**

### WKWebView 和 Antigravity 主窗

```sh
cargo test --locked -p cca-app-manager --features macos-webview-test --test macos_verification_webview -- --run-wkwebview
cargo test --locked -p cca-app-manager --features macos-webview-test --test macos_verification_webview -- --run-wkwebview --localhost
cargo test --locked -p cca-app-manager --features macos-webview-test --test macos_verification_webview -- --run-connection-webview --background
```

第一轮保留数字回环，第二轮走 localhost。预算确认前请求数为零，确认后只允许预期的两个本地请求。再按 Phase 0 记录复核 `[::1]`、无端口与 80 等价、同源路径变更和跨源强制重输。

仅在已开启 Antigravity App 独立账户状态入口的构建上运行下条。它向本进程 AppKit 送入构建配置允许的请求，不注册系统协议。验证错误方案、多 URL 和拆分事件被拒绝，独立点击只交付一次，主窗选中正确客户端，重复唤醒不生成切线预览。未启用的构建应拒绝该链接。另用已安装候选分别核对冷启动和最小化主窗的真实唤醒。缺少该构建或 GUI 时标为待验。

```sh
cargo test --locked -p cca-app-manager --features macos-webview-test --test macos_verification_webview -- --run-connection-webview --background --antigravity-status
```

## 本次联合复核

保留前述 Q30 编号和已有结果。此次在 Windows 与 Ubuntu WSL 复核了共享逻辑，Mac 验收需另记架构、构建配置、源码提交和现场条件。真实安装及破坏性测试仅在独立虚拟机的可丢弃数据上进行。禁止在非独立虚拟机使用临时 HOME 或 CFFIXED_USER_HOME 启动原厂 Claude.app。

### 先跑隔离夹具

```sh
cargo test -p workbench --locked --lib -- compatibility:: coordinator::downgrade:: deep_clean:: clearing_audit_must_check
cargo test -p workbench --locked --test codex_localization -- conflict
cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract
npm run test:effects -- client-controls.test.jsx connections.test.jsx process-review-ipc.test.jsx
```

### 新增现场判据

1. 在可丢弃的 Codex 测试配置中应用语言，再在两个布局尝试「处理语言设置冲突」。没有冲突时必须保留原还原记录。手动改变受管语言并增加 MCP 字段，重新核对副本后选择保留。只有确认的语言冲突记录被清理，其他配置不变。配置损坏或记录指向别处时保留现场。核对两个 Applications 目录切换不会沿用旧确认。
2. 用离线合成归档测试同版本重装。分别仅允许汉化、仅允许门户，核对实际生效与待恢复状态。补测带 v 前缀的版本以及未激活的自定义词库源目录丢失。禁止用真实受限应用改包验证，原有切片权限、签名与只读拒写条件保持。
3. 在隔离目录重放回退快照删除中断。审批轮转并滑出最近 500 行后仍能按原根、原事务和摘要恢复。待结算时应拒绝清空审计。审批摘要不符时保留密钥与快照。使用合成密钥库，不操作个人钥匙串。
4. 模拟访达拒绝移动到废纸篓，确认 L2 备份、L3 缓存、L4 配置和凭据不被连带删除。准备收据、签名备份计划或 GC 正在结算时应阻止清理。空的备份准备目录不应永久阻止卸载。模拟配置备份后发生同长度改写，新内容必须保留。
5. 在默认和受限配置下复跑上文 WKWebView 的数字回环、localhost 与主窗深链。普通关闭与重试仍使用原命令参数。Linux 人工复核票据不能在 Mac 上授权操作。核对真实 DMG、运行时、签名及挂载等未签收项目，区分只读预检与 GUI 验收。

## 调用链与中断恢复复验

本轮以 `2794401` 为对照。沿用 Q30 以及上文全部跨阶段检查。记录每台 Mac 的架构、系统、构建配置、源码提交和实际执行的测试。下列命令只使用隔离夹具。Windows 进程内门户、Linux 进程人工确认均保留原平台的验收归属。

```sh
cargo test --locked -p workbench --lib -- compatibility:: coordinator::downgrade:: coordinator::replacement:: manager_opener_timeout
cargo test --locked -p connections --test switch -- handoff::
cargo test --locked -p cca-app-manager --lib -- unix_installer_dispatch
cargo test --locked -p cca-app-manager --test connections_ipc --test ipc_contract
npm run test:effects -- connections.test.jsx client-controls.test.jsx process-review-ipc.test.jsx
```

1. 在两个 Applications 目录的可切换副本间切换。用合成值填写未保存密钥，再切换副本。密钥、余额、进程授权和原有确认都应消失。延迟返回的保存、删除、应用、恢复和导入回执不能清空新草稿、弹出旧错误、安装旧插件或让新副本一直处于忙碌状态。确认从 Desktop 联动 Code 时，切换后不会继续派发尚未开始的第二次写入。
2. 在受控测试进程内模拟 `open` 成功、返回失败及未及时退出。先核对审计已同步，再检查系统是否明确受理。只有确认成功才进入受控退出。助手等待上限为 30 秒。等待期间尝试导入或删除档案，应保持原状。超时后应提示先检查系统窗口、解除退出预约、要求重新校验。用真实 DMG 和 AppKit 验收须在独立测试虚拟机内执行。记录 Cmd+Q、重复点击、系统提示和安装卷挂载结果。
3. 在独立虚拟机用测试配置完成同版重装，记录健康确认前后的物理安装根。单独关闭自动恢复、改选另一副本、换入同版本不同内容三种情况下都应停止原任务。无改包权限的应用继续只读。Codex 原生语言路径复核包摘要、公证和签名不变。重启两次，核对恢复动作、审计次数与归档状态。
4. 在可丢弃配置和合成凭据库验证同值双档案重命名、待用档案删除、端内修改模型和凭据后追加 MCP、Claude Code 跨线路签名清理。中断后重新打开两次，仍只允许已保存且归属一致的线路。另核对 Claude 两个配置目录在任一侧有未完成恢复时不得接受互相冲突的操作。
5. 受控回退使用独立测试数据库，校验 SQLite 主文件、WAL 与会话索引。快照完成后改动配置或移走密文，部署应中止。恢复途中新增热回滚日志应停止重试。删除快照的尾部中断只能依据完整凭据收尾。对包含未识别文件的目录保持原状，只读列表不能代为清理。

非独立测试虚拟机严禁用临时 `HOME` 或 `CFFIXED_USER_HOME` 启动原厂 `Claude.app`。真实钥匙串、系统凭据提示、窗口焦点、安装和注销操作继续按上文的现场限制执行。交回脱敏结果及未执行原因，不上交密钥、配置原文或用户会话内容。

## 签名中断复验

先在 Intel 与 Apple Silicon 分别运行下列隔离测试。记录源码包提交、架构、系统和构建配置，交回脱敏证据。Windows 的 Authenticode 实验不能推断本机 codesign 或 Gatekeeper 的时延。

```sh
cargo test --locked -p electron-state --lib -- platform_signature::probe:: platform_signature::macos:: interrupted_signature_probe
cargo test --locked -p workbench --lib -- macos_seal_timeout
node --test scripts/test-error-copy.mjs
```

1. 使用已知有效的三个应用副本，分别在空闲及常规构建同时运行时核对签名结果。完整性、应用标识、Team ID 和 Gatekeeper 都要通过。一次预检成功不能代替提交时的再次核对。
2. 在隔离测试中分别模拟封印检查超时、签名详情读取中断、输出截断及资源不足。验证提示可重试，不误报未签名、不引导手动接纳、不创建或替换备份。核对真正缺件、错误 Team ID 和 Gatekeeper 明确拒绝仍按对应分支处理。
3. 在独立测试虚拟机核对第二次验证中断时已有原件和备份不变，下次能重新探测。已有可信备份仍可执行原样还原，内容发生额外变化时不得覆盖。保留原有受限权限和零重签策略。非独立测试虚拟机严禁以临时 HOME 或 CFFIXED_USER_HOME 启动原厂 Claude.app。

## 并行审查后的场景

上一轮候选代码截止 `26be311`，该轮归档另含验收记录。默认与定制配置各自通过两种 Mac 架构的全目标检查（含 WKWebView 测试代码）。[Windows 45 组回放](joint-signature-portal-review-2026-12-29-fixtures.json)与 Windows、WSL 的四轮门禁均通过。以上结果不计为 Mac 实机通过。

分别用默认构建和本机已有的定制配置，核对[审查清单](joint-signature-portal-review-2026-12-29.md)中的跨平台行为。只用隔离夹具先运行以下测试。不要导入生产密钥或启动真实客户端。

```sh
npx tsc --noEmit --noUnusedLocals --noUnusedParameters
cargo test --locked -p electron-state --lib -- entitlements_require profile_presence interrupted_store_registration
cargo test --locked -p adapter-claude --lib -- reviewed_groups_can electron_renderer_imports bridge_must_belong
cargo test --locked -p workbench --lib -- cold_scan_and_language_probe installer_probe_failures
cargo test --locked -p connections --test switch -- last_profile_requires interrupted_desktop_retirement interrupted_library_delete
```

| 环境与操作 | 验收证据 |
|---|---|
| 普通账户只读检查两个 Applications 目录，分别选择同一产品的不同副本。重启管理器后做扫描、连接预览和后台预探测。 | 确认实际应用版本、安装位置、来源与当前副本。对比操作前后分析缓存、密钥、锁和审计。单纯读取不创建文件。区分用户已启用的独立自动恢复任务。 |
| 对隔离应用副本检查签名、受限权限、存在或悬空的 `Contents/embedded.provisionprofile`。在受限客户端打开并关闭离线查词。 | 受限副本禁止重签。核对包的签名、归档、plist、备份都未变。查词弹窗限制焦点，关闭后回到原入口。支持原生词典的 Codex 只改变受管语言字段。 |
| 定制构建的连接页检查 Antigravity 插件入口、隐私开关和四类连接的本机回环预览。 | 区分 macOS 用户级插件与 Windows 进程内门户。开关隐私后地址和清理路径保持遮蔽。大写 localhost 与默认端口能回读，跨源必须重新输入密钥。未经点击不得请求模型列表。 |
| 仅在独立测试虚拟机用合成账户切回官方，分别测试删除非活动与最后一条档案、批量历史迁移中断和再次恢复。 | 保留后加的 OAuth、MCP 与 TOML。最后一条必须先切回官方。只清对应的休眠凭据，恢复不借用其他分组的密钥。核对批量迁移的数据库、日志和用户新写入的记录。 |
| 通过实际主窗口核对管理器发布页。从另一个窗口发起相同请求，定制构建另用未配置或过期的候选页。 | 主窗口仅能打开当前渠道允许的地址。其他窗口及未核对来源拒绝。此步骤不安装、不发布、不写入兼容数据。 |

交回的记录逐项注明实机架构、系统、构建配置、应用与包版本、入口、测试范围和结果。保留摘要与错误类别，去掉个人路径、会话内容、凭据和私有服务地址。

## 独立交叉复核追加验证

已完成较早候选测试的实机，请在同一设备记录本次完整提交号，补跑以下三项。保留原记录中的版本、温度状态、退出码和计数。

- 对 Codex 的两个可空上下文限额分别检查未设置与明确设置的导入、预览和切线，确认未设置时仍有字段且值为空。配置缺字段时不得推断用户设置。
- 使用合成事务测试手工解除。实际日志缺失的活动事务目录必须先阻断新操作，仅在人工确认后收尾。非空损坏文件和无法识别的记录始终保留，不能把诊断结果写回原文件。
- 验证可写副本的归档规划目录在每次核验结束后释放。Windows 的 Codex 侧栏组合操作由 Windows 用例验收，Mac 继续按实际可用的菜单入口和原生词表路径核对。


独立复核的前置对照使用 `7bc38c7`。本轮交付以 `0.1.0` 终态验收为准。接收时以压缩包实际提交号和配套校验文件为准。先确认和旧的 `7139a02` 交接包分开存放。下列夹具验证不用真实服务商账户，也不要求启动原厂应用。

```sh
cargo test --locked -p electron-state --lib -- preparing_journal_precedes_preimages
cargo test --locked -p tx-engine --lib -- journal::boundary_tests
cargo test --locked -p connections --test switch -- retirement:: batch_recovery
cargo test --locked -p adapter-claude --lib -- joint_legacy_bridge joint_electron_bindings
cargo test --locked -p workbench --test suite_a_claude_antigravity -- interrupted_gateway_handoff
cargo test --locked -p installer --test suite_e_offline -- managed_l2 shared_cli
python3 -B -m unittest discover -s tests/macos-acceptance -p 'test_service_probe.py'
python3 -B -m unittest discover -s tests/macos-acceptance -p 'test_q13_reboot.py'
python3 -B -m unittest discover -s tests/macos-acceptance -p 'test_q9_session.py'
```

Q9 单测要求 Python 3.11 或更高版本。记录因解释器或系统条件跳过的用例，不计入通过数。

| 实机范围 | 操作和验收判据 |
|---|---|
| Intel 和 Apple Silicon，默认及定制配置 | 对照系统和用户 Applications 目录的副本。分别在操作等待、确认版本、关进程、接纳返回时重扫并切换副本。原提示应撤下，旧请求不得重试。仅备份状态变化时可继续。 |
| Services 与桌面更新 | 用已固定模板验证唯一宿主和完整的「CCA-App-Manager · 预览切回官方」菜单，分别记录直接文字和转义输出。打开更新页或下载目录时改源，旧操作的迟到错误不能覆盖当前结果。开启隐私前后的常驻提示不得泄露文件名。 |
| 独立测试虚拟机，使用合成凭据 | 以 A 使用中、B 仅暂存开局，删除 B，保留 A 草稿。Claude 另测 A 休眠后切到 B、删除 A、再回官方。已删的受管 UUID 不复活，MCP、OAuth、外部字段保持原样。Codex 删除活动档案后模拟回切中断，再起客户端应推迟历史恢复，退出后核对 SQLite、JSONL 与配置。 |
| 独立安装目录 | 模拟两个 CLI 共享目录、第二款登记未完成和卸载中断后新增另一所有者。保留其 PATH、二进制和归档。对桌面副本分别检查单清备份与整套卸载。未选中的副本、活跃事务和仍需的 Store 证明均应保留。核对 L2 预览不含活动目录 `tx/`。用隔离夹具在已勾选和未勾选 L2 的待重放计划中分别插入该目录，两种情况下均应拒绝执行并保留日志和目录。 |

Windows 的原生网关交接和 Authenticode 有独立证据。macOS 请按前节分别实测 codesign、Gatekeeper、受限重签和恢复行为，不以跨目标检查代替。非独立测试虚拟机禁止通过临时 `HOME` 或 `CFFIXED_USER_HOME` 启动原厂 `Claude.app`。

## 一、拿到真实样本后才能定下来的改动

> 下列第一至第五节保留历次实机验收记录和分发计划。原有 1.x.x、2.x.x 阶段划分及其升级条件不适用于本轮。验收 0.1.0 时跳过旧用户覆盖安装、跨版本凭据迁移及旧回执复用。仅按[本轮核对](#本轮-010-核对)执行已具备条件的项目。

| 优先级 | 取证与处理 | 放行条件 |
| --- | --- | --- |
| P0 发布者与权限 | 从独立可信的官方渠道获取三端原件，用下方命令记录 ID、Team、架构、版本、签名链、系统评估和归档摘要。交叉核对两个版本与两种架构。[发布者配置](../../crates/engines/electron-state/src/platform_signature.rs)已核对 Codex、Claude、Antigravity 对应的 `2DC432GLL2`、`Q6L2SF6YDW`、`EQHXZ8M8AV`。换版继续复核原件。 | 同名异物、同 Team 不同产品、不同 Team、损坏签名、系统评估失败均拒绝。Claude 单独核对 Cowork 权限，发现虚拟化权限或无法解析时继续拒写。逐架构核对动态库验证和强化运行时权限，静态签名成功后仍需实际冷启动。不得为通过本轮测试关闭检查。 |
| P0 包结构与还原 | 逐端核实真实可执行名、双归档、plist 完整性字典、Framework 版本目录和活动槽、嵌套签名、链接、执行位、扩展属性。对照 [签名流程](../../crates/engines/electron-state/src/bundle_signing.rs) 与 [基线](../../crates/engines/electron-state/src/baseline.rs) 补实际布局差异。 | 原件 → 修改 → 冷启动 → 完整还原 → 再启动均通过，原签名与数据恢复。任何一架构只有静态检查通过都不算可发布。 |
| P1 目录和版本 | 逐项核对实际镜像与官方源的架构、签名、摘要、短版本、构建号和 ASAR 版本。单查 Codex Intel 是否有官方源、Claude 通用包和 Antigravity 两架构。若版本语义不同，在 [安装发现](../../crates/workbench/src/scan/macos.rs) 加有真实样本的产品规则。 | 现状按唯一安装、短版本与可读 ASAR 核对，构建号独立记录。缺包或版本冲突保留待核验。ZIP 走访达手动安装，可信且架构匹配的 DMG/PKG 交系统打开。 |
| P1 会话和网关 | 在隔离测试账户下确认 Claude Desktop 的 1P、3P、组织、项目与索引布局，核实 Antigravity App 原生网关字段及读写路径，确认 CLI 配置和历史目录。 | 当前 1P、3P 历史分开。只有证实归属并验证冲突、删除、并发追加和回退后，才考虑开放同步。Antigravity 使用普通网关，Mac 不写进程内插件专用凭据。 |
| P1 分发与升级 | 1.x.x 从实际渠道下载两种架构的 DMG，验证最低目标系统、Intel 原生和转译运行。默认构建与定制构建共用标识和协议，分开安装后再测共存与错版拒绝。保留最后一个 1.x.x 发行包和隔离用户数据，供 2.x.x 覆盖升级。 | 1.x.x 按实际首启路径记录可用范围。2.x.x 增验发布者身份、公证、离线首启和从 1.x.x 升级后的凭据延续。 |

### 判断签名结果时先确认对象

| 对象 | 第一阶段 1.x.x | 第二阶段 2.x.x |
| --- | --- | --- |
| CCA 管理器及 DMG | 无 Developer ID。记录实包是否使用本地签名（ad hoc）。Developer ID、公证、装订记为「本阶段不适用」，管理器检查不加 `--distribution`。 | 接入正式身份后，核对批准的 Team ID、签名链、系统评估和公证票据。对最终 DMG 及其中的 App 分别验收。 |
| Codex、Claude、Antigravity 官方原件 | 核对各自的 Bundle ID、发布者 Team ID、签名和系统评估，来源不明时禁止新写入。 | 沿用原件检查。CCA 取得证书后也不能替第三方客户端证明来源。 |
| 汉化后的客户端及其备份 | 在暂存副本完成本地重签和校验。还原后复核原厂签名与原始摘要。 | 沿用本地重签和精确还原，CCA 的发布证书仅用于自有发行物。 |

## 二、第一台 Mac 的执行顺序

使用独立标准用户、合成历史和测试凭据。先 Apple Silicon 原生，再 Intel 原生和 Apple Silicon 上的 x64 管理器。记录系统版本、物理架构、管理器进程架构与客户端二进制架构。系统和个人 Applications 目录、区分大小写的卷及带中文空格的路径各测一次。深清涉及整个账户，复制一个应用包不足以隔离数据。

### 1. 编译并检查两种构建配置

在仓库根目录执行。默认配置只注册 `cca`，Mac 定制构建也不叠加 `tauri.portal.conf.json`。先保存默认构建的检查结果，再用定制配置构建同名应用。

```sh
sw_vers
uname -m
ulimit -n 8192 || true
unset CCA_FLAVOR_CONFIG
npm ci
npm run build
npm run test:privacy
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
CI=true npm run tauri:build -- --bundles dmg --ci -- --locked
node scripts/check-macos-bundle.mjs --arch "$(uname -m)" target/release/bundle/dmg/*.dmg
(
  export CCA_FLAVOR_CONFIG="$PWD/src-tauri/tests/fixtures/portal-locked.json"
  cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract
  npm run tauri:build -- --bundles app --ci -- --locked
  node scripts/check-macos-bundle.mjs --arch "$(uname -m)" target/release/bundle/macos/*.app
)
```

如目录中有多个产物，参数传单个实际路径。交叉构建检查显式传 `--arch arm64` 或 `--arch x86_64`。当前[持续集成](../../.github/workflows/ci.yml)检查定制构建 App，[发布流程](../../.github/workflows/release.yml)检查管理器的双架构 DMG。以上命令适用 1.x.x，正式签名流程留给 2.x.x。

命令行无交互构建 DMG 时显式设置 `CI=true`。仅传 `--ci` 时本机仍运行了用于窗口排版的 Finder AppleScript，找不到中间卷时打包中断。交互式拖装和最终分发件的外观仍须单测。

默认 Release 的词库仅含简中。B1、B2 验证台繁和港繁时，另建启用 `traditional` 的测试构建，记录所用特性，不把该结果算入默认包。Codex 自带可用的语言目录且没有任何归档修改时，检查语言配置与还原记录，原厂签名、整包内容和属性应保持原样。有实际补丁时仍要走暂存签名、深验和还原。

#### 1.x.x 无 Developer ID 的首启验收

1. 在干净标准账户中通过浏览器下载正式渠道的 DMG。核对架构、SHA256SUMS 和构建来源，保留下载隔离属性。将应用拖入「应用程序」，从访达启动，分别记录第一次提示和再次启动结果。
2. 对下载件运行 `node scripts/check-macos-bundle.mjs --arch arm64 "$dmg"`，将 `$dmg` 换成实包路径，Intel 包改用 `x86_64`。[检查脚本](../../scripts/check-macos-bundle.mjs)的普通模式会记录管理器的 `observedTeam`、`signatureKind` 和 `strictSignature`，严格验签失败时返回非零状态，不调用管理器的 `spctl`。用 `/usr/bin/codesign -dv --verbose=4 "/Applications/CCA-App-Manager.app"` 查看实际签名类型。Team 为空时还需区分本地签名、未签名和损坏。若构建采用本地签名，严格验签失败须排查。
3. 若系统仅提示无法验证开发者，在确认来源和完整性后，按 [Apple 的单个应用确认流程](https://support.apple.com/zh-cn/102445)验证「系统设置 → 隐私与安全性 → 仍要打开」。记录为「需用户确认后可启动」，与「直接启动」分开统计。若策略禁止、包损坏、出现恶意软件警报或摘要不符，停止并记为受阻。不得关闭 Gatekeeper、批量清除隔离属性或现场重签下载件来取得通过结果。
4. 重新登录、离线重启和覆盖安装下一版，复查 Keychain 授权、已保存线路、`cca://` 预览及备份可读性。发布说明写清无 Developer ID、未公证、实际首启步骤和已测系统。无法完成首启的组合保留为受阻。

如运行路径含 `AppTranslocation`，核对标准账户、唯一运行实例、只读挂载来源、原始应用与运行程序摘要。仅在挂载来源精确指向本轮副本时继续。来源不符或无法确认时保留现场，不退出其他实例。

#### 2.x.x 正式签名与迁移验收

按 [Apple 公证要求](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)和 [Tauri macOS 签名说明](https://v2.tauri.app/distribute/sign/macos/)接入 Developer ID Application。完成签名、公证和装订后，在真实下载的最终产物上执行下列检查。替换路径及目标架构。

```sh
dmg="$HOME/Downloads/CCA-App-Manager.dmg"
node scripts/check-macos-bundle.mjs --distribution --arch arm64 "$dmg"
/usr/bin/codesign --verify --verbose=2 "$dmg"
/usr/bin/codesign -dv --verbose=4 "$dmg"
/usr/sbin/spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
/usr/bin/xcrun stapler validate "$dmg"
```

`--distribution` 校验镜像内 App 的 Team 是否存在、严格签名、系统评估和装订状态。它不比对指定 Team，也不检查外层 DMG 的签名与票据。逐一核对两层发布者和批准的 Team，留存公证结果、最终摘要及离线首启证据。正式签名失败时暂停 2.x.x 发布，不自动退回 1.x.x 流程。

离线首启单独使用未打开或评估过该版本的干净系统。保留浏览器下载隔离属性，核对摘要后，在首次挂载 DMG 前断网。记录挂载、拖入安装、首次启动的提示和结果，避免先在该环境中联网运行上述检查。

迁移要用**原有 1.x.x 用户**覆盖安装一次，再用新用户全新安装一次。记录 Keychain 是否再次请求授权、拒绝后是否保留原数据、重新授权能否恢复线路，以及协议归属、历史、备份和还原是否正常。测试升级前先保存可回退副本。

### 2. 采集三端未修改原件

按实包替换路径和架构，Codex 也可能叫 `Codex.app`。只记录脱敏摘要，不上传原包、完整权限、证书转储或用户配置。

```sh
node scripts/check-macos-bundle.mjs --product codex --arch arm64 "/Applications/ChatGPT.app"
node scripts/check-macos-bundle.mjs --product claude --arch arm64 "/Applications/Claude.app"
node scripts/check-macos-bundle.mjs --product antigravity --arch arm64 "/Applications/Antigravity.app"
/usr/bin/codesign --display --entitlements - --xml "/Applications/Claude.app" | /usr/bin/plutil -p -
```

对原件要求 `strictSignature` 与 `systemAssessment` 均为真，另核对可信来源和 Team。修改后预期为本地签名，不能据此认定为官方。保留前后对照，恢复后重跑。

有独立名称和应用标识的定制构建，核验时也要给 `scripts/check-macos-bundle.mjs` 传入构建所用的 `--config "$OVERLAY"`。配置需显式给出 `productName` 和 `identifier`。检查文件名或标识不匹配时停下，不从被测包反推预期值。

### 3. 在图形登录会话中运行自动化

```sh
cargo test --locked -p cca-app-manager --features macos-webview-test --test macos_verification_webview -- --run-wkwebview
node scripts/check-uninstall-history.mjs
```

第一条在主线程用 WKWebView 操作实际前端和回环服务。已有图形会话但需避免抢占焦点时，在 `--run-wkwebview` 后追加 `--background`，使用独立隐藏窗口，保留原超时。这种模式不覆盖可见窗口、输入法或键盘焦点验收。确认预算前请求数为零，确认后恰好两次，切页后可见核验报告，输入和审计不留密钥。

另可复跑 [A4、A5 隐藏窗口测试](../../src-tauri/tests/support/macos_connection_webview.rs)。先完成前端构建，在隔离构建环境中保留原工具链目录，再运行下列命令。该场景使用合成账户，不注册系统协议，不访问真实钥匙串。

```sh
(
  set -eu
  qa="$(mktemp -d /private/tmp/cca-webview.XXXXXXXX)"
  trap 'rm -rf -- "$qa"' EXIT
  mkdir -m 700 "$qa/home"
  export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
  export TMPDIR="$qa/" HOME="$qa/home" CFFIXED_USER_HOME="$qa/home"
  export CODEX_HOME="$qa/home/.codex" CLAUDE_CONFIG_DIR="$qa/home/.claude"
  cargo test --locked -p cca-app-manager --features macos-webview-test --test macos_verification_webview -- --run-connection-webview --background
)
```

第二条仅在可丢弃的测试目录使用。默认只检查历史文件。[Q30 三端清理与 SQLite 历史核验](macos-acceptance-2026-12-20.md#q30-三端清理与-sqlite-历史核验) 的自动联测会自行准备两份测试库，覆盖提交前后及独立重开。手动对照索引时，使用 Node 24，明确指定测试用的 HOME、CODEX_HOME 和 CLAUDE_CONFIG_DIR，在第二条命令后加 `--codex-sqlite`。没有可用数据库时，带此选项的检查会停止。

第二条在做 E3 前单独启动，准备好三端合成历史并保持进程运行，操作后按回车。要求 `missing`、`changed`、`errors` 均为零，单列新增、追加和跳过的链接。核对样本覆盖范围，另看客户端重启后能否实际打开并续接会话。

在启用了 Codex 侧栏账户状态的定制构建环境中，还可单独复跑 [D2 空目录首次配对和复启](../../src-tauri/src/sidebar_bridge/tests.rs)。需要 Node。测试用两个新进程共用临时 HOME，实际配对并检查退出清理，不操作已装的 Codex。

```sh
cargo test --locked -p cca-app-manager --features macos-webview-test --lib sidebar_bridge::tests::macos_sidebar_publishes_on_first_launch_and_restart -- --ignored --exact
```

只用与 [release_localization](../../crates/workbench/tests/release_localization.rs) 断言相符的未修改样本测补丁规划，分别设置 `CCA_CODEX_ASAR`、`CCA_AG_ASAR` 或含两归档的 `CCA_CLAUDE_DIR`。每次执行 `node scripts/measure-localization-macos.mjs codex`，客户端参数可换为 `antigravity` 或 `claude`。核对 cold、warm、restart 的输入及输出摘要、耗时、RSS 和缓存命中。其他版本先留样校准。规划数据不含应用复制、签名或启动。

## 三、逐项实机验收

以下每项都需要记录环境、结果和证据。标记通过、失败、受阻或不适用，失败时附最短复现和最后一个安全状态。每个客户端和架构单独给结论。

### A 管理器和系统

- [ ] **A1** 从实际下载的 DMG 安装，核对图标、架构、菜单、版本、升级和两版边界。1.x.x 区分直接启动、确认后启动、受阻。2.x.x 另验签名身份、公证和离线首启。
- [x] **A2** 两处 Applications 分别安装、并存、缺件、旧名和新名，排除 ChatGPT Classic、Antigravity IDE 和旧便携残留。扫描、写入、备份及启动均指向同一个目标。 [本机分层通过](macos-acceptance-2026-12-20.md#修复版-9-逐项复核)。原厂双目录识别、测试应用真实启动、独立备份已分层验证。双原厂窗口联动未验。
- [x] **A3** 关闭窗口但保留进程，仅剩 Helper、CLI、语言服务或 Cowork，再测权限失败和重启竞态。只处理用户确认的目标，未退出前不修改。 [隔离进程测试通过，日用进程未退出。](macos-acceptance-2026-12-20.md#第二轮补测)
- [x] **A4** WKWebView 验中文输入、缩放、深浅色、键盘焦点、⌘ 快捷键、Dock、关闭和退出，以及提交中退出、取消、隐私遮罩与错误提示。 [Apple Silicon 标准账户交互和隔离安装事务通过。](macos-acceptance-2026-12-20.md#修复版-6-标准账户结果)
- [x] **A5** 冷启动、已运行、最小化和重启后打开 `cca://`（定制构建使用其注册的主协议），只出现一次预览。错误发行版、多链接、过期、重放和取消均无写入。 [Q13 重启后默认协议冷启通过](macos-acceptance-2026-12-20.md#q13-重启后实测)。
- [x] **A6** 三端下载、切源、断点、替换、校验失败、跨架构、同版和降级。只挂载、取消、残缺包和多份安装不能记成功。实际安装后重扫或重启只确认一次，版本确认与官方验签分开。 [Q15 三端真实访达交接与跨进程复扫](macos-acceptance-2026-12-20.md#q15-安装交接与菜单冷启) 在隔离目录通过，覆盖弹窗和物理 Intel 未验。

### B 汉化与还原

- [x] **B1** 仅在发布者、权限和基线都合格时，备份、写入、深验、冷启动、重复、切换语言、还原、再启动。逐文件比较原签名、链接、权限、无关配置。受阻版本验证零写入及原备份还原。[Q14 同一配置六次启动](macos-acceptance-2026-12-20.md#q14-本账户自动化补验) 完成本机隔离验证，发行复测归 E4。
- [ ] **B2** Codex 两包名、菜单、用量、插件市场、设置和语言覆盖。两种卷均保留包内插件清单原文且有提示，用户后改配置保留。 [Q16 旧版实包与界面回归](macos-acceptance-2026-12-20.md#q16-旧版-codex-与汉化提示) 已补，旧包名登录后语言切换仍缺。
- [ ] **B3** Claude 验主副归档、受限权限或权限读取失败、官方登录、3P、Code、Cowork 和订阅。受限版本使用外部入口。
- [ ] **B4** Antigravity App 与 IDE 并存，验动态界面、代码块和用户内容、Framework 活动槽拒写及 App 缓存隔离。[Q24](macos-acceptance-2026-12-20.md#q24-antigravity-内容保护与缓存隔离) 已补默认缓存路径和三语动态内容回归。
- [x] **B5** 模拟磁盘不足、只读、签名失败、换包、链接越界、跨发行版争锁及提交和恢复中断。重启两次，检查事务和审计只收尾一次。 [APFS 独立镜像与故障注入回归通过。](macos-acceptance-2026-12-20.md#第二轮补测)
- [x] **B6** 原包升级、覆盖、移动、改名、降级、主副归档变更、离线或规则失效。仅对已选择且符合条件的版本恢复语言，退出客户端后再做，手动还原或关闭后不再自动做。Mac 不自动注入进程内插件。 [原包覆盖和定制签名频道条件下的恢复通过。](macos-acceptance-2026-12-20.md#修复版-6-本机补验)
- [x] **B7** 分开记录启动、扫描、规划、复制、签名、还原的时间和空间，验缓存密钥权限、损坏回退与重启复用。不可清掉备份或事务。 [本机分段数据与缓存回退通过，可见包日志与后台计时分列。](macos-acceptance-2026-12-20.md#修复版-6-本机补验)

### C 连接与核验

- [ ] **C1** CCA Keychain 首次授权、长记录、覆盖、删除、锁定、拒绝、重新登录及同阶段升级。2.x.x 增验从 1.x.x 更换签名身份后读取旧凭据。失败时保留旧槽，日志无凭据。
- [ ] **C2** 四种配置目标分别做官方 → A → 同地址不同密钥 B → 官方 → 已保存 A，覆盖只保存、取消、外部编辑、并发、提交中断及重启。由真实客户端验证生效。
- [ ] **C3** Finder、Dock、终端比较 Codex CLI 可执行路径、配置根、登录刷新、SQLite、活动和归档会话、分支与续接。[Q19 归档路径与清理复验](macos-acceptance-2026-12-20.md#q19-归档路径与清理复验) 已覆盖合成会话的路径保护与中断恢复，仍缺真实登录刷新。
- [ ] **C4** Claude Desktop 的 MDM、1P 和 3P 目录及分开保留历史。另测 Claude Code 的 Homebrew 与自定义目录、helper、环境变量、索引和续接。
- [x] **C5** Antigravity 真机网关、模型发现、默认模型、Google 回切，确认未写无效专用凭据引用，插件与历史仍可用。2.42.0 arm64 完成两协议隔离验证及 [OpenAI 回环网关切回已登录 Google 账号](macos-acceptance-2026-12-20.md#google-测试账号与跨进程读取)。
- [x] **C6** CC Switch 活动数据库只读导入、链接和 JSON 预览、余额、验 Key、超时、失焦和切换后的迟到响应。保留原协议关联。 [本机数据库、导入与回环服务通过，真实账户另验。](macos-acceptance-2026-12-20.md#修复版-6-本机补验)
- [x] **C7** 三协议 L0–L3 先跑回环，验证预算、取消、跨页、重定向、基线隔离和脱敏。外部端点另用已授权账户及额度。 [仅本机回环通过，真实扣费未验。](macos-acceptance-2026-12-20.md#第二轮补测)

### D 定制构建外部入口

修复版 8 的 Mac 验收分三处观察。Codex 看全局侧栏，Claude 网关看插件、技能及 MCP 连接，Antigravity App 看「自定义 → 已安装」的插件详情。Claude Code 的终端状态栏和 Antigravity IDE 的状态栏各自单测。三端固定左下角入口属于单独的产品功能差异，不把它计为 D1–D5 的加载失败或已通过。

在 Mac 的定制版打开「高级工具 → 服务商名称 → 安装客户端插件」。逐项记录导出、安装、启用和客户端界面。打开工作台不会自动安装。日用账号默认只读。历史 Q9 临时安装已撤下。日用账户不重复安装。本轮仅使用重新核验的导出包和三个独立摘要，不能沿用历史回执。Claude 网关模式可验本地扩展协议，官方订阅、远程连接器和 OAuth 各自需要对应条件。

- [ ] **D1** Codex、Claude 分别安装并移除 Services，菜单只在对应宿主显示，冷热启动均走官方切换预览。Q11 已验逐端热启动和撤下。[Q13](macos-acceptance-2026-12-20.md#q13-重启后实测) 确认两端菜单只在对应宿主可见，Codex 冷启及取消通过。[Q14](macos-acceptance-2026-12-20.md#q14-本账户自动化补验) 确认 Claude 冷启单次收件，配置冲突保护生效。[Q15](macos-acceptance-2026-12-20.md#q15-安装交接与菜单冷启) 使用独立主目录在 Claude 菜单冷启、完整预览并取消。测试服务修改了启动方式。[Q17](macos-acceptance-2026-12-20.md#q17-原版菜单与网关监测) 原版服务冷启后遇到配置冲突，已取消请求。[Q20](macos-acceptance-2026-12-20.md#q20-本账户插件与菜单补验) 原版冷启再次验证冲突取消。仍需配置一致时完成预览及取消。
- [x] **D2** Codex 静态市场、Node 侧栏与原生 MCP 分开测。验 Unix socket、配对文件权限、失焦、升级移位、重复部署与卸载。 [本机分层通过](macos-acceptance-2026-12-20.md#修复版-9-逐项复核)。真实侧栏、配对、失焦和离线装卸已分层验证。登录后同一窗口的遮罩与卸载观察未验。
- [ ] **D3** Claude 本地扩展、远程 MCP、OAuth、3P 连接器和 Claude Code 状态栏。保留用户原自定义命令。 [Q18](macos-acceptance-2026-12-20.md#q18-构建来源与连接器实测) 真实 CLI 本地与 HTTP 同时连接，Desktop 当时未连通。[Q21](macos-acceptance-2026-12-20.md#q21-本账户安装与连接器实测) 已补 3P Desktop 回环 HTTP 及 stdio 连接，仍缺 OAuth 和面板等实证。
- [ ] **D4** Antigravity App 分别验证主动安装、重复保护和手动 ZIP，核对已登录插件详情、停用、重启和卸载。有连接器时另验账户面板。[Q14](macos-acceptance-2026-12-20.md#q14-本账户自动化补验) 已完成 IDE 的 VSIX 独立安装、重载与卸载，[Q20](macos-acceptance-2026-12-20.md#q20-本账户插件与菜单补验) 已验 App 停用、重开窗口、启用和移除。[Q21](macos-acceptance-2026-12-20.md#q21-本账户安装与连接器实测) 已补手动 ZIP、工作台安装、重复保护及窗口重载，仍需停用后完整重启。
- [ ] **D5** 点遍导出包可见动作。Mac 仅交给已注册的主协议在主窗预览或明确的外部网页，禁止依赖未注册的 `cca-portal://`。取消、错版和失效请求无写入。[Q20](macos-acceptance-2026-12-20.md#q20-本账户插件与菜单补验) Antigravity 3 个真实网页入口通过，另两端共 12 个待实点。
  - Claude Desktop 切回官方时，先看是否停在「外部连接请求」。直接退出点「取消请求」（修复版 6 叫「关闭导入」）。验证预览取消时先点「预览变更」，看到变更后点「取消预览」。Codex 已自动进入预览时直接取消。不要点「确认切换」。
  - 分开记录直接关闭、预览后取消、系统服务菜单实际分发。登录页跳过登录后功能，定向投递只验证工作台接收。

### E 卸载、数据保留和发布

- [x] **E1** 各清理级别预览，逐份选择物理应用。独立 CLI、IDE 和钥匙串保留，L4 个人数据单独确认，切换选择后旧确认失效。 [通过三端的双副本与合成配置测试。](macos-acceptance-2026-12-20.md#第二轮补测)
- [x] **E2** 两份并存只移动选中副本至废纸篓并实际放回，核对复扫、受管记录和审计。换包、链接、权限不足、运行中、废纸篓失败时停止，不回退递归删除。 [通过三端的模拟应用和系统废纸篓测试。](macos-acceptance-2026-12-20.md#第二轮补测)
- [ ] **E3** 前后运行历史核验并重启三端。检查未选客户端、其他账号、项目、数据库和 VM。L4 只在另一组可丢弃数据上单测。[Q19 归档路径与清理复验](macos-acceptance-2026-12-20.md#q19-归档路径与清理复验) 已验证链接保护。[Q30 三端清理与 SQLite 历史核验](macos-acceptance-2026-12-20.md#q30-三端清理与-sqlite-历史核验) 已验三端隔离清理与数据库并发，仍需完整可恢复环境。
- [ ] **E4** 核对日志轮转、隐私导出、诊断、最终 DMG 摘要和来源证明。1.x.x 核对首启说明与实测相符，2.x.x 增验内外两层签名和票据。以实际分发件复跑 A1、A5、B1、C1、C2 和 E2。 [Q18](macos-acceptance-2026-12-20.md#q18-构建来源与连接器实测) 远端运行未启动，本地打包脚本补丁通过三份镜像核验。正式件仍待验。

## 四、同类开源项目实现参考

以下链接固定到具体提交或发布标签。第二列记录上游做法，第三列给出 CCA 的实机验证建议。这里只对照源码和说明，未运行第三方脚本。客户端兼容性和发布者身份仍以本机官方样本为准。

| 阶段与用例 | 上游实现 | CCA 在 Mac 上如何验证 |
| --- | --- | --- |
| 1.x.x · A1、B2、E4 | [Codex 中文启动器的 macOS 说明](https://github.com/shibaweidu/codex-desktop-zh/blob/fd5a4c2601708715876bcf234c65e6aaa8baa4d3/docs/MACOS.md#L9-L32)列出 arm64、x64、SHA256SUMS 和本地签名，说明没有 Developer ID 和公证。它在运行时汉化，保留原应用。 | 分架构记录下载摘要、实际签名和首次打开提示。分开验收网页界面与原生菜单。CCA 会修改客户端副本，还须完成 B1 的整包还原。 |
| 1.x.x · B3、B5 | Claude Desktop 中文补丁的 [prepare_frontend_target](https://github.com/javaht/claude-desktop-zh-cn/blob/02ce4ffca24a873cc5d155247e886700ddda3763/scripts/patch_claude_zh_cn.py#L1398-L1423)区分占位目录和包含脚本的目录，遇到两套有效前端时停止。[verify_electron_asar_integrity](https://github.com/javaht/claude-desktop-zh-cn/blob/02ce4ffca24a873cc5d155247e886700ddda3763/scripts/patch_claude_zh_cn.py#L2662-L2692)核对主归档及已声明的副归档摘要。 | 分别准备空目录、目录与 `ion-dist.asar` 同时含脚本、副归档摘要不符的样本。遇到冲突应原样保留。即使摘要正确，仍须独立检查 Cowork 权限。 |
| 1.x.x · A2、B4、E2 | [Antigravity ZH Patcher 的 appInfo](https://github.com/Layrow/antigravity-zh-patcher/blob/f05e96b615c7e81102c7bc5f077fdc3b59a2658b/scripts/probe-antigravity.js#L11-L40)分开探测 App 与 IDE，读取 Bundle ID、产品名、短版本和可执行文件。 | 让 App 和 IDE 分处系统与用户 Applications 目录，再交换位置。扫描、启动、汉化、卸载须指向同一份选中副本，IDE 缓存不变。 |
| 1.x.x · B1、B6 | [Antigravity 简中补丁的 installPatch](https://github.com/contile/antigravity-zh-cn/blob/058c0a99d29ad6c451b18ab353eafddac92e9555/src/patcher.js#L255-L284)区分升级后的新原件和已打补丁的文件，发现原备份缺失或已被打补丁时停止。 | 测首次、重复、官方覆盖升级和备份损坏。以版本、原件摘要和签名核对基线，避免用已修改包覆盖可用备份。 |
| 1.x.x · A5、C6 | [CC Switch 的导入字段](https://github.com/farion1231/cc-switch/blob/23b86b1d6a3356563d7b19ef60ee845de031a9e1/docs/guides/deeplink-site-integration-guide-zh.md#L79-L96)区分 `claude`（Claude Code）和 `claude-desktop`，Codex 使用 `openai_responses`。链接可含密钥。 | 用假密钥在导入界面粘贴链接，核对目标、协议、取消与脱敏。Mac 保留原有 `ccswitch://` 关联，禁止将密钥转发到 `cca://` 或写进日志。 |
| 1.x.x · E1、E2 | [Homebrew Cask 的 trash_paths](https://github.com/Homebrew/brew/blob/318b9209920a2feb5f1622b80f540dace808675d/Library/Homebrew/cask/artifact/abstract_uninstall.rb#L714-L738)分别处理已移入废纸篓和无法移入的路径，提示用户处理失败项。 | 模拟选中副本无权移入废纸篓。报告具体失败项，停止后续清理，保留其他副本和用户数据，禁止回退到递归删除。 |
| 1.x.x → 2.x.x · A1、C1、E4 | CodexBar [显式选择本地签名或证书身份](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/Scripts/package_app.sh#L4-L50)，拒绝身份不唯一的情况。[正式签名参数](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/Scripts/package_app.sh#L589-L598)包含时间戳与强化运行时。 | 2.x.x 构建指定获批身份，缺失、歧义或 Team 不符时停止。用 1.x.x 已存测试凭据验证换签后的 Keychain 授权、拒绝和恢复。 |
| 仅 2.x.x · E4 | CC Switch v3.17.0 的 [Tauri 发布流程](https://github.com/farion1231/cc-switch/blob/v3.17.0/.github/workflows/release.yml#L308-L380)先处理 App，再签名、公证并装订 DMG，最后[分别检查两层产物](https://github.com/farion1231/cc-switch/blob/v3.17.0/.github/workflows/release.yml#L412-L433)。 | 对最终下载件按第二节分别核对 App 与 DMG 的签名、Team、系统评估和装订票据。在独立环境验离线首启。 |

## 五、交回记录

A1、E4 附上发行阶段、下载来源、实际签名类型和首次打开原文。1.x.x 的 Developer ID、公证与装订栏填「本阶段不适用」。2.x.x 分列 App 和 DMG 的 Team 与票据结果，另附 C1 从 1.x.x 覆盖升级的授权与恢复记录。所有截图和日志先脱敏。

| 用例 | 系统与设备 | 管理器版本、发行版、运行架构 | 客户端版本、架构、原件摘要 | 实际结果与证据 | 回滚状态或阻断原因 |
| --- | --- | --- | --- | --- | --- |
| C1、C5 | macOS 26.6.2，Apple Silicon 标准用户 | 1.0.0 工作树，原生 arm64 验收程序 | Antigravity 2.42.0 arm64，[归档摘要](macos-acceptance-2026-12-20.md#客户端副本) | [钥匙串与网关记录](macos-acceptance-2026-12-20.md#google-测试账号与跨进程读取) | 临时凭据、网关和恢复文件已移除，恢复原账号。本轮之后补验临时钥匙串锁定及人工拒绝，修复版 4 另验新身份允许读取，仍缺注销重登和升级 |
| A3、B5、C7、E1、E2 | macOS 26.6.2，Apple Silicon | 1.0.0 工作树及隔离程序 | 受控进程、256 MiB APFS 镜像、三协议回环 | [第二轮补测](macos-acceptance-2026-12-20.md#第二轮补测) | 只在所列环境通过。未操作日用客户端或使用付费端点 |
| R2 复验（与各行重叠） | macOS 27.3，Apple Silicon，独立测试目录 | 1.0.0 定制，arm64 与转译 x86_64 | [当前交付件](macos-acceptance-2026-12-20.md#当前交付件) | [原厂副本、两款命令行客户端、历史、插件与清理](macos-acceptance-2026-12-20.md#r2-隔离复验) | 两份系统评估均拒绝，未在日用账户确认首启。余项见[后续验收需要的环境](macos-acceptance-2026-12-20.md#后续验收需要的环境) |
| R3 复验（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0 定制，arm64 和转译 x86_64 | [两份候选件摘要](macos-acceptance-2026-12-20.md#双架构安装包) | [侧栏移位、原厂 IDE 装卸、独立数据库及归档还原](macos-acceptance-2026-12-20.md#r3-本机验收) | 真实图形会话与发布条件仍未齐备 |
| R4 复验（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0 定制，arm64 和转译 x86_64 | [两份候选件摘要](macos-acceptance-2026-12-20.md#跨平台构建复核) | [标准账户回执与跨平台检查](macos-acceptance-2026-12-20.md#r4-本机验收) | 默认处理器、真实宿主、在线渠道和分发首启待补 |
| R5 首启（与 A1、E4 重叠） | macOS 27.3，Apple Silicon 标准用户 | 1.0.0 定制，arm64 | [本地回环下载件](macos-acceptance-2026-12-20.md#a1a4a5e4-安装与启动) | [首启回执复核](macos-acceptance-2026-12-20.md#r5-标准账户首启) | 首次需用户确认，正常退出两次，复启为单窗口，无二次提示。正式渠道仍待验 |
| R5 修复版（与各行重叠） | macOS 27.3，Apple Silicon，隔离目录 | 1.0.0 定制，arm64 与转译 x86_64 | [新镜像与主程序摘要](macos-acceptance-2026-12-20.md#安装路径与启动入口) | [临时路径保护、原厂归档、切线与插件](macos-acceptance-2026-12-20.md#r5-修复版补验) | 已验证隔离替换，自动评估拒绝。修复版 1 的 arm64 标准账户访达首启已确认，定制清单仍为 404 |
| 修复版 2（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0 定制，arm64 与转译 x86_64 | [写入限制和镜像摘要](macos-acceptance-2026-12-20.md#修复版-2-的写入保护) | [标准账户回执与修复版 2](macos-acceptance-2026-12-20.md#标准账户回执与修复版-2) | 已验受限副本零写入、原备份还原与隔离同版替换，[标准账户已确认首启，未执行复启](macos-acceptance-2026-12-20.md#修复版-2-首启补验)，物理 Intel 未测 |
| 修复版 3（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0 定制，arm64 与转译 x86_64 | [镜像与回归](macos-acceptance-2026-12-20.md#镜像与回归) | [焦点恢复与进程重开](macos-acceptance-2026-12-20.md#窗口与复启) | [单独放行后首启，复启无需再确认](macos-acceptance-2026-12-20.md#修复版-3-标准账户复启)。输入人工回执跳过。此包保留作对照 |
| 修复版 4（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0 定制，arm64 与转译 x86_64 | [两份镜像](macos-acceptance-2026-12-20.md#修复版-4-安装包) | [原生菜单退出保护](macos-acceptance-2026-12-20.md#原生菜单退出保护) | 双架构覆盖通过。[修复版 4 标准账户结果](macos-acceptance-2026-12-20.md#修复版-4-标准账户结果)已核实首启、复启及专项退出保护。全屏输入时隐私模式开启，人工选词跳过。定制清单仍为 404 |
| 修复版 5（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0 定制，arm64 与转译 x86_64 | [R5 修复版 5](macos-acceptance-2026-12-20.md#r5-修复版-5) | 隐私提示、原生输入回调、独立程序 48 项、三端原厂样本及同版覆盖 | 标准账户 55 项隔离回归、专项窗口退出保护通过。首启助手在发起启动前退出 |
| 修复版 6（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0 定制，arm64 与转译 x86_64 | [双架构镜像及验签](macos-acceptance-2026-12-20.md#r5-修复版-6) | 定制频道 r3、22 个目录条目、9 份语言包、同版覆盖、双架构辅助命令 | [标准账户五项交互通过](macos-acceptance-2026-12-20.md#修复版-6-标准账户结果)。系统自动评估仍拒绝，首次配对未确认 |
| B6、B7、C6 | macOS 27.3，Apple Silicon | 1.0.0 定制与默认构建 | Codex 26.1215.61830 等原厂副本 | [修复版 6 本机补验](macos-acceptance-2026-12-20.md#修复版-6-本机补验)，恢复、性能和回环余额通过 | [定制频道后续已验 r3 到 r4](macos-acceptance-2026-12-20.md#q7-标准账户中断与补验)，其他机型或线上账户另验 |
| Q7 与修复版 7（与各行重叠） | macOS 27.3，Apple Silicon | 修复版 6 标准账户，修复版 7 双架构本地验证 | [回执与跳过明细](macos-acceptance-2026-12-20.md#q7-续跑结果与取消按钮修复) | [双架构镜像](macos-acceptance-2026-12-20.md#r5-修复版-7)、隐藏窗口分别取消请求与预览 | 已登录菜单、系统点击、插件联动和修复版 7 正式首启待验 |
| Q8 与修复版 8（与各行重叠） | macOS 27.3，Apple Silicon | 修复版 7 标准账户，日用只读 | [Q8 双账户验收结果](macos-acceptance-2026-12-20.md#q8-双账户验收结果) | [R5 修复版 8](macos-acceptance-2026-12-20.md#r5-修复版-8)，三端实际导出、隔离安装、网关续接、双架构覆盖 | 真实宿主加载、标准账户修复版 8 首启和分发待验 |
| Q9 修复版 8（与各行重叠） | macOS 27.3，Apple Silicon | 日用账户，Claude 保持网关 | [Q9 日用账户三端插件结果](macos-acceptance-2026-12-20.md#q9-日用账户三端插件结果) | 三端插件加载，21 条人工观察符合，2 条主动跳过。已核对 Codex 更正及清理 | 失焦、预览、Codex 移除后界面及 Claude Desktop 提示词待验。后续已补真实终端状态栏 |
| Q10 修复版 8（与各行重叠） | macOS 27.3，Apple Silicon | 标准账户 | [两次回执与排查](macos-acceptance-2026-12-20.md#q10-标准账户结果) | 首启一次确认，复启免二次放行，两次取消，插件说明可见 | 当时未见服务，缺少逐项初始值。Q11 已清除首轮残留 |
| Q11 修复版 8（与各行重叠） | macOS 27.3，Apple Silicon | 标准账户，工作台已启动 | [39 条回执与离线回归](macos-acceptance-2026-12-20.md#q11-清理与服务补验) | Codex、Claude 菜单可见，各一次热预览并取消，移除后重开消失，Q10 与 Q11 均已清理 | 真实菜单默认冷启、其他宿主不可见及覆盖网关目录的完整点击区间尚缺 |
| 修复版 9（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0 定制，arm64 与转译 x86_64 | [镜像与回归](macos-acceptance-2026-12-20.md#修复版-9-本机证据) | A2、D2 分层通过，C2 两款 CLI 同址换密钥五阶段通过 | [Q12 标准账户流程已撤下](macos-acceptance-2026-12-20.md#本账户隔离验收)，两端交叉菜单与默认冷启未验 |
| 修复版 9 本账户补验（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0，R5 修复版 9 | [本账户 17 项补验](macos-acceptance-2026-12-20.md#修复版-9-本账户补验) | Q12 三项补测。原生回调、两端工作流、15 个隔离点击、三端历史及活动数据库通过 | 替换前系统接管缺失，原厂宿主的完整点击和重启未签收。没有更换日用安装 |
| 修复版 9 安装复验（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0，原版已备份 | [系统接管及多链接](macos-acceptance-2026-12-20.md#修复版-9-安装与系统接管) | 单链接实际送达、预览取消及两端工作流通过。独立修复构建拒绝 5 组多链接 | 从未运行状态由系统启动、宿主菜单、重启与交付包复验待完成 |
| 修复版 10 安装复验（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0，双架构临时签名 | [修复版 10 证据](macos-acceptance-2026-12-20.md#修复版-10-安装与多链接复验) | 多链接保护已装机，单链和取消通过。网关缺失、外部及损坏条目均阻止切换 | 过早投递可能无目标。仍需重启后零进程冷启、真实菜单及登录后的插件点击 |
| Q13 重启后实测（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0，修复版 10 | [Q13 回执](macos-acceptance-2026-12-20.md#q13-重启后实测) | A5 通过，两端交叉菜单与 Codex 菜单冷启通过 | 临时服务已撤下。Claude 菜单冷启与末段观察跳过 |
| Q14 本账户自动化补验（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0，修复版 10 与独立候选包 | [实测结果](macos-acceptance-2026-12-20.md#q14-本账户自动化补验) | B1 本机分层通过，三端登录与插件观察、IDE 重载完成 | Claude 冷启被配置保护拦截，15 项部分验证 |
| Q15 安装交接与冷启（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0，修复版 10 与 Q15 候选 | [实测结果](macos-acceptance-2026-12-20.md#q15-安装交接与菜单冷启) | A6 通过，修复残包误判，隔离预览取消通过 | D1 需原版完整预览，14 项部分验证 |
| Q16 汉化提示（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0，独立候选 | [实测结果](macos-acceptance-2026-12-20.md#q16-旧版-codex-与汉化提示) | 两个旧名实包和通知分支已核，修复提示遗漏 | 旧名语言开关受限，14 项部分验证 |
| Q17 原版菜单（与各行重叠） | macOS 27.3，Apple Silicon | 1.0.0，修复版 10 | [实测结果](macos-acceptance-2026-12-20.md#q17-原版菜单与网关监测) | Claude 原版服务冷启送达，两端服务登记与撤下已核实 | 原版服务完整预览仍受阻，14 项部分验证 |
| Q18 构建与连接器（与各行重叠） | macOS 27.3，Apple Silicon | 修复版 10 两种架构及 Q16 arm64 | [实测结果](macos-acceptance-2026-12-20.md#q18-构建来源与连接器实测) | 三份镜像校验、原厂 CLI 两轮装卸通过 | Desktop 连接与正式构建待验，14 项部分验证 |
| Q19 归档与清理（与各行重叠） | macOS 27.3，Apple Silicon | 本地工作树与 Q16 源码加补丁 | [Q19 归档路径与清理复验](macos-acceptance-2026-12-20.md#q19-归档路径与清理复验) | 链接保护、中断恢复、原厂 CLI 与清理回归通过 | 真实登录刷新、完整 VM 与正式分发待验，14 项部分验证 |
| Q20 本账户插件与菜单（与各行重叠） | macOS 27.3，Apple Silicon | 修复版 10 与 Q16 源码加补丁 | [Q20 本账户插件与菜单补验](macos-acceptance-2026-12-20.md#q20-本账户插件与菜单补验) | Claude 原版冲突取消、Antigravity 装卸及 3 个网页、8 组原生回归 | 完整重启、无冲突菜单预览和其他 12 个入口待验，14 项部分验证 |
| 早期记录中的其他 17 项 | 见[逐项记录](macos-acceptance-2026-12-20.md#逐项验收) | [四包构建](macos-acceptance-2026-12-20.md#最终构建证据) | [实包取证](macos-acceptance-2026-12-20.md#实包取证) | 各项均记录已测范围 | 见各项剩余条件，发布未签收 |

任何拒写、签名或数据保留异常都应停止对应操作，保留脱敏证据和可恢复副本。分别写明哪些组合只读、可写可还原、不可用或未验。
