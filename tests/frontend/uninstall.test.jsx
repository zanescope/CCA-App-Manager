import assert from "node:assert/strict";
import { test } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  DEFAULT_UNINSTALL_SELECTION,
  applyUninstallPreviewError,
  applyUninstallPreviewResult,
  beginUninstallPreview,
  canExecuteUninstall,
  clearUninstallPreview,
  createInitialUninstallState,
  setL4Confirmation,
} from "../../src/features/lifecycle/uninstallState.ts";
import { InstallationPage } from "../../src/features/lifecycle/InstallationPage";
import { ManagedUninstallSection } from "../../src/features/lifecycle/ManagedUninstallSection";

test("system installer records cannot enter the managed portable uninstall flow", () => {
  for (const os of ["windows", "linux"]) {
    const lifecycle = {
      scan: { os },
      managedInstalls: [
        { appId: "antigravity", installId: "native", installMethod: "native-installer", installRoot: "/opt/Antigravity" },
      ],
      selectedUninstallId: "native",
      uninstallSelection: DEFAULT_UNINSTALL_SELECTION,
    };
    const html = renderToStaticMarkup(<ManagedUninstallSection lifecycle={lifecycle} privacyMode />);
    assert.match(html, /卸载与清理/);
    assert.doesNotMatch(html, /预览卸载清单|确认卸载|native-installer/);
  }
});

test("macOS never sends native or bundle records to the managed recursive uninstaller", () => {
  const lifecycle = {
    scan: { os: "macos" },
    managedInstalls: [
      { appId: "codex", installId: "native", installMethod: "native-installer", installRoot: "/state/native" },
      { appId: "claude", installId: "legacy", installMethod: "portable-zip", installRoot: "/Applications/Claude.app" },
    ],
    selectedUninstallId: "native",
    uninstallSelection: DEFAULT_UNINSTALL_SELECTION,
  };
  const html = renderToStaticMarkup(<ManagedUninstallSection lifecycle={lifecycle} privacyMode />);
  assert.match(html, /废纸篓/);
  assert.doesNotMatch(html, /预览卸载清单|确认卸载|native-installer|portable-zip/);
});

function makePlan(installId, version, overrides = {}) {
  const effectiveSelection = overrides.effectiveSelection ?? {
    ...DEFAULT_UNINSTALL_SELECTION,
  };
  return {
    installId,
    appId: "codex",
    version,
    artifactSha256: `sha-${installId}-${version}`,
    installUpdatedAt: "2026-11-24T00:00:00Z",
    installMethod: "portable-zip",
    installRoot: `C:\\Apps\\${installId}`,
    items: overrides.items ?? [],
    preservedUserData: ["C:\\Users\\demo\\.codex"],
    pathEntriesToRemove: [],
    pathEntriesKeptShared: [],
    totalRemoveBytes: 1024,
    l4ConfirmationRequired: effectiveSelection.includeL4UserData,
    resumingInterruptedTx: false,
    effectiveSelection,
    planDigest: `digest-${installId}-${version}`,
    ...overrides,
  };
}

function makeControllerFromState(state, overrides = {}) {
  return {
    scan: { os: "windows", arch: "x86_64" },
    managedInstalls: [
      {
        installId: state.selectedInstallId ?? "app-a",
        appId: "codex",
        kind: "desktop",
        scope: "user",
        installMethod: "portable-zip",
        version: "1.4.0",
        artifactSha256: "sha-demo",
        installRoot: "C:\\Apps\\codex-a",
        ownedShortcuts: [],
        ownedPathEntries: [],
        installedAt: "2026-11-24T00:00:00Z",
        updatedAt: "2026-11-24T00:00:00Z",
      },
    ],
    scanning: false,
    busyAction: false,
    archivePath: "",
    setArchivePath: () => {},
    destRoot: "",
    setDestRoot: () => {},
    expectedSha256: "",
    setExpectedSha256: () => {},
    autoRelocalize: true,
    setAutoRelocalize: () => {},
    acceptUnverifiedUpgrade: false,
    setAcceptUnverifiedUpgrade: () => {},
    lastInstallResult: null,
    selectedUninstallId: state.selectedInstallId,
    uninstallSelection: state.selection,
    uninstallPlan: state.plan,
    uninstallPreviewError: state.previewError,
    uninstallPreviewLoading: state.loading,
    canConfirmUninstall: canExecuteUninstall(state, false),
    lastUninstallReport: null,
    refreshAll: async () => {},
    handleCodexPortableClone: async () => {},
    handleImportCodexArchive: async () => {},
    handlePreviewUninstall: async () => {},
    handleToggleL4Confirm: () => {},
    handleExecuteUninstall: async () => {},
    ...overrides,
  };
}

