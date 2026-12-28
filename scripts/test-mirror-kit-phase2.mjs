// Offline fixtures for the independently deployable mirror scripts.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import { buildCatalogArtifacts } from "../mirror-kit/scripts/lib/catalog.mjs";
import { fetchDisplayCatalogPackage, resolveMsStorePackageDownload } from "../mirror-kit/scripts/lib/msstore.mjs";
import { downloadAndHashFile, resolveUpstreamCandidate, runProbeCycle, validateUpstreamUrl } from "../mirror-kit/scripts/probe-upstream.mjs";
import { uploadFileToS3 } from "../mirror-kit/scripts/sync-s3.mjs";
import { dispatchAllTargets } from "../mirror-kit/worker/github-dispatcher.mjs";
import { upstreamLookup } from "../mirror-kit/scripts/lib/upstream-http.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const origin = "https://mirror.example.invalid";
const sha = value => createHash("sha256").update(value).digest("hex");
const target = {
  id: "codex-desktop", platform: "macos-arm64", kind: "desktop", installerKind: "native-installer",
  strategy: "sparkle-appcast", appcastUrl: origin + "/appcast.xml",
  fileNameTemplate: "{id}-{version}-{platform}.zip",
};
const temporary = t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-mirror-test-"));
  t.after(() => fs.rmSync(dir, { force: true, recursive: true }));
  return dir;
};
function responseWithCancel(onCancel, status, headers, chunk) {
  return new Response(new ReadableStream({
    start(controller) {
      if (chunk) controller.enqueue(chunk);
    },
    cancel: onCancel,
  }), { status, headers });
}

test("upstream host policy rejects non-public literals including bracketed and mapped IPv6", () => {
  for (const host of [
    "[::]", "[::1]", "[::ffff:127.0.0.1]", "[::ffff:0a00:1]", "[fdff::5]", "[fe80::2]", "[ff02::1]",
    "[2001:db8::1]", "[2001::1]", "[2002:7f00:1::1]", "[64:ff9b::7f00:1]", "[3fff::5]",
    "127.1", "0x7f000001", "100.64.0.2", "169.254.169.254", "198.18.0.1", "192.0.2.1", "224.2.1.3",
    "192.0.0.1", "203.0.113.1", "240.0.0.1", "foo.localhost.", "foo.internal.", "localhost.",
  ]) {
    assert.throws(() => validateUpstreamUrl("https://" + host + "/"), /private|public|loopback/i, host);
  }
  assert.equal(validateUpstreamUrl("https://[2606:4700:4700::1111]/").protocol, "https:");
  assert.equal(validateUpstreamUrl("http://[::1]:8080/", { allowLocalTest: true }).port, "8080");
  assert.throws(() => validateUpstreamUrl("https://10.0.0.1/", { allowLocalTest: true }));
  assert.throws(() => validateUpstreamUrl("https://user:hidden@host.invalid/"), error => !error.message.includes("hidden"));
});

test("socket lookup consumes the single verified DNS answer set, rejecting mixed private records", async () => {
  let lookups = 0;
  const resolve = addresses => new Promise((resolve, reject) => {
    upstreamLookup("download.example.invalid", { all: true },
      (error, records) => error ? reject(error) : resolve(records), (_, options, done) => {
        lookups++;
        assert.ok(options.all);
        done(null, addresses);
      });
  });
  const records = [{ address: "1.1.1.1", family: 4 }, { address: "2606:4700:4700::1111", family: 6 }];
  assert.deepEqual(await resolve(records), records);
  assert.equal(lookups, 1);
  await assert.rejects(resolve([...records, { address: "::ffff:127.0.0.1", family: 6 }]), /non-public/);
  assert.equal(lookups, 2);
});

test("mirror publication workflow passes each optional mirror variable without granting publication", () => {
  const source = fs.readFileSync(path.join(root, ".github/workflows/publish-compatibility.yml"), "utf8");
  for (const name of ["MIRROR_GITCODE_REPO", "MIRROR_WORKER_BASE_URL", "CN_S3_ENDPOINT", "CN_S3_BUCKET", "CN_S3_ADDRESSING_STYLE"]) {
    assert.ok(source.includes(name + ": ${{ vars." + name + " }}"), name);
  }
  assert.ok(source.includes("if: vars.CCA_COMPATIBILITY_PUBLISH != 'enabled'"));
  assert.ok(source.includes("if: vars.CCA_COMPATIBILITY_PUBLISH == 'enabled'"));
});

