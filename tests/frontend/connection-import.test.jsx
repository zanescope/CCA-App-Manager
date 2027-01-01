import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { flavorId as defaultFlavorId } from "../../compatibility/policy.json";
import React, { act, Profiler, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "../../src/app/App";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { ClientConnections } from "../../src/features/connections/ClientConnections";
import { useWorkbench } from "../../src/app/useWorkbench";
import { BusyProvider } from "../../src/shared/BusyButton";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
vi.mock("../../src/app/useWorkbench");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const host = "api.fixture.test";
const apiKey = "local-key-fixture-8bfdc4";
const provider = { id: "import-A", kind: "provider", client: "claude-code", providerHost: host };
const official = { id: "import-B", kind: "official", client: "codex", providerHost: null };
const preview = {
  from: "Official", to: "Provider", confirmation: "private-import-receipt", providerHost: host,
  synchronizeHistory: false, files: [["settings.json", "Update"]], fields: [{ file: "settings.json", field: "env" }],
};
let root, element, wake, latest, refreshAudit;
const button = name =>
  [...element.querySelectorAll("button")].find(
    b => b.textContent === name || b.getAttribute("aria-label") === name,
  );
const password = () => element.querySelector('.connection-layout input[type="password"]');
const external = () => element.querySelector('[aria-label="外部连接请求"]');
const diff = () => element.querySelector('[aria-label="变更预览"]');
async function render(onCommit = () => {}) {
  await act(async () => root.render(<StrictMode><Profiler id="workbench" onRender={onCommit}><BusyProvider><App /></BusyProvider></Profiler></StrictMode>));
}
async function click(name) {
  const target = button(name);
  expect(target).toBeTruthy();
  await act(async () => target.click());
}
async function openImportTool(name) {
  const trigger = button("更多配置操作");
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  expect(button(name)).toBeUndefined();
  await click("更多配置操作");
  const item = button(name);
  expect(item.closest('[role="menu"]')?.getAttribute("aria-label")).toBe("更多配置操作");
  expect(item.getAttribute("role")).toBe("menuitem");
  expect(item.getAttribute("aria-haspopup")).toBe("dialog");
  await click(name);
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  expect(element.querySelector('[role="menu"][aria-label="更多配置操作"]')).toBeNull();
  expect(element.querySelector('[role="dialog"]')).toBeTruthy();
}
async function openPortal(label = portal.displayName) {
  await click("高级工具");
  await click(label);
}
async function enterKey() {
  await act(async () => {
    const input = password();
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, apiKey);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
async function arrive(descriptor) {
  latest = descriptor;
  await act(async () => { wake(); });
}
beforeEach(() => {
  vi.resetAllMocks();
  latest = null;
  refreshAudit = vi.fn();
  useWorkbench.mockReturnValue({
    notifications: [], lifecycle: { scan: null }, localization: {},
    verification: { apiKey: "", baseUrl: "", protocol: "openai", allowSameOriginRedirects: false },
    audit: { auditLogs: [], refreshAuditLogs: refreshAudit },
  });
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.checkAppProcesses.mockResolvedValue({ blocking: false, runningProcesses: [], guidance: "" });
  ipc.getPrivacyMode.mockResolvedValue(false);
  ipc.getCcSwitchImportEnabled.mockResolvedValue(false);
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(null);
  ipc.openCcSwitchDefaultApps.mockResolvedValue();
  ipc.setCcSwitchImportEnabled.mockResolvedValue();
  ipc.setPrivacyMode.mockResolvedValue();
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false });
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: false, allowedEndpointHosts: [host], presets: [] });
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Official", hasSavedProvider: false, recoveryPending: false });
  ipc.listConnectionProfiles.mockResolvedValue([]);
  ipc.listenConnectionImport.mockImplementation(async callback => { wake = callback; return () => {}; });
  ipc.getPendingConnectionImport.mockImplementation(async () => latest);
  ipc.discardConnectionImport.mockImplementation(async id => {
    if (latest?.id !== id) return false;
    latest = null;
    return true;
  });
  ipc.previewConnectionImport.mockResolvedValue(preview);
  ipc.discardConnectionPreview.mockResolvedValue(true);
  ipc.confirmConnectionSwitch.mockResolvedValue("Provider");
  element = document.createElement("div");
  document.body.append(element);
  root = createRoot(element);
});
afterEach(async () => {
  await act(async () => root.unmount());
  element.remove();
});

test("the single CC Switch menu entry opens the current settings without changing them", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  await render();
  await click("Codex");
  for (const enabled of [false, true]) {
    // Ignore the independent startup check and simulate a changed preference between opens.
    ipc.getCcSwitchImportEnabled.mockClear().mockResolvedValue(enabled);
    ipc.getCcSwitchDefaultStatus.mockClear().mockResolvedValue(enabled);
    await click("更多配置操作");
    const entries = [...element.querySelectorAll('[role="menuitem"]')].map(item => item.textContent);
    expect(entries.filter(label => label.includes("CC Switch"))).toEqual(["CC Switch 配置导入"]);
    expect(ipc.getCcSwitchImportEnabled).not.toHaveBeenCalled();
    expect(ipc.getCcSwitchDefaultStatus).not.toHaveBeenCalled();
    await click("CC Switch 配置导入");
    const dialog = element.querySelector('[role="dialog"]');
    expect(ipc.getCcSwitchImportEnabled).toHaveBeenCalled();
    expect(dialog.textContent).toContain(enabled ? "已接管" : "未接管");
    expect(dialog.contains(button(enabled ? "撤销接管" : "开启接管"))).toBe(true);
    expect(button(enabled ? "开启接管" : "撤销接管")).toBeUndefined();
    expect(dialog.querySelector('[role="switch"], input[type="checkbox"]')).toBeNull();
    expect(Boolean(dialog.querySelector('input[aria-label="CC Switch 供应商链接"]'))).toBe(enabled);
    await act(async () => dialog.querySelector('button[aria-label="关闭对话框"]').click());
    expect(element.querySelector('[role="dialog"]')).toBeNull();
    expect(document.activeElement === button("更多配置操作")).toBe(true);
    expect(ipc.setCcSwitchImportEnabled).not.toHaveBeenCalled();
    expect(ipc.openCcSwitchDefaultApps).not.toHaveBeenCalled();
  }
});

test("the connection step opts in to CC Switch imports and hands only public fields to the native preview", async () => {
  const link = () => element.querySelector('input[aria-label="CC Switch 供应商链接"]');
  let enabled = false;
  ipc.getCcSwitchImportEnabled.mockImplementation(async () => enabled);
  ipc.setCcSwitchImportEnabled.mockImplementation(async value => { enabled = value; });
  ipc.queueCcSwitchImport.mockImplementation(async () => { latest = provider; wake(); });
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  await render();
  await click("Codex");
  expect(button("更多配置操作").closest('[aria-label="第 3 步：配置接口"]')).toBeTruthy();
  expect(ipc.setCcSwitchImportEnabled).not.toHaveBeenCalled();
  await openImportTool("CC Switch 配置导入");
  expect(link()).toBeNull();
  await click("开启接管");
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[true]]);
  const pasted = link();
  expect(pasted.type).toBe("password");
  pasted.value = "ccswitch://v1/import?" + new URLSearchParams({
    resource: "provider", app: "claude", endpoint: "https://" + host, model: "test-model",
    usageScript: "ignored-script", enabled: "true",
  });
  await click("导入配置");
  expect(pasted.value).toBe("");
  expect(ipc.queueCcSwitchImport.mock.calls).toEqual([[{
    app: "claude", endpoint: "https://" + host, model: "test-model",
  }]]);
  expect(external().textContent).toContain("Claude Code · 服务商 API");
  expect(password().value).toBe("");
  expect(element.innerHTML).not.toContain(apiKey);
  expect(button("预览变更").disabled).toBe(true);
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await click("关闭导入");
  await openImportTool("CC Switch 配置导入");
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[true]]);
  const field = link();
  field.value = apiKey;
  await click("导入配置");
  expect(field.value).toBe("");
  expect(element.textContent).toContain("链接无效");
  expect(ipc.queueCcSwitchImport).toHaveBeenCalledTimes(1);
  field.value = apiKey;
  await click("撤销接管");
  expect(ipc.setCcSwitchImportEnabled).toHaveBeenLastCalledWith(false);
  expect(field.value).toBe("");
  expect(link()).toBeNull();
});

test("startup warns once about a lost CC Switch association and rechecks after returning from settings", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: null, branding: { ...brand, appName: "Demo 工作台" } });
  ipc.getCcSwitchImportEnabled.mockResolvedValue(true);
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(false);
  await render();
  expect(element.textContent).toContain("CC Switch");
  expect(element.textContent.match(/接管已失效/g)).toHaveLength(1);
  expect(element.textContent).toContain("「链接类型」中搜 CCSWITCH（无空格），选择「Demo 工作台」");
  expect(element.textContent).toContain("链接可能含密钥");
  expect(ipc.getCcSwitchImportEnabled).toHaveBeenCalledTimes(1);
  expect(ipc.getCcSwitchDefaultStatus).toHaveBeenCalledTimes(1);
  expect(ipc.openCcSwitchDefaultApps).not.toHaveBeenCalled();
  await click("重新设置");
  expect(ipc.openCcSwitchDefaultApps).toHaveBeenCalledTimes(1);
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(element.textContent).toContain("接管已失效");
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(true);
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(element.textContent).not.toContain("接管已失效");
  expect(button("重新设置")).toBeUndefined();
  expect(ipc.openCcSwitchDefaultApps).toHaveBeenCalledTimes(1);
  expect(ipc.setCcSwitchImportEnabled).not.toHaveBeenCalled();
});

test.each([
  ["disabled", false, false],
  ["current", true, true],
  ["unsupported", true, null],
  ["status read failed", true, new Error(apiKey)],
  ["preference read failed", new Error(apiKey), false],
])("startup skips the CC Switch warning when %s", async (_case, enabled, status) => {
  if (enabled instanceof Error) ipc.getCcSwitchImportEnabled.mockRejectedValue(enabled);
  else ipc.getCcSwitchImportEnabled.mockResolvedValue(enabled);
  if (status instanceof Error) ipc.getCcSwitchDefaultStatus.mockRejectedValue(status);
  else ipc.getCcSwitchDefaultStatus.mockResolvedValue(status);
  await render();
  expect(element.textContent).not.toContain("接管已失效");
  expect(button("重新设置")).toBeUndefined();
  expect(element.innerHTML).not.toContain(apiKey);
  if (enabled !== true) expect(ipc.getCcSwitchDefaultStatus).not.toHaveBeenCalled();
  expect(ipc.openCcSwitchDefaultApps).not.toHaveBeenCalled();
  expect(ipc.setCcSwitchImportEnabled).not.toHaveBeenCalled();
});

test("a failed settings launch is safe to retry and dismissing the warning lasts until restart", async () => {
  ipc.getCcSwitchImportEnabled.mockResolvedValue(true);
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(false);
  ipc.openCcSwitchDefaultApps.mockRejectedValueOnce(new Error(apiKey));
  await render();
  await click("重新设置");
  expect(element.textContent).toContain("无法打开设置");
  expect(element.textContent).toContain("选择「CCA-App-Manager」");
  expect(element.innerHTML).not.toContain(apiKey);
  await click("重新设置");
  expect(ipc.openCcSwitchDefaultApps).toHaveBeenCalledTimes(2);
  expect(element.textContent).not.toContain("无法打开设置");
  await click("关闭本次接管提醒");
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(element.textContent).not.toContain("接管已失效");
  expect(ipc.setCcSwitchImportEnabled).not.toHaveBeenCalled();
  await act(async () => root.render(null));
  await render();
  expect(element.textContent).toContain("接管已失效");
});

test("a slow association check cannot revive the warning after a newer check finds the manager", async () => {
  ipc.getCcSwitchImportEnabled.mockResolvedValue(true);
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(false);
  await render();
  const late = Promise.withResolvers();
  ipc.getCcSwitchDefaultStatus.mockReturnValueOnce(late.promise).mockResolvedValue(true);
  await act(async () => window.dispatchEvent(new Event("focus")));
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(element.textContent).not.toContain("接管已失效");
  await act(async () => late.resolve(false));
  expect(element.textContent).not.toContain("接管已失效");
});

test("disabling CC Switch import clears the startup warning without opening Windows settings", async () => {
  let enabled = true;
  ipc.getCcSwitchImportEnabled.mockImplementation(async () => enabled);
  ipc.setCcSwitchImportEnabled.mockImplementation(async value => { enabled = value; });
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(false);
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  await render();
  expect(element.textContent).toContain("接管已失效");
  await click("Codex");
  await openImportTool("CC Switch 配置导入");
  expect(ipc.setCcSwitchImportEnabled).not.toHaveBeenCalled();
  expect(element.textContent).toContain("接管已失效");
  await click("撤销接管");
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[false]]);
  expect(element.textContent).toContain("已停止接收导入链接");
  expect(button("打开 Windows 设置")).toBeUndefined();
  expect(element.textContent).not.toContain("接管已失效");
  expect(button("重新设置")).toBeUndefined();
  expect(ipc.openCcSwitchDefaultApps).not.toHaveBeenCalled();
});

