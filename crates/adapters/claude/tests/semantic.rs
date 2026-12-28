use adapter_claude::build_claude_asar_patch_plan;
#[cfg(not(target_os = "macos"))]
use adapter_claude::build_claude_portal_patch_plan;
use asar_core::fixture::AsarFixtureBuilder;
use i18n_pack::{builtin_pack, PackLocale, TargetApp};

fn language(source: &str) -> String {
    let mut app = AsarFixtureBuilder::new();
    app.with_package_version("claude", "92.1.0")
        .add_text("dist/main.js", r#"const menu=[{label:"Quit Claude"}];"#);
    let mut ion = AsarFixtureBuilder::new();
    let path = "assets/v1/renamed-future.js";
    ion.add_text(path, source);
    let plan = build_claude_asar_patch_plan(
        &app.build_bytes().unwrap().0,
        Some(&ion.build_bytes().unwrap().0),
        &builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap(),
    )
    .unwrap();
    plan.secondary_spec
        .unwrap()
        .replacements
        .get(path)
        .map(|p| String::from_utf8(p.read_bytes().unwrap()).unwrap())
        .unwrap_or_else(|| source.to_owned())
}

#[test]
fn language_list_preserves_vendor_locales_and_cannot_be_a_comment_or_string() {
    let decoy = r#"// ["en-US","de-DE","fr-FR","ko-KR","ja-JP","es-419","es-ES","it-IT","hi-IN","pt-BR","id-ID"]
const help='["en-US","de-DE","fr-FR","ko-KR","ja-JP","es-419","es-ES","it-IT","hi-IN","pt-BR","id-ID"]';
"#;
    let source=format!("{decoy}const locales = ['fr-FR', 'pt-BR', 'en-US', 'ja-JP', 'ar-SA', 'es-419', 'sr-Latn-RS'];");
    let changed = language(&source);
    assert!(changed.starts_with(decoy), "protected: {changed}");
    assert!(changed.contains("sr-Latn-RS"));
    assert_eq!(changed.matches("zh-Hans").count(), 1);
    assert_eq!(language(&changed), changed);
    let mixed = r#"const values=["en-US","fr-FR","de-DE",other,"pt-BR","it-IT"];"#;
    assert_eq!(language(mixed), mixed);
    let attributes = r#"const completion={lang:["ar","bn","de","en-GB","en-US","es","fr","hi","zh"],spellcheck:null};"#;
    assert_eq!(language(attributes), attributes);
}

#[test]
fn hong_kong_merge_does_not_erase_private_official_shell_entries() {
    let mut app = AsarFixtureBuilder::new();
    app.add_text("resources/i18n/en-US.json", r#"{"user":"User {name}"}"#)
        .add_text(
            "resources/i18n/zh-Hant.json",
            r#"{"user":"使用者 {name}","only":"網路","metadata":{"value":3}}"#,
        );
    let mut pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    pack.locale = PackLocale::ZhHk;
    let plan = build_claude_asar_patch_plan(&app.build_bytes().unwrap().0, None, &pack).unwrap();
    let body = plan.primary_spec.replacements["resources/i18n/zh-Hant.json"]
        .read_bytes()
        .unwrap();
    let result: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(result["only"], "網路");
    assert_eq!(result["metadata"]["value"], 3);
    let english = plan.primary_spec.replacements["resources/i18n/en-US.json"]
        .read_bytes()
        .unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&english)
        .unwrap()
        .get("only")
        .is_none());
}

