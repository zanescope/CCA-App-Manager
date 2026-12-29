// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const { BrowserWindow, ipcMain, shell } = process.type === "utility" ? {} : require("electron");
const openChannel = "cca:codex-account:open";
const { createHmac, randomBytes } = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { isIP } = require("node:net");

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

const channel = "cca:codex-account:read";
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

let modelDeliveryEpoch=0;
async function privacyHidden() {
  const hidden=await readPrivacyPreference();
  if (hidden) modelDeliveryEpoch++;
  return hidden;
}

async function readPrivacyPreference() {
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

const pinLookup = __ccaShared.gatewayLookup(require);

function errorEnvelope(value, successStatuses = successCodes, allowedCodes = successCodes) {
  return !value || typeof value !== "object" || Array.isArray(value) ||
    value.error != null || value.type === "error" ||
    ["ok","success"].some(key => Object.hasOwn(value,key) && value[key] !== true) ||
    (Object.hasOwn(value, "code") && !allowedCodes.includes(value.code)) ||
    (Object.hasOwn(value, "status") && !successStatuses.includes(value.status));
}

function getJson(endpoint,token,signal,readStatuses=[200],balanceReason,validationProtocol) {
  const auth = __ccaShared.validationHeaders(validationProtocol,token);
  if (!auth) return Promise.resolve({});
  return __ccaShared.pinnedJsonRequest(require,endpoint,{
    headers:{...auth,accept:"application/json",
      ...(balanceReason && __ccaShared.balanceHeaders("codex",balanceReason))},
    signal,statuses:readStatuses,allowLocal:endpoint.protocol==="http:",
    lookup:endpoint.protocol==="https:" ? pinLookup : undefined,
  }).catch(()=>({}));
}

function validatedKey(result, format, validationProtocol) {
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
  if (result.code === 200 && !errorEnvelope(result.data)) {
    // Match the native validator before Gemini's row projection drops type information.
    const [rows, field] = validationProtocol === "gemini"
      ? [result.data.models, "name"] : [result.data.data, "id"];
    if (!Array.isArray(rows) || rows.some(row =>
      !row || typeof row !== "object" || Array.isArray(row) ||
      (row[field] != null && typeof row[field] !== "string"))) return "unknown";
    const normalized = __ccaShared.validationRows(result.data, validationProtocol);
    if (normalized.some(row => row.id?.trim())) return "valid";
  }
  return "unknown";
}

function sub2ApiBalance(data, numeric) {
  // /v1/usage may answer for expired keys and can omit totals for window-only limits.
  if (data.unit !== "USD" || data.isValid !== true || !numeric(data.remaining)) return;
  const amount = data.remaining;
  const wallet = Object.hasOwn(data, "balance");
  const subscription = Object.hasOwn(data, "subscription");
  if (data.mode === "quota_limited") {
    const quota = data.quota;
    if (wallet || subscription || quota?.unit !== "USD" || quota.remaining !== amount ||
        !Number.isFinite(quota.limit) || quota.limit <= 0 || amount > quota.limit ||
        (data.status !== "active" && !(data.status === "quota_exhausted" && amount <= 0))) return;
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
  if (!Number.isSafeInteger(remaining) || !numeric(remaining) ||
      !Number.isSafeInteger(used) || used < 0) return;
  if (keyBudget && (data.unlimited_quota || !Number.isSafeInteger(granted) || granted < 0 || granted - used !== remaining)) return;
  const amount = remaining / quota.quotaUnitsPerCurrencyUnit;
  if (numeric(amount) && Math.abs(amount) <= Number.MAX_SAFE_INTEGER) {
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
      numeric(data.remaining);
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
        numeric(data.balance)) {
      fields = { balance: { amount: data.balance, scope: data.scope, currency: data.currency } };
    }
  } else {
    const isBudget = format === "usdKeyBudget";
    const amount = isBudget ? data.remaining : data.limit_remaining;
    const ceiling = isBudget ? data.budget : data.limit;
    if ((data.currency === undefined || data.currency === "USD") && data.is_management_key !== true &&
        numeric(amount) && Number.isFinite(ceiling) && ceiling >= 0 && amount <= ceiling) {
      fields = { balance: { amount, scope: "keyBudget", currency: "USD" } };
    }
  }
  return { successfulJson: true, fields };
}

function activeManagedRoute(config, origin, fixture, allowCustomEndpoints=false) {
  if (config?.model_provider !== "cca_managed" || config.profile != null) return null;
  const provider = config.model_providers?.cca_managed;
  if (provider?.wire_api !== "responses" || provider.requires_openai_auth !== false ||
      ["auth","env_key","gateway_oauth","aws","credential_file","query_params","http_headers","env_http_headers"]
        .some(field => hasValue(provider[field]))) return null;
  let base;
  const local = !fixture && allowCustomEndpoints && __ccaShared.localGatewayUrl(provider.base_url);
  try { base = local ? new URL(local) : allowedUrl(provider.base_url, fixture); } catch { return null; }
  const token = provider.experimental_bearer_token;
  // Keep the legacy 8 KiB read ceiling. New editor submissions use the same
  // printable ASCII alphabet with their smaller 2 KiB input limit.
  if (token != null && token !== "" && (typeof token !== "string" || !/^[!-~]{1,8192}$/.test(token))) return null;
  if (local) return {token,baseUrl:base.href,localGateway:true};
  if (base.origin !== origin) return null;
  if (token == null || token === "") return { token: null, baseUrl: base.href };
  if (fixture && !token.startsWith("cca-fixture-")) return null;
  return { token, baseUrl: base.href };
}

function trustedWindow({sender: contents, senderFrame: frame}) {
  if (!frame || contents.isDestroyed() || frame !== contents.mainFrame ||
      contents.getType() !== "window" || !BrowserWindow.fromWebContents(contents)) return false;
  const view = URL.parse(frame.url);
  if (!view) return false;
  return view.protocol === "app:" && view.hostname === "-" && !view.username && !view.password &&
    !view.port && (["/","/index.html"].includes(view.pathname) || /^\/local\/[a-z0-9_-]{1,128}\/?$/i.test(view.pathname));
}

const routeChanged = "cca:codex-account:route-changed";

function codexHome() {
  return process.env.CODEX_HOME?.trim() || path.join(require("node:os").homedir(), ".codex");
}

function routeWatchTargets() {
  const home = codexHome();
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
          if (method === "account/updated") { modelDeliveryEpoch++; return sender.send(routeChanged); }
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

// A loaded thread ignores provider overrides on resume. Release only our
// subscription, then require evidence the native backend actually reloaded it.
function createThreadHandoff({rpc, resume, readCatalog, fingerprint, onGenerating, timeout=90000}) {
  const locks = new Map(), usage = new Map(), uncertain = new Set();
  const sameFile = (a,b) => typeof a==="string" && typeof b==="string" &&
    (a===b || (process.platform==="win32" && path.win32.toNamespacedPath(a)===path.win32.toNamespacedPath(b)));
  const busy = () => { throw Error("请等待当前会话、队列和后台任务结束后再切换。"); };
  function observe({method,params:p}={}) {
    const id = p?.threadId;
    if (!id) return;
    const op = locks.get(id);
    if (method==="thread/tokenUsage/updated") {
      const count = p.tokenUsage?.last?.totalTokens;
      if (op?.finish && (!op.turn || p.turnId!==op.turn)) return;
      if (Number.isSafeInteger(count) && count>0) {
        usage.set(id,count);
        if (op?.finish) op.after=count;
        if (usage.size>2048) usage.delete(usage.keys().next().value);
      }
    }
    if (method==="thread/closed" && !op) usage.delete(id);
    if (!op) return;
    if (method==="thread/closed" || (method==="thread/status/changed" && p.status?.type==="notLoaded")) op.unloaded=true;
    if (!op.finish) return;
    if (method==="turn/started") {
      if (op.turn && op.turn!==p.turn?.id) return op.finish(false);
      op.turn=p.turn?.id;
    }
    if (method==="thread/compacted" || (method==="item/completed" && p.item?.type==="contextCompaction"))
      op.compacted=p.turnId;
    if (method==="turn/completed" && op.turn && p.turn?.id===op.turn)
      op.finish(p.turn.status==="completed" && !p.turn.error && op.compacted===op.turn);
  }
  async function idle(threadId,expected) {
    const {thread} = await rpc("thread/read",{threadId,includeTurns:false});
    if (thread?.id===threadId && thread.modelProvider==="cca_managed" && thread.status?.type==="active") {
      // Desktop collapses RPC errors into a generic model-settings toast.
      // A missing bridge must never unblock the switch or cancel the turn.
      try { Promise.resolve(onGenerating?.(threadId)).catch(()=>{}); } catch {}
      throw Error("正在回复，请等待本轮结束后再切换模型。");
    }
    if (thread?.id!==threadId || thread.ephemeral!==false || !thread.path ||
        thread.modelProvider!=="cca_managed" || thread.status?.type!=="idle" ||
        thread.model!==expected || thread.attachedToThreadId) busy();
    for (const method of ["thread/queue/list","thread/backgroundTerminals/list"]) {
      const page = await rpc(method,{threadId,limit:1});
      if (!Array.isArray(page?.data) || page.data.length || page.nextCursor!=null) busy();
    }
    return thread;
  }
  async function compact(threadId,op,limit) {
    const before=usage.get(threadId);
    if (__ccaShared.fitsTargetWindow(before,limit)) return;
    if (!before) throw Error("无法确认当前上下文用量，请先用原模型压缩。");
    let timer;
    const completed = new Promise(resolve=>{
      op.finish=resolve;
    });
    const deadline=new Promise(resolve=>{timer=setTimeout(()=>resolve(false),timeout);});
    try {
      const ok = await Promise.race([
        rpc("thread/compact/start",{threadId}).then(()=>completed),
        deadline,
      ]);
      if (!ok || !__ccaShared.fitsTargetWindow(op.after,limit)) throw Error();
    } catch {
      usage.set(threadId,before);
      throw Error("压缩未完成或上下文仍过长，已保留原模型。");
    }
    finally { clearTimeout(timer); op.finish=null; }
  }
  async function switchTo(threadId,prior,target,catalog) {
    if (locks.has(threadId)) busy();
    const op={};
    locks.set(threadId,op);
    try {
      const old=catalog.routes.get(prior.model);
      if (!old || fingerprint(old.key)!==prior.key)
        throw Error("密钥分组已变化，请重新打开会话。");
      const thread=await idle(threadId,prior.model);
      if (target.context && (!prior.context || target.context<prior.context))
        await compact(threadId,op,target.context);
      const fresh=await readCatalog();
      const row=fresh?.routes.get(target.model);
      if (!row || fingerprint(row.key)!==target.key || fresh.routes.get(prior.model)?.key!==old.key ||
          fresh.baseUrl!==catalog.baseUrl || fresh.revision!==catalog.revision || row.context!==catalog.routes.get(target.model).context)
        throw Error("线路已变化，未切换模型。");
      const latest=await idle(threadId,prior.model);
      if (!sameFile(latest.path,thread.path)) busy();
      async function reopen(binding,route) {
        const r=await resume(threadId,binding,route,fresh);
        if (r?.thread?.id!==threadId || !sameFile(r.thread.path,thread.path) || r.model!==binding.model ||
            r.modelProvider!=="cca_managed" || r.thread.status?.type!=="idle") throw Error();
      }
      const release=()=>rpc("thread/unsubscribe",{threadId});
      op.unloaded=false;
      uncertain.add(threadId);
      if ((await release())?.status!=="unsubscribed") busy();
      try {
        await reopen(target,row);
        if (!op.unloaded) throw Error();
        uncertain.delete(threadId);
      } catch {
        try {
          const now=await rpc("thread/read",{threadId,includeTurns:false});
          if (now.thread?.status?.type==="idle" && now.thread.model===target.model) {
            await idle(threadId,target.model);
            op.unloaded=false;
            if ((await release())?.status!=="unsubscribed") busy();
          } else if (now.thread?.status?.type==="notLoaded") op.unloaded=true;
          else if (now.thread?.status?.type!=="idle" || now.thread.model!==prior.model) busy();
          await reopen(prior,old);
          if (!op.unloaded && now.thread.model!==prior.model) throw Error();
          uncertain.delete(threadId);
        } catch { throw Error("切换结果未确认，未发送消息。请重新打开原会话。"); }
        throw Error("切换失败，已恢复原模型，未发送消息。");
      }
    } finally { locks.delete(threadId); }
  }
  return {observe,switchTo,busy:id=>locks.has(id),uncertain};
}

// Probe every write before wrapping the first method. A sealed host or a
// getter-only shim must not leave a half-installed thread route.
function canWrap(target,name,optional=false) {
  try {
    for (let owner=target;owner;owner=Object.getPrototypeOf(owner)) {
      const descriptor=Object.getOwnPropertyDescriptor(owner,name);
      if (!descriptor) continue;
      return descriptor.writable===true && (owner===target || Object.isExtensible(target)) &&
        (typeof descriptor.value==="function" || (optional && descriptor.value==null));
    }
    return optional && Object.isExtensible(target);
  } catch { return false; }
}

// An older host can persist its global default just by opening a newer
// thread. Keep a bounded, one-use hint for that exact downgrade. The file
// contains only hashes, never thread IDs, messages, paths or credentials.
function nativeEffortHints(home) {
  const hash=value=>require("node:crypto").createHash("sha256").update(JSON.stringify(value)).digest("hex");
  const special=["ultra","persistent"];
  let queue=Promise.resolve();
  async function change(id, state) {
    const file=path.join(home ?? codexHome(),".cca-native-efforts.json");
    const key=hash(id);
    let entries=[];
    try {
      entries=JSON.parse(await tinyFile(file,20000));
      if (!Array.isArray(entries) || entries.some(s=>typeof s!=="string" || !/^[a-f0-9]{128}$/.test(s))) return;
    } catch (e) { if (e.code!=="ENOENT") return; }
    const previous=entries.find(s=>s.startsWith(key));
    let next,restore;
    if (state && Number.isSafeInteger(state.recency)) {
      const {model,recency,saved,fallback,levels}=state;
      const stamp=(level,applied)=>key+hash([id,model,recency,fallback,level,applied]);
      if (special.includes(saved) && !levels?.has(saved)) {
        next=stamp(saved,levels?.size ? fallback : "medium");
      } else if (previous) {
        const original=special.find(level=>stamp(level,saved)===previous);
        if (original && levels?.has(original)) restore=original;
        else if (original) next=previous;
      }
    }
    if (next===previous) return next ? {downgraded:true} : undefined;
    entries=entries.filter(s=>!s.startsWith(key));
    if (next) entries.push(next);
    const tmp=file+"."+randomBytes(8).toString("hex");
    await fs.writeFile(tmp,JSON.stringify(entries.slice(-128)),{flag:"wx",mode:0o600});
    try { await fs.rename(tmp,file); }
    finally { await fs.unlink(tmp).catch(()=>{}); }
    return {restore,downgraded:!!next};
  }
  return (id,state)=>{
    queue=queue.then(()=>change(id,state)).catch(()=>undefined);
    return queue;
  };
}

// Bind a provider only at a native thread boundary. Never mutate a queued
// renderer request or the shared provider, even while two windows start.
function installThreadRoutes(local, readCatalog, onGenerating) {
  let finalizer, queue;
  try {
    finalizer = local?.threadStartPreparation;
    queue = local?.clientRequestQueue?.options;
  } catch { return false; }
  if (!queue || !canWrap(finalizer,"prepare") || !canWrap(queue,"prepareDesktopRequest",true) ||
      !canWrap(local,"routeIncomingMessage") || !canWrap(local,"sendInternalRequest") ||
      !__ccaShared.supportsMethods(local,["sendAppServerRequest"]) || modelListConnections.has(local)) return false;
  const opening = new Set(["thread/start","thread/resume","thread/fork"]);
  const updates = new Set(["turn/start","thread/settings/update","turn/settings/update"]);
  const pending = new Map(), sessions = new Map();
  const hint=nativeEffortHints();
  const delegation=createCodexDelegation(async cwd=>{
    const result=await local.sendAppServerRequest("config/read",{cwd,includeLayers:false});
    return result?.config && delegationPreferences(result.config);
  });
  const restart = () => { throw Error("无法确定当前会话的密钥，请重新打开会话。"); };
  const modelOf = p => p.collaborationMode?.settings?.model || p.model || p.config?.model;
  const fingerprint = key => require("node:crypto").createHash("sha256").update(key).digest("hex");
  function remember(map,id,value) {
    map.set(id,value);
    if (map.size>2048) map.delete(map.keys().next().value);
  }
  async function stage(req, prewarm=false) {
    const p = req?.params;
    if (!p || req.id == null || (!opening.has(req.method) && !updates.has(req.method))) return req;
    const id = String(req.id);
    pending.delete(id);
    if (p.modelProvider != null && p.modelProvider !== "cca_managed") return req;
    if (handoff.uncertain.has(p.threadId) && req.method!=="thread/resume") restart();
    const prior = handoff.uncertain.has(p.threadId) ? undefined : sessions.get(p.threadId);
    if (handoff.busy(p.threadId)) throw Error("当前会话正在切换模型，请稍后重试。");
    if (updates.has(req.method) && prior?.downgraded) {
      await hint(p.threadId);
      if (handoff.busy(p.threadId) || sessions.get(p.threadId)!==prior) restart();
      delete prior.downgraded;
    }
    const same=prior && (!modelOf(p) || modelOf(p)===prior.model);
    if (updates.has(req.method) && same && req.method!=="turn/start") {
      remember(pending,id,{method:req.method,binding:prior,row:{id:prior.model,efforts:prior.efforts},threadId:p.threadId});
      return req;
    }
    if (updates.has(req.method) && !prior && !modelOf(p)) return req;
    let catalog;
    try { catalog = await readCatalog(); } catch { /* handled below */ }
    if (handoff.busy(p.threadId) || (prior && sessions.get(p.threadId)!==prior)) restart();
    if (same && req.method==="turn/start") {
      // Revalidate both single and grouped sessions against discovery's
      // existing cache. Revocation must not migrate a live thread to a new key.
      const current=catalog?.routes.get(prior.model);
      if (!current || fingerprint(current.key)!==prior.key || catalog.baseUrl!==prior.baseUrl)
        throw Error("原模型的密钥分组不可用，请稍后重试。");
    }
    if (!catalog) {
      if (prior && modelOf(p) && modelOf(p)!==prior.model) restart();
      return req;
    }
    // A speculative blank thread would be bound to the primary provider
    // before the user has picked a model. Let Desktop start it on demand.
    if (prewarm && req.method==="thread/start" && catalog.groups.length>1)
      throw Error("请在选定模型后创建会话。");
    let model = modelOf(p) || prior?.model;
    let savedEffort,recency,cwd=p.cwd ?? prior?.cwd;
    if (p.threadId && (req.method==="thread/resume" || (!prior && req.method==="thread/fork"))) {
      // Resumes often omit the model. Do not silently use the current default
      // for a thread created with a different group before a restart. Desktop
      // may resume twice, and the saved effort can change between requests.
      let thread;
      try { thread = (await local.sendAppServerRequest("thread/read",{threadId:p.threadId,includeTurns:false}))?.thread; }
      catch { /* Native resume can still diagnose incomplete history. */ }
      if (handoff.busy(p.threadId) || (prior && sessions.get(p.threadId)!==prior)) restart();
      if (thread?.modelProvider && thread.modelProvider!=="cca_managed") return req;
      model ||= thread?.model;
      cwd ??= thread?.cwd;
      // Native resume otherwise applies the global effort, even for a thread
      // whose last model and effort were both persisted by the app-server.
      if (req.method==="thread/resume" && thread?.id===p.threadId && thread.modelProvider==="cca_managed" &&
          !p.history && (!p.path || p.path===thread.path) && model===thread.model) {
        savedEffort=thread.reasoningEffort;
        recency=thread.recencyAt;
      }
      if (!model) {
        if (catalog.groups.length>1) throw Error("无法确认原会话模型，请先选择模型。");
        return req;
      }
    }
    model ||= catalog.selected;
    const row = catalog.routes.get(model);
    if (!row) {
      if (prior || catalog.groups.length>1) restart();
      return req;
    }
    // Native GPT levels such as Persistent are session preferences, not
    // Responses wire values. Let this host translate only levels it offers
    // for this exact model. Before the first list, retain legacy Ultra support.
    const nativeLevels = modelListConnections.get(local);
    const unrestricted = /^gpt-\d/.test(row.id) && !row.declaredEfforts && !row.efforts.length && row.thinking!==false;
    const levels=nativeLevels?.get(row.id);
    let downgraded=false;
    if (unrestricted && nativeLevels && Number.isSafeInteger(recency)) {
      const explicit=p.config?.model_reasoning_effort ?? p.effort ?? p.collaborationMode?.settings?.reasoning_effort;
      const result=await hint(p.threadId,explicit==null
        ? {model,recency,saved:savedEffort,fallback:catalog.effort,levels} : undefined);
      if (handoff.busy(p.threadId) || (prior && sessions.get(p.threadId)!==prior)) restart();
      if (result?.restore) savedEffort=result.restore;
      downgraded=result?.downgraded;
      // A gateway-only row has no native levels on older builds. Match its
      // picker default instead of silently using a different global level.
      if (downgraded && !levels?.size) savedEffort="medium";
    }
    const nativeEffort = typeof savedEffort==="string" && /^[a-z][a-z0-9_-]{0,31}$/.test(savedEffort) && unrestricted &&
      (nativeLevels ? levels?.has(savedEffort) : savedEffort==="ultra");
    const restoredEffort = nativeEffort || __ccaShared.effortLevels.includes(savedEffort) ? savedEffort : undefined;
    const context = __ccaShared.modelWindow(row.context,catalog.limit,p.config?.model_context_window);
    const binding = {model,key:fingerprint(row.key),context,secondary:row.index!==0,grouped:catalog.groups.length>1,efforts:row.efforts,
      options:prior?.options,effort:__ccaShared.compatibleEffort(row.efforts,
        p.collaborationMode?.settings?.reasoning_effort ?? p.effort ?? prior?.effort ?? catalog.effort)};
    if (downgraded) binding.downgraded=true;
    binding.baseUrl=catalog.baseUrl;
    binding.cwd=cwd;
    // Carry only the user's delegation overrides across a private re-open.
    // In particular, never retain provider credentials or a past turn's effort.
    binding.overrides=updates.has(req.method) ? prior?.overrides :
      Object.fromEntries(Object.entries(p.config ?? {}).filter(([key])=>
        /^(?:model_catalog_json|model_instructions_file|agents|features|profile)(?:\.|$)/.test(key)));
    binding.scope=await delegation.plan(catalog,row,cwd,binding.overrides,p.threadId);
    if (handoff.busy(p.threadId) || (prior && sessions.get(p.threadId)!==prior)) restart();
    if (prior && req.method !== "thread/fork") {
      const changed=binding.scope.id!==prior.scope.id;
      if (prior.key!==binding.key || (context && (!prior.context || context<prior.context)) ||
          (changed && updates.has(req.method))) {
        if (!["turn/start","thread/settings/update"].includes(req.method) ||
            [...pending.values()].some(v=>v.threadId===p.threadId)) restart();
        await handoff.switchTo(p.threadId,prior,binding,catalog);
        remember(sessions,p.threadId,binding);
      } else if (updates.has(req.method)) binding.context = prior.context;
      else if (changed) binding.scope=prior.scope; // Loaded resumes ignore overrides. Rebind on next turn.
    } else if (updates.has(req.method) && row.index) restart();
    const {baseUrl,limit,effort} = catalog;
    remember(pending,id,{method:req.method,binding,row,catalog:{baseUrl,limit,effort},restoredEffort,threadId:p.threadId});
    return req;
  }
  const prepare = finalizer.prepare;
  finalizer.prepare = function(req,...args) {
    const native = prepare.call(this,req,...args);
    const entry = pending.get(String(native.id));
    if (!entry || entry.method!==native.method) return native;
    if (entry.sent) restart();
    const {binding,row,catalog} = entry, p = {...native.params};
    if (p.threadId!==entry.threadId || (modelOf(p) && modelOf(p)!==row.id) ||
        (p.modelProvider!=null && p.modelProvider!=="cca_managed")) restart();
    const effort = value => __ccaShared.compatibleEffort(row.efforts,value);
    if (opening.has(native.method)) {
      binding.options = Object.fromEntries(["approvalPolicy","approvalsReviewer","cwd","permissions","sandbox",
        "runtimeWorkspaceRoots","personality","serviceTier","developerInstructions","baseInstructions","environments"]
        .filter(k=>p[k]!=null).map(k=>[k,p[k]]));
      const config = {...(entry.private && binding.overrides),...p.config};
      if (binding.scope.config.model_catalog_json && config.model_catalog_json!=null) restart();
      Object.assign(config,binding.scope.config);
      if (row.index || entry.private) {
        if (Object.keys(config).some(k=>/^(?:model_provider|profile|model_providers)(?:\.|$)/.test(k))) restart();
        config.model_providers = {cca_managed:{
          name:"CCA-App-Manager",base_url:catalog.baseUrl,wire_api:"responses",requires_openai_auth:false,
          experimental_bearer_token:row.key,
        }};
        p.modelProvider = "cca_managed";
        if (native.method==="thread/start") p.allowProviderModelFallback = false;
      }
      p.model = row.id;
      const limits = [row.context,config.model_context_window,catalog.limit].filter(n=>Number.isSafeInteger(n)&&n>0);
      if (limits.length) binding.context = config.model_context_window = Math.min(...limits);
      const level = effort(config.model_reasoning_effort ?? entry.restoredEffort ?? catalog.effort);
      if ((row.efforts.length || entry.restoredEffort) && level) config.model_reasoning_effort = level;
      binding.effort = config.model_reasoning_effort;
      p.config = config;
    } else {
      if (p.effort != null) p.effort = effort(p.effort);
      const settings = p.collaborationMode?.settings;
      if (settings?.reasoning_effort != null) p.collaborationMode = {...p.collaborationMode,
        settings:{...settings,reasoning_effort:effort(settings.reasoning_effort)}};
      const applied = p.collaborationMode?.settings?.reasoning_effort ?? p.effort;
      if (applied!=null && applied!==binding.effort) entry.binding={...binding,effort:applied};
    }
    // Retain only the non-secret session binding while awaiting the reply.
    entry.row = {id:row.id,efforts:row.efforts};
    entry.sent = true;
    return {...native,params:p};
  };
  const desktop = queue.prepareDesktopRequest;
  queue.prepareDesktopRequest = function(req,...args) {
    const prepared=desktop?.call(this,req,...args);
    // The host tests for a synchronous nullish return *before* awaiting.
    // Promise<undefined> would replace account/read and other RPCs with
    // undefined instead of leaving the original request in the queue.
    if (!opening.has(req?.method) && !updates.has(req?.method)) return prepared;
    return Promise.resolve(prepared ?? req).then(value=>stage(value,args[0]===true));
  };
  const send = local.sendInternalRequest;
  const handoff=createThreadHandoff({
    rpc:(method,params)=>local.sendAppServerRequest(method,params),readCatalog,fingerprint,onGenerating,
    async resume(threadId,binding,row,catalog) {
      const scope=await delegation.plan(catalog,row,binding.cwd,binding.overrides,threadId);
      if (scope.id!==binding.scope.id) throw Error("可用模型或角色已变化，请重试。");
      const id="cca-resume-"+require("node:crypto").randomUUID();
      const config={};
      if (binding.context) config.model_context_window=binding.context;
      if (binding.effort) config.model_reasoning_effort=binding.effort;
      remember(pending,id,{method:"thread/resume",binding,row,catalog,threadId,private:true});
      try {
        const reply=await send.call(local,{id,method:"thread/resume",params:{...binding.options,
          threadId,model:binding.model,modelProvider:"cca_managed",excludeTurns:true,config}});
        if (reply?.error) throw Error();
        if (reply?.result?.thread?.id===threadId) delegation.applied(threadId,binding.scope);
        return reply?.result;
      } finally { pending.delete(id); }
    },
  });
  local.sendInternalRequest = function(req,...args) {
    if (!opening.has(req?.method) && !updates.has(req?.method)) return send.call(this,req,...args);
    return stage(req).then(()=>send.call(this,req,...args)).catch(error=>{
      pending.delete(String(req.id));
      throw error;
    });
  };
  const incoming = local.routeIncomingMessage;
  local.routeIncomingMessage = function(response,...args) {
    handoff.observe(response);
    const id = String(response?.id), entry = pending.get(id);
    if (entry && response?.method==null) {
      pending.delete(id);
      const thread = response.result?.thread?.id;
      if (!response.error && entry.sent && !entry.private) {
        if (opening.has(entry.method) && thread) {
          if (entry.method==="thread/resume" && handoff.uncertain.has(thread)) {
            if (response.result.model!==entry.binding.model || response.result.modelProvider!=="cca_managed") return incoming.call(this,response,...args);
            handoff.uncertain.delete(thread);
          }
          entry.binding.cwd ??= response.result.thread.cwd;
          delegation.applied(thread,entry.binding.scope);
          remember(sessions,thread,entry.binding);
        }
        else if (updates.has(entry.method) && entry.threadId) remember(sessions,entry.threadId,entry.binding);
      }
    }
    if (response?.method==="thread/closed" && !handoff.busy(response.params?.threadId)) sessions.delete(response.params?.threadId);
    return incoming.call(this,response,...args);
  };
  return true;
}

// Only fill missing Responses metadata for known model families. Apply it
// before grouping so the picker, handoff, resume and turns see the same list.
function codexModel(row) {
  if (row.thinking===false) return {...row,efforts:["none"]};
  if (row.declaredEfforts) return row;
  const standard = ["low","medium","high"];
  const match = /^claude-(fable|opus|sonnet|haiku)-(\d+)(?:[.-](\d{1,2}))?(?:-\d{8})?$/.exec(row.id);
  let levels;
  if (match) {
    // https://platform.claude.com/docs/en/build-with-claude/effort
    const [,family,major,minor] = match;
    if (+major>=5 || (+major===4 && +minor>=7)) levels=[...standard,"xhigh","max"];
    else if (+major===4 && +minor===6 && ["opus","sonnet"].includes(family)) levels=[...standard,"max"];
    else if (+major===4 && +minor===5 && family==="opus") levels=standard;
    else if (+major<=4) levels=[];
  } else if (row.id==="gemini-4-carbon") levels=standard;
  else if (/^gemini-4-(?:hydrogen|helium|neon)$/.test(row.id)) levels=[...standard,"xhigh"];
  if (!levels) return row;
  return {...row,efforts:row.efforts.length ? levels.filter(level=>row.efforts.includes(level)) : levels};
}

function codexModelName(id, nativeName) {
  const name = nativeName && nativeName!==id ? nativeName : __ccaShared.modelDisplayName(id);
  if (!/^gpt-\d/.test(id) || typeof name!=="string") return name;
  // Gateway mode strips an ASCII "GPT-" from both picker and composer.
  // Keep the brand joined to the version with a nonbreaking hyphen in
  // display text only. Do not change the slug or replace custom names.
  const label = name.toLowerCase()===id ? __ccaShared.modelDisplayName(id) : name;
  return label.replace(/^(?:gpt[ -])?(?=\d)/i,"GPT\u2011");
}

// Only successful local results can be projected. Authentication, transport,
// errors and non-gateway providers stay with the host.
// Only the unmodified host list can vouch for client-specific levels. Scope
// the snapshot to the connection so a downgrade cannot inherit newer levels.
const modelListConnections = new WeakMap();
// Delivery is synchronous in both the browser and utility hosts. Bind a
// queued projection to the physical files observed at dispatch, including
// the privacy guard. No credential value is read into this generation.
function modelDeliveryStamp() {
  try {
    const host=require("node:fs");
    if (typeof host.lstatSync !== "function") return {scope:modelDeliveryEpoch};
    const root=path.join(process.env.LOCALAPPDATA,PRIVACY_STATE.dirName);
    const targets=routeWatchTargets();
    const names=[path.join(root,PRIVACY_STATE.modeFile),path.join(root,PRIVACY_STATE.guardFile),
      path.join(targets[0][0],"auth.json")];
    if (targets[1]) for (const file of ["current.json","pending.json","library-publish.json"])
      names.push(path.join(targets[1][0],file));
    function stamp(name) {
      try {
        const info=host.lstatSync(name,{bigint:true});
        if (!info.isFile()) throw Error("route changed");
        return [info.dev,info.ino,info.size,info.ctimeNs,info.mtimeNs].join(",");
      } catch (error) {
        if (error.code==="ENOENT") return "-";
        throw error;
      }
    }
    return {scope:modelDeliveryEpoch+":"+names.map(stamp).join("/"),
      config:stamp(path.join(targets[0][0],"config.toml"))};
  } catch { return null; }
}

function installModelList(local, readCatalog) {
  if (!canWrap(local,"sendInternalRequest") || modelListConnections.has(local)) return;
  modelListConnections.set(local,null);
  const eligible = req => req?.method === "model/list" && req.params?.cursor == null &&
    (req.params?.modelProvider == null || req.params.modelProvider === "cca_managed");
  const prepare = async req => {
    try {
      // Two startup writes to config.toml can straddle successive reads.
      // Allow one stable read after both, but never retag stale rows or
      // retry across an auth, privacy or account change.
      let generation=modelDeliveryStamp();
      for (let attempt=0; generation && attempt<3; attempt++) {
        const catalog=await readCatalog();
        if (!catalog?.rows.length || catalog.rows.length > (req.params?.limit ?? Infinity)) return;
        const latest=modelDeliveryStamp();
        if (generation.scope!==latest?.scope) return;
        if (generation.config===latest.config) return {catalog,generation};
        generation=latest;
      }
    } catch { /* Use native models when the credential or network is unavailable. */ }
  };
  function project(response, catalog) {
    const result = response?.result;
    modelListConnections.set(local,new Map());
    if (!catalog || response?.error || !Array.isArray(result?.data) || result.nextCursor != null) return response;
    // A new native row or effort schema may carry required fields that we
    // cannot recreate. Leave the entire page intact, including future fields.
    if (result.data.some(row=>typeof row?.model!=="string" ||
        (row.supportedReasoningEfforts!=null && (!Array.isArray(row.supportedReasoningEfforts) ||
          row.supportedReasoningEfforts.some(item=>typeof item?.reasoningEffort!=="string"))))) return response;
    const current = catalog.selected || catalog.rows[0].id;
    if (!catalog.rows.some(row => row.id === current) && !catalog.primaryMissing) return response;
    const nativeLevels=new Map();
    const data = __ccaShared.orderedModels(catalog.rows,"codex").map(({id, efforts, thinking, declaredEfforts}) => {
      const original = result.data.find(m=>m?.model===id);
      if (original) {
        if (Array.isArray(original.supportedReasoningEfforts))
          nativeLevels.set(id,new Set(original.supportedReasoningEfforts.map(item=>item.reasoningEffort)));
        const projected={...original,isDefault:id===current,displayName:codexModelName(id,original.displayName)};
        // Missing metadata does not revoke native capabilities. Conversely,
        // an empty intersection must not reinstate every native effort.
        if (thinking===false || ((declaredEfforts || efforts.length) && Array.isArray(original.supportedReasoningEfforts))) {
          const allowed=(original.supportedReasoningEfforts || []).filter(item=>efforts.includes(item.reasoningEffort));
          projected.supportedReasoningEfforts=allowed;
          const levels=efforts.filter(level=>allowed.some(item=>item.reasoningEffort===level));
          projected.defaultReasoningEffort=__ccaShared.compatibleEffort(levels.length ? levels : efforts,
            original.defaultReasoningEffort) ?? "medium";
        }
        return projected;
      }
      return {
        id, model:id, displayName:codexModelName(id), description:"CCA-App-Manager", hidden:false,
        isDefault:id===current, inputModalities:["text"],
        defaultReasoningEffort:efforts.includes("medium") ? "medium" : efforts[0] ?? "medium",
        supportedReasoningEfforts:efforts.map(level=>({reasoningEffort:level,description:level})),
      };
    });
    modelListConnections.set(local,nativeLevels);
    return {...response,result:{...result,data}};
  }
  const internal = local.sendInternalRequest;
  local.sendInternalRequest = function(req,...args) {
    if (!eligible(req)) return internal.call(this,req,...args);
    return internal.call(this,req,...args).then(async response =>
      Array.isArray(response?.result?.data) && response.result.nextCursor == null
        ? project(response,(await prepare(req))?.catalog) : response);
  };
  // Window and host requests use the native request queue rather than
  // sendInternalRequest. Bind by request identity, never by a reusable RPC id.
  let queue;
  try { queue=local.clientRequestQueue; } catch { return; }
  if (!__ccaShared.supportsMethods(queue,["get"]) || !canWrap(local,"routeIncomingMessage") ||
      !canWrap(queue,"enqueueDestination")) return;
  const deliver = local.routeIncomingMessage;
  const catalogs = new WeakMap();
  const enqueue = queue.enqueueDestination;
  queue.enqueueDestination = function(destination,req,prewarm,schedule,options,...args) {
    if (!eligible(req) || !options) return enqueue.apply(this,arguments);
    // Register immediately so that cancellation and duplicate-ID handling
    // still work while the catalog is loading.
    const dispatchBarrier = Promise.resolve(options.dispatchBarrier).then(async()=>{
      const prepared=await prepare(req);
      if (prepared) catalogs.set(req,prepared);
    });
    return enqueue.call(this,destination,req,prewarm,schedule,{...options,dispatchBarrier},...args);
  };
  local.routeIncomingMessage = function(response,...args) {
    if (response?.id != null && Array.isArray(response.result?.data)) {
      const pending = queue.get(String(response.id));
      if (pending?.method === "model/list") {
        const queued=catalogs.get(pending.request);
        catalogs.delete(pending.request);
        const latest=queued && modelDeliveryStamp();
        if (latest && queued.generation.scope===latest.scope && queued.generation.config===latest.config)
          response=project(response,queued.catalog);
      }
    }
    return deliver.call(this,response,...args);
  };
}

function modelListReader(readCatalog, enabled) {
  return async () => {
    const catalog = await readCatalog(true);
    if (!catalog) return;
    const rows = [...catalog.routes.values()].filter(r=>!r.index || enabled);
    return {rows,selected:catalog.selected,primaryMissing:!catalog.groups[0]?.length};
  };
}

// The split desktop keeps credential storage in main, while the local utility
// owns both the renderer request queue and internal calls. Use its existing
// private desktop RPC. Never send credentials in a model/list response.
function installModelHost(local, desktop) {
  if (!__ccaShared.supportsMethods(desktop,["ccaModelCatalog","ccaModelReady"]) ||
      modelListConnections.has(local)) return;
  const read = async listOnly => {
    const data = await desktop.ccaModelCatalog(listOnly === true);
    if (!data) return;
    const {rows,keys,...meta} = data;
    return {...meta,routes:new Map(rows.map(row=>[row.id,{...row,key:keys?.[row.index]}]))};
  };
  const enabled = installThreadRoutes(local,read,id=>desktop.ccaModelBusy(id));
  installModelList(local,modelListReader(read,enabled));
  if (enabled) desktop.ccaModelReady().catch(()=>{});
}

// Supply a default to the native picker, never a persisted user preference.
// Its own settings UI still owns all writes, including an explicit opt-out.
function installEffortDefault(store) {
  const key="enabled-reasoning-efforts";
  if (!__ccaShared.supportsMethods(store,["get","getEffective","notifyChangeListeners"]) ||
      !canWrap(store,"getEffective")) return;
  let available=false;
  const read=store.getEffective;
  try {
    store.getEffective=function(name,...args) {
      const value=read.call(this,name,...args);
      if (name!==key || !available || this.configClient?.config?.model_provider!=="cca_managed" ||
          this.get(key)!==undefined || !this.desktopConfig || Object.hasOwn(this.desktopConfig,key) ||
          !Array.isArray(value) || value.includes("max")) return value;
      return [...value,"max"];
    };
  } catch { return; }
  return (catalog,grouped)=>{
    const show=!!catalog && [...catalog.routes.values()].some(row=>(!row.index || grouped) && row.efforts.includes("max"));
    if (available===show) return;
    available=show;
    try {
      if (store.get(key)===undefined) store.notifyChangeListeners(key);
    } catch { /* Optional native settings integration. */ }
  };
}

function install(getLocalConnection, rawPolicy, modelRequest, settingsStore) {
  if (rawPolicy.routeSwitch) {
    try {
      require("./cca-route-switch.cjs").install({
        ipcMain, getLocalConnection, trustedWindow, privacyHidden,
        policy: { ...rawPolicy.routeSwitch, codexProviderName: rawPolicy.brandName },
        exchange: require("./cca-route-switch.node").exchange,
      });
    } catch {
      __ccaShared.registerIpc(ipcMain,"cca:codex-route:switch", () => ({ status: "unavailable" }));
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
  const validation = allowedUrl(rawPolicy.validation, fixture);
  const validationProtocol = rawPolicy.validationProtocol;
  const modelOrigin = rawPolicy.managedModelDiscovery && __ccaShared.modelOrigin(validation.href);
  const allowLocal = rawPolicy.allowCustomEndpoints === true || rawPolicy.routeSwitch?.allowCustomEndpoints === true;
  let reloadRequired=false;
  async function reconnectAfterEdit() {
    const local=getLocalConnection();
    if (typeof local?.restart!=="function") return false;
    // No batchWrite here. The guarded native transaction has already committed
    // the user's TOML, and the client can hold an earlier config in memory.
    let timer;
    const timeout = new Promise((_,reject)=>{
      timer=setTimeout(()=>reject(Error("timeout")),8000);
      timer.unref?.();
    });
    const verify = async () => {
      await local.restart({intent:"restart"});
      if (local!==getLocalConnection() || local.getConnectionState()!=="connected") return false;
      const reply=await local.sendAppServerRequest("config/read",{includeLayers:false});
      const config=reply?.config;
      const active=activeManagedRoute(config,validation.origin,fixture,allowLocal);
      if (!active?.token || !config.model || local!==getLocalConnection()) return false;
      const catalog=await local.sendAppServerRequest("modelProvider/list",{});
      return catalog?.defaultProviderId==="cca_managed" &&
        await __ccaShared.confirmCodexRoute(rawPolicy.balanceHelper,require,process.platform,
          active.baseUrl,config.model,active.token) &&
        local===getLocalConnection() && local.getConnectionState()==="connected";
    };
    try { return await Promise.race([verify(),timeout]); }
    catch { return false; }
    finally { clearTimeout(timer); }
  }
  let startupReceipt;
  const editKey = __ccaShared.createKeyEditor("codex", rawPolicy.balanceHelper, require, process.platform, verification,
    () => modelOrigin && "responses", () => {
      startupReceipt=Promise.resolve().then(reconnectAfterEdit).catch(()=>false).then(confirmed=>{
        reloadRequired=!confirmed;
      });
    });
  let rejected = false;
  const displayedAccounts = new WeakMap();
  let credit = null;
  let reading = null;
  let attempted = -Infinity;
  async function savedBalance(event, reason, withSchedule) {
    if (!savedBalanceEnabled || await privacyHidden()) { credit = null; return null; }
    if (allowLocal) {
      const config = await snapshot(getLocalConnection(), AbortSignal.timeout(2500));
      if (!config || __ccaShared.localGatewayUrl(config.model_providers?.cca_managed?.base_url)) {
        credit = null;
        return null;
      }
    }
    // Keep the throttle here so all renderer windows share the same clock,
    // including when a previous lookup failed or an old panel was destroyed.
    const interval = BALANCE_INTERVALS[reason] ?? BALANCE_INTERVALS.auto;
    if (!reading && performance.now() - attempted >= interval) {
      attempted = performance.now();
      reading = readSavedBalance(rawPolicy.balanceHelper, reason).catch(() => null).then(value => {
        rejected = value?.keyStatus === "invalid";
        if (rejected) verification.reset();
        if (!/^[a-f0-9]{64}$/.test(value?.identity)) { credit = null; return; }
        const amount=__ccaShared.money(value);
        if (amount) {
          credit = { identity: value.identity, display: {...amount,updatedAt: Date.now()} };
        } else if (credit?.identity !== value.identity || value.amountCny!==null) credit = null;
      }).finally(() => { reading = null; });
    }
    if (reading) await reading;
    if (await privacyHidden()) { credit = null; return null; }
    if (!trustedWindow(event)) return null;
    if (credit) displayedAccounts.set(event.sender, credit.identity);
    const display = rejected ? { keyStatus: "invalid" } :
      credit?.display ?? null;
    return withSchedule ? __ccaShared.balanceWithSchedule(display, performance.now() - attempted) : display;
  }
  let editGroups;
  if (!fixture && modelOrigin) {
    const updateEffortDefault=installEffortDefault(settingsStore);
    const router = __ccaShared.createModelRouter(require,"codex",require("electron"),modelRequest,
      {url:validation.href,validationProtocol},brandName,
      rows=>rows.map(codexModel));
    let local;
    try { local = getLocalConnection(); } catch { /* Native picker remains available. */ }
    let pickerStartupDeadline;
    async function current(forPicker = false) {
      if (await privacyHidden()) return;
      // The first successful config/read can still precede startup writes.
      // Two slow reads may consume the first 15s before the config settles.
      // Bound each read to 15s and share a single 30s startup window across
      // re-projections. Never renew it on a retry or for a chat request.
      let timeout = 2500;
      if (forPicker) {
        const now = performance.now();
        pickerStartupDeadline ??= now + 30000;
        timeout = Math.max(timeout, Math.min(15000, Math.ceil(pickerStartupDeadline - now)));
      }
      const config = await snapshot(local, AbortSignal.timeout(timeout));
      const route = activeManagedRoute(config, validation.origin, false);
      if (route?.token && __ccaShared.isManagedBase(route.baseUrl,modelOrigin))
        return {...route,protocol:"responses",selected:config.model,limit:config.model_context_window,effort:config.model_reasoning_effort,
          delegation:delegationPreferences(config)};
    }
    async function currentCatalog(listOnly) {
      const route = await current(listOnly === true);
      if (!route) return;
      const catalog = await router.active(route);
      if (!catalog) return;
      const latest = await current(listOnly === true);
      if (latest?.token !== route.token || latest.baseUrl !== route.baseUrl) return;
      return {...catalog,baseUrl:latest.baseUrl,selected:latest.selected,limit:latest.limit,effort:latest.effort,
        delegation:latest.delegation};
    }
    async function readCatalog(listOnly) {
      const catalog=await currentCatalog(listOnly);
      if (listOnly===true) updateEffortDefault?.(catalog,!!editGroups);
      return catalog;
    }
    function modelBusy(threadId) {
      if (typeof threadId!=="string" || !/^[a-zA-Z0-9_-]{8,128}$/.test(threadId) ||
          local!==getLocalConnection()) return;
      const sender = BrowserWindow.getFocusedWindow()?.webContents;
      if (sender && trustedWindow({sender,senderFrame:sender.mainFrame}))
        sender.send("cca:codex-account:model-busy",threadId);
    }
    const enabled = installThreadRoutes(local,readCatalog,modelBusy);
    const edit = (event,input)=>router.groups(input,async()=>{
      const route = await current();
      if (trustedWindow(event)) return route;
    });
    if (enabled) editGroups = edit;
    let target;
    try { if (!enabled && local?.isLocal) target=local.desktop; } catch { /* Optional desktop endpoint. */ }
    if (__ccaShared.supportsMethods(target,["prepareRequest"]) && Object.isExtensible(target)) {
      // Desktop's RpcTarget exports prototype methods. Keep this extension
      // local to one desktop endpoint, never to the shared remote-host class.
      const bridge = Object.create(Object.getPrototypeOf(target));
      bridge.ccaModelReady = () => { editGroups = edit; };
      bridge.ccaModelBusy = modelBusy;
      bridge.ccaModelCatalog = async listOnly => {
        const catalog = await readCatalog(listOnly);
        if (!catalog) return;
        const {groups,routes,...meta} = catalog;
        const keys = [];
        const rows = [...routes.values()].map(({key,...row})=>{
          if (!listOnly) keys[row.index]=key;
          return row;
        });
        return {...meta,keys,rows,groups:groups.map(g=>({length:g.length}))};
      };
      try { Object.setPrototypeOf(target,bridge); } catch { /* No private model RPC on this host. */ }
    } else installModelList(local,modelListReader(readCatalog,enabled));
  }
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
    validatedKey(await getJson(validation, token, signal, readStatuses, undefined, validationProtocol), format, validationProtocol);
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
    channel: routeChanged, changed: watching => { modelDeliveryEpoch++; return watching; },
  });
  __ccaShared.registerIpc(ipcMain,channel, async (event, action, ...extra) => {
    try {
      if (!trustedWindow(event)) return unavailable();
      if (startupReceipt) {
        await startupReceipt;
        startupReceipt = null;
        if (!trustedWindow(event)) return unavailable();
      }
      if (action === "groups" && editGroups) {
        const reply=await editGroups(event,extra[0]);
        if (reply?.changed) modelDeliveryEpoch++;
        return reply;
      }
      if (action === "edit-key" && savedBalanceEnabled && extra.length === 2) {
        return editKey(extra[0], () => trustedWindow(event), async result => {
          if (reading) await reading;
          attempted = -Infinity;
          verification.reset();
          modelDeliveryEpoch++;
          rejected = false;
          credit = null;
          if (extra[0]==="replace" && result==="replaced") {
            reloadRequired=!await reconnectAfterEdit();
            if (reloadRequired) result="reload";
          }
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
      if (reloadRequired) return unavailable("reload");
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
        const scoped = activeManagedRoute(config, validation.origin, fixture, allowLocal);
        if (scoped?.localGateway) {
          credit = session = accountEvidence = null;
          rejected = false;
          return {mode:"provider",localGateway:true,hidden:true,keyStatus:scoped.token ? "unverified" : "missing"};
        }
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

module.exports = { install, installModelHost, withWindowsMenu };
