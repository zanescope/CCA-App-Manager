import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as ipc from "../../src/shared/ipc";
import { DeepCleanSection } from "../../src/features/lifecycle/DeepCleanSection";
import { useCleanupActions } from "../../src/features/lifecycle/useCleanupActions";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const record = {
  appId: "claude", installId: "claude-native", installMethod: "native-installer",
  installRoot: "C:/private-fixture/native-products/claude", version: "1.0.0",
};
const interrupted = {
  ...record,
  resumingInterruptedTx: true, filesAlreadyDeleted: false, planDigest: "fixture",
  effectiveSelection: {includeL2ToolState:false, includeL3Caches:false, includeL4UserData:false, confirmL4DataLoss:false},
  items: [{tier:"l1-app-body",path:record.installRoot,bytes:0,willRemove:true}],
  l4ConfirmationRequired:false, totalRemoveBytes:0,
};
let actions, root, container;
const status = vi.fn();
const refresh = vi.fn();
const button = text => [...container.querySelectorAll("button")].find(el=>el.textContent===text);
async function click(text) {
  const target = button(text);
  expect(target).toBeDefined();
  expect(target.disabled).toBe(false);
  await act(async () => target.click());
}
function Fixture({ os = "windows", records = [record] }) {
  actions = useCleanupActions({
    managedInstalls: records,
    beginBusy: vi.fn(), endBusy: vi.fn(), isClientBusy: () => false,
    setStatusMessage: status, refreshAll: refresh, maybePromptProcessClose: () => false,
  });
  const lifecycle = {
    ...actions, managedInstalls: records, busyAction: false,
    scan: {os, arch:"x86_64", claude:{detected:false}, codex:{detected:false}, antigravity:{detected:false}},
  };
  return <DeepCleanSection lifecycle={lifecycle} embedded lockedApp="claude" privacyMode />;
}

beforeEach(() => {
  vi.resetAllMocks();
  container = document.createElement("div");
  root = createRoot(container);
  ipc.previewDeepClean.mockImplementation(async (app, effectiveSelection) => ({
    app, mode:effectiveSelection.mode, effectiveSelection, items:[], protectedItems:[], advisories:[],
    installedDetected:false, runningProcesses:[], removeItemCount:0, totalRemoveBytes:0, totalDiscoveredBytes:0,
    l4ConfirmationRequired:false, blockingReasons:["请先核对原计划"], interruptedInstallId:record.installId,
    planDigest:"pending-fixture",
  }));
});
afterEach(async () => { await act(async () => root.unmount()); });

test.each(["windows", "macos", "linux"])("native recovery is a reviewed continuation with manual retry on %s", async os => {
  await act(async () => root.render(<Fixture os={os} />));
  await act(async () => actions.handlePreviewDeepClean());
  expect(button("预览卸载清单")).toBeUndefined();
  ipc.previewUninstallPlan.mockRejectedValueOnce({code:"precondition_failed",message:"读取失败"}).mockResolvedValue(interrupted);
  await click("查看中断的卸载计划");
  expect(ipc.previewUninstallPlan).toHaveBeenCalledTimes(1);
  expect(button("继续完成上次卸载")).toBeUndefined();
  await click("查看中断的卸载计划");
  expect(ipc.previewUninstallPlan).toHaveBeenLastCalledWith(record.installId,expect.any(Object));
  expect(container.textContent).toContain("系统安装版卸载恢复");
  expect(container.textContent).not.toContain("native-products");
  expect(container.textContent).not.toContain("便携副本卸载恢复");
  expect(button("确认执行卸载")).toBeUndefined();
  expect(ipc.executeUninstallPlan).not.toHaveBeenCalled();
  ipc.executeUninstallPlan.mockRejectedValueOnce({code:"precondition_failed",message:"尚未离场"})
    .mockResolvedValueOnce({installId:record.installId,removedPaths:[],preservedUserData:[]});
  await click("继续完成上次卸载");
  expect(ipc.executeUninstallPlan).toHaveBeenCalledTimes(1);
  expect(button("继续完成上次卸载")).toBeUndefined();
  await click("查看中断的卸载计划");
  expect(ipc.executeUninstallPlan).toHaveBeenCalledTimes(1);
  await click("继续完成上次卸载");
  expect(ipc.executeUninstallPlan).toHaveBeenCalledTimes(2);
  expect(ipc.executeUninstallPlan).toHaveBeenLastCalledWith(record.installId,interrupted,interrupted.effectiveSelection);
  expect(button("查看中断的卸载计划")).toBeUndefined();
  expect(ipc.executeDeepClean).not.toHaveBeenCalled();
  expect(refresh).toHaveBeenCalledTimes(1);
});

