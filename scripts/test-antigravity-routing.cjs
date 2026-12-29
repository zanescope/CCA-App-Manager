'use strict';
const { test }=require('node:test');
const assert=require('node:assert/strict');
const { loadPortalMainSource }=require('./portal-main-fixture.cjs');
const { EventEmitter, once }=require('node:events');
const { Readable, PassThrough }=require('node:stream');
const { gzipSync }=require('node:zlib');
const fs=require('node:fs');
const path=require('node:path');
const os=require('node:os');
const { routingPlan, localBridge, mount }=require('../crates/adapters/antigravity/src/portal/model-gateway.cjs');

const source=loadPortalMainSource('../crates/adapters/antigravity/src/portal/main.cjs');
const {nativeRows,agModels,effortBudgets}=new Function('require','module',source+';return {nativeRows,agModels,effortBudgets};')(require,{});
const ids=['gpt-6.3-astra','gemini-4-hydrogen','claude-opus-5-5'];
const tiers=['low','medium','high'];
const helpers=require('../crates/adapters/shared/portal-main-helpers.cjs');
function catalog(rows) {
  const models=agModels(rows.map(r=>({efforts:[],...r})),'openai');
  return {plan:routingPlan(models,nativeRows,effortBudgets),current:new Map(models.map(r=>[r.id,r]))};
}

for (const single of [false,true]) {
  test('AGY base IDs, native tiers and request-local routing, '+(single?'shared':'split'),async()=>{
    const {plan,current}=catalog(ids.map((id,i)=>({id,index:single?0:i})));
    assert.equal(plan.native.length,9);
    assert.equal(new Set(plan.native.map(r=>r.id)).size,9);
    const items=plan.native.map(row=>{
      const model=row.sourceId;
      assert.ok(ids.includes(model));
      assert.ok(tiers.includes(row.level));
      assert.equal(row.id,model+'-'+row.level);
      // AGY itself strips the Gemini variant, and retains GPT/Claude suffixes.
      const body=Object.freeze({model:model===ids[1]?model:row.id,reasoning_effort:row.level,
        stream:true,messages:[{role:'user',content:'fixture'}],tools:[],max_tokens:512});
      return {body,model,index:single?0:ids.indexOf(model)};
    });
    const sent=await Promise.all(Array.from({length:180},async(_,i)=>{
      const req=items[i%items.length];
      await new Promise(resolve=>setTimeout(resolve,i%5));
      const result=plan.map(req.body,current);
      assert.deepEqual(result.body,{...req.body,model:req.model});
      assert.equal(result.index,req.index);
      return result;
    }));
    assert.equal(sent.length,180);
    assert.equal(plan.map({model:ids[0]+'-high'},current).body.reasoning_effort,'high');
  });
}

test('AGY fits a full 26-model catalog without truncating base IDs, tiers or a late default',()=>{
  const names=['gemini-4-neon','gemini-4-carbon','gemini-4-helium','gemini-4-hydrogen',
    ...['fable-5','fable-5-1','fable-5-2','haiku-4-5','haiku-5-5','opus-4-6','opus-4-7',
      'opus-4-8','opus-5','opus-5-5','opus-5-6','sonnet-4-6','sonnet-5','sonnet-5-5',
      'sonnet-5-6'].map(name=>'claude-'+name),
    ...['5.6-sol','6-astra','6-sol','6.1-sol','6.2-astra','6.2-sol','6.3-astra'].map(name=>'gpt-'+name)];
  for (const one of [false,true]) {
    const rows=helpers.orderedModels(agModels(names.map(id=>({id,efforts:[],
      index:one?0:id.startsWith('claude')?2:id.startsWith('gemini')?1:0})),'openai'),'antigravity');
    const current=new Map(rows.map(r=>[r.id,r]));
    const plan=routingPlan(rows,nativeRows,effortBudgets,'gpt-6-sol');
    assert.equal(plan.omitted,0);
    assert.equal(plan.native.length,38);
    assert.deepEqual([...new Set(plan.native.map(r=>r.sourceId))],rows.map(r=>r.id));
    const slots=plan.native.filter(r=>!r.variants);
    assert.equal(slots.length,32);
    for (const id of names) {
      const parts=plan.native.filter(r=>r.sourceId===id);
      if (parts.length>1 || ['gpt-6-sol','gpt-6.3-astra','claude-fable-5-2',
        'gemini-4-carbon','gemini-4-hydrogen'].includes(id))
        assert.deepEqual(parts.map(r=>r.level),['medium','low','high']);
      for (const p of parts) {
        const request={model:p.variants?id:p.id,reasoning_effort:p.level};
        const mapped=plan.map(request,current);
        assert.equal(mapped.body.model,id);
        assert.equal(mapped.body.reasoning_effort,p.level);
        assert.equal(mapped.index,current.get(id).index);
      }
    }
  }
});

test('AGY reserves offline literal IDs without rejecting authorized literal models',()=>{
  const base='gpt-6-sol', literal=base+'-high';
  const original={id:base,index:1,key:'fixture-B',efforts:[]};
  const reserved=new Set([literal]);
  const request={model:literal};
  const current=new Map([[base,original]]);
  const hot=routingPlan([original],nativeRows,effortBudgets,base);
  assert.throws(()=>hot.map(request,current,reserved),/unavailable/);
  const cold=routingPlan([original],nativeRows,effortBudgets,base,true,reserved);
  assert.deepEqual(cold.native.map(r=>r.id),[base]);
  assert.throws(()=>cold.map(request,current),/unavailable/);
  const real={id:literal,index:0,key:'fixture-primary',efforts:[]};
  const rows=[real,original];
  const explicit=routingPlan(rows,nativeRows,effortBudgets,base,true,reserved);
  assert.deepEqual(explicit.map(request,new Map(rows.map(r=>[r.id,r])),reserved),{body:request,index:0});
});

