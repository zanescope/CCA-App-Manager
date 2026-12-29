import assert from "node:assert/strict";
import { test } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  applyDeepCleanPreviewError,
  applyDeepCleanPreviewResult,
  beginDeepCleanPreview,
  canExecuteDeepClean,
  clearDeepCleanPreview,
  createInitialDeepCleanState,
  defaultDeepCleanSelection,
  defaultSelectedL1Targets,
  deepCleanReportTitle,
  discoverClientBodies,
  selectionForPreset,
  activeDeepCleanPreset,
  portableBodyGroupId,
  switchDeepCleanApp,
  updateDeepCleanSelection,
} from "../../src/features/lifecycle/deepCleanState.ts";
import { DeepCleanSection } from "../../src/features/lifecycle/DeepCleanSection";

function makePlan(app, overrides = {}) {
  const selection = overrides.effectiveSelection ?? defaultDeepCleanSelection("clean-traces-only");
  return {
    app,
    mode: selection.mode,
    effectiveSelection: selection,
    installedDetected: true,
    runningProcesses: [],
    items: [
      {
        id: "dc-claude-1",
        category: "l3-caches-and-vm",
        kind: "directory",
        target: "C:\\Users\\demo\\AppData\\Roaming\\Claude\\vm_bundles",
        label: "AppData\\Claude / vm_bundles",
        detail: "Cowork 本地 Linux 虚拟机镜像",
        bytes: 4 * 1024 * 1024 * 1024,
        willRemove: true,
      },
      {
        id: "dc-claude-2",
        category: "l3-session-and-traces",
        kind: "json-account-scrub",
        target: "C:\\Users\\demo\\.claude.json",
        label: "~/.claude.json 登录字段窄范围清理（保留 MCP 与项目配置）",
        detail: "仅移除顶层字段：oauthAccount、accountUuid；先创建 SHA-256 备份",
        bytes: 0,
        willRemove: true,
      },
      {
        id: "dc-claude-3",
        category: "l4-user-data",
        kind: "directory",
        target: "C:\\Users\\demo\\.claude",
        label: "~/.claude 完整目录",
        detail: "默认保全",
        bytes: 12 * 1024 * 1024,
        willRemove: selection.includeL4UserData,
      },
    ],
    protectedItems: [
      {
        label: "CCA-App-Manager 本工具配置与接口凭据库",
        detail: "org.cca-app-manager.* 永久受保护",
        present: true,
      },
      {
        label: "Claude Desktop MCP 配置（claude_desktop_config.json）",
        detail: "完整保留桌面端 MCP 服务器配置",
        present: true,
      },
    ],
    advisories: [
      "检测到 Windows 后台服务 CoworkVMService（已注册）。",
      "清理边界说明：不会修改浏览器 claude.ai 站点数据或系统 TPM 硬件密钥。",
    ],
    totalDiscoveredBytes: 4 * 1024 * 1024 * 1024 + 12 * 1024 * 1024,
    totalRemoveBytes: 4 * 1024 * 1024 * 1024,
    removeItemCount: 2,
    l4ConfirmationRequired: selection.includeL4UserData,
    planDigest: "a1b2c3d4e5f60000111122223333444455556666777788889999aaaabbbbcccc",
    ...overrides,
  };
}

function makeLifecycle(state, extra = {}) {
  return {
    scan: {
      os: "windows",
      arch: "x86_64",
      codex: { detected: true },
      claude: { detected: true },
      antigravity: { detected: true },
    },
    busyAction: false,
    deepCleanApp: state.selectedApp,
    deepCleanSelection: state.selection,
    deepCleanPlan: state.plan,
    deepCleanPreviewError: state.previewError,
    deepCleanPreviewLoading: state.loading,
    canConfirmDeepClean: canExecuteDeepClean(state, false),
    lastDeepCleanReport: null,
    handleSelectDeepCleanApp: () => {},
    handleUpdateDeepCleanSelection: () => {},
    handleCloseDeepCleanPreview: () => {},
    handlePreviewDeepClean: async () => {},
    handleExecuteDeepClean: async () => {},
    ...extra,
  };
}

