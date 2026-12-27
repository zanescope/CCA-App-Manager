use super::*;
use asar_core::{
    memory_replacement, open_header, parse_asar_bytes, patch_asar_with_spec, AsarOverlay,
    AsarPatchSpec,
};
use i18n_pack::{builtin_pack, TargetApp};
use workbench::{
    AccountSidebarAssets, AccountSidebarPolicy, AntigravityPortalConfig, ClaudePortalConfig,
};

// Reference path: write an intermediate, inspect it through the old file
// planners, repack a second time. Production must never write this file.
fn golden(
    stock: &Path,
    language: AsarPatchSpec,
    on_disk: impl Fn(&Path, &Path) -> AsarPatchSpec,
    in_memory: impl Fn(&asar_core::ParsedAsar) -> AsarPatchSpec,
) {
    let original = fs::read(stock).unwrap();
    let layer = patch_asar_with_spec(original.clone(), &language).unwrap();
    let dir = tempdir().unwrap();
    let intermediate = dir.path().join("app.asar");
    let exe = dir.path().join("Host.exe");
    let mut expected_exe = build_synthetic_electron_exe(&[("app.asar", &layer.header_sha256)]);
    fs::write(&intermediate, &layer.bytes).unwrap();
    fs::write(&exe, &expected_exe).unwrap();
    let expected = patch_asar_with_spec(layer.bytes, &on_disk(&intermediate, &exe)).unwrap();
    let initial = AsarOverlay::new(open_header(stock).unwrap())
        .apply(language)
        .unwrap();
    let portal = in_memory(initial.view());
    let recipe = initial.apply(portal).unwrap().into_spec();
    let actual = patch_asar_with_spec(original, &recipe).unwrap();
    let old = parse_asar_bytes(expected.bytes).unwrap();
    let new = parse_asar_bytes(actual.bytes).unwrap();
    assert_eq!(old.entries(), new.entries());
    for entry in old.entries().iter().filter(|e| e.offset.is_some()) {
        let name = &entry.relative_path;
        assert!(
            old.read_entry_bytes(name).unwrap() == new.read_entry_bytes(name).unwrap(),
            "{name}"
        );
    }
    assert_eq!(expected.archive_sha256, actual.archive_sha256);
    assert_eq!(expected.header_sha256, actual.header_sha256);
    let mut actual_exe = expected_exe.clone();
    asar_core::sync_embedded_asar_hash_bytes(
        &mut expected_exe,
        "app.asar",
        &expected.header_sha256,
    )
    .unwrap();
    asar_core::sync_embedded_asar_hash_bytes(&mut actual_exe, "app.asar", &actual.header_sha256)
        .unwrap();
    assert_eq!(expected_exe, actual_exe);
}

#[test]
fn golden_claude_cross_package_planning() {
    let tmp = tempdir().unwrap();
    let (_, source) = claude_portal_fixture(tmp.path());
    let resources = source.join("app/resources");
    let app = resources.join("app.asar");
    let ion = resources.join("ion-dist.asar");
    let config: ClaudePortalConfig = serde_json::from_value(serde_json::json!({
        "brandName":"Fixture","allowModeRelaunch":true,"websiteUrl":null
    }))
    .unwrap();
    let loc = adapter_claude::plan_claude_asar_files(
        &app,
        Some(&ion),
        &builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap(),
        &memory_replacement,
    )
    .unwrap();
    assert!(loc.secondary_spec.is_some());
    golden(
        &app,
        loc.primary_spec,
        |file, _| {
            adapter_claude::plan_claude_portal_file(file, &config, &memory_replacement)
                .unwrap()
                .spec
        },
        |view| {
            adapter_claude::portal_patch::plan_on_view(view, &config, &memory_replacement)
                .unwrap()
                .spec
        },
    );
}

#[test]
fn golden_antigravity_retains_text_protection_and_native_hooks() {
    let tmp = tempdir().unwrap();
    let app = tmp.path().join("app.asar");
    fs::write(&app, antigravity_fixture::antigravity_asar("2.38.0")).unwrap();
    let config: AntigravityPortalConfig = serde_json::from_value(serde_json::json!({
        "brandName":"Fixture","routeStatePath":tmp.path().join("route.json"),"allowRouteSwitch":true
    }))
    .unwrap();
    let loc = adapter_antigravity::plan_antigravity_asar_file(
        &app,
        &builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap(),
        BrandTitleMode::English,
        &memory_replacement,
    )
    .unwrap();
    golden(
        &app,
        loc.spec,
        |file, _| {
            adapter_antigravity::portal_patch::plan_antigravity_portal_file(
                file,
                &config,
                &memory_replacement,
            )
            .unwrap()
            .spec
        },
        |view| {
            adapter_antigravity::portal_patch::plan_on_view(view, &config, &memory_replacement)
                .unwrap()
                .spec
        },
    );
}

