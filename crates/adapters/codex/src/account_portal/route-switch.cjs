// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const { randomBytes } = require("node:crypto");
const { homedir } = require("node:os");
const path = require("node:path");

const channel = "cca:codex-route:switch";
const providers = { Official: "openai", Provider: "cca_managed" };
const localThread = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const unavailable = { status: "unavailable" };
const controls = ["model_provider", "model", "profile", "openai_base_url",
  "chatgpt_base_url", "forced_login_method", "model_context_window", "model_auto_compact_token_limit"];

function deadline(promise) {
  let timer;
  return Promise.race([promise, new Promise((_, reject) => {
    timer = setTimeout(reject, 8000);
  })]).finally(() => clearTimeout(timer));
}

function userLayer(reply, home) {
  const layers = reply?.layers;
  if (!Array.isArray(layers)) return null;
  const user = layers.filter(layer => layer.name?.type === "user");
  if (user.length !== 1) return null;
  const base = user[0];
  const file = base.name.file;
  if (base.name.profile != null || typeof file !== "string" || !path.isAbsolute(file) ||
      path.normalize(file).toLowerCase() !== path.join(home, "config.toml").toLowerCase() ||
      typeof base.version !== "string") return null;
  const overriding = layers.some(layer => layer !== base && (
    controls.some(key => layer.config?.[key] != null) ||
    ["openai", "cca_managed"].some(key => layer.config?.model_providers?.[key] != null)
  ));
  if (overriding) return null;
  const chatgptBase = reply.config?.chatgpt_base_url;
  if (chatgptBase != null && (typeof chatgptBase !== "string" ||
      chatgptBase.replace(/\/+$/, "") !== "https://chatgpt.com/backend-api")) return null;
  const provider = reply.config?.model_provider ?? "openai";
  if (!Object.values(providers).includes(provider) ||
      provider !== (base.config?.model_provider ?? "openai")) return null;
  return { file, version: base.version, provider };
}

