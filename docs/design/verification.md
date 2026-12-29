# 模型与接口核验设计

[架构设计](../ARCHITECTURE.md) · [验证与交付标准](../TESTING.md) · [接口配置与发行版定制](connections.md)

本文档定义[模型与接口核验引擎](../../crates/engines/verifier)的安全边界与四层只读检测方案。该引擎在模块拓扑上与一切本地配置写入模块物理隔离，仅使用当次请求内存中的临时凭据执行探测。默认布局从「高级工具 → 模型核验」进入，侧栏布局可直接选择「模型核验」（Tab 4）。

## 密钥、配置与结果归属

- **跨源编辑自动清钥**：更改目标或对照基线的协议、主机名或有效端口导致地址换源时（包括编辑途中无法确认仍属同源的阶段），界面立即清空对应的手填密钥；仅在同源内修改路径段时允许保留密钥。变更目标地址或核验协议后，既有请求预算与历史报告同步失效，在途迟到响应一律丢弃（开启隐私模式时执行完全相同的同源校验）。
- **「快捷填入」版本绑定与锁内核对**：快捷填入支持 Claude Desktop、Claude Code、Codex 与 Antigravity，候选列表携带仅在当前进程有效的配置版本标记。后端持有进程内签名密钥，在读取系统凭据的同一把配置锁内核对客户端、配置 ID、接口地址与版本标记；凭据发生轮换后必须重新选择并重新预览预算。
- **鉴权头精确分流**：已保存的 Claude Code / Claude Desktop 线路及配置预检按客户端实际配置发送 `Authorization: Bearer` 与 `anthropic-version`；在核验页手动填写的 Anthropic 目标与对照基线固定发送 `x-api-key` 与 `anthropic-version`（鉴权失败时绝不自动换头重试）。
- **防密钥误填外泄**：L0 在联网前拦截任何将本次密钥拼入 URL 的请求，并在跟随可选同源重定向前再次核对跳转目标；L1–L3 额外核对目标与基线两侧的模型标识符（短密钥按完整字段或路径段匹配），一旦发现任一密钥混入地址或模型名，后端在建连前直接拒绝执行。

## 传输安全约束（防止 API 密钥泄露）

桌面核验任务由独立 `operation_id` 标识，在等待 DNS 解析、响应头或响应正文期间均可即时取消（一旦进入终态审计收尾阶段，后端拒绝取消以保证审计完整性）。普通远端主机的全部 DNS 解析结果均须为公网地址并执行连接 IP 固定（Pinning）；本机服务仅接受显式回环字面量或仅解析到回环地址的 `localhost`。

- **远程接口强制使用 HTTPS**：`validate_base_url` 默认仅允许 `https://`；明文 `http://` 严格限定为本机回环地址（`127.0.0.1`、`localhost`、`[::1]`），杜绝 API Key 经明文公网传输。
- **默认严格禁止 HTTP 重定向**：HTTP 客户端默认固定为 `redirect::Policy::none()`，防止 `Authorization`、`x-api-key` 或 `x-goog-api-key` 在 `3xx` 跨源跳转时随请求泄露给第三方服务器；收到 `3xx` 时仅返回已剥离敏感参数与凭据的跳转目标（`redirectLocation`）供用户排查。
- **受限同源 HTTPS 重定向（仅 L0 显式勾选）**：仅在单次 L0 核验显式开启时，由 `VerifyPolicy` 逐跳核查 `Location`（最多 3 跳，每一跳必须与初始地址同协议、同主机、同有效端口），并在报告与审计日志中同时记录 `requestedUrl` 与 `finalUrl`。L1–L3 生成类请求始终强制禁用一切重定向与自动重试。
- **零 URL 查询串传钥与全链路脱敏**：Gemini 原生接口统一通过 `x-goog-api-key` 请求头传递密钥，绝不拼入 `?key=` 查询串；后端对重定向地址与上游错误正文自动剥离查询参数并擦除回显密钥，前端在收到报告瞬间再次按当次请求密钥执行擦除，并在开启隐私模式时遮蔽所有主机名、本机路径与模型标识。

## Layer 0 分协议适配器规范

Layer 0 按协议分别构造零 Token 只读请求、校验响应结构并统一映射为 `ModelsCheckReport`。**严禁吞掉响应体读取错误，也严禁仅凭 HTTP `2xx` 状态码笼统判定密钥有效**：

