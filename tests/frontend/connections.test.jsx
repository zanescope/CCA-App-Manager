import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { flavorId as defaultFlavorId } from "../../compatibility/policy.json";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import * as ipc from "../../src/shared/ipc";
import { ConnectionsPage } from "../../src/features/connections/ConnectionsPage";
import { useAutoInstallPlugin } from "../../src/features/connections/configPlugin";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { BusyProvider } from "../../src/shared/BusyButton";

vi.mock("../../src/shared/ipc");
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: vi.fn() }));
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const fakeKey = "synthetic-private-value-119907";
const host = "api.fixture.test";
const defaultBuild = {
  schemaVersion: 2, flavorId: defaultFlavorId, allowCustomEndpoints: true,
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
const moreMenu = () => container.querySelector('.connection-status-actions [aria-label="更多配置操作"][aria-haspopup="menu"]');
async function restoreFromMenu() {
  expect(button("无损还原")).toBeUndefined();
  const trigger = moreMenu();
  expect(trigger?.disabled).toBe(false);
  await act(async () => trigger.click());
  const restore = button("无损还原");
  expect(restore?.getAttribute("role")).toBe("menuitem");
  expect(restore.disabled).toBe(false);
  await click("无损还原");
  expect(button("无损还原")).toBeUndefined();
}
function expectSwitchDisabled(disabled) {
  const switches = [...container.querySelectorAll("button")].filter(b => b.textContent === "应用配置");
  expect(switches).toHaveLength(1);
  expect(switches[0].closest(".connection-status-actions")).not.toBeNull();
  expect(switches[0].disabled).toBe(disabled);
  expect(button("应用修改")).toBeUndefined();
  expect(button("应用新配置")).toBeUndefined();
}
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
  ipc.getCcSwitchImportEnabled.mockResolvedValue(false);
  ipc.getBuildFlavor.mockResolvedValue(defaultBuild);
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
  window.localStorage.removeItem("cca.ui.autoInstallPlugin.codex");
});

test("only macOS Claude Desktop explains the separate Code histories before switching", async () => {
  for (const [os, client, expected] of [
    ["macos", "claude-desktop", true],
    ["macos", "claude-code", false],
    ["windows", "claude-desktop", false],
  ]) {
    await act(async () => root.render(<FlavorProvider><BusyProvider>
      <ConnectionsPage key={os + client} privacyMode={false} os={os} lockedClient={client} />
    </BusyProvider></FlavorProvider>));
    expect(container.textContent.includes("各自保留 Code 会话历史，不会自动同步")).toBe(expected);
  }
});

test("Claude desktop asks for a masked account and organization before applying a verified route", async () => {
  const bucket = (token, label, sessions) => ({ token, label, sessions, lastActivityMs: 1700000000000 });
  const sessions = {
    source: [bucket("a".repeat(64), "…AAAA / …BBBB", 1)],
    target: [bucket("b".repeat(64), "…CCCC / …DDDD", 2), bucket("c".repeat(64), "…EEEE / …FFFF", 3)],
  };
  ipc.previewConnectionSwitch.mockResolvedValue({ ...preview, synchronizeHistory: false, claudeSessions: sessions });
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage privacyMode={false} os="windows" lockedClient="claude-desktop" />
  </BusyProvider></FlavorProvider>));
  await customForm();
  await click("应用配置");
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledOnce();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  const dialog = document.querySelector('[role="dialog"]');
  expect(dialog.textContent).toContain("…CCCC / …DDDD");
  expect(dialog.textContent).toContain("3 个会话");
  const button = dialog.querySelector("button.btn-primary");
  expect(button.disabled).toBe(true);
  const choices = dialog.querySelectorAll('input[type="radio"]');
  expect(choices.length).toBe(2);
  await act(async () => choices[1].click());
  expect(button.disabled).toBe(false);
  await act(async () => button.click());
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledWith("claude-desktop", [preview.confirmation, "a".repeat(64), "c".repeat(64)].join("."));
});

test.each([
  ["HTTP://localhost:80/v1", "local"],
  ["http://localhost", "localhost"],
  ["http://[::1]:1234", "1234"],
  ["http://127.0.0.1/v1", "local"],
])("manual loopback entry %s survives per-character editing and placeholder keys", async (url, key) => {
  await render();
  for (let i = 1; i <= url.length; i++) {
    const prefix = url.slice(0, i);
    await input("connection-url", prefix);
    expect(byId("connection-url").value).toBe(prefix);
  }
  await input("connection-model", "demo");
  await input("connection-api-key", key);
  expect(ipc.queryProfileBalance).not.toHaveBeenCalled();
  expect(ipc.verifyConnectionPreview).not.toHaveBeenCalled();
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledWith("codex", expect.objectContaining({
    baseUrl: url.toLowerCase(), apiKey: key,
  }));
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledOnce();
});

test.each([
  ["http://localhost:11434/v1", "local"],
  ["http://LOCALHOST:11434/CaseSensitive", "localhost"],
])("typing the first local URL %s after a placeholder key preserves the draft", async (url, key) => {
  await render();
  await input("connection-api-key", key);
  for (let i = 1; i <= url.length; i++) {
    const prefix = url.slice(0, i);
    await input("connection-url", prefix);
    expect(byId("connection-url").value).toBe(prefix);
    expect(byId("connection-api-key").value).toBe(key);
  }
  await input("connection-model", "demo");
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledWith("codex", expect.objectContaining({
    baseUrl: url, apiKey: key,
  }));
});

test.each(["http://local", "http://localhost:", "http://LOCALHOST:11434/v1"])(
  "editing a loopback authority with a placeholder keeps %s in the input",
  async url => {
    await render();
    await input("connection-url", "http://localhost");
    await input("connection-api-key", "local");
    await input("connection-url", url);
    expect(byId("connection-url").value).toBe(url);
    expect(ipc.stageConnectionProvider).not.toHaveBeenCalled();
  },
);

test.each(["http://localhost/v1/local", "http://localhost/%6cocal", "https://local.example", "http://local@localhost"])(
  "the loopback placeholder exception never exempts a path, public host or userinfo in %s",
  async url => {
    await render();
    await input("connection-api-key", "local");
    await input("connection-url", url);
    expect(byId("connection-url").value).toBe("");
    expect(byId("connection-api-key").value).toBe("");
    expect(ipc.stageConnectionProvider).not.toHaveBeenCalled();
  },
);

test("a bound key cannot follow another loopback port", async () => {
  await render();
  await input("connection-url", "http://localhost:8080");
  await input("connection-api-key", "local");
  await input("connection-url", "http://localhost:8081");
  expect(byId("connection-api-key").value).toBe("");
});

test.each(["http://localhost", "http://localhost:808"])(
  "leaving a complete local address %s ends the initial placeholder draft",
  async url => {
    await render();
    await input("connection-api-key", "local");
    await act(async () => byId("connection-url").focus());
    await input("connection-url", url);
    await act(async () => byId("connection-model").focus());
    expect(byId("connection-api-key").value).toBe("local");
    await act(async () => byId("connection-url").focus());
    await input("connection-url", "http://localhost:8080");
    expect(byId("connection-api-key").value).toBe("");
    expect(ipc.stageConnectionProvider).not.toHaveBeenCalled();
  },
);

test("manual local entry rejects non-literal hosts, malformed ports and credentials in the path", async () => {
  await render();
  for (const host of ["127.1", "127.0.0.2", "2130706433", "[::ffff:127.0.0.1]", "[::1", "localhost:0", "localhost:", "localhost:65536", "localhost:1/v1/local", "a.localhost", "192.168.0.1"]) {
    await input("connection-url", "http://" + host);
    await input("connection-model", "demo");
    await input("connection-api-key", "local");
    await click("保存配置");
    expect(ipc.stageConnectionProvider).not.toHaveBeenCalled();
  }
});

test("saved keys follow same-origin path edits only", async () => {
  const row = { id: "loop", name: "demo", keyHint: "****", profile: { base_url: "http://localhost:80/v1", model: "demo" } };
  ipc.listConnectionProfiles.mockResolvedValue([row]);
  await render();
  await select("connection-mode", "loop");
  for (const base of ["http://localhost:81", "http://127.0.0.1", "https://localhost"]) {
    await input("connection-url", base);
    expect(button("保存配置").disabled).toBe(true);
  }
  await input("connection-url", "http://localhost/proxy/v1");
  expect(button("保存配置").disabled).toBe(false);
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenCalledWith("codex", expect.objectContaining({
    profileId: "loop", apiKey: "", baseUrl: "http://localhost/proxy/v1",
  }));
});