test("mirror builder rejects private origins and wildcard redirect hosts", () => {
  const entry = { ...target, version: "2", fileName: "pkg.zip", sizeBytes: 2, sha256: sha("ok") };
  for (const exception of [
    { entries: [{ ...entry, sources: [{ url: "https://[fe80::1]/" }] }] },
    { workerBaseUrl: "https://[::1]/" },
    { workerBaseUrl: origin, cnS3Endpoint: "https://127.0.0.1/", cnS3Bucket: "fixture" },
    { extraAllowedRedirectHosts: ["*.example.invalid"] },
  ]) assert.throws(() => buildCatalogArtifacts({ entries: [entry], githubRepo: "fixture/test", ...exception }));
});

test("metadata, HEAD and installer redirects are bounded, checked at each hop and cancelled", async t => {
  const out = path.join(temporary(t), "artifact");
  let cancelled = 0;
  const cancel = () => { cancelled++; };
  const calls = [];
  const meta = await resolveUpstreamCandidate(target, { fetchImpl: async (url, init) => {
    calls.push([url, init]);
    if (url.endsWith(".xml")) return responseWithCancel(cancel, 307, { location: "/feed" });
    return new Response('<item><enclosure url="https://mirror.example.invalid/pkg" sparkle:version="3.0"/></item>');
  } });
  assert.equal(meta.version, "3.0");
  assert.equal(calls.length, 2);
  assert.ok(calls.every(([, init]) => init.signal instanceof AbortSignal && init.redirect === "manual"));
  assert.equal(cancelled, 1);
  await assert.rejects(downloadAndHashFile(meta.url, out, { fetchImpl: async (url, init) => {
    assert.ok(init.signal instanceof AbortSignal);
    assert.equal(url, meta.url);
    return responseWithCancel(cancel, 302, { location: "https://[fd00::9]/" });
  } }), /private|public|loopback/i);
  assert.equal(cancelled, 2);
  for (const [status, headers] of [[302, {}], [503, {}], [301, { location: "/pkg" }]]) {
    const previous = cancelled;
    await assert.rejects(downloadAndHashFile(meta.url, out, {
      fetchImpl: async () => responseWithCancel(cancel, status, headers),
    }));
    assert.equal(cancelled, previous + 1);
  }
  await assert.rejects(downloadAndHashFile(meta.url, out, {
    maxBytes: 12,
    fetchImpl: async () => responseWithCancel(cancel, 200, { "content-length": "13" }, new Uint8Array(13)),
  }), /maxBytes|exceeded/);
  assert.equal(cancelled, 6);
  assert.ok(!fs.existsSync(out));
  const head = await resolveUpstreamCandidate({
    ...target, strategy: "http-redirect", probeUrl: origin + "/pointer", versionRegex: "(3\\.5)",
  }, { fetchImpl: async (url, init) => {
    assert.ok(init.signal instanceof AbortSignal);
    if (url.endsWith("pointer")) {
      assert.equal(init.method, "GET");
      return responseWithCancel(cancel, 302, { location: "/3.5" });
    }
    assert.equal(init.method, "HEAD");
    return responseWithCancel(cancel, 200);
  } });
  assert.equal(head.version, "3.5");
  assert.equal(cancelled, 8);
});

test("bounded metadata reader rejects oversize chunks without text() or json() and closes streams", async t => {
  for (const [limit, check] of [
    [2, fetchImpl => resolveUpstreamCandidate(target, { fetchImpl })],
    [4, fetchImpl => fetchDisplayCatalogPackage({ productId: "9PLM9XGG6VKS", fetchImpl })],
  ]) {
    let cancelled = false;
    await assert.rejects(check(async (_, init) => {
      const response = responseWithCancel(() => { cancelled = true; }, 200, {}, new Uint8Array(limit * 1024 ** 2 + 1));
      response.text = response.json = () => assert.fail("buffered metadata");
      assert.ok(init.signal instanceof AbortSignal);
      return response;
    }), /exceeded/i);
    assert.equal(cancelled, true);
  }
  const outDir = temporary(t);
  await assert.rejects(downloadAndHashFile(origin, path.join(outDir, "download.bin"), {
    maxBytes: 8, fetchImpl: async () => new Response(new Uint8Array(9)),
  }), /maxBytes|exceeded/);
  assert.deepEqual(fs.readdirSync(outDir), []);
});

