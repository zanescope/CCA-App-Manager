import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { flavorId as defaultFlavorId } from "../../compatibility/policy.json";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { FlavorProvider } from "../../src/app/FlavorContext";
import * as ipc from "../../src/shared/ipc";
import { ClientCompatibilityPanel } from "../../src/features/lifecycle/ClientCompatibilityPanel";
import { CompatibilityExpiryBanner } from "../../src/features/lifecycle/CompatibilityExpiryBanner";
import { saveCachedCatalogManifest, signedCatalogSource } from "../../src/features/lifecycle/catalogSources";
import { useLifecycle } from "../../src/features/lifecycle/useLifecycle";
import { currentCompatibility, localizationAction } from "../../src/features/localization/clientMetadata";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const scan = {
  os: "windows", arch: "x86_64",
  codex: { detected: true, installRoot: "C:/active", asarPath: "C:/active/app.asar", installKind: "portable", appVersion: "2" },
  claude: { detected: false },
  antigravity: { detected: false },
};
const client = {
  app: "codex", version: "2", matchKind: "dynamic", localization: "restored", plugin: "deferred",
  pluginRevision: 11, message: "请退出客户端",
};
const report = {
  configured: true, syncEnabled: true, autoRestore: true, revision: 12, changed: false, clients: [client],
};
const catalog = { catalogUrl: "https://catalog.example.invalid/remote.json", catalogSha256: "F".repeat(64) };
const notice = vi.fn();
let root, container, lifecycle;

function App({ privacy = false }) {
  lifecycle = useLifecycle({
    onStatus: notice, getStatusGeneration: () => 0, clearOwnedStatus: () => {}, refreshAuditLogs: async () => {},
  });
  return <><CompatibilityExpiryBanner controller={lifecycle.compatibility} scan={lifecycle.scan} />
  <ClientCompatibilityPanel
    controller={lifecycle.compatibility}
    scan={lifecycle.scan}
    privacyMode={privacy}
  /></>;
}

function render(props = {}) {
  return act(async () => root.render(<App {...props} />));
}
function button(label) {
  return [...container.querySelectorAll("button")].find(b => b.textContent === label);
}

beforeEach(() => {
  localStorage.clear();
  vi.resetAllMocks();
  container = document.createElement("div");
  root = createRoot(container);
  ipc.scanAllApps.mockResolvedValue(scan);
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({});
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.reconcileClientCompatibility.mockResolvedValue(report);
});

afterEach(async () => {
  await act(async () => root.unmount());
  vi.useRealTimers();
});

test("a completed scan reconciles once, then refreshes restored state without another reconciliation", async () => {
  const pending = Promise.withResolvers();
  ipc.scanAllApps.mockImplementationOnce((_, preview) => {
    preview({ ...scan, backupCheckPending: true });
    return pending.promise;
  }).mockResolvedValue({ ...scan, codex: { ...scan.codex, localized: true } });
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, changed: true });
  await render();
  expect(ipc.reconcileClientCompatibility).not.toHaveBeenCalled();
  await act(async () => pending.resolve(scan));
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(2);
  expect(lifecycle.scan.codex.localized).toBe(true);
  expect(container.textContent).toContain("按结构识别");
  expect(container.textContent).toContain("汉化 · 已恢复");
  expect(container.textContent).toContain("配置插件 · 等待恢复");
  expect(container.textContent).toContain("请退出客户端");
  expect(notice).not.toHaveBeenCalled();
  await act(async () => lifecycle.refreshAll(true));
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(2);
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(4);
});

test("same-version compatibility results remain bound to the current physical installation", () => {
  const active = { app:"codex", installRoot:scan.codex.installRoot, installKind:"portable", version:"2", instanceId:"physical-a" };
  const fresh = { ...scan, capabilities:[active] };
  const result = { ...report, clients:[{ ...client,instanceId:"physical-a" }] };
  expect(currentCompatibility("codex",fresh,result)?.message).toBe(client.message);
  expect(currentCompatibility("codex",{ ...fresh, capabilities:[{ ...active,instanceId:"physical-b" }] },result)).toBeUndefined();
  expect(currentCompatibility("codex",{ ...fresh,codex:{ ...fresh.codex,installRoot:"C:/other" } },result)).toBeUndefined();
  expect(currentCompatibility("codex",fresh,report)).toBeUndefined();
});

