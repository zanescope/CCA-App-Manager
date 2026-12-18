'use strict';

// CCA-App-Manager in-process Antigravity App portal runtime (main process).
// - The optional digest-pinned manager is started only for a one-shot balance query.
// - Never exposes raw API keys to renderer; balance follows the manager's privacy setting.
// - Zero test-only environment backdoors or cleartext HTTP in production.
// - Supports in-window Official OAuth <-> Provider Gateway (`AGY_LLM_GATEWAY_*`) switching
//   by restarting `language_server` via Antigravity's built-in `onPortChanged` reload flow.

const { execFileSync } = require('child_process');
const dns = require('dns');
const fs = require('fs');
const https = require('https');
const net = require('net');
const os = require('os');
const path = require('path');

const GATEWAY_ENV_KEYS = Object.freeze([
  'AGY_LLM_GATEWAY_URL',
  'AGY_LLM_GATEWAY_API_KEY',
  'AGY_LLM_GATEWAY_WIRE_PROTOCOL',
  'AGY_LLM_GATEWAY_MODELS',
  'AGY_LLM_GATEWAY_EXTRA_MODELS',
  'AGY_LLM_GATEWAY_HEADERS',
  'AGY_LLM_GATEWAY_TIER_PRO',
  'AGY_LLM_GATEWAY_TIER_FLASH',
  'AGY_LLM_GATEWAY_TIER_FLASH_LITE',
]);

const DEFAULT_CONFIG = Object.freeze({
  brandName: 'CCA Portal',
  routeStatePath: '',
  balanceEndpointUrl: '',
  websiteUrl: '',
  allowRouteSwitch: true,
  badgeIconDataUrl: '',
  themeAccent: '',
  actions: [],
});

function isTunFakeIpV4(ip) {
  const parts = String(ip || '').split('.').map((n) => Number(n));
  return parts.length === 4 && parts.every((n) => Number.isInteger(n) && n >= 0 && n <= 255) && parts[0] === 198 && (parts[1] === 18 || parts[1] === 19);
}

function isPublicIpv4(ip) {
  const parts = ip.split('.').map((n) => Number(n));
  if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) {
    return false;
  }
  const [a, b, c] = parts;
  if (a === 0 || a === 10 || a === 127 || a >= 224) return false;
  if (a === 100 && b >= 64 && b <= 127) return false;
  if (a === 169 && b === 254) return false;
  if (a === 172 && b >= 16 && b <= 31) return false;
  if (a === 192 && (b === 168 || (b === 0 && (c === 0 || c === 2)) || (b === 88 && c === 99))) return false;
  if (a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100))) return false;
  if (a === 203 && b === 0 && c === 113) return false;
  if (a === 168 && b === 63 && c === 129 && parts[3] === 16) return false;
  return true;
}

function isPublicIp(addr) {
  const clean = String(addr || '').replace(/^\[|\]$/g, '').toLowerCase();
  const family = net.isIP(clean);
  if (family === 4) return isPublicIpv4(clean);
  if (family === 6) {
    if (clean === '::' || clean === '::1') return false;
    if (clean.startsWith('::ffff:')) {
      return isPublicIpv4(clean.slice('::ffff:'.length));
    }
    const first = parseInt(clean.split(':')[0] || '0', 16);
    if ((first & 0xe000) !== 0x2000) return false;
    if (clean.startsWith('2001:db8:') || clean.startsWith('2002:')) return false;
    return true;
  }
  return false;
}

function isSafeHttpsUrl(raw) {
  if (typeof raw !== 'string' || !raw.trim() || /[\r\n\0\\]/.test(raw)) return false;
  try {
    const parsed = new URL(raw.trim());
    if (parsed.protocol !== 'https:' || !parsed.hostname || parsed.username || parsed.password) {
      return false;
    }
    const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, '');
    if (host === 'localhost' || host.endsWith('.localhost')) return false;
    if (net.isIP(host) && !isPublicIp(host)) return false;
    return true;
  } catch {
    return false;
  }
}

function hasConfiguredRoute(route) {
  return isSafeHttpsUrl(route?.gatewayUrl) &&
    typeof route.secretRef === 'string' && route.secretRef.trim().length > 0;
}

function sameOrigin(urlA, urlB) {
  try {
    return new URL(urlA).origin === new URL(urlB).origin;
  } catch {
    return false;
  }
}

function sanitizeBadgeIcon(raw) {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (
    trimmed.length > 0 &&
    trimmed.length <= 700000 &&
    !/[\r\n\0]/.test(trimmed) &&
    (trimmed.startsWith('data:image/svg+xml;base64,') || trimmed.startsWith('data:image/png;base64,'))
  ) {
    return trimmed;
  }
  return null;
}

