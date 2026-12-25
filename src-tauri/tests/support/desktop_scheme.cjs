// SPDX-License-Identifier: AGPL-3.0-only
'use strict';
// Read the build's registration independently of the files under test.
const assert = require('node:assert/strict');
const { schemes } = require('../../tauri.conf.json').plugins['deep-link'].desktop;
const [desktop] = schemes;
assert.match(desktop, /^[a-z][a-z0-9+.-]*$/);
const component = desktop + '-portal';
if (process.platform === 'darwin') assert.deepEqual(schemes, [desktop]);
if (schemes.length > 1) assert.equal(schemes[1], component);
module.exports = { desktop, component, exportedScheme: process.platform === 'darwin' ? desktop : component };
