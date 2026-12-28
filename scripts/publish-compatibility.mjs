// GitHub compatibility feed. Network access, offline signing and verification run
// in separate steps. Only the signing step receives the environment secret.
// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { apps, locales, parseUniqueJson } from "./pack-schema.mjs";
import { channel, policy, isPreviousPayload } from "./compatibility-identity.mjs";
import { addReleaseHosts, catalogEntry, catalogSource } from "../mirror-kit/scripts/lib/catalog-entry.mjs";
import { compareVersions, isStableVersion } from "../mirror-kit/scripts/lib/client-version.mjs";

const [mode, workspace] = process.argv.slice(2);
const dir = path.resolve(workspace);
const work = file => path.join(dir, file);
const read = file => parseUniqueJson(fs.readFileSync(file, "utf8"), file);
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
const sha = file => digest(fs.readFileSync(file));
const manifest = "crates/foundation/i18n-pack/packs/manifest.json";
const previous = work("previous.json");
const staged = work("publish");
const catalog = work("catalog.json");
const days = 86_400_000;

function signer(...args) {
  execFileSync(process.execPath, ["scripts/sign-compatibility.mjs", ...args], {
    stdio: "inherit",
    env: {
      ...process.env,
      CCA_COMPATIBILITY_URL: channel.url,
      CCA_COMPATIBILITY_PUBLIC_KEY: channel.publicKey,
    },
  });
}

function snapshot(file, old = false) {
  signer(old ? "verify-previous" : "verify", file);
  const { payload } = read(file);
  const value = parseUniqueJson(payload, "payload");
  assert.ok(value.flavorId === policy.flavorId || isPreviousPayload(payload, channel.publicKey),
    "Unexpected signed channel");
  return value;
}

// These are publisher settings. Do not derive a new trust origin from the
// untrusted catalog, a release URL, or its allowedRedirectHosts.
function mirrorPolicy() {
  const allowedHosts = new Set();
  addReleaseHosts(allowedHosts, "github.com");
  const gitcode = process.env.MIRROR_GITCODE_REPO?.trim();
  if (gitcode) {
    assert.match(gitcode, /^[\w-][\w.-]*\/[\w-][\w.-]*$/);
    assert.ok(!gitcode.includes(".."));
    addReleaseHosts(allowedHosts, "api.gitcode.com");
  }
  const trustedBase = raw => {
    const url = new URL(raw);
    assert.ok(url.protocol === "https:" && !url.username && !url.password && !url.search && !url.hash &&
      !url.port && /^[a-z0-9.-]+$/.test(url.hostname), "Invalid configured mirror origin");
    return url;
  };
  const worker = process.env.MIRROR_WORKER_BASE_URL?.trim();
  const workerBase = worker && trustedBase(worker).href.replace(/\/+$/, "");
  const endpoint = process.env.CN_S3_ENDPOINT?.trim();
  const bucket = process.env.CN_S3_BUCKET?.trim();
  if (worker && (endpoint || bucket)) {
    const style = process.env.CN_S3_ADDRESSING_STYLE || "virtual-host";
    assert.ok(endpoint && bucket && ["path", "virtual-host"].includes(style), "Incomplete redirect configuration");
    assert.match(bucket, /^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$/);
    assert.ok(!bucket.includes(".."));
    const { hostname } = trustedBase(endpoint);
    allowedHosts.add(style === "path" ? hostname : bucket + "." + hostname);
  }
  return { allowedHosts, gitcode, workerBase };
}

