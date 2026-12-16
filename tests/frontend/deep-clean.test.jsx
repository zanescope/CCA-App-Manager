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
  discoverClientBodies,
  portableBodyGroupId,
  switchDeepCleanApp,
  switchDeepCleanMode,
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
    handleSelectDeepCleanMode: () => {},
    handleUpdateDeepCleanSelection: () => {},
    handleCloseDeepCleanPreview: () => {},
    handlePreviewDeepClean: async () => {},
    handleExecuteDeepClean: async () => {},
    ...extra,
  };
}

test("deepCleanState enforces mode presets, stale-reply discarding, process block, and L4 confirmation", () => {
  let state = createInitialDeepCleanState("claude", "clean-traces-only");
  assert.equal(state.selection.includeL1AppBody, false);
  assert.equal(state.selection.includeL3CachesAndVm, true);
  assert.equal(canExecuteDeepClean(state, false), false);

  // Switch to uninstall-and-clean enables L1 by default
  state = switchDeepCleanMode(state, "uninstall-and-clean");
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
