// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const { randomBytes } = require("node:crypto");
const { homedir } = require("node:os");
const path = require("node:path");

const channel = "cca:codex-route:switch";
const providers = { Official: "openai", Provider: "cca_managed" };
const unavailable = { status: "unavailable" };
const controls = ["model_provider", "model", "profile", "openai_base_url",
  "chatgpt_base_url", "forced_login_method"];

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
    if (code === "pending" || code === "endpoint") return { status: code };
    return unavailable;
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
  ipcMain.handle(channel, async (event, action, id, ...extra) => {
    try {
      if (!trustedWindow(event) || extra.length || busy) return unavailable;
      if (action === "status" && id === undefined) {
        const state = call({ kind: "status" }).value;
        if (state?.recoveryPending) return { status: "pending" };
        return state?.hasSavedProvider && Object.hasOwn(providers, state.slot)
          ? { status: "ready", from: state.slot }
          : { status: "unconfigured" };
      }
      busy = true;
      try {
        const local = getLocalConnection();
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
        if (!["cancel", "confirm"].includes(action) || typeof id !== "string" ||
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
        return outcome.to && outcome.to !== review.to ? { status: "stale" } : outcome;
      } finally {
        busy = false;
      }
    } catch {
      return unavailable;
    }
  });
}

module.exports = { install };
