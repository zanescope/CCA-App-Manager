import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { BusyProvider } from "../../src/shared/BusyButton";
import { ConnectionsPage } from "../../src/features/connections/ConnectionsPage";
import * as ipc from "../../src/shared/ipc";
import { flavorId } from "../../compatibility/policy.json";

vi.mock("../../src/shared/ipc");
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: vi.fn() }));
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let root, container;
const action = "重新预览会话同步";
const applied = vi.fn();
const status = {
  slot: "Official", hasSavedProvider: true, hasStagedProvider: false,
  recoveryPending: false, canReturnOfficial: false,
};
const copy = { key: "desktop-a", label: "当前安装", multiple: false, shared: false };
const bucket = token => ({ token, label: "private-" + token, sessions: 3, lastActivityMs: 1700000000000 });
const receipt = (slot = "Official", multiple = false) => ({
  confirmation: "opaque-repair", from: slot, to: slot, files: [], fields: [],
  synchronizeHistory: true, providerHost: null,
  claudeSessions: {
    source: (multiple ? ["src1", "src2"] : ["src1"]).map(bucket),
    target: (multiple ? ["dst1", "dst2"] : ["dst1"]).map(bucket),
  },
});
const render = (props = {}) => act(async () => root.render(
  <FlavorProvider><BusyProvider>
    <ConnectionsPage os="windows" lockedClient="claude-desktop" installation={copy}
      privacyMode={false} onApplied={applied} {...props} />
  </BusyProvider></FlavorProvider>,
));
const button = name => [...container.querySelectorAll("button")].find(b => b.textContent === name);
const dialog = () => container.querySelector('[role="dialog"]');
async function click(element) {
  expect(element).toBeTruthy();
  expect(element.disabled).toBe(false);
  await act(async () => element.click());
}
async function menu() {
  const trigger = container.querySelector('[aria-label="更多配置操作"][aria-haspopup="menu"]');
  if (trigger && !trigger.disabled && trigger.getAttribute("aria-expanded") !== "true") await click(trigger);
}
async function open(value = receipt()) {
  await menu();
  expect(button(action)).toBeTruthy();
  ipc.previewClaudeSessionRepair.mockResolvedValueOnce(value);
  await click(button(action));
}

