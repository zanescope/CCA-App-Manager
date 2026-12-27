"use strict";

// Windows-only Claude Desktop (18.35363+) in-process portal main-process runtime.
// Loaded from `.vite/build/launcher.js` BEFORE `require("./index.pre.js")`, outside
// V8 compile-cache (.jsc) scope and independent of Vite chunk hashes or UI locale.
//
// Security & reliability guarantees:
// - Profile credentials stay out of IPC responses. Native menus remain untouched.
// - Only the host main frame can request a mode switch or a chat handoff.
// - Validate both the desktop config and the profile index before a confirmed relaunch.

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const __ccaShared =
  typeof __CCA_PORTAL_MAIN_HELPERS__ !== "undefined"
    ? __CCA_PORTAL_MAIN_HELPERS__
    : require("../../../shared/portal-main-helpers.cjs");
const {
  BALANCE_INTERVALS,
  PRIVACY_STATE,
  execPinnedBalanceHelper,
  isPrivacyPreferenceHidden,
  sanitizeBadgeIcon,
  sanitizeThemeAccent,
} = __ccaShared;
const validateHttpsUrl = (raw) => __ccaShared.validateHttpsUrl(raw);
const sanitizeActions = (list) => __ccaShared.sanitizeWebActions(list, null, true);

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
        modelEndpoint: parsed.modelEndpoint,
        validationProtocol: parsed.validationProtocol,
        allowCustomEndpoints: parsed.allowCustomEndpoints === true,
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

// Electron supplies the current host's data root. Never enumerate other
// app families or send a portable installation to an installed Store profile.
function hostLocalCache(app,local) {
  if (!local || typeof app?.getPath!=="function") return null;
  const root = app.getPath("userData");
  if (!root || !path.isAbsolute(root)) return null;
  const parts = path.relative(path.join(local,"Packages"),root).split(path.sep);
  if (parts.length !== 4 || !/^Claude_[a-z0-9]{13}$/i.test(parts[0]) ||
      parts[1]!=="LocalCache" || !["Local","Roaming"].includes(parts[2]) ||
      !["Claude","Claude-3p","Claude-Data"].includes(parts[3])) return null;
  return path.join(local,"Packages",parts[0],"LocalCache");
}

