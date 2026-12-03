import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { BusyButton, BusyProvider } from "../../src/shared/BusyButton";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { WorkbenchHeader } from "../../src/app/WorkbenchHeader";
import { OperationProgressBar } from "../../src/app/OperationProgressBar";
import { LocalizationPage } from "../../src/features/localization/LocalizationPage";
import { useLocalization } from "../../src/features/localization/useLocalization";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let root;
let container;
beforeEach(() => {
  vi.resetAllMocks();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

test("buttons share an in-flight key across unmount, allow unrelated actions, and release after completion", async () => {
  const task = Promise.withResolvers();
  const first = vi.fn(() => task.promise);
  const other = vi.fn(async () => {});
  const view = (tab) => <BusyProvider><div key={tab}>
    <BusyButton busyKey="install" onAction={first}>安装</BusyButton>
    <BusyButton busyKey="refresh" onAction={other}>刷新</BusyButton>
  </div></BusyProvider>;
  await act(async () => root.render(view("one")));
  await act(async () => { container.firstChild.firstChild.click(); container.firstChild.firstChild.click(); });
  await act(async () => root.render(view("two")));
  expect(container.querySelector("button").disabled).toBe(true);
  await act(async () => container.querySelectorAll("button")[1].click());
  expect(first).toHaveBeenCalledTimes(1);
  expect(other).toHaveBeenCalledTimes(1);
  await act(async () => task.resolve());
  expect(container.querySelector("button").disabled).toBe(false);
});

test("header reads the neutral default and the supplied distribution identity", async () => {
  const header = <WorkbenchHeader privacy={{ hidden: false, label: "隐私模式：已关闭", disabled: false, onClick: () => {} }}
    scanning={false} onRescan={async () => {}} />;
  await act(async () => root.render(header));
  expect(container.querySelector("h1").textContent).toContain("CCA-App-Manager");
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ branding: { appName: "Fixture Workbench" } });
  await act(async () => root.render(<FlavorProvider>{header}</FlavorProvider>));
  expect(container.querySelector("h1").textContent).toContain("Fixture Workbench");
});

function SidebarSetupFixture({ kind = "portable", onStatus, refreshAll }) {
  const scan = {
    os: "windows",
    codex: { detected: true, installKind: kind, installRoot: "D:/private-user/portable",
      asarPath: "D:/private-user/portable/resources/app.asar", notes: [] },
    claude: { detected: false, notes: [] },
    antigravity: { detected: false, notes: [] },
  };
  const actions = useLocalization({ onStatus, refreshAll });
  return <LocalizationPage scan={scan} privacyMode={true} actions={actions} handleCodexPortableClone={vi.fn()} />;
}

test("the Codex account setup only appears in opted-in editions on Windows portable copies", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  const optedIn = { flavorId: "fixture", clientPortal: { codexInProcessSidebar: true } };
  for (const [flavor, kind, visible] of [
    [{ ...optedIn, flavorId: "community" }, "portable", false],
    [{ ...optedIn, clientPortal: { codexInProcessSidebar: false } }, "portable", false],
    [optedIn, "msix-store", false],
    [optedIn, "portable", true],
  ]) {
    ipc.getBuildFlavor.mockResolvedValue(flavor);
    await act(async () => root.render(<FlavorProvider key={JSON.stringify([flavor, kind])}>
      <BusyProvider><SidebarSetupFixture kind={kind} /></BusyProvider>
    </FlavorProvider>));
    expect(container.textContent.includes("预览安装账户侧栏")).toBe(visible);
  }
});

test("Codex account setup previews, masks the target and applies only the latest approved action", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "fixture", clientPortal: { codexInProcessSidebar: true } });
  const refreshAll = vi.fn(async () => {});
  const onStatus = vi.fn();
  const asarPath = "D:/private-user/portable/resources/app.asar";
  ipc.invokeCommand.mockImplementation(async (command, args) => {
    if (command === "preview_codex_account_sidebar") return {
      version: "26.1120.6357.0", action: args.action, installRoot: "D:/private-user/portable",
      providerOrigin: args.action === "install" ? "https://api.example.com" : null,
      confirmation: "fixture-" + args.action,
    };
    if (command !== "apply_codex_account_sidebar") throw new Error(command);
  });
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <SidebarSetupFixture onStatus={onStatus} refreshAll={refreshAll} />
  </BusyProvider></FlavorProvider>));
  const click = async (label) => {
    const button = [...container.querySelectorAll("button")].find((button) => button.textContent === label);
    expect(button).toBeDefined();
    await act(async () => button.click());
  };
  await click("预览安装账户侧栏");
  expect(container.textContent).toContain("26.1120.6357.0");
  expect(container.querySelector('[aria-label="Codex 原侧栏账户入口"]').textContent).not.toContain("private-user");
  expect(ipc.invokeCommand).toHaveBeenNthCalledWith(1, "preview_codex_account_sidebar", { asarPath, action: "install" });
  await click("取消");
  expect(ipc.invokeCommand).toHaveBeenCalledTimes(1);
  await click("预览移除账户侧栏");
  await click("确认移除");
  expect(ipc.invokeCommand).toHaveBeenLastCalledWith("apply_codex_account_sidebar", {
    asarPath, action: "remove", confirmation: "fixture-remove",
  });
  expect(refreshAll).toHaveBeenCalledWith(true);
  expect(onStatus).toHaveBeenLastCalledWith("已移除账户入口并还原 Codex 原版文件。");
});

test("a remounted workbench attaches to progress, rejects stale snapshots, and honors the commit boundary", async () => {
  const old = Promise.withResolvers();
  let changed;
  const stop = vi.fn();
  ipc.listenOperationProgress.mockImplementation(async (handler) => { changed = handler; return stop; });
  const snapshot = (phase, cancellable) => ({
    busy: true, phase, activeCount: 1, progress: {
      operationId: "download-1", operationKind: "catalog-download", phase, cancellable,
      completedBytes: 50, totalBytes: 100, revision: 2,
    },
  });
  ipc.getOperationSnapshot.mockReturnValueOnce(old.promise).mockResolvedValue(snapshot("downloading", true));
  await act(async () => root.render(<OperationProgressBar />));
  await act(async () => changed());
  expect(container.querySelector("progress").value).toBe(50);
  await act(async () => old.resolve({ busy: false, phase: "idle", activeCount: 0 }));
  expect(container.querySelector("button").textContent).toBe("取消此操作");
  ipc.cancelOperation.mockResolvedValue("past-boundary");
  ipc.getOperationSnapshot.mockResolvedValue(snapshot("committing", false));
  await act(async () => container.querySelector("button").click());
  expect(ipc.cancelOperation).toHaveBeenCalledWith("download-1");
  expect(container.textContent).toContain("提交中");
  expect(container.textContent).toContain("已越过可取消阶段");
  expect(container.querySelector("button")).toBeNull();
  await act(async () => root.render(null));
  expect(stop).toHaveBeenCalledTimes(1);
  await act(async () => root.render(<OperationProgressBar />));
  expect(container.textContent).toContain("提交中");
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(container.textContent).toBe("");
});

