//! Round-trip acceptance for a disposable copy of the pinned Windows Antigravity App.
//! SPDX-License-Identifier: AGPL-3.0-only
#![cfg(windows)]

use std::path::Path;

use adapter_antigravity::BrandTitleMode;
use electron_state::InstallTargetFiles;
use workbench::audit_store::AuditStore;
use workbench::coordinator::{AntigravityLocalizeOptions, OperationCoordinator};
use workbench::path_guard::PathGuard;
use workbench::process_guard::{ActiveProcessInfo, ProcessProbe, SystemProcessProbe};
use workbench::{SharedStateRoot, SignatureVerifierRegistry};

const STOCK_ASAR: &str = "7781b2aa00300902a2a3e2e5f6722eedc32216c290f426b47b767c7ce8c08e5f";

struct FixtureProcessProbe(String);

impl ProcessProbe for FixtureProcessProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        self.list_active_processes()
            .map(|rows| rows.into_iter().map(|row| row.name).collect())
    }

    fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
        let mut rows = SystemProcessProbe.list_active_processes()?;
        rows.retain(|row| {
            row.executable_path.as_deref().is_some_and(|path| {
                installer::records::normalize_path_key(path).starts_with(&self.0)
            })
        });
        Ok(rows)
    }
}

#[test]
#[ignore = "requires an isolated copy of the pinned Windows App and an explicit phase"]
fn standalone_app_237_uses_guarded_install_reapply_and_restore() {
    let phase = std::env::var("CCA_ANTIGRAVITY_APP_PHASE").unwrap();
    assert!(["install", "restore"].contains(&phase.as_str()));
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let lab = workspace.join("target/m3a-antigravity-app-2.37");
    assert_eq!(lab.canonicalize().unwrap(), lab);
    let app_root = lab.join("candidate");
    assert_eq!(app_root.canonicalize().unwrap(), app_root);
    exercise_roundtrip(&lab, &app_root, STOCK_ASAR, &phase);
}