function install({ ipcMain, getLocalConnection, trustedWindow, privacyHidden, policy, exchange }) {
  const envHome = typeof process.env.CODEX_HOME === "string" ? process.env.CODEX_HOME.trim() : "";
  const home = envHome || path.join(homedir(), ".codex");
  if (!path.isAbsolute(home)) return;
  const absoluteHome = path.resolve(home);
  const call = operation => JSON.parse(exchange(JSON.stringify({ ...policy, home: absoluteHome, operation })));
  let preview, busy = false;
  const connected = local => local?.getConnectionState() === "connected" && local === getLocalConnection();
  const current = async local => {
    if (!connected(local)) return null;
    const reply = await deadline(local.sendAppServerRequest("config/read", { includeLayers: true }));
    return connected(local) ? userLayer(reply, absoluteHome) : null;
  };
  const error = code => {
    if (code === "conflict") return { status: "stale" };
    if (code === "pending" || code === "endpoint" || code === "busy") return { status: code };
    return unavailable;
  };
  const slotForProvider = provider => {
    if (provider === "openai") return "Official";
    if (provider === "cca_managed") return "Provider";
    return null;
  };
  // A blocked conversation has not been resumed. Never stop the shared App
  // Server or fall back to a full history sync for a per-conversation action.
  const threadReviews = new WeakMap();
  const readThread = async (local, threadId) => {
    const reply = await deadline(local.sendAppServerRequest("thread/read", {
      threadId, includeTurns: false,
    }));
    return reply?.thread?.id === threadId ? reply.thread : null;
  };
  const isUnloaded = async (local, threadId) => {
    let cursor;
    const seen = new Set();
    do {
      if (!connected(local) || seen.size >= 32 || seen.has(cursor)) return null;
      seen.add(cursor);
      const page = await deadline(local.sendAppServerRequest("thread/loaded/list", {
        limit: 100, ...(cursor ? { cursor } : {}),
      }));
      if (!Array.isArray(page?.data) || page.data.some(id => typeof id !== "string")) return null;
      if (page.data.includes(threadId)) return false;
      cursor = page.nextCursor;
      if (cursor != null && (typeof cursor !== "string" || !cursor)) return null;
    } while (cursor);
    return true;
  };
  const migrateThread = async (local, event, action, id) => {
    const { sender, senderFrame } = event;
    const review = threadReviews.get(sender);
    const preparing = action === "preview-thread";
    if (!preparing && (!review || review.id !== id || review.frame !== senderFrame)) return unavailable;
    threadReviews.delete(sender);
    if (action === "cancel-thread") return { status: "cancelled" };
    const threadId = preparing ? id : review.threadId;
    if (typeof threadId !== "string" || !localThread.test(threadId)) return unavailable;
    const stale = { status: "stale" };
    const valid = () => connected(local) && trustedWindow(event) && (preparing ||
      (review.local === local && performance.now() < review.until));
    if (!valid()) return stale;
    const config = await current(local);
    if (!config || !valid()) return stale;
    const to = slotForProvider(config.provider);
    if (!preparing && (review.to !== to || review.version !== config.version)) return stale;
    const catalog = await deadline(local.sendAppServerRequest("modelProvider/list", {}));
    if (catalog?.defaultProviderId !== config.provider || !valid()) return stale;
    if (!preparing) {
      const unloaded = await isUnloaded(local, threadId);
      if (unloaded === null) return unavailable;
      if (!unloaded) return { status: "loaded" };
    }
    const thread = await readThread(local, threadId);
    if (!thread || !valid()) return stale;
    const from = slotForProvider(thread.modelProvider);
    if (!from || from === to) return stale;
    if (["idle", "active"].includes(thread.status?.type)) return { status: "loaded" };
    if (thread.status?.type !== "notLoaded") return unavailable;
    const state = call({ kind: "status" });
    if (!state?.value) return error(state?.error);
    if (state.value.recoveryPending) return { status: "pending" };
    if (state.value.slot !== to || !state.value.hasSavedProvider) return stale;
    if (preparing) {
      const token = randomBytes(24).toString("hex");
      threadReviews.set(sender, { id: token, frame: senderFrame, local, threadId, to,
        version: config.version, until: performance.now() + 120000 });
      return { status: "preview", id: token, from, to };
    }
    const synced = call({ kind: "syncThread", threadId, to });
    if (!synced?.value) return error(synced?.error);
    // Once the native write returns, a disconnected client is not proof of
    // failure. In particular, never retry a committed write automatically.
    try {
      const after = await readThread(local, threadId);
      if (synced.value.slot === to && connected(local) && trustedWindow(event) &&
          after?.modelProvider === config.provider) return { status: "synced", to };
    } catch {}
    return { status: "recheck" };
  };
  const hasExited = child => child.exitCode != null || child.signalCode != null;
  const canSyncLive = local => {
    const child = local?.connection?.proc;
    return Boolean(connected(local) && typeof local.stopProcess === "function" &&
      typeof local.restart === "function" && child && (hasExited(child) || typeof child.once === "function"));
  };
  const waitChildExit = child => new Promise(resolve => {
    if (hasExited(child)) {
      setTimeout(() => resolve(true), 180);
      return;
    }
    const finish = exited => {
      clearTimeout(timer);
      child.removeListener?.("exit", onExit);
      child.removeListener?.("close", onExit);
      if (exited) setTimeout(() => resolve(true), 150);
      else resolve(false);
    };
    const onExit = () => finish(true);
    const timer = setTimeout(() => finish(hasExited(child)), 4000);
    child.once("exit", onExit);
    child.once("close", onExit);
  });
  const syncHistoryAndRestart = async (local, event) => {
    if (!canSyncLive(local)) return unavailable;
    const child = local.connection.proc;
    let synced;
    try {
      local.stopProcess();
      // The history writer requires the App Server to have exited. A timeout is not an exit.
      if (!await waitChildExit(child)) return { status: "stop-timeout" };
      if (local !== getLocalConnection() || !trustedWindow(event)) return unavailable;
      synced = call({ kind: "syncHistory" });
    } catch {
      // A route may already have been committed. Preserve it as a partial success.
      return unavailable;
    } finally {
      try {
        await deadline(local.restart({ intent: "restart" }));
      } catch { /* App Server reconnect loop continues asynchronously if slow. */ }
    }
    if (!synced?.value) return error(synced?.error);
    if (event.sender && !event.sender.isDestroyed?.() && typeof event.sender.reload === "function") {
      setTimeout(() => {
        try {
          if (!event.sender.isDestroyed?.()) event.sender.reload();
        } catch {}
      }, 180);
    }
    return {
      status: "synced",
      to: synced.value.slot,
      migratedDatabases: synced.value.migratedDatabases ?? 0,
      migratedRollouts: synced.value.migratedRollouts ?? 0,
    };
  };
  const result = async (local, event, transaction, acknowledged) => {
    const outcome = call({ kind: "recover", transaction });
    if (!outcome.value) return error(outcome.error);
    // The durable cursor is authoritative for recovery. The current effective
    // provider also has to agree before showing success in the live host.
    try {
      const config = await current(local);
      const catalog = await deadline(local.sendAppServerRequest("modelProvider/list", {}));
      if (connected(local) && trustedWindow(event) && config?.provider === providers[outcome.value] &&
          catalog?.defaultProviderId === config.provider) {
        return { status: acknowledged ? "committed" : "recovered", to: outcome.value };
      }
    } catch { /* The saved outcome can be reread after reconnect. */ }
    return { status: "reconnect" };
  };
  ipcMain.removeHandler?.(channel);
  ipcMain.handle(channel, async (event, action, id, ...extra) => {
    try {
      if (!trustedWindow(event) || extra.length || busy) return unavailable;
      if (action === "status" && id === undefined) {
        const { value: state, error: code } = call({ kind: "status" });
        if (!state) return error(code);
        if (state.recoveryPending) return { status: "pending" };
        // A missing saved key only prevents entering the gateway. Keep the
        // native source slot so a live gateway can still return to Official.
        if (!state.hasSavedProvider) return state.slot === "Provider"
          ? { status: "unconfigured", from: "Provider" } : { status: "unconfigured" };
        return Object.hasOwn(providers, state.slot) ? { status: "ready", from: state.slot } : unavailable;
      }
      if (["preview-thread", "confirm-thread", "cancel-thread"].includes(action)) {
        busy = true;
        try {
          return await migrateThread(getLocalConnection(), event, action, id);
        } finally {
          busy = false;
        }
      }
      if (action === "fork" && id === undefined) {
        const local = getLocalConnection();
        if (!connected(local) || typeof event.sender?.send !== "function") return unavailable;
        event.sender.send("codex_desktop:message-for-view", { type: "run-command", id: "forkThread" });
        return { status: "forked" };
      }
      if (action === "thread-info") {
        if (id !== undefined && (typeof id !== "string" || !/^[0-9a-zA-Z_-]{8,128}$/.test(id))) {
          return unavailable;
        }
        const local = getLocalConnection();
        let summaryValue = null;
        try {
          summaryValue = call({ kind: "historySummary" }).value ?? null;
        } catch {}
        let threadProvider = null;
        let threadActive = false;
        if (id && connected(local)) {
          try {
            const thread = await readThread(local, id);
            if (typeof thread?.modelProvider === "string" && thread.modelProvider) {
              threadProvider = thread.modelProvider;
            }
            threadActive = thread?.status?.type === "active";
          } catch { /* New/unsaved or unreachable thread ID simply leaves threadProvider null. */ }
        }
        return {
          status: "ok",
          activeSlot: summaryValue?.activeSlot ?? null,
          mismatchedThreads: summaryValue?.mismatchedThreads ?? 0,
          totalThreads: summaryValue?.totalThreads ?? 0,
          threadProvider,
          threadSlot: slotForProvider(threadProvider),
          threadActive,
          canSyncLive: canSyncLive(local),
        };
      }
      busy = true;
      try {
        const local = getLocalConnection();
        if (action === "sync-history" && id === undefined) {
          preview = undefined;
          return await syncHistoryAndRestart(local, event);
        }
        if (action === "recover" && id === undefined) {
          preview = undefined;
          return await result(local, event, null, false);
        }
        if (action === "preview" && id === undefined) {
          preview = undefined;
          const layer = await current(local);
          if (!layer || !trustedWindow(event)) return unavailable;
          const to = layer.provider === "openai" ? "Provider" : "Official";
          const review = call({ kind: "preview", to });
          if (!review.value) return error(review.error);
          if (providers[review.value.from] !== layer.provider || review.value.to !== to) return { status: "stale" };
          const hidden = await privacyHidden();
          if (!connected(local) || !trustedWindow(event)) return unavailable;
          preview = { id: randomBytes(24).toString("hex"), sender: event.sender,
            frame: event.senderFrame, local, layer, to, until: performance.now() + 120000,
            confirmation: review.value.confirmation };
          return { status: "preview", id: preview.id, from: review.value.from, to,
            providerHost: hidden ? null : review.value.providerHost };
        }
        if (!["cancel", "confirm", "confirm-sync"].includes(action) || typeof id !== "string" ||
            !preview || id !== preview.id || preview.sender !== event.sender ||
            preview.frame !== event.senderFrame) return unavailable;
        const review = preview;
        preview = undefined;
        if (action === "cancel") return { status: "cancelled" };
        if (review.until <= performance.now() || review.local !== local) return { status: "stale" };
        const observed = await current(local);
        if (!observed || !trustedWindow(event) || observed.file !== review.layer.file ||
            observed.provider !== review.layer.provider || observed.version !== review.layer.version) {
          return { status: "stale" };
        }
        const prepared = call({ kind: "prepare", to: review.to, confirmation: review.confirmation });
        if (!prepared.value) return error(prepared.error);
        const { edits, transaction } = prepared.value;
        let acknowledged = false;
        try {
          await deadline(local.sendAppServerRequest("config/batchWrite", {
            filePath: observed.file, expectedVersion: observed.version, edits,
          }));
          acknowledged = true;
        } catch { /* A missing reply cannot distinguish a failed write from a committed one. */ }
        const outcome = await result(local, event, transaction, acknowledged);
        if (outcome.to && outcome.to !== review.to) return { status: "stale" };
        if (action === "confirm-sync" && (outcome.status === "committed" || outcome.status === "recovered")) {
          const synced = await syncHistoryAndRestart(local, event);
          if (synced.status === "synced") {
            return {
              status: "committed-synced",
              to: outcome.to,
              migratedDatabases: synced.migratedDatabases,
              migratedRollouts: synced.migratedRollouts,
            };
          }
          return { ...outcome, syncStatus: synced.status };
        }
        return outcome;
      } finally {
        busy = false;
      }
    } catch {
      return unavailable;
    }
  });
}

module.exports = { install };
