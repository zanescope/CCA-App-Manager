'use strict';

// CCA-App-Manager in-process Antigravity App portal runtime (main process).
// - Zero extra background processes: runs inside Electron main process.
// - Never exposes raw API keys to renderer; privacy-masked by default until explicit reveal.
// - Zero test-only environment backdoors or cleartext HTTP in production.
// - Supports in-window Official OAuth <-> Provider Gateway (`AGY_LLM_GATEWAY_*`) switching
//   by restarting `language_server` via Antigravity's built-in `onPortChanged` reload flow.

const { execFileSync } = require('child_process');
const dns = require('dns');
const fs = require('fs');
const http = require('http');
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

function isSafeGatewayUrl(raw, opts) {
  if (isSafeHttpsUrl(raw)) return true;
  if (opts && opts.allowLoopbackForTest === true) {
    if (typeof raw !== 'string' || !raw.trim() || /[\r\n\0\\]/.test(raw)) return false;
    try {
      const parsed = new URL(raw.trim());
      if (parsed.username || parsed.password) return false;
      const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, '');
      return (parsed.protocol === 'http:' || parsed.protocol === 'https:') && (host === '127.0.0.1' || host === 'localhost' || host === '::1');
    } catch {
      return false;
    }
  }
  return false;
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
  if (!evt || typeof evt !== 'object') return false;
  if (evt.senderFrame && evt.senderFrame.parent) {
    return false;
  }
  if (evt.senderFrame && evt.sender && evt.sender.mainFrame) {
    if (evt.senderFrame !== evt.sender.mainFrame) {
      return false;
    }
  }
  const frameUrl = String(
    (evt.senderFrame && evt.senderFrame.url) ||
      (evt.sender && evt.sender.mainFrame && evt.sender.mainFrame.url) ||
      ''
  ).trim();
  if (frameUrl && !/^(file|app|vscode-file):/i.test(frameUrl) && !isTrustedLoopbackHubUrl(frameUrl)) {
    return false;
  }
  return true;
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

function disableUserConfigGatewayIfEnabled(explicitPath) {
  try {
    const cfgPath = explicitPath || path.join(os.homedir(), '.gemini', 'config', 'config.json');
    const st = fs.lstatSync(cfgPath);
    if (st.isSymbolicLink() || !st.isFile()) return;
    const raw = fs.readFileSync(cfgPath, 'utf8');
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return;
    const gw = parsed.gateway;
    if (!gw || typeof gw !== 'object' || gw.enabled !== true) return;
    const next = Object.assign({}, parsed, {
      gateway: Object.assign({}, gw, { enabled: false }),
    });
    const tmp = `${cfgPath}.${process.pid}.${Date.now()}.${Math.random().toString(16).slice(2, 8)}.tmp`;
    try {
      fs.writeFileSync(tmp, JSON.stringify(next, null, 2) + '\n', { encoding: 'utf8', mode: 0o600, flag: 'wx' });
      fs.renameSync(tmp, cfgPath);
    } catch {
      try { fs.unlinkSync(tmp); } catch {}
    }
  } catch {
    // Non-fatal: missing or unreadable user config leaves env-based route control authoritative.
  }
}

