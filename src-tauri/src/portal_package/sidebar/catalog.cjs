'use strict';
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const catalog = require('./catalog.json');
const view = readFileSync(join(__dirname, 'view.html'), 'utf8');
const { MODERN, DEFAULT_LEGACY, SUPPORTED_VERSIONS, object:isPlainObject } = rpc;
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
  return rpc.session({
    serverInfo, capabilities, cacheable:cacheableMethods, version:negotiatedVersion,
    serve:(method,params)=>serve(method,params,account,routes),
  });
}

module.exports = { MODERN, DEFAULT_LEGACY, SUPPORTED_VERSIONS, createSession, rpc };
