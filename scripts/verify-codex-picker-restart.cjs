// SPDX-License-Identifier: AGPL-3.0-only
// Offline check for the isolated Codex desktop harness. Supply the final
// pre-quit log and the next launch log. The rendered labels still require
// comparison of the captured frames; a successful wire check cannot prove UI.
'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');

function verifyPickerRestart(before, after) {
  const all = (rows, name) => rows.filter(r => r.event === name).map(r => r.data);
  const one = (rows, name) => {
    const values = all(rows, name);
    assert.equal(values.length, 1, 'expected one ' + name);
    return values[0];
  };
  const index = (rows, name) => {
    const i = rows.findIndex(r => r.event === name);
    assert(i >= 0, 'missing ' + name);
    return i;
  };
  const matches = (actual, wanted, label) => {
    assert.equal(actual.model, wanted.model, label + ' model');
    assert.equal(actual.effort, wanted.effort, label + ' effort');
  };
  const session = (rows, label) => {
    const value = all(rows, 'session').find(s => s.label === label);
    assert(value?.prefix && value.last === 'completed', 'invalid history at ' + label);
    return value;
  };
  // A later pick in the same process belongs to the next pair, never to
  // the startup being verified here.
  const boot = after.slice(0, index(after, 'probe-ok') + 1);
  for (const rows of [before, boot]) {
    assert(!rows.some(r => ['failed', 'error', 'gone', 'record-error'].includes(r.event)));
    assert(all(rows, 'test-rpc').every(op => op === 'thread/read' || op === 'turn/start'),
      'test harness changed settings or initiated recovery');
    assert(!all(rows, 'ingress').some(r => r.source === 'control' && r.op !== 'turn/start'));
  }
  const menu = before.slice(index(before, 'pick-ready'));
  const frames = all(menu, 'frame');
  const finalFrame = frames.findLast(name => name === 'before' || /^pick\d+$/.test(name));
  assert(finalFrame, 'missing selection frame');
  const chosen = session(menu, finalFrame === 'before' ? 'selected' : finalFrame);
  const commands = all(menu, 'ingress');
  const setting = commands.findLast(r => r.op === 'thread/settings/update');
  const turn = commands.findLast(r => r.op === 'turn/start');
  assert(setting?.same && setting.source === 'native' && turn?.same && turn.source === 'native',
    'native menu selection and native send required');
  assert(commands.indexOf(setting) < commands.indexOf(turn));
  matches(setting, chosen, 'menu');
  matches(turn, chosen, 'send');
  const wire = all(menu, 'wire').at(-1);
  assert(wire?.mode === 'menu' && wire.good && wire.model === chosen.model);
  // Only the Sol profile tested here has a confirmed Ultra-to-max mapping.
  const expected = chosen.model === 'gpt-6-sol' && chosen.effort === 'ultra' ? 'max' : chosen.effort;
  assert(expected && wire.effort === expected, 'menu effort differs from the outgoing request');
  assert(Number.isInteger(wire.group) && wire.group >= 0, 'missing key group');
  const binding = all(menu, 'binding').at(-1);
  // The provider is bound once per key. The user may then move to a
  // different model in that group without another thread/resume.
  assert(binding && binding.slot === wire.group, 'wrong binding');
  assert(commands.some(r => r.same && r.source === 'native' &&
    r.op === 'thread/settings/update' && r.model === binding.model), 'unrelated binding');
  assert.equal(one(menu, 'pick-ready').slot, wire.group);
  assert(all(menu, 'test-rpc').every(op => op === 'thread/read'));

  const original = all(before, 'resume-reply')[0];
  const resumed = all(boot, 'resume-reply')[0];
  assert(original?.correct && original.id && resumed?.correct && resumed.id === original.id,
    'different thread');
  assert.equal(all(boot, 'ingress').find(r => r.op === 'thread/resume')?.source, 'native');
  assert(index(boot, 'native-ok') < index(boot, 'test-rpc'), 'premature test request');
  assert(index(boot, 'frame') < index(boot, 'test-rpc') && all(boot, 'frame')[0] === 'resume');
  assert.deepEqual(all(boot, 'test-rpc'), ['thread/read', 'turn/start', 'thread/read']);
  assert(!all(boot, 'ingress').some(r => r.op.endsWith('settings/update')));
  const sends = all(boot, 'ingress').filter(r => r.op === 'turn/start');
  assert(sends.length === 1 && sends[0].same && sends[0].source === 'control');
  for (const field of ['model', 'effort', 'nestedModel', 'nestedEffort']) {
    assert(sends[0][field] == null, 'probe forced ' + field);
  }
  const restored = session(boot, 'restart');
  const continued = session(boot, 'probe');
  matches(resumed, chosen, 'native resume');
  matches(restored, chosen, 'history');
  matches(continued, chosen, 'continued session');
  assert.equal(restored.count, chosen.count);
  assert(chosen.signature && restored.signature === chosen.signature, 'history changed');
  assert.equal(continued.count, chosen.count + 1);
  const probe = one(boot, 'wire');
  assert(probe.mode === 'probe' && probe.good);
  matches(probe, wire, 'wire');
  assert.equal(probe.group, wire.group, 'wrong key group');
  assert(all(boot, 'frame').includes('probe'));
  return { model: chosen.model, effort: chosen.effort, parameter: wire.effort,
    group: wire.group + 1, restoredTurns: chosen.count, continuedTurns: continued.count };
}

module.exports = { verifyPickerRestart };
if (require.main === module) {
  const inputs = process.argv.slice(2);
  assert(inputs.length >= 2, 'usage: node scripts/verify-codex-picker-restart.cjs BEFORE.log AFTER.log [...]');
  const read = file => fs.readFileSync(file, 'utf8').trim().split(/\r?\n/).map(JSON.parse);
  let before = read(inputs[0]);
  for (const file of inputs.slice(1)) {
    const after = read(file);
    console.log(JSON.stringify(verifyPickerRestart(before, after)));
    before = after;
  }
}
