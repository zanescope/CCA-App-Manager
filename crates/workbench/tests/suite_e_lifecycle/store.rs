use super::*;

#[test]
fn m2_2h_portable_clone_writes_owned_files_and_launch_spawner_enforces_isolation_and_audit() {
    let base = fresh_base("m2_2h_clone_launch");
    let msix_src = base.join("msix_source");
    let msix_app = msix_src.join("app");
    let portable_dest = base.join("portable_out");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    // Build a synthetic Codex 26.915+ MSIX source (`app/ChatGPT.exe` + `codexWindowsAppContainedCore: "1"` + `resources/codex.exe`).
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"name":"codex-desktop","version":"26.915.31029","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
    let header_sha = builder
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();
    fs::write(
        msix_app.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&msix_src).unwrap();
    guard.allow_root(&portable_dest).unwrap();
    guard.allow_root(&codex_home).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path);

    let probe = StaticProbe(vec![]);
    let report = coord
        .prepare_codex_portable_copy(&msix_src, &portable_dest, &probe)
        .unwrap();
    assert_eq!(report.app_version, "26.915.31029");
    assert_eq!(report.copied_file_count, 3);

    // 1. MSIX portable clone MUST write authoritative `cca-owned-files.txt`!
    let owned_manifest =
        fs::read_to_string(portable_dest.join(workbench::OWNED_FILES_MANIFEST_NAME)).unwrap();
    assert!(owned_manifest.contains("ChatGPT.exe"));
    assert!(owned_manifest.contains("resources/app.asar"));
    assert!(owned_manifest.contains("resources/codex.exe"));
    assert!(owned_manifest.contains(workbench::OWNED_FILES_MANIFEST_NAME));

    #[cfg(windows)]
    {
        // Both launch paths must fail closed on an uncheckable resource.
        // A directory is a deterministic fixture, never a real SQLite file.
        let index = codex_home.join("sqlite/codex.db-shm");
        fs::create_dir_all(&index).unwrap();
        for root in [&msix_src, &portable_dest] {
            let error = coord
                .launch_desktop_app_with_spawner("codex", root, |_| panic!("unexpected launch"))
                .unwrap_err();
            assert!(error.message.contains("会话文件"), "{error:?}");
        }
        fs::remove_dir(index).unwrap();
    }

    // 2. Safe portable launch enforces child-only env isolation & logs `launch-portable` audit!
    let mut captured_program: Option<PathBuf> = None;
    let mut captured_sparkle: Option<String> = None;
    let mut captured_cli: Option<PathBuf> = None;
    let mut removed_reg_core = false;

    let spec = coord
        .launch_codex_portable_with_spawner(&portable_dest, |cmd| {
            #[cfg(windows)]
            {
                let error = coord
                    .launch_desktop_app_with_spawner("codex", &msix_src, |_| panic!("duplicate"))
                    .unwrap_err();
                assert_eq!(error.code, workbench::ErrorCode::OperationBusy);
            }
            captured_program = Some(PathBuf::from(cmd.get_program()));
            for (k, v) in cmd.get_envs() {
                if k == "CODEX_SPARKLE_ENABLED" {
                    captured_sparkle = v.map(|s| s.to_string_lossy().into_owned());
                }
                if k == "CODEX_CLI_PATH" {
                    captured_cli = v.map(PathBuf::from);
                }
                if k == "CODEX_WINDOWS_REGISTERED_CORE" && v.is_none() {
                    removed_reg_core = true;
                }
            }
            Ok(())
        })
        .unwrap();

    assert!(spec.requires_bundled_cli);
    assert!(spec.disable_sparkle);
    assert_eq!(
        captured_program.unwrap().canonicalize().unwrap(),
        portable_dest.join("ChatGPT.exe").canonicalize().unwrap()
    );
    assert_eq!(captured_sparkle.as_deref(), Some("false"));
    assert!(removed_reg_core);
    if !spec.uses_user_cli_override {
        assert_eq!(
            captured_cli.unwrap().canonicalize().unwrap(),
            portable_dest
                .join("resources")
                .join("codex.exe")
                .canonicalize()
                .unwrap()
        );
    }
    assert!(coord
        .audit_store
        .list()
        .unwrap()
        .iter()
        .any(|r| r.action == "launch-portable" && r.app == "codex"));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_official_store_dual_exe_blockmap_clone_localize_launch_upgrade_and_chatgpt_guard() {
    use workbench::process_guard::ActiveProcessInfo;

    // A developer's CLI override intentionally permits launch without a bundled
    // CLI. Exercise this suite's missing-binary case in a clean child instead
    // of mutating the environment shared by concurrent tests.
    if std::env::var_os("CODEX_CLI_PATH").is_some() {
        let current = std::thread::current();
        let name = current.name().expect("named Rust test thread");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .env_remove("CODEX_CLI_PATH")
            .args(["--exact", name, "--test-threads=1"])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    struct PathAwareProbe(Vec<ActiveProcessInfo>);
    impl ProcessProbe for PathAwareProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(self.0.iter().map(|p| p.name.clone()).collect())
        }
        fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
            Ok(self.0.clone())
        }
    }

    let base = fresh_base("m2_2h_store_full");
    let msix_src = base.join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
    let msix_app = msix_src.join("app");
    let portable_dest = base.join("portable_codex");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    // 1. Construct realistic official Store MSIX layout:
    //    - `AppxManifest.xml` declaring `Executable="app/ChatGPT.exe"`
    //    - BOTH real `app/ChatGPT.exe` (with embedded ASAR hash) AND 20 KB stub `app/Codex.exe` (NO hash)
    //    - Store-resigned `bindings.node` PE binary larger than ASAR's `meta.size`, verified by `AppxBlockMap.xml`
    let mut orig_bindings = b"MZ\x90\x00".to_vec();
    orig_bindings.resize(70_000, 0x41);
    let mut store_resigned_bindings = orig_bindings.clone();
    store_resigned_bindings.extend_from_slice(&vec![0x5A; 15_664]); // Simulates Store Authenticode signature growth

    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"name":"openai-codex-electron","version":"26.1120.41243","productName":"Codex","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
        .add_unpacked_file("node_modules/native/bindings.node", orig_bindings);
    let header_sha = builder
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();

    // Overwrite unpacked bindings.node with Store-resigned PE binary & write matching AppxBlockMap.xml
    let bindings_disk_path = msix_app
        .join("resources")
        .join("app.asar.unpacked")
        .join("node_modules")
        .join("native")
        .join("bindings.node");
    fs::write(&bindings_disk_path, &store_resigned_bindings).unwrap();
    fs::write(
        msix_src.join("AppxBlockMap.xml"),
        build_appx_blockmap_xml(
            r"app\resources\app.asar.unpacked\node_modules\native\bindings.node",
            &store_resigned_bindings,
        ),
    )
    .unwrap();
    fs::write(
        msix_src.join("AppxManifest.xml"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">
  <Identity Name="OpenAI.Codex" Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" Version="26.1120.5083.0" ProcessorArchitecture="x64"/>
  <Applications>
    <Application Id="App" Executable="app/ChatGPT.exe" EntryPoint="Windows.FullTrustApplication" />
  </Applications>
</Package>"#,
    )
    .unwrap();

    fs::write(
        msix_app.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();
    // Auxiliary 20 KB stub `Codex.exe` (no ASAR hash) must NEVER be selected over `ChatGPT.exe`!
    fs::write(msix_app.join("Codex.exe"), vec![b'S'; 20_272]).unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&msix_src).unwrap();
    guard.allow_root(&portable_dest).unwrap();
    guard.allow_root(&codex_home).unwrap();
    guard.allow_root(&base).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();

    let guard_unverified = PathGuard::empty();
    guard_unverified.allow_root(&msix_src).unwrap();
    guard_unverified.allow_root(&portable_dest).unwrap();
    guard_unverified.allow_root(&codex_home).unwrap();
    guard_unverified.allow_root(&base).unwrap();
    guard_unverified
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();
    let coord_unverified = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_unverified")),
        guard_unverified,
        AuditStore::open(base.join("audit_unverified.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path.clone());

    let stopped = StaticProbe(vec![]);

    // 1b. P1-2 negative check: untrusted/unsigned directory with Store-resigned `bindings.node`
    //     and `AppxBlockMap.xml` MUST be rejected — `AppxBlockMap.xml` is NEVER trusted without
    //     verified official Store provenance!
    let unverified_err = coord_unverified
        .prepare_codex_portable_copy(&msix_src, &base.join("unverified_out"), &stopped)
        .unwrap_err();
    assert!(
        unverified_err.message.contains("unpacked")
            || unverified_err.message.contains("长度不一致")
            || unverified_err.message.contains("完整性")
            || unverified_err.message.contains("签名"),
        "unverified Store source with oversized bindings.node must be rejected, got: {unverified_err}"
    );
    assert!(!base.join("unverified_out").exists());

    // 1c. P1-2 negative check: plain ZIP smuggling `AppxBlockMap.xml` + oversized `bindings.node`
    //     MUST also be rejected!
    let smuggled_zip = base.join("smuggled-blockmap.zip");
    {
        let mut files = BTreeMap::new();
        files.insert(
            "ChatGPT.exe".to_string(),
            fs::read(msix_app.join("ChatGPT.exe")).unwrap(),
        );
        files.insert(
            "resources/app.asar".to_string(),
            fs::read(msix_app.join("resources").join("app.asar")).unwrap(),
        );
        files.insert(
            "resources/codex.exe".to_string(),
            fs::read(msix_app.join("resources").join("codex.exe")).unwrap(),
        );
        files.insert(
            "resources/app.asar.unpacked/node_modules/native/bindings.node".to_string(),
            store_resigned_bindings.clone(),
        );
        files.insert(
            "AppxBlockMap.xml".to_string(),
            build_appx_blockmap_xml(
                r"resources\app.asar.unpacked\node_modules\native\bindings.node",
                &store_resigned_bindings,
            )
            .into_bytes(),
        );
        fs::write(&smuggled_zip, build_zip_from_files(&files).unwrap()).unwrap();
    }
    let smuggled_err = coord_unverified
        .install_or_update_codex_portable_from_archive(
            &smuggled_zip,
            &base.join("smuggled_zip_out"),
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        smuggled_err.message.contains("unpacked")
            || smuggled_err.message.contains("长度不一致")
            || smuggled_err.message.contains("校验"),
        "plain ZIP smuggling AppxBlockMap.xml must be rejected, got: {smuggled_err}"
    );
    assert!(!base.join("smuggled_zip_out").exists());

    // 1d. P2-1 negative check: Store source declaring `codexWindowsAppContainedCore: "1"` WITHOUT
    //     bundled `resources/codex.exe` MUST fail during clone BEFORE creating dest_root or ManagedInstallRecord!
    let broken_clone_src = base.join("broken_contained_core_src");
    fs::create_dir_all(broken_clone_src.join("app").join("resources")).unwrap();
    {
        let mut bc = AsarFixtureBuilder::new();
        bc.add_text(
            "package.json",
            r#"{"name":"openai-codex-electron","version":"26.1120.41243","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let bh = bc
            .write_to_disk(
                &broken_clone_src
                    .join("app")
                    .join("resources")
                    .join("app.asar"),
            )
            .unwrap();
        fs::write(
            broken_clone_src.join("app").join("ChatGPT.exe"),
            build_synthetic_electron_exe(&[("app.asar", &bh)]),
        )
        .unwrap();
        // Deliberately omit `app/resources/codex.exe`!
    }
    let broken_clone_dest = base.join("broken_clone_dest");
    let broken_guard = PathGuard::empty();
    broken_guard.allow_root(&base).unwrap();
    broken_guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: broken_clone_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();
    let broken_coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_broken_clone")),
        broken_guard,
        AuditStore::open(base.join("audit_broken_clone.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path.clone());
    let broken_clone_err = broken_coord
        .prepare_codex_portable_copy(&broken_clone_src, &broken_clone_dest, &stopped)
        .unwrap_err();
    assert!(
        broken_clone_err.message.contains("codex.exe")
            || broken_clone_err.message.contains("无法启动")
            || broken_clone_err.message.contains("CLI"),
        "cloning containedCore source without bundled codex.exe must fail, got: {broken_clone_err}"
    );
    assert!(!broken_clone_dest.exists());
    assert!(broken_coord
        .list_managed_installations()
        .unwrap()
        .is_empty());

    // 1e. H-P1-3 negative check: a signed EXE alone (`verify_installation` == VerifiedOfficial,
    //     `verify_store_package_provenance` == UnsignedOrUnverified) sitting next to arbitrary
    //     `AppxManifest.xml` + `AppxBlockMap.xml` MUST NOT authorize Store BlockMap verification!
    struct SignedExeOnlySig;
    impl electron_state::SignatureVerifier for SignedExeOnlySig {
        fn verify_installation(
            &self,
            _install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            electron_state::CodeSignatureStatus::VerifiedOfficial {
                publisher: "OpenAI OpCo, LLC (EXE only)".into(),
            }
        }
    }
    let guard_exe_only = PathGuard::empty();
    guard_exe_only.allow_root(&base).unwrap();
    guard_exe_only
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();
    let coord_exe_only = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_exe_only")),
        guard_exe_only,
        AuditStore::open(base.join("audit_exe_only.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path.clone())
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("codex", std::sync::Arc::new(SignedExeOnlySig)),
    );
    let exe_only_err = coord_exe_only
        .prepare_codex_portable_copy(&msix_src, &base.join("exe_only_out"), &stopped)
        .unwrap_err();
    assert!(
        exe_only_err.message.contains("unpacked")
            || exe_only_err.message.contains("长度不一致")
            || exe_only_err.message.contains("完整性"),
        "signed EXE alone without package-level Store provenance must reject BlockMap, got: {exe_only_err}"
    );
    assert!(!base.join("exe_only_out").exists());

    // Now configure an official package-level Store verifier for `msix_src`!
    struct VerifiedOfficialStoreSig {
        trusted_source: PathBuf,
    }
    impl electron_state::SignatureVerifier for VerifiedOfficialStoreSig {
        fn verify_installation(
            &self,
            install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            if fs::canonicalize(install_root).ok() == fs::canonicalize(&self.trusted_source).ok() {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }

        fn verify_store_package_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && fs::canonicalize(package_root).ok()
                    == fs::canonicalize(&self.trusted_source).ok()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official (CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B)"
                        .into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }
    let sig_registry = workbench::SignatureVerifierRegistry::conservative().with_verifier_override(
        "codex",
        std::sync::Arc::new(VerifiedOfficialStoreSig {
            trusted_source: msix_src.clone(),
        }),
    );

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path)
    .with_signature_verifiers(sig_registry);

    // 2. Verified Store clone succeeds, selects `ChatGPT.exe`, copies `AppxBlockMap.xml`,
    //    records out-of-band `store-provenance.json`, AND registers ManagedInstallRecord!
    let report = coord
        .prepare_codex_portable_copy(&msix_src, &portable_dest, &stopped)
        .unwrap();
    assert_eq!(report.app_version, "26.1120.41243");
    assert!(
        report.exe_path.as_deref().unwrap().ends_with("ChatGPT.exe"),
        "expected ChatGPT.exe, got {:?}",
        report.exe_path
    );
    assert!(portable_dest.join("AppxBlockMap.xml").is_file());
    let (_, dest_state_dir) = coord.shared_state.install_dir_for(&portable_dest).unwrap();
    assert!(
        electron_state::store_provenance_path_for_state_dir(&dest_state_dir).is_file(),
        "Store clone must persist out-of-band store-provenance.json under shared state"
    );
    let managed_after_clone = coord.list_managed_installations().unwrap();
    assert_eq!(managed_after_clone.len(), 1);
    let clone_install_id = managed_after_clone[0].install_id.clone();

    // 3. Target-scoped ProcessGuard: standalone ChatGPT.exe elsewhere must NOT block;
    //    Codex's own `portable_dest/ChatGPT.exe` MUST block!
    let target = coord
        .resolve_install_target_from_asar(
            "codex",
            &portable_dest.join("resources").join("app.asar"),
        )
        .unwrap();
    let standalone_probe = PathAwareProbe(vec![ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(base.join("OtherChatGPT").join("ChatGPT.exe")),
    }]);
    let codex_running_probe = PathAwareProbe(vec![ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(portable_dest.join("ChatGPT.exe")),
    }]);

    let blocked_err = coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-blocked-by-own-chatgpt",
            &ConservativeDefaultSignatureVerifier,
            &codex_running_probe,
        )
        .unwrap_err();
    assert!(
        blocked_err.message.contains("ChatGPT.exe"),
        "got: {blocked_err}"
    );

    // Standalone ChatGPT elsewhere does NOT block, AND provenance-verified AppxBlockMap.xml lets
    // Store-resigned bindings.node pass baseline verification cleanly!
    let loc = coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-store-clone-loc",
            &ConservativeDefaultSignatureVerifier,
            &standalone_probe,
        )
        .unwrap();
    assert_eq!(loc.menu_stats.replaced_count, 3);

    // 3b. P1-2 tamper check: modifying `AppxBlockMap.xml` inside `portable_dest` MUST fail closed!
    let orig_blockmap_bytes = fs::read(portable_dest.join("AppxBlockMap.xml")).unwrap();
    let mut tampered_blockmap = orig_blockmap_bytes.clone();
    tampered_blockmap.extend_from_slice(b"<!-- tampered -->");
    fs::write(portable_dest.join("AppxBlockMap.xml"), &tampered_blockmap).unwrap();
    let tampered_cls = coord
        .inspect_baseline(&target, &ConservativeDefaultSignatureVerifier)
        .unwrap();
    assert_eq!(
        tampered_cls.state,
        electron_state::InstallBaselineState::UnknownModified,
        "tampering AppxBlockMap.xml against store-provenance.json must fail closed: {:?}",
        tampered_cls
    );
    fs::write(portable_dest.join("AppxBlockMap.xml"), &orig_blockmap_bytes).unwrap();
    let restored_cls = coord
        .inspect_baseline(&target, &ConservativeDefaultSignatureVerifier)
        .unwrap();
    assert_eq!(
        restored_cls.state,
        electron_state::InstallBaselineState::PatchedByCca
    );

    // 4. Safe launch plan resolves `ChatGPT.exe` + bundled `resources/codex.exe`!
    let launch_spec = coord.plan_codex_portable_launch(&portable_dest).unwrap();
    assert_eq!(
        launch_spec.exe_path.canonicalize().unwrap(),
        portable_dest.join("ChatGPT.exe").canonicalize().unwrap()
    );
    assert!(launch_spec.requires_bundled_cli);

    // 4b. H-P1-1 regression: if the registered `ChatGPT.exe` disappears while auxiliary stub `Codex.exe`
    //     is still present, BOTH direct `plan_codex_portable_launch` AND `plan_codex_portable_launch`
    //     AFTER running desktop startup `scan_all_apps(false)` MUST FAIL CLOSED (NEVER return `Ok(Codex.exe)`)!
    let moved_chatgpt = base.join("ChatGPT.exe.moved_away");
    fs::rename(portable_dest.join("ChatGPT.exe"), &moved_chatgpt).unwrap();
    assert!(portable_dest.join("Codex.exe").is_file());
    let missing_gui_err = coord
        .plan_codex_portable_launch(&portable_dest)
        .unwrap_err();
    assert!(
        missing_gui_err.message.contains("已登记")
            || missing_gui_err.message.contains("ChatGPT.exe")
            || missing_gui_err.message.contains("重新克隆"),
        "missing registered GUI must fail closed instead of falling back to Codex.exe, got: {missing_gui_err}"
    );
    let scan_after_move = workbench::scan::scan_all_apps(&coord, false).unwrap();
    assert!(
        scan_after_move
            .codex
            .exe_path
            .as_deref()
            .is_some_and(|p| p.ends_with("ChatGPT.exe")),
        "scan_all_apps(false) must preserve registered ChatGPT.exe conflict instead of falling back to Codex.exe: {:?}",
        scan_after_move.codex.exe_path
    );
    let missing_gui_after_scan_err = coord
        .plan_codex_portable_launch(&portable_dest)
        .unwrap_err();
    assert!(
        missing_gui_after_scan_err.message.contains("已登记")
            || missing_gui_after_scan_err.message.contains("ChatGPT.exe"),
        "plan_codex_portable_launch after scan_all_apps(false) must STILL reject missing registered GUI, got: {missing_gui_after_scan_err}"
    );
    fs::rename(&moved_chatgpt, portable_dest.join("ChatGPT.exe")).unwrap();
    let _ = workbench::scan::scan_all_apps(&coord, false).unwrap();
    assert!(coord.plan_codex_portable_launch(&portable_dest).is_ok());

    // 5. Add a user-created file inside the cloned portable directory, then upgrade IN-PLACE via ZIP!
    let user_note = portable_dest.join("my-custom-notes.txt");
    fs::write(&user_note, b"USER-CUSTOM-DATA-KEEP-ME").unwrap();

    let zip_v2 = base.join("codex-v2.zip");
    build_codex_portable_zip(&zip_v2, "26.1200.1", VALID_CODEX_MAIN_JS);
    let upg = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &portable_dest,
            &CodexArchiveInstallOptions {
                install_id: Some(clone_install_id.clone()),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(upg.publish.version, "26.1200.1");
    let preserved_dir = upg
        .publish
        .preserved_user_files_dir
        .expect("in-place upgrade of Store clone must preserve user-added files");
    assert_eq!(
        fs::read(preserved_dir.join("my-custom-notes.txt")).unwrap(),
        b"USER-CUSTOM-DATA-KEEP-ME"
    );

    // 6. Unlaunchable v3 ZIP (`codexWindowsAppContainedCore: "1"` WITHOUT bundled `resources/codex.exe`)
    //    MUST be rejected BEFORE swapping directories, leaving v2 intact!
    let zip_v3_broken = base.join("codex-v3-unlaunchable.zip");
    {
        let tmp_stage = base.join("stage_v3_broken");
        let asar_path = tmp_stage.join("resources").join("app.asar");
        let mut b3 = AsarFixtureBuilder::new();
        b3.add_text(
            "package.json",
            r#"{"name":"openai-codex-electron","version":"26.1300.0","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let h3 = b3.write_to_disk(&asar_path).unwrap();
        let mut files = BTreeMap::new();
        files.insert(
            "ChatGPT.exe".to_string(),
            build_synthetic_electron_exe(&[("app.asar", &h3)]),
        );
        files.insert(
            "resources/app.asar".to_string(),
            fs::read(&asar_path).unwrap(),
        );
        // Deliberately omit `resources/codex.exe`!
        fs::write(&zip_v3_broken, build_zip_from_files(&files).unwrap()).unwrap();
    }
    let broken_err = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v3_broken,
            &portable_dest,
            &CodexArchiveInstallOptions {
                install_id: Some(clone_install_id),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        broken_err.message.contains("codex.exe")
            || broken_err.message.contains("无法启动")
            || broken_err.message.contains("CLI"),
        "expected unlaunchable containedCore rejection, got: {broken_err}"
    );
    // Old v2 remains intact and registered, AND Store provenance was cleared on ZIP upgrade!
    let managed_after_reject = coord.list_managed_installations().unwrap();
    assert_eq!(managed_after_reject.len(), 1);
    assert_eq!(managed_after_reject[0].version, "26.1200.1");
    assert!(portable_dest.join("Codex.exe").is_file());
    assert!(
        !electron_state::store_provenance_path_for_state_dir(&dest_state_dir).exists(),
        "ZIP upgrade must clear stale Store provenance record"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p1_running_chatgpt_exe_blocks_cross_copy_shared_wal_without_mutating_config_or_journal() {
    use workbench::process_guard::ActiveProcessInfo;

    struct PathAwareProbe(Vec<ActiveProcessInfo>);
    impl ProcessProbe for PathAwareProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(self.0.iter().map(|p| p.name.clone()).collect())
        }
        fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
            Ok(self.0.clone())
        }
    }

    let base = fresh_base("m2_2h_chatgpt_cross_wal");
    let apps_dir = base.join("apps");
    let codex_home = base.join("codex-home");
    let downloads = base.join("downloads");
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::create_dir_all(&downloads).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    // Build synthetic Codex ZIP using new GUI binary `ChatGPT.exe` (26.915+ layout)
    let zip_chatgpt = downloads.join("codex-chatgpt-1.0.0.zip");
    {
        let tmp_stage = base.join("stage_zip_chatgpt");
        let asar_path = tmp_stage.join("resources").join("app.asar");
        let mut b = AsarFixtureBuilder::new();
        b.add_text(
            "package.json",
            r#"{"name":"codex-desktop","version":"26.1120.1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let h = b.write_to_disk(&asar_path).unwrap();
        let mut files = BTreeMap::new();
        files.insert(
            "ChatGPT.exe".to_string(),
            build_synthetic_electron_exe(&[("app.asar", &h)]),
        );
        files.insert(
            "resources/app.asar".to_string(),
            fs::read(&asar_path).unwrap(),
        );
        fs::write(&zip_chatgpt, build_zip_from_files(&files).unwrap()).unwrap();
    }

    let shared_dir = base.join("shared");
    let idle_probe = PathAwareProbe(vec![]);
    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path.clone());

    let dest_a = apps_dir.join("codex-a");
    let dest_b = apps_dir.join("codex-b");
    let sel = UninstallSelection::default();

    // 1. Install & localize A (`ChatGPT.exe`), then crash A's uninstall mid-`uninstall-locale-revert` WAL!
    coord
        .install_or_update_codex_portable_from_archive(
            &zip_chatgpt,
            &dest_a,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    let patch_path = coord.codex_locale_patch_path(&cfg_path).unwrap();
    let id_a = coord.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let plan_a = coord
        .preview_managed_uninstall(&id_a, &sel, &[], &[])
        .unwrap();
    let crash = coord
        .execute_managed_uninstall_with_faults(
            &id_a,
            &plan_a,
            &sel,
            &[],
            &[],
            &idle_probe,
            workbench::UninstallFault::None,
            workbench::CrashPoint::MidCommittingAfter(1),
        )
        .unwrap_err();
    assert!(crash.message.contains("MidCommittingAfter"));

    // 2. Install B (`ChatGPT.exe`) without auto_relocalize so A's `Committing` WAL remains pending.
    let install_b = coord
        .install_or_update_codex_portable_from_archive(
            &zip_chatgpt,
            &dest_b,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    let target_b = coord
        .resolve_install_target_from_asar("codex", Path::new(&install_b.asar_path))
        .unwrap();

    let cfg_bytes_before = fs::read(&cfg_path).unwrap();
    let patch_bytes_before = fs::read(&patch_path).unwrap();
    let shared_root = SharedStateRoot::with_base_dir(shared_dir);
    let (_, cfg_state_dir) = shared_root.install_dir_for(&codex_home).unwrap();
    let pending_before = tx_engine::discover_pending_journals_readonly(&cfg_state_dir).unwrap();
    assert_eq!(pending_before.len(), 1);
    assert_eq!(pending_before[0].state, tx_engine::TxState::Committing);
    assert_eq!(pending_before[0].action, "uninstall-locale-revert");
    let journal_path = tx_engine::journal_file_path(
        &shared_root.tx_dir_for(&cfg_state_dir),
        &pending_before[0].tx_id,
    );
    let journal_bytes_before = fs::read(&journal_path).unwrap();

    // 3a. Keep B's `ChatGPT.exe` RUNNING and call B's localize -> MUST reject BEFORE mutating
    //     `config.toml`, `LocaleFieldPatch`, OR A's `Committing` journal!
    let b_running_probe = PathAwareProbe(vec![ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(dest_b.join("ChatGPT.exe")),
    }]);
    let err_b = coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-b-chatgpt-running",
            &ConservativeDefaultSignatureVerifier,
            &b_running_probe,
        )
        .unwrap_err();
    assert!(
        err_b.message.contains("ChatGPT.exe") || err_b.message.contains("退出"),
        "expected ChatGPT.exe running rejection, got: {err_b}"
    );
    assert_eq!(
        fs::read(&cfg_path).unwrap(),
        cfg_bytes_before,
        "config.toml bytes MUST stay unchanged when B's ChatGPT.exe is running!"
    );
    assert_eq!(
        fs::read(&patch_path).unwrap(),
        patch_bytes_before,
        "LocaleFieldPatch bytes MUST stay unchanged!"
    );
    assert_eq!(
        fs::read(&journal_path).unwrap(),
        journal_bytes_before,
        "A's Committing WAL journal bytes MUST stay completely untouched!"
    );

    // 3b. Even if B is stopped, keeping A's `ChatGPT.exe` RUNNING must ALSO reject before
    //     mutating shared `config.toml` or A's `Committing` journal!
    let a_running_probe = PathAwareProbe(vec![ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(dest_a.join("ChatGPT.exe")),
    }]);
    let err_a = coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-a-chatgpt-running",
            &ConservativeDefaultSignatureVerifier,
            &a_running_probe,
        )
        .unwrap_err();
    assert!(
        err_a.message.contains("ChatGPT.exe") || err_a.message.contains("退出"),
        "expected A's ChatGPT.exe running rejection, got: {err_a}"
    );
    assert_eq!(fs::read(&cfg_path).unwrap(), cfg_bytes_before);
    assert_eq!(fs::read(&patch_path).unwrap(), patch_bytes_before);
    assert_eq!(fs::read(&journal_path).unwrap(), journal_bytes_before);

    // 4. Once all Codex `ChatGPT.exe` processes exit, B's localize recovers cleanly AND
    //    H-P1-2: the shared-config WAL rollback window itself MUST be protected by
    //    `OperationPhase::Committing` / `QuitPolicy::Block` from BEFORE `RollingBack` starts
    //    until AFTER rollback finishes!
    let observed_recovery_events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(
        Option<String>,
        workbench::OperationPhase,
        bool,
        Vec<tx_engine::TxState>,
    )>::new()));
    let obs_clone = std::sync::Arc::clone(&observed_recovery_events);
    let cfg_state_for_obs = cfg_state_dir.clone();
    coord.operation_tracker.set_phase_observer(Some(
        move |snap: &workbench::ActiveOperationSnapshot, policy: &workbench::QuitPolicy| {
            let wal_states = tx_engine::discover_pending_journals_readonly(&cfg_state_for_obs)
                .unwrap_or_default()
                .into_iter()
                .map(|j| j.state)
                .collect();
            let is_blocked = matches!(policy, workbench::QuitPolicy::Block { .. });
            obs_clone.lock().unwrap().push((
                snap.operation_kind.clone(),
                snap.phase,
                is_blocked,
                wal_states,
            ));
        },
    ));

    coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-b-chatgpt-idle-ok",
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    coord
        .operation_tracker
        .set_phase_observer::<fn(&workbench::ActiveOperationSnapshot, &workbench::QuitPolicy)>(
            None,
        );

    let events = observed_recovery_events.lock().unwrap();
    let enter_idx = events
        .iter()
        .position(|(kind, phase, blocked, wal)| {
            kind.as_deref() == Some("codex-shared-wal-recovery")
                && *phase == workbench::OperationPhase::Committing
                && *blocked
                && wal.contains(&tx_engine::TxState::Committing)
        })
        .expect("shared WAL recovery MUST arm OperationPhase::Committing + QuitPolicy::Block BEFORE WAL transitions to RollingBack");
    let after_exit = events
        .iter()
        .skip(enter_idx + 1)
        .find(|(kind, _, _, _)| kind.as_deref() != Some("codex-shared-wal-recovery"))
        .expect("shared WAL recovery guard must exit after rollback finishes");
    assert!(
        after_exit.3.is_empty(),
        "QuitPolicy::Block for shared WAL recovery must stay held until WAL rollback finishes completely, observed: {:?}",
        *events
    );

    let final_cfg = fs::read_to_string(&cfg_path).unwrap();
    assert!(
        final_cfg.contains("localeOverride = \"zh-CN\""),
        "cfg={final_cfg}"
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .is_empty(),
        "pending journals must reach zero after clean retry"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_legacy_registered_store_copy_without_managed_record_upgrades_in_place_and_preserves_user_files(
) {
    let base = fresh_base("m2_2h_legacy_store_upgrade");
    let legacy_dest = base.join("legacy_store_clone");
    let unmanaged_dir = base.join("unmanaged_nonempty");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(legacy_dest.join("resources")).unwrap();
    fs::create_dir_all(&unmanaged_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();
    fs::write(unmanaged_dir.join("random.txt"), b"DO-NOT-TOUCH").unwrap();

    // 1. Construct a pre-`287e3b8` legacy Store portable copy:
    //    - Valid `ChatGPT.exe` + `resources/app.asar` + `resources/codex.exe`
    //    - User-created file `legacy-user-note.txt`
    //    - NO `cca-owned-files.txt`
    //    - Registered ONLY in `registered-installations.json`, ABSENT from `managed-installs.json`!
    let mut b1 = AsarFixtureBuilder::new();
    b1.add_text(
        "package.json",
        r#"{"name":"openai-codex-electron","version":"26.915.31029","codexWindowsAppContainedCore":"1"}"#,
    )
    .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
    let h1 = b1
        .write_to_disk(&legacy_dest.join("resources").join("app.asar"))
        .unwrap();
    fs::write(
        legacy_dest.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &h1)]),
    )
    .unwrap();
    fs::write(
        legacy_dest.join("resources").join("codex.exe"),
        b"BUNDLED-CLI",
    )
    .unwrap();
    fs::write(
        legacy_dest.join("legacy-user-note.txt"),
        b"LEGACY-USER-KEEP",
    )
    .unwrap();
    assert!(!legacy_dest
        .join(workbench::OWNED_FILES_MANIFEST_NAME)
        .exists());

    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"));

    // Seed ONLY `registered-installations.json` (the exact pre-`287e3b8` Store clone state,
    // with ZERO entry in `managed-installs.json`)!
    let shared_dir = base.join("shared");
    fs::create_dir_all(&shared_dir).unwrap();
    let legacy_registry = serde_json::json!({
        "schemaVersion": 1,
        "entries": [{
            "app": "codex",
            "installRoot": legacy_dest.canonicalize().unwrap().display().to_string(),
            "primaryAsar": legacy_dest.join("resources").join("app.asar").canonicalize().unwrap().display().to_string(),
            "exePath": legacy_dest.join("ChatGPT.exe").canonicalize().unwrap().display().to_string(),
            "registeredAt": "2026-11-20T00:00:00Z"
        }]
    });
    fs::write(
        shared_dir.join("registered-installations.json"),
        serde_json::to_vec_pretty(&legacy_registry).unwrap(),
    )
    .unwrap();
    assert!(coord.list_managed_installations().unwrap().is_empty());

    let zip_v2 = base.join("codex-v2.zip");
    build_codex_portable_zip(&zip_v2, "26.1200.2", VALID_CODEX_MAIN_JS);
    let stopped = StaticProbe(vec![]);

    // 2. Unregistered arbitrary non-empty directory is STILL strictly rejected!
    let unmanaged_err = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &unmanaged_dir,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        unmanaged_err.message.contains("非空") || unmanaged_err.message.contains("拒绝"),
        "arbitrary non-empty dir must still be refused, got: {unmanaged_err}"
    );
    assert_eq!(
        fs::read(unmanaged_dir.join("random.txt")).unwrap(),
        b"DO-NOT-TOUCH"
    );

    // 3. Verified legacy registered Store copy upgrades IN-PLACE via ZIP, backfills
    //    `ManagedInstallRecord`, AND preserves `legacy-user-note.txt`!
    let upg = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &legacy_dest,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(upg.publish.version, "26.1200.2");
    let preserved = upg
        .publish
        .preserved_user_files_dir
        .expect("legacy no-manifest Store copy upgrade must preserve user files");
    assert_eq!(
        fs::read(preserved.join("legacy-user-note.txt")).unwrap(),
        b"LEGACY-USER-KEEP"
    );
    let managed = coord.list_managed_installations().unwrap();
    assert_eq!(managed.len(), 1);
    assert_eq!(managed[0].version, "26.1200.2");
    assert!(legacy_dest
        .join(workbench::OWNED_FILES_MANIFEST_NAME)
        .is_file());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p1_store_clone_zip_upgrade_swap_crash_recovery_clears_stale_provenance_and_replays_cleanup_failure(
) {
    for historical in [false, true] {
        exercise_store_and_zip_recovery(historical);
    }
}

