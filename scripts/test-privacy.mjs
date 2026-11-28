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
  maskUrlOrPathField,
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
    if (id === "../../shared/privacy") {
      return {
        formatVerifyReportForDisplay,
        maskSensitive,
        maskSensitiveJson,
        maskUrlOrPathField,
        scrubReportEchoedSecret,
      };
    }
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
  let capturedGetAuditPrivacyArgs = [];
  const fakeReact = {
    useState(initial) {
      const slot = stateIdx++;
      if (slot === 0) return [initial, () => {}];
      return [
        previewState,
        (next) => {
          previewState = typeof next === "function" ? next(previewState) : next;
        },
      ];
    },
    useRef(initial) {
      return { current: initial };
    },
    useEffect() {},
  };

  const useAuditLogs = loadTsxComponent("src/features/audit/useAuditLogs.ts", "useAuditLogs", {
    react: fakeReact,
    "../../shared/ipc": {
      exportAuditLogs: async () => backendRawJson,
      getAuditLogs: async (pm) => {
        capturedGetAuditPrivacyArgs.push(pm);
        return [];
      },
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
      privacyMode: true,
    });
    await controller.refreshAuditLogs();
    await controller.handleExportAuditLogs(true);
  } finally {
    if (origDescriptor) {
      Object.defineProperty(globalThis, "navigator", origDescriptor);
    } else {
      delete globalThis.navigator;
    }
  }

  assert.deepEqual(
    capturedGetAuditPrivacyArgs,
    [true],
    "refreshAuditLogs must forward privacyMode=true to Rust getAuditLogs IPC",
  );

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

test("scan publishes discovered roots before backup eligibility and clears pending state on failure", async () => {
  const refresh = loadTsxComponent("src/features/lifecycle/useLifecycle.ts", "runLifecycleRefresh", {
    "./uninstallState": {},
  });
  for (const fail of [false, true]) {
    const states = [];
    const preview = { codex: { detected: true, hasBackup: false }, backupCheckPending: true };
    const final = { codex: { detected: true, hasBackup: true } };
    let release;
    const gate = new Promise((resolve) => { release = resolve; });
    const pending = refresh({
      scanAllApps: async (manual, onDiscovery) => {
        assert.equal(manual, true);
        onDiscovery(preview);
        await gate;
        if (fail) throw new Error("inspection failed");
        return final;
      },
      setScan: (report) => states.push(report),
      listManagedInstallations: async () => [], getConfigHealth: async () => ({}),
      refreshAuditLogs: async () => {}, setManagedInstalls() {}, setConfigHealth() {}, setStatusMessage() {},
    }, true);
    assert.deepEqual(states, [preview]);
    release();
    await pending;
    assert.deepEqual(states, [preview, fail ? { ...preview, backupCheckPending: false } : final]);
  }
});

