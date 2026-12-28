// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { channel, policy } from "./compatibility-identity.mjs";
import { apps } from "./pack-schema.mjs";

const tool = fileURLToPath(new URL("./sign-compatibility.mjs", import.meta.url));

test("automatic and manual Codex restores deploy native assets; standalone Antigravity needs the credential reader", () => {
  const read = file => fs.readFileSync(new URL("../src-tauri/" + file, import.meta.url), "utf8");
  const commands = read("src/commands.rs");
  const host = commands.slice(commands.indexOf("impl workbench::compatibility::PluginHost"), commands.indexOf("fn antigravity_portal_config"));
  const manual = commands.slice(commands.indexOf("pub fn apply_codex_account_sidebar"), commands.indexOf("fn parse_pack_locale"));
  assert.ok(host.includes("apply_checked_codex_sidebar("));
  assert.ok(manual.includes("apply_checked_codex_sidebar("));
  assert.ok(manual.indexOf("install_portal_native(") >= 0);
  assert.ok(manual.indexOf("install_portal_native(") < manual.indexOf(".apply_codex_account_sidebar("));
  assert.match(read("build.rs"), /let needs_native\s*=[^;]*portal\.clients\.antigravity/);
  const helper = commands.slice(commands.indexOf("pub(crate) fn pinned_balance_helper"), commands.indexOf("const PORTAL_NATIVE"));
  assert.match(helper, /PortalClient::Antigravity/);
});

function publisher(t) {
  const prefix = path.resolve(os.tmpdir(), "cca-compatibility-");
  const cwd = fs.mkdtempSync(prefix);
  t.after(() => {
    assert.ok(path.resolve(cwd).startsWith(prefix));
    fs.rmSync(cwd, { recursive: true });
  });
  const env = { ...process.env, CCA_COMPATIBILITY_PRIVATE_KEY_FILE: path.join(cwd, "key.pem") };
  delete env.CCA_COMPATIBILITY_PKCS8;
  delete env.GITHUB_OUTPUT;
  delete env.FORCE_RENEW;
  const run = (...args) => spawnSync(process.execPath, [tool, ...args], { cwd, env, encoding: "utf8" });
  const generate = run("keygen", "key.pem");
  assert.equal(generate.status, 0, generate.stderr);
  const publicKey = generate.stdout.trim();
  assert.match(publicKey, /^[a-f0-9]{64}$/);
  env.CCA_COMPATIBILITY_PUBLIC_KEY = publicKey;
  return { cwd, env, run, publicKey };
}