test('AGY pauses published aliases while ownership evidence is missing, keeping real model IDs usable',()=>{
  const base='gpt-6-sol',literal='claude-opus-5-high';
  const rows=[base,literal].map(id=>({id,index:0,key:'fixture-primary',efforts:[]}));
  const current=new Map(rows.map(row=>[row.id,row]));
  const plan=routingPlan(rows,nativeRows,effortBudgets,base);
  const alias={model:base+'-high'};
  assert.ok(plan.hasAliases);
  assert.throws(()=>plan.map(alias,current,new Set(),true),/unavailable/);
  for (const model of [base,literal]) {
    const body={model};
    assert.deepEqual(plan.map(body,current,new Set(),true),{body,index:0});
  }
  assert.deepEqual(plan.map(alias,current,new Set(),false),{body:{model:base,reasoning_effort:'high'},index:0});
});

test('AGY honors explicitly empty and unrecognized effort sets at launch and after refresh',async()=>{
  for(const declared of [[],['unknown']]) {
    const names=['gpt-6-sol','claude-opus-5-5','gemini-4-hydrogen','gemini-4-carbon'];
    const rows=await helpers.fetchModelRows(async()=>Response.json({data:
      names.map(id=>({id,reasoning_efforts:declared}))}),'fixture-key','openai');
    assert.ok(rows.every(r=>r.declaredEfforts && !r.efforts.length));
    const current=agModels(rows.map(r=>({...r,index:0})),'openai');
    const launch=routingPlan(current,nativeRows,effortBudgets,names[0]);
    assert.deepEqual(launch.native.map(r=>r.id),names);
    const live=new Map(current.map(r=>[r.id,r]));
    const old=catalog(names.map(id=>({id,index:0}))).plan;
    for (const model of names) {
      const bare={model};
      assert.equal(launch.map(bare,live).body,bare);
      assert.throws(()=>old.map({model,reasoning_effort:'high'},live),/unsupported|unavailable/);
      if (!model.startsWith('gemini-'))
        assert.throws(()=>old.map({model:model+'-high'},live),/unsupported|unavailable/);
    }
    assert.deepEqual(nativeRows(agModels(current.filter(r=>r.id.startsWith('gemini-')),'genai')).map(r=>r.id),names.slice(2));
    const literal=['gpt-6-sol-low','gpt-6-sol-high'].map(id=>({id,efforts:[],declaredEfforts:true,index:0}));
    assert.ok(nativeRows(literal).every(r=>!r.level && !r.budget));
  }
});

for(const mode of ['aliases','empty-efforts','no-bridge'])
test('AGY saved primary can hot switch without a writable managed menu, without creating aliases or replacing a user list: '+mode,async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'cca-ag-single-launch-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const gatewayUrl='https://models.example.test/v1',model='gpt-6-sol',primary='fixture-only';
  const routeStatePath=path.join(dir,'route.json'),userConfigPath=path.join(dir,'config.json');
  const hostUrl='http://127.0.0.1:56381';
  const server=Object.assign(new EventEmitter(),{listening:true,address:()=>({address:'127.0.0.1',port:56381})});
  const original=()=>assert.fail('unexpected host request');
  server.on('request',original);
  const {createRuntime}=new Function('require','module',source+';return module.exports;')(require,{});
  const profile={gateway:{url:gatewayUrl,enabled:false},models:{defaultModelId:model}};
  for(const scenario of ['missing','plugins','custom','source','conflict','foreign-key']) {
    const custom=scenario==='custom' || scenario==='source';
    const saved=scenario==='missing' ? null : scenario==='plugins' ? {plugins:{mine:true}} :
      scenario==='source' ? {...profile,models:{defaultModelId:model,listSource:'user-source'}} :
      custom ? {...profile,models:{defaultModelId:'user-model',list:[{modelId:'user-model'}]}} :
      {...profile,gateway:scenario==='conflict' ? {enabled:true,url:'https://foreign.example.test/v1'} :
        {...profile.gateway,apiKey:'foreign-key'}};
    const state={slot:'official',gatewayUrl,wireProtocol:'openai',models:[model],generation:'1',secretRef:'fixture'};
    fs.writeFileSync(routeStatePath,JSON.stringify(state));
    if(saved)fs.writeFileSync(userConfigPath,JSON.stringify(saved));
    const env={};
    const app=createRuntime({
      electron:{app:{getPath:()=>dir}},getHostServer:()=>mode==='no-bridge'?undefined:server,
      config:{allowRouteSwitch:true,routeStatePath,userConfigPath,modelEndpoint:gatewayUrl+'/models'},
      isPrivacyHidden:()=>false,readCredential:()=>primary,
      fetchModels:async()=>Response.json({data:[{id:model,...(mode==='empty-efforts' && {reasoning_efforts:[]})},
        ...(mode==='no-bridge'?[{id:'claude-opus-5'}]:[])]}),
      languageServer:{ccaRestartForRoute:async()=>{
        const finish=await app.prepareModels(hostUrl);
        app.applyLsEnv(env);
        await finish?.({process:{}});
      }},
      gatewayRequest:()=>assert.fail('no proxy may be installed'),
    });
    assert.equal((await app.switchRoute('provider')).ok,true);
    if(scenario==='conflict' || scenario==='foreign-key') {
      assert.equal(env.AGY_LLM_GATEWAY_API_KEY,'blocked');
      assert.equal(env.AGY_LLM_GATEWAY_URL,'http://127.0.0.1:0');
    } else {
      assert.equal(env.AGY_LLM_GATEWAY_API_KEY,primary,scenario);
      assert.equal(env.AGY_LLM_GATEWAY_URL,gatewayUrl);
      const expected=mode==='no-bridge'?model+',claude-opus-5':model;
      assert.equal(env.AGY_LLM_GATEWAY_MODELS,custom?undefined:expected);
    }
    assert.deepEqual(server.listeners('request'),[original]);
    assert.equal(fs.existsSync(path.join(dir,'cca-ag-startup-models.json')),false);
    if (saved) assert.equal(fs.readFileSync(userConfigPath,'utf8'),JSON.stringify(saved));
    else assert.equal(fs.existsSync(userConfigPath),false);
  }
});

