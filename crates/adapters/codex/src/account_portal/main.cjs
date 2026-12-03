// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const { BrowserWindow, ipcMain } = require("electron");
const fs = require("node:fs/promises");
const path = require("node:path");
const { lookup } = require("node:dns");
const { isIP } = require("node:net");
const https = require("node:https");
const http = require("node:http");

const channel = "cca:codex-account:read";
const maxBody = 64 * 1024;
const unavailable = () => ({ mode: "unavailable", keyStatus: "unknown" });
const hasValue = value => value !== undefined && value !== null && value !== false;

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
    const root = path.join(process.env.LOCALAPPDATA, "CCA-Shared-State");
    const guard = await tinyFile(path.join(root, "privacy-display.guard"), 1).catch(error => {
      if (error.code === "ENOENT") return Buffer.alloc(0);
      throw error;
    });
    return guard.length !== 0 ||
      JSON.parse((await tinyFile(path.join(root, "privacy-mode.json"), 64)).toString("utf8")) !== false;
  } catch {
    return true;
  }
}

function allowedUrl(raw, fixture) {
  const url = new URL(raw);
  if (url.username || url.password || url.search || url.hash || url.port === "0") throw new Error();
  if (fixture && url.protocol === "http:" && url.hostname === "127.0.0.1" && url.port) return url;
  if (url.protocol !== "https:" || isIP(url.hostname.replace(/^\[|\]$/g, "")) ||
      !url.hostname.includes(".") || url.hostname.endsWith(".")) throw new Error();
  return url;
}

function publicV4(ip) {
  if (isIP(ip) !== 4) return false;
  const [a,b,c,d] = ip.split(".").map(Number);
  return !(a === 0 || a === 10 || a === 127 || a >= 224 ||
    (a === 100 && b >= 64 && b <= 127) || (a === 169 && b === 254) ||
    (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) ||
    (a === 192 && b === 0 && (c === 0 || c === 2)) || (a === 192 && b === 88 && c === 99) ||
    (a === 198 && (b === 18 || b === 19 || b === 51 && c === 100)) ||
    (a === 203 && b === 0 && c === 113) || (a === 168 && b === 63 && c === 129 && d === 16));
}

function pinLookup(host, options, done) {
  lookup(host, { all: true, family: 4 }, (error, answers) => {
    if (error || !answers?.length || !answers.every(item => publicV4(item.address))) {
      done(new Error("portal address unavailable"));
      return;
    }
    if (options.all) done(null, answers);
    else done(null, answers[0].address, 4);
  });
}

function errorEnvelope(value) {
  return !value || typeof value !== "object" || Array.isArray(value) ||
    value.error != null || value.type === "error" ||
    ["ok","success"].some(key => Object.hasOwn(value,key) && value[key] !== true) ||
    ["code","status"].some(key => Object.hasOwn(value,key) && ![0,200,"0","200","ok","success"].includes(value[key]));
}

function getJson(endpoint, token, signal) {
  return new Promise(resolve => {
    const transport = endpoint.protocol === "https:" ? https : http;
    const request = transport.get(endpoint, {
      signal, agent: false,
      lookup: endpoint.protocol === "https:" ? pinLookup : undefined,
      headers: { authorization: "Bearer " + token, accept: "application/json" },
    }, response => {
      const code = response.statusCode;
      if (code !== 200 || !/^application\/(?:json|[a-z0-9.+-]+\+json)(?:[;\s]|$)/i.test(String(response.headers["content-type"]))) {
        resolve({ code });
        response.destroy();
        return;
      }
      const chunks = [];
      let size = 0;
      response.on("data", chunk => {
        size += chunk.length;
        if (size > maxBody) response.destroy();
        else chunks.push(chunk);
      });
      response.on("end", () => {
        try {
          if (!response.complete) return resolve({});
          const data = JSON.parse(Buffer.concat(chunks).toString("utf8"));
          resolve({ code, data });
        } catch { resolve({}); }
      });
      response.on("error", () => resolve({}));
      response.on("close", () => resolve({}));
    });
    request.on("error", () => resolve({}));
  });
}

