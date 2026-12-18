#!/usr/bin/env node
// Build verified remote hot-update localization packs + pinned SHA-256 manifest.json
// from the unified three-locale catalog plus optional MIT-licensed upstream catalogs
// (such as `javaht/claude-desktop-zh-cn` frontend JSON catalogs and `qqxpee/antigravity2-cn`
// / `yiheng8023/antigravity-chinese` dictionaries).
//
// Usage:
//   node scripts/build-remote-i18n-packs.mjs [--out <outDir>] [--version <version>] \
//     [--claude-frontend-cn <path>] [--claude-frontend-tw <path>] \
//     [--ag-qqx-dir <dir>] [--ag-yiheng-dict <path>] [--hk-overrides <json>]
// HK overrides are keyed by app, then by section. entries and dynamicPatterns
// map existing keys to target/replacement strings, jsonCatalog maps IDs to text,
// and pluginMetadata maps existing plugin IDs to partial text fields.
//
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { checkRepeatedPhrases } from "./i18n-repetitions.mjs";
import { checkSourceConflicts, compileCatalog, parseUniqueJson, formatTokens, placeholdersOf } from "./i18n-catalog.mjs";

const builtin = fileURLToPath(new URL("../crates/foundation/i18n-pack/packs", import.meta.url));

const MAX_PACK_BYTES = 8 * 1024 * 1024;
const RESERVED_SENTINELS = [
  "CCA_I18N_BEGIN",
  "CCA_I18N_END",
  "CCA_AG_PORTAL_BEGIN",
  "CCA_AG_PORTAL_END",
  "CCA_CLAUDE_PORTAL_BEGIN",
  "CCA_CLAUDE_PORTAL_END",
];

// Curated quality cleanups for bulk machine-translated zh-CN/zh-TW upstream catalogs.
const CLAUDE_CN_VALUE_FIXES = new Map([
  ["再生", "重新生成"],
  ["撤消", "撤销"],
  ["去", "转到"],
  ["显示较少", "收起"],
  ["显示更少", "收起"],
  ["帐号", "账号"],
]);

const CLAUDE_CN_SUBSTRING_FIXES = [
  ["撤消", "撤销"],
  ["帐号", "账号"],
];

const CLAUDE_TW_REPLACEMENTS = [
  ["分割槽", "分區"],
  ["併合並", "並合併"],
  ["提交併推送", "提交並推送"],
  ["併為", "並為"],
  ["併傳送", "並傳送"],
  ["併產生", "並產生"],
  ["併購買", "並購買"],
  ["併標出", "並標出"],
  ["併發布", "並發佈"],
  ["二進位制", "二進位"],
  ["分屏視圖", "分割檢視"],
  ["擴充套件", "擴充功能"],
  ["時間線", "時間軸"],
  ["回複", "回覆"],
  ["複製鏈接", "複製連結"],
  ["鏈接", "連結"],
  ["剪貼板", "剪貼簿"],
  ["加載", "載入"],
  ["文件夾", "資料夾"],
  ["檔案夾", "資料夾"],
  ["雲端硬盤", "雲端硬碟"],
  ["硬盤", "硬碟"],
  ["元數據", "中繼資料"],
  ["遠程", "遠端"],
  ["取消置頂", "取消釘選"],
  ["已置頂", "已釘選"],
  ["置頂", "釘選"],
  ["賬號", "帳號"],
  ["賬戶", "帳戶"],
  ["軟件", "軟體"],
  ["網絡", "網路"],
  ["屏幕", "螢幕"],
  ["窗口", "視窗"],
  ["無法撤消", "無法復原"],
  ["撤消", "復原"],
  ["顯示較少", "收合"],
  ["顯示更少", "收合"],
  ["默認", "預設"],
  ["後臺", "背景"],
  ["查找", "尋找"],
  ["幫助", "說明"],
  ["退出登入", "登出"],
  ["退出登錄", "登出"],
  ["標籤頁", "分頁"],
  ["擴展程式", "擴充功能"],
  ["桌面擴展", "桌面擴充功能"],
  ["智能體", "代理"],
  ["智慧體", "代理"],
  ["跟蹤", "追蹤"],
  ["意見反饋", "意見回饋"],
  ["反饋", "回饋"],
  ["禁用", "停用"],
  ["聯繫", "聯絡"],
  ["導出", "匯出"],
  ["導入", "匯入"],
  ["崩潰", "當機"],
  ["本地化", "在地化"],
  ["本地", "本機"],
  ["構建", "建置"],
  ["模板", "範本"],
  ["域名", "網域"],
  ["沙箱", "沙盒"],
  ["幻燈片", "投影片"],
  ["桌面端", "桌面版"],
  ["字符", "字元"],
  ["快捷鍵", "快速鍵"],
  ["重啟", "重新啟動"],
  ["滾動", "捲動"],
  ["代碼", "程式碼"],
  ["克隆", "複製"],
  ["自定義", "自訂"],
];

