use std::fs;
use std::path::Path;
use std::sync::Mutex;

use super::*;
use asar_core::fixture::{build_synthetic_electron_exe, snapshot_dir_sha256, AsarFixtureBuilder};
use asar_core::AsarPatchSpec;

/// Match the durable sink's one-event-per-transaction contract.
#[derive(Default)]
struct TestAuditSink {
    records: Mutex<Vec<AuditRecord>>,
}

impl TestAuditSink {
    fn records(&self) -> Vec<AuditRecord> {
        self.records.lock().unwrap().clone()
    }

    fn count_for_tx(&self, tx_id: &str) -> usize {
        self.records
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some(tx_id))
            .count()
    }
}

impl AuditSink for TestAuditSink {
    fn append_idempotent(&self, record: AuditRecord) -> std::result::Result<(), String> {
        let mut guard = self.records.lock().unwrap();
        if let Some(ref tid) = record.tx_id {
            if guard
                .iter()
                .any(|r| r.tx_id.as_deref() == Some(tid.as_str()) && r.action == record.action)
            {
                return Ok(());
            }
        }
        guard.push(record);
        Ok(())
    }
}

struct MockSigVerifier(CodeSignatureStatus);
impl SignatureVerifier for MockSigVerifier {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        self.0.clone()
    }
}

#[test]
fn recovery_reclaims_abandoned_archive_inputs_and_preserves_active_producers() {
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(tx_engine::next_tx_id("scratch-recovery"));
    let shared = SharedStateRoot::with_base_dir(base.join("shared"));
    let audit = TestAuditSink::default();
    let target = setup_synthetic_app(&base.join("app"), "1.0.0", "const s = 'Hello';", &[1, 2, 3]);
    let lock = shared
        .try_acquire_lock(&target.install_root, "test", "prepare", "localize")
        .unwrap();
    let inputs = lock.install_state_dir().join("inputs");
    let seed = || {
        for name in ["asar-plan", "asar-repack", "unrelated"] {
            fs::create_dir_all(inputs.join(name)).unwrap();
            fs::write(inputs.join(name).join("payload"), b"interrupted").unwrap();
        }
    };
    let removed = || ["asar-plan", "asar-repack"].map(|name| !inputs.join(name).exists());
    seed();
    reread_and_finalize_under_lock(&lock, &audit).unwrap();
    let reread = removed();
    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", b"const s = 'updated';".to_vec());
    let interrupted = tx_engine::fault_injection::with(CrashPoint::AfterPreparing, || {
        execute_versioned_asar_patch(
            &lock,
            &target,
            &spec,
            None,
            &[],
            "interrupted",
            "test",
            "planning",
            &ConservativeDefaultSignatureVerifier,
            &audit,
        )
    })
    .unwrap_err();
    assert!(interrupted.to_string().contains("AfterPreparing"));
    seed();
    let outcome = recover_journal_under_lock(&lock, "interrupted", &audit, &|_| Ok(())).unwrap();
    let recovered = removed();
    assert_eq!(outcome.final_state, TxState::RolledBack);
    let active = PatchScratch::planning(&lock).unwrap();
    fs::write(active.path().join("payload"), b"current").unwrap();
    reread_and_finalize_under_lock(&lock, &audit).unwrap();
    assert_eq!(fs::read(active.path().join("payload")).unwrap(), b"current");
    assert_eq!(
        fs::read(inputs.join("unrelated/payload")).unwrap(),
        b"interrupted"
    );
    drop(active);
    drop(lock);
    fs::remove_dir_all(base).unwrap();
    assert_eq!((reread, recovered), ([true, true], [true, true]));
}

fn setup_synthetic_app(
    root: &Path,
    version: &str,
    js_body: &str,
    unpacked_bytes: &[u8],
) -> InstallTargetFiles {
    let asar_path = root.join("resources").join("app.asar");
    let exe_path = root.join("App.exe");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("demo-app", version)
        .add_text("dist/main.js", js_body)
        .add_unpacked_file("native/addon.node", unpacked_bytes.to_vec())
        .add_symlink("bin/app", "../dist/main.js");
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();

    InstallTargetFiles {
        app: "demo".into(),
        install_root: root.to_path_buf(),
        primary_asar: asar_path,
        secondary_asar: None,
        exe_path: Some(exe_path),
        explicit_app_version: None,
    }
}

