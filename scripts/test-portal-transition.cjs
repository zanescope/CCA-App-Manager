"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const ag = require("../crates/adapters/antigravity/src/portal/main.cjs");
const shared = require("../crates/adapters/shared/portal-main-helpers.cjs");

test("Claude public prompt and sidebar reject oversized stdio and share negotiation",()=>{
  const dir=path.join(__dirname,"../src-tauri/src/portal_package");
  const rpc=path.join(dir,"rpc.cjs");
  const bus=new (require("node:stream").PassThrough)();
  const replies=[];
  const include=fs.existsSync(rpc) ? fs.readFileSync(rpc,"utf8")+"\n" : "";
  const manifest={name:"test",version:"0.0.0",prompts:[{name:"prompt",text:"sample"}]};
  const load=name=>{
    if(name==="../manifest.json"||name==="./catalog.json")return manifest;
    if(name==="node:fs")return {readFileSync:()=>"view"};
    return require(name);
  };
  new Function("require","process",include+fs.readFileSync(path.join(dir,"claude.cjs"),"utf8"))(load,
    {stdin:bus,stdout:{write:s=>replies.push(JSON.parse(s))}});
  const sidebar={};
  new Function("require","module","__dirname",include+fs.readFileSync(path.join(dir,"sidebar/catalog.cjs"),"utf8"))(load,sidebar,dir);
  const dispatch=sidebar.exports.createSession();
  const call=record=>{
    bus.write(JSON.stringify(record)+"\n");
    const result=replies.shift();
    const expected=dispatch(record);
    assert.equal(result?.id,expected?.id);
    assert.equal(result?.error?.code,expected?.error?.code);
    return result;
  };
  const init={jsonrpc:"2.0",id:1,method:"initialize",params:{protocolVersion:"2025-03-26"}};
  assert.equal(call(init).result.protocolVersion,init.params.protocolVersion);
  assert.equal(call(init).error.code,-32602);
  assert.equal(call({jsonrpc:"2.0",method:"notifications/initialized"}),undefined);
  assert.deepEqual(call({jsonrpc:"2.0",method:"ping",id:2}).result,{});
  bus.write(JSON.stringify({jsonrpc:"2.0",method:"ping",id:3,params:{text:"中".repeat(22000)}})+"\n");
  assert.equal(replies.shift().error?.code,-32600);
});

function fixture(t) {
  const root=fs.mkdtempSync(path.join(os.tmpdir(),"cca-portal-transition-"));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const digest="a".repeat(64);
  const routeStatePath=path.join(root,"route.json");
  fs.writeFileSync(routeStatePath,JSON.stringify({slot:"provider",wireProtocol:"openai",
    secretRef:"synthetic",gatewayUrl:"https://gateway.example.test/v1"}));
  return {routeStatePath,userConfigPath:path.join(root,"config.json"),
    balanceHelper:["C:/fixture/portal-"+digest+".node",digest]};
}

test("Antigravity rolls back a failed restart while retaining new plugins and existing keys",async t=>{
  const config=fixture(t);
  const before={gateway:{enabled:true,url:"https://gateway.example.test/v1",apiKey:"synthetic"},plugins:{a:true}};
  fs.writeFileSync(config.userConfigPath,JSON.stringify(before));
  const runtime=ag.createRuntime({config,readSecret:()=>"synthetic",languageServer:{
    async ccaRestartForRoute(){
      const live=JSON.parse(fs.readFileSync(config.userConfigPath));
      assert.equal(live.gateway.enabled,false);
      live.plugins.added=true;
      fs.writeFileSync(config.userConfigPath,JSON.stringify(live));
      throw Error("timeout");
    },
  }});
  assert.equal((await runtime.switchRoute("official")).error,"route_switch_failed");
  assert.deepEqual(JSON.parse(fs.readFileSync(config.userConfigPath)),{...before,plugins:{a:true,added:true}});
});

test("Antigravity handles a second registration without duplicated listeners",t=>{
  const handlers=new Map();
  const ipcMain={handle(name,fn){if(handlers.has(name)) throw Error("duplicate"); handlers.set(name,fn);},
    removeHandler:name=>handlers.delete(name)};
  const config=fixture(t);
  for(let i=0;i<2;i++)ag.createRuntime({config,electron:{ipcMain}}).install();
  assert.ok(handlers.has("cca:ag-portal:snapshot"));
});

