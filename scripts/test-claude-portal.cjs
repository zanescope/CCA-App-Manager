"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { runPortalPreload } = require("./portal-preload-fixture.cjs");
const { loadPortalMainSource, routeWindow } = require("./portal-main-fixture.cjs");

const portal = require("../crates/adapters/claude/src/portal/main.cjs");

test("Claude profiles follow the host LocalCache family without ever selecting another track", t=>{
  const root=fs.mkdtempSync(path.join(os.tmpdir(),"cca-claude-family-"));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const env={LOCALAPPDATA:path.join(root,"Local"),APPDATA:path.join(root,"Roaming")};
  const cache=path.join(env.LOCALAPPDATA,"Packages","Claude_example123456","LocalCache");
  const third=path.join(cache,"Local","Claude-3p");
  const first=path.join(cache,"Roaming","Claude");
  const app={getPath:()=>first};
  for(const home of [third,path.join(env.LOCALAPPDATA,"Claude-3p")]) {
    fs.mkdirSync(home,{recursive:true});
    fs.writeFileSync(path.join(home,"claude_desktop_config.json"),'{}');
  }
  for(const home of [first,path.join(env.APPDATA,"Claude")]) {
    fs.mkdirSync(path.join(home,"claude-code-sessions"),{recursive:true});
  }
  assert.equal(portal.resolve3pConfigRoot(app,env,"win32"),third);
  assert.equal(portal.resolve1pConfigRoot(app,env,"win32"),first);
  assert.equal(portal.resolve3pConfigRoot({getPath:()=>path.join(root,"normal")},env,"win32"),
    path.join(env.LOCALAPPDATA,"Claude-3p"));
});
const {fetchModelRows,mergeModelGroups} = require("../crates/adapters/shared/portal-main-helpers.cjs");

test("shared discovery uses the nearest explicit window and effort independently within one product and key",async()=>{
  const data=[
    {id:"gpt-6.1-astra",context_length:1000000},
    {id:"gpt-6.9-astra",input_token_limit:128000},
    {id:"gpt-6.10-astra"},
    {id:"gpt-6.11-astra",reasoning_efforts:["high","invalid","low"]},
    {id:"gpt-6.12-astra",context_window:32000,supports_thinking:false},
    {id:"gpt-6.10-mini"},{id:"gpt-6.10-astra",context_window:900000},
    {id:"claude-opus-5-9",context_window:256000},{id:"claude-opus-5-10"},
    {id:"claude-sonnet-5-10"},{id:"gemini-4-pro"},{id:"gemini-4-video"},
  ];
  const list = (protocol,items=data)=>fetchModelRows(async()=>Response.json({data:items}),"fixture",protocol);
  const rows=await list("responses");
  for (const protocol of ["messages","openai"]) assert.deepEqual(await list(protocol),rows);
  assert.deepEqual((await list("genai")).map(r=>r.id),["gemini-4-pro"]);
  assert.deepEqual(rows.map(r=>r.id),["gpt-6.1-astra","gpt-6.9-astra","gpt-6.10-astra",
    "gpt-6.11-astra","gpt-6.12-astra","gpt-6.10-mini","claude-opus-5-9","claude-opus-5-10",
    "claude-sonnet-5-10","gemini-4-pro"]);
  const byId=Object.fromEntries(rows.map(r=>[r.id,r]));
  assert.equal(byId["gpt-6.10-astra"].context,128000);
  assert.deepEqual(byId["gpt-6.10-astra"].efforts,["low","high"]);
  assert.equal(byId["gpt-6.12-astra"].context,32000);
  assert.deepEqual(byId["gpt-6.12-astra"].efforts,[]);
  assert.equal(byId["gpt-6.10-mini"].context,undefined);
  assert.equal(byId["claude-opus-5-10"].context,256000);
  assert.equal(byId["claude-sonnet-5-10"].context,undefined);
  const other=await list("responses",[{id:"gpt-6.10-astra"},{id:"gpt-6.13-astra"}]);
  assert.equal(other[1].context,undefined);
  assert.deepEqual(other[1].efforts,[]);
  const keys=["main","second","third"];
  const routes=groups=>mergeModelGroups(keys,groups).routes;
  assert.equal(routes([rows,other,other]).get("gpt-6.10-astra").key,"main");
  assert.equal(routes([rows,other,other]).get("gpt-6.13-astra").key,"second");
  assert.equal(routes([rows,[],other]).get("gpt-6.13-astra").key,"third");
  assert.equal(routes([[],other,other]).get("gpt-6.13-astra").key,"second");
  const known=[];
  mergeModelGroups(keys,[rows,other,other],known);
  assert.equal(mergeModelGroups(keys,[rows,[],other],known).routes.has("gpt-6.13-astra"),false);
  assert.equal(mergeModelGroups(keys,[[],other,other],known).routes.has("gpt-6.10-astra"),false);
  assert.equal(mergeModelGroups(keys,[rows,other,other],known).routes.get("gpt-6.13-astra").key,"second");
});

test("shared discovery stops an oversized chunked response without reading the remainder", async()=>{
  let cancelled=false,reads=0;
  const body=new ReadableStream({
    pull(c){ if (++reads>3) c.close(); else c.enqueue(new Uint8Array(600000)); },
    cancel(){ cancelled=true; },
  });
  await assert.rejects(fetchModelRows(async()=>new Response(body),"fixture","messages"),/discovery/);
  assert.equal(cancelled,true);
});

test("managed directories use the same pinned HTTPS lookup for all desktop clients", async t=>{
  const shared=require("../crates/adapters/shared/portal-main-helpers.cjs");
  const {Readable}=require("node:stream"),{EventEmitter}=require("node:events");
  const endpoint="https://gateway.example.test/v1/models";
  const addresses=[{family:4,address:"198.18.0.28"},{family:4,address:"198.19.1.10"}];
  let lookups=0;
  const load=id=>{
    if(id==="node:dns") return {lookup(host,opts,cb){
      assert.equal(host,"gateway.example.test");
      assert.equal(opts.all,true);
      lookups++;
      cb(null,addresses);
    }};
    if(id==="node:https") return {request(url,opts,cb){
      assert.equal(String(url),endpoint);
      assert.equal(opts.rejectUnauthorized,true);
      assert.equal(opts.method,"GET");
      assert.equal(opts.agent,false);
      const req=new EventEmitter();
      req.end=()=>opts.lookup(new URL(url).hostname,{all:true},(error,rows)=>{
        if(error) return req.emit("error",error);
        assert.deepEqual(rows,addresses);
        const res=Readable.from([Buffer.from(JSON.stringify({data:[{id:"gemini-4-hydrogen"}]}))]);
        cb(Object.assign(res,{headers:{},statusCode:200}));
      });
      return req;
    }};
    return require(id);
  };
  const deadlines=[];
  t.mock.method(AbortSignal,"timeout",ms=>{ deadlines.push(ms);return new AbortController().signal; });
  const read=protocol=>shared.fetchModelRows(undefined,"fixture-group",protocol,endpoint,load);
  for(const protocol of ["openai","genai","messages","responses"])
    assert.equal((await read(protocol))[0].id,"gemini-4-hydrogen");
  assert.deepEqual(deadlines,[16000,16000,8000,8000]);
  assert.equal(lookups,4);
  // A proxy DNS answer does not authorize an IP literal or a private peer.
  assert.equal(shared.modelOrigin("https://198.18.0.28/v1/models"),null);
  await assert.rejects(shared.pinnedJsonRequest(load,endpoint,{}),/address/);
  for(const item of [{family:4,address:"10.0.0.1"},{family:4,address:"127.0.0.1"},
    {family:6,address:"::1"},{family:6,address:"198.18.1.3"}]){
    addresses[1]=item;
    await assert.rejects(read("openai"),/address/);
  }
});

