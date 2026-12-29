use super::*;
use crate::coordinator::connections::tests::MemoryVault;
use crate::{audit_store::AuditStore, path_guard::PathGuard, SignatureVerifierRegistry};
use asar_core::fixture::{
    build_synthetic_host_pe as build_synthetic_electron_exe, AsarFixtureBuilder,
};
use std::sync::Arc;

struct Idle;
impl ProcessProbe for Idle {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

struct Official;
impl SignatureVerifier for Official {
    fn verify_installation(
        &self,
        _: &Path,
        _: Option<&Path>,
    ) -> electron_state::CodeSignatureStatus {
        electron_state::CodeSignatureStatus::VerifiedOfficial {
            publisher: "verified fixture".into(),
        }
    }
}

fn package(version: &str) -> Vec<u8> {
    package_with_origin(version, None)
}

fn package_with_origin(version: &str, origin: Option<&str>) -> Vec<u8> {
    let (asar,hash)=AsarFixtureBuilder::new()
        .with_package_version("codex-desktop",version)
        .add_text("dist/main.js",r#"const statsig = { get: (key, fallback) => fallback };
const i18nEnabled = statsig.get("enable_i18n", false);
const menuTemplate = [{ label: "New Thread" },{ label: "Open Folder..." },{ label: "Quit Codex" }];"#)
        .add_text("dist/renderer.js", "export const title = 'Settings';")
        .build_bytes().unwrap();
    let mut files = BTreeMap::from([
        (
            "Codex.exe".to_owned(),
            build_synthetic_electron_exe(&[("app.asar", &hash)]),
        ),
        ("resources/app.asar".to_owned(), asar),
    ]);
    if let Some(origin) = origin {
        files.insert("AppxManifest.xml".into(),format!(r#"<Package><Identity Name="OpenAI.Codex" Version="{origin}" ProcessorArchitecture="x64" /></Package>"#).into_bytes());
    }
    installer::build_zip_from_files(&files).unwrap()
}

#[test]
fn managed_portable_replacement_cycle_requires_consent_and_preserves_snapshot() {
    let (_temp, base, config, dest, coord) = portable_fixture();
    let vault = MemoryVault::default();
    let latest = base.join("current.zip");
    fs::write(&latest, package("3.0.5")).unwrap();
    let apply_latest = || {
        coord
            .install_or_update_codex_portable_from_archive(
                &latest,
                &dest,
                &CodexArchiveInstallOptions::default(),
                &Official,
                &Idle,
            )
            .inspect(|report| {
                assert_eq!(
                    report.relocalize_status,
                    RelocalizeHandoffStatus::Applied,
                    "{}",
                    report.relocalize_detail
                );
            })
            .unwrap()
    };
    assert_eq!(apply_latest().detected_version, "3.0.5");
    let after_install = coord
        .shared_state
        .install_dir_for(&dest)
        .unwrap()
        .1
        .join("backups");
    assert!(
        load_active_backup(&after_install).unwrap().is_some(),
        "first official install must save the original before localization"
    );
    let previous = fs::read(&config).unwrap();
    let bytes = package("3.0.2");
    let name = "verified-3.0.2.zip";
    let (entry, sha, _file) = register_zip(&coord, &base, "3.0.2", name, &bytes);
    let request = |track| ReplacementRequest {
        app_id: entry.id.clone(),
        version: entry.version.clone(),
        file_name: name.into(),
        sha256: sha.clone(),
        install_root: dest.display().to_string(),
        track,
    };
    let preview = || {
        coord
            .preview_catalog_replacement(request(ReplacementTrack::Portable), &Idle)
            .unwrap()
    };
    let execute = |id: &str, confirm| {
        coord.apply_review(
            id,
            (true, confirm, false),
            None,
            &Idle,
            |_| panic!("native launch"),
            &vault,
        )
    };
    let first = preview();
    assert!(first.downgrade && first.snapshot.is_some());
    assert!(execute(&first.confirmation, false).is_err());
    assert!(execute(&first.confirmation, true).is_err());
    assert!(coord
        .list_downgrade_snapshots(TargetApp::Codex)
        .unwrap()
        .is_empty());
    let stale = preview();
    fs::write(&config, b"changed = true").unwrap();
    assert!(execute(&stale.confirmation, true).is_err());
    fs::write(&config, &previous).unwrap();
    let done = execute(&preview().confirmation, true).unwrap();
    assert_eq!(done.to_version, "3.0.2");
    let id = done.snapshot_id.unwrap();
    assert!(coord.pending_install_health("codex").unwrap());
    let handoff = coord.health_path("codex").unwrap();
    let mut active: serde_json::Value =
        serde_json::from_slice(&fs::read(&handoff).unwrap()).unwrap();
    let pid = std::process::id();
    let birth = installer::process_identity::creation_time(pid).unwrap();
    active["owner"] = serde_json::json!([pid, birth]);
    fs::write(&handoff, serde_json::to_vec(&active).unwrap()).unwrap();
    assert!(coord
        .abandon_catalog_replacement(TargetApp::Codex, &done.confirmation)
        .is_err());
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &dest, &done.confirmation, true, &Idle)
        .is_err());
    active["owner"] = serde_json::json!([pid, birth.wrapping_sub(1)]);
    fs::write(&handoff, serde_json::to_vec(&active).unwrap()).unwrap();
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &dest, "stale", true, &Idle)
        .is_err());
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &dest, &done.confirmation, false, &Idle)
        .is_err());
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &dest, &done.confirmation, true, &Idle)
        .unwrap());
    let reinstall = preview();
    assert!(!reinstall.downgrade && reinstall.snapshot.is_none());
    assert_eq!(
        execute(&reinstall.confirmation, false).unwrap().to_version,
        "3.0.2"
    );
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &dest, &done.confirmation, true, &Idle)
        .is_err());
    let renewed = coord
        .get_catalog_replacement(TargetApp::Codex)
        .unwrap()
        .unwrap();
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &dest, &renewed.confirmation, true, &Idle)
        .unwrap());
    assert_eq!(apply_latest().detected_version, "3.0.5");
    fs::write(&config, b"changed = true").unwrap();
    let restore = coord
        .preview_downgrade_restore(TargetApp::Codex, &id, &Idle)
        .unwrap();
    coord
        .restore_downgrade_snapshot_with_vault(
            TargetApp::Codex,
            &id,
            &restore.confirmation,
            true,
            &Idle,
            &vault,
        )
        .unwrap();
    assert_eq!(fs::read(&config).unwrap(), previous);
    let (_, state) = coord.shared_state.install_dir_for(&dest).unwrap();
    let backups = state.join("backups");
    assert!(load_active_backup(&backups).unwrap().is_some());
    assert!(
        fs::read_dir(&backups)
            .unwrap()
            .flatten()
            .filter(|f| f.path().is_dir())
            .count()
            <= 2
    );
    // Side-by-side publication must leave the original tree and its
    // backup entirely intact, even if the old copy remains active.
    let original = core_image(&coord, TargetApp::Codex, &dest).unwrap();
    let separate = coord
        .preview_catalog_replacement(request(ReplacementTrack::Separate), &Idle)
        .unwrap();
    assert!(separate.downgrade && separate.snapshot.is_some());
    let other = execute(&separate.confirmation, true).unwrap();
    assert_eq!(
        core_image(&coord, TargetApp::Codex, &dest).unwrap(),
        original
    );
    let sibling = dest.parent().unwrap().join("CodexPortable-3.0.2");
    assert_eq!(
        core_image(&coord, TargetApp::Codex, &sibling).unwrap().0,
        "3.0.2"
    );
    assert!(load_active_backup(&backups).unwrap().is_some());
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &dest, &other.confirmation, true, &Idle)
        .is_err());
    let scan = crate::scan::scan_all_apps_discovery_only(&coord).unwrap();
    let option = scan
        .codex_install_options
        .iter()
        .find(|o| Path::new(&o.install_root) == sibling)
        .unwrap();
    crate::claude_protocol::write_client_track(&coord.shared_state, "codex", &option.track)
        .unwrap();
    crate::scan::scan_all_apps_discovery_only(&coord).unwrap();
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &sibling, &other.confirmation, true, &Idle)
        .unwrap());
}

