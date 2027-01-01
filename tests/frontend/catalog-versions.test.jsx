import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, test, vi } from "vitest";
import * as ipc from "../../src/shared/ipc";
import { OperationProgressBar } from "../../src/app/OperationProgressBar";
import { TASKS_KEY } from "../../src/features/lifecycle/useDownloadTasks";
import { useLifecycle } from "../../src/features/lifecycle/useLifecycle";
import { evaluateCatalogEntry, evaluateClientUpdate } from "../../src/features/lifecycle/clientUpdates";
import {
  runtimeCatalogUrl, buildDefaultDownloadSources, LAST_FETCHED_CATALOG_STORAGE_KEY, loadCachedCatalogManifest, saveCachedCatalogManifest,
} from "../../src/features/lifecycle/catalogSources";
import { InstallerCatalogSection } from "../../src/features/lifecycle/InstallerCatalogSection";
import { LocalizationPage } from "../../src/features/localization/LocalizationPage";
import { SidebarClientHeroCard } from "../../src/features/localization/SidebarClientHeroCard";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let container, root, lifecycle;

function Harness({ step = false, sidebar, progress }) {
  lifecycle = useLifecycle({
    onStatus: vi.fn(), getStatusGeneration: () => 0, clearOwnedStatus: () => {},
    refreshAuditLogs: async () => {},
  });
  if (progress) return <>
    {step && <LocalizationPage actions={{}} lifecycle={lifecycle} privacyMode={false} scan={lifecycle.scan} />}
    <OperationProgressBar downloads={lifecycle.downloadTasks} />
  </>;
  if (sidebar) {
    return <SidebarClientHeroCard client={sidebar} actions={{}} lifecycle={lifecycle} privacyMode={false}
      scan={lifecycle.scan} handleCodexPortableClone={vi.fn()} />;
  }
  return step
    ? <LocalizationPage actions={{}} lifecycle={lifecycle} privacyMode={false} scan={lifecycle.scan} />
    : <InstallerCatalogSection lifecycle={lifecycle} privacyMode={false} />;
}

const clients = ["claude", "codex", "antigravity"];
function scan(client, version) {
  const result = {
    os: "windows", arch: "x86_64", codex: { detected: false }, claude: { detected: false }, antigravity: { detected: false },
  };
  if (version) {
    result[client] = {
      detected: true, appVersion: version, installRoot: "C:/Apps/" + client, notes: [],
      installKind: client === "codex" ? "msix-store" : "native",
    };
    if (client === "codex") {
      result.codexMsixAppVersion = version;
      result.codexMsixPackageVersion = "26.1221.1234.0";
    }
  }
  return result;
}
const entry = (client, version, digest) => ({
  id: client + "-desktop", kind: "desktop", platform: "windows-x64", version, sha256: digest.repeat(64),
  sizeBytes: 5000, installerKind: "native-installer",
  actions: { store: client === "codex", portable: client === "codex", native: client !== "codex" },
  sources: [{
    kind: "mirror", priority: 1, host: "github.com",
    url: "https://github.com/test/app/releases/download/" + version + "/" + client + (client === "codex" ? ".msix" : ".exe"),
  }],
});
function manifest() {
  const apps = clients.flatMap(client => [entry(client, "2.9.0", "a"), entry(client, "2.10.0", "b")]);
  return { apps, rawCatalog: JSON.stringify({ apps }), manifestSha256: "c".repeat(64), manifestSource: "https://example.org/" };
}

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  container = document.createElement("div");
  container.className = "app-shell";
  document.body.append(container);
  root = createRoot(container);
  ipc.scanAllApps.mockResolvedValue(scan());
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({});
  ipc.fetchCatalogManifest.mockResolvedValue(manifest());
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async params => {
    const app = JSON.parse(params.catalog).apps.find(e =>
      e.id === params.appId && e.version === params.version && e.platform === params.platform);
    return {
      ...app, appId: app.id, fileName: app.id + "-" + app.version + ".exe",
      verifiedPath: app.sha256 + ".verified", exportedPath: app.version, sourceUrl: params.selectedSourceUrl,
    };
  });
  ipc.upgradeCodexMsixStore.mockResolvedValue({ method: "mirror-msix-appx", summary: "已安装" });
  ipc.launchVerifiedInstaller.mockResolvedValue({ status: "launched" });
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  localStorage.clear();
});

const button = (el, label) => Array.from(el.querySelectorAll("button")).find(b => b.textContent.trim() === label || b.getAttribute("aria-label") === label);
const click = el => act(async () => { el.click(); });
const dialog = () => container.querySelector('[role="dialog"].installer-version-dialog');
const card = (client, scope = dialog() ?? container) =>
  scope.querySelector('[aria-label^="' + client + ' Desktop" i].catalog-item-card');
const dismiss = () => click(dialog().querySelector('[aria-label="关闭对话框"]'));
const escape = el => act(async () => {
  el.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
});
async function open() {
  await act(async () => root.render(<Harness />));
  await click(button(container, "检查更新并拉取列表"));
}

async function openPicker(client, installedVersion) {
  ipc.scanAllApps.mockResolvedValue(scan(client, installedVersion));
  await act(async () => root.render(<Harness step />));
  await click(container.querySelector('[data-client-switch="' + client + '"]'));
  await click(button(container, "版本选择"));
}

const channelVersion = label => button(dialog(), label).querySelector(".catalog-channel-version").textContent;

test.each([
  ["claude", ["官网安装版", "微软商店版", "便携安装"]],
  ["codex", ["官方离线安装", "便携安装"]],
  ["antigravity", ["官网安装版"]],
])("%s keeps the same installation, version and action order with only applicable choices", async (client, labels) => {
  await openPicker(client);
  const group = card(client).querySelector('.catalog-channels[role="group"]');
  expect([...group.querySelectorAll(".catalog-channel-name")].map(el => el.textContent)).toEqual(labels);
  expect([...group.querySelectorAll(".catalog-channel-version")].every(el => el.textContent === "未安装")).toBe(true);
  expect(group.querySelectorAll("button")).toHaveLength(labels.length === 1 ? 0 : labels.length);
  if (labels.length > 1) {
    const active = group.querySelector('[aria-pressed="true"]');
    expect(active.getAttribute("aria-label")).toBe(labels[0]);
    expect(document.getElementById(active.getAttribute("aria-describedby")).textContent).toBe("未安装");
  }
  expect(group.nextElementSibling.getAttribute("role")).toBe("status");
  expect(group.nextElementSibling.nextElementSibling.getAttribute("role")).toBe("radiogroup");
  expect(button(dialog(), "设为目标版本")).toBeDefined();
  await confirmVersion("2.9.0");
  await click(button(container, "版本选择"));
  expect(dialog().querySelector('input[value="2.9.0"]').closest(".catalog-version").textContent).toContain("目标");
});

function codexCopies(portableActive = true) {
  const report = scan("codex", "9.0.0");
  const system = { track: "system", label: "系统版", installKind: "msix-store", appVersion: "9.0.0", installRoot: "C:/Store", active: !portableActive };
  const portable = { track: "portable", label: "便携版", installKind: "portable", appVersion: "2.0.0", installRoot: "C:/Portable", active: portableActive };
  report.codexMsixInstallRoot = system.installRoot;
  report.codexInstallOptions = [system, portable];
  Object.assign(report.codex, portableActive ? portable : system);
  return report;
}

test.each([true, false])("mirror versions before download respect the active Codex copy (portable=%s)", async portableActive => {
  const local = codexCopies(portableActive);
  const [system, portable] = local.codexInstallOptions;
  system.appVersion = local.codexMsixAppVersion = "26.1218.102019";
  local.codexMsixPackageVersion = "26.1218.14179.0";
  portable.appVersion = "26.1212.32238";
  Object.assign(local.codex, portableActive ? portable : system);
  const known = { app: "codex", appSource: "asar", evidence: "known", packageFormat: "msix" };
  local.clientVersions = [
    { ...system, ...known, channel: "store", packageVersion: local.codexMsixPackageVersion },
    { ...portable, ...known, channel: "portable", sourcePackageVersion: "26.1212.4238.0" },
  ];
  const release = { ...entry("codex", "26.1218.51550", "a"), appVersion: "26.1218.51550",
    packageVersion: "26.1218.6710.0", packageFormat: "msix" };
  release.sources[0].url = "https://github.com/test/mirror/releases/download/26.1218.102019/Codex.msix";
  ipc.scanAllApps.mockResolvedValue(local);
  ipc.fetchCatalogManifest.mockResolvedValue({ ...manifest(), apps: [release], rawCatalog: JSON.stringify({ apps: [release] }) });
  await open();
  await act(async () => root.render(<Harness sidebar="codex" />));
  expect(lifecycle.clientUpdates.availableCount).toBe(portableActive ? 1 : 0);
  expect(container.querySelector(".client-version-details summary").textContent)
    .toContain("镜像应用 v26.1218.51550 · MSIX 包 v26.1218.6710.0");
  expect(container.querySelector(".client-hero-row").textContent)
    .toContain(portableActive ? "可更新 v26.1218.51550" : "暂无更新");
  expect(container.textContent).not.toContain("待校验");
  expect(Boolean(button(container, "一键更新"))).toBe(portableActive);
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
});

