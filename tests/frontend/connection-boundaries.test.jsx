import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { BusyProvider } from "../../src/shared/BusyButton";
import * as ipc from "../../src/shared/ipc";
import { ClientPortalPage } from "../../src/features/connections/ClientPortalPage";
import { ConnectionsPage } from "../../src/features/connections/ConnectionsPage";
import { CcSwitchImportDialog } from "../../src/features/connections/CcSwitchImportDialog";
import { ConnectionVerifyDialog } from "../../src/features/connections/ConnectionVerifyDialog";
import { SyncProfilesDialog } from "../../src/features/connections/SyncProfilesDialog";
import { operationError } from "../../src/features/connections/operationError";
import { useCopyFeedback } from "../../src/shared/useCopyFeedback";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let root, container;
const render = content => act(async () => root.render(<BusyProvider>{content}</BusyProvider>));
const button = text => [...container.querySelectorAll("button")].find(node => node.textContent === text);
const click = node => act(async () => node.click());
const fill = (node, text) => act(async () => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(node, text);
  node.dispatchEvent(new Event("input", { bubbles: true }));
});

beforeEach(() => {
  vi.resetAllMocks();
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ allowCustomEndpoints: true, presets: [] });
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Official", recoveryPending: false });
  ipc.listConnectionProfiles.mockResolvedValue([]);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

test("switching Claude tabs keeps keyboard focus on the replacement tab and clears the detached secret", async () => {
  await render(<FlavorProvider>
    <ConnectionsPage privacyMode={false} allowedClients={["claude-desktop", "claude-code"]} />
  </FlavorProvider>);
  const oldInput = container.querySelector("#connection-api-key");
  await fill(oldInput, "fixture-token");
  const first = container.querySelector('[role="tab"]');
  first.focus();
  await act(async () => first.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true })));
  expect(document.activeElement).toBe(container.querySelector('[role="tab"][aria-selected="true"]'));
  expect(document.activeElement.textContent).toBe("Claude Code");
  expect(oldInput.value).toBe("");
  expect(container.querySelector("#connection-api-key").value).toBe("");
});

test("a name entered before the secret cannot be sent as public data when the key is short", async () => {
  await render(<FlavorProvider><ConnectionsPage privacyMode={false} lockedClient="codex" /></FlavorProvider>);
  await fill(container.querySelector("#connection-profile-name"), "label-abc123");
  await fill(container.querySelector("#connection-url"), "https://provider.example.test");
  await fill(container.querySelector("#connection-model"), "fixture");
  await fill(container.querySelector("#connection-api-key"), "abc123");
  await click(button("保存配置"));
  expect(ipc.stageConnectionProvider).not.toHaveBeenCalled();
  expect(container.querySelector("#connection-profile-name").value).toBe("");
  expect(container.querySelector("#connection-api-key").value).toBe("");
});

test("a replaced credential invalidates the previous balance even with the same profile ID and masked hint", async () => {
  const baseUrl = "https://provider.example.test";
  const row = { id: "same-id", name: "Profile", keyHint: "sk-abcd...wxyz", profile: { base_url: baseUrl, model: "demo" } };
  ipc.getBuildFlavor.mockResolvedValue({
    flavorId: "custom", presets: [{ id: "preset", baseUrl, model: "demo" }],
    clientPortal: { balanceEnabled: true, clients: { codex: true } },
  });
  ipc.listConnectionProfiles.mockResolvedValueOnce([{ ...row, verificationRevision: "first" }])
    .mockResolvedValue([{ ...row, verificationRevision: "second" }]);
  const stale = Promise.withResolvers();
  ipc.queryProfileBalance.mockReturnValueOnce(stale.promise).mockResolvedValue(9.25);
  await render(<FlavorProvider><ConnectionsPage privacyMode={false} lockedClient="codex" /></FlavorProvider>);
  expect(ipc.queryProfileBalance).toHaveBeenCalledOnce();
  await click(button("刷新状态"));
  await act(async () => stale.resolve(100.01));
  expect(ipc.queryProfileBalance).toHaveBeenCalledTimes(2);
  expect(container.textContent).toContain("余额 ¥9.25");
  expect(container.innerHTML).not.toContain("100.01");
});

