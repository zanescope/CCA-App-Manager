use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

const FRAMEWORK: &str =
    "Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework";
const SEAL: &str = "Contents/_CodeSignature/CodeResources";

#[cfg(target_os = "macos")]
#[test]
fn codex_locale_only_keeps_the_official_bundle_and_restores_external_state() {
    let mut sample = Bundle::new();
    sample.target.app = "codex".into();
    sample.sig = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "test".into(),
    });
    let before = sample.snapshot();
    let signer = FixtureSigner::new(true);
    let mut lock = sample.lock("locale-only");
    let cfg = sample.base.join("config.toml");
    lock.allow_external_file(&cfg).unwrap();
    let change = |payload| tx_engine::StagedFileWrite {
        role: "codex_config".into(),
        target_path: cfg.clone(),
        payload,
    };
    let apply = |id: &str, spec: &AsarPatchSpec| {
        execute_versioned_asar_patch_with_precommit(
            &lock,
            &sample.target,
            spec,
            None,
            &[change(Some(b"locale".to_vec().into()))],
            Some(&BTreeMap::from([("codex_config".to_string(), None)])),
            MacosBundleSyncMode::PlistAndFramework,
            id,
            "unlocked",
            "fixture",
            &sample.sig,
            &sample.audit,
            &signer,
            &mut || Ok(()),
        )
    };
    let scan = || {
        crate::baseline::scan_backup_status(
            &sample.target,
            &lock.backups_dir(),
            &sample.sig,
            &|| None,
            &crate::ScanDigestCache::default(),
        )
        .unwrap()
    };
    let mut spec =
        AsarPatchSpec::for_archive(&asar_core::open_header(&sample.target.primary_asar).unwrap());
    spec.source_archive_sha256 = Some("0".repeat(64));
    assert!(apply("wrong-source", &spec).is_err());
    assert!(!cfg.exists());
    spec.source_archive_sha256 = None;
    let result = apply("locale-only", &spec).unwrap();
    assert_eq!(result.journal.files.len(), 1);
    assert_eq!(fs::read(&cfg).unwrap(), b"locale");
    assert!(!signer.called.load(Ordering::SeqCst));
    assert!(scan().is_patched);
    assert_eq!(sample.snapshot(), before);
    let restored = execute_versioned_restore(
        &lock,
        &sample.target,
        &[change(None)],
        "locale-restore",
        "unlocked",
        &sample.sig,
        &sample.audit,
    )
    .unwrap();
    assert_eq!(restored.files.len(), 1);
    assert!(!cfg.exists());
    assert!(!scan().is_patched);
    assert_eq!(sample.snapshot(), before);
    // A transient assessment failure must not cause a byte-identical
    // official backup to overwrite the bundle during configuration restore.
    apply("locale-again", &spec).unwrap();
    let unavailable = MockSigVerifier(CodeSignatureStatus::VerificationFailed {
        reason: "assessment unavailable".into(),
    });
    let restored = execute_versioned_restore(
        &lock,
        &sample.target,
        &[change(None)],
        "restore-offline",
        "unlocked",
        &unavailable,
        &sample.audit,
    )
    .unwrap();
    assert_eq!(restored.files.len(), 1);
    assert!(!cfg.exists());
    assert!(!scan().is_patched);
    assert_eq!(sample.snapshot(), before);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_post_pack_native_code_needs_an_authenticated_matching_seal() {
    let sample = Bundle::new();
    let target = &sample.target;
    let root = &target.install_root;
    let archive = &target.primary_asar;
    let native = root.join("Contents/Resources/app.asar.unpacked/native/addon.node");
    // Unlike the generic sidecar fixture, the client records a pre-sign hash.
    let package = br#"{"name":"demo","version":"1.0"}"#;
    let json = serde_json::json!({"files": {
        "package.json":{"offset":"0","size":package.len(),
            "integrity":asar_core::parser::compute_file_integrity(package)},
        "native":{"files":{"addon.node":{"size":8,"unpacked":true,
            "integrity":asar_core::parser::compute_file_integrity(b"pre-sign")}}}
    }})
    .to_string();
    let mut body = asar_core::parser::encode_asar_header(&json);
    body.extend_from_slice(package);
    fs::write(archive, body).unwrap();
    fs::create_dir_all(native.parent().unwrap()).unwrap();
    let header = asar_core::sha256_hex(json.as_bytes());
    fs::write(
        root.join("Contents/Info.plist"),
        asar_core::fixture::build_binary_info_plist(
            "example.demo",
            &[("Resources/app.asar", &header)],
        ),
    )
    .unwrap();
    let seal = |archive_bytes: &[u8], module: &[u8]| {
        let mut entries = plist::Dictionary::new();
        for (name, data) in [
            ("Resources/app.asar", archive_bytes),
            ("Resources/app.asar.unpacked/native/addon.node", module),
        ] {
            let mut hash = tx_engine::hash::Sha256Hasher::default();
            hash.update(data);
            let mut resource = plist::Dictionary::new();
            resource.insert(
                "hash2".into(),
                plist::Value::Data(hash.finish_bytes().to_vec()),
            );
            entries.insert(name.into(), plist::Value::Dictionary(resource));
        }
        let mut resources = plist::Dictionary::new();
        resources.insert("files2".into(), plist::Value::Dictionary(entries));
        plist::Value::Dictionary(resources)
            .to_file_xml(root.join(SEAL))
            .unwrap();
    };
    let official = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "test".into(),
    });
    let classify = |sig: &MockSigVerifier| {
        classify_install_baseline(target, &sample.base.join("backups"), sig)
            .unwrap()
            .state
    };
    let invalid = InstallBaselineState::UpgradeIncomplete;
    let bytes = fs::read(archive).unwrap();
    let signed = b"\xcf\xfa\xed\xfesealed-code";
    fs::write(&native, signed).unwrap();
    seal(&bytes, signed);
    assert!(asar_core::open_header(archive)
        .unwrap()
        .verify_unpacked_sidecar(archive)
        .is_err());
    assert_eq!(
        classify(&official),
        InstallBaselineState::VerifiedOfficialBaseline
    );
    assert_eq!(classify(&sample.sig), invalid);
    seal(b"other archive", signed);
    assert_eq!(classify(&official), invalid);
    seal(&bytes, signed);
    fs::write(&native, b"\xcf\xfa\xed\xfealtered-code").unwrap();
    assert_eq!(classify(&official), invalid);
    fs::write(&native, b"plain text").unwrap();
    seal(&bytes, b"plain text");
    assert_eq!(classify(&official), invalid);
    fs::remove_file(&native).unwrap();
    assert_eq!(classify(&official), invalid);
    fs::remove_dir_all(&sample.base).unwrap();
}