test("pinned workers stop on completion and time out without orphaned tasks",async t=>{
  const helper=fixture(t).balanceHelper;
  let ended=0,reply=true;
  class Worker extends EventEmitter {
    constructor(){super();if(reply)queueMicrotask(()=>this.emit("message",42));}
    terminate(){ended++;return Promise.resolve(0);}
  }
  const query=()=>shared.execPinnedBalanceHelper({helper,client:"codex",load:()=>({Worker}),platform:"win32"});
  assert.equal(await query(),42);
  assert.equal(ended,1);
  reply=false;
  t.mock.timers.enable({apis:["setTimeout"]});
  const pending=query();
  t.mock.timers.tick(60000);
  assert.equal(await pending,null);
  assert.equal(ended,2);
});

test("watcher failures back off instead of emitting a route IPC loop",t=>{
  t.mock.timers.enable({apis:["setTimeout"]});
  const watchers=[];
  let messages=0;
  const watcher=shared.createRouteEvents({fs:{...fs,watch(){
    const w=Object.assign(new EventEmitter(),{close(){}});
    watchers.push(w);
    return w;
  }},path,targets:()=>[[os.tmpdir(),()=>false]],trusted:()=>true,channel:"route"});
  const sender=Object.assign(new EventEmitter(),{send(){messages++;}});
  watcher.subscribe({sender,senderFrame:{}});
  for(let i=0;i<20;i++){
    watchers.at(-1).emit("error",Error("unavailable"));
    t.mock.timers.tick(150);
  }
  sender.emit("destroyed");
  assert.ok(messages<=2,"repeated watch failures must not cause repeated notifications");
});

test("negative and dollar balances replace previously positive CNY receipts",async t=>{
  const config=fixture(t);
  let now=0,amount={amountCny:20};
  const runtime=ag.createRuntime({config,now:()=>now,isPrivacyHidden:()=>false,readSecret:()=>"synthetic",
    readBalance:()=>({identity:"d".repeat(64),...amount})});
  const read=()=>{now+=300001;return runtime.querySnapshot({autoBalance:true});};
  assert.equal((await read()).amountDisplay,"¥20.00");
  amount={amountCny:-1.5};
  assert.equal((await read()).amountDisplay,"-¥1.50");
  amount={amount:-3.45,currency:"USD"};
  assert.equal((await read()).amountDisplay,"-$3.45");
  amount={amount:3.45,currency:"USD"};
  assert.equal((await read()).amountDisplay,"$3.45");
});

for (const transport of ["prompt", "sidebar"]) {
  test(transport + " bounds unterminated stdio by bytes and resumes at a delimiter", () => {
    const dir=path.join(__dirname,"../src-tauri/src/portal_package");
    const stdin=new (require("node:stream").PassThrough)();
    const replies=[];
    const fake={stdin,stdout:{write:line=>replies.push(JSON.parse(line))}};
    const code=name=>fs.readFileSync(path.join(dir,name),"utf8");
    const spec={name:"test",version:"0.0.0",prompts:[{name:"test",text:"fixture"}]};
    const load=name=>name==="../manifest.json"||name==="./catalog.json" ? spec
      : name==="node:fs" ? {readFileSync:()=>""} : require(name);
    if(transport==="prompt") {
      new Function("require","process",code("rpc.cjs")+"\n"+code("claude.cjs"))(load,fake);
    } else {
      const catalog={};
      new Function("require","module","__dirname",code("rpc.cjs")+"\n"+code("sidebar/catalog.cjs"))(load,catalog,dir);
      new Function("require","process",code("sidebar/stdio.cjs"))(name=>name==="./catalog.cjs"?catalog.exports:load(name),fake);
    }
    const ping=JSON.stringify({jsonrpc:"2.0",id:41,method:"ping",params:{text:"中"}});
    const bytes=Buffer.from(ping);
    const boundary=bytes.indexOf(Buffer.from("中"))+1;
    stdin.write(bytes.subarray(0,boundary));
    stdin.write(bytes.subarray(boundary));
    stdin.write(Buffer.alloc(65536-bytes.length,32));
    assert.equal(replies.length,0);
    stdin.write("\r");
    stdin.write("\n");
    assert.deepEqual(replies.splice(0),[{jsonrpc:"2.0",id:41,result:{}}]);
    stdin.write(Buffer.alloc(65536,32));
    assert.equal(replies.length,0);
    stdin.write(" ");
    assert.equal(replies.length,1,"reject without waiting for newline");
    assert.equal(replies[0].error.code,-32600);
    for (let i=0;i<8;i++) stdin.write(Buffer.alloc(65536,32));
    assert.equal(replies.length,1);
    stdin.write("\n"+ping+"\n");
    assert.equal(replies.length,2);
    assert.deepEqual(replies[1],{jsonrpc:"2.0",id:41,result:{}});
    stdin.end();
  });
}