test("Windows default-app selection is separate from consent and reflects the OS choice on return", async () => {
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(false);
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  await render();
  await click("Codex");
  await openImportTool("CC Switch 配置导入");
  const dialog = element.querySelector('[role="dialog"]');
  expect(dialog.textContent).toContain("未接管");
  expect(button("打开 Windows 设置")).toBeUndefined();
  await click("开启接管");
  expect(element.querySelector('[role="dialog"]')).toBe(dialog);
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[true]]);
  expect(dialog.textContent).toContain("选择「CCA-App-Manager」");
  expect(dialog.textContent).toContain("待设置默认应用");
  expect(ipc.openCcSwitchDefaultApps).not.toHaveBeenCalled();
  await click("打开 Windows 设置");
  expect(ipc.openCcSwitchDefaultApps).toHaveBeenCalledTimes(1);
  expect(dialog.textContent).toContain("待设置默认应用");
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(true);
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(dialog.textContent).toContain("已接管");
  expect(button("打开 Windows 设置")).toBeUndefined();
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[true]]);
  await click("撤销接管");
  expect(element.querySelector('[role="dialog"]')).toBe(dialog);
  expect(dialog.textContent).toContain("未接管");
  expect(button("开启接管")).toBeTruthy();
  expect(button("导入配置")).toBeUndefined();
  expect(dialog.textContent).toContain("Windows 仍会用本应用打开链接");
  expect(dialog.textContent).toContain("选择「CC Switch」");
  expect(ipc.openCcSwitchDefaultApps).toHaveBeenCalledTimes(1);
  await click("打开 Windows 设置");
  expect(ipc.openCcSwitchDefaultApps).toHaveBeenCalledTimes(2);
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(false);
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(button("打开 Windows 设置")).toBeUndefined();
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[true], [false]]);
  expect(ipc.importProvidedProfile).not.toHaveBeenCalled();
});

test("Windows guidance distinguishes the branded application name from the link type", async () => {
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(false);
  ipc.getBuildFlavor.mockResolvedValue({
    ...locked, allowCustomEndpoints: true, clientPortal: null, branding: { ...brand, appName: "Demo 工作台" },
  });
  await render();
  await click("Codex");
  await openImportTool("CC Switch 配置导入");
  await click("开启接管");
  const dialog = element.querySelector('[role="dialog"]');
  expect(dialog.textContent).toContain("链接类型中搜索 CCSWITCH（无空格）");
  expect(dialog.textContent).toContain("选择「Demo 工作台」并确认");
  expect(dialog.textContent).toContain("无需更改 CCA");
  expect(dialog.textContent).toContain("链接中的 API 密钥");
  expect(dialog.textContent).not.toContain("CCA-App-Manager");
  expect(ipc.openCcSwitchDefaultApps).not.toHaveBeenCalled();
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[true]]);
});

test("a failed CC Switch preference write keeps import disabled without reflecting private errors", async () => {
  ipc.setCcSwitchImportEnabled.mockRejectedValueOnce(new Error(apiKey));
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  await render();
  await click("Codex");
  await openImportTool("CC Switch 配置导入");
  await click("开启接管");
  const dialog = element.querySelector('[role="dialog"]');
  expect(dialog.textContent).toContain("未接管");
  expect(element.textContent).toContain("未能保存 CC Switch 导入设置");
  expect(element.innerHTML).not.toContain(apiKey);
  expect(button("导入配置")).toBeUndefined();
  await click("开启接管");
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[true], [true]]);
  expect(dialog.textContent).not.toContain("未能保存 CC Switch 导入设置");
  expect(dialog.textContent).toContain("已开启");
  expect(button("导入配置")).toBeTruthy();
});

test("retrying a failed CC Switch read never grants consent", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  await render();
  await click("Codex");
  ipc.getCcSwitchImportEnabled.mockRejectedValue(new Error(apiKey));
  await openImportTool("CC Switch 配置导入");
  const dialog = element.querySelector('[role="dialog"]');
  expect(dialog.textContent).toContain("无法读取 CC Switch 导入设置");
  expect(element.innerHTML).not.toContain(apiKey);
  expect(button("导入配置")).toBeUndefined();
  ipc.getCcSwitchImportEnabled.mockResolvedValue(false);
  await click("重试读取");
  expect(dialog.textContent).toContain("未接管");
  expect(ipc.setCcSwitchImportEnabled).not.toHaveBeenCalled();
  await click("开启接管");
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[true]]);
  expect(button("导入配置")).toBeTruthy();
  expect(dialog.textContent).not.toContain("Windows");
});

test("a failed CC Switch revocation retains the active state until a successful retry", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  ipc.getCcSwitchImportEnabled.mockResolvedValue(true);
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(true);
  ipc.setCcSwitchImportEnabled.mockRejectedValueOnce(new Error(apiKey));
  await render();
  await click("Codex");
  await openImportTool("CC Switch 配置导入");
  await click("撤销接管");
  const dialog = element.querySelector('[role="dialog"]');
  expect(dialog.textContent).toContain("未能保存 CC Switch 导入设置");
  expect(dialog.textContent).toContain("已接管");
  expect(button("导入配置")).toBeTruthy();
  expect(button("打开 Windows 设置")).toBeUndefined();
  expect(element.innerHTML).not.toContain(apiKey);
  await click("撤销接管");
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[false], [false]]);
  expect(dialog.textContent).toContain("未接管");
  expect(button("导入配置")).toBeUndefined();
  expect(button("打开 Windows 设置")).toBeTruthy();
  expect(ipc.openCcSwitchDefaultApps).not.toHaveBeenCalled();
});

test("sync reads the checked sources only, deduplicates routes and never reuses the current key", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  const one = { base_url: "https://first.fixture.test/v1", model: "model-one" };
  const two = { base_url: "https://second.fixture.test/v1", model: "model-two" };
  ipc.discoverConnectionProfiles.mockImplementation(async (_client, source) =>
    source === "local" ? [one] : [{ ...one }, two]);
  await render();
  await click("Codex");
  await enterKey();
  await openImportTool("同步已有配置");
  const sources = () => [...element.querySelectorAll('[aria-label="同步来源"] input')];
  expect(sources().map(input => input.closest("label").textContent)).toEqual(["本地配置文件", "CC Switch兼容配置"]);
  expect(sources().map(input => input.checked)).toEqual([true, true]);
  expect(ipc.discoverConnectionProfiles).not.toHaveBeenCalled();
  await act(async () => sources().forEach(input => input.click()));
  expect(button("开始同步").disabled).toBe(true);
  await click("取消");
  expect(document.activeElement === button("更多配置操作")).toBe(true);
  await openImportTool("同步已有配置");
  expect(sources().map(input => input.checked)).toEqual([true, true]);
  await click("开始同步");
  expect(ipc.discoverConnectionProfiles.mock.calls).toEqual([["codex", "local"], ["codex", "ccSwitch"]]);
  expect(element.querySelector("#connection-url").value).toBe(one.base_url);
  expect(element.querySelector("#connection-model").value).toBe(one.model);
  expect(password().value).toBe("");
  expect(button("保存配置").disabled).toBe(true);
  await click("已保存的配置列表");
  const drafts = [...element.querySelectorAll('[role="option"]')].filter(b => b.textContent.includes("待补密钥"));
  expect(drafts.length).toBe(2);
  await act(async () => drafts[1].click());
  expect(element.querySelector("#connection-model").value).toBe(two.model);
  await click("隐私模式：已关闭");
  expect(element.innerHTML).not.toContain("second.fixture.test");
  expect(element.innerHTML).not.toContain(two.model);
  await openImportTool("同步已有配置");
  await act(async () => sources()[1].click());
  await click("开始同步");
  expect(ipc.discoverConnectionProfiles.mock.calls.slice(2)).toEqual([["codex", "local"]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
});

test("cancelled discovery is ignored and a partial sync takes one action", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  const pending = Promise.withResolvers();
  const routes = [{ base_url: "https://preview.fixture.test/v1", model: "preview-model" }];
  ipc.discoverConnectionProfiles.mockImplementation(async (_client, source) => {
    if (source === "ccSwitch") throw new Error(apiKey);
    return pending.promise;
  });
  await render();
  await click("Codex");
  await openImportTool("同步已有配置");
  await click("开始同步");
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
  expect(document.activeElement === button("更多配置操作")).toBe(true);
  await act(async () => pending.resolve(routes));
  expect(element.querySelector("#connection-url").value).toBe("");
  await openImportTool("同步已有配置");
  await click("开始同步");
  expect(element.querySelector('[aria-label="同步来源"]')).toBeNull();
  expect(element.innerHTML).not.toContain(apiKey);
  expect(element.querySelector("#connection-url").value).toBe(routes[0].base_url);
});

test("sync clears cancelled and mismatched links without saving or reading other sources", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  await render();
  await click("Codex");
  await openImportTool("同步已有配置");
  const field = element.querySelector('input[aria-label="带密钥的 CC Switch 供应商链接"]');
  await act(async () => element.querySelectorAll('[aria-label="同步来源"] input').forEach(input => input.click()));
  expect(button("开始同步").disabled).toBe(true);
  field.value = "ccswitch://v1/import?" + new URLSearchParams({
    resource: "provider", app: "claude", endpoint: "https://import.fixture.test", model: "demo", apiKey,
  });
  await act(async () => field.dispatchEvent(new Event("input", { bubbles: true })));
  expect(button("开始同步").disabled).toBe(false);
  await click("开始同步");
  expect(field.value).toBe("");
  expect(element.textContent).toContain("请切换到 Claude Code");
  expect(element.innerHTML).not.toContain(apiKey);
  field.value = apiKey;
  await click("取消");
  expect(field.value).toBe("");
  expect(ipc.importProvidedProfile).not.toHaveBeenCalled();
  expect(ipc.discoverConnectionProfiles).not.toHaveBeenCalled();
});

test.each(["link", "file", "sync-paste"])("a user-supplied %s with a key saves once without a switch or a second confirmation", async source => {
  const endpoint = "https://import.fixture.test/v1";
  const supplied = { app: "codex", endpoint, model: "chosen-model" };
  const profile = { base_url: endpoint, model: supplied.model };
  const saved = { profile, id: "imported", name: "User route", keyHint: "••••", isActive: false, hasPendingChanges: false };
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  ipc.getCcSwitchImportEnabled.mockResolvedValue(source === "link");
  ipc.discoverConnectionProfiles.mockResolvedValue([profile]);
  ipc.importProvidedProfile.mockImplementation(async () => {
    ipc.listConnectionProfiles.mockResolvedValue([saved]);
    return saved.id;
  });
  await render();
  await click("Codex");
  if (source === "link") {
    await openImportTool("CC Switch 配置导入");
    const field = element.querySelector('input[aria-label="CC Switch 供应商链接"]');
    field.value = "ccswitch://v1/import?" + new URLSearchParams({ resource: "provider", ...supplied, apiKey });
    await click("导入配置");
    expect(field.value).toBe("");
  } else if (source === "sync-paste") {
    await openImportTool("同步已有配置");
    const field = element.querySelector('input[aria-label="带密钥的 CC Switch 供应商链接"]');
    expect(field.type).toBe("password");
    field.value = "ccswitch://v1/import?" + new URLSearchParams({ resource: "provider", ...supplied, apiKey });
    await act(async () => field.dispatchEvent(new Event("input", { bubbles: true })));
    expect(button("选择 JSON 配置包").disabled).toBe(true);
    expect(ipc.importProvidedProfile).not.toHaveBeenCalled();
    await click("开始同步");
    expect(field.value).toBe("");
    expect(ipc.setCcSwitchImportEnabled).not.toHaveBeenCalled();
    expect(ipc.discoverConnectionProfiles.mock.calls).toEqual([["codex", "local"], ["codex", "ccSwitch"]]);
  } else {
    await openImportTool("同步已有配置");
    const input = element.querySelector('input[type="file"]');
    const file = new File([JSON.stringify([{ ...supplied, apiKey }])], "routes.json", { type: "application/json" });
    Object.defineProperty(input, "files", { configurable: true, value: [file] });
    await act(async () => input.dispatchEvent(new Event("change", { bubbles: true })));
    expect(ipc.importProvidedProfile).not.toHaveBeenCalled();
    await click("开始同步");
  }
  expect(ipc.importProvidedProfile.mock.calls).toEqual([["codex", supplied, apiKey]]);
  expect(ipc.queueCcSwitchImport).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(element.querySelector('[role="dialog"]')).toBeNull();
  expect(element.querySelector("#connection-model").value).toBe(supplied.model);
  expect(element.querySelector("#connection-api-key").value).toBe("");
  expect(element.innerHTML).not.toContain(apiKey);
  expect(element.textContent).toContain(saved.name);
  expect(element.textContent).not.toContain("待补密钥");
  await openImportTool("同步已有配置");
  await click("开始同步");
  expect(element.textContent).toContain(saved.name);
  expect(ipc.importProvidedProfile).toHaveBeenCalledTimes(1);
});