function allowedSource(raw, entry, { gitcode, workerBase }) {
  const url = new URL(raw);
  if (url.protocol !== "https:" || url.href !== raw || url.username || url.password ||
      url.search || url.hash || url.port || raw.includes("..")) return false;
  const asset = /^[\w.-]+\/[\w.-]+$/;
  const github = "https://github.com/zanescope/cca-app-mirror/releases/download/";
  if (raw.startsWith(github)) return asset.test(raw.slice(github.length));
  if (gitcode) {
    const prefix = "https://api.gitcode.com/api/v5/repos/" + gitcode + "/releases/";
    if (raw.startsWith(prefix)) return /^[\w.-]+\/attach_files\/[\w.-]+\/download$/.test(raw.slice(prefix.length));
  }
  if (!workerBase) return false;
  const version = entry.version.replace(/[^A-Za-z0-9._-]/g, "-");
  const prefix = [workerBase, "dl", entry.id, version, entry.platform, ""].join("/");
  return raw.startsWith(prefix) && /^[\w.-]+$/.test(raw.slice(prefix.length));
}

function checkCatalog() {
  const mirrors = mirrorPolicy();
  const stat = fs.lstatSync(catalog);
  assert.ok(stat.isFile() && stat.size <= 512 * 1024, "Invalid catalog file or size");
  const data = read(catalog);
  assert.ok(data.schemaVersion === 1 && typeof data.publishedAt === "string" &&
    Number.isFinite(Date.parse(data.publishedAt)) && Array.isArray(data.apps), "Invalid catalog");
  const redirects = data.allowedRedirectHosts ?? [];
  assert.ok(Array.isArray(redirects) && redirects.every(host => mirrors.allowedHosts.has(host)),
    "Unexpected mirror redirect host");
  for (const app of apps) {
    assert.ok(data.apps.some(item => item.kind === "desktop" && item.id === app + "-desktop"), "Missing desktop installer");
  }
  const slots = new Set();
  const histories = new Map();
  for (const app of data.apps) {
    const entry = catalogEntry(app, slots);
    assert.ok(!Object.hasOwn(app, "localFile") && Array.isArray(app.sources) && app.sources.length,
      "Expected published mirror sources");
    if (entry.kind === "desktop") {
      const key = entry.id + ":" + entry.platform;
      const prior = histories.get(key) ?? [];
      assert.ok(isStableVersion(entry.version) && prior.length < 5 &&
        prior.every(item => item.sha256 !== entry.sha256 && compareVersions(item.version, entry.version) !== 0),
      "Expected at most five distinct stable desktop versions per platform");
      prior.push(entry);
      histories.set(key, prior);
    }
    for (const [index, src] of app.sources.entries()) {
      catalogSource(src, index, "mirror", entry.id);
      assert.ok(typeof src.kind === "string" && allowedSource(src.url, entry, mirrors),
        "Catalog contains an unexpected download origin or asset path");
    }
  }
}

function checkInputs() {
  assert.match(policy.flavorId, /^[a-z0-9_-]{1,64}$/);
  assert.equal(policy.managerUrl, "https://github.com/zanescope/CCA-App-Manager/releases");
  assert.equal(channel.url, "https://raw.githubusercontent.com/zanescope/CCA-App-Manager/compatibility-feed/compatibility.json");
  assert.match(channel.publicKey, /^[a-f0-9]{64}$/);
  const packs = read(manifest).files;
  assert.equal(packs.length, apps.length * locales.length);
  for (const app of apps) {
    assert.ok(policy.rules.some(rule => rule.app === app), "Missing client policy");
    for (const locale of locales) {
      const filename = app + "." + locale + ".json";
      const file = packs.find(entry => entry.app === app && entry.locale === locale);
      assert.equal(file?.filename, filename);
      assert.equal(file.sha256, sha(path.join(path.dirname(manifest), filename)));
    }
  }
  checkCatalog();
}

