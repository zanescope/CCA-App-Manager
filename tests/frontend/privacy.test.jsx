import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { listen } from "@tauri-apps/api/event";
import React, { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { AuditLogPanel } from "../../src/features/audit/AuditLogPanel";
import { ConfigHealthBanner } from "../../src/features/localization/ConfigHealthBanner";
import { runLifecycleRefresh } from "../../src/features/lifecycle/useLifecycle";
import { useAuditLogs } from "../../src/features/audit/useAuditLogs";
import { useWorkbench } from "../../src/app/useWorkbench";
import { VerificationPanel } from "../../src/features/verification/VerificationPanel";
import { maskSensitive } from "../../src/shared/privacy";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
const roots = [];
const writeClipboard = vi.fn();

test("browser preview remembers its own explicit privacy choice and masks absent or invalid values", async () => {
  const actual = await vi.importActual("../../src/shared/ipc");
  const key = "cca.browser-preview.privacy";
  window.localStorage.removeItem(key);
  try {
    expect(actual.isTauriRuntime()).toBe(false);
    expect(await actual.getPrivacyMode()).toBe(true);
    await actual.setPrivacyMode(false);
    expect(await actual.getPrivacyMode()).toBe(false);
    window.localStorage.setItem(key, "invalid");
    expect(await actual.getPrivacyMode()).toBe(true);
    await actual.setPrivacyMode(true);
    expect(await actual.getPrivacyMode()).toBe(true);
  } finally { window.localStorage.removeItem(key); }
});

// Only IPC and the OS clipboard are substituted. React commits the component,
// runs its effects, and applies updates on the same root for every rerender.
async function mount(useController, initialProps, view = () => null) {
  const element = document.createElement("div");
  document.body.append(element);
  const root = createRoot(element);
  roots.push(root);
  const handle = {
    element,
    current: null,
    async update(props) {
      await act(async () => root.render(<Probe input={props} />));
    },
  };
  function Probe({ input }) {
    const value = useController(input);
    useLayoutEffect(() => {
      handle.current = value;
    });
    return view(value, input);
  }
  await handle.update(initialProps);
  return handle;
}

function deferred() {
  const { promise, resolve, reject } = Promise.withResolvers();
  return { promise, resolve, reject };
}

async function begin(action) {
  let done;
  await act(async () => {
    done = action();
  });
  return { done };
}

beforeEach(() => {
  vi.resetAllMocks();
  listen.mockResolvedValue(() => {});
  ipc.getAuditLogs.mockResolvedValue([]);
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.scanAllApps.mockResolvedValue({});
  ipc.getConfigHealth.mockResolvedValue({});
  ipc.listenQuitBlocked.mockResolvedValue(() => {});
  writeClipboard.mockResolvedValue();
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: writeClipboard },
  });
});
afterEach(async () => {
  await act(async () => {
    for (const root of roots.splice(0)) root.unmount();
  });
  document.body.replaceChildren();
  delete navigator.clipboard;
});

test("fault-tolerant lifecycle refresh still loads ConfigHealthBanner when managed-installs and audit logs fail", async () => {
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
  assert.deepEqual(
    capturedHealth,
    degradedHealth,
    "getConfigHealth MUST still populate on sibling failures",
  );
  assert.ok(
    capturedStatus && !capturedStatus.includes("[object Object]"),
    `bad status: ${capturedStatus}`,
  );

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
            summary:
              "检测到未完成的便携压缩包安装/升级发布记录（阶段：Staging）",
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
  assert.equal(
    warningHtml.includes("检测到 0 项"),
    false,
    `must never display 0 items: ${warningHtml}`,
  );
  assert.equal(warningHtml.includes("检测到 1 项待收尾的发布/恢复提示"), true);
});

