const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const { runPortalPreload } = require("./portal-preload-fixture.cjs");
const { loadPortalMainSource, routeWindow } = require("./portal-main-fixture.cjs");
const portalMain = require('../crates/adapters/antigravity/src/portal/main.cjs');

test('legacy Antigravity gateway balance pins only a verified HTTPS TUN pair', async t => {
  const { EventEmitter } = require('node:events');
  const { Readable } = require('node:stream');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-pinned-'));
  const routeStatePath = path.join(root, 'route.json');
  t.after(() => {
    fs.unlinkSync(routeStatePath);
    fs.rmdirSync(root);
  });
  const gateway = 'https://gateway.example.test/v1';
  const endpoint = gateway + '/usage';
  const v4 = { family: 4, address: '198.19.8.3' };
  const v6 = { family: 6, address: '2001:2::4' };
  const direct = { family: 4, address: '8.8.8.8' };
  let answers, lookups = 0;
  const selected = [];
  const load = id => {
    if (id === 'dns' || id === 'node:dns') return { lookup(host, options, done) {
      lookups++;
      assert.equal(host, 'gateway.example.test');
      assert.equal(options.all, true);
      done(null, answers);
    }};
    if (id === 'node:https') return { request(url, options, done) {
      const request = new EventEmitter();
      request.end = () => options.lookup(new URL(url).hostname, { all: true }, (error, rows) => {
        if (error) return request.emit('error', error);
        selected.push({ rows, url: String(url), tls: options.rejectUnauthorized, auth: options.headers.Authorization });
        const stream = Readable.from([Buffer.from('{"scope":"accountAvailable","currency":"CNY","balance":42}')]);
        done(Object.assign(stream, { statusCode: 200, headers: { 'content-type': 'application/json' } }));
      });
      return request;
    }};
    if (id === 'node:http' || id === 'http' || id === 'https') throw Error('unexpected transport');
    return require(id);
  };
  const source = loadPortalMainSource('../crates/adapters/antigravity/src/portal/main.cjs');
  const { createRuntime } = new Function('require', 'module', source + '\nreturn module.exports;')(load, {});
  const read = async (origin = gateway, balanceEndpointUrl = endpoint, slot = 'provider') => {
    fs.writeFileSync(routeStatePath, JSON.stringify({ slot, gatewayUrl: origin, wireProtocol: 'openai',
      secretRef: 'test-key', models: ['fixture'] }));
    const runtime = createRuntime({
      config: { routeStatePath, balanceEndpointUrl },
      readSecret: () => 'fixture-only',
      isPrivacyHidden: () => false,
    });
    return runtime.querySnapshot({ includeAmount: true, manual: true });
  };

  // No custom fetcher: exercise the legacy querySnapshot -> defaultFetchJson
  // request, replacing only the DNS and HTTPS socket implementations.
  for (answers of [[direct], [v4], [v4, v6], [v6, v4, v6], [v4, { family: 6, address: '2001:0002:0000:0:0:0:0:4' }]]) {
    const next = await read();
    assert.equal(next.amountDisplay, '¥42.00', JSON.stringify(answers));
    assert.deepEqual(selected.at(-1), { rows: [answers[0] === direct ? direct : v4], url: endpoint,
      tls: true, auth: 'Bearer fixture-only' });
  }
  const valid = selected.length;
  for (answers of [[v6], [direct, v6], [v4, v6, direct], [v4, {family: 6, address: '2001:2:1::1'}],
      [v4, {family: 4, address: '127.0.0.1'}], [v4, v6, {family: 4, address: '169.254.169.254'}],
      [{family: 6, address: v4.address}, v6]]) {
    assert.equal((await read()).amountDisplay, null);
  }
  answers = [v4, v6];
  const shared = require('../crates/adapters/shared/portal-main-helpers.cjs');
  await assert.rejects(shared.pinnedJsonRequest(load, endpoint, { legacyBalance: true }), /address/);
  const attempts = lookups;
  for (const url of ['https://198.19.8.3/v1', 'https://[2001:2::4]/v1', 'http://127.0.0.1/v1']) {
    assert.equal((await read(url, url + '/usage')).amountDisplay, null);
  }
  assert.equal((await read(gateway, 'https://other.example.test/usage')).amountDisplay, null);
  assert.equal((await read(gateway, endpoint, 'official')).amountDisplay, null);
  assert.equal(lookups, attempts);
  assert.equal(selected.length, valid);
});