const keyedImport = { ...provider, id: "keyed-request", hasApiKey: true, previewOnOpen: true };

test("a provider with a native key needs an explicit save and can be cancelled without showing secrets", async () => {
  latest = keyedImport;
  await render();
  expect(external().textContent).toContain("Claude Code · 服务商 API");
  expect(external().textContent).toContain(host);
  expect(external().textContent).toContain("可信来源");
  expect(external().textContent).toContain("系统凭据库");
  expect(external().textContent).toContain("当前连接保持不变");
  expect(button("导入配置和密钥")).toBeTruthy();
  expect(button("预览变更")).toBeUndefined();
  expect(password()).toBeNull();
  await click("隐私模式：已关闭");
  expect(external().textContent).toContain("目标主机　已隐藏");
  expect(external().querySelector('[aria-label="密钥名称"]')).toBeNull();
  expect(element.innerHTML).not.toContain(host);
  expect(element.innerHTML).not.toContain(keyedImport.id);
  await click("取消");
  expect(external()).toBeNull();
  expect(ipc.discardConnectionImport).toHaveBeenCalledWith(keyedImport.id);
  expect(ipc.savePendingConnectionProfile).not.toHaveBeenCalled();
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("the optional key label only names the incoming profile and is reset with its request", async () => {
  latest = keyedImport;
  await render();
  const input = () => external().querySelector('[aria-label="密钥名称"]');
  expect(external().textContent).toContain(host + " ·");
  input().value = "old";
  await arrive({ ...keyedImport, id: "new-import" });
  expect(input().value).toBe("");
  input().value = "  Test-Server  ";
  await click("导入配置和密钥");
  expect(ipc.savePendingConnectionProfile.mock.calls).toEqual([["new-import", "Test-Server"]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a confirmed native key saves once without applying, verifying or querying the new account", async () => {
  const preset = { id: "test", baseUrl: "https://" + host, model: "test-model", name: "Preset" };
  const saved = { id: "imported-profile", name: "Imported route", isActive: false,
    profile: { base_url: preset.baseUrl + "/v1", model: preset.model } };
  ipc.getBuildFlavor.mockResolvedValue({
    flavorId: "custom", allowCustomEndpoints: true, presets: [preset], defaultPresetId: preset.id,
    clientPortal: { ...portal, balanceEnabled: true, clients: { codex: true } },
  });
  ipc.balanceWindowActive.mockResolvedValue(true);
  ipc.queryProfileBalance.mockResolvedValue(1);
  const late = Promise.withResolvers();
  ipc.savePendingConnectionProfile.mockImplementationOnce(() => { latest = null; return late.promise; });
  latest = { ...keyedImport, client: "codex" };
  await render();
  ipc.listConnectionProfiles.mockClear();
  expect(ipc.savePendingConnectionProfile).not.toHaveBeenCalled();
  const confirm = button("导入配置和密钥");
  await act(async () => { confirm.click(); confirm.click(); window.dispatchEvent(new Event("focus")); });
  expect(ipc.savePendingConnectionProfile.mock.calls).toEqual([[keyedImport.id]]);
  expect(button("正在导入…").disabled).toBe(true);
  expect(button("取消").disabled).toBe(true);
  ipc.listConnectionProfiles.mockResolvedValue([saved]);
  await act(async () => late.resolve(saved.id));
  expect(external()).toBeNull();
  expect(element.textContent).toContain("已导入配置和密钥");
  expect(ipc.listConnectionProfiles).toHaveBeenCalledWith("codex");
  expect(element.querySelector("#connection-mode").textContent).toContain("新建");
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(ipc.queryProfileBalance).not.toHaveBeenCalled();
  expect(ipc.checkAppProcesses).not.toHaveBeenCalled();
  expect(ipc.verifyConnectionPreview).not.toHaveBeenCalled();
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(refreshAudit).not.toHaveBeenCalled();
  await click("已保存的配置列表");
  await click(saved.name);
  expect(ipc.queryProfileBalance).toHaveBeenCalledWith("codex", saved.id);
});

test("keyed import errors never expose the request or a native error message", async () => {
  ipc.savePendingConnectionProfile.mockRejectedValueOnce(new Error(apiKey));
  latest = { ...keyedImport, providerHost: null };
  await render();
  await click("导入配置和密钥");
  expect(external()).toBeNull();
  expect(element.textContent).toContain("未能保存配置和密钥");
  expect(element.innerHTML).not.toContain(apiKey);
  expect(element.innerHTML).not.toContain(keyedImport.id);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a late native save cannot dismiss or submit a newer external request", async () => {
  const late = Promise.withResolvers();
  ipc.savePendingConnectionProfile.mockReturnValueOnce(late.promise);
  latest = keyedImport;
  await render();
  await click("导入配置和密钥");
  const next = { ...provider, id: "next-unkeyed", hasApiKey: false };
  await arrive(next);
  await act(async () => late.resolve("previous-profile"));
  expect(external().textContent).toContain("Claude Code · 服务商 API");
  expect(password().value).toBe("");
  expect(button("导入配置和密钥")).toBeUndefined();
  expect(button("预览变更").disabled).toBe(true);
  expect(element.textContent).not.toContain("已导入配置和密钥");
  expect(ipc.discardConnectionImport).not.toHaveBeenCalledWith(next.id);
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.savePendingConnectionProfile.mock.calls).toEqual([[keyedImport.id]]);
});

test("cold activation subscribes before discovery; a locked provider import requires local key, preview and explicit confirmation", async () => {
  const registration = Promise.withResolvers();
  ipc.listenConnectionImport.mockImplementation(callback => { wake = callback; return registration.promise; });
  latest = provider;
  await render();
  expect(ipc.getPendingConnectionImport).not.toHaveBeenCalled();
  await act(async () => registration.resolve(() => {}));
  expect(external().textContent).toContain("Claude Code · 服务商 API");
  expect(external().textContent).toContain(host);
  expect(element.querySelector("#connection-url")).toBeNull();
  expect(button("预览变更").disabled).toBe(true);
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  await click("隐私模式：已关闭");
  expect(element.innerHTML).not.toContain(host);
  await enterKey();
  const response = Promise.withResolvers();
  ipc.previewConnectionImport.mockReturnValueOnce(response.promise);
  await click("预览变更");
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[provider.id, apiKey]]);
  expect(password().value).toBe("");
  expect(password().disabled).toBe(true);
  expect(button("关闭导入").disabled).toBe(false);
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  await act(async () => response.resolve(preview));
  expect(diff().textContent).toContain("settings.json");
  expect(diff().textContent).toContain("env");
  for (const hidden of [apiKey, host, provider.id, preview.confirmation]) expect(element.innerHTML).not.toContain(hidden);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  const written = Promise.withResolvers();
  ipc.confirmConnectionSwitch.mockImplementationOnce(() => { latest = null; return written.promise; });
  const confirm = button("确认切换");
  await act(async () => { confirm.click(); confirm.click(); window.dispatchEvent(new Event("focus")); });
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["claude-code", preview.confirmation]]);
  await act(async () => written.resolve("Provider"));
  expect(element.textContent).toContain("已切换至第三方 API");
  expect(external()).toBeNull();
  expect(refreshAudit).toHaveBeenCalledTimes(1);
});

test("hot activations coalesce while a descriptor read is outstanding and release an unrelated manual preview", async () => {
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Official", hasSavedProvider: true, recoveryPending: false });
  await render();
  await act(async () => wake({ payload: { rawUrl: apiKey, confirm: true } }));
  expect(external()).toBeNull();
  expect(element.innerHTML).not.toContain(apiKey);
  await click("Codex");
  ipc.previewConnectionSwitch.mockResolvedValue({ ...preview, confirmation: "manual-receipt" });
  await click("预览变更");
  expect(diff()).toBeTruthy();
  const delayed = Promise.withResolvers();
  ipc.getPendingConnectionImport.mockReturnValueOnce(delayed.promise);
  await arrive(provider);
  await arrive(official);
  await act(async () => delayed.resolve(provider));
  expect(external().textContent).toContain("Codex Desktop / CLI · 官方订阅");
  expect(password()).toBeNull();
  expect(diff()).toBeNull();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith("manual-receipt");
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  await click("预览变更");
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id]]);
  await click("取消预览");
  expect(ipc.discardConnectionImport).toHaveBeenCalledWith(official.id);
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("an outstanding confirmation cannot dismiss or confirm a newer import on the same client", async () => {
  latest = { ...provider, providerHost: null };
  await render();
  expect(external().textContent).toContain("请在变更预览中核对目标主机");
  expect(element.innerHTML).not.toContain(host);
  await enterKey();
  await click("预览变更");
  expect(diff().textContent).toContain(host);
  const written = Promise.withResolvers();
  ipc.confirmConnectionSwitch.mockReturnValueOnce(written.promise);
  await click("确认切换");
  await arrive({ ...official, client: provider.client });
  await act(async () => written.resolve("Provider"));
  expect(external().textContent).toContain("Claude Code · 官方订阅");
  expect(diff()).toBeNull();
  expect(ipc.discardConnectionImport).not.toHaveBeenCalledWith(official.id);
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[provider.id, apiKey]]);
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([[provider.client, preview.confirmation]]);
  expect(refreshAudit).toHaveBeenCalledTimes(1);
});

test("navigation cancels the import, drops its late receipt and does not reopen a dismissed native id", async () => {
  latest = provider;
  await render();
  await enterKey();
  const delayed = Promise.withResolvers();
  ipc.previewConnectionImport.mockReturnValueOnce(delayed.promise);
  await click("预览变更");
  await click("清理与卸载");
  expect(ipc.discardConnectionImport).toHaveBeenCalledWith(provider.id);
  await arrive(provider); // A stale native read raced with the cancellation.
  expect(external()).toBeNull();
  await arrive({ ...provider, id: "successor", kind: "savedProvider", providerHost: null });
  expect(external().textContent).toContain("已保存的 API 线路");
  await act(async () => delayed.resolve({ ...preview, confirmation: "stale-receipt" }));
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith("stale-receipt");
  expect(diff()).toBeNull();
  expect(password()).toBeNull();
  await click("预览变更");
  expect(ipc.previewConnectionImport).toHaveBeenLastCalledWith("successor");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a rejected link without a client does not change the selection or follow the user to another client", async () => {
  await render();
  const tab = client => element.querySelector(`[data-client-switch="${client}"]`);
  await act(async () => tab("antigravity").click());
  await arrive({ id: "rejected-link", client: null, kind: "rejected", providerHost: null });
  expect(tab("antigravity").getAttribute("aria-selected")).toBe("true");
  expect(button("关闭导入")).toBeTruthy();
  await act(async () => tab("codex").click());
  expect(button("关闭导入")).toBeUndefined();
  expect(ipc.discardConnectionImport).toHaveBeenCalledWith("rejected-link");
});

test("rejected or expired requests cannot leave an enabled confirmation or expose native errors", async () => {
  latest = official;
  await render();
  await click("预览变更");
  await arrive({ id: "rejected-link", client: null, kind: "rejected", providerHost: null });
  expect(element.querySelector('[role="alert"]').textContent).toContain("外部连接请求无效");
  expect(diff()).toBeNull();
  expect(button("确认切换")).toBeUndefined();
  expect(button("预览变更")).toBeUndefined();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  await click("关闭导入");
  await arrive({ ...official, id: "next" });
  ipc.previewConnectionImport.mockRejectedValueOnce(new Error(apiKey));
  await click("预览变更");
  expect(element.querySelector('[role="alert"]')).toBeTruthy();
  expect(element.innerHTML).not.toContain(apiKey);
  await click("预览变更");
  await arrive(null);
  expect(diff()).toBeNull();
  expect(external()).toBeNull();
  expect(ipc.recoverConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("an import cannot replay unrelated pending work; only an authorized official return can be previewed", async () => {
  latest = provider;
  ipc.getConnectionStatus.mockResolvedValue({ slot: null, hasSavedProvider: true, recoveryPending: true, canReturnOfficial: true });
  await render();
  expect(button("预览变更")).toBeUndefined();
  expect(button("恢复未完成的切换")).toBeUndefined();
  expect(password()).toBeNull();
  await arrive(official);
  await click("预览变更");
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id]]);
  ipc.confirmConnectionSwitch.mockRejectedValue({ code: "process_running", message: apiKey });
  await click("确认切换");
  expect(element.querySelector('[role="alert"]').textContent).toContain("重新打开链接");
  expect(element.innerHTML).not.toContain(apiKey);
  expect(diff()).toBeNull();
  expect(ipc.recoverConnectionSwitch).not.toHaveBeenCalled();
});

test("a browser-only launch reads no link payload and never subscribes to native imports", async () => {
  latest = provider;
  ipc.isTauriRuntime.mockReturnValue(false);
  await render();
  expect(ipc.listenConnectionImport).not.toHaveBeenCalled();
  expect(ipc.getPendingConnectionImport).not.toHaveBeenCalled();
  expect(password()).toBeNull();
  expect(external()).toBeNull();
});

