import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import {
  antigravityAccountResult,
  readAntigravityAccountDisplay,
} from "../src-tauri/src/portal_package/antigravity-account-protocol.js";
import { watchAntigravityBalanceVisibility } from "../src-tauri/src/portal_package/antigravity-account-visibility.js";

import {
  formatVerifyReportForDisplay,
  maskSensitive,
  maskSensitiveJson,
  maskUrlOrPathField,
  scrubReportEchoedSecret,
} from "../src/shared/privacy.ts";

const antigravityMimeTypes = { mimeTypes: ["text/html;profile=mcp-app"] };
const antigravityAppCapabilities = {
  extensions: {
    "io.modelcontextprotocol/ui": antigravityMimeTypes,
    "com.google.antigravity/ui": { entrypoints: ["aux_pane", "global", "file"] },
  },
};
const antigravityPublicResult = { content: [{ type: "text", text: "请在 Antigravity App 的账户面板查看状态。" }] };

test("Antigravity's generic and non-App paths never read the account", async () => {
  const snapshot = { action: "snapshot", showBalance: true };
  const nonAppClientCapabilities = [
    undefined,
    {},
    { extensions: { "io.modelcontextprotocol/ui": antigravityMimeTypes } },
    { extensions: { ...antigravityAppCapabilities.extensions, "com.google.antigravity/ui": { entrypoints: ["file"] } } },
    { extensions: { ...antigravityAppCapabilities.extensions, "io.modelcontextprotocol/ui": { mimeTypes: "text/html;profile=mcp-app" } } },
  ];
  const reader = () => assert.fail("the account must remain unread");
  for (const capabilities of nonAppClientCapabilities) {
    const result = await antigravityAccountResult(snapshot, capabilities, reader);
    assert.deepEqual(result, antigravityPublicResult);
  }
  for (const args of [{}, { action: "snapshot" }, { action: "snapshot", showBalance: "true" }]) {
    const result = await antigravityAccountResult(args, antigravityAppCapabilities, reader);
    assert.deepEqual(result, antigravityPublicResult);
  }
});

test("Antigravity snapshots project private metadata and honor the mask on both sides", async () => {
  const balance = { amount: "26.4367", currency: "USD" };
  const expected = { keyStatus: "valid", balance };
  const calls = [];
  const reader = args => {
    calls.push(args);
    return { ...expected, credential: "fixture-credential", diagnostic: "private-provider-detail" };
  };
  const hidden = await antigravityAccountResult({ action: "snapshot", showBalance: false }, antigravityAppCapabilities, reader);
  const visible = await antigravityAccountResult({ action: "snapshot", showBalance: true }, antigravityAppCapabilities, reader);
  const nextRequestWithoutUi = await antigravityAccountResult({ action: "snapshot", showBalance: true }, {}, reader);
  assert.deepEqual(nextRequestWithoutUi, antigravityPublicResult);
  assert.deepEqual(calls, [{ showBalance: false }, { showBalance: true }]);
  assert.deepEqual(hidden, {
    ...antigravityPublicResult, _meta: { "org.cca-app-manager/account": { keyStatus: "valid" } },
  });
  assert.deepEqual(visible, {
    ...antigravityPublicResult, _meta: { "org.cca-app-manager/account": expected },
  });
  assert.deepEqual(readAntigravityAccountDisplay(visible), { keyStatus: "valid" });
  assert.deepEqual(readAntigravityAccountDisplay(visible, true), expected);
  assert.deepEqual(readAntigravityAccountDisplay({ structuredContent: expected }, true), { keyStatus: "unverified" });
  assert.deepEqual(readAntigravityAccountDisplay({ ...visible, isError: true }, true), { keyStatus: "unverified" });
});

test("Antigravity unavailable balances, invalid keys and failed reads stay masked", async () => {
  const args = { action: "snapshot", showBalance: true };
  const balance = { amount: "12.35", currency: "CNY" };
  const cases = [
    [{ keyStatus: "invalid", balance }, "invalid"],
    [{ keyStatus: "timeout", balance }, "unverified"],
    [{ keyStatus: "valid" }, "valid"],
    [{ keyStatus: "valid", balance: { ...balance, amount: "private provider diagnostic" } }, "valid"],
    [{ keyStatus: "valid", balance: { ...balance, currency: "人民币" } }, "valid"],
  ];
  for (const [snapshot, keyStatus] of cases) {
    const result = await antigravityAccountResult(args, antigravityAppCapabilities, () => snapshot);
    assert.deepEqual(result, {
      ...antigravityPublicResult, _meta: { "org.cca-app-manager/account": { keyStatus } },
    });
  }
  const failed = await antigravityAccountResult(args, antigravityAppCapabilities, () => {
    throw new Error("private authentication error");
  });
  assert.deepEqual(failed, {
    ...antigravityPublicResult, _meta: { "org.cca-app-manager/account": { keyStatus: "unverified" } },
  });
});

