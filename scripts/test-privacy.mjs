import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";
import {
  formatVerifyReportForDisplay,
  maskSensitive,
  maskSensitiveJson,
  scrubReportEchoedSecret,
} from "../src/shared/privacy.ts";
import * as errorCopy from "../src/shared/errorCopy.ts";

function loadTsxComponent(relPath, moduleName, extraRequires = {}) {
  const raw = fs.readFileSync(path.resolve(relPath), "utf8");
  const { outputText } = ts.transpileModule(raw, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      jsx: ts.JsxEmit.React,
      target: ts.ScriptTarget.ES2022,
    },
  });
  const mod = { exports: {} };
  const fakeRequire = (id) => {
    if (id in extraRequires) return extraRequires[id];
    if (id === "react") return React;
    if (id === "../../shared/privacy") return { maskSensitive, maskSensitiveJson };
    if (id === "../../shared/errorCopy") return errorCopy;
    if (id === "../../shared/ipc") return {};
    throw new Error(`Unexpected require in ${relPath}: ${id}`);
  };
  const fn = new Function("exports", "require", "module", "React", outputText);
  fn(mod.exports, fakeRequire, mod, React);
  return mod.exports[moduleName];
}

test("privacy mode masks redirect URLs, query parameters, user paths, and echoed API keys", () => {
  const secret = "sk-live-secret-987654321";
  const redirectMsg =
    "接口返回 HTTP 302 重定向（目标：https://evil.example.test/auth?token=abc123&key=xyz），已拦截跳转。";
  const maskedRedirect = maskSensitive(redirectMsg, true, [secret]);
  assert.equal(maskedRedirect.includes("evil.example.test"), false);
  assert.equal(maskedRedirect.includes("token=abc123"), false);
  assert.equal(maskedRedirect.includes("key=xyz"), false);
  assert.equal(maskedRedirect.includes("https://***"), true);

  const errorMsg = `接口返回错误：invalid key ${secret} on https://relay.internal.test/v1/models?sig=topsecret for C:\\Users\\alice\\AppData`;
  const maskedError = maskSensitive(errorMsg, true, [secret]);
  assert.equal(maskedError.includes(secret), false);
  assert.equal(maskedError.includes("relay.internal.test"), false);
  assert.equal(maskedError.includes("topsecret"), false);
  assert.equal(maskedError.includes("alice"), false);

  const geminiLeak = "upstream rejected AIzaSyFakeSecretKey999999 with ?api_key=leak456";
  const maskedGemini = maskSensitive(geminiLeak, true, []);
  assert.equal(maskedGemini.includes("AIzaSyFakeSecretKey999999"), false);
  assert.equal(maskedGemini.includes("leak456"), false);

  assert.equal(maskSensitive(redirectMsg, false, [secret]), redirectMsg);
});

test("VerificationPanel display formatter masks sampleModels and keeps non-standard secret scrubbed after key change", () => {
  const nonStandardOldKey = "relay_bearer_token_998877";
  const rawReport = {
    message: `核验通过：https://internal.relay.test/v1/models?token=abc (${nonStandardOldKey})`,
    finalUrl: "https://internal.relay.test/v1/models",
    redirectLocation: "https://redirect.internal.test/login?key=xyz",
    sampleModels: [
      "gpt-5-codex",
      `provider/${nonStandardOldKey}/private-model`,
      "https://internal-gw.corp.test/models/private-model",
      "C:\\Users\\bob\\models\\local.gguf",
    ],
  };

  // Scrub immediately upon receiving response using the exact request key.
  const storedReport = scrubReportEchoedSecret(rawReport, nonStandardOldKey);

  // Later, user clears the API key input OR replaces it with a completely different key:
  // the old non-standard-prefix key MUST NEVER reappear (neither with privacyMode ON nor OFF)!
  for (const [privacyMode, currentInputSecrets] of [
    [true, []],
    [true, ["completely-different-key-123"]],
    [false, []],
    [false, ["completely-different-key-123"]],
  ]) {
    const displayed = formatVerifyReportForDisplay(storedReport, privacyMode, currentInputSecrets);
    assert.equal(displayed.message.includes(nonStandardOldKey), false);
    assert.equal(displayed.sampleModels.join(", ").includes(nonStandardOldKey), false);
  }

  // With privacyMode ON, URLs and local user paths in sampleModels are also masked.
  const masked = formatVerifyReportForDisplay(storedReport, true, []);
  const joinedModels = masked.sampleModels.join(", ");
  assert.equal(joinedModels.includes("gpt-5-codex"), true);
  assert.equal(joinedModels.includes("internal-gw.corp.test"), false);
  assert.equal(joinedModels.includes("bob"), false);

  // Verify VerificationPanel and useVerification wire scrubbing & display formatter properly.
  const panelSource = fs.readFileSync(
    path.resolve("src/features/verification/VerificationPanel.tsx"),
    "utf8",
  );
  assert.equal(panelSource.includes("formatVerifyReportForDisplay"), true);
  assert.equal(panelSource.includes("verifyReport.sampleModels"), false);
  assert.equal(panelSource.includes("verifyReport.finalUrl"), false);
  assert.equal(panelSource.includes("verifyReport.redirectLocation"), false);
  assert.equal(panelSource.includes("verifyReport.message"), false);

  const hookSource = fs.readFileSync(
    path.resolve("src/features/verification/useVerification.ts"),
    "utf8",
  );
  assert.equal(hookSource.includes("scrubReportEchoedSecret"), true);
});

