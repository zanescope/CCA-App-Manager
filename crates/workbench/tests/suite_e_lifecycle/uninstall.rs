use super::*;

fn uninstall_fixture(
    base: &Path,
    target: &str,
) -> (OperationCoordinator, String, PathBuf, PathBuf) {
    let profile = base.join("profile");
    fs::create_dir_all(&profile).unwrap();
    fs::write(profile.join("config.toml"), b"# preserved\n").unwrap();
    fs::write(profile.join("state_5.sqlite"), b"history").unwrap();
    let dest = base.join(target);
    let archive = base.join("client.zip");
    build_codex_portable_zip(&archive, "1.0.0", VALID_CODEX_MAIN_JS);
    let guard = PathGuard::empty();
    guard.allow_root(base).unwrap();
    let coordinator = OperationCoordinator::new(
        // The L4 switch guard rejects linked state ancestors, including
        // macOS's /var alias. Keep the profile spelling to test alias handling.
        SharedStateRoot::with_base_dir(base.canonicalize().unwrap().join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(profile.join("config.toml"));
    coordinator
        .install_or_update_codex_portable_from_archive(
            &archive,
            &dest,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..Default::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &StaticProbe(vec![]),
        )
        .unwrap();
    let id = coordinator.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    (coordinator, id, profile, dest)
}

#[test]
fn profile_subtrees_cannot_be_deleted_as_l1_or_l3() {
    for target in ["profile/sessions", "profile/archived_sessions/copy", "app"] {
        let base = tempfile::tempdir().unwrap();
        let (coord, id, profile, dest) = uninstall_fixture(base.path(), target);
        let cache = [profile.join("state_5.sqlite")];
        let selection = UninstallSelection {
            include_l3_caches: target == "app",
            ..Default::default()
        };
        let reject = coord
            .preview_managed_uninstall(&id, &selection, &cache, &[])
            .unwrap_err();
        assert_eq!(reject.code, workbench::ErrorCode::UnsafePath);
        // Even a caller holding an engine-generated plan cannot bypass host-level protections.
        let record = installer::get_managed_install(&coord.shared_state, &id)
            .unwrap()
            .unwrap();
        let plan = installer::build_uninstall_plan(
            &coord.shared_state,
            &record,
            &selection,
            &cache,
            std::slice::from_ref(&profile),
        )
        .unwrap();
        let reject = coord
            .execute_managed_uninstall(&id, &plan, &selection, &cache, &[], &StaticProbe(vec![]))
            .unwrap_err();
        assert_eq!(reject.code, workbench::ErrorCode::UnsafePath);
        assert!(dest.join("Codex.exe").exists());
        assert_eq!(
            fs::read(profile.join("state_5.sqlite")).unwrap(),
            b"history"
        );
        assert!(
            installer::inspect_pending_uninstall_plan(&coord.shared_state, &dest)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn legitimate_portable_child_and_known_cache_are_removable_without_history() {
    for target in ["profile/zh-cn-patched", "profile/custom-copy"] {
        let base = tempfile::tempdir().unwrap();
        let (coord, id, profile, dest) = uninstall_fixture(base.path(), target);
        fs::create_dir(profile.join("Cache")).unwrap();
        fs::write(profile.join("Cache/data"), b"cache").unwrap();
        fs::create_dir(profile.join("sessions")).unwrap();
        fs::write(profile.join("sessions/test.jsonl"), b"dialogue").unwrap();
        let selection = UninstallSelection {
            include_l3_caches: true,
            ..Default::default()
        };
        let plan = coord
            .preview_managed_uninstall(&id, &selection, &[], &[])
            .unwrap();
        coord
            .execute_managed_uninstall(&id, &plan, &selection, &[], &[], &StaticProbe(vec![]))
            .unwrap();
        assert!(!dest.exists() && !profile.join("Cache").exists());
        assert_eq!(
            fs::read(profile.join("sessions/test.jsonl")).unwrap(),
            b"dialogue"
        );
        assert_eq!(
            fs::read(profile.join("config.toml")).unwrap(),
            b"# preserved\n"
        );
        assert_eq!(
            fs::read(profile.join("state_5.sqlite")).unwrap(),
            b"history"
        );
    }
}

#[test]
fn interrupted_deletion_must_still_be_authorized_for_the_current_home() {
    for l4 in [false, true] {
        let base = tempfile::tempdir().unwrap();
        let (coord, id, profile, dest) = uninstall_fixture(base.path(), "profile/zh-cn-patched");
        fs::create_dir(profile.join("Cache")).unwrap();
        let selection = UninstallSelection {
            include_l3_caches: !l4,
            include_l4_user_data: l4,
            confirm_l4_data_loss: l4,
            ..Default::default()
        };
        let probe = StaticProbe(vec![]);
        let plan = coord
            .preview_managed_uninstall(&id, &selection, &[], &[])
            .unwrap();
        let crash = coord
            .execute_managed_uninstall_with_fault(
                &id,
                &plan,
                &selection,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::BeforeDeleteAfterJournal,
            )
            .unwrap_err();
        assert!(
            crash.message.contains("BeforeDeleteAfterJournal"),
            "unexpected error before fault injection (l4={l4}): {crash:?}"
        );
        let moved = coord.with_codex_config_path(base.path().join("different/config.toml"));
        let preview = moved
            .preview_managed_uninstall(&id, &UninstallSelection::default(), &[], &[])
            .unwrap_err();
        assert_eq!(preview.code, workbench::ErrorCode::UnsafePath);
        let reject = moved
            .execute_managed_uninstall(&id, &plan, &selection, &[], &[], &probe)
            .unwrap_err();
        assert_eq!(reject.code, workbench::ErrorCode::UnsafePath);
        assert!(dest.join("Codex.exe").exists() && profile.join("Cache").exists());
        assert_eq!(
            fs::read(profile.join("state_5.sqlite")).unwrap(),
            b"history"
        );
        assert!(
            installer::inspect_pending_uninstall_plan(&moved.shared_state, &dest)
                .unwrap()
                .is_some()
        );
        if !l4 {
            // Simulate a crash after L1 and the empty cache were removed but
            // before the deletion phase was persisted. Only the fixture is affected.
            let root = base.path().canonicalize().unwrap();
            let source = dest.canonicalize().unwrap();
            let removed = root.join("removed-copy");
            assert_eq!(source, root.join("profile/zh-cn-patched"));
            assert!(removed.starts_with(&root) && !removed.exists());
            fs::rename(source, &removed).unwrap();
            fs::remove_dir(profile.join("Cache")).unwrap();
            let original = moved.with_codex_config_path(profile.join("config.toml"));
            let resumed = original
                .preview_managed_uninstall(&id, &selection, &[], &[])
                .unwrap();
            original
                .execute_managed_uninstall(&id, &resumed, &selection, &[], &[], &probe)
                .unwrap();
            assert!(!dest.exists());
            assert!(removed.join("Codex.exe").exists());
            assert_eq!(
                fs::read(profile.join("state_5.sqlite")).unwrap(),
                b"history"
            );
        }
    }
}

#[test]
fn non_l4_codex_home_is_already_locked_at_the_last_pre_delete_check() {
    struct CompetingWriter<'a> {
        shared: &'a SharedStateRoot,
        home: &'a Path,
        checks: std::cell::Cell<u32>,
    }
    impl ProcessProbe for CompetingWriter<'_> {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            let previous = self.checks.get();
            self.checks.set(previous + 1);
            if previous > 0 {
                assert!(
                    matches!(
                        self.shared
                            .try_acquire_lock(self.home, "other", "race", "config-edit"),
                        Err(tx_engine::TxError::TargetLocked { .. })
                    ),
                    "a concurrent profile writer could acquire CODEX_HOME during deletion"
                );
            }
            Ok(Vec::new())
        }
    }
    for include_l2_tool_state in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let (coord, id, profile, dest) = uninstall_fixture(&base, "app");
        let selection = UninstallSelection {
            include_l2_tool_state,
            ..Default::default()
        };
        let plan = coord
            .preview_managed_uninstall(&id, &selection, &[], &[])
            .unwrap();
        let competitor = CompetingWriter {
            shared: &coord.shared_state,
            home: &profile,
            checks: 0.into(),
        };
        coord
            .execute_managed_uninstall(&id, &plan, &selection, &[], &[], &competitor)
            .unwrap();
        assert!(competitor.checks.get() >= 2);
        assert!(!dest.exists());
        assert_eq!(
            fs::read(profile.join("config.toml")).unwrap(),
            b"# preserved\n"
        );
        assert!(coord
            .shared_state
            .try_acquire_lock(&profile, "other", "after", "config-edit")
            .is_ok());
    }
}

#[test]
fn client_restarted_after_preflight_blocks_locked_uninstall() {
    struct Restarting(std::cell::Cell<bool>);
    impl ProcessProbe for Restarting {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(if self.0.replace(true) {
                vec!["Codex.exe".into()]
            } else {
                vec![]
            })
        }
    }
    let base = tempfile::tempdir().unwrap();
    let (coord, id, profile, dest) = uninstall_fixture(base.path(), "app");
    let selection = UninstallSelection::default();
    let plan = coord
        .preview_managed_uninstall(&id, &selection, &[], &[])
        .unwrap();
    let reject = coord
        .execute_managed_uninstall(&id, &plan, &selection, &[], &[], &Restarting(false.into()))
        .unwrap_err();
    assert_eq!(reject.code, workbench::ErrorCode::ProcessRunning);
    assert!(
        installer::inspect_pending_uninstall_plan(&coord.shared_state, &dest)
            .unwrap()
            .is_none()
    );
    assert!(dest.join("Codex.exe").exists());
    assert_eq!(
        fs::read(profile.join("state_5.sqlite")).unwrap(),
        b"history"
    );
}