test("Antigravity cached panels clear the balance and invalidate replies before reopening", () => {
  const view = new EventTarget();
  view.document = Object.assign(new EventTarget(), { hidden: false, documentElement: {} });
  let onIntersection, observed, disconnected = false;
  view.IntersectionObserver = class {
    constructor(callback) { onIntersection = callback; }
    observe(target) { observed = target; }
    disconnect() { disconnected = true; }
  };
  let revision = 0;
  let amount = "";
  const reveal = () => {
    amount = "12.35";
    const requestRevision = ++revision;
    return () => { if (requestRevision === revision) amount = "98.76"; };
  };
  const cleanup = watchAntigravityBalanceVisibility(() => {
    revision++;
    amount = "";
  }, view);
  assert.equal(observed, view.document.documentElement);
  const delayedResponse = reveal();
  onIntersection([{ isIntersecting: true }]);
  assert.equal(amount, "12.35");
  // Antigravity can keep the iframe and its visible document alive behind a hidden panel.
  onIntersection([{ isIntersecting: false }, { isIntersecting: true }]);
  delayedResponse();
  assert.equal(view.document.hidden, false);
  assert.equal(amount, "");

  for (const event of ["blur", "pagehide"]) {
    const delayed = reveal();
    view.dispatchEvent(new Event(event));
    delayed();
    assert.equal(amount, "");
  }
  reveal();
  view.document.dispatchEvent(new Event("visibilitychange"));
  assert.equal(amount, "12.35");
  view.document.hidden = true;
  view.document.dispatchEvent(new Event("visibilitychange"));
  assert.equal(amount, "");

  cleanup();
  assert.equal(disconnected, true);
  reveal();
  view.dispatchEvent(new Event("blur"));
  view.innerWidth = 0;
  view.dispatchEvent(new Event("resize"));
  assert.equal(amount, "12.35");
});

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
  const locSource = [
    fs.readFileSync(path.resolve("src/features/localization/LocalizationPage.tsx"), "utf8"),
    fs.readFileSync(path.resolve("src/features/localization/ClientLocalizationCard.tsx"), "utf8"),
    fs.readFileSync(path.resolve("src/features/localization/clientMetadata.ts"), "utf8"),
  ].join("\n");
  assert.equal(locSource.includes("handleLocalizeClaude"), true);
  assert.equal(locSource.includes("handleLocalizeAntigravity"), true);
  assert.equal(locSource.includes("品牌标题策略"), false);

  const bannerSource = fs.readFileSync(
    path.resolve("src/features/localization/ConfigHealthBanner.tsx"),
    "utf8",
  );
  assert.equal(bannerSource.includes("maskSensitive(issue.summary, privacyMode)"), true);
  assert.equal(bannerSource.includes("maskUrlOrPathField(tx.installRoot, privacyMode)"), true);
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

test("portable scanning never trusts a drive-root test directory", () => {
  const source = fs.readFileSync(new URL("../crates/adapters/codex/src/lib.rs", import.meta.url), "utf8");
  assert.doesNotMatch(source, /portable_candidates\.push\(PathBuf::from\(r?"[a-z]:[\\/]/i);
});

test("Windows builds cover both hosts and both policy compilers use the flavor's logo directory", () => {
  const source = file => fs.readFileSync(new URL("../" + file, import.meta.url), "utf8");
  const addon = source("crates/adapters/codex-sidebar-native/build.rs");
  const desktop = source("src-tauri/build.rs");
  const shared = source("src-tauri/build_support/flavor_config.rs");
  assert.match(shared, /fn resolve_asset_path\(/);
  assert.match(desktop, /flavor_config::resolve_asset_path\(/);
  assert.doesNotMatch(addon, /path\("CCA_FLAVOR_LOGO_PATH"\)/);
  const ci = source(".github/workflows/ci.yml");
  assert.match(ci, /rustup target add [^\n]*aarch64-pc-windows-msvc/);
  for (const arch of ["aarch64","x86_64"]) {
    assert.match(ci, new RegExp("cargo check [^\\n]*--target "+arch+"-pc-windows-msvc[^\\n]*-p codex-launcher -p codex-sidebar-native"));
  }
});