test('Antigravity routes at LS launch, restores model metadata and never persists secondary credentials', async t => {
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'cca-ag-groups-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const routeStatePath=path.join(dir,'route.json'),userConfigPath=path.join(dir,'config.json');
  const primary='mock-primary',secondary='mock-secondary',gatewayUrl='https://models.example.test/v1';
  const route={slot:'provider',gatewayUrl,wireProtocol:'openai',models:['gpt-6.3-astra'],
    secretRef:'cca-ag-portal:gateway-api-key'};
  fs.writeFileSync(routeStatePath,JSON.stringify(route));
  const config={gateway:{url:gatewayUrl,enabled:true,apiKey:primary},
    models:{defaultModelId:route.models[0]},plugins:{demo:true}};
  fs.writeFileSync(userConfigPath,JSON.stringify(config));
  const read=()=>JSON.parse(fs.readFileSync(userConfigPath,'utf8'));
  let key=primary,hidden=false,denied=false;
  function boot(bridge={}){
    const handlers=new Map();
    const frame={url:'http://127.0.0.1:4321/'};
    const electron={app:{getPath:()=>dir},safeStorage:{isEncryptionAvailable:()=>true,
      encryptString:s=>Buffer.from([...s].reverse().join('')),decryptString:b=>[...b.toString()].reverse().join('')},
      ipcMain:{handle:(k,fn)=>handlers.set(k,fn)}};
    const runtime=portalMain.createRuntime({electron,...bridge,config:{routeStatePath,userConfigPath,brandName:'Fixture',modelEndpoint:'https://models.example.test/v1/models'},
      isPrivacyHidden:()=>hidden,readSecret:()=>key,fetchModels:async (_,init)=>{
        const first=init.headers.Authorization==='Bearer '+primary;
        if (!first && denied) return new Response(null,{status:403});
        return Response.json({data:first?[{id:route.models[0],context_window:bridge.hub?1000000:undefined}]:[
          {id:route.models[0]},{id:'gemini-4-pro',context_window:256000,max_output_tokens:8192,
            reasoning_efforts:['low','high'],thinking_budget:2048},
          {id:'gemini-4.1-pro',context_length:128000},{id:'gemini-4-image'}]});
      }});
    runtime.install();
    return {runtime,group:input=>handlers.get('cca:ag-portal:groups')({senderFrame:frame,sender:{mainFrame:frame}},input)};
  }
  const old=boot();
  await old.runtime.prepareModels();
  const status=await old.group({op:'status'});
  const added=await old.group({op:'add',revision:status.revision,key:secondary});
  assert.equal(added.choices.length,3);
  assert.equal(added.choices[0].index,0);
  assert.equal(added.choices[2].context,128000);
  const selected=await old.group({op:'select',revision:added.revision,model:'gemini-4-pro'});
  assert.equal(selected.preferred,'gemini-4-pro');
  assert.ok(!JSON.stringify(selected).includes(secondary));
  const env={};
  old.runtime.applyLsEnv(env);
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY,primary);
  const {runtime}=boot();
  const restore=await runtime.prepareModels();
  runtime.applyLsEnv(env);
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY,secondary);
  assert.equal(env.AGY_LLM_GATEWAY_MODELS,'gemini-4-pro,gemini-4.1-pro');
  const staged=read();
  assert.equal(staged.models.defaultModelId,'gemini-4-pro');
  assert.equal(staged.models.list[0].maxTokens,256000);
  assert.equal(staged.models.list[0].maxOutputTokens,8192);
  assert.equal(staged.models.list[0].supportsThinking,true);
  assert.equal(staged.models.list[0].thinkingBudget,2048);
  assert.equal(staged.models.list[1].maxTokens,128000);
  assert.ok(!fs.readdirSync(dir).some(name=>fs.readFileSync(path.join(dir,name),'utf8').includes(secondary)));
  staged.plugins.new=true;
  fs.writeFileSync(userConfigPath,JSON.stringify(staged));
  restore();
  assert.deepEqual(read().models,config.models);
  assert.equal(read().plugins.new,true);
  await t.test('same trajectory across native restarts, busy/size guards, credential rollback and relaunch',async t=>{
    const history=[],methods=[],id='cascade-fixture',stamp='trajectory';
    const compactHint='上下文过长，请输入 / 选「压缩对话」';
    const newChatHint='上下文过长，请新建会话。';
    const compact=type=>({commands:[{info:{name:'compact',type}}]});
    let slashList=compact('SLASH_COMMAND_TYPE_SYSTEM');
    let mode='ok',active,app,steps=13,used=45000,checkpoints=[12];
    const start=async()=>{
      const done=await app.runtime.prepareModels();
      const env={};
      try {
        if (mode==='profile-race' && active===route.models[0]) {
          hidden=true;
          try { assert.throws(()=>app.runtime.applyLsEnv(env),/credential/); }
          finally { hidden=false; }
          assert.equal(env.AGY_LLM_GATEWAY_API_KEY,undefined);
          mode='ok';
          throw Error('blocked before launch');
        }
        app.runtime.applyLsEnv(env);
        active=read().models.defaultModelId;
        history.push([active,env.AGY_LLM_GATEWAY_API_KEY]);
        if (mode==='fail' && active==='gemini-4-pro') throw Error('startup');
      } finally { done?.(); }
    };
    const bridge={languageServer:{ccaRestartForRoute:start},hub:{
      onlyWindow:()=>mode!=='windows',
      singleWindow:()=>mode!=='windows',
      view:async(_sender,conversation,previous,expected)=>{
        assert.equal(conversation,id);
        if (mode==='new-draft' && !previous && active==='gemini-4-pro') throw Error('busy');
        const after=expected==='gemini-4-pro';
        return {page:after&&mode==='old-page'?previous:'page-'+history.length,
          model:after&&mode==='stale-picker'?route.models[0]:active};
      },
      call:async(method,payload)=>{
        methods.push(method);
        if (method==='GetSlashCommands') {
          assert.deepEqual(payload,{cascadeId:id});
          if (slashList instanceof Error) throw slashList;
          return slashList;
        }
        if (method==='GetAllCascadeTrajectories') return {trajectorySummaries:{
          [id]:{trajectoryId:stamp,stepCount:mode==='missing'&&active==='gemini-4-pro'?8:steps,status:'CASCADE_RUN_STATUS_IDLE'},
          another:{status:'CASCADE_RUN_STATUS_IDLE',hasActiveChildren:mode==='busy'||(mode==='new-task'&&active==='gemini-4-pro'),
            backgroundTaskCount:mode==='terminal'?1:0,hasRunningSubagents:mode==='subagent'},
        }};
        if (method==='StreamAgentStateUpdates') {
          assert.equal(payload.conversationId,id);
          assert.equal(payload.initialGeneratorMetadatasPageBounds.endIndexExclusive,0);
          const lost=['lost-checkpoint','new-draft'].includes(mode)&&active==='gemini-4-pro';
          if (mode==='timeout') throw Error('timeout');
          return {conversationId:mode==='other'?'unrelated':id,trajectoryId:stamp,
            status:'CASCADE_RUN_STATUS_IDLE',fullyIdle:mode!=='running',openElsewhere:mode==='elsewhere',
            mainTrajectoryUpdate:{stepsUpdate:{totalLength:steps,indices:[steps-1],steps:lost?[]:mode==='long-chat'?
              [{type:'CORTEX_STEP_TYPE_PLANNER_RESPONSE',status:'CORTEX_STEP_STATUS_DONE'}]:[{
              type:'CORTEX_STEP_TYPE_CHECKPOINT',
              status:({cancel:'CORTEX_STEP_STATUS_CANCELED',interrupted:'CORTEX_STEP_STATUS_INTERRUPTED',
                error:'CORTEX_STEP_STATUS_ERROR'})[mode]??'CORTEX_STEP_STATUS_DONE',
              checkpoint:{modelSummarizationFailed:mode==='failed',usedFallbackSummary:mode==='fallback'},
            }]}},
            compactionInfo:{compactedAtStepIndices:lost?[4]:checkpoints},
            contextWindowUsage:mode==='unknown'?undefined:{estimatedTokensUsed:mode==='large'?300000:used,
              maxContextTokens:1000000,lastStepIndex:mode==='long-chat'?steps-1:steps-2,
              estimatedAfterCompaction:mode!=='stale' && mode!=='long-chat'}};
        }
        if (method==='LoadTrajectory') {assert.equal(payload.cascadeId,id);return {};}
        if (method==='GetCascadeModelConfigData') return {clientModelConfigs:[{modelId:active,modelOrAlias:{model:'NEO'}}],
          defaultOverrideModelConfig:{modelOrAlias:{model:mode==='wrong'&&active==='gemini-4-pro'?'OTHER':'NEO'}}};
        assert.fail(method);
      },
    }};
    app=boot(bridge);
    await start();
    let revision=selected.revision;
    const change=model=>app.group({op:'switch',model,revision,cascadeId:id});
    const back=await change(route.models[0]);
    assert.equal(back.switched,true,back.error);
    revision=back.revision;
    assert.deepEqual(history, [['gemini-4-pro',secondary],[route.models[0],primary]]);
    for (mode of ['busy','windows','large','stale','cancel','failed','fallback','terminal','subagent','running',
      'unknown','timeout','other','elsewhere']) {
      await t.test('refuse before reload: '+mode,async()=>{
        const before=methods.length;
        const result=await change('gemini-4-pro');
        assert.ok(result.error);
        assert.equal(methods.slice(before).includes('GetSlashCommands'),mode==='large');
        if (mode==='unknown') assert.match(result.error,/无法确认上下文用量/);
        if (mode==='stale') assert.match(result.error,/等待原生/);
        assert.equal(history.length,2);
      });
    }
    for (mode of ['wrong','missing','fail','old-page','stale-picker','lost-checkpoint']) {
      await t.test('restore original group: '+mode,async()=>{
        assert.match((await change('gemini-4-pro')).error,/已恢复/);
        assert.deepEqual(history.slice(-2),[['gemini-4-pro',secondary],[route.models[0],primary]]);
      });
    }
    mode='profile-race';
    const attempts=history.length;
    assert.match((await change('gemini-4-pro')).error,/已恢复/);
    assert.deepEqual(history.slice(attempts),[[route.models[0],primary]]);
    for (const activity of ['new-task','new-draft']) {
      await t.test('avoid second reload during '+activity,async()=>{
        mode=activity;
        const before=history.length;
        assert.match((await change('gemini-4-pro')).error,/未确认/);
        assert.deepEqual(history.slice(before),[['gemini-4-pro',secondary]]);
        mode='ok';
        app=boot(bridge);
        await start();
        assert.deepEqual(history.at(-1),[route.models[0],primary]);
      });
    }
    const forward=await change('gemini-4-pro');
    assert.ok(forward.switched,forward.error);
    app=boot(bridge);
    await start();
    assert.deepEqual(history.at(-1),['gemini-4-pro',secondary]);
    assert.deepEqual(read().models,config.models);
    await t.test('native checkpoints across repeated key changes and cold starts',async()=>{
      revision=forward.revision;
      for (const [model,expected] of [[route.models[0],primary],['gemini-4.1-pro',secondary],
        [route.models[0],primary],['gemini-4-pro',secondary]]) {
        steps+=6;
        checkpoints=[...checkpoints,steps-1];
        const n=history.length;
        mode='stale';
        assert.match((await change(model)).error,/等待原生/);
        assert.equal(history.length,n);
        mode='ok';
        used=model==='gemini-4.1-pro'?115201:54000;
        if (used===115201) {
          assert.equal((await change(model)).error,compactHint);
          assert.equal(history.length,n);
          used=115200;
        }
        const before=methods.length;
        const switched=await change(model);
        assert.ok(switched.switched,switched.error);
        assert.ok(!methods.slice(before).includes('GetSlashCommands'));
        revision=switched.revision;
        app=boot(bridge);
        await start();
        assert.deepEqual(history.slice(n),[[model,expected],[model,expected]]);
        assert.deepEqual(read().models,config.models);
      }
    });
    for (const [model,limit] of [['gemini-4-pro',256000],['gemini-4.1-pro',128000]]) {
      await t.test('1M to '+limit+' with 300K history waits for a native checkpoint before rebinding',async t=>{
        const source=await change(route.models[0]);
        assert.ok(source.switched,source.error);
        revision=source.revision;
        const starts=history.length;
        methods.length=0;
        steps+=8;
        mode='long-chat';
        used=300000;
        const original=await app.group({op:'status'});
        assert.equal(original.preferred,route.models[0]);
        for (const [name,list,hint] of [
          ['native',compact('SLASH_COMMAND_TYPE_SYSTEM'),compactHint],
          ['same-name skill',compact('SLASH_COMMAND_TYPE_SKILL'),newChatHint],
          ['no commands',{},newChatHint],
          ['lookup timeout',Error('timeout'),newChatHint],
          ['native numeric enum',compact(1),compactHint],
        ]) {
          await t.test('over limit: '+name,async()=>{
            slashList=list;
            const before=methods.length;
            assert.equal((await change(model)).error,hint);
            assert.deepEqual(methods.slice(before),['GetAllCascadeTrajectories','StreamAgentStateUpdates','GetSlashCommands']);
            assert.equal(history.length,starts);
            assert.deepEqual(history.at(-1),[route.models[0],primary]);
            assert.deepEqual(await app.group({op:'status'}),original);
          });
        }
        // Even a plausible low estimate must not authorize a handoff when the
        // client's latest checkpoint failed, was interrupted or was canceled.
        for (const outcome of ['cancel','interrupted','error','failed','fallback']) {
          await t.test('retain original session and key after compact: '+outcome,async()=>{
            mode=outcome;
            used=45000;
            steps++;
            const before=methods.length;
            assert.match((await change(model)).error,/压缩未成功/);
            assert.deepEqual(methods.slice(before),['GetAllCascadeTrajectories','StreamAgentStateUpdates']);
            assert.equal(history.length,starts);
            assert.deepEqual(history.at(-1),[route.models[0],primary]);
            assert.deepEqual(await app.group({op:'status'}),original);
            assert.deepEqual(read().models,config.models);
          });
        }
        used=300000;
        // A checkpoint is supplied by the simulated client, never by a portal message.
        checkpoints=[...checkpoints,steps];
        steps++;
        mode='stale';
        assert.match((await change(model)).error,/等待原生/);
        mode='ok';
        used=limit+1;
        assert.equal((await change(model)).error,compactHint);
        assert.equal(history.length,starts);
        assert.deepEqual(history.at(-1),[route.models[0],primary]);
        assert.ok(!methods.includes('LoadTrajectory'));
        steps+=2;
        checkpoints=[...checkpoints,steps-1];
        used=45000;
        const result=await change(model);
        assert.ok(result.switched,result.error);
        revision=result.revision;
        assert.deepEqual(history.slice(starts),[[model,secondary]]);
        assert.equal(methods.filter(m=>m==='LoadTrajectory').length,1);
        assert.ok(!methods.includes('SendUserCascadeMessage'));
        app=boot(bridge);
        await start();
        assert.deepEqual(history.at(-1),[model,secondary]);
      });
    }
  });
  // A crash skips finally. The next launch restores the previous default,
  // including when discovery is no longer permitted.
  await runtime.prepareModels();
  runtime.applyLsEnv(env);
  hidden=true;
  await boot().runtime.prepareModels();
  assert.deepEqual(read().models,config.models);
  hidden=false;
  denied=true;
  const offline=boot();
  await offline.runtime.prepareModels();
  offline.runtime.applyLsEnv(env);
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY,undefined);
  assert.equal(env.AGY_LLM_GATEWAY_MODELS,undefined);
  const paused=await offline.group({op:'status'});
  assert.match(paused.notice,/原模型不可用/);
  assert.match(paused.groups[0],/无访问权限/);
  assert.deepEqual(paused.choices.map(r=>r.id),[route.models[0]]);
  denied=false;
  const recovered=boot();
  const restoreRecovered=await recovered.runtime.prepareModels();
  recovered.runtime.applyLsEnv(env);
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY,secondary);
  restoreRecovered();
  key='rotated';
  runtime.applyLsEnv(env);
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY,key);
  assert.equal(env.AGY_LLM_GATEWAY_MODELS,route.models[0]);
  key=primary;
  const done=await runtime.prepareModels();
  runtime.applyLsEnv(env);
  const custom=read();
  custom.models={defaultModelId:'custom',list:[{modelId:'custom'}]};
  fs.writeFileSync(userConfigPath,JSON.stringify(custom));
  done();
  assert.deepEqual(read(),custom);
});

test('Antigravity discovers only the active key’s chat models at native service start', async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-catalog-'));
  t.after(() => fs.rmSync(dir, {recursive:true, force:true}));
  const routeStatePath = path.join(dir, 'route.json');
  let key = 'fixture-one', hidden = false;
  const calls = [];
  const start = async (patch = {}) => {
    fs.writeFileSync(routeStatePath, JSON.stringify({
      slot:'provider', gatewayUrl:'https://models.example.test/v1', wireProtocol:'openai',
      models:['claude-sonnet-5-6'], secretRef:'cca-ag-portal:gateway-api-key', ...patch,
    }));
    const runtime = portalMain.createRuntime({
      config:{routeStatePath,brandName:'Fixture',modelEndpoint:'https://models.example.test/v1/models'}, readSecret:()=>key, isPrivacyHidden:()=>hidden,
      fetchModels:async (url,init)=>{
        calls.push([url,init.headers.Authorization,init.redirect]);
        if (key === 'offline') throw Error('offline');
        const data = ['gpt-6.4-astra','gemini-4-carbon','gemini-4-image','claude-sonnet-5-6',
          'gpt-6.4-astra','untrusted,model'].map(id=>({id}));
        return Response.json({data});
      },
    });
    await runtime.prepareModels();
    return () => {
      const env = {};
      runtime.applyLsEnv(env);
      return env.AGY_LLM_GATEWAY_MODELS;
    };
  };
  const current = await start();
  assert.equal(current(), 'claude-sonnet-5-6,gpt-6.4-astra,gemini-4-carbon');
  assert.deepEqual(calls,[['https://models.example.test/v1/models','Bearer fixture-one','error']]);
  key = 'fixture-two';
  assert.equal(current(), 'claude-sonnet-5-6');
  assert.equal((await start({wireProtocol:'genai',models:[]}))(), 'gemini-4-carbon');
  assert.equal((await start({models:['gpt-5']}))(), 'gpt-5');
  key = 'offline';
  assert.equal((await start())(), 'claude-sonnet-5-6');
  const count = calls.length;
  await start({tierFlash:'gemini-4-carbon'});
  await start({models:['gpt-5','gpt-6']});
  await start({gatewayUrl:'https://models.example.test.example/v1'});
  await start({slot:'official'});
  key = '';
  await start();
  key = 'private';
  hidden = true;
  await start();
  assert.equal(calls.length,count);
});