test("switching uninstall target invalidates old preview and resets L4 selection & confirmation", () => {
  let state = createInitialUninstallState();

  // Preview target A and turn on L4 + explicit L4 confirmation
  const reqA1 = beginUninstallPreview(state, "app-a");
  state = applyUninstallPreviewResult(reqA1.state, reqA1.requestSeq, makePlan("app-a", "1.0.0"));
  const l4Sel = {
    ...DEFAULT_UNINSTALL_SELECTION,
    includeL4UserData: true,
    confirmL4DataLoss: false,
  };
  const reqA2 = beginUninstallPreview(state, "app-a", l4Sel);
  // While loading new L4 preview for A, execute MUST be disabled!
  assert.equal(reqA2.state.plan, null);
  assert.equal(canExecuteUninstall(reqA2.state, false), false);

  state = applyUninstallPreviewResult(
    reqA2.state,
    reqA2.requestSeq,
    makePlan("app-a", "1.0.0", { effectiveSelection: l4Sel }),
  );
  assert.equal(canExecuteUninstall(state, false), false, "L4 without second confirm must stay disabled");
  state = setL4Confirmation(state, true);
  assert.equal(canExecuteUninstall(state, false), true);

  // Rapidly switch from A to B: old plan A MUST clear immediately and L4 flags MUST reset!
  const reqB = beginUninstallPreview(state, "app-b");
  assert.equal(reqB.state.selectedInstallId, "app-b");
  assert.equal(reqB.state.plan, null);
  assert.equal(reqB.state.selection.includeL4UserData, false);
  assert.equal(reqB.state.selection.confirmL4DataLoss, false);
  assert.equal(canExecuteUninstall(reqB.state, false), false);
});

test("out-of-order stale preview response from target A is discarded after switching to target B", () => {
  let state = createInitialUninstallState();

  // Start preview for A (seq 1)
  const reqA = beginUninstallPreview(state, "app-a");
  state = reqA.state;

  // Before A resolves, user switches to B (seq 2)
  const reqB = beginUninstallPreview(state, "app-b");
  state = reqB.state;

  // Stale response for A arrives AFTER B was requested -> MUST be discarded!
  const afterStaleA = applyUninstallPreviewResult(state, reqA.requestSeq, makePlan("app-a", "1.0.0"));
  assert.equal(afterStaleA.plan, null);
  assert.equal(afterStaleA.selectedInstallId, "app-b");
  assert.equal(canExecuteUninstall(afterStaleA, false), false);

  // Matching response for B arrives -> commits cleanly and enables execution for B only!
  const afterB = applyUninstallPreviewResult(afterStaleA, reqB.requestSeq, makePlan("app-b", "2.0.0"));
  assert.equal(afterB.plan?.installId, "app-b");
  assert.equal(afterB.plan?.planDigest, "digest-app-b-2.0.0");
  assert.equal(canExecuteUninstall(afterB, false), true);
});

test("a new managed uninstall preview never reuses L4 consent for the same installation", () => {
  const first = beginUninstallPreview(createInitialUninstallState(), "app-a");
  const l4 = { ...DEFAULT_UNINSTALL_SELECTION, includeL4UserData: true };
  const req = beginUninstallPreview(first.state, "app-a", l4);
  const loaded = applyUninstallPreviewResult(req.state, req.requestSeq,
    makePlan("app-a", "1", { effectiveSelection: l4 }));
  const confirmed = setL4Confirmation(loaded, true);
  assert.equal(canExecuteUninstall(confirmed, false), true);
  const next = beginUninstallPreview(confirmed, "app-a", { ...confirmed.selection, includeL3Caches: true });
  assert.equal(next.effectiveSelection.confirmL4DataLoss, false);
  assert.equal(setL4Confirmation(next.state, true).selection.confirmL4DataLoss, false);
  const changed = applyUninstallPreviewResult(next.state, next.requestSeq,
    makePlan("app-a", "2", { effectiveSelection: next.effectiveSelection, l4ConfirmationRequired: false }));
  assert.equal(canExecuteUninstall(changed, false), false);
  assert.equal(canExecuteUninstall(setL4Confirmation(changed, true), false), true);
});

