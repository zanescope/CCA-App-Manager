'use strict';

// CCA-App-Manager in-process Antigravity App portal runtime (main process).
// - Balance queries and key changes use the plugin's native worker.
// - Never exposes raw API keys to renderer; balance follows the manager's privacy setting.
// - Public requests use HTTPS. Local HTTP requires an enabled custom endpoint policy.
// - Supports in-window Official OAuth <-> Provider Gateway (`AGY_LLM_GATEWAY_*`) switching
//   by restarting `language_server` via Antigravity's built-in `onPortChanged` reload flow.

const dns = require('dns');
const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');

const __ccaShared =
  typeof __CCA_PORTAL_MAIN_HELPERS__ !== 'undefined'
    ? __CCA_PORTAL_MAIN_HELPERS__
    : require('../../../shared/portal-main-helpers.cjs');
const {
  BALANCE_INTERVALS,
  PRIVACY_STATE,
  execPinnedBalanceHelper,
  isPrivacyPreferenceHidden,
  isTunFakeIpV4,
  sanitizeBadgeIcon,
  sanitizeThemeAccent,
  validBalanceHelper,
} = __ccaShared;
const isPublicIp = (addr) => __ccaShared.isPublicIp(addr, net.isIP);
const isSafeHttpsUrl = (raw) => __ccaShared.isSafeHttpsUrl(raw, net.isIP);
const sanitizeActions = (list) => __ccaShared.sanitizeWebActions(list, net.isIP, false);

const GATEWAY_ENV_KEYS = Object.freeze([
  'AGY_LLM_GATEWAY_URL',
  'AGY_LLM_GATEWAY_API_KEY',
  'AGY_LLM_GATEWAY_WIRE_PROTOCOL',
  'AGY_LLM_GATEWAY_MODELS',
  'AGY_LLM_GATEWAY_EXTRA_MODELS',
  'AGY_LLM_GATEWAY_HEADERS',
  'AGY_LLM_GATEWAY_TIER_PRO',
  'AGY_LLM_GATEWAY_TIER_FLASH',
  'AGY_LLM_GATEWAY_TIER_FLASH_LITE',
]);

const DEFAULT_CONFIG = Object.freeze({
  brandName: 'CCA Portal',
  routeStatePath: '',
  balanceEndpointUrl: '',
  websiteUrl: '',
  allowRouteSwitch: true,
  badgeIconDataUrl: '',
  themeAccent: '',
  actions: [],
});

function hasConfiguredRoute(route, allowLocal) {
  return isSafeHttpsUrl(route?.gatewayUrl) || !!(allowLocal && __ccaShared.localGatewayUrl(route?.gatewayUrl));
}

function sameOrigin(urlA, urlB) {
  try {
    return new URL(urlA).origin === new URL(urlB).origin;
  } catch {
    return false;
  }
}

function isTrustedLoopbackHubUrl(frameUrl) {
  try {
    const parsed = new URL(frameUrl);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return false;
    if (parsed.username || parsed.password) return false;
    const host = parsed.hostname.toLowerCase();
    if (host !== '127.0.0.1') return false;
    const port = Number(parsed.port);
    return Number.isInteger(port) && port > 0 && port <= 65535;
  } catch {
    return false;
  }
}

function isTrustedPortalEvent(evt) {
  const frame = evt && evt.senderFrame;
  if (!frame || frame.parent || !evt.sender || frame !== evt.sender.mainFrame) return false;
  const frameUrl = String(frame.url || '').trim();
  return /^(file|app|vscode-file):/i.test(frameUrl) || isTrustedLoopbackHubUrl(frameUrl);
}

function readUserConfigGatewaySlot(explicitPath) {
  try {
    const cfgPath = explicitPath || path.join(os.homedir(), '.gemini', 'config', 'config.json');
    const st = fs.lstatSync(cfgPath);
    if (st.isSymbolicLink() || !st.isFile()) return { slot: 'unknown' };
    const parsed = JSON.parse(fs.readFileSync(cfgPath, 'utf8'));
    const gw = parsed && typeof parsed === 'object' ? parsed.gateway : null;
    if (!gw || typeof gw !== 'object' || gw.enabled !== true) return null;
    const url = typeof gw.url === 'string' ? gw.url.trim() : '';
    if (!url) return { slot: 'unknown' };
    let hostLabel = '';
    try {
      hostLabel = new URL(url).host || '';
    } catch {}
    return {
      slot: 'provider',
      wireProtocol: gw.wireProtocol === 'genai' ? 'genai' : 'openai',
      providerLabel: hostLabel,
    };
  } catch (err) {
    return err?.code === 'ENOENT' ? null : { slot: 'unknown' };
  }
}

function replaceConfigFile(filePath, text) {
  const tmp = `${filePath}.${process.pid}.${Date.now()}.${Math.random().toString(16).slice(2, 8)}.tmp`;
  try {
    fs.writeFileSync(tmp, text, { encoding: 'utf8', mode: 0o600, flag: 'wx' });
    __ccaShared.replaceFile(fs,tmp,filePath);
  } catch (err) {
    if (err.code !== 'EEXIST') {
      try { fs.unlinkSync(tmp); } catch {}
    }
    throw err;
  }
}

function disableUserConfigGatewayIfEnabled(explicitPath) {
  const cfgPath = explicitPath || path.join(os.homedir(), '.gemini', 'config', 'config.json');
  let raw, parsed;
  try {
    const st = fs.lstatSync(cfgPath);
    if (st.isSymbolicLink() || !st.isFile()) return;
    raw = fs.readFileSync(cfgPath, 'utf8');
    parsed = JSON.parse(raw);
  } catch {
    // Non-fatal: missing or unreadable user config leaves env-based route control authoritative.
    return;
  }
  if (!parsed?.gateway || parsed.gateway.enabled !== true) return;
  const original = {...parsed.gateway};
  parsed.gateway.enabled = false;
  const next = JSON.stringify(parsed, null, 2) + '\n';
  replaceConfigFile(cfgPath, next);
  return () => {
    // Never roll back over user edits made during the asynchronous restart.
    const st = fs.lstatSync(cfgPath);
    if (st.isSymbolicLink() || !st.isFile() || st.size > 4194304) return false;
    const observed = fs.readFileSync(cfgPath, 'utf8');
    const latest = JSON.parse(observed);
    // Only the enabled bit was changed. A native plugin refresh should not
    // prevent undo, but a different URL/credential must never be re-enabled.
    const fields = ['url','apiKey','wireProtocol','customHeaders'];
    if (!latest?.gateway || ![false,true].includes(latest.gateway.enabled) ||
        fields.some(key=>JSON.stringify(latest.gateway[key])!==JSON.stringify(original[key]))) return false;
    if (latest.gateway.enabled === true) return true;
    latest.gateway.enabled = original.enabled;
    if (fs.readFileSync(cfgPath,'utf8')!==observed) return false;
    replaceConfigFile(cfgPath, observed===next ? raw : JSON.stringify(latest,null,2)+'\n');
    return true;
  };
}

// The pinned plugin handles saved credentials off the main thread.
async function readPluginBalance(helper, reason) {
  return execPinnedBalanceHelper({
    helper, reason, client: "antigravity", load: require, platform: process.platform,
  });
}