for (const history of ['known','missing'])
test('AGY legacy group ownership without a menu blocks stale literal alias reassignment on a partial launch: '+history,async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'cca-ag-legacy-owner-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const gatewayUrl='https://models.example.test/v1',base='gpt-6-sol',literal=base+'-high';
  const primary='fixture-primary',secondary='fixture-secondary';
  const owner=require('node:crypto').createHash('sha256').update(JSON.stringify(['antigravity','openai',gatewayUrl,primary])).digest('hex');
  const known=history==='known';
  const old={owner,keys:[secondary],preferred:base,...(known && {known:[[literal],[base]]})};
  fs.writeFileSync(path.join(dir,'cca-model-groups.bin'),JSON.stringify({schema:1,owners:{[owner]:old}}));
  const routeStatePath=path.join(dir,'route.json'),userConfigPath=path.join(dir,'config.json');
  const state={slot:'provider',gatewayUrl,wireProtocol:'openai',models:[literal],generation:'1',secretRef:'fixture'};
  fs.writeFileSync(routeStatePath,JSON.stringify(state));
  const saved=JSON.stringify({gateway:{url:gatewayUrl,enabled:true},models:{defaultModelId:literal}});
  fs.writeFileSync(userConfigPath,saved);
  const server=Object.assign(new EventEmitter(),{listening:true,address:()=>({address:'127.0.0.1',port:56198})});
  const original=()=>assert.fail('unexpected host request');
  server.on('request',original);
  const {createRuntime}=new Function('require','module',source+';return module.exports;')(require,{});
  const app=createRuntime({
    electron:{app:{getPath:()=>dir},safeStorage:{isEncryptionAvailable:()=>true,encryptString:s=>Buffer.from(s),decryptString:b=>b.toString()}},
    getHostServer:()=>server,config:{routeStatePath,userConfigPath,modelEndpoint:gatewayUrl+'/models'},
    readCredential:()=>primary,isPrivacyHidden:()=>false,
    fetchModels:async(_,init)=>init.headers.Authorization==='Bearer '+(known?primary:secondary) ?
      new Response(null,{status:403}) : Response.json({data:[{id:base}]}),
    gatewayRequest:()=>assert.fail('offline literal cannot be rebound to another key'),
  });
  const finish=await app.prepareModels('http://127.0.0.1:56198'),env={};
  app.applyLsEnv(env);
  assert.deepEqual(JSON.parse(fs.readFileSync(userConfigPath,'utf8')).models.list.map(r=>r.modelId),[base]);
  assert.match(env.AGY_LLM_GATEWAY_URL,/\/cca-ag-/);
  const address=new URL(env.AGY_LLM_GATEWAY_URL);
  const req=Object.assign(Readable.from([Buffer.from(JSON.stringify({model:literal}))]),{
    method:'POST',url:address.pathname+'/chat/completions',
    headers:{host:address.host,authorization:'Bearer '+env.AGY_LLM_GATEWAY_API_KEY},
    socket:{remoteAddress:'127.0.0.1'},
  });
  const res=new PassThrough();
  res.writeHead=status=>{res.status=status;};
  res.resume();
  const closed=once(res,'close');
  server.emit('request',req,res);
  await closed;
  assert.equal(res.status,409);
  await finish();
  assert.equal(fs.readFileSync(userConfigPath,'utf8'),saved);
  assert.deepEqual(server.listeners('request'),[original]);
});

test('AGY protects the selected ID and never routes omitted models or incomplete synthetic tiers',()=>{
  for (const n of [30,31,32,33,120]) {
    const rows=Array.from({length:n},(_,i)=>({id:'gpt-6.'+i+'-sol',index:0,efforts:[]}));
    const preferred=rows.at(-1).id;
    const current=new Map(rows.map(row=>[row.id,row]));
    for(const translate of [true,false]){
      const {native,omitted,map}=routingPlan(rows,nativeRows,effortBudgets,preferred,translate);
      assert.equal(omitted,Math.max(0,n-32));
      assert.ok(native.length<=32);
      assert.equal(native.filter(r=>r.sourceId===preferred).length,n===30&&translate?3:1);
      if(n>32) assert.throws(()=>map({model:rows[31].id},current),/unavailable/);
      if(n>=31) assert.throws(()=>map({model:preferred+'-low'},current),/unavailable/);
    }
  }
});

