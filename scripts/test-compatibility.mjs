// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const tool = fileURLToPath(new URL("./sign-compatibility.mjs", import.meta.url));

function publisher(t) {
  const prefix = path.resolve(os.tmpdir(), "cca-compatibility-");
  const cwd = fs.mkdtempSync(prefix);
  t.after(() => {
    assert.ok(path.resolve(cwd).startsWith(prefix));
    fs.rmSync(cwd, { recursive: true });
  });
  const env = { ...process.env, CCA_COMPATIBILITY_PRIVATE_KEY_FILE: path.join(cwd, "key.pem") };
  const run = (...args) => spawnSync(process.execPath, [tool, ...args], { cwd, env, encoding: "utf8" });
  const generate = run("keygen", "key.pem");
  assert.equal(generate.status, 0, generate.stderr);
  const publicKey = generate.stdout.trim();
  assert.match(publicKey, /^[a-f0-9]{64}$/);
  env.CCA_COMPATIBILITY_PUBLIC_KEY = publicKey;
  return { cwd, env, run, publicKey };
}

test("compatibility publisher pins both manifests, signs offline and rejects mutations", t => {
  const { cwd, env, run, publicKey } = publisher(t);
  assert.notEqual(run("keygen", "key.pem").status, 0, "must not replace the signing key");

  const input = path.join(cwd, "input.json");
  const output = path.join(cwd, "feed.json");
  const release = {
    schemaVersion: 1,
    flavorId: "community",
    revision: 10,
    expiresAt: new Date(Date.now() + 86_400_000).toISOString(),
    managerUrl: "https://example.org/releases",
    manifestUrl: "https://example.org/packs/manifest.json",
    catalogUrl: "https://example.org/catalog.json",
    rules: [
      { app: "codex", plugin: false, minimumManagerVersion: "1.2.0" },
      { app: "claude", verified: true, version: "19.9903.1", pluginRevision: 2 },
      { app: "claude", platform: "macos-arm64", verified: true, asarSha256: "ab".repeat(32), secondaryAsarSha256: "cd".repeat(32) },
      { app: "claude", platform: "macos-x64", localization: false, asarSha256: "ab".repeat(32), secondaryAsarSha256: "cd".repeat(32) },
      { app: "antigravity", asarSha256: "ab".repeat(32), localization: true },
    ],
  };
  fs.writeFileSync(input, JSON.stringify(release));
  fs.writeFileSync(path.join(cwd, "catalog.json"), "{}");
  fs.writeFileSync(path.join(cwd, "manifest.json"), "{}\n");
  const sign = () => run("sign", "input.json", "feed.json", "--manifest", "manifest.json", "--catalog", "catalog.json");
  const signed = sign();
  assert.equal(signed.status, 0, signed.stderr);
  const envelope = JSON.parse(fs.readFileSync(output, "utf8"));
  const payload = JSON.parse(envelope.payload);
  const digest = bytes => crypto.createHash("sha256").update(bytes).digest("hex");
  assert.equal(payload.manifestSha256, digest("{}\n"));
  assert.equal(payload.catalogSha256, digest("{}"));
  assert.equal(run("verify", "feed.json").status, 0);
  env.CCA_COMPATIBILITY_PUBLIC_KEY = "11".repeat(32);
  assert.notEqual(run("verify", "feed.json").status, 0);
  assert.notEqual(sign().status, 0);
  env.CCA_COMPATIBILITY_PUBLIC_KEY = publicKey;
  fs.writeFileSync(output, JSON.stringify({ ...envelope, payload: envelope.payload + " " }));
  assert.notEqual(run("verify", "feed.json").status, 0);

  for (const change of [
    { expiresAt: "2000-01-01T00:00:00Z" },
    { expiresAt: "2099-02-31T01:02:03Z" },
    { catalogUrl: "https://user:pass@example.org/packs" },
    { managerUrl: "http://localhost/" },
    { managerUrl: "https://evil.localhost/" },
    { rules: [{ app: "codex", verified: true }] },
    { rules: [{ app: "claude", pluginRevision: 0 }] },
    { rules: [{ app: "claude" }, { app: "claude" }] },
    { rules: [{ app: "antigravity", script: "inject()" }] },
    { rules: [{ app: "claude", minimumManagerVersion: "1..2" }] },
    { rules: [{ app: "codex", platform: "darwin" }] },
    { rules: [{ app: "codex", platform: "macos-arm64", version: "1", verified: true }] },
    { rules: [{ app: "claude", secondaryAsarSha256: "ab".repeat(32) }] },
    { rules: [{ app: "codex", asarSha256: "ab".repeat(32), secondaryAsarSha256: "ab".repeat(32) }] },
    { rules: [release.rules[2], { ...release.rules[2], secondaryAsarSha256: "CD".repeat(32) }] },
  ]) {
    fs.writeFileSync(input, JSON.stringify({ ...release, ...change }));
    assert.notEqual(sign().status, 0, JSON.stringify(change));
  }
});

