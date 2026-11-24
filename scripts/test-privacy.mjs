import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import {
  formatVerifyReportForDisplay,
  maskSensitive,
  scrubReportEchoedSecret,
} from "../src/shared/privacy.ts";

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
  assert.equal(auditPanelSource.includes("maskSensitive(exportPreview.content, privacyMode)"), true);
});