test('AGY cold launch preserves native slots without granting an offline group a route',async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'cca-ag-slots-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  let now=Date.now(), offline=-1;
  t.mock.method(Date,'now',()=>now);
  const keys=['fixture-gpt-000','fixture-google-111','fixture-claude-222'];
  const scope={baseUrl:'https://models.example.test/v1',token:keys[0],protocol:'openai'};
  const electron={app:{getPath:()=>dir},safeStorage:{isEncryptionAvailable:()=>true,
    encryptString:s=>Buffer.from(s),decryptString:b=>b.toString()}};
  const open=()=>helpers.createModelRouter(require,'antigravity',electron,async(_,init)=>{
    const i=keys.findIndex(k=>init.headers.Authorization==='Bearer '+k);
    assert.notEqual(i,-1);
    return i===offline ? new Response(null,{status:403}) : Response.json({data:[{id:ids[i]}]});
  },{url:scope.baseUrl+'/models'},'Fixture',agModels);
  const editor=open(), current=()=>scope;
  let status=await editor.groups({op:'status'},current);
  for (const key of keys.slice(1)) status=await editor.groups({op:'add',revision:status.revision,key},current);
  const full=await open().active(scope);
  assert.equal(full.routes.size,3);
  const planFor=rows=>routingPlan(helpers.orderedModels(rows,'antigravity'),nativeRows,effortBudgets,ids[0]);
  const native=planFor([...full.routes.values()]).native;
  const file=JSON.parse(fs.readFileSync(path.join(dir,'cca-model-groups.bin'),'utf8'));
  for (const state of Object.values(file.owners)) assert.ok(state.menu.every(row=>!('key' in row)));
  for (const i of [1,0,2]) {
    offline=i;
    const cold=open(), partial=await cold.active(scope);
    assert.equal(partial.routes.size,2);
    assert.ok(!partial.routes.has(ids[i]));
    const plan=planFor(partial.menu);
    assert.deepEqual(plan.native.map(row=>row.id),native.map(row=>row.id));
    const request=i===1 ? {model:ids[i],reasoning_effort:'high'} : {model:ids[i]+'-high'};
    assert.throws(()=>plan.map(request,partial.routes),/unavailable/);
    const ui=await cold.groups({op:'status'},current);
    assert.ok(!ui.choices.some(row=>row.id===ids[i]));
    assert.equal(ui.menu,undefined);
    assert.ok(!keys.some(key=>JSON.stringify(ui).includes(key)));
    offline=-1;
    now+=15001;
    const restored=await cold.active(scope);
    assert.equal(restored.menu,undefined);
    assert.equal(restored.revision,partial.revision);
    assert.equal(plan.map(request,restored.routes).index,i);
  }
  const removed=await editor.groups({op:'remove',revision:status.revision,index:0},current);
  assert.ok(removed.changed);
  offline=2;
  const reduced=await open().active(scope);
  assert.ok(!reduced.menu.some(row=>row.id===ids[1]));
});

test('AGY no fallback on disappeared, re-assigned or inconsistent model routes',()=>{
  const {plan,current}=catalog(ids.map((id,index)=>({id,index})));
  const req={model:ids[2]+'-low'};
  assert.throws(()=>plan.map({...req,reasoning_effort:'medium'},current),/mismatch/);
  assert.throws(()=>plan.map({model:'unlisted-high'},current),/unavailable/);
  assert.throws(()=>plan.map({model:ids[1],reasoning_effort:'xhigh'},current),/unsupported/);
  const row=current.get(ids[2]);
  current.delete(ids[2]);
  assert.throws(()=>plan.map(req,current),/unavailable/);
  current.set(ids[2],{...row,index:1});
  assert.throws(()=>plan.map(req,current),/unavailable/);
  current.set(ids[2],{...row,key:'changed'});
  assert.throws(()=>plan.map(req,current),/unavailable/);
  current.set(ids[2],row);
  assert.equal(plan.map(req,current).index,2);
});

test('AGY honor capability restrictions and preserve literal IDs on other keys',()=>{
  const [gpt,,claude]=ids;
  const {plan,current}=catalog([{id:gpt,index:0},{id:gpt+'-low',index:1},
    {id:claude,index:2,output:9000},{id:'gpt-6-sol',index:1,thinking:false},
    {id:'claude-sonnet-5-5',index:2,efforts:['medium','high']}]);
  assert.deepEqual(plan.native.map(r=>r.id),[gpt,gpt+'-low',claude+'-medium',claude+'-low',
    'gpt-6-sol','claude-sonnet-5-5-medium','claude-sonnet-5-5-high']);
  assert.deepEqual(plan.map({model:gpt+'-low'},current),{index:1,body:{model:gpt+'-low'}});
  assert.throws(()=>plan.map({model:claude+'-high'},current),/unavailable/);
  assert.throws(()=>catalog([{id:gpt,index:0},{id:gpt,index:1}]),/ambiguous/);
  const split=catalog([{id:gpt+'-low',index:0},{id:gpt+'-high',index:1}]);
  assert.ok(split.plan.native.every(row=>!row.level && row.id===row.sourceId));
});

test('AGY stops using aliases when a live catalog now has that literal ID or restricts effort',()=>{
  const model=ids[0], id=model+'-high', {plan,current}=catalog([{id:model,index:0}]);
  current.set(id,{id,index:1});
  assert.throws(()=>plan.map({model:id},current),/unavailable/);
  current.delete(id);
  current.get(model).efforts=['low','medium'];
  assert.throws(()=>plan.map({model:id},current),/unsupported/);
  assert.equal(plan.map({model:model+'-low'},current).body.reasoning_effort,'low');
});