test("shared cross-language golden privacy fixture passes across maskSensitive, AuditLogPanel HTML, and clipboard export", async () => {
  const fixturePath = path.resolve("tests/fixtures/privacy_redaction_cases.json");
  const fixture = JSON.parse(fs.readFileSync(fixturePath, "utf8"));
  assert.ok(Array.isArray(fixture.cases) && fixture.cases.length >= 15);

  const AuditLogPanel = loadTsxComponent(
    "src/features/audit/AuditLogPanel.tsx",
    "AuditLogPanel",
  );

  for (const item of fixture.cases) {
    const masked = maskSensitive(item.input, true);
    assert.equal(
      masked,
      item.expectedTs,
      `golden case '${item.id}' mismatch for input=${item.input}`,
    );
    for (const leak of item.forbidden) {
      assert.equal(
        masked.includes(leak),
        false,
        `golden case '${item.id}' leaked '${leak}' in maskSensitive output: ${masked}`,
      );
    }
    for (const req of item.mustContain ?? []) {
      assert.equal(
        masked.includes(req),
        true,
        `golden case '${item.id}' missing '${req}' in maskSensitive output: ${masked}`,
      );
    }
  }

  // Render ALL golden cases through AuditLogPanel HTML and verify zero leaks (especially
  // Turkish dotted-I `İstanbul response ?token=FICTITIOUS_SECRET`, `,'FICTITIOUS_SUFFIX`,
  // and IDNA `。` in password/domain!).
  const panelRecords = fixture.cases.map((item, i) => ({
    timestamp: `2026-11-26T08:00:${String(i).padStart(2, "0")}Z`,
    app: "codex",
    action: "localize",
    targetPath: item.input,
    beforeSha256: null,
    afterSha256: null,
    backupPath: null,
    note: item.input,
  }));
  const panelHtml = renderToStaticMarkup(
    React.createElement(AuditLogPanel, {
      auditLogs: panelRecords,
      privacyMode: true,
      exportPreview: {
        label: "脱敏审计日志",
        content: JSON.stringify(panelRecords, null, 2),
      },
    }),
  );

  for (const item of fixture.cases) {
    for (const leak of item.forbidden) {
      assert.equal(
        panelHtml.includes(leak),
        false,
        `AuditLogPanel HTML leaked '${leak}' for golden case '${item.id}'`,
      );
    }
  }
  assert.equal(panelHtml.includes("。请重试"), true, "Chinese sentence period must remain intact");

  // Run ALL golden cases through useAuditLogs.handleExportAuditLogs(true) and verify
  // clipboard === preview, valid JSON.parse, and zero leaks!
  let previewState = null;
  let clipboardText = null;
  let stateIdx = 0;
  const fakeReact = {
    useState(initial) {
      const slot = stateIdx++;
      if (slot === 0) return [initial, () => {}];
      return [
        previewState,
        (next) => {
          previewState = typeof next === "function" ? next(previewState) : next;
        },
      ];
    },
    useRef(initial) {
      return { current: initial };
    },
    useEffect() {},
  };
  const useAuditLogs = loadTsxComponent("src/features/audit/useAuditLogs.ts", "useAuditLogs", {
    react: fakeReact,
    "../../shared/ipc": {
      exportAuditLogs: async () => JSON.stringify(panelRecords, null, 2),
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
    const controller = useAuditLogs({ onStatus: () => {}, privacyMode: true });
    await controller.handleExportAuditLogs(true);
  } finally {
    if (origDescriptor) {
      Object.defineProperty(globalThis, "navigator", origDescriptor);
    } else {
      delete globalThis.navigator;
    }
  }
  assert.equal(clipboardText, previewState.content);
  const parsed = JSON.parse(clipboardText);
  assert.equal(parsed.length, fixture.cases.length);
  for (const item of fixture.cases) {
    for (const leak of item.forbidden) {
      assert.equal(
        clipboardText.includes(leak),
        false,
        `clipboard JSON leaked '${leak}' for golden case '${item.id}'`,
      );
    }
  }
});

test("useAuditLogs cancels stale full-mode export and list responses when privacyMode flips ON", async () => {
  const secretExportUrl = "https://race-export.example/v1?token=RACE_EXPORT_SECRET_999";
  const secretListUrl = "https://race-list.example/v1?token=RACE_LIST_SECRET_888";
  const secretUser = "race_alice_secret";

  function createDeferred() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }

  // Stateful React-hook runtime that executes real useEffect dependency transitions on re-render.
  const stateSlots = [];
  const refSlots = [];
  const effectSlots = [];
  let stateCursor = 0;
  let refCursor = 0;
  let effectCursor = 0;
  let pendingEffects = [];

  const statefulReact = {
    useState(initial) {
      const idx = stateCursor++;
      if (!(idx in stateSlots)) {
        stateSlots[idx] = typeof initial === "function" ? initial() : initial;
      }
      const setState = (next) => {
        stateSlots[idx] = typeof next === "function" ? next(stateSlots[idx]) : next;
      };
      return [stateSlots[idx], setState];
    },
    useRef(initial) {
      const idx = refCursor++;
      if (!(idx in refSlots)) {
        refSlots[idx] = { current: initial };
      }
      return refSlots[idx];
    },
    useEffect(fn, deps) {
      const idx = effectCursor++;
      const prev = effectSlots[idx];
      const changed =
        !prev ||
        !deps ||
        !prev.deps ||
        deps.length !== prev.deps.length ||
        deps.some((d, i) => !Object.is(d, prev.deps[i]));
      if (changed) {
        effectSlots[idx] = { deps };
        pendingEffects.push(fn);
      }
    },
  };

  const deferredExports = [];
  const deferredLists = [];
  const clipboardWrites = [];
  const statusMessages = [];

  const useAuditLogs = loadTsxComponent("src/features/audit/useAuditLogs.ts", "useAuditLogs", {
    react: statefulReact,
    "../../shared/ipc": {
      exportAuditLogs: (pm) => {
        const d = createDeferred();
        deferredExports.push({ pm, ...d });
        return d.promise;
      },
      getAuditLogs: (pm) => {
        const d = createDeferred();
        deferredLists.push({ pm, ...d });
        return d.promise;
      },
      collectDiagnostics: async () => "{}",
    },
  });

  function renderHook(privacyMode) {
    stateCursor = 0;
    refCursor = 0;
    effectCursor = 0;
    pendingEffects = [];
    const controller = useAuditLogs({
      onStatus: (msg) => statusMessages.push(msg),
      privacyMode,
    });
    for (const eff of pendingEffects) {
      eff();
    }
    return controller;
  }

  const origDescriptor = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      clipboard: {
        writeText: async (text) => {
          clipboardWrites.push(text);
        },
      },
    },
  });

  try {
    // 1. Mount in full mode (`privacyMode = false`): initial useEffect fires getAuditLogs(false).
    let controller = renderHook(false);
    assert.equal(deferredLists.length, 1);
    assert.equal(deferredLists[0].pm, false);

    // 2. User clicks "export full audit logs" BEFORE toggling privacyMode -> true.
    const staleExportPromise = controller.handleExportAuditLogs(false);
    assert.equal(deferredExports.length, 1);
    assert.equal(deferredExports[0].pm, false);

    // 3. Before EITHER the slow full-mode list OR full-mode export resolves, user flips privacyMode -> true!
    //    Real useEffect runs immediately, bumping exportRequestSeqRef and kicking off getAuditLogs(true).
    controller = renderHook(true);
    assert.equal(deferredLists.length, 2);
    assert.equal(deferredLists[1].pm, true);

    // 4. The newer privacyMode=true list resolves first with redacted records.
    deferredLists[1].resolve([
      {
        timestamp: "2026-11-26T08:00:01Z",
        app: "codex",
        action: "verify-models",
        targetPath: "C:\\Users\\***\\AppData\\Local\\Codex",
        note: "redacted https://***",
      },
    ]);
    await Promise.resolve();
    await Promise.resolve();

    // 5. Now BOTH stale full-mode promises resolve late with plaintext secrets!
    deferredLists[0].resolve([
      {
        timestamp: "2026-11-26T08:00:00Z",
        app: "codex",
        action: "verify-models",
        targetPath: `C:\\Users\\${secretUser}\\AppData\\Local\\Codex`,
        note: `plaintext ${secretListUrl}`,
      },
    ]);
    deferredExports[0].resolve(
      JSON.stringify([
        {
          timestamp: "2026-11-26T08:00:00Z",
          app: "codex",
          action: "verify-models",
          targetPath: `C:\\Users\\${secretUser}\\AppData\\Local\\Codex`,
          note: `plaintext ${secretExportUrl}`,
        },
      ]),
    );
    await staleExportPromise;
    await Promise.resolve();
    await Promise.resolve();

    // Verify ZERO plaintext reached clipboard, exportPreview, or auditLogs!
    assert.equal(
      clipboardWrites.length,
      0,
      `stale full-mode export MUST NEVER write to clipboard after privacyMode=true: ${JSON.stringify(clipboardWrites)}`,
    );
    controller = renderHook(true);
    assert.equal(controller.exportPreview, null, "stale full-mode export MUST NOT populate preview");
    assert.equal(controller.auditLogs.length, 1);
    const listSerialized = JSON.stringify(controller.auditLogs);
    assert.equal(listSerialized.includes("RACE_LIST_SECRET_888"), false);
    assert.equal(listSerialized.includes("race-list.example"), false);
    assert.equal(listSerialized.includes(secretUser), false);
    assert.equal(listSerialized.includes("redacted https://***"), true);

    // 6. Now test pre-existing full-mode preview gets redacted immediately when flipping false -> true.
    controller = renderHook(false);
    const fullExport2 = controller.handleExportAuditLogs(false);
    deferredExports[1].resolve(
      JSON.stringify([
        {
          timestamp: "2026-11-26T08:01:00Z",
          app: "codex",
          action: "verify-models",
          targetPath: `C:\\Users\\${secretUser}\\AppData\\Local\\Codex`,
          note: `full ${secretExportUrl}`,
        },
      ]),
    );
    await fullExport2;
    controller = renderHook(false);
    assert.equal(controller.exportPreview?.label, "完整审计日志");
    assert.equal(controller.exportPreview?.content.includes("RACE_EXPORT_SECRET_999"), true);

    // Flip privacyMode -> true: useEffect MUST immediately mask existing exportPreview!
    controller = renderHook(true);
    controller = renderHook(true);
    assert.equal(controller.exportPreview?.label, "脱敏审计日志");
    assert.equal(controller.exportPreview?.content.includes("RACE_EXPORT_SECRET_999"), false);
    assert.equal(controller.exportPreview?.content.includes("race-export.example"), false);
    assert.equal(controller.exportPreview?.content.includes(secretUser), false);
    JSON.parse(controller.exportPreview.content);
  } finally {
    if (origDescriptor) {
      Object.defineProperty(globalThis, "navigator", origDescriptor);
    } else {
      delete globalThis.navigator;
    }
  }
});

