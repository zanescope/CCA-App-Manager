use super::*;

#[test]
fn slice_1b_preflight_cancel_is_clean_and_publish_finishes_despite_late_and_stale_requests() {
    use std::sync::{Arc, Mutex};
    use workbench::{CancelOutcome, OperationPhase};
    let root = fresh_base("slice1b-cancel");
    let dest = root.join("apps").join("codex");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let archive = root.join("release.zip");
    build_codex_portable_zip(&archive, "1.0.0", VALID_CODEX_MAIN_JS);
    let paths = PathGuard::empty();
    paths.allow_root(dest.parent().unwrap()).unwrap();
    let coordinator = Arc::new(OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        paths,
        AuditStore::open(root.join("audit.jsonl")),
        workbench::default_flavor_id(),
    ));
    let install = || {
        coordinator.install_or_update_codex_portable_from_archive(
            &archive,
            &dest,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..Default::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &StaticProbe(vec![]),
        )
    };
    let weak = Arc::downgrade(&coordinator);
    let cancelled_id = Arc::new(Mutex::new(String::new()));
    let remember = cancelled_id.clone();
    coordinator
        .operation_tracker
        .set_progress_observer(move |event| {
            if event.phase == OperationPhase::Preparing && event.cancellable {
                *remember.lock().unwrap() = event.operation_id.clone();
                assert_eq!(
                    weak.upgrade()
                        .unwrap()
                        .operation_tracker
                        .cancel(&event.operation_id),
                    CancelOutcome::Accepted
                );
            }
        });
    assert_eq!(
        install().unwrap_err().code,
        workbench::ErrorCode::OperationCancelled
    );
    assert!(!dest.exists());
    assert!(!root.join("state/import-staging").exists());
    assert!(coordinator.list_managed_installations().unwrap().is_empty());
    assert!(coordinator.audit_store.list().unwrap().is_empty());

    let weak = Arc::downgrade(&coordinator);
    let phases = Arc::new(Mutex::new(Vec::new()));
    let seen = phases.clone();
    coordinator
        .operation_tracker
        .set_progress_observer(move |event| {
            if event.operation_kind != "codex-archive-install" {
                return;
            }
            let coord = weak.upgrade().unwrap();
            assert_eq!(
                coord
                    .operation_tracker
                    .cancel(&cancelled_id.lock().unwrap()),
                CancelOutcome::NotActive
            );
            if event.phase.is_point_of_no_return() {
                assert_eq!(
                    coord.operation_tracker.cancel(&event.operation_id),
                    CancelOutcome::PastBoundary
                );
                seen.lock().unwrap().push(event.phase);
            }
        });
    assert_eq!(install().unwrap().detected_version, "1.0.0");
    assert_eq!(
        *phases.lock().unwrap(),
        vec![OperationPhase::Committing, OperationPhase::Finishing]
    );
    assert_eq!(coordinator.list_managed_installations().unwrap().len(), 1);
    assert_eq!(
        coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-install")
            .count(),
        1
    );
}