test("offline staging verifies the old feed, publishes only pinned files and refuses unsafe paths", t => {
  const { cwd, env, run } = publisher(t);
  const write = (name, data) => fs.writeFileSync(path.join(cwd, name), JSON.stringify(data));
  const root = "https://example.org/community/";
  env.CCA_COMPATIBILITY_URL = root + "compatibility.json";
  const release = {
    schemaVersion: 1, flavorId: "community", revision: 20,
    expiresAt: new Date(Date.now() + 86_400_000).toISOString(), rules: [],
  };
  write("release.json", release);
  write("catalog.json", {
    schemaVersion: 1, publishedAt: new Date().toISOString(), apps: [{
      id: "codex-desktop", version: "1.0", kind: "desktop", platform: "windows-x64",
      installerKind: "native-installer", sha256: "ab".repeat(32), sizeBytes: 11,
      sources: [{ kind: "official", priority: 1, url: root + "installer.exe" }],
    }],
  });
  const pack = { schemaVersion: 1, app: "codex", locale: "zh-CN", packVersion: "1.2.3", description: "test", entries: [] };
  write("codex.json", pack);
  const entry = {
    app: pack.app, locale: pack.locale, packVersion: pack.packVersion, filename: "codex.json",
    sha256: crypto.createHash("sha256").update(JSON.stringify(pack)).digest("hex"),
  };
  const manifest = { schemaVersion: 1, publishedAt: new Date().toISOString(), files: [entry] };
  write("manifest.json", manifest);
  const stage = (target, ...args) => run("stage", "release.json", target,
    "--manifest", "manifest.json", "--catalog", "catalog.json", ...args);
  const first = stage("public");
  assert.equal(first.status, 0, first.stderr);
  assert.notEqual(stage("public").status, 0);
  const feed = "public/compatibility.json";
  assert.equal(run("verify", feed).status, 0);
  const payload = JSON.parse(JSON.parse(fs.readFileSync(path.join(cwd, feed), "utf8")).payload);
  assert.equal(payload.catalogUrl, root + "20/catalog.json");
  assert.equal(payload.manifestUrl, root + "20/packs/manifest.json");
  assert.deepEqual(fs.readdirSync(path.join(cwd, "public")).sort(), ["20", "compatibility.json"]);
  assert.deepEqual(fs.readdirSync(path.join(cwd, "public/20")).sort(), ["catalog.json", "packs"]);
  assert.deepEqual(fs.readdirSync(path.join(cwd, "public/20/packs")).sort(), ["codex.json", "manifest.json"]);
  const next = () => stage("next", "--previous", feed);
  assert.notEqual(next().status, 0, "revision cannot be reused");
  write("release.json", { ...release, flavorId: "other", revision: 21 });
  assert.notEqual(next().status, 0, "wrong flavor");
  write("release.json", { ...release, revision: 21 });
  for (const change of [{ filename: "../codex.json" }, { sha256: "00".repeat(32) }, { locale: "zh-HK" }]) {
    write("manifest.json", { ...manifest, files: [{ ...entry, ...change }] });
    assert.notEqual(next().status, 0, JSON.stringify(change));
    assert.ok(!fs.existsSync(path.join(cwd, "next")));
  }
  write("manifest.json", manifest);
  const result = next();
  assert.equal(result.status, 0, result.stderr);
});

test("the current three-client regional pack snapshot stages and verifies offline", t => {
  const { cwd, env, run } = publisher(t);
  env.CCA_COMPATIBILITY_URL = "https://example.org/test/compatibility.json";
  const src = fileURLToPath(new URL("../crates/foundation/i18n-pack/packs/manifest.json", import.meta.url));
  fs.writeFileSync(path.join(cwd, "release.json"), JSON.stringify({
    schemaVersion: 1, flavorId: "test", revision: 1,
    expiresAt: new Date(Date.now() + 86_400_000).toISOString(), rules: [],
  }));
  const result = run("stage", "release.json", "public", "--manifest", src);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(run("verify", "public/compatibility.json").status, 0);
  const packs = path.join(cwd, "public", "1", "packs");
  const data = fs.readFileSync(path.join(packs, "manifest.json"));
  assert.deepEqual(data, fs.readFileSync(src));
  for (const { filename, sha256 } of JSON.parse(data).files) {
    const pack = fs.readFileSync(path.join(packs, filename));
    assert.equal(crypto.createHash("sha256").update(pack).digest("hex"), sha256);
  }
});
