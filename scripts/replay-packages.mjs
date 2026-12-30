// SPDX-License-Identifier: AGPL-3.0-only
// The two desktop tracks never fall back to the historical example policy.
import {spawnSync} from 'node:child_process';
import {createHash, randomBytes} from 'node:crypto';
import {lstatSync, readFileSync, realpathSync, readdirSync, statSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {parseArgs} from 'node:util';
import {clients, target, tracks, verifyOutput} from './replay-receipts.mjs';

export {verifyRows, verifyOutput, verifyPair} from './replay-receipts.mjs';
const workspace = fileURLToPath(new URL('../', import.meta.url));

function samePath(a, b) {
  if (!a.trim()) return false;
  return process.platform === 'win32'
    ? resolve(a).toLowerCase() === resolve(b).toLowerCase()
    : resolve(a) === resolve(b);
}

export function options(args, env) {
  const {values, tokens} = parseArgs({args, tokens: true,
    options: {track: {type: 'string'}, input: {type: 'string'}, client: {type: 'string'}}});
  const {track, input, client} = values;
  if (tokens.length !== Object.keys(values).length || !tracks.includes(track) || !input?.trim() ||
      (client !== undefined && !clients.includes(client))) {
    throw new Error('Expected --track default|configured --input <directory> [--client codex|claude|antigravity]');
  }
  const config = env.CCA_FLAVOR_CONFIG;
  if (track === 'default' ? config !== undefined : !config?.trim()) {
    throw new Error('CCA_FLAVOR_CONFIG must be unset for default and set to a file for configured');
  }
  if ((env.CCA_REPLAY_TRACK !== undefined && env.CCA_REPLAY_TRACK !== track) ||
      (env.CCA_REPLAY_CLIENT !== undefined && env.CCA_REPLAY_CLIENT !== client) ||
      (env.CCA_REPLAY_INPUT !== undefined && !samePath(env.CCA_REPLAY_INPUT, input))) {
    throw new Error('Conflicting CCA_REPLAY environment and command arguments');
  }
  return {track, client, input: resolve(input), config: config && resolve(config)};
}

export function inventoryAt(input, client) {
  const inventory = new Map();
  for (const name of readdirSync(input).filter(n => n.endsWith('.result.json')).sort()) {
    const path = join(input, name);
    const info = lstatSync(path);
    if (!info.isFile() || info.size > 1024 * 1024) throw new Error('Invalid fixture index');
    const row = JSON.parse(readFileSync(path, 'utf8'));
    if (!clients.includes(row.app)) throw new Error('Unexpected fixture client');
    if (client && row.app !== client) continue;
    const key = JSON.stringify([row.app, row.version]);
    if (inventory.has(key)) throw new Error('Duplicate fixture release');
    inventory.set(key, row);
  }
  for (const app of client ? [client] : clients) {
    if ([...inventory.values()].filter(row => row.app === app).length !== 5) {
      throw new Error('Expected five distinct fixture releases per client');
    }
  }
  return inventory;
}

function sourceDigest(config) {
  if (!config) return undefined;
  const info = statSync(config);
  if (!info.isFile() || info.size > 1024 * 1024) throw new Error('Invalid CCA_FLAVOR_CONFIG');
  return createHash('sha256').update(readFileSync(config)).digest('hex');
}

function main() {
  const {track, input, client, config} = options(process.argv.slice(2), process.env);
  if (process.platform !== 'win32') throw new Error('The signed Windows fixtures require Windows');
  const source = sourceDigest(config);
  const inventory = inventoryAt(input, client);
  const runId = randomBytes(16).toString('hex');
  // Windows treats environment names case-insensitively, unlike a spread object.
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) =>
    !/^(?:CCA_REPLAY_(INPUT|CLIENT|TRACK|RUN_ID)|CCA_FLAVOR_CONFIG)$/i.test(name)));
  Object.assign(env, {CCA_REPLAY_INPUT: input, CCA_REPLAY_TRACK: track, CCA_REPLAY_RUN_ID: runId});
  if (config) env.CCA_FLAVOR_CONFIG = config;
  if (client) env.CCA_REPLAY_CLIENT = client;
  const result = spawnSync('cargo', ['test', '--locked', '--release', '-p', 'cca-app-manager',
    '--lib', '--features', 'traditional', '--color', 'never', '--', '--exact', target, '--nocapture',
    '--test-threads=1'], {cwd: workspace, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit']});
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error('Desktop package replay failed');
  if (source !== sourceDigest(config) ||
      JSON.stringify([...inventory]) !== JSON.stringify([...inventoryAt(input, client)])) {
    throw new Error('Inputs changed during replay');
  }
  const rows = verifyOutput(result.stdout, track, client, runId, inventory);
  for (const row of rows) console.log(JSON.stringify(row));
  console.error('Verified %d %s package replays', rows.length, track);
}

if (import.meta.main ?? (process.argv[1] && samePath(realpathSync(process.argv[1]), fileURLToPath(import.meta.url)))) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