test("maskUrlOrPathField and maskSensitiveJson structurally redact standalone URL fields while keeping free-prose contrasts", () => {
  assert.equal(
    maskUrlOrPathField("https://api.service。客户专域。中国/v1?token=abc【测试密钥】", true),
    "https://***",
  );
  assert.equal(maskUrlOrPathField("https://api.example.com。单段秘密域", true), "https://***");
  assert.equal(
    maskUrlOrPathField("C:\\Users\\John O'Connor\\AppData\\Local\\Codex\\app.asar", true),
    "C:\\Users\\***\\AppData\\Local\\Codex\\app.asar",
  );
  assert.equal(
    maskUrlOrPathField("/Users/Doe, Jane/work/app.asar", true),
    "/Users/***/work/app.asar",
  );
  assert.equal(
    maskUrlOrPathField("C:\\Users\\O\u2019Connor\\AppData\\Local\\Codex\\app.asar", true),
    "C:\\Users\\***\\AppData\\Local\\Codex\\app.asar",
  );

  const payload = JSON.stringify([
    {
      targetPath: "https://api.service。目标专域。中国/v1?token=abc【目标密钥】",
      backupPath: "https://api.example.com。单段秘密域",
      note: '核验 https://api.service。说明专域。中国/v1?token=abc【说明密钥】 | 【日志：https://wrapped.example/v1?token=abc【内嵌密钥】】，请检查 | 【日志：https://nested.example/v1?token=abc【x，】内部密钥】，结束 | 【日志：https://brace.example/v1?token=abc【x{花括号密钥}，】尾部密钥】，结束 | 请求地址="https://api.service。引号客户专域"，结束 | 请求地址=“https://api.service。双弯引号租户”，结束 | 请求地址=‘https://api.service。单弯引号租户’，结束 | 地址‘https://test.example。紧接汉字租户’已停用。 | 地址\'https://test.example。直单引号租户\'已停用。 | 无法打开 https://api.example.com。请重试。',
    },
    {
      targetPath: "https://api.service。目标单段专域",
      note: "https://api.service。备注单段专域",
    },
    {
      targetPath: "https://api.example.com/v1/sk-targetpathsecret99",
      note: "https://api.example.com/v1/sk-standalonenotesecret88",
    },
  ]);
  const maskedJson = maskSensitiveJson(payload, true);
  const parsed = JSON.parse(maskedJson);
  assert.equal(parsed[0].targetPath, "https://***");
  assert.equal(parsed[0].backupPath, "https://***");
  assert.equal(parsed[1].targetPath, "https://***");
  assert.equal(parsed[1].note, "https://***");
  assert.equal(parsed[2].targetPath, "https://***");
  assert.equal(parsed[2].note, "https://***");
  for (const leak of [
    "api.service",
    "目标专域",
    "目标密钥",
    "单段秘密域",
    "目标单段专域",
    "备注单段专域",
    "说明专域",
    "说明密钥",
    "wrapped.example",
    "nested.example",
    "brace.example",
    "内嵌密钥",
    "内部密钥",
    "花括号密钥",
    "尾部密钥",
    "引号客户专域",
    "双弯引号租户",
    "单弯引号租户",
    "紧接汉字租户",
    "直单引号租户",
    "test.example",
    "sk-targetpathsecret99",
    "sk-standalonenotesecret88",
    "api.example.com",
    "中国",
  ]) {
    assert.equal(maskedJson.includes(leak), false, `maskSensitiveJson leaked '${leak}': ${maskedJson}`);
  }
  assert.equal(parsed[0].note.includes("】，请检查"), true);
  assert.equal(parsed[0].note.includes("】，结束"), true);
  assert.equal(parsed[0].note.includes('请求地址="https://***"，结束'), true);
  assert.equal(parsed[0].note.includes("请求地址=“https://***”，结束"), true);
  assert.equal(parsed[0].note.includes("请求地址=‘https://***’，结束"), true);
  assert.equal(parsed[0].note.includes("地址‘https://***’已停用。"), true);
  assert.equal(parsed[0].note.includes("地址'https://***'已停用。"), true);
  assert.equal(parsed[0].note.includes("。请重试。"), true);

  // Calling raw `maskSensitive` directly on serialized JSON containing `\"` inside a URL query
  // MUST NOT swallow the backslash before `"` or break `JSON.parse`!
  const rawEscaped = maskSensitive(
    JSON.stringify([{ note: 'https://service.example/v1?x="y" | 请求地址="https://api.service。客户专域"，结束' }]),
    true,
  );
  const parsedRawEscaped = JSON.parse(rawEscaped);
  assert.equal(parsedRawEscaped[0].note.includes("service.example"), false);
  assert.equal(parsedRawEscaped[0].note.includes("客户专域"), false);
  assert.equal(parsedRawEscaped[0].note.includes('请求地址="https://***"，结束'), true);
});

test("useAuditLogs reports privacy-toggle load errors inline without unhandled rejection, supports retry, and ignores stale late errors", async () => {
  function createDeferred() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }

  const stateSlots = [];
  const refSlots = [];
  const effectSlots = [];
  let stateCursor = 0;
  let refCursor = 0;
  let effectCursor = 0;
  let pendingEffects = [];

  const statefulReact = {
    useState(initial) {
      const idx = stateCursor++;
      if (!(idx in stateSlots)) {
        stateSlots[idx] = typeof initial === "function" ? initial() : initial;
      }
      const setState = (next) => {
        stateSlots[idx] = typeof next === "function" ? next(stateSlots[idx]) : next;
      };
      return [stateSlots[idx], setState];
    },
    useRef(initial) {
      const idx = refCursor++;
      if (!(idx in refSlots)) {
        refSlots[idx] = { current: initial };
      }
      return refSlots[idx];
    },
    useEffect(fn, deps) {
      const idx = effectCursor++;
      const prev = effectSlots[idx];
      const changed =
        !prev ||
        !deps ||
        !prev.deps ||
        deps.length !== prev.deps.length ||
        deps.some((d, i) => !Object.is(d, prev.deps[i]));
      if (changed) {
        effectSlots[idx] = { deps };
        pendingEffects.push(fn);
      }
    },
  };

  const deferredLists = [];
  const statusMessages = [];
  const unhandled = [];
  const onUnhandled = (reason) => unhandled.push(reason);
  process.on("unhandledRejection", onUnhandled);

  const useAuditLogs = loadTsxComponent("src/features/audit/useAuditLogs.ts", "useAuditLogs", {
    react: statefulReact,
    "../../shared/ipc": {
      exportAuditLogs: async () => "[]",
      getAuditLogs: (privacyMode) => {
        const d = createDeferred();
        deferredLists.push({ privacyMode, ...d });
        return d.promise;
      },
      collectDiagnostics: async () => "{}",
    },
  });

  function renderHook(privacyMode) {
    stateCursor = 0;
    refCursor = 0;
    effectCursor = 0;
    pendingEffects = [];
    const hook = useAuditLogs({
      onStatus: (msg) => statusMessages.push(msg),
      privacyMode,
    });
    const effects = pendingEffects.slice();
    pendingEffects = [];
    for (const fn of effects) {
      fn();
    }
    return hook;
  }

  try {
    // Initial mount (privacyMode=false): starts initial load (req #0) and resolves cleanly.
    renderHook(false);
    assert.equal(deferredLists.length, 1);
    assert.equal(deferredLists[0].privacyMode, false);
    deferredLists[0].resolve([]);
    await new Promise((r) => setTimeout(r, 10));

    // 1. Toggle privacyMode ON -> IPC fails -> MUST NOT emit unhandledRejection, MUST report error status!
    renderHook(true);
    assert.equal(deferredLists.length, 2);
    assert.equal(deferredLists[1].privacyMode, true);
    deferredLists[1].reject(new Error("audit disk unavailable"));
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(unhandled.length, 0, "privacy toggle failure must NOT trigger unhandledRejection");
    assert.equal(
      statusMessages.length,
      1,
      "privacy toggle failure must surface one localized error banner",
    );
    assert.equal(statusMessages[0].includes("读取审计日志失败"), true);

    // 2. Toggle OFF (slow req #2) then immediately back ON (fast req #3):
    //    req #3 succeeds and populates auditLogs; then stale req #2 rejects LATE ->
    //    stale rejection MUST be discarded without firing an unhandled rejection or error banner!
    renderHook(false);
    assert.equal(deferredLists.length, 3);
    renderHook(true);
    assert.equal(deferredLists.length, 4);

    deferredLists[3].resolve([
      {
        timestamp: "2026-11-27T00:00:00Z",
        app: "codex",
        action: "localize",
        targetPath: "/Users/***/work/app.asar",
        beforeSha256: null,
        afterSha256: null,
        backupPath: null,
        note: "ok",
      },
    ]);
    await new Promise((r) => setTimeout(r, 20));
    const afterSuccess = renderHook(true);
    assert.equal(afterSuccess.auditLogs.length, 1);
    assert.equal(
      statusMessages[statusMessages.length - 1],
      "",
      "successful retry after an inline read failure must clear the stale error banner",
    );
    const statusCountBeforeStaleErr = statusMessages.length;

    deferredLists[2].reject(new Error("late stale failure"));
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(unhandled.length, 0, "stale late failure must NOT trigger unhandledRejection");
    assert.equal(
      statusMessages.length,
      statusCountBeforeStaleErr,
      "stale late failure must NOT overwrite newer success state with an error banner",
    );
    assert.equal(
      statusMessages[statusMessages.length - 1],
      "",
      "latest status message must remain cleared after stale late failure is discarded",
    );
  } finally {
    process.off("unhandledRejection", onUnhandled);
  }
});