test('Antigravity generation mismatch keeps the UI recoverable and blocks both gateway and OAuth traffic', async t => {
  const config = {...managerConfig(t), allowRouteSwitch:true};
  const route={slot:'provider',gatewayUrl:'https://old.example.test',wireProtocol:'genai',secretRef:'route-ref',generation:'old'};
  fs.writeFileSync(config.routeStatePath, JSON.stringify(route));
  let calls = 0, poll = 0;
  const runtime = portalMain.createRuntime({config,readCredential:request=>{
    calls++;
    assert.deepEqual(JSON.parse(request),{secretRef:route.secretRef,generation:'old',
      gatewayUrl:route.gatewayUrl,wireProtocol:'genai'});
    throw Error('credential changed');
  },languageServer:{ccaRestartForRoute:async()=>{}},readBalance:()=>{poll++;},isPrivacyHidden:()=>false});
  const env = {AGY_LLM_GATEWAY_API_KEY:'stale'};
  runtime.applyLsEnv(env);
  assert.equal(calls,1);
  assert.equal(new URL(env.AGY_LLM_GATEWAY_URL).hostname,'127.0.0.1');
  assert.equal(new URL(env.AGY_LLM_GATEWAY_URL).port,'0');
  assert.equal(env.AGY_LLM_GATEWAY_WIRE_PROTOCOL,'genai');
  assert.notEqual(env.AGY_LLM_GATEWAY_API_KEY,'stale');
  const snap = await runtime.querySnapshot({autoBalance:true});
  assert.equal(snap.activeSlot,'provider');
  assert.equal(snap.gatewayBlocked,true);
  assert.equal(poll,0);
  assert.equal((await runtime.switchRoute('official')).ok,true);
  runtime.applyLsEnv(env);
  assert.deepEqual(env,{});
});

test('a stale credential cannot trigger a balance call before language server startup', async t => {
  const config=managerConfig(t,'provider');
  const route=JSON.parse(fs.readFileSync(config.routeStatePath,'utf8'));
  fs.writeFileSync(config.routeStatePath,JSON.stringify({...route,generation:'stale',wireProtocol:'openai'}));
  let sent=0;
  const runtime=portalMain.createRuntime({config,readCredential:()=>'',isPrivacyHidden:()=>false,
    readBalance:()=>{sent++;}});
  const state=await runtime.querySnapshot({autoBalance:true});
  assert.equal(sent,0);
  assert.equal(state.gatewayBlocked,true);
  assert.equal(state.allowRouteSwitch,true);
});

test('local gateways are opt-in, support default port and do not poll balances or models', async t => {
  const config = {...managerConfig(t), allowCustomEndpoints:true, modelEndpoint:'https://gw.example/v1/models'};
  let requests = 0;
  for (const gatewayUrl of [' HTTP://localhost/v1 ', 'http://127.0.0.1:80', 'http://[::1]:1234/api']) {
    fs.writeFileSync(config.routeStatePath, JSON.stringify({slot:'provider',gatewayUrl,wireProtocol:'openai',secretRef:'ref'}));
    const runtime = portalMain.createRuntime({config,readSecret:()=> 'local', isPrivacyHidden:()=>false,
      fetchModels:()=>{requests++;}, readBalance:()=>{requests++;}});
    await runtime.prepareModels();
    const env = {};
    runtime.applyLsEnv(env);
    assert.equal(env.AGY_LLM_GATEWAY_API_KEY, 'local');
    assert.equal(new URL(env.AGY_LLM_GATEWAY_URL).href, new URL(gatewayUrl).href);
    const snap = await runtime.querySnapshot({autoBalance:true});
    assert.equal(snap.localGateway, true);
    assert.equal(snap.amountDisplay, null);
  }
  assert.equal(requests, 0);
});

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
  const handlers = new Map();
  const runtime = portalMain.createRuntime({
    electron: {
      ipcMain: { handle: (ch, fn) => handlers.set(ch, fn) },
      shell: { openExternal: async () => {} },
    },
    languageServer: { ccaRestartForRoute: async () => { restarts += 1; } },
    readSecret: (ref) => (ref === 'gw-key' ? 'sk-secret-provider' : ''),
    fetchJson: async () => ({ keyValid: true, displayAmount: '$42.00' }),
    config: {
      brandName: 'CCA Portal',
      routeStatePath: routeFile,
      userConfigPath: path.join(tmpDir, 'user-config.json'),
      balanceEndpointUrl: 'https://gateway.example.com/v1/usage',
      websiteUrl: 'https://portal.example.com',
      allowRouteSwitch: true,
    },
  });

  runtime.install();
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
  const pref = path.join(tmpDir, 'privacy-mode.json');
  const guard = path.join(tmpDir, 'privacy-display.guard');
  assert.equal((await runtime.querySnapshot({ includeAmount: true })).amountMasked, true);
  fs.writeFileSync(guard, '');
  for (const malformed of ['{}', 'null', '0', 'false'.padEnd(65)]) {
    fs.writeFileSync(pref, malformed);
    assert.equal((await runtime.querySnapshot({ includeAmount: true })).amountMasked, true);
  }
  fs.writeFileSync(pref, 'false');
  assert.equal((await runtime.querySnapshot({ includeAmount: 'false' })).amountMasked, true);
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
  const canDisplay = handlers.get('cca:ag-portal:can-display');
  assert.equal(canDisplay(trustedEvent, 0), true);
  assert.equal(canDisplay(untrustedEvent, 0), false);
  fs.writeFileSync(guard, '1');
  assert.equal(canDisplay(trustedEvent, 0), false);
  assert.equal((await runtime.querySnapshot({ includeAmount: true })).amountMasked, true);
  fs.writeFileSync(guard, '');

  // Switch back to official clears all AGY_LLM_GATEWAY_* and restarts LS in-window
  const sw = await runtime.switchRoute('official');
  assert.equal(sw.ok, true);
  assert.equal(sw.activeSlot, 'official');
  assert.equal(restarts, 1);
  assert.equal(canDisplay(trustedEvent, 0), false);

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
  assert.equal(portalMain.isSafeHttpsUrl('https://gateway.example.com/v1'), true);
  assert.equal(portalMain.isSafeHttpsUrl('https://portal.example.com'), true);
  for (const url of [
    'http://127.0.0.1:4312/v1', 'http://localhost:8080/v1', 'http://[::1]:9000/v1',
    'https://127.0.0.1/v1', 'https://localhost/v1', 'https://[::1]/v1',
    'https://localhost./v1', 'https://gateway.example.com:0/v1',
    '\nhttps://gateway.example.com/v1', 'https://gateway.example.com/v1\r\n',
    'https://169.254.169.254/latest', 'http://remote.example.com/v1',
    'https://user:pass@gateway.example.com/v1', 'javascript:alert(1)',
  ]) assert.equal(portalMain.isSafeHttpsUrl(url), false, url);

  // env-test: backdoor is permanently removed even if env var is set
  assert.equal(portalMain.defaultReadSecret('env-test:CCA_TEST_UNIT_KEY'), '');
  assert.equal(portalMain.defaultReadSecret('unrelated-key-target'), '');
  assert.equal(portalMain.defaultReadSecret('bad key with spaces'), '');

  // The switch and snapshot must agree on which gateway configurations are valid.
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-portal-disk-'));
  try {
    const routeFile = path.join(tmpDir, 'route.json');
    const privacyFile = path.join(tmpDir, 'privacy-mode.json');
    fs.writeFileSync(routeFile, JSON.stringify({ slot: 'official' }));
    let restarts = 0;
    let currentSecret = 'sk-unit-isolated';
    const runtime = portalMain.createRuntime({
      electron: {},
      readSecret: (ref) => (ref === 'cca-ag-key' ? currentSecret : ''),
      fetchJson: async () => ({ keyValid: true, displayAmount: '$55.00' }),
      languageServer: { ccaRestartForRoute: async () => { restarts += 1; } },
      config: {
        routeStatePath: routeFile,
        userConfigPath: path.join(tmpDir, 'user-config.json'),
        privacyStatePath: privacyFile,
        balanceEndpointUrl: 'https://gateway.example.com/v1/usage',
        allowRouteSwitch: true,
      },
    });

    const blocked = await runtime.switchRoute('provider');
    assert.equal(blocked.ok, false);
    assert.equal(blocked.error, 'provider_not_configured');

    for (const gatewayUrl of ['http://127.0.0.1:19876/v1', 'https://127.0.0.1:19876/v1']) {
      fs.writeFileSync(routeFile, JSON.stringify({ slot: 'official', gatewayUrl, secretRef: 'cca-ag-key' }));
      assert.equal((await runtime.querySnapshot()).hasProviderConfig, false);
      assert.equal((await runtime.switchRoute('provider')).error, 'provider_not_configured');
      assert.equal(restarts, 0);
    }

    fs.writeFileSync(
      routeFile,
      JSON.stringify({
        slot: 'official',
        gatewayUrl: 'https://gateway.example.com/v1',
        wireProtocol: 'openai',
        providerLabel: 'Example',
        secretRef: 'cca-ag-key',
      })
    );
    assert.equal((await runtime.querySnapshot()).hasProviderConfig, true);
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
    assert.equal(envProv.AGY_LLM_GATEWAY_URL, 'https://gateway.example.com/v1');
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
  const blank = { url: '' };
  for (const incomplete of [{}, { sender: { mainFrame: hubMainFrame } }, { senderFrame: hubMainFrame },
    { sender: { mainFrame: blank }, senderFrame: blank }]) {
    assert.equal(portalMain.isTrustedPortalEvent(incomplete), false);
  }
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
      userConfigPath: path.join(__dirname, 'fixtures', 'nonexistent-user-config.json'),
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
    ipcRenderer: {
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
  const reposition = runPortalPreload(preloadSrc, sandbox);
  await new Promise((r) => setTimeout(r, 20));

  const host = doc.getElementById('cca-ag-portal-host');
  assert.ok(host && host.shadowRoot);
  const toggle = host.shadowRoot.querySelector('[data-cca-ag-toggle="1"]');
  assert.equal(toggle.getAttribute('data-cca-ag-layout'), 'expanded');
  assert.equal(toggle.textContent.includes('DemoBrand'), true);
  assert.equal(toggle.style.top, '678px');

  // Narrow sidebar -> compact icon-only inside Settings footer row
  sidebarWidth = 152;
  reposition();
  assert.equal(toggle.getAttribute('data-cca-ag-layout'), 'expanded-compact');

  // Collapsed sidebar -> docks cleanly at bottom-left corner
  sidebarVisible = false;
  reposition();
  assert.equal(toggle.getAttribute('data-cca-ag-layout'), 'collapsed');
  assert.equal(toggle.style.left, '12px');
  assert.equal(toggle.style.bottom, '10px');

  // Settings overlay open -> hides cleanly without overlapping Settings navigation
  sidebarVisible = true;
  const settingsModal = doc.createElement('div');
  settingsModal.setAttribute('data-testid', 'settings-sidebar');
  settingsModal.getBoundingClientRect = () => ({ left: 0, top: 0, right: 240, bottom: 720, width: 240, height: 720 });
  doc.body.appendChild(settingsModal);
  reposition();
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

test('Antigravity rolls back a failed restart without overwriting concurrent gateway edits', async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-restart-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const config = { routeStatePath: path.join(dir, 'route.json'), userConfigPath: path.join(dir, 'user.json') };
  const route = JSON.stringify({ slot: 'provider', gatewayUrl: 'https://example.com', secretRef: 'ref' });
  const user = '{"gateway":{"enabled":true,"url":"https://example.com"},"color":"blue"}\n';
  fs.writeFileSync(config.routeStatePath, route);
  fs.writeFileSync(config.userConfigPath, user);
  const readUser = () => fs.readFileSync(config.userConfigPath, 'utf8');
  const missing = portalMain.createRuntime({ config });
  assert.equal((await missing.switchRoute('official')).error, 'language_server_not_initialized');
  assert.equal(readUser(), user);

  let changed = false;
  const runtime = portalMain.createRuntime({
    config,
    languageServer: {
      async ccaRestartForRoute() {
        assert.equal(JSON.parse(readUser()).gateway.enabled, false);
        if (changed) fs.writeFileSync(config.userConfigPath, '{"color":"red"}');
        throw new Error('private diagnostic details');
      },
    },
  });
  assert.equal((await runtime.switchRoute('invalid')).ok, false);
  assert.deepEqual(await runtime.switchRoute('official'), { ok: false, error: 'route_switch_failed' });
  assert.equal(readUser(), user);
  assert.equal(fs.readFileSync(config.routeStatePath, 'utf8'), route);
  assert.equal((await runtime.querySnapshot({})).activeSlot, 'provider');
  changed = true;
  assert.equal((await runtime.switchRoute('official')).error, 'gateway_restore_failed');
  assert.equal(readUser(), '{"color":"red"}');
});

test('Antigravity keeps failures and untrusted amount strings out of the renderer', async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-errors-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const routeStatePath = path.join(dir, 'route.json');
  fs.writeFileSync(routeStatePath, JSON.stringify({ slot: 'provider', gatewayUrl: 'https://example.com', secretRef: 'ref' }));
  let key = '';
  let response;
  const runtime = portalMain.createRuntime({
    config: { routeStatePath, balanceEndpointUrl: 'https://example.com/usage' },
    isPrivacyHidden: () => false,
    readSecret: () => key,
    fetchJson: async () => {
      if (!response) throw new Error('private diagnostic details');
      return response;
    },
  });
  const reveal = () => runtime.querySnapshot({ includeAmount: true });
  assert.equal((await reveal()).keyStatus, 'missing');
  key = 'test-secret';
  assert.equal((await reveal()).lastError, 'query_failed');
  for (const displayAmount of [key, 'Bearer unexpected', 'https://example.com', '¥12\n34']) {
    response = { keyValid: true, displayAmount };
    assert.equal((await reveal()).amountDisplay, null);
  }
  response = { keyValid: false };
  assert.equal((await reveal()).lastError, 'invalid_key');
});

