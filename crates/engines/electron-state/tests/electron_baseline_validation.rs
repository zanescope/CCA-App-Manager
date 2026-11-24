use asar_core::{fixture::AsarFixtureBuilder, AsarPatchSpec};
use electron_state::{
    classify_install_baseline, ConservativeDefaultSignatureVerifier, InstallBaselineState,
    InstallTargetFiles,
};
use std::fs;

#[test]
fn baseline_requires_version_matching_exe_marker_and_secondary_sidecar() {
    let root = std::env::temp_dir().join(format!(
        "cca-inspect-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let root = root.as_path();
    fs::create_dir(root).unwrap();
    let mut target = InstallTargetFiles {
        app: "claude".into(),
        install_root: root.into(),
        primary_asar: root.join("app.asar"),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    let classify = |t: &InstallTargetFiles| {
        classify_install_baseline(
            t,
            &root.join("backups"),
            &ConservativeDefaultSignatureVerifier,
        )
        .unwrap()
        .state
    };
    let mut primary = AsarFixtureBuilder::new();
    primary.add_text("index.js", "original");
    primary.write_to_disk(&target.primary_asar).unwrap();
    assert_eq!(classify(&target), InstallBaselineState::UpgradeIncomplete);
    primary
        .with_package_version("example", "1.2.3")
        .write_to_disk(&target.primary_asar)
        .unwrap();
    let exe = root.join("Claude.exe");
    fs::write(&exe, b"incomplete executable").unwrap();
    target.exe_path = Some(exe);
    assert_eq!(classify(&target), InstallBaselineState::UpgradeIncomplete);
    target.exe_path = None;
    let secondary = root.join("ion-dist.asar");
    let mut builder = AsarFixtureBuilder::new();
    builder.add_unpacked_file("lang.bin", vec![1, 2]);
    builder.write_to_disk(&secondary).unwrap();
    fs::remove_file(asar_core::unpacked_sidecar_dir(&secondary).join("lang.bin")).unwrap();
    target.secondary_asar = Some(secondary);
    assert_eq!(classify(&target), InstallBaselineState::UpgradeIncomplete);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn protected_app_requires_matching_plist_for_backup_patch_and_restore() {
    use electron_state::{
        create_versioned_backup_set, execute_versioned_asar_patch, execute_versioned_restore,
        AuditRecord, AuditSink, BaselineProvenance, CrashPoint, SharedStateRoot,
    };
    struct Audit;
    impl AuditSink for Audit {
        fn append_idempotent(&self, _: AuditRecord) -> Result<(), String> {
            Ok(())
        }
    }

    let root = std::env::temp_dir().join(format!(
        "cca-plist-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let bundle = root.join("Example.app");
    let target = InstallTargetFiles {
        app: "example".into(),
        primary_asar: bundle.join("Contents/Resources/app.asar"),
        install_root: bundle.clone(),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("example", "1.2.3")
        .add_text("index.js", "original");
    let hash = builder.write_to_disk(&target.primary_asar).unwrap();
    let info = bundle.join("Contents/Info.plist");
    let write_info = |digest: &str| {
        let entry = plist::Dictionary::from_iter([
            ("algorithm", plist::Value::String("SHA256".into())),
            ("hash", plist::Value::String(digest.into())),
        ]);
        let integrity =
            plist::Dictionary::from_iter([("Resources/app.asar", plist::Value::Dictionary(entry))]);
        let root = plist::Dictionary::from_iter([(
            "ElectronAsarIntegrity",
            plist::Value::Dictionary(integrity),
        )]);
        plist::Value::Dictionary(root)
            .to_file_binary(&info)
            .unwrap();
    };
    write_info(&hash);
    let state = SharedStateRoot::with_base_dir(root.join("shared"));
    let lock = state
        .try_acquire_lock(&bundle, "community", "test-plist", "backup")
        .unwrap();
    let verifier = ConservativeDefaultSignatureVerifier;
    let cls = classify_install_baseline(&target, &lock.backups_dir(), &verifier).unwrap();
    assert_eq!(
        cls.state,
        InstallBaselineState::RecordedLocalInitialBaseline
    );
    create_versioned_backup_set(
        &lock,
        &target,
        &cls,
        BaselineProvenance::RecordedLocalInitialBaseline,
        "initial",
        false,
    )
    .unwrap();
    let original = fs::read(&target.primary_asar).unwrap();
    let mut patch = AsarPatchSpec::new();
    patch.replace("index.js", b"changed".to_vec());
    assert!(execute_versioned_asar_patch(
        &lock,
        &target,
        &patch,
        None,
        &[],
        "patch",
        "community",
        "protected bundle",
        &verifier,
        &Audit,
        CrashPoint::None
    )
    .is_err());
    assert_eq!(fs::read(&target.primary_asar).unwrap(), original);
    // Simulate an earlier complete installer recording a matching B bundle as patched. An
    // ASAR-only restore to A would leave the still-valid B plist pointing at the wrong bytes.
    let new_hash = builder
        .add_text("index.js", "changed")
        .write_to_disk(&target.primary_asar)
        .unwrap();
    write_info(&new_hash);
    let changed = fs::read(&target.primary_asar).unwrap();
    electron_state::record_last_patched_hashes(
        &lock,
        std::collections::BTreeMap::from([(
            "primary_asar".into(),
            asar_core::sha256_hex(&changed),
        )]),
    )
    .unwrap();
    assert_eq!(
        classify_install_baseline(&target, &lock.backups_dir(), &verifier)
            .unwrap()
            .state,
        InstallBaselineState::PatchedByCca
    );
    assert!(execute_versioned_restore(
        &lock,
        &target,
        &[],
        "incompatible-restore",
        "community",
        &verifier,
        &Audit,
        CrashPoint::None
    )
    .is_err());
    assert_eq!(fs::read(&target.primary_asar).unwrap(), changed);
    fs::write(&target.primary_asar, &original).unwrap();
    write_info(&"0".repeat(64));
    assert_eq!(
        classify_install_baseline(&target, &lock.backups_dir(), &verifier)
            .unwrap()
            .state,
        InstallBaselineState::UpgradeIncomplete
    );
    assert!(execute_versioned_restore(
        &lock,
        &target,
        &[],
        "bad-restore",
        "community",
        &verifier,
        &Audit,
        CrashPoint::None
    )
    .is_err());
    write_info(&hash);
    execute_versioned_restore(
        &lock,
        &target,
        &[],
        "restore",
        "community",
        &verifier,
        &Audit,
        CrashPoint::None,
    )
    .unwrap();
    assert_eq!(fs::read(&target.primary_asar).unwrap(), original);
    drop(lock);
    fs::remove_dir_all(root).unwrap();
}