/// Suite C-1: `PREPARING` crash dual-branch (clean rollback writes ROLLED_BACK BEFORE cleanup;
/// external modification during PREPARING preserves scene & enters RECOVERY_BLOCKED_EXTERNAL_CHANGE).
#[test]
fn suite_c_preparing_crash_handles_clean_and_externally_modified_branches() {
    let base = std::env::temp_dir().join("cca_suite_c_preparing_test");
    let _ = fs::remove_dir_all(&base);
    let shared = SharedStateRoot::with_base_dir(base.join("shared"));
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified);

    // Branch 1: Clean PREPARING interruption -> ROLLED_BACK persisted, audit written, temps cleaned
    let app1 = base.join("app_clean");
    let target1 = setup_synthetic_app(&app1, "1.0.0", "const s = 'Hello';", &[1, 2, 3]);
    let snap1 = snapshot_dir_sha256(&app1, false).unwrap();

    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", "const s = '你好';".as_bytes().to_vec());
    {
        let lock = shared
            .try_acquire_lock(&app1, "unlocked", "tx-prep-1", "localize")
            .unwrap();
        let err = tx_engine::fault_injection::with(CrashPoint::AfterPreparing, || {
            execute_versioned_asar_patch(
                &lock,
                &target1,
                &spec,
                None,
                &[],
                "tx-prep-1",
                "unlocked",
                "prep crash",
                &sig,
                &audit,
            )
        })
        .unwrap_err();
        assert!(err.to_string().contains("AfterPreparing"));
    }

    // Read-only discovery must find PREPARING without writing anything.
    let (_, state_dir1) = shared.install_dir_for(&app1).unwrap();
    let pending = discover_pending_journals_readonly(&state_dir1).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, TxState::Preparing);

    // Guarded recovery under lock -> persists ROLLED_BACK, audits, cleans temps!
    {
        let lock = shared
            .try_acquire_lock(&app1, "unlocked", "rec-1", "recover")
            .unwrap();
        let outcome = recover_journal_under_lock(&lock, "tx-prep-1", &audit, &|_| Ok(())).unwrap();
        assert_eq!(outcome.final_state, TxState::RolledBack);
        let jrn = load_journal_under_lock(&lock, "tx-prep-1").unwrap();
        assert!(jrn.audit_committed && jrn.temp_cleaned);
    }
    assert_eq!(snap1, snapshot_dir_sha256(&app1, false).unwrap());
    assert_eq!(audit.count_for_tx("tx-prep-1"), 1);

    // Branch 2: PREPARING interruption + external modification before recovery -> preserve scene & block!
    let app2 = base.join("app_ext_mod");
    let target2 = setup_synthetic_app(&app2, "1.0.0", "const s = 'Hello';", &[1, 2, 3]);
    {
        let lock = shared
            .try_acquire_lock(&app2, "unlocked", "tx-prep-2", "localize")
            .unwrap();
        let _ = tx_engine::fault_injection::with(CrashPoint::AfterPreparing, || {
            execute_versioned_asar_patch(
                &lock,
                &target2,
                &spec,
                None,
                &[],
                "tx-prep-2",
                "unlocked",
                "prep crash ext",
                &sig,
                &audit,
            )
        });
    }
    // External tool alters app.asar while app is crashed!
    fs::write(&target2.primary_asar, b"EXTERNALLY_MODIFIED_CONTENT").unwrap();
    let staged_tmp = tx_scoped_sibling_path(&target2.primary_asar, "tx-prep-2", "tmp");
    assert!(staged_tmp.is_file());

    {
        let lock = shared
            .try_acquire_lock(&app2, "unlocked", "rec-2", "recover")
            .unwrap();
        let err = recover_journal_under_lock(&lock, "tx-prep-2", &audit, &|_| Ok(())).unwrap_err();
        assert!(matches!(
            err,
            InstallStateError::RecoveryBlockedExternalChange(_)
        ));

        // Scene preserved (temp evidence & external target untouched) + journal marked blocked!
        assert!(staged_tmp.is_file());
        assert_eq!(
            fs::read(&target2.primary_asar).unwrap(),
            b"EXTERNALLY_MODIFIED_CONTENT"
        );
        let jrn: TxJournal = serde_json::from_slice(
            &fs::read(journal_file_path(&lock.tx_dir(), "tx-prep-2")).unwrap(),
        )
        .unwrap();
        assert_eq!(jrn.state, TxState::RecoveryBlockedExternalChange);

        // Subsequent new mutations MUST remain blocked across restarts!
        let block_err = tx_engine::TxRequest::new("tx-new", "demo", "localize", "unlocked", &[])
            .note("should block")
            .execute(&lock, &audit)
            .unwrap_err();
        assert!(matches!(
            block_err,
            tx_engine::TxError::UnresolvedTransaction { .. }
        ));
    }

    let _ = fs::remove_dir_all(&base);
}