test("Sparkle fills five distinct stable versions in one pass and reuses immutable history", async t => {
  const outDir = temporary(t);
  const versions = ["2.8", "2.10-rc.1", "2.6", "2.11", "2.10", "2.9", "2.9.0", "2.7", "2.5"];
  const xml = '<rss><channel>' +
    '<item><sparkle:channel>beta</sparkle:channel><enclosure sparkle:version="3.0" url="' + origin + '/beta"/></item>' +
    '<item><enclosure sparkle:deltaFrom="42" sparkle:version="3.1" url="' + origin + '/delta"/></item>' +
    '<item><enclosure sparkle:os="windows" sparkle:version="3.2" url="' + origin + '/win"/></item>' +
    versions.map(version => '<item><enclosure sparkle:shortVersionString="' + version +
      '" url="' + origin + '/' + version + '" sparkle:edSignature="sig-' + version + '"/></item>').join("") +
    '</channel></rss>';
  const requested = [];
  const probe = previousState => runProbeCycle({ previousState, config: { targets: [target] }, outDir,
    fetchImpl: async url => {
      if (url === target.appcastUrl) return new Response(xml);
      const name = new URL(url).pathname.slice(1);
      requested.push(name);
      return new Response(name === "2.10" ? "2.11" : name);
    },
  });
  const first = await probe();
  const slot = "codex-desktop:macos-arm64";
  assert.equal(first.state.entries[slot].version, "2.11");
  assert.equal(first.changed.length, 5);
  assert.deepEqual(first.state.history[slot].map(item => item.version), ["2.9", "2.8", "2.7", "2.6"]);
  assert.ok(first.state.history[slot].every(item => !item.upstreamUrl && !item.sources));
  assert.deepEqual(requested, ["2.11", "2.10", "2.9", "2.8", "2.7", "2.6"]);
  assert.equal((await probe(first.state)).changed.length, 0);
  assert.ok(requested.slice(6).every(name => name === "2.10"));
});

test("catalog reorders imported histories, filters prereleases and notes incomplete desktop slots", () => {
  const entry = (version, platform = "macos-arm64") => ({
    ...target, platform, version, fileName: "Codex-" + version + ".zip", sha256: sha(version), sizeBytes: 1,
  });
  const slot = "codex-desktop:macos-arm64";
  const history = { [slot]: ["3", "12-beta", "8", "7", "9", "6", "1", "2"].map(v => entry(v)) };
  history[slot].push({ ...entry("11"), sha256: sha("10").toUpperCase() });
  const result = buildCatalogArtifacts({
    entries: [entry("10"), entry("9", "macos-x64")], history, githubRepo: "test/repo",
  });
  const releases = result.manifest.apps.filter(app => app.platform === "macos-arm64");
  assert.deepEqual(releases.map(app => app.version), ["10", "9", "8", "7", "6"]);
  assert.equal(result.manifest.desktopHistory.length, 1);
  assert.equal(result.manifest.desktopHistory[0].available, 1);
  assert.equal(result.manifest.desktopHistory[0].platform, "macos-x64");
  assert.ok(result.manifest.desktopHistory[0].note);
  assert.equal(result.sha256SumsText.trim().split("\n").length, 6);
  assert.equal(result.catalogSha256, sha(result.catalogJson));
});

test("catalog package metadata retains legacy labels without inferring a marketing version",()=>{
  const entry=(version,extra={})=>({
    id:"codex-desktop",kind:"desktop",platform:"windows-x64",installerKind:"native-installer",
    fileName:"Codex-"+version+"-windows-x64.msix",version,sha256:sha(version),sizeBytes:512,...extra,
  });
  const active=entry("26.1218.42000",{appVersion:"26.1218.42000",packageVersion:"26.1218.5800.0",packageFormat:"msix"});
  const legacy=entry("26.1217.52222");
  const packageOnly=entry("26.1216.5400.0",{packageVersion:"26.1216.5400.0",packageFormat:"msix"});
  const build=entries=>buildCatalogArtifacts({entries,githubRepo:"test/repo"}).manifest;
  const output=build([active,legacy,packageOnly]);
  assert.equal(output.schemaVersion,1);
  const [first,second,third]=output.apps;
  assert.deepEqual([first.version,first.appVersion,first.packageVersion,first.packageFormat],
    [active.version,active.appVersion,active.packageVersion,"msix"]);
  assert.equal(second.version,legacy.version);
  assert.ok(!Object.hasOwn(second,"appVersion") && !Object.hasOwn(second,"packageVersion"));
  assert.equal(third.version,packageOnly.version);
  assert.equal(third.packageVersion,packageOnly.version);
  assert.ok(!Object.hasOwn(third,"appVersion"));
  const labeled={...active,version:active.packageVersion};
  assert.equal(build([labeled]).apps[0].version,active.packageVersion);
  assert.throws(()=>build([{...labeled,appVersion:"26.1218.5801.0",version:"26.1218.5801.0"}]));
  for(const bad of [{appVersion:"26.1217.3"},{packageVersion:"26.1218.65536.0"},
    {packageVersion:"26.1218.5800"},{packageFormat:"zip"},{packageFormat:"msi"},
    {packageFormat:"MSIX"},{packageFormat:"unknown"},{packageFormat:null}])
    assert.throws(()=>build([{...active,...bad}]));
});