function fakeHub(ipc,sender,fetch) {
  const source=loadPortalMainSource('../crates/adapters/antigravity/src/portal/main.cjs');
  const auth={getActiveLsBaseUrl:()=>'http://127.0.0.1:52345',getActiveLsCsrfToken:()=>'test-only'};
  const utils={getLocalHubWindows:()=>[{}],getHubWebContents:()=>sender};
  const create=new Function('require','module','fetch',source+';return localHub;')(
    name=>name==='./authBootstrap.js'?auth:name==='./utils.js'?utils:require(name),{},fetch);
  return create(ipc);
}

test('AGY Hub snapshot decodes split Connect frames, aborts oversized/error frames and closes subscription',async()=>{
  let canceled=0,flag=0,size;
  const hub=fakeHub(null,null,async (url,opts)=>{
    assert.equal(url,'http://127.0.0.1:52345/exa.language_server_pb.LanguageServerService/StreamAgentStateUpdates');
    assert.equal(opts.headers['content-type'],'application/connect+json');
    assert.equal(opts.body.readUInt32BE(1),opts.body.length-5);
    assert.deepEqual(JSON.parse(opts.body.subarray(5)),{conversationId:'test'});
    const payload=Buffer.from(JSON.stringify({update:{trajectoryId:'mock'}}));
    const frame=Buffer.alloc(5);
    frame[0]=flag;
    frame.writeUInt32BE(size??payload.length,1);
    return {ok:true,body:new ReadableStream({
      start(controller) {
        controller.enqueue(frame.subarray(0,3));
        controller.enqueue(Buffer.concat([frame.subarray(3),payload.subarray(0,1)]));
        controller.enqueue(Buffer.concat([payload.subarray(1),frame]));
      },
      cancel(){canceled++},
    })};
  });
  const read=()=>hub.call('StreamAgentStateUpdates',{conversationId:'test'});
  assert.deepEqual(await read(),{trajectoryId:'mock'});
  flag=2;
  await assert.rejects(read(),/snapshot/);
  flag=0;size=4194305;
  await assert.rejects(read(),/snapshot/);
  assert.equal(canceled,3);
});

test('AGY native picker confirmation ignores previous page, checks the visible conversation during reload and protects drafts',async t=>{
  const ipc=new (require('node:events').EventEmitter)();
  const frame={url:'http://127.0.0.1:52345/'};
  let current;
  const sender={mainFrame:frame,send:(channel,nonce)=>current.listeners.get(channel)({},nonce)};
  const hub=fakeHub(ipc,sender,()=>assert.fail('unexpected request'));
  const page=async(model,loading)=>{
    const fixture=await preloadFixture(t,async()=>loading?{stale:true,switchProgress:{targetSlot:'provider'}}:
      {ok:true,activeSlot:'provider'},null,null,(channel,data)=>ipc.emit(channel,{sender,senderFrame:frame},data));
    const doc=fixture.window.document;
    doc.body.innerHTML='<section data-testid="conversation-view" data-cascade-id="thread"><div data-testid="agent-input-box"><textarea></textarea>'+
      '<span data-testid="model-selector-trigger-label">'+model+'<span> High</span></span></div></section>';
    for(const el of doc.querySelectorAll('[data-testid]')) el.getClientRects=()=>[{}];
    return fixture;
  };
  current=await page('gpt-5',false);
  const original=await hub.view(sender,'thread');
  assert.equal(original.model,'gpt-5');
  const next=hub.view(sender,'thread',original.page,'gemini-4-pro');
  current=await page('gemini-4-pro',true);
  const result=await next;
  assert.notEqual(result.page,original.page);
  assert.equal(result.model,'gemini-4-pro');
  await assert.rejects(hub.view(sender,'other'),/busy/);
  current.window.document.querySelector('textarea').value='private draft';
  await assert.rejects(hub.view(sender,'thread'),/busy/);
  assert.equal(ipc.listenerCount('cca:ag-portal:view-result'),0);
});

async function preloadFixture(t, invoke, clipboard, clock, send) {
  const { Window } = await import('happy-dom');
  const window = new Window({ url: 'http://127.0.0.1:52345/' });
  t.after(() => window.happyDOM.close());
  clock?.install(window);
  let adapter, state;
  const listeners = new Map();
  const source = fs.readFileSync(path.join(__dirname, '../crates/adapters/antigravity/src/portal/preload.js'), 'utf8');
  runPortalPreload(source, {
    window, document: window.document, navigator: { clipboard }, Date: clock || Date,
    ipcRenderer: { invoke, send, on: (channel, listener) => listeners.set(channel, listener) },
    createCcaUnifiedPortalWidget: (options) => { adapter = options; },
  });
  adapter.onMounted({ render: (next) => { state = next; } });
  await new Promise(resolve => setImmediate(resolve));
  return { adapter, window, state: () => state, listeners };
}

test('Antigravity can select a saved endpoint with a missing or rejected key and return to Official', async t => {
  for (const secret of [undefined, '', 'rejected-fixture']) {
    const config = { ...managerConfig(t), allowRouteSwitch: true };
    if (secret) delete config.balanceHelper; // Exercise the direct endpoint's 401 handling.
    const route = JSON.parse(fs.readFileSync(config.routeStatePath));
    if (secret === undefined) delete route.secretRef;
    fs.writeFileSync(config.routeStatePath, JSON.stringify(route));
    const env = { AGY_LLM_GATEWAY_API_KEY: 'old' };
    let restarts = 0, probes = 0;
    const runtime = portalMain.createRuntime({
      config, readSecret: () => secret, isPrivacyHidden: () => true,
      fetchJson: async () => { probes++; throw new Error('http_401'); },
      languageServer: { async ccaRestartForRoute() { restarts++; runtime.applyLsEnv(env); } },
    });
    const { adapter, state } = await preloadFixture(t, async (ch, arg) => {
      if (ch.endsWith('switch-route')) return runtime.switchRoute(arg);
      return runtime.querySnapshot(arg);
    });
    assert.equal(state().slotBadge, '未启用');
    assert.equal(state().allowSwitch, true);
    adapter.onSwitch();
    assert.equal(state().confirmPending, true);
    assert.equal(restarts, 0);
    assert.equal(probes, 0);
    await adapter.onConfirmSwitch();
    assert.equal(restarts, 1);
    assert.equal(probes, secret ? 1 : 0);
    assert.equal(env.AGY_LLM_GATEWAY_URL, route.gatewayUrl);
    assert.equal(env.AGY_LLM_GATEWAY_API_KEY, secret || undefined);
    assert.equal(state().slotBadge, '密钥无效');
    assert.equal(state().allowSwitch, true);
    adapter.onSwitch();
    await adapter.onConfirmSwitch();
    assert.equal(state().activeSlot, 'official');
    assert.deepEqual(env, {});
  }
});

test('Antigravity confirms a return to Official without using the missing or rejected key', async t => {
  for (const keyStatus of ['missing', 'invalid']) {
    const config = managerConfig(t, 'provider');
    config.allowRouteSwitch = true;
    let restarts = 0, secretReads = 0;
    const runtime = portalMain.createRuntime({
      config, languageServer: { async ccaRestartForRoute() { restarts++; } },
      readSecret: () => { secretReads++; return ''; }, isPrivacyHidden: () => true,
    });
    const { adapter, state } = await preloadFixture(t, async (ch, arg) => {
      if (ch.endsWith('switch-route')) return runtime.switchRoute(arg);
      const snapshot = await runtime.querySnapshot(arg);
      return snapshot.activeSlot === 'provider' ? { ...snapshot, keyStatus, hasProviderConfig: false } : snapshot;
    });
    assert.equal(state().slotBadge, '密钥无效');
    assert.match(state().routeText, /网关（不可用）$/);
    assert.equal(state().allowSwitch, true);
    adapter.onSwitch();
    assert.equal(state().confirmPending, true);
    assert.equal(restarts, 0);
    await adapter.onConfirmSwitch();
    assert.equal(restarts, 1);
    assert.equal(secretReads, 0);
    assert.equal(state().activeSlot, 'official');
  }
});

test('Antigravity fails closed on corrupt route files and detects a missing live credential without probing', async t => {
  const config = managerConfig(t, 'provider');
  const runtime = portalMain.createRuntime({ config, readSecret: () => '', isPrivacyHidden: () => true });
  const original = fs.readFileSync(config.routeStatePath);
  runtime.applyLsEnv({});
  assert.equal((await runtime.querySnapshot()).keyStatus, 'missing');
  fs.writeFileSync(config.routeStatePath, '{');
  assert.equal((await runtime.querySnapshot({ manual: true })).activeSlot, 'unknown');
  fs.writeFileSync(config.routeStatePath, original);
  assert.equal((await runtime.querySnapshot({ manual: true })).activeSlot, 'provider');
});

test('Antigravity masks on blur, ignores late reveals and recovers from unavailable IPC', async t => {
  let failed = false, pending = false, finish;
  const { adapter, window, state } = await preloadFixture(t, async (ch, args) => {
    if (failed) throw new Error('private diagnostic details');
    if (ch.endsWith('open-action')) return { ok: false, error: 'unknown_action' };
    if (pending) await new Promise(resolve => { finish = resolve; });
    return { activeSlot: 'provider', hasProviderConfig: true, hasBalanceEndpoint: true,
      amountMasked: !args.includeAmount, amountDisplay: args.includeAmount ? '¥8.88' : null };
  });
  pending = true;
  const reveal = adapter.onToggleMask();
  window.dispatchEvent(new window.Event('blur'));
  finish();
  assert.equal(await reveal, null);
  assert.equal(state().remainingText, null);
  pending = false;
  await adapter.onToggleMask();
  assert.equal(state().remainingText, '¥8.88');
  failed = true;
  assert.equal(await adapter.onRefresh(), false);
  assert.equal(state().remainingText, null);
  assert.equal(state().allowSwitch, false);
  assert.equal(state().activeSlot, 'unknown');
  assert.match(state().errorText, /刷新重试/);
  failed = false;
  assert.equal(await adapter.onRefresh(), true);
  assert.equal(state().amountMasked, true);
  assert.equal(state().allowSwitch, true);
  await adapter.onOpenAction('missing');
  assert.match(state().errorText, /无法打开链接/);
});

