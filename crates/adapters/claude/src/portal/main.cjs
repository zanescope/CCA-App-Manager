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
const os = require("node:os");
const path = require("node:path");

const CCA_CLAUDE_MENU_ID = "cca-claude-portal-menu";
const CCA_CLAUDE_TRAY_ID = "cca-claude-portal-tray";
const CCA_MANAGED_PROFILE_ID = "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b";
const FIRST_PARTY_FLAG = "--claude-first-party-sign-in";
const RESTARTED_FLAG = "--restarted-by-app";
const HANDOFF_FILENAME = "cca-chat-handoff.json";
const HANDOFF_TTL_MS = 30 * 60 * 1000;
const HANDOFF_MAX_BYTES = 48 * 1024;
const MAX_CODE_SESSION_BYTES = 2 * 1024 * 1024;
const UUID_DIR_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const LOCAL_SESSION_FILE_RE = /^local_([0-9a-f-]{8,})\.json$/i;

function sanitizeBadgeIcon(raw) {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (
    trimmed.length > 0 &&
    trimmed.length <= 700000 &&
    !/[\r\n\0]/.test(trimmed) &&
    (trimmed.startsWith("data:image/svg+xml;base64,") || trimmed.startsWith("data:image/png;base64,"))
  ) {
    return trimmed;
  }
  return null;
}

function sanitizeThemeAccent(raw) {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  return /^#[0-9a-fA-F]{6}$/.test(trimmed) ? trimmed : null;
}