function sanitizeThemeAccent(raw) {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  return /^#[0-9a-fA-F]{6}$/.test(trimmed) ? trimmed : null;
}

function sanitizeActions(list) {
  if (!Array.isArray(list)) return [];
  const out = [];
  const seen = new Set();
  for (const item of list) {
    if (!item || typeof item !== 'object') continue;
    const id = typeof item.id === 'string' ? item.id.trim() : '';
    const label = typeof item.label === 'string' ? item.label.trim() : '';
    const url = typeof item.url === 'string' ? item.url.trim() : '';
    if (!id || !label || seen.has(id) || !isSafeHttpsUrl(url)) continue;
    seen.add(id);
    out.push({ id, label, url });
    if (out.length >= 6) break;
  }
  return out;
}

function isTrustedLoopbackHubUrl(frameUrl) {
  try {
    const parsed = new URL(frameUrl);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return false;
    if (parsed.username || parsed.password) return false;
    const host = parsed.hostname.toLowerCase();
    if (host !== '127.0.0.1') return false;
    const port = Number(parsed.port);
    return Number.isInteger(port) && port > 0 && port <= 65535;
  } catch {
    return false;
  }
}

function isTrustedPortalEvent(evt) {
  const frame = evt && evt.senderFrame;
  if (!frame || frame.parent || !evt.sender || frame !== evt.sender.mainFrame) return false;
  const frameUrl = String(frame.url || '').trim();
  return /^(file|app|vscode-file):/i.test(frameUrl) || isTrustedLoopbackHubUrl(frameUrl);
}

function readUserConfigGatewaySlot(explicitPath) {
  try {
    const cfgPath = explicitPath || path.join(os.homedir(), '.gemini', 'config', 'config.json');
    const st = fs.lstatSync(cfgPath);
    if (st.isSymbolicLink() || !st.isFile()) return null;
    const parsed = JSON.parse(fs.readFileSync(cfgPath, 'utf8'));
    const gw = parsed && typeof parsed === 'object' ? parsed.gateway : null;
    if (!gw || typeof gw !== 'object' || gw.enabled !== true) return null;
    const url = typeof gw.url === 'string' ? gw.url.trim() : '';
    if (!url) return null;
    let hostLabel = '';
    try {
      hostLabel = new URL(url).host || '';
    } catch {}
    return {
      slot: 'provider',
      wireProtocol: gw.wireProtocol === 'genai' ? 'genai' : 'openai',
      providerLabel: hostLabel,
    };
  } catch {
    return null;
  }
}

function replaceConfigFile(filePath, text) {
  const tmp = `${filePath}.${process.pid}.${Date.now()}.${Math.random().toString(16).slice(2, 8)}.tmp`;
  try {
    fs.writeFileSync(tmp, text, { encoding: 'utf8', mode: 0o600, flag: 'wx' });
    fs.renameSync(tmp, filePath);
  } catch (err) {
    if (err.code !== 'EEXIST') {
      try { fs.unlinkSync(tmp); } catch {}
    }
    throw err;
  }
}

function disableUserConfigGatewayIfEnabled(explicitPath) {
  const cfgPath = explicitPath || path.join(os.homedir(), '.gemini', 'config', 'config.json');
  let raw, parsed;
  try {
    const st = fs.lstatSync(cfgPath);
    if (st.isSymbolicLink() || !st.isFile()) return;
    raw = fs.readFileSync(cfgPath, 'utf8');
    parsed = JSON.parse(raw);
  } catch {
    // Non-fatal: missing or unreadable user config leaves env-based route control authoritative.
    return;
  }
  if (!parsed?.gateway || parsed.gateway.enabled !== true) return;
  parsed.gateway.enabled = false;
  const next = JSON.stringify(parsed, null, 2) + '\n';
  replaceConfigFile(cfgPath, next);
  return () => {
    // Never roll back over user edits made during the asynchronous restart.
    const st = fs.lstatSync(cfgPath);
    if (st.isSymbolicLink() || !st.isFile() || fs.readFileSync(cfgPath, 'utf8') !== next) return false;
    replaceConfigFile(cfgPath, raw);
    return true;
  };
}