test("custom save clears the password before the reply, verifies the key, and saves to credential vault without switching", async () => {
  const stageDeferred = Promise.withResolvers();
  const verifyDeferred = Promise.withResolvers();
  ipc.stageConnectionProvider.mockReturnValue(stageDeferred.promise);
  ipc.verifyConnectionPreview.mockReturnValue(verifyDeferred.promise);
  await render();
  // On official slot with no saved provider, 应用配置 is shown disabled and 无损还原 is omitted.
  expect(byId("connection-mode")).toBeNull();
  expect(button("无损还原")).toBeUndefined();
  expect(button("应用配置")?.disabled).toBe(true);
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
  const saved = { id: "profile-new", name: "New route", keyHint: "sk-abcd...wxyz",
    profile: { base_url: preset.baseUrl, model: preset.model } };
  ipc.saveConnectionProvider.mockResolvedValue({ ...officialSaved, savedProfileId: saved.id });
  ipc.listConnectionProfiles.mockResolvedValue([saved]);
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  await act(async () => verifyDeferred.resolve(verifyOk));
  expect(ipc.saveConnectionProvider.mock.calls).toEqual([["codex", staged.confirmation]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(applied).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("密钥验证通过（88 ms）");
  expect(container.textContent).toContain("已保存网关配置到系统凭据库");
  expect(container.textContent).toMatch(/当前线路未变.*「应用配置」/);
  expect(byId("connection-mode").textContent).toContain(saved.name);
  expect(byId("connection-profile-name").value).toBe(saved.name);
  expect(byId("connection-api-key").value).toBe("");
  expectSwitchDisabled(false);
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

test("applying a configuration uses apply wording for verification, progress and completion", async () => {
  const confirmation = Promise.withResolvers();
  ipc.verifyConnectionPreview.mockResolvedValueOnce(verifyAuthFailed);
  ipc.confirmConnectionSwitch.mockReturnValueOnce(confirmation.promise);
  await render();
  await customForm();
  expect(button("应用配置").title).toBe("验证通过后自动保存并应用配置");
  await click("应用配置");
  const warning = container.querySelector('[role="alertdialog"]');
  expect(warning.textContent).toContain("接口验证未通过，是否仍要应用？");
  expect(warning.textContent).toContain("点击「仍然应用」");
  expect(warning.textContent).toContain("保存并应用此配置");
  expect(warning.textContent).not.toContain("仍然保存");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await click("仍然应用");
  expect(button("正在应用…").disabled).toBe(true);
  expect(button("正在保存…")).toBeUndefined();
  await act(async () => confirmation.resolve("Provider"));
  expect(container.textContent).toContain("已保存并应用网关配置");
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["codex", preview.confirmation]]);
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
});

test("locked release locks host, hides saved-config list and single-line selector, allows editing model fields, and keeps official slot keyless", async () => {
  ipc.getBuildFlavor.mockResolvedValue({...defaultBuild, allowCustomEndpoints:false, defaultPresetId:preset.id, presets:[preset]});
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
  // Cancelling verification cleared the key. The incomplete form cannot switch.
  expectSwitchDisabled(true);
  await restoreFromMenu();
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
    ...defaultBuild,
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
  ipc.getBuildFlavor.mockRejectedValueOnce(new Error(fakeKey)).mockResolvedValue({...defaultBuild, allowCustomEndpoints:false});
  ipc.getConnectionStatus.mockResolvedValue({slot:null,hasSavedProvider:false,recoveryPending:false});
  await render();
  expect(container.textContent).toContain("外部配置未识别");
  expect(byId("connection-mode")).toBeNull();
  expect(moreMenu()?.disabled).toBe(false);
  expect(container.innerHTML).not.toContain(fakeKey);
  await click("重新读取线路");
  expect(moreMenu()?.disabled).toBe(false);
  await select("connection-client","claude-desktop");
  await restoreFromMenu();
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("claude-desktop",{kind:"official"});
});

test("restarts discover a pending switch, retain a safe actionable recovery error, and refresh the recovered slot", async () => {
  ipc.getConnectionStatus.mockResolvedValue(pending);
  ipc.getBuildFlavor.mockResolvedValue({...defaultBuild,allowCustomEndpoints:false});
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
  expectSwitchDisabled(false);
  expect(container.querySelector('[role="alert"]')).toBeNull();
  // This policy has no editable form. The only saved route still needs a preview.
  await click("应用配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("codex", { kind: "savedProvider" });
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("changing the selected installation invalidates a delayed save and shows shared configuration scope", async () => {
  const old = Promise.withResolvers();
  ipc.stageConnectionProvider.mockReturnValueOnce(old.promise);
  const show = async label => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="codex" privacyMode={false} os="windows"
      installation={{ key: label, label, shared: true, multiple: true }} />
  </BusyProvider></FlavorProvider>));
  await show("便携版");
  expect(container.textContent).toContain("多版本共享配置");
  await customForm();
  await click("保存配置");
  const before = ipc.getConnectionStatus.mock.calls.length;
  await show("系统版");
  await act(async () => old.resolve({ ...staged, confirmation: "old-copy" }));
  expect(ipc.verifyConnectionPreview).not.toHaveBeenCalled();
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.getConnectionStatus.mock.calls.length).toBeGreaterThan(before);
  expect(byId("connection-url").value).toBe(preset.baseUrl);
});

test("switching clients or editing a route disposes stale native previews even when the reply arrives later", async () => {
  const old = Promise.withResolvers();
  ipc.stageConnectionProvider.mockReturnValueOnce(old.promise);
  await render();
  // On official slot with no saved provider, 应用配置 is shown disabled and 无损还原 is omitted.
  expect(byId("connection-mode")).toBeNull();
  expect(button("无损还原")).toBeUndefined();
  expect(button("应用配置")?.disabled).toBe(true);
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
  await restoreFromMenu();
  await act(async () => root.render(null));
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
});

test("failed stage and expired save confirmation never expose raw transport details or retain a reusable ticket", async () => {
  ipc.stageConnectionProvider.mockRejectedValueOnce(new Error(fakeKey)).mockResolvedValue(staged);
  ipc.saveConnectionProvider.mockRejectedValue(JSON.stringify({code:"precondition_failed",message:fakeKey}));
  await render();
  // On official slot with no saved provider, 应用配置 is shown disabled and 无损还原 is omitted.
  expect(byId("connection-mode")).toBeNull();
  expect(button("无损还原")).toBeUndefined();
  expect(button("应用配置")?.disabled).toBe(true);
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
  expect(button("应用配置")?.disabled).toBe(true);
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  const saved = { id: "background-save", name: "Background route",
    profile: { base_url: preset.baseUrl, model: preset.model } };
  ipc.listConnectionProfiles.mockResolvedValue([saved]);
  await act(async () => committed.resolve({ ...officialSaved, savedProfileId: saved.id }));
  // The remounted form learns about the saved item but owns a separate selection.
  expect((await readOptions("connection-mode")).map(row => row.dataset.value)).toContain(saved.id);
  expect(byId("connection-mode").textContent).toContain("新建");
  expectSwitchDisabled(true);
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

test("the masked Mac desktop profile explains how to edit and keeps the draft across privacy changes", async () => {
  const panel = privacy => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage os="macos" lockedClient="claude-desktop" privacyMode={privacy} />
  </BusyProvider></FlavorProvider>));
  const name = () => byId("connection-profile-name");
  await panel(true);
  expect(name().disabled).toBe(true);
  expect(name().value).toBe("");
  const hint = name().getAttribute("aria-describedby");
  expect(hint).toBeTruthy();
  expect(byId(hint).textContent).toContain("关闭隐私模式");
  expect(byId(hint).textContent).toContain("⌘⇧P");
  await panel(false);
  expect(name().disabled).toBe(false);
  expect(name().hasAttribute("aria-describedby")).toBe(false);
  expect(byId(hint)).toBeNull();
  await input("connection-profile-name", "验收草稿");
  expect(name().value).toBe("验收草稿");
  await panel(true);
  expect(name().disabled).toBe(true);
  expect(name().value).toBe("");
  expect(container.innerHTML).not.toContain("验收草稿");
  await panel(false);
  expect(name().value).toBe("验收草稿");
  expect(ipc.stageConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
});

test("privacy mode hides all custom endpoint and model values, including closed role details and preset summaries", async () => {
  ipc.getBuildFlavor.mockResolvedValue({...defaultBuild, presets:[preset]});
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
  ipc.getBuildFlavor.mockResolvedValue({...defaultBuild, allowCustomEndpoints:false});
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

test.each([officialSaved, providerStaged])("a new route on $slot cannot fall back to an unrelated saved route", async status => {
  ipc.getConnectionStatus.mockResolvedValue(status);
  await render();
  expect(moreMenu()?.disabled).toBe(false);
  expectSwitchDisabled(true);
  await click("应用配置");
  await input("connection-url", preset.baseUrl);
  await input("connection-model", preset.model);
  expectSwitchDisabled(true);
  await click("应用配置");
  expect(ipc.checkAppProcesses).not.toHaveBeenCalled();
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();

  await input("connection-api-key", fakeKey);
  expectSwitchDisabled(false);
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await click("应用配置");
  expect(ipc.previewConnectionSwitch.mock.calls).toEqual([["codex", expect.objectContaining({
    kind: "provider", baseUrl: preset.baseUrl, model: preset.model, apiKey: fakeKey,
  })]]);
  expect(ipc.previewConnectionSwitch.mock.calls[0][1]).not.toHaveProperty("profileId");
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledWith("codex", preview.confirmation);
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["codex", preview.confirmation]]);
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expectSwitchDisabled(true);
  await restoreFromMenu();
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("codex", { kind: "official" });
});

test("saving a new gateway profile selects the returned ID despite duplicate public fields", async () => {
  const saved = { id: "new-id", name: "New gateway", profile: { base_url: preset.baseUrl, model: preset.model } };
  const existing = { ...saved, id: "existing-id", name: "Existing gateway" };
  ipc.getConnectionStatus.mockResolvedValue(provider);
  ipc.listConnectionProfiles.mockResolvedValue([existing]);
  await render();
  await customForm();
  await input("connection-profile-name", saved.name);
  ipc.saveConnectionProvider.mockResolvedValue({ ...providerStaged, savedProfileId: saved.id });
  ipc.getConnectionStatus.mockResolvedValue(providerStaged);
  ipc.listConnectionProfiles.mockResolvedValue([existing, saved, { ...saved, id: "another-id" }]);
  await click("保存配置");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(byId("connection-mode").textContent).toContain(saved.name);
  const rows = await readOptions("connection-mode");
  expect(rows.filter(row => row.textContent.includes("待应用")).map(row => row.dataset.value)).toEqual([saved.id]);
  expect(container.textContent).not.toMatch(/应用新配置|应用修改/);
  expectSwitchDisabled(false);
  await click("应用配置");
  expect(ipc.previewConnectionSwitch.mock.calls).toEqual([["codex", expect.objectContaining({
    kind: "provider", profileId: saved.id, apiKey: "", model: preset.model,
  })]]);
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
});

test.each([
  ["missing ID", undefined, true],
  ["unknown ID", "missing", true],
  ["empty library", "known", false],
])("a save with %s never guesses the profile to switch to", async (_, savedProfileId, hasEntries) => {
  await render();
  await customForm();
  const saved = { id: "known", name: "Existing route", profile: { base_url: preset.baseUrl, model: preset.model } };
  ipc.saveConnectionProvider.mockResolvedValue({ ...officialSaved, savedProfileId });
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  ipc.listConnectionProfiles.mockResolvedValue(hasEntries ? [saved] : []);
  await click("保存配置");
  expect(ipc.saveConnectionProvider).toHaveBeenCalledTimes(1);
  if (hasEntries) expect(byId("connection-mode").textContent).toContain("新建");
  else expect(byId("connection-mode")).toBeNull();
  expectSwitchDisabled(true);
  await click("应用配置");
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test.each([
  ["codex", "supported"], ["claude-desktop", "supported"], ["antigravity", "supported"],
  ["claude-desktop", "unsupported"], ["codex", "absent"], ["codex", "blocked"], ["antigravity", "outdated"],
])("%s gateway has a single restore menu with the plugin %s", async (client, kind) => {
  const onInstall = vi.fn(), onRemove = vi.fn();
  const proc = Promise.withResolvers();
  ipc.getConnectionStatus.mockResolvedValue(provider);
  ipc.checkAppProcesses.mockReturnValueOnce(proc.promise);
  const plugin = kind === "absent" ? null : {
    available: true, supported: kind !== "unsupported", installed: true, status: kind,
    busyKey: "plugin:" + client, onInstall, onRemove,
  };
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient={client} embedded={Boolean(plugin)} privacyMode={false} resolvePlugin={() => plugin} />
  </BusyProvider></FlavorProvider>));
  const actions = container.querySelector(".connection-status-actions");
  expect(actions.querySelectorAll(".step-more-btn")).toHaveLength(1);
  const trigger = moreMenu();
  expect(actions.lastElementChild.contains(trigger)).toBe(true);
  expect(button("无损还原")).toBeUndefined();
  await act(async () => trigger.click());
  const menu = actions.querySelector('[role="menu"]');
  expect(menu.getAttribute("aria-label")).toBe("更多配置操作");
  const items = [...menu.querySelectorAll('[role="menuitem"]')].map(item => item.textContent);
  expect(items.slice(0, 3)).toEqual(["无损还原", "同步已有配置", "CC Switch 配置导入"]);
  expect(items.slice(3)).toEqual(plugin ? ["插件安装", "插件更新", "插件卸载"] : []);
  expect(ipc.getCcSwitchImportEnabled).not.toHaveBeenCalled();
  expect(ipc.getCcSwitchDefaultStatus).not.toHaveBeenCalled();
  expect(menu.querySelectorAll('[role="separator"]')).toHaveLength(plugin ? 2 : 1);
  expect(menu.contains(button("无损还原"))).toBe(true);
  expect(button("无损还原").getAttribute("aria-description")).toContain("保留已保存的网关配置");
  if (plugin) {
    expect(button("插件安装").disabled).toBe(true);
    expect(button("插件更新").disabled).toBe(!plugin.supported || kind === "blocked");
    expect(button("插件卸载").disabled).toBe(!plugin.supported);
    if (kind === "outdated") expect(container.textContent).toContain("配置插件可更新");
  }
  await click("无损还原");
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  expect(trigger.disabled).toBe(true);
  expect(button("应用配置").disabled).toBe(true);
  expect(ipc.checkAppProcesses).toHaveBeenCalledWith(client === "claude-desktop" ? "claude" : client);
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  await act(async () => proc.resolve({ runningProcesses: [], blocking: false }));
  expect(ipc.previewConnectionSwitch.mock.calls).toEqual([[client, { kind: "official" }]]);
  expect(onInstall).not.toHaveBeenCalled();
  expect(onRemove).not.toHaveBeenCalled();
});

// Exercise the same hook as the separate advanced tools panel.
function PluginPreference({ client }) {
  const [enabled, setEnabled] = useAutoInstallPlugin(client);
  return <input type="checkbox" id="advanced-plugin" checked={enabled} onChange={e => setEnabled(e.target.checked)} />;
}

async function renderPluginPanel(client, overrides = {}) {
  const plugin = {
    available: true, supported: true, installed: true, status: "installed",
    busyKey: "plugin:" + client,
    onInspect: vi.fn().mockResolvedValue("update"),
    onInstall: vi.fn().mockResolvedValue(true),
    onRemove: vi.fn(),
    ...overrides,
  };
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <PluginPreference client={client} />
    <ConnectionsPage lockedClient={client} privacyMode={false} onApplied={applied}
      resolvePlugin={target => target === client ? plugin : null} />
  </BusyProvider></FlavorProvider>));
  return plugin;
}

for (const client of ["claude-desktop", "codex", "antigravity"]) {
  test.each([
    ["install", false, "available", false],
    ["update", true, "installed", true],
    ["current", true, "outdated", null],
  ])(`${client} inspects the plugin after the gateway commit and follows the fresh %s result`,
    async (result, installed, status, update) => {
      const commit = Promise.withResolvers();
      ipc.confirmConnectionSwitch.mockReturnValueOnce(commit.promise);
      const plugin = await renderPluginPanel(client, {
        installed, status, onInspect: vi.fn().mockResolvedValue(result),
      });
      await customForm();
      await click("应用配置");
      expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([[client, preview.confirmation]]);
      expect(plugin.onInspect).not.toHaveBeenCalled();
      expect(plugin.onInstall).not.toHaveBeenCalled();
      await act(async () => commit.resolve("Provider"));
      expect(plugin.onInspect).toHaveBeenCalledTimes(1);
      expect(plugin.onInstall.mock.calls).toEqual(update === null ? [] : [[update]]);
      expect(plugin.onRemove).not.toHaveBeenCalled();
      expect(applied).toHaveBeenCalledTimes(1);
      expect(container.textContent).toContain("已保存并应用网关配置");
    });
}

test("the plugin preference updates a mounted connection panel and persists only for that client", async () => {
  await renderPluginPanel("codex");
  const badge = () => container.querySelector(".connection-plugin-badge");
  expect(byId("advanced-plugin").checked).toBe(true);
  expect(badge().title).toContain("自动更新已开启");
  await act(async () => byId("advanced-plugin").click());
  expect(badge().title).toContain("自动更新已关闭");
  expect(window.localStorage.getItem("cca.ui.autoInstallPlugin.codex")).toBe("false");
  await renderPluginPanel("antigravity");
  expect(byId("advanced-plugin").checked).toBe(true);
  await act(async () => root.render(null));
  const plugin = await renderPluginPanel("codex");
  expect(byId("advanced-plugin").checked).toBe(false);
  await customForm();
  await click("应用配置");
  expect(applied).toHaveBeenCalledTimes(1);
  expect(plugin.onInspect).not.toHaveBeenCalled();
  expect(plugin.onInstall).not.toHaveBeenCalled();
  await act(async () => byId("advanced-plugin").click());
  expect(badge().title).toContain("自动更新已开启");
  expect(window.localStorage.getItem("cca.ui.autoInstallPlugin.codex")).toBe("true");
});

test.each(["disabled", "save only", "failed commit", "restore official"])(
  "automatic plugin inspection skips %s", async scenario => {
    if (scenario === "restore official") {
      ipc.getConnectionStatus.mockResolvedValue(provider);
      ipc.previewConnectionSwitch.mockResolvedValue({ ...preview, from: "Provider", to: "Official" });
      ipc.confirmConnectionSwitch.mockResolvedValue("Official");
    }
    const plugin = await renderPluginPanel("codex", { installed: scenario !== "disabled" });
    if (scenario === "restore official") {
      await restoreFromMenu();
      await click("确认还原");
      expect(container.textContent).toContain("已还原连接配置");
    } else {
      await customForm();
      if (scenario === "disabled") {
        await act(async () => byId("advanced-plugin").click());
        expect(byId("advanced-plugin").checked).toBe(false);
      }
      if (scenario === "failed commit") ipc.confirmConnectionSwitch.mockRejectedValueOnce(new Error("failed"));
      await click(scenario === "save only" ? "保存配置" : "应用配置");
    }
    expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(scenario === "save only" ? 0 : 1);
    expect(applied).toHaveBeenCalledTimes(scenario === "failed commit" ? 0 : 1);
    expect(plugin.onInspect).not.toHaveBeenCalled();
    expect(plugin.onInstall).not.toHaveBeenCalled();
  },
);

test.each([
  ["inspection failure", "配置插件检查未完成"],
  ["update rejection", "配置插件更新未完成"],
  ["incomplete update", "配置插件更新未完成"],
  ["blocked", "当前版本暂不支持自动处理配置插件"],
])("a plugin %s preserves the completed gateway switch", async (scenario, warning) => {
  const plugin = await renderPluginPanel("antigravity");
  if (scenario === "inspection failure") plugin.onInspect.mockRejectedValueOnce(new Error(fakeKey));
  if (scenario === "blocked") plugin.onInspect.mockResolvedValueOnce("blocked");
  if (scenario === "update rejection") plugin.onInstall.mockRejectedValueOnce(new Error(fakeKey));
  if (scenario === "incomplete update") plugin.onInstall.mockResolvedValueOnce(false);
  await customForm();
  await click("应用配置");
  expect(plugin.onInspect).toHaveBeenCalledTimes(1);
  expect(plugin.onInstall.mock.calls).toEqual(scenario.includes("update") ? [[true]] : []);
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
  expect(applied).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("已保存并应用网关配置");
  expect(container.textContent).toContain(warning);
  expect(container.innerHTML).not.toContain(fakeKey);
});

test("plugin automation defaults on, respects advanced settings and supports independent install/remove", async () => {
  const onInstall = vi.fn().mockResolvedValue(true);
  const onRemove = vi.fn().mockResolvedValue(true);
  const renderWithPlugin = async (pluginOverrides = {}) => {
    await act(async () =>
      root.render(
        <FlavorProvider>
          <BusyProvider>
            <PluginPreference client="codex" />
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
  expect(byId("connection-install-plugin")).toBeNull();
  expect(container.querySelector(".connection-toolbar-left .connection-plugin-badge").textContent).toBe("配置插件未安装");
  expect(byId("advanced-plugin").checked).toBe(true);
  const menu = moreMenu();
  expect(menu.getAttribute("aria-expanded")).toBe("false");
  expect(button("插件安装")).toBeUndefined();
  await act(async () => menu.click());
  expect(button("无损还原")).toBeUndefined();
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

  onInstall.mockRejectedValueOnce(new Error(fakeKey));
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(container.textContent).toContain("已保存网关配置");
  expect(container.textContent).toContain("配置插件安装未完成");
  expect(container.textContent).not.toContain(fakeKey);
  expect(applied).toHaveBeenCalledTimes(2);

  // Saving config while the target client is running skips plugin install without prompting to close.
  onInstall.mockClear();
  ipc.checkAppProcesses.mockResolvedValueOnce({ app: "codex", runningProcesses: ["Codex.exe"], blocking: true, guidance: "" });
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(onInstall).not.toHaveBeenCalled();
  expect(container.textContent).toContain("客户端运行中，已跳过插件安装");

  // Turning the advanced preference off skips plugin install on save.
  onInstall.mockClear();
  await act(async () => byId("advanced-plugin").click());
  expect(byId("advanced-plugin").checked).toBe(false);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(onInstall).not.toHaveBeenCalled();

  // Updating an installed plugin must not remove it or switch the route.
  await renderWithPlugin({ installed: true });
  expect(container.textContent).toContain("配置插件已安装");
  expect(byId("connection-install-plugin")).toBeNull();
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
  expect(byId("advanced-plugin").checked).toBe(false);
  // An explicit uninstall must not be undone by the next save, including after remount.
  await renderWithPlugin();
  await act(async () => byId("advanced-plugin").click());
  expect(byId("advanced-plugin").checked).toBe(true);
  await renderWithPlugin({ installed: true });
  await act(async () => menu.click());
  await click("插件卸载");
  expect(onRemove).toHaveBeenCalledTimes(1);
  expect(byId("advanced-plugin").checked).toBe(false);
  await act(async () => root.render(null));
  await renderWithPlugin();
  expect(byId("advanced-plugin").checked).toBe(false);
  onInstall.mockClear();
  await customForm();
  await click("保存配置");
  expect(onInstall).not.toHaveBeenCalled();
  await renderWithPlugin({ supported: false, unsupportedReason: "未找到应用文件，请重新检测" });
  expect(container.textContent).toContain("未找到应用文件，请重新检测");
  expect(container.textContent).not.toContain("需先建副本");
  await act(async () => moreMenu().click());
  expect(button("插件安装").disabled).toBe(true);
});

test("applying a selected profile while on a gateway never substitutes a different staged route", async () => {
  ipc.getConnectionStatus.mockResolvedValue(providerStaged);
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "profile-two", name: "Secondary",
    profile: { base_url: preset.baseUrl, model: "other-model" } }]);
  await render();
  await input("connection-profile-name", "sk-abcdefghij0123456789");
  expect(byId("connection-profile-name").value).toBe("");
  await select("connection-mode", "profile-two");
  await click("应用配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("codex", expect.objectContaining({
    profileId: "profile-two", apiKey: "", model: "other-model",
  }));
});

