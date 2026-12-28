#!/usr/bin/env node
// Offline publisher for the compatibility feed. See docs/design/compatibility-feed.md.
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";
import { compareVersions, parseVersion } from "../mirror-kit/scripts/lib/client-version.mjs";
import fs from "node:fs";
import path from "node:path";
import { isIP } from "node:net";
import { pathToFileURL } from "node:url";
import { apps, locales, parseUniqueJson } from "./pack-schema.mjs";
import { channel, policy, isPreviousPayload } from "./compatibility-identity.mjs";
import { ALLOWED_PLATFORMS, catalogEntry, catalogSource, SHA256_RE, acceptDesktopRelease } from "../mirror-kit/scripts/lib/catalog-entry.mjs";

const domain = "CCA compatibility feed v1\n";
const limit = 256 * 1024;
const [command, input, output, ...options] = process.argv.slice(2);
const digest = bytes => crypto.createHash("sha256").update(bytes).digest("hex");

function check(condition, error) {
  if (!condition) throw new Error(error);
}

function keys(value, allowed) {
  check(value && typeof value === "object" && !Array.isArray(value), "Expected an object");
  for (const key of Object.keys(value)) check(allowed.includes(key), "Unknown field " + key);
}

function publicDomain(host) {
  const domain = host.toLowerCase().replace(/\.$/, "");
  return domain.length <= 253 && domain.includes(".") &&
    !isIP(domain.replace(/^\[|\]$/g, "")) &&
    !/(^|\.)(?:localhost|local|internal|home\.arpa)$/.test(domain) &&
    domain.split(".").every(part => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(part));
}

function validateUrl(raw) {
  check(typeof raw === "string" && Buffer.byteLength(raw) <= 2048 &&
    /^https:\/\/[^/]/i.test(raw) && !/[\s\\?#\p{Cc}]/u.test(raw), "Invalid feed URL");
  const url = new URL(raw);
  check(url.protocol === "https:" && !url.username && !url.password && url.port !== "0" &&
    publicDomain(url.hostname),
    "Use a public HTTPS domain without credentials");
}

function positiveInt(n) {
  return Number.isInteger(n) && n > 0 && n <= 0xffffffff;
}

function validate(release, allowExpired = false, publishing = false) {
  keys(release, ["schemaVersion", "flavorId", "revision", "expiresAt", "rules", "managerUrl",
    "manifestUrl", "manifestSha256", "catalogUrl", "catalogSha256"]);
  check(release.schemaVersion === 1 && positiveInt(release.revision), "Expected schemaVersion 1 and a positive revision");
  check(typeof release.flavorId === "string" && /^[\w-]+$/.test(release.flavorId), "Invalid flavorId");
  check(typeof release.expiresAt === "string" &&
    /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,9})?(?:Z|[+-]\d\d:\d\d)$/.test(release.expiresAt) &&
    new Date(release.expiresAt.slice(0, 10)).toISOString().startsWith(release.expiresAt.slice(0, 10)) &&
    Date.parse(release.expiresAt) > (allowExpired ? -Infinity : Date.now()), "Expected a future expiresAt in RFC 3339");
  if (release.managerUrl !== undefined) validateUrl(release.managerUrl);
  for (const name of ["manifest", "catalog"]) {
    const url = release[name + "Url"];
    const hash = release[name + "Sha256"];
    if (url === undefined && hash === undefined) continue;
    validateUrl(url);
    check(typeof hash === "string" && SHA256_RE.test(hash), "Expected a SHA-256 pin for " + name);
  }
  check(Array.isArray(release.rules), "Expected a rules array");
  const seen = new Set();
  for (const rule of release.rules) {
    keys(rule, ["app", "platform", "version", "minVersion", "maxVersion", "asarSha256", "secondaryAsarSha256", "localization", "plugin", "verified", "pluginRevision", "minimumManagerVersion"]);
    check(apps.includes(rule.app), "Unknown client");
    check(rule.platform === undefined || ALLOWED_PLATFORMS.has(rule.platform), "Unknown platform");
    if (rule.secondaryAsarSha256 !== undefined) {
      check(rule.app === "claude" && rule.asarSha256 && typeof rule.secondaryAsarSha256 === "string"
        && SHA256_RE.test(rule.secondaryAsarSha256), "Expected Claude main and secondary digests");
    }
    check(!rule.verified || !rule.platform?.startsWith("macos-") || rule.asarSha256,
      "A verified macOS rule requires the reviewed ASAR digest");
    // Older signed snapshots still establish rollback floors and vetoes.
    // A new approval of Claude on macOS must cover both archives.
    if (publishing && rule.verified && rule.app === "claude" && rule.platform?.startsWith("macos-")) {
      check(rule.secondaryAsarSha256, "A verified Claude macOS rule requires both archive digests");
    }
    for (const field of ["version", "minimumManagerVersion", "minVersion", "maxVersion"]) {
      const v = rule[field];
      if (v === undefined) continue;
      // The manager compares versions by numeric precedence. Permit one
      // optional prefix and at most four release components, as on the client.
      check(typeof v === "string" && /^[vV]?\d/.test(v) && v === v.trim() &&
        v.length <= 64 && parseVersion(v)?.nums.length <= 4, "Invalid " + field);
    }
    check(!rule.version || (!rule.minVersion && !rule.maxVersion), "Use an exact version or a range");
    if (rule.minVersion && rule.maxVersion)
      check(compareVersions(rule.minVersion, rule.maxVersion) !== 1, "Reversed version range");
    if (rule.asarSha256 !== undefined) {
      check(typeof rule.asarSha256 === "string" && SHA256_RE.test(rule.asarSha256), "Invalid archive digest");
    }
    for (const field of ["plugin", "localization", "verified"]) {
      check(rule[field] === undefined || typeof rule[field] === "boolean", "Expected a boolean for " + field);
    }
    check(!rule.verified || rule.version || rule.asarSha256, "A verified rule requires an exact version or SHA-256");
    check(rule.pluginRevision === undefined || positiveInt(rule.pluginRevision), "Invalid pluginRevision");
    const selector = [rule.app, rule.platform, rule.version, rule.minVersion, rule.maxVersion, rule.asarSha256?.toLowerCase(), rule.secondaryAsarSha256?.toLowerCase()].join("/");
    check(!seen.has(selector), "Duplicate rule for " + selector);
    seen.add(selector);
  }
}

