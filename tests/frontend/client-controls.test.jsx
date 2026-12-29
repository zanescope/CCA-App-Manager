import { SidebarClientHeroCard } from "../../src/features/localization/SidebarClientHeroCard";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import * as ipc from "../../src/shared/ipc";
import { ProcessCloseController, ProcessCloseSource } from "../../src/app/ProcessCloseController";
import { BusyProvider, useOptionalBusyStore } from "../../src/shared/BusyButton";
import { useLocalizationRecovery } from "../../src/features/localization/useLocalizationRecovery";
import { ClientLanguageAction, languageMenu } from "../../src/features/localization/ClientActions";
import { ClientLocalizationCard } from "../../src/features/localization/ClientLocalizationCard";
import { MissingPackDialog } from "../../src/features/localization/MissingPackDialog";
import { localizationAction } from "../../src/features/localization/clientMetadata";
import { useLocalization } from "../../src/features/localization/useLocalization";
import { CodexLocaleRecovery } from "../../src/features/localization/CodexLocaleRecovery";
import { closeConfirmedProcesses } from "../../src/app/closeConfirmedProcesses";
import { LinuxVaultSettings } from "../../src/features/advanced/LinuxVaultSettings";
import { formatActionLabel } from "../../src/features/audit/AuditLogPanel";
import { ClaudeTrackNotice } from "../../src/features/localization/ClaudeTrackNotice";
import { useProcessPromptQueue } from "../../src/features/lifecycle/useProcessPromptQueue";
vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let node, root, controller;
const path = "C:/client/resources/app.asar";
const scanned = {
  detected: true, installKind: "portable", installRoot: "C:/client",
  hasBackup: true, localized: true, portalInstalled: true, asarPath: path, appVersion: "2.0",
};
const capability = {
  app: "codex", installKind: scanned.installKind, installRoot: scanned.installRoot, version: scanned.appVersion,
  localizationRoute: "inPlace", canRestore: true, canBackup: true, canDisableLanguage: true,
};
const scan = { os: "windows", codex: scanned, capabilities: [capability] };
const refresh = vi.fn();
const onStatus = vi.fn();

beforeEach(() => {
  vi.resetAllMocks();
  node = document.createElement("div");
  document.body.append(node);
  root = createRoot(node);
});
afterEach(async () => {
  await act(async () => root.unmount());
  node.remove();
});

function Harness({ sidebar }) {
  controller = useLocalization({ onStatus, refreshAll: refresh });
  const language = localizationAction("codex", scan, controller);
  return <>
    <ClientLanguageAction client="codex" actions={controller} switching={false} language={language} done sidebar={sidebar} />
    {languageMenu(language, false).map(item => <button key={item.id} onClick={item.onSelect}>{item.label}</button>)}
  </>;
}

test("only the descriptor matching this installation and version can govern its controls", () => {
  const restricted = { ...capability, localizationRoute: "unavailable", localizationReason: "只读", canBackup: false };
  const current = localizationAction("codex", { ...scan, capabilities: [restricted] }, {});
  expect(current.canBackup).toBe(false);
  expect(current.canLocalize).toBe(false);
  expect(current.localizationHint).toBe("只读");
  const other = { ...restricted, installRoot: "C:/other" };
  expect(localizationAction("codex", { ...scan, capabilities: [other] }, {}).canBackup).toBe(true);
});

