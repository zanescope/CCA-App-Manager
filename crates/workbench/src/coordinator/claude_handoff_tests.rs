use super::*;
use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
use electron_state::{CodeSignatureStatus, SignatureVerifier};
use std::sync::Arc;

struct Store;
impl SignatureVerifier for Store {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        CodeSignatureStatus::VerifiedOfficial {
            publisher: "CN=Anthropic, PBC".into(),
        }
    }
    fn verify_store_package_provenance(&self, root: &Path, app: &str) -> CodeSignatureStatus {
        assert_eq!(app, "Claude");
        self.verify_installation(root, None)
    }
}

struct Stopped;
impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

fn package(base: &Path, version: &str) -> PathBuf {
    let root = base.join(format!("Claude_{version}.0_x64__fixture"));
    let resources = root.join("app/resources");
    fs::create_dir_all(&resources).unwrap();
    fs::write(root.join("AppxManifest.xml"), format!(
        r#"<Package><Identity Name="Claude" Publisher="CN=Anthropic, PBC" Version="{version}.0" /></Package>"#
    )).unwrap();
    let mut app = AsarFixtureBuilder::new();
    app.with_package_version("claude", version).add_text(
        "dist/main.js",
        r#"const menu=[{label:"Quit Claude"},{label:"Check for Updates..."}];"#,
    );
    let (primary, app_hash) = app.build_bytes().unwrap();
    fs::write(resources.join("app.asar"), primary).unwrap();
    let mut ion = AsarFixtureBuilder::new();
    ion.add_text(
        "assets/renderer.js",
        r#"const ui=[{title:"New Conversation"},{label:"API Settings"}];"#,
    );
    let (secondary, ion_hash) = ion.build_bytes().unwrap();
    fs::write(resources.join("ion-dist.asar"), secondary).unwrap();
    fs::write(
        root.join("app/Claude.exe"),
        build_synthetic_electron_exe(&[("app.asar", &app_hash), ("ion-dist.asar", &ion_hash)]),
    )
    .unwrap();
    root
}

fn coordinator_with_channel(root: &Path, verified: bool) -> OperationCoordinator {
    let guard = crate::path_guard::PathGuard::empty();
    guard.allow_root(root).unwrap();
    let mut owner = OperationCoordinator::new(
        crate::SharedStateRoot::with_base_dir(root.join("state")),
        guard,
        crate::audit_store::AuditStore::open(root.join("audit.jsonl")),
        "test",
    )
    .with_signature_verifiers(
        crate::SignatureVerifierRegistry::conservative()
            .with_verifier_override("claude", Arc::new(Store)),
    );
    let channel = crate::compatibility_feed::tests::TestChannel::new(&mut owner);
    if verified {
        channel.seed_store_upgrade(&owner);
    }
    owner
}

fn coordinator(root: &Path) -> OperationCoordinator {
    coordinator_with_channel(root, true)
}

#[test]
fn store_handoff_refreshes_a_registered_root_without_reordering_the_selection() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root);
    let selected = root.join("selected");
    let second = root.join("second");
    let third = root.join("third");
    for directory in [&selected, &second, &third] {
        fs::create_dir_all(directory).unwrap();
    }
    let mut target = InstallTargetFiles {
        app: "claude".into(),
        install_root: selected.clone(),
        primary_asar: selected.join("app.asar"),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    let guard = &owner.path_guard;
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    guard.register_read_only_root("claude", &second).unwrap();
    guard.register_read_only_root("claude", &third).unwrap();
    let before = guard
        .snapshot_roots()
        .into_iter()
        .map(|r| r.path)
        .collect::<Vec<_>>();
    target.secondary_asar = Some(selected.join("ion-dist.asar"));
    guard.register_writable_installation(target).unwrap();
    assert_eq!(
        guard
            .snapshot_roots()
            .into_iter()
            .map(|r| r.path)
            .collect::<Vec<_>>(),
        before
    );
    assert!(guard
        .installation_by_root("claude", &selected)
        .unwrap()
        .secondary_asar
        .is_some());
    guard.register_read_only_root("claude", &second).unwrap();
    assert_eq!(
        guard
            .snapshot_roots()
            .into_iter()
            .map(|r| r.path)
            .collect::<Vec<_>>(),
        before
    );
}

fn handoff_fixture() -> (tempfile::TempDir, PathBuf, OperationCoordinator, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root);
    let old = package(&root, "18.35363.2");
    (temp, root, owner, old)
}