test.each([
  ["Store clone", "C:/Program Files/WindowsApps/OpenAI.Codex_26.1212.4238.0_x64__test", "当前版本", "同版重装"],
  ["imported archive", "D:/packages/Codex.MSIX", "同版安装包已变化", "重装新包"],
])("Codex portable history uses only installer digests for a %s", async (_, source, label, action) => {
  const local = codexCopies();
  const copy = local.codexInstallOptions[1];
  copy.appVersion = local.codex.appVersion = "26.1212.32238";
  local.clientVersions = [{ ...copy, app: "codex", channel: "portable", appSource: "asar",
    evidence: "known", artifactSha256: null, sourcePackageVersion: null }];
  ipc.scanAllApps.mockResolvedValue(local);
  ipc.listManagedInstallations.mockResolvedValue([{
    appId: "codex", installMethod: "portable-zip", installRoot: copy.installRoot, version: copy.appVersion,
    artifactSha256: "b".repeat(64), provenance: { userSuppliedLocal: { source_path: source, manifest_sha256: "b".repeat(64) } },
  }]);
  const apps = [
    { ...entry("codex", "26.1218.102019", "c"), appVersion: "26.1218.102019", packageVersion: "26.1218.14179.0", packageFormat: "msix" },
    { ...entry("codex", copy.appVersion, "a"), appVersion: copy.appVersion, packageVersion: "26.1212.4238.0", packageFormat: "msix" },
  ];
  ipc.fetchCatalogManifest.mockResolvedValue({ ...manifest(), apps, rawCatalog: JSON.stringify({ apps }) });
  await open();
  expect(lifecycle.clientUpdates.availableCount).toBe(1);
  await click(card("codex").querySelector(".catalog-version-trigger"));
  const row = dialog().querySelector('input[value="26.1212.32238"]').closest(".catalog-version");
  expect(row.textContent).toContain(label);
  expect(button(row, action)).toBeDefined();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
});

test("Codex updates only the selected older portable root and recalls that copy's pin after switching back", async () => {
  ipc.scanAllApps.mockResolvedValue(codexCopies());
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  await open();
  expect(lifecycle.clientUpdates.byClient.codex.status).toBe("update-available");
  expect(card("codex").textContent).not.toContain("切换到系统版");
  expect(button(card("codex"), "下载并更新")).toBeDefined();
  await act(async () => { expect(lifecycle.confirmCatalogTarget(entry("codex", "2.9.0", "a"), "portable")).toBe(true); });
  await act(async () => lifecycle.handleUpdateClient("codex"));
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(expect.objectContaining({
    expectedInstallRoot: "C:/Portable", destRoot: "C:/Portable", catalogVersion: "2.9.0",
  }));
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  ipc.scanAllApps.mockResolvedValue(codexCopies(false));
  await act(async () => lifecycle.refreshAll(true));
  expect(lifecycle.catalogTargets.codex).toBeUndefined();
  expect(lifecycle.clientUpdates.byClient.codex.status).toBe("ahead");
  ipc.scanAllApps.mockResolvedValue(codexCopies());
  await act(async () => lifecycle.refreshAll(true));
  expect(lifecycle.catalogTargets.codex.version).toBe("2.9.0");
  expect(lifecycle.catalogTargets.codex.installMode).toBe("portable");
});

test("changing the active copy during a download invalidates the old update", async () => {
  const pending = Promise.withResolvers();
  const original = ipc.downloadAndStageCatalogArtifact.getMockImplementation();
  ipc.scanAllApps.mockResolvedValue(codexCopies());
  ipc.downloadAndStageCatalogArtifact.mockImplementationOnce(async args => { await pending.promise; return original(args); });
  await open();
  let transfer;
  await act(async () => { transfer = lifecycle.handleUpdateClient("codex"); });
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(1);
  ipc.scanAllApps.mockResolvedValue(codexCopies(false));
  await act(async () => lifecycle.refreshAll(true));
  await act(async () => { pending.resolve(); await transfer; });
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});

test("Claude Store and multiple Antigravity roots do not launch an unscoped website installer", async () => {
  const report = scan("claude", "1.0.0");
  report.claude.installKind = "msix-store";
  report.claudeInstallOptions = [{ ...report.claude, track: "msix", active: true, label: "商店版" }];
  report.antigravity = { ...scan("antigravity", "2.0.0").antigravity, installKind: "windows-user" };
  report.antigravityInstallOptions = [
    { ...report.antigravity, track: "windows-user", active: true, label: "用户版" },
    { installKind: "windows-system", track: "windows-system", label: "系统版", appVersion: "4.0.0", installRoot: "C:/System" },
  ];
  ipc.scanAllApps.mockResolvedValue(report);
  await open();
  expect(lifecycle.clientUpdates.byClient.claude.remoteEntry).toBeNull();
  expect(lifecycle.clientUpdates.byClient.antigravity.localVersion).toBe("2.0.0");
  expect(lifecycle.clientUpdates.byClient.antigravity.status).toBe("update-available");
  await act(async () => lifecycle.handleUpdateClient("claude"));
  await act(async () => lifecycle.handleUpdateClient("antigravity"));
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
});

test("manual node selection permits no silent switch, and keeping a partial transfer never launches an installer", async () => {
  await open();
  const app = lifecycle.fetchedCatalog.apps.find(a => a.id === "claude-desktop");
  const record = { catalog: lifecycle.fetchedCatalog.rawCatalog, manifestSha256: lifecycle.fetchedCatalog.manifestSha256,
    entry: app, selectedSourceUrl: app.sources[0].url, manualNode: true };
  ipc.downloadAndStageCatalogArtifact.mockRejectedValue({ code: "operation_cancelled", message: "已保留下载进度。" });
  await act(async () => lifecycle.handleInstallOrUpdateCatalogArtifact(record));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(1);
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(expect.objectContaining({
    automaticRoutes: false, resumeMirrors: ["https://gh-proxy.com/"], selectedSourceUrl: app.sources[0].url,
  }));
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
});

test("automatic transfer retries the same route then changes transport only, keeping the selected package", async () => {
  await open();
  ipc.downloadAndStageCatalogArtifact.mockRejectedValueOnce({ code: "timeout", message: "transfer timeout" }).mockRejectedValueOnce({ code: "network", message: "connection reset" });
  await act(async () => lifecycle.handleUpdateClient("codex"));
  const requests = ipc.downloadAndStageCatalogArtifact.mock.calls.map(([r]) => r);
  expect(requests).toHaveLength(3);
  expect(requests[0].mirrorPrefix).toBeTruthy();
  expect(requests[1]).toEqual(requests[0]);
  expect(requests[2]).toEqual({ ...requests[0], mirrorPrefix: null });
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledTimes(1);
  expect(lifecycle.autoRoute).toBe(true);
});