function parseArgs(argv) {
  const args = {
    builtinDir: builtin,
    outDir: path.resolve("target/packs"),
    packVersion: null,
    claudeFrontendCn: null,
    claudeFrontendTw: null,
    agQqxDir: null,
    agYihengDict: null,
    hkOverrides: null,
  };
  for (let i = 2; i < argv.length; i++) {
    const flag = argv[i];
    const next = argv[i + 1];
    if (flag === "--out" && next) {
      args.outDir = path.resolve(next);
      i++;
    } else if (flag === "--builtin-dir" && next) {
      args.builtinDir = path.resolve(next);
      i++;
    } else if (flag === "--version" && next) {
      args.packVersion = next.trim();
      i++;
    } else if (flag === "--claude-frontend-cn" && next) {
      args.claudeFrontendCn = path.resolve(next);
      i++;
    } else if (flag === "--claude-frontend-tw" && next) {
      args.claudeFrontendTw = path.resolve(next);
      i++;
    } else if (flag === "--ag-qqx-dir" && next) {
      args.agQqxDir = path.resolve(next);
      i++;
    } else if (flag === "--ag-yiheng-dict" && next) {
      args.agYihengDict = path.resolve(next);
      i++;
    } else if (flag === "--hk-overrides" && next && !args.hkOverrides) {
      args.hkOverrides = path.resolve(next);
      i++;
    } else {
      throw new Error(`Unknown or incomplete flag: ${flag}`);
    }
  }
  return args;
}

function hasReservedSentinel(text) {
  return RESERVED_SENTINELS.some((s) => text.includes(s));
}

function cleanClaudeCatalogValue(value, locale) {
  let out = value;
  if (locale === "zh-CN") {
    if (CLAUDE_CN_VALUE_FIXES.has(out)) {
      return CLAUDE_CN_VALUE_FIXES.get(out);
    }
    for (const [bad, good] of CLAUDE_CN_SUBSTRING_FIXES) {
      if (out.includes(bad)) {
        out = out.split(bad).join(good);
      }
    }
    return out;
  }
  if (out === "再生") return "重新產生";
  for (const [bad, good] of CLAUDE_TW_REPLACEMENTS) {
    if (out.includes(bad)) {
      out = out.split(bad).join(good);
    }
  }
  out = out.split("重新重新啟動").join("重新啟動");
  return out;
}

function loadQqxDictDir(dirPath) {
  const merged = {};
  if (!dirPath || !fs.existsSync(dirPath)) return merged;
  for (const name of [
    "menu_nav.json",
    "common.json",
    "page_agents.json",
    "page_settings.json",
    "page_main.json",
    "page_mcp_knowledge.json",
  ]) {
    const full = path.join(dirPath, name);
    if (!fs.existsSync(full)) continue;
    const obj = JSON.parse(fs.readFileSync(full, "utf8"));
    for (const [src, dst] of Object.entries(obj)) {
      if (typeof dst === "string" && !(src in merged)) {
        merged[src] = dst;
      }
    }
  }
  return merged;
}

