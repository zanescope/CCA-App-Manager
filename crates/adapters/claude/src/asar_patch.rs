//! Claude Desktop (3P API mode) dual-ASAR (`app.asar` + optional `ion-dist.asar`)
//! localization planner delegating structural JS string-literal protection to the shared
//! `i18n_pack::js_patch` token-stream engine.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use asar_core::{parse_asar_bytes, AsarPatchSpec};
pub use i18n_pack::js_patch::JsLiteralPatchStats;
use i18n_pack::js_patch::{patch_js_menu_literals_with_options, JsPatchOptions};
use i18n_pack::{lint_pack, LocalizationPack, TargetApp};

use crate::{should_skip_js_replacement, ClaudeError, Result, STRUCTURAL_JS_LITERALS};

#[derive(Debug, Clone)]
pub struct ClaudeDualAsarPatchPlan {
    pub primary_spec: AsarPatchSpec,
    pub secondary_spec: Option<AsarPatchSpec>,
    pub primary_stats: JsLiteralPatchStats,
    pub secondary_stats: Option<JsLiteralPatchStats>,
    pub total_stats: JsLiteralPatchStats,
    pub patched_primary_entries: Vec<String>,
    pub patched_secondary_entries: Vec<String>,
    pub pack_version: String,
    pub pack_sha256: String,
}

/// Lexically and structurally scan Claude Desktop JS bundles and replace only safe UI string
/// literals present in `dictionary`, delegating to the shared `i18n_pack::js_patch` engine.
pub fn patch_claude_js_literals(
    source: &str,
    dictionary: &BTreeMap<String, String>,
) -> (JsLiteralPatchStats, String) {
    let skip_fn = |decoded: &str, preceding_ctx: &str| {
        STRUCTURAL_JS_LITERALS.contains(&decoded.trim())
            || should_skip_js_replacement(decoded, preceding_ctx)
    };
    patch_js_menu_literals_with_options(
        source,
        dictionary,
        &JsPatchOptions {
            extra_structural_props: &["aria-keyshortcuts"],
            extra_skip_literal: Some(&skip_fn),
        },
    )
}

fn is_patchable_js_entry(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    if lower.starts_with("node_modules/") || lower.contains("/node_modules/") {
        return false;
    }
    lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs")
}

fn plan_single_asar(
    asar_bytes: &[u8],
    dictionary: &BTreeMap<String, String>,
) -> Result<(AsarPatchSpec, JsLiteralPatchStats, Vec<String>)> {
    let parsed = parse_asar_bytes(asar_bytes.to_vec())?;
    let entries = parsed.list_entries()?;

    let mut spec = AsarPatchSpec::new();
    let mut stats = JsLiteralPatchStats::default();
    let mut patched_entries = Vec::new();

    for entry in entries {
        if entry.unpacked || entry.is_symlink || !is_patchable_js_entry(&entry.relative_path) {
            continue;
        }
        let Ok(raw) = parsed.read_entry_utf8(&entry.relative_path) else {
            continue;
        };
        let (file_stats, updated) = patch_claude_js_literals(&raw, dictionary);
        stats.add_assign(&file_stats);
        if updated != raw {
            patched_entries.push(entry.relative_path.clone());
            spec.replace(entry.relative_path, updated.into_bytes());
        }
    }

    Ok((spec, stats, patched_entries))
}

