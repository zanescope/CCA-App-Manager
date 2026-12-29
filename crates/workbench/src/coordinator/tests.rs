use std::fs;

use asar_core::fixture::{build_synthetic_electron_exe, snapshot_dir_sha256, AsarFixtureBuilder};
use electron_state::{CodeSignatureStatus, TxState};

use super::*;

struct StaticProbe(Vec<String>);
impl ProcessProbe for StaticProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.clone())
    }
}

struct StaticSig(CodeSignatureStatus);

#[test]
fn scan_consults_the_legacy_store_only_when_sidecar_verification_needs_it() {
    use std::cell::Cell;
    struct CountStore(Cell<usize>);
    impl SignatureVerifier for CountStore {
        fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
            panic!("restore availability never classifies an upstream upgrade as restorable");
        }
        fn discover_store_package_roots(&self, _: &str) -> Vec<PathBuf> {
            self.0.set(self.0.get() + 1);
            vec![]
        }
    }
    let root = std::env::temp_dir().join(format!(
        "cca-scan-store-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    let mut target = build_app_fixture(&root.join("portable"));
    target.app = "codex".into();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("shared")),
        PathGuard::empty(),
        AuditStore::open(root.join("audit.jsonl")),
        "test",
    )
    .with_codex_config_path(root.join("codex/config.toml"));
    coordinator.path_guard.allow_root(&root).unwrap();
    coordinator
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    coordinator
        .execute_guarded_versioned_backup(
            "codex",
            &target.primary_asar,
            &StaticSig(CodeSignatureStatus::UnsignedOrUnverified),
            &StaticProbe(vec![]),
        )
        .unwrap();
    fs::write(target.install_root.join("AppxBlockMap.xml"), "<BlockMap/>").unwrap();
    let verifier = CountStore(Cell::new(0));
    assert!(coordinator
        .has_compatible_backup(&target, &verifier)
        .unwrap());
    assert_eq!(verifier.0.get(), 0);
    let sidecar = asar_core::unpacked_sidecar_dir(&target.primary_asar).join("native/mod.node");
    fs::write(sidecar, b"changed").unwrap();
    assert!(!coordinator
        .has_compatible_backup(&target, &verifier)
        .unwrap());
    assert_eq!(verifier.0.get(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scan_cache_invalidates_same_size_and_timestamp_rewrites_before_restore() {
    let base = std::env::temp_dir().join(format!(
        "cca-scan-cache-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    let target = build_app_fixture(&base.join("claude"));
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        "test",
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    let signer = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);
    coord
        .execute_guarded_versioned_backup("claude", &target.primary_asar, &signer, &stopped)
        .unwrap();
    let (_, state) = coord
        .shared_state
        .install_dir_for(&target.install_root)
        .unwrap();
    let backups = coord.shared_state.backups_dir_for(&state);
    let manifest = load_active_backup(&backups).unwrap().unwrap();
    let old = electron_state::baseline::backup_stored_file_path(
        &backups,
        &manifest.backup_id,
        "primary_asar.bak",
    );
    let original = fs::read(&old).unwrap();
    let modified = fs::metadata(&old).unwrap().modified().unwrap();
    let set_time = |at| {
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(at))
            .unwrap()
    };
    assert!(coord.has_compatible_backup(&target, &signer).unwrap());

    let mut damaged = original.clone();
    damaged[0] ^= 1;
    fs::write(&old, &damaged).unwrap();
    set_time(modified + std::time::Duration::from_secs(30));
    assert!(coord.has_compatible_backup(&target, &signer).is_err());
    fs::write(&old, &original).unwrap();
    set_time(modified);
    assert!(coord.has_compatible_backup(&target, &signer).unwrap());

    fs::write(&old, damaged).unwrap();
    set_time(modified);
    // Same size and last-write time still invalidate via the filesystem change stamp.
    assert!(coord.has_compatible_backup(&target, &signer).is_err());
    assert!(coord
        .execute_guarded_restore(&target, &[], "restore-after-scan", &signer, &stopped)
        .is_err());
    assert_eq!(fs::read(&target.primary_asar).unwrap(), original);
    assert!(coord.has_compatible_backup(&target, &signer).is_err());
    fs::remove_dir_all(base).unwrap();
}
impl SignatureVerifier for StaticSig {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        self.0.clone()
    }
}

fn build_app_fixture(root: &Path) -> InstallTargetFiles {
    let asar_path = root.join("resources").join("app.asar");
    let exe_path = root.join("Claude.exe");
    let mut b = AsarFixtureBuilder::new();
    b.with_package_version("claude", "1.0.10")
        .add_text("dist/main.js", "const label = 'New Conversation';")
        .add_unpacked_file("native/mod.node", vec![1, 2, 3]);
    let hdr = b.write_to_disk(&asar_path).unwrap();
    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[("app.asar", &hdr)]),
    )
    .unwrap();

    InstallTargetFiles {
        app: "claude".into(),
        install_root: root.to_path_buf(),
        primary_asar: asar_path,
        secondary_asar: None,
        exe_path: Some(exe_path),
        explicit_app_version: None,
    }
}