test.each([true, false])("a plugin-only copy exposes full restore without disabling language, sidebar=%s", async sidebar => {
  const next = {
    ...scan, codex: { ...scanned, localized: false },
    capabilities: [{ ...capability, canDisableLanguage: false }],
  };
  ipc.restoreCodexLocalization.mockResolvedValue({ localeDetail: "restored" });
  function PluginOnly() {
    const actions = useLocalization({ onStatus, refreshAll: refresh });
    const language = localizationAction("codex", next, actions);
    if (!sidebar) return <ClientLocalizationCard client="codex" actions={actions} scan={next} stepState="active" />;
    return <>
      <ClientLanguageAction client="codex" actions={actions} switching={false} language={language} done={false} sidebar />
      {languageMenu(language, false).map(item => <button key={item.id} onClick={item.onSelect}>{item.label}</button>)}
    </>;
  }
  await act(async () => root.render(<PluginOnly />));
  const button = label => [...document.querySelectorAll("button")].find(b => b.textContent.includes(label));
  expect(button("一键汉化")).toBeTruthy();
  expect(button("关闭汉化")).toBeFalsy();
  if (!sidebar) {
    const menu = node.querySelector('[aria-label="更多汉化操作"]');
    expect(menu).toBeTruthy();
    await act(async () => menu.click());
  }
  expect(button("完整还原")).toBeTruthy();
  expect(button("重新汉化")).toBeFalsy();
  await act(async () => button("完整还原").click());
  expect(ipc.restoreCodexLocalization).toHaveBeenCalledExactlyOnceWith(path);
  expect(localizationAction("codex", { ...next, capabilities: [] }, {}).canRestore).toBe(true);
});

test.each([true, false])("disable language preserves the installed plugin and full restore remains reachable, sidebar=%s", async sidebar => {
  ipc.invokeCommand.mockResolvedValue({});
  ipc.restoreCodexLocalization.mockResolvedValue({ localeDetail: "restored" });
  await act(async () => root.render(<Harness sidebar={sidebar} />));
  const button = label => [...node.querySelectorAll("button")].find(b => b.textContent.includes(label));
  expect(button("关闭汉化")).toBeTruthy();
  await act(async () => button("关闭汉化").click());
  expect(ipc.invokeCommand).toHaveBeenCalledExactlyOnceWith("disable_client_language", { app: "codex", asarPath: path });
  expect(ipc.restoreCodexLocalization).not.toHaveBeenCalled();
  expect(refresh).toHaveBeenCalledTimes(1);
  await act(async () => button("完整还原").click());
  expect(ipc.restoreCodexLocalization).toHaveBeenCalledExactlyOnceWith(path);
});

test("missing custom packs require an explicit choice and never silently substitute a built-in pack", async () => {
  ipc.invokeCommand.mockRejectedValue({
    code: "precondition_failed", message: "自定义词库快照不可用，请重新选择词库目录或切换为内置词库。",
  });
  ipc.localizeCodex.mockResolvedValue({ menuStats: { replacedCount: 1 } });
  await act(async () => root.render(<Harness />));
  await act(async () => controller.handleRemoveCodexAccountSidebar(path, scanned.installRoot));
  expect(ipc.localizeCodex).not.toHaveBeenCalled();
  expect(controller.missingPackPrompt).toMatchObject({ client: "codex", asarPath: path });
  await act(async () => controller.dismissMissingPackPrompt());
  expect(ipc.localizeCodex).not.toHaveBeenCalled();
  for (const directory of ["C:/terms", null]) {
    await act(async () => controller.handleRemoveCodexAccountSidebar(path, scanned.installRoot));
    await act(async () => controller.chooseReplacementPack(directory));
    expect(ipc.localizeCodex).toHaveBeenLastCalledWith(path, {
      locale: "zh-CN", ...(directory ? { overridePackDir: directory } : {}),
    });
    expect(controller.missingPackPrompt).toBeNull();
  }
});

