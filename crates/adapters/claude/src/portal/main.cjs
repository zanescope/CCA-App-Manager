"use strict";

// Windows-only Claude Desktop (18.35363+) in-process portal main-process runtime.
// Loaded from `.vite/build/launcher.js` BEFORE `require("./index.pre.js")`, outside
// V8 compile-cache (.jsc) scope and independent of Vite chunk hashes or UI locale.
//
// Security & reliability guarantees:
// - Zero API keys or OAuth cookies read, stored, or exposed.
// - Zero test-only environment backdoors in production runtime.
// - Validates IPC sender mainFrame + local 3P scheme before servicing renderer requests.
// - Augments system tray (`Tray.prototype.setContextMenu` + `Tray.prototype.popUpContextMenu`)
//   and application menu (`Menu.setApplicationMenu` + `Menu.prototype.popup` +
//   `BrowserWindow.prototype.setMenu`) in both 1P and 3P.
// - Performs confirmed same-window-bounds 1P <-> 3P relaunch by atomically updating ONLY
//   `deploymentMode` in `<3p-config-root>/claude_desktop_config.json` (failing closed if an
//   existing config file cannot be read or parsed, preserving `window-state.json`, 1P session
//   cookies, and 3P `configLibrary/`).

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
        brandName:
          typeof parsed.brandName === "string" && parsed.brandName.trim()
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

function isPrivateOrLocalHostname(host) {
  const h = String(host || "").toLowerCase().replace(/^\[|\]$/g, "");
  if (!h || h === "localhost" || h.endsWith(".localhost") || h === "::1" || h === "::") {
    return true;
  }
  if (/^\d+\.\d+\.\d+\.\d+$/.test(h)) {
    const parts = h.split(".").map((n) => Number(n));
    if (parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return true;
    const [a, b] = parts;
    if (a === 0 || a === 10 || a === 127 || a >= 224) return true;
    if (a === 169 && b === 254) return true;
    if (a === 172 && b >= 16 && b <= 31) return true;
    if (a === 192 && b === 168) return true;
    if (a === 100 && b >= 64 && b <= 127) return true;
  }
  if (h.includes(":") && (h.startsWith("fc") || h.startsWith("fd") || h.startsWith("fe80:"))) {
    return true;
  }
  return false;
}

function validateHttpsUrl(raw) {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || /[\r\n\0\\]/.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    if (
      parsed.protocol !== "https:" ||
      !parsed.hostname ||
      parsed.username ||
      parsed.password ||
      isPrivateOrLocalHostname(parsed.hostname)
    ) {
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
  const candidates = [];
  if (platform === "win32") {
    const local = env.LOCALAPPDATA && String(env.LOCALAPPDATA).trim();
    const roaming = env.APPDATA && String(env.APPDATA).trim();
    if (local) {
      candidates.push(path.join(local, "Claude-3p"));
      candidates.push(
        path.join(local, "Packages", "Claude_pzs8sxrjxfjjc", "LocalCache", "Local", "Claude-3p"),
      );
      candidates.push(
        path.join(local, "Packages", "Claude_pzs8sxrjxfjjc", "LocalCache", "Roaming", "Claude-3p"),
      );
    }
    if (roaming) {
      candidates.push(path.join(roaming, "Claude-3p"));
    }
  }
  const userData = app && typeof app.getPath === "function" ? app.getPath("userData") : "";
  if (userData) {
    candidates.push(userData.endsWith("-3p") ? userData : `${userData}-3p`);
  }
  for (const dir of candidates) {
    try {
      if (
        fs.existsSync(path.join(dir, "claude_desktop_config.json")) ||
        fs.existsSync(path.join(dir, "configLibrary", "_meta.json"))
      ) {
        return dir;
      }
    } catch {
      // Ignore inaccessible candidates.
    }
  }
  return candidates[0] || "";
}

function configFilePath(rootDir) {
  return path.join(rootDir, "claude_desktop_config.json");
}

function assertNotSymlinkIfExists(filePath) {
  try {
    const st = fs.lstatSync(filePath);
    if (st.isSymbolicLink()) {
      throw new Error(`Refusing symbolic link at ${filePath}`);
    }
    return true;
  } catch (err) {
    if (err && err.code === "ENOENT") return false;
    throw err;
  }
}

function readJsonObjectSafe(filePath) {
  try {
    if (!assertNotSymlinkIfExists(filePath)) return {};
    const raw = fs.readFileSync(filePath, "utf8").replace(/^\uFEFF/, "");
    const parsed = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed;
    }
  } catch {
    // Missing or unreadable config defaults to empty object for read-only inspection.
  }
  return {};
}

function readJsonObjectStrictForMutation(filePath) {
  if (!assertNotSymlinkIfExists(filePath)) {
    return {};
  }
  const raw = fs.readFileSync(filePath, "utf8").replace(/^\uFEFF/, "");
  const parsed = JSON.parse(raw);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("claude_desktop_config.json 根节点不是有效 JSON 对象，已中止写入以保护原有配置。");
  }
  return parsed;
}