const portalHost = "service.fixture.example";
const brand = {
  appName: "Fixture Workbench", subtitle: "桌面工作台", badgeText: "测试发行版",
  footerText: "测试发行版支持", themeAccent: "#338899", logoDataUrl: "data:image/png;base64,iVBORw0KGgo=",
  supportLinks: [{ id: "guide", label: "帮助中心", url: "https://help.fixture.example/support" }],
};
const portal = {
  portalId: "fixture", displayName: "账户服务", defaultOptIn: true, badgeIconDataUrl: null,
  allowedPortalHosts: [portalHost], clients: { codex: true, claude: true, antigravity: true },
  actions: [
    { kind: "open_url", id: "balance", label: "查看套餐", url: `https://${portalHost}/dashboard` },
    { kind: "manager_deep_link", id: "switch_official", label: "切回官方订阅" },
  ],
};
const locked = {
  schemaVersion: 1, flavorId: "team", branding: brand, clientPortal: portal,
  allowCustomEndpoints: false, alwaysAllowOfficialSubscription: true, allowedEndpointHosts: [], presets: [],
};
async function chooseSelect(selector, value) {
  const trigger = element.querySelector(selector);
  expect(trigger).toBeTruthy();
  await act(async () => trigger.click());
  const listbox = trigger.closest(".custom-select")?.querySelector('[role="listbox"]');
  expect(listbox).toBeTruthy();
  const option = [...listbox.querySelectorAll('[role="option"]')].find((o) => o.dataset.value === String(value));
  expect(option).toBeTruthy();
  await act(async () => option.click());
}
async function readSelectOptions(selector) {
  const trigger = element.querySelector(selector);
  expect(trigger).toBeTruthy();
  if (trigger.getAttribute("role") === "tablist") {
    return [...trigger.querySelectorAll('[role="tab"]')].map((tab) => ({
      value: tab.dataset.value,
      text: tab.textContent.trim(),
    }));
  }
  await act(async () => trigger.click());
  const listbox = trigger.closest(".custom-select")?.querySelector('[role="listbox"]');
  const opts = [...(listbox?.querySelectorAll('[role="option"]') ?? [])].map((o) => ({
    value: o.dataset.value,
    text: o.textContent.trim(),
  }));
  await act(async () => trigger.click());
  return opts;
}
async function choosePortalClient(client) {
  const container = element.querySelector("#portal-client");
  if (container?.getAttribute("role") === "tablist") {
    const tab = container.querySelector(`[role="tab"][data-value="${client}"]`);
    expect(tab).toBeTruthy();
    await act(async () => tab.click());
    return;
  }
  await chooseSelect("#portal-client", client);
}

test("the default build, missing policy and a failed read expose no portal entry or package actions", async () => {
  const read = Promise.withResolvers();
  ipc.getBuildFlavor.mockReturnValueOnce(read.promise);
  await render();
  expect(element.querySelector(".tabs").children).toHaveLength(3);
  expect(element.querySelector("footer")).toBeNull();
  await act(async () => read.reject(new Error(apiKey)));
  expect(element.textContent).not.toContain(apiKey);
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, flavorId: defaultFlavorId, clientPortal: null,
    branding: { ...brand, appName: "CCA-App-Manager", supportLinks: [], logoDataUrl: null, footerText: "" } });
  await click("重新读取线路");
  expect(element.querySelector(".tabs").children).toHaveLength(3);
  expect(element.querySelector("footer")).toBeNull();
  expect(element.querySelector("#portal-client")).toBeNull();
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
  expect(ipc.exportClientPortalPackage).not.toHaveBeenCalled();
  expect(ipc.openBrandSupportLink).not.toHaveBeenCalled();
  expect(ipc.getClientPortalStatus).not.toHaveBeenCalled();
});

test("a compiled brand and optional portal share one build read; support and site clicks dispatch only IDs", async () => {
  ipc.getBuildFlavor.mockResolvedValue(locked);
  ipc.openBrandSupportLink.mockRejectedValueOnce(new Error(apiKey));
  ipc.activateClientPortalAction.mockResolvedValue();
  await render();
  expect(element.querySelector("h1").textContent).toContain(brand.appName);
  expect(document.title).toBe(brand.appName);
  expect(element.querySelector(".brand-sub").textContent).toBe(brand.subtitle);
  expect(element.querySelector(".license-pill").textContent).toBe(brand.badgeText);
  expect(element.querySelector(".brand-logo").src).toBe(brand.logoDataUrl);
  expect(element.querySelector(".app-shell").style.getPropertyValue("--accent")).toBe(brand.themeAccent);
  expect(element.querySelector(".tabs").children).toHaveLength(3);
  expect(element.querySelector(".layout-dock > footer.brand-footer")).toBeTruthy();
  expect(element.querySelector("footer").textContent).toContain(brand.footerText);
  expect(element.querySelector("footer .brand-footer-link")).toBeTruthy();
  expect(element.querySelector("footer .btn")).toBeNull();
  expect(ipc.openBrandSupportLink).not.toHaveBeenCalled();
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
  await click("帮助中心");
  expect(ipc.openBrandSupportLink.mock.calls).toEqual([["guide"]]);
  expect(element.querySelector("footer [role=alert]").textContent).toContain("未能打开");
  expect(element.innerHTML).not.toContain(apiKey);
  await openPortal();
  expect(await readSelectOptions("#portal-client")).toHaveLength(3);
  expect(element.textContent).toContain("codex plugin marketplace add .");
  expect(element.textContent).toContain(portalHost);
  expect(element.innerHTML).not.toContain("/dashboard");
  await click("隐私模式：已关闭");
  expect(element.innerHTML).not.toContain(portalHost);
  await choosePortalClient("antigravity");
  expect(button("切回官方订阅")).toBeUndefined();
  await click("查看套餐");
  expect(ipc.activateClientPortalAction.mock.calls).toEqual([["antigravity", "balance"]]);
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await click("开始使用");
  expect(ipc.getBuildFlavor).toHaveBeenCalledTimes(1);
  expect(ipc.getClientPortalStatus).not.toHaveBeenCalled();
});

test("the Codex portal opens a read-only diff on arrival and only confirms the current receipt after a click", async () => {
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Provider", hasSavedProvider: true, recoveryPending: false });
  const response = { ...preview, from: "Provider", to: "Official", providerHost: null };
  ipc.previewConnectionImport.mockResolvedValue(response);
  ipc.confirmConnectionSwitch.mockResolvedValue("Official");
  await render();
  await arrive({ ...official, previewOnOpen: true });
  expect(diff().textContent).toContain("第三方 API → 官方订阅");
  await act(async () => { wake(); window.dispatchEvent(new Event("focus")); });
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await click("取消预览");
  expect(ipc.discardConnectionImport).toHaveBeenCalledWith(official.id);
  expect(diff()).toBeNull();
  const next = { ...official, id: "next-portal-preview", previewOnOpen: true };
  ipc.previewConnectionImport.mockResolvedValue({ ...response, confirmation: "fresh-receipt" });
  await arrive(next);
  expect(diff().textContent).toContain("第三方 API → 官方订阅");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  await click("确认切换");
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["codex", "fresh-receipt"]]);
});

const returnable = { slot: null, hasSavedProvider: false, recoveryPending: true, canReturnOfficial: true };
const savedPortalRequest = { id: "saved-portal", kind: "savedProvider", client: "codex", providerHost: null, previewOnOpen: true };
const savedRouteReady = { slot: "Official", hasSavedProvider: true, recoveryPending: false, canReturnOfficial: false };

test.each([["codex", "codex"], ["claude", "claude-desktop"]])(
  "the %s manager portal opens the saved route privately and only applies the current preview on confirmation",
  async (portalClient, client) => {
    const action = { kind: "manager_deep_link", id: "switch_saved_provider", label: "预览已保存的 API 线路" };
    ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal, actions: [...portal.actions, action] } });
    ipc.getConnectionStatus.mockResolvedValue(savedRouteReady);
    ipc.getPrivacyMode.mockResolvedValue(true);
    ipc.activateClientPortalAction.mockImplementation(async () => {
      latest = { ...savedPortalRequest, client, id: "saved-" + ipc.activateClientPortalAction.mock.calls.length };
    });
    await render();
    for (const choice of ["取消预览", "确认切换"]) {
      await openPortal();
      await choosePortalClient("antigravity");
      expect(button(action.label)).toBeUndefined();
      await choosePortalClient(portalClient);
      await click(action.label);
      expect(ipc.activateClientPortalAction).toHaveBeenLastCalledWith(portalClient, action.id);
      expect(diff().textContent).toContain("官方订阅 → 第三方 API");
      expect(password()).toBeNull();
      for (const value of [host, apiKey, preview.confirmation]) expect(element.innerHTML).not.toContain(value);
      expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
      await click(choice);
    }
    expect(ipc.previewConnectionImport.mock.calls).toEqual([["saved-1"], ["saved-2"]]);
    expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([[client, preview.confirmation]]);
  }
);

test.each([
  [{ ...savedRouteReady, hasSavedProvider: false }, "没有已保存"],
  [{ ...savedRouteReady, slot: "Provider" }, "当前已使用"],
  [{ ...savedRouteReady, recoveryPending: true, canReturnOfficial: true }, "上次未完成"],
  [{ ...savedRouteReady, slot: null }, "核对当前槽位"],
])("the saved portal checks local eligibility before requesting a preview", async (unavailable, reason) => {
  ipc.getConnectionStatus.mockResolvedValue(unavailable);
  latest = savedPortalRequest;
  await render();
  expect(external().textContent).toContain(reason);
  expect(button("预览变更")).toBeUndefined();
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  ipc.getConnectionStatus.mockResolvedValue(savedRouteReady);
  await click("刷新状态");
  expect(diff().textContent).toContain("官方订阅 → 第三方 API");
  expect(ipc.previewConnectionImport).toHaveBeenCalledTimes(1);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("an unreadable saved route discards its late portal receipt", async () => {
  ipc.getConnectionStatus.mockResolvedValue(savedRouteReady);
  const delayed = Promise.withResolvers();
  ipc.previewConnectionImport.mockReturnValueOnce(delayed.promise);
  latest = savedPortalRequest;
  await render();
  expect(ipc.previewConnectionImport).toHaveBeenCalledTimes(1);
  ipc.getConnectionStatus.mockRejectedValueOnce(new Error(apiKey));
  await click("刷新状态");
  expect(external()).toBeNull();
  await act(async () => delayed.resolve(preview));
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  expect(button("确认切换")).toBeUndefined();
  expect(element.innerHTML).not.toContain(apiKey);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});
const blockedReturn = { ...returnable, canReturnOfficial: false };
const officialReturnDiff = {
  from: "Provider", to: "Official", confirmation: "pending-official-return", providerHost: null,
  synchronizeHistory: true, files: [["config.toml", "Update"]], fields: [{ file: "config.toml", field: "model_provider" }],
};

test("revoking official return during recovery closes the displayed import and only a new request can confirm", async () => {
  ipc.getConnectionStatus.mockResolvedValue(returnable);
  ipc.previewConnectionImport.mockResolvedValue(officialReturnDiff);
  latest = { ...official, previewOnOpen: true };
  await render();
  expect(diff().textContent).toContain("第三方 API → 官方订阅");

  await click("刷新状态");
  expect(diff()).toBeTruthy();
  expect(ipc.discardConnectionPreview).not.toHaveBeenCalled();
  expect(ipc.previewConnectionImport).toHaveBeenCalledTimes(1);

  ipc.getConnectionStatus.mockResolvedValue(blockedReturn);
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(diff()).toBeNull();
  expect(button("确认切换")).toBeUndefined();
  expect(button("预览变更")).toBeUndefined();
  expect(external()).toBeNull();
  expect(element.textContent).toMatch(/重新打开|重新发起/);
  expect(ipc.discardConnectionImport).toHaveBeenCalledWith(official.id);
  expect(ipc.discardConnectionPreview.mock.calls).toEqual([[officialReturnDiff.confirmation]]);

  ipc.getConnectionStatus.mockResolvedValue(returnable);
  await click("刷新状态");
  expect(ipc.previewConnectionImport).toHaveBeenCalledTimes(1);
  expect(button("确认切换")).toBeUndefined();
  ipc.previewConnectionImport.mockResolvedValue({ ...officialReturnDiff, confirmation: "restored" });
  const fresh = { ...official, id: "new-return-after-recovery", previewOnOpen: true };
  await arrive(fresh);
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id], [fresh.id]]);
  expect(diff()).toBeTruthy();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  ipc.confirmConnectionSwitch.mockResolvedValue("Official");
  await click("确认切换");
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["codex", "restored"]]);
});

