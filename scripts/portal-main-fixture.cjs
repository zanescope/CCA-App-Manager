"use strict";

const fs = require("node:fs");
const path = require("node:path");

const SHARED_HELPERS_PATH = path.join(
  __dirname,
  "../crates/adapters/shared/portal-main-helpers.cjs",
);

/**
 * Concatenates the shared main-process helpers ahead of an adapter's main.cjs,
 * matching the exact bundle layout embedded into target Electron app.asar files.
 */
function loadPortalMainSource(relPathFromScripts) {
  const helpers = fs.readFileSync(SHARED_HELPERS_PATH, "utf8");
  const main = fs.readFileSync(path.join(__dirname, relPathFromScripts), "utf8");
  return `${helpers}\n${main}`;
}

module.exports = { loadPortalMainSource };
