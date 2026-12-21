'use strict';
const http = require('node:http');
const { createSession, DEFAULT_LEGACY, MODERN, SUPPORTED_VERSIONS } = require('./catalog.cjs');

const MAX_BODY_BYTES = 65536;
const utf8Fatal = new TextDecoder('utf-8', { fatal: true });
const utf8NoBom = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
const nameFields = new Map([['tools/call', 'name'], ['prompts/get', 'name'], ['resources/read', 'uri']]);

function nameMatches(header, expected) {
  if (typeof header !== 'string' || typeof expected !== 'string') return false;
  if (!header.startsWith('=?base64?') || !header.endsWith('?=')) return header === expected;
  const encoded = header.slice(9, -2);
  const bytes = Buffer.from(encoded, 'base64');
  // Buffer tolerates non-base64 and invalid padding. Only compare canonical, valid UTF-8.
  if (bytes.toString('base64') !== encoded) return false;
  try {
    return utf8NoBom.decode(bytes) === expected;
  } catch { return false; }
}

function createHttpServer(publicOrigin) {
  let publicHost = null;
  if (publicOrigin) {
    let parsed;
    try { parsed = new URL(publicOrigin); } catch {
      throw new Error('PUBLIC_ORIGIN must be a public HTTPS origin');
    }
    if (parsed.protocol !== 'https:' || parsed.origin !== publicOrigin) {
      throw new Error('PUBLIC_ORIGIN must be a public HTTPS origin');
    }
    publicHost = parsed.host;
  }
  return http.createServer({ requestTimeout: 15000, headersTimeout: 10000 }, async (req, res) => {
    function send(status, data) {
      res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store', 'x-content-type-options': 'nosniff' });
      res.end(data === undefined ? undefined : JSON.stringify(data));
    }
    const localPort = req.socket.localPort;
    const allowedHosts = ['127.0.0.1:' + localPort, 'localhost:' + localPort];
    const allowedOrigins = ['http://127.0.0.1:' + localPort, 'http://localhost:' + localPort];
    if (publicOrigin && publicHost) {
      allowedHosts.push(publicHost);
      allowedOrigins.push(publicOrigin);
    }
    if (!allowedHosts.includes(req.headers.host)
      || (req.headers.origin !== undefined && !allowedOrigins.includes(req.headers.origin))) return send(403);
    if (req.url !== '/mcp') return send(404);
    if (req.method !== 'POST') { res.setHeader('allow', 'POST'); return send(405); }
    if (req.headers['mcp-session-id'] !== undefined) return send(404);
    if (req.headers['content-type']?.split(';')[0].trim().toLowerCase() !== 'application/json') return send(415);
    if (Number(req.headers['content-length']) > MAX_BODY_BYTES) return send(413);
    let body;
    try {
      let size = 0;
      const chunks = [];
      for await (const chunk of req) {
        size += chunk.length;
        if (size > MAX_BODY_BYTES) {
          send(413);
          req.destroy();
          return;
        }
        chunks.push(chunk);
      }
      body = JSON.parse(utf8Fatal.decode(Buffer.concat(chunks)));
    } catch { return send(400); }
    if (!body || Array.isArray(body) || body.jsonrpc !== '2.0' || typeof body.method !== 'string') return send(400);
    const version = req.headers['mcp-protocol-version'];
    const declared = body.params?._meta?.['io.modelcontextprotocol/protocolVersion'];
    if (declared !== undefined || version === MODERN) {
      const field = nameFields.get(body.method);
      if (!declared || declared !== version || req.headers['mcp-method'] !== body.method
        || (field && !nameMatches(req.headers['mcp-name'], body.params?.[field]))) {
        return send(400, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32020, message: 'Header mismatch' } });
      }
    }
    if (version !== undefined && !SUPPORTED_VERSIONS.includes(version)) {
      return send(400, { jsonrpc: '2.0', id: body.id ?? null, error: {
        code: -32022, message: 'Unsupported protocol version', data: { supported: SUPPORTED_VERSIONS, requested: version },
      } });
    }
    try {
      const dispatch = body.method === 'initialize' ? createSession() : createSession(version || DEFAULT_LEGACY);
      const reply = dispatch(body);
      if (reply === undefined) return send(202);
      if (declared !== undefined && reply.error?.code === -32601) return send(404, reply);
      return send(200, reply);
    } catch { return send(500); }
  });
}
module.exports = { createHttpServer };
if (require.main === module) {
  const port = Number(process.env.PORT ?? 3847);
  if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error('Invalid PORT');
  const server = createHttpServer(process.env.PUBLIC_ORIGIN);
  server.listen(port, '127.0.0.1', () => console.log('Listening at http://127.0.0.1:' + server.address().port + '/mcp'));
}
