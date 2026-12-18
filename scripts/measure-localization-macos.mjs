// Profile the existing reviewed archive fixtures. Keep the local client untouched.
// A different client build must pass the release tests before it can be compared.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import assert from "node:assert/strict";

export function measurements(log, client, phases, inputs) {
  const rows = [];
  let plan = new Map();
  let sources = new Map();
  for (const line of log.split(/\r?\n/)) {
    const entry = /^(PLAN|SOURCE) (\w+) zh-CN ([\w-]+) (.+)$/.exec(line);
    if (entry) {
      const [, kind, app, archive, data] = entry;
      const key = app + "/" + archive;
      const set = kind === "SOURCE" ? sources : plan;
      assert.ok(Object.hasOwn(inputs, key) && !set.has(key), "unexpected or duplicate archive");
      set.set(key, data);
    }
    const measure = /^MEASURE (cold|warm|restart) (.+)$/.exec(line);
    if (!measure) continue;
    const row = JSON.parse(measure[2]);
    assert.equal(row.client, client);
    assert.equal(measure[1], phases[rows.length]);
    assert.ok(row.peakBytes > 0 && row.elapsedMs >= 0 && row.cpuMs >= 0);
    assert.deepEqual(Object.fromEntries(sources), inputs, "source changed");
    assert.deepEqual([...plan.keys()].sort(), Object.keys(inputs).sort(), "incomplete plan");
    const planSha256 = createHash("sha256").update(JSON.stringify([...plan].sort())).digest("hex");
    rows.push({ phase: measure[1], ...row, planSha256 });
    plan = new Map();
    sources = new Map();
  }
  assert.equal(rows.length, phases.length, "missing measurement");
  assert.ok(!plan.size && !sources.size, "unfinished measurement");
  return rows;
}

async function main(client) {
  assert.equal(process.platform, "darwin");
  assert.ok(["codex", "claude", "antigravity"].includes(client), "select codex, claude or antigravity");
  const env = { ...process.env, CCA_MEASURE_PAIR: client, CCA_MEASURE_REGION: "baseline", CCA_MEASURE_PLANS: "1" };
  delete env.CCA_MEASURE_RESTART;
  const inputs = {};
  for (const archive of client === "claude" ? ["app", "ion-dist"] : ["app"]) {
    const path = client === "claude" ? join(env.CCA_CLAUDE_DIR, archive + ".asar")
      : client === "codex" ? env.CCA_CODEX_ASAR : env.CCA_AG_ASAR;
    const hash = createHash("sha256");
    for await (const block of createReadStream(realpathSync(path))) hash.update(block);
    inputs[client + "/" + archive] = hash.digest("hex");
  }
  const cache = realpathSync(mkdtempSync(join(tmpdir(), "cca-sample-")));
  env.CCA_MEASURE_CACHE_DIR = cache;
  function sample(phases) {
    const run = spawnSync("cargo", ["test", "--release", "--locked", "-p", "workbench",
      "--test", "release_localization", "--", "--ignored", "--nocapture", "--test-threads=2", "--exact", client + "_release"],
    { env, encoding: "utf8", maxBuffer: 64 * 1024 * 1024, stdio: ["ignore", "pipe", "inherit"] });
    assert.equal(run.status, 0, "reviewed release fixture failed");
    return measurements(run.stdout, client, phases, inputs);
  }
  try {
    const pair = sample(["cold", "warm"]);
    env.CCA_MEASURE_RESTART = "1";
    const rows = [...pair, ...sample(["restart"])];
    assert.equal(new Set(rows.map(row => row.planSha256)).size, 1, "patch output changed");
    console.log(JSON.stringify({ inputs, rows }));
  } finally {
    rmSync(cache, { recursive: true, force: true });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main(process.argv[2]);
