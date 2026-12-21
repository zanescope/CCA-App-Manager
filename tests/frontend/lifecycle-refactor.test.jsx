import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { InstallerCatalogSection } from "../../src/features/lifecycle/InstallerCatalogSection";
import { useLifecycle } from "../../src/features/lifecycle/useLifecycle";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let lifecycle, container, root;
const onStatus = vi.fn();
const button = (label) => [...container.querySelectorAll("button")].find((b) => b.textContent === label);

function Harness({ privacyMode = false }) {
  lifecycle = useLifecycle({
    onStatus,
    getStatusGeneration: () => 0,
    clearOwnedStatus: () => {},
    refreshAuditLogs: async () => {},
  });
  return <InstallerCatalogSection lifecycle={lifecycle} privacyMode={privacyMode} />;
}

beforeEach(async () => {
  window.localStorage.clear();
  vi.resetAllMocks();
  container = document.createElement("div");
  root = createRoot(container);
  ipc.scanAllApps.mockResolvedValue({
    os: "windows", arch: "x86_64",
    codex: { detected: true }, claude: { detected: true }, antigravity: { detected: false },
  });
  ipc.listManagedInstallations.mockResolvedValue([
    { installId: "a", appId: "claude-desktop" },
    { installId: "b", appId: "codex" },
  ]);
  ipc.previewUninstallPlan.mockImplementation(async (installId, effectiveSelection) => ({
    installId, appId: installId === "a" ? "claude" : "codex-desktop", effectiveSelection, items: [],
  }));
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  await act(async () => root.render(<Harness />));
  await act(async () => {
    lifecycle.setArchivePath("C:/first.zip");
    lifecycle.setExpectedSha256("a".repeat(64));
    lifecycle.setAcceptUnverifiedUpgrade(true);
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
});

test.each(["before", "during", "unchanged"])(
  "manual import may only retry the unchanged request (%s process shutdown)",
  async (when) => {
    ipc.importLocalCodexArchive.mockRejectedValueOnce({ code: "process_running", message: "Codex.exe" });
    await act(async () => lifecycle.handleImportCodexArchive());
    expect(lifecycle.runningProcessPrompt?.client).toBe("codex");
    expect(lifecycle.acceptUnverifiedUpgrade).toBe(false);
    if (when === "before") {
      // Tauri can receive a file drop even while the confirmation dialog is open.
      await act(async () => lifecycle.setArchivePath("C:/other.zip"));
    } else if (when === "during") {
      ipc.closeAppProcesses.mockImplementationOnce(async () => lifecycle.setDestRoot("C:/other"));
    }
    await act(async () => lifecycle.confirmCloseAndContinue());
    expect(ipc.closeAppProcesses).toHaveBeenCalledTimes(when === "before" ? 0 : 1);
    expect(ipc.importLocalCodexArchive).toHaveBeenCalledTimes(when === "unchanged" ? 2 : 1);
    if (when === "unchanged") {
      expect(ipc.importLocalCodexArchive.mock.calls[1]).toEqual(ipc.importLocalCodexArchive.mock.calls[0]);
    } else {
      expect(onStatus.mock.calls.at(-1)[0]).toContain("导入");
    }
  },
);

test.each(["a", "b"])("Codex installation only dismisses its own uninstall preview (%s)", async (id) => {
  await act(async () => lifecycle.handlePreviewUninstall(id));
  const preview = lifecycle.uninstallPlan;
  expect(preview.installId).toBe(id);
  await act(async () => lifecycle.handleImportCodexArchive());
  expect(lifecycle.uninstallPlan).toBe(id === "a" ? preview : null);
});

test("collapsing or masking a draft download source keeps the unsaved input out of the DOM", async () => {
  const form = () => container.querySelector('[aria-label="添加自定义下载源"]');
  const values = ["test mirror", "https://private.example.invalid/", "b".repeat(64)];
  await act(async () => button("添加自定义源").click());
  await act(async () => {
    form().querySelectorAll("input").forEach((input, index) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, values[index]);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  });
  await act(async () => button("收起表单").click());
  expect(form()).toBeNull();
  await act(async () => button("添加自定义源").click());
  await act(async () => root.render(<Harness privacyMode />));
  expect(form()).toBeNull();
  expect(container.innerHTML).not.toContain("private.example.invalid");
  await act(async () => root.render(<Harness />));
  expect([...form().querySelectorAll("input")].map((input) => input.value)).toEqual(values);
  expect(window.localStorage.getItem("cca.ui.catalogSources.v1")).toBeNull();
});

test("an already open source form cannot switch routes while installing", async () => {
  await act(async () => button("添加自定义源").click());
  let finish, pending;
  ipc.importLocalCodexArchive.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  await act(async () => { pending = lifecycle.handleImportCodexArchive(); });
  expect(button("保存并切换至此源").disabled).toBe(true);
  await act(async () => {
    finish({ relocalizeDetail: "OK" });
    await pending;
  });
  expect(button("保存并切换至此源").disabled).toBe(false);
});