#[test]
fn suite_e2_codex_portable_zip_install_localize_upgrade_handoff_and_safe_uninstall() {
    let base = fresh_base("handoff");
    let downloads = base.join("downloads");
    let managed_root = base.join("managed_apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&managed_root).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    // Seed pre-existing user config & chat history in L4 user data directory
    let config_path = codex_home.join("config.toml");
    let chat_db = codex_home.join("state_5.sqlite");
    fs::write(
        &config_path,
        "# 用户模型配置不可丢失\nmodel = \"o3\"\n[projects]\nwork = \"D:/code\"\n",
    )
    .unwrap();
    fs::write(&chat_db, b"USER-CHAT-HISTORY-SQLITE").unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    let zip_v2 = downloads.join("codex-2.0.0.zip");
    let zip_v3_incompat = downloads.join("codex-3.0.0-incompat.zip");
    build_codex_portable_zip(&zip_v1, "1.0.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_v2, "2.0.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_v3_incompat, "3.0.0", INCOMPATIBLE_CODEX_MAIN_JS);

    let guard = PathGuard::empty();
    guard.allow_root(&managed_root).unwrap();
    guard.allow_root(&codex_home).unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_state")),
        guard,
        AuditStore::open(base.join("audit").join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(config_path.clone());

    let probe = StaticProbe(vec![]);
    let dest = managed_root.join("codex-portable");

    // 1. Fresh offline `.zip` install v1.0.0 + automatic localization
    let install_v1 = coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(install_v1.detected_version, "1.0.0");
    assert_eq!(
        install_v1.relocalize_status,
        RelocalizeHandoffStatus::Applied
    );
    assert!(install_v1.localize_result.is_some());
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&config_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );
    let managed = coordinator.list_managed_installations().unwrap();
    assert_eq!(managed.len(), 1);
    assert_eq!(managed[0].version, "1.0.0");
    let install_id = managed[0].install_id.clone();

    // P2-2: Verify `app-install` audit recorded the real detected version "1.0.0" (never "pending-detect"!).
    let install_audits: Vec<_> = coordinator
        .audit_store
        .list()
        .unwrap()
        .into_iter()
        .filter(|r| r.action == "app-install")
        .collect();
    assert_eq!(install_audits.len(), 1);
    assert!(
        install_audits[0].note.contains("1.0.0") && !install_audits[0].note.contains("pending"),
        "app-install audit must record real version, got: {}",
        install_audits[0].note
    );

    // 2. Upgrade to v2.0.0 with unverified signature & accept_unverified_upgrade = false ->
    //    MUST pause at AwaitingBaselineConfirmation and retain v1.0.0 BackupSet untouched!
    let upgrade_v2_paused = coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &dest,
            &CodexArchiveInstallOptions {
                auto_relocalize: true,
                accept_unverified_upgrade: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(upgrade_v2_paused.detected_version, "2.0.0");
    assert_eq!(
        upgrade_v2_paused.baseline_state_after_publish,
        InstallBaselineState::UnverifiedVersionChange
    );
    assert_eq!(
        upgrade_v2_paused.relocalize_status,
        RelocalizeHandoffStatus::AwaitingBaselineConfirmation
    );
    let (_, state_dir) = coordinator.shared_state.install_dir_for(&dest).unwrap();
    let backups_dir = coordinator.shared_state.backups_dir_for(&state_dir);
    assert_eq!(
        load_active_backup(&backups_dir)
            .unwrap()
            .unwrap()
            .app_version,
        "1.0.0",
        "old v1.0.0 BackupSet must remain preserved until upgrade baseline is confirmed"
    );

    // 2b. Suite E-#2 direct user confirmation of the SAME unverified v2.0.0 using the SAME
    //     `ConservativeDefaultSignatureVerifier` (`accept_unverified_upgrade = true`) ->
    //     records new `RecordedLocalInitialBaseline` BackupSet for 2.0.0 and localizes cleanly!
    let upgrade_v2_confirmed_unverified = coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &dest,
            &CodexArchiveInstallOptions {
                auto_relocalize: true,
                accept_unverified_upgrade: true,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(
        upgrade_v2_confirmed_unverified.baseline_state_after_publish,
        InstallBaselineState::UnverifiedVersionChange
    );
    assert_eq!(
        upgrade_v2_confirmed_unverified.relocalize_status,
        RelocalizeHandoffStatus::Applied
    );
    let active_v2 = load_active_backup(&backups_dir).unwrap().unwrap();
    assert_eq!(active_v2.app_version, "2.0.0");
    assert_eq!(
        active_v2.baseline_provenance,
        electron_state::BaselineProvenance::RecordedLocalInitialBaseline
    );

    // 3. Upgrade v2.0.0 -> v2.1.0 with `VerifiedOfficialSig` (`VerifiedUpstreamUpgrade`) ->
    //    auto-archives old v2.0.0 BackupSet and auto-relocalizes v2.1.0 automatically!
    let zip_v21 = downloads.join("codex-2.1.0.zip");
    build_codex_portable_zip(&zip_v21, "2.1.0", VALID_CODEX_MAIN_JS);
    let upgrade_v21_official = coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v21,
            &dest,
            &CodexArchiveInstallOptions::default(),
            &VerifiedOfficialSig,
            &probe,
        )
        .unwrap();
    assert_eq!(
        upgrade_v21_official.baseline_state_after_publish,
        InstallBaselineState::VerifiedUpstreamUpgrade
    );
    assert_eq!(
        upgrade_v21_official.relocalize_status,
        RelocalizeHandoffStatus::Applied
    );
    assert_eq!(
        load_active_backup(&backups_dir)
            .unwrap()
            .unwrap()
            .app_version,
        "2.1.0"
    );

    // 4. Upgrade to incompatible v3.0.0 (ambiguous `enable_i18n`) ->
    //    MUST preserve launchable v3.0.0 client and report `SkippedIncompatibleClient`!
    let upgrade_v3_incompat = coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v3_incompat,
            &dest,
            &CodexArchiveInstallOptions::default(),
            &VerifiedOfficialSig,
            &probe,
        )
        .unwrap();
    assert_eq!(upgrade_v3_incompat.detected_version, "3.0.0");
    assert_eq!(
        upgrade_v3_incompat.relocalize_status,
        RelocalizeHandoffStatus::SkippedIncompatibleClient
    );
    assert!(
        adapter_codex::validate_codex_portable_source(&dest).is_ok(),
        "upgraded v3.0.0 client must remain intact and launchable even when localization is skipped"
    );
    assert!(
        coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .any(|r| r.action == "handoff-relocalize-skipped"),
        "skipped handoff must be audited"
    );

    // 5. Default L1 + L2 safe uninstall: removes app body & backups, cleanly reverts `desktop.localeOverride`,
    //    and 100% preserves L4 user config comments/models & chat history!
    let default_sel = UninstallSelection::default();
    let plan = coordinator
        .preview_managed_uninstall(&install_id, &default_sel, &[], &[])
        .unwrap();
    assert_eq!(plan.preserved_user_data, vec![codex_home.clone()]);

    let report = coordinator
        .execute_managed_uninstall(&install_id, &plan, &default_sel, &[], &[], &probe)
        .unwrap();
    assert!(!dest.exists());
    assert!(!backups_dir.exists());
    assert_eq!(report.preserved_user_data, vec![codex_home.clone()]);
    assert!(coordinator.list_managed_installations().unwrap().is_empty());
    assert!(coordinator
        .load_registered_portable_installations()
        .is_empty());

    // L4 user data 100% preserved, and CCA's `desktop.localeOverride` cleanly undone!
    assert_eq!(fs::read(&chat_db).unwrap(), b"USER-CHAT-HISTORY-SQLITE");
    let final_cfg = fs::read_to_string(&config_path).unwrap();
    assert!(final_cfg.contains("# 用户模型配置不可丢失"));
    assert!(final_cfg.contains("model = \"o3\""));
    assert_eq!(read_current_locale_override(&final_cfg).unwrap(), None);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_c_uninstall_after_audit_before_post_hook_and_after_record_before_marker_recovery() {
    let base = fresh_base("p1c_post_hook");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    let zip_v1 = downloads.join("codex-1.2.0.zip");
    build_codex_portable_zip(&zip_v1, "1.2.0", VALID_CODEX_MAIN_JS);

    let dest = apps_dir.join("codex-p1c");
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

    // --- Part 1: Crash at `AfterAuditBeforePostHook` -> restart replays post-hook with EXACTLY 1 audit! ---
    let install_id;
    let plan;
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
        install_id = coord.list_managed_installations().unwrap()[0]
            .install_id
            .clone();
        plan = coord
            .preview_managed_uninstall(&install_id, &sel, &[], &[])
            .unwrap();
        let interrupted = coord
            .execute_managed_uninstall_with_fault(
                &install_id,
                &plan,
                &sel,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::BeforeDeleteAfterJournal,
            )
            .unwrap_err();
        assert!(interrupted.message.contains("BeforeDeleteAfterJournal"));
        let asar = dest.join("resources/app.asar");
        let before = fs::read(&asar).unwrap();
        let refused = coord
            .execute_guarded_versioned_restore_by_asar_path(
                "codex",
                &asar,
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap_err();
        assert_eq!(refused.code, workbench::ErrorCode::ManualReviewRequired);
        assert_eq!(fs::read(&asar).unwrap(), before);
        assert!(
            installer::inspect_pending_uninstall_plan(&coord.shared_state, &dest)
                .unwrap()
                .is_some()
        );
        let err = coord
            .execute_managed_uninstall_with_fault(
                &install_id,
                &plan,
                &sel,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::AfterAuditBeforePostHook,
            )
            .unwrap_err();
        assert!(err.to_string().contains("AfterAuditBeforePostHook"));
    }

    // Restart with brand-new coordinator (`AppState` restart!)
    let coord_after_crash = make_coord();
    assert_eq!(
        coord_after_crash
            .list_managed_installations()
            .unwrap()
            .len(),
        1,
        "ManagedInstallRecord MUST remain until post_audit_hook finishes!"
    );
    assert_eq!(
        coord_after_crash
            .load_registered_portable_installations()
            .len(),
        1,
        "portable registration not yet removed before post_audit_hook"
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN"),
        "localeOverride not yet reverted before post_audit_hook"
    );
    assert_eq!(
        coord_after_crash
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-uninstall")
            .count(),
        1
    );

    // Replay preview & execute after restart -> completes post_audit_hook, deletes record & marker, audit stays 1!
    let replay_plan = coord_after_crash
        .preview_managed_uninstall(&install_id, &sel, &[], &[])
        .unwrap();
    assert_eq!(replay_plan.plan_digest, plan.plan_digest);
    coord_after_crash
        .execute_managed_uninstall(&install_id, &replay_plan, &sel, &[], &[], &probe)
        .unwrap();

    assert!(coord_after_crash
        .list_managed_installations()
        .unwrap()
        .is_empty());
    assert!(coord_after_crash
        .load_registered_portable_installations()
        .is_empty());
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap()).unwrap(),
        None,
        "desktop.localeOverride MUST be cleanly reverted on replay!"
    );
    assert_eq!(
        coord_after_crash
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-uninstall")
            .count(),
        1,
        "replaying post_audit_hook MUST NOT emit a duplicate app-uninstall audit!"
    );

    // --- Part 2: Crash at `AfterRecordRemovalBeforeMarkerCleanup` -> future reinstall MUST NOT be blocked! ---
    let coord2 = make_coord();
    coord2
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    let id2 = coord2.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let plan2 = coord2
        .preview_managed_uninstall(&id2, &sel, &[], &[])
        .unwrap();
    let err2 = coord2
        .execute_managed_uninstall_with_fault(
            &id2,
            &plan2,
            &sel,
            &[],
            &[],
            &probe,
            workbench::UninstallFault::AfterRecordRemovalBeforeMarkerCleanup,
        )
        .unwrap_err();
    assert!(err2
        .message
        .contains("AfterRecordRemovalBeforeMarkerCleanup"));
    assert!(coord2.list_managed_installations().unwrap().is_empty());

    // Immediately reinstall to the exact same `dest` -> completed leftover `uninstall-tx.json` is auto-cleaned!
    let reinstalled = coord2
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(reinstalled.detected_version, "1.2.0");
    assert!(dest.is_dir());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn l4_uninstall_refuses_deleting_codex_home_containing_coexisting_store_portable_copy() {
    let base = fresh_base("l4_nested_store");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let chat_db = codex_home.join("state_5.sqlite");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    fs::write(&chat_db, b"USER-CHATS").unwrap();

    let zip_v1 = downloads.join("codex-1.6.0.zip");
    build_codex_portable_zip(&zip_v1, "1.6.0", VALID_CODEX_MAIN_JS);

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path.clone());

    let probe = StaticProbe(vec![]);
    let dest_zip = apps_dir.join("codex-zip");
    coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_zip,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    let zip_id = coordinator.list_managed_installations().unwrap()[0]
        .install_id
        .clone();

    // Co-exist an M2.1 Store portable copy at `<codex_home>/zh-cn-patched`!
    let store_copy = codex_home.join("zh-cn-patched");
    {
        let asar_path = store_copy.join("resources").join("app.asar");
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("codex-desktop", "1.6.0")
            .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let header_sha = builder.write_to_disk(&asar_path).unwrap();
        fs::write(
            store_copy.join("Codex.exe"),
            build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
        )
        .unwrap();
    }
    let store_exe_bytes = fs::read(store_copy.join("Codex.exe")).unwrap();

    // Previewing L4 deletion of `<codex_home>` while `<codex_home>/zh-cn-patched` co-exists MUST fail!
    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let preview_err = coordinator
        .preview_managed_uninstall(&zip_id, &l4_sel, &[], &[])
        .unwrap_err();
    assert!(
        preview_err.message.contains("并存安装") || preview_err.message.contains("包含另一处"),
        "expected nested-install L4 refusal, got: {preview_err}"
    );

    // Even if caller holds a raw engine-built L4 plan and calls `execute_managed_uninstall` directly, MUST fail!
    let rec = installer::get_managed_install(&coordinator.shared_state, &zip_id)
        .unwrap()
        .unwrap();
    let raw_l4_plan = installer::build_uninstall_plan(
        &coordinator.shared_state,
        &rec,
        &l4_sel,
        &[],
        std::slice::from_ref(&codex_home),
    )
    .unwrap();
    let exec_err = coordinator
        .execute_managed_uninstall(&zip_id, &raw_l4_plan, &l4_sel, &[], &[], &probe)
        .unwrap_err();
    assert!(
        exec_err.message.contains("并存安装") || exec_err.message.contains("包含另一处"),
        "expected execute-time nested-install L4 refusal, got: {exec_err}"
    );

    // Co-existing Store portable copy, config.toml, and chats remain 100% intact!
    assert_eq!(
        fs::read(store_copy.join("Codex.exe")).unwrap(),
        store_exe_bytes
    );
    assert!(cfg_path.is_file());
    assert_eq!(fs::read(&chat_db).unwrap(), b"USER-CHATS");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn l4_concurrent_publish_lock_and_post_preview_coexisting_install_blocked() {
    let base = fresh_base("l4_concurrency");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let chat_db = codex_home.join("state_5.sqlite");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    fs::write(&chat_db, b"CONCURRENT-L4-CHATS").unwrap();

    let zip_v1 = downloads.join("codex-1.7.0.zip");
    build_codex_portable_zip(&zip_v1, "1.7.0", VALID_CODEX_MAIN_JS);

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path.clone());

    let probe = StaticProbe(vec![]);
    let dest_zip = apps_dir.join("codex-zip");
    coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_zip,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    let zip_id = coordinator.list_managed_installations().unwrap()[0]
        .install_id
        .clone();

    // 1. Preview L4 uninstall BEFORE any coexisting Store copy exists -> preview succeeds!
    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let l4_plan = coordinator
        .preview_managed_uninstall(&zip_id, &l4_sel, &[], &[])
        .unwrap();

    // 2. Concurrent lock contention: while another instance holds the `codex_home` parent lock
    //    (e.g. cloning a portable copy into `<codex_home>/zh-cn-patched`), L4 uninstall is blocked!
    {
        let _parent_holder = coordinator
            .shared_state
            .try_acquire_lock(
                &codex_home,
                workbench::default_flavor_id(),
                "other-clone-tx",
                "codex-portable-clone-parent",
            )
            .unwrap();
        let lock_err = coordinator
            .execute_managed_uninstall(&zip_id, &l4_plan, &l4_sel, &[], &[], &probe)
            .unwrap_err();
        assert!(
            lock_err.message.contains("占用") || lock_err.message.contains("锁") || lock_err.message.contains("locked"),
            "L4 uninstall must fail with lock contention when codex_home is locked, got: {lock_err}"
        );
        assert!(dest_zip.is_dir());
        assert!(chat_db.is_file());
    }

    // 3. Post-preview TOCTOU race: another instance finishes publishing `<codex_home>/zh-cn-patched`
    //    AFTER `l4_plan` was previewed and BEFORE `execute_managed_uninstall` runs!
    let store_copy = codex_home.join("zh-cn-patched");
    {
        let asar_path = store_copy.join("resources").join("app.asar");
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("codex-desktop", "1.7.0")
            .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let header_sha = builder.write_to_disk(&asar_path).unwrap();
        fs::write(
            store_copy.join("Codex.exe"),
            build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
        )
        .unwrap();
    }
    let race_err = coordinator
        .execute_managed_uninstall(&zip_id, &l4_plan, &l4_sel, &[], &[], &probe)
        .unwrap_err();
    assert!(
        race_err.message.contains("并存安装") || race_err.message.contains("包含另一处"),
        "lock-inner pre_delete_guard must block post-preview coexisting install, got: {race_err}"
    );
    assert!(store_copy.join("Codex.exe").is_file());
    assert_eq!(fs::read(&chat_db).unwrap(), b"CONCURRENT-L4-CHATS");
    assert!(dest_zip.is_dir());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_1_l4_uninstall_blocks_published_unregistered_custom_copy_under_codex_home() {
    let base = fresh_base("p1_1_unreg_custom_b");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let chat_db = codex_home.join("state_5.sqlite");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    fs::write(&chat_db, b"PRECIOUS-CHATS").unwrap();

    let zip_a = downloads.join("codex-a-1.0.0.zip");
    let zip_b = downloads.join("codex-b-1.5.0.zip");
    build_codex_portable_zip(&zip_a, "1.0.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_b, "1.5.0", VALID_CODEX_MAIN_JS);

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

    let dest_a = apps_dir.join("codex-a");
    let custom_b = codex_home.join("custom-unregistered-b");
    let install_id_a;
    let b_marker_path;
    {
        let coord = make_coord();
        coord
            .install_or_update_codex_portable_from_archive(
                &zip_a,
                &dest_a,
                &CodexArchiveInstallOptions::default(),
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();
        install_id_a = coord.list_managed_installations().unwrap()[0]
            .install_id
            .clone();

        // Publish B into a CUSTOM subdir inside `codex_home` and crash AFTER rename, BEFORE registration!
        let err = coord
            .install_or_update_codex_portable_from_archive_with_fault(
                &zip_b,
                &custom_b,
                &CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..CodexArchiveInstallOptions::default()
                },
                None,
                &ConservativeDefaultSignatureVerifier,
                &probe,
                workbench::DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
            )
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("AfterNewRenamedBeforeNewPublishedJournal"));
        let (_, b_state_dir) = coord.shared_state.install_dir_for(&custom_b).unwrap();
        b_marker_path = b_state_dir.join("dir-publish.json");
    }

    // Verify restart preconditions: B's files & recovery marker exist, while B is NOT registered yet!
    assert!(custom_b.join("Codex.exe").is_file());
    assert!(b_marker_path.is_file());
    let b_exe_bytes = fs::read(custom_b.join("Codex.exe")).unwrap();
    let b_marker_bytes = fs::read(&b_marker_path).unwrap();

    let coord_after_restart = make_coord();
    assert_eq!(
        coord_after_restart
            .list_managed_installations()
            .unwrap()
            .len(),
        1,
        "only A is in managed-installs.json before B finishes recovery"
    );

    // 1. A's L4 preview MUST refuse to delete `codex_home` because unpublished/unregistered B lives under it!
    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let preview_err = coord_after_restart
        .preview_managed_uninstall(&install_id_a, &l4_sel, &[], &[])
        .unwrap_err();
    assert!(
        preview_err.message.contains("并存安装") || preview_err.message.contains("包含另一处"),
        "L4 preview must block when an unregistered published copy lives under CODEX_HOME, got: {preview_err}"
    );

    // 2. Even bypassing preview with an engine-built L4 plan, execution MUST refuse!
    let rec_a = installer::get_managed_install(&coord_after_restart.shared_state, &install_id_a)
        .unwrap()
        .unwrap();
    let raw_l4_plan = installer::build_uninstall_plan(
        &coord_after_restart.shared_state,
        &rec_a,
        &l4_sel,
        &[],
        std::slice::from_ref(&codex_home),
    )
    .unwrap();
    let exec_err = coord_after_restart
        .execute_managed_uninstall(&install_id_a, &raw_l4_plan, &l4_sel, &[], &[], &probe)
        .unwrap_err();
    assert!(
        exec_err.message.contains("并存安装") || exec_err.message.contains("包含另一处"),
        "L4 execute must also block, got: {exec_err}"
    );

    // 3. Assert B's program, B's recovery marker, config.toml, and chats are 100% preserved!
    assert_eq!(fs::read(custom_b.join("Codex.exe")).unwrap(), b_exe_bytes);
    assert_eq!(fs::read(&b_marker_path).unwrap(), b_marker_bytes);
    assert!(cfg_path.is_file());
    assert_eq!(fs::read(&chat_db).unwrap(), b"PRECIOUS-CHATS");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p2_3_interrupted_uninstall_after_files_deleted_finalizes_cleanly_even_after_new_install_b() {
    let base = fresh_base("p2_3_post_delete_resume");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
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

    let dest_a = apps_dir.join("codex-a");
    let id_a;
    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };

    // 1. Install A, then crash A's L4 uninstall AFTER `files_deleted = true` and BEFORE audit!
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
        id_a = coord.list_managed_installations().unwrap()[0]
            .install_id
            .clone();
        let plan_a = coord
            .preview_managed_uninstall(&id_a, &l4_sel, &[], &[])
            .unwrap();
        let crash_err = coord
            .execute_managed_uninstall_with_fault(
                &id_a,
                &plan_a,
                &l4_sel,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::AfterPathBeforeAudit,
            )
            .unwrap_err();
        assert!(crash_err.message.contains("AfterPathBeforeAudit"));
        assert!(!dest_a.exists());
        assert!(!codex_home.exists());
        assert_eq!(
            coord
                .audit_store
                .list()
                .unwrap()
                .iter()
                .filter(|r| r.action == "app-uninstall")
                .count(),
            0
        );
    }

    // 2. Recreate `codex_home` with brand-new chats AND install a new copy B inside `codex_home`!
    fs::create_dir_all(&codex_home).unwrap();
    let new_chats = codex_home.join("new_chats.sqlite");
    fs::write(&cfg_path, "model = \"new-b\"\n").unwrap();
    fs::write(&new_chats, b"BRAND-NEW-B-CHATS").unwrap();
    let dest_b = codex_home.join("custom-b");

    let coord_after = make_coord();
    coord_after
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_b,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    let b_exe_bytes = fs::read(dest_b.join("Codex.exe")).unwrap();

    // 3. Now preview & finalize A's already-deleted uninstall -> MUST succeed without touching B or new chats!
    let resumed_plan_a = coord_after
        .preview_managed_uninstall(&id_a, &UninstallSelection::default(), &[], &[])
        .unwrap();
    assert!(resumed_plan_a.resuming_interrupted_tx);
    assert!(resumed_plan_a.files_already_deleted);

    let confirmed_sel_a = UninstallSelection {
        confirm_l4_data_loss: true,
        ..resumed_plan_a.effective_selection.clone()
    };
    coord_after
        .execute_managed_uninstall(&id_a, &resumed_plan_a, &confirmed_sel_a, &[], &[], &probe)
        .unwrap();

    // 4. Verify A finalized cleanly with EXACTLY 1 `app-uninstall` audit, while B & new chats remain 100% intact!
    let remaining = coord_after.list_managed_installations().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_ne!(remaining[0].install_id, id_a);
    assert_eq!(
        coord_after
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-uninstall")
            .count(),
        1,
        "finalizing A must commit exactly ONE app-uninstall audit!"
    );
    assert_eq!(fs::read(dest_b.join("Codex.exe")).unwrap(), b_exe_bytes);
    assert_eq!(fs::read(&new_chats).unwrap(), b"BRAND-NEW-B-CHATS");
    assert!(cfg_path.is_file());

    let _ = fs::remove_dir_all(&base);
}
