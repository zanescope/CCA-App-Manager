// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import {test} from 'node:test';
import {resolve} from 'node:path';
import {createHash} from 'node:crypto';
import {options, verifyOutput, verifyRows, verifyPair} from './replay-packages.mjs';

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

const id = track => (track === 'default' ? '3' : '4').repeat(32);
const digest = value => createHash('sha256').update(value).digest('hex');

function outputFor(rows) {
  return ['running 1 test','test commands::package_replay::embedded_policy_and_package_matrix ... ',
    ...rows.map(row => JSON.stringify(row)), 'CCA_REPLAY_COMPLETE ' + rows[0].runId, 'ok', '',
    'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 84 filtered out; finished in 0.01s'].join('\n');
}

function matrix(track) {
  const rows = [];
  for (const app of ['codex', 'claude', 'antigravity']) {
    for (let n = 1; n <= 5; n++) {
      const release = app + '-' + n;
      for (const locale of ['zh-CN', 'zh-TW', 'zh-HK']) {
        const key = release + locale;
        const languageHeader = digest('language' + key);
        rows.push({app, track, version: '1.2.' + n, locale, schema: 1, policyChecked: true,
          runId: id(track), policyDigest: digest(track), packDigest: digest(app + locale),
          backupChecked: true, restoreChecked: true, unchangedEntries: 3,
          portalInstalled: track === 'configured', backup: 'verified-official-baseline',
          baseline: 'VerifiedOfficialBaseline', entries: 4, secondaryEntries: app === 'claude' ? 2 : 0,
          secondaryHeader: app === 'claude' ? digest('secondary'+key) : null,
          ...(app === 'claude' && {'ion-dist.asar':digest('ion'+release)}),
          ...(app === 'codex' && {'webview.asar':digest('webview'+release)}),
          languageHeader, controlHeader: digest('control'+key),
          changed: ['main'], added: [], controlOnly: [], controlEntries: 4,
          header: track === 'default' ? languageHeader : digest('portal'+key),
          restored: digest('stock'+release), exe: digest('exe'+release)});
      }
    }
  }
  return rows;
}

test('require five distinct versions with three unique locales per requested app', () => {
  const rows = matrix('default');
  verifyRows(rows, 'default');
  verifyRows(rows.slice(0, 15), 'default', 'codex');
  assert.throws(() => verifyRows([{...rows[0], header: rows[0].controlHeader}, ...rows.slice(1)], 'default'));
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
    {exe: 'd'.repeat(64)}, {restored: 'd'.repeat(64)}, {header: rows[0].languageHeader},
    {header: rows[0].controlHeader}, {entries: 0}, {controlOnly: ['main']}, {changed: []},
  ]) {
    assert.throws(() => verifyRows([{...rows[0], ...mismatch}, ...rows.slice(1)], 'configured'));
  }
});

test('zero matched tests or partial output cannot pass', () => {
  const valid = outputFor(matrix('configured'));
  const verify = log => verifyOutput(log, 'configured', undefined, id('configured'));
  assert.throws(() => verify(valid.replace('1 passed', '0 passed')));
  assert.throws(() => verify('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;'));
  assert.equal(verify(valid).length, 45);
});

test('conflicting replay selection is rejected even when inherited', () => {
  for (const mismatch of [
    {CCA_REPLAY_TRACK: 'configured'}, {CCA_REPLAY_INPUT: 'other'}, {CCA_REPLAY_CLIENT: 'codex'},
  ]) assert.throws(() => run('default', mismatch));
  assert.equal(run('default', {CCA_REPLAY_INPUT: resolve('samples'), CCA_REPLAY_TRACK: 'default'}).track, 'default');
});

test('one run cannot mix sources, drop a secondary archive or relabel a locale', () => {
  const rows = matrix('configured');
  for (const change of [
    {secondaryEntries: -1}, {secondaryEntries: null}, {secondaryEntries: 5},
    {'ion-dist.asar': '1'.repeat(64)}, {'webview.asar': undefined},
    {languageHeader: rows[0].controlHeader}, {version: '1.2.1 '},
    {changed: [null]}, {changed: ['main','main']}, {changed: ['/bad']},
    {added: ['main'], entries: 5}, {changed: ['m','n','o','p','q']},
    {unexpected: 'data'}, {policyDigest: '7'.repeat(64)}, {runId: '8'.repeat(32)},
    {backupChecked: false}, {restoreChecked: false}, {entries: 5, controlEntries: 5},
  ]) {
    assert.throws(() => verifyRows([{...rows[0], ...change},...rows.slice(1)],'configured'), JSON.stringify(change));
  }
  assert.throws(() => verifyRows([rows[0], {...rows[0], locale:rows[1].locale}, ...rows.slice(2)],'configured'));
  for (const key of ['ion-dist.asar','secondaryEntries','secondaryHeader']) {
    const copy = structuredClone(rows);
    delete copy.find(row=>row.app==='claude')[key];
    assert.throws(() => verifyRows(copy,'configured'));
  }
  assert.throws(() => verifyRows(rows.map(r=>({...r, track:'unknown'})), 'unknown'));
});

test('two contradictory or unrelated Rust summaries cannot certify one run', () => {
  const rows = matrix('configured');
  const valid = outputFor(rows);
  for (const output of [
    valid + '\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;',
    valid + '\ntest result: ok. 1 passed; 0 failed; 0 ignored;',
    valid.replace('commands::package_replay', 'unrelated'),
    valid + '\n  {"track":"default"}',
    valid.replace('running 1 test', 'running 0 tests'),
    valid.replace('0 ignored;', '1 ignored;'),
  ]) assert.throws(() => verifyOutput(output, 'configured', undefined, id('configured')));
});

test('reject stale, incomplete and mixed evidence even with a passing filter', () => {
  const rows = matrix('configured');
  const output = outputFor(rows);
  assert.throws(() => verifyOutput(output, 'configured', undefined, id('default')));
  assert.throws(() => verifyOutput(output.replace('CCA_REPLAY_COMPLETE', 'INCOMPLETE'), 'configured', undefined, id('configured')));
  const inventory = new Map(rows.map(row => [JSON.stringify([row.app, row.version]),
    {asar:row.restored, 'webview.asar':row['webview.asar'], 'ion-dist.asar':row['ion-dist.asar']}]));
  verifyOutput(output, 'configured', undefined, id('configured'), inventory);
  inventory.values().next().value.asar = digest('another release');
  assert.throws(() => verifyOutput(output, 'configured', undefined, id('configured'), inventory));
});

test('paired runs must match all sources and the language layer regardless of order', () => {
  const rows = matrix('default');
  verifyPair(rows, matrix('configured').reverse());
  for (const attr of ['languageHeader','controlHeader','exe','restored','packDigest','webview.asar','secondaryHeader','ion-dist.asar','policyDigest']) {
    const changed = matrix('configured');
    const app = ['ion-dist.asar','secondaryHeader'].includes(attr) ? 'claude' : 'codex';
    for (const r of changed.filter(row => row.app === app)) r[attr] = digest('drift');
    assert.throws(() => verifyPair(rows,changed));
  }
  const ag = matrix('configured');
  ag.find(row => row.app === 'antigravity').controlHeader = digest('different temporary root');
  verifyPair(rows, ag);
});
