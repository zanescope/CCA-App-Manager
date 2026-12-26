"use strict";

// Windows managed profiles only. This bridge lives in the main process.
// The native picker owns the selected model, transcript, compaction and retries.
const __ccaCreateClaudeModels = ({root,profile,matchesPrimary,storage,request,modelEndpoint,validationProtocol,brandName,schema}) => {
  const {createModelRouter,validModelKey:valid,modelOrigin,isManagedBase} = __CCA_PORTAL_MAIN_HELPERS__;
  const origin = modelOrigin(modelEndpoint);
  const pinned = url => isManagedBase(url,origin);
  const family = id => typeof id === "string" && id.length <= 120 &&
    /^(gpt|gemini|claude)-(?:[a-z0-9]+[.-])*[a-z0-9]+$/i.exec(id)?.[1].toLowerCase();
  const bare = id => typeof id === "string" ? id.replace(/\[1m\]$/i, "") : "";
  const label = id => id.split("-").map(s => s === "gpt" ? "GPT" : s[0].toUpperCase()+s.slice(1)).join(" ");
  const router = createModelRouter(require,"claude",{app:{getPath:root},safeStorage:storage},request,
    {url:modelEndpoint,validationProtocol},brandName);
  const scope = token => ({token,baseUrl:origin,protocol:"messages"});
  let active, loading, generation=0;
  function schemaBase() {
    // Only consider explicit choices declared for behavesAs in the native
    // schema. A model advertised by a gateway may not be accepted by Desktop.
    if (typeof schema !== "string") return;
    const names=[];
    for (const [,list] of schema.matchAll(/\bbehavesAs["']?\s*:\s*(?:[\w$.]+\.enum\(\s*|\{\s*["']?enum["']?\s*:\s*)\[([^\]]{1,4096})\]/g)) {
      for (const [,name] of list.matchAll(/["'](claude-(?:sonnet|opus|haiku|fable)-\d+(?:[.-]\d+)?)["']/g)) names.push(name);
    }
    const version = id => id.match(/\d+/g).map(Number);
    return names.sort((a,b)=>{
      const [major,minor=0]=version(a), [other,patch=0]=version(b);
      return other-major || patch-minor || Number(b.includes("-sonnet-"))-Number(a.includes("-sonnet-"));
    })[0];
  }
  const base = schemaBase();
  function capabilities(row) {
    const name = row.id, kind = family(name);
    // Keep Desktop-specific defaults out of the shared catalog. A declared
    // smaller limit must take precedence, including windows below 64K.
    const limit = row.context ?? (/^gemini-[4-9]/.test(name) ? 1048576 :
      /^gpt-[6-9](?:\.\d+)?-astra/.test(name) ? 1050000 : undefined);
    const model = {name};
    if (kind !== "claude") {
      model.labelOverride = label(name);
      if (base) model.behavesAs = base;
      const max = ["max","xhigh","high","medium","low"].find(x => row.efforts.includes(x));
      if (max) model.maxEffort = max;
      else if (!row.efforts.length && row.thinking!==false) model.maxEffort = kind === "gemini" ? "high" : "max";
    }
    if (limit && kind === "claude") model.supports1m = limit >= 1000000;
    return {model, limit, key:row.key};
  }
  async function groups(input, trusted) {
    const primary = active?.primary;
    if (!primary) return;
    return router.groups(input,async()=> {
      if (trusted() && active?.primary===primary && await matchesPrimary(primary)) return scope(primary);
    });
  }
  async function load(creds) {
    const primary = creds.apiKey;
    if (!await matchesPrimary(primary)) return;
    const {routes,complete} = await router.active(scope(primary));
    for (const [id,row] of routes) routes.set(id,capabilities(row));
    if (!await matchesPrimary(primary)) return;
    const preferred = creds.models || [];
    const models = [], added = new Set();
    for (const entry of preferred) {
      const match = routes.get(entry.name);
      if (match) { models.push({...match.model,...entry}); added.add(entry.name); }
      else if (!routes.size) models.push(entry);
    }
    for (const {model} of routes.values()) if (!added.has(model.name)) models.push(model);
    return {primary,routes,models,complete,original:creds.models};
  }
  async function discover(creds) {
    if (creds?.provider !== "gateway" || !pinned(creds.baseUrl) || !valid(creds.apiKey) || !profile()) {
      generation++;
      loading = active = undefined;
      return;
    }
    try {
      if (!await matchesPrimary(creds.apiKey)) return;
      if (active?.primary !== creds.apiKey) active = undefined;
      if (!active?.complete) {
        if (loading?.primary !== creds.apiKey) {
          const id=++generation;
          const snapshot = {...creds, models:active?.original ?? creds.models};
          loading={id,primary:creds.apiKey,promise:load(snapshot).finally(()=>{
            if (id===generation) loading=undefined;
          })};
        }
        const {id,promise}=loading;
        const result=await promise;
        if (id!==generation || result?.primary!==creds.apiKey) return;
        active=result;
      }
      if (active?.primary === creds.apiKey && active.models.length) creds.models = active.models;
    } catch { /* preserve native discovery on failure */ }
  }
  function allows(id) {
    if (!family(id) || family(id) === "claude") return false;
    return active?.routes.has(id) || !!profile()?.inferenceModels?.some(m=>m?.name===id);
  }
  // Auto's safety classifier may not be available on an OpenAI-only key.
  // Use Desktop's manual approval path for its implicit default only. Never
  // replace an explicit selection, a policy setting or a resumed session.
  function manualDefault(start) {
    if (!active || start.permissionModeSource !== "auto_default" ||
        start.permissionModeFromSettings || start.permissionModeFromParent) return false;
    const id = bare(start.model || active.models[0]?.name);
    return active.routes.has(id) && family(id) === "gpt";
  }
  function options(r) {
    if (!active || !pinned(r.env?.ANTHROPIC_BASE_URL)) return r;
    const env = {...r.env};
    const fields = ["ANTHROPIC_AUTH_TOKEN","ANTHROPIC_API_KEY"].filter(field=>env[field]);
    if (!fields.length || !fields.every(field=>env[field] === active.primary)) return r;
    const id = bare(r.model);
    const route = active.routes.get(id);
    if (!route) {
      // A resumed conversation can reference a group missing from the menu.
      if (!active.complete && family(id))
        throw Error("分组模型列表不完整，请重启后重试。");
      return r;
    }
    for (const field of fields) env[field] = route.key;
    // Let the SDK deliver the child result directly. The separate handback
    // can leave the GPT parent waiting after the child has already finished.
    if (family(route.model.name) === "gpt") env.CLAUDE_CODE_DISABLE_SUBAGENT_HANDBACK ??= "1";
    if (typeof env.ANTHROPIC_CUSTOM_HEADERS === "string") {
      env.ANTHROPIC_CUSTOM_HEADERS = env.ANTHROPIC_CUSTOM_HEADERS.replace(
        /^([ \t]*(?:authorization:[ \t]*bearer[ \t]+|x-api-key:[ \t]*))([^\s]+)([ \t]*)$/gim,
        (line,prefix,value,spaces)=>value===active.primary ? prefix+route.key+spaces : line);
    }
    if (route.limit) {
      const userLimit = Number(env.CLAUDE_CODE_MAX_CONTEXT_TOKENS);
      env.CLAUDE_CODE_MAX_CONTEXT_TOKENS = String(userLimit>0 ? Math.min(userLimit,route.limit) : route.limit);
    }
    return {...r,env};
  }
  async function switching(deps,id,s,to) {
    if (!active || s.model === to || !s.query) return;
    const a = active.routes.get(bare(s.model)), b = active.routes.get(bare(to));
    const usesHandbackOverride = route => family(route?.model.name) === "gpt";
    if ((a?.key ?? active.primary) === (b?.key ?? active.primary) && a?.limit === b?.limit &&
        usesHandbackOverride(a) === usesHandbackOverride(b)) return;
    if (s.isRunning || s.modelInFlight || s.startLock || s.sendMutex?.pending) throw Error("请等当前回复结束后再切换模型。");
    await deps.ccaPause(id);
    if (s.query) throw Error("当前会话仍在运行。");
  }
  function settings(config, target) {
    if (!active || !target.managesProviderRouting || !active.models.length ||
        config.models?.list !== active.original) return config;
    return {...config,models:{...config.models,list:active.models}};
  }
  // Change the display catalog only. Preserve the configured default, model IDs,
  // native restrictions, effort controls and the order used to select a key.
  function picker(rows) {
    if (!active || !Array.isArray(rows) || !rows.some(row => active.routes.has(bare(row.id)))) return rows;
    const families = ["fable","opus","sonnet","haiku"];
    const classify = row => {
      const id = bare(row.id).toLowerCase();
      const match = /^claude-(fable|opus|sonnet|haiku)-(\d+(?:[.-]\d+)*)(.*)$/.exec(id);
      const rank = match ? families.indexOf(match[1]) : id.startsWith("gpt-") ? 5 : id.startsWith("gemini-") ? 6 : 4;
      const version = (match?.[2] || id.match(/\d+(?:\.\d+)*/)?.[0] || "0").split(/[.-]/).map(Number);
      // A release date on a snapshot is not a minor version.
      const date = version.length > 1 && version.at(-1) >= 20000101 ? version.pop() : 0;
      return {row,rank,version,date,variant:bare(row.id)!==row.id || !!match?.[3]};
    };
    const sorted = rows.map(classify).sort((a,b)=>{
      if (a.rank !== b.rank) return a.rank-b.rank;
      for (let i=0; i<Math.max(a.version.length,b.version.length); i++) {
        const delta = (b.version[i]??0)-(a.version[i]??0);
        if (delta) return delta;
      }
      return Number(a.variant)-Number(b.variant) || Number(!!a.date)-Number(!!b.date) || b.date-a.date;
    });
    const main = [], more = [], seen = new Set();
    for (const {row,rank} of sorted) {
      if (rank < families.length && !seen.has(rank) && !row.disabled && row.section !== "deprecated") {
        seen.add(rank);
        main.push({...row,section:"main"});
      } else more.push(row.section === "deprecated" ? row : {...row,section:"overflow"});
    }
    return main.concat(more);
  }
  // Desktop probes with the primary credential, preferring Haiku if present.
  // Do not let a model discovered on another key become its health check.
  function probeModels(models) {
    if (!active || models !== active.models) return models;
    return models.filter(m => active.routes.get(m.name)?.key === active.primary);
  }
  // Code normally expands the overflow for catalogs of 26+ rows and promotes
  // the current model. Keep the native submenu, including search and keyboard
  // navigation. Only adapt the known bundled 3P picker, never remote content.
  function pickerAsset(name, bytes) {
    if (!/^\/assets\/v1\/c41507aab-[\w-]+\.js$/.test(name) || !profile()) return bytes;
    const source = bytes.toString("utf8");
    const count = 'se?.models.filter(e=>e.section==="main"||e.section==="overflow"&&!Z)';
    const current = 'a.section==="overflow"&&i.id===ye&&!e?.unsupported';
    if (source.split(count).length!==2 || source.split(current).length!==2) return bytes;
    return Buffer.from(source.replace(count,'se?.models.filter(e=>e.section==="main")')
      .replace(current,current+'&&!se.models.some(row=>row.section==="main")'));
  }
  return {discover,allows,options,switching,groups,settings,picker,probeModels,pickerAsset,manualDefault};
};