test("model discovery pins DNS and reads the actual decoded byte count", async () => {
  const { pinnedJsonRequest, localGatewayUrl } = require("../crates/adapters/shared/portal-main-helpers.cjs");
  for (const url of ["http://2130706433:82", "http://127.0.0.2", "http://[::ffff:127.0.0.1]",
      "http://localhost:", "http://localhost:0", "http://localhost:65536", "http://demo.localhost",
      "http://user@localhost", "http://localhost?q", "http://localhost#f", "http://127.1"]) {
    assert.equal(localGatewayUrl(url), null, url);
  }
  let calls = 0;
  const injected = id => {
    if (id === "node:dns") return {lookup(host, opts, cb) {
      calls++;
      cb(null,[{family:4,address:"127.0.0.1"}]);
    }};
    return require(id);
  };
  await assert.rejects(pinnedJsonRequest(injected, "https://api.example.test/v1/models",
    {headers:{Authorization:"Bearer fixture"},signal:AbortSignal.timeout(5000)}), /address/);
  assert.equal(calls, 1);
  const http = require("node:http");
  const server = http.createServer((req, res) => {
    if (req.url === "/redirect") return res.writeHead(307,{Location:"/ok"}).end();
    if (req.url === "/escape") return res.writeHead(307,{Location:"http://localhost:1/"}).end();
    if (req.url === "/ok") return res.end(JSON.stringify({key:req.headers.authorization}));
    res.writeHead(200,{"Content-Encoding":"gzip"});
    res.write(require("node:zlib").gzipSync(Buffer.alloc(1048577)));
    res.end();
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  const probe = path=>pinnedJsonRequest(require, "http://127.0.0.1:"+server.address().port+path,
    {headers:{Authorization:"Bearer local"},signal:AbortSignal.timeout(5000), allowLocal:true});
  try {
    assert.deepEqual(await probe("/redirect"), {key:"Bearer local"});
    await assert.rejects(probe("/escape"),/redirect/);
    await assert.rejects(probe("/bytes"),/discovery/);
  } finally {server.close();}
});

test("managed model ownership survives offline launch, key rotation, unsafe storage and overlapping IDs", async t => {
  const source = loadPortalMainSource("../crates/adapters/claude/src/portal/models.cjs");
  const create = new Function("require", source + "\nreturn __ccaCreateClaudeModels;")(require);
  const root = fs.mkdtempSync(path.join(os.tmpdir(),"cca-model-scope-"));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const origin="https://models.example.test";
  const modelEndpoint=origin+"/v1/models";
  let primary="first-key", calls=0, now=Date.now();
  t.mock.method(Date,"now",()=>now);
  const start=()=>create({root:()=>root, profile:()=>({}), matchesPrimary:async key=>key===primary,
    modelEndpoint, schema:'behavesAs:z.enum(["claude-sonnet-8-1","claude-sonnet-8-11","claude-sonnet-8-2"]),maxEffort:z.enum(["low","medium","high"])',
    storage:{isEncryptionAvailable:()=>true,encryptString:s=>Buffer.from(s),decryptString:b=>b.toString()},
    request:async(url,{headers})=>{
      assert.equal(url,modelEndpoint);
      if (++calls===1) throw Error("offline");
      return Response.json({data:[{id:"gpt-6.1"},...(headers.Authorization==="Bearer second-key"?[{id:"gemini-4-pro"}]:[])]});
    }});
  const app=start();
  const creds=()=>({provider:"gateway",baseUrl:origin,apiKey:primary,models:[]});
  const original=creds();
  await app.discover(original);
  assert.equal(calls,1);
  now+=16000;
  await app.discover(original);
  assert.equal(original.models[0].behavesAs,"claude-sonnet-8-11");
  const trusted=()=>true;
  const status=await app.groups({op:"status"},trusted);
  assert.equal((await app.groups({op:"add",revision:status.revision,key:"second-key"},trusted)).changed,true);
  const reboot=start();
  await reboot.discover(creds());
  const env={ANTHROPIC_BASE_URL:origin,ANTHROPIC_API_KEY:primary,
    ANTHROPIC_CUSTOM_HEADERS:"X-App: first-key-ID\nAuthorization: Bearer first-key\nx-api-key: first-key\nOther: first-key"};
  const routed=reboot.options({model:"gemini-4-pro",env}).env;
  assert.equal(routed.ANTHROPIC_API_KEY,"second-key");
  assert.equal(routed.ANTHROPIC_CUSTOM_HEADERS,"X-App: first-key-ID\nAuthorization: Bearer second-key\nx-api-key: second-key\nOther: first-key");
  primary="rotated-key";
  const fresh=creds();
  await reboot.discover(fresh);
  assert.deepEqual(fresh.models.map(m=>m.name),["gpt-6.1"]);
  assert.equal(reboot.allows("gemini-4-pro"),false);
  const next=await reboot.groups({op:"status"},trusted);
  assert.deepEqual(next.groups,[]);
  assert.equal((await reboot.groups({op:"add",key:"other-key",revision:next.revision},trusted)).changed,true);
  primary="first-key";
  const again=start();
  await again.discover(creds());
  assert.equal(again.allows("gemini-4-pro"),true);
  const store=path.join(root,"cca-model-groups.bin");
  assert.ok(fs.existsSync(store));
  fs.writeFileSync(store,"damaged");
  const corrupt=start();
  const safe=creds();
  await corrupt.discover(safe);
  assert.deepEqual(safe.models.map(m=>m.name),["gpt-6.1"]);
  assert.ok((await corrupt.groups({op:"status"},trusted)).error);
  assert.equal(fs.readFileSync(store,"utf8"),"damaged");
});

test("an outage cannot teach the next retry that a new model belongs to another key", async t=>{
  const root=fs.mkdtempSync(path.join(os.tmpdir(),"cca-groups-retry-"));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const {createModelRouter}=require("../crates/adapters/shared/portal-main-helpers.cjs");
  const electron={app:{getPath:()=>root},safeStorage:{isEncryptionAvailable:()=>true,
    encryptString:s=>Buffer.from(s),decryptString:b=>b.toString()}};
  const baseUrl="https://synthetic.example";
  const route={baseUrl,protocol:"messages",token:"first-key"};
  let offline=false;
  const start=()=>createModelRouter(require,"claude",electron,async (_,init)=>{
    if (init.headers.Authorization==="Bearer first-key") {
      if (offline) return new Response(null,{status:502});
      return Response.json({data:[{id:"gpt-6"}]});
    }
    return Response.json({data:[{id:"gemini-4"},...(offline ? [{id:"gpt-7"}] : [])]});
  },baseUrl+"/v1/models","Synthetic");
  const editor=start();
  const {revision}=await editor.groups({op:"status"},async()=>route);
  const added=await editor.groups({op:"add",key:"backup-key",revision},async()=>route);
  assert.equal(added.changed,true);
  offline=true;
  for (const attempt of [1,2,3]) {
    const catalog=await start().active(route);
    assert.equal(catalog.routes.has("gpt-7"),false,"unconfirmed model on retry "+attempt);
    assert.equal(catalog.routes.get("gemini-4")?.index,1);
  }
});

test("legacy groups migrate only for their owner and never authorize unknown fallback IDs", async t=>{
  const root=fs.mkdtempSync(path.join(os.tmpdir(),"cca-legacy-groups-"));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const {createModelRouter}=require("../crates/adapters/shared/portal-main-helpers.cjs");
  const electron={app:{getPath:()=>root},safeStorage:{isEncryptionAvailable:()=>true,
    encryptString:s=>Buffer.from(s),decryptString:b=>b.toString()}};
  const old = path.join(root,"cca-synthetic-groups.bin");
  const owner = require("node:crypto").createHash("sha256").update("primary-key").digest("hex");
  const data = JSON.stringify({owner,keys:["backup-key"]});
  fs.writeFileSync(old,data);
  const baseUrl = "https://synthetic.example";
  const router = createModelRouter(require,"claude",electron,async (_,init)=>
      init.headers.Authorization === "Bearer backup-key" ? Response.json({data:[{id:"gpt-6"}]}) :
      new Response(null,{status:502}),baseUrl+"/v1/models","Synthetic");
  const route = {baseUrl,protocol:"messages",token:"another-key"};
  assert.equal((await router.active(route)).groups.length,1);
  const file = path.join(root,"cca-model-groups.bin");
  assert.equal(fs.existsSync(file),false);
  route.token = "primary-key";
  const catalog = await router.active(route);
  assert.equal(catalog.groups.length,2);
  assert.equal(catalog.routes.has("gpt-6"),false);
  assert.equal(fs.existsSync(file),true);
  assert.equal(fs.readFileSync(old,"utf8"),data);
  const other=fs.mkdtempSync(path.join(os.tmpdir(),"cca-unsafe-groups-"));
  t.after(()=>fs.rmSync(other,{recursive:true,force:true}));
  const link = path.join(root,"unsafe");
  fs.symlinkSync(other,link,"junction");
  electron.app.getPath=()=>link;
  const unsafe = await router.groups({op:"status"},async()=>route);
  assert.ok(unsafe.error);
  assert.deepEqual(fs.readdirSync(other),[]);
});

test("all desktop adapters keep primary discovery when secure storage is incomplete", async t => {
  const {createModelRouter}=require("../crates/adapters/shared/portal-main-helpers.cjs");
  const root=fs.mkdtempSync(path.join(os.tmpdir(),"cca-optional-storage-"));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const baseUrl="https://synthetic.example";
  for(const [client,protocol] of [["claude","messages"],["codex","responses"],["antigravity","openai"]]) {
    const route={baseUrl,protocol,token:"test-primary"};
    for(const safeStorage of [
      {isEncryptionAvailable:()=>true,encryptString:()=>assert.fail()},
      {isEncryptionAvailable:()=>true, get decryptString(){throw Error("unavailable")}},
      {isEncryptionAvailable:()=>Promise.resolve(true),encryptString:()=>assert.fail(),decryptString:()=>assert.fail()},
    ]) {
      const load=id=>{if (id.endsWith(".node"))throw Error("no optional native binding");return require(id)};
      const router=createModelRouter(load,client,{app:{getPath:()=>root},safeStorage},
        async()=>Response.json({data:[{id:"gpt-6-sol"}]}),baseUrl+"/v1/models","Synthetic");
      assert.equal((await router.active(route)).routes.get("gpt-6-sol").index,0);
      assert.match((await router.groups({op:"status"},async()=>route)).error,/加密/);
      assert.deepEqual(fs.readdirSync(root),[]);
    }
  }
});

test("Claude managed picker discovers once, isolates group edits and switches idle sessions by credential", async t => {
  const source = loadPortalMainSource("../crates/adapters/claude/src/portal/models.cjs");
  const create = new Function("require", source + "\nreturn __ccaCreateClaudeModels;")(require);
  const root = fs.mkdtempSync(path.join(os.tmpdir(),"cca-picker-"));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const host = "https://models.example.test";
  const trusted = () => true;
  const auth = [];
  const creds = () => ({provider:"gateway",apiKey:"primary",baseUrl:host,models:[{name:"gpt-6.3-astra"}]});
  const start = (unavailable, extra=[], schema) => create({
    modelEndpoint:host+"/v1/models",schema,
    root:()=>root,profile:()=>({}),matchesPrimary:async key=>key==="primary",
    storage:{isEncryptionAvailable:trusted,encryptString:s=>Buffer.from(s),decryptString:b=>b.toString()},
    request:async (url,options)=>{
      assert.equal(url,host+"/v1/models");
      assert.equal(options.redirect,"error");
      const key=options.headers.Authorization;
      auth.push(key);
      const failure=typeof unavailable==="function" ? unavailable() : unavailable;
      if (key==="Bearer "+failure) return new Response(null,{status:503});
      const data = [{id:"gpt-6.3-astra"},{id:"gpt-image-1"},{id:"not a model"},{id:"gemini-4-video"},
        {id:"gpt-6.3-review"},{id:"gemini-4-live"},{id:"gpt-6.4-"+key.slice(7)}];
      if(key==="Bearer secondary") data.push({id:failure==="delisted"?"gemini-4-hydrogen":"gemini-4-carbon",context_window:128000});
      else data.push({id:"gpt-6.4-astra"},{id:"claude-opus-5-6"},...extra);
      return Response.json({data});
    }
  });
  const first = start(), c = creds();
  await first.discover({...c,baseUrl:host+".example"});
  await first.discover({...c,apiKey:"not-owned"});
  assert.equal(auth.length,0);
  await Promise.all([first.discover(c),first.discover(c)]);
  assert.equal(auth.length,1);
  assert.deepEqual(c.models.map(m=>m.name),["gpt-6.3-astra","gpt-6.4-astra","claude-opus-5-6"]);
  assert.equal(c.models[2].behavesAs,undefined);
  const {revision}=await first.groups({op:"status"},trusted);
  const add = {op:"add",key:"secondary",revision};
  assert.equal(await first.groups(add,()=>false),undefined);
  assert.ok((await first.groups({...add,key:"primary"},trusted)).error);
  const saved = await first.groups(add,trusted);
  assert.ok(saved.changed);
  assert.ok(!JSON.stringify(saved).includes("secondary"));
  assert.ok((await first.groups(add,trusted)).error);
  assert.equal(first.allows("gemini-4-carbon"),false);
  const next = start(), d = creds(), config = {models:{list:d.models}};
  await next.discover(d);
  assert.equal(next.settings(config,{managesProviderRouting:true}).models.list.length,4);
  assert.equal(config.models.list.length,1);
  assert.equal(d.models[3].maxEffort,undefined);
  await t.test("repeated discovery keeps the native SDK list bound to the same managed profile",async()=>{
    const app=start(), a=creds(), b=creds();
    const original=a.models, second=b.models, target={managesProviderRouting:true};
    const view=list=>app.settings({models:{list}},target).models.list;
    await app.discover(a);
    await app.discover(b);
    assert.equal(view(original),b.models);
    assert.equal(view(second),b.models);
    const unseen=creds().models;
    assert.equal(view(unseen),unseen);
    assert.equal(app.settings({models:{list:original}},{}).models.list,original);
    original.push({name:"unrelated"});
    assert.equal(view(original),original);
    const other={...creds(),models:[{name:"claude-opus-5-6"}]};
    await app.discover(other);
    assert.equal(view(second),second);
    await app.discover({provider:"subscription"});
    await app.discover(creds());
    assert.equal(view(second),second);
  });
  await t.test("overlapping discovery preserves each caller's model preferences", async () => {
    const app = start(), a = creds(), b = creds();
    b.models = [{name:"claude-opus-5-6", labelOverride:"My choice"}];
    const expected = structuredClone(b.models);
    await Promise.all([app.discover(a), app.discover(b)]);
    assert.equal(a.models[0].name, "gpt-6.3-astra");
    assert.deepEqual(b.models[0], expected[0]);
  });
  await t.test("native edits on the first observed model list remain authoritative", async () => {
    const app = start();
    const current = creds(), original = current.models;
    await app.discover(current);
    original[0].labelOverride = "Changed in Desktop";
    const config = {models:{list:original}};
    assert.equal(app.settings(config, {managesProviderRouting:true}), config);
    await app.discover({provider:"subscription"});
    const native = {model:"gemini-4-carbon",env:{ANTHROPIC_BASE_URL:host,ANTHROPIC_API_KEY:"primary"}};
    assert.equal(app.options(native), native);
    assert.equal(app.probeModels(current.models), current.models);
  });
  await t.test("older published lists retain their health-check scope and never become saved capability overrides", async t => {
    let now = Date.now();
    t.mock.method(Date, "now", () => now);
    const extra = [{id:"gpt-6-mini", reasoning_efforts:["low","medium","high"]}];
    const schema = 'behavesAs:z.enum(["claude-sonnet-5"]),maxEffort:z.enum(["low","medium","high"])';
    const app = start(null,extra,schema), a = creds(), b = creds();
    await app.discover(a);
    await app.discover(b);
    assert.equal(app.probeModels(a.models).some(row => row.name === "gemini-4-carbon"), false);
    assert.equal(a.models.find(row => row.name === "gpt-6-mini").maxEffort, "high");
    extra[0].reasoning_efforts = ["low"];
    now += 300000;
    await app.discover(a);
    assert.equal(a.models.find(row => row.name === "gpt-6-mini").maxEffort, "low");
  });
  await t.test("concurrent callers never share mutable projected models", async () => {
    const app = start(null,[{id:"gpt-6-mini"}]);
    const a = creds(), b = creds();
    await Promise.all([app.discover(a),app.discover(b)]);
    const row = input => input.models.find(m=>m.name==="gpt-6-mini");
    assert.notEqual(row(a),row(b));
    row(a).labelOverride="A only";
    assert.equal(row(b).labelOverride,undefined);
    const c = creds();
    await app.discover(c);
    assert.equal(row(c).labelOverride,undefined);
  });
  await t.test("native label edits never pin stale generated capabilities across TTL refreshes", async t => {
    let now = Date.now();
    t.mock.method(Date, "now", () => now);
    const extra = [{id:"gpt-6-mini",reasoning_efforts:["low","medium","high"]},
      {id:"claude-opus-6",context_window:1000000}];
    const schema = 'behavesAs:z.enum(["claude-sonnet-5"]),maxEffort:z.enum(["low","medium","high"]),supports1m:F(C().optional().catch(void 0)),labelOverride:F(x().trim().optional())';
    const app = start(null,extra,schema), input = creds();
    await app.discover(input);
    const row = id=>input.models.find(m=>m.name===id);
    const gpt = ()=>row("gpt-6-mini"), claude = ()=>row("claude-opus-6");
    assert.equal(gpt().maxEffort,"high");
    assert.equal(claude().supports1m,true);
    gpt().labelOverride="My own name";
    gpt().preferences={custom:true};
    claude().labelOverride="Keep this name too";
    extra[0].reasoning_efforts=["low"];
    extra[1].context_window=128000;
    now+=300000;
    await app.discover(input);
    assert.equal(gpt().labelOverride,"My own name");
    assert.deepEqual(gpt().preferences,{custom:true});
    assert.equal(claude().labelOverride,"Keep this name too");
    assert.equal(gpt().maxEffort,"low");
    assert.equal(claude().supports1m,false);
    const previous = gpt();
    previous.preferences.custom=false;
    delete previous.labelOverride;
    extra[0].reasoning_efforts=[];
    now+=300000;
    await app.discover(input);
    previous.preferences.custom=true;
    assert.equal(gpt().labelOverride,undefined);
    assert.deepEqual(gpt().preferences,{custom:false});
    assert.equal(gpt().maxEffort,undefined);
    assert.equal(gpt().behavesAs,undefined);
    assert.equal(claude().labelOverride,"Keep this name too");
    assert.equal(input.models[0].name,"gpt-6.3-astra");
    // A preference can further restrict a capability. A temporarily smaller
    // gateway limit cannot overwrite the preference for the next refresh.
    gpt().maxEffort="medium";
    claude().supports1m=true;
    extra[0].reasoning_efforts=["low"];
    now+=300000;
    await app.discover(input);
    assert.equal(gpt().maxEffort,"low");
    assert.equal(claude().supports1m,false);
    extra[0].reasoning_efforts=["low","medium","high"];
    extra[1].context_window=1000000;
    now+=300000;
    await app.discover(input);
    assert.equal(gpt().maxEffort,"medium");
    assert.equal(claude().supports1m,true);
    assert.equal(gpt().labelOverride,undefined);
    assert.deepEqual(gpt().preferences,{custom:false});
  });
  await t.test("rediscovery preserves a native edit to its current display list", async () => {
    const app = start(), input = creds();
    await app.discover(input);
    input.models[0].labelOverride = "Native choice";
    await app.discover(input);
    assert.equal(input.models[0].labelOverride, "Native choice");
  });
  await t.test("a pending discovery cannot overwrite a subscription or a replaced model preference", async () => {
    for (const replace of [
      input => { input.provider = "subscription"; },
      input => { input.models = [{name:"claude-opus-5-6"}]; },
      input => { input.models[0].labelOverride = "new selection"; },
    ]) {
      const app = start(), input = creds();
      const pending = app.discover(input);
      replace(input);
      const expected = structuredClone(input);
      await pending;
      assert.deepEqual(input, expected);
    }
  });
  // Native health checks use the primary key, even after adding more groups.
  assert.deepEqual(next.probeModels(d.models).map(row=>row.name),c.models.map(row=>row.name));
  const other = [{name:"gemini-4-carbon"}];
  assert.equal(next.probeModels(other),other);
  const catalog = [
    "gemini-4-carbon","claude-haiku-4-5","gpt-6.3-astra","claude-sonnet-5-6",
    "claude-opus-5-6","claude-opus-5-10","claude-fable-5-1","claude-haiku-5-5",
    "claude-opus-5-10[1m]","claude-fable-5-2","claude-opus-5-20251201",
  ].map(id=>({id,name:id,thinking:{effort:"medium"}}));
  const rows = next.picker(catalog);
  assert.deepEqual(rows.filter(row=>row.section==="main").map(row=>row.id),
    ["claude-fable-5-2","claude-opus-5-10","claude-sonnet-5-6","claude-haiku-5-5","gpt-6.3-astra","gemini-4-carbon"]);
  assert.ok(rows.slice(6).every(r=>r.section==="overflow"));
  assert.equal(rows.length,catalog.length);
  assert.equal(catalog[0].section,undefined);
  assert.equal(rows[5].thinking,catalog[0].thinking);
  assert.equal(next.picker([catalog[0]])[0].section,"main");
  const restricted = next.picker([
    {id:"claude-opus-6",disabled:true},
    {id:"claude-opus-5-11",section:"deprecated"},
    {id:"claude-opus-5-6-20261201"},
    {id:"claude-opus-5-6"},
    {id:"claude-opus-5-6-20261210"},
  ]);
  assert.deepEqual(restricted.filter(row=>row.section==="main").map(row=>row.id),["claude-opus-5-6"]);
  assert.equal(restricted.find(row=>row.disabled).section,"overflow");
  assert.equal(restricted.find(row=>row.id==="claude-opus-5-11").section,"deprecated");
  const unknown = [{id:"external-id"}];
  assert.equal(next.picker(unknown),unknown);
  const asset = Buffer.from("unrelated bundle");
  assert.equal(next.pickerAsset("/assets/v1/c41507aab-test.js",asset),asset);
  const file = "/assets/v1/c41507aab-test.js";
  const bundled = Buffer.from('se?.models.filter(e=>e.section==="main"||e.section==="overflow"&&!Z);a.section==="overflow"&&i.id===ye&&!e?.unsupported');
  const patched = next.pickerAsset(file,bundled);
  assert.ok(patched.toString().includes('filter(e=>e.section==="main")'));
  assert.ok(patched.toString().includes('!se.models.some(row=>row.section==="main")'));
  assert.equal(next.pickerAsset(file,patched),patched);
  assert.equal(next.pickerAsset("/assets/v1/unknown.js",bundled),bundled);
  for(const [catalog,selected,flag] of [["ie","me","J"],["oe","ge","X"],["ne","de","K"]]){
    const source=bundled.toString().replace("se?.",catalog+"?.").replace("ye",selected).replace("!Z","!"+flag);
    const renamed=Buffer.from(source);
    const entry="/assets/v2/c00f01ac9-future.js";
    const adapted=next.pickerAsset(entry,renamed);
    assert.ok(adapted.toString().includes("!"+catalog+'.models.some(row=>row.section==="main")'));
    assert.ok(adapted.toString().includes('filter(e=>e.section==="main")'));
    assert.equal(next.pickerAsset(entry,adapted),adapted);
    for(const decoy of ["/*"+source+"*/","'"+source+"'",source.replace("e.section","x.section")]){
      const unsupported=Buffer.from(decoy);
      assert.equal(next.pickerAsset(entry,unsupported),unsupported);
    }
  }
  const duplicate = Buffer.concat([bundled,bundled]);
  assert.equal(next.pickerAsset(file,duplicate),duplicate);
  const env = {ANTHROPIC_BASE_URL:host,ANTHROPIC_AUTH_TOKEN:"primary"};
  const sdk = model=>next.options({model,env}).env;
  const effortSchema='maxEffort:z.enum(["low","medium","high","xhigh","max"])';
  await t.test("capability detection follows the field schema independently of Desktop hook compatibility",async()=>{
    // Representative minified field signatures only. The installer separately
    // requires a complete set of hooks before enabling model integration.
    const field=(wrap,string,label,check)=>
      `behavesAs:${wrap}(${string}().trim().refine((e=>!${check}.test(e))).transform((e=>e||void 0)).optional().catch(void 0),{label:${label}({defaultMessage:"Claude model behind this ID",id:"label"}),mono:!0,placeholder:${label}({defaultMessage:"claude-sonnet-5",id:"example"})})`;
    for (const [shape,schema,expected] of [
      ["19.9903.1",field("L","S","H","Tx"),"claude-sonnet-5"],
      ["new field example",field("W","StringField","Translate","deny").replace("claude-sonnet-5","claude-opus-9-1"),"claude-opus-9-1"],
      ["referenced enum", 'const kinds = ["claude-sonnet-8-1", "claude-opus-9-3"];const options={behavesAs:z.enum(kinds)}',"claude-opus-9-3"],
      ["fake declaration in a comment", '/*behavesAs:z.enum(["claude-opus-99"])*/ ',undefined],
      ["non-literal declaration", 'behavesAs:z.enum(["claude-opus-9",...unknown])',undefined],
      ["20.3155.1",field("F","x","B","Qy"),"claude-sonnet-5"],
      ["JSON enum",'{"behavesAs":{"enum":["claude-sonnet-4-6","claude-sonnet-4-7"]}}',"claude-sonnet-4-7"],
      ["unknown field with unrelated example",'behavesAs:custom(),'+field("F","x","B","Qy").replace("behavesAs","alias"),undefined],
    ]) {
      const app=start(null,[],schema+","+effortSchema), input=creds();
      await app.discover(input);
      for (const [id,max,key] of [["gpt-6.3-astra","max","primary"],["gemini-4-carbon","high","secondary"]]) {
        const row=input.models.find(m=>m.name===id);
        assert.equal(row.behavesAs,expected,shape);
        assert.equal(row.maxEffort,expected ? max : undefined,shape);
        const options=app.options({env,model:id,effort:max});
        assert.equal(options.model,id,shape);
        assert.equal(options.env.ANTHROPIC_AUTH_TOKEN,key,shape);
      }
    }
  });
  await t.test("Desktop's free text capability field enables native effort without renaming the model",async()=>{
    const schema='behavesAs:F(x().trim().refine((e=>!Qy.test(e))).transform((e=>e||void 0)).optional().catch(void 0),{label:B({defaultMessage:"Claude model behind this ID"}),mono:!0,placeholder:B({defaultMessage:"claude-sonnet-5",id:"example"})})';
    const extra=[
      {id:"gemini-4-hydrogen"},{id:"gemini-4-neon"},{id:"gemini-4-helium"},
      {id:"gpt-6-empty",reasoning_efforts:[]},{id:"gpt-6-disabled",supports_thinking:false},
      {id:"gpt-6-limited",reasoning_efforts:["medium","low"]},
      {id:"gpt-6-gaps",reasoning_efforts:["low","high"]},
      {id:"gpt-6-unavailable",reasoning_efforts:["none","minimal"]},
    ];
    const app=start(null,extra,schema+","+effortSchema), input=creds();
    await app.discover(input);
    const row=id=>input.models.find(m=>m.name===id);
    for (const [id,max] of Object.entries({
      "gpt-6.3-astra":"max","gemini-4-hydrogen":"xhigh","gemini-4-helium":"xhigh",
      "gemini-4-neon":"xhigh","gemini-4-carbon":"high","gpt-6-limited":"medium","gpt-6-gaps":"low",
    })) {
      assert.equal(row(id).behavesAs,"claude-sonnet-5",id);
      assert.equal(row(id).maxEffort,max,id);
      const options=app.options({env,model:id,effort:max});
      assert.equal(options.model,id);
      assert.equal(options.effort,max);
      assert.equal(options.env.ANTHROPIC_AUTH_TOKEN,id==="gemini-4-carbon"?"secondary":"primary");
    }
    for (const id of ["gpt-6-disabled","gpt-6-empty","gpt-6-unavailable","claude-opus-5-6"]) {
      assert.equal(row(id).behavesAs,undefined,id);
      assert.equal(row(id).maxEffort,undefined,id);
    }
    for (const other of [undefined,schema.replace("behavesAs","other"),schema.replace("claude-sonnet-5","arbitrary")]) {
      const unknown=creds();
      await start(null,[],other).discover(unknown);
      assert.equal(unknown.models[0].behavesAs,undefined);
    }
  });
  await t.test("host enums cap the native effort menu independently from labels and 1M variants",async()=>{
    const alias='behavesAs:z.enum(["claude-sonnet-5"])';
    const fields='labelOverride:F(x().trim().optional()),supports1m:F(C().optional().catch(void 0))';
    const linked='const $v=["low","medium","high","xhigh"],other=["low","medium","high","xhigh","max"];maxEffort:F(f2($v).optional().catch("low"),{label:foo})';
    for (const [definition,want] of [
      [linked,"xhigh"],[linked.replaceAll("$v","Tb"),"xhigh"],
      ['"maxEffort":{"enum":["low","medium"]}',"medium"],
      [linked.replace("xhigh","unknown"),undefined],[linked.replace("f2($v)","f2(missing)"),undefined],
      [linked+';$v=["low"]',undefined],[effortSchema+","+effortSchema,undefined],
      [effortSchema+","+alias,undefined],["",undefined],
    ]) {
      const app=start(null,[{id:"claude-opus-6",context_window:1000000}],alias+","+fields+","+definition);
      const input=creds();
      await app.discover(input);
      const gpt=input.models[0];
      assert.equal(gpt.maxEffort,want,definition);
      assert.equal(gpt.behavesAs,want ? "claude-sonnet-5" : undefined,definition);
      assert.equal(gpt.labelOverride,"GPT 6.3 Astra");
      assert.equal(input.models.find(m=>m.name==="claude-opus-6").supports1m,true);
      assert.equal(app.options({model:"gemini-4-carbon",env}).env.ANTHROPIC_AUTH_TOKEN,"secondary");
    }
  });
  await t.test("unknown picker, SDK or session shapes never reroute a known secondary model to the primary",async()=>{
    const model="gemini-4-carbon";
    const item={id:model};
    for (const rows of [[item,null],[item,{name:model}],[{...item,section:"pinned"}]])
      assert.equal(next.picker(rows),rows);
    const options={env,model,resume:"id"};
    assert.equal(next.settings(null,{}),null);
    assert.equal(next.options(undefined),undefined);
    assert.equal(next.manualDefault(null),false);
    assert.throws(()=>next.options({...options,model:{id:model}}),/密钥分组/);
    for (const headers of [{"x-api-key":"primary"},"Authorization: Bearer other","X-Api-Key: "])
      assert.throws(()=>next.options({...options,env:{...env,ANTHROPIC_CUSTOM_HEADERS:headers}}),/自定义请求头/);
    const env2={...env,ANTHROPIC_CUSTOM_HEADERS:"X-Api-Key : primary\r\nOther: keep"};
    assert.equal(next.options({...options,env:env2}).env.ANTHROPIC_CUSTOM_HEADERS,"X-Api-Key : secondary\r\nOther: keep");
    assert.equal(env2.ANTHROPIC_CUSTOM_HEADERS,"X-Api-Key : primary\r\nOther: keep");
    const prior={model:"gpt-6.3-astra",query:{}};
    await assert.rejects(next.switching({},"id",prior,model),/安全切换/);
    await assert.rejects(next.switching({},"id",prior,{id:model}),/会话模型/);
    assert.deepEqual(prior,{model:"gpt-6.3-astra",query:{}});
    const app=start(), future={...creds(),models:{list:[item]}};
    await app.discover(creds());
    assert.equal(app.allows(model),true);
    await app.discover(future);
    assert.deepEqual(future.models,{list:[item]});
    assert.equal(app.allows(model),false);
    await app.discover(creds());
    assert.equal(app.options(options).env.ANTHROPIC_AUTH_TOKEN,"secondary");
  });
  await t.test("small explicit windows and disabled thinking override Claude compatibility defaults",async()=>{
    const model="gemini-4-small", initial=creds();
    const small=start(null,[{id:model,context_length:32000,supports_thinking:false,reasoning_efforts:["high"]}]);
    await small.discover(initial);
    assert.equal(initial.models.find(m=>m.name===model).maxEffort,undefined);
    assert.equal(small.options({model,env}).env.CLAUDE_CODE_MAX_CONTEXT_TOKENS,"32000");
    const user={...env,CLAUDE_CODE_MAX_CONTEXT_TOKENS:"16000"};
    assert.equal(small.options({model,env:user}).env.CLAUDE_CODE_MAX_CONTEXT_TOKENS,"16000");
  });
  await t.test("Claude native rediscovery uses shared TTLs and never falls through to the primary on a delisted model",async t=>{
    let now=Date.now(), fault;
    t.mock.method(Date,"now",()=>now);
    const app=start(()=>fault), initial=creds(), model="gemini-4-carbon";
    await app.discover(initial);
    const before=auth.length;
    const key=()=>app.options({model,env}).env.ANTHROPIC_AUTH_TOKEN;
    fault="secondary";
    now+=299999;
    await app.discover(initial);
    assert.equal(auth.length,before);
    assert.equal(key(),"secondary");
    now++;
    await Promise.all([app.discover(initial),app.discover(initial)]);
    assert.equal(auth.length,before+2);
    assert.throws(key,/不完整/);
    assert.equal(initial.models.some(m=>m.name===model),false);
    fault=undefined;
    now+=15000;
    await app.discover(initial);
    assert.equal(auth.length,before+3);
    assert.equal(key(),"secondary");
    now+=300000;
    fault="delisted";
    await app.discover(initial);
    assert.throws(key,/已不可用/);
    assert.ok(initial.models.some(m=>m.name==="gemini-4-hydrogen"));
    assert.equal(initial.models.some(m=>m.name===model),false);
    await assert.rejects(app.switching({ccaPause:()=>assert.fail("paused")}, "id",
      {model:"gpt-6.3-astra",query:{}},model),/已不可用/);
    // With the primary offline, an unconfirmed secondary ID is excluded.
    // The original native preference must not reappear as a usable route.
    const isolated=start("primary"), stale=creds();
    await isolated.discover(stale);
    assert.deepEqual(stale.models,[]);
    assert.throws(()=>isolated.options({model:"gpt-6.3-astra",env}),/不完整/);
    fault=undefined;
    now+=300000;
    await app.discover(initial);
    assert.equal(key(),"secondary");
  });
  await t.test("TTL ownership changes do not reclassify an already running SDK query", async t => {
    let now = Date.now();
    t.mock.method(Date, "now", () => now);
    const from = "gemini-4-carbon", to = "gemini-4-helium";
    const extra = [{id:to, context_window:128000}];
    let phase;
    const app = start(() => phase, extra), input = creds();
    await app.discover(input);
    const messages = [{role:"user", content:"fixture"}];
    const bound = app.options({model:from, env, effort:"medium", resume:"session", messages});
    assert.equal(bound.env.ANTHROPIC_AUTH_TOKEN, "secondary");
    const old = {model:from, query:bound};
    const opaque = {model:from, query:{}};
    extra.push({id:from, context_window:128000});
    now += 300000;
    await app.discover(input);
    const fresh = app.options({model:from, env, effort:"medium", resume:"another"});
    assert.equal(fresh.env.ANTHROPIC_AUTH_TOKEN, "primary");
    assert.equal(bound.env.ANTHROPIC_AUTH_TOKEN, "secondary");
    const unchanged = {model:from, query:fresh};
    const noPause = {ccaPause:()=>assert.fail("same binding must not pause")};
    await app.switching(noPause, "another", unchanged, to);
    assert.equal(unchanged.query, fresh);
    await assert.rejects(app.switching(noPause, "session", {...old,isRunning:true}, to), /当前回复/);
    await assert.rejects(app.switching({}, "session", old, to), /安全切换/);
    let paused = 0;
    for (const session of [old, opaque]) {
      const deps = {ccaPause:async id => {
        assert.equal(id, "session");
        paused++;
        session.query = null;
      }};
      await app.switching(deps, "session", session, to);
      assert.equal(session.query, null);
    }
    assert.equal(paused, 2);
    const resumed = app.options({model:to, env, effort:bound.effort, resume:bound.resume, messages:bound.messages});
    assert.equal(resumed.env.ANTHROPIC_AUTH_TOKEN, "primary");
    assert.equal(resumed.messages, messages);
    assert.equal(resumed.resume, "session");
    assert.equal(resumed.effort, "medium");
    await app.switching(noPause, "session", {model:to,query:resumed}, from);
    phase = "delisted";
    now += 300000;
    await app.discover(input);
    const alsoSecondary = "gemini-4-hydrogen";
    assert.equal(app.options({model:alsoSecondary,env}).env.ANTHROPIC_AUTH_TOKEN,"secondary");
    // A separate old query is already on the destination key. Fresh catalog
    // ownership of its source ID must not cause an unnecessary pause either.
    for (const query of [{env:bound.env}, {options:bound}]) {
      await app.switching(noPause, "parallel", {model:from,query}, alsoSecondary);
    }
  });
  await t.test("TTL window changes compare the bound SDK window without ignoring smaller user caps", async t => {
    let now = Date.now();
    t.mock.method(Date, "now", () => now);
    const from = "gpt-6-mini", to = "gpt-6-micro";
    const extra = [{id:from, context_window:256000}, {id:to, context_window:128000}];
    const app = start(null, extra), input = creds();
    await app.discover(input);
    const prior = {model:from,query:app.options({model:from, env})};
    const restricted = {model:from,query:app.options({model:from, env:{...env,CLAUDE_CODE_MAX_CONTEXT_TOKENS:"32000"}})};
    extra[0].context_window = 128000;
    now += 300000;
    await app.discover(input);
    assert.equal(prior.query.env.CLAUDE_CODE_MAX_CONTEXT_TOKENS, "256000");
    await app.switching({ccaPause:()=>assert.fail("effective window is unchanged")}, "small", restricted, to);
    await app.switching({ccaPause:async()=>{prior.query=null;}}, "wide", prior, to);
    assert.equal(prior.query, null);
  });
  for (const missing of ["primary","secondary"]) {
    await t.test("incomplete catalog never reassigns a key when missing "+missing,async()=>{
      const degraded=start(missing), initial=creds();
      await degraded.discover(initial);
      const lost=missing==="primary" ? "gpt-6.3-astra" : "gemini-4-carbon";
      const kept=missing==="primary" ? "gemini-4-carbon" : "gpt-6.3-astra";
      assert.ok(!initial.models.some(m=>m.name===lost));
      assert.ok(initial.models.some(m=>m.name===kept));
      assert.equal(degraded.options({model:kept,env}).env.ANTHROPIC_AUTH_TOKEN,missing==="primary" ? "secondary":"primary");
      assert.throws(()=>degraded.options({model:lost,env}),/分组模型列表不完整/);
      assert.equal(degraded.allows("gemini-4-carbon"),missing==="primary");
      assert.equal(sdk("gemini-4-carbon").ANTHROPIC_AUTH_TOKEN,"secondary");
    });
  }
  assert.equal(sdk("gemini-4-carbon").ANTHROPIC_AUTH_TOKEN,"secondary");
  assert.equal(sdk("gemini-4-carbon").CLAUDE_CODE_MAX_CONTEXT_TOKENS,"128000");
  assert.equal(sdk("gpt-6.3-astra").ANTHROPIC_AUTH_TOKEN,"primary");
  assert.equal(sdk("gpt-6.3-astra").CLAUDE_CODE_DISABLE_SUBAGENT_HANDBACK,"1");
  assert.equal(sdk("gemini-4-carbon").CLAUDE_CODE_DISABLE_SUBAGENT_HANDBACK,undefined);
  const explicit = {...env,CLAUDE_CODE_DISABLE_SUBAGENT_HANDBACK:"0"};
  assert.equal(next.options({model:"gpt-6.3-astra",env:explicit}).env.CLAUDE_CODE_DISABLE_SUBAGENT_HANDBACK,"0");
  const startMode = {permissionModeSource:"auto_default",model:"gpt-6.3-astra"};
  assert.equal(next.manualDefault(startMode),true);
  assert.equal(next.manualDefault({...startMode,model:"gemini-4-carbon"}),false);
  assert.equal(next.manualDefault({...startMode,model:"gpt-unknown"}),false);
  assert.equal(next.manualDefault({...startMode,permissionModeFromParent:true}),false);
  for(const source of ["global_pick","settings_default_mode","repo_settings_default_mode",undefined])
    assert.equal(next.manualDefault({...startMode,permissionModeSource:source}),false);
  assert.equal(env.ANTHROPIC_AUTH_TOKEN,"primary");
  const session = {model:"gpt-6.3-astra",query:{}};
  let paused=0;
  const deps = {ccaPause:async()=>{paused++;session.query=null;}};
  await next.switching(deps,"id",session,"gpt-6.4-astra");
  assert.equal(paused,0);
  await assert.rejects(next.switching(deps,"id",{...session,isRunning:true},"gemini-4-carbon"));
  await next.switching(deps,"id",session,"gemini-4-carbon");
  assert.equal(paused,1);
  await t.test("tool round trip after switching and native error-card retry keep the session",async()=>{
    const id = "mock-session", messages = [{role:"user",content:"read marker"}];
    const sent = [];
    const s = {model:"gpt-6.3-astra",query:{env:sdk("gpt-6.3-astra")}};
    const change = async model=>{
      await next.switching({ccaPause:async sid=>{
        assert.equal(sid,id);
        s.query=null;
      }},id,s,model);
      s.model=model;
      s.query ??= next.options({model,env,resume:id,messages});
    };
    const request = (status=200)=>{
      assert.equal(s.query.resume,id);
      assert.equal(s.query.env.CLAUDE_CODE_DISABLE_SUBAGENT_HANDBACK,s.model.startsWith("gpt-")?"1":undefined);
      sent.push([s.model,s.query.env.ANTHROPIC_AUTH_TOKEN,status,s.query.messages.length]);
    };
    await change("gemini-4-carbon");
    request();
    messages.push({role:"assistant",content:[{type:"tool_use",id:"read_1",name:"Read"}]});
    messages.push({role:"user",content:[{type:"tool_result",tool_use_id:"read_1",content:"MARKER"}]});
    request();
    request(503);
    const beforeRetry=structuredClone(messages);
    await change("gpt-6.3-astra");
    request();
    assert.deepEqual(s.query.messages,beforeRetry);
    assert.deepEqual(sent,[
      ["gemini-4-carbon","secondary",200,1],["gemini-4-carbon","secondary",200,3],
      ["gemini-4-carbon","secondary",503,3],["gpt-6.3-astra","primary",200,3],
    ]);
  });
  assert.ok((await next.groups({op:"remove",index:0,revision:saved.revision},trusted)).changed);
  const third=start();
  await third.discover(creds());
  assert.equal(third.allows("gemini-4-carbon"),false);
});

function createMockElectron({ confirmResponse = 1 } = {}) {
  const handlers = new Map();
  const openedUrls = [];
  const relaunchCalls = [];
  let quitCount = 0;
  let lastAppMenu = null;
  let lastWindowMenu = null;
  let lastTrayMenu = null;
  let lastDialog = null;

  class MockMenu {
    constructor(template) {
      this.template = template;
    }
    static buildFromTemplate(template) {
      return new MockMenu(template);
    }
    static setApplicationMenu(menu) {
      lastAppMenu = menu;
    }
  }

  class MockBrowserWindow {
    setMenu(menu) {
      lastWindowMenu = menu;
    }
  }

  class MockTray {
    setContextMenu(menu) {
      lastTrayMenu = menu;
    }
  }

  return {
    electron: {
      app: {
        getPath: (key) => (key === "userData" ? "/mock/Claude" : "/mock"),
        relaunch: (opts) => {
          relaunchCalls.push(opts);
        },
        quit: () => {
          quitCount += 1;
        },
      },
      Menu: MockMenu,
      BrowserWindow: MockBrowserWindow,
      Tray: MockTray,
      ipcMain: {
        handle: (channel, fn) => handlers.set(channel, fn),
        removeHandler: (channel) => handlers.delete(channel),
      },
      dialog: {
        showMessageBox: async (opts) => {
          lastDialog = opts;
          return { response: confirmResponse };
        },
      },
      shell: {
        openExternal: async (url) => {
          openedUrls.push(url);
        },
      },
    },
    inspect: () => ({
      handlers,
      openedUrls,
      relaunchCalls,
      quitCount,
      lastAppMenu,
      lastWindowMenu,
      lastTrayMenu,
      lastDialog,
    }),
  };
}

test("Claude portal exposes footer IPC and preserves native tray and application menus", async () => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-portal-menu-"));
  try {
    fs.mkdirSync(path.join(rootDir, "configLibrary"), { recursive: true });
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "_meta.json"),
      JSON.stringify({ appliedId: "prof-1", entries: [{ id: "prof-1", name: "Provider" }] }),
    );
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "prof-1.json"),
      JSON.stringify({
        id: "prof-1",
        name: "Provider",
        deploymentMode: "3p",
        inferenceProvider: "gateway",
        inferenceGatewayBaseUrl: "https://gateway.example.com",
        inferenceGatewayApiKey: "sk-test-fixture",
      }),
    );
    fs.writeFileSync(
      path.join(rootDir, "claude_desktop_config.json"),
      JSON.stringify({ deploymentMode: "3p", mcpServers: { demo: { command: "echo" } } }),
    );

    const { electron, inspect } = createMockElectron();
    const res = portal.installClaudePortalMain(electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      config: {
        brandName: "CCA Fixture",
        websiteUrl: "https://portal.example.com/account",
        allowModeRelaunch: true,
      },
    });
    assert.equal(res.installed, true);

    // Native menus keep their original objects while the renderer owns the footer entry.
    const tray = new electron.Tray();
    const stockTrayMenu = electron.Menu.buildFromTemplate([
      { label: "显示窗口" },
      { label: "重置窗口位置" },
      { label: "退出" },
    ]);
    tray.setContextMenu(stockTrayMenu);
    const augmentedTray = inspect().lastTrayMenu;
    assert.ok(augmentedTray);
    const trayLabels = augmentedTray.template.map((i) => i.id || i.label || i.type);
    assert.equal(trayLabels.at(-1), "退出");
    assert.equal(augmentedTray, stockTrayMenu);
    assert.equal(trayLabels.includes("cca-claude-portal-tray"), false);

    tray.setContextMenu(augmentedTray);
    assert.equal(
      inspect().lastTrayMenu.template.filter((i) => i.id === "cca-claude-portal-tray").length,
      0,
    );

    const stockAppMenu = electron.Menu.buildFromTemplate([
      { label: "文件", submenu: [{ label: "关闭" }] },
      { label: "视图", submenu: [{ label: "重新加载" }] },
    ]);
    electron.Menu.setApplicationMenu(stockAppMenu);
    const appMenu = inspect().lastAppMenu;
    assert.equal(appMenu, stockAppMenu);

    const win = new electron.BrowserWindow();
    win.setMenu(stockAppMenu);
    assert.equal(inspect().lastWindowMenu, stockAppMenu);

    const frame = { url: "app://-/index.html" };
    const event = { sender: { mainFrame: frame }, senderFrame: frame };
    const state = await inspect().handlers.get("cca-claude-portal:get-state")(event, { footerMounted: true });
    assert.equal(state.mode, "3p");
    assert.equal(state.maskedBalance, "****");
    assert.equal(state.modelGroupsEnabled, false);
    assert.equal(inspect().handlers.has("cca-claude-portal:groups"),false);
    assert.equal(appMenu.template.some(item => item.id === "cca-claude-portal-menu"), false);
    assert.equal(augmentedTray.template.some(item => item.id === "cca-claude-portal-tray"), false);
    assert.deepEqual(appMenu.template.map(item => item.label), ["文件", "视图"]);
    assert.deepEqual(augmentedTray.template.map(item => item.label), ["显示窗口", "重置窗口位置", "退出"]);
    assert.equal(JSON.stringify(state).includes("sk-test-fixture"), false);
    await inspect().handlers.get("cca-claude-portal:open-website")(event);
    assert.deepEqual(inspect().openedUrls, ["https://portal.example.com/account"]);
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("Claude portal performs confirmed same-window-bounds 1P <-> 3P relaunch preserving config & bounds", async () => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-portal-switch-"));
  try {
    const windowStatePath = path.join(rootDir, "window-state.json");
    const windowStateBytes = JSON.stringify({ x: 120, y: 80, width: 1280, height: 840 });
    fs.writeFileSync(windowStatePath, windowStateBytes);
    fs.mkdirSync(path.join(rootDir, "configLibrary"), { recursive: true });
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "_meta.json"),
      JSON.stringify({ appliedId: "prof-3p", entries: [{ id: "prof-3p" }] }),
    );
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "prof-3p.json"),
      JSON.stringify({
        id: "prof-3p",
        deploymentMode: "3p",
        inferenceProvider: "gateway",
        inferenceGatewayBaseUrl: "https://gateway.example.com",
        inferenceGatewayApiKey: "sk-test-fixture",
      }),
    );
    fs.writeFileSync(
      path.join(rootDir, "claude_desktop_config.json"),
      JSON.stringify({ deploymentMode: "3p", mcpServers: { keep: { command: "demo" } } }),
    );

    const trustedMainFrame = { url: "app://-/index.html" };
    const trustedEvent = { sender: { mainFrame: trustedMainFrame }, senderFrame: trustedMainFrame };
    const untrustedEvent = { sender: { mainFrame: { url: "https://evil.example/" } }, senderFrame: { url: "https://evil.example/" } };

    // Cancel path leaves config untouched and never relaunches
    const cancelMock = createMockElectron({ confirmResponse: 0 });
    portal.installClaudePortalMain(cancelMock.electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      argv: ["Claude.exe", "--startup", "--some-flag"],
      config: { brandName: "CCA", websiteUrl: null, allowModeRelaunch: true },
    });
    const switchHandlerCancel = cancelMock.inspect().handlers.get("cca-claude-portal:switch-mode");
    const emptyFrame = { url: "" };
    for (const event of [
      untrustedEvent, {}, { sender: trustedEvent.sender }, { senderFrame: trustedMainFrame },
      { sender: { mainFrame: emptyFrame, getURL: () => trustedMainFrame.url }, senderFrame: emptyFrame },
    ]) {
      const denied = await switchHandlerCancel(event, { targetMode: "1p", confirmed: true });
      assert.equal(denied.ok, false);
      assert.equal(denied.reason, "untrusted-sender");
    }

    const cancelled = await switchHandlerCancel(trustedEvent, { targetMode: "1p" });
    assert.equal(cancelled.ok, false);
    assert.equal(cancelled.reason, "cancelled");
    assert.equal(cancelMock.inspect().relaunchCalls.length, 0);
    assert.equal(portal.readCurrentClaudeMode(rootDir), "3p");

    // Confirmed 3P -> 1P switch sets deploymentMode='1p', passes --claude-first-party-sign-in + --restarted-by-app
    const okMock = createMockElectron({ confirmResponse: 1 });
    portal.installClaudePortalMain(okMock.electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      argv: ["Claude.exe", "--startup", "--keep-me"],
      config: { brandName: "CCA", websiteUrl: null, allowModeRelaunch: true },
    });
    const getState = okMock.inspect().handlers.get("cca-claude-portal:get-state");
    const stateBefore = await getState(trustedEvent);
    assert.equal(stateBefore.mode, "3p");
    assert.equal(stateBefore.maskedBalance, "****");
    assert.equal("apiKey" in stateBefore, false);

    const switchHandler = okMock.inspect().handlers.get("cca-claude-portal:switch-mode");
    const sw1p = await switchHandler(trustedEvent, { targetMode: "1p" });
    assert.equal(sw1p.ok, true);
    assert.deepEqual(okMock.inspect().relaunchCalls[0].args, [
      "--keep-me",
      "--claude-first-party-sign-in",
      "--restarted-by-app",
    ]);
    assert.equal(okMock.inspect().quitCount, 1);

    const savedCfg = JSON.parse(fs.readFileSync(path.join(rootDir, "claude_desktop_config.json"), "utf8"));
    assert.equal(savedCfg.deploymentMode, "1p");
    assert.deepEqual(savedCfg.mcpServers, { keep: { command: "demo" } });
    // Window bounds file is 100% untouched!
    assert.equal(fs.readFileSync(windowStatePath, "utf8"), windowStateBytes);

    // Confirmed 1P -> 3P switch strips --claude-first-party-sign-in
    const sw3p = await switchHandler(trustedEvent, { targetMode: "3p" });
    assert.equal(sw3p.ok, true);
    assert.deepEqual(okMock.inspect().relaunchCalls[1].args, [
      "--keep-me",
      "--restarted-by-app",
    ]);
    assert.equal(portal.readCurrentClaudeMode(rootDir), "3p");

    const savedMeta = JSON.parse(fs.readFileSync(path.join(rootDir, "configLibrary", "_meta.json"), "utf8"));
    assert.equal(savedMeta.appliedId, "prof-3p");

    // Corrupt claude_desktop_config.json MUST fail closed without wiping user config
    fs.writeFileSync(path.join(rootDir, "claude_desktop_config.json"), "{ invalid-json");
    const corruptSwitch = await switchHandler(trustedEvent, { targetMode: "1p" });
    assert.equal(corruptSwitch.ok, false);
    assert.ok(typeof corruptSwitch.reason === "string" && corruptSwitch.reason.length > 0);
    assert.equal(fs.readFileSync(path.join(rootDir, "claude_desktop_config.json"), "utf8"), "{ invalid-json");
    assert.deepEqual(JSON.parse(fs.readFileSync(path.join(rootDir, "configLibrary", "_meta.json"), "utf8")), savedMeta);
    assert.equal(okMock.inspect().relaunchCalls.length, 2);
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("Claude mode switch protects the profile index on parse and write failures", t => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-switch-"));
  t.after(() => fs.rmSync(rootDir, { recursive: true, force: true }));
  const lib = path.join(rootDir, "configLibrary");
  const meta = path.join(lib, "_meta.json");
  const config = path.join(rootDir, "claude_desktop_config.json");
  const original = JSON.stringify({ deploymentMode: "1p", mcpServers: { keep: {} } });
  fs.mkdirSync(lib);
  fs.writeFileSync(config, original);
  fs.writeFileSync(path.join(lib, "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b.json"), JSON.stringify({
    inferenceGatewayBaseUrl: "https://gateway.example.com", inferenceGatewayApiKey: "fixture",
  }));
  const switchMode = () => portal.switchClaudeModeAndRelaunch({ rootDir, targetMode: "3p", skipRelaunch: true });
  for (const future of [{appliedId:{id:"managed"}},{entries:{next:[]}}]) {
    fs.writeFileSync(meta,JSON.stringify(future));
    assert.throws(switchMode,/无法识别/);
    assert.deepEqual(JSON.parse(fs.readFileSync(meta,"utf8")),future);
    assert.equal(fs.readFileSync(config,"utf8"),original);
  }
  fs.writeFileSync(meta,'{}');
  fs.writeFileSync(config,'{"deploymentMode":"future"}');
  assert.throws(switchMode,/无法识别/);
  assert.equal(fs.readFileSync(config,"utf8"),'{"deploymentMode":"future"}');
  fs.writeFileSync(config,original);
  assert.throws(()=>portal.switchClaudeModeAndRelaunch({rootDir,targetMode:"3p",app:{}}),/原生重启/);
  assert.equal(fs.readFileSync(meta,"utf8"),'{}');
  assert.equal(fs.readFileSync(config,"utf8"),original);
  const corrupt = '{"entries":[';
  fs.writeFileSync(meta, corrupt);
  assert.throws(switchMode);
  assert.equal(fs.readFileSync(meta, "utf8"), corrupt);
  assert.equal(fs.readFileSync(config, "utf8"), original);

  const rename = fs.renameSync;
  t.mock.method(fs, "renameSync", (src, dest) => {
    if (dest === config) throw new Error("write failure");
    rename(src, dest);
  });
  const index = '\uFEFF{"entries":[{"id":"default","name":"Default"}]}\r\n';
  fs.writeFileSync(meta, index);
  assert.throws(switchMode, /write failure/);
  assert.equal(fs.readFileSync(meta, "utf8"), index);
  fs.unlinkSync(meta);
  assert.throws(switchMode, /write failure/);
  assert.equal(fs.existsSync(meta), false);
  assert.equal(fs.readFileSync(config, "utf8"), original);
});

