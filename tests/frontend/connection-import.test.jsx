import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "../../src/app/App";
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
const button = name => [...element.querySelectorAll("button")].find(b => b.textContent === name);
const password = () => element.querySelector('input[type="password"]');
const external = () => element.querySelector('[aria-label="外部连接请求"]');
const diff = () => element.querySelector('[aria-label="变更预览"]');
async function render() {
  await act(async () => root.render(<StrictMode><BusyProvider><App /></BusyProvider></StrictMode>));
}
async function click(name) {
  const target = button(name);
  expect(target).toBeTruthy();
  await act(async () => target.click());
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
    notifications: [], lifecycle: { scan: null }, localization: {}, verification: { apiKey: "" },
    audit: { auditLogs: [], refreshAuditLogs: refreshAudit },
  });
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false });
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: false, allowedEndpointHosts: [host], presets: [] });
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Official", hasSavedProvider: false, recoveryPending: false });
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
  await render();
  await act(async () => wake({ payload: { rawUrl: apiKey, confirm: true } }));
  expect(external()).toBeNull();
  expect(element.innerHTML).not.toContain(apiKey);
  await click("③ 接口配置");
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
  await click("① 汉化与备份管理");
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
  await click("③ 接口配置");
  expect(ipc.listenConnectionImport).not.toHaveBeenCalled();
  expect(ipc.getPendingConnectionImport).not.toHaveBeenCalled();
  expect(password()).toBeNull();
  expect(external()).toBeNull();
});