// Only the manager installed with the portal may query the saved profile.
// No renderer-controlled arguments or account data are passed to the process.
async function readManagerBalance([exe, digest]) {
  if (process.platform !== 'win32' || !(await fs.promises.lstat(exe)).isFile()) return null;
  const hash = require('node:crypto').createHash('sha256');
  for await (const chunk of fs.createReadStream(exe)) hash.update(chunk);
  if (hash.digest('hex') !== digest) return null;
  return new Promise(resolve => {
    require('node:child_process').execFile(exe, ['--cca-antigravity-portal-balance'],
      { windowsHide: true, timeout: 15000, maxBuffer: 1024, encoding: 'utf8' },
      (error, stdout) => {
        try { resolve(error ? null : JSON.parse(stdout)); } catch { resolve(null); }
      });
  });
}

function createRuntime(deps) {
  const electron = deps.electron;
  const config = Object.assign({}, DEFAULT_CONFIG, deps.config || {});
  const secretCache = new Map();
  const readSecret = typeof deps.readSecret === 'function'
    ? deps.readSecret
    : (ref) => defaultReadSecret(ref, secretCache);
  const fetchJson = typeof deps.fetchJson === 'function' ? deps.fetchJson : defaultFetchJson;
  const isPrivacyHidden = typeof deps.isPrivacyHidden === 'function'
    ? deps.isPrivacyHidden
    : () => readPrivacyModeHidden(config.routeStatePath, config.privacyStatePath);
  const languageServer = deps.languageServer || null;
  const badgeIconDataUrl = sanitizeBadgeIcon(config.badgeIconDataUrl);
  const themeAccent = sanitizeThemeAccent(config.themeAccent);
  const safeActions = sanitizeActions(config.actions);
  const publicActions = safeActions.map(({ id, label }) => ({ id, label }));
  const websiteUrl = isSafeHttpsUrl(config.websiteUrl) ? config.websiteUrl : null;
  const hasBalanceEndpoint = isSafeHttpsUrl(config.balanceEndpointUrl);
  const hasBalanceHelper = config.balanceHelper != null;
  const readBalance = deps.readBalance || readManagerBalance;
  let balanceRequest = null;
  let lastBalance = null;
  const now = deps.now || Date.now;
  let lastAttempt = -Infinity;
  let lastGeneration;

  let routeStateResult = loadRouteStateWithMeta(config.routeStatePath);
  let activeRoute = routeStateResult.state;
  let snapshotSeq = 0;
  let routeRestartCount = 0;
  let switching = null;
  let lastState = {
    brandName: config.brandName,
    badgeIconDataUrl,
    themeAccent,
    hasBalanceEndpoint,
    actions: publicActions,
    activeSlot: activeRoute.slot,
    wireProtocol: activeRoute.wireProtocol || null,
    providerLabel: activeRoute.providerLabel || null,
    keyStatus: activeRoute.slot === 'official' ? 'official' : 'unverified',
    amountMasked: true,
    amountDisplay: null,
    websiteUrl,
    allowRouteSwitch: Boolean(config.allowRouteSwitch),
    routeRestartCount: 0,
    lastError: null,
  };

  function queryManager() {
    const helper = config.balanceHelper;
    if (!Array.isArray(helper) || helper.length !== 2 ||
        typeof helper[0] !== 'string' || !/^[a-z]:[\\/][^\r\n\0]+\.exe$/i.test(helper[0]) ||
        typeof helper[1] !== 'string' || !/^[a-f0-9]{64}$/.test(helper[1])) return null;
    if (balanceRequest?.generation === routeRestartCount) return balanceRequest.value;
    const request = { generation: routeRestartCount };
    request.value = Promise.resolve().then(() => readBalance(helper)).catch(() => null).finally(() => {
      if (balanceRequest === request) balanceRequest = null;
    });
    balanceRequest = request;
    return request.value;
  }

  function applyLsEnv(envObj) {
    if (!envObj || typeof envObj !== 'object') return;
    for (const key of GATEWAY_ENV_KEYS) {
      delete envObj[key];
    }
    if (activeRoute.slot !== 'provider') {
      return;
    }
    if (!isSafeHttpsUrl(activeRoute.gatewayUrl)) {
      return;
    }
    const apiKey = String(readSecret(activeRoute.secretRef || '') || '').trim();
    if (!apiKey || /[\r\n\0]/.test(apiKey)) {
      return;
    }
    const wire = activeRoute.wireProtocol === 'genai' ? 'genai' : 'openai';
    envObj.AGY_LLM_GATEWAY_URL = activeRoute.gatewayUrl;
    envObj.AGY_LLM_GATEWAY_API_KEY = apiKey;
    envObj.AGY_LLM_GATEWAY_WIRE_PROTOCOL = wire;
    if (Array.isArray(activeRoute.models) && activeRoute.models.length > 0) {
      envObj.AGY_LLM_GATEWAY_MODELS = activeRoute.models.join(',');
    }
    if (activeRoute.tierPro) envObj.AGY_LLM_GATEWAY_TIER_PRO = activeRoute.tierPro;
    if (activeRoute.tierFlash) envObj.AGY_LLM_GATEWAY_TIER_FLASH = activeRoute.tierFlash;
    if (activeRoute.tierFlashLite) envObj.AGY_LLM_GATEWAY_TIER_FLASH_LITE = activeRoute.tierFlashLite;
  }

  async function querySnapshot(opts) {
    const privacyLocked = Boolean(isPrivacyHidden());
    const includeAmount = !privacyLocked && opts?.includeAmount === true;
    const seq = ++snapshotSeq;
    const diskMeta = loadRouteStateWithMeta(config.routeStatePath);
    const hasProviderConfig = hasConfiguredRoute(diskMeta.state);
    const userFallback =
      !routeStateResult.fromDisk && activeRoute.slot === 'official' && !activeRoute.gatewayUrl
        ? readUserConfigGatewaySlot(config.userConfigPath)
        : null;
    const effectiveSlot = userFallback ? userFallback.slot : activeRoute.slot;
    const effectiveWire = userFallback ? userFallback.wireProtocol : (activeRoute.wireProtocol || null);
    const effectiveProviderLabel = userFallback
      ? (userFallback.providerLabel || config.brandName)
      : (activeRoute.providerLabel || null);
    const base = {
      seq,
      brandName: config.brandName,
      badgeIconDataUrl,
      themeAccent,
      hasBalanceHelper,
      hasBalanceEndpoint: !hasBalanceHelper && effectiveSlot === 'provider' && hasBalanceEndpoint &&
        isSafeHttpsUrl(activeRoute.gatewayUrl) && sameOrigin(config.balanceEndpointUrl, activeRoute.gatewayUrl),
      privacyLocked,
      hasProviderConfig,
      actions: publicActions,
      activeSlot: effectiveSlot,
      wireProtocol: effectiveWire,
      providerLabel: effectiveProviderLabel,
      websiteUrl,
      allowRouteSwitch: Boolean(config.allowRouteSwitch),
      routeRestartCount,
    };

    // A Hub reload may replace the renderer waiting for the switch. It must
    // not show an uncommitted route or initiate a balance probe.
    if (switching) return { stale: true, seq, switchProgress: { ...switching }, brandName: config.brandName };
    if (hasBalanceHelper) {
      // A failed manager check must never fall back to the live gateway or its credential.
      let visible = null;
      if (privacyLocked) lastBalance = null;
      else if (includeAmount || opts?.autoBalance === true) {
        const interval = opts?.manual === true ? 5000 : opts?.turnCompleted === true ? 15000 : 300000;
        const generation = routeRestartCount;
        const pending = balanceRequest?.generation === generation;
        const elapsed = now() - lastAttempt;
        const cached = lastGeneration === generation && !pending && elapsed >= 0 && elapsed < interval;
        if (!cached && !pending) {
          lastGeneration = generation;
          lastAttempt = now();
        }
        // Reopening the same account reuses both the amount and its original
        // timestamp. A failed lookup also counts towards the request limit.
        const value = cached ? null : await queryManager();
        if (seq !== snapshotSeq || switching) return { stale: true, seq };
        base.privacyLocked = Boolean(isPrivacyHidden());
        const legacy = typeof value === 'number';
        const identity = typeof value?.identity === 'string' && /^[a-f0-9]{64}$/i.test(value.identity)
          ? value.identity : null;
        const amount = legacy ? value : value?.amountCny;
        if (cached && !base.privacyLocked) {
          visible = lastBalance?.visible ?? null;
        } else if (base.privacyLocked || (!legacy && !identity)) {
          lastBalance = null;
        } else if (Number.isFinite(amount) && amount >= 0) {
          visible = { amountDisplay: '¥' + amount.toFixed(2), balanceUpdatedAt: Date.now() };
          lastBalance = identity ? { identity, visible } : null;
        } else if (amount === null && identity && identity === lastBalance?.identity) {
          visible = lastBalance.visible;
        } else {
          lastBalance = null;
        }
      }
      lastState = {
        ...base, keyStatus: effectiveSlot === 'provider' ? 'unverified' : 'official',
        amountMasked: !visible, amountDisplay: visible?.amountDisplay ?? null,
        balanceUpdatedAt: visible?.balanceUpdatedAt ?? null, lastError: null,
      };
      return lastState;
    }
    // The legacy path never reads the provider credential on Official OAuth.
    if (!base.hasBalanceEndpoint) {
      lastState = Object.assign({}, base, {
        keyStatus: effectiveSlot === 'provider' ? 'unverified' : 'official',
        amountMasked: true,
        amountDisplay: null,
        lastError: null,
      });
      return lastState;
    }

    try {
      const token = String(readSecret(activeRoute.secretRef || '') || '').trim();
      if (!token || /[\r\n\0]/.test(token)) throw new Error('no_key');
      const data = await fetchJson(config.balanceEndpointUrl, token);
      if (seq !== snapshotSeq) {
        return { stale: true, seq };
      }
      const account = data && data.currency === 'CNY' && data.scope === 'accountAvailable' &&
        Number.isFinite(data.balance) && data.balance >= 0 && data.balance !== Number(token) &&
        !data.error && data.success !== false && data.keyValid !== false;
      const keyValid = account || (data && data.keyValid === true);
      const keyInvalid = data && data.keyValid === false;
      let amountText = null;
      base.privacyLocked = privacyLocked || Boolean(isPrivacyHidden());
      if (includeAmount && keyValid && !base.privacyLocked) {
        if (account) amountText = '¥' + data.balance.toFixed(2);
        else if (!data.error && data.success !== false && typeof data.displayAmount === 'string' &&
          data.displayAmount.length <= 100 && data.displayAmount.trim() && !data.displayAmount.includes(token) &&
          !/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]|sk-|bearer\s|:\/\//i.test(data.displayAmount)) {
          amountText = data.displayAmount;
        }
      }
      lastState = Object.assign({}, base, {
        keyStatus: keyValid ? 'valid' : keyInvalid ? 'invalid' : 'unverified',
        amountMasked: !includeAmount || amountText === null,
        amountDisplay: amountText,
        lastError: keyInvalid ? 'invalid_key' : (includeAmount && !base.privacyLocked && !amountText ? 'query_failed' : null),
      });
      return lastState;
    } catch (err) {
      if (seq !== snapshotSeq) {
        return { stale: true, seq };
      }
      const reason = err && err.message;
      const invalid = reason === 'http_401' || reason === 'http_403';
      lastState = Object.assign({}, base, {
        keyStatus: reason === 'no_key' ? 'missing' : invalid ? 'invalid' : 'unverified',
        amountMasked: true,
        amountDisplay: null,
        lastError: reason === 'no_key' ? 'secret_unavailable' : invalid ? 'invalid_key' :
          reason === 'timeout' ? 'timeout' : 'query_failed',
      });
      return lastState;
    }
  }

  function startupTimedOut(error) {
    return /^Timeout: language server did not report its port within \d+s$/.test(error?.message);
  }

  async function switchRoute(targetSlot, onRestart) {
    if (!config.allowRouteSwitch) {
      return { ok: false, error: 'route_switch_disabled' };
    }
    if (switching) {
      return { ok: false, error: 'switch_in_progress' };
    }
    if (targetSlot !== 'provider' && targetSlot !== 'official') {
      return { ok: false, error: 'route_switch_failed' };
    }
    switching = { targetSlot, phase: targetSlot === 'provider' ? 'credential' : 'restart' };
    let undoGatewayChange;
    const previousRoute = Object.assign({}, activeRoute);
    const previousMeta = routeStateResult;
    try {
      // Re-read full route state from disk so cleared/deleted provider metadata is respected.
      const diskRoute = loadRouteStateWithMeta(config.routeStatePath).state;
      if (targetSlot === 'provider') {
        if (!hasConfiguredRoute(diskRoute)) return { ok: false, error: 'provider_not_configured' };
        const ref = diskRoute.secretRef;
        if (typeof deps.readSecret === 'function') {
          if (!validSecret(readSecret(ref))) return { ok: false, error: 'secret_unavailable' };
        } else {
          // Do not reuse a previous switch's credential after a profile edit.
          // Waiting for Windows must not block Electron's main thread.
          const checked = await checkGatewayCredential(ref);
          if (checked.error) return { ok: false, error: checked.error };
          const current = loadRouteStateWithMeta(config.routeStatePath);
          if (!current.fromDisk || JSON.stringify(current.state) !== JSON.stringify(diskRoute)) {
            return { ok: false, error: 'route_changed' };
          }
          secretCache.set(ref, checked.value);
        }
      }
      if (typeof languageServer?.ccaRestartForRoute !== 'function') {
        return { ok: false, error: 'language_server_not_initialized' };
      }
      if (targetSlot === 'official') {
        secretCache.clear();
        undoGatewayChange = disableUserConfigGatewayIfEnabled(config.userConfigPath);
      }
      ++snapshotSeq; // Drop any in-flight balance reply for the previous route.
      activeRoute = { ...diskRoute, slot: targetSlot };
      routeStateResult = { state: activeRoute, fromDisk: true };
      // Wait for the host's own startup deadline; racing a second restart
      // against an unresolved first one could kill a healthy server.
      for (const phase of ['restart', 'retry']) {
        switching.phase = phase;
        // A closed/reloaded renderer cannot abort the switch.
        try { onRestart?.(targetSlot, phase); } catch {}
        try {
          await languageServer.ccaRestartForRoute();
          break;
        } catch (error) {
          if (phase === 'retry' || !startupTimedOut(error)) throw error;
          const current = loadRouteStateWithMeta(config.routeStatePath);
          if (!current.fromDisk || JSON.stringify(current.state) !== JSON.stringify(diskRoute)) throw error;
        }
      }
      routeRestartCount += 1;
      const persisted = persistRouteState(config.routeStatePath, activeRoute);
      lastState = Object.assign({}, lastState, {
        activeSlot: targetSlot,
        wireProtocol: activeRoute.wireProtocol || null,
        providerLabel: activeRoute.providerLabel || null,
        keyStatus: targetSlot === 'official' ? 'official' : 'unverified',
        amountMasked: true,
        amountDisplay: null,
        routeRestartCount,
        lastError: null,
      });
      return { ok: true, activeSlot: targetSlot, routeRestartCount, persisted };
    } catch (err) {
      activeRoute = previousRoute;
      routeStateResult = previousMeta;
      if (undoGatewayChange) {
        try {
          if (!undoGatewayChange()) return { ok: false, error: 'gateway_restore_failed' };
        } catch {
          return { ok: false, error: 'gateway_restore_failed' };
        }
      }
      if (startupTimedOut(err)) return { ok: false, error: 'language_server_timeout' };
      return { ok: false, error: err?.message === 'language_server_not_initialized'
        ? 'language_server_not_initialized' : 'route_switch_failed' };
    } finally {
      switching = null;
    }
  }

  async function openLink(url) {
    if (!electron || !electron.shell || typeof electron.shell.openExternal !== 'function') {
      return { ok: false, error: 'shell_unavailable' };
    }
    try {
      await electron.shell.openExternal(url);
      return { ok: true };
    } catch {
      return { ok: false, error: 'action_failed' };
    }
  }

  async function openAction(actionId) {
    const id = typeof actionId === 'string' ? actionId.trim() : '';
    const matched = safeActions.find((item) => item.id === id);
    if (!matched) {
      return { ok: false, error: 'unknown_action' };
    }
    return openLink(matched.url);
  }

  function install() {
    globalThis.__ccaAgPortalApplyLsEnv = applyLsEnv;
    if (electron && electron.ipcMain && typeof electron.ipcMain.handle === 'function') {
      electron.ipcMain.handle('cca:ag-portal:snapshot', async (evt, opts) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        const snap = await querySnapshot(opts);
        return isTrustedPortalEvent(evt) ? snap : { ok: false, error: 'untrusted_sender' };
      });
      electron.ipcMain.handle('cca:ag-portal:can-display', (evt, generation) => {
        if (!isTrustedPortalEvent(evt) || switching || routeRestartCount !== generation) return false;
        if (isPrivacyHidden()) {
          lastBalance = null;
          return false;
        }
        return hasBalanceHelper ? !lastState.amountMasked : activeRoute.slot === 'provider';
      });
      electron.ipcMain.handle('cca:ag-portal:switch-route', (evt, slot) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        return switchRoute(slot, (target, phase) => {
          if (isTrustedPortalEvent(evt)) evt.senderFrame.send('cca:ag-portal:restarting', target, phase);
        });
      });
      electron.ipcMain.handle('cca:ag-portal:open-action', (evt, actionId) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        return openAction(actionId);
      });
      electron.ipcMain.handle('cca:ag-portal:open-website', async (evt) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        if (websiteUrl) return openLink(websiteUrl);
        return { ok: false };
      });
    }
  }

  return {
    applyLsEnv,
    querySnapshot,
    switchRoute,
    openAction,
    install,
    getState: () => Object.assign({}, lastState),
  };
}