test("macOS excludes Keychain, Windows rules and shared data from the Trash preset", () => {
  for (const name of ["uninstall", "relogin", "full-traces", "slim"]) {
    const preset = selectionForPreset(name, [], true);
    assert.equal(activeDeepCleanPreset(preset, true), name);
    assert.equal(preset.includeL3Credentials, false);
    assert.equal(preset.includeL3RegistryAndShortcuts, false);
    assert.equal(preset.includeL2ToolState, false);
    if (name === "uninstall") {
      assert.deepEqual(preset.selectedL1Targets, []);
      assert.equal(preset.includeL3CachesAndVm, false);
      assert.equal(preset.includeL3SessionAndTraces, false);
    }
  }
});

test("macOS Claude Trash selection uses each validated preview identity and hides paths in privacy mode", () => {
  const scan = { os: "macos", claude: { detected: true, installKind: "macos-app", installRoot: "/Applications/Claude.app", appVersion: "1.2.3" } };
  const selection = { ...selectionForPreset("uninstall", [], true), selectedL1Targets: ["macos:user"] };
  const plan = makePlan("claude", {
    effectiveSelection: selection, removeItemCount: 1, totalRemoveBytes: 0, advisories: [], protectedItems: [],
    items: ["system", "user"].map((id, i) => ({
      id, category: "l1-app-body", kind: "directory", target: i ? "/Users/private-user/Applications/Claude.app" : scan.claude.installRoot,
      label: i ? "个人应用程序 · Claude.app" : "系统应用程序 · Claude.app", detail: "仅移到废纸篓",
      bytes: 30, willRemove: !!i, bodyGroup: "macos:" + id,
    })),
  });
  const bodies = discoverClientBodies("claude", scan, [], false, plan);
  assert.deepEqual(bodies.map((b) => [b.groupId, b.isActive]), [["macos:system", true], ["macos:user", false]]);
  assert.deepEqual(discoverClientBodies("claude", scan), []);
  const state = { ...createInitialDeepCleanState("claude"), selection, plan };
  assert.equal(canExecuteDeepClean(state, false), true);
  const html = renderToStaticMarkup(<DeepCleanSection privacyMode lifecycle={makeLifecycle(state, { scan })} />);
  assert.match(html, /系统应用程序 · Claude.app/);
  assert.match(html, /个人应用程序 · Claude.app/);
  assert.match(html, /确认移到废纸篓/);
  assert.match(html, /不读取或删除钥匙串/);
  assert.doesNotMatch(html, /private-user|微软商店|注册表|系统凭据|登录态与凭据/);
  assert.equal(canExecuteDeepClean({ ...state, plan: { ...plan, blockingReasons: ["重新扫描"] } }, false), false);
});

test("deepCleanState enforces mode presets, stale-reply discarding, process block, and L4 confirmation", () => {
  let state = createInitialDeepCleanState("claude", "clean-traces-only");
  assert.equal(state.selection.includeL1AppBody, false);
  assert.equal(state.selection.includeL3CachesAndVm, true);
  assert.equal(canExecuteDeepClean(state, false), false);

  // Switch to uninstall-and-clean enables L1 by default
  state = updateDeepCleanSelection(state, selectionForPreset("uninstall", []));
  assert.equal(state.selection.includeL1AppBody, true);
  assert.equal(state.plan, null);

  // Start preview req1 for claude, then switch to codex before req1 returns -> stale req1 MUST be discarded!
  const req1 = beginDeepCleanPreview(state, "claude");
  const switched = switchDeepCleanApp(req1.state, "codex");
  const afterStale = applyDeepCleanPreviewResult(
    switched,
    req1.requestSeq,
    makePlan("claude", { effectiveSelection: req1.effectiveSelection }),
  );
  assert.equal(afterStale.plan, null);
  assert.equal(afterStale.selectedApp, "codex");

  // Running processes MUST block execution even with a matching plan!
  const req2 = beginDeepCleanPreview(switched, "claude", defaultDeepCleanSelection("clean-traces-only"));
  const blockedByProc = applyDeepCleanPreviewResult(
    req2.state,
    req2.requestSeq,
    makePlan("claude", { runningProcesses: ["Claude.exe", "cowork-svc.exe"] }),
  );
  assert.equal(canExecuteDeepClean(blockedByProc, false), false);

  // Stopped processes + L4 unchecked -> executable immediately!
  const readyClean = applyDeepCleanPreviewResult(
    req2.state,
    req2.requestSeq,
    makePlan("claude", { runningProcesses: [] }),
  );
  assert.equal(canExecuteDeepClean(readyClean, false), true);

  // Toggling any cleanup tier invalidates existing plan until re-previewed
  const dirtySel = updateDeepCleanSelection(readyClean, { includeL4UserData: true });
  assert.equal(dirtySel.plan, null);
  assert.equal(canExecuteDeepClean(dirtySel, false), false);

  // Fresh L4 preview requires explicit confirmL4DataLoss before execute becomes enabled
  const reqL4 = beginDeepCleanPreview(dirtySel, "claude", dirtySel.selection);
  const loadedL4 = applyDeepCleanPreviewResult(
    reqL4.state,
    reqL4.requestSeq,
    makePlan("claude", { effectiveSelection: reqL4.effectiveSelection }),
  );
  assert.equal(loadedL4.selection.confirmL4DataLoss, false);
  assert.equal(canExecuteDeepClean(loadedL4, false), false);

  // Checking confirmL4DataLoss keeps plan valid and unlocks execution
  const confirmedL4 = updateDeepCleanSelection(loadedL4, { confirmL4DataLoss: true });
  assert.ok(confirmedL4.plan);
  assert.equal(canExecuteDeepClean(confirmedL4, false), true);

  // Error & clear helpers
  const reqErr = beginDeepCleanPreview(confirmedL4, "claude");
  const errored = applyDeepCleanPreviewError(reqErr.state, reqErr.requestSeq, "模拟扫描错误");
  assert.equal(errored.previewError, "模拟扫描错误");
  assert.equal(clearDeepCleanPreview(errored).previewError, null);
});

