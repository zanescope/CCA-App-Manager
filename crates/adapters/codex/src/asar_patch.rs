//! Codex Desktop ASAR localization planner:
//! 1. Safe Statsig `enable_i18n` gate patching (aborts cleanly on any ambiguous occurrence)
//! 2. Shared pure-Rust JS token-stream structural string literal scanner (`i18n_pack::js_patch`)
//!    for native menu & shell strings using verified `i18n-pack` dictionaries while strictly
//!    avoiding structural traps (comments, regex literals, imports/requires, object keys,
//!    property-key lookups/calls, `icon`/`role`/`type` property values, and protected JS literals).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use asar_core::{parse_asar_bytes, AsarPatchSpec};
pub use i18n_pack::js_patch::JsLiteralPatchStats;
use i18n_pack::js_patch::{patch_js_menu_literals_with_options, JsPatchOptions};
use i18n_pack::{lint_pack, LocalizationPack};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{CodexError, Result};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum I18nGateStatus {
    Missing,
    AlreadyEnabled,
    Patched,
    Ambiguous,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct I18nGateResult {
    pub status: I18nGateStatus,
    pub changed_count: usize,
    pub recognized_count: usize,
    pub ambiguous_count: usize,
}

#[derive(Debug, Clone)]
pub struct CodexAsarPatchPlan {
    pub spec: AsarPatchSpec,
    pub i18n_gate: I18nGateResult,
    pub menu_stats: JsLiteralPatchStats,
    pub patched_entries: Vec<String>,
    pub pack_version: String,
    pub pack_sha256: String,
}

/// Safely rewrite Statsig `get("enable_i18n", false)` / `get("enable_i18n", !1)` fallbacks.
/// Rejects modification if any `enable_i18n` occurrence does not match the known safe call shape.
pub fn patch_i18n_gate_source(source: &str) -> (I18nGateResult, String) {
    let key_re =
        Regex::new(r#"(?:"enable_i18n"|'enable_i18n'|`enable_i18n`)"#).expect("valid key regex");
    let call_re = Regex::new(
        r#"(?P<prefix>(?:[\w$?]+\.)?get\(\s*(?:"enable_i18n"|'enable_i18n'|`enable_i18n`)\s*,\s*)(?P<val>false|true|!1|!0)(?P<suffix>\s*\))"#,
    )
    .expect("valid call regex");

    let key_count = key_re.find_iter(source).count();
    if key_count == 0 {
        return (
            I18nGateResult {
                status: I18nGateStatus::Missing,
                changed_count: 0,
                recognized_count: 0,
                ambiguous_count: 0,
            },
            source.to_string(),
        );
    }

    let captures: Vec<_> = call_re.captures_iter(source).collect();
    if captures.len() != key_count {
        return (
            I18nGateResult {
                status: I18nGateStatus::Ambiguous,
                changed_count: 0,
                recognized_count: captures.len(),
                ambiguous_count: key_count.saturating_sub(captures.len()),
            },
            source.to_string(),
        );
    }

    let mut changed = 0usize;
    let patched = call_re
        .replace_all(source, |caps: &regex::Captures| {
            let prefix = &caps["prefix"];
            let val = &caps["val"];
            let suffix = &caps["suffix"];
            match val {
                "false" => {
                    changed += 1;
                    format!("{prefix}true{suffix}")
                }
                "!1" => {
                    changed += 1;
                    format!("{prefix}!0{suffix}")
                }
                _ => format!("{prefix}{val}{suffix}"),
            }
        })
        .into_owned();

    let status = if changed > 0 {
        I18nGateStatus::Patched
    } else {
        I18nGateStatus::AlreadyEnabled
    };

    (
        I18nGateResult {
            status,
            changed_count: changed,
            recognized_count: captures.len(),
            ambiguous_count: 0,
        },
        patched,
    )
}

/// Lexically and structurally scan JS source and safely replace only non-structural string
/// literals present in `dictionary`, delegating to the shared `i18n_pack::js_patch` engine.
pub fn patch_js_menu_literals(
    source: &str,
    dictionary: &BTreeMap<String, String>,
) -> (JsLiteralPatchStats, String) {
    patch_js_menu_literals_with_options(source, dictionary, &JsPatchOptions::default())
}

fn is_patchable_js_entry(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    if lower.starts_with("node_modules/") || lower.contains("/node_modules/") {
        return false;
    }
    lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs")
}

/// Build a complete, self-checked `AsarPatchSpec` for Codex Desktop `app.asar`:
/// - Validates `pack` via `i18n_pack::lint_pack`
/// - Applies `enable_i18n` Statsig gate patching (refusing immediately on any ambiguity)
/// - Applies lexically guarded menu/UI string replacements from `pack`
pub fn build_codex_asar_patch_spec(
    asar_bytes: &[u8],
    pack: &LocalizationPack,
) -> Result<CodexAsarPatchPlan> {
    let lint = lint_pack(pack);
    if !lint.ok {
        let detail = lint
            .issues
            .first()
            .map(|i| i.message.clone())
            .unwrap_or_default();
        return Err(CodexError::InvalidPack(format!(
            "Codex 词库质检未通过（{} 项错误）: {detail}",
            lint.error_count
        )));
    }

    let mut dictionary = BTreeMap::new();
    for entry in &pack.entries {
        if entry.static_js {
            dictionary.insert(entry.source.clone(), entry.target.clone());
        }
    }

    let parsed = parse_asar_bytes(asar_bytes.to_vec())?;
    let entries = parsed.list_entries()?;

    let mut spec = AsarPatchSpec::new();
    let mut patched_entries = Vec::new();
    let mut gate_changed = 0usize;
    let mut gate_recognized = 0usize;
    let mut menu_stats = JsLiteralPatchStats::default();

    for entry in entries {
        if entry.unpacked || entry.is_symlink || !is_patchable_js_entry(&entry.relative_path) {
            continue;
        }
        let Ok(raw) = parsed.read_entry_utf8(&entry.relative_path) else {
            continue;
        };

        let mut working = raw.clone();
        if working.contains("enable_i18n") {
            let (gate_res, updated) = patch_i18n_gate_source(&working);
            if gate_res.status == I18nGateStatus::Ambiguous {
                return Err(CodexError::AmbiguousI18nGate(gate_res.ambiguous_count));
            }
            gate_changed += gate_res.changed_count;
            gate_recognized += gate_res.recognized_count;
            working = updated;
        }

        let (file_menu_stats, updated_menu) = patch_js_menu_literals(&working, &dictionary);
        menu_stats.replaced_count += file_menu_stats.replaced_count;
        menu_stats.already_localized_count += file_menu_stats.already_localized_count;
        menu_stats.skipped_trap_count += file_menu_stats.skipped_trap_count;
        working = updated_menu;

        if working != raw {
            patched_entries.push(entry.relative_path.clone());
            spec.replace(entry.relative_path, working.into_bytes());
        }
    }

    let gate_status = if gate_recognized == 0 {
        I18nGateStatus::Missing
    } else if gate_changed > 0 {
        I18nGateStatus::Patched
    } else {
        I18nGateStatus::AlreadyEnabled
    };

    if gate_status == I18nGateStatus::Missing
        && menu_stats.replaced_count == 0
        && menu_stats.already_localized_count == 0
    {
        return Err(CodexError::NoPatchTargetsFound);
    }

    let pack_sha256 = pack
        .fingerprint_sha256()
        .map_err(|e| CodexError::InvalidPack(e.to_string()))?;

    Ok(CodexAsarPatchPlan {
        spec,
        i18n_gate: I18nGateResult {
            status: gate_status,
            changed_count: gate_changed,
            recognized_count: gate_recognized,
            ambiguous_count: 0,
        },
        menu_stats,
        patched_entries,
        pack_version: pack.pack_version.clone(),
        pack_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_lexical_scanner_translates_menu_labels_and_avoids_structural_traps() {
        let mut dict = BTreeMap::new();
        dict.insert("New Thread".into(), "新建对话".into());
        dict.insert("Quit Codex".into(), "退出 Codex".into());
        dict.insert("Settings".into(), "设置".into()); // protected structural literal!

        let src = r#"
// New Thread comment must stay intact
/* Quit Codex block comment */
import x from "New Thread";
const mod = require("Quit Codex");
const re = /"New Thread"/g;
if (item.role === "Quit Codex" || label !== "New Thread") { console.log(1); }
const menu = [
  { role: "Quit Codex", icon: "New Thread", label: "New Thread" },
  { type: "Quit Codex", label: cond ? "New Thread" : "Quit Codex" },
  { "New Thread": "Settings", title: "Quit Codex" },
];
"#;

        let (stats, patched) = patch_js_menu_literals(src, &dict);
        // Only the 4 genuine UI values should be replaced:
        // label: "New Thread", ternary "New Thread", ternary "Quit Codex", title: "Quit Codex"
        assert_eq!(stats.replaced_count, 4);
        assert!(stats.skipped_trap_count >= 7);
        assert!(patched.contains("// New Thread comment must stay intact"));
        assert!(patched.contains("/* Quit Codex block comment */"));
        assert!(patched.contains(r#"import x from "New Thread";"#));
        assert!(patched.contains(r#"require("Quit Codex")"#));
        assert!(patched.contains(r#"const re = /"New Thread"/g;"#));
        assert!(patched.contains(r#"if (item.role === "Quit Codex" || label !== "New Thread")"#));
        assert!(patched.contains(r#"role: "Quit Codex", icon: "New Thread", label: "新建对话""#));
        assert!(patched.contains(r#"type: "Quit Codex", label: cond ? "新建对话" : "退出 Codex""#));
        assert!(patched.contains(r#"{ "New Thread": "Settings", title: "退出 Codex" }"#));
    }

    #[test]
    fn codex_js_scanner_preserves_property_lookups_and_conditional_subscripts_at_runtime() {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Codex".into(), "退出 Codex".into());
        dict.insert("New Thread".into(), "新建对话".into());

        let js = r#"
const items = { "Quit Codex": 7 };
const flag = true;
const val = items["Quit Codex"];
const optVal = items?.["Quit Codex"];
const parenOptVal = items?.[("Quit Codex")];
const hasOwnCheck = Object.hasOwn(items, "Quit Codex");
const hasOwnParenCheck = (Object.hasOwn)(items, "Quit Codex");
const hasOwnCommaParenCheck = (0, Object.hasOwn)(items, "Quit Codex");
const hasOwnApplyCheck = Object.hasOwn.apply(Object, [items, "Quit Codex"]);
const hasOwnApplyArrayOfCheck = Object.hasOwn.apply(Object, Array.of(items, "Quit Codex"));
const hasOwnApplyConcatCheck = Object.hasOwn.apply(Object, [items].concat("Quit Codex"));
const hasOwnApplySliceCheck = Object.hasOwn.apply(Object, [null, items, "Quit Codex"].slice(1));
const hasOwnApplyParenSliceCheck = Object.hasOwn.apply(Object, ([null, items, "Quit Codex"]).slice(1));
const hasOwnApplyDoubleParenSliceCheck = Object.hasOwn.apply(Object, (([null, items, "Quit Codex"])).slice(1));
const hasOwnApplyCommaSliceCheck = Object.hasOwn.apply(Object, (0, [null, items, "Quit Codex"]).slice(1));
const hasOwnApplyReverseCheck = Object.hasOwn.apply(Object, ["Quit Codex", items].reverse());
const hasOwnApplyFromMapCheck = Object.hasOwn.apply(Object, Array.from([items, null], (v, i) => (i ? "Quit Codex" : v)));
const hasOwnApplyArrayLikeCheck = Object.hasOwn.apply(Object, { 0: items, 1: "Quit Codex", length: 2 });
const hasOwnSpreadRegexCommaCheck = Object.hasOwn(...[/,/.test(",") ? items : {}], "Quit Codex");
const hasOwnSpreadRegexBracketCheck = Object.hasOwn(...[/]/.test("]") ? items : {}], "Quit Codex");
const hasOwnSpreadTemplateCommaCheck = Object.hasOwn(...[`${1, 2}` ? items : {}], "Quit Codex");
const hasOwnSpreadCommaParenCheck = Object.hasOwn(...([/,/], [items, "Quit Codex"]));
const hasOwnBindSplitCheck = Object.hasOwn.bind(Object, items)("Quit Codex");
const hasOwnBindDeferredCheck = Object.hasOwn.bind(Object)(items, "Quit Codex");
const hasOwnBindFullCheck = Object.hasOwn.bind(Object, items, "Quit Codex")();
const hasOwnBindApplyCheck = Object.hasOwn.bind(Object, items).apply(null, ["Quit Codex"]);
const hasOwnBindCallCheck = Object.hasOwn.bind(Object, items).call(null, "Quit Codex");
const hasOwnDoubleBindCheck = Object.hasOwn.bind(Object).bind(null, items)("Quit Codex");
const hasOwnReflectApplyBindCheck = Reflect.apply(Object.hasOwn.bind(Object, items), null, ["Quit Codex"]);
const parenInCheck = ("Quit Codex") in items;
let forHeaderInCheck = false;
for (let k = 0; k < 1 && "Quit Codex" in items; k++) { forHeaderInCheck = true; }
const hasOwnSpreadArrayOfCheck = Object.hasOwn(...Array.of(items, "Quit Codex"));
const hasOwnSpreadArrayLitCheck = Object.hasOwn(...[items, "Quit Codex"]);
const hasOwnCallSpreadCheck = Object.hasOwn.call(Object, ...Array.of(items, "Quit Codex"));
const hasOwnReflectApplyCheck = Reflect.apply(Object.hasOwn, Object, [items, "Quit Codex"]);
const hasOwnReflectApplyArrayOfCheck = Reflect.apply(Object.hasOwn, Object, Array.of(items, "Quit Codex"));
const hasOwnProtoApplyCheck = Object.prototype.hasOwnProperty.apply(items, ["Quit Codex"]);
const hasOwnOptCallCheck = Object.hasOwn?.(items, "Quit Codex");
const hasOwnNestedStringCheck = Object.hasOwn(items, String("Quit Codex"));
const hasOwnOptNestedStringCheck = Object.hasOwn?.(items, String("Quit Codex"));
const hasOwnBracketOptCheck = Object["hasOwn"]?.(items, String("Quit Codex"));
const hasOwnProtoCheck = Object.prototype.hasOwnProperty.call(items, "Quit Codex");
const hasOwnProtoOptCheck = Object.prototype.hasOwnProperty?.call?.(items, String("Quit Codex"));
const hasOwnMethodCheck = items.hasOwnProperty("Quit Codex");
const reflectHasCheck = Reflect.has(items, "Quit Codex");
const reflectOptNestedCheck = Reflect.has?.(items, String("Quit Codex"));
const reflectGetVal = Reflect.get(items, "Quit Codex");
const reflectGetApplyMenuLabel = Reflect.get.apply(Reflect, [{ label: "Quit Codex" }, "label"]);
const reflectApplyGetMenuLabel = Reflect.apply(Reflect.get, Reflect, [{ label: "Quit Codex" }, "label"]);
const reflectGetSpreadMenuLabel = Reflect.get(...[{ label: "Quit Codex" }, "label"]);
const reflectSetApplyHost = {};
Reflect.set.apply(Reflect, Array.of(reflectSetApplyHost, ({ label: "Quit Codex" }).label, { label: "Quit Codex" }));
const reflectSetApplyLabel = reflectSetApplyHost["Quit Codex"].label;
const reflectSetSpreadHost = {};
Reflect.set(...[reflectSetSpreadHost, ({ label: "Quit Codex" }).label], { label: "Quit Codex" });
const reflectSetSpreadLabel = reflectSetSpreadHost["Quit Codex"].label;
const reflectSetRegexSpreadHost = {};
Reflect.set(...[/,/.test(",") ? reflectSetRegexSpreadHost : {}], "Quit Codex", { label: "Quit Codex" });
const reflectSetRegexSpreadLabel = reflectSetRegexSpreadHost["Quit Codex"].label;
const reflectSetBindHost = {};
Reflect.set.bind(Reflect, reflectSetBindHost, "Quit Codex")({ label: "Quit Codex" });
const reflectSetBindLabel = reflectSetBindHost["Quit Codex"].label;
const getterMenuHost = {};
Object.defineProperty(getterMenuHost, "Quit Codex", {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
});
const getterMenuLabel = getterMenuHost["Quit Codex"].label;
const getterApplyHost = {};
Object.defineProperty.apply(Object, [getterApplyHost, "Quit Codex", {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
}]);
const getterApplyLabel = getterApplyHost["Quit Codex"].label;
const defineApplyArrayOfHost = {};
Object.defineProperty.apply(Object, Array.of(defineApplyArrayOfHost, ({ label: "Quit Codex" }).label, {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
}));
const defineApplyArrayOfLabel = defineApplyArrayOfHost["Quit Codex"].label;
const condLookupVal = items[flag ? "Quit Codex" : "Other"];
const condOptLookupVal = items?.[flag ? ("Quit Codex") : "Other"];
const nestedCallLookupVal = items[String("Quit Codex")];
const objExprSubscriptVal = items[({ label: "Quit Codex" }).label];
const condComputedDef = { [flag ? "Quit Codex" : "Other"]: 7 };
const condComputedVal = condComputedDef["Quit Codex"];
class UninitField {
  ["Quit Codex"];
  static [("Quit Codex")];
}
const uninitOwnKey = Object.keys(new UninitField())[0];
const uninitStaticKey = Object.keys(UninitField)[0];
const uiTernary = flag ? "Quit Codex" : "New Thread";
const uiArrTernary = [flag ? "Quit Codex" : "New Thread"];
const uiTopString = String("Quit Codex");
const renderLabel = (s) => s;
const uiOptCallLabel = renderLabel?.("New Thread");
const uiReflectApplyLabel = Reflect.apply(renderLabel, null, ["New Thread"]);
const obj = { "role": "Quit Codex", "icon": "New Thread", "label": "Quit Codex" };
console.log(JSON.stringify({
  val, optVal, parenOptVal, hasOwnCheck, hasOwnParenCheck, hasOwnCommaParenCheck,
  hasOwnApplyCheck, hasOwnApplyArrayOfCheck, hasOwnApplyConcatCheck,
  hasOwnApplySliceCheck, hasOwnApplyParenSliceCheck, hasOwnApplyDoubleParenSliceCheck,
  hasOwnApplyCommaSliceCheck, hasOwnApplyReverseCheck, hasOwnApplyFromMapCheck,
  hasOwnApplyArrayLikeCheck, hasOwnSpreadRegexCommaCheck, hasOwnSpreadRegexBracketCheck,
  hasOwnSpreadTemplateCommaCheck, hasOwnSpreadCommaParenCheck,
  hasOwnBindSplitCheck, hasOwnBindDeferredCheck, hasOwnBindFullCheck,
  hasOwnBindApplyCheck, hasOwnBindCallCheck, hasOwnDoubleBindCheck, hasOwnReflectApplyBindCheck,
  parenInCheck, forHeaderInCheck,
  hasOwnSpreadArrayOfCheck, hasOwnSpreadArrayLitCheck, hasOwnCallSpreadCheck,
  hasOwnReflectApplyCheck, hasOwnReflectApplyArrayOfCheck, hasOwnProtoApplyCheck,
  hasOwnOptCallCheck, hasOwnNestedStringCheck,
  hasOwnOptNestedStringCheck, hasOwnBracketOptCheck, hasOwnProtoCheck, hasOwnProtoOptCheck,
  hasOwnMethodCheck, reflectHasCheck, reflectOptNestedCheck, reflectGetVal,
  reflectGetApplyMenuLabel, reflectApplyGetMenuLabel, reflectGetSpreadMenuLabel,
  reflectSetApplyLabel, reflectSetSpreadLabel, reflectSetRegexSpreadLabel, reflectSetBindLabel,
  getterMenuLabel, getterApplyLabel, defineApplyArrayOfLabel,
  condLookupVal, condOptLookupVal, nestedCallLookupVal, objExprSubscriptVal, condComputedVal,
  uninitOwnKey, uninitStaticKey, uiTernary, firstArrTernary: uiArrTernary[0],
  uiTopString, uiOptCallLabel, uiReflectApplyLabel,
  role: obj.role, icon: obj.icon, label: obj.label,
}));
"#;
        let (stats, patched) = patch_js_menu_literals(js, &dict);
        assert_eq!(stats.replaced_count, 18, "patched:\n{patched}");
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, ([null, items, "Quit Codex"]).slice(1))"#));
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, (([null, items, "Quit Codex"])).slice(1))"#));
        assert!(patched.contains(r#"Object.hasOwn(...[/,/.test(",") ? items : {}], "Quit Codex")"#));
        assert!(patched.contains(r#"Object.hasOwn(...[/]/.test("]") ? items : {}], "Quit Codex")"#));
        assert!(patched.contains(r#"Object.hasOwn(...[`${1, 2}` ? items : {}], "Quit Codex")"#));
        assert!(patched.contains(r#"Object.hasOwn(...([/,/], [items, "Quit Codex"]))"#));
        assert!(patched.contains(r#"Object.hasOwn.bind(Object, items)("Quit Codex")"#));
        assert!(patched.contains(
            r#"Reflect.set(...[/,/.test(",") ? reflectSetRegexSpreadHost : {}], "Quit Codex", { label: "退出 Codex" })"#
        ));
        assert!(patched.contains(
            r#"Reflect.set.bind(Reflect, reflectSetBindHost, "Quit Codex")({ label: "退出 Codex" })"#
        ));

        let run_node = |code: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", code])
                .output()
                .expect("node executable must be available for Codex JS runtime test");
            assert!(
                out.status.success(),
                "Node runtime execution failed:\nstderr={}\ncode:\n{code}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse JSON output from node")
        };
        let before = run_node(js);
        let after = run_node(&patched);
        for key in [
            "val",
            "optVal",
            "parenOptVal",
            "reflectGetVal",
            "condLookupVal",
            "condOptLookupVal",
            "nestedCallLookupVal",
            "objExprSubscriptVal",
            "condComputedVal",
        ] {
            assert_eq!(before[key], 7);
            assert_eq!(
                after[key], 7,
                "patched {key} changed runtime result! before={before}, after={after}"
            );
        }
        for bool_key in [
            "hasOwnCheck",
            "hasOwnParenCheck",
            "hasOwnCommaParenCheck",
            "hasOwnApplyCheck",
            "hasOwnApplyArrayOfCheck",
            "hasOwnApplyConcatCheck",
            "hasOwnApplySliceCheck",
            "hasOwnApplyParenSliceCheck",
            "hasOwnApplyDoubleParenSliceCheck",
            "hasOwnApplyCommaSliceCheck",
            "hasOwnApplyReverseCheck",
            "hasOwnApplyFromMapCheck",
            "hasOwnApplyArrayLikeCheck",
            "hasOwnSpreadRegexCommaCheck",
            "hasOwnSpreadRegexBracketCheck",
            "hasOwnSpreadTemplateCommaCheck",
            "hasOwnSpreadCommaParenCheck",
            "hasOwnBindSplitCheck",
            "hasOwnBindDeferredCheck",
            "hasOwnBindFullCheck",
            "hasOwnBindApplyCheck",
            "hasOwnBindCallCheck",
            "hasOwnDoubleBindCheck",
            "hasOwnReflectApplyBindCheck",
            "parenInCheck",
            "forHeaderInCheck",
            "hasOwnSpreadArrayOfCheck",
            "hasOwnSpreadArrayLitCheck",
            "hasOwnCallSpreadCheck",
            "hasOwnReflectApplyCheck",
            "hasOwnReflectApplyArrayOfCheck",
            "hasOwnProtoApplyCheck",
            "hasOwnOptCallCheck",
            "hasOwnNestedStringCheck",
            "hasOwnOptNestedStringCheck",
            "hasOwnBracketOptCheck",
            "hasOwnProtoCheck",
            "hasOwnProtoOptCheck",
            "hasOwnMethodCheck",
            "reflectHasCheck",
            "reflectOptNestedCheck",
        ] {
            assert_eq!(before[bool_key], true);
            assert_eq!(
                after[bool_key], true,
                "patched {bool_key} broke runtime property existence check! before={before}, after={after}"
            );
        }
        assert_eq!(after["reflectGetApplyMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectApplyGetMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectGetSpreadMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectSetApplyLabel"], "退出 Codex");
        assert_eq!(after["reflectSetSpreadLabel"], "退出 Codex");
        assert_eq!(after["reflectSetRegexSpreadLabel"], "退出 Codex");
        assert_eq!(after["reflectSetBindLabel"], "退出 Codex");
        assert_eq!(after["getterMenuLabel"], "退出 Codex");
        assert_eq!(after["getterApplyLabel"], "退出 Codex");
        assert_eq!(after["defineApplyArrayOfLabel"], "退出 Codex");
        assert_eq!(after["uninitOwnKey"], "Quit Codex");
        assert_eq!(after["uninitStaticKey"], "Quit Codex");
        assert_eq!(after["uiTernary"], "退出 Codex");
        assert_eq!(after["firstArrTernary"], "退出 Codex");
        assert_eq!(after["uiTopString"], "退出 Codex");
        assert_eq!(after["uiOptCallLabel"], "新建对话");
        assert_eq!(after["uiReflectApplyLabel"], "新建对话");
        assert_eq!(after["role"], "Quit Codex");
        assert_eq!(after["icon"], "New Thread");
        assert_eq!(after["label"], "退出 Codex");
    }
}
