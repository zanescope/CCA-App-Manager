use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

const FRAMEWORK: &str =
    "Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework";
const SEAL: &str = "Contents/_CodeSignature/CodeResources";

#[test]
fn framework_discovery_checks_non_a_and_refuses_multiple_versions() {
    let sample = Bundle::new();
    let root = &sample.target.install_root;
    let versions = root.join("Contents/Frameworks/Electron Framework.framework/Versions");
    let renamed = versions.join("B");
    fs::rename(versions.join("A"), &renamed).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("B", versions.join("Current")).unwrap();
    let discover = |mode| crate::baseline::discover_macos_bundle_sync_targets(&sample.target, mode);
    assert_eq!(
        discover(MacosBundleSyncMode::PlistAndFramework)
            .unwrap()
            .unwrap()
            .electron_framework
            .unwrap(),
        renamed.join("Electron Framework")
    );
    assert!(discover(MacosBundleSyncMode::PlistOnly).is_err());
    fs::create_dir(versions.join("A")).unwrap();
    assert!(discover(MacosBundleSyncMode::PlistAndFramework).is_err());
    fs::remove_dir(versions.join("A")).unwrap();
    fs::remove_file(renamed.join("Electron Framework")).unwrap();
    assert!(discover(MacosBundleSyncMode::PlistAndFramework).is_err());
    assert!(discover(MacosBundleSyncMode::PlistOnly).is_err());
    fs::remove_dir_all(&sample.base).unwrap();
}

#[test]
fn every_macos_architecture_requires_signing_for_executable_bundles() {
    let sample = Bundle::new();
    fs::create_dir(sample.target.install_root.join("Contents/MacOS")).unwrap();
    assert_eq!(
        PlatformBundleSigner
            .applies_to(&sample.target.install_root)
            .unwrap(),
        cfg!(target_os = "macos")
    );
    assert_eq!(
        macos_bundle_write_restriction(&sample.target).is_some(),
        cfg!(target_os = "macos")
    );
    fs::remove_dir_all(&sample.base).unwrap();
}

struct Bundle {
    base: PathBuf,
    target: InstallTargetFiles,
    shared: SharedStateRoot,
    audit: TestAuditSink,
    sig: MockSigVerifier,
}
impl Bundle {
    fn new() -> Self {
        let base = std::env::temp_dir().join(tx_engine::next_tx_id("cca-sign-test"));
        let root = base.join("Test.app");
        let primary = root.join("Contents/Resources/app.asar");
        let h = AsarFixtureBuilder::new()
            .with_package_version("demo", "1.0")
            .add_text("app.js", "original")
            .write_to_disk(&primary)
            .unwrap();
        let plist = asar_core::fixture::build_binary_info_plist(
            "example.demo",
            &[("Resources/app.asar", &h)],
        );
        fs::write(root.join("Contents/Info.plist"), &plist).unwrap();
        let digest = asar_core::compute_macos_integrity_dictionary_digest(
            &asar_core::plist_integrity_entries(&plist).unwrap().unwrap(),
        );
        let mut fw = asar_core::ELECTRON_37_MACOS_SENTINEL.as_bytes().to_vec();
        fw.extend_from_slice(&[1, 1]);
        fw.extend_from_slice(&digest);
        fs::create_dir_all(root.join(FRAMEWORK).parent().unwrap()).unwrap();
        fs::write(root.join(FRAMEWORK), fw).unwrap();
        fs::create_dir_all(root.join(SEAL).parent().unwrap()).unwrap();
        fs::write(root.join(SEAL), b"upstream seal").unwrap();
        Self::open(base)
    }
    fn open(base: PathBuf) -> Self {
        let root = base.join("Test.app");
        let primary = root.join("Contents/Resources/app.asar");
        let shared = SharedStateRoot::with_base_dir(base.join("shared"));
        Self {
            base,
            target: InstallTargetFiles {
                app: "demo".into(),
                install_root: root,
                primary_asar: primary,
                secondary_asar: None,
                exe_path: None,
                explicit_app_version: None,
            },
            shared,
            audit: TestAuditSink::default(),
            sig: MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified),
        }
    }
    fn lock(&self, id: &str) -> TargetLockGuard {
        self.shared
            .try_acquire_lock(&self.target.install_root, "community", id, "test")
            .unwrap()
    }
    fn patch(
        &self,
        lock: &TargetLockGuard,
        id: &str,
        signer: &dyn PreCommitBundleSigner,
        gate: &mut dyn FnMut() -> tx_engine::Result<()>,
    ) -> Result<VersionedPatchResult> {
        let mut spec = AsarPatchSpec::new();
        spec.replace("app.js", b"localized".to_vec());
        execute_versioned_asar_patch_with_precommit(
            lock,
            &self.target,
            &spec,
            None,
            &[],
            None,
            MacosBundleSyncMode::PlistAndFramework,
            id,
            "community",
            "fixture",
            &self.sig,
            &self.audit,
            signer,
            gate,
        )
    }
    fn snapshot(&self) -> BTreeMap<String, String> {
        snapshot_dir_sha256(&self.target.install_root, false).unwrap()
    }
}
impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