#[test]
fn store_handoff_updates_the_selected_root_even_if_another_copy_registered_later() {
    let (_temp, root, owner, old) = handoff_fixture();
    let next = package(&root, "18.35363.3");
    let selected = root.join("selected");
    let other = root.join("other");
    for dest in [&selected, &other] {
        owner
            .prepare_claude_portable_copy(&old, Some(dest), &Stopped)
            .unwrap();
    }
    owner.require_active_root("claude", &selected).unwrap();
    let unchanged = installer::compute_dir_tree_fingerprint(&other).unwrap();
    let result = owner
        .sync_existing_claude_portable_after_store_upgrade(&next, "18.35363.3", &Store, &Stopped)
        .unwrap();
    assert_eq!(result.sync, InstallStepStatus::Completed, "{result:?}");
    assert_eq!(result.localization, InstallStepStatus::NotRequested);
    assert_eq!(
        detect_claude_app_version_in_root(&selected).as_deref(),
        Some("18.35363.3")
    );
    owner.require_active_root("claude", &selected).unwrap();
    assert_eq!(
        installer::compute_dir_tree_fingerprint(&other).unwrap(),
        unchanged
    );
}

#[test]
fn store_handoff_keeps_msix_identity_separate_from_the_backup_payload_version() {
    let (_temp, root, owner, old) = handoff_fixture();
    let copy = root.join("selected");
    let report = owner
        .prepare_claude_portable_copy(&old, Some(&copy), &Stopped)
        .unwrap();
    assert_eq!(report.app_version, "18.35363.2.0");
    let published = owner
        .resolve_install_target_from_asar("claude", Path::new(&report.primary_asar_path))
        .unwrap();
    owner
        .execute_guarded_claude_localize(
            &published,
            &ClaudeLocalizeOptions::default(),
            "handoff-immediate",
            &Store,
            &Stopped,
        )
        .unwrap();
    let scanned = InstallTargetFiles {
        explicit_app_version: None,
        ..published
    };
    let baseline = owner.inspect_baseline(&scanned, &Store).unwrap();
    assert_eq!(baseline.app_version, "18.35363.2");
    assert_eq!(baseline.active_backup.unwrap().app_version, "18.35363.2");
    assert!(
        owner
            .scan_backup_status(&scanned, &Store)
            .unwrap()
            .is_patched
    );
    let next = package(&root, "18.35363.3");
    let result = owner
        .sync_existing_claude_portable_after_store_upgrade(&next, "18.35363.3", &Store, &Stopped)
        .unwrap();
    assert_eq!(result.sync, InstallStepStatus::Completed, "{result:?}");
    assert_eq!(
        result.localization,
        InstallStepStatus::Completed,
        "{result:?}"
    );
    assert_eq!(
        owner
            .active_language(&scanned, "18.35363.3")
            .unwrap()
            .unwrap()
            .0
            .locale,
        PackLocale::ZhCn
    );
}

#[test]
fn store_handoff_never_guesses_a_language_or_bypasses_a_pending_channel() {
    for verified in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let owner = coordinator_with_channel(&root, verified);
        let old = package(&root, "18.35363.2");
        let next = package(&root, "18.35363.3");
        let copy = root.join("selected");
        let report = owner
            .prepare_claude_portable_copy(&old, Some(&copy), &Stopped)
            .unwrap();
        let mut target = owner
            .resolve_install_target_from_asar("claude", Path::new(&report.primary_asar_path))
            .unwrap();
        target.explicit_app_version = None;
        owner
            .execute_guarded_claude_localize(
                &target,
                &ClaudeLocalizeOptions::default(),
                "handoff-historical",
                &Store,
                &Stopped,
            )
            .unwrap();
        let (_, id) = tx_engine::canonical_install_root_id(&copy).unwrap();
        let key = root
            .join("state/client-compatibility")
            .join(crate::flavor_state_id(&owner.flavor_id))
            .join(format!("claude-{id}.json"));
        let original = fs::read(&key).unwrap();
        if verified {
            fs::rename(&key, root.join("historical.json")).unwrap();
        }
        let result = owner
            .sync_existing_claude_portable_after_store_upgrade(
                &next,
                "18.35363.3",
                &Store,
                &Stopped,
            )
            .unwrap();
        assert_eq!(result.sync, InstallStepStatus::Completed, "{result:?}");
        assert_eq!(
            result.localization,
            if verified {
                InstallStepStatus::Failed
            } else {
                InstallStepStatus::NotRequested
            },
            "{result:?}"
        );
        assert_eq!(
            fs::read(&target.primary_asar).unwrap(),
            fs::read(next.join("app/resources/app.asar")).unwrap()
        );
        assert_eq!(
            fs::read(target.secondary_asar.as_ref().unwrap()).unwrap(),
            fs::read(next.join("app/resources/ion-dist.asar")).unwrap()
        );
        if verified {
            assert!(result.note.unwrap().contains("重新选择"));
            assert!(!key.exists());
        } else {
            assert_eq!(fs::read(&key).unwrap(), original);
        }
    }
}

