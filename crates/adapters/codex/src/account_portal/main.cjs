// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const { BrowserWindow, ipcMain, shell } = require("electron");
const openChannel = "cca:codex-account:open";
const { createHmac, randomBytes } = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { lookup } = require("node:dns");
const { isIP } = require("node:net");
const https = require("node:https");
const http = require("node:http");

const __ccaShared =
  typeof __CCA_PORTAL_MAIN_HELPERS__ !== "undefined"
    ? __CCA_PORTAL_MAIN_HELPERS__
    : require("../../../shared/portal-main-helpers.cjs");
const {
  BALANCE_INTERVALS,
  PRIVACY_STATE,
  execPinnedBalanceHelper,
  isPrivacyPreferenceHidden,
  isTunFakeIpV4,
  isPublicIpv4,
  isPublicIpv6,
  sanitizeBadgeIcon,
  sanitizeThemeAccent,
} = __ccaShared;

const channel = "cca:codex-account:read";
const maxBody = 64 * 1024;
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
const unavailable = reason => ({ mode: "unavailable", keyStatus: "unknown", ...(reason && { reason }) });
const hasValue = value => value !== undefined && value !== null && value !== false;
const balanceFormats = new Set(["reportedBalance", "cnyUsage", "usdKeyBudget", "usdKeyLimit", "sub2ApiUsage"]);
const balanceScopes = new Set(["accountAvailable", "wallet", "subscription", "rebate", "keyBudget"]);
const successCodes = [0, 200, "0", "200", "ok", "success"];

async function tinyFile(file, limit) {
  const metadata = await fs.lstat(file);
  if (!metadata.isFile() || metadata.size > limit) throw new Error();
  const handle = await fs.open(file, "r");
  try {
    const buf = Buffer.alloc(limit + 1);
    const { bytesRead } = await handle.read(buf, 0, buf.length, 0);
    if (bytesRead > limit) throw new Error();
    return buf.subarray(0, bytesRead);
  } finally {
    await handle.close();
  }
}

async function privacyHidden() {
  try {
    if (!process.env.LOCALAPPDATA) return true;
    const root = path.join(process.env.LOCALAPPDATA, PRIVACY_STATE.dirName);
    const guard = await tinyFile(path.join(root, PRIVACY_STATE.guardFile), 1).catch(error => {
      if (error.code === "ENOENT") return Buffer.alloc(0);
      throw error;
    });
    return guard.length !== 0 ||
      isPrivacyPreferenceHidden(
        (await tinyFile(path.join(root, PRIVACY_STATE.modeFile), PRIVACY_STATE.maxBytes)).toString("utf8"),
      );
  } catch {
    return true;
  }
}

function allowedUrl(raw, fixture) {
  const url = new URL(raw);
  if (url.username || url.password || url.href.includes("?") || url.href.includes("#") ||
      url.port === "0") throw new Error();
  if (fixture && url.protocol === "http:" && url.hostname === "127.0.0.1" && url.port) return url;
  if (url.protocol !== "https:" || isIP(url.hostname.replace(/^\[|\]$/g, "")) ||
      !url.hostname.includes(".") || [".", ".local", ".localhost"].some(suffix => url.hostname.endsWith(suffix))) {
    throw new Error();
  }
  return url;
}

function publicAddress({ address, family }) {
  if (family !== isIP(address)) return false;
  if (family === 4) return isPublicIpv4(address);
  return family === 6 && isPublicIpv6(address);
}

function allowedDnsAnswer(entry) {
  // Permit desktop TUN Fake-IP DNS answers (198.18.0.0/15, matching http-transport) only for
  // validated public HTTPS domain names whose TLS certificate is still verified end-to-end.
  return publicAddress(entry) || (entry.family === 4 && isIP(entry.address) === 4 && isTunFakeIpV4(entry.address));
}

function pinLookup(host, options, done) {
  lookup(host, { all: true }, (error, answers) => {
    if (error || !answers?.length || !answers.every(allowedDnsAnswer)) {
      done(new Error("portal address unavailable"));
      return;
    }
    const selected = options.family ? answers.filter(item => item.family === options.family) : answers;
    if (!selected.length) done(new Error("portal address unavailable"));
    else if (options.all) done(null, selected);
    else done(null, selected[0].address, selected[0].family);
  });
}

