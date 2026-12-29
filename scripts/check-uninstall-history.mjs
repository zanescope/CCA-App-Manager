// Windows and macOS acceptance guard. No application writes or conversation names in output.
// Keep only in-memory fingerprints while the isolated acceptance runs in another process.
import { createHash } from "node:crypto";
import { closeSync, lstatSync, openSync, readSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, posix, win32 } from "node:path";
import { createInterface } from "node:readline/promises";
import { pathToFileURL } from "node:url";

// Pure path projection. No shell startup, discovery or environment reads on import.
export function historyRoots({ platform, home, env = {}, packageNames = [] }) {
  if (!["darwin", "win32"].includes(platform)) throw new Error("Unsupported platform");
  const paths = platform === "win32" ? win32 : posix;
  const under = (base, ...parts) => {
    if (!base || !paths.isAbsolute(base)) throw new Error("Expected an absolute history root");
    return paths.join(base, ...parts);
  };
  const codex = env.CODEX_HOME || under(home, ".codex");
  const claude = env.CLAUDE_CONFIG_DIR || under(home, ".claude");
  const roots = {
    codex: ["sessions", "archived_sessions", "history.jsonl", "session_index.jsonl"].map(p => under(codex, p)),
    claude: ["projects", "sessions", "file-history", "history.jsonl"].map(p => under(claude, p)),
    antigravity: ["antigravity", "antigravity-ide", "antigravity-cli"].flatMap(app =>
      ["conversations", "brain", "knowledge"].map(p => under(home, ".gemini", app, p))),
  };
  const base = platform === "darwin" ? under(home, "Library", "Application Support") : env.APPDATA;
  const profileBases = [base];
  if (platform === "win32") {
    for (const name of packageNames) {
      if (/^(?:anthropic\.)?claude_[a-z0-9._-]+$/i.test(name)) {
        profileBases.push(under(env.LOCALAPPDATA, "Packages", name, "LocalCache", "Roaming"));
      }
    }
  }
  for (const profile of profileBases) {
    for (const name of ["Claude", "Claude-3p"]) {
      for (const dir of ["claude-code-sessions", "local-agent-mode-sessions"]) {
        roots.claude.push(under(profile, name, dir));
      }
    }
  }
  for (const name of ["Antigravity", "Antigravity IDE"]) {
    roots.antigravity.push(under(base, name, "User", "History"));
  }
  return roots;
}

function linkedAncestor(path) {
  for (let dir = dirname(path); ; dir = dirname(dir)) {
    if (lstatSync(dir, { throwIfNoEntry: false })?.isSymbolicLink()) return true;
    if (dirname(dir) === dir) return false;
  }
}

function digestPrefix(file, size, buffer) {
  const hash = createHash("sha256");
  const fd = openSync(file, "r");
  try {
    for (let remaining = size; remaining > 0;) {
      const bytes = readSync(fd, buffer, 0, Math.min(buffer.length, remaining), null);
      if (!bytes) throw new Error("short read");
      hash.update(buffer.subarray(0, bytes));
      remaining -= bytes;
    }
    return hash.digest("hex");
  } finally {
    closeSync(fd);
  }
}

export function examine(app, paths, before) {
  const buffer = Buffer.alloc(1024 * 1024);
  const files = new Map();
  const stats = { app, files: 0, bytes: 0, skippedLinks: 0, errors: 0 };
  if (before) Object.assign(stats, { missing: 0, changed: 0, appended: 0, added: 0 });
  function visit(path) {
    try {
      const meta = lstatSync(path, { throwIfNoEntry: false });
      if (!meta) return;
      if (meta.isSymbolicLink()) { stats.skippedLinks++; return; }
      if (meta.isDirectory()) {
        for (const entry of readdirSync(path)) visit(join(path, entry));
      } else if (meta.isFile()) {
        const old = before?.get(path);
        const hash = digestPrefix(path, Math.min(meta.size, old?.size ?? meta.size), buffer);
        files.set(path, { hash, size: meta.size });
        stats.files++;
        stats.bytes += meta.size;
        if (before) {
          if (!old) stats.added++;
          else if (meta.size < old.size || old.hash !== hash) stats.changed++;
          else if (meta.size > old.size) stats.appended++;
        }
      }
    } catch {
      stats.errors++;
    }
  }
  for (const path of paths) {
    try {
      if (linkedAncestor(path)) stats.skippedLinks++;
      else visit(path);
    } catch {
      stats.errors++;
    }
  }
  buffer.fill(0);
  if (before) for (const path of before.keys()) if (!files.has(path)) stats.missing++;
  return { stats, files };
}

// Match connections::history::database::active across both layouts. Do not
// silently fall back to an older generation if the newest database is corrupt.
function activeDatabases(home) {
  let newest = 0n;
  for (const dir of [home, join(home, "sqlite")]) {
    if (linkedAncestor(dir)) throw new Error("Linked database root");
    const meta = lstatSync(dir, { throwIfNoEntry: false });
    if (!meta) continue;
    if (!meta.isDirectory()) throw new Error("Expected a database directory");
    for (const name of readdirSync(dir)) {
      const digits = /^state_([1-9]\d{0,19})\.sqlite$/.exec(name)?.[1];
      if (!digits) continue;
      const generation = BigInt(digits);
      if (generation <= 0xffff_ffff_ffff_ffffn && generation > newest) newest = generation;
    }
  }
  // Also inspect the other location for orphaned or linked sidecars.
  const name = `state_${newest}.sqlite`;
  return newest ? [name, "sqlite/" + name] : [];
}