test("VerificationPanel scrubs URL-builder percent-encoded apiKey from report UI and saved state under both privacy modes", async () => {
  const secret = "Fixture/Label+Value=";
  const encodedUrl = "http://127.0.0.1:41234/tenant/Fixture%2FLabel+Value=/v1/models";

  for (const privacyMode of [false, true]) {
    const stateSlots = [];
    let stateCursor = 0;
    const statefulReact = {
      ...React,
      useState(initial) {
        const idx = stateCursor++;
        if (!(idx in stateSlots)) {
          stateSlots[idx] = typeof initial === "function" ? initial() : initial;
        }
        const setState = (next) => {
          stateSlots[idx] = typeof next === "function" ? next(stateSlots[idx]) : next;
        };
        return [stateSlots[idx], setState];
      },
    };

    const useVerification = loadTsxComponent(
      "src/features/verification/useVerification.ts",
      "useVerification",
      {
        react: statefulReact,
        "../../shared/ipc": {
          verifyEndpointModels: async () => ({
            ok: true,
            statusCode: 200,
            latencyMs: 8,
            endpointChecked: encodedUrl,
            requestedUrl: encodedUrl,
            finalUrl: encodedUrl,
            redirectLocation: "http://127.0.0.1:41234/next/Fixture%2FLabel+Value=/v1/models",
            contentType: "application/json",
            networkReachable: true,
            responseSchemaValid: true,
            authEvidence: "valid-model-list",
            modelCount: 1,
            sampleModels: ["fixture-model"],
            message: `checked ${encodedUrl}`,
          }),
        },
      },
    );

    const VerificationPanel = loadTsxComponent(
      "src/features/verification/VerificationPanel.tsx",
      "VerificationPanel",
    );

    const renderOnce = () => {
      stateCursor = 0;
      const verification = useVerification({
        onStatus: () => {},
        refreshAuditLogs: async () => {},
      });
      return VerificationPanel({
        privacyMode,
        verification,
      });
    };

    const findBy = (node, pred) => {
      if (!node || typeof node !== "object") return null;
      if (pred(node)) return node;
      const children = node.props?.children;
      if (Array.isArray(children)) {
        for (const c of children) {
          const hit = findBy(c, pred);
          if (hit) return hit;
        }
      } else if (children) {
        return findBy(children, pred);
      }
      return null;
    };

    // Enter URL and secret, then click verify button.
    let tree = renderOnce();
    const urlInput = findBy(tree, (n) => n.type === "input" && n.props?.type !== "password");
    const keyInput = findBy(tree, (n) => n.type === "input" && n.props?.type === "password");
    assert.ok(urlInput && keyInput, "expected baseUrl and apiKey inputs");
    urlInput.props.onChange({ target: { value: "http://127.0.0.1:41234" } });
    keyInput.props.onChange({ target: { value: secret } });

    tree = renderOnce();
    const runBtn = findBy(tree, (n) => n.type === "button");
    assert.ok(runBtn, "expected verify submit button");
    runBtn.props.onClick();
    await new Promise((r) => setTimeout(r, 20));

    // Re-render final UI and inspect both the report banner HTML and React report state.
    tree = renderOnce();
    const html = renderToStaticMarkup(tree);
    const bannerStart = html.indexOf('<div class="banner">');
    assert.ok(bannerStart >= 0, "expected rendered verification report banner");
    const bannerHtml = html.slice(bannerStart);
    const reportState = stateSlots.find((v) => v && typeof v === "object" && "finalUrl" in v);
    assert.ok(reportState, "expected saved report state after verify");
    const serializedState = JSON.stringify(reportState);

    // Clear BOTH baseUrl and apiKey inputs after verify and confirm the ENTIRE rendered panel
    // and persisted report state stay scrubbed.
    const urlInputAfter = findBy(tree, (n) => n.type === "input" && n.props?.type !== "password");
    const keyInputAfter = findBy(tree, (n) => n.type === "input" && n.props?.type === "password");
    urlInputAfter.props.onChange({ target: { value: "" } });
    keyInputAfter.props.onChange({ target: { value: "" } });
    const htmlAfterInputsCleared = renderToStaticMarkup(renderOnce());

    for (const forbidden of ["Fixture", "Label", "Value", "%2F"]) {
      assert.equal(
        bannerHtml.includes(forbidden),
        false,
        `privacyMode=${privacyMode}: rendered report banner leaked '${forbidden}': ${bannerHtml}`,
      );
      assert.equal(
        htmlAfterInputsCleared.includes(forbidden),
        false,
        `privacyMode=${privacyMode}: rendered HTML after clearing inputs leaked '${forbidden}': ${htmlAfterInputsCleared}`,
      );
      assert.equal(
        serializedState.includes(forbidden),
        false,
        `privacyMode=${privacyMode}: report state leaked '${forbidden}': ${serializedState}`,
      );
    }
  }
});

