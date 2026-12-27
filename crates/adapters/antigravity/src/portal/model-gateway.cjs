'use strict';

// Bundled before main.cjs. The native menu and the request translator must
// use the same launch snapshot. Never infer an alias from a request suffix.
const __CCA_AG_GATEWAY__ = (() => {
// AGY 2.43 has 32 placeholders for *custom* IDs, not a limit on the
// total list. Only agModels' native Gemini variants have dedicated slots.
// Count everything else conservatively, including literal suffixed IDs.
const customSlots = 32;
function routingPlan(rows, nativeRows, budgets, selectedId, translate=true, reserved=new Set()) {
  const all = new Set(rows.map(row=>row.id));
  if (all.size!==rows.length) throw Error('ambiguous model ID');
  const custom=rows.filter(row=>!row.variants?.length);
  const selected=custom.find(row=>row.id===selectedId);
  const keep=new Set(selected ? [selected] : []);
  for (const row of custom) {
    if (keep.size===customSlots) break;
    keep.add(row);
  }
  const visible=rows.filter(row=>row.variants?.length || keep.has(row));
  const byId = new Map(visible.map(row=>[row.id,row]));
  let spare=customSlots-keep.size;
  const aliases = new Map();
  const tiers = ['medium','low','high'];
  const eligible = new Map();
  for (const row of visible) {
    if (!translate || !spare) break;
    if (!/^(?:gpt-(?:[5-9]|\d{2,})|claude-(?:fable|opus|sonnet|haiku)-(?:[4-9]|\d{2,}))(?:\.\d+)?(?:-[a-z0-9]+)*$/.test(row.id) ||
        /-(?:low|medium|high|xhigh|max)$/.test(row.id) || row.thinking===false ||
        row.budget || tiers.some(level=>all.has(row.id+'-'+level) || reserved.has(row.id+'-'+level))) continue;
    const allowed=tiers.filter(level=>
      ((!row.declaredEfforts && !row.efforts.length) || row.efforts.includes(level)) &&
      (!row.context || row.context>budgets[level]) && (!row.output || row.output>budgets[level]));
    if (allowed.length<2 || allowed.length-1>spare) continue;
    eligible.set(row,allowed);
  }
  // Allocate complete sets to the default and each vendor's first eligible
  // model, then use the existing two-level sort. Never reorder the picker.
  const priority=new Set([selected]);
  for (const vendor of ['claude-','gpt-'])
    priority.add(visible.find(row=>row.id.startsWith(vendor) && eligible.has(row)));
  for (const row of eligible.keys()) priority.add(row);
  const levels=new Map();
  for (const row of priority) {
    const allowed=eligible.get(row);
    if (!allowed || allowed.length-1>spare) continue;
    levels.set(row,allowed);
    spare-=allowed.length-1;
  }
  const expanded = visible.flatMap(row=>{
    if (!levels.has(row)) return [row];
    return levels.get(row).map(level=>{
      const id=row.id+'-'+level;
      aliases.set(id,{base:row.id,level});
      return {...row,id};
    });
  });
  const native=nativeRows(expanded).map(row=>{
    const alias=aliases.get(row.id);
    if (!alias) return row;
    if (row.level!==alias.level) throw Error('missing native tier');
    return {...row,sourceId:alias.base};
  });
  return {
    native, hasAliases:!!aliases.size, omitted:rows.length-visible.length,
    map(body,current,unavailable,ownershipUnknown=false) {
      // Use the individual request, never the latest UI selection. In-flight,
      // auxiliary and restored requests may all have different models.
      const alias=aliases.get(body?.model);
      const base=alias?.base ?? body?.model;
      const original=byId.get(base), row=current?.get(base);
      if (!original || !row || !Number.isInteger(row.index) || row.index<0 ||
          row.index!==original.index || row.key!==original.key ||
          // A lower-priority offline group cannot veto an authorized real ID.
          // A synthetic ID must never reuse a real name held by any group.
          (alias && (ownershipUnknown || current.has(body.model) || unavailable?.has(body.model))))
        throw Error('model unavailable');
      const effort=body.reasoning_effort;
      if (alias && effort!=null && effort!==alias.level) throw Error('tier mismatch');
      const level=alias?.level ?? effort;
      for (const model of [original,row]) {
        const allowed=model.variants || model.efforts;
        if (level!=null && ((model.thinking===false && level!=='none') ||
            ((model.declaredEfforts || allowed?.length) && !allowed?.includes(level))))
          throw Error('unsupported effort');
      }
      if (alias && (row.thinking===false || row.budget ||
          (row.output && row.output<=budgets[level]) || (row.context && row.context<=budgets[level])))
        throw Error('tier unavailable');
      return {index:row.index,body:alias?{...body,model:base,reasoning_effort:level}:body};
    }
  };
}

// The native host owns this server. Only take a private path on the exact
// loopback listener AGY passed to this local LS. The ordinary host bridge
// still handles all other traffic, with its original authentication intact.
function localBridge(server, url) {
  try {
    if (!server?.listening || !['address','rawListeners','listenerCount','removeListener','on','prependListener']
        .every(name=>typeof server[name]==='function')) return;
    const address=server.address();
    if (address?.address!=='127.0.0.1' || !Number.isInteger(address.port) || address.port<1 || address.port>65535 ||
        url!=='http://127.0.0.1:'+address.port || server.listenerCount('request')!==1) return;
    const listeners=server.rawListeners('request');
    if (!Array.isArray(listeners) || listeners.length!==1) return;
    const [original]=listeners;
    if (typeof original!=='function' || original.listener) return;
    return {server,original,url};
  } catch { /* No compatible local bridge on this launch. */ }
}

const limit=64*1024*1024;
async function readBody(req) {
  const encoding=req.headers['content-encoding'] || 'identity';
  if (!['identity','gzip'].includes(encoding)) throw Error('encoding');
  const chunks=[];
  let size=0;
  for await (const chunk of req) {
    size+=chunk.length;
    if (size>limit) throw Error('size');
    chunks.push(chunk);
  }
  const buffer=Buffer.concat(chunks);
  if (encoding==='identity') return JSON.parse(buffer);
  const unzip=require('node:util').promisify(require('node:zlib').gunzip);
  return JSON.parse(await unzip(buffer,{maxOutputLength:limit}));
}

// Only POST a model request to the configured HTTPS origin. Do not forward
// arbitrary destinations, cookies, host credentials or upstream redirects.
function mount({server,original,url}, origin, resolve, lookup, request=require('node:https').request) {
  const crypto=require('node:crypto');
  const prefix='/cca-ag-'+crypto.randomBytes(16).toString('hex');
  const token=crypto.randomBytes(32).toString('hex');
  const expected=Buffer.from('Bearer '+token);
  const host=new URL(url).host;
  let active=true;
  async function serve(req,res) {
    const reject=status=>{
      if (res.destroyed || res.writableEnded) return;
      if (res.headersSent) return res.destroy();
      res.writeHead(status,{'content-type':'application/json','cache-control':'no-store'});
      res.end('{"error":{"message":"Gateway request unavailable"}}');
    };
    const auth=Buffer.from(req.headers.authorization || '');
    if (req.method!=='POST' || req.url!==prefix+'/v1/chat/completions' ||
        req.socket.remoteAddress!=='127.0.0.1' || req.headers.host!==host || req.headers.origin!=null ||
        auth.length!==expected.length || !crypto.timingSafeEqual(auth,expected)) return reject(403);
    let body;
    try { body=await readBody(req); } catch (err) { return reject(err.message==='size'?413:400); }
    let mapped;
    try { mapped=await resolve(body); } catch { return reject(409); }
    if (!active || !mapped?.key || res.destroyed) return reject(409);
    let upstream;
    try {
      const data=Buffer.from(JSON.stringify(mapped.body));
      upstream=request(origin+'/v1/chat/completions',{
        method:'POST',lookup,agent:false,headers:{
          'authorization':'Bearer '+mapped.key,'content-type':'application/json',
          'content-length':data.length,accept:body.stream?'text/event-stream':'application/json'
        }
      },reply=>{
        const status=reply.statusCode;
        if (res.destroyed || (status>=300 && status<400)) {
          reply.destroy();
          return reject(502);
        }
        reply.on('error',()=>reject(502));
        reply.once('aborted',()=>reject(502));
        res.writeHead(status,{'cache-control':'no-store',
          ...(reply.headers['content-encoding'] && {'content-encoding':reply.headers['content-encoding']}),
          'content-type':reply.headers['content-type'] || 'application/json'});
        reply.pipe(res);
      });
      upstream.on('error',()=>reject(502));
      upstream.setTimeout(300000,()=>{reject(504);upstream.destroy();});
      res.once('close',()=>{if (!res.writableFinished) upstream.destroy();});
      upstream.end(data);
    } catch { upstream?.destroy(); reject(502); }
  }
  function dispatch(req,res) {
    if (!req.url?.startsWith(prefix+'/')) return original.call(this,req,res);
    serve(req,res).catch(()=>res.destroy());
  }
  if (localBridge(server,url)?.original!==original) throw Error('bridge changed');
  server.on('request',dispatch);
  server.removeListener('request',original);
  return {token,url:url+prefix+'/v1',close(){
    if (!active) return;
    active=false;
    if (server.rawListeners('request').includes(dispatch)) {
      server.prependListener('request',original);
      server.removeListener('request',dispatch);
    }
  }};
}

return {routingPlan,localBridge,mount};
})();
module.exports=__CCA_AG_GATEWAY__;
