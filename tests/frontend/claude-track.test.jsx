import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { useWorkbench } from "../../src/app/useWorkbench";
import { ClaudeTrackNotice } from "../../src/features/localization/ClaudeTrackNotice";
import { localizationTarget } from "../../src/features/localization/clientMetadata";
import { BusyProvider } from "../../src/shared/BusyButton";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

function snapshot(track) {
  const options = [
    { track: "official", label: "官网安装版", installKind: "official-installer", installRoot: "C:/Official" },
    { track: "store", label: "微软商店版", installKind: "portable", installRoot: "D:/Portable" },
  ].map((item) => ({ ...item, active: item.track === track }));
  const { installRoot, installKind } = options.find((item) => item.active);
  const store = track === "store";
  return {
    claude: {
      detected: true, installRoot, installKind, exePath: installRoot + "/Claude.exe",
      appAsarPath: installRoot + "/app.asar", frontendAsarPath: store ? installRoot + "/ion-dist.asar" : null,
      appVersion: store ? "19.2" : "19.1", hasBackup: store, localized: store, portalInstalled: store,
      notes: [],
    },
    claudeInstallOptions: options,
    ...(store ? { claudeMsixInstallRoot: "C:/WindowsApps/Claude", claudeMsixPackageVersion: "19.2" } : {}),
  };
}

const initial = {
  os: "windows", arch: "x86_64", codex: { detected: true }, antigravity: { detected: false },
  ...snapshot("store"),
};
const result = {
  activeTrack: "official", guidance: "已切换至 Claude 官网安装版。",
  status: { matchesActiveExe: true, msixProtocolPresent: false },
  claudeSnapshot: snapshot("official"),
};
let workbench;
let container;
let root;

function Harness() {
  workbench = useWorkbench();
  return <ClaudeTrackNotice scan={workbench.lifecycle.scan} actions={workbench.localization} />;
}

beforeEach(async () => {
  vi.resetAllMocks();
  ipc.listenQuitBlocked.mockResolvedValue(() => {});
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({ status: "healthy" });
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.getAuditLogs.mockResolvedValue([]);
  ipc.scanAllApps.mockResolvedValue(initial);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root.render(<BusyProvider><Harness /></BusyProvider>));
  vi.clearAllMocks();
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

test("Claude switch commits the verified target without rescanning apps or awaiting audit", async () => {
  const audit = Promise.withResolvers();
  ipc.getAuditLogs.mockReturnValueOnce(audit.promise);
  ipc.configureClaudeProtocolHandler.mockResolvedValue(result);
  const buttons = container.querySelectorAll('[role="group"] button');
  await act(async () => buttons[0].click());
  expect(ipc.configureClaudeProtocolHandler).toHaveBeenCalledWith("official", false);
  expect(buttons[0].getAttribute("aria-pressed")).toBe("true");
  expect(buttons[1].disabled).toBe(false);
  const scan = workbench.lifecycle.scan;
  expect(scan.claude).toEqual(result.claudeSnapshot.claude);
  expect(scan.claudeMsixPackageVersion).toBeUndefined();
  expect(scan.claudeMsixInstallRoot).toBeUndefined();
  expect(scan.claudeProtocolStatus).toEqual(result.status);
  expect(localizationTarget("claude", scan)).toMatchObject({
    asarPath: "C:/Official/app.asar", installRoot: "C:/Official", canRestore: false,
  });
  expect(scan.codex).toBe(initial.codex);
  expect(scan.antigravity).toBe(initial.antigravity);
  for (const fn of [ipc.scanAllApps, ipc.listManagedInstallations, ipc.getConfigHealth, ipc.listCachedCatalogArtifacts]) {
    expect(fn).not.toHaveBeenCalled();
  }
  expect(ipc.getAuditLogs).toHaveBeenCalledTimes(1);
  await act(async () => audit.reject(new Error("audit offline")));
  expect(workbench.lifecycle.scan).toBe(scan);
  expect(workbench.notifications.some((notice) => notice.source === "audit")).toBe(true);
});

test.each([
  ["absent", undefined],
  ["missing active option", { ...result.claudeSnapshot, claudeInstallOptions: [] }],
  ["wrong active root", { ...result.claudeSnapshot, claude: initial.claude }],
])("Claude switch falls back to a full scan for a snapshot with %s data", async (_, claudeSnapshot) => {
  ipc.configureClaudeProtocolHandler.mockResolvedValue({ ...result, claudeSnapshot });
  const fresh = { ...initial, ...snapshot("official"), scannedAt: "fresh" };
  ipc.scanAllApps.mockResolvedValue(fresh);
  await act(async () => workbench.localization.handleConfigureClaudeProtocol("official", false));
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(1);
  expect(workbench.lifecycle.scan).toBe(fresh);
});

test("a scan started during a Claude switch cannot overwrite the reconciled installation", async () => {
  const change = Promise.withResolvers();
  const old = Promise.withResolvers();
  const fresh = { ...initial, ...snapshot("official"), scannedAt: "after-switch" };
  ipc.configureClaudeProtocolHandler.mockReturnValueOnce(change.promise);
  ipc.scanAllApps.mockReturnValueOnce(old.promise).mockResolvedValueOnce(fresh);
  let switching, scanning;
  await act(async () => { switching = workbench.localization.handleConfigureClaudeProtocol("official"); });
  await act(async () => { scanning = workbench.lifecycle.refreshAll(true); });
  await act(async () => { change.resolve(result); await switching; });
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(2);
  await act(async () => { old.resolve(initial); await scanning; });
  expect(workbench.lifecycle.scan).toBe(fresh);
  expect(workbench.lifecycle.scanning).toBe(false);
});