test("only an authenticated pinned predecessor can move to the default channel", t => {
  const { cwd, env, publicKey } = publisher(t);
  const root = fileURLToPath(new URL("../", import.meta.url));
  const write = (name, value) => fs.writeFileSync(path.join(cwd, name), JSON.stringify(value));
  const read = name => JSON.parse(fs.readFileSync(path.join(cwd, name)));
  const digest = data => crypto.createHash("sha256").update(data).digest("hex");
  const run = (script, ...args) => spawnSync(process.execPath, ["scripts/" + script + ".mjs", ...args],
    { cwd, env, encoding: "utf8" });
  const ok = result => assert.equal(result.status, 0, result.stderr);
  // Build a self-contained publisher with a disposable trust anchor. No real
  // signing key, production envelope or network request is used by this test.
  for (const name of ["scripts/compatibility-identity.mjs", "scripts/pack-schema.mjs",
    "scripts/publish-compatibility.mjs", "scripts/sign-compatibility.mjs",
    "mirror-kit/scripts/lib/catalog-entry.mjs", "mirror-kit/scripts/lib/client-version.mjs", "compatibility/policy.json"]) {
    fs.mkdirSync(path.dirname(path.join(cwd, name)), { recursive: true });
    fs.copyFileSync(path.join(root, name), path.join(cwd, name));
  }
  const packs = "crates/foundation/i18n-pack/packs";
  fs.cpSync(path.join(root, packs), path.join(cwd, packs), { recursive: true });
  const catalog = {
    schemaVersion: 1, publishedAt: new Date().toISOString(), allowedRedirectHosts: [],
    apps: apps.map(app => ({
      id: app + "-desktop", version: "1.0", kind: "desktop", platform: "windows-x64",
      installerKind: "native-installer", sha256: "ab".repeat(32), sizeBytes: 11,
      sources: [{ kind: "official", priority: 1,
        url: "https://github.com/zanescope/cca-app-mirror/releases/download/test/" + app }],
    })),
  };
  write("catalog.json", catalog);
  write("previous-catalog.json", catalog);
  const old = { ...policy, flavorId: "retired-fixture", revision: 2,
    expiresAt: new Date(Date.now() + 90 * 86_400_000).toISOString(),
    catalogUrl: "https://example.org/2/catalog.json", catalogSha256: digest(JSON.stringify(catalog)),
    manifestUrl: "https://example.org/2/packs/manifest.json",
    manifestSha256: digest(fs.readFileSync(path.join(cwd, packs, "manifest.json"))) };
  const key = crypto.createPrivateKey(fs.readFileSync(env.CCA_COMPATIBILITY_PRIVATE_KEY_FILE));
  const signed = data => {
    const payload = JSON.stringify(data);
    const signature = crypto.sign(null, Buffer.from("CCA compatibility feed v1\n" + payload), key);
    return { payload, signature: signature.toString("hex") };
  };
  const previous = signed(old);
  write("compatibility/default.json", { ...channel, publicKey, stateId: digest(old.flavorId),
    previousPayloadSha256: [digest(previous.payload)] });
  const publish = mode => run("publish-compatibility", mode, cwd);
  write("previous.json", { ...previous, signature: "00".repeat(64) });
  assert.notEqual(publish("plan").status, 0);
  write("previous.json", signed({ ...old, revision: 1 }));
  assert.notEqual(publish("plan").status, 0, "even a genuine unlisted payload is rejected");
  write("previous.json", previous);
  ok(publish("plan"));
  const next = read("release.json");
  assert.equal(next.flavorId, "default");
  assert.equal(next.revision, 3, "the identity change alone requires a new revision");
  assert.ok(!fs.existsSync(path.join(cwd, "publish")));
  write("release.json", { ...next, revision: 2 });
  assert.notEqual(publish("sign").status, 0);
  write("release.json", { ...next, flavorId: "unrelated" });
  assert.notEqual(publish("sign").status, 0);
  write("release.json", { ...next, flavorId: old.flavorId });
  assert.notEqual(publish("sign").status, 0);
  write("release.json", next);
  ok(publish("sign"));
  ok(run("sign-compatibility", "verify", "publish/compatibility.json"));
  const snapshot = JSON.parse(read("publish/compatibility.json").payload);
  assert.equal(snapshot.flavorId, policy.flavorId);
  assert.equal(snapshot.revision, 3);
  assert.equal(snapshot.manifestSha256, old.manifestSha256);
  assert.equal(snapshot.catalogSha256, old.catalogSha256);
  env.CCA_COMPATIBILITY_PKCS8 = key.export({ format: "der", type: "pkcs8" }).toString("base64");
  ok(run("sign-compatibility", "check-key"));
  write("compatibility/default.json", channel);
  assert.notEqual(run("sign-compatibility", "check-key").status, 0);
});