fn portable_fixture() -> (
    tempfile::TempDir,
    PathBuf,
    PathBuf,
    PathBuf,
    OperationCoordinator,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let config = base.join("profile/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "model = 'fixture'\n").unwrap();
    let dest = base.join("apps/Codex");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let guard = PathGuard::empty();
    guard.allow_root(dest.parent().unwrap()).unwrap();
    guard.allow_root(config.parent().unwrap()).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "fixture",
    )
    .with_signature_verifiers(
        SignatureVerifierRegistry::conservative()
            .with_verifier_override("codex", Arc::new(Official)),
    )
    .with_codex_config_path(config.clone());
    (temp, base, config, dest, coord)
}

#[test]
fn explicit_application_label_must_not_overwrite_a_newer_portable_source_package() {
    let (_temp, base, _config, dest, coord) = portable_fixture();
    let archive = base.join("profile.zip");
    let options = CodexArchiveInstallOptions {
        app_version: Some("3.0.5".into()),
        defer_relocalize: true,
        ..Default::default()
    };
    let install = || {
        coord.install_or_update_codex_portable_from_archive(
            &archive, &dest, &options, &Official, &Idle,
        )
    };
    fs::write(&archive, package_with_origin("3.0.5", Some("3.0.6.0"))).unwrap();
    install().unwrap();
    let before = fs::read(dest.join("AppxManifest.xml")).unwrap();
    fs::write(&archive, package_with_origin("3.0.5", Some("3.0.4.0"))).unwrap();
    assert!(install().is_err());
    assert_eq!(fs::read(dest.join("AppxManifest.xml")).unwrap(), before);
}

