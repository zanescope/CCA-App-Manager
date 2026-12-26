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
  const bus=new EventEmitter();
  const replies=[];
  const include=fs.existsSync(rpc) ? fs.readFileSync(rpc,"utf8")+"\n" : "";
  const manifest={name:"test",version:"0.0.0",prompts:[{name:"prompt",text:"sample"}]};
  const load=name=>{
    if(name==="node:readline")return {createInterface:()=>bus};
    if(name==="../manifest.json"||name==="./catalog.json")return manifest;
    if(name==="node:fs")return {readFileSync:()=>"view"};
    return require(name);
  };
  new Function("require","process",include+fs.readFileSync(path.join(dir,"claude.cjs"),"utf8"))(load,
    {stdin:{},stdout:{write:s=>replies.push(JSON.parse(s))}});
  const sidebar={};
  new Function("require","module","__dirname",include+fs.readFileSync(path.join(dir,"sidebar/catalog.cjs"),"utf8"))(load,sidebar,dir);
  const dispatch=sidebar.exports.createSession();
  const call=record=>{
    bus.emit("line",JSON.stringify(record));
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
  bus.emit("line",JSON.stringify({jsonrpc:"2.0",method:"ping",id:3,params:{text:"中".repeat(22000)}}));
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
  assert.equal((await read()).amountDisplay,"¥-1.50");
  amount={amount:3.45,currency:"USD"};
  assert.equal((await read()).amountDisplay,"$3.45");
});
