import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { examine, examineCodexDatabases, historyRoots } from "./check-uninstall-history.mjs";

test("Mac CLI overrides and both desktop profiles use separate history roots", () => {
  const home = "/Users/临时 用户";
  const mac = { platform: "darwin", home };
  const defaults = historyRoots(mac);
  assert.ok(defaults.codex.includes(home + "/.codex/archived_sessions"));
  assert.ok(defaults.claude.includes(home + "/.claude/file-history"));
  const roots = historyRoots({ ...mac, env: {
    CODEX_HOME: "/Volumes/isolated/codex", CLAUDE_CONFIG_DIR: "/Volumes/isolated/claude",
    APPDATA: "invalid", LOCALAPPDATA: "invalid",
  } });
  assert.ok(roots.codex.includes("/Volumes/isolated/codex/session_index.jsonl"));
  assert.ok(roots.claude.includes("/Volumes/isolated/claude/projects"));
  assert.ok(roots.claude.includes(home + "/Library/Application Support/Claude/claude-code-sessions"));
  assert.ok(roots.claude.includes(home + "/Library/Application Support/Claude-3p/local-agent-mode-sessions"));
  assert.ok(roots.antigravity.includes(home + "/Library/Application Support/Antigravity IDE/User/History"));
  assert.ok(roots.antigravity.includes(home + "/.gemini/antigravity-cli/conversations"));
  assert.throws(() => historyRoots({ ...mac, env: { CODEX_HOME: "relative" } }));
  assert.throws(() => historyRoots({ ...mac, platform: "linux" }));
});

test("Windows preserves roaming and MSIX scopes without accepting path components", () => {
  const roots = historyRoots({
    platform: "win32", home: "C:/fixture",
    env: { APPDATA: "C:/roaming", LOCALAPPDATA: "C:/local" },
    packageNames: ["Claude_a", "Anthropic.Claude_b", "Claude_a/unsafe", "unrelated"],
  });
  assert.ok(roots.claude.includes("C:\\roaming\\Claude-3p\\local-agent-mode-sessions"));
  assert.equal(roots.claude.filter(path => path.includes("\\Packages\\")).length, 8);
  assert.ok(roots.claude.every(path => !path.includes("unsafe")));
  assert.ok(roots.antigravity.includes("C:\\roaming\\Antigravity\\User\\History"));
});

test("isolated prefix verification distinguishes append, rewrite, missing and new files", t => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "cca-history-test-")));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const history = join(dir, "sessions");
  mkdirSync(history);
  for (const name of ["append", "replace", "short", "missing"]) writeFileSync(join(history, name), "prior");
  const before = examine("codex", [history]);
  assert.equal(before.stats.files, 4);
  appendFileSync(join(history, "append"), " new");
  writeFileSync(join(history, "replace"), "other");
  writeFileSync(join(history, "short"), "p");
  rmSync(join(history, "missing"));
  writeFileSync(join(history, "added"), "new");
  const { stats } = examine("codex", [history], before.files);
  assert.deepEqual(stats, {
    app: "codex", files: 4, bytes: 18, skippedLinks: 0, errors: 0,
    missing: 1, changed: 2, appended: 1, added: 1,
  });
});

test("history verification skips both linked roots and linked ancestors", t => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "cca-history-links-")));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const history = join(dir, "sessions");
  mkdirSync(history);
  writeFileSync(join(history, "replace"), "prior");
  const link = join(dir, "link");
  try {
    symlinkSync(history, link, process.platform === "win32" ? "junction" : "dir");
  } catch (error) {
    if (process.platform === "win32" && error.code === "EPERM") {
      return t.skip("This Windows sandbox cannot create a junction fixture");
    }
    throw error;
  }
  const linked = examine("codex", [link, join(link, "replace")]);
  assert.equal(linked.stats.files, 0);
  assert.equal(linked.stats.skippedLinks, 2);
});

function databaseFixture(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "cca-history-库 #%-")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const root = join(home, "state_5.sqlite");
  const nested = join(home, "sqlite", "state_5.sqlite");
  mkdirSync(join(home, "sqlite"));
  return { home, root, nested };
}

function seedThreads(file) {
  const db = new DatabaseSync(file);
  db.exec(`
    PRAGMA journal_mode=WAL;
    CREATE TABLE threads(id TEXT PRIMARY KEY, rollout_path TEXT, archived INTEGER);
    INSERT INTO threads VALUES ('private-a','sessions/a.jsonl',0),('private-b','archive/b.jsonl',1);
  `);
  return db;
}

test("Codex checks only the highest canonical generation across both locations", async t => {
  const { home, root } = databaseFixture(t);
  seedThreads(root).close();
  const sixth = join(home, "sqlite", "state_6.sqlite");
  seedThreads(sixth).close();
  for (const name of ["state_09.sqlite", "state_0.sqlite", "state_7.sqlite.bak", "state_18446744073709551616.sqlite"]) {
    writeFileSync(join(home, name), "not a managed generation");
  }
  const { indexes } = await examineCodexDatabases(home);
  assert.deepEqual([...indexes.keys()], ["sqlite/state_6.sqlite"]);
  const tenth = join(home, "state_10.sqlite");
  writeFileSync(tenth, "invalid");
  const broken = await examineCodexDatabases(home);
  assert.equal(broken.stats.errors, 1);
  assert.equal(broken.stats.databases, 0);
  rmSync(tenth);
  seedThreads(tenth).close();
  seedThreads(join(home, "sqlite", "state_10.sqlite")).close();
  const newest = await examineCodexDatabases(home);
  assert.deepEqual([...newest.indexes.keys()], ["state_10.sqlite", "sqlite/state_10.sqlite"]);
  rmSync(tenth);
  assert.equal((await examineCodexDatabases(home, newest.indexes)).stats.missing, 2);
  rmSync(sixth);
  assert.equal((await examineCodexDatabases(home, indexes)).stats.missing, 2);
});

