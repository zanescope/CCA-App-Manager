import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { prepareClaudeRuntime } from "../../src/shared/ipc";
import { useClaudeRuntime, claudeRuntimeMenu } from "../../src/features/lifecycle/useClaudeRuntime";
import { ClaudeRuntimeDialog } from "../../src/features/localization/ClaudeRuntimeDialog";
import { ClientDialogs } from "../../src/features/localization/ClientDialogs";
import { DEFAULT_GITHUB_CATALOG_URL, runtimeCatalogUrl } from "../../src/features/lifecycle/catalogSources";

vi.mock("../../src/shared/ipc", () => ({ prepareClaudeRuntime: vi.fn() }));

const detected = version => ({
  claude: { detected: true, appVersion: version, appAsarPath: "C:/Claude/resources/app.asar" },
});
let container, root, runtime, deps;
function Harness({ scan, dialog = false, catalogDesktopVersion = null }) {
  runtime = useClaudeRuntime({ scan, ...deps });
  if (!dialog) return null;
  return (
    <ClaudeRuntimeDialog
      open={runtime.claudeRuntimeDialogOpen}
      busy={false}
      activeCopyLabel="便携版"
      activeVersion={scan?.claude?.appVersion}
      catalogDesktopVersion={catalogDesktopVersion}
      lastNotice={runtime.claudeRuntimeNotice}
      onRun={runtime.handleClaudeRuntime}
      onClose={runtime.closeClaudeRuntimeDialog}
    />
  );
}
const render = async (scan, props = {}) => act(async () => { root.render(<Harness scan={scan} {...props} />); });
beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  localStorage.clear();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  deps = {
    catalog: {
      fetchedCatalogRef: { current: { rawCatalog: "catalog", manifestSha256: "digest", apps: [
        { id: "claude-desktop", version: "2.0.0" }, { id: "claude-code-runtime" },
      ] } },
      catalogForInstall: vi.fn().mockResolvedValue({ manifest: null, terminalFailure: false }),
      activeDownloadSource: { mirrorPrefix: "https://mirror.example/" },
    },
    setStatusMessage: vi.fn(), beginBusy: vi.fn(), endBusy: vi.fn(),
  };
  prepareClaudeRuntime.mockReset().mockResolvedValue({ version: "9.1.2", platform: "win32-x64" });
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  localStorage.clear();
});

test("the runtime dialog picks the newest stable Claude desktop release for this host", async () => {
  const scan = { ...detected("19.3"), os:"windows", arch:"aarch64" };
  const app = (version,platform="windows-arm64") => ({ id:"claude-desktop", kind:"desktop", platform, version, appVersion:version });
  const apps = [app("19.1"), app("21.0", "windows-x64"), app("20.0.0"), app("22.0-beta")];
  await act(async () => root.render(<ClientDialogs client="claude" scan={scan} privacyMode={false} actions={{}}
    lifecycle={{ claudeRuntimeDialogOpen:true, fetchedCatalog:{apps} }} packOpen={false} closePack={vi.fn()} />));
  expect(container.textContent).toContain("20.0.0");
  expect(container.textContent).not.toMatch(/21\.0|22\.0-beta/);
});

test.each(["browser-preview", "windows"])("the runtime dialog does not guess an x64 build on %s with unknown architecture", async os => {
  const scan = { ...detected("19.3"), os, arch:"unknown" };
  const apps = [{ id:"claude-desktop", kind:"desktop", platform:"windows-x64", version:"20.0.0", appVersion:"20.0.0" }];
  await act(async () => root.render(<ClientDialogs client="claude" scan={scan} privacyMode={false} actions={{}}
    lifecycle={{ claudeRuntimeDialogOpen:true, fetchedCatalog:{apps} }} packOpen={false} closePack={vi.fn()} />));
  expect(container.textContent).toContain("v19.3");
  expect(container.textContent).not.toContain("20.0.0");
});