#[test]
fn p1_a_workbench_upgrade_refuses_codex_home_same_root_and_nested() {
    let base = fresh_base("p1a_wb_upgrade");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    let zip_v2 = downloads.join("codex-2.0.0.zip");
    build_codex_portable_zip(&zip_v1, "1.0.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_v2, "2.0.0", VALID_CODEX_MAIN_JS);

    let dest = apps_dir.join("codex-portable");
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let probe = StaticProbe(vec![]);

    // 1. Fresh install v1.0.0 (initially without codex_home inside dest)
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            workbench::default_flavor_id(),
        );
        coordinator
            .install_or_update_codex_portable_from_archive(
                &zip_v1,
                &dest,
                &CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..CodexArchiveInstallOptions::default()
                },
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();
    }

    let orig_exe = fs::read(dest.join("Codex.exe")).unwrap();
    let orig_asar = fs::read(dest.join("resources/app.asar")).unwrap();

    // 2. Seed user config & chat DB directly inside `dest` (same root) AND inside `dest/user_home` (nested)
    let same_root_cfg = dest.join("config.toml");
    let nested_home = dest.join("user_home");
    fs::create_dir_all(&nested_home).unwrap();
    let nested_cfg = nested_home.join("config.toml");
    let nested_chats = nested_home.join("state_5.sqlite");
    fs::write(&same_root_cfg, b"model = \"same-root\"\n").unwrap();
    fs::write(&nested_cfg, b"model = \"nested\"\n").unwrap();
    fs::write(&nested_chats, b"NESTED-SQLITE-CHATS").unwrap();

    // 3. Upgrade with CODEX_HOME == dest MUST be refused
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(same_root_cfg.clone());
        let err = coordinator
            .install_or_update_codex_portable_from_archive(
                &zip_v2,
                &dest,
                &CodexArchiveInstallOptions::default(),
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap_err();
        assert!(err.to_string().contains("用户数据") || err.to_string().contains("重合"));
    }

    // 4. Upgrade with CODEX_HOME == dest/user_home (nested) MUST be refused
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir),
            guard,
            AuditStore::open(audit_path),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(nested_cfg.clone());
        let err = coordinator
            .install_or_update_codex_portable_from_archive(
                &zip_v2,
                &dest,
                &CodexArchiveInstallOptions::default(),
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap_err();
        assert!(err.to_string().contains("用户数据") || err.to_string().contains("重合"));
    }

    // Byte-for-byte check: old program, config, and chats all untouched!
    assert_eq!(fs::read(dest.join("Codex.exe")).unwrap(), orig_exe);
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        orig_asar
    );
    assert_eq!(
        fs::read(&same_root_cfg).unwrap(),
        b"model = \"same-root\"\n"
    );
    assert_eq!(fs::read(&nested_cfg).unwrap(), b"model = \"nested\"\n");
    assert_eq!(fs::read(&nested_chats).unwrap(), b"NESTED-SQLITE-CHATS");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_2_explicit_install_id_reuse_across_roots_rejected_and_inventory_checks_root_and_id() {
    let base = fresh_base("p1_2_explicit_id");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let chat_db = codex_home.join("state_5.sqlite");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    fs::write(&chat_db, b"EXPLICIT-ID-CHATS").unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    build_codex_portable_zip(&zip_v1, "1.0.0", VALID_CODEX_MAIN_JS);

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path);

    let probe = StaticProbe(vec![]);
    let dest_a = apps_dir.join("codex-a");
    let custom_b = codex_home.join("custom-b");

    // 1. Install A with explicit `install_id = "shared-id"`
    coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_a,
            &CodexArchiveInstallOptions {
                install_id: Some("shared-id".into()),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();

    // 2. Attempting to install B at a DIFFERENT physical root reusing `"shared-id"` MUST be rejected!
    let reuse_err = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &custom_b,
            &CodexArchiveInstallOptions {
                install_id: Some("shared-id".into()),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap_err();
    assert_eq!(reuse_err.code, workbench::ErrorCode::InstallIdConflict);
    assert!(
        reuse_err.message.contains("已绑定到其他安装目录") || reuse_err.message.contains("复用"),
        "reusing registered install_id on a different root must be rejected, got: {reuse_err}"
    );
    assert!(!custom_b.exists());

    // 3. Defense-in-depth: even if a synthetic `dir-publish.json` for `custom_b` carries `"shared-id"`,
    //    `other_known_install_roots` checks BOTH `install_id` AND physical root so A's L4 preview & execute
    //    STILL block deletion of `codex_home`!
    fs::create_dir_all(&custom_b).unwrap();
    fs::write(custom_b.join("Codex.exe"), b"B-EXE").unwrap();
    let (_, b_state_dir) = coord.shared_state.install_dir_for(&custom_b).unwrap();
    fs::create_dir_all(&b_state_dir).unwrap();
    let synthetic_jrn = installer::DirPublishJournal {
        schema_version: 1,
        publish_kind: None,
        tx_id: "synth-b".into(),
        install_id: "shared-id".into(),
        app_id: "codex".into(),
        version: "1.0.0".into(),
        artifact_sha256: "a".repeat(64),
        provenance: workbench::ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1,
            manifest_sha256: "a".repeat(64),
        },
        phase: installer::DirPublishPhase::NewPublished,
        dest_root: custom_b.display().to_string(),
        staging_dir: custom_b.with_extension("new").display().to_string(),
        old_backup_dir: custom_b.with_extension("old").display().to_string(),
        had_previous_install: false,
        previous_old_fingerprint: None,
        expected_new_fingerprint: Some("b".repeat(64)),
        record_persisted: false,
        audit_committed: false,
        preserved_user_files_dir: None,
        verified_store_credential: None,
    };
    // Original v1 ZIP journals predate the tagged clientVersion field.
    let mut legacy = serde_json::to_value(&synthetic_jrn).unwrap();
    legacy["version"] = legacy
        .as_object_mut()
        .unwrap()
        .remove("clientVersion")
        .unwrap();
    fs::write(
        b_state_dir.join("dir-publish.json"),
        serde_json::to_vec_pretty(&legacy).unwrap(),
    )
    .unwrap();

    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let preview_err = coord
        .preview_managed_uninstall("shared-id", &l4_sel, &[], &[])
        .unwrap_err();
    assert!(
        preview_err.message.contains("并存安装") || preview_err.message.contains("包含另一处"),
        "inventory must compare BOTH install_id and physical root, got: {preview_err}"
    );
    assert!(custom_b.join("Codex.exe").is_file());
    assert_eq!(fs::read(&chat_db).unwrap(), b"EXPLICIT-ID-CHATS");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn codex_msix_archive_installs_portably_and_auto_localizes() {
    let base = fresh_base("codex_msix_portable");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"gpt-5\"\n").unwrap();

    let msix_path = downloads.join("codex-desktop-26.1201.41126-windows-x64.msix");
    let tmp_stage = msix_path.with_extension("stage_tmp");
    let asar_path = tmp_stage.join("app").join("resources").join("app.asar");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"name":"codex-desktop","version":"26.1201.41126","codexWindowsAppContainedCore":true}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
        .add_text("dist/renderer.js", r#"export const title = "Settings";"#);
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    let asar_bytes = fs::read(&asar_path).unwrap();
    let exe_bytes = build_synthetic_electron_exe(&[("app.asar", &header_sha)]);
    let _ = fs::remove_dir_all(&tmp_stage);

    let mut files = BTreeMap::new();
    files.insert(
        "[Content_Types].xml".to_string(),
        br#"<?xml version="1.0" encoding="utf-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#.to_vec(),
    );
    files.insert(
        "AppxManifest.xml".to_string(),
        br#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">
  <Identity Name="OpenAI.Codex" Version="26.1201.5006.0" />
  <Applications>
    <Application Id="App" Executable="app\ChatGPT.exe" />
  </Applications>
</Package>
"#
        .to_vec(),
    );
    files.insert("app/ChatGPT.exe".to_string(), exe_bytes);
    files.insert("app/resources/app.asar".to_string(), asar_bytes);
    files.insert(
        "app/resources/codex.exe".to_string(),
        b"synthetic-codex-cli".to_vec(),
    );
    let msix_bytes = build_zip_from_files(&files).unwrap();
    let msix_sha = tx_engine::sha256_hex(&msix_bytes);
    fs::write(&msix_path, msix_bytes).unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path);

    let probe = StaticProbe(vec![]);
    let dest = apps_dir.join("codex");
    for wrong in ["26.1201.41127", "26.1201.5007.0"] {
        let error = coord
            .install_or_update_codex_portable_from_archive(
                &msix_path,
                &dest,
                &CodexArchiveInstallOptions {
                    app_version: Some(wrong.into()),
                    expected_sha256: Some(msix_sha.clone()),
                    ..Default::default()
                },
                &VerifiedOfficialSig,
                &probe,
            )
            .unwrap_err();
        assert_eq!(error.code, workbench::ErrorCode::IntegrityMismatch);
        assert!(!dest.exists());
        assert!(coord.list_managed_installations().unwrap().is_empty());
    }
    let selected = CodexArchiveInstallOptions {
        app_version: Some("26.1201.5006.0".into()),
        expected_sha256: Some(msix_sha),
        auto_relocalize: true,
        ..CodexArchiveInstallOptions::default()
    };
    // A newer read-only system installation must not block a portable install.
    let system = base.join("system");
    fs::create_dir_all(&system).unwrap();
    fs::write(
        system.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1201.5007.0" /></Package>"#,
    )
    .unwrap();
    coord
        .path_guard
        .register_read_only_root("codex", &system)
        .unwrap();
    let res = coord
        .install_or_update_codex_portable_from_archive(
            &msix_path,
            &dest,
            &selected,
            &VerifiedOfficialSig,
            &probe,
        )
        .expect("MSIX archive should install portably and auto-localize");

    assert_eq!(res.detected_version, "26.1201.41126");
    assert_eq!(res.relocalize_status, RelocalizeHandoffStatus::Applied);

    // The portable copy now exists. A fresh destination must not bypass its own floor.
    let lower = downloads.join("codex-1.0.0.zip");
    build_codex_portable_zip(&lower, "1.0.0", VALID_CODEX_MAIN_JS);
    let lower_dest = apps_dir.join("older-portable");
    let err = coord
        .install_or_update_codex_portable_from_archive(
            &lower,
            &lower_dest,
            &CodexArchiveInstallOptions {
                app_version: Some("1.0.0".into()),
                ..Default::default()
            },
            &VerifiedOfficialSig,
            &probe,
        )
        .unwrap_err();
    assert_eq!(err.code, workbench::ErrorCode::PreconditionFailed);
    assert!(err.message.contains("仅支持下载"), "{err}");
    assert!(!lower_dest.exists());
    assert!(Path::new(&res.exe_path).ends_with("ChatGPT.exe"));
    assert!(Path::new(&res.asar_path).is_file());

    let launch = coord
        .plan_codex_portable_launch(&dest)
        .expect("published MSIX portable directory must pass launch planning");
    assert!(launch.requires_bundled_cli);
    assert!(launch
        .bundled_cli_path
        .as_deref()
        .is_some_and(|p| p.ends_with("codex.exe")));

    let _ = fs::remove_dir_all(&base);
}