function writeJsonAtomic(filePath, value) {
  const dir = path.dirname(filePath);
  fs.mkdirSync(dir, { recursive: true });
  assertNotSymlinkIfExists(dir);
  assertNotSymlinkIfExists(filePath);
  const tmpPath = `${filePath}.cca-tmp-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
  const serialized = `${JSON.stringify(value, null, 2)}\n`;
  try {
    fs.writeFileSync(tmpPath, serialized, { encoding: "utf8", mode: 0o600, flag: "wx" });
    fs.renameSync(tmpPath, filePath);
  } catch (err) {
    try {
      fs.unlinkSync(tmpPath);
    } catch {
      // Ignore best-effort temp cleanup failure.
    }
    throw err;
  }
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
  const libDir = path.join(rootDir, "configLibrary");
  const metaPath = path.join(libDir, "_meta.json");
  const meta = readJsonObjectSafe(metaPath);
  if (typeof meta.appliedId === "string" && meta.appliedId.trim().length > 0) {
    const id = meta.appliedId.trim();
    if (!/[\\/:]|\.\./.test(id)) {
      const profileFile = path.join(libDir, `${id}.json`);
      try {
        if (fs.lstatSync(profileFile).isFile()) {
          return true;
        }
      } catch {
        // Fall through if referenced profile JSON is missing.
      }
    }
  }
  return false;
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
  // Fail closed on read/parse errors so transient locks or malformed JSON NEVER wipe mcpServers.
  const existing = readJsonObjectStrictForMutation(cfgPath);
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
  const modeLabel =
    currentMode === "3p" ? "当前模式：3P 服务商线路（****）" : "当前模式：1P 官方订阅（****）";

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

function isTrustedPortalIpcEvent(event) {
  if (!event || typeof event !== "object") return false;
  if (event.senderFrame && event.sender && event.sender.mainFrame) {
    if (event.senderFrame !== event.sender.mainFrame) {
      return false;
    }
  }
  const frameUrl =
    (event.senderFrame && typeof event.senderFrame.url === "string" && event.senderFrame.url) ||
    (event.sender && typeof event.sender.getURL === "function" && event.sender.getURL()) ||
    "";
  if (frameUrl) {
    try {
      const parsed = new URL(frameUrl);
      if (parsed.protocol !== "app:" && parsed.protocol !== "file:") {
        return false;
      }
    } catch {
      return false;
    }
  }
  return true;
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
    const autoConfirm = Boolean(opts.confirmed && options.allowAutoConfirmForTest === true);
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
  const runtimeTelemetry = {
    pid: process.pid,
    argvFlags: Array.isArray(argv)
      ? argv.filter((a) => String(a).startsWith("--claude-") || a === RESTARTED_FLAG)
      : [],
    appMenuHookCount: 0,
    trayMenuHookCount: 0,
    popupHookCount: 0,
    hasAppMenuEntry: false,
    hasTrayEntry: false,
    footerMounted: false,
  };
  globalThis.__ccaClaudePortalRuntimeState = runtimeTelemetry;

  if (Menu && typeof Menu.buildFromTemplate === "function") {
    const origBuild = Menu.buildFromTemplate.bind(Menu);
    const buildTagged = (template, isAugmented) => {
      const built = origBuild(template);
      if (built && typeof built === "object") {
        templateByMenu.set(built, template);
        if (isAugmented) augmentedMenus.add(built);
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

    safeRegister("cca-claude-portal:get-state", async (event, report) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      if (report && typeof report === "object" && report.footerMounted) {
        runtimeTelemetry.footerMounted = true;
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

    safeRegister("cca-claude-portal:switch-mode", async (event, payload) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      const mode = payload && typeof payload === "object" ? payload.targetMode : null;
      return requestModeSwitch(mode);
    });

    safeRegister("cca-claude-portal:open-website", async (event) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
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
  isTrustedPortalIpcEvent,
  installClaudePortalMain,
};