#[test]
fn coordinator_enforces_path_guard_process_guard_and_guarded_recovery_end_to_end() {
    let base = std::env::temp_dir().join("cca_m1_coordinator_e2e_test");
    let _ = fs::remove_dir_all(&base);
    let app_root = base.join("claude_app");
    let target = build_app_fixture(&app_root);
    let orig_snap = snapshot_dir_sha256(&app_root, false).unwrap();

    let shared = SharedStateRoot::with_base_dir(base.join("shared_state"));
    let audit_path = base.join("audit").join("audit.jsonl");
    let coord = OperationCoordinator::new(
        shared.clone(),
        PathGuard::empty(),
        AuditStore::open(audit_path.clone()),
        crate::default_flavor_id(),
    );
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);
    let running = StaticProbe(vec!["Claude.exe".into(), "cowork-svc.exe".into()]);

    let mut spec = AsarPatchSpec::new();
    spec.replace(
        "dist/main.js",
        "const label = '新建对话';".as_bytes().to_vec(),
    );

    // 1. Unauthorized path MUST be rejected before locking or touching disk!
    let err_unauth = coord
        .execute_guarded_archives(
            &target,
            &spec,
            None,
            &[],
            "tx-unauth",
            "nope",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert_eq!(err_unauth.code, crate::ErrorCode::UnsafePath);
    assert!(err_unauth.message.contains("白名单"));

    // Authorize app_root.
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();

    struct FailedProbe;
    impl ProcessProbe for FailedProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Err("进程枚举失败".into())
        }
    }
    let probe_error = coord
        .execute_guarded_versioned_backup("claude", &target.primary_asar, &sig, &FailedProbe)
        .unwrap_err();
    assert_eq!(probe_error.code, crate::ErrorCode::Unknown);
    assert!(probe_error.message.contains("进程枚举失败"));
    assert!(!coord.has_compatible_backup(&target, &sig).unwrap());
    assert!(coord
        .execute_guarded_versioned_backup("codex", &target.primary_asar, &sig, &stopped)
        .is_err());

    // 2. Running target process MUST block mutation!
    let err_proc = coord
        .execute_guarded_archives(&target, &spec, None, &[], "tx-proc", "nope", &sig, &running)
        .unwrap_err();
    assert_eq!(err_proc.code, crate::ErrorCode::ProcessRunning);
    assert!(err_proc.message.contains("Claude.exe"));
    assert!(err_proc.message.contains("cowork-svc.exe"));
    assert_eq!(orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 3. Simulate crash mid-COMMITTING while client stopped.
    let crash_err = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || {
        coord.execute_guarded_archives(
            &target,
            &spec,
            None,
            &[],
            "tx-crash-1",
            "crash mid commit",
            &sig,
            &stopped,
        )
    })
    .unwrap_err();
    assert!(crash_err.message.contains("MidCommittingAfter(1)"));

    // 4. Phase A read-only discovery sees COMMITTING without mutating anything!
    // A damaged or missing ASAR can leave only the independently detected install root on restart.
    coord
        .path_guard
        .set_scan(
            vec![crate::path_guard::DetectedRoot {
                app: "claude".into(),
                path: app_root.clone(),
                read_only: false,
            }],
            vec![],
        )
        .unwrap();
    let pending = coord.discover_pending(&app_root).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, TxState::Committing);

    // 5. Guarded recovery MUST STILL REFUSE while client is running!
    assert!(coord
        .recover_pending("codex", &app_root, "tx-crash-1", &stopped)
        .is_err());
    let rec_blocked = coord
        .recover_pending("claude", &app_root, "tx-crash-1", &running)
        .unwrap_err();
    assert!(rec_blocked.message.contains("Claude.exe"));

    // 6. Client exits -> guarded recovery rolls back cleanly & persists 1 audit record!
    let rec_ok = coord
        .recover_pending("claude", &app_root, "tx-crash-1", &stopped)
        .unwrap();
    assert_eq!(rec_ok.final_state, TxState::RolledBack);
    assert_eq!(orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());
    assert!(coord.discover_pending(&app_root).unwrap().is_empty());

    // Verify persisted audit log on disk has the rollback record with tx_id.
    let reopened_audit = AuditStore::open(audit_path.clone());
    assert!(reopened_audit
        .list()
        .unwrap()
        .iter()
        .any(|r| r.tx_id.as_deref() == Some("tx-crash-1")));

    // 7. Cross-flavor visibility & blocked-state manual resolution flow:
    // Simulate Preparing crash from flavor crate::default_flavor_id(), external tampering, then flavor "custom-edition"
    // discovers it, blocks new mutations (including legacy single-file backup!), and resolves manually.
    let _ = tx_engine::fault_injection::with(CrashPoint::AfterPreparing, || {
        coord.execute_guarded_archives(
            &target,
            &spec,
            None,
            &[],
            "tx-cross-blk",
            "prep crash",
            &sig,
            &stopped,
        )
    });
    fs::write(&target.primary_asar, b"EXTERNAL_TAMPER").unwrap();

    let coord_custom = OperationCoordinator::new(
        shared,
        PathGuard::empty(),
        AuditStore::open(audit_path),
        "custom-edition",
    );
    coord_custom
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();

    let blk_err = coord_custom
        .recover_pending("claude", &app_root, "tx-cross-blk", &stopped)
        .unwrap_err();
    assert!(blk_err.message.contains("受阻态"));

    // Even UI backup MUST be blocked while RECOVERY_BLOCKED_EXTERNAL_CHANGE exists!
    let backup_blk = coord_custom
        .execute_guarded_versioned_backup("claude", &target.primary_asar, &sig, &stopped)
        .unwrap_err();
    assert!(backup_blk.message.contains("tx-cross-blk"));

    // Explicit manual resolution transitions journal -> ResolvedManually and unblocks!
    let resolved = coord_custom
        .resolve_blocked_manually(&app_root, "tx-cross-blk", "user reinstalled clean binary")
        .unwrap();
    assert_eq!(resolved.state, TxState::ResolvedManually);
    assert!(resolved.audit_committed && resolved.temp_cleaned);
    assert!(coord_custom.discover_pending(&app_root).unwrap().is_empty());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn backup_uses_the_detected_root_for_nested_installs() {
    let base = std::env::temp_dir().join(format!("cca-nested-roots-{}", std::process::id()));
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    for prefix in ["app", "Contents"] {
        let root = base.join(prefix).join("Client");
        let mut target = build_app_fixture(&root.join(prefix));
        target.install_root = root.clone();
        coord
            .path_guard
            .set_detected_installations(vec![target.clone()])
            .unwrap();
        let lock = coord
            .shared_state
            .try_acquire_lock(&root, "other", "operation-1", "localize")
            .unwrap();
        assert!(coord
            .execute_guarded_versioned_backup(
                "claude",
                &target.primary_asar,
                &StaticSig(CodeSignatureStatus::UnsignedOrUnverified),
                &StaticProbe(vec![])
            )
            .is_err());
        let resolved = coord
            .resolve_install_target_from_asar("claude", &target.primary_asar)
            .unwrap();
        assert_eq!(resolved.install_root, root.canonicalize().unwrap());
        drop(lock);
        let identity = crate::path_guard::DetectedRoot {
            app: target.app.clone(),
            path: root.clone(),
            read_only: true,
        };
        coord
            .path_guard
            .set_scan(vec![identity.clone()], vec![target.clone()])
            .unwrap();
        assert!(coord
            .execute_guarded_versioned_backup(
                "claude",
                &target.primary_asar,
                &StaticSig(CodeSignatureStatus::UnsignedOrUnverified),
                &StaticProbe(vec![])
            )
            .unwrap_err()
            .message
            .contains("仅供读取"));
        assert!(coord
            .path_guard
            .validate_allowed(&target.primary_asar)
            .is_ok());
    }
    fs::remove_dir_all(&base).unwrap();
}