test("revoking official return during recovery discards a late preview without displacing its successor", async () => {
  const late = Promise.withResolvers();
  ipc.getConnectionStatus.mockResolvedValue(returnable);
  ipc.previewConnectionImport.mockReturnValueOnce(late.promise);
  latest = { ...official, previewOnOpen: true };
  await render();
  expect(ipc.previewConnectionImport).toHaveBeenCalledTimes(1);
  expect(button("正在预览…").disabled).toBe(true);

  ipc.getConnectionStatus.mockResolvedValue(blockedReturn);
  await click("刷新状态");
  expect(external()).toBeNull();
  expect(element.textContent).toMatch(/重新打开|重新发起/);
  expect(ipc.discardConnectionImport).toHaveBeenCalledWith(official.id);
  ipc.getConnectionStatus.mockResolvedValue(returnable);
  ipc.previewConnectionImport.mockResolvedValue({ ...officialReturnDiff, confirmation: "successor-ticket" });
  const successor = { ...official, id: "new-return-in-flight", previewOnOpen: true };
  await arrive(successor);
  expect(diff()).toBeTruthy();
  await act(async () => late.resolve(officialReturnDiff));
  expect(diff().textContent).toContain("第三方 API → 官方订阅");
  expect(ipc.discardConnectionPreview.mock.calls).toEqual([[officialReturnDiff.confirmation]]);
  expect(ipc.discardConnectionImport).not.toHaveBeenCalledWith(successor.id);
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id], [successor.id]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  ipc.confirmConnectionSwitch.mockResolvedValue("Official");
  await click("确认切换");
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([["codex", "successor-ticket"]]);
});

test("revoking official return during recovery also clears a preview opened in the manager", async () => {
  ipc.getConnectionStatus.mockResolvedValue(returnable);
  ipc.previewConnectionSwitch.mockResolvedValue(officialReturnDiff);
  await render();
  await click("Codex");
  await click("预览还原配置");
  expect(diff()).toBeTruthy();

  ipc.getConnectionStatus.mockResolvedValue(blockedReturn);
  await click("刷新状态");
  expect(diff()).toBeNull();
  expect(button("确认还原")).toBeUndefined();
  expect(button("预览还原配置")).toBeUndefined();
  expect(button("恢复未完成的切换")).toBeTruthy();
  expect(ipc.discardConnectionPreview.mock.calls).toEqual([[officialReturnDiff.confirmation]]);
  ipc.getConnectionStatus.mockResolvedValue(returnable);
  await click("刷新状态");
  expect(diff()).toBeNull();
  ipc.previewConnectionSwitch.mockResolvedValue({ ...officialReturnDiff, confirmation: "manual-retry" });
  await click("预览还原配置");
  expect(diff()).toBeTruthy();
  expect(ipc.previewConnectionSwitch.mock.calls).toEqual([["codex", { kind: "official" }], ["codex", { kind: "official" }]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.recoverConnectionSwitch).not.toHaveBeenCalled();
});

test("an initially blocked official return during recovery may wait for permission before requesting its first preview", async () => {
  ipc.getConnectionStatus.mockResolvedValue(blockedReturn);
  ipc.previewConnectionImport.mockResolvedValue(officialReturnDiff);
  latest = { ...official, previewOnOpen: true };
  await render();
  expect(external().textContent).toContain("先处理上次未完成的切换");
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.discardConnectionImport).not.toHaveBeenCalled();
  ipc.getConnectionStatus.mockResolvedValue(returnable);
  await click("刷新状态");
  expect(diff().textContent).toContain("第三方 API → 官方订阅");
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("late or failed automatic official previews cannot confirm, replace a successor, or retry on focus", async () => {
  const late = Promise.withResolvers();
  latest = { ...official, previewOnOpen: true };
  ipc.previewConnectionImport.mockReturnValueOnce(late.promise);
  await render();
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id]]);
  expect(button("正在预览…").disabled).toBe(true);
  await arrive(provider);
  await act(async () => late.resolve(preview));
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  expect(diff()).toBeNull();
  expect(password()).toBeTruthy();
  ipc.previewConnectionImport.mockRejectedValueOnce(new Error(apiKey));
  await arrive({ ...official, id: "retry-portal", previewOnOpen: true });
  await act(async () => { wake(); window.dispatchEvent(new Event("focus")); });
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id], ["retry-portal"]]);
  expect(button("确认切换")).toBeUndefined();
  expect(element.innerHTML).not.toContain(apiKey);
  await click("预览变更");
  expect(diff()).toBeTruthy();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a Claude official request can be cancelled before preview without preparing or confirming a switch", async () => {
  ipc.getBuildFlavor.mockResolvedValue(locked);
  await render();
  const draft = { ...official, client: "claude-desktop" };
  await arrive(draft);
  expect(external().textContent).toContain("Claude Desktop · 官方订阅");
  expect(button("预览变更").disabled).toBe(false);
  expect(button("确认切换")).toBeUndefined();
  expect(button("取消预览")).toBeUndefined();
  expect(external().contains(button("取消请求"))).toBe(true);
  await click("取消请求");
  expect(external()).toBeNull();
  expect(ipc.discardConnectionImport.mock.calls).toEqual([[draft.id]]);
  await arrive(draft);
  expect(external()).toBeNull();
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a locked portal official action queues a Tab 3 draft; cancel never writes and only a second explicit click can confirm", async () => {
  ipc.getBuildFlavor.mockResolvedValue(locked);
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Provider", recoveryPending: false, hasSavedProvider: true });
  const client = "claude-desktop";
  let number = 0;
  ipc.activateClientPortalAction.mockImplementation(async () => {
    latest = { id: "portal-draft-" + ++number, client, kind: "official", providerHost: null };
    // First activation emits the native event. The next response races a missing wakeup.
    if (number === 1) wake();
  });
  ipc.previewConnectionImport.mockImplementation(async () => ({
    ...preview, from: "Provider", to: "Official", providerHost: null, confirmation: "portal-ticket-" + number,
  }));
  ipc.confirmConnectionSwitch.mockResolvedValue("Official");
  await render();
  for (const action of ["取消预览", "确认切换"]) {
    await openPortal();
    await choosePortalClient("claude");
    await click("切回官方订阅");
    expect(external().textContent).toContain("Claude Desktop · 官方订阅");
    expect(ipc.previewConnectionImport).toHaveBeenCalledTimes(number - 1);
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    expect(button("取消请求").disabled).toBe(false);
    await click("预览变更");
    expect(button("取消请求")).toBeUndefined();
    expect(button("取消预览").disabled).toBe(false);
    expect(diff().textContent).toContain("第三方 API → 官方订阅");
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    await click(action);
  }
  expect(ipc.activateClientPortalAction.mock.calls).toEqual([["claude", "switch_official"], ["claude", "switch_official"]]);
  expect(ipc.previewConnectionImport.mock.calls).toEqual([["portal-draft-1"], ["portal-draft-2"]]);
  expect(ipc.discardConnectionImport).toHaveBeenCalledWith("portal-draft-1");
  expect(ipc.confirmConnectionSwitch.mock.calls).toEqual([[client, "portal-ticket-2"]]);
  expect(element.innerHTML).not.toContain("portal-ticket-2");
});

test("package export uses the explicitly selected enabled client, shows installation guidance and redacts failures", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal, clients: { codex: false, claude: true, antigravity: true } } });
  ipc.exportClientPortalPackage.mockResolvedValueOnce("fixture-claude.mcpb").mockRejectedValueOnce(new Error(apiKey));
  await render();
  await openPortal();
  expect((await readSelectOptions("#portal-client")).map(o => o.value)).toEqual(["claude", "antigravity"]);
  expect(element.querySelector("#portal-presentation")).toBeNull();
  expect(element.textContent).toContain("桌面应用 → 扩展旁的管理 → 高级设置 → 安装扩展");
  expect(ipc.exportClientPortalPackage).not.toHaveBeenCalled();
  await click("保存入口安装包");
  expect(element.textContent).toContain("系统下载目录：fixture-claude.mcpb");
  await choosePortalClient("antigravity");
  expect(element.textContent).not.toContain("fixture-claude.mcpb");
  expect(element.textContent).toContain("~/.gemini/config/plugins/");
  await click("保存入口安装包");
  expect(element.querySelector("section [role=alert]").textContent).toContain("未能完成");
  expect(element.innerHTML).not.toContain(apiKey);
  expect(ipc.exportClientPortalPackage.mock.calls).toEqual([["claude"], ["antigravity"]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test.each([
  ["switch-only Antigravity", { codex: false, claude: false, antigravity: true }, [portal.actions[1]], []],
  ["no public actions", { codex: true, claude: true, antigravity: true }, [], []],
  ["desktop official slot only", { codex: true, claude: true, antigravity: true }, [portal.actions[1]], ["codex", "claude"]],
])("%s exposes only hosts with a usable action and export", async (_case, clients, actions, enabled) => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal, clients, actions } });
  await render();
  if (!enabled.length) {
    await click("高级工具");
    expect(button(portal.displayName)).toBeUndefined();
    expect(button("保存入口安装包")).toBeUndefined();
    expect(element.querySelector(".tabs").children).toHaveLength(3);
  } else {
    await openPortal();
    expect((await readSelectOptions("#portal-client")).map(option => option.value)).toEqual(enabled);
    expect(button("切回官方订阅")).toBeTruthy();
    expect(button("保存入口安装包")).toBeTruthy();
  }
  expect(ipc.exportClientPortalPackage).not.toHaveBeenCalled();
});

test("host packages require build opt-in and a fresh explicit export for the selected client", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal,
    presentations: { codex: "sidebar", claude: "sidebar", antigravity: "ideStatusBar" } } });
  ipc.exportClientPortalPackage.mockResolvedValue("entry-package");
  await render();
  await openPortal();
  for (const [client, mode, instruction] of [["codex", "sidebar", "本地插件市场"], ["claude", "sidebar", "HTTPS"], ["antigravity", "ideStatusBar", "VSIX"]]) {
    await choosePortalClient(client);
    const select = element.querySelector("#portal-presentation");
    expect(select.dataset.value).toBe("");
    expect(element.textContent).not.toContain("entry-package");
    await chooseSelect("#portal-presentation", mode);
    expect(element.textContent).toContain(instruction);
    await click("保存入口安装包");
    expect(ipc.exportClientPortalPackage).toHaveBeenLastCalledWith(client, mode);
    expect(element.textContent).toContain("entry-package");
  }
  expect(ipc.exportClientPortalPackage).toHaveBeenCalledTimes(3);
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

const codexSidebarPortal = {
  ...portal, codexInProcessSidebar: true, statusEnabled: true, presentations: { codex: "sidebar" },
};
const codexSidebarAsar = "D:/portable-fixture/resources/app.asar";
const windowsCodexScan = {
  os: "windows", arch: "x86_64",
  codex: { detected: true, installKind: "portable", asarPath: codexSidebarAsar, notes: [] },
  claude: { notes: [] }, antigravity: { notes: [] },
};

test("the global baseline dialog uses application evidence instead of an AppX label", async () => {
  const base = useWorkbench.getMockImplementation()();
  const scan = {
    ...windowsCodexScan, codexMsixAppVersion:"26.1201.55", codexMsixPackageVersion:"26.1201.5500.0",
    codex: { ...windowsCodexScan.codex, installKind:"msix-store", appVersion:"26.1201.5500.0" },
  };
  const unverifiedVersionPrompt = { client:"codex", clientName:"Codex", actionLabel:"汉化", accepting:false };
  useWorkbench.mockReturnValue({ ...base, lifecycle:{ ...base.lifecycle, scan }, localization:{unverifiedVersionPrompt} });
  await render();
  const dialog = element.querySelector('[role="alertdialog"]');
  expect(dialog.textContent).toContain("当前检测版本：v26.1201.55 ·");
  expect(dialog.textContent).not.toContain("26.1201.5500.0");
});