// Read the Hub's first Connect JSON snapshot only. Never keep a background
// subscriber, forward a prompt or pass conversation contents to the renderer.
async function readAgentSnapshot(body) {
  const reader=body.getReader();
  let buffer=Buffer.alloc(5),offset=0;
  try {
    for (;;) {
      const {done,value}=await reader.read();
      if (done) throw Error('snapshot');
      let pos=0;
      while (pos<value.length) {
        const length=Math.min(buffer.length-offset,value.length-pos);
        buffer.set(value.subarray(pos,pos+length),offset);
        offset+=length;
        pos+=length;
        if (offset!==buffer.length) continue;
        if (buffer.length===5) {
          const size=buffer.readUInt32BE(1);
          if (buffer[0]!==0 || size<6 || size>4194304) throw Error('snapshot');
          buffer=Buffer.alloc(size);
          offset=0;
        } else return JSON.parse(buffer.toString('utf8')).update;
      }
    }
  } finally { await reader.cancel().catch(()=>{}); }
}

// The renderer never supplies a host, request path, credential or RPC body.
function localHub(ipc) {
  const auth = require('./authBootstrap.js');
  const windows = require('./utils.js');
  function onlyWindow(evt) {
    const hubs = windows.getLocalHubWindows();
    return hubs.length===1 && windows.getHubWebContents(hubs[0])===evt.sender &&
      new URL(evt.senderFrame.url).origin===auth.getActiveLsBaseUrl();
  }
  return {
    singleWindow:()=>windows.getLocalHubWindows().length===1,
    onlyWindow,
    // Reload is asynchronous. A default in the LS is not proof that the
    // original conversation's own model picker has switched.
    view(sender,id,previousPage,expected) {
      return new Promise((resolve,reject)=>{
        const nonce=require('node:crypto').randomUUID();
        let timer,deadline,lastPage;
        function finish(err,result) {
          clearTimeout(deadline);
          clearInterval(timer);
          ipc.removeListener('cca:ag-portal:view-result',receive);
          if (err) reject(Error(err));
          else resolve(result);
        }
        function receive(evt,data) {
          if (data?.nonce!==nonce || sender!==evt.sender || !isTrustedPortalEvent(evt) ||
              !data.page || data.page===previousPage) return;
          try { if (!onlyWindow(evt)) return; } catch { return; } // Frame detached mid-reload.
          if (data.busy || (data.id && data.id!==id)) return finish('busy');
          if (data.id!==id || !data.model || (expected && expected!==data.model)) {
            lastPage=null;
            return;
          }
          if (!previousPage || data.page===lastPage) finish(null,{page:data.page,model:data.model});
          lastPage=data.page;
        }
        function poll() {
          try { sender.send('cca:ag-portal:inspect-view',nonce); }
          catch { finish('busy'); }
        }
        ipc.on('cca:ag-portal:view-result',receive);
        deadline=setTimeout(()=>finish('view'),previousPage?12000:2000);
        timer=setInterval(poll,200);
        poll();
      });
    },
    async call(method,body) {
      const origin = auth.getActiveLsBaseUrl();
      const token = auth.getActiveLsCsrfToken();
      if (!isTrustedLoopbackHubUrl(origin) || !token) throw Error('server');
      const stream=method==='StreamAgentStateUpdates';
      const payload=Buffer.from(JSON.stringify(body));
      const frame=Buffer.alloc(5);
      frame.writeUInt32BE(payload.length,1);
      const response = await fetch(origin+'/exa.language_server_pb.LanguageServerService/'+method,{
        method:'POST',body:stream?Buffer.concat([frame,payload]):payload,redirect:'error',signal:AbortSignal.timeout(6000),
        headers:{'content-type':stream?'application/connect+json':'application/json',
          'connect-protocol-version':'1','x-codeium-csrf-token':token},
      });
      if (!response.ok) throw Error('server');
      const result=stream?await readAgentSnapshot(response.body):await response.json();
      if (auth.getActiveLsBaseUrl()!==origin || auth.getActiveLsCsrfToken()!==token) throw Error('server');
      return result;
    },
  };
}

async function idleTrajectory(hub,id) {
  const {trajectorySummaries:all} = await hub.call('GetAllCascadeTrajectories',{excludeSubtrajectories:false});
  const current = all?.[id];
  if (!current?.trajectoryId || !Number.isSafeInteger(current.stepCount) || current.stepCount<1 ||
      current.cloud || current.offlineRemoteControlCache || current.killed ||
      Object.values(all).some(t=>t.status!=='CASCADE_RUN_STATUS_IDLE' || t.notFullyIdle ||
        t.hasActiveChildren || t.hasRunningSubagents || Number(t.backgroundTaskCount)>0 || t.waitingSteps?.length))
    throw Error('busy');
  return {trajectoryId:current.trajectoryId,count:current.stepCount,lastInput:current.lastUserInputTime};
}

async function unchangedTrajectory(hub,id,stamp) {
  const now=await idleTrajectory(hub,id);
  return now.trajectoryId===stamp.trajectoryId && now.count===stamp.count && now.lastInput===stamp.lastInput;
}

async function checkTargetWindow(hub,id,target,stamp) {
  const empty={startIndex:0,endIndexExclusive:0};
  const update=await hub.call('StreamAgentStateUpdates',{
    conversationId:id,subscriberId:require('node:crypto').randomUUID(),
    initialStepsPageBounds:{startIndex:-50},initialGeneratorMetadatasPageBounds:empty,
    initialExecutorMetadatasPageBounds:empty,trajectoryVerbosity:'CLIENT_TRAJECTORY_VERBOSITY_PROD_UI',
  });
  const slice=update?.mainTrajectoryUpdate?.stepsUpdate;
  if (update?.conversationId!==id || update.trajectoryId!==stamp.trajectoryId ||
      slice?.totalLength!==stamp.count) throw Error('trajectory');
  if (!update.fullyIdle || update.status!=='CASCADE_RUN_STATUS_IDLE' || update.openElsewhere ||
      update.activeHook || update.mainTrajectoryUpdate.lastStepError) throw Error('busy');
  const usage=update.contextWindowUsage;
  const used=usage?.estimatedTokensUsed;
  const last=usage?.lastStepIndex??0;
  if (!target.context || !Number.isSafeInteger(used) || used<=0 || !Number.isSafeInteger(last) ||
      last<0 || last>=slice.totalLength || !(usage.maxContextTokens>0)) throw Error('size');
  // A completed checkpoint can be newer than the displayed token count.
  // estimatedAfterCompaction is a flag, never a number of tokens.
  const checkpoints=update.compactionInfo?.compactedAtStepIndices??[];
  if (!Array.isArray(checkpoints) || checkpoints.some((v,i)=>!Number.isSafeInteger(v) ||
      v<0 || v>=slice.totalLength || (i>0 && v<=checkpoints[i-1]))) throw Error('trajectory');
  const latest=checkpoints.at(-1)??-1;
  let recent=latest>=last;
  for (const [i,step] of (slice.steps??[]).entries()) {
    if (step.type!=='CORTEX_STEP_TYPE_CHECKPOINT' || step.checkpoint?.intentOnly) continue;
    const index=step.metadata?.sourceTrajectoryStepInfo?.stepIndex??slice.indices?.[i];
    if (!Number.isSafeInteger(index) || index<0 || index>=slice.totalLength) throw Error('trajectory');
    if (index<last) continue;
    if (step.status!=='CORTEX_STEP_STATUS_DONE' || step.checkpoint?.modelSummarizationFailed ||
        step.checkpoint?.usedFallbackSummary || step.error) throw Error('compression');
    recent=true;
  }
  if (recent && usage.estimatedAfterCompaction!==true) throw Error('stale');
  if (!__ccaShared.fitsTargetWindow(used,target.context)) throw Error('oversize');
  return JSON.stringify(checkpoints);
}