function readBytes(file, max = limit) {
  const stat = fs.lstatSync(file);
  check(stat.isFile() && stat.size <= max, "Expected a regular file within the download size limit");
  return fs.readFileSync(file);
}

function json(bytes) {
  return parseUniqueJson(new TextDecoder("utf-8", { fatal: true }).decode(bytes), "JSON");
}

function collectCatalog(bytes) {
  const catalog = json(bytes);
  check(catalog.schemaVersion === 1 && typeof catalog.publishedAt === "string" &&
    Array.isArray(catalog.apps) && catalog.apps.length, "Invalid catalog");
  const redirects = catalog.allowedRedirectHosts ?? [];
  check(Array.isArray(redirects) && redirects.every(host => typeof host === "string" &&
    publicDomain(host) && publicDomain(new URL("https://" + host).hostname)), "Expected exact public catalog redirect hosts");
  const seen = new Set();
  const histories = new Map();
  for (const app of catalog.apps) {
    const entry = catalogEntry(app, seen);
    check(acceptDesktopRelease(histories, entry), "Expected at most five distinct stable desktop versions per platform");
    check(Array.isArray(app.sources) && app.sources.length && !Object.hasOwn(app, "localFile"),
      "Expected a published installer catalog, not its input configuration");
    app.sources.forEach((source, i) => {
      check(typeof source.kind === "string", "Missing installer source kind");
      const checked = catalogSource(source, i, "official", entry.id);
      check(publicDomain(new URL(checked.url).hostname), "Expected a public installer source domain");
    });
  }
}