test.each(["integrity_mismatch", "operation_cancelled"])("automatic routes stop immediately on %s", async code => {
  await open();
  ipc.downloadAndStageCatalogArtifact.mockRejectedValue({ code, message: "stop" });
  await act(async () => lifecycle.handleUpdateClient("codex"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(1);
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});

test.each([["network", 2], ["integrity_mismatch", 1], ["operation_cancelled", 1]])("manual download route handles %s without switching hosts", async (code, calls) => {
  await open();
  await act(async () => lifecycle.selectDownloadSource("github-official"));
  ipc.downloadAndStageCatalogArtifact.mockRejectedValue({ code, message: "stop" });
  await act(async () => lifecycle.handleUpdateClient("codex"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(calls);
  for (const [r] of ipc.downloadAndStageCatalogArtifact.mock.calls) expect(r.mirrorPrefix).toBeNull();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(lifecycle.activeDownloadSource.id).toBe("github-official");
});

test("each Codex installation keeps a separate draft without changing the confirmed target", async () => {
  await openPicker("codex");
  await confirmVersion("2.9.0");
  await click(button(container, "版本选择"));
  await click(button(dialog(), "便携安装"));
  expect(dialog().querySelector("input:checked").value).toBe("2.10.0");
  expect(dialog().querySelector(".catalog-versions").textContent).not.toContain("目标");
  await click(dialog().querySelector('input[value="2.9.0"]'));
  await click(button(dialog(), "官方离线安装"));
  await click(dialog().querySelector('input[value="2.10.0"]'));
  await click(button(dialog(), "便携安装"));
  expect(dialog().querySelector("input:checked").value).toBe("2.9.0");
  expect(lifecycle.catalogTargets.codex).toMatchObject({ version: "2.9.0", installMode: "system" });
});

test("Claude explains missing sources without offering the website installer in another channel", async () => {
  await openPicker("claude");
  for (const [choice, reason] of [["微软商店版", "安装 Claude"], ["便携安装", "需要本机已安装"]]) {
    await click(button(dialog(), choice));
    expect(dialog().querySelector('.catalog-channel-state[role="status"]').textContent).toContain(reason);
    expect(dialog().querySelector(".catalog-version-actions")).toBeNull();
    expect(dialog().querySelector(".catalog-versions")).toBeNull();
    expect(button(dialog(), "创建便携副本")).toBeUndefined();
  }
});

test.each([
  ["26.1218.42203", "26.1212.32238", "便携安装"],
  ["26.1212.32238", "26.1218.42203", "官方离线安装"],
])("independent Codex channels with system %s and portable %s", async (system, portable, available) => {
  const local = scan("codex", portable);
  local.codex.installKind = "portable";
  local.codexMsixAppVersion = system;
  local.codexMsixPackageVersion = system.startsWith("26.1218") ? "26.1218.5643.0" : "26.1212.3223.0";
  const apps = ["26.1215.71434", "26.1215.22330", "26.1212.32238", "26.1212.21740", "26.1209.41427"]
    .map((v, i) => entry("codex", v, String(i + 1)));
  ipc.scanAllApps.mockResolvedValue(local);
  ipc.fetchCatalogManifest.mockResolvedValue({ ...manifest(), apps, rawCatalog: JSON.stringify({ apps }) });
  await act(async () => root.render(<Harness step />));
  await click(container.querySelector('[data-client-switch="codex"]'));
  await click(button(container, "版本选择"));
  const usePortable = available === "便携安装";
  expect(lifecycle.clientUpdates.byClient.codex.status).toBe(usePortable ? "ahead" : "update-available");
  expect(channelVersion("官方离线安装")).toBe("v" + system);
  expect(channelVersion("便携安装")).toBe("v" + portable);
  const blocked = button(dialog(), usePortable ? "官方离线安装" : "便携安装");
  expect(blocked.disabled).toBe(false);
  await click(blocked);
  expect(dialog().textContent).toContain("当前来源没有更高版本，仅可下载");
  expect(button(dialog(), "设为目标版本")).toBeUndefined();
  expect(dialog().querySelectorAll("input[type=radio]:disabled")).toHaveLength(5);
  await click(button(dialog(), available));
  expect(dialog().querySelectorAll("input[type=radio]:disabled")).toHaveLength(3);
  expect(dialog().querySelector('input[value="26.1212.32238"]').closest(".catalog-version").textContent).toContain("当前版本");
  await confirmVersion("26.1215.22330");
  expect(lifecycle.catalogTargets.codex.installMode).toBe(usePortable ? "portable" : "system");
  await restart();
  await click(container.querySelector('[data-client-switch="codex"]'));
  expect(lifecycle.clientUpdates.byClient.codex.status).toBe("update-available");
  expect(lifecycle.catalogTargets.codex.info.status).toBe("update-available");
  await click(button(container, "一键更新"));
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledTimes(usePortable ? 1 : 0);
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledTimes(usePortable ? 0 : 1);
});

test("Claude's active portable copy compares with the local Store build and never launches a duplicate website installer", async () => {
  const local = scan("claude", "19.9903.1");
  local.claude.installKind = "portable";
  local.claudeInstallOptions = [
    { track: "official", installKind: "official-installer", appVersion: "19.56994.1", installRoot: "C:/official" },
    { track: "store", installKind: "portable", appVersion: "19.9903.1", installRoot: "C:/portable", active: true },
  ];
  local.claudeMsixAppVersion = "19.39161.7";
  local.claudeMsixInstallRoot = "C:/store";
  const apps = [entry("claude", "19.56994.1", "a"), entry("claude", "19.9903.1", "b")];
  ipc.scanAllApps.mockResolvedValue(local);
  ipc.fetchCatalogManifest.mockResolvedValue({ ...manifest(), apps, rawCatalog: JSON.stringify({ apps }) });
  ipc.syncClaudePortableFromStore.mockResolvedValue("OK");
  await act(async () => root.render(<Harness step />));
  await click(button(container, "版本选择"));
  expect(lifecycle.clientUpdates.byClient.claude.status).toBe("update-available");
  expect(lifecycle.clientUpdates.byClient.claude.latestVersion).toBe("19.39161.7");
  expect(button(container, "一键更新")).toBeDefined();
  expect(button(dialog(), "更新便携副本")).toBeDefined();
  await click(button(dialog(), "官网安装版"));
  expect(channelVersion("官网安装版")).toBe("v19.56994.1");
  expect(channelVersion("微软商店版")).toBe("v19.39161.7");
  expect(channelVersion("便携安装")).toBe("v19.9903.1");
  expect(dialog().querySelectorAll("input:disabled")).toHaveLength(2);
  await click(button(dialog(), "微软商店版"));
  expect(dialog().querySelector("input")).toBeNull();
  expect(dialog().textContent).toContain("Microsoft Store");
  await click(button(dialog(), "便携安装"));
  await click(button(dialog(), "更新便携副本"));
  expect(ipc.syncClaudePortableFromStore).toHaveBeenCalledWith("19.39161.7", "C:/portable");
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
});

test.each(clients)("%s only checks the destination installation and never treats another copy as its current version", client => {
  const local = scan(client, "9.0.0");
  local[client].installKind = "portable";
  delete local.codexMsixPackageVersion;
  delete local.codexMsixAppVersion;
  const app = entry(client, "2.0.0", "d");
  expect(evaluateCatalogEntry(app, local).status).toBe("not-installed");
  if (client === "codex") {
    expect(evaluateCatalogEntry(app, local, undefined, undefined, "portable").status).toBe("ahead");
    local.codexMsixAppVersion = "1.5.0";
  } else if (client === "claude") {
    local.claudeInstallOptions = [{ track: "official", installKind: "official-installer", appVersion: "1.5.0" }];
  } else {
    local.antigravity = { detected: true, installKind: "windows-user", appVersion: "1.5.0" };
  }
  expect(evaluateCatalogEntry(app, local).status).toBe("update-available");
});

test("a cached older system package cannot block a portable upgrade", () => {
  const local = scan("codex", "1.0.0");
  local.codex.installKind = "portable";
  local.codexMsixAppVersion = "2.3.0";
  const app = entry("codex", "2.0.0", "a");
  const cache = { cachedArtifacts: [{ ...app, codexStoreVersions: { cachedPackageVersion: "26.1221.1000.0" } }] };
  const download = { ...app, appId: app.id, msixPackageVersion: "26.1221.1000.0" };
  expect(evaluateCatalogEntry(app, local, cache, download, "system").status).toBe("ahead");
  expect(evaluateCatalogEntry(app, local, cache, download, "portable").status).toBe("update-available");
});

test("Codex compares app releases and MSIX identities separately even when the cached package build is higher", () => {
  const local = scan("codex", "26.1218.42203");
  local.codexMsixPackageVersion = "26.1218.5643.0";
  const older = entry("codex", "26.1218.42000", "c");
  const options = { cachedArtifacts: [{ sha256: older.sha256, sizeBytes: older.sizeBytes,
    codexStoreVersions: { cachedPackageVersion: "26.1218.5800.0" } }] };
  expect(evaluateClientUpdate("codex", local, { apps: [older] }, "windows-x64", options).status).toBe("ahead");
  expect(evaluateCatalogEntry(older, local, options).status).toBe("ahead");
  expect(evaluateCatalogEntry({ ...older, version: "26.1218.5800.0" }, local).status).toBe("update-available");
  expect(evaluateCatalogEntry({ ...older, version: "26.1218.5643.0" }, local).status).toBe("up-to-date");
  local.codexMsixAppVersion = undefined;
  local.codex.appVersion = "26.1218.5643";
  expect(evaluateCatalogEntry(older, local).status).toBe("unknown-local-version");
});

test("a Codex portable archive compares with the portable copy only", () => {
  const local = scan("codex", "26.1212.32238");
  local.codex.installKind = "portable";
  local.codexMsixAppVersion = "26.1218.42203";
  const archive = { ...entry("codex", "26.1215.71434", "d"), installerKind: "portable-zip",
    actions: { portable: true, store: false, native: false } };
  expect(evaluateCatalogEntry(archive, local).status).toBe("update-available");
  local.codex.appVersion = "26.1216.9898";
  expect(evaluateCatalogEntry(archive, local).status).toBe("ahead");
});

async function confirmVersion(version) {
  await click(dialog().querySelector('input[value="' + version + '"]'));
  await click(button(dialog(), "设为目标版本"));
  expect(dialog()).toBeNull();
}

async function remountTasks() {
  await act(async () => root.unmount());
  root = createRoot(container);
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false });
  await act(async () => root.render(<Harness progress />));
}

async function pauseHistorical(client, mode) {
  const { rawCatalog: catalog, manifestSha256, apps } = lifecycle.fetchedCatalog;
  const app = apps.find(row => row.id === client + "-desktop" && row.version === "2.9.0");
  const request = { catalog, manifestSha256, selectedSourceUrl: app.sources[0].url };
  ipc.downloadAndStageCatalogArtifact.mockRejectedValueOnce({ code: "operation_cancelled", message: "已保留下载进度。" });
  await act(async () => mode
    ? lifecycle.handleInstallOrUpdateCatalogArtifact({ ...request, entry: app, installMode: mode })
    : lifecycle.handleDownloadCatalogArtifact({ ...request, appId: app.id, version: app.version, platform: app.platform }));
}

test.each(clients)("%s restores actual progress without a pinned version or automatic transfer, then continues the exact file", async client => {
  ipc.catalogPartialBytes.mockResolvedValue(2500);
  await open();
  await pauseHistorical(client);
  expect(lifecycle.downloadTasks.paused[0].bytes).toBe(2500);
  expect(localStorage.getItem(TASKS_KEY)).not.toContain("https://");
  ipc.catalogPartialBytes.mockResolvedValue(4000);
  ipc.fetchCatalogManifest.mockClear();
  ipc.downloadAndStageCatalogArtifact.mockClear();
  await remountTasks();
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(container.textContent).toContain("已暂停 80%");
  expect(container.textContent).toContain("2.9.0");
  expect(container.querySelector("progress").value).toBe(80);
  await click(button(container, "收起下载任务（1）"));
  expect(container.querySelector("progress")).toBeNull();
  await click(button(container, "展开下载任务（1）"));
  await click(button(container, "继续下载"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(expect.objectContaining({
    appId: client + "-desktop", version: "2.9.0", platform: "windows-x64", exportToDownloads: true,
  }));
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(localStorage.getItem(TASKS_KEY)).toBeNull();
  expect(container.querySelector("progress")).toBeNull();
});

test("restored tasks leave picker actions accessible and return when the dialog closes", async () => {
  ipc.catalogPartialBytes.mockResolvedValue(2500);
  await open();
  await pauseHistorical("claude");
  await pauseHistorical("antigravity");
  await remountTasks();
  await act(async () => root.render(<Harness step progress />));
  expect(container.querySelectorAll(".op-progress-toast")).toHaveLength(2);
  await click(button(container, "版本选择"));
  expect(dialog()).toBeTruthy();
  expect(container.querySelectorAll(".op-progress-toast")).toHaveLength(0);
  expect(container.querySelector(".op-tasks-toggle")).toBeNull();
  await dismiss();
  expect(container.querySelectorAll(".op-progress-toast")).toHaveLength(2);
});

test("a cold start waits for an explicitly selected signed catalog without falling back to mirror metadata", async () => {
  const mirror = buildDefaultDownloadSources(null)[0];
  saveCachedCatalogManifest(mirror.id, manifest(), mirror, Date.now());
  localStorage.setItem("cca.ui.selectedCatalogSource.v1", "signed-compatibility");
  await openPicker("codex", "2.8.0");
  expect(lifecycle.activeDownloadSource).toBeNull();
  expect(lifecycle.fetchedCatalog).toBeNull();
  expect(dialog().textContent).toContain("签名目录尚未就绪");
  await act(async () => lifecycle.handleOneClickInstallClient("codex"));
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  await act(async () => lifecycle.selectDownloadSource(mirror.id));
  expect(lifecycle.fetchedCatalog?.manifestSha256).toBe(manifest().manifestSha256);
  expect(card("codex")).toBeTruthy();
});

test("simultaneous saved tasks remain independent when one is removed", async () => {
  const catalog = manifest();
  catalog.apps.forEach((app, i) => { app.sha256 = (i + 1).toString().repeat(64); });
  catalog.rawCatalog = JSON.stringify({ apps: catalog.apps });
  ipc.fetchCatalogManifest.mockResolvedValue(catalog);
  ipc.catalogPartialBytes.mockImplementation(async sha => Number(sha[0]) * 500);
  await open();
  for (const client of clients) await pauseHistorical(client);
  await remountTasks();
  expect([...container.querySelectorAll("progress")].map(el => el.value).sort()).toEqual([10,30,50]);
  await click(button(container, "取消并清除"));
  await click(button(container, "确认清除"));
  expect(ipc.catalogPartialBytes).toHaveBeenCalledWith("1".repeat(64), 500);
  await remountTasks();
  expect([...container.querySelectorAll("progress")].map(el => el.value).sort()).toEqual([30,50]);
});

test("restored install preserves the portable intent, requires a decision after a copy change and never downgrades", async () => {
  ipc.scanAllApps.mockResolvedValue(codexCopies());
  ipc.catalogPartialBytes.mockResolvedValue(4000);
  await open();
  await pauseHistorical("codex", "portable");
  ipc.scanAllApps.mockResolvedValue(codexCopies(false));
  await remountTasks();
  expect(container.textContent).toContain("切换到便携版");
  expect(button(container, "继续下载")).toBeUndefined();
  await click(button(container, "仅下载"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(2);
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});

test("restored portable task installs into the same scanned root", async () => {
  ipc.scanAllApps.mockResolvedValue(codexCopies());
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  ipc.catalogPartialBytes.mockResolvedValue(4000);
  await open();
  await pauseHistorical("codex", "portable");
  await remountTasks();
  await click(button(container, "继续下载"));
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(expect.objectContaining({
    expectedInstallRoot: "C:/Portable", catalogVersion: "2.9.0",
  }));
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});

test("a replacement artifact at the same version cannot claim a saved task", async () => {
  ipc.catalogPartialBytes.mockResolvedValue(4000);
  await open();
  await pauseHistorical("claude", "system");
  await remountTasks();
  const replaced = manifest();
  replaced.apps[0].sha256 = "f".repeat(64);
  replaced.rawCatalog = JSON.stringify({ apps: replaced.apps });
  ipc.fetchCatalogManifest.mockResolvedValue(replaced);
  ipc.downloadAndStageCatalogArtifact.mockClear();
  await click(button(container, "继续下载"));
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  expect(container.textContent).toContain("80%");
});

test("fresh checks survive restart, picker reuses them, manual checks bypass the cache", async () => {
  await open();
  const previous = lifecycle.lastCheckedAt;
  expect(previous).toBeGreaterThan(0);
  await restart();
  expect(lifecycle.lastCheckedAt).toBe(previous);
  expect(container.textContent).toContain("上次检查");
  ipc.fetchCatalogManifest.mockClear();
  await click(button(container, "版本选择"));
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  await click(button(dialog(), "刷新版本"));
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledTimes(1);
  await dismiss();
  await act(async () => lifecycle.handleCheckClientUpdates("codex"));
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledTimes(2);
});

test("one stale check refreshes the shared catalog in the background after six hours", async () => {
  const source = buildDefaultDownloadSources(null)[0];
  const cached = manifest();
  const checked = Date.now() - 6 * 3600_000 - 100;
  saveCachedCatalogManifest(source.id, cached, source, checked);
  const pending = Promise.withResolvers();
  ipc.fetchCatalogManifest.mockReturnValueOnce(pending.promise);
  await act(async () => root.render(<Harness step />));
  expect(lifecycle.lastCheckedAt).toBe(checked);
  expect(container.textContent).toContain("6 小时前");
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 30)); });
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledTimes(1);
  await act(async () => { pending.resolve(manifest()); });
  expect(lifecycle.lastCheckedAt).toBeGreaterThan(checked);
  expect(container.textContent).toContain("上次检查 刚刚");
});

test("source snapshots do not cross URLs or pin changes and retain the previous source's check time", () => {
  const [a] = buildDefaultDownloadSources(null);
  const b = { ...a, id: "another", manifestUrl: "https://example.org/custom" };
  const first = manifest();
  const second = { ...first, manifestSha256: "d".repeat(64) };
  saveCachedCatalogManifest(a.id, first, a, 21);
  saveCachedCatalogManifest(b.id, second, b, 45);
  expect(loadCachedCatalogManifest(a.id, a)).toMatchObject({ checkedAt: 21, manifest: first });
  expect(loadCachedCatalogManifest(b.id, b)).toMatchObject({ checkedAt: 45, manifest: second });
  expect(loadCachedCatalogManifest(b.id, { ...b, manifestUrl: a.manifestUrl })).toBeNull();
  expect(loadCachedCatalogManifest(a.id, { ...a, expectedManifestSha256: "e".repeat(64) })).toBeNull();
});

test("a stale check failure keeps the old version list and its last successful check time", async () => {
  const source = buildDefaultDownloadSources(null)[0];
  const checkedAt = Date.now() - 8 * 3600_000;
  saveCachedCatalogManifest(source.id, manifest(), source, checkedAt);
  ipc.fetchCatalogManifest.mockRejectedValueOnce({ code: "integrity_mismatch", message: "digest mismatch" });
  await act(async () => root.render(<Harness step />));
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 40)); });
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledTimes(1);
  expect(lifecycle.lastCheckedAt).toBe(checkedAt);
  expect(lifecycle.fetchedCatalog.apps).toHaveLength(6);
});