const WIN_CRED_READ_PS = [
  "$t = $env:CCA_CRED_TARGET",
  "if ([string]::IsNullOrWhiteSpace($t)) { exit 1 }",
  "Add-Type -TypeDefinition @'",
  "using System;",
  "using System.Runtime.InteropServices;",
  "using System.Text;",
  "public static class CcaCredReader {",
  "  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]",
  "  private struct CREDENTIAL {",
  "    public uint Flags; public uint Type; public string TargetName; public string Comment;",
  "    public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;",
  "    public uint CredentialBlobSize; public IntPtr CredentialBlob; public uint Persist;",
  "    public uint AttributeCount; public IntPtr Attributes; public string TargetAlias; public string UserName;",
  "  }",
  "  [DllImport(\"advapi32.dll\", SetLastError = true, CharSet = CharSet.Unicode)]",
  "  private static extern bool CredReadW(string target, uint type, uint flags, out IntPtr cred);",
  "  [DllImport(\"advapi32.dll\", SetLastError = true)]",
  "  private static extern void CredFree(IntPtr cred);",
  "  public static string Read(string target) {",
  "    IntPtr ptr;",
  "    if (!CredReadW(target, 1, 0, out ptr)) {",
  "      if (Marshal.GetLastWin32Error() == 1168) return \"\";",
  "      throw new InvalidOperationException();",
  "    }",
  "    if (ptr == IntPtr.Zero) throw new InvalidOperationException();",
  "    try {",
  "      var c = (CREDENTIAL)Marshal.PtrToStructure(ptr, typeof(CREDENTIAL));",
  "      if (c.CredentialBlobSize == 0 || c.CredentialBlobSize > 4096 || c.CredentialBlob == IntPtr.Zero) return \"\";",
  "      var buf = new byte[c.CredentialBlobSize];",
  "      Marshal.Copy(c.CredentialBlob, buf, 0, buf.Length);",
  "      return Encoding.UTF8.GetString(buf);",
  "    } finally { CredFree(ptr); }",
  "  }",
  "}",
  "'@ -ErrorAction Stop",
  "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8",
  "try { [Console]::Write([CcaCredReader]::Read($t)) } catch { exit 2 }",
].join("\n");