test('Antigravity only reports a failed legacy balance probe when the amount was requested', async t => {
  const config = managerConfig(t, 'provider');
  delete config.balanceHelper;
  let failure = 'timeout';
  const runtime = portalMain.createRuntime({
    config,
    isPrivacyHidden: () => false,
    readSecret: () => 'fixture-key',
    fetchJson: async () => { throw new Error(failure); },
  });
  const { adapter, state } = await preloadFixture(t, (_, args) => runtime.querySnapshot(args));
  assert.equal(runtime.getState().lastError, 'timeout');
  assert.equal(state().errorText, '');
  assert.equal(await adapter.onRefresh(), true);
  assert.equal(await adapter.onToggleMask(), false);
  assert.match(state().errorText, /查询超时/);
  adapter.onSwitch();
  assert.equal(state().errorText, '');
  adapter.onCancelSwitch();
  assert.equal(state().errorText, '');
  failure = 'fixture offline';
  assert.equal(await adapter.onRefresh(), true);
  assert.equal(state().errorText, '');
  assert.equal(await adapter.onToggleMask(), false);
  assert.match(state().errorText, /余额查询失败/);
  failure = 'http_401';
  assert.equal(await adapter.onRefresh(), false);
  assert.equal(state().slotBadge, '密钥无效');
  assert.match(state().routeText, /网关（不可用）$/);
  assert.equal(state().allowSwitch, true);
  assert.match(state().errorText, /拒绝了当前密钥/);
});

test('Antigravity keeps switch outcomes separate from the following snapshot and balance probe', async t => {
  for (const result of [
    { ok: true, activeSlot: 'provider', persisted: true },
    { ok: true, activeSlot: 'provider', persisted: false },
    { ok: false, error: 'secret_missing' },
    { ok: false, error: 'language_server_timeout' },
  ]) {
    let switched = false;
    const { adapter, state } = await preloadFixture(t, async (ch) => {
      if (ch.endsWith('switch-route')) {
        switched = true;
        return result;
      }
      if (!switched) return { activeSlot: 'official', hasProviderConfig: true };
      if (!result.persisted) throw new Error('unavailable snapshot');
      return { activeSlot: 'provider', hasBalanceEndpoint: true, lastError: 'query_failed' };
    });
    adapter.onSwitch();
    await adapter.onConfirmSwitch();
    assert.equal(state().busy, false);
    assert.ok(!state().feedbackWarning);
    assert.ok(!state().feedbackTitle);
    if (result.persisted) {
      assert.equal(state().activeSlot, 'provider');
      assert.equal(state().errorText, '');
    } else {
      assert.equal(state().allowSwitch, false);
      if (result.ok) {
        assert.match(state().noteText, /未能保存/);
        assert.match(state().errorText, /无法读取当前线路/);
      }
      else assert.match(state().errorText, result.error === 'secret_missing' ? /尚未同步网关密钥/ : /语言服务启动超时/);
    }
  }
});

test('Antigravity preserves a failed save across refresh, giving real errors priority until recovery', async t => {
  let activeSlot = 'official', lastError, resolveSnapshot;
  const { adapter, state } = await preloadFixture(t, async (ch, target) => {
    if (ch.endsWith('switch-route')) {
      activeSlot = target;
      return { ok: true, activeSlot, persisted: target === 'official' };
    }
    if (lastError === 'pending') return new Promise(resolve => { resolveSnapshot = resolve; });
    return { activeSlot, hasProviderConfig: true, lastError };
  });
  const checkWarning = () => {
    assert.equal(state().feedbackTitle, '线路未保存');
    assert.equal(state().feedbackWarning, true);
    assert.match(state().noteText, /未能保存/);
    assert.equal(state().errorText, '');
  };
  adapter.onSwitch();
  await adapter.onConfirmSwitch();
  checkWarning();
  lastError = 'pending';
  const refresh = adapter.onRefresh();
  checkWarning();
  resolveSnapshot({ activeSlot, lastError: 'invalid_key' });
  assert.equal(await refresh, false);
  assert.ok(!state().feedbackWarning);
  assert.ok(!state().feedbackTitle);
  assert.match(state().errorText, /拒绝了当前密钥/);
  lastError = null;
  await adapter.onOpen();
  checkWarning();
  adapter.onSwitch();
  assert.ok(!state().feedbackWarning);
  adapter.onCancelSwitch();
  checkWarning();
  adapter.onSwitch();
  await adapter.onConfirmSwitch();
  assert.ok(!state().feedbackWarning);
  assert.equal(state().noteText, '');
});

test('Antigravity pairs known credential failures with short titles and full explanations', async t => {
  let error;
  const { adapter, state } = await preloadFixture(t, async ch => ch.endsWith('switch-route')
    ? { ok: false, error } : { activeSlot: 'official', hasProviderConfig: true });
  for (const [code, title, detail] of [
    ['secret_missing', '密钥未同步', /工作台更新配置插件/],
    ['secret_timeout', '读取密钥超时', /凭据库读取超时/],
    ['secret_read_failed', '密钥读取失败', /Windows 凭据管理器/],
    ['secret_unavailable', '密钥不可用', /工作台检查配置/],
    ['language_server_timeout', '', /语言服务启动超时/],
  ]) {
    error = code;
    adapter.onSwitch();
    assert.equal(state().errorTitle, '');
    await adapter.onConfirmSwitch();
    assert.equal(state().errorTitle, title);
    assert.match(state().errorText, detail);
  }
});

test('Antigravity drops old snapshot and link failures after recovery or a newer switch', async t => {
  let offline = false, finishLink;
  const { adapter, state, window } = await preloadFixture(t, async ch => {
    if (offline) throw new Error('snapshot offline');
    if (ch.endsWith('open-action')) return new Promise(resolve => { finishLink = resolve; });
    if (ch.endsWith('switch-route')) return { ok: false, error: 'secret_timeout' };
    return { activeSlot: 'official', hasProviderConfig: true, hasBalanceHelper: true };
  });
  await adapter.onOpen();
  offline = true;
  assert.equal(await adapter.onRefresh(), false);
  assert.match(state().errorText, /刷新重试/);
  offline = false;
  window.dispatchEvent(new window.Event('blur'));
  window.dispatchEvent(new window.Event('focus'));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(state().allowSwitch, true);
  assert.equal(state().errorText, '');
  const link = adapter.onOpenAction('usage');
  adapter.onSwitch();
  await adapter.onConfirmSwitch();
  assert.match(state().errorText, /凭据库读取超时/);
  finishLink({ ok: false, error: 'action_failed' });
  await link;
  assert.match(state().errorText, /凭据库读取超时/);
});

test('Antigravity hides an open balance when privacy changes without fetching it again', async t => {
  let snapshots = 0;
  const { adapter, window, state } = await preloadFixture(t, async (ch, args) => {
    if (ch.endsWith('can-display')) return false;
    snapshots++;
    return { activeSlot: 'provider', amountMasked: !args.includeAmount, amountDisplay: '¥9.99', hasBalanceEndpoint: true };
  });
  assert.equal(state().remainingText, null);
  let check;
  const timer = window.setTimeout;
  window.setTimeout = fn => { check = fn; };
  await adapter.onToggleMask();
  window.setTimeout = timer;
  assert.equal(state().remainingText, '¥9.99');
  await check();
  assert.equal(state().remainingText, null);
  assert.equal(snapshots, 2);
});

test('Antigravity cancels confirmation when a pending snapshot changes the route', async t => {
  let switches = 0;
  const { adapter, state } = await preloadFixture(t, async (ch, args) => {
    if (ch.endsWith('switch-route')) switches++;
    return { activeSlot: args.includeAmount ? 'official' : 'provider', hasProviderConfig: true, hasBalanceEndpoint: true };
  });
  const reveal = adapter.onToggleMask();
  adapter.onSwitch();
  assert.equal(state().confirmPending, true);
  await reveal;
  assert.equal(state().confirmPending, false);
  await adapter.onConfirmSwitch();
  assert.equal(switches, 0);
  assert.equal(state().showBalance, false);
});

async function handoffFixture(t, writeText) {
  const actions = [];
  let activeSlot = 'official';
  const fixture = await preloadFixture(t, async (ch, target) => {
    if (ch.endsWith('switch-route')) {
      actions.push(target);
      activeSlot = target;
      return { ok: true, activeSlot };
    }
    return { brandName: 'Demo', activeSlot, hasProviderConfig: true };
  }, { writeText: async text => { actions.push('copy'); await writeText(text); } });
  return { ...fixture, actions };
}

test('Antigravity offers handoff only after a switch request and copies rendered turns before switching', async t => {
  let copied = null;
  const { adapter, window, state, actions } = await handoffFixture(t, text => { copied = text; });
  const { document } = window;
  document.body.innerHTML = `
    <main><p>ordinary document</p><article>settings</article></main>
    <div data-message-role="user"><span hidden>hidden text</span><button>copy</button></div>`;
  adapter.onSwitch();
  assert.equal(state().confirmLabel, '确认切换');
  assert.equal(state().confirmSecondaryLabel, '');
  await adapter.onConfirmSecondary();
  adapter.onCancelSwitch();
  await adapter.onConfirmSwitch();
  assert.deepEqual(actions, []);
  document.body.innerHTML += `
    <div style="display:none"><div data-message-role="user">hidden chat</div></div>
    <article data-message-role="user">继续<span hidden>private</span><button>copy</button></article>
    <article data-message-role="assistant">下一步<span aria-hidden="true">hidden</span>
      <textarea>draft</textarea><div contenteditable="true">unfinished</div></article>
    <article data-message-role="user">继续</article>`;
  await adapter.onRefresh();
  assert.ok(!state().secondaryActionLabel);
  assert.equal(state().confirmPending, false);
  adapter.onSwitch();
  assert.equal(state().confirmLabel, '复制当前对话并切换');
  assert.equal(state().confirmSecondaryLabel, '仅切换线路');
  assert.match(state().noteText, /官方订阅 → Demo 网关.*续聊.*剪贴板/);
  assert.equal(copied, null);
  assert.deepEqual(actions, []);
  await adapter.onConfirmSwitch();
  assert.deepEqual(actions, ['copy', 'provider']);
  assert.equal(state().noteText, '对话已复制');
  assert.ok(!state().feedbackWarning);
  assert.ok(!state().feedbackTitle);
  assert.match(copied, /【用户】\n继续[\s\S]*【助手】\n下一步[\s\S]*【用户】\n继续/);
  assert.doesNotMatch(copied, /hidden|private|draft|copy|unfinished|settings|document/);
  assert.equal(state().confirmPending, false);
  assert.ok(!state().secondaryActionLabel);
  adapter.onSwitch();
  assert.match(state().noteText, /Demo 网关 → 官方订阅/);
  await adapter.onConfirmSecondary();
  assert.deepEqual(actions, ['copy', 'provider', 'official']);
});

test('Antigravity does not switch on denied clipboard access or a vanished conversation', async t => {
  const { adapter, window, state, actions } = await handoffFixture(t, () => { throw new Error('denied'); });
  window.document.body.innerHTML = '<article data-message-role="user">hello</article>';
  adapter.onSwitch();
  await adapter.onConfirmSwitch();
  assert.deepEqual(actions, ['copy']);
  assert.match(state().errorText, /复制失败，未切换线路/);
  assert.equal(state().confirmPending, true);
  assert.equal(state().busy, false);
  window.document.body.innerHTML = '';
  await adapter.onConfirmSwitch();
  assert.deepEqual(actions, ['copy']);
  assert.equal(state().confirmPending, false);
  adapter.onSwitch();
  assert.equal(state().confirmSecondaryLabel, '');
  await adapter.onConfirmSwitch();
  assert.deepEqual(actions, ['copy', 'provider']);
});

test('Antigravity ignores duplicate confirmations and cancels a pending clipboard handoff on close', async t => {
  let finish;
  const { adapter, window, state, actions } = await handoffFixture(t, () => new Promise(resolve => { finish = resolve; }));
  window.document.body.innerHTML = '<article data-message-role="user">hello</article>';
  adapter.onSwitch();
  const copying = adapter.onConfirmSwitch();
  assert.equal(state().busy, true);
  await adapter.onConfirmSecondary();
  await adapter.onConfirmSwitch();
  assert.deepEqual(actions, ['copy']);
  await adapter.onOpenChange(false);
  finish();
  await copying;
  assert.equal(state().confirmPending, false);
  assert.equal(state().busy, false);
  assert.deepEqual(actions, ['copy']);
});

