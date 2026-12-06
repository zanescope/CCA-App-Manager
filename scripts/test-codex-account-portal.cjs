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

test('Codex account portal follows the open Codex sidebar, including when there is no drag overlay', async t => {
  const { Window } = await import('happy-dom');
  const window = new Window();
  const { document } = window;
  const source = await fs.readFile(path.join(__dirname, '../crates/adapters/codex/src/account_portal/preload.js'), 'utf8');
  const calls = [];
  t.after(() => window.happyDOM.close());
  document.documentElement.dataset.codexWindowType = 'electron';
  vm.runInNewContext(source, {
    document, window, MutationObserver: window.MutationObserver, process: { isMainFrame: true },
    location: { protocol: 'app:', hostname: '-' }, setTimeout, clearTimeout,
    require: () => ({ ipcRenderer: { invoke: async (...args) => { calls.push(args); } } }),
  });
  window.dispatchEvent(new window.Event('DOMContentLoaded'));
  const tick = () => wait(25);
  const panels = () => [...document.querySelectorAll('[data-cca-account-portal]')];
  document.body.innerHTML = '<div data-sidebar-drag-cover="true">Onboarding fixture</div>';
  await tick();
  assert.equal(panels().length, 0);
  document.body.innerHTML = `<div data-app-shell-frame data-app-shell-application-menu-bar="true" data-app-shell-sidebar-open="true">
    <div id="app-shell-sidebar"><button aria-label="Mode: Codex">Codex</button>
      <div><div><div class="sidebar-item"><button aria-label="Open profile menu"></button></div></div></div>
    </div></div>`;
  await tick();
  assert.equal(panels().length, 1);
  const frame = document.querySelector('[data-app-shell-frame]');
  const sidebar = document.getElementById('app-shell-sidebar');
  assert.equal(panels()[0].parentElement, sidebar);
  assert.equal(sidebar.querySelector('[data-cca-account-footer]'), null);
  panels()[0].querySelector('button').click();
  assert.deepEqual(calls, []);
  frame.setAttribute('data-app-shell-sidebar-open', 'false');
  await tick();
  assert.equal(panels().length, 0);
  frame.setAttribute('data-app-shell-sidebar-open', 'true');
  await tick();
  assert.equal(panels().length, 1);
  const button = sidebar.querySelector('button');
  button.textContent = 'ChatGPT';
  button.setAttribute('aria-label', 'Mode: ChatGPT');
  await tick();
  assert.equal(panels().length, 0);
  button.textContent = 'Codex';
  button.setAttribute('aria-label', 'Mode: Codex');
  await tick();
  assert.equal(panels().length, 1);
  window.dispatchEvent(new window.Event('pagehide'));
  assert.equal(panels().length, 0);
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

test('Windows toolbar, profile footer and View menu share one panel and discard it on layout changes', async t => {
  const { Window } = await import('happy-dom');
  const window = new Window();
  const { document } = window;
  const raw = await fs.readFile(path.join(__dirname, '../crates/adapters/codex/src/account_portal/preload.js'), 'utf8');
  const source = raw.replace('const windowsEntrypoints = false;', 'const windowsEntrypoints = true;');
  const handlers = new Map();
  const calls = [];
  t.after(() => window.happyDOM.close());
  document.documentElement.dataset.codexWindowType = 'electron';
  document.body.innerHTML = `<div data-app-shell-frame data-app-shell-application-menu-bar="true" data-app-shell-sidebar-open="false">
    <button data-app-shell-sidebar-trigger aria-controls="app-shell-sidebar" aria-expanded="false">Open sidebar</button>
    <div id="app-shell-sidebar"></div>
  </div>`;
  vm.runInNewContext(source, {
    document, window, MutationObserver: window.MutationObserver, process: { isMainFrame: true },
    location: { protocol: 'app:', hostname: '-' }, setTimeout, clearTimeout,
    require: () => ({ ipcRenderer: {
      invoke: async (...args) => { calls.push(args); },
      on: (channel, handler) => handlers.set(channel, handler),
      removeListener: (channel, handler) => {
        assert.equal(handlers.get(channel), handler);
        handlers.delete(channel);
      },
    }}),
  });
  const openMenu = () => handlers.get('cca:codex-account:open')();
  const topbar = () => document.querySelector('[data-cca-account-topbar]');
  const footer = () => document.querySelector('[data-cca-account-footer]');
  const panel = () => document.querySelector('[data-cca-account-portal]');
  const frame = document.querySelector('[data-app-shell-frame]');
  const sidebar = document.getElementById('app-shell-sidebar');
  window.dispatchEvent(new window.Event('DOMContentLoaded'));
  assert.equal(topbar().previousElementSibling.textContent, 'Open sidebar');
  assert.equal(panel(), null);
  topbar().click();
  assert.equal(panel(), null, 'scripted clicks cannot open the panel');
  openMenu();
  const floating = panel();
  assert.equal(topbar().getAttribute('aria-expanded'), 'true');
  assert.equal(floating.parentElement, frame);
  assert.equal(floating.querySelector('[data-cca-account-amount]').textContent, '');
  assert.equal(document.activeElement.textContent, '刷新余额与密钥状态');
  openMenu();
  assert.equal(panel(), floating);
  assert.equal(document.querySelectorAll('[data-cca-account-portal]').length, 1);
  assert.deepEqual(calls, [], 'opening an entry starts neither a query nor a switch');
  frame.setAttribute('data-app-shell-sidebar-open', 'true');
  sidebar.innerHTML = '<button aria-label="Mode: Codex">Codex</button>';
  await wait(25);
  assert.equal(topbar(), null);
  assert.ok(!floating.isConnected);
  assert.equal(panel().parentElement, sidebar);
  openMenu();
  assert.equal(panel().parentElement, sidebar);

  const nativeFooter = document.createElement('div');
  nativeFooter.innerHTML = `<div data-native-profile-row><div class="sidebar-item">
    <div><button aria-label="打开个人资料菜单"></button></div>
  </div></div>`;
  sidebar.append(nativeFooter);
  await wait(25);
  const profileRow = nativeFooter.querySelector('[data-native-profile-row]');
  assert.equal(footer().nextElementSibling, profileRow);
  assert.equal(panel(), null);
  footer().click();
  assert.equal(panel(), null, 'scripted clicks cannot open the footer panel');
  footer().getBoundingClientRect = () => ({top: window.innerHeight - 80});
  openMenu();
  const aboveFooter = panel();
  assert.equal(footer().getAttribute('aria-expanded'), 'true');
  assert.equal(aboveFooter.parentElement, frame);
  assert.equal(aboveFooter.style.bottom, '80px');
  assert.equal(aboveFooter.querySelector('[data-cca-account-amount]').textContent, '');
  assert.deepEqual(calls, []);

  const replacement = profileRow.cloneNode(true);
  replacement.querySelector('button').setAttribute('aria-label', 'Open profile menu');
  profileRow.replaceWith(replacement);
  await wait(25);
  assert.ok(!aboveFooter.isConnected);
  assert.equal(footer().nextElementSibling, replacement);
  assert.equal(footer().getAttribute('aria-expanded'), 'false');
  assert.equal(panel(), null);
  const duplicate = replacement.cloneNode(true);
  nativeFooter.append(duplicate);
  await wait(25);
  assert.equal(footer(), null);
  assert.equal(panel().parentElement, sidebar);
  duplicate.remove();
  await wait(25);
  assert.equal(footer().nextElementSibling, replacement);
  assert.equal(panel(), null);
  sidebar.querySelector('button').textContent = 'ChatGPT';
  await wait(25);
  openMenu();
  assert.equal(panel(), null);
  assert.equal(footer(), null);
  window.dispatchEvent(new window.Event('pagehide'));
  assert.equal(handlers.size, 0);
});