#[test]
fn portable_catalog_package_revision_needs_a_distinct_review_and_no_snapshot() {
    let (_temp, base, _config, dest, coord) = portable_fixture();
    let archive = base.join("original.zip");
    fs::write(&archive, package_with_origin("3.0.5", Some("3.0.5.0"))).unwrap();
    let opts = CodexArchiveInstallOptions {
        app_version: Some("3.0.5".into()),
        defer_relocalize: true,
        ..Default::default()
    };
    coord
        .install_or_update_codex_portable_from_archive(&archive, &dest, &opts, &Official, &Idle)
        .unwrap();
    let bytes = package_with_origin("3.0.5", Some("3.0.6.0"));
    let name = "revision.zip";
    let (entry, sha, file) = register_zip(&coord, &base, "3.0.5", name, &bytes);
    assert!(coord
        .install_or_update_codex_portable_from_archive(&file, &dest, &opts, &Official, &Idle)
        .is_err());
    let preview = coord
        .preview_catalog_replacement(
            ReplacementRequest {
                app_id: entry.id.clone(),
                version: entry.version.clone(),
                file_name: name.into(),
                sha256: sha,
                install_root: dest.display().to_string(),
                track: ReplacementTrack::Portable,
            },
            &Idle,
        )
        .unwrap();
    assert!(!preview.downgrade && preview.snapshot.is_none());
    assert_eq!(
        preview.packages.from_package_version.as_deref(),
        Some("3.0.5.0")
    );
    assert_eq!(
        preview.packages.to_package_version.as_deref(),
        Some("3.0.6.0")
    );
    let status = coord
        .apply_review(
            &preview.confirmation,
            (true, false, false),
            None,
            &Idle,
            |_| panic!("native launch"),
            &MemoryVault::default(),
        )
        .unwrap();
    let scan = crate::scan::scan_all_apps_discovery_only(&coord).unwrap();
    let copy = scan
        .client_versions
        .iter()
        .find(|row| row.app == TargetApp::Codex && row.active)
        .unwrap();
    assert_eq!(copy.package_format.as_deref(), Some("zip"));
    assert_eq!(copy.source_package_version.as_deref(), Some("3.0.6.0"));
    assert_eq!(status.from_version, status.to_version);
    assert!(coord
        .confirm_replacement_health(TargetApp::Codex, &dest, &status.confirmation, true, &Idle)
        .unwrap());
}