function managerConfig(t, slot = 'official') {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cca-ag-manager-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const routeStatePath = path.join(dir, 'route.json');
  fs.writeFileSync(routeStatePath, JSON.stringify({ slot, gatewayUrl: 'https://example.com', secretRef: 'ref' }));
  return {
    routeStatePath,
    userConfigPath: path.join(dir, 'user.json'),
    balanceHelper: ['C:/fixture/portal-' + 'a'.repeat(64) + '.node', 'a'.repeat(64)],
    balanceEndpointUrl: 'https://example.com/balance',
    actions: [{ id: 'balance', label: '查余额 · 充值', url: 'https://example.com/finance' }],
  };
}

test('Antigravity uses the credential passed to the first language server, not later disk changes', async t => {
  const previous = globalThis.__ccaAgPortalApplyLsEnv;
  t.after(() => { globalThis.__ccaAgPortalApplyLsEnv = previous; });
  let key = '', reads = 0;
  const runtime = portalMain.createRuntime({
    config: managerConfig(t, 'provider'),
    isPrivacyHidden: () => true,
    readSecret: () => { reads++; return key; },
  });
  runtime.install();
  const env = {};
  globalThis.__ccaAgPortalApplyLsEnv(env);
  key = 'fixture-key';
  assert.equal((await runtime.querySnapshot()).keyStatus, 'missing');
  assert.equal(reads, 1);
  globalThis.__ccaAgPortalApplyLsEnv(env);
  assert.equal(env.AGY_LLM_GATEWAY_API_KEY, key);
  assert.equal((await runtime.querySnapshot()).keyStatus, 'unverified');
  assert.equal(reads, 2);
});

test('Antigravity signed-out Hub can open the floating portal and switch with a saved gateway', async t => {
  const { Window } = await import('happy-dom');
  const window = new Window({ url: 'http://127.0.0.1:52345/' });
  t.after(() => window.happyDOM.close());
  const document = window.document;
  document.body.innerHTML = '<main><button>Sign in with Google</button></main>';
  const config = { ...managerConfig(t), allowRouteSwitch: true, brandName: 'Fixture' };
  const handlers = new Map();
  const frame = { url: window.location.href, parent: null, send() {} };
  const event = { sender: { mainFrame: frame }, senderFrame: frame };
  const starts = [];
  const runtime = portalMain.createRuntime({
    config, isPrivacyHidden: () => true,
    electron: { ipcMain: { handle: (name, fn) => handlers.set(name, fn) } },
    readSecret: ref => ref === 'ref' ? 'fixture-key' : '',
    languageServer: { async ccaRestartForRoute() {
      const env = {};
      runtime.applyLsEnv(env);
      starts.push(env);
    } },
  });
  const previous = globalThis.__ccaAgPortalApplyLsEnv;
  t.after(() => { globalThis.__ccaAgPortalApplyLsEnv = previous; });
  runtime.install();
  const source = fs.readFileSync(path.join(__dirname, '../crates/adapters/antigravity/src/portal/preload.js'), 'utf8');
  runPortalPreload(source, {
    window, document, NodeFilter: window.NodeFilter, MutationObserver: window.MutationObserver,
    ResizeObserver: window.ResizeObserver, setTimeout, clearTimeout,
    ipcRenderer: { async invoke(channel, arg) {
      if (channel === 'wcv:set-portal-overlay-open') return true;
      return handlers.get(channel)(event, arg);
    } },
  });
  await new Promise(resolve => setImmediate(resolve));
  const root = document.getElementById('cca-ag-portal-host').shadowRoot;
  const click = async button => {
    assert.equal(button.disabled, false);
    assert.notEqual(button.style.display, 'none');
    const e = new window.MouseEvent('click', { bubbles: true, cancelable: true });
    Object.defineProperty(e, 'isTrusted', { value: true });
    button.dispatchEvent(e);
    await new Promise(resolve => setImmediate(resolve));
  };
  const toggle = root.querySelector('.trigger');
  assert.equal(toggle.dataset.ccaLayout, 'collapsed');
  await click(toggle);
  assert.equal(toggle.getAttribute('aria-expanded'), 'true');
  const route = root.querySelector('.actions .pill:not(.primary):not(.compact)');
  assert.match(route.textContent, /切换至.*网关/);
  await click(route);
  assert.equal(starts.length, 0);
  await click(root.querySelector('.actions .pill.primary'));
  assert.equal(starts.length, 1);
  assert.equal(starts[0].AGY_LLM_GATEWAY_API_KEY, 'fixture-key');
  assert.equal(starts[0].AGY_LLM_GATEWAY_URL, 'https://example.com');
  assert.equal(JSON.parse(fs.readFileSync(config.routeStatePath, 'utf8')).slot, 'provider');
  assert.equal(fs.existsSync(config.userConfigPath), false);
});

test('Antigravity retries only a confirmed startup timeout once, without committing a pending route', async t => {
  for (const scenario of ['recovered', 'timeout', 'changed', 'other']) {
    const config = { ...managerConfig(t, 'provider'), allowRouteSwitch: true };
    let starts = 0;
    const phases = [];
    const runtime = portalMain.createRuntime({
      config, isPrivacyHidden: () => false,
      readBalance: () => assert.fail('pending routes must not query the account'),
      languageServer: {
        async ccaRestartForRoute() {
          starts++;
          if (scenario === 'changed') fs.writeFileSync(config.routeStatePath, JSON.stringify({ slot: 'provider' }));
          if (scenario === 'other') throw new Error('unrelated failure');
          if (scenario === 'recovered' && starts === 2) return;
          throw new Error('Timeout: language server did not report its port within 60s');
        },
      },
    });
    const switching = runtime.switchRoute('official', (target, phase) => phases.push([target, phase]));
    const during = await runtime.querySnapshot({ autoBalance: true });
    assert.equal(during.stale, true);
    assert.equal(during.switchProgress.targetSlot, 'official');
    assert.equal(during.switchProgress.phase, 'restart');
    assert.equal(during.amountDisplay, undefined);
    const result = await switching;
    const retry = ['recovered', 'timeout'].includes(scenario);
    assert.equal(starts, retry ? 2 : 1);
    assert.deepEqual(phases, retry ? [['official', 'restart'], ['official', 'retry']] : [['official', 'restart']]);
    assert.equal(result.ok, scenario === 'recovered');
    if (!result.ok) assert.equal(result.error, scenario === 'other' ? 'route_switch_failed' : 'language_server_timeout');
    assert.equal(JSON.parse(fs.readFileSync(config.routeStatePath)).slot, result.ok ? 'official' : 'provider');
  }
});

test('Antigravity reloaded during a restart keeps progress visible until the local route is ready', async t => {
  const clock = managerClock();
  let reads = 0, queries = 0;
  const { adapter, state } = await preloadFixture(t, async (ch, args) => {
    if (!ch.endsWith('snapshot')) return true;
    if (args.autoBalance || args.includeAmount) queries++;
    if (++reads <= 2) return { stale: true, brandName: 'Demo',
      switchProgress: { targetSlot: 'official', phase: reads === 1 ? 'restart' : 'retry' } };
    return { activeSlot: 'official', brandName: 'Demo', hasProviderConfig: true, hasBalanceHelper: true };
  }, null, clock);
  assert.equal(state().busy, true);
  assert.equal(state().routeText, '官方订阅');
  assert.equal(state().noteText, '');
  assert.match(state().switchHint, /重启语言服务.*请勿关闭/);
  adapter.onSwitch();
  assert.equal(state().confirmPending, false);
  await clock.advance(1000);
  assert.equal(state().noteText, '');
  assert.match(state().switchHint, /正在重试/);
  assert.equal(queries, 0);
  await clock.advance(1000);
  assert.equal(state().busy, false);
  assert.equal(state().activeSlot, 'official');
  assert.equal(queries, 1);
  await clock.advance(3000);
  assert.equal(reads, 4);
});

test('Antigravity switch distinguishes Windows preflight outcomes and never commits a changed route', async t => {
  const config = { ...managerConfig(t), allowRouteSwitch: true };
  const ref = 'cca-ag-portal:gateway-api-key';
  const route = { slot: 'official', gatewayUrl: 'https://example.com', secretRef: ref, generation:"v1", wireProtocol:"openai" };
  const save = data => fs.writeFileSync(config.routeStatePath, JSON.stringify(data));
  save(route);
  let calls = 0, restarts = 0, outcome;
  const mod = { exports: {} };
  const addon = {
    readCredential(args) {
      const request=JSON.parse(args);
      if (request.secretRef!==ref) throw {code:'INVALID_TARGET'};
      ++calls;
      assert.equal(path.win32.isAbsolute(config.balanceHelper[0]), true);
      assert.deepEqual(request,{secretRef:ref, generation:"v1", gatewayUrl:route.gatewayUrl, wireProtocol:"openai"});
      assert.equal(args.includes('fixture-only'), false);
      const [error, value] = outcome;
      if (error) throw error;
      return value;
    },
  };
  const bytes=Buffer.from("mock addon");
  const digest=require("node:crypto").createHash("sha256").update(bytes).digest("hex");
  config.balanceHelper=['C:/fixture/portal-'+digest+'.node',digest];
  let processLoads=0;
  const source = loadPortalMainSource('../crates/adapters/antigravity/src/portal/main.cjs');
  require('node:vm').runInNewContext(source, {
    module: mod, process: { platform: 'win32', env: {} }, URL,
    require: name => {
      if (name.endsWith('child_process')) { ++processLoads; assert.fail('must not spawn PowerShell'); }
      if (name===config.balanceHelper[0]) return addon;
      if (name==='fs' || name==='node:fs') return {...fs,
        lstatSync:(file,...args)=>file===config.balanceHelper[0] ? {isFile:()=>true} : fs.lstatSync(file,...args),
        readFileSync:(file,...args)=>file===config.balanceHelper[0] ? bytes : fs.readFileSync(file,...args),
      };
      return require(name);
    },
  });
  const serviceEnv = {};
  const runtime = mod.exports.createRuntime({
    config, isPrivacyHidden: () => false,
    languageServer: {
      async ccaRestartForRoute() {
        ++restarts;
        runtime.applyLsEnv(serviceEnv);
      },
    },
  });
  for (const [error, value, code] of [
    [{ code:'ETIMEDOUT' }, 'fixture-only', 'secret_timeout'],
    [{ code: 2 }, 'fixture-only', 'secret_read_failed'],
    [null, 'bad\ninput', 'secret_read_failed'],
  ]) {
    outcome = [error, value];
    const result = await runtime.switchRoute('provider');
    assert.deepEqual(structuredClone(result), { ok: false, error: code });
    assert.equal(restarts, 0);
    assert.deepEqual(JSON.parse(fs.readFileSync(config.routeStatePath)), route);
  }
  outcome = [null, 'fixture-only'];
  const pending = runtime.switchRoute('provider');
  save({ ...route, models: ['changed'] });
  assert.equal((await pending).error, 'route_changed');
  assert.equal(restarts, 0);
  save({ ...route, secretRef: 'cca-ag-portal:unrelated' });
  assert.equal((await runtime.switchRoute('provider')).error, 'provider_not_configured');
  assert.equal(calls, 4);
  save(route);
  const switching = runtime.switchRoute('provider');
  assert.equal((await runtime.switchRoute('provider')).error, 'switch_in_progress');
  const result = await switching;
  assert.equal(result.ok, true);
  assert.equal(restarts, 1);
  assert.equal(serviceEnv.AGY_LLM_GATEWAY_API_KEY, 'fixture-only');
  assert.equal(serviceEnv.AGY_LLM_GATEWAY_URL, route.gatewayUrl);
  assert.equal(JSON.parse(fs.readFileSync(config.routeStatePath)).slot, 'provider');
  assert.equal(JSON.stringify(result).includes('fixture-only'), false);
  assert.equal(fs.readFileSync(config.routeStatePath, 'utf8').includes('fixture-only'), false);

  assert.equal((await runtime.switchRoute('official')).ok, true);
  assert.equal(restarts, 2);
  assert.deepEqual(serviceEnv, {});
  assert.equal(JSON.parse(fs.readFileSync(config.routeStatePath)).slot, 'official');
  assert.equal(calls, 6, 'the native call rechecks the generation at injection, never on duplicate click or official');
  outcome = [null, ''];
  assert.equal((await runtime.switchRoute('provider')).error, 'secret_missing');
  assert.equal(serviceEnv.AGY_LLM_GATEWAY_URL, undefined);
  assert.equal(serviceEnv.AGY_LLM_GATEWAY_API_KEY, undefined);
  assert.equal((await runtime.querySnapshot()).keyStatus, 'official');
  assert.equal((await runtime.switchRoute('official')).ok, true);
  assert.equal(calls, 7);
  assert.equal(processLoads, 0);
});