test.each([true, false])("saved profile round trip, custom endpoints %s", async (custom) => {
  ipc.getBuildFlavor.mockResolvedValue(custom ? defaultBuild : {
    ...defaultBuild, allowCustomEndpoints: false, defaultPresetId: preset.id, presets: [preset],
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

test("the saved-config list sits before 应用配置, key field shows masked sk- hint, and onNotify routes verification toasts", async () => {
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

  // The default layout renders #connection-mode in the top-right status actions before 应用配置.
  const actionsBar = container.querySelector(".connection-status-actions");
  const modeSelect = byId("connection-mode");
  const switchBtn = button("应用配置");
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

test.each([false, true])("Linux saved profile asks for process review once per preview, cancelled=%s", async cancel => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.getBuildFlavor.mockResolvedValue({ ...defaultBuild, allowCustomEndpoints: false });
    ipc.getConnectionStatus.mockResolvedValue(officialSaved);
    ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: ["Antigravity"], blocking: true });
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValue("single-retry");
    await act(async () => root.render(<FlavorProvider><BusyProvider>
      <ConnectionsPage lockedClient="antigravity" privacyMode={false} />
    </BusyProvider></FlavorProvider>));
    await click("应用配置");
    await click("我已确认客户端已退出，继续执行");
    expect(ipc.previewConnectionSwitch).toHaveBeenCalledExactlyOnceWith("antigravity", { kind: "savedProvider" });
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    if (cancel) {
      await click("取消预览");
      ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: [], blocking: false });
      await click("应用配置");
    }
    await click("确认应用");
    expect(ipc.confirmConnectionSwitch).toHaveBeenCalledExactlyOnceWith(
      "antigravity", preview.confirmation, ...(cancel ? [] : ["single-retry"]));
    expect(ipc.invokeCommand.mock.calls.filter(([name]) => name === "review_linux_process_exit")).toHaveLength(2);
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  } finally { agent.mockRestore(); }
});