test("a newer package revision cannot outrank a newer application or occupy another history slot",()=>{
  const slot="codex-desktop:windows-x64";
  const entry=(appVersion,build)=>({
    id:"codex-desktop",kind:"desktop",platform:"windows-x64",installerKind:"native-installer",
    fileName:"Codex-"+build+".msix",version:appVersion,appVersion,packageFormat:"msix",
    packageVersion:"26.1218."+build+".0",msixPackageVersion:"26.1218."+build+".0",
    sha256:sha(String(build)),sizeBytes:512,
  });
  const latest=entry("26.1218.42000",1000);
  const others=[entry("26.1218.41000",1100),entry("26.1218.41000",1200),entry("26.1218.40000",1050),
    entry("26.1218.30000",950),entry("26.1218.20000",900),entry("26.1218.10000",850)];
  const {manifest}=buildCatalogArtifacts({entries:[latest],history:{[slot]:others},githubRepo:"test/repo"});
  assert.deepEqual(manifest.apps.map(r=>r.appVersion),[latest.appVersion,...others.slice(1,5).map(r=>r.appVersion)]);
  assert.equal(manifest.apps[1].packageVersion,"26.1218.1200.0");
  assert.equal(manifest.apps[1].sha256,sha("1200"));
});

test("legacy Windows Codex histories preserve same-day order when the counters are incomparable",()=>{
  const versions=["26.1218.5800.0","26.1218.42000","26.1217.9000.0","26.1219.5500.0","26.1217.9100.0"];
  const entries=versions.map(version=>({
    id:"codex-desktop",kind:"desktop",platform:"windows-x64",installerKind:"native-installer",
    fileName:"Codex-"+version+".msix",version,sha256:sha(version),sizeBytes:512,
  }));
  const {manifest}=buildCatalogArtifacts({entries,githubRepo:"test/repo"});
  assert.deepEqual(manifest.apps.map(r=>r.version),[versions[3],versions[0],versions[1],versions[4],versions[2]]);
  assert.ok(manifest.apps.every(row=>!Object.hasOwn(row,"appVersion")&&!Object.hasOwn(row,"packageVersion")));
});


test("a verified MSIX revision replaces the catalog slot without overwriting the previous object",async t=>{
  const outDir=temporary(t);
  const [codex]=JSON.parse(fs.readFileSync(path.join(root,"mirror-kit/upstream-sources.example.json"),"utf8")).targets;
  const appVersion="26.1218.42000";
  let downloads=0;
  const probe=(build,previousState,feedBuild=build)=>runProbeCycle({config:{targets:[codex]},outDir,previousState,
    fetchImpl:async(url,init)=>{
      if(url===codex.versionFeedUrl)return Response.json({packageIdentity:"OpenAI.Codex",
        storeProductId:codex.systemProductId,buildVersion:feedBuild,releaseVersion:appVersion});
      assert.equal(url,codex.url);
      if(init.method!=="HEAD") downloads++;
      return new Response(init.method==="HEAD"?null:build,{headers:{
        "x-ms-meta-package_identity":"OpenAI.Codex","x-ms-meta-architecture":"x64",
        "x-ms-meta-package_version":build,"content-length":String(build.length),etag:'"'+build+'"',
      }});
    }});
  const prior=await probe("26.1218.5800.0");
  const next=await probe("26.1218.5801.0",prior.state);
  assert.equal(next.changed.length,1);
  assert.notEqual(next.changed[0].objectKey,prior.changed[0].objectKey);
  assert.equal(fs.readFileSync(prior.changed[0].localPath,"utf8"),"26.1218.5800.0");
  const output=buildCatalogArtifacts({entries:Object.values(next.state.entries),history:next.state.history,githubRepo:"test/repo"});
  assert.equal(output.manifest.apps.length,1);
  const [row]=output.manifest.apps;
  assert.deepEqual([row.version,row.appVersion,row.packageVersion,row.packageFormat],
    [appVersion,appVersion,"26.1218.5801.0","msix"]);
  assert.equal(row.sha256,sha("26.1218.5801.0"));
  const stale=await probe("26.1218.5800.0",next.state);
  const repeated=await probe("26.1218.5800.0",stale.state);
  assert.equal(downloads,2);
  assert.equal(repeated.changed.length,0);
  assert.equal(repeated.state.entries["codex-desktop:windows-x64"].packageVersion,row.packageVersion);
  const lagged=await probe("26.1218.5800.0",next.state,"26.1218.5801.0");
  assert.equal(downloads,2,"the release feed can already point at the latest package");
  assert.equal(lagged.changed.length,0);
  const isolated=await probe("26.1218.5801.0");
  assert.equal(isolated.changed[0].objectKey,next.changed[0].objectKey);
  const legacy=structuredClone(prior.state);
  const unversioned=legacy.entries["codex-desktop:windows-x64"];
  delete unversioned.appVersion;
  delete unversioned.packageVersion;
  delete unversioned.msixPackageVersion;
  unversioned.fileName=unversioned.fileName.replace("-pkg-26.1218.5800.0","");
  unversioned.objectKey=unversioned.objectKey.replace("-pkg-26.1218.5800.0","");
  const upgraded=await probe("26.1218.5801.0",legacy);
  assert.equal(upgraded.changed[0].objectKey,next.changed[0].objectKey);
  assert.notEqual(upgraded.changed[0].objectKey,unversioned.objectKey);
});