/// Suite C-2: Crash AFTER persisting terminal state (COMMITTED & ROLLED_BACK) BEFORE writing audit /
/// cleaning temps -> two consecutive restarts produce EXACTLY ONE audit record and zero target mutations!
#[test]
fn suite_c_post_terminal_crash_finalizes_idempotently_across_two_restarts() {
    let base = std::env::temp_dir().join("cca_suite_c_post_terminal_test");
    let _ = fs::remove_dir_all(&base);
    let shared = SharedStateRoot::with_base_dir(base.join("shared"));
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified);
    let app = base.join("app");
    let target = setup_synthetic_app(&app, "1.0.0", "const s = 'Hello';", &[7, 8]);

    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", "const s = '你好';".as_bytes().to_vec());

    // Crash RIGHT AFTER writing COMMITTED, before audit and before temp cleanup!
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "tx-term-1", "localize")
            .unwrap();
        let err = tx_engine::fault_injection::with(CrashPoint::AfterTerminalBeforeAudit, || {
            execute_versioned_asar_patch(
                &lock,
                &target,
                &spec,
                None,
                &[],
                "tx-term-1",
                "unlocked",
                "commit before audit crash",
                &sig,
                &audit,
            )
        })
        .unwrap_err();
        assert!(err.to_string().contains("AfterTerminalBeforeAudit"));
    }

    // Verify live files are already committed, audit has 0 entries for tx-term-1, preimages still on disk!
    let snap_after_commit = snapshot_dir_sha256(&app, false).unwrap();
    assert_eq!(audit.count_for_tx("tx-term-1"), 0);
    let (_, state_dir) = shared.install_dir_for(&app).unwrap();
    assert!(state_dir
        .join("tx")
        .join("tx-term-1")
        .join("preimages")
        .is_dir());

    // Restart #1 under lock -> finalizes audit (2 files: app.asar + App.exe) & temp cleanup without touching live target files!
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "boot-1", "inspect")
            .unwrap();
        let summary = reread_and_finalize_under_lock(&lock, &audit).unwrap();
        assert_eq!(summary.finalized_terminal_tx_ids, vec!["tx-term-1"]);
        assert!(summary.unresolved_journals.is_empty());
    }
    assert_eq!(audit.count_for_tx("tx-term-1"), 1);
    let term_records: Vec<_> = audit
        .records()
        .into_iter()
        .filter(|r| r.tx_id.as_deref() == Some("tx-term-1") && r.action == "localize")
        .collect();
    assert_eq!(term_records.len(), 1);
    assert_eq!(term_records[0].files.len(), 2);
    assert!(term_records[0]
        .files
        .iter()
        .any(|r| r.target_path.ends_with("app.asar")
            && r.before_sha256.is_some()
            && r.after_sha256.is_some()
            && r.before_sha256 != r.after_sha256));
    assert!(term_records[0]
        .files
        .iter()
        .any(|r| r.target_path.ends_with("App.exe")
            && r.before_sha256.is_some()
            && r.after_sha256.is_some()
            && r.before_sha256 != r.after_sha256));
    assert_eq!(snap_after_commit, snapshot_dir_sha256(&app, false).unwrap());
    assert!(!state_dir
        .join("tx")
        .join("tx-term-1")
        .join("preimages")
        .exists());

    // Restart #2 under lock -> idempotent no-op, one audit event, targets untouched,
    // AND BackupSet.last_patched_files was durably synced so baseline classifies as PatchedByCca!
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "boot-2", "inspect")
            .unwrap();
        let summary2 = reread_and_finalize_under_lock(&lock, &audit).unwrap();
        assert!(summary2.finalized_terminal_tx_ids.is_empty());
        assert!(summary2.unresolved_journals.is_empty());
        let cls = classify_install_baseline(&target, &lock.backups_dir(), &sig).unwrap();
        assert_eq!(cls.state, InstallBaselineState::PatchedByCca);
    }
    assert_eq!(audit.count_for_tx("tx-term-1"), 1);
    assert_eq!(snap_after_commit, snapshot_dir_sha256(&app, false).unwrap());

    // Also test ROLLED_BACK terminal state persisted before audit/cleanup -> two consecutive restarts!
    let app_rb = base.join("app_rb_term");
    let target_rb = setup_synthetic_app(&app_rb, "1.0.0", "const s = 'Orig';", &[4, 5]);
    let snap_rb_orig = snapshot_dir_sha256(&app_rb, false).unwrap();
    {
        let lock = shared
            .try_acquire_lock(&app_rb, "unlocked", "tx-rb-term", "localize")
            .unwrap();
        let _ = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || {
            execute_versioned_asar_patch(
                &lock,
                &target_rb,
                &spec,
                None,
                &[],
                "tx-rb-term",
                "unlocked",
                "mid commit crash",
                &sig,
                &audit,
            )
        });
        // Crash RIGHT AFTER writing ROLLED_BACK terminal state, before audit & temp cleanup!
        let err = tx_engine::fault_injection::with(CrashPoint::AfterTerminalBeforeAudit, || {
            recover_journal_under_lock(&lock, "tx-rb-term", &audit, &|_| Ok(()))
        })
        .unwrap_err();
        assert!(err.to_string().contains("AfterTerminalBeforeAudit"));
    }
    // Before restart #1: live targets already match original, while tx-scoped temp file is NOT cleaned yet!
    assert_eq!(snap_rb_orig, snapshot_dir_sha256(&app_rb, true).unwrap());
    assert!(
        tx_scoped_sibling_path(target_rb.exe_path.as_ref().unwrap(), "tx-rb-term", "tmp").is_file()
    );
    assert_eq!(audit.count_for_tx("tx-rb-term"), 0);

    for boot in ["rb-boot-1", "rb-boot-2"] {
        let lock = shared
            .try_acquire_lock(&app_rb, "unlocked", boot, "inspect")
            .unwrap();
        let _ = reread_and_finalize_under_lock(&lock, &audit).unwrap();
    }
    assert_eq!(audit.count_for_tx("tx-rb-term"), 1);
    let rolled_back = audit
        .records()
        .into_iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-rb-term"))
        .unwrap();
    assert_eq!(rolled_back.action, "crash-recovery-rollback");
    assert_eq!(rolled_back.files.len(), 2);
    for path in ["app.asar", "App.exe"] {
        let file = rolled_back
            .files
            .iter()
            .find(|f| f.target_path.ends_with(path))
            .unwrap();
        assert!(file.before_sha256.is_some());
        assert_eq!(file.after_sha256, file.before_sha256);
    }
    assert_eq!(snap_rb_orig, snapshot_dir_sha256(&app_rb, false).unwrap());

    let _ = fs::remove_dir_all(&base);
}

/// Suite C-3: Patched A -> Patched B crash mid-COMMITTING + DOUBLE-INTERRUPTED ROLLING_BACK
/// recovers cleanly to Patched A (NEVER factory original!), never falsely flags external change!
#[test]
fn suite_c_patch_a_to_b_crash_and_double_interrupted_rollback_recovers_to_a() {
    let base = std::env::temp_dir().join("cca_suite_c_a_to_b_double_crash");
    let _ = fs::remove_dir_all(&base);
    let shared = SharedStateRoot::with_base_dir(base.join("shared"));
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "Official Demo Inc.".into(),
    });
    let app = base.join("app");
    let target = setup_synthetic_app(&app, "1.0.0", "const s = 'Factory';", &[1, 2]);
    let factory_snap = snapshot_dir_sha256(&app, false).unwrap();

    // Step 1: Successfully apply Localization Pack A.
    let mut spec_a = AsarPatchSpec::new();
    spec_a.replace("dist/main.js", b"const s = 'Pack_A';".to_vec());
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "tx-a", "localize")
            .unwrap();
        execute_versioned_asar_patch(
            &lock,
            &target,
            &spec_a,
            None,
            &[],
            "tx-a",
            "unlocked",
            "apply pack A",
            &sig,
            &audit,
        )
        .unwrap();
    }
    let patch_a_snap = snapshot_dir_sha256(&app, false).unwrap();
    assert_ne!(factory_snap, patch_a_snap);

    // Step 2: Upgrade Pack A -> Pack B and CRASH mid-COMMITTING after swapping ASAR (file 1) before EXE (file 2)!
    let mut spec_b = AsarPatchSpec::new();
    spec_b.replace("dist/main.js", b"const s = 'Pack_B';".to_vec());
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "tx-b", "localize")
            .unwrap();
        let err = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || {
            execute_versioned_asar_patch(
                &lock,
                &target,
                &spec_b,
                None,
                &[],
                "tx-b",
                "unlocked",
                "upgrade A -> B",
                &sig,
                &audit,
            )
        })
        .unwrap_err();
        assert!(err.to_string().contains("MidCommittingAfter(1)"));
    }

    // Now ASAR is Pack B while EXE is still Pack A! Simulate Recovery #1 CRASHING during ROLLING_BACK!
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "rec-b1", "recover")
            .unwrap();
        let err = tx_engine::fault_injection::with(CrashPoint::MidRollingBackAfter(1), || {
            recover_journal_under_lock(&lock, "tx-b", &audit, &|_| Ok(()))
        })
        .unwrap_err();
        assert!(err.to_string().contains("MidRollingBackAfter(1)"));
        let jrn: TxJournal =
            serde_json::from_slice(&fs::read(journal_file_path(&lock.tx_dir(), "tx-b")).unwrap())
                .unwrap();
        assert_eq!(jrn.state, TxState::RollingBack);
    }

    // Recovery #2 resumes cleanly -> MUST restore EXACTLY Pack A (not Factory!), persist ROLLED_BACK!
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "rec-b2", "recover")
            .unwrap();
        let outcome = recover_journal_under_lock(&lock, "tx-b", &audit, &|_| Ok(())).unwrap();
        assert_eq!(outcome.final_state, TxState::RolledBack);

        // Installation STILL classifies cleanly as PatchedByCca (Pack A)!
        let cls = classify_install_baseline(&target, &lock.backups_dir(), &sig).unwrap();
        assert_eq!(cls.state, InstallBaselineState::PatchedByCca);
    }
    assert_eq!(patch_a_snap, snapshot_dir_sha256(&app, false).unwrap());
    assert_eq!(audit.count_for_tx("tx-b"), 1);

    let _ = fs::remove_dir_all(&base);
}