function resolve3pConfigRoot(app, env = process.env, platform = process.platform) {
  if (env.CLAUDE_USER_DATA_DIR && String(env.CLAUDE_USER_DATA_DIR).trim()) {
    return String(env.CLAUDE_USER_DATA_DIR).trim();
  }
  const candidates = [];
  if (platform === "win32") {
    const local = env.LOCALAPPDATA && String(env.LOCALAPPDATA).trim();
    const roaming = env.APPDATA && String(env.APPDATA).trim();
    const cache = hostLocalCache(app,local);
    if (cache) {
      candidates.push(path.join(cache,"Local","Claude-3p"),path.join(cache,"Roaming","Claude-3p"));
    } else {
      if (local) candidates.push(path.join(local, "Claude-3p"));
      if (roaming) candidates.push(path.join(roaming, "Claude-3p"));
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
    const cache = hostLocalCache(app,local);
    if (cache) return path.join(cache,"Roaming","Claude");
    if (roaming) candidates.push(path.join(roaming, "Claude"));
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
    let bucket = null;
    for (const acct of fs.readdirSync(base, { withFileTypes: true })) {
      if (!acct.isDirectory() || acct.isSymbolicLink() || !UUID_DIR_RE.test(acct.name)) continue;
      const acctDir = path.join(base, acct.name);
      for (const org of fs.readdirSync(acctDir, { withFileTypes: true })) {
        if (!org.isDirectory() || org.isSymbolicLink() || !UUID_DIR_RE.test(org.name)) continue;
        // Counts and timestamps do not identify the signed-in account.
        // A second account/organization needs an explicit host selection.
        if (bucket) return null;
        bucket = path.join(acctDir, org.name);
      }
    }
    return bucket;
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
    const tmpPath = makeTempPath(filePath);
    const nextText = outLines.join("\n") + (hadTrailingNewline ? "\n" : "");
    try {
      fs.writeFileSync(tmpPath, nextText, { encoding: "utf8", mode: 0o600, flag: "wx" });
      if (!fs.readFileSync(filePath).equals(bytes)) {
        unlinkSilent(tmpPath);
        return false;
      }
      __ccaShared.replaceFile(fs,tmpPath,filePath);
      return true;
    } catch {
      unlinkSilent(tmpPath);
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

// The prompt and the actual sync must apply the same eligibility checks.
// Expose a boolean to the renderer, never the paths or session contents.
function* codeSessionCandidates(sourceDir, targetDir) {
  if (!sourceDir || !targetDir || path.resolve(sourceDir) === path.resolve(targetDir)) return;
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
    yield { srcPath, dstPath, shouldCopy, cliSessionId: srcObj.cliSessionId };
  }
}

function hasCodeSessions(sourceRoot, targetRoot) {
  try {
    const sourceDir = findActiveCodeSessionBucket(sourceRoot);
    const targetDir = findActiveCodeSessionBucket(targetRoot);
    return !codeSessionCandidates(sourceDir, targetDir).next().done;
  } catch {
    return false;
  }
}

function syncClaudeCodeSessions({ sourceRoot, targetRoot, claudeHome }) {
  const result = { synced: 0, sanitized: 0 };
  try {
    const sourceDir = findActiveCodeSessionBucket(sourceRoot);
    const targetDir = findActiveCodeSessionBucket(targetRoot);
    if (!sourceDir || !targetDir || path.resolve(sourceDir) === path.resolve(targetDir)) return result;
    const touchedCliIds = new Set();
    for (const { srcPath, dstPath, shouldCopy, cliSessionId } of codeSessionCandidates(sourceDir, targetDir)) {
      if (typeof cliSessionId === "string" && cliSessionId.trim()) touchedCliIds.add(cliSessionId.trim());
      if (shouldCopy) {
        const tmpPath = makeTempPath(dstPath);
        try {
          fs.copyFileSync(srcPath, tmpPath, fs.constants.COPYFILE_EXCL);
          __ccaShared.replaceFile(fs,tmpPath,dstPath);
          result.synced += 1;
        } catch {
          unlinkSilent(tmpPath);
        }
      }
    }
    for (const entry of fs.readdirSync(targetDir, { withFileTypes: true })) {
      if (!entry.isFile() || entry.isSymbolicLink() || !LOCAL_SESSION_FILE_RE.test(entry.name)) {
        continue;
      }
      const obj = readJsonObjectSafe(path.join(targetDir, entry.name));
      if (obj && typeof obj.cliSessionId === "string" && obj.cliSessionId.trim()) {
        touchedCliIds.add(obj.cliSessionId.trim());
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
    if (!createdAt || Date.now() - createdAt > HANDOFF_TTL_MS) return null;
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

function readJsonSnapshot(filePath) {
  if (!assertNotSymlinkIfExists(filePath)) {
    return { raw: null, value: {} };
  }
  const raw = fs.readFileSync(filePath, "utf8");
  const parsed = JSON.parse(raw.replace(/^\uFEFF/, ""));
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("配置文件根节点无效，已中止写入以保护原有配置。");
  }
  return { raw, value: parsed };
}

function readJsonObjectStrictForMutation(filePath) {
  return readJsonSnapshot(filePath).value;
}

function writeJsonAtomic(filePath, value) {
  return writeTextAtomic(filePath, JSON.stringify(value, null, 2) + "\n");
}

function makeTempPath(filePath) {
  return `${filePath}.cca-tmp-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
}

function unlinkSilent(filePath) {
  try {
    fs.unlinkSync(filePath);
  } catch {
    // Ignore best-effort temp cleanup failure.
  }
}

function writeTextAtomic(filePath, serialized) {
  const dir = path.dirname(filePath);
  fs.mkdirSync(dir, { recursive: true });
  assertNotSymlinkIfExists(dir);
  assertNotSymlinkIfExists(filePath);
  const tmpPath = makeTempPath(filePath);
  try {
    fs.writeFileSync(tmpPath, serialized, { encoding: "utf8", mode: 0o600, flag: "wx" });
    __ccaShared.replaceFile(fs,tmpPath,filePath);
  } catch (err) {
    unlinkSilent(tmpPath);
    throw err;
  }
}

function readCurrentClaudeMode(rootDir) {
  if (!rootDir) return "unknown";
  try {
    const { value: cfg } = readJsonSnapshot(configFilePath(rootDir));
    if (cfg.deploymentMode === "3p") return "3p";
    if (cfg.deploymentMode === "1p" || cfg.deploymentMode == null) return "1p";
  } catch {}
  return "unknown";
}

function isConfigured3pProfileJson(obj) {
  if (!obj || typeof obj !== "object" || Array.isArray(obj)) return false;
  if (obj.deploymentMode === "1p") return false;
  const baseUrl =
    typeof obj.inferenceGatewayBaseUrl === "string" ? obj.inferenceGatewayBaseUrl.trim() : "";
  // An empty key makes the gateway unavailable, but the profile is still selectable.
  if (!/^https?:\/\//i.test(baseUrl)) return false;
  try {
    const url = new URL(baseUrl);
    return Boolean(url.hostname) && !url.username && !url.password;
  } catch {
    return false;
  }
}

// null means unreadable. Only a missing file or an explicitly empty key
// provides evidence that the selected profile has no credential.
function read3pProfileById(libDir, id) {
  if (typeof id !== "string" || !id.trim() || /[\\/:]|\.\./.test(id.trim())) {
    return null;
  }
  const profileFile = path.join(libDir, `${id.trim()}.json`);
  try {
    if (!fs.lstatSync(profileFile).isFile()) return null;
    return readJsonSnapshot(profileFile).value;
  } catch (error) {
    return error?.code === "ENOENT" ? {} : null;
  }
}

function readConfigured3pProfileById(libDir, id) {
  return isConfigured3pProfileJson(read3pProfileById(libDir, id));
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

// Use the host's own Windows storage adapter for this managed field only.
// Never send an opened Claude secret to the worker, renderer or an endpoint.
async function verifyManagedGateway(verification, gateway, key) {
  if (typeof key !== "string" || key.length > 16384) return "unverified";
  if (!key.trimStart().startsWith("__sealed__:")) return verification.check(gateway, key);
  const prefix = "__sealed__:v1:";
  const envelope = "anthropic.claude.crossProfileSecret.v1:";
  if (process.platform !== "win32" || !key.trimStart().startsWith(prefix)) return "unverified";
  let clear;
  try {
    const host = require("@ant/claude-native");
    const data = Buffer.from(key.trimStart().slice(prefix.length), "base64");
    clear = await host.userDpapiUnprotect(data);
    if (!Buffer.isBuffer(clear) || clear.toString("utf8", 0, envelope.length) !== envelope) return "unverified";
    const field = JSON.parse(clear.toString("utf8", envelope.length))?.configLibrary;
    if (field?.key !== "inferenceGatewayApiKey" || typeof field.value !== "string" || !field.value) return "unverified";
    const digest = require("node:crypto").createHash("sha256").update(field.value).digest("hex");
    return verification.check(gateway, digest, true);
  } catch { return "unverified"; }
  finally { if (Buffer.isBuffer(clear)) clear.fill(0); }
}

// An active 3p profile must stand on its own. Another saved profile cannot
// supply evidence about its key. Never send the profile itself through IPC.
async function portalGatewayState(rootDir, mode, verification, allowCustomEndpoints) {
  if (!rootDir) return { hasSaved3pProfile: null };
  try {
    const dir = path.join(rootDir, "configLibrary");
    const { value: meta } = readJsonSnapshot(path.join(dir, "_meta.json"));
    if (mode === "3p") {
      const profile = read3pProfileById(dir, meta.appliedId || CCA_MANAGED_PROFILE_ID);
      if (!profile || profile.deploymentMode === "1p") return { hasSaved3pProfile: null };
      const key = profile.inferenceGatewayApiKey;
      const missing = key == null || (typeof key === "string" && !key.trim());
      const configured = isConfigured3pProfileJson(profile);
      const managed = !meta.appliedId || meta.appliedId === CCA_MANAGED_PROFILE_ID;
      if (allowCustomEndpoints && managed && __ccaShared.localGatewayUrl(profile.inferenceGatewayBaseUrl)) {
        return {hasSaved3pProfile:true,keyStatus:missing ? "missing" : "unverified",localGateway:true};
      }
      const keyStatus = missing ? "missing" : configured && managed
        ? await verifyManagedGateway(verification, profile.inferenceGatewayBaseUrl, key) : "unverified";
      return { hasSaved3pProfile: configured, keyStatus };
    }
    return { hasSaved3pProfile: Boolean(findConfigured3pProfileId(dir, meta)) };
  } catch {
    return { hasSaved3pProfile: null };
  }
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
  syncCode = false,
}) {
  if (targetMode !== "1p" && targetMode !== "3p") {
    throw new Error(`Unsupported Claude target mode: ${String(targetMode)}`);
  }
  if (!rootDir) {
    throw new Error("Unable to locate Claude-3p configuration directory.");
  }
  if (!skipRelaunch && (typeof app?.relaunch !== "function" || typeof app.quit !== "function")) {
    throw new Error("当前客户端不支持原生重启，已保留原线路。");
  }
  const cfgPath = configFilePath(rootDir);
  const existing = readJsonObjectStrictForMutation(cfgPath);
  const libDir = path.join(rootDir, "configLibrary");
  const metaPath = path.join(libDir, "_meta.json");
  const { value: meta, raw: previousIndex } = readJsonSnapshot(metaPath);
  if ((existing.deploymentMode != null && !["1p", "3p"].includes(existing.deploymentMode)) ||
      (meta.appliedId != null && typeof meta.appliedId !== "string") ||
      (meta.entries != null && !Array.isArray(meta.entries))) {
    throw new Error("无法识别客户端线路配置，已保留原设置。");
  }
  let nextMeta = null;
  if (targetMode === "3p") {
    const profileId = findConfigured3pProfileId(libDir, meta);
    if (!profileId) {
      throw new Error("未检测到已保存的网关配置，请先在 CCA 管理器中配置并确认线路。");
    }
    if (meta.appliedId !== profileId) {
      const entries = Array.isArray(meta.entries) ? meta.entries.slice() : [];
      if (!entries.some((entry) => entry && entry.id === profileId)) {
        entries.push({ id: profileId, name: "CCA" });
      }
      nextMeta = { ...meta, entries, appliedId: profileId };
    }
  } else {
    // Claude Desktop prioritizes `configLibrary/_meta.json` `appliedId` on startup even when
    // `deploymentMode` is "1p"; reset it away from any 3P gateway entry so 1P relaunch sticks.
    if (previousIndex !== null) {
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
        nextMeta = { ...meta };
        if (defaultEntry) {
          nextMeta.appliedId = defaultEntry.id.trim();
        } else {
          delete nextMeta.appliedId;
        }
      }
    }
  }
  const nextIndex = nextMeta && JSON.stringify(nextMeta, null, 2) + "\n";
  if (nextIndex) writeTextAtomic(metaPath, nextIndex);
  try {
    writeJsonAtomic(cfgPath, { ...existing, deploymentMode: targetMode });
  } catch (error) {
    // A locked config must not leave a new active profile behind. Avoid
    // undoing an edit another process made after our own write.
    if (nextIndex && assertNotSymlinkIfExists(metaPath) && fs.readFileSync(metaPath, "utf8") === nextIndex) {
      if (previousIndex === null) fs.unlinkSync(metaPath);
      else writeTextAtomic(metaPath, previousIndex);
    }
    throw error;
  }

  // Bidirectionally sync Claude Desktop Code sessions (`claude-code-sessions/local_*.json`)
  // and sanitize cross-route thinking signatures in `~/.claude/projects/*.jsonl`.
  let codeSync = { synced: 0, sanitized: 0 };
  if (syncCode && firstPartyRootDir && rootDir) {
    codeSync = syncClaudeCodeSessions({
      sourceRoot: targetMode === "3p" ? firstPartyRootDir : rootDir,
      targetRoot: targetMode === "3p" ? rootDir : firstPartyRootDir,
      claudeHome: claudeHome || path.join(os.homedir(), ".claude"),
    });
  }

  const relaunchArgs = buildRelaunchArgs(argv, targetMode);
  if (!skipRelaunch) {
    app.relaunch({ args: relaunchArgs });
    app.quit();
  }
  return {
    targetMode,
    configPath: cfgPath,
    relaunchArgs,
    codeSync,
  };
}

function isTrustedPortalIpcEvent(event) {
  try {
    const frame = event?.senderFrame;
    if (!frame || frame !== event.sender?.mainFrame || typeof frame.url !== "string") return false;
    const { protocol, hostname } = new URL(frame.url);
    return protocol === "app:" || protocol === "file:" ||
      (protocol === "https:" && (hostname === "claude.ai" || hostname.endsWith(".claude.ai")));
  } catch {
    return false;
  }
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

// The pinned plugin handles saved credentials off the main thread.
async function readPluginBalance(helper, reason) {
  return execPinnedBalanceHelper({
    helper, reason, client: "claude", load: require, platform: process.platform,
  });
}

async function balanceRoute(event, rootDir, env) {
  try {
    if (!rootDir || !env.LOCALAPPDATA || !isTrustedPortalIpcEvent(event)) return null;
    const local = path.join(env.LOCALAPPDATA, PRIVACY_STATE.dirName);
    const pref = path.join(local, PRIVACY_STATE.modeFile);
    const guard = await fs.promises.lstat(path.join(local, PRIVACY_STATE.guardFile));
    const settings = await fs.promises.lstat(pref);
    if (!guard.isFile() || guard.size || !settings.isFile() || settings.size > PRIVACY_STATE.maxBytes ||
        isPrivacyPreferenceHidden(await fs.promises.readFile(pref, "utf8"))) return null;
    if (detectModeFromEvent(event, rootDir) === "1p") {
      return ["official", rootDir, settings.mtimeMs, guard.mtimeMs].join("|");
    }
    const dir = path.join(rootDir, "configLibrary");
    if (readJsonObjectSafe(path.join(dir, "_meta.json")).appliedId !== CCA_MANAGED_PROFILE_ID) return null;
    const gateway=read3pProfileById(dir,CCA_MANAGED_PROFILE_ID)?.inferenceGatewayBaseUrl;
    if (__ccaShared.localGatewayUrl(gateway)) return null;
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
  const { app, ipcMain, dialog, shell } = electron;

  const getRootDir = () => options.rootDir || resolve3pConfigRoot(app, env, platform);
  let models;
  const modelOrigin = __ccaShared.modelOrigin(config.modelEndpoint);
  if (platform === "win32" && config.allowModeRelaunch && modelOrigin &&
      typeof __ccaCreateClaudeModels === "function") {
    const profile = () => {
      try {
        const root = getRootDir();
        if (readCurrentClaudeMode(root) !== "3p") return;
        const dir = path.join(root,"configLibrary");
        if (readJsonSnapshot(path.join(dir,"_meta.json")).value.appliedId !== CCA_MANAGED_PROFILE_ID) return;
        const p = read3pProfileById(dir,CCA_MANAGED_PROFILE_ID);
        if (p?.inferenceProvider === "gateway" && __ccaShared.isManagedBase(p.inferenceGatewayBaseUrl, modelOrigin) &&
            p.inferenceCredentialKind === "static" && p.deploymentMode !== "1p") return p;
      } catch {}
    };
    const matchesPrimary = async key => {
      const p = profile();
      if (!p) return false;
      return true === await verifyManagedGateway({
        check: (_,v,sealed) => v === (sealed ? require("node:crypto").createHash("sha256").update(key).digest("hex") : key)
      },p.inferenceGatewayBaseUrl,p.inferenceGatewayApiKey);
    };
    let schema;
    try {
      const file=path.join(__dirname,"managedConfigSchemas.js");
      const stat=fs.lstatSync(file);
      if (stat.isFile() && stat.size<=8388608) schema=fs.readFileSync(file,"utf8");
    } catch { /* No schema-specific capabilities on this host. */ }
    models = __ccaCreateClaudeModels({root:getRootDir,profile,matchesPrimary,storage:electron.safeStorage,
      schema,modelEndpoint:config.modelEndpoint,validationProtocol:config.validationProtocol,brandName:config.brandName});
    globalThis.__ccaClaudeModels = models;
  }
  const get1pRootDir = () => options.firstPartyRootDir || resolve1pConfigRoot(app, env, platform);
  const getClaudeHome = () => options.claudeHome || path.join(os.homedir(), ".claude");
  const routes = __ccaShared.createRouteEvents({
    fs, path, trusted: isTrustedPortalIpcEvent, channel: "cca-claude-portal:route-changed",
    targets: () => {
      const root = getRootDir();
      return root ? [
        [root, name => name === "claude_desktop_config.json" || name === HANDOFF_FILENAME],
        [path.join(root, "configLibrary"), name => name.endsWith(".json")],
      ] : [];
    },
  });

  const websiteUrl = validateHttpsUrl(config.websiteUrl);
  const openLink = async (url) => {
    if (!url || typeof shell?.openExternal !== "function") return { ok: false };
    try {
      await shell.openExternal(url);
      return { ok: true };
    } catch {
      return { ok: false };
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
        syncCode: opts.syncCode === true,
      });
      return { ok: true, ...result };
    } catch {
      // Native filesystem errors may contain private paths or JSON fragments.
      return { ok: false, reason: "switch-failed" };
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
        __ccaShared.registerIpc(ipcMain,channel,handler);
      } catch {
        // Ignore duplicate registration errors in exotic runtimes.
      }
    };

    let balanceRequest = null;
    let lastCredit = null;
    let lastAttempt = -Infinity;
    let lastRoute = null;
    let rejected = false;
    const verification = __ccaShared.createRouteVerifier("claude", config.balanceHelper, require, process.platform);
    const editKey = __ccaShared.createKeyEditor("claude", config.balanceHelper, require, process.platform, verification,
      () => modelOrigin && "messages");
    if (models) safeRegister("cca-claude-portal:groups", (event,input) =>
      models.groups(input, () => isTrustedPortalIpcEvent(event) &&
        event.senderFrame.url.startsWith("app://localhost/") && detectModeFromEvent(event,getRootDir()) === "3p"));
    safeRegister("cca-claude-portal:edit-key", (event, mode, input) => {
      if (!isTrustedPortalIpcEvent(event)) return "unavailable";
      if (mode !== "status" && detectModeFromEvent(event, getRootDir()) !== (mode === "replace" ? "3p" : "1p")) return "changed";
      if (!config.balanceHelper || !config.allowModeRelaunch) return "unavailable";
      return editKey(mode, () => isTrustedPortalIpcEvent(event), async result => {
        balanceRequest = lastCredit = null;
        verification.reset();
        rejected = false;
        lastAttempt = -Infinity;
        routes.notify();
        if (mode === "replace" && result === "replaced" && !(await requestModeSwitch("3p", { confirmed: true })).ok) return "reload";
        return result;
      }, event.sender, input);
    });
    const displayedAccounts = new WeakMap();
    safeRegister("cca-claude-portal:balance", async (event, reason = "auto", ...extra) => {
      const withSchedule = extra.length === 1 && extra[0] === "with-schedule";
      if ((extra.length && !withSchedule) || !__ccaShared.isBalanceReason(reason)) return null;
      if (!config.balanceHelper || !isTrustedPortalIpcEvent(event)) return null;
      const route = await balanceRoute(event, getRootDir(), env);
      if (!route) { lastCredit = null; return null; }
      if (balanceRequest && balanceRequest.route !== route) return null;
      if (lastRoute !== route) {
        lastRoute = route;
        rejected = false;
        lastCredit = null;
        lastAttempt = -Infinity;
      }
      // One clock for every renderer. Failed and concurrent reads must not
      // allow a tab change or reopening the panel to trigger another probe.
      const interval = BALANCE_INTERVALS[reason] ?? BALANCE_INTERVALS.auto;
      if (!balanceRequest && performance.now() - lastAttempt >= interval) {
        lastAttempt = performance.now();
        balanceRequest = {
          route,
          value: Promise.resolve().then(() => (options.readBalance || readPluginBalance)(config.balanceHelper, reason))
            .catch(() => null),
        };
      }
      // Keep the shared result available until a window has rechecked its
      // route and can publish the credit without another asynchronous gap.
      const request = balanceRequest;
      const result = request ? await request.value : undefined;
      const current = await balanceRoute(event, getRootDir(), env);
      if (route !== current) {
        if (request && balanceRequest === request) balanceRequest = null;
        lastCredit = null;
        return null;
      }
      const reply = display => withSchedule
        ? __ccaShared.balanceWithSchedule(display, performance.now() - lastAttempt) : display;
      if (!request || request !== balanceRequest) {
        if (rejected && route === lastRoute) return reply({ keyStatus: "invalid" });
        if (lastCredit?.route !== route) return reply(null);
        displayedAccounts.set(event.sender, lastCredit.identity);
        return reply(lastCredit.display);
      }
      balanceRequest = null;
      rejected = result?.keyStatus === "invalid";
      if (rejected) verification.reset();
      if (rejected) { lastCredit = null; return reply({ keyStatus: "invalid" }); }
      // A failed probe can only reuse a successful read of the same saved
      // configuration. A missing identity means no access, not a network error.
      if (typeof result?.identity === "string" && /^[a-f0-9]{64}$/.test(result.identity)) {
        const { identity, amountCny } = result;
        const amount=__ccaShared.money(result);
        if (amount) {
          lastCredit = { identity, route, display: { ...amount, updatedAt: Date.now() } };
        } else if(amountCny!==null) {
          lastCredit=null;
        }
        if (lastCredit?.identity !== identity || lastCredit.route !== route) {
          lastCredit = null;
          return reply(null);
        }
        displayedAccounts.set(event.sender, identity);
        return reply(lastCredit.display);
      }
      lastCredit = null;
      // Older helpers return only a number. Never forward arbitrary helper properties.
      const amount = typeof result === "number" ? result : result?.amountCny;
      const amountCny = Number.isFinite(amount) && amount >= 0 ? amount : null;
      const usageDisplay = typeof result?.usageDisplay === "string" ? result.usageDisplay.trim() : "";
      const groupName = typeof result?.groupName === "string" ? result.groupName.trim() : "";
      const value = usageDisplay || groupName ? { amountCny, usageDisplay, groupName } : amountCny;
      if (value === null) return reply(null);
      lastCredit = { route, display: value, identity: Symbol() };
      displayedAccounts.set(event.sender, lastCredit.identity);
      return reply(value);
    });
    safeRegister("cca-claude-portal:display", async (event) => {
      const shown = displayedAccounts.get(event?.sender);
      if (!shown) return false;
      const route = await balanceRoute(event, getRootDir(), env);
      return shown === lastCredit?.identity && route === lastCredit.route;
    });

    safeRegister("cca-claude-portal:get-state", async (event, report) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      if (report && typeof report === "object" && report.footerMounted) {
        runtimeTelemetry.footerMounted = true;
      }
      const routeWatched = routes.subscribe(event);
      const rootDir = getRootDir();
      const mode = detectModeFromEvent(event, rootDir);
      const handoff = readPendingHandoff(rootDir);
      const firstPartyRoot = get1pRootDir();
      return {
        brandName: config.brandName,
        badgeIconDataUrl: sanitizeBadgeIcon(config.badgeIconDataUrl),
        themeAccent: sanitizeThemeAccent(config.themeAccent),
        mode,
        routeWatched,
        ...await portalGatewayState(rootDir, mode, verification, config.allowCustomEndpoints),
        hasCodeSessions: Boolean(config.allowModeRelaunch) && (mode === "3p"
          ? hasCodeSessions(rootDir, firstPartyRoot)
          : hasCodeSessions(firstPartyRoot, rootDir)),
        hasPendingHandoff: Boolean(handoff),
        handoffExpiresAt: handoff ? handoff.createdAt + HANDOFF_TTL_MS : null,
        pendingHandoffFrom: handoff ? handoff.fromMode : null,
        allowModeRelaunch: config.allowModeRelaunch,
        modelGroupsEnabled: Boolean(models),
        actions: publicActions,
        hasWebsiteUrl: Boolean(websiteUrl),
        maskedBalance: "****",
        balanceEnabled: Boolean(config.balanceHelper),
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
      const result = await requestModeSwitch(mode, { confirmed, syncCode: confirmed && payload.syncCode === true });
      return result.ok ? { ok: true, targetMode: result.targetMode, codeSync: result.codeSync } : result;
    });

    safeRegister("cca-claude-portal:open-action", async (event, actionId) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      const id = typeof actionId === "string" ? actionId.trim() : "";
      const found = safeActions.find((item) => item.id === id);
      return openLink(found?.url);
    });

    safeRegister("cca-claude-portal:open-website", async (event) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      return openLink(websiteUrl);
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

    const handoffRevision = handoff => handoff &&
      require("node:crypto").createHash("sha256").update(JSON.stringify(handoff)).digest("hex");
    safeRegister("cca-claude-portal:take-handoff", async (event) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      const handoff = readPendingHandoff(getRootDir());
      return { ok: true, handoff, revision: handoffRevision(handoff) };
    });

    safeRegister("cca-claude-portal:clear-handoff", async (event, revision) => {
      if (!isTrustedPortalIpcEvent(event)) {
        return { ok: false, reason: "untrusted-sender" };
      }
      const root = getRootDir();
      if (!revision || revision !== handoffRevision(readPendingHandoff(root))) return { ok: false };
      clearPendingHandoff(root);
      return { ok: !readPendingHandoff(root) };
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
  isTrustedPortalIpcEvent,
  installClaudePortalMain,
};