function makeSlugKey(scope, src, seenKeys) {
  const slug = src
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .slice(0, 42) || "item";
  const hash = crypto.createHash("sha256").update(src).digest("hex").slice(0, 8);
  let key = `${scope}.${slug}_${hash}`;
  let idx = 2;
  while (seenKeys.has(key)) {
    key = `${scope}.${slug}_${hash}_${idx++}`;
  }
  seenKeys.add(key);
  return key;
}

function enrichClaudePack(pack, catalogPath, locale, translate = value => value) {
  if (!catalogPath) return pack;
  const raw = JSON.parse(fs.readFileSync(catalogPath, "utf8"));
  const catalog = Object.create(null);
  for (const [id, val] of Object.entries(raw)) {
    if (typeof id !== "string" || !id.trim()) continue;
    if (typeof val !== "string" || !val.trim()) continue;
    if (hasReservedSentinel(id) || hasReservedSentinel(val)) continue;
    catalog[id] = translate(cleanClaudeCatalogValue(val, locale));
  }
  // Supplement the reviewed client snapshot without overwriting newer local
  // messages or reintroducing placeholder/ICU errors from older catalogs.
  return { ...pack, jsonCatalog: { ...catalog, ...pack.jsonCatalog } };
}

function enrichAntigravityPack(pack, qqxDict, yihengDict, translate = value => value) {
  const seenKeys = new Set(pack.entries.map((e) => e.key));
  const seenTrimmedSources = new Set(pack.entries.map((e) => e.source.trim()));
  const entries = [...pack.entries];

  const appendFrom = (dictObj, scope) => {
    for (const [src, dst] of Object.entries(dictObj)) {
      if (typeof src !== "string" || typeof dst !== "string") continue;
      const trimmed = src.trim();
      if (!trimmed || !dst.trim()) continue;
      if (trimmed === "Antigravity" || trimmed.length > 260) continue;
      if (seenTrimmedSources.has(trimmed)) continue;
      if (hasReservedSentinel(src) || hasReservedSentinel(dst)) continue;
      if (placeholdersOf(src) !== placeholdersOf(dst)) continue;
      // Skip corrupted CJK-mixed source keys
      if (/[\u4e00-\u9fff]/.test(src)) continue;
      seenTrimmedSources.add(trimmed);
      entries.push({
        key: makeSlugKey(scope, trimmed, seenKeys),
        source: src,
        target: translate(dst),
        scope,
        staticJs: false,
      });
    }
  };

  if (yihengDict) appendFrom(yihengDict, "ui");
  if (qqxDict) appendFrom(qqxDict, "ui");
  return { ...pack, entries };
}

function fields(value, label) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(label + " must be an object");
  }
  return Object.entries(value);
}

function readOverrides(file) {
  const raw = new TextDecoder("utf-8", { fatal: true }).decode(fs.readFileSync(file));
  const parsed = parseUniqueJson(raw, "override");
  const apps = new Map(fields(parsed, "HK overrides"));
  for (const app of apps.keys()) {
    if (!["codex", "claude", "antigravity"].includes(app)) throw new Error("Unknown app: " + app);
  }
  return apps;
}

// Only optional upstream additions lack reviewed HK values. Never convert
// existing HK rows, even if they happen to be identical to TW.
function translateNewHongKongTerms() {
  const terms = JSON.parse(fs.readFileSync(path.join(builtin, "../regions/zh-HK.json"), "utf8"));
  const keys = Object.keys(terms).sort((a, b) => b.length - a.length);
  if (!keys.every((key) => /^[一-鿿]+$/u.test(key))) throw new Error("Invalid HK glossary key");
  const pattern = new RegExp(keys.join("|"), "gu");
  return text => text.replace(pattern, key => terms[key]);
}