fn build_versioned_claude_fixture(
    root: &Path,
    version: &str,
    js_body: &str,
    unpacked_bytes: &[u8],
) -> InstallTargetFiles {
    let asar_path = root.join("resources").join("app.asar");
    let exe_path = root.join("Claude.exe");
    let mut b = AsarFixtureBuilder::new();
    b.with_package_version("claude", version)
        .add_text("dist/main.js", js_body)
        .add_unpacked_file("native/mod.node", unpacked_bytes.to_vec());
    let hdr = b.write_to_disk(&asar_path).unwrap();
    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[("app.asar", &hdr)]),
    )
    .unwrap();

    InstallTargetFiles {
        app: "claude".into(),
        install_root: root.to_path_buf(),
        primary_asar: asar_path,
        secondary_asar: None,
        exe_path: Some(exe_path),
        explicit_app_version: None,
    }
}

/// P1-2 High-Distinguishing Regression Test:
/// Exercises the exact Tauri UI backup & restore coordinator entry points
/// (`execute_guarded_versioned_backup` / `execute_guarded_versioned_restore_by_asar_path`)
/// across:
/// 1. Valid v1.0.0 backup -> localize -> restore (restores BOTH `app.asar` and `Claude.exe` atomically)
/// 2. In-place upgrade to v2.0.0 WITH residual legacy `app.asar.cca.bak` -> restore MUST REFUSE
///    and leave v2.0.0 files 100% byte-identical!
/// 3. Fresh install having ONLY a legacy `app.asar.cca.bak` (no versioned `BackupSet`) ->
///    `has_active_versioned_backup` is false AND restore MUST REFUSE without touching disk!
#[test]
fn tauri_restore_entry_refuses_stale_backup_and_legacy_cca_bak_after_app_upgrade() {
    let base = std::env::temp_dir().join("cca_p1_tauri_versioned_restore_upgrade_test");
    let _ = fs::remove_dir_all(&base);
    let shared = SharedStateRoot::with_base_dir(base.join("shared_state"));
    let audit_path = base.join("audit").join("audit.jsonl");
    let coord = OperationCoordinator::new(
        shared,
        PathGuard::empty(),
        AuditStore::open(audit_path.clone()),
        crate::default_flavor_id(),
    );
    let stopped = StaticProbe(vec![]);
    let sig_unverified = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let sig_official = StaticSig(CodeSignatureStatus::VerifiedOfficial {
        publisher: "Official Vendor".into(),
    });

    // --- Scenario A: v1.0.0 backup -> localize -> restore works cleanly, then v2.0.0 upgrade blocks restore! ---
    let app_root = base.join("claude_upgraded");
    let target_v1 =
        build_versioned_claude_fixture(&app_root, "1.0.0", "const s = 'v1-en';", &[1, 1, 1]);
    let v1_orig_snap = snapshot_dir_sha256(&app_root, false).unwrap();
    let v1_asar_bytes = fs::read(&target_v1.primary_asar).unwrap();
    coord
        .path_guard
        .set_detected_installations(vec![target_v1.clone()])
        .unwrap();

    assert!(!coord
        .has_compatible_backup(&target_v1, &sig_unverified)
        .unwrap());

    // 1. UI "备份原版" creates a version-bound BackupSet (binding BOTH app.asar + Claude.exe + unpacked digest).
    let bak_rec = coord
        .execute_guarded_versioned_backup(
            "claude",
            &target_v1.primary_asar,
            &sig_unverified,
            &stopped,
        )
        .unwrap();
    assert_eq!(bak_rec.action, "backup");
    assert!(coord
        .has_compatible_backup(&target_v1, &sig_unverified)
        .unwrap());

    // 2. Localize v1.0.0 -> mutates BOTH app.asar and Claude.exe.
    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", "const s = 'v1-zh';".as_bytes().to_vec());
    coord
        .execute_guarded_archives(
            &target_v1,
            &spec,
            None,
            &[],
            "tx-v1-loc",
            "localize v1",
            &sig_unverified,
            &stopped,
        )
        .unwrap();
    assert_ne!(v1_orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 3. UI "一键还原" on matching v1.0.0 restores BOTH app.asar AND Claude.exe via WAL!
    let rst_rec = coord
        .execute_guarded_versioned_restore_by_asar_path(
            "claude",
            &target_v1.primary_asar,
            &sig_unverified,
            &stopped,
        )
        .unwrap();
    assert_eq!(rst_rec.action, "restore");
    assert_eq!(v1_orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // Verify per-file audit log contains BOTH app.asar AND Claude.exe for the restore transaction!
    let persisted = AuditStore::open(audit_path).list().unwrap();
    let rst_tx = rst_rec.tx_id.as_deref().unwrap();
    let rst_records: Vec<_> = persisted
        .iter()
        .filter(|r| r.tx_id.as_deref() == Some(rst_tx))
        .collect();
    assert_eq!(rst_records.len(), 1);
    let files = &rst_records[0].files;
    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|r| r.target_path.ends_with("app.asar")));
    assert!(files.iter().any(|r| r.target_path.ends_with("Claude.exe")));

    // 4. Now simulate official in-place upgrade to v2.0.0 AND plant a legacy stale `app.asar.cca.bak`!
    let legacy_bak_path = electron_state::default_backup_path(&target_v1.primary_asar);
    fs::write(&legacy_bak_path, &v1_asar_bytes).unwrap();
    let target_v2 =
        build_versioned_claude_fixture(&app_root, "2.0.0", "const s = 'v2-en';", &[2, 2, 2]);
    assert!(!coord
        .has_compatible_backup(&target_v2, &sig_unverified)
        .unwrap());
    let v2_snap_before = snapshot_dir_sha256(&app_root, false).unwrap();

    // Calling the exact Tauri restore entry MUST FAIL both under unverified AND official signature!
    let err_unverified = coord
        .execute_guarded_versioned_restore_by_asar_path(
            "claude",
            &target_v2.primary_asar,
            &sig_unverified,
            &stopped,
        )
        .unwrap_err();
    assert!(err_unverified.message.contains("不兼容"));
    assert_eq!(
        v2_snap_before,
        snapshot_dir_sha256(&app_root, false).unwrap()
    );

    let err_official = coord
        .execute_guarded_versioned_restore_by_asar_path(
            "claude",
            &target_v2.primary_asar,
            &sig_official,
            &stopped,
        )
        .unwrap_err();
    assert!(err_official.message.contains("不兼容"));
    assert_eq!(
        v2_snap_before,
        snapshot_dir_sha256(&app_root, false).unwrap()
    );

    for _ in 0..2 {
        let err = coord
            .execute_guarded_archives(
                &target_v2,
                &spec,
                None,
                &[],
                "retry-version-block",
                "fixture",
                &sig_unverified,
                &stopped,
            )
            .unwrap_err();
        assert!(err.message.contains("UnverifiedVersionChange"));
    }
    assert!(coord
        .execute_guarded_versioned_backup(
            "claude",
            &target_v2.primary_asar,
            &sig_unverified,
            &stopped
        )
        .unwrap_err()
        .message
        .contains("UnverifiedVersionChange"));
    let audit = coord.audit_store.list().unwrap();
    for action in ["backup-refused", "restore-refused"] {
        assert!(audit
            .iter()
            .any(|r| r.action == action && r.note.contains("UnverifiedVersionChange")));
    }
    let refusals: Vec<_> = audit
        .iter()
        .filter(|r| r.tx_id.as_deref() == Some("retry-version-block"))
        .collect();
    assert_eq!(refusals.len(), 1);
    assert_eq!(refusals[0].action, "localize-refused");
    assert_eq!(
        refusals[0].root_id.as_deref(),
        Some(
            tx_engine::canonical_install_root_id(&app_root)
                .unwrap()
                .1
                .as_str()
        )
    );
    assert!(refusals[0].files.is_empty());
    assert!(coord.discover_pending(&app_root).unwrap().is_empty());
    let (_, state_dir) = coord.shared_state.install_dir_for(&app_root).unwrap();
    assert!(!coord
        .shared_state
        .tx_dir_for(&state_dir)
        .join("retry-version-block")
        .exists());
    assert_eq!(
        v2_snap_before,
        snapshot_dir_sha256(&app_root, false).unwrap()
    );

    // --- Scenario B: App with ONLY legacy `app.asar.cca.bak` and NO BackupSet ---
    let legacy_only_root = base.join("claude_legacy_only");
    let target_legacy = build_versioned_claude_fixture(
        &legacy_only_root,
        "2.1.0",
        "const s = 'v2.1-en';",
        &[3, 3, 3],
    );
    coord
        .path_guard
        .set_detected_installations(vec![target_legacy.clone()])
        .unwrap();
    // Plant stale v1 `.cca.bak` next to v2.1.0 `app.asar`!
    fs::write(
        electron_state::default_backup_path(&target_legacy.primary_asar),
        &v1_asar_bytes,
    )
    .unwrap();
    let legacy_snap_before = snapshot_dir_sha256(&legacy_only_root, false).unwrap();

    assert!(!coord
        .has_compatible_backup(&target_legacy, &sig_unverified)
        .unwrap());
    let err_legacy = coord
        .execute_guarded_versioned_restore_by_asar_path(
            "claude",
            &target_legacy.primary_asar,
            &sig_unverified,
            &stopped,
        )
        .unwrap_err();
    assert!(err_legacy.message.contains("backup") || err_legacy.message.contains("missing"));
    assert_eq!(
        legacy_snap_before,
        snapshot_dir_sha256(&legacy_only_root, false).unwrap()
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn store_close_never_authorizes_the_parallel_portable_copy() {
    struct Scoped(PathBuf);
    impl ProcessProbe for Scoped {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec![])
        }
        fn close_matching_processes(
            &self,
            _: &str,
            roots: &[PathBuf],
            _: &[PathBuf],
        ) -> Result<crate::process_guard::CloseAppProcessesReport, WorkbenchError> {
            assert_eq!(roots, std::slice::from_ref(&self.0));
            Err(WorkbenchError::unknown("recorded"))
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let store = dir.join("store");
    let portable = dir.join("portable");
    let guard = PathGuard::empty();
    if let Some(default) = adapter_codex::default_codex_portable_dir() {
        guard.allow_root(&default).unwrap();
    }
    guard
        .set_scan(
            vec![
                crate::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: store.clone(),
                    read_only: true,
                },
                crate::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: portable,
                    read_only: false,
                },
            ],
            vec![],
        )
        .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(dir.join("shared")),
        guard,
        AuditStore::open(dir.join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    let probe = Scoped(store.clone());
    assert_eq!(
        coord
            .close_app_processes("codex", Some(&store), &probe)
            .unwrap_err()
            .code,
        ErrorCode::Unknown
    );
    assert_eq!(
        coord
            .close_app_processes("codex", None, &probe)
            .unwrap_err()
            .code,
        ErrorCode::PreconditionFailed
    );
}

#[test]
fn close_app_processes_enforces_path_guard_scopes_target_and_writes_audit() {
    use crate::process_guard::CloseAppProcessesReport;
    use std::sync::Mutex;

    type CloseCall = (String, Vec<PathBuf>, Vec<PathBuf>);

    struct RecordingCloseProbe {
        calls: Mutex<Vec<CloseCall>>,
        closed: Vec<String>,
        used_force: bool,
    }
    impl ProcessProbe for RecordingCloseProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec![])
        }
        fn close_matching_processes(
            &self,
            app: &str,
            install_roots: &[PathBuf],
            target_exe_paths: &[PathBuf],
        ) -> Result<CloseAppProcessesReport, WorkbenchError> {
            self.calls.lock().unwrap().push((
                app.to_string(),
                install_roots.to_vec(),
                target_exe_paths.to_vec(),
            ));
            Ok(CloseAppProcessesReport {
                app: app.to_string(),
                closed_processes: self.closed.clone(),
                remaining_processes: vec![],
                already_stopped: self.closed.is_empty(),
                used_force: self.used_force,
                guidance: if self.closed.is_empty() {
                    "目标应用当前未在运行。".into()
                } else {
                    format!("已关闭目标应用进程（{}）。", self.closed.join("、"))
                },
            })
        }
    }

    let base = std::env::temp_dir().join(format!(
        "cca-close-app-processes-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    let ag_root = base.join("antigravity");
    let claude_root = base.join("claude");
    fs::create_dir_all(ag_root.join("resources")).unwrap();
    fs::create_dir_all(claude_root.join("resources")).unwrap();
    fs::write(ag_root.join("resources/app.asar"), b"ag").unwrap();
    fs::write(claude_root.join("resources/app.asar"), b"cl").unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    let ag_target = InstallTargetFiles {
        app: "antigravity".into(),
        install_root: ag_root.clone(),
        primary_asar: ag_root.join("resources/app.asar"),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    coord
        .path_guard
        .set_detected_installations(vec![ag_target])
        .unwrap();

    let probe = RecordingCloseProbe {
        calls: Mutex::new(vec![]),
        closed: vec!["Antigravity.exe".into()],
        used_force: true,
    };

    // Unsupported app rejected before touching probe.
    let bad_app = coord
        .close_app_processes("notepad", None, &probe)
        .unwrap_err();
    assert_eq!(bad_app.code, ErrorCode::PreconditionFailed);

    // Unscanned root rejected by PathGuard.
    let unauth = coord
        .close_app_processes("antigravity", Some(&claude_root), &probe)
        .unwrap_err();
    assert_eq!(unauth.code, ErrorCode::UnsafePath);

    // App mismatch against scanned root rejected.
    let mismatch = coord
        .close_app_processes("claude", Some(&ag_root), &probe)
        .unwrap_err();
    assert_eq!(mismatch.code, ErrorCode::PreconditionFailed);
    assert!(probe.calls.lock().unwrap().is_empty());

    let observed_phases = std::sync::Arc::new(Mutex::new(Vec::new()));
    let observed_ref = std::sync::Arc::clone(&observed_phases);
    coord.operation_tracker.set_phase_observer(Some(
        move |snap: &ActiveOperationSnapshot, policy: &QuitPolicy| {
            observed_ref.lock().unwrap().push((
                snap.operation_kind.clone(),
                snap.phase,
                policy.clone(),
            ));
        },
    ));

    // Valid authorized root succeeds, passes normalized root, tracks Applying phase, and appends audit record.
    let report = coord
        .close_app_processes("antigravity", Some(&ag_root), &probe)
        .unwrap();
    assert!(!report.already_stopped);
    assert!(report.used_force);
    assert_eq!(report.closed_processes, vec!["Antigravity.exe"]);

    let phases = observed_phases.lock().unwrap();
    assert!(phases.iter().any(|(kind, phase, policy)| {
        kind.as_deref() == Some("close-app-processes:antigravity")
            && *phase == OperationPhase::Applying
            && !matches!(policy, QuitPolicy::Block { .. })
    }));
    assert_eq!(coord.operation_snapshot().phase, OperationPhase::Idle);

    let recorded = probe.calls.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, "antigravity");
    assert_eq!(recorded[0].1, vec![ag_root.canonicalize().unwrap()]);

    let audits = coord.audit_store.list().unwrap();
    assert!(audits
        .iter()
        .any(|r| r.app == "antigravity" && r.action == "close-app-processes"));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn disk_contracts_preserve_flavor_bytes_raw_actions_and_generation_one_recovery() {
    let flavor: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/disk-v1/flavor.json"
    ))
    .unwrap();
    let id = flavor["flavorId"].as_str().unwrap();
    let hash = crate::flavor_state_id(id);
    assert_eq!(hash, flavor["sha256"]);
    assert_ne!(hash, crate::flavor_state_id(&id.to_ascii_lowercase()));
    let journal: TxJournal = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/disk-v1/tx-journal.json"
    ))
    .unwrap();
    let audit: AuditRecord = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/disk-v1/audit.json"
    ))
    .unwrap();
    assert_eq!(journal.root_id, hash);
    assert_eq!(journal.flavor_id, id);
    assert_eq!(journal.state, TxState::Committing);
    assert_eq!(audit.action, journal.action);
    assert_eq!(
        serde_json::to_value(audit).unwrap()["action"],
        "claude-claude-portal-install"
    );
    assert_eq!(
        serde_json::to_value(journal).unwrap()["action"],
        "claude-claude-portal-install"
    );
    let legacy: super::portable::PortableStagingRecord = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/disk-v1/portable-staging.json"
    ))
    .unwrap();
    legacy.validate_for_recovery().unwrap();
    assert!(!legacy.registered && !legacy.audit_committed);
    let backup: BackupSetManifest = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/disk-v1/backup.json"
    ))
    .unwrap();
    assert_eq!(backup.schema_version, 1);
    assert_eq!(
        backup.files[0].original_sha256,
        tx_engine::sha256_hex(b"stock fixture")
    );
    assert_eq!(serde_json::to_value(backup).unwrap()["schemaVersion"], 1);
}