test.each(["approved", null])("Linux passes %s only to the selected connection confirmation", async receipt => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.listConnectionProfiles.mockResolvedValue([{ id: "one", name: "Selected", profile: { base_url: preset.baseUrl, model: preset.model } }]);
    ipc.getConnectionStatus.mockResolvedValue(officialSaved);
    ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: ["Antigravity"], blocking: true });
    ipc.invokeCommand.mockImplementation(async (command, input) => {
      if (command !== "review_linux_process_exit") throw Error("unexpected IPC");
      return input.ticket ? receipt : "confirmed-scope";
    });
    await act(async () => root.render(<FlavorProvider><BusyProvider>
      <ConnectionsPage lockedClient="antigravity" privacyMode={false} />
    </BusyProvider></FlavorProvider>));
    await select("connection-mode", "one");
    await click("应用配置");
    expect(ipc.invokeCommand).toHaveBeenCalledWith("review_linux_process_exit", { app: "antigravity", installRoot: "" });
    if (!receipt) ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: [], blocking: false });
    await click("我已确认客户端已退出，继续执行");
    expect(ipc.invokeCommand).toHaveBeenCalledWith("review_linux_process_exit",
      { app: "antigravity", installRoot: "", ticket: "confirmed-scope" });
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
    expect(ipc.confirmConnectionSwitch).toHaveBeenCalledExactlyOnceWith(
      "antigravity", preview.confirmation, ...(receipt ? [receipt] : []));
    expect(ipc.checkAppProcesses).toHaveBeenCalledTimes(receipt ? 1 : 2);
  } finally { agent.mockRestore(); }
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
  expect(button("应用配置").title).toBe("验证并应用所选配置");
  await click("应用配置");
  expect(container.querySelector('[role="alertdialog"]').textContent).toContain(target + ".exe");
  expect(container.querySelector('[role="alertdialog"]').textContent).toContain("应用配置需要读写");
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  await click("取消");
  expect(byId("connection-mode").textContent).toContain("Selected");
  await click("应用配置");
  await click("关闭并继续");
  expect(ipc.closeAppProcesses).toHaveBeenCalledWith(target, null);
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith(client, expect.objectContaining({profileId: "one", apiKey: ""}));
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
});

