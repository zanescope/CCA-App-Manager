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
  assert.equal(trayInserted, null);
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

  // Explicit reveal shows amount when global CCA privacy mode is off
  const revealed = await runtime.querySnapshot({ includeAmount: true });
  assert.equal(revealed.amountMasked, false);
  assert.equal(revealed.amountDisplay, '$42.00');

  // Untrusted IPC event from remote web origin or subframe MUST be rejected
  const trustedEvent = {
    sender: { mainFrame: { url: 'file:///app/index.html' } },
    senderFrame: { url: 'file:///app/index.html' },
  };
  trustedEvent.senderFrame = trustedEvent.sender.mainFrame;
  const untrustedEvent = {
    sender: { mainFrame: { url: 'https://evil.example/' } },
    senderFrame: { url: 'https://evil.example/' },
  };
  const rejectedSwitch = await handlers.get('cca:ag-portal:switch-route')(untrustedEvent, { targetSlot: 'official' });
  assert.equal(rejectedSwitch.ok, false);
  assert.equal(rejectedSwitch.error, 'untrusted_sender');

  const trustedSnap = await handlers.get('cca:ag-portal:snapshot')(trustedEvent, { includeAmount: false });
  assert.equal(trustedSnap.activeSlot, 'provider');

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
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-portal-stale-'));
  const routeFile = path.join(tmpDir, 'route.json');
  fs.writeFileSync(
    routeFile,
    JSON.stringify({
      slot: 'provider',
      gatewayUrl: 'https://gateway.example.com/v1',
      secretRef: 'gw-key',
    })
  );
  let resolveFirst;
  let call = 0;
  try {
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
        routeStatePath: routeFile,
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
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('Antigravity portal validates public HTTPS URLs, blocks env-test backdoors, and reconciles disk state', async () => {
  // Production mode strictly rejects cleartext HTTP and private/loopback addresses
  assert.equal(portalMain.isSafeGatewayUrl('https://gateway.example.com/v1'), true);
  assert.equal(portalMain.isSafeGatewayUrl('http://127.0.0.1:4312/v1'), false);
  assert.equal(portalMain.isSafeGatewayUrl('http://localhost:8080/v1'), false);
  assert.equal(portalMain.isSafeGatewayUrl('http://[::1]:9000/v1'), false);
  assert.equal(portalMain.isSafeGatewayUrl('https://127.0.0.1/v1'), false);
  assert.equal(portalMain.isSafeGatewayUrl('https://169.254.169.254/latest'), false);
  assert.equal(portalMain.isSafeGatewayUrl('http://remote.example.com/v1'), false);
  assert.equal(portalMain.isSafeGatewayUrl('https://user:pass@gateway.example.com/v1'), false);
  assert.equal(portalMain.isSafeGatewayUrl('javascript:alert(1)'), false);

  // Explicit test-only loopback opt-in works without weakening production defaults
  assert.equal(portalMain.isSafeGatewayUrl('http://127.0.0.1:4312/v1', { allowLoopbackForTest: true }), true);
  assert.equal(portalMain.isSafeGatewayUrl('http://remote.example.com/v1', { allowLoopbackForTest: true }), false);

  assert.equal(portalMain.isSafeHttpsUrl('https://portal.example.com'), true);
  assert.equal(portalMain.isSafeHttpsUrl('http://127.0.0.1:4312'), false);
  assert.equal(portalMain.isSafeHttpsUrl('https://127.0.0.1:4312'), false);
  assert.equal(portalMain.isSafeHttpsUrl('http://remote.example.com'), false);

  // env-test: backdoor is permanently removed even if env var is set
  assert.equal(portalMain.defaultReadSecret('env-test:CCA_TEST_UNIT_KEY'), '');
  assert.equal(portalMain.defaultReadSecret('unrelated-key-target'), '');
  assert.equal(portalMain.defaultReadSecret('bad key with spaces'), '');

  // Runtime re-reads route metadata from disk on switchRoute, enforces privacy-mode.json, and rolls back on LS failure
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-portal-disk-'));
  try {
    const routeFile = path.join(tmpDir, 'route.json');
    const privacyFile = path.join(tmpDir, 'privacy-mode.json');
    fs.writeFileSync(routeFile, JSON.stringify({ slot: 'official' }));
    let restarts = 0;
    let currentSecret = 'sk-unit-isolated';
    const runtime = portalMain.createRuntime({
      electron: {},
      allowLoopbackForTest: true,
      readSecret: (ref) => (ref === 'cca-ag-key' ? currentSecret : ''),
      fetchJson: async () => ({ keyValid: true, displayAmount: '$55.00' }),
      languageServer: { ccaRestartForRoute: async () => { restarts += 1; } },
      config: {
        routeStatePath: routeFile,
        privacyStatePath: privacyFile,
        balanceEndpointUrl: 'http://127.0.0.1:19876/v1/usage',
        allowRouteSwitch: true,
      },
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
        secretRef: 'cca-ag-key',
      })
    );
    const swProv = await runtime.switchRoute('provider');
    assert.equal(swProv.ok, true);
    assert.equal(swProv.activeSlot, 'provider');
    assert.equal(swProv.routeRestartCount, 1);
    assert.equal(restarts, 1);

    // Global privacy-mode.json (bare boolean `true`, matching Rust PrivacyMode) overrides explicit includeAmount: true
    fs.writeFileSync(privacyFile, 'true\n');
    const forcedMasked = await runtime.querySnapshot({ includeAmount: true });
    assert.equal(forcedMasked.amountMasked, true);
    assert.equal(forcedMasked.amountDisplay, null);

    const envProv = {};
    runtime.applyLsEnv(envProv);
    assert.equal(envProv.AGY_LLM_GATEWAY_URL, 'http://127.0.0.1:19876/v1');
    assert.equal(envProv.AGY_LLM_GATEWAY_API_KEY, 'sk-unit-isolated');

    // Rotate secret & switch to official to confirm in-process secret cache is purged
    currentSecret = 'sk-unit-rotated';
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
});

test('Antigravity portal trusts loopback Hub origin, rejects spoofs/subframes, and dispatches allowlisted actions', async () => {
  const hubMainFrame = { url: 'http://127.0.0.1:52345/hub/index.html', parent: null };
  assert.equal(
    portalMain.isTrustedPortalEvent({ sender: { mainFrame: hubMainFrame }, senderFrame: hubMainFrame }),
    true
  );
  assert.equal(
    portalMain.isTrustedPortalEvent({
      sender: { mainFrame: hubMainFrame },
      senderFrame: { url: 'http://127.0.0.1:52345/sub', parent: hubMainFrame },
    }),
    false
  );
  assert.equal(
    portalMain.isTrustedPortalEvent({
      sender: { mainFrame: { url: 'http://127.0.0.1.evil.example:52345/' } },
      senderFrame: { url: 'http://127.0.0.1.evil.example:52345/' },
    }),
    false
  );
  assert.equal(
    portalMain.isTrustedPortalEvent({
      sender: { mainFrame: { url: 'http://127.0.0.1/' } },
      senderFrame: { url: 'http://127.0.0.1/' },
    }),
    false
  );

  const opened = [];
  const handlers = new Map();
  const runtime = portalMain.createRuntime({
    electron: {
      ipcMain: { handle: (ch, fn) => handlers.set(ch, fn) },
      shell: { openExternal: async (url) => { opened.push(url); } },
    },
    config: {
      brandName: 'DemoBrand',
      badgeIconDataUrl: 'data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=',
      themeAccent: '#F59E0B',
      actions: [
        { id: 'balance', label: '查余额 · 充值', url: 'https://portal.example.com/console/topup' },
        { id: 'bad', label: 'Bad', url: 'javascript:alert(1)' },
      ],
    },
  });
  runtime.install();

  const trustedEvt = { sender: { mainFrame: hubMainFrame }, senderFrame: hubMainFrame };
  const snap = await handlers.get('cca:ag-portal:snapshot')(trustedEvt, { includeAmount: false });
  assert.equal(snap.brandName, 'DemoBrand');
  assert.equal(snap.themeAccent, '#F59E0B');
  assert.equal(snap.hasBalanceEndpoint, false);
  assert.deepEqual(snap.actions, [{ id: 'balance', label: '查余额 · 充值' }]);

  const okAction = await handlers.get('cca:ag-portal:open-action')(trustedEvt, 'balance');
  assert.equal(okAction.ok, true);
  assert.deepEqual(opened, ['https://portal.example.com/console/topup']);

  const badAction = await handlers.get('cca:ag-portal:open-action')(trustedEvt, 'bad');
  assert.equal(badAction.ok, false);
  assert.equal(badAction.error, 'unknown_action');
});

test('Antigravity portal preload integrates into Settings footer row (expanded/compact) and bottom-left (collapsed)', async () => {
  const vm = require('node:vm');
  const { Window } = await import('happy-dom');
  const win = new Window({ url: 'http://127.0.0.1:52345/', width: 1200, height: 720 });
  const doc = win.document;

  const sidebar = doc.createElement('aside');
  const settingsBtn = doc.createElement('button');
  settingsBtn.textContent = '设置';
  sidebar.appendChild(settingsBtn);
  doc.body.appendChild(sidebar);

  let sidebarWidth = 228;
  let sidebarVisible = true;
  sidebar.getBoundingClientRect = () =>
    sidebarVisible ? { left: 0, top: 0, right: sidebarWidth, bottom: 720, width: sidebarWidth, height: 720 } : { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };
  settingsBtn.getBoundingClientRect = () =>
    sidebarVisible ? { left: 12, top: 676, right: sidebarWidth - 12, bottom: 708, width: sidebarWidth - 24, height: 32 } : { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };

  const widgetSrc = fs.readFileSync(
    path.join(__dirname, '../crates/adapters/shared/portal-widget.js'),
    'utf8'
  );
  const preloadSrc = fs.readFileSync(
    path.join(__dirname, '../crates/adapters/antigravity/src/portal/preload.js'),
    'utf8'
  );
  const ipcCalls = [];
  const sandbox = {
    window: win,
    document: doc,
    NodeFilter: win.NodeFilter,
    MutationObserver: win.MutationObserver,
    ResizeObserver: win.ResizeObserver,
    setTimeout,
    clearTimeout,
    __ccaAgPortalTestIpc: {
      invoke: async (ch, arg) => {
        ipcCalls.push([ch, arg]);
        if (ch === 'cca:ag-portal:snapshot') {
          return {
            brandName: 'DemoBrand',
            activeSlot: 'official',
            hasProviderConfig: true,
            hasBalanceEndpoint: false,
            amountMasked: true,
            allowRouteSwitch: true,
            actions: [{ id: 'balance', label: '查余额 · 充值' }],
          };
        }
        return { ok: true };
      },
    },
  };
  sandbox.globalThis = sandbox;
  vm.runInNewContext(`${widgetSrc}\n${preloadSrc}`, sandbox);
  await new Promise((r) => setTimeout(r, 20));

  const host = doc.getElementById('cca-ag-portal-host');
  assert.ok(host && host.shadowRoot);
  const toggle = host.shadowRoot.querySelector('[data-cca-ag-toggle="1"]');
  assert.equal(toggle.getAttribute('data-cca-ag-layout'), 'expanded');
  assert.equal(toggle.textContent.includes('DemoBrand'), true);
  assert.equal(toggle.style.top, '678px');

  // Narrow sidebar -> compact icon-only inside Settings footer row
  sidebarWidth = 152;
  sandbox.__ccaAgPortalReposition();
  assert.equal(toggle.getAttribute('data-cca-ag-layout'), 'expanded-compact');

  // Collapsed sidebar -> docks cleanly at bottom-left corner
  sidebarVisible = false;
  sandbox.__ccaAgPortalReposition();
  assert.equal(toggle.getAttribute('data-cca-ag-layout'), 'collapsed');
  assert.equal(toggle.style.left, '12px');
  assert.equal(toggle.style.bottom, '10px');

  // Settings overlay open -> hides cleanly without overlapping Settings navigation
  sidebarVisible = true;
  const settingsModal = doc.createElement('div');
  settingsModal.setAttribute('data-testid', 'settings-sidebar');
  settingsModal.getBoundingClientRect = () => ({ left: 0, top: 0, right: 240, bottom: 720, width: 240, height: 720 });
  doc.body.appendChild(settingsModal);
  sandbox.__ccaAgPortalReposition();
  assert.equal(toggle.getAttribute('data-cca-ag-layout'), 'hidden');

  await win.happyDOM.close();
});

test('Antigravity presents accountAvailable CNY only for an explicit reveal on the active origin', async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-cny-'));
  t.after(() => fs.rmSync(dir,{recursive:true,force:true}));
  const routeStatePath = path.join(dir,'route.json');
  fs.writeFileSync(routeStatePath,JSON.stringify({
    slot:'provider',gatewayUrl:'https://gateway.example.com/v1',wireProtocol:'openai',secretRef:'gw-key',models:['demo']
  }));
  let hidden = false, calls = 0;
  const valid = {scope:'accountAvailable',currency:'CNY',balance:12.34};
  let body = valid;
  const make = (origin) => portalMain.createRuntime({
    config:{routeStatePath,balanceEndpointUrl:origin+'/api/client/balance'},
    readSecret:()=> 'synthetic-only',isPrivacyHidden:()=>hidden,
    fetchJson:async()=> { calls++; return body; }
  });
  const runtime=make('https://gateway.example.com');
  const read=()=>runtime.querySnapshot({includeAmount:true});
  assert.equal((await runtime.querySnapshot({includeAmount:false})).amountDisplay,null);
  assert.equal((await read()).amountDisplay,'¥12.34');
  body={...valid,balance:0};
  assert.equal((await read()).amountDisplay,'¥0.00');
  for(const bad of [{currency:'USD'},{balance:'10'},{scope:'other'},{error:true},{keyValid:false}]){
    body={...valid,...bad};
    assert.equal((await read()).amountDisplay,null);
  }
  body=valid;
  const pending=read();
  hidden=true;
  assert.equal((await pending).amountDisplay,null);
  const before=calls;
  await make('https://other.example.com').querySnapshot({includeAmount:true});
  assert.equal(calls,before);
});
