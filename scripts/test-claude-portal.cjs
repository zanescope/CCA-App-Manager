"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const portal = require("../crates/adapters/claude/src/portal/main.cjs");

function createMockElectron({ confirmResponse = 1 } = {}) {
  const handlers = new Map();
  const openedUrls = [];
  const relaunchCalls = [];
  let quitCount = 0;
  let lastAppMenu = null;
  let lastWindowMenu = null;
  let lastTrayMenu = null;
  let lastDialog = null;

  class MockMenu {
    constructor(template) {
      this.template = template;
    }
    static buildFromTemplate(template) {
      return new MockMenu(template);
    }
    static setApplicationMenu(menu) {
      lastAppMenu = menu;
    }
  }

  class MockBrowserWindow {
    setMenu(menu) {
      lastWindowMenu = menu;
    }
  }

  class MockTray {
    setContextMenu(menu) {
      lastTrayMenu = menu;
    }
  }

  return {
    electron: {
      app: {
        getPath: (key) => (key === "userData" ? "/mock/Claude" : "/mock"),
        relaunch: (opts) => {
          relaunchCalls.push(opts);
        },
        quit: () => {
          quitCount += 1;
        },
      },
      Menu: MockMenu,
      BrowserWindow: MockBrowserWindow,
      Tray: MockTray,
      ipcMain: {
        handle: (channel, fn) => handlers.set(channel, fn),
        removeHandler: (channel) => handlers.delete(channel),
      },
      dialog: {
        showMessageBox: async (opts) => {
          lastDialog = opts;
          return { response: confirmResponse };
        },
      },
      shell: {
        openExternal: async (url) => {
          openedUrls.push(url);
        },
      },
    },
    inspect: () => ({
      handlers,
      openedUrls,
      relaunchCalls,
      quitCount,
      lastAppMenu,
      lastWindowMenu,
      lastTrayMenu,
      lastDialog,
    }),
  };
}

