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
const official = { slot: "Official", hasSavedProvider: false, recoveryPending: false };
const provider = { slot: "Provider", hasSavedProvider: true, recoveryPending: false };
const pending = { slot: null, hasSavedProvider: true, recoveryPending: true };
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
  ipc.getConnectionStatus.mockResolvedValue(official);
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

test("custom save clears the password before the reply, verifies the key, and auto-confirms once when valid", async () => {
  const previewDeferred = Promise.withResolvers();
  const verifyDeferred = Promise.withResolvers();
  ipc.previewConnectionSwitch.mockReturnValue(previewDeferred.promise);
  ipc.verifyConnectionPreview.mockReturnValue(verifyDeferred.promise);
  await render();
  // On official slot with no saved provider, official option & 切回官方默认 button are omitted and provider form renders directly.
  expect(byId("connection-mode")).toBeNull();
  expect(button("切回官方默认")).toBeUndefined();
  await customForm();
  expect(byId("connection-api-key").type).toBe("password");
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(button("保存配置").disabled).toBe(false);
  await click("保存配置");
  expect(byId("connection-api-key").value).toBe("");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("codex", expect.objectContaining({
    kind:"provider", baseUrl:preset.baseUrl, model:"test-model", apiKey:fakeKey,
  }));
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await act(async () => previewDeferred.resolve(preview));
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledWith("codex", preview.confirmation);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.innerHTML).not.toContain(preview.confirmation);
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await act(async () => verifyDeferred.resolve(verifyOk));
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["codex", preview.confirmation]]);
  expect(applied).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("密钥验证通过（88 ms）");
  expect(container.textContent).toContain("已切换至第三方 API");
  expect(container.innerHTML).not.toContain(fakeKey);
});

test("failed key verification blocks writing and opens a confirmation dialog with cancel and force-save actions", async () => {
  ipc.verifyConnectionPreview.mockResolvedValue(verifyAuthFailed);
  await render();
  await customForm();
  await click("保存配置");
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledWith("codex", preview.confirmation);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  expect(container.textContent).toContain("接口验证未通过，是否仍要保存？");
  expect(container.textContent).toContain("HTTP 401");
  expect(container.textContent).toContain(host);
  expect(container.innerHTML).not.toContain(preview.confirmation);
  expect(container.innerHTML).not.toContain(fakeKey);

  // Privacy mode hides target host in the warning dialog.
  await render(true);
  expect(container.innerHTML).not.toContain(host);
  expect(container.textContent).toContain("目标主机　已隐藏");
  await render(false);

  // Clicking 返回修改 discards the staged ticket and never writes.
  await click("返回修改");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();

  // Clicking 仍然保存 commits the staged ticket once (even when verification threw a network error).
  ipc.verifyConnectionPreview.mockRejectedValueOnce({ code: "timeout", message: fakeKey });
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  expect(container.textContent).toContain("接口连接超时");
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  const forceBtn = button("仍然保存");
  await act(async () => { forceBtn.click(); forceBtn.click(); });
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["codex", preview.confirmation]]);
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(applied).toHaveBeenCalledTimes(1);
});

test("locked release offers only configured lines, including their Claude model mapping; official and saved slots need no key", async () => {
  ipc.getBuildFlavor.mockResolvedValue({...community, allowCustomEndpoints:false, defaultPresetId:preset.id, presets:[preset]});
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await render();
  await select("connection-client", "claude-code");
  expect(byId("connection-mode").dataset.value).toBe("provider");
  expect((await readOptions("connection-mode")).map((o) => o.dataset.value)).toEqual(["provider", "savedProvider"]);
  expect(byId("connection-url")).toBeNull();
  expect(await readOptions("connection-preset")).toHaveLength(1);
  expect(byId("connection-preset").textContent.trim()).toBe("测试线路");
  ipc.verifyConnectionPreview.mockResolvedValueOnce(verifyAuthFailed);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("claude-code", expect.objectContaining({
    kind:"provider", baseUrl:preset.baseUrl, model:preset.model, sonnetModel:preset.sonnetModel, apiKey:fakeKey,
  }));
  await click("返回修改");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  await select("connection-mode","savedProvider");
  await click("预览变更");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("claude-code",{kind:"savedProvider"});
  // On Provider slot, 切回官方默认 lives on the status bar rather than as a fake dropdown mode.
  await click("切回官方默认");
  expect(ipc.previewConnectionSwitch).toHaveBeenLastCalledWith("claude-code",{kind:"official"});
});