/// Suite C-4: Instance B reads stale COMMITTING snapshot before lock; Instance A commits & drops lock;
/// Instance B acquires lock and re-reads disk -> sees COMMITTED and MUST NOT roll back Instance A!
#[test]
fn suite_c_lock_inner_reread_prevents_rolling_back_completed_commit() {
    let base = std::env::temp_dir().join("cca_suite_c_lock_reread_test");
    let _ = fs::remove_dir_all(&base);
    let shared = SharedStateRoot::with_base_dir(base.join("shared"));
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified);
    let app = base.join("app");
    let target = setup_synthetic_app(&app, "1.0.0", "const s = 'Orig';", &[3, 4]);

    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", b"const s = 'CommittedByA';".to_vec());

    // Instance A commits cleanly and drops lock.
    {
        let lock_a = shared
            .try_acquire_lock(&app, "unlocked", "tx-a-done", "localize")
            .unwrap();
        execute_versioned_asar_patch(
            &lock_a,
            &target,
            &spec,
            None,
            &[],
            "tx-a-done",
            "unlocked",
            "A commits",
            &sig,
            &audit,
        )
        .unwrap();
    }
    let committed_snap = snapshot_dir_sha256(&app, false).unwrap();

    // Instance B had a stale Phase-A snapshot naming "tx-a-done" as COMMITTING, acquires lock,
    // calls recover_journal_under_lock("tx-a-done") -> lock-inner re-read sees COMMITTED -> NO rollback!
    {
        let lock_b = shared
            .try_acquire_lock(&app, "custom-edition", "rec-b", "recover")
            .unwrap();
        let outcome =
            recover_journal_under_lock(&lock_b, "tx-a-done", &audit, &|_| Ok(())).unwrap();
        assert_eq!(outcome.final_state, TxState::Committed);
        assert_eq!(outcome.rolled_back_files, 0);
    }
    assert_eq!(committed_snap, snapshot_dir_sha256(&app, false).unwrap());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn store_probe_unavailable_blocks_only_unpacked_files_requiring_package_evidence() {
    struct StoreUnavailable;
    impl SignatureVerifier for StoreUnavailable {
        fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
            CodeSignatureStatus::VerifiedOfficial {
                publisher: "fixture".into(),
            }
        }
        fn verify_store_package_provenance(&self, _: &Path, _: &str) -> CodeSignatureStatus {
            CodeSignatureStatus::VerificationUnavailable {
                reason: "store probe timeout".into(),
            }
        }
    }
    let base = std::env::temp_dir().join(tx_engine::next_tx_id("store-signature-probe"));
    let app = base.join("app");
    let backups = base.join("state/backups");
    let target = setup_synthetic_app(&app, "1.0.0", "const x = 'stock';", b"MZ01");
    let binary = app.join("resources/app.asar.unpacked/native/addon.node");
    fs::write(app.join("AppxBlockMap.xml"), "<BlockMap/>").unwrap();
    for product in ["OpenAI.Codex", "Claude"] {
        fs::write(
            app.join("AppxManifest.xml"),
            format!(r#"<Package><Identity Name="{product}"/></Package>"#),
        )
        .unwrap();
        fs::write(&binary, b"MZ01").unwrap();
        assert_eq!(
            classify_install_baseline(&target, &backups, &StoreUnavailable)
                .unwrap()
                .state,
            InstallBaselineState::VerifiedOfficialBaseline
        );
        fs::write(&binary, b"MZ01resigned").unwrap();
        assert!(matches!(
            classify_install_baseline(&target, &backups, &StoreUnavailable),
            Err(InstallStateError::SignatureUnavailable(_))
        ));
        assert_eq!(
            classify_install_baseline(&target, &backups, &ConservativeDefaultSignatureVerifier)
                .unwrap()
                .state,
            InstallBaselineState::UpgradeIncomplete
        );
        fs::remove_file(&binary).unwrap();
        assert_eq!(
            classify_install_baseline(&target, &backups, &StoreUnavailable)
                .unwrap()
                .state,
            InstallBaselineState::UpgradeIncomplete
        );
    }
    assert!(!base.join("state").exists());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn interrupted_signature_probe_never_persists_or_replaces_a_baseline_but_keeps_exact_restore() {
    let base = std::env::temp_dir().join(tx_engine::next_tx_id("signature-probe"));
    let app = base.join("app");
    let target = setup_synthetic_app(&app, "1.0.0", "const x = 'stock';", &[1, 2]);
    let shared = SharedStateRoot::with_base_dir(base.join("state"));
    let lock = shared
        .try_acquire_lock(&app, "fixture", "sig-test", "localize")
        .unwrap();
    let backups = lock.backups_dir();
    let audit = TestAuditSink::default();
    let official = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "fixture".into(),
    });
    let unavailable = MockSigVerifier(CodeSignatureStatus::VerificationUnavailable {
        reason: "probe timeout".into(),
    });
    let rejected = MockSigVerifier(CodeSignatureStatus::VerificationFailed {
        reason: "invalid signature".into(),
    });
    assert!(serde_json::to_vec(&unavailable.0).is_err());
    assert_eq!(
        classify_install_baseline(&target, &backups, &rejected)
            .unwrap()
            .state,
        InstallBaselineState::RecordedLocalInitialBaseline
    );
    let stock = snapshot_dir_sha256(&app, false).unwrap();
    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", b"const x = 'changed';".to_vec());
    let patch = |id: &str, verifier: &dyn SignatureVerifier| {
        execute_versioned_asar_patch(
            &lock,
            &target,
            &spec,
            None,
            &[],
            id,
            "fixture",
            "test",
            verifier,
            &audit,
        )
    };
    assert!(matches!(
        patch("sig-incomplete", &unavailable),
        Err(InstallStateError::SignatureUnavailable(_))
    ));
    assert_eq!(snapshot_dir_sha256(&app, false).unwrap(), stock);
    assert!(load_active_backup(&backups).unwrap().is_none());
    assert!(audit.records().is_empty());
    let mut initial = classify_install_baseline(&target, &backups, &official).unwrap();
    initial.signature_status = unavailable.0.clone();
    assert!(matches!(
        create_versioned_backup_set(
            &lock,
            &target,
            &initial,
            BaselineProvenance::VerifiedOfficialBaseline,
            "unavailable",
            false
        ),
        Err(InstallStateError::SignatureUnavailable(_))
    ));
    assert!(!backups.join("unavailable").exists());

    let result = patch("sig-retry", &official).unwrap();
    assert_eq!(
        result.baseline_provenance,
        BaselineProvenance::VerifiedOfficialBaseline
    );
    assert_eq!(
        classify_install_baseline(&target, &backups, &rejected)
            .unwrap()
            .state,
        InstallBaselineState::PatchedByCca
    );
    assert!(matches!(
        patch("sig-patched", &unavailable),
        Err(InstallStateError::SignatureUnavailable(_))
    ));
    execute_versioned_restore(
        &lock,
        &target,
        &[],
        "sig-restore",
        "fixture",
        &unavailable,
        &audit,
    )
    .unwrap();
    assert_eq!(snapshot_dir_sha256(&app, false).unwrap(), stock);
    let before = load_active_backup(&backups).unwrap().unwrap();
    assert_eq!(before.backup_id, result.backup_id);
    assert_eq!(before.schema_version, 1);
    assert!(matches!(
        patch("sig-stock", &unavailable),
        Err(InstallStateError::SignatureUnavailable(_))
    ));
    assert_eq!(snapshot_dir_sha256(&app, false).unwrap(), stock);

    for version in ["1.0.0", "2.0.0"] {
        setup_synthetic_app(&app, version, "const x = 'replacement';", &[3, 4]);
        let replacement = snapshot_dir_sha256(&app, false).unwrap();
        assert!(matches!(
            accept_unverified_version_as_local_baseline(&lock, &target, &unavailable, "denied"),
            Err(InstallStateError::SignatureUnavailable(_))
        ));
        assert!(execute_versioned_restore(
            &lock,
            &target,
            &[],
            "sig-unrelated",
            "fixture",
            &unavailable,
            &audit
        )
        .is_err());
        assert_eq!(snapshot_dir_sha256(&app, false).unwrap(), replacement);
        assert_eq!(load_active_backup(&backups).unwrap().unwrap(), before);
    }
    assert_eq!(
        classify_install_baseline(&target, &backups, &official)
            .unwrap()
            .state,
        InstallBaselineState::VerifiedUpstreamUpgrade
    );
    drop(lock);
    fs::remove_dir_all(base).unwrap();
}

