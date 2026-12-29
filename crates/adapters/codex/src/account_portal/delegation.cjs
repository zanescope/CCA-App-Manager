// SPDX-License-Identifier: AGPL-3.0-only
// Loaded alongside main.cjs. The app-server runs child turns internally on
// the parent's provider. Its own catalog is the last model/effort validator.
function delegationPreferences(config) {
  const agents=config?.agents ?? {};
  const features=config?.features ?? {};
  const disabled=v=>v===false || v?.enabled===false;
  return {
    catalog:config?.model_catalog_json!=null,
    disabled:agents.enabled===false || disabled(features.multi_agent_v2) || disabled(features.multi_agent),
    model:agents.default_subagent_model,
    effort:agents.default_subagent_reasoning_effort,
    files:Object.values(agents).filter(v=>v?.config_file!=null).map(v=>v.config_file),
  };
}

// Use the installed host's own complete JSON resource. No helper binary,
// version table or copy of a particular release's instructions in the plugin.
// A different container/schema disables delegation until it can be verified.
async function bundledCodexModels(file) {
  const handle=await fs.open(file,"r");
  try {
    const info=await handle.stat();
    if (!info.isFile() || info.size>768*1024*1024) return;
    const overlap=64;
    const block=Buffer.alloc(2*1024*1024);
    const markers=["\n","\r\n"].map(n=>Buffer.from('{'+n+'  "models": ['+n+'    {'+n+'      "slug": "'));
    for (let offset=0;offset<info.size;) {
      const {bytesRead}=await handle.read(block,0,block.length,offset);
      if (!bytesRead || (bytesRead<block.length && offset+bytesRead<info.size)) break;
      const chunk=block.subarray(0,bytesRead);
      const start=Math.max(...markers.map(pattern=>chunk.indexOf(pattern)));
      if (start>=0) {
        const bytes=Buffer.alloc(8*1024*1024);
        const read=await handle.read(bytes,0,bytes.length,offset+start);
        const end=bytes.indexOf("\n}");
        if (end<0 || end+2>read.bytesRead) break;
        const {models}=JSON.parse(bytes.toString("utf8",0,end+2));
        if (Array.isArray(models) && models.length && models.length<=512 &&
            models.every(m=>typeof m.slug==="string" && Array.isArray(m.supported_reasoning_levels)))
          return models;
        break;
      }
      if (offset+bytesRead>=info.size) break;
      offset+=bytesRead-overlap;
    }
  } finally { await handle.close(); }
}

function scopedCodexModel(row, native, template) {
  const base=native || template;
  if (!base?.model_messages?.instructions_template && !base?.base_instructions) throw Error();
  if (native && !row.declaredEfforts && !row.efforts.length && row.thinking!==false) return native;
  const levels=row.efforts.map(effort=>base.supported_reasoning_levels.find(e=>e.effort===effort) ||
    (!native && {effort,description:effort})).filter(Boolean);
  const has=level=>levels.some(e=>e.effort===level);
  const name=__ccaShared.modelDisplayName(row.id);
  return {...base,multi_agent_reasoning_effort:native && has(native.multi_agent_reasoning_effort)
    ? native.multi_agent_reasoning_effort : null,...(!native && {
    slug:row.id,display_name:name,description:name,visibility:"list",supported_in_api:true,
    upgrade:null,availability_nux:null,prefer_websockets:false,
    context_window:row.context || 128000,max_context_window:row.context || 128000,
    auto_compact_token_limit:null,
  }),supported_reasoning_levels:levels,
    default_reasoning_level:has(base.default_reasoning_level) ? base.default_reasoning_level :
      has("medium") ? "medium" : levels[0]?.effort ?? null,
  };
}