// Use streams in memory, without binding a test port or contacting a gateway.
function fixture(t,reply) {
  const server=Object.assign(new EventEmitter(),{listening:true,address:()=>({address:'127.0.0.1',port:56123})});
  const original=(_req,res)=>{res.writeHead(418);res.end('native')};
  server.on('request',original);
  const host='127.0.0.1:56123', url='http://'+host;
  const {plan,current}=catalog(ids.map((id,index)=>({id,index,key:'fixture'+index})));
  const lookup=()=>assert.fail(), calls=[];
  const bridge=mount(localBridge(server,url),'https://models.example',async body=>{
    const mapped=plan.map(body,current);
    return {...mapped,key:current.get(mapped.body.model).key};
  },lookup,(url,opts,cb)=>{
    const out=new PassThrough();
    out.setTimeout=()=>{};
    out.once('data',chunk=>{
      const stream=new PassThrough();
      const call={url,opts,body:JSON.parse(chunk),stream,out};
      calls.push(call);
      setImmediate(()=>reply(call,cb));
    });
    return out;
  });
  t.after(()=>bridge.close());
  const path=new URL(bridge.url).pathname+'/chat/completions';
  async function send({model=ids[0]+'-low',headers,method='POST',url=path,gzip,raw,onData}={}) {
    const data=Buffer.from(raw || JSON.stringify({model,messages:[],stream:true}));
    const req=Object.assign(Readable.from([gzip?gzipSync(data):data]),{
      method,url,headers:{host,authorization:'Bearer '+bridge.token,...(gzip&&{'content-encoding':'gzip'}),...headers},
      socket:{remoteAddress:'127.0.0.1'}
    });
    const res=new PassThrough();
    res.writeHead=(status,headers)=>Object.assign(res,{status,headers,headersSent:true});
    let result='';
    res.on('data',chunk=>{result+=chunk;onData?.(res);});
    const done=once(res,'close');
    server.emit('request',req,res);
    await done;
    return {status:res.status,result,headers:res.headers};
  }
  return {calls,send,bridge,server,original,path,url,lookup};
}

test('AGY skips partial or unfamiliar host bridges without touching the request listener',()=>{
  const url='http://127.0.0.1:56123';
  const original=()=>{};
  for(const changes of [{listenerCount:undefined},{prependListener:undefined},{on:undefined},
    {address(){throw Error('closed')}},{rawListeners:()=>[original,original]},
    {address:()=>({address:'127.0.0.1',port:'56123'})}]) {
    const server=Object.assign(new EventEmitter(),{listening:true,address:()=>({address:'127.0.0.1',port:56123})});
    server.on('request',original);
    Object.assign(server,changes);
    assert.equal(localBridge(server,url),undefined);
    assert.deepEqual(server.listeners('request'),[original]);
  }
});

test('AGY keeps native routes intact, requires the launch token and closes without adding a listener',async t=>{
  const {calls,send,bridge,server,original,path,url}=fixture(t,()=>assert.fail());
  assert.equal(server.listenerCount('request'),1);
  assert.equal(localBridge(server,'http://localhost:56123'),undefined);
  assert.equal(localBridge(server,url+'?url=x'),undefined);
  assert.equal((await send({url:'/bridge'})).result,'native');
  for (const input of [{headers:{authorization:'Bearer wrong'}},{headers:{origin:'null'}},
    {headers:{host:'somewhere.test'}},{method:'GET'},{url:path+'?url=https://other.example'}])
    assert.equal((await send(input)).status,403);
  assert.equal((await send({raw:'{'})).status,400);
  assert.equal((await send({model:'unknown'})).status,409);
  assert.equal(calls.length,0);
  bridge.close();
  bridge.close();
  assert.deepEqual(server.rawListeners('request'),[original]);
  assert.equal((await send()).result,'native');
});

test('AGY authenticates each stream independently and only forwards the expected request fields',async t=>{
  const {send,calls,lookup}=fixture(t,({stream,body},cb)=>{
    cb(Object.assign(stream,{statusCode:200,headers:{'content-type':'text/event-stream','set-cookie':'omit'}}));
    stream.write('data: '+body.model+'\n\n');
    setImmediate(()=>stream.end('data: [DONE]\n\n'));
  });
  const replies=await Promise.all(ids.map((id,i)=>send({model:i===1?id:id+'-high',gzip:i!==1,headers:{cookie:'omit','x-test':'omit'}})));
  assert.equal(calls.length,3);
  for (const [i,id] of ids.entries()) {
    const call=calls.find(c=>c.body.model===id);
    assert.equal(call.url,'https://models.example/v1/chat/completions');
    assert.equal(call.opts.lookup,lookup);
    assert.equal(call.opts.headers.authorization,'Bearer fixture'+i);
    assert.deepEqual(Object.keys(call.opts.headers).sort(),['accept','authorization','content-length','content-type']);
    assert.equal(call.body.reasoning_effort,i===1?undefined:'high');
    assert.equal(replies[i].result,'data: '+id+'\n\ndata: [DONE]\n\n');
    assert.equal(replies[i].headers['set-cookie'],undefined);
  }
});

test('AGY keeps the upstream compression header when forwarding opaque bytes',async t=>{
  const {send}=fixture(t,({stream},cb)=>{
    cb(Object.assign(stream,{statusCode:200,headers:{'content-type':'application/json','content-encoding':'gzip'}}));
    stream.end(gzipSync('{}'));
  });
  const reply=await send();
  assert.equal(reply.status,200);
  assert.equal(reply.headers['content-encoding'],'gzip');
});

