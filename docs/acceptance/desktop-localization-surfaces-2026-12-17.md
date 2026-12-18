# 用量菜单、推理强度和旧入口复核 · 2026-12-17

本轮词库为 `0.4.3-builtin`。承接 [517 个 ID 的复核](desktop-localization-audit-2026-12-17.md)。客户端界面、归档调用点和离线测试分开记录。检查未覆盖升级后的其他客户端版本。

## 推理强度

实际打开 Claude 的 Opus 5.5 → 思考深度菜单，旧界面依次显示「低、中、高、额外、最高」。当前选中「中」，检查后收起菜单，未切换档位。Codex 截图的模型名旁显示「极高」。三地词库的共同档位改为下表所示。配置值保持原样，模型提供哪些选项仍由客户端决定。

| 配置值 | 简中 | 台繁及港繁 | Claude 动态 ID | Claude 常规 ID |
| --- | --- | --- | --- | --- |
| none | 无 | 無 | — | — |
| minimal | 极低 | 極低 | — | — |
| low | 低 | 低 | Xft0R8xbIB | 477I0ggSYe |
| medium | 中 | 中 | U0mtsR78v2 | ovJ26CKo4Q |
| high | 高 | 高 | vv9L/MN3/H | AxMhQrcUDC |
| xhigh | 超高 | 超高 | HoZQmASaw3 | kDEj60CmLq |
| max | 极致 | 極致 | Zk4EtKw26K | vWw9vwL+Z/ |