async function contextLimitHint(hub,id) {
  try {
    const {commands}=await hub.call('GetSlashCommands',{cascadeId:id});
    // A user skill can have the same name as the native command.
    if (Array.isArray(commands) && commands.some(cmd=>cmd?.info?.name==='compact' &&
        (cmd.info.type==='SLASH_COMMAND_TYPE_SYSTEM' || cmd.info.type===1))) {
      return '上下文过长，请输入 / 选「压缩对话」';
    }
  } catch { /* Older clients may not expose the command list. */ }
  return '上下文过长，请新建会话。';
}

function createRuntime(deps) {
  const electron = deps.electron;
  const config = Object.assign({}, DEFAULT_CONFIG, deps.config || {});
  const allowLocal = config.allowCustomEndpoints === true;
  const readSecret = route => typeof deps.readSecret === 'function'
    ? deps.readSecret(route.secretRef)
    : defaultReadSecret(route, config.balanceHelper, deps.readCredential);
  const fetchJson = typeof deps.fetchJson === 'function' ? deps.fetchJson : defaultFetchJson;
  const isPrivacyHidden = typeof deps.isPrivacyHidden === 'function'
    ? deps.isPrivacyHidden
    : () => readPrivacyModeHidden(config.routeStatePath, config.privacyStatePath);
  const languageServer = deps.languageServer || null;
  const badgeIconDataUrl = sanitizeBadgeIcon(config.badgeIconDataUrl);
  const themeAccent = sanitizeThemeAccent(config.themeAccent);
  const safeActions = sanitizeActions(config.actions);
  const publicActions = safeActions.map(({ id, label }) => ({ id, label }));
  const websiteUrl = isSafeHttpsUrl(config.websiteUrl) ? config.websiteUrl : null;
  const hasBalanceEndpoint = isSafeHttpsUrl(config.balanceEndpointUrl);
  const hasBalanceHelper = config.balanceHelper != null;
  const verification = __ccaShared.createRouteVerifier("antigravity", config.balanceHelper, require, process.platform);
  const liveChecks = new WeakMap();
  const modelOrigin = __ccaShared.modelOrigin(config.modelEndpoint);
  const editKey = __ccaShared.createKeyEditor("antigravity", config.balanceHelper, require, process.platform, verification,
    () => modelOrigin && loadRouteStateWithMeta(config.routeStatePath).state.wireProtocol);
  let rejected = false;
  const readBalance = deps.readBalance || readPluginBalance;
  let balanceRequest = null;
  let lastBalance = null;
  let balanceEpoch = 0;
  const displayedAccounts = new WeakMap();
  const now = deps.now || Date.now;
  let lastAttempt = -Infinity;
  let lastGeneration;

  let routeStateResult = loadRouteStateWithMeta(config.routeStatePath);
  let startupRoute = routeStateResult;
  let activeRoute = routeStateResult.state;
  // Only keep the outcome of the credential read the language server already needs.
  const missingCredential = new WeakSet();
  const blockedCredential = new WeakSet();
  let snapshotSeq = 0;
  let routeRestartCount = 0;
  let routeSummary = null;
  let switching = null;
  const routes = __ccaShared.createRouteEvents({
    fs, path, trusted: isTrustedPortalEvent, channel: 'cca:ag-portal:route-changed',
    targets: () => [
      config.routeStatePath,
      config.userConfigPath || path.join(os.homedir(), '.gemini', 'config', 'config.json'),
    ].filter(Boolean).map(file => [path.dirname(file), name => name === path.basename(file).toLowerCase()]),
    changed() {
      routeSummary = null;
      if (switching) return;
      const route = currentRoute();
      lastState = { ...lastState, ...route };
      return route;
    },
    onSubscribe() { routeSummary = null; },
  });
  let lastState = {
    brandName: config.brandName,
    badgeIconDataUrl,
    themeAccent,
    hasBalanceEndpoint,
    actions: publicActions,
    activeSlot: activeRoute.slot,
    wireProtocol: activeRoute.wireProtocol || null,
    providerLabel: activeRoute.providerLabel || null,
    keyStatus: activeRoute.slot === 'official' ? 'official' : 'unverified',
    amountMasked: true,
    amountDisplay: null,
    websiteUrl,
    allowRouteSwitch: Boolean(config.allowRouteSwitch),
    routeRestartCount: 0,
    lastError: null,
  };

  function revokeManagerBalance() {
    rejected = false;
    ++balanceEpoch;
    balanceRequest = lastBalance = null;
  }

  function queryManager(reason) {
    const helper = config.balanceHelper;
    if (!validBalanceHelper(helper)) return null;
    if (balanceRequest?.generation === routeRestartCount) return balanceRequest.value;
    const request = { generation: routeRestartCount };
    request.value = Promise.resolve().then(() => readBalance(helper, reason)).catch(() => null).then(value => {
      // Publish a single result and timestamp for every window sharing this attempt.
      if (balanceRequest !== request) return null;
      rejected = value?.keyStatus === 'invalid';
      if (rejected) {
        verification.reset();
        liveChecks.delete(activeRoute);
        routeSummary = null;
      }
      const legacy = typeof value === 'number';
      const identity = legacy ? Symbol() : typeof value?.identity === 'string' && /^[a-f0-9]{64}$/i.test(value.identity)
        ? value.identity : null;
      const amount = legacy && value<0 ? null : __ccaShared.amountText(value);
      if (identity && amount) {
        lastBalance = { identity, visible: { amountDisplay: amount, balanceUpdatedAt: Date.now() } };
      } else if (!identity || value?.amountCny !== null || identity !== lastBalance?.identity) {
        lastBalance = null;
      }
      return lastBalance?.visible ?? null;
    }).finally(() => {
      if (balanceRequest === request) balanceRequest = null;
    });
    balanceRequest = request;
    return request.value;
  }

  function verifyRouteKey(route, apiKey) {
    const check = { status: 'unverified' };
    liveChecks.set(route, check);
    verification.check(route.gatewayUrl, apiKey).then(status => {
      if (liveChecks.get(route) !== check) return;
      check.status = status;
      if (activeRoute !== route || status === 'unverified') return;
      routeSummary = null;
      if (!switching) routes.notify();
    });
  }

  const router = __ccaShared.createModelRouter(require, 'antigravity', electron, deps.fetchModels,
    {url:config.modelEndpoint, validationProtocol:config.validationProtocol}, config.brandName);
  const catalogs = new WeakMap();
  const unavailable = new WeakSet();
  let requestedModel, installedModel, modelNotice;
  // Native ModelsConfig.List is read before the LS announces its port. The
  // environment carries credentials, never put a secondary key in config.json.
  // Only overlay a managed default, not a user catalog, tiers or listSource.
  const configPath = config.userConfigPath || path.join(os.homedir(),'.gemini','config','config.json');
  const hash = value => require('node:crypto').createHash('sha256').update(JSON.stringify(value)).digest('hex');
  let originalProfile;
  function withNativeModels(catalog) {
    if (!modelOrigin || !electron?.app?.getPath || (!config.userConfigPath && !hasBalanceHelper)) return;
    const journal = path.join(electron.app.getPath('userData'),'cca-ag-startup-models.json');
    if (!catalog && !fs.existsSync(journal)) return;
    const st = fs.lstatSync(configPath);
    if (!st.isFile() || st.size>4194304) return;
    const raw = fs.readFileSync(configPath,'utf8');
    const data = JSON.parse(raw);
    if (!catalog) {
      const entry = fs.lstatSync(journal);
      if (!entry.isFile() || entry.size>4096) return;
      const {installed,previous,profile} = JSON.parse(fs.readFileSync(journal,'utf8'));
      if (profile!==hash(configPath)) return;
      if (hash(data.models ?? {})===installed && previous && typeof previous==='object' &&
          Object.keys(previous).every(k=>k==='defaultModelId') &&
          typeof previous.defaultModelId==='string') {
        data.models = previous;
        if (fs.readFileSync(configPath,'utf8')!==raw) return;
        const restored = originalProfile && originalProfile.applied===hash(raw)
          ? originalProfile.raw : JSON.stringify(data,null,2)+'\n';
        replaceConfigFile(configPath,restored);
      }
      fs.unlinkSync(journal);
      return;
    }
    const previous = data.models;
    if (!previous || typeof previous.defaultModelId!=='string' ||
        Object.keys(previous).some(k=>k!=='defaultModelId') ||
        previous.defaultModelId!==(activeRoute.models[0] || '') ||
        data.gateway?.url!==activeRoute.gatewayUrl ||
        (data.gateway.apiKey!==catalog.primary && !(activeRoute.generation && data.gateway.apiKey==null &&
          validSecret(readSecret(activeRoute))===catalog.primary)) ||
        (data.gateway.wireProtocol || 'openai')!==activeRoute.wireProtocol) return;
    if (!catalog.selected.index && !catalog.rows.some(r=>r.context || r.output || r.efforts.length || r.thinking!=null) &&
        previous.defaultModelId===catalog.selected.id) return;
    const list = catalog.rows.map(row=>{
      const model = {modelId:row.id,displayName:row.id};
      if (row.context) model.maxTokens = row.context;
      if (row.output && (!row.context || row.output<row.context)) model.maxOutputTokens = row.output;
      if (row.thinking!=null || row.efforts.length)
        model.supportsThinking = row.thinking ?? row.efforts.some(level=>level!=='none');
      if (model.supportsThinking && row.budget && row.budget<model.maxOutputTokens) model.thinkingBudget = row.budget;
      return model;
    });
    data.models = {defaultModelId:catalog.selected.id,list};
    fs.writeFileSync(journal,JSON.stringify({installed:hash(data.models),previous,profile:hash(configPath)}),{flag:'wx',mode:0o600});
    if (fs.readFileSync(configPath,'utf8')!==raw) return;
    const applied = JSON.stringify(data,null,2)+'\n';
    replaceConfigFile(configPath,applied);
    originalProfile = {raw,applied:hash(applied)};
    return true;
  }
  function restoreModels() {
    try { withNativeModels(null); } catch { /* Never overwrite a changed or unreadable profile. */ }
    finally { originalProfile = undefined; }
  }
  function managedRoute(route) {
    if (!modelOrigin || route.slot !== 'provider' || !route.secretRef ||
        route.models.length > 1 || route.tierPro || route.tierFlash || route.tierFlashLite ||
        !__ccaShared.isManagedBase(route.gatewayUrl,modelOrigin) || isPrivacyHidden()) return;
    const token = validSecret(readSecret(route));
    if (token) return {token,protocol:route.wireProtocol,baseUrl:route.gatewayUrl};
  }
  async function prepareModels() {
    restoreModels();
    const route = activeRoute;
    catalogs.delete(route);
    unavailable.delete(route);
    try {
      // A manager-created route carries just the default. Respect a custom
      // allowlist and tier assignments supplied by an external installation.
      const scope = managedRoute(route);
      if (!scope) return;
      const catalog = await router.active(scope);
      if (route !== activeRoute || !catalog || managedRoute(route)?.token !== scope.token) return;
      const preferred = requestedModel?.id || catalog.preferred || route.models[0] || catalog.groups[0][0]?.id;
      const selected = catalog.routes.get(preferred);
      if (!selected) {
        if (!requestedModel && (catalog.preferred || catalog.groups.length>1)) {
          unavailable.add(route);
          modelNotice='原模型不可用，请在分组中另选模型。';
        }
        return;
      }
      // The native LS has one auth provider. Expose only the models which
      // resolve to that exact key, including when two groups overlap.
      const rows = [selected,...[...catalog.routes.values()].filter(r=>r.index===selected.index && r!==selected)];
      const ids = rows.map(row=>row.id);
      if (ids.join(',').length > 16000) return;
      catalogs.set(route, {ids,rows,primary:scope.token,selected,revision:catalog.revision});
      return restoreModels;
    } catch { /* Native startup must still work with the saved configuration. */ }
  }

  function applyLsEnv(envObj) {
    if (!envObj || typeof envObj !== 'object') return;
    for (const key of GATEWAY_ENV_KEYS) {
      delete envObj[key];
    }
    if (activeRoute.slot !== 'provider' && !routeStateResult.unreadable) return;
    const block = () => {
      // Keep the language server and the recovery UI alive in gateway mode.
      // Destination port zero cannot be a listening TCP service. Never pass
      // through a stale credential, select Google OAuth or contact the old URL.
      envObj.AGY_LLM_GATEWAY_URL = 'http://127.0.0.1:0';
      envObj.AGY_LLM_GATEWAY_API_KEY = 'blocked';
      envObj.AGY_LLM_GATEWAY_WIRE_PROTOCOL = activeRoute.wireProtocol;
      blockedCredential.add(activeRoute);
      missingCredential.add(activeRoute);
      installedModel = routeSummary = null;
      revokeManagerBalance();
    };
    if (!hasConfiguredRoute(activeRoute,allowLocal) || routeStateResult.unreadable) return block();
    const primary = activeRoute.secretRef && validSecret(readSecret(activeRoute));
    if (!primary && !deps.readSecret) return block();
    blockedCredential.delete(activeRoute);
    const prepared = catalogs.get(activeRoute);
    let catalog = prepared && prepared.primary===primary && !isPrivacyHidden() ? prepared : null;
    if (catalog) {
      // If a user-maintained catalog wins over the env list, it must not
      // accidentally receive the secondary group's credential.
      let applied;
      try { applied = withNativeModels(catalog); } catch { /* Keep the original profile. */ }
      if ((catalog.selected.index || requestedModel) && !applied) catalog = null;
    }
    // During an explicit handoff, a lost group or profile race must not
    // launch a target model with the primary key as a silent fallback.
    if (requestedModel && (!catalog || catalog.selected.key!==requestedModel.key ||
        catalog.selected.id!==requestedModel.id || catalog.selected.context!==requestedModel.context))
      throw Error('credential');
    // An unavailable saved choice must never inherit the primary credential.
    // Keep the preference for recovery and leave the other groups selectable.
    const blocked = unavailable.has(activeRoute);
    const apiKey = blocked ? null : catalog?.selected.key || primary;
    installedModel = catalog?.selected;
    routeSummary = null;
    // Keep the selected endpoint even when no key exists. Never inherit an old key.
    liveChecks.delete(activeRoute);
    if (apiKey) {
      missingCredential.delete(activeRoute);
      if (hasBalanceHelper && !__ccaShared.localGatewayUrl(activeRoute.gatewayUrl)) verifyRouteKey(activeRoute, apiKey);
      envObj.AGY_LLM_GATEWAY_API_KEY = apiKey;
    } else if (!blocked) {
      missingCredential.add(activeRoute);
    }
    const wire = activeRoute.wireProtocol === 'genai' ? 'genai' : 'openai';
    envObj.AGY_LLM_GATEWAY_URL = __ccaShared.localGatewayUrl(activeRoute.gatewayUrl) || activeRoute.gatewayUrl;
    envObj.AGY_LLM_GATEWAY_WIRE_PROTOCOL = wire;
    const models = blocked ? [] : catalog?.ids ?? activeRoute.models;
    if (Array.isArray(models) && models.length > 0) {
      envObj.AGY_LLM_GATEWAY_MODELS = models.join(',');
    }
    if (activeRoute.tierPro) envObj.AGY_LLM_GATEWAY_TIER_PRO = activeRoute.tierPro;
    if (activeRoute.tierFlash) envObj.AGY_LLM_GATEWAY_TIER_FLASH = activeRoute.tierFlash;
    if (activeRoute.tierFlashLite) envObj.AGY_LLM_GATEWAY_TIER_FLASH_LITE = activeRoute.tierFlashLite;
  }

  // Only a completed language-server restart changes the running route.
  // A saved profile can change independently. Keep secrets out of this projection.
  function currentRoute() {
    if (!routeSummary) {
      const fallback = !routeStateResult.fromDisk && activeRoute.slot === 'official' && !activeRoute.gatewayUrl
        ? readUserConfigGatewaySlot(config.userConfigPath) : null;
      const disk = loadRouteStateWithMeta(config.routeStatePath, startupRoute);
      const uncertain = disk.unreadable || (routeStateResult.unreadable &&
        (!disk.fromDisk || disk.state.slot !== activeRoute.slot));
      const activeSlot = uncertain ? 'unknown' : fallback?.slot || activeRoute.slot;
      // The Hub can request its first snapshot before the LS environment
      // callback. Check the bound slot before any automatic account request.
      if (activeRoute.slot==='provider' && !deps.readSecret &&
          (activeRoute.generation || activeRoute.secretRef.startsWith('cca-ag-portal:')) &&
          !blockedCredential.has(activeRoute) &&
          (!hasConfiguredRoute(activeRoute,allowLocal) || !validSecret(readSecret(activeRoute)))) {
        blockedCredential.add(activeRoute);
        missingCredential.add(activeRoute);
      }
      routeSummary = {
        hasProviderConfig: hasConfiguredRoute(disk.state,allowLocal) || fallback?.slot === 'provider',
        ...(activeSlot==='provider' && allowLocal && __ccaShared.localGatewayUrl(activeRoute.gatewayUrl) && {localGateway:true}),
        ...(blockedCredential.has(activeRoute) && {gatewayBlocked:true}),
        activeSlot,
        wireProtocol: fallback?.wireProtocol || activeRoute.wireProtocol || null,
        providerLabel: fallback ? fallback.providerLabel || config.brandName : activeRoute.providerLabel || null,
        keyStatus: activeSlot !== 'provider' ? 'official'
          : !fallback && (!activeRoute.secretRef.trim() || missingCredential.has(activeRoute)) ? 'missing' : liveChecks.get(activeRoute)?.status || 'unverified',
        routeRestartCount,
      };
      startupRoute = null;
    }
    return routeSummary;
  }

  async function querySnapshot(opts, sender) {
    const privacyLocked = Boolean(isPrivacyHidden());
    const includeAmount = !privacyLocked && opts?.includeAmount === true;
    const reason = opts?.manual === true ? 'manual' : opts?.turnCompleted === true ? 'turn'
      : __ccaShared.isAutomaticBalanceReason(opts?.autoReason) ? opts.autoReason : 'auto';
    const seq = ++snapshotSeq;
    if (!hasBalanceHelper || opts?.manual === true) routeSummary = null;
    const route = currentRoute();
    const effectiveSlot = route.activeSlot;
    const base = {
      ...route,
      seq,
      brandName: config.brandName,
      badgeIconDataUrl,
      themeAccent,
      hasBalanceHelper,
      hasBalanceEndpoint: !hasBalanceHelper && effectiveSlot === 'provider' && hasBalanceEndpoint &&
        isSafeHttpsUrl(activeRoute.gatewayUrl) && sameOrigin(config.balanceEndpointUrl, activeRoute.gatewayUrl),
      privacyLocked,
      actions: publicActions,
      websiteUrl,
      allowRouteSwitch: Boolean(config.allowRouteSwitch),
    };

    // A Hub reload may replace the renderer waiting for the switch. It must
    // not show an uncommitted route or initiate a balance probe.
    if (switching) return { stale: true, seq, switchProgress: { ...switching }, brandName: config.brandName };
    if (base.gatewayBlocked || base.localGateway) {
      revokeManagerBalance();
      lastState = {...base, amountMasked:true, amountDisplay:null, balanceUpdatedAt:null, lastError:null};
      return lastState;
    }
    if (hasBalanceHelper) {
      // A failed saved-profile check must never fall back to the live gateway or its credential.
      let visible = null;
      if (privacyLocked) revokeManagerBalance();
      else if (includeAmount || opts?.autoBalance === true) {
        const interval = BALANCE_INTERVALS[reason] ?? BALANCE_INTERVALS.auto;
        const generation = routeRestartCount;
        const pending = balanceRequest?.generation === generation;
        const elapsed = now() - lastAttempt;
        const cached = lastGeneration === generation && !pending && elapsed >= 0 && elapsed < interval;
        if (!cached && !pending) {
          lastGeneration = generation;
          lastAttempt = now();
        }
        // Reopening the same account reuses both the amount and its original
        // timestamp. A failed lookup also counts towards the request limit.
        // Other windows may read just the route or join this same probe.
        // Only a privacy/route transition makes the shared result obsolete.
        const epoch = balanceEpoch;
        visible = cached ? (typeof lastBalance?.identity === 'string' ? lastBalance.visible : null)
          : await queryManager(reason);
        if (epoch !== balanceEpoch || switching) return { stale: true, seq };
        base.privacyLocked = Boolean(isPrivacyHidden());
        if (base.privacyLocked) {
          revokeManagerBalance();
          visible = null;
        } else if (sender && visible) displayedAccounts.set(sender, lastBalance.identity);
      }
      lastState = {
        // A config notification may have arrived while the helper was running.
        ...base, ...currentRoute(),
        amountMasked: !visible, amountDisplay: visible?.amountDisplay ?? null,
        balanceUpdatedAt: visible?.balanceUpdatedAt ?? null, lastError: null,
      };
      if (rejected && lastState.activeSlot === 'provider') lastState.keyStatus = 'invalid';
      if (opts?.autoBalance === true && !base.privacyLocked) {
        return __ccaShared.balanceWithSchedule(lastState, now() - lastAttempt);
      }
      return lastState;
    }
    // The legacy path never reads the provider credential on Official OAuth.
    if (!base.hasBalanceEndpoint) {
      lastState = Object.assign({}, base, {
        keyStatus: route.keyStatus,
        amountMasked: true,
        amountDisplay: null,
        lastError: null,
      });
      return lastState;
    }

    try {
      const token = String(readSecret(activeRoute) || '').trim();
      if (!token || /[\r\n\0]/.test(token)) throw new Error('no_key');
      const data = await fetchJson(config.balanceEndpointUrl, token, reason);
      if (seq !== snapshotSeq) {
        return { stale: true, seq };
      }
      const account = data && data.currency === 'CNY' && data.scope === 'accountAvailable' &&
        Number.isFinite(data.balance) && data.balance >= 0 && data.balance !== Number(token) &&
        !data.error && data.success !== false && data.keyValid !== false;
      const keyValid = account || (data && data.keyValid === true);
      const keyInvalid = data && data.keyValid === false;
      let amountText = null;
      base.privacyLocked = privacyLocked || Boolean(isPrivacyHidden());
      if (includeAmount && keyValid && !base.privacyLocked) {
        if (account) amountText = '¥' + data.balance.toFixed(2);
        else if (!data.error && data.success !== false && typeof data.displayAmount === 'string' &&
          data.displayAmount.length <= 100 && data.displayAmount.trim() && !data.displayAmount.includes(token) &&
          !/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]|sk-|bearer\s|:\/\//i.test(data.displayAmount)) {
          amountText = data.displayAmount;
        }
      }
      lastState = Object.assign({}, base, {
        keyStatus: keyValid ? 'valid' : keyInvalid ? 'invalid' : 'unverified',
        amountMasked: !includeAmount || amountText === null,
        amountDisplay: amountText,
        lastError: keyInvalid ? 'invalid_key' : (includeAmount && !base.privacyLocked && !amountText ? 'query_failed' : null),
      });
      return lastState;
    } catch (err) {
      if (seq !== snapshotSeq) {
        return { stale: true, seq };
      }
      const reason = err && err.message;
      const invalid = reason === 'http_401' || reason === 'http_403';
      lastState = Object.assign({}, base, {
        keyStatus: reason === 'no_key' ? 'missing' : invalid ? 'invalid' : 'unverified',
        amountMasked: true,
        amountDisplay: null,
        lastError: reason === 'no_key' ? 'secret_unavailable' : invalid ? 'invalid_key' :
          reason === 'timeout' ? 'timeout' : 'query_failed',
      });
      return lastState;
    }
  }

  function startupTimedOut(error) {
    return /^Timeout: language server did not report its port within \d+s$/.test(error?.message);
  }

  async function switchRoute(targetSlot, onRestart) {
    if (!config.allowRouteSwitch) {
      return { ok: false, error: 'route_switch_disabled' };
    }
    if (switching) {
      return { ok: false, error: 'switch_in_progress' };
    }
    if (targetSlot !== 'provider' && targetSlot !== 'official') {
      return { ok: false, error: 'route_switch_failed' };
    }
    switching = { targetSlot, phase: targetSlot === 'provider' ? 'credential' : 'restart' };
    let undoGatewayChange;
    const previousRoute = activeRoute;
    const previousMeta = routeStateResult;
    try {
      // Re-read full route state from disk so cleared/deleted provider metadata is respected.
      const diskRoute = loadRouteStateWithMeta(config.routeStatePath).state;
      if (targetSlot === 'provider') {
        if (!hasConfiguredRoute(diskRoute,allowLocal)) return { ok: false, error: 'provider_not_configured' };
        const ref = diskRoute.secretRef;
        if (ref && typeof deps.readSecret === 'function') {
          const secret = readSecret(diskRoute);
          if (secret && !validSecret(secret)) return { ok: false, error: 'secret_unavailable' };
        } else if (ref) {
          // Recheck after yielding. A profile edit can race the native read.
          const checked = await checkGatewayCredential(diskRoute,config.balanceHelper,deps.readCredential);
          if (checked.error) return { ok: false, error: checked.error };
          const current = loadRouteStateWithMeta(config.routeStatePath);
          if (!current.fromDisk || JSON.stringify(current.state) !== JSON.stringify(diskRoute)) {
            return { ok: false, error: 'route_changed' };
          }
        }
      }
      if (typeof languageServer?.ccaRestartForRoute !== 'function') {
        return { ok: false, error: 'language_server_not_initialized' };
      }
      if (targetSlot === 'official') {
        undoGatewayChange = disableUserConfigGatewayIfEnabled(config.userConfigPath);
      }
      ++snapshotSeq; // Drop any in-flight balance reply for the previous route.
      revokeManagerBalance();
      activeRoute = { ...diskRoute, slot: targetSlot };
      routeStateResult = { state: activeRoute, fromDisk: true };
      // Wait for the host's own startup deadline; racing a second restart
      // against an unresolved first one could kill a healthy server.
      for (const phase of ['restart', 'retry']) {
        switching.phase = phase;
        // A closed/reloaded renderer cannot abort the switch.
        try { onRestart?.(targetSlot, phase); } catch {}
        try {
          await languageServer.ccaRestartForRoute();
          break;
        } catch (error) {
          if (phase === 'retry' || !startupTimedOut(error)) throw error;
          const current = loadRouteStateWithMeta(config.routeStatePath);
          if (!current.fromDisk || JSON.stringify(current.state) !== JSON.stringify(diskRoute)) throw error;
        }
      }
      routeRestartCount += 1;
      const current = loadRouteStateWithMeta(config.routeStatePath);
      const persisted = JSON.stringify(current.state) === JSON.stringify(diskRoute)
        && persistRouteState(config.routeStatePath, activeRoute);
      lastState = Object.assign({}, lastState, {
        activeSlot: targetSlot,
        wireProtocol: activeRoute.wireProtocol || null,
        providerLabel: activeRoute.providerLabel || null,
        keyStatus: targetSlot === 'official' ? 'official' : 'unverified',
        amountMasked: true,
        amountDisplay: null,
        routeRestartCount,
        lastError: null,
      });
      return { ok: true, activeSlot: targetSlot, routeRestartCount, persisted };
    } catch (err) {
      activeRoute = previousRoute;
      routeStateResult = previousMeta;
      if (undoGatewayChange) {
        try {
          if (!undoGatewayChange()) return { ok: false, error: 'gateway_restore_failed' };
        } catch {
          return { ok: false, error: 'gateway_restore_failed' };
        }
      }
      if (startupTimedOut(err)) return { ok: false, error: 'language_server_timeout' };
      return { ok: false, error: err?.message === 'language_server_not_initialized'
        ? 'language_server_not_initialized' : 'route_switch_failed' };
    } finally {
      switching = null;
      routeSummary = null;
      if (hasBalanceHelper) routes.notify();
    }
  }

  async function openLink(url) {
    if (!electron || !electron.shell || typeof electron.shell.openExternal !== 'function') {
      return { ok: false, error: 'shell_unavailable' };
    }
    try {
      await electron.shell.openExternal(url);
      return { ok: true };
    } catch {
      return { ok: false, error: 'action_failed' };
    }
  }

  async function openAction(actionId) {
    const id = typeof actionId === 'string' ? actionId.trim() : '';
    const matched = safeActions.find((item) => item.id === id);
    if (!matched) {
      return { ok: false, error: 'unknown_action' };
    }
    return openLink(matched.url);
  }

  async function changeModel(evt,input) {
    const {cascadeId:id,model,revision}=input;
    if (switching || !isTrustedPortalEvent(evt) || typeof id!=='string' || !/^[a-zA-Z0-9_-]{1,128}$/.test(id) ||
        typeof languageServer?.ccaRestartForRoute!=='function') return {error:'当前无法切换。'};
    const route=activeRoute;
    let original=installedModel;
    const scope=managedRoute(route);
    if (!original || !scope) return {error:'请先重启并确认网关配置。'};
    switching={targetSlot:'provider',phase:'restart'};
    const sender=evt.sender;
    let attempted=false,restarted=false,hub,stamp,page,checkpoint;
    const sameScope=()=>activeRoute===route && managedRoute(route)?.token===scope.token &&
      JSON.stringify(loadRouteStateWithMeta(config.routeStatePath).state)===JSON.stringify(route);
    async function reopen(row) {
      requestedModel=row;
      installedModel=undefined;
      await languageServer.ccaRestartForRoute();
      restarted=true;
      ++routeRestartCount;
      if (!sameScope() || installedModel?.key!==row.key || installedModel?.id!==row.id) throw Error('credential');
      await hub.call('LoadTrajectory',{cascadeId:id});
      // onPortChanged starts navigation but does not await the Hub. Let its
      // new document settle before reading the restored history and model list.
      const view=await hub.view(sender,id,page,row.id);
      if (!view?.page || view.page===page || view.model!==row.id) throw Error('view');
      page=view.page;
      if (!await unchangedTrajectory(hub,id,stamp)) throw Error('trajectory');
      const {clientModelConfigs,defaultOverrideModelConfig} = await hub.call('GetCascadeModelConfigData',{});
      const mapped=clientModelConfigs?.filter(m=>!m.disabled && (m.modelId??m.label)===row.id);
      if (mapped?.length!==1 || !mapped[0].modelOrAlias ||
          (defaultOverrideModelConfig?.modelOrAlias && JSON.stringify(mapped[0].modelOrAlias)!==
          JSON.stringify(defaultOverrideModelConfig.modelOrAlias))) throw Error('model');
      if (await checkTargetWindow(hub,id,row,stamp)!==checkpoint || !await unchangedTrajectory(hub,id,stamp) ||
          !sameScope() || installedModel?.key!==row.key || installedModel?.id!==row.id ||
          !hub.singleWindow()) throw Error('trajectory');
    }
    try {
      hub=deps.hub || localHub(electron.ipcMain);
      if (!hub.onlyWindow(evt)) return {error:'请只保留一个本机窗口。'};
      const catalog=await router.active(scope);
      const target=catalog?.routes.get(model);
      if (!target || catalog.revision!==revision ||
          catalog.routes.get(original.id)?.key!==original.key) return {error:'分组已变化，请重启后再试。'};
      if (target.key===original.key) return {error:'同组模型请使用原生菜单切换。'};
      stamp=await idleTrajectory(hub,id);
      checkpoint=await checkTargetWindow(hub,id,target,stamp);
      const view=await hub.view(sender,id);
      page=view?.page;
      original=catalogs.get(route).rows.find(row=>row.id===view?.model && row.key===installedModel?.key);
      if (!original || !page) throw Error('unknownModel');
      if (!await unchangedTrajectory(hub,id,stamp) || !hub.onlyWindow(evt) || !isTrustedPortalEvent(evt) || !sameScope())
        return {error:'会话或配置已变化，请重试。'};
      attempted=true;
      await reopen(target);
      const saved=await router.groups({op:'select',model,revision},()=>sameScope()?scope:null,true);
      if (!saved?.changed) throw Error('changed');
      catalogs.get(route).revision=saved.revision;
      saved.activeGroup=target.index;
      modelNotice='已切换模型并恢复原会话。';
      return {...saved,switched:true};
    } catch (err) {
      if (!attempted && err.message==='oversize') return {error:await contextLimitHint(hub,id)};
      if (!attempted) return {error:err.message==='size'?'无法确认上下文用量，未切换。':
        err.message==='stale'?'已压缩，等待原生用量更新。':
        err.message==='compression'?'压缩未成功，已保留原模型。':
        err.message==='unknownModel'?'无法确认原会话模型，未切换。':'请确认所有会话空闲后重试。'};
      modelNotice='未确认恢复结果，请检查原会话。';
      try {
        // A reloaded Hub can already accept work. Never interrupt a new
        // task to roll back a model or a preference write.
        if (restarted) {
          const current=await hub.view(sender,id);
          if (!current?.page || !current.model) throw Error('busy');
          page=current.page;
          await idleTrajectory(hub,id);
        }
        if (err.message!=='busy' && sameScope() && hub.singleWindow()) {
          await reopen(original);
          modelNotice='切换失败，已恢复原模型和会话。';
        }
      } catch { /* Never submit a prompt to verify a recovery. */ }
      return {error:modelNotice};
    } finally {
      requestedModel=undefined;
      switching=null;
      routeSummary=null;
      if (attempted) routes.notify();
    }
  }

  function install() {
    globalThis.__ccaAgPortalPrepareModels = prepareModels;
    globalThis.__ccaAgPortalApplyLsEnv = applyLsEnv;
    if (electron && electron.ipcMain && typeof electron.ipcMain.handle === 'function') {
      if (modelOrigin && config.allowRouteSwitch) __ccaShared.registerIpc(electron.ipcMain,'cca:ag-portal:groups', async (evt,input) => {
        if (input?.op==='switch') return changeModel(evt,input);
        const route = activeRoute;
        const result=await router.groups(input, () => {
          if (route===activeRoute && !switching && isTrustedPortalEvent(evt)) return managedRoute(route);
        });
        if (result?.revision===catalogs.get(route)?.revision && installedModel && languageServer?.ccaRestartForRoute)
          result.activeGroup=installedModel.index;
        return result;
      });
      __ccaShared.registerIpc(electron.ipcMain,'cca:ag-portal:snapshot', async (evt, opts) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        if (hasBalanceHelper && !routes.subscribe(evt)) routeSummary = null;
        const snap = await querySnapshot(opts, evt.sender);
        if (modelNotice && !snap?.stale && snap && isTrustedPortalEvent(evt)) {
          snap.modelNotice=modelNotice;
          modelNotice=null;
        }
        return isTrustedPortalEvent(evt) ? snap : { ok: false, error: 'untrusted_sender' };
      });
      __ccaShared.registerIpc(electron.ipcMain,'cca:ag-portal:can-display', (evt, generation) => {
        if (!isTrustedPortalEvent(evt) || switching || routeRestartCount !== generation) return false;
        if (isPrivacyHidden()) {
          revokeManagerBalance();
          return false;
        }
        return hasBalanceHelper ? Boolean(lastBalance && displayedAccounts.get(evt.sender) === lastBalance.identity)
          : activeRoute.slot === 'provider';
      });
      __ccaShared.registerIpc(electron.ipcMain,'cca:ag-portal:edit-key', (evt, mode, input) => {
        if (!isTrustedPortalEvent(evt)) return 'unavailable';
        if (mode !== 'status' && activeRoute.slot !== (mode === 'replace' ? 'provider' : 'official')) return 'changed';
        if (!hasBalanceHelper || !config.allowRouteSwitch || switching) return 'unavailable';
        const slot = activeRoute.slot;
        return editKey(mode, () => isTrustedPortalEvent(evt) && !switching && activeRoute.slot === slot, async result => {
          revokeManagerBalance();
          verification.reset();
          lastAttempt = -Infinity;
          routeSummary = null;
          if (mode === 'replace' && result === 'replaced' && !(await switchRoute('provider')).ok) return 'reload';
          routes.notify();
          return result;
        }, evt.sender, input);
      });
      __ccaShared.registerIpc(electron.ipcMain,'cca:ag-portal:switch-route', (evt, slot) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        return switchRoute(slot, (target, phase) => {
          if (isTrustedPortalEvent(evt)) evt.senderFrame.send('cca:ag-portal:restarting', target, phase);
        });
      });
      __ccaShared.registerIpc(electron.ipcMain,'cca:ag-portal:open-action', (evt, actionId) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        return openAction(actionId);
      });
      __ccaShared.registerIpc(electron.ipcMain,'cca:ag-portal:open-website', async (evt) => {
        if (!isTrustedPortalEvent(evt)) return { ok: false, error: 'untrusted_sender' };
        if (websiteUrl) return openLink(websiteUrl);
        return { ok: false };
      });
    }
  }

  return {
    prepareModels,
    applyLsEnv,
    querySnapshot,
    switchRoute,
    openAction,
    install,
    getState: () => Object.assign({}, lastState),
  };
}

