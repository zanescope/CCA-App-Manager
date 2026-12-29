import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as ipc from "../../src/shared/ipc";
import { InstallerCatalogSection } from "../../src/features/lifecycle/InstallerCatalogSection";
import { activeInstallation, targetSlot } from "../../src/features/lifecycle/activeInstallation";
import { loadCatalogTargets, saveCatalogTarget } from "../../src/features/lifecycle/catalogTargets";
import { ClaudeTrackNotice } from "../../src/features/localization/ClaudeTrackNotice";
import { selectClientCatalogEntry } from "../../src/features/lifecycle/clientUpdates";
import { buildDefaultDownloadSources, saveCachedCatalogManifest } from "../../src/features/lifecycle/catalogSources";
import { useLifecycle } from "../../src/features/lifecycle/useLifecycle";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let shell, root, lifecycle, report;
const notice = vi.fn();
const initialRoot = "C:/private/client";
const mockEntry = (app, version, digest = "a") => ({
  id: app + "-desktop", platform: "windows-x64", version, sha256: digest.repeat(64),
  sizeBytes: 999, kind: "desktop", installerKind: "native-installer",
  actions: { native: app !== "codex", portable: app === "codex", store: app === "codex" },
  sources: [{ priority: 1, kind: "mirror", host: "github.com", url: "https://github.com/test/releases/" + version }],
});
const mockCatalog = apps => ({
  apps, pinned: true, manifestSource: "https://mirror.example.invalid", manifestSha256: "f".repeat(64),
  rawCatalog: JSON.stringify({ apps }),
});
const scan = (app, installKind, installRoot = initialRoot, appVersion = "3.0") => {
  const selected = {
    detected: true, active: true, track: installKind, installKind, installRoot, appVersion, label: "已选择", notes: [],
  };
  return {
    os: "windows", arch: "x86_64", codex: {}, claude: {}, antigravity: {}, [app]: selected,
    [app + "InstallOptions"]: [selected],
    ...(installKind === "msix-store" && { codexMsixInstallRoot: installRoot, codexMsixAppVersion: appVersion, codexMsixPackageVersion: "3.0.4.0" }),
  };
};
const snapshot = {
  app: "claude", id: "snapshot-1", fileCount: 3, databaseCount: 1, totalBytes: 1234,
  createdAt: "2026-12-28T00:00:00Z", fromVersion: "3.0", toVersion: "2.0", restorePending: false,
};
const status = { app: "claude", track: "native", fromVersion: "3.0", toVersion: "2.0", downgrade: true,
  confirmation: "pending", snapshotId: "snapshot-1" };
const preview = { ...status, confirmation: "preview", requiresL1: true, snapshot: { ...snapshot, snapshotId: null, confirmation: "snapshot" } };
const button = (text, within = shell) => [...within.querySelectorAll("button")].find(item => item.textContent.trim() === text);
const click = node => act(async () => { node.click(); });
const row = version => shell.querySelector('input[value="' + version + '"]')?.closest(".catalog-version");
const alert = () => shell.querySelector('[role="alertdialog"]');
function Harness() {
  lifecycle = useLifecycle({
    onStatus: notice, getStatusGeneration: () => 0, clearOwnedStatus: () => {}, refreshAuditLogs: async () => {},
  });
  return <InstallerCatalogSection lifecycle={lifecycle} privacyMode />;
}

async function open(app = "claude", kind = "official-installer", entries = [mockEntry(app, "3.0"), mockEntry(app, "2.0", "b")],
  initialScan = scan(app, kind)) {
  report = initialScan;
  ipc.fetchCatalogManifest.mockResolvedValue(mockCatalog(entries));
  await act(async () => root.render(<Harness />));
  await click(button("检查更新并拉取列表"));
  await click(shell.querySelector("button.catalog-version-trigger"));
}

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  shell = document.createElement("div");
  shell.className = "app-shell";
  document.body.append(shell);
  root = createRoot(shell);
  ipc.scanAllApps.mockImplementation(async () => report);
  ipc.getConfigHealth.mockResolvedValue({});
  ipc.listManagedInstallations.mockImplementation(async () => report?.codex?.installKind === "portable"
    ? [{ appId: "codex", installMethod: "portable-zip", installRoot: report.codex.installRoot }] : []);
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.getCatalogReplacement?.mockResolvedValue(null);
  ipc.confirmCatalogReplacement?.mockResolvedValue(status);
  ipc.previewCatalogReplacement?.mockResolvedValue(preview);
  ipc.discardCatalogReplacement?.mockResolvedValue(true);
  ipc.listDowngradeSnapshots?.mockResolvedValue([snapshot]);
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async params => {
    const item = JSON.parse(params.catalog).apps.find(app => app.version === params.version);
    return { ...item, appId: item.id, exportedPath: "C:/private/package", verifiedPath: "C:/private/.verified",
      fileName: "from-backend.exe", sourceUrl: params.selectedSourceUrl, msixAppVersion: item.version, msixPackageVersion: "2.0.4.0" };
  });
});