test("empty locked release and a failed policy read both permit official with an unrecognized local slot", async () => {
  ipc.getBuildFlavor.mockRejectedValueOnce(new Error(fakeKey)).mockResolvedValue({...community, allowCustomEndpoints:false});
  ipc.getConnectionStatus.mockResolvedValue({slot:null,hasSavedProvider:false,recoveryPending:false});
  await render();
  expect(container.textContent).toContain("外部配置未识别");
  expect(byId("connection-mode")).toBeNull();
  expect(button("切回官方默认").disabled).toBe(false);
  expect(container.innerHTML).not.toContain(fakeKey);
  await click("重新读取线路");
  expect(button("切回官方默认").disabled).toBe(false);
  await select("connection-client","claude-desktop");
  await click("切回官方默认");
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
  expect(container.textContent).toContain("官方账号");
  expect(button("切回官方默认")).toBeUndefined();
  expect(container.querySelector('[role="alert"]')).toBeNull();
});

test("switching clients or editing a route disposes stale native previews even when the reply arrives later", async () => {
  const old = Promise.withResolvers();
  ipc.previewConnectionSwitch.mockReturnValueOnce(old.promise);
  await render();
  // On official slot with no saved provider, official option & 切回官方默认 button are omitted and provider form renders directly.
  expect(byId("connection-mode")).toBeNull();
  expect(button("切回官方默认")).toBeUndefined();
  await customForm();
  await click("保存配置");
  await select("connection-client","claude-desktop");
  await act(async () => old.resolve({...preview,confirmation:"stale-ticket"}));
  expect(ipc.verifyConnectionPreview).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith("stale-ticket");
  ipc.verifyConnectionPreview.mockResolvedValueOnce(verifyAuthFailed);
  await customForm();
  await click("保存配置");
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  await input("connection-model","different");
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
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
  expect(container.textContent).toContain("第三方 API");
  expect(button("恢复未完成的切换")).toBeUndefined();
  await click("切回官方默认");
  await act(async () => root.render(null));
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
});

test("failed preview and expired confirmation never expose raw transport details or retain a reusable ticket", async () => {
  ipc.previewConnectionSwitch.mockRejectedValueOnce(new Error(fakeKey)).mockResolvedValue(preview);
  ipc.confirmConnectionSwitch.mockRejectedValue(JSON.stringify({code:"precondition_failed",message:fakeKey}));
  await render();
  // On official slot with no saved provider, official option & 切回官方默认 button are omitted and provider form renders directly.
  expect(byId("connection-mode")).toBeNull();
  expect(button("切回官方默认")).toBeUndefined();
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
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
  expect(applied).not.toHaveBeenCalled();
});

test("a write finishing after navigation refreshes the remounted view and publishes its audit refresh once", async () => {
  const committed = Promise.withResolvers();
  ipc.confirmConnectionSwitch.mockReturnValue(committed.promise);
  await render();
  await customForm();
  await click("保存配置");
  await act(async () => root.render(null));
  await render();
  expect(container.textContent).toContain("官方账号");
  ipc.getConnectionStatus.mockResolvedValue(provider);
  await act(async () => committed.resolve("Provider"));
  expect(container.textContent).toContain("第三方 API");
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
  expect(button("预览切回官方")).toBeTruthy();
  ipc.previewConnectionSwitch.mockResolvedValue({...preview, from:"Provider",to:"Official",providerHost:null});
  await click("预览切回官方");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("codex",{kind:"official"});
  expect(ipc.recoverConnectionSwitch).not.toHaveBeenCalled();
  expect(container.textContent).toContain("第三方 API → 官方订阅");
  await click("取消预览");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  await click("预览切回官方");
  ipc.confirmConnectionSwitch.mockResolvedValue("Official");
  ipc.getConnectionStatus.mockResolvedValue({...official,hasSavedProvider:true});
  await click("确认切换");
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledWith("codex",preview.confirmation);
  expect(button("预览切回官方")).toBeUndefined();
  expect(container.textContent).toContain("已切换至官方订阅");
});