test("useAuditLogs retry success preserves newer unrelated status banner and clears only its own inline error", async () => {
  function createDeferred() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }

  for (const intervenedByUnrelatedStatus of [true, false]) {
    const stateSlots = [];
    const refSlots = [];
    const effectSlots = [];
    let stateCursor = 0;
    let refCursor = 0;
    let effectCursor = 0;
    let pendingEffects = [];

    const statefulReact = {
      useState(initial) {
        const idx = stateCursor++;
        if (!(idx in stateSlots)) {
          stateSlots[idx] = typeof initial === "function" ? initial() : initial;
        }
        const setState = (next) => {
          stateSlots[idx] = typeof next === "function" ? next(stateSlots[idx]) : next;
        };
        return [stateSlots[idx], setState];
      },
      useRef(initial) {
        const idx = refCursor++;
        if (!(idx in refSlots)) {
          refSlots[idx] = { current: initial };
        }
        return refSlots[idx];
      },
      useEffect(fn, deps) {
        const idx = effectCursor++;
        const prev = effectSlots[idx];
        const changed =
          !prev ||
          !deps ||
          !prev.deps ||
          deps.length !== prev.deps.length ||
          deps.some((d, i) => !Object.is(d, prev.deps[i]));
        if (changed) {
          effectSlots[idx] = { deps };
          pendingEffects.push(fn);
        }
      },
    };

    const deferredLists = [];
    let currentBanner = "";
    let bannerOwner = null;
    const setBanner = (msg, owner) => {
      currentBanner = msg;
      bannerOwner = msg ? owner : null;
    };

    const useAuditLogs = loadTsxComponent("src/features/audit/useAuditLogs.ts", "useAuditLogs", {
      react: statefulReact,
      "../../shared/ipc": {
        exportAuditLogs: async () => "[]",
        getAuditLogs: (privacyMode) => {
          const d = createDeferred();
          deferredLists.push({ privacyMode, ...d });
          return d.promise;
        },
        collectDiagnostics: async () => "{}",
      },
    });

    const renderHook = (privacyMode) => {
      stateCursor = 0;
      refCursor = 0;
      effectCursor = 0;
      pendingEffects = [];
      const hook = useAuditLogs({
        onStatus: (msg) => setBanner(msg, "audit"),
        clearOwnedStatus: (expectedMsg) => {
          if (bannerOwner === "audit" && currentBanner === expectedMsg) {
            setBanner("", null);
          }
        },
        privacyMode,
      });
      const effects = pendingEffects.slice();
      pendingEffects = [];
      for (const fn of effects) fn();
      return hook;
    };

    // Initial load succeeds.
    renderHook(false);
    deferredLists[0].resolve([]);
    await new Promise((r) => setTimeout(r, 10));

    // Toggle privacy ON -> fails -> audit inline error appears in shared banner.
    renderHook(true);
    deferredLists[1].reject(new Error("audit read failed"));
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(currentBanner.includes("读取审计日志失败"), true);

    if (intervenedByUnrelatedStatus) {
      // Unrelated feature (e.g. quit-guard) updates shared banner with a newer warning.
      setBanner("暂时无法关闭窗口：事务正在提交", "quit-guard");
    }

    // Retry audit load -> succeeds.
    const hook = renderHook(true);
    const retryPromise = hook.refreshAuditLogs(true, true);
    deferredLists[2].resolve([]);
    await retryPromise;
    await new Promise((r) => setTimeout(r, 10));

    if (intervenedByUnrelatedStatus) {
      assert.equal(
        currentBanner,
        "暂时无法关闭窗口：事务正在提交",
        "audit retry success must NEVER wipe a newer unrelated status banner",
      );
    } else {
      assert.equal(
        currentBanner,
        "",
        "audit retry success must clear its own inline error when no unrelated status intervened",
      );
    }
  }
});