/// Suite C-5: 7-state baseline classification including:
/// - Unsigned local install: Local baseline -> localize -> restore -> STILL RecordedLocalInitialBaseline -> re-localize!
/// - Signed official install upgraded with FAILED signature -> UnverifiedVersionChange (retains old BackupSet!),
///   then explicit acceptance records new RecordedLocalInitialBaseline (NEVER VerifiedOfficialBaseline)!
/// - Signed official upgrade -> VerifiedUpstreamUpgrade!
/// - UpgradeIncomplete & UnknownModified!
#[test]
fn suite_c_seven_state_baseline_classification_and_unsigned_restore_relocalize() {
    let base = std::env::temp_dir().join("cca_suite_c_7state_baseline");
    let _ = fs::remove_dir_all(&base);
    let shared = SharedStateRoot::with_base_dir(base.join("shared"));
    let audit = TestAuditSink::default();

    // Part 1: Unsigned local install -> Local baseline -> localize -> restore -> re-localize!
    let app_unsigned = base.join("unsigned_app");
    let target_u = setup_synthetic_app(&app_unsigned, "1.0.0", "const s = 'EN';", &[9, 9]);
    let snap_u_orig = snapshot_dir_sha256(&app_unsigned, false).unwrap();
    let sig_unsigned = MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified);

    let mut spec_zh = AsarPatchSpec::new();
    spec_zh.replace("dist/main.js", b"const s = 'ZH';".to_vec());

    {
        let lock = shared
            .try_acquire_lock(&app_unsigned, "unlocked", "tx-u1", "localize")
            .unwrap();
        let res1 = execute_versioned_asar_patch(
            &lock,
            &target_u,
            &spec_zh,
            None,
            &[],
            "tx-u1",
            "unlocked",
            "first localize",
            &sig_unsigned,
            &audit,
        )
        .unwrap();
        assert_eq!(
            res1.baseline_state_before,
            InstallBaselineState::RecordedLocalInitialBaseline
        );
        assert_eq!(
            res1.baseline_provenance,
            BaselineProvenance::RecordedLocalInitialBaseline
        );

        // Restore back to recorded local initial baseline.
        execute_versioned_restore(
            &lock,
            &target_u,
            &[],
            "tx-u-rst",
            "unlocked",
            &sig_unsigned,
            &audit,
        )
        .unwrap();
        assert_eq!(
            snap_u_orig,
            snapshot_dir_sha256(&app_unsigned, false).unwrap()
        );

        // Must classify as RecordedLocalInitialBaseline preserving original provenance & allow re-localize!
        let cls_after_restore =
            classify_install_baseline(&target_u, &lock.backups_dir(), &sig_unsigned).unwrap();
        assert_eq!(
            cls_after_restore.state,
            InstallBaselineState::RecordedLocalInitialBaseline
        );

        let res2 = execute_versioned_asar_patch(
            &lock,
            &target_u,
            &spec_zh,
            None,
            &[],
            "tx-u2",
            "unlocked",
            "re-localize after restore",
            &sig_unsigned,
            &audit,
        )
        .unwrap();
        assert_eq!(
            res2.baseline_provenance,
            BaselineProvenance::RecordedLocalInitialBaseline
        );
        assert_eq!(res2.backup_id, res1.backup_id);
    }

    // Part 2: VerifiedOfficialBaseline -> new version with FAILED signature -> UnverifiedVersionChange (old backup retained!)
    let app_signed = base.join("signed_app");
    let target_s = setup_synthetic_app(&app_signed, "1.0.0", "const s = 'EN_1';", &[1, 1]);
    let sig_ok = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "Vendor Corp".into(),
    });
    let sig_fail = MockSigVerifier(CodeSignatureStatus::VerificationFailed {
        reason: "invalid signature".into(),
    });

    let old_backup_id = {
        let lock = shared
            .try_acquire_lock(&app_signed, "unlocked", "tx-s1", "localize")
            .unwrap();
        let res = execute_versioned_asar_patch(
            &lock,
            &target_s,
            &spec_zh,
            None,
            &[],
            "tx-s1",
            "unlocked",
            "signed v1",
            &sig_ok,
            &audit,
        )
        .unwrap();
        assert_eq!(
            res.baseline_provenance,
            BaselineProvenance::VerifiedOfficialBaseline
        );
        res.backup_id
    };

    // Replace disk with self-consistent v2.0.0, but signature verification FAILS!
    let _ = setup_synthetic_app(&app_signed, "2.0.0", "const s = 'EN_2';", &[2, 2]);
    {
        let lock = shared
            .try_acquire_lock(&app_signed, "unlocked", "tx-s2", "localize")
            .unwrap();
        let cls_fail =
            classify_install_baseline(&target_s, &lock.backups_dir(), &sig_fail).unwrap();
        assert_eq!(
            cls_fail.state,
            InstallBaselineState::UnverifiedVersionChange
        );

        // Must refuse automatic patch AND preserve old BackupSet intact!
        let err = execute_versioned_asar_patch(
            &lock,
            &target_s,
            &spec_zh,
            None,
            &[],
            "tx-s2",
            "unlocked",
            "should refuse unverified v2",
            &sig_fail,
            &audit,
        )
        .unwrap_err();
        assert!(matches!(err, InstallStateError::BaselineBlocked { .. }));
        let active_still_old = load_active_backup(&lock.backups_dir()).unwrap().unwrap();
        assert_eq!(active_still_old.backup_id, old_backup_id);
        assert!(!active_still_old.archived);

        // With VALID official signature on v2.0.0 -> classifies as VerifiedUpstreamUpgrade!
        let cls_ok = classify_install_baseline(&target_s, &lock.backups_dir(), &sig_ok).unwrap();
        assert_eq!(cls_ok.state, InstallBaselineState::VerifiedUpstreamUpgrade);

        // Explicit user acceptance of failed-signature v2.0.0 records ONLY RecordedLocalInitialBaseline!
        let accepted = accept_unverified_version_as_local_baseline(
            &lock,
            &target_s,
            &sig_fail,
            "bak-v2-local",
        )
        .unwrap();
        assert_eq!(
            accepted.baseline_provenance,
            BaselineProvenance::RecordedLocalInitialBaseline
        );
        assert_eq!(accepted.app_version, "2.0.0");

        // Part 3: UpgradeIncomplete (mismatched EXE hash) & UnknownModified (same version tampered)
        let orig_exe_bytes = fs::read(target_s.exe_path.as_ref().unwrap()).unwrap();
        fs::write(
            target_s.exe_path.as_ref().unwrap(),
            build_synthetic_electron_exe(&[("app.asar", &"f".repeat(64))]),
        )
        .unwrap();
        let cls_inc = classify_install_baseline(&target_s, &lock.backups_dir(), &sig_fail).unwrap();
        assert_eq!(cls_inc.state, InstallBaselineState::UpgradeIncomplete);

        // Restore EXE, tamper ASAR with same version 2.0.0 + matching EXE hash -> UnknownModified!
        let _ = fs::write(target_s.exe_path.as_ref().unwrap(), orig_exe_bytes);
        let _ = setup_synthetic_app(&app_signed, "2.0.0", "const s = 'THIRD_PARTY';", &[2, 2]);
        let cls_unk = classify_install_baseline(&target_s, &lock.backups_dir(), &sig_fail).unwrap();
        assert_eq!(cls_unk.state, InstallBaselineState::UnknownModified);
    }

    let _ = fs::remove_dir_all(&base);
}