test("an outside update while closed makes the older restored task download-only", async () => {
  ipc.catalogPartialBytes.mockResolvedValue(4000);
  await open();
  await pauseHistorical("claude", "system");
  ipc.scanAllApps.mockResolvedValue(scan("claude", "3.0.0"));
  await remountTasks();
  expect(button(container, "继续下载")).toBeUndefined();
  expect(container.textContent).toContain("本机已安装相同或更高版本");
  expect(button(container, "确认继续并安装")).toBeUndefined();
  await click(button(container, "仅下载"));
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(2);
  expect(localStorage.getItem(TASKS_KEY)).toBeNull();
});

test("shared content keeps separate intents across clients and removing one task leaves the bytes intact", async () => {
  ipc.catalogPartialBytes.mockResolvedValue(4000);
  await open();
  await pauseHistorical("claude");
  await pauseHistorical("codex");
  await remountTasks();
  expect(container.querySelectorAll("progress")).toHaveLength(2);
  ipc.catalogPartialBytes.mockClear();
  await click(button(container, "取消并清除"));
  await click(button(container, "确认清除"));
  expect(ipc.catalogPartialBytes).not.toHaveBeenCalled();
  await remountTasks();
  expect(container.querySelectorAll("progress")).toHaveLength(1);
  expect(container.textContent).toContain("Codex");
  await click(button(container, "继续下载"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenLastCalledWith(expect.objectContaining({
    appId: "codex-desktop", version: "2.9.0",
  }));
});

test("installing to a different eligible root after restart requires a visible confirmation", async () => {
  ipc.catalogPartialBytes.mockResolvedValue(4000);
  await open();
  await pauseHistorical("claude", "system");
  ipc.scanAllApps.mockResolvedValue(scan("claude", "1.0.0"));
  await remountTasks();
  expect(button(container, "继续下载")).toBeUndefined();
  expect(container.textContent).toContain("安装目标已变化");
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  await click(button(container, "确认继续并安装"));
  expect(ipc.launchVerifiedInstaller).toHaveBeenCalledTimes(1);
});

async function restart() {
  const calls = ipc.fetchCatalogManifest.mock.calls.length;
  await act(async () => root.unmount());
  root = createRoot(container);
  await act(async () => root.render(<Harness step />));
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledTimes(calls);
}

test("restart restores three independent confirmed targets and clearing one survives another restart", async () => {
  await openPicker("claude");
  await confirmVersion("2.9.0");
  for (const client of ["codex", "antigravity"]) {
    await click(container.querySelector('[data-client-switch="' + client + '"]'));
    await click(button(container, "版本选择"));
    if (client === "codex") await click(button(dialog(), "便携安装"));
    await confirmVersion(client === "codex" ? "2.10.0" : "2.9.0");
  }
  await click(button(container, "版本选择"));
  await click(dialog().querySelector('input[value="2.10.0"]'));
  await dismiss();
  await restart();
  for (const client of clients) {
    const version = client === "codex" ? "2.10.0" : "2.9.0";
    await click(container.querySelector('[data-client-switch="' + client + '"]'));
    expect(container.querySelector(".step-card").textContent).toContain("目标 v" + version);
    expect(lifecycle.catalogTargets[client]).toMatchObject({
      id: client + "-desktop", platform: "windows-x64", version,
      installMode: client === "codex" ? "portable" : "system", invalid: false, pending: false,
    });
  }
  await click(container.querySelector('[data-client-switch="codex"]'));
  await click(button(container, "版本选择"));
  expect(button(dialog(), "便携安装").getAttribute("aria-pressed")).toBe("true");
  await click(button(dialog(), "恢复最新"));
  await restart();
  expect(lifecycle.catalogTargets.codex).toBeUndefined();
  expect(lifecycle.catalogTargets.antigravity.version).toBe("2.9.0");
  expect(lifecycle.catalogTargets.claude.version).toBe("2.9.0");
  await click(button(container, "一键下载并安装"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    appId: "claude-desktop", version: "2.9.0",
  }));
});

test.each(["removed", "replaced", "mode"])("a %s release remains blocked across restarts until reselected", async reason => {
  await openPicker("claude");
  await confirmVersion("2.9.0");
  const next = manifest();
  if (reason === "removed") next.apps.shift();
  if (reason === "replaced") next.apps[0].sha256 = "e".repeat(64);
  if (reason === "mode") next.apps[0].actions.native = false;
  next.rawCatalog = JSON.stringify({ apps: next.apps });
  next.manifestSha256 = "d".repeat(64);
  ipc.fetchCatalogManifest.mockResolvedValue(next);
  await act(async () => lifecycle.handleCheckClientUpdates());
  await restart();
  expect(lifecycle.catalogTargets.claude.invalid).toBe(true);
  expect(container.querySelector(".step-card").textContent).toContain("请重新选择");
  expect(button(container, "一键下载并安装").disabled).toBe(true);
  await act(async () => lifecycle.handleOneClickInstallClient("claude"));
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  await click(button(container, "版本选择"));
  await confirmVersion("2.10.0");
  await restart();
  expect(lifecycle.catalogTargets.claude).toMatchObject({ version: "2.10.0", invalid: false });
});

test("losing the catalog cache leaves the saved target pending until a manual refresh", async () => {
  await openPicker("claude");
  await confirmVersion("2.9.0");
  localStorage.removeItem(LAST_FETCHED_CATALOG_STORAGE_KEY);
  await restart();
  expect(lifecycle.catalogTargets.claude).toMatchObject({ version: "2.9.0", pending: true, invalid: false });
  expect(container.querySelector(".step-card").textContent).toContain("待核对");
  await click(button(container, "版本选择"));
  expect(dialog().querySelector("input:checked").value).toBe("2.9.0");
  await dismiss();
  expect(button(container, "一键下载并安装").disabled).toBe(false);
});

test("bad saved data cannot retarget a client or discard another client's selection", async () => {
  await openPicker("claude");
  await confirmVersion("2.9.0");
  const saved = localStorage.getItem("cca.ui.catalogTarget.v1.windows-x64.claude");
  expect(JSON.parse(saved)).toEqual({
    id: "claude-desktop", version: "2.9.0", platform: "windows-x64", sha256: "a".repeat(64), installMode: "system",
  });
  localStorage.setItem("cca.ui.catalogTarget.v1.windows-x64.codex", saved);
  localStorage.setItem("cca.ui.catalogTarget.v1.windows-x64.antigravity", "{");
  await restart();
  expect(lifecycle.catalogTargets.claude.version).toBe("2.9.0");
  for (const client of ["codex", "antigravity"]) {
    await click(container.querySelector('[data-client-switch="' + client + '"]'));
    expect(container.querySelector(".step-card").textContent).toContain("请重新选择");
    expect(button(container, "一键下载并安装").disabled).toBe(true);
    await act(async () => lifecycle.handleOneClickInstallClient(client));
  }
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  await click(button(container, "版本选择"));
  await click(button(dialog(), "恢复最新"));
  await restart();
  expect(lifecycle.catalogTargets.antigravity).toBeUndefined();
  expect(lifecycle.catalogTargets.codex).toBeNull();
});

test.each(clients)("%s download and install stay on the selected historical artifact", async client => {
  await open();
  const summary = card(client);
  expect(summary.querySelector("input[type=radio]")).toBeNull();
  await click(summary.querySelector('[aria-haspopup="dialog"]'));
  const row = card(client);
  expect(row.querySelector("input:checked").value).toBe("2.10.0");
  await click(row.querySelector('input[value="2.9.0"]'));
  expect(row.querySelector("input:checked").value).toBe("2.9.0");
  expect(summary.textContent).toContain("2.10.0");
  await click(button(row, "仅下载"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(expect.objectContaining({
    appId: client + "-desktop", version: "2.9.0", platform: "windows-x64",
    selectedSourceUrl: expect.stringContaining("/2.9.0/"),
  }));
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(lifecycle.catalogTargets[client]).toBeFalsy();
  if (client === "codex") {
    expect(button(row, "官方离线安装").getAttribute("aria-pressed")).toBe("true");
    await click(button(row, "安装已下载版本"));
    expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledWith(expect.objectContaining({
      catalogVersion: "2.9.0", expectedSha256: "a".repeat(64), openStoreOnFallback: false, syncPortableIfPresent: false,
    }));
    expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  } else {
    await click(button(row, "直接运行安装程序"));
    expect(ipc.launchVerifiedInstaller).toHaveBeenCalledWith(client + "-desktop", client + "-desktop-2.9.0.exe", "a".repeat(64));
  }
  expect(dialog()).toBeNull();
});

test.each(clients.flatMap(client => [
  [client, "一键下载并安装", undefined],
  [client, "一键更新", "2.8.0"],
]))("%s %s uses the confirmed non-latest version after refreshing the catalog", async (client, action, installed) => {
  await openPicker(client, installed);
  await confirmVersion("2.9.0");
  const step = container.querySelector(".step-card");
  expect(step.textContent).toContain("目标 v2.9.0");
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(lifecycle.catalogTargets[client]).toMatchObject({
    id: client + "-desktop", version: "2.9.0", platform: "windows-x64", sha256: "a".repeat(64),
  });

  const fresh = manifest();
  fresh.apps.unshift(entry(client, "2.11.0", "f"));
  fresh.manifestSha256 = "d".repeat(64);
  fresh.rawCatalog = JSON.stringify({ apps: fresh.apps });
  ipc.fetchCatalogManifest.mockResolvedValue(fresh);
  await click(button(step, action));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    appId: client + "-desktop", version: "2.9.0", platform: "windows-x64",
    manifestSha256: fresh.manifestSha256, selectedSourceUrl: expect.stringContaining("/2.9.0/"),
  }));
  if (client === "codex") {
    expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      catalogVersion: "2.9.0", expectedSha256: "a".repeat(64), openStoreOnFallback: false,
    }));
    expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  } else {
    expect(ipc.launchVerifiedInstaller).toHaveBeenCalledExactlyOnceWith(
      client + "-desktop", client + "-desktop-2.9.0.exe", "a".repeat(64),
    );
  }
});

