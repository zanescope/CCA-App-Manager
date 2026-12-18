import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { DeepVerificationPanel } from "../../src/features/verification/DeepVerificationPanel";
import { VerificationPanel } from "../../src/features/verification/VerificationPanel";
import { useVerification } from "../../src/features/verification/useVerification";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let host, root, props;
const quote = {
  maxRequests: 3, estimatedInputTokens: 37104, maxOutputTokens: 384, planId: "budget-test",
  checks: [{ check: "longContext", maxRequests: 3, estimatedInputTokens: 37104, maxOutputTokens: 384 }],
};
const report = {
  protocol: "open-ai", model: "mock-result", baselineOrigin: null, baselineModel: null,
  plannedRequests: 3, attemptedRequests: 3, completedRequests: 3,
  probeReports: [{
    check: "longContext", verdict: "observed", requests: [],
    detail: { kind: "longContext", charsPerRequest: 32000, recovered: [3, 3, 3], comparableUsage: 3 },
  }],
};
const render = () => act(async () => { root.render(<DeepVerificationPanel {...props} />); });
const change = (input, value) => act(async () => {
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  set.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
});
const button = text => [...host.querySelectorAll("button")].find(item => item.textContent.trim() === text);
const field = name => [...host.querySelectorAll("label")].find(label => label.textContent.trim() === name).querySelector("input");
const click = text => act(async () => { button(text).click(); });
const toggle = text => act(async () => {
  [...host.querySelectorAll("label")].find(item => item.textContent.includes(text))
    .querySelector("input").click();
});