/// P2-2 regression: initial `PREPARING` `tx-journal.json` is written BEFORE `preimages/`,
/// and any orphan `tx/<id>/` missing `tx-journal.json` is surfaced & blocks new mutations.
#[test]
fn preparing_journal_precedes_preimages_and_orphan_tx_dir_blocks_new_writes() {
    let base = std::env::temp_dir().join("cca_p2_journal_order_and_orphan_test");
    let _ = fs::remove_dir_all(&base);
    let shared = SharedStateRoot::with_base_dir(base.join("shared"));
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified);
    let app = base.join("app");
    let target = setup_synthetic_app(&app, "1.0.0", "const s = 'Hello';", &[1, 2]);
    let orig_snap = snapshot_dir_sha256(&app, false).unwrap();

    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", b"const s = 'Hi';".to_vec());

    // 1. Crash right after writing `PREPARING` journal, BEFORE `preimages/`!
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "tx-first-jrn", "localize")
            .unwrap();
        let err = tx_engine::fault_injection::with(
            CrashPoint::AfterPreparingJournalBeforePreimages,
            || {
                execute_versioned_asar_patch(
                    &lock,
                    &target,
                    &spec,
                    None,
                    &[],
                    "tx-first-jrn",
                    "unlocked",
                    "crash before preimages",
                    &sig,
                    &audit,
                )
            },
        )
        .unwrap_err();
        assert!(err
            .to_string()
            .contains("AfterPreparingJournalBeforePreimages"));

        // Journal MUST exist while preimages dir MUST NOT exist yet!
        assert!(journal_file_path(&lock.tx_dir(), "tx-first-jrn").is_file());
        assert!(!lock
            .tx_dir()
            .join("tx-first-jrn")
            .join("preimages")
            .exists());

        // Recovering this PREPARING journal cleanly rolls back without needing preimages!
        let rec = recover_journal_under_lock(&lock, "tx-first-jrn", &audit, &|_| Ok(())).unwrap();
        assert_eq!(rec.final_state, TxState::RolledBack);
        assert_eq!(orig_snap, snapshot_dir_sha256(&app, false).unwrap());
    }

    // 2. Plant an orphan `tx/orphan-dir/preimages/00.pre` with NO `tx-journal.json`!
    let (_, state_dir) = shared.install_dir_for(&app).unwrap();
    let orphan_pre = state_dir.join("tx").join("orphan-dir").join("preimages");
    fs::create_dir_all(&orphan_pre).unwrap();
    fs::write(orphan_pre.join("00_primary_asar.pre"), b"orphan-data").unwrap();

    // Phase A read-only discovery MUST surface it as blocked (never silently skip!).
    let pending = discover_pending_journals_readonly(&state_dir).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].tx_id, "orphan-dir");
    assert_eq!(pending[0].state, TxState::RecoveryBlockedExternalChange);

    // Lock-inner inspection MUST block new writes until manually resolved!
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "tx-blocked", "localize")
            .unwrap();
        let err = execute_versioned_asar_patch(
            &lock,
            &target,
            &spec,
            None,
            &[],
            "tx-blocked",
            "unlocked",
            "should block on orphan",
            &sig,
            &audit,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            InstallStateError::UnresolvedTransaction { .. }
        ));

        // An unreadable record must never be mistaken for a missing one.
        let orphan_log = orphan_pre.parent().unwrap().join("tx-journal.json");
        let evidence = b"{incomplete";
        fs::write(&orphan_log, evidence).unwrap();
        assert!(
            resolve_blocked_journal_manually_under_lock(&lock, "orphan-dir", "unsafe", &audit)
                .is_err()
        );
        assert_eq!(fs::read(&orphan_log).unwrap(), evidence);
        assert_eq!(
            fs::read(orphan_pre.join("00_primary_asar.pre")).unwrap(),
            b"orphan-data"
        );
        fs::remove_file(&orphan_log).unwrap();

        let resolved = resolve_blocked_journal_manually_under_lock(
            &lock,
            "orphan-dir",
            "verified and cleaned orphan dir",
            &audit,
        )
        .unwrap();
        assert_eq!(resolved.state, TxState::ResolvedManually);
        assert!(resolved.temp_cleaned);
        assert!(!orphan_pre.exists());
    }
    assert!(discover_pending_journals_readonly(&state_dir)
        .unwrap()
        .is_empty());

    let _ = fs::remove_dir_all(&base);
}