test("two portable copies of the same release have independent stable selectors and pins", async () => {
  const selected = scan("codex", "portable");
  const first = { ...selected.codex, track: "portable-" + "a".repeat(64), label: "便携版 1" };
  const second = { ...first, installRoot: "C:/private/other", track: "portable-" + "b".repeat(64), label: "便携版 2", active: false };
  selected.codex = first;
  selected.codexInstallOptions = [first, second];
  const other = { ...selected, codex: { ...second, active: true },
    codexInstallOptions: [{ ...first, active: false }, { ...second, active: true }] };
  const actions = { handleSyncClientProtocol: vi.fn() };
  await act(async () => root.render(<ClaudeTrackNotice scan={selected} actions={actions} privacyMode client="codex" />));
  const buttons = [...shell.querySelectorAll(".claude-track-pill")];
  expect(buttons).toHaveLength(2);
  expect(buttons[1].disabled).toBe(false);
  expect(buttons[1].title).not.toContain("private");
  await click(buttons[1]);
  expect(actions.handleSyncClientProtocol).toHaveBeenCalledWith("codex", second.track, false);
  expect(activeInstallation(selected, "codex").channel).toBe("portable");
  expect(targetSlot(selected, "codex")).toBe(first.track);
  expect(targetSlot(other, "codex")).toBe(second.track);
  const pin = { ...mockEntry("codex", "4.0"), installMode: "portable" };
  const single = scan("codex", "portable");
  saveCatalogTarget("codex", pin, single);
  expect(loadCatalogTargets(single).codex.version).toBe("4.0");
  expect(loadCatalogTargets(selected).codex).toBeUndefined();
  saveCatalogTarget("codex", pin, selected);
  expect(loadCatalogTargets(selected).codex.version).toBe("4.0");
  expect(loadCatalogTargets(other).codex).toBeUndefined();
});

test("a confirmed target belongs to one platform, installation and delivery method", () => {
  const first = scan("codex", "portable");
  const other = { ...first, arch: "aarch64" };
  const store = scan("codex", "msix-store");
  const base = { ...mockEntry("codex", "4.0"), installMode: "portable" };
  const arm = { ...base, platform: "windows-arm64", version: "4.1" };
  const system = { ...base, installMode: "system", version: "4.2" };
  saveCatalogTarget("codex", base, first);
  expect(loadCatalogTargets(other).codex).toBeUndefined();
  expect(loadCatalogTargets(store).codex).toBeUndefined();
  saveCatalogTarget("codex", arm, other);
  saveCatalogTarget("codex", system, store);
  expect(loadCatalogTargets(first).codex.version).toBe(base.version);
  expect(loadCatalogTargets(other).codex.version).toBe(arm.version);
  expect(loadCatalogTargets(store).codex.version).toBe(system.version);
  saveCatalogTarget("codex", undefined, other);
  expect(loadCatalogTargets(other).codex).toBeUndefined();
  expect(loadCatalogTargets(first).codex.version).toBe(base.version);
  expect(loadCatalogTargets(store).codex.version).toBe(system.version);
  expect(localStorage.length).toBe(2);
  expect(localStorage.getItem("cca.ui.catalogTarget.v1.windows-x64.codex.portable")).toBeTruthy();
  expect(localStorage.getItem("cca.ui.catalogTarget.v1.windows-x64.codex.system")).toBeTruthy();
});

test("a choice made before installation never overrides the selected copy", () => {
  const before = { os: "windows", arch: "x86_64", codex: {}, claude: {}, antigravity: {} };
  const active = scan("codex", "portable");
  const pin = { ...mockEntry("codex", "4.0"), installMode: "portable" };
  saveCatalogTarget("codex", pin, before);
  expect(loadCatalogTargets(before).codex.version).toBe(pin.version);
  expect(loadCatalogTargets(active).codex).toBeUndefined();
  expect(loadCatalogTargets(before).codex.version).toBe(pin.version);
});

