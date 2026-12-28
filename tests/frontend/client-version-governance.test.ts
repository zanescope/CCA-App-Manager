import { describe, expect, test } from "vitest";
import frozen from "../fixtures/client_version_governance.json";
import * as updates from "../../src/features/lifecycle/clientUpdates";
import { installationKey } from "../../src/features/lifecycle/activeInstallation";
import type {
  AllAppsScanReport, CatalogArtifactSummary, CatalogDownloadResult, ClientVersionInfo,
} from "../../src/shared/ipc";

const store = frozen.samples[0];
const portable = frozen.samples[1];
const digest = "a".repeat(64);
const changed = "b".repeat(64);

function evidence(sample = store, patch = {}): ClientVersionInfo {
  const channel = sample.channel;
  const root = "C:/" + sample.app + "/" + channel;
  return {
    instanceId: "physical-" + channel, installRoot: root, installKind: channel === "store" ? "msix-store" : channel,
    track: channel === "store" ? sample.app === "codex" ? "system" : "msix" : channel,
    active: true, packageVersion: null, sourcePackageVersion: null, architecture: "x64",
    packageArchitecture: "x64", packageFormat: channel === "native" ? "exe" : "msix",
    appSource: "asar", packageSource: "appx", evidence: "known", inferredVersion: null,
    artifactSha256: null, ...sample, ...patch,
  } as ClientVersionInfo;
}

function scan(active = evidence(), ...other: ClientVersionInfo[]): AllAppsScanReport {
  const rows = [active, ...other];
  return {
    os: "windows", arch: "x86_64", codex: {}, claude: {}, antigravity: {},
    capabilities: [{ app: active.app, instanceId: active.instanceId, installRoot: active.installRoot, installKind: active.installKind }],
    [active.app]: { ...active, detected: true, appVersion: active.appVersion ?? "99.8.7" },
    [active.app + "InstallOptions"]: rows.map(row => ({ ...row, label: row.channel })),
    clientVersions: rows,
  } as unknown as AllAppsScanReport;
}

function catalog(patch: Partial<CatalogArtifactSummary> = {}): CatalogArtifactSummary {
  return {
    id: "codex-desktop", kind: "desktop", installerKind: "native-installer", platform: "windows-x64",
    version: frozen.codexTarget.packageVersion, ...frozen.codexTarget, packageFormat: "msix",
    sha256: digest, sizeBytes: 25, releaseNotesUrl: null, binaryName: null,
    actions: { portable: true, store: true, native: false }, sources: [], ...patch,
  };
}

const file = (item: CatalogArtifactSummary, patch = {}) => ({
  ...item, appId: item.id, exportedPath: "downloaded", fileName: "verified.msix",
  msixAppVersion: item.appVersion, msixPackageVersion: item.packageVersion, ...patch,
}) as CatalogDownloadResult;