test.each([false, true])("deferred automatic recovery opens the two pack choices before localization, sidebar=%s", async sidebar => {
  const report = {
    app: "codex", localization: "deferred", preferredLocale: "zh-HK",
    message: "自定义词库快照不可用，请重新选择词库目录或切换为内置词库。",
  };
  const next = {
    ...scan, codex: { ...scanned, localized: false }, capabilities: [{ ...capability, canRestore: false }],
  };
  function Recovery({ privacyMode }) {
    const actions = useLocalization({ onStatus, refreshAll: refresh });
    const language = localizationAction("codex", next, actions, report);
    return <>
      <ClientLanguageAction client="codex" actions={actions} language={language} done={false} sidebar={sidebar} />
      <MissingPackDialog actions={actions} privacyMode={privacyMode} />
    </>;
  }
  ipc.localizeCodex.mockResolvedValue({ menuStats: { replacedCount: 1 } });
  const button = text => [...node.querySelectorAll("button")].find(b => b.textContent === text);
  const show = privacyMode => act(async () => root.render(<Recovery privacyMode={privacyMode} />));
  await show(false);
  expect(button("选择词库")).toBeTruthy();
  await act(async () => button("选择词库").click());
  expect(ipc.localizeCodex).not.toHaveBeenCalled();
  expect(button("应用自定义词库").disabled).toBe(true);
  expect(button("切换为内置词库")).toBeTruthy();
  const input = node.querySelector('[role="dialog"] input');
  await act(async () => {
    Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set.call(input, "C:/private/terms");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(button("应用自定义词库").disabled).toBe(false);
  if (sidebar) {
    await act(async () => button("应用自定义词库").click());
    expect(ipc.localizeCodex).toHaveBeenCalledExactlyOnceWith(path, { locale: "zh-HK", overridePackDir: "C:/private/terms" });
  } else {
    await show(true);
    expect(node.innerHTML).not.toContain("C:/private/terms");
    expect(button("应用自定义词库").disabled).toBe(true);
    await act(async () => button("切换为内置词库").click());
    expect(ipc.localizeCodex).toHaveBeenCalledExactlyOnceWith(path, { locale: "zh-HK" });
  }
  expect(node.querySelector('[role="dialog"]')).toBeNull();
});

test("only one process dialog owns Escape and a stale button cannot confirm its successor", async () => {
  const confirm = vi.fn().mockResolvedValue(undefined);
  const cancel = vi.fn();
  const prompts = ["codex", "claude"].map(client => ({ client, clientName: client,
    installRoot: "C:/" + client, processes: [], closing: false }));
  const show = items => act(async () => root.render(<ProcessCloseController>
    {items.map(prompt => <ProcessCloseSource key={prompt.client} prompt={prompt}
      onConfirm={() => confirm(prompt.client)} onCancel={() => cancel(prompt.client)} />)}
  </ProcessCloseController>));
  await show(prompts);
  expect(node.querySelectorAll('[role="alertdialog"]')).toHaveLength(1);
  const stale = node.querySelector(".btn-primary");
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", cancelable: true })));
  expect(cancel).toHaveBeenCalledExactlyOnceWith("codex");
  await act(async () => stale.click());
  expect(confirm).not.toHaveBeenCalled();
  await show(prompts.slice(1));
  await act(async () => node.querySelector(".btn-primary").click());
  expect(confirm).toHaveBeenCalledExactlyOnceWith("claude");
});

test.each(["cancel", "retry"])("closing one copy keeps a same-key queued confirmation usable for %s", async action => {
  let recovery, release;
  const first = new Promise(resolve => { release = resolve; });
  const abort = vi.fn();
  const processError = { code: "process_running", message: "Codex 正在运行" };
  const run = vi.fn().mockRejectedValueOnce(processError).mockRejectedValueOnce(processError)
    .mockResolvedValue(undefined);
  ipc.closeAppProcesses.mockReturnValueOnce(first).mockResolvedValue(undefined);
  function Recovery() {
    recovery = useLocalizationRecovery({ setStatusMessage: vi.fn() });
    return <ProcessCloseSource prompt={recovery.runningProcessPrompt}
      onConfirm={recovery.confirmCloseAndContinue} onCancel={recovery.dismissRunningProcessPrompt} />;
  }
  await act(async () => root.render(<BusyProvider><ProcessCloseController><Recovery /></ProcessCloseController></BusyProvider>));
  for (const installRoot of ["C:/one", "C:/two"]) {
    await act(async () => {
      await recovery.runRecoverableAction({
        client: "codex", installRoot, busyKey: "codex:Restore", failurePrefix: "还原", onAbort: abort,
      }, run);
    });
  }
  const confirm = () => node.querySelector(".btn-primary");
  await act(async () => confirm().click());
  expect(ipc.closeAppProcesses).toHaveBeenCalledExactlyOnceWith("codex", "C:/one");
  expect(recovery.runningProcessPrompt.installRoot).toBe("C:/two");
  expect(confirm().disabled).toBe(true);
  await act(async () => confirm().click());
  expect(ipc.closeAppProcesses).toHaveBeenCalledTimes(1);
  if (action === "retry") {
    await act(async () => release());
    expect(confirm().disabled).toBe(false);
    await act(async () => confirm().click());
    expect(ipc.closeAppProcesses).toHaveBeenCalledTimes(2);
    expect(ipc.closeAppProcesses).toHaveBeenLastCalledWith("codex", "C:/two");
    expect(abort).not.toHaveBeenCalled();
    expect(run).toHaveBeenCalledTimes(4);
    expect(node.querySelector('[role="alertdialog"]')).toBeNull();
    return;
  }
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key:"Escape", cancelable:true })));
  expect(abort).toHaveBeenCalledTimes(1);
  expect(node.querySelector('[role="alertdialog"]')).toBeNull();
  await act(async () => release());
  expect(ipc.closeAppProcesses).toHaveBeenCalledTimes(1);
  expect(run).toHaveBeenCalledTimes(3);
});