function regionalPack(base, overrides) {
  const pack = structuredClone(base);
  let changed = false;
  function replace(obj, key, text, label, dynamic = false) {
    if (!obj || !Object.hasOwn(obj, key) || typeof obj[key] !== "string") {
      throw new Error("Unknown translation: " + label);
    }
    if (typeof text !== "string" || !text.trim() || hasReservedSentinel(text) ||
        /CCA_CODEX_PORTAL_(?:BEGIN|END)|[\u0000-\u0008\u000b\u000c\u000e-\u001f\ud800-\udfff]/u.test(text)) {
      throw new Error("Invalid translation: " + label);
    }
    if (obj[key] === text) return;
    if (formatTokens(obj[key], dynamic) !== formatTokens(text, dynamic)) {
      throw new Error("Placeholder mismatch: " + label);
    }
    obj[key] = text;
    changed = true;
  }

  for (const [section, changes] of fields(overrides, base.app)) {
    const label = base.app + "." + section;
    const edits = fields(changes, label);
    if (section === "entries" || section === "dynamicPatterns") {
      const rules = pack[section] || [];
      const byKey = new Map(rules.map((rule) => [rule.key, rule]));
      if (byKey.size !== rules.length) throw new Error("Duplicate base key: " + label);
      const dynamic = section === "dynamicPatterns";
      for (const [key, value] of edits) {
        replace(byKey.get(key), dynamic ? "replacement" : "target", value, label + "." + key, dynamic);
      }
    } else if (section === "jsonCatalog") {
      for (const [id, value] of edits) replace(pack.jsonCatalog, id, value, label + "." + id);
    } else if (section === "pluginMetadata") {
      for (const [id, metadata] of edits) {
        if (!Object.hasOwn(pack.pluginMetadata || {}, id)) throw new Error("Unknown plugin: " + id);
        const plugin = pack.pluginMetadata[id];
        for (const [key, value] of fields(metadata, id)) {
          const field = label + "." + id + "." + key;
          if (key === "defaultPrompt" && Array.isArray(value) && value.length === plugin[key]?.length) {
            value.forEach((text, i) => replace(plugin[key], i, text, field));
          } else if (["displayName", "shortDescription", "longDescription", "category"].includes(key)) {
            replace(plugin, key, value, field);
          } else throw new Error("Invalid plugin field: " + field);
        }
      }
    } else throw new Error("Unknown override section: " + label);
  }
  if (!changed) return null;
  checkSourceConflicts(pack);
  pack.locale = "zh-HK";
  return pack;
}

