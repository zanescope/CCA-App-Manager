// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const { BrowserWindow, ipcMain } = require("electron");
const { createHmac, randomBytes } = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { lookup } = require("node:dns");
const { isIP } = require("node:net");
const https = require("node:https");
const http = require("node:http");

const channel = "cca:codex-account:read";
const maxBody = 64 * 1024;
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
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
  if (url.username || url.password || url.href.includes("?") || url.href.includes("#") ||
      url.port === "0") throw new Error();
  if (fixture && url.protocol === "http:" && url.hostname === "127.0.0.1" && url.port) return url;
  if (url.protocol !== "https:" || isIP(url.hostname.replace(/^\[|\]$/g, "")) ||
      !url.hostname.includes(".") || url.hostname.endsWith(".")) throw new Error();
  return url;
}

function publicV4(ip) {
  const [a,b,c,d] = ip.split(".").map(Number);
  return !(a === 0 || a === 10 || a === 127 || a >= 224 ||
    (a === 100 && b >= 64 && b <= 127) || (a === 169 && b === 254) ||
    (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) ||
    (a === 192 && b === 0 && (c === 0 || c === 2)) || (a === 192 && b === 88 && c === 99) ||
    (a === 198 && (b === 18 || b === 19 || b === 51 && c === 100)) ||
    (a === 203 && b === 0 && c === 113) || (a === 168 && b === 63 && c === 129 && d === 16));
}

function publicAddress({ address, family }) {
  if (family !== isIP(address)) return false;
  if (family === 4) return publicV4(address);
  if (family !== 6 || address.includes("%")) return false;
  const [first, second] = address.split(":");
  const a = Number.parseInt(first || "0", 16);
  const b = Number.parseInt(second || "0", 16);
  // Match the public global-unicast ranges accepted by http-transport.
  return (a & 0xe000) === 0x2000 &&
    !(a === 0x2001 && (b < 0x200 || b === 0xdb8)) && a !== 0x2002 &&
    !(a === 0x3fff && b < 0x1000);
}