test("a catalog target follows the user into the sidebar without replacing the latest-version check", async () => {
  ipc.scanAllApps.mockResolvedValue(scan("antigravity", "2.8.0"));
  await open();
  await click(card("antigravity").querySelector('[aria-haspopup="dialog"]'));
  await confirmVersion("2.9.0");
  expect(card("antigravity").textContent).toContain("2.9.0");
  await act(async () => root.render(<Harness sidebar="antigravity" />));
  await click(button(container, "检查更新"));
  expect(lifecycle.clientUpdates.byClient.antigravity.remoteEntry.version).toBe("2.10.0");
  expect(container.querySelector(".client-hero-title-row").textContent).toContain("目标 v2.9.0");
  expect(container.querySelector(".sidebar-update-banner").textContent).toContain("v2.9.0");
  await click(button(container, "一键更新"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    appId: "antigravity-desktop", version: "2.9.0",
  }));
});

test.each(clients)("%s current and older releases cannot be targeted, but an older download still works", async client => {
  await openPicker(client, "2.10.0");
  const row = card(client);
  const current = row.querySelector('input[value="2.10.0"]');
  const older = row.querySelector('input[value="2.9.0"]');
  expect(current.disabled).toBe(true);
  expect(current.closest(".catalog-version").textContent).toContain("当前版本");
  expect(older.disabled).toBe(true);
  const olderRow = older.closest(".catalog-version");
  expect(olderRow.textContent).toContain("低于当前版本");
  await click(button(olderRow, "仅下载"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    appId: client + "-desktop", version: "2.9.0", platform: "windows-x64", exportToDownloads: true,
  }));
  expect(lifecycle.catalogTargets[client]).toBeFalsy();
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  expect(button(row, "安装已下载版本")).toBeUndefined();
  expect(button(row, "安装便携副本")).toBeUndefined();
  expect(button(row, "直接运行安装程序")).toBeUndefined();
});