test.each(["antigravity", "claude-desktop", "codex"])("switching %s does not mislabel shutdown or scan failures", async client => {
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "one", name: "Selected", profile: { base_url: preset.baseUrl, model: preset.model } }]);
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  const target = client === "claude-desktop" ? "claude" : client;
  ipc.checkAppProcesses.mockResolvedValueOnce({ runningProcesses: [], blocking: true })
    .mockResolvedValue({ runningProcesses: [target + ".exe"], blocking: true });
  ipc.closeAppProcesses.mockRejectedValueOnce({code: "permission", message: "未能关闭目标进程：系统拒绝了关闭请求。private-detail"});
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient={client} privacyMode={false} />
  </BusyProvider></FlavorProvider>));
  await select("connection-mode", "one");
  await click("应用配置");
  expect(container.textContent).toContain("无法确认客户端进程状态");
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  await click("应用配置");
  await click("关闭并继续");
  expect(container.textContent).toContain("系统拒绝了关闭进程");
  expect(container.textContent).not.toMatch(/private-detail|读写目标目录|无法访问本机配置或凭据库/);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test.each([
  ["credential_store_full", "系统凭据库空间不足"],
  ["credential_store_unavailable", "系统凭据库不可用"],
])("applying a verified Antigravity profile shows safe guidance for %s", async (code, guidance) => {
  const onNotify = vi.fn();
  const failure = { code, message: "private diagnostics " + fakeKey };
  ipc.listConnectionProfiles.mockResolvedValue([{
    id: "one", name: "Saved", profile: { base_url: preset.baseUrl, model: preset.model, wire_protocol: "genai" },
  }]);
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  ipc.confirmConnectionSwitch.mockRejectedValueOnce(code === "credential_store_full" ? failure : JSON.stringify(failure));
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="antigravity" privacyMode={false} onApplied={applied} onNotify={onNotify} />
  </BusyProvider></FlavorProvider>));
  await select("connection-mode", "one");
  await click("应用配置");
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledOnce();
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledWith("antigravity", preview.confirmation);
  expect(onNotify).toHaveBeenCalledWith(expect.objectContaining({
    client: "antigravity", error: true, text: expect.stringContaining(guidance),
  }));
  expect(JSON.stringify(onNotify.mock.calls)).not.toContain(fakeKey);
  expect(applied).not.toHaveBeenCalled();
  expect(byId("connection-mode").textContent).toContain("Saved");
});

test("a process started during verification needs a new ticket and an explicit confirmation", async () => {
  ipc.listConnectionProfiles.mockResolvedValue([{ id: "one", name: "Saved", profile: { base_url: preset.baseUrl, model: preset.model } }]);
  ipc.confirmConnectionSwitch.mockRejectedValueOnce({code:"process_running"});
  await render();
  await select("connection-mode", "one");
  await click("应用配置");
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
  await click("应用配置");
  expect(byId("connection-mode").textContent).toContain("Saved");
  expect(container.textContent).toContain("本地配置与上次记录不一致");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("applying a complete edit saves it directly while a separate save still leaves the route pending", async () => {
  const live = { id: "live", name: "Live", isActive: true,
    profile: { base_url: preset.baseUrl, model: "old-model" } };
  ipc.getConnectionStatus.mockResolvedValue(provider);
  ipc.listConnectionProfiles.mockResolvedValue([live]);
  await render();
  await select("connection-mode", "live");
  expectSwitchDisabled(true);
  expect(moreMenu()?.disabled).toBe(false);
  await click("应用配置");
  await input("connection-model", "updated-model");
  expectSwitchDisabled(false);
  expect(button("应用配置").title).toBe("验证通过后自动保存并应用配置");
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  // Older save responses omit savedProfileId. The selected entry already has an ID.
  ipc.saveConnectionProvider.mockResolvedValue(providerStaged);
  ipc.getConnectionStatus.mockResolvedValue(providerStaged);
  ipc.listConnectionProfiles.mockResolvedValue([{ ...live, isActive: false, hasPendingChanges: true,
    profile: { ...live.profile, model: "updated-model" } }]);
  await click("保存配置");
  expectSwitchDisabled(false);
  expect(container.textContent).not.toMatch(/应用修改|应用新配置/);
  expect(container.querySelector(".connection-applied").textContent).toBe("生效中 · Live（修改未应用）");
  expect(button("保存配置").nextElementSibling).toBe(button("删除配置"));
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await render(true);
  expectSwitchDisabled(true);
  expect(button("应用配置").title).toBe("请关闭隐私模式后再应用配置");
  await click("应用配置");
  expect(container.innerHTML).not.toContain("updated-model");
  await render(false);
  expectSwitchDisabled(false);
  await input("connection-model", "unsaved");
  expectSwitchDisabled(false);
  await input("connection-model", "updated-model");
  await input("connection-api-key", fakeKey);
  expectSwitchDisabled(false);
  await input("connection-api-key", "");
  expectSwitchDisabled(false);
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  ipc.listConnectionProfiles.mockResolvedValue([{ ...live, profile: { ...live.profile, model: "updated-model" } }]);
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await click("应用配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("codex", expect.objectContaining({
    profileId: "live", model: "updated-model", apiKey: "",
  }));
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
  expectSwitchDisabled(true);
  expect(container.querySelector(".connection-applied").textContent).toBe("生效中 · Live");
});

