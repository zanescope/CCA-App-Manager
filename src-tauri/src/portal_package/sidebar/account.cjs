'use strict';
const { createHmac } = require('node:crypto');
const { rendezvous, query, validPrivacy } = require('./manager-peer.cjs');

const tool = {
  name: 'read_account_status', title: '查看本机账户状态',
  description: '向当前侧栏组件提供本机账户状态。',
  inputSchema: { type: 'object', properties: { intent: { enum: ['read', 'refresh', 'privacy'], type: 'string' } },
    required: ['intent'], additionalProperties: false },
  annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true },
  _meta: { ui: { visibility: ['app'] } },
};
function intent(args) {
  return args && Object.keys(args).length === 1 && ['read', 'refresh', 'privacy'].includes(args.intent)
    ? args.intent : null;
}
function projection(raw, privacy) {
  if (!raw || typeof raw.hidden !== 'boolean') return null;
  if (privacy) return validPrivacy(raw) ? { hidden: raw.hidden } : null;
  const { mode, balanceCny, balanceUsd, lowBalance, hidden, homepageAvailable } = raw;
  const dollars = Object.hasOwn(raw, 'balanceUsd');
  if (dollars && (balanceCny !== null || !Number.isFinite(balanceUsd))) return null;
  if (Object.keys(raw).length !== (dollars ? 6 : 5) || !['official', 'direct', 'live', 'invalidKey'].includes(mode) ||
      typeof lowBalance !== 'boolean' || typeof homepageAvailable !== 'boolean' ||
      (balanceCny !== null && !Number.isFinite(balanceCny))) return null;
  return {
    ...(!hidden && mode === 'live' && dollars && { balanceUsd }),
    mode, balanceCny: !hidden && mode === 'live' ? balanceCny : null,
    lowBalance: !hidden && mode === 'live' && balanceCny !== null && lowBalance,
    hidden, homepageAvailable: mode === 'invalidKey' && homepageAvailable,
  };
}
// Heartbeats must still clear the panel during a slow provider lookup.
const active = { status: false, privacy: false };
async function read(id, operation) {
  const slot = operation === 'privacy' ? 'privacy' : 'status';
  if (active[slot]) return null;
  active[slot] = true;
  try {
    const peer = await rendezvous(id);
    if (!peer) return null;
    const value = projection(await query(peer, operation), operation === 'privacy');
    if (!value) return null;
    // The view compares replies from the same manager without receiving its pairing secret.
    const session = createHmac('sha256', peer.instance).update('cca/sidebar-view/1').digest('hex');
    return { value, session };
  } catch { return null; }
  finally { active[slot] = false; }
}
module.exports = { tool, intent, read };