function createRuntime(deps) {
  const electron = deps.electron;
  const config = Object.assign({}, DEFAULT_CONFIG, deps.config || {});
  const allowLoopbackForTest = Boolean(deps.allowLoopbackForTest);
  const urlOpts = { allowLoopbackForTest };
  const secretCache = new Map();
  const readSecret = typeof deps.readSecret === 'function'
    ? deps.readSecret
    : (ref) => defaultReadSecret(ref, secretCache);
  const fetchJson = typeof deps.fetchJson === 'function'
    ? deps.fetchJson
    : (url, token) => defaultFetchJson(url, token, urlOpts);
  const isPrivacyHidden = typeof deps.isPrivacyHidden === 'function'
    ? deps.isPrivacyHidden
    : () => readPrivacyModeHidden(config.routeStatePath, config.privacyStatePath);
  const languageServer = deps.languageServer || null;
  const tray = deps.tray || null;
  const badgeIconDataUrl = sanitizeBadgeIcon(config.badgeIconDataUrl);
  const themeAccent = sanitizeThemeAccent(config.themeAccent);
  const safeActions = sanitizeActions(config.actions);
  const publicActions = safeActions.map(({ id, label }) => ({ id, label }));
  const hasBalanceEndpoint = isSafeGatewayUrl(config.balanceEndpointUrl, urlOpts);

  let routeStateResult = loadRouteStateWithMeta(config.routeStatePath);
  let activeRoute = routeStateResult.state;
  let snapshotSeq = 0;
  let routeRestartCount = 0;
  let switching = false;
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
    websiteUrl: isSafeHttpsUrl(config.websiteUrl) ? config.websiteUrl : null,
    allowRouteSwitch: Boolean(config.allowRouteSwitch),
    routeRestartCount: 0,
    lastError: null,
  };

  function applyLsEnv(envObj) {
    if (!envObj || typeof envObj !== 'object') return;
    for (const key of GATEWAY_ENV_KEYS) {
      delete envObj[key];
    }
    if (activeRoute.slot !== 'provider') {
      return;
    }
    if (!isSafeGatewayUrl(activeRoute.gatewayUrl, urlOpts)) {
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
    const includeAmount = !privacyLocked && Boolean(opts && opts.includeAmount);
    const seq = ++snapshotSeq;
    const diskMeta = loadRouteStateWithMeta(config.routeStatePath);
    const hasConfiguredRoute = (r) =>
      Boolean(
        r &&
          isSafeGatewayUrl(r.gatewayUrl, urlOpts) &&
          typeof r.secretRef === 'string' &&
          r.secretRef.trim().length > 0
      );
    const hasProviderConfig = hasConfiguredRoute(diskMeta.state) || hasConfiguredRoute(activeRoute);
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
      hasBalanceEndpoint,
      hasProviderConfig,
      actions: publicActions,
      activeSlot: effectiveSlot,
      wireProtocol: effectiveWire,
      providerLabel: effectiveProviderLabel,
      websiteUrl: isSafeHttpsUrl(config.websiteUrl) ? config.websiteUrl : null,
      allowRouteSwitch: Boolean(config.allowRouteSwitch),
      routeRestartCount,
    };

    // Never read provider secrets or contact provider balance endpoints while on Official OAuth.
    if (switching) return { stale: true, seq };
    if (effectiveSlot !== 'provider') {
      lastState = Object.assign({}, base, {
        keyStatus: 'official',
        amountMasked: true,
        amountDisplay: null,
        lastError: null,
      });
      return lastState;
    }

    if (
      !hasBalanceEndpoint ||
      !isSafeGatewayUrl(activeRoute.gatewayUrl, urlOpts) ||
      !sameOrigin(config.balanceEndpointUrl, activeRoute.gatewayUrl)
    ) {
      lastState = Object.assign({}, base, {
        keyStatus: 'unverified',
        amountMasked: true,
        amountDisplay: null,
        lastError: null,
      });
      return lastState;
    }

    const token = String(readSecret(activeRoute.secretRef || '') || '').trim();
    try {
      if (!token) throw new Error('no_key');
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
      if (includeAmount && keyValid && !isPrivacyHidden()) {
        if (account) amountText = '¥' + data.balance.toFixed(2);
        else if (typeof data.displayAmount === 'string' && !data.displayAmount.includes(token)) {
          amountText = data.displayAmount;
        }
      }
      lastState = Object.assign({}, base, {
        keyStatus: keyValid ? 'valid' : keyInvalid ? 'invalid' : 'unverified',
        amountMasked: !includeAmount || amountText === null,
        amountDisplay: amountText,
        lastError: null,
      });
      return lastState;
    } catch (err) {
      if (seq !== snapshotSeq) {
        return { stale: true, seq };
      }
      lastState = Object.assign({}, base, {
        keyStatus: 'unverified',
        amountMasked: true,
        amountDisplay: null,
        lastError: err && err.message ? String(err.message) : 'query_failed',
      });
      return lastState;
    }
  }

  async function switchRoute(targetSlot) {
    if (!config.allowRouteSwitch) {
      return { ok: false, error: 'route_switch_disabled' };
    }
    if (switching) {
      return { ok: false, error: 'switch_in_progress' };
    }
    switching = true;
    const previousRoute = Object.assign({}, activeRoute);
    const previousMeta = routeStateResult;
    try {
      // Re-read full route state from disk so cleared/deleted provider metadata is respected.
      const diskMeta = loadRouteStateWithMeta(config.routeStatePath);
      const diskRoute = diskMeta.state;
      const nextSlot = targetSlot === 'provider' ? 'provider' : 'official';
      const candidateRoute = Object.assign({}, diskRoute, { slot: nextSlot });
      if (
        nextSlot === 'provider' &&
        (!isSafeGatewayUrl(candidateRoute.gatewayUrl, urlOpts) ||
          typeof candidateRoute.secretRef !== 'string' ||
          !candidateRoute.secretRef.trim())
      ) {
        return { ok: false, error: 'provider_not_configured' };
      }
      if (nextSlot === 'provider') {
        const keyCheck = String(readSecret(candidateRoute.secretRef || '') || '').trim();
        if (!keyCheck || /[\r\n\0]/.test(keyCheck)) {
          return { ok: false, error: 'secret_unavailable' };
        }
      }
      if (nextSlot === 'official') {
        secretCache.clear();
        disableUserConfigGatewayIfEnabled(config.userConfigPath);
      }
      ++snapshotSeq; // Drop any in-flight balance reply for the previous route.
      activeRoute = candidateRoute;
      routeStateResult = { state: activeRoute, fromDisk: true };
      if (languageServer && typeof languageServer.ccaRestartForRoute === 'function') {
        await languageServer.ccaRestartForRoute();
        routeRestartCount += 1;
      }
      persistRouteState(config.routeStatePath, activeRoute);
      lastState = Object.assign({}, lastState, {
        activeSlot: nextSlot,
        wireProtocol: activeRoute.wireProtocol || null,
        providerLabel: activeRoute.providerLabel || null,
        keyStatus: nextSlot === 'official' ? 'official' : 'unverified',
        amountMasked: true,
        amountDisplay: null,
        routeRestartCount,
        lastError: null,
      });
      return { ok: true, activeSlot: nextSlot, routeRestartCount };
    } catch (err) {
      activeRoute = previousRoute;
      routeStateResult = previousMeta;
      return {
        ok: false,
        error: err && err.message ? String(err.message) : 'route_switch_failed',
      };
    } finally {
      switching = false;
    }
  }

  async function openAction(actionId) {
    if (!electron || !electron.shell || typeof electron.shell.openExternal !== 'function') {
      return { ok: false, error: 'shell_unavailable' };
    }
    const id = typeof actionId === 'string' ? actionId.trim() : '';
    const matched = safeActions.find((item) => item.id === id);
    if (!matched) {
      return { ok: false, error: 'unknown_action' };
    }
    await electron.shell.openExternal(matched.url);
    return { ok: true };
  }

  function install() {
    globalThis.__ccaAgPortalApplyLsEnv = applyLsEnv;
    if (electron && electron.ipcMain && typeof electron.ipcMain.handle === 'function') {
      electron.ipcMain.handle('cca:ag-portal:snapshot', (evt, opts) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        return querySnapshot(opts);
      });
      electron.ipcMain.handle('cca:ag-portal:switch-route', (evt, slot) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        return switchRoute(slot);
      });
      electron.ipcMain.handle('cca:ag-portal:open-action', (evt, actionId) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        return openAction(actionId);
      });
      electron.ipcMain.handle('cca:ag-portal:open-website', async (evt) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        if (isSafeHttpsUrl(config.websiteUrl) && electron.shell) {
          await electron.shell.openExternal(config.websiteUrl);
          return { ok: true };
        }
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
  "    if (!CredReadW(target, 1, 0, out ptr) || ptr == IntPtr.Zero) return \"\";",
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
  "[Console]::Write([CcaCredReader]::Read($t))",
].join("\n");