test("Tab 2 renders persisted interrupted L4 plan on fresh default preview and keeps checkboxes visible on preview error", () => {

  // Scenario 1: Fresh Tab 2 clicks preview with DEFAULT selection -> backend returns interrupted L4 plan!
  let state = createInitialUninstallState();
  const req = beginUninstallPreview(state, "codex-a");
  assert.equal(req.effectiveSelection.includeL4UserData, false);

  const interruptedL4Plan = makePlan("codex-a", "1.4.0", {
    resumingInterruptedTx: true,
    l4ConfirmationRequired: true,
    effectiveSelection: {
      includeL2ToolState: true,
      includeL3Caches: true,
      includeL4UserData: true,
      confirmL4DataLoss: false,
    },
    items: [
      {
        tier: "l1-app-body",
        path: "C:\\Apps\\codex-a",
        description: "受管便携应用目录",
        bytes: 4096,
        willRemove: true,
      },
      {
        tier: "l4-user-data-and-chats",
        path: "C:\\Users\\demo\\.codex",
        description: "用户个人配置与历史聊天记录",
        bytes: 2048,
        willRemove: true,
      },
    ],
  });
  state = applyUninstallPreviewResult(req.state, req.requestSeq, interruptedL4Plan);

  // State synced to persisted interrupted tiers, with L4 confirmation UNCHECKED until user confirms!
  assert.equal(state.selection.includeL2ToolState, true);
  assert.equal(state.selection.includeL3Caches, true);
  assert.equal(state.selection.includeL4UserData, true);
  assert.equal(state.selection.confirmL4DataLoss, false);
  assert.equal(canExecuteUninstall(state, false), false);

  const htmlBeforeConfirm = renderToStaticMarkup(
    React.createElement(InstallationPage, {
      privacyMode: false,
      lifecycle: makeControllerFromState(state),
    }),
  );
  assert.equal(htmlBeforeConfirm.includes("检测到上次卸载在完成前中断"), true);
  assert.equal(htmlBeforeConfirm.includes("清理 L2 工具备份与事务状态"), true);
  assert.equal(htmlBeforeConfirm.includes("清理 L3 缓存目录"), true);
  assert.equal(htmlBeforeConfirm.includes("一并删除 L4 个人配置与聊天记录"), true);
  assert.equal(htmlBeforeConfirm.includes("我已确认：删除上述 L4 个人配置与历史聊天记录后无法恢复"), true);
  assert.equal(htmlBeforeConfirm.includes("继续完成上次卸载"), true);
  assert.match(htmlBeforeConfirm, /<button[^>]*disabled=""[^>]*>继续完成上次卸载<\/button>/);

  // User checks L4 second confirmation -> button becomes enabled!
  const confirmedState = setL4Confirmation(state, true);
  assert.equal(canExecuteUninstall(confirmedState, false), true);
  const htmlAfterConfirm = renderToStaticMarkup(
    React.createElement(InstallationPage, {
      privacyMode: false,
      lifecycle: makeControllerFromState(confirmedState),
    }),
  );
  assert.doesNotMatch(htmlAfterConfirm, /<button[^>]*disabled=""[^>]*>继续完成上次卸载<\/button>/);

  const finalization = applyUninstallPreviewResult(req.state, req.requestSeq, {
    ...interruptedL4Plan,
    filesAlreadyDeleted: true,
  });
  const finalizationHtml = renderToStaticMarkup(
    <InstallationPage privacyMode={false} lifecycle={makeControllerFromState(finalization)} />,
  );
  assert.match(finalizationHtml, /文件已删除，待完成后续步骤/);
  assert.doesNotMatch(finalizationHtml, /预计释放/);
  assert.equal(canExecuteUninstall(finalization, false), false);

  // Scenario 2: Preview error (e.g. L4 blocked by coexisting Store copy) MUST keep L2/L3/L4 controls visible!
  const reqErr = beginUninstallPreview(createInitialUninstallState(), "codex-a");
  const errState = applyUninstallPreviewError(
    reqErr.state,
    reqErr.requestSeq,
    "检测到待清理目录内包含另一处已安装的应用程序",
  );
  assert.equal(errState.plan, null);
  assert.equal(canExecuteUninstall(errState, false), false);

  const htmlOnError = renderToStaticMarkup(
    React.createElement(InstallationPage, {
      privacyMode: false,
      lifecycle: makeControllerFromState(errState),
    }),
  );
  assert.equal(htmlOnError.includes("卸载预览未通过"), true);
  assert.equal(htmlOnError.includes("检测到待清理目录内包含另一处已安装的应用程序"), true);
  assert.equal(htmlOnError.includes("清理 L2 工具备份与事务状态"), true);
  assert.equal(htmlOnError.includes("清理 L3 缓存目录"), true);
  assert.equal(htmlOnError.includes("一并删除 L4 个人配置与聊天记录"), true);
  assert.match(htmlOnError, /<button[^>]*disabled=""[^>]*>确认执行卸载<\/button>/);

  // Dismissing preview invalidates in-flight responses and clears selection
  const inFlight = beginUninstallPreview(createInitialUninstallState(), "codex-a");
  const dismissed = clearUninstallPreview(inFlight.state);
  assert.equal(dismissed.selectedInstallId, null);
  assert.equal(dismissed.loading, false);
  const afterStaleResolve = applyUninstallPreviewResult(
    dismissed,
    inFlight.requestSeq,
    makePlan("codex-a", "1.4.0"),
  );
  assert.equal(afterStaleResolve.plan, null);
  assert.equal(afterStaleResolve.selectedInstallId, null);
});