test("a stale native preview, wrong app, or non-recovery cannot become an uninstall action", async () => {
  await act(async () => root.render(<Fixture />));
  await act(async () => actions.handlePreviewDeepClean());
  for (const plan of [
    {...interrupted, appId:"codex"}, {...interrupted, resumingInterruptedTx:false},
    {...interrupted, installMethod:"portable-zip"},
  ]) {
    ipc.previewUninstallPlan.mockResolvedValueOnce(plan);
    await click("查看中断的卸载计划");
    expect(button("继续完成上次卸载")).toBeUndefined();
    expect(button("确认执行卸载")).toBeUndefined();
    expect(button("查看中断的卸载计划")).toBeDefined();
  }
  ipc.previewUninstallPlan.mockResolvedValueOnce(interrupted);
  await click("查看中断的卸载计划");
  await act(async () => actions.handleCloseDeepCleanPreview());
  expect(button("继续完成上次卸载")).toBeUndefined();
  expect(ipc.executeUninstallPlan).not.toHaveBeenCalled();
});

test("an interrupted portable plan survives a missing or independently refreshed cleanup preview", async () => {
  const portable = { ...record, installMethod:"portable-zip", installId:"claude-copy", installRoot:"C:/Fixture/portable" };
  await act(async () => root.render(<Fixture records={[portable,record]} />));
  ipc.previewUninstallPlan.mockResolvedValue({...interrupted,...portable});
  await act(async () => actions.handlePreviewUninstall(portable.installId));
  expect(container.textContent).toContain("便携副本卸载恢复");
  expect(button("继续完成上次卸载")).toBeDefined();
  await act(async () => actions.handlePreviewDeepClean());
  expect(button("继续完成上次卸载")).toBeDefined();
  expect(button("查看中断的卸载计划")).toBeDefined();
  expect(container.textContent).not.toContain("系统安装版卸载恢复");
  await act(async () => actions.handleCloseDeepCleanPreview());
  expect(button("继续完成上次卸载")).toBeDefined();
  ipc.previewUninstallPlan.mockResolvedValueOnce({...interrupted,...portable,appId:"codex"});
  await act(async () => actions.handlePreviewUninstall(portable.installId));
  expect(button("继续完成上次卸载")).toBeUndefined();
  expect(ipc.executeUninstallPlan).not.toHaveBeenCalled();
});

test.each(["D:/selected/private-copy", undefined])("cleanup confirmation uses only the blocking copy %s from the preview", async runningInstallRoot => {
  const handlePreviewDeepClean = vi.fn();
  const selection = {
    mode: "uninstall-and-clean", includeL1AppBody: true,
    selectedL1Targets: ["portable:d:/selected/private-copy"],
  };
  const plan = {
    app: "antigravity", mode: selection.mode, effectiveSelection: selection,
    installedDetected: true, runningProcesses: ["Antigravity.exe"], runningInstallRoot,
    items: [{ id: "copy", category: "l1-app-body", kind: "directory", bodyGroup: selection.selectedL1Targets[0],
      label: "便携副本", target: "D:/selected/private-copy", willRemove: true, bytes: 10 }],
    protectedItems: [], advisories: [], removeItemCount: 1, totalRemoveBytes: 10, totalDiscoveredBytes: 10,
    l4ConfirmationRequired: false, planDigest: "target-only",
  };
  const lifecycle = {
    scan: { os: "windows", antigravity: { detected: true, installRoot: "C:/unselected", installKind: "windows-user" } },
    deepCleanApp: plan.app, deepCleanSelection: selection, deepCleanPlan: plan,
    busyAction: false, managedInstalls: [], handlePreviewDeepClean,
  };
  await act(async () => root.render(<DeepCleanSection privacyMode lifecycle={lifecycle} />));
  const request = button("关闭 Antigravity 并重新扫描");
  if (!runningInstallRoot) {
    expect(request?.disabled ?? true).toBe(true);
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
    return;
  }
  await click("关闭 Antigravity 并重新扫描");
  expect(container.querySelector('[role="alertdialog"]').textContent).not.toContain("private-copy");
  await click("关闭并重新扫描");
  expect(ipc.closeAppProcesses).toHaveBeenCalledExactlyOnceWith("antigravity", runningInstallRoot);
  expect(handlePreviewDeepClean).toHaveBeenCalledWith("antigravity", selection);
});