function defaultReadSecret(secretRef, cache) {
  const ref = typeof secretRef === 'string' ? secretRef.trim() : '';
  if (!ref || ref.length > 160 || !/^[A-Za-z0-9._:/-]+$/.test(ref)) {
    return '';
  }
  if (cache && cache.has(ref)) {
    return cache.get(ref);
  }
  if (process.platform === 'win32' && ref.startsWith('cca-ag-portal:')) {
    try {
      const value = execFileSync(
        'powershell.exe',
        ['-NoProfile', '-NonInteractive', '-Command', WIN_CRED_READ_PS],
        {
          env: Object.assign({}, process.env, { CCA_CRED_TARGET: ref }),
          windowsHide: true,
          timeout: 5000,
          encoding: 'utf8',
          stdio: ['ignore', 'pipe', 'ignore'],
        },
      );
      const trimmed = typeof value === 'string' ? value.trim() : '';
      if (trimmed && !/[\r\n\0]/.test(trimmed)) {
        if (cache) cache.set(ref, trimmed);
        return trimmed;
      }
    } catch {
      // Fail closed if OS credential read is unavailable or times out.
    }
  }
  return '';
}

function readPrivacyModeHidden(routeStatePath, explicitPrivacyPath) {
  const guardPath = explicitPrivacyPath || (routeStatePath ? path.join(path.dirname(routeStatePath), 'privacy-mode.json') : '');
  if (!guardPath) return false;
  try {
    const st = fs.lstatSync(guardPath);
    if (st.isSymbolicLink() || !st.isFile()) return true;
    const raw = JSON.parse(fs.readFileSync(guardPath, 'utf8'));
    if (typeof raw === 'boolean') return raw;
    if (raw && typeof raw === 'object') {
      return raw.hidden === true || raw.privacyMode === true;
    }
    return true;
  } catch (err) {
    if (err && err.code === 'ENOENT') return false;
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
  if (!filePath) return;
  try {
    const dir = path.dirname(filePath);
    fs.mkdirSync(dir, { recursive: true });
    if (fs.lstatSync(dir).isSymbolicLink()) return;
    try {
      if (fs.lstatSync(filePath).isSymbolicLink()) return;
    } catch (err) {
      if (!err || err.code !== 'ENOENT') return;
    }
    const tmp = `${filePath}.${process.pid}.${Date.now()}.${Math.random().toString(16).slice(2, 8)}.tmp`;
    try {
      fs.writeFileSync(tmp, JSON.stringify(state, null, 2) + '\n', { encoding: 'utf8', mode: 0o600, flag: 'wx' });
      fs.renameSync(tmp, filePath);
    } catch {
      try { fs.unlinkSync(tmp); } catch {}
    }
  } catch {
    // Non-fatal: route remains active in memory for current session.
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

function defaultFetchJson(url, bearerToken, urlOpts) {
  return new Promise((resolve, reject) => {
    if (!isSafeGatewayUrl(url, urlOpts)) {
      reject(new Error('unsafe_url'));
      return;
    }
    const headers = { Accept: 'application/json' };
    if (bearerToken) headers.Authorization = `Bearer ${bearerToken}`;
    const transport = url.startsWith('http://') ? http : https;
    const reqOpts = { method: 'GET', headers, timeout: 6000 };
    if (!(urlOpts && urlOpts.allowLoopbackForTest)) {
      reqOpts.lookup = pinnedLookup;
    }
    const req = transport.request(url, reqOpts, (res) => {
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
    tray: context && context.tray,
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
  isSafeGatewayUrl,
  isSafeHttpsUrl,
  isTrustedLoopbackHubUrl,
  isTrustedPortalEvent,
};