test("deep clean masks both removal and protected item descriptions", () => {
  const initial = createInitialDeepCleanState("claude", "clean-traces-only");
  const req = beginDeepCleanPreview(initial, "claude");
  const plan = makePlan("claude");
  plan.items[0].detail = "清理 /Users/private-removal/tmp";
  plan.protectedItems[0].detail = "保护 https://private-protected.example/shared";
  const loaded = applyDeepCleanPreviewResult(req.state, req.requestSeq, plan);
  const view = privacyMode => renderToStaticMarkup(<DeepCleanSection privacyMode={privacyMode} lifecycle={makeLifecycle(loaded)} />);
  const plain = view(false);
  assert.match(plain, /private-removal/);
  assert.match(plain, /private-protected/);
  assert.doesNotMatch(view(true), /private-removal|private-protected/);
});

test("DeepCleanSection renders dual modes, protected summary, json scrub badge, and masks paths in privacy mode", () => {
  const initial = createInitialDeepCleanState("claude", "clean-traces-only");
  const req = beginDeepCleanPreview(initial, "claude");
  const loaded = applyDeepCleanPreviewResult(req.state, req.requestSeq, makePlan("claude"));

  const html = renderToStaticMarkup(
    React.createElement(DeepCleanSection, {
      privacyMode: false,
      lifecycle: makeLifecycle(loaded, {
        lastDeepCleanReport: {
          app: "claude",
          mode: "clean-traces-only",
          txId: "deep-clean-001",
          removedItems: ["scrub:C:\\Users\\demo\\.claude.json (oauthAccount)"],
          launchedUninstallers: [],
          failedItems: [],
          preservedL4Count: 2,
          freedBytes: 4 * 1024 * 1024 * 1024,
          backupDir: "C:\\Users\\demo\\AppData\\Local\\CCA-App-Manager\\deep-clean-recovery\\deep-clean-001",
        },
      }),
    }),
  );

  assert.equal(html.includes("仅清缓存"), true);
  assert.equal(html.includes("重置登录"), true);
  assert.equal(html.includes("清理残留"), true);
  assert.equal(html.includes("彻底卸载"), true);
  // Scope checkboxes are directly unfolded (not hidden behind <details>)
  assert.equal(html.includes("<details"), false);
  assert.equal(html.includes("缓存、日志与更新包"), true);
  assert.equal(html.includes("同时删除个人配置、MCP 与聊天记录"), true);
  assert.equal(html.includes("本次保留不删"), true);
  assert.equal(html.includes("CCA-App-Manager 本工具配置与接口凭据库"), true);
  assert.equal(html.includes("清理登录态"), true);
  assert.equal(html.includes("CoworkVMService"), true);
  assert.equal(html.includes("恢复备份目录"), true);
  assert.doesNotMatch(html, /<button[^>]*disabled=""[^>]*>确认清理<\/button>/);

  // Unified per-body picker replaces the duplicate bottom portable uninstall block:
  // normal clean mode hides bottom block, while uninstall mode lists detected bodies per client with selective checkboxes!
  const managedCodex = [
    {
      installId: "codex-portable-1",
      appId: "codex",
      kind: "desktop",
      scope: "user",
      installMethod: "portable-zip",
      version: "26.1209.41427",
      artifactSha256: "a".repeat(64),
      installRoot: "\\\\?\\C:\\Users\\demo\\AppData\\Local\\CCA-App-Manager\\Apps\\codex",
      ownedShortcuts: [],
      ownedPathEntries: [],
      installedAt: "2026-12-13T00:00:00Z",
      updatedAt: "2026-12-13T00:00:00Z",
    },
  ];
  const claudeWithCodexPortable = renderToStaticMarkup(
    React.createElement(DeepCleanSection, {
      privacyMode: false,
      lifecycle: makeLifecycle(initial, { managedInstalls: managedCodex }),
    }),
  );
  assert.equal(claudeWithCodexPortable.includes("便携副本卸载"), false);
  assert.equal(claudeWithCodexPortable.includes("26.1209.41427"), false);

  const codexUninstall = createInitialDeepCleanState("codex", "uninstall-and-clean");
  const codexWithPortable = renderToStaticMarkup(
    React.createElement(DeepCleanSection, {
      privacyMode: false,
      lifecycle: makeLifecycle(codexUninstall, {
        managedInstalls: managedCodex,
        scan: {
          os: "windows",
          arch: "x86_64",
          codex: { detected: true, installKind: "portable", installRoot: "C:\\Users\\demo\\AppData\\Local\\CCA-App-Manager\\Apps\\codex", appVersion: "26.1209.41427" },
          codexMsixInstallRoot: "C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.1209.5187.0_x64__2p2nqsd0c76g0",
          codexMsixPackageVersion: "26.1209.5187.0",
          claude: { detected: false, installKind: "not-found" },
          antigravity: { detected: false, installKind: "not-found" },
        },
      }),
    }),
  );
  assert.equal(codexWithPortable.includes("选择要卸载的本体"), true);
  assert.equal(codexWithPortable.includes("微软商店版"), true);
  assert.equal(codexWithPortable.includes("便携副本"), true);
  assert.equal(codexWithPortable.includes("26.1209.41427"), true);
  // Verbatim \\?\ prefix stripped from chip title attribute
  assert.equal(codexWithPortable.includes("\\\\?\\"), false);
  assert.equal(codexWithPortable.includes("便携副本卸载"), false);

  // Privacy mode must mask concrete user paths & backupDir!
  const maskedHtml = renderToStaticMarkup(
    React.createElement(DeepCleanSection, {
      privacyMode: true,
      lifecycle: makeLifecycle(loaded, {
        lastDeepCleanReport: {
          app: "claude",
          mode: "clean-traces-only",
          txId: "deep-clean-001",
          removedItems: [],
          launchedUninstallers: [],
          failedItems: [],
          preservedL4Count: 1,
          freedBytes: 1024,
          backupDir: "C:\\Users\\secretuser\\AppData\\Local\\CCA\\deep-clean-recovery\\deep-clean-001",
        },
      }),
    }),
  );
  assert.equal(maskedHtml.includes("secretuser"), false);
  assert.equal(maskedHtml.includes("C:\\Users\\demo"), false);
});