function errorEnvelope(value, successStatuses = successCodes, allowedCodes = successCodes) {
  return !value || typeof value !== "object" || Array.isArray(value) ||
    value.error != null || value.type === "error" ||
    ["ok","success"].some(key => Object.hasOwn(value,key) && value[key] !== true) ||
    (Object.hasOwn(value, "code") && !allowedCodes.includes(value.code)) ||
    (Object.hasOwn(value, "status") && !successStatuses.includes(value.status));
}

function getJson(endpoint, token, signal, readStatuses = [200], balanceReason) {
  return new Promise(resolve => {
    const secure = endpoint.protocol === "https:";
    const transport = secure ? https : http;
    const request = transport.get(endpoint, {
      signal, agent: false,
      ...(secure ? { lookup: pinLookup, rejectUnauthorized: true } : {}),
      headers: {
        authorization: "Bearer " + token, accept: "application/json",
        ...(balanceReason && __ccaShared.balanceHeaders("codex", balanceReason)),
      },
    }, response => {
      const code = response.statusCode;
      const mime = String(response.headers["content-type"] ?? "").split(";", 1)[0].trim().toLowerCase();
      if (!readStatuses.includes(code) || !/^application\/(?:json|[a-z0-9.+-]+\+json)$/.test(mime) ||
          Number(response.headers["content-length"]) > maxBody) {
        resolve({ code });
        response.destroy();
        return;
      }
      const chunks = [];
      let size = 0;
      response.on("data", chunk => {
        size += chunk.length;
        if (size > maxBody) {
          resolve({});
          response.destroy();
          return;
        }
        chunks.push(chunk);
      });
      response.on("end", () => {
        try {
          if (!response.complete || size > maxBody) return resolve({});
          const data = JSON.parse(utf8.decode(Buffer.concat(chunks)));
          resolve({ code, data });
        } catch { resolve({}); }
      });
      response.on("error", () => resolve({}));
      response.on("close", () => resolve({}));
    });
    request.on("error", () => resolve({}));
  });
}

function validatedKey(result, format) {
  const code = result.data?.code;
  const errorCode = result.data?.error?.code;
  if (result.code === 401) {
    if (format === "newApiTokenUsage") return "auth-rejected";
    return (code == null && errorCode === "invalid_api_key") ||
      (errorCode == null && ["INVALID_API_KEY", "API_KEY_DISABLED"].includes(code)) ? "invalid" : "unknown";
  }
  if (format === "sub2ApiUsage" &&
      ((result.code === 403 && code === "INSUFFICIENT_BALANCE") ||
       (result.code === 429 && code === "API_KEY_QUOTA_EXHAUSTED"))) {
    return "billing-limited";
  }
  if (result.code === 403) {
    return format !== "newApiTokenUsage" && code === "API_KEY_EXPIRED" && errorCode == null
      ? "invalid" : "unknown";
  }
  if (result.code === 200 && !errorEnvelope(result.data) && Array.isArray(result.data.data) &&
      result.data.data.length && result.data.data.every(m => typeof m?.id === "string" && m.id.trim())) {
    return "valid";
  }
  return "unknown";
}

function sub2ApiBalance(data, numeric) {
  // /v1/usage may answer for expired keys and can omit totals for window-only limits.
  if (data.unit !== "USD" || data.isValid !== true || !numeric(data.remaining) || data.remaining < 0) return;
  const amount = data.remaining;
  const wallet = Object.hasOwn(data, "balance");
  const subscription = Object.hasOwn(data, "subscription");
  if (data.mode === "quota_limited") {
    const quota = data.quota;
    if (wallet || subscription || quota?.unit !== "USD" || quota.remaining !== amount ||
        !Number.isFinite(quota.limit) || quota.limit <= 0 || amount > quota.limit ||
        (data.status !== "active" && !(data.status === "quota_exhausted" && amount === 0))) return;
    return { amount, scope: "keyBudget", currency: "USD" };
  }
  if (data.mode !== "unrestricted" || wallet === subscription || Object.hasOwn(data, "quota")) return;
  if (wallet && data.balance === amount) return { amount, scope: "wallet", currency: "USD" };
  if (subscription && !errorEnvelope(data.subscription)) {
    const limits = ["daily_limit_usd", "weekly_limit_usd", "monthly_limit_usd"]
      .map(field => data.subscription[field]).filter(limit => Number.isFinite(limit) && limit > 0);
    if (limits.length && amount <= Math.min(...limits)) return { amount, scope: "subscription", currency: "USD" };
  }
}