test("Linux package-manager roots cannot bypass the version gate by being named linux-portable", async () => {
  const local = scan("antigravity", "linux-portable", "/opt/Antigravity");
  local.os = "linux";
  local.antigravityInstallOptions[0].track = "linux-opt";
  const old = { ...mockEntry("antigravity", "2.1"), platform: "linux-x64" };
  await open("antigravity", "linux-portable", [old], local);
  expect(row("2.1").querySelector("input").disabled).toBe(true);
  expect(button("回退", row("2.1"))).toBeDefined();
  expect(lifecycle.confirmCatalogTarget(old)).toBe(false);
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
});

test.each(["linux", "windows", "macos"])("%s health confirmation does not promise unverified automatic restore", async os => {
  const local = scan("claude", os === "linux" ? "linux-system" : os === "macos" ? "macos-app" : "official-installer",
    "/apps/claude", "2.0");
  local.os = os;
  const entry = { ...mockEntry("claude", "2.0"), platform: os + "-x64" };
  ipc.getCatalogReplacement.mockResolvedValue(status);
  ipc.confirmReplacementHealth.mockResolvedValue(true);
  await open("claude", local.claude.installKind, [entry], local);
  expect(shell.textContent).toContain("手动恢复");
  await click(button("已验证并关闭客户端"));
  expect(ipc.confirmReplacementHealth).toHaveBeenCalledWith("claude", "/apps/claude", true, "pending");
  expect(shell.textContent).toContain("手动恢复");
});

test("one damaged sibling is reported without blocking a valid recovery preview", async () => {
  ipc.listDowngradeSnapshots.mockResolvedValue([{ ...snapshot, damagedCount: 1 }]);
  ipc.previewDowngradeRestore.mockResolvedValue({ ...snapshot, snapshotId: snapshot.id, confirmation: "restore" });
  await open();
  await click(button("查看回退快照"));
  expect(shell.textContent).toContain("1 份快照无法读取");
  await click(button("预览恢复"));
  expect(ipc.previewDowngradeRestore).toHaveBeenCalledWith("claude", snapshot.id);
  expect(ipc.restoreDowngradeSnapshot).not.toHaveBeenCalled();
});

test.each(["home", "multiple"])("Linux native installer cannot choose an unscoped %s target", async mode => {
  const local = scan("antigravity", "linux-portable", mode === "home" ? "/home/user/.local/share/Antigravity" : "/opt/Antigravity");
  local.os = "linux";
  local.antigravityInstallOptions[0].track = mode === "home" ? "linux-user" : "linux-opt";
  if (mode === "multiple") local.antigravityInstallOptions.push({
    ...local.antigravity, track: "linux-system", active: false, installRoot: "/usr/share/antigravity",
  });
  const old = { ...mockEntry("antigravity", "2.1"), platform: "linux-x64" };
  await open("antigravity", "linux-portable", [old], local);
  expect(row("2.1").querySelector("input").disabled).toBe(true);
  expect(button("回退", row("2.1"))).toBeUndefined();
  expect(button("仅下载", row("2.1"))).toBeDefined();
});
afterEach(async () => {
  vi.useRealTimers();
  await act(async () => root.unmount());
  shell.remove();
  localStorage.clear();
});

test("five stable desktop versions are projected by digest and version without promoting a preview", async () => {
  const apps = ["2.9", "4.0-rc.1", "2.10", "2.10.0", "2.8", "2.7", "2.6", "2.5", "2.4", "2.3"]
    .map((version, index) => mockEntry("claude", version, "abccad0123"[index]));
  expect(selectClientCatalogEntry("claude", { apps }, "windows-x64").version).toBe("2.10");
  await open("claude", "official-installer", apps);
  expect([...shell.querySelectorAll("input[type=radio]")].map(item => item.value)).toEqual(["2.10", "2.9", "2.7", "2.6", "2.5"]);
  expect(button("显示全部版本")).toBeUndefined();
  expect(lifecycle.fetchedCatalog.rawCatalog).toBe(JSON.stringify({ apps }));
});