test.each(["x86_64", "aarch64"])("the Windows %s Codex portal goes to the integrated config plugin without starting installation", async arch => {
  const base = useWorkbench.getMockImplementation()();
  const installPlugin = vi.fn().mockResolvedValue(true);
  const removePlugin = vi.fn().mockResolvedValue(true);
  const clone = vi.fn();
  const workbench = {
    ...base,
    lifecycle: { ...base.lifecycle, handleCodexPortableClone: clone },
    localization: {
      handleInstallCodexAccountSidebar: installPlugin,
      handleRemoveCodexAccountSidebar: removePlugin,
    },
  };
  useWorkbench.mockReturnValue(workbench);
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: codexSidebarPortal });
  ipc.getClientPortalStatus.mockResolvedValue({ mode: "official" });
  await render();
  await openPortal();
  expect(button("前往设置 Codex 原侧栏")).toBeUndefined();

  useWorkbench.mockReturnValue({ ...workbench, lifecycle: { ...workbench.lifecycle, scan: { ...windowsCodexScan, arch } } });
  await render();
  expect(element.querySelector("#portal-presentation").textContent.trim()).toBe("Codex 原侧栏");
  expect(element.textContent).toContain("完成后可关闭管理器");
  expect(button("保存入口安装包")).toBeUndefined();
  await click("前往设置 Codex 原侧栏");
  expect(element.querySelector(".client-portal")).toBeNull();
  expect(element.querySelector("#connection-install-plugin")).toBeNull();
  expect(element.querySelector(".connection-plugin-badge")?.textContent).toBe("配置插件未安装");
  await act(async () => element.querySelector('[aria-label="更多配置操作"][aria-haspopup="menu"]').click());
  expect(button("插件安装")).toBeTruthy();
  expect(clone).not.toHaveBeenCalled();
  expect(installPlugin).not.toHaveBeenCalled();
  expect(removePlugin).not.toHaveBeenCalled();
  expect(ipc.exportClientPortalPackage).not.toHaveBeenCalled();

  await click("插件安装");
  expect(installPlugin).toHaveBeenCalledExactlyOnceWith(codexSidebarAsar, undefined, false);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("an explicit Codex compatibility package choice survives delayed platform discovery", async () => {
  const workbench = useWorkbench.getMockImplementation()();
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: codexSidebarPortal });
  ipc.getClientPortalStatus.mockResolvedValue({ mode: "official" });
  ipc.exportClientPortalPackage.mockResolvedValue("codex-sidebar.zip");
  await render();
  await openPortal();
  await chooseSelect("#portal-presentation", "sidebar");

  useWorkbench.mockReturnValue({ ...workbench, lifecycle: { ...workbench.lifecycle, scan: windowsCodexScan } });
  await render();
  expect(element.querySelector("#portal-presentation").textContent.trim()).toBe("Codex 全局侧栏（兼容包）");
  expect(button("前往设置 Codex 原侧栏")).toBeUndefined();
  expect(ipc.exportClientPortalPackage).not.toHaveBeenCalled();
  await click("保存入口安装包");
  expect(ipc.exportClientPortalPackage).toHaveBeenCalledExactlyOnceWith("codex", "sidebar");
  await choosePortalClient("antigravity");
  expect(button("前往设置 Codex 原侧栏")).toBeUndefined();
  expect(button("安装到 Antigravity App")).toBeTruthy();
  await choosePortalClient("codex");
  expect(button("前往设置 Codex 原侧栏")).toBeTruthy();
  expect(element.textContent).not.toContain("codex-sidebar.zip");
});

test("a Codex static export keeps its chosen package when the Windows scan arrives during export", async () => {
  const workbench = useWorkbench.getMockImplementation()();
  const exporting = Promise.withResolvers();
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: codexSidebarPortal });
  ipc.getClientPortalStatus.mockResolvedValue({ mode: "official" });
  ipc.exportClientPortalPackage.mockReturnValueOnce(exporting.promise);
  await render();
  await openPortal();
  await click("保存入口安装包");
  expect(ipc.exportClientPortalPackage).toHaveBeenCalledExactlyOnceWith("codex");

  useWorkbench.mockReturnValue({ ...workbench, lifecycle: { ...workbench.lifecycle, scan: windowsCodexScan } });
  await render();
  expect(element.querySelector("#portal-presentation").textContent.trim()).toBe("静态快捷入口");
  expect(button("保存入口安装包").disabled).toBe(true);
  await act(async () => exporting.resolve("codex-static.zip"));
  expect(button("前往设置 Codex 原侧栏")).toBeUndefined();
  expect(element.textContent).toContain("codex-static.zip");
});

test.each([
  ["linux", "x86_64", true],
  ["windows", "i686", true],
  ["windows", "aarch64", true],
  ["windows", "x86_64", false],
])("the Codex portal keeps its package flow on %s/%s with native opt-in %s", async (os, arch, codexInProcessSidebar) => {
  const workbench = useWorkbench.getMockImplementation()();
  useWorkbench.mockReturnValue({ ...workbench, lifecycle: { ...workbench.lifecycle, scan: { ...windowsCodexScan, os, arch } } });
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...codexSidebarPortal, codexInProcessSidebar } });
  ipc.getClientPortalStatus.mockResolvedValue({ mode: "official" });
  await render();
  await openPortal();
  if (os === "windows" && arch === "aarch64" && codexInProcessSidebar) {
    expect(button("前往设置 Codex 原侧栏")).toBeTruthy();
    await chooseSelect("#portal-presentation", "");
  }
  expect(element.querySelector("#portal-presentation").textContent.trim()).toBe("静态快捷入口");
  expect(button("前往设置 Codex 原侧栏")).toBeUndefined();
  expect(button("保存入口安装包")).toBeTruthy();
});

test.each([false, true])("Claude account panel copies only the approved address with registered OAuth %s", async (registeredOAuth) => {
  const endpoint = "https://service.example/readonly/mcp";
  const clientId = "registered-desktop-client";
  ipc.getPrivacyMode.mockResolvedValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal,
    claudeAppMcpUrl: endpoint, statusEnabled: true,
    claudeAppOAuth: registeredOAuth ? { clientId, scope: "account:read" } : undefined,
    presentations: { claude: "sidebar" },
  } });
  ipc.exportClientPortalPackage.mockResolvedValue("claude-account-connector.zip");
  const copy = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
  try {
    await render();
    await openPortal();
    await choosePortalClient("claude");
    expect(element.querySelector("#portal-presentation").dataset.value).toBe("sidebar");
    expect(element.textContent).toContain("Claude 账户面板");
    expect(element.textContent).toContain("Add custom connector");
    expect(element.textContent).toContain("Artifacts");
    const thirdPartySetup = [...element.querySelectorAll("details")].find(
      details => details.querySelector("summary")?.textContent.includes("Claude 第三方 API"),
    );
    expect(thirdPartySetup.open).toBe(false);
    expect(thirdPartySetup.textContent).toContain("Streamable HTTP");
    expect(thirdPartySetup.textContent).toContain("Test this connection");
    expect(thirdPartySetup.textContent.includes("Bring your own client")).toBe(registeredOAuth);
    expect(thirdPartySetup.textContent.includes("「Customize → Connectors」，在该连接器右侧点「Connect」")).toBe(registeredOAuth);
    expect(thirdPartySetup.textContent).toContain("Pin（固定）");
    expect(thirdPartySetup.textContent).toContain("Pinned（已固定）点击同一会话");
    expect(thirdPartySetup.textContent).toContain("Expand view（展开视图）");
    expect(thirdPartySetup.textContent).toContain("若重启后未看到面板，在原会话重新请 Claude 打开账户面板");
    expect(thirdPartySetup.textContent).toContain("请让部署管理员核对 Claude 的 MCP Apps 渲染策略");
    expect(element.textContent).toContain("连接器地址已隐藏");
    expect(element.innerHTML).not.toContain(endpoint);
    expect(element.innerHTML).not.toContain(clientId);
    expect(element.textContent).not.toContain("在管理器查看余额");
    expect(copy).not.toHaveBeenCalled();
    await click("复制连接器地址");
    expect(copy).toHaveBeenCalledExactlyOnceWith(endpoint);
    expect(element.textContent).toContain("已复制连接器地址");
    await click("保存连接器说明");
    expect(ipc.exportClientPortalPackage).toHaveBeenCalledExactlyOnceWith("claude", "sidebar");
    expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
    await choosePortalClient("codex");
    expect(button("复制连接器地址")).toBeUndefined();
    expect(element.textContent).not.toContain("Claude 第三方 API");
  } finally {
    copy.mockRestore();
  }
});

test("Antigravity App is the default export when an IDE statusbar is also available", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal,
    antigravityAppMcpUrl: "https://service.example/mcp",
    presentations: { codex: null, claude: null, antigravity: "ideStatusBar" },
  } });
  ipc.exportClientPortalPackage.mockResolvedValue("antigravity-app.zip");
  await render();
  await openPortal();
  await choosePortalClient("antigravity");
  const select = element.querySelector("#portal-presentation");
  expect(select.textContent.trim()).toBe("Antigravity App 插件");
  expect(element.textContent).toContain("账户面板");
  expect(element.textContent).toContain("服务商启用右侧面板后");
  expect(element.textContent).toContain("右上角「⋯ → 插件」");
  expect(element.textContent).toContain("服务商主机 service.example");
  expect(button("安装到 Antigravity App")).toBeUndefined();
  await click("保存入口安装包");
  expect(ipc.exportClientPortalPackage).toHaveBeenLastCalledWith("antigravity");
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
});

test("an Antigravity App account panel without website or switch actions is available", async () => {
  const workbench = useWorkbench.getMockImplementation()();
  const scan = { os: "windows", codex: { notes: [] }, claude: { notes: [] }, antigravity: { notes: [] } };
  useWorkbench.mockReturnValue({ ...workbench, lifecycle: { ...workbench.lifecycle, scan } });
  ipc.getPrivacyMode.mockResolvedValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal,
    clients: { codex: false, claude: false, antigravity: true },
    actions: [], presentations: {},
    antigravityAppMcpUrl: "https://service.example/account/mcp",
  } });
  ipc.installAntigravityAppPlugin.mockResolvedValue("installed");
  ipc.exportClientPortalPackage.mockResolvedValue("antigravity-account.zip");
  await render();
  await openPortal();

  expect(element.querySelector("#portal-client").dataset.value).toBe("antigravity");
  expect(element.querySelector("#portal-presentation")).toBeNull();
  expect(element.querySelector(".portal-actions")).toBeNull();
  expect(element.textContent).toContain("服务商主机已隐藏");
  expect(element.textContent).not.toContain("service.example");
  expect(ipc.installAntigravityAppPlugin).not.toHaveBeenCalled();
  await click("安装到 Antigravity App");
  expect(ipc.installAntigravityAppPlugin).toHaveBeenCalledExactlyOnceWith();
  await click("保存入口安装包");
  expect(ipc.exportClientPortalPackage).toHaveBeenCalledExactlyOnceWith("antigravity");
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test.each(["windows", "linux"])("%s installs only the App package after an explicit action and preserves the ZIP option", async (os) => {
  const workbench = useWorkbench.getMockImplementation()();
  const scan = { os, codex: { notes: [] }, claude: { notes: [] }, antigravity: { notes: [] } };
  useWorkbench.mockReturnValue({ ...workbench, lifecycle: { ...workbench.lifecycle, scan } });
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal,
    antigravityAppMcpUrl: "https://service.example/mcp",
    presentations: { antigravity: "ideStatusBar" },
  } });
  const installing = Promise.withResolvers();
  ipc.installAntigravityAppPlugin.mockReturnValueOnce(installing.promise).mockResolvedValueOnce("already-exists");
  await render();
  await openPortal();
  await choosePortalClient("antigravity");
  expect(ipc.installAntigravityAppPlugin).not.toHaveBeenCalled();
  expect(button("保存入口安装包")).toBeTruthy();
  const firstInstallRecovery = "首次安装后，若「已安装」列出插件但左侧账户入口尚未出现，从插件的「⋯」菜单停用后重新启用。";
  const restartServer = "进入「MCP」，从账户服务的「⋯」菜单选择「Restart（重启）」。重启后，从左侧重新打开全页面板。右侧面板需先关闭旧标签再打开。";
  const reopenPanel = "从插件的「⋯」菜单停用后重新启用，再打开面板。";
  const restartApp = "重试后仍无法查询时，请完全退出 Antigravity App 再打开。";
  const textWithAppHelp = element.textContent;
  expect(textWithAppHelp).toContain(firstInstallRecovery);
  expect(textWithAppHelp).toContain(restartServer);
  expect(textWithAppHelp.indexOf(firstInstallRecovery)).toBeLessThan(textWithAppHelp.indexOf(restartServer));
  expect(textWithAppHelp.indexOf(restartServer)).toBeLessThan(textWithAppHelp.indexOf(reopenPanel));
  expect(element.textContent).toContain(reopenPanel + "入口仍未出现、连接一直显示 Starting… 或" + restartApp);
  await click("安装到 Antigravity App");
  expect(ipc.installAntigravityAppPlugin).toHaveBeenCalledExactlyOnceWith();
  expect(button("安装到 Antigravity App").disabled).toBe(true);
  await act(async () => installing.resolve("installed"));
  expect(element.textContent).toContain("插件已安装");
  expect(element.textContent).toContain(firstInstallRecovery);
  expect(element.textContent).toContain(restartServer);
  expect(element.textContent).toContain(reopenPanel);
  await click("安装到 Antigravity App");
  expect(element.textContent).toContain("插件已存在或安装位置已占用");

  await chooseSelect("#portal-presentation", "ideStatusBar");
  expect(button("安装到 Antigravity App")).toBeUndefined();
  expect(element.textContent).not.toContain("插件已存在或安装位置已占用");
  expect(element.textContent).not.toContain(firstInstallRecovery);
  expect(element.textContent).not.toContain(restartServer);
  expect(element.textContent).not.toContain(reopenPanel);
  expect(ipc.exportClientPortalPackage).not.toHaveBeenCalled();
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("macOS Services coexists with a sidebar and stays scoped to its requested client", async () => {
  const requestedHostPlacements = ["codexNativeMenu", "claudeTray", "antigravityDesktopStatusBar"];
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal, requestedHostPlacements,
    presentations: { codex: "sidebar", claude: null, antigravity: "ideStatusBar" } } });
  ipc.exportClientPortalPackage.mockResolvedValue("service.zip");
  await render();
  await openPortal();
  expect((await readSelectOptions("#portal-presentation")).map(o => o.value)).toEqual(["", "sidebar", "macServicesMenu"]);
  await chooseSelect("#portal-presentation", "macServicesMenu");
  expect(element.textContent).toContain("~/Library/Services");
  expect(element.textContent).toContain(`「${portal.displayName} · 预览切回官方」`);
  expect(ipc.exportClientPortalPackage).not.toHaveBeenCalled();
  await click("保存入口安装包");
  expect(ipc.exportClientPortalPackage.mock.calls).toEqual([["codex", "macServicesMenu"]]);
  await choosePortalClient("claude");
  expect(element.querySelector("#portal-presentation")).toBeNull();
  expect(element.textContent).toContain("Claude 现有系统托盘尚未接入");
  await choosePortalClient("antigravity");
  expect((await readSelectOptions("#portal-presentation")).map(o => o.value)).toEqual(["", "ideStatusBar"]);
  expect(element.textContent).toContain("独立 Antigravity Desktop 的状态栏尚未接入");
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a requested native menu can be exported independently of a sidebar", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal, requestedHostPlacements: ["claudeNativeMenu"] } });
  await render();
  await openPortal();
  await choosePortalClient("claude");
  expect((await readSelectOptions("#portal-presentation")).map(o => o.value)).toEqual(["", "macServicesMenu"]);
  expect(ipc.exportClientPortalPackage).not.toHaveBeenCalled();
});

