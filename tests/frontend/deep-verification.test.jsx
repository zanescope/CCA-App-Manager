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
  maxRequests: 3, estimatedInputTokens: 24384, maxOutputTokens: 384, planId: "budget-test",
  checks: [{ check: "longContext", maxRequests: 3, estimatedInputTokens: 24384, maxOutputTokens: 384 }],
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
    ...quote, maxRequests: 5, estimatedInputTokens: 24888, maxOutputTokens: 484,
    checks: [...quote.checks, { check: "nativeTools", maxRequests: 2, estimatedInputTokens: 504, maxOutputTokens: 100 }],
  }).mockResolvedValueOnce({ ...report, plannedRequests: 5, attemptedRequests: 5, completedRequests: 0 });
  await render();
  await change(host.querySelector("input"), "mock-model");
  await toggle("三层长上下文");
  await toggle("工具调用与错误格式");
  await click("查看请求预算");
  const lines = [...host.querySelectorAll('[aria-label="深度核验请求预算"] li')].map(el => el.textContent);
  expect(lines[0]).toMatch(/最多 3 次请求.*预估输入 24,384 Token.*输出上限 384 Token/);
  expect(lines[1]).toMatch(/最多 2 次请求.*预估输入 504 Token.*输出上限 100 Token/);
  await click("确认预算并核验");
  expect(host.textContent).toContain("尝试 5 次");
  expect(host.textContent).toContain("收到 0 次 HTTP 响应");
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