test("scan publishes discovered roots before backup eligibility and clears pending state on failure", async () => {
  const refresh = runLifecycleRefresh;
  for (const fail of [false, true]) {
    const states = [];
    const preview = {
      codex: { detected: true, hasBackup: false },
      backupCheckPending: true,
    };
    const final = { codex: { detected: true, hasBackup: true } };
    let release;
    const gate = new Promise((resolve) => {
      release = resolve;
    });
    const pending = refresh(
      {
        scanAllApps: async (manual, onDiscovery) => {
          assert.equal(manual, true);
          onDiscovery(preview);
          await gate;
          if (fail) throw new Error("inspection failed");
          return final;
        },
        setScan: (report) => states.push(report),
        listManagedInstallations: async () => [],
        getConfigHealth: async () => ({}),
        refreshAuditLogs: async () => {},
        setManagedInstalls() {},
        setConfigHealth() {},
        setStatusMessage() {},
      },
      true,
    );
    assert.deepEqual(states, [preview]);
    release();
    await pending;
    assert.deepEqual(states, [
      preview,
      fail ? { ...preview, backupCheckPending: false } : final,
    ]);
  }
});

test("shared cross-language golden privacy fixture passes across maskSensitive, AuditLogPanel HTML, and clipboard export", async () => {
  const fixturePath = path.resolve(
    "tests/fixtures/privacy_redaction_cases.json",
  );
  const fixture = JSON.parse(fs.readFileSync(fixturePath, "utf8"));
  assert.ok(Array.isArray(fixture.cases) && fixture.cases.length >= 15);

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
  assert.equal(
    panelHtml.includes("。请重试"),
    true,
    "Chinese sentence period must remain intact",
  );

  const h = await mount(() =>
    useAuditLogs({ privacyMode: true, onStatus: () => {} }),
  );
  ipc.exportAuditLogs.mockResolvedValue(JSON.stringify(panelRecords));
  await act(async () => h.current.handleExportAuditLogs(true));
  const clipboard = writeClipboard.mock.calls.at(-1)[0];
  assert.equal(h.current.exportPreview.content, clipboard);
  assert.equal(JSON.parse(clipboard).length, panelRecords.length);
  for (const row of fixture.cases)
    for (const leak of row.forbidden)
      assert.ok(!clipboard.includes(leak), row.id);
});

const rawRows = [
  {
    app: "codex",
    action: "verify-models",
    targetPath: "https://fixture.example/v1?token=DIAGNOSTIC_FIXTURE",
    note: "C:\\Users\\Example User\\private",
  },
];
const maskedRows = [
  {
    app: "codex",
    action: "verify-models",
    targetPath: "https://***/v1",
    note: "safe",
  },
];
const basicReport = {
  ok: true,
  statusCode: 200,
  latencyMs: 9,
  finalUrl: "https://model.example/v1/models",
  requestedUrl: "https://model.example/v1/models",
  endpointChecked: "https://model.example/v1/models",
  contentType: "application/json",
  responseSchemaValid: true,
  authEvidence: "valid-model-list",
  networkReachable: true,
  modelCount: 1,
  sampleModels: ["model-b"],
  message: "ok",
};

test("audit export retains a masked preview when access to the clipboard object itself is denied", async () => {
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    get() { throw new DOMException("Blocked", "SecurityError"); },
  });
  ipc.exportAuditLogs.mockResolvedValueOnce(JSON.stringify(rawRows));
  const h = await mount(() => useAuditLogs({ privacyMode: true, onStatus: vi.fn() }));
  await act(async () => h.current.handleExportAuditLogs(true));
  expect(h.current.exportPreview?.label).toBe("脱敏审计日志");
  expect(h.current.exportPreview.content).not.toContain("DIAGNOSTIC_FIXTURE");
});