function newApiTokenBalance(data, quota, numeric) {
  if (data.object !== "token_usage" || typeof data.unlimited_quota !== "boolean" ||
      !Number.isSafeInteger(data.expires_at) || data.expires_at < 0 ||
      (data.expires_at !== 0 && data.expires_at <= Date.now() / 1000)) return;
  const keyBudget = quota.scope === "keyBudget";
  const usage = keyBudget ? data : data.user_quota;
  if (errorEnvelope(usage)) return;
  const { total_available: remaining, total_used: used, total_granted: granted } = usage;
  if (!Number.isSafeInteger(remaining) || remaining < 0 || !numeric(remaining) ||
      !Number.isSafeInteger(used) || used < 0) return;
  if (keyBudget && (data.unlimited_quota || !Number.isSafeInteger(granted) || granted - used !== remaining)) return;
  const amount = remaining / quota.quotaUnitsPerCurrencyUnit;
  if (numeric(amount) && amount <= Number.MAX_SAFE_INTEGER) {
    return { amount, scope: quota.scope, currency: quota.currency };
  }
}

function inspectBalance(result, format, token, newApiQuota) {
  if (result.code !== 200) return {};
  const numeric = amount => Number.isFinite(amount) && amount !== Number(token);
  if (format === "cnyUsage") {
    const data = result.data;
    if (errorEnvelope(data)) return {};
    const valid = data.isValid === true && data.unit === "CNY" &&
      numeric(data.remaining) && data.remaining >= 0;
    return {
      successfulJson: true,
      fields: valid ? { balance: { amount: data.remaining, scope: "accountAvailable", currency: "CNY" } } : undefined,
    };
  }
  if (format === "sub2ApiUsage") {
    const data = result.data;
    const keyStatuses = data?.mode === "quota_limited" ? ["active", "quota_exhausted"] : undefined;
    if (errorEnvelope(data, keyStatuses)) return {};
    const balance = sub2ApiBalance(data, numeric);
    return { successfulJson: true, fields: balance && { balance } };
  }
  if (newApiQuota) {
    const envelope = result.data;
    if (envelope?.code !== true || errorEnvelope(envelope, undefined, [true]) ||
        errorEnvelope(envelope.data)) return {};
    const balance = newApiTokenBalance(envelope.data, newApiQuota, numeric);
    return { successfulJson: true, fields: balance && { balance } };
  }
  const data = result.data && Object.hasOwn(result.data, "data") ? result.data.data : result.data;
  if (errorEnvelope(result.data) || errorEnvelope(data)) return {};

  const cny = data.currency === "CNY";
  let fields;
  if (format === undefined) {
    if (cny && numeric(data.balance)) fields = { balanceCny: data.balance };
  } else if (format === "reportedBalance") {
    if ((cny || data.currency === "USD") && balanceScopes.has(data.scope) &&
        numeric(data.balance) && data.balance >= 0) {
      fields = { balance: { amount: data.balance, scope: data.scope, currency: data.currency } };
    }
  } else {
    const isBudget = format === "usdKeyBudget";
    const amount = isBudget ? data.remaining : data.limit_remaining;
    const ceiling = isBudget ? data.budget : data.limit;
    if ((data.currency === undefined || data.currency === "USD") && data.is_management_key !== true &&
        numeric(amount) && Number.isFinite(ceiling) && amount >= 0 && amount <= ceiling) {
      fields = { balance: { amount, scope: "keyBudget", currency: "USD" } };
    }
  }
  return { successfulJson: true, fields };
}

function activeManagedRoute(config, origin, fixture) {
  if (config?.model_provider !== "cca_managed" || config.profile != null) return null;
  const provider = config.model_providers?.cca_managed;
  if (provider?.wire_api !== "responses" || provider.requires_openai_auth !== false ||
      ["auth","env_key","gateway_oauth","aws","credential_file","query_params","http_headers","env_http_headers"]
        .some(field => hasValue(provider[field]))) return null;
  let base;
  try { base = allowedUrl(provider.base_url, fixture); } catch { return null; }
  const token = provider.experimental_bearer_token;
  if (base.origin !== origin) return null;
  if (token == null || token === "") return { token: null, baseUrl: base.href };
  if (typeof token !== "string" || token.length > 8192 || !/^[A-Za-z0-9._~+\/-]+={0,4}$/.test(token)) return null;
  if (fixture && !token.startsWith("cca-fixture-")) return null;
  return { token, baseUrl: base.href };
}