| 协议适配器 | 请求路径 | 鉴权请求头 | 合法响应结构要求 | 统一输出三维证据 |
|---|---|---|---|---|
| **OpenAI 兼容** | `GET <base>/v1/models` | `Authorization: Bearer <key>` | 合法 JSON 对象，无顶层 `error`；`data` 为对象数组（自动跳过单条缺失、`null` 或空白 `id`，非空列表须至少含 1 个有效非空字符串 `id`） | ① `networkReachable`（HTTP 状态、`requestedUrl`、`finalUrl`、`redirectLocation`、`contentType`、响应体完整读取）<br>② `responseSchemaValid`（返回 HTTP 200 的 HTML 登录页、错误 JSON、畸形或截断响应体一律判为无效）<br>③ `authEvidence`（`valid-model-list` / `empty-model-list` / `auth-rejected` / `redirect-blocked` / `invalid-payload` / `http-error`；同时明确提示：部分网关对公开模型列表不校验密钥，列表成功不必然证明对话鉴权有效） |
| **Anthropic 兼容** | `GET <base>/v1/models` | 手填使用 `x-api-key`，已存 Claude 线路使用 `Authorization: Bearer`，均附 `anthropic-version: 2023-06-01` | 合法 JSON 对象，无顶层 `error` 或 `type: "error"`；`data` 为对象数组（非空列表至少含 1 个有效非空字符串 `id`） | 同上 |
| **Gemini 原生** | `GET <base>/v1beta/models` | `x-goog-api-key: <key>`（严禁拼入 URL） | 合法 JSON 对象，无顶层 `error`；`models` 为对象数组（非空列表至少含 1 个有效非空字符串 `name`；预览阶段接受单个模型名或 `models/<模型名>`） | 同上 |

## 深度核验请求预算与 L1–L3 规范

用户选定协议、模型与检测子项后，必须先查看本地生成的请求预算预览（列出各子项最大请求次数、预估输入 Token 与最大输出 Token），显式确认后才会发起网络请求。后端按提交选项重算计划摘要并强制限额请求次数、请求/响应体字节上限与单次超时；报告与审计分别记录「请求上限」「尝试次数」与「收到 HTTP 响应次数」（HTTP 错误响应计入响应次数，建连失败不计入）。

- **预算估算与单次超时规则**：[预算规划器](../../crates/engines/verifier/src/evidence/plan.rs)按缓存与长文本实际填充格式估算——OpenAI 每 62 字符预留 16 Token、单次请求另预留 4,096 Token；Claude 每 62 字符预留 26 Token、每个长文本或缓存请求另预留 512 Token；Gemini 按字符比例估算（预估系数仅供客户端预算参考，不代表服务商实际计费上限；超时或手动取消后上游仍可能产生计费）。序列化请求体达到 `32,000` 字节时单次等待上限为 **60 秒**，其余短请求上限为 **25 秒**。
- **L1 计量一致性（`count_tokens` 对照）**：独立计数接口与短生成请求使用完全相同的非空提示词（OpenAI Responses 仅在生成请求上设置输出上限），仅在两侧总输入均 `> 0` 时计算偏差（任一缺失或为 `0` 标为 `证据不足`，独立计数失败精细区分权限不足、模型不可用、接口不可用与未知 `404`）。Claude 必须按 `input_tokens + cache_creation_input_tokens + cache_read_input_tokens` 合计总输入，避免正常命中提示词缓存（Prompt Cache）时误判缺斤少两；OpenAI 从输入明细提取缓存读数，Gemini 读取原生用量字段。
- **L1 工具调用与错误格式（3 次短请求）**：正例验证工具名、参数与随机标记（OpenAI 声明单一严格工具并设为 `required`；当响应携带完成状态时，OpenAI 响应与函数调用均须为 `completed`、Claude `stop_reason` 须为 `tool_use`、Gemini `finishReason` 须为 `STOP`，未完成状态一律记为 `证据不足`）。随后发出两项负例（将工具名改为非法数字、传入独立错误输入类型），分别归类原生错误、网关错误、其他结构化错误、成功响应或证据不足。
- **L1 Claude 思考块签名校验（最多 3 次请求，单次最大输出 `1,280` Token）**：在同一工具轮次内回传固定合成结果（绝不执行模型请求的任何本机动作）。仅当首轮捕获有效工具调用与思考块签名、且第二轮原样回传取得完整助手回复及预期计算结果 `398` 后，才发出篡改 1 字节签名的第三轮对照请求——仅明确拒绝该思考块签名或禁止修改思考块（且错误指向的消息/内容块索引与实际篡改位置吻合）的 HTTP `400` 才记为有效拒绝证据；鉴权错误与位置不符统一记为 `证据不足`。
- **L2 三层长上下文海捞针（`32K` / `128K` / `210K` 字符档位）**：每档最多 3 次长请求，每轮在开头、中部、尾部动态重生成随机标记，报告记录各位置命中次数与总输入用量可比次数（用量合理性按 `字符数 / 4` 的 `0.5× .. 2.0×` 区间核对，预算额外预留量不计入该区间判定）。
- **L3 独立基线统计对照**：以用户指定的不同源可信接口作为对照基线（Anthropic 返回 `stop_reason` 时仅采纳 `end_turn` 与 `stop_sequence` 的完整文本，截断、工具调用与拒答不纳入统计）。封闭参数化题库采用单侧精确双比例检验（检验方向为目标线路准确率低于基线），开放文本采用相同提示词经字符二元组（Bigram）映射后的最大均值差异（MMD）置换检验：每组至少 **8 个**有效样本，显著性水平 $\alpha = 0.05$，两项检验执行 Bonferroni 多重比较校正。