test("one-click inspects the confirmed non-latest Codex cache entry before downloading or deploying", async () => {
  await openPicker("codex", "2.8.0");
  await confirmVersion("2.9.0");
  const selected = { sha256: "a".repeat(64), sizeBytes: 5000 };
  ipc.listCachedCatalogArtifacts.mockClear().mockImplementation(async digest => [
    digest === selected.sha256 ? {
      ...selected,
      codexStoreVersions: { installedPackageVersion: "26.1221.1234.0", cachedPackageVersion: "26.1221.1200.0" },
    } : selected,
  ]);
  await click(button(container.querySelector(".step-card"), "一键更新"));
  expect(ipc.listCachedCatalogArtifacts).toHaveBeenNthCalledWith(1, "b".repeat(64));
  expect(ipc.listCachedCatalogArtifacts).toHaveBeenNthCalledWith(2, selected.sha256);
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
});

test("a cached, mislabeled MSIX does not offer a portable update after startup", async () => {
  ipc.scanAllApps.mockResolvedValue(codexCopies());
  ipc.listCachedCatalogArtifacts.mockResolvedValue([{
    sha256: "b".repeat(64), sizeBytes: 5000,
    codexStoreVersions: { cachedAppVersion: "2.7.0", cachedPackageVersion: "26.1215.2850.0" },
  }]);
  await open();
  expect(lifecycle.clientUpdates.byClient.codex.status).toBe("version-mismatch");
  expect(card("codex").textContent).toContain("安装包与清单版本不符");
  expect(button(card("codex"), "下载并更新")).toBeUndefined();
  await act(async () => lifecycle.handleOneClickInstallClient("codex"));
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
});

test("a verified MSIX containing a different Electron release cannot be installed or pinned to either copy", async () => {
  await openPicker("codex", "2.8.0");
  const latest = lifecycle.fetchedCatalog.apps.find(app => app.id === "codex-desktop" && app.version === "2.10.0");
  ipc.downloadAndStageCatalogArtifact.mockResolvedValueOnce({
    ...latest, appId: latest.id, fileName: "Codex.msix", msixPackageVersion: "26.1222.1000.0",
    msixAppVersion: "2.8.1", verifiedPath: "staged", exportedPath: "downloaded",
  });
  await click(button(dialog(), "仅下载"));
  expect(lifecycle.clientUpdates.byClient.codex.status).toBe("version-mismatch");
  expect(dialog().textContent).toContain("版本不符，实际 v2.8.1");
  expect(dialog().textContent).toContain("本机 MSIX v26.1221.1234.0");
  for (const [channel, mode] of [["官方离线安装", "system"], ["便携安装", "portable"]]) {
    await click(button(dialog(), channel));
    expect(dialog().querySelector('input[value="2.10.0"]').disabled).toBe(true);
    expect(lifecycle.confirmCatalogTarget(latest, mode)).toBe(false);
  }
  await dismiss();
  expect(container.textContent).toContain("安装包与清单版本不符，请重新选择");
  expect(button(container, "一键更新")).toBeUndefined();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
});

test("the verified MSIX version takes precedence over a higher advertised app version", async () => {
  await openPicker("codex", "2.8.0");
  const latest = lifecycle.fetchedCatalog.apps.find(app => app.id === "codex-desktop" && app.version === "2.10.0");
  ipc.downloadAndStageCatalogArtifact.mockResolvedValueOnce({
    ...latest, appId: latest.id, fileName: "Codex.msix", msixPackageVersion: "26.1221.1200.0",
    verifiedPath: "staged", exportedPath: "downloaded",
  });
  await click(button(dialog(), "仅下载"));
  expect(dialog().querySelector('input[value="2.10.0"]').disabled).toBe(true);
  expect(button(dialog(), "安装已下载版本")).toBeUndefined();
  await act(async () => {
    expect(lifecycle.confirmCatalogTarget(latest, "system")).toBe(false);
    expect(lifecycle.confirmCatalogTarget(latest, "portable")).toBe(true);
  });
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
});