// Agent files can override the model after spawn_agent has validated its
// arguments. Inspect routing fields only. Never evaluate or copy role text.
// Ambiguous TOML, including escaped keys, fails closed for this thread.
function readCodexRole(text) {
  const result={};
  let multiline, inTable=false;
  for (const raw of text.split(/\r?\n/)) {
    if (multiline) {
      if (raw.includes(multiline)) {
        if (!raw.trimEnd().endsWith(multiline) || raw.includes("\\"+multiline)) throw Error();
        multiline=undefined;
      }
      continue;
    }
    const line=raw.trim();
    if (!line || line.startsWith("#")) continue;
    if (line.startsWith("[")) {
      const section=/^\[{1,2}\s*(?:"([\w-]+)"|'([\w-]+)'|([\w-]+))\s*(?:\.|\])/.exec(line);
      if (!section || ["agents","profiles","model_providers","features"].includes(section[1] || section[2] || section[3]))
        throw Error();
      inTable=true;
      continue;
    }
    if (inTable) continue;
    const pair=/^(?:"([\w-]+)"|'([\w-]+)'|([\w-]+))\s*=\s*(.*)$/.exec(line);
    if (!pair) throw Error();
    const key=pair[1] || pair[2] || pair[3];
    if (["model_provider","model_catalog_json","profile","agents","features","profiles","model_providers"].includes(key)) throw Error();
    if (key!=="model" && key!=="model_reasoning_effort") {
      const delimiter=/^("""|''')/.exec(pair[4])?.[1];
      if (delimiter && !pair[4].slice(3).includes(delimiter)) multiline=delimiter;
      continue;
    }
    const value=/^(["'])([a-zA-Z0-9_.:/-]+)\1\s*(?:#.*)?$/.exec(pair[4]);
    if (!value || key in result) throw Error();
    result[key]=value[2];
  }
  if (multiline) throw Error();
  return result;
}

async function codexRolesAllowed(home,cwd,prefs,models,active,projectConfig) {
  function allowed(model,effort) {
    const found=models.find(m=>m.slug===(model ?? active));
    return !!found && (effort==null || found.supported_reasoning_levels.some(e=>e.effort===effort));
  }
  if (prefs.disabled || !allowed(prefs.model,prefs.effort)) return false;
  const files=new Set(prefs.files.map(file=>path.resolve(home,file)));
  const roots=new Set([home]);
  if (cwd && path.isAbsolute(cwd)) {
    for (let dir=cwd;;dir=path.dirname(dir)) {
      roots.add(path.join(dir,".codex"));
      if (path.dirname(dir)===dir) break;
    }
  }
  for (const root of roots) {
    if (root!==home) {
      try {
        await fs.lstat(path.join(root,"config.toml"));
        const local=await projectConfig(cwd);
        if (!local || local.disabled || local.catalog || !allowed(local.model,local.effort)) return false;
        for (const file of local.files) files.add(path.resolve(root,file));
      } catch (err) { if (err.code!=="ENOENT") throw err; }
    }
    const dir=path.join(root,"agents");
    let entries;
    try {
      if (!(await fs.lstat(dir)).isDirectory()) return false;
      entries=await fs.readdir(dir);
    } catch (err) { if (err.code==="ENOENT") continue; throw err; }
    for (const name of entries) if (/\.toml$/i.test(name)) files.add(path.join(dir,name));
  }
  if (files.size>128) return false;
  for (const file of files) {
    const stat=await fs.lstat(file);
    if (!stat.isFile() || stat.size>512*1024) return false;
    const role=readCodexRole(await fs.readFile(file,"utf8"));
    if (!allowed(role.model ?? prefs.model,role.model_reasoning_effort ?? prefs.effort)) return false;
  }
  return true;
}

// Match the launcher override and its current/legacy resource layouts.
// Read only a local, unredirected file. Do not execute a candidate or fall
// through to a different CLI when the configured one cannot be verified.
async function delegationCli() {
  const root=process.resourcesPath || path.join(path.dirname(process.execPath),"resources");
  const override=process.env?.CODEX_CLI_PATH;
  const candidates=override?.trim() ? [override] :
    ["codex.exe","bin/codex.exe","codex","bin/codex"].map(name=>path.join(root,name));
  for (const file of candidates) {
    if (!path.isAbsolute(file) || file!==file.trim()) throw Error("cli");
    if (path.sep==="\\" && !/^(?:\\\\\?\\)?[a-z]:\\/i.test(file)) throw Error("cli");
    let info;
    try { info=await fs.lstat(file,{bigint:true}); }
    catch (error) {
      if (error.code==="ENOENT") continue;
      throw error;
    }
    if (!info.isFile() || info.size>768n*1024n*1024n) throw Error("cli");
    const actual=await fs.realpath(file);
    const normalize=value=>path.sep==="\\" ? path.toNamespacedPath(value).toLowerCase() : value;
    if (normalize(actual)!==normalize(file)) throw Error("cli");
    return {file,identity:[actual,info.dev,info.ino,info.size,info.mtimeNs,info.ctimeNs].join("\0")};
  }
  throw Error("cli");
}

function createCodexDelegation(projectConfig) {
  const crypto=require("node:crypto");
  const hash=value=>crypto.createHash("sha256").update(value).digest("hex");
  const cache=new Map();
  let source;
  async function materialize(home,rows) {
    if (!path.isAbsolute(home)) throw Error("home");
    const cli=await delegationCli();
    // An already running server may still use the previous executable.
    // Wait for a fresh launch before trusting a replacement's catalog.
    if (source && source.identity!==cli.identity) throw Error("cli");

    const key=JSON.stringify([home,rows.map(r=>[r.id,r.context,r.thinking,r.declaredEfforts,r.efforts])]);
    let result=cache.get(key);
    if (!result) {
      source ??= {identity:cli.identity,models:bundledCodexModels(cli.file)};
      const native=await source.models;
      if ((await delegationCli()).identity!==cli.identity) throw Error("cli");
      const usable = text => typeof text === "string" && text.trim().length > 0;
      const template=native.find(m=>m.slug==="gpt-6-sol" && m.multi_agent_version==="v2" &&
        (usable(m.base_instructions) || usable(m.model_messages?.instructions_template))) ??
        native.find(m=>m.multi_agent_version==="v2" && usable(m.base_instructions)) ??
        native.find(m=>m.multi_agent_version==="v2" && usable(m.model_messages?.instructions_template));
      if (!template) throw Error();
      if (rows.length>256) throw Error();
      const models=rows.map(row=>scopedCodexModel(row,native.find(m=>m.slug===row.id),template));
      const body=JSON.stringify({models});
      if (body.length>16*1024*1024) throw Error();
      const dir=path.join(home,".cca-model-catalogs");
      await fs.mkdir(dir,{recursive:true,mode:0o700});
      if (!(await fs.lstat(dir)).isDirectory()) throw Error();
      const file=path.join(dir,hash(body)+".json");
      try { await fs.writeFile(file,body,{flag:"wx",mode:0o600}); }
      catch (err) { if (err.code!=="EEXIST") throw err; }
      result={file,models,signature:path.basename(file,".json")};
      if (cache.size>=8) cache.delete(cache.keys().next().value);
      cache.set(key,result);
    }
    const stat=await fs.lstat(result.file);
    if (!stat.isFile() || stat.size>32*1024*1024) throw Error();
    const stamp=stat.ino+":"+stat.mtimeMs+":"+stat.ctimeMs+":"+stat.size;
    if (stamp!==result.stamp) {
      if (hash(await fs.readFile(result.file))!==result.signature) throw Error();
      result.stamp=stamp;
    }
    return result;
  }

  const marker=id=>path.join(codexHome(),".cca-model-catalogs",hash(id)+".paused");
  // The app-server can remember a per-thread false flag across restarts.
  // Restore only a restriction imposed by us, never a user's opt-out.
  const owned=new Set();
  let saving=Promise.resolve();
  function applied(id,scope) {
    if (!id || (!scope.pause && !scope.restore)) return;
    if (scope.pause) owned.add(id); else owned.delete(id);
    saving=saving.then(()=>scope.pause
      ? fs.writeFile(marker(id),"1",{flag:"wx",mode:0o600})
      : fs.unlink(marker(id))).catch(()=>{});
  }
  async function plan(catalog,row,cwd,overrides={},threadId) {
    const flags={"agents.enabled":false,"features.multi_agent_v2.enabled":false};
    const blocked={id:"blocked",config:flags};
    try {
      const home=codexHome();
      const prefs=catalog.delegation ?? delegationPreferences({});
      if (prefs.catalog || prefs.disabled ||
          Object.keys(overrides).some(k=>/^(?:model_catalog_json|agents|features\.multi_agent(?:_v2)?|profile)(?:\.|$)/.test(k)) ||
          overrides.features?.multi_agent!=null || overrides.features?.multi_agent_v2!=null) return blocked;
      const rows=[...catalog.routes.values()].filter(r=>r.key===row.key);
      const {file,models}=await materialize(home,rows);
      const allowed=await codexRolesAllowed(home,cwd,prefs,models,row.id,projectConfig).catch(()=>false);
      const restore=allowed && !!threadId && (owned.has(threadId) ||
        await fs.lstat(marker(threadId)).then(s=>s.isFile() && s.size===1,()=>false));
      const config={model_catalog_json:file};
      if (!allowed || restore) for (const key of Object.keys(flags)) config[key]=allowed;
      return {id:file+":"+allowed,config,pause:!allowed,restore};
    } catch { return blocked; }
  }
  return {plan,applied};
}