[OpenAI 推理指南](https://developers.openai.com/api/docs/guides/reasoning) 分别列出 `xhigh` 和 `max`。中文档名按本次项目约定，最高档使用「极致／極致」。

Antigravity 的 `ui.ag239_effort.max` 同样使用「极致／極致」。Minimal 对齐为「极低／極低」，Extra、Extra High、Extra high 和 XHigh 均为「超高」。模型选项中带括号的档位也使用同一词库。涉及请求速率上限的「最高」保持原意。

- Claude 的动态 `Extra` 和普通 `Extra high` 原先有两种译法。常规档位映射见 `c41507aab-D8S2v19U.js`。同步修改切换确认和额度提醒，管理权限中的上限仍表述为「思考深度上限」。套餐 `kkjl2vQekD`、`0vF6sQB+X/`、`f/P3Iud8AH` 保留 Max、Max 5x、Max 20x。
- Codex 26.1212.32238 的 `133259.5ca23a3685.js` 把 `low` 显示为 Light，并区分 Extra High 和 Max。通过 22 个消息键统一选择器、设置、子智能体、安全扫描、用量图表与无障碍文本。保留 Pro、Ultra、Persistent 和工作模式单独的 Standard、Extended。只处理本地化表，不改模型、快捷键和请求。
- [前端适配](../../crates/adapters/codex/src/renderer_locale.js) 仅在已核对版本的主框架中预加载所选地区的语言模块，按键更新它导出的对象。保留原有压缩文件、网络接口和全局文本。若模块发生变化或不可用，保留客户端默认显示。

## Codex 用量菜单与旧命令

26.1212.32238 的原版 app.asar 摘要为 `7d3be15d2ce776023127a77c5856c26540151557aba7dee9ee805e17251725e1`。26.1209.22210 的原版摘要见上一轮报告。两版均按版本和整包摘要识别，未知版本沿用通用分析。

用户截图中，左下角浮层只翻译了「管理用量」。前端 `279892.9253929215.js` 使用 `source.heading`、`rows[].label`、`rows[].value.text`，最后一项才使用 `codex.ambientUsage.usageMenu.manageUsage`。匹配限于含管理用量操作与数字列的菜单，跳过用户输入、正文和代码。以相同的数字复现如下。

| 原显示 | 简中 | 台繁 | 港繁 |
| --- | --- | --- | --- |
| Usage source: Your Pro plan | 用量来源：你的 Pro 套餐 | 用量來源：你的 Pro 訂閱方案 | 用量來源：你的 Pro 訂閱計劃 |
| Weekly limit | 每周用量上限 | 每週用量上限 | 每週用量限額 |
| 47% left | 剩余 47% | 剩餘 47% | 剩餘 47% |
| Credits | 可用额度 | 點數餘額 | 積分餘額 |
| 0 credits | 0 点额度 | 0 點 | 0 點 |

旧菜单 `codex.commandMenuTitle.quickChat` 在两版原生包均无注册和直接引用，标为**本版已退役的菜单 ID**。两版 `early-bootstrap-868` 把 `focusQuickChat` 迁至 `openAvatarOverlay`，前端可将其显示为 `codex.command.showMiniOverlay`。它负责打开或聚焦迷你窗口，不能用于新建聊天。26.1212 的 43 个 `quickChat.*` 前端消息仍有三地中文，`quickChat.newChat`、`newChatTitle` 和 `newPageTask` 均有译文。聊天功能仍在。没有找到旧命令的等价新建操作。

## Claude 19.9903.1 的 12 个目录 ID

复查 app.asar 和 ion-dist.asar 中语言目录以外的 1,501 和 6,425 个脚本、页面、映射及 JSON 文件，以下旧 ID 均无直接引用。保留三地译文，未认定永久废弃。下表区分同文案的实际调用及仍无法定位的情况。没有把相近模板互相替换。

| 目录 ID | 原文 | 核对结果 |
| --- | --- | --- |
| 6EdxEG0tzI | `{name} ({id})` | 默认执行环境提示使用 gP3cCy28nB，见 c9fc7989c-Du4Jx7xf.js |
| 8Z5Kge95xg | `{status}, {duration}, {retryAfter}` | 未定位到三参数组合，保留重试时间 |
| E/KD3+FGCG | `{status}, {duration}` | 未定位到双参数组合 |
| LBE/W6OxOW | Design | 文档类型使用 1x3dHqTRHu，附件筛选用 17tpzcf、db5xff，已补「设计」 |
| SACMjw+UYS | `“{name}”` | 应用清单与技能提示分别使用 Na8j798ER2、mSObLBu7qU |
| VTg+qYan+F | `“{title}”` | 标题与类型摘要使用 KvUgAu+GGB，见 ce7768a40-DwwDtEJi.js |
| Y6VCqhATaw | `{call} ({language})` | 未找到相同参数的调用，不改调用内容 |
| cnepiIXCF5 | Code | 附件类型和筛选使用 1prgxi6、68176v，已补「代码」。设置页签 BPoWPAUC+Q 和会话分类 9SUDUxrxDf 保留 Code |
| gwOvH57M47 | 逗号加空格 | 未定位。保留目录中的中文标点，跳过代码及全局分隔符 |
| lelEUn+dXw | `{width} × {height} px` | 可见尺寸模板 riz284 不含 px，无法证明单位相同，保留各自格式 |
| u5uiOxT/g9 | `PR #{number}` | 运行记录使用 56hPEQgkbm，见 cd3378dac-C8LaiMrx.js |
| wbd7PtnBAu | `“{words}”` | 未定位。新对话和分支提示中的 words 含额外指令，未替换 |

实际打开 Claude 任务页，看到 Add instructions 和 Creates a CLAUDE.md，调用位于 `c87a1fcb3-BbAT85l3.js`。设置 → Code 页的 Personal instructions、Applies to all your projects、Auto memory 及其说明来自 `c71860c77-Cs-e5A3i.js`。附件类型映射见 `c3a79b8bc-Cg3OOkiK.js`。这些文案走 `gatedMessagesFor`，另行收录 [127 条界面消息](../../crates/adapters/claude/src/reviewed/gated.json)，由原包摘要、键、字节位置和原始字面量共同校验。保留模型提示、功能开关及非中文独立语言模块。

## 复核方法与边界

- [原版归档测试](../../crates/workbench/tests/release_localization.rs) 检查补丁输出，涵盖两版 Codex 原生资源、Claude 主包和前端、Antigravity。其环境变量见[上轮报告](desktop-localization-audit-2026-12-17.md)。每次选一个 Codex 版本执行。
- [菜单回归](../../scripts/test-codex-usage.mjs) 复现浮层节点、重新打开、数字刷新和输入保护。[地区回归](../../scripts/test-regional-packs.mjs) 同时核对两端的档名、ICU 分支及三地词库。
- 令 `CCA_CODEX_WEBVIEW_ASAR` 指向 26.1212 的 webview.asar，`CCA_PACK_DIR` 指向导出的九份词库所在目录。运行 `node --test scripts/test-codex-renderer.mjs` 以摘要锁定三份官方加载模块，离线读取真实压缩资源，在模拟的 Electron 桥接环境下验证。
- 本轮 37 项词库测试、10 项 Node 测试、两次归档复核（4 项及 1 项）通过。另在无头 Edge 中运行三份客户端语言模块，用本地压缩资源和浮层样例验证三地输出，均显示「超高」和「极致／極致」，原有百分比与套餐名均保留。
- Antigravity 的 `node scripts/test-antigravity-dom-edge.mjs` 通过 12 组浏览器回归，简中、台繁、港繁各 66 个界面样本。增加带模型名的 Max、Extra high、Extra High、Extra 及 Minimal 五种样本。
- 未覆盖运行中 Codex 自身窗口的自动化实测。Claude 核对的是本机修复前界面。上述结果不能代替重新汉化、重启客户端后的现场验收。旧管理器仅更新词库无法获得新增匹配逻辑。