function pinLookup(host, options, done) {
  lookup(host, { all: true }, (error, answers) => {
    if (error || !answers?.length || !answers.every(publicAddress)) {
      done(new Error("portal address unavailable"));
      return;
    }
    const selected = options.family ? answers.filter(item => item.family === options.family) : answers;
    if (!selected.length) done(new Error("portal address unavailable"));
    else if (options.all) done(null, selected);
    else done(null, selected[0].address, selected[0].family);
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
    const secure = endpoint.protocol === "https:";
    const transport = secure ? https : http;
    const request = transport.get(endpoint, {
      signal, agent: false,
      ...(secure ? { lookup: pinLookup, rejectUnauthorized: true } : {}),
      headers: { authorization: "Bearer " + token, accept: "application/json" },
    }, response => {
      const code = response.statusCode;
      const mime = String(response.headers["content-type"] ?? "").split(";", 1)[0].trim().toLowerCase();
      if (code !== 200 || !/^application\/(?:json|[a-z0-9.+-]+\+json)$/.test(mime) ||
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

function validatedKey(result) {
  if ([401,403].includes(result.code)) return "invalid";
  if (result.code === 200 && !errorEnvelope(result.data) && Array.isArray(result.data.data) &&
      result.data.data.length && result.data.data.every(m => typeof m?.id === "string" && m.id.trim())) {
    return "valid";
  }
  return "unknown";
}

function activeManagedRoute(config, origin, fixture) {
  if (config?.model_provider !== "cca_managed" || config.profile != null) return null;
  const provider = config.model_providers?.cca_managed;
  if (provider?.wire_api !== "responses" || provider.requires_openai_auth !== false ||
      ["auth","env_key","gateway_oauth","aws","credential_file","query_params","http_headers","env_http_headers"]
        .some(field => hasValue(provider[field]))) return null;
  const base = allowedUrl(provider.base_url, fixture);
  const token = provider.experimental_bearer_token;
  if (base.origin !== origin) return null;
  if (token == null || token === "") return { token: null, baseUrl: base.href };
  if (typeof token !== "string" || token.length > 8192 || !/^[A-Za-z0-9._~+\/-]+={0,4}$/.test(token)) return null;
  if (fixture && !token.startsWith("cca-fixture-")) return null;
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
  if (rawPolicy.routeSwitch) {
    try {
      require("./cca-route-switch.cjs").install({
        ipcMain, getLocalConnection, trustedWindow, privacyHidden, policy: rawPolicy.routeSwitch,
        exchange: require("./cca-route-switch.node").exchange,
      });
    } catch {
      ipcMain.handle("cca:codex-route:switch", () => ({ status: "unavailable" }));
    }
  }
  const fixture = rawPolicy.fixture === true;
  const balance = allowedUrl(rawPolicy.balance, fixture);
  const validation = allowedUrl(rawPolicy.validation, fixture);
  if (balance.origin !== validation.origin) throw new Error();
  const balanceCooldown = Math.max(750, rawPolicy.balanceCooldownMs || 0);
  const validationCooldown = Math.max(750, rawPolicy.validationCooldownMs || 0);
  const identityKey = randomBytes(32);
  let running = false;
  let session;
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
      if (action !== "account" || running) return unavailable();
      running = true;
      try {
        const signal = AbortSignal.timeout(7500);
        const initiallyHidden = await privacyHidden();
        const local = getLocalConnection();
        const config = await snapshot(local, signal);
        if (!trustedWindow(event)) return unavailable();
        const scoped = activeManagedRoute(config, balance.origin, fixture);
        if (!scoped?.token) {
          session = undefined;
          if (scoped) return { mode: "provider", keyStatus: "missing", hidden: true };
          if (!config || (config.model_provider ?? "openai") !== "openai") return unavailable();
          const method = await local.getAuthMethod?.();
          if (trustedWindow(event) && local === getLocalConnection() &&
              local.getConnectionState() === "connected" &&
              (method === "chatgpt" || method?.type === "chatgpt")) {
            return { mode: "official", keyStatus: "not-applicable" };
          }
          return unavailable();
        }
        const {token} = scoped;
        const identity = createHmac("sha256", identityKey)
          .update(scoped.baseUrl).update("\0").update(token).digest("hex");
        if (session?.connection !== local || session.identity !== identity) {
          session = {
            connection: local, identity, balanceAt: -Infinity, validationAt: -Infinity,
            keyStatus: "unknown", validationStatus: "unknown",
          };
        }
        if (performance.now() - session.balanceAt < balanceCooldown) {
          return { mode: "provider", keyStatus: session.keyStatus, hidden: initiallyHidden };
        }
        const sameRoute = async () => {
          const current = activeManagedRoute(await snapshot(local, signal), balance.origin, fixture);
          return current?.token === token && current.baseUrl === scoped.baseUrl && trustedWindow(event);
        };
        session.balanceAt = performance.now();
        const result = await getJson(balance, token, signal);
        const data = result.data && Object.hasOwn(result.data, "data") ? result.data.data : result.data;
        const amount = data?.balance;
        const successfulJson = result.code === 200 && !errorEnvelope(result.data) && !errorEnvelope(data);
        const hasAmount = successfulJson &&
          data.currency === "CNY" && typeof amount === "number" && Number.isFinite(amount) &&
          amount !== Number(token);
        let keyStatus = hasAmount ? "valid" : "unknown";
        if (!hasAmount && (successfulJson || [401,403,404,405,501].includes(result.code))) {
          if (performance.now() - session.validationAt >= validationCooldown) {
            if (!await sameRoute()) {
              session = undefined;
              return unavailable();
            }
            session.validationAt = performance.now();
            session.validationStatus = validatedKey(await getJson(validation, token, signal));
          }
          keyStatus = session.validationStatus;
        } else {
          session.validationStatus = "unknown";
        }
        if (!await sameRoute()) {
          session = undefined;
          return unavailable();
        }
        const hidden = initiallyHidden || await privacyHidden();
        if (!trustedWindow(event) || local !== getLocalConnection() || local.getConnectionState() !== "connected") {
          session = undefined;
          return unavailable();
        }
        session.keyStatus = keyStatus;
        return {
          mode: "provider", keyStatus, hidden,
          ...(hasAmount && !hidden ? { balanceCny: amount } : {}),
        };
      } catch {
        if (session) {
          session.keyStatus = "unknown";
          session.validationStatus = "unknown";
        }
        return unavailable();
      } finally { running = false; }
    } catch { return unavailable(); }
  });
}

module.exports = { install };