function validSecret(value) {
  return typeof value === 'string' && value.trim() && !/[\r\n\0]/.test(value) ? value.trim() : '';
}

// Only the pinned native plugin can authorize the exact generation, target
// and protocol. Never accept a reference from renderer IPC or cache a key.
const readers = new Map();
function credentialReader(helper) {
  if (process.platform !== 'win32' || !validBalanceHelper(helper)) throw Error('helper');
  const [file,digest] = helper;
  if (readers.has(file)) return readers.get(file);
  const stat = fs.lstatSync(file);
  if (!stat.isFile() || require('node:crypto').createHash('sha256').update(fs.readFileSync(file)).digest('hex')!==digest)
    throw Error('helper');
  const read = require(file).readCredential;
  if (typeof read !== 'function') throw Error('helper');
  readers.set(file,read);
  return read;
}

function checkGatewayCredential(route,helper,reader) {
  const {secretRef,generation,gatewayUrl,wireProtocol} = route;
  if (!generation || !secretRef) return {error:'secret_missing'};
  try {
    const value = (reader || credentialReader(helper))(JSON.stringify({secretRef,generation,gatewayUrl,wireProtocol}));
    if (!value) return {error:'secret_missing'};
    const key = validSecret(value);
    return key ? {value:key} : {error:'secret_read_failed'};
  } catch (err) {
    if (err.code === 'ETIMEDOUT') return {error:'secret_timeout'};
    return {error:err.code === 'INVALID_TARGET' ? 'provider_not_configured' : 'secret_read_failed'};
  }
}