#[test]
fn historical_sidebar_marker_readers_preserve_all_three_generations() {
    use adapter_codex::account_portal::installed_sidebar_info;
    use asar_core::fixture::AsarFixtureBuilder;
    let dir = tempfile::tempdir().unwrap();
    let webview = "5609ffc31be92c3fea3193bec625386595bdb74b84c48916c096d6ebe191c578";
    for (schema, marker, version, renderer) in [
        (
            1,
            include_str!("../../../../tests/fixtures/disk-v1/marker1.json"),
            "26.1120.6357.0",
            None,
        ),
        (
            2,
            include_str!("../../../../tests/fixtures/disk-v1/marker2.json"),
            "26.1123.13983.0",
            Some(webview),
        ),
        (
            3,
            include_str!("../../../../tests/fixtures/disk-v1/marker3.json"),
            "26.1218.42203",
            None,
        ),
    ] {
        let path = dir.path().join(format!("stock-{schema}.asar"));
        AsarFixtureBuilder::new()
            .add_text(".vite/build/cca-account-portal.cjs", "module.exports = {};")
            .add_text(".vite/build/cca-account-portal-install-v1.json", marker)
            .add_text(
                ".vite/build/main-3.js",
                "require('./cca-account-portal.cjs');",
            )
            .write_to_disk(&path)
            .unwrap();
        let info = installed_sidebar_info(&path, renderer).unwrap().unwrap();
        assert_eq!(info.schema_version, schema);
        assert_eq!(info.requires_stock_restore, matches!(schema, 1 | 2));
        assert_eq!(info.version, version);
        assert!(info.main_chunk.is_some());
        if schema == 2 {
            assert!(installed_sidebar_info(&path, None).is_err());
        }
    }
}