struct FixtureSigner {
    fail: bool,
    called: AtomicBool,
}
impl FixtureSigner {
    fn new(fail: bool) -> Self {
        Self {
            fail,
            called: AtomicBool::new(false),
        }
    }
}
impl PreCommitBundleSigner for FixtureSigner {
    fn sign_and_verify(&self, staged: &Path, _: MacosBundleSyncMode) -> Result<()> {
        self.called.store(true, Ordering::SeqCst);
        let plist = fs::read(staged.join("Contents/Info.plist"))?;
        let entries = asar_core::plist_integrity_entries(&plist)?.unwrap();
        let header =
            asar_core::open_header(&staged.join("Contents/Resources/app.asar"))?.header_sha256();
        assert_eq!(entries["Resources/app.asar"].1, header);
        let digest = asar_core::compute_macos_integrity_dictionary_digest(&entries);
        let mut fw = fs::read(staged.join(FRAMEWORK))?;
        assert_eq!(
            asar_core::read_electron_framework_active_digests(&fw)?.unwrap(),
            vec![digest]
        );
        fw.extend_from_slice(b"ad-hoc test signature");
        fs::write(staged.join(FRAMEWORK), &fw)?;
        fs::write(
            staged.join(SEAL),
            format!("verified {}", tx_engine::sha256_hex(&fw)),
        )?;
        if self.fail {
            return Err(InstallStateError::SignatureFailed(
                "fixture rejects signature".into(),
            ));
        }
        Ok(())
    }
}

#[test]
fn signer_failure_after_private_changes_does_not_enter_committing_or_write_live_bundle() {
    let b = Bundle::new();
    let lock = b.lock("failure");
    let original = b.snapshot();
    let signer = FixtureSigner::new(true);
    let err = b
        .patch(&lock, "failure", &signer, &mut || {
            panic!("signature failure entered committing")
        })
        .unwrap_err();
    assert!(matches!(err, InstallStateError::SignatureFailed(_)));
    assert!(signer.called.load(Ordering::SeqCst));
    assert_eq!(b.snapshot(), original);
    assert!(discover_pending_journals_readonly(lock.install_state_dir())
        .unwrap()
        .is_empty());
    assert!(load_active_backup(&lock.backups_dir())
        .unwrap()
        .unwrap()
        .last_patched_files
        .is_empty());
}

#[test]
fn signed_preparing_crash_reopens_and_rolls_back_every_member() {
    const CHILD: &str = "CCA_TEST_SIGNED_PRECOMMIT_EXIT";
    if let Some(base) = std::env::var_os(CHILD) {
        let b = Bundle::open(base.into());
        let lock = b.lock("crash");
        let signer = FixtureSigner::new(false);
        let _ = b.patch(&lock, "crash", &signer, &mut || {
            assert!(signer.called.load(Ordering::SeqCst));
            assert_eq!(
                load_journal_under_lock(&lock, "crash").unwrap().state,
                TxState::Preparing
            );
            std::process::exit(37); // No Drop, scratch and preimages survive this process.
        });
        panic!("did not reach the WAL commit boundary");
    }
    let b = Bundle::new();
    let original = b.snapshot();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::retention_signing::signed_preparing_crash_reopens_and_rolls_back_every_member",
        ])
        .env(CHILD, &b.base)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(37));
    let lock = b.lock("restart");
    let scratch = lock.install_state_dir().join("inputs/asar-repack");
    assert!(scratch.join("Candidate.app").is_dir());
    let result = recover_journal_under_lock(&lock, "crash", &b.audit, &|_| Ok(())).unwrap();
    assert_eq!(result.final_state, TxState::RolledBack);
    assert!(!scratch.exists());
    assert_eq!(b.snapshot(), original);
    let c = classify_install_baseline(&b.target, &lock.backups_dir(), &b.sig).unwrap();
    assert_eq!(c.state, InstallBaselineState::RecordedLocalInitialBaseline);
    assert!(c.active_backup.unwrap().last_patched_files.is_empty());
}

