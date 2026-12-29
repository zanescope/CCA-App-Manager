use super::*;

fn install_shared_cli(
    dir: &Path,
    id: &str,
    fault: installer::CliInstallFault,
) -> installer::Result<installer::CliInstallOutcome> {
    let source = dir.join(format!("{id}.bin"));
    fs::write(&source, id.as_bytes()).unwrap();
    let hash = sha256_hex(id.as_bytes());
    installer::install_or_upgrade_cli_binary_with_fault(
        &SharedStateRoot::with_base_dir(dir.join("shared")),
        id,
        id,
        "1.0.0",
        &format!("{id}.exe"),
        &source,
        &hash,
        ManifestProvenance::UserSuppliedLocal {
            source_path: source.clone(),
            manifest_sha256: hash.clone(),
        },
        &dir.join("bin"),
        &FilePathEnvStore::new(dir.join("user-path")),
        &format!("install-{id}"),
        "test",
        &MemoryAuditSink::new(),
        fault,
    )
}

#[test]
fn shared_cli_uninstall_preserves_the_survivor_even_when_added_during_recovery() {
    use installer::CliInstallFault;
    for replay in [false, true] {
        let dir = fresh_temp_dir("l2-shared-bin");
        let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
        let path_store = FilePathEnvStore::new(dir.join("user-path"));
        let audit = MemoryAuditSink::new();
        install_shared_cli(&dir, "codex-cli", CliInstallFault::None).unwrap();
        let record = get_managed_install(&shared, "codex-cli").unwrap().unwrap();
        let state = shared.install_dir_for(&record.install_root).unwrap().1;
        let backup = state.join("backups/receipt");
        fs::create_dir_all(backup.parent().unwrap()).unwrap();
        fs::write(&backup, b"shared state").unwrap();
        let selection = UninstallSelection::default();
        let preview = || build_uninstall_plan(&shared, &record, &selection, &[], &[]).unwrap();
        if replay {
            let err = execute_uninstall_plan_with_fault(
                &shared,
                &preview(),
                &selection,
                Some(&path_store),
                None,
                "remove-codex",
                "test",
                &audit,
                UninstallFault::BeforeDeleteAfterJournal,
            )
            .unwrap_err();
            assert!(err.to_string().contains("BeforeDeleteAfterJournal"));
        }
        let active = install_shared_cli(&dir, "claude-code", CliInstallFault::None).unwrap();
        let archive = state.join("tx-archive/install-claude-code/tx-journal.json");
        let prior = fs::read(&archive).unwrap();
        let plan = preview();
        assert_eq!(plan.resuming_interrupted_tx, replay);
        if !replay {
            assert!(
                !plan
                    .items
                    .iter()
                    .any(|item| item.tier == installer::UninstallTier::L2ToolState
                        && item.will_remove)
            );
        }
        let report = execute_uninstall_plan(
            &shared,
            &plan,
            &selection,
            Some(&path_store),
            None,
            "remove-codex",
            "test",
            &audit,
        )
        .unwrap();
        assert_eq!(report.removed_paths, vec![record.binary_path.unwrap()]);
        assert_eq!(fs::read(&active.binary_path).unwrap(), b"claude-code");
        assert!(get_managed_install(&shared, "claude-code")
            .unwrap()
            .is_some());
        assert_eq!(
            path_store.read_entries().unwrap(),
            vec![record.install_root]
        );
        assert_eq!(fs::read(&archive).unwrap(), prior);
        assert_eq!(fs::read(&backup).unwrap(), b"shared state");
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn shared_cli_unsettled_registration_or_hot_commit_keeps_its_transaction() {
    use installer::CliInstallFault;
    for fault in [
        CliInstallFault::MidFileCommitBeforeCommitted,
        CliInstallFault::AfterPathWriteBeforeRecord,
    ] {
        let dir = fresh_temp_dir("cli-partial-record");
        let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
        let bin = dir.join("bin");
        let path_store = FilePathEnvStore::new(dir.join("user-path"));
        let audit = MemoryAuditSink::new();
        install_shared_cli(&dir, "codex-cli", CliInstallFault::None).unwrap();
        assert!(install_shared_cli(&dir, "claude-code", fault).is_err());
        let state = shared.install_dir_for(&bin).unwrap().1;
        let pending = state.join("cli-install-claude-code.json");
        let before = fs::read(&pending).unwrap();
        assert!(get_managed_install(&shared, "claude-code")
            .unwrap()
            .is_none());
        let hot = fault == CliInstallFault::MidFileCommitBeforeCommitted;
        let wal = state
            .join(if hot { "tx" } else { "tx-archive" })
            .join("install-claude-code/tx-journal.json");
        let prior = fs::read(&wal).unwrap();
        let record = get_managed_install(&shared, "codex-cli").unwrap().unwrap();
        let sel = UninstallSelection::default();
        let run = build_uninstall_plan(&shared, &record, &sel, &[], &[]).and_then(|plan| {
            execute_uninstall_plan(
                &shared,
                &plan,
                &sel,
                Some(&path_store),
                None,
                "remove-codex",
                "test",
                &audit,
            )
        });
        assert!(run.is_err());
        assert_eq!(fs::read(&pending).unwrap(), before);
        assert_eq!(fs::read(&wal).unwrap(), prior);
        assert_eq!(
            path_store.read_entries().unwrap(),
            vec![record.install_root]
        );
        assert!(bin.join("claude-code.exe").is_file() && bin.join("codex-cli.exe").is_file());
        if !hot {
            assert!(uninstall_managed_cli(
                &shared,
                "codex-cli",
                &path_store,
                "direct",
                "test",
                &audit
            )
            .is_err());
            assert!(bin.join("codex-cli.exe").is_file());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn shared_cli_marker_requires_its_registration_unless_finalization_finished() {
    for complete in [false, true] {
        let dir = fresh_temp_dir("l2-after-register");
        let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
        let path_store = FilePathEnvStore::new(dir.join("user-path"));
        let audit = MemoryAuditSink::new();
        for id in ["codex-cli", "claude-code"] {
            install_shared_cli(&dir, id, installer::CliInstallFault::None).unwrap();
        }
        let record = get_managed_install(&shared, "codex-cli").unwrap().unwrap();
        let sel = UninstallSelection {
            include_l2_tool_state: false,
            ..Default::default()
        };
        let initial = build_uninstall_plan(&shared, &record, &sel, &[], &[]).unwrap();
        let fault = if complete {
            UninstallFault::AfterRecordRemovalBeforeMarkerCleanup
        } else {
            UninstallFault::BeforeDeleteAfterJournal
        };
        let crash = execute_uninstall_plan_with_fault(
            &shared,
            &initial,
            &sel,
            Some(&path_store),
            None,
            "remove-codex",
            "test",
            &audit,
            fault,
        )
        .unwrap_err();
        assert!(crash.to_string().contains(&format!("{fault:?}")));
        if !complete {
            installer::remove_managed_install(&shared, "codex-cli").unwrap();
        }
        assert!(get_managed_install(&shared, "codex-cli").unwrap().is_none());
        let other = get_managed_install(&shared, "claude-code")
            .unwrap()
            .unwrap();
        let marker = shared
            .install_dir_for(&record.install_root)
            .unwrap()
            .1
            .join("uninstall-tx.json");
        let original = fs::read(&marker).unwrap();
        let preview = build_uninstall_plan(&shared, &other, &sel, &[], &[]);
        assert_eq!(fs::read(&marker).unwrap(), original);
        if complete {
            let fresh = preview.unwrap();
            assert_eq!(fresh.install_id, other.install_id);
            assert!(!fresh.resuming_interrupted_tx);
            execute_uninstall_plan(
                &shared,
                &fresh,
                &sel,
                Some(&path_store),
                None,
                "remove-claude",
                "test",
                &audit,
            )
            .unwrap();
            assert!(!marker.exists());
            assert!(path_store.read_entries().unwrap().is_empty());
        } else {
            assert!(preview.is_err());
            assert!(build_uninstall_plan(&shared, &record, &sel, &[], &[]).is_err());
            assert!(record.binary_path.unwrap().exists() && other.binary_path.unwrap().exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn cli_reconciliation_reclaims_only_abandoned_install_inputs() {
    let dir = fresh_temp_dir("cli-scratch");
    let shared = SharedStateRoot::with_base_dir(dir.join("state"));
    let bin = dir.join("bin");
    let path_store = FilePathEnvStore::new(dir.join("user-path"));
    let audit = MemoryAuditSink::new();
    let source = dir.join("fixture.bin");
    fs::write(&source, b"CLI payload").unwrap();
    let hash = sha256_hex(b"CLI payload");
    let installed = install_or_upgrade_cli_binary(
        &shared,
        "demo-cli",
        "demo",
        "1.0.0",
        "demo.exe",
        &source,
        &hash,
        ManifestProvenance::UserSuppliedLocal {
            source_path: source.clone(),
            manifest_sha256: hash.clone(),
        },
        &bin,
        &path_store,
        "cli-prepare",
        "test",
        &audit,
    )
    .unwrap();
    // Reconciliation inside installation must not remove its active payload.
    assert_eq!(fs::read(installed.binary_path).unwrap(), b"CLI payload");
    let inputs = shared.install_dir_for(&bin).unwrap().1.join("inputs");
    let abandoned = inputs.join("cli-install");
    fs::create_dir_all(&abandoned).unwrap();
    fs::write(abandoned.join("payload"), b"interrupted").unwrap();
    fs::create_dir_all(inputs.join("other")).unwrap();
    fs::write(inputs.join("other/payload"), b"other").unwrap();
    uninstall_managed_cli(
        &shared,
        "demo-cli",
        &path_store,
        "cli-remove",
        "test",
        &audit,
    )
    .unwrap();
    assert_eq!(fs::read(inputs.join("other/payload")).unwrap(), b"other");
    let reclaimed = !abandoned.exists();
    fs::remove_dir_all(dir).unwrap();
    assert!(reclaimed);
}

#[test]
fn suite_e3_and_e5_cli_lifecycle_and_shared_path_refcount() {
    let dir = fresh_temp_dir("suite-e3-e5");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let managed_bin = dir.join("managed-bin");
    let staging = dir.join("staging");
    let user_codex_cfg = dir.join("home/.codex/config.toml");
    let user_claude_cfg = dir.join("home/.claude/settings.json");
    fs::create_dir_all(&staging).unwrap();
    fs::create_dir_all(user_codex_cfg.parent().unwrap()).unwrap();
    fs::create_dir_all(user_claude_cfg.parent().unwrap()).unwrap();
    let original_codex_cfg = b"# user config\nmodel = \"o3\"\n";
    let original_claude_cfg = br#"{"theme":"dark"}"#;
    fs::write(&user_codex_cfg, original_codex_cfg).unwrap();
    fs::write(&user_claude_cfg, original_claude_cfg).unwrap();

    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));
    path_store
        .write_entries(&[PathBuf::from("C:/ExistingUserTools")])
        .unwrap();
    let audit = MemoryAuditSink::new();

    // 1. Install codex CLI v1.0.0
    let codex_v1 = staging.join("codex-v1.bin");
    fs::write(&codex_v1, b"CODEX-CLI-V1").unwrap();
    let codex_v1_sha = sha256_hex(b"CODEX-CLI-V1");
    let res1 = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &codex_v1,
        &codex_v1_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: codex_v1.clone(),
            manifest_sha256: codex_v1_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-codex-1",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert!(res1.added_path_entry);
    assert_eq!(fs::read(&res1.binary_path).unwrap(), b"CODEX-CLI-V1");
    assert_eq!(path_store.read_entries().unwrap().len(), 2);

    // 2. Upgrade codex CLI to v1.1.0 (PATH entry must NOT duplicate)
    let codex_v2 = staging.join("codex-v2.bin");
    fs::write(&codex_v2, b"CODEX-CLI-V1.1").unwrap();
    let codex_v2_sha = sha256_hex(b"CODEX-CLI-V1.1");
    let res2 = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.1.0",
        "codex.exe",
        &codex_v2,
        &codex_v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: codex_v2.clone(),
            manifest_sha256: codex_v2_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-codex-2",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert!(!res2.added_path_entry);
    assert_eq!(fs::read(&res2.binary_path).unwrap(), b"CODEX-CLI-V1.1");
    assert_eq!(path_store.read_entries().unwrap().len(), 2);
    assert_eq!(
        get_managed_install(&shared, "codex-cli")
            .unwrap()
            .unwrap()
            .version,
        "1.1.0"
    );

    // 3. Install claude CLI sharing the EXACT same `managed_bin` directory (Suite E-#5)
    let claude_v1 = staging.join("claude-v1.bin");
    fs::write(&claude_v1, b"CLAUDE-CODE-V2").unwrap();
    let claude_sha = sha256_hex(b"CLAUDE-CODE-V2");
    let res3 = install_or_upgrade_cli_binary(
        &shared,
        "claude-cli",
        "claude-code",
        "2.0.0",
        "claude.exe",
        &claude_v1,
        &claude_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: claude_v1.clone(),
            manifest_sha256: claude_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-claude-1",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert!(!res3.added_path_entry);
    assert_eq!(path_store.read_entries().unwrap().len(), 2);

    // 4. Uninstall `codex-cli`: binary removed, BUT `managed_bin` MUST remain in PATH for `claude-cli`!
    let removed_path_1 = uninstall_managed_cli(
        &shared,
        "codex-cli",
        &path_store,
        "cli-codex-uninst",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert!(
        removed_path_1.is_empty(),
        "shared PATH entry must be preserved while claude-cli still references it"
    );
    assert!(!res2.binary_path.exists());
    assert!(res3.binary_path.exists());
    assert_eq!(path_store.read_entries().unwrap().len(), 2);

    // 5. Uninstall `claude-cli`: binary removed AND `managed_bin` now removed from PATH!
    // Pre-existing `C:/ExistingUserTools` must stay untouched.
    let removed_path_2 = uninstall_managed_cli(
        &shared,
        "claude-cli",
        &path_store,
        "cli-claude-uninst",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert_eq!(removed_path_2.len(), 1);
    assert!(!res3.binary_path.exists());
    let final_path = path_store.read_entries().unwrap();
    assert_eq!(final_path, vec![PathBuf::from("C:/ExistingUserTools")]);

    // 6. User global configs untouched throughout the entire lifecycle
    assert_eq!(fs::read(&user_codex_cfg).unwrap(), original_codex_cfg);
    assert_eq!(fs::read(&user_claude_cfg).unwrap(), original_claude_cfg);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn suite_e4_pre_creation_lock_race_and_native_installer_lost_exit_status() {
    let dir = fresh_temp_dir("suite-e4");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    // Part A: Pre-creation lock contention on a directory that does NOT exist yet!
    let dest_root = dir.join("future-portable-app");
    assert!(!dest_root.exists());

    let zip_bytes = zip_from_pairs(&[("app.txt", b"hello-v1")]);
    let zip_path = dir.join("app-v1.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    let holder = shared
        .try_acquire_lock(&dest_root, "unlocked", "holder-1", "first-install")
        .unwrap();

    // Concurrent caller trying to install to the same non-existent directory hits the exact same lock!
    let race_err = publish_portable_zip_install(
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
        &dest_root,
        &[],
        "contender-2",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(
        matches!(
            race_err,
            InstallerError::Tx(tx_engine::TxError::TargetLocked { .. })
        ),
        "expected TargetLocked on pre-creation race, got {race_err:?}"
    );
    assert!(
        !dest_root.exists(),
        "failed contender must never create or mutate target directory"
    );
    drop(holder);

    // Part B: Native installer returns LostExitStatus after actually installing v2.0.0 ->
    // restart queries actual version FIRST and reconciles WITHOUT re-running installer!
    let installer_exe = dir.join("ClaudeSetup-2.0.0.exe");
    fs::write(&installer_exe, b"FAKE-NATIVE-INSTALLER").unwrap();
    let installer_sha = sha256_hex(b"FAKE-NATIVE-INSTALLER");

    let driver = MockNativeDriver {
        installed_version: Mutex::new(Some("1.0.0".into())),
        invocations: AtomicUsize::new(0),
        fail_next_queries: Mutex::new(0),
        next_outcome: Mutex::new(NativeExecOutcome::LostExitStatus),
    };

    let err = run_or_reconcile_native_installer(
        &shared,
        "claude-desktop",
        "claude",
        "anthropic.claude",
        "2.0.0",
        &installer_exe,
        &installer_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        &driver,
        "native-tx-1",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::ManualReviewRequired(_)));
    assert_eq!(driver.invocations.load(Ordering::SeqCst), 1);

    // Delete the temporary installer file BEFORE restart to prove recovery inspects OS version first!
    fs::remove_file(&installer_exe).unwrap();

    // Return the observed four-part version, retain the requested release in
    // the managed record, and never invoke the installer a second time.
    *driver.installed_version.lock().unwrap() = Some("2.0.0.0".into());
    let resolution = run_or_reconcile_native_installer(
        &shared,
        "claude-desktop",
        "claude",
        "anthropic.claude",
        "2.0.0",
        &installer_exe,
        &installer_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        &driver,
        "native-tx-2",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert_eq!(
        resolution,
        NativeInstallResolution::ReconciledAlreadyInstalled {
            version: "2.0.0.0".into(),
            invoked_installer: false,
        }
    );
    assert_eq!(
        driver.invocations.load(Ordering::SeqCst),
        1,
        "installer must NOT be relaunched after version reconciliation"
    );
    assert_eq!(
        get_managed_install(&shared, "claude-desktop")
            .unwrap()
            .unwrap()
            .version,
        "2.0.0"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn desktop_handoff_rechecks_only_the_pinned_product_and_never_relaunches() {
    use installer::native_installer::reconcile_desktop_handoff;
    struct Handoff(AtomicUsize);
    impl NativeInstallerDriver for Handoff {
        fn interactive_handoff(&self) -> bool {
            true
        }
        fn query_installed_version(&self, _: &str) -> installer::Result<Option<String>> {
            Ok(Some("1.0".into()))
        }
        fn run_installer(
            &self,
            _: &std::path::Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(NativeExecOutcome::LostExitStatus)
        }
        fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
            panic!("no uninstall")
        }
    }
    let dir = fresh_temp_dir("macos-handoff");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let path = dir.join("official.dmg");
    fs::write(&path, b"fixture").unwrap();
    let driver = Handoff(AtomicUsize::new(0));
    let launch = |expected, tx| {
        run_or_reconcile_native_installer(
            &shared,
            "codex-native",
            "codex",
            "codex",
            expected,
            &path,
            &sha256_hex(b"fixture"),
            ManifestProvenance::TrustedPinnedDigest {
                source_label: "fixture".into(),
                manifest_sha256: sha256_hex(b"catalog"),
            },
            &driver,
            tx,
            "unlocked",
            &audit,
        )
    };
    assert!(matches!(
        launch("1.0.0", "same"),
        Err(InstallerError::PreconditionFailed(_))
    ));
    assert!(matches!(
        launch("2.0", "first-run"),
        Err(InstallerError::ManualReviewRequired(_))
    ));
    let (_, state) = shared
        .install_dir_for(&shared.base_dir().join("native-products/codex"))
        .unwrap();
    let journal = state.join("native-intent.json");
    let original = fs::read(&journal).unwrap();
    assert!(installer::native_installer::pending_desktop_handoff(&shared, "codex").unwrap());
    assert_eq!(fs::read(&journal).unwrap(), original);
    let mut foreign: serde_json::Value = serde_json::from_slice(&original).unwrap();
    foreign["productId"] = "claude".into();
    fs::write(&journal, serde_json::to_vec(&foreign).unwrap()).unwrap();
    let recheck = |observed: Option<&str>| {
        reconcile_desktop_handoff(&shared, "codex", "unlocked", &audit, || {
            Ok(observed.map(str::to_owned))
        })
    };
    assert!(recheck(Some("2.0")).is_err());
    let mut bound: serde_json::Value = serde_json::from_slice(&original).unwrap();
    bound["targetRootId"] = sha256_hex(b"selected-bundle").into();
    let scoped = serde_json::to_vec(&bound).unwrap();
    fs::write(&journal, &scoped).unwrap();
    assert_eq!(recheck(Some("2.0")).unwrap(), None);
    assert_eq!(fs::read(&journal).unwrap(), scoped);
    let different = sha256_hex(b"a-different-bundle");
    assert_eq!(
        installer::native_installer::reconcile_desktop_handoff_for_root(
            &shared,
            "codex",
            "unlocked",
            &audit,
            Some(&different),
            || panic!("wrong root must not be queried")
        )
        .unwrap(),
        None
    );
    assert_eq!(fs::read(&journal).unwrap(), scoped);
    fs::write(&journal, &original).unwrap();
    for observed in [None, Some("1.0"), Some("3.0")] {
        assert_eq!(recheck(observed).unwrap(), None);
        assert_eq!(fs::read(&journal).unwrap(), original);
        assert!(get_managed_install(&shared, "codex-native")
            .unwrap()
            .is_none());
    }
    assert_eq!(driver.0.load(Ordering::SeqCst), 1);
    // The caller can explicitly retry an unchanged installation after cancelling.
    assert!(matches!(
        launch("2.0", "explicit-retry"),
        Err(InstallerError::ManualReviewRequired(_))
    ));
    fs::remove_file(path).unwrap();
    assert_eq!(recheck(Some("2.0.0")).unwrap().as_deref(), Some("2.0.0"));
    assert!(!journal.exists());
    assert_eq!(recheck(Some("2.0")).unwrap(), None);
    assert_eq!(driver.0.load(Ordering::SeqCst), 2);
    let forget = |absent| {
        installer::native_installer::forget_removed_desktop(&shared, "codex", "unlocked", || {
            Ok(absent)
        })
        .unwrap()
    };
    forget(false);
    assert_eq!(
        get_managed_install(&shared, "codex-native")
            .unwrap()
            .unwrap()
            .version,
        "2.0"
    );
    forget(true);
    assert!(get_managed_install(&shared, "codex-native")
        .unwrap()
        .is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_f_cli_first_install_refuses_preexisting_same_name_same_byte_binary() {
    let dir = fresh_temp_dir("p1-f-cli-same-bytes");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let managed_bin = dir.join("managed-bin");
    let staging = dir.join("staging");
    fs::create_dir_all(&managed_bin).unwrap();
    fs::create_dir_all(&staging).unwrap();
    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));

    // User already manually installed `codex.exe` with the EXACT SAME bytes as our payload,
    // with NO CCA `ManagedInstallRecord` and NO `cli-install-*.json` transaction marker!
    let payload = b"IDENTICAL-OFFICIAL-CODEX-CLI-BYTES";
    let sha = sha256_hex(payload);
    let preexisting = managed_bin.join("codex.exe");
    fs::write(&preexisting, payload).unwrap();
    let src = staging.join("codex.bin");
    fs::write(&src, payload).unwrap();

    let err = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &src,
        &sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: src.clone(),
            manifest_sha256: sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-same-bytes-foreign",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(
        matches!(err, InstallerError::PreconditionFailed(_)),
        "fresh CLI install must NEVER silently claim a pre-existing same-byte user binary, got {err:?}"
    );
    assert_eq!(fs::read(&preexisting).unwrap(), payload);
    assert!(get_managed_install(&shared, "codex-cli").unwrap().is_none());
    assert!(path_store.read_entries().unwrap().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p2_a_sync_rollback_leftover_marker_and_p2_b_completed_native_intent_reconcile() {
    let dir = fresh_temp_dir("p2-a-p2-b");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    // --- P2-A: `OldMovedAside` marker left behind after synchronous rollback already restored `dest` ---
    let dest = dir.join("portable-p2a");
    let zip_v1_bytes = zip_from_pairs(&[("App.exe", b"V1-EXE")]);
    let zip_v2_bytes = zip_from_pairs(&[("App.exe", b"V2-EXE")]);
    let zip_v1 = dir.join("v1.zip");
    let zip_v2 = dir.join("v2.zip");
    fs::write(&zip_v1, &zip_v1_bytes).unwrap();
    fs::write(&zip_v2, &zip_v2_bytes).unwrap();
    let sha_v1 = sha256_hex(&zip_v1_bytes);
    let sha_v2 = sha256_hex(&zip_v2_bytes);

    publish_portable_zip_install(
        &shared,
        "p2a-app",
        "demo",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "p2a-v1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let _ = publish_portable_zip_install(
        &shared,
        "p2a-app",
        "demo",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "p2a-v2",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeNewPublished,
    )
    .unwrap_err();
    assert!(!dest.exists());

    // Simulate synchronous rollback having already moved `.old` back to `dest` AND ALREADY REMOVED `.new`,
    // leaving ONLY `dest` (old v1) + `dir-publish.json` (`OldMovedAside`) behind!
    let old_backup = tx_engine::tx_scoped_sibling_path(&dest, "p2a-v2", "old");
    let staging_dir = tx_engine::tx_scoped_sibling_path(&dest, "p2a-v2", "new");
    fs::rename(&old_backup, &dest).unwrap();
    fs::remove_dir_all(&staging_dir).unwrap();
    assert!(dest.is_dir() && !old_backup.exists() && !staging_dir.exists());

    let lock = shared
        .try_acquire_lock(&dest, "unlocked", "p2a-rec", "recover")
        .unwrap();
    let rec = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("should cleanly recognize rolled-back dest even after .new was already deleted");
    assert!(rec.rolled_back_to_previous);
    assert!(!lock.install_state_dir().join("dir-publish.json").exists());
    drop(lock);
    assert_eq!(fs::read(dest.join("App.exe")).unwrap(), b"V1-EXE");

    // --- P2-B: Leftover `NativeIntentState::Completed` survives transient OS query failure and reconciles with 0 installer calls ---
    let product_id = "anthropic.claude.p2b";
    let anchor = shared.base_dir().join("native-products").join(product_id);
    let (_, native_state_dir) = shared.install_dir_for(&anchor).unwrap();
    fs::create_dir_all(&native_state_dir).unwrap();
    let marker = native_state_dir.join("native-intent.json");
    let installer_exe = dir.join("ClaudeSetup-2.0.0.exe");
    let installer_sha = sha256_hex(b"FAKE-2.0.0");
    let completed_intent = NativeInstallerIntent {
        schema_version: 1,
        tx_id: "native-done-1".into(),
        previous_version: None,
        target_root_id: None,
        install_id: "claude-p2b".into(),
        app_id: "claude".into(),
        product_id: product_id.into(),
        expected_version: "2.0.0".into(),
        installer_sha256: installer_sha.clone(),
        provenance: ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        state: NativeIntentState::Completed,
        created_at: "2026-11-24T00:00:00Z".into(),
        updated_at: "2026-11-24T00:00:00Z".into(),
    };
    fs::write(
        &marker,
        serde_json::to_vec_pretty(&completed_intent).unwrap(),
    )
    .unwrap();

    // First retry experiences a transient OS query failure -> Completed marker MUST STAY on disk!
    let driver = MockNativeDriver {
        installed_version: Mutex::new(Some("2.0.0.0".into())),
        invocations: AtomicUsize::new(0),
        fail_next_queries: Mutex::new(1),
        next_outcome: Mutex::new(NativeExecOutcome::Succeeded),
    };
    let transient_err = run_or_reconcile_native_installer(
        &shared,
        "claude-p2b",
        "claude",
        product_id,
        "2.0.0",
        &installer_exe,
        &installer_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        &driver,
        "native-p2b-transient-fail",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(transient_err
        .to_string()
        .contains("transient OS version query failure"));
    assert!(
        marker.is_file(),
        "Completed marker MUST remain on disk if OS version query fails!"
    );
    assert_eq!(driver.invocations.load(Ordering::SeqCst), 0);

    // Second retry (still without installer_exe on disk!) succeeds with 0 installer invocations and removes marker!
    let res = run_or_reconcile_native_installer(
        &shared,
        "claude-p2b",
        "claude",
        product_id,
        "2.0.0",
        &installer_exe,
        &installer_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        &driver,
        "native-p2b-retry",
        "unlocked",
        &audit,
    )
    .unwrap();
    assert_eq!(
        res,
        NativeInstallResolution::ReconciledAlreadyInstalled {
            version: "2.0.0.0".into(),
            invoked_installer: false,
        }
    );
    assert_eq!(
        driver.invocations.load(Ordering::SeqCst),
        0,
        "leftover Completed intent MUST NOT relaunch the OS installer!"
    );
    assert!(!marker.exists(), "stale Completed marker must be deleted");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_6_cli_upgrade_target_change_and_committing_wal_recovery() {
    let dir = fresh_temp_dir("p1-6-cli-wal");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dir_a = dir.join("bin-a");
    let dir_b = dir.join("bin-b");
    let staging = dir.join("staging");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    fs::create_dir_all(&staging).unwrap();
    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));

    let v1_bytes = b"CLI-V1-BYTES";
    let v2_bytes = b"CLI-V2-BYTES";
    let v1_sha = sha256_hex(v1_bytes);
    let v2_sha = sha256_hex(v2_bytes);
    let v1_src = staging.join("cli-v1.bin");
    let v2_src = staging.join("cli-v2.bin");
    fs::write(&v1_src, v1_bytes).unwrap();
    fs::write(&v2_src, v2_bytes).unwrap();

    // Part A: Install `codex-cli` into `dir_a/codex.exe`, then try reusing `install_id` to claim
    // a user's pre-existing same-byte binary in `dir_b/codex.exe` or `dir_a/other.exe` -> REFUSED!
    install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &v1_src,
        &v1_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v1_src.clone(),
            manifest_sha256: v1_sha.clone(),
        },
        &dir_a,
        &path_store,
        "cli-a-1",
        "unlocked",
        &audit,
    )
    .unwrap();

    fs::write(dir_b.join("codex.exe"), v1_bytes).unwrap();
    let move_dir_err = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "2.0.0",
        "codex.exe",
        &v2_src,
        &v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v2_src.clone(),
            manifest_sha256: v2_sha.clone(),
        },
        &dir_b,
        &path_store,
        "cli-move-dir",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(move_dir_err, InstallerError::InstallIdConflict(_)));
    assert_eq!(fs::read(dir_b.join("codex.exe")).unwrap(), v1_bytes);

    fs::write(dir_a.join("other.exe"), v1_bytes).unwrap();
    let rename_bin_err = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "2.0.0",
        "other.exe",
        &v2_src,
        &v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v2_src.clone(),
            manifest_sha256: v2_sha.clone(),
        },
        &dir_a,
        &path_store,
        "cli-rename-bin",
        "unlocked",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        rename_bin_err,
        InstallerError::InstallIdConflict(_)
    ));
    assert_eq!(fs::read(dir_a.join("other.exe")).unwrap(), v1_bytes);

    // Part B: Crash CLI upgrade RIGHT AFTER replacing `dir_a/codex.exe` with v2 bytes while the
    // WAL transaction is STILL in `Committing`!
    let crash_upg = installer::install_or_upgrade_cli_binary_with_fault(
        &shared,
        "codex-cli",
        "codex-cli",
        "2.0.0",
        "codex.exe",
        &v2_src,
        &v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v2_src.clone(),
            manifest_sha256: v2_sha.clone(),
        },
        &dir_a,
        &path_store,
        "cli-upg-crash",
        "unlocked",
        &audit,
        installer::CliInstallFault::MidFileCommitBeforeCommitted,
    )
    .unwrap_err();
    assert!(crash_upg.to_string().contains("MidCommittingAfter"));
    // Disk already has v2 bytes while ManagedInstallRecord is STILL v1 and WAL is STILL Committing!
    assert_eq!(fs::read(dir_a.join("codex.exe")).unwrap(), v2_bytes);
    assert_eq!(
        get_managed_install(&shared, "codex-cli")
            .unwrap()
            .unwrap()
            .version,
        "1.0.0"
    );

    // Retry upgrade to v2: MUST reconcile/rollback the stale Committing WAL first, then commit v2 cleanly!
    install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "2.0.0",
        "codex.exe",
        &v2_src,
        &v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v2_src.clone(),
            manifest_sha256: v2_sha.clone(),
        },
        &dir_a,
        &path_store,
        "cli-upg-retry",
        "unlocked",
        &audit,
    )
    .unwrap();

    // Verify ZERO unresolved WAL journals remain, disk == v2, record == v2, PATH present, audit consistent!
    let (_, bin_state_dir) = shared.install_dir_for(&dir_a).unwrap();
    let remaining_unresolved: Vec<_> =
        tx_engine::discover_pending_journals_readonly(&bin_state_dir)
            .unwrap()
            .into_iter()
            .filter(|j| j.state.is_unresolved())
            .collect();
    assert!(
        remaining_unresolved.is_empty(),
        "zero unresolved WAL journals may remain after CLI retry: {remaining_unresolved:?}"
    );
    assert_eq!(fs::read(dir_a.join("codex.exe")).unwrap(), v2_bytes);
    let rec_v2 = get_managed_install(&shared, "codex-cli").unwrap().unwrap();
    assert_eq!(rec_v2.version, "2.0.0");
    assert_eq!(rec_v2.artifact_sha256, v2_sha);
    assert_eq!(path_store.read_entries().unwrap().len(), 1);
    assert!(audit
        .snapshot()
        .iter()
        .any(|r| r.action == "cli-upgrade" && r.tx_id.as_deref() == Some("cli-upg-retry")));

    // Part C: Crash fresh CLI install RIGHT AFTER writing `fresh.exe` while WAL is STILL Committing!
    let dir_c = dir.join("bin-c");
    fs::create_dir_all(&dir_c).unwrap();
    let crash_fresh = installer::install_or_upgrade_cli_binary_with_fault(
        &shared,
        "fresh-cli",
        "fresh-cli",
        "1.0.0",
        "fresh.exe",
        &v1_src,
        &v1_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v1_src.clone(),
            manifest_sha256: v1_sha.clone(),
        },
        &dir_c,
        &path_store,
        "cli-fresh-crash",
        "unlocked",
        &audit,
        installer::CliInstallFault::MidFileCommitBeforeCommitted,
    )
    .unwrap_err();
    assert!(crash_fresh.to_string().contains("MidCommittingAfter"));
    assert_eq!(fs::read(dir_c.join("fresh.exe")).unwrap(), v1_bytes);
    assert!(get_managed_install(&shared, "fresh-cli").unwrap().is_none());

    // Retry fresh install: reconciles Committing WAL, commits cleanly, updates PATH, record, and audit!
    install_or_upgrade_cli_binary(
        &shared,
        "fresh-cli",
        "fresh-cli",
        "1.0.0",
        "fresh.exe",
        &v1_src,
        &v1_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v1_src.clone(),
            manifest_sha256: v1_sha.clone(),
        },
        &dir_c,
        &path_store,
        "cli-fresh-retry",
        "unlocked",
        &audit,
    )
    .unwrap();
    let (_, c_state_dir) = shared.install_dir_for(&dir_c).unwrap();
    assert!(tx_engine::discover_pending_journals_readonly(&c_state_dir)
        .unwrap()
        .iter()
        .all(|j| !j.state.is_unresolved()));
    assert_eq!(fs::read(dir_c.join("fresh.exe")).unwrap(), v1_bytes);
    assert_eq!(
        get_managed_install(&shared, "fresh-cli")
            .unwrap()
            .unwrap()
            .artifact_sha256,
        v1_sha
    );
    assert_eq!(path_store.read_entries().unwrap().len(), 2);
    assert!(audit
        .snapshot()
        .iter()
        .any(|r| r.action == "cli-install" && r.tx_id.as_deref() == Some("cli-fresh-retry")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[cfg(windows)]
fn p2_2_cli_single_read_uses_one_open_and_matching_verified_bytes_for_wal_and_record() {
    // A one-shot single-instance named pipe serves the payload ONCE and immediately closes;
    // any double-read implementation (`file_sha256_hex` + `fs::read`) fails deterministically
    // on the second open!
    let dir = fresh_temp_dir("p2-2-cli-single-read");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let managed_bin = dir.join("managed-bin");
    fs::create_dir_all(&managed_bin).unwrap();
    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));

    let payload = b"SINGLE-READ-VERIFIED-CLI-BINARY-V1".to_vec();
    let expected_sha = sha256_hex(&payload);
    let (pipe_name, pipe_thread) = spawn_one_shot_named_pipe(payload.clone());
    let pipe_path = PathBuf::from(&pipe_name);

    let outcome = install_or_upgrade_cli_binary(
        &shared,
        "single-read-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &pipe_path,
        &expected_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: pipe_path.clone(),
            manifest_sha256: expected_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-single-read-1",
        "unlocked",
        &audit,
    )
    .unwrap();
    pipe_thread.join().unwrap();

    assert_eq!(fs::read(&outcome.binary_path).unwrap(), payload);
    assert_eq!(
        tx_engine::file_sha256_hex(&outcome.binary_path).unwrap(),
        expected_sha
    );
    let rec = get_managed_install(&shared, "single-read-cli")
        .unwrap()
        .unwrap();
    assert_eq!(rec.artifact_sha256, expected_sha);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn exit_zero_does_not_certify_an_unchanged_version_or_block_a_manual_retry() {
    struct CancelledWizard(AtomicUsize);
    impl NativeInstallerDriver for CancelledWizard {
        fn query_installed_version(&self, _: &str) -> installer::Result<Option<String>> {
            Ok(Some("1.0.0".into()))
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(NativeExecOutcome::Succeeded)
        }
        fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
            unreachable!()
        }
    }
    let dir = fresh_temp_dir("cancelled-wizard");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let file = dir.join("setup.exe");
    fs::write(&file, b"test fixture").unwrap();
    let digest = sha256_hex(b"test fixture");
    let audit = MemoryAuditSink::new();
    let driver = CancelledWizard(AtomicUsize::new(0));
    for (tx, expected) in [
        ("first-attempt", "2.0.0"),
        ("user-retry", "2.0.0"),
        ("downgrade", "1.0.0-rc.1"),
        ("incomparable", "unknown"),
    ] {
        let result = run_or_reconcile_native_installer(
            &shared,
            "claude-desktop",
            "claude",
            "anthropic.claude",
            expected,
            &file,
            &digest,
            ManifestProvenance::UserSuppliedLocal {
                source_path: file.clone(),
                manifest_sha256: digest.clone(),
            },
            &driver,
            tx,
            "unlocked",
            &audit,
        );
        assert!(matches!(result, Err(InstallerError::PreconditionFailed(_))));
        assert!(get_managed_install(&shared, "claude-desktop")
            .unwrap()
            .is_none());
    }
    assert_eq!(driver.0.load(Ordering::SeqCst), 2);
}

struct ReviewedDriver {
    before: &'static str,
    actual: Mutex<Option<String>>,
    invocations: AtomicUsize,
    outcome: NativeExecOutcome,
    root: Option<String>,
}

impl ReviewedDriver {
    fn new(before: &'static str, outcome: NativeExecOutcome) -> Self {
        Self {
            before,
            actual: Mutex::new(Some(before.to_owned())),
            invocations: AtomicUsize::new(0),
            outcome,
            root: None,
        }
    }
}

impl NativeInstallerDriver for ReviewedDriver {
    fn reviewed_previous_version(&self) -> Option<&str> {
        Some(self.before)
    }
    fn target_root_id(&self) -> Option<&str> {
        self.root.as_deref()
    }
    fn query_installed_version(&self, _: &str) -> installer::Result<Option<String>> {
        Ok(self.actual.lock().unwrap().clone())
    }
    fn run_installer(
        &self,
        _: &Path,
        _: &str,
        version: &str,
    ) -> installer::Result<NativeExecOutcome> {
        self.invocations.fetch_add(1, Ordering::SeqCst);
        if self.outcome == NativeExecOutcome::Succeeded {
            *self.actual.lock().unwrap() = Some(version.into());
        }
        Ok(self.outcome)
    }
    fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
        panic!("handoff must never invoke an uninstaller")
    }
}

struct NativeFixture {
    dir: PathBuf,
    shared: SharedStateRoot,
    audit: MemoryAuditSink,
    marker: PathBuf,
}
impl NativeFixture {
    fn new() -> Self {
        let dir = fresh_temp_dir("reviewed-native").canonicalize().unwrap();
        let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
        let (_, state) = shared
            .install_dir_for(&shared.base_dir().join("native-products/claude"))
            .unwrap();
        Self {
            dir,
            shared,
            audit: MemoryAuditSink::new(),
            marker: state.join("native-intent.json"),
        }
    }
    fn launch(
        &self,
        driver: &dyn NativeInstallerDriver,
        tx: &str,
        body: &[u8],
    ) -> installer::Result<NativeInstallResolution> {
        let path = self.dir.join("fixture.bin");
        fs::write(&path, body).unwrap();
        run_or_reconcile_native_installer(
            &self.shared,
            "claude-native",
            "claude",
            "claude",
            "2.0",
            &path,
            &sha256_hex(body),
            ManifestProvenance::TrustedPinnedDigest {
                source_label: "fixture".into(),
                manifest_sha256: sha256_hex(b"pinned"),
            },
            driver,
            tx,
            "test",
            &self.audit,
        )
    }
}

impl Drop for NativeFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn reviewed_reinstall_reconciles_the_previous_attempt_and_still_launches_the_new_request() {
    for prior in [NativeIntentState::Pending, NativeIntentState::Completed] {
        for body in [b"first".as_slice(), b"repacked".as_slice()] {
            let f = NativeFixture::new();
            let lost = ReviewedDriver::new("1.0", NativeExecOutcome::LostExitStatus);
            assert!(matches!(
                f.launch(&lost, "prior", b"first"),
                Err(InstallerError::ManualReviewRequired(_))
            ));
            let mut intent: NativeInstallerIntent =
                serde_json::from_slice(&fs::read(&f.marker).unwrap()).unwrap();
            intent.state = prior;
            fs::write(&f.marker, serde_json::to_vec(&intent).unwrap()).unwrap();
            let retry = ReviewedDriver::new("2.0", NativeExecOutcome::Succeeded);
            assert!(matches!(
                f.launch(&retry, "approved", body).unwrap(),
                NativeInstallResolution::InstalledFresh {
                    invoked_installer: true,
                    ..
                }
            ));
            assert_eq!(retry.invocations.load(Ordering::SeqCst), 1);
            assert_eq!(
                get_managed_install(&f.shared, "claude-native")
                    .unwrap()
                    .unwrap()
                    .artifact_sha256,
                sha256_hex(body)
            );
            assert_eq!(f.audit.snapshot().len(), 2);
            assert!(!f.marker.exists());
        }
    }
}

#[test]
fn reviewed_asynchronous_attempt_persists_the_exact_previous_version_for_safe_cancellation() {
    let f = NativeFixture::new();
    let driver = ReviewedDriver::new("3.0.1", NativeExecOutcome::LostExitStatus);
    assert!(f.launch(&driver, "launch", b"target").is_err());
    let intent: NativeInstallerIntent =
        serde_json::from_slice(&fs::read(&f.marker).unwrap()).unwrap();
    assert_eq!(intent.previous_version.as_deref(), Some("3.0.1"));
    assert_eq!(intent.state, NativeIntentState::Pending);
}

#[test]
fn reviewed_native_wizard_releases_the_product_lock_but_owns_the_pending_attempt() {
    struct Wizard<'a>(&'a NativeFixture);
    impl NativeInstallerDriver for Wizard<'_> {
        fn query_installed_version(&self, _: &str) -> installer::Result<Option<String>> {
            Ok(None)
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            let shared = &self.0.shared;
            let anchor = shared.base_dir().join("native-products/claude");
            let guard = shared
                .try_acquire_lock(&anchor, "other", "probe", "read")
                .expect("no product lock while a wizard is open");
            let bytes = fs::read(&self.0.marker).unwrap();
            drop(guard);
            let nested = ReviewedDriver::new("2.0", NativeExecOutcome::Succeeded);
            assert!(self.0.launch(&nested, "other", b"other").is_err());
            assert_eq!(nested.invocations.load(Ordering::SeqCst), 0);
            assert_eq!(fs::read(&self.0.marker).unwrap(), bytes);
            Ok(NativeExecOutcome::LostExitStatus)
        }
        fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
            panic!("no uninstall")
        }
    }
    let f = NativeFixture::new();
    assert!(matches!(
        f.launch(&Wizard(&f), "outer", b"package"),
        Err(InstallerError::ManualReviewRequired(_))
    ));
    assert!(f.marker.is_file());
}