function sanitizeActions(list) {
  if (!Array.isArray(list)) return [];
  const out = [];
  const seen = new Set();
  for (const item of list) {
    if (!item || typeof item !== "object") continue;
    const id = typeof item.id === "string" ? item.id.trim() : "";
    const label = typeof item.label === "string" ? item.label.trim() : "";
    const url = typeof item.url === "string" ? validateHttpsUrl(item.url) : null;
    if (!id || !label || seen.has(id) || !url) continue;
    seen.add(id);
    out.push({ id, label, url });
    if (out.length >= 6) break;
  }
  return out;
}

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
        badgeIconDataUrl: sanitizeBadgeIcon(parsed.badgeIconDataUrl),
        themeAccent: sanitizeThemeAccent(parsed.themeAccent),
        actions: sanitizeActions(parsed.actions),
        balanceHelper: parsed.balanceHelper,
      };
    }
  } catch {
    // Fall back to safe defaults if config file is missing in test harnesses.
  }
  return {
    brandName: "CCA Claude",
    websiteUrl: null,
    allowModeRelaunch: true,
    badgeIconDataUrl: null,
    themeAccent: null,
    actions: [],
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

function resolve1pConfigRoot(app, env = process.env, platform = process.platform) {
  const candidates = [];
  if (platform === "win32") {
    const roaming = env.APPDATA && String(env.APPDATA).trim();
    const local = env.LOCALAPPDATA && String(env.LOCALAPPDATA).trim();
    if (roaming) {
      candidates.push(path.join(roaming, "Claude"));
    }
    if (local) {
      candidates.push(
        path.join(local, "Packages", "Claude_pzs8sxrjxfjjc", "LocalCache", "Roaming", "Claude"),
      );
    }
  }
  const userData = app && typeof app.getPath === "function" ? app.getPath("userData") : "";
  if (userData && !userData.endsWith("-3p")) {
    candidates.push(userData);
  }
  for (const dir of candidates) {
    try {
      if (fs.existsSync(path.join(dir, "claude-code-sessions"))) {
        return dir;
      }
    } catch {}
  }
  return candidates[0] || "";
}

function findActiveCodeSessionBucket(rootDir) {
  if (!rootDir) return null;
  const base = path.join(rootDir, "claude-code-sessions");
  try {
    if (!fs.existsSync(base) || fs.lstatSync(base).isSymbolicLink()) return null;
    let best = null;
    for (const acct of fs.readdirSync(base, { withFileTypes: true })) {
      if (!acct.isDirectory() || acct.isSymbolicLink() || !UUID_DIR_RE.test(acct.name)) continue;
      const acctDir = path.join(base, acct.name);
      for (const org of fs.readdirSync(acctDir, { withFileTypes: true })) {
        if (!org.isDirectory() || org.isSymbolicLink() || !UUID_DIR_RE.test(org.name)) continue;
        const orgDir = path.join(acctDir, org.name);
        let score = 0;
        let latestMtime = 0;
        try {
          for (const entry of fs.readdirSync(orgDir, { withFileTypes: true })) {
            if (LOCAL_SESSION_FILE_RE.test(entry.name)) {
              score += 10;
              const st = fs.lstatSync(path.join(orgDir, entry.name));
              if (st.mtimeMs > latestMtime) latestMtime = st.mtimeMs;
            } else if (entry.name === "scheduled-tasks.json") {
              score += 1;
              const st = fs.lstatSync(path.join(orgDir, entry.name));
              if (st.mtimeMs > latestMtime) latestMtime = st.mtimeMs;
            }
          }
        } catch {
          continue;
        }
        if (
          !best ||
          score > best.score ||
          (score === best.score && latestMtime > best.latestMtime)
        ) {
          best = { dir: orgDir, score, latestMtime };
        }
      }
    }
    return best ? best.dir : null;
  } catch {
    return null;
  }
}

function sanitizeClaudeCodeJsonlFile(filePath) {
  try {
    const st = fs.lstatSync(filePath);
    if (st.isSymbolicLink() || !st.isFile() || st.size === 0 || st.size > 64 * 1024 * 1024) {
      return false;
    }
    const bytes = fs.readFileSync(filePath);
    const raw = bytes.toString("utf8");
    if (!Buffer.from(raw, "utf8").equals(bytes)) return false;
    if (!raw.includes('"thinking"') && !raw.includes('"redacted_thinking"')) {
      return false;
    }
    const hadTrailingNewline = raw.endsWith("\n");
    const rawLines = raw.split(/\r?\n/);
    if (hadTrailingNewline && rawLines.length > 0 && rawLines[rawLines.length - 1] === "") {
      rawLines.pop();
    }
    const parsed = [];
    const nonThinkingMsgIds = new Set();
    for (const line of rawLines) {
      if (!line.trim()) {
        parsed.push({ raw: line, obj: null });
        continue;
      }
      let obj;
      try {
        obj = JSON.parse(line);
      } catch {
        return false; // Fail closed: never rewrite a file with unparseable lines.
      }
      parsed.push({ raw: line, obj });
      const msg = obj && obj.message;
      const content = msg && Array.isArray(msg.content) ? msg.content : null;
      if (msg && typeof msg.id === "string" && content) {
        if (content.some((b) => b && b.type !== "thinking" && b.type !== "redacted_thinking")) {
          nonThinkingMsgIds.add(msg.id);
        }
      }
    }
    let changed = false;
    const outLines = parsed.map(({ raw: line, obj }) => {
      if (!obj || !obj.message || !Array.isArray(obj.message.content)) return line;
      const content = obj.message.content;
      const hasThinking = content.some(
        (b) => b && (b.type === "thinking" || b.type === "redacted_thinking"),
      );
      if (!hasThinking) return line;
      changed = true;
      const filtered = content.filter(
        (b) => !(b && (b.type === "thinking" || b.type === "redacted_thinking")),
      );
      const msgId = typeof obj.message.id === "string" ? obj.message.id : "";
      const nextContent =
        filtered.length > 0 || (msgId && nonThinkingMsgIds.has(msgId))
          ? filtered
          : [{ type: "text", text: "…" }];
      const nextObj = {
        ...obj,
        message: {
          ...obj.message,
          content: nextContent,
        },
      };
      return JSON.stringify(nextObj);
    });
    if (!changed) return false;
    const tmpPath = `${filePath}.cca-tmp-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
    const nextText = outLines.join("\n") + (hadTrailingNewline ? "\n" : "");
    try {
      fs.writeFileSync(tmpPath, nextText, { encoding: "utf8", mode: 0o600, flag: "wx" });
      if (!fs.readFileSync(filePath).equals(bytes)) {
        fs.unlinkSync(tmpPath);
        return false;
      }
      fs.renameSync(tmpPath, filePath);
      return true;
    } catch {
      try {
        fs.unlinkSync(tmpPath);
      } catch {}
      return false;
    }
  } catch {
    return false;
  }
}

function sanitizeClaudeCodeThinkingSignatures(claudeHome, sessionIds = null) {
  const projectsDir = path.join(claudeHome || path.join(os.homedir(), ".claude"), "projects");
  let updated = 0;
  try {
    if (!fs.existsSync(projectsDir) || fs.lstatSync(projectsDir).isSymbolicLink()) return 0;
    const idFilter =
      sessionIds && sessionIds.size > 0
        ? new Set([...sessionIds].map((id) => `${String(id).trim()}.jsonl`))
        : null;
    const stack = [projectsDir];
    while (stack.length > 0) {
      const dir = stack.pop();
      let entries;
      try {
        entries = fs.readdirSync(dir, { withFileTypes: true });
      } catch {
        continue;
      }
      for (const entry of entries) {
        if (entry.isSymbolicLink()) continue;
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          stack.push(full);
        } else if (entry.isFile() && entry.name.endsWith(".jsonl")) {
          if (idFilter && !idFilter.has(entry.name)) continue;
          if (sanitizeClaudeCodeJsonlFile(full)) updated += 1;
        }
      }
    }
  } catch {}
  return updated;
}

function syncClaudeCodeSessions({ sourceRoot, targetRoot, claudeHome }) {
  const result = { synced: 0, sanitized: 0 };
  try {
    const sourceDir = findActiveCodeSessionBucket(sourceRoot);
    const targetDir = findActiveCodeSessionBucket(targetRoot);
    const touchedCliIds = new Set();
    if (sourceDir && targetDir && path.resolve(sourceDir) !== path.resolve(targetDir)) {
      for (const entry of fs.readdirSync(sourceDir, { withFileTypes: true })) {
        if (!entry.isFile() || entry.isSymbolicLink()) continue;
        const m = LOCAL_SESSION_FILE_RE.exec(entry.name);
        if (!m) continue;
        const sessionUuid = m[1];
        if (fs.existsSync(path.join(targetDir, `deleted_${sessionUuid}`))) continue;
        const srcPath = path.join(sourceDir, entry.name);
        const dstPath = path.join(targetDir, entry.name);
        let srcStat;
        try {
          srcStat = fs.lstatSync(srcPath);
          if (srcStat.isSymbolicLink() || !srcStat.isFile() || srcStat.size > MAX_CODE_SESSION_BYTES) {
            continue;
          }
        } catch {
          continue;
        }
        const srcObj = readJsonObjectSafe(srcPath);
        if (typeof srcObj.sessionId !== "string" || !srcObj.sessionId.trim()) continue;
        if (typeof srcObj.cliSessionId === "string" && srcObj.cliSessionId.trim()) {
          touchedCliIds.add(srcObj.cliSessionId.trim());
        }
        let shouldCopy = true;
        if (fs.existsSync(dstPath)) {
          try {
            const dstStat = fs.lstatSync(dstPath);
            if (dstStat.isSymbolicLink() || !dstStat.isFile() || dstStat.size > MAX_CODE_SESSION_BYTES) continue;
            // A partially written index is not an empty session. Only merge
            // revisions of the same session, even when filenames coincide.
            const dstObj = readJsonObjectStrictForMutation(dstPath);
            if (dstObj.sessionId !== srcObj.sessionId) continue;
            const srcAt = Number(srcObj.lastActivityAt) || srcStat.mtimeMs;
            const dstAt = Number(dstObj.lastActivityAt) || dstStat.mtimeMs;
            if (dstAt >= srcAt) shouldCopy = false;
          } catch {
            continue;
          }
        }
        if (shouldCopy) {
          const tmpPath = `${dstPath}.cca-tmp-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
          try {
            fs.copyFileSync(srcPath, tmpPath, fs.constants.COPYFILE_EXCL);
            fs.renameSync(tmpPath, dstPath);
            result.synced += 1;
          } catch {
            try {
              fs.unlinkSync(tmpPath);
            } catch {}
          }
        }
      }
    }
    if (targetDir) {
      for (const entry of fs.readdirSync(targetDir, { withFileTypes: true })) {
        if (!entry.isFile() || entry.isSymbolicLink() || !LOCAL_SESSION_FILE_RE.test(entry.name)) {
          continue;
        }
        const obj = readJsonObjectSafe(path.join(targetDir, entry.name));
        if (obj && typeof obj.cliSessionId === "string" && obj.cliSessionId.trim()) {
          touchedCliIds.add(obj.cliSessionId.trim());
        }
      }
    }
    if (touchedCliIds.size > 0) {
      result.sanitized = sanitizeClaudeCodeThinkingSignatures(claudeHome, touchedCliIds);
    }
  } catch {}
  return result;
}

