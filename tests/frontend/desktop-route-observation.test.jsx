import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import * as ipc from "../../src/shared/ipc";
import { useConnectionPanel } from "../../src/features/connections/useConnectionPanel";
import { useWorkbenchNavigation } from "../../src/app/useWorkbenchNavigation";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let root, node, panel, navigation;

beforeEach(() => {
  vi.resetAllMocks();
  vi.useFakeTimers();
  node = document.createElement("div");
  document.body.append(node);
  root = createRoot(node);
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.listConnectionProfiles.mockResolvedValue([]);
  ipc.getConnectionStatus.mockResolvedValue({
    slot: "Provider", savedProfileId: "first", activeModel: "model", hasSavedProvider: true, recoveryPending: false,
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
  node.remove();
  vi.useRealTimers();
});

function Panel({ client, hidden }) {
  panel = useConnectionPanel({
    client, flavor: null, pendingImport: null, plugin: null, privacyMode: true,
    initialNotice: null, finishImport: vi.fn(), deferredBalanceIds: new Set(),
  });
  return <section hidden={hidden}><div ref={panel.toolbarRef} /></section>;
}

test.each(["codex", "claude-desktop", "antigravity"])("active %s observes route changes without overlapping reads or balance probes", async client => {
  await act(async () => root.render(<Panel client={client} />));
  expect(panel.status.savedProfileId).toBe("first");
  const request = Promise.withResolvers();
  ipc.getConnectionStatus.mockReturnValueOnce(request.promise);
  const initial = ipc.getConnectionStatus.mock.calls.length;
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  expect(ipc.getConnectionStatus).toHaveBeenCalledTimes(initial + 1);
  await act(async () => vi.advanceTimersByTimeAsync(10000));
  expect(ipc.getConnectionStatus).toHaveBeenCalledTimes(initial + 1);
  await act(async () => request.resolve({ ...panel.status, savedProfileId: "second" }));
  expect(panel.status.savedProfileId).toBe("second");
  expect(ipc.listConnectionProfiles).toHaveBeenCalledTimes(2);
  await act(async () => root.render(<Panel client={client} hidden />));
  await act(async () => vi.advanceTimersByTimeAsync(10000));
  expect(ipc.getConnectionStatus).toHaveBeenCalledTimes(initial + 1);
  expect(ipc.queryProfileBalance).not.toHaveBeenCalled();
});

test("Claude Code remains independent of desktop observation", async () => {
  await act(async () => root.render(<Panel client="claude-code" />));
  const initial = ipc.getConnectionStatus.mock.calls.length;
  await act(async () => vi.advanceTimersByTimeAsync(12000));
  expect(ipc.getConnectionStatus).toHaveBeenCalledTimes(initial);
});

test("an enabled Antigravity-only portal consumes its status request and selects the correct panel", async () => {
  const portal = {
    statusEnabled: true, clients: { antigravity: true }, actions: [],
    antigravityAppMcpUrl: "https://portal.example.org/mcp",
  };
  const request = { id: "status", kind: "portalStatus", client: "antigravity" };
  ipc.listenConnectionImport.mockResolvedValue(vi.fn());
  ipc.getPendingConnectionImport.mockResolvedValue(request);
  ipc.discardConnectionImport.mockResolvedValue(true);
  function Navigation() {
    navigation = useWorkbenchNavigation({
      layout: "dock", deepCleanApp: "codex", portal, portalClients: ["antigravity"],
      flavorReady: true, changeLayout: vi.fn(),
    });
    return null;
  }
  await act(async () => root.render(<Navigation />));
  expect(ipc.discardConnectionImport).toHaveBeenCalledExactlyOnceWith("status");
  expect(navigation.portalEntry).toEqual({ id: "status", client: "antigravity" });
  expect(navigation.advancedSection).toBe("portal");
  expect(navigation.sidebarTab).toBe("portal");
});

test.each([
  ["antigravity", true, true], ["antigravity", false, false],
  ["codex", true, false], ["claude-desktop", true, false],
])("official alignment for %s requires verified divergence (%s)", async (client, canReturnOfficial, visible) => {
  ipc.getConnectionStatus.mockResolvedValue({
    slot: "Official", hasSavedProvider: true, recoveryPending: false, canReturnOfficial,
  });
  await act(async () => root.render(<Panel client={client} />));
  const restore = panel.moreItems.find(action => action.id === "restore");
  expect(Boolean(restore)).toBe(visible);
  if (visible) {
    expect(restore.label).toContain("官方");
    expect(restore.description).toContain("核对");
    expect(ipc.confirmConnectionSwitch).not.toHaveBeenCalled();
  }
});
