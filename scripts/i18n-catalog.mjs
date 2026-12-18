// SPDX-License-Identifier: AGPL-3.0-only
// Compile one row per match key. A locale is always an explicit value, even
// when all three translations happen to be identical.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { checkRepeatedPhrases } from "./i18n-repetitions.mjs";

import { apps, locales, parseUniqueJson } from "./pack-schema.mjs";
export { apps, locales, parseUniqueJson };

export const catalogDir = fileURLToPath(new URL("../crates/foundation/i18n-pack/catalog", import.meta.url));
const sections = ["dynamicPatterns", "entries", "pluginMetadata", "jsonCatalog"];
const pluginFields = ["displayName", "shortDescription", "longDescription", "category", "defaultPrompt"];
const utf8 = new TextDecoder("utf-8", { fatal: true });

function requireValid(ok, message) {
  if (!ok) throw new Error(message);
}

function checkFields(value, allowed, required = allowed) {
  requireValid(value && typeof value === "object" && !Array.isArray(value), "expected an object");
  for (const key of Object.keys(value)) requireValid(allowed.includes(key), "unknown field " + key);
  for (const key of required) requireValid(Object.hasOwn(value, key), "missing " + key);
}

function text(value, label) {
  requireValid(typeof value === "string" && value.trim() &&
    !/CCA_(?:I18N|(?:AG|CLAUDE|CODEX)_PORTAL)_(?:BEGIN|END)|[\u0000-\u0008\u000b\u000c\u000e-\u001f\ud800-\udfff]/u.test(value),
    "invalid text for " + label);
  return value;
}

export function placeholdersOf(value) {
  const matches = value.match(/(?:\$\{[^}]+\}|\{\{[^}]+\}\}|\{[A-Za-z0-9_]+\}|%(?:\d+\$)?[sdifuxXo])/g) || [];
  return matches.sort().join("\u0000");
}

