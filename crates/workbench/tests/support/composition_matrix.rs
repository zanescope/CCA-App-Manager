//! Repeated component transitions on isolated, registered Windows fixtures.
use super::*;
use asar_core::fixture::snapshot_dir_sha256;
use workbench::coordinator::CodexLocalizeOptions;
use workbench::CodexAccountSidebarAction;

fn coordinator(base: &Path, target: &InstallTargetFiles) -> OperationCoordinator {
    let guard = PathGuard::empty();
    guard.allow_root(base).unwrap();
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("state")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "locked-test",
    )
}

fn snapshot(target: &InstallTargetFiles) -> std::collections::BTreeMap<String, String> {
    snapshot_dir_sha256(&target.install_root, false).unwrap()
}

fn unchanged(paths: &[&Path], repeat: impl Fn()) {
    let stamps = || {
        paths
            .iter()
            .map(|path| {
                let metadata = fs::metadata(path).unwrap();
                (
                    metadata.modified().unwrap(),
                    asar_core::file_sha256_hex(path).unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = stamps();
    for _ in 0..3 {
        repeat();
        assert_eq!(stamps(), before, "an unchanged component was rewritten");
    }
}

#[test]
fn antigravity_three_rounds_preserve_the_other_component_and_never_write_the_executable() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("Antigravity");
    let resources = root.join("resources");
    fs::create_dir_all(&resources).unwrap();
    let archive = resources.join("app.asar");
    let exe = root.join("Antigravity.exe");
    let original_exe = b"ORIGINAL_ANTIGRAVITY_EXE_BYTES";
    fs::write(&archive, antigravity_fixture::antigravity_asar("2.38.0")).unwrap();
    fs::write(&exe, original_exe).unwrap();
    let target = InstallTargetFiles {
        app: "antigravity".into(),
        install_root: root,
        primary_asar: archive.clone(),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: Some("2.38.0".into()),
    };
    let coord = coordinator(tmp.path(), &target).with_antigravity_route_mirror(true);
    let verifier = coord.signature_verifier_for("antigravity");
    let stock = snapshot(&target);
    let inspect = |portal: bool, language: bool| {
        assert_eq!(
            adapter_antigravity::inspect_antigravity_portal_state(&archive).unwrap(),
            (portal, language),
        );
        let preload = open_header(&archive)
            .unwrap()
            .read_entry_utf8("dist/preload.js")
            .unwrap();
        assert_eq!(
            preload.matches(adapter_antigravity::CCA_I18N_BEGIN).count(),
            usize::from(language)
        );
        assert_eq!(
            preload
                .matches(adapter_antigravity::CCA_AG_PORTAL_BEGIN)
                .count(),
            usize::from(portal)
        );
        assert_eq!(fs::read(&exe).unwrap(), original_exe);
    };
    let localize = || {
        coord
            .execute_guarded_antigravity_localize(
                &target,
                &AntigravityLocalizeOptions {
                    locale: PackLocale::ZhCn,
                    brand_title_mode: BrandTitleMode::English,
                    override_pack_dir: None,
                    clear_caches: false,
                    cache_data_roots: Some(vec![]),
                },
                &tx_engine::next_tx_id("matrix-ag-language"),
                verifier.as_ref(),
                &NoProcesses,
            )
            .unwrap()
    };
    let install = || {
        coord
            .apply_antigravity_in_process_portal(
                &archive,
                "Fixture",
                None,
                None,
                true,
                &NoProcesses,
            )
            .unwrap()
    };
    for cycle in 0..3 {
        inspect(false, false);
        localize();
        inspect(false, true);
        let language = snapshot(&target);
        unchanged(&[&archive, &exe], || {
            assert_eq!(localize().patch.replaced_count, 0)
        });
        assert!(!install().already_up_to_date);
        inspect(true, true);
        let combined = snapshot(&target);
        unchanged(&[&archive, &exe], || assert!(install().already_up_to_date));
        coord
            .disable_client_language(TargetApp::Antigravity, &archive, &NoProcesses)
            .unwrap();
        inspect(true, false);
        assert_ne!(snapshot(&target), stock);
        localize();
        inspect(true, true);
        assert_eq!(snapshot(&target), combined);
        let removed = coord
            .remove_antigravity_in_process_portal(&archive, &NoProcesses)
            .unwrap();
        assert!(removed.preserved_localization && !removed.already_clean);
        inspect(false, true);
        assert_eq!(snapshot(&target), language);
        coord
            .execute_guarded_antigravity_restore(
                &target,
                &format!("matrix-ag-restore-{cycle}"),
                false,
                Some(vec![]),
                verifier.as_ref(),
                &NoProcesses,
            )
            .unwrap();
        inspect(false, false);
        assert_eq!(snapshot(&target), stock);
    }
}

#[test]
fn codex_three_rounds_bind_each_sidebar_review_to_the_live_pe_and_preserve_toml() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("CodexPortable");
    let resources = root.join("resources");
    let state = tmp.path().join("state");
    let home = tmp.path().join("codex-home");
    for dir in [&resources, &state, &home] {
        fs::create_dir_all(dir).unwrap();
    }
    let archive = resources.join("app.asar");
    let exe = root.join("ChatGPT.exe");
    let config = home.join("config.toml");
    let stock_config = "# untouched user setting\nmodel = \"gpt-5\"\n";
    fs::write(&config, stock_config).unwrap();
    let main = ".vite/build/early-bootstrap-916-test.js";
    let mut builder = AsarFixtureBuilder::new();
    builder.add_text(
        "package.json",
        r#"{"version":"26.1209.41427","main":".vite/build/early-bootstrap.js"}"#,
    ).add_text(main, concat!(
        r#"const gate={get:(k,d)=>d};const i18n=gate.get("enable_i18n",false);"#,
        r#"this.executionHostRegistry.add("local",F),this.appServerConnectionRegistry=new tk.Qjw,this.appServerConnectionRegistry.addConnection("local",R);"#,
        "let e6=tm.Menu.buildFromTemplate(e5),e8=e6.getMenuItemById(tf.JzA.edit)?.submenu;console.log(i18n);",
    )).add_text(".vite/build/preload.js", "(()=>{module.exports={}})();\n//# sourceMappingURL=preload.js.map");
    let (bytes, header) = builder.build_bytes().unwrap();
    fs::write(&archive, bytes).unwrap();
    fs::write(&exe, build_synthetic_electron_exe(&[("app.asar", &header)])).unwrap();
    let target = InstallTargetFiles {
        app: "codex".into(),
        install_root: root,
        primary_asar: archive.clone(),
        secondary_asar: None,
        exe_path: Some(exe.clone()),
        explicit_app_version: None,
    };
    let coord = coordinator(tmp.path(), &target).with_codex_config_path(config.clone());
    let verifier = coord.signature_verifier_for("codex");
    fs::write(
        state.join("registered-installations.json"),
        serde_json::to_vec_pretty(&serde_json::json!({"schemaVersion":1,"entries":[{
            "app":"codex","installRoot":target.install_root,"primaryAsar":archive,
            "exePath":exe,"registeredAt":"2026-12-15T00:00:00Z"
        }]}))
        .unwrap(),
    )
    .unwrap();
    let policy = AccountSidebarPolicy::validation_only("https://api.example.com/v1/models", 15)
        .unwrap()
        .with_windows_menu();
    let assets = AccountSidebarAssets {
        main: b"module.exports = { install() {}, withWindowsMenu(t) { return t; } };",
        preload: concat!(
            "const routeSwitchEnabled = false;\n",
            "const windowsEntrypoints = false;\n",
            "const webActions = [];\n",
            "const balanceEnabled = true;\n",
        )
        .as_bytes(),
        route_switch: None,
    };
    let stock = snapshot(&target);
    let inspect = |portal: bool, language: bool| {
        let parsed = open_header(&archive).unwrap();
        assert_eq!(
            asar_core::integrity::read_embedded_asar_hash_file(&exe, "app.asar").unwrap(),
            parsed.header_sha256()
        );
        assert_eq!(
            adapter_codex::account_portal::has_installed_sidebar_marker(&archive),
            portal
        );
        let script = parsed.read_entry_utf8(main).unwrap();
        assert_eq!(script.contains("CCA_CODEX_PORTAL_BEGIN"), portal);
        assert_eq!(script.contains("withWindowsMenu"), portal);
        assert_eq!(
            script
                .replace(' ', "")
                .contains(r#"gate.get("enable_i18n",true)"#),
            language
        );
        let text = fs::read_to_string(&config).unwrap();
        // Codex prepends a dotted root key when there is no [desktop] table.
        if language {
            assert_eq!(
                text,
                format!("desktop.localeOverride = \"zh-CN\"\n{stock_config}")
            );
        }
        assert_eq!(
            workbench::read_current_locale_override(&text)
                .unwrap()
                .as_deref(),
            language.then_some("zh-CN")
        );
        if !language {
            assert_eq!(text, stock_config);
        }
    };
    let localize = || {
        coord
            .execute_guarded_codex_localize(
                &target,
                &CodexLocalizeOptions::default(),
                &tx_engine::next_tx_id("matrix-codex-language"),
                verifier.as_ref(),
                &NoProcesses,
            )
            .unwrap()
    };
    let sidebar = |action| {
        let install = action == CodexAccountSidebarAction::Install;
        let preview = coord
            .preview_codex_account_sidebar(&archive, action, install.then_some(&policy))
            .unwrap();
        assert_eq!(preview.version, "26.1209.41427");
        coord
            .apply_codex_account_sidebar(
                &archive,
                action,
                &preview.confirmation,
                install.then_some((&policy, assets)),
                &NoProcesses,
            )
            .unwrap()
    };
    for cycle in 0..3 {
        inspect(false, false);
        localize();
        inspect(false, true);
        let language = snapshot(&target);
        unchanged(&[&archive, &exe, &config], || {
            assert_eq!(localize().patch.replaced_count, 0)
        });
        sidebar(CodexAccountSidebarAction::Install);
        inspect(true, true);
        let combined = snapshot(&target);
        unchanged(&[&archive, &exe, &config], || {
            assert!(sidebar(CodexAccountSidebarAction::Install).files.is_empty());
        });
        coord
            .disable_client_language(TargetApp::Codex, &archive, &NoProcesses)
            .unwrap();
        inspect(true, false);
        assert_ne!(snapshot(&target), stock);
        localize();
        inspect(true, true);
        assert_eq!(snapshot(&target), combined);
        sidebar(CodexAccountSidebarAction::Remove);
        inspect(false, true);
        assert_eq!(snapshot(&target), language);
        coord
            .execute_guarded_codex_restore(
                &target,
                &format!("matrix-codex-restore-{cycle}"),
                verifier.as_ref(),
                &NoProcesses,
            )
            .unwrap();
        inspect(false, false);
        assert_eq!(snapshot(&target), stock);
    }

    // The shared home can still carry a genuine LocaleFieldPatch belonging
    // to the same user after a portable copy is replaced with stock.
    localize();
    let patch = coord.codex_locale_patch_path(&config).unwrap();
    let marker = fs::read(&patch).unwrap();
    let current = fs::read(&config).unwrap();
    coord
        .execute_guarded_codex_restore(
            &target,
            "matrix-other-home",
            verifier.as_ref(),
            &NoProcesses,
        )
        .unwrap();
    fs::create_dir_all(patch.parent().unwrap()).unwrap();
    fs::write(&patch, &marker).unwrap();
    fs::write(&config, &current).unwrap();
    sidebar(CodexAccountSidebarAction::Install);
    sidebar(CodexAccountSidebarAction::Remove);
    assert_eq!(snapshot(&target), stock);
    assert_eq!(fs::read(&patch).unwrap(), marker);
    assert_eq!(fs::read(&config).unwrap(), current);
}
