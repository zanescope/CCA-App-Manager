'use strict';
const {test}=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs/promises');
const os=require('node:os');
const path=require('node:path');
const http=require('node:http');
const Module=require('node:module');
const vm = require('node:vm');
const {setTimeout:wait}=require('node:timers/promises');

test('Codex account portal masks native results before and after probes and rechecks the active route',async t=>{
  const original=process.env.LOCALAPPDATA;
  const tmp=await fs.mkdtemp(path.join(os.tmpdir(),'cca-codex-portal-fixture-'));
  const shared=path.join(tmp,'CCA-Shared-State');
  await fs.mkdir(shared);
  const preference=path.join(shared,'privacy-mode.json');
  await fs.writeFile(preference,'true');
  process.env.LOCALAPPDATA=tmp;
  const key='cca-fixture-isolated-key';
  let status='valid', calls=0;
  const server=http.createServer((req,res)=>{
    assert.equal(req.headers.authorization,'Bearer '+key);
    calls++;
    if(status==='offline'){ req.socket.destroy(); return; }
    const address=req.url;
    if(status==='privacy-change') {
      void fs.writeFile(preference,'true').then(()=>{
        res.writeHead(200,{'content-type':'application/json'});
        res.end(JSON.stringify({currency:'CNY',balance:56.79}));
      });
      return;
    }
    res.writeHead(status==='invalid'?401:200,{'content-type':'application/json'});
    const payload = address === '/balance' ? { currency:'CNY', balance:56.79 } :
      status === 'invalid' ? { error:{ code:'invalid_api_key' } } : { data:[{id:'test'}] };
    res.end(JSON.stringify(payload));
  });
  await new Promise((resolve,reject)=>server.listen(0,'127.0.0.1',resolve).once('error',reject));
  t.after(async ()=>{
    server.closeAllConnections();
    await new Promise(resolve=>server.close(resolve));
    if(original===undefined)delete process.env.LOCALAPPDATA;
    else process.env.LOCALAPPDATA=original;
  });
  let handler;
  const load=Module._load;
  Module._load=function(id,...args){
    if(id==='electron')return {
      BrowserWindow:{fromWebContents:()=>({})},
      ipcMain:{handle:(channel,fn)=>{
        assert.equal(channel,'cca:codex-account:read');
        handler=fn;
      }}
    };
    return load.call(this,id,...args);
  };
  let portal;
  try{portal=require('../crates/adapters/codex/src/account_portal/main.cjs');}
  finally{Module._load=load;}
  const origin='http://127.0.0.1:'+server.address().port;
  const provider={base_url:origin+'/v1',wire_api:'responses',requires_openai_auth:false,experimental_bearer_token:key};
  let config={model_provider:'cca_managed',model_providers:{cca_managed:provider}};
  const local={
    getConnectionState:()=> 'connected',
    getAuthMethod:async()=> 'chatgpt',
    sendAppServerRequest:async (method,args)=>{
      assert.equal(method,'config/read');assert.equal(args.includeLayers,false);
      return {config};
    }
  };
  portal.install(()=>local,{fixture:true,balance:origin+'/balance',validation:origin+'/v1/models'});
  const frame={url:'app://-/index.html'};
  const trusted = {senderFrame:frame,sender:{mainFrame:frame,getType:()=> 'window',isDestroyed:()=>false}};
  const read=async ()=>{
    await wait(760);
    const result=await handler(trusted,'account');
    assert.ok(!JSON.stringify(result).includes(key));
    return result;
  };
  const before=calls;
  assert.equal((await handler({...trusted,senderFrame:{url:frame.url}},'account')).mode,'unavailable');
  assert.equal((await handler(trusted,'account','https://outside.invalid')).mode,'unavailable');
  assert.equal(calls,before);
  assert.deepEqual(await read(),{mode:'provider',keyStatus:'valid',hidden:true});
  status='offline';
  assert.deepEqual(await read(),{mode:'provider',keyStatus:'unknown',hidden:true});
  status='valid';
  assert.deepEqual(await read(),{mode:'provider',keyStatus:'valid',hidden:true});
  status='invalid';
  assert.deepEqual(await read(),{mode:'provider',keyStatus:'invalid',hidden:true});
  status='valid';await fs.writeFile(preference,'false');
  assert.deepEqual(await read(),{mode:'provider',keyStatus:'valid',hidden:false,balanceCny:56.79});
  status='privacy-change';
  assert.deepEqual(await read(),{mode:'provider',keyStatus:'valid',hidden:true});
  const count=calls;
  config={...config,profile:'other'};
  assert.equal((await read()).mode,'unavailable');
  assert.equal(calls,count);
  config={};
  assert.deepEqual(await read(),{mode:"official",keyStatus:"not-applicable"});
  assert.equal(calls,count);
});