test("direct application selects the committed account and edits that ID without a second save or verification", async () => {
  const live = { id: "committed", name: "My gateway", isActive: true,
    profile: { base_url: preset.baseUrl, model: "test-model" } };
  const other = { ...live, id: "other", name: "Another account", isActive: false };
  await render();
  await customForm();
  await input("connection-profile-name", live.name);
  ipc.getConnectionStatus.mockResolvedValue(provider);
  ipc.listConnectionProfiles.mockResolvedValue([other, live]);
  await click("应用配置");
  expect(byId("connection-mode").textContent).toContain(live.name);
  expectSwitchDisabled(true);
  await input("connection-model", "   ");
  expectSwitchDisabled(true);
  await input("connection-model", "direct-edit");
  expectSwitchDisabled(false);
  await input("connection-profile-name", "Renamed");
  await input("connection-api-key", fakeKey);
  expectSwitchDisabled(false);
  ipc.listConnectionProfiles.mockResolvedValue([other, { ...live, name: "Renamed", profile: { ...live.profile, model: "direct-edit" } }]);
  await click("应用配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("codex", expect.objectContaining({
    profileId: live.id, profileName: "Renamed", model: "direct-edit", apiKey: fakeKey,
  }));
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledTimes(2);
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(2);
  expect(ipc.stageConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(byId("connection-mode").textContent).toContain("Renamed");
  expect(byId("connection-api-key").value).toBe("");
  expectSwitchDisabled(true);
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
  expectSwitchDisabled(true);
  await select("connection-mode","test-0");
  expectSwitchDisabled(true);
  expect(moreMenu()?.disabled).toBe(false);
  await select("connection-mode","test-1");
  expectSwitchDisabled(false);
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
  expect(moreMenu()?.disabled).toBe(false);
  await act(async () => moreMenu().click());
  expect(button("无损还原")).toBeUndefined();
  expect(button("同步已有配置")?.disabled).toBe(false);
  expect(button("CC Switch 配置导入")?.disabled).toBe(false);
  expectSwitchDisabled(false);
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
  await restoreFromMenu();
  if (scenario === "running") {
    await click("取消");
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    await restoreFromMenu();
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

const savedBalanceProfile = {
  id: "saved", name: "Saved route", profile: { base_url: preset.baseUrl + "/v1", model: "fixture" },
};
function prepareBalance(status = officialSaved, entries = [savedBalanceProfile], build = {}) {
  ipc.getBuildFlavor.mockResolvedValue({
    ...defaultBuild, flavorId: "custom", presets: [preset], defaultPresetId: preset.id,
    clientPortal: { balanceEnabled: true, clients: { claude: true, codex: true, antigravity: true } },
    ...build,
  });
  ipc.getConnectionStatus.mockResolvedValue(status);
  ipc.listConnectionProfiles.mockResolvedValue(entries);
  ipc.queryProfileBalance.mockResolvedValue(0);
}
const balancePanel = (privacy = false, client = "codex") => act(async () => root.render(
  <React.StrictMode><FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient={client} privacyMode={privacy} />
  </BusyProvider></FlavorProvider></React.StrictMode>,
));
const balanceButton = label => container.querySelector(`.connection-balance button[aria-label="${label}"]`);
const clickBalance = label => act(async () => balanceButton(label).click());
const windowEvent = name => act(async () => { window.dispatchEvent(new Event(name)); });
const balanceSlot = () => container.querySelector(".connection-profile-heading .connection-balance-slot");
function expectHiddenBalanceSlot() {
  const slot = balanceSlot();
  expect(slot?.textContent).toBe("余额已隐藏");
  expect(slot.querySelector("button, [title], [aria-label]")).toBeNull();
  expect(slot.hasAttribute("aria-label")).toBe(false);
  expect(container.querySelector(".connection-balance-owner")).toBeNull();
}

test("official balance tracks the selected saved profile, never the unsaved form or a late response", async () => {
  const first = Promise.withResolvers();
  const other = { ...savedBalanceProfile, id: "second", name: "Other route" };
  prepareBalance(officialSaved, [
    { ...savedBalanceProfile, id: "foreign", profile: { base_url: "https://other.fixture.test", model: "fixture" } },
    savedBalanceProfile, other,
  ]);
  ipc.queryProfileBalance.mockReturnValueOnce(first.promise);
  await balancePanel();
  expect(ipc.queryProfileBalance.mock.calls).toEqual([["codex", "saved"]]);
  expect(container.querySelector(".connection-balance-owner").textContent).toBe("Saved route");
  await input("connection-api-key", fakeKey);
  expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(1);
  await select("connection-mode", "second");
  expect(ipc.queryProfileBalance.mock.calls).toEqual([["codex", "saved"], ["codex", "second"]]);
  expect(container.querySelector(".connection-balance-owner").textContent).toBe("Other route");
  expect(container.textContent).toContain("余额 ¥0.00");
  await act(async () => first.resolve(123.45));
  expect(container.innerHTML).not.toContain("123.45");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test.each(["active", "pending"])("Claude gateway balance uses only the %s saved revision", async kind => {
  prepareBalance(provider, [
    savedBalanceProfile,
    { ...savedBalanceProfile, id: "live", name: "Current", isActive: kind === "active", hasPendingChanges: kind === "pending" },
  ]);
  await balancePanel(false, "claude-desktop");
  await select("connection-mode", "saved");
  expect(ipc.queryProfileBalance.mock.calls).toEqual([["claude", "live"]]);
  expect(container.querySelector(".connection-applied").textContent).toContain("Current");
  expect(container.textContent).toContain("余额 ¥0.00");
  await balancePanel(false, "claude-code");
  expect(container.querySelector(".connection-balance")).toBeNull();
  expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(1);
});

test.each([officialSaved, provider, pending])("no balance fallback for an unmatched profile on $slot", async status => {
  prepareBalance(status, [{
    ...savedBalanceProfile, profile: { base_url: "https://api.fixture.test:8443", model: "different-origin" },
  }]);
  await balancePanel();
  expect(balanceSlot()).toBeNull();
  await windowEvent("blur");
  expect(balanceSlot()).toBeNull();
  await balancePanel(true);
  expect(balanceSlot()).toBeNull();
  expect(ipc.queryProfileBalance).not.toHaveBeenCalled();
});

test("a balance without an editable form keeps its row only while a matching profile exists", async () => {
  prepareBalance(provider, [{ ...savedBalanceProfile, isActive: true }], {
    allowCustomEndpoints: false, presets: [], defaultPresetId: null,
  });
  await balancePanel();
  expect(byId("connection-profile-name")).toBeNull();
  const heading = container.querySelector(".connection-profile-heading");
  expect(balanceSlot().textContent).toContain("余额 ¥0.00");
  expect(heading.innerHTML).toContain("Saved route");
  await windowEvent("blur");
  expectHiddenBalanceSlot();
  expect(heading.innerHTML).not.toContain("Saved route");
  const refreshed = Promise.withResolvers();
  ipc.listConnectionProfiles.mockReturnValueOnce(refreshed.promise);
  await windowEvent("focus");
  expect(heading.isConnected).toBe(true);
  expectHiddenBalanceSlot();
  expect(heading.innerHTML).not.toContain("Saved route");
  await act(async () => refreshed.resolve([]));
  expect(container.querySelector(".connection-profile-heading")).toBeNull();
  await windowEvent("blur");
  expect(container.querySelector(".connection-profile-heading")).toBeNull();
  expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(1);
});

test("privacy, manual masking and blur conceal amounts and invalidate outstanding balance reads", async () => {
  prepareBalance();
  const late = Promise.withResolvers();
  ipc.queryProfileBalance.mockReturnValueOnce(late.promise);
  await balancePanel(true);
  expectHiddenBalanceSlot();
  expect(container.innerHTML).not.toContain("Saved route");
  expect(ipc.queryProfileBalance).not.toHaveBeenCalled();
  await balancePanel();
  await windowEvent("blur");
  await act(async () => late.resolve(123.45));
  expect(container.innerHTML).not.toContain("123.45");
  await windowEvent("focus");
  expect(container.textContent).toContain("余额 ¥0.00");
  const slot = balanceSlot();
  await clickBalance("隐藏余额");
  expect(balanceSlot()).toBe(slot);
  expect(slot.querySelector('[role="status"]').hasAttribute("title")).toBe(false);
  expect(slot.closest(".connection-profile-heading").innerHTML).not.toContain("Saved route");
  expect(balanceButton("刷新余额").disabled).toBe(true);
  expect(container.innerHTML).not.toContain("¥0.00");
  await windowEvent("blur");
  await windowEvent("focus");
  expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(2);
  await clickBalance("显示余额");
  expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(3);
  await balancePanel(true);
  expect(container.innerHTML).not.toContain("¥0.00");
  expectHiddenBalanceSlot();
});

test("balances never poll, request forced refresh only on click and retain the last result on failure", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const advance = ms => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
    prepareBalance();
    const refreshing = Promise.withResolvers();
    ipc.queryProfileBalance.mockResolvedValueOnce(12.34).mockReturnValueOnce(refreshing.promise);
    await balancePanel();
    const slot = balanceSlot();
    expect(balanceButton("刷新余额").title).toBe("刷新余额");
    await advance(180_000);
    await windowEvent("focus");
    expect(ipc.queryProfileBalance.mock.calls).toEqual([["codex", "saved"]]);
    await clickBalance("刷新余额");
    expect(balanceSlot()).toBe(slot);
    expect(balanceButton("刷新余额").disabled).toBe(true);
    expect(container.textContent).toContain("余额 ¥12.34");
    await act(async () => refreshing.resolve(null));
    expect(balanceSlot()).toBe(slot);
    expect(container.textContent).toContain("上次 ¥12.34");
    await advance(4_999);
    expect(balanceButton("重试查询余额").disabled).toBe(true);
    await advance(1);
    await clickBalance("重试查询余额");
    expect(container.textContent).toContain("余额 ¥0.00");
    await advance(180_000);
    expect(ipc.queryProfileBalance.mock.calls).toEqual([
      ["codex", "saved"], ["codex", "saved", true], ["codex", "saved", true],
    ]);
    await windowEvent("blur");
    await advance(120_000);
    expect(container.innerHTML).not.toContain("¥0.00");
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(3);
    await windowEvent("focus");
    await windowEvent("focus");
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(4);
    expect(ipc.queryProfileBalance.mock.calls.at(-1)).toEqual(["codex", "saved"]);
  } finally {
    vi.useRealTimers();
  }
});

test("a failed first read can be retried without exposing failure details", async () => {
  prepareBalance();
  ipc.queryProfileBalance.mockRejectedValueOnce(new Error(fakeKey));
  await balancePanel(false, "antigravity");
  expect(container.textContent).toContain("余额查询失败");
  expect(container.innerHTML).not.toContain(fakeKey);
  await clickBalance("重试查询余额");
  expect(ipc.queryProfileBalance.mock.calls).toEqual([["antigravity", "saved"], ["antigravity", "saved", true]]);
  expect(container.textContent).toContain("余额 ¥0.00");
});

test("a restored balance waits for the new profile list and never queries the old profile", async () => {
  prepareBalance();
  ipc.queryProfileBalance.mockResolvedValueOnce(19.87);
  await balancePanel();
  const previous = container.querySelector('.connection-balance [role="status"]');
  expect(previous.title).toContain("19.87");
  await windowEvent("blur");
  expect(previous.isConnected).toBe(false);
  expectHiddenBalanceSlot();
  expect(container.innerHTML).not.toContain("19.87");
  const refreshed = Promise.withResolvers();
  ipc.listConnectionProfiles.mockReturnValueOnce(refreshed.promise);
  await windowEvent("focus");
  expectHiddenBalanceSlot();
  expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(1);
  await act(async () => refreshed.resolve([{ ...savedBalanceProfile, id: "new", name: "New route" }]));
  expect(ipc.queryProfileBalance.mock.calls).toEqual([["codex", "saved"], ["codex", "new"]]);
  expect(container.textContent).toContain("余额 ¥0.00");
});

test("a hidden workspace or document conceals the balance until both are visible", async () => {
  prepareBalance();
  await balancePanel();
  const visibility = vi.spyOn(document, "visibilityState", "get");
  const setVisibility = value => act(async () => {
    visibility.mockReturnValue(value);
    document.dispatchEvent(new Event("visibilitychange"));
  });
  const setHidden = hidden => act(async () => {
    await new Promise(resolve => {
      const observer = new MutationObserver(() => { observer.disconnect(); resolve(); });
      observer.observe(container, { attributes: true, attributeFilter: ["hidden"] });
      container.hidden = hidden;
    });
  });
  try {
    await setVisibility("hidden");
    expect(container.innerHTML).not.toContain("¥0.00");
    await setHidden(true);
    await setVisibility("visible");
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(1);
    await setHidden(false);
    expect(container.textContent).toContain("余额 ¥0.00");
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(2);
    await setHidden(true);
    expect(container.innerHTML).not.toContain("¥0.00");
  } finally {
    visibility.mockRestore();
  }
});

test("the native foreground check conceals accessible values on minimize, missed focus and stale replies", async () => {
  prepareBalance();
  const hooks = {};
  const stopFocus = vi.fn(), stopResize = vi.fn();
  getCurrentWindow.mockReturnValue({
    onFocusChanged: async fn => { hooks.focus = fn; return stopFocus; },
    onResized: async fn => { hooks.resize = fn; return stopResize; },
  });
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  const advance = () => act(async () => { await vi.advanceTimersByTimeAsync(500); });
  const hasFocus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  Object.defineProperty(window, "__TAURI_INTERNALS__", { configurable: true, value: {} });
  try {
    ipc.balanceWindowActive.mockResolvedValue(false);
    ipc.queryProfileBalance.mockResolvedValue(42.17);
    await balancePanel();
    await vi.dynamicImportSettled();
    expect(ipc.queryProfileBalance).not.toHaveBeenCalled();
    expect(container.textContent).toContain("余额已隐藏");
    hasFocus.mockReturnValue(false);
    ipc.balanceWindowActive.mockResolvedValue(true);
    await act(async () => hooks.focus({ payload: true }));
    expect(container.textContent).toContain("余额 ¥42.17");
    const oldCheck = Promise.withResolvers();
    ipc.balanceWindowActive.mockReturnValueOnce(oldCheck.promise);
    await act(async () => hooks.resize());
    await act(async () => hooks.focus({ payload: false }));
    expect(container.innerHTML).not.toContain("42.17");
    expect(container.querySelector(".connection-balance")).toBeNull();
    await act(async () => oldCheck.resolve(true));
    expect(container.textContent).toContain("余额已隐藏");
    const late = Promise.withResolvers();
    ipc.queryProfileBalance.mockReturnValueOnce(late.promise);
    await advance();
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(2);
    ipc.balanceWindowActive.mockResolvedValue(false);
    await act(async () => hooks.resize());
    await act(async () => late.resolve(73.92));
    expect(container.innerHTML).not.toContain("73.92");
    await windowEvent("focus");
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(2);
    ipc.balanceWindowActive.mockResolvedValue(true);
    await advance();
    await advance();
    expect(container.textContent).toContain("余额 ¥42.17");
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(3);
    ipc.balanceWindowActive.mockRejectedValueOnce(new Error(fakeKey));
    await advance();
    expect(container.innerHTML).not.toContain(fakeKey);
    expect(container.innerHTML).not.toContain("42.17");
    await balancePanel(true);
    const probes = ipc.balanceWindowActive.mock.calls.length;
    await advance();
    expect(ipc.balanceWindowActive).toHaveBeenCalledTimes(probes);
    expect(stopFocus).toHaveBeenCalled();
    expect(stopResize).toHaveBeenCalled();
  } finally {
    hasFocus.mockRestore();
    delete window.__TAURI_INTERNALS__;
    vi.useRealTimers();
  }
});

test("Codex optional context window supports presets, custom token entry, validation, and privacy concealment", async () => {
  const savedRow = {
    id: "codex-1m",
    name: "长上下文",
    keyHint: "sk-12...3456",
    verificationRevision: "rev-1",
    isActive: false,
    hasPendingChanges: false,
    profile: { base_url: preset.baseUrl, model: "gpt-6.3-astra", context_window: 1048576 },
  };
  ipc.listConnectionProfiles.mockResolvedValue([savedRow]);
  await render();

  // Default "新建" leaves contextWindow omitted from payload
  await customForm();
  expect(byId("connection-context-window")).toBeTruthy();
  expect(byId("connection-context-window-custom")).toBeNull();
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenLastCalledWith(
    "codex",
    expect.not.objectContaining({ contextWindow: expect.anything() }),
  );

  // Selecting 1M preset sends contextWindow: 1000000
  await input("connection-api-key", fakeKey);
  await select("connection-context-window", "1000000");
  expect(container.textContent).toContain("model_context_window = 1000000");
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenLastCalledWith(
    "codex",
    expect.objectContaining({ contextWindow: 1000000 }),
  );

  // Selecting custom mode validates range and keeps custom input mounted while typing preset prefixes
  await input("connection-api-key", fakeKey);
  await select("connection-context-window", "custom");
  await input("connection-context-window-custom", "");
  expect(button("保存配置").disabled).toBe(true);
  await input("connection-context-window-custom", "128000");
  expect(byId("connection-context-window-custom")).toBeTruthy();
  await input("connection-context-window-custom", "1280000");
  expect(button("保存配置").disabled).toBe(false);
  await click("保存配置");
  expect(ipc.stageConnectionProvider).toHaveBeenLastCalledWith(
    "codex",
    expect.objectContaining({ contextWindow: 1280000 }),
  );

  // Loading saved profile with non-preset 1048576 populates custom input and conceals in privacy mode
  await select("connection-mode", "codex-1m");
  expect(byId("connection-context-window-custom")?.value).toBe("1048576");
  await render(true);
  expect(byId("connection-context-window-custom")?.value).toBe("");
  expect(container.textContent).not.toContain("model_context_window = 1048576");
});

test("changing installation clears an unsaved key before a new profile can consume it", async () => {
  const show = async label => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="claude-desktop" privacyMode={false} os="windows"
      installation={{ key: label, label, shared: false, multiple: true }} />
  </BusyProvider></FlavorProvider>));
  await show("便携版");
  await customForm();
  expect(Boolean(byId("connection-api-key").value)).toBe(true);
  await show("商店版");
  expect(byId("connection-url").value).toBe(preset.baseUrl);
  expect(Boolean(byId("connection-api-key").value)).toBe(false);
  expect(button("保存配置").disabled).toBe(true);
});

