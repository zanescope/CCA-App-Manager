import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import * as ipc from "../../src/shared/ipc";
import { ConnectionsPage } from "../../src/features/connections/ConnectionsPage";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { BusyProvider } from "../../src/shared/BusyButton";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const fakeKey = "synthetic-private-value-119907";
const host = "api.fixture.test";
const community = {
  schemaVersion: 2, flavorId: "community", allowCustomEndpoints: true,
  alwaysAllowOfficialSubscription: true, allowedEndpointHosts: [], defaultPresetId: null, presets: [],
};
const official = { slot: "Official", hasSavedProvider: false, hasStagedProvider: false, recoveryPending: false, canReturnOfficial: false };
const officialSaved = { slot: "Official", hasSavedProvider: true, hasStagedProvider: false, recoveryPending: false, canReturnOfficial: false };
const provider = { slot: "Provider", hasSavedProvider: true, hasStagedProvider: false, recoveryPending: false, canReturnOfficial: true };
const providerStaged = { slot: "Provider", hasSavedProvider: true, hasStagedProvider: true, recoveryPending: false, canReturnOfficial: true };
const pending = { slot: null, hasSavedProvider: true, hasStagedProvider: false, recoveryPending: true, canReturnOfficial: false };
const staged = { confirmation: "opaque-preview-ticket", providerHost: host };
const preview = {
  from: "Official", to: "Provider", confirmation: "opaque-preview-ticket", providerHost: host,
  synchronizeHistory: true, files: [["config.toml", "Update"]], fields: [{file:"config.toml", field:"model_provider"}],
};
const verifyOk = {
  ok: true, statusCode: 200, latencyMs: 88, endpointChecked: "https://" + host + "/v1/models",
  requestedUrl: "https://" + host + "/v1/models", finalUrl: "https://" + host + "/v1/models",
  networkReachable: true, responseSchemaValid: true, authEvidence: "valid-model-list",
  modelCount: 3, sampleModels: ["gpt-6.3-astra"], message: "接口连通且模型清单格式有效",
};
const verifyAuthFailed = {
  ok: false, statusCode: 401, latencyMs: 120, endpointChecked: "https://" + host + "/v1/models",
  requestedUrl: "https://" + host + "/v1/models", finalUrl: "https://" + host + "/v1/models",
  networkReachable: true, responseSchemaValid: false, authEvidence: "auth-rejected",
  modelCount: 0, sampleModels: [], message: "接口拒绝鉴权（HTTP 401，耗时 120 ms）：请检查 API Key、分组权限或协议类型。",
};
const preset = {
  id: "local-route", name: "测试线路", group: "国内直连", baseUrl: "https://" + host, model: "test-model",
  sonnetModel:"test-sonnet", opusModel:null, haikuModel:null, subagentModel:null,
};
let root, container, applied;
const byId = id => container.querySelector("#" + id);
const button = label => [...container.querySelectorAll("button")].find(b => b.textContent === label);
async function render(privacyMode = false) {
  await act(async () => root.render(<FlavorProvider><BusyProvider><ConnectionsPage privacyMode={privacyMode} onApplied={applied} /></BusyProvider></FlavorProvider>));
}
async function select(id, value) {
  const trigger = byId(id);
  expect(trigger).toBeTruthy();
  await act(async () => trigger.click());
  const listbox = trigger.closest(".custom-select")?.querySelector('[role="listbox"]');
  expect(listbox).toBeTruthy();
  const option = [...listbox.querySelectorAll('[role="option"]')].find((o) => o.dataset.value === String(value));
  expect(option).toBeTruthy();
  await act(async () => option.click());
}
async function readOptions(id) {
  const trigger = byId(id);
  expect(trigger).toBeTruthy();
  await act(async () => trigger.click());
  const listbox = trigger.closest(".custom-select")?.querySelector('[role="listbox"]');
  const opts = [...(listbox?.querySelectorAll('[role="option"]') ?? [])];
  await act(async () => trigger.click());
  return opts;
}
async function input(id, value) {
  const el = byId(id);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, value);
    el.dispatchEvent(new Event("input", {bubbles:true}));
  });
}
async function click(label) {
  const el = button(label);
  expect(el).toBeTruthy();
  await act(async () => el.click());
}
async function customForm() {
  if (byId("connection-mode")) {
    await select("connection-mode", "provider");
  }
  await input("connection-url", preset.baseUrl);
  await input("connection-model", "test-model");
  await input("connection-api-key", fakeKey);
}