const monitoredPortal = { ...portal, statusEnabled: true };

test("a saved hide survives remount without committing an amount or low-balance text before or after restore", async () => {
  let saved = false;
  ipc.getPrivacyMode.mockImplementation(async () => saved);
  ipc.setPrivacyMode.mockImplementation(async hidden => { saved = hidden; });
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
  ipc.getClientPortalStatus.mockResolvedValue({ mode: "live", balanceCny: 4.25, lowBalance: true, homepageLabel: null });
  await render();
  await click("隐私模式：已关闭");
  expect(saved).toBe(true);
  await act(async () => root.render(null));

  const restore = Promise.withResolvers();
  ipc.getPrivacyMode.mockReturnValueOnce(restore.promise);
  latest = statusLink("codex", "restarted-status");
  const frames = [];
  await render(() => frames.push(element.textContent));
  expect(button("正在读取隐私设置…").disabled).toBe(true);
  expect(portalStatus().textContent).toContain("余额已隐藏");
  await act(async () => restore.resolve(saved));
  expect(button("隐私模式：已开启")).toBeTruthy();
  expect(frames.join("\n")).not.toMatch(/4\.25|余额较低/);
  expect(ipc.setPrivacyMode.mock.calls).toEqual([[true]]);

  await click("隐私模式：已开启");
  expect(portalStatus().textContent).toContain("4.25");
  expect(saved).toBe(false);
  await act(async () => root.render(null));
  await render();
  expect(button("隐私模式：已关闭")).toBeTruthy();
  expect(ipc.setPrivacyMode.mock.calls).toEqual([[true], [false]]);
});

test("an unavailable preference stays masked and may be repaired with an explicit hide", async () => {
  vi.useFakeTimers();
  try {
    ipc.getPrivacyMode.mockRejectedValueOnce(new Error(apiKey)).mockResolvedValueOnce(undefined);
    await render();
    expect(element.textContent).toContain("无法读取隐私设置");
    expect(element.textContent).not.toContain(apiKey);
    await act(async () => vi.advanceTimersByTimeAsync(2000));
    expect(ipc.getPrivacyMode).toHaveBeenCalledTimes(2);
    expect(ipc.setPrivacyMode).not.toHaveBeenCalled();
    expect(useWorkbench.mock.calls.every(([hidden]) => hidden)).toBe(true);
    await click("保存为开启");
    expect(ipc.setPrivacyMode.mock.calls).toEqual([[true]]);
    expect(button("隐私模式：已开启")).toBeTruthy();
    await act(async () => vi.advanceTimersByTimeAsync(2000));
    expect(ipc.getPrivacyMode).toHaveBeenCalledTimes(2);
  } finally { vi.useRealTimers(); }
});

test("a pending reveal stays masked on every commit and cannot enqueue another choice before acknowledgement", async () => {
  const reveal = Promise.withResolvers();
  ipc.getPrivacyMode.mockResolvedValue(true);
  ipc.setPrivacyMode.mockReturnValueOnce(reveal.promise).mockResolvedValue();
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
  ipc.getClientPortalStatus.mockResolvedValue({ mode: "live", balanceCny: 4.25, lowBalance: true, homepageLabel: null });
  latest = statusLink("codex", "pending-reveal");
  const frames = [];
  await render(() => frames.push(element.textContent));
  await click("隐私模式：已开启");
  expect(button("正在保存隐私设置…").disabled).toBe(true);
  await click("正在保存隐私设置…");
  expect(ipc.setPrivacyMode.mock.calls).toEqual([[false]]);
  expect(frames.join("\n")).not.toMatch(/4\.25|余额较低/);
  await act(async () => reveal.resolve());
  expect(portalStatus().textContent).toContain("4.25");
  await click("隐私模式：已关闭");
  expect(ipc.setPrivacyMode.mock.calls).toEqual([[false], [true]]);
  expect(button("隐私模式：已开启")).toBeTruthy();
  expect(portalStatus().textContent).toContain("余额已隐藏");
});

test("a failed write keeps sensitive content hidden; only hiding is retried automatically", async () => {
  vi.useFakeTimers();
  try {
    ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
    ipc.getClientPortalStatus.mockResolvedValue({ mode: "live", balanceCny: 4.25, lowBalance: true, homepageLabel: null });
    latest = statusLink("codex", "save-failure");
    await render();
    expect(portalStatus().textContent).toContain("4.25");
    ipc.setPrivacyMode.mockRejectedValueOnce(new Error(apiKey));
    await click("隐私模式：已关闭");
    expect(element.textContent).toContain("隐私设置尚未保存");
    expect(element.textContent).not.toMatch(/4\.25|余额较低/);
    expect(element.textContent).not.toContain(apiKey);
    await act(async () => vi.advanceTimersByTimeAsync(2000));
    expect(ipc.setPrivacyMode.mock.calls).toEqual([[true], [true]]);
    ipc.setPrivacyMode.mockRejectedValueOnce(new Error(apiKey));
    await click("隐私模式：已开启");
    await act(async () => vi.advanceTimersByTimeAsync(4000));
    expect(ipc.setPrivacyMode.mock.calls).toEqual([[true], [true], [false]]);
    expect(portalStatus().textContent).toContain("余额已隐藏");
    await click("重试关闭隐私模式");
    expect(portalStatus().textContent).toContain("4.25");
  } finally { vi.useRealTimers(); }
});

test.each([
  ["default build", { ...locked, flavorId: defaultFlavorId, clientPortal: null }],
  ["remote Claude only", { ...locked, clientPortal: { ...monitoredPortal, presentations: { claude: "sidebar" } } }],
])("%s restores and saves the local privacy preference independently of the Codex sidebar", async (_, flavor) => {
  ipc.getBuildFlavor.mockResolvedValue(flavor);
  ipc.getPrivacyMode.mockResolvedValue(true);
  await render();
  expect(button("隐私模式：已开启")).toBeTruthy();
  expect(ipc.setPrivacyMode).not.toHaveBeenCalled();
  await click("隐私模式：已开启");
  expect(ipc.setPrivacyMode.mock.calls).toEqual([[false]]);
  expect(ipc.getClientPortalStatus).not.toHaveBeenCalled();
});
const directStatus = { mode: "direct", balanceCny: null, lowBalance: false, homepageLabel: null };
const invalidStatus = { ...directStatus, mode: "invalidKey", homepageLabel: "访问官网首页" };
const portalStatus = () => element.querySelector('[aria-label="服务商状态"]');
const focusWindow = () => act(async () => { window.dispatchEvent(new Event("focus")); });
const statusLink = (client, id) => ({ id, kind: "portalStatus", client, providerHost: null });