test("Antigravity active system and user copies remain distinct on Windows and Linux", () => {
  for (const [os, system, user] of [
    ["windows", "C:/Program Files/Antigravity", "C:/Users/DEMO/Programs/Antigravity"],
    ["linux", "/opt/Antigravity", "/home/DEMO/.local/opt/Antigravity"],
  ]) {
    const scan = {
      os,
      antigravity: { detected: true, installRoot: system, appVersion: "2.42",
        installKind: os === "windows" ? "windows-system" : "linux-portable" },
      antigravityInstallOptions: [
        { installRoot: user, label: "用户版", appVersion: "2.42", active: false },
        { installRoot: system, label: "系统版", appVersion: "2.42", active: true },
      ],
    };
    const bodies = discoverClientBodies("antigravity", scan, [], true);
    assert.equal(bodies.length, 2);
    assert.ok(bodies.every(b => b.groupId !== "official" && !b.label.includes("DEMO")));
    assert.equal(defaultSelectedL1Targets(bodies, "all-desktop").length, 2);
    assert.deepEqual(defaultSelectedL1Targets(bodies, "active-only"),
      [`native:${os === "windows" ? system.toLowerCase() : system}`]);
    assert.equal(bodies.find(b => !b.isActive).path, user);
  }
});

test("discoverClientBodies and defaultSelectedL1Targets pick active body for toggle and all desktop bodies excluding CLI for full uninstall", () => {
  const scan = {
    os: "windows",
    arch: "x86_64",
    claude: {
      detected: true,
      installKind: "official-installer",
      installRoot: "C:\\Users\\demo\\AppData\\Local\\AnthropicClaude\\app-19.9903.1",
      appVersion: "19.9903.1",
      cliDetected: true,
    },
    claudeInstallOptions: [
      {
        track: "official",
        installKind: "official-installer",
        label: "官网安装版",
        installRoot: "C:\\Users\\demo\\AppData\\Local\\AnthropicClaude\\app-19.9903.1",
        appVersion: "19.9903.1",
        active: true,
      },
      {
        track: "store",
        installKind: "portable",
        label: "微软商店版",
        installRoot: "C:\\Users\\demo\\.claude\\portable-app",
        appVersion: "19.9903.1",
        active: false,
      },
    ],
    claudeMsixInstallRoot: "C:\\Program Files\\WindowsApps\\Claude_19.9903.1.0_x64__pzs8sxrjxfjjc",
    claudeMsixPackageVersion: "19.9903.1",
    codex: { detected: false, installKind: "not-found" },
    antigravity: { detected: false, installKind: "not-found" },
  };
  const managed = [
    {
      installId: "claude-portable-1",
      appId: "claude",
      installMethod: "portable-zip",
      version: "19.9903.1",
      installRoot: "\\\\?\\C:\\Users\\demo\\.claude\\portable-app",
    },
  ];
  const bodies = discoverClientBodies("claude", scan, managed);
  assert.deepEqual(
    bodies.map((b) => b.groupId),
    ["official", "store-msix", portableBodyGroupId("C:\\Users\\demo\\.claude\\portable-app"), "cli"],
  );
  // Toggle 卸载应用本体 defaults ONLY to currently active version (official)
  assert.deepEqual(defaultSelectedL1Targets(bodies, "active-only"), ["official"]);
  // 彻底卸载 preset selects all desktop bodies while keeping Claude Code CLI unchecked by default
  assert.deepEqual(defaultSelectedL1Targets(bodies, "all-desktop"), [
    "official",
    portableBodyGroupId("C:\\Users\\demo\\.claude\\portable-app"),
    "store-msix",
  ]);
});

