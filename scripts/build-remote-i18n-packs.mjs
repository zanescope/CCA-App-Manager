#!/usr/bin/env node
// Build verified remote hot-update localization packs + pinned SHA-256 manifest.json
// from CCA's built-in curated baseline packs plus optional MIT-licensed upstream catalogs
// (such as `javaht/claude-desktop-zh-cn` frontend JSON catalogs and `qqxpee/antigravity2-cn`
// / `yiheng8023/antigravity-chinese` dictionaries).
//
// Usage:
//   node scripts/build-remote-i18n-packs.mjs --out <outDir> [--version 0.4.0-remote] \
//     [--claude-frontend-cn <path>] [--claude-frontend-tw <path>] \
//     [--ag-qqx-dir <dir>] [--ag-yiheng-dict <path>]
//
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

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
    builtinDir: path.resolve("crates/foundation/i18n-pack/packs"),
    outDir: null,
    packVersion: null,
    claudeFrontendCn: null,
    claudeFrontendTw: null,
    agQqxDir: null,
    agYihengDict: null,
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
    } else {
      throw new Error(`Unknown or incomplete flag: ${flag}`);
    }
  }
  if (!args.outDir) {
    throw new Error("Missing required --out <outDir> argument.");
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

function placeholdersOf(text) {
  const matches = text.match(/(?:\$\{[^}]+\}|\{\{[^}]+\}\}|\{[A-Za-z0-9_]+\}|%(?:\d+\$)?[sdifuxXo])/g) || [];
  return matches.sort().join("\u0000");
}

function enrichClaudePack(pack, catalogPath, locale) {
  if (!catalogPath) return pack;
  const raw = JSON.parse(fs.readFileSync(catalogPath, "utf8"));
  const catalog = {};
  for (const [id, val] of Object.entries(raw)) {
    if (typeof id !== "string" || !id.trim()) continue;
    if (typeof val !== "string" || !val.trim()) continue;
    if (hasReservedSentinel(id) || hasReservedSentinel(val)) continue;
    catalog[id] = cleanClaudeCatalogValue(val, locale);
  }
  // Supplement the reviewed client snapshot without overwriting newer local
  // messages or reintroducing placeholder/ICU errors from older catalogs.
  return { ...pack, jsonCatalog: { ...catalog, ...pack.jsonCatalog } };
}

function enrichAntigravityPack(pack, qqxDict, yihengDict) {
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
        target: dst,
        scope,
        staticJs: false,
      });
    }
  };

  if (yihengDict) appendFrom(yihengDict, "ui");
  if (qqxDict) appendFrom(qqxDict, "ui");
  return { ...pack, entries };
}

function main() {
  const args = parseArgs(process.argv);
  fs.mkdirSync(args.outDir, { recursive: true });

  const qqxCn = args.agQqxDir ? loadQqxDictDir(path.join(args.agQqxDir, "dicts")) : null;
  const qqxTw = args.agQqxDir ? loadQqxDictDir(path.join(args.agQqxDir, "dicts_tw")) : null;
  const yihengCn = args.agYihengDict
    ? JSON.parse(fs.readFileSync(args.agYihengDict, "utf8")).exact || null
    : null;

  const filenames = fs
    .readdirSync(args.builtinDir)
    .filter((f) => f.endsWith(".json") && f !== "manifest.json")
    .sort();

  const manifestFiles = [];
  for (const filename of filenames) {
    let pack = JSON.parse(fs.readFileSync(path.join(args.builtinDir, filename), "utf8"));
    if (args.packVersion) {
      pack.packVersion = args.packVersion;
    }
    if (pack.app === "claude") {
      if (pack.locale === "zh-CN") {
        pack = enrichClaudePack(pack, args.claudeFrontendCn, "zh-CN");
      } else if (pack.locale === "zh-TW") {
        pack = enrichClaudePack(pack, args.claudeFrontendTw, "zh-TW");
      }
    } else if (pack.app === "antigravity") {
      if (pack.locale === "zh-CN") {
        pack = enrichAntigravityPack(pack, qqxCn, yihengCn);
      } else if (pack.locale === "zh-TW") {
        pack = enrichAntigravityPack(pack, qqxTw, null);
      }
    }

    const serialized = JSON.stringify(pack);
    const bytes = Buffer.from(serialized, "utf8");
    if (bytes.length > MAX_PACK_BYTES) {
      throw new Error(`${filename} exceeds 8 MiB remote pack budget (${bytes.length} bytes)`);
    }
    fs.writeFileSync(path.join(args.outDir, filename), bytes);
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

  const manifest = {
    schemaVersion: 1,
    publishedAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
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
