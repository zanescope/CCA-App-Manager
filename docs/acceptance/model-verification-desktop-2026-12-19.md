# CCA-App-Manager 模型核验 · Windows 桌面回归

> 历史名称已脱敏。服务地址、应用标识、协议和文件名使用中立示例，复查时请使用原验收配置。原始日期、版本、摘要与测试结论保留。

2026-12-19，Windows WebView2。验收对象为 `d2d06fb` 上叠加本机未提交改动的工作区。使用本次构建的内嵌前端、临时用户数据目录、隔离审计和合成密钥。所有模型核验请求都由本机 `127.0.0.1` 服务处理，真实服务商调用 0 次，费用 ¥0。未修改生产环境。

## 结论

[上一轮的三项 P1](model-verification-manager-p1-2026-12-19.md)在桌面回归中通过。测试从实际渲染的控件发起，经过 Tauri 命令、Rust 核验引擎和 HTTP 传输，再检查页面及审计记录。没有向结果组件直接注入判定值。

| 重点项目 | 传入的模拟响应 | 桌面显示与判定 |
| --- | --- | --- |
| 思考块签名 | 被修改的思考块在位置 1，400 却指向位置 2 的工具块。另一组 400 指向 API 密钥，另带一句已启用思考 | 均显示“证据不足”和修改后 HTTP 400。准确指向位置 1 的拒绝显示“观察到预期证据”。改动后仍正确回答 398 显示“观察到差异” |
| 工具调用 | 工具名及随机参数正确，两个错误请求都被拒绝。正例分别为 OpenAI 外层或调用项未完成、Claude 达到输出上限、Gemini 截断 | 显示“证据不足”，解释无法确认调用完成，同时保留两个负例。完成且参数匹配时显示成功，参数错误时显示差异 |
| Token 计量 | 独立计数与生成总输入分别为 0/0、0/4、42/0 | 保留零值和 HTTP 记录，显示“证据不足”，不显示容差。Claude 全部命中缓存的 42/42 通过，42/60 显示差异，404/400 分开显示 |

## 桌面覆盖

- 顶栏浅色 1080 × 760 和侧栏深色 940 × 640。两种布局均验证三项 P1 的正反例、请求明细和隐私开关。检查实际渲染的徽标文本、样式类、可见尺寸、卡片与徽标横向溢出。检查范围不含逐像素截图比对。
- 每套配置的扩展测试包含 6 次 L0、20 轮深度核验和 39 张结果卡片。6 次 L0 包括 401 拒绝、三种协议的有效模型列表和侧栏两种协议的重复检查。20 轮共收到 132 次本机 HTTP 响应。另有原用例 2 次本机请求，以及单独挂起后取消的连接，不计入这 138 次响应。
- L1 检查缓存读取、签名、独立计数和工具调用。L2 在 32K 和 210K 字符档位分别命中 3/3/3，128K 字符档位刻意丢弃中部标记，显示 3/0/3 和差异。L3 使用独立本机端口和另一把合成密钥，目标与基线各 16 次，封闭题各答对 8/8，有效开放样本各 8 个。
- 预算预览、取消预算和修改模型后旧预算失效均无新增请求。另在首个计数连接建立后通过进度栏取消，页面恢复可编辑状态，未生成成功报告，未发生第二次连接。后续核验仍可执行。
- 切换地址清除旧源密钥和旧报告。核验后密码框清空。开启隐私遮罩后隐藏目标地址和模型，保留 HTTP 状态及判定。切换到操作日志再返回，结果仍可见。审计核对深度核验条数及合成密钥、签名和测试原文标记的脱敏。

## 验收边界

首轮脚本用“操作日志”全文匹配按钮，未兼容附带的数量徽标。改为按导航按钮标题定位后重新运行。WebView2 测试宿主提示未找到默认窗口图标资源，窗口、页面加载和交互均正常。本轮未验收安装包图标、其他操作系统或真实服务商行为。保留[真实接口验收](model-verification-custom-protocol-2026-12-19.md)中的独立结论。

## 默认窗口图标复验

2026-12-19，CCA-App-Manager 1.0.0，Windows x64 MSVC。原警告来自 WebView2 集成测试的可执行文件。Tauri 从当前进程读取默认图标，资源编号为 `32512`。修复前测试程序只有清单，Windows 返回错误 `1813`（`0x80070715`）。同机的调试版和发布版主程序均可加载该图标。