test("a privacy effect rejects late plaintext list, export and diagnostics before any clipboard write", async () => {
  const list = deferred(),
    audit = deferred(),
    diag = deferred();
  ipc.getAuditLogs
    .mockReturnValueOnce(list.promise)
    .mockResolvedValue(maskedRows);
  ipc.exportAuditLogs.mockReturnValueOnce(audit.promise);
  ipc.collectDiagnostics.mockReturnValueOnce(diag.promise);
  const h = await mount(
    (privacyMode) => useAuditLogs({ privacyMode, onStatus: () => {} }),
    false,
  );
  const exportTask = await begin(() => h.current.handleExportAuditLogs(false));
  const diagnostics = await begin(() => h.current.handleCollectDiagnostics());
  await h.update(true);
  expect(ipc.getAuditLogs.mock.calls).toEqual([[false], [true]]);
  await act(async () => {
    list.resolve(rawRows);
    audit.resolve(JSON.stringify(rawRows));
    diag.resolve("old diagnostics");
    await Promise.all([exportTask.done, diagnostics.done]);
  });
  expect(h.current.auditLogs).toEqual(maskedRows);
  expect(h.current.exportPreview).toBeNull();
  expect(writeClipboard).not.toHaveBeenCalled();
});

test("an existing full export is masked on the privacy flip; a pending full export cannot replace it", async () => {
  ipc.exportAuditLogs.mockResolvedValueOnce(JSON.stringify(rawRows));
  const h = await mount(
    (privacyMode) => useAuditLogs({ privacyMode, onStatus: () => {} }),
    false,
  );
  await act(async () => h.current.handleExportAuditLogs(false));
  expect(h.current.exportPreview.content).toContain("DIAGNOSTIC_FIXTURE");
  const late = deferred();
  ipc.exportAuditLogs.mockReturnValueOnce(late.promise);
  const request = await begin(() => h.current.handleExportAuditLogs(false));
  await h.update(true);
  const safe = h.current.exportPreview;
  expect(safe.label).toBe("脱敏审计日志");
  expect(safe.content).not.toMatch(
    /fixture\.example|DIAGNOSTIC_FIXTURE|Example User/,
  );
  await act(async () => {
    late.resolve(JSON.stringify(rawRows));
    await request.done;
  });
  expect(h.current.exportPreview).toEqual(safe);
  expect(writeClipboard).toHaveBeenCalledTimes(1);
});

test("production export keeps JSON valid across apostrophes, escaped paths and nested URL credentials", async () => {
  const rows = [
    {
      ...rawRows[0],
      targetPath: "C:\\Users\\John O'Connor\\AppData",
      note: "GET https://user:p'w@secret-sq.example/v1 and https://token.example?token=x,FICTITIOUS_SUFFIX and https://proxy1.example/v1/https://proxy2.example/v1",
    },
  ];
  ipc.exportAuditLogs.mockResolvedValue(JSON.stringify(rows));
  const h = await mount(() =>
    useAuditLogs({ privacyMode: true, onStatus: () => {} }),
  );
  await act(async () => h.current.handleExportAuditLogs(true));
  const json = writeClipboard.mock.calls.at(-1)[0];
  expect(JSON.parse(json)).toHaveLength(1);
  expect(h.current.exportPreview.content).toBe(json);
  expect(json).not.toMatch(
    /Connor|secret-sq|FICTITIOUS_SUFFIX|proxy[12]\.example|token\.example/,
  );
});

test("a failed background audit read does not report a successful client launch as failed", async () => {
  const h = await mount(useWorkbench, false);
  ipc.launchDesktopApp.mockResolvedValueOnce(undefined);
  ipc.getAuditLogs.mockRejectedValueOnce(new Error("log unavailable"));
  await act(async () => h.current.localization.handleLaunchApp("claude", "C:/Claude"));
  expect(h.current.notifications).toEqual(expect.arrayContaining([
    expect.objectContaining({ source: "localization:claude", message: "已打开 Claude。" }),
    expect.objectContaining({ source: "audit", message: expect.stringContaining("读取审计日志失败") }),
  ]));
  ipc.getAuditLogs.mockRejectedValueOnce(new Error("still unavailable"));
  await act(async () => h.current.audit.refreshAuditLogs());
  expect(h.current.statusMessage).toContain("still unavailable");
});