const GATEWAY_CREDENTIAL = 'cca-ag-portal:gateway-api-key';
function validSecret(value) {
  return typeof value === 'string' && value.trim() && !/[\r\n\0]/.test(value) ? value.trim() : '';
}

function credentialCommand() {
  return [
    path.win32.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe'),
    ['-NoProfile', '-NonInteractive', '-Command', WIN_CRED_READ_PS],
    {
      env: { ...process.env, CCA_CRED_TARGET: GATEWAY_CREDENTIAL },
      windowsHide: true, timeout: 15000, maxBuffer: 16384, encoding: 'utf8',
    },
  ];
}

function checkGatewayCredential(ref) {
  if (process.platform !== 'win32' || ref !== GATEWAY_CREDENTIAL) return { error: 'provider_not_configured' };
  return new Promise(resolve => {
    try {
      require('node:child_process').execFile(...credentialCommand(), (error, stdout) => {
        if (error) {
          resolve({ error: error.killed || error.code === 'ETIMEDOUT' ? 'secret_timeout' : 'secret_read_failed' });
          return;
        }
        const value = validSecret(stdout);
        resolve(value ? { value } : { error: stdout ? 'secret_read_failed' : 'secret_missing' });
      });
    } catch {
      resolve({ error: 'secret_read_failed' });
    }
  });
}