fn register_zip(
    coord: &OperationCoordinator,
    base: &Path,
    version: &str,
    name: &str,
    bytes: &[u8],
) -> (installer::CatalogAppEntry, String, PathBuf) {
    let sha = sha256_hex(bytes);
    let cache = base.join("shared/downloads");
    fs::create_dir_all(&cache).unwrap();
    let file = cache.join(format!("{sha}.verified"));
    fs::write(&file, bytes).unwrap();
    let entry = installer::CatalogAppEntry {
        id: "codex-desktop".into(),
        kind: installer::CatalogAppKind::Desktop,
        platform: crate::installer_trust::host_platform(),
        version: version.into(),
        installer_kind: installer::InstallerKind::PortableZip,
        size_bytes: bytes.len() as u64,
        sha256: sha.clone(),
        release_notes_url: None,
        system_product_id: None,
        binary_name: None,
        sources: vec![installer::CatalogSource {
            url: "https://example.test/revision.zip".into(),
            priority: 0,
            kind: "mirror".into(),
            region_hint: None,
        }],
    };
    coord
        .catalog_evidence
        .remember_download(
            name,
            &entry,
            installer::ManifestProvenance::TrustedPinnedDigest {
                source_label: "test".into(),
                manifest_sha256: "a".repeat(64),
            },
        )
        .unwrap();
    (entry, sha, file)
}

#[test]
fn legacy_registered_portable_review_is_read_only_and_rechecks_the_image_binding() {
    let (_temp, base, _config, dest, coord) = portable_fixture();
    let archive = base.join("installed.zip");
    fs::write(&archive, package("3.0.5")).unwrap();
    let options = CodexArchiveInstallOptions {
        defer_relocalize: true,
        ..Default::default()
    };
    coord
        .install_or_update_codex_portable_from_archive(&archive, &dest, &options, &Official, &Idle)
        .unwrap();
    let records = coord.shared_state.base_dir().join("managed-installs.json");
    fs::remove_file(&records).unwrap();
    let reg = coord
        .shared_state
        .base_dir()
        .join("registered-installations.json");
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&reg).unwrap()).unwrap();
    old["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("versionEvidence");
    let original = serde_json::to_vec(&old).unwrap();
    fs::write(&reg, &original).unwrap();
    let (entry, sha, _) = register_zip(&coord, &base, "3.0.2", "prior.zip", &package("3.0.2"));
    let preview = || {
        coord.preview_catalog_replacement(
            ReplacementRequest {
                app_id: entry.id.clone(),
                version: entry.version.clone(),
                sha256: sha.clone(),
                install_root: dest.display().to_string(),
                file_name: "prior.zip".into(),
                track: ReplacementTrack::Portable,
            },
            &Idle,
        )
    };
    let ticket = preview().unwrap();
    assert!(ticket.downgrade);
    assert!(!records.exists());
    assert_eq!(fs::read(&reg).unwrap(), original);
    fs::write(dest.join("Codex.exe"), b"unverified").unwrap();
    assert!(preview().is_err());
    assert!(coord
        .apply_review(
            &ticket.confirmation,
            (true, true, false),
            None,
            &Idle,
            |_| panic!("not native"),
            &MemoryVault::default()
        )
        .is_err());
    assert!(!records.exists());
}

#[test]
fn plain_zip_with_opposite_host_cpu_is_rejected_before_publication() {
    let (_temp, base, _config, dest, coord) = portable_fixture();
    let path = base.join("wrong.zip");
    let (asar, h) = AsarFixtureBuilder::new()
        .with_package_version("codex-desktop", "3.0.5")
        .add_text("dist/main.js", "const app = 1;")
        .build_bytes()
        .unwrap();
    let mut exe = build_synthetic_electron_exe(&[("app.asar", &h)]);
    let other: u16 = if cfg!(target_arch = "aarch64") {
        0x8664
    } else {
        0xaa64
    };
    exe[132..134].copy_from_slice(&other.to_le_bytes());
    let bytes = installer::build_zip_from_files(&BTreeMap::from([
        ("Codex.exe".to_owned(), exe),
        ("resources/app.asar".to_owned(), asar),
    ]))
    .unwrap();
    fs::write(&path, bytes).unwrap();
    let result = coord.install_or_update_codex_portable_from_archive(
        &path,
        &dest,
        &CodexArchiveInstallOptions {
            defer_relocalize: true,
            ..Default::default()
        },
        &Official,
        &Idle,
    );
    assert!(result.is_err());
    assert!(!dest.exists());
}

