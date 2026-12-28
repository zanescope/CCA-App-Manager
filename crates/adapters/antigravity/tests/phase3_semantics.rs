use adapter_antigravity::{
    build_antigravity_asar_patch_plan, build_antigravity_portal_patch_plan,
    find_primary_preload_entry, plan_antigravity_portal_strip_file,
    portal_patch::{inspect_antigravity_portal_in_archive, probe_plugin_for_config},
    AntigravityPortalConfig, BrandTitleMode, CCA_I18N_BEGIN,
};
use asar_core::{
    fixture::AsarFixtureBuilder, memory_replacement, parse_asar_bytes, patch_asar_with_spec,
};
use i18n_pack::{builtin_pack, PackLocale, TargetApp};

const START: &str = r#"
const service = require("./languageServer");
const { BrowserWindow, WebContentsView } = require("electron");
const path = require("path");
(0, updater_1.initAutoUpdater)(HEADLESS, settingsService);
hasStartedMainApplication = true;
"#;

const LS: &str = r#"
async function startLanguageServer(port,csrf,options={}) {
    const env = {...process.env,...loginShellEnv};
}
async function startAndMonitorLanguageServer(port,csrf,options={}) {
    return startLanguageServer(port,csrf,options);
}
async function killLanguageServer() {}
"#;

const MAIN: &str =
    "new BrowserWindow({webPreferences:{preload:path.join(__dirname,'preload.js')}});";
const UI: &str = "const electron_1=require('electron');electron_1.contextBridge.exposeInMainWorld('electronNative',{});";

fn config() -> AntigravityPortalConfig {
    serde_json::from_value(serde_json::json!({
        "brandName":"CCA-App-Manager", "routeStatePath":"/fixture/route.json", "allowRouteSwitch":true
    })).unwrap()
}

#[path = "../../../workbench/tests/support/antigravity_fixture.rs"]
mod workbench_fixture;

#[test]
fn installed_portal_does_not_pollute_the_legacy_main_window_proof() {
    let bytes = workbench_fixture::antigravity_asar("2.43.1");
    let install = build_antigravity_portal_patch_plan(&bytes, &config()).unwrap();
    let installed = patch_asar_with_spec(bytes, &install.spec).unwrap();
    let view = parse_asar_bytes(installed.bytes.clone()).unwrap();
    assert_eq!(
        inspect_antigravity_portal_in_archive(&view).unwrap(),
        (true, false)
    );
    assert_eq!(
        find_primary_preload_entry(&installed.bytes).unwrap().0,
        "dist/preload.js"
    );
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("app.asar");
    std::fs::write(&path, &installed.bytes).unwrap();
    let probe = probe_plugin_for_config(&path, &config()).unwrap();
    assert!(probe.installed && !probe.outdated);
    let main = view.read_entry_utf8("dist/main.js").unwrap();
    let mut conflict = asar_core::AsarPatchSpec::for_archive(&view);
    conflict.replace_output("dist/main.js",format!("{main}\nnew electron.BrowserWindow({{webPreferences:{{preload: path.join(__dirname,'two.js')}}}});").into_bytes(),&memory_replacement).unwrap();
    let altered = patch_asar_with_spec(installed.bytes, &conflict).unwrap();
    assert!(find_primary_preload_entry(&altered.bytes).is_err());
}

#[test]
fn verified_desktop_archives_have_stable_primary_preload_anchors() {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/pre-phase3-checksums.json")).unwrap();
    let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    for (digest, row) in golden.as_object().unwrap() {
        assert!(
            pack.preload_anchors
                .iter()
                .any(|anchor| anchor.asar_sha256 == *digest
                    && anchor.client_version == row["version"]
                    && anchor.preload_entry_path == "dist/preload.js"),
            "expected anchor for {} ({digest})",
            row["version"]
        );
    }
    let builds: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/desktop-archives.json")).unwrap();
    for platform in ["linux-x64", "macos-x64", "macos-arm64", "windows-x64"] {
        let rows = builds[platform].as_array().unwrap();
        assert_eq!(rows.len(), 5);
        let mut versions = std::collections::HashSet::new();
        for row in rows {
            assert!(versions.insert(row["version"].as_str().unwrap()));
            assert!(
                pack.preload_anchors
                    .iter()
                    .any(|anchor| anchor.asar_sha256 == row["asarSha256"]
                        && anchor.client_version == row["version"]
                        && anchor.preload_entry_path == row["preloadEntryPath"]),
                "expected {platform} primary preload for {}",
                row["version"]
            );
        }
    }
}