test('AGY can recover a broken startup journal without adopting a user catalog',async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'cca-ag-journal-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const home=path.join(dir,'config');
  fs.mkdirSync(home);
  const journal=path.join(home,'cca-ag-startup-models.json');
  const legacy=path.join(dir,path.basename(journal));
  const userConfigPath=path.join(home,'config.json'),routeStatePath=path.join(dir,'route.json');
  const gatewayUrl='https://models.example.test/v1',model=ids[0];
  const state={slot:'provider',gatewayUrl,wireProtocol:'openai',models:[model],generation:'1',secretRef:'fixture'};
  const saved={gateway:{url:gatewayUrl,enabled:true},models:{defaultModelId:model},plugins:{mine:true}};
  fs.writeFileSync(routeStatePath,JSON.stringify(state));
  const read=()=>JSON.parse(fs.readFileSync(userConfigPath,'utf8'));
  const {createRuntime}=new Function('require','module',source+';return module.exports;')(require,{});
  const open=(hidden=false)=>createRuntime({
    config:{routeStatePath,userConfigPath,modelEndpoint:gatewayUrl+'/models'},
    electron:{app:{getPath:()=>dir}},readCredential:()=>'fixture-primary',isPrivacyHidden:()=>hidden,
    fetchModels:async()=>Response.json({data:[{id:model,context_window:128000}]}),
  });
  for(const broken of ['{','x'.repeat(4097),JSON.stringify({profile:'foreign'})]){
    fs.writeFileSync(userConfigPath,JSON.stringify(saved));
    fs.writeFileSync(legacy,broken);
    const app=open(),env={};
    const done=await app.prepareModels();
    app.applyLsEnv(env);
    assert.ok(read().models.list);
    assert.ok(fs.existsSync(journal));
    assert.equal(fs.existsSync(legacy),false);
    assert.ok(!fs.readFileSync(journal,'utf8').includes('fixture-primary'));
    await done();
    assert.deepEqual(read(),saved);
    assert.equal(fs.existsSync(journal),false);
  }
  const app=open();
  await app.prepareModels();
  app.applyLsEnv({});
  const changed=read();
  changed.plugins.late=true;
  fs.writeFileSync(userConfigPath,JSON.stringify(changed));
  const receipt=JSON.parse(fs.readFileSync(journal,'utf8'));
  assert.equal(receipt.version,1);
  assert.equal(receipt.binding,require('node:crypto').createHash('sha256')
    .update(JSON.stringify([receipt.profile,receipt.previous.defaultModelId,receipt.installed])).digest('hex'));
  fs.writeFileSync(journal,JSON.stringify({...receipt,previous:{defaultModelId:'unknown'}}));
  await open(true).prepareModels();
  assert.deepEqual(read(),changed);
  fs.writeFileSync(journal,JSON.stringify(receipt));
  await open(true).prepareModels();
  assert.deepEqual(read(),{...saved,plugins:changed.plugins});
  const digest=value=>require('node:crypto').createHash('sha256').update(JSON.stringify(value)).digest('hex');
  for (const old of [
    {...receipt,version:2},
    {installed:digest(changed.models),previous:receipt.previous,profile:receipt.profile},
  ]) {
    fs.writeFileSync(userConfigPath,JSON.stringify(changed));
    fs.writeFileSync(journal,JSON.stringify(old));
    await open(true).prepareModels();
    assert.deepEqual(read(),{...saved,plugins:changed.plugins});
    assert.equal(fs.existsSync(journal),false);
  }
  fs.writeFileSync(userConfigPath,JSON.stringify(changed));
  fs.writeFileSync(journal,JSON.stringify({...receipt,version:3}));
  await open(true).prepareModels();
  assert.deepEqual(read(),changed);
  // A default selected inside the App may no longer be the original one
  // from the manager's slot. Match the actual startup preimage.
  const selected={...saved,models:{defaultModelId:ids[1]}};
  fs.writeFileSync(userConfigPath,JSON.stringify(selected));
  fs.writeFileSync(routeStatePath,JSON.stringify({...state,models:[ids[1]]}));
  const switched=createRuntime({
    config:{routeStatePath,userConfigPath,modelEndpoint:gatewayUrl+'/models'},
    electron:{app:{getPath:()=>dir}},readCredential:()=>'fixture-primary',isPrivacyHidden:()=>false,
    fetchModels:async()=>Response.json({data:[{id:ids[1],context_window:128000}]}),
  });
  await switched.prepareModels();
  switched.applyLsEnv({});
  assert.ok(read().models.list);
  await open(true).prepareModels();
  assert.deepEqual(read(),selected);
  const custom={...changed,models:{defaultModelId:'external',list:[{modelId:'custom'}]}};
  fs.writeFileSync(userConfigPath,JSON.stringify(custom));
  fs.writeFileSync(journal,'{');
  await open(true).prepareModels();
  assert.deepEqual(read(),custom);
});

test('AGY refuses redirects, propagates rejection and aborts upstream on cancellation',async t=>{
  const {send,calls}=fixture(t,({stream,body,out},cb)=>{
    const index=ids.indexOf(body.model);
    cb(Object.assign(stream,{headers:{location:'https://other.example'},statusCode:[302,403,200][index]}));
    if (index===2) {out.once('close',()=>stream.destroy());stream.write('data: partial');}
    else if (!stream.destroyed) stream.end('denied');
  });
  assert.equal((await send()).status,502);
  assert.equal((await send({model:ids[1]})).status,403);
  await send({model:ids[2]+'-medium',onData:res=>res.destroy()});
  assert.equal(calls[2].out.destroyed,true);
  assert.equal(calls.length,3);
});