test("offline group IDs remain reserved across cold starts and cannot turn into generated aliases",async t=>{
  const home=fs.mkdtempSync(path.join(os.tmpdir(),"cca-model-ownership-"));
  t.after(()=>fs.rmSync(home,{recursive:true,force:true}));
  const route={baseUrl:"https://models.example.test",protocol:"openai",token:"fixture-primary"};
  const onlyPrimary="gpt-6-sol-high", fallback="gpt-6-sol";
  const storage={isEncryptionAvailable:()=>true,encryptString:text=>Buffer.from(text),decryptString:buf=>buf.toString()};
  let offline=false;
  const create=()=>shared.createModelRouter(require,"antigravity",{app:{getPath:()=>home},safeStorage:storage},
    async(_,init)=>{
      const primary=init.headers.Authorization==="Bearer "+route.token;
      return primary && offline ? new Response(null,{status:403}) :
        Response.json({data:[{id:primary ? onlyPrimary : fallback}]});
    },route.baseUrl+"/v1/models");
  const editor=create();
  const {revision}=await editor.groups({op:"status"},()=>route);
  assert.ok((await editor.groups({op:"add",revision,key:"fixture-extra"},()=>route)).changed);
  const file=path.join(home,"cca-model-groups.bin");
  const legacy=JSON.parse(fs.readFileSync(file));
  for (const entry of Object.values(legacy.owners)) delete entry.menu;
  fs.writeFileSync(file,JSON.stringify(legacy));
  offline=true;
  const partial=await create().active(route);
  assert.equal(partial.routes.get(fallback).index,1);
  assert.ok(!partial.routes.has(onlyPrimary));
  assert.deepEqual([...partial.reserved],[onlyPrimary]);
  offline=false;
  const recovered=await create().active(route);
  assert.equal(recovered.routes.get(onlyPrimary).index,0);
  assert.equal(recovered.reserved.size,0);
});

test("an oversized catalog cannot let a later group take an unavailable earlier group's model", async t=>{
  const home=fs.mkdtempSync(path.join(os.tmpdir(),"cca-large-groups-"));
  t.after(()=>fs.rmSync(home,{recursive:true,force:true}));
  const scope={baseUrl:"https://models.example.test",protocol:"responses",token:"fixture-primary"};
  const storage={isEncryptionAvailable:()=>true,encryptString:text=>Buffer.from(text),decryptString:buf=>buf.toString()};
  const sharedId="gemini-4-pro";
  const large=Array.from({length:840},(_,i)=>({id:"gpt-6-"+String(i)+"-"+"x".repeat(76)}));
  let offline=false;
  const create=()=>shared.createModelRouter(require,"codex",{app:{getPath:()=>home},safeStorage:storage},
    async(_,init)=>{
      switch(init.headers.Authorization) {
        case "Bearer fixture-primary": return Response.json({data:[{id:"gpt-6-sol"}]});
        case "Bearer fixture-first": return offline ? new Response(null,{status:403})
          : Response.json({data:[{id:sharedId},...large]});
        case "Bearer fixture-last": return Response.json({data:[{id:sharedId},{id:"claude-opus-5"}]});
      }
      throw Error("unknown fixture");
    },scope.baseUrl+"/v1/models");
  const editor=create();
  let reply=await editor.groups({op:"status"},()=>scope);
  for(const key of ["fixture-first","fixture-last"]) {
    reply=await editor.groups({op:"add",key,revision:reply.revision},()=>scope);
    assert.ok(reply.changed);
  }
  const all=await create().active(scope);
  assert.equal(all.routes.get(sharedId).index,1);
  const file=path.join(home,"cca-model-groups.bin");
  assert.ok(fs.statSync(file).size<=65536);
  offline=true;
  for (let i=0;i<2;i++) {
    const partial=await create().active(scope);
    assert.equal(partial.routes.get("gpt-6-sol").index,0);
    assert.ok(!partial.routes.has(sharedId),"lost history cannot transfer a higher-priority model");
  }
  offline=false;
  const full=await create().active(scope);
  assert.equal(full.routes.get(sharedId).index,1);
  assert.equal(full.routes.get("claude-opus-5").index,2);
});