#[test]
fn final_signed_hashes_replay_after_commit_restore_and_relocalize() {
    let b = Bundle::new();
    let original = b.snapshot();
    let signer = FixtureSigner::new(false);
    {
        let lock = b.lock("signed");
        let err = tx_engine::fault_injection::with(CrashPoint::AfterTerminalBeforeAudit, || {
            b.patch(&lock, "signed", &signer, &mut || {
                assert!(signer.called.load(Ordering::SeqCst));
                Ok(())
            })
        })
        .unwrap_err();
        assert!(
            err.to_string().contains("AfterTerminalBeforeAudit"),
            "{err}"
        );
        assert_eq!(
            load_journal_under_lock(&lock, "signed").unwrap().state,
            TxState::Committed
        );
    }
    let lock = b.lock("restart");
    reread_and_finalize_under_lock(&lock, &b.audit).unwrap();
    let c = classify_install_baseline(&b.target, &lock.backups_dir(), &b.sig).unwrap();
    assert_eq!(c.state, InstallBaselineState::PatchedByCca);
    let manifest = c.active_backup.unwrap();
    assert_eq!(manifest.last_patched_files, c.current_file_hashes);
    assert_eq!(manifest.files.len(), 4);
    for entry in manifest.files {
        let live = b.target.install_root.join(entry.relative_path);
        assert_eq!(
            tx_engine::file_sha256_hex(&live).unwrap(),
            manifest.last_patched_files[&entry.role]
        );
    }
    execute_versioned_restore(
        &lock,
        &b.target,
        &[],
        "restore",
        "community",
        &b.sig,
        &b.audit,
    )
    .unwrap();
    assert_eq!(b.snapshot(), original);
    assert_eq!(
        b.patch(&lock, "again", &signer, &mut || Ok(()))
            .unwrap()
            .journal
            .state,
        TxState::Committed
    );
}

