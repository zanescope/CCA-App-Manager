import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { DeepVerificationPanel } from "../../src/features/verification/DeepVerificationPanel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let host, root, props;
const quote = {
  maxRequests: 3, estimatedInputTokens: 24384, maxOutputTokens: 384, planId: "budget-test",
  checks: [{ check: "longContext", maxRequests: 3, estimatedInputTokens: 24384, maxOutputTokens: 384 }],
};
const report = {
  protocol: "open-ai", model: "mock-result", baselineOrigin: null, baselineModel: null,
  plannedRequests: 3, completedRequests: 3,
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
  const field = name => [...host.querySelectorAll("label")].find(label => label.textContent.trim() === name).querySelector("input");
  await change(field("可信基线地址"), baselineUrl);
  await change(field("基线模型标识"), "baseline-model");
  await change(field("基线 API Key"), baselineKey);
  await click("查看请求预算");
  await click("确认预算并核验");
  expect(invoke.mock.calls[1][1]).toMatchObject({ apiKey: props.apiKey, baselineApiKey: baselineKey });
  expect(field("基线 API Key").value).toBe("");
  expect(host.textContent).toContain("未检出显著差异");
  expect(host.textContent).toContain("每组计划 12 道封闭题");
  expect(host.textContent).not.toContain("观察到预期证据");
  expect(host.textContent).toContain(baselineUrl + "/v1/responses");
  expect(host.textContent).toContain(props.baseUrl + "/responses");
  props.privacyMode = true;
  await render();
  expect(host.textContent).not.toContain(baselineUrl);
  expect(host.textContent).not.toContain(props.baseUrl);
});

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