/// P2-1 regression: when temp/preimage deletion fails (e.g. locked file handle on Windows),
/// `temp_cleaned` MUST remain `false` and retry cleanly once the lock is released.
#[cfg(target_os = "windows")]
#[test]
fn cleanup_failure_keeps_temp_cleaned_false_and_retries_after_unlock() {
    use std::os::windows::fs::OpenOptionsExt;

    let base = std::env::temp_dir().join("cca_p2_cleanup_lock_retry_test");
    let _ = fs::remove_dir_all(&base);
    let shared = SharedStateRoot::with_base_dir(base.join("shared"));
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified);
    let app = base.join("app");
    let target = setup_synthetic_app(&app, "1.0.0", "const s = 'Hello';", &[1, 2]);

    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", b"const s = 'Patched';".to_vec());

    // Crash right after audit BEFORE cleanup so preimages/ remains on disk.
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "tx-clean-lock", "localize")
            .unwrap();
        let err = tx_engine::fault_injection::with(CrashPoint::AfterAuditBeforeCleanup, || {
            execute_versioned_asar_patch(
                &lock,
                &target,
                &spec,
                None,
                &[],
                "tx-clean-lock",
                "unlocked",
                "after audit crash",
                &sig,
                &audit,
            )
        })
        .unwrap_err();
        assert!(err.to_string().contains("AfterAuditBeforeCleanup"));
    }

    let (_, state_dir) = shared.install_dir_for(&app).unwrap();
    let preimage_path = preimage_file_path(
        &state_dir.join("tx"),
        "tx-clean-lock",
        "00_primary_asar.pre",
    );
    assert!(preimage_path.is_file());

    // Hold an exclusive Windows file handle (share_mode = 0) preventing deletion!
    let locked_handle = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&preimage_path)
        .unwrap();

    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "retry-1", "inspect")
            .unwrap();
        // Cleanup MUST fail (NOT silently set temp_cleaned = true!).
        let res = reread_and_finalize_under_lock(&lock, &audit);
        assert!(
            res.is_err(),
            "expected cleanup failure while preimage handle is exclusively locked"
        );

        let jrn: TxJournal = serde_json::from_slice(
            &fs::read(journal_file_path(&lock.tx_dir(), "tx-clean-lock")).unwrap(),
        )
        .unwrap();
        assert!(
            !jrn.temp_cleaned,
            "temp_cleaned MUST stay false when cleanup failed"
        );
        assert!(preimage_path.is_file());
    }

    // Pending discovery MUST still report this journal so cleanup retries later.
    assert_eq!(
        discover_pending_journals_readonly(&state_dir)
            .unwrap()
            .len(),
        1
    );

    // Release exclusive handle -> next startup finalizes cleanup cleanly!
    drop(locked_handle);
    {
        let lock = shared
            .try_acquire_lock(&app, "unlocked", "retry-2", "inspect")
            .unwrap();
        let summary = reread_and_finalize_under_lock(&lock, &audit).unwrap();
        assert_eq!(summary.finalized_terminal_tx_ids, vec!["tx-clean-lock"]);

        let jrn = load_journal_under_lock(&lock, "tx-clean-lock").unwrap();
        assert!(jrn.temp_cleaned);
        assert!(!preimage_path.exists());
    }
    assert!(discover_pending_journals_readonly(&state_dir)
        .unwrap()
        .is_empty());

    let _ = fs::remove_dir_all(&base);
}

