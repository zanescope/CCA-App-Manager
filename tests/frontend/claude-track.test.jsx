import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { useWorkbench } from "../../src/app/useWorkbench";
import { ClaudeTrackNotice } from "../../src/features/localization/ClaudeTrackNotice";
import { useLocalization } from "../../src/features/localization/useLocalization";
import { LocalizationPage } from "../../src/features/localization/LocalizationPage";
import { clientInstallations } from "../../src/features/lifecycle/clientUpdates";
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

function Harness({ client }) {
  workbench = useWorkbench();
  if (client) return <LocalizationPage selectedClient={client} actions={workbench.localization}
    scan={workbench.lifecycle.scan} lifecycle={workbench.lifecycle} privacyMode={true} renderDialogs={false} />;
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

const click = el => act(async () => { el.click(); });
const action = label => [...container.querySelectorAll("button")].find(b => b.textContent.trim() === label);
function copies(client, first) {
  const codex = client === "codex";
  const options = [
    { track: codex ? "system" : "windows-system", installKind: codex ? "msix-store" : "windows-system",
      label: "系统版", installRoot: "C:/System", appVersion: "2.3.0", active: first },
    { track: codex ? "portable" : "windows-user", installKind: codex ? "portable" : "windows-user",
      label: codex ? "便携版" : "用户版", installRoot: "D:/User", appVersion: "2.1.0", active: !first },
  ];
  const active = options.find(o => o.active);
  return { ...initial, [client + "InstallOptions"]: options,
    [client]: { ...active, detected: true, asarPath: active.installRoot + "/app.asar",
      portableRecommended: first && codex, hasBackup: false, localized: false, notes: [] },
    ...(codex ? { codexMsixInstallRoot: "C:/System", codexMsixAppVersion: "2.3.0" } : {}) };
}
async function openClient(client) {
  ipc.scanAllApps.mockResolvedValue(copies(client, false));
  await act(async () => workbench.lifecycle.refreshAll());
  await act(async () => root.render(<BusyProvider><Harness client={client} /></BusyProvider>));
  const control = container.querySelector(".claude-track-pills");
  expect(control.querySelectorAll("button")).toHaveLength(2);
  expect(control.querySelector('button[aria-pressed="true"]').title).not.toContain("D:/User");
  expect(container.querySelector(".step-stack").contains(control)).toBe(false);
}

test("Linux Antigravity selects a physical user tree without Windows protocol registration", async () => {
  const options = [
    ["linux-opt", "系统目录（opt）", "/opt/Antigravity"],
    ["linux-system", "系统目录（share）", "/usr/share/antigravity"],
    ["linux-user-opt", "用户目录（opt）", "/home/fixture/.local/opt/Antigravity"],
    ["linux-user", "用户目录（share）", "/home/fixture/.local/share/Antigravity"],
  ].map(([track, label, installRoot], index) => ({
    track, label, installRoot, installKind: "linux-portable", active: index === 0, appVersion: "2.4",
  }));
  const linux = {
    ...initial, os: "linux", antigravityInstallOptions: options,
    antigravity: { ...options[0], detected: true, notes: [] },
    antigravityProtocolStatus: { msixProtocolPresent: true },
  };
  ipc.scanAllApps.mockResolvedValue(linux);
  await act(async () => workbench.lifecycle.refreshAll());
  await act(async () => root.render(<BusyProvider><Harness client="antigravity" /></BusyProvider>));
  const pills = [...container.querySelectorAll(".claude-track-pill")];
  expect(pills).toHaveLength(4);
  expect(pills[0].disabled).toBe(true);
  expect(pills[2].title).not.toContain("fixture");
  expect(container.querySelector(".claude-track-proto-btn")).toBeNull();
  ipc.syncClientProtocolHandler.mockResolvedValue({ guidance: "已选择用户目录" });
  await click(pills[2]);
  expect(ipc.syncClientProtocolHandler).toHaveBeenCalledExactlyOnceWith("antigravity", "linux-user-opt", false);
  expect(ipc.configureClaudeProtocolHandler).not.toHaveBeenCalled();
});

test.each(["18.35363.2", undefined])("Claude clone localization notices use verified release %s and never use the four-part identity", async applicationVersion => {
  let actions;
  const notice = vi.fn();
  function Localize() {
    actions = useLocalization({ onStatus: notice, refreshAll: vi.fn() });
    return null;
  }
  await act(async () => root.render(<BusyProvider><Localize /></BusyProvider>));
  ipc.prepareClaudePortableCopy.mockResolvedValue({
    primaryAsarPath: "portable/app.asar", appVersion: "18.35363.2.0", applicationVersion,
    destRoot: "C:/fixture-portable",
  });
  ipc.localizeClaude.mockResolvedValue({ totalStats: { replacedCount: 3 } });
  await act(async () => actions.handleOneClickLocalizeMsixClaude("C:/fixture-store"));
  const message = notice.mock.lastCall[0];
  expect(message).not.toContain("18.35363.2.0");
  expect(message).toContain("替换 3 处");
  if (applicationVersion) expect(message).toContain("v" + applicationVersion);
  else expect(message).not.toContain("v18.");
});

test.each(["codex", "claude", "antigravity"])("macOS %s offers both Applications locations and switches only by native track", async client => {
  const choices = [
    { track: "macos-system", label: "系统应用", installRoot: "/Applications/Client.app" },
    { track: "macos-user", label: "个人应用", installRoot: "/Users/private/Applications/Client.app" },
  ].map((option, index) => ({ ...option, installKind: "macos-app", appVersion: "2.38.0", active: index === 0 }));
  const scan = { ...initial, os: "macos", [client + "InstallOptions"]: choices, [client]: {
    detected: true, ...choices[0], notes: [], asarPath: choices[0].installRoot + "/Contents/Resources/app.asar",
  } };
  const update = { ...scan, [client + "InstallOptions"]: choices.map(option => ({ ...option, active: !option.active })),
    [client]: { ...scan[client], installRoot: choices[1].installRoot, asarPath: choices[1].installRoot + "/Contents/Resources/app.asar" } };
  ipc.scanAllApps.mockResolvedValue(scan);
  await act(async () => workbench.lifecycle.refreshAll());
  await act(async () => root.render(<BusyProvider><Harness client={client} /></BusyProvider>));
  const pills = container.querySelectorAll(".claude-track-pill");
  expect(pills.length).toBe(2);
  expect(pills[0].getAttribute("aria-pressed")).toBe("true");
  expect(pills[1].title).not.toContain("private");
  expect(container.querySelector(".claude-track-proto-btn")).toBeNull();
  ipc.syncClientProtocolHandler.mockResolvedValue({ guidance: "已切换" });
  ipc.scanAllApps.mockResolvedValue(update);
  await click(pills[1]);
  expect(ipc.syncClientProtocolHandler).toHaveBeenCalledWith(client, "macos-user", false);
  expect(ipc.configureClaudeProtocolHandler).not.toHaveBeenCalled();
  expect(workbench.lifecycle.scan[client].installRoot).toBe(choices[1].installRoot);
});

test("macOS pending installation is confirmed only by an explicit click on the selected copy", async () => {
  const active = { track: "macos-system", label: "系统应用", installRoot: "/Applications/Claude.app", installKind: "macos-app", active: true };
  const scan = { ...initial, os: "macos", claude: { detected: true, ...active, notes: [] }, claudeInstallOptions: [active],
    macosPendingHandoffs: ["claude"] };
  ipc.scanAllApps.mockResolvedValue(scan);
  await act(async () => workbench.lifecycle.refreshAll());
  expect(ipc.syncClientProtocolHandler).not.toHaveBeenCalled();
  expect(action("确认安装")).toBeTruthy();
  ipc.confirmMacosInstallation.mockResolvedValue("2.38.0");
  ipc.scanAllApps.mockResolvedValue({ ...scan, macosPendingHandoffs: [] });
  await click(action("确认安装"));
  expect(ipc.confirmMacosInstallation).toHaveBeenCalledWith("claude", "macos-system");
  expect(ipc.syncClientProtocolHandler).not.toHaveBeenCalled();
  expect(action("确认安装")).toBeUndefined();
});

test.each(["codex", "antigravity"])("%s switches launch, localization and restore paths and waits for fresh detection", async client => {
  await openClient(client);
  const codex = client === "codex";
  const fresh = copies(client, true);
  const apply = Promise.withResolvers();
  ipc.syncClientProtocolHandler.mockReturnValueOnce(apply.promise);
  ipc.scanAllApps.mockResolvedValue(fresh);
  await click(action("系统版 v2.3.0"));
  expect(ipc.syncClientProtocolHandler).toHaveBeenCalledWith(client, codex ? "system" : "windows-system", false);
  expect(action("打开应用").disabled).toBe(true);
  expect(action("一键汉化").disabled).toBe(true);
  await act(async () => apply.resolve({ guidance: "已切换" }));
  expect(action("系统版 v2.3.0").getAttribute("aria-pressed")).toBe("true");
  const launch = Promise.withResolvers();
  ipc.launchDesktopApp.mockReturnValueOnce(launch.promise);
  await click(action("打开应用"));
  expect(ipc.launchDesktopApp).toHaveBeenCalledWith(client, "C:/System");
  expect(action(codex ? "正在启动" : "打开应用").disabled).toBe(true);
  await act(async () => launch.resolve());
  expect(action("打开应用").disabled).toBe(false);
  if (codex) {
    expect(clientInstallations(client, workbench.lifecycle.scan).portable).toMatchObject({ version: "2.1.0", root: "D:/User" });
    expect(action("一键汉化")).toBeUndefined();
  } else {
    ipc.localizeAntigravity.mockResolvedValue({ entryCount: 3, clearedCacheDirs: [] });
    await click(action("一键汉化"));
    expect(ipc.localizeAntigravity).toHaveBeenCalledWith("C:/System/app.asar", expect.anything());
  }
  const next = copies(client, false);
  next[client].hasBackup = true;
  next[client].localized = true;
  ipc.scanAllApps.mockResolvedValue(next);
  ipc.syncClientProtocolHandler.mockResolvedValue({ guidance: "已切换" });
  await click(action(codex ? "切换到便携版" : "用户版 v2.1.0"));
  expect(ipc.syncClientProtocolHandler).toHaveBeenLastCalledWith(client, codex ? "portable" : "windows-user", false);
  await click(action("打开应用"));
  if (codex) expect(ipc.launchCodexPortable).toHaveBeenCalledWith("D:/User");
  else expect(ipc.launchDesktopApp).toHaveBeenLastCalledWith(client,"D:/User");
  await click(action("一键还原"));
  if (codex) expect(ipc.restoreCodexLocalization).toHaveBeenCalledWith("D:/User/app.asar");
  else expect(ipc.restoreAntigravityLocalization).toHaveBeenCalledWith("D:/User/app.asar", true);
  expect(ipc.prepareCodexPortableCopy).not.toHaveBeenCalled();
});

test("switching Claude distinguishes the original MSIX from an existing portable copy", async () => {
  const model = snapshot("official");
  const msix = { track: "msix", label: "微软商店版", installKind: "msix-store",
    installRoot: "C:/Store", active: false };
  const portable = { ...model.claudeInstallOptions[1], track: "portable", label: "便携版" };
  model.claudeInstallOptions = [model.claudeInstallOptions[0], msix, portable];
  ipc.scanAllApps.mockResolvedValue({ ...initial, ...model });
  ipc.configureClaudeProtocolHandler.mockResolvedValue(result);
  await act(async () => workbench.lifecycle.refreshAll());
  expect(container.querySelectorAll(".claude-track-pill")).toHaveLength(3);
  await click(action("微软商店版"));
  expect(ipc.configureClaudeProtocolHandler).toHaveBeenCalledWith("msix", false);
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