#[test]
fn chain_restores_wait_for_installation_owner() {
    let (_temp, base, config, dest, coord) = portable_fixture();
    let vault = MemoryVault::default();
    let latest = base.join("current.zip");
    fs::write(&latest, package("3.0.5")).unwrap();
    coord
        .install_or_update_codex_portable_from_archive(
            &latest,
            &dest,
            &CodexArchiveInstallOptions::default(),
            &Official,
            &Idle,
        )
        .unwrap();
    let name = "verified-3.0.2.zip";
    let (entry, sha, _file) = register_zip(&coord, &base, "3.0.2", name, &package("3.0.2"));
    let req = ReplacementRequest {
        app_id: entry.id.clone(),
        version: entry.version.clone(),
        file_name: name.into(),
        sha256: sha.clone(),
        install_root: dest.display().to_string(),
        track: ReplacementTrack::Portable,
    };
    let preview = coord.preview_catalog_replacement(req, &Idle).unwrap();
    let done = coord
        .apply_review(
            &preview.confirmation,
            (true, true, false),
            None,
            &Idle,
            |_| panic!("native"),
            &vault,
        )
        .unwrap();
    let id = done.snapshot_id.unwrap();
    let handoff = coord.health_path("codex").unwrap();
    let mut active: serde_json::Value =
        serde_json::from_slice(&fs::read(&handoff).unwrap()).unwrap();
    let pid = std::process::id();
    let birth = installer::process_identity::creation_time(pid).unwrap();
    active["owner"] = serde_json::json!([pid, birth]);
    fs::write(&handoff, serde_json::to_vec(&active).unwrap()).unwrap();
    fs::write(&config, b"user").unwrap();
    let restore = coord
        .preview_downgrade_restore(TargetApp::Codex, &id, &Idle)
        .and_then(|p| {
            coord.restore_downgrade_snapshot_with_vault(
                TargetApp::Codex,
                &id,
                &p.confirmation,
                true,
                &Idle,
                &vault,
            )
        });

    assert!(restore.is_err());
    assert_eq!(fs::read(&config).unwrap(), b"user");
    assert!(coord
        .preview_downgrade_snapshot(TargetApp::Codex, "3.0.2", "3.0.1", &Idle)
        .is_err());
    // A restarted coordinator has an independent operation tracker. It
    // cannot erase the capture seal while the installer still owns it.
    let other = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        "fixture",
    );
    let before = fs::read(base.join("audit.jsonl")).unwrap();
    assert!(other.clear_settled_audit().is_err());
    assert_eq!(fs::read(base.join("audit.jsonl")).unwrap(), before);
    active["owner"] = serde_json::Value::Null;
    fs::write(&handoff, serde_json::to_vec(&active).unwrap()).unwrap();
    let preview = coord
        .preview_downgrade_restore(TargetApp::Codex, &id, &Idle)
        .unwrap();
    active["owner"] = serde_json::json!([pid, birth]);
    fs::write(&handoff, serde_json::to_vec(&active).unwrap()).unwrap();
    assert!(coord
        .restore_downgrade_snapshot_with_vault(
            TargetApp::Codex,
            &id,
            &preview.confirmation,
            true,
            &Idle,
            &vault
        )
        .is_err());
    assert_eq!(fs::read(&config).unwrap(), b"user");
    active["owner"] = serde_json::Value::Null;
    fs::write(&handoff, serde_json::to_vec(&active).unwrap()).unwrap();
    coord
        .restore_downgrade_snapshot_with_vault(
            TargetApp::Codex,
            &id,
            &preview.confirmation,
            true,
            &Idle,
            &vault,
        )
        .unwrap();
    assert_ne!(fs::read(&config).unwrap(), b"user");
    assert!(other.clear_settled_audit().unwrap() > 0);
}

