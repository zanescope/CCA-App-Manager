use super::*;

#[test]
fn managed_l2_object_type_matrix_on_fresh_and_replay() {
    for child in ["tx-archive", "backups", "store-provenance.json"] {
        for selected in [true, false] {
            for replay in [false, true] {
                let dir = fresh_temp_dir("l2-types");
                let (shared, record) = managed_uninstall_fixture(&dir);
                let state = shared.install_dir_for(&record.install_root).unwrap().1;
                let path = state.join(child);
                let file_entry = child == "store-provenance.json";
                let audit = MemoryAuditSink::new();
                let sel = UninstallSelection {
                    include_l2_tool_state: selected,
                    ..Default::default()
                };
                let preview = || build_uninstall_plan(&shared, &record, &sel, &[], &[]);
                if replay {
                    if file_entry {
                        fs::write(&path, b"receipt").unwrap();
                    } else {
                        fs::create_dir_all(&path).unwrap();
                        fs::write(path.join("settled"), b"history").unwrap();
                    }
                    let crash = execute_uninstall_plan_with_fault(
                        &shared,
                        &preview().unwrap(),
                        &sel,
                        None,
                        None,
                        "remove",
                        "test",
                        &audit,
                        UninstallFault::BeforeDeleteAfterJournal,
                    )
                    .unwrap_err();
                    assert!(crash.to_string().contains("BeforeDeleteAfterJournal"));
                    fs::rename(&path, state.join("prior")).unwrap();
                }
                let other = if file_entry {
                    fs::create_dir_all(&path).unwrap();
                    path.join("personal")
                } else {
                    path.clone()
                };
                fs::write(&other, b"foreign").unwrap();
                let result = preview().and_then(|plan| {
                    execute_uninstall_plan(
                        &shared, &plan, &sel, None, None, "finish", "test", &audit,
                    )
                });
                let keep = fs::read(&other).ok().as_deref() == Some(b"foreign");
                let body = record.install_root.exists();
                assert!(
                    keep,
                    "changed type: {child}, L2 {selected}, replay {replay}"
                );
                assert_eq!(body, selected, "{child}, L2 {selected}, replay {replay}");
                assert_eq!(
                    result.is_err(),
                    selected,
                    "{child}, L2 {selected}, replay {replay}"
                );
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }
}

#[test]
fn managed_l2_unsettled_hot_work_preserves_all_on_fresh_and_replay() {
    for marker in [
        "tx/orphan/missing",
        "tx/malformed/tx-journal.json",
        "portable-staging.json",
        "dir-publish.json",
        "backup-gc.json",
        "antigravity-gateway-handoff.json",
    ] {
        for replay in [false, true] {
            let dir = fresh_temp_dir("l2-barriers");
            let (shared, record) = managed_uninstall_fixture(&dir);
            let state = shared.install_dir_for(&record.install_root).unwrap().1;
            let audit = MemoryAuditSink::new();
            let sel = UninstallSelection {
                include_l2_tool_state: true,
                ..Default::default()
            };
            let preview = || build_uninstall_plan(&shared, &record, &sel, &[], &[]);
            let preserve = [
                "backups/receipt",
                "tx-archive/settled",
                "store-provenance.json",
            ];
            for child in preserve {
                let path = state.join(child);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, b"keep").unwrap();
            }
            if replay {
                let crash = execute_uninstall_plan_with_fault(
                    &shared,
                    &preview().unwrap(),
                    &sel,
                    None,
                    None,
                    "remove",
                    "test",
                    &audit,
                    UninstallFault::BeforeDeleteAfterJournal,
                )
                .unwrap_err();
                assert!(crash.to_string().contains("BeforeDeleteAfterJournal"));
            }
            let barrier = state.join(marker);
            fs::create_dir_all(barrier.parent().unwrap()).unwrap();
            fs::write(&barrier, b"pending").unwrap();
            let result = preview().and_then(|plan| {
                execute_uninstall_plan(&shared, &plan, &sel, None, None, "finish", "test", &audit)
            });
            assert!(result.is_err(), "{marker}, replay {replay}");
            assert!(record.install_root.is_dir());
            assert_eq!(fs::read(&barrier).unwrap(), b"pending");
            for child in preserve {
                assert_eq!(fs::read(state.join(child)).unwrap(), b"keep");
            }
            assert_eq!(state.join("uninstall-tx.json").exists(), replay);
            fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn pending_gateway_handoff_prevents_new_portable_publication() {
    let dir = fresh_temp_dir("pending-gateway");
    let (shared, record) = managed_uninstall_fixture(&dir);
    let lock = shared
        .try_acquire_lock(&record.install_root, "test", "upgrade", "publish")
        .unwrap();
    let marker = lock
        .install_state_dir()
        .join("antigravity-gateway-handoff.json");
    fs::write(&marker, b"pending").unwrap();
    let ready = || installer::portable_publish::ensure_directory_publish_ready(&lock, &|| Ok(()));
    assert!(ready().is_err());
    assert_eq!(fs::read(&marker).unwrap(), b"pending");
    fs::remove_file(&marker).unwrap();
    ready().unwrap();
    drop(lock);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn suite_e6_tiered_uninstall_preserves_user_data_enforces_l4_and_blocks_traversal() {
    let dir = fresh_temp_dir("suite-e6");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    let dest_root = dir.join("managed-app");
    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-V1"), ("resources/app.asar", b"ASAR-V1")]);
    let zip_path = dir.join("app-v1.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    publish_portable_zip_install(
        &shared,
        "demo-desktop",
        "demo",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest_root,
        &[],
        "pub-1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // Create simulated L2 backups, L3 cache, L4 user data (config + chats), and external secret dir
    let (_, state_dir) = shared.install_dir_for(&dest_root).unwrap();
    let backups_dir = shared.backups_dir_for(&state_dir);
    fs::create_dir_all(&backups_dir).unwrap();
    fs::write(backups_dir.join("backup-manifest.json"), b"{}").unwrap();

    let cache_dir = dir.join("app-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(cache_dir.join("bytecode.bin"), b"cache-bytes").unwrap();

    let user_data_dir = dir.join("user-home-codex");
    fs::create_dir_all(&user_data_dir).unwrap();
    fs::write(user_data_dir.join("config.toml"), b"model = \"o3\"\n").unwrap();
    fs::write(user_data_dir.join("chats.sqlite"), b"precious-chat-history").unwrap();

    let outside_secret = dir.join("outside-secret");
    fs::create_dir_all(&outside_secret).unwrap();
    let secret_file = outside_secret.join("do-not-delete.txt");
    fs::write(&secret_file, b"TOP-SECRET-USER-FILE").unwrap();

    let record = get_managed_install(&shared, "demo-desktop")
        .unwrap()
        .unwrap();

    // 1. L4 without second confirmation MUST fail before deleting anything
    let unconfirmed_l4 = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: false,
    };
    let l4_plan = build_uninstall_plan(
        &shared,
        &record,
        &unconfirmed_l4,
        std::slice::from_ref(&cache_dir),
        std::slice::from_ref(&user_data_dir),
    )
    .unwrap();
    assert!(l4_plan.l4_confirmation_required);
    let err = execute_uninstall_plan(
        &shared,
        &l4_plan,
        &unconfirmed_l4,
        None,
        None,
        "uninst-l4-blocked",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::L4ConfirmationRequired));
    assert!(dest_root.exists());
    assert!(user_data_dir.join("chats.sqlite").exists());

    // 2. Path traversal item (`..`) injected into UninstallPlan MUST be rejected before deleting anything!
    let default_sel = UninstallSelection::default();
    let default_plan = build_uninstall_plan(
        &shared,
        &record,
        &default_sel,
        std::slice::from_ref(&cache_dir),
        std::slice::from_ref(&user_data_dir),
    )
    .unwrap();
    assert_eq!(
        default_plan.preserved_user_data,
        vec![user_data_dir.clone()]
    );
    assert!(!default_plan.l4_confirmation_required);

    // 2a. Tampered plan (extra injected item) is rejected by `plan_digest` mismatch!
    let mut tampered_plan = default_plan.clone();
    tampered_plan.items.push(installer::UninstallPlanItem {
        tier: installer::UninstallTier::L2ToolState,
        path: dest_root.join("..").join("outside-secret"),
        description: "malicious traversal".into(),
        bytes: 0,
        will_remove: true,
    });
    let err = execute_uninstall_plan(
        &shared,
        &tampered_plan,
        &default_sel,
        None,
        None,
        "uninst-tampered-blocked",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(
        matches!(err, InstallerError::PreconditionFailed(_)),
        "expected PreconditionFailed on tampered plan digest, got {err:?}"
    );

    // 2b. Path traversal item (`..`) in a freshly built L3 cache plan is rejected with UnsafePath!
    let l3_traversal_sel = UninstallSelection {
        include_l3_caches: true,
        ..UninstallSelection::default()
    };
    let traversal_plan = build_uninstall_plan(
        &shared,
        &record,
        &l3_traversal_sel,
        &[dest_root.join("..").join("outside-secret")],
        std::slice::from_ref(&user_data_dir),
    )
    .unwrap();
    let err = execute_uninstall_plan(
        &shared,
        &traversal_plan,
        &l3_traversal_sel,
        None,
        None,
        "uninst-traversal-blocked",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(
        matches!(err, InstallerError::Tx(tx_engine::TxError::UnsafePath(_))),
        "expected UnsafePath on traversal item, got {err:?}"
    );
    assert_eq!(
        fs::read(&secret_file).unwrap(),
        b"TOP-SECRET-USER-FILE",
        "external target behind traversal MUST NEVER be deleted!"
    );

    // 3. Execute default L1+L2 uninstall -> L1 & L2 deleted, L3 & L4 100% preserved!
    let report = execute_uninstall_plan(
        &shared,
        &default_plan,
        &default_sel,
        None,
        None,
        "uninst-default-ok",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert!(!dest_root.exists(), "L1 app body should be removed");
    assert!(!backups_dir.exists(), "L2 tool backups should be removed");
    assert!(
        cache_dir.join("bytecode.bin").exists(),
        "L3 cache was unchecked and should remain"
    );
    assert_eq!(
        fs::read(user_data_dir.join("config.toml")).unwrap(),
        b"model = \"o3\"\n"
    );
    assert_eq!(
        fs::read(user_data_dir.join("chats.sqlite")).unwrap(),
        b"precious-chat-history"
    );
    assert_eq!(report.preserved_user_data, vec![user_data_dir]);
    assert!(list_managed_installs(&shared).unwrap().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_2_default_uninstall_refuses_same_root_and_nested_l4_user_data() {
    let dir = fresh_temp_dir("p1-2-overlap");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-dir");

    let zip_bytes = zip_from_pairs(&[("Codex.exe", b"EXE-V1")]);
    let zip_path = dir.join("codex.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    publish_portable_zip_install(
        &shared,
        "codex-overlap",
        "codex",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest,
        &[],
        "pub-overlap",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // Seed user config & chats directly in `dest` (same root) AND in `dest/user_home` (nested)!
    let nested_home = dest.join("user_home");
    fs::create_dir_all(&nested_home).unwrap();
    fs::write(dest.join("config.toml"), b"model = \"o3\"\n").unwrap();
    fs::write(nested_home.join("state_5.sqlite"), b"NESTED-CHATS").unwrap();

    let record = get_managed_install(&shared, "codex-overlap")
        .unwrap()
        .unwrap();
    let default_sel = UninstallSelection::default();

    // Case A: CODEX_HOME == install_root
    let err_same = build_uninstall_plan(
        &shared,
        &record,
        &default_sel,
        &[],
        std::slice::from_ref(&dest),
    )
    .unwrap_err();
    assert!(matches!(err_same, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(dest.join("config.toml")).unwrap(),
        b"model = \"o3\"\n"
    );

    // Case B: CODEX_HOME nested inside install_root
    let err_nested = build_uninstall_plan(
        &shared,
        &record,
        &default_sel,
        &[],
        std::slice::from_ref(&nested_home),
    )
    .unwrap_err();
    assert!(matches!(err_nested, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(nested_home.join("state_5.sqlite")).unwrap(),
        b"NESTED-CHATS"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_4_and_p1_5_unfinalized_terminal_wal_blocked_and_stale_uninstall_plan_rejected() {
    let dir = fresh_temp_dir("p1-4-p1-5");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("app");

    let make_zip = |name: &str, ver: &str| {
        let bytes = zip_from_pairs(&[("App.exe", format!("exe-{ver}").as_bytes())]);
        let path = dir.join(name);
        fs::write(&path, &bytes).unwrap();
        let sha = sha256_hex(&bytes);
        (path, sha)
    };
    let (zip_v1, sha_v1) = make_zip("v1.zip", "1.0.0");
    let (zip_v2, sha_v2) = make_zip("v2.zip", "2.0.0");

    publish_portable_zip_install(
        &shared,
        "app-1",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // Preview v1.0.0 uninstall plan BEFORE upgrading to v2.0.0
    let rec_v1 = get_managed_install(&shared, "app-1").unwrap().unwrap();
    let sel = UninstallSelection::default();
    let stale_plan_v1 = build_uninstall_plan(&shared, &rec_v1, &sel, &[], &[]).unwrap();

    // Upgrade to v2.0.0
    publish_portable_zip_install(
        &shared,
        "app-1",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-2",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // P1-5: Executing stale v1.0.0 UninstallPlan after upgrade to v2.0.0 MUST be rejected!
    let stale_err = execute_uninstall_plan(
        &shared,
        &stale_plan_v1,
        &sel,
        None,
        None,
        "uninst-stale",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(stale_err, InstallerError::PreconditionFailed(_)));
    assert!(dest.is_dir(), "v2.0.0 installation must remain untouched");

    // P1-4: Seed a terminal `Committed` WAL journal with `audit_committed: false` ->
    // BOTH `publish_portable_zip_install` AND `execute_uninstall_plan` MUST refuse to bypass it!
    let (root_id, state_dir) = shared.install_dir_for(&dest).unwrap();
    let tx_dir = state_dir.join("tx").join("m1-pending-audit");
    fs::create_dir_all(&tx_dir).unwrap();
    let unfinalized = tx_engine::TxJournal {
        schema_version: 1,
        tx_id: "m1-pending-audit".into(),
        root_id,
        app: "codex".into(),
        action: "localize".into(),
        flavor_id: "unlocked".into(),
        state: tx_engine::TxState::Committed,
        audit_committed: false,
        temp_cleaned: true,
        post_commit_synced: true,
        post_commit_payload: None,
        created_at: "2026-11-24T00:00:00Z".into(),
        updated_at: "2026-11-24T00:00:00Z".into(),
        note: "pending audit".into(),
        block_reason: None,
        files: vec![],
    };
    fs::write(
        tx_dir.join("tx-journal.json"),
        serde_json::to_vec_pretty(&unfinalized).unwrap(),
    )
    .unwrap();

    let upg_blocked = publish_portable_zip_install(
        &shared,
        "app-1",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-blocked",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(
        upg_blocked,
        InstallerError::ManualReviewRequired(_)
    ));

    let rec_v2 = get_managed_install(&shared, "app-1").unwrap().unwrap();
    let fresh_plan_v2 = build_uninstall_plan(&shared, &rec_v2, &sel, &[], &[]).unwrap();
    let uninst_blocked = execute_uninstall_plan(
        &shared,
        &fresh_plan_v2,
        &sel,
        None,
        None,
        "uninst-blocked",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        uninst_blocked,
        InstallerError::ManualReviewRequired(_)
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_6_and_p1_7_uninstall_crash_replay_cli_ownership_and_path_crash_recovery() {
    let dir = fresh_temp_dir("p1-6-p1-7");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let managed_bin = dir.join("managed-bin");
    let staging = dir.join("staging");
    fs::create_dir_all(&managed_bin).unwrap();
    fs::create_dir_all(&staging).unwrap();
    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));

    // P1-7a: Pre-existing unmanaged same-name binary MUST NOT be overwritten on fresh CLI install!
    let foreign_bin = managed_bin.join("codex.exe");
    fs::write(&foreign_bin, b"USER-PREEXISTING-CODEX-EXE").unwrap();
    let new_bin_src = staging.join("codex-new.bin");
    fs::write(&new_bin_src, b"CCA-CODEX-V1").unwrap();
    let new_sha = sha256_hex(b"CCA-CODEX-V1");

    let err = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &new_bin_src,
        &new_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: new_bin_src.clone(),
            manifest_sha256: new_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-foreign",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(&foreign_bin).unwrap(),
        b"USER-PREEXISTING-CODEX-EXE"
    );

    // P1-7b: Crash between PATH write and ManagedInstallRecord persistence -> retry preserves `added_by_cca: true`!
    let tool_src = staging.join("tool.bin");
    fs::write(&tool_src, b"TOOL-V1").unwrap();
    let tool_sha = sha256_hex(b"TOOL-V1");
    let crash_err = installer::install_or_upgrade_cli_binary_with_fault(
        &shared,
        "tool-cli",
        "tool-cli",
        "1.0.0",
        "tool.exe",
        &tool_src,
        &tool_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: tool_src.clone(),
            manifest_sha256: tool_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-path-crash",
        "unlocked",
        &audit,
        installer::CliInstallFault::AfterPathWriteBeforeRecord,
    )
    .unwrap_err();
    assert!(crash_err.to_string().contains("AfterPathWriteBeforeRecord"));
    assert_eq!(path_store.read_entries().unwrap().len(), 1);
    assert!(get_managed_install(&shared, "tool-cli").unwrap().is_none());

    // Retry succeeds and STILL marks `added_by_cca: true` thanks to durable `cca-owned-paths.json`!
    install_or_upgrade_cli_binary(
        &shared,
        "tool-cli",
        "tool-cli",
        "1.0.0",
        "tool.exe",
        &tool_src,
        &tool_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: tool_src.clone(),
            manifest_sha256: tool_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-path-retry",
        "unlocked",
        &audit,
    )
    .unwrap();
    let tool_rec = get_managed_install(&shared, "tool-cli").unwrap().unwrap();
    assert!(tool_rec.owned_path_entries[0].added_by_cca);

    // P1-7c: User replaces installed `tool.exe` -> uninstall MUST refuse and preserve user's binary!
    let installed_tool = managed_bin.join("tool.exe");
    fs::write(&installed_tool, b"USER-CUSTOM-COMPILED-TOOL").unwrap();
    let replace_err = uninstall_managed_cli(
        &shared,
        "tool-cli",
        &path_store,
        "cli-uninst-replaced",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(replace_err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(&installed_tool).unwrap(),
        b"USER-CUSTOM-COMPILED-TOOL"
    );

    // Restore original CCA bytes so we can test P1-6 durable uninstall crash replay!
    fs::write(&installed_tool, b"TOOL-V1").unwrap();
    let sel = UninstallSelection::default();
    let plan = build_uninstall_plan(&shared, &tool_rec, &sel, &[], &[]).unwrap();

    // The binary may have been replaced while the user was restarting CCA.
    let execute = |fault| {
        execute_uninstall_plan_with_fault(
            &shared,
            &plan,
            &sel,
            Some(&path_store),
            None,
            "cli-recheck",
            "unlocked",
            &audit,
            fault,
        )
    };
    assert!(execute(UninstallFault::BeforeDeleteAfterJournal)
        .unwrap_err()
        .to_string()
        .contains("BeforeDeleteAfterJournal"));
    fs::write(&installed_tool, b"USER-REPLACEMENT").unwrap();
    assert!(matches!(
        execute(UninstallFault::None),
        Err(InstallerError::PreconditionFailed(_))
    ));
    assert_eq!(fs::read(&installed_tool).unwrap(), b"USER-REPLACEMENT");
    fs::write(&installed_tool, b"TOOL-V1").unwrap();

    // Crash 1: after file deletion, BEFORE PATH cleanup!
    let err1 = installer::execute_uninstall_plan_with_fault(
        &shared,
        &plan,
        &sel,
        Some(&path_store),
        None,
        "uninst-replay-1",
        "unlocked",
        &audit,
        installer::UninstallFault::AfterDeleteBeforePathCleanup,
    )
    .unwrap_err();
    assert!(err1.to_string().contains("AfterDeleteBeforePathCleanup"));
    assert!(!installed_tool.exists(), "file deleted in phase 1");
    assert_eq!(
        path_store.read_entries().unwrap().len(),
        1,
        "PATH not cleaned yet"
    );
    assert!(
        get_managed_install(&shared, "tool-cli").unwrap().is_some(),
        "ManagedInstallRecord MUST remain until PATH + audit complete!"
    );

    // Crash 2: replay cleans PATH, crashes BEFORE audit!
    let err2 = installer::execute_uninstall_plan_with_fault(
        &shared,
        &plan,
        &sel,
        Some(&path_store),
        None,
        "uninst-replay-2",
        "unlocked",
        &audit,
        installer::UninstallFault::AfterPathBeforeAudit,
    )
    .unwrap_err();
    assert!(err2.to_string().contains("AfterPathBeforeAudit"));
    assert!(
        path_store.read_entries().unwrap().is_empty(),
        "PATH entry cleanly removed on replay"
    );
    assert!(get_managed_install(&shared, "tool-cli").unwrap().is_some());

    // Final retry: commits single idempotent audit, removes ManagedInstallRecord, deletes uninstall-tx.json!
    let report = installer::execute_uninstall_plan_with_fault(
        &shared,
        &plan,
        &sel,
        Some(&path_store),
        None,
        "uninst-replay-3",
        "unlocked",
        &audit,
        installer::UninstallFault::None,
    )
    .unwrap();
    assert_eq!(report.install_id, "tool-cli");
    assert!(get_managed_install(&shared, "tool-cli").unwrap().is_none());
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.action == "app-uninstall")
            .count(),
        1,
        "replay must produce exactly ONE app-uninstall audit record"
    );

    // P2-2: Streaming offline import rejects files exceeding max_bytes before staging!
    let oversized = dir.join("huge.zip");
    fs::write(&oversized, vec![0u8; 2048]).unwrap();
    let cap_err = installer::import_local_package_with_limit(
        &oversized,
        None,
        None,
        &dir.join("import-cap"),
        "cap-test",
        1024,
    )
    .unwrap_err();
    assert!(matches!(cap_err, InstallerError::PreconditionFailed(_)));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_b_uninstall_replay_blocks_tier_mismatch_and_l4_divergence() {
    let dir = fresh_temp_dir("p1-b-replay-scope");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("managed-app");
    let user_home = dir.join("user-home");
    fs::create_dir_all(&user_home).unwrap();
    let chat_file = user_home.join("chats.sqlite");
    fs::write(&chat_file, b"USER-CHATS-MUST-MATCH-SCOPE").unwrap();

    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-V1")]);
    let zip_path = dir.join("app.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    publish_portable_zip_install(
        &shared,
        "demo-app",
        "demo",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest,
        &[],
        "pub-1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let record = get_managed_install(&shared, "demo-app").unwrap().unwrap();
    let default_sel = UninstallSelection::default();
    let default_plan_before_crash = build_uninstall_plan(
        &shared,
        &record,
        &default_sel,
        &[],
        std::slice::from_ref(&user_home),
    )
    .unwrap();

    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let l4_plan = build_uninstall_plan(
        &shared,
        &record,
        &l4_sel,
        &[],
        std::slice::from_ref(&user_home),
    )
    .unwrap();

    // Crash L4-confirmed uninstall right after persisting `uninstall-tx.json` (BEFORE deleting any file!)
    let crash = execute_uninstall_plan_with_fault(
        &shared,
        &l4_plan,
        &l4_sel,
        None,
        None,
        "uninst-l4-crash",
        "unlocked",
        &audit,
        UninstallFault::BeforeDeleteAfterJournal,
    )
    .unwrap_err();
    assert!(crash.to_string().contains("BeforeDeleteAfterJournal"));
    assert!(chat_file.is_file());

    // 1. After restart, previewing with default (L4=false) returns the persisted interrupted L4 plan
    //    directly (`resuming_interrupted_tx = true`, `effective_selection.include_l4_user_data = true`,
    //    `l4_confirmation_required = true`) so fresh Tab 2 displays the REAL scope on first click!
    let resumed_preview = build_uninstall_plan(
        &shared,
        &record,
        &default_sel,
        &[],
        std::slice::from_ref(&user_home),
    )
    .unwrap();
    assert!(resumed_preview.resuming_interrupted_tx);
    assert!(resumed_preview.effective_selection.include_l4_user_data);
    assert!(!resumed_preview.effective_selection.confirm_l4_data_loss);
    assert!(resumed_preview.l4_confirmation_required);
    assert_eq!(resumed_preview.plan_digest, l4_plan.plan_digest);

    // 2a. Submitting the stale default (L4=false) plan to execute MUST fail without deleting L4!
    let exec_mismatch_err = execute_uninstall_plan(
        &shared,
        &default_plan_before_crash,
        &default_sel,
        None,
        None,
        "uninst-replay-default-blocked",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        exec_mismatch_err,
        InstallerError::PreconditionFailed(_)
    ));
    assert!(
        chat_file.is_file(),
        "L4 user data MUST NEVER be silently deleted under a default preserve-L4 plan!"
    );

    // 2b. Submitting the resumed L4 plan with default (L4=false) selection MUST also fail!
    let exec_sel_mismatch = execute_uninstall_plan(
        &shared,
        &resumed_preview,
        &default_sel,
        None,
        None,
        "uninst-replay-sel-mismatch",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        exec_sel_mismatch,
        InstallerError::PreconditionFailed(_)
    ));
    assert!(chat_file.is_file());

    // 2c. Submitting the resumed L4 plan without L4 second confirmation MUST fail!
    let unconfirmed_err = execute_uninstall_plan(
        &shared,
        &resumed_preview,
        &resumed_preview.effective_selection,
        None,
        None,
        "uninst-replay-unconfirmed",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        unconfirmed_err,
        InstallerError::L4ConfirmationRequired
    ));
    assert!(chat_file.is_file());

    // 3. After user explicitly confirms L4 on the resumed plan, execution completes cleanly!
    let report = execute_uninstall_plan(
        &shared,
        &resumed_preview,
        &l4_sel,
        None,
        None,
        "uninst-replay-l4-ok",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert_eq!(report.install_id, "demo-app");
    assert!(!dest.exists());
    assert!(!user_home.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_e_same_version_different_artifact_sha_invalidates_uninstall_plan() {
    let dir = fresh_temp_dir("p1-e-same-ver-sha");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("app");

    let zip_a_bytes = zip_from_pairs(&[("App.exe", b"BUILD-A-1.0.0")]);
    let zip_b_bytes = zip_from_pairs(&[("App.exe", b"BUILD-B-1.0.0-DIFFERENT")]);
    let zip_a = dir.join("a.zip");
    let zip_b = dir.join("b.zip");
    fs::write(&zip_a, &zip_a_bytes).unwrap();
    fs::write(&zip_b, &zip_b_bytes).unwrap();
    let sha_a = sha256_hex(&zip_a_bytes);
    let sha_b = sha256_hex(&zip_b_bytes);
    assert_ne!(sha_a, sha_b);

    publish_portable_zip_install(
        &shared,
        "same-ver-app",
        "codex",
        "1.0.0",
        &zip_a,
        &sha_a,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_a.clone(),
            manifest_sha256: sha_a.clone(),
        },
        &dest,
        &[],
        "pub-a",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let rec_a = get_managed_install(&shared, "same-ver-app")
        .unwrap()
        .unwrap();
    let sel = UninstallSelection::default();
    let plan_a = build_uninstall_plan(&shared, &rec_a, &sel, &[], &[]).unwrap();

    // Republish the EXACT SAME version string "1.0.0" with different package contents!
    publish_portable_zip_install(
        &shared,
        "same-ver-app",
        "codex",
        "1.0.0",
        &zip_b,
        &sha_b,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_b.clone(),
            manifest_sha256: sha_b.clone(),
        },
        &dest,
        &[],
        "pub-b",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // Stale `plan_a` (same version "1.0.0", old `artifact_sha256`) MUST be rejected!
    let err = execute_uninstall_plan(
        &shared,
        &plan_a,
        &sel,
        None,
        None,
        "uninst-stale-same-ver",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(dest.join("App.exe")).unwrap(),
        b"BUILD-B-1.0.0-DIFFERENT"
    );

    // Fresh preview matches new `artifact_sha256` and succeeds cleanly
    let rec_b = get_managed_install(&shared, "same-ver-app")
        .unwrap()
        .unwrap();
    let plan_b = build_uninstall_plan(&shared, &rec_b, &sel, &[], &[]).unwrap();
    assert_ne!(plan_b.plan_digest, plan_a.plan_digest);
    execute_uninstall_plan(
        &shared,
        &plan_b,
        &sel,
        None,
        None,
        "uninst-fresh-same-ver",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert!(!dest.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn l4_pre_delete_guard_runs_strictly_inside_held_install_and_l4_locks() {
    let dir = fresh_temp_dir("l4-guard-locks");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("app");
    let user_home = dir.join("user-home");
    fs::create_dir_all(&user_home).unwrap();
    let chat = user_home.join("chats.sqlite");
    fs::write(&chat, b"LOCKED-L4-CHATS").unwrap();

    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-V1")]);
    let zip_path = dir.join("app.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    publish_portable_zip_install(
        &shared,
        "lock-guard-app",
        "demo",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest,
        &[],
        "pub-1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let rec = get_managed_install(&shared, "lock-guard-app")
        .unwrap()
        .unwrap();
    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let plan = build_uninstall_plan(
        &shared,
        &rec,
        &l4_sel,
        &[],
        std::slice::from_ref(&user_home),
    )
    .unwrap();

    let guard_ran = std::sync::atomic::AtomicBool::new(false);
    let pre_delete_guard = || -> installer::Result<()> {
        guard_ran.store(true, Ordering::SeqCst);
        // Verify BOTH `install_root` lock AND `user_home` L4 lock are ALREADY held right now!
        assert!(
            matches!(
                shared.try_acquire_lock(&dest, "unlocked", "probe-1", "probe"),
                Err(tx_engine::TxError::TargetLocked { .. })
            ),
            "install_root lock must be held inside pre_delete_guard"
        );
        assert!(
            matches!(
                shared.try_acquire_lock(&user_home, "unlocked", "probe-2", "probe"),
                Err(tx_engine::TxError::TargetLocked { .. })
            ),
            "L4 user_home lock must be held inside pre_delete_guard"
        );
        Err(InstallerError::PreconditionFailed(
            "blocked-inside-lock-guard".into(),
        ))
    };

    let err = installer::execute_uninstall_plan_with_hooks(
        &shared,
        &plan,
        &l4_sel,
        None,
        None,
        "uninst-guard-check",
        "unlocked",
        &audit,
        Some(&pre_delete_guard),
        None,
        UninstallFault::None,
    )
    .unwrap_err();
    assert!(guard_ran.load(Ordering::SeqCst));
    assert!(err.to_string().contains("blocked-inside-lock-guard"));
    assert!(dest.join("App.exe").is_file());
    assert_eq!(fs::read(&chat).unwrap(), b"LOCKED-L4-CHATS");
    let (_, state_dir) = shared.install_dir_for(&dest).unwrap();
    assert!(!state_dir.join("uninstall-tx.json").exists());

    let _ = fs::remove_dir_all(&dir);
}

fn managed_uninstall_fixture(dir: &Path) -> (SharedStateRoot, installer::ManagedInstallRecord) {
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let package = dir.join("app.zip");
    let bytes = zip_from_pairs(&[("App.exe", b"original")]);
    fs::write(&package, &bytes).unwrap();
    let sha = sha256_hex(&bytes);
    publish_portable_zip_install(
        &shared,
        "app",
        "demo",
        "1.0",
        &package,
        &sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: package.clone(),
            manifest_sha256: sha.clone(),
        },
        &dir.join("app"),
        &[],
        "publish",
        "unlocked",
        &MemoryAuditSink::new(),
        None,
        DirPublishFault::None,
    )
    .unwrap();
    let record = get_managed_install(&shared, "app").unwrap().unwrap();
    (shared, record)
}

#[test]
fn l2_replay_removes_only_settled_history_and_file_provenance() {
    for remove in [true, false] {
        let dir = fresh_temp_dir("l2-settled");
        let (shared, record) = managed_uninstall_fixture(&dir);
        let audit = MemoryAuditSink::new();
        let (_, state) = shared.install_dir_for(&record.install_root).unwrap();
        let archive = state.join("tx-archive");
        let hot = shared.tx_dir_for(&state);
        let provenance = state.join("store-provenance.json");
        fs::create_dir_all(&archive).unwrap();
        fs::write(archive.join("settled"), b"history").unwrap();
        fs::write(&provenance, b"receipt").unwrap();
        fs::create_dir_all(&hot).unwrap();
        fs::write(hot.join("keep"), b"not archived").unwrap();
        let selection = UninstallSelection {
            include_l2_tool_state: remove,
            ..UninstallSelection::default()
        };
        let preview = || build_uninstall_plan(&shared, &record, &selection, &[], &[]).unwrap();
        let plan = preview();
        for path in [&archive, &provenance] {
            assert!(
                plan.items
                    .iter()
                    .any(|i| i.path == *path && i.will_remove == remove),
                "{}",
                path.display()
            );
        }
        assert!(!plan.items.iter().any(|i| i.path == hot));
        let run = |plan: &installer::UninstallPlan, fault| {
            execute_uninstall_plan_with_fault(
                &shared,
                plan,
                &selection,
                None,
                None,
                "uninstall",
                "unlocked",
                &audit,
                fault,
            )
        };
        assert!(run(&plan, UninstallFault::BeforeDeleteAfterJournal)
            .unwrap_err()
            .to_string()
            .contains("BeforeDeleteAfterJournal"));
        let resumed = preview();
        assert!(resumed.resuming_interrupted_tx);
        if remove {
            fs::remove_file(&provenance).unwrap();
            fs::create_dir(&provenance).unwrap();
            fs::write(provenance.join("unowned"), b"user").unwrap();
            assert!(run(&resumed, UninstallFault::None).is_err());
            assert_eq!(fs::read(provenance.join("unowned")).unwrap(), b"user");
            assert!(record.install_root.is_dir() && archive.is_dir());
            fs::remove_file(provenance.join("unowned")).unwrap();
            fs::remove_dir(&provenance).unwrap();
            fs::write(&provenance, b"receipt").unwrap();
        }
        run(&resumed, UninstallFault::None).unwrap();
        assert_eq!(archive.exists(), !remove);
        assert_eq!(provenance.exists(), !remove);
        assert!(hot.is_dir());
        assert_eq!(fs::read(hot.join("keep")).unwrap(), b"not archived");
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn unregister_releases_only_the_matching_settled_publication() {
    let dir = fresh_temp_dir("l2-publish");
    let (shared, record) = managed_uninstall_fixture(&dir);
    let (_, state) = shared.install_dir_for(&record.install_root).unwrap();
    let marker = state.join("dir-publish.json");
    let index = shared.base_dir().join(format!(
        "publish-{}.json",
        sha256_hex(record.install_id.as_bytes())
    ));
    let other = shared
        .base_dir()
        .join(format!("publish-{}.json", sha256_hex(b"other")));
    fs::write(&other, b"untouched").unwrap();
    let expected = fs::read(&index).unwrap();
    fs::write(&marker, b"pending").unwrap();
    assert!(installer::remove_managed_install(&shared, &record.install_id).is_err());
    assert_eq!(fs::read(&index).unwrap(), expected);
    assert_eq!(
        get_managed_install(&shared, &record.install_id).unwrap(),
        Some(record.clone())
    );
    fs::remove_file(marker).unwrap();
    installer::remove_managed_install(&shared, &record.install_id).unwrap();
    assert!(!index.exists());
    assert_eq!(fs::read(&other).unwrap(), b"untouched");
    fs::remove_dir_all(dir).unwrap();
}

// Verify the flat cleanup contract independently of the wizard envelope.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanupJournal {
    schema_version: u32,
    tx_id: String,
    install_id: String,
    app_id: String,
    version: String,
    install_root: PathBuf,
    artifact_sha256: String,
    plan_digest: String,
    selection: UninstallSelection,
    original_plan: installer::UninstallPlan,
    items_to_delete: Vec<PathBuf>,
    preserved_user_data: Vec<PathBuf>,
    owned_path_entries: Vec<installer::OwnedPathEntry>,
    #[serde(default)]
    removed_paths: Vec<PathBuf>,
    #[serde(default)]
    removed_path_entries: Vec<PathBuf>,
    #[serde(default)]
    files_deleted: bool,
    #[serde(default)]
    path_cleaned: bool,
    #[serde(default)]
    audit_committed: bool,
    #[serde(default)]
    post_hook_completed: bool,
}

#[test]
fn interrupted_native_handoff_requires_departure_and_never_relaunches_the_wizard() {
    struct Wizard {
        installed: std::cell::Cell<bool>,
        calls: std::cell::Cell<u32>,
    }
    impl NativeInstallerDriver for Wizard {
        fn query_installed_version(&self, product: &str) -> installer::Result<Option<String>> {
            assert_eq!(product, "demo");
            Ok(self.installed.get().then(|| "1.0.0".into()))
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            panic!("no installer during replay")
        }
        fn run_uninstaller(&self, product: &str) -> installer::Result<NativeExecOutcome> {
            assert_eq!(product, "demo");
            self.calls.set(self.calls.get() + 1);
            Ok(NativeExecOutcome::LostExitStatus)
        }
    }
    let dir = fresh_temp_dir("native-interruption");
    let (shared, mut record) = managed_uninstall_fixture(&dir);
    installer::remove_managed_install(&shared, &record.install_id).unwrap();
    record.install_root = shared.base_dir().join("native-products/demo");
    record.install_method = InstallerKind::NativeInstaller;
    record.system_product_id = Some("demo".into());
    record.version = "1.0.0".into();
    installer::upsert_managed_install(&shared, record.clone()).unwrap();
    let profile = dir.join("profile");
    fs::create_dir_all(&profile).unwrap();
    fs::write(profile.join("session"), b"keep").unwrap();
    let selection = UninstallSelection {
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
        ..Default::default()
    };
    let preview = || {
        build_uninstall_plan(
            &shared,
            &record,
            &selection,
            &[],
            std::slice::from_ref(&profile),
        )
        .unwrap()
    };
    let wizard = Wizard {
        installed: true.into(),
        calls: 0.into(),
    };
    let audit = MemoryAuditSink::new();
    let run = |plan: &installer::UninstallPlan, driver: Option<&dyn NativeInstallerDriver>| {
        execute_uninstall_plan(
            &shared,
            plan,
            &selection,
            None,
            driver,
            "review-uninstall",
            "test",
            &audit,
        )
    };
    assert!(run(&preview(), Some(&wizard)).is_err());
    let pending = preview();
    assert!(pending.resuming_interrupted_tx);
    assert!(!pending.effective_selection.confirm_l4_data_loss);
    let marker = shared
        .install_dir_for(&record.install_root)
        .unwrap()
        .1
        .join("uninstall-tx.json");
    let raw = fs::read(&marker).unwrap();
    assert!(
        serde_json::from_slice::<CleanupJournal>(&raw).is_err(),
        "the cleanup phase must not accept a pending wizard"
    );
    let wrapped: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert!(wrapped.get("txId").is_none() && wrapped.get("originalPlan").is_none());
    let prior = &wrapped["pendingNativeUninstall"];
    assert!(prior["nativeHandoff"]
        .as_str()
        .is_some_and(tx_engine::is_sha256_hex));
    // The inner plan can name user data. Without its enclosing phase
    // marker it must never be treated as an authorized removal.
    assert!(prior["itemsToDelete"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == &serde_json::json!(profile)));
    assert_eq!(prior["filesDeleted"], false);
    fs::write(&marker, serde_json::to_vec(prior).unwrap()).unwrap();
    assert!(installer::inspect_pending_uninstall_plan(&shared, &record.install_root).is_err());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&marker).unwrap()).unwrap(),
        *prior
    );
    assert!(run(&pending, Some(&wizard)).is_err());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&marker).unwrap()).unwrap(),
        *prior
    );
    fs::write(&marker, &raw).unwrap();
    assert!(preview().resuming_interrupted_tx);
    assert!(serde_json::from_slice::<CleanupJournal>(&fs::read(&marker).unwrap()).is_err());
    {
        let lock = shared
            .try_acquire_lock(&record.install_root, "test", "inspect", "fixture")
            .unwrap();
        assert!(
            installer::portable_publish::ensure_directory_publish_ready(&lock, &|| panic!(
                "premature marker cleanup"
            ))
            .is_err()
        );
        assert!(marker.is_file());
    }
    let mut missing = wrapped.clone();
    missing["pendingNativeUninstall"]
        .as_object_mut()
        .unwrap()
        .remove("nativeHandoff");
    let mut mixed = prior.clone();
    mixed["pendingNativeUninstall"] = prior.clone();
    let mut damaged = prior.clone();
    damaged["nativeHandoff"] = serde_json::Value::Null;
    let mut premature = wrapped.clone();
    for field in [
        "filesDeleted",
        "pathCleaned",
        "auditCommitted",
        "postHookCompleted",
    ] {
        premature["pendingNativeUninstall"][field] = true.into();
    }
    for invalid in [missing, mixed, damaged, premature] {
        let bytes = serde_json::to_vec(&invalid).unwrap();
        fs::write(&marker, &bytes).unwrap();
        assert!(installer::inspect_pending_uninstall_plan(&shared, &record.install_root).is_err());
        assert!(run(&pending, Some(&wizard)).is_err());
        let lock = shared
            .try_acquire_lock(&record.install_root, "test", "inspect", "fixture")
            .unwrap();
        assert!(
            installer::portable_publish::ensure_directory_publish_ready(&lock, &|| panic!(
                "invalid marker cleanup"
            ))
            .is_err()
        );
        assert_eq!(fs::read(&marker).unwrap(), bytes);
        assert_eq!(fs::read(profile.join("session")).unwrap(), b"keep");
    }
    fs::write(&marker, &raw).unwrap();
    assert!(run(&pending, Some(&wizard)).is_err());
    wizard.installed.set(false);
    assert!(run(&pending, None).is_err());
    fs::write(profile.join("later"), b"new").unwrap();
    assert!(run(&pending, Some(&wizard)).is_err());
    assert!(audit.snapshot().is_empty());
    assert_eq!(fs::read(profile.join("session")).unwrap(), b"keep");
    fs::remove_file(profile.join("later")).unwrap();
    run(&preview(), Some(&wizard)).unwrap();
    assert!(!profile.exists());
    assert_eq!(wizard.calls.get(), 1);
    assert_eq!(audit.snapshot().len(), 1);
    assert!(get_managed_install(&shared, &record.install_id)
        .unwrap()
        .is_none());
}

#[test]
fn intact_native_payload_can_retire_an_unstarted_or_cancelled_handoff_without_deleting_anything() {
    struct Wizard<'a> {
        mode: &'a str,
        calls: std::cell::Cell<u32>,
    }
    impl NativeInstallerDriver for Wizard<'_> {
        fn target_root_id(&self) -> Option<&str> {
            Some("verified-physical-bundle")
        }
        fn query_installed_version(&self, _: &str) -> installer::Result<Option<String>> {
            Ok(Some("1.0".into()))
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            panic!("must never launch an installer")
        }
        fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
            self.calls.set(self.calls.get() + 1);
            match self.mode {
                "cannot-launch" => Err(InstallerError::PreconditionFailed("fixture denied".into())),
                "failed" => Ok(NativeExecOutcome::Failed(1)),
                "cancel" => Ok(NativeExecOutcome::Succeeded),
                "crash" => panic!("fixture interrupted before dispatch"),
                _ => panic!("unknown test mode"),
            }
        }
    }
    for mode in ["cannot-launch", "failed", "cancel", "crash"] {
        let dir = fresh_temp_dir("native-cancel");
        let (shared, mut record) = managed_uninstall_fixture(&dir);
        installer::remove_managed_install(&shared, &record.install_id).unwrap();
        record.install_root = shared.base_dir().join("native-products/demo");
        record.install_method = InstallerKind::NativeInstaller;
        record.system_product_id = Some("demo".into());
        installer::upsert_managed_install(&shared, record.clone()).unwrap();
        let selection = UninstallSelection {
            include_l3_caches: true,
            ..Default::default()
        };
        let cache = dir.join("cache");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("keep"), b"fixture").unwrap();
        let preview = || {
            build_uninstall_plan(
                &shared,
                &record,
                &selection,
                std::slice::from_ref(&cache),
                &[],
            )
            .unwrap()
        };
        let driver = Wizard {
            mode,
            calls: 0.into(),
        };
        let audit = MemoryAuditSink::new();
        let run = || {
            execute_uninstall_plan(
                &shared,
                &preview(),
                &selection,
                None,
                Some(&driver),
                "start",
                "test",
                &audit,
            )
        };
        if mode == "crash" {
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(&run)).is_err());
            assert!(preview().resuming_interrupted_tx);
            assert!(run().is_err());
        } else {
            assert!(run().is_err());
        }
        assert_eq!(driver.calls.get(), 1);
        assert_eq!(fs::read(cache.join("keep")).unwrap(), b"fixture");
        assert!(audit.snapshot().is_empty());
        assert!(!preview().resuming_interrupted_tx);
        assert_eq!(
            get_managed_install(&shared, &record.install_id)
                .unwrap()
                .unwrap(),
            record
        );
    }
}

#[test]
fn native_completion_retries_only_the_bound_registration_after_post_hook() {
    struct Driver(std::cell::Cell<bool>);
    impl NativeInstallerDriver for Driver {
        fn query_installed_version(&self, product: &str) -> installer::Result<Option<String>> {
            assert_eq!(product, "demo");
            Ok((!self.0.get()).then(|| "1.0".to_owned()))
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            panic!("a cleanup receipt cannot authorize installation")
        }
        fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
            assert!(!self.0.replace(true));
            Ok(NativeExecOutcome::Succeeded)
        }
    }
    let dir = fresh_temp_dir("native-post-hook");
    let (shared, mut record) = managed_uninstall_fixture(&dir);
    installer::remove_managed_install(&shared, &record.install_id).unwrap();
    record.install_root = shared.base_dir().join("native-products/demo");
    record.install_method = InstallerKind::NativeInstaller;
    record.system_product_id = Some("demo".into());
    installer::upsert_managed_install(&shared, record.clone()).unwrap();
    let selection = UninstallSelection {
        include_l3_caches: true,
        ..Default::default()
    };
    let cache = dir.join("cache");
    fs::create_dir(&cache).unwrap();
    fs::write(cache.join("entry"), b"original").unwrap();
    let preview = || {
        build_uninstall_plan(
            &shared,
            &record,
            &selection,
            std::slice::from_ref(&cache),
            &[],
        )
        .unwrap()
    };
    let driver = Driver(false.into());
    let audit = MemoryAuditSink::new();
    let calls = std::cell::Cell::new(0);
    let run = |plan: &installer::UninstallPlan, fault| {
        installer::execute_uninstall_plan_with_hooks(
            &shared,
            plan,
            &selection,
            None,
            Some(&driver),
            "native-finalize",
            "test",
            &audit,
            Some(&|| {
                assert_eq!(calls.get(), 0);
                Ok(())
            }),
            Some(&|| {
                calls.set(calls.get() + 1);
                Ok(())
            }),
            fault,
        )
    };
    let original = preview();
    assert!(run(
        &original,
        UninstallFault::AfterRecordRemovalBeforeMarkerCleanup
    )
    .is_err());
    let marker = shared
        .install_dir_for(&record.install_root)
        .unwrap()
        .1
        .join("uninstall-tx.json");
    let completed = fs::read(&marker).unwrap();
    assert_eq!(calls.get(), 1);
    assert!(driver.0.get());
    assert!(get_managed_install(&shared, &record.install_id)
        .unwrap()
        .is_none());
    assert!(
        installer::inspect_pending_uninstall_plan(&shared, &record.install_root)
            .unwrap()
            .is_none()
    );
    assert_eq!(fs::read(&marker).unwrap(), completed);
    // Recreate the immediately preceding crash boundary: all four flags
    // were durable while the original managed record was still present.
    installer::upsert_managed_install(&shared, record.clone()).unwrap();
    fs::create_dir(&cache).unwrap();
    fs::write(cache.join("entry"), b"new after completion").unwrap();
    let resumed = preview();
    assert!(resumed.resuming_interrupted_tx && resumed.files_already_deleted);
    assert_eq!(resumed.plan_digest, original.plan_digest);
    assert_eq!(fs::read(&marker).unwrap(), completed);
    let mut stale = resumed.clone();
    stale.plan_digest = "0".repeat(64);
    assert!(run(&stale, UninstallFault::None).is_err());
    assert!(get_managed_install(&shared, &record.install_id)
        .unwrap()
        .is_some());
    assert_eq!(fs::read(&marker).unwrap(), completed);
    run(&resumed, UninstallFault::None).unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(audit.snapshot().len(), 1);
    assert_eq!(
        fs::read(cache.join("entry")).unwrap(),
        b"new after completion"
    );
    assert!(!marker.exists());
    assert!(get_managed_install(&shared, &record.install_id)
        .unwrap()
        .is_none());
    assert!(run(&resumed, UninstallFault::None).is_err());
}

#[test]
fn native_cleanup_revalidates_the_product_before_finishing_without_a_second_launch() {
    struct Wizard {
        present: std::cell::Cell<bool>,
        calls: std::cell::Cell<u32>,
    }
    impl NativeInstallerDriver for Wizard {
        fn query_installed_version(&self, _: &str) -> installer::Result<Option<String>> {
            Ok(self.present.get().then(|| "1.0".into()))
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            panic!("must never launch an installer")
        }
        fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
            self.calls.set(self.calls.get() + 1);
            self.present.set(false);
            Ok(NativeExecOutcome::Succeeded)
        }
    }
    for fault in [
        UninstallFault::BeforeDeleteAfterJournal,
        UninstallFault::AfterDeleteBeforePathCleanup,
    ] {
        let dir = fresh_temp_dir("native-cleanup");
        let (shared, mut record) = managed_uninstall_fixture(&dir);
        installer::remove_managed_install(&shared, &record.install_id).unwrap();
        record.install_root = shared.base_dir().join("native-products/demo");
        record.install_method = InstallerKind::NativeInstaller;
        record.system_product_id = Some("demo".into());
        installer::upsert_managed_install(&shared, record.clone()).unwrap();
        let selection = UninstallSelection::default();
        let preview = || build_uninstall_plan(&shared, &record, &selection, &[], &[]).unwrap();
        let original_plan = preview();
        let driver = Wizard {
            present: true.into(),
            calls: 0.into(),
        };
        let audit = MemoryAuditSink::new();
        let run = |fault| {
            execute_uninstall_plan_with_fault(
                &shared,
                &preview(),
                &selection,
                None,
                Some(&driver),
                "operation",
                "test",
                &audit,
                fault,
            )
        };
        assert!(run(fault).is_err());
        let marker = shared
            .install_dir_for(&record.install_root)
            .unwrap()
            .1
            .join("uninstall-tx.json");
        let stored = fs::read(&marker).unwrap();
        let converted: CleanupJournal = serde_json::from_slice(&stored).unwrap();
        assert_eq!(converted.tx_id, "operation");
        let expected = CleanupJournal {
            schema_version: 1,
            tx_id: "operation".into(),
            install_id: record.install_id.clone(),
            app_id: record.app_id.clone(),
            version: record.version.clone(),
            install_root: record.install_root.clone(),
            artifact_sha256: record.artifact_sha256.clone(),
            plan_digest: original_plan.plan_digest.clone(),
            selection: selection.clone(),
            items_to_delete: vec![],
            preserved_user_data: vec![],
            owned_path_entries: vec![],
            removed_paths: vec![],
            removed_path_entries: vec![],
            files_deleted: fault == UninstallFault::AfterDeleteBeforePathCleanup,
            path_cleaned: false,
            audit_committed: false,
            post_hook_completed: false,
            original_plan,
        };
        let bytes = serde_json::to_vec(&expected).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&stored).unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
        fs::write(&marker, bytes).unwrap();
        assert!(preview().resuming_interrupted_tx);
        driver.present.set(true);
        assert!(run(UninstallFault::None).is_err());
        assert!(audit.snapshot().is_empty());
        driver.present.set(false);
        run(UninstallFault::None).unwrap();
        assert_eq!(driver.calls.get(), 1);
        assert_eq!(audit.snapshot().len(), 1);
        assert!(!marker.exists());
    }
}

#[test]
fn review_native_uninstall_releases_all_locks_and_rechecks_product_record_and_ownership() {
    struct Wizard<'a> {
        shared: &'a SharedStateRoot,
        record: &'a installer::ManagedInstallRecord,
        profile: &'a Path,
        action: &'static str,
        launched: std::cell::Cell<bool>,
        unlocked: std::cell::Cell<bool>,
    }
    impl NativeInstallerDriver for Wizard<'_> {
        fn query_installed_version(&self, id: &str) -> installer::Result<Option<String>> {
            assert_eq!(id, "demo");
            Ok((!self.launched.get() || self.action == "cancel")
                .then(|| self.record.version.clone()))
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            panic!("never install during an uninstall")
        }
        fn run_uninstaller(&self, id: &str) -> installer::Result<NativeExecOutcome> {
            assert_eq!(id, "demo");
            assert!(!self.launched.replace(true));
            let check = self.shared.acquire_ordered_locks(
                &[self.record.install_root.clone(), self.profile.to_owned()],
                "test",
                "probe",
                "probe",
            );
            self.unlocked.set(check.is_ok());
            if self.action == "replace" {
                let mut changed = self.record.clone();
                changed.updated_at = "2026-12-27T00:00:00Z".into();
                installer::upsert_managed_install(self.shared, changed)?;
            }
            if self.action == "new-data" {
                fs::write(self.profile.join("new.json"), b"new")?;
            }
            Ok(NativeExecOutcome::Succeeded)
        }
    }
    for action in ["cancel", "replace", "new-data", "removed"] {
        let dir = fresh_temp_dir("native-wizard");
        let (shared, mut record) = managed_uninstall_fixture(&dir);
        installer::remove_managed_install(&shared, &record.install_id).unwrap();
        record.install_root = shared.base_dir().join("native-products/demo");
        record.install_method = InstallerKind::NativeInstaller;
        record.system_product_id = Some("demo".into());
        installer::upsert_managed_install(&shared, record.clone()).unwrap();
        let profile = dir.join("profile");
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join("keep"), b"before").unwrap();
        let selection = UninstallSelection {
            include_l4_user_data: true,
            confirm_l4_data_loss: true,
            ..Default::default()
        };
        let plan = build_uninstall_plan(
            &shared,
            &record,
            &selection,
            &[],
            std::slice::from_ref(&profile),
        )
        .unwrap();
        let wizard = Wizard {
            shared: &shared,
            record: &record,
            profile: &profile,
            action,
            launched: false.into(),
            unlocked: false.into(),
        };
        let audit = MemoryAuditSink::new();
        let result = execute_uninstall_plan(
            &shared,
            &plan,
            &selection,
            None,
            Some(&wizard),
            "uninstall",
            "test",
            &audit,
        );
        assert!(wizard.launched.get(), "{result:?}");
        assert!(
            wizard.unlocked.get(),
            "wizard must run outside all target locks"
        );
        if action == "removed" {
            result.unwrap();
            assert!(!profile.exists());
            assert_eq!(audit.snapshot().len(), 1);
        } else {
            assert!(result.is_err(), "{action}");
            assert_eq!(fs::read(profile.join("keep")).unwrap(), b"before");
            assert!(get_managed_install(&shared, &record.install_id)
                .unwrap()
                .is_some());
            assert!(audit.snapshot().is_empty());
        }
    }
}

#[test]
fn replay_refuses_an_expanded_deletion_list_or_changed_install_record() {
    let dir = fresh_temp_dir("replay-scope");
    let (shared, mut record) = managed_uninstall_fixture(&dir);
    let audit = MemoryAuditSink::new();
    let chats = dir.join("sessions");
    fs::create_dir(&chats).unwrap();
    fs::write(chats.join("chat.jsonl"), b"retained").unwrap();
    let selection = UninstallSelection::default();
    let preview = |r: &installer::ManagedInstallRecord| {
        build_uninstall_plan(&shared, r, &selection, &[], std::slice::from_ref(&chats))
    };
    let plan = preview(&record).unwrap();
    let run = |fault| {
        execute_uninstall_plan_with_fault(
            &shared,
            &plan,
            &selection,
            None,
            None,
            "uninstall",
            "unlocked",
            &audit,
            fault,
        )
    };
    assert!(run(UninstallFault::BeforeDeleteAfterJournal)
        .unwrap_err()
        .to_string()
        .contains("BeforeDeleteAfterJournal"));
    let marker = shared
        .install_dir_for(&record.install_root)
        .unwrap()
        .1
        .join("uninstall-tx.json");
    let original = fs::read(&marker).unwrap();
    let mut journal: serde_json::Value = serde_json::from_slice(&original).unwrap();
    journal["itemsToDelete"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!(chats));
    fs::write(&marker, serde_json::to_vec(&journal).unwrap()).unwrap();
    assert!(matches!(
        run(UninstallFault::None),
        Err(InstallerError::ManualReviewRequired(_))
    ));
    assert!(preview(&record).is_err());
    fs::write(&marker, &original).unwrap();
    let staging = marker.with_file_name("portable-staging.json");
    fs::write(&staging, b"{}").unwrap();
    assert!(matches!(
        run(UninstallFault::None),
        Err(InstallerError::PreconditionFailed(_))
    ));
    fs::remove_file(staging).unwrap();
    record.updated_at.push_str("-changed");
    installer::upsert_managed_install(&shared, record.clone()).unwrap();
    assert!(matches!(
        run(UninstallFault::None),
        Err(InstallerError::ManualReviewRequired(_))
    ));
    assert!(preview(&record).is_err());
    assert_eq!(fs::read(&marker).unwrap(), original);
    assert_eq!(fs::read(chats.join("chat.jsonl")).unwrap(), b"retained");
    assert!(record.install_root.join("App.exe").is_file());
    assert!(audit.snapshot().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn uninstall_refuses_unowned_files_and_directory_replacing_shortcut_even_on_resume() {
    let dir = fresh_temp_dir("ownership-replay");
    let (shared, mut record) = managed_uninstall_fixture(&dir);
    let audit = MemoryAuditSink::new();
    let shortcut = dir.join("App.lnk");
    fs::write(&shortcut, b"shortcut").unwrap();
    record.owned_shortcuts.push(shortcut.clone());
    installer::upsert_managed_install(&shared, record.clone()).unwrap();
    let selection = UninstallSelection::default();
    let preview = || build_uninstall_plan(&shared, &record, &selection, &[], &[]);
    let plan = preview().unwrap();
    let run = |fault| {
        execute_uninstall_plan_with_fault(
            &shared,
            &plan,
            &selection,
            None,
            None,
            "uninstall",
            "unlocked",
            &audit,
            fault,
        )
    };
    let chat = record.install_root.join("chat-export.jsonl");
    fs::write(&chat, b"export").unwrap();
    assert!(run(UninstallFault::None).is_err());
    assert!(preview().is_err());
    assert_eq!(fs::read(&chat).unwrap(), b"export");
    fs::remove_file(&chat).unwrap();
    assert!(run(UninstallFault::BeforeDeleteAfterJournal)
        .unwrap_err()
        .to_string()
        .contains("BeforeDeleteAfterJournal"));
    fs::write(&chat, b"export-2").unwrap();
    assert!(run(UninstallFault::None).is_err());
    assert_eq!(fs::read(&chat).unwrap(), b"export-2");
    fs::remove_file(&chat).unwrap();
    fs::remove_file(&shortcut).unwrap();
    fs::create_dir(&shortcut).unwrap();
    fs::write(shortcut.join("chats.db"), b"keep").unwrap();
    assert!(run(UninstallFault::None).is_err());
    assert_eq!(fs::read(shortcut.join("chats.db")).unwrap(), b"keep");
    assert!(record.install_root.join("App.exe").is_file());
    assert!(audit.snapshot().is_empty());
    fs::remove_dir_all(dir).unwrap();
}