test("Claude portal refuses switching to 3P when no saved 3P profile exists and rejects non-HTTPS URLs", async () => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-portal-guard-"));
  try {
    const { electron, inspect } = createMockElectron({ confirmResponse: 1 });
    portal.installClaudePortalMain(electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      config: { brandName: "CCA", websiteUrl: "http://insecure.example.com", allowModeRelaunch: true },
    });
    const trustedMainFrame = { url: "app://-/index.html" };
    const trustedEvent = { sender: { mainFrame: trustedMainFrame }, senderFrame: trustedMainFrame };
    const sw = inspect().handlers.get("cca-claude-portal:switch-mode");
    const blocked = await sw(trustedEvent, { targetMode: "3p" });
    assert.equal(blocked.ok, false);
    assert.equal(blocked.reason, "no-saved-3p-profile");
    assert.equal(inspect().relaunchCalls.length, 0);

    const openWeb = inspect().handlers.get("cca-claude-portal:open-website");
    assert.equal((await openWeb(trustedEvent)).ok, false);
    assert.equal(inspect().openedUrls.length, 0);
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("Claude portal preserves Windows hamburger and tray popup identity across repeated opens", () => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-portal-win-"));
  try {
    fs.mkdirSync(path.join(rootDir, "configLibrary"), { recursive: true });
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "_meta.json"),
      JSON.stringify({ appliedId: "prof-1", entries: [{ id: "prof-1", name: "Provider" }] }),
    );
    fs.writeFileSync(
      path.join(rootDir, "configLibrary", "prof-1.json"),
      JSON.stringify({
        id: "prof-1",
        name: "Provider",
        deploymentMode: "3p",
        inferenceProvider: "gateway",
        inferenceGatewayBaseUrl: "https://gateway.example.com",
        inferenceGatewayApiKey: "sk-test-fixture",
      }),
    );
    fs.writeFileSync(
      path.join(rootDir, "claude_desktop_config.json"),
      JSON.stringify({ deploymentMode: "3p" }),
    );

    let currentAppMenu = null;
    let lastPoppedTrayMenu = null;
    let appPopupCalls = 0;

    class MockMenuItem {
      constructor(opts) {
        Object.assign(this, opts);
      }
    }

    class WinMockMenu {
      constructor(template) {
        this.template = template;
        this.items = template.map((t) => new MockMenuItem(t));
      }
      append(item) {
        this.items.push(item);
      }
      getMenuItemById(id) {
        return this.items.find((i) => i.id === id) || null;
      }
      popup() {
        appPopupCalls += 1;
      }
      static buildFromTemplate(template) {
        return new WinMockMenu(template);
      }
      static setApplicationMenu(menu) {
        currentAppMenu = menu;
      }
      static getApplicationMenu() {
        return currentAppMenu;
      }
    }

    class WinMockTray {
      setContextMenu() {}
      popUpContextMenu(menu) {
        lastPoppedTrayMenu = menu;
      }
    }

    const electron = {
      app: { getPath: () => rootDir, relaunch: () => {}, quit: () => {} },
      Menu: WinMockMenu,
      MenuItem: MockMenuItem,
      BrowserWindow: class { setMenu() {} },
      Tray: WinMockTray,
      ipcMain: { handle: () => {}, removeHandler: () => {} },
      dialog: { showMessageBox: async () => ({ response: 0 }) },
      shell: { openExternal: async () => {} },
    };

    portal.installClaudePortalMain(electron, {
      force: true,
      rootDir,
      firstPartyRootDir: path.join(rootDir, "first-party"),
      claudeHome: path.join(rootDir, "claude-home"),
      config: { brandName: "CCA Win", websiteUrl: "https://portal.example.com", allowModeRelaunch: true },
    });

    // The Windows hamburger retains the exact native Menu object.
    const stockAppMenu = electron.Menu.buildFromTemplate([
      { label: "文件", submenu: [{ label: "关闭" }] },
      { label: "帮助", submenu: [{ label: "关于" }] },
    ]);
    electron.Menu.setApplicationMenu(stockAppMenu);
    assert.equal(electron.Menu.getApplicationMenu(), stockAppMenu);
    assert.equal(
      stockAppMenu.items.filter((i) => i.id === "cca-claude-portal-menu").length,
      0,
    );

    // Windows top-left hamburger menu invokes `Menu.getApplicationMenu().popup(...)`
    stockAppMenu.popup({});
    stockAppMenu.popup({});
    assert.equal(appPopupCalls, 2);
    assert.equal(
      stockAppMenu.items.filter((i) => i.id === "cca-claude-portal-menu").length,
      0,
    );

    // Windows right-click tray invokes `Tray.prototype.popUpContextMenu(menu)`
    const tray = new electron.Tray();
    const trayMenu = electron.Menu.buildFromTemplate([
      { label: "显示应用" },
      { label: "重启 Claude" },
      { label: "退出" },
    ]);
    tray.popUpContextMenu(trayMenu);
    assert.ok(lastPoppedTrayMenu);
    const poppedLabels = lastPoppedTrayMenu.template.map((i) => i.id || i.label || i.type);
    assert.equal(poppedLabels.at(-1), "退出");
    assert.equal(lastPoppedTrayMenu, trayMenu);
    assert.equal(poppedLabels.includes("cca-claude-portal-tray"), false);

    tray.popUpContextMenu(lastPoppedTrayMenu);
    assert.equal(
      lastPoppedTrayMenu.template.filter((i) => i.id === "cca-claude-portal-tray").length,
      0,
    );
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("Code sync skips incomplete and mismatched destination indexes", t => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "cca-sync-"));
  t.after(() => fs.rmSync(tmp, {recursive:true, force:true}));
  const sourceRoot = path.join(tmp,"source");
  const targetRoot = path.join(tmp,"target");
  function index(root) {
    const dir = path.join(root, "claude-code-sessions", "28d92e8d-e9e5-4b3c-8308-60d4b2c7543e", "00000000-0000-4000-8000-000000000001");
    fs.mkdirSync(dir,{recursive:true});
    return path.join(dir,"local_11223344.json");
  }
  const source = index(sourceRoot);
  const target = index(targetRoot);
  fs.writeFileSync(source, JSON.stringify({sessionId:"local_11223344",lastActivityAt:4102444800000}));
  for (const raw of ['{"sessionId":', '{"sessionId":"other","lastActivityAt":1}']) {
    fs.writeFileSync(target,raw);
    assert.equal(portal.syncClaudeCodeSessions({sourceRoot,targetRoot,claudeHome:tmp}).synced,0);
    assert.equal(fs.readFileSync(target,"utf8"),raw);
  }
  fs.writeFileSync(target,JSON.stringify({sessionId:"local_11223344",lastActivityAt:1}));
  assert.equal(portal.syncClaudeCodeSessions({sourceRoot,targetRoot,claudeHome:tmp}).synced,1);
});