test('AGY installed runtime pairs every synthetic menu with a local route and releases it on replacement',async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'cca-ag-native-menu-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const gatewayUrl='https://models.example.test/v1',hostUrl='http://127.0.0.1:56385';
  const routeStatePath=path.join(dir,'route.json'),userConfigPath=path.join(dir,'config.json');
  const keys=['mock-group-gpt','mock-group-gemini','mock-group-claude'];
  const saved=JSON.stringify({gateway:{url:gatewayUrl,enabled:true,apiKey:keys[0]},models:{defaultModelId:ids[0]}});
  fs.writeFileSync(userConfigPath,saved);
  fs.writeFileSync(routeStatePath,JSON.stringify({slot:'provider',gatewayUrl,wireProtocol:'openai',
    models:[ids[0]],secretRef:'cca-ag-portal:gateway-api-key'}));
  const read=()=>fs.readFileSync(userConfigPath,'utf8');
  const original=()=>assert.fail('unexpected native request');
  const server=Object.assign(new EventEmitter(),{listening:true,address:()=>({address:'127.0.0.1',port:56385})});
  server.on('request',original);
  const handlers=new Map(),frame={url:'http://127.0.0.1:4321/'};
  const group=input=>handlers.get('cca:ag-portal:groups')({senderFrame:frame,sender:{mainFrame:frame}},input);
  const open=(getHostServer=()=>server)=>{
    const runtime=require('../crates/adapters/antigravity/src/portal/main.cjs').createRuntime({
      electron:{app:{getPath:()=>dir},safeStorage:{isEncryptionAvailable:()=>true,
        encryptString:s=>Buffer.from(s),decryptString:b=>b.toString()},ipcMain:{handle:(k,fn)=>handlers.set(k,fn)}},
      readSecret:()=>keys[0],isPrivacyHidden:()=>false,getHostServer,
      languageServer:{ccaRestartForRoute:()=>assert.fail('unexpected restart')},
      config:{routeStatePath,userConfigPath,brandName:'Fixture',modelEndpoint:gatewayUrl+'/models'},
      fetchModels:async(_,init)=>{
        const index=keys.findIndex(k=>init.headers.Authorization==='Bearer '+k);
        assert.notEqual(index,-1);
        return Response.json({data:[{id:ids[index]}]});
      },
      hub:{call:async()=>({clientModelConfigs:JSON.parse(read()).models.list.map(
        ({modelId})=>({modelId,modelOrAlias:{id:modelId}}))})},
    });
    runtime.install();
    return runtime;
  };
  open();
  let status=await group({op:'status'});
  for (const key of keys.slice(1)) status=await group({op:'add',revision:status.revision,key});
  const runtime=open(),env={};
  const confirm=await runtime.prepareModels(hostUrl);
  runtime.applyLsEnv(env);
  assert.ok(env.AGY_LLM_GATEWAY_URL.startsWith(hostUrl+'/cca-ag-'));
  assert.equal(keys.some(key=>JSON.stringify(env).includes(key)),false);
  assert.equal(read().includes(env.AGY_LLM_GATEWAY_API_KEY),false);
  assert.equal(keys.slice(1).some(key=>read().includes(key)),false);
  assert.equal(JSON.parse(read()).models.list.length,9);
  assert.equal(JSON.parse(read()).models.defaultModelId,ids[0]+'-medium');
  await confirm({process:{}});
  assert.equal(read(),saved);
  assert.equal((await group({op:'status'})).activeGroup,undefined);
  assert.ok((await group({op:'switch',model:ids[1]})).error);
  assert.equal(server.listenerCount('request'),1);
  assert.notEqual(server.listeners('request')[0],original);
  // An unexpected host or a missing capability must not expose generated IDs.
  const finish=await runtime.prepareModels('http://127.0.0.1:56386');
  runtime.applyLsEnv(env);
  assert.deepEqual(server.listeners('request'),[original]);
  assert.equal(env.AGY_LLM_GATEWAY_URL,gatewayUrl);
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY,keys[0]);
  assert.deepEqual(JSON.parse(read()).models.list.map(r=>r.modelId),[ids[0]]);
  await finish();
  assert.equal(read(),saved);
  const legacy=open(()=>{ throw Error('native bridge not initialized'); });
  const closeLegacy=await legacy.prepareModels(hostUrl);
  legacy.applyLsEnv(env);
  assert.equal(env.AGY_LLM_GATEWAY_URL,gatewayUrl);
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY,keys[0]);
  assert.deepEqual(JSON.parse(read()).models.list.map(r=>r.modelId),[ids[0]]);
  await closeLegacy();
  assert.equal(read(),saved);
  assert.deepEqual(server.listeners('request'),[original]);
});