[构建脚本](../../src-tauri/build.rs)让 MSVC 集成测试复用 Tauri 为主程序生成的 `resource.lib`。主程序的图标、清单和加载逻辑保持原样。[永久回归用例](../../src-tauri/tests/deep_verification_webview.rs)检查四种尺寸下的图像宽高和可见像素，并在创建 WebView 窗口前确认 Tauri 已读到默认图标。

| 检查对象 | 结果 |
| --- | --- |
| 默认配置、限制自定义端点配置 | 每套图标测试和 WebView2 桌面流程均通过。每套完成 20 轮深度核验、39 张卡片，默认窗口图标警告消失 |
| 测试程序、调试版、发布版、两种安装包内的主程序 | 版本均为 `1.0.0`。Windows `LoadImageW` 和 `GetIconInfo` 在 16、32、48、64 像素下均成功。内嵌图标帧与仓库的 `icon.ico` 一致 |
| NSIS 与 MSI | 安装包版本均为 `1.0.0`。NSIS 安装向导使用独立的图标资源 `103`，四种尺寸均能加载。MSI 的 `ARPPRODUCTICON` 指向与 `icon.ico` 逐字节相同的 `ProductIcon` |

首次打包中断后，直接重试使 MSI 中的主程序保留了 NSIS 标记。已隔离这批产物，从原始编译结果重新打包。分别解包并逐字节比对，最终两个主程序与编译结果仅有 Tauri 包类型标记的三字节差异，NSIS 为 `NSS`，MSI 为 `MSI`。未执行安装、升级或发布。

结论是原警告只影响测试宿主的默认图标，两个安装包中的管理器均具备所需资源。本轮使用本机回环服务，真实服务商请求 0 次，新增费用 ¥0。版本统一后另复跑分析缓存回归 4 项，包含重复文件句柄下的锁释放，全部通过。

## 分项复验

| 层次 | 覆盖范围 | 通过 |
|---|---|---:|
| WebView2 | 默认配置和限制自定义端点配置的桌面流程 | 2/2 |
| Tauri IPC | 两套配置的本地核验与进行中取消 | 6/6 |
| Tauri IPC | 默认配置的命令与类型契约 | 3/3 |
| 已保存配置 | 客户端绑定、同地址选取、旧版本凭据失效 | 2/2 |
| 工作台 | 核验鉴权、错误与审计脱敏 | 5/5 |
| 原生引擎与基础库 | 核验引擎 51、地址策略 2、传输 3、脱敏 4 | 60/60 |
| 前端 | 深度核验、工作台、审计日志 | 67/67 |
| 隐私 | 屏幕与导出遮罩 | 10/10 |
| **合计** | **按配置统计** | **155/155** |

按配置分别计入 WebView2 和 IPC，用例内的场景、卡片和重跑不重复计数。前端构建、语言包检查、TypeScript、桌面测试 Rust 格式及脚本语法均通过。已保存配置的测试使用隔离的模拟凭据，桌面场景使用手动填写的合成凭据。

## 桌面复跑

[桌面入口](../../src-tauri/tests/deep_verification_webview.rs) · [界面场景](../../src-tauri/tests/support/verification_desktop.js) · [本机模拟响应](../../src-tauri/tests/support/verification_desktop.rs) · [HTTP 回环](../../src-tauri/tests/support/deep_verify_loopback.rs)

在已安装依赖、具备 WebView2 的 Windows 会话中，从仓库根目录运行。用例加载本机构建的前端。测试采用临时窗口和用户数据目录，关闭后清理。

```powershell
npm run build
if ($LASTEXITCODE -ne 0) { throw '前端构建失败' }
$previous = $env:CCA_FLAVOR_CONFIG
try {
    $env:CCA_FLAVOR_CONFIG = (Resolve-Path 'src-tauri/tests/fixtures/portal-locked.json').Path
    cargo test -j 2 -p cca-app-manager --locked --offline --test deep_verification_webview --test m24_verify_network --test operation_cancel --features tauri/custom-protocol --no-fail-fast -- --include-ignored --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw '受限配置测试失败' }
    $env:CCA_FLAVOR_CONFIG = $null
    cargo test -j 2 -p cca-app-manager --locked --offline --test deep_verification_webview --test m24_verify_network --test operation_cancel --test ipc_contract --features tauri/custom-protocol --no-fail-fast -- --include-ignored --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw '默认配置测试失败' }
} finally {
    $env:CCA_FLAVOR_CONFIG = $previous
}
```