fn exercise_store_and_zip_recovery(historical: bool) {
    let for_restart = |path: &Path, journal: &serde_json::Value| {
        let mut wire = journal.clone();
        if historical {
            wire["schemaVersion"] = 2.into();
            wire["version"] = wire
                .as_object_mut()
                .unwrap()
                .remove("clientVersion")
                .unwrap();
            fs::write(path, serde_json::to_vec(&wire).unwrap()).unwrap();
        }
        let bytes = fs::read(path).unwrap();
        let decoded = installer::DirPublishJournal::decode(&bytes).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
        decoded
    };
    struct VerifiedStoreSource(PathBuf);
    impl electron_state::SignatureVerifier for VerifiedStoreSource {
        fn verify_installation(
            &self,
            install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            if fs::canonicalize(install_root).ok() == fs::canonicalize(&self.0).ok() {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
        fn verify_store_package_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && fs::canonicalize(package_root).ok() == fs::canonicalize(&self.0).ok()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }

    let base = fresh_base("m2_2h_swap_crash_prov_cleanup");
    let msix_src = base.join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
    let msix_app = msix_src.join("app");
    let portable_dest = base.join("portable_codex");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    // 1. Create verified official Store source with Store-resigned bindings.node + AppxBlockMap.xml.
    let mut orig_bindings = b"MZ\x90\x00".to_vec();
    orig_bindings.resize(70_000, 0x41);
    let mut resigned_bindings = orig_bindings.clone();
    resigned_bindings.extend_from_slice(&vec![0x5A; 15_664]);
    let mut b1 = AsarFixtureBuilder::new();
    b1.add_text(
        "package.json",
        r#"{"name":"openai-codex-electron","version":"26.1120.41243","codexWindowsAppContainedCore":"1"}"#,
    )
    .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
    .add_unpacked_file("node_modules/native/bindings.node", orig_bindings);
    let h1 = b1
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();
    fs::write(
        msix_app
            .join("resources")
            .join("app.asar.unpacked")
            .join("node_modules")
            .join("native")
            .join("bindings.node"),
        &resigned_bindings,
    )
    .unwrap();
    fs::write(
        msix_src.join("AppxBlockMap.xml"),
        build_appx_blockmap_xml(
            r"app\resources\app.asar.unpacked\node_modules\native\bindings.node",
            &resigned_bindings,
        ),
    )
    .unwrap();
    fs::write(
        msix_src.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1120.5083.0"/><Applications><Application Id="App" Executable="app/ChatGPT.exe"/></Applications></Package>"#,
    )
    .unwrap();
    fs::write(
        msix_app.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &h1)]),
    )
    .unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    let shared_root = SharedStateRoot::with_base_dir(base.join("shared"));
    let open_workbench = || {
        let guard = PathGuard::empty();
        guard.allow_root(&base).unwrap();
        guard
            .set_scan(
                vec![workbench::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: msix_src.clone(),
                    read_only: true,
                }],
                vec![],
            )
            .unwrap();

        OperationCoordinator::new(
            shared_root.clone(),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(codex_home.join("config.toml"))
        .with_signature_verifiers(
            workbench::SignatureVerifierRegistry::conservative().with_verifier_override(
                "codex",
                std::sync::Arc::new(VerifiedStoreSource(msix_src.clone())),
            ),
        )
    };
    let stopped = StaticProbe(vec![]);
    let (_, dest_state_dir) = shared_root.install_dir_for(&portable_dest).unwrap();
    let prov_path = electron_state::store_provenance_path_for_state_dir(&dest_state_dir);
    let marker_path = dest_state_dir.join("dir-publish.json");

    let before = open_workbench();
    let err = before
        .prepare_codex_portable_copy_with_fault(
            &msix_src,
            &portable_dest,
            &stopped,
            workbench::coordinator::PortableCopyFault::AfterRenameBeforePublishedMarker,
        )
        .unwrap_err();
    assert!(err
        .message
        .contains("AfterNewRenamedBeforeNewPublishedJournal"));
    drop(before);
    assert!(!dest_state_dir.join("portable-staging.json").exists());
    let journal: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
    assert_eq!(journal["schemaVersion"], 1);
    assert_eq!(journal["publishKind"]["kind"], "store-clone");
    assert!(journal.get("version").is_none());
    let mut damaged = journal.clone();
    damaged.as_object_mut().unwrap().remove("publishKind");
    assert!(installer::DirPublishJournal::decode(&serde_json::to_vec(&damaged).unwrap()).is_err());
    let recovered = for_restart(&marker_path, &journal);
    assert!(matches!(
        recovered.publish_kind,
        Some(installer::portable_publish::PublishKind::StoreClone { .. })
    ));
    let credential = &journal["publishKind"]["provenancePayload"]["verifiedCredential"];
    assert_eq!(
        credential["blockmapSha256"],
        tx_engine::file_sha256_hex(&portable_dest.join("AppxBlockMap.xml")).unwrap()
    );
    assert!(!prov_path.exists());
    fs::remove_file(msix_src.join("AppxBlockMap.xml")).unwrap();

    // A failed credential write must retain the journal. A new workbench must then verify
    // the already-published Store-resigned file using only the recorded authenticated payload.
    fs::create_dir(&prov_path).unwrap();
    let interrupted = open_workbench();
    assert!(interrupted
        .prepare_codex_portable_copy(&msix_src, &portable_dest, &stopped)
        .is_err());
    assert!(marker_path.is_file());
    drop(interrupted);
    fs::remove_dir(&prov_path).unwrap();
    let audit_lock = base.join("audit.jsonl.lock");
    fs::create_dir(&audit_lock).unwrap();
    let registered = open_workbench();
    assert!(registered
        .prepare_codex_portable_copy(&msix_src, &portable_dest, &stopped)
        .is_err());
    assert!(marker_path.is_file());
    let receipt_before_retry = fs::read(&prov_path).unwrap();
    let managed_before_retry =
        serde_json::to_value(registered.list_managed_installations().unwrap()).unwrap();
    let registered_before_retry = registered
        .load_registered_portable_installations_checked()
        .unwrap();
    drop(registered);
    fs::remove_dir(&audit_lock).unwrap();
    let coord = open_workbench();
    let report = coord
        .prepare_codex_portable_copy(&msix_src, &portable_dest, &stopped)
        .unwrap();
    assert_eq!(report.app_version, "26.1120.41243");
    assert_eq!(receipt_before_retry, fs::read(&prov_path).unwrap());
    assert_eq!(
        managed_before_retry,
        serde_json::to_value(coord.list_managed_installations().unwrap()).unwrap()
    );
    assert_eq!(
        registered_before_retry,
        coord
            .load_registered_portable_installations_checked()
            .unwrap()
    );
    assert!(!marker_path.exists());
    let receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(&prov_path).unwrap()).unwrap();
    assert_eq!(receipt["blockmapSha256"], credential["blockmapSha256"]);
    assert_eq!(receipt["verifiedPublisher"], credential["publisher"]);
    assert_eq!(
        coord
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "codex-portable-clone")
            .count(),
        1
    );
    let clone_id = coord.list_managed_installations().unwrap()[0]
        .install_id
        .clone();

    // 2. Upgrade Store clone to v2 ZIP, injecting crash right after directory swap and BEFORE
    //    `dir-publish.json` transitions to `NewPublished`!
    let zip_v2 = base.join("codex-v2-clean.zip");
    build_codex_portable_zip(&zip_v2, "26.1200.9", VALID_CODEX_MAIN_JS);
    let crash_err = coord
        .install_or_update_codex_portable_from_archive_with_fault(
            &zip_v2,
            &portable_dest,
            &CodexArchiveInstallOptions {
                install_id: Some(clone_id),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            None,
            &ConservativeDefaultSignatureVerifier,
            &stopped,
            workbench::DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
        )
        .unwrap_err();
    assert!(
        crash_err
            .message
            .contains("AfterNewRenamedBeforeNewPublishedJournal"),
        "{crash_err}"
    );
    assert!(marker_path.is_file());
    assert!(prov_path.is_file());

    let journal: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
    assert_eq!(journal["schemaVersion"], 1);
    assert_eq!(journal["publishKind"]["kind"], "portable-zip-upgrade");
    let resumed = for_restart(&marker_path, &journal);
    assert!(matches!(
        resumed.publish_kind,
        Some(installer::portable_publish::PublishKind::PortableZipUpgrade)
    ));
    drop(coord);
    let coord = open_workbench();
    workbench::scan::scan_all_apps(&coord, false).unwrap();

    // 2b. Verify replayable cleanup-failure handling directly: if post-publish cleanup fails,
    //     `dir-publish.json` MUST remain on disk so the subsequent recovery retries cleanly!
    {
        let lock = shared_root
            .try_acquire_lock(
                &portable_dest,
                workbench::default_flavor_id(),
                "tx-fail-clean",
                "test",
            )
            .unwrap();
        let failing_cleanup = |_lk: &electron_state::TargetLockGuard| -> Result<(), String> {
            Err("simulated transient store-provenance lock".into())
        };
        let fail_err = installer::recover_interrupted_dir_publish_under_lock_with_cleanup(
            &shared_root,
            &lock,
            &coord.audit_store,
            Some(&failing_cleanup),
        )
        .unwrap_err();
        assert!(fail_err.to_string().contains("simulated transient"));
        assert!(
            marker_path.is_file(),
            "dir-publish.json MUST remain preserved when post-publish provenance cleanup fails"
        );
        assert!(prov_path.is_file());
    }

    // 3. Now recover through the public `execute_guarded_codex_localize` entry point:
    //    MUST clear `store-provenance.json`, remove `dir-publish.json`, and localize v2 ZIP cleanly
    //    (NEVER failing with `UnknownModified` due to stale Store provenance)!
    let target = coord
        .resolve_install_target_from_asar(
            "codex",
            &portable_dest.join("resources").join("app.asar"),
        )
        .unwrap();
    let loc = coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-recover-and-localize-v2",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(loc.menu_stats.replaced_count, 3);
    assert!(!marker_path.exists(), "dir-publish.json should be cleaned");
    assert!(
        !prov_path.exists(),
        "stale store-provenance.json MUST be removed during replayable publish recovery!"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_legacy_287e3b8_store_clone_backfills_provenance_from_verified_store_or_guides_reclone()
{
    struct VerifiedLiveStore(PathBuf);
    impl electron_state::SignatureVerifier for VerifiedLiveStore {
        fn verify_installation(
            &self,
            _install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            electron_state::CodeSignatureStatus::UnsignedOrUnverified
        }
        fn verify_store_package_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && fs::canonicalize(package_root).ok() == fs::canonicalize(&self.0).ok()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }

    let base = fresh_base("m2_2h_legacy_287_backfill");
    let msix_src = base.join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
    let msix_app = msix_src.join("app");
    let legacy_clone = base.join("legacy_287e3b8_clone");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(legacy_clone.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    // Build live official Store package AND an authentic `287e3b8` clone (has copied AppxBlockMap.xml
    // and Store-resigned bindings.node, NO AppxManifest.xml, NO store-provenance.json).
    let mut orig_bindings = b"MZ\x90\x00".to_vec();
    orig_bindings.resize(70_000, 0x41);
    let mut resigned_bindings = orig_bindings.clone();
    resigned_bindings.extend_from_slice(&vec![0x5A; 15_664]);
    let mut b1 = AsarFixtureBuilder::new();
    b1.add_text(
        "package.json",
        r#"{"name":"openai-codex-electron","version":"26.1120.41243","codexWindowsAppContainedCore":"1"}"#,
    )
    .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
    .add_unpacked_file("node_modules/native/bindings.node", orig_bindings);
    let h1 = b1
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();
    let exe_bytes = build_synthetic_electron_exe(&[("app.asar", &h1)]);
    let blockmap_xml = build_appx_blockmap_xml(
        r"app\resources\app.asar.unpacked\node_modules\native\bindings.node",
        &resigned_bindings,
    );
    fs::write(
        msix_app
            .join("resources")
            .join("app.asar.unpacked")
            .join("node_modules")
            .join("native")
            .join("bindings.node"),
        &resigned_bindings,
    )
    .unwrap();
    fs::write(msix_src.join("AppxBlockMap.xml"), &blockmap_xml).unwrap();
    fs::write(
        msix_src.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1120.5083.0"/><Applications><Application Id="App" Executable="app/ChatGPT.exe"/></Applications></Package>"#,
    )
    .unwrap();
    fs::write(msix_app.join("ChatGPT.exe"), &exe_bytes).unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    // Populate the `287e3b8` clone directory WITHOUT `AppxManifest.xml` and WITHOUT `store-provenance.json`!
    fs::copy(
        msix_app.join("resources").join("app.asar"),
        legacy_clone.join("resources").join("app.asar"),
    )
    .unwrap();
    let legacy_unpacked = legacy_clone
        .join("resources")
        .join("app.asar.unpacked")
        .join("node_modules")
        .join("native");
    fs::create_dir_all(&legacy_unpacked).unwrap();
    fs::write(legacy_unpacked.join("bindings.node"), &resigned_bindings).unwrap();
    fs::write(legacy_clone.join("ChatGPT.exe"), &exe_bytes).unwrap();
    fs::write(
        legacy_clone.join("resources").join("codex.exe"),
        b"BUNDLED-CLI",
    )
    .unwrap();
    fs::write(legacy_clone.join("AppxBlockMap.xml"), &blockmap_xml).unwrap();

    let target = electron_state::InstallTargetFiles {
        app: "codex".into(),
        install_root: legacy_clone.clone(),
        primary_asar: legacy_clone.join("resources").join("app.asar"),
        secondary_asar: None,
        exe_path: Some(legacy_clone.join("ChatGPT.exe")),
        explicit_app_version: None,
    };
    let stopped = StaticProbe(vec![]);

    // Case A: WITHOUT a matching live verified official Store source, direct localize MUST reject
    //         AND return clear actionable guidance to re-clone or upgrade via ZIP!
    let guard_no_store = PathGuard::empty();
    guard_no_store.allow_root(&base).unwrap();
    guard_no_store
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: legacy_clone.clone(),
                read_only: false,
            }],
            vec![target.clone()],
        )
        .unwrap();
    let coord_no_store = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_no_store")),
        guard_no_store,
        AuditStore::open(base.join("audit_no_store.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"));
    let guidance_err = coord_no_store
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-legacy-no-store",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        guidance_err.message.contains("重新克隆") && guidance_err.message.contains("原地升级"),
        "expected actionable re-clone / ZIP upgrade guidance for unmatched legacy Store clone, got: {guidance_err}"
    );
    let (_, no_store_state) = coord_no_store
        .shared_state
        .install_dir_for(&legacy_clone)
        .unwrap();
    assert!(
        !electron_state::store_provenance_path_for_state_dir(&no_store_state).exists(),
        "unmatched legacy clone must NOT fabricate store-provenance.json"
    );

    // Case B: WITH the live verified official Store source present (identical AppxBlockMap.xml SHA-256),
    //         direct localize transparently backfills `store-provenance.json` and succeeds!
    let guard_with_store = PathGuard::empty();
    guard_with_store.allow_root(&base).unwrap();
    guard_with_store
        .set_scan(
            vec![
                workbench::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: msix_src.clone(),
                    read_only: true,
                },
                workbench::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: legacy_clone.clone(),
                    read_only: false,
                },
            ],
            vec![target.clone()],
        )
        .unwrap();
    let coord_with_store = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_with_store")),
        guard_with_store,
        AuditStore::open(base.join("audit_with_store.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"))
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("codex", std::sync::Arc::new(VerifiedLiveStore(msix_src))),
    );
    let loc = coord_with_store
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-legacy-backfill-ok",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(loc.menu_stats.replaced_count, 3);
    let (_, with_store_state) = coord_with_store
        .shared_state
        .install_dir_for(&legacy_clone)
        .unwrap();
    let prov_path = electron_state::store_provenance_path_for_state_dir(&with_store_state);
    assert!(
        prov_path.is_file(),
        "verified live Store match must backfill out-of-band store-provenance.json"
    );

    // Case C: Simulate a `287e3b8` localized Store clone that already has an original backup set
    //         but lacks `store-provenance.json`:
    //         1) Read-only `has_compatible_backup` MUST return `Ok(true)` WITHOUT writing provenance
    //            so the desktop UI Restore button stays enabled!
    //         2) `execute_guarded_codex_restore` MUST transparently backfill `store-provenance.json`
    //            and restore `app.asar` byte-identically to the original Store package!
    fs::remove_file(&prov_path).unwrap();
    assert!(!prov_path.exists());
    let has_backup = coord_with_store
        .has_compatible_backup(&target, &ConservativeDefaultSignatureVerifier)
        .unwrap();
    assert!(
        has_backup,
        "read-only has_compatible_backup MUST return true for legacy 287e3b8 Store clone with matching live Store package"
    );
    assert!(
        !prov_path.exists(),
        "read-only has_compatible_backup MUST NOT write store-provenance.json"
    );
    let orig_store_asar = fs::read(msix_app.join("resources").join("app.asar")).unwrap();
    coord_with_store
        .execute_guarded_codex_restore(
            &target,
            "tx-legacy-restore-backfill",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert!(
        prov_path.is_file(),
        "execute_guarded_codex_restore MUST backfill store-provenance.json for legacy 287e3b8 Store clone"
    );
    assert_eq!(
        fs::read(&target.primary_asar).unwrap(),
        orig_store_asar,
        "restored legacy 287e3b8 Store clone app.asar must match original Store app.asar byte-for-byte"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_install_root_terminal_wal_audit_replay_holds_finishing_quit_block() {
    let base = fresh_base("m2_2h_install_wal_finishing_guard");
    let portable_dir = base.join("codex-portable");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(portable_dir.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    let mut b = AsarFixtureBuilder::new();
    b.with_package_version("openai-codex-electron", "1.5.0")
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
    let h = b
        .write_to_disk(&portable_dir.join("resources").join("app.asar"))
        .unwrap();
    fs::write(
        portable_dir.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &h)]),
    )
    .unwrap();
    fs::write(
        portable_dir.join("resources").join("codex.exe"),
        b"BUNDLED-CLI",
    )
    .unwrap();

    let target = electron_state::InstallTargetFiles {
        app: "codex".into(),
        install_root: portable_dir.clone(),
        primary_asar: portable_dir.join("resources").join("app.asar"),
        secondary_asar: None,
        exe_path: Some(portable_dir.join("ChatGPT.exe")),
        explicit_app_version: None,
    };
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: portable_dir.clone(),
                read_only: false,
            }],
            vec![target.clone()],
        )
        .unwrap();

    let shared_root = SharedStateRoot::with_base_dir(base.join("shared"));
    let coord = OperationCoordinator::new(
        shared_root.clone(),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"));
    let stopped = StaticProbe(vec![]);

    // 1. Crash localize right AFTER commit and BEFORE audit persistence, leaving a terminal
    //    `Committed` WAL with `audit_committed == false` on the install root!
    let crash = tx_engine::fault_injection::with(
        electron_state::CrashPoint::AfterTerminalBeforeAudit,
        || {
            coord.execute_guarded_codex_localize(
                &target,
                &workbench::coordinator::CodexLocalizeOptions::default(),
                "tx-crash-before-audit",
                &ConservativeDefaultSignatureVerifier,
                &stopped,
            )
        },
    )
    .unwrap_err();
    assert!(crash.message.contains("AfterTerminalBeforeAudit"));

    let (_, install_state_dir) = shared_root.install_dir_for(&portable_dir).unwrap();
    let pending = tx_engine::discover_pending_journals_readonly(&install_state_dir).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, tx_engine::TxState::Committed);
    assert!(!pending[0].audit_committed);

    // 2. Attach phase observer and run the next localize attempt: install-root terminal WAL
    //    finalization MUST arm `OperationPhase::Finishing` + `QuitPolicy::Block` while
    //    `audit_committed` is still `false`, and only release AFTER the journal is finalized!
    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(
        Option<String>,
        workbench::OperationPhase,
        bool,
        Vec<(tx_engine::TxState, bool)>,
    )>::new()));
    let obs_clone = std::sync::Arc::clone(&observed);
    let state_for_obs = install_state_dir.clone();
    coord.operation_tracker.set_phase_observer(Some(
        move |snap: &workbench::ActiveOperationSnapshot, policy: &workbench::QuitPolicy| {
            let wal_summary = tx_engine::discover_pending_journals_readonly(&state_for_obs)
                .unwrap_or_default()
                .into_iter()
                .map(|j| (j.state, j.audit_committed))
                .collect();
            let is_blocked = matches!(policy, workbench::QuitPolicy::Block { .. });
            obs_clone.lock().unwrap().push((
                snap.operation_kind.clone(),
                snap.phase,
                is_blocked,
                wal_summary,
            ));
        },
    ));

    coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-replay-install-audit",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    coord
        .operation_tracker
        .set_phase_observer::<fn(&workbench::ActiveOperationSnapshot, &workbench::QuitPolicy)>(
            None,
        );

    let events = observed.lock().unwrap();
    let enter_idx = events
        .iter()
        .position(|(kind, phase, blocked, wal)| {
            kind.as_deref() == Some("codex-install-wal-finalize")
                && *phase == workbench::OperationPhase::Finishing
                && *blocked
                && wal.contains(&(tx_engine::TxState::Committed, false))
        })
        .expect("install-root terminal WAL finalization MUST arm OperationPhase::Finishing + QuitPolicy::Block BEFORE audit replay completes");
    let after_exit = events
        .iter()
        .skip(enter_idx + 1)
        .find(|(kind, _, _, _)| kind.as_deref() != Some("codex-install-wal-finalize"))
        .expect("install-root WAL finalization guard must exit after finalization completes");
    assert!(
        after_exit.3.is_empty(),
        "QuitPolicy::Block for install-root terminal WAL finalization must stay held until pending journal clears, observed: {:?}",
        *events
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&install_state_dir)
            .unwrap()
            .is_empty()
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_legacy_287e3b8_store_clone_recovers_via_registered_install_location_when_parent_unenumerable(
) {
    struct RegisteredOnlyStoreVerifier(PathBuf);
    impl electron_state::SignatureVerifier for RegisteredOnlyStoreVerifier {
        fn verify_installation(
            &self,
            _install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            electron_state::CodeSignatureStatus::UnsignedOrUnverified
        }
        fn verify_store_package_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && fs::canonicalize(package_root).ok() == fs::canonicalize(&self.0).ok()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
        fn discover_store_package_roots(&self, expected_package_name: &str) -> Vec<PathBuf> {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex") {
                vec![self.0.clone()]
            } else {
                Vec::new()
            }
        }
    }

    let base = fresh_base("m2_2h_reg_install_loc_unenumerable");
    // Store package lives under a hidden directory NOT registered in PathGuard and NOT in WindowsApps
    // (simulating standard Windows user where `read_dir(WindowsApps)` returns Access Denied while
    // `Get-AppxPackage` still returns the directly readable `InstallLocation`).
    let msix_src = base
        .join("opaque_parent")
        .join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
    let msix_app = msix_src.join("app");
    let legacy_clone = base.join("default_portable_clone");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(legacy_clone.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    let mut orig_bindings = b"MZ\x90\x00".to_vec();
    orig_bindings.resize(70_000, 0x41);
    let mut resigned_bindings = orig_bindings.clone();
    resigned_bindings.extend_from_slice(&vec![0x5A; 15_664]);
    let mut b1 = AsarFixtureBuilder::new();
    b1.add_text(
        "package.json",
        r#"{"name":"openai-codex-electron","version":"26.1120.41243","codexWindowsAppContainedCore":"1"}"#,
    )
    .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
    .add_unpacked_file("node_modules/native/bindings.node", orig_bindings);
    let h1 = b1
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();
    let exe_bytes = build_synthetic_electron_exe(&[("app.asar", &h1)]);
    let blockmap_xml = build_appx_blockmap_xml(
        r"app\resources\app.asar.unpacked\node_modules\native\bindings.node",
        &resigned_bindings,
    );
    fs::write(
        msix_app
            .join("resources")
            .join("app.asar.unpacked")
            .join("node_modules")
            .join("native")
            .join("bindings.node"),
        &resigned_bindings,
    )
    .unwrap();
    fs::write(msix_src.join("AppxBlockMap.xml"), &blockmap_xml).unwrap();
    fs::write(
        msix_src.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1120.5083.0"/><Applications><Application Id="App" Executable="app/ChatGPT.exe"/></Applications></Package>"#,
    )
    .unwrap();
    fs::write(msix_app.join("ChatGPT.exe"), &exe_bytes).unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    // Populate the `287e3b8` clone directory WITHOUT `store-provenance.json`.
    let orig_store_asar = fs::read(msix_app.join("resources").join("app.asar")).unwrap();
    fs::write(
        legacy_clone.join("resources").join("app.asar"),
        &orig_store_asar,
    )
    .unwrap();
    let legacy_unpacked = legacy_clone
        .join("resources")
        .join("app.asar.unpacked")
        .join("node_modules")
        .join("native");
    fs::create_dir_all(&legacy_unpacked).unwrap();
    fs::write(legacy_unpacked.join("bindings.node"), &resigned_bindings).unwrap();
    fs::write(legacy_clone.join("ChatGPT.exe"), &exe_bytes).unwrap();
    fs::write(
        legacy_clone.join("resources").join("codex.exe"),
        b"BUNDLED-CLI",
    )
    .unwrap();
    fs::write(legacy_clone.join("AppxBlockMap.xml"), &blockmap_xml).unwrap();

    let target = electron_state::InstallTargetFiles {
        app: "codex".into(),
        install_root: legacy_clone.clone(),
        primary_asar: legacy_clone.join("resources").join("app.asar"),
        secondary_asar: None,
        exe_path: Some(legacy_clone.join("ChatGPT.exe")),
        explicit_app_version: None,
    };
    let stopped = StaticProbe(vec![]);

    // PathGuard knows ONLY the portable clone (NOT `msix_src`!), simulating a default portable
    // installation on a host where `WindowsApps` parent enumeration fails!
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: legacy_clone.clone(),
                read_only: false,
            }],
            vec![target.clone()],
        )
        .unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"))
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative().with_verifier_override(
            "codex",
            std::sync::Arc::new(RegisteredOnlyStoreVerifier(msix_src)),
        ),
    );

    // 1. Localize discovers the registered Store InstallLocation, backfills provenance, creates backup.
    let loc = coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-reg-only-loc",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(loc.menu_stats.replaced_count, 3);

    // 2. Remove `store-provenance.json` to simulate a `287e3b8` localized clone with backup but no provenance.
    let (_, state_dir) = coord.shared_state.install_dir_for(&legacy_clone).unwrap();
    let prov_path = electron_state::store_provenance_path_for_state_dir(&state_dir);
    fs::remove_file(&prov_path).unwrap();

    // Read-only `has_compatible_backup` MUST find the registered InstallLocation and return `Ok(true)`
    // WITHOUT writing `store-provenance.json`!
    assert!(coord
        .has_compatible_backup(&target, &ConservativeDefaultSignatureVerifier)
        .unwrap());
    assert!(!prov_path.exists());

    // First restore MUST backfill `store-provenance.json` and restore original Store `app.asar` byte-for-byte!
    coord
        .execute_guarded_codex_restore(
            &target,
            "tx-reg-only-rst",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert!(prov_path.is_file());
    assert_eq!(fs::read(&target.primary_asar).unwrap(), orig_store_asar);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_zip_upgrade_preflight_wal_audit_replay_holds_finishing_quit_block() {
    let base = fresh_base("m2_2h_zip_upgrade_wal_finishing_guard");
    let portable_dir = base.join("codex-portable");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    let zip_v1 = base.join("codex-v1.zip");
    let zip_v2 = base.join("codex-v2.zip");
    build_codex_portable_zip(&zip_v1, "1.5.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_v2, "1.6.0", VALID_CODEX_MAIN_JS);

    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    let shared_root = SharedStateRoot::with_base_dir(base.join("shared"));
    let coord = OperationCoordinator::new(
        shared_root.clone(),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"));
    let stopped = StaticProbe(vec![]);

    // 1. Install v1 without auto-localize, then crash localize at `AfterTerminalBeforeAudit`
    //    so a `Committed` + `audit_committed=false` WAL sits on the install root.
    let v1 = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &portable_dir,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    let target = coord
        .resolve_install_target_from_asar("codex", Path::new(&v1.asar_path))
        .unwrap();
    let crash = tx_engine::fault_injection::with(
        electron_state::CrashPoint::AfterTerminalBeforeAudit,
        || {
            coord.execute_guarded_codex_localize(
                &target,
                &workbench::coordinator::CodexLocalizeOptions::default(),
                "tx-crash-before-upgrade-preflight",
                &ConservativeDefaultSignatureVerifier,
                &stopped,
            )
        },
    )
    .unwrap_err();
    assert!(crash.message.contains("AfterTerminalBeforeAudit"));

    let (_, install_state_dir) = shared_root.install_dir_for(&portable_dir).unwrap();
    let pending = tx_engine::discover_pending_journals_readonly(&install_state_dir).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, tx_engine::TxState::Committed);
    assert!(!pending[0].audit_committed);

    // 2. Attach phase observer and run a normal ZIP upgrade: the preflight terminal WAL audit
    //    replay MUST enter `OperationPhase::Finishing` + `QuitPolicy::Block` (NOT `Idle / Allow`)
    //    while `audit_committed == false` and release only after the journal clears!
    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(
        Option<String>,
        workbench::OperationPhase,
        bool,
        Vec<(tx_engine::TxState, bool)>,
    )>::new()));
    let obs_clone = std::sync::Arc::clone(&observed);
    let state_for_obs = install_state_dir.clone();
    coord.operation_tracker.set_phase_observer(Some(
        move |snap: &workbench::ActiveOperationSnapshot, policy: &workbench::QuitPolicy| {
            let wal_summary = tx_engine::discover_pending_journals_readonly(&state_for_obs)
                .unwrap_or_default()
                .into_iter()
                .map(|j| (j.state, j.audit_committed))
                .collect();
            let is_blocked = matches!(policy, workbench::QuitPolicy::Block { .. });
            obs_clone.lock().unwrap().push((
                snap.operation_kind.clone(),
                snap.phase,
                is_blocked,
                wal_summary,
            ));
        },
    ));

    coord
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &portable_dir,
            &CodexArchiveInstallOptions {
                install_id: Some(v1.publish.install_id),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    coord
        .operation_tracker
        .set_phase_observer::<fn(&workbench::ActiveOperationSnapshot, &workbench::QuitPolicy)>(
            None,
        );

    let events = observed.lock().unwrap();
    let enter_idx = events
        .iter()
        .position(|(kind, phase, blocked, wal)| {
            kind.as_deref() == Some("install-wal-finalize")
                && *phase == workbench::OperationPhase::Finishing
                && *blocked
                && wal.contains(&(tx_engine::TxState::Committed, false))
        })
        .expect("ZIP upgrade preflight terminal WAL finalization MUST arm OperationPhase::Finishing + QuitPolicy::Block BEFORE audit replay completes");
    let after_exit = events
        .iter()
        .skip(enter_idx + 1)
        .find(|(kind, _, _, _)| kind.as_deref() != Some("install-wal-finalize"))
        .expect(
            "ZIP upgrade preflight WAL finalization guard must exit after finalization completes",
        );
    assert!(
        after_exit.3.is_empty(),
        "QuitPolicy::Block for ZIP upgrade preflight WAL finalization must stay held until pending journal clears, observed: {:?}",
        *events
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&install_state_dir)
            .unwrap()
            .is_empty()
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn official_codex_opc_msix_archive_install_persists_provenance_recovers_and_clears_on_plain_zip() {
    use std::collections::BTreeMap;

    fn base64_std(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
            let triple = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((triple >> 6) & 0x3F) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(triple & 0x3F) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    fn sha256_b64(bytes: &[u8]) -> String {
        let hex = tx_engine::sha256_hex(bytes);
        let mut raw = [0u8; 32];
        for (i, chunk) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            raw[i] = u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap();
        }
        base64_std(&raw)
    }

    struct VerifiedMsixArchiveVerifier;
    impl SignatureVerifier for VerifiedMsixArchiveVerifier {
        fn verify_installation(
            &self,
            _install_root: &Path,
            exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            if exe_path.is_some_and(Path::is_file) {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official (CN=OpenAI OpCo, LLC)".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }

        fn verify_extracted_msix_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && package_root.join("AppxManifest.xml").is_file()
                && package_root.join("AppxBlockMap.xml").is_file()
                && package_root.join("AppxSignature.p7x").is_file()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official (CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B)"
                        .into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }

    let base = fresh_base("official_codex_opc_msix");
    let dest_root = base.join("apps").join("codex");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    // Build synthetic Codex 26.1209.21055 MSIX:
    // - OPC percent-encoded `@worklouder` & `@serialport`
    // - Store-resigned PE `bindings.node` (+15,664 bytes Authenticode tail vs ASAR metadata)
    // - `AppxManifest.xml` pointing to `app/ChatGPT.exe` + `app/resources/codex.exe`
    let orig_bindings_pe = {
        let mut v = vec![0x90u8; 4096];
        v[0] = b'M';
        v[1] = b'Z';
        v
    };
    let mut store_signed_bindings_pe = orig_bindings_pe.clone();
    store_signed_bindings_pe.extend(std::iter::repeat_n(0xA5u8, 15_664));

    let mut asar_builder = AsarFixtureBuilder::new();
    asar_builder
        .add_text(
            "package.json",
            r#"{"name":"codex-desktop","version":"26.1209.21055","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
        .add_unpacked_file(
            "node_modules/@worklouder/device-kit-oai/node_modules/@serialport/bindings-cpp/build/Release/bindings.node",
            orig_bindings_pe,
        );
    let (asar_bytes, header_sha) = asar_builder.build_bytes().unwrap();
    let chatgpt_exe = build_synthetic_electron_exe(&[("app.asar", &header_sha)]);
    let cpu = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let manifest_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<Package><Identity Name="OpenAI.Codex" Version="26.1201.5006.0" ProcessorArchitecture="{cpu}" Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" /><Applications><Application Id="App" Executable="app/ChatGPT.exe" /></Applications></Package>"#
    );
    let blockmap_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<BlockMap xmlns="http://schemas.microsoft.com/appx/2010/blockmap" HashMethod="http://www.w3.org/2001/04/xmlenc#sha256">
  <File Name="AppxManifest.xml" Size="{}" LfhSize="46"><Block Hash="{}"/></File>
  <File Name="app\resources\app.asar.unpacked\node_modules\@worklouder\device-kit-oai\node_modules\@serialport\bindings-cpp\build\Release\bindings.node" Size="{}" LfhSize="175"><Block Hash="{}"/></File>
</BlockMap>"#,
        manifest_xml.len(),
        sha256_b64(manifest_xml.as_bytes()),
        store_signed_bindings_pe.len(),
        sha256_b64(&store_signed_bindings_pe),
    );
    let expected_bm_sha = tx_engine::sha256_hex(blockmap_xml.as_bytes());

    let mut msix_entries = BTreeMap::new();
    msix_entries.insert("[Content_Types].xml".into(), b"<Types/>".to_vec());
    msix_entries.insert("AppxManifest.xml".into(), manifest_xml.as_bytes().to_vec());
    msix_entries.insert("AppxBlockMap.xml".into(), blockmap_xml.as_bytes().to_vec());
    msix_entries.insert("AppxSignature.p7x".into(), b"PKCX-TEST-SIGNATURE".to_vec());
    msix_entries.insert("app/ChatGPT.exe".into(), chatgpt_exe);
    msix_entries.insert("app/Codex.exe".into(), b"20KB-AUX-SHIM".to_vec());
    msix_entries.insert("app/resources/codex.exe".into(), b"BUNDLED-CLI".to_vec());
    msix_entries.insert("app/resources/app.asar".into(), asar_bytes.clone());
    msix_entries.insert(
        "app/resources/app.asar.unpacked/node_modules/%40worklouder/device-kit-oai/node_modules/%40serialport/bindings-cpp/build/Release/bindings.node".into(),
        store_signed_bindings_pe,
    );
    let msix_path = base.join("codex-desktop-26.1209.21055-windows-x64.msix");
    fs::write(
        &msix_path,
        installer::build_zip_from_files(&msix_entries).unwrap(),
    )
    .unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    let shared_root = SharedStateRoot::with_base_dir(base.join("shared"));
    let coord = OperationCoordinator::new(
        shared_root.clone(),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"))
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("codex", std::sync::Arc::new(VerifiedMsixArchiveVerifier)),
    );
    let stopped = StaticProbe(vec![]);

    // 1. Forged / unverified MSIX (verifier refuses `verify_extracted_msix_provenance`) MUST fail
    //    on the grown PE binary and NEVER persist `store-provenance.json`!
    let forged_err = coord
        .install_or_update_codex_portable_from_archive(
            &msix_path,
            &dest_root,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        forged_err.message.contains("size mismatch")
            || forged_err.message.contains("不是有效的 Codex"),
        "expected PE size mismatch rejection without verified MSIX provenance, got: {forged_err}"
    );
    let (_, state_dir) = shared_root.install_dir_for(&dest_root).unwrap();
    let prov_path = electron_state::store_provenance_path_for_state_dir(&state_dir);
    assert!(!prov_path.exists());
    assert!(!dest_root.exists());

    // 2. Authenticated MSIX with crash right after rename (`AfterNewRenamedBeforeNewPublishedJournal`)
    //    leaves `dir-publish.json` carrying `verified_store_credential`; retrying replays
    //    `msix_provenance_finalize`, persists `store-provenance.json`, detects `26.1209.21055`,
    //    classifies `VerifiedOfficialBaseline`, and auto-localizes!
    let crash_err = coord
        .install_or_update_codex_portable_from_archive_with_fault(
            &msix_path,
            &dest_root,
            &CodexArchiveInstallOptions::default(),
            None,
            &VerifiedMsixArchiveVerifier,
            &stopped,
            installer::DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
        )
        .unwrap_err();
    assert!(crash_err
        .message
        .contains("AfterNewRenamedBeforeNewPublishedJournal"));
    assert!(state_dir.join("dir-publish.json").is_file());
    assert!(!prov_path.exists());

    let installed = coord
        .install_or_update_codex_portable_from_archive(
            &msix_path,
            &dest_root,
            &CodexArchiveInstallOptions::default(),
            &VerifiedMsixArchiveVerifier,
            &stopped,
        )
        .unwrap();
    assert!(installed.publish.recovered_from_interrupted_publish);
    assert_eq!(installed.detected_version, "26.1209.21055");
    assert_eq!(
        installed.baseline_state_after_publish,
        InstallBaselineState::VerifiedOfficialBaseline
    );
    assert_eq!(
        installed.relocalize_status,
        workbench::coordinator::RelocalizeHandoffStatus::Applied
    );
    assert!(prov_path.is_file());
    let prov: electron_state::StoreProvenanceRecord =
        serde_json::from_slice(&fs::read(&prov_path).unwrap()).unwrap();
    assert_eq!(prov.blockmap_sha256, expected_bm_sha);
    assert!(dest_root
        .join("app/resources/app.asar.unpacked/node_modules/@worklouder/device-kit-oai/node_modules/@serialport/bindings-cpp/build/Release/bindings.node")
        .is_file());
    assert!(!dest_root
        .join("app/resources/app.asar.unpacked/node_modules/%40worklouder")
        .exists());

    // 3. Subsequent restore succeeds cleanly using persisted `store-provenance.json`.
    let target = coord
        .resolve_install_target_from_asar("codex", Path::new(&installed.asar_path))
        .unwrap();
    coord
        .execute_guarded_codex_restore(
            &target,
            "tx-msix-restore",
            &VerifiedMsixArchiveVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(fs::read(&target.primary_asar).unwrap(), asar_bytes);

    // 4. Upgrading to a plain non-MSIX portable ZIP MUST clear stale `store-provenance.json`.
    let plain_zip = base.join("codex-plain-26.1210.0.zip");
    build_codex_portable_zip(&plain_zip, "26.1210.0", VALID_CODEX_MAIN_JS);
    let plain_res = coord
        .install_or_update_codex_portable_from_archive(
            &plain_zip,
            &dest_root,
            &CodexArchiveInstallOptions {
                install_id: Some(installed.publish.install_id),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &VerifiedMsixArchiveVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(plain_res.detected_version, "26.1210.0");
    assert!(
        !prov_path.exists(),
        "upgrading from MSIX to plain portable ZIP MUST clear stale store-provenance.json"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
#[ignore = "Set CCA_LIVE_CODEX_MSIX to a local official Codex .msix file to run live production verification in an isolated temp dir"]
fn live_official_codex_msix_end_to_end_install_localize_and_restore() {
    let msix_path = PathBuf::from(
        std::env::var("CCA_LIVE_CODEX_MSIX")
            .expect("CCA_LIVE_CODEX_MSIX env var must point to a local official Codex .msix"),
    );
    assert!(
        msix_path.is_file(),
        "MSIX not found: {}",
        msix_path.display()
    );

    // Also release the extracted package and backups on a failed assertion.
    let temp = tempfile::Builder::new()
        .prefix("cca-msix-")
        .tempdir()
        .unwrap();
    let base = temp.path();
    let dest_root = base.join("Apps").join("codex");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(base).unwrap();
    let shared_root = SharedStateRoot::with_base_dir(base.join("shared"));
    let coord = OperationCoordinator::new(
        shared_root.clone(),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"))
    .with_signature_verifiers(workbench::SignatureVerifierRegistry::production());
    let prod_verifier = coord.signature_verifier_for("codex");
    let stopped = StaticProbe(vec![]);

    let res = coord
        .install_or_update_codex_portable_from_archive(
            &msix_path,
            &dest_root,
            &CodexArchiveInstallOptions {
                auto_relocalize: true,
                ..CodexArchiveInstallOptions::default()
            },
            prod_verifier.as_ref(),
            &stopped,
        )
        .expect("live official Codex MSIX install + auto-localize must succeed end-to-end");

    eprintln!(
        "LIVE MSIX RESULT: version={}, baseline={:?}, relocalize={:?}, detail={}",
        res.detected_version,
        res.baseline_state_after_publish,
        res.relocalize_status,
        res.relocalize_detail
    );
    assert_eq!(
        res.baseline_state_after_publish,
        InstallBaselineState::VerifiedOfficialBaseline
    );
    let (_, state_dir) = shared_root.install_dir_for(&dest_root).unwrap();
    assert!(electron_state::store_provenance_path_for_state_dir(&state_dir).is_file());
    assert!(dest_root
        .join("app/resources/app.asar.unpacked/node_modules/@worklouder/device-kit-oai/node_modules/@serialport/bindings-cpp/build/Release/bindings.node")
        .is_file());

    assert_eq!(res.relocalize_status, RelocalizeHandoffStatus::Applied);
    let language = res.localize_result.as_ref().unwrap();
    assert!(fs::read_to_string(codex_home.join("config.toml"))
        .unwrap()
        .contains("localeOverride = \"zh-CN\""));
    assert!(
        language.menu_stats.replaced_count > 0
            || language.i18n_gate.status != adapter_codex::I18nGateStatus::Missing,
        "no menu or renderer change for a clean official package"
    );
    let original = load_active_backup(&shared_root.backups_dir_for(&state_dir))
        .unwrap()
        .expect("auto-localization must create a backup");
    if let Some(native) = std::env::var_os("CCA_LIVE_CODEX_SIDEBAR_DLL") {
        exercise_localized_msix_sidebar(&coord, Path::new(&res.asar_path), Path::new(&native));
    }
    {
        let target = coord
            .resolve_install_target_from_asar("codex", Path::new(&res.asar_path))
            .unwrap();
        coord
            .execute_guarded_codex_restore(
                &target,
                "tx-live-msix-restore",
                prod_verifier.as_ref(),
                &stopped,
            )
            .expect("restore on live official Codex MSIX must succeed");
    }
    assert!(original.files.len() >= 2);
    for file in original.files {
        assert_eq!(
            tx_engine::file_sha256_hex(&dest_root.join(&file.relative_path)).unwrap(),
            file.original_sha256,
            "restored file differs from original: {}",
            file.relative_path
        );
        eprintln!("RESTORED {} {}", file.relative_path, file.original_sha256);
    }
}

// Optional because the native bridge is produced separately by the desktop build.
// Operate only on the isolated, registered MSIX copy and never launch the client.
fn exercise_localized_msix_sidebar(coord: &OperationCoordinator, asar: &Path, native: &Path) {
    use adapter_codex::account_portal::{
        has_account_sidebar, inspect_sidebar_layout, CODEX_ACCOUNT_PORTAL_MAIN_CJS,
        CODEX_SIDEBAR_PRELOAD_ENTRY,
    };
    use workbench::{AccountSidebarAssets, AccountSidebarPolicy, CodexAccountSidebarAction};

    let native = fs::read(native).unwrap();
    assert!(native.starts_with(b"MZ"));
    let assets = AccountSidebarAssets {
        main: CODEX_ACCOUNT_PORTAL_MAIN_CJS,
        preload: include_bytes!("../../../adapters/codex/src/account_portal/preload.js"),
        route_switch: Some((
            include_bytes!("../../../adapters/codex/src/account_portal/route-switch.cjs"),
            &native,
        )),
    };
    let policy = AccountSidebarPolicy::configured_balance(
        "https://gateway.example.com/v1/usage",
        "https://gateway.example.com/v1/models",
        60,
        60,
        workbench::AccountSidebarBalanceFormat::CnyUsage,
        false,
    )
    .unwrap()
    .with_windows_menu()
    .with_branding("Fixture API", None, None)
    .unwrap()
    .with_route_switch("test", false, ["gateway.example.com".to_owned()]);
    let launcher = coord
        .resolve_install_target_from_asar("codex", asar)
        .unwrap()
        .exe_path
        .unwrap();
    let layout = inspect_sidebar_layout(asar).unwrap();
    let scripts = |archive: &Path| {
        let parsed = asar_core::open_header(archive).unwrap();
        [layout.main_chunk.as_str(), CODEX_SIDEBAR_PRELOAD_ENTRY]
            .map(|entry| parsed.read_entry_bytes(entry).unwrap())
    };
    let localized = scripts(asar);
    assert!(!has_account_sidebar(asar).unwrap());
    use CodexAccountSidebarAction::{Install, Remove};
    // A plugin update must replace the earlier payload without an uninstall,
    // and a subsequent removal must preserve the localized client.
    let mut prior_preload = assets.preload.to_vec();
    prior_preload.extend_from_slice(b"\n/* fixture-previous-release */");
    for (step, action) in [Install, Install, Remove, Install].into_iter().enumerate() {
        let assets = if step == 0 {
            AccountSidebarAssets {
                preload: &prior_preload,
                ..assets
            }
        } else {
            assets
        };
        let installing = action == Install;
        let preview = coord
            .preview_codex_account_sidebar(asar, action, installing.then_some(&policy))
            .unwrap();
        coord
            .apply_codex_account_sidebar(
                asar,
                action,
                &preview.confirmation,
                installing.then_some((&policy, assets)),
                &StaticProbe(vec![]),
            )
            .unwrap();
        assert_eq!(has_account_sidebar(asar).unwrap(), installing);
        assert_eq!(
            asar_core::integrity::read_embedded_asar_hash_file(&launcher, "app.asar").unwrap(),
            asar_core::open_header(asar).unwrap().header_sha256()
        );
        if installing {
            let js = asar_core::open_header(asar)
                .unwrap()
                .read_entry_utf8(&layout.main_chunk)
                .unwrap();
            assert!(js.contains("https://gateway.example.com/v1/usage"));
            assert!(js.contains("cnyUsage"));
            assert!(js.contains("Fixture API"));
            let preload = asar_core::open_header(asar)
                .unwrap()
                .read_entry_utf8(CODEX_SIDEBAR_PRELOAD_ENTRY)
                .unwrap();
            assert_eq!(preload.contains("fixture-previous-release"), step == 0);
            assert_eq!(
                preload
                    .matches("function createCcaUnifiedPortalWidget(")
                    .count(),
                1
            );
        } else {
            assert!(
                scripts(asar) == localized,
                "removal changed localized scripts"
            );
        }
        eprintln!("CODEX_SIDEBAR {action:?} OK {}", layout.version);
    }
}