test("useVerification discards stale reports on endpoint/protocol switch, decouples audit failures, strips MIME params, and owns retry error cleanup", async () => {
  function createDeferred() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }

  const stateSlots = [];
  let stateCursor = 0;
  // Intentionally use a minimal `useState` mock (without lazy initializer invocation) to verify
  // hook compatibility across lightweight test harnesses as well as React 19.
  const minimalReact = {
    useState(initial) {
      const idx = stateCursor++;
      if (!(idx in stateSlots)) {
        stateSlots[idx] = initial;
      }
      const setState = (next) => {
        stateSlots[idx] = typeof next === "function" ? next(stateSlots[idx]) : next;
      };
      return [stateSlots[idx], setState];
    },
  };

  let pendingVerify = null;
  let auditShouldFail = false;
  let auditRefreshCount = 0;
  let currentBanner = "";
  let bannerOwner = null;
  const setBanner = (msg, owner) => {
    currentBanner = msg;
    bannerOwner = msg ? owner : null;
  };

  const useVerification = loadTsxComponent(
    "src/features/verification/useVerification.ts",
    "useVerification",
    {
      react: minimalReact,
      "../../shared/ipc": {
        verifyEndpointModels: () => {
          pendingVerify = createDeferred();
          return pendingVerify.promise;
        },
      },
    },
  );

  const renderHook = () => {
    stateCursor = 0;
    return useVerification({
      refreshAuditLogs: async () => {
        auditRefreshCount += 1;
        if (auditShouldFail) {
          throw new Error("audit read failed");
        }
      },
      onStatus: (msg) => setBanner(msg, "verification"),
      clearOwnedStatus: (expectedMsg) => {
        if (bannerOwner === "verification" && currentBanner === expectedMsg) {
          setBanner("", null);
        }
      },
    });
  };

  // 1. Start verify on endpoint A, switch baseUrl to endpoint B before A resolves -> A must be discarded.
  let h = renderHook();
  h.setBaseUrl("https://endpoint-a.example");
  h.setApiKey("sk-secret-a");
  h = renderHook();
  const reqA = h.handleVerifyModels();
  const defA = pendingVerify;
  h = renderHook();
  h.setBaseUrl("https://endpoint-b.example");
  defA.resolve({
    ok: true,
    statusCode: 200,
    latencyMs: 11,
    endpointChecked: "https://endpoint-a.example/v1/models",
    requestedUrl: "https://endpoint-a.example/v1/models",
    finalUrl: "https://endpoint-a.example/v1/models",
    contentType: 'application/json; profile="https://endpoint-a.example/sk-secret-a"',
    networkReachable: true,
    responseSchemaValid: true,
    authEvidence: "valid-model-list",
    modelCount: 2,
    sampleModels: ["gpt-5"],
    message: "ok",
  });
  await reqA;
  h = renderHook();
  assert.equal(h.verifyReport, null, "stale response from endpoint A must be discarded after baseUrl switch");

  // 2. Verify on endpoint B succeeds while refreshAuditLogs fails -> report preserved, MIME params stripped,
  //    status reports audit failure (NOT verification failure), and clearing apiKey keeps scrubbed report.
  auditShouldFail = true;
  h.setApiKey("sk-secret-b");
  h = renderHook();
  const reqB = h.handleVerifyModels();
  pendingVerify.resolve({
    ok: true,
    statusCode: 200,
    latencyMs: 14,
    endpointChecked: "https://endpoint-b.example/v1/models",
    requestedUrl: "https://endpoint-b.example/v1/models",
    finalUrl: "https://endpoint-b.example/v1/models",
    contentType: 'application/json; profile="https://leak.example/sk-secret-b"; charset=utf-8',
    networkReachable: true,
    responseSchemaValid: true,
    authEvidence: "valid-model-list",
    modelCount: 1,
    sampleModels: ["claude-sonnet-4-6"],
    message: "ok",
  });
  await reqB;
  h = renderHook();
  assert.ok(h.verifyReport && h.verifyReport.ok === true, "valid report must persist when audit refresh fails");
  assert.equal(h.verifyReport.contentType, "application/json", "MIME parameters must be stripped from contentType");
  assert.equal(currentBanner.includes("读取审计日志失败"), true, `expected audit warning, got: ${currentBanner}`);
  assert.equal(currentBanner.includes("接口核验失败"), false, `must not report verify error: ${currentBanner}`);

  // Clearing apiKey must preserve completed scrubbed report, whereas switching protocol invalidates it.
  h.setApiKey("");
  h = renderHook();
  assert.ok(h.verifyReport && h.verifyReport.ok === true, "clearing apiKey must preserve completed report");
  h.setProtocol("anthropic");
  h = renderHook();
  assert.equal(h.verifyReport, null, "changing protocol must clear report from previous protocol");

  // 3. Verify failure sets verification-owned status; retry success clears ONLY its own error.
  auditShouldFail = false;
  h.setApiKey("sk-secret-c");
  h = renderHook();
  const reqFail = h.handleVerifyModels();
  pendingVerify.reject(new Error("网络请求失败：connection refused"));
  await reqFail;
  assert.equal(currentBanner.includes("接口核验失败"), true);

  h = renderHook();
  const reqRetry = h.handleVerifyModels();
  pendingVerify.resolve({
    ok: true,
    statusCode: 200,
    latencyMs: 9,
    endpointChecked: "https://endpoint-b.example/v1/models",
    requestedUrl: "https://endpoint-b.example/v1/models",
    finalUrl: "https://endpoint-b.example/v1/models",
    contentType: "application/json",
    networkReachable: true,
    responseSchemaValid: true,
    authEvidence: "valid-model-list",
    modelCount: 1,
    sampleModels: ["claude-sonnet-4-6"],
    message: "ok",
  });
  await reqRetry;
  assert.equal(currentBanner, "", "retry success must clear its own prior verify error");

  // 4. Stale in-flight request A completing AFTER request B still refreshes audit logs so the
  //    persisted audit entry from A becomes visible without overwriting B's active report.
  h = renderHook();
  h.setBaseUrl("https://endpoint-race-a.example");
  h.setApiKey("sk-race-a");
  h = renderHook();
  const raceA = h.handleVerifyModels();
  const defRaceA = pendingVerify;
  h = renderHook();
  h.setBaseUrl("https://endpoint-race-b.example");
  h.setApiKey("sk-race-b");
  h = renderHook();
  const raceB = h.handleVerifyModels();
  const defRaceB = pendingVerify;
  const refreshesBeforeB = auditRefreshCount;
  defRaceB.resolve({
    ok: true,
    statusCode: 200,
    latencyMs: 8,
    endpointChecked: "https://endpoint-race-b.example/v1/models",
    requestedUrl: "https://endpoint-race-b.example/v1/models",
    finalUrl: "https://endpoint-race-b.example/v1/models",
    contentType: "application/json",
    networkReachable: true,
    responseSchemaValid: true,
    authEvidence: "valid-model-list",
    modelCount: 1,
    sampleModels: ["model-from-b"],
    message: "ok",
  });
  await raceB;
  const refreshesAfterB = auditRefreshCount;
  assert.equal(refreshesAfterB, refreshesBeforeB + 1, "B completion must refresh audit list");
  defRaceA.resolve({
    ok: true,
    statusCode: 200,
    latencyMs: 12,
    endpointChecked: "https://endpoint-race-a.example/v1/models",
    requestedUrl: "https://endpoint-race-a.example/v1/models",
    finalUrl: "https://endpoint-race-a.example/v1/models",
    contentType: "application/json",
    networkReachable: true,
    responseSchemaValid: true,
    authEvidence: "valid-model-list",
    modelCount: 1,
    sampleModels: ["model-from-a"],
    message: "ok",
  });
  await raceA;
  h = renderHook();
  assert.equal(
    auditRefreshCount,
    refreshesAfterB + 1,
    "stale request A that persisted to audit.jsonl must still trigger audit list refresh",
  );
  assert.deepEqual(
    h.verifyReport?.sampleModels,
    ["model-from-b"],
    "stale request A must NOT overwrite B's visible report",
  );

  // 5. Replacing non-empty apiKey A with non-empty apiKey B invalidates in-flight A so A-only
  //    models cannot appear under B; clearing apiKey to "" after a completed report preserves it.
  h.setApiKey("sk-key-alpha");
  h = renderHook();
  const reqAlpha = h.handleVerifyModels();
  const defAlpha = pendingVerify;
  h = renderHook();
  h.setApiKey("sk-key-beta");
  defAlpha.resolve({
    ok: true,
    statusCode: 200,
    latencyMs: 7,
    endpointChecked: "https://endpoint-race-b.example/v1/models",
    requestedUrl: "https://endpoint-race-b.example/v1/models",
    finalUrl: "https://endpoint-race-b.example/v1/models",
    contentType: "application/json",
    networkReachable: true,
    responseSchemaValid: true,
    authEvidence: "valid-model-list",
    modelCount: 1,
    sampleModels: ["alpha-only-model"],
    message: "ok",
  });
  await reqAlpha;
  h = renderHook();
  assert.equal(
    h.verifyReport,
    null,
    "switching non-empty apiKey A -> B must discard late report carrying A-only models",
  );

  // 6. Verification error banner is cleared when user edits endpoint baseUrl or protocol,
  //    without clearing unrelated status banners owned by other features.
  const reqErrBeforeEdit = h.handleVerifyModels();
  pendingVerify.reject(new Error("网络请求失败：endpoint-race-b unreachable"));
  await reqErrBeforeEdit;
  assert.equal(currentBanner.includes("接口核验失败"), true);
  h = renderHook();
  h.setBaseUrl("https://endpoint-fresh.example");
  assert.equal(currentBanner, "", "editing baseUrl must clear verification's own error banner");

  h = renderHook();
  const reqErrBeforeProto = h.handleVerifyModels();
  pendingVerify.reject(new Error("网络请求失败：protocol error"));
  await reqErrBeforeProto;
  assert.equal(currentBanner.includes("接口核验失败"), true);
  setBanner("暂时无法关闭窗口：事务正在提交", "quit-guard");
  h = renderHook();
  h.setProtocol("gemini");
  assert.equal(
    currentBanner,
    "暂时无法关闭窗口：事务正在提交",
    "changing protocol must NOT wipe an unrelated feature's status banner",
  );
});

