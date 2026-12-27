'use strict';

// Shared wire protocol for the prompt server and both catalog transports.
// The bundle assembler inlines this code. No extra files or packages are needed.
const rpc = (() => {
  const MODERN = '2026-07-28';
  const DEFAULT_LEGACY = '2025-03-26';
  const LEGACY = ['2025-11-25', '2025-06-18', DEFAULT_LEGACY, '2024-11-05'];
  const SUPPORTED_VERSIONS = [MODERN, ...LEGACY];
  const limit = 65536;
  const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
  const valid = request => object(request) && request.jsonrpc === '2.0' && typeof request.method === 'string';
  const error = (code,message) => ({error:{code,message}});
  const failed = (code,message) => ({jsonrpc:'2.0',id:null,...error(code,message)});
  const unsupported = requested => ({error:{code:-32022,message:'Unsupported protocol version',
    data:{supported:SUPPORTED_VERSIONS,requested}}});

  function session({serverInfo,capabilities,serve,cacheable,version,prompt=false}) {
    let phase = LEGACY.includes(version) ? 'ready' : 'new';
    return request => {
      if (!valid(request)) return failed(-32600,'Invalid request');
      const {id,method,params={}} = request;
      if (id === undefined) {
        if (phase === 'negotiated' && method === 'notifications/initialized') phase = 'ready';
        return;
      }
      if (typeof id !== 'string' && !Number.isSafeInteger(id)) return failed(-32600,'Invalid request ID');
      const reply = body => ({jsonrpc:'2.0',id,...body});
      const invalid = message => reply(error(-32602,prompt ? message : 'Invalid parameters'));
      if (!object(params)) return invalid('Invalid parameters');
      const meta = params._meta;
      const requested = meta?.['io.modelcontextprotocol/protocolVersion'];
      const client = meta?.['io.modelcontextprotocol/clientCapabilities'];
      if (requested !== undefined || (prompt && (method === 'server/discover' || client !== undefined))) {
        if (prompt && typeof requested !== 'string') return invalid('Invalid protocol version');
        if (requested !== MODERN) return reply(unsupported(requested));
        if (!object(client)) return invalid('Invalid client capabilities');
        const response = method === 'server/discover'
          ? {result:{supportedVersions:SUPPORTED_VERSIONS,capabilities}} : serve(method,params);
        if (response.result) {
          response.result.resultType='complete';
          response.result._meta={'io.modelcontextprotocol/serverInfo':serverInfo};
          if (cacheable.has(method)) {
            response.result.ttlMs=60000;
            response.result.cacheScope='public';
          }
        }
        return reply(response);
      }
      if (method==='ping') return reply({result:{}});
      if (method==='initialize') {
        if ((!version && phase!=='new') || typeof params.protocolVersion!=='string') return invalid('Invalid initialization');
        phase='negotiated';
        return reply({result:{
          protocolVersion:LEGACY.includes(params.protocolVersion)?params.protocolVersion:LEGACY[0],
          capabilities,serverInfo,
        }});
      }
      return reply(phase==='ready' ? serve(method,params) : error(-32600,'Not initialized'));
    };
  }

  // Bound the raw frame, including when the peer never sends a newline.
  // After one error, discard the remainder without keeping any more bytes.
  function readStdio(input,write,dispatch) {
    const frame=Buffer.alloc(limit);
    const decoder=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
    let size=0, discard=false, cr=false;
    const finish=()=>{
      if (discard) { discard=false; size=0; return; }
      const end=size;
      size=0;
      let request;
      try {request=JSON.parse(decoder.decode(frame.subarray(0,end)));}
      catch {write(failed(-32700,'Parse error')); return;}
      dispatch(request);
    };
    input.on('data',chunk=>{
      const bytes=typeof chunk==='string' ? Buffer.from(chunk) : chunk;
      for (let i=0;i<bytes.length;i++) {
        const byte=bytes[i];
        if (cr) { cr=false; if (byte===10) continue; }
        if (byte===10 || byte===13) { cr=byte===13; finish(); continue; }
        if (discard) continue;
        if (size===limit) {
          discard=true;
          size=0;
          write(failed(-32600,'Invalid request'));
          continue;
        }
        frame[size++]=byte;
      }
    });
    input.on('end',()=>{ if (size) finish(); });
  }
  return {session,readStdio,error,unsupported,object,valid,limit,MODERN,DEFAULT_LEGACY,SUPPORTED_VERSIONS};
})();