function activeManagedRoute(config, origin, fixture) {
  if (config?.model_provider !== "cca_managed" || config.profile != null) return null;
  const provider = config.model_providers?.cca_managed;
  if (provider?.wire_api !== "responses" || provider.requires_openai_auth !== false ||
      ["auth","env_key","gateway_oauth","aws","credential_file","query_params","http_headers","env_http_headers"]
        .some(field => hasValue(provider[field]))) return null;
  const base = allowedUrl(provider.base_url, fixture);
  const token = provider.experimental_bearer_token;
  if (base.origin !== origin ||
      (token != null && (typeof token !== "string" || !/^[A-Za-z0-9._~+\/-]+={0,4}$/.test(token) || token.length > 8192))) return null;
  if (fixture && token != null && !token.startsWith("cca-fixture-")) return null;
  return { token, baseUrl: base.href };
}

function trustedWindow(event) {
  const contents = event.sender;
  if (contents.isDestroyed() || event.senderFrame !== contents.mainFrame ||
      contents.getType() !== "window" || !BrowserWindow.fromWebContents(contents)) return false;
  const view = new URL(event.senderFrame.url);
  return view.protocol === "app:" && view.hostname === "-" && !view.username && !view.password &&
    !view.port && ["/","/index.html"].includes(view.pathname);
}

function install(getLocalConnection, rawPolicy) {
  const fixture = rawPolicy.fixture === true;
  const balance = allowedUrl(rawPolicy.balance, fixture);
  const validation = allowedUrl(rawPolicy.validation, fixture);
  if (balance.origin !== validation.origin) throw new Error();
  const balanceCooldown = Math.max(750, rawPolicy.balanceCooldownMs || 0);
  const validationCooldown = Math.max(750, rawPolicy.validationCooldownMs || 0);
  let running = false;
  let lastRequestAt = -Infinity;
  let lastValidationAt = -Infinity;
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
  ipcMain.handle(channel, async (event, action, ...extra) => {
    try {
      if (extra.length > 0 || !trustedWindow(event)) return unavailable();
      if (action === "privacy") return { hidden: await privacyHidden() };
      if (action !== "account" || running || performance.now() - lastRequestAt < balanceCooldown) return unavailable();
      running = true;
      lastRequestAt = performance.now();
      try {
        const signal = AbortSignal.timeout(7500);
        const initiallyHidden = await privacyHidden();
        const local = getLocalConnection();
        const config = await snapshot(local, signal);
        if (!config) return unavailable();
        if (config.model_provider === "openai") {
          const method = await local.getAuthMethod?.();
          if (local === getLocalConnection() && (method === "chatgpt" || method?.type === "chatgpt")) {
            return { mode: "official", keyStatus: "not-applicable" };
          }
          return unavailable();
        }
        const scoped = activeManagedRoute(config, balance.origin, fixture);
        if (!scoped) return unavailable();
        if (!scoped.token) return { mode: "provider", keyStatus: "missing", hidden: true };
        const {token} = scoped;
        const sameRoute = async () => {
          const current = activeManagedRoute(await snapshot(local, signal), balance.origin, fixture);
          return current?.token === token && current.baseUrl === scoped.baseUrl;
        };
        const result = await getJson(balance, token, signal);
        const data = result.data?.data ?? result.data;
        const amount = data?.balance;
        const hasAmount = result.code === 200 && !errorEnvelope(result.data) && !errorEnvelope(data) &&
          data.currency === "CNY" && typeof amount === "number" && Number.isFinite(amount) &&
          amount !== Number(token);
        let keyStatus = hasAmount ? "valid" : "unknown";
        if (!hasAmount && [401,403,404,405,501].includes(result.code) &&
            performance.now() - lastValidationAt >= validationCooldown && await sameRoute()) {
          lastValidationAt = performance.now();
          const verified = await getJson(validation, token, signal);
          if ([401,403].includes(verified.code)) keyStatus = "invalid";
          else if (verified.code === 200 && !errorEnvelope(verified.data) && Array.isArray(verified.data.data) &&
             verified.data.data.length && verified.data.data.every(m => typeof m?.id === "string" && m.id.trim())) keyStatus = "valid";
        }
        if (!trustedWindow(event) || !await sameRoute()) return unavailable();
        const hidden = initiallyHidden || await privacyHidden();
        return {
          mode: "provider", keyStatus, hidden,
          ...(hasAmount && !hidden ? { balanceCny: amount } : {}),
        };
      } finally { running = false; }
    } catch { return unavailable(); }
  });
}

module.exports = { install };