test("an expired snapshot never confirms on mount or refresh and requires an explicit revision-bound action", async () => {
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, expired:true });
  await render();
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
  expect(ipc.reconcileClientCompatibility.mock.calls[0][0]?.confirmExpiredRevision).toBeUndefined();
  expect(container.textContent).toContain("禁用规则仍然有效");
  await act(async () => button("仅本次确认恢复").click());
  expect(ipc.reconcileClientCompatibility).toHaveBeenLastCalledWith({confirmExpiredRevision:12});
  await act(async () => button("重新检查").click());
  expect(ipc.reconcileClientCompatibility.mock.calls.at(-1)[0]?.confirmExpiredRevision).toBeUndefined();
});

test("an expired veto floor permits explicit recovery with a retained pack after an interrupted asset download",async()=>{
  ipc.reconcileClientCompatibility.mockResolvedValue({...report,expired:true,pendingAssets:true,revision:6,
    warning:"仍可使用上次验证的词库 r5。"});
  await render();
  expect(button("仅本次确认恢复")).toBeTruthy();
  await act(async()=>button("仅本次确认恢复").click());
  expect(ipc.reconcileClientCompatibility).toHaveBeenLastCalledWith({confirmExpiredRevision:6});
});

test("the overview compares all three installations and excludes obsolete or removed client reports", async () => {
  ipc.scanAllApps.mockResolvedValue({
    ...scan, claude: { detected: true, appVersion: "3" },
  });
  ipc.reconcileClientCompatibility.mockResolvedValue({
    ...report, clients: [
      client,
      { ...client, app: "claude", message: "obsolete result", localization: "blocked" },
      { ...client, app: "antigravity", message: "removed client" },
    ],
  });
  await render();
  const rows = [...container.querySelectorAll('[aria-label="客户端兼容性"] li')];
  expect(rows.map(row => row.getAttribute("aria-label"))).toEqual(["Claude", "Codex", "Antigravity"]);
  expect(rows[0].textContent).toMatch(/v3.*等待核验/);
  expect(rows[1].textContent).toMatch(/v2.*插件规则 r11/);
  expect(rows[2].textContent).toContain("未检测到客户端");
  expect(container.textContent).not.toMatch(/obsolete result|removed client|汉化 · 受限/);
});

test("while a check runs the overview keeps its last report and disables conflicting operations", async () => {
  await render();
  const next = Promise.withResolvers();
  ipc.reconcileClientCompatibility.mockReturnValueOnce(next.promise);
  await act(async () => button("重新检查").click());
  expect(button("检查中…").disabled).toBe(true);
  expect(button("立即同步").disabled).toBe(true);
  expect([...container.querySelectorAll("input")].map(input => input.disabled)).toEqual([true, true]);
  await act(async () => next.resolve(report));
  expect(button("重新检查").disabled).toBe(false);
  expect(button("立即同步").disabled).toBe(false);
});

const customFlavor = {
  flavorId: "custom",
  clientPortal: {
    clients: { claude: true, codex: true, antigravity: true },
    codexInProcessSidebar: true, presentations: { codex: "sidebar" },
  },
};
const pluginScan = {
  ...scan,
  claude: { detected: true, appAsarPath: "C:/Claude/app.asar", installKind: "portable" },
  antigravity: { detected: true, asarPath: "C:/Antigravity/app.asar" },
};
const pluginSwitches = () => [...container.querySelectorAll('[role="switch"]')];

test.each([
  ["claude-desktop", "claude", "handleApplyClaudeInProcessPortal", "handleRemoveClaudeInProcessPortal"],
  ["codex", "codex", "handleInstallCodexAccountSidebar", "handleRemoveCodexAccountSidebar"],
  ["antigravity", "antigravity", "handleApplyAntigravityInProcessPortal", "handleRemoveAntigravityInProcessPortal"],
])("%s in-app plugin actions use only the currently scanned root", async (client, app, apply, remove) => {
  const { resolveConfigPluginOption } = await import("../../src/features/connections/configPlugin");
  const actions = { [apply]: vi.fn(), [remove]: vi.fn() };
  for (const name of ["first", "second"]) {
    const installRoot = "C:/test/" + app + "/" + name;
    const asarPath = installRoot + "/resources/app.asar";
    const current = { ...pluginScan[app], detected: true, installRoot, asarPath, appAsarPath: asarPath,
      installKind: app === "antigravity" ? "windows-user" : "portable", portalInstalled: name === "second" };
    const plugin = resolveConfigPluginOption(client, { ...pluginScan, [app]: current }, customFlavor, actions);
    expect(plugin.supported).toBe(true);
    await plugin.onInstall();
    await plugin.onRemove();
    expect(actions[apply]).toHaveBeenLastCalledWith(asarPath, installRoot, name === "second");
    expect(actions[remove]).toHaveBeenLastCalledWith(asarPath, installRoot);
  }
  if (app !== "antigravity") {
    const locked = { ...pluginScan, [app]: { ...pluginScan[app], installKind: "msix-store" },
      [app + "InstallOptions"]: [{ installKind: "portable" }] };
    const plugin = resolveConfigPluginOption(client, locked, customFlavor, actions);
    expect(plugin.supported).toBe(false);
    expect(plugin.unsupportedReason).toContain("切换到便携版");
  }
});