## 四层检测漏斗与客观结论边界

| 层级 | 费用与请求规模 | 适用协议 | 检测内容与客观结论边界 |
|---|---|---|---|
| **Layer 0** | 0 Token · 1 次模型列表请求 | OpenAI / Anthropic / Gemini | 输出网络可达性、Schema 合法性与鉴权证据三维报告；明确提示模型列表与返回 `model` 字段可被中转网关改写，不能证明底层模型真伪。 |
| **Layer 1** | 按勾选子项预估 Token 成本 | Claude / OpenAI Responses / Gemini | 支持独立勾选思考块签名回传（L1-A）、提示词缓存实测（L1-B）、Token 计量一致性（L1-C）与原生工具调用/错误结构（L1-D）。单一网关自产自验思考块签名仅说明回传逻辑一致，不能证明上游模型真实来源。 |
| **Layer 2** | 2–3 次长请求（须二次确认） | 全协议 | `32K` / `128K` / `210K` 字符首中尾动态暗号召回与总输入 Token 交叉核对。 |
| **Layer 3** | 按题量与轮次预估（须二次确认） | 全协议 | 仅输出三种客观统计结论：**`检测到显著差异（DivergenceDetected）`**、**`未检出显著差异（NoSignificantDivergence）`** 或 **`证据不足（InsufficientEvidence）`**，附样本量、$\alpha$、统计量与对照来源；**“未检出显著差异”不等于证明模型身份一致或全量流量无混用**，且任何客户端黑盒检测均无法可靠识别低比例（如 ≤20%）流量掺杂或轻微量化。 |

## 开源参考与方法学来源

| 参考项目或文献 | 许可证 / 性质 | 适用协议与参考边界 |
|---|---|---|
| `wxmb01/Claude-Detection` | **MIT** | Claude 思考块签名回传一致性测试、缓存门槛与参数错误结构特征、分项证据卡片呈现 |
| `7836246/claude-detector` | **MIT** | `/v1/messages/count_tokens` 计量核验思路（结合提示词缓存总输入口径与容差）及工具调用检查 |
| `canarybyte/veridrop` | **AGPL-3.0** | 跨协议基线字段对照、流式响应特征与三层长上下文海捞针设计思路 |
| `Tairitsua/claude-verify` | **MIT** | Claude Code 分项客观证据卡片布局思路 |
| 无标准 OSI 许可的探测脚本 | 仅方法学避坑 | **绝不阅读或复制代码**；摒弃易被网关针对性硬编码作弊的固定趣味题，改用动态随机参数与置换统计检验 |
| 官方文档与学术文献 | 官方规范 / ICLR 2025 | [Anthropic Thinking](https://platform.claude.com/docs/en/build-with-claude/thinking)、[Token Counting](https://platform.claude.com/docs/en/build-with-claude/token-counting)、[Prompt Caching](https://platform.claude.com/docs/en/build-with-claude/prompt-caching)、[OpenAI Token Count](https://developers.openai.com/api/reference/resources/responses/subresources/input_tokens/methods/count)、[Gemini Tokens](https://aistudio.google.com/api-reference/tokens)、*Model Equality Testing*（ICLR 2025） |

## 本地自动化与真实 WebView 验证命令

套件 D 与桌面原生 WebView（Windows WebView2 / macOS WKWebView）回归同时覆盖数字回环与 `localhost`（Windows 可设 `CCA_TEST_WEBVIEW_LOCALHOST=1`，macOS 可为 `--run-wkwebview` 追加 `--localhost`），完整核验预算确认前零发包、中途取消、切页回看、清空密钥零残留与脱敏审计：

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
