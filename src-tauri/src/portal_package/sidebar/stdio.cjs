'use strict';
const { createInterface } = require('node:readline');
const { createSession } = require('./catalog.cjs');
const dispatch = createSession();
createInterface({ input: process.stdin, crlfDelay: Infinity }).on('line', line => {
  let response;
  try {
    response = dispatch(JSON.parse(line));
  } catch {
    response = { jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } };
  }
  if (response !== undefined) process.stdout.write(JSON.stringify(response) + '\n');
});