#[test]
fn chain_profile_changes_after_snapshot_before_lease() {
    profile_drift(false, false);
}

#[test]
fn chain_profile_changes_after_receipt_before_deployment() {
    profile_drift(true, false);
}

#[test]
fn chain_audit_reader_cannot_strand_a_failed_deployment_owner() {
    profile_drift(true, true);
}

fn profile_drift(after_handoff: bool, audit_reader: bool) {
    struct Drift {
        snapshots: PathBuf,
        after_handoff: bool,
        path: PathBuf,
        reader: Option<PathBuf>,
        task: Mutex<Option<std::thread::JoinHandle<()>>>,
    }
    impl ProcessProbe for Drift {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            if (!self.after_handoff
                || self
                    .snapshots
                    .parent()
                    .unwrap()
                    .join("installation-health/codex.json")
                    .is_file())
                && self.snapshots.exists()
                && fs::read_dir(&self.snapshots)
                    .unwrap()
                    .filter_map(Result::ok)
                    .any(|e| e.file_name().to_string_lossy().starts_with("downgrade-"))
            {
                fs::write(&self.path, b"changed = true").unwrap();
                if let Some(reader) = &self.reader {
                    let mut task = self.task.lock().unwrap();
                    if task.is_none() {
                        // clear_settled_audit holds orphaned target locks shared
                        // until it has inspected the remaining state directories.
                        let file = fs::File::open(reader).unwrap();
                        tx_engine::lock_file_shared(&file).unwrap();
                        *task = Some(std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(500));
                            drop(file);
                        }));
                    }
                }
            }
            Ok(Vec::new())
        }
    }
    let (_temp, base, config, dest, coord) = portable_fixture();
    let vault = MemoryVault::default();
    let latest = base.join("current.zip");
    fs::write(&latest, package("3.0.5")).unwrap();
    coord
        .install_or_update_codex_portable_from_archive(
            &latest,
            &dest,
            &CodexArchiveInstallOptions::default(),
            &Official,
            &Idle,
        )
        .unwrap();
    let name = "verified-3.0.2.zip";
    let (entry, sha, _file) = register_zip(&coord, &base, "3.0.2", name, &package("3.0.2"));
    let req = ReplacementRequest {
        app_id: entry.id.clone(),
        version: entry.version.clone(),
        file_name: name.into(),
        sha256: sha.clone(),
        install_root: dest.display().to_string(),
        track: ReplacementTrack::Portable,
    };
    let preview = coord.preview_catalog_replacement(req, &Idle).unwrap();
    let drift = Drift {
        snapshots: base.join("shared/downgrade-snapshots"),
        path: config.clone(),
        after_handoff,
        reader: audit_reader.then(|| {
            coord
                .shared_state
                .install_dir_for(&coord.health_path("codex").unwrap())
                .unwrap()
                .1
                .join("target.lock")
        }),
        task: Default::default(),
    };
    let result = coord.apply_review(
        &preview.confirmation,
        (true, true, false),
        None,
        &drift,
        |_| panic!("native"),
        &vault,
    );
    let (version, _) = core_image(&coord, TargetApp::Codex, &dest).unwrap();

    assert_eq!(fs::read(&config).unwrap(), b"changed = true");
    assert_eq!(version, "3.0.5");
    assert_eq!(
        coord.pending_install_health("codex").unwrap(),
        after_handoff
    );
    assert!(result.is_err());
    if audit_reader {
        drift.task.into_inner().unwrap().unwrap().join().unwrap();
        let health = coord.replacement_health(TargetApp::Codex).unwrap().unwrap();
        assert_eq!(health.owner, None);
        assert!(coord
            .preview_downgrade_restore(
                TargetApp::Codex,
                health.status.snapshot_id.as_deref().unwrap(),
                &Idle,
            )
            .is_ok());
    }
}
