'use strict';
const { createInterface } = require('node:readline');
const { createSession } = require('./catalog.cjs');
const catalog = require('./catalog.json');
const MAX_LINE_BYTES = 65536;
const local = catalog.client === 'codex' && catalog.bridgeId;
const account = local && catalog.accountStatusUrl ? require('./account.cjs') : null;
const routes = local ? require('./navigation.cjs').createNavigation(catalog) : [];
const hasStatusPageTool = routes.some(r => r.tool.name === 'open_codex_status_page');
const dispatch = createSession(undefined, account, routes);
const write = response => process.stdout.write(JSON.stringify(response) + '\n');
createInterface({ input: process.stdin, crlfDelay: Infinity }).on('line', line => {
  if (Buffer.byteLength(line, 'utf8') > MAX_LINE_BYTES) {
    write({ jsonrpc: '2.0', id: null, error: { code: -32600, message: 'Invalid request' } });
    return;
  }
  let request;
  try {
    request = JSON.parse(line);
  } catch {
    write({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } });
    return;
  }
  let response;
  try {
    response = dispatch(request);
    if (response?.result && request.method === 'tools/call' && account && request.params.name === account.tool.name) {
      account.read(catalog.bridgeId, account.intent(request.params.arguments)).then(reply => {
        response.result._meta = {
          ...response.result._meta,
          'cca/portalAccount': reply?.value ?? null,
          'cca/portalSession': reply?.session ?? null,
          'cca/statusPageViaTool': hasStatusPageTool,
        };
        write(response);
      }).catch(() => {
        response.result._meta = {
          ...response.result._meta,
          'cca/portalAccount': null,
          'cca/portalSession': null,
          'cca/statusPageViaTool': hasStatusPageTool,
        };
        write(response);
      });
      return;
    }
    const route = response?.result && request.method === 'tools/call' && routes.find(r => r.tool.name === request.params.name);
    if (route) {
      route.open().then(outcome => {
        response.result._meta = { ...response.result._meta, [route.receipt]: outcome };
        if (outcome !== 'dispatched') response.result.isError = true;
        write(response);
      }).catch(() => {
        response.result._meta = { ...response.result._meta, [route.receipt]: 'failed' };
        response.result.isError = true;
        write(response);
      });
      return;
    }
  } catch {
    response = {
      jsonrpc: '2.0',
      id: typeof request?.id === 'string' || Number.isSafeInteger(request?.id) ? request.id : null,
      error: { code: -32603, message: 'Internal error' },
    };
  }
  if (response !== undefined) write(response);
});
