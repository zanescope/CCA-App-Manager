// SPDX-License-Identifier: AGPL-3.0-only
import {readFileSync} from 'node:fs';
import {verifyPair} from './replay-receipts.mjs';

const [first, second, ...rest] = process.argv.slice(2);
if (!first || !second || rest.length) throw new Error('Supply default and configured JSONL files');
const load = name => readFileSync(name, 'utf8').trim().split(/\r?\n/).map(line => JSON.parse(line));
const defaults = load(first);
verifyPair(defaults, load(second));
console.log('Verified %d matching desktop replay pairs', defaults.length);