test("one temporary metadata race or incomplete transfer never cancels another valid desktop",async t=>{
  const [codex]=JSON.parse(fs.readFileSync(path.join(root,"mirror-kit/upstream-sources.example.json"),"utf8")).targets;
  const direct={...target,id:"claude-desktop",strategy:"direct-url",version:"1.5",url:origin+"/valid"};
  const fallback={...target,id:"antigravity-desktop",strategy:"direct-url",version:"1.5",url:origin+"/truncated"};
  const fetchImpl=async(url,init)=>{
    if(url===codex.versionFeedUrl) return Response.json({});
    if(url===direct.url)return new Response("valid");
    if(url===fallback.url)return new Response("short",{headers:{"content-length":"50"}});
    assert.equal(url,codex.url);
    return new Response(init.method==="HEAD"?null:"package",{headers:{
      "x-ms-meta-package_identity":"OpenAI.Codex","x-ms-meta-architecture":"x64",
      "x-ms-meta-package_version":"26.1218.5800.0","content-length":"7",
      etag:init.method==="HEAD"?'"before"':'"after"',
    }});
  };
  const probe=targets=>runProbeCycle({config:{targets},outDir:temporary(t),fetchImpl});
  const result=await probe([direct,codex,fallback]);
  assert.deepEqual(result.changed.map(x=>x.id),[direct.id]);
  assert.equal(result.failed.length,2);
  assert.ok(result.failed.every(f=>f.reason==="upstream-unavailable"));
  await assert.rejects(probe([codex]),/changed during download/);
  await assert.rejects(probe([fallback]),/Truncated/);
  await assert.rejects(probe([direct,{...fallback,url:direct.url,sha256:sha("different")}]),/SHA-256/);
});

test("known applications are ranked before unknown package-only entries, without swapping mixed slots",()=>{
  const entries=[[2,5],[3,null],[5,4]].map(([build,app])=>({
    id:"codex-desktop",kind:"desktop",platform:"windows-x64",installerKind:"native-installer",
    version:"2.1."+build+".0",packageVersion:"2.1."+build+".0",packageFormat:"msix",
    ...(app && {appVersion:"2.1."+app}),sha256:sha(String(build)),sizeBytes:512,fileName:"Codex-"+build+".msix"
  }));
  const {manifest}=buildCatalogArtifacts({entries,githubRepo:"test/repo"});
  assert.deepEqual(manifest.apps.map(r=>r.version),["2.1.2.0","2.1.5.0","2.1.3.0"]);
  const alias={...entries[0]};
  delete alias.appVersion;
  const overlap=buildCatalogArtifacts({entries:[alias,...entries],githubRepo:"test/repo"});
  assert.deepEqual(overlap.manifest.apps.map(r=>r.appVersion),["2.1.5","2.1.4",undefined]);
});