test("a cached legacy catalog and a manual refresh preserve raw bytes and project the same stable window", async () => {
  report = scan("codex", "portable");
  const source = buildDefaultDownloadSources(null)[0];
  const apps = ["4.0-rc.1", "2.10", "2.10.0", "2.9", "2.8", "2.7", "2.6", "2.5", "2.4"]
    .map((version, i) => mockEntry("codex", version, "abcdde012"[i]));
  apps.push({ ...mockEntry("codex", "2.4", "c"), platform: "windows-arm64" });
  const catalog = { ...mockCatalog(apps), manifestSource: source.manifestUrl };
  saveCachedCatalogManifest(source.id, catalog, source, Date.now());
  ipc.fetchCatalogManifest.mockResolvedValue(catalog);
  await act(async () => root.render(<Harness />));
  const selected = () => lifecycle.fetchedCatalog.apps.filter(item => item.platform === "windows-x64").map(item => item.version);
  expect(selected()).toEqual(["2.10", "2.9", "2.7", "2.6", "2.5"]);
  expect(lifecycle.fetchedCatalog.apps).toHaveLength(6);
  expect(lifecycle.fetchedCatalog.rawCatalog).toBe(catalog.rawCatalog);
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  await click(shell.querySelector("button.catalog-version-trigger"));
  await click(button("刷新版本"));
  expect(selected()).toEqual(["2.10", "2.9", "2.7", "2.6", "2.5"]);
  expect(lifecycle.fetchedCatalog.rawCatalog).toBe(catalog.rawCatalog);
  for (const label of ["官方离线安装", "便携安装"]) {
    await click(shell.querySelector('button[aria-label="' + label + '"]'));
    expect([...shell.querySelectorAll("input[type=radio]")].map(item => item.value)).toEqual(selected());
  }
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
});

test("older and current versions stay out of the automatic path, rollback needs risk and Squirrel L1 consent", async () => {
  await open();
  expect(shell.textContent).toContain("当前来源仅有 2 个稳定版本");
  expect(row("3.0").querySelector("input").disabled).toBe(true);
  expect(row("2.0").querySelector("input").disabled).toBe(true);
  expect(button("同版重装", row("3.0"))).toBeDefined();
  expect(button("设为目标版本")).toBeUndefined();
  expect(lifecycle.confirmCatalogTarget(mockEntry("claude", "2.0", "b"))).toBe(false);
  await click(button("回退", row("2.0")));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(expect.objectContaining({ exportToDownloads: true, version: "2.0" }));
  expect(ipc.previewCatalogReplacement).toHaveBeenCalledWith({
    appId: "claude-desktop", version: "2.0", fileName: "from-backend.exe", sha256: "b".repeat(64), installRoot: initialRoot, track: "native",
  });
  expect(alert().textContent).toContain("3.0 → v2.0");
  expect(alert().textContent).toContain("Chromium");
  expect(alert().textContent).toContain("L1");
  expect(alert().textContent).toContain("SQLite");
  expect(shell.textContent).not.toContain("C:/private");
  const consent = alert().querySelectorAll("input[type=checkbox]");
  expect(consent).toHaveLength(2);
  const confirm = button("确认回退", alert());
  expect(confirm.disabled).toBe(true);
  await click(consent[0]);
  expect(confirm.disabled).toBe(true);
  await click(consent[1]);
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
  await click(confirm);
  expect(ipc.confirmCatalogReplacement).toHaveBeenCalledWith({
    confirmation: "preview", confirmed: true, acceptDataRisk: true, confirmL1: true,
  });
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  expect(ipc.confirmReplacementHealth).not.toHaveBeenCalled();
  expect(shell.textContent).toContain("启动");
  expect(shell.textContent).toContain("关闭");
});

test.each([["portable", "portable", "回退"], ["portable", "separate", "并列安装"], ["msix-store", "store", "回退"]])(
  "Codex %s exposes a separate explicit %s preview only for the selected copy", async (kind, track, label) => {
    ipc.previewCatalogReplacement?.mockResolvedValue({ ...preview, app: "codex", track, requiresL1: false });
    await open("codex", kind);
    await click(button(label, row("2.0")));
    expect(ipc.previewCatalogReplacement).toHaveBeenCalledWith(expect.objectContaining({ installRoot: initialRoot, track }));
    expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
    expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
    await click(button("取消", alert()));
    expect(ipc.discardCatalogReplacement).toHaveBeenCalledWith("preview");
    expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
  },
);