export function formatTokens(value, dynamic) {
  const tokens = value.match(/\{[\w.-]+\s*,\s*\w+|[{}#]|<\/?[a-zA-Z][^<>]*>/g) || [];
  if (/,\s*(?:plural|select|selectordinal)\s*,/.test(value)) {
    tokens.push(...(value.match(/(?:=\d+|\b[\w.-]+)(?=\s*\{)/g) || []));
  }
  if (dynamic) tokens.push(...(value.match(/\$(?:\d+|[$&'\x60]|<[^>]+>)/g) || []));
  return JSON.stringify([placeholdersOf(value), tokens]);
}

function checkTranslations(values, dynamic = false) {
  // A locale may change the order of named numeric arguments (e.g. "1 of 3").
  const shapes = locales.map(locale => {
    const value = text(values[locale], locale);
    const numbers = (value.match(/\{[\w.-]+,\s*number\}/g) ?? []).sort();
    return JSON.stringify([numbers, formatTokens(value.replace(/\{[\w.-]+,\s*number\}/g, "{}"), dynamic)]);
  });
  requireValid(new Set(shapes).size === 1, "incompatible placeholders, tags or captures");
}

// Check the original as well as the three columns. Moving a tagged phrase is
// legitimate. In an ICU select arm, low {Light} contains text, not an argument.
// The Rust ICU parser validates the full branch structure when loading a pack.
function sourceSignature(value) {
  const icu = /,\s*(?:plural|select|selectordinal)\s*,/.test(value);
  const tags = value.match(/<\/?[a-zA-Z][^<>]*>/g) ?? [];
  const args = value.match(/\{[\w.-]+\s*,\s*\w+/g) ?? [];
  return JSON.stringify([icu ? null : placeholdersOf(value), args.sort(), tags.sort()]);
}

function checkCaptures(row) {
  // The first alternative always matches, so the pattern is parsed but never run.
  const count = new RegExp("|(?:" + row.pattern + ")").exec("").length - 1;
  for (const locale of locales) {
    const refs = new Set();
    for (const [, n] of row[locale].matchAll(/\$\$|\$(\d+)/g)) {
      if (n !== undefined) refs.add(Number(n));
    }
    requireValid(refs.size === count && [...refs].every(n => n > 0 && n <= count),
      "missing or invalid capture in " + locale);
  }
}

function checkPlugin(row) {
  const keys = Object.keys(row[locales[0]]);
  requireValid(keys.length, "empty plugin");
  for (const locale of locales) checkFields(row[locale], pluginFields, keys);
  for (const locale of locales) requireValid(Object.keys(row[locale]).length === keys.length, "plugin field mismatch");
  for (const field of keys) {
    const columns = read => Object.fromEntries(locales.map(locale => [locale, read(row[locale][field])]));
    if (field === "defaultPrompt") {
      const n = row[locales[0]][field].length;
      for (const locale of locales) {
        const prompts = row[locale][field];
        requireValid(Array.isArray(prompts) && prompts.length === n, "plugin prompt count mismatch");
      }
      for (let i = 0; i < n; i++) checkTranslations(columns(prompts => prompts[i]));
    } else checkTranslations(columns(value => value));
  }
}

function compileSection(file, section, packs) {
  const isEntry = section === "entries", dynamic = section === "dynamicPatterns";
  const required = [...locales, ...(isEntry ? ["key", "source", "scope"] :
    dynamic ? ["key", "pattern", "scope"] : ["id"])];
  const allowed = [...required, ...(isEntry ? ["staticJs"] : []),
    ...(section === "jsonCatalog" ? ["source"] : [])];
  for (const pack of packs) pack[section] = isEntry || dynamic ? [] : Object.create(null);
  const seen = new Set();
  const lines = utf8.decode(fs.readFileSync(file)).trimEnd().split(/\r?\n/);
  for (const [i, line] of lines.entries()) {
    let key = "";
    try {
      const row = parseUniqueJson(line, "catalog");
      checkFields(row, allowed, required);
      key = text(isEntry || dynamic ? row.key : row.id, "key");
      requireValid(!seen.has(key), "duplicate record");
      seen.add(key);
      for (const field of ["source", "scope", "pattern"]) {
        if (Object.hasOwn(row, field)) text(row[field], field);
      }
      if (Object.hasOwn(row, "staticJs")) requireValid(typeof row.staticJs === "boolean", "invalid staticJs");
      if (section === "pluginMetadata") checkPlugin(row);
      else checkTranslations(row, dynamic);
      if (dynamic) checkCaptures(row);
      if (row.source !== undefined) {
        const signature = sourceSignature(row.source);
        for (const locale of locales) {
          requireValid(sourceSignature(row[locale]) === signature, "source placeholder or tag mismatch in " + locale);
        }
      }
      for (const pack of packs) {
        const output = pack[section], value = row[pack.locale];
        if (isEntry) {
          const entry = { key, source: row.source, target: value, scope: row.scope };
          if (row.staticJs !== undefined) entry.staticJs = row.staticJs;
          output.push(entry);
        } else if (dynamic) {
          output.push({ key, pattern: row.pattern, replacement: value, scope: row.scope });
        } else {
          output[key] = value;
        }
      }
    } catch (error) {
      throw new Error(file + ":" + (i + 1) + " " + key + " " + error.message);
    }
  }
}

export function checkSourceConflicts(pack) {
  const translations = new Map();
  for (const { key, source, target, scope } of pack.entries) {
    const slot = pack.app === "antigravity" ? source.trim() : JSON.stringify([scope, source]);
    if (translations.has(slot) && translations.get(slot) !== target) {
      throw new Error("Conflicting translation: " + key);
    }
    translations.set(slot, target);
  }
}

export function compileCatalog(directory = catalogDir, selected = apps) {
  const index = parseUniqueJson(utf8.decode(fs.readFileSync(path.join(directory, "index.json"))), "index");
  checkFields(index, ["schemaVersion", "packVersion", "publishedAt", "clients"]);
  requireValid(index.schemaVersion === 1 && Number.isFinite(Date.parse(index.publishedAt)), "invalid catalog version or date");
  const packVersion = text(index.packVersion, "packVersion");
  checkFields(index.clients, apps);
  const packs = [];
  for (const app of selected) {
    requireValid(apps.includes(app), "unknown app " + app);
    const meta = index.clients[app];
    const required = ["clientVersions", "description", "contentSkipSelectors", "sections"];
    checkFields(meta, [...required, "preloadAnchors"], required);
    text(meta.clientVersions, "clientVersions");
    checkFields(meta.description, locales);
    requireValid(Array.isArray(meta.contentSkipSelectors) && meta.contentSkipSelectors.every(s => typeof s === "string"), "invalid selectors");
    requireValid(Array.isArray(meta.sections) && meta.sections.includes("entries") &&
      meta.sections.every(s => sections.includes(s)) && new Set(meta.sections).size === meta.sections.length, "invalid sections for " + app);
    const clientDir = path.join(directory, app);
    for (const file of fs.readdirSync(clientDir)) {
      if (file.endsWith(".jsonl")) requireValid(meta.sections.includes(file.slice(0, -6)), "unlisted section " + file);
    }
    const outputs = locales.map(locale => ({
      schemaVersion: 1, app, locale, packVersion,
      description: text(meta.description[locale], locale), contentSkipSelectors: meta.contentSkipSelectors,
      ...(meta.preloadAnchors === undefined ? {} : {preloadAnchors: meta.preloadAnchors}),
    }));
    for (const section of meta.sections) compileSection(path.join(clientDir, section + ".jsonl"), section, outputs);
    for (const pack of outputs) {
      checkSourceConflicts(pack);
      checkRepeatedPhrases(app + "." + pack.locale, pack);
    }
    packs.push(...outputs);
  }
  return { packs, publishedAt: index.publishedAt };
}