test("Sparkle distinguishes app labels and builds, selecting only the newest build of the same app", async t=>{
  const outDir=temporary(t);
  const appcast='<rss><channel>'+[
    ['5.3','110'],['5.3','115'],['5.2','120'],[null,'4'],
  ].map(([label,build])=>'<item><enclosure '+(label?'sparkle:shortVersionString="'+label+'" ':'')+
    'sparkle:version="'+build+'" url="/'+build+'.zip"/></item>').join("")+'</channel></rss>';
  const response=await runProbeCycle({config:{targets:[target]},outDir,
    fetchImpl:async url=>new Response(url===target.appcastUrl?appcast:url)});
  const {manifest}=buildCatalogArtifacts({entries:Object.values(response.state.entries),
    history:response.state.history,githubRepo:"test/repo"});
  assert.deepEqual(manifest.apps.map(r=>[r.version,r.appVersion,r.packageVersion,r.packageFormat]),[
    ["5.3","5.3","115","zip"],["5.2","5.2","120","zip"],["4",undefined,"4","zip"],
  ]);
});

test("an expired historical Sparkle asset cannot erase the current release or block older valid items", async t => {
  const outDir = temporary(t);
  const xml = [3, 2, 1].map(n => '<item><enclosure url="/' + n + '" sparkle:version="' + n + '"/></item>').join("");
  const result = await runProbeCycle({
    config: { targets: [target] }, outDir,
    fetchImpl: async url => url === target.appcastUrl ? new Response(xml)
      : url.endsWith("2") ? new Response(null, { status: 404 }) : new Response(url),
  });
  assert.deepEqual(result.changed.map(item => item.version), ["3", "1"]);
  assert.equal(result.failed[0].version, "2");
  assert.equal(result.state.entries["codex-desktop:macos-arm64"].version, "3");
});

test("public mirror scripts can build a five-version candidate without the manager checkout", async t => {
  const dir = temporary(t);
  fs.cpSync(path.join(root, "mirror-kit/scripts"), path.join(dir, "scripts"), { recursive: true });
  const program = [
    "import { runProbeCycle } from './scripts/probe-upstream.mjs';",
    "import { buildCatalogArtifacts } from './scripts/lib/catalog.mjs';",
    "const target = " + JSON.stringify(target) + ";",
    "const fetchImpl = async url => new Response(url === target.appcastUrl ? [5, 4, 3, 2, 1].map(n => " +
      "'<item><enclosure url=\"/' + n + '\" sparkle:version=\"' + n + '\"/></item>').join('') : url);",
    "const { state } = await runProbeCycle({ config: { targets: [target] }, outDir: 'out', fetchImpl });",
    "const { catalogJson } = buildCatalogArtifacts({ entries: Object.values(state.entries), history: state.history, githubRepo: 'test/repo' });",
    "console.log(catalogJson);",
  ].join("\n");
  const result = spawnSync(process.execPath, ["--input-type=module", "-e", program], {
    cwd: dir, timeout: 15_000, encoding: "utf8", env: { SystemRoot: process.env.SystemRoot },
  });
  assert.equal(result.status, 0, result.stderr);
  const apps = JSON.parse(result.stdout).apps;
  assert.deepEqual(apps.map(item => item.version), ["5", "4", "3", "2", "1"]);
  for (const app of apps) assert.equal(app.sha256, sha(origin + "/" + app.version));
});

test("stale non-Sparkle responses neither rotate the active slot nor evict a newer stable version",async t=>{
  const slot="codex-desktop:macos-arm64";
  const outDir=temporary(t);
  const fetchImpl=async url=>new Response(url);
  let previousState;
  for (const version of ["6","7","8","9","10","5"]) {
    const direct={...target,strategy:"direct-url",version,url:origin+"/"+version};
    const result=await runProbeCycle({config:{targets:[direct]},outDir,previousState,fetchImpl});
    previousState=result.state;
    if(version==="5") {
      assert.equal(result.state.entries[slot].version,"10");
      assert.deepEqual(result.state.history[slot].map(entry=>entry.version),["9","8","7","6"]);
      assert.equal(result.changed.length,0);
    }
  }
  const selected={...target,strategy:"direct-url",version:"8",url:origin+"/8",sha256:sha(origin+"/8")};
  const pinned=await runProbeCycle({config:{targets:[selected]},outDir,previousState,fetchImpl});
  assert.equal(pinned.state.entries[slot].version,"8");
  assert.deepEqual(pinned.state.history[slot].map(entry=>entry.version),["10","9","7","6"]);
});