test('Codex unified widget follows sidebar geometry and blocks synthetic clicks', async t => {
  const { Window } = await import('happy-dom');
  const window = new Window({ url: 'app://-/index.html', width: 1200, height: 720 });
  const { document } = window;
  t.after(() => window.happyDOM.close());
  const widget = await fs.readFile(path.join(__dirname, '../crates/adapters/shared/portal-widget.js'), 'utf8');
  const preload = await fs.readFile(path.join(__dirname, '../crates/adapters/codex/src/account_portal/preload.js'), 'utf8');
  const calls = [];
  document.documentElement.dataset.codexWindowType = 'electron';
  document.body.innerHTML = '<div data-app-shell-frame data-app-shell-sidebar-open="true"><div id="app-shell-sidebar"><button aria-label="Open profile menu">User</button></div></div>';
  const sidebar = document.getElementById('app-shell-sidebar');
  sidebar.getBoundingClientRect = () => ({ left: 0, top: 0, right: 240, bottom: 720, width: 240, height: 720 });
  sidebar.querySelector('button').getBoundingClientRect = () => ({ left: 12, top: 676, right: 228, bottom: 708, width: 216, height: 32 });
  const sandbox = {
    document, window, NodeFilter: window.NodeFilter,
    MutationObserver: window.MutationObserver, ResizeObserver: window.ResizeObserver,
    process: { isMainFrame: true }, location: window.location, setTimeout, clearTimeout,
    require: () => ({ ipcRenderer: { invoke: async (...args) => {
      calls.push(args);
      return args[1] === 'meta' ? { brandName: 'Fixture' } : { mode: 'official' };
    } } }),
  };
  vm.runInNewContext(widget + '\n' + preload, sandbox);
  await wait(30);
  const host = document.getElementById('cca-codex-portal-host');
  assert.ok(host?.shadowRoot);
  const toggle = host.shadowRoot.querySelector('[data-cca-codex-toggle="1"]');
  assert.equal(host.parentElement, document.body);
  assert.equal(toggle.getAttribute('data-cca-layout'), 'expanded');
  assert.ok(toggle.textContent.includes('Fixture'));
  assert.equal(toggle.style.top, '678px');
  const initialCalls = calls.length;
  const synthetic = new window.MouseEvent('click', { bubbles: true });
  Object.defineProperty(synthetic, 'isTrusted', { value: false });
  toggle.dispatchEvent(synthetic);
  assert.equal(toggle.getAttribute('aria-expanded'), 'false');
  assert.equal(calls.length, initialCalls);
  document.querySelector('[data-app-shell-frame]').setAttribute('data-app-shell-sidebar-open', 'false');
  sandbox.__ccaCodexPortalReposition();
  assert.equal(toggle.getAttribute('data-cca-layout'), 'collapsed');
  assert.equal(toggle.style.left, '12px');
  assert.equal(toggle.style.bottom, '10px');
  document.documentElement.dataset.codexWindowType = 'settings';
  sandbox.__ccaCodexPortalReposition();
  assert.equal(toggle.getAttribute('data-cca-layout'), 'hidden');
  document.documentElement.dataset.codexWindowType = 'electron';
  sandbox.__ccaCodexPortalReposition();
  assert.equal(toggle.getAttribute('data-cca-layout'), 'collapsed');
  assert.equal(document.querySelectorAll('#cca-codex-portal-host').length, 1);
});