test("automatic plugin updates default on and persist per client independently from upgrade recovery", async () => {
  localStorage.setItem("cca.ui.autoInstallPlugin.claude-desktop", "false");
  ipc.getBuildFlavor.mockResolvedValue(customFlavor);
  ipc.scanAllApps.mockResolvedValue(pluginScan);
  const mount = () => act(async () => root.render(<FlavorProvider><App /></FlavorProvider>));
  await mount();
  const controls = pluginSwitches();
  expect(controls.map(input => input.getAttribute("aria-label"))).toEqual([
    "Claude 插件自动更新", "Codex 插件自动更新", "Antigravity 插件自动更新",
  ]);
  expect(controls.map(input => input.checked)).toEqual([false, true, true]);
  await act(async () => controls[1].click());
  expect(localStorage.getItem("cca.ui.autoInstallPlugin.codex")).toBe("false");
  expect(controls.map(input => input.checked)).toEqual([false, false, true]);
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
  expect(lifecycle.compatibility.report.autoRestore).toBe(true);
  await act(async () => root.render(null));
  await mount();
  expect(pluginSwitches().map(input => input.checked)).toEqual([false, false, true]);
});

test("unsupported installations and version restrictions keep existing plugin preferences intact", async () => {
  ipc.getBuildFlavor.mockResolvedValue(customFlavor);
  ipc.scanAllApps.mockResolvedValue({
    ...pluginScan, claude: { ...pluginScan.claude, installKind: "msix-store" }, antigravity: { detected: false },
  });
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, clients: [{ ...client, plugin: "blocked" }] });
  await act(async () => root.render(<FlavorProvider><App /></FlavorProvider>));
  expect(pluginSwitches().map(input => input.disabled)).toEqual([true, true]);
  expect(container.textContent).toContain("商店版请先创建便携副本");
  expect(container.textContent).toContain("当前版本暂不支持自动更新");
  expect(localStorage.getItem("cca.ui.autoInstallPlugin.codex")).toBeNull();
});

test.each([
  ["default build", defaultFlavorId, "windows"],
  ["custom build", "custom", "macos"],
])("no plugin settings for %s on %s", async (_, flavorId, os) => {
  ipc.getBuildFlavor.mockResolvedValue({ ...customFlavor, flavorId });
  ipc.scanAllApps.mockResolvedValue({ ...pluginScan, os });
  await act(async () => root.render(<FlavorProvider><App /></FlavorProvider>));
  expect(pluginSwitches()).toHaveLength(0);
  expect(container.textContent).toContain("恢复与同步");
});

test("failed discovery and browser preview never start a restore", async () => {
  ipc.scanAllApps.mockImplementationOnce(async (_, preview) => {
    preview(scan);
    throw new Error("discovery failed");
  }).mockResolvedValueOnce({ ...scan, os: "browser-preview" });
  await render();
  await act(async () => lifecycle.refreshAll(true));
  expect(ipc.reconcileClientCompatibility).not.toHaveBeenCalled();
  await act(async () => lifecycle.refreshAll(true));
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
});

test("a slow result for an old install is ignored and repeated scans coalesce", async () => {
  const pending = Promise.withResolvers();
  ipc.reconcileClientCompatibility.mockReturnValueOnce(pending.promise);
  await render();
  await act(async () => lifecycle.refreshAll(true));
  await act(async () => lifecycle.refreshAll(true));
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
  await act(async () => pending.resolve({ ...report, revision: 1, changed: true }));
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(2);
  expect(lifecycle.compatibility.report.revision).toBe(12);
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(3);
});