beforeEach(() => {
  vi.resetAllMocks();
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue(community);
  ipc.listConnectionProfiles.mockResolvedValue([]);
  ipc.getConnectionStatus.mockResolvedValue(official);
  ipc.checkAppProcesses.mockResolvedValue({ app: "codex", runningProcesses: [], blocking: false, guidance: "" });
  ipc.stageConnectionProvider.mockResolvedValue(staged);
  ipc.saveConnectionProvider.mockResolvedValue(officialSaved);
  ipc.previewConnectionSwitch.mockResolvedValue(preview);
  ipc.verifyConnectionPreview.mockResolvedValue(verifyOk);
  ipc.confirmConnectionSwitch.mockResolvedValue("Provider");
  ipc.recoverConnectionSwitch.mockResolvedValue("Official");
  ipc.discardConnectionPreview.mockResolvedValue(true);
  applied = vi.fn();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

test("custom save clears the password before the reply, verifies the key, and saves to credential vault without switching", async () => {
  const stageDeferred = Promise.withResolvers();
  const verifyDeferred = Promise.withResolvers();
  ipc.stageConnectionProvider.mockReturnValue(stageDeferred.promise);
  ipc.verifyConnectionPreview.mockReturnValue(verifyDeferred.promise);
  await render();
  // On official slot with no saved provider, 切换配置 is shown disabled and 无损还原 is omitted.
  expect(byId("connection-mode")).toBeNull();
  expect(button("无损还原")).toBeUndefined();
  expect(button("切换配置")?.disabled).toBe(true);
  await customForm();
  expect(byId("connection-api-key").type).toBe("password");
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(button("保存配置").disabled).toBe(false);
  await click("保存配置");
  expect(byId("connection-api-key").value).toBe("");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledWith("codex", expect.objectContaining({
    kind:"provider", baseUrl:preset.baseUrl, model:"test-model", apiKey:fakeKey,
  }));
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await act(async () => stageDeferred.resolve(staged));
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledWith("codex", staged.confirmation);
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(container.innerHTML).not.toContain(staged.confirmation);
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  await act(async () => verifyDeferred.resolve(verifyOk));
  expect(ipc.saveConnectionProvider.mock.calls).toEqual([["codex", staged.confirmation]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(applied).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("密钥验证通过（88 ms）");
  expect(container.textContent).toContain("已保存网关配置到系统凭据库");
  expect(container.textContent).toContain("无需关闭客户端");
  expect(button("切换配置")?.disabled).toBe(false);
  expect(container.innerHTML).not.toContain(fakeKey);
});

test("failed key verification blocks saving and opens a confirmation dialog with cancel and force-save actions", async () => {
  ipc.verifyConnectionPreview.mockResolvedValue(verifyAuthFailed);
  await render();
  await customForm();
  await click("保存配置");
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledWith("codex", staged.confirmation);
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  expect(container.textContent).toContain("接口验证未通过，是否仍要保存？");
  expect(container.textContent).toContain("HTTP 401");
  expect(container.textContent).toContain(host);
  expect(container.innerHTML).not.toContain(staged.confirmation);
  expect(container.innerHTML).not.toContain(fakeKey);

  // Privacy mode hides target host in the warning dialog.
  await render(true);
  expect(container.innerHTML).not.toContain(host);
  expect(container.textContent).toContain("目标主机　已隐藏");
  await render(false);

  // Clicking 返回修改 discards the staged ticket and never writes.
  await click("返回修改");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(staged.confirmation);
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();

  // Clicking 仍然保存 commits the staged ticket once (even when verification threw a network error).
  ipc.verifyConnectionPreview.mockRejectedValueOnce({ code: "timeout", message: fakeKey });
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  expect(container.textContent).toContain("接口连接超时");
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  const forceBtn = button("仍然保存");
  await act(async () => { forceBtn.click(); forceBtn.click(); });
  expect(ipc.saveConnectionProvider.mock.calls).toEqual([["codex", staged.confirmation]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(applied).toHaveBeenCalledTimes(1);
});

test("locked release locks host, hides saved-config list and single-line selector, allows editing model fields, and keeps official slot keyless", async () => {
  ipc.getBuildFlavor.mockResolvedValue({...community, allowCustomEndpoints:false, defaultPresetId:preset.id, presets:[preset]});
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await render();
  await select("connection-client", "claude-code");
  // Custom/locked edition allows a single config and omits the saved-config selector.
  expect(byId("connection-mode")).toBeNull();
  expect(byId("connection-url")).toBeTruthy();
  expect(byId("connection-url").value).toBe(preset.baseUrl);
  expect(byId("connection-url").disabled).toBe(true);
  expect(byId("connection-url").readOnly).toBe(true);
  expect(byId("connection-preset")).toBeNull();
  expect(byId("connection-model").value).toBe(preset.model);
  expect(byId("connection-sonnetModel").value).toBe(preset.sonnetModel);
  await input("connection-model", "custom-claude-model");
  await input("connection-opusModel", "custom-opus-model");
  ipc.verifyConnectionPreview.mockResolvedValueOnce(verifyAuthFailed);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledWith("claude-code", expect.objectContaining({
    kind:"provider", baseUrl:preset.baseUrl, model:"custom-claude-model", sonnetModel:preset.sonnetModel, opusModel:"custom-opus-model", apiKey:fakeKey,
  }));
  await click("返回修改");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(staged.confirmation);
  // On Provider slot, 无损还原 lives on the status bar rather than as a fake dropdown mode.
  expect(button("切换配置")).toBeUndefined();
  await click("无损还原");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("claude-code",{kind:"official"});
});

test("presets filter by client list, show selector only when multiple routes exist, and map Antigravity protocol pair cleanly", async () => {
  const claudePresetA = {
    id: "claude-line-a",
    name: "Claude 国内专线",
    group: "Claude",
    clients: ["claude-desktop", "claude-code"],
    baseUrl: "https://cn.route.example",
    model: "claude-sonnet-5-5",
    sonnetModel: "claude-sonnet-5-5",
    opusModel: "claude-opus-5-5",
    haikuModel: "claude-haiku-5-5",
    subagentModel: "claude-haiku-5-5",
  };
  const claudePresetB = {
    id: "claude-line-b",
    name: "Claude 海外专线",
    group: "Claude",
    clients: ["claude-desktop", "claude-code"],
    baseUrl: "https://global.route.example",
    model: "claude-opus-5-5",
    sonnetModel: "claude-sonnet-5-5",
    opusModel: "claude-opus-5-5",
    haikuModel: "claude-haiku-5-5",
    subagentModel: "claude-haiku-5-5",
  };
  const codexPreset = {
    id: "codex-line",
    name: "Codex 推荐",
    group: "Codex",
    clients: ["codex"],
    baseUrl: "https://route.example/v1",
    model: "gpt-6.2-sol",
    sonnetModel: null,
    opusModel: null,
    haikuModel: null,
    subagentModel: null,
  };
  const agOpenAiPreset = {
    id: "ag-openai",
    name: "OpenAI 兼容",
    group: "Antigravity",
    clients: ["antigravity"],
    baseUrl: "https://route.example/v1",
    model: "gpt-6.2-sol",
    wireProtocol: "openai",
    sonnetModel: null,
    opusModel: null,
    haikuModel: null,
    subagentModel: null,
  };
  const agGenaiPreset = {
    id: "ag-gemini",
    name: "Gemini 原生",
    group: "Antigravity",
    clients: ["antigravity"],
    baseUrl: "https://route.example",
    model: "gemini-4-carbon",
    wireProtocol: "genai",
    sonnetModel: null,
    opusModel: null,
    haikuModel: null,
    subagentModel: null,
  };
  ipc.getBuildFlavor.mockResolvedValue({
    ...community,
    allowCustomEndpoints: false,
    defaultPresetId: "claude-line-a",
    presets: [claudePresetA, claudePresetB, codexPreset, agOpenAiPreset, agGenaiPreset],
  });
  ipc.getConnectionStatus.mockResolvedValue(official);
  await render();

  // Default client is codex -> single Codex preset hides 服务商线路, locks HTTPS 接口地址 read-only, and pre-fills editable 默认模型
  expect(byId("connection-preset")).toBeNull();
  expect(byId("connection-url").value).toBe("https://route.example/v1");
  expect(byId("connection-url").disabled).toBe(true);
  expect(byId("connection-url").readOnly).toBe(true);
  expect(byId("connection-model").value).toBe("gpt-6.2-sol");

  // Switch to claude-desktop -> 2 Claude presets keep 服务商线路 visible and update editable model + locked URL on switch
  await select("connection-client", "claude-desktop");
  expect((await readOptions("connection-preset")).map((o) => o.dataset.value)).toEqual(["claude-line-a", "claude-line-b"]);
  expect(byId("connection-preset").textContent.trim()).toBe("Claude 国内专线");
  expect(byId("connection-url").value).toBe("https://cn.route.example");
  expect(byId("connection-url").disabled).toBe(true);
  expect(byId("connection-model").value).toBe("claude-sonnet-5-5");
  await select("connection-preset", "claude-line-b");
  expect(byId("connection-url").value).toBe("https://global.route.example");
  expect(byId("connection-model").value).toBe("claude-opus-5-5");

  // Switch to antigravity -> OpenAI/GenAI pair hides 服务商线路 and exposes 接入协议 switcher directly with locked URL
  await select("connection-client", "antigravity");
  expect(byId("connection-preset")).toBeNull();
  expect(byId("connection-url").value).toBe("https://route.example/v1");
  expect(byId("connection-url").disabled).toBe(true);
  expect(byId("connection-protocol").dataset.value).toBe("openai");
  expect(byId("connection-model").value).toBe("gpt-6.2-sol");
  await select("connection-protocol", "genai");
  expect(byId("connection-protocol").dataset.value).toBe("genai");
  expect(byId("connection-url").value).toBe("https://route.example");
  expect(byId("connection-url").disabled).toBe(true);
  expect(byId("connection-model").value).toBe("gemini-4-carbon");
  await input("connection-model", "gemini-4-pro");
  ipc.verifyConnectionPreview.mockResolvedValueOnce(verifyAuthFailed);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenLastCalledWith(
    "antigravity",
    expect.objectContaining({
      kind: "provider",
      baseUrl: "https://route.example",
      model: "gemini-4-pro",
      wireProtocol: "genai",
      apiKey: fakeKey,
    }),
  );
  await click("返回修改");
});

test("empty locked release and a failed policy read both permit official with an unrecognized local slot", async () => {
  ipc.getBuildFlavor.mockRejectedValueOnce(new Error(fakeKey)).mockResolvedValue({...community, allowCustomEndpoints:false});
  ipc.getConnectionStatus.mockResolvedValue({slot:null,hasSavedProvider:false,recoveryPending:false});
  await render();
  expect(container.textContent).toContain("外部配置未识别");
  expect(byId("connection-mode")).toBeNull();
  expect(button("无损还原").disabled).toBe(false);
  expect(container.innerHTML).not.toContain(fakeKey);
  await click("重新读取线路");
  expect(button("无损还原").disabled).toBe(false);
  await select("connection-client","claude-desktop");
  await click("无损还原");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("claude-desktop",{kind:"official"});
});

test("restarts discover a pending switch, retain a safe actionable recovery error, and refresh the recovered slot", async () => {
  ipc.getConnectionStatus.mockResolvedValue(pending);
  ipc.getBuildFlavor.mockResolvedValue({...community,allowCustomEndpoints:false});
  ipc.recoverConnectionSwitch.mockRejectedValueOnce({code:"process_running",message:fakeKey}).mockResolvedValue("Official");
  await render();
  expect(byId("connection-mode")).toBeNull();
  await click("恢复未完成的切换");
  expect(container.querySelector('[role="alert"]').textContent).toContain("退出目标客户端");
  expect(container.innerHTML).not.toContain(fakeKey);
  ipc.getConnectionStatus.mockResolvedValue({...official, hasSavedProvider:true});
  await click("恢复未完成的切换");
  expect(ipc.recoverConnectionSwitch.mock.calls).toEqual([["codex"],["codex"]]);
  expect(applied).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("恢复完成");
  expect(container.textContent).toContain("原有配置");
  expect(button("无损还原")).toBeUndefined();
  expect(button("切换配置")?.disabled).toBe(false);
  expect(container.querySelector('[role="alert"]')).toBeNull();
});

test("switching clients or editing a route disposes stale native previews even when the reply arrives later", async () => {
  const old = Promise.withResolvers();
  ipc.stageConnectionProvider.mockReturnValueOnce(old.promise);
  await render();
  // On official slot with no saved provider, 切换配置 is shown disabled and 无损还原 is omitted.
  expect(byId("connection-mode")).toBeNull();
  expect(button("无损还原")).toBeUndefined();
  expect(button("切换配置")?.disabled).toBe(true);
  await customForm();
  await click("保存配置");
  await select("connection-client","claude-desktop");
  await act(async () => old.resolve({...staged,confirmation:"stale-ticket"}));
  expect(ipc.verifyConnectionPreview).not.toHaveBeenCalled();
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith("stale-ticket");
  ipc.verifyConnectionPreview.mockResolvedValueOnce(verifyAuthFailed);
  await customForm();
  await click("保存配置");
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  await input("connection-model","different");
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(staged.confirmation);
  await input("connection-api-key",fakeKey);
  await input("connection-url","https://another.fixture.test");
  expect(byId("connection-api-key").value).toBe("");
  expect(button("保存配置").disabled).toBe(true);
});

test("an abandoned tab discards its outstanding preview and ignores a stale async status reply", async () => {
  const stale = Promise.withResolvers();
  ipc.getConnectionStatus.mockReturnValueOnce(stale.promise).mockResolvedValue(provider);
  await render();
  await select("connection-client","claude-code");
  await act(async () => stale.resolve(pending));
  expect(container.textContent).toContain("网关配置");
  expect(button("恢复未完成的切换")).toBeUndefined();
  await click("无损还原");
  await act(async () => root.render(null));
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
});

test("failed stage and expired save confirmation never expose raw transport details or retain a reusable ticket", async () => {
  ipc.stageConnectionProvider.mockRejectedValueOnce(new Error(fakeKey)).mockResolvedValue(staged);
  ipc.saveConnectionProvider.mockRejectedValue(JSON.stringify({code:"precondition_failed",message:fakeKey}));
  await render();
  // On official slot with no saved provider, 切换配置 is shown disabled and 无损还原 is omitted.
  expect(byId("connection-mode")).toBeNull();
  expect(button("无损还原")).toBeUndefined();
  expect(button("切换配置")?.disabled).toBe(true);
  await customForm();
  await click("保存配置");
  expect(container.querySelector('[role="alert"]')).toBeTruthy();
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(byId("connection-api-key").value).toBe("");
  await input("connection-api-key",fakeKey);
  await click("保存配置");
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(container.querySelector('[role="alert"]').textContent).toContain("请核对服务商授权");
  expect(ipc.saveConnectionProvider).toHaveBeenCalledTimes(1);
  expect(applied).not.toHaveBeenCalled();
});

test("a write finishing after navigation refreshes the remounted view and publishes its audit refresh once", async () => {
  const committed = Promise.withResolvers();
  ipc.saveConnectionProvider.mockReturnValue(committed.promise);
  await render();
  await customForm();
  await click("保存配置");
  await act(async () => root.render(null));
  await render();
  expect(container.textContent).toContain("原有配置");
  expect(button("切换配置")?.disabled).toBe(true);
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  await act(async () => committed.resolve(officialSaved));
  expect(button("切换配置")?.disabled).toBe(false);
  expect(applied).toHaveBeenCalledTimes(1);
});

test("browser-only preview points to the desktop app without invoking native state or collecting a credential", async () => {
  ipc.isTauriRuntime.mockReturnValue(false);
  await render();
  expect(container.textContent).toContain("桌面应用");
  expect(ipc.getBuildFlavor).not.toHaveBeenCalled();
  expect(ipc.getConnectionStatus).not.toHaveBeenCalled();
  expect(container.querySelector("input")).toBeNull();
  expect(container.querySelector("button")).toBeNull();
});

test("privacy mode hides all custom endpoint and model values, including closed role details and preset summaries", async () => {
  ipc.getBuildFlavor.mockResolvedValue({...community, presets:[preset]});
  await render();
  await select("connection-client","claude-code");
  await customForm();
  await input("connection-sonnetModel","private-role-name");
  await render(true);
  for (const id of ["connection-url","connection-model","connection-sonnetModel","connection-opusModel","connection-haikuModel","connection-subagentModel"]) {
    expect(byId(id).value).toBe("");
    expect(byId(id).disabled).toBe(true);
  }
  for (const hidden of [fakeKey,host,"private-role-name","test-model"]) expect(container.innerHTML).not.toContain(hidden);
  await select("connection-preset",preset.id);
  expect(container.textContent).toContain("隐私模式已隐藏模型配置");
  expect(container.innerHTML).not.toContain("test-sonnet");
});

test("pasted URL credentials and recognized keys are cleared; matching an opaque secret to a public field stops preview", async () => {
  await render();
  for (const value of [
    "https://user:" + fakeKey + "@" + host, "https://" + host + "?key=" + fakeKey,
    "https://" + host + "#" + fakeKey, fakeKey,
  ]) {
    await input("connection-url",value);
    expect(byId("connection-url").value).toBe("");
    expect(container.innerHTML).not.toContain(fakeKey);
  }
  const recognizable = "sk-test-placeholder-only";
  await input("connection-model",recognizable);
  expect(byId("connection-model").value).toBe("");
  expect(container.innerHTML).not.toContain(recognizable);
  await input("connection-url",preset.baseUrl);
  await input("connection-model",fakeKey);
  await input("connection-api-key",fakeKey);
  await click("保存配置");
  expect(ipc.stageConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.verifyConnectionPreview).not.toHaveBeenCalled();
  expect(byId("connection-api-key").value).toBe("");
  expect(byId("connection-model").value).toBe("");
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(button("保存配置").disabled).toBe(true);
});

test("an authorized return from a pending locked switch previews official regardless of the last selected route", async () => {
  ipc.getBuildFlavor.mockResolvedValue({...community, allowCustomEndpoints:false});
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await render();
  ipc.getConnectionStatus.mockResolvedValue({...pending,canReturnOfficial:true});
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(button("预览还原配置")).toBeTruthy();
  ipc.previewConnectionSwitch.mockResolvedValue({...preview, from:"Provider",to:"Official",providerHost:null});
  await click("预览还原配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("codex",{kind:"official"});
  expect(ipc.recoverConnectionSwitch).not.toHaveBeenCalled();
  expect(container.textContent).toContain("网关配置 → 原有配置");
  await click("取消预览");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  await click("预览还原配置");
  ipc.confirmConnectionSwitch.mockResolvedValue("Official");
  ipc.getConnectionStatus.mockResolvedValue({...official,hasSavedProvider:true});
  await click("确认还原");
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledWith("codex",preview.confirmation);
  expect(button("预览还原配置")).toBeUndefined();
  expect(container.textContent).toContain("已还原连接配置");
});

test("Antigravity client supports OpenAI and GenAI wire protocols without Claude role fields", async () => {
  const agStaged = {
    confirmation: "ag-preview-ticket",
    providerHost: host,
  };
  ipc.stageConnectionProvider.mockResolvedValue(agStaged);
  await render();
  await select("connection-client", "antigravity");
  expect(byId("connection-protocol")).toBeTruthy();
  expect(byId("connection-sonnetModel")).toBeNull();
  expect((await readOptions("connection-protocol")).map((o) => o.dataset.value)).toEqual(["openai", "genai"]);
  await select("connection-protocol", "genai");
  await input("connection-url", preset.baseUrl);
  await input("connection-model", "gemini-4-carbon");
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledWith(
    "antigravity",
    expect.objectContaining({
      kind: "provider",
      baseUrl: preset.baseUrl,
      model: "gemini-4-carbon",
      apiKey: fakeKey,
      wireProtocol: "genai",
    }),
  );
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledWith("antigravity", agStaged.confirmation);
  expect(ipc.saveConnectionProvider).toHaveBeenCalledWith("antigravity", agStaged.confirmation);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("Claude Desktop companion sync verifies, cancels via dialog on failure, saves both targets, and degrades gracefully on companion stage failure", async () => {
  const desktopStaged = {
    confirmation: "desktop-ticket",
    providerHost: host,
  };
  const codeStaged = {
    confirmation: "code-ticket",
    providerHost: host,
  };
  ipc.stageConnectionProvider.mockImplementation(async (target) =>
    target === "claude-desktop" ? desktopStaged : codeStaged,
  );
  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <ConnectionsPage
            embedded
            privacyMode={false}
            allowedClients={["claude-desktop", "claude-code"]}
            syncTarget="claude-code"
            onApplied={applied}
          />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );
  const syncBox = byId("connection-sync-companion");
  expect(syncBox).toBeTruthy();
  expect(syncBox.checked).toBe(true);

  // When verification fails, dialog shows and cancelling discards BOTH tickets.
  ipc.verifyConnectionPreview.mockResolvedValueOnce(verifyAuthFailed);
  await input("connection-url", preset.baseUrl);
  await input("connection-model", "claude-sonnet-5-5");
  await input("connection-api-key", fakeKey);
  await click("保存配置");

  expect(byId("connection-api-key").value).toBe("");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledTimes(2);
  expect(ipc.stageConnectionProvider).toHaveBeenNthCalledWith(
    1,
    "claude-desktop",
    expect.objectContaining({ kind: "provider", baseUrl: preset.baseUrl, model: "claude-sonnet-5-5", apiKey: fakeKey }),
  );
  expect(ipc.stageConnectionProvider).toHaveBeenNthCalledWith(
    2,
    "claude-code",
    expect.objectContaining({ kind: "provider", baseUrl: preset.baseUrl, model: "claude-sonnet-5-5", apiKey: fakeKey }),
  );
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(container.innerHTML).not.toContain("desktop-ticket");
  expect(container.innerHTML).not.toContain("code-ticket");

  await click("返回修改");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith("desktop-ticket");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith("code-ticket");

  // When verification succeeds, one-click save persists BOTH targets immediately without closing client.
  ipc.verifyConnectionPreview.mockResolvedValue(verifyOk);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.saveConnectionProvider.mock.calls).toEqual([
    ["claude-desktop", "desktop-ticket"],
    ["claude-code", "code-ticket"],
  ]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.textContent).toContain("已保存 Claude Desktop与 Claude Code 的网关配置到系统凭据库");

  // If Claude Code staging fails, Claude Desktop still verifies and saves with a clear warning.
  ipc.stageConnectionProvider.mockImplementation(async (target) => {
    if (target === "claude-code") throw { code: "precondition_failed", message: "conflict" };
    return desktopStaged;
  });
  ipc.saveConnectionProvider.mockClear();
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.saveConnectionProvider.mock.calls).toEqual([["claude-desktop", "desktop-ticket"]]);
  expect(container.textContent).toContain("Claude Code 预检未通过");

  // Unchecking companion sync targets only Claude Desktop.
  ipc.stageConnectionProvider.mockClear();
  ipc.stageConnectionProvider.mockResolvedValue(desktopStaged);
  await act(async () => byId("connection-sync-companion").click());
  expect(byId("connection-sync-companion").checked).toBe(false);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledTimes(1);
  expect(ipc.stageConnectionProvider).toHaveBeenCalledWith("claude-desktop", expect.any(Object));
});

test("status bar route toggle adapts between 切换配置, 应用新配置, and 无损还原 based on active slot", async () => {
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  await render();
  expect(button("无损还原")).toBeUndefined();
  expect(button("切换配置")?.disabled).toBe(false);

  // Clicking 切换配置 with a saved route and empty form previews the saved provider route.
  await click("切换配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("codex", { kind: "savedProvider" });
  await click("取消预览");

  // Filling a fresh provider config makes 切换配置 validate & commit that direct provider config.
  await customForm();
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await click("切换配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith(
    "codex",
    expect.objectContaining({ kind: "provider", baseUrl: preset.baseUrl, model: "test-model", apiKey: fakeKey }),
  );
  expect(ipc.confirmConnectionSwitch).toHaveBeenLastCalledWith("codex", preview.confirmation);

  // Once switched to Provider slot, the toggle flips to 无损还原.
  expect(button("切换配置")).toBeUndefined();
  expect(button("应用新配置")).toBeUndefined();
  expect(button("无损还原")?.disabled).toBe(false);

  // Saving a new provider config while already on Provider stages it and surfaces 应用新配置.
  ipc.saveConnectionProvider.mockResolvedValueOnce(providerStaged);
  ipc.getConnectionStatus.mockResolvedValue(providerStaged);
  await customForm();
  await click("保存配置");
  expect(button("应用新配置")?.disabled).toBe(false);
  await click("应用新配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("codex", { kind: "savedProvider" });
  await click("取消预览");

  await click("无损还原");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("codex", { kind: "official" });
});

test("integrated 安装配置插件 option defaults checked, runs on save, and supports independent install/remove", async () => {
  const onInstall = vi.fn().mockResolvedValue(true);
  const onRemove = vi.fn().mockResolvedValue(true);
  const renderWithPlugin = async (pluginOverrides = {}) => {
    await act(async () =>
      root.render(
        <FlavorProvider>
          <BusyProvider>
            <ConnectionsPage
              privacyMode={false}
              onApplied={applied}
              resolvePlugin={() => ({
                available: true,
                supported: true,
                installed: false,
                busyKey: "codex:AccountSidebar",
                onInstall,
                onRemove,
                ...pluginOverrides,
              })}
            />
          </BusyProvider>
        </FlavorProvider>,
      ),
    );
  };

  await renderWithPlugin();
  expect(byId("connection-install-plugin").closest(".connection-toolbar-left")).not.toBeNull();
  expect(byId("connection-install-plugin")?.checked).toBe(true);
  const menu = container.querySelector('.connection-status-actions > :last-child > [aria-label="配置插件管理"]');
  expect(menu.getAttribute("aria-expanded")).toBe("false");
  expect(button("插件安装")).toBeUndefined();
  await act(async () => menu.click());
  expect(button("插件安装").disabled).toBe(false);
  expect(button("插件更新").disabled).toBe(true);
  expect(button("插件卸载").disabled).toBe(true);

  // Independent install works without entering an API key.
  await click("插件安装");
  expect(menu.getAttribute("aria-expanded")).toBe("false");
  expect(onInstall).toHaveBeenCalledTimes(1);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();

  // Saving config while checked automatically triggers plugin installation once when app is closed.
  onInstall.mockClear();
  ipc.checkAppProcesses.mockResolvedValueOnce({ app: "codex", runningProcesses: [], blocking: false, guidance: "" });
  await customForm();
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  await click("保存配置");
  expect(ipc.saveConnectionProvider).toHaveBeenCalledTimes(1);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(onInstall).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("并已安装配置插件");

  // Saving config while the target client is running skips plugin install without prompting to close.
  onInstall.mockClear();
  ipc.checkAppProcesses.mockResolvedValueOnce({ app: "codex", runningProcesses: ["Codex.exe"], blocking: true, guidance: "" });
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(onInstall).not.toHaveBeenCalled();
  expect(container.textContent).toContain("客户端运行中，已跳过插件安装");

  // Unchecking 安装配置插件 skips plugin install on save.
  onInstall.mockClear();
  await act(async () => byId("connection-install-plugin").click());
  expect(byId("connection-install-plugin").checked).toBe(false);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(onInstall).not.toHaveBeenCalled();

  // Updating an installed plugin must not remove it or switch the route.
  await renderWithPlugin({ installed: true });
  expect(container.textContent).toContain("已安装");
  expect(button("移除")).toBeUndefined();
  await act(async () => menu.click());
  expect(button("插件安装").disabled).toBe(true);
  expect(button("插件更新").disabled).toBe(false);
  expect(button("插件卸载").disabled).toBe(false);
  const updating = Promise.withResolvers();
  onInstall.mockReturnValueOnce(updating.promise);
  await click("插件更新");
  expect(menu.disabled).toBe(true);
  expect(onInstall).toHaveBeenCalledTimes(1);
  expect(onRemove).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await act(async () => updating.resolve(true));
  await act(async () => menu.click());
  await click("插件卸载");
  expect(onRemove).toHaveBeenCalledTimes(1);
});

test("applying a selected profile while on a gateway never substitutes a different staged route", async () => {
  ipc.getConnectionStatus.mockResolvedValue(providerStaged);
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "profile-two", name: "Secondary",
    profile: { base_url: preset.baseUrl, model: "other-model" } }]);
  await render();
  await input("connection-profile-name", "sk-abcdefghij0123456789");
  expect(byId("connection-profile-name").value).toBe("");
  await select("connection-mode", "profile-two");
  await click("切换配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("codex", expect.objectContaining({
    profileId: "profile-two", apiKey: "", model: "other-model",
  }));
});

test.each([true, false])("saved profile round trip, custom endpoints %s", async (custom) => {
  ipc.getBuildFlavor.mockResolvedValue(custom ? community : {
    ...community, allowCustomEndpoints: false, defaultPresetId: preset.id, presets: [preset],
  });
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "profile-one", name: "Primary", keyHint: "sk-aaaa...bbbb",
    profile: { base_url: preset.baseUrl, model: "saved-model" } }]);
  await render();
  expect(byId("connection-mode").textContent).toContain("新建");
  await select("connection-mode", "profile-one");
  expect(byId("connection-model").value).toBe("saved-model");
  expect(byId("connection-api-key").value).toBe("");
  await input("connection-model", "changed");
  await input("connection-profile-name", "Renamed");
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledWith("codex", expect.objectContaining({
    profileId: "profile-one", profileName: "Renamed", apiKey: "", model: "changed",
  }));
  if (custom) {
    await input("connection-url", "https://other.fixture.test");
    expect(button("保存配置").disabled).toBe(true);
  }
  expect(button("保存配置").nextElementSibling).toBe(button("删除配置"));
  await click("删除配置");
  expect(ipc.deleteConnectionProfile).not.toHaveBeenCalled();
  await click("确认从列表删除");
  expect(ipc.deleteConnectionProfile).toHaveBeenCalledWith("codex", "profile-one");
  expect(byId("connection-mode")).toBeNull();
});

