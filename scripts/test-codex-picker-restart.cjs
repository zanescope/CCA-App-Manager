// SPDX-License-Identifier: AGPL-3.0-only
'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { verifyPickerRestart } = require('./verify-codex-picker-restart.cjs');

function fixture() {
  const choice = { model: 'test-model', effort: 'high' };
  const history = { ...choice, count: 8, signature: 'history', prefix: true, last: 'completed' };
  const wire = { ...choice, good: true, group: 1 };
  const native = { ...choice, same: true, source: 'native' };
  const event = (event, data) => ({ event, data });
  const resume = event('resume-reply', { ...choice, correct: true, id: 'fixture' });
  const before = [
    resume, event('pick-ready', {slot:1}), event('binding', { model: choice.model, slot: 1 }),
    event('ingress', { ...native, op: 'thread/settings/update' }),
    event('ingress', { ...native, op: 'turn/start' }),
    event('wire', { ...wire, mode: 'menu' }), event('frame', 'before'),
    event('session', { ...history, label: 'selected' }), event('selected', { ...choice, slot: 1 }),
  ];
  const after = [
    event('ingress', { source: 'native', op: 'thread/resume' }), structuredClone(resume),
    event('native-ok', true), event('frame', 'resume'), event('test-rpc', 'thread/read'),
    event('session', { ...history, label: 'restart' }),
    event('test-rpc', 'turn/start'), event('ingress', { source: 'control', same: true, op: 'turn/start' }),
    event('wire', { ...wire, mode: 'probe' }), event('frame', 'probe'), event('test-rpc', 'thread/read'),
    event('session', { ...history, count: 9, label: 'probe' }), event('probe-ok', true),
  ];
  return { before, after };
}

test('pairs a native menu selection with unforced continuation of the same thread', () => {
  const { before, after } = fixture();
  after.push({ event: 'wire', data: { mode: 'menu' } });
  assert.equal(verifyPickerRestart(before, after).continuedTurns, 9);
});

const get = (rows, event) => rows.find(r => r.event === event).data;

test('retains the group when the user picks another model under the same key', () => {
  const { before, after } = fixture();
  const initial = structuredClone(before.find(r => r.event === 'ingress'));
  initial.data.model = 'first-model';
  get(before, 'binding').model = initial.data.model;
  before.splice(before.findIndex(r => r.event === 'binding') + 1, 0, initial);
  assert.equal(verifyPickerRestart(before, after).model, 'test-model');
});

for (const [name, change] of Object.entries({
  'same wrong effort on both requests': (b, a) => {
    get(b, 'wire').effort = get(a, 'wire').effort = 'low';
  },
  'programmatic settings in place of native selection': b => { get(b, 'ingress').source = 'control'; },
  'test-initiated recovery': (_, a) => a.unshift({event:'test-rpc', data:'thread/resume'}),
  'probe before recovery': (_, a) => a.unshift({event:'test-rpc', data:'thread/read'}),
  'different thread': (_, a) => { get(a, 'resume-reply').id = 'other'; },
  'altered history with unchanged count': (_, a) => { get(a, 'session').signature = 'other'; },
  'forced nested effort': (_, a) => { a.findLast(x => x.event === 'ingress').data.nestedEffort = 'high'; },
  'forced model': (_, a) => { a.findLast(x => x.event === 'ingress').data.model = 'test-model'; },
  'duplicate first request': (_, a) => a.splice(-1, 0, {event:'wire', data:get(a, 'wire')}),
  'wrong group': (_, a) => { get(a, 'wire').group = 0; },
  'binding from an unselected model': b => { get(b, 'binding').model = 'other'; },
  'wrong initial key': b => { get(b, 'binding').slot = 0; },
  'wrong effort': (_, a) => { get(a, 'wire').effort = 'low'; },
  'missing pre-send frame': (_, a) => a.splice(a.findIndex(x => x.event === 'frame'), 1),
})) {
  test('rejects ' + name, () => {
    const { before, after } = fixture();
    change(before, after);
    assert.throws(() => verifyPickerRestart(before, after), assert.AssertionError);
  });
}
