// SPDX-License-Identifier: AGPL-3.0-only
// Evidence for one invocation. No stderr matching or trust in Cargo's exit code alone.
export const clients = ['codex', 'claude', 'antigravity'];
export const tracks = ['default', 'configured'];
export const target = 'commands::package_replay::embedded_policy_and_package_matrix';
const locales = ['zh-CN', 'zh-TW', 'zh-HK'];
const fields = new Set([
  'app', 'track', 'version', 'locale', 'schema', 'policyChecked', 'portalInstalled', 'backup',
  'baseline', 'entries', 'unchangedEntries', 'controlEntries', 'secondaryEntries', 'header', 'controlHeader',
  'languageHeader', 'changed', 'added', 'controlOnly', 'restored', 'exe', 'ion-dist.asar',
  'webview.asar', 'secondaryHeader', 'policyDigest', 'runId', 'packDigest', 'backupChecked', 'restoreChecked',
]);
const digest = value => typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);
const count = value => Number.isSafeInteger(value) && value >= 0;
const keyOf = row => JSON.stringify([row.app, row.version]);
const companion = row => row.app === 'claude' ? 'ion-dist.asar' : row.app === 'codex' ? 'webview.asar' : null;

function checkArchive(row, configured) {
  const {added, changed, controlOnly, entries, controlEntries, secondaryEntries} = row;
  for (const name of ['ion-dist.asar', 'webview.asar']) {
    if (Object.hasOwn(row, name) && (name !== companion(row) || !digest(row[name]))) {
      throw new Error('Unexpected companion archive or invalid digest');
    }
  }
  if (!count(secondaryEntries) ||
      (row['ion-dist.asar'] ? !digest(row.secondaryHeader)
        : secondaryEntries !== 0 || row.secondaryHeader !== null)) {
    throw new Error('Invalid secondary projection');
  }
  if (![added, changed, controlOnly].every(Array.isArray)) throw new Error('Missing replay deltas');
  const paths = [...added, ...changed, ...controlOnly];
  if (paths.some(path => typeof path !== 'string' || /[\\:\x00-\x1f]/.test(path) ||
        path.split('/').some(part => !part || part === '.' || part === '..')) ||
      new Set(paths).size !== paths.length ||
      !count(entries) || entries === 0 || !count(controlEntries) || controlEntries === 0 ||
      entries !== controlEntries + added.length - controlOnly.length ||
      !count(row.unchangedEntries) || row.unchangedEntries + changed.length + controlOnly.length !== controlEntries ||
      new Set([row.controlHeader, row.languageHeader]).size !== 2 || row.header === row.controlHeader ||
      (configured ? row.header === row.languageHeader || !changed.length || controlOnly.length
        : row.header !== row.languageHeader || added.length)) {
    throw new Error('Invalid replay deltas or track projection');
  }
}

export function verifyRows(rows, track, client, inventory) {
  if (!tracks.includes(track) || (client !== undefined && !clients.includes(client))) {
    throw new Error('Unknown replay scope');
  }
  const expected = client ? [client] : clients;
  const configured = track === 'configured';
  const releases = new Map(expected.map(id => [id, new Map()]));
  const packs = new Map();
  const identities = new Set();
  if (!Array.isArray(rows) || rows.length !== expected.length * 5 * locales.length) {
    throw new Error('Incomplete five-version replay');
  }
  for (const row of rows) {
    const versions = releases.get(row.app);
    if (!versions || Object.keys(row).some(k => !fields.has(k)) ||
        typeof row.version !== 'string' || !row.version || row.version.trim() !== row.version ||
        /[\x00-\x1f]/.test(row.version) || !locales.includes(row.locale) || row.track !== track ||
        row.policyChecked !== true || row.backupChecked !== true || row.restoreChecked !== true ||
        row.portalInstalled !== configured || row.baseline !== 'VerifiedOfficialBaseline' ||
        row.schema !== 1 || row.backup !== 'verified-official-baseline' ||
        typeof row.runId !== 'string' || !/^[a-f0-9]{32}$/.test(row.runId) ||
        row.runId !== rows[0].runId || row.policyDigest !== rows[0].policyDigest ||
        ![row.header, row.restored, row.exe, row.controlHeader, row.languageHeader,
          row.packDigest, row.policyDigest].every(digest)) {
      throw new Error('Invalid replay identity or policy');
    }
    checkArchive(row, configured);
    const source = inventory?.get(keyOf(row));
    if (inventory && (!source || source.asar !== row.restored ||
        (source['ion-dist.asar'] ?? undefined) !== row['ion-dist.asar'] ||
        (source['webview.asar'] ?? undefined) !== row['webview.asar'])) {
      throw new Error('Receipt does not match the selected inventory');
    }
    const pack = row.app + '/' + row.locale;
    if (packs.has(pack) && packs.get(pack) !== row.packDigest) throw new Error('Pack changed during replay');
    packs.set(pack, row.packDigest);
    if (!versions.has(row.version)) {
      if (identities.has(row.restored)) throw new Error('One archive was counted as multiple releases');
      identities.add(row.restored);
      versions.set(row.version, {locales: new Set(), row});
    }
    const group = versions.get(row.version);
    for (const attr of ['restored', 'exe', 'ion-dist.asar', 'webview.asar']) {
      if (row[attr] !== group.row[attr]) throw new Error('Inconsistent release identity');
    }
    if (group.locales.has(row.locale)) throw new Error('Duplicate replay receipt');
    group.locales.add(row.locale);
  }
  if (new Set(packs.values()).size !== expected.length * locales.length) throw new Error('Reused locale pack');
  for (const versions of releases.values()) {
    if (versions.size !== 5 || [...versions.values()].some(seen => seen.locales.size !== locales.length)) {
      throw new Error('Incomplete five-version replay');
    }
  }
}

export function verifyOutput(output, track, client, runId, inventory) {
  const lines = output.trim().split(/\r?\n/).map(s => s.trim()).filter(Boolean);
  const summary = lines.pop();
  if (!/^test result: ok\. 1 passed; 0 failed; 0 ignored;/.test(summary) ||
      lines.shift() !== 'running 1 test' || lines.shift() !== 'test ' + target + ' ...' ||
      lines.pop() !== 'ok' || lines.pop() !== 'CCA_REPLAY_COMPLETE ' + runId) {
    throw new Error('The selected Rust test did not complete exactly once');
  }
  const rows = lines.map(line => JSON.parse(line));
  verifyRows(rows, track, client, inventory);
  if (rows[0].runId !== runId) throw new Error('Receipt belongs to another invocation');
  return rows;
}

export function verifyPair(defaults, configured, client) {
  verifyRows(defaults, 'default', client);
  verifyRows(configured, 'configured', client);
  if (defaults[0].policyDigest === configured[0].policyDigest || defaults[0].runId === configured[0].runId) {
    throw new Error('Expected independent default and configured runs');
  }
  const key = row => JSON.stringify([row.app, row.version, row.locale]);
  const index = new Map(defaults.map(row => [key(row), row]));
  for (const row of configured) {
    const other = index.get(key(row));
    const shared = ['exe', 'restored', 'ion-dist.asar', 'webview.asar', 'secondaryEntries', 'secondaryHeader',
      'languageHeader', 'packDigest', 'controlEntries'];
    // The example Antigravity config contains the absolute, per-run route path.
    if (row.app !== 'antigravity') shared.push('controlHeader');
    if (!other || shared.some(field => other[field] !== row[field])) {
      throw new Error('The tracks disagree on the release, language layer or control');
    }
  }
}