test("audit effect failure reports inline, retry clears its own error, and a late obsolete rejection is ignored", async () => {
  const old = deferred();
  const h = await mount(useWorkbench, false);
  ipc.getAuditLogs
    .mockReturnValueOnce(old.promise)
    .mockRejectedValueOnce(new Error("current audit failure"));
  const previous = await begin(() => h.current.audit.refreshAuditLogs());
  await h.update(true);
  expect(h.current.statusMessage).toContain("current audit failure");
  await act(async () => {
    old.reject(new Error("obsolete"));
    await previous.done;
  });
  expect(h.current.statusMessage).toContain("current audit failure");
  await act(async () => h.current.audit.refreshAuditLogs());
  expect(h.current.statusMessage).toBe("");
});

test.each([false, true])(
  "verification panel and stored report scrub the encoded request key in privacy mode %s",
  async (privacyMode) => {
    const key = "Fixture/Label+Value=";
    const url =
      "http://127.0.0.1:41234/tenant/Fixture%2FLabel+Value=/v1/models";
    ipc.verifyEndpointModels.mockResolvedValue({
      ...basicReport,
      requestedUrl: url,
      endpointChecked: url,
      finalUrl: url,
      redirectLocation: url,
      message: "checked " + url,
      sampleModels: ["provider/" + key],
      contentType: "application/json; upstream=" + key,
    });
    const h = await mount(useWorkbench, privacyMode, (w, p) => (
      <VerificationPanel verification={w.verification} privacyMode={p} />
    ));
    await act(async () => {
      h.current.verification.setApiKey(key);
      h.current.verification.setAllowSameOriginRedirects(true);
    });
    await act(async () => h.current.verification.handleVerifyModels());
    expect(ipc.verifyEndpointModels.mock.calls[0]).toEqual([
      expect.any(String),
      key,
      "openai",
      true,
    ]);
    expect(h.current.verification.allowSameOriginRedirects).toBe(false);
    const report = h.current.verification.verifyReport;
    expect(report.contentType).toBe("application/json");
    expect(JSON.stringify(report)).not.toMatch(/Fixture|%2F|Label|Value/);
    await act(async () => h.current.verification.setApiKey(""));
    expect(h.current.verification.verifyReport).toEqual(report);
    expect(h.element.querySelector("input[type=password]").value).toBe("");
    expect(h.element.querySelector(".banner").textContent).not.toMatch(
      /Fixture|%2F|Label|Value/,
    );
    await act(async () =>
      h.current.verification.setBaseUrl("https://new.example/v1"),
    );
    expect(h.current.verification.verifyReport).toBeNull();
  },
);

test.each(["baseUrl", "protocol", "apiKey"])(
  "switching %s discards an old verification result but refreshes its audit row",
  async (field) => {
    const h = await mount(useWorkbench, false);
    await act(async () => h.current.verification.setApiKey("old-test-key"));
    const old = deferred();
    ipc.verifyEndpointModels
      .mockReturnValueOnce(old.promise)
      .mockResolvedValueOnce(basicReport);
    const request = await begin(() =>
      h.current.verification.handleVerifyModels(),
    );
    await act(async () => {
      const v = h.current.verification;
      if (field === "baseUrl") v.setBaseUrl("https://second.example/v1");
      if (field === "protocol") v.setProtocol("anthropic");
      if (field === "apiKey") v.setApiKey("new-test-key");
    });
    await act(async () => h.current.verification.handleVerifyModels());
    const reads = ipc.getAuditLogs.mock.calls.length;
    await act(async () => {
      old.resolve({ ...basicReport, sampleModels: ["obsolete"] });
      await request.done;
    });
    expect(h.current.verification.verifyReport.sampleModels).toEqual([
      "model-b",
    ]);
    expect(ipc.getAuditLogs).toHaveBeenCalledTimes(reads + 1);
  },
);