test('Antigravity direct balance requests also send plugin tags to the HTTPS origin', async t => {
  const https = require('node:https');
  const fixture = name => fs.readFileSync(path.join(__dirname, '..', 'tests', 'fixtures', 'codex-account-test-' + name + '.pem'));
  const cert = fixture('cert');
  const received = [];
  const server = https.createServer({ cert, key: fixture('key') }, (req, res) => {
    received.push([req.url, req.headers['x-cca-source'], req.headers['x-cca-client'], req.headers['x-cca-refresh-reason']]);
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ currency: 'CNY', scope: 'accountAvailable', balance: 1.25 }));
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  t.after(async () => {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  });
  const config = managerConfig(t, 'provider');
  delete config.balanceHelper;
  const origin = 'https://cca-account.example.test:' + server.address().port;
  fs.writeFileSync(config.routeStatePath, JSON.stringify({ slot: 'provider', gatewayUrl: origin, secretRef: 'ref' }));
  config.balanceEndpointUrl = origin + '/balance';
  const request = https.request;
  t.mock.method(https, 'request', (url, options, callback) => {
    assert.equal(url, config.balanceEndpointUrl);
    assert.equal(typeof options.lookup, 'function');
    return request(url, { ...options, ca: cert, agent: false, lookup: (_, opts, done) =>
      opts.all ? done(null, [{ address: '127.0.0.1', family: 4 }]) : done(null, '127.0.0.1', 4) }, callback);
  });
  const runtime = portalMain.createRuntime({ config, readSecret: () => 'synthetic-key', isPrivacyHidden: () => false });
  assert.equal((await runtime.querySnapshot({ includeAmount: true, manual: true })).amountDisplay, '¥1.25');
  assert.deepEqual(received, [['/balance', 'plugin', 'antigravity', 'manual']]);
});

test('Antigravity loads only the pinned native module, never on digest mismatch', async t => {
  const { createHash } = require('node:crypto');
  const binary = Buffer.from('synthetic addon');
  const digest = createHash('sha256').update(binary).digest('hex');
  const calls = [];
  const config = managerConfig(t);
  const file = 'C:/fixture/portal-' + digest + '.node';
  const ipcModule = { exports: {} };
  const source = loadPortalMainSource('../crates/adapters/antigravity/src/portal/main.cjs');
  require('node:vm').runInNewContext(source, {
    module: ipcModule, process: { platform: 'win32' }, URL,
    require: name => {
      if (name === 'node:worker_threads') return { Worker: class extends require('node:events').EventEmitter {
        constructor(script, { workerData }) {
          super();
          const parentPort = { postMessage: value => queueMicrotask(() => this.emit('message', value)) };
          require('node:vm').runInNewContext(script, { require: id => {
            if (id === 'node:worker_threads') return { workerData, parentPort };
            if (id === 'node:fs') return { lstatSync: () => ({ isFile: () => true }), readFileSync: () => binary };
            if (id === 'node:crypto') return require(id);
            assert.equal(id, file);
            return { exchange: input => {
              const req = JSON.parse(input);
              calls.push([id, req.portalClient, req.action, req.reason]);
              return JSON.stringify({ identity: 'b'.repeat(64), amountCny: 0 });
            } };
          } });
        }
      }};
      return require(name);
    },
  });
  const read = (helper, opts = {}) => ipcModule.exports.createRuntime({
    config: { ...config, balanceHelper: helper }, isPrivacyHidden: () => false,
  }).querySnapshot({ autoBalance: true, ...opts });
  for (const invalid of [config.balanceHelper, ['C:/fixture/manager.exe', digest], [config.balanceHelper[0], digest.toUpperCase()]]) {
    assert.equal((await read(invalid)).amountDisplay, null);
  }
  assert.deepEqual(calls, []);
  for (const [options, reason] of [
    [{}, 'auto'], [{ autoReason: 'open' }, 'open'], [{ autoReason: 'switch' }, 'switch'],
    [{ autoReason: 'manual' }, 'auto'], [{ autoReason: 'turn\r\nOther: data' }, 'auto'],
    [{ manual: true }, 'manual'], [{ turnCompleted: true }, 'turn'],
  ]) {
    assert.equal((await read([file, digest], options)).amountDisplay, '¥0.00');
    assert.deepEqual(calls.pop(), [file, 'antigravity', 'balance', reason]);
  }
  assert.deepEqual(calls, []);
});

for (const slot of ['official', 'provider']) {
  test('Antigravity reuses only the same saved profile balance on ' + slot, async t => {
    const config = managerConfig(t, slot);
    const identity = 'b'.repeat(64);
    let hidden = false, directReads = 0, calls = 0, now = 0;
    let reply = { identity, amountCny: 3.5 };
    const runtime = portalMain.createRuntime({
      config,
      readSecret: () => { directReads++; },
      fetchJson: () => { directReads++; },
      isPrivacyHidden: () => hidden,
      now: () => now,
      readBalance: async () => { calls++; return reply; },
    });
    const query = () => {
      now += 300000;
      return runtime.querySnapshot({ autoBalance: true });
    };
    await runtime.querySnapshot({ includeAmount: false });
    assert.equal(calls, 0);
    const first = await query();
    assert.equal(first.amountDisplay, '¥3.50');
    assert.ok(first.balanceUpdatedAt > 0);
    assert.equal(first.activeSlot, slot);
    assert.ok(!JSON.stringify(first).includes(identity));
    assert.ok(!JSON.stringify(first).includes(config.balanceHelper[0]));
    reply = { identity, amountCny: null };
    const retained = await query();
    assert.equal(retained.amountDisplay, first.amountDisplay);
    assert.equal(retained.balanceUpdatedAt, first.balanceUpdatedAt);
    reply = { identity: 'c'.repeat(64), amountCny: null };
    assert.equal((await query()).amountDisplay, null);
    for (const invalid of [null, { amountCny: 12 }, { identity, amountCny: '32' }, -4, Infinity]) {
      reply = invalid;
      const result = await query();
      assert.equal(result.amountDisplay, null);
      assert.equal(result.lastError, null);
      assert.deepEqual(result.actions, [{ id: 'balance', label: '查余额 · 充值' }]);
    }
    reply = 4.75;
    assert.equal((await query()).amountDisplay, '¥4.75');
    reply = { identity, amountCny: null };
    assert.equal((await query()).amountDisplay, null);
    reply = { identity, amountCny: 7 };
    const pending = query();
    hidden = true;
    assert.equal((await pending).amountDisplay, null);
    const before = calls;
    assert.equal((await query()).amountMasked, true);
    assert.equal(calls, before);
    assert.equal(directReads, 0);
    assert.equal(fs.readFileSync(config.routeStatePath, 'utf8'), JSON.stringify({
      slot, gatewayUrl: 'https://example.com', secretRef: 'ref',
    }));
  });
}

// The main process and the preload must see the same elapsed time. A timer
// scheduled after a focus change can be shorter than the full polling interval.
function managerClock() {
  let time = 1000000, serial = 0;
  const timers = new Map();
  const settle = () => new Promise(resolve => setImmediate(resolve));
  return {
    now: () => time,
    install(window) {
      window.setTimeout = (fn, delay) => {
        const id = ++serial;
        timers.set(id, { fn, at: time + delay });
        return id;
      };
      window.clearTimeout = id => timers.delete(id);
    },
    async advance(ms) {
      const until = time + ms;
      await settle(); // deliver pending MutationObserver notifications
      for (;;) {
        const next = [...timers].sort((a, b) => a[1].at - b[1].at)[0];
        if (!next || next[1].at > until) break;
        timers.delete(next[0]);
        time = next[1].at;
        next[1].fn();
        await settle();
      }
      time = until;
    },
    hasRefresh: () => [...timers.values()].some(timer => timer.at - time > 1000),
  };
}

test('Antigravity joins balance reads across windows without letting a route-only snapshot revoke them', async t => {
  const handlers = new Map();
  const pending = Promise.withResolvers();
  let calls = 0, now = 0;
  portalMain.createRuntime({
    config: managerConfig(t), electron: { ipcMain: { handle: (name, fn) => handlers.set(name, fn) } },
    isPrivacyHidden: () => false, now: () => now,
    readBalance: () => ++calls === 1 ? pending.promise : { identity: 'b'.repeat(64), amountCny: 7 },
  }).install();
  const a = routeWindow(t).event, b = routeWindow(t).event;
  const snapshot = handlers.get('cca:ag-portal:snapshot');
  const canDisplay = handlers.get('cca:ag-portal:can-display');
  const first = snapshot(a, { autoBalance: true });
  const second = snapshot(b, { autoBalance: true });
  assert.equal((await snapshot(b)).amountMasked, true);
  now = 240;
  pending.resolve({ identity: 'a'.repeat(64), amountCny: 15 });
  for (const result of await Promise.all([first, second])) {
    assert.equal(result.amountDisplay, '¥15.00');
    assert.equal(result.autoRetryMs, 299760);
  }
  assert.equal(calls, 1);
  await snapshot(b);
  assert.equal(canDisplay(a, 0), true);
  now += 5000;
  assert.equal((await snapshot(b, { autoBalance: true, manual: true })).amountDisplay, '¥7.00');
  assert.equal(canDisplay(a, 0), false, 'a different account cannot keep the old amount visible');
  assert.equal(canDisplay(b, 0), true);
  assert.equal(calls, 2);
});

test('Antigravity drops a pending balance across a privacy transition even after visibility returns', async t => {
  const pending = Promise.withResolvers();
  let hidden = false;
  const runtime = portalMain.createRuntime({
    config: managerConfig(t), isPrivacyHidden: () => hidden, readBalance: () => pending.promise,
  });
  const first = runtime.querySnapshot({ autoBalance: true });
  hidden = true;
  assert.equal((await runtime.querySnapshot()).amountMasked, true);
  hidden = false;
  pending.resolve({ identity: 'a'.repeat(64), amountCny: 12 });
  assert.equal((await first).stale, true);
  assert.equal((await runtime.querySnapshot({ autoBalance: true })).amountDisplay, null);
});

test('Antigravity route watch updates saved profiles during a balance read without treating them as live', async t => {
  const config = managerConfig(t);
  const handlers = new Map();
  const pending = Promise.withResolvers();
  let probes = 0;
  const runtime = portalMain.createRuntime({
    config, electron: { ipcMain: { handle: (name, fn) => handlers.set(name, fn) } },
    isPrivacyHidden: () => false,
    readBalance: () => { probes++; return pending.promise; },
  });
  runtime.install();
  const host = routeWindow(t);
  const snapshot = handlers.get('cca:ag-portal:snapshot');
  const initial = await snapshot(host.event);
  assert.equal(initial.hasProviderConfig, true);
  const balance = snapshot(host.event, { autoBalance: true });
  fs.writeFileSync(config.routeStatePath, JSON.stringify({ slot: 'provider' }));
  const [channel, update] = await host.next();
  assert.equal(channel, 'cca:ag-portal:route-changed');
  assert.equal(update.activeSlot, 'official');
  assert.equal(update.hasProviderConfig, false);
  assert.doesNotMatch(JSON.stringify(update), /secretRef|gatewayUrl|amount|identity/);
  pending.resolve({ identity: 'a'.repeat(64), amountCny: 15 });
  const result = await balance;
  assert.equal(result.hasProviderConfig, false);
  assert.equal(result.amountDisplay, '¥15.00');
  assert.equal(probes, 1);
  host.event.sender.emit('destroyed');
  fs.writeFileSync(config.routeStatePath, JSON.stringify({ slot: 'provider', gatewayUrl: 'https://example.com', secretRef: 'ref' }));
  const reopened = await snapshot(routeWindow(t).event);
  assert.equal(reopened.hasProviderConfig, true);
  assert.equal(reopened.activeSlot, 'official');
});