test("community saved-config list sits before 切换配置, key field shows masked sk- hint, and onNotify routes verification toasts", async () => {
  const onNotify = vi.fn();
  const savedWithHint = { ...officialSaved, savedKeyHint: "sk-abcd...wxyz" };
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "profile-one", name: "Private name", keyHint: savedWithHint.savedKeyHint,
    profile: { base_url: preset.baseUrl, model: preset.model } }]);
  ipc.getConnectionStatus.mockResolvedValue(savedWithHint);
  ipc.saveConnectionProvider.mockResolvedValue(savedWithHint);
  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <ConnectionsPage privacyMode={false} onApplied={applied} onNotify={onNotify} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  // Community edition renders #connection-mode in the top-right status actions before 切换配置.
  const actionsBar = container.querySelector(".connection-status-actions");
  const modeSelect = byId("connection-mode");
  const switchBtn = button("切换配置");
  expect(actionsBar?.contains(modeSelect)).toBe(true);
  expect(modeSelect.compareDocumentPosition(switchBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

  expect(modeSelect.textContent).toContain("新建");
  expect(container.querySelector('[data-testid="saved-key-hint"]')).toBeNull();
  await select("connection-mode", "profile-one");
  expect(byId("connection-profile-name").value).toBe("Private name");
  // Saved key hint renders inside the input box (not as dim placeholder) with eye toggle and hides in privacy mode.
  expect(byId("connection-api-key").placeholder).toBe("");
  expect(container.querySelector('[data-testid="saved-key-hint"]')?.textContent).toBe("sk-abcd...wxyz");
  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <ConnectionsPage privacyMode={true} onApplied={applied} onNotify={onNotify} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );
  expect(container.querySelector('[data-testid="saved-key-hint"]')?.textContent).toBe("••••••••••••");
  expect(container.innerHTML).not.toContain("sk-abcd...wxyz");
  expect(container.innerHTML).not.toContain("Private name");

  // Re-render non-private and verify saving routes verification feedback through onNotify without an inline banner.
  // Also verify parent re-renders with a new onNotify callback do NOT wipe a pending verify ticket or hang 仍然保存.
  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <ConnectionsPage privacyMode={false} onApplied={applied} onNotify={(n) => onNotify(n)} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );
  ipc.verifyConnectionPreview.mockResolvedValueOnce(verifyAuthFailed);
  await customForm();
  await click("保存配置");
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  // Simulate parent re-rendering with fresh callback while dialog is open
  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <ConnectionsPage privacyMode={false} onApplied={applied} onNotify={(n) => onNotify(n)} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );
  await click("仍然保存");
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(ipc.saveConnectionProvider).toHaveBeenCalledTimes(1);
  expect(onNotify).toHaveBeenCalledWith(
    expect.objectContaining({
      client: "codex",
      text: expect.stringContaining("已保存网关配置到系统凭据库"),
    }),
  );
  expect(container.querySelector(".banner")).toBeNull();
});