test("an interactive installer waits for the new scan and later upgrades run once", async () => {
  await render(detected("1.0.0"));
  await act(async () => runtime.afterInstall("2.0.0", true));
  await render(detected("1.0.0"));
  expect(prepareClaudeRuntime).not.toHaveBeenCalled();
  await render(detected("2.0.0"));
  await render(detected("2.0.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(1);
  expect(deps.catalog.catalogForInstall).not.toHaveBeenCalled();
  expect(prepareClaudeRuntime).toHaveBeenCalledWith(expect.objectContaining({
    asarPath: "C:/Claude/resources/app.asar", offlineOnly: false, export: false,
    catalog: "catalog", manifestSha256: "digest", mirrorPrefix: "https://mirror.example/",
  }));
  await render(detected("2.1.0"));
  expect(deps.catalog.catalogForInstall).toHaveBeenCalledTimes(1);
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(2);
  expect(deps.endBusy).toHaveBeenCalledTimes(2);
});

test("a macOS discovery preview or pending handoff never installs a runtime", async () => {
  await render(detected("1.0.0"));
  await act(async () => runtime.afterInstall("2.0.0", true));
  const installed = { ...detected("2.0.0"), os: "macos" };
  await render({ ...installed, backupCheckPending: true });
  await render({ ...installed, macosPendingHandoffs: ["claude"] });
  expect(prepareClaudeRuntime).not.toHaveBeenCalled();
  expect(deps.catalog.catalogForInstall).not.toHaveBeenCalled();
  await render({ ...installed, macosPendingHandoffs: [] });
  expect(prepareClaudeRuntime).toHaveBeenCalledOnce();
});

test("a failed download leaves the installer successful and offline retry explicit", async () => {
  prepareClaudeRuntime.mockRejectedValueOnce(new Error("offline"));
  await render(detected("1.2.0"));
  await act(async () => runtime.afterInstall("1.2.0"));
  await render(detected("1.2.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(1);
  expect(deps.setStatusMessage).toHaveBeenCalledWith(expect.stringContaining("运行组件准备失败"), expect.objectContaining({ level: "warning" }));
  const menu = claudeRuntimeMenu(runtime.handleClaudeRuntime);
  await act(async () => menu.find(item => item.id === "claude-runtime-offline").onSelect());
  expect(prepareClaudeRuntime).toHaveBeenLastCalledWith(expect.objectContaining({ offlineOnly: true, export: false }));
  prepareClaudeRuntime.mockResolvedValueOnce({ exported: true, folder: "Claude-Code-9.1.2-win32-x64" });
  await act(async () => menu.find(item => item.id === "claude-runtime-export").onSelect());
  expect(deps.setStatusMessage).toHaveBeenLastCalledWith(expect.stringContaining("Claude-Code-9.1.2-win32-x64"), expect.anything());
});

test("an untracked existing client never downloads on scan", async () => {
  await render(null);
  await render(detected("1.2.3"));
  await render(detected("4.5.6"));
  expect(prepareClaudeRuntime).not.toHaveBeenCalled();
});

test("empty catalog refreshes on the selected route, offline mode and cancellations never fall through", async () => {
  deps.catalog.fetchedCatalogRef.current = null;
  await render(detected("20.1.2.0"));
  await act(async () => runtime.handleClaudeRuntime("offline"));
  expect(deps.catalog.catalogForInstall).not.toHaveBeenCalled();
  deps.catalog.catalogForInstall.mockResolvedValueOnce({ manifest: null, terminalFailure: true });
  await act(async () => runtime.handleClaudeRuntime("prepare"));
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(1);
  deps.catalog.catalogForInstall.mockResolvedValueOnce({
    manifest: { rawCatalog: "fresh", manifestSha256: "verified" }, terminalFailure: false,
  });
  await act(async () => runtime.handleClaudeRuntime("prepare"));
  expect(deps.catalog.catalogForInstall).toHaveBeenCalledWith(deps.catalog.activeDownloadSource, "claude", "runtime");
  expect(prepareClaudeRuntime).toHaveBeenLastCalledWith(expect.objectContaining({
    catalog: "fresh", manifestSha256: "verified", mirrorPrefix: "https://mirror.example/",
  }));
});

test("runtime refresh bypasses the stale public catalog only for the unpinned default URL", () => {
  const source = { manifestUrl: DEFAULT_GITHUB_CATALOG_URL };
  expect(runtimeCatalogUrl(source)).toMatch(DEFAULT_GITHUB_CATALOG_URL + "?refresh=");
  expect(runtimeCatalogUrl({ ...source, expectedManifestSha256: "f".repeat(64) })).toBe(source.manifestUrl);
  const custom = "https://mirror.example/catalog.json?token=original";
  expect(runtimeCatalogUrl({ manifestUrl: custom })).toBe(custom);
});

test("single menu entry opens self-explanatory ClaudeRuntimeDialog with primary prepare CTA and collapsible 2-step offline flow", async () => {
  await render(detected("19.9903.1"), { dialog: true, catalogDesktopVersion: "20.3155.1" });
  const items = claudeRuntimeMenu(runtime.handleClaudeRuntime, runtime.openClaudeRuntimeDialog);
  expect(items).toHaveLength(1);
  expect(items[0].label).toBe("Claude Code 组件");
  expect(items[0].opensDialog).toBe(true);

  await act(async () => items[0].onSelect());
  const modal = document.querySelector('[role="dialog"]');
  expect(modal).toBeTruthy();
  expect(modal.textContent).toContain("便携版 · v19.9903.1");
  expect(modal.textContent).toContain("下载源最新清单为 v20.3155.1");

  const findBtn = label => [...modal.querySelectorAll("button")].find(b => b.textContent.trim() === label);
  await act(async () => findBtn("一键检测并安装").click());
  expect(prepareClaudeRuntime).toHaveBeenLastCalledWith(expect.objectContaining({
    offlineOnly: false,
    export: false,
  }));
  expect(modal.textContent).toContain("Claude Code 组件 v9.1.2");
  expect(modal.textContent).toContain("已安装完成");

  prepareClaudeRuntime.mockResolvedValueOnce({ exported: true, folder: "Claude-Code-9.1.2-win32-x64" });
  await act(async () => findBtn("导出离线包").click());
  expect(prepareClaudeRuntime).toHaveBeenLastCalledWith(expect.objectContaining({
    offlineOnly: false,
    export: true,
  }));
  expect(modal.textContent).toContain("Claude-Code-9.1.2-win32-x64");

  await act(async () => findBtn("从本地离线包安装").click());
  expect(prepareClaudeRuntime).toHaveBeenLastCalledWith(expect.objectContaining({
    offlineOnly: true,
    export: false,
  }));
});

test("a failed upgrade preserves the last successfully prepared runtime", async () => {
  const key = "cca.claudeDesktop.runtime.v1";
  localStorage.setItem(key, JSON.stringify({ prepared: "1.0.0" }));
  prepareClaudeRuntime.mockRejectedValueOnce(new Error("offline"));
  await render(detected("2.0.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(1);
  expect(JSON.parse(localStorage.getItem(key))).toEqual({ prepared: "1.0.0" });
  await render(detected("2.0.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(1);
});

test.each(["19.2", "19.3.0.0"])("runtime prompt only suggests an actual upgrade from 19.3 to %s", async catalogDesktopVersion => {
  await render(detected("19.3"), { dialog: true, catalogDesktopVersion });
  await act(async () => runtime.openClaudeRuntimeDialog());
  expect(document.querySelector('[role="dialog"]').textContent).not.toContain("下载源最新清单");
});

test("Claude runtime activation cannot be unlocked by a newer package on another installation", async () => {
  const active = { ...detected("1.0.0"), claudeMsixPackageVersion: "9.0.0" };
  await render(active);
  await act(async () => runtime.afterInstall("2.0.0", true));
  await render({ ...active });
  expect(prepareClaudeRuntime).not.toHaveBeenCalled();
  await render({ ...detected(null), claudeMsixPackageVersion: "9.0.0" });
  expect(prepareClaudeRuntime).not.toHaveBeenCalled();
  await render({ ...detected("2.0.0"), claudeMsixPackageVersion: "9.0.0" });
  expect(prepareClaudeRuntime).toHaveBeenCalledOnce();
});

test("Claude runtime refresh checks the exact selected application release, not the package version", async () => {
  await render({ ...detected("1.0.0"), claudeMsixPackageVersion: "2.0.0" });
  await act(async () => runtime.handleClaudeRuntime());
  expect(deps.catalog.catalogForInstall).toHaveBeenCalledOnce();
  expect(prepareClaudeRuntime).toHaveBeenCalledOnce();
});

test("Claude runtime waits for an active, consistent physical version row", async () => {
  const base = detected("2.0.0");
  const family = { ...base, os: "windows", claude: { ...base.claude, installKind: "official-installer", installRoot: "C:/Claude" } };
  const row = { active: true, app: "claude", installRoot: "C:/Claude", installKind: "official-installer", appVersion: "2.0.0", evidence: "known", appSource: "asar" };
  await render(family);
  await act(async () => runtime.afterInstall("2.0.0", true));
  for (const changed of [{ active: false }, { installRoot: "C:/other" }, { evidence: "conflict" }, { appSource: "unknown" }]) {
    await render({ ...family, clientVersions: [{ ...row, ...changed }] });
    expect(prepareClaudeRuntime).not.toHaveBeenCalled();
  }
  await render({ ...family, clientVersions: [row] });
  expect(prepareClaudeRuntime).toHaveBeenCalledOnce();
});

test("runtime privacy masks path, host and diagnostic detail on an already open dialog", async () => {
  const show = privacyMode => act(async () => root.render(<ClaudeRuntimeDialog open busy={false}
    privacyMode={privacyMode} onClose={() => {}} onRun={vi.fn()}
    lastNotice={"组件准备失败\\nD:/Users/fixture-private/local.json https://private.example.invalid/get"} />));
  await show(false);
  expect(container.textContent).toContain("fixture-private");
  await show(true);
  expect(container.textContent).not.toContain("fixture-private");
  expect(container.textContent).not.toContain("private.example.invalid");
});

function runtimeInstance(id, version) {
  const installRoot = "C:/private/" + id;
  const item = { app: "claude", installKind: "portable", active: true, track: "store", installRoot,
    instanceId: id.repeat(64), evidence: "known", appSource: "asar", appVersion: version };
  return {os:"windows", claude:{...item,detected:true,appAsarPath: installRoot+"/resources/app.asar"},
    claudeInstallOptions:[item], clientVersions:[item]};
}

test("runtime expectation survives closing the manager and cannot follow another physical copy", async () => {
  await render(runtimeInstance("a","1.0.0"));
  await act(async () => runtime.afterInstall("2.0.0", true));
  await act(async () => root.render(null));
  await render(runtimeInstance("b","3.0.0"));
  expect(prepareClaudeRuntime).not.toHaveBeenCalled();
  await render(runtimeInstance("a","2.0.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledOnce();
  await render(runtimeInstance("b","4.0.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledOnce();
  expect(JSON.stringify(localStorage)).not.toContain("C:/private/");
});

test("runtime preparation on one copy never schedules a coexisting copy", async () => {
  await render(runtimeInstance("a","1.0.0"));
  await act(async () => runtime.handleClaudeRuntime());
  await render(runtimeInstance("b","3.0.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledOnce();
});
