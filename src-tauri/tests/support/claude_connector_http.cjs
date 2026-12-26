'use strict';
const { exportedScheme } = require('./desktop_scheme.cjs');
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const crypto = require('node:crypto');
const { once } = require('node:events');
const directory = path.resolve(process.argv[2]);
const { createHttpServer } = require(path.join(directory, 'claude_http.cjs'));
function files() {
  return fs.readdirSync(directory, { withFileTypes: true, recursive: true }).filter(e => e.isFile()).map(e => {
    const file = path.join(e.parentPath, e.name);
    return [file, crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex')];
  }).sort(([a], [b]) => a.localeCompare(b));
}
async function main() {
  const before = files();
  const server = createHttpServer('https://connector.example');
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const url = 'http://127.0.0.1:' + server.address().port + '/mcp';
  const post = (message, extra = {}) => fetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream', ...extra },
    body: JSON.stringify(message), signal: AbortSignal.timeout(5000),
  });
  const rpc = (method, params = {}) => ({ jsonrpc: '2.0', id: 4, method, params });
  const modern = '2026-07-28';
  const meta = { 'io.modelcontextprotocol/protocolVersion': modern, 'io.modelcontextprotocol/clientCapabilities': {} };
  const cachedCatalogMethods = new Set(['tools/list', 'resources/list', 'resources/read', 'resources/templates/list']);
  const modernPost = (method, params, headers = {}) => post(rpc(method, { _meta: meta, ...params }),
    { 'mcp-protocol-version': modern, 'mcp-method': method, ...headers });
  const encodedName = name => '=?base64?' + Buffer.from(name).toString('base64') + '?=';
  try {
    const legacy = '2025-11-25';
    const init = await post(rpc('initialize', { protocolVersion: legacy, capabilities: {}, clientInfo: { name: 'acceptance', version: '1' } }));
    assert.equal((await init.json()).result.protocolVersion, legacy);
    assert.equal((await post({ jsonrpc: '2.0', method: 'notifications/initialized' }, { 'mcp-protocol-version': legacy })).status, 202);
    for (const version of [legacy, modern]) {
      async function ask(method, params = {}, name) {
        const headers = { 'mcp-protocol-version': version };
        if (version === modern) { params = { ...params, _meta: meta }; headers['mcp-method'] = method; if (name) headers['mcp-name'] = name; }
        const reply = await post(rpc(method, params), headers);
        assert.equal(reply.status, 200);
        const data = await reply.json();
        assert.ok(data.result, JSON.stringify(data));
        if (version === modern && cachedCatalogMethods.has(method)) {
          assert.equal(data.result.ttlMs, 60_000);
          assert.equal(data.result.cacheScope, 'public');
        } else {
          assert.equal(data.result.ttlMs, undefined);
          assert.equal(data.result.cacheScope, undefined);
        }
        return data.result;
      }
      const list = await ask('tools/list');
      assert.deepEqual(list.tools.map(t => t.name), ['open_portal']);
      assert.equal((await ask('resources/list')).resources.length, 1);
      assert.deepEqual((await ask('resources/templates/list')).resourceTemplates, []);
      const toolMeta = list.tools[0]._meta;
      assert.deepEqual(toolMeta['openai/ui'].entrypoints, [{ type: 'global' }]);
      assert.equal(toolMeta.ui.resourceUri, 'ui://cca-portal/catalog.html');
      assert.equal(toolMeta['ui/resourceUri'], toolMeta.ui.resourceUri);
      assert.ok(toolMeta.ui.visibility === undefined || toolMeta.ui.visibility.includes('model'));
      await ask('tools/call', { name: 'open_portal', arguments: {} }, 'open_portal');
      const uri = 'ui://cca-portal/catalog.html';
      const entry = await ask('resources/read', { uri }, uri);
      assert.equal(entry.contents[0].uri, uri);
      const portalButtons = [...entry.contents[0].text.matchAll(/data-url="([^"]+)"/g)]
        .map(match => match[1].replaceAll('&amp;', '&'))
        .filter(url => !url.startsWith('https://'));
      assert.deepEqual(portalButtons, [
        exportedScheme + '://portal?flavor=North_1&portal=my-portal&app=claude&action=switch_official',
      ]);
      assert.ok(!entry.contents[0].text.includes('private.invalid'));
    }
    assert.equal((await fetch(url)).status, 405);
    assert.equal((await post(rpc('tools/list'), { origin: 'https://unrelated.example' })).status, 403);
    assert.equal((await post(rpc('tools/list', { _meta: meta }), { 'mcp-protocol-version': modern, 'mcp-method': 'other' })).status, 400);
    const futureVersion = '2099-01-01';
    const mismatch = await modernPost('tools/list', {}, { 'mcp-protocol-version': futureVersion });
    assert.equal(mismatch.status, 400);
    assert.equal((await mismatch.json()).error.code, -32020);
    const negotiation = await modernPost('server/discover',
      { _meta: { ...meta, 'io.modelcontextprotocol/protocolVersion': futureVersion } },
      { 'mcp-protocol-version': futureVersion });
    assert.equal(negotiation.status, 400);
    const negotiationError = await negotiation.json();
    assert.equal(negotiationError.id, 4);
    assert.equal(negotiationError.error.code, -32022);
    assert.equal(negotiationError.error.data.requested, futureVersion);
    assert.ok(negotiationError.error.data.supported.includes(modern));
    const retry = await modernPost('server/discover', {});
    assert.equal(retry.status, 200);
    assert.deepEqual((await retry.json()).result.supportedVersions, negotiationError.error.data.supported);
    const missing = await modernPost('unknown/method', {});
    assert.equal(missing.status, 404);
    assert.equal((await missing.json()).error.code, -32601);
    const legacyMissing = await post(rpc('unknown/method'), { 'mcp-protocol-version': legacy });
    assert.equal(legacyMissing.status, 200);
    assert.equal((await legacyMissing.json()).error.code, -32601);
    const uri = 'ui://cca-portal/catalog.html';
    const encodedRead = await modernPost('resources/read', { uri }, { 'mcp-name': encodedName(uri) });
    assert.equal(encodedRead.status, 200);
    assert.equal((await encodedRead.json()).result.contents[0].uri, uri);
    for (const name of ['未列出的工具', '=?base64?literal?=']) {
      const unknownTool = await modernPost('tools/call', { name }, { 'mcp-name': encodedName(name) });
      assert.equal(unknownTool.status, 200);
      assert.equal((await unknownTool.json()).error.code, -32602);
    }
    for (const header of [encodedName('different'), '=?base64?b3Blbl9wb3J0YWw=!?=', '=?base64?/w==?=']) {
      const badName = await modernPost('tools/call', { name: 'open_portal' }, { 'mcp-name': header });
      assert.equal(badName.status, 400);
      assert.equal((await badName.json()).error.code, -32020);
    }
    assert.equal((await post(rpc('tools/list', { padding: 'x'.repeat(65536) }))).status, 413);
    assert.deepEqual(files(), before);
  } finally {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
}
main().catch(err => { console.error(err); process.exitCode = 1; });