test("a removed process confirmation cannot target a different physical copy", async () => {
  const confirm = vi.fn();
  const show = installRoot => act(async () => root.render(<ProcessCloseController>
    <ProcessCloseSource prompt={{ client: "codex", clientName: "Codex", installRoot, processes: [], closing: false }}
      onConfirm={async () => confirm(installRoot)} onCancel={vi.fn()} />
  </ProcessCloseController>));
  await show("C:/one");
  const stale = node.querySelector(".btn-primary");
  await show("C:/two");
  await act(async () => stale.click());
  expect(confirm).not.toHaveBeenCalled();
  await act(async () => node.querySelector(".btn-primary").click());
  expect(confirm).toHaveBeenCalledExactlyOnceWith("C:/two");
});

test("same-frame busy admission cannot consume the pending process confirmation", async () => {
  const key = "codex:Restore";
  const prompt = { client: "codex", clientName: "Codex", installRoot: "C:/one", processes: [], closing: false, busyKey: key };
  const confirm = vi.fn();
  let store, release;
  const occupied = new Promise(resolve => { release = resolve; });
  function Request() {
    store = useOptionalBusyStore();
    return <ProcessCloseSource prompt={prompt} onConfirm={confirm} onCancel={vi.fn()} />;
  }
  await act(async () => root.render(<BusyProvider><ProcessCloseController><Request /></ProcessCloseController></BusyProvider>));
  const button = node.querySelector(".btn-primary");
  await act(async () => {
    void store.run(key, () => occupied);
    button.click();
  });
  expect(confirm).not.toHaveBeenCalled();
  await act(async () => release());
  await act(async () => node.querySelector(".btn-primary").click());
  expect(confirm).toHaveBeenCalledTimes(1);
});

test.each(["L0","L1","L2"])("main language card shows scoped %s results with explicit full restore on skips",async level=>{
  const actions={ handleRestore:vi.fn(), handleDisableLanguage:vi.fn() };
  const compatibility={app:"codex", probeLevel:level, skippedEnhancements: level==="L2"?["原生菜单","用量菜单"]:undefined};
  await act(async()=>root.render(<ClientLocalizationCard client="codex" actions={actions} scan={scan} compatibility={compatibility} stepState="done" />));
  expect(node.textContent).toContain(level);
  if(level==="L2"){
    expect(node.textContent).toContain("已跳过原生菜单、用量菜单");
    expect(node.textContent).toContain("关闭汉化");
    const restore=[...node.querySelectorAll("button")].find(b=>b.textContent==="一键完整还原");
    await act(async()=>restore.click());
    expect(actions.handleRestore).toHaveBeenCalledExactlyOnceWith("codex",path,scanned.installRoot);
    expect(actions.handleDisableLanguage).not.toHaveBeenCalled();
  }
});

test("sidebar shows probe details only for the selected build",async()=>{
  const compatibility={app:"codex",version:"2.0",probeLevel:"L2",skippedEnhancements:["原生菜单"]};
  const render=version=>act(async()=>root.render(
    <SidebarClientHeroCard client="codex" actions={{}} lifecycle={{compatibility:{report:{clients:[{...compatibility,version}]}}}}
      privacyMode={false} scan={scan} handleCodexPortableClone={vi.fn()} />));
  await render("2.0");
  expect(node.textContent).toContain("已跳过原生菜单");
  expect(node.textContent).toContain("一键完整还原");
  await render("2.1");
  expect(node.textContent).not.toContain("已跳过原生菜单");
});