#[test]
fn reviewed_pending_confirmation_binds_the_transaction_digest_versions_root_and_product() {
    use installer::native_installer::{
        settle_reviewed_desktop_handoff, DesktopHandoffAction::Confirm, ReviewedDesktopHandoff,
    };
    let f = NativeFixture::new();
    let mut launch = ReviewedDriver::new("3.0.1", NativeExecOutcome::LostExitStatus);
    let root = sha256_hex(b"root");
    launch.root = Some(root.clone());
    assert!(f.launch(&launch, "pending", b"approved").is_err());
    let original = fs::read(&f.marker).unwrap();
    let sha = sha256_hex(b"approved");
    let other = sha256_hex(b"other");
    let expected = ReviewedDesktopHandoff {
        client: "claude",
        tx_id: "pending",
        installer_sha256: &sha,
        expected_version: "2.0.0",
        previous_version: Some("3.0.1"),
        target_root_id: Some(&root),
    };
    for foreign in [
        ReviewedDesktopHandoff {
            tx_id: "another",
            ..expected
        },
        ReviewedDesktopHandoff {
            installer_sha256: &other,
            ..expected
        },
        ReviewedDesktopHandoff {
            expected_version: "2.1",
            ..expected
        },
        ReviewedDesktopHandoff {
            previous_version: Some("3.1"),
            ..expected
        },
        ReviewedDesktopHandoff {
            previous_version: None,
            ..expected
        },
        ReviewedDesktopHandoff {
            target_root_id: Some(&other),
            ..expected
        },
        ReviewedDesktopHandoff {
            target_root_id: None,
            ..expected
        },
    ] {
        assert!(settle_reviewed_desktop_handoff(
            &f.shared,
            "fixture",
            &f.audit,
            &foreign,
            Confirm,
            || panic!("wrong request")
        )
        .is_err());
        assert_eq!(fs::read(&f.marker).unwrap(), original);
    }
    let absent = ReviewedDesktopHandoff {
        client: "codex",
        ..expected
    };
    assert!(!settle_reviewed_desktop_handoff(
        &f.shared,
        "fixture",
        &f.audit,
        &absent,
        Confirm,
        || panic!("wrong client")
    )
    .unwrap());
    for observed in [None, Some("3.0.1"), Some("4.0")] {
        assert!(settle_reviewed_desktop_handoff(
            &f.shared,
            "fixture",
            &f.audit,
            &expected,
            Confirm,
            || Ok(observed.map(str::to_owned))
        )
        .is_err());
        assert_eq!(fs::read(&f.marker).unwrap(), original);
        assert!(get_managed_install(&f.shared, "claude-native")
            .unwrap()
            .is_none());
    }
    assert!(settle_reviewed_desktop_handoff(
        &f.shared,
        "fixture",
        &f.audit,
        &expected,
        Confirm,
        || Err(InstallerError::PreconditionFailed("query failed".into()))
    )
    .is_err());
    assert_eq!(fs::read(&f.marker).unwrap(), original);
    assert!(settle_reviewed_desktop_handoff(
        &f.shared,
        "fixture",
        &f.audit,
        &expected,
        Confirm,
        || Ok(Some("2.0.0.0".into()))
    )
    .unwrap());
    assert_eq!(
        get_managed_install(&f.shared, "claude-native")
            .unwrap()
            .unwrap()
            .artifact_sha256,
        sha
    );
    assert!(!f.marker.exists());
    assert!(!settle_reviewed_desktop_handoff(
        &f.shared,
        "fixture",
        &f.audit,
        &expected,
        Confirm,
        || panic!("already settled")
    )
    .unwrap());
    assert_eq!(f.audit.snapshot().len(), 1);
}