test("independent failed upstream does not erase the previous slot or block a healthy target", async t => {
  const outDir = temporary(t);
  const direct = { ...target, id: "claude-desktop", strategy: "direct-url", version: "2.0", url: origin + "/new" };
  const slot = "codex-desktop:macos-arm64";
  const previousState = { entries: { [slot]: { ...target, version: "3.0", sha256: sha("3") } } };
  const result = await runProbeCycle({
    config: { targets: [target, direct] }, outDir, previousState,
    fetchImpl: async url => url === target.appcastUrl ? new Response(null, { status: 503 }) : new Response("new"),
  });
  assert.equal(result.changed.length, 1);
  assert.deepEqual(result.state.entries[slot], previousState.entries[slot]);
  assert.equal(result.failed.length, 1);
  assert.equal(result.failed[0].slotKey, slot);
  assert.equal(result.changed[0].id, "claude-desktop");
});

const productId = "9PLM9XGG6VKS";
const storePackage = arch => ({
  PackageFullName: "Desktop_1.2.3.4_" + arch + "__publisher",
  Architectures: [arch],
  PackageFormat: "Msix",
  FulfillmentData: { WuCategoryId: "fixture" },
});
const display = Packages => Response.json({ Products: [{ DisplaySkuAvailabilities: [{ Sku: { Properties: { Packages } } }] }] });

test("Microsoft Store binds DisplayCatalog and FE3 to one architecture and one exact package", async () => {
  const candidates = [storePackage("neutral"), storePackage("x64"), storePackage("arm64")];
  const arm = await fetchDisplayCatalogPackage({ productId, architecture: "arm64", fetchImpl: async () => display(candidates) });
  assert.equal(arm.packageFullName, storePackage("arm64").PackageFullName);
  await assert.rejects(fetchDisplayCatalogPackage({ productId, architecture: "arm64",
    fetchImpl: async () => display([{ ...storePackage("x64"), Architectures: ["arm64"] }]),
  }), /package|architecture/i);
  let calls = 0;
  await assert.rejects(resolveMsStorePackageDownload({ productId, architecture: "arm64",
    fetchImpl: async (url, init) => {
      calls++;
      assert.ok(init.signal instanceof AbortSignal);
      if (url.includes("displaycatalog")) return display([storePackage("arm64")]);
      if (init.body.includes("GetCookie")) return new Response("<EncryptedData>x</EncryptedData><Expiration>y</Expiration>");
      assert.match(init.body, /OSArchitecture=ARM64/);
      return new Response('<UpdateIdentity UpdateID="aaaa" RevisionNumber="1"/><File FileName="Desktop.msix" Digest="' +
        Buffer.alloc(20, 1).toString("base64") + '" Size="100" InstallerSpecificIdentifier="' +
        storePackage("x64").PackageFullName + '"/>');
    },
  }), /matching MSIX/);
  assert.equal(calls, 3);
  await assert.rejects(resolveUpstreamCandidate({
    ...target, strategy: "msstore", platform: "windows-x64", architecture: "arm64", productId,
  }, { fetchImpl: async () => assert.fail("mismatched configured architecture") }), /architecture/i);
});

test("signed S3 and dispatch requests have deadlines, forbid redirects and close bodies", async t => {
  const filePath = path.join(temporary(t), "installer");
  fs.writeFileSync(filePath, "test");
  let cancelled = 0;
  const calls = [];
  const fetchImpl = async (_url, init) => {
    calls.push(init);
    return responseWithCancel(() => { cancelled++; }, 302, { location: origin });
  };
  await assert.rejects(uploadFileToS3({ filePath, objectKey: "test", endpoint: origin, bucket: "mirror",
    accessKeyId: "fixture", secretAccessKey: "fixture", skipIfMatched: true, fetchImpl,
  }), /HEAD/);
  const result = await dispatchAllTargets({
    GITHUB_DISPATCH_TOKEN: "fixture", DISPATCH_TARGETS: JSON.stringify([{ repo: "test/repo", workflow: "test.yml" }]),
  }, fetchImpl);
  assert.equal(result[0].ok, false);
  assert.ok(calls.every(call => call.redirect === "error" && call.signal instanceof AbortSignal));
  assert.equal(cancelled, 2);
});

function localCatalog() {
  return {
    schemaVersion: 1,
    publishedAt: "2026-12-28T00:00:00Z",
    allowedRedirectHosts: ["release-assets.githubusercontent.com", "objects.githubusercontent.com"],
    apps: ["codex", "claude", "antigravity"].map(id => ({
      id: id + "-desktop", platform: "windows-x64", kind: "desktop", installerKind: "native-installer",
      version: "1.0", sizeBytes: 42, sha256: sha(id),
      sources: [{ priority: 1, kind: "mirror", url: "https://github.com/zanescope/cca-app-mirror/releases/download/fixture/" + id + ".exe" }],
    })),
  };
}