function defaultReadSecret(ref, cache) {
  if (ref !== GATEWAY_CREDENTIAL || process.platform !== 'win32') return '';
  if (cache && cache.has(ref)) {
    return cache.get(ref);
  }
  // Startup environment construction is synchronous. An interactive switch
  // has already populated the cache through the asynchronous preflight.
  try {
    const [exe, args, opts] = credentialCommand();
    const value = validSecret(execFileSync(exe, args, { ...opts, stdio: ['ignore', 'pipe', 'ignore'] }));
    if (value && cache) cache.set(ref, value);
    return value;
  } catch {
    return '';
  }
}

function readPrivacyModeHidden(routeStatePath, explicitPrivacyPath) {
  const pref = explicitPrivacyPath || (routeStatePath ? path.join(path.dirname(routeStatePath), 'privacy-mode.json') : '');
  if (!pref) return true;
  try {
    // PrivacyMode::set leaves the guard non-empty until persistence succeeds.
    const guard = fs.lstatSync(path.join(path.dirname(pref), 'privacy-display.guard'));
    const settings = fs.lstatSync(pref);
    return !guard.isFile() || guard.size !== 0 || !settings.isFile() || settings.size > 64 ||
      JSON.parse(fs.readFileSync(pref, 'utf8')) !== false;
  } catch {
    return true;
  }
}