#[test]
fn reviewed_abandon_distinguishes_cancellation_from_a_completed_async_downgrade() {
    use installer::native_installer::{
        settle_reviewed_desktop_handoff, DesktopHandoffAction::Abandon, ReviewedDesktopHandoff,
    };
    for (prior, observed, completed) in [
        ("3.0", "3.0", false),
        ("2.0", "2.0", false),
        ("3.0", "2.0", true),
    ] {
        let f = NativeFixture::new();
        let launch = ReviewedDriver::new(prior, NativeExecOutcome::LostExitStatus);
        assert!(f.launch(&launch, "pending", b"approved").is_err());
        let sha = sha256_hex(b"approved");
        let expected = ReviewedDesktopHandoff {
            client: "claude",
            tx_id: "pending",
            installer_sha256: &sha,
            expected_version: "2.0",
            previous_version: Some(prior),
            target_root_id: None,
        };
        let original = fs::read(&f.marker).unwrap();
        for unexpected in [None, Some("7.0")] {
            assert!(settle_reviewed_desktop_handoff(
                &f.shared,
                "fixture",
                &f.audit,
                &expected,
                Abandon,
                || Ok(unexpected.map(str::to_owned))
            )
            .is_err());
            assert_eq!(fs::read(&f.marker).unwrap(), original);
        }
        assert!(settle_reviewed_desktop_handoff(
            &f.shared,
            "fixture",
            &f.audit,
            &expected,
            Abandon,
            || Ok(Some(observed.into()))
        )
        .unwrap());
        assert_eq!(
            get_managed_install(&f.shared, "claude-native")
                .unwrap()
                .is_some(),
            completed
        );
        assert!(!f.marker.exists());
        assert_eq!(launch.invocations.load(Ordering::SeqCst), 1);
        let audit = f.audit.snapshot();
        assert_eq!(audit.len(), 1);
        assert_eq!(
            audit[0].action,
            if completed {
                "native-app-install"
            } else {
                "native-app-handoff-cancelled"
            }
        );
    }
}