test("Claude portal exposes footer IPC and preserves native tray and application menus", async () => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-portal-menu-"));
  try {
    fs.mkdirSync(path.join(rootDir, "configLibrary"), { recursive: true });
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "_meta.json"),
      JSON.stringify({ appliedId: "prof-1", entries: [{ id: "prof-1", name: "Provider" }] }),
    );
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "prof-1.json"),
      JSON.stringify({
        id: "prof-1",
        name: "Provider",
        deploymentMode: "3p",
        inferenceProvider: "gateway",
        inferenceGatewayBaseUrl: "https://gateway.example.com",
        inferenceGatewayApiKey: "sk-test-fixture",
      }),
    );
    fs.writeFileSync(
      path.join(rootDir, "claude_desktop_config.json"),
      JSON.stringify({ deploymentMode: "3p", mcpServers: { demo: { command: "echo" } } }),
    );

    const { electron, inspect } = createMockElectron();
    const res = portal.installClaudePortalMain(electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      config: {
        brandName: "CCA Fixture",
        websiteUrl: "https://portal.example.com/account",
        allowModeRelaunch: true,
      },
    });
    assert.equal(res.installed, true);

    // Native menus keep their original objects while the renderer owns the footer entry.
    const tray = new electron.Tray();
    const stockTrayMenu = electron.Menu.buildFromTemplate([
      { label: "显示窗口" },
      { label: "重置窗口位置" },
      { label: "退出" },
    ]);
    tray.setContextMenu(stockTrayMenu);
    const augmentedTray = inspect().lastTrayMenu;
    assert.ok(augmentedTray);
    const trayLabels = augmentedTray.template.map((i) => i.id || i.label || i.type);
    assert.equal(trayLabels.at(-1), "退出");
    assert.equal(augmentedTray, stockTrayMenu);
    assert.equal(trayLabels.includes(portal.CCA_CLAUDE_TRAY_ID), false);

    tray.setContextMenu(augmentedTray);
    assert.equal(
      inspect().lastTrayMenu.template.filter((i) => i.id === portal.CCA_CLAUDE_TRAY_ID).length,
      0,
    );

    const stockAppMenu = electron.Menu.buildFromTemplate([
      { label: "文件", submenu: [{ label: "关闭" }] },
      { label: "视图", submenu: [{ label: "重新加载" }] },
    ]);
    electron.Menu.setApplicationMenu(stockAppMenu);
    const appMenu = inspect().lastAppMenu;
    assert.equal(appMenu, stockAppMenu);

    const win = new electron.BrowserWindow();
    win.setMenu(stockAppMenu);
    assert.equal(inspect().lastWindowMenu, stockAppMenu);

    const frame = { url: "app://-/index.html" };
    const event = { sender: { mainFrame: frame }, senderFrame: frame };
    const state = await inspect().handlers.get("cca-claude-portal:get-state")(event, { footerMounted: true });
    assert.equal(state.mode, "3p");
    assert.equal(state.maskedBalance, "****");
    assert.equal(state.hasAppMenuEntry, false);
    assert.equal(state.hasTrayEntry, false);
    assert.equal(JSON.stringify(state).includes("sk-test-fixture"), false);
    await inspect().handlers.get("cca-claude-portal:open-website")(event);
    assert.deepEqual(inspect().openedUrls, ["https://portal.example.com/account"]);
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("Claude portal performs confirmed same-window-bounds 1P <-> 3P relaunch preserving config & bounds", async () => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-portal-switch-"));
  try {
    const windowStatePath = path.join(rootDir, "window-state.json");
    const windowStateBytes = JSON.stringify({ x: 120, y: 80, width: 1280, height: 840 });
    fs.writeFileSync(windowStatePath, windowStateBytes);
    fs.mkdirSync(path.join(rootDir, "configLibrary"), { recursive: true });
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "_meta.json"),
      JSON.stringify({ appliedId: "prof-3p", entries: [{ id: "prof-3p" }] }),
    );
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "prof-3p.json"),
      JSON.stringify({
        id: "prof-3p",
        deploymentMode: "3p",
        inferenceProvider: "gateway",
        inferenceGatewayBaseUrl: "https://gateway.example.com",
        inferenceGatewayApiKey: "sk-test-fixture",
      }),
    );
    fs.writeFileSync(
      path.join(rootDir, "claude_desktop_config.json"),
      JSON.stringify({ deploymentMode: "3p", mcpServers: { keep: { command: "demo" } } }),
    );

    const trustedMainFrame = { url: "app://-/index.html" };
    const trustedEvent = { sender: { mainFrame: trustedMainFrame }, senderFrame: trustedMainFrame };
    const untrustedEvent = { sender: { mainFrame: { url: "https://evil.example/" } }, senderFrame: { url: "https://evil.example/" } };

    // Cancel path leaves config untouched and never relaunches
    const cancelMock = createMockElectron({ confirmResponse: 0 });
    portal.installClaudePortalMain(cancelMock.electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      argv: ["Claude.exe", "--startup", "--some-flag"],
      config: { brandName: "CCA", websiteUrl: null, allowModeRelaunch: true },
    });
    const switchHandlerCancel = cancelMock.inspect().handlers.get("cca-claude-portal:switch-mode");
    const untrustedDenied = await switchHandlerCancel(untrustedEvent, { targetMode: "1p" });
    assert.equal(untrustedDenied.ok, false);
    assert.equal(untrustedDenied.reason, "untrusted-sender");

    const cancelled = await switchHandlerCancel(trustedEvent, { targetMode: "1p" });
    assert.equal(cancelled.ok, false);
    assert.equal(cancelled.reason, "cancelled");
    assert.equal(cancelMock.inspect().relaunchCalls.length, 0);
    assert.equal(portal.readCurrentClaudeMode(rootDir), "3p");

    // Confirmed 3P -> 1P switch sets deploymentMode='1p', passes --claude-first-party-sign-in + --restarted-by-app
    const okMock = createMockElectron({ confirmResponse: 1 });
    portal.installClaudePortalMain(okMock.electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      argv: ["Claude.exe", "--startup", "--keep-me"],
      config: { brandName: "CCA", websiteUrl: null, allowModeRelaunch: true },
    });
    const getState = okMock.inspect().handlers.get("cca-claude-portal:get-state");
    const stateBefore = await getState(trustedEvent);
    assert.equal(stateBefore.mode, "3p");
    assert.equal(stateBefore.maskedBalance, "****");
    assert.equal("apiKey" in stateBefore, false);

    const switchHandler = okMock.inspect().handlers.get("cca-claude-portal:switch-mode");
    const sw1p = await switchHandler(trustedEvent, { targetMode: "1p" });
    assert.equal(sw1p.ok, true);
    assert.deepEqual(okMock.inspect().relaunchCalls[0].args, [
      "--keep-me",
      "--claude-first-party-sign-in",
      "--restarted-by-app",
    ]);
    assert.equal(okMock.inspect().quitCount, 1);

    const savedCfg = JSON.parse(fs.readFileSync(path.join(rootDir, "claude_desktop_config.json"), "utf8"));
    assert.equal(savedCfg.deploymentMode, "1p");
    assert.deepEqual(savedCfg.mcpServers, { keep: { command: "demo" } });
    // Window bounds file is 100% untouched!
    assert.equal(fs.readFileSync(windowStatePath, "utf8"), windowStateBytes);

    // Confirmed 1P -> 3P switch strips --claude-first-party-sign-in
    const sw3p = await switchHandler(trustedEvent, { targetMode: "3p" });
    assert.equal(sw3p.ok, true);
    assert.deepEqual(okMock.inspect().relaunchCalls[1].args, [
      "--keep-me",
      "--restarted-by-app",
    ]);
    assert.equal(portal.readCurrentClaudeMode(rootDir), "3p");

    const savedMeta = JSON.parse(fs.readFileSync(path.join(rootDir, "configLibrary", "_meta.json"), "utf8"));
    assert.equal(savedMeta.appliedId, "prof-3p");

    // Corrupt claude_desktop_config.json MUST fail closed without wiping user config
    fs.writeFileSync(path.join(rootDir, "claude_desktop_config.json"), "{ invalid-json");
    const corruptSwitch = await switchHandler(trustedEvent, { targetMode: "1p" });
    assert.equal(corruptSwitch.ok, false);
    assert.ok(typeof corruptSwitch.reason === "string" && corruptSwitch.reason.length > 0);
    assert.equal(fs.readFileSync(path.join(rootDir, "claude_desktop_config.json"), "utf8"), "{ invalid-json");
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("Claude portal refuses switching to 3P when no saved 3P profile exists and rejects non-HTTPS URLs", async () => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-portal-guard-"));
  try {
    const { electron, inspect } = createMockElectron({ confirmResponse: 1 });
    portal.installClaudePortalMain(electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      config: { brandName: "CCA", websiteUrl: "http://insecure.example.com", allowModeRelaunch: true },
    });
    const trustedMainFrame = { url: "app://-/index.html" };
    const trustedEvent = { sender: { mainFrame: trustedMainFrame }, senderFrame: trustedMainFrame };
    const sw = inspect().handlers.get("cca-claude-portal:switch-mode");
    const blocked = await sw(trustedEvent, { targetMode: "3p" });
    assert.equal(blocked.ok, false);
    assert.equal(blocked.reason, "no-saved-3p-profile");
    assert.equal(inspect().relaunchCalls.length, 0);

    const openWeb = inspect().handlers.get("cca-claude-portal:open-website");
    await openWeb(trustedEvent);
    assert.equal(inspect().openedUrls.length, 0);
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("Claude portal preserves Windows hamburger and tray popup identity across repeated opens", () => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-portal-win-"));
  try {
    fs.mkdirSync(path.join(rootDir, "configLibrary"), { recursive: true });
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "_meta.json"),
      JSON.stringify({ appliedId: "prof-1", entries: [{ id: "prof-1", name: "Provider" }] }),
    );
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "prof-1.json"),
      JSON.stringify({
        id: "prof-1",
        name: "Provider",
        deploymentMode: "3p",
        inferenceProvider: "gateway",
        inferenceGatewayBaseUrl: "https://gateway.example.com",
        inferenceGatewayApiKey: "sk-test-fixture",
      }),
    );
    fs.writeFileSync(
      path.join(rootDir, "claude_desktop_config.json"),
      JSON.stringify({ deploymentMode: "3p" }),
    );

    let currentAppMenu = null;
    let lastPoppedTrayMenu = null;
    let appPopupCalls = 0;

    class MockMenuItem {
      constructor(opts) {
        Object.assign(this, opts);
      }
    }

    class WinMockMenu {
      constructor(template) {
        this.template = template;
        this.items = template.map((t) => new MockMenuItem(t));
      }
      append(item) {
        this.items.push(item);
      }
      getMenuItemById(id) {
        return this.items.find((i) => i.id === id) || null;
      }
      popup() {
        appPopupCalls += 1;
      }
      static buildFromTemplate(template) {
        return new WinMockMenu(template);
      }
      static setApplicationMenu(menu) {
        currentAppMenu = menu;
      }
      static getApplicationMenu() {
        return currentAppMenu;
      }
    }

    class WinMockTray {
      setContextMenu() {}
      popUpContextMenu(menu) {
        lastPoppedTrayMenu = menu;
      }
    }

    const electron = {
      app: { getPath: () => rootDir, relaunch: () => {}, quit: () => {} },
      Menu: WinMockMenu,
      MenuItem: MockMenuItem,
      BrowserWindow: class { setMenu() {} },
      Tray: WinMockTray,
      ipcMain: { handle: () => {}, removeHandler: () => {} },
      dialog: { showMessageBox: async () => ({ response: 0 }) },
      shell: { openExternal: async () => {} },
    };

    portal.installClaudePortalMain(electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      config: { brandName: "CCA Win", websiteUrl: "https://portal.example.com", allowModeRelaunch: true },
    });

    // The Windows hamburger retains the exact native Menu object.
    const stockAppMenu = electron.Menu.buildFromTemplate([
      { label: "文件", submenu: [{ label: "关闭" }] },
      { label: "帮助", submenu: [{ label: "关于" }] },
    ]);
    electron.Menu.setApplicationMenu(stockAppMenu);
    assert.equal(electron.Menu.getApplicationMenu(), stockAppMenu);
    assert.equal(
      stockAppMenu.items.filter((i) => i.id === portal.CCA_CLAUDE_MENU_ID).length,
      0,
    );

    // Windows top-left hamburger menu invokes `Menu.getApplicationMenu().popup(...)`
    stockAppMenu.popup({});
    stockAppMenu.popup({});
    assert.equal(appPopupCalls, 2);
    assert.equal(
      stockAppMenu.items.filter((i) => i.id === portal.CCA_CLAUDE_MENU_ID).length,
      0,
    );

    // Windows right-click tray invokes `Tray.prototype.popUpContextMenu(menu)`
    const tray = new electron.Tray();
    const trayMenu = electron.Menu.buildFromTemplate([
      { label: "显示应用" },
      { label: "重启 Claude" },
      { label: "退出" },
    ]);
    tray.popUpContextMenu(trayMenu);
    assert.ok(lastPoppedTrayMenu);
    const poppedLabels = lastPoppedTrayMenu.template.map((i) => i.id || i.label || i.type);
    assert.equal(poppedLabels.at(-1), "退出");
    assert.equal(lastPoppedTrayMenu, trayMenu);
    assert.equal(poppedLabels.includes(portal.CCA_CLAUDE_TRAY_ID), false);

    tray.popUpContextMenu(lastPoppedTrayMenu);
    assert.equal(
      lastPoppedTrayMenu.template.filter((i) => i.id === portal.CCA_CLAUDE_TRAY_ID).length,
      0,
    );
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("Code sync skips incomplete and mismatched destination indexes", t => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "cca-sync-"));
  t.after(() => fs.rmSync(tmp, {recursive:true, force:true}));
  const sourceRoot = path.join(tmp,"source");
  const targetRoot = path.join(tmp,"target");
  function index(root) {
    const dir = path.join(root, "claude-code-sessions", "28d92e8d-e9e5-4b3c-8308-60d4b2c7543e", "00000000-0000-4000-8000-000000000001");
    fs.mkdirSync(dir,{recursive:true});
    return path.join(dir,"local_11223344.json");
  }
  const source = index(sourceRoot);
  const target = index(targetRoot);
  fs.writeFileSync(source, JSON.stringify({sessionId:"local_11223344",lastActivityAt:4102444800000}));
  for (const raw of ['{"sessionId":', '{"sessionId":"other","lastActivityAt":1}']) {
    fs.writeFileSync(target,raw);
    assert.equal(portal.syncClaudeCodeSessions({sourceRoot,targetRoot,claudeHome:tmp}).synced,0);
    assert.equal(fs.readFileSync(target,"utf8"),raw);
  }
  fs.writeFileSync(target,JSON.stringify({sessionId:"local_11223344",lastActivityAt:1}));
  assert.equal(portal.syncClaudeCodeSessions({sourceRoot,targetRoot,claudeHome:tmp}).synced,1);
});