#[test]
fn codex_framework_tracks_the_signed_dictionary_and_rejects_ambiguity() {
    let sample = Bundle::new();
    let root = &sample.target.install_root;
    let old = root.join("Contents/Frameworks/Electron Framework.framework");
    let codex = old.with_file_name("Codex Framework.framework");
    fs::rename(&old, &codex).unwrap();
    let version = codex.join("Versions/159.0.8154.113");
    fs::rename(codex.join("Versions/A"), &version).unwrap();
    let binary = version.join("Codex Framework");
    fs::rename(version.join("Electron Framework"), &binary).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("159.0.8154.113", codex.join("Versions/Current")).unwrap();
    let discover = |mode| crate::baseline::discover_macos_bundle_sync_targets(&sample.target, mode);
    assert_eq!(
        discover(MacosBundleSyncMode::PlistAndFramework)
            .unwrap()
            .unwrap()
            .electron_framework,
        Some(binary)
    );
    assert!(discover(MacosBundleSyncMode::PlistOnly).is_err());
    fs::create_dir(&old).unwrap();
    assert!(discover(MacosBundleSyncMode::PlistAndFramework).is_err());
    fs::remove_dir_all(&sample.base).unwrap();
}

#[test]
fn signed_upgrade_tracks_new_framework_version_without_reusing_the_old_backup() {
    let sample = Bundle::new();
    let lock = sample.lock("versioned-framework");
    let official = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "test".into(),
    });
    let inspect = |target: &InstallTargetFiles, sig: &MockSigVerifier| {
        classify_install_baseline(target, &lock.backups_dir(), sig).unwrap()
    };
    let backup = |target: &InstallTargetFiles, id, archive| {
        crate::baseline::create_versioned_backup_set_with_bundle_sync(
            &lock,
            target,
            &inspect(target, &official),
            BaselineProvenance::VerifiedOfficialBaseline,
            id,
            archive,
            MacosBundleSyncMode::PlistAndFramework,
        )
        .unwrap()
    };
    let old = backup(&sample.target, "old-version", false);
    let versions = sample
        .target
        .install_root
        .join("Contents/Frameworks/Electron Framework.framework/Versions");
    fs::rename(versions.join("A"), versions.join("B")).unwrap();
    let fw = versions.join("B/Electron Framework");
    let mut next = sample.target.clone();
    next.explicit_app_version = Some("2.0".into());
    assert_eq!(
        inspect(&sample.target, &official).state,
        InstallBaselineState::UpgradeIncomplete
    );
    assert_eq!(
        inspect(&next, &sample.sig).state,
        InstallBaselineState::UpgradeIncomplete
    );
    let clean = fs::read(&fw).unwrap();
    fs::write(&fw, b"incomplete").unwrap();
    assert_eq!(
        inspect(&next, &official).state,
        InstallBaselineState::UpgradeIncomplete
    );
    fs::write(&fw, clean).unwrap();
    assert_eq!(
        inspect(&next, &official).state,
        InstallBaselineState::VerifiedUpstreamUpgrade
    );
    let new = backup(&next, "new-version", true);
    assert!(old.files.iter().any(|f| f.relative_path == FRAMEWORK));
    assert!(new
        .files
        .iter()
        .any(|f| f.relative_path == FRAMEWORK.replace("/A/", "/B/")));
    assert_eq!(
        inspect(&next, &official).state,
        InstallBaselineState::VerifiedOfficialBaseline
    );
    crate::baseline::verify_backup_contents(&lock.backups_dir(), &old).unwrap();
}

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
            .try_acquire_lock(&self.target.install_root, "unlocked", id, "test")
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
            "unlocked",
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
        "unlocked",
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
fn a_signed_executable_without_an_archive_binding_cannot_refresh_a_same_version_baseline() {
    let b = Bundle::new();
    let app = b.base.join("pure-asar");
    let sig = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "fixture".into(),
    });
    let lock = b
        .shared
        .try_acquire_lock(&app, "unlocked", "pure-asar", "patch")
        .unwrap();
    let setup = |body: &str| {
        let mut target = setup_synthetic_app(&app, "2.43.0", body, &[1]);
        target.app = "antigravity".into();
        target.exe_path = None;
        target
    };
    let initial = setup("original");
    let before = classify_install_baseline(&initial, &lock.backups_dir(), &sig).unwrap();
    let active = create_versioned_backup_set(
        &lock,
        &initial,
        &before,
        BaselineProvenance::VerifiedOfficialBaseline,
        "stock",
        false,
    )
    .unwrap();
    let executable = fs::read(app.join("App.exe")).unwrap();
    let changed = setup("modified");
    fs::write(app.join("App.exe"), executable).unwrap();
    asar_core::open_header(&changed.primary_asar)
        .unwrap()
        .verify_integrity()
        .unwrap();
    let observed = classify_install_baseline(&changed, &lock.backups_dir(), &sig).unwrap();
    assert_eq!(observed.state, InstallBaselineState::UnknownModified);
    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", b"localized".to_vec());
    assert!(execute_versioned_asar_patch(
        &lock,
        &changed,
        &spec,
        None,
        &[],
        "blocked",
        "unlocked",
        "fixture",
        &sig,
        &b.audit
    )
    .is_err());
    assert_eq!(
        load_active_backup(&lock.backups_dir()).unwrap(),
        Some(active.clone())
    );
    crate::baseline::verify_backup_contents(&lock.backups_dir(), &active).unwrap();
}

