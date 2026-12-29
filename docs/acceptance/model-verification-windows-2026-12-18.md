# 模型核验 Windows 验收 · 2026-12-18

**首轮暂不签收。** 以下内容记录修复前的行为。当前结果见[修复与复验记录](model-verification-retest-2026-12-18.md)。

首轮发现更换目标或基线的服务商后，确认核验仍可能把原密钥交给新服务商。L0 也会将误填在地址路径里的密钥发给服务器。

验收依据为[套件 D（历史提交 019fc6f）](https://github.com/zanescope/CCA-App-Manager/blob/019fc6f62660d7291868e08aaab06da115d2022a/docs/roadmap.md)和[模型与接口核验设计](../design/verification.md)。测试对象为 `801a890` 上叠加了本机未提交改动的工作区，使用 Rust 1.100.0 和 Node.js 24.18.0。此前的 [M3B 签收记录](m3b-windows-suite-d.json)只描述当时版本。本轮没有向真实服务商发出核验请求，没有使用真实密钥或消耗 API 额度。macOS 和 Linux 未测。

## 执行结果

| 检查 | 结果 | 范围 |
| --- | --- | --- |
| 前端 | 构建通过，隐私测试 10/10，界面测试 430/430 | 首轮并发超时，改用单个工作进程复跑当前目录的 14 个文件，全部通过 |
| 引擎及基础库 | 36/36 | 核验引擎 22 项、深度核验 6 项、地址策略 2 项、传输 3 项、脱敏 3 项 |
| 工作台和桌面库 | 14/14 | 用 `verif` 筛选，含凭据选择、审计及其他名称匹配的测试 |
| 桌面接口（默认配置） | 42/42 | 连接 36 项、命令契约 3 项、核验网络 2 项、取消 1 项 |
| WebView2（默认配置） | 1/1 | 使用新构建的内嵌前端及临时配置 |
| 锁定版 | 4/4 | WebView2 1 项、核验网络 2 项、取消 1 项 |
| 本轮补充的原生测试 | **1 项通过，4 项未通过** | 三协议正反例通过。短密钥误填、截断样本、Gemini 模型名和关闭端口四项未达到预期 |

两种构建配置的[桌面测试](../../src-tauri/tests/deep_verification_webview.rs)均从「高级工具 → 模型核验」进入。OpenAI Token 计量在预览时收到 0 次请求，确认后收到 2 次。切页返回看到生成总输入 63，密钥框已清空，审计存在且不含测试密钥。其他协议和长上下文的结果来自回环引擎测试。没有逐项操作两个布局下的所有控件。

界面测试有两类未阻断运行的 React 警告。连接导入测试提示输入框由非受控切为受控，隐私测试提示扫描刷新未包在 `act` 中。

### 三协议补测

OpenAI Responses、Anthropic Messages、Gemini 各使用两条独立回环线路。每种协议的第一次预算含缓存、32K 字符和每组 8 个样本的独立基线。预览不联网，确认后收到 21 次目标请求与 16 次基线请求，和预算 37 次相符。复核了两种密钥各自的请求头，报告未保留凭据、随机标记或开放回答原文。

每种协议又各试了 128K、210K 字符两档和一组三轮故意答错中间标记的对照。三档正确回传均通过，错误组均显示头、中、尾命中 **3 / 0 / 3** 并判为「观察到差异」。每种协议共 46 次请求，三种合计 138 次。模拟服务验证了协议处理和判断逻辑，无法据此认定真实模型身份或上下文容量。

## 需要优先处理

### 1. 手填密钥可随目标或基线换源

- **目标线路**。在默认 OpenAI 地址下输入测试密钥，打开隐私模式，切换到 Gemini。地址框仍显示 `https://***`。点击「开始核验」，模拟 IPC 收到 Gemini 地址与之前的 OpenAI 密钥。手工把地址从 A 换到 B 也可复现。切换动作本身不会发送请求。
- **基线线路**。在 L3 填写基线 A 和测试密钥，改填基线 B。原预算会失效，但重新查看并确认预算后，模拟 IPC 收到 B 和 A 的密钥。
- **通过条件**。跨源变更后不能直接提交之前的密钥。目标与基线分别处理，隐私模式下也要生效。用两个受控服务检查 B 从未收到 A 的凭据。

取证使用 React 组件和模拟 IPC。代码见[目标协议与地址变更](../../src/features/verification/useVerification.ts#L75)、[目标提交](../../src/features/verification/useVerification.ts#L130)、[基线编辑](../../src/features/verification/DeepVerificationPanel.tsx#L314)及[深度提交](../../src/features/verification/DeepVerificationPanel.tsx#L176)。

### 2. L0 请求路径含误填密钥

将相同虚构值填入 API Key 和地址的末段，运行模型列表核验。仓库[现有回环测试](../../crates/engines/verifier/src/lib.rs#L507)通过，并明确断言服务端收到带原值的 GET 路径。[请求代码](../../crates/engines/verifier/src/lib.rs#L348)只对报告字段做了遮罩。服务端或反向代理仍可能将路径写入访问日志。

复验时分别将虚构密钥原文和编码形式放进路径，预期客户端在发起请求前拒绝，回环命中数为零。普通租户路径仍应正常工作，服务端回显的敏感字段仍要脱敏。

### 3. 基线短密钥误填到目标模型标识时未被拦截

在两个独立的本机 OpenAI 兼容服务上选择 L3，每组 8 个样本。把虚构的两字符基线密钥 `QZ` 同时填入目标模型标识，目标密钥使用另一个值。确认后共收到 32 次请求，其中目标端 **16 次**收到作为模型名的基线密钥，报告也保留了该值。

[执行前校验](../../crates/engines/verifier/src/evidence.rs#L208)依赖[文本脱敏](../../crates/foundation/privacy-redact/src/lib.rs#L37)，后者会跳过不足 3 字节的值。复验时，任一模型名与任一非空密钥相同，都应在联网前拒绝。不要为此将普通文本内的所有单字符无条件替换。

### 4. Anthropic 截断样本影响 L3 结论

目标与基线均返回 HTTP 200，每组 8 道封闭题和 8 次开放采样，全部 32 次都返回以下内容。

```json
{"type":"message","role":"assistant","stop_reason":"max_tokens","content":[{"type":"text","text":"x"}]}
```

两组封闭题均答对 0/8，两组开放样本均记为 8 个有效样本。两项 p 值均为 1，结论为「未检出显著差异」。[Anthropic 文本解析](../../crates/engines/verifier/src/evidence/protocol.rs#L217)没有检查截断标记，[基线采样](../../crates/engines/verifier/src/evidence/checks.rs#L365)将非空文本直接纳入统计。复验时应排除明确截断的样本。本例没有完整回答，应给出「证据不足」。

## 另外两项原生边界测试

| 场景 | 实测 | 复验要求 |
| --- | --- | --- |
| Gemini 选择 Token 计量，模型为 `foo/bar` | [预览](../../crates/engines/verifier/src/evidence/plan.rs#L113)列出 2 次请求，确认后才提示[模型标识无效](../../crates/engines/verifier/src/evidence/protocol.rs#L86)。实际零请求 | 预览时校验协议专属格式，保留合法的 `models/模型名` 写法 |
| OpenAI Token 计量，目标为已关闭的本机端口 | 零 HTTP 响应，结论为「证据不足」。[完成计数](../../crates/engines/verifier/src/evidence.rs#L255)仍为 2/2，[审计文案](../../crates/workbench/src/verification.rs#L86)会写「发送 2 / 2」 | 尝试次数可计入预算，但报告和审计应区分尝试次数与收到响应的次数，避免误解为实际完成或计费 |

## 报告、预算与线路状态

| 复现方式 | 本轮观察 | 复验要求 |
| --- | --- | --- |
| A 线路完成 L0 和深度核验，手动把地址改为 B | L0 清空，[深度报告](../../src/features/verification/DeepVerificationPanel.tsx#L419)仍显示 A 的成功标记和旧请求地址 | 清空失效结果，或明确标出结果所属线路，避免将 A 的结论归给 B |
| 选择已保存线路，完成 L0 并预览深度预算，切页后模拟同一 ID、地址及模型仅更新密钥提示，再返回 | [快捷配置刷新](../../src/features/verification/VerificationPanel.tsx#L74)后旧 L0 与预算确认仍可用。提交的配置引用只有客户端和 ID，[原生端](../../src-tauri/src/commands.rs#L611)按该引用和原地址读取当前凭据 | 配置凭据更换后区分旧结果，并提示确认本次所用配置。此项为界面模拟和代码核对，未操作真实钥匙串 |
| 同时勾选多项，查看请求预算 | [前端](../../src/features/verification/DeepVerificationPanel.tsx#L381)列出总输入估计和总输出上限，各分项只有请求次数 | 同时展示[原生预算](../../crates/engines/verifier/src/evidence/plan.rs#L124)已有的每项输入估计和输出上限 |

## 兼容性边界

- [快捷填入](../../src/features/verification/VerificationPanel.tsx#L9)枚举 Claude Desktop、Codex 和 Antigravity。独立保存的 Claude Code 线路没有单独入口。
- [连接配置预检](../../src-tauri/src/commands.rs#L1859)允许 Claude 在鉴权被拒后以 Bearer 重试一次。[模型核验的 Anthropic 请求](../../crates/engines/verifier/src/http.rs#L27)使用 `x-api-key`。仅支持 Bearer 的网关可能产生不同结果。此项来自代码核对，未用真实网关测试。

## 复跑

在仓库根目录用 PowerShell 执行。以下命令先测默认构建，锁定版使用仓库提供的测试配置。

```powershell
npm run build
node --test scripts/test-privacy.mjs
node ./node_modules/vitest/vitest.mjs run --environment happy-dom --dir tests/frontend --pool=forks --maxWorkers=1 --testTimeout=60000 --hookTimeout=60000 --reporter=dot
cargo test --locked -p verifier -p endpoint-policy -p privacy-redact -p http-transport --no-fail-fast
cargo test --locked -p workbench -p cca-app-manager --lib verif -- --test-threads=1
cargo test --locked -p cca-app-manager --test m24_verify_network --test operation_cancel --test ipc_contract --test connections_ipc --no-fail-fast
cargo test -p cca-app-manager --locked --test deep_verification_webview --features tauri/custom-protocol -- --ignored --test-threads=1
```

```powershell
$previous = $env:CCA_FLAVOR_CONFIG
try {
    $env:CCA_FLAVOR_CONFIG = (Resolve-Path 'src-tauri/tests/fixtures/portal-locked.json').Path
    cargo test -p cca-app-manager --locked --test deep_verification_webview --test m24_verify_network --test operation_cancel --features tauri/custom-protocol --no-fail-fast -- --include-ignored --test-threads=1
} finally {
    $env:CCA_FLAVOR_CONFIG = $previous
}
cargo test -p cca-app-manager --locked --test deep_verification_webview --features tauri/custom-protocol --no-run
```

[五项补充测试](model-verification-cases-2026-12-18.rs)复用[套件 D 的本机服务](../../crates/engines/verifier/tests/evidence.rs)。以下命令合成独立测试文件，运行后删除该临时副本。补充测试按期望行为断言，问题仍存在时返回非零。它们不计入仓库原有套件的通过数。

```powershell
$ErrorActionPreference = 'Stop'
$name = 'verify_acceptance_' + [guid]::NewGuid().ToString('N')
$copy = Join-Path (Get-Location) "crates/engines/verifier/tests/$name.rs"
$fixture = Get-Content -Raw -Encoding utf8 crates/engines/verifier/tests/evidence.rs
$cases = Get-Content -Raw -Encoding utf8 docs/acceptance/model-verification-cases-2026-12-18.rs
New-Item -Path $copy -ItemType File -ErrorAction Stop | Out-Null
try {
    [IO.File]::WriteAllText($copy, $fixture + "`n" + $cases)
    cargo test --locked -p verifier --test $name acceptance_ -- --nocapture --test-threads=1
    $result = $LASTEXITCODE
} finally {
    Remove-Item -LiteralPath $copy
}
if ($result -ne 0) { throw "验收用例未全部通过，Cargo 退出码 $result" }
```