fn shell(window: &str, path: &str, preload: &str, language: &str) -> AsarFixtureBuilder {
    let mut f = AsarFixtureBuilder::new();
    f.add_text(
        "package.json",
        r#"{"name":"antigravity","version":"99.901.3","main":"dist/main.js"}"#,
    )
    .add_text("dist/main.js", format!("{START}{window}"))
    .add_text("dist/mcpAppViews.js", "// host")
    .add_text("dist/desktopHost/main.js", "// desktop")
    .add_text("dist/languageServer.js", language)
    .add_text(path, preload);
    f
}

fn localize(bytes: &[u8]) -> adapter_antigravity::AntigravityAsarPatchPlan {
    let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    build_antigravity_asar_patch_plan(bytes, &pack, BrandTitleMode::English).unwrap()
}

#[test]
fn independent_native_menu_files_require_typed_display_fields_and_complete_ast() {
    let language = r#"
const item={label:"New Window", title:"Connection info", role:"New Window", id:"New Window"};
const risky={label: external("New Window"), ["title"]:"Connection info", get message(){return "New Window";}};
const d={buttons:["New Window", "Connection info"]};
"#;
    let (bytes, _) = shell(MAIN, "dist/preload.js", UI, LS)
        .add_text("dist/menu.js", language)
        .add_text("dist/updater.js", "let value={title:'New Window'};")
        .add_text("dist/updater.jsc", "opaque")
        .add_text("dist/cablev2.js", "function invalid( { label:'New Window';")
        .add_text("dist/unrelated.js", "let v={label:'New Window'};")
        .build_bytes()
        .unwrap();
    let plan = localize(&bytes);
    let emitted = serde_json::to_value(&plan).unwrap();
    let menu =
        String::from_utf8(plan.spec.replacements["dist/menu.js"].read_bytes().unwrap()).unwrap();
    assert!(menu.contains("label:\"新建窗口\""));
    assert!(menu.contains("buttons:[\"新建窗口\", \"连接信息\"]"));
    assert!(menu.contains("role:\"New Window\", id:\"New Window\""));
    assert!(menu.contains("label: external(\"New Window\"), [\"title\"]:\"Connection info\""));
    assert!(menu.contains("get message(){return \"New Window\";}"));
    for name in ["dist/updater.js", "dist/cablev2.js", "dist/unrelated.js"] {
        assert!(!plan.spec.replacements.contains_key(name));
    }
    let skipped = emitted["skippedEnhancements"].as_array().unwrap();
    assert_eq!(skipped.len(), 2);
    assert!(skipped
        .iter()
        .any(|s| s.as_str().unwrap().contains("updater")));
    assert!(skipped
        .iter()
        .any(|s| s.as_str().unwrap().contains("cablev2")));
    let out = patch_asar_with_spec(bytes, &plan.spec).unwrap();
    assert!(localize(&out.bytes).already_up_to_date);
}