test.each(["antigravity", "claude-desktop", "codex"])("switching %s prompts before closing, preserves selection on cancel and resumes after exit", async client => {
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "one", name: "Selected", profile: { base_url: preset.baseUrl, model: preset.model } }]);
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  const target = client === "claude-desktop" ? "claude" : client;
  const running = { runningProcesses: [target + ".exe"], blocking: true };
  ipc.checkAppProcesses.mockResolvedValue(running);
  ipc.closeAppProcesses.mockImplementation(async () => {
    ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: target === "claude" ? ["cowork-svc.exe"] : [], blocking: false });
  });
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient={client} privacyMode={false} />
  </BusyProvider></FlavorProvider>));
  await select("connection-mode", "one");
  await click("切换配置");
  expect(container.querySelector('[role="alertdialog"]').textContent).toContain(target + ".exe");
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  await click("取消");
  expect(byId("connection-mode").textContent).toContain("Selected");
  await click("切换配置");
  await click("关闭并继续");
  expect(ipc.closeAppProcesses).toHaveBeenCalledWith(target, null);
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith(client, expect.objectContaining({profileId: "one", apiKey: ""}));
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
});

test("a process started during verification needs a new ticket and an explicit confirmation", async () => {
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "one", name: "Saved", profile: { base_url: preset.baseUrl, model: preset.model } }]);
  ipc.confirmConnectionSwitch.mockRejectedValueOnce({code:"process_running"});
  await render();
  await select("connection-mode", "one");
  await click("切换配置");
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  ipc.previewConnectionSwitch.mockResolvedValue({...preview,confirmation:"new-ticket"});
  await click("关闭并继续");
  expect(ipc.confirmConnectionSwitch).toHaveBeenLastCalledWith("codex","new-ticket");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledTimes(2);
});