test("same version is confirmed independently without downgrade or L1 consent", async () => {
  ipc.previewCatalogReplacement?.mockResolvedValue({ ...preview, toVersion: "3.0", downgrade: false, requiresL1: false, snapshot: null });
  await open();
  await click(button("同版重装", row("3.0")));
  expect(alert().querySelector("input")).toBeNull();
  await click(button("确认重装", alert()));
  expect(ipc.confirmCatalogReplacement).toHaveBeenCalledWith({ confirmation: "preview", confirmed: true, acceptDataRisk: false, confirmL1: false });
});

test("a lower Store package with the same inner release is still a downgrade and displays both version pairs", async () => {
  const original = ipc.downloadAndStageCatalogArtifact.getMockImplementation();
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async args => ({
    ...await original(args), fileName: "Codex.msix", msixPackageVersion: "3.0.3.0", msixAppVersion: "3.0",
  }));
  ipc.previewCatalogReplacement.mockResolvedValue({
    ...preview, app: "codex", track: "store", fromVersion: "3.0.4.0", toVersion: "3.0.3.0",
    requiresL1: false, snapshot: { ...preview.snapshot, app: "codex", fromVersion: "3.0.4.0", toVersion: "3.0.3.0" },
  });
  await open("codex", "msix-store", [mockEntry("codex", "3.0.3.0")]);
  await click(button("回退", row("3.0.3.0")));
  expect(alert().textContent).toContain("MSIX 包 v3.0.4.0 → v3.0.3.0");
  expect(alert().textContent).toContain("客户端 v3.0 → v3.0");
  expect(button("确认回退", alert()).disabled).toBe(true);
  expect(alert().querySelectorAll("input")).toHaveLength(1);
  await click(alert().querySelector("input"));
  await click(button("确认回退", alert()));
  expect(ipc.confirmCatalogReplacement).toHaveBeenCalledWith({
    confirmation: "preview", confirmed: true, acceptDataRisk: true, confirmL1: false,
  });
});

test("a late preview for another physical copy is discarded and cannot write", async () => {
  const deferred = Promise.withResolvers();
  ipc.previewCatalogReplacement?.mockReturnValue(deferred.promise);
  await open();
  await click(button("回退", row("2.0")));
  report = scan("claude", "official-installer", "C:/new");
  await act(async () => lifecycle.refreshAll(true));
  await act(async () => deferred.resolve(preview));
  expect(ipc.discardCatalogReplacement).toHaveBeenCalledWith("preview");
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
  expect(alert()).toBeNull();
});

test("a portable copy outside the selected managed root remains download-only", async () => {
  ipc.listManagedInstallations.mockResolvedValue([{ appId: "codex", installMethod: "portable-zip", installRoot: "C:/other" }]);
  await open("codex", "portable");
  expect(button("回退", row("2.0"))).toBeUndefined();
  expect(button("并列安装", row("2.0"))).toBeUndefined();
  expect(button("仅下载", row("2.0"))).toBeDefined();
});

test("a managed portable ZIP remains eligible without MSIX-only metadata", async () => {
  const app = { ...mockEntry("codex", "2.0"), installerKind: "portable-zip", actions: { portable: true, native: false, store: false } };
  const original = ipc.downloadAndStageCatalogArtifact.getMockImplementation();
  ipc.downloadAndStageCatalogArtifact.mockImplementationOnce(async args => ({
    ...await original(args), fileName: "Codex.zip", msixAppVersion: undefined, msixPackageVersion: undefined,
  }));
  ipc.previewCatalogReplacement.mockResolvedValue({ ...preview, app: "codex", track: "portable", requiresL1: false });
  await open("codex", "portable", [app]);
  await click(button("回退", row("2.0")));
  expect(ipc.previewCatalogReplacement).toHaveBeenCalledWith(expect.objectContaining({ track: "portable", fileName: "Codex.zip" }));
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
});

test("an expired consent is discarded and requires fresh review", async () => {
  await open();
  vi.useFakeTimers();
  await click(button("回退", row("2.0")));
  expect(alert()).toBeTruthy();
  await act(async () => vi.advanceTimersByTime(5 * 60_000));
  expect(alert()).toBeNull();
  expect(ipc.discardCatalogReplacement).toHaveBeenCalledWith("preview");
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
  expect(shell.textContent).toContain("重新预览");
});

test("an interrupted preview surfaces actionable process guidance without disclosing the installation path", async () => {
  ipc.previewCatalogReplacement.mockRejectedValue({ code: "process_running", message: initialRoot });
  await open();
  await click(button("回退", row("2.0")));
  expect(shell.textContent).toContain("请先完全退出");
  expect(shell.textContent).not.toContain(initialRoot);
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
});

