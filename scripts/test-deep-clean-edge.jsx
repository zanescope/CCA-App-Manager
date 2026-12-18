import React, { useState } from "react";
import { createRoot } from "react-dom/client";
import { BusyProvider } from "../src/shared/BusyButton";
import { DeepCleanSection } from "../src/features/lifecycle/DeepCleanSection";
import { applyDeepCleanPreviewResult, beginDeepCleanPreview, canExecuteDeepClean,
  clearDeepCleanPreview, createInitialDeepCleanState, portableBodyGroupId,
  switchDeepCleanApp, updateDeepCleanSelection } from "../src/features/lifecycle/deepCleanState";
import "../src/app/styles.css";

const apps = ["claude", "codex", "antigravity"];
const managed = apps.flatMap((appId) => ["one", "two"].map((id) => ({
  appId, installId: appId + id, installMethod: "portable-zip", kind: "desktop",
  installRoot: "C:/Synthetic/" + appId + "/" + id, version: "1.0",
})));
const scan = Object.fromEntries(apps.map((app) => [app, {
  detected: true, installRoot: "C:/Synthetic/" + app + "/one", installKind: "portable",
  cliDetected: app === "claude",
}]));
const summary = {
  edge: navigator.userAgent.match(/Edg\/[\d.]+/)?.[0] ?? navigator.userAgent,
  passed: [], checks: 0, syntheticPreviews: 0, executions: 0,
};
let snapshot;
let recoveryPreview;
function check(value, label) {
  if (!value) throw new Error(label);
  summary.checks++;
}
function Harness() {
  const [state, update] = useState(() => createInitialDeepCleanState());
  snapshot = state;
  const lifecycle = {
    scan, managedInstalls: managed, busyAction: false,
    deepCleanApp: state.selectedApp, deepCleanSelection: state.selection, deepCleanPlan: state.plan,
    deepCleanPreviewLoading: state.loading, deepCleanPreviewError: state.previewError,
    canConfirmDeepClean: canExecuteDeepClean(state, false),
    handleSelectDeepCleanApp: (app) => update((prev) => switchDeepCleanApp(prev, app)),
    handleUpdateDeepCleanSelection: (patch) => update((prev) => updateDeepCleanSelection(prev, patch)),
    handleCloseDeepCleanPreview: () => update(clearDeepCleanPreview),
    handlePreviewUninstall: async (id) => { recoveryPreview = id; },
    handleExecuteDeepClean: async () => { summary.executions++; },
    handlePreviewDeepClean: async (app, selection) => {
      const transition = beginDeepCleanPreview(state, app, selection);
      update(transition.state);
      const scope = transition.effectiveSelection;
      const items = managed.filter((item) => item.appId === app).map(({installId, installRoot}, index) => ({
        id: installId, category: "l1-app-body", kind: "directory", target: installRoot,
        bodyGroup: portableBodyGroupId(installRoot), label: index ? "保留目标" : "冲突目标",
        detail: "合成测试", bytes: 10,
        willRemove: scope.selectedL1Targets?.includes(portableBodyGroupId(installRoot)) ?? false,
      }));
      items.push({ id: "history", category: "l4-user-data", kind: "directory",
        target: "C:/Synthetic/history", label: "合成记录", detail: "仅内存对象", bytes: 10,
        willRemove: scope.includeL4UserData });
      const plan = {
        app, mode: scope.mode, effectiveSelection: scope, items,
        protectedItems: [], advisories: [], runningProcesses: [],
        removeItemCount: items.filter((item) => item.willRemove).length,
        totalRemoveBytes: 10, totalDiscoveredBytes: 30,
        l4ConfirmationRequired: scope.includeL4UserData,
        planDigest: "fixture-" + (++summary.syntheticPreviews),
        interruptedInstallId: items[0].willRemove ? items[0].id : undefined,
        blockingReasons: items[0].willRemove ? ["合成冲突 C:\\Users\\SyntheticUser\\history"] : [],
      };
      await Promise.resolve();
      update((prev) => applyDeepCleanPreviewResult(prev, transition.requestSeq, plan));
    },
  };
  return <BusyProvider><DeepCleanSection lifecycle={lifecycle} privacyMode={true}/></BusyProvider>;
}

const tick = () => new Promise((resolve) => setTimeout(resolve, 32));
const button = (label) => [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === label);
const execute = () => button("确认卸载并清理");
const l4 = () => document.querySelector(".clean-danger-row input");
const consent = () => document.querySelector(".tier-card.danger-active.mt-sm input");
async function press(el, label) {
  check(el && !el.disabled && el.getClientRects().length > 0, "cannot click " + label);
  el.click();
  await tick();
}
async function run() {
  check(!("__TAURI_INTERNALS__" in window), "unexpected Tauri runtime");
  createRoot(document.getElementById("root")).render(<Harness/>);
  await tick();
  for (const [index, app] of apps.entries()) {
    if (index) await press(document.querySelectorAll('[role="tab"]')[index], "tab " + app);
    check(snapshot.selectedApp === app && snapshot.selection.mode === "clean-traces-only", "app safe default " + app);
    check(!l4().checked && !snapshot.plan, "stale preview " + app);
    await press(document.querySelectorAll('[role="radio"]')[3], "uninstall preset");
    check(snapshot.selection.selectedL1Targets.length === 2 && !snapshot.selection.selectedL1Targets.includes("cli"), "explicit desktop targets");
    await press(button("扫描待卸载与清理项"), "preview");
    check(document.querySelector('[role="alert"]')?.textContent.includes("合成冲突"), "missing blocker");
    check(!document.getElementById("root").textContent.includes("SyntheticUser"), "privacy leak");
    await press(button("查看中断的卸载计划"), "recovery preview");
    check(recoveryPreview === app + "one", "wrong interrupted installation");
    check(execute()?.disabled, "blocked execute");
    execute().click();
    check(summary.executions === 0, "executed blocked plan");
    await press(document.querySelector('input[aria-label="勾选卸载 冲突目标"]'), "adjust blocked target");
    check(!document.querySelector('[role="alert"]') && execute()?.disabled === false, "unblocked clean");
    check(snapshot.selection.selectedL1Targets.length === 1 && !snapshot.selection.includeL4UserData, "unblocked without L4");
    await press(l4(), "L4");
    check(!snapshot.plan && !execute(), "L4 invalidates old plan");
    await press(button("扫描待卸载与清理项"), "preview L4");
    check(!consent()?.checked && execute()?.disabled, "L4 gate");
    await press(consent(), "L4 explicit second confirm");
    check(consent().checked && !execute().disabled, "L4 unlock");
    await press(button("扫描待卸载与清理项"), "refresh preview");
    check(!consent().checked && execute().disabled, "fresh L4 confirmation");
    await press(button("收起清单"), "dismiss");
    check(!snapshot.plan && !l4().checked && !snapshot.selection.confirmL4DataLoss, "dismiss clears consent");
    summary.passed.push(app);
  }
  check(summary.executions === 0 && !window.__ipcCalled, "unexpected call");
  summary.result = "PASS";
}
run().catch((err) => {
  summary.result = "FAIL";
  summary.error = String(err.message);
}).finally(() => {
  const report = document.createElement("pre");
  report.id = "edge-clean-report";
  report.textContent = JSON.stringify(summary);
  document.body.replaceChildren(report);
});