#[test]
fn store_handoff_replays_only_the_selected_portable_custom_snapshot() {
    let (_temp, root, owner, old) = handoff_fixture();
    let next = package(&root, "18.35363.3");
    let copy = root.join("selected");
    let report = owner
        .prepare_claude_portable_copy(&old, Some(&copy), &Stopped)
        .unwrap();
    let mut target = owner
        .resolve_install_target_from_asar("claude", Path::new(&report.primary_asar_path))
        .unwrap();
    target.explicit_app_version = None;
    owner
        .execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions::default(),
            "handoff-old",
            &Store,
            &Stopped,
        )
        .unwrap();
    let mut pack = i18n_pack::builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    pack.description = "custom snapshot belonging to selected copy".into();
    let choice = owner
        .language_choice(
            &pack,
            crate::BrandTitleMode::English,
            false,
            Some(&root.join("unmounted")),
            "verified-override",
        )
        .unwrap();
    owner.remember_compatibility(&target, choice);
    assert!(
        owner
            .scan_backup_status(&target, &Store)
            .unwrap()
            .is_patched
    );
    let result = owner
        .sync_existing_claude_portable_after_store_upgrade(&next, "18.35363.3", &Store, &Stopped)
        .unwrap();
    assert_eq!(result.sync, InstallStepStatus::Completed, "{result:?}");
    assert_eq!(
        result.localization,
        InstallStepStatus::Completed,
        "{result:?}"
    );
    let cached = root.join("state/custom-packs").join(format!(
        "claude-{}.json",
        pack.fingerprint_sha256().unwrap()
    ));
    assert_eq!(
        owner.active_language(&target, "18.35363.3").unwrap(),
        Some((pack, crate::BrandTitleMode::English))
    );
    assert!(
        owner
            .scan_backup_status(&target, &Store)
            .unwrap()
            .is_patched
    );
    fs::write(&cached, b"damaged").unwrap();
    let next = package(&root, "18.35363.4");
    let result = owner
        .sync_existing_claude_portable_after_store_upgrade(&next, "18.35363.4", &Store, &Stopped)
        .unwrap();
    assert_eq!(result.sync, InstallStepStatus::Completed, "{result:?}");
    assert_eq!(result.localization, InstallStepStatus::Failed, "{result:?}");
    assert!(result.note.unwrap().contains("自定义词库快照不可用"));
    assert_eq!(fs::read(cached).unwrap(), b"damaged");
    assert_eq!(
        fs::read(&target.primary_asar).unwrap(),
        fs::read(next.join("app/resources/app.asar")).unwrap()
    );
    assert_eq!(
        fs::read(target.secondary_asar.as_ref().unwrap()).unwrap(),
        fs::read(next.join("app/resources/ion-dist.asar")).unwrap()
    );
    assert_eq!(
        owner
            .active_language(&target, "18.35363.3")
            .unwrap_err()
            .message,
        crate::compatibility::missing_pack().message
    );
}

#[test]
fn claude_partial_catalog_store_handoff_reports_the_degradation_without_failing_sync() {
    let (_temp, root, owner, old) = handoff_fixture();
    let copy = root.join("selected");
    let report = owner
        .prepare_claude_portable_copy(&old, Some(&copy), &Stopped)
        .unwrap();
    let target = owner
        .resolve_install_target_from_asar("claude", Path::new(&report.primary_asar_path))
        .unwrap();
    owner
        .execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions::default(),
            "existing-language",
            &Store,
            &Stopped,
        )
        .unwrap();
    let next = package(&root, "18.35363.3");
    let resources = next.join("app/resources");
    let primary = asar_core::open_header(&resources.join("app.asar"))
        .unwrap()
        .header_sha256();
    let mut ion = AsarFixtureBuilder::new();
    ion.add_text("i18n/dynamic/en-US.json", r#"{"abc1234567":"Try again"}"#);
    let secondary = ion.write_to_disk(&resources.join("ion-dist.asar")).unwrap();
    fs::write(
        next.join("app/Claude.exe"),
        build_synthetic_electron_exe(&[("app.asar", &primary), ("ion-dist.asar", &secondary)]),
    )
    .unwrap();
    let result = owner
        .sync_existing_claude_portable_after_store_upgrade(&next, "18.35363.3", &Store, &Stopped)
        .unwrap();
    assert_eq!(result.sync, InstallStepStatus::Completed);
    assert_eq!(result.localization, InstallStepStatus::Completed);
    let note = result.note.unwrap();
    assert!(
        note.contains("部分汉化") && note.contains("主词库"),
        "{note}"
    );
}