mod retention_signing;

#[test]
fn stock_actions_restore_secondary_while_preserving_the_live_portal_and_rollback_image() {
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(tx_engine::next_tx_id("dual-actions"));
    let shared = SharedStateRoot::with_base_dir(base.join("state"));
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified);
    let mut target = setup_synthetic_app(&base.join("app"), "1.2.3", "start()", b"native");
    let second = target.primary_asar.with_file_name("ion-dist.asar");
    let hash = AsarFixtureBuilder::new()
        .add_text("view.js", "open()")
        .write_to_disk(&second)
        .unwrap();
    target.secondary_asar = Some(second.clone());
    let primary_hash = asar_core::open_header(&target.primary_asar)
        .unwrap()
        .header_sha256();
    let launcher = target.exe_path.as_ref().unwrap();
    fs::write(
        launcher,
        build_synthetic_electron_exe(&[("app.asar", &primary_hash), ("ion-dist.asar", &hash)]),
    )
    .unwrap();
    let stock_secondary = fs::read(&second).unwrap();
    let stock_primary = fs::read(&target.primary_asar).unwrap();
    let lock = shared
        .try_acquire_lock(&target.install_root, "Mixed", "begin", "test")
        .unwrap();
    let mut portal = AsarPatchSpec::new();
    portal.replace("dist/main.js", b"start();portal()".to_vec());
    let mut language = AsarPatchSpec::new();
    language.replace("view.js", b"translated()".to_vec());
    execute_versioned_asar_patch(
        &lock,
        &target,
        &portal,
        Some(&language),
        &[],
        "both",
        "Mixed",
        "both",
        &sig,
        &audit,
    )
    .unwrap();
    let combined = snapshot_dir_sha256(&target.install_root, false).unwrap();
    let primary = ArchivePlan::new(
        &target.primary_asar,
        tx_engine::sha256_hex(&stock_primary),
        asar_core::AsarOverlay::new(asar_core::parse_asar_bytes(stock_primary).unwrap())
            .apply(portal)
            .unwrap(),
    )
    .unwrap();
    let secondary = ArchivePlan::new(
        &second,
        tx_engine::sha256_hex(&stock_secondary),
        asar_core::AsarOverlay::new(asar_core::parse_asar_bytes(stock_secondary.clone()).unwrap()),
    )
    .unwrap();
    assert!(primary.keeps_live());
    assert!(matches!(
        secondary.action(),
        ArchiveAction::RestoreExactStock
    ));
    let apply = |id: &str| {
        execute_versioned_archive_plan_with_precommit(
            &lock,
            &target,
            &primary,
            Some(&secondary),
            &[],
            None,
            MacosBundleSyncMode::Disabled,
            id,
            "Mixed",
            "portal only",
            &sig,
            &audit,
            &PlatformBundleSigner,
            &mut || Ok(()),
        )
    };
    let failed =
        tx_engine::fault_injection::with(CrashPoint::AfterPreparing, || apply("interrupted"));
    assert!(failed.is_err());
    let preparing = snapshot_dir_sha256(&target.install_root, false).unwrap();
    for (name, digest) in &combined {
        assert_eq!(preparing.get(name), Some(digest));
    }
    assert_eq!(preparing.len(), combined.len() + 2);
    assert_eq!(
        preparing["resources/ion-dist.asar.cca.interrupted.tmp"],
        tx_engine::sha256_hex(&stock_secondary)
    );
    assert!(preparing.contains_key("App.exe.cca.interrupted.tmp"));
    recover_journal_under_lock(&lock, "interrupted", &audit, &|path| {
        lock.validate_target(path)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(
        snapshot_dir_sha256(&target.install_root, false).unwrap(),
        combined
    );
    let out = apply("portal-only").unwrap();
    assert!(!out.journal.files.iter().any(|f| f.role == "primary_asar"));
    assert_eq!(fs::read(&second).unwrap(), stock_secondary);
    assert_eq!(
        asar_core::read_embedded_asar_hash_bytes(&fs::read(launcher).unwrap(), "ion-dist.asar")
            .unwrap(),
        hash
    );
    assert_eq!(
        asar_core::open_header(&target.primary_asar)
            .unwrap()
            .read_entry_utf8("dist/main.js")
            .unwrap(),
        "start();portal()"
    );
    assert!(apply("stale").is_err());
    drop(lock);
    fs::remove_dir_all(base).unwrap();
}