// No production credentials or live requests. The preload intercepts every
// network operation and supplies only the expected fixture endpoints.
function localPublisher(t, mode, catalog, env = {}, status = 404) {
  const base = temporary(t);
  const dir = path.join(base, "trial");
  if (mode === "plan") {
    fs.mkdirSync(dir);
    fs.writeFileSync(path.join(dir, "catalog.json"), JSON.stringify(catalog));
  }
  const stub = path.join(base, "offline.mjs");
  fs.writeFileSync(stub, [
    "import assert from 'node:assert/strict';",
    "globalThis.fetch = async (url, init) => {",
    "  assert.equal(init.redirect, 'error'); assert.ok(init.signal instanceof AbortSignal);",
    "  if (url.endsWith('/compatibility-feed/compatibility.json')) return new Response(null, {status: " + status + "});",
    "  if (url.endsWith('/cca-app-mirror/main/catalog/catalog.json')) return Response.json(" + JSON.stringify(catalog) + ");",
    "  throw new Error('unexpected network operation');",
    "};",
  ].join("\n"));
  const result = spawnSync(process.execPath, [
    "--import", pathToFileURL(stub).href, "scripts/publish-compatibility.mjs", mode, dir,
  ], { cwd: root, encoding: "utf8", timeout: 15_000, env: { SystemRoot: process.env.SystemRoot, ...env } });
  return { ...result, dir };
}

test("read-only preflight can preview revision 1 on a missing feed and only on HTTP 404", t => {
  const result = localPublisher(t, "preflight", localCatalog());
  assert.equal(result.status, 0, result.stderr);
  assert.equal(JSON.parse(fs.readFileSync(path.join(result.dir, "release.json"))).revision, 1);
  assert.deepEqual(fs.readdirSync(result.dir).sort(), ["catalog.json", "release.json"]);
  for (const status of [403, 500]) {
    const failed = localPublisher(t, "preflight", localCatalog(), {}, status);
    assert.notEqual(failed.status, 0);
    assert.ok(!fs.existsSync(path.join(failed.dir, "release.json")));
  }
});

test("publisher validates exact per-track paths, redirects and the five-stable-version ceiling", t => {
  const env = {
    MIRROR_GITCODE_REPO: "test/mirror", MIRROR_WORKER_BASE_URL: origin + "/prod",
    CN_S3_ENDPOINT: "https://objects.example.invalid", CN_S3_BUCKET: "fixture",
  };
  const data = localCatalog();
  data.allowedRedirectHosts.push("api.gitcode.com", "file-cdn.gitcode.com", "gitcode.com", "fixture.objects.example.invalid");
  const sources = data.apps[0].sources;
  sources.push(
    { priority: 2, kind: "mirror", url: "https://api.gitcode.com/api/v5/repos/test/mirror/releases/fixture/attach_files/codex.exe/download" },
    { priority: 3, kind: "mirror", url: origin + "/prod/dl/codex-desktop/1.0/windows-x64/codex.exe" },
  );
  const plan = value => localPublisher(t, "plan", value, env);
  const accepted = plan(data);
  assert.equal(accepted.status, 0, accepted.stderr);
  assert.notEqual(localPublisher(t, "plan", data).status, 0);
  assert.notEqual(plan({ ...data, allowedRedirectHosts: [...data.allowedRedirectHosts, "extra.example.invalid"] }).status, 0);
  for (const url of [
    origin + "/prod-new/dl/file", origin + "/prod/dl/other/1.0/windows-x64/file",
    origin + "/prod/dl/codex-desktop/1.0/windows-x64/file?key=bad",
    "https://api.gitcode.com/api/v5/repos/other/mirror/releases/fixture/attach_files/codex.exe/download",
    "https://github.com/zanescope/cca-app-mirror/releases/download/tag/file%2fextra",
  ]) {
    const denied = structuredClone(data);
    denied.apps[0].sources[0].url = url;
    assert.notEqual(plan(denied).status, 0, url);
  }
  for (const versions of [["1.1-rc.1"], ["1.0.0"], ["2", "3", "4", "5", "6"]]) {
    const denied = localCatalog();
    denied.apps.push(...versions.map(version => ({ ...denied.apps[0], version, sha256: sha(version) })));
    assert.notEqual(plan(denied).status, 0, versions.join(","));
  }
});