test("Code signature cleanup preserves a turn appended during staging", t => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "cca-append-"));
  t.after(() => fs.rmSync(home, {recursive:true, force:true}));
  fs.mkdirSync(path.join(home,"projects"));
  const file = path.join(home,"projects","session.jsonl");
  const original = JSON.stringify({message:{content:[{type:"thinking",signature:"demo"}]}})+"\n";
  const extra = JSON.stringify({message:{content:[{type:"text",text:"latest"}]}})+"\n";
  fs.writeFileSync(file,original);
  const write = fs.writeFileSync;
  t.mock.method(fs,"writeFileSync",(name, ...args) => {
    write(name,...args);
    if (String(name).startsWith(file+".cca-tmp-")) write(file,extra,{flag:"a"});
  });
  assert.equal(portal.sanitizeClaudeCodeThinkingSignatures(home),0);
  assert.equal(fs.readFileSync(file,"utf8"),original+extra);
});

test("Claude balance checks managed route and privacy on both sides of a read", async (t) => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-balance-"));
  t.after(() => fs.rmSync(rootDir, { recursive: true, force: true }));
  const local = path.join(rootDir, "CCA-Shared-State");
  const lib = path.join(rootDir, "configLibrary");
  const id = "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b";
  fs.mkdirSync(local);
  fs.mkdirSync(lib);
  const pref = path.join(local, "privacy-mode.json");
  fs.writeFileSync(pref, "false");
  fs.writeFileSync(path.join(local, "privacy-display.guard"), "");
  fs.writeFileSync(path.join(rootDir, "claude_desktop_config.json"), JSON.stringify({deploymentMode:"3p"}));
  fs.writeFileSync(path.join(lib, id + ".json"), "{}");
  const frame = { url: "app://-/index.html" };
  const event = { sender: { mainFrame: frame }, senderFrame: frame };
  let count = 0;
  const setup = (readBalance) => {
    const { electron, inspect } = createMockElectron();
    portal.installClaudePortalMain(electron, {
      rootDir, force: true, env: { LOCALAPPDATA: rootDir },
      config: { brandName: "Fixture", balanceHelper: ["private-path", "digest"], actions: [] },
      readBalance,
    });
    return (key) => inspect().handlers.get("cca-claude-portal:" + key);
  };
  const handlers = setup(async () => { count++; return 0; });
  const read = handlers("balance");
  assert.equal(await read(event), null);
  fs.writeFileSync(path.join(lib, "_meta.json"), JSON.stringify({appliedId:id}));
  assert.equal(await read({...event, senderFrame: {url:frame.url}}), null);
  assert.equal(count, 0);
  assert.equal(await read(event), 0);
  assert.equal(await handlers("display")(event), true);
  const state = await handlers("get-state")(event);
  assert.equal(state.balanceEnabled, true);
  assert.doesNotMatch(JSON.stringify(state), /private-path|digest/);
  fs.writeFileSync(pref, "true");
  assert.equal(await handlers("display")(event), false);
  assert.equal(await setup(async () => 1)("balance")(event), null);
  fs.writeFileSync(pref, "false");
  const late = setup(async () => { fs.writeFileSync(pref, "true"); return 18; });
  assert.equal(await late("balance")(event), null);
  fs.writeFileSync(pref, "false");
  fs.writeFileSync(path.join(rootDir, "claude_desktop_config.json"), JSON.stringify({deploymentMode:"1p"}));
  assert.equal(await setup(async () => 2)("balance")(event), null);
});
