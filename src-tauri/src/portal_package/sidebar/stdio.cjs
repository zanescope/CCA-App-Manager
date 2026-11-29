'use strict';
const { createInterface } = require('node:readline');
const { createSession } = require('./catalog.cjs');
const catalog = require('./catalog.json');
const account = catalog.client === 'codex' && catalog.bridgeId ? require('./account.cjs') : null;
const dispatch = createSession(undefined, account);
const write = response => process.stdout.write(JSON.stringify(response) + '\n');
createInterface({ input: process.stdin, crlfDelay: Infinity }).on('line', line => {
  let response;
  try {
    const request = JSON.parse(line);
    response = dispatch(request);
    if (response?.result && request.method === 'tools/call' && account && request.params.name === account.tool.name) {
      account.read(catalog.bridgeId, account.intent(request.params.arguments)).then(projection => {
        response.result._meta = { ...response.result._meta, 'cca/portalAccount': projection };
        write(response);
      });
      return;
    }
  } catch {
    response = { jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } };
  }
  if (response !== undefined) write(response);
});