#[test]
fn modal_windows_and_child_views_do_not_steal_a_primary_preload() {
    for helper in [
        "new BrowserWindow({parent:hub, modal:true, webPreferences:{preload:path.join(__dirname,'../dialog/preload.js')}});",
        "const helper={modal:true,parent:hub, webPreferences:{preload:path.join(__dirname,'../dialog/preload.js')}};new BrowserWindow(helper);",
        "new WebContentsView({webPreferences:{preload:path.join(__dirname,'../dialog/preload.js')}});",
    ] {
        let (bytes,_) = shell(&format!("{helper}{MAIN}"),"dist/preload.js",UI,LS)
            .add_text("dialog/preload.js","// helper")
            .build_bytes().unwrap();
        assert_eq!(find_primary_preload_entry(&bytes).unwrap().0, "dist/preload.js");
        assert!(!localize(&bytes).spec.replacements.contains_key("dialog/preload.js"));
    }
    let auxiliary = "new BrowserWindow({modal:true, parent:hub, webPreferences:{preload:path.join(__dirname,'preload.js')}});";
    let (bytes, _) = shell(auxiliary, "dist/preload.js", UI, LS)
        .build_bytes()
        .unwrap();
    assert!(find_primary_preload_entry(&bytes).is_err());
    assert!(build_antigravity_portal_patch_plan(&bytes, &config()).is_err());
}

#[test]
fn esm_hashed_preload_is_selected_for_localization_install_probe_replay_and_removal() {
    let main = MAIN.replace("preload.js", "preload.4F2a9.mjs");
    let path = "dist/preload.4F2a9.mjs";
    let esm="import { contextBridge } from 'electron';contextBridge.exposeInMainWorld('electronNative',{});";
    let (bytes, _) = shell(&main, path, esm, LS)
        .add_text("dist/preload.js", "// unrelated")
        .build_bytes()
        .unwrap();
    let language = localize(&bytes);
    assert_eq!(language.preload_entry_path, path);
    let translated = patch_asar_with_spec(bytes, &language.spec).unwrap();
    let plan = build_antigravity_portal_patch_plan(&translated.bytes, &config()).unwrap();
    assert!(plan.touched_entries.iter().any(|e| e == path));
    let combined = patch_asar_with_spec(translated.bytes.clone(), &plan.spec).unwrap();
    let parsed = parse_asar_bytes(combined.bytes.clone()).unwrap();
    let preload = parsed.read_entry_utf8(path).unwrap();
    assert!(preload.contains(CCA_I18N_BEGIN));
    assert!(preload.contains("import * as __ccaAgPortalElectron"));
    assert_eq!(
        parsed.read_entry_utf8("dist/preload.js").unwrap(),
        "// unrelated"
    );
    assert_eq!(
        inspect_antigravity_portal_in_archive(&parsed).unwrap(),
        (true, true)
    );
    assert!(
        build_antigravity_portal_patch_plan(&combined.bytes, &config())
            .unwrap()
            .already_up_to_date
    );
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("app.asar");
    std::fs::write(&file, &combined.bytes).unwrap();
    let probe = probe_plugin_for_config(&file, &config()).unwrap();
    assert!(probe.installed && !probe.outdated);
    let removal = plan_antigravity_portal_strip_file(&file, &memory_replacement).unwrap();
    let clean = patch_asar_with_spec(combined.bytes, &removal.spec).unwrap();
    let before = parse_asar_bytes(translated.bytes).unwrap();
    let restored = parse_asar_bytes(clean.bytes).unwrap();
    for role in [path, "dist/main.js", "dist/languageServer.js"] {
        assert_eq!(
            restored.read_entry_bytes(role).unwrap(),
            before.read_entry_bytes(role).unwrap()
        );
    }
}

#[test]
fn restart_forwards_all_actual_arguments_even_after_parameter_renaming_and_extra_spreads() {
    let source = r#"
async function startLanguageServer(a,b,c={},d=undefined,...tail){
  const env={...process.env,...extra, ...loginShellEnv, ...another};
  return [a,b,c,d,...tail];
}
async function startAndMonitorLanguageServer(p,t,o={},fourth,...rest) {
  return startLanguageServer(p,t,o,fourth,...rest);
}
async function killLanguageServer(){}
"#;
    let (bytes, _) = shell(MAIN, "dist/preload.js", UI, source)
        .build_bytes()
        .unwrap();
    let plan = build_antigravity_portal_patch_plan(&bytes, &config()).unwrap();
    let updated = String::from_utf8(
        plan.spec.replacements["dist/languageServer.js"]
            .read_bytes()
            .unwrap(),
    )
    .unwrap();
    assert!(updated.contains("Array.from(arguments)"));
    assert!(updated.contains("startAndMonitorLanguageServer(...args)"));
    assert!(updated.contains("typeof c === 'object'"));
    let swapped = source.replace(
        "startLanguageServer(p,t,o,fourth",
        "startLanguageServer(t,p,o,fourth",
    );
    let (invalid, _) = shell(MAIN, "dist/preload.js", UI, &swapped)
        .build_bytes()
        .unwrap();
    assert!(build_antigravity_portal_patch_plan(&invalid, &config()).is_err());
}