test("a changed local configuration retains the selected profile and reports a conflict", async () => {
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "one", name: "Saved", profile: { base_url: preset.baseUrl, model: preset.model } }]);
  ipc.previewConnectionSwitch.mockRejectedValue({code:"precondition_failed",message:"配置在预览后发生变化，请重新预览或核对未决切换。"});
  await render();
  await select("connection-mode", "one");
  await click("切换配置");
  expect(byId("connection-mode").textContent).toContain("Saved");
  expect(container.textContent).toContain("本地配置与上次记录不一致");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("saved changes to the live profile apply beside Save, independently of switching", async () => {
  const live = { id: "live", name: "Live", isActive: true,
    profile: { base_url: preset.baseUrl, model: "old-model" } };
  ipc.getConnectionStatus.mockResolvedValue(provider);
  ipc.listConnectionProfiles.mockResolvedValue([live]);
  await render();
  await select("connection-mode", "live");
  expect(button("切换配置")).toBeUndefined();
  expect(button("无损还原")).toBeTruthy();
  expect(button("应用修改")).toBeUndefined();
  await input("connection-model", "updated-model");
  expect(button("应用修改")).toBeUndefined();
  expect(button("切换配置")).toBeUndefined();
  ipc.saveConnectionProvider.mockResolvedValue(providerStaged);
  ipc.getConnectionStatus.mockResolvedValue(providerStaged);
  ipc.listConnectionProfiles.mockResolvedValue([{ ...live, isActive: false, hasPendingChanges: true,
    profile: { ...live.profile, model: "updated-model" } }]);
  await click("保存配置");
  expect(button("切换配置")).toBeUndefined();
  expect(button("应用修改")?.disabled).toBe(false);
  expect(button("保存配置").nextElementSibling).toBe(button("应用修改"));
  expect(button("应用修改").nextElementSibling).toBe(button("删除配置"));
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await input("connection-model", "unsaved");
  expect(button("应用修改").disabled).toBe(true);
  await input("connection-model", "updated-model");
  ipc.listConnectionProfiles.mockResolvedValue([{ ...live, profile: { ...live.profile, model: "updated-model" } }]);
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await click("应用修改");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("codex", expect.objectContaining({
    profileId: "live", model: "updated-model", apiKey: "",
  }));
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
  expect(button("应用修改")).toBeUndefined();
});