async function routedLaunch(t, failMount=false, retryCase) {
  const fs=require('node:fs'), path=require('node:path');
  const dir=fs.mkdtempSync(path.join(require('node:os').tmpdir(),'cca-ag-routing-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const routeStatePath=path.join(dir,'route.json'),userConfigPath=path.join(dir,'config.json');
  const gatewayUrl='https://models.example.test/v1',model=ids[0];
  const route={slot:'provider',wireProtocol:'openai',gatewayUrl,secretRef:'fixture',generation:'1',models:[model]};
  const saved={gateway:{url:gatewayUrl,enabled:true,wireProtocol:'openai'},models:{defaultModelId:model}};
  const writeRoute=fields=>fs.writeFileSync(routeStatePath,JSON.stringify({...route,...fields}));
  writeRoute({});
  fs.writeFileSync(userConfigPath,JSON.stringify(saved));
  const host='127.0.0.1:56123',handle={process:{pid:456,exitCode:null,signalCode:null}},env={};
  const server=Object.assign(new EventEmitter(),{listening:true,address:()=>({address:'127.0.0.1',port:56123})});
  const native=()=>assert.fail('wrong listener');
  server.on('request',native);
  let now=Date.now();
  t.mock.method(Date,'now',()=>now);
  const state={key:'fixture-primary',hidden:false,fetches:0,attempts:0,stops:0,checks:0,budgets:[]};
  const {createRuntime}=new Function('require','module',source+';return module.exports;')(require,{});
  const app=createRuntime({
    config:{routeStatePath,userConfigPath,modelEndpoint:gatewayUrl+'/models'},
    electron:{app:{getPath:()=>dir}},getHostServer:()=>server,
    isPrivacyHidden:()=>state.hidden,readCredential:()=>state.key,
    languageServer:{getLsProcess:()=>handle.process,killLanguageServer:async()=>{state.stops++;}},
    hub:{call:async(_method,_params,budget)=>{
      state.checks++;
      state.budgets.push(budget);
      if (retryCase && state.checks<4) {
        if (retryCase==='mismatch') return {clientModelConfigs:[]};
        if (retryCase==='stopped') handle.process.killed=true;
        throw Object.assign(Error('timeout'),{name:'TimeoutError'});
      }
      const models=JSON.parse(fs.readFileSync(userConfigPath,'utf8')).models;
      return {clientModelConfigs:models.list.map(({modelId})=>({modelId,modelOrAlias:{model:modelId}}))};
    }},
    fetchModels:async()=>{
      state.fetches++;
      state.duringFetch?.();
      return Response.json({data:[{id:model}]});
    },
    gatewayRequest:(_url,opts,reply)=>{
      state.attempts++;
      const out=new PassThrough();
      out.setTimeout=()=>{};
      out.once('data',chunk=>{
        state.sent={key:opts.headers.authorization,body:JSON.parse(chunk)};
        reply(Object.assign(Readable.from(['{}']),{statusCode:200,headers:{}}));
      });
      return out;
    },
  });
  const finish=await app.prepareModels('http://'+host);
  if (failMount) server.off('request',native).on('request',()=>assert.fail('new listener'));
  app.applyLsEnv(env);
  await finish(handle);
  assert.deepEqual(JSON.parse(fs.readFileSync(userConfigPath,'utf8')),saved);
  assert.equal(state.stops,0);
  assert.equal(state.checks,failMount?0:retryCase?4:1);
  async function send() {
    now+=300001;
    const req=Object.assign(Readable.from([Buffer.from(JSON.stringify({model:model+'-high'}))]),{
      method:'POST',url:new URL(env.AGY_LLM_GATEWAY_URL).pathname+'/chat/completions',
      headers:{host,authorization:'Bearer '+env.AGY_LLM_GATEWAY_API_KEY},socket:{remoteAddress:'127.0.0.1'}
    });
    const res=new PassThrough();
    res.writeHead=status=>{res.status=status;};
    res.resume();
    const done=once(res,'close');
    server.emit('request',req,res);
    await done;
    return res.status;
  }
  return {state,env,send,writeRoute};
}

test('AGY bridge mount failure keeps the recovery UI on a blocked local gateway',async t=>{
  const {env}=await routedLaunch(t,true);
  assert.equal(env.AGY_LLM_GATEWAY_URL,'http://127.0.0.1:0');
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY,'blocked');
});

for (const scenario of ['timeout','mismatch','stopped']) {
  test('AGY cold model RPC grants one bounded extension only to a live, unresponsive service: '+scenario,async t=>{
    const {state}=await routedLaunch(t,false,scenario);
    assert.deepEqual(state.budgets,[3000,3000,3000,scenario==='timeout'?30000:3000]);
  });
}

test('AGY bridge permits a current launch and uses its matched credential',async t=>{
  const {state,send}=await routedLaunch(t);
  assert.equal(await send(),200);
  assert.equal(state.attempts,1);
  assert.deepEqual(state.sent,{key:'Bearer '+state.key,body:{model:ids[0],reasoning_effort:'high'}});
});

for (const change of ['privacy','credential','generation','gatewayUrl','wireProtocol']) {
  for (const during of [false,true]) {
    test('AGY bridge rechecks '+change+(during?' while discovering':' before discovery'),async t=>{
      const {state,send,writeRoute}=await routedLaunch(t);
      const revoke=()=>{
        if (change==='privacy') state.hidden=true;
        if (change==='credential') state.key='fixture-rotated';
        if (change==='generation') writeRoute({generation:'2'});
        if (change==='gatewayUrl') writeRoute({gatewayUrl:'https://changed.example.test/v1'});
        if (change==='wireProtocol') writeRoute({wireProtocol:'genai'});
      };
      if (during) state.duringFetch=revoke;
      else revoke();
      assert.equal(await send(),409);
      assert.equal(state.fetches,during?2:1);
      assert.equal(state.attempts,0);
    });
  }
}
