'use strict';
const {test}=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs/promises');
const os=require('node:os');
const path=require('node:path');
const http=require('node:http');
const Module=require('node:module');
const vm = require('node:vm');
const { runPortalPreload } = require("./portal-preload-fixture.cjs");
const { loadPortalMainSource, routeWindow } = require("./portal-main-fixture.cjs");
const {setTimeout:wait}=require('node:timers/promises');

test('Codex account portal masks native results before and after probes and rechecks the active route',async t=>{
  const original=process.env.LOCALAPPDATA;
  const tmp=await fs.mkdtemp(path.join(os.tmpdir(),'cca-codex-portal-fixture-'));
  let server;
  t.after(async ()=>{
    try {
      if(server?.listening){
        server.closeAllConnections();
        await new Promise(resolve=>server.close(resolve));
      }
    } finally {
      if(original===undefined)delete process.env.LOCALAPPDATA;
      else process.env.LOCALAPPDATA=original;
      await fs.rm(tmp,{recursive:true,force:true});
    }
  });
  const shared=path.join(tmp,'CCA-Shared-State');
  await fs.mkdir(shared);
  const preference=path.join(shared,'privacy-mode.json');
  await fs.writeFile(preference,'true');
  process.env.LOCALAPPDATA=tmp;
  const key='cca-fixture-isolated-key';
  let status='valid', calls=0;
  server=http.createServer((req,res)=>{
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

// Run the installed-policy branch without touching the real privacy preference,
// an executable, a live client, or any network endpoint.
async function savedBalanceMainFixture(home, fileSystem, catalog) {
  const source = loadPortalMainSource('../crates/adapters/codex/src/account_portal/main.cjs');
  const bytes = Buffer.from('fixture native addon');
  const digest = require('node:crypto').createHash('sha256').update(bytes).digest('hex');
  const exe = 'C:/fixture/portal-' + digest + '.node';
  const calls = [];
  const state = { hidden: false, bytes, now: 1_700_000_000_000, result: null, reasons: [] };
  const frame = { url: 'app://-/index.html' };
  const event = { senderFrame: frame, sender: { mainFrame: frame, getType: () => 'window', isDestroyed: () => false } };
  let handler;
  const mocks = {
    electron: {
      ...catalog?.electron,
      BrowserWindow: { fromWebContents: () => ({}) },
      ipcMain: { handle: (_, fn) => { handler = fn; } },
    },
    'node:fs/promises': {
      lstat: async file => {
        if (file.endsWith('privacy-display.guard')) throw Object.assign(new Error(), { code: 'ENOENT' });
        assert.ok(file.endsWith('privacy-mode.json'));
        return { isFile: () => true, size: 5 };
      },
      open: async () => ({
        read: async buffer => ({ bytesRead: buffer.write(JSON.stringify(state.hidden)) }),
        close: async () => {},
      }),
    },
    'node:fs': catalog?.exchange ? {
      ...fileSystem, lstatSync:name=>name===exe ? {isFile:()=>true} : fileSystem.lstatSync(name),
      readFileSync:name=>name===exe ? bytes : fileSystem.readFileSync(name),
    } : fileSystem || {},
    [exe]:{exchange:input=>JSON.stringify(catalog.exchange(JSON.parse(input)))},
    'node:worker_threads': { Worker: class extends require('node:events').EventEmitter {
      constructor(script, { workerData }) {
        super();
        const parentPort = {
          postMessage: value => Promise.resolve(catalog?.exchange ? value : value ? state.result : null)
            .then(result => this.emit('message', result)),
        };
        vm.runInNewContext(script, { require: id => {
          if (id === 'node:worker_threads') return { workerData, parentPort };
          if (id === 'node:fs') return { lstatSync: () => ({ isFile: () => true }), readFileSync: () => state.bytes };
          if (id === 'node:crypto') return require(id);
          assert.equal(id, exe);
          return { exchange: input => {
            const request = JSON.parse(input);
            calls.push([id, request.portalClient, request.action]);
            state.reasons.push(request.reason);
            if (catalog?.exchange) return JSON.stringify(catalog.exchange(request));
            return JSON.stringify({ pending: true });
          } };
        } });
      }
    }},
    'node:http': {}, 'node:https': {}, 'node:dns': {},
  };
  const module = { exports: {} };
  if (catalog?.windows) {
    mocks[path.join('resources','native','windows-account.node')] = catalog.windows;
    Object.defineProperty(mocks.electron,'safeStorage',{get(){throw Error('Electron binding not linked');}});
  }
  vm.runInNewContext(source, {
    module, Buffer, TextDecoder, URL, AbortSignal: catalog?.abortSignal ?? AbortSignal,
    Date: { now: () => state.now }, performance: { now: () => state.now },
    setTimeout, clearTimeout, fetch:catalog?.request,
    process: { platform: 'win32', resourcesPath:catalog?.windows && 'resources', env: { LOCALAPPDATA: home ? path.dirname(home) : 'C:\\fixture', CODEX_HOME: home } },
    require: id => mocks[id] ?? (['node:crypto', 'node:path', 'node:net'].includes(id) ? require(id) : assert.fail(id)),
  });
  state.local = catalog?.local;
  module.exports.install(() => state.local ?? null, {
    validation: 'https://api.fixture.test/v1/models', balance: 'https://api.fixture.test/balance',
    ...(catalog && {brandName:'Fixture', validation:'https://models.example.test/v1/models', balance:'https://models.example.test/balance'}),
    balanceHelper: [exe, digest],
    managedModelDiscovery:Boolean(catalog),
    ...catalog?.policy,
  }, catalog?.request, catalog?.settings);
  const read = (...extra) => handler(event, 'saved-balance', ...extra);
  return { calls, exe, state, read, handler, event, installModelHost:module.exports.installModelHost };
}

test('Codex trusts local desktop conversation paths only on the owned app main frame',async ()=>{
  const {event,handler}=await savedBalanceMainFixture();
  for (const [url,ok] of [
    ['app://-/local/abc-123',true],['app://-/local/abc/system',false],
    ['app://other/local/abc-123',false],['https://example.com/local/abc-123',false],
  ]) {
    event.senderFrame.url=url;
    const meta=await handler(event,'meta');
    assert.equal(Boolean(meta?.brandName),ok,url);
  }
});

test('Codex confirms applied and resumed credentials against the reloaded local app-server', async ()=>{
  for (const startup of [false,true]) for (const stale of [false,true]) {
    const expected='replaced-key', current='previous-key';
    let key=current, restarts=0;
    const model='codex-test', gateway='https://models.example.test/v1';
    const ack=Promise.withResolvers();
    const local={
      getConnectionState:()=> 'connected',
      restart:async ({intent})=>{
        assert.equal(intent,'restart');
        restarts++;
        if (!stale) key=expected;
      },
      async sendAppServerRequest(method) {
        if (method==='modelProvider/list') return {defaultProviderId:'cca_managed'};
        assert.equal(method,'config/read');
        return {config:{model,model_provider:'cca_managed',model_providers:{cca_managed:{
          wire_api:'responses',base_url:gateway,requires_openai_auth:false,experimental_bearer_token:key,
        }}}};
      },
    };
    const exchange = request=>{
      if (request.action==='resume') return startup ? "replaced" : "deferred";
      if (request.action==='acknowledge') {
        const digest=require("node:crypto").createHash("sha256").update([gateway,model,expected].join("\0")).digest("hex");
        assert.equal(JSON.stringify(request).includes(expected),false);
        const valid=request.route.fingerprint===digest;
        ack.resolve(valid);
        return valid;
      }
      if (request.reason==='review') return {revision:'b'.repeat(64)};
      if (request.operation==='apply') return 'replaced';
      return null;
    };
    const {handler,event}=await savedBalanceMainFixture(null,require('node:fs'),{local,exchange});
    if (!startup) {
      const {ticket}=await handler(event,'edit-key','replace',{op:'review'});
      const result=await handler(event,'edit-key','replace',{op:'apply',ticket});
      assert.equal(result,stale ? "reload" : "replaced");
    }
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(restarts,1);
    assert.equal(await ack.promise,!stale);
  }
});

test('Codex recognizes a managed local HTTP route without verifying it or polling the saved balance', async ()=>{
  const provider={wire_api:'responses',base_url:' HTTP://localhost:80/v1 ',requires_openai_auth:false,
    experimental_bearer_token:'local'};
  const config={model_provider:'cca_managed',model_providers:{cca_managed:provider}};
  const local={getConnectionState:()=> 'connected',sendAppServerRequest:async()=>({config})};
  const {event,handler,read,calls}=await savedBalanceMainFixture(null,require('node:fs'),{
    local,policy:{allowCustomEndpoints:true}});
  const account = await handler(event,'account');
  assert.equal(account.mode,'provider');
  assert.equal(account.localGateway,true);
  assert.equal(await read('auto'),null);
  assert.equal(calls.length,0);
  provider.base_url = 'http://2130706433:80';
  assert.equal((await handler(event,'account')).mode,'unavailable');
});

test('split Codex uses the local host queue and encrypted user storage across partial outages',async t=>{
  const fs=require('node:fs');
  const dir=fs.mkdtempSync(path.join(require('node:os').tmpdir(),'cca-split-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const keys=['test-primary','test-second','test-third'];
  const ids=['gpt-6.3-astra','gemini-4-neon','claude-fable-5-2'];
  const config={model_provider:'cca_managed',model:ids[0],model_providers:{cca_managed:{
    base_url:'https://models.example.test/v1',wire_api:'responses',requires_openai_auth:false,experimental_bearer_token:keys[0]}}};
  let failed=-1;
  async function boot(){
    class Desktop { prepareRequest() {} }
    const desktop=new Desktop(), foreign=new Desktop();
    const local={desktop,isLocal:true,getConnectionState:()=> 'connected',sendAppServerRequest:async()=>({config})};
    const windows={protectUserData: async b=>Buffer.from(b).reverse(),unprotectUserData: async b=>Buffer.from(b).reverse()};
    const request=async(_,init)=>{
      const index=keys.indexOf(init.headers.Authorization.slice(7));
      if(index===failed)return new Response(null,{status:403});
      return Response.json({data:[{id:ids[index]},{id:ids[0]}]});
    };
    const {handler,event,installModelHost}=await savedBalanceMainFixture(dir,fs,{
      local,windows,electron:{app:{getPath:()=>dir},safeStorage:{}},request});
    assert.equal(foreign.ccaModelReady,undefined);
    assert.equal(Object.hasOwn(desktop,'ccaModelReady'),false);
    const host={sendAppServerRequest:local.sendAppServerRequest,threadStartPreparation:{prepare:r=>r},clientRequestQueue:{options:{
      prepareDesktopRequest(req){if(req.method==='config/read') return null;},
    }},routeIncomingMessage:r=>r,
      sendInternalRequest:async req=>req.method==='model/list'?{result:{data:[]}}:host.threadStartPreparation.prepare(req)};
    installModelHost(host,{ccaModelReady:async()=>desktop.ccaModelReady(),ccaModelCatalog:async listOnly=>{
      const data=await desktop.ccaModelCatalog(listOnly);
      if(listOnly)for(const key of keys)assert.ok(!JSON.stringify(data).includes(key));
      return structuredClone(data);
    }});
    const queue=host.clientRequestQueue.options;
    for (const method of ['account/read','config/read','configRequirements/read','plugin/list','model/list']) {
      const req={id:method,method,params:{}};
      const prepared=queue.prepareDesktopRequest(req,false);
      // Same contract as app-server-host: check before the await.
      assert.equal(prepared,method==='config/read'?null:undefined);
      assert.equal(prepared==null?req:await prepared,req);
    }
    const open={id:'queue-test',method:'thread/start',params:{model:ids[0]}};
    if (failed!==0) assert.equal(await queue.prepareDesktopRequest(open,false),open);
    const list=async()=>(await host.sendInternalRequest({method:'model/list',params:{}})).result.data.map(r=>r.model);
    const start=model=>host.sendInternalRequest({method:'thread/start',id:model,params:{model}});
    return {list,start,groups:input=>handler(event,'groups',input)};
  }
  let app=await boot();
  let state=await app.groups({op:'status'});
  for(const key of keys.slice(1)){
    state=await app.groups({op:'add',key,revision:state.revision});
    assert.equal(state.changed,true);
  }
  assert.deepEqual(Array.from(await app.list()),[ids[0]]);
  for(const f of fs.readdirSync(dir))for(const key of keys)assert.ok(!fs.readFileSync(path.join(dir,f)).includes(key));
  for(failed of [1,0,-1]){
    app=await boot();
    assert.deepEqual(Array.from(await app.list()),[0,2,1].filter(i=>i!==failed).map(i=>ids[i]));
    if(failed>=0)await assert.rejects(app.start(ids[failed]),/密钥/);
    const selected=await app.start(ids[2]);
    assert.equal(selected.params.config.model_providers.cca_managed.experimental_bearer_token,keys[2]);
  }
});

test('Codex native thread preparation binds grouped keys, limits and effort per session',async t=>{
  const dir=await fs.mkdtemp(path.join(os.tmpdir(),'cca-cx-groups-'));
  t.after(()=>fs.rm(dir,{recursive:true,force:true}));
  const primary='mock-primary',secondary='mock-secondary';
  const config={model:'gpt-6.3-astra',model_provider:'cca_managed',model_reasoning_effort:'xhigh',
    model_providers:{cca_managed:{base_url:'https://models.example.test/v1',wire_api:'responses',
      requires_openai_auth:false,experimental_bearer_token:primary}}};
  const electron={app:{getPath:()=>dir},safeStorage:{isEncryptionAvailable:()=>true,
    encryptString:s=>Buffer.from([...s].reverse().join('')),decryptString:b=>[...b.toString()].reverse().join('')}};
  const requests=[];
  let unavailable=false;
  async function request(url,init){
    requests.push(init.headers.Authorization);
    if (unavailable && init.headers.Authorization==='Bearer '+secondary) return new Response(null,{status:403});
    return Response.json({data:init.headers.Authorization==='Bearer '+primary
      ? [{id:config.model,context_window:1000000,reasoning_efforts:['low','xhigh']}]
      : [{id:'gemini-4-pro',context_window:128000,reasoning_efforts:['low','medium']},
          {id:'gemini-4.1-pro'},{id:'gemini-4-mini',context_window:64000},{id:config.model,context_window:8000}]});
  }
  const savedThread={id:'thread-2',modelProvider:'cca_managed',model:'gemini-4-pro',reasoningEffort:'low'};
  async function boot(){
    const local={
      getConnectionState:()=> 'connected',
      sendAppServerRequest:async method=>method==='thread/read' ?
        {thread:{...savedThread}} : {config:structuredClone(config)},
      threadStartPreparation:{prepare:r=>r},
      clientRequestQueue:{options:{prepareDesktopRequest:r=>r}},
      routeIncomingMessage:r=>r,
      sendInternalRequest:async req=>req.method==='model/list'?{result:{data:[]}}:local.threadStartPreparation.prepare(req),
    };
    const {handler,event,state}=await savedBalanceMainFixture(dir,require('node:fs'),{local,electron,request});
    return {local,state,groups:input=>handler(event,'groups',input)};
  }
  const first=await boot();
  const list=async local=>(await local.sendInternalRequest({method:'model/list',params:{}})).result.data;
  assert.equal((await list(first.local)).length,1);
  const {revision}=await first.groups({op:'status'});
  assert.match((await first.groups({op:'add',key:primary,revision})).error,/已添加/);
  const saved=await first.groups({op:'add',key:secondary,revision});
  assert.ok(saved.changed);
  assert.match((await first.groups({op:'remove',index:0,revision})).error,/变化/);
  assert.equal((await list(first.local)).length,1);
  assert.ok(!JSON.stringify(saved).includes(secondary));
  const {local,state,groups}=await boot();
  const rows=await list(local);
  assert.equal(rows.length,4);
  assert.ok(!JSON.stringify(rows).includes(secondary));
  const req=(id,model)=>({method:'thread/start',id,params:{model,config:{test_flag:true}}});
  await assert.rejects(local.clientRequestQueue.options.prepareDesktopRequest(req(11,null),true),/选定模型/);
  const foreign = {...req(12,'gemini-4-pro'),params:{modelProvider:'openai',model:'gemini-4-pro'}};
  assert.equal(await local.sendInternalRequest(foreign),foreign);
  const limited=req(13,'gemini-4-pro');
  limited.params.config.model_context_window=64000;
  assert.equal((await local.sendInternalRequest(limited)).params.config.model_context_window,64000);
  const a=req(1,config.model), b=req(2,'gemini-4.1-pro');
  const [one,two]=await Promise.all([local.sendInternalRequest(a),
    local.clientRequestQueue.options.prepareDesktopRequest(b).then(r=>local.threadStartPreparation.prepare(r))]);
  assert.equal(one.params.config.model_context_window,1000000);
  assert.equal(one.params.config.model_providers,undefined);
  assert.equal(two.params.config.model_providers.cca_managed.experimental_bearer_token,secondary);
  assert.equal(two.params.config.model_context_window,128000);
  assert.equal(two.params.config.model_reasoning_effort,'medium');
  assert.equal(two.params.config.test_flag,true);
  assert.deepEqual(b,req(2,'gemini-4.1-pro'));
  assert.equal(config.model_providers.cca_managed.experimental_bearer_token,primary);
  for (const id of [2,1]) local.routeIncomingMessage({id,result:{thread:{id:'thread-'+id}}});
  const turn=(id,model)=>local.sendInternalRequest({id:10+id,method:'turn/start',params:{threadId:'thread-'+id,model,effort:'xhigh'}});
  assert.equal((await turn(2,'gemini-4-pro')).params.effort,'medium');
  await assert.rejects(turn(2,config.model),/请等待/);
  await assert.rejects(turn(2,'gemini-4-mini'),/请等待/);
  assert.equal((await turn(1,config.model)).params.effort,'xhigh');
  const resume={method:'thread/resume',id:9,params:{threadId:'thread-2',model:'gemini-4-pro'}};
  assert.equal((await local.sendInternalRequest(resume)).params.config.model_providers.cca_managed.experimental_bearer_token,secondary);
  assert.equal(requests.length,4);
  unavailable=true;
  state.now+=300001;
  await assert.rejects(turn(2,undefined),/分组不可用/);
  assert.equal((await turn(1,config.model)).params.effort,'xhigh');
  unavailable=false;
  state.now+=15001;
  assert.equal((await turn(2,undefined)).params.effort,'medium');
  assert.equal(requests.length,7);
  const reopened=await boot();
  const resumed=await reopened.local.sendInternalRequest({...resume,params:{threadId:'thread-2'}});
  assert.equal(resumed.params.model,'gemini-4-pro');
  assert.equal(resumed.params.config.model_providers.cca_managed.experimental_bearer_token,secondary);
  assert.equal(resumed.params.config.model_context_window,128000);
  assert.equal(resumed.params.config.model_reasoning_effort,'low');
  const reopen=async (id,params={})=>(await reopened.local.sendInternalRequest({
    method:'thread/resume',id,params:{threadId:'thread-2',...params},
  })).params.config.model_reasoning_effort;
  assert.equal(await reopen(20,{config:{model_reasoning_effort:'medium'}}),'medium');
  assert.equal(await reopen(21,{model:config.model}),'xhigh');
  assert.equal(await reopen(22,{history:[]}),'medium');
  assert.equal(await reopen(23,{path:'another-thread'}),'medium');
  assert.equal(await reopen(24,{threadId:'other'}),'medium');
  savedThread.reasoningEffort='xhigh';
  assert.equal(await reopen(25),'medium');
  // The gateway may list only a base ID without declaring any levels.
  savedThread.model='gemini-4-mini';
  savedThread.reasoningEffort='medium';
  assert.equal(await reopen(26),'medium');
  savedThread.reasoningEffort=null;
  assert.equal(await reopen(27),undefined);
  // A second native resume should use the thread's current effort, not the
  // global xhigh mapped to medium, or the previous cached effort.
  savedThread.model='gemini-4-pro';
  savedThread.reasoningEffort='medium';
  assert.equal(await reopen(28),'medium');
  reopened.local.routeIncomingMessage({id:28,result:{thread:{id:'thread-2'}}});
  savedThread.reasoningEffort='low';
  assert.equal(await reopen(29),'low');
  assert.equal(await reopen(30,{config:{model_reasoning_effort:'medium'}}),'medium');
  state.hidden=true;
  assert.equal(await groups({op:'status'}),undefined);
  state.hidden=false;
  assert.ok((await groups({op:'remove',index:0,revision:saved.revision})).changed);
  assert.equal((await list((await boot()).local)).length,1);
});

test('Codex scopes child models and restores only a plugin-imposed pause',async t=>{
  const dir=await fs.mkdtemp(path.join(os.tmpdir(),'cca-delegation-'));
  t.after(()=>fs.rm(dir,{recursive:true,force:true}));
  const gpt={slug:'gpt-6-sol',model_messages:{instructions_template:'native 中文',tools:{enabled:true}},
    multi_agent_version:'v2',multi_agent_reasoning_effort:null,default_reasoning_level:'medium',
    supported_reasoning_levels:['low','medium','high','xhigh','max','ultra'].map(effort=>({effort}))};
  const resource=JSON.stringify({models:[gpt]},null,2).replaceAll('\n','\r\n');
  const file=path.join(dir,'codex.exe');
  await fs.writeFile(file,Buffer.concat([Buffer.alloc(2*1024*1024-9),Buffer.from(resource)]));
  const src=await fs.readFile(path.resolve(__dirname,'../crates/adapters/codex/src/account_portal/delegation.cjs'),'utf8');
  const {createCodexDelegation,delegationPreferences,readCodexRole}=vm.runInNewContext(
    src+'\n;({createCodexDelegation,delegationPreferences,readCodexRole})',
    {require,fs,path,Buffer,process:{resourcesPath:dir,platform:'win32'},codexHome:()=>dir,
      __ccaShared:{modelDisplayName:id=>'display '+id}});
  const role=path.join(dir,'agent.toml');
  const a={id:gpt.slug,efforts:[],key:'fixture-first-key'};
  const b={id:'claude-opus-5-6',efforts:['medium','high','max'],key:a.key};
  const c={id:'gemini-4-hydrogen',efforts:['high'],key:'fixture-second-key'};
  const catalog={routes:new Map([a,b,c].map(row=>[row.id,row])),
    delegation:delegationPreferences({agents:{qa:{config_file:role}}})};
  const {plan,applied}=createCodexDelegation();
  const check=(row=a,config={},id='case1')=>plan(catalog,row,undefined,config,id);
  const user='model = "'+b.id+'" # existing\nmodel_reasoning_effort = "max"\ndeveloper_instructions = """\nmodel="ignore"\n"""\n';
  await fs.writeFile(role,user);
  const ok=await check();
  const text=await fs.readFile(ok.config.model_catalog_json,'utf8');
  assert(![a.key,c.key,c.id,'ignore'].some(s=>text.includes(s)));
  const {models}=JSON.parse(text);
  assert.equal(models.length,2);
  assert.deepEqual(models[0],gpt);
  assert.deepEqual(models[1].model_messages,gpt.model_messages);
  assert.deepEqual(models[1].supported_reasoning_levels.map(e=>e.effort),b.efforts);
  assert.equal(ok.config['agents.enabled'],undefined);
  const other=await check(c);
  assert.equal(other.config['agents.enabled'],false);
  applied('case1',other);
  assert.equal((await check()).config['agents.enabled'],true);
  assert.equal((await check(a,{},'other')).config['agents.enabled'],undefined);
  for (const input of [{agents:{enabled:false}},{features:{multi_agent_v2:{enabled:false}}},
    {'agents.enabled':false},{model_catalog_json:'my.json'}]){
    const original=JSON.stringify(input);
    const scoped=await check(a,input);
    assert.equal(scoped.config['agents.enabled'],false);
    assert.equal(scoped.config.model_catalog_json,undefined);
    assert.equal(JSON.stringify(input),original);
  }
  for (const config of [{model_catalog_json:'keep.json'},{agents:{enabled:false}},{features:{multi_agent_v2:false}}]){
    const scoped=await plan({...catalog,delegation:delegationPreferences(config)},a,undefined,{},'case1');
    assert.equal(scoped.config['agents.enabled'],false);
    assert.equal(scoped.config.model_catalog_json,undefined);
  }
  b.efforts=['medium'];
  const limited=await check();
  assert.notEqual(limited.id,ok.id);
  assert.equal(limited.config['agents.enabled'],false);
  catalog.routes.delete(b.id);
  assert.equal((await check()).config['agents.enabled'],false);
  assert.equal(await fs.readFile(role,'utf8'),user);
  assert.equal(readCodexRole('"model" = \'named\'').model,'named');
  assert.throws(()=>readCodexRole('model = [1]'));
  await fs.writeFile(role,'developer_instructions="Use default"');
  await fs.mkdir(path.join(dir,'agents'));
  await fs.writeFile(path.join(dir,'agents','local.toml'),'model = "'+c.id+'"');
  assert.equal((await check()).config['agents.enabled'],false);
  assert.equal((await check(c)).config['agents.enabled'],true);
  await fs.writeFile(ok.config.model_catalog_json,'invalid');
  catalog.routes.set(b.id,b);
  b.efforts=['medium','high','max'];
  assert.equal((await check()).config.model_catalog_json,undefined);
});

test('Codex resumes native GPT levels only for the same model and compatible host',async()=>{
  const config={model:'gpt-6-sol',model_provider:'cca_managed',model_reasoning_effort:'medium',
    model_providers:{cca_managed:{base_url:'https://models.example.test/v1',wire_api:'responses',
      requires_openai_auth:false,experimental_bearer_token:'fixture-A'}}};
  const data=[{id:config.model},{id:'gpt-6-astra',reasoning_efforts:[]},
    {id:'gpt-5-mini',supports_thinking:false},{id:'gpt-5',reasoning_efforts:['low','high']},
    {id:'gemini-4-mini'}];
  const thread={modelProvider:'cca_managed',reasoningEffort:'ultra'};
  let native=[];
  const local={
    getConnectionState:()=> 'connected',
    sendAppServerRequest:async method=>method==='thread/read'?{thread:{...thread}}:{config},
    threadStartPreparation:{prepare:r=>r},clientRequestQueue:{options:{}},routeIncomingMessage:r=>r,
    sendInternalRequest:async req=>req.method==='model/list'?{result:{data:native}}:local.threadStartPreparation.prepare(req),
  };
  await savedBalanceMainFixture(null,null,{local,request:async()=>Response.json({data})});
  let seq=0;
  async function resume(model,params={}){
    thread.id='saved-'+model;
    thread.model=model;
    const req=await local.sendInternalRequest({method:'thread/resume',id:++seq,params:{threadId:thread.id,...params}});
    local.routeIncomingMessage({id:seq,result:{thread:{id:thread.id}}});
    return req.params.config.model_reasoning_effort;
  }
  assert.equal(await resume(config.model),'ultra');
  assert.equal(await resume(config.model,{model:config.model}),'ultra');
  assert.equal(await resume(config.model,{config:{model_reasoning_effort:'low'}}),'low');
  assert.equal(await resume(config.model,{history:[]}),undefined);
  assert.equal(await resume(config.model,{path:'other'}),undefined);
  assert.equal(await resume(config.model,{model:'gpt-6-astra'}),undefined);
  assert.equal(await resume('gemini-4-mini'),undefined);
  assert.equal(await resume('gpt-6-astra'),undefined);
  assert.equal(await resume('gpt-5-mini'),'none');
  assert.equal(await resume('gpt-5'),'low');
  thread.reasoningEffort='unknown';
  assert.equal(await resume(config.model,{model:config.model}),undefined);
  const advertise=async (...levels)=>{
    native=data.map(({id})=>({model:id,supportedReasoningEfforts:
      (id===config.model?levels:['persistent']).map(reasoningEffort=>({reasoningEffort}))}));
    await local.sendInternalRequest({method:'model/list',id:++seq,params:{}});
  };
  thread.reasoningEffort='persistent';
  assert.equal(await resume(config.model),undefined);
  await advertise('low','ultra','persistent');
  assert.equal(await resume(config.model),'persistent');
  assert.equal(await resume(config.model,{config:{model_reasoning_effort:'low'}}),'low');
  assert.equal(await resume('gemini-4-mini'),undefined);
  assert.equal(await resume('gpt-6-astra'),undefined);
  await advertise('low');
  assert.equal(await resume(config.model),undefined);
  thread.reasoningEffort='ultra';
  assert.equal(await resume(config.model),undefined);
  thread.reasoningEffort='persistent';
  await advertise('low','persistent');
  assert.equal(await resume(config.model),'persistent');
  assert.equal(config.model_reasoning_effort,'medium');
});

test('Codex downgrade hints expire on activity, model, default or explicit selection changes',async t=>{
  const src=loadPortalMainSource('../crates/adapters/codex/src/account_portal/main.cjs');
  const hints=new Function('require','module',src+';return nativeEffortHints;')(id=>id==='electron'?{}:require(id),{});
  const home=await fs.mkdtemp(path.join(os.tmpdir(),'cca-native-tier-'));
  t.after(()=>fs.rm(home,{recursive:true,force:true}));
  const old={model:'gpt-6.3-astra',recency:123,saved:'persistent',fallback:'xhigh'};
  const current={...old,saved:'medium',levels:new Set(['xhigh','persistent'])};
  const down=hints(home);
  const ids=['unchanged','changed','explicit','model','default','settings'];
  await Promise.all(ids.map(id=>down(id,old)));
  const file=path.join(home,'.cca-native-efforts.json');
  const stored=JSON.parse(await fs.readFile(file,'utf8'));
  assert.equal(stored.length,ids.length);
  assert(stored.every(row=>/^[a-f0-9]{128}$/.test(row)));
  assert.equal((await down('unchanged',{...old,saved:'medium'})).downgraded,true);
  await down('explicit');
  const up=hints(home);
  assert.equal((await up('unchanged',current)).restore,'persistent');
  assert.equal(await up('unchanged',current),undefined);
  for (const [id,override] of [['changed',{recency:124}],['model',{model:'gpt-6-sol'}],
    ['default',{fallback:'low'}],['settings',{saved:'low'}],['explicit',{}]]) {
    assert.equal((await up(id,{...current,...override}))?.restore,undefined);
    assert.equal(await up(id,current),undefined);
  }
  await fs.writeFile(file,'not-json');
  assert.equal(await up('bad',old),undefined);
  assert.equal(await fs.readFile(file,'utf8'),'not-json');
});

test('Codex handoff compacts on the old credential before resuming the same thread',async t=>{
  const src=loadPortalMainSource('../crates/adapters/codex/src/account_portal/main.cjs');
  const create=new Function('require','module',src+';return createThreadHandoff;')(id=>id==='electron'?{}:require(id),{});
  const prior={model:'gpt-5',context:1000000,key:'alpha'},target={model:'gemini-4-pro',context:128000,key:'beta'};
  const catalog={complete:true,revision:'revision',routes:new Map([prior,target].map(r=>[r.model,r]))};
  const threadId='native-thread';
  for (const mode of ['ok','error','cancel','timeout','still-large','wrong-turn','active','pending','changed',
    'wrong-id','wrong-model','missing-unload','failed-resume','failed-recovery','concurrent',
    'other-usage','no-usage','overlap']) {
    await t.test(mode,async()=>{
      const steps=[];
      let bound=prior;
      const thread=()=>({id:threadId,model:bound.model,modelProvider:'cca_managed',path:'same.jsonl',ephemeral:false,
        status:{type:mode==='active'?'active':'idle'}});
      const notify=(method,fields)=>handoff.observe({method,params:{threadId,...fields}});
      const usage=(n,turnId='before')=>notify('thread/tokenUsage/updated',{turnId,tokenUsage:{last:{totalTokens:n}}});
      const hints=[];
      const handoff=create({
        onGenerating:id=>hints.push(id),
        timeout:40,fingerprint:v=>v,readCatalog:async()=>mode==='changed'?{...catalog,revision:'new'}:catalog,
        rpc:async(method,{threadId:id})=>{
          assert.equal(id,threadId);
          if (method==='thread/read') return {thread:thread()};
          if (method==='thread/unsubscribe') {steps.push('release');return {status:'unsubscribed'};}
          if (method==='thread/compact/start') {
            steps.push('compact-'+bound.key);
            notify('turn/started',{turn:{id:'compact'}});
            if (mode==='timeout') return {};
            if (mode==='error') throw Error();
            if (mode==='overlap') notify('turn/started',{turn:{id:'other'}});
            if (mode!=='no-usage') usage(mode==='still-large'?200000:32000,mode==='other-usage'?'other':'compact');
            notify('item/completed',{turnId:mode==='wrong-turn'?'other':'compact',item:{type:'contextCompaction'}});
            notify('turn/completed',{turn:{id:'compact',status:mode==='cancel'?'interrupted':'completed'}});
            return {};
          }
          return {data:mode==='pending'?[{}]:[]};
        },
        resume:async(id,binding,route)=>{
          steps.push('resume-'+route.key);
          if (mode==='failed-recovery' || (mode==='failed-resume' && binding===target)) throw Error();
          bound=binding;
          if (mode!=='missing-unload') notify('thread/status/changed',{status:{type:'notLoaded'}});
          const result={thread:thread(),model:route.model,modelProvider:'cca_managed'};
          if (mode==='wrong-id' && bound===target) result.thread.id='wrong';
          if (mode==='wrong-model' && bound===target) result.model='wrong';
          return result;
        },
      });
      usage(287000);
      const run=()=>handoff.switchTo(threadId,prior,target,catalog);
      const first=run();
      if(mode==='concurrent') await assert.rejects(run(),/等待/);
      if (mode==='ok'||mode==='concurrent') {
        await first;
        assert.deepEqual(steps,['compact-alpha','release','resume-beta']);
      } else {
        const uncertain=['failed-recovery','missing-unload'].includes(mode);
        await assert.rejects(first,uncertain?/未确认/:/压缩|请等待|变化|已恢复/);
        assert.equal(handoff.uncertain.has(threadId),uncertain);
        assert.equal(bound,prior);
        if (!['failed-recovery','failed-resume','wrong-id','wrong-model','missing-unload'].includes(mode))
          assert.ok(!steps.includes('release'));
        else assert.equal(steps.at(-1),'resume-alpha');
      }
      assert.equal(handoff.busy(threadId),false);
      assert.deepEqual(hints,mode==='active'?[threadId]:[]);
    });
  }
});

test('Codex managed model discovery is independent of the optional balance endpoint',async()=>{
  const provider={base_url:'https://models.example.test/v1',wire_api:'responses',
    requires_openai_auth:false,experimental_bearer_token:'fixture-A'};
  for (const enabled of [false,true]) {
    let queried=0;
    const config={model:'gpt-5',model_provider:'cca_managed',model_providers:{cca_managed:provider}};
    const local={getConnectionState:()=> 'connected',
      sendAppServerRequest:async()=>({config}),sendInternalRequest:async()=>({result:{data:[]}})};
    await savedBalanceMainFixture(null,null,{local,
      policy:{managedModelDiscovery:enabled,balance:undefined,balanceHelper:undefined},
      request:async()=>{queried++;return Response.json({data:[{id:'gpt-5'}]});}});
    const list=await local.sendInternalRequest({method:'model/list',id:1,params:{}});
    assert.equal(queried,Number(enabled));
    assert.equal(list.result.data.length,Number(enabled));
  }
});

test('Codex shares one startup window across picker rechecks and still verifies the current route',async()=>{
  for (const mode of ['slow','timeout','changed']) {
    const provider={base_url:'https://models.example.test/v1',wire_api:'responses',
      requires_openai_auth:false,experimental_bearer_token:'fixture-A'};
    const native=[{model:'native'}];
    const timeouts=[];
    let reads=0, requests=0;
    const abortSignal={timeout(ms){
      const controller=new AbortController();
      timeouts.push(ms);
      if ((!reads && (mode==='timeout'||ms<8100)) || (reads===2 && ms<3200))
        queueMicrotask(()=>controller.abort());
      return controller.signal;
    }};
    const local={
      getConnectionState:()=> 'connected',
      sendAppServerRequest:async method=>{
        assert.equal(method,'config/read');
        if (++reads===1 || reads===3) await new Promise(resolve=>setImmediate(resolve));
        const current=mode==='changed' && reads>1 ? {...provider,experimental_bearer_token:'fixture-B'} : provider;
        return {config:{model:'gpt-5',model_provider:'cca_managed',model_providers:{cca_managed:current}}};
      },
      sendInternalRequest:async()=>({result:{data:native}}),
    };
    const {state}=await savedBalanceMainFixture(null,null,{local,abortSignal,request:async()=>{
      requests++;
      state.now += 3100;
      return Response.json({data:[{id:'gpt-5'}]});
    }});
    const list=await local.sendInternalRequest({method:'model/list',id:1,params:{}});
    assert.equal(list.result.data[0].model,mode==='slow'?'gpt-5':'native',mode);
    assert.equal(requests,mode==='timeout'?0:1);
    assert.equal(reads,mode==='timeout'?1:2);
    assert.equal(timeouts[0],15000);
    if (reads===2) assert.equal(timeouts.at(-1),15000);
    if (mode==='slow') {
      // The native host wrote its config after a slow route recheck.
      state.now += 17700;
      timeouts.length=0;
      const repeated=await local.sendInternalRequest({method:'model/list',id:3,params:{}});
      assert.equal(repeated.result.data[0].model,'gpt-5');
      assert.deepEqual(timeouts,[9200,9200]);
      state.now += 9300;
      timeouts.length=0;
      const warm=await local.sendInternalRequest({method:'model/list',id:2,params:{}});
      assert.equal(warm.result.data[0].model,'gpt-5');
      assert.deepEqual(timeouts,[2500,2500]);
    }
  }
});

test('Codex names and effort choices share the same IDs and limits as native requests',async()=>{
  const config={model:'claude-opus-5-6',model_provider:'cca_managed',model_providers:{
    cca_managed:{base_url:'https://models.example.test/v1',wire_api:'responses',
      requires_openai_auth:false,experimental_bearer_token:'fixture-A'}}};
  const data=[
    {id:config.model},{id:'claude-fable-5-2'},{id:'claude-sonnet-4-6'},{id:'claude-opus-4-5'},
    {id:'claude-haiku-5-5'},{id:'claude-haiku-4-5'},{id:'gemini-4-hydrogen'},
    {id:'gemini-4-neon',supports_thinking:false},{id:'gemini-4-carbon',reasoning_efforts:['high','low']},
    {id:'gemini-4-helium',reasoning_efforts:[]},{id:'gpt-6.3-astra'},{id:'gpt-6.2-sol'},{id:'gpt-6-astra'},
  ];
  // The client can already know this ID and still supply a raw label.
  const native=[{model:'gemini-4-helium',displayName:'gemini-4-helium',
    supportedReasoningEfforts:['low','medium','high','xhigh'].map(reasoningEffort=>({reasoningEffort}))},
    {model:'gpt-6.2-sol',id:'gpt-6.2-sol',displayName:'GPT-6.2-Sol'},
    {model:'gpt-6-astra',id:'gpt-6-astra',displayName:'6 Astra'}];
  const local={
    getConnectionState:()=> 'connected',
    sendAppServerRequest:async()=>({config}),
    threadStartPreparation:{prepare:r=>r},clientRequestQueue:{options:{}},routeIncomingMessage:r=>r,
    sendInternalRequest:async req=>req.method==='model/list'?{result:{data:native}}:local.threadStartPreparation.prepare(req),
  };
  const {state}=await savedBalanceMainFixture(null,null,{local,request:async()=>Response.json({data})});
  const choices=structuredClone((await local.sendInternalRequest({method:'model/list',id:1,params:{}})).result.data);
  const rows=new Map(choices.map(r=>[r.model,r]));
  const levels=id=>rows.get(id).supportedReasoningEfforts.map(x=>x.reasoningEffort);
  assert.equal(rows.size,data.length);
  for(const [id,name] of [[config.model,'Claude Opus 5.6'],['claude-fable-5-2','Claude Fable 5.2'],
    ['claude-sonnet-4-6','Claude Sonnet 4.6'],['claude-haiku-5-5','Claude Haiku 5.5'],
    ['gemini-4-hydrogen','Gemini 4 Hydrogen'],['gpt-6.3-astra','GPT\u20116.3 Astra'],
    ['gpt-6.2-sol','GPT\u20116.2 Sol'],['gpt-6-astra','GPT\u20116 Astra']]){
    assert.equal(rows.get(id).displayName,name);
    assert.equal(rows.get(id).id,id);
  }
  const three=['low','medium','high'];
  for(const id of [config.model,'claude-fable-5-2','claude-haiku-5-5'])assert.deepEqual(levels(id),[...three,'xhigh','max']);
  assert.deepEqual(levels('claude-sonnet-4-6'),[...three,'max']);
  assert.deepEqual(levels('claude-opus-4-5'),three);
  assert.deepEqual(levels('claude-haiku-4-5'),[]);
  assert.deepEqual(levels('gemini-4-hydrogen'),[...three,'xhigh']);
  assert.deepEqual(levels('gemini-4-neon'),['none']);
  assert.deepEqual(levels('gemini-4-carbon'),['low','high']);
  assert.deepEqual(levels('gemini-4-helium'),[]);
  assert.equal(rows.get('gemini-4-helium').displayName,'Gemini 4 Helium');
  assert.equal(native[0].supportedReasoningEfforts.length,4);
  let seq=2;
  for(const model of [config.model,'claude-sonnet-4-6','gemini-4-hydrogen']){
    for(const effort of levels(model)){
      const result=await local.sendInternalRequest({method:'thread/start',id:seq++,params:{model,
        config:{model_reasoning_effort:effort}}});
      assert.equal(result.params.model,model);
      assert.equal(result.params.config.model_reasoning_effort,effort);
    }
  }
  // An ID-only refresh of all four Gemini models should restore only the
  // supported choices. Carbon has no xhigh, even under the same key.
  state.now+=300001;
  for(const entry of data){
    delete entry.supports_thinking;
    delete entry.reasoning_efforts;
  }
  const refreshed=structuredClone((await local.sendInternalRequest({method:'model/list',id:seq++,params:{}})).result.data);
  for(const family of ['carbon','neon','helium','hydrogen']){
    const model='gemini-4-'+family;
    const row=refreshed.find(r=>r.model===model);
    assert.deepEqual(row.supportedReasoningEfforts.map(v=>v.reasoningEffort),
      family==='carbon'?three:[...three,'xhigh']);
    const result=await local.sendInternalRequest({method:'thread/start',id:seq++,params:{model,
      config:{model_reasoning_effort:'max'}}});
    assert.equal(result.params.config.model_reasoning_effort,family==='carbon'?'high':'xhigh');
  }
});

test('Codex incompatible host methods leave the native route intact and never advertise groups',async()=>{
  const {installModelHost}=await savedBalanceMainFixture();
  let ready=0;
  const rpc={ccaModelReady:async()=>{ready++;},ccaModelCatalog:async()=>undefined};
  for(const options of [Object.freeze({}),{prepareDesktopRequest:42},
      {get prepareDesktopRequest(){throw Error('unavailable')}}]){
    const prepare=r=>r, deliver=r=>r;
    const local={sendAppServerRequest:async()=>{},threadStartPreparation:{prepare},clientRequestQueue:{options},
      routeIncomingMessage:deliver,sendInternalRequest:async r=>r};
    installModelHost(local,rpc);
    assert.equal(local.threadStartPreparation.prepare,prepare);
    assert.equal(local.routeIncomingMessage,deliver);
    assert.equal(ready,0);
  }
  const local={threadStartPreparation:{prepare:r=>r},clientRequestQueue:{options:{}},
    routeIncomingMessage:r=>r,sendInternalRequest:async r=>r};
  const original=local.sendInternalRequest;
  installModelHost(local,{ccaModelCatalog:rpc.ccaModelCatalog});
  assert.equal(local.sendInternalRequest,original);
  installModelHost({...local},rpc);
  assert.equal(ready,0);
  local.sendAppServerRequest=async()=>{};
  installModelHost(local,rpc);
  const wrapped=local.sendInternalRequest;
  installModelHost(local,rpc);
  assert.equal(local.sendInternalRequest,wrapped);
  assert.equal(ready,1);
});

test('Codex native model/list scopes both request paths to the current managed credential',async()=>{
  const native = {id:7,result:{data:[{model:'gpt-5',displayName:'Native GPT',isDefault:true,
    defaultReasoningEffort:'xhigh',supportedReasoningEfforts:[{reasoningEffort:'xhigh'}]}],nextCursor:null}};
  const provider = {base_url:'https://models.example.test/v1',wire_api:'responses',requires_openai_auth:false,
    experimental_bearer_token:'fixture-A'};
  const config = {model:'gemini-4-carbon',model_provider:'cca_managed',model_providers:{cca_managed:provider}};
  const calls = [], pending = new Map();
  let response = native, duringRead;
  const local = {
    getConnectionState:()=> 'connected',
    sendAppServerRequest:async method=>{assert.equal(method,'config/read');return {config:structuredClone(config)};},
    sendInternalRequest:async()=>response,
    clientRequestQueue:{
      enqueueDestination(dest,request,prewarm,schedule,options){
        pending.set(String(request.id),{request,method:request.method,...options});
      },
      get:id=>pending.get(id),
    },
    routeIncomingMessage:msg=>msg,
  };
  const request = async (url,init)=>{
    calls.push([url,init.headers.Authorization,init.redirect]);
    duringRead?.();
    const ids = ['gpt-5','gemini-4-carbon','claude-opus-5-6','gpt-5','gpt-5-image','codex-auto-review',
      'gpt-5-realtime','gpt-6.3-astra','gpt-5/invalid','gemini-4-embedding'];
    return Response.json({data:ids.map(id=>({id,reasoning_efforts:['high','bad','low']}))});
  };
  const {state} = await savedBalanceMainFixture(null,null,{local,request});
  const req = {method:'model/list',id:7,params:{}};
  const list = (params={})=>local.sendInternalRequest({...req,params});
  const rows = structuredClone((await list()).result.data);
  assert.deepEqual(rows.map(row=>row.model),['gpt-6.3-astra','claude-opus-5-6','gemini-4-carbon','gpt-5']);
  assert.deepEqual(rows.filter(row=>row.isDefault).map(row=>row.model),[config.model]);
  assert.equal(rows.find(row=>row.model==='gpt-5').displayName,'Native GPT');
  assert.deepEqual(rows.find(row=>row.model==='gpt-5').supportedReasoningEfforts,[]);
  assert.equal(rows.find(row=>row.model==='gpt-5').defaultReasoningEffort,'high');
  assert.equal(native.result.data[0].defaultReasoningEffort,'xhigh');
  assert.deepEqual(rows[1].supportedReasoningEfforts.map(v=>v.reasoningEffort),['low','high']);
  assert.equal(native.result.data[0].isDefault,true);
  let release;
  const barrier = new Promise(resolve=>{release=resolve;});
  local.clientRequestQueue.enqueueDestination({},req,false,{}, {dispatchBarrier:barrier});
  assert.equal(pending.get('7').request,req);
  assert.equal(local.routeIncomingMessage(native),native);
  release();
  await pending.get('7').dispatchBarrier;
  assert.deepEqual(structuredClone(local.routeIncomingMessage(native).result.data),rows);
  pending.get('7').request = {...req};
  assert.equal(local.routeIncomingMessage(native),native);
  assert.equal(await list({limit:1}),native);
  for(const data of [[{slug:'gpt-5'}],[{model:'gpt-5',supportedReasoningEfforts:['auto']}],
      [{model:'gpt-5',supportedReasoningEfforts:{levels:[]}}],[null]]) {
    response={id:7,result:{data,nextCursor:null}};
    assert.equal(await list(),response);
  }
  response=native;
  assert.deepEqual(calls,[['https://models.example.test/v1/models','Bearer fixture-A','error']]);
  state.now += 300001;
  assert.equal(await list({cursor:'p2'}),native);
  assert.equal(await list({modelProvider:'openai'}),native);
  response = {id:7,error:{message:'offline'}};
  assert.equal(await list(),response);
  response = native;
  state.hidden = true;
  assert.equal(await list(),native);
  state.hidden = false;
  config.model_provider = 'openai';
  assert.equal(await list(),native);
  config.model_provider = 'cca_managed';
  assert.equal(calls.length,1);
  duringRead = ()=>{provider.experimental_bearer_token='fixture-B';};
  assert.equal(await list(),native);
  assert.equal((await list()).result.data.length,4);
  assert.equal(calls.at(-1)[1],'Bearer fixture-B');
});

test('Codex tags only the first real attempt and keeps the native operation fixed', async () => {
  const { state, read, calls, exe } = await savedBalanceMainFixture();
  state.result = { identity: 'a'.repeat(64), amountCny: 4.25 };
  await read('manual\r\nOther: value');
  await read('constructor');
  assert.equal(calls.length, 0);
  await read();
  for (const reason of ['startup', 'timer', 'focus', 'open', 'switch', 'manual', 'turn']) {
    state.now += 300_000;
    const result = await read(reason, 'with-schedule');
    assert.equal(result.amountCny, 4.25);
    assert.equal(result.autoRetryMs, 300_000);
    await read('open');
  }
  assert.deepEqual(state.reasons, ['auto', 'startup', 'timer', 'focus', 'open', 'switch', 'manual', 'turn']);
  for (const call of calls) assert.deepEqual(call, [exe, 'codex', 'balance']);
});

test('Codex route watch ignores unrelated writes, coalesces changes and recovers after a watch failure', async t => {
  const temp = await fs.mkdtemp(path.join(os.tmpdir(), 'cca-codex-watch-'));
  t.after(() => fs.rm(temp, { recursive: true, force: true }));
  const home = path.join(temp, '.codex');
  await fs.mkdir(home);
  const real = require('node:fs');
  let fail = true;
  const watches = new Set();
  const fileSystem = {
    ...real, watch(...args) {
      if (fail) throw new Error('unavailable');
      const watcher = real.watch(...args);
      watches.add(watcher);
      watcher.once('close', () => watches.delete(watcher));
      return watcher;
    },
  };
  const { handler, calls } = await savedBalanceMainFixture(home, fileSystem);
  const host = routeWindow(t);
  const meta = () => handler(host.event, 'meta');
  assert.equal((await meta()).routeWatched, false);
  fail = false;
  assert.equal((await meta()).routeWatched, true);
  await fs.writeFile(path.join(home, 'history.jsonl'), '{}');
  await wait(250);
  assert.deepEqual(host.messages, []);
  const changed = ['cca:codex-account:route-changed', true];
  for (const file of ['config.toml', 'auth.json']) {
    for (let i = 0; i < 5; i++) real.writeFileSync(path.join(home, file), 'fixture-' + i);
    assert.deepEqual(await host.next(), changed);
  }
  fail = true;
  [...watches][0].emit('error', new Error('watch interrupted'));
  assert.deepEqual(await host.next(), ['cca:codex-account:route-changed', false]);
  fail = false;
  assert.equal((await meta()).routeWatched, true);
  await fs.unlink(path.join(home, 'config.toml'));
  assert.deepEqual(await host.next(), changed);
  assert.equal(calls.length, 0);
  host.event.sender.emit('destroyed');
  await wait(50);
  assert.equal(watches.size, 0);
});

function turnNotificationFixture() {
  const fixture = {
    subscriptions: 0, disposed: 0, connected: true,
    getConnectionState: () => fixture.connected ? 'connected' : 'disconnected',
    getAuthMethod: () => 'chatgpt',
    sendAppServerRequest: async () => ({ config: {} }),
    registerInternalNotificationHandler(notify, options) {
      fixture.options = structuredClone(options);
      fixture.notify = notify;
      fixture.subscriptions++;
      return () => { fixture.disposed++; };
    },
    registerInternalConnectionStateHandler(onState) {
      fixture.onState = onState;
      return () => { fixture.onState = null; };
    },
    start: (id, threadId = 'one', startedAt) => fixture.notify({
      method: 'turn/started', params: { threadId, turn: { id, startedAt } },
    }),
    end: (id, status = 'completed', threadId = 'one', error = null) => fixture.notify({
      method: 'turn/completed', params: { threadId, turn: { id, status, error, items: ['never forward'] } },
    }),
  };
  return fixture;
}

test('Codex distinguishes a signed-out official connection from a failed, unsupported or stale account read', async () => {
  const { state, event, handler, calls } = await savedBalanceMainFixture();
  const local = state.local = turnNotificationFixture();
  const account = () => handler(event, 'account');
  local.getAuthMethod = () => null;
  assert.equal((await account()).mode, 'signed-out');
  delete local.getAuthMethod;
  assert.equal((await account()).reason, 'unknown-login');
  local.getAuthMethod = () => { throw new Error('not connected'); };
  assert.equal((await account()).reason, 'backend');
  local.getAuthMethod = () => { local.connected = false; return null; };
  assert.equal((await account()).reason, 'backend');
  assert.equal(calls.length, 0);
});

test('Codex sends only a signal for a new, successfully completed, non-ephemeral turn', async () => {
  const { state, event, handler, read } = await savedBalanceMainFixture();
  const local = state.local = turnNotificationFixture();
  const messages = [];
  event.sender.send = (...args) => messages.push(args);
  await handler(event, 'meta');
  await handler({ ...event, senderFrame: { ...event.senderFrame } }, 'account');
  await read('invalid');
  assert.equal(local.subscriptions, 0);
  assert.equal((await handler(event, 'account')).mode, 'official');
  await read();
  assert.equal(local.subscriptions, 1);
  assert.deepEqual(local.options, { methods: ['turn/started', 'turn/completed', 'account/updated'], excludeEphemeralTurnCompletions: true });
  local.end('unseen');
  local.start('history', 'one', state.now / 1000 - 3600);
  local.end('history');
  for (const status of ['interrupted', 'failed', 'cancelled', 'inProgress']) {
    local.start(status);
    local.end(status, status);
    local.end(status);
  }
  local.start('with-error');
  local.end('with-error', 'completed', 'one', {});
  local.start('A');
  local.start('B', 'two');
  local.end('B');
  assert.deepEqual(messages, []);
  local.end('A');
  local.end('A');
  local.start('A');
  local.end('A');
  local.end('B', 'completed', 'two');
  const signal = ['cca:codex-account:turn-completed'];
  assert.deepEqual(messages, [signal, signal]);
});

test('Codex binds completion notifications to the current local, trusted frame and window lifetime', async () => {
  const { state, event, read } = await savedBalanceMainFixture();
  const messages = [];
  const first = state.local = turnNotificationFixture();
  event.sender = Object.assign(new (require('node:events').EventEmitter)(), event.sender, {
    send: (...args) => messages.push(args),
  });
  await read();
  assert.equal(first.subscriptions, 1);
  first.start('reconnect');
  first.onState('disconnected');
  first.onState('connected');
  first.notify({ method: 'account/updated', params: { data: 'do not forward' } });
  assert.deepEqual(messages.splice(0), Array(3).fill(['cca:codex-account:route-changed']));
  first.end('reconnect');
  first.start('old');
  const next = state.local = turnNotificationFixture();
  await read();
  assert.deepEqual(messages.splice(0), [['cca:codex-account:route-changed']]);
  assert.equal(first.disposed, 1);
  assert.equal(first.onState, null);
  first.end('old');
  next.start('navigate');
  event.senderFrame.url = 'https://example.invalid/';
  next.end('navigate');
  assert.equal(next.disposed, 1);
  assert.deepEqual(messages, []);
  event.sender.mainFrame = event.senderFrame = { url: 'app://-/index.html' };
  await read();
  next.start('active');
  next.end('active');
  next.start('close');
  event.sender.emit('destroyed');
  next.end('close');
  assert.equal(next.disposed, 2);
  assert.deepEqual(messages, [['cca:codex-account:turn-completed']]);
});

test('Codex saved balance retains only a matching identity and exposes just amount and original timestamp', async () => {
  const { calls, exe, state, read, handler, event } = await savedBalanceMainFixture();
  assert.equal((await handler(event, 'meta')).savedBalanceEnabled, true);
  assert.equal(calls.length, 0);
  const first = 'a'.repeat(64), second = 'b'.repeat(64);
  state.result = { identity: first, amountCny: 12.34, privateField: 'fixture-only' };
  const initial = { amountCny: 12.34, updatedAt: state.now };
  const publicResult = async () => structuredClone(await read());
  assert.deepEqual(await Promise.all([publicResult(), publicResult()]), [initial, initial]);
  state.now += 4_999;
  assert.deepEqual(await publicResult(), initial);
  assert.deepEqual(calls, [[exe, 'codex', 'balance']]);
  state.now++;
  state.result = { identity: first, amountCny: null };
  assert.deepEqual(await publicResult(), initial);
  assert.equal(calls.length, 1, 'reopening after 5 seconds does not query the service');
  assert.deepEqual(structuredClone(await read('manual')), initial);
  assert.equal(calls.length, 2);
  state.now += 14_999;
  assert.deepEqual(structuredClone(await read('turn')), initial);
  assert.equal(calls.length, 2);
  state.now++;
  state.result = { identity: second, amountCny: null };
  assert.equal(await read('turn'), null);
  state.now += 299_999;
  state.result = { identity: second, amountCny: 0 };
  assert.equal(await read(), null);
  state.now++;
  assert.deepEqual(await publicResult(), { amountCny: 0, updatedAt: state.now });
  state.now += 5_000;
  state.result = { identity: 'invalid', amountCny: 25 };
  assert.equal(await read('manual'), null);
});

test('Codex masks the old window when another window reads a different saved account', async () => {
  const { state, read, handler, event, calls } = await savedBalanceMainFixture();
  const other = { ...event, sender: { ...event.sender } };
  state.result = { identity: 'a'.repeat(64), amountCny: 1 };
  assert.equal((await read()).amountCny, 1);
  assert.equal((await handler(event, 'privacy')).hidden, false);
  state.now += 5000;
  state.result = { identity: 'b'.repeat(64), amountCny: 2 };
  assert.equal((await handler(other, 'saved-balance', 'manual')).amountCny, 2);
  assert.equal((await handler(event, 'privacy')).hidden, true);
  assert.equal((await handler(other, 'privacy')).hidden, false);
  assert.equal(calls.length, 2);
});

test('Codex saved balance verifies the helper, frame and privacy before exposing any result', async () => {
  const { calls, state, read, handler, event } = await savedBalanceMainFixture();
  const deferred = Promise.withResolvers();
  state.result = deferred.promise;
  state.hidden = true;
  assert.equal(await read(), null);
  assert.equal(await read(undefined, 'with-schedule'), null);
  state.hidden = false;
  assert.equal((await read('extra')).mode, 'unavailable');
  assert.equal((await read('extra', 'with-schedule')).mode, 'unavailable');
  assert.equal((await read('manual', 'with-schedule', true)).mode, 'unavailable');
  assert.equal((await handler({ ...event, senderFrame: { ...event.senderFrame } }, 'saved-balance')).mode, 'unavailable');
  const original = state.bytes;
  state.bytes = Buffer.from('different addon contents');
  assert.equal(await read(), null);
  assert.equal(calls.length, 0);
  state.bytes = original;
  state.now += 5_000;
  const pending = read('manual');
  await wait(0);
  assert.equal(calls.length, 1);
  state.hidden = true;
  deferred.resolve({ identity: 'a'.repeat(64), amountCny: 34.56 });
  assert.equal(await pending, null);
  state.hidden = false;
  assert.equal(await read(), null);
  assert.equal(calls.length, 1);
});

test('Codex unified widget follows sidebar geometry and blocks synthetic clicks', async t => {
  const { Window } = await import('happy-dom');
  const window = new Window({ url: 'app://-/index.html', width: 1200, height: 720 });
  const { document } = window;
  t.after(() => window.happyDOM.close());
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
  const reposition = runPortalPreload(preload, sandbox);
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
  reposition();
  assert.equal(toggle.getAttribute('data-cca-layout'), 'collapsed');
  assert.equal(toggle.style.left, '12px');
  assert.equal(toggle.style.bottom, '10px');
  document.documentElement.dataset.codexWindowType = 'settings';
  reposition();
  assert.equal(toggle.getAttribute('data-cca-layout'), 'hidden');
  document.documentElement.dataset.codexWindowType = 'electron';
  reposition();
  assert.equal(toggle.getAttribute('data-cca-layout'), 'collapsed');
  assert.equal(document.querySelectorAll('#cca-codex-portal-host').length, 1);
});

test('Codex desktop Traditional Chinese profile and settings controls locate the same sidebar footer', async t => {
  const { Window } = await import('happy-dom');
  const window = new Window({ url:'app://-/index.html', width:1200, height:720 });
  t.after(()=>window.happyDOM.close());
  const { document } = window;
  document.documentElement.dataset.codexWindowType = 'electron';
  document.body.innerHTML = '<div data-app-shell-frame data-app-shell-sidebar-open="true"><div id="app-shell-sidebar"><button aria-label="開啟帳戶選單">使用者</button></div></div>';
  const sidebar = document.getElementById('app-shell-sidebar');
  const button = sidebar.querySelector('button');
  sidebar.getBoundingClientRect = () => ({left:0,top:0,right:240,bottom:720,width:240,height:720});
  button.getBoundingClientRect = () => ({left:12,top:676,right:228,bottom:708,width:216,height:32});
  const source = await fs.readFile(path.join(__dirname, '../crates/adapters/codex/src/account_portal/preload.js'), 'utf8');
  const reposition = runPortalPreload(source, {document,window,NodeFilter:window.NodeFilter,
    MutationObserver:window.MutationObserver,ResizeObserver:window.ResizeObserver,
    process:{isMainFrame:true},location:window.location,setTimeout,clearTimeout,
    require:()=>({ipcRenderer:{invoke:async()=>({mode:'official'})}})});
  await wait(30);
  const toggle = document.getElementById('cca-codex-portal-host').shadowRoot.querySelector('[data-cca-codex-toggle="1"]');
  for(const aria of ['開啟帳戶選單','打開個人資料功能表','開啟設定','打開設置']) {
    button.setAttribute('aria-label',aria);
    reposition();
    assert.equal(toggle.getAttribute('data-cca-layout'),'expanded',aria);
    assert.equal(toggle.style.top,'678px',aria);
  }
});

test('Windows View menu opens only the owning top-level Codex window', async () => {
  const source = loadPortalMainSource('../crates/adapters/codex/src/account_portal/main.cjs');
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

async function codexMenuFixture(t, { initial = {}, webActions = [], clock = {} } = {}) {
  const { Window } = await import('happy-dom');
  const window = new Window({ url: 'app://-/index.html', width: 1200, height: 720 });
  const { document } = window;
  t.after(() => {
    window.dispatchEvent(new window.Event('blur'));
    return window.happyDOM.close();
  });
  document.documentElement.dataset.codexWindowType = 'electron';
  const preload = await fs.readFile(path.join(__dirname, '../crates/adapters/codex/src/account_portal/preload.js'), 'utf8');
  const calls = [];
  const listeners = new Map();
  const replies = {
    meta: { brandName: 'Fixture' },
    account: { mode: 'official' },
    status: { status: 'ready', from: 'Official' },
    'thread-info': { status: 'ok', canSyncLive: true, totalThreads: 1 },
    preview: { status: 'preview', id: 'ticket', from: 'Official', to: 'Provider', providerHost: 'api.fixture.test' },
    'confirm-sync': { status: 'committed', to: 'Provider', syncStatus: 'busy' },
    ...initial,
  };
  const ipcRenderer = {
    on: (channel, listener) => listeners.set(channel, listener),
    invoke: async (_, action, ...args) => {
      calls.push([action, args[0]]);
      const reply = replies[action];
      return typeof reply === 'function' ? reply(...args) : reply;
    },
  };
  const sandbox = {
    document, window, NodeFilter: window.NodeFilter,
    MutationObserver: window.MutationObserver, ResizeObserver: window.ResizeObserver,
    process: { isMainFrame: true }, location: window.location, setTimeout, clearTimeout, ...clock,
    require: () => ({ ipcRenderer }),
  };
  runPortalPreload(preload
    .replace('const webActions = [];', 'const webActions = ' + JSON.stringify(webActions) + ';')
    .replace('const windowsEntrypoints = false;', 'const windowsEntrypoints = true;')
    .replace('const routeSwitchEnabled = false;', 'const routeSwitchEnabled = true;'), sandbox);
  await wait(30);
  const open = listeners.get('cca:codex-account:open');
  const shadow = document.getElementById('cca-codex-portal-host').shadowRoot;
  const find = selector => shadow.querySelector(selector);
  const click = selector => {
    const event = new window.MouseEvent('click', { bubbles: true });
    Object.defineProperty(event, 'isTrusted', { value: true });
    find(selector).dispatchEvent(event);
  };
  const close = () => window.dispatchEvent(new window.KeyboardEvent('keydown', { key: 'Escape' }));
  return { window, find, click, open, close, calls, replies, listeners };
}

const blockedId = "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0";
function addProviderBlock(window, title = "模型提供商不匹配", settings = "打开提供商设置") {
  const { document } = window;
  const page = document.createElement("section");
  page.innerHTML = '<div data-app-action-sidebar-thread-row data-app-action-sidebar-thread-active="true" ' +
    'data-app-action-sidebar-thread-kind="local" data-app-action-sidebar-thread-host-id="local" ' +
    'data-sidebar-archive-thread-id="' + blockedId + '"></div>' +
    '<aside role="alert"><div><h3>' + title + '</h3><span>说明</span></div>' +
    '<div><button>在新聊天中继续</button><button>' + settings + '</button></div></aside>';
  document.body.append(page);
  const find = selector => page.querySelector("[data-cca-thread-actions] " + selector);
  const click = (selector = 'button') => {
    const event = new window.MouseEvent("click", { bubbles: true });
    Object.defineProperty(event, "isTrusted", { value: true });
    find(selector).dispatchEvent(event);
  };
  return { page, find, click, row: page.firstElementChild };
}

test("only a matching active thread can relabel the generic model settings toast",async t=>{
  const {window,listeners}=await codexMenuFixture(t);
  const {page}=addProviderBlock(window);
  const busy=listeners.get("cca:codex-account:model-busy");
  const toast=window.document.createElement("li");
  toast.setAttribute("data-sonner-toast","");
  toast.innerHTML='<span>无法更新模型设置</span><button>关闭</button>';
  page.append(toast);
  busy({},'some-other-thread');
  assert.equal(toast.firstChild.textContent,'无法更新模型设置');
  busy({},blockedId);
  assert.equal(toast.firstChild.textContent,'正在回复，请在本轮结束后再切换模型。');
  assert.equal(toast.lastChild.textContent,'关闭');
  toast.firstChild.textContent='无法更新模型设置，请检查配置文件';
  busy({},blockedId);
  assert.equal(toast.firstChild.textContent,'无法更新模型设置，请检查配置文件');
  toast.firstChild.textContent='Couldn’t update model settings';
  await wait(20);
  assert.match(toast.firstChild.textContent,/Wait for this reply/);
});

test("Codex mismatch action previews and migrates only the selected local conversation", async t => {
  const { window, calls, replies } = await codexMenuFixture(t);
  const before = calls.length;
  const { page, click, find } = addProviderBlock(window);
  await wait(30);
  assert.equal(find("button").textContent, "迁移到当前线路");
  assert.equal(find("button:last-child").hidden, true);
  assert.equal(page.querySelector("aside button"), find("button"));
  find("button").click();
  assert.equal(calls.length, before, "no automatic IPC or synthetic activation");
  replies["preview-thread"] = { status: "preview", id: "once", from: "Official", to: "Provider" };
  click();
  await wait(10);
  assert.equal(find("button").textContent, "确认迁移");
  assert.match(find("[role=status]").textContent, /仅迁移这条会话.*Fixture 网关/);
  click("button:last-child");
  assert.equal(find("button").textContent, "迁移到当前线路");
  click();
  await wait(10);
  const writing = Promise.withResolvers();
  replies["confirm-thread"] = writing.promise;
  click();
  click();
  assert.equal(find("button").getAttribute("aria-busy"), "true");
  writing.resolve({ status: "synced", to: "Provider" });
  await wait(20);
  assert.match(find("[role=status]").textContent, /已迁移到Fixture 网关/);
  assert.equal(find("button").textContent, "刷新当前窗口");
  assert.equal(page.querySelectorAll("[data-cca-thread-actions]").length, 1);
  const native = [...page.querySelectorAll("aside button")].filter(button => !button.closest("[data-cca-thread-actions]"));
  assert.deepEqual(native.map(button => button.textContent), ["在新聊天中继续", "打开提供商设置"]);
  assert.deepEqual(calls.slice(before), [
    ["preview-thread", blockedId], ["cancel-thread", "once"], ["preview-thread", blockedId], ["confirm-thread", "once"],
  ]);
});

for (const [title, settings] of [
  ["模型提供商不可用", "打开提供商设置"],
  ["模型供應商無法使用", "開啟供應商設定"],
  ["Model provider unavailable", "Open provider settings"],
]) {
  test(`Codex offers migration back to official after removing the gateway (${title})`, async t => {
    const { window, calls, replies } = await codexMenuFixture(t);
    const before = calls.length;
    const { click, find } = addProviderBlock(window, title, settings);
    await wait(30);
    assert.equal(find("button").textContent, "迁移到当前线路");
    assert.equal(calls.length, before);
    replies["preview-thread"] = { status: "preview", id: "once", from: "Provider", to: "Official" };
    click();
    await wait(10);
    assert.match(find("[role=status]").textContent, /仅迁移这条会话.*官方订阅/);
    replies["confirm-thread"] = { status: "synced", to: "Official" };
    click();
    await wait(10);
    assert.equal(find("button").textContent, "刷新当前窗口");
    assert.deepEqual(calls.slice(before), [["preview-thread", blockedId], ["confirm-thread", "once"]]);
  });
}

test("provider action ignores unrelated, hidden, ambiguous and remote blocks and invalidates navigation", async t => {
  const { window, calls, replies } = await codexMenuFixture(t);
  const { page, find, row, click } = addProviderBlock(window, "Model provider blocked by policy", "Open provider settings");
  await wait(10);
  assert.equal(find("button"), null);
  page.dataset.appShellActivePage = "false";
  page.querySelector("h3").textContent = "Model provider mismatch";
  await wait(10);
  assert.equal(find("button"), null);
  row.dataset.appActionSidebarThreadHostId = "ssh";
  page.dataset.appShellActivePage = "true";
  await wait(10);
  assert.equal(find("button"), null);
  row.dataset.appActionSidebarThreadHostId = "local";
  const other = row.cloneNode();
  other.dataset.sidebarArchiveThreadId = "01a27fb7-9d11-7cc0-b263-ec6170580ec9";
  page.append(other);
  await wait(10);
  assert.equal(find("button"), null);
  other.remove();
  await wait(10);
  replies["preview-thread"] = { status: "loaded" };
  click();
  await wait(10);
  assert.match(find("[role=status]").textContent, /正在使用|仍在使用/);
  replies["preview-thread"] = { status: "preview", id: "stale", from: "Provider", to: "Official" };
  click();
  await wait(10);
  row.dataset.sidebarArchiveThreadId = other.dataset.sidebarArchiveThreadId;
  click();
  await wait(20);
  assert.equal(find("button"), null, "old alert is never reused for the next thread");
  assert.deepEqual(calls.at(-1), ["cancel-thread", "stale"]);
  assert.ok(!calls.some(([action]) => action === "confirm-thread"));
});

test("provider action requires an active local row and exactly one current mismatch", async t => {
  const { window, calls } = await codexMenuFixture(t);
  window.location.hash = "#/local/" + blockedId;
  const { page, row, find, click } = addProviderBlock(window);
  row.remove();
  await wait(15);
  assert.equal(find("button"), null);
  page.prepend(row);
  await wait(15);
  const before = calls.length;
  const another = addProviderBlock(window);
  click();
  await wait(15);
  assert.equal(find("button"), null);
  assert.equal(another.find("button"), null);
  assert.equal(calls.length, before);
  another.page.remove();
  await wait(15);
  assert.equal(find("button").textContent, "迁移到当前线路");
  page.setAttribute("inert", "");
  await wait(15);
  assert.equal(find("button"), null);
  page.removeAttribute("inert");
  await wait(15);
  assert.equal(find("button").textContent, "迁移到当前线路");
  const title = page.querySelector("h3").firstChild;
  title.data = "因政策限制，无法使用此模型提供商";
  await wait(15);
  assert.equal(find("button"), null);
  page.setAttribute("data-right-panel-composer-overlay-content", "true");
  title.data = "模型提供商不匹配";
  await wait(15);
  assert.equal(find("button"), null);
});

for (const [currency,expected] of [["CNY", "-¥5.20"], ["USD", "-$5.20"]]) {
  test('Codex direct negative ' + currency + ' displays the sign before the symbol', async t => {
    const { open, find } = await codexMenuFixture(t, { initial: {
      account: { mode: "provider", keyStatus:"valid", hidden:false, balance:{ currency, amount:-5.2, scope:"wallet" } },
      status: { status: "ready", from: "Provider" },
      display: { active:true, hidden:false }, privacy: {hidden:false},
    } });
    open();
    await wait(30);
    assert.ok(find(".panel").textContent.includes(expected), find(".panel").textContent);
  });
}

test('Codex brand opens only the public website and does not request account data', async t => {
  const { find, click, calls } = await codexMenuFixture(t, {
    initial: { meta: { brandName: 'Fixture' }, 'open-link': true },
    webActions: [['website', '官网'], ['homepage', '密钥帮助'], ['balance', '充值']],
  });
  const before = calls.length;
  assert.equal(find('[data-cca-codex-action="website"]'), null);
  assert.equal(find('[data-cca-codex-action="homepage"]'), null);
  click('.panel-brand');
  assert.deepEqual(calls.slice(before), [['open-link', 'website']]);
});

function savedCreditMenu(t, credit, clock) {
  return codexMenuFixture(t, {
    clock,
    initial: {
      meta: { brandName: 'Fixture', savedBalanceEnabled: true },
      privacy: { hidden: false }, 'saved-balance': credit, 'open-link': true,
    },
    webActions: [['balance', '查余额 · 充值'], ['usage', '使用记录'], ['keys', 'API 密钥']],
  });
}

test('Codex separates default route changes, thread navigation and balance privacy across opens', async t => {
  let now = 100_000;
  const { open, close, calls, window, replies, click, find, listeners } = await savedCreditMenu(t, null, {
    Date: class extends Date { static now() { return now; } },
  });
  const count = action => calls.filter(([name]) => name === action).length;
  const reopen = async () => {
    close();
    open();
    await wait(10);
  };
  open();
  await wait(10);
  now += 30_000;
  await reopen();
  for (const action of ['account', 'status']) assert.equal(count(action), 1);
  assert.equal(count('thread-info'), 0);
  assert.equal(count('saved-balance'), 3);
  now += 86_400_000;
  await reopen();
  assert.equal(count('status'), 1);
  const pending = Promise.withResolvers();
  replies.account = pending.promise;
  listeners.get('cca:codex-account:route-changed')();
  await wait(10);
  assert.equal(count('account'), 2);
  assert.equal(count('saved-balance'), 4);
  assert.equal(find('.badge').dataset.slot, 'unknown');
  assert.equal(find('.row .val').textContent, '—');
  assert.doesNotMatch(find('.panel').textContent, /正在查询/);
  pending.resolve({ mode: 'official' });
  await wait(10);
  window.location.hash = '#/local/abcdefgh';
  await reopen();
  assert.equal(count('thread-info'), 0);
  window.dispatchEvent(new window.Event('blur'));
  window.dispatchEvent(new window.Event('focus'));
  await reopen();
  assert.equal(count('status'), 2);
  assert.equal(count('account'), 2);
  replies.status = { status: 'unavailable' };
  click('.actions .refresh');
  await wait(10);
  assert.equal(count('status'), 3);
  await reopen();
  assert.equal(count('status'), 4, 'a failed read cannot be reused');
});

test('Codex never substitutes a saved gateway for a failed or conflicting live route', async t => {
  const { open, calls, replies, click, find, listeners } = await savedCreditMenu(t, null);
  open();
  await wait(20);
  replies.status = { status: 'ready', from: 'Provider' };
  for (const account of [{ mode: 'unavailable', reason: 'backend' }, { mode: 'official' }]) {
    replies.account = account;
    listeners.get('cca:codex-account:route-changed')();
    await wait(20);
    assert.equal(find('.badge').textContent, '线路未知');
    assert.equal(find('.row .val').textContent, '—');
    const button = find('.actions button:first-child');
    assert.equal(button.style.display, '');
    assert.equal(button.disabled, true);
    click('.actions button:first-child');
    assert.equal(calls.some(([action]) => ['preview', 'thread-info'].includes(action)), false);
  }
  replies.account = { mode: 'provider', keyStatus: 'unknown' };
  listeners.get('cca:codex-account:route-changed')();
  await wait(20);
  assert.equal(find('.badge').textContent, '使用中');
  assert.equal(find('.row .val').textContent, 'Fixture 网关（未验证）');
  assert.equal(find('.actions button:first-child').disabled, false);
});

test('Codex route changes during an account read reconcile once and leave the balance alone', async t => {
  const { open, close, calls, replies, find, listeners } = await savedCreditMenu(t, null);
  const changed = listeners.get('cca:codex-account:route-changed');
  const count = action => calls.filter(([name]) => name === action).length;
  const pending = Promise.withResolvers();
  replies.account = pending.promise;
  changed();
  replies.status = { status: 'ready', from: 'Provider' };
  replies.account = { mode: 'provider', keyStatus: 'unknown' };
  changed();
  changed();
  pending.resolve({ mode: 'official' });
  await wait(20);
  assert.equal(find('.badge').dataset.slot, 'provider');
  assert.equal(count('saved-balance'), 1);
  assert.equal(count('status'), 3);
  open();
  close();
  open();
  await wait(20);
  assert.equal(count('account'), 3);
  assert.equal(count('status'), 3);
});

test('Codex schedules from the actual host attempt and retries an early wakeup without losing five minutes', async t => {
  const host = await savedBalanceMainFixture();
  let now = host.state.now;
  const timers = new Set();
  const clock = {
    Date: class extends Date { static now() { return now; } },
    setTimeout(fn, delay) {
      const timer = { fn, delay };
      timers.add(timer);
      return timer;
    },
    clearTimeout: timer => timers.delete(timer),
  };
  const fire = async ms => {
    const timer = [...timers].find(timer => timer.delay === ms);
    assert.ok(timer, 'expected balance timer for ' + ms + 'ms');
    timers.delete(timer);
    now += ms;
    timer.fn();
    await wait(10);
  };
  const identity = 'e'.repeat(64);
  host.state.result = { identity, amountCny: 1 };
  const { open, close, find, calls, replies } = await savedCreditMenu(t, (...args) => {
    // The first IPC and privacy checks finish after the renderer sent its request.
    if (!host.calls.length) { now += 240; host.state.now += 240; }
    return host.read(...args);
  }, clock);
  open();
  await wait(10);
  assert.equal(find('.link-amount').textContent, '¥1.00');
  assert.equal(host.calls.length, 1);
  host.state.result = { identity, amountCny: 2 };
  host.state.now += 299_880;
  await fire(300_000);
  assert.equal(host.calls.length, 1, 'a timer may not bypass the host limit');
  host.state.now += 1_000;
  await fire(1_000);
  assert.equal(host.calls.length, 2);
  assert.equal(find('.link-amount').textContent, '¥2.00');
  replies.privacy = { hidden: true };
  host.state.now += 750;
  await fire(750);
  assert.doesNotMatch(find('.panel').textContent, /¥2\.00/);
  assert.equal(host.calls.length, 2);
  replies.privacy = { hidden: false };
  host.state.now += 299_250;
  host.state.result = null;
  await fire(299_250);
  assert.equal(host.calls.length, 3);
  assert.deepEqual(host.state.reasons, ['startup', 'timer', 'timer']);
  assert.ok([...timers].some(timer => timer.delay === 300_000), 'failures count as attempts');
  close();
  assert.ok(![...timers].some(timer => timer.delay === 300_000));
  assert.equal(calls.filter(([action]) => action === 'status').length, 1);
});

test('Codex preload coalesces completed turns after 15 seconds and never queries while blurred', async t => {
  // Keep the DOM and the test runner on their real clocks.
  let now = 1_700_000_000_000;
  const timers = new Map();
  const clock = {
    Date: class extends Date { static now() { return now; } },
    setTimeout(fn, delay) {
      const id = Symbol();
      timers.set(id, { fn, at: now + delay });
      return id;
    },
    clearTimeout: id => timers.delete(id),
  };
  function tick(ms) {
    const until = now + ms;
    for (;;) {
      const due = [...timers].filter(([, timer]) => timer.at <= until).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      timers.delete(due[0]);
      now = due[1].at;
      due[1].fn();
    }
    now = until;
  }
  const { window, calls, listeners } = await savedCreditMenu(t, { amountCny: 12.34, updatedAt: now }, clock);
  const completed = listeners.get('cca:codex-account:turn-completed');
  const reads = () => calls.filter(([action]) => action === 'saved-balance');
  assert.deepEqual(reads(), [['saved-balance', 'startup']]);
  completed();
  tick(100);
  completed();
  tick(100);
  completed();
  tick(14_799);
  assert.equal(reads().length, 1);
  tick(1);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(reads(), [['saved-balance', 'startup'], ['saved-balance', 'turn']]);
  tick(30_000);
  assert.equal(reads().length, 2, 'the burst must leave no trailing duplicate');
  completed();
  window.dispatchEvent(new window.Event('blur'));
  tick(20_000);
  completed();
  tick(20_000);
  assert.equal(reads().length, 2, 'neither pending nor new notifications may query in the background');
});

test('Codex shows saved credit on official at startup and keeps the amount during a refresh', async t => {
  const first = Promise.withResolvers();
  const { find, click, open, calls, replies } = await savedCreditMenu(t, first.promise);
  const reads = () => calls.filter(([action]) => action === 'saved-balance');
  assert.deepEqual(reads(), [['saved-balance', 'startup']]);
  open();
  await wait(10);
  assert.equal(reads().length, 1, 'opening during initialization must reuse the pending query');
  const credit = { amountCny: 12.34, updatedAt: Date.now() };
  first.resolve(credit);
  await wait(10);
  assert.equal(find('.badge').getAttribute('data-slot'), 'official');
  assert.equal(find('.link-amount').textContent, '¥12.34');
  assert.equal(find('.link-caption').textContent, '充值');
  assert.match(find('.link-amount').title, /上次更新/);
  assert.doesNotMatch(find('.trigger').title + find('.trigger').textContent, /12\.34/);
  const refresh = Promise.withResolvers();
  replies['saved-balance'] = refresh.promise;
  click('.actions .refresh');
  await wait(10);
  assert.equal(reads().length, 2);
  assert.equal(find('.link-amount').textContent, '¥12.34');
  const timestamp = find('.link-amount').title;
  refresh.resolve(credit);
  await wait(10);
  assert.equal(find('.link-amount').title, timestamp);
  click('[data-cca-codex-action="balance"]');
  assert.deepEqual(calls.at(-1), ['open-link', 'balance']);
});

test('Codex never redisplays a closed panel balance while waiting for the new privacy check', async t => {
  const { find, open, close, replies } = await savedCreditMenu(t, { amountCny: 12.34, updatedAt: Date.now() });
  assert.equal(find('.link-amount'), null, 'the startup probe must not populate a closed panel');
  open();
  await wait(10);
  assert.equal(find('.link-amount').textContent, '¥12.34');
  close();
  assert.doesNotMatch(find('.panel').innerHTML, /12\.34/);
  const nextRead = Promise.withResolvers();
  replies['saved-balance'] = nextRead.promise;
  replies.privacy = { hidden: true };
  open();
  assert.equal(find('.link-amount'), null);
  nextRead.resolve(null);
  await wait(10);
  assert.equal(find('.link-amount'), null);
});

test('Codex keeps ordinary web links on a failed saved query and discards stale and private amounts', async t => {
  const { window, find, open, click, calls, replies } = await savedCreditMenu(t, null);
  open();
  await wait(10);
  const link = '[data-cca-codex-action="balance"]';
  assert.equal(find('.link-amount'), null);
  assert.match(find(link).textContent, /查余额 · 充值/);
  assert.match(find('[data-cca-codex-action="usage"]').textContent, /使用记录/);
  assert.match(find('[data-cca-codex-action="keys"]').textContent, /API 密钥/);
  click(link);
  assert.deepEqual(calls.at(-1), ['open-link', 'balance']);
  const late = Promise.withResolvers();
  replies['saved-balance'] = late.promise;
  click('.actions .refresh');
  assert.equal(calls.at(-1)[0], 'saved-balance');
  window.dispatchEvent(new window.Event('blur'));
  late.resolve({ amountCny: 45.67, updatedAt: Date.now() });
  await wait(10);
  assert.doesNotMatch(find('.panel').innerHTML, /45\.67/);
  replies['saved-balance'] = { amountCny: 0, updatedAt: Date.now() };
  window.dispatchEvent(new window.Event('focus'));
  open();
  await wait(10);
  assert.equal(find('.link-amount').textContent, '¥0.00');
  replies.privacy = { hidden: true };
  await wait(800);
  assert.doesNotMatch(find('.panel').innerHTML, /¥0\.00/);
  assert.match(find(link).textContent, /查余额 · 充值/);
});

test('Codex sign-in screen can open the fallback, use a saved gateway and explicitly reload the window', async t => {
  const { window, find, click, replies, calls } = await codexMenuFixture(t, { initial: {
    account: { mode: 'signed-out' },
    'thread-info': { status: 'ok', totalThreads: 0 },
    confirm: { status: 'committed', to: 'Provider' },
  } });
  const reload = t.mock.method(window.location, 'reload', () => {});
  assert.equal(window.document.querySelector('#app-shell-sidebar'), null);
  click('.trigger');
  await wait(10);
  assert.equal(find('.trigger').getAttribute('aria-expanded'), 'true');
  assert.equal(find('.error-line').textContent, '');
  assert.equal(find('.badge').getAttribute('data-state'), 'standby');
  assert.equal(find('.row .val').textContent, '官方订阅（未登录）');
  assert.equal(find('.actions button:first-child').textContent, '切换至 Fixture 网关');
  click('.actions button:first-child');
  await wait(10);
  assert.deepEqual(calls.at(-1), ['preview', undefined]);
  replies.account = { mode: 'provider' };
  click('.actions .primary');
  await wait(10);
  assert.ok(calls.some(([action, id]) => action === 'confirm' && id === 'ticket'));
  assert.equal(find('.error-line').textContent, '');
  assert.equal(find('[data-cca-codex-secondary]').textContent, '刷新当前窗口');
  assert.equal(reload.mock.callCount(), 0);
  click('[data-cca-codex-secondary]');
  assert.equal(reload.mock.callCount(), 1);
  window.document.body.insertAdjacentHTML('beforeend', '<div data-conversation-role="user"></div>');
  click('[data-cca-codex-secondary]');
  assert.equal(reload.mock.callCount(), 1, 'a conversation appeared after the switch');
  assert.notEqual(find('[data-cca-codex-secondary]').textContent, '刷新当前窗口');
});

test('A normal signed-in switch never offers a sign-in window reload', async t => {
  const { window, find, click, open, replies } = await codexMenuFixture(t, { initial: {
    'thread-info': { status: 'ok', totalThreads: 0 }, confirm: { status: 'committed', to: 'Provider' },
  } });
  const reload = t.mock.method(window.location, 'reload', () => {});
  open();
  await wait(10);
  click('.actions button:first-child');
  await wait(10);
  replies.account = { mode: 'provider' };
  click('.actions .primary');
  await wait(10);
  assert.equal(find('.badge').getAttribute('data-state'), 'active');
  assert.notEqual(find('[data-cca-codex-secondary]').textContent, '刷新当前窗口');
  assert.equal(reload.mock.callCount(), 0);
});

test('Codex separates unknown routes and disconnections from saved credit, then clears warnings on recovery', async t => {
  const { state, event, handler } = await savedBalanceMainFixture();
  const local = state.local = turnNotificationFixture();
  const provider = {
    wire_api: 'responses', requires_openai_auth: false,
    base_url: 'http://127.0.0.1:45111/v1', experimental_bearer_token: 'synthetic-test-key',
  };
  local.sendAppServerRequest = async () => ({
    config: { model_provider: 'cca_managed', model_providers: { cca_managed: provider } },
  });
  const account = () => handler(event, 'account');
  const { find, listeners, open, replies } = await codexMenuFixture(t, {
    initial: {
      meta: { brandName: 'Fixture', savedBalanceEnabled: true }, account: await account(),
      status: { status: 'unavailable' }, privacy: { hidden: false },
      'saved-balance': { amountCny: 12.34, updatedAt: Date.now() },
    },
    webActions: [['balance', '充值']],
  });
  open();
  await wait(20);
  assert.equal(find('.row .val').textContent, '—');
  assert.equal(find('.badge').textContent, '线路未知');
  assert.match(find('.error-line').textContent, /核对.*网关地址/);
  assert.equal(find('.link-amount').textContent, '¥12.34');
  local.connected = false;
  replies.account = await account();
  listeners.get('cca:codex-account:route-changed')();
  await wait(20);
  assert.equal(find('.row .val').textContent, '—');
  assert.equal(find('.badge').textContent, '线路未知');
  assert.match(find('.error-line').textContent, /线路待核实/);
  assert.doesNotMatch(find('.error-line').textContent, /后端|连接异常/);
  assert.equal(find('.link-amount').textContent, '¥12.34');
  local.connected = true;
  provider.base_url = 'https://api.fixture.test/v1';
  replies.account = await account();
  replies.status = { status: 'ready', from: 'Provider' };
  listeners.get('cca:codex-account:route-changed')();
  await wait(20);
  assert.match(find('.row .val').textContent, /Fixture 网关/);
  assert.equal(find('.error-line').textContent, '');
  assert.equal(find('.link-amount').textContent, '¥12.34');
});

test('A signed-out official account keeps the verified gateway badge across config changes', async t => {
  const { open, find, replies, listeners, calls } = await codexMenuFixture(t, { initial: {
    meta: { brandName: 'Fixture', savedBalanceEnabled: true, routeWatched: true },
    account: { mode: 'signed-out' }, status: { status: 'unconfigured' },
  } });
  open();
  await wait(20);
  for (const [status, badge] of [
    [null, '未配置'], [{ status: 'ready', from: 'Official' }, '未启用'], [{ status: 'unconfigured' }, '未配置'],
  ]) {
    if (status) {
      replies.status = status;
      listeners.get('cca:codex-account:route-changed')();
      await wait(20);
    }
    assert.equal(find('.badge').textContent, badge);
    assert.equal(find('.row .val').textContent, '官方订阅（未登录）');
    assert.equal(find('.error-line').textContent, '');
  }
  assert.equal(calls.filter(([action]) => action === 'status').length, 3);
});

test('An unreadable gateway status never implies an unconfigured gateway, even when signed out', async t => {
  const { find, click, open, replies } = await codexMenuFixture(t, { initial: { account: { mode: 'unavailable' } } });
  open();
  await wait(10);
  assert.match(find('.error-line').textContent, /账户状态暂不可用/);
  replies.account = { mode: 'signed-out' };
  replies.status = { status: 'unavailable' };
  click('.actions .refresh');
  await wait(10);
  assert.match(find('.error-line').textContent, /网关配置待核实/);
  assert.equal(find('.badge').dataset.state, 'unknown');
  assert.equal(find('.row .val').textContent, '官方订阅（未登录）');
  assert.equal(find('.actions button:first-child').style.display, '');
  assert.equal(find('.actions button:first-child').disabled, true);
});

test('Windows menu opens the same Codex panel once and unavailable reads never imply official mode', async t => {
  const { find, click, open, calls, replies } = await codexMenuFixture(t);
  open();
  await wait(10);
  const count = calls.length;
  open();
  assert.equal(calls.length, count);
  assert.equal(find('.trigger').getAttribute('aria-expanded'), 'true');
  replies.account = { mode: 'unavailable' };
  replies.status = { status: 'unavailable' };
  click('.actions button:last-child');
  await wait(220);
  const refresh = find('.actions button:last-child');
  assert.equal(refresh.textContent, '刷新');
  assert.equal(refresh.getAttribute('aria-label'), '刷新失败');
  assert.equal(refresh.dataset.feedback, 'error');
  assert.equal(find('.badge').getAttribute('data-slot'), 'unknown');
  assert.doesNotMatch(find('.trigger').title, /官方订阅|未配置/);
  assert.match(find('.error-line').textContent, /账户状态暂不可用/);
});

test('Codex distinguishes an unreadable route from a missing configuration', async t => {
  const { find, open, click, replies } = await codexMenuFixture(t, { initial: { status: { status: 'unavailable' } } });
  open();
  await wait(10);
  assert.equal(find('.badge').getAttribute('data-state'), 'unknown');
  assert.match(find('.error-line').textContent, /线路状态暂不可用/);
  assert.equal(find('.actions button:first-child').style.display, '');
  assert.equal(find('.actions button:first-child').disabled, true);
  replies.status = { status: 'unconfigured' };
  click('.actions .refresh');
  await wait(10);
  assert.equal(find('.badge').getAttribute('data-state'), 'unconfigured');
  click('.actions button:first-child');
  assert.equal(find('.actions button:first-child').disabled, true);
  assert.equal(find('.error-line').textContent, '');
});

test('Codex can select a saved gateway regardless of its key status', async t => {
  for (const keyStatus of ['missing', 'invalid']) {
    const { find, open, click, replies, calls } = await codexMenuFixture(t, { initial: {
      account: { mode: 'official', keyStatus },
      'thread-info': { status: 'ok', totalThreads: 0 },
      confirm: () => {
        replies.status = { status: 'ready', from: 'Provider' };
        replies.account = { mode: 'provider', keyStatus, hidden: true };
        return { status: 'committed', to: 'Provider' };
      },
    } });
    open();
    await wait(10);
    assert.equal(find('.badge').textContent, '未启用');
    assert.equal(find('.actions button:first-child').disabled, false);
    click('.actions button:first-child');
    await wait(10);
    assert.equal(calls.some(([a]) => a === 'confirm'), false);
    click('.actions .primary');
    await wait(10);
    assert.deepEqual(calls.filter(([a]) => a === 'confirm'), [['confirm', 'ticket']]);
    assert.equal(find('.badge').textContent, '密钥无效');
    assert.equal(find('.actions button:first-child').disabled, false);
  }
});

test('Codex can confirm the return to Official with a missing or invalid gateway key', async t => {
  for (const keyStatus of ['missing', 'invalid']) {
    const { find, open, click, replies, calls } = await codexMenuFixture(t, { initial: {
      status: { status: keyStatus === 'missing' ? 'unconfigured' : 'ready', from: 'Provider' },
      account: { mode: 'provider', keyStatus, hidden: true },
      preview: { status: 'preview', from: 'Provider', to: 'Official', id: 'return' },
      'thread-info': { status: 'ok', totalThreads: 0 },
      confirm: () => {
        replies.account = { mode: 'official' };
        return { status: 'committed', to: 'Official' };
      },
    } });
    open();
    await wait(10);
    assert.equal(find('.badge').textContent, '密钥无效');
    assert.equal(find('.row .val').textContent, 'Fixture 网关（不可用）');
    const back = find('.actions button:first-child');
    assert.equal(back.textContent, '切回官方订阅');
    assert.equal(back.disabled, false);
    click('.actions button:first-child');
    await wait(10);
    assert.equal(find('.actions .primary').style.display, '');
    assert.equal(calls.some(([a]) => a === 'confirm'), false);
    click('.actions .primary');
    await wait(10);
    assert.deepEqual(calls.filter(([a]) => a === 'confirm'), [['confirm', 'return']]);
    assert.equal(find('.row .val').textContent, '官方订阅');
  }
});

test('Codex omits the legacy homepage and keeps all three links when credentials are missing or invalid', async t => {
  const { find, open, click, replies } = await codexMenuFixture(t, {
    initial: {
      status: { status: 'ready', from: 'Provider' },
      account: { mode: 'provider', keyStatus: 'missing', homepageAvailable: true, hidden: true },
      display: { active: false, hidden: true },
    },
    webActions: [['homepage', '首页'], ['balance', '充值'], ['usage', '使用记录对账'], ['keys', 'API 密钥与分组']],
  });
  open();
  await wait(10);
  const homepage = '[data-cca-codex-action="homepage"]';
  assert.equal(find(homepage), null);
  assert.ok(find('[data-cca-codex-action="balance"]'));
  assert.equal(find('.row .val').textContent, 'Fixture 网关（不可用）');
  replies.account = { ...replies.account, keyStatus: 'invalid' };
  replies.display = { active: true, hidden: true };
  click('.actions .refresh');
  await wait(10);
  assert.equal(find('.row .val').textContent, 'Fixture 网关（不可用）');
  assert.equal(find('.badge').textContent, '密钥无效');
  assert.equal(find('.actions button:first-child').disabled, false);
  assert.equal(find(homepage), null);
  assert.ok(find('[data-cca-codex-action="usage"]'));
  assert.ok(find('[data-cca-codex-action="keys"]'));
  assert.equal(find('.panel').style.height, '233px');
  assert.equal(find('.error-line').textContent, '');
});

test('Codex clears a failed web link on retry and ignores older failures', async t => {
  const { find, open, click, replies, calls } = await codexMenuFixture(t, {
    webActions: [['balance', '充值'], ['usage', '使用记录']],
  });
  open();
  await wait(10);
  const link = '[data-cca-codex-action="balance"]';
  replies['open-link'] = false;
  click(link);
  await wait(10);
  assert.match(find('.error-line').textContent, /网页入口/);
  const late = Promise.withResolvers();
  replies['open-link'] = late.promise;
  click('[data-cca-codex-action="usage"]');
  replies['open-link'] = true;
  click(link);
  await wait(10);
  assert.equal(find('.error-line').textContent, '');
  late.resolve(false);
  await wait(10);
  assert.equal(find('.error-line').textContent, '');
  assert.equal(calls.filter(([action]) => action === 'open-link').length, 3);
});

test('Codex cancels delayed previews after dismissing or blurring the panel', async t => {
  const { window, find, click, open, close, calls, replies } = await codexMenuFixture(t);
  const preview = replies.preview;
  for (const dismiss of [close, () => window.dispatchEvent(new window.Event('blur'))]) {
    open();
    await wait(10);
    const deferred = Promise.withResolvers();
    replies.preview = deferred.promise;
    click('.actions button:first-child');
    assert.equal(find('.actions button:first-child').getAttribute('aria-busy'), 'false');
    assert.equal(find('.row .muted').textContent, '当前线路');
    dismiss();
    deferred.resolve(preview);
    await wait(10);
    assert.deepEqual(calls.at(-1), ['cancel', 'ticket']);
    assert.equal(find('.actions .primary').style.display, 'none');
    assert.doesNotMatch(find('.note-line').textContent, /api\.fixture\.test/);
  }
});

test('Codex ignores dismissed preview errors but reports a current conflict', async t => {
  const { find, open, close, click, replies } = await codexMenuFixture(t);
  for (const rejection of [false, true]) {
    open();
    await wait(10);
    const late = Promise.withResolvers();
    replies.preview = late.promise;
    click('.actions button:first-child');
    close();
    open();
    if (rejection) late.reject(new Error('disconnected'));
    else late.resolve({ status: 'stale' });
    await wait(10);
    assert.equal(find('.error-line').textContent, '');
    close();
  }
  open();
  await wait(10);
  replies.preview = { status: 'stale' };
  click('.actions button:first-child');
  await wait(10);
  assert.match(find('.error-line').textContent, /配置已变化/);
});

test('Codex keeps a live reconnect check through a ready disk status until explicit recovery', async t => {
  const { find, open, close, click, replies, calls } = await codexMenuFixture(t);
  open();
  await wait(10);
  replies['confirm-sync'] = { status: 'reconnect' };
  click('.actions button:first-child');
  await wait(10);
  click('.actions .primary');
  await wait(10);
  const recover = '.actions button:nth-last-child(2)';
  assert.equal(find(recover).textContent, '核对结果');
  assert.equal(find(recover).style.display, '');
  close();
  replies.account = { mode: 'provider', keyStatus: 'unknown' };
  replies.status = { status: 'ready', from: 'Provider' };
  open();
  await wait(10);
  assert.match(find('.note-line').textContent, /重连后核对/);
  assert.equal(find('.badge').textContent, '线路未知');
  assert.equal(find('.row .val').textContent, '—');
  assert.equal(find('button.feedback'), null);
  assert.equal(find(recover).style.display, '');
  assert.equal(calls.some(([name]) => name === 'recover'), false);
  replies.recover = { status: 'recovered', to: 'Provider' };
  click(recover);
  await wait(10);
  assert.deepEqual(calls.filter(([name]) => name === 'recover'), [['recover', undefined]]);
  assert.equal(find(recover).style.display, 'none');
  assert.match(find('.note-line').textContent, /已切换至Fixture 网关/);
});

test('Codex cancels an issued preview exactly once on close or blur', async t => {
  const { window, open, close, click, replies, calls } = await codexMenuFixture(t);
  for (const reason of ['close', 'blur']) {
    open();
    await wait(10);
    replies.preview = { ...replies.preview, id: reason };
    click('.actions button:first-child');
    await wait(10);
    if (reason === 'blur') window.dispatchEvent(new window.Event('blur'));
    close();
  }
  assert.deepEqual(calls.filter(([action]) => action === 'cancel'), [['cancel', 'close'], ['cancel', 'blur']]);
  assert.equal(calls.some(([action]) => action.startsWith('confirm')), false);
});

test('Codex separates a blocked migration from a verified pending route after a successful switch', async t => {
  const { find, open, click, replies, calls } = await codexMenuFixture(t);
  open();
  await wait(10);
  click('.actions button:first-child');
  await wait(10);
  replies.account = { mode: 'provider', keyStatus: 'valid', hidden: true };
  replies['thread-info'] = { status: 'ok', canSyncLive: true, totalThreads: 1, mismatchedThreads: 1 };
  replies['confirm-sync'] = { status: 'committed', to: 'Provider', syncStatus: 'pending' };
  click('.actions .primary');
  await wait(10);
  const recover = '.actions button:nth-last-child(2)';
  const blocked = find('.error-line').textContent;
  assert.match(blocked, /旧会话尚未迁移.*待处理.*刷新.*工作台/);
  assert.doesNotMatch(blocked, /核对结果/);
  assert.match(find('.note-line').textContent, /已切换至Fixture 网关/);
  assert.equal(find(recover).style.display, 'none');

  assert.equal(find('.conversation-toggle'), null);
  replies['sync-history'] = { status: 'pending' };
  replies.preview = { status: 'preview', id: 'second', from: 'Provider', to: 'Official' };
  click('.actions button:first-child');
  await wait(10);
  click('.conversation-toggle');
  assert.match(find('[data-cca-codex-secondary]').textContent, /迁移全部旧会话到Fixture 网关/);
  click('[data-cca-codex-secondary]');
  await wait(10);
  assert.equal(calls.at(-1)[0], 'sync-history');
  assert.equal(find('.error-line').textContent, blocked);
  assert.equal(find(recover).style.display, 'none');

  replies.status = { status: 'pending' };
  click('.actions .refresh');
  await wait(10);
  assert.match(find('.note-line').textContent, /切换结果待核对/);
  assert.equal(find(recover).style.display, '');
  assert.equal(find('.error-line').textContent, '');
  assert.equal(calls.some(([action]) => action === 'recover' || action === 'fork'), false);
});

test('Codex shows the preview destination during both commits and submits the ticket only once', async t => {
  for (const migrate of [true, false]) {
    const from = migrate ? 'Official' : 'Provider';
    const to = migrate ? 'Provider' : 'Official';
    const target = migrate ? 'Fixture 网关' : '官方订阅';
    const ticket = 'ticket-' + to;
    const action = migrate ? 'confirm-sync' : 'confirm';
    const request = Promise.withResolvers();
    const { find, click, open, close, calls } = await codexMenuFixture(t, { initial: {
      account: { mode: from.toLowerCase() },
      status: { status: 'ready', from },
      preview: { status: 'preview', from, to, id: ticket },
      [action]: request.promise,
    } });
    const button = find('.actions button:first-child');
    open();
    await wait(10);
    click('.actions button:first-child');
    await wait(10);
    assert.equal(button.getAttribute('aria-busy'), 'false');
    assert.match(find('.note-line').textContent, /迁移旧会话会重启后端/);
    click(migrate ? '.actions .primary' : '[data-cca-codex-confirm-secondary]');
    assert.equal(button.style.display, '');
    assert.equal(button.disabled, true);
    assert.equal(button.classList.contains('switching'), true);
    assert.equal(button.getAttribute('aria-busy'), 'true');
    assert.ok(button.getAttribute('aria-label').includes(target));
    assert.equal(find('.row .muted').textContent, '目标线路');
    assert.equal(find('.row .val').textContent, target);
    assert.equal(find('.badge').getAttribute('data-slot'), from.toLowerCase());
    assert.equal(find('.actions .primary').style.display, 'none');
    assert.equal(find('.note-line').textContent, '');
    click('.actions button:first-child');
    click('.actions .primary');
    click('[data-cca-codex-confirm-secondary]');
    close();
    open();
    assert.equal(button.getAttribute('aria-busy'), 'true');
    assert.deepEqual(calls.filter(([name]) => ['preview', 'confirm', 'confirm-sync', 'cancel'].includes(name)),
      [['preview', undefined], [action, ticket]]);
    if (migrate) request.resolve({ status: 'committed-synced', to });
    else request.reject(new Error('IPC failed'));
    await wait(10);
    assert.equal(button.getAttribute('aria-busy'), 'false');
    assert.equal(button.disabled, migrate);
    assert.equal(find('.row .muted').textContent, '当前线路');
    assert.equal(find('.row .val').textContent, migrate ? '—' : 'Fixture 网关（未验证）');
    if (migrate) assert.match(find('.note-line').textContent, /已切换至.*迁移全部旧会话/);
    else assert.match(find('.error-line').textContent, /线路切换暂不可用/);
  }
});

test('Codex communicates a committed route and a failed history migration independently', async t => {
  const { find, click, open, replies } = await codexMenuFixture(t);
  open();
  await wait(10);
  click('.actions button:first-child');
  await wait(10);
  replies.account = { mode: 'provider', keyStatus: 'valid', hidden: true };
  click('.actions .primary');
  await wait(10);
  assert.match(find('.note-line').textContent, /已切换至Fixture 网关/);
  assert.match(find('.error-line').textContent, /旧会话库.*占用/);
  assert.equal(find('.badge').getAttribute('data-slot'), 'provider');
});

test('Codex offers migration only in the switch preview and can leave old conversations untouched', async t => {
  const { window, find, click, open, replies, calls } = await codexMenuFixture(t);
  window.location.hash = '#/local/abcd1234';
  replies['thread-info'] = { status: 'ok', canSyncLive: true, threadActive: true, threadSlot: 'Official' };
  open();
  await wait(10);
  const primary = find('.actions .primary');
  const secondary = find('[data-cca-codex-confirm-secondary]');
  assert.equal(primary.style.display, 'none');
  assert.equal(secondary.style.display, 'none');
  click('.actions button:first-child');
  await wait(10);
  assert.equal(primary.textContent, '切换并迁移旧会话（约 2 秒）');
  assert.equal(secondary.style.display, '');
  assert.equal(secondary.textContent, '仅切换线路');
  assert.match(secondary.title, /免重启.*旧会话保持原线路/);
  assert.match(find('.note-line').textContent, /重启后端，中断当前回复.*仅切换线路.*免重启/);
  replies.confirm = { status: 'committed', to: 'Provider' };
  replies.account = { mode: 'provider', keyStatus: 'valid', hidden: true };
  replies['thread-info'].mismatchedThreads = 1;
  click('[data-cca-codex-confirm-secondary]');
  await wait(10);
  assert.deepEqual(calls.filter(([action]) => action.startsWith('confirm')), [['confirm', 'ticket']]);
  assert.equal(secondary.style.display, 'none');
  assert.doesNotMatch(find('.note-line').textContent, /旧会话|对话详情/);
  assert.equal(find('.conversation-toggle'), null);
  assert.equal(calls.filter(([action]) => action === 'thread-info').length, 1);
  replies.preview = { status: 'preview', id: 'second', from: 'Provider', to: 'Official' };
  click('.actions button:first-child');
  await wait(10);
  assert.equal(find('.conversation-toggle').getAttribute('aria-expanded'), 'false');
  assert.equal(find('.sub-actions').style.display, 'none');
  click('.conversation-toggle');
  assert.equal(find('.sub-actions').style.display, 'flex');
  assert.match(find('[data-cca-codex-secondary]').textContent, /迁移全部旧会话到Fixture 网关/);
  assert.match(find('[data-cca-codex-tertiary]').textContent, /分支当前对话.*免重启/);
  assert.equal(calls.some(([action]) => ['sync-history', 'fork'].includes(action)), false);
  click('[data-cca-codex-tertiary]');
  await wait(10);
  assert.deepEqual(calls.slice(-2), [['cancel', 'second'], ['fork', undefined]]);
  assert.equal(find('.conversation-toggle'), null);
});

test('Codex does not ask to restart an empty history', async t => {
  const { find, click, open, replies, calls } = await codexMenuFixture(t);
  replies['thread-info'] = { status: 'ok', canSyncLive: true, totalThreads: 0, mismatchedThreads: 0 };
  open();
  await wait(10);
  click('.actions button:first-child');
  await wait(10);
  assert.equal(find('.choice-title').textContent, '确认切换线路？');
  assert.equal(find('[data-cca-codex-confirm-secondary]').style.display, 'none');
  click('.actions .primary');
  assert.deepEqual(calls.at(-1), ['confirm', 'ticket']);
});

test('Codex does not offer a restart if migration capability is unknown', async t => {
  const { find, click, open, replies, calls } = await codexMenuFixture(t);
  replies['thread-info'] = { status: 'unavailable' };
  open();
  await wait(10);
  click('.actions button:first-child');
  await wait(10);
  assert.match(find('.note-line').textContent, /仅切换新会话/);
  assert.equal(find('.actions .primary').textContent, '确认切换');
  assert.equal(find('[data-cca-codex-confirm-secondary]').style.display, 'none');
  click('.actions .primary');
  assert.deepEqual(calls.at(-1), ['confirm', 'ticket']);
});

test('Codex popover keeps a fresh balance on open without a duplicate request and clears on blur', async t => {
  const { Window } = await import('happy-dom');
  const window = new Window({ url: 'app://-/index.html', width: 1200, height: 720 });
  const { document } = window;
  t.after(() => window.happyDOM.close());
  document.documentElement.dataset.codexWindowType = 'electron';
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
  runPortalPreload(preload, sandbox);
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

test('Codex adds max only to the unset native gateway default and respects opt-outs across restarts', async()=>{
  const key='enabled-reasoning-efforts';
  const defaults=Object.freeze(['low','medium','high','xhigh','ultra','persistent']);
  const config={model:'claude-opus-5-6',model_provider:'cca_managed',model_reasoning_effort:'medium',
    model_providers:{cca_managed:{base_url:'https://models.example.test/v1',wire_api:'responses',
      requires_openai_auth:false,experimental_bearer_token:'test-native-effort'}}};
  const original=structuredClone(config);
  async function boot(desktopConfig,levels) {
    const updates=[];
    const settings={configClient:{config},desktopConfig,
      get:name=>desktopConfig[name],getEffective(name){return this.get(name)??defaults;},
      notifyChangeListeners(name){updates.push([name,this.getEffective(name)]);},
      setAndPersist(){assert.fail('native user settings must not be written');}};
    const local={getConnectionState:()=> 'connected',sendAppServerRequest:async()=>({config}),
      sendInternalRequest:async()=>({result:{data:[]}})};
    await savedBalanceMainFixture(null,null,{local,settings,request:async()=>Response.json({data:[
      {id:config.model,reasoning_efforts:levels}]})});
    const list=()=>local.sendInternalRequest({method:'model/list',params:{}});
    assert.equal(settings.getEffective(key),desktopConfig[key]??defaults);
    await list();
    return {settings,list,updates};
  }
  const prefs={};
  const {settings,list,updates}=await boot(prefs);
  assert.deepEqual([...settings.getEffective(key)],[...defaults,'max']);
  assert.deepEqual(prefs,{});
  assert.equal(settings.getEffective('other'),defaults);
  await list();
  assert.equal(updates.length,1);
  assert.deepEqual([...updates[0][1]],[...defaults,'max']);
  assert.deepEqual(config,original);
  config.model_provider='openai';
  assert.equal(settings.getEffective(key),defaults);
  await list();
  config.model_provider='cca_managed';
  assert.equal(settings.getEffective(key),defaults);
  await list();
  for (const preset of [[],['low','high'],[...defaults],['medium','max']]) {
    prefs[key]=Object.freeze(preset);
    assert.equal(settings.getEffective(key),preset);
    const restarted=await boot(prefs);
    assert.equal(restarted.settings.getEffective(key),preset);
  }
  for(const levels of [[],['low','medium','high']]) {
    const limited=await boot({},levels);
    assert.equal(limited.settings.getEffective(key),defaults);
  }
});

test('Codex queued model lists expire before delivery on route or privacy changes', async()=>{
  const request={method:'model/list',id:117,params:{}};
  const native={id:117,result:{data:[],nextCursor:null}};
  let pending,changed,epoch=1,reads=0,onRead;
  const home=path.resolve('fixture-codex-home');
  const files={
    lstatSync(file){
      const name=path.basename(file);
      if(name==='privacy-display.guard' || !['config.toml','auth.json','privacy-mode.json'].includes(name))
        throw Object.assign(new Error('missing'),{code:'ENOENT'});
      return {isFile:()=>true,ino:1,size:5,mtimeNs:name===changed?epoch:1};
    },
    existsSync:()=>false,
  };
  const config={model:'gpt-5',model_provider:'cca_managed',model_providers:{cca_managed:{
    base_url:'https://models.example.test/v1',wire_api:'responses',requires_openai_auth:false,
    experimental_bearer_token:'fixture-queue',
  }}};
  const local={
    getConnectionState:()=> 'connected',
    sendAppServerRequest:async()=>{
      onRead?.(++reads);
      return {config:structuredClone(config)};
    },
    sendInternalRequest:async()=>native,routeIncomingMessage:msg=>msg,
    clientRequestQueue:{
      enqueueDestination(dest,req,prewarm,schedule,options){pending={request:req,method:req.method,...options};},
      get:()=>pending,
    },
  };
  const {state,handler,event}=await savedBalanceMainFixture(home,files,{local,request:async()=>Response.json({data:[{id:'gpt-5'}]})});
  const enqueue=async()=>{
    local.clientRequestQueue.enqueueDestination({},{...request},false,{}, {});
    await pending.dispatchBarrier;
  };
  await enqueue();
  assert.equal(local.routeIncomingMessage(native).result.data[0].model,'gpt-5');
  changed='config.toml';
  onRead=n=>{if(n===1)epoch++;};
  await enqueue();
  assert.equal(reads,4);
  assert.equal(local.routeIncomingMessage(native).result.data[0].model,'gpt-5');
  reads=0;
  onRead=n=>{if(n===1 || n===3)epoch++;};
  await enqueue();
  assert.equal(reads,6,'two startup writes followed by a stable read');
  assert.equal(local.routeIncomingMessage(native).result.data[0].model,'gpt-5');
  reads=0;
  onRead=()=>epoch++;
  await enqueue();
  assert.equal(reads,6,'cap churn at three validated reads');
  assert.equal(local.routeIncomingMessage(native),native);
  for (const file of ['auth.json','privacy-mode.json']){
    changed=file;
    reads=0;
    await enqueue();
    assert.equal(reads,2);
    assert.equal(local.routeIncomingMessage(native),native);
  }
  changed='config.toml';
  reads=0;
  onRead=n=>{
    if (n===2) epoch++;
    if (n===3) config.model_provider='openai';
  };
  await enqueue();
  assert.equal(local.routeIncomingMessage(native),native,'never reuse rows for a new provider');
  onRead=undefined;
  config.model_provider='cca_managed';
  for (const file of ['config.toml','auth.json','privacy-mode.json']){
    changed=file;
    await enqueue();
    epoch++;
    assert.equal(local.routeIncomingMessage(native),native,file);
  }
  await enqueue();
  state.hidden=true;
  await handler(event,'privacy');
  assert.equal(local.routeIncomingMessage(native),native,'privacy epoch');
});

test('Codex delegation follows the launcher CLI, including legacy layouts and explicit overrides',async t=>{
  const dir=await fs.mkdtemp(path.join(os.tmpdir(),'cca-cli-identity-'));
  t.after(()=>fs.rm(dir,{recursive:true,force:true}));
  const root=path.join(dir,'resources'), bin=path.join(root,'bin'), custom=path.join(dir,'custom');
  for (const p of [bin,custom]) await fs.mkdir(p,{recursive:true});
  const cli=dir=>path.join(dir,'codex.exe');
  const write=async(dir,identity)=>fs.writeFile(cli(dir),JSON.stringify({models:[{
    slug:'gpt-6-sol',base_instructions:identity,multi_agent_version:'v2',supported_reasoning_levels:[],
  }]},null,2));
  const src=await fs.readFile(path.resolve(__dirname,'../crates/adapters/codex/src/account_portal/delegation.cjs'),'utf8');
  const row={id:'gpt-6-sol',key:'synthetic',efforts:[]};
  const open=override=>{
    const context={require,fs,path,Buffer,process:{resourcesPath:root,platform:'win32',env:{CODEX_CLI_PATH:override}},
      codexHome:()=>dir,__ccaShared:{modelDisplayName:id=>id}};
    const api=vm.runInNewContext(src+'\n;createCodexDelegation()',context);
    return async(project = item => item.base_instructions)=>{
      const scope=await api.plan({routes:new Map([[row.id,row]])},row);
      if (!scope.config.model_catalog_json) {
        assert.equal(scope.config['agents.enabled'],false);
        return 'paused';
      }
      return project(JSON.parse(await fs.readFile(scope.config.model_catalog_json,'utf8')).models[0]);
    };
  };
  await write(bin,'legacy');
  assert.equal(await open()(),'legacy');
  await write(root,'current');
  await write(custom,'override');
  assert.equal(await open()(),'current');
  assert.equal(await open(cli(bin))(),'legacy');
  const configured=open(cli(custom));
  assert.equal(await configured(),'override');
  assert.equal(await open('codex.exe')(),'paused');
  assert.equal(await open(path.join(dir,'missing.exe'))(),'paused');
  await fs.rename(cli(custom),path.join(custom,'old.exe'));
  await write(custom,'replaced');
  assert.equal(await configured(),'paused');
  assert.equal(await open(cli(custom))(),'replaced');
  const model = (slug,base_instructions,multi_agent_version='v2') => ({
    slug,base_instructions,multi_agent_version,supported_reasoning_levels:[],
  });
  const template = async (models, project) => {
    await fs.writeFile(cli(custom),JSON.stringify({models},null,2));
    return open(cli(custom))(project);
  };
  const previousId = row.id;
  row.id='gateway-model';
  const candidates=[model('v1','ignored','v1'),model('blank','  '),model('wrong-type',{}),model('next','fallback')];
  assert.equal(await template(candidates),'fallback');
  assert.equal(await template([...candidates,model('gpt-6-sol','preferred')]),'preferred');
  assert.equal(await template(candidates.slice(0,3)),'paused');
  const nested = (slug, text) => ({
    ...model(slug), model_messages: { instructions_template: text, tools: { enabled: true } },
  });
  const last = nested("fallback-v2", "fixture");
  const invalid = [nested("blank-v2", "  "), nested("malformed", {})];
  assert.equal(await template(invalid), "paused");
  assert.equal(await template([last, ...candidates]), "fallback");
  for (const [models, expected] of [
    [[...invalid, last], last],
    [[last, ...candidates, nested("gpt-6-sol", "first")], nested("gpt-6-sol", "first")],
  ]) {
    const projected = await template(models, item => item);
    assert.notEqual(projected, "paused");
    assert.equal(projected.slug, row.id);
    assert.equal(projected.multi_agent_version, "v2");
    assert.deepEqual(projected.model_messages, expected.model_messages);
  }
  row.id = previousId;
  await fs.writeFile(cli(custom),'not a catalog');
  assert.equal(await open(cli(custom))(),'paused');
});

test('Codex delegation rejects later routing tables after harmless role sections',async()=>{
  const src=await fs.readFile(path.resolve(__dirname,'../crates/adapters/codex/src/account_portal/delegation.cjs'),'utf8');
  const read=vm.runInNewContext(src+'\n;readCodexRole',{});
  assert.equal(read('model="gpt-6-sol"\n[tools]\nallow=true').model,'gpt-6-sol');
  for (const key of ["features","profiles","model_providers"]) {
    assert.throws(()=>read(key+' = { multi_agent = false }'));
    assert.throws(()=>read('"'+key+'" = {}'));
  }
  for (const name of ['agents.child','model_providers.alt','profiles.work','features']) {
    assert.throws(()=>read('model="gpt-6-sol"\n[tools]\nallow=true\n['+name+']\nmodel="other"'));
  }
});