test("all clients select the scanned portable copy even when it is not the first managed copy", () => {
  for (const appId of ["antigravity", "codex", "claude"]) {
    const managed = ["old-copy", "active-copy", "ACTIVE-COPY/"].map((dir) => ({
      appId, installMethod: "portable-zip", installRoot: "C:/Apps/" + dir, version: "1.0",
    }));
    const info = {
      detected: true, installKind: "portable", installRoot: "C:/Apps/active-copy", appVersion: "2.0",
    };
    const scan = { [appId]: info };
    const bodies = discoverClientBodies(appId, scan, managed);
    assert.equal(bodies.length, 2);
    assert.equal(bodies[1].version, "2.0");
    assert.deepEqual(defaultSelectedL1Targets(bodies, "active-only"), ["portable:c:/apps/active-copy"]);
    assert.deepEqual(defaultSelectedL1Targets(discoverClientBodies(appId, null, managed), "active-only"), []);
    assert.deepEqual(defaultSelectedL1Targets(discoverClientBodies(appId, scan), "active-only"),
      ["portable:c:/apps/active-copy"]);

    const state = createInitialDeepCleanState(appId, "uninstall-and-clean");
    const html = renderToStaticMarkup(
      <DeepCleanSection privacyMode={true} lifecycle={makeLifecycle(state, { scan, managedInstalls: managed })} />,
    );
    assert.doesNotMatch(html, /old-copy|active-copy/i);
    assert.match(html, /便携副本 2/);
  }
});