function trustedWindow({sender: contents, senderFrame: frame}) {
  if (!frame || contents.isDestroyed() || frame !== contents.mainFrame ||
      contents.getType() !== "window" || !BrowserWindow.fromWebContents(contents)) return false;
  const view = URL.parse(frame.url);
  if (!view) return false;
  return view.protocol === "app:" && view.hostname === "-" && !view.username && !view.password &&
    !view.port && ["/","/index.html"].includes(view.pathname);
}

const routeChanged = "cca:codex-account:route-changed";

function routeWatchTargets() {
  const home = process.env.CODEX_HOME?.trim() || path.join(require("node:os").homedir(), ".codex");
  const targets = [[home, name => name === "config.toml" || name === "auth.json"]];
  // The manager can save a gateway without changing the active config.toml.
  // Match tx_engine::canonical_install_root_id for the Windows home scope.
  if (process.platform === "win32" && process.env.LOCALAPPDATA && path.isAbsolute(home)) {
    const fs = require("node:fs");
    const physical = fs.existsSync(home) ? fs.realpathSync.native(home) : path.resolve(home);
    const key = path.toNamespacedPath(physical).replaceAll("\\", "/").replace(/[A-Z]/g, c => c.toLowerCase());
    const rootId = require("node:crypto").createHash("sha256").update(key).digest("hex");
    targets.push([path.join(process.env.LOCALAPPDATA, PRIVACY_STATE.dirName, rootId, "connection-codex"),
      name => ["current.json", "pending.json", "library-publish.json"].includes(name)]);
  }
  return targets;
}

// Only pair live notifications from the same local connection. Never send the
// notification, a thread ID or a turn ID to the renderer.
function connectionObserver(getLocalConnection) {
  const subscriptions = new WeakMap();
  return ({ sender, senderFrame }, readingAccount = false) => {
    const prior = subscriptions.get(sender);
    try {
      const local = getLocalConnection();
      if (prior && prior.local === local && prior.frame === senderFrame) return;
      prior?.dispose();
      if (!readingAccount && prior?.frame === senderFrame && prior.local !== local) sender.send(routeChanged);
      if (typeof local?.registerInternalNotificationHandler !== "function") return;
      const pending = new Map();
      const finished = new Set();
      const subscribedAt = Math.floor(Date.now() / 1000);
      let connectionState = local.getConnectionState();
      let unsubscribe, stopState;
      function dispose() {
        if (subscriptions.get(sender)?.dispose !== dispose) return;
        subscriptions.delete(sender);
        sender.removeListener?.("destroyed", dispose);
        unsubscribe?.();
        stopState?.();
      }
      function observe({ method, params }) {
        if (subscriptions.get(sender)?.dispose !== dispose) return;
        try {
          if (!trustedWindow({ sender, senderFrame })) return dispose();
          if (local !== getLocalConnection()) {
            dispose();
            return sender.send(routeChanged);
          }
          if (local.getConnectionState() !== "connected") return pending.clear();
          if (method === "account/updated") return sender.send(routeChanged);
          const { threadId, turn } = params ?? {};
          if (typeof threadId !== "string" || !threadId || typeof turn?.id !== "string" || !turn.id) return;
          if (method === "turn/started") {
            if (finished.has(turn.id) || (Number.isFinite(turn.startedAt) && turn.startedAt < subscribedAt)) return;
            pending.set(threadId, turn.id);
            if (pending.size > 256) pending.delete(pending.keys().next().value);
          } else if (method === "turn/completed" && pending.get(threadId) === turn.id) {
            pending.delete(threadId);
            finished.add(turn.id);
            if (finished.size > 256) finished.delete(finished.values().next().value);
            if (turn.status === "completed" && turn.error == null) sender.send("cca:codex-account:turn-completed");
          }
        } catch { dispose(); }
      }
      subscriptions.set(sender, { local, frame: senderFrame, dispose });
      sender.once?.("destroyed", dispose);
      unsubscribe = local.registerInternalNotificationHandler(observe, {
        methods: ["turn/started", "turn/completed", "account/updated"], excludeEphemeralTurnCompletions: true,
      });
      stopState = local.registerInternalConnectionStateHandler?.(state => {
        if (state !== "connected") pending.clear();
        if (state === connectionState || subscriptions.get(sender)?.dispose !== dispose) return;
        connectionState = state;
        try {
          if (!trustedWindow({ sender, senderFrame })) return dispose();
          sender.send(routeChanged);
        } catch { dispose(); }
      });
    } catch {
      // Older clients without this optional API can still refresh manually.
      subscriptions.get(sender)?.dispose();
    }
  };
}