test("Tab 1, ConfigHealthBanner, and AuditLogPanel enforce privacy masking and wire M2.4 actions", () => {
  const locSource = fs.readFileSync(
    path.resolve("src/features/localization/LocalizationPage.tsx"),
    "utf8",
  );
  assert.equal(locSource.includes("handleLocalizeClaude"), true);
  assert.equal(locSource.includes("handleLocalizeAntigravity"), true);
  assert.equal(locSource.includes("antigravityBrandMode"), true);

  const bannerSource = fs.readFileSync(
    path.resolve("src/features/localization/ConfigHealthBanner.tsx"),
    "utf8",
  );
  assert.equal(bannerSource.includes("maskSensitive(issue.summary, privacyMode)"), true);
  assert.equal(bannerSource.includes("maskSensitive(tx.installRoot, privacyMode)"), true);
  assert.equal(bannerSource.includes("onRecoverPending"), true);
  assert.equal(bannerSource.includes("onResolveBlocked"), true);

  const auditPanelSource = fs.readFileSync(
    path.resolve("src/features/audit/AuditLogPanel.tsx"),
    "utf8",
  );
  assert.equal(auditPanelSource.includes("onExportAuditLogs"), true);
  assert.equal(auditPanelSource.includes("onCollectDiagnostics"), true);
  assert.equal(auditPanelSource.includes("maskSensitiveJson(exportPreview.content, privacyMode)"), true);

  const auditHookSource = fs.readFileSync(
    path.resolve("src/features/audit/useAuditLogs.ts"),
    "utf8",
  );
  assert.equal(auditHookSource.includes("maskSensitiveJson(rawJson, true)"), true);
});

test("useAuditLogs handleExportAuditLogs produces valid JSON on clipboard and redacts RFC 3986 credentials", async () => {
  let previewState = null;
  let clipboardText = null;
  let statusText = "";

  const mockRecords = [
    {
      timestamp: "2026-11-25T08:00:00Z",
      app: "codex",
      action: "verify-models",
      targetPath: "C:\\Users\\John O'Connor\\AppData\\Local\\Codex\\app.asar",
      note: 'GET "https://service.example/v1" failed; retry https://user:p\'w@secret-sq.example/v1 and https://token.example?token=x,FICTITIOUS_SUFFIX and https://proxy1.example/v1/https://proxy2.example/v1',
    },
  ];
  const backendRawJson = JSON.stringify(mockRecords, null, 2);

  let stateIdx = 0;
  const fakeReact = {
    useState(initial) {
      const slot = stateIdx++;
      if (slot === 0) return [initial, () => {}];
      return [
        previewState,
        (next) => {
          previewState = next;
        },
      ];
    },
  };

  const useAuditLogs = loadTsxComponent("src/features/audit/useAuditLogs.ts", "useAuditLogs", {
    react: fakeReact,
    "../../shared/ipc": {
      exportAuditLogs: async () => backendRawJson,
      getAuditLogs: async () => [],
      collectDiagnostics: async () => "{}",
    },
  });

  const origDescriptor = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      clipboard: {
        writeText: async (text) => {
          clipboardText = text;
        },
      },
    },
  });
  try {
    const controller = useAuditLogs({
      onStatus: (msg) => {
        statusText = msg;
      },
    });
    await controller.handleExportAuditLogs(true);
  } finally {
    if (origDescriptor) {
      Object.defineProperty(globalThis, "navigator", origDescriptor);
    } else {
      delete globalThis.navigator;
    }
  }

  assert.ok(clipboardText, "clipboard must receive exported JSON");
  assert.ok(previewState?.content, "preview must receive exported JSON");
  assert.equal(clipboardText, previewState.content);
  assert.equal(statusText.includes("已导出脱敏审计日志并复制到剪贴板"), true);

  // CRITICAL: Copied & previewed JSON MUST remain strictly parseable by JSON.parse!
  const parsedClipboard = JSON.parse(clipboardText);
  assert.equal(Array.isArray(parsedClipboard), true);
  assert.equal(parsedClipboard.length, 1);
  assert.equal(parsedClipboard[0].note.includes('GET "https://***" failed'), true);

  for (const leak of [
    "John",
    "Connor",
    "service.example",
    "p'w",
    "secret-sq.example",
    "token.example",
    "FICTITIOUS_SUFFIX",
    "proxy1.example",
    "proxy2.example",
  ]) {
    assert.equal(
      clipboardText.includes(leak),
      false,
      `clipboard exported JSON leaked '${leak}': ${clipboardText}`,
    );
  }

  // Even calling raw `maskSensitive` directly on serialized JSON containing `\"https://...\"`
  // MUST NOT swallow the backslash before `"` or corrupt JSON syntax!
  const rawMaskedJson = maskSensitive(
    JSON.stringify([{ note: 'GET "https://service.example/v1" failed' }]),
    true,
  );
  const parsedRaw = JSON.parse(rawMaskedJson);
  assert.equal(parsedRaw[0].note, 'GET "https://***" failed');
});