function loadRouteStateWithMeta(filePath) {
  const fallback = {
    slot: 'official',
    gatewayUrl: '',
    wireProtocol: 'openai',
    providerLabel: '',
    secretRef: '',
    models: [],
    tierPro: '',
    tierFlash: '',
    tierFlashLite: '',
  };
  if (!filePath) return { state: fallback, fromDisk: false };
  try {
    const st = fs.lstatSync(filePath);
    if (st.isSymbolicLink() || !st.isFile()) return { state: fallback, fromDisk: false };
    const raw = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    if (!raw || typeof raw !== 'object') return { state: fallback, fromDisk: false };
    return {
      fromDisk: true,
      state: Object.assign({}, fallback, {
        slot: raw.slot === 'provider' ? 'provider' : 'official',
        gatewayUrl: typeof raw.gatewayUrl === 'string' ? raw.gatewayUrl : '',
        wireProtocol: raw.wireProtocol === 'genai' ? 'genai' : 'openai',
        providerLabel: typeof raw.providerLabel === 'string' ? raw.providerLabel : '',
        secretRef: typeof raw.secretRef === 'string' ? raw.secretRef : '',
        models: Array.isArray(raw.models) ? raw.models.filter((m) => typeof m === 'string') : [],
        tierPro: typeof raw.tierPro === 'string' ? raw.tierPro : '',
        tierFlash: typeof raw.tierFlash === 'string' ? raw.tierFlash : '',
        tierFlashLite: typeof raw.tierFlashLite === 'string' ? raw.tierFlashLite : '',
      }),
    };
  } catch {
    return { state: fallback, fromDisk: false };
  }
}