test("abandonment confirms the displayed health receipt without restoring or writing any installation", async () => {
  ipc.getCatalogReplacement.mockResolvedValue(status);
  ipc.abandonCatalogReplacement.mockResolvedValue(true);
  await open();
  expect(button("回退", row("2.0"))).toBeUndefined();
  await click(button("取消启动确认"));
  expect(ipc.abandonCatalogReplacement).not.toHaveBeenCalled();
  await click(button("确认取消", alert()));
  expect(ipc.abandonCatalogReplacement).toHaveBeenCalledWith("claude", "pending");
  expect(ipc.confirmReplacementHealth).not.toHaveBeenCalled();
  expect(ipc.restoreDowngradeSnapshot).not.toHaveBeenCalled();
});

test("post-publication installer errors expose the durable handoff and snapshot without a second install", async () => {
  await open();
  await click(button("回退", row("2.0")));
  for (const input of alert().querySelectorAll("input")) await click(input);
  ipc.confirmCatalogReplacement.mockRejectedValue({ code: "precondition_failed", message: "安装未确认" });
  ipc.getCatalogReplacement.mockResolvedValue(status);
  await click(button("确认回退", alert()));
  expect(button("取消启动确认")).toBeDefined();
  expect(button("回退", row("2.0"))).toBeUndefined();
  expect(ipc.confirmCatalogReplacement).toHaveBeenCalledTimes(1);
  expect(ipc.restoreDowngradeSnapshot).not.toHaveBeenCalled();
  await click(button("查看回退快照"));
  expect(button("预览恢复")).toBeDefined();
});

test("a successful health report triggers one reconciliation after a completed manual scan", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.reconcileClientCompatibility.mockResolvedValue({ changed: false, configured: false, autoRestore: true, clients: [] });
  ipc.getCatalogReplacement.mockResolvedValue(status);
  ipc.confirmReplacementHealth.mockResolvedValue(true);
  await open();
  report = scan("claude", "official-installer", "C:/new", "2.0");
  await act(async () => lifecycle.refreshAll(true));
  ipc.scanAllApps.mockClear();
  ipc.reconcileClientCompatibility.mockClear();
  await click(button("已验证并关闭客户端"));
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(1);
  expect(ipc.scanAllApps.mock.calls[0][0]).toBe(true);
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
  expect(ipc.confirmReplacementHealth.mock.invocationCallOrder[0]).toBeLessThan(ipc.scanAllApps.mock.invocationCallOrder[0]);
  expect(ipc.scanAllApps.mock.invocationCallOrder[0]).toBeLessThan(ipc.reconcileClientCompatibility.mock.invocationCallOrder[0]);
  expect(button("已验证并关闭客户端")).toBeUndefined();
});

test("a changed pending receipt cannot authorize a newer installation from a stale dialog", async () => {
  ipc.getCatalogReplacement.mockResolvedValue(status);
  await open();
  report = scan("claude", "official-installer", "C:/new", "2.0");
  await act(async () => lifecycle.refreshAll(true));
  ipc.getCatalogReplacement.mockResolvedValue({ ...status, confirmation: "newer-approval" });
  await click(button("已验证并关闭客户端"));
  expect(ipc.confirmReplacementHealth).not.toHaveBeenCalled();
  expect(shell.textContent).toContain("安装确认状态已变化");
});

test.each([{ msixAppVersion: "1.9" }, { msixPackageVersion: null }, { exportedPath: null }, { actions: { store: false } }])(
  "unconfirmed, mismatched or unexported Codex packages cannot enter replacement (%j)", async change => {
    const original = ipc.downloadAndStageCatalogArtifact.getMockImplementation();
    ipc.downloadAndStageCatalogArtifact.mockImplementationOnce(async args => ({ ...await original(args), ...change }));
    await open("codex", "msix-store");
    await click(button("回退", row("2.0")));
    expect(ipc.previewCatalogReplacement).not.toHaveBeenCalled();
    expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
    if (change.msixAppVersion) expect(button("回退", row("2.0"))).toBeUndefined();
    expect(alert()).toBeNull();
  },
);