test("a dismissed CC Switch save cannot close a newer dialog or overwrite the selected profile", async () => {
  const saved = Promise.withResolvers();
  ipc.getCcSwitchImportEnabled.mockResolvedValue(true);
  ipc.getCcSwitchDefaultStatus.mockResolvedValue(true);
  ipc.importProvidedProfile.mockReturnValue(saved.promise);
  const trigger = React.createRef();
  const onClose = vi.fn(), onImported = vi.fn();
  const checkDescription = () => {
    const id = container.querySelector('[role="dialog"]').getAttribute("aria-describedby");
    expect(container.querySelectorAll('[id="' + id + '"]')).toHaveLength(1);
  };
  await render(<CcSwitchImportDialog client="codex" trigger={trigger} onClose={onClose} onImported={onImported} />);
  checkDescription();
  const field = container.querySelector("input");
  await fill(field, "ccswitch://v1/import?" + new URLSearchParams({
    resource: "provider", app: "codex", endpoint: "https://provider.example.test", model: "demo", apiKey: "fixture-key",
  }));
  await click(button("导入配置"));
  expect(ipc.importProvidedProfile).toHaveBeenCalledOnce();
  await click(button("×"));
  await render(<SyncProfilesDialog client="codex" clientName="Codex" trigger={trigger} onClose={onClose} />);
  checkDescription();
  await act(async () => saved.resolve("old-profile"));
  expect(onImported).not.toHaveBeenCalled();
  expect(onClose).toHaveBeenCalledOnce();
  expect(field.value).toBe("");
});

test.each(["success", "failure"])("a late portal export %s cannot replace another client's feedback", async outcome => {
  const earlier = Promise.withResolvers();
  ipc.exportClientPortalPackage.mockReturnValueOnce(earlier.promise).mockResolvedValueOnce("claude.mcpb");
  await render(<ClientPortalPage
    portal={{ displayName: "Fixture", actions: [] }}
    available={["codex", "claude"]}
    privacyMode={false}
  />);
  await click(button("保存入口安装包"));
  await click(container.querySelector('[role="tab"][data-value="claude"]'));
  await click(button("保存入口安装包"));
  await act(async () => {
    if (outcome === "success") earlier.resolve("codex.zip");
    else earlier.reject(new Error("private failure"));
  });
  expect(container.textContent).toContain("claude.mcpb");
  expect(container.textContent).not.toContain("codex.zip");
  expect(container.querySelector('[role="alert"]')).toBeNull();
});

test("precondition fallback ignores inherited property names in IPC diagnostics", () => {
  const fallback = operationError({ code: "precondition_failed" });
  for (const value of ["constructor", "__proto__", "toString"]) {
    expect(operationError({ code: "precondition_failed", message: value, reason: value })).toBe(fallback);
  }
  expect(operationError({ code: "precondition_failed", reason: "config_drift" })).toContain("本地配置");
});

test.each([null, "auth-rejected", "invalid-payload", "empty-model-list", "redirect-blocked"])(
  "connection verification masks diagnostic text for evidence %s", async authEvidence => {
    const warning = {
      commitMode: "save", clientName: "Codex", providerHost: "internal.example",
      reason: "核验失败 https://internal.example/v1", authEvidence,
      syncWarning: "同步失败 /Users/sensitive-profile/shared/file", saving: false,
    };
    const view = privacyMode => <ConnectionVerifyDialog warning={warning} privacyMode={privacyMode}
      onConfirm={() => {}} onCancel={() => {}} />;
    await render(view(false));
    expect(document.body.textContent).toContain("https://internal.example/v1");
    expect(document.body.textContent).toContain("sensitive-profile");
    await render(view(true));
    expect(document.body.textContent).toContain("验证结果");
    expect(document.body.innerHTML).not.toMatch(/internal\.example|sensitive-profile/);
  },
);

test("ConnectionVerifyDialog keeps focus out of the background opener while saving", async () => {
  const opener = document.createElement("button");
  opener.textContent = "opener";
  document.body.append(opener);
  opener.focus();
  const baseWarning = {
    commitMode: "save",
    clientName: "Codex",
    syncedClientName: null,
    providerHost: "provider.example.test",
    reason: "验证未通过",
    statusCode: 404,
    authEvidence: null,
    syncWarning: null,
    saving: false,
  };
  try {
    await render(<ConnectionVerifyDialog warning={baseWarning} privacyMode={false} onConfirm={() => {}} onCancel={() => {}} />);
    expect(document.activeElement).not.toBe(opener);
    await render(<ConnectionVerifyDialog warning={{ ...baseWarning, saving: true }} privacyMode={false} onConfirm={() => {}} onCancel={() => {}} />);
    expect(document.activeElement).not.toBe(opener);
    await render(<ConnectionVerifyDialog warning={null} privacyMode={false} onConfirm={() => {}} onCancel={() => {}} />);
    expect(document.activeElement).toBe(opener);
  } finally {
    opener.remove();
  }
});

test("useCopyFeedback ignores stale clipboard resolution after clear", async () => {
  const originalClipboard = navigator.clipboard;
  const deferred = Promise.withResolvers();
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: vi.fn(() => deferred.promise) },
  });
  let api;
  function Harness() {
    api = useCopyFeedback(500);
    return <span>{api.copiedKey ?? "none"}</span>;
  }
  try {
    await render(<Harness />);
    let copyPromise;
    await act(async () => {
      copyPromise = api.copy("url", "https://example.test");
      api.clear();
    });
    await act(async () => {
      deferred.resolve();
      await copyPromise;
    });
    expect(container.textContent).toBe("none");
  } finally {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: originalClipboard });
  }
});