test("privacy mode masks JSON-escaped Windows usernames in exported audit JSON preview", () => {
  const exportedJson = JSON.stringify(
    [
      {
        targetPath: "C:\\Users\\alice_json_secret\\AppData\\Local\\Codex\\app.asar",
        backupPath: "D:\\Users\\bob_backup_secret\\CCA\\bak",
        note: "endpoint https://private.relay.test/v1/models",
      },
    ],
    null,
    2,
  );
  // Sanity-check that JSON serialization indeed double-escaped backslashes (`\\Users\\`).
  assert.equal(exportedJson.includes("C:\\\\Users\\\\alice_json_secret"), true);

  const masked = maskSensitive(exportedJson, true);
  assert.equal(masked.includes("alice_json_secret"), false, `leaked alice: ${masked}`);
  assert.equal(masked.includes("bob_backup_secret"), false, `leaked bob: ${masked}`);
  assert.equal(masked.includes("private.relay.test"), false, `leaked host: ${masked}`);
  assert.equal(masked.includes("C:\\\\Users\\\\***\\\\AppData"), true, `expected masked path: ${masked}`);
});

test("privacy mode masks usernames containing spaces and apostrophes without leaking suffixes", () => {
  const cases = [
    [
      "C:\\Users\\John Doe\\AppData\\Local\\Codex\\app.asar",
      "C:\\Users\\***\\AppData\\Local\\Codex\\app.asar",
      ["John", "Doe"],
    ],
    [
      "C:\\Users\\O'Connor\\AppData\\Local\\Codex\\app.asar",
      "C:\\Users\\***\\AppData\\Local\\Codex\\app.asar",
      ["O'Connor", "Connor"],
    ],
    [
      "C:\\Users\\John O'Connor\\AppData\\Local\\Codex",
      "C:\\Users\\***\\AppData\\Local\\Codex",
      ["John", "Connor"],
    ],
    [
      JSON.stringify({
        targetPath: "C:\\Users\\John Doe\\AppData\\Local\\Codex",
        home: "C:\\Users\\O'Connor",
      }),
      '{"targetPath":"C:\\\\Users\\\\***\\\\AppData\\\\Local\\\\Codex","home":"C:\\\\Users\\\\***"}',
      ["John", "Doe", "Connor"],
    ],
    [
      "/Users/Jane O'Neill/Library/Application Support/Claude",
      "/Users/***/Library/Application Support/Claude",
      ["Jane", "Neill"],
    ],
    [
      "copied C:\\Users\\alice and D:\\Users\\Bob Smith\\Logs",
      "copied C:\\Users\\*** and D:\\Users\\***\\Logs",
      ["alice", "Bob", "Smith"],
    ],
    ["C:\\Users\\John Doe", "C:\\Users\\***", ["John", "Doe"]],
    ["error for 'C:\\Users\\O'Connor', retry", "error for 'C:\\Users\\***', retry", ["Connor"]],
    [
      "failed to open 'C:\\Users\\Test Surname'",
      "failed to open 'C:\\Users\\***'",
      ["Test", "Surname"],
    ],
    [
      "failed to open 'C:\\Users\\John O'Connor' and 'D:\\Users\\Bob Smith'",
      "failed to open 'C:\\Users\\***' and 'D:\\Users\\***'",
      ["John", "Connor", "Bob", "Smith"],
    ],
    ["failed to open '/Users/Jane O'Neill'", "failed to open '/Users/***'", ["Jane", "Neill"]],
    [
      "failed to open 'C:\\Users\\D'Élodie Martin'",
      "failed to open 'C:\\Users\\***'",
      ["Élodie", "Martin"],
    ],
    [
      "failed to open C:\\Users\\Test Surname",
      "failed to open C:\\Users\\***",
      ["Test", "Surname"],
    ],
    [
      "无法打开 C:\\Users\\D'Élodie Martin。",
      "无法打开 C:\\Users\\***。",
      ["Élodie", "Martin"],
    ],
    [
      "无法规范化路径 C:\\Users\\Test Surname: Access is denied.",
      "无法规范化路径 C:\\Users\\***: Access is denied.",
      ["Test", "Surname"],
    ],
    [
      "无法规范化路径 C:\\Users\\D'Élodie Martin：拒绝访问",
      "无法规范化路径 C:\\Users\\***：拒绝访问",
      ["Élodie", "Martin"],
    ],
    [
      "failed to open /Users/Test Surname: Permission denied",
      "failed to open /Users/***: Permission denied",
      ["Test", "Surname"],
    ],
    [
      "C:\\Users\\alice https://example.com/v1/test",
      "C:\\Users\\*** https://***",
      ["alice", "example.com"],
    ],
    [
      "C:\\Users\\Test Surname https://example.com/v1/test",
      "C:\\Users\\*** https://***",
      ["Test", "Surname", "example.com"],
    ],
    [
      "/Users/Test Surname http://example.com/v1/test",
      "/Users/*** https://***",
      ["Test", "Surname", "example.com"],
    ],
    [
      "failed to open C:\\Users\\Test Surname, retry",
      "failed to open C:\\Users\\***, retry",
      ["Test", "Surname"],
    ],
    [
      "failed to open C:\\Users\\D'Élodie Martin; retry",
      "failed to open C:\\Users\\***; retry",
      ["Élodie", "Martin"],
    ],
    [
      "C:\\Users\\Test Surname\u3000http://example.test/v1",
      "C:\\Users\\***\u3000https://***",
      ["Test", "Surname", "example.test"],
    ],
    [
      "C:\\Users\\Test Surname\thttps://example.test/v1",
      "C:\\Users\\***\thttps://***",
      ["Test", "Surname", "example.test"],
    ],
    [
      "C:\\Users\\Test Surname\u3000HTTP://example.test/v1",
      "C:\\Users\\***\u3000https://***",
      ["Test", "Surname", "example.test"],
    ],
    [
      "HTTPS://first.example,https://second.example/v1",
      "https://***,https://***",
      ["first.example", "second.example"],
    ],
    [
      "https://service.example?token=clip_secret_99",
      "https://***",
      ["service.example", "clip_secret_99"],
    ],
    [
      "https://user:pass,word@service.example/v1",
      "https://***",
      ["user", "pass", "word", "service.example"],
    ],
    [
      "https://u:p,w@first.example,https://u2:p2;w2@second.example/v1?token=s2",
      "https://***,https://***",
      ["p,w", "first.example", "p2;w2", "second.example", "s2"],
    ],
    [
      "https://user:p'w@service.example/v1",
      "https://***",
      ["user", "p'w", "service.example"],
    ],
    [
      "error for 'https://user:p'w@service.example/v1?token=a'b,FICTITIOUS_SUFFIX', retry",
      "error for 'https://***', retry",
      ["user", "p'w", "service.example", "FICTITIOUS_SUFFIX"],
    ],
    [
      "https://service.example?token=x,FICTITIOUS_SUFFIX",
      "https://***",
      ["service.example", "FICTITIOUS_SUFFIX"],
    ],
    [
      "standalone ?token=x,FICTITIOUS_SUFFIX&ok=1 and Bearer tok,suffix;part2",
      "standalone ?token=***&ok=1 and Bearer ***",
      ["FICTITIOUS_SUFFIX", "tok,suffix", "part2"],
    ],
    [
      "https://first.example/v1/https://second.example/v1",
      "https://***https://***",
      ["first.example", "second.example"],
    ],
    [
      'GET "https://service.example/v1" failed',
      'GET "https://***" failed',
      ["service.example"],
    ],
  ];

  for (const [raw, expected, forbidden] of cases) {
    const masked = maskSensitive(raw, true);
    assert.equal(masked, expected, `raw=${raw}`);
    for (const token of forbidden) {
      assert.equal(masked.includes(token), false, `leaked '${token}' from ${raw} -> ${masked}`);
    }
  }
});