test("the compact Codex install action follows a confirmed mode change on the same version", async () => {
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  await open();
  const summary = card("codex");
  await click(summary.querySelector('[aria-haspopup="dialog"]'));
  await click(button(dialog(), "便携安装"));
  await click(button(dialog(), "设为目标版本"));
  expect(lifecycle.catalogTargets.codex.installMode).toBe("portable");
  await click(button(summary, "下载并安装"));
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    catalogVersion: "2.10.0", expectedSha256: "b".repeat(64),
  }));
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});

test.each(["missing", "replaced"])("a %s target in the one-click refresh never falls back to latest", async reason => {
  await openPicker("claude");
  await confirmVersion("2.9.0");
  const next = manifest();
  if (reason === "missing") next.apps.shift();
  else next.apps[0].sha256 = "f".repeat(64);
  next.rawCatalog = JSON.stringify({ apps: next.apps });
  next.manifestSha256 = "d".repeat(64);
  ipc.fetchCatalogManifest.mockResolvedValue(next);
  const step = container.querySelector(".step-card");
  await click(button(step, "一键下载并安装"));
  expect(lifecycle.catalogTargets.claude.invalid).toBe(true);
  expect(step.textContent).toContain("请重新选择");
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  await click(button(step, "版本选择"));
  await click(button(dialog(), "恢复最新"));
  expect(lifecycle.catalogTargets.claude).toBeFalsy();
  if (dialog()) await dismiss();
  await click(button(step, "一键下载并安装"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    appId: "claude-desktop", version: "2.10.0",
  }));
});

test("browsing, dismissing and downloading for another platform preserve the confirmed host target", async () => {
  const list = manifest();
  list.apps.push({ ...entry("claude", "5.0.0", "d"), platform: "windows-arm64" });
  list.rawCatalog = JSON.stringify({ apps: list.apps });
  ipc.fetchCatalogManifest.mockResolvedValue(list);
  await openPicker("claude");
  await confirmVersion("2.9.0");
  await click(button(container, "版本选择"));
  await click(dialog().querySelector('input[value="2.10.0"]'));
  await dismiss();
  expect(container.querySelector(".step-card").textContent).toContain("目标 v2.9.0");
  await click(button(container, "版本选择"));
  await click(dialog().querySelector('[aria-label="目标平台"]'));
  await click(dialog().querySelector('[role="option"][data-value="windows-arm64"]'));
  expect(button(dialog(), "设为目标版本")?.disabled ?? true).toBe(true);
  await click(button(dialog(), "下载安装包"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    appId: "claude-desktop", version: "5.0.0", platform: "windows-arm64",
  }));
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  await dismiss();
  await click(button(container, "一键下载并安装"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenLastCalledWith(expect.objectContaining({
    appId: "claude-desktop", version: "2.9.0", platform: "windows-x64",
  }));
});

test("picker leaves the first step intact, handles nested Escape and restores focus", async () => {
  await act(async () => root.render(<Harness step />));
  const step = container.querySelector(".step-card");
  const trigger = button(step, "版本选择");
  const primary = button(step, "一键下载并安装");
  expect(trigger.getAttribute("aria-haspopup")).toBe("dialog");
  trigger.focus();
  await click(trigger);
  expect(dialog().getAttribute("aria-modal")).toBe("true");
  expect(step.querySelector(".catalog-list-section")).toBeNull();
  expect(button(step, "一键下载并安装")).toBe(primary);
  expect(button(step, "版本选择")).toBe(trigger);
  expect(dialog().contains(document.activeElement)).toBe(true);
  const platform = dialog().querySelector('[aria-label="目标平台"]');
  await click(platform);
  await escape(platform);
  expect(platform.getAttribute("aria-expanded")).toBe("false");
  expect(dialog()).toBeTruthy();
  await escape(platform);
  expect(dialog()).toBeNull();
  expect(document.activeElement).toBe(trigger);
  await click(trigger);
  await click(dialog().parentElement);
  expect(dialog()).toBeNull();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
});

test("version selection survives switching clients but cannot follow a replaced file", async () => {
  await act(async () => root.render(<Harness step />));
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  await click(button(container, "版本选择"));
  await confirmVersion("2.9.0");
  await click(container.querySelector('[data-client-switch="codex"]'));
  await click(button(container, "版本选择"));
  expect(card("codex").querySelector("input:checked").value).toBe("2.10.0");
  expect(button(card("codex"), "官方离线安装").getAttribute("aria-pressed")).toBe("true");
  await dismiss();
  await click(container.querySelector('[data-client-switch="claude"]'));
  await click(button(container, "版本选择"));
  expect(card("claude").querySelector("input:checked").value).toBe("2.9.0");
  const next = manifest();
  next.apps[0].sha256 = "f".repeat(64);
  next.rawCatalog = JSON.stringify({ apps: next.apps });
  next.manifestSha256 = "d".repeat(64);
  ipc.fetchCatalogManifest.mockResolvedValue(next);
  await click(button(container, "刷新版本"));
  expect(card("claude").querySelector("input:checked")).toBeNull();
  expect(card("claude").textContent).toContain("请重新选择");
  expect(button(card("claude"), "下载并安装")).toBeUndefined();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
});

test("a cached latest-only snapshot refreshes on first open, never on startup", async () => {
  const source = buildDefaultDownloadSources(null)[0];
  const saved = manifest();
  saved.apps = saved.apps.filter(app => app.version === "2.10.0");
  saved.rawCatalog = JSON.stringify({ apps: saved.apps });
  saved.manifestSource = source.manifestUrl;
  saveCachedCatalogManifest(source.id, saved, source);
  await act(async () => root.render(<Harness step />));
  expect(lifecycle.catalogFromDisk).toBe(true);
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  await click(button(container, "版本选择"));
  expect(card("claude").querySelectorAll("input[type=radio]")).toHaveLength(2);
  await dismiss();
  await click(button(container, "版本选择"));
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledTimes(1);
});

test("the OpenAI MSIX node is direct while the selected GitHub route still proxies archives", async () => {
  const current = manifest();
  const url = "https://persistent.oaistatic.com/codex-app-prod/ChatGPT-x64.msix";
  current.apps[3].sources.push({ url, priority: 0, kind: "official", host: "persistent.oaistatic.com" });
  current.rawCatalog = JSON.stringify({ apps: current.apps });
  ipc.fetchCatalogManifest.mockResolvedValue(current);
  await open();
  const row = card("codex");
  expect(row.querySelector('[role="combobox"]').textContent).toContain("官方源");
  await click(button(row, "下载并安装"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(expect.objectContaining({
    selectedSourceUrl: url, mirrorPrefix: null, version: "2.10.0",
  }));
  await click(row.querySelector('[aria-haspopup="dialog"]'));
  await confirmVersion("2.9.0");
  expect(row.textContent).toContain("2.9.0");
  await click(button(row, "仅下载"));
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenLastCalledWith(expect.objectContaining({
    selectedSourceUrl: expect.stringContaining("/2.9.0/"), mirrorPrefix: "https://gh-proxy.com/",
  }));
});

test("cached or downloaded mismatched Codex MSIX offers explicit actual-version install while keeping auto-target blocked", async () => {
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "已安装便携版 v26.1215.22330" });
  const current = manifest();
  current.apps = [
    {
      ...entry("codex", "26.1215.71434", "b"),
    },
    {
      id: "claude-code-runtime",
      kind: "cli",
      platform: "windows-x64",
      version: "2.1.358",
      sha256: "e".repeat(64),
      sizeBytes: 127100000,
      installerKind: "cli-binary",
      actions: { store: false, portable: false, native: false },
      sources: [{ kind: "mirror", priority: 1, host: "github.com", url: "https://github.com/test/runtime/claude.zst" }],
    },
  ];
  current.rawCatalog = JSON.stringify({ apps: current.apps });
  ipc.fetchCatalogManifest.mockResolvedValue(current);
  ipc.listCachedCatalogArtifacts.mockResolvedValue([{
    sha256: "b".repeat(64),
    sizeBytes: 5000,
    codexStoreVersions: {
      cachedPackageVersion: "26.1215.2850.0",
      cachedAppVersion: "26.1215.22330",
    },
  }]);
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async params => {
    const app = current.apps.find(e => e.id === params.appId && e.version === params.version);
    return {
      ...app,
      appId: app.id,
      fileName: "codex-desktop-26.1215.2850.0-windows-x64.msix",
      msixPackageVersion: "26.1215.2850.0",
      msixAppVersion: "26.1215.22330",
      verifiedPath: app.sha256 + ".verified",
      exportedPath: "C:/Users/Administrator/Downloads/codex.msix",
      sourceUrl: params.selectedSourceUrl,
    };
  });

  await open();
  expect(lifecycle.clientUpdates.byClient.codex.status).toBe("version-mismatch");
  expect(container.textContent).toContain("Claude Code 桌面运行组件");
  expect(container.textContent).toContain("桌面内置组件");

  const codexCard = card("codex");
  expect(codexCard.textContent).toContain("包内实测 v26.1215.22330");
  const compactInstallBtn = button(codexCard, "按实测 v26.1215.22330 安装");
  expect(compactInstallBtn).toBeTruthy();
  await click(compactInstallBtn);
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledWith(expect.objectContaining({
    catalogVersion: "26.1215.22330",
    expectedSha256: "b".repeat(64),
  }));

  await click(codexCard.querySelector('[aria-haspopup="dialog"]'));
  expect(dialog().querySelector('input[value="26.1215.71434"]').disabled).toBe(true);
  expect(lifecycle.confirmCatalogTarget(current.apps[0], "system")).toBe(false);
  await click(button(dialog(), "便携安装"));
  const portableBtn = button(dialog(), "按实测 v26.1215.22330 便携安装");
  expect(portableBtn).toBeTruthy();
  await click(portableBtn);
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(expect.objectContaining({
    catalogVersion: "26.1215.22330",
    expectedSha256: "b".repeat(64),
  }));
});

