# 模型与接口核验设计

[架构设计](../ARCHITECTURE.md) · [路线图与验收标准](../roadmap.md)

本文档定义模型与接口核验引擎（[crates/engines/verifier](../../crates/engines/verifier)）的安全边界与四层检测方案。L0 阶段的传输安全（默认禁止重定向）与分协议响应结构校验已作为桌面端可用前置条件落地；L1–L3 的深度协议体检与统计对照将在 M3B 交付并通过套件 D 完整验收。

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
| **Anthropic 兼容** | `GET <base>/v1/models` | `x-api-key: <key>` + `anthropic-version: 2023-06-01` | 合法 JSON 对象，无顶层 `error` 或 `type: "error"`，`data` 为数组且所有模型项均含非空字符串 `id` | 同上 |
| **Gemini 原生** | `GET <base>/v1beta/models` | `x-goog-api-key: <key>`（不拼入 URL） | 合法 JSON 对象，无顶层 `error`，`models` 为数组且所有模型项均含非空字符串 `name` | 同上 |

## 四层检测漏斗与结论边界

| 层级 | 名称与费用透明提示 | 适用协议 | 检测内容与结论边界 |
|---|---|---|---|
| **Layer 0** | **零费用连通性与响应结构检查**（0 Token · 1 次模型列表请求） | OpenAI / Anthropic / Gemini | 按上述分协议适配器输出三维证据；明确告知用户：模型列表和返回的 `model` 字段可被中转网关改写，不能用来证明底层模型真伪。 |
| **Layer 1** | **协议特征与状态一致性检查**（运行前按勾选子项展示请求次数与预估 Token 成本） | Claude / OpenAI Responses / Gemini | 各子项支持独立开关：<br>① **L1-A 思考块签名回传一致性**（首轮捕获、原样回传、篡改 1 字节回传共 3 次短请求）：检查是否正确保留思考块并校验篡改。**结论边界**：同一网关自产自验仅说明回传逻辑一致，不能证明上游模型真实来源。<br>② **L1-B 提示词缓存实测**（2 次请求，前缀满足目标模型最低缓存门槛，运行前提示缓存写入成本）：核验 `cache_creation_input_tokens`、`cache_read_input_tokens` 与相关请求头透传。<br>③ **L1-C Token 计量一致性核验**（1 次免费 `count_tokens` + 复用同条件对话请求）：Claude 总输入必须按 `input_tokens + cache_creation_input_tokens + cache_read_input_tokens` 合计，固定一致的请求参数并设合理容差，避免正常命中缓存时误报。<br>④ **L1-D 原生协议与工具调用检查**（2 次短请求）：核对 `system_fingerprint`、`service_tier`、错误返回格式及严格 JSON Schema 工具调用支持。 |
| **Layer 2** | **三层长上下文海捞针测试**（2–3 次长请求 · 运行前须二次确认） | 全协议 | 支持自选 **32K / 128K / 200K+ 字符**档位，在开头、中部、尾部动态埋入随机暗号，同时交叉核对返回的总输入 Token（含缓存计入）与估算值是否匹配。 |
| **Layer 3** | **独立基线行为与统计对照**（运行前按题量与重复次数展示总成本并二次确认） | 全协议 | 以用户自持的官方 API 或可信接口作为对照基线，结合动态参数化题库（单侧双比例检验）与多轮开放采样（MMD 置换检验，参考 *Model Equality Testing*, ICLR 2025）：<br>**仅输出三种客观统计结论**：**`检测到显著差异（DivergenceDetected）`**、**`未检出显著差异（NoSignificantDivergence）`** 或 **`证据不足（InsufficientEvidence）`**，并附带样本量、显著性水平 $\alpha$、请求参数与基线来源说明，**绝不把“未检出显著差异”说成“证明型号或全量流量一致”**。 |

## 客观报告与黑盒能力边界

- **只呈现可复现的客观证据**：逐项列出状态码、请求地址、延迟、协议字段与统计指标，不给合规兼容通道贴简单粗暴的“真/假”二元标签。
- **固定展示黑盒测试边界**：界面明确提醒用户——① 单一端点的签名回传一致无法证明上游来源；② 独立基线对照“未检出显著差异”不等于证明模型身份或全量请求无混用；③ 任何客户端黑盒检测都无法可靠识别低比例（如 ≤20%）混用或轻微量化。