test("composed workbench preserves credential privacy and audit banner ownership", async (t) => {
  function createDeferred() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }

  const stateSlots = [];
  const refSlots = [];
  let stateCursor = 0;
  let refCursor = 0;
  const effectDeps = [];
  let effectCursor = 0;
  let effects = [];
  const reactStub = {
    useState(initial) {
      const idx = stateCursor++;
      if (!(idx in stateSlots)) {
        stateSlots[idx] = typeof initial === "function" ? initial() : initial;
      }
      const setState = (next) => {
        stateSlots[idx] = typeof next === "function" ? next(stateSlots[idx]) : next;
      };
      return [stateSlots[idx], setState];
    },
    useRef(initial) {
      const idx = refCursor++;
      if (!(idx in refSlots)) {
        refSlots[idx] = { current: initial };
      }
      return refSlots[idx];
    },
    useEffect(effect, deps) {
      const slot = effectCursor++;
      const previous = effectDeps[slot];
      if (!previous || !deps || deps.some((value, i) => !Object.is(value, previous[i]))) {
        effectDeps[slot] = deps;
        effects.push(effect);
      }
    },
  };

  let pendingVerify = null;
  let auditReadFailOnce = false;
  let deferredAuditRead = null;
  let deferredScan = null;
  const persistedAuditRows = [];
  const ipcStub = {
    verifyEndpointModels: () => {
      pendingVerify = createDeferred();
      return pendingVerify.promise;
    },
    getAuditLogs: async () => {
      if (deferredAuditRead) {
        const { started, result } = deferredAuditRead;
        deferredAuditRead = null;
        started.resolve();
        return result.promise;
      }
      if (auditReadFailOnce) {
        auditReadFailOnce = false;
        throw new Error("synthetic history read");
      }
      return [...persistedAuditRows];
    },
    exportAuditLogs: async () => "[]",
    listManagedInstallations: async () => [],
    getConfigHealth: async () => ({}),
    scanAllApps: async (_manual, onDiscovery) => {
      if (!deferredScan) return {};
      const result = deferredScan;
      deferredScan = null;
      result.onDiscovery = onDiscovery;
      return result.promise;
    },
    listenQuitBlocked: async () => () => {},
  };

  const useAuditLogs = loadTsxComponent("src/features/audit/useAuditLogs.ts", "useAuditLogs", {
    react: reactStub,
    "../../shared/ipc": ipcStub,
  });
  const useVerification = loadTsxComponent(
    "src/features/verification/useVerification.ts",
    "useVerification",
    {
      react: reactStub,
      "../../shared/ipc": ipcStub,
    },
  );
  const useLifecycle = loadTsxComponent("src/features/lifecycle/useLifecycle.ts", "useLifecycle", {
    react: reactStub,
    "../../shared/ipc": ipcStub,
    "./uninstallState": {
      createInitialUninstallState: loadTsxComponent(
        "src/features/lifecycle/uninstallState.ts", "createInitialUninstallState",
      ),
      canExecuteUninstall: loadTsxComponent(
        "src/features/lifecycle/uninstallState.ts", "canExecuteUninstall",
      ),
    },
  });
  const useWorkbench = loadTsxComponent("src/app/useWorkbench.ts", "useWorkbench", {
    react: reactStub,
    "../shared/ipc": ipcStub,
    "../shared/errorCopy": errorCopy,
    "../features/audit/useAuditLogs": { useAuditLogs },
    "../features/verification/useVerification": { useVerification },
    "../features/lifecycle/useLifecycle": { useLifecycle },
    "../features/localization/useLocalization": {
      useLocalization: () => ({}),
    },
  });

  let privacy = false;
  const renderWorkbench = () => {
    stateCursor = 0;
    refCursor = 0;
    effectCursor = 0;
    effects = [];
    const workbench = useWorkbench(privacy);
    for (const effect of effects) effect();
    return workbench;
  };

  const mountedContainsSecret = (secret) =>
    JSON.stringify({ stateSlots, refSlots }).includes(secret);

  // 1. Typing then erasing an API key without sending any request retains ZERO plaintext key.
  let wb = renderWorkbench();
  await new Promise((resolve) => setImmediate(resolve));
  const neverSentSecret = "sk-never-sent-99887766";
  wb.verification.setApiKey(neverSentSecret);
  wb = renderWorkbench();
  wb.verification.setApiKey("");
  wb = renderWorkbench();
  assert.equal(
    mountedContainsSecret(neverSentSecret),
    false,
    "typed-then-erased API key must not remain anywhere in mounted hook state",
  );

  // 2. Completed report survives clearing apiKey, and neither clear nor subsequent invalidation
  //    retains the raw plaintext API key in mounted state.
  const secretKeyA = "sk-completed-key-a-776655";
  wb.verification.setBaseUrl("https://endpoint-a.example");
  wb.verification.setApiKey(secretKeyA);
  wb = renderWorkbench();
  const reqDone = wb.verification.handleVerifyModels();
  persistedAuditRows.push({
    id: "audit-1",
    timestampUtc: "2026-11-28T10:00:00Z",
    action: "verify_models",
    app: "shared",
    status: "ok",
    summary: "ok",
  });
  pendingVerify.resolve({
    ok: true,
    statusCode: 200,
    latencyMs: 10,
    endpointChecked: "https://endpoint-a.example/v1/models",
    requestedUrl: "https://endpoint-a.example/v1/models",
    finalUrl: "https://endpoint-a.example/v1/models",
    contentType: "application/json",
    networkReachable: true,
    responseSchemaValid: true,
    authEvidence: "valid-model-list",
    modelCount: 1,
    sampleModels: ["gpt-5"],
    message: "ok",
  });
  await reqDone;
  wb = renderWorkbench();
  wb.verification.setApiKey("");
  wb = renderWorkbench();
  assert.ok(wb.verification.verifyReport !== null, "clearing apiKey preserves completed report");
  assert.equal(
    mountedContainsSecret(secretKeyA),
    false,
    "raw plaintext API key must NOT remain in mounted tracker after clearing apiKey",
  );

  // Switching endpoint invalidates the completed report and still retains ZERO raw key.
  wb.verification.setBaseUrl("https://endpoint-b.example");
  wb = renderWorkbench();
  assert.equal(wb.verification.verifyReport, null, "endpoint edit invalidates completed report");
  assert.equal(
    mountedContainsSecret(secretKeyA),
    false,
    "raw plaintext API key must NOT remain in mounted tracker after report invalidation",
  );

  // 3. Stale request A completes AFTER request B failed with `"接口核验失败"`, and A's audit
  //    refresh fails -> B's `"接口核验失败"` banner MUST stay intact, and a subsequent manual
  //    audit retry success MUST also preserve B's banner while updating audit rows!
  wb.verification.setBaseUrl("https://race-a.example");
  wb.verification.setApiKey("sk-race-a-111");
  wb = renderWorkbench();
  const raceA = wb.verification.handleVerifyModels();
  const defA = pendingVerify;

  wb = renderWorkbench();
  wb.verification.setBaseUrl("https://race-b.example");
  wb.verification.setApiKey("sk-race-b-222");
  wb = renderWorkbench();
  const raceB = wb.verification.handleVerifyModels();
  const defB = pendingVerify;

  defB.reject(new Error("B connectivity failure"));
  await raceB;
  wb = renderWorkbench();
  assert.equal(
    wb.statusMessage,
    "接口核验失败：B connectivity failure",
    "current request B failure must populate status banner",
  );

  // Now A finishes and persists to audit, while A's triggered audit refresh fails:
  persistedAuditRows.push({
    id: "audit-a",
    timestampUtc: "2026-11-28T10:01:00Z",
    action: "verify_models",
    app: "shared",
    status: "ok",
    summary: "stale A persisted",
  });
  auditReadFailOnce = true;
  defA.resolve({
    ok: true,
    statusCode: 200,
    latencyMs: 15,
    endpointChecked: "https://race-a.example/v1/models",
    requestedUrl: "https://race-a.example/v1/models",
    finalUrl: "https://race-a.example/v1/models",
    contentType: "application/json",
    networkReachable: true,
    responseSchemaValid: true,
    authEvidence: "valid-model-list",
    modelCount: 1,
    sampleModels: ["stale-a-model"],
    message: "ok",
  });
  await raceA;
  wb = renderWorkbench();
  assert.equal(
    wb.statusMessage,
    "接口核验失败：B connectivity failure",
    "stale request A audit refresh failure must NOT overwrite B's active verification error banner",
  );
  assert.equal(
    wb.verification.verifyReport,
    null,
    "stale request A must NOT overwrite B's null report",
  );

  // Manual audit retry succeeds -> audit rows update, AND B's error banner STILL stays intact!
  await wb.audit.refreshAuditLogs();
  wb = renderWorkbench();
  assert.equal(
    wb.statusMessage,
    "接口核验失败：B connectivity failure",
    "manual audit retry success must NOT clear B's active verification error banner",
  );
  assert.equal(wb.audit.auditLogs.length, 2, "persisted audit entry from A is loaded on retry");

  for (const outcome of ["success", "failure"]) {
    wb.verification.setBaseUrl("https://race-a.example");
    wb = renderWorkbench();
    const requestA = wb.verification.handleVerifyModels();
    const started = createDeferred();
    const result = createDeferred();
    deferredAuditRead = { started, result };
    const row = { ...persistedAuditRows[0], id: "audit-before-switch-" + outcome };
    persistedAuditRows.push(row);
    pendingVerify.resolve({ ok: true, message: "ok", sampleModels: [] });
    await started.promise;

    wb = renderWorkbench();
    wb.verification.setBaseUrl("https://race-b.example");
    wb = renderWorkbench();
    const requestB = wb.verification.handleVerifyModels();
    pendingVerify.reject(new Error("B failed while A was reading"));
    await requestB;
    const expected = "接口核验失败：B failed while A was reading";
    assert.equal(renderWorkbench().statusMessage, expected);

    if (outcome === "failure") result.reject(new Error("late audit failure"));
    else result.resolve([...persistedAuditRows]);
    await requestA;
    wb = renderWorkbench();
    assert.equal(wb.statusMessage, expected);
    assert.equal(wb.verification.verifyReport, null);
    if (outcome === "success") assert.deepEqual(wb.audit.auditLogs.at(-1), row);
    await wb.audit.refreshAuditLogs();
    wb = renderWorkbench();
    assert.deepEqual(wb.audit.auditLogs.at(-1), row);
    assert.equal(wb.statusMessage, expected);
  }

  // The verification can still be current when another feature publishes a newer message.
  wb.verification.setBaseUrl("https://last.example");
  wb = renderWorkbench();
  const lastRequest = wb.verification.handleVerifyModels();
  const started = createDeferred();
  const result = createDeferred();
  deferredAuditRead = { started, result };
  pendingVerify.resolve({ ok: true, message: "ok", sampleModels: [] });
  await started.promise;
  await wb.lifecycle.handleImportCodexArchive();
  result.reject(new Error("delayed history read"));
  await lastRequest;
  wb = renderWorkbench();
  const lifecycleHint = "请先填写本地 Codex 便携压缩包（.zip）路径。";
  assert.equal(wb.statusMessage, lifecycleHint);
  await wb.audit.refreshAuditLogs();
  assert.equal(renderWorkbench().statusMessage, lifecycleHint);

  for (const origin of ["privacy effect", "manual refresh", "refresh awaiting scan"]) {
    await t.test(origin, async () => {
      const isPrivacy = origin === "privacy effect";
      for (const outcome of ["failure", "success", "current error"]) {
        const started = createDeferred();
        const auditResult = createDeferred();
        deferredAuditRead = { started, result: auditResult };
        const scan = origin === "refresh awaiting scan" ? createDeferred() : null;
        deferredScan = scan;
        let refresh;
        if (isPrivacy) {
          privacy = !privacy;
          renderWorkbench();
        } else {
          refresh = renderWorkbench().lifecycle.refreshAll(true);
        }
        if (!scan) await started.promise;
        const row = { id: origin + outcome };
        const verifyError = "newer verification during " + origin;
        if (outcome !== "current error") {
          const request = renderWorkbench().verification.handleVerifyModels();
          pendingVerify.reject(new Error(verifyError));
          await request;
        }
        scan?.resolve({});
        await started.promise;
        if (outcome === "success") auditResult.resolve([row]);
        else auditResult.reject(new Error("read failed"));
        await refresh;
        await new Promise((resolve) => setImmediate(resolve));
        const current = renderWorkbench();
        const failurePrefix = isPrivacy ? "读取审计日志失败" : "扫描失败";
        assert.equal(current.statusMessage, outcome === "current error"
          ? failurePrefix + "：read failed" : "接口核验失败：" + verifyError);
        if (outcome === "success") assert.deepEqual(current.audit.auditLogs, [row]);
        persistedAuditRows.push(row);
        if (isPrivacy) await current.audit.refreshAuditLogs();
        else await current.lifecycle.refreshAll(true);
        assert.deepEqual(renderWorkbench().audit.auditLogs.at(-1), row);
        if (outcome !== "current error") assert.equal(renderWorkbench().statusMessage, current.statusMessage);
        else assert.equal(renderWorkbench().statusMessage, "");
      }
    });
  }

  // Repairing an older audit error within refreshAll must still report this refresh's scan error.
  auditReadFailOnce = true;
  privacy = !privacy;
  renderWorkbench();
  await new Promise((resolve) => setImmediate(resolve));
  assert.match(renderWorkbench().statusMessage, /读取审计日志失败/);
  deferredScan = createDeferred();
  const failedScan = deferredScan;
  const refresh = renderWorkbench().lifecycle.refreshAll(true);
  failedScan.reject(new Error("current scan failure"));
  await refresh;
  assert.equal(renderWorkbench().statusMessage, "扫描失败：current scan failure");

  const preview = { codex: { detected: true, hasBackup: false }, backupCheckPending: true };
  const verified = { codex: { detected: true, hasBackup: true }, backupCheckPending: false };
  function startScan() {
    const result = createDeferred();
    deferredScan = result;
    const done = renderWorkbench().lifecycle.refreshAll(true);
    return { result, done };
  }

  await t.test("a newer scan failing before discovery clears an older pending preview and ignores its late results", async () => {
    const older = startScan();
    older.result.onDiscovery(preview);
    assert.deepEqual(renderWorkbench().lifecycle.scan, preview);
    const latest = startScan();
    latest.result.reject(new Error("discovery failed"));
    await latest.done;
    assert.equal(renderWorkbench().lifecycle.scan, null);
    older.result.onDiscovery(preview);
    assert.equal(renderWorkbench().lifecycle.scan, null);
    older.result.resolve(verified);
    await older.done;
    assert.equal(renderWorkbench().lifecycle.scan, null);
  });

  await t.test("a scan failing before discovery clears previously verified restore eligibility", async () => {
    const previous = startScan();
    previous.result.resolve(verified);
    await previous.done;
    assert.deepEqual(renderWorkbench().lifecycle.scan, verified);
    const latest = startScan();
    latest.result.reject(new Error("discovery failed"));
    await latest.done;
    assert.equal(renderWorkbench().lifecycle.scan, null);
  });
});
