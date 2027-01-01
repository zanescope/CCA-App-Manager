// SPDX-License-Identifier: AGPL-3.0-only
// Run from the manager checkout: node scripts/check-mirror-parity.mjs ../cca-app-mirror
// Read the public mirror as data. Never execute scripts from the other checkout.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { buildCatalogArtifacts } from "../mirror-kit/scripts/lib/catalog.mjs";
import { compareVersions } from "../mirror-kit/scripts/lib/client-version.mjs";

const mirror = process.argv[2];
if (!mirror) throw new Error("Provide the path to the cca-app-mirror checkout.");
const read = file => readFileSync(resolve(mirror, file), "utf8");
const manager = file => readFileSync(new URL("../" + file, import.meta.url), "utf8");
const lf = text => text.replaceAll("\r\n", "\n");
const modules = ["client-version", "desktop-history", "catalog-entry", "codex-msix", "sparkle", "artifact", "upstream-http"];
for (const name of modules) {
  const file = "scripts/lib/" + name + ".mjs";
  assert.equal(lf(read(file)), lf(manager("mirror-kit/" + file)), "Mirror copy differs: " + file);
}
const vectors = JSON.parse(manager("tests/fixtures/client_versions.json"));
assert.deepEqual(JSON.parse(read("tests/client_versions.json")), vectors, "Version fixtures differ");
for (const [a, b, expected] of vectors) assert.equal(compareVersions(a, b), expected);

const raw = read("catalog/catalog.json");
const digest = createHash("sha256").update(raw).digest("hex");
assert.equal(read("catalog/catalog.sha256").trim(), digest + "  catalog.json", "Catalog checksum mismatch");
const published = JSON.parse(raw);
const state = JSON.parse(read("state/manifest-state.json"));
const rebuilt = buildCatalogArtifacts({
  entries: Object.values(state.entries), history: state.history,
  githubRepo: "zanescope/cca-app-mirror", publishedAt: published.publishedAt,
});
// The public mirror verifies and orders its signed CLI runtime records separately.
// Preserve the exact order of desktop records, including the recommended release.
const desktop = manifest => manifest.apps.filter(row => row.kind === "desktop");
assert.equal(published.schemaVersion, rebuilt.manifest.schemaVersion);
assert.deepEqual(published.allowedRedirectHosts, rebuilt.manifest.allowedRedirectHosts);
assert.deepEqual(published.desktopHistory, rebuilt.manifest.desktopHistory);
assert.deepEqual(desktop(published), desktop(rebuilt.manifest), "Desktop versions, order or packages differ");
assert.equal(read("catalog/SHA256SUMS.txt"), rebuilt.sha256SumsText, "Artifact checksums differ");
console.log(JSON.stringify({
  sharedModules: modules.length, comparisons: vectors.length,
  desktopEntries: desktop(published).length, catalogSha256: digest,
}));
