// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

// Shared pure-JS helpers for Electron main-process portal runtimes (Antigravity,
// Claude Desktop, Codex). Concatenated ahead of each adapter's main.cjs when
// bundled into target app.asar archives, and require()-able directly in Node tests.
// Only the isolated worker loads built-ins directly. Do not include adapter
// sentinel markers.
const __CCA_PORTAL_MAIN_HELPERS__ = (() => {
  const BALANCE_INTERVALS = Object.freeze({
    auto: 300000,
    manual: 5000,
    turn: 15000,
  });
  const isAutomaticBalanceReason = reason =>
    ["auto", "startup", "timer", "open", "focus", "switch"].includes(reason);
  const isBalanceReason = reason =>
    reason === "manual" || reason === "turn" || isAutomaticBalanceReason(reason);

  // Older configurations query the balance endpoint directly from Electron.
  // Keep these tags identical to the native helper's plugin-only HTTP headers.
  function balanceHeaders(client, reason) {
    return {
      "x-cca-source": "plugin",
      "x-cca-client": client,
      "x-cca-refresh-reason": isBalanceReason(reason) ? reason : "auto",
    };
  }

  // Measure from the actual attempt, including failures. The renderer may
  // have sent its request before IPC and privacy checks, or joined another
  // window's request. Only send a duration, never a process clock or identity.
  function balanceWithSchedule(display, elapsed) {
    const value = typeof display === "number" ? { amountCny: display } : display;
    const autoRetryMs = Math.max(0, Math.ceil(BALANCE_INTERVALS.auto - Math.max(0, elapsed)));
    return { ...value, autoRetryMs };
  }

  const PRIVACY_STATE = Object.freeze({
    dirName: "CCA-Shared-State",
    guardFile: "privacy-display.guard",
    modeFile: "privacy-mode.json",
    maxBytes: 64,
  });

  // One set of directory watches per portal, shared by its trusted main frames.
  // Editors and the manager replace files atomically. A watch on the old file
  // would stop working after the first replacement. No paths cross IPC.
  function createRouteEvents({ fs, path, targets, trusted, channel, changed, onSubscribe }) {
    const windows = new Map();
    const watchers = [];
    let timer, watching = false, reattach = false, failed = false;
    let sources = [], revision;

    // A directory event can refer to the watch root itself, including its
    // creation before subscribe(). Ignore directory mtime and unrelated files.
    // Only keep local metadata, never read the credentials or send paths.
    function routeRevision() {
      try {
        const state = [];
        const stat = file => fs.statSync(file, { bigint: true, throwIfNoEntry: false });
        for (const [dir, match] of sources) {
          let parent = dir, root = stat(parent);
          while (!root && path.dirname(parent) !== parent) {
            parent = path.dirname(parent);
            root = stat(parent);
          }
          state.push([parent, String(root?.dev), String(root?.ino)]);
          if (parent !== dir || !root) continue;
          for (const file of fs.readdirSync(dir).filter(name => match(name.toLowerCase())).sort()) {
            const info = stat(path.join(dir, file));
            if (info) state.push([file, String(info.ino), String(info.size), String(info.mtimeNs), String(info.ctimeNs)]);
          }
        }
        return JSON.stringify(state);
      } catch { return null; }
    }

    function stop() {
      clearTimeout(timer);
      watching = false;
      reattach = failed = false;
      sources = [];
      revision = null;
      for (const watcher of watchers.splice(0)) watcher.close();
    }

    function notify() {
      if (!windows.size) return;
      const update = changed?.(watching);
      for (const [sender, entry] of windows) {
        try {
          if (!trusted({ sender, senderFrame: entry.frame })) { entry.dispose(); continue; }
          if (update === undefined) sender.send(channel);
          else sender.send(channel, update);
        } catch { entry.dispose(); }
      }
    }

    function schedule(reconcile = false) {
      clearTimeout(timer);
      timer = setTimeout(() => {
        const next = routeRevision();
        if (!failed && next === revision && (next !== null || reconcile)) {
          reattach = false;
          return;
        }
        revision = next;
        // A silent change during registration can also create a profile directory.
        if (reattach || reconcile) start();
        notify();
      }, 120);
      timer.unref?.();
    }

    function start() {
      stop();
      if (!windows.size) return;
      try {
        const dirs = new Map();
        function add(dir, match) {
          if (!dirs.has(dir)) dirs.set(dir, []);
          dirs.get(dir).push(match);
        }
        sources = targets().filter(([dir]) => dir && path.isAbsolute(dir));
        revision = routeRevision();
        for (const [dir, match] of sources) {
          let current = path.resolve(dir);
          if (fs.existsSync(current)) add(current, match);
          // Watch the nearest existing parent for directory creation/removal.
          while (path.dirname(current) !== current) {
            const parent = path.dirname(current);
            if (fs.existsSync(parent)) {
              const child = path.basename(current).toLowerCase();
              add(parent, (name, kind) => {
                if (kind !== "rename" || name !== child) return false;
                reattach = true;
                return true;
              });
              break;
            }
            current = parent;
          }
        }
        for (const [dir, checks] of dirs) {
          const watcher = fs.watch(dir, { persistent: false }, (kind, file) => {
            if (!file) reattach = true;
            if (!file || checks.some(match => match(String(file).toLowerCase(), kind))) schedule();
          });
          watchers.push(watcher);
          watcher.on("error", () => { failed = reattach = true; schedule(); });
        }
        watching = watchers.length > 0;
        // macOS can miss a change made immediately after fs.watch returns.
        // Reconcile once per attachment, then rely solely on native events.
        if (watching && revision !== null) schedule(true);
      } catch {
        // Let the next explicit read try again if watches are unavailable.
        stop();
      }
    }

    function subscribe({ sender, senderFrame }) {
      if (typeof fs.watch !== "function" || typeof sender?.send !== "function" || typeof sender.once !== "function") return false;
      const entry = windows.get(sender);
      if (entry) entry.frame = senderFrame;
      else {
        const dispose = () => {
          sender.removeListener("destroyed", dispose);
          windows.delete(sender);
          if (!windows.size) stop();
        };
        windows.set(sender, { frame: senderFrame, dispose });
        sender.once("destroyed", dispose);
      }
      if (!watching) {
        // A file may have changed while there were no windows, or after a
        // failed watch. Reconcile once when the next window attaches.
        start();
        onSubscribe?.();
      }
      return watching;
    }
    return { subscribe, notify };
  }

  function isTunFakeIpV4(ip) {
    const parts = String(ip || "").split(".").map((n) => Number(n));
    return (
      parts.length === 4 &&
      parts.every((n) => Number.isInteger(n) && n >= 0 && n <= 255) &&
      parts[0] === 198 &&
      (parts[1] === 18 || parts[1] === 19)
    );
  }

  function isPublicIpv4(ip) {
    const parts = String(ip || "").split(".").map((n) => Number(n));
    if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) {
      return false;
    }
    const [a, b, c, d] = parts;
    if (a === 0 || a === 10 || a === 127 || a >= 224) return false;
    if (a === 100 && b >= 64 && b <= 127) return false;
    if (a === 169 && b === 254) return false;
    if (a === 172 && b >= 16 && b <= 31) return false;
    if (a === 192 && (b === 168 || (b === 0 && (c === 0 || c === 2)) || (b === 88 && c === 99))) return false;
    if (a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100))) return false;
    if (a === 203 && b === 0 && c === 113) return false;
    if (a === 168 && b === 63 && c === 129 && d === 16) return false;
    return true;
  }

  // Matches the public global-unicast IPv6 ranges accepted by http-transport:
  // requires 2000::/3 and excludes zone IDs, 2001::/23, 2001:db8::/32, 2002::/16, 3fff::/20.
  function isPublicIpv6(addr) {
    const clean = String(addr || "").replace(/^\[|\]$/g, "").toLowerCase();
    if (!clean || clean.includes("%") || clean === "::" || clean === "::1") return false;
    const [first, second] = clean.split(":");
    const a = Number.parseInt(first || "0", 16);
    const b = Number.parseInt(second || "0", 16);
    if (!Number.isFinite(a) || !Number.isFinite(b)) return false;
    return (
      (a & 0xe000) === 0x2000 &&
      !(a === 0x2001 && (b < 0x200 || b === 0xdb8)) &&
      a !== 0x2002 &&
      !(a === 0x3fff && b < 0x1000)
    );
  }

  function isPublicIp(addr, isIPFn) {
    const clean = String(addr || "").replace(/^\[|\]$/g, "").toLowerCase();
    const family = typeof isIPFn === "function"
      ? isIPFn(clean)
      : (/^\d+\.\d+\.\d+\.\d+$/.test(clean) ? 4 : (clean.includes(":") ? 6 : 0));
    if (family === 4) return isPublicIpv4(clean);
    if (family === 6) return isPublicIpv6(clean);
    return false;
  }

  function validateHttpsUrl(raw, isIPFn) {
    // Antigravity forwards the original gateway string to its language server.
    // Reject control characters before trimming or URL normalization strips them.
    if (typeof raw !== "string" || /[\x00-\x1f\x7f\\]/.test(raw)) return null;
    const trimmed = raw.trim();
    if (!trimmed) return null;
    try {
      const parsed = new URL(trimmed);
      if (parsed.protocol !== "https:" || !parsed.hostname || parsed.username || parsed.password) {
        return null;
      }
      const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, "");
      if (parsed.port === "0" || host.startsWith(".") || host.endsWith(".") || host.includes("..") ||
          host === "localhost" || host.endsWith(".localhost")) return null;
      const isIpHost = typeof isIPFn === "function"
        ? isIPFn(host) !== 0
        : (/^\d+\.\d+\.\d+\.\d+$/.test(host) || host.includes(":"));
      if (isIpHost && !isPublicIp(host, isIPFn)) return null;
      return parsed.toString();
    } catch {
      return null;
    }
  }

  function isSafeHttpsUrl(raw, isIPFn) {
    return validateHttpsUrl(raw, isIPFn) !== null;
  }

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

  function sanitizeWebActions(list, isIPFn, normalizeUrl = false) {
    if (!Array.isArray(list)) return [];
    const out = [];
    const seen = new Set();
    for (const item of list) {
      if (!item || typeof item !== "object") continue;
      const id = typeof item.id === "string" ? item.id.trim() : "";
      const label = typeof item.label === "string" ? item.label.trim() : "";
      const rawUrl = item.url;
      const checked = validateHttpsUrl(rawUrl, isIPFn);
      if (!id || !label || seen.has(id) || !checked) continue;
      seen.add(id);
      out.push({ id, label, url: normalizeUrl ? checked : rawUrl.trim() });
      if (out.length >= 6) break;
    }
    return out;
  }

  function validBalanceHelper(helper) {
    if (!Array.isArray(helper) || helper.length !== 2) return false;
    const [file, digest] = helper;
    return typeof file === "string" && typeof digest === "string" &&
      /^[a-f0-9]{64}$/.test(digest) && /^[a-z]:[\\/]/i.test(file) &&
      !/[\x00-\x1f:"<>|?*]/.test(file.slice(3)) &&
      file.slice(3).split(/[\\/]/).every(part => part && !/[ .]$/.test(part)) &&
      file.split(/[\\/]/).pop() === "portal-" + digest + ".node";
  }

  function isPrivacyPreferenceHidden(rawText) {
    try {
      return JSON.parse(rawText) !== false;
    } catch {
      return true;
    }
  }

  // An explicit key submission travels only as structured worker data.
  // Native code owns the endpoint, credential vault and guarded transaction.
  // Never construct JavaScript from IPC arguments or provider responses.
  function pluginWorker() {
    const { workerData, parentPort } = require("node:worker_threads");
    const { file, digest, request } = workerData;
    const fs = require("node:fs");
    if (!fs.lstatSync(file).isFile() ||
        require("node:crypto").createHash("sha256").update(fs.readFileSync(file)).digest("hex") !== digest) {
      parentPort.postMessage(null);
      return;
    }
    parentPort.postMessage(JSON.parse(require(file).exchange(JSON.stringify(request))));
  }

  function invokePlugin(helper, load, platform, request) {
    if (platform !== "win32" || !validBalanceHelper(helper)) return null;
    const [file, digest] = helper;
    return new Promise(resolve => {
      const { Worker } = load("node:worker_threads");
      const worker = new Worker("(" + pluginWorker.toString() + ")()", {
        eval: true, execArgv: [], workerData: { file, digest, request },
      });
      worker.once("message", resolve);
      worker.once("error", () => resolve(null));
      worker.once("exit", () => resolve(null));
    });
  }

  // Only main-process snapshots supply the effective destination and key.
  // Cache the decision by credential, never by panel, balance or elapsed time.
  function createRouteVerifier(client, helper, load, platform) {
    let current, saving;
    // File watchers can observe the new key before the native commit writes
    // its receipt. Let the commit finish before checking that credential.
    async function trackSave(operation) {
      saving = operation;
      try { return await operation; }
      finally { if (saving === operation) saving = undefined; }
    }
    function reset() { current = undefined; }
    async function check(gateway, key, fingerprintOnly = false) {
      if (platform !== "win32" || !validBalanceHelper(helper) ||
          typeof key !== "string" || !key || key.length > 16384 ||
          typeof gateway !== "string" || !gateway.startsWith("https://")) return "unverified";
      try {
        if (saving) await saving;
        const id = load("node:crypto").createHash("sha256").update(gateway).update(fingerprintOnly ? "\u0001" : "\0").update(key).digest("hex");
        if (current?.id === id) return current.pending;
        const entry = { id };
        current = entry;
        entry.pending = Promise.resolve(invokePlugin(helper, load, platform, {
          portalClient: client, action: "verification", route: fingerprintOnly ? { gateway, fingerprint: key } : { gateway, key },
        })).then(result => {
          if (entry !== current) return "unverified";
          if (result === "valid" || result === "verified") return "valid";
          if (result === "invalid") return "invalid";
          reset();
          return "unverified";
        });
        return await entry.pending;
      } catch { reset(); return "unverified"; }
    }
    return { check, reset, trackSave };
  }

  // Keep the native revision in the main process, scoped to the trusted window.
  // The panel receives only a short-lived ticket. It cannot choose an endpoint.
  function createKeyEditor(client, helper, load, platform, verification) {
    const editors = new WeakMap();
    let pending = false;
    return async function edit(mode, trusted, apply, owner, input) {
      if (pending || !owner || !trusted() || !["setup", "standby", "replace"].includes(mode) ||
          !["codex", "claude", "antigravity"].includes(client)) return "unavailable";
      pending = true;
      try {
        const request = { portalClient: client, action: mode };
        if (input == null) {
          editors.delete(owner);
          const info = await invokePlugin(helper, load, platform, request);
          if (info === "changed") return info;
          if (!trusted() || typeof info?.revision !== "string" || !/^[a-f0-9]{64}$/.test(info.revision)) return "unavailable";
          const ticket = load("node:crypto").randomUUID();
          editors.set(owner, { mode, ticket, revision: info.revision, opened: Date.now() });
          return { ticket };
        }
        const editor = editors.get(owner);
        if (!editor || editor.mode !== mode || editor.ticket !== input.ticket ||
            Date.now() - editor.opened > 300000) return "changed";
        if (typeof input.key !== "string" || !/^[!-~]{1,2048}$/.test(input.key)) return "invalid";
        request.submission = { key: input.key, revision: editor.revision };
        const operation = invokePlugin(helper, load, platform, request);
        const result = await (verification ? verification.trackSave(operation) : operation);
        if (result === "invalid" || result === "denied" || result === "unverified") return result;
        editors.delete(owner);
        if (result === "changed") return result;
        if (result !== "reload" && result !== (mode === "setup" ? "saved" : "replaced")) return "unavailable";
        if (!trusted()) return "reload";
        try { return await apply(result); } catch { return "reload"; }
      } catch { return "unavailable"; }
      finally { pending = false; }
    };
  }

  async function execPinnedBalanceHelper({ helper, load, client, reason = "auto", platform }) {
    if (!isBalanceReason(reason) || !["codex", "claude", "antigravity"].includes(client)) return null;
    return invokePlugin(helper, load, platform, { portalClient: client, action: "balance", reason });
  }

  return Object.freeze({
    BALANCE_INTERVALS,
    isAutomaticBalanceReason,
    isBalanceReason,
    balanceHeaders,
    balanceWithSchedule,
    createRouteEvents,
    PRIVACY_STATE,
    isTunFakeIpV4,
    isPublicIpv4,
    isPublicIpv6,
    isPublicIp,
    validateHttpsUrl,
    isSafeHttpsUrl,
    sanitizeBadgeIcon,
    sanitizeThemeAccent,
    sanitizeWebActions,
    validBalanceHelper,
    isPrivacyPreferenceHidden,
    execPinnedBalanceHelper,
    createKeyEditor,
    createRouteVerifier,
  });
})();

if (
  typeof __filename === "string" &&
  __filename.endsWith("portal-main-helpers.cjs") &&
  typeof module !== "undefined"
) {
  module.exports = __CCA_PORTAL_MAIN_HELPERS__;
}
