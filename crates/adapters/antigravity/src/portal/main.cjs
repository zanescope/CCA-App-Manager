'use strict';

// CCA-App-Manager in-process Antigravity App portal runtime (main process).
// - Zero extra background processes: runs inside Electron main process.
// - Never exposes raw API keys to renderer; privacy-masked by default until explicit reveal.
// - Supports in-window Official OAuth <-> Provider Gateway (`AGY_LLM_GATEWAY_*`) switching
//   by restarting `language_server` via Antigravity's built-in `onPortChanged` reload flow.

const fs = require('fs');
const path = require('path');
const http = require('http');
const https = require('https');
const { execFileSync } = require('child_process');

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
});

function createRuntime(deps) {
  const electron = deps.electron;
  const config = Object.assign({}, DEFAULT_CONFIG, deps.config || {});
  const secretCache = new Map();
  const readSecret = typeof deps.readSecret === 'function'
    ? deps.readSecret
    : (ref) => defaultReadSecret(ref, secretCache);
  const fetchJson = typeof deps.fetchJson === 'function' ? deps.fetchJson : defaultFetchJson;
  const languageServer = deps.languageServer || null;
  const tray = deps.tray || null;

  let activeRoute = loadRouteState(config.routeStatePath);
  let snapshotSeq = 0;
  let routeRestartCount = 0;
  let lastState = {
    brandName: config.brandName,
    activeSlot: activeRoute.slot,
    wireProtocol: activeRoute.wireProtocol || null,
    providerLabel: activeRoute.providerLabel || null,
    keyStatus: 'unverified',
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
    if (!isSafeGatewayUrl(activeRoute.gatewayUrl)) {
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
    const includeAmount = Boolean(opts && opts.includeAmount);
    const seq = ++snapshotSeq;
    const base = {
      seq,
      brandName: config.brandName,
      activeSlot: activeRoute.slot,
      wireProtocol: activeRoute.wireProtocol || null,
      providerLabel: activeRoute.providerLabel || null,
      websiteUrl: isSafeHttpsUrl(config.websiteUrl) ? config.websiteUrl : null,
      allowRouteSwitch: Boolean(config.allowRouteSwitch),
      routeRestartCount,
    };

    if (!isSafeGatewayUrl(config.balanceEndpointUrl)) {
      lastState = Object.assign({}, base, {
        keyStatus: activeRoute.slot === 'official' ? 'official' : 'unverified',
        amountMasked: !includeAmount,
        amountDisplay: null,
        lastError: null,
      });
      return lastState;
    }

    const token = String(readSecret(activeRoute.secretRef || '') || '').trim();
    try {
      const data = await fetchJson(config.balanceEndpointUrl, token);
      if (seq !== snapshotSeq) {
        return { stale: true, seq };
      }
      const keyValid = data && data.keyValid === true;
      const keyInvalid = data && data.keyValid === false;
      const amountText = includeAmount && keyValid && typeof data.displayAmount === 'string'
        ? data.displayAmount
        : null;
      lastState = Object.assign({}, base, {
        keyStatus: keyValid ? 'valid' : keyInvalid ? 'invalid' : 'unverified',
        amountMasked: !includeAmount,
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
    // Re-read route state from disk in case CCA Manager updated provider metadata.
    const diskRoute = loadRouteState(config.routeStatePath);
    if (diskRoute.gatewayUrl) {
      activeRoute = Object.assign({}, activeRoute, {
        gatewayUrl: diskRoute.gatewayUrl,
        wireProtocol: diskRoute.wireProtocol,
        providerLabel: diskRoute.providerLabel,
        secretRef: diskRoute.secretRef,
        models: diskRoute.models,
        tierPro: diskRoute.tierPro,
        tierFlash: diskRoute.tierFlash,
        tierFlashLite: diskRoute.tierFlashLite,
      });
    }
    const nextSlot = targetSlot === 'provider' ? 'provider' : 'official';
    if (nextSlot === 'provider' && !isSafeGatewayUrl(activeRoute.gatewayUrl)) {
      return { ok: false, error: 'provider_not_configured' };
    }
    if (nextSlot === 'official') {
      secretCache.clear();
    }
    activeRoute = Object.assign({}, activeRoute, { slot: nextSlot });
    persistRouteState(config.routeStatePath, activeRoute);
    lastState = Object.assign({}, lastState, {
      activeSlot: nextSlot,
      amountMasked: true,
      amountDisplay: null,
    });
    if (languageServer && typeof languageServer.ccaRestartForRoute === 'function') {
      await languageServer.ccaRestartForRoute();
      routeRestartCount += 1;
      lastState.routeRestartCount = routeRestartCount;
    }
    return { ok: true, activeSlot: nextSlot, routeRestartCount };
  }

  function install() {
    globalThis.__ccaAgPortalApplyLsEnv = applyLsEnv;
    if (electron && electron.ipcMain && typeof electron.ipcMain.handle === 'function') {
      electron.ipcMain.handle('cca:ag-portal:snapshot', (_evt, opts) => querySnapshot(opts));
      electron.ipcMain.handle('cca:ag-portal:switch-route', (_evt, slot) => switchRoute(slot));
      electron.ipcMain.handle('cca:ag-portal:open-website', async () => {
        if (isSafeHttpsUrl(config.websiteUrl) && electron.shell) {
          await electron.shell.openExternal(config.websiteUrl);
          return { ok: true };
        }
        return { ok: false };
      });
    }
    if (tray && typeof tray.insertTrayMenuItem === 'function') {
      const submenu = [
        {
          label: 'Switch to Official Subscription',
          click: () => { void switchRoute('official'); },
        },
        {
          label: 'Switch to Provider Gateway',
          click: () => { void switchRoute('provider'); },
        },
      ];
      if (isSafeHttpsUrl(config.websiteUrl) && electron && electron.shell) {
        submenu.push({ type: 'separator' });
        submenu.push({
          label: 'Open Provider Portal',
          click: () => { void electron.shell.openExternal(config.websiteUrl); },
        });
      }
      tray.insertTrayMenuItem(2, {
        id: 'cca-ag-portal-menu',
        label: config.brandName,
        submenu,
      });
    }
  }

  return {
    applyLsEnv,
    querySnapshot,
    switchRoute,
    install,
    getState: () => Object.assign({}, lastState),
  };
}

function isSafeHttpsUrl(raw) {
  if (typeof raw !== 'string' || !raw.trim()) return false;
  try {
    const parsed = new URL(raw);
    return parsed.protocol === 'https:' && !parsed.username && !parsed.password;
  } catch {
    return false;
  }
}

function isSafeGatewayUrl(raw) {
  if (typeof raw !== 'string' || !raw.trim()) return false;
  try {
    const parsed = new URL(raw);
    if (parsed.username || parsed.password) return false;
    if (parsed.protocol === 'https:') return true;
    if (parsed.protocol === 'http:') {
      const host = parsed.hostname.toLowerCase();
      return host === '127.0.0.1' || host === 'localhost' || host === '[::1]' || host === '::1';
    }
    return false;
  } catch {
    return false;
  }
}

function defaultReadSecret(secretRef, cache) {
  const ref = typeof secretRef === 'string' ? secretRef.trim() : '';
  if (!ref || ref.length > 160 || !/^[A-Za-z0-9._:/-]+$/.test(ref)) {
    return '';
  }
  if (cache && cache.has(ref)) {
    return cache.get(ref);
  }
  let resolved = '';
  // Explicit isolated-test escape hatch (inactive in production unless opt-in env flag is set).
  if (
    ref.startsWith('env-test:') &&
    process.env.CCA_AG_PORTAL_ALLOW_TEST_SECRET_ENV === '1'
  ) {
    const envName = ref.slice('env-test:'.length);
    if (/^[A-Z0-9_]+$/.test(envName)) {
      resolved = String(process.env[envName] || '').trim();
    }
  } else if (process.platform === 'win32' && ref.startsWith('cca-app-manager:')) {
    resolved = readWindowsGenericCredential(ref);
  }
  if (resolved && cache) {
    cache.set(ref, resolved);
  }
  return resolved;
}

function readWindowsGenericCredential(targetName) {
  try {
    const windir = process.env.WINDIR || 'C:\\Windows';
    const psExe = path.join(windir, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
    const escaped = targetName.replace(/'/g, "''");
    const script = [
      "$ErrorActionPreference = 'Stop'",
      "Add-Type -TypeDefinition @'",
      'using System;',
      'using System.Runtime.InteropServices;',
      'using System.Text;',
      'public static class CcaCredReader {',
      '  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]',
      '  private struct CREDENTIAL {',
      '    public uint Flags; public uint Type; public IntPtr TargetName; public IntPtr Comment;',
      '    public long LastWritten; public uint CredentialBlobSize; public IntPtr CredentialBlob;',
      '    public uint Persist; public uint AttributeCount; public IntPtr Attributes;',
      '    public IntPtr TargetAlias; public IntPtr UserName;',
      '  }',
      '  [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]',
      '  private static extern bool CredRead(string target, uint type, uint flags, out IntPtr credPtr);',
      '  [DllImport("advapi32.dll", SetLastError = true)]',
      '  private static extern void CredFree(IntPtr buffer);',
      '  public static string ReadUtf8(string target) {',
      '    IntPtr ptr;',
      '    if (!CredRead(target, 1, 0, out ptr) || ptr == IntPtr.Zero) return "";',
      '    try {',
      '      var c = (CREDENTIAL)Marshal.PtrToStructure(ptr, typeof(CREDENTIAL));',
      '      if (c.CredentialBlob == IntPtr.Zero || c.CredentialBlobSize == 0) return "";',
      '      var bytes = new byte[c.CredentialBlobSize];',
      '      Marshal.Copy(c.CredentialBlob, bytes, 0, bytes.Length);',
      '      return Encoding.UTF8.GetString(bytes);',
      '    } finally { CredFree(ptr); }',
      '  }',
      '}',
      "'@",
      `[Console]::Out.Write([CcaCredReader]::ReadUtf8('${escaped}'))`,
    ].join('\n');
    const out = execFileSync(psExe, ['-NoProfile', '-NonInteractive', '-Command', script], {
      encoding: 'utf8',
      timeout: 4000,
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'ignore'],
    });
    return String(out || '').trim();
  } catch {
    return '';
  }
}

function loadRouteState(filePath) {
  const fallback = { slot: 'official', gatewayUrl: '', wireProtocol: 'openai', providerLabel: '', secretRef: '', models: [] };
  if (!filePath) return fallback;
  try {
    const raw = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    if (!raw || typeof raw !== 'object') return fallback;
    return Object.assign({}, fallback, {
      slot: raw.slot === 'provider' ? 'provider' : 'official',
      gatewayUrl: typeof raw.gatewayUrl === 'string' ? raw.gatewayUrl : '',
      wireProtocol: raw.wireProtocol === 'genai' ? 'genai' : 'openai',
      providerLabel: typeof raw.providerLabel === 'string' ? raw.providerLabel : '',
      secretRef: typeof raw.secretRef === 'string' ? raw.secretRef : '',
      models: Array.isArray(raw.models) ? raw.models.filter((m) => typeof m === 'string') : [],
      tierPro: typeof raw.tierPro === 'string' ? raw.tierPro : '',
      tierFlash: typeof raw.tierFlash === 'string' ? raw.tierFlash : '',
      tierFlashLite: typeof raw.tierFlashLite === 'string' ? raw.tierFlashLite : '',
    });
  } catch {
    return fallback;
  }
}

function persistRouteState(filePath, state) {
  if (!filePath) return;
  try {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    const tmp = `${filePath}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify(state, null, 2) + '\n', 'utf8');
    fs.renameSync(tmp, filePath);
  } catch {
    // Non-fatal: route remains active in memory for current session.
  }
}

function defaultFetchJson(url, bearerToken) {
  return new Promise((resolve, reject) => {
    const headers = { Accept: 'application/json' };
    if (bearerToken) headers.Authorization = `Bearer ${bearerToken}`;
    const transport = url.startsWith('http://') ? http : https;
    const req = transport.request(url, { method: 'GET', headers, timeout: 6000 }, (res) => {
      if (res.statusCode >= 300 && res.statusCode < 400) {
        res.resume();
        reject(new Error('redirect_blocked'));
        return;
      }
      let body = '';
      res.setEncoding('utf8');
      res.on('data', (chunk) => {
        if (body.length < 65536) body += chunk;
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
  isSafeGatewayUrl,
  isSafeHttpsUrl,
};
