'use strict';
const { createInterface } = require('node:readline');
const { createSession } = require('./catalog.cjs');
const catalog = require('./catalog.json');
const account = catalog.client === 'codex' && catalog.bridgeId ? require('./account.cjs') : null;
const statusPage = account ? require('./status-page.cjs').createStatusPage(catalog, account.hasLiveManager) : null;
const dispatch = createSession(undefined, account, statusPage);
const write = response => process.stdout.write(JSON.stringify(response) + '\n');
createInterface({ input: process.stdin, crlfDelay: Infinity }).on('line', line => {
  let response;
  try {
    const request = JSON.parse(line);
    response = dispatch(request);
    if (response?.result && request.method === 'tools/call' && account && request.params.name === account.tool.name) {
      account.read(catalog.bridgeId, account.intent(request.params.arguments)).then(reply => {
        response.result._meta = { ...response.result._meta, 'cca/portalAccount': reply?.value ?? null,
          'cca/portalSession': reply?.session ?? null, 'cca/statusPageViaTool': process.platform === 'win32' };
        write(response);
      });
      return;
    }
    if (response?.result && request.method === 'tools/call' && statusPage && request.params.name === statusPage.tool.name) {
      statusPage.open().then(outcome => {
        response.result._meta = { ...response.result._meta, 'cca/statusPage': outcome };
        if (outcome !== 'dispatched') response.result.isError = true;
        write(response);
      });
      return;
    }
  } catch {
    response = { jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } };
  }
  if (response !== undefined) write(response);
});