test("gateway indicator follows the live desktop route, independent of the edited profile", async () => {
  const entries = ["Live profile", "Other profile"].map((name,index) => ({
    id: "test-" + index, name, isActive: index === 0, profile: { base_url: preset.baseUrl, model: "model-" + index },
  }));
  ipc.getConnectionStatus.mockResolvedValue({...provider,hasStagedProvider:true,activeModel:"model-0"});
  ipc.listConnectionProfiles.mockResolvedValue(entries);
  const panel = privacy => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="claude-desktop" privacyMode={privacy} />
  </BusyProvider></FlavorProvider>));
  await panel(false);
  expect(container.querySelector(".connection-toolbar .status-badge").textContent).toBe("网关配置");
  expect(byId("connection-mode").textContent).toContain("新建");
  expect(button("应用新配置")).toBeTruthy();
  await select("connection-mode","test-0");
  expect(button("切换配置")).toBeUndefined();
  expect(button("应用新配置")).toBeUndefined();
  expect(button("无损还原")).toBeTruthy();
  await select("connection-mode","test-1");
  expect(button("切换配置")).toBeTruthy();
  expect(container.querySelector(".connection-applied").textContent).toContain("生效中 · Live profile");
  expect(byId("connection-profile-name").value).toBe("Other profile");
  const rows = await readOptions("connection-mode");
  expect(rows.filter(row => row.textContent.includes("生效中")).map(row => row.dataset.value)).toEqual(["test-0"]);
  await panel(true);
  expect(container.innerHTML).not.toContain("Live profile");
  await panel(false);
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  await act(async () => { window.dispatchEvent(new Event("focus")); });
  expect(container.querySelector(".connection-toolbar .status-badge").textContent).toBe("原有配置");
  expect(container.querySelector(".connection-applied")).toBeNull();
  expect(button("无损还原")).toBeUndefined();
  expect(button("切换配置")).toBeTruthy();
  expect(byId("connection-profile-name").value).toBe("Other profile");
});