#[test]
fn golden_codex_preserves_menu_preload_and_pe_slots() {
    let tmp = tempdir().unwrap();
    let app = tmp.path().join("app.asar");
    let orig_main_js = r#"const gate={get:(k,d)=>d};const i18n=gate.get("enable_i18n",false);this.executionHostRegistry.add("local",F),this.appServerConnectionRegistry=new tk.Qjw,this.appServerConnectionRegistry.addConnection("local",R);let e6=tm.Menu.buildFromTemplate(e5),e8=e6.getMenuItemById(tf.JzA.edit)?.submenu;console.log(i18n);"#;
    let orig_preload_js = "(()=>{module.exports={}})();\n//# sourceMappingURL=preload.js.map";

    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"version":"26.1209.41427","main":".vite/build/early-bootstrap.js"}"#,
        )
        .add_text(".vite/build/early-bootstrap-916-test.js", orig_main_js)
        .add_text(".vite/build/preload.js", orig_preload_js);
    let (stock_asar_bytes, _stock_hdr_sha) = builder.build_bytes().unwrap();

    let policy = AccountSidebarPolicy::validation_only("https://api.example.com/v1/models", 15)
        .unwrap()
        .with_windows_menu();
    let preload_template = concat!(
        "const routeSwitchEnabled = false;\n",
        "const windowsEntrypoints = false;\n",
        "const webActions = [];\n",
        "const balanceEnabled = true;\n",
    );
    let assets = AccountSidebarAssets {
        main: b"module.exports = { install() {}, withWindowsMenu(t) { return t; } };",
        preload: preload_template.as_bytes(),
        route_switch: None,
    };

    fs::write(&app, stock_asar_bytes).unwrap();
    let loc = adapter_codex::plan_codex_asar_file(
        &app,
        &builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap(),
        &memory_replacement,
    )
    .unwrap();
    golden(
        &app,
        loc.spec,
        |file, exe| {
            adapter_codex::account_portal::plan_account_sidebar(file, exe, &policy, assets).unwrap()
        },
        |view| {
            adapter_codex::account_portal::plan_on_view(view, &policy, assets, None, None).unwrap()
        },
    );
}

#[test]
fn disable_claude_language_preserves_portal_and_restores_the_ion_archive() {
    let tmp = tempdir().unwrap();
    let (coordinator, source) = claude_portal_fixture(tmp.path());
    let copy = coordinator
        .prepare_claude_portable_copy(&source, Some(&tmp.path().join("portable")), &NoProcesses)
        .unwrap();
    let primary = Path::new(&copy.primary_asar_path);
    let secondary = Path::new(copy.secondary_asar_path.as_ref().unwrap());
    let target = coordinator
        .resolve_install_target_from_asar("claude", primary)
        .unwrap();
    let verifier = coordinator.signature_verifier_for("claude");
    let stock = asar_core::fixture::snapshot_dir_sha256(&target.install_root, false).unwrap();
    let stock_ion = fs::read(secondary).unwrap();
    for cycle in 0..3 {
        let language = |n| {
            coordinator
                .execute_guarded_claude_localize(
                    &target,
                    &ClaudeLocalizeOptions::default(),
                    &format!("language-{cycle}-{n}"),
                    verifier.as_ref(),
                    &NoProcesses,
                )
                .unwrap()
        };
        language(0);
        let localized =
            asar_core::fixture::snapshot_dir_sha256(&target.install_root, false).unwrap();
        assert_ne!(fs::read(secondary).unwrap(), stock_ion);
        let install = || {
            coordinator
                .apply_claude_in_process_portal(primary, "Fixture", None, true, &NoProcesses)
                .unwrap()
        };
        assert!(!install().already_up_to_date);
        let both = asar_core::fixture::snapshot_dir_sha256(&target.install_root, false).unwrap();
        for _ in 0..3 {
            assert!(install().already_up_to_date);
        }
        coordinator
            .disable_client_language(TargetApp::Claude, primary, &NoProcesses)
            .unwrap();
        assert!(adapter_claude::inspect_claude_portal_installed(primary).unwrap());
        assert_eq!(fs::read(secondary).unwrap(), stock_ion);
        language(1);
        assert_eq!(
            asar_core::fixture::snapshot_dir_sha256(&target.install_root, false).unwrap(),
            both
        );
        assert!(
            coordinator
                .remove_claude_in_process_portal(primary, &NoProcesses)
                .unwrap()
                .preserved_localization
        );
        assert_eq!(
            asar_core::fixture::snapshot_dir_sha256(&target.install_root, false).unwrap(),
            localized
        );
        coordinator
            .execute_guarded_claude_restore(
                &target,
                &format!("restore-{cycle}"),
                verifier.as_ref(),
                &NoProcesses,
            )
            .unwrap();
        assert_eq!(
            asar_core::fixture::snapshot_dir_sha256(&target.install_root, false).unwrap(),
            stock
        );
    }
}

#[path = "composition_matrix.rs"]
mod matrix;

#[path = "codex_addon_abi.rs"]
mod codex_addon_abi;
