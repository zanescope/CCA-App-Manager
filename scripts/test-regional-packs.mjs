// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { repeatedPhrases } from "./i18n-repetitions.mjs";

const builder = fileURLToPath(new URL("./build-remote-i18n-packs.mjs", import.meta.url));
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const json = (file) => JSON.parse(fs.readFileSync(file, "utf8"));

test("the repository exports distinct HK packs while preserving selectors, JS keys and captures", (t) => {
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "cca-hk-real-"));
  const out = path.join(cwd, "target", "packs");
  t.after(() => fs.rmSync(cwd, { recursive: true, force: true }));
  const result = spawnSync(process.execPath, [builder], { cwd, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  const catalog = json(new URL("../crates/foundation/i18n-pack/catalog/index.json", import.meta.url));
  const { files, publishedAt } = json(path.join(out, "manifest.json"));
  assert.equal(publishedAt, catalog.publishedAt);
  assert.equal(files.length, 9);
  assert.ok(files.every(f => f.packVersion === catalog.packVersion));
  for (const app of ["codex", "claude", "antigravity"]) {
    const load = (locale) => json(path.join(out, app + "." + locale + ".json"));
    const hk = load("zh-HK"), tw = load("zh-TW"), cn = load("zh-CN");
    const audit = json(new URL("../docs/acceptance/desktop-localization-517-2026-12-17.json", import.meta.url));
    const shapes = (pack) => pack.entries.map(({ target, ...shape }) => shape);
    assert.deepEqual(shapes(hk), shapes(tw));
    assert.deepEqual(shapes(hk), shapes(cn));
    assert.deepEqual(hk.contentSkipSelectors, tw.contentSkipSelectors);
    assert.deepEqual(hk.preloadAnchors, tw.preloadAnchors);
    assert.notDeepEqual(hk.entries, tw.entries);
    const lookup = (source) => hk.entries.find((e) => e.source === source).target;
    if (app === "codex") {
      for (const pack of [cn, tw, hk]) {
        const get = key => pack.entries.find(e => e.key === "ui." + key && !e.staticJs)?.target;
        const messages = json(path.join(out, "claude." + pack.locale + ".json")).jsonCatalog;
        for (const [level, dynamic, normal, label] of [
          ["low", "Xft0R8xbIB", "477I0ggSYe", "低"],
          ["medium", "U0mtsR78v2", "ovJ26CKo4Q", "中"],
          ["high", "vv9L/MN3/H", "AxMhQrcUDC", "高"],
          ["xhigh", "HoZQmASaw3", "kDEj60CmLq", "超高"],
          ["max", "Zk4EtKw26K", "vWw9vwL+Z/", pack === cn ? "极致" : "極致"],
        ]) {
          const key = "renderer.composer.mode.local.reasoning." + level + ".label" + (level === "low" ? ".v2" : "");
          assert.equal(get(key), label);
          assert.equal(messages[dynamic], label);
          assert.equal(messages[normal], label);
          const arm = level + " {" + label + "}";
          for (const id of ["DXpxNGgcGH", "11U+7vd072", "1H3TrH47vO", "HnsRYgE9zp", "UtHWsGH7mB"]) {
            assert.ok(messages[id].includes(arm), id);
          }
          const choices = pack.entries.filter(e => e.key.startsWith("ui.renderer.") && e.source.includes("xhigh {"));
          assert.equal(choices.length, 5);
          for (const choice of choices) assert.ok(choice.target.includes(arm), choice.key);
        }
        assert.equal(messages.kkjl2vQekD, "Max");
        assert.equal(get("renderer.composer.mode.local.reasoning.minimal.label"), pack === cn ? "极低" : "極低");
        assert.equal(get("usage.weekly"), pack === cn ? "每周用量上限" : pack === tw ? "每週用量上限" : "每週用量限額");
        assert.equal(get("usage.plan"), pack === cn ? "你的 {plan} 套餐" : pack === tw ? "你的 {plan} 訂閱方案" : "你的 {plan} 訂閱計劃");
        assert.equal(get("usage.creditsHint"), pack === cn
          ? "达到套餐用量上限后，仍可使用额度继续工作。"
          : pack === tw ? "達到訂閱方案的用量上限後，仍可使用點數繼續工作。"
            : "達到訂閱計劃的用量限額後，仍可使用積分繼續工作。");
        const duration = get("usage.days").replace("{count}", "4") + " " +
          get("usage.durationHours").replace("{count}", "19");
        assert.equal(get("usage.resetsIn").replace("{duration}", duration),
          pack === cn ? "4 天 19 小时后重置" : "4 天 19 小時後重設");
        assert.equal(get("renderer.codex.ambientUsage.railMenu.usingCredits"),
          pack === cn ? "正在使用额度" : pack === tw ? "正在使用點數" : "正在使用積分");
        assert.equal(get("renderer.settings.usage.resets.success"),
          pack === cn ? "用量上限已重置" : pack === tw ? "用量上限已重設" : "用量限額已重設");
        for (const suffix of ["partialCreditCount", "totalCredits"]) {
          const label = get("renderer.threadUsagePopover." + suffix);
          assert.match(label, /credits, plural, one \{# (?:点额度|點)\}/);
          assert.doesNotMatch(label, /點點數/);
        }
      }
      assert.equal(new Set(audit.codex.map((row) => row.id)).size, 10);
      for (const { id, current } of audit.codex) {
        for (const [i, pack] of [cn, tw, hk].entries()) {
          assert.ok(!Object.hasOwn(pack.jsonCatalog, id), id);
          for (const { key, targets } of current) {
            const label = key.startsWith("ui.")
              ? pack.entries.find((entry) => entry.key === key && entry.staticJs)?.target
              : pack.jsonCatalog[key];
            if (label !== undefined || key.startsWith("ui.")) assert.equal(label, targets[i], key);
          }
        }
      }
      assert.equal(lookup("Dictation"), "聽寫");
      assert.equal(lookup("Terminal"), "終端機");
      assert.equal(hk.jsonCatalog["codex.command.newTab"], "新增瀏覽器分頁");
      assert.equal(lookup("&Copy"), "複製(&C)");
      assert.match(hk.pluginMetadata.browser.longDescription, /插件.*屏幕/);
      assert.match(hk.pluginMetadata["computer-use"].defaultPrompt[1], /項目/);
      for (const pack of [cn, tw, hk]) for (const { source, target } of pack.entries) {
        const mnemonic = source.match(/&([a-z])/i);
        if (mnemonic) assert.ok(target.includes("&" + mnemonic[1].toUpperCase()), source);
      }
    } else if (app === "claude") {
      const sites = json(new URL("../crates/adapters/claude/src/reviewed/gated.json", import.meta.url));
      let previous = -1;
      for (const [offset, id] of sites) {
        assert.ok(offset > previous);
        previous = offset;
        for (const pack of [cn, tw, hk]) assert.ok(pack.jsonCatalog[id], id);
      }
      assert.equal(cn.jsonCatalog["secret:gst6e3"], "添加指令");
      const reviewedIds = new Set(sites.map(([, id]) => id));
      for (const [id, expected] of [
        ["secret:1pp23gl", ["指令", "指令", "指令"]],
        ["secret:1cq0ltm", ["记忆", "記憶", "記憶"]],
        ["secret:orll6d", ["添加", "新增", "新增"]],
        ["secret:75wgvt", ["指令", "指令", "指令"]],
        ["secret:15x8fdh", ["记忆", "記憶", "記憶"]],
        ["secret:1trwpes", ["要重启 Claude 吗？", "要重新啟動 Claude 嗎？", "要重新啟動 Claude 嗎？"]],
        ["secret:wl3m19", ["保持原样", "維持原狀", "維持原狀"]],
        ["secret:1cv758s", ["链接已复制到剪贴板", "已將連結複製到剪貼簿", "已將連結複製到剪貼板"]],
        ["secret:k9052t", ["用量上限重置后自动继续", "用量上限重設後自動繼續", "用量限額重設後自動繼續"]],
      ]) {
        assert.ok(reviewedIds.has(id), id);
        assert.deepEqual([cn, tw, hk].map((pack) => pack.jsonCatalog[id]), expected, id);
      }
      assert.ok(!reviewedIds.has("secret:1excnuh"), "leave instruction prompts unchanged");
      assert.equal(tw.jsonCatalog["secret:ov9oki"], "適用於你的所有專案。");
      assert.equal(hk.jsonCatalog["secret:ov9oki"], "適用於你的所有項目。");
      assert.equal(new Set(audit.claude.map((row) => row.id)).size, 507);
      assert.equal(audit.claude.filter((row) => row.targets).length, 81);
      for (const { id, targets, category } of audit.claude) {
        if (targets) {
          assert.deepEqual([cn, tw, hk].map((pack) => pack.jsonCatalog[id]), targets, id);
        } else {
          assert.ok(audit.reasons[category], id);
        }
      }
      for (const pack of [cn, tw, hk]) {
        for (const id of ["BootstrapHdrKeyPh", "McpBuiltinM365CaePh", "McpBuiltinM365LabelEffectPh", "xtiAZTB83A", "8VYHC7fnjL"]) {
          assert.ok(!Object.hasOwn(pack.jsonCatalog, id), id);
        }
      }
      assert.equal(hk.jsonCatalog["LBE/W6OxOW"], "設計");
      assert.equal(cn.jsonCatalog.cnepiIXCF5, "代码");
      assert.equal(hk.jsonCatalog["0nn61JJ3sK"], "箱子");
      assert.equal(hk.jsonCatalog["m8mQozQC4o"], "每股股息");
      assert.equal(lookup("Network reachability"), "網絡連線狀態");
      assert.equal(hk.jsonCatalog.HIc5BpkJZP, "新增工作階段");
      assert.equal(hk.jsonCatalog.IPkeafbTLM, "新增電郵");
      assert.equal(tw.jsonCatalog.IPkeafbTLM, "新增電子郵件");
      assert.match(hk.jsonCatalog["/zLMeTcHxv"], /數據資料夾/);
      assert.match(hk.jsonCatalog["PwPC3/tRkQ"], /電郵討論串/);
      for (const value of Object.values(hk.jsonCatalog)) {
        assert.doesNotMatch(value, /電子電郵|系統系統匣|細節細節|資料資料夾|程式碼儲存庫/);
      }
      assert.equal(cn.jsonCatalog.fGhwMpK3XG, "从头开始");
      assert.equal(tw.jsonCatalog.KUNdHQwOKr, "簡報");
      assert.equal(hk.jsonCatalog.JPoWuzhvMb, "前往結帳");
      assert.equal(hk.jsonCatalog.Iqtyoxfanf, "向上看");
      for (const pack of [cn, tw, hk]) {
        const messages = pack.jsonCatalog;
        assert.equal(messages["sS42/B0p76"], "Chrome");
        assert.equal(messages["TAdJClZA/A"], "Notion");
        assert.equal(messages["OqRO5NHy0c"], "PowerPoint");
        assert.equal(messages["bnMoPDpn+p"], "Claude for Word");
        assert.equal(messages["n52u4O4ZXc"], "Claude for PowerPoint");
        assert.equal(messages["pX7Ra4pS8U"], "Claude for Excel");
        assert.ok(messages["0yyrvB8O/J"].includes(messages.lm0lb3nOJM));
        assert.equal(messages.USCMzD6r9q, pack === cn ? "验证码" : "驗證碼");
        assert.equal(messages["yje76+c4Gb"], pack === cn ? "代码" : "程式碼");
        assert.ok(!Object.hasOwn(messages, "9SUDUxrxDf")); // Claude Code tab
        assert.ok(messages["SP+krVyr8e"].includes("Slack"));
        const sources = new Set(pack.entries.filter((entry) => entry.staticJs).map((entry) => entry.source));
        for (const archive of ["app", "ion"]) {
          const sites = json(new URL("../crates/adapters/claude/src/reviewed/" + archive + ".json", import.meta.url));
          for (const labels of Object.values(sites)) {
            let end = 0;
            for (const [offset, source] of labels) {
              assert.ok(Number.isSafeInteger(offset) && offset >= end);
              assert.ok(sources.has(source), source);
              end = offset + Buffer.byteLength(JSON.stringify(source));
            }
          }
        }
      }
      assert.deepEqual(Object.keys(hk.jsonCatalog), Object.keys(tw.jsonCatalog));
      assert.ok(Object.values(hk.jsonCatalog).some((s) => s.includes("私隱")));
    } else {
      for (const pack of [cn, tw, hk]) {
        const get = key => pack.entries.find(e => e.key === "ui.ag239_effort." + key)?.target;
        assert.deepEqual(["minimal", "low", "medium", "high", "extra", "extra_high", "max"].map(get),
          [pack === cn ? "极低" : "極低", "低", "中", "高", "超高", "超高", pack === cn ? "极致" : "極致"]);
        assert.equal(pack.entries.find(e => e.source === "Extra high").target, "超高");
      }
      assert.equal(lookup("Keyboard Shortcuts"), "鍵盤快捷鍵");
      assert.equal(lookup("Privacy"), "私隱");
      assert.equal(lookup("Active Conversations"), "活躍對話");
      assert.match(lookup("Added plugins are available in new conversations and sync across your desktop and remote sessions."), /新對話.*遙距工作階段/);
      assert.ok(hk.dynamicPatterns.some((rule) => rule.replacement.includes("$1 的身份提交意見")));
      const rules = (pack) => pack.dynamicPatterns.map(({ replacement, ...rule }) =>
        [rule, replacement.match(/\$\d+/g)]);
      assert.deepEqual(rules(hk), rules(tw));
    }
  }
});

test("notification samples reach their intended rule and preserve all dynamic values", () => {
  const samples = [
    "Refreshes in 2 hours and 3 minutes.",
    "Upgrade to Antigravity 2.41.1",
    "Antigravity is now available to Google Workspace accounts. Upgrade to 2.41.1 today to get all of the capabilities!",
    "Upgrade to 2.41.1 today to get all of the capabilities!",
    "Upgrade to 2.41.1",
    "Antigravity Backend v2.41.1 is ready. Restart the agent server to apply the update.",
    "You have reached your weekly limit, it will fully refresh in 3 days, 4 hours.",
    "You have used all of your 5-hour limit, it will fully refresh in 3 hours and 8 minutes.",
    "Stop 5 selected",
    "Stop 2 items?",
    "This deletes 3 call recordings (12.5 MB) from your machine. You can't undo this.",
    "Deleted 3 recordings (12.5 MB)",
    "3 calls · 12.5 MB",
    "Imported 10 cookies for 3 sites; couldn't import example.org.",
    "Couldn't import cookies for 2 sites. Try again.",
    "Couldn't import cookies for example.org. Try again.",
    "No cookies found for example.org in Chrome.",
    "Imported 10 cookies for 3 sites from Chrome. No cookies found for example.org in Chrome.",
    "Imported 10 cookies for example.com from Chrome. No cookies found for example.org in Chrome.",
    "Imported 10 cookies for 3 sites from Chrome.",
    "Imported 10 cookies for example.org from Chrome.",
    "Reset 3 overrides",
    "Show 4 more subagents",
    "Cost summary: $12.50",
    "Agent finished: Build 2",
    "Pushed to origin/dev.",
    "Publish dev to origin",
    "Published dev to origin.",
  ];
  for (const locale of ["zh-CN", "zh-TW", "zh-HK"]) {
    const pack = json(new URL("../crates/foundation/i18n-pack/packs/antigravity." + locale + ".json", import.meta.url));
    assert.equal(pack.locale, locale);
    const rules = pack.dynamicPatterns.filter(rule => rule.key.startsWith("ui.notice."));
    const reached = new Set();
    for (const input of samples) {
      const rule = pack.dynamicPatterns.find(({ pattern }) => new RegExp(pattern).test(input));
      assert.ok(rule?.key.startsWith("ui.notice."), input);
      reached.add(rule.key);
      const match = new RegExp(rule.pattern).exec(input);
      const output = input.replace(new RegExp(rule.pattern), rule.replacement);
      assert.match(output, /[一-鿿]/u);
      for (const [index, value] of match.slice(1).entries()) {
        assert.ok(rule.replacement.includes("$" + (index + 1)), rule.key);
        assert.ok(output.includes(value), input);
      }
    }
    assert.deepEqual(reached, new Set(rules.map(r => r.key)));
    for (const invalid of ["Upgrade to Antigravity 2x41x1", "Upgrade to Antigravity 2.41.1 later", "Stop all?"]) {
      assert.ok(!rules.some(r => new RegExp(r.pattern).test(invalid)), invalid);
    }
  }
});

test("flag repeated words at phrase boundaries in every section, without modifying the input", () => {
  const pack = {
    app: "claude",
    entries: [{ key: "directory", source: "謝謝", target: "選擇資料資料夾" }],
    jsonCatalog: {
      mail: "新增電子電子郵件",
      detail: "用例子測試我觀察<b>細節</b>細節的能力",
      good: "剛剛看到星星，點點頭，謝謝！",
      credits: "{credits, plural, other {# 點點數}}",
      "8rUmxzZqsP": "一個一個地新增人員？",
      "Yo7+NWe6A3": "被要求一步一步指導你",
    },
    dynamicPatterns: [{ key: "tray", replacement: "$1 個系統 系統匣項目" }],
    pluginMetadata: { test: { defaultPrompt: ["儲存儲存庫設定", "資料夾"] } },
  };
  const original = structuredClone(pack);
  assert.deepEqual(repeatedPhrases(pack), [
    "entries.directory (資料)", "jsonCatalog.mail (電子)", "jsonCatalog.detail (細節)",
    "jsonCatalog.credits (點點數)",
    "dynamicPatterns.tray (系統)", "pluginMetadata.test.defaultPrompt[0] (儲存)",
  ]);
  assert.deepEqual(pack, original);
  assert.deepEqual(repeatedPhrases({ app: "claude", jsonCatalog: {
    "Yo7+NWe6A3": "被要求一步一步指導你查看設定設定",
  } }), ["jsonCatalog.Yo7+NWe6A3 (設定)"]);
});

test("reject repetitions introduced by an HK override before replacing a published pack", (t) => {
  const { add, build, run, out } = fixture(t);
  add("claude", { jsonCatalog: { mail: "新增電子郵件" } });
  build();
  const manifest = path.join(out, "manifest.json");
  const before = fs.readFileSync(manifest);
  const result = run({ claude: { jsonCatalog: { mail: "新增電子電子郵件" } } });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /claude.zh-HK.*jsonCatalog.mail.*電子/);
  assert.deepEqual(fs.readFileSync(manifest), before);
});

function fixture(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-hk-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const base = path.join(dir, "base");
  const out = path.join(dir, "out");
  const file = path.join(dir, "overrides.json");
  fs.mkdirSync(base);
  function add(app, extra = {}, locale = "zh-TW") {
    const pack = {
      schemaVersion: 1, app, locale, packVersion: "1.0.0", description: "",
      contentSkipSelectors: ["pre", "code"],
      entries: [{ key: "open", source: "Open {name}", target: "開啟 {name}", scope: "menu", staticJs: true }],
      ...extra,
    };
    fs.writeFileSync(path.join(base, app + "." + locale + ".json"), JSON.stringify(pack));
  }
  function run(overrides, ...args) {
    if (overrides !== undefined) {
      fs.writeFileSync(file, typeof overrides === "string" ? overrides : JSON.stringify(overrides));
      args.push("--hk-overrides", file);
    }
    return spawnSync(process.execPath, [builder, "--builtin-dir", base, "--out", out, ...args], { encoding: "utf8" });
  }
  function build(...args) {
    const result = run(...args);
    assert.equal(result.status, 0, result.stderr);
    const report = JSON.parse(result.stdout);
    const raw = fs.readFileSync(path.join(out, "manifest.json"));
    assert.equal(hash(raw), report.manifestSha256);
    const packs = {};
    for (const slot of JSON.parse(raw).files) {
      const bytes = fs.readFileSync(path.join(out, slot.filename));
      const pack = JSON.parse(bytes);
      assert.equal(slot.sha256, hash(bytes));
      assert.equal(pack.app, slot.app);
      assert.equal(pack.locale, slot.locale);
      assert.equal(pack.packVersion, slot.packVersion);
      packs[slot.filename] = pack;
    }
    return packs;
  }
  return { add, run, build, dir, out };
}

test("unchanged variants keep the original snapshot, changed variants inherit the full enriched TW pack", (t) => {
  const { add, build, dir } = fixture(t);
  add("codex", { pluginMetadata: { browser: { displayName: "瀏覽器", defaultPrompt: ["開始"] } } });
  add("codex", {}, "zh-CN");
  add("claude", { jsonCatalog: { keep: "保留" } });
  add("antigravity", { dynamicPatterns: [{ key: "left", pattern: "^(\\d+) left$", replacement: "剩餘 $1", scope: "ui" }] });
  const baseline = build();
  assert.equal(Object.keys(baseline).length, 4);
  assert.deepEqual(build({ codex: { entries: { open: "開啟 {name}" } } }), baseline);
  const catalog = path.join(dir, "upstream.json");
  fs.writeFileSync(catalog, JSON.stringify({ extra: "軟件 {version}", keep: "舊文案" }));
  const packs = build({
    codex: { entries: { open: "打開 {name}" }, pluginMetadata: { browser: { defaultPrompt: ["啟動"] } } },
    claude: { jsonCatalog: { extra: "軟件 {version}" } },
    antigravity: { dynamicPatterns: { left: "餘下 $1" } },
  }, "--version", "2.0.0", "--claude-frontend-tw", catalog);
  assert.equal(Object.keys(packs).length, 7);
  assert.deepEqual(packs["codex.zh-CN.json"], { ...baseline["codex.zh-CN.json"], packVersion: "2.0.0" });
  const expected = structuredClone(packs["codex.zh-TW.json"]);
  assert.equal(expected.entries[0].target, "開啟 {name}");
  expected.locale = "zh-HK";
  expected.entries[0].target = "打開 {name}";
  expected.pluginMetadata.browser.defaultPrompt = ["啟動"];
  assert.deepEqual(packs["codex.zh-HK.json"], expected);
  assert.equal(packs["claude.zh-TW.json"].jsonCatalog.extra, "軟體 {version}");
  assert.deepEqual(packs["claude.zh-HK.json"].jsonCatalog, { keep: "保留", extra: "軟件 {version}" });
  const rule = packs["antigravity.zh-TW.json"].dynamicPatterns[0];
  assert.deepEqual(packs["antigravity.zh-HK.json"].dynamicPatterns, [{ ...rule, replacement: "餘下 $1" }]);
});

test("reject unknown keys, structural edits, invalid text and conflicting translations before publishing", (t) => {
  const { add, run, out } = fixture(t);
  add("codex", {
    pluginMetadata: { browser: { defaultPrompt: ["開始"] } },
    jsonCatalog: { count: "{n, plural, one {# 個} other {# 個}}" },
  });
  add("antigravity", {
    entries: ["first", "second"].map((key) => ({ key, scope: key, source: "File", target: "檔案" })),
    dynamicPatterns: [{ key: "left", pattern: "^(\\d+) left$", replacement: "剩餘 $1", scope: "ui" }],
  });
  for (const [edits, error] of [
    [{ other: {} }, /Unknown app/],
    [{ claude: {} }, /Missing zh-TW/],
    [{ codex: { contentSkipSelectors: {} } }, /Unknown override/],
    [{ codex: { entries: { unknown: "新增" } } }, /Unknown translation/],
    [{ codex: { jsonCatalog: { constructor: "未知" } } }, /Unknown translation/],
    [{ codex: { entries: { open: { staticJs: false } } } }, /Invalid translation/],
    [{ codex: { entries: { open: "  " } } }, /Invalid translation/],
    [{ codex: { entries: { open: "CCA_CODEX_PORTAL_BEGIN" } } }, /Invalid translation/],
    [{ codex: { entries: { open: "開啟" } } }, /Placeholder mismatch/],
    [{ codex: { jsonCatalog: { count: "{n, plural, two {# 個} other {# 個}}" } } }, /Placeholder mismatch/],
    [{ codex: { pluginMetadata: { browser: { defaultPrompt: [] } } } }, /Invalid plugin/],
    [{ antigravity: { entries: { first: "文件" } } }, /Conflicting translation/],
    [{ antigravity: { dynamicPatterns: { left: { pattern: ".*" } } } }, /Invalid translation/],
    [{ antigravity: { dynamicPatterns: { left: "餘下 $2" } } }, /Placeholder mismatch/],
    ['{"codex":{"entries":{"open":"甲","\\u006fpen":"乙"}}}', /Duplicate override/],
  ]) {
    const result = run(edits);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, error);
    assert.deepEqual(fs.existsSync(out) ? fs.readdirSync(out) : [], []);
  }
});

test("reject over-budget HK packs and collisions with explicit HK packs without replacing prior output", (t) => {
  const { add, run, build, out } = fixture(t);
  add("codex");
  build();
  const saved = json(path.join(out, "manifest.json"));
  const large = run({ codex: { entries: { open: "字".repeat(2_800_000) + " {name}" } } });
  assert.match(large.stderr, /codex\.zh-HK\.json exceeds 8 MiB/);
  add("codex", {}, "zh-HK");
  assert.match(run({ codex: { entries: { open: "打開 {name}" } } }).stderr, /Duplicate pack/);
  assert.deepEqual(json(path.join(out, "manifest.json")), saved);
});
