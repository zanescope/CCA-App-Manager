const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const portalMain = require('../crates/adapters/antigravity/src/portal/main.cjs');

test('Antigravity portal main runtime injects/clears AGY_LLM_GATEWAY_* cleanly without touching OAuth', async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-portal-test-'));
  const routeFile = path.join(tmpDir, 'route.json');
  fs.writeFileSync(
    routeFile,
    JSON.stringify({
      slot: 'provider',
      gatewayUrl: 'https://gateway.example.com/v1',
      wireProtocol: 'openai',
      providerLabel: 'DemoGW',
      secretRef: 'gw-key',
      models: ['gpt-5', 'claude-sonnet-4-5'],
      tierPro: 'gpt-5',
    })
  );

  let restarts = 0;
  let trayInserted = null;
  const handlers = new Map();
  const runtime = portalMain.createRuntime({
    electron: {
      ipcMain: { handle: (ch, fn) => handlers.set(ch, fn) },
      shell: { openExternal: async () => {} },
    },
    tray: { insertTrayMenuItem: (pos, item) => { trayInserted = { pos, item }; } },
    languageServer: { ccaRestartForRoute: async () => { restarts += 1; } },
    readSecret: (ref) => (ref === 'gw-key' ? 'sk-secret-provider' : ''),
    fetchJson: async () => ({ keyValid: true, displayAmount: '$42.00' }),
    config: {
      brandName: 'CCA Portal',
      routeStatePath: routeFile,
      balanceEndpointUrl: 'https://gateway.example.com/v1/usage',
      websiteUrl: 'https://portal.example.com',
      allowRouteSwitch: true,
    },
  });

  runtime.install();
  assert.ok(trayInserted && trayInserted.item.id === 'cca-ag-portal-menu');
  assert.ok(handlers.has('cca:ag-portal:snapshot'));
  assert.ok(handlers.has('cca:ag-portal:switch-route'));

  // Provider mode populates AGY_LLM_GATEWAY_*
  const env1 = { EXISTING_VAR: 'keep' };
  runtime.applyLsEnv(env1);
  assert.equal(env1.EXISTING_VAR, 'keep');
  assert.equal(env1.AGY_LLM_GATEWAY_URL, 'https://gateway.example.com/v1');
  assert.equal(env1.AGY_LLM_GATEWAY_API_KEY, 'sk-secret-provider');
  assert.equal(env1.AGY_LLM_GATEWAY_WIRE_PROTOCOL, 'openai');
  assert.equal(env1.AGY_LLM_GATEWAY_MODELS, 'gpt-5,claude-sonnet-4-5');

  // Privacy: default snapshot omits balance amount
  const masked = await runtime.querySnapshot({ includeAmount: false });
  assert.equal(masked.amountMasked, true);
  assert.equal(masked.amountDisplay, null);
  assert.equal(masked.keyStatus, 'valid');

  // Explicit reveal shows amount
  const revealed = await runtime.querySnapshot({ includeAmount: true });
  assert.equal(revealed.amountMasked, false);
  assert.equal(revealed.amountDisplay, '$42.00');

  // Switch back to official clears all AGY_LLM_GATEWAY_* and restarts LS in-window
  const sw = await runtime.switchRoute('official');
  assert.equal(sw.ok, true);
  assert.equal(sw.activeSlot, 'official');
  assert.equal(restarts, 1);

  const env2 = {
    EXISTING_VAR: 'keep',
    AGY_LLM_GATEWAY_URL: 'stale',
    AGY_LLM_GATEWAY_API_KEY: 'stale',
  };
  runtime.applyLsEnv(env2);
  assert.equal(env2.EXISTING_VAR, 'keep');
  assert.equal(env2.AGY_LLM_GATEWAY_URL, undefined);
  assert.equal(env2.AGY_LLM_GATEWAY_API_KEY, undefined);

  fs.rmSync(tmpDir, { recursive: true, force: true });
});

test('Antigravity portal main runtime discards stale late balance responses', async () => {
  let resolveFirst;
  let call = 0;
  const runtime = portalMain.createRuntime({
    electron: {},
    readSecret: () => 'sk-test',
    fetchJson: () => {
      call += 1;
      if (call === 1) {
        return new Promise((r) => { resolveFirst = r; });
      }
      return Promise.resolve({ keyValid: true, displayAmount: '$99.99' });
    },
    config: {
      balanceEndpointUrl: 'https://gateway.example.com/v1/usage',
    },
  });

  const p1 = runtime.querySnapshot({ includeAmount: true });
  const p2 = runtime.querySnapshot({ includeAmount: false });
  const res2 = await p2;
  assert.equal(res2.amountMasked, true);
  assert.equal(res2.amountDisplay, null);

  resolveFirst({ keyValid: true, displayAmount: '$11.11' });
  const res1 = await p1;
  assert.equal(res1.stale, true);
  assert.equal(runtime.getState().amountDisplay, null);
});