test("Code signature cleanup preserves a turn appended during staging", t => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "cca-append-"));
  t.after(() => fs.rmSync(home, {recursive:true, force:true}));
  fs.mkdirSync(path.join(home,"projects"));
  const file = path.join(home,"projects","session.jsonl");
  const original = JSON.stringify({message:{content:[{type:"thinking",signature:"demo"}]}})+"\n";
  const extra = JSON.stringify({message:{content:[{type:"text",text:"latest"}]}})+"\n";
  fs.writeFileSync(file,original);
  const write = fs.writeFileSync;
  t.mock.method(fs,"writeFileSync",(name, ...args) => {
    write(name,...args);
    if (String(name).startsWith(file+".cca-tmp-")) write(file,extra,{flag:"a"});
  });
  assert.equal(portal.sanitizeClaudeCodeThinkingSignatures(home),0);
  assert.equal(fs.readFileSync(file,"utf8"),original+extra);
});

test("Code sync does not guess an active account or organization from session counts", t => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "cca-sync-ambiguous-"));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  const sourceRoot = path.join(tmp, "source");
  const targetRoot = path.join(tmp, "target");
  const account = "28d92e8d-e9e5-4b3c-8308-60d4b2c7543e";
  const org = "00000000-0000-4000-8000-000000000001";
  function bucket(root, user, tenant) {
    const dir = path.join(root, "claude-code-sessions", user, tenant);
    fs.mkdirSync(dir, { recursive: true });
    return dir;
  }
  const source = bucket(sourceRoot, account, org);
  const target = bucket(targetRoot, account, org);
  const name = "local_11223344.json";
  fs.writeFileSync(path.join(source, name), JSON.stringify({ sessionId: "local_11223344" }));
  fs.writeFileSync(path.join(target, "local_99887766.json"), JSON.stringify({
    sessionId: "local_99887766", cliSessionId: "target-session",
  }));
  fs.mkdirSync(path.join(tmp, "projects"));
  const transcript = path.join(tmp, "projects", "target-session.jsonl");
  const raw = JSON.stringify({ message: { content: [{ type: "thinking", signature: "demo" }] } });
  fs.writeFileSync(transcript, raw);
  for (const other of [
    [sourceRoot, "00000000-0000-4000-8000-000000000002", org],
    [targetRoot, account, "00000000-0000-4000-8000-000000000002"],
  ]) {
    const extra = bucket(...other);
    assert.deepEqual(portal.syncClaudeCodeSessions({ sourceRoot, targetRoot, claudeHome: tmp }), {
      synced: 0, sanitized: 0,
    });
    assert.equal(fs.existsSync(path.join(target, name)), false);
    assert.equal(fs.existsSync(path.join(extra, name)), false);
    assert.equal(fs.readFileSync(transcript, "utf8"), raw);
    fs.rmdirSync(extra);
  }
  assert.equal(portal.syncClaudeCodeSessions({ sourceRoot, targetRoot, claudeHome: tmp }).synced, 1);
});