test.each(["closed","running","restarted","history"])("Claude official return handles %s without redundant confirmation", async scenario => {
  ipc.getConnectionStatus.mockResolvedValue(provider);
  const plan = { ...preview, from:"Provider", to:"Official", providerHost:null, synchronizeHistory:scenario === "history" };
  ipc.previewConnectionSwitch.mockResolvedValueOnce(plan).mockResolvedValue({...plan,confirmation:"new-ticket"});
  if (scenario === "running") ipc.checkAppProcesses.mockResolvedValue({runningProcesses:["Claude.exe"],blocking:true});
  if (scenario === "restarted") ipc.confirmConnectionSwitch.mockRejectedValueOnce({code:"process_running"});
  ipc.closeAppProcesses.mockImplementation(async () => {
    ipc.checkAppProcesses.mockResolvedValue({runningProcesses:[],blocking:false});
  });
  ipc.confirmConnectionSwitch.mockImplementation(async () => {
    ipc.getConnectionStatus.mockResolvedValue(officialSaved);
    return "Official";
  });
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="claude-desktop" privacyMode={false} />
  </BusyProvider></FlavorProvider>));
  await click("无损还原");
  if (scenario === "running") {
    await click("取消");
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    await click("无损还原");
  }
  if (scenario === "running" || scenario === "restarted") await click("关闭并继续");
  if (scenario === "history") {
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    await click("确认还原");
  }
  expect(ipc.confirmConnectionSwitch).toHaveBeenLastCalledWith("claude-desktop",scenario === "restarted" ? "new-ticket" : plan.confirmation);
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(scenario === "restarted" ? 2 : 1);
  expect(button("确认还原")).toBeUndefined();
  expect(container.querySelector(".connection-toolbar .status-badge").textContent).toBe("原有配置");
});

