"use strict";
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { readFileSync } = require("node:fs");
const { join, resolve } = require("node:path");

const directory = resolve(process.argv[2]);
const manifest = JSON.parse(readFileSync(join(directory, "manifest.json"), "utf8"));
const prompt = manifest.prompts[0];
assert.equal(prompt.name, "cca-portal");
const serverInfo = { name: manifest.name, version: manifest.version };
const capabilities = { prompts: {} };
const promptList = [{ name: prompt.name, description: prompt.description }];
const messages = [{ role: "user", content: { type: "text", text: prompt.text } }];
const modern = "2026-07-28";
const legacy = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const protocolField = "io.modelcontextprotocol/protocolVersion";
const capabilitiesField = "io.modelcontextprotocol/clientCapabilities";
const meta = { [protocolField]: modern, [capabilitiesField]: {} };

// Each invocation starts the exact entry point declared by the exported manifest.
function exchange(requests) {
  const wire = requests.map(request => JSON.stringify({ jsonrpc: "2.0", ...request })).join("\n");
  const run = spawnSync(process.execPath, [join(directory, manifest.server.entry_point)], {
    cwd: directory, input: wire + "\n", encoding: "utf8", timeout: 15000, windowsHide: true,
  });
  if (run.error) throw run.error;
  assert.equal(run.status, 0, run.stderr);
  const replies = run.stdout.trim().split("\n").map(line => JSON.parse(line));
  assert.deepEqual(replies.map(r => r.id), requests.filter(r => r.id !== undefined).map(r => r.id));
  for (const reply of replies) assert.equal(reply.jsonrpc, "2.0");
  return replies;
}

const [discover, listing, get, badVersion, noVersion, noCaps, badCursor, badArgs, tools] = exchange([
  { id: 1, method: "server/discover", params: { _meta: meta } },
  { id: 2, method: "prompts/list", params: { _meta: meta } },
  { id: 3, method: "prompts/get", params: { name: prompt.name, _meta: meta } },
  { id: 4, method: "server/discover", params: { _meta: { ...meta, [protocolField]: "unknown" } } },
  { id: 5, method: "server/discover", params: { _meta: { [capabilitiesField]: {} } } },
  { id: 6, method: "prompts/list", params: { _meta: { [protocolField]: modern } } },
  { id: 7, method: "prompts/list", params: { _meta: meta, cursor: "unknown" } },
  { id: 8, method: "prompts/get", params: { _meta: meta, name: prompt.name, arguments: { url: "x" } } },
  { id: 9, method: "tools/call", params: { _meta: meta, name: "open_url" } },
]);
for (const reply of [discover, listing, get]) {
  assert.equal(reply.result.resultType, "complete");
  assert.deepEqual(reply.result._meta, { "io.modelcontextprotocol/serverInfo": serverInfo });
}
for (const reply of [discover, listing]) {
  assert.ok(Number.isSafeInteger(reply.result.ttlMs) && reply.result.ttlMs >= 0, "required cache ttlMs");
  assert.equal(reply.result.cacheScope, "public");
}
assert.deepEqual(discover.result.supportedVersions, [modern, ...legacy]);
assert.deepEqual(discover.result.capabilities, capabilities);
assert.deepEqual(listing.result.prompts, promptList);
assert.deepEqual(get.result.messages, messages);
assert.equal(get.result.ttlMs, undefined);
assert.equal(get.result.cacheScope, undefined);
assert.equal(badVersion.error.code, -32022);
assert.deepEqual(badVersion.error.data, { supported: [modern, ...legacy], requested: "unknown" });
for (const reply of [noVersion, noCaps, badCursor, badArgs]) assert.equal(reply.error.code, -32602);
assert.equal(tools.error.code, -32601);
for (const reply of [badVersion, noVersion, noCaps, badCursor, badArgs, tools]) {
  assert.equal(reply.result, undefined);
}

for (const version of legacy) {
  const initialize = { protocolVersion: version, clientInfo: { name: "test", version: "1" }, capabilities: {} };
  const [modernBefore, early, init, list, modernAfter, repeated, read, extra, unavailable] = exchange([
    { id: 0, method: "prompts/list", params: { _meta: meta } },
    { id: 1, method: "prompts/list" },
    { id: 2, method: "initialize", params: initialize },
    { method: "notifications/initialized" },
    { id: 3, method: "prompts/list" },
    { id: "modern", method: "server/discover", params: { _meta: meta } },
    { id: "duplicate", method: "initialize", params: initialize },
    { id: 4, method: "prompts/get", params: { name: prompt.name } },
    { id: 5, method: "prompts/get", params: { name: prompt.name, arguments: { url: "x" } } },
    { id: 6, method: "tools/call", params: { name: "open_url" } },
  ]);
  assert.deepEqual(modernBefore.result, listing.result);
  assert.equal(early.error.code, -32600);
  assert.deepEqual(init.result, { protocolVersion: version, capabilities, serverInfo });
  assert.deepEqual(list.result, { prompts: promptList });
  assert.deepEqual(modernAfter.result, discover.result);
  assert.equal(repeated.error.code, -32602);
  assert.deepEqual(read.result, { messages });
  assert.equal(extra.error.code, -32602);
  assert.equal(unavailable.error.code, -32601);
}