test.each(["rejected", "cached-warning"])("a scan cannot erase a %s manual sync failure or adopt its obsolete report", async result => {
  await render();
  const click = Promise.withResolvers();
  ipc.reconcileClientCompatibility.mockReturnValueOnce(click.promise)
    .mockResolvedValue({ ...report, revision: 14, clients: [] });
  await act(async () => button("立即同步").click());
  const updated = { ...scan, codex: { ...scan.codex, installRoot: "C:/new", appVersion: "3" } };
  ipc.scanAllApps.mockResolvedValue(updated);
  await act(async () => lifecycle.refreshAll(true));
  await act(async () => lifecycle.refreshAll(true));
  await act(async () => {
    if (result === "rejected") click.reject(new Error("C:/private/obsolete"));
    else click.resolve({
      ...report, changed: true, revision: 1, warning: "同步失败，继续使用有效的已签名缓存。",
      clients: [{ ...client, message: "C:/private/obsolete" }],
    });
  });
  expect(lifecycle.compatibility.report.revision).toBe(14);
  expect(lifecycle.compatibility.report.clients).toEqual([]);
  expect(container.textContent).not.toContain("C:/private");
  expect(container.textContent).toContain("手动同步未完成");
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(3);
  expect(ipc.reconcileClientCompatibility.mock.calls.filter(([arg]) => arg?.forceSync)).toHaveLength(1);
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(3);
  await act(async () => button("立即同步").click());
  expect(container.textContent).not.toContain("手动同步未完成");
  expect(notice).not.toHaveBeenCalled();
});

test("an overlapping scan reports an expired-revision confirmation failure without replaying consent", async () => {
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, expired: true });
  await render();
  const answer = Promise.withResolvers();
  ipc.reconcileClientCompatibility.mockReturnValueOnce(answer.promise)
    .mockResolvedValue({ ...report, revision: 15, expired: false });
  await act(async () => button("仅本次确认恢复").click());
  await act(async () => lifecycle.refreshAll(true));
  await act(async () => answer.reject(new Error("stale revision")));
  expect(ipc.reconcileClientCompatibility.mock.calls.filter(([arg]) => arg?.confirmExpiredRevision)).toEqual([
    [{ confirmExpiredRevision: 12 }],
  ]);
  expect(lifecycle.compatibility.report.revision).toBe(15);
  expect(button("仅本次确认恢复")).toBeUndefined();
  expect(container.textContent).toContain("上次恢复确认未完成");
  expect(lifecycle.compatibility.error).toBe("");
  await act(async () => button("重新检查").click());
  expect(container.textContent).not.toContain("上次恢复确认未完成");
});

test("an obsolete automatic failure cannot be misreported as a manual failure", async () => {
  const old = Promise.withResolvers();
  ipc.reconcileClientCompatibility.mockReturnValueOnce(old.promise);
  await render();
  await act(async () => lifecycle.refreshAll(true));
  await act(async () => old.reject(new Error("old failure")));
  expect(lifecycle.compatibility.report.revision).toBe(12);
  expect(container.textContent).not.toMatch(/未完成|old failure/);
});

test("a background restore finishing during a new manual scan never cancels the scan", async () => {
  const check = Promise.withResolvers(), manual = Promise.withResolvers();
  ipc.reconcileClientCompatibility.mockReturnValueOnce(check.promise);
  await render();
  ipc.scanAllApps.mockReturnValueOnce(manual.promise);
  await act(async () => { void lifecycle.refreshAll(true); });
  await act(async () => check.resolve({ ...report, changed: true }));
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(2);
  await act(async () => manual.resolve({ ...scan, codex: { ...scan.codex, localized: true } }));
  expect(lifecycle.scan.codex.localized).toBe(true);
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(2);
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(2);
});

