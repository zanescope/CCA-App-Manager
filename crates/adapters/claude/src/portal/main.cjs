"use strict";

// Windows-only Claude Desktop (18.35363+) in-process portal main-process runtime.
// Loaded from `.vite/build/launcher.js` BEFORE `require("./index.pre.js")`, outside
// V8 compile-cache (.jsc) scope and independent of Vite chunk hashes or UI locale.
//
// Guarantees:
// - Zero API keys or OAuth cookies read, stored, or exposed.
// - Augments system tray (`Tray.prototype.setContextMenu`) and application menu
//   (`Menu.setApplicationMenu` + `BrowserWindow.prototype.setMenu`) in both 1P and 3P.
// - Performs same-window-bounds 1P <-> 3P relaunch by atomically updating ONLY
//   `deploymentMode` in `<3p-config-root>/claude_desktop_config.json` (preserving
//   `window-state.json`, 1P session cookies, and 3P `configLibrary/`), using
//   official `--claude-first-party-sign-in` + `--restarted-by-app` flags.

const fs = require("node:fs");
const path = require("node:path");

const CCA_CLAUDE_MENU_ID = "cca-claude-portal-menu";
const CCA_CLAUDE_TRAY_ID = "cca-claude-portal-tray";
const FIRST_PARTY_FLAG = "--claude-first-party-sign-in";
const RESTARTED_FLAG = "--restarted-by-app";

function loadBundledConfig(configPath) {
  const target = configPath || path.join(__dirname, "cca-claude-portal-config.json");
  try {
    const raw = fs.readFileSync(target, "utf8");
    const parsed = JSON.parse(raw);
    if (parsed && typeof parsed === "object") {
      return {
        brandName: typeof parsed.brandName === "string" && parsed.brandName.trim()
          ? parsed.brandName.trim()
          : "CCA Claude",
        websiteUrl: typeof parsed.websiteUrl === "string" ? validateHttpsUrl(parsed.websiteUrl) : null,
        allowModeRelaunch: parsed.allowModeRelaunch !== false,
      };
    }
  } catch {
    // Fall back to safe defaults if config file is missing in test harnesses.
  }
  return {
    brandName: "CCA Claude",
    websiteUrl: null,
    allowModeRelaunch: true,
  };
}

function validateHttpsUrl(raw) {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || /[\r\n\0]/.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "https:" || !parsed.hostname || parsed.username || parsed.password) {
      return null;
    }
    return parsed.toString();
  } catch {
    return null;
  }
}

function resolve3pConfigRoot(app, env = process.env, platform = process.platform) {
  if (env.CLAUDE_USER_DATA_DIR && String(env.CLAUDE_USER_DATA_DIR).trim()) {
    return String(env.CLAUDE_USER_DATA_DIR).trim();
  }
  if (platform === "win32" && env.LOCALAPPDATA && String(env.LOCALAPPDATA).trim()) {
    return path.join(String(env.LOCALAPPDATA).trim(), "Claude-3p");
  }
  const userData = app && typeof app.getPath === "function" ? app.getPath("userData") : "";
  if (!userData) return "";
  return userData.endsWith("-3p") ? userData : `${userData}-3p`;
}

function configFilePath(rootDir) {
  return path.join(rootDir, "claude_desktop_config.json");
}

function readJsonObjectSafe(filePath) {
  try {
    const raw = fs.readFileSync(filePath, "utf8");
    const parsed = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed;
    }
  } catch {
    // Missing or unreadable config defaults to empty object.
  }
  return {};
}

function writeJsonAtomic(filePath, value) {
  const dir = path.dirname(filePath);
  fs.mkdirSync(dir, { recursive: true });
  const tmpPath = `${filePath}.cca-tmp-${process.pid}-${Date.now()}`;
  const serialized = `${JSON.stringify(value, null, 2)}\n`;
  fs.writeFileSync(tmpPath, serialized, { encoding: "utf8", mode: 0o600 });
  fs.renameSync(tmpPath, filePath);
}