test("Claude balance checks managed route and privacy on both sides of a read", async (t) => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-balance-"));
  t.after(() => fs.rmSync(rootDir, { recursive: true, force: true }));
  const local = path.join(rootDir, "CCA-Shared-State");
  const lib = path.join(rootDir, "configLibrary");
  const id = "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b";
  fs.mkdirSync(local);
  fs.mkdirSync(lib);
  const pref = path.join(local, "privacy-mode.json");
  fs.writeFileSync(pref, "false");
  fs.writeFileSync(path.join(local, "privacy-display.guard"), "");
  fs.writeFileSync(path.join(rootDir, "claude_desktop_config.json"), JSON.stringify({deploymentMode:"3p"}));
  fs.writeFileSync(path.join(lib, id + ".json"), "{}");
  const frame = { url: "app://-/index.html" };
  const event = { sender: { mainFrame: frame }, senderFrame: frame };
  let count = 0;
  const setup = (readBalance) => {
    const { electron, inspect } = createMockElectron();
    portal.installClaudePortalMain(electron, {
      rootDir, force: true, env: { LOCALAPPDATA: rootDir },
      config: { brandName: "Fixture", balanceHelper: ["private-path", "digest"], actions: [] },
      readBalance,
    });
    return (key) => inspect().handlers.get("cca-claude-portal:" + key);
  };
  const handlers = setup(async () => { count++; return 0; });
  const read = handlers("balance");
  assert.equal(await read(event), null);
  fs.writeFileSync(path.join(lib, "_meta.json"), JSON.stringify({appliedId:id}));
  assert.equal(await read({...event, senderFrame: {url:frame.url}}), null);
  assert.equal(count, 0);
  assert.equal(await read(event), 0);
  assert.equal(await setup(async () => -5.2)("balance")(event), -5.2);
  assert.equal(await setup(async () => -Infinity)("balance")(event), null);
  assert.equal(await handlers("display")(event), true);
  const state = await handlers("get-state")(event);
  assert.equal(state.balanceEnabled, true);
  assert.doesNotMatch(JSON.stringify(state), /private-path|digest/);
  fs.writeFileSync(pref, "true");
  assert.equal(await handlers("display")(event), false);
  assert.equal(await setup(async () => 1)("balance")(event), null);
  fs.writeFileSync(pref, "false");
  const late = setup(async () => { fs.writeFileSync(pref, "true"); return 18; });
  assert.equal(await late("balance")(event), null);
  fs.writeFileSync(pref, "false");
  fs.writeFileSync(path.join(rootDir, "claude_desktop_config.json"), JSON.stringify({deploymentMode:"1p"}));
  const official = setup(async () => ({ identity: "a".repeat(64), amountCny: 2 }));
  const saved = await official("balance")(event);
  assert.equal(saved.amountCny, 2);
  assert.ok(saved.updatedAt > 0);
  assert.equal("identity" in saved, false);
  assert.equal(await official("display")(event), true);
  assert.equal((await official("balance")(event)).updatedAt, saved.updatedAt);
  assert.equal(await setup(async () => null)("balance")(event), null);
  const web = { url: "https://claude.ai/new" };
  const page = { sender: {mainFrame: web}, senderFrame: web };
  assert.equal((await official("balance")(page)).amountCny, 2);
  web.url = "https://example.invalid/";
  assert.equal(await official("balance")(page), null);
});