test("focus checks have a cooldown, periodic checks resume and listeners detach", async () => {
  vi.useFakeTimers();
  await render();
  const focus = () => window.dispatchEvent(new Event("focus"));
  await act(async () => { focus(); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
  await act(async () => { vi.advanceTimersByTime(61_000); focus(); focus(); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(2);
  await act(async () => { vi.advanceTimersByTime(15 * 60_000); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(3);
  await act(async () => root.render(null));
  vi.advanceTimersByTime(30 * 60_000);
  focus();
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(3);
});

test("first launch offline retries with backoff and resumes once online without forcing sync", async () => {
  vi.useFakeTimers();
  const empty = { ...report, revision: 0, warning: "尚未取得已验证的兼容规则" };
  ipc.reconcileClientCompatibility.mockResolvedValue(empty);
  await render();
  const reconnect = () => window.dispatchEvent(new Event("online"));
  await act(async () => { reconnect(); reconnect(); await vi.advanceTimersByTimeAsync(59_999); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
  await act(async () => { reconnect(); await vi.advanceTimersByTimeAsync(1); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(2);
  await act(async () => { await vi.advanceTimersByTimeAsync(61_000); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(2);
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, changed: true });
  await act(async () => { reconnect(); reconnect(); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(3);
  expect(ipc.reconcileClientCompatibility).toHaveBeenLastCalledWith({ mirrorPrefix: "https://gh-proxy.com/" });
  expect(ipc.scanAllApps).toHaveBeenCalledTimes(2);
  await act(async () => { await vi.advanceTimersByTimeAsync(5 * 60_000); reconnect(); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(3);
});

test("cold checks back off to the normal interval and stop at unmount", async () => {
  vi.useFakeTimers();
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, revision: 0 });
  await render();
  let calls = 1;
  for (const minutes of [1, 2, 4, 8, 15]) {
    await act(async () => { await vi.advanceTimersByTimeAsync(minutes * 60_000 - 1); });
    expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(calls);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(++calls);
  }
  await act(async () => root.render(null));
  await act(async () => { await vi.advanceTimersByTimeAsync(15 * 60_000); window.dispatchEvent(new Event("online")); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(calls);
});

test("a disabled or unconfigured channel never starts cold retries, even on reconnection", async () => {
  vi.useFakeTimers();
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, syncEnabled: false, revision: 0 });
  await render();
  await act(async () => { await vi.advanceTimersByTimeAsync(120_000); window.dispatchEvent(new Event("online")); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(1);
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, configured: false, revision: 0 });
  await act(async () => lifecycle.refreshAll(true));
  await act(async () => { await vi.advanceTimersByTimeAsync(120_000); window.dispatchEvent(new Event("online")); });
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(2);
});

test("a user may disable both automatic behaviors and still explicitly sync", async () => {
  let settings = report;
  ipc.reconcileClientCompatibility.mockImplementation(async options => {
    settings = { ...settings, ...options };
    return settings;
  });
  await render();
  const [autoRestore, sync] = container.querySelectorAll("input");
  await act(async () => autoRestore.click());
  expect(ipc.reconcileClientCompatibility).toHaveBeenLastCalledWith({ autoRestore: false, mirrorPrefix: "https://gh-proxy.com/" });
  await act(async () => sync.click());
  expect(ipc.reconcileClientCompatibility).toHaveBeenLastCalledWith({ syncEnabled: false, mirrorPrefix: "https://gh-proxy.com/" });
  await act(async () => lifecycle.refreshAll(true));
  expect(ipc.reconcileClientCompatibility).toHaveBeenLastCalledWith({ mirrorPrefix: "https://gh-proxy.com/" });
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.syncRemoteI18nPacks).not.toHaveBeenCalled();
  await act(async () => button("立即同步").click());
  expect(ipc.reconcileClientCompatibility).toHaveBeenLastCalledWith({ forceSync: true, mirrorPrefix: "https://gh-proxy.com/" });
  // Explicit GitHub direct clears mirrorPrefix for compatibility sync
  await act(async () => lifecycle.selectDownloadSource("github-official"));
  await act(async () => button("立即同步").click());
  expect(ipc.reconcileClientCompatibility).toHaveBeenLastCalledWith({ forceSync: true });
  expect(autoRestore.checked).toBe(false);
  expect(sync.checked).toBe(false);
});

test("unconfigured builds hide remote actions and failed checks remain retryable without noisy notices", async () => {
  ipc.reconcileClientCompatibility.mockRejectedValueOnce(new Error("IPC offline"))
    .mockResolvedValue({ ...report, configured: false, revision: 0 });
  await render();
  expect(container.textContent).toContain("兼容性检查未完成");
  await act(async () => button("重新检查").click());
  expect(button("立即同步")).toBeUndefined();
  expect(container.textContent).toContain("未配置远端同步");
  expect(notice).not.toHaveBeenCalled();
});

test("privacy mode masks upgrade addresses and diagnostic paths", async () => {
  ipc.reconcileClientCompatibility.mockResolvedValue({
    ...report, warning: "无法连接 https://remote.invalid/private", managerUrl: "https://manager.invalid/update",
    clients: [{ ...client, message: "C:\\Users\\private-user\\app.asar" }],
  });
  await render({ privacy: true });
  expect(container.textContent).not.toMatch(/private-user|remote.invalid|manager.invalid/);
  expect(button("复制更新地址")).toBeUndefined();
});

test("dynamic detection leaves localization validation to the planner without duplicating manager update links", async () => {
  const managerUrl = "https://manager.invalid/new";
  ipc.reconcileClientCompatibility.mockResolvedValue({
    ...report, managerUrl, clients: [{ ...client, localization: "available" }],
  });
  await render();
  expect(container.textContent).toContain("汉化 · 应用时校验");
  expect(container.textContent).not.toContain("管理器更新地址");
  expect(button("复制更新地址")).toBeUndefined();
});

test("only a complete HTTPS catalog pin is used, and a pin rotation invalidates the old cache", async () => {
  expect(signedCatalogSource(catalog.catalogUrl)).toBeNull();
  expect(signedCatalogSource(catalog.catalogUrl, "invalid")).toBeNull();
  expect(signedCatalogSource("http://example.invalid", catalog.catalogSha256)).toBeNull();
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, ...catalog });
  ipc.fetchCatalogManifest.mockResolvedValue({ apps: [], manifestSha256: catalog.catalogSha256 });
  await render();
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  await act(async () => lifecycle.handleCheckClientUpdates());
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledWith(catalog.catalogUrl, {
    expectedManifestSha256: catalog.catalogSha256.toLowerCase(), mirrorPrefix: null,
  });
  expect(lifecycle.fetchedCatalog).toBeTruthy();
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, ...catalog, catalogSha256: "a".repeat(64) });
  await act(async () => lifecycle.compatibility.check({ forceSync: true }));
  expect(lifecycle.fetchedCatalog).toBeNull();
});

test("the matching offline catalog reappears once native verification supplies the pin", async () => {
  const source = signedCatalogSource(catalog.catalogUrl, catalog.catalogSha256);
  const cached = { apps: [], manifestSha256: catalog.catalogSha256, manifestSource: source.manifestUrl, rawCatalog: "{}" };
  saveCachedCatalogManifest(source.id, cached, source);
  const pending = Promise.withResolvers();
  ipc.reconcileClientCompatibility.mockReturnValueOnce(pending.promise);
  await render();
  expect(lifecycle.fetchedCatalog).toBeNull();
  await act(async () => pending.resolve({ ...report, ...catalog }));
  expect(lifecycle.fetchedCatalog).toEqual(cached);
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
});

test.each(["custom", "github-mirror-gh-proxy"])("a signed catalog does not override the selected %s source", async id => {
  localStorage.setItem("cca.ui.catalogSources.v1", JSON.stringify([
    { id: "custom", label: "Custom", kind: "custom", manifestUrl: "https://example.invalid/catalog.json" },
  ]));
  localStorage.setItem("cca.ui.selectedCatalogSource.v1", id);
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, ...catalog });
  await render();
  expect(lifecycle.activeDownloadSource.id).toBe(id);
  expect(lifecycle.allDownloadSources.some(source => source.manifestUrl === catalog.catalogUrl)).toBe(true);
});

test("offline imports preserve the user's Traditional Chinese locale and pending restoration", async () => {
  ipc.reconcileClientCompatibility.mockResolvedValue({
    ...report, clients: [{ ...client, localization: "deferred", preferredLocale: "zh-HK" }],
  });
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  await render();
  await act(async () => lifecycle.setArchivePath("manual.zip"));
  await act(async () => lifecycle.handleImportCodexArchive());
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(expect.objectContaining({
    locale: "zh-HK", autoRelocalize: true,
  }));
  await act(async () => lifecycle.handleImportCodexArchive({ archivePath: "catalog.zip" }));
  expect(ipc.importLocalCodexArchive).toHaveBeenLastCalledWith(expect.objectContaining({
    locale: "zh-HK", autoRelocalize: true,
  }));
});

test("automatic portable upgrades use the global setting and local import keeps the user's choice", async () => {
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, autoRestore: false });
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  await render();
  await act(async () => lifecycle.handleImportCodexArchive({ archivePath: "catalog.zip" }));
  expect(ipc.importLocalCodexArchive).toHaveBeenLastCalledWith(expect.objectContaining({ autoRelocalize: false }));
  await act(async () => lifecycle.setArchivePath("manual.zip"));
  expect(lifecycle.autoRelocalize).toBe(false);
  await act(async () => lifecycle.setAutoRelocalize(true));
  await act(async () => lifecycle.handleImportCodexArchive());
  expect(ipc.importLocalCodexArchive).toHaveBeenLastCalledWith(expect.objectContaining({ autoRelocalize: true }));
  expect(lifecycle.autoRelocalize).toBe(false);
  expect(ipc.reconcileClientCompatibility).toHaveBeenCalledTimes(3);
});

test("declining localization for the current import never requests it, even with global restore enabled", async () => {
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  await render();
  await act(async () => {
    lifecycle.setArchivePath("manual.zip");
    lifecycle.setAutoRelocalize(false);
  });
  await act(async () => lifecycle.handleImportCodexArchive());
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(expect.objectContaining({ autoRelocalize: false }));
  expect(ipc.localizeCodex).not.toHaveBeenCalled();
});

test("a missing catalog never opens the Store or changes a previously localized client", async () => {
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, autoRestore: false });
  ipc.fetchCatalogManifest.mockRejectedValue({ code: "network", message: "offline" });
  await render();
  await act(async () => lifecycle.handleUpdateClient("codex"));
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
});

test.each(["available", "blocked", "unknown"])("a catalog upgrade never enables localization for an %s client", async localization => {
  ipc.reconcileClientCompatibility.mockResolvedValue({ ...report, clients: [{ ...client, localization }] });
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  await render();
  await act(async () => lifecycle.handleImportCodexArchive({ archivePath: "catalog.zip" }));
  expect(ipc.importLocalCodexArchive).toHaveBeenLastCalledWith(expect.objectContaining({ autoRelocalize: false }));
});

test.each(["codex", "claude", "antigravity"])("%s restrictions only affect the matching version and feature, and never remove rollback", app => {
  const installed = { ...scan, [app]: { ...scan.codex, appAsarPath: "app.asar", hasBackup: true, localized: true } };
  const blocked = { ...client, app, localization: "blocked" };
  expect(currentCompatibility(app, installed, { ...report, clients: [{ ...blocked, version: "1" }] })).toBeUndefined();
  const action = localizationAction(app, installed, {}, blocked);
  expect(action.canLocalize).toBe(false);
  expect(action.canRestore).toBe(true);
  expect(localizationAction(app, installed, {}, { ...blocked, localization: "available", plugin: "blocked" }).canLocalize).toBe(true);
});

test("Claude background localization keeps partial catalog warnings visible after applying the archive", async () => {
  ipc.scanAllApps.mockResolvedValue({
    ...scan, claude: { detected: true, installKind: "native", appVersion: "2", appAsarPath: "C:/Claude/app.asar" },
  });
  const message = "Claude 仅完成部分汉化，未能加载前端主词库。";
  ipc.reconcileClientCompatibility.mockResolvedValue({
    ...report, clients: [{ ...client, app: "claude", localization: "withNotice", plugin: "available", message }],
  });
  await render();
  expect(container.textContent).toContain("汉化 · 已应用，有提示");
  expect(container.textContent).toContain(message);
  expect(container.querySelector(".status-warn")?.textContent).toContain("已应用，有提示");
});

test.each(["cache", "reject"])("expired banner retains a failed manual %s sync through a background scan", async result => {
  const expired = {...report,expired:true,warning:"兼容规则已过期，仍保留禁令。"};
  ipc.reconcileClientCompatibility.mockResolvedValue(expired);
  await render();
  if (result === "reject") ipc.reconcileClientCompatibility.mockRejectedValueOnce(new Error("offline"));
  await act(async () => button("重新同步兼容规则").click());
  const banner = () => button("重新同步兼容规则").closest('[role="alert"]').textContent;
  expect(banner()).toContain("手动同步未完成");
  await act(async () => lifecycle.refreshAll(true));
  expect(banner()).toContain("手动同步未完成");
  expect(ipc.reconcileClientCompatibility.mock.calls.filter(([arg]) => arg?.forceSync)).toHaveLength(1);
});