function collectPacks(file, bytes, files) {
  const manifest = json(bytes);
  check(manifest.schemaVersion === 1 && typeof manifest.publishedAt === "string" &&
    Array.isArray(manifest.files) && manifest.files.length, "Invalid pack manifest");
  const names = new Set(["manifest.json"]);
  const slots = new Set();
  for (const entry of manifest.files) {
    const { filename, app, locale, packVersion, sha256 } = entry;
    const slot = app + "/" + locale;
    check(apps.includes(app) && locales.includes(locale) && !slots.has(slot), "Unexpected pack slot");
    check(typeof filename === "string" && filename.length <= 128 && /^[\w-][\w.-]*\.json$/i.test(filename) &&
      !filename.includes("..") && !/^(con|prn|aux|nul|com\d|lpt\d)\./i.test(filename) &&
      !names.has(filename.toLowerCase()), "Unsafe or duplicate pack file");
    names.add(filename.toLowerCase());
    slots.add(slot);
    const data = readBytes(path.join(path.dirname(file), filename), 8 * 1024 * 1024);
    check(typeof sha256 === "string" && digest(data) === sha256.toLowerCase(), "Pack SHA-256 mismatch");
    const pack = json(data);
    check(pack.schemaVersion === 1 && pack.app === app && pack.locale === locale &&
      typeof pack.description === "string" && Array.isArray(pack.entries) &&
      typeof packVersion === "string" && pack.packVersion === packVersion, "Pack metadata mismatch");
    files.set("packs/" + filename, data);
  }
}

function publicHex(privateKey) {
  check(privateKey.asymmetricKeyType === "ed25519", "Expected an Ed25519 key");
  const jwk = crypto.createPublicKey(privateKey).export({ format: "jwk" });
  return Buffer.from(jwk.x, "base64url").toString("hex");
}

function signingKey(keyFile, secret) {
  return crypto.createPrivateKey(secret
    ? { key: Buffer.from(secret, "base64"), type: "pkcs8", format: "der" }
    : fs.readFileSync(keyFile));
}

// A fresh challenge outside the feed domain proves the Actions secret matches
// the embedded key. It produces no reusable feed signature or artifact.
function checkKey() {
  const secret = process.env.CCA_COMPATIBILITY_PKCS8?.trim();
  check(secret, "Missing signing secret");
  const key = signingKey(null, secret);
  check(publicHex(key) === channel.publicKey, "Incorrect signing key");
  const challenge = Buffer.concat([Buffer.from("CCA key check\n"), crypto.randomBytes(32)]);
  const proof = crypto.sign(null, challenge, key);
  check(crypto.verify(null, challenge, crypto.createPublicKey(key), proof), "Key check failed");
  console.log("Compatibility signing key verified");
}