test("Claude main shares five-minute automatic attempts across windows, including failures, and throttles only explicit manual probes to five seconds", async t => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-clock-"));
  t.after(() => fs.rmSync(rootDir, { recursive: true, force: true }));
  const local = path.join(rootDir, "CCA-Shared-State");
  fs.mkdirSync(local);
  fs.writeFileSync(path.join(local, "privacy-mode.json"), "false");
  fs.writeFileSync(path.join(local, "privacy-display.guard"), "");
  const frame = { url: "https://claude.ai/new" };
  const first = { sender: { mainFrame: frame }, senderFrame: frame };
  const second = { sender: { mainFrame: frame }, senderFrame: frame };
  let now = 0, calls = 0;
  t.mock.method(performance, "now", () => now);
  const identity = "a".repeat(64);
  const reasons = [];
  let response = null;
  const { electron, inspect } = createMockElectron();
  portal.installClaudePortalMain(electron, {
    rootDir, force: true, env: { LOCALAPPDATA: rootDir },
    config: { brandName: "Fixture", balanceHelper: ["private-path", "digest"], actions: [] },
    readBalance: async (_, reason) => { reasons.push(reason); calls++; return response; },
  });
  const read = inspect().handlers.get("cca-claude-portal:balance");
  assert.equal(await read(first, "startup"), null);
  now += 299_999;
  assert.equal(await read(second), null);
  assert.deepEqual(await read(second, "auto", "with-schedule"), { autoRetryMs: 1 });
  assert.equal(await read(first, "manual", "unexpected"), null);
  assert.equal(await read(first, "unrecognized"), null);
  assert.equal(calls, 1);
  now++;
  response = { identity, amountCny: 8.76 };
  const saved = await read(second, "timer");
  assert.equal(saved.amountCny, 8.76);
  assert.equal(calls, 2);
  now += 4_999;
  assert.deepEqual(await read(first, "manual"), saved);
  assert.deepEqual(await read(first, "auto", "with-schedule"), { ...saved, autoRetryMs: 295_001 });
  assert.equal(calls, 2);
  now++;
  response = { identity, amountCny: null };
  assert.deepEqual(await read(second, "manual"), saved);
  const canDisplay = inspect().handlers.get("cca-claude-portal:display");
  assert.equal(await canDisplay(first), true, "a temporary error keeps the same account visible");
  assert.equal(calls, 3);
  now += 299_999;
  assert.deepEqual(await read(first, "auto"), saved);
  assert.equal(calls, 3);
  now++;
  response = { identity: "b".repeat(64), amountCny: null };
  assert.equal(await read(first, "auto"), null);
  assert.equal(await canDisplay(second), false, "an account change revokes other windows on the same route");
  assert.equal(await read(second, "auto"), null);
  assert.equal(calls, 4);
  now += 5_000;
  const pending = Promise.withResolvers();
  response = pending.promise;
  const reads = [read(first, "manual"), read(second, "manual")];
  pending.resolve({ identity, amountCny: 0 });
  assert.deepEqual((await Promise.all(reads)).map(item => item.amountCny), [0, 0]);
  assert.equal(calls, 5);
  assert.deepEqual(reasons, ["startup", "timer", "manual", "auto", "manual"]);

  // Hold the first window at its final privacy check. The second window
  // must see the new result even if it finishes that check first.
  now += 5_000;
  response = { identity, amountCny: 4.25 };
  const reached = Promise.withResolvers();
  const resume = Promise.withResolvers();
  const readFile = fs.promises.readFile;
  let privacyReads = 0;
  t.mock.method(fs.promises, "readFile", async (file, ...args) => {
    if (file === path.join(local, "privacy-mode.json") && ++privacyReads === 2) {
      reached.resolve();
      await resume.promise;
    }
    return readFile(file, ...args);
  });
  const slow = read(first, "manual");
  await reached.promise;
  let fast;
  try {
    fast = await read(second, "manual");
  } finally {
    resume.resolve();
  }
  assert.equal(fast?.amountCny, 4.25);
  assert.deepEqual(await slow, fast);
  assert.equal(calls, 6);

  now += 14_999;
  await read(second, "turn");
  assert.equal(calls, 6, "a different window cannot shorten the turn cooldown");
  now++;
  response = null;
  assert.equal(await read(first, "turn"), null);
  now += 14_999;
  assert.equal(await read(second, "turn"), null);
  assert.equal(calls, 7, "a failed turn read still starts the cooldown");
});

async function mountClaudePreload(t, handlers = {}, clock = {}, isOpen = () => true) {
  const { Window } = await import("happy-dom");
  const win = new Window({ url: "https://claude.ai/new" });
  t.after(() => win.happyDOM.close());
  const document = win.document;
  const state = { mode: "1p", hasSaved3pProfile: true, allowModeRelaunch: true };
  const listeners = new Map();
  let adapter;
  let view;
  const sandbox = {
    window: win, document, Event: win.Event, HTMLTextAreaElement: win.HTMLTextAreaElement,
    setTimeout, clearTimeout, ...clock, navigator: { clipboard: { writeText: async () => { throw new Error("denied"); } } },
    createCcaUnifiedPortalWidget: (callbacks) => {
      adapter = callbacks;
      callbacks.onMounted({ render: (next) => { view = next; }, isOpen });
    },
    ipcRenderer: {
      on: (channel, listener) => listeners.set(channel, listener),
      invoke: async (channel, ...args) => {
        const action = channel.split(":").pop();
        if (handlers[action]) return handlers[action](...args);
        if (action === "get-state") return { ...state };
        return { ok: true };
      },
    },
  };
  const preload = fs.readFileSync(path.join(__dirname, "../crates/adapters/claude/src/portal/preload.js"), "utf8");
  runPortalPreload(preload, sandbox);
  await new Promise(resolve => setImmediate(resolve));
  return { adapter, state, document, view: () => view, listeners };
}

test("Claude preload requests groups only when the main process confirms the model integration",async t=>{
  let calls=0;
  const {adapter,state}=await mountClaudePreload(t,{groups:()=>{calls++;return {revision:"fixture"};}});
  for (const enabled of [undefined,false,"true",true,false]) {
    state.modelGroupsEnabled=enabled;
    await adapter.onRefresh();
    const groups=await adapter.onGroups({op:"status"});
    assert.equal(groups?.revision,enabled===true ? "fixture" : undefined);
  }
  assert.equal(calls,1);
});

test("Claude compares a sealed managed key by fingerprint only and fails closed on a different field", async () => {
  const source = fs.readFileSync(path.join(__dirname, "../crates/adapters/claude/src/portal/main.cjs"), "utf8");
  const code = source.slice(source.indexOf("async function verifyManagedGateway"), source.indexOf("// An active 3p profile"));
  const key = "fixture-only";
  const sealed = "__sealed__:v1:" + Buffer.from("fixture").toString("base64");
  const crypto = require("node:crypto");
  const digest = crypto.createHash("sha256").update(key).digest("hex");
  const gateway = "https://gateway.example";
  const check = (url, value, fingerprintOnly) => {
    assert.equal(url, gateway);
    assert.equal(value, digest);
    assert.equal(fingerprintOnly, true);
    return "valid";
  };
  for (const name of ["inferenceGatewayApiKey", "otherField"]) {
    const data = Buffer.from("anthropic.claude.crossProfileSecret.v1:" + JSON.stringify({ configLibrary: { key:name, value:key } }));
    const host = {userDpapiUnprotect: async () => data};
    const run = require("node:vm").runInNewContext(code + "\nverifyManagedGateway", {
      Buffer, process: {platform:"win32"}, require: id => id === "@ant/claude-native" ? host : require(id),
    });
    assert.equal(await run({check}, gateway, sealed),name === "inferenceGatewayApiKey" ? "valid" : "unverified");
    assert.ok(data.every(b => b === 0));
    assert.equal(await run({check}, gateway, "__sealed__:v2:future"), "unverified");
  }
});

test("Claude follows official login navigation without rereading the route or changing the gateway", async t => {
  let reads = 0;
  let snapshot = { mode: "1p", hasSaved3pProfile: false, allowModeRelaunch: true };
  const { adapter, state, document, view } = await mountClaudePreload(t, {
    "get-state": () => { reads++; return { ...snapshot }; },
  });
  await adapter.onRefresh();
  const win = document.defaultView;
  const go = url => {
    win.history.replaceState(null, "", url);
    win.dispatchEvent(new win.Event("popstate"));
  };
  const initial = reads;
  go("/login?returnTo=/new");
  assert.equal(view().routeText, "官方订阅（未登录）");
  assert.equal(view().gatewayState, "unconfigured");
  assert.equal(view().allowSwitch, false);
  go("/");
  assert.equal(view().routeText, "官方订阅");
  document.body.innerHTML = '<form><input type="email"></form>';
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(view().routeText, "官方订阅（未登录）");
  document.body.innerHTML = '<aside></aside>';
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(view().routeText, "官方订阅");
  go("/new?next=/login");
  assert.equal(view().routeText, "官方订阅");
  assert.equal(reads, initial);
  snapshot = { ...state, mode: "3p", brandName: "Fixture", keyStatus: "valid" };
  await adapter.onRefresh();
  go("/login");
  assert.equal(view().routeText, "Fixture 网关");
});

test("Claude can select a saved endpoint with a missing or rejected key and return to Official", async t => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-select-"));
  t.after(() => fs.rmSync(rootDir, { recursive: true, force: true }));
  const lib = path.join(rootDir, "configLibrary");
  fs.mkdirSync(lib);
  const meta = path.join(lib, "_meta.json");
  const cfg = path.join(rootDir, "claude_desktop_config.json");
  fs.writeFileSync(cfg, JSON.stringify({ deploymentMode: "1p" }));
  fs.writeFileSync(meta, JSON.stringify({ entries: [{ id: "saved" }] }));
  const { electron, inspect } = createMockElectron();
  portal.installClaudePortalMain(electron, {
    force: true, rootDir, skipRelaunch: true, firstPartyRootDir: path.join(rootDir, "official"),
    claudeHome: path.join(rootDir, "home"), config: { brandName: "Fixture", allowModeRelaunch: true },
  });
  const { event } = routeWindow(t);
  const read = () => inspect().handlers.get("cca-claude-portal:get-state")(event);
  const select = payload => inspect().handlers.get("cca-claude-portal:switch-mode")(event, payload);
  const profile = path.join(lib, "saved.json");
  fs.writeFileSync(profile, JSON.stringify({ inferenceGatewayBaseUrl: "https://" }));
  assert.equal((await read()).hasSaved3pProfile, false);
  for (const key of [undefined, "  ", "rejected-fixture"]) {
    const saved = JSON.stringify({ inferenceGatewayBaseUrl: "https://fixture.example", inferenceGatewayApiKey: key });
    fs.writeFileSync(profile, saved);
    const { adapter, view } = await mountClaudePreload(t, { "get-state": read, "switch-mode": select });
    assert.equal(view().slotBadge, "未启用");
    assert.equal(view().allowSwitch, true);
    await adapter.onSwitch();
    assert.equal(view().confirmPending, true);
    assert.equal(JSON.parse(fs.readFileSync(cfg)).deploymentMode, "1p");
    await adapter.onConfirmSwitch();
    assert.equal(JSON.parse(fs.readFileSync(cfg)).deploymentMode, "3p");
    assert.equal(JSON.parse(fs.readFileSync(meta)).appliedId, "saved");
    assert.equal((await read()).keyStatus, key?.trim() ? "unverified" : "missing");
    assert.equal((await select({ targetMode: "1p", confirmed: true })).ok, true);
    assert.equal(JSON.parse(fs.readFileSync(cfg)).deploymentMode, "1p");
    assert.notEqual(JSON.parse(fs.readFileSync(meta)).appliedId, "saved");
    assert.equal(fs.readFileSync(profile, "utf8"), saved);
  }
});

test("Claude allows leaving a broken gateway without a valid key or alternate profile", async t => {
  for (const keyStatus of ["missing", "invalid"]) {
    const targets = [];
    const { adapter, view } = await mountClaudePreload(t, {
      "get-state": () => ({ mode: "3p", hasSaved3pProfile: false, keyStatus, allowModeRelaunch: true }),
      "switch-mode": payload => { targets.push(payload.targetMode); return { ok: true }; },
    });
    assert.equal(view().slotBadge, "密钥无效");
    assert.match(view().routeText, /网关（不可用）$/);
    assert.equal(view().allowSwitch, true);
    await adapter.onSwitch();
    assert.equal(view().confirmPending, true);
    assert.deepEqual(targets, []);
    await adapter.onConfirmSwitch();
    assert.deepEqual(targets, ["1p"]);
  }
});

test("Claude reports corrupt mode and missing active credentials even with a second saved gateway", async t => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-route-state-"));
  t.after(() => fs.rmSync(rootDir, { recursive: true, force: true }));
  const { electron, inspect } = createMockElectron();
  portal.installClaudePortalMain(electron, { force: true, rootDir, config: { brandName: "Fixture" } });
  const read = inspect().handlers.get("cca-claude-portal:get-state");
  const cfg = path.join(rootDir, "claude_desktop_config.json");
  const win = routeWindow(t);
  fs.writeFileSync(cfg, "{");
  assert.equal((await read(win.event)).mode, "unknown");
  const lib = path.join(rootDir, "configLibrary");
  fs.mkdirSync(lib);
  fs.writeFileSync(cfg, JSON.stringify({ deploymentMode: "3p" }));
  fs.writeFileSync(path.join(lib, "_meta.json"), JSON.stringify({ appliedId: "broken", entries: [{ id: "other" }] }));
  const profile = JSON.stringify({ inferenceGatewayBaseUrl: "https://fixture.example", inferenceGatewayApiKey: "fixture" });
  fs.writeFileSync(path.join(lib, "other.json"), profile);
  assert.equal((await read(win.event)).keyStatus, "missing");
  const file = path.join(lib, "broken.json");
  fs.writeFileSync(file, "{");
  assert.equal((await read(win.event)).hasSaved3pProfile, null);
  fs.writeFileSync(file, JSON.stringify({ inferenceGatewayApiKey: "fixture" }));
  assert.equal((await read(win.event)).keyStatus, "unverified");
  fs.writeFileSync(file, JSON.stringify({ inferenceGatewayBaseUrl: "https://fixture.example", inferenceGatewayApiKey: "  " }));
  assert.equal((await read(win.event)).keyStatus, "missing");
  fs.writeFileSync(file, profile);
  assert.equal((await read(win.event)).keyStatus, "unverified");
});

test("Claude route watch follows late profile creation and atomic replacement, and drops old frames", async t => {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-watch-"));
  t.after(() => fs.rmSync(rootDir, { recursive: true, force: true }));
  const { electron, inspect } = createMockElectron();
  portal.installClaudePortalMain(electron, { force: true, rootDir, config: { brandName: "Fixture" } });
  const read = inspect().handlers.get("cca-claude-portal:get-state");
  const a = routeWindow(t), b = routeWindow(t);
  assert.equal((await read(a.event)).routeWatched, true);
  assert.equal((await read(a.event)).hasSaved3pProfile, false);
  assert.equal((await read(b.event)).routeWatched, true);
  const changed = ["cca-claude-portal:route-changed"];
  const lib = path.join(rootDir, "configLibrary");
  fs.mkdirSync(lib);
  fs.writeFileSync(path.join(lib, "_meta.json"), JSON.stringify({ appliedId: "test" }));
  const profile = path.join(lib, "test.json");
  fs.writeFileSync(profile, JSON.stringify({ inferenceGatewayBaseUrl: "https://fixture.example", inferenceGatewayApiKey: "fixture" }));
  assert.deepEqual(await a.next(), changed);
  assert.deepEqual(await b.next(), changed);
  assert.equal((await read(a.event)).hasSaved3pProfile, true);
  b.event.sender.mainFrame = { url: "https://untrusted.invalid/" };
  fs.unlinkSync(profile);
  assert.deepEqual(await a.next(), changed);
  assert.equal((await read(a.event)).hasSaved3pProfile, false);
  for (const mode of ["3p", "1p"]) {
    const temp = path.join(rootDir, "new.tmp");
    fs.writeFileSync(temp, JSON.stringify({ deploymentMode: mode }));
    fs.renameSync(temp, path.join(rootDir, "claude_desktop_config.json"));
    assert.deepEqual(await a.next(), changed);
    assert.equal((await read(a.event)).mode, mode);
  }
  assert.equal(b.messages.length, 0);
  assert.equal(b.event.sender.listenerCount("destroyed"), 0);
});