beforeEach(() => {
  props = {
    protocol: "open-ai", baseUrl: "https://portal.example.test/v1",
    apiKey: "fixture-sensitive-value", privacyMode: false, blocked: false,
    clearApiKey: vi.fn(), onBusy: vi.fn(), onApplied: vi.fn(),
  };
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  invoke.mockReset().mockImplementation(async command => {
    if (command === "list_connection_profiles") return [];
    if (command === "verify_endpoint_models") return {
      message: "mock L0", statusCode: 200, networkReachable: true, responseSchemaValid: true,
      authEvidence: "valid-model-list", finalUrl: "https://target.example.test/v1/models", sampleModels: ["mock-model"],
    };
    if (command === "estimate_model_verification") return quote;
    if (command === "run_model_verification") return report;
    throw Error("Unexpected command");
  });
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

test("L2 requires an explicit budget approval and clears the credential before running", async () => {
  await render();
  await change(host.querySelector("input"), "mock-model");
  await toggle("三层长上下文");
  expect(invoke).not.toHaveBeenCalled();
  await click("查看请求预算");
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["estimate_model_verification"]);
  expect(invoke.mock.calls[0][1]).not.toHaveProperty("apiKey");
  expect(host.textContent).toContain("最多 3 次请求");
  expect(host.textContent).toContain("输入预估不构成费用上限");
  expect(host.textContent).toContain("请以服务商账单为准");
  await click("确认预算并核验");
  expect(invoke.mock.calls[1][1]).toMatchObject({ planId: "budget-test", apiKey: props.apiKey });
  expect(props.clearApiKey).toHaveBeenCalledTimes(1);
  expect(props.onApplied).toHaveBeenCalledTimes(1);
  expect(host.textContent).toContain("3 / 3 / 3");
  expect(host.textContent).not.toContain(props.apiKey);
  props.privacyMode = true;
  await render();
  expect(host.textContent).not.toContain("mock-result");
});

test("changing a quoted endpoint or cancelling makes the old confirmation unavailable", async () => {
  await render();
  await change(host.querySelector("input"), "mock-model");
  await toggle("三层长上下文");
  await click("查看请求预算");
  await click("取消预算");
  expect(button("确认预算并核验")).toBeUndefined();
  await click("查看请求预算");
  props.baseUrl = "https://changed.example.test/v1";
  await render();
  expect(button("确认预算并核验")).toBeUndefined();
  expect(invoke.mock.calls.every(([cmd]) => cmd === "estimate_model_verification")).toBe(true);
});

test("a baseline report states the statistical conclusion and masks both request addresses in privacy mode", async () => {
  const baselineUrl = "https://baseline.example.test";
  const baselineKey = "fixture-independent-key";
  const request = { statusCode: 200, latencyMs: 5, jsonObject: true, usage: null };
  invoke.mockImplementation(async command => command === "estimate_model_verification" ? {
    ...quote,
    maxRequests: 48,
    checks: [{ ...quote.checks[0], check: "baseline", maxRequests: 48 }],
  } : {
    ...report,
    baselineOrigin: baselineUrl,
    baselineModel: "baseline-model",
    plannedRequests: 48,
    attemptedRequests: 48,
    completedRequests: 48,
    probeReports: [{
      check: "baseline", verdict: "observed",
      detail: {
        kind: "baseline", conclusion: "noSignificantDivergence", alpha: 0.05, samplesPerGroup: 12,
        candidateCorrect: 12, baselineCorrect: 12, candidateClosedSamples: 12, baselineClosedSamples: 12,
        candidateOpenSamples: 12, baselineOpenSamples: 12, proportionsP: 1, mmd: 0, mmdP: 1,
      },
      requests: [
        { ...request, baseline: false, requestedUrl: props.baseUrl + "/responses" },
        { ...request, baseline: true, requestedUrl: baselineUrl + "/v1/responses" },
      ],
    }],
  });
  await render();
  await change(host.querySelector("input"), "mock-model");
  await toggle("独立基线对照");
  await change(field("可信基线地址"), baselineUrl);
  await change(field("基线模型标识"), "baseline-model");
  await change(field("基线 API Key"), baselineKey);
  await click("查看请求预算");
  await click("确认预算并核验");
  expect(invoke.mock.calls[1][1]).toMatchObject({ apiKey: props.apiKey, baselineApiKey: baselineKey });
  expect(field("基线 API Key").value).toBe("");
  expect(host.textContent).toContain("未检出显著差异");
  expect(host.textContent).toContain("每组计划 12 道封闭题");
  expect(host.textContent).toContain("单侧比例检验（目标低于基线）");
  expect(host.textContent).toContain("不能证明模型身份");
  expect(host.textContent).not.toContain("观察到预期证据");
  expect(host.textContent).toContain(baselineUrl + "/v1/responses");
  expect(host.textContent).toContain(props.baseUrl + "/responses");
  props.privacyMode = true;
  await render();
  expect(host.textContent).not.toContain(baselineUrl);
  expect(host.textContent).not.toContain(props.baseUrl);
});

test("a changed baseline origin clears only the baseline key and requires a new budget", async () => {
  await render();
  await change(host.querySelector("input"), "mock-model");
  await toggle("独立基线对照");
  await change(field("基线模型标识"), "control");
  await change(field("可信基线地址"), "https://old.example.test/v1");
  await change(field("基线 API Key"), "old-control");
  await change(field("可信基线地址"), "https://OLD.example.test:443/new-path");
  expect(field("基线 API Key").value).toBe("old-control");
  await click("查看请求预算");
  await change(field("可信基线地址"), "https://new.example.test/v1");
  expect(field("基线 API Key").value).toBe("");
  expect(button("确认预算并核验")).toBeUndefined();
  await click("查看请求预算");
  expect(button("确认预算并核验").disabled).toBe(true);
  await change(field("基线 API Key"), "n");
  await change(field("基线 API Key"), "new-control");
  await click("确认预算并核验");
  expect(JSON.stringify(invoke.mock.calls)).not.toContain("old-control");
  expect(invoke.mock.calls.at(-1)[1]).toMatchObject({
    apiKey: props.apiKey, baselineApiKey: "new-control", selection: { baseline: { baseUrl: "https://new.example.test/v1" } },
  });
});

test("the budget lists input and output per check, and no response is distinct from no attempt", async () => {
  invoke.mockResolvedValueOnce({
    ...quote, maxRequests: 6, estimatedInputTokens: 55536, maxOutputTokens: 768,
    checks: [...quote.checks, { check: "nativeTools", maxRequests: 3, estimatedInputTokens: 18432, maxOutputTokens: 384 }],
  }).mockResolvedValueOnce({ ...report, plannedRequests: 6, attemptedRequests: 6, completedRequests: 0 });
  await render();
  await change(host.querySelector("input"), "mock-model");
  await toggle("三层长上下文");
  await toggle("工具调用与错误格式");
  await click("查看请求预算");
  const lines = [...host.querySelectorAll('[aria-label="深度核验请求预算"] li')].map(el => el.textContent);
  expect(lines[0]).toMatch(/最多 3 次请求.*预估输入 37,104 Token.*输出上限 384 Token/);
  expect(lines[1]).toMatch(/最多 3 次请求.*预估输入 18,432 Token.*输出上限 384 Token/);
  await click("确认预算并核验");
  expect(host.textContent).toContain("尝试 6 次");
  expect(host.textContent).toContain("收到 0 次 HTTP 响应");
  expect(host.textContent).toContain("本轮未收到 HTTP 响应，用量未知");
});

async function runProbe({ label, detail, statuses, verdict = "inconclusive", usage = [] }) {
  const check = detail.kind;
  const maxRequests = ["thinkingSignature", "nativeTools"].includes(check) ? 3 : 2;
  const requests = statuses.map((statusCode, index) => ({
    statusCode, baseline: false, latencyMs: 10, jsonObject: Boolean(statusCode),
    usage: usage[index] ?? null, requestedUrl: props.baseUrl + "/private-probe-" + index,
  }));
  invoke.mockResolvedValueOnce({
    ...quote, maxRequests, checks: [{ ...quote.checks[0], check, maxRequests }],
  }).mockResolvedValueOnce({
    ...report, protocol: props.protocol, plannedRequests: maxRequests,
    attemptedRequests: statuses.length, completedRequests: statuses.filter(Boolean).length,
    probeReports: [{ check, verdict, detail, requests }],
  });
  await render();
  await change(host.querySelector("input"), "private-model");
  await toggle(label);
  await click("查看请求预算");
  await click("确认预算并核验");
  return host.querySelector('[aria-label="深度核验结果"]');
}

test("a generation usage reading never substitutes for an independent count; request roles survive masking", async () => {
  props.protocol = "anthropic";
  const result = await runProbe({
    label: "Token 计量", statuses: [404, 200],
    detail: { kind: "tokenCount", counted: null, observed: 63, tolerance: null, countFailure: "endpointUnavailable" },
    usage: [null, { inputTokens: 63, outputTokens: null, cacheReadTokens: 0, cacheWriteTokens: 0 }],
  });
  expect(result.querySelector(".status-badge").textContent).toBe("证据不足");
  expect(result.textContent).toContain("未取得独立计数，生成总输入 63 Token");
  expect(result.textContent).toContain("独立计数 HTTP 404 · 短生成 HTTP 200");
  expect(result.textContent).toContain("当前线路的独立计数接口不可用");
  expect(result.textContent).not.toContain("允许差值");
  expect(result.textContent).toContain("输入 63／输出 未知");
  expect(result.textContent).toContain("private-probe-0");
  props.privacyMode = true;
  await render();
  expect(host.innerHTML).not.toMatch(/private-probe|private-model|mock-result|portal\.example\.test/);
  expect(result.textContent).toContain("独立计数 HTTP 404 · 短生成 HTTP 200");
  expect(result.textContent).toContain("生成总输入 63 Token");
  expect(invoke).toHaveBeenCalledTimes(2);
});

test.each([
  [[404, 400], "独立计数 HTTP 404 · 短生成 HTTP 400"],
  [[null, null], "独立计数 无 HTTP 响应 · 短生成 无 HTTP 响应"],
])("missing independent count and usage for %j are not rendered as zero", async (statuses, summary) => {
  const result = await runProbe({
    label: "Token 计量", statuses,
    detail: { kind: "tokenCount", counted: null, observed: null, tolerance: null },
  });
  expect(result.textContent).toContain(summary);
  expect(result.textContent).toContain("未取得独立计数，未取得生成总输入");
  expect(result.textContent).toContain("证据不足");
  expect(result.textContent).not.toMatch(/输入 0|输出 0|HTTP 0|待核验/);
  expect([...result.querySelectorAll("ol li")].every(row => row.textContent.includes("用量未知"))).toBe(true);
});

test.each([[0, 0], [0, 4], [42, 0]])("zero readings %i/%i stay visible without a comparison", async (counted, observed) => {
  const result = await runProbe({
    label: "Token 计量", statuses: [200, 200],
    detail: { kind: "tokenCount", counted, observed, tolerance: null, countFailure: null },
  });
  expect(result.querySelector(".status-badge").textContent).toBe("证据不足");
  expect(result.textContent).toContain(`独立计数 ${counted} Token，生成总输入 ${observed} Token`);
  expect(result.textContent).toContain("非空提示的输入计数为 0");
  expect(result.textContent).not.toMatch(/允许差值|未取得|接口不可用|观察到预期证据/);
});

test.each([
  [403, "authorization", "未获授权"],
  [404, "notFound", "无法确定缺少的是接口还是模型"],
  [404, "modelUnavailable", "该模型不可用"],
])("count failure %i %s does not imply endpoint failure", async (code, countFailure, expected) => {
  const result = await runProbe({
    label: "Token 计量", statuses: [code, 200],
    detail: { kind: "tokenCount", counted: null, observed: 29, tolerance: null, countFailure },
  });
  expect(result.textContent).toContain(expected);
  expect(result.textContent).not.toContain("计数接口不可用");
});

test("a valid tool call and nonstandard rejection are distinct observations", async () => {
  props.protocol = "anthropic";
  const result = await runProbe({
    label: "工具调用与错误格式", statuses: [200, 400, 400], verdict: "mismatch",
    detail: { kind: "nativeTools", schemaValid: true, toolError: "native", requestError: "gateway", fingerprintPresent: false, serviceTierPresent: true },
  });
  expect(result.textContent).toContain("工具调用成功，参数符合预期");
  expect(result.textContent).toContain("错误工具定义已拒绝，错误格式符合原生协议");
  expect(result.textContent).toContain("错误输入类型已拒绝，返回网关错误格式");
  expect(result.textContent).toContain("正常工具调用 HTTP 200 · 错误工具定义 HTTP 400 · 错误输入类型 HTTP 400");
  expect(result.textContent).toContain("服务等级字段可见");
  expect(result.textContent).not.toMatch(/观察到预期证据|不支持/);
});

test("HTTP 200 and two native errors do not prove a completed tool call", async () => {
  const result = await runProbe({
    label: "工具调用与错误格式", statuses: [200, 400, 400],
    detail: { kind: "nativeTools", schemaValid: false, toolError: "native", requestError: "native", fingerprintPresent: false, serviceTierPresent: false },
  });
  expect(result.querySelector(".status-badge").textContent).toBe("证据不足");
  expect(result.textContent).toContain("无法确认工具调用已完成");
  expect(result.textContent).toContain("错误工具定义已拒绝");
  expect(result.textContent).not.toMatch(/工具调用成功|观察到预期证据/);
});

test.each(["native", "other", "unknown"])("failed positive never proves tool behavior (negative format %s)", async toolError => {
  const result = await runProbe({
    label: "工具调用与错误格式", statuses: [400, 400, 400],
    detail: { kind: "nativeTools", schemaValid: false, toolError, requestError: "unknown", fingerprintPresent: false, serviceTierPresent: false },
  });
  expect(result.textContent).toContain("正常工具请求被拒绝，无法确认工具调用能力");
  expect(result.textContent).toContain("证据不足");
  expect(result.textContent).not.toMatch(/观察到预期证据|工具调用成功|通过|不支持|未支持/);
});

test.each([
  [false, false, false, [200], "inconclusive", "未捕获可在同一工具轮次对照的思考块签名"],
  [true, false, false, [200, 400], "inconclusive", "未确认原样回传成功"],
  [true, true, false, [200, 200, 200], "mismatch", "接口仍返回成功响应"],
  [true, true, false, [200, 200, null], "inconclusive", "无法确认接口是否因签名改动而拒绝请求"],
  [true, true, false, [200, 200, 400], "inconclusive", "无法确认接口是否因签名改动而拒绝请求"],
  [true, true, true, [200, 200, 400], "observed", "接口明确拒绝了签名"],
])("signatures only compare paired tool turns for %j/%j/%j %j", async (
  captured, originalAccepted, modifiedRejected, statuses, verdict, expected,
) => {
  props.protocol = "anthropic";
  const result = await runProbe({
    label: "思考块签名回传", statuses, verdict,
    detail: { kind: "thinkingSignature", captured, originalAccepted, modifiedRejected },
  });
  expect(result.textContent).toContain(expected);
  expect(result.textContent).toContain("签名回传无法证明上游来源");
  expect(result.querySelectorAll("ol li")).toHaveLength(statuses.length);
  expect(result.querySelector("ol li").textContent).toContain("首轮工具调用");
  if (captured) expect(result.querySelector("ol").textContent).toContain("原样回传");
  if (originalAccepted) {
    expect(result.querySelector("ol").textContent).toContain("改动签名后回传");
  } else {
    expect(result.textContent).not.toContain("改动签名后回传");
  }
  if (verdict === "mismatch") expect(result.textContent).toContain("观察到差异");
});

test("an old pending quote cannot reappear after changing the endpoint and then switching back", async () => {
  const pending = Promise.withResolvers();
  invoke.mockReturnValueOnce(pending.promise);
  await render();
  await change(host.querySelector("input"), "mock-model");
  await toggle("三层长上下文");
  await click("查看请求预算");
  const url = props.baseUrl;
  props.baseUrl = "https://another.example.test";
  await render();
  props.baseUrl = url;
  await render();
  await act(async () => { pending.resolve(quote); });
  expect(button("确认预算并核验")).toBeUndefined();
});

function Panel({ active, privacy }) {
  const verification = useVerification({ onStatus: vi.fn(), refreshAuditLogs: vi.fn() });
  return <VerificationPanel verification={verification} active={active} privacyMode={privacy} />;
}
const renderPanel = (active = true, privacy = false) => act(async () => {
  root.render(<Panel active={active} privacy={privacy} />);
});
async function select(name, value) {
  await act(async () => { host.querySelector('[id$="-' + name + '"]').click(); });
  await act(async () => { host.querySelector('[role="option"][data-value="' + value + '"]').click(); });
}
const keyField = () => host.querySelector('input[id$="-api-key"]');
const address = () => host.querySelector('input[id$="-base-url"]');
const calls = command => invoke.mock.calls.filter(([cmd]) => cmd === command).map(([, args]) => args);

test("switching the default protocol in privacy mode drops the original manual key", async () => {
  await renderPanel();
  await change(keyField(), "only-for-openai");
  await renderPanel(true, true);
  await select("protocol", "gemini");
  expect(address().value).toBe("https://***");
  expect(keyField().value).toBe("");
  expect(button("开始核验").disabled).toBe(true);
  await click("开始核验");
  expect(calls("verify_endpoint_models")).toHaveLength(0);
  await change(keyField(), "only-for-gemini");
  await click("开始核验");
  expect(calls("verify_endpoint_models")).toMatchObject([{
    protocol: "gemini", baseUrl: "https://generativelanguage.googleapis.com", apiKey: "only-for-gemini",
  }]);
});

test("manual keys survive same-origin path edits but not host, scheme, port or incomplete URL changes", async () => {
  await renderPanel();
  await change(address(), "https://target.example.test/v1");
  await change(keyField(), "target-only");
  await change(address(), "https://TARGET.example.test:443/alternate");
  expect(keyField().value).toBe("target-only");
  for (const url of ["https://other.example.test", "https://other.example.test:444", "http://other.example.test:444", "https://"]) {
    await change(keyField(), "original-key");
    await change(address(), url);
    expect(keyField().value).toBe("");
    expect(button("开始核验").disabled).toBe(true);
  }
  expect(calls("verify_endpoint_models")).toHaveLength(0);
});

test("changing the manual key invalidates a quote and switching endpoints discards L0 and deep evidence", async () => {
  await renderPanel();
  await change(address(), "https://target.example.test");
  await change(keyField(), "target-key");
  await click("开始核验");
  await click("mock-model");
  await toggle("三层长上下文");
  await click("查看请求预算");
  await change(keyField(), "other-key");
  expect(button("确认预算并核验")).toBeUndefined();
  expect(host.textContent).not.toContain("mock L0");
  await click("开始核验");
  await click("查看请求预算");
  await click("确认预算并核验");
  expect(host.textContent).toContain("mock L0");
  expect(host.textContent).toContain("mock-result");
  expect(keyField().value).toBe("");
  await change(address(), "https://changed.example.test");
  expect(host.textContent).not.toContain("mock L0");
  expect(host.textContent).not.toContain("mock-result");
});

test.each(["keyHint", "verificationRevision", "removed"])(
  "returning to a changed Claude Code profile (%s) requires re-selection and a new budget",
  async changeType => {
    const original = invoke.getMockImplementation();
    const entry = {
      id: "saved", name: "Mock", keyHint: "hidden-hint", verificationRevision: "opaque-revision",
      profile: { base_url: "https://saved.example.test", model: "mock-model" },
    };
    const pending = Promise.withResolvers();
    let list = [entry];
    invoke.mockImplementation(async (command, args) => command === "list_connection_profiles"
      ? args.client === "claude-code" ? list : []
      : original(command, args));
    await renderPanel();
    await select("shortcut", "claude-code:saved");
    expect(host.textContent).toContain("当前 Claude 配置使用 Bearer 鉴权");
    await click("开始核验");
    expect(calls("verify_endpoint_models")[0]).toMatchObject({
      protocol: "anthropic", profileClient: "claude-code", profileId: "saved", profileRevision: "opaque-revision", apiKey: "",
    });
    await toggle("三层长上下文");
    await click("查看请求预算");
    expect(calls("estimate_model_verification")[0]).not.toHaveProperty("profileRevision");
    await renderPanel(false);
    list = pending.promise;
    await renderPanel();
    expect(button("开始核验").disabled).toBe(true);
    expect(button("确认预算并核验").disabled).toBe(true);
    await act(async () => { pending.resolve(changeType === "removed" ? [] : [{ ...entry, [changeType]: "changed-value" }]); });
    expect(host.innerHTML).not.toMatch(/hidden-hint|opaque-revision|changed-value/);
    expect(host.textContent).toContain("请重新选择配置");
    expect(host.textContent).toContain("手动填写的目标和基线密钥均使用 x-api-key");
    expect(host.textContent).not.toContain("mock L0");
    expect(button("开始核验").disabled).toBe(true);
    expect(button("确认预算并核验")).toBeUndefined();
    expect(calls("run_model_verification")).toHaveLength(0);
    if (changeType === "removed") return;
    await select("shortcut", "claude-code:saved");
    await click("查看请求预算");
    await click("确认预算并核验");
    expect(calls("run_model_verification")[0]).toMatchObject({
      profileClient: "claude-code", profileId: "saved", apiKey: "",
      profileRevision: changeType === "verificationRevision" ? "changed-value" : "opaque-revision",
    });
  },
);

test("saved profiles are only referenced after approving the deep verification budget", async () => {
  props.apiKey = "";
  props.profile = { profileClient: "codex", profileId: "saved-one" };
  await render();
  await change(host.querySelector("input"), "mock-model");
  await toggle("三层长上下文");
  await click("查看请求预算");
  expect(invoke.mock.calls[0][1]).not.toHaveProperty("profileId");
  await click("确认预算并核验");
  expect(invoke.mock.calls[1][1]).toMatchObject({ ...props.profile, apiKey: "", planId: "budget-test" });
});
