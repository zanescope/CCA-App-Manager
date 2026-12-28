# 模型与接口核验设计

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md)

本文档定义[模型与接口核验引擎](../../crates/engines/verifier)的安全边界与四层检测方案。L0 负责零 Token 的连通性和清单结构核验。M3B 扩展 L1–L3。默认布局从「高级工具 → 模型核验」发起，侧栏布局可直接选择「模型核验」。

## 密钥、配置与结果归属

更改目标或基线的协议、主机或有效端口导致地址换源时，界面清空对应的手填密钥。编辑途中如果无法确认地址仍然同源，也会清空。仅更改同源路径时可保留密钥。改变目标地址或核验协议后，旧预算与旧报告失效，迟到的结果不能重新显示。隐私模式下执行相同检查。

「快捷填入」支持 Claude Desktop、Claude Code、Codex 和 Antigravity。列表携带只在当前进程有效的配置版本标记。原生端持有签名密钥，在读取凭据的同一把配置锁内核对客户端、配置 ID、地址和版本标记。即使新旧密钥显示相同提示，凭据变更后也需要重新选择并预览预算。手填目标和基线与保存配置分开处理。

Claude Code 和 Claude Desktop 的配置预检、已保存目标均按客户端设置使用 `Authorization: Bearer` 和 `anthropic-version`，保留 Anthropic 消息格式。手填 Anthropic 目标和手填基线使用 `x-api-key`。不在鉴权失败时自动换头重试。只支持 `x-api-key` 的接口可在核验页手填。

L0 在联网前拒绝含本次密钥的地址，并在跟随同源重定向前检查跳转目标。L1–L3 还核对两侧模型标识，避免误发另一条线路的密钥。短密钥按完整字段或路径段匹配。

## M3B 请求预算与验收

用户选择协议、模型和子项后，先查看请求预算。预览在本地生成，显示各项最多请求数、预估输入和最大输出 Token。用户确认后才发送请求。原生端按提交的选项重新计算计划标识，同时限制每项请求数。请求体、响应体和单次等待设有上限。L1–L3 共用 L0 的地址校验与解析固定策略，生成请求禁止重定向和自动重试。目标与基线分别使用各自的请求头。若把任一密钥误填进地址或模型标识，原生端在联网前拒绝执行。报告记录脱敏后的请求目标及结构化证据，开启隐私模式时隐藏地址和模型。

Gemini 的目标和基线均在预览阶段校验，接受单个模型名或 `models/模型名`。预算按尝试次数扣减。结果和审计分别列出请求上限、尝试次数与收到 HTTP 响应的次数。HTTP 错误响应计入响应次数，连接失败不计入。响应次数不能用于推断计费或有效样本数。

Anthropic 返回 `stop_reason` 时，仅采用 `end_turn` 和 `stop_sequence` 的文本。截断、工具请求、拒答等未完成的文本不进入基线统计。未返回此字段的兼容网关仍按文本内容判断。