#[test]
fn reviewed_manual_dismissal_releases_exact_pending_or_review_intent_without_claiming_another_installation(
) {
    use installer::native_installer::{
        settle_reviewed_desktop_handoff, DesktopHandoffAction, ReviewedDesktopHandoff,
    };
    for (prior, observed, state) in [
        (None, Some("3.0"), "pending"),
        (Some("3.0"), Some("7.0"), "needs-manual-review"),
        (Some("3.0"), None, "pending"),
    ] {
        let fixture = NativeFixture::new();
        let launch = ReviewedDriver::new("3.0", NativeExecOutcome::LostExitStatus);
        assert!(fixture.launch(&launch, "reviewed", b"approved").is_err());
        let mut intent: serde_json::Value =
            serde_json::from_slice(&fs::read(&fixture.marker).unwrap()).unwrap();
        intent["state"] = serde_json::json!(state);
        intent["previousVersion"] = serde_json::json!(prior);
        fs::write(&fixture.marker, serde_json::to_vec(&intent).unwrap()).unwrap();
        let sha = sha256_hex(b"approved");
        let settle = |tx| {
            settle_reviewed_desktop_handoff(
                &fixture.shared,
                "fixture",
                &fixture.audit,
                &ReviewedDesktopHandoff {
                    client: "claude",
                    tx_id: tx,
                    installer_sha256: &sha,
                    expected_version: "2.0",
                    previous_version: prior,
                    target_root_id: None,
                },
                DesktopHandoffAction::DismissReviewed,
                || Ok(observed.map(str::to_owned)),
            )
        };
        assert!(settle("wrong").is_err());
        assert!(fixture.marker.is_file());
        assert!(settle("reviewed").unwrap());
        assert!(!fixture.marker.exists());
        assert!(get_managed_install(&fixture.shared, "claude-native")
            .unwrap()
            .is_none());
        assert_eq!(fixture.audit.snapshot().len(), 1);
        assert_eq!(
            fixture.audit.snapshot()[0].action,
            "native-app-handoff-cancelled"
        );
    }
}