test("clearing an unsent key removes it from the input, remounting starts with empty credentials", async () => {
  const h = await mount(useWorkbench, false, (w) => (
    <VerificationPanel verification={w.verification} privacyMode={false} />
  ));
  await act(async () => h.current.verification.setApiKey("unsent-fixture"));
  await act(async () => h.current.verification.setApiKey(""));
  expect(h.current.verification.apiKey).toBe("");
  expect(h.element.querySelector("input[type=password]").value).toBe("");
  expect(ipc.verifyEndpointModels).not.toHaveBeenCalled();
  const next = await mount(useWorkbench, false);
  expect(next.current.verification.apiKey).toBe("");
});

test("Antigravity sync warnings remain dismissible alongside a successful connection change", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  const dispose = vi.fn();
  listen.mockResolvedValue(dispose);
  const h = await mount(useWorkbench, false);
  expect(listen).toHaveBeenCalledWith("cca://antigravity-portal-warning", expect.any(Function), { target: "main" });
  const warn = listen.mock.calls[0][1];
  const message = "Antigravity 插件同步失败，请重试。";
  await act(async () => {
    warn({ payload: message });
    warn({ payload: {} });
    warn({ payload: " " });
    h.current.publishNotice("connections", "已保存配置", { scope: "antigravity" });
  });
  expect(h.current.notifications).toMatchObject([
    { source: "antigravity-portal", message, level: "warning" },
    { source: "connections:antigravity", message: "已保存配置", level: "info" },
  ]);
  await act(async () => h.current.dismissNotice("antigravity-portal", message));
  expect(h.current.notifications.map(n => n.message)).toEqual(["已保存配置"]);
  await act(async () => roots.pop().unmount());
  expect(dispose).toHaveBeenCalledOnce();
});

test("late Antigravity listener registration is disposed after unmount", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  const registration = deferred();
  const dispose = vi.fn();
  listen.mockReturnValue(registration.promise);
  await mount(useWorkbench, false);
  await act(async () => roots.pop().unmount());
  await act(async () => registration.resolve(dispose));
  expect(dispose).toHaveBeenCalledOnce();
});

test("editing verification settings clears its own error and preserves other features' banners", async () => {
  let quit;
  ipc.listenQuitBlocked.mockImplementation(async (cb) => {
    quit = cb;
    return () => {};
  });
  const h = await mount(useWorkbench, false);
  ipc.verifyEndpointModels.mockRejectedValue(
    new Error("fixture verification failure"),
  );
  await act(async () => h.current.verification.handleVerifyModels());
  expect(h.current.statusMessage).toContain("fixture verification failure");
  await act(async () =>
    h.current.verification.setBaseUrl("https://fresh.example/v1"),
  );
  expect(h.current.statusMessage).toBe("");
  await act(async () => h.current.verification.handleVerifyModels());
  await act(async () => quit({ reason: "正在提交" }));
  const message = h.current.statusMessage;
  await act(async () => h.current.verification.setProtocol("gemini"));
  expect(h.current.statusMessage).toBe(message);
  expect(message).toContain("正在提交");
});

test("a successful verification keeps its report when audit reload fails and a retry repairs the banner", async () => {
  const h = await mount(useWorkbench, false);
  ipc.verifyEndpointModels.mockResolvedValue(basicReport);
  ipc.getAuditLogs.mockRejectedValueOnce(new Error("history unavailable"));
  await act(async () => h.current.verification.handleVerifyModels());
  expect(h.current.verification.verifyReport.sampleModels).toEqual(["model-b"]);
  expect(h.current.statusMessage).toContain("读取审计日志失败");
  await act(async () => h.current.audit.refreshAuditLogs());
  expect(h.current.statusMessage).toBe("");
});

