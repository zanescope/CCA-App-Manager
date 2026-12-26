use super::*;

/// Covers Codex M2.2-L Re-Audit P1-4 & P1-6:
/// A. ZIP install crashes at `AfterNewRenamedBeforeNewPublishedJournal`, original `.zip` is DELETED,
///    app restarts (`scan_all_apps`) and enters `execute_guarded_codex_localize` -> `dir-publish.json`
///    finalizes FIRST (1 managed record + 1 `app-install` audit with real version), then localize succeeds!
/// B. M1 restore crashes at `CrashPoint::AfterTerminalBeforeAudit` -> upgrade cleans up pending M1
///    terminal audit before mutating (zero lost M1 audits)!
/// C. Co-exist an M2.1 Store-cloned portable copy AND an M2.2-L ZIP install sharing `~/.codex/config.toml` ->
///    uninstalling the ZIP install preserves the Store portable copy's `desktop.localeOverride = "zh-CN"`!
#[test]
fn p1_4_and_p1_6_unified_recovery_without_zip_m1_terminal_wal_and_store_plus_zip_coexistence() {
    let base = fresh_base("unified_recovery");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let zip_v1 = downloads.join("codex-1.5.0.zip");
    let zip_v2 = downloads.join("codex-1.6.0.zip");
    build_codex_portable_zip(&zip_v1, "1.5.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_v2, "1.6.0", VALID_CODEX_MAIN_JS);

    let dest_zip = apps_dir.join("codex-zip");
    let probe = StaticProbe(vec![]);

    // --- Part A: Crash fresh ZIP publish right after rename BEFORE `NewPublished`, then DELETE ZIP! ---
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone());
        let err = coordinator
            .install_or_update_codex_portable_from_archive_with_fault(
                &zip_v1,
                &dest_zip,
                &CodexArchiveInstallOptions::default(),
                None,
                &ConservativeDefaultSignatureVerifier,
                &probe,
                workbench::DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
            )
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("AfterNewRenamedBeforeNewPublishedJournal"));
        assert!(dest_zip.is_dir());
    }

    // Delete original `.zip` completely before restarting!
    fs::remove_file(&zip_v1).unwrap();

    // Restart with fresh coordinator -> `scan_all_apps` discovers `dest_zip` via `dir-publish.json`!
    let fresh_guard = PathGuard::empty();
    fresh_guard.allow_root(&apps_dir).unwrap();
    fresh_guard.allow_root(&codex_home).unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        fresh_guard,
        AuditStore::open(audit_path.clone()),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path.clone());

    let scan = workbench::scan::scan_all_apps(&coordinator, false).unwrap();
    let scanned_asar = PathBuf::from(
        scan.codex
            .asar_path
            .expect("scan must find crashed zip dir"),
    );
    let target = coordinator
        .resolve_install_target_from_asar("codex", &scanned_asar)
        .unwrap();

    // Enter localize from scanned result WITHOUT ever re-importing a ZIP!
    let loc = coordinator
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-loc-after-dir-pub-crash",
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(loc.i18n_gate.status, workbench::I18nGateStatus::Patched);

    let managed = coordinator.list_managed_installations().unwrap();
    assert_eq!(managed.len(), 1);
    assert_eq!(managed[0].version, "1.5.0");
    let zip_install_id = managed[0].install_id.clone();
    let app_install_audits: Vec<_> = coordinator
        .audit_store
        .list()
        .unwrap()
        .into_iter()
        .filter(|r| r.action == "app-install")
        .collect();
    assert_eq!(app_install_audits.len(), 1);
    assert!(app_install_audits[0].note.contains("1.5.0"));

    // --- Part B: Crash M1 restore at `AfterTerminalBeforeAudit` -> upgrade finalizes pending M1 audit first! ---
    let crash_m1 =
        tx_engine::fault_injection::with(workbench::CrashPoint::AfterTerminalBeforeAudit, || {
            coordinator.execute_guarded_codex_restore(
                &target,
                "tx-m1-pending-audit",
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
        })
        .unwrap_err();
    assert!(crash_m1.message.contains("AfterTerminalBeforeAudit"));
    assert_eq!(
        coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some("tx-m1-pending-audit"))
            .count(),
        0
    );

    // Upgrade to v1.6.0 MUST finalize `tx-m1-pending-audit` first instead of skipping it!
    let upg = coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &dest_zip,
            &CodexArchiveInstallOptions {
                auto_relocalize: true,
                accept_unverified_upgrade: true,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(upg.detected_version, "1.6.0");
    assert_eq!(
        coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some("tx-m1-pending-audit"))
            .count(),
        1,
        "pending M1 terminal audit MUST be finalized cleanly before upgrade proceeds!"
    );

    // --- Part C: Co-exist M2.1 Store-cloned portable copy & ZIP install -> uninstall ZIP keeps Store locale! ---
    let store_portable_dir = codex_home.join("zh-cn-patched");
    {
        let stage = base.join("store_src");
        let asar_path = stage.join("resources").join("app.asar");
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("codex-desktop", "1.6.0")
            .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let header_sha = builder.write_to_disk(&asar_path).unwrap();
        fs::write(
            stage.join("Codex.exe"),
            build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
        )
        .unwrap();
        fs::rename(&stage, &store_portable_dir).unwrap();
    }
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );

    let sel = UninstallSelection::default();
    let plan = coordinator
        .preview_managed_uninstall(&zip_install_id, &sel, &[], &[])
        .unwrap();
    coordinator
        .execute_managed_uninstall(&zip_install_id, &plan, &sel, &[], &[], &probe)
        .unwrap();

    // ZIP install is gone, BUT M2.1 Store portable copy still exists -> shared `desktop.localeOverride` MUST remain!
    assert!(!dest_zip.exists());
    assert!(store_portable_dir.is_dir());
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN"),
        "shared Codex config localeOverride must NOT be reverted while Store portable copy still exists!"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_3_locale_revert_mid_wal_crash_recovers_without_false_conflict_or_orphan_patch() {
    let base = fresh_base("p1_3_locale_wal");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    // Seed original user config with `desktop.localeOverride = "en-US"` so reverting restores `"en-US"`.
    // Without WAL atomicity, crashing between writing `"en-US"` and deleting `LocaleFieldPatch` would
    // make retry misclassify `"en-US"` as user-modified conflict and leave `LocaleFieldPatch` orphaned!
    let cfg_path = codex_home.join("config.toml");
    fs::write(
        &cfg_path,
        "model = \"o3\"\n[desktop]\nlocaleOverride = \"en-US\"\n",
    )
    .unwrap();

    let zip_v1 = downloads.join("codex-1.3.0.zip");
    build_codex_portable_zip(&zip_v1, "1.3.0", VALID_CODEX_MAIN_JS);
    let dest = apps_dir.join("codex-locale-wal");
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let probe = StaticProbe(vec![]);

    let make_coord = || {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone())
    };

    let install_id;
    let plan;
    let patch_path;
    let sel = UninstallSelection::default();
    {
        let coord = make_coord();
        coord
            .install_or_update_codex_portable_from_archive(
                &zip_v1,
                &dest,
                &CodexArchiveInstallOptions::default(),
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();
        patch_path = coord.codex_locale_patch_path(&cfg_path).unwrap();
        assert!(patch_path.is_file());
        assert_eq!(
            read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
                .unwrap()
                .as_deref(),
            Some("zh-CN")
        );
        install_id = coord.list_managed_installations().unwrap()[0]
            .install_id
            .clone();
        plan = coord
            .preview_managed_uninstall(&install_id, &sel, &[], &[])
            .unwrap();

        // Inject crash RIGHT BETWEEN replacing `config.toml` (file 1) and deleting `LocaleFieldPatch` (file 2)!
        let err = coord
            .execute_managed_uninstall_with_faults(
                &install_id,
                &plan,
                &sel,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::None,
                workbench::CrashPoint::MidCommittingAfter(1),
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("MidCommittingAfter"),
            "expected MidCommittingAfter(1) crash in locale revert WAL, got: {err}"
        );
    }

    // Mid-crash state: config.toml was ALREADY reverted to "en-US", while `patch_path` STILL exists!
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    assert!(patch_path.is_file(), "patch file not deleted yet at crash");

    // Restart with fresh coordinator -> retry uninstall MUST recover the Committing locale-revert WAL
    // cleanly WITHOUT false conflict, leaving config="en-US", patch DELETED, record GONE, and 1 app-uninstall audit!
    let coord_retry = make_coord();
    assert_eq!(coord_retry.list_managed_installations().unwrap().len(), 1);
    let resumed_plan = coord_retry
        .preview_managed_uninstall(&install_id, &sel, &[], &[])
        .unwrap();
    assert!(resumed_plan.resuming_interrupted_tx);
    assert_eq!(resumed_plan.plan_digest, plan.plan_digest);

    coord_retry
        .execute_managed_uninstall(&install_id, &resumed_plan, &sel, &[], &[], &probe)
        .unwrap();

    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    assert!(
        !patch_path.exists(),
        "LocaleFieldPatch MUST be atomically deleted after WAL recovery (no orphaned patch!)"
    );
    assert!(coord_retry.list_managed_installations().unwrap().is_empty());
    assert_eq!(
        coord_retry
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-uninstall")
            .count(),
        1
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_2_cross_install_handover_recovers_shared_locale_revert_wal_cleanly() {
    let base = fresh_base("p1_2_cross_wal");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(
        &cfg_path,
        "model = \"o3\"\n[desktop]\nlocaleOverride = \"en-US\"\n",
    )
    .unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    build_codex_portable_zip(&zip_v1, "1.0.0", VALID_CODEX_MAIN_JS);
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let probe = StaticProbe(vec![]);

    let make_coord = || {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone())
    };

    // --- Sub-case 1 (Codex exact scenario): A crashes mid-locale-revert -> B installs & localizes -> A retries ---
    let dest_a = apps_dir.join("codex-a");
    let dest_b = apps_dir.join("codex-b");
    let sel = UninstallSelection::default();
    let id_a;
    let patch_path;
    {
        let coord = make_coord();
        coord
            .install_or_update_codex_portable_from_archive(
                &zip_v1,
                &dest_a,
                &CodexArchiveInstallOptions::default(),
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();
        patch_path = coord.codex_locale_patch_path(&cfg_path).unwrap();
        id_a = coord.list_managed_installations().unwrap()[0]
            .install_id
            .clone();
        let plan_a = coord
            .preview_managed_uninstall(&id_a, &sel, &[], &[])
            .unwrap();

        // Crash A right after reverting config.toml to "en-US" and BEFORE deleting LocaleFieldPatch!
        let err = coord
            .execute_managed_uninstall_with_faults(
                &id_a,
                &plan_a,
                &sel,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::None,
                workbench::CrashPoint::MidCommittingAfter(1),
            )
            .unwrap_err();
        assert!(err.to_string().contains("MidCommittingAfter"));
    }

    // Confirm mid-crash state: config.toml="en-US", patch present, Committing WAL under CODEX_HOME!
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    assert!(patch_path.is_file());
    let shared_root = SharedStateRoot::with_base_dir(shared_dir.clone());
    let (_, cfg_state_dir) = shared_root.install_dir_for(&codex_home).unwrap();
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .any(|j| j.state == tx_engine::TxState::Committing
                && j.action == "uninstall-locale-revert")
    );

    // Now install & localize B (taking over shared CODEX_HOME!):
    // B MUST recover A's Committing WAL under CODEX_HOME FIRST so config.toml is back at "zh-CN",
    // NOT stuck at "en-US" with a dangling Committing WAL!
    let coord2 = make_coord();
    let res_b = coord2
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_b,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(res_b.relocalize_status, RelocalizeHandoffStatus::Applied);
    assert_eq!(
        res_b.localize_result.as_ref().unwrap().locale_status,
        workbench::coordinator::CodexLocaleUpdateStatus::AlreadyApplied,
        "after recovering A's interrupted revert WAL, config.toml is zh-CN matching LocaleFieldPatch (no false user conflict!)"
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .all(|j| !j.state.is_unresolved()),
        "zero unresolved WAL journals may remain under CODEX_HOME after B takes over!"
    );

    // Retry A's uninstall -> completes cleanly while preserving B's "zh-CN" and LocaleFieldPatch!
    let resumed_plan_a = coord2
        .preview_managed_uninstall(&id_a, &sel, &[], &[])
        .unwrap();
    coord2
        .execute_managed_uninstall(&id_a, &resumed_plan_a, &sel, &[], &[], &probe)
        .unwrap();
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );
    assert!(patch_path.is_file());
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .all(|j| !j.state.is_unresolved())
    );

    // --- Sub-case 2: B crashes mid-locale-revert -> C installs with `auto_relocalize: false` -> B retries ---
    let id_b = coord2.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let plan_b = coord2
        .preview_managed_uninstall(&id_b, &sel, &[], &[])
        .unwrap();
    let err_b = coord2
        .execute_managed_uninstall_with_faults(
            &id_b,
            &plan_b,
            &sel,
            &[],
            &[],
            &probe,
            workbench::UninstallFault::None,
            workbench::CrashPoint::MidCommittingAfter(1),
        )
        .unwrap_err();
    assert!(err_b.message.contains("MidCommittingAfter"));

    // Install C WITHOUT auto_relocalize (so C never reads/modifies config.toml)
    let dest_c = apps_dir.join("codex-c");
    coord2
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_c,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();

    // Retry B's uninstall -> even though C exists, B MUST still reconcile the interrupted
    // `uninstall-locale-revert` WAL under CODEX_HOME instead of leaving it in `Committing`!
    let resumed_plan_b = coord2
        .preview_managed_uninstall(&id_b, &sel, &[], &[])
        .unwrap();
    coord2
        .execute_managed_uninstall(&id_b, &resumed_plan_b, &sel, &[], &[], &probe)
        .unwrap();
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .all(|j| !j.state.is_unresolved()),
        "retrying B while C exists must still reconcile interrupted shared-config WAL!"
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );

    // Finally uninstalling C (the last copy) cleanly reverts config.toml back to "en-US" and deletes LocaleFieldPatch!
    let id_c = coord2.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let plan_c = coord2
        .preview_managed_uninstall(&id_c, &sel, &[], &[])
        .unwrap();
    coord2
        .execute_managed_uninstall(&id_c, &plan_c, &sel, &[], &[], &probe)
        .unwrap();
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    assert!(!patch_path.exists());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_1_running_codex_process_blocks_localize_without_mutating_shared_config_or_committing_wal() {
    let base = fresh_base("p1_1_proc_before_wal");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(
        &cfg_path,
        "model = \"o3\"\n[desktop]\nlocaleOverride = \"en-US\"\n",
    )
    .unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    build_codex_portable_zip(&zip_v1, "1.0.0", VALID_CODEX_MAIN_JS);

    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let idle_probe = StaticProbe(vec![]);
    let running_probe = StaticProbe(vec!["Codex.exe".into()]);

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        guard,
        AuditStore::open(audit_path),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path.clone());

    let dest_a = apps_dir.join("codex-a");
    let dest_b = apps_dir.join("codex-b");
    let sel = UninstallSelection::default();

    // 1. Install & localize A, then crash A's uninstall mid-`uninstall-locale-revert` WAL!
    coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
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

    // 2. Install B without auto_relocalize so A's `Committing` WAL stays intact under `CODEX_HOME`
    let install_b = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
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
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .any(|j| j.state == tx_engine::TxState::Committing
                && j.action == "uninstall-locale-revert")
    );

    // 3. While `Codex.exe` is RUNNING, call B's normal localize entry -> MUST reject BEFORE
    //    rolling back WAL or mutating `config.toml`!
    let proc_err = coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-b-running-blocked",
            &ConservativeDefaultSignatureVerifier,
            &running_probe,
        )
        .unwrap_err();
    assert!(
        proc_err.message.contains("Codex")
            || proc_err.message.contains("退出")
            || proc_err.message.contains("运行"),
        "expected running-process guidance, got: {proc_err}"
    );
    assert_eq!(
        fs::read(&cfg_path).unwrap(),
        cfg_bytes_before,
        "config.toml MUST NOT be modified while Codex.exe is running!"
    );
    assert_eq!(
        fs::read(&patch_path).unwrap(),
        patch_bytes_before,
        "LocaleFieldPatch MUST NOT be modified while Codex.exe is running!"
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .any(|j| j.state == tx_engine::TxState::Committing
                && j.action == "uninstall-locale-revert"),
        "Committing WAL MUST remain Committing when request is rejected by ProcessGuard!"
    );

    // 4. Once Codex exits, B's localize recovers the WAL cleanly and restores "zh-CN"!
    let loc_ok = coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-b-idle-ok",
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    assert_eq!(
        loc_ok.locale_status,
        workbench::coordinator::CodexLocaleUpdateStatus::AlreadyApplied
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .all(|j| !j.state.is_unresolved())
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_reverse_order_publish_recovery_rejects_install_id_rebind_and_preserves_a_and_b_journal() {
    let base = fresh_base("p1_reverse_id_rebind");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    let zip_b = downloads.join("codex-2.0.0.zip");
    let zip_a = downloads.join("codex-1.0.0.zip");
    build_codex_portable_zip(&zip_b, "2.0.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_a, "1.0.0", VALID_CODEX_MAIN_JS);

    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let probe = StaticProbe(vec![]);

    let make_coord = || {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone())
    };

    let dest_b = apps_dir.join("codex-b");
    let dest_a = apps_dir.join("codex-a");
    let b_marker_path;
    let b_marker_bytes_before;
    let b_asar_bytes_before;
    let a_record_before;

    // 1. B 2.0 publishes into `dest_b` with explicit `install_id = "shared-id"` and crashes
    //    AFTER directory rename and BEFORE managed registration & audit!
    {
        let coord = make_coord();
        let crash_err = coord
            .install_or_update_codex_portable_from_archive_with_fault(
                &zip_b,
                &dest_b,
                &CodexArchiveInstallOptions {
                    install_id: Some("shared-id".into()),
                    auto_relocalize: false,
                    ..CodexArchiveInstallOptions::default()
                },
                None,
                &ConservativeDefaultSignatureVerifier,
                &probe,
                installer::DirPublishFault::AfterNewPublishedBeforeAudit,
            )
            .unwrap_err();
        assert!(crash_err.message.contains("AfterNewPublishedBeforeAudit"));
        assert!(
            coord.list_managed_installations().unwrap().is_empty(),
            "B crashed before registration so managed registry must still be empty"
        );
        assert!(dest_b.join("Codex.exe").is_file());
        let (_, b_state_dir) = coord.shared_state.install_dir_for(&dest_b).unwrap();
        b_marker_path = b_state_dir.join("dir-publish.json");
        assert!(b_marker_path.is_file());
        b_marker_bytes_before = fs::read(&b_marker_path).unwrap();
        b_asar_bytes_before = fs::read(dest_b.join("resources").join("app.asar")).unwrap();

        // A new manager must refuse this second installation before it writes a byte.
        let attempt = || {
            coord.install_or_update_codex_portable_from_archive(
                &zip_a,
                &dest_a,
                &CodexArchiveInstallOptions {
                    install_id: Some("shared-id".into()),
                    auto_relocalize: false,
                    ..CodexArchiveInstallOptions::default()
                },
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
        };
        assert_eq!(
            attempt().unwrap_err().code,
            workbench::ErrorCode::InstallIdConflict
        );
        assert!(!dest_a.exists());
        assert!(coord.list_managed_installations().unwrap().is_empty());
        assert_eq!(fs::read(&b_marker_path).unwrap(), b_marker_bytes_before);

        // Model an upgrade from the historical format by keeping the original
        // journal and setting the new index aside in this isolated fixture only.
        let reservation = shared_dir.join(format!(
            "publish-{}.json",
            tx_engine::sha256_hex(b"shared-id")
        ));
        fs::rename(reservation, base.join("post-upgrade-reservation.json")).unwrap();

        // 2. A 1.0 installs at a DIFFERENT root `dest_a` using the SAME explicit `install_id = "shared-id"`.
        coord
            .install_or_update_codex_portable_from_archive(
                &zip_a,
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
        let managed = coord.list_managed_installations().unwrap();
        assert_eq!(managed.len(), 1);
        a_record_before = managed[0].clone();
        assert_eq!(a_record_before.install_id, "shared-id");
        assert_eq!(a_record_before.version, "1.0.0");
        assert_eq!(
            tx_engine::checked_path(&a_record_before.install_root).unwrap(),
            tx_engine::checked_path(&dest_a).unwrap()
        );
    }

    // 3. Restart -> scan -> invoke the normal desktop localize entry for B!
    //    Recovery MUST verify `(install_id, physical_root)` under `managed-installs.lock` and
    //    REJECT rebinding `"shared-id"` from A to B while preserving A's registration & B's journal!
    let coord_restarted = make_coord();
    let scan_report = workbench::scan::scan_all_apps(&coord_restarted, false).unwrap();
    assert!(scan_report.codex.detected);
    let b_asar = dest_b.join("resources").join("app.asar");
    let target_b = coord_restarted
        .resolve_install_target_from_asar("codex", &b_asar)
        .expect("restart scan must authorize pending dir-publish target B");

    let recover_err = coord_restarted
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "loc-b-after-a-bound",
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap_err();
    assert_eq!(recover_err.code, workbench::ErrorCode::InstallIdConflict);
    assert!(
        recover_err.message.contains("已绑定到其他安装目录") || recover_err.message.contains("复用"),
        "B publish recovery must reject cross-root install_id rebind under registry lock, got: {recover_err}"
    );

    // 4. Verify A's registration is 100% preserved, B's recovery journal is untouched, B was NOT
    //    localized, and zero bogus `app-install` audit was written for B!
    let managed_after = coord_restarted.list_managed_installations().unwrap();
    assert_eq!(
        managed_after.len(),
        1,
        "A must remain the sole managed record"
    );
    assert_eq!(
        managed_after[0], a_record_before,
        "A's ManagedInstallRecord must be completely untouched"
    );
    assert!(dest_a.join("Codex.exe").is_file());
    assert!(
        b_marker_path.is_file(),
        "B's dir-publish.json recovery journal MUST be preserved on ID binding conflict"
    );
    assert_eq!(
        fs::read(&b_marker_path).unwrap(),
        b_marker_bytes_before,
        "B's dir-publish.json must remain untouched (record_persisted=false, audit_committed=false)"
    );
    assert_eq!(
        fs::read(&b_asar).unwrap(),
        b_asar_bytes_before,
        "B's app.asar must NOT be modified when publish recovery is rejected"
    );
    assert_eq!(
        coord_restarted
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-install")
            .count(),
        1,
        "only A's app-install audit may exist; B's conflicted recovery must NOT write audit"
    );

    // 5. Retrying the public archive install entry on B must ALSO reject and preserve A + B's journal!
    let retry_err = coord_restarted
        .install_or_update_codex_portable_from_archive(
            &zip_b,
            &dest_b,
            &CodexArchiveInstallOptions {
                install_id: Some("shared-id".into()),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap_err();
    assert!(
        retry_err.message.contains("已绑定到其他安装目录") || retry_err.message.contains("复用"),
        "retrying B archive install must also reject cross-root install_id rebind, got: {retry_err}"
    );
    assert_eq!(
        coord_restarted.list_managed_installations().unwrap(),
        vec![a_record_before]
    );
    assert!(b_marker_path.is_file());

    let _ = fs::remove_dir_all(&base);
}