function persistRouteState(filePath, state) {
  if (!filePath) return false;
  try {
    const dir = path.dirname(filePath);
    fs.mkdirSync(dir, { recursive: true });
    if (fs.lstatSync(dir).isSymbolicLink()) return false;
    try {
      if (fs.lstatSync(filePath).isSymbolicLink()) return false;
    } catch (err) {
      if (!err || err.code !== 'ENOENT') return false;
    }
    replaceConfigFile(filePath, JSON.stringify(state, null, 2) + '\n');
    return true;
  } catch {
    // Non-fatal: route remains active in memory for current session.
    return false;
  }
}

function pinnedLookup(hostname, opts, cb) {
  dns.lookup(hostname, { all: true }, (err, addresses) => {
    if (err || !Array.isArray(addresses) || addresses.length === 0) {
      cb(err || new Error('dns_failed'));
      return;
    }
    if (addresses.some((a) => !isPublicIp(a.address) && !(a.family === 4 && isTunFakeIpV4(a.address)))) {
      cb(new Error('non_public_ip_blocked'));
      return;
    }
    if (opts && opts.all) {
      cb(null, addresses);
    } else {
      cb(null, addresses[0].address, addresses[0].family);
    }
  });
}

function defaultFetchJson(url, bearerToken) {
  return new Promise((resolve, reject) => {
    if (!isSafeHttpsUrl(url)) {
      reject(new Error('unsafe_url'));
      return;
    }
    const headers = { Accept: 'application/json' };
    if (bearerToken) headers.Authorization = `Bearer ${bearerToken}`;
    const req = https.request(url, { method: 'GET', headers, timeout: 6000, lookup: pinnedLookup }, (res) => {
      res.on('error', reject);
      if (res.statusCode >= 300 && res.statusCode < 400) {
        res.destroy();
        reject(new Error('redirect_blocked'));
        return;
      }
      const ctype = String(res.headers['content-type'] || '').toLowerCase();
      if (ctype && !ctype.includes('json')) {
        res.destroy();
        reject(new Error('invalid_content_type'));
        return;
      }
      let body = '';
      res.setEncoding('utf8');
      res.on('data', (chunk) => {
        if (body.length + chunk.length > 65536) {
          res.destroy();
          reject(new Error('response_too_large'));
          return;
        }
        body += chunk;
      });
      res.on('end', () => {
        if (res.statusCode < 200 || res.statusCode >= 300) {
          reject(new Error(`http_${res.statusCode}`));
          return;
        }
        try {
          resolve(JSON.parse(body));
        } catch {
          reject(new Error('invalid_json'));
        }
      });
    });
    req.on('error', reject);
    req.on('timeout', () => { req.destroy(); reject(new Error('timeout')); });
    req.end();
  });
}

function install(context) {
  let electron = null;
  try { electron = require('electron'); } catch {}
  const runtime = createRuntime({
    electron,
    languageServer: context && context.languageServer,
    config: context && context.config,
  });
  runtime.install();
  return runtime;
}

module.exports = {
  GATEWAY_ENV_KEYS,
  createRuntime,
  defaultReadSecret,
  install,
  isPublicIp,
  isSafeHttpsUrl,
  isTrustedLoopbackHubUrl,
  isTrustedPortalEvent,
};