#[test]
fn commit_gate_denial_after_signing_closes_preparing_wal() {
    let b = Bundle::new();
    let original = b.snapshot();
    let lock = b.lock("cancel");
    let err = b
        .patch(&lock, "cancel", &FixtureSigner::new(false), &mut || {
            Err(tx_engine::TxError::CommitGate("cancelled".into()))
        })
        .unwrap_err();
    assert!(matches!(err, InstallStateError::CommitGate(_)));
    assert_eq!(b.snapshot(), original);
    assert_eq!(
        load_journal_under_lock(&lock, "cancel").unwrap().state,
        TxState::RolledBack
    );
    assert!(discover_pending_journals_readonly(lock.install_state_dir())
        .unwrap()
        .is_empty());
}
#[test]
fn retention_protects_unresolved_work_and_retries_interrupted_audit() {
    let b = Bundle::new();
    let app = b.base.join("retention-app");
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "sample".into(),
    });
    let lock = b
        .shared
        .try_acquire_lock(&app, "community", "gc", "backup")
        .unwrap();
    for v in 1..=4 {
        let version = format!("{v}.0");
        let target = setup_synthetic_app(&app, &version, "original", &[1]);
        let c = classify_install_baseline(&target, &lock.backups_dir(), &sig).unwrap();
        create_versioned_backup_set(
            &lock,
            &target,
            &c,
            BaselineProvenance::VerifiedOfficialBaseline,
            &format!("backup-{v}"),
            v > 1,
        )
        .unwrap();
    }
    let root = lock.backups_dir();
    // Simulate clock rollback and a crash after the pointer advanced but before its old
    // active manifest was marked archived. Retain the actual predecessor on replay.
    let former = root.join("backup-3/backup-manifest.json");
    let mut manifest: BackupSetManifest =
        serde_json::from_slice(&fs::read(&former).unwrap()).unwrap();
    manifest.created_at = String::from("2000-01-01T00:00:00Z");
    manifest.archived = false;
    tx_engine::write_atomic_json(&former, &manifest, "fixture").unwrap();
    let current = fs::read(root.join("active.json")).unwrap();
    for name in [
        "dir-publish.json",
        "portable-staging.json",
        "uninstall-tx.json",
    ] {
        let marker = lock.install_state_dir().join(name);
        fs::write(&marker, b"pending").unwrap();
        assert!(matches!(
            collect_archived_backups(&lock, &audit),
            Err(InstallStateError::UnresolvedTransaction { .. })
        ));
        fs::remove_file(marker).unwrap();
    }
    let req = tx_engine::TxRequest::new("pending", "demo", "fixture", "community", &[]);
    tx_engine::fault_injection::with(CrashPoint::AfterPreparing, || req.execute(&lock, &audit))
        .unwrap_err();
    assert!(matches!(
        collect_archived_backups(&lock, &audit),
        Err(InstallStateError::UnresolvedTransaction { .. })
    ));
    assert!(root.join("backup-1").is_dir());
    recover_journal_under_lock(&lock, "pending", &audit, &|_| Ok(())).unwrap();
    // Unknown content is never retired just because its parent holds a manifest.
    fs::write(root.join("backup-1/user-file"), b"keep").unwrap();
    assert!(collect_archived_backups(&lock, &audit).is_err());
    assert_eq!(fs::read(root.join("backup-1/user-file")).unwrap(), b"keep");
    fs::remove_file(root.join("backup-1/user-file")).unwrap();

    struct FailPlan;
    impl AuditSink for FailPlan {
        fn append_idempotent(&self, _: AuditRecord) -> std::result::Result<(), String> {
            Err("offline audit".into())
        }
    }
    assert!(collect_archived_backups(&lock, &FailPlan).is_err());
    // Reproduce the durable state just after rename, then add an unrelated file while stopped.
    let trash = root.join(".gc-trash");
    fs::rename(root.join("backup-1"), &trash).unwrap();
    let external = trash.join("files/user-note");
    fs::write(&external, b"preserve").unwrap();
    assert!(collect_archived_backups(&lock, &audit).is_err());
    assert_eq!(fs::read(&external).unwrap(), b"preserve");
    assert!(trash.join("backup-manifest.json").exists());
    assert!(lock.install_state_dir().join("backup-gc.json").exists());
    fs::remove_file(external).unwrap();

    struct FailCompletion<'a>(&'a TestAuditSink);
    impl AuditSink for FailCompletion<'_> {
        fn append_idempotent(&self, r: AuditRecord) -> std::result::Result<(), String> {
            if r.action == "backup_gc" {
                return Err("audit temporarily unavailable".into());
            }
            self.0.append_idempotent(r)
        }
    }
    assert!(collect_archived_backups(&lock, &FailCompletion(&audit)).is_err());
    assert!(!root.join("backup-1").exists());
    assert!(lock.install_state_dir().join("backup-gc.json").exists());
    drop(lock);
    let lock = b
        .shared
        .try_acquire_lock(&app, "community", "retry", "backup")
        .unwrap();
    collect_archived_backups(&lock, &audit).unwrap();
    collect_archived_backups(&lock, &audit).unwrap();
    assert!(!root.join("backup-2").exists());
    assert!(root.join("backup-3").is_dir());
    assert!(root.join("backup-4").is_dir());
    assert_eq!(fs::read(root.join("active.json")).unwrap(), current);
    assert!(!lock.install_state_dir().join("backup-gc.json").exists());
    let records = audit.records();
    for (n, id) in [(1, "backup-1"), (2, "backup-2")] {
        let events: Vec<_> = records
            .iter()
            .filter(|r| r.target_path.ends_with(id))
            .collect();
        assert_eq!(events.len(), 2, "archive {n}");
        assert_eq!(events[0].action, "backup_gc_planned");
        assert_eq!(events[1].action, "backup_gc");
        assert_eq!(events[0].tx_id, events[1].tx_id);
    }
}
#[test]
fn signing_layout_changes_and_unrelated_members_fail_before_commit() {
    struct InvalidSigner(u8);
    impl PreCommitBundleSigner for InvalidSigner {
        fn sign_and_verify(&self, stage: &Path, _: MacosBundleSyncMode) -> Result<()> {
            match self.0 {
                0 => fs::write(stage.join("Contents/_CodeSignature/added"), b"new")?,
                1 => fs::remove_file(stage.join(SEAL))?,
                _ => fs::write(
                    stage.join("Contents/Resources/help.txt"),
                    b"unexpected change",
                )?,
            }
            Ok(())
        }
    }
    for mutation in 0..3 {
        let b = Bundle::new();
        fs::write(
            b.target.install_root.join("Contents/Resources/help.txt"),
            b"original help",
        )
        .unwrap();
        let original = b.snapshot();
        let lock = b.lock("reject");
        let err = b
            .patch(&lock, "reject", &InvalidSigner(mutation), &mut || {
                panic!("entered committing")
            })
            .unwrap_err();
        assert!(matches!(err, InstallStateError::SignatureFailed(_)));
        assert_eq!(original, b.snapshot());
        assert!(discover_pending_journals_readonly(lock.install_state_dir())
            .unwrap()
            .is_empty());
    }
}
#[test]
fn interrupted_signature_backup_extension_preserves_only_published_preimages() {
    let b = Bundle::new();
    let lock = b.lock("prepare");
    // A failed signer creates a normal original baseline without any signed sidecar roles.
    assert!(b
        .patch(&lock, "prepare", &FixtureSigner::new(true), &mut || Ok(()))
        .is_err());
    let backup = load_active_backup(&lock.backups_dir()).unwrap().unwrap();
    let role = format!("sign-{}", tx_engine::sha256_hex(SEAL.as_bytes()));
    let entry = BackupFileEntry {
        role: role.clone(),
        relative_path: SEAL.into(),
        original_sha256: tx_engine::sha256_hex(b"upstream seal"),
        original_header_sha256: None,
        stored_filename: format!("{role}.bak"),
    };
    let plan =
        serde_json::json!({"root_id":lock.root_id(),"backup_id":backup.backup_id,"files":[&entry]});
    let intent = lock.install_state_dir().join("signing-backup-plan.json");
    let stored = crate::baseline::backup_stored_file_path(
        &lock.backups_dir(),
        &backup.backup_id,
        &entry.stored_filename,
    );
    for published in [false, true] {
        fs::write(&intent, serde_json::to_vec(&plan).unwrap()).unwrap();
        fs::write(&stored, b"upstream seal").unwrap();
        let partial = stored.with_extension("signing.tmp");
        fs::write(&partial, b"partial staging").unwrap();
        if published {
            let mut completed = backup.clone();
            completed.files.push(entry.clone());
            let manifest =
                crate::baseline::backup_manifest_path(&lock.backups_dir(), &backup.backup_id);
            tx_engine::write_atomic_json(&manifest, &completed, "test").unwrap();
        }
        reread_and_finalize_under_lock(&lock, &b.audit).unwrap();
        assert_eq!(stored.exists(), published);
        assert!(!partial.exists());
        assert!(!intent.exists());
    }
    crate::baseline::verify_backup_contents(
        &lock.backups_dir(),
        &load_active_backup(&lock.backups_dir()).unwrap().unwrap(),
    )
    .unwrap();
}
#[test]
fn legacy_disabled_mode_or_partial_root_cannot_skip_a_required_bundle_signature() {
    let b = Bundle::new();
    // Leave a real resource seal but no integrity dictionary for the ordinary ASAR preflight.
    let empty = plist::Value::Dictionary(plist::Dictionary::new());
    empty
        .to_file_binary(b.target.install_root.join("Contents/Info.plist"))
        .unwrap();
    fs::remove_file(b.target.install_root.join(FRAMEWORK)).unwrap();
    let original = b.snapshot();
    for full_root in [true, false] {
        let mut target = b.target.clone();
        if !full_root {
            target.install_root = target.primary_asar.parent().unwrap().to_owned();
        }
        let lock = b
            .shared
            .try_acquire_lock(&target.install_root, "community", "disabled", "test")
            .unwrap();
        let signer = FixtureSigner::new(false);
        let mut spec = AsarPatchSpec::new();
        spec.replace("app.js", b"modified".to_vec());
        let err = execute_versioned_asar_patch_with_precommit(
            &lock,
            &target,
            &spec,
            None,
            &[],
            None,
            MacosBundleSyncMode::Disabled,
            "disabled",
            "community",
            "fixture",
            &b.sig,
            &b.audit,
            &signer,
            &mut || panic!("unexpected commit"),
        )
        .unwrap_err();
        assert!(matches!(err, InstallStateError::SignatureFailed(_)));
        assert!(!signer.called.load(Ordering::SeqCst));
        assert!(load_active_backup(&lock.backups_dir()).unwrap().is_none());
        assert_eq!(b.snapshot(), original);
    }
}