test("locale recovery binds explicit confirmation to this copy and hides its path", async () => {
  const resolve=vi.fn();
  const show=installRoot=><CodexLocaleRecovery privacyMode installRoot={installRoot} resolve={resolve}/>;
  await act(async()=>root.render(show(path)));
  await act(async()=>node.querySelector("button").click());
  expect(document.body.textContent).not.toContain(path);
  await act(async()=>root.render(show("another")));
  expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  expect(resolve).not.toHaveBeenCalled();
  await act(async()=>node.querySelector("button").click());
  await act(async()=>document.querySelector('[role="alertdialog"] .btn-primary').click());
  expect(resolve).toHaveBeenCalledExactlyOnceWith("another");
});
test("an ambiguous Linux process requires explicit one-use confirmation without closing", async () => {
  const agent=vi.spyOn(navigator,"userAgent","get").mockReturnValue("Linux");
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.invokeCommand.mockResolvedValueOnce("once").mockResolvedValueOnce("");
    const prompt={client:"codex",clientName:"Codex",installRoot:path,processes:["Codex"]};
    await act(async()=>root.render(<ProcessCloseController><ProcessCloseSource prompt={prompt}
      onConfirm={()=>closeConfirmedProcesses(prompt)} onCancel={vi.fn()}/></ProcessCloseController>));
    expect(ipc.invokeCommand).toHaveBeenCalledExactlyOnceWith("review_linux_process_exit",{app:"codex",installRoot:path});
    await act(async()=>[...document.querySelectorAll("button")].find(b=>b.textContent.includes("我已确认客户端已退出")).click());
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
    expect(ipc.invokeCommand).toHaveBeenLastCalledWith("review_linux_process_exit",{app:"codex",installRoot:path,ticket:"once"});
    await closeConfirmedProcesses(prompt);
    expect(ipc.closeAppProcesses).toHaveBeenCalledExactlyOnceWith("codex",path);
  } finally {agent.mockRestore();}
});
test.each(["close-only", "rescan"])("Linux %s never offers a write approval", async mode => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.invokeCommand.mockResolvedValue("unused");
    const prompt = { client: "antigravity", clientName: "Antigravity", installRoot: path,
      processes: ["antigravity"], mode, closing: false };
    await act(async () => root.render(<ProcessCloseSource prompt={prompt} onConfirm={vi.fn()} onCancel={vi.fn()} />));
    expect(ipc.invokeCommand).not.toHaveBeenCalled();
    expect(node.textContent).not.toContain("我已确认客户端已退出");
  } finally { agent.mockRestore(); }
});

test("Linux manual approval goes to exactly one failed localization, never another backup", async () => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  try {
    const asar = "/tmp/App/resources/app.asar";
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValueOnce("approval");
    ipc.localizeAntigravity.mockRejectedValueOnce({ code: "process_running", message: "busy" })
      .mockResolvedValue({ entryCount: 1, clearedCacheDirs: [] });
    function Localization() {
      controller = useLocalization({ onStatus, refreshAll: refresh });
      return <ProcessCloseSource prompt={controller.runningProcessPrompt}
        onConfirm={controller.confirmCloseAndContinue} onCancel={controller.dismissRunningProcessPrompt} />;
    }
    await act(async () => root.render(<BusyProvider><ProcessCloseController><Localization /></ProcessCloseController></BusyProvider>));
    await act(async () => controller.handleLocalizeAntigravity(asar, "/tmp/App"));
    await act(async () => [...node.querySelectorAll("button")].find(b => b.textContent.includes("我已确认客户端已退出")).click());
    expect(ipc.localizeAntigravity).toHaveBeenCalledTimes(2);
    expect(ipc.localizeAntigravity.mock.calls[1][1]).toMatchObject({ processReview: "approval" });
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
    await act(async () => controller.handleBackup("antigravity", asar, "/tmp/App"));
    expect(ipc.createAsarBackup).toHaveBeenCalledExactlyOnceWith("antigravity", asar);
  } finally { agent.mockRestore(); }
});