test("Antigravity client supports OpenAI and GenAI wire protocols without Claude role fields", async () => {
  const agPreview = {
    from: "Official",
    to: "Provider",
    confirmation: "ag-preview-ticket",
    providerHost: host,
    synchronizeHistory: false,
    files: [["config.json", "Create"]],
    fields: [
      { file: "config.json", field: "gateway.enabled" },
      { file: "config.json", field: "gateway.url" },
      { file: "config.json", field: "gateway.wireProtocol" },
      { file: "config.json", field: "gateway.apiKey" },
      { file: "config.json", field: "models.defaultModelId" },
    ],
  };
  ipc.previewConnectionSwitch.mockResolvedValue(agPreview);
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
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith(
    "antigravity",
    expect.objectContaining({
      kind: "provider",
      baseUrl: preset.baseUrl,
      model: "gemini-4-carbon",
      apiKey: fakeKey,
      wireProtocol: "genai",
    }),
  );
  expect(ipc.verifyConnectionPreview).toHaveBeenCalledWith("antigravity", agPreview.confirmation);
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledWith("antigravity", agPreview.confirmation);
});

test("Claude Desktop companion sync verifies, cancels via dialog on failure, confirms both targets, and degrades gracefully on companion preview failure", async () => {
  const desktopPreview = {
    from: "Official",
    to: "Provider",
    confirmation: "desktop-ticket",
    providerHost: host,
    synchronizeHistory: false,
    files: [["claude_desktop_config.json", "Update"]],
    fields: [{ file: "claude_desktop_config.json", field: "deploymentMode" }],
  };
  const codePreview = {
    from: "Official",
    to: "Provider",
    confirmation: "code-ticket",
    providerHost: host,
    synchronizeHistory: false,
    files: [["settings.json", "Create"]],
    fields: [{ file: "settings.json", field: "env.ANTHROPIC_BASE_URL" }],
  };
  ipc.previewConnectionSwitch.mockImplementation(async (target) =>
    target === "claude-desktop" ? desktopPreview : codePreview,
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
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledTimes(2);
  expect(ipc.previewConnectionSwitch).toHaveBeenNthCalledWith(
    1,
    "claude-desktop",
    expect.objectContaining({ kind: "provider", baseUrl: preset.baseUrl, model: "claude-sonnet-5-5", apiKey: fakeKey }),
  );
  expect(ipc.previewConnectionSwitch).toHaveBeenNthCalledWith(
    2,
    "claude-code",
    expect.objectContaining({ kind: "provider", baseUrl: preset.baseUrl, model: "claude-sonnet-5-5", apiKey: fakeKey }),
  );
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  expect(container.innerHTML).not.toContain(fakeKey);
  expect(container.innerHTML).not.toContain("desktop-ticket");
  expect(container.innerHTML).not.toContain("code-ticket");

  await click("返回修改");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith("desktop-ticket");
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith("code-ticket");

  // When verification succeeds, one-click save commits BOTH targets immediately.
  ipc.verifyConnectionPreview.mockResolvedValue(verifyOk);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([
    ["claude-desktop", "desktop-ticket"],
    ["claude-code", "code-ticket"],
  ]);
  expect(container.textContent).toContain("已同步切换 Claude 桌面端与 Claude Code");

  // If Claude Code preview fails, Claude Desktop still verifies and commits with a clear warning.
  ipc.previewConnectionSwitch.mockImplementation(async (target) => {
    if (target === "claude-code") throw { code: "precondition_failed", message: "conflict" };
    return desktopPreview;
  });
  ipc.confirmConnectionSwitch.mockClear();
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["claude-desktop", "desktop-ticket"]]);
  expect(container.textContent).toContain("Claude Code 预检未通过");

  // Unchecking companion sync targets only Claude Desktop.
  ipc.previewConnectionSwitch.mockClear();
  ipc.previewConnectionSwitch.mockResolvedValue(desktopPreview);
  await act(async () => byId("connection-sync-companion").click());
  expect(byId("connection-sync-companion").checked).toBe(false);
  await input("connection-api-key", fakeKey);
  await click("保存配置");
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledTimes(1);
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledWith("claude-desktop", expect.any(Object));
});