test("directory errors identify the affected group and never infer invalid keys from permissions or timeouts",async t=>{
  const home=fs.mkdtempSync(path.join(os.tmpdir(),"cca-group-feedback-"));
  t.after(()=>fs.rmSync(home,{recursive:true,force:true}));
  const route={baseUrl:"https://catalog.example.test",protocol:"messages",token:"fixture-primary"};
  const storage={isEncryptionAvailable:()=>true,encryptString:text=>Buffer.from(text),decryptString:buf=>buf.toString()};
  const electron={app:{getPath:()=>home},safeStorage:storage};
  let mode="valid", now=Date.now();
  t.mock.method(Date,"now",()=>now);
  const extras={valid:[200,{data:[{id:"gemini-4-pro"}]}],empty:[200,{data:[]}],
    denied:[403,{error:{message:"fixture-private"}}],auth:[401,{error:{type:"other"}}],
    invalid:[401,{error:{code:"invalid_api_key",message:"fixture-private"}}],
    oversized:[401,{error:{code:"invalid_api_key",message:"x".repeat(70000)}}]};
  const open=()=>shared.createModelRouter(require,"claude",electron,async(_,init)=>{
    if(init.headers.Authorization==="Bearer "+route.token) return Response.json({data:[{id:"gpt-6"}]});
    if(mode==="offline") throw Error("fixture-private");
    const [status,body]=extras[mode];
    return Response.json(body,{status});
  },route.baseUrl+"/v1/models");
  const setup=open();
  const {revision}=await setup.groups({op:"status"},()=>route);
  assert.ok((await setup.groups({op:"add",key:"fixture-secondary",revision},()=>route)).changed);
  const client=open();
  for(const [failure,message] of [["denied",/无访问权限/],["auth",/认证失败/],["offline",/暂不可用/],
    ["invalid",/密钥无效/],["oversized",/认证失败/],["empty",/没有兼容模型/]]) {
    mode=failure;
    now+=300001;
    const report=await client.groups({op:"status"},()=>route);
    assert.match(report.groups[0],message);
    assert.match(report.notice,/分组 1.*15 秒.*设置/);
    if(failure!=="invalid") assert.doesNotMatch(JSON.stringify(report),/密钥无效/);
    assert.doesNotMatch(JSON.stringify(report),/fixture-/);
    mode="valid";
    assert.ok(!(await client.active(route)).routes.has("gemini-4-pro"));
    now+=15001;
    assert.equal((await client.active(route)).routes.get("gemini-4-pro").index,1);
  }
});

test("pinned native discovery and the fixture transport agree on permission and credential evidence",async()=>{
  const url="https://catalog.example.test/v1/models";
  for(const [code,body,expected] of [
    [403,{error:{code:"invalid_api_key"}},/无访问权限/],
    [401,{error:{code:"invalid_api_key"}},/密钥无效/],
    [401,{error:{message:"invalid_api_key"}},/认证失败/],
    [401,{error:{code:"invalid_api_key",message:"x".repeat(65536)}},/认证失败/],
    [503,{},/暂不可用/],
  ]) {
    const load=name=>name==="node:https"?{request:(_url,options,callback)=>{
      const reply=require("node:stream").Readable.from([Buffer.from(JSON.stringify(body))]);
      Object.assign(reply,{headers:{"content-type":"application/json"},statusCode:code});
      return Object.assign(new EventEmitter(),{end:()=>callback(reply)});
    }}:require(name);
    const discover=shared.createModelDiscovery(load,null,url);
    const rows=await discover("https://catalog.example.test","fixture","messages");
    assert.equal(rows.length,0);
    assert.match(rows.reason,expected);
  }
});

test("an absent group inventory disables alias inference only until the group recovers",async t=>{
  const home=fs.mkdtempSync(path.join(os.tmpdir(),"cca-model-alias-"));
  t.after(()=>fs.rmSync(home,{recursive:true,force:true}));
  const route={baseUrl:"https://catalog.example.test",protocol:"openai",token:"fixture-main"};
  const storage={isEncryptionAvailable:()=>true,encryptString:text=>Buffer.from(text),decryptString:buf=>buf.toString()};
  let denied=false;
  const open=()=>shared.createModelRouter(require,"antigravity",{app:{getPath:()=>home},safeStorage:storage},
    async(_,init)=>{
      const main=init.headers.Authorization==="Bearer fixture-main";
      if (!main && denied) return new Response(null,{status:403});
      return Response.json({data:[{id:main?"gpt-6-sol":"gpt-6-sol-high"}]});
    },route.baseUrl+"/v1/models");
  const setup=open(), current=()=>route;
  const {revision}=await setup.groups({op:"status"},current);
  assert.ok((await setup.groups({op:"add",key:"fixture-first",revision},current)).changed);
  const file=path.join(home,"cca-model-groups.bin");
  const record=JSON.parse(fs.readFileSync(file));
  for (const owner of Object.values(record.owners)) {
    delete owner.menu;
    delete owner.known;
  }
  fs.writeFileSync(file,JSON.stringify(record));
  denied=true;
  for (let i=0;i<2;i++) {
    const state=await open().active(route);
    assert.equal(state.routes.get("gpt-6-sol").index,0);
    assert.equal(state.ownershipUnknown,true);
    assert.equal(state.routes.has("gpt-6-sol-high"),false);
  }
  denied=false;
  const full=await open().active(route);
  assert.equal(full.ownershipUnknown,false);
  assert.equal(full.routes.get("gpt-6-sol-high").index,1);
});