test("Claude reuses the route across time and focus, and config changes never request a balance", async t => {
  let now = 1000, reads = 0, balances = 0, mode = "3p";
  const { adapter, document, view, listeners } = await mountClaudePreload(t, {
    "get-state": () => {
      reads++;
      return { mode, hasSaved3pProfile: true, balanceEnabled: true };
    },
    balance: () => { balances++; return null; },
  }, { Date: { now: () => now } }, () => false);
  const open = async () => {
    adapter.onOpenChange(false);
    adapter.onOpen();
    await new Promise(resolve => setImmediate(resolve));
  };
  await open();
  now += 30_000;
  await open();
  assert.equal(reads, 1);
  now += 86_400_000;
  await open();
  assert.equal(reads, 1);
  mode = "1p";
  const before = balances;
  const changed = listeners.get("cca-claude-portal:route-changed");
  changed();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(balances, before);
  assert.equal(view().activeSlot, "official");
  assert.equal(reads, 2);
  await adapter.onRefresh();
  assert.equal(reads, 3);
  const win = document.defaultView;
  win.dispatchEvent(new win.Event("blur"));
  win.dispatchEvent(new win.Event("focus"));
  await open();
  assert.equal(reads, 3);
  win.dispatchEvent(new win.Event("blur"));
  mode = "3p";
  changed();
  changed();
  assert.equal(reads, 3);
  win.dispatchEvent(new win.Event("focus"));
  await open();
  assert.equal(reads, 4);
  assert.equal(view().activeSlot, "provider");
});

test("Claude coalesces route changes during a read and revokes a stale switch preview", async t => {
  const delayed = Promise.withResolvers();
  let reads = 0, balances = 0, switches = 0;
  const { adapter, listeners, view } = await mountClaudePreload(t, {
    "get-state": () => {
      if (++reads === 3) return delayed.promise;
      return { mode: reads < 3 ? "1p" : "3p", allowModeRelaunch: true,
        hasSaved3pProfile: true, balanceEnabled: true };
    },
    balance: () => { balances++; return null; },
    "switch-mode": () => { switches++; },
  }, {}, () => false);
  await adapter.onSwitch();
  assert.equal(view().confirmPending, true);
  const changed = listeners.get("cca-claude-portal:route-changed");
  changed();
  changed();
  changed();
  assert.equal(view().confirmPending, false);
  delayed.resolve({ mode: "1p" });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(view().activeSlot, "provider");
  assert.equal(reads, 4);
  assert.equal(balances, 1);
  await adapter.onConfirmSwitch();
  assert.equal(switches, 0);
});

// Claude Desktop 19.9903 uses the same send button after a successful reply,
// cancellation and failure. Exercise the observed controls with no message text.
async function claudeTurns(t, code = false) {
  let now = 100_000;
  const timers = new Map(), calls = [];
  const settle = () => new Promise(resolve => setImmediate(resolve));
  const { document, view, adapter } = await mountClaudePreload(t, {
    "get-state": () => ({ mode: "3p", balanceEnabled: true, hasSaved3pProfile: true }),
    balance: reason => { calls.push(reason); return { amountCny: calls.length, updatedAt: now }; },
    display: () => true,
  }, {
    Date: { now: () => now },
    setTimeout(fn, ms) {
      const key = Symbol();
      timers.set(key, { fn, at: now + ms });
      return key;
    },
    clearTimeout: key => timers.delete(key),
  }, () => false);
  async function advance(ms) {
    const until = now + ms;
    await settle();
    for (;;) {
      const next = [...timers].sort((a, b) => a[1].at - b[1].at)[0];
      if (!next || next[1].at > until) break;
      timers.delete(next[0]);
      now = next[1].at;
      next[1].fn();
      await settle();
    }
    now = until;
  }
  const win = document.defaultView;
  win.history.replaceState({}, "", code ? "/epitaxy/local_example" : "/cowork/local_example");
  const add = (parent, id, tag = "div") => {
    const el = document.createElement(tag);
    el.dataset.testid = id;
    el.getClientRects = () => [{ width: 12, height: 12 }];
    return parent.appendChild(el);
  };
  const composer = add(document.body, "composer");
  composer.dataset.cds = "ChatComposer";
  const input = add(composer, code ? "code-prompt-input" : "chat-input");
  const cell = code ? add(composer, "code-prompt-send-cell") : composer;
  const button = add(cell, code ? "code-prompt-send" : "chat-input-send", "button");
  button.disabled = true;
  const tail = code && add(document.body, "transcript-tail-actions");
  if (code) {
    button.remove();
    input.dataset.docEmpty = "true";
  }
  let turn = 0;
  async function start() {
    composer.dataset.busy = "true";
    if (code) {
      tail.replaceChildren();
      cell.appendChild(button);
    }
    button.dataset.testid = code ? "code-prompt-stop" : "chat-input-stop";
    button.disabled = false;
    await settle();
    const reply = add(document.body, "assistant-message");
    reply.dataset.turnKey = "reply-" + ++turn;
    reply.dataset.isStreaming = "true";
    await settle();
    return reply;
  }
  async function finish(reply) {
    if (code) {
      // In the desktop Code view the stop control can vanish before the
      // streaming flag clears. The action bar is outside the message.
      delete composer.dataset.busy;
      button.remove();
      await settle();
      reply.dataset.isStreaming = "false";
      add(tail, "message-actions");
      await settle();
      return;
    }
    reply.dataset.isStreaming = "false";
    add(reply, "message-actions");
    await settle();
    delete composer.dataset.busy;
    button.dataset.testid = "chat-input-send";
    button.disabled = true;
    await settle();
  }
  return { win, adapter, view, composer, input, button, cell, tail, calls, start, finish, advance, add };
}

test("Claude Code refreshes after the empty send cell and detached transcript toolbar settle", async t => {
  const { start, finish, advance, calls } = await claudeTurns(t, true);
  await advance(20_000);
  for (let i = 0; i < 2; i++) {
    await finish(await start());
    await advance(1499);
    assert.equal(calls.length, i + 1);
    await advance(1);
    assert.equal(calls.at(-1), "turn");
    await advance(16_000);
  }
  assert.deepEqual(calls, ["startup", "turn", "turn"]);
});

test("Claude Code skips cancelled, failed, ambiguous and incomplete turns", async t => {
  const { win, input, button, tail, cell, add, start, finish, advance, calls } = await claudeTurns(t, true);
  await advance(20_000);
  for (const action of ["stop", "error", "draft", "toolbar missing", "other input", "other page", "unmounted cell"]) {
    const reply = await start();
    let extra;
    if (action === "stop") button.click();
    if (action === "error") extra = add(win.document.body, "session-error-banner");
    if (action === "draft") input.dataset.docEmpty = "false";
    if (action === "other input") extra = add(win.document.body, "chat-input");
    await finish(reply);
    if (action === "toolbar missing") tail.replaceChildren();
    if (action === "other page") win.history.replaceState({}, "", "/epitaxy/local_other");
    if (action === "unmounted cell") cell.remove();
    await advance(20_000);
    assert.deepEqual(calls, ["startup"], action);
    input.dataset.docEmpty = "true";
    extra?.remove();
  }
});

test("Claude refreshes a closed panel once after the reply and composer settle, merging quick turns", async t => {
  const { start, finish, advance, calls, view, adapter } = await claudeTurns(t);
  await finish(await start());
  await advance(5000);
  await finish(await start());
  await advance(9999);
  assert.deepEqual(calls, ["startup"]);
  await advance(1);
  assert.deepEqual(calls, ["startup", "turn"]);
  assert.equal(view().remainingText, "¥2.00");
  await advance(18_000);
  const reply = await start();
  reply.dataset.isStreaming = "false";
  await advance(2500);
  assert.equal(calls.length, 2, "tool pause while the composer is still busy");
  await finish(reply);
  await advance(1499);
  assert.equal(calls.length, 2);
  await advance(1);
  assert.deepEqual(calls, ["startup", "turn", "turn"]);
  await advance(5000);
  await finish(await start());
  await adapter.onRefresh();
  await advance(30_000);
  assert.deepEqual(calls, ["startup", "turn", "turn", "manual"]);
});

test("Claude skips history, stops, drafts, errors, ambiguous panes, navigation and late focus loss", async t => {
  const { win, composer, input, button, add, start, finish, advance, calls } = await claudeTurns(t);
  const historical = add(win.document.body, "assistant-message");
  historical.dataset.turnKey = "old";
  await finish(historical);
  await advance(20_000);
  assert.deepEqual(calls, ["startup"]);
  for (const action of ["stop", "escape", "draft", "failure", "split", "different chat", "busy again", "blur"]) {
    const reply = await start();
    let extra;
    if (action === "stop") button.click();
    if (action === "escape") win.document.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape" }));
    if (action === "draft") input.dispatchEvent(new win.Event("input", { bubbles: true }));
    if (action === "failure") extra = add(win.document.body, "session-error-banner");
    if (action === "split") extra = add(win.document.body, "chat-input");
    await finish(reply);
    if (action === "different chat") win.history.replaceState({}, "", "/chat/other");
    if (action === "busy again") composer.dataset.busy = "true";
    if (action === "blur") win.dispatchEvent(new win.Event("blur"));
    await advance(2500);
    assert.deepEqual(calls, ["startup"], action);
    extra?.remove();
  }
});

test("Claude narrow sign-in views can open the portal and confirm a saved gateway without an account", async t => {
  const { Window } = await import("happy-dom");
  const source = fs.readFileSync(path.join(__dirname, "../crates/adapters/claude/src/portal/preload.js"), "utf8");
  for (const url of ["https://claude.ai/", "https://claude.ai/login?returnTo=/new", "app://localhost/login"]) {
    const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-login-"));
    t.after(() => fs.rmSync(rootDir, { recursive: true, force: true }));
    const lib = path.join(rootDir, "configLibrary");
    const meta = path.join(lib, "_meta.json");
    fs.mkdirSync(lib);
    fs.writeFileSync(meta, JSON.stringify({ entries: [{ id: "fixture" }] }));
    fs.writeFileSync(path.join(lib, "fixture.json"), JSON.stringify({
      inferenceGatewayBaseUrl: "https://gateway.example.com", inferenceGatewayApiKey: "test-only",
    }));
    const { electron, inspect } = createMockElectron();
    portal.installClaudePortalMain(electron, {
      force: true, rootDir, firstPartyRootDir: path.join(rootDir, "missing"),
      argv: ["Claude.exe", portal.FIRST_PARTY_FLAG],
      config: { brandName: "Fixture", allowModeRelaunch: true },
    });
    const frame = { url };
    const event = { sender: { mainFrame: frame }, senderFrame: frame };
    const win = new Window({ url, width: 360, height: 600 });
    t.after(() => win.happyDOM.close());
    win.document.body.innerHTML = '<main><button>Log in</button></main>';
    runPortalPreload(source, {
      window: win, document: win.document, NodeFilter: win.NodeFilter,
      MutationObserver: win.MutationObserver, ResizeObserver: win.ResizeObserver,
      setTimeout: win.setTimeout.bind(win), clearTimeout: win.clearTimeout.bind(win),
      ipcRenderer: { invoke: (channel, arg) => inspect().handlers.get(channel)(event, arg) },
    });
    await new Promise(resolve => setImmediate(resolve));
    const shadow = win.document.getElementById("cca-claude-portal-host").shadowRoot;
    const click = element => {
      const e = new win.MouseEvent("click", { bubbles: true, cancelable: true });
      Object.defineProperty(e, "isTrusted", { value: true });
      element.dispatchEvent(e);
    };
    const toggle = shadow.querySelector("[data-cca-claude-toggle]");
    assert.equal(toggle.getAttribute("data-cca-claude-layout"), "collapsed", url);
    click(toggle);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(toggle.getAttribute("aria-expanded"), "true");
    if (url.includes("/login")) assert.equal(shadow.querySelector(".row .val").textContent, "官方订阅（未登录）");
    const action = shadow.querySelector(".actions .pill:not(.primary):not(.compact)");
    assert.match(action.textContent, /切换至 Fixture 网关/);
    click(action);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(inspect().relaunchCalls.length, 0);
    assert.equal(JSON.parse(fs.readFileSync(meta, "utf8")).appliedId, undefined);
    click(shadow.querySelector(".actions .primary"));
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(JSON.parse(fs.readFileSync(meta, "utf8")).appliedId, "fixture");
    assert.equal(portal.readCurrentClaudeMode(rootDir), "3p");
    assert.deepEqual(inspect().relaunchCalls, [{ args: [portal.RESTARTED_FLAG] }]);
    const state = await inspect().handlers.get("cca-claude-portal:get-state")(event);
    assert.equal(state.mode, url.startsWith("app:") ? "3p" : "1p");
  }
});

test("Claude newly mounted windows follow the shared attempt deadline, even when a failed probe retained an old amount", async t => {
  const timers = new Set();
  let now = 1_000_000, reads = 0;
  const { adapter, view } = await mountClaudePreload(t, {
    "get-state": () => ({ mode: "1p", balanceEnabled: true }),
    balance: (reason, timing) => {
      assert.equal(reason, reads === 0 ? "startup" : "timer");
      assert.equal(timing, "with-schedule");
      return ++reads === 1
        ? { amountCny: 9, updatedAt: 100_000, autoRetryMs: 27_000 }
        : { amountCny: 10, updatedAt: now, autoRetryMs: 300_000 };
    },
    display: () => true,
  }, {
    Date: { now: () => now },
    setTimeout(run, delay) {
      const timer = { run, delay };
      timers.add(timer);
      return timer;
    },
    clearTimeout: timer => timers.delete(timer),
  });
  const next = [...timers].find(timer => timer.delay === 27_000);
  assert.ok(next);
  assert.equal(view().balanceUpdatedAt, 100_000);
  now += next.delay;
  next.run();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(reads, 2);
  assert.equal(view().remainingText, "¥10.00");
  assert.ok([...timers].some(timer => timer.delay === 300_000));
  adapter.onOpenChange(false);
});

test("Claude keeps the open panel deadline after a failed display check without exposing old credit", async t => {
  let now = 1000, reads = 0, visible = false;
  const timers = new Set();
  const { adapter, view } = await mountClaudePreload(t, {
    "get-state": () => ({ mode: "1p", balanceEnabled: true }),
    balance: () => ({ amountCny: ++reads, autoRetryMs: 300_000 }),
    display: () => visible,
  }, {
    Date: { now: () => now },
    setTimeout(fn, ms) { const timer = { fn, ms }; timers.add(timer); return timer; },
    clearTimeout: timer => timers.delete(timer),
  });
  const fire = async ms => {
    const timer = [...timers].find(t => t.ms === ms);
    assert.ok(timer, "missing timer at " + ms);
    timers.delete(timer);
    now += ms;
    await timer.fn();
    await new Promise(resolve => setImmediate(resolve));
  };
  await fire(750);
  assert.equal(view().remainingText, "");
  assert.equal(reads, 1);
  visible = true;
  await fire(299_250);
  assert.equal(view().remainingText, "¥2.00");
  adapter.onOpenChange(false);
  assert.ok(![...timers].some(t => t.ms > 2000));
});