fn store_version(root: &Path, version: &str) {
    fs::write(
        root.join("AppxManifest.xml"),
        format!(r#"<Package><Identity Name="Claude" Version="{version}" /></Package>"#),
    )
    .unwrap();
}

fn published_version_fixture() -> (tempfile::TempDir, OperationCoordinator, PathBuf, PathBuf) {
    let (temp, root, owner, source) = handoff_fixture();
    let copy = root.join("selected");
    owner
        .prepare_claude_portable_copy(&source, Some(&copy), &Stopped)
        .unwrap();
    (temp, owner, source, copy)
}

#[test]
fn claude_version_evidence_exposes_inner_release_and_rejects_source_regression() {
    let (_temp, root, owner, old) = handoff_fixture();
    let next = package(&root, "18.35363.3");
    let copy = root.join("selected");
    store_version(&old, "2.0.9.0");
    store_version(&next, "2.0.8.0");
    let report = owner
        .prepare_claude_portable_copy(&old, Some(&copy), &Stopped)
        .unwrap();
    assert_eq!(report.app_version, "2.0.9.0");
    assert_eq!(
        serde_json::to_value(&report).unwrap()["applicationVersion"],
        "18.35363.2"
    );
    let before = installer::compute_dir_tree_fingerprint(&copy).unwrap();
    assert!(owner
        .sync_claude_portable_from_store_root(&next, &copy, &Stopped)
        .is_err());
    assert_eq!(
        installer::compute_dir_tree_fingerprint(&copy).unwrap(),
        before
    );
}

#[test]
fn claude_version_evidence_prevents_unconfirmed_same_release_resync_and_package_rollback() {
    let (_temp, owner, old, copy) = published_version_fixture();
    let before = installer::compute_dir_tree_fingerprint(&copy).unwrap();
    store_version(&old, "18.35363.3.0");
    assert!(owner
        .sync_claude_portable_from_store_root(&old, &copy, &Stopped)
        .is_err());
    assert_eq!(
        installer::compute_dir_tree_fingerprint(&copy).unwrap(),
        before
    );
}

#[test]
fn claude_version_evidence_revises_only_a_pinned_newer_wrapper_on_the_same_inner_release() {
    let (_temp, owner, source, copy) = published_version_fixture();
    let before = installer::compute_dir_tree_fingerprint(&copy).unwrap();
    let revision = |version: &str| store_version(&source, version);
    let try_sync = |version: &str, pkg: Option<&str>, confirmed| {
        owner.sync_reviewed_claude_portable(&source, version, pkg, confirmed, &Store, &Stopped)
    };
    revision("18.35363.3.0");
    for (app, pkg, confirmed) in [
        ("18.35363.2", Some("18.35363.3.0"), false),
        ("18.35363.2", None, true),
        ("18.35363.2", Some("18.35363.4.0"), true),
        ("18.35363.3", Some("18.35363.3.0"), true),
    ] {
        assert!(!matches!(
            try_sync(app, pkg, confirmed),
            Ok(PortableHandoff {
                sync: InstallStepStatus::Completed,
                ..
            })
        ));
        assert_eq!(
            installer::compute_dir_tree_fingerprint(&copy).unwrap(),
            before
        );
    }
    let approved = try_sync("18.35363.2", Some("18.35363.3.0"), true).unwrap();
    assert_eq!(approved.sync, InstallStepStatus::Completed, "{approved:?}");
    assert_eq!(
        installer::archive::read_appx_manifest_version(&copy).as_deref(),
        Some("18.35363.3.0")
    );
    let installed = installer::compute_dir_tree_fingerprint(&copy).unwrap();
    for wrapper in ["18.35363.3.0", "18.35363.1.0"] {
        revision(wrapper);
        assert!(!matches!(
            try_sync("18.35363.2", Some(wrapper), true),
            Ok(PortableHandoff {
                sync: InstallStepStatus::Completed,
                ..
            })
        ));
        assert_eq!(
            installer::compute_dir_tree_fingerprint(&copy).unwrap(),
            installed
        );
    }
}

#[test]
fn claude_version_evidence_requires_the_reviewed_copy_to_still_exist_under_lock() {
    let (_temp, owner, source, copy) = published_version_fixture();
    let held = copy.with_file_name("moved");
    fs::rename(&copy, &held).unwrap();
    let previous = installer::compute_dir_tree_fingerprint(&held).unwrap();
    let revision = ClaudeSyncReview {
        application: Some("18.35363.2"),
        package: Some("18.35363.2.0"),
        revision: true,
    };
    assert!(owner
        .clone_or_sync_claude_portable(&source, Some(&copy), Some(revision), &Stopped)
        .is_err());
    assert!(!copy.exists());
    assert_eq!(
        installer::compute_dir_tree_fingerprint(&held).unwrap(),
        previous
    );
}