#[test]
fn interrupted_backup_creation_reclaims_only_the_unpublished_receipt_after_settlement() {
    let b = Bundle::new();
    let app = b.base.join("backup-crash");
    let sig = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "fixture".into(),
    });
    let lock = b
        .shared
        .try_acquire_lock(&app, "unlocked", "create", "backup")
        .unwrap();
    let backups = lock.backups_dir();
    let publish = |id: &str, version: &str, prior| {
        let target = setup_synthetic_app(&app, version, "original", &[1]);
        let classification = classify_install_baseline(&target, &backups, &sig).unwrap();
        create_versioned_backup_set(
            &lock,
            &target,
            &classification,
            BaselineProvenance::VerifiedOfficialBaseline,
            id,
            prior,
        )
    };
    publish("a", "1.0", false).unwrap();
    publish("b", "2.0", true).unwrap();
    let pointer = backups.join("active.json");
    let before = fs::read(&pointer).unwrap();
    // A crash between finalizing the new manifest and advancing active.json.
    let blocker = tx_engine::tx_scoped_sibling_path(&pointer, "ptr-c", "tmp");
    fs::create_dir(&blocker).unwrap();
    assert!(publish("c", "3.0", true).is_err());
    fs::remove_dir(blocker).unwrap();
    let orphan = backups.join("c");
    assert!(orphan.join("backup-manifest.json").is_file());
    assert_eq!(fs::read(&pointer).unwrap(), before);
    let unknown = backups.join("unrelated/files");
    fs::create_dir_all(&unknown).unwrap();
    fs::write(unknown.join("notes"), b"keep").unwrap();
    let marker = lock.install_state_dir().join("portable-staging.json");
    fs::write(&marker, "pending").unwrap();
    assert!(collect_archived_backups(&lock, &b.audit).is_err());
    assert!(orphan.is_dir());
    fs::remove_file(marker).unwrap();
    let external = orphan.join("notes");
    fs::write(&external, "mine").unwrap();
    let _ = collect_archived_backups(&lock, &b.audit);
    assert_eq!(fs::read(&external).unwrap(), b"mine");
    fs::remove_file(external).unwrap();
    collect_archived_backups(&lock, &b.audit).unwrap();
    assert!(!orphan.exists());
    assert!(backups.join("a").is_dir() && backups.join("b").is_dir());
    assert_eq!(fs::read(&pointer).unwrap(), before);
    assert_eq!(fs::read(unknown.join("notes")).unwrap(), b"keep");
    collect_archived_backups(&lock, &b.audit).unwrap();
}