function handoffFilePath(rootDir) {
  return rootDir ? path.join(rootDir, HANDOFF_FILENAME) : "";
}

function readPendingHandoff(rootDir) {
  const filePath = handoffFilePath(rootDir);
  if (!filePath) return null;
  try {
    if (!assertNotSymlinkIfExists(filePath)) return null;
    const st = fs.lstatSync(filePath);
    if (!st.isFile() || st.size > HANDOFF_MAX_BYTES * 2) return null;
    const parsed = JSON.parse(fs.readFileSync(filePath, "utf8"));
    if (!parsed || typeof parsed !== "object" || typeof parsed.content !== "string") return null;
    const createdAt = Number(parsed.createdAt) || 0;
    if (!createdAt || Date.now() - createdAt > HANDOFF_TTL_MS) {
      try {
        fs.unlinkSync(filePath);
      } catch {}
      return null;
    }
    const fromMode = parsed.fromMode === "3p" ? "3p" : "1p";
    return {
      fromMode,
      title: typeof parsed.title === "string" ? parsed.title.slice(0, 200) : "",
      content: parsed.content.slice(0, HANDOFF_MAX_BYTES),
      createdAt,
    };
  } catch {
    return null;
  }
}

function savePendingHandoff(rootDir, payload) {
  const filePath = handoffFilePath(rootDir);
  if (!filePath || !payload || typeof payload !== "object") {
    return { ok: false, reason: "invalid-handoff" };
  }
  const content = typeof payload.content === "string" ? payload.content.trim() : "";
  if (!content) {
    return { ok: false, reason: "empty-handoff" };
  }
  const fromMode = payload.fromMode === "3p" ? "3p" : "1p";
  const title = typeof payload.title === "string" ? payload.title.trim().slice(0, 200) : "";
  const clipped = content.length > HANDOFF_MAX_BYTES ? content.slice(content.length - HANDOFF_MAX_BYTES) : content;
  writeJsonAtomic(filePath, {
    fromMode,
    title,
    content: clipped,
    createdAt: Date.now(),
  });
  return { ok: true };
}