function plan() {
  checkInputs();
  const old = fs.existsSync(previous) ? snapshot(previous, true) : null;
  // Refuse a cached older mirror index even if its shape is valid.
  if (old) {
    const prior = work("previous-catalog.json");
    assert.equal(sha(prior), old.catalogSha256);
    assert.ok(Date.parse(read(catalog).publishedAt) >= Date.parse(read(prior).publishedAt),
      "Mirror catalog would roll back");
  }
  const changed = !old || old.flavorId !== policy.flavorId || process.env.FORCE_RENEW === "true" ||
    old.manifestSha256 !== sha(manifest) || old.catalogSha256 !== sha(catalog) ||
    old.managerUrl !== policy.managerUrl || JSON.stringify(old.rules) !== JSON.stringify(policy.rules) ||
    Date.parse(old.expiresAt) < Date.now() + 30 * days;
  if (changed) {
    const release = {
      ...policy, revision: (old?.revision ?? 0) + 1, expiresAt: new Date(Date.now() + 120 * days).toISOString(),
    };
    fs.writeFileSync(work("release.json"), JSON.stringify(release), { flag: "wx" });
    console.log(mode === "preflight" ? "Preview only, proposed revision" : "Preparing compatibility revision", release.revision);
  } else {
    console.log("No changes to published revision", old.revision);
  }
  if (mode === "plan" && process.env.GITHUB_OUTPUT) {
    fs.appendFileSync(process.env.GITHUB_OUTPUT, "publish=" + changed + "\n");
  }
}

async function download(url, limit, { initialFeed = false } = {}) {
  const response = await fetch(url, { redirect: "error", signal: AbortSignal.timeout(45_000) });
  try {
    if (initialFeed && url === channel.url && response.status === 404) return null;
    assert.equal(response.status, 200, "HTTP " + response.status + " for " + url);
    const length = response.headers.get("content-length");
    assert.ok(length === null || (/^\d+$/.test(length) && Number(length) <= limit), "Oversized response");
    let size = 0;
    const chunks = [];
    for await (const chunk of response.body) {
      size += chunk.byteLength;
      assert.ok(size <= limit, "Oversized response");
      chunks.push(chunk);
    }
    return Buffer.concat(chunks, size);
  } finally {
    await response.body?.cancel?.().catch(() => {});
  }
}

async function verifyLive() {
  const file = fs.existsSync(staged) ? path.join(staged, "compatibility.json") : previous;
  const release = snapshot(file);
  const live = await download(channel.url, 256 * 1024);
  assert.ok(live.equals(fs.readFileSync(file)), "Public URL has not converged to the signed release");
  const index = await download(release.manifestUrl, 256 * 1024);
  assert.equal(digest(index), release.manifestSha256);
  assert.equal(digest(await download(release.catalogUrl, 512 * 1024)), release.catalogSha256);
  const { files } = parseUniqueJson(index.toString(), "manifest");
  assert.equal(files.length, apps.length * locales.length);
  for (const entry of files) {
    assert.match(entry.filename, /^[\w-]+\.[\w-]+\.json$/);
    const url = new URL(entry.filename, release.manifestUrl);
    assert.equal(digest(await download(url, 8 * 1024 * 1024)), entry.sha256);
  }
  console.log("Public release verified:", release.revision, "catalog and", files.length, "language packs");
}

if (mode === "preflight") {
  fs.mkdirSync(dir);
  const prior = await download(channel.url, 256 * 1024, { initialFeed: true });
  if (prior !== null) {
    fs.writeFileSync(previous, prior, { flag: "wx" });
    const current = snapshot(previous, true);
    fs.writeFileSync(work("previous-catalog.json"), await download(current.catalogUrl, 512 * 1024), { flag: "wx" });
  }
  fs.writeFileSync(catalog, await download(
    "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json", 512 * 1024
  ), { flag: "wx" });
  plan();
  if (prior !== null) await verifyLive();
  assert.ok(!fs.existsSync(staged));
  console.log("Read-only preflight completed");
} else if (mode === "plan") {
  plan();
} else if (mode === "sign") {
  checkInputs();
  signer("stage", work("release.json"), staged, "--manifest", manifest, "--catalog", catalog,
    ...(fs.existsSync(previous) ? ["--previous", previous] : []));
} else if (mode === "check") {
  for (let attempt = 0; ; attempt++) {
    try { await verifyLive(); break; } catch (error) {
      if (attempt >= 12) throw error;
      console.warn("Retrying the public GitHub URL after propagation:", error.message);
      await sleep(30_000);
    }
  }
} else {
  throw new Error("Expected plan, sign or check and a working directory");
}