#[test]
fn preparing_backup_requires_exact_member_hashes_and_never_retires_a_published_copy() {
    let b = Bundle::new();
    let app = b.base.join("backup-preparing");
    let sig = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "fixture".into(),
    });
    let lock = b
        .shared
        .try_acquire_lock(&app, "unlocked", "create", "backup")
        .unwrap();
    let backups = lock.backups_dir();
    let target = setup_synthetic_app(&app, "1.0", "original", &[1]);
    let classification = classify_install_baseline(&target, &backups, &sig).unwrap();
    let publish = |id| {
        create_versioned_backup_set(
            &lock,
            &target,
            &classification,
            BaselineProvenance::VerifiedOfficialBaseline,
            id,
            false,
        )
    };
    fs::create_dir_all(&backups).unwrap();
    let blocker =
        tx_engine::tx_scoped_sibling_path(&backups.join("active.json"), "ptr-part", "tmp");
    fs::create_dir(&blocker).unwrap();
    assert!(publish("part").is_err());
    fs::remove_dir(blocker).unwrap();
    let part = backups.join("part");
    fs::remove_file(part.join("backup-manifest.json")).unwrap();
    fs::remove_file(part.join("files/exe.bak")).unwrap();
    let member = part.join("files/primary_asar.bak");
    let original = fs::read(&member).unwrap();
    fs::write(&member, b"unknown").unwrap();
    collect_archived_backups(&lock, &b.audit).unwrap();
    assert_eq!(fs::read(&member).unwrap(), b"unknown");
    fs::write(&member, original).unwrap();
    collect_archived_backups(&lock, &b.audit).unwrap();
    assert!(!part.exists());
    let active = publish("complete").unwrap();
    let receipt = lock
        .install_state_dir()
        .join("backup-preparing/complete.json");
    tx_engine::write_atomic_json(&receipt, &active, "crash").unwrap();
    collect_archived_backups(&lock, &b.audit).unwrap();
    assert!(!receipt.exists());
    assert_eq!(
        load_active_backup(&backups).unwrap().as_ref(),
        Some(&active)
    );
    crate::baseline::verify_backup_contents(&backups, &active).unwrap();
}

