// Drive the exported extension through the VS Code API surface with no browser or network.
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const root = process.argv[2];
const catalog = JSON.parse(fs.readFileSync(path.join(root, "portal.json"), "utf8"));
const script = fs.readFileSync(path.join(root, "statusbar.cjs"), "utf8");
const moduleUnderTest = { exports: {} };
const opened = [], warnings = [], context = { subscriptions: [] };
let setting = false, visible = false, pending, command, change, disposed = 0, accepted = true;
const item = { show() { visible = true; }, hide() { visible = false; }, dispose() { disposed++; } };
const api = {
  StatusBarAlignment: { Right: 2 },
  window: {
    createStatusBarItem(id, side) {
      assert.equal(id, catalog.name);
      assert.equal(side, 2);
      return item;
    },
    showQuickPick(choices) {
      assert.equal(pending, undefined);
      assert.equal(choices[0].description, "service.example");
      return new Promise(resolve => { pending = { choices, resolve }; });
    },
    showWarningMessage(text) { warnings.push(text); },
  },
  workspace: {
    getConfiguration: () => ({ get(key) { assert.equal(key, catalog.setting); return setting; } }),
    onDidChangeConfiguration(callback) { change = callback; return { dispose() { disposed++; } }; },
  },
  commands: { registerCommand(id, callback) {
    assert.equal(id, catalog.command); command = callback; return { dispose() { disposed++; } };
  } },
  Uri: { parse(raw, strict) { assert.equal(strict, true); const url = new URL(raw); return { authority: url.host, toString: () => url.href }; } },
  env: { async openExternal(uri) { opened.push(uri.toString()); return accepted; } },
};
vm.runInNewContext(script, {
  module: moduleUnderTest,
  require(spec) {
    if (spec === "vscode") return api;
    if (spec === "./portal.json") return catalog;
    throw Error("Unexpected dependency " + spec);
  },
});
function toggle(value) {
  setting = value;
  change({ affectsConfiguration(key) { assert.equal(key, catalog.setting); return true; } });
}
function select(mode) {
  const { choices, resolve } = pending;
  pending = undefined;
  if (mode === "genuine") resolve(choices[0]);
  else if (mode === "forged") resolve({ ...choices[0], url: "https://other.invalid" });
  else resolve(undefined);
}
async function test() {
  moduleUnderTest.exports.activate(context);
  assert.equal(item.command, catalog.command);
  assert.equal(visible, false);
  await command("https://other.invalid");
  assert.equal(pending, undefined);
  toggle(true);
  assert.equal(visible, true);
  assert.deepEqual(opened, []);
  let action = command("https://other.invalid");
  await command();
  select("forged");
  await action;
  action = command(); select("cancel"); await action;
  action = command();
  toggle(false); toggle(true);
  select("genuine"); await action;
  assert.deepEqual(opened, []);
  action = command("https://other.invalid"); select("genuine"); await action;
  assert.deepEqual(opened, [catalog.actions[0].url]);
  accepted = false;
  action = command(); select("genuine"); await action;
  assert.equal(warnings.length, 1);
  action = command();
  for (const subscription of context.subscriptions) subscription.dispose();
  select("genuine"); await action;
  await command();
  assert.equal(pending, undefined);
  assert.equal(disposed, 3);
  assert.deepEqual(opened, [catalog.actions[0].url, catalog.actions[0].url]);
}
test().catch(err => { console.error(err); process.exitCode = 1; });