test.each(["success", "failure"])(
  "old verification's audit %s cannot overwrite a newer failure",
  async (outcome) => {
    const h = await mount(useWorkbench, false);
    const old = deferred(),
      audit = deferred(),
      started = deferred();
    ipc.verifyEndpointModels
      .mockReturnValueOnce(old.promise)
      .mockRejectedValueOnce(new Error("newer endpoint failed"));
    const request = await begin(() =>
      h.current.verification.handleVerifyModels(),
    );
    ipc.getAuditLogs.mockImplementationOnce(() => {
      started.resolve();
      return audit.promise;
    });
    await act(async () => {
      old.resolve(basicReport);
      await started.promise;
    });
    await act(async () =>
      h.current.verification.setBaseUrl("https://second.example/v1"),
    );
    await act(async () => h.current.verification.handleVerifyModels());
    const message = h.current.statusMessage;
    expect(message).toContain("newer endpoint failed");
    await act(async () => {
      if (outcome === "success") audit.resolve(maskedRows);
      else audit.reject(new Error("stale history"));
      await request.done;
    });
    if (outcome === "success")
      expect(h.current.audit.auditLogs).toEqual(maskedRows);
    ipc.getAuditLogs.mockResolvedValue(maskedRows);
    await act(async () => h.current.audit.refreshAuditLogs());
    expect(h.current.audit.auditLogs).toEqual(maskedRows);
    expect(h.current.statusMessage).toBe(message);
  },
);

test.each(
  ["privacy effect", "manual refresh", "refresh awaiting scan"].flatMap(
    (origin) =>
      ["failure", "success", "current error"].map((outcome) => [
        origin,
        outcome,
      ]),
  ),
)("%s respects banner ownership after %s", async (origin, outcome) => {
  const h = await mount(useWorkbench, false);
  const read = deferred(),
    scan = deferred(),
    started = deferred();
  ipc.getAuditLogs.mockImplementationOnce(() => {
    started.resolve();
    return read.promise;
  });
  if (origin === "refresh awaiting scan")
    ipc.scanAllApps.mockReturnValueOnce(scan.promise);
  const task =
    origin === "privacy effect"
      ? (await h.update(true), {})
      : await begin(() => h.current.lifecycle.refreshAll(true));
  if (origin !== "refresh awaiting scan") await started.promise;
  if (outcome !== "current error") {
    ipc.verifyEndpointModels.mockRejectedValueOnce(
      new Error("newer verification"),
    );
    await act(async () => h.current.verification.handleVerifyModels());
  }
  await act(async () => {
    scan.resolve({});
    await started.promise;
    if (outcome === "success") read.resolve(maskedRows);
    else read.reject(new Error("read failed"));
    await task.done;
  });
  if (outcome === "success")
    expect(h.current.audit.auditLogs).toEqual(maskedRows);
  if (outcome === "current error")
    expect(h.current.statusMessage).toContain("read failed");
  else expect(h.current.statusMessage).toContain("newer verification");
  ipc.getAuditLogs.mockResolvedValue(maskedRows);
  await act(async () =>
    origin === "privacy effect"
      ? h.current.audit.refreshAuditLogs()
      : h.current.lifecycle.refreshAll(true),
  );
  expect(h.current.audit.auditLogs).toEqual(maskedRows);
  if (outcome === "current error") expect(h.current.statusMessage).toBe("");
  else expect(h.current.statusMessage).toContain("newer verification");
});

test("a currently valid verification's delayed audit error preserves a newer lifecycle message", async () => {
  const h = await mount(useWorkbench, false),
    read = deferred(),
    started = deferred();
  ipc.verifyEndpointModels.mockResolvedValue(basicReport);
  ipc.getAuditLogs.mockImplementationOnce(() => {
    started.resolve();
    return read.promise;
  });
  const request = await begin(() =>
    h.current.verification.handleVerifyModels(),
  );
  await started.promise;
  await act(async () => h.current.lifecycle.handleImportCodexArchive());
  const expected = h.current.statusMessage;
  expect(expected).toContain(".zip");
  await act(async () => {
    read.reject(new Error("late read"));
    await request.done;
  });
  await act(async () => h.current.audit.refreshAuditLogs());
  expect(h.current.statusMessage).toBe(expected);
});