test("a four-part compatibility label never replaces the application release in either catalog view", async () => {
  const appVersion = "26.1209.32027";
  const packageVersion = "26.1209.2770.0";
  const release = { ...entry("codex", packageVersion, "a"), appVersion, packageVersion, packageFormat: "msix" };
  ipc.fetchCatalogManifest.mockResolvedValue({ ...manifest(), apps: [release], rawCatalog: JSON.stringify({ apps: [release] }) });
  await open();
  const compact = card("codex");
  expect(compact.querySelector(".catalog-version-trigger").textContent).toBe("v" + appVersion);
  expect(compact.textContent).toContain("MSIX 包 v" + packageVersion);
  await click(compact.querySelector(".catalog-version-trigger"));
  const row = dialog().querySelector(".catalog-version");
  expect(row.querySelector(".catalog-version-number").textContent).toBe("v" + appVersion);
  expect(row.querySelector("input").value).toBe(packageVersion);
  expect(row.textContent).toContain("MSIX 包 v" + packageVersion);
  const details = dialog().querySelector("details.catalog-package-details");
  expect(details.textContent).toContain("SHA-256");
  expect(details.textContent).toContain(release.sha256);
  expect(details.textContent).toContain("x64");
  expect(details.textContent).toContain("签名");
});

test("a package-only MSIX row marks the payload unknown without authorizing automatic replacement", async () => {
  const packageVersion = "26.1222.1234.0";
  const release = { ...entry("codex", packageVersion, "a"), packageVersion, packageFormat: "msix" };
  ipc.fetchCatalogManifest.mockResolvedValue({ ...manifest(), apps: [release], rawCatalog: JSON.stringify({ apps: [release] }) });
  await openPicker("codex", "26.1209.32027");
  const row = dialog().querySelector(".catalog-version");
  expect(row.querySelector(".catalog-version-number").textContent).toBe("应用版本待核实");
  expect(row.textContent).toContain("MSIX 包 v" + packageVersion);
  expect(button(dialog(), "设为目标版本")).toBeUndefined();
  expect(button(dialog(), "下载并更新")).toBeUndefined();
});

test.each(["step", "sidebar"])("%s highlights the app release and separates each physical copy's package source", async layout => {
  const report = codexCopies(false);
  const [system, portable] = ["msix-store", "portable"].map(kind => report.codexInstallOptions.find(item => item.installKind === kind));
  report.clientVersions = [
    { ...system, app: "codex", channel: "store", appSource: "asar", evidence: "known",
      appVersion: "26.1209.32027", packageVersion: "26.1209.2770.0", architecture: "x64", packageFormat: "msix" },
    { ...portable, app: "codex", channel: "portable", appSource: "asar", evidence: "known",
      appVersion: "26.1201.41126", sourcePackageVersion: "26.1201.5006.0", architecture: "x64" },
  ];
  ipc.scanAllApps.mockResolvedValue(report);
  await act(async () => root.render(layout === "sidebar" ? <Harness sidebar="codex" /> : <Harness step />));
  if (layout === "step") await click(container.querySelector('[data-client-switch="codex"]'));
  const panel = container.querySelector(".client-version-details");
  expect(panel).toBeTruthy();
  expect(panel.querySelector("summary").textContent).toContain("MSIX 包 v26.1209.2770.0");
  expect(panel.querySelector("tr[aria-current=true]").textContent).toContain("v26.1209.32027");
  expect(panel.querySelectorAll("tbody tr")).toHaveLength(2);
  expect(panel.textContent).toContain("来源包 v26.1201.5006.0");
  expect(panel.textContent).not.toContain("C:/Store");
  expect(container.querySelector("[data-app-version]").textContent).toContain("v26.1209.32027");
});

test("missing asar release never displays a normalized package or inferred value as application version", async () => {
  const report = scan("codex", "26.1209.2770");
  report.clientVersions = [{ ...report.codex, app: "codex", track: "system", active: true,
    channel: "store", appVersion: null, appSource: "unknown", evidence: "packageOnly",
    packageVersion: "26.1209.2770.0", packageFormat: "msix" }];
  ipc.scanAllApps.mockResolvedValue(report);
  await act(async () => root.render(<Harness sidebar="codex" />));
  expect(container.querySelector("[data-app-version]").textContent).toContain("应用版本待核实");
  expect(container.querySelector(".client-version-details summary").textContent).toContain("MSIX 包 v26.1209.2770.0");
});

test("same-app Claude portable sync requires explicit confirmation of the physical source package", async () => {
  const local = scan("claude", "19.9903.1");
  const portable = { label: "便携副本", track: "store", installKind: "portable", installRoot: "C:/portable", appVersion: "19.9903.1", active: true };
  const store = { label: "微软商店版", track: "msix", installKind: "msix-store", installRoot: "C:/store", appVersion: "19.9903.1", active: false };
  Object.assign(local.claude, portable);
  local.claudeInstallOptions = [store, portable];
  local.claudeMsixAppVersion = store.appVersion;
  local.claudeMsixPackageVersion = "19.9903.3.0";
  local.claudeMsixInstallRoot = store.installRoot;
  local.clientVersions = [
    { ...store, app: "claude", channel: "store", packageVersion: "19.9903.3.0", appSource: "asar", evidence: "known" },
    { ...portable, app: "claude", channel: "portable", sourcePackageVersion: "19.9903.2.0", appSource: "asar", evidence: "known" },
  ];
  ipc.scanAllApps.mockResolvedValue(local);
  ipc.syncClaudePortableFromStore.mockResolvedValue("OK");
  await act(async () => root.render(<Harness step />));
  await click(button(container, "版本选择"));
  expect(button(container, "一键更新")).toBeUndefined();
  await click(button(dialog(), "核对安装包修订"));
  expect(ipc.syncClaudePortableFromStore).not.toHaveBeenCalled();
  expect(dialog().textContent).toContain("19.9903.2.0 → 19.9903.3.0");
  await click(button(dialog(), "确认同步修订"));
  expect(ipc.syncClaudePortableFromStore).toHaveBeenCalledExactlyOnceWith("19.9903.1", "C:/portable", "19.9903.3.0", true);
});

test("runtime refresh preserves custom and flavor URLs even when identical to the public endpoint", () => {
  const source = buildDefaultDownloadSources(null)[0];
  for (const kind of ["custom", "flavor"]) {
    expect(runtimeCatalogUrl({ ...source, kind })).toBe(source.manifestUrl);
  }
});

test.each(["version", "sha256", "packageVersion", "source"])(
  "disk summaries cannot rebind %s independently of the catalog bytes",
  field => {
    const source = buildDefaultDownloadSources(null)[0];
    const saved = manifest();
    const row = saved.apps[0];
    if (field === "version") row.version = "99.0.0";
    if (field === "sha256") row.sha256 = "f".repeat(64);
    if (field === "packageVersion") row.packageVersion = "99.0.0.0";
    if (field === "source") row.sources[0].url += "?changed=1";
    saveCachedCatalogManifest(source.id, saved, source, Date.now());
    expect(loadCachedCatalogManifest(source.id, source)).toBeNull();
  },
);