/// Build a dual-ASAR patch plan for Claude Desktop (`app.asar` + optional `ion-dist.asar`):
/// - Verifies `pack.app == TargetApp::Claude` and `i18n_pack::lint_pack(pack)`
/// - Lexically replaces only non-structural JS UI strings (`static_js == true`)
/// - Aborts with `ClaudeError::NoPatchTargetsFound` if neither package contains matching strings
pub fn build_claude_asar_patch_plan(
    primary_asar_bytes: &[u8],
    secondary_asar_bytes: Option<&[u8]>,
    pack: &LocalizationPack,
) -> Result<ClaudeDualAsarPatchPlan> {
    if pack.app != TargetApp::Claude {
        return Err(ClaudeError::InvalidPack(format!(
            "词库目标应用不匹配：期望 claude，实际 {}",
            pack.app.as_str()
        )));
    }
    let lint = lint_pack(pack);
    if !lint.ok {
        let detail = lint
            .issues
            .first()
            .map(|i| i.message.clone())
            .unwrap_or_default();
        return Err(ClaudeError::InvalidPack(format!(
            "Claude 词库质检未通过（{} 项错误）: {detail}",
            lint.error_count
        )));
    }

    let mut dictionary = BTreeMap::new();
    for entry in &pack.entries {
        if entry.static_js {
            dictionary.insert(entry.source.clone(), entry.target.clone());
        }
    }

    let (primary_spec, primary_stats, patched_primary_entries) =
        plan_single_asar(primary_asar_bytes, &dictionary)?;

    let mut total_stats = primary_stats.clone();
    let (secondary_spec, secondary_stats, patched_secondary_entries) =
        if let Some(sec_bytes) = secondary_asar_bytes {
            let (sec_spec, sec_stats, sec_entries) = plan_single_asar(sec_bytes, &dictionary)?;
            total_stats.add_assign(&sec_stats);
            (Some(sec_spec), Some(sec_stats), sec_entries)
        } else {
            (None, None, Vec::new())
        };

    if total_stats.replaced_count == 0 && total_stats.already_localized_count == 0 {
        return Err(ClaudeError::NoPatchTargetsFound);
    }

    let pack_sha256 = pack
        .fingerprint_sha256()
        .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?;

    Ok(ClaudeDualAsarPatchPlan {
        primary_spec,
        secondary_spec,
        primary_stats,
        secondary_stats,
        total_stats,
        patched_primary_entries,
        patched_secondary_entries,
        pack_version: pack.pack_version.clone(),
        pack_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::fixture::AsarFixtureBuilder;
    use i18n_pack::{builtin_pack, PackLocale};

    #[test]
    fn claude_js_scanner_protects_icons_roles_keys_comparisons_and_translates_ui_labels() {
        let mut dict = BTreeMap::new();
        dict.insert("New Conversation".into(), "新建对话".into());
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("Copy".into(), "复制".into()); // protected structural literal
        dict.insert("tokens".into(), "令牌".into()); // pure lowercase identifier

        let src = r#"
// New Conversation comment
/* Quit Claude block comment */
import x from "New Conversation";
const m = require("Quit Claude");
const re = /"New Conversation"/g;
if (a === "Quit Claude" || "New Conversation" !== b) { log("tokens"); }
const ui = [
  { icon: "New Conversation", primaryIcon: "Quit Claude", role: "Quit Claude", label: "New Conversation" },
  { type: "Quit Claude", glyph: "New Conversation", title: cond ? "New Conversation" : "Quit Claude" },
  { "New Conversation": "Copy", caption: "Quit Claude" },
];
const jsx = <Btn icon="New Conversation" title="New Conversation" />;
"#;

        let (stats, patched) = patch_claude_js_literals(src, &dict);
        // Expected genuine replacements:
        // 1. label: "New Conversation"
        // 2. cond ? "New Conversation"
        // 3. : "Quit Claude"
        // 4. caption: "Quit Claude"
        // 5. title="New Conversation"
        assert_eq!(stats.replaced_count, 5, "patched:\n{patched}");
        assert!(stats.skipped_trap_count >= 11, "stats: {stats:?}");
        assert!(patched.contains(r#"icon: "New Conversation""#));
        assert!(patched.contains(r#"primaryIcon: "Quit Claude""#));
        assert!(patched.contains(r#"role: "Quit Claude""#));
        assert!(patched.contains(r#"label: "新建对话""#));
        assert!(patched.contains(r#"title: cond ? "新建对话" : "退出 Claude""#));
        assert!(patched.contains(r#"{ "New Conversation": "Copy", caption: "退出 Claude" }"#));
        assert!(patched.contains(r#"<Btn icon="New Conversation" title="新建对话" />"#));
        assert!(patched.contains(r#"log("tokens")"#));
    }

    #[test]
    fn claude_js_scanner_preserves_computed_subscript_and_quoted_structural_keys_at_runtime() {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("New Conversation".into(), "新建对话".into());

        let js = r#"
const items = { "Quit Claude": 7 };
const val = items["Quit Claude"];
const optVal = items?.["Quit Claude"];
const parenOptVal = items?.[("Quit Claude")];
const nestedParenVal = items?.[(("Quit Claude"))];
const mapFn = () => items;
const val2 = mapFn()["Quit Claude"];
const optVal2 = mapFn()?.["Quit Claude"];
const computedDef = { ["Quit Claude"]: 7 };
const parenComputedDef = { [("Quit Claude")]: 7 };
const computedLookup = computedDef["Quit Claude"];
const parenComputedLookup = parenComputedDef[("Quit Claude")];
const { ["Quit Claude"]: destructured } = items;
class MenuActions {
  ["Quit Claude"]() { return 7; }
}
class MenuFields {
  ["Quit Claude"] = 7;
}
class UninitField {
  ["Quit Claude"];
  static [("Quit Claude")];
}
class UninitAsiField {
  ["Quit Claude"]
  other = 1
}
const methodVal = new MenuActions()["Quit Claude"]();
const fieldVal = new MenuFields()["Quit Claude"];
const uninitOwnKey = Object.keys(new UninitField())[0];
const uninitStaticKey = Object.keys(UninitField)[0];
const uninitAsiKey = Object.keys(new UninitAsiField())[0];
const uninitInCheck = "Quit Claude" in new UninitField();
const parenInCheck = ("Quit Claude") in items;
let forHeaderInCheck = false;
for (let k = 0; k < 1 && "Quit Claude" in items; k++) { forHeaderInCheck = true; }
const hasOwnCheck = Object.hasOwn(items, "Quit Claude");
const hasOwnParenCheck = (Object.hasOwn)(items, "Quit Claude");
const hasOwnCommaParenCheck = (0, Object.hasOwn)(items, "Quit Claude");
const hasOwnApplyCheck = Object.hasOwn.apply(Object, [items, "Quit Claude"]);
const hasOwnApplyArrayOfCheck = Object.hasOwn.apply(Object, Array.of(items, "Quit Claude"));
const hasOwnApplyConcatCheck = Object.hasOwn.apply(Object, [items].concat("Quit Claude"));
const hasOwnApplySliceCheck = Object.hasOwn.apply(Object, [null, items, "Quit Claude"].slice(1));
const hasOwnApplyParenSliceCheck = Object.hasOwn.apply(Object, ([null, items, "Quit Claude"]).slice(1));
const hasOwnApplyDoubleParenSliceCheck = Object.hasOwn.apply(Object, (([null, items, "Quit Claude"])).slice(1));
const hasOwnApplyCommaSliceCheck = Object.hasOwn.apply(Object, (0, [null, items, "Quit Claude"]).slice(1));
const hasOwnApplyReverseCheck = Object.hasOwn.apply(Object, ["Quit Claude", items].reverse());
const hasOwnApplyFromMapCheck = Object.hasOwn.apply(Object, Array.from([items, null], (v, i) => (i ? "Quit Claude" : v)));
const hasOwnApplyArrayLikeCheck = Object.hasOwn.apply(Object, { 0: items, 1: "Quit Claude", length: 2 });
const hasOwnSpreadRegexCommaCheck = Object.hasOwn(...[/,/.test(",") ? items : {}], "Quit Claude");
const hasOwnSpreadRegexBracketCheck = Object.hasOwn(...[/]/.test("]") ? items : {}], "Quit Claude");
const hasOwnSpreadTemplateCommaCheck = Object.hasOwn(...[`${1, 2}` ? items : {}], "Quit Claude");
const hasOwnSpreadCommaParenCheck = Object.hasOwn(...([/,/], [items, "Quit Claude"]));
const hasOwnBindSplitCheck = Object.hasOwn.bind(Object, items)("Quit Claude");
const hasOwnBindDeferredCheck = Object.hasOwn.bind(Object)(items, "Quit Claude");
const hasOwnBindFullCheck = Object.hasOwn.bind(Object, items, "Quit Claude")();
const hasOwnBindApplyCheck = Object.hasOwn.bind(Object, items).apply(null, ["Quit Claude"]);
const hasOwnBindCallCheck = Object.hasOwn.bind(Object, items).call(null, "Quit Claude");
const hasOwnDoubleBindCheck = Object.hasOwn.bind(Object).bind(null, items)("Quit Claude");
const hasOwnReflectApplyBindCheck = Reflect.apply(Object.hasOwn.bind(Object, items), null, ["Quit Claude"]);
const hasOwnSpreadArrayOfCheck = Object.hasOwn(...Array.of(items, "Quit Claude"));
const hasOwnSpreadArrayLitCheck = Object.hasOwn(...[items, "Quit Claude"]);
const hasOwnCallSpreadCheck = Object.hasOwn.call(Object, ...Array.of(items, "Quit Claude"));
const hasOwnReflectApplyCheck = Reflect.apply(Object.hasOwn, Object, [items, "Quit Claude"]);
const hasOwnReflectApplyArrayOfCheck = Reflect.apply(Object.hasOwn, Object, Array.of(items, "Quit Claude"));
const hasOwnProtoApplyCheck = Object.prototype.hasOwnProperty.apply(items, ["Quit Claude"]);
const hasOwnOptCallCheck = Object.hasOwn?.(items, "Quit Claude");
const hasOwnNestedStringCheck = Object.hasOwn(items, String("Quit Claude"));
const hasOwnOptNestedStringCheck = Object.hasOwn?.(items, String("Quit Claude"));
const hasOwnBracketOptCheck = Object["hasOwn"]?.(items, String("Quit Claude"));
const hasOwnProtoCheck = Object.prototype.hasOwnProperty.call(items, "Quit Claude");
const hasOwnProtoOptCheck = Object.prototype.hasOwnProperty?.call?.(items, String("Quit Claude"));
const hasOwnMethodCheck = items.hasOwnProperty("Quit Claude");
const reflectHasCheck = Reflect.has(items, "Quit Claude");
const reflectOptNestedCheck = Reflect.has?.(items, String("Quit Claude"));
const reflectGetVal = Reflect.get(items, "Quit Claude");
const reflectGetApplyMenuLabel = Reflect.get.apply(Reflect, [{ label: "Quit Claude" }, "label"]);
const reflectApplyGetMenuLabel = Reflect.apply(Reflect.get, Reflect, [{ label: "Quit Claude" }, "label"]);
const reflectGetSpreadMenuLabel = Reflect.get(...[{ label: "Quit Claude" }, "label"]);
const reflectSetApplyHost = {};
Reflect.set.apply(Reflect, Array.of(reflectSetApplyHost, ({ label: "Quit Claude" }).label, { label: "Quit Claude" }));
const reflectSetApplyLabel = reflectSetApplyHost["Quit Claude"].label;
const reflectSetSpreadHost = {};
Reflect.set(...[reflectSetSpreadHost, ({ label: "Quit Claude" }).label], { label: "Quit Claude" });
const reflectSetSpreadLabel = reflectSetSpreadHost["Quit Claude"].label;
const reflectSetRegexSpreadHost = {};
Reflect.set(...[/,/.test(",") ? reflectSetRegexSpreadHost : {}], "Quit Claude", { label: "Quit Claude" });
const reflectSetRegexSpreadLabel = reflectSetRegexSpreadHost["Quit Claude"].label;
const reflectSetBindHost = {};
Reflect.set.bind(Reflect, reflectSetBindHost, "Quit Claude")({ label: "Quit Claude" });
const reflectSetBindLabel = reflectSetBindHost["Quit Claude"].label;
const getterMenuHost = {};
Object.defineProperty(getterMenuHost, "Quit Claude", {
  enumerable: true,
  get() { return { label: "Quit Claude" }; },
});
const getterMenuLabel = getterMenuHost["Quit Claude"].label;
const getterApplyHost = {};
Object.defineProperty.apply(Object, [
  getterApplyHost,
  "Quit Claude",
  {
    enumerable: true,
    get() { return { label: "Quit Claude" }; },
  },
]);
const getterApplyMenuLabel = getterApplyHost["Quit Claude"].label;
const defineApplyArrayOfHost = {};
Object.defineProperty.apply(
  Object,
  Array.of(defineApplyArrayOfHost, ({ label: "Quit Claude" }).label, {
    enumerable: true,
    get() { return { label: "Quit Claude" }; },
  }),
);
const defineApplyArrayOfLabel = defineApplyArrayOfHost["Quit Claude"].label;
const flag = true;
const condLookupVal = items[flag ? "Quit Claude" : "Other"];
const condOptLookupVal = items?.[flag ? ("Quit Claude") : "Other"];
const nestedCallLookupVal = items[String("Quit Claude")];
const objLiteralSubscriptVal = items[({ label: "Quit Claude" }).label];
const condComputedDef = { [flag ? "Quit Claude" : "Other"]: 7 };
const condComputedVal = condComputedDef["Quit Claude"];
const uiTernary = flag ? "Quit Claude" : "New Conversation";
const uiArrTernary = [flag ? "Quit Claude" : "New Conversation"];
const uiTopString = String("Quit Claude");
const renderLabel = (s) => s;
const uiOptCallLabel = renderLabel?.("New Conversation");
const uiReflectApplyLabel = Reflect.apply(renderLabel, null, ["New Conversation"]);
const obj = { "role": "Quit Claude", "icon": "New Conversation", "label": "Quit Claude" };
obj["icon"] = "New Conversation";
const list = ["Quit Claude"];
console.log(JSON.stringify({
  val, optVal, parenOptVal, nestedParenVal, val2, optVal2,
  computedLookup, parenComputedLookup, destructured, methodVal, fieldVal,
  uninitOwnKey, uninitStaticKey, uninitAsiKey, uninitInCheck, parenInCheck, forHeaderInCheck,
  hasOwnCheck, hasOwnParenCheck, hasOwnCommaParenCheck, hasOwnApplyCheck,
  hasOwnApplyArrayOfCheck, hasOwnApplyConcatCheck, hasOwnApplySliceCheck,
  hasOwnApplyParenSliceCheck, hasOwnApplyDoubleParenSliceCheck, hasOwnApplyCommaSliceCheck,
  hasOwnApplyReverseCheck, hasOwnApplyFromMapCheck, hasOwnApplyArrayLikeCheck,
  hasOwnSpreadRegexCommaCheck, hasOwnSpreadRegexBracketCheck, hasOwnSpreadTemplateCommaCheck,
  hasOwnSpreadCommaParenCheck, hasOwnBindSplitCheck, hasOwnBindDeferredCheck, hasOwnBindFullCheck,
  hasOwnBindApplyCheck, hasOwnBindCallCheck, hasOwnDoubleBindCheck, hasOwnReflectApplyBindCheck,
  hasOwnSpreadArrayOfCheck, hasOwnSpreadArrayLitCheck, hasOwnCallSpreadCheck,
  hasOwnReflectApplyCheck, hasOwnReflectApplyArrayOfCheck, hasOwnProtoApplyCheck,
  hasOwnOptCallCheck, hasOwnNestedStringCheck, hasOwnOptNestedStringCheck,
  hasOwnBracketOptCheck, hasOwnProtoCheck, hasOwnProtoOptCheck, hasOwnMethodCheck,
  reflectHasCheck, reflectOptNestedCheck, reflectGetVal,
  reflectGetApplyMenuLabel, reflectApplyGetMenuLabel, reflectGetSpreadMenuLabel,
  reflectSetApplyLabel, reflectSetSpreadLabel, reflectSetRegexSpreadLabel, reflectSetBindLabel,
  getterMenuLabel, getterApplyMenuLabel, defineApplyArrayOfLabel,
  condLookupVal, condOptLookupVal, nestedCallLookupVal,
  objLiteralSubscriptVal, condComputedVal,
  uiTernary, firstArrTernary: uiArrTernary[0], uiTopString, uiOptCallLabel, uiReflectApplyLabel,
  role: obj.role, icon: obj.icon, label: obj.label, firstList: list[0],
}));
"#;
        let (stats, patched) = patch_claude_js_literals(js, &dict);
        assert_eq!(stats.replaced_count, 19, "patched:\n{patched}");
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, ([null, items, "Quit Claude"]).slice(1))"#));
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, (([null, items, "Quit Claude"])).slice(1))"#));
        assert!(
            patched.contains(r#"Object.hasOwn(...[/,/.test(",") ? items : {}], "Quit Claude")"#)
        );
        assert!(
            patched.contains(r#"Object.hasOwn(...[/]/.test("]") ? items : {}], "Quit Claude")"#)
        );
        assert!(patched.contains(r#"Object.hasOwn(...[`${1, 2}` ? items : {}], "Quit Claude")"#));
        assert!(patched.contains(r#"Object.hasOwn(...([/,/], [items, "Quit Claude"]))"#));
        assert!(patched.contains(r#"Object.hasOwn.bind(Object, items)("Quit Claude")"#));
        assert!(patched.contains(
            r#"Reflect.set(...[/,/.test(",") ? reflectSetRegexSpreadHost : {}], "Quit Claude", { label: "退出 Claude" })"#
        ));
        assert!(patched.contains(
            r#"Reflect.set.bind(Reflect, reflectSetBindHost, "Quit Claude")({ label: "退出 Claude" })"#
        ));

        let run_node = |code: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", code])
                .output()
                .expect("node executable must be available for Claude JS runtime test");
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
            "nestedParenVal",
            "val2",
            "optVal2",
            "computedLookup",
            "parenComputedLookup",
            "destructured",
            "methodVal",
            "fieldVal",
            "reflectGetVal",
            "condLookupVal",
            "condOptLookupVal",
            "nestedCallLookupVal",
            "objLiteralSubscriptVal",
            "condComputedVal",
        ] {
            assert_eq!(before[key], 7, "unpatched {key} should be 7");
            assert_eq!(
                after[key], 7,
                "patched {key} changed runtime result! before={before}, after={after}"
            );
        }
        for prop_key in ["uninitOwnKey", "uninitStaticKey", "uninitAsiKey"] {
            assert_eq!(before[prop_key], "Quit Claude");
            assert_eq!(
                after[prop_key], "Quit Claude",
                "patched {prop_key} broke uninitialized computed class field! before={before}, after={after}"
            );
        }
        for bool_key in [
            "uninitInCheck",
            "parenInCheck",
            "forHeaderInCheck",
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
        assert_eq!(after["reflectGetApplyMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectApplyGetMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectGetSpreadMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectSetApplyLabel"], "退出 Claude");
        assert_eq!(after["reflectSetSpreadLabel"], "退出 Claude");
        assert_eq!(after["reflectSetRegexSpreadLabel"], "退出 Claude");
        assert_eq!(after["reflectSetBindLabel"], "退出 Claude");
        assert_eq!(after["getterMenuLabel"], "退出 Claude");
        assert_eq!(after["getterApplyMenuLabel"], "退出 Claude");
        assert_eq!(after["defineApplyArrayOfLabel"], "退出 Claude");
        assert_eq!(after["uiTernary"], "退出 Claude");
        assert_eq!(after["firstArrTernary"], "退出 Claude");
        assert_eq!(after["uiTopString"], "退出 Claude");
        assert_eq!(after["uiOptCallLabel"], "新建对话");
        assert_eq!(after["uiReflectApplyLabel"], "新建对话");
        assert_eq!(after["role"], "Quit Claude");
        assert_eq!(after["icon"], "New Conversation");
        assert_eq!(after["label"], "退出 Claude");
        assert_eq!(after["firstList"], "退出 Claude");
    }

    #[test]
    fn dual_asar_plan_covers_both_app_and_ion_dist_and_is_idempotent() {
        let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();

        let mut primary = AsarFixtureBuilder::new();
        primary
            .with_package_version("claude", "1.0.10")
            .add_text(
                "dist/main.js",
                r#"const m = [{ label: "Quit Claude" }, { label: "Check for Updates..." }];"#,
            )
            .add_text(
                "node_modules/pkg/index.js",
                r#"export const s = "Quit Claude";"#,
            );
        let (primary_bytes, _) = primary.build_bytes().unwrap();

        let mut secondary = AsarFixtureBuilder::new();
        secondary.add_text(
            "assets/index.js",
            r#"const ui = { title: "New Conversation", hint: "Extended thinking", icon: "New Conversation" };"#,
        );
        let (secondary_bytes, _) = secondary.build_bytes().unwrap();

        let plan =
            build_claude_asar_patch_plan(&primary_bytes, Some(&secondary_bytes), &pack).unwrap();
        assert_eq!(plan.primary_stats.replaced_count, 2);
        assert_eq!(plan.secondary_stats.as_ref().unwrap().replaced_count, 2);
        assert_eq!(plan.secondary_stats.as_ref().unwrap().skipped_trap_count, 1);
        assert_eq!(plan.total_stats.replaced_count, 4);
        assert_eq!(plan.patched_primary_entries, vec!["dist/main.js"]);
        assert_eq!(plan.patched_secondary_entries, vec!["assets/index.js"]);

        // Applying specs and re-planning must report zero new changes (idempotent!).
        let patched_primary =
            asar_core::patch_asar_with_spec(primary_bytes, &plan.primary_spec).unwrap();
        let patched_secondary =
            asar_core::patch_asar_with_spec(secondary_bytes, plan.secondary_spec.as_ref().unwrap())
                .unwrap();
        let second_plan = build_claude_asar_patch_plan(
            &patched_primary.bytes,
            Some(&patched_secondary.bytes),
            &pack,
        )
        .unwrap();
        assert!(second_plan.primary_spec.is_empty());
        assert!(second_plan.secondary_spec.as_ref().unwrap().is_empty());
        assert_eq!(second_plan.total_stats.replaced_count, 0);
        assert_eq!(second_plan.total_stats.already_localized_count, 4);
    }
}