test('Antigravity reconciles edits made while the route watch was unavailable', async t => {
  const config = managerConfig(t);
  const handlers = new Map();
  const host = routeWindow(t);
  portalMain.createRuntime({
    config, electron: { ipcMain: { handle: (name, fn) => handlers.set(name, fn) } },
    isPrivacyHidden: () => false,
  }).install();
  const snapshot = () => handlers.get('cca:ag-portal:snapshot')(host.event);
  const unavailable = t.mock.method(fs, 'watch', () => { throw new Error('watch unavailable'); });
  assert.equal((await snapshot()).hasProviderConfig, true);
  fs.writeFileSync(config.routeStatePath, '{}');
  unavailable.mock.restore();
  assert.equal((await snapshot()).hasProviderConfig, false);
});

test('Antigravity route notifications update the user fallback and cancel an outdated preview without a probe', async t => {
  const config = managerConfig(t);
  fs.unlinkSync(config.routeStatePath);
  let probes = 0;
  const handlers = new Map();
  const runtime = portalMain.createRuntime({
    config, electron: { ipcMain: { handle: (name, fn) => handlers.set(name, fn) } },
    isPrivacyHidden: () => false,
    readBalance: async () => { probes++; return { identity: 'a'.repeat(64), amountCny: 8 }; },
  });
  runtime.install();
  const host = routeWindow(t);
  const { adapter, state, listeners } = await preloadFixture(t,
    async (channel, opts) => handlers.get(channel)?.(host.event, opts));
  const receive = async () => {
    const [channel, route] = await host.next();
    listeners.get(channel)({}, route);
  };
  assert.equal(state().activeSlot, 'official');
  fs.writeFileSync(config.userConfigPath, JSON.stringify({ gateway: { enabled: true, url: 'https://example.com' } }));
  await receive();
  assert.equal(state().activeSlot, 'provider');
  adapter.onSwitch();
  assert.equal(state().confirmPending, true);
  fs.unlinkSync(config.userConfigPath);
  await receive();
  assert.equal(state().activeSlot, 'official');
  assert.equal(state().confirmPending, false);
  assert.equal(probes, 1);
});

test('Antigravity reuses the route across time and focus but respects privacy and manual refresh', async t => {
  const config = managerConfig(t);
  const clock = managerClock();
  let reads = 0, hidden = false;
  const readFile = fs.readFileSync;
  t.mock.method(fs, 'readFileSync', (file, ...args) => {
    if (file === config.routeStatePath) reads++;
    return readFile(file, ...args);
  });
  const runtime = portalMain.createRuntime({
    config, now: clock.now, isPrivacyHidden: () => hidden,
    readBalance: async () => ({ identity: 'b'.repeat(64), amountCny: 7 }),
  });
  const { adapter, state, window } = await preloadFixture(t, async (name, args) => {
    if (name.endsWith('snapshot')) return runtime.querySnapshot(args);
  }, undefined, clock);
  const initial = reads;
  assert.equal(initial, 1);
  await adapter.onOpen();
  assert.equal(state().remainingText, '¥7.00');
  adapter.onOpenChange(false);
  hidden = true;
  await clock.advance(30_000);
  await adapter.onOpen();
  assert.equal(reads, initial);
  assert.equal(state().showBalance, false);
  adapter.onOpenChange(false);
  await clock.advance(86_400_000);
  await adapter.onOpen();
  assert.equal(reads, initial);
  await adapter.onRefresh();
  assert.equal(reads, initial + 1);
  adapter.onOpenChange(false);
  window.dispatchEvent(new window.Event('blur'));
  window.dispatchEvent(new window.Event('focus'));
  await adapter.onOpen();
  assert.equal(reads, initial + 1);
});

test('Antigravity schedules from the host attempt after IPC latency, including a failed first probe', async t => {
  const clock = managerClock();
  const start = Promise.withResolvers();
  const attempts = [];
  const runtime = portalMain.createRuntime({
    config: managerConfig(t), now: clock.now, isPrivacyHidden: () => false,
    readBalance: async () => {
      attempts.push(clock.now());
      return attempts.length === 1 ? null : { identity: 'e'.repeat(64), amountCny: 5 };
    },
  });
  const { adapter, state } = await preloadFixture(t, async (name, opts) => {
    if (name.endsWith('snapshot')) {
      if (opts.autoBalance) await start.promise;
      return runtime.querySnapshot(opts);
    }
    return true;
  }, undefined, clock);
  await clock.advance(240);
  start.resolve();
  await clock.advance(0);
  assert.equal(attempts.length, 1);
  await clock.advance(60_000);
  await adapter.onOpen();
  await clock.advance(239_999);
  assert.equal(attempts.length, 1);
  await clock.advance(1);
  assert.equal(attempts.length, 2);
  assert.equal(attempts[1] - attempts[0], 300_000);
  assert.equal(state().remainingText, '¥5.00');
  await adapter.onOpenChange(false);
  assert.ok(!clock.hasRefresh());
});

test('Antigravity reuses the startup result across focus and open, with manual and 5 minute limits', async t => {
  const config = managerConfig(t);
  const reasons = [];
  const clock = managerClock();
  let calls = 0, hidden = false, finish = null;
  const identity = 'c'.repeat(64);
  const handlers = new Map();
  const runtime = portalMain.createRuntime({
    config,
    electron: { ipcMain: { handle: (name, handler) => handlers.set(name, handler) } },
    isPrivacyHidden: () => hidden,
    now: clock.now,
    readBalance: async (_, reason) => {
      reasons.push(reason);
      calls++;
      if (calls === 2) return new Promise(resolve => { finish = resolve; });
      return { identity, amountCny: calls };
    },
  });
  runtime.install();
  const frame = { url: 'file:///app/index.html' };
  const event = { senderFrame: frame, sender: { mainFrame: frame } };
  const { adapter, window, state } = await preloadFixture(t,
    async (name, args) => handlers.get(name)?.(event, args), undefined, clock);
  assert.equal(calls, 1);
  assert.equal(state().savedBalance, true);
  assert.equal(state().amountMasked, false);
  assert.equal(state().activeSlot, 'official');
  assert.equal(state().showBalance, true);
  assert.equal(state().remainingText, '¥1.00');
  await adapter.onOpen();
  assert.equal(calls, 1);
  assert.equal(state().remainingText, '¥1.00');
  await clock.advance(8000);
  window.dispatchEvent(new window.Event('blur'));
  window.dispatchEvent(new window.Event('focus'));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(calls, 1);
  assert.equal(state().remainingText, '¥1.00');
  const stamp = state().balanceUpdatedAt;
  const manual = adapter.onRefresh();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(state().remainingText, '¥1.00');
  finish({ identity, amountCny: null });
  await manual;
  assert.equal(state().balanceUpdatedAt, stamp);
  assert.equal(state().remainingText, '¥1.00');
  assert.equal(await adapter.onRefresh(), null);
  assert.equal(calls, 2);
  await clock.advance(299999);
  assert.equal(calls, 2);
  await clock.advance(1);
  assert.equal(state().remainingText, '¥3.00');
  hidden = true;
  await clock.advance(1000);
  assert.equal(state().showBalance, false);
  assert.equal(state().remainingText, null);
  assert.equal(state().actions[0].id, 'balance');
  assert.equal(state().errorText, '');
  await clock.advance(299000);
  assert.equal(calls, 3);
  window.dispatchEvent(new window.Event('blur'));
  assert.ok(!clock.hasRefresh());
  hidden = false;
  window.dispatchEvent(new window.Event('focus'));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(state().remainingText, '¥4.00');
  assert.deepEqual(reasons, ['startup', 'manual', 'timer', 'focus']);
  await adapter.onOpenChange(false);
  assert.equal(state().remainingText, null);
  assert.ok(!clock.hasRefresh());
});

async function turnFixture(t) {
  const clock = managerClock();
  const requests = [];
  const { window } = await preloadFixture(t, async (name, args) => {
    if (name.endsWith('snapshot') && args.autoBalance) requests.push(args);
    return { activeSlot: 'official', hasBalanceHelper: true, amountMasked: true };
  }, undefined, clock);
  const add = (testId, parent = window.document.body, tag = 'div') => {
    const element = window.document.createElement(tag);
    element.dataset.testid = testId;
    element.getClientRects = () => [{ width: 20, height: 20 }];
    return parent.appendChild(element);
  };
  const view = add('conversation-view');
  view.dataset.cascadeId = 'turn-fixture';
  const box = add('agent-input-box', view);
  const button = add('send-button', box, 'button');
  button.disabled = true;
  const change = async (id, disabled = false) => {
    button.dataset.testid = id;
    button.disabled = disabled;
    await clock.advance(200);
  };
  const start = () => change('input-cancel-button');
  const finish = () => change('send-button', true);
  return { window, clock, requests, add, view, box, button, start, finish, change };
}

test('Antigravity refreshes once after the same main composer finishes, respecting the 15 second limit', async t => {
  const { clock, start, finish, requests, view } = await turnFixture(t);
  const firstAllowed = clock.now() + 15000;
  await clock.advance(500);
  assert.equal(requests.length, 1, 'loading history is not a completed turn');
  await start();
  await finish();
  await clock.advance(firstAllowed - clock.now() - 1);
  assert.equal(requests.length, 1);
  await clock.advance(1);
  assert.equal(requests.length, 2);
  assert.equal(requests[1].turnCompleted, true);
  view.appendChild(view.ownerDocument.createElement('div'));
  await clock.advance(20000);
  assert.equal(requests.length, 2);
  await start();
  await finish();
  await clock.advance(1499);
  assert.equal(requests.length, 2);
  await clock.advance(1);
  assert.equal(requests.length, 3);
});

test('Antigravity 2.40 keeps Voice beside Stop and leaves Voice alone after a reply', async t => {
  const { clock, start, requests, change, button, box, add } = await turnFixture(t);
  add('voice-start-button', box, 'button');
  button.remove();
  await clock.advance(20000);
  assert.equal(requests.length, 1);
  box.appendChild(button);
  await start();
  await clock.advance(2000);
  assert.equal(requests.length, 1);
  button.remove();
  await clock.advance(1700);
  assert.equal(requests.length, 2);
  assert.equal(requests[1].turnCompleted, true);
  box.appendChild(button);
  await start();
  button.click();
  button.remove();
  await clock.advance(20000);
  box.appendChild(button);
  await start();
  await change('send-button');
  await clock.advance(2000);
  assert.equal(requests.length, 2);
});

test('Antigravity ignores drafts, cancellation, other conversations, loading, and lost focus', async t => {
  const { window, clock, requests, view, box, button, start, finish, change, add } = await turnFixture(t);
  await clock.advance(20000);
  for (const action of ['draft', 'input', 'cancel', 'switch', 'loading', 'delayed switch', 'blur']) {
    await start();
    if (action === 'draft') await change('send-button');
    if (action === 'input') box.dispatchEvent(new window.Event('input', { bubbles: true }));
    if (action === 'cancel') button.click();
    if (action === 'switch') view.dataset.cascadeId = 'another';
    if (action === 'loading') await change('send-button-loading');
    await finish();
    if (action === 'delayed switch') view.dataset.cascadeId = 'third';
    if (action === 'blur') window.dispatchEvent(new window.Event('blur'));
    await clock.advance(2000);
    assert.equal(requests.length, 1, action);
  }
  window.dispatchEvent(new window.Event('focus'));
  const extra = add('conversation-view');
  extra.dataset.cascadeId = 'split-pane';
  await start();
  await finish();
  await clock.advance(2000);
  assert.equal(requests.length, 1, 'multiple visible panes');
  extra.remove();
  window.document.body.appendChild(box);
  await start();
  await finish();
  await clock.advance(2000);
  assert.equal(requests.length, 1, 'unrelated composer');
});
