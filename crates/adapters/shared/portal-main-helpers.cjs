// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

// Shared pure-JS helpers for Electron main-process portal runtimes (Antigravity,
// Claude Desktop, Codex). Concatenated ahead of each adapter's main.cjs when
// bundled into target app.asar archives, and require()-able directly in Node tests.
// Must remain dependency-free (no require() calls) and must not contain adapter
// sentinel markers.
const __CCA_PORTAL_MAIN_HELPERS__ = (() => {
  const BALANCE_INTERVALS = Object.freeze({
    auto: 300000,
    manual: 5000,
    turn: 15000,
  });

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
    let timer, watching = false, reattach = false;

    function stop() {
      clearTimeout(timer);
      watching = false;
      reattach = false;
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

    function schedule() {
      clearTimeout(timer);
      timer = setTimeout(() => {
        // Also covers a newly created config directory or a replaced profile library.
        if (reattach) start();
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
        for (const [dir, match] of targets()) {
          if (!dir || !path.isAbsolute(dir)) continue;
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
          watcher.on("error", () => { reattach = true; schedule(); });
        }
        watching = watchers.length > 0;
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
    const [exe, digest] = helper;
    return (
      typeof exe === "string" &&
      !/[\r\n\0]/.test(exe) &&
      /^[a-z]:[\\/].+\.exe$/i.test(exe) &&
      typeof digest === "string" &&
      /^[a-f0-9]{64}$/.test(digest)
    );
  }

  function isPrivacyPreferenceHidden(rawText) {
    try {
      return JSON.parse(rawText) !== false;
    } catch {
      return true;
    }
  }

  // Executes a digest-pinned local manager executable with a fixed flag and
  // zero renderer-controlled arguments. Callers inject Node primitives so this
  // helper module stays dependency-free and compatible with VM test sandboxes.
  async function execPinnedBalanceHelper({
    helper,
    flag,
    platform,
    createHash,
    createReadStream,
    execFile,
    checkFile,
  }) {
    if (platform !== "win32" || !validBalanceHelper(helper)) return null;
    const [exe, digest] = helper;
    if (typeof checkFile === "function" && !(await checkFile(exe))) return null;
    const hash = createHash("sha256");
    for await (const chunk of createReadStream(exe)) hash.update(chunk);
    if (hash.digest("hex") !== digest) return null;
    return new Promise((resolve) => {
      execFile(
        exe,
        [flag],
        { windowsHide: true, timeout: 15000, maxBuffer: 1024, encoding: "utf8" },
        (error, stdout) => {
          try {
            resolve(error ? null : JSON.parse(stdout));
          } catch {
            resolve(null);
          }
        },
      );
    });
  }

  return Object.freeze({
    BALANCE_INTERVALS,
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
  });
})();

if (
  typeof __filename === "string" &&
  __filename.endsWith("portal-main-helpers.cjs") &&
  typeof module !== "undefined"
) {
  module.exports = __CCA_PORTAL_MAIN_HELPERS__;
}