test("Linux installer retry reuses only the receipt issued for this prompt", async () => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValueOnce("approved-install");
    const retry = vi.fn();
    let queue;
    function Harness() {
      queue = useProcessPromptQueue({ beginBusy: vi.fn(), endBusy: vi.fn(), setStatusMessage: vi.fn(), refreshAuditLogs: vi.fn() });
      return <ProcessCloseSource prompt={queue.runningProcessPrompt}
        onConfirm={queue.confirmCloseAndContinue} onCancel={queue.dismissRunningProcessPrompt} />;
    }
    await act(async () => root.render(<Harness />));
    await act(async () => {
      queue.maybePromptProcessClose({ code: "process_running", message: "busy" }, { client: "antigravity",
        installRoot: "/opt/Antigravity", actionLabel: "安装", retry, allowProcessReview: true });
    });
    await act(async () => [...node.querySelectorAll("button")].find(b => b.textContent.includes("我已确认客户端已退出")).click());
    expect(retry).toHaveBeenCalledExactlyOnceWith("approved-install");
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  } finally { agent.mockRestore(); }
});

test("Linux approval for baseline acceptance cannot also authorize the next write", async () => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  try {
    const asar = "/opt/Antigravity/resources/app.asar";
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValueOnce("accept-only");
    ipc.localizeAntigravity.mockRejectedValueOnce({ code: "precondition_failed", message: "UnverifiedVersionChange" })
      .mockResolvedValue({ entryCount: 1, clearedCacheDirs: [] });
    ipc.acceptUnverifiedVersion.mockRejectedValueOnce({ code: "process_running", message: "busy" })
      .mockResolvedValue({});
    function Recovery() {
      controller = useLocalization({ onStatus, refreshAll: refresh });
      return <ProcessCloseSource prompt={controller.runningProcessPrompt}
        onConfirm={controller.confirmCloseAndContinue} onCancel={controller.dismissRunningProcessPrompt} />;
    }
    await act(async () => root.render(<BusyProvider><Recovery /></BusyProvider>));
    await act(async () => controller.handleLocalizeAntigravity(asar, "/opt/Antigravity"));
    await act(async () => controller.confirmAcceptUnverifiedVersion());
    await act(async () => [...node.querySelectorAll("button")].find(b => b.textContent.includes("我已确认客户端已退出")).click());
    expect(ipc.acceptUnverifiedVersion.mock.calls).toEqual([
      ["antigravity", asar], ["antigravity", asar, "accept-only"],
    ]);
    expect(ipc.localizeAntigravity).toHaveBeenCalledTimes(2);
    expect(ipc.localizeAntigravity.mock.calls[1][1]).not.toHaveProperty("processReview");
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  } finally { agent.mockRestore(); }
});


test("Linux local vault activation requires opt-in and shows the resulting mode",async()=>{
  ipc.invokeCommand.mockResolvedValueOnce("system").mockResolvedValueOnce("local");
  await act(async()=>root.render(<LinuxVaultSettings/>));
  const button=node.querySelectorAll("button")[1];
  expect(button.disabled).toBe(true);
  await act(async()=>node.querySelector("input").click());
  expect(ipc.invokeCommand).toHaveBeenCalledExactlyOnceWith("configure_linux_vault",{action:"status"});
  await act(async()=>button.click());
  expect(ipc.invokeCommand).toHaveBeenLastCalledWith("configure_linux_vault",{action:"enableLocal"});
  expect(node.textContent).toContain("已启用本机加密凭据库");
});
test("audit display covers historical portal prefixes and current downloads",()=>{
  expect(formatActionLabel("claude-claude-portal-install")).toBe("安装 Claude 门户");
  expect(formatActionLabel("antigravity-antigravity-portal-install")).toBe("安装 Antigravity 门户");
  expect(formatActionLabel("antigravity-antigravity-portal-remove")).toBe("移除 Antigravity 门户");
  expect(formatActionLabel("codex-store-upgrade")).toContain("升级");
  expect(formatActionLabel("unknown")).toBe("unknown");
});