function readCurrentClaudeMode(rootDir) {
  if (!rootDir) return "unknown";
  const cfg = readJsonObjectSafe(configFilePath(rootDir));
  if (cfg.deploymentMode === "3p") return "3p";
  if (cfg.deploymentMode === "1p") return "1p";
  return "1p";
}

function hasSaved3pProfile(rootDir) {
  if (!rootDir) return false;
  const metaPath = path.join(rootDir, "configLibrary", "_meta.json");
  const meta = readJsonObjectSafe(metaPath);
  if (typeof meta.appliedId === "string" && meta.appliedId.trim().length > 0) {
    return true;
  }
  return Array.isArray(meta.entries) && meta.entries.length > 0;
}

function buildRelaunchArgs(argv, targetMode) {
  const rawArgs = Array.isArray(argv) ? argv.slice(1) : [];
  const filtered = rawArgs.filter(
    (arg) =>
      arg !== FIRST_PARTY_FLAG &&
      arg !== RESTARTED_FLAG &&
      arg !== "--startup" &&
      !String(arg).startsWith("--os-entry="),
  );
  if (targetMode === "1p") {
    filtered.push(FIRST_PARTY_FLAG);
  }
  filtered.push(RESTARTED_FLAG);
  return filtered;
}

function switchClaudeModeAndRelaunch({
  targetMode,
  rootDir,
  app,
  argv = process.argv,
  skipRelaunch = false,
}) {
  if (targetMode !== "1p" && targetMode !== "3p") {
    throw new Error(`Unsupported Claude target mode: ${String(targetMode)}`);
  }
  if (!rootDir) {
    throw new Error("Unable to locate Claude-3p configuration directory.");
  }
  if (targetMode === "3p" && !hasSaved3pProfile(rootDir)) {
    throw new Error("未检测到已保存的 3P 服务商配置，请先在 CCA 管理器中配置并确认线路。");
  }
  const cfgPath = configFilePath(rootDir);
  const existing = readJsonObjectSafe(cfgPath);
  // Preserve every unrelated setting and NEVER touch window-state.json or 1P cookies.
  const next = { ...existing, deploymentMode: targetMode };
  writeJsonAtomic(cfgPath, next);

  const relaunchArgs = buildRelaunchArgs(argv, targetMode);
  if (!skipRelaunch && app && typeof app.relaunch === "function") {
    app.relaunch({ args: relaunchArgs });
    if (typeof app.quit === "function") {
      app.quit();
    }
  }
  return {
    targetMode,
    configPath: cfgPath,
    relaunchArgs,
  };
}

function buildPortalSubmenuItems({ config, rootDir, onSwitchMode, onOpenWebsite }) {
  const currentMode = readCurrentClaudeMode(rootDir);
  const saved3p = hasSaved3pProfile(rootDir);
  const modeLabel = currentMode === "3p" ? "当前模式：3P 服务商线路（****）" : "当前模式：1P 官方订阅（****）";

  const items = [
    { label: modeLabel, enabled: false },
    { type: "separator" },
  ];

  if (config.allowModeRelaunch) {
    items.push({
      label: "切换到 1P 官方订阅（同窗口重启）",
      enabled: currentMode !== "1p",
      click: () => onSwitchMode("1p"),
    });
    items.push({
      label: saved3p
        ? "切换到 3P 服务商线路（同窗口重启）"
        : "切换到 3P 服务商线路（需先在 CCA 保存线路）",
      enabled: currentMode !== "3p" && saved3p,
      click: () => onSwitchMode("3p"),
    });
  }

  if (config.websiteUrl) {
    items.push({ type: "separator" });
    items.push({
      label: `打开 ${config.brandName} 门户`,
      click: () => onOpenWebsite(),
    });
  }

  return items;
}