#[test]
fn hashed_js_preload_honors_nearest_module_scope_and_remains_discoverable() {
    let name = "ui/preload-d13ca.js";
    let app = MAIN.replace("preload.js", name);
    let input="import {contextBridge} from 'electron';contextBridge.exposeInMainWorld('electronNative',{});";
    let path = format!("dist/{name}");
    let (bytes, _) = shell(&app, &path, input, LS)
        .add_text("dist/ui/package.json", r#"{"type":"module"}"#)
        .build_bytes()
        .unwrap();
    let plan = build_antigravity_portal_patch_plan(&bytes, &config()).unwrap();
    let output = String::from_utf8(plan.spec.replacements[&path].read_bytes().unwrap()).unwrap();
    assert!(output.contains("import * as __ccaAgPortalElectron"));
    assert!(output.starts_with(input));
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("app.asar");
    std::fs::write(&file, bytes).unwrap();
    let metadata = adapter_antigravity::probe_antigravity_asar(&file).unwrap();
    assert!(metadata.valid && metadata.has_preload);
}

#[test]
fn agy_review_preload_aliases_are_bound_to_electron() {
    for (path,source) in [
        ("preload.mjs","import {contextBridge as b} from 'electron'; b.exposeInMainWorld('electronNative',{});"),
        ("preload.mjs","import * as runtime from 'electron/renderer'; runtime.contextBridge.exposeInMainWorld('electronNative',{});"),
        ("preload.cjs","const {contextBridge: b}=require('electron'); b.exposeInMainWorld('electronNative',{});")
    ]{
        let make=|s:&str|shell(&MAIN.replace("preload.js",path),&format!("dist/{path}"),s,LS).build_bytes().unwrap().0;
        let bytes=make(source);
        let plan=build_antigravity_portal_patch_plan(&bytes,&config()).unwrap();
        assert!(plan.touched_entries.iter().any(|p|p.ends_with(path)));
        let invalid=make(&source.replace("'electron'","'elsewhere'").replace("'electron/renderer'","'elsewhere'"));
        assert!(build_antigravity_portal_patch_plan(&invalid,&config()).is_err());
    }
}

#[test]
fn agy_review_short_parameter_list_does_not_capture_a_later_options_binding() {
    let source = LS
        .replace(
            "startLanguageServer(port,csrf,options={})",
            "startLanguageServer(port,csrf)",
        )
        .replace("const env =", "const options = {}; const env =");
    let bytes = shell(MAIN, "dist/preload.js", UI, &source)
        .build_bytes()
        .unwrap()
        .0;
    let plan = build_antigravity_portal_patch_plan(&bytes, &config()).unwrap();
    let updated = String::from_utf8(
        plan.spec.replacements["dist/languageServer.js"]
            .read_bytes()
            .unwrap(),
    )
    .unwrap();
    assert!(updated.contains("typeof arguments[2] === 'object'"));
    assert!(!updated.contains("typeof options ==="));
}

#[test]
fn agy_review_esm_main_cannot_install_commonjs_hooks() {
    let mut app = shell(MAIN, "dist/preload.js", UI, LS);
    app.add_text("dist/package.json", r#"{"type":"module"}"#);
    let bytes = app.build_bytes().unwrap().0;
    assert!(build_antigravity_portal_patch_plan(&bytes, &config()).is_err());
}