test("two mounted AppImages offer different physical destinations without exposing their paths", async () => {
  const options=["a","b"].map((letter,i)=>({
    track:"linux-appimage-"+letter.repeat(64), label:"只读 AppImage · "+letter.repeat(8),
    installKind:"linux-appimage", installRoot:"/tmp/.mount_Private"+letter, appVersion:"1.0", active:i===0,
  }));
  const change=vi.fn();
  const data={os:"linux",antigravity:{detected:true,installKind:"linux-appimage"},antigravityInstallOptions:options};
  await act(async()=>root.render(<BusyProvider><ClaudeTrackNotice inline privacyMode client="antigravity"
    scan={data} actions={{handleSyncClientProtocol:change}} /></BusyProvider>));
  const buttons=node.querySelectorAll(".claude-track-pill");
  expect(buttons).toHaveLength(2);
  expect(buttons[0].disabled).toBe(true);
  expect(buttons[1].disabled).toBe(false);
  expect(node.innerHTML).not.toContain(".mount_Private");
  await act(async()=>buttons[1].click());
  expect(change).toHaveBeenCalledExactlyOnceWith("antigravity",options[1].track,false);
});

test("an expired Linux process challenge is replaced before the explicit confirmation button can be used", async () => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Linux");
  vi.useFakeTimers({ toFake: ["Date", "performance", "setTimeout", "clearTimeout"] });
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.invokeCommand.mockResolvedValueOnce("old").mockResolvedValueOnce("new").mockResolvedValue(null);
    const prompt = { client: "antigravity", clientName: "Antigravity", installRoot: path, processes: ["Antigravity"] };
    const resume = vi.fn(() => closeConfirmedProcesses(prompt));
    await act(async () => root.render(<ProcessCloseController><ProcessCloseSource prompt={prompt}
      onConfirm={resume} onCancel={vi.fn()} /></ProcessCloseController>));
    await act(async () => vi.advanceTimersByTimeAsync(91_000));
    expect(resume).not.toHaveBeenCalled();
    await act(async () => [...node.querySelectorAll("button")].find(b => b.textContent.includes("我已确认客户端已退出")).click());
    expect(ipc.invokeCommand).toHaveBeenLastCalledWith("review_linux_process_exit",
      { app: "antigravity", installRoot: path, ticket: "new" });
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  } finally { agent.mockRestore(); vi.useRealTimers(); }
});


test("Linux cleanup confirmation is bound to the preview and cannot trigger an automatic close", async () => {
  const agent=vi.spyOn(navigator,"userAgent","get").mockReturnValue("Linux");
  try {
    ipc.isTauriRuntime.mockReturnValue(true);
    ipc.invokeCommand.mockResolvedValueOnce("challenge").mockResolvedValueOnce("approval");
    const cleanupPlan="clean-"+"b".repeat(64);
    const prompt={client:"antigravity",clientName:"Antigravity", installRoot:null, processes:["Antigravity"],
      actionLabel:"清理",mode:"continue",closing:false,allowProcessReview:true,cleanupPlan};
    const done=vi.fn(async()=>closeConfirmedProcesses(prompt));
    await act(async()=>root.render(<ProcessCloseSource prompt={prompt} onConfirm={done} onCancel={vi.fn()} />));
    expect(ipc.invokeCommand).toHaveBeenCalledExactlyOnceWith("review_linux_process_exit",{app:"antigravity",installRoot:"",cleanupPlan});
    expect(done).not.toHaveBeenCalled();
    const review=Array.from(document.querySelectorAll("button")).find(b=>b.textContent.includes("我已确认客户端已退出"));
    expect(review).toBeTruthy();
    await act(async()=>review.click());
    expect(await done.mock.results[0].value).toBe("approval");
    expect(ipc.invokeCommand).toHaveBeenLastCalledWith("review_linux_process_exit",{app:"antigravity",installRoot:"",cleanupPlan,ticket:"challenge"});
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
    await expect(closeConfirmedProcesses(prompt)).rejects.toThrow();
    expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  } finally {agent.mockRestore();}
});