- **L1 计量** 独立计数与短生成使用相同的非空提示。两边的输入总数都大于 0 时才比较。任一方缺失或为 0 时，报告保留已有读数，标为证据不足，不显示允许差值。独立计数失败时区分权限不足、模型不可用、接口不可用和原因不明的 404。Claude 先合计未缓存、写缓存和读缓存三部分，全部命中缓存时仍可比较。OpenAI Responses 使用明确的用户消息和 `input_text`，只有生成请求设置输出上限。OpenAI 的缓存读数取自输入明细，Gemini 使用原生用量字段。[OpenAI 计数接口](https://developers.openai.com/api/reference/resources/responses/subresources/input_tokens/methods/count) · [Claude 提示词缓存](https://platform.claude.com/docs/en/build-with-claude/prompt-caching) · [Gemini 计数接口](https://aistudio.google.com/api-reference/tokens)
- **L1 工具调用与错误格式** 正常请求验证工具名、参数和随机标记。OpenAI 只声明一个严格工具并使用 `required`。响应提供完成状态时，OpenAI 响应及函数调用均须为 `completed`，Claude 的 `stop_reason` 须为 `tool_use`，Gemini 的 `finishReason` 须为 `STOP`。明确未完成的请求即使返回正确参数也标为证据不足。兼容接口省略状态时仍检查调用内容。每次工具核验共三次请求。正例之后仅将工具名改为数字，再用独立的错误输入类型检查通用错误。两个负例分别报告原生错误、网关错误、其他结构化错误、成功响应或证据不足。
- **L1 Claude 思考块签名** 在同一工具轮次内发送固定的合成结果，不执行模型请求的任何操作。仅在捕获有效工具调用与签名、且原样回传取得完整助手回复和预期结果 398 后，才发出修改签名的对照请求。修改后回复正确结果才记为签名未被拒绝。只有明确拒绝该思考块签名或禁止修改思考块的 400 才作为拒绝证据。若错误给出消息和内容块位置，须与实际修改位置相符。鉴权错误和位置冲突均标为证据不足。最多三次，每次最多输出 1,280 Token。参考 [Claude 思考块保留规则](https://platform.claude.com/docs/en/build-with-claude/thinking)。
- **L2** 待核验的三处标记每轮重新生成，报告仅记录各位置的命中次数和用量可比次数。支持 32K、128K 和 210K 字符档位。每档最多三次长请求。用量合理性仍按字符数除以四的二分之一到两倍判断。预算预留不参与此判定。
- **预算与超时** [预算算法](../../crates/engines/verifier/src/evidence/plan.rs)按缓存和长文本的实际填充格式估算。OpenAI 每 62 字符预留 16 Token，每次请求另预留 4,096 Token。Claude 每 62 字符预留 26 Token，每个长文本或缓存请求另预留 512 Token。Gemini 暂沿用字符估算。系数根据本次线路样本校准，不能作为服务商费用上限。序列化请求体达到 32,000 字节时单次等待上限为 60 秒，其余为 25 秒。超时或取消后服务商仍可能扣费。
- **L3** 对照线路使用用户指定的不同源接口。封闭题使用随机参数和单侧精确比例比较，方向为目标线路低于基线。开放文本使用同一提示词，经字符二元组表示后做 MMD 置换检验。每组至少八个有效样本，显著性水平为 0.05，两个检验使用 Bonferroni 校正。报告展示计划与有效样本数、使用的协议、配置的对照来源和统计量。结论只覆盖本次样本。
- **套件 D** 同时验证 L0 既有行为、三协议请求结构、缓存总输入、长上下文三个位置、三态统计、预算失效、取消、重定向拦截，以及真实 Tauri 命令参数和审计记录。测试使用本机模拟服务和虚构凭据。

### Windows 复验

最近一次[模型核验修复与复验](../acceptance/model-verification-retest-2026-12-18.md)单独记录了密钥跨源、配置轮换、截断样本和请求计数等边界用例。

Windows 本机套件 D 已签收。默认配置与锁定配置均通过 WebView2 整链和严格 Clippy。[Windows 套件 D 验收记录](../acceptance/m3b-windows-suite-d.json)与[LampAPI 常规线路实测](../acceptance/model-verification-lampapi-retest-2026-12-18.md)分别记录本地及真实接口证据。Claude 长文本输出调整后，[32K 字符三轮真实复验](../acceptance/model-verification-claude-32k-2026-12-19.md)共命中 9/9，用量可比 3/3。后续[协议差异排查](../acceptance/model-verification-lampapi-protocol-2026-12-19.md)使用 ChatGPT 常规和 Claude 企业。其他平台待实测。

工作区回归覆盖 L0、L1–L3 和 Tauri 命令契约。Windows 桌面用例另用 WebView2 运行内嵌的生产前端，走预算、确认、切页回看、密钥清空及脱敏审计。

```powershell
npm run build
npm run test:privacy
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test -p cca-app-manager --locked --test deep_verification_webview --features tauri/custom-protocol -- --ignored --test-threads=1

$env:CCA_FLAVOR_CONFIG = (Resolve-Path 'src-tauri/tests/fixtures/portal-locked.json').Path
cargo test -p cca-app-manager --lib --tests --locked --no-fail-fast
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test -p cca-app-manager --locked --test deep_verification_webview --features tauri/custom-protocol -- --ignored --test-threads=1
Remove-Item Env:CCA_FLAVOR_CONFIG
```

## 传输安全约束（防止 API 密钥泄露）

桌面核验由操作 ID 标识。等待解析、响应头或响应正文时都可取消。核验结果进入审计收尾后，后端拒绝取消并完成写入。普通远端主机的所有解析结果均须为公网地址，连接只使用本次检查过的地址。本机服务使用显式环回地址或只解析到环回的 `localhost`。

- **远程接口强制使用 HTTPS**：`validate_base_url` 默认只允许 `https://`；明文 `http://` 仅放行本机回环地址（`127.0.0.1`、`localhost`、`[::1]`），避免 API Key 通过明文网络发往远程服务器。
- **默认严格禁止 HTTP 重定向**：构建 `reqwest::Client` 时必须显式设置 `redirect::Policy::none()`，防止 Anthropic `x-api-key`、Gemini `x-goog-api-key` 或 `Authorization` 等鉴权头在 3xx 跨源跳转时随请求泄露给第三方服务器。收到 3xx 状态码时，仅向用户返回已去敏感参数和凭据的跳转目标（`redirectLocation`）供核查。
- **可选的受限同源重定向**：仅在本次核验显式开启时，由 `VerifyPolicy` 逐跳检查 `Location`，最多跟随三次，目标必须与初始地址为**完全相同的 HTTPS 源**（协议、主机、有效端口相同），并在报告与审计日志中同时记录原始请求地址（`requestedUrl`）与最终到达地址（`finalUrl`）。
- **禁止在 URL 查询参数中传递密钥，且对返回消息做脱敏**：Gemini 原生接口统一通过 `x-goog-api-key` 请求头传递 API Key，绝不拼入 `?key=` 查询参数；后端对重定向地址和上游错误正文自动去除查询参数并擦除回显密钥，前端隐私模式对完整 URL、敏感参数与当前密钥做二次遮罩。

## 开源方案调研与借鉴边界（2026-11-24 核对）

| 参考项目或资料 | 许可证 | 适用协议 | 借鉴重点与合规边界 |
|---|---|---|---|
| `wxmb01/Claude-Detection` | **MIT** | Claude | Thinking 签名字段回传一致性测试、缓存阈值与参数错误结构特征、分项证据展示 |
| `7836246/claude-detector` | **MIT** | Claude | 利用 `/v1/messages/count_tokens` 做 Token 计量核验（须结合提示词缓存总输入口径并设置合理容差）、工具调用协议检查 |
| `canarybyte/veridrop` | **AGPL-3.0** | Claude / OpenAI / Gemini | 跨协议基线字段对比、流式响应（SSE）漂移检测、三层长上下文海捞针测试 |
| `Tairitsua/claude-verify` | **MIT** | Claude Code | 简洁清晰的分项证据卡片展示方式 |
| `dufeisolo/model-check-core` | 开源（引用前须核对根目录 `LICENSE`） | Claude / OpenAI | 仅借鉴分层检测的交互思路，不复制代码 |
| `AetherCore-Dev/relay-radar` / `feuvan/claudeverifier` | 无标准 OSI 协议 | Claude | **绝不复制代码**；避免把容易被网关针对性作弊的固定趣味题当作主要判断依据 |
| 官方文档与学术研究 | 官方规范 / ICLR 2025 | Anthropic / OpenAI / Gemini | [Anthropic Thinking](https://platform.claude.com/docs/en/build-with-claude/thinking)、[Token Counting](https://platform.claude.com/docs/en/build-with-claude/token-counting)、[Prompt Caching](https://platform.claude.com/docs/en/build-with-claude/prompt-caching)、[Gemini List Models](https://aistudio.google.com/api-reference/models/list-models)、*Model Equality Testing*（ICLR 2025） |

## Layer 0 分协议适配器规范

Layer 0 按协议分别构造请求、设置鉴权头、解析模型清单并校验响应结构，再统一映射为 `ModelsCheckReport`。**严禁吞掉响应体读取错误，也严禁仅凭 HTTP 2xx 就笼统宣称“验 Key 通过”**：

| 协议适配器 | 请求路径 | 鉴权请求头 | 合法响应结构要求 | 统一输出三维证据 |
|---|---|---|---|---|
| **OpenAI 兼容** | `GET <base>/v1/models` | `Authorization: Bearer <key>` | 合法 JSON 对象，无顶层 `error`，`data` 为数组且所有模型项均含非空字符串 `id` | ① `networkReachable`（HTTP 状态、`requestedUrl`、`finalUrl`、`redirectLocation`、`contentType`、响应体完整读取）<br>② `responseSchemaValid`（HTML 登录页、错误 JSON、格式错误或截断体一律判为无效）<br>③ `authEvidence`（`valid-model-list` / `empty-model-list` / `auth-rejected` / `redirect-blocked` / `invalid-payload` / `http-error`；同时明确提示：部分网关对公开模型列表不校检密钥，列表成功不必然证明对话鉴权有效） |
| **Anthropic 兼容** | `GET <base>/v1/models` | 手填使用 `x-api-key`，已保存的 Claude 线路及配置预检使用 Bearer，均携带 `anthropic-version: 2023-06-01` | 合法 JSON 对象，无顶层 `error` 或 `type: "error"`，`data` 为数组且所有模型项均含非空字符串 `id` | 同上 |
| **Gemini 原生** | `GET <base>/v1beta/models` | `x-goog-api-key: <key>`（不拼入 URL） | 合法 JSON 对象，无顶层 `error`，`models` 为数组且所有模型项均含非空字符串 `name` | 同上 |

## 四层检测漏斗与结论边界

| 层级 | 名称与费用透明提示 | 适用协议 | 检测内容与结论边界 |
|---|---|---|---|
| **Layer 0** | **零费用连通性与响应结构检查**（0 Token · 1 次模型列表请求） | OpenAI / Anthropic / Gemini | 按上述分协议适配器输出三维证据；明确告知用户：模型列表和返回的 `model` 字段可被中转网关改写，不能用来证明底层模型真伪。 |
| **Layer 1** | **协议特征与状态一致性检查**（运行前按勾选子项展示请求次数与预估 Token 成本） | Claude / OpenAI Responses / Gemini | 各子项支持独立开关：<br>① **L1-A 思考块签名回传一致性**（首轮捕获、原样回传、篡改 1 字节回传共 3 次短请求）：检查是否正确保留思考块并校验篡改。**结论边界**：同一网关自产自验仅说明回传逻辑一致，不能证明上游模型真实来源。<br>② **L1-B 提示词缓存实测**（2 次请求，前缀满足目标模型最低缓存门槛，运行前提示缓存写入成本）：核验 `cache_creation_input_tokens`、`cache_read_input_tokens` 与相关请求头透传。<br>③ **L1-C Token 计量一致性核验**（1 次独立计数和 1 次同条件短生成）：Claude 总输入必须按 `input_tokens + cache_creation_input_tokens + cache_read_input_tokens` 合计，固定一致的请求参数并设合理容差，避免正常命中缓存时误报。<br>④ **L1-D 原生协议与工具调用检查**（3 次短请求）：核对 `system_fingerprint`、`service_tier`、工具调用结果、工具定义错误及通用输入错误的返回格式。 |
| **Layer 2** | **三层长上下文海捞针测试**（2–3 次长请求 · 运行前须二次确认） | 全协议 | 支持自选 **32K / 128K / 200K+ 字符**档位，在开头、中部、尾部动态埋入随机暗号，同时交叉核对返回的总输入 Token（含缓存计入）与估算值是否匹配。 |
| **Layer 3** | **独立基线行为与统计对照**（运行前按题量与重复次数展示总成本并二次确认） | 全协议 | 以用户自持的官方 API 或可信接口作为对照基线，结合动态参数化题库（单侧双比例检验）与多轮开放采样（MMD 置换检验，参考 *Model Equality Testing*, ICLR 2025）：<br>**仅输出三种客观统计结论**：**`检测到显著差异（DivergenceDetected）`**、**`未检出显著差异（NoSignificantDivergence）`** 或 **`证据不足（InsufficientEvidence）`**，并附带样本量、显著性水平 $\alpha$、请求参数与基线来源说明，**绝不把“未检出显著差异”说成“证明型号或全量流量一致”**。 |

## 客观报告与黑盒能力边界

- **只呈现可复现的客观证据**：逐项列出状态码、请求地址、延迟、协议字段与统计指标，不给合规兼容通道贴简单粗暴的“真/假”二元标签。
- **固定展示黑盒测试边界**：界面明确提醒用户——① 单一端点的签名回传一致无法证明上游来源；② 独立基线对照“未检出显著差异”不等于证明模型身份或全量请求无混用；③ 任何客户端黑盒检测都无法可靠识别低比例（如 ≤20%）混用或轻微量化。

## 回环和桌面验证

Windows WebView2 和 macOS WKWebView 的回归程序支持同一合成服务的数字回环和 `localhost`。Windows 在独立测试进程设置 `CCA_TEST_WEBVIEW_LOCALHOST=1`，macOS 给 `--run-wkwebview` 追加 `--localhost`。两种输入都需用户确认预算，确认前不得请求，确认后复核路径、请求次数、报告和隐私遮罩。定制门户的窗口测试另用隔离凭据和受限夹具。复验结果见[联合验收](../acceptance/phase-4-joint-acceptance-2026-12-29.md)。