// The Windows shell derives its View menu from Electron's application menu.
function withWindowsMenu(template, viewId) {
  if (process.platform !== "win32") return template;
  return template.map(item => item.id === viewId && Array.isArray(item.submenu)
    ? {...item, submenu: [...item.submenu, {
      id: "cca-account-portal",
      label: "账户与线路…",
      click(_item, owner) {
        if (!owner || owner.isDestroyed()) return;
        const sender = owner.webContents;
        if (trustedWindow({sender, senderFrame: sender.mainFrame})) sender.send(openChannel);
      },
    }]}
    : item);
}

// The pinned plugin handles saved credentials off the main thread.
async function readSavedBalance(helper, reason) {
  return execPinnedBalanceHelper({
    helper, reason, client: "codex", load: require, platform: process.platform,
  });
}

function install(getLocalConnection, rawPolicy) {
  if (rawPolicy.routeSwitch) {
    try {
      require("./cca-route-switch.cjs").install({
        ipcMain, getLocalConnection, trustedWindow, privacyHidden,
        policy: { ...rawPolicy.routeSwitch, codexProviderName: rawPolicy.brandName },
        exchange: require("./cca-route-switch.node").exchange,
      });
    } catch {
      ipcMain.handle("cca:codex-route:switch", () => ({ status: "unavailable" }));
    }
  }
  const brandName = typeof rawPolicy.brandName === "string" && rawPolicy.brandName.trim()
    ? rawPolicy.brandName.trim()
    : "CCA";
  const badgeIconDataUrl = sanitizeBadgeIcon(rawPolicy.badgeIconDataUrl);
  const themeAccent = sanitizeThemeAccent(rawPolicy.themeAccent);
  const fixture = rawPolicy.fixture === true;
  const balance = rawPolicy.balance === undefined ? null : allowedUrl(rawPolicy.balance, fixture);
  const savedBalanceEnabled = Boolean(!fixture && balance && rawPolicy.balanceHelper);
  const verification = __ccaShared.createRouteVerifier("codex", rawPolicy.balanceHelper, require, process.platform);
  const editKey = __ccaShared.createKeyEditor("codex", rawPolicy.balanceHelper, require, process.platform, verification);
  let rejected = false;
  const displayedAccounts = new WeakMap();
  let credit = null;
  let reading = null;
  let attempted = -Infinity;
  async function savedBalance(event, reason, withSchedule) {
    if (!savedBalanceEnabled || await privacyHidden()) { credit = null; return null; }
    // Keep the throttle here so all renderer windows share the same clock,
    // including when a previous lookup failed or an old panel was destroyed.
    const interval = BALANCE_INTERVALS[reason] ?? BALANCE_INTERVALS.auto;
    if (!reading && performance.now() - attempted >= interval) {
      attempted = performance.now();
      reading = readSavedBalance(rawPolicy.balanceHelper, reason).catch(() => null).then(value => {
        rejected = value?.keyStatus === "invalid";
        if (rejected) verification.reset();
        if (!/^[a-f0-9]{64}$/.test(value?.identity)) { credit = null; return; }
        if (Number.isFinite(value.amountCny) && value.amountCny >= 0) {
          credit = { identity: value.identity, amountCny: value.amountCny, updatedAt: Date.now() };
        } else if (credit?.identity !== value.identity) credit = null;
      }).finally(() => { reading = null; });
    }
    if (reading) await reading;
    if (await privacyHidden()) { credit = null; return null; }
    if (!trustedWindow(event)) return null;
    if (credit) displayedAccounts.set(event.sender, credit.identity);
    const display = rejected ? { keyStatus: "invalid" } :
      credit ? { amountCny: credit.amountCny, updatedAt: credit.updatedAt } : null;
    return withSchedule ? __ccaShared.balanceWithSchedule(display, performance.now() - attempted) : display;
  }
  const validation = allowedUrl(rawPolicy.validation, fixture);
  const webActions = new Map();
  for (const { id, url } of rawPolicy.webActions ?? []) {
    if (!["website", "homepage", "balance", "recharge", "usage", "keys"].includes(id) || webActions.has(id)) {
      throw new Error();
    }
    webActions.set(id, allowedUrl(url, false));
  }
  const newApiQuota = rawPolicy.balanceFormat?.newApiTokenUsage;
  const format = newApiQuota ? "newApiTokenUsage" : rawPolicy.balanceFormat;
  if (newApiQuota) {
    if (!["keyBudget", "wallet"].includes(newApiQuota.scope) ||
        !["CNY", "USD"].includes(newApiQuota.currency) ||
        !Number.isFinite(newApiQuota.quotaUnitsPerCurrencyUnit) ||
        newApiQuota.quotaUnitsPerCurrencyUnit <= 0) throw new Error();
  } else if (format !== undefined && !balanceFormats.has(format)) {
    throw new Error();
  }
  if (!balance && (format !== undefined || rawPolicy.balanceCooldownMs !== undefined ||
      rawPolicy.allowModelKeyOnBalanceOrigin === true)) throw new Error();
  const separateBalanceOrigin = balance !== null && balance.origin !== validation.origin;
  if (separateBalanceOrigin &&
      (fixture || format === undefined || rawPolicy.allowModelKeyOnBalanceOrigin !== true)) {
    throw new Error();
  }
  const balanceCooldown = Math.max(750, rawPolicy.balanceCooldownMs || 0);
  const validationCooldown = Math.max(750, rawPolicy.validationCooldownMs || 0);
  const identityKey = randomBytes(32);
  const displayed = new WeakMap();
  const identityFor = scoped => createHmac("sha256", identityKey)
    .update(scoped.baseUrl).update("\0").update(scoped.token ?? "").digest("hex");
  const readStatuses = format === "sub2ApiUsage" ? [200, 401, 403, 429] : [200, 401, 403];
  const probeKey = async (token, signal) =>
    validatedKey(await getJson(validation, token, signal, readStatuses), format);
  const readBalance = (token, signal, reason) => getJson(balance, token, signal, [200], reason);
  const confirmKeyRejection = async (token, signal, reason = "auto") =>
    (await readBalance(token, signal, reason)).code === 401 ? "invalid" : "unknown";
  let running = false;
  let session;
  let accountEvidence;
  async function snapshot(local, signal) {
    signal.throwIfAborted();
    if (local?.getConnectionState() !== "connected" || local !== getLocalConnection()) return null;
    let abort;
    const cancelled = new Promise((_, reject) => {
      abort = () => reject(new Error());
      signal.addEventListener("abort", abort, { once: true });
    });
    const result = await Promise.race([
      cancelled,
      local.sendAppServerRequest("config/read", { includeLayers: false }),
    ]).finally(() => signal.removeEventListener("abort", abort));
    return local === getLocalConnection() && local.getConnectionState() === "connected" ? result?.config : null;
  }
  function showAccount(event, local, identity, result) {
    if (!accountEvidence || accountEvidence.local !== local || accountEvidence.identity !== identity ||
        accountEvidence.keyStatus !== result.keyStatus) {
      accountEvidence = { local, identity, keyStatus: result.keyStatus };
    }
    const homepage = webActions.has("homepage") && ["invalid", "missing"].includes(result.keyStatus);
    if (homepage || Object.hasOwn(result, "balance") || Object.hasOwn(result, "balanceCny")) {
      displayed.set(event.sender, { frame: event.senderFrame, evidence: accountEvidence, homepage });
    }
    return homepage ? { ...result, homepageAvailable: true } : result;
  }
  function currentDisplay(event, proof) {
    return displayed.get(event.sender) === proof && proof.evidence === accountEvidence && trustedWindow(event);
  }
  async function displayedRoute(event, proof, signal) {
    if (!proof || proof.frame !== event.senderFrame || !currentDisplay(event, proof)) return null;
    const { local, identity } = proof.evidence;
    const config = await snapshot(local, signal);
    const scoped = activeManagedRoute(config, validation.origin, fixture);
    return scoped && identityFor(scoped) === identity && currentDisplay(event, proof) ? scoped : null;
  }
  async function displayState(event) {
    const proof = displayed.get(event.sender);
    if (!await displayedRoute(event, proof, AbortSignal.timeout(750))) {
      if (displayed.get(event.sender) === proof) displayed.delete(event.sender);
      return { active: false, hidden: true };
    }
    const hidden = await privacyHidden();
    const { local } = proof.evidence;
    const active = currentDisplay(event, proof) && local === getLocalConnection() && local.getConnectionState() === "connected";
    return { active, hidden: !active || hidden };
  }
  async function openLink(event, id) {
    const target = webActions.get(id);
    if (!target) return false;
    if (id === "homepage") {
      const proof = displayed.get(event.sender);
      if (running || !proof?.homepage) return false;
      running = true;
      try {
        const signal = AbortSignal.timeout(7500);
        const scoped = await displayedRoute(event, proof, signal);
        if (!scoped) return false;
        if (scoped.token) {
          const { local, identity } = proof.evidence;
          if (session?.identity === identity && session.connection === local) session = undefined;
          let status = await probeKey(scoped.token, signal);
          if (status === "auth-rejected" && balance && !separateBalanceOrigin) {
            if (!await displayedRoute(event, proof, signal)) return false;
            status = await confirmKeyRejection(scoped.token, signal);
          }
          if (status !== "invalid") {
            if (accountEvidence === proof.evidence) accountEvidence = undefined;
            if (displayed.get(event.sender) === proof) displayed.delete(event.sender);
            return false;
          }
          if (!await displayedRoute(event, proof, signal)) return false;
        }
      } finally {
        running = false;
      }
    }
    if (!trustedWindow(event)) return false;
    await shell.openExternal(target.href);
    return true;
  }
  const observeConnection = connectionObserver(getLocalConnection);
  const routes = __ccaShared.createRouteEvents({
    fs: require("node:fs"), path, targets: routeWatchTargets, trusted: trustedWindow,
    channel: routeChanged, changed: watching => watching,
  });
  ipcMain.handle(channel, async (event, action, ...extra) => {
    try {
      if (!trustedWindow(event)) return unavailable();
      if (action === "edit-key" && savedBalanceEnabled && extra.length === 2) {
        return editKey(extra[0], () => trustedWindow(event), async result => {
          if (reading) await reading;
          attempted = -Infinity;
          verification.reset();
          rejected = false;
          credit = null;
          routes.notify();
          return result;
        }, event.sender, extra[1]);
      }
      if (action === "open-link" && extra.length === 1) return await openLink(event, extra[0]);
      if (action === "saved-balance") {
        const withSchedule = extra.length === 2 && extra[1] === "with-schedule";
        const reason = extra[0] ?? "auto";
        if (extra.length > 1 && !withSchedule) return unavailable();
        if (extra.length && !__ccaShared.isBalanceReason(extra[0]) &&
            !(withSchedule && extra[0] === undefined)) return unavailable();
        if (savedBalanceEnabled) observeConnection(event);
        return await savedBalance(event, reason, withSchedule);
      }
      // Without a saved-account helper, the account lookup itself may read a balance.
      if (extra.length && !(action === "account" && !savedBalanceEnabled && extra.length === 1 &&
          __ccaShared.isBalanceReason(extra[0]))) return unavailable();
      const balanceReason = extra[0] ?? "auto";
      if (savedBalanceEnabled && action === "account") observeConnection(event, true);
      if (action === "meta") return { brandName, badgeIconDataUrl, themeAccent,
        ...(savedBalanceEnabled ? { savedBalanceEnabled: true, routeWatched: routes.subscribe(event) } : {}) };
      if (action === "privacy") {
        const hidden = await privacyHidden();
        if (hidden) credit = null;
        // Another window can replace the saved account without changing the default route.
        return { hidden: hidden || (savedBalanceEnabled &&
          (!credit || displayedAccounts.get(event.sender) !== credit.identity)) };
      }
      if (action === "display") return await displayState(event);
      if (action !== "account" || running) return unavailable();
      displayed.delete(event.sender);
      // File events reach all windows together. Local-only reads do not use
      // the shared credential probe session.
      if (!savedBalanceEnabled) running = true;
      try {
        const signal = AbortSignal.timeout(7500);
        const initiallyHidden = await privacyHidden();
        let local, config;
        try {
          local = getLocalConnection();
          config = await snapshot(local, signal);
        } catch {
          // A startup or reconnect race has no verified route or key evidence.
          config = null;
        }
        if (!trustedWindow(event)) return unavailable();
        const scoped = activeManagedRoute(config, validation.origin, fixture);
        if (!scoped?.token) {
          session = undefined;
          if (scoped) {
            return showAccount(event, local, identityFor(scoped), {
              mode: "provider", keyStatus: "missing", hidden: true,
            });
          }
          accountEvidence = undefined;
          if (!config) return unavailable("backend");
          if ((config.model_provider ?? "openai") !== "openai") return unavailable("unrecognized-route");
          let method;
          try {
            method = await local.getAuthMethod?.();
            if (!trustedWindow(event)) return unavailable();
            if (local !== getLocalConnection() || local.getConnectionState() !== "connected") return unavailable("backend");
          } catch { return unavailable("backend"); }
          // A missing method on an unsupported client yields undefined. Only
          // the explicit null returned by a signed-out local server qualifies.
          if (method === null) return { mode: "signed-out" };
          if (["chatgpt", "chatgptAuthTokens"].includes(method) ||
              ["chatgpt", "chatgptAuthTokens"].includes(method?.type)) {
            return { mode: "official", keyStatus: "not-applicable" };
          }
          return unavailable(method == null ? "unknown-login" : "unrecognized-route");
        }
        // The native plugin already queries the saved account, including on the
        // gateway route. Reading the local route must not bill a second probe.
        if (savedBalanceEnabled) {
          const keyStatus = await verification.check(scoped.baseUrl, scoped.token);
          if (!trustedWindow(event) || local !== getLocalConnection()) return unavailable();
          return showAccount(event, local, identityFor(scoped), {
            mode: "provider", keyStatus, hidden: initiallyHidden,
          });
        }
        const {token} = scoped;
        const identity = identityFor(scoped);
        if (session?.connection !== local || session.identity !== identity) {
          session = {
            connection: local, identity, balanceAt: -Infinity, validationAt: -Infinity,
            keyStatus: "unknown", validationStatus: "unknown",
          };
        }
        if (balance && performance.now() - session.balanceAt < balanceCooldown) {
          return showAccount(event, local, identity, {
            mode: "provider", keyStatus: session.keyStatus, hidden: initiallyHidden,
          });
        }
        const sameRoute = async () => {
          const current = activeManagedRoute(await snapshot(local, signal), validation.origin, fixture);
          return current?.token === token && current.baseUrl === scoped.baseUrl && trustedWindow(event);
        };
        const checkKey = async () => {
          if (performance.now() - session.validationAt >= validationCooldown) {
            if (!await sameRoute()) {
              session = undefined;
              accountEvidence = undefined;
              return null;
            }
            session.validationAt = performance.now();
            session.validationStatus = await probeKey(token, signal);
          }
          return session.validationStatus;
        };

        if (balance) session.balanceAt = performance.now();
        let keyStatus, balanceFields;
        if (!balance) {
          keyStatus = await checkKey();
        } else if (separateBalanceOrigin || format === "sub2ApiUsage" || newApiQuota) {
          keyStatus = await checkKey();
          // The same-origin usage route can still distinguish an invalid key or report
          // the remaining balance after the model endpoint rejects a billed request.
          const confirmRejection = keyStatus === "auth-rejected" && !separateBalanceOrigin;
          const readLimitedBalance = keyStatus === "billing-limited" && !separateBalanceOrigin;
          if (keyStatus === "valid" || confirmRejection || readLimitedBalance) {
            if (!await sameRoute()) {
              session = undefined;
              accountEvidence = undefined;
              return unavailable();
            }
            if (confirmRejection) {
              keyStatus = await confirmKeyRejection(token, signal, balanceReason);
            } else {
              const result = await readBalance(token, signal, balanceReason);
              balanceFields = inspectBalance(result, format, token, newApiQuota).fields;
            }
          }
          if (keyStatus === "auth-rejected" || keyStatus === "billing-limited") {
            keyStatus = "unknown";
          }
        } else {
          const result = await readBalance(token, signal, balanceReason);
          const { successfulJson, fields } = inspectBalance(result, format, token);
          balanceFields = fields;
          keyStatus = fields ? "valid" : "unknown";
          if (!fields && (successfulJson || [401,403,404,405,501].includes(result.code))) {
            keyStatus = await checkKey();
          } else {
            session.validationStatus = "unknown";
          }
        }
        if (keyStatus === null) return unavailable();
        if (!await sameRoute()) {
          session = undefined;
          accountEvidence = undefined;
          return unavailable();
        }
        const hidden = initiallyHidden || await privacyHidden();
        if (!trustedWindow(event) || local !== getLocalConnection() || local.getConnectionState() !== "connected") {
          session = undefined;
          accountEvidence = undefined;
          return unavailable();
        }
        session.keyStatus = keyStatus;
        return showAccount(event, local, identity, {
          mode: "provider", keyStatus, hidden,
          ...(!hidden ? balanceFields : undefined),
        });
      } catch {
        accountEvidence = undefined;
        if (session) {
          session.keyStatus = "unknown";
          session.validationStatus = "unknown";
        }
        return unavailable();
      } finally { if (!savedBalanceEnabled) running = false; }
    } catch { return unavailable(); }
  });
}

module.exports = { install, withWindowsMenu };