test("fault-tolerant lifecycle refresh still loads ConfigHealthBanner when managed-installs and audit logs fail", async () => {
  const runLifecycleRefresh = loadTsxComponent(
    "src/features/lifecycle/useLifecycle.ts",
    "runLifecycleRefresh",
    {
      "./uninstallState": {},
    },
  );
  const ConfigHealthBanner = loadTsxComponent(
    "src/features/localization/ConfigHealthBanner.tsx",
    "ConfigHealthBanner",
  );

  let capturedScan = null;
  let capturedManaged = null;
  let capturedHealth = null;
  let capturedStatus = null;

  const degradedHealth = {
    checkedAt: "2026-11-25T00:00:00Z",
    status: "degraded",
    issueCount: 2,
    pendingTransactionCount: 0,
    issues: [
      {
        code: "corrupt_managed_installs",
        severity: "error",
        component: "managed-installs.json",
        summary: "受管安装台账损坏或无法解析",
        guidance: "已暂停自动改写受管台账以保护现有记录",
      },
      {
        code: "corrupt_audit_log",
        severity: "error",
        component: "audit.jsonl",
        summary: "审计日志包含无法解析的完整行",
        guidance: "已保留原始审计日志未截断",
      },
    ],
    pendingTransactions: [],
  };

  await runLifecycleRefresh({
    scanAllApps: async () => ({ os: "windows", arch: "x86_64" }),
    listManagedInstallations: async () => {
      throw { code: "manual_review_required", message: "受管台账已损坏" };
    },
    getConfigHealth: async () => degradedHealth,
    refreshAuditLogs: async () => {
      throw new Error("audit.jsonl parse error");
    },
    setScan: (r) => {
      capturedScan = r;
    },
    setManagedInstalls: (m) => {
      capturedManaged = m;
    },
    setConfigHealth: (h) => {
      capturedHealth = h;
    },
    setStatusMessage: (msg) => {
      capturedStatus = msg;
    },
  });

  assert.ok(capturedScan, "scanAllApps result should still be committed");
  assert.deepEqual(capturedManaged, []);
  assert.deepEqual(capturedHealth, degradedHealth, "getConfigHealth MUST still populate on sibling failures");
  assert.ok(capturedStatus && !capturedStatus.includes("[object Object]"), `bad status: ${capturedStatus}`);

  const degradedHtml = renderToStaticMarkup(
    React.createElement(ConfigHealthBanner, {
      health: capturedHealth,
      privacyMode: true,
      onRecoverPending: async () => {},
      onResolveBlocked: async () => {},
    }),
  );
  assert.equal(degradedHtml.includes("检测到 2 项配置/备份健康异常"), true);
  assert.equal(degradedHtml.includes("受管安装台账损坏或无法解析"), true);

  // Warning with pendingTransactionCount === 0 (e.g. interrupted publish marker) must NOT display "0 项待恢复事务"!
  const warningHtml = renderToStaticMarkup(
    React.createElement(ConfigHealthBanner, {
      health: {
        checkedAt: "2026-11-25T00:00:00Z",
        status: "warning",
        issueCount: 1,
        pendingTransactionCount: 0,
        issues: [
          {
            code: "interrupted_publish_marker",
            severity: "warning",
            component: "dir-publish.json",
            summary: "检测到未完成的便携压缩包安装/升级发布记录（阶段：Staging）",
            guidance: "下次执行对应操作时将自动收尾。",
          },
        ],
        pendingTransactions: [],
      },
      privacyMode: true,
      onRecoverPending: async () => {},
      onResolveBlocked: async () => {},
    }),
  );
  assert.equal(warningHtml.includes("检测到 0 项"), false, `must never display 0 items: ${warningHtml}`);
  assert.equal(warningHtml.includes("检测到 1 项待收尾的发布/恢复提示"), true);
});