beforeEach(() => {
  vi.resetAllMocks();
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({
    schemaVersion: 2, flavorId, allowCustomEndpoints: true, alwaysAllowOfficialSubscription: true,
    allowedEndpointHosts: [], defaultPresetId: null, presets: [],
  });
  ipc.getCcSwitchImportEnabled.mockResolvedValue(false);
  ipc.listConnectionProfiles.mockResolvedValue([]);
  ipc.getConnectionStatus.mockResolvedValue(status);
  ipc.checkAppProcesses.mockResolvedValue({ app: "claude", runningProcesses: [], blocking: false, guidance: "" });
  ipc.confirmConnectionSwitch.mockResolvedValue("Official");
  ipc.discardConnectionPreview.mockResolvedValue(true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
});

test("one bucket still needs consent to sync into the current official slot without switching", async () => {
  await render();
  expect(dialog()).toBeNull();
  await open();
  expect(ipc.previewClaudeSessionRepair).toHaveBeenCalledExactlyOnceWith();
  expect(dialog().textContent).toContain("服务商 → 官方");
  expect(dialog().textContent).toContain("不切换线路");
  expect(dialog().textContent).toContain("private-src1");
  expect(dialog().textContent).toContain("private-dst1");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(button("保存配置")?.disabled).not.toBe(false);
  await click(button("确认同步会话"));
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledExactlyOnceWith("claude-desktop", "opaque-repair.src1.dst1");
  expect(ipc.previewConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.saveConnectionProvider).not.toHaveBeenCalled();
  expect(ipc.discardConnectionPreview).not.toHaveBeenCalled();
  expect(dialog()).toBeNull();
  expect(applied).toHaveBeenCalledTimes(1);
});

test("a masked provider preview requires an explicit choice on both sides", async () => {
  ipc.getConnectionStatus.mockResolvedValue({ ...status, slot: "Provider", canReturnOfficial: true });
  ipc.confirmConnectionSwitch.mockResolvedValue("Provider");
  await render({ privacyMode: true });
  await open(receipt("Provider", true));
  expect(dialog().textContent).toContain("官方 → 服务商");
  expect(dialog().innerHTML).not.toContain("private-");
  expect(dialog().innerHTML).not.toContain("opaque-repair");
  expect(dialog().textContent).not.toContain("最近活动");
  const radios = dialog().querySelectorAll("input[type=radio]");
  expect(radios).toHaveLength(4);
  expect(button("确认同步会话").disabled).toBe(true);
  await click(radios[1]);
  expect(button("确认同步会话").disabled).toBe(true);
  await click(radios[2]);
  await click(button("确认同步会话"));
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledExactlyOnceWith("claude-desktop", "opaque-repair.src2.dst1");
});

test.each([
  ["macOS", { os: "macos" }, status],
  ["Linux", { os: "linux" }, status],
  ["Claude Code", { lockedClient: "claude-code" }, status],
  ["swapping copies", { switching: true }, status],
  ["unknown slot", {}, { ...status, slot: null }],
  ["pending switch", {}, { ...status, recoveryPending: true }],
  ["draft only", {}, { ...status, hasSavedProvider: false, hasStagedProvider: true }],
  ["import", { pendingImport: { id: "import", client: "claude-desktop", kind: "official" } }, status],
])("no repair entry for %s", async (_, props, observed) => {
  ipc.getConnectionStatus.mockResolvedValue(observed);
  await render(props);
  await menu();
  expect(button(action)).toBeUndefined();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test.each(["escape", "copy", "client", "expiry"])("a repair receipt is released on %s", async reason => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  await render();
  await open();
  const stale = button("确认同步会话");
  if (reason === "escape") await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", cancelable: true })));
  if (reason === "copy") await render({ installation: { ...copy, key: "desktop-b" } });
  if (reason === "client") await render({ lockedClient: "claude-code" });
  if (reason === "expiry") await act(async () => vi.advanceTimersByTimeAsync(300_001));
  expect(dialog()).toBeNull();
  expect(ipc.discardConnectionPreview).toHaveBeenCalledExactlyOnceWith("opaque-repair");
  await act(async () => stale.click());
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  expect(ipc.previewClaudeSessionRepair).toHaveBeenCalledTimes(1);
});

test("a late preview for a retired copy is discarded without exposing the session labels", async () => {
  let deliver;
  const pending = new Promise(resolve => { deliver = resolve; });
  await render();
  await open(pending);
  await render({ installation: { ...copy, key: "desktop-b" } });
  await act(async () => deliver(receipt()));
  expect(ipc.discardConnectionPreview).toHaveBeenCalledExactlyOnceWith("opaque-repair");
  expect(container.innerHTML).not.toContain("private-");
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a regular connection preview excludes session repair until cancellation", async () => {
  ipc.getConnectionStatus.mockResolvedValue({ ...status, slot: "Provider", canReturnOfficial: true });
  ipc.previewConnectionSwitch.mockResolvedValue({
    ...receipt(), from: "Provider", to: "Official", synchronizeHistory: true,
    confirmation: "ordinary-preview", claudeSessions: undefined,
  });
  await render();
  await menu();
  await click(button("无损还原"));
  expect(ipc.previewConnectionSwitch).toHaveBeenCalledExactlyOnceWith("claude-desktop", { kind: "official" });
  expect(button("取消预览")).toBeTruthy();
  await menu();
  expect(button(action)).toBeUndefined();
  expect(ipc.previewClaudeSessionRepair).not.toHaveBeenCalled();
  await click(button("取消预览"));
  expect(ipc.discardConnectionPreview).toHaveBeenCalledExactlyOnceWith("ordinary-preview");
  await menu();
  expect(button(action)).toBeTruthy();
});

test("a status read error cannot authorize a session preview", async () => {
  ipc.getConnectionStatus.mockRejectedValue(new Error("private-status-detail"));
  await render();
  await menu();
  expect(button(action)).toBeUndefined();
  expect(ipc.previewClaudeSessionRepair).not.toHaveBeenCalled();
});

test.each([
  { ...receipt(), to: "Provider" },
  { ...receipt(), from: "Provider", to: "Provider" },
  { ...receipt(), files: [["claude_desktop_config.json", "Update"]] },
  { ...receipt(), fields: [{ file: "config.json", field: "apiKey" }] },
  { ...receipt(), providerHost: "other.example.test" },
  { ...receipt(), synchronizeHistory: false },
  { ...receipt(), claudeSessions: undefined },
  { ...receipt(), claudeSessions: { source: [], target: [bucket("dst")] } },
])("a preview without a matching same-slot transfer is discarded", async stale => {
  await render();
  await open(stale);
  expect(ipc.discardConnectionPreview).toHaveBeenCalledExactlyOnceWith("opaque-repair");
  expect(dialog()).toBeNull();
  expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
});

test("a pending confirmation excludes competing actions, even on same-frame double clicks", async () => {
  let finish;
  ipc.confirmConnectionSwitch.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  await render();
  await open();
  const confirm = button("确认同步会话");
  await act(async () => { confirm.click(); confirm.click(); });
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
  expect(button("取消预览").disabled).toBe(true);
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key:"Escape", cancelable:true })));
  expect(dialog()).toBeTruthy();
  await render({ installation: { ...copy, key: "desktop-b" } });
  expect(dialog()).toBeNull();
  await act(async () => finish("Official"));
  expect(ipc.discardConnectionPreview).not.toHaveBeenCalled();
  expect(applied).not.toHaveBeenCalled();
  expect(container.textContent).not.toContain("已同步所选");
});

test("failed confirmation is private and does not reissue or retry the operation", async () => {
  ipc.confirmConnectionSwitch.mockRejectedValue({ code: "process_running", message: "private-error-value" });
  await render();
  await open();
  await click(button("确认同步会话"));
  expect(dialog()).toBeNull();
  expect(container.innerHTML).not.toContain("private-error-value");
  expect(container.textContent).toContain("重新预览");
  expect(ipc.confirmConnectionSwitch).toHaveBeenCalledTimes(1);
  expect(ipc.previewClaudeSessionRepair).toHaveBeenCalledTimes(1);
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
});