test.each([false, true])("a delayed deletion reply cannot clear another installation's draft or show stale feedback (error %s)", async error => {
  const pendingDelete = Promise.withResolvers();
  ipc.deleteConnectionProfile.mockReturnValueOnce(pendingDelete.promise);
  const row = { id: "profile-one", name: "Primary", keyHint: "****",
    profile: { base_url: preset.baseUrl, model: "saved-model" } };
  ipc.listConnectionProfiles.mockResolvedValue([row]);
  const show = async label => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="claude-desktop" privacyMode={false} os="windows"
      installation={{ key: label, label, shared: false, multiple: true }} />
  </BusyProvider></FlavorProvider>));
  await show("便携版");
  await select("connection-mode", row.id);
  await click("删除配置");
  await click("确认从列表删除");
  await show("商店版");
  expect(byId("connection-model").value).toBe(row.profile.model);
  await act(async () => error ? pendingDelete.reject(new Error()) : pendingDelete.resolve());
  expect(byId("connection-model").value).toBe(row.profile.model);
  expect(container.textContent).not.toContain("已从列表删除");
  expect(container.textContent).not.toContain("删除配置失败");
  expect(ipc.deleteConnectionProfile).toHaveBeenCalledTimes(1);
});

test("status polling notices rotations sharing a key hint without polling balances", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  try {
    const row = { ...savedBalanceProfile, isActive: true, keyHint: "****", verificationRevision: "generation-one" };
    prepareBalance({ ...provider, activeModel: "fixture", savedKeyHint: "****" }, [row]);
    ipc.queryProfileBalance.mockResolvedValueOnce(121.04).mockResolvedValue(9.91);
    await balancePanel();
    expect(container.textContent).toContain("余额 ¥121.04");
    const advance = () => act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    const calls = ipc.getConnectionStatus.mock.calls.length;
    await advance();
    expect(ipc.getConnectionStatus.mock.calls.length).toBeGreaterThan(calls);
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(1);
    ipc.listConnectionProfiles.mockResolvedValue([{ ...row, verificationRevision: "generation-two" }]);
    await advance();
    expect(container.innerHTML).not.toContain("121.04");
    expect(container.textContent).toContain("余额已隐藏");
    await advance();
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(1);
    await clickBalance("显示余额");
    expect(container.textContent).toContain("余额 ¥9.91");
    await advance();
    expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});

test.each([false, true])("stale Linux review rechecks the current desktop before confirmation, running = %s", async running => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  vi.useFakeTimers({toFake:["Date","performance"]});
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.getBuildFlavor.mockResolvedValue({ ...defaultBuild, allowCustomEndpoints: false });
    ipc.getConnectionStatus.mockResolvedValue(officialSaved);
    ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: ["Antigravity"], blocking: true });
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValueOnce("first-review").mockResolvedValueOnce("new-challenge").mockResolvedValueOnce("new-review");
    await act(async () => root.render(<FlavorProvider><BusyProvider>
      <ConnectionsPage lockedClient="antigravity" privacyMode={false} />
    </BusyProvider></FlavorProvider>));
    await click("应用配置");
    await click("我已确认客户端已退出，继续执行");
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    vi.advanceTimersByTime(91_000);
    if (!running) ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: [], blocking: false });
    await click("确认应用");
    if (running) {
      expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
      await click("我已确认客户端已退出，继续执行");
    }
    expect(ipc.confirmConnectionSwitch).toHaveBeenCalledExactlyOnceWith("antigravity", preview.confirmation, ...(running ? ["new-review"] : []));
    expect(ipc.previewConnectionSwitch).toHaveBeenCalledOnce();
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  } finally { agent.mockRestore(); vi.useRealTimers(); }
});

test("Linux pending recovery can obtain manual process approval and retry once", async () => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.getBuildFlavor.mockResolvedValue({ ...defaultBuild, allowCustomEndpoints: false });
    ipc.getConnectionStatus.mockResolvedValue(pending);
    ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: ["Antigravity"], blocking: true });
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValue("recovery-review");
    ipc.recoverConnectionSwitch.mockImplementation(async (_, approval) => {
      if (!approval) throw { code: "process_running", message: fakeKey };
      return "Official";
    });
    await act(async () => root.render(<FlavorProvider><BusyProvider>
      <ConnectionsPage lockedClient="antigravity" privacyMode={false} />
    </BusyProvider></FlavorProvider>));
    await click("恢复未完成的切换");
    await click("我已确认客户端已退出，继续执行");
    expect(ipc.recoverConnectionSwitch).toHaveBeenLastCalledWith("antigravity", "recovery-review");
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    expect(container.innerHTML).not.toContain(fakeKey);
  } finally { agent.mockRestore(); }
});

test("a manual key held at a Linux verification warning is never replayed after the process review expires", async () => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  vi.useFakeTimers({ toFake: ["Date", "performance"] });
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.verifyConnectionPreview.mockResolvedValue(verifyAuthFailed);
    ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: ["Antigravity"], blocking: true });
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValueOnce("approval")
      .mockResolvedValueOnce("new-challenge").mockResolvedValueOnce("new-approval");
    await act(async () => root.render(<FlavorProvider><BusyProvider>
      <ConnectionsPage lockedClient="antigravity" privacyMode={false} />
    </BusyProvider></FlavorProvider>));
    await customForm();
    await click("应用配置");
    await click("我已确认客户端已退出，继续执行");
    expect(byId("connection-api-key").value).toBe("");
    vi.advanceTimersByTime(91_000);
    await click("仍然应用");
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    expect(document.querySelectorAll('[role="alertdialog"]')).toHaveLength(1);
    await click("我已确认客户端已退出，继续执行");
    expect(ipc.confirmConnectionSwitch).toHaveBeenCalledExactlyOnceWith("antigravity", preview.confirmation, "new-approval");
    expect(ipc.verifyConnectionPreview).toHaveBeenCalledOnce();
    expect(ipc.previewConnectionSwitch).toHaveBeenCalledOnce();
  } finally { agent.mockRestore(); vi.useRealTimers(); }
});