function defaultReadSecret(route, helper, reader) {
  return checkGatewayCredential(route,helper,reader).value || '';
}

function readPrivacyModeHidden(routeStatePath, explicitPrivacyPath) {
  const pref = explicitPrivacyPath || (routeStatePath ? path.join(path.dirname(routeStatePath), PRIVACY_STATE.modeFile) : '');
  if (!pref) return true;
  try {
    // PrivacyMode::set leaves the guard non-empty until persistence succeeds.
    const guard = fs.lstatSync(path.join(path.dirname(pref), PRIVACY_STATE.guardFile));
    const settings = fs.lstatSync(pref);
    return !guard.isFile() || guard.size !== 0 || !settings.isFile() || settings.size > PRIVACY_STATE.maxBytes ||
      isPrivacyPreferenceHidden(fs.readFileSync(pref, 'utf8'));
  } catch {
    return true;
  }
}

function loadRouteStateWithMeta(filePath, startup) {
  const fallback = {
    slot: 'official',
    gatewayUrl: '',
    wireProtocol: 'openai',
    providerLabel: '',
    secretRef: '',
    models: [],
    tierPro: '',
    tierFlash: '',
    tierFlashLite: '',
  };
  if (!filePath) return { state: fallback, fromDisk: false };
  try {
    const st = fs.lstatSync(filePath);
    if (st.isSymbolicLink() || !st.isFile() || st.size > 65536) return { state: fallback, fromDisk: false, unreadable: true };
    // The language server loads its configuration before the first window
    // subscribes. Reuse that read only if the file is still the same.
    const revision = [st.ino, st.size, st.mtimeMs, st.ctimeMs].join('|');
    if (startup?.revision === revision) return startup;
    const raw = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    if (!raw || !['official', 'provider'].includes(raw.slot) ||
        (raw.generation && !['openai','genai'].includes(raw.wireProtocol))) {
      return { state: fallback, fromDisk: false, unreadable: true };
    }
    return {
      fromDisk: true,
      revision,
      state: Object.assign({}, fallback, {
        slot: raw.slot === 'provider' ? 'provider' : 'official',
        gatewayUrl: typeof raw.gatewayUrl === 'string' ? raw.gatewayUrl : '',
        wireProtocol: raw.wireProtocol === 'genai' ? 'genai' : 'openai',
        providerLabel: typeof raw.providerLabel === 'string' ? raw.providerLabel : '',
        secretRef: typeof raw.secretRef === 'string' ? raw.secretRef : '',
        ...(typeof raw.generation === 'string' && {generation:raw.generation}),
        models: Array.isArray(raw.models) ? raw.models.filter((m) => typeof m === 'string') : [],
        tierPro: typeof raw.tierPro === 'string' ? raw.tierPro : '',
        tierFlash: typeof raw.tierFlash === 'string' ? raw.tierFlash : '',
        tierFlashLite: typeof raw.tierFlashLite === 'string' ? raw.tierFlashLite : '',
      }),
    };
  } catch (err) {
    return { state: fallback, fromDisk: false, unreadable: err?.code !== "ENOENT" };
  }
}