test('Windows View menu opens only the owning top-level Codex window', async () => {
  const source = await fs.readFile(path.join(__dirname, '../crates/adapters/codex/src/account_portal/main.cjs'), 'utf8');
  const sends = [];
  const windows = new Map();
  function makeWindow(url, type = 'window', destroyed = false) {
    const webContents = {
      mainFrame: {url}, getType: () => type, isDestroyed: () => destroyed,
      send: (...args) => sends.push(args),
    };
    const owner = {webContents, isDestroyed: () => destroyed};
    windows.set(webContents, owner);
    return owner;
  }
  const electron = {
    BrowserWindow: {fromWebContents: contents => windows.get(contents)},
    ipcMain: {handle: () => assert.fail('menu construction must not register an IPC handler')},
  };
  const load = platform => {
    const module = {exports: {}};
    vm.runInNewContext(source, {
      module, process: {platform}, require: id => id === 'electron' ? electron : require(id),
      TextDecoder, URL,
    });
    return module.exports.withWindowsMenu;
  };
  const fileMenu = {id: 'file', submenu: []};
  const viewMenu = {id: 'view', submenu: [{label: 'Existing action'}]};
  const template = [fileMenu, viewMenu];
  const windowsMenu = load('win32')(template, 'view');
  assert.equal(windowsMenu[0], fileMenu);
  assert.equal(windowsMenu[1].submenu[0], viewMenu.submenu[0]);
  assert.equal(viewMenu.submenu.length, 1);
  const action = windowsMenu[1].submenu[1];
  assert.equal(action.label, '账户与线路…');
  const unknownOwner = makeWindow('app://-/index.html');
  windows.delete(unknownOwner.webContents);
  for (const owner of [undefined, unknownOwner, makeWindow('app://-/index.html', 'webview'),
    makeWindow('app://-/index.html', 'window', true), makeWindow('app://-/unrelated.html'),
    makeWindow('https://example.invalid/index.html'), makeWindow('malformed')]) {
    action.click(null, owner);
  }
  assert.deepEqual(sends, []);
  action.click(null, makeWindow('app://-/index.html'));
  assert.deepEqual(sends, [['cca:codex-account:open']]);
  assert.equal(load('darwin')(template, 'view'), template);
});

test('Codex popover keeps a fresh balance on open without a duplicate request and clears on blur', async t => {
  const { Window } = await import('happy-dom');
  const window = new Window({ url: 'app://-/index.html', width: 1200, height: 720 });
  const { document } = window;
  t.after(() => window.happyDOM.close());
  document.documentElement.dataset.codexWindowType = 'electron';
  const widget = await fs.readFile(path.join(__dirname, '../crates/adapters/shared/portal-widget.js'), 'utf8');
  const preload = await fs.readFile(path.join(__dirname, '../crates/adapters/codex/src/account_portal/preload.js'), 'utf8');
  const calls = [];
  const sandbox = {
    document, window, NodeFilter: window.NodeFilter,
    MutationObserver: window.MutationObserver, ResizeObserver: window.ResizeObserver,
    process: { isMainFrame: true }, location: window.location, setTimeout, clearTimeout,
    require: () => ({ ipcRenderer: { invoke: async (...args) => {
      calls.push(args);
      if (args[1] === 'meta') return { brandName: 'Fixture' };
      if (args[1] === 'account') return { mode: 'provider', keyStatus: 'valid', hidden: false, balanceCny: 56.79 };
      return { active: true, hidden: false };
    } } }),
  };
  vm.runInNewContext(widget + '\n' + preload, sandbox);
  await wait(30);
  const shadow = document.getElementById('cca-codex-portal-host').shadowRoot;
  const toggle = shadow.querySelector('[data-cca-codex-toggle="1"]');
  const panel = shadow.querySelector('.panel');
  const balance = shadow.querySelector('.balance-row');
  const label = toggle.querySelector('.brand-label');
  assert.equal(label.textContent, 'Fixture');
  assert.doesNotMatch(toggle.title, /56\.79/);
  assert.ok(balance.textContent.includes('56.79'));
  assert.equal(panel.classList.contains('open'), false);
  const click = new window.MouseEvent('click', { bubbles: true });
  Object.defineProperty(click, 'isTrusted', { value: true });
  toggle.dispatchEvent(click);
  await wait(30);
  assert.equal(panel.classList.contains('open'), true);
  assert.equal(toggle.getAttribute('aria-expanded'), 'true');
  assert.equal(calls.filter(args => args[1] === 'account').length, 1);
  assert.ok(balance.textContent.includes('56.79'));
  assert.equal(shadow.querySelectorAll('.panel').length, 1);
  window.dispatchEvent(new window.Event('blur'));
  assert.equal(balance.textContent.includes('56.79'), false);
  assert.equal(label.textContent, 'Fixture');
  assert.doesNotMatch(toggle.title + toggle.getAttribute('aria-label'), /56\.79/);
  window.dispatchEvent(new window.KeyboardEvent('keydown', { key: 'Escape' }));
  assert.equal(toggle.getAttribute('aria-expanded'), 'false');
  assert.equal(panel.classList.contains('open'), false);
});