test("balance is an explicit query for the active saved profile and clears on blur or privacy", async () => {
  ipc.getBuildFlavor.mockResolvedValue({...community,flavorId:"custom",clientPortal:{balanceEnabled:true,clients:{claude:true}}});
  ipc.getConnectionStatus.mockResolvedValue(provider);
  ipc.listConnectionProfiles.mockResolvedValue([{id:"live",name:"Active",isActive:true,profile:{base_url:preset.baseUrl,model:"fixture"}}]);
  const panel = privacy => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="claude-desktop" privacyMode={privacy} />
  </BusyProvider></FlavorProvider>));
  await panel(false);
  expect(ipc.queryProfileBalance).not.toHaveBeenCalled();
  ipc.queryProfileBalance.mockResolvedValue(0);
  await click("查余额");
  expect(ipc.queryProfileBalance).toHaveBeenCalledWith("claude","live");
  expect(container.textContent).toContain("余额 ¥0.00");
  await act(async () => {window.dispatchEvent(new Event("blur"));});
  expect(container.textContent).not.toContain("¥0.00");
  let finish;
  ipc.queryProfileBalance.mockImplementationOnce(()=>new Promise(resolve=>{finish=resolve;}));
  await click("查余额");
  await panel(true);
  await act(async () => {finish(123.45);});
  await panel(false);
  expect(container.textContent).not.toContain("123.45");
  expect(button("查余额")).toBeTruthy();
});