test("health and snapshot recovery are explicit and bind the current copy and preview receipt", async () => {
  ipc.getCatalogReplacement?.mockResolvedValue(status);
  ipc.confirmReplacementHealth?.mockResolvedValue(true);
  ipc.previewDowngradeRestore?.mockResolvedValue({ ...snapshot, snapshotId: snapshot.id, confirmation: "restore-1" });
  ipc.restoreDowngradeSnapshot?.mockResolvedValue(snapshot);
  await open();
  expect(ipc.confirmReplacementHealth).not.toHaveBeenCalled();
  expect(ipc.listDowngradeSnapshots).not.toHaveBeenCalled();
  report = scan("claude", "official-installer", "C:/new", "2.0");
  await act(async () => lifecycle.refreshAll(true));
  ipc.getCatalogReplacement.mockResolvedValueOnce(status).mockResolvedValue(null);
  await click(button("已验证并关闭客户端"));
  expect(ipc.confirmReplacementHealth).toHaveBeenCalledWith("claude", "C:/new", true, "pending");
  expect(ipc.scanAllApps.mock.calls.at(-1)[0]).toBe(true);
  await click(button("查看回退快照"));
  expect(ipc.listDowngradeSnapshots).toHaveBeenCalledWith("claude");
  await click(button("预览恢复"));
  expect(ipc.previewDowngradeRestore).toHaveBeenCalledWith("claude", "snapshot-1");
  expect(ipc.restoreDowngradeSnapshot).not.toHaveBeenCalled();
  await click(button("确认恢复快照", alert()));
  expect(ipc.restoreDowngradeSnapshot).toHaveBeenCalledWith("claude", "snapshot-1", "restore-1", true);
});

test("a pending local handoff remains reachable in the offline installation page without a picker", async () => {
  report = scan("claude", "official-installer");
  ipc.getCatalogReplacement.mockImplementation(async app => app === "claude" ? status : null);
  await act(async () => root.render(<Harness />));
  expect(button("已验证并关闭客户端")).toBeDefined();
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.listDowngradeSnapshots).not.toHaveBeenCalled();
});

test("single snapshot deletion requires an explicit fresh confirmation", async () => {
  await open();
  ipc.listDowngradeSnapshots.mockResolvedValueOnce([snapshot]).mockResolvedValue([]);
  await click(button("查看回退快照"));
  await click(button("删除快照"));
  expect(alert().textContent).toContain("不可撤销");
  expect(ipc.deleteDowngradeSnapshot).not.toHaveBeenCalled();
  await click(button("取消", alert()));
  await click(button("删除快照"));
  await click(button("确认删除",alert()));
  expect(ipc.deleteDowngradeSnapshot).toHaveBeenCalledExactlyOnceWith("claude",snapshot.id,true);
  expect(ipc.restoreDowngradeSnapshot).not.toHaveBeenCalled();
});

test("closing a client for a blocked replacement reruns preview only and never replays consent", async () => {
  ipc.previewCatalogReplacement.mockRejectedValueOnce({code:"process_running",message:initialRoot})
    .mockResolvedValueOnce(preview);
  await open();
  await click(button("回退",row("2.0")));
  expect(lifecycle.runningProcessPrompt).toMatchObject({client:"claude",installRoot:initialRoot,actionLabel:"重新预览"});
  expect(lifecycle.runningProcessPrompt.isCurrent()).toBe(true);
  await act(async () => lifecycle.runningProcessPrompt.retry());
  expect(ipc.previewCatalogReplacement).toHaveBeenCalledTimes(2);
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
  expect(alert()).toBeTruthy();
});

test("a restored browser cannot approve an unmanaged folder based only on a track label", async () => {
  const local=scan("codex","portable");
  local.clientVersions=[{...local.codex,app:"codex",channel:"portable",appSource:"asar",evidence:"known",legacyRegistered:true}];
  ipc.listManagedInstallations.mockResolvedValue([]);
  await open("codex","portable",[mockEntry("codex","2.0")],local);
  expect(button("回退",row("2.0"))).toBeDefined();
  ipc.previewCatalogReplacement.mockRejectedValueOnce({code:"precondition_failed"});
  await click(button("回退",row("2.0")));
  expect(ipc.previewCatalogReplacement).toHaveBeenCalledOnce();
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
});

test("deleting a stale snapshot is blocked when its installation receipt is still pending",async()=>{
  ipc.getCatalogReplacement.mockResolvedValue(status);
  await open();
  await click(button("查看回退快照"));
  expect(button("删除快照").disabled).toBe(true);
  expect(ipc.deleteDowngradeSnapshot).not.toHaveBeenCalled();
});
