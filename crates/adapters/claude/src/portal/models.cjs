"use strict";

// Windows managed profiles only. This bridge lives in the main process.
// The native picker owns the selected model, transcript, compaction and retries.
const __ccaCreateClaudeModels = ({root,profile,matchesPrimary,storage,request,modelEndpoint,validationProtocol,brandName,schema}) => {
  const {createModelRouter,validModelKey:valid,modelOrigin,isManagedBase,modelWindow} = __CCA_PORTAL_MAIN_HELPERS__;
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
  // A refreshed directory is not evidence of what a live SDK process received.
  // Associate the exact objects we issue with their launch settings. Do not add
  // private metadata to SDK arguments or retain a retired credential here.
  const issued = new WeakMap();
  const published = new WeakMap();
  const keyId = key => require("node:crypto").createHash("sha256").update(key).digest("hex");
  const usesHandbackOverride = route => route?.kind === "gpt";
  // Keep the schema as data. Mask comments, template literals and quoted
  // descriptions so example code inside them cannot declare capabilities.
  if (typeof schema === "string") {
    schema=schema.replace(/\/\*[\s\S]*?\*\/|\/\/[^\r\n]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\x60(?:\\.|[^\x60\\])*\x60/g,
      token => token.startsWith("/") ? " " : /^["'][\w.-]*["']$/.test(token) ? token : '""');
  }
  function schemaBase() {
    if (typeof schema !== "string" || [...schema.matchAll(/\bbehavesAs["']?\s*:/g)].length!==1) return;
    const model = /^claude-(?:sonnet|opus|haiku|fable)-\d+(?:[.-]\d+)?$/;
    const field=schema.match(/\bbehavesAs["']?\s*:\s*[\w$]+\(\s*[\w$]+\(\)\.trim\(\)[^{}]{0,240},\s*\{label:[\w$]+\(\{[^{}]{0,180}\}\),mono:!0,placeholder:[\w$]+\(\{defaultMessage:["']([^"']{1,100})["']/);
    if (field) return model.test(field[1]) ? field[1] : undefined;
    const declaration=schema.match(/\bbehavesAs["']?\s*:\s*(?:[\w$.]+\.enum\(\s*|\{\s*["']?enum["']?\s*:\s*)(\[[^\]]{1,4096}\]|[\w$]+)\s*(?=[,)}])/);
    if (!declaration) return;
    let values=declaration[1];
    if (!values.startsWith("[")) {
      const refs=[...schema.matchAll(/\bconst\s+([\w$]+)\s*=\s*(\[[^\]]{1,4096}\])\s*(?=[;,])/g)]
        .filter(match=>match[1]===values);
      if (refs.length!==1) return;
      values=refs[0][2];
    }
    const names=[];
    for (const value of values.slice(1,-1).replace(/,\s*$/,"").split(",")) {
      const literal=value.trim().match(/^(["'])([\w.-]+)\1$/);
      if (!literal) return;
      if (model.test(literal[2])) names.push(literal[2]);
    }
    if (!names.length) return;
    const version = id => id.match(/\d+/g).map(Number);
    return names.sort((a,b)=>{
      const [major,minor=0]=version(a), [other,patch=0]=version(b);
      return other-major || patch-minor || Number(b.includes("-sonnet-"))-Number(a.includes("-sonnet-"));
    })[0];
  }
  const base = schemaBase();
  const levels = ["low","medium","high","xhigh","max"];
  // Read the enum referenced by maxEffort, never an unrelated list in the
  // bundle. No eval, no version cutoffs and no extrapolation across gaps.
  function effortLevels() {
    if (!base) return [];
    const refs = [...schema.matchAll(/\bmaxEffort:[\w$]+\([\w$]+\(([\w$]+)\)\.optional\(\)\.catch\("low"\)/g)];
    const inline = [...schema.matchAll(/\bmaxEffort["']?\s*:\s*(?:[\w$.]+\.enum\(\s*|\{\s*["']?enum["']?\s*:\s*)\[([^\]]{1,256})\]/g)];
    if (refs.length+inline.length!==1) return [];
    let values=inline[0]?.[1];
    if (refs.length) {
      for (const [,name,list] of schema.matchAll(/(?:^|[^\w$.])([\w$]+)\s*=\s*\[([^\]]{1,256})\]/g)) {
        if (name!==refs[0][1]) continue;
        if (values!==undefined) return [];
        values=list;
      }
    }
    if (!values) return [];
    const items=values.split(",").map(s=>/^["']([a-z0-9_-]+)["']$/.exec(s.trim())?.[1]);
    return items.every((s,i)=>s && (i>=levels.length || s===levels[i])) ? items.slice(0,levels.length) : [];
  }
  const supported=effortLevels();
  const hasLabel=typeof schema==="string" && /\blabelOverride:[\w$]+\([\w$]+\(\)\.trim\(\)/.test(schema);
  const has1m=typeof schema==="string" && /\bsupports1m:[\w$]+\([\w$]+\(\)\.optional\(\)\.catch\(void 0\)/.test(schema);
  function nativeEffort(row, kind) {
    if (row.thinking===false || !supported.length) return;
    // Desktop synthesizes a continuous menu up to maxEffort. Do not fill
    // gaps, including when a group explicitly advertises no thinking levels.
    if (row.declaredEfforts || row.efforts.length) {
      const gap = supported.findIndex(level=>!row.efforts.includes(level));
      return gap<0 ? supported.at(-1) : supported[gap-1];
    }
    if (kind==="gemini") return supported[Math.min(supported.length-1,/^gemini-4-(hydrogen|helium|neon)$/.test(row.id) ? 3 : 2)];
    if (/^gpt-[5-9](?:[.-]|$)/.test(row.id)) return supported.at(-1);
  }
  function capabilities(row) {
    const name = row.id, kind = family(name);
    // Keep Desktop-specific defaults out of the shared catalog. A declared
    // smaller limit must take precedence, including windows below 64K.
    const limit = row.context ?? (/^gemini-[4-9]/.test(name) ? 1048576 :
      /^gpt-[6-9](?:\.\d+)?-astra/.test(name) ? 1050000 : undefined);
    const model = {name};
    if (kind !== "claude") {
      if (hasLabel) model.labelOverride = label(name);
      const max = nativeEffort(row,kind);
      if (max) {
        model.behavesAs = base;
        model.maxEffort = max;
      }
    }
    if (has1m && limit && kind === "claude") model.supports1m = limit >= 1000000;
    const limitedEffort = kind !== "claude" && (row.thinking===false || row.declaredEfforts || row.efforts.length>0);
    return {model, kind, limit, key:row.key, limitedEffort};
  }
  async function groups(input, trusted) {
    const primary = active?.primary;
    if (!primary) return;
    return router.groups(input,async()=> {
      if (trusted() && active?.primary===primary && await matchesPrimary(primary)) return scope(primary);
    });
  }
  async function load(primary) {
    if (!await matchesPrimary(primary)) return;
    const {routes,complete,groups} = await router.active(scope(primary));
    for (const [id,row] of routes) routes.set(id,capabilities(row));
    if (!await matchesPrimary(primary)) return;
    return {primary,routes,complete,grouped:groups.length>1};
  }
  const removed = Symbol("deleted native model field");
  // Only remember fields Desktop actually edited. An unchanged maxEffort or
  // supports1m in the display is still owned by the next catalog response.
  function reconcile(prior, observed) {
    const changes = new Map(prior.changes);
    const shown = new Map(prior.display.map(row=>[row.name,row]));
    const equal = require("node:util").isDeepStrictEqual;
    for (const row of observed) {
      const before = shown.get(row.name);
      if (!before) { changes.delete(row.name); continue; }
      const fields = new Map(changes.get(row.name));
      for (const field of new Set([...Object.keys(before),...Object.keys(row)])) {
        if (!Object.hasOwn(row,field)) fields.set(field,removed);
        else if (!Object.hasOwn(before,field) || !equal(row[field],before[field])) fields.set(field,row[field]);
      }
      if (fields.size) changes.set(row.name,fields);
    }
    // A label change is not a new default. Use the displayed order only
    // when the host explicitly edited the list itself.
    let original = prior.original;
    if (observed.length!==prior.display.length ||
        observed.some((row,index)=>row.name!==prior.display[index].name)) {
      const prefs = new Map((original || []).map(row=>[row.name,row]));
      original = observed.map(row=>shown.has(row.name) ? prefs.get(row.name) || {name:row.name} : row);
    }
    return {original,changes};
  }
  function project({routes,grouped}, preferred, changes) {
    const models = [], added = new Set();
    for (const entry of preferred || []) {
      const match = routes.get(entry.name);
      if (match) { models.push({...match.model,...entry}); added.add(entry.name); }
      else if (!routes.size && !grouped) models.push(entry);
    }
    for (const {model} of routes.values()) if (!added.has(model.name)) models.push(model);
    // Each caller owns its display and any nested preference values. Do
    // not expose mutable rows from the shared in-flight discovery result.
    return structuredClone(models.map(model=>{
      const row={...model};
      for (const [field,value] of changes?.get(row.name) || []) {
        if (value===removed) delete row[field];
        else Object.defineProperty(row,field,{value,enumerable:true,writable:true,configurable:true});
      }
      const route = routes.get(row.name);
      if (route?.model.supports1m===false && row.supports1m) row.supports1m=false;
      if (route?.limitedEffort && row.maxEffort!=null) {
        const cap=route.model.maxEffort;
        if (!cap) delete row.maxEffort;
        else if (!levels.includes(row.maxEffort) || levels.indexOf(row.maxEffort)>levels.indexOf(cap)) row.maxEffort=cap;
      }
      return row;
    }));
  }
  async function discover(creds) {
    if (creds?.provider !== "gateway" || !pinned(creds.baseUrl) || !valid(creds.apiKey) || !profile()) {
      generation++;
      loading = active = undefined;
      return;
    }
    // A different host may store a model map or alias objects here. Never
    // overwrite a shape we cannot restore, or keep the previous route alive.
    if (creds.models != null && (!Array.isArray(creds.models) ||
        creds.models.some(entry=>typeof entry?.name!=="string" || !entry.name.trim()))) {
      generation++;
      loading = active = undefined;
      return;
    }
    try {
      const before=generation;
      const primary=creds.apiKey;
      const supplied=creds.models, baseUrl=creds.baseUrl;
      const observed=Array.isArray(supplied) ? structuredClone(supplied) : supplied;
      const prior=published.get(supplied);
      const reuse=prior && prior.owner===active?.owner;
      const {original,changes}=!reuse ? {original:observed} :
        sameList(observed,prior.display) ? prior : reconcile(prior,observed);
      const input=reuse ? original : supplied;
      const unchanged=()=>creds.provider==="gateway" && creds.apiKey===primary &&
        creds.baseUrl===baseUrl && creds.models===supplied && sameList(supplied,observed);
      if (!await matchesPrimary(primary)) {
        if (generation===before && active?.primary===primary) {
          generation++;
          loading = active = undefined;
        }
        return;
      }
      if (!unchanged() || (generation!==before && loading?.primary!==primary)) return;
      if (active?.primary !== creds.apiKey) active = undefined;
      // The router owns both success and failure TTLs. A second, permanent
      // cache here hid new models and kept revoked groups alive indefinitely.
      if (loading?.primary !== creds.apiKey) {
        const id=++generation;
        loading={id,primary,promise:load(primary).finally(()=>{
          if (id===generation) loading=undefined;
        })};
      }
      const {id,promise}=loading;
      const result=await promise;
      if (id!==generation || result?.primary!==primary || !unchanged()) return;
      // If Desktop hides its query's options, a changed or newly reappeared
      // model can no longer prove that an older query has the current binding.
      if (active && active.routes!==result.routes) {
        for (const [name,route] of result.routes) {
          const prior=active.routes.get(name);
          if (!prior || prior.changed || prior.key!==route.key || prior.limit!==route.limit)
            route.changed=true;
        }
      }
      // Desktop may rediscover a fresh copy while the SDK still holds the
      // first list. Only bind objects actually seen for this same profile.
      const sources=active && sameList(active.original,original) ? active.sources : new WeakSet();
      if (Array.isArray(input)) sources.add(input);
      const owner=active?.owner ?? {}, models=project(result,original,changes);
      if (models.length || result.grouped) {
        published.set(models,{owner,original,changes,display:structuredClone(models)});
        creds.models=models;
      }
      active={...result, owner, sources, original, models};
    } catch { /* preserve native discovery on failure */ }
  }
  function allows(id) {
    const kind = active ? active.routes.get(id)?.kind : family(id);
    if (!kind || kind === "claude") return false;
    if (active) return true;
    const saved=profile()?.inferenceModels;
    return Array.isArray(saved) && saved.some(m=>m?.name===id);
  }
  // Auto's safety classifier may not be available on an OpenAI-only key.
  // Use Desktop's manual approval path for its implicit default only. Never
  // replace an explicit selection, a policy setting or a resumed session.
  function manualDefault(start) {
    if (!active || start?.permissionModeSource !== "auto_default" ||
        start.permissionModeFromSettings || start.permissionModeFromParent) return false;
    const id = bare(start.model || active.models[0]?.name);
    return active.routes.get(id)?.kind === "gpt";
  }
  function target(id) {
    const route=active.routes.get(id);
    // A resumed conversation can refer to a missing or delisted group
    // even when all remaining directories answered successfully.
    if (!route && family(id) && (!active.complete || active.grouped))
      throw Error(active.complete ? "该模型已不可用，请重新选择。" : "分组模型列表不完整，请稍后重试。");
    return route;
  }
  function options(r) {
    if (!active || !pinned(r?.env?.ANTHROPIC_BASE_URL)) return r;
    const env = {...r.env};
    const fields = ["ANTHROPIC_AUTH_TOKEN","ANTHROPIC_API_KEY"].filter(field=>env[field]);
    if (!fields.some(field=>env[field]===active.primary)) return r;
    if (!fields.every(field=>env[field] === active.primary) || (r.model!=null && !bare(r.model))) {
      if (active.grouped) throw Error("无法确认当前模型或密钥分组，请检查客户端兼容性。");
      return r;
    }
    const id = bare(r.model);
    const route = target(id);
    if (!route) return r;
    for (const field of fields) env[field] = route.key;
    // Let the SDK deliver the child result directly. The separate handback
    // can leave the GPT parent waiting after the child has already finished.
    if (usesHandbackOverride(route)) env.CLAUDE_CODE_DISABLE_SUBAGENT_HANDBACK ??= "1";
    if (route.key!==active.primary && env.ANTHROPIC_CUSTOM_HEADERS!=null) {
      if (typeof env.ANTHROPIC_CUSTOM_HEADERS!=="string")
        throw Error("无法确认自定义请求头中的密钥分组。");
      env.ANTHROPIC_CUSTOM_HEADERS = env.ANTHROPIC_CUSTOM_HEADERS.replace(
        /^([ \t]*(?:authorization|x-api-key)[ \t]*:[ \t]*(?:bearer[ \t]+)?)(.*?)([ \t]*)$/gim,
        (_,prefix,value,spaces)=>{
          if (value!==active.primary) throw Error("无法确认自定义请求头中的密钥分组。");
          return prefix+route.key+spaces;
        });
    }
    const userLimit = Number(env.CLAUDE_CODE_MAX_CONTEXT_TOKENS);
    const limit = modelWindow(userLimit,route.limit);
    if (route.limit) env.CLAUDE_CODE_MAX_CONTEXT_TOKENS = String(limit);
    const next = {...r,env};
    const binding = {keyId:keyId(route.key), userLimit, limit,
      handback:usesHandbackOverride(route), explicit:r.env.CLAUDE_CODE_DISABLE_SUBAGENT_HANDBACK!=null};
    issued.set(next,binding);
    issued.set(env,binding);
    return next;
  }
  async function switching(deps,id,s,to) {
    if (!active) return;
    if (!s || !bare(to) || (s.query && !bare(s.model))) throw Error("无法确认会话模型，请保留当前会话。");
    if (s.model === to) return;
    const a = active.routes.get(bare(s.model)), b = target(bare(to));
    if (!s.query) return;
    const bound=issued.get(s.query) || issued.get(s.query.env) || issued.get(s.query.options);
    if (bound) {
      if (bound.keyId===keyId(b?.key ?? active.primary) && bound.limit===modelWindow(bound.userLimit,b?.limit)
          && (bound.explicit || bound.handback===usesHandbackOverride(b))) return;
    } else if (!a?.changed && (a || !active.grouped) && (a?.key ?? active.primary) === (b?.key ?? active.primary) && a?.limit === b?.limit &&
        usesHandbackOverride(a) === usesHandbackOverride(b)) return;
    if (s.isRunning || s.modelInFlight || s.startLock || s.sendMutex?.pending) throw Error("请等当前回复结束后再切换模型。");
    if (typeof deps?.ccaPause!=="function") throw Error("当前客户端不支持安全切换，请新建会话。");
    await deps.ccaPause(id);
    if (s.query) throw Error("当前会话仍在运行。");
  }
  function sameList(a,b) {
    return a===b || (Array.isArray(a) && Array.isArray(b) && require("node:util").isDeepStrictEqual(a,b));
  }
  function settings(config, target) {
    const list = config?.models?.list;
    if (!active || !config || target?.managesProviderRouting!==true || !active.models.length ||
        (config.models!=null && (typeof config.models!=="object" || Array.isArray(config.models))) ||
        (list !== active.original && !(active.sources.has(list) && sameList(list,active.original)))) return config;
    return {...config,models:{...config.models,list:active.models}};
  }
  // Change the display catalog only. Preserve the configured default, model IDs,
  // native restrictions, effort controls and the order used to select a key.
  function picker(rows) {
    if (!active || !Array.isArray(rows) || rows.some(row=>!bare(row?.id) ||
        (row.section!=null && !["main","overflow","deprecated"].includes(row.section))) ||
        !rows.some(row => active.routes.has(bare(row.id)))) return rows;
    const {latest,history}=__CCA_PORTAL_MAIN_HELPERS__.modelSections(rows,"claude");
    const main=latest.map(row=>({...row,section:"main"}));
    const more=history.map(row=>row.section==="deprecated"?row:{...row,section:"overflow"});
    return main.concat(more);
  }
  // Desktop probes with the primary credential, preferring Haiku if present.
  // Do not let a model discovered on another key become its health check.
  function probeModels(models) {
    if (!active || published.get(models)?.owner !== active.owner) return models;
    return models.filter(m => active.routes.get(m.name)?.key === active.primary);
  }
  // Code normally expands the overflow for catalogs of 26+ rows and promotes
  // the current model. Keep the native submenu, including search and keyboard
  // navigation. Only adapt the known bundled 3P picker, never remote content.
  function pickerAsset(name, bytes) {
    if (!Buffer.isBuffer(bytes) || bytes.length>2*1024*1024 ||
        !/^\/assets\/v\d+\/c[a-f\d]{8}-[\w-]+\.js$/.test(name) || !profile()) return bytes;
    const source = bytes.toString("utf8");
    if (!source.includes(".section") || !source.includes("overflow") || !source.includes(".models.filter(")) return bytes;
    // Preserve code positions. Do not edit a bundled example, comment or
    // template, even if its text is identical to the active picker.
    const code=source.replace(/\/\*[\s\S]*?\*\/|\/\/[^\r\n]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\x60(?:\\.|[^\x60\\])*\x60/g,
      token=>token==='"main"' || token==='"overflow"' ? token : " ".repeat(token.length));
    const filters=[...code.matchAll(/(?<![\w$.])([$\w]+)\?\.models\.filter\(([$\w]+)=>\2\.section==="main"\|\|\2\.section==="overflow"&&![$\w]+\)/g)];
    const promotions=[...code.matchAll(/(?<![\w$.])[$\w]+\.section==="overflow"&&[$\w]+\.id===[$\w]+&&![$\w]+\?\.unsupported\b/g)];
    if (filters.length!==1 || promotions.length!==1) return bytes;
    const filter=filters[0], promote=promotions[0], catalog=filter[1];
    if (Math.abs(filter.index-promote.index)>4096 || [filter,promote].some(hit=>
      code.indexOf(hit[0])!==code.lastIndexOf(hit[0]))) return bytes;
    const bindings=[...code.matchAll(/\bcdsCatalog:([$\w]+),entryFor:/g)];
    if (bindings.length && (bindings.length!==1 || bindings[0][1]!==catalog)) return bytes;
    const edits=[
      [filter,filter[0].split("||")[0]+")"],
      [promote,promote[0]+"&&!"+catalog+'.models.some(row=>row.section==="main")'],
    ];
    let out=source;
    for (const [hit,replacement] of edits.sort((a,b)=>b[0].index-a[0].index)) {
      out=out.slice(0,hit.index)+replacement+out.slice(hit.index+hit[0].length);
    }
    return Buffer.from(out);
  }
  return {discover,allows,options,switching,groups,settings,picker,probeModels,pickerAsset,manualDefault};
};