describe("physical application and package decisions", () => {
  test("a macOS application upgrade may reset its bundle build counter", () => {
    const local = evidence(frozen.samples[4], {
      appVersion: "2.9.0", packageVersion: "599", packageFormat: "bundle", installKind: "macos-app",
      installRoot: "/Applications/Antigravity.app", appSource: "bundle", packageSource: "bundle",
    });
    const current = { ...scan(local), os: "macos" };
    const entry = catalog({
      id: "antigravity-desktop", platform: "macos-x64", packageFormat: "dmg", appVersion: "3.0.0",
      version: "3.0.0", packageVersion: "1", actions: { native: true, portable: false, store: false },
    });
    expect(updates.evaluateCatalogEntry(entry, current)?.decision).toMatchObject({
      kind: "upgrade", canAutoInstall: true, requiresDowngradeConsent: false,
    });
  });
  test.each(frozen.codexTransitions)("Codex $appVersion / $packageVersion → $decision", row => {
    const local = evidence(store, { ...row, evidence: row.appVersion ? "known" : "packageOnly" });
    const item = catalog();
    const detail = updates.evaluateCatalogEntry(item, scan(local), {}, file(item), "system")!;
    expect(detail.decision.kind).toBe(row.decision);
    expect(detail.decision.canAutoInstall).toBe(row.decision === "upgrade");
    expect(detail.decision.canReplace).toBe(["downgrade", "package-revision", "same"].includes(row.decision));
    expect(detail.decision.requiresDowngradeConsent).toBe(row.decision === "downgrade");
    expect(detail.decision.localAppVersion).toBe(row.appVersion);
    expect(detail.decision.localPackageVersion).toBe(row.packageVersion);
    expect(detail.decision.targetAppVersion).toBe(frozen.codexTarget.appVersion);
    expect(detail.decision.targetPackageVersion).toBe(frozen.codexTarget.packageVersion);
    if (row.decision !== "upgrade") expect(detail.status).not.toBe("update-available");
  });

  test("a repack is bound to the active native receipt, not just the same app name", () => {
    const local = evidence(frozen.samples[4], { artifactSha256: changed });
    const item = catalog({
      id: "antigravity-desktop", version: "2.40.0", appVersion: "2.40.0", packageVersion: undefined,
      packageFormat: "exe", actions: { portable: false, store: false, native: true },
    });
    const checked = updates.evaluateCatalogEntry(item, scan(local))!;
    expect(checked.decision).toMatchObject({ kind: "repack", canAutoInstall: false, canReplace: true });
    const updated = scan({ ...local, artifactSha256: digest });
    expect(updates.evaluateCatalogEntry(item, updated)?.decision.kind).toBe("same");
    expect(installationKey(scan(local), "antigravity")).not.toBe(installationKey(updated, "antigravity"));
  });

  test("a physical portable source never borrows the live Store version or an inactive sibling's digest", () => {
    const selected = evidence(portable, { track: "portable-" + digest });
    const sibling = evidence(portable, { active: false, installRoot: "C:/other", track: "portable-" + changed,
      instanceId: "sibling", appVersion: "55.0", sourcePackageVersion: "55.0.0.0", artifactSha256: digest });
    const system = evidence(store, { active: false, appVersion: "77.1", packageVersion: "77.1.0.0" });
    const installed = { ...scan(selected, sibling, system), codexMsixPackageVersion: "77.1.0.0" };
    expect(updates.clientVersionEvidence(installed, "codex")).toBe(selected);
    expect(updates.clientVersionEvidence(installed, "codex", sibling.track)).toBe(sibling);
    expect(updates.evaluateCatalogEntry(catalog(), installed, {}, undefined, "portable")?.decision).toMatchObject({
      kind: "upgrade", localAppVersion: portable.appVersion, sourcePackageVersion: portable.sourcePackageVersion,
    });
    expect(updates.evaluateCatalogEntry(catalog(), installed, {}, undefined, "system")?.decision.localAppVersion).toBe("77.1");
    installed.clientVersions = [sibling, system];
    expect(updates.clientVersionEvidence(installed, "codex")).toBeUndefined();
    expect(updates.evaluateCatalogEntry(catalog(), installed, {}, undefined, "portable")?.decision.kind).toBe("unknown");
  });

  test.each(["inferred", "unknown", "conflict"])("untrusted local evidence %s cannot authorize an install", state => {
    const local = scan(evidence(store, { evidence: state, appVersion: null, inferredVersion: "1.0" }));
    const detail = updates.evaluateCatalogEntry(catalog(), local)!;
    expect(detail.decision.kind).toBe(state === "conflict" ? "conflict" : "unknown");
    expect(detail.decision.canAutoInstall).toBe(false);
    expect(detail.decision.canReplace).toBe(false);
    expect(detail.decision.localAppVersion).toBeNull();
  });

  test("a package-only legacy label can be downloaded and reclassified from the matching inspection", () => {
    const item = catalog({ packageVersion: undefined, appVersion: undefined, packageFormat: undefined });
    const local = scan(evidence(store, frozen.codexTransitions[0]));
    expect(updates.evaluateCatalogEntry(item, local)?.decision.kind).toBe("unknown");
    expect(updates.catalogVersions(item)).toMatchObject({ appVersion: null, packageVersion: item.version, label: item.version });
    const download = file(item, { msixPackageVersion: item.version, msixAppVersion: frozen.codexTarget.appVersion });
    expect(updates.evaluateCatalogEntry(item, local, {}, download)?.decision.kind).toBe("upgrade");
    expect(updates.catalogVersions(item, undefined, { ...download, sha256: changed }).appVersion).toBeNull();
  });

  test("a matching package number cannot conceal an application mismatch", () => {
    const item = catalog();
    const local = scan(evidence(store, frozen.codexTransitions[0]));
    const wrong = file(item, { msixAppVersion: "26.1201.41126" });
    expect(updates.catalogVersions(item, undefined, wrong).mismatch).toBe(wrong.msixAppVersion);
    expect(updates.evaluateCatalogEntry(item, local, {}, wrong)?.decision).toMatchObject({
      kind: "mismatch", canAutoInstall: false, canReplace: false,
    });
  });

  test("a newer release at the same Store package identity is not a deployable package", () => {
    const item = catalog();
    const local = scan(evidence(store, { appVersion: "26.1208.32027" }));
    const result = updates.evaluateCatalogEntry(item, local, {}, file(item))!;
    expect(result.decision).toMatchObject({ kind: "conflict", canAutoInstall: false, canReplace: false });
    expect(result.status).not.toBe("update-available");
  });

  test("legacy release labels allow inspection, but one missing measured axis is not enough to deploy", () => {
    const entry = catalog({ version: store.appVersion, appVersion: undefined, packageVersion: undefined, packageFormat: undefined });
    const local = scan(evidence(store, frozen.codexTransitions[0]));
    expect(updates.evaluateCatalogEntry(entry, local)?.status).toBe("update-available");
    const partial = file(entry, { msixPackageVersion: store.packageVersion });
    expect(updates.evaluateCatalogEntry(entry, local, {}, partial)?.decision.kind).toBe("unknown");
    const full = { ...partial, msixAppVersion: store.appVersion };
    expect(updates.evaluateCatalogEntry(entry, local, {}, full)?.decision.kind).toBe("upgrade");
  });

  test("Claude portable follows its own Store source, never the website installer", () => {
    const local = evidence(frozen.samples[3]);
    const system = evidence(frozen.samples[2], { active: false, packageVersion: "18.35363.2.1" });
    const info = updates.evaluateAllClientUpdates(scan(local, system), null, "windows-x64").byClient.claude;
    expect(info.decision).toMatchObject({
      kind: "package-revision", canAutoInstall: false, sourcePackageVersion: "18.35363.2.0",
      targetPackageVersion: "18.35363.2.1", sourceAppVersion: "18.35363.2",
    });
    expect(info.remoteEntry).toBeNull();
  });

  test("a fresh label on the exact installed bytes cannot become a new automatic update", () => {
    const local = scan(evidence(portable, { artifactSha256: digest }));
    const choice = updates.evaluateCatalogEntry(catalog(), local, {}, undefined, "portable")!;
    expect(choice.decision.canAutoInstall).toBe(false);
    expect(choice.status).not.toBe("update-available");
    expect(updates.evaluateAllClientUpdates(local, { apps: [catalog()] }, "windows-x64").availableCount).toBe(0);
  });

  test("manual actual-version recovery cannot lower a portable source package or rely on an unknown application", () => {
    const item = catalog({ version: "26.1210.11111", appVersion: undefined, packageVersion: undefined });
    const inspected = file(item, { msixAppVersion: store.appVersion, msixPackageVersion: store.packageVersion });
    const newerSource = scan(evidence(portable, { sourcePackageVersion: "26.1212.8907.0" }));
    expect(updates.verifiedActualCodexInstall(item, newerSource, "portable", undefined, inspected)).toBeNull();
    const unverified = scan(evidence(store, { evidence: "unknown", appVersion: null, packageVersion: "26.1201.5000.0" }));
    expect(updates.verifiedActualCodexInstall(item, unverified, "system", undefined, inspected)).toBeNull();
  });

  test("a mismatching root cannot donate evidence to a same-version target", () => {
    const local = scan(evidence());
    local.clientVersions = [evidence(store, { installRoot: "C:/other" })];
    expect(updates.clientVersionEvidence(local, "codex")).toBeUndefined();
    expect(updates.evaluateCatalogEntry(catalog(), local)?.decision.kind).toBe("unknown");
    local.clientVersions = [evidence(store, { instanceId: "swapped" })];
    expect(updates.clientVersionEvidence(local, "codex")).toBeUndefined();
  });

  test("a local package identity is independent from a four-part native application release", () => {
    const local = scan(evidence(frozen.samples[4], { appVersion: "2.4.0.1", packageFormat: "bundle", packageVersion: "41" }));
    const entry = catalog({
      id: "antigravity-desktop", installerKind: "native-installer", appVersion: "2.4.0.1", packageVersion: "42",
      version: "2.4.0.1", packageFormat: "bundle", actions: { native: true, store: false, portable: false },
    });
    expect(updates.evaluateCatalogEntry(entry, local)?.decision.kind).toBe("package-revision");
  });
});