#[test]
fn dynamic_secret_messages_require_the_gated_english_object_and_are_idempotent() {
    let mut app = AsarFixtureBuilder::new();
    let entry = ".vite/build/index.chunk-new-hash.js";
    let source = r#"const notes="secret:lc4wm2";const en={"secret:lc4wm2":"Restart Claude","secret:18q04i2":"Link copied. Only people you invite can open it."};function messages(){return {messages:en,gates:[]}}exports.gatedMessagesFor=messages;"#;
    app.add_text("dist/main.js", r#"const menu=[{label:"Quit Claude"}];"#)
        .add_text(entry, source)
        .add_text(
            ".vite/build/unrelated.js",
            r#"const msg={"secret:lc4wm2":"Restart Claude"};"#,
        );
    let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    let bytes = app.build_bytes().unwrap().0;
    let plan = build_claude_asar_patch_plan(&bytes, None, &pack).unwrap();
    let body =
        String::from_utf8(plan.primary_spec.replacements[entry].read_bytes().unwrap()).unwrap();
    assert!(body.contains(&pack.json_catalog["secret:lc4wm2"]));
    assert!(body.contains("CCA_CLAUDE_GATED_V1"));
    assert!(!plan
        .primary_spec
        .replacements
        .contains_key(".vite/build/unrelated.js"));
    let output = asar_core::patch_asar_with_spec(bytes, &plan.primary_spec).unwrap();
    let next = build_claude_asar_patch_plan(&output.bytes, None, &pack).unwrap();
    assert!(!next.primary_spec.replacements.contains_key(entry));
}

#[test]
fn token_formatter_follows_an_import_alias_and_only_touches_token_metrics() {
    let src = r#"import {compact as cfg} from "./shared-renamed.js";function stats(data,intl){return {tokens:intl.formatNumber(data.totalTokens,cfg),views:intl.formatNumber(data.views,cfg),money:intl.formatNumber(data.totalTokens,{style:"currency"})}}"#;
    let next = language(src);
    assert!(next.contains("tokens:ccaClaudeTokenCount(data.totalTokens)"));
    assert!(next.contains("views:intl.formatNumber(data.views,cfg)"));
    assert!(next.contains("money:intl.formatNumber(data.totalTokens,{style:\"currency\"})"));
    assert_eq!(language(&next), next);
}

#[test]
fn optional_subscription_requires_a_real_bridge_and_skips_a_bytecode_shadow() {
    for (source, shadow) in [
        (r#"const ignored="contextBridge";"#, false),
        (r#"contextBridge.exposeInMainWorld("api",{get(){}});"#, true),
    ] {
        let mut app = AsarFixtureBuilder::new();
        let path = ".vite/build/mainView.js";
        app.add_text("dist/main.js", r#"const menu=[{label:"Quit Claude"}]"#)
            .add_text(path, source);
        if shadow {
            app.add_file(".vite/build/mainView.jsc", vec![1, 2]);
        }
        let mut ion = AsarFixtureBuilder::new();
        ion.add_text("index.html", "<body></body>");
        let plan = build_claude_asar_patch_plan(
            &app.build_bytes().unwrap().0,
            Some(&ion.build_bytes().unwrap().0),
            &builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap(),
        )
        .unwrap();
        assert!(!plan.primary_spec.replacements.contains_key(path));
        assert!(plan
            .analysis_degradations
            .iter()
            .any(|reason| reason.contains("subscription")));
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn esm_preload_has_real_imports_and_launcher_precedes_bytecode() {
    let mut app = AsarFixtureBuilder::new();
    app.add_text(".vite/build/launcher.js",r#"require("./index.pre.js");"#)
       .add_file(".vite/build/index.pre.jsc",vec![1])
       .add_text(".vite/build/mainView.mjs",r#"import { contextBridge } from "electron";contextBridge.exposeInMainWorld("api",{});"#);
    let config = serde_json::from_value(
        serde_json::json!({"brandName":"Fixture","websiteUrl":null,"allowModeRelaunch":true}),
    )
    .unwrap();
    let plan = build_claude_portal_patch_plan(&app.build_bytes().unwrap().0, &config).unwrap();
    let preload = String::from_utf8(
        plan.spec.replacements[".vite/build/mainView.mjs"]
            .read_bytes()
            .unwrap(),
    )
    .unwrap();
    assert!(preload.contains("import * as __ccaClaudeElectron"));
    assert!(!preload.contains("require(\"electron\")"));
    assert_eq!(plan.report.main_view_preload, ".vite/build/mainView.mjs");
}

#[test]
fn unrelated_bytecode_does_not_disable_an_optional_feature() {
    let mut app = AsarFixtureBuilder::new();
    app.add_text("dist/main.js", r#"const menu=[{label:"Quit Claude"}]"#)
        .add_text(
            ".vite/build/mainView.mjs",
            r#"import {contextBridge as api} from "electron";api.exposeInMainWorld("name",{});"#,
        );
    let mut ion = AsarFixtureBuilder::new();
    ion.add_text(
        "assets/billing.js",
        r#"import {currency} from "./money.js";const total=api.formatNumber(price,currency);"#,
    )
    .add_file("assets/billing.jsc", vec![1]);
    let plan = build_claude_asar_patch_plan(
        &app.build_bytes().unwrap().0,
        Some(&ion.build_bytes().unwrap().0),
        &builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap(),
    )
    .unwrap();
    assert!(
        !plan
            .analysis_degradations
            .iter()
            .any(|reason| reason.contains("bytecode")),
        "{:?}",
        plan.analysis_degradations
    );
    let html = String::from_utf8(
        plan.primary_spec.replacements[".vite/build/mainView.mjs"]
            .read_bytes()
            .unwrap(),
    )
    .unwrap();
    assert!(html.contains("CCA_CLAUDE_SUBSCRIPTION_V1"));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn esm_aliased_electron_bridge_supports_reinstall_and_strip() {
    let mut app = AsarFixtureBuilder::new();
    let view = ".vite/build/mainView.mjs";
    let source =
        r#"import {contextBridge as api} from "electron";api.exposeInMainWorld("name",{});"#;
    app.add_text(".vite/build/launcher.js", r#"require("./index.pre.js");"#)
        .add_text(view, source);
    let config = serde_json::from_value(
        serde_json::json!({"brandName":"Fixture","websiteUrl":null,"allowModeRelaunch":true}),
    )
    .unwrap();
    let stock = app.build_bytes().unwrap().0;
    let plan = build_claude_portal_patch_plan(&stock, &config).unwrap();
    let installed = asar_core::patch_asar_with_spec(stock, &plan.spec).unwrap();
    let second = build_claude_portal_patch_plan(&installed.bytes, &config).unwrap();
    assert!(second.already_up_to_date && second.spec.is_empty());
    let installed = String::from_utf8(plan.spec.replacements[view].read_bytes().unwrap()).unwrap();
    assert_eq!(
        adapter_claude::strip_claude_portal_from_preload(&installed).unwrap(),
        source
    );
}

#[test]
fn agy_review_merged_chunks_keep_prior_edits_and_count_all_gated_candidates() {
    let entry = ".vite/build/index.chunk-combined.js";
    let second = ".vite/build/index.chunk-other.js";
    let gated = r#"const d={"secret:lc4wm2":"Restart Claude"};function messages(){return {messages:d,gates:[]}}exports.gatedMessagesFor=messages;"#;
    let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    for duplicate in [false, true] {
        let mut app = AsarFixtureBuilder::new();
        app.add_text(
            entry,
            format!(r#"const m=[{{label:"Quit Claude"}}];{gated}"#),
        );
        if duplicate {
            app.add_text(second, gated);
        }
        let plan =
            build_claude_asar_patch_plan(&app.build_bytes().unwrap().0, None, &pack).unwrap();
        let js =
            String::from_utf8(plan.primary_spec.replacements[entry].read_bytes().unwrap()).unwrap();
        assert!(!js.contains("Quit Claude"));
        assert_eq!(
            plan.patched_primary_entries
                .iter()
                .filter(|p| p.as_str() == entry)
                .count(),
            1
        );
        if duplicate {
            assert!(!plan.primary_spec.replacements.contains_key(second));
            assert!(plan
                .analysis_degradations
                .iter()
                .any(|d| d.ends_with(":ambiguous")));
            assert!(js.contains("Restart Claude"));
        } else {
            assert!(js.contains(&pack.json_catalog["secret:lc4wm2"]));
            assert_eq!(js.matches("CCA_CLAUDE_GATED_V1").count(), 1);
        }
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn agy_review_esm_launcher_cannot_gain_an_unbound_require() {
    let mut app = AsarFixtureBuilder::new();
    app.add_text("package.json", r#"{"type":"module"}"#)
        .add_text(".vite/build/launcher.js", r#"require("./index.pre.js");"#)
        .add_text(
            ".vite/build/mainView.mjs",
            r#"import {contextBridge} from "electron";contextBridge.exposeInMainWorld("api",{});"#,
        );
    let config =
        serde_json::from_value(serde_json::json!({"brandName":"Fixture","allowModeRelaunch":true}))
            .unwrap();
    assert!(build_claude_portal_patch_plan(&app.build_bytes().unwrap().0, &config).is_err());
}