test("scan failure is surfaced when a parallel audit retry repaired an older read error", async () => {
  const h = await mount(useWorkbench, false);
  ipc.getAuditLogs.mockRejectedValueOnce(new Error("initial read"));
  await h.update(true);
  expect(h.current.statusMessage).toContain("initial read");
  ipc.scanAllApps.mockRejectedValueOnce(new Error("current scan failure"));
  await act(async () => h.current.lifecycle.refreshAll(true));
  expect(h.current.statusMessage).toContain("current scan failure");
});

test.each(["pending", "verified"])(
  "a failed newer scan clears the previous %s restore state",
  async (previous) => {
    const h = await mount(useWorkbench, false);
    const old = deferred(),
      preview = { codex: { hasBackup: false }, backupCheckPending: true },
      verified = { codex: { hasBackup: true }, backupCheckPending: false };
    let discovery;
    ipc.scanAllApps.mockImplementationOnce((_manual, cb) => {
      discovery = cb;
      return old.promise;
    });
    const a = await begin(() => h.current.lifecycle.refreshAll(true));
    await act(async () => discovery(preview));
    if (previous === "verified")
      await act(async () => {
        old.resolve(verified);
        await a.done;
      });
    expect(h.current.lifecycle.scan).toEqual(
      previous === "verified" ? verified : preview,
    );
    ipc.scanAllApps.mockRejectedValueOnce(new Error("discovery failed"));
    await act(async () => h.current.lifecycle.refreshAll(true));
    expect(h.current.lifecycle.scan).toBeNull();
    if (previous === "pending") {
      await act(async () => {
        discovery(preview);
        old.resolve(verified);
        await a.done;
      });
      expect(h.current.lifecycle.scan).toBeNull();
    }
  },
);

test("older refresh cannot republish its inventory, health, audit rows or failure after a newer scan starts", async () => {
  const h = await mount(useWorkbench, false);
  const auditRead = deferred(), managed = deferred(), health = deferred(), scanning = deferred(), started = deferred();
  ipc.listManagedInstallations.mockReturnValueOnce(managed.promise);
  ipc.getConfigHealth.mockReturnValueOnce(health.promise);
  ipc.getAuditLogs.mockImplementationOnce(() => { started.resolve(); return auditRead.promise; });
  const older = await begin(() => h.current.lifecycle.refreshAll());
  await started.promise;
  ipc.scanAllApps.mockReturnValueOnce(scanning.promise);
  const newer = await begin(() => h.current.lifecycle.refreshAll(true));
  await act(async () => { managed.resolve([{installId: "stale"}]); health.reject(new Error("old health")); auditRead.resolve([{note: "stale"}]); await older.done; });
  expect(h.current.lifecycle.managedInstalls).toEqual([]);
  expect(h.current.audit.auditLogs).toEqual([]);
  expect(h.current.statusMessage).toBeFalsy();
  expect(h.current.lifecycle.scanning).toBe(true);
  ipc.getConfigHealth.mockResolvedValue({status:"healthy"});
  ipc.listManagedInstallations.mockResolvedValue([{installId: "new"}]);
  await act(async () => { scanning.resolve({os:"latest"}); await newer.done; });
  expect(h.current.lifecycle.managedInstalls).toEqual([{installId:"new"}]);
  expect(h.current.lifecycle.configHealth.status).toBe("healthy");
});