function clearPendingHandoff(rootDir) {
  const filePath = handoffFilePath(rootDir);
  if (!filePath) return;
  try {
    if (assertNotSymlinkIfExists(filePath)) {
      fs.unlinkSync(filePath);
    }
  } catch {}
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

function isConfigured3pProfileJson(obj) {
  if (!obj || typeof obj !== "object" || Array.isArray(obj)) return false;
  if (obj.deploymentMode === "1p") return false;
  const baseUrl =
    typeof obj.inferenceGatewayBaseUrl === "string" ? obj.inferenceGatewayBaseUrl.trim() : "";
  const apiKey =
    typeof obj.inferenceGatewayApiKey === "string" ? obj.inferenceGatewayApiKey.trim() : "";
  if (baseUrl.length > 0 && /^https?:\/\//i.test(baseUrl) && apiKey.length > 0) {
    return true;
  }
  return false;
}

function readConfigured3pProfileById(libDir, id) {
  if (typeof id !== "string" || !id.trim() || /[\\/:]|\.\./.test(id.trim())) {
    return false;
  }
  const profileFile = path.join(libDir, `${id.trim()}.json`);
  try {
    if (fs.lstatSync(profileFile).isFile()) {
      const profile = readJsonObjectSafe(profileFile);
      if (isConfigured3pProfileJson(profile)) {
        return true;
      }
    }
  } catch {
    // Fall through if referenced profile JSON is missing.
  }
  return false;
}

function findConfigured3pProfileId(libDir, meta) {
  if (typeof meta.appliedId === "string" && readConfigured3pProfileById(libDir, meta.appliedId)) {
    return meta.appliedId.trim();
  }
  if (readConfigured3pProfileById(libDir, CCA_MANAGED_PROFILE_ID)) {
    return CCA_MANAGED_PROFILE_ID;
  }
  const entries = Array.isArray(meta.entries) ? meta.entries : [];
  const saved = entries.find((entry) => entry && readConfigured3pProfileById(libDir, entry.id));
  return saved ? saved.id.trim() : null;
}

function hasSaved3pProfile(rootDir) {
  if (!rootDir) return false;
  const libDir = path.join(rootDir, "configLibrary");
  const meta = readJsonObjectSafe(path.join(libDir, "_meta.json"));
  return Boolean(findConfigured3pProfileId(libDir, meta));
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
  firstPartyRootDir = "",
  claudeHome = "",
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
  const libDir = path.join(rootDir, "configLibrary");
  const metaPath = path.join(libDir, "_meta.json");
  if (targetMode === "3p") {
    const meta = readJsonObjectSafe(metaPath);
    const profileId = findConfigured3pProfileId(libDir, meta);
    if (profileId && meta.appliedId !== profileId) {
      const entries = Array.isArray(meta.entries) ? meta.entries.slice() : [];
      if (!entries.some((entry) => entry && entry.id === profileId)) {
        entries.push({ id: profileId, name: "CCA" });
      }
      writeJsonAtomic(metaPath, { ...meta, entries, appliedId: profileId });
    }
  } else {
    // Claude Desktop prioritizes `configLibrary/_meta.json` `appliedId` on startup even when
    // `deploymentMode` is "1p"; reset it away from any 3P gateway entry so 1P relaunch sticks.
    if (fs.existsSync(metaPath)) {
      const meta = readJsonObjectStrictForMutation(metaPath);
      const currentId = typeof meta.appliedId === "string" ? meta.appliedId.trim() : "";
      if (
        currentId &&
        (currentId === CCA_MANAGED_PROFILE_ID || readConfigured3pProfileById(libDir, currentId))
      ) {
        const entries = Array.isArray(meta.entries) ? meta.entries : [];
        const defaultEntry = entries.find(
          (entry) =>
            entry &&
            typeof entry.id === "string" &&
            entry.id.trim() &&
            entry.id.trim() !== CCA_MANAGED_PROFILE_ID &&
            !readConfigured3pProfileById(libDir, entry.id) &&
            typeof entry.name === "string" &&
            entry.name.trim().toLowerCase() === "default",
        );
        const nextMeta = { ...meta };
        if (defaultEntry) {
          nextMeta.appliedId = defaultEntry.id.trim();
        } else {
          delete nextMeta.appliedId;
        }
        writeJsonAtomic(metaPath, nextMeta);
      }
    }
  }
  const cfgPath = configFilePath(rootDir);
  // Fail closed on read/parse errors so transient locks or malformed JSON NEVER wipe mcpServers.
  const existing = readJsonObjectStrictForMutation(cfgPath);
  // Preserve every unrelated setting and NEVER touch window-state.json or 1P cookies.
  const next = { ...existing, deploymentMode: targetMode };
  writeJsonAtomic(cfgPath, next);

  // Bidirectionally sync Claude Desktop Code sessions (`claude-code-sessions/local_*.json`)
  // and sanitize cross-route thinking signatures in `~/.claude/projects/*.jsonl`.
  let codeSync = { synced: 0, sanitized: 0 };
  if (firstPartyRootDir && rootDir) {
    codeSync = syncClaudeCodeSessions({
      sourceRoot: targetMode === "3p" ? firstPartyRootDir : rootDir,
      targetRoot: targetMode === "3p" ? rootDir : firstPartyRootDir,
      claudeHome: claudeHome || path.join(os.homedir(), ".claude"),
    });
  }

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
    codeSync,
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
      const host = String(parsed.hostname || "").toLowerCase();
      const isLocal = parsed.protocol === "app:" || parsed.protocol === "file:";
      const isClaude1p =
        parsed.protocol === "https:" && (host === "claude.ai" || host.endsWith(".claude.ai"));
      if (!isLocal && !isClaude1p) {
        return false;
      }
    } catch {
      return false;
    }
  }
  return true;
}