// Compare the committed thread index, since checkpoints change the database bytes.
function readThreadIndex(DatabaseSync, file) {
  function exists(path) {
    const item = lstatSync(path, { throwIfNoEntry: false });
    if (item && !item.isFile()) throw new Error("Expected a regular database file");
    return !!item;
  }
  if (linkedAncestor(file)) throw new Error("Linked database root");
  const present = exists(file);
  const wal = exists(file + "-wal");
  const shm = exists(file + "-shm");
  if (exists(file + "-journal") || wal !== shm || (!present && wal)) {
    throw new Error("Inconsistent sidecars");
  }
  if (!present) return null;

  // Opening a clean WAL-mode DB with mode=ro alone can create -shm and -wal.
  // A live WAL, in contrast, must be consulted for the latest committed rows.
  const uri = pathToFileURL(file).href + (wal ? "?mode=ro" : "?mode=ro&immutable=1");
  const db = new DatabaseSync(uri, { readOnly: true });
  try {
    db.exec("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; BEGIN");
    if (db.prepare("PRAGMA integrity_check(1)").get()?.integrity_check !== "ok") {
      throw new Error("Invalid database");
    }
    const records = new Map();
    let archived = 0;
    const rows = db.prepare("SELECT id, rollout_path, archived FROM main.threads");
    for (const row of rows.iterate()) {
      if (typeof row.id !== "string" || !row.id || typeof row.rollout_path !== "string" ||
          !row.rollout_path || ![0, 1].includes(row.archived)) throw new Error("Invalid thread");
      const key = createHash("sha256").update(row.id).digest("hex");
      if (records.has(key)) throw new Error("Duplicate thread");
      const value = JSON.stringify([row.rollout_path, row.archived]);
      records.set(key, createHash("sha256").update(value).digest("hex"));
      archived += row.archived;
    }
    if (!records.size || wal !== exists(file + "-wal") || shm !== exists(file + "-shm")) {
      throw new Error("Empty or unstable database");
    }
    return { records, archived };
  } finally {
    db.close();
  }
}

export async function examineCodexDatabases(home, before) {
  if (!home || !isAbsolute(home)) throw new Error("Expected an absolute CODEX_HOME");
  const { DatabaseSync } = await import("node:sqlite");
  const indexes = new Map();
  const stats = { app: "codex-sqlite", databases: 0, threads: 0, archived: 0, errors: 0 };
  if (before) Object.assign(stats, { missing: 0, changed: 0, added: 0 });
  let names;
  try {
    names = activeDatabases(home);
  } catch {
    stats.errors++;
    return { stats, indexes };
  }
  for (const [name, records] of before ?? []) {
    if (!names.includes(name)) stats.missing += records.size;
  }
  for (const name of names) {
    const old = before?.get(name);
    try {
      const current = readThreadIndex(DatabaseSync, join(home, name));
      if (!current) {
        if (old) stats.missing += old.size;
        continue;
      }
      const { records, archived } = current;
      indexes.set(name, records);
      stats.databases++;
      stats.threads += records.size;
      stats.archived += archived;
      if (before) {
        for (const [key, hash] of old ?? []) {
          if (!records.has(key)) stats.missing++;
          else if (records.get(key) !== hash) stats.changed++;
        }
        for (const key of records.keys()) if (!old?.has(key)) stats.added++;
      }
    } catch {
      stats.errors++;
    }
  }
  if (!stats.databases && !stats.errors && !stats.missing) stats.errors++;
  return { stats, indexes };
}

async function main() {
  const flags = process.argv.slice(2);
  if (flags.length > 1 || (flags.length && flags[0] !== "--codex-sqlite")) {
    throw new Error("Unexpected argument");
  }
  const checkDatabases = flags.length === 1;
  async function reportDatabases(before) {
    const home = process.env.CODEX_HOME || join(homedir(), ".codex");
    const { stats, indexes } = await examineCodexDatabases(home, before);
    console.log(JSON.stringify(stats));
    if (stats.errors || stats.missing || stats.changed) process.exitCode = 1;
    return indexes;
  }
  const indexes = checkDatabases ? await reportDatabases() : undefined;
  if (process.exitCode) return;
  const packageNames = [];
  if (process.platform === "win32") {
    const packages = join(process.env.LOCALAPPDATA, "Packages");
    if (!win32.isAbsolute(packages) || linkedAncestor(packages)) throw new Error("Invalid package root");
    const meta = lstatSync(packages, { throwIfNoEntry: false });
    if (meta?.isSymbolicLink()) throw new Error("Linked package root");
    if (meta) {
      for (const entry of readdirSync(packages, { withFileTypes: true })) {
        if (entry.isDirectory()) packageNames.push(entry.name);
      }
    }
  }
  const roots = historyRoots({ platform: process.platform, home: homedir(), env: process.env, packageNames });
  function report(app, paths, before) {
    const { files, stats } = examine(app, paths, before);
    console.log(JSON.stringify(stats));
    if (!stats.files || stats.errors || stats.changed || stats.missing || stats.skippedLinks) process.exitCode = 1;
    return files;
  }
  const baseline = new Map(Object.entries(roots).map(([app, paths]) => [app, report(app, paths)]));
  if (process.exitCode) return;
  const input = createInterface({ input: process.stdin, output: process.stdout });
  try {
    await input.question("Baseline ready. Press Enter after acceptance.\n");
  } finally {
    input.close();
  }
  for (const [app, paths] of Object.entries(roots)) report(app, paths, baseline.get(app));
  if (checkDatabases) await reportDatabases(indexes);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main().catch(() => {
    console.error("History verification could not finish. Check the platform and profile paths.");
    process.exitCode = 1;
  });
}