function sign() {
  const staging = command === "stage";
  const base = process.env.CCA_COMPATIBILITY_URL;
  const files = new Map();
  if (staging) {
    validateUrl(base);
    check(new URL(base).pathname.endsWith("/compatibility.json"), "Expected a /compatibility.json endpoint");
    check(process.env.CCA_COMPATIBILITY_PUBLIC_KEY?.trim(), "Missing CCA_COMPATIBILITY_PUBLIC_KEY");
  }
  const keyFile = process.env.CCA_COMPATIBILITY_PRIVATE_KEY_FILE;
  const secret = process.env.CCA_COMPATIBILITY_PKCS8?.trim();
  check(!!keyFile !== !!secret, "Provide exactly one signing key (PEM file or Actions PKCS#8 secret)");
  const target = path.resolve(output);
  if (fs.existsSync(target)) {
    check(!staging, "Stage into a new directory");
    const real = fs.realpathSync(target);
    for (const file of [input, keyFile, ...options.filter((_, i) => i % 2)].filter(Boolean)) {
      check(real !== fs.realpathSync(file), "Output must be a separate file");
    }
  }
  const release = json(readBytes(input));
  const seen = new Set();
  for (let i = 0; i < options.length; i += 2) {
    const flag = options[i];
    const file = options[i + 1];
    check(["--manifest", "--catalog", "--previous"].includes(flag) && file && !seen.has(flag), "Invalid argument");
    seen.add(flag);
    if (flag === "--previous") {
      const envelope = json(readBytes(file));
      const previous = verify(envelope, true);
      const migrating = release.flavorId === policy.flavorId &&
        isPreviousPayload(envelope.payload, process.env.CCA_COMPATIBILITY_PUBLIC_KEY.trim().toLowerCase());
      check((previous.flavorId === release.flavorId || migrating) && previous.revision < release.revision,
        "Expected a newer revision for the same flavor");
      continue;
    }
    const name = flag.slice(2);
    const bytes = readBytes(file, name === "catalog" ? 512 * 1024 : limit);
    if (staging) {
      const location = name === "catalog" ? "catalog.json" : "packs/manifest.json";
      const url = new URL(release.revision + "/" + location, base).href;
      check(!Object.hasOwn(release, name + "Url") || release[name + "Url"] === url, "Conflicting " + name + "Url");
      release[name + "Url"] = url;
      if (name === "catalog") collectCatalog(bytes);
      else collectPacks(file, bytes, files);
      files.set(location, bytes);
    }
    const hash = digest(bytes);
    const pin = name + "Sha256";
    check(!Object.hasOwn(release, pin) || (typeof release[pin] === "string" && release[pin].toLowerCase() === hash),
      "Conflicting " + pin);
    release[pin] = hash;
  }
  validate(release, false, true);
  check(digest(release.flavorId.toLowerCase()) !== channel.stateId, "Retired channel ID");
  const privateKey = signingKey(keyFile, secret);
  const key = publicHex(privateKey);
  check(key !== channel.publicKey || release.flavorId === policy.flavorId, "Incorrect channel for built-in key");
  const pinned = process.env.CCA_COMPATIBILITY_PUBLIC_KEY;
  check(!pinned || pinned.trim().toLowerCase() === key, "Signing key does not match CCA_COMPATIBILITY_PUBLIC_KEY");
  const payload = JSON.stringify(release);
  const signature = crypto.sign(null, Buffer.from(domain + payload), privateKey).toString("hex");
  const envelope = JSON.stringify({ payload, signature }) + "\n";
  check(Buffer.byteLength(envelope) <= limit, "Signed feed exceeds 256 KiB");
  if (staging) {
    verify(JSON.parse(envelope));
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.mkdirSync(target);
    for (const [location, data] of files) {
      const file = path.join(target, String(release.revision), location);
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, data, { flag: "wx" });
    }
    fs.writeFileSync(path.join(target, "compatibility.json"), envelope, { flag: "wx" });
  } else {
    const tmp = target + "." + crypto.randomUUID() + ".tmp";
    fs.writeFileSync(tmp, envelope, { flag: "wx" });
    try {
      fs.renameSync(tmp, target);
    } finally {
      fs.rmSync(tmp, { force: true });
    }
  }
  console.log("Signed compatibility revision", release.revision, "with public key", key);
}

function verify(envelope, allowExpired = false, raw = process.env.CCA_COMPATIBILITY_PUBLIC_KEY?.trim()) {
  check(raw && SHA256_RE.test(raw), "Set CCA_COMPATIBILITY_PUBLIC_KEY to the 32-byte hex public key");
  const key = crypto.createPublicKey({
    key: { kty: "OKP", crv: "Ed25519", x: Buffer.from(raw, "hex").toString("base64url") },
    format: "jwk",
  });
  keys(envelope, ["payload", "signature"]);
  const { payload, signature } = envelope;
  check(typeof payload === "string" && typeof signature === "string" && /^[\da-f]{128}$/i.test(signature) &&
    crypto.verify(null, Buffer.from(domain + payload), key, Buffer.from(signature, "hex")), "Invalid feed signature");
  const release = parseUniqueJson(payload, "payload");
  validate(release, allowExpired);
  return release;
}

// Bundle verification must use the pinned key and a current signed release.
export function verifyCurrentFeed(bytes, publicKey, url) {
  validateUrl(url);
  check(bytes.length <= limit && typeof publicKey === "string", "Expected a bounded feed and a public key");
  return verify(json(bytes), false, publicKey);
}

function main() {
  if (command === "check-key" && !input) {
    checkKey();
  } else if (command === "keygen" && input && !output) {
    const { privateKey } = crypto.generateKeyPairSync("ed25519");
    fs.writeFileSync(input, privateKey.export({ format: "pem", type: "pkcs8" }), { mode: 0o600, flag: "wx" });
    console.log(publicHex(privateKey));
  } else if (["sign", "stage"].includes(command) && input && output) {
    sign();
  } else if (["verify", "verify-previous"].includes(command) && input && !output) {
    const release = verify(json(readBytes(input)), command === "verify-previous");
    console.log("Verified compatibility revision", release.revision, "expires", release.expiresAt);
  } else {
    throw new Error("Expected keygen <private.pem> | sign|stage <release.json> <output> [--catalog file] [--manifest file] [--previous file] | verify <feed.json>");
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