function persistRouteState(filePath, state) {
  if (!filePath) return false;
  try {
    const dir = path.dirname(filePath);
    fs.mkdirSync(dir, { recursive: true });
    if (fs.lstatSync(dir).isSymbolicLink()) return false;
    try {
      if (fs.lstatSync(filePath).isSymbolicLink()) return false;
    } catch (err) {
      if (!err || err.code !== 'ENOENT') return false;
    }
    replaceConfigFile(filePath, JSON.stringify(state, null, 2) + '\n');
    return true;
  } catch {
    // Non-fatal: route remains active in memory for current session.
    return false;
  }
}

function pinnedLookup(hostname, opts, cb) {
  dns.lookup(hostname, { all: true }, (err, addresses) => {
    if (err || !Array.isArray(addresses) || addresses.length === 0) {
      cb(err || new Error('dns_failed'));
      return;
    }
    // Only this origin-checked legacy gateway request opts into paired TUN
    // answers. Never return the benchmark AAAA to the HTTPS socket.
    addresses = __ccaShared.gatewayAnswers(addresses, net.isIP);
    if (addresses.some((a) => !a || typeof a.address !== 'string' || net.isIP(a.address) !== a.family ||
        (!isPublicIp(a.address) && !(a.family === 4 && isTunFakeIpV4(a.address))))) {
      cb(new Error('non_public_ip_blocked'));
      return;
    }
    if (opts?.family) addresses = addresses.filter(a => a.family === opts.family);
    if (!addresses.length) return cb(new Error('dns_failed'));
    if (opts && opts.all) {
      cb(null, addresses);
    } else {
      cb(null, addresses[0].address, addresses[0].family);
    }
  });
}

function defaultFetchJson(url,bearerToken,reason) {
  const headers={Accept:'application/json',...__ccaShared.balanceHeaders('antigravity',reason)};
  if (bearerToken) headers.Authorization='Bearer '+bearerToken;
  return __ccaShared.pinnedJsonRequest(require,url,{
    headers,signal:AbortSignal.timeout(6000),legacyBalance:true,lookup:pinnedLookup,
  });
}

function install(context) {
  let electron = null;
  try { electron = require('electron'); } catch {}
  const runtime = createRuntime({
    electron,
    languageServer: context && context.languageServer,
    config: context && context.config,
  });
  runtime.install();
  return runtime;
}

module.exports = {
  GATEWAY_ENV_KEYS,
  createRuntime,
  defaultReadSecret,
  install,
  isPublicIp,
  isSafeHttpsUrl,
  isTrustedLoopbackHubUrl,
  isTrustedPortalEvent,
};
