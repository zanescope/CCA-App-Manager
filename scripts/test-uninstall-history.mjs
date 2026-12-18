import assert from "node:assert/strict";
import { appendFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { examine, historyRoots } from "./check-uninstall-history.mjs";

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
