# 三端安装、更新和汉化回归记录

2026-12-13 · Windows x64 · 内置词库 `0.4.0-builtin`

## 使用新版

完全退出要处理的桌面客户端，在新版 CCA 中确认安装目录，再对该客户端执行「重新汉化」或「一键汉化」。已经写进应用的旧词库不会随 CCA 的升级自动变更。AGY 2.40.0 同时涉及预加载入口和原生菜单，需要新版适配器。相同版本号的其他构建如果摘要不匹配，应先核对来源和构建，保留原安装。

## 词条核对

先对照同类项目的词库，去重并校正术语，再对照本机取得的三个版本的原始资源。上游提交、版权和许可证见[第三方说明](../../THIRD_PARTY_NOTICES.md#内置中文词库)。以下数字按单一语言统计，简体和繁体分别验证。静态词条、消息 ID 和运行时替换数之间可能重叠。

| 客户端与核对版本 | 参考与本次改动 | 实包核验 |
| --- | --- | --- |
| Antigravity App 2.40.0 | 参考 [qqxpee](https://github.com/qqxpee/antigravity2-cn)、[社区词典](https://github.com/antigravity-cn-community/Antigravity-Chinese-Localization) 和 [yiheng8023](https://github.com/yiheng8023/antigravity-chinese)。静态词条从 5,570 增至 9,684，动态规则从 62 增至 104。补入项目置顶、配额重置、子智能体、SSH、审批及更新提示等文案 | 原始归档生成的补丁覆盖 `dist/preload.js` 和 10 个原生模块。浏览器测试区分「更新完成后自动恢复」和「更新后需手动重新启动」两种提示 |
| Claude Desktop 19.9903.1 | 参考 [javaht](https://github.com/javaht/claude-desktop-zh-cn) 与 [yiheng8023](https://github.com/yiheng8023/claude-chinese)。静态词条从 377 增至 1,462，新增 52,628 个唯一消息 ID，结合客户端自带简繁体资源 | 分别读取 `app.asar` 和 `ion-dist.asar`。前端 53,085 个 ID 中 52,567 个有译文，动态 52 个全部匹配。已映射消息的参数不兼容和漏写均为 0。其余 518 个保留原值，含品牌、路径、技术标识和纯占位符 |
| Codex Desktop 26.1209.22210 | 参考 [xqnode](https://github.com/xqnode/codex-zh-CN) 及该版本随附的中文菜单。静态词条从 93 增至 146，按消息 ID 补入 53 项，含听写和剪贴板提示 | 原生菜单从 275 项补到 328 项。每版补丁涉及 8 个文件，识别出 110 处替换。该构建已没有旧式 `enable_i18n` 开关 |

### AGY 新版文案核对方法

使用 [扫描脚本](../../scripts/audit-antigravity-strings.mjs) 读取独立 App 的本地渲染器 JS。脚本只解析语法树，输出静态候选、未命中项目和需人工核对的动态模板。复核时检查参数类型和实际显示区域，排除命令、样式及用户内容。可将两次扫描的 JSON 按 `text` 比较。

```powershell
node scripts/audit-antigravity-strings.mjs .\renderer.js | Set-Content -Encoding utf8 .\agy-report.json
```

2.40.0 样本的渲染器 SHA-256 为 `a6b3efbc4b393dcf85219a31d66e27cedc233cfc83312e1e9765db76b4fb37e8`。在同一组 3,044 个候选中，旧版匹配 2,536 个，新版匹配 2,962 个，其中 2,943 个直接匹配，19 个通过标点、空白和大小写归一化匹配。剩余 82 个含品牌名、示例命令、样式和第三方库说明。另提取 113 个动态模板，其中包含错误日志、协议字段和表达式。仅为确认属于界面的句式增加规则。

这是静态资源检查。还需在实际运行中验证服务端下发的文本、登录后才显示的功能及受保护区域。不要把词库命中率当作整机界面覆盖率。

## 审查问题与修复

编号对应本次审查的 9 项 P1 和 10 项 P2。安装与汉化的设计说明分别见[生命周期](../design/lifecycle.md)和[客户端适配](../design/localization.md)。

| 编号 | 触发条件 | 修复后的行为 |
| --- | --- | --- |
| P1-01 | 获取清单或安装包时取消 | 结束本次请求，不再使用缓存启动安装或商店回退 |
| P1-02 | 从 MSIX 首次安装便携版 | 按选定的便携路径解包，独立处理商店部署 |
| P1-03 | 清单和安装包来自同一下载源 | 后端保留真实校验来源，绑定文件、摘要、产品及平台。Windows 启动前另验官方签名和产品身份。其他平台缺少独立依据时仅下载 |
| P1-04 | 切换源或调整清单摘要 | 使旧清单、异步响应和关联安装按钮失效 |
| P1-05 | 同意接受一个未验证的本地版本 | 确认绑定当次文件 SHA-256，切换包、重试或进入目录更新时重新检查 |
| P1-06 | 同名 CLI 正在运行，或桌面进程名称不同 | 按目标安装路径检查进程。检查商店目标相关进程，不强制结束归属不明的进程 |
| P1-07 | 有多个便携副本或目标版本较旧 | 使用活动安装目录，比较同类版本，发布前再检查，拒绝降级 |
| P1-08 | 商店同步换代后中断 | 恢复逻辑可读取本机写入的商店克隆日志，继续按目录指纹和安装身份核验 |
| P1-09 | 更新后还原 Codex 插件汉化 | 按原始构建分开备份，核实快照与当前文件，保护新版插件版本及其他字段 |
| P2-01 | 安装器返回成功但版本未变 | 记录安装意图，回读版本后确认。异步启动只报告已打开，版本不符时允许复核或重试 |
| P2-02 | MSIX 包版本与客户端显示版本不同 | 分开探测和比较，保留未知状态，避免误报已更新 |
| P2-03 | 商店同步成功后遗留旧目录 | 按发布记录保留额外文件并回收已核验的旧目录 |
| P2-04 | 商店回退至便携安装 | 传递自动汉化选项并分别报告安装、同步和重新汉化结果 |
| P2-05 | macOS 原生 ZIP 或异架构条目 | 按平台、架构和安装方式派发，不进入 Windows 便携导入器 |
| P2-06 | 会话名称与按钮同名 | 保护用户内容、自动化名称和实际输入值，节点移入受保护区域时恢复原文 |
| P2-07 | 归档中包含未使用的 preload 路径 | 核对主窗口实际使用的预加载配置，无法唯一确认时停止 |
| P2-08 | Claude 按 ID 替换造成参数丢失 | 对照英文资源检查变量、类型、分支和标签。异常时保留原文并报告消息 ID |
| P2-09 | 多词库发布中断或缓存损坏 | 文件按内容摘要保存，最后切换清单。损坏或旧于内置版本的托管包回退到内置版，同版本修订和显式指定目录仍然有效 |
| P2-10 | 在已汉化文件上更新词库或切换语言 | 从同一构建的已核验原始备份重新规划，写前核对现有文件，保留 AGY 入口补丁 |

## 验证范围

- 前端类型检查、58 项 Node 测试和 165 项前端用例通过。新增[安装与更新用例](../../tests/frontend/lifecycle-safety.test.jsx)，覆盖取消、切源、平台、活动目录和安装后回读。
- [17 项生命周期与汉化回归](../../crates/workbench/tests/client_lifecycle_safety.rs)和 2 项热更新集成测试通过。Rust 回归覆盖安装器、Electron 状态、归档、三个适配器、词库、工作台及 Tauri IPC 合约。首次全量运行发现一处 Claude 文件权限提示译文冲突，统一两种映射后，受影响的用例和 Claude 适配器整套单测复跑通过。
- [9 组真实浏览器回归](../../scripts/test-antigravity-dom-edge.mjs)通过，覆盖 Shadow DOM、动态节点、弹窗、特殊字符、用户内容保护及账号面板。
- [4 项原始资源测试](../../crates/workbench/tests/release_localization.rs)在 Release 配置下通过。另使用三款 Windows 安装包核验实际签名及错误产品拒绝路径，未运行这些安装包。
- 构建 6 份热更新包并核对 SHA-256、单包 8 MiB 限额及内置译文优先级。未向外发布。旧版本的托管词库仍保存在本机，未替用户删除。
- Windows x64 本地测试版使用 `npm run tauri:build -- --no-bundle -- --locked` 构建，未进行数字签名。逐字节确认 6 份内置词库存在于可执行文件中，压缩包内 4 份文件的 SHA-256 与打包前一致。
- 本轮没有改写正在使用的客户端、部署 Microsoft Store 包或进行 macOS / Linux 真机安装。实包测试生成并核对替换计划，浏览器使用模拟界面，不能替代三端首次启动与登录后的人工验收。

### 复测入口

```powershell
npm run check
npm run test:privacy
npm run test:dom-edge
cargo test --locked -p cca-app-manager --test ipc_contract
cargo test --locked -p installer -p electron-state -p adapter-codex -p adapter-claude -p adapter-antigravity -p i18n-pack -p asar-core -p workbench --no-fail-fast
```

实包用例默认跳过。使用未修改的原始归档，将 `CCA_AG_ASAR` 和 `CCA_CODEX_ASAR` 分别指向上表版本的 `app.asar`，将 `CCA_CLAUDE_DIR` 指向含两个原包的 `resources` 目录。签名用例使用 `CCA_SIGNED_FIXTURES` 指向包含安装包的目录，文件名见[测试定义](../../crates/workbench/src/installer_trust.rs)。

```powershell
cargo test --release --locked -p workbench --test release_localization -- --ignored --test-threads=1 --nocapture
cargo test --locked -p workbench --lib signed_desktop_installers -- --ignored --nocapture
```