test('Antigravity portal validates gateway URLs and isolates secret resolution + cache clearing', async () => {
  assert.equal(portalMain.isSafeGatewayUrl('https://gateway.example.com/v1'), true);
  assert.equal(portalMain.isSafeGatewayUrl('http://127.0.0.1:4312/v1'), true);
  assert.equal(portalMain.isSafeGatewayUrl('http://localhost:8080/v1'), true);
  assert.equal(portalMain.isSafeGatewayUrl('http://[::1]:9000/v1'), true);
  assert.equal(portalMain.isSafeGatewayUrl('http://remote.example.com/v1'), false);
  assert.equal(portalMain.isSafeGatewayUrl('https://user:pass@gateway.example.com/v1'), false);
  assert.equal(portalMain.isSafeGatewayUrl('javascript:alert(1)'), false);

  assert.equal(portalMain.isSafeHttpsUrl('https://portal.example.com'), true);
  assert.equal(portalMain.isSafeHttpsUrl('http://127.0.0.1:4312'), false);
  assert.equal(portalMain.isSafeHttpsUrl('http://remote.example.com'), false);

  const prevAllow = process.env.CCA_AG_PORTAL_ALLOW_TEST_SECRET_ENV;
  const prevSecret = process.env.CCA_TEST_UNIT_KEY;
  try {
    delete process.env.CCA_AG_PORTAL_ALLOW_TEST_SECRET_ENV;
    process.env.CCA_TEST_UNIT_KEY = 'sk-unit-isolated';

    assert.equal(portalMain.defaultReadSecret('env-test:CCA_TEST_UNIT_KEY'), '');
    assert.equal(portalMain.defaultReadSecret('unrelated-key-target'), '');
    assert.equal(portalMain.defaultReadSecret('bad key with spaces'), '');

    process.env.CCA_AG_PORTAL_ALLOW_TEST_SECRET_ENV = '1';
    const cache = new Map();
    assert.equal(portalMain.defaultReadSecret('env-test:CCA_TEST_UNIT_KEY', cache), 'sk-unit-isolated');
    assert.equal(cache.get('env-test:CCA_TEST_UNIT_KEY'), 'sk-unit-isolated');

    // Runtime re-reads route metadata from disk on switchRoute and tracks restarts
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-portal-disk-'));
    try {
      const routeFile = path.join(tmpDir, 'route.json');
      fs.writeFileSync(routeFile, JSON.stringify({ slot: 'official' }));
      let restarts = 0;
      const runtime = portalMain.createRuntime({
        electron: {},
        languageServer: { ccaRestartForRoute: async () => { restarts += 1; } },
        config: { routeStatePath: routeFile, allowRouteSwitch: true },
      });

      const blocked = await runtime.switchRoute('provider');
      assert.equal(blocked.ok, false);
      assert.equal(blocked.error, 'provider_not_configured');

      fs.writeFileSync(
        routeFile,
        JSON.stringify({
          slot: 'official',
          gatewayUrl: 'http://127.0.0.1:19876/v1',
          wireProtocol: 'openai',
          providerLabel: 'LocalGW',
          secretRef: 'env-test:CCA_TEST_UNIT_KEY',
        })
      );
      const swProv = await runtime.switchRoute('provider');
      assert.equal(swProv.ok, true);
      assert.equal(swProv.activeSlot, 'provider');
      assert.equal(swProv.routeRestartCount, 1);
      assert.equal(restarts, 1);

      const envProv = {};
      runtime.applyLsEnv(envProv);
      assert.equal(envProv.AGY_LLM_GATEWAY_URL, 'http://127.0.0.1:19876/v1');
      assert.equal(envProv.AGY_LLM_GATEWAY_API_KEY, 'sk-unit-isolated');

      // Rotate env value & switch to official to confirm in-process secret cache is purged
      process.env.CCA_TEST_UNIT_KEY = 'sk-unit-rotated';
      const swOff = await runtime.switchRoute('official');
      assert.equal(swOff.ok, true);
      assert.equal(swOff.routeRestartCount, 2);

      const swProv2 = await runtime.switchRoute('provider');
      assert.equal(swProv2.ok, true);
      const envProv2 = {};
      runtime.applyLsEnv(envProv2);
      assert.equal(envProv2.AGY_LLM_GATEWAY_API_KEY, 'sk-unit-rotated');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  } finally {
    if (prevAllow === undefined) delete process.env.CCA_AG_PORTAL_ALLOW_TEST_SECRET_ENV;
    else process.env.CCA_AG_PORTAL_ALLOW_TEST_SECRET_ENV = prevAllow;
    if (prevSecret === undefined) delete process.env.CCA_TEST_UNIT_KEY;
    else process.env.CCA_TEST_UNIT_KEY = prevSecret;
  }
});