test("Claude preload distinguishes five-minute panel refresh from a manual click and preserves the deadline on focus", async t => {
  const calls = [], timers = new Set();
  let routeReads = 0;
  let now = 50_000;
  const clock = {
    Date: { now: () => now },
    setTimeout: (run, delay) => {
      const timer = { run, delay };
      timers.add(timer);
      return timer;
    },
    clearTimeout: timer => timers.delete(timer),
  };
  const poll = () => [...timers].find(timer => timer.delay > 2000);
  const settle = () => new Promise(resolve => setImmediate(resolve));
  const { adapter, document, view } = await mountClaudePreload(t, {
    "get-state": () => { routeReads++; return { mode: "1p", balanceEnabled: true }; },
    balance: reason => { calls.push(reason); return { amountCny: 9, updatedAt: 50_000 }; },
    display: () => true,
  }, clock);
  assert.deepEqual(calls, ["startup"]);
  assert.equal(view().balanceText, "剩余额度：¥9.00");
  assert.equal(poll().delay, 300_000);
  now += 4_999;
  await adapter.onRefresh();
  adapter.onOpen();
  await settle();
  assert.deepEqual(calls, ["startup"]);
  now++;
  await adapter.onRefresh();
  assert.deepEqual(calls, ["startup", "manual"]);
  assert.equal(poll().delay, 300_000);
  const win = document.defaultView;
  win.dispatchEvent(new win.Event("blur"));
  assert.equal(view().remainingText, "");
  assert.equal(timers.size, 0);
  now += 60_000;
  win.dispatchEvent(new win.Event("focus"));
  await settle();
  assert.deepEqual(calls, ["startup", "manual", "focus"]);
  assert.equal(poll().delay, 240_000);
  now += poll().delay;
  poll().run();
  await settle();
  assert.deepEqual(calls, ["startup", "manual", "focus", "timer"]);
  assert.equal(routeReads, 3, "only mount and the two explicit refresh clicks read the route");
  assert.equal(poll().delay, 300_000);
  adapter.onOpenChange(false);
  assert.equal(poll(), undefined);
});

test("Clipboard success alone never consumes a Claude handoff or edits ProseMirror directly", async t => {
  let cleared = 0;
  const { adapter, document, state, view } = await mountClaudePreload(t, {
    "take-handoff": () => ({ handoff: { fromMode: "3p", content: "progress" } }),
    "clear-handoff": () => { cleared++; return { ok: true }; },
  });
  state.hasPendingHandoff = true;
  await adapter.onRefresh();
  document.body.innerHTML = '<div class="ProseMirror" contenteditable="true"><p></p></div>';
  const editor = document.querySelector(".ProseMirror");
  editor.getBoundingClientRect = () => ({ width: 300, height: 80 });
  document.execCommand = action => action === "copy";
  await adapter.onSecondaryAction();
  assert.equal(cleared, 0);
  assert.equal(editor.innerHTML, "<p></p>");
  assert.match(view().secondaryActionLabel, /填入/);
});

test("Claude handoff retains unavailable drafts and reports clipboard failure accurately", async t => {
  let cleared = 0;
  const { adapter, document, view, state } = await mountClaudePreload(t, {
    "take-handoff": () => ({ handoff: { fromMode: "3p", content: "progress" } }),
    "clear-handoff": () => { cleared++; return { ok: true }; },
  });
  state.hasPendingHandoff = true;
  await adapter.onRefresh();
  document.execCommand = () => { throw new Error("clipboard unavailable"); };
  const taking = adapter.onSecondaryAction();
  assert.equal(view().busy, true);
  assert.equal(view().switchHint, "");
  await taking;
  assert.equal(cleared, 0);
  assert.match(view().errorText, /重试/);
  assert.equal(document.querySelector("textarea"), null);
  assert.match(view().secondaryActionLabel, /填入/);

  document.body.innerHTML = '<textarea aria-label="Composer">draft</textarea>';
  const editor = document.querySelector("textarea");
  editor.getBoundingClientRect = () => ({ width: 300, height: 80 });
  await adapter.onSecondaryAction();
  assert.match(editor.value, /^draft\n\n[\s\S]*progress/);
  assert.equal(cleared, 1);
  assert.match(view().noteText, /已填入/);
  assert.doesNotMatch(view().noteText, /并备份|已复制/);
});

test("Claude shows the confirmed destination only during the switch and restores the route on failure", async t => {
  const switches = [];
  const request = Promise.withResolvers();
  const { adapter, state, view } = await mountClaudePreload(t, {
    "switch-mode": payload => { switches.push({ ...payload }); return request.promise; },
  });
  state.brandName = "Fixture";
  state.hasCodeSessions = true;
  await adapter.onRefresh();
  await adapter.onSwitch();
  assert.equal(view().switchHint, "");
  assert.equal(view().routeText, "官方订阅");
  assert.match(view().noteText, /重启.*Code/);
  const switching = adapter.onConfirmSecondary();
  assert.equal(view().busy, true);
  assert.equal(view().confirmPending, false);
  assert.equal(view().routeLabel, "目标线路");
  assert.equal(view().routeText, "Fixture 网关");
  assert.equal(view().activeSlot, "official");
  assert.match(view().switchHint, /重启/);
  assert.equal(view().noteText, "");
  await adapter.onSwitch();
  await adapter.onConfirmSwitch();
  await adapter.onConfirmSecondary();
  assert.deepEqual(switches, [{ targetMode: "3p", confirmed: true }]);
  request.reject(new Error("IPC failed"));
  await switching;
  assert.equal(view().busy, false);
  assert.equal(view().switchHint, "");
  assert.equal(view().routeLabel, "当前线路");
  assert.equal(view().routeText, "官方订阅");
  assert.match(view().errorText, /重试/);
});

test("Claude handoff is offered at confirmation and keeps repeated short turns only when chosen", async t => {
  let saved;
  const switches = [];
  const { adapter, document, view } = await mountClaudePreload(t, {
    "save-handoff": (payload) => { saved = payload; return { ok: true }; },
    "switch-mode": (payload) => { switches.push({ ...payload }); return { ok: true }; },
  });
  document.body.innerHTML = [
    '<main><article><div data-testid="user-message">好</div></article>',
    '<article><div class="font-claude-response">next</div>',
    '<div role="dialog">hidden dialog</div><textarea>draft</textarea></article>',
    '<article><div data-testid="user-message">好</div></article></main>',
  ].join("");
  await adapter.onRefresh();
  assert.equal(view().secondaryActionLabel, "");
  await adapter.onSecondaryAction();
  assert.equal(saved, undefined);
  await adapter.onSwitch();
  assert.equal(view().confirmLabel, "带上当前对话并切换");
  assert.equal(view().confirmSecondaryLabel, "仅切换线路");
  assert.match(view().noteText, /网关.*重启.*本机.*不会自动发送/);
  adapter.onCancelSwitch();
  await adapter.onConfirmSwitch();
  assert.deepEqual(switches, []);
  await adapter.onSwitch();
  await adapter.onConfirmSecondary();
  assert.equal(saved, undefined);
  assert.deepEqual(switches, [{ targetMode: "3p", confirmed: true }]);
  await adapter.onSwitch();
  await adapter.onConfirmSwitch();
  assert.equal(saved.content, "【用户】\n好\n\n---\n\n【Claude】\nnext\n\n---\n\n【用户】\n好");
  assert.equal(switches.length, 2);
});

test("Claude offers Code sync without a chat and skips it on route-only switches", async t => {
  const switches = [];
  let saved = 0;
  const { adapter, document, state, view } = await mountClaudePreload(t, {
    "save-handoff": () => { saved++; return { ok: true }; },
    "switch-mode": (payload) => { switches.push({ ...payload }); return { ok: true }; },
  });
  document.body.innerHTML = "<main><p>Welcome</p><article><button>Menu</button></article></main>";
  await adapter.onSwitch();
  assert.equal(view().confirmLabel, "确认切换");
  assert.equal(view().confirmSecondaryLabel, "");
  await adapter.onConfirmSecondary();
  assert.equal(switches.length, 0);
  state.mode = "3p";
  state.hasCodeSessions = true;
  await adapter.onSwitch();
  assert.equal(view().confirmLabel, "带上任务进展并切换");
  assert.equal(view().confirmSecondaryLabel, "仅切换线路");
  assert.match(view().noteText, /官方订阅.*重启.*Code/);
  await adapter.onConfirmSecondary();
  await adapter.onSwitch();
  const switching = adapter.onConfirmSwitch();
  assert.equal(view().routeLabel, "目标线路");
  assert.equal(view().routeText, "官方订阅");
  assert.equal(view().activeSlot, "provider");
  await switching;
  assert.equal(view().switchHint, "");
  assert.equal(saved, 0);
  assert.deepEqual(switches, [
    { targetMode: "1p", confirmed: true },
    { targetMode: "1p", confirmed: true, syncCode: true },
  ]);
});

test("Claude main process checks for eligible Code indexes and copies only on explicit consent", async t => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "cca-code-choice-"));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  const rootDir = path.join(tmp, "provider");
  const firstPartyRootDir = path.join(tmp, "official");
  const bucket = (root) => path.join(root, "claude-code-sessions",
    "28d92e8d-e9e5-4b3c-8308-60d4b2c7543e", "00000000-0000-4000-8000-000000000001");
  fs.mkdirSync(bucket(rootDir), { recursive: true });
  fs.mkdirSync(bucket(firstPartyRootDir), { recursive: true });
  const config = path.join(rootDir, "claude_desktop_config.json");
  const original = JSON.stringify({ deploymentMode: "3p" });
  fs.writeFileSync(config, original);
  const { electron, inspect } = createMockElectron();
  portal.installClaudePortalMain(electron, {
    force: true, rootDir, firstPartyRootDir, claudeHome: tmp,
    config: { brandName: "Fixture", allowModeRelaunch: true },
  });
  const frame = { url: "app://-/index.html" };
  const event = { senderFrame: frame, sender: { mainFrame: frame } };
  const getState = inspect().handlers.get("cca-claude-portal:get-state");
  const switchMode = inspect().handlers.get("cca-claude-portal:switch-mode");
  const file = "local_11223344.json";
  const src = path.join(bucket(rootDir), file);
  const dst = path.join(bucket(firstPartyRootDir), file);
  assert.equal((await getState(event)).hasCodeSessions, false);
  fs.writeFileSync(src, "{");
  assert.equal((await getState(event)).hasCodeSessions, false);
  fs.writeFileSync(src, JSON.stringify({ sessionId: "local_11223344" }));
  const state = await getState(event);
  assert.equal(state.hasCodeSessions, true);
  assert.doesNotMatch(JSON.stringify(state), /local_11223344/);
  await switchMode(event, { targetMode: "1p", confirmed: true });
  assert.equal(fs.existsSync(dst), false);
  fs.writeFileSync(config, original);
  const result = await switchMode(event, { targetMode: "1p", confirmed: true, syncCode: true });
  assert.equal(result.codeSync.synced, 1);
  assert.equal(fs.readFileSync(dst, "utf8"), fs.readFileSync(src, "utf8"));
});

test("Claude refresh and link errors are visible and stale switches cannot be confirmed", async t => {
  const handlers = { "open-action": () => ({ ok: false }) };
  let switches = 0;
  handlers["switch-mode"] = () => { switches++; return { ok: true }; };
  const { adapter, view } = await mountClaudePreload(t, handlers);
  assert.equal(await adapter.onRefresh(), true);
  await adapter.onOpenAction("missing");
  assert.match(view().errorText, /打开/);
  await adapter.onSwitch();
  assert.equal(view().confirmPending, true);
  handlers["get-state"] = () => { throw new Error("unavailable"); };
  assert.equal(await adapter.onRefresh(), false);
  assert.equal(view().activeSlot, "unknown");
  assert.equal(view().allowSwitch, false);
  await adapter.onConfirmSwitch();
  assert.equal(switches, 0);
});

test("Claude ignores an older failed state read and clears only recovered route errors on focus", async t => {
  const handlers = {};
  const { adapter, document, state, view } = await mountClaudePreload(t, handlers);
  const delayed = Promise.withResolvers();
  handlers["get-state"] = () => delayed.promise;
  const older = adapter.onRefresh();
  state.balanceEnabled = true;
  state.actions = [{ id: "balance", label: "充值" }];
  delete handlers["get-state"];
  handlers.balance = () => null;
  assert.equal(await adapter.onRefresh(), true);
  delayed.resolve({ ok: false });
  assert.equal(await older, null);
  assert.equal(view().activeSlot, "official");
  assert.equal(view().errorText, "");
  assert.equal(view().actions[0].id, "balance");
  assert.equal(view().remainingText, "");

  handlers["get-state"] = () => null;
  assert.equal(await adapter.onRefresh(), false);
  assert.match(view().errorText, /无法读取线路状态/);
  delete handlers["get-state"];
  const win = document.defaultView;
  win.dispatchEvent(new win.Event("focus"));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(view().activeSlot, "official");
  assert.equal(view().errorText, "");
  adapter.onOpenChange(false);
});

test("Claude ignores superseded link replies without masking a real switch error", async t => {
  const handlers = {};
  const { adapter, state, view } = await mountClaudePreload(t, handlers);
  const late = Promise.withResolvers();
  handlers["open-action"] = () => late.promise;
  const older = adapter.onOpenAction("balance");
  handlers["open-action"] = () => ({ ok: true });
  await adapter.onOpenAction("balance");
  late.resolve({ ok: false });
  await older;
  assert.equal(view().errorText, "");
  state.hasSaved3pProfile = false;
  await adapter.onRefresh();
  await adapter.onSwitch();
  await adapter.onOpenAction("balance");
  assert.equal(view().errorText, "尚未配置网关线路");
});

test("Claude installs the footer without accessing native menu or window classes", () => {
  const { electron, inspect } = createMockElectron();
  for (const key of ["Menu", "Tray", "BrowserWindow"]) {
    Object.defineProperty(electron, key, { get() { throw new Error("native menu unavailable"); } });
  }
  const result = portal.installClaudePortalMain(electron, { force: true, config: { brandName: "Fixture" } });
  assert.equal(result.installed, true);
  assert.equal(typeof inspect().handlers.get("cca-claude-portal:get-state"), "function");
});

test("Claude footer recognizes traditional Chinese account actions outside an identified rail", () => {
  const file = path.join(__dirname, "../crates/adapters/claude/src/portal/preload.js");
  const source = fs.readFileSync(file,"utf8");
  const body = source.slice(source.indexOf("function findClaudeSidebarAnchor("),source.indexOf("function renderState("));
  const resolve = new Function("document","window","isSignInView",body+"\nreturn findClaudeSidebarAnchor;");
  const rect={left:8,top:680,bottom:716,height:36};
  const helpers={isElementVisible:()=>true,resolveSidebarBounds:()=>({}),measureLabelEnd:()=>0};
  for(const label of ["設定","帳戶","個人資料","帳號","開啟設定"]){
    const el={textContent:label, getBoundingClientRect:()=>rect,getAttribute:key=>key==="aria-label"?label:""};
    const find=resolve({querySelector:()=>null,querySelectorAll:q=>q==="nav, aside"?[]:[el]},{innerHeight:720},()=>false);
    assert.equal(find(helpers)?.button,el,label);
  }
});