test("compatibility publisher pins both manifests, signs offline and rejects mutations", t => {
  const { cwd, env, run, publicKey } = publisher(t);
  assert.notEqual(run("keygen", "key.pem").status, 0, "must not replace the signing key");

  const input = path.join(cwd, "input.json");
  const output = path.join(cwd, "feed.json");
  const release = {
    schemaVersion: 1,
    flavorId: "fixture",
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
  const root = "https://example.org/fixture/";
  env.CCA_COMPATIBILITY_URL = root + "compatibility.json";
  const release = {
    schemaVersion: 1, flavorId: "fixture", revision: 20,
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

test("signer uses client version precedence and closed non-overlapping selector syntax",async t=>{
  const {cwd,run}=publisher(t);
  const rules=[{app:"codex",minVersion:"1.0.0-beta",maxVersion:"1.0.0-rc.10",minimumManagerVersion:"1.1-rc.2",plugin:false}];
  const verify=rules=>{
    const payload={schemaVersion:1,flavorId:"fixture",revision:1,expiresAt:new Date(Date.now()+86400000).toISOString(),rules};
    fs.writeFileSync(path.join(cwd,"release.json"),JSON.stringify(payload));
    return run("sign","release.json","fixture-"+crypto.randomUUID()+".json");
  };
  const signed=verify(rules);
  assert.equal(signed.status,0,signed.stderr);
  for(const field of ["version","minVersion","maxVersion","minimumManagerVersion"]) {
    for(const prefix of ["v","V"]) {
      const accepted=verify([{app:"codex",[field]:prefix+"5.0-rc.2"}]);
      assert.equal(accepted.status,0,accepted.stderr);
    }
    for(const prefix of ["vv","vV","V-"]) {
      assert.notEqual(verify([{app:"codex",[field]:prefix+"5.0-rc.2"}]).status,0,
        "a repeated or malformed version prefix must be rejected: "+field);
    }
    const valid=verify([{app:"codex",[field]:"5.0-rc.2+build.1"}]);
    assert.equal(valid.status,0,valid.stderr);
  }
  for(const invalid of [{version:"1.1"},{minVersion:"1.0.0-rc.11"},{minVersion:"0.0.1.1.1"},{maxVersion:"1..2"},{verified:true}])
    assert.notEqual(verify([{...rules[0], ...invalid}]).status,0);
  const {compareVersions,isStableVersion}=await import("../mirror-kit/scripts/lib/client-version.mjs");
  const cases=JSON.parse(fs.readFileSync(new URL("../tests/fixtures/client_versions.json",import.meta.url)));
  for (const [a,b,order] of cases) assert.equal(compareVersions(a,b),order,a+" / "+b);
  assert.equal(isStableVersion("2.1-rc.1"),false);
  assert.equal(isStableVersion("v2.1+build-5"),true);
});

test("offline staging rejects mixed package/build evidence without changing legacy labels",t=>{
  const {cwd,env,run}=publisher(t);
  env.CCA_COMPATIBILITY_URL="https://fixtures.example.test/channel/compatibility.json";
  fs.writeFileSync(path.join(cwd,"release.json"),JSON.stringify({schemaVersion:1,flavorId:"test",
    revision:40,rules:[],expiresAt:new Date(Date.now()+86400000).toISOString()}));
  const row={id:"codex-desktop",platform:"windows-x64",kind:"desktop",installerKind:"native-installer",
    version:"26.1218.42000",appVersion:"26.1218.42000",packageVersion:"26.1218.5800.0",packageFormat:"msix",
    sha256:"a".repeat(64),sizeBytes:41,sources:[{kind:"official",priority:1,url:"https://fixtures.example.test/Client.msix"}]};
  const stage=changes=>{
    const payload=JSON.stringify({schemaVersion:1,publishedAt:"2026-12-25T00:00:00Z",apps:[{...row,...changes}]});
    fs.writeFileSync(path.join(cwd,"catalog.json"),payload);
    const dest=crypto.randomUUID();
    const result=run("stage","release.json",dest,"--catalog","catalog.json");
    if (result.status===0)assert.equal(fs.readFileSync(path.join(cwd,dest,"40/catalog.json"),"utf8"),payload);
    return result.status;
  };
  assert.equal(stage({}),0);
  assert.equal(stage({version:row.packageVersion}),0);
  assert.notEqual(stage({version:"26.1218.5801.0",appVersion:"26.1218.5801.0"}),0);
  assert.notEqual(stage({appVersion:"26.1216.41000"}),0);
  assert.notEqual(stage({packageFormat:"zip"}),0);
});

test("offline signing refuses non-public source and redirect hosts and requires both reviewed Claude archives on macOS",t=>{
  const {cwd,env,run}=publisher(t);
  env.CCA_COMPATIBILITY_URL="https://fixtures.example.test/channel/compatibility.json";
  const row={id:"claude-desktop",platform:"macos-arm64",kind:"desktop",installerKind:"native-installer",
    version:"3.1.0",sha256:"a".repeat(64),sizeBytes:41};
  const publish=({url="https://mirror.example.test/pkg.dmg",host="download.example.test",rules=[]}={})=>{
    fs.writeFileSync(path.join(cwd,"release.json"),JSON.stringify({schemaVersion:1,flavorId:"test",
      revision:40,rules,expiresAt:new Date(Date.now()+86400000).toISOString()}));
    fs.writeFileSync(path.join(cwd,"catalog.json"),JSON.stringify({schemaVersion:1,publishedAt:"2026-12-25",
      allowedRedirectHosts:[host],apps:[{...row,sources:[{kind:"official",priority:1,url}]}]}));
    return run("stage","release.json",crypto.randomUUID(),"--catalog","catalog.json");
  };
  for(const host of ["127.0.0.1","192.168.2.1","localhost","api.localhost","service.internal","[::1]","[::ffff:7f00:1]"]){
    assert.notEqual(publish({url:"https://"+host+"/pkg.dmg"}).status,0,host+" URL");
    assert.notEqual(publish({host}).status,0,host+" redirect");
  }
  const review={app:"claude",platform:"macos-arm64",verified:true,asarSha256:"a".repeat(64)};
  assert.notEqual(publish({rules:[review]}).status,0);
  assert.equal(publish({rules:[{...review,secondaryAsarSha256:"b".repeat(64)}]}).status,0);
  assert.equal(publish({rules:[{...review,verified:false,plugin:false}]}).status,0);
});

test("a package label cannot mask duplicate or prerelease application versions in a signed history", t => {
  const {cwd,env,run}=publisher(t);
  env.CCA_COMPATIBILITY_URL="https://fixtures.example.test/channel/compatibility.json";
  fs.writeFileSync(path.join(cwd,"release.json"),JSON.stringify({schemaVersion:1,flavorId:"test",
    revision:43,rules:[],expiresAt:new Date(Date.now()+86400000).toISOString()}));
  const row=(appVersion,packageVersion,digest)=>({
    id:"codex-desktop",platform:"windows-x64",kind:"desktop",installerKind:"native-installer",
    version:packageVersion,appVersion,packageVersion,packageFormat:"msix",sha256:digest.repeat(64),
    sizeBytes:41,sources:[{kind:"official",priority:1,url:"https://fixtures.example.test/"+digest+".msix"}]
  });
  function stage(second){
    const apps=[row("26.1218.42000","26.1218.5800.0","a"),second];
    fs.writeFileSync(path.join(cwd,"catalog.json"),JSON.stringify({schemaVersion:1,publishedAt:"2026-12-25T00:00:00Z",apps}));
    return run("stage","release.json",crypto.randomUUID(),"--catalog","catalog.json").status;
  }
  assert.equal(stage(row("26.1217.42000","26.1217.5800.0","b")),0);
  assert.notEqual(stage(row("26.1218.42000","26.1218.5799.0","b")),0);
  assert.notEqual(stage(row("26.1218.42000-rc.2","26.1218.5799.0","b")),0);
});

test("a disposable signed catalog pins five distinct stable releases per desktop and platform", async t => {
  const {buildCatalogArtifacts}=await import("../mirror-kit/scripts/lib/catalog.mjs");
  const {ALLOWED_PLATFORMS}=await import("../mirror-kit/scripts/lib/catalog-entry.mjs");
  const {cwd, env, run}=publisher(t);
  const entries=[];
  for (const platform of ALLOWED_PLATFORMS) for (const app of apps) {
    for (const version of ["3.0.6-beta.1","3.0.5","3.0.4","3.0.3","3.0.2","3.0.1","3.0.0"]) {
      const id=app+"-desktop";
      const fileName=[app,platform,version].join("-")+".zip";
      entries.push({id,platform,version,fileName,kind:"desktop",installerKind:"native-installer",
        sizeBytes:11,sha256:crypto.createHash("sha256").update(fileName).digest("hex")});
    }
  }
  const {manifest,catalogJson,catalogSha256}=buildCatalogArtifacts({entries,githubRepo:"fixture/desktop"});
  assert.equal(manifest.apps.length,ALLOWED_PLATFORMS.size*apps.length*5);
  env.CCA_COMPATIBILITY_URL="https://fixtures.example.test/channel/compatibility.json";
  fs.writeFileSync(path.join(cwd,"catalog.json"),catalogJson);
  fs.writeFileSync(path.join(cwd,"input.json"),JSON.stringify({schemaVersion:1,flavorId:"test",revision:42,
    rules:[{app:"codex",minVersion:"3.0.3-rc.1",maxVersion:"3.0.4",plugin:false}],
    expiresAt:new Date(Date.now()+86400000).toISOString()}));
  const stage=run("stage","input.json","output","--catalog","catalog.json");
  assert.equal(stage.status,0,stage.stderr);
  const check=run("verify","output/compatibility.json");
  assert.equal(check.status,0,check.stderr);
  const payload=JSON.parse(JSON.parse(fs.readFileSync(path.join(cwd,"output/compatibility.json"))).payload);
  assert.equal(payload.catalogSha256,catalogSha256);
  const staged=fs.readFileSync(path.join(cwd,"output/42/catalog.json"));
  assert.equal(staged.toString(),catalogJson);
  for (const platform of ALLOWED_PLATFORMS) for (const app of apps) {
    const rows=JSON.parse(staged).apps.filter(e=>e.platform===platform && e.id===app+"-desktop");
    assert.deepEqual(rows.map(e=>e.version),["3.0.5","3.0.4","3.0.3","3.0.2","3.0.1"]);
    assert.equal(new Set(rows.map(e=>e.sha256)).size,5);
  }
});
