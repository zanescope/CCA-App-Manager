'use strict';
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const catalog = require('./catalog.json');
const view = readFileSync(join(__dirname, 'view.html'), 'utf8');
const MODERN = '2026-07-28';
const DEFAULT_LEGACY = '2025-03-26';
const LEGACY = ['2025-11-25', '2025-06-18', DEFAULT_LEGACY, '2024-11-05'];
const SUPPORTED_VERSIONS = [MODERN, ...LEGACY];
const uri = 'ui://cca-portal/catalog.html';
const serverInfo = { name: catalog.name, version: catalog.version };
const capabilities = { tools: {}, resources: {} };
const cacheableMethods = new Set([
  'server/discover', 'tools/list', 'resources/list', 'resources/read', 'resources/templates/list',
]);
const meta = { ui: { resourceUri: uri }, 'openai/ui': { entrypoints: [{ type: 'global' }] } };
// Claude requires model visibility to list a remote entrypoint. Calling the
// tool only displays a directory; navigation requires a click in the view.
if (catalog.client === 'codex') meta.ui.visibility = ['app'];
// Match registerAppTool's URI metadata for older Claude app renderers.
if (catalog.client === 'claude') meta['ui/resourceUri'] = uri;
const tool = {
  name: 'open_portal', title: catalog.title, description: '展示此发行版的公开服务目录。',
  inputSchema: { type: 'object', properties: {}, additionalProperties: false },
  annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
  _meta: meta,
};
const resource = { uri, name: 'portal-catalog', title: catalog.title, mimeType: 'text/html;profile=mcp-app' };
const resourceMeta = { ui: { csp: { connectDomains: [], resourceDomains: [] } } };
const invalidParams = { error: { code: -32602, message: 'Invalid parameters' } };
const isPlainObject = value => value !== null && typeof value === 'object' && !Array.isArray(value);

function serve(method, params, account, routes) {
  switch (method) {
    case 'tools/list': {
      if (params.cursor != null) return invalidParams;
      const tools = [tool];
      if (account) tools.push(account.tool);
      for (const route of routes) tools.push(route.tool);
      return { result: { tools } };
    }
    case 'tools/call':
      if (account && params.name === account.tool.name) {
        return account.intent(params.arguments) ? { result: { content: [] } } : invalidParams;
      }
      if (routes.some(route => params.name === route.tool.name)) {
        return params.arguments === undefined || (isPlainObject(params.arguments) && Object.keys(params.arguments).length === 0)
          ? { result: { content: [] } } : invalidParams;
      }
      if (params.name !== tool.name || (params.arguments !== undefined &&
        (!isPlainObject(params.arguments) || Object.keys(params.arguments).length))) return invalidParams;
      return { result: { content: [{ type: 'text', text: '已打开服务目录。请选择链接。' }] } };
    case 'resources/list': return params.cursor == null ? { result: { resources: [resource] } } : invalidParams;
    case 'resources/templates/list': return params.cursor == null ? { result: { resourceTemplates: [] } } : invalidParams;
    case 'resources/read':
      if (params.uri !== uri) return { error: { code: -32002, message: 'Unknown resource' } };
      return { result: { contents: [{ uri, mimeType: resource.mimeType, text: view, _meta: resourceMeta }] } };
    default: return { error: { code: -32601, message: 'Method not found' } };
  }
}

function createSession(negotiatedVersion, account, routes = []) {
  let phase = LEGACY.includes(negotiatedVersion) ? 'ready' : 'new';
  return request => {
    if (!isPlainObject(request) || request.jsonrpc !== '2.0' || typeof request.method !== 'string') {
      return { jsonrpc: '2.0', id: null, error: { code: -32600, message: 'Invalid request' } };
    }
    const { id, method, params = {} } = request;
    if (id === undefined) {
      if (phase === 'negotiated' && method === 'notifications/initialized') phase = 'ready';
      return undefined;
    }
    if (typeof id !== 'string' && !Number.isSafeInteger(id)) {
      return { jsonrpc: '2.0', id: null, error: { code: -32600, message: 'Invalid request ID' } };
    }
    const envelope = { jsonrpc: '2.0', id };
    if (!isPlainObject(params)) return { ...envelope, ...invalidParams };
    const requested = params._meta?.['io.modelcontextprotocol/protocolVersion'];
    if (requested !== undefined) {
      if (requested !== MODERN) return { ...envelope, error: { code: -32022, message: 'Unsupported protocol version',
        data: { supported: SUPPORTED_VERSIONS, requested } } };
      if (!isPlainObject(params._meta['io.modelcontextprotocol/clientCapabilities'])) return { ...envelope, ...invalidParams };
      const reply = method === 'server/discover'
        ? { result: { supportedVersions: SUPPORTED_VERSIONS, capabilities } } : serve(method, params, account, routes);
      if (reply.result) {
        reply.result.resultType = 'complete';
        reply.result._meta = { 'io.modelcontextprotocol/serverInfo': serverInfo };
        if (cacheableMethods.has(method)) {
          // All entries are public and identical for every caller of this package.
          reply.result.ttlMs = 60000;
          reply.result.cacheScope = 'public';
        }
      }
      return { ...envelope, ...reply };
    }
    if (method === 'initialize') {
      if ((!negotiatedVersion && phase !== 'new') || typeof params.protocolVersion !== 'string') {
        return { ...envelope, ...invalidParams };
      }
      phase = 'negotiated';
      return { ...envelope, result: { capabilities, serverInfo,
        protocolVersion: LEGACY.includes(params.protocolVersion) ? params.protocolVersion : LEGACY[0] } };
    }
    if (method === 'ping') return { ...envelope, result: {} };
    if (phase !== 'ready') return { ...envelope, error: { code: -32600, message: 'Not initialized' } };
    return { ...envelope, ...serve(method, params, account, routes) };
  };
}

module.exports = { MODERN, DEFAULT_LEGACY, SUPPORTED_VERSIONS, createSession };