test("the SQLite CLI resolves the default .codex under an isolated user home", t => {
  const { home } = databaseFixture(t);
  const codex = join(home, ".codex");
  mkdirSync(codex);
  seedThreads(join(codex, "state_5.sqlite")).close();
  for (const dir of [".codex/sessions", ".claude/projects", ".gemini/antigravity/brain"]) {
    mkdirSync(join(home, dir), { recursive: true });
    writeFileSync(join(home, dir, "fixture"), "fixture");
  }
  const cli = fileURLToPath(new URL("./check-uninstall-history.mjs", import.meta.url));
  const result = spawnSync(process.execPath, [cli, "--codex-sqlite"], {
    input: "\n", encoding: "utf8", timeout: 10000,
    env: { HOME: home, USERPROFILE: home, APPDATA: home, LOCALAPPDATA: home, SystemRoot: process.env.SystemRoot },
  });
  const report = { app: "codex-sqlite", databases: 1, threads: 2, archived: 1, errors: 0 };
  assert.equal(result.stdout.split(/\r?\n/)[0], JSON.stringify(report));
  // The full history inventory is only supported on Windows and macOS.
  if (["win32", "darwin"].includes(process.platform)) {
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim().split(/\r?\n/).at(-1), JSON.stringify({ ...report, missing: 0, changed: 0, added: 0 }));
  }
});

test("Codex checks both locations across a WAL checkpoint, commitment and independent reopen", async t => {
  const { home, root, nested } = databaseFixture(t);
  seedThreads(nested).close();
  const writer = seedThreads(root);
  let baseline;
  try {
    writer.exec("BEGIN IMMEDIATE; INSERT INTO threads VALUES ('private-c','sessions/c.jsonl',0)");
    baseline = await examineCodexDatabases(home);
    assert.deepEqual(baseline.stats, { app: "codex-sqlite", databases: 2, threads: 4, archived: 2, errors: 0 });
    for (const index of baseline.indexes.values()) {
      for (const entry of index) assert.doesNotMatch(JSON.stringify(entry), /private-|jsonl/);
    }
    writer.exec("COMMIT");
    assert.equal((await examineCodexDatabases(home, baseline.indexes)).stats.added, 1);
  } finally {
    writer.close();
  }
  const after = await examineCodexDatabases(home, baseline.indexes);
  assert.deepEqual(after.stats, { app: "codex-sqlite", databases: 2, threads: 5, archived: 2,
    errors: 0, missing: 0, changed: 0, added: 1 });
  for (const file of [root, nested]) {
    for (const suffix of ["-shm", "-wal", "-journal"]) assert.equal(existsSync(file + suffix), false);
  }
});

test("same row count cannot mask a lost thread, changed archive flag or remapped rollout", async t => {
  const { home, root, nested } = databaseFixture(t);
  seedThreads(root).close();
  seedThreads(nested).close();
  const { indexes } = await examineCodexDatabases(home);
  const writer = new DatabaseSync(root);
  writer.exec(`
    DELETE FROM threads WHERE id='private-b';
    INSERT INTO threads VALUES ('private-d','sessions/d.jsonl',0);
    UPDATE threads SET archived=1 WHERE id='private-a';
  `);
  writer.close();
  const second = new DatabaseSync(nested);
  second.exec("UPDATE threads SET rollout_path='changed' WHERE id='private-a'");
  second.close();
  const { stats } = await examineCodexDatabases(home, indexes);
  assert.deepEqual(stats, { app: "codex-sqlite", databases: 2, threads: 4, archived: 2,
    errors: 0, missing: 1, changed: 2, added: 1 });
  rmSync(nested);
  assert.equal((await examineCodexDatabases(home, indexes)).stats.missing, 3);
});

test("an empty, unreadable or incomplete Codex database cannot count as evidence", async t => {
  const { home, root, nested } = databaseFixture(t);
  const errors = async () => assert.equal((await examineCodexDatabases(home)).stats.errors, 1);
  await assert.rejects(examineCodexDatabases("relative"));
  await errors();
  const writer = seedThreads(root);
  writer.exec("DELETE FROM threads");
  writer.close();
  await errors();
  writeFileSync(root, "invalid");
  await errors();
  rmSync(root);
  seedThreads(nested).close();
  for (const suffix of ["-wal", "-shm", "-journal"]) {
    writeFileSync(nested + suffix, "");
    await errors();
    rmSync(nested + suffix);
  }
  assert.equal((await examineCodexDatabases(home)).stats.errors, 0);
});

test("Codex refuses linked databases, sidecars and parent directories", async t => {
  const { home, root, nested } = databaseFixture(t);
  seedThreads(nested).close();
  for (const suffix of ["", "-wal", "-shm", "-journal"]) {
    try {
      symlinkSync(nested, root + suffix);
    } catch (error) {
      if (process.platform === "win32" && error.code === "EPERM") return t.skip("Cannot create links");
      throw error;
    }
    assert.equal((await examineCodexDatabases(home)).stats.errors, 1);
    rmSync(root + suffix);
  }
  const alias = join(home, "alias");
  symlinkSync(join(home, "sqlite"), alias, process.platform === "win32" ? "junction" : "dir");
  assert.equal((await examineCodexDatabases(alias)).stats.databases, 0);
});
