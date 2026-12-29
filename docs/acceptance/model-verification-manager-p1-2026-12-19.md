# CCA-App-Manager 模型核验 · 三项 P1 本地复验

> 历史名称已脱敏。服务地址、应用标识、协议和文件名使用中立示例，复查时请使用原验收配置。原始日期、版本、摘要与测试结论保留。

2026-12-19，Windows。核验引擎使用本机回环服务和合成数据，面板测试使用模拟 IPC。真实服务商请求 0 次，新增费用 ¥0。未读取生产配置或使用真实密钥。本轮结论仅覆盖管理器的判定和展示，[上轮真实线路记录](model-verification-custom-protocol-2026-12-19.md)仍单独保留。

## 判定对照

修复前，三个新增引擎测试分别复现了误判，预期为“证据不足”，实际均为“观察到预期证据”。修复后，以下异常样本均判为“证据不足”。

| 检查项 | 异常样本 | 通过对照 |
| --- | --- | --- |
| [Claude 签名](../../crates/engines/verifier/src/evidence/checks.rs) | 400 指向其他消息、其他内容块或密钥。内容块 1 和 10 不能混淆 | 原样回传得到 398，修改后明确拒绝相应思考块。点号和方括号位置均可识别。修改后仍正确回答 398 时报告差异 |
| [工具调用](../../crates/engines/verifier/src/evidence/protocol.rs) | 名称和参数正确，两个负例均被原生错误拒绝，但正例明确未完成。覆盖 OpenAI 响应和调用项、Claude 截断和拒答、Gemini 截断 | 正例完成且工具名和随机标记正确，两个负例均返回原生格式。兼容接口省略状态字段时继续核对内容 |
| [Token 计量](../../crates/engines/verifier/src/evidence/checks.rs) | 非空提示的独立计数和生成总输入为 0/0、0/4 或 42/0。保留读数，不提供容差 | Claude 全部命中缓存时，未缓存输入为 0，缓存读取 42，独立计数 42，比较通过。独立计数 42、总输入 51 时报告差异 |

[引擎回环测试](../../crates/engines/verifier/tests/evidence.rs)新增 3 组永久参数化用例，[面板测试](../../tests/frontend/deep-verification.test.jsx)新增 5 个场景。计量、工具、签名各自的请求上限仍为 2、3、3 次。

## 复验记录

| 范围 | 结果 |
| --- | ---: |
| 核验引擎单元测试 | 30/30 |
| 协议回环测试 | 21/21 |
| 核验面板测试 | 33/33 |
| 工作台鉴权与审计脱敏 | 5/5 |
| Tauri IPC 契约 | 3/3 |
| Tauri IPC 回环 | 2/2 |
| 合计 | 94/94 |

严格 Clippy、Rust 格式、TypeScript、语言包校验和前端生产构建均通过。复验未发布安装包。

```powershell
cargo test --locked --offline -p verifier --lib --test evidence --no-fail-fast
cargo test --locked --offline -p workbench --lib verification::tests -- --test-threads=1
cargo test --locked --offline -p cca-app-manager --test m24_verify_network --test ipc_contract --no-fail-fast -- --test-threads=1
node ./node_modules/vitest/vitest.mjs run --environment happy-dom --dir tests/frontend deep-verification.test.jsx
cargo clippy --offline --locked -p verifier --all-targets -- -D warnings
rustfmt --edition 2021 --check crates/engines/verifier/src/evidence/checks.rs crates/engines/verifier/src/evidence/protocol.rs crates/engines/verifier/tests/evidence.rs
$env:npm_config_offline = 'true'
npm run build
```