test("notices retain independent errors, prioritize them over warnings, and dismiss only their source", async () => {
  const h = await mount(useWorkbench, false);
  ipc.verifyEndpointModels.mockRejectedValueOnce(new Error("verification unavailable"));
  await act(async () => h.current.verification.handleVerifyModels());
  const blocked = ipc.listenQuitBlocked.mock.calls[0][0];
  await act(async () => blocked({decision:"block", reason:"正在提交"}));
  expect(h.current.notifications.map((n) => n.level)).toEqual(["error","warning"]);
  const [error] = h.current.notifications;
  await act(async () => h.current.dismissNotice(error.source, error.message));
  expect(h.current.notifications.map((n) => n.source)).toEqual(["quit-guard"]);
});

test("verification shortcuts bind each client to its own profile, never expose the key, and detach on URL edits", async () => {
  ipc.listConnectionProfiles.mockImplementation(async client => [{
    id: "same-id", name: "Gateway", keyHint: "masked-hint",
    profile: { base_url: "https://" + client + ".example.test", model: client + "-model", wire_protocol: "genai" },
  }]);
  ipc.verifyEndpointModels.mockResolvedValue(basicReport);
  const h = await mount(useWorkbench, false, (w, p) => (
    <VerificationPanel verification={w.verification} privacyMode={p} />
  ));
  const trigger = () => h.element.querySelector('[id$="-shortcut"]');
  const verify = () => [...h.element.querySelectorAll("button")].find(b => b.textContent.includes("开始核验"));
  const click = item => act(async () => { item.click(); });
  for (const [label, client, protocol] of [
    ["Claude Desktop", "claude-desktop", "anthropic"], ["Claude Code", "claude-code", "anthropic"],
    ["Codex", "codex", "openai"], ["Antigravity", "antigravity", "gemini"],
  ]) {
    await click(trigger());
    await click([...h.element.querySelectorAll('[role="option"]')].find(o => o.textContent.includes(label + " · Gateway")));
    expect(h.current.verification.protocol).toBe(protocol);
    expect(h.current.verification.baseUrl).toBe("https://" + client + ".example.test");
    expect(h.element.querySelector('input[type=password]').value).toBe("");
    expect(h.element.innerHTML).not.toContain("masked-hint");
    expect([...h.element.querySelectorAll("input")].some(i => i.value === client + "-model")).toBe(true);
    expect(verify().disabled).toBe(false);
  }
  expect(ipc.verifyEndpointModels).not.toHaveBeenCalled();
  await click(verify());
  expect(ipc.verifyEndpointModels).toHaveBeenCalledWith("https://antigravity.example.test", "", "gemini", false,
    { profileClient: "antigravity", profileId: "same-id" });
  await h.update(true);
  expect(h.element.textContent).not.toContain("Gateway");
  await h.update(false);
  await act(async () => {
    const input = h.element.querySelector('input[id$="-base-url"]');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, "https://other.example.test");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(verify().disabled).toBe(true);
});

test("returning to verification refreshes the list and detaches a removed profile", async () => {
  ipc.listConnectionProfiles.mockImplementation(async client => client === "codex" ? [{
    id: "one", name: "Saved", profile: { base_url: "https://saved.example.test", model: "saved-model" },
  }] : []);
  const h = await mount(useWorkbench, true, (w, active) => (
    <VerificationPanel active={active} verification={w.verification} privacyMode={false} />
  ));
  const trigger = () => h.element.querySelector('[id$="-shortcut"]');
  await act(async () => { trigger().click(); });
  await act(async () => { [...h.element.querySelectorAll('[role="option"]')].find(o => o.textContent.includes("Saved")).click(); });
  await h.update(false);
  ipc.listConnectionProfiles.mockResolvedValue([]);
  await h.update(true);
  expect(trigger()).toBeNull();
  expect([...h.element.querySelectorAll("button")].find(b => b.textContent.includes("开始核验")).disabled).toBe(true);
  expect(ipc.verifyEndpointModels).not.toHaveBeenCalled();
});