#[test]
#[ignore = "Set CCA_TEST_ANTIGRAVITY_ROOT to stock Windows 2.43.0. Operates on a fresh copy."]
fn standalone_app_243_renderer_localizes_and_restores() {
    let source = std::path::PathBuf::from(std::env::var_os("CCA_TEST_ANTIGRAVITY_ROOT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let lab = temp.path().canonicalize().unwrap();
    let app = lab.join("candidate");
    std::fs::create_dir_all(app.join("resources")).unwrap();
    for name in ["Antigravity.exe", "resources/app.asar"] {
        std::fs::copy(source.join(name), app.join(name)).unwrap();
    }
    fn copy_unpacked(source: &Path, destination: &Path) {
        assert!(!fs_guard::is_symlink_or_reparse(source).unwrap());
        if source.is_dir() {
            std::fs::create_dir(destination).unwrap();
            for entry in std::fs::read_dir(source).unwrap() {
                let entry = entry.unwrap();
                copy_unpacked(&entry.path(), &destination.join(entry.file_name()));
            }
        } else {
            assert!(source.is_file());
            std::fs::copy(source, destination).unwrap();
        }
    }
    let unpacked = "resources/app.asar.unpacked";
    copy_unpacked(&source.join(unpacked), &app.join(unpacked));
    let stock = "817d08c3ddaf271b6f024dab73c15f6f2b05b65a6e88f840603c5c2a3b3b850f";
    for phase in ["install", "restore"] {
        exercise_roundtrip(&lab, &app, stock, phase);
    }
}

fn exercise_roundtrip(lab: &Path, app_root: &Path, stock: &str, phase: &str) {
    let target = InstallTargetFiles {
        app: "antigravity".into(),
        install_root: app_root.to_path_buf(),
        primary_asar: app_root.join("resources/app.asar"),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    let launcher = app_root.join("Antigravity.exe");
    for path in [&target.primary_asar, &launcher] {
        assert!(path.canonicalize().unwrap().starts_with(&app_root));
        assert!(!fs_guard::is_symlink_or_reparse(path).unwrap());
    }
    let original_launcher = asar_core::file_sha256_hex(&launcher).unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(lab.join("state")),
        PathGuard::empty(),
        AuditStore::open(lab.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_signature_verifiers(SignatureVerifierRegistry::production());
    coordinator
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    let target = coordinator
        .resolve_install_target_from_asar("antigravity", &target.primary_asar)
        .unwrap();
    let probe = FixtureProcessProbe(installer::records::normalize_path_key(app_root) + "/");
    let verifier = coordinator.signature_verifier_for("antigravity");

    let archive_hash = || asar_core::file_sha256_hex(&target.primary_asar).unwrap();
    match phase {
        "install" => {
            assert_eq!(archive_hash(), stock);
            let options = AntigravityLocalizeOptions {
                brand_title_mode: BrandTitleMode::Translated,
                clear_caches: false,
                cache_data_roots: Some(Vec::new()),
                ..Default::default()
            };
            let localize = || {
                coordinator
                    .execute_guarded_antigravity_localize(
                        &target,
                        &options,
                        &tx_engine::next_tx_id("app-localize"),
                        verifier.as_ref(),
                        &probe,
                    )
                    .unwrap()
            };
            let installed = localize();
            assert_eq!(installed.preload_entry_path, "dist/preload.js");
            assert!(installed.patch.journal.audit_committed);
            assert!(installed.patch.journal.post_commit_synced);
            let patched = archive_hash();
            assert_ne!(patched, stock);
            assert_eq!(localize().preload_entry_path, "dist/preload.js");
            assert_eq!(archive_hash(), patched);
            println!("Guarded App patch and repeat operation passed, archive {patched}");
        }
        "restore" => {
            assert_ne!(archive_hash(), stock);
            let restored = coordinator
                .execute_guarded_antigravity_restore(
                    &target,
                    &tx_engine::next_tx_id("app-restore"),
                    false,
                    Some(Vec::new()),
                    verifier.as_ref(),
                    &probe,
                )
                .unwrap();
            assert!(restored.journal.audit_committed);
            assert_eq!(archive_hash(), stock);
            println!("Guarded App restore matched the original archive");
        }
        _ => unreachable!(),
    }
    assert_eq!(
        asar_core::file_sha256_hex(&launcher).unwrap(),
        original_launcher
    );
}

#[test]
#[ignore = "read-only live check when CCA_TEST_ANTIGRAVITY_ROOT is set"]
fn live_antigravity_verifies_official_google_signature_and_unanchored_structural_preload() {
    let root = std::path::PathBuf::from(std::env::var("CCA_TEST_ANTIGRAVITY_ROOT").unwrap());
    let exe = root.join("Antigravity.exe");
    let asar = root.join("resources").join("app.asar");
    assert!(exe.is_file(), "missing {}", exe.display());
    assert!(asar.is_file(), "missing {}", asar.display());

    // 1. Live Windows Authenticode + product-identity verification MUST return VerifiedOfficial.
    let verifier = SignatureVerifierRegistry::production().verifier_for("antigravity");
    let status = verifier.verify_installation(&root, Some(&exe));
    assert!(
        matches!(
            status,
            electron_state::CodeSignatureStatus::VerifiedOfficial { .. }
        ),
        "expected VerifiedOfficial for real Antigravity.exe, got {status:?}"
    );

    // 2. Live structural standalone preload resolution with ZERO preload_anchors MUST pick dist/preload.js.
    let mut pack = i18n_pack::builtin_pack(
        i18n_pack::TargetApp::Antigravity,
        i18n_pack::PackLocale::ZhCn,
    )
    .unwrap();
    pack.preload_anchors.clear();
    let plan = adapter_antigravity::plan_antigravity_asar_file(
        &asar,
        &pack,
        BrandTitleMode::English,
        &asar_core::memory_replacement,
    )
    .unwrap();
    assert_eq!(plan.preload_entry_path, "dist/preload.js");
}