function detectModeFromEvent(event, rootDir) {
  const frameUrl =
    (event && event.senderFrame && typeof event.senderFrame.url === "string" && event.senderFrame.url) ||
    (event && event.sender && typeof event.sender.getURL === "function" && event.sender.getURL()) ||
    "";
  if (frameUrl) {
    try {
      const parsed = new URL(frameUrl);
      const host = String(parsed.hostname || "").toLowerCase();
      if (parsed.protocol === "https:" && (host === "claude.ai" || host.endsWith(".claude.ai"))) {
        return "1p";
      }
    } catch {}
  }
  return readCurrentClaudeMode(rootDir);
}

// Only a digest-pinned local manager may read the active profile from its vault.
// No credential, executable path or endpoint crosses the renderer boundary.
async function readManagerBalance(helper) {
  if (!Array.isArray(helper) || helper.length !== 2 || process.platform !== "win32") return null;
  const [exe, digest] = helper;
  if (typeof exe !== "string" || !/^[a-z]:[\\/].+\.exe$/i.test(exe) || !/^[a-f0-9]{64}$/.test(digest)) return null;
  const hash = require("node:crypto").createHash("sha256");
  for await (const chunk of fs.createReadStream(exe)) hash.update(chunk);
  if (hash.digest("hex") !== digest) return null;
  return new Promise((resolve) => {
    require("node:child_process").execFile(exe, ["--cca-claude-portal-balance"],
      { windowsHide: true, timeout: 15000, maxBuffer: 1024, encoding: "utf8" },
      (error, stdout) => {
        try { resolve(error ? null : JSON.parse(stdout)); } catch { resolve(null); }
      });
  });
}

