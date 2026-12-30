// SPDX-License-Identifier: AGPL-3.0-only
// Offline Windows acceptance. Never auto-clear a caller's external configuration.
import {spawnSync} from 'node:child_process';
import {statSync} from 'node:fs';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {parseArgs} from 'node:util';

const clients = ['codex', 'claude', 'antigravity'];
const locales = ['zh-CN', 'zh-TW', 'zh-HK'];
const target = 'commands::package_replay::embedded_policy_and_package_matrix';
const workspace = fileURLToPath(new URL('../', import.meta.url));

export function options(args, env) {
  const {values, tokens} = parseArgs({args, tokens: true,
    options: {track: {type: 'string'}, input: {type: 'string'}, client: {type: 'string'}}});
  const {track, input, client} = values;
  if (tokens.length !== Object.keys(values).length ||
      !['default', 'configured'].includes(track) || !input?.trim() ||
      (client !== undefined && !clients.includes(client))) {
    throw new Error('Expected --track default|configured --input <directory> [--client codex|claude|antigravity]');
  }
  const config = env.CCA_FLAVOR_CONFIG;
  if (track === 'default' ? config !== undefined : !config?.trim()) {
    throw new Error('CCA_FLAVOR_CONFIG must be unset for default and set to a file for configured');
  }
  return {track, client, input: resolve(input), config: config && resolve(config)};
}

export function verifyRows(rows, track, client) {
  const expected = client ? [client] : clients;
  const releases = new Map(expected.map(id => [id, new Map()]));
  for (const row of rows) {
    const versions = releases.get(row.app);
    const configured = track === 'configured';
    const digests = [row.header, row.restored, row.exe, row.controlHeader, row.languageHeader];
    if (!versions || typeof row.version !== 'string' || !row.version.trim() ||
        !locales.includes(row.locale) || row.track !== track || row.policyChecked !== true ||
        row.portalInstalled !== configured || row.baseline !== 'VerifiedOfficialBaseline' ||
        row.schema !== 1 || row.backup !== 'verified-official-baseline' ||
        !digests.every(hash => typeof hash === 'string' && /^[a-f0-9]{64}$/.test(hash))) {
      throw new Error('Invalid replay receipt or policy');
    }
    if (![row.added, row.changed, row.controlOnly].every(Array.isArray) ||
        !Number.isSafeInteger(row.entries) || row.entries <= 0 ||
        !Number.isSafeInteger(row.controlEntries) || row.controlEntries <= 0 ||
        row.entries !== row.controlEntries + row.added.length - row.controlOnly.length ||
        row.header === row.controlHeader || (row.header === row.languageHeader) === configured ||
        (configured && (!row.changed.length || row.controlOnly.length))) {
      throw new Error('Replay content does not match the selected track');
    }
    const seen = versions.get(row.version) ?? {locales: new Set(), stock: row.restored, host: row.exe};
    if (seen.stock !== row.restored || seen.host !== row.exe) throw new Error('Inconsistent release identity');
    if (seen.locales.has(row.locale)) throw new Error('Duplicate replay receipt');
    seen.locales.add(row.locale);
    versions.set(row.version, seen);
  }
  for (const versions of releases.values()) {
    if (versions.size !== 5 || [...versions.values()].some(seen => seen.locales.size !== locales.length)) {
      throw new Error('Incomplete five-version replay');
    }
  }
}

export function verifyOutput(output, track, client) {
  if (!/^test result: ok\. 1 passed; 0 failed; 0 ignored;/m.test(output)) {
    throw new Error('The requested Rust test did not run exactly once');
  }
  const rows = output.split(/\r?\n/).filter(line => line.startsWith('{')).map(line => JSON.parse(line));
  verifyRows(rows, track, client);
  return rows;
}

function main() {
  const {track, input, client, config} = options(process.argv.slice(2), process.env);
  if (process.platform !== 'win32') throw new Error('The signed Windows fixtures require Windows');
  if (!statSync(input).isDirectory()) throw new Error('Missing replay directory');
  if (config && !statSync(config).isFile()) throw new Error('Invalid CCA_FLAVOR_CONFIG');
  const env = {...process.env, CCA_REPLAY_INPUT: input, CCA_REPLAY_TRACK: track};
  if (config) env.CCA_FLAVOR_CONFIG = config;
  if (client) env.CCA_REPLAY_CLIENT = client;
  else delete env.CCA_REPLAY_CLIENT;
  const result = spawnSync('cargo', ['test', '--locked', '--release', '-p', 'cca-app-manager',
    '--lib', '--features', 'traditional', '--color', 'never', '--', '--exact', target, '--nocapture',
    '--test-threads=1'], {cwd: workspace, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit']});
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error('Desktop package replay failed');
  const rows = verifyOutput(result.stdout, track, client);
  for (const row of rows) console.log(JSON.stringify(row));
  console.error('Verified %d %s package replays', rows.length, track);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