#[test]
fn signed_same_version_repack_refreshes_only_a_settled_baseline_and_keeps_one_predecessor() {
    let b = Bundle::new();
    let app = b.base.join("repack");
    let audit = TestAuditSink::default();
    let sig = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "sample".into(),
    });
    let lock = b
        .shared
        .try_acquire_lock(&app, "unlocked", "repack", "patch")
        .unwrap();
    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", b"translated".to_vec());
    let apply = |target, id| {
        execute_versioned_asar_patch(
            &lock,
            target,
            &spec,
            None,
            &[],
            id,
            "unlocked",
            "fixture",
            &sig,
            &audit,
        )
    };
    let first = setup_synthetic_app(&app, "1.0", "first", &[1]);
    let a = apply(&first, "repack-a").unwrap().backup_id;
    let second = setup_synthetic_app(&app, "1.0", "second", &[2]);
    let unsigned = MockSigVerifier(CodeSignatureStatus::UnsignedOrUnverified);
    assert_eq!(
        classify_install_baseline(&second, &lock.backups_dir(), &unsigned)
            .unwrap()
            .state,
        InstallBaselineState::UnknownModified
    );
    assert_eq!(
        classify_install_baseline(&second, &lock.backups_dir(), &sig)
            .unwrap()
            .state,
        InstallBaselineState::VerifiedUpstreamUpgrade
    );
    let original = snapshot_dir_sha256(&app, false).unwrap();
    for marker in [
        "portable-staging.json",
        "dir-publish.json",
        "uninstall-tx.json",
    ] {
        let path = lock.install_state_dir().join(marker);
        fs::write(&path, "{}").unwrap();
        assert!(apply(&second, "repack-denied").is_err());
        assert_eq!(
            load_active_backup(&lock.backups_dir())
                .unwrap()
                .unwrap()
                .backup_id,
            a
        );
        fs::remove_file(&path).unwrap();
    }
    assert_eq!(snapshot_dir_sha256(&app, false).unwrap(), original);
    let second_id = apply(&second, "repack-b").unwrap().backup_id;
    assert_ne!(a, second_id);
    let third = setup_synthetic_app(&app, "1.0", "third", &[3]);
    let stock = snapshot_dir_sha256(&app, false).unwrap();
    let third_id = apply(&third, "repack-c").unwrap().backup_id;
    assert!(!lock.backups_dir().join(a).exists());
    assert!(lock.backups_dir().join(second_id).exists());
    assert_eq!(
        load_active_backup(&lock.backups_dir())
            .unwrap()
            .unwrap()
            .backup_id,
        third_id
    );
    execute_versioned_restore(
        &lock,
        &third,
        &[],
        "repack-restore",
        "unlocked",
        &sig,
        &audit,
    )
    .unwrap();
    assert_eq!(snapshot_dir_sha256(&app, false).unwrap(), stock);
}

#[test]
fn pending_gateway_handoff_delays_retirement_and_allows_recovery() {
    let b = Bundle::new();
    let app = b.base.join("handoff-retention");
    let lock = b
        .shared
        .try_acquire_lock(&app, "unlocked", "gc", "backup")
        .unwrap();
    let sig = MockSigVerifier(CodeSignatureStatus::VerifiedOfficial {
        publisher: "fixture".into(),
    });
    for v in 1..=3 {
        let target = setup_synthetic_app(&app, &format!("{v}.0"), "original", &[1]);
        let classification = classify_install_baseline(&target, &lock.backups_dir(), &sig).unwrap();
        create_versioned_backup_set(
            &lock,
            &target,
            &classification,
            BaselineProvenance::VerifiedOfficialBaseline,
            &format!("backup-{v}"),
            v > 1,
        )
        .unwrap();
    }
    let pending = lock
        .install_state_dir()
        .join("antigravity-gateway-handoff.json");
    fs::write(&pending, b"pending").unwrap();
    let before = snapshot_dir_sha256(&lock.backups_dir(), false).unwrap();
    collect_archived_backups(&lock, &b.audit).unwrap();
    assert_eq!(
        snapshot_dir_sha256(&lock.backups_dir(), false).unwrap(),
        before
    );
    assert_eq!(fs::read(&pending).unwrap(), b"pending");
    fs::remove_file(pending).unwrap();
    collect_archived_backups(&lock, &b.audit).unwrap();
    assert!(!lock.backups_dir().join("backup-1").exists());
    assert!(lock.backups_dir().join("backup-2").is_dir());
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
        .try_acquire_lock(&app, "unlocked", "gc", "backup")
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
    let req = tx_engine::TxRequest::new("pending", "demo", "fixture", "unlocked", &[]);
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
        .try_acquire_lock(&app, "unlocked", "retry", "backup")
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
            .try_acquire_lock(&target.install_root, "unlocked", "disabled", "test")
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
            "unlocked",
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