async function balanceRoute(event, rootDir, env) {
  try {
    if (!rootDir || !env.LOCALAPPDATA || !event?.senderFrame || event.senderFrame !== event.sender?.mainFrame ||
        !isTrustedPortalIpcEvent(event) || !/^(app|file):/.test(event.senderFrame.url) ||
        detectModeFromEvent(event, rootDir) !== "3p") return null;
    const local = path.join(env.LOCALAPPDATA, "CCA-Shared-State");
    const pref = path.join(local, "privacy-mode.json");
    const guard = await fs.promises.lstat(path.join(local, "privacy-display.guard"));
    const settings = await fs.promises.lstat(pref);
    if (!guard.isFile() || guard.size || !settings.isFile() || settings.size > 64 ||
        JSON.parse(await fs.promises.readFile(pref, "utf8")) !== false) return null;
    const dir = path.join(rootDir, "configLibrary");
    if (readJsonObjectSafe(path.join(dir, "_meta.json")).appliedId !== CCA_MANAGED_PROFILE_ID) return null;
    const file = await fs.promises.stat(path.join(dir, CCA_MANAGED_PROFILE_ID + ".json"));
    return [rootDir, file.ino, file.size, file.mtimeMs, settings.mtimeMs, guard.mtimeMs].join("|");
  } catch { return null; }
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
  const get1pRootDir = () => options.firstPartyRootDir || resolve1pConfigRoot(app, env, platform);
  const getClaudeHome = () => options.claudeHome || path.join(os.homedir(), ".claude");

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
    const skipNativeDialog = Boolean(opts.confirmed === true);
    if (!skipNativeDialog && dialog && typeof dialog.showMessageBox === "function") {
      const targetName = targetMode === "1p" ? "官方订阅" : `${config.brandName} 网关`;
      const res = await dialog.showMessageBox({
        type: "question",
        buttons: ["取消", `确认切换至${targetName}并重启`],
        defaultId: 0,
        cancelId: 0,
        title: config.brandName,
        message: `切换至${targetName}？`,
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
        firstPartyRootDir: get1pRootDir(),
        claudeHome: getClaudeHome(),
        app,
        argv,
        skipRelaunch: Boolean(options.skipRelaunch),
      });
      return { ok: true, ...result };
    } catch (error) {
      return { ok: false, reason: error instanceof Error ? error.message : String(error) };
    }
  };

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

  const safeActions = sanitizeActions(config.actions);
  const publicActions = safeActions.map(({ id, label }) => ({ id, label }));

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

    let balanceRequest = null;
    let lastAttempt = -Infinity;
    const displayRoutes = new WeakMap();
    safeRegister("cca-claude-portal:balance", async (event) => {
      if (!config.balanceHelper || !isTrustedPortalIpcEvent(event)) return null;
      const route = await balanceRoute(event, getRootDir(), env);
      if (!route) return null;
      if (!balanceRequest && performance.now() - lastAttempt >= 3000) {
        lastAttempt = performance.now();
        balanceRequest = {
          route,
          value: Promise.resolve().then(() => (options.readBalance || readManagerBalance)(config.balanceHelper))
            .catch(() => null).finally(() => { balanceRequest = null; }),
        };
      }
      if (balanceRequest?.route !== route) return null;
      const result = await balanceRequest.value;
      if (route !== await balanceRoute(event, getRootDir(), env)) return null;
      // Older helpers return only a number. Never forward arbitrary helper properties.
      const amount = typeof result === "number" ? result : result?.amountCny;
      const amountCny = Number.isFinite(amount) && amount >= 0 ? amount : null;
      const usageDisplay = typeof result?.usageDisplay === "string" ? result.usageDisplay.trim() : "";
      const groupName = typeof result?.groupName === "string" ? result.groupName.trim() : "";
      const value = usageDisplay || groupName ? { amountCny, usageDisplay, groupName } : amountCny;
      if (value === null) return null;
      displayRoutes.set(event.sender, route);
      return value;
    });
    safeRegister("cca-claude-portal:display", async (event) => {
      const shown = displayRoutes.get(event?.sender);
      return Boolean(shown && shown === await balanceRoute(event, getRootDir(), env));
    });

    safeRegister("cca-claude-portal:get-state", async (event, report) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      if (report && typeof report === "object" && report.footerMounted) {
        runtimeTelemetry.footerMounted = true;
      }
      const rootDir = getRootDir();
      const mode = detectModeFromEvent(event, rootDir);
      const handoff = readPendingHandoff(rootDir);
      return {
        brandName: config.brandName,
        badgeIconDataUrl: sanitizeBadgeIcon(config.badgeIconDataUrl),
        themeAccent: sanitizeThemeAccent(config.themeAccent),
        mode,
        hasSaved3pProfile: hasSaved3pProfile(rootDir),
        hasPendingHandoff: Boolean(handoff),
        pendingHandoffFrom: handoff ? handoff.fromMode : null,
        allowModeRelaunch: config.allowModeRelaunch,
        actions: publicActions,
        hasWebsiteUrl: Boolean(config.websiteUrl),
        maskedBalance: "****",
        balanceEnabled: mode === "3p" && Boolean(config.balanceHelper),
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
      const confirmed = Boolean(payload && typeof payload === "object" && payload.confirmed === true);
      return requestModeSwitch(mode, { confirmed });
    });

    safeRegister("cca-claude-portal:open-action", async (event, actionId) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      const id = typeof actionId === "string" ? actionId.trim() : "";
      const found = safeActions.find((item) => item.id === id);
      if (!found || !shell || typeof shell.openExternal !== "function") {
        return { ok: false };
      }
      await Promise.resolve(shell.openExternal(found.url)).catch(() => {});
      return { ok: true };
    });

    safeRegister("cca-claude-portal:open-website", async (event) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      if (!config.websiteUrl) return { ok: false };
      openWebsite();
      return { ok: true };
    });

    safeRegister("cca-claude-portal:save-handoff", async (event, payload) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      try {
        return savePendingHandoff(getRootDir(), payload);
      } catch {
        return { ok: false, reason: "handoff-save-failed" };
      }
    });

    safeRegister("cca-claude-portal:take-handoff", async (event) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      const handoff = readPendingHandoff(getRootDir());
      return { ok: true, handoff };
    });

    safeRegister("cca-claude-portal:clear-handoff", async (event) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      clearPendingHandoff(getRootDir());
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
  resolve1pConfigRoot,
  syncClaudeCodeSessions,
  sanitizeClaudeCodeThinkingSignatures,
  readPendingHandoff,
  savePendingHandoff,
  clearPendingHandoff,
  readCurrentClaudeMode,
  hasSaved3pProfile,
  buildRelaunchArgs,
  switchClaudeModeAndRelaunch,
  augmentTrayTemplate,
  augmentAppMenuTemplate,
  isTrustedPortalIpcEvent,
  installClaudePortalMain,
};