test("presets round-trip through the tier selector and never retain L4 consent", () => {
  const bodies = [{ groupId: "official", isActive: true }, { groupId: "cli", isCli: true }];
  for (const preset of ["slim", "relogin", "full-traces", "uninstall"]) {
    const selection = selectionForPreset(preset, bodies);
    assert.equal(activeDeepCleanPreset(selection), preset);
    assert.equal(selection.includeL4UserData, false);
    assert.equal(selection.confirmL4DataLoss, false);
    assert.deepEqual(selection.selectedL1Targets, preset === "uninstall" ? ["official"] : undefined);
    assert.equal(activeDeepCleanPreset({ ...selection, includeL4UserData: true }), undefined);
  }
});

test("uninstall presets never silently select an undiscovered desktop or a CLI", () => {
  assert.equal(portableBodyGroupId("C:/Users/Éric/APP"), "portable:c:/users/Éric/app");
  const cli = [{ groupId: "cli", isCli: true, isActive: false }];
  for (const scope of ["active-only", "all-desktop"]) {
    assert.deepEqual(defaultSelectedL1Targets([], scope), []);
    assert.deepEqual(defaultSelectedL1Targets(cli, scope), []);
  }
  const initial = createInitialDeepCleanState("claude", "uninstall-and-clean");
  const request = beginDeepCleanPreview(initial);
  assert.deepEqual(request.effectiveSelection.selectedL1Targets, []);
  const plan = makePlan("claude", { effectiveSelection: request.effectiveSelection });
  const loaded = applyDeepCleanPreviewResult(request.state, request.requestSeq, plan);
  assert.equal(canExecuteDeepClean(loaded, false), false);
  assert.deepEqual(switchDeepCleanApp(loaded, "codex").selection, defaultDeepCleanSelection("clean-traces-only"));
  const rows = [
    { appId: "claude-cli", installMethod: "cli-binary", installRoot: "C:/cli" },
    { appId: "claude", installMethod: "cli-binary", installRoot: "C:/bin" },
    { appId: "unrelated-claude", installMethod: "portable-zip", installRoot: "C:/unrelated" },
  ];
  assert.deepEqual(discoverClientBodies("claude", null, rows), []);
  const unexpected = applyDeepCleanPreviewResult(request.state, request.requestSeq, {
    ...plan, items: [{ category: "l1-app-body", bodyGroup: "cli", willRemove: true }],
  });
  assert.equal(unexpected.plan, null);
  assert.match(unexpected.previewError, /范围不符/);
});

test("partial failures and external uninstaller launches are not labeled successful", () => {
  const report = { mode: "uninstall-and-clean", failedItems: [{}], launchedUninstallers: [] };
  assert.match(deepCleanReportTitle(report), /1 项未完成/);
  assert.match(deepCleanReportTitle({ ...report, failedItems: [], launchedUninstallers: ["target"] }),
    /请核对卸载结果/);
});

test("changing scope, dismissing and re-scanning discard deep-clean L4 consent on all clients", () => {
  for (const app of ["claude", "codex", "antigravity"]) {
    const selection = { ...defaultDeepCleanSelection("clean-traces-only"), includeL4UserData: true };
    const req = beginDeepCleanPreview(createInitialDeepCleanState(app), app, selection);
    const loaded = applyDeepCleanPreviewResult(req.state, req.requestSeq,
      makePlan(app, { effectiveSelection: selection }));
    const confirmed = updateDeepCleanSelection(loaded, { confirmL4DataLoss: true });
    assert.equal(canExecuteDeepClean(confirmed, false), true);
    const next = beginDeepCleanPreview(confirmed);
    assert.equal(next.effectiveSelection.confirmL4DataLoss, false);
    assert.equal(updateDeepCleanSelection(confirmed, { includeL2ToolState: true }).selection.confirmL4DataLoss, false);
    assert.equal(clearDeepCleanPreview(confirmed).selection.includeL4UserData, false);
    assert.equal(clearDeepCleanPreview(confirmed).selection.confirmL4DataLoss, false);
  }
});