function main() {
  const args = parseArgs(process.argv);
  const overrides = args.hkOverrides ? readOverrides(args.hkOverrides) : new Map();
  fs.mkdirSync(args.outDir, { recursive: true });

  const qqxCn = args.agQqxDir ? loadQqxDictDir(path.join(args.agQqxDir, "dicts")) : null;
  const qqxTw = args.agQqxDir ? loadQqxDictDir(path.join(args.agQqxDir, "dicts_tw")) : null;
  const yihengCn = args.agYihengDict
    ? JSON.parse(fs.readFileSync(args.agYihengDict, "utf8")).exact || null
    : null;

  // A caller-supplied directory is a legacy/custom snapshot. Its set of
  // locales (and the existing opt-in TW override behavior) is preserved.
  const repository = args.builtinDir === builtin;
  const catalog = repository ? compileCatalog() : null;
  const inputs = catalog
    ? catalog.packs.map(pack => [pack.app + "." + pack.locale + ".json", pack])
    : fs.readdirSync(args.builtinDir)
        .filter(f => f.endsWith(".json") && f !== "manifest.json")
        .sort()
        .map(f => [f, JSON.parse(fs.readFileSync(path.join(args.builtinDir, f), "utf8"))]);
  const forNewHK = repository && (args.claudeFrontendTw || qqxTw) ? translateNewHongKongTerms() : undefined;

  const manifestFiles = [];
  const staged = new Map();
  function stage(filename, pack) {
    if (manifestFiles.some((f) => (f.app === pack.app && f.locale === pack.locale) ||
      f.filename.toLowerCase() === filename.toLowerCase())) {
      throw new Error("Duplicate pack slot or filename: " + filename);
    }
    const bytes = Buffer.from(JSON.stringify(pack), "utf8");
    if (bytes.length > MAX_PACK_BYTES) {
      throw new Error(filename + " exceeds 8 MiB remote pack budget (" + bytes.length + " bytes)");
    }
    checkRepeatedPhrases(filename, pack);
    staged.set(filename, bytes);
    const sha256 = crypto.createHash("sha256").update(bytes).digest("hex");
    manifestFiles.push({
      app: pack.app,
      locale: pack.locale,
      filename,
      packVersion: pack.packVersion,
      sha256,
      bytes: bytes.length,
      entries: pack.entries.length,
      jsonCatalog: Object.keys(pack.jsonCatalog || {}).length,
      dynamicPatterns: (pack.dynamicPatterns || []).length,
      pluginMetadata: Object.keys(pack.pluginMetadata || {}).length,
    });
  }

  for (let [filename, pack] of inputs) {
    if (args.packVersion) {
      pack.packVersion = args.packVersion;
    }
    if (pack.app === "claude") {
      if (pack.locale === "zh-CN") {
        pack = enrichClaudePack(pack, args.claudeFrontendCn, "zh-CN");
      } else if (pack.locale === "zh-TW") {
        pack = enrichClaudePack(pack, args.claudeFrontendTw, "zh-TW");
      } else if (repository && pack.locale === "zh-HK") {
        pack = enrichClaudePack(pack, args.claudeFrontendTw, "zh-TW", forNewHK);
      }
    } else if (pack.app === "antigravity") {
      if (pack.locale === "zh-CN") {
        pack = enrichAntigravityPack(pack, qqxCn, yihengCn);
      } else if (pack.locale === "zh-TW") {
        pack = enrichAntigravityPack(pack, qqxTw, null);
      } else if (repository && pack.locale === "zh-HK") {
        pack = enrichAntigravityPack(pack, qqxTw, null, forNewHK);
      }
    }

    if (repository && pack.locale === "zh-HK" && overrides.has(pack.app)) {
      pack = regionalPack(pack, overrides.get(pack.app)) ?? pack;
      overrides.delete(pack.app);
    }
    stage(filename, pack);
    if (!repository && pack.locale === "zh-TW" && overrides.has(pack.app)) {
      const hk = regionalPack(pack, overrides.get(pack.app));
      if (hk) stage(pack.app + ".zh-HK.json", hk);
      overrides.delete(pack.app);
    }
  }
  if (overrides.size) throw new Error("Missing zh-TW base: " + [...overrides.keys()].join(", "));
  for (const [filename, bytes] of staged) fs.writeFileSync(path.join(args.outDir, filename), bytes);

  // Re-exporting the same catalog must not change the manifest pin.
  const standard = catalog && !args.packVersion && !args.hkOverrides && !args.agQqxDir &&
    !args.agYihengDict && !args.claudeFrontendCn && !args.claudeFrontendTw;
  const manifest = {
    schemaVersion: 1,
    publishedAt: standard ? catalog.publishedAt : new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    files: manifestFiles.map(({ app, locale, filename, packVersion, sha256 }) => ({
      app,
      locale,
      filename,
      packVersion,
      sha256,
    })),
  };
  const manifestText = `${JSON.stringify(manifest, null, 2)}\n`;
  fs.writeFileSync(path.join(args.outDir, "manifest.json"), manifestText, "utf8");
  const manifestSha256 = crypto.createHash("sha256").update(manifestText, "utf8").digest("hex");

  console.log(JSON.stringify({ outDir: args.outDir, manifestSha256, files: manifestFiles }, null, 2));
}

main();
