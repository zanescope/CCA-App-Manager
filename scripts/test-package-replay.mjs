// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import {test} from 'node:test';
import {resolve} from 'node:path';
import {options, verifyOutput, verifyRows} from './replay-packages.mjs';

const input = ['--input', 'samples'];
const run = (track, env, args = []) =>
  options(['--track', track, ...input, ...args], env);
const custom = {CCA_FLAVOR_CONFIG: 'config.json'};

test('an external build can never run the default track, even with an empty value', () => {
  assert.equal(run('default', {}).track, 'default');
  for (const value of ['', '   ', 'config.json']) {
    assert.throws(() => run('default', {CCA_FLAVOR_CONFIG: value}), /CCA_FLAVOR_CONFIG/);
  }
  for (const env of [{}, {CCA_FLAVOR_CONFIG: ''}, {CCA_FLAVOR_CONFIG: '  '}]) {
    assert.throws(() => run('configured', env), /CCA_FLAVOR_CONFIG/);
  }
  const selection = run('configured', custom, ['--client', 'claude']);
  assert.equal(selection.config, resolve(custom.CCA_FLAVOR_CONFIG));
  assert.equal(selection.client, 'claude');
  assert.equal(selection.input, resolve('samples'));
});

test('unknown, incomplete or contradictory replay options fail closed', () => {
  for (const args of [[], input, ['--track', 'configured'], ['--track', 'fixture', ...input]]) {
    assert.throws(() => options(args, {}));
  }
  for (const args of [['--client', 'typo'], ['--client'], ['--input', 'other'], ['--unknown', 'bad']]) {
    assert.throws(() => run('default', {}, args));
  }
});

function matrix(track) {
  const rows = [];
  for (const app of ['codex', 'claude', 'antigravity']) {
    for (let n = 1; n <= 5; n++) {
      for (const locale of ['zh-CN', 'zh-TW', 'zh-HK']) {
        rows.push({app, track, version: `1.2.${n}`, locale, schema: 1, policyChecked: true,
          portalInstalled: track === 'configured', backup: 'verified-official-baseline',
          baseline: 'VerifiedOfficialBaseline', entries: 4, secondaryEntries: app === 'claude' ? 2 : 0,
          languageHeader: (track === 'configured' ? 'f' : 'a').repeat(64),
          controlHeader: 'e'.repeat(64), changed: ['main'], added: [], controlOnly: [], controlEntries: 4,
          header: 'a'.repeat(64), restored: 'b'.repeat(64), exe: 'c'.repeat(64)});
      }
    }
  }
  return rows;
}

test('require five distinct versions with three unique locales per requested app', () => {
  const rows = matrix('default');
  verifyRows(rows, 'default');
  verifyRows(rows.slice(0, 15), 'default', 'codex');
  assert.throws(() => verifyRows([{...rows[0], header: 'e'.repeat(64)}, ...rows.slice(1)], 'default'));
  assert.throws(() => verifyRows([{...rows[0], portalInstalled: true}, ...rows.slice(1)], 'default'));
  for (const bad of [[], rows.slice(1), [...rows, rows[0]], [rows[1], ...rows.slice(1)], rows.slice(0, 15)]) {
    assert.throws(() => verifyRows(bad, 'default'));
  }
  assert.throws(() => verifyRows(rows.slice(0, 15), 'default', 'claude'));
});

test('mixed tracks, missing native policy checks, failed restore evidence and unknown baselines are not successful replays', () => {
  const rows = matrix('configured');
  verifyRows(rows, 'configured');
  for (const mismatch of [
    {track: 'fixture'}, {track: 'default'}, {schema: 2}, {backup: 'unverified'}, {exe: ''},
    {locale: 'en'}, {version: ''}, {policyChecked: false}, {portalInstalled: false},
    {restored: 'incomplete'}, {header: null}, {app: 'other'}, {baseline: 'unknown'},
    {exe: 'd'.repeat(64)}, {restored: 'd'.repeat(64)}, {header: 'f'.repeat(64)},
    {header: 'e'.repeat(64)}, {entries: 0}, {controlOnly: ['main']}, {changed: []},
  ]) {
    assert.throws(() => verifyRows([{...rows[0], ...mismatch}, ...rows.slice(1)], 'configured'));
  }
});

test('zero matched tests or partial output cannot pass', () => {
  const rows = matrix('configured').map(row => JSON.stringify(row)).join('\n');
  const ok = 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;';
  assert.throws(() => verifyOutput(rows + '\n' + ok.replace('1 passed', '0 passed'), 'configured'));
  assert.throws(() => verifyOutput(ok, 'configured'));
  assert.equal(verifyOutput(rows + '\n' + ok, 'configured').length, 45);
});