test.each(["save", "confirm", "recovery"])("changing the installation during %s never keeps a password, dispatches an old plugin or wedges the new copy", async phase => {
  const old = Promise.withResolvers();
  const plugin = { available: true, supported: true, busyKey: "test:plugin", installed: false, onInspect: vi.fn().mockResolvedValue("install"), onInstall: vi.fn().mockResolvedValue(true) };
  localStorage.setItem("cca.ui.autoInstallPlugin.codex", "true");
  const show = async label => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="codex" privacyMode={false} os="windows"
      installation={{ key: label, label, shared: true, multiple: true }} resolvePlugin={()=>plugin}/>
  </BusyProvider></FlavorProvider>));
  if (phase === "recovery") {
    ipc.getConnectionStatus.mockResolvedValue(pending);
    ipc.recoverConnectionSwitch.mockReturnValueOnce(old.promise);
  } else if (phase === "confirm") {
    ipc.listConnectionProfiles.mockResolvedValue([{ id: "one", name: "Selected", profile: { base_url: preset.baseUrl, model: preset.model } }]);
    ipc.getConnectionStatus.mockResolvedValue(officialSaved);
    ipc.confirmConnectionSwitch.mockReturnValueOnce(old.promise);
  } else ipc.saveConnectionProvider.mockReturnValueOnce(old.promise);
  await show("old");
  if (phase === "recovery") {
    await click("恢复未完成的切换");
    expect(ipc.recoverConnectionSwitch).toHaveBeenCalledOnce();
  } else if (phase === "confirm") {
    await select("connection-mode", "one");
    await click("应用配置");
    expect(ipc.confirmConnectionSwitch).toHaveBeenCalledOnce();
  } else {
    await customForm();
    await click("保存配置");
    expect(ipc.saveConnectionProvider).toHaveBeenCalledOnce();
  }
  ipc.getConnectionStatus.mockResolvedValue(official);
  await show("new");
  await act(async () => old.resolve(phase === "recovery" ? "Official" : phase === "confirm" ? "Provider" : officialSaved));
  expect(byId("connection-api-key").value).toBe("");
  expect(plugin.onInspect).not.toHaveBeenCalled();
  expect(plugin.onInstall).not.toHaveBeenCalled();
  expect(byId("connection-url").closest("fieldset").disabled).toBe(false);
});

test.each(["save", "confirm"])("an installation change before %s settles releases the companion ticket", async mode => {
  const old = Promise.withResolvers();
  const show = async label => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="claude-desktop" syncTarget="claude-code" privacyMode={false}
      installation={{ key: label, label, shared: false, multiple: true }} />
  </BusyProvider></FlavorProvider>));
  const perform = mode === "save" ? ipc.saveConnectionProvider : ipc.confirmConnectionSwitch;
  ipc.stageConnectionProvider.mockImplementation(async client => ({ ...staged, confirmation: client + "-ticket" }));
  ipc.previewConnectionSwitch.mockImplementation(async client => ({ ...preview, confirmation: client + "-ticket" }));
  perform.mockReturnValueOnce(old.promise);
  await show("old");
  await customForm();
  expect(byId("connection-sync-companion").checked).toBe(true);
  await click(mode === "save" ? "保存配置" : "应用配置");
  expect(perform).toHaveBeenCalledExactlyOnceWith("claude-desktop", "claude-desktop-ticket");
  await show("new");
  await act(async () => old.resolve(mode === "save" ? officialSaved : "Provider"));
  expect(perform).toHaveBeenCalledOnce();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledExactlyOnceWith("claude-code-ticket");
});

test("switching copies while waiting for plugin inspection does not launch the old copy's installer", async () => {
  const inspection = Promise.withResolvers();
  const plugin = { available: true, supported: true, busyKey: "test:plugin", installed: false,
    onInspect: vi.fn().mockReturnValue(inspection.promise), onInstall: vi.fn().mockResolvedValue(true) };
  const show = async key => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="codex" privacyMode={false} os="windows"
      installation={{ key, label: key, shared: true, multiple: true }} resolvePlugin={() => plugin} />
  </BusyProvider></FlavorProvider>));
  await show("old");
  await customForm();
  await click("应用配置");
  expect(plugin.onInspect).toHaveBeenCalledOnce();
  await show("new");
  await act(async () => inspection.resolve("install"));
  expect(plugin.onInstall).not.toHaveBeenCalled();
  expect(byId("connection-url").closest("fieldset").disabled).toBe(false);
});

test.each([
  ["进程、安装位置或确认已变化，请重新检查。", "进程确认已失效"],
  ["预览已失效，请重新预览后确认。", "预览已失效"],
])("a rejected native confirmation explains %s without replaying a manual key", async (message, notice) => {
  ipc.confirmConnectionSwitch.mockRejectedValueOnce({ code: "precondition_failed", message });
  await render();
  await customForm();
  await click("应用配置");
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledExactlyOnceWith("codex", preview.confirmation);
  expect(byId("connection-api-key").value).toBe("");
  expect(container.textContent).toContain(notice);
  expect(container.textContent).not.toContain(fakeKey);
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledOnce();
});

test("cancelling a new process check retires the waiting native preview", async () => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  vi.useFakeTimers({ toFake: ["Date", "performance"] });
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.getBuildFlavor.mockResolvedValue({ ...defaultBuild, allowCustomEndpoints: false });
    ipc.getConnectionStatus.mockResolvedValue(officialSaved);
    ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: ["Antigravity"], blocking: true });
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValueOnce("approval")
      .mockResolvedValueOnce("new-challenge");
    await act(async () => root.render(<FlavorProvider><BusyProvider>
      <ConnectionsPage lockedClient="antigravity" privacyMode={false} />
    </BusyProvider></FlavorProvider>));
    await click("应用配置");
    await click("我已确认客户端已退出，继续执行");
    vi.advanceTimersByTime(91_000);
    await click("确认应用");
    await click("取消");
    expect(ipc.discardConnectionPreview).toHaveBeenCalledExactlyOnceWith(preview.confirmation);
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    expect(button("确认应用")).toBeUndefined();
  } finally { agent.mockRestore(); vi.useRealTimers(); }
});

test.each([false, true])("a stale failed save after switching installations refreshes the active copy, back = %s", async back => {
  const old = Promise.withResolvers();
  ipc.saveConnectionProvider.mockReturnValueOnce(old.promise);
  const show = async key => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="codex" privacyMode={false}
      installation={{ key, label: key, shared: true, multiple: true }} />
  </BusyProvider></FlavorProvider>));
  await show("old");
  await customForm();
  await click("保存配置");
  await show("new");
  if (back) await show("old");
  const prior = ipc.getConnectionStatus.mock.calls.length;
  await act(async () => old.reject({ code: "unsafe_path", message: fakeKey }));
  expect(ipc.getConnectionStatus.mock.calls.length).toBeGreaterThan(prior);
  expect(byId("connection-url").closest("fieldset").disabled).toBe(false);
  expect(container.querySelector('[role="alert"]')).toBeNull();
});

test.each([true, false])("a settled import releases the consumed request after switching copies, success = %s", async success => {
  const old = Promise.withResolvers();
  ipc.confirmConnectionSwitch.mockReturnValueOnce(old.promise);
  ipc.getConnectionStatus.mockResolvedValue(provider);
  ipc.previewConnectionImport.mockResolvedValue({ ...preview, from: "Provider", to: "Official" });
  const pendingImport = { id: "request-id", kind: "official", client: "codex", previewOnOpen: true };
  const onBegin = vi.fn();
  const onDismiss = vi.fn();
  const show = async key => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="codex" privacyMode={false} pendingImport={pendingImport}
      onBeginImportConfirm={onBegin} onDismissImport={onDismiss}
      installation={{ key, label: key, shared: true, multiple: true }} />
  </BusyProvider></FlavorProvider>));
  await show("old");
  await click("确认切换");
  expect(onBegin).toHaveBeenCalledExactlyOnceWith("request-id");
  await show("new");
  expect(onDismiss).not.toHaveBeenCalled();
  await act(async () => success ? old.resolve("Official") : old.reject({ code: "unsafe_path", message: fakeKey }));
  expect(onDismiss).toHaveBeenCalledExactlyOnceWith("request-id");
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledOnce();
  expect(ipc.previewConnectionImport).toHaveBeenCalledOnce();
  expect(container.innerHTML).not.toContain(fakeKey);
});

test("a waiting process prompt is retired as soon as the selected installation changes", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...defaultBuild, allowCustomEndpoints: false });
  ipc.getConnectionStatus.mockResolvedValue(officialSaved);
  ipc.checkAppProcesses.mockResolvedValue({ runningProcesses: ["Antigravity"], blocking: true });
  const show = async key => act(async () => root.render(<FlavorProvider><BusyProvider>
    <ConnectionsPage lockedClient="antigravity" privacyMode={false}
      installation={{ key, label: key, shared: true, multiple: true }} />
  </BusyProvider></FlavorProvider>));
  await show("old");
  await click("应用配置");
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  await show("new");
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});