#[test]
fn sidebar_marker_reader_validates_v1_contract() {
    use adapter_codex::account_portal::installed_sidebar_info;
    use asar_core::fixture::AsarFixtureBuilder;
    let dir = tempfile::tempdir().unwrap();
    let marker = include_str!("../../../../tests/fixtures/disk-v1/marker.json");
    let path = dir.path().join("stock-1.asar");
    AsarFixtureBuilder::new()
        .add_text(".vite/build/cca-account-portal.cjs", "module.exports = {};")
        .add_text(".vite/build/cca-account-portal-install-v1.json", marker)
        .add_text(
            ".vite/build/main-3.js",
            "require('./cca-account-portal.cjs');",
        )
        .write_to_disk(&path)
        .unwrap();
    let info = installed_sidebar_info(&path, None).unwrap().unwrap();
    assert_eq!(info.schema_version, 1);
    assert!(!info.requires_stock_restore);
    assert_eq!(info.version, "26.1218.42203");
    assert_eq!(info.main_chunk.as_deref(), Some(".vite/build/main-3.js"));
}

#[test]
fn clearing_audit_must_check_unscanned_installations_and_connection_homes() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let state = SharedStateRoot::with_base_dir(base.join("state"));
    let (_, unscanned) = state.install_dir_for(&base.join("other")).unwrap();
    let coord = OperationCoordinator::new(
        state,
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    let row: AuditRecord = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/disk-v1/audit.json"
    ))
    .unwrap();
    coord.audit_store.try_push(row).unwrap();
    for marker in [
        "portable-staging.json",
        "dir-publish.json",
        "uninstall-tx.json",
        "connection-codex/pending.json",
        "connection-claude-desktop/pending.json",
        "native-intent.json",
        "backup-gc.json",
        "backup-preparing/pending.json",
        "signing-backup-plan.json",
    ] {
        let path = unscanned.join(marker);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"{}").unwrap();
        assert_eq!(
            coord.clear_settled_audit().unwrap_err().code,
            ErrorCode::PreconditionFailed
        );
        assert_eq!(coord.audit_store.list().unwrap().len(), 1);
        fs::remove_file(path).unwrap();
    }
    assert_eq!(coord.clear_settled_audit().unwrap(), 1);
}

#[test]
fn audit_clear_cannot_overlap_an_unrelated_admitted_operation() {
    let tracker = OperationStateTracker::new();
    let clear = tracker
        .try_enter("audit-clear", "a", OperationPhase::Finishing)
        .unwrap();
    assert!(tracker
        .try_enter("uninstall", "b", OperationPhase::Committing)
        .is_err());
    drop(clear);
    let write = tracker
        .try_enter("uninstall", "c", OperationPhase::Committing)
        .unwrap();
    assert!(tracker
        .try_enter("audit-clear", "d", OperationPhase::Finishing)
        .is_err());
    drop(write);
}