function augmentTrayTemplate(template, ctx) {
  if (!Array.isArray(template)) return template;
  if (template.some((item) => item && item.id === CCA_CLAUDE_TRAY_ID)) {
    return template;
  }
  const submenu = buildPortalSubmenuItems(ctx);
  const injected = [
    { type: "separator" },
    {
      id: CCA_CLAUDE_TRAY_ID,
      label: `${ctx.config.brandName} · ****`,
      submenu,
    },
  ];
  const copy = template.slice();
  const insertAt = copy.length > 0 ? copy.length - 1 : 0;
  copy.splice(insertAt, 0, ...injected);
  return copy;
}

function augmentAppMenuTemplate(template, ctx) {
  if (!Array.isArray(template) || template.length === 0) return template;
  if (!template.some((item) => item && Array.isArray(item.submenu))) {
    return template;
  }
  if (template.some((item) => item && item.id === CCA_CLAUDE_MENU_ID)) {
    return template;
  }
  return [
    ...template,
    {
      id: CCA_CLAUDE_MENU_ID,
      label: ctx.config.brandName,
      submenu: buildPortalSubmenuItems(ctx),
    },
  ];
}

function installClaudePortalMain(electron, options = {}) {
  if (!electron || typeof electron !== "object") return { installed: false };
  if (globalThis.__ccaClaudePortalMainInstalled && !options.force) {
    return { installed: true, alreadyInstalled: true };
  }
  const config = options.config || loadBundledConfig(options.configPath);
  const env = options.env || process.env;
  const platform = options.platform || process.platform;
  const argv = options.argv || process.argv;
  const { app, Menu, Tray, BrowserWindow, ipcMain, dialog, shell } = electron;

  const getRootDir = () => options.rootDir || resolve3pConfigRoot(app, env, platform);

  const openWebsite = () => {
    const safeUrl = validateHttpsUrl(config.websiteUrl);
    if (safeUrl && shell && typeof shell.openExternal === "function") {
      void Promise.resolve(shell.openExternal(safeUrl)).catch(() => {});
    }
  };

  const requestModeSwitch = async (targetMode, opts = {}) => {
    const rootDir = getRootDir();
    if (!config.allowModeRelaunch) {
      return { ok: false, reason: "relaunch-disabled" };
    }
    if (targetMode === "3p" && !hasSaved3pProfile(rootDir)) {
      return { ok: false, reason: "no-saved-3p-profile" };
    }
    const autoConfirm =
      Boolean(opts.confirmed) ||
      process.env.CCA_CLAUDE_PORTAL_TEST_AUTO_CONFIRM === "1";
    if (!autoConfirm && dialog && typeof dialog.showMessageBox === "function") {
      const targetName = targetMode === "1p" ? "1P 官方订阅" : "3P 服务商线路";
      const res = await dialog.showMessageBox({
        type: "question",
        buttons: ["取消", `确认切换到${targetName}并重启`],
        defaultId: 0,
        cancelId: 0,
        title: config.brandName,
        message: `切换到${targetName}？`,
        detail: "Claude Desktop 将在原窗口位置重启，不会退出已有账号，也不会清除对话记录。",
      });
      if (!res || res.response !== 1) {
        return { ok: false, reason: "cancelled" };
      }
    }
    try {
      const result = switchClaudeModeAndRelaunch({
        targetMode,
        rootDir,
        app,
        argv,
        skipRelaunch: Boolean(options.skipRelaunch),
      });
      return { ok: true, ...result };
    } catch (error) {
      return { ok: false, reason: error instanceof Error ? error.message : String(error) };
    }
  };

  const templateByMenu = new WeakMap();
  const augmentedMenus = new WeakSet();
  let lastBuiltFlatTemplate = null;
  const runtimeTelemetry = {
    pid: process.pid,
    argvFlags: Array.isArray(argv) ? argv.filter((a) => String(a).startsWith("--claude-") || a === RESTARTED_FLAG) : [],
    appMenuHookCount: 0,
    trayMenuHookCount: 0,
    popupHookCount: 0,
    hasAppMenuEntry: false,
    hasTrayEntry: false,
    lastAppMenuLabels: [],
    lastTrayMenuLabels: [],
    footerMounted: false,
    footerRect: null,
    footerProtocol: null,
  };
  globalThis.__ccaClaudePortalRuntimeState = runtimeTelemetry;

  let switchTriggeredForTest = false;
  let switchTimerForTest = null;
  const triggerTestSwitchNow = () => {
    if (switchTriggeredForTest) return;
    switchTriggeredForTest = true;
    if (switchTimerForTest) {
      clearTimeout(switchTimerForTest);
      switchTimerForTest = null;
    }
    setTimeout(() => {
      void requestModeSwitch("1p", { confirmed: true });
    }, 500);
  };
  const recordTestProbe = () => {
    const probeFile = process.env.CCA_CLAUDE_PORTAL_TEST_PROBE_FILE;
    if (!probeFile) return;
    try {
      const rootDir = getRootDir();
      const snapshot = {
        ts: Date.now(),
        pid: process.pid,
        mode: readCurrentClaudeMode(rootDir),
        hasSaved3pProfile: hasSaved3pProfile(rootDir),
        argvFlags: runtimeTelemetry.argvFlags,
        appMenuHookCount: runtimeTelemetry.appMenuHookCount,
        trayMenuHookCount: runtimeTelemetry.trayMenuHookCount,
        popupHookCount: runtimeTelemetry.popupHookCount,
        hasAppMenuEntry: runtimeTelemetry.hasAppMenuEntry,
        hasTrayEntry: runtimeTelemetry.hasTrayEntry,
        lastAppMenuLabels: runtimeTelemetry.lastAppMenuLabels,
        lastTrayMenuLabels: runtimeTelemetry.lastTrayMenuLabels,
        footerMounted: runtimeTelemetry.footerMounted,
        footerRect: runtimeTelemetry.footerRect,
        footerProtocol: runtimeTelemetry.footerProtocol,
      };
      fs.appendFileSync(probeFile, `${JSON.stringify(snapshot)}\n`, "utf8");
      if (
        !switchTriggeredForTest &&
        process.env.CCA_CLAUDE_PORTAL_TEST_TRIGGER_SWITCH_TO_1P === "1" &&
        snapshot.mode === "3p" &&
        snapshot.hasAppMenuEntry &&
        snapshot.hasTrayEntry
      ) {
        if (snapshot.footerMounted) {
          triggerTestSwitchNow();
        } else if (!switchTimerForTest) {
          switchTimerForTest = setTimeout(triggerTestSwitchNow, 7000);
        }
      }
    } catch {
      // Never impact Claude Desktop boot.
    }
  };

  if (Menu && typeof Menu.buildFromTemplate === "function") {
    const origBuild = Menu.buildFromTemplate.bind(Menu);
    const buildTagged = (template, isAugmented) => {
      const built = origBuild(template);
      if (built && typeof built === "object") {
        templateByMenu.set(built, template);
        if (isAugmented) augmentedMenus.add(built);
      }
      if (
        !isAugmented &&
        Array.isArray(template) &&
        template.length >= 3 &&
        !template.some((i) => i && Array.isArray(i.submenu))
      ) {
        lastBuiltFlatTemplate = template;
      }
      return built;
    };

    Menu.buildFromTemplate = function ccaBuildFromTemplate(template) {
      return buildTagged(template, false);
    };

    const makeMenuCtx = () => ({
      config,
      rootDir: getRootDir(),
      onSwitchMode: (mode) => {
        void requestModeSwitch(mode);
      },
      onOpenWebsite: openWebsite,
    });

    const appendInPlaceIfSupported = (menu) => {
      if (!menu || typeof menu !== "object") return false;
      const MenuItemCtor = electron.MenuItem;
      if (
        typeof MenuItemCtor !== "function" ||
        typeof menu.append !== "function" ||
        !Array.isArray(menu.items) ||
        !menu.items.some((item) => item && item.submenu)
      ) {
        return false;
      }
      const already =
        typeof menu.getMenuItemById === "function"
          ? Boolean(menu.getMenuItemById(CCA_CLAUDE_MENU_ID))
          : menu.items.some((item) => item && item.id === CCA_CLAUDE_MENU_ID);
      if (!already) {
        const sub = origBuild(buildPortalSubmenuItems(makeMenuCtx()));
        menu.append(
          new MenuItemCtor({
            id: CCA_CLAUDE_MENU_ID,
            label: config.brandName,
            submenu: sub,
          }),
        );
      }
      augmentedMenus.add(menu);
      runtimeTelemetry.appMenuHookCount += 1;
      runtimeTelemetry.hasAppMenuEntry = true;
      runtimeTelemetry.lastAppMenuLabels = menu.items.map((item) => (item && (item.id || item.label || item.type)) || "");
      recordTestProbe();
      return true;
    };

    const augmentAppMenuObject = (menu) => {
      if (!menu) return menu;
      if (appendInPlaceIfSupported(menu)) {
        return menu;
      }
      if (!augmentedMenus.has(menu) && templateByMenu.has(menu)) {
        const tpl = templateByMenu.get(menu);
        const nextTpl = augmentAppMenuTemplate(tpl, makeMenuCtx());
        if (nextTpl !== tpl) {
          runtimeTelemetry.appMenuHookCount += 1;
          runtimeTelemetry.hasAppMenuEntry = true;
          runtimeTelemetry.lastAppMenuLabels = nextTpl.map((item) => (item && (item.id || item.label || item.type)) || "");
          recordTestProbe();
          return buildTagged(nextTpl, true);
        }
      }
      return menu;
    };

    if (typeof Menu.setApplicationMenu === "function") {
      const origSetAppMenu = Menu.setApplicationMenu.bind(Menu);
      Menu.setApplicationMenu = function ccaSetApplicationMenu(menu) {
        return origSetAppMenu(augmentAppMenuObject(menu));
      };
    }

    if (Menu.prototype && typeof Menu.prototype.popup === "function") {
      const origPopup = Menu.prototype.popup;
      Menu.prototype.popup = function ccaMenuPopup(...args) {
        if (
          typeof Menu.getApplicationMenu === "function" &&
          this === Menu.getApplicationMenu()
        ) {
          appendInPlaceIfSupported(this);
          runtimeTelemetry.popupHookCount += 1;
        }
        return origPopup.apply(this, args);
      };
    }

    if (BrowserWindow && BrowserWindow.prototype && typeof BrowserWindow.prototype.setMenu === "function") {
      const origWinSetMenu = BrowserWindow.prototype.setMenu;
      BrowserWindow.prototype.setMenu = function ccaWindowSetMenu(menu) {
        return origWinSetMenu.call(this, augmentAppMenuObject(menu));
      };
    }

    const augmentTrayMenuObject = (menu) => {
      if (menu && !augmentedMenus.has(menu) && templateByMenu.has(menu)) {
        const tpl = templateByMenu.get(menu);
        const nextTpl = augmentTrayTemplate(tpl, makeMenuCtx());
        if (nextTpl !== tpl) {
          runtimeTelemetry.trayMenuHookCount += 1;
          runtimeTelemetry.hasTrayEntry = true;
          runtimeTelemetry.lastTrayMenuLabels = nextTpl.map((item) => (item && (item.id || item.label || item.type)) || "");
          recordTestProbe();
          return buildTagged(nextTpl, true);
        }
      }
      return menu;
    };

    if (Tray && Tray.prototype && typeof Tray.prototype.setContextMenu === "function") {
      const origSetContextMenu = Tray.prototype.setContextMenu;
      Tray.prototype.setContextMenu = function ccaTraySetContextMenu(menu) {
        return origSetContextMenu.call(this, augmentTrayMenuObject(menu));
      };
    }

    if (Tray && Tray.prototype && typeof Tray.prototype.popUpContextMenu === "function") {
      const origPopUpContextMenu = Tray.prototype.popUpContextMenu;
      Tray.prototype.popUpContextMenu = function ccaTrayPopUpContextMenu(menu, position) {
        if (menu) {
          return origPopUpContextMenu.call(this, augmentTrayMenuObject(menu), position);
        }
        return origPopUpContextMenu.call(this, menu, position);
      };
    }

    if (Tray && Tray.prototype && typeof Tray.prototype.on === "function") {
      const origTrayOn = Tray.prototype.on;
      Tray.prototype.on = function ccaTrayOn(eventName, listener) {
        if (eventName === "right-click" && process.env.CCA_CLAUDE_PORTAL_TEST_PROBE_FILE && lastBuiltFlatTemplate) {
          const previewTpl = augmentTrayTemplate(lastBuiltFlatTemplate, makeMenuCtx());
          runtimeTelemetry.trayMenuHookCount += 1;
          runtimeTelemetry.hasTrayEntry = true;
          runtimeTelemetry.lastTrayMenuLabels = previewTpl.map((item) => (item && (item.id || item.label || item.type)) || "");
          recordTestProbe();
        }
        return origTrayOn.call(this, eventName, listener);
      };
    }
  }

  if (ipcMain && typeof ipcMain.handle === "function") {
    const safeRegister = (channel, handler) => {
      try {
        if (typeof ipcMain.removeHandler === "function") {
          ipcMain.removeHandler(channel);
        }
        ipcMain.handle(channel, handler);
      } catch {
        // Ignore duplicate registration errors in exotic runtimes.
      }
    };

    safeRegister("cca-claude-portal:get-state", async (_event, report) => {
      if (report && typeof report === "object" && report.footerMounted) {
        runtimeTelemetry.footerMounted = true;
        runtimeTelemetry.footerRect = report.rect || null;
        runtimeTelemetry.footerProtocol = typeof report.protocol === "string" ? report.protocol : null;
        recordTestProbe();
      }
      const rootDir = getRootDir();
      const mode = readCurrentClaudeMode(rootDir);
      return {
        brandName: config.brandName,
        mode,
        hasSaved3pProfile: hasSaved3pProfile(rootDir),
        allowModeRelaunch: config.allowModeRelaunch,
        hasWebsiteUrl: Boolean(config.websiteUrl),
        maskedBalance: "****",
        appMenuHookCount: runtimeTelemetry.appMenuHookCount,
        trayMenuHookCount: runtimeTelemetry.trayMenuHookCount,
        popupHookCount: runtimeTelemetry.popupHookCount,
        hasAppMenuEntry: runtimeTelemetry.hasAppMenuEntry,
        hasTrayEntry: runtimeTelemetry.hasTrayEntry,
      };
    });

    safeRegister("cca-claude-portal:switch-mode", async (_event, payload) => {
      const mode = payload && typeof payload === "object" ? payload.targetMode : null;
      return requestModeSwitch(mode);
    });

    safeRegister("cca-claude-portal:open-website", async () => {
      if (!config.websiteUrl) return { ok: false };
      openWebsite();
      return { ok: true };
    });
  }

  globalThis.__ccaClaudePortalMainInstalled = true;
  return { installed: true, requestModeSwitch };
}

// Auto-install when required directly inside Electron main process (via launcher.js).
if (process.versions && process.versions.electron) {
  try {
    const electron = require("electron");
    installClaudePortalMain(electron);
  } catch {
    // Fail open: never block Claude Desktop boot if Electron hook throws.
  }
}

module.exports = {
  CCA_CLAUDE_MENU_ID,
  CCA_CLAUDE_TRAY_ID,
  FIRST_PARTY_FLAG,
  RESTARTED_FLAG,
  loadBundledConfig,
  validateHttpsUrl,
  resolve3pConfigRoot,
  readCurrentClaudeMode,
  hasSaved3pProfile,
  buildRelaunchArgs,
  switchClaudeModeAndRelaunch,
  augmentTrayTemplate,
  augmentAppMenuTemplate,
  installClaudePortalMain,
};