test("a blocked preview remains editable, masks paths and cannot be confirmed even with L4 consent", () => {
  const selection = {
    ...defaultDeepCleanSelection("uninstall-and-clean"),
    selectedL1Targets: ["store-msix"],
    includeL4UserData: true,
  };
  const req = beginDeepCleanPreview(createInitialDeepCleanState("codex"), "codex", selection);
  const plan = makePlan("codex", {
    effectiveSelection: selection,
    items: [{ id: "store", category: "l1-app-body", kind: "msix-package", target: "package",
      label: "Codex", detail: "商店应用包", willRemove: true, bodyGroup: "store-msix", bytes: 0 }],
    removeItemCount: 1,
    blockingReasons: ["目录冲突 C:\\Users\\secretuser\\.codex"],
  });
  const loaded = applyDeepCleanPreviewResult(req.state, req.requestSeq, plan);
  const confirmed = updateDeepCleanSelection(loaded, { confirmL4DataLoss: true });
  assert.equal(canExecuteDeepClean(confirmed, false), false);
  const html = renderToStaticMarkup(
    <DeepCleanSection privacyMode={true} lifecycle={makeLifecycle(confirmed)} />,
  );
  assert.match(html, /目录冲突/);
  assert.doesNotMatch(html, /secretuser/);
  assert.match(html, /<button[^>]*disabled=""[^>]*>确认卸载并清理<\/button>/);
  assert.match(html, /<input(?![^>]*disabled)[^>]*aria-label="勾选卸载 Codex"/);
  const changed = updateDeepCleanSelection(confirmed, { includeL4UserData: false });
  assert.equal(changed.plan, null);
  const refreshed = beginDeepCleanPreview(changed);
  const allowed = applyDeepCleanPreviewResult(refreshed.state, refreshed.requestSeq, {
    ...plan, effectiveSelection: refreshed.effectiveSelection, l4ConfirmationRequired: false, blockingReasons: [],
  });
  assert.equal(canExecuteDeepClean(allowed, false), true);
});

test("interrupted managed uninstall remains reachable from a blocked cleanup preview", () => {
  const req = beginDeepCleanPreview(createInitialDeepCleanState("claude"));
  const plan = makePlan("claude", {
    effectiveSelection: req.effectiveSelection,
    interruptedInstallId: "claude-test",
    blockingReasons: ["请先核对原计划"],
  });
  const loaded = applyDeepCleanPreviewResult(req.state, req.requestSeq, plan);
  assert.equal(canExecuteDeepClean(loaded, false), false);
  const html = renderToStaticMarkup(<DeepCleanSection embedded privacyMode lifecycle={makeLifecycle(loaded)} />);
  assert.match(html, /查看中断的卸载计划/);
  assert.doesNotMatch(html, /claude-test/);
});

test("a preview may not promote a cache-only scan to deleting L4 data", () => {
  const req = beginDeepCleanPreview(createInitialDeepCleanState("claude"));
  const expanded = makePlan("claude", {
    effectiveSelection: { ...req.effectiveSelection, includeL4UserData: true },
  });
  for (const plan of [expanded, { ...expanded, effectiveSelection: req.effectiveSelection, l4ConfirmationRequired: false }]) {
    const result = applyDeepCleanPreviewResult(req.state, req.requestSeq, plan);
    assert.equal(result.plan, null);
    assert.equal(result.selection.includeL4UserData, false);
    assert.match(result.previewError, /范围不符/);
  }
});

test("Linux pathless cleanup permits only a review, preserving the approved scope and L4 consent", () => {
  const pending = beginDeepCleanPreview(createInitialDeepCleanState("claude", "clean-traces-only"), "claude");
  const review = applyDeepCleanPreviewResult(pending.state, pending.requestSeq,
    makePlan("claude", {runningProcesses: ["Claude"], runningInstallRoot: null}));
  assert.equal(canExecuteDeepClean(review, false), false);
  assert.equal(canExecuteDeepClean(review, false, true), true);
  assert.equal(canExecuteDeepClean(review, true, true), false);
  for (const patch of [{runningInstallRoot: "/opt/Claude"}, {blockingReasons: ["unsettled"]}, {removeItemCount: 0}]) {
    assert.equal(canExecuteDeepClean({...review, plan: {...review.plan, ...patch}}, false, true), false);
  }
  const changed = updateDeepCleanSelection(review, {includeL4UserData:true});
  const next = beginDeepCleanPreview(changed, "claude", changed.selection);
  const l4 = applyDeepCleanPreviewResult(next.state, next.requestSeq,
    makePlan("claude",{runningProcesses:["Claude"], effectiveSelection: next.effectiveSelection}));
  assert.equal(canExecuteDeepClean(l4, false, true), false);
  const accepted = updateDeepCleanSelection(l4, {confirmL4DataLoss:true});
  assert.equal(canExecuteDeepClean(accepted, false, true), true);
  assert.equal(canExecuteDeepClean(accepted, false), false);
});
