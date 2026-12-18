#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-only
// Read the standalone renderer as source, never import or execute the client's bundle.
// Run: node scripts/audit-antigravity-strings.mjs path/to/renderer.js > report.json
import fs from "node:fs";
import { createHash } from "node:crypto";
import ts from "typescript";

const filename = process.argv[2];
if (!filename) throw new Error("Provide the standalone renderer JavaScript file.");
const bytes = fs.readFileSync(filename);
const ast = ts.createSourceFile("renderer.js", bytes.toString("utf8"), ts.ScriptTarget.Latest, false, ts.ScriptKind.JS);
if (ast.parseDiagnostics.length) throw new Error("Invalid renderer JavaScript. Check the input file.");
const fields = new Set([
  "description", "name", "label", "tooltip", "tooltipText", "title", "message", "text", "detail",
  "subtitle", "children", "aria-label", "placeholder", "emptyText", "body", "header", "heading",
  "footer", "tooltipContent", "buttonText", "helpText", "summary", "alt", "hint", "subTitle",
  "actionLabel", "confirmText", "cancelText", "errorMessage", "displayName", "caption", "content",
  "primaryText", "secondaryText", "ariaLabel", "emptyMessage", "badge", "ariaDescription",
]);
const literals = new Map();
const templates = new Map();
function collect(node, field) {
  if (!node) return;
  if (ts.isConditionalExpression(node)) {
    collect(node.whenTrue, field);
    collect(node.whenFalse, field);
    return;
  }
  if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken) {
    return collect(node.right, field);
  }
  const dynamic = ts.isTemplateExpression(node);
  if (!dynamic && !ts.isStringLiteralLike(node)) return;
  const value = dynamic
    ? node.head.text + node.templateSpans.map(span => "<?>" + span.literal.text).join("")
    : node.text;
  const text = value.trim();
  if (!/[a-z]/i.test(text) || text.length > 1800 || /\bhttps?:\/\/|^#|^[a-z0-9_.:-]+$|\/\*\*/.test(text)) return;
  const target = dynamic ? templates : literals;
  if (!target.has(text)) target.set(text, { field, offset: node.pos, text });
}
function visit(node) {
  if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression)
      && node.expression.name.text === "createElement") {
    for (let i = 2; i < node.arguments.length; i++) collect(node.arguments[i], "children");
  }
  if (ts.isPropertyAssignment(node) && fields.has(node.name.text)) collect(node.initializer, node.name.text);
  if (ts.isGetAccessor(node) && fields.has(node.name.text)) {
    for (const stmt of node.body?.statements ?? []) {
      if (ts.isReturnStatement(stmt)) collect(stmt.expression, node.name.text);
    }
  }
  ts.forEachChild(node, visit);
}
visit(ast);

// Match the ambiguity and length guards in adapters/antigravity/src/runtime.rs.
// Candidates include product names, command samples and styles. Review before translating.
function normalize(text) {
  return text.replace(/[‘’]/g, "'").replace(/[“”]/g, '"').replace(/…/g, "...").replace(/\s+/g, " ").toLowerCase();
}
const candidates = [...literals.values()].filter(({ field, text }) => field !== "name" || text.includes(" "));
function audit(locale) {
  const packPath = new URL("../crates/foundation/i18n-pack/packs/antigravity." + locale + ".json", import.meta.url);
  const pack = JSON.parse(fs.readFileSync(packPath, "utf8"));
  const dict = new Map(pack.entries.map(entry => [entry.source.trim(), entry.target]));
  const patterns = pack.dynamicPatterns.map(rule => new RegExp(rule.pattern));
  const variants = new Map();
  for (const [key, target] of dict) {
    const k = normalize(key);
    variants.set(k, variants.has(k) && variants.get(k) !== target ? null : target);
  }
  const missing = candidates.filter(({ text }) => {
    if (dict.has(text)) return false;
    if (text.length > 2 && text.length <= 1600 && variants.get(normalize(text))) return false;
    return text.length > 240 || !patterns.some(pattern => pattern.test(text));
  });
  return { locale, packVersion: pack.packVersion, matched: candidates.length - missing.length, missing };
}

// Templates require a reviewer to check the runtime types and sample substitutions.
console.log(JSON.stringify({
  rendererSha256: createHash("sha256").update(bytes).digest("hex"),
  candidates: candidates.length,
  packs: ["zh-CN", "zh-TW", "zh-HK"].map(audit),
  templates: [...templates.values()],
}, null, 2));
