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
    let sources = [], revision, routeFailures = 0;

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
      timer = undefined;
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
      if (failed && routeFailures && timer) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        const next = routeRevision();
        if (failed) {
          const changed = revision !== next;
          routeFailures = Math.min(8,routeFailures + 1);
          start();
          if (changed || routeFailures===1) notify();
          return;
        }
        if (!failed && next === revision && (next !== null || reconcile)) {
          reattach = false;
          return;
        }
        routeFailures = 0;
        revision = next;
        // A silent change during registration can also create a profile directory.
        if (reattach || reconcile) start();
        notify();
      }, failed ? Math.min(30000, 250 * 2**routeFailures) : 120);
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
          watcher.on("error", () => {
            if (!watchers.includes(watcher) || failed) return;
            failed = reattach = true;
            clearTimeout(timer);
            timer = undefined;
            schedule();
          });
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

  // Match endpoint-policy *before* WHATWG canonicalizes short, numeric and
  // mapped IP forms. An omitted port and an explicit :80 are equivalent.
  function localGatewayUrl(raw) {
    if (typeof raw !== "string") return null;
    const value = raw.trim();
    const match = /^http:\/\/(localhost|127\.0\.0\.1|\[::1\])(?::([0-9]+))?(?:\/[^?#\\\x00-\x20\x7f]*)?$/i.exec(value);
    if (!match || (match[2] && !(+match[2] >= 1 && +match[2] <= 65535))) return null;
    try { return new URL(value).href; } catch { return null; }
  }

  function modelOrigin(endpoint) {
    const value = validateHttpsUrl(endpoint);
    if (!value) return null;
    const url = new URL(value);
    if (!url.hostname.includes(".") || url.hostname.endsWith(".local") ||
        url.href.includes("?") || url.href.includes("#") ||
        !/^\/v1\/models\/?$/.test(url.pathname)) return null;
    return url.origin;
  }

  function isManagedBase(raw, origin) {
    if (!origin || !validateHttpsUrl(raw)) return false;
    const base = new URL(raw);
    return base.origin === origin && !base.href.includes("?") && !base.href.includes("#") &&
      /^\/(?:v1\/?)?$/.test(base.pathname);
  }

  // Match http-transport after de-duplication. Never dial the benchmark
  // AAAA, and never use its presence to hide a third DNS destination.
  function gatewayAnswers(answers, isIP) {
    if (!Array.isArray(answers) || answers.length < 2) return answers;
    const unique = new Map();
    for (const row of answers) {
      if (!row || typeof row.address !== "string" || ![4,6].includes(row.family) ||
          row.family !== isIP(row.address) || row.address.includes("%")) return answers;
      const value = row.family === 4 ? row.address : new URL("https://[" + row.address + "]").hostname;
      unique.set(value, row);
      if (unique.size > 2) return answers;
    }
    const pair = [...unique.values()];
    const a = pair.find(row => row.family === 4 && isTunFakeIpV4(row.address));
    const aaaa = pair.find(row => row.family === 6 && /^2001:0*2:(?::|0{1,4}:)/i.test(row.address));
    if (!a || !aaaa) return answers;
    const index = answers.indexOf(a);
    return answers.slice(index,index+1);
  }

  function pinnedLookup(load, local, allowTun, host, opts, done) {
    const {isIP} = load("node:net");
    load("node:dns").lookup(host,{all:true},(error, answers)=>{
      if (allowTun && !local) answers = gatewayAnswers(answers,isIP);
      const valid = row => row && isIP(row.address) === row.family && (local
        ? row.address === "127.0.0.1" || row.address === "::1"
        : isPublicIp(row.address, isIP) || (allowTun && row.family===4 && isTunFakeIpV4(row.address)));
      if (local && Array.isArray(answers)) {
        answers = answers.filter(row => !/^fe80::1(?:%[a-z0-9]+)?$/i.test(row.address));
      }
      if (error || !Array.isArray(answers) || !answers.length || !answers.every(valid)) return done(Error("address"));
      const selected = opts?.family ? answers.filter(row=>row.family===opts.family) : answers;
      if (!selected.length) return done(Error("address"));
      if (opts?.all) done(null, selected);
      else done(null, selected[0].address, selected[0].family);
    });
  }

  // Desktop TUN proxies can answer with 198.18.0.0/15. Only opt in for DNS
  // on validated HTTPS gateways. Literal addresses still go through URL
  // validation and TLS always verifies the original host.
  function gatewayLookup(load) {
    return pinnedLookup.bind(null,load,false,true);
  }

  async function decodedJson(stream, limit) {
    const chunks = [];
    let size = 0;
    for await (const bytes of stream) {
      size += bytes.byteLength;
      if (size > limit) throw Error("discovery");
      chunks.push(bytes);
    }
    const Decoder=typeof TextDecoder==="function" ? TextDecoder : require("node:util").TextDecoder;
    return JSON.parse(new Decoder("utf-8",{fatal:true,ignoreBOM:true}).decode(Buffer.concat(chunks,size)));
  }

  // A permission error is not proof that a key is invalid. Only a small
  // structured 401 response can establish that. Never echo server text.
  class DirectoryRejection extends Error {}
  async function directoryRejection(code,stream) {
    if (code===403) return new DirectoryRejection("无访问权限");
    try {
      if (stream && (await decodedJson(stream,65536))?.error?.code==="invalid_api_key" &&
          stream.complete!==false) return new DirectoryRejection("密钥无效");
    } catch { /* Preserve the HTTP authentication result. */ }
    return new DirectoryRejection("认证失败");
  }

  // Native transport owns the socket. Never delegate the credential to the
  // system proxy or a redirect policy supplied by the renderer.
  async function pinnedJsonRequest(load, endpoint, options, redirects=0) {
    const {headers,signal,allowLocal=false,statuses,lookup,legacyBalance=false}=options;
    const local = allowLocal && localGatewayUrl(String(endpoint));
    if (!local && !validateHttpsUrl(String(endpoint),load("node:net").isIP)) throw Error("address");
    const url = new URL(endpoint);
    const req = load(local ? "node:http" : "node:https");
    const response = await new Promise((resolve,reject) => {
      const settings={method:"GET", headers, agent:false, signal,
        lookup:lookup || pinnedLookup.bind(null,load,!!local,false),
        ...(!local && {rejectUnauthorized:true})};
      const call=statuses ? req.get(url,settings,resolve) : req.request(endpoint,settings,resolve);
      call.on("error",reject);
      if (!statuses) call.end();
    });
    const limit = statuses || legacyBalance ? 65536 : 1048576;
    try {
      const {statusCode:code} = response;
      const mime=String(response.headers["content-type"]??"").split(";",1)[0].trim().toLowerCase();
      const jsonMime=/^application\/(?:json|[a-z0-9.+-]+\+json)$/.test(mime);
      if (statuses && (!statuses.includes(code) || !jsonMime || Number(response.headers["content-length"])>limit)) return {code};
      if (legacyBalance && mime && !jsonMime) throw Error("invalid_content_type");
      if (code >= 300 && code < 400) {
        const next = response.headers.location;
        if (!local || redirects>=3 || ![307,308].includes(code) || !next ||
            (!localGatewayUrl(next) && !/^\/(?![\\/])/.test(next))) throw Error("redirect");
        const target = new URL(next,url);
        if (target.origin !== url.origin || !localGatewayUrl(target.href)) throw Error("redirect");
        return pinnedJsonRequest(load,target.href,options,redirects+1);
      }
      if (!statuses) {
        if (legacyBalance && code!==200) throw Error("http_"+code);
        if (options.modelDirectory && (code===401 || code===403)) {
          const plain=(response.headers["content-encoding"] || "identity").toLowerCase()==="identity";
          throw await directoryRejection(code,jsonMime && plain ? response : null);
        }
        if (code===401 || code===403) throw Error("denied");
        if (code!==200 || Number(response.headers["content-length"])>limit) throw Error("discovery");
      }
      const parse = async stream=>{
        const data=await decodedJson(stream,limit);
        if (response.complete===false) throw Error("incomplete");
        return statuses ? {code,data} : data;
      };
      const encoding = (response.headers["content-encoding"] || "identity").toLowerCase();
      if (encoding === "identity") return await parse(response);
      const zlib = load("node:zlib");
      const decoder = encoding==="gzip" ? zlib.createGunzip() : encoding==="br" ? zlib.createBrotliDecompress()
        : encoding==="deflate" ? zlib.createInflate() : null;
      if (!decoder) throw Error("discovery");
      response.once("error", error=>decoder.destroy(error));
      return await parse(response.pipe(decoder));
    } finally { response.destroy(); }
  }

  function registerIpc(ipcMain,channel,handler) {
    ipcMain.removeHandler?.(channel);
    ipcMain.handle(channel,handler);
  }

  function replaceFile(fs,source,destination) {
    for (let attempt=0;;attempt++) {
      try { return fs.renameSync(source,destination); }
      catch (error) {
        if (process.platform!=="win32" || attempt>=4 ||
            !["EBUSY","EPERM","EACCES"].includes(error.code)) throw error;
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,3 * 2**attempt);
      }
    }
  }

  function money(value) {
    if (value?.currency==="USD" && Number.isFinite(value.amount)) return {amount:value.amount,currency:"USD"};
    const amount=typeof value==="number" ? value : value?.amountCny;
    return Number.isFinite(amount) ? {amountCny:amount} : null;
  }

  function amountText(value) {
    const valid=money(value);
    if (!valid) return null;
    const usd = valid.currency === "USD";
    const amount = usd ? valid.amount : valid.amountCny;
    return (amount < 0 ? "-" : "") + (usd ? "$" : "¥") + Math.abs(amount).toFixed(2);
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
      let done=false;
      const finish=value=>{
        if (done) return;
        done=true;
        if (timer) clearTimeout(timer);
        try { Promise.resolve(worker.terminate?.()).catch(()=>{}); } catch {}
        resolve(value);
      };
      // A lost reply is not proof a native commit failed. Never retry it.
      const timer=typeof setTimeout==="function" ? setTimeout(()=>finish(null),45000) : null;
      timer?.unref?.();
      worker.once("message",finish);
      worker.once("error",()=>finish(null));
      worker.once("exit",()=>finish(null));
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

  // Run once before the host reads the gateway. This path performs local
  // work only. Key validation and model discovery stay on the worker.
  function resumePending(client, helper, load, platform, onResumed) {
    if (platform !== "win32" || !validBalanceHelper(helper)) return false;
    const [file, digest] = helper;
    try {
      const fs = load("node:fs");
      if (!fs.lstatSync(file).isFile() ||
          load("node:crypto").createHash("sha256").update(fs.readFileSync(file)).digest("hex") !== digest) return false;
      const result = JSON.parse(load(file).exchange(JSON.stringify({portalClient: client, action:"resume"})));
      if (result==="replaced" || result==="reload") onResumed?.(result);
      return ["deferred", "changed", "conflict", "invalid-model"].includes(result);
    } catch { return false; }
  }

  // Keep the native revision in the main process, scoped to the trusted window.
  // The panel receives a short-lived ticket and model names, never an endpoint or saved key.
  function createKeyEditor(client, helper, load, platform, verification, modelProtocol, onResumed) {
    const editors = new WeakMap();
    let staged = resumePending(client, helper, load, platform, onResumed);
    let pending = false;
    return async function edit(mode, trusted, apply, owner, input) {
      if (input?.op === "status") return Boolean(owner && trusted() && staged);
      if (pending || !owner || !trusted() || !["setup", "standby", "replace"].includes(mode) ||
          !["codex", "claude", "antigravity"].includes(client)) return "unavailable";
      pending = true;
      try {
        const request = { portalClient: client, action: mode };
        const review = input?.op === "review";
        if (input == null || review) {
          editors.delete(owner);
          if (review) request.reason = "review";
          const info = await invokePlugin(helper, load, platform, request);
          if (info === "changed" || info === "conflict") return info;
          if (!trusted() || typeof info?.revision !== "string" || !/^[a-f0-9]{64}$/.test(info.revision)) return "unavailable";
          const ticket = load("node:crypto").randomUUID();
          const fields = client === "claude" ? ["model","sonnet","opus","haiku","subagent"] : ["model"];
          const models = typeof info.models?.model === "string"
            ? Object.fromEntries(fields.map(k => [k, typeof info.models[k] === "string" ? info.models[k] : ""])) : null;
          editors.set(owner, { mode, ticket, revision: info.revision, opened: Date.now(), models, fields, review, picker: info.picker === true });
          if (review) return {ticket, current:info.current, next:info.next, keyChanged:!!info.keyChanged, changed:!!info.changed};
          return {ticket, ...(models ? {models} : {}), ...(info.picker === true ? {picker:true} : {})};
        }
        const editor = editors.get(owner);
        if (!editor || editor.mode !== mode || editor.ticket !== input.ticket ||
            Date.now() - editor.opened > 300000) return "changed";
        const models = input.models;
        if (input.op === "models") {
          if (!editor.picker || editor.review || !editor.models || typeof input.key !== "string" ||
              (input.key && !/^[!-~]{1,2048}$/.test(input.key))) return "invalid";
          const result = await invokePlugin(helper, load, platform, {...request,operation:"models",
            submission:{revision:editor.revision,key:input.key}});
          if (!trusted() || editors.get(owner) !== editor) return "changed";
          if (!Array.isArray(result?.available)) return result || "unavailable";
          const protocol = modelProtocol?.();
          return protocol ? result.available.filter(id => chatModel(id, protocol)) : result.available;
        }
        if (editor.review) {
          if (!["apply","discard"].includes(input.op) || (input.op==="apply" && mode!=="replace")) return "changed";
          request.operation = input.op;
          request.submission = { revision: editor.revision, key:"" };
        } else {
          if (input.op != null) return "invalid";
          if (models != null && (!editor.models || !models.model ||
              Object.keys(models).some(k => !editor.fields.includes(k)) ||
              editor.fields.some(k => typeof models[k] !== "string" ||
                !/^[a-zA-Z0-9._:/+@\[\]-]{0,256}$/.test(models[k]) || models[k].startsWith("sk-")))) return "invalid-model";
          const reuse = mode !== "setup" && !editor.requireKey && input.key === "" && models &&
            editor.fields.some(k => models[k] !== editor.models[k]);
          if (!reuse && (typeof input.key !== "string" || !/^[!-~]{1,2048}$/.test(input.key))) return "invalid";
          request.submission = { key: input.key, revision: editor.revision };
          if (input.keep === true && models == null) request.submission.keep = true;
          if (models) request.submission.models = Object.fromEntries(editor.fields.map(k => [k,models[k] || null]));
        }
        const operation = invokePlugin(helper, load, platform, request);
        const result = await (verification ? verification.trackSave(operation) : operation);
        if (["invalid","denied","unverified","invalid-model","privacy-blocked","not-listed"].includes(result)) {
          if (request.submission?.key) editor.requireKey=true;
          return result;
        }
        editors.delete(owner);
        if (result === "deferred") { staged = true; return result; }
        if (result === "discarded") { staged = false; return result; }
        if (result === "changed") return result;
        if (result !== "reload" && result !== (mode === "setup" ? "saved" : "replaced")) return "unavailable";
        staged = false;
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

  // An app-server acknowledgement is local. Only the digest of the effective
  // route, model and credential may leave the host process for this check.
  async function confirmCodexRoute(helper,load,platform,gateway,model,key) {
    const fingerprint=load("node:crypto").createHash("sha256")
      .update([gateway.replace(/\/+$/,""),model,key].join("\0")).digest("hex");
    return true === await invokePlugin(helper,load,platform,{
      portalClient:"codex",action:"acknowledge",route:{gateway,fingerprint},
    });
  }

  const extraKeyLimit = 5;
  const validModelKey = key => typeof key === "string" && /^[!-~]{1,2048}$/.test(key);
  const effortLevels = Object.freeze(["none","minimal","low","medium","high","xhigh","max"]);
  // Directory levels are normalized in increasing order. Apply the same
  // clamp at handoff and on the following turn, including sparse menus.
  function compatibleEffort(allowed, requested) {
    if (!allowed?.length || allowed.includes(requested)) return requested;
    const rank = effortLevels.indexOf(requested ?? "medium");
    return allowed.filter(level=>effortLevels.indexOf(level)<=rank).at(-1) ?? allowed[0];
  }
  const modelWindow = (...caps) => caps.filter(n=>Number.isSafeInteger(n) && n>0).sort((a,b)=>a-b)[0];
  // Margin for a plugin-initiated handoff, not a native auto-compact threshold.
  const fitsTargetWindow = (used,limit) => Number.isSafeInteger(used) && used>0 &&
    Number.isSafeInteger(limit) && used<=limit*0.9;

  // Labels are only for presentation. Keep the original ID for routing.
  function modelDisplayName(base,level) {
    const title=word=>word[0].toUpperCase()+word.slice(1);
    const open=/^(gpt|gemini)-(\d+(?:\.\d+)?)(-[a-z0-9-]+)?$/.exec(base);
    const claude=/^claude-(fable|opus|sonnet|haiku)-(\d+)(?:[.-](\d+))?(-[a-z0-9-]+)?$/.exec(base);
    let name;
    if (open) name=(open[1]==='gpt'?'GPT-':'Gemini ')+open[2]+
      (open[3]||'').split('-').slice(1).map(part=>' '+title(part)).join('');
    else if (claude) name='Claude '+title(claude[1])+' '+claude[2]+(claude[3]?'.'+claude[3]:'')+
      (claude[4]||'').split('-').slice(1).map(part=>' '+title(part)).join('');
    else return base;
    return level ? name+' ('+(level==='xhigh'?'XHigh':title(level))+')' : name;
  }

  function chatModel(id, protocol) {
    return typeof id === "string" && id.length <= 120 &&
      /^(?:gpt-\d|claude-(?:fable|opus|sonnet|haiku|\d)|gemini-\d)[a-z0-9]*(?:[.-][a-z0-9]+)*$/.test(id) &&
      !/(?:^|[-.])(?:image|audio|tts|realtime|embedding|moderation|review|vision-only|video|transcribe|live|search-preview)(?:$|[-.])/.test(id) &&
      (protocol !== "genai" || id.startsWith("gemini-"));
  }

  // Only the compiled endpoint chooses authentication. The desktop wire
  // protocol filters model names but must never change how a key is sent.
  function validationHeaders(declared, token) {
    switch (declared) {
      case undefined:
      case "openai": return { Authorization: "Bearer " + token };
      case "anthropic": return { "x-api-key": token, "anthropic-version": "2023-06-01" };
      case "anthropic-bearer": return { Authorization: "Bearer " + token, "anthropic-version": "2023-06-01" };
      case "gemini": return { "x-goog-api-key": token };
      default: return null;
    }
  }

  function validationRows(body, declared, limit = Infinity) {
    if (declared !== "gemini") return body?.data;
    if (!Array.isArray(body?.models) || body.models.length > limit) return null;
    return body.models.map(row => ({
      id: typeof row?.name === "string" ? row.name.replace(/^models\//,"") : undefined,
      input_token_limit: row?.inputTokenLimit,
      output_token_limit: row?.outputTokenLimit,
    }));
  }

  // Bound the decoded stream as well as Content-Length (chunking, gzip).
  async function fetchModelRows(request, token, protocol, endpoint, load, declared) {
    const headers = validationHeaders(declared,token);
    if (!headers) throw Error("discovery");
    const options = {
      headers, redirect: "error",
      // AGY has to materialize the entire native menu before the LS starts.
      // Each group gets its own deadline, all groups load concurrently.
      signal: AbortSignal.timeout(protocol==="openai" || protocol==="genai" ? 16000 : 8000),
    };
    let body;
    if (!request) {
      if (modelOrigin(endpoint)) options.lookup=gatewayLookup(load);
      body = await pinnedJsonRequest(load,endpoint,{...options,modelDirectory:true});
    } else {
      const response = await request(endpoint,options);
      if (response.status===401 || response.status===403) {
        const json=/^application\/(?:json|[a-z0-9.+-]+\+json)(?:\s*;|$)/i.test(response.headers?.get("content-type") || "");
        if (response.status===403 || !json) await response.body?.cancel();
        throw await directoryRejection(response.status,json ? response.body : null);
      }
      const maxBytes = 1048576;
      if (!response.ok || Number(response.headers?.get("content-length")) > maxBytes) {
        await response.body?.cancel();
        throw Error("discovery");
      }
      body = await decodedJson(response.body,maxBytes);
    }
    const data = validationRows(body,declared,2048);
    if (!Array.isArray(data) || data.length > 2048) throw Error("discovery");
    return modelRows(data, token, protocol);
  }

  function modelRows(rows, token, protocol) {
    const size = (value, min=1) => Number.isSafeInteger(value) && value >= min && value <= 2000000 ? value : undefined;
    const models = new Map(), lines = new Map();
    for (const raw of rows) {
      const id = raw?.id;
      if (!chatModel(id,protocol) || id.includes(token) || models.has(id)) continue;
      const efforts = (raw.supports_thinking===false ? ["none"] : effortLevels)
        .filter(level => Array.isArray(raw.reasoning_efforts) && raw.reasoning_efforts.includes(level));
      const row = {id,efforts,
        ...(raw.reasoning_efforts!=null && {declaredEfforts:true}),
        context:size(raw.context_window ?? raw.context_length ?? raw.input_token_limit,4096),
        output:size(raw.max_output_tokens ?? raw.output_token_limit),
        budget:size(raw.thinking_budget), thinking:typeof raw.supports_thinking === "boolean" ? raw.supports_thinking : undefined,
      };
      models.set(id,row);
      const m = /^(gpt|gemini|claude-(?:opus|sonnet|fable|haiku))-(\d{1,4})(?:[.-](\d{1,4}))?(-.*)?$/.exec(id);
      if (!m) continue;
      const line = m[1]+(m[4] || "");
      if (!lines.has(line)) lines.set(line,[]);
      lines.get(line).push({row,version:Number(m[2])*10000+Number(m[3] || 0)});
    }
    // Find the nearest explicit value for each field separately. A model
    // with only effort metadata must not mask a known window on another row.
    for (const entries of lines.values()) {
      const windows = entries.filter(e=>e.row.context);
      const levels = entries.filter(e=>e.row.efforts.length);
      for (const {row,version} of entries) {
        const distance = e => Math.abs(e.version-version);
        const nearest = known => known.reduce((best,e)=> !best || distance(e)<distance(best) ||
          (distance(e)===distance(best) && e.version<best.version) ? e : best,null)?.row;
        row.context ??= nearest(windows)?.context;
        if (!row.efforts.length && !row.declaredEfforts && row.thinking!==false)
          row.efforts = nearest(levels)?.efforts ?? [];
      }
    }
    return [...models.values()];
  }

  function createModelDiscovery(loadModule, request, endpoint, declared) {
    const cache = new Map();
    const origin = modelOrigin(endpoint);
    return function discover(baseUrl, token, protocol) {
      if (!isManagedBase(baseUrl, origin) ||
          !validModelKey(token) ||
          !["responses","openai","genai","messages"].includes(protocol)) return Promise.resolve([]);
      const id = loadModule("node:crypto").createHash("sha256").update(JSON.stringify([baseUrl,protocol,token])).digest("hex");
      const previous = cache.get(id);
      if (previous && Date.now() < previous.expires) return previous.promise;
      const entry = { id, expires: Date.now() + 300000 };
      entry.promise = fetchModelRows(request,token,protocol,endpoint,loadModule,declared).catch(error =>
        Object.assign([],{reason:error instanceof DirectoryRejection ? error.message : "暂不可用"})).then(rows => {
        if (!rows.length) {
          entry.expires = Date.now() + 15000;
          if (!rows.reason) Object.defineProperty(rows,"reason",{value:"没有兼容模型"});
        }
        return rows;
      });
      cache.delete(id);
      if (cache.size >= 12) cache.delete(cache.keys().next().value);
      cache.set(id,entry);
      return entry.promise;
    };
  }

  // Keep ownership of overlapping IDs during an outage. The last successful
  // directory is an exclusion list only, never a source of usable models.
  function mergeModelGroups(keys, groups, known=[]) {
    const complete = groups.every(rows=>rows.length>0);
    const routes = new Map();
    const reserved = new Set();
    groups.forEach((rows,index)=>{
      if (!rows.length) {
        for (const id of known[index] || []) reserved.add(id);
        return;
      }
      known[index] = rows.map(row=>row.id);
      for (const row of rows) if (!reserved.has(row.id) && !routes.has(row.id))
        routes.set(row.id,{...row,key:keys[index],index});
    });
    return {routes, complete, reserved};
  }

  // Presentation only. Compute a tier from the visible catalog after
  // protocol filtering and credential resolution. Never sort the route map.
  const productLines = new Map();
  function productIndex(client) {
    if (productLines.has(client)) return productLines.get(client);
    const vendors={
      codex:["gpt","claude","gemini"],claude:["claude","gpt","gemini"],
      antigravity:["gemini","claude","gpt"],
    }[client];
    const series={claude:["fable","opus","sonnet","haiku"],
      gpt:["astra","sol","terra","luna","codex","pro","mini","nano"],
      gemini:["neon","carbon","helium","hydrogen","pro","flash","flash-lite"]};
    const ranks=new Map(vendors.map((vendor,i)=>[vendor,{
      vendor:i,lines:new Map(series[vendor].map((line,rank)=>[line,rank])),
    }]));
    const natural=new Intl.Collator("en",{numeric:true,sensitivity:"base"});
    const index={ranks,natural};
    productLines.set(client,index);
    return index;
  }
  function modelSections(rows,client) {
    const {ranks,natural}=productIndex(client);
    const entries=rows.map((row,index)=>{
      const raw=String(row.id || "").toLowerCase();
      const bare=raw.replace(/\[1m\]$/,"");
      const id=bare.replace(/-(?:low|medium|high|xhigh|max)$/,"");
      const name=id.replace(/-20\d\d-?\d\d-?\d\d$/,"");
      const date=id.slice(name.length).replaceAll("-","");
      const match=/^(?:claude-(fable|opus|sonnet|haiku)-|(gpt|gemini)-)(\d+(?:[.-]\d+)*)(?:-(.+))?$/.exec(name);
      if (!match) return {row,index,vendor:ranks.size,old:true};
      const brand=match[1]?"claude":match[2], line=match[1] || match[4] || "";
      const {vendor,lines}=ranks.get(brand);
      return {row,index,vendor,brand,line,name,date,
        rank:lines.get(line) ?? lines.size,version:match[3].split(/[.-]/).map(Number),
        variant:bare!==raw || !!(match[1] && match[4]),old:row.disabled || row.section==="deprecated"};
    });
    entries.sort((a,b)=>{
      if (a.vendor!==b.vendor) return a.vendor-b.vendor;
      if (!a.brand) return a.index-b.index;
      if (a.brand==="claude" && a.rank!==b.rank) return a.rank-b.rank;
      for (let i=0;i<Math.max(a.version.length,b.version.length);i++) {
        const n=(b.version[i]||0)-(a.version[i]||0);
        if (n) return n;
      }
      return a.rank-b.rank || natural.compare(a.line,b.line) ||
        Number(!!a.date)-Number(!!b.date) || Number(a.variant)-Number(b.variant) ||
        Number(b.date)-Number(a.date) || a.index-b.index;
    });
    const latest=[],history=[],seen=new Map();
    const generations=new Map();
    for (const entry of entries) {
      const {brand,line,row,old,name,date,variant}=entry;
      const key=brand+"-"+line;
      // A discontinued GPT or Gemini line should not become "new" merely
      // because it is the only model left in that line. Claude series use
      // independent major versions (for example Fable and Haiku).
      if (!old && brand!=="claude") {
        if (!generations.has(brand)) generations.set(brand,entry.version[0]);
        if (entry.version[0]!==generations.get(brand)) {history.push(row);continue;}
      }
      // Variants of the same release stay together. Dated duplicates and
      // alternate context windows cannot displace the canonical entry.
      if (!old && !seen.has(key)) seen.set(key,entry);
      const first=seen.get(key);
      if (!old && first.name===name && first.date===date && first.variant===variant) latest.push(row);
      else history.push(row);
    }
    return {latest,history};
  }

  function orderedModels(rows,client) {
    const {latest,history}=modelSections(rows,client);
    return latest.concat(history);
  }

  function groupLabel(rows, i) {
    const names = [...new Set(rows.map(row=>row.id.split("-")[0]))];
    return "分组 "+(i+1)+" · "+(names.join("/") || rows.reason || "暂不可用");
  }

  // Optional host APIs may be lazy getters, even on the same app version.
  // Test the complete operation before publishing it to another process.
  function supportsMethods(target, names) {
    try { return names.every(name=>typeof target?.[name]==="function"); }
    catch { return false; }
  }

  // On Windows, newer Codex ships its own user-scoped protection API
  // instead of Electron's synchronous safeStorage. No plaintext fallback.
  function modelStorage(load, client, electron) {
    try {
      const safe = electron.safeStorage;
      if (supportsMethods(safe,["isEncryptionAvailable","encryptString","decryptString"]) &&
          safe.isEncryptionAvailable() === true && safe.getSelectedStorageBackend?.() !== "basic_text") return safe;
    } catch { /* A split Windows build can still have the native binding. */ }
    if (client==="codex" && process.platform==="win32" && process.resourcesPath) {
      const native = load(load("node:path").join(process.resourcesPath,"native","windows-account.node"));
      if (supportsMethods(native,["protectUserData","unprotectUserData"])) return {
        encryptString: text=>native.protectUserData(Buffer.from(text,"utf8")),
        decryptString: async bytes=>(await native.unprotectUserData(bytes)).toString("utf8"),
      };
    }
    throw Error("storage");
  }

  // Electron main only. Bind the encrypted group file to this client and
  // primary credential. Renderer IPC receives labels and IDs, never routes.
  function createModelRouter(load, client, electron, request, destination, brandName, adaptModels) {
    const endpoint = typeof destination === "string" ? destination : destination?.url;
    const discover = createModelDiscovery(load, request, endpoint, destination?.validationProtocol);
    const digest = value => load("node:crypto").createHash("sha256").update(value).digest("hex");
    const valid = validModelKey;
    const owner = route => digest(JSON.stringify([client,route.protocol,route.baseUrl,route.token]));
    const previousOwner = route => client==="claude" ? digest(route.token) : digest(JSON.stringify([client,route.protocol,route.token]));
    const file = () => {
      const fs = load("node:fs"), path = load("node:path");
      const root = electron.app.getPath("userData");
      if (!path.isAbsolute(root)) throw Error("storage");
      for (let dir=root; ; dir=path.dirname(dir)) {
        if (!fs.lstatSync(dir).isDirectory()) throw Error("storage");
        if (dir===path.dirname(dir)) break;
      }
      return path.join(root,"cca-model-groups.bin");
    };
    const storage = () => modelStorage(load,client,electron);
    const readBlob = path => {
      const fs = load("node:fs");
      let st;
      try { st = fs.lstatSync(path); } catch (err) {
        if (err.code === "ENOENT") return null;
        throw err;
      }
      if (!st.isFile() || st.size>65536 || st.nlink!==1) throw Error("storage");
      return fs.readFileSync(path);
    };
    const contents = async () => {
      const blob = readBlob(file());
      if (!blob) return {};
      const doc = JSON.parse(await storage().decryptString(blob));
      if (doc.schema !== 1 || !doc.owners || typeof doc.owners !== "object" ||
          Array.isArray(doc.owners) || !Object.keys(doc.owners).every(key=>/^[0-9a-f]{64}$/.test(key)))
        throw Error("storage");
      return doc.owners;
    };
    async function read(route) {
      const empty = {owner:owner(route),keys:[],preferred:""};
      if (!electron?.app?.getPath) return empty;
      const owners = await contents();
      let state = owners[empty.owner];
      if (!state) {
        // Read the previous per-client name only for the configured origin,
        // and migrate only after decrypting and authenticating its owner.
        const brand = brandName?.toLowerCase();
        if (!brand || !/^[a-z0-9_-]+$/.test(brand) ||
            !isManagedBase(route.baseUrl,modelOrigin(endpoint)) ||
            new URL(endpoint).hostname.split(".")[0]!==brand) return empty;
        const suffix = client==="claude" ? "" : "-"+client;
        const previous = load("node:path").join(electron.app.getPath("userData"),"cca-"+brand+suffix+"-groups.bin");
        if (previous===file()) return empty;
        const blob = readBlob(previous);
        if (!blob) return empty;
        state = JSON.parse(await storage().decryptString(blob));
        if (state.owner !== previousOwner(route)) return empty;
        state.owner = empty.owner;
        Object.defineProperty(state,"migrate",{value:true});
      }
      if (state.owner!==empty.owner) throw Error("storage");
      if (!Array.isArray(state.keys) || state.keys.length>extraKeyLimit || !state.keys.every(valid) ||
          (state.preferred && !chatModel(state.preferred,route.protocol))) throw Error("storage");
      if (!Array.isArray(state.known) || state.known.length!==1+state.keys.length ||
          !state.known.every(ids=>Array.isArray(ids) && ids.every(id=>chatModel(id,route.protocol)))) delete state.known;
      return state;
    }
    async function write(state, expected) {
      const fs = load("node:fs"), path = file(), tmp = path+"."+load("node:crypto").randomUUID();
      const owners = await contents();
      const encode = record => storage().encryptString(JSON.stringify({schema:1,owners:{...owners,[state.owner]:record}}));
      let blob = await encode(state);
      // The optional display snapshot must never crowd out ownership data.
      if (blob?.length>65536 && state.menu) blob = await encode({...state,menu:undefined});
      if (blob?.length>65536 && state.known) blob = await encode({...state,menu:undefined,known:undefined});
      if (!blob?.length || blob.length>65536) throw Error("storage");
      if (expected!==undefined && expected!==stamp()) throw Error("changed");
      fs.writeFileSync(tmp,blob,{flag:"wx",mode:0o600});
      try { replaceFile(fs,tmp,path); } finally { try { fs.unlinkSync(tmp); } catch {} }
    }
    const stamp = () => {
      const blob=readBlob(file());
      return blob ? digest(blob) : "";
    };
    const version = state => digest(JSON.stringify([state.owner,state.keys,state.preferred||""]));
    let locked = false, running;
    async function catalog(route, state) {
      const keys = [route.token,...state.keys];
      const groups = await Promise.all(keys.map(async key=>{
        const rows = await discover(route.baseUrl,key,route.protocol);
        return rows.length && adaptModels ? adaptModels(rows,route.protocol) : rows;
      }));
      const known = keys.map((_,i)=>state.known?.[i] || []);
      const merged = mergeModelGroups(keys,groups,known);
      // Never learn new ownership below a missing group. Its last catalog
      // excludes collisions. Without that evidence (e.g. an old or oversized
      // record), keep earlier groups usable but do not guess a replacement.
      const gap = groups.findIndex(rows=>!rows.length);
      if (gap!==-1) {
        const previous = keys.map((_,i)=>new Set(state.known?.[i]));
        let verified = true;
        for (let i=gap;i<keys.length;i++) {
          if (!groups[i].length && !previous[i].size) verified=false;
          for (const row of groups[i]) {
            if (merged.routes.get(row.id)?.index!==i) continue;
            if (!verified || !previous[i].has(row.id)) {
              merged.routes.delete(row.id);
              merged.reserved.add(row.id);
            }
          }
          known[i] = state.known?.[i] || [];
        }
      }
      state.known = known;
      const {routes,complete,reserved}=merged;
      const result={routes,complete,groups,preferred:state.preferred || "",revision:version(state)};
      // Only the local AGY planner needs negative evidence for aliases.
      if (client==="antigravity") {
        result.reserved=reserved;
        // Without a previous inventory we cannot prove any synthetic
        // suffix is free, even for an otherwise verified primary model.
        result.ownershipUnknown=groups.some((group,i)=>!group.length && !known[i].length);
      }
      // AGY stores the selected model by a native placeholder number. Removing
      // a whole group on a partial boot can assign that number to another
      // vendor. Keep display metadata in the existing encrypted profile only.
      // This never adds a missing model to routes, choices or live credentials.
      if (client==="antigravity" && route.protocol==="openai" && state.keys.length) {
        if (merged.complete) {
          state.menu=merged.routes.size<=128
            ? [...merged.routes.values()].map(({key,...row})=>row) : undefined;
        } else if (Array.isArray(state.menu) && state.menu.length && state.menu.length<=128 &&
            state.menu.every(row=>Number.isInteger(row?.index) && row.index>=0 && row.index<keys.length &&
              chatModel(row.id,route.protocol) && Array.isArray(row.efforts) &&
              state.known?.[row.index]?.includes(row.id))) {
          result.menu=state.menu.map(row=>({...row,key:keys[row.index]}));
        }
      }
      return result;
    }
    async function active(route) {
      if (!valid(route.token)) return;
      let state=running;
      if (state?.owner !== owner(route)) {
        try { state=await read(route); }
        catch {
          // A damaged group file cannot authorize fallback. Keep the primary
          // usable and preserve all evidence for the user to repair.
          return catalog(route,{owner:owner(route),keys:[],preferred:""});
        }
        running=state;
      }
      const before=JSON.stringify([state.known,state.menu]);
      const result=await catalog(route,state);
      if (!locked && (state.migrate || (state.keys.length && before!==JSON.stringify([state.known,state.menu])))) {
        // Remember ownership across cold starts without affecting the editor
        // revision or overwriting a different instance's staged edits.
        try {
          const expected=stamp();
          if (version(await read(route))===result.revision && !locked) {
            await write(state,expected);
            running={...state};
          }
        } catch { /* Discovery never depends on persisting metadata. */ }
      }
      return result;
    }
    async function groups(input, current) {
      if (locked) return;
      locked = true;
      try {
        const route = await current();
        if (!route || !valid(route.token) || !electron?.app?.getPath) return;
        // Even without an existing file, never offer an editor that cannot
        // persist and reopen its changes. Discovery itself needs no storage.
        try { storage(); } catch { return {error:"本机加密服务不可用，无法管理分组。"}; }
        const expected=stamp(), state = await read(route), revision = version(state);
        // Opening the editor may be the first operation after launch. Keep
        // this launch's credentials independent of subsequent staged edits.
        if (running?.owner !== state.owner) running = {...state,keys:[...state.keys],known:state.known?.slice()};
        const op = input?.op;
        if (op !== "status" && input?.revision !== revision) return {error:"配置已变化，请重新打开。"};
        if (op === "add") {
          if (!valid(input.key) || state.keys.length>=extraKeyLimit) return {error:"请检查密钥或分组数量。"};
          if ([route.token,...state.keys].includes(input.key)) return {error:"这把密钥已添加。"};
          state.keys.push(input.key);
        } else if (op === "remove") {
          if (!Number.isInteger(input.index) || input.index<0 || input.index>=state.keys.length) return;
          state.keys.splice(input.index,1);
          state.known?.splice(input.index+1,1);
          state.preferred = "";
        } else if (op !== "status" && !(op === "select" && client === "antigravity")) return;
        if (op==="add" || op==="remove") delete state.menu;
        const next = await catalog(route,state);
        if (op === "add" && !next.groups.at(-1).length) {
          const reason=next.groups.at(-1).reason || "没有兼容模型";
          return {error:"新分组"+reason+"，未添加。请核对后重试。"};
        }
        if (op === "select") {
          if (input.model !== "" && !next.routes.has(input.model)) return {error:"模型列表已变化，请重新打开。"};
          state.preferred = input.model;
        }
        const latest = await current();
        if (!latest || owner(latest)!==state.owner || latest.baseUrl!==route.baseUrl ||
            version(await read(latest))!==revision) return {error:"配置已变化，请重新打开。"};
        if (op !== "status") await write(state,expected);
        const notices=next.groups.flatMap((group,i)=>group.length ? [] :
          [(i ? "分组 "+i : "主分组")+(group.reason || "没有兼容模型")]);
        if (notices.length) notices.push("15 秒后重新打开设置可复查");
        if (state.preferred && !next.routes.has(state.preferred)) notices.push("原模型不可用，请另选模型");
        return {changed:op!=="status",revision:version(state),
          groups:next.groups.slice(1).map(groupLabel),
          ...(notices.length && {notice:notices.join("。")+"。"}),
          ...(client === "antigravity" && {preferred:state.preferred,
            choices:orderedModels([...next.routes.values()],client).map(({id,index,context,efforts})=>({id,index,context,efforts}))}),
        };
      } catch { return {error:"请检查密钥、网络或本机加密服务。"}; }
      finally { locked = false; }
    }
    return {active,groups};
  }

  return Object.freeze({
    validationHeaders, validationRows,
    fetchModelRows, mergeModelGroups, groupLabel, validModelKey, extraKeyLimit, effortLevels, compatibleEffort, modelWindow, fitsTargetWindow, modelDisplayName,
    localGatewayUrl, modelOrigin, isManagedBase, pinnedJsonRequest, registerIpc, replaceFile, money, amountText,
    createModelDiscovery, gatewayLookup,
    modelSections, orderedModels,
    createModelRouter, supportsMethods,
    BALANCE_INTERVALS,
    isAutomaticBalanceReason,
    isBalanceReason,
    balanceHeaders,
    balanceWithSchedule,
    createRouteEvents,
    PRIVACY_STATE,
    gatewayAnswers, isTunFakeIpV4,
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
    confirmCodexRoute,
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