test("cold host activation waits for its build policy and opens the requested account without a switch preview", async () => {
  const boot = Promise.withResolvers();
  ipc.getBuildFlavor.mockReturnValueOnce(boot.promise);
  ipc.getClientPortalStatus.mockResolvedValue(directStatus);
  latest = statusLink("claude-desktop", "read-claude");
  await render();
  expect(element.querySelector("#connection-client")).toBeNull();
  expect(ipc.discardConnectionImport).not.toHaveBeenCalled();
  expect(ipc.getClientPortalStatus).not.toHaveBeenCalled();
  await act(async () => boot.resolve({ ...locked, clientPortal: monitoredPortal }));
  expect(element.querySelector("#portal-client").dataset.value).toBe("claude");
  expect(ipc.discardConnectionImport.mock.calls).toEqual([["read-claude"]]);
  expect(ipc.getClientPortalStatus.mock.calls).toEqual([["claude", false]]);
  await arrive(statusLink("codex", "read-codex"));
  expect(element.querySelector("#portal-client").dataset.value).toBe("codex");
  await choosePortalClient("claude");
  await arrive(statusLink("codex", "read-codex-again"));
  expect(element.querySelector("#portal-client").dataset.value).toBe("codex");
  await arrive(statusLink("claude-desktop", "read-claude-again"));
  await click("开始使用");
  await openPortal();
  expect(element.querySelector("#portal-client").dataset.value).toBe("codex");
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test.each([
  ["default build", { ...locked, flavorId: defaultFlavorId, clientPortal: monitoredPortal }, "codex"],
  ["static", locked, "codex"],
  ["disabled client", { ...locked, clientPortal: { ...monitoredPortal, clients: { ...portal.clients, claude: false } } }, "claude-desktop"],
  ["unsupported client", { ...locked, clientPortal: monitoredPortal }, "claude-code"],
])("ignores a %s account status activation without reading any credential or connection preview", async (_name, flavor, client) => {
  ipc.getBuildFlavor.mockResolvedValue(flavor);
  latest = statusLink(client, "unavailable-status");
  await render();
  expect(ipc.discardConnectionImport.mock.calls).toEqual([["unavailable-status"]]);
  expect(portalStatus()).toBeNull();
  expect(element.querySelector("#portal-client")).toBeNull();
  expect(element.querySelector("#connection-client")).toBeNull();
  expect(ipc.getClientPortalStatus).not.toHaveBeenCalled();
  expect(ipc.previewConnectionImport).not.toHaveBeenCalled();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a host status link retires an old confirmation and a superseded status link cannot override a newer connection", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
  ipc.getClientPortalStatus.mockResolvedValue(directStatus);
  latest = official;
  await render();
  await click("预览变更");
  expect(diff()).toBeTruthy();
  await arrive(statusLink("codex", "read-status"));
  expect(element.querySelector("#portal-client").dataset.value).toBe("codex");
  expect(diff()).toBeNull();
  expect(button("确认切换")).toBeUndefined();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledWith(preview.confirmation);
  const stale = Promise.withResolvers();
  ipc.discardConnectionImport.mockReturnValueOnce(stale.promise);
  await arrive(statusLink("claude-desktop", "replaced"));
  const successor = { ...official, id: "new-official" };
  await arrive(successor);
  await act(async () => stale.resolve(false));
  expect(external().textContent).toContain("官方订阅");
  expect(element.querySelector("#portal-client")).toBeNull();
  expect(ipc.getClientPortalStatus.mock.calls).toEqual([["codex", false]]);
  expect(ipc.previewConnectionImport.mock.calls).toEqual([[official.id]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("live balance and its warning respect privacy; transient L2 failure leaves L1 shortcuts usable", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
  ipc.getClientPortalStatus.mockResolvedValueOnce({
    ...directStatus, mode: "live", balanceCny: 12.5, lowBalance: true, homepageLabel: "访问官网首页",
  });
  await render();
  expect(ipc.getClientPortalStatus).not.toHaveBeenCalled();
  await openPortal();
  expect(ipc.getClientPortalStatus.mock.calls).toEqual([["codex", false]]);
  expect(portalStatus().textContent).toContain("12.50");
  expect(portalStatus().textContent).toContain("余额较低");
  expect(button("访问官网首页")).toBeUndefined();
  await click("隐私模式：已关闭");
  expect(portalStatus().textContent).toContain("余额已隐藏");
  expect(element.innerHTML).not.toContain("12.50");
  expect(element.innerHTML).not.toContain("余额较低");
  const refresh = Promise.withResolvers();
  ipc.getClientPortalStatus.mockReturnValueOnce(refresh.promise);
  await click("刷新状态");
  expect(ipc.getClientPortalStatus.mock.calls).toEqual([["codex", false], ["codex", true]]);
  await act(async () => refresh.reject(new Error("unauthorized response body " + apiKey)));
  expect(portalStatus().textContent).toContain("余额查询失败");
  expect(element.querySelector(".client-portal [role=alert]")).toBeNull();
  expect(element.innerHTML).not.toContain(apiKey);
  expect(button("访问官网首页")).toBeUndefined();
  await click("查看套餐");
  expect(ipc.activateClientPortalAction.mock.calls).toEqual([["codex", "balance"]]);
});

test("the provider summary hides the amount on blur and ignores a late refresh", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
  const pending = Promise.withResolvers();
  const live = { ...directStatus, mode: "live", balanceCny: 41.25, lowBalance: true };
  ipc.getClientPortalStatus.mockResolvedValueOnce(live)
    .mockReturnValueOnce(pending.promise)
    .mockResolvedValueOnce({ ...live, balanceCny: 31.95 });
  await render();
  await openPortal();
  expect(portalStatus().textContent).toContain("41.25");
  await click("刷新状态");
  await act(async () => window.dispatchEvent(new Event("blur")));
  await act(async () => pending.resolve(live));
  expect(portalStatus().textContent).toContain("余额已隐藏");
  expect(portalStatus().innerHTML).not.toMatch(/41\.25|余额较低/);
  await focusWindow();
  expect(portalStatus().textContent).toContain("31.95");
  await act(async () => window.dispatchEvent(new Event("blur")));
  expect(portalStatus().innerHTML).not.toMatch(/31\.95|余额较低/);
});

test("only confirmed invalid status exposes the homepage; rechecking and returning to official hide it", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
  ipc.getClientPortalStatus.mockResolvedValue(invalidStatus);
  await render();
  await openPortal();
  expect(portalStatus().textContent).toContain("服务商密钥未生效");
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
  await click("访问官网首页");
  expect(ipc.activateClientPortalAction.mock.calls).toEqual([["codex", "homepage"]]);
  const next = Promise.withResolvers();
  ipc.getClientPortalStatus.mockReturnValueOnce(next.promise);
  await click("重新检测");
  expect(button("访问官网首页")).toBeUndefined();
  await act(async () => next.resolve({ ...directStatus, homepageLabel: "访问官网首页" }));
  expect(button("访问官网首页")).toBeUndefined();
  await focusWindow();
  expect(ipc.getClientPortalStatus).toHaveBeenCalledTimes(3);
  ipc.getClientPortalStatus.mockResolvedValueOnce(invalidStatus);
  await act(async () => window.dispatchEvent(new Event("blur")));
  await focusWindow();
  expect(button("访问官网首页")).toBeTruthy();
  ipc.getClientPortalStatus.mockResolvedValueOnce({ ...invalidStatus, mode: "official" });
  await act(async () => window.dispatchEvent(new Event("blur")));
  await focusWindow();
  expect(portalStatus().textContent).toContain("当前使用官方订阅");
  expect(button("访问官网首页")).toBeUndefined();
  expect(ipc.getClientPortalStatus.mock.calls).toEqual([
    ["codex", false], ["codex", false], ["codex", true], ["codex", false], ["codex", false],
  ]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a late status result cannot reveal a previous client's homepage and Antigravity probes its own status cleanly", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
  const first = Promise.withResolvers(), latest = Promise.withResolvers(), agStatus = Promise.withResolvers();
  ipc.getClientPortalStatus
    .mockReturnValueOnce(first.promise)
    .mockReturnValueOnce(latest.promise)
    .mockReturnValueOnce(agStatus.promise);
  await render();
  await openPortal();
  await choosePortalClient("claude");
  await act(async () => latest.resolve(directStatus));
  await act(async () => first.resolve(invalidStatus));
  expect(portalStatus().textContent).toContain("余额查询失败");
  expect(button("访问官网首页")).toBeUndefined();
  await choosePortalClient("antigravity");
  await act(async () => agStatus.resolve({ ...directStatus, mode: "official" }));
  expect(portalStatus().textContent).toContain("当前使用官方订阅");
  expect(button("访问官网首页")).toBeUndefined();
  expect(ipc.getClientPortalStatus.mock.calls).toEqual([
    ["codex", false], ["claude", false], ["antigravity", false],
  ]);
  await choosePortalClient("codex");
  expect(ipc.getClientPortalStatus.mock.calls.at(-1)).toEqual(["codex", false]);
  await click("开始使用");
  await focusWindow();
  expect(ipc.getClientPortalStatus).toHaveBeenCalledTimes(4);
});

test("duplicate focus notifications do not requeue a status read, real blur invalidates the old response", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: monitoredPortal });
  const previous = Promise.withResolvers(), current = Promise.withResolvers();
  ipc.getClientPortalStatus.mockResolvedValueOnce(directStatus)
    .mockReturnValueOnce(previous.promise).mockReturnValueOnce(current.promise);
  await render();
  await openPortal();
  await click("刷新状态");
  await focusWindow();
  await focusWindow();
  expect(ipc.getClientPortalStatus.mock.calls).toEqual([["codex", false], ["codex", true]]);
  await act(async () => window.dispatchEvent(new Event("blur")));
  await focusWindow();
  await focusWindow();
  await act(async () => previous.resolve(invalidStatus));
  expect(button("访问官网首页")).toBeUndefined();
  expect(portalStatus().textContent).not.toContain("密钥未生效");
  expect(ipc.getClientPortalStatus.mock.calls).toEqual([["codex", false], ["codex", true], ["codex", false]]);
  await click("隐私模式：已关闭");
  await act(async () => current.resolve({ ...directStatus, mode: "live", balanceCny: 19.87, lowBalance: true }));
  expect(portalStatus().textContent).toContain("余额已隐藏");
  expect(element.innerHTML).not.toContain("19.87");
  expect(element.innerHTML).not.toContain("余额较低");
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
});

test.each(["macos", "darwin"])("Antigravity offers an explicit app plugin install in the %s connections header", async os => {
  const scan = { ...windowsCodexScan, os, arch:"aarch64", antigravity:{ detected:true, notes:[] } };
  const onAuditUpdated = vi.fn();
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal,
    antigravityAppMcpUrl:"https://service.example/account/mcp",
  } });
  ipc.installAntigravityAppPlugin.mockResolvedValue("installed");
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <ClientConnections client="antigravity" actions={{}} scan={scan} lifecycle={{scan}}
      privacyMode={false} onAuditUpdated={onAuditUpdated} />
  </BusyProvider></FlavorProvider>));
  expect(ipc.installAntigravityAppPlugin).not.toHaveBeenCalled();
  await click("安装 Antigravity 插件");
  expect(ipc.installAntigravityAppPlugin).toHaveBeenCalledOnce();
  expect(onAuditUpdated).toHaveBeenCalledOnce();
  expect(element.textContent).toContain("插件已安装");
});

test("Mac plugin setup requires a click and distinguishes exported, installed and loaded states", async () => {
  const model = useWorkbench.getMockImplementation()();
  const scan = { os: "macos", codex: { detected: true, notes: [] }, claude: { detected: true, notes: [] }, antigravity: { detected: true, notes: [] } };
  useWorkbench.mockReturnValue({ ...model, lifecycle: { ...model.lifecycle, scan } });
  ipc.getBuildFlavor.mockResolvedValue({ ...locked, clientPortal: { ...portal,
    codexInProcessSidebar: true,
    presentations: { codex: "sidebar", claude: "sidebar", antigravity: "ideStatusBar" },
  } });
  ipc.installAntigravityAppPlugin.mockResolvedValue("installed");
  ipc.installCodexNativeMcpPlugin.mockResolvedValue({
    marketplaceCommand: "codex plugin marketplace add '/Users/test-user/plugin' && codex plugin add demo@demo",
    alreadyInstalled: true,
  });
  ipc.exportClientPortalPackage.mockResolvedValue("fixture.mcpb");
  ipc.getPrivacyMode.mockResolvedValue(true);
  await render();
  await openPortal();
  expect(element.querySelector(".portal-advanced-export").open).toBe(true);
  expect(element.querySelector("#portal-presentation").textContent.trim()).toBe("Codex 全局侧栏");
  expect(ipc.installCodexNativeMcpPlugin).not.toHaveBeenCalled();
  expect(ipc.installAntigravityAppPlugin).not.toHaveBeenCalled();
  await click("生成免 Node 安装命令");
  expect(element.textContent).toContain("仍需在终端执行");
  expect(element.innerHTML).not.toContain("test-user");
  await click("隐私模式：已开启");
  expect(element.textContent).toContain("codex plugin add demo@demo");
  await chooseSelect("#portal-presentation", "");
  expect(button("生成免 Node 安装命令")).toBeUndefined();
  await choosePortalClient("claude");
  expect(element.textContent).toContain("未配置远程账户面板");
  await click("保存入口安装包");
  expect(ipc.exportClientPortalPackage.mock.calls).toEqual([["claude"]]);
  expect(element.textContent).toContain("还需在客户端安装");
  await choosePortalClient("antigravity");
  expect(element.textContent).toContain("仅提供服务链接");
  expect(ipc.installAntigravityAppPlugin).not.toHaveBeenCalled();
  await click("安装到 Antigravity App");
  expect(ipc.installAntigravityAppPlugin).toHaveBeenCalledTimes(1);
  expect(element.textContent).toContain("请在 Antigravity App");
  await choosePortalClient("codex");
  expect(element.innerHTML).not.toContain("test-user");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.activateClientPortalAction).not.toHaveBeenCalled();
});

test.each([
  { reason: "config_drift" },
  { message: "配置在预览后发生变化，请重新预览或核对未决切换。" },
])("Claude official preview conflict is scoped to the request and expires on cancel (%o)", async (detail) => {
  const publishNotice = vi.fn();
  useWorkbench.mockReturnValue({ ...useWorkbench(), publishNotice });
  ipc.getBuildFlavor.mockResolvedValue(locked);
  ipc.previewConnectionImport.mockRejectedValueOnce({
    code: "precondition_failed", ...detail, diagnostics: apiKey,
  });
  await render();
  const draft = { ...official, client: "claude-desktop" };
  await arrive(draft);
  await click("预览变更");
  expect(publishNotice).not.toHaveBeenCalled();
  const guidance = "请核对 Claude Desktop 的线路配置";
  expect(element.textContent).toContain(guidance);
  expect(element.innerHTML).not.toContain(apiKey);
  expect(button("确认切换")).toBeUndefined();
  expect(button("取消请求").disabled).toBe(false);
  await click("取消请求");
  expect(element.textContent).not.toContain(guidance);
  expect(external()).toBeNull();
  expect(ipc.discardConnectionImport.mock.calls).toEqual([[draft.id]]);
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("retrying Claude official preview clears only that request's failure and still requires consent", async () => {
  const publishNotice = vi.fn();
  useWorkbench.mockReturnValue({ ...useWorkbench(), publishNotice });
  ipc.getBuildFlavor.mockResolvedValue(locked);
  ipc.previewConnectionImport
    .mockRejectedValueOnce(JSON.stringify({
      code: "precondition_failed", reason: "managed_desktop", message: apiKey,
    }))
    .mockResolvedValueOnce({ ...preview, from: "Provider", to: "Official", providerHost: null });
  await render();
  await arrive({ ...official, client: "claude-desktop" });
  await click("预览变更");
  expect(element.textContent).toContain("管理员配置");
  expect(element.innerHTML).not.toContain(apiKey);
  await click("预览变更");
  expect(element.textContent).not.toContain("管理员配置");
  expect(button("确认切换")).toBeTruthy();
  expect(publishNotice).not.toHaveBeenCalled();
  await click("取消预览");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(external()).toBeNull();
});

test("revoking rechecks the effective handler even when Settings never takes focus", async () => {
  let active = true;
  ipc.getCcSwitchImportEnabled.mockResolvedValue(true);
  ipc.setCcSwitchImportEnabled.mockImplementation(async value => { active = value; });
  ipc.getCcSwitchDefaultStatus.mockImplementation(async () => active);
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  await render();
  await click("Codex");
  await openImportTool("CC Switch 配置导入");
  expect(element.querySelector('[role="dialog"]').textContent).toContain("已接管");
  await click("撤销接管");
  expect(element.querySelector('[role="dialog"]').textContent).toContain("未接管");
  expect(button("打开 Windows 设置")).toBeUndefined();
  expect(ipc.openCcSwitchDefaultApps).not.toHaveBeenCalled();
});

test("another copy cannot repoint the candidate or revoke the owner's opt-in", async () => {
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, allowedEndpointHosts: [], presets: [] });
  ipc.getCcSwitchImportEnabled.mockResolvedValue(true);
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(false);
  const conflict = { code: "operation_busy", message: "private diagnostic" };
  ipc.openCcSwitchDefaultApps.mockRejectedValueOnce(conflict);
  ipc.setCcSwitchImportEnabled.mockRejectedValueOnce(conflict);
  await render();
  await click("Codex");
  await openImportTool("CC Switch 配置导入");
  const dialog = element.querySelector('[role="dialog"]');
  expect(dialog.textContent).toContain("待设置默认应用");
  for (const action of ["打开 Windows 设置", "撤销接管"]) {
    await click(action);
    expect(dialog.textContent).toContain("原副本撤销接管");
    expect(dialog.textContent).not.toContain("private diagnostic");
    expect(dialog.textContent).toContain("待设置默认应用");
  }
  expect(ipc.setCcSwitchImportEnabled.mock.calls).toEqual([[false]]);
});
