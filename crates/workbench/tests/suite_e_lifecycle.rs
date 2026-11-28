//! Suite E-#2 full Codex portable lifecycle & Update -> Localize handoff tests in `workbench`:
//! - Fresh offline `.zip` install -> automatic registration -> localization (ASAR + EXE + `config.toml`)
//! - Upgrade to v2.0.0 with unverified signature -> pauses at `AwaitingBaselineConfirmation`,
//!   preserving old v1.0.0 `BackupSet`, then proceeds cleanly once user confirms
//! - Upgrade with verified official signature -> `VerifiedUpstreamUpgrade` auto-archives old
//!   `BackupSet` and auto-relocalizes smoothly
//! - Upgrade to incompatible v3.0.0 (ambiguous `enable_i18n`) -> preserves launchable upgraded client
//!   and reports `SkippedIncompatibleClient` cleanly with audit record
//! - Tiered L1+L2 uninstall -> removes managed app dir & backups while 100% preserving L4 user
//!   chats and custom `config.toml` settings, cleanly undoing `desktop.localeOverride`
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use adapter_codex::read_current_locale_override;
use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
use electron_state::{
    load_active_backup, CodeSignatureStatus, ConservativeDefaultSignatureVerifier,
    InstallBaselineState, SharedStateRoot, SignatureVerifier,
};
use installer::build_zip_from_files;
use workbench::audit_store::AuditStore;
use workbench::coordinator::{
    CodexArchiveInstallOptions, OperationCoordinator, RelocalizeHandoffStatus,
};
use workbench::path_guard::PathGuard;
use workbench::process_guard::ProcessProbe;
use workbench::UninstallSelection;

struct StaticProbe(Vec<String>);
impl ProcessProbe for StaticProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.clone())
    }
}

struct VerifiedOfficialSig;
impl SignatureVerifier for VerifiedOfficialSig {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        CodeSignatureStatus::VerifiedOfficial {
            publisher: "OpenAI Test Official".into(),
        }
    }
}

const VALID_CODEX_MAIN_JS: &str = r#"
const statsig = { get: (key, fallback) => fallback };
const i18nEnabled = statsig.get("enable_i18n", false);
const menuTemplate = [
  { label: "New Thread" },
  { label: "Open Folder..." },
  { label: "Quit Codex" },
];
"#;

const INCOMPATIBLE_CODEX_MAIN_JS: &str = r#"
const ambiguous = gate.check("enable_i18n", dynamicFlag());
const menuTemplate = [{ label: "New Thread" }];
"#;

fn build_codex_portable_zip(out_zip: &Path, version: &str, main_js: &str) {
    let tmp_stage = out_zip.with_extension("stage_tmp");
    let _ = fs::remove_dir_all(&tmp_stage);
    let asar_path = tmp_stage.join("resources").join("app.asar");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("codex-desktop", version)
        .add_text("dist/main.js", main_js)
        .add_text("dist/renderer.js", r#"export const title = "Settings";"#);
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    let asar_bytes = fs::read(&asar_path).unwrap();
    let exe_bytes = build_synthetic_electron_exe(&[("app.asar", &header_sha)]);
    let _ = fs::remove_dir_all(&tmp_stage);

    let mut files = BTreeMap::new();
    files.insert("Codex.exe".to_string(), exe_bytes);
    files.insert("resources/app.asar".to_string(), asar_bytes);
    let zip_bytes = build_zip_from_files(&files).unwrap();
    fs::write(out_zip, zip_bytes).unwrap();
}

#[test]
fn slice_1b_preflight_cancel_is_clean_and_publish_finishes_despite_late_and_stale_requests() {
    use std::sync::{Arc, Mutex};
    use workbench::{CancelOutcome, OperationPhase};
    let root = fresh_base("slice1b-cancel");
    let dest = root.join("apps").join("codex");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let archive = root.join("release.zip");
    build_codex_portable_zip(&archive, "1.0.0", VALID_CODEX_MAIN_JS);
    let paths = PathGuard::empty();
    paths.allow_root(dest.parent().unwrap()).unwrap();
    let coordinator = Arc::new(OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        paths,
        AuditStore::open(root.join("audit.jsonl")),
        "community",
    ));
    let install = || {
        coordinator.install_or_update_codex_portable_from_archive(
            &archive,
            &dest,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..Default::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &StaticProbe(vec![]),
        )
    };
    let weak = Arc::downgrade(&coordinator);
    let cancelled_id = Arc::new(Mutex::new(String::new()));
    let remember = cancelled_id.clone();
    coordinator
        .operation_tracker
        .set_progress_observer(move |event| {
            if event.phase == OperationPhase::Preparing && event.cancellable {
                *remember.lock().unwrap() = event.operation_id.clone();
                assert_eq!(
                    weak.upgrade()
                        .unwrap()
                        .operation_tracker
                        .cancel(&event.operation_id),
                    CancelOutcome::Accepted
                );
            }
        });
    assert_eq!(
        install().unwrap_err().code,
        workbench::ErrorCode::OperationCancelled
    );
    assert!(!dest.exists());
    assert!(!root.join("state/import-staging").exists());
    assert!(coordinator.list_managed_installations().unwrap().is_empty());
    assert!(coordinator.audit_store.list().unwrap().is_empty());

    let weak = Arc::downgrade(&coordinator);
    let phases = Arc::new(Mutex::new(Vec::new()));
    let seen = phases.clone();
    coordinator
        .operation_tracker
        .set_progress_observer(move |event| {
            if event.operation_kind != "codex-archive-install" {
                return;
            }
            let coord = weak.upgrade().unwrap();
            assert_eq!(
                coord
                    .operation_tracker
                    .cancel(&cancelled_id.lock().unwrap()),
                CancelOutcome::NotActive
            );
            if event.phase.is_point_of_no_return() {
                assert_eq!(
                    coord.operation_tracker.cancel(&event.operation_id),
                    CancelOutcome::PastBoundary
                );
                seen.lock().unwrap().push(event.phase);
            }
        });
    assert_eq!(install().unwrap().detected_version, "1.0.0");
    assert_eq!(
        *phases.lock().unwrap(),
        vec![OperationPhase::Committing, OperationPhase::Finishing]
    );
    assert_eq!(coordinator.list_managed_installations().unwrap().len(), 1);
    assert_eq!(
        coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-install")
            .count(),
        1
    );
}

fn fresh_base(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cca-suite-e2-{name}-{}-{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis() * 1_000_000)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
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
        "community",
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

/// Covers Codex M2.2-L Re-Audit P1-4 & P1-6:
/// A. ZIP install crashes at `AfterNewRenamedBeforeNewPublishedJournal`, original `.zip` is DELETED,
///    app restarts (`scan_all_apps`) and enters `execute_guarded_codex_localize` -> `dir-publish.json`
///    finalizes FIRST (1 managed record + 1 `app-install` audit with real version), then localize succeeds!
/// B. M1 restore crashes at `CrashPoint::AfterTerminalBeforeAudit` -> upgrade cleans up pending M1
///    terminal audit before mutating (zero lost M1 audits)!
/// C. Co-exist an M2.1 Store-cloned portable copy AND an M2.2-L ZIP install sharing `~/.codex/config.toml` ->
///    uninstalling the ZIP install preserves the Store portable copy's `desktop.localeOverride = "zh-CN"`!
#[test]
fn p1_4_and_p1_6_unified_recovery_without_zip_m1_terminal_wal_and_store_plus_zip_coexistence() {
    let base = fresh_base("unified_recovery");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let zip_v1 = downloads.join("codex-1.5.0.zip");
    let zip_v2 = downloads.join("codex-1.6.0.zip");
    build_codex_portable_zip(&zip_v1, "1.5.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_v2, "1.6.0", VALID_CODEX_MAIN_JS);

    let dest_zip = apps_dir.join("codex-zip");
    let probe = StaticProbe(vec![]);

    // --- Part A: Crash fresh ZIP publish right after rename BEFORE `NewPublished`, then DELETE ZIP! ---
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            "community",
        )
        .with_codex_config_path(cfg_path.clone());
        let err = coordinator
            .install_or_update_codex_portable_from_archive_with_fault(
                &zip_v1,
                &dest_zip,
                &CodexArchiveInstallOptions::default(),
                None,
                &ConservativeDefaultSignatureVerifier,
                &probe,
                workbench::DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
            )
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("AfterNewRenamedBeforeNewPublishedJournal"));
        assert!(dest_zip.is_dir());
    }

    // Delete original `.zip` completely before restarting!
    fs::remove_file(&zip_v1).unwrap();

    // Restart with fresh coordinator -> `scan_all_apps` discovers `dest_zip` via `dir-publish.json`!
    let fresh_guard = PathGuard::empty();
    fresh_guard.allow_root(&apps_dir).unwrap();
    fresh_guard.allow_root(&codex_home).unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        fresh_guard,
        AuditStore::open(audit_path.clone()),
        "community",
    )
    .with_codex_config_path(cfg_path.clone());

    let scan = workbench::scan::scan_all_apps(&coordinator, false).unwrap();
    let scanned_asar = PathBuf::from(
        scan.codex
            .asar_path
            .expect("scan must find crashed zip dir"),
    );
    let target = coordinator
        .resolve_install_target_from_asar("codex", &scanned_asar)
        .unwrap();

    // Enter localize from scanned result WITHOUT ever re-importing a ZIP!
    let loc = coordinator
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-loc-after-dir-pub-crash",
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(loc.i18n_gate.status, workbench::I18nGateStatus::Patched);

    let managed = coordinator.list_managed_installations().unwrap();
    assert_eq!(managed.len(), 1);
    assert_eq!(managed[0].version, "1.5.0");
    let zip_install_id = managed[0].install_id.clone();
    let app_install_audits: Vec<_> = coordinator
        .audit_store
        .list()
        .unwrap()
        .into_iter()
        .filter(|r| r.action == "app-install")
        .collect();
    assert_eq!(app_install_audits.len(), 1);
    assert!(app_install_audits[0].note.contains("1.5.0"));

    // --- Part B: Crash M1 restore at `AfterTerminalBeforeAudit` -> upgrade finalizes pending M1 audit first! ---
    let crash_m1 =
        tx_engine::fault_injection::with(workbench::CrashPoint::AfterTerminalBeforeAudit, || {
            coordinator.execute_guarded_codex_restore(
                &target,
                "tx-m1-pending-audit",
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
        })
        .unwrap_err();
    assert!(crash_m1.message.contains("AfterTerminalBeforeAudit"));
    assert_eq!(
        coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some("tx-m1-pending-audit"))
            .count(),
        0
    );

    // Upgrade to v1.6.0 MUST finalize `tx-m1-pending-audit` first instead of skipping it!
    let upg = coordinator
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &dest_zip,
            &CodexArchiveInstallOptions {
                auto_relocalize: true,
                accept_unverified_upgrade: true,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(upg.detected_version, "1.6.0");
    assert_eq!(
        coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some("tx-m1-pending-audit"))
            .count(),
        1,
        "pending M1 terminal audit MUST be finalized cleanly before upgrade proceeds!"
    );

    // --- Part C: Co-exist M2.1 Store-cloned portable copy & ZIP install -> uninstall ZIP keeps Store locale! ---
    let store_portable_dir = codex_home.join("zh-cn-patched");
    {
        let stage = base.join("store_src");
        let asar_path = stage.join("resources").join("app.asar");
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("codex-desktop", "1.6.0")
            .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let header_sha = builder.write_to_disk(&asar_path).unwrap();
        fs::write(
            stage.join("Codex.exe"),
            build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
        )
        .unwrap();
        fs::rename(&stage, &store_portable_dir).unwrap();
    }
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );

    let sel = UninstallSelection::default();
    let plan = coordinator
        .preview_managed_uninstall(&zip_install_id, &sel, &[], &[])
        .unwrap();
    coordinator
        .execute_managed_uninstall(&zip_install_id, &plan, &sel, &[], &[], &probe)
        .unwrap();

    // ZIP install is gone, BUT M2.1 Store portable copy still exists -> shared `desktop.localeOverride` MUST remain!
    assert!(!dest_zip.exists());
    assert!(store_portable_dir.is_dir());
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN"),
        "shared Codex config localeOverride must NOT be reverted while Store portable copy still exists!"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_a_workbench_upgrade_refuses_codex_home_same_root_and_nested() {
    let base = fresh_base("p1a_wb_upgrade");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    let zip_v2 = downloads.join("codex-2.0.0.zip");
    build_codex_portable_zip(&zip_v1, "1.0.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_v2, "2.0.0", VALID_CODEX_MAIN_JS);

    let dest = apps_dir.join("codex-portable");
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let probe = StaticProbe(vec![]);

    // 1. Fresh install v1.0.0 (initially without codex_home inside dest)
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            "community",
        );
        coordinator
            .install_or_update_codex_portable_from_archive(
                &zip_v1,
                &dest,
                &CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..CodexArchiveInstallOptions::default()
                },
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();
    }

    let orig_exe = fs::read(dest.join("Codex.exe")).unwrap();
    let orig_asar = fs::read(dest.join("resources/app.asar")).unwrap();

    // 2. Seed user config & chat DB directly inside `dest` (same root) AND inside `dest/user_home` (nested)
    let same_root_cfg = dest.join("config.toml");
    let nested_home = dest.join("user_home");
    fs::create_dir_all(&nested_home).unwrap();
    let nested_cfg = nested_home.join("config.toml");
    let nested_chats = nested_home.join("state_5.sqlite");
    fs::write(&same_root_cfg, b"model = \"same-root\"\n").unwrap();
    fs::write(&nested_cfg, b"model = \"nested\"\n").unwrap();
    fs::write(&nested_chats, b"NESTED-SQLITE-CHATS").unwrap();

    // 3. Upgrade with CODEX_HOME == dest MUST be refused
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            "community",
        )
        .with_codex_config_path(same_root_cfg.clone());
        let err = coordinator
            .install_or_update_codex_portable_from_archive(
                &zip_v2,
                &dest,
                &CodexArchiveInstallOptions::default(),
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap_err();
        assert!(err.to_string().contains("用户数据") || err.to_string().contains("重合"));
    }

    // 4. Upgrade with CODEX_HOME == dest/user_home (nested) MUST be refused
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir),
            guard,
            AuditStore::open(audit_path),
            "community",
        )
        .with_codex_config_path(nested_cfg.clone());
        let err = coordinator
            .install_or_update_codex_portable_from_archive(
                &zip_v2,
                &dest,
                &CodexArchiveInstallOptions::default(),
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap_err();
        assert!(err.to_string().contains("用户数据") || err.to_string().contains("重合"));
    }

    // Byte-for-byte check: old program, config, and chats all untouched!
    assert_eq!(fs::read(dest.join("Codex.exe")).unwrap(), orig_exe);
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        orig_asar
    );
    assert_eq!(
        fs::read(&same_root_cfg).unwrap(),
        b"model = \"same-root\"\n"
    );
    assert_eq!(fs::read(&nested_cfg).unwrap(), b"model = \"nested\"\n");
    assert_eq!(fs::read(&nested_chats).unwrap(), b"NESTED-SQLITE-CHATS");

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
            "community",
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
        "community",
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
fn p1_3_locale_revert_mid_wal_crash_recovers_without_false_conflict_or_orphan_patch() {
    let base = fresh_base("p1_3_locale_wal");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    // Seed original user config with `desktop.localeOverride = "en-US"` so reverting restores `"en-US"`.
    // Without WAL atomicity, crashing between writing `"en-US"` and deleting `LocaleFieldPatch` would
    // make retry misclassify `"en-US"` as user-modified conflict and leave `LocaleFieldPatch` orphaned!
    let cfg_path = codex_home.join("config.toml");
    fs::write(
        &cfg_path,
        "model = \"o3\"\n[desktop]\nlocaleOverride = \"en-US\"\n",
    )
    .unwrap();

    let zip_v1 = downloads.join("codex-1.3.0.zip");
    build_codex_portable_zip(&zip_v1, "1.3.0", VALID_CODEX_MAIN_JS);
    let dest = apps_dir.join("codex-locale-wal");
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
            "community",
        )
        .with_codex_config_path(cfg_path.clone())
    };

    let install_id;
    let plan;
    let patch_path;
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
        patch_path = coord.codex_locale_patch_path(&cfg_path).unwrap();
        assert!(patch_path.is_file());
        assert_eq!(
            read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
                .unwrap()
                .as_deref(),
            Some("zh-CN")
        );
        install_id = coord.list_managed_installations().unwrap()[0]
            .install_id
            .clone();
        plan = coord
            .preview_managed_uninstall(&install_id, &sel, &[], &[])
            .unwrap();

        // Inject crash RIGHT BETWEEN replacing `config.toml` (file 1) and deleting `LocaleFieldPatch` (file 2)!
        let err = coord
            .execute_managed_uninstall_with_faults(
                &install_id,
                &plan,
                &sel,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::None,
                workbench::CrashPoint::MidCommittingAfter(1),
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("MidCommittingAfter"),
            "expected MidCommittingAfter(1) crash in locale revert WAL, got: {err}"
        );
    }

    // Mid-crash state: config.toml was ALREADY reverted to "en-US", while `patch_path` STILL exists!
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    assert!(patch_path.is_file(), "patch file not deleted yet at crash");

    // Restart with fresh coordinator -> retry uninstall MUST recover the Committing locale-revert WAL
    // cleanly WITHOUT false conflict, leaving config="en-US", patch DELETED, record GONE, and 1 app-uninstall audit!
    let coord_retry = make_coord();
    assert_eq!(coord_retry.list_managed_installations().unwrap().len(), 1);
    let resumed_plan = coord_retry
        .preview_managed_uninstall(&install_id, &sel, &[], &[])
        .unwrap();
    assert!(resumed_plan.resuming_interrupted_tx);
    assert_eq!(resumed_plan.plan_digest, plan.plan_digest);

    coord_retry
        .execute_managed_uninstall(&install_id, &resumed_plan, &sel, &[], &[], &probe)
        .unwrap();

    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    assert!(
        !patch_path.exists(),
        "LocaleFieldPatch MUST be atomically deleted after WAL recovery (no orphaned patch!)"
    );
    assert!(coord_retry.list_managed_installations().unwrap().is_empty());
    assert_eq!(
        coord_retry
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-uninstall")
            .count(),
        1
    );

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
        "community",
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
                "community",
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
            "community",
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
fn p1_2_cross_install_handover_recovers_shared_locale_revert_wal_cleanly() {
    let base = fresh_base("p1_2_cross_wal");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(
        &cfg_path,
        "model = \"o3\"\n[desktop]\nlocaleOverride = \"en-US\"\n",
    )
    .unwrap();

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
            "community",
        )
        .with_codex_config_path(cfg_path.clone())
    };

    // --- Sub-case 1 (Codex exact scenario): A crashes mid-locale-revert -> B installs & localizes -> A retries ---
    let dest_a = apps_dir.join("codex-a");
    let dest_b = apps_dir.join("codex-b");
    let sel = UninstallSelection::default();
    let id_a;
    let patch_path;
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
        patch_path = coord.codex_locale_patch_path(&cfg_path).unwrap();
        id_a = coord.list_managed_installations().unwrap()[0]
            .install_id
            .clone();
        let plan_a = coord
            .preview_managed_uninstall(&id_a, &sel, &[], &[])
            .unwrap();

        // Crash A right after reverting config.toml to "en-US" and BEFORE deleting LocaleFieldPatch!
        let err = coord
            .execute_managed_uninstall_with_faults(
                &id_a,
                &plan_a,
                &sel,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::None,
                workbench::CrashPoint::MidCommittingAfter(1),
            )
            .unwrap_err();
        assert!(err.to_string().contains("MidCommittingAfter"));
    }

    // Confirm mid-crash state: config.toml="en-US", patch present, Committing WAL under CODEX_HOME!
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    assert!(patch_path.is_file());
    let shared_root = SharedStateRoot::with_base_dir(shared_dir.clone());
    let (_, cfg_state_dir) = shared_root.install_dir_for(&codex_home).unwrap();
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .any(|j| j.state == tx_engine::TxState::Committing
                && j.action == "uninstall-locale-revert")
    );

    // Now install & localize B (taking over shared CODEX_HOME!):
    // B MUST recover A's Committing WAL under CODEX_HOME FIRST so config.toml is back at "zh-CN",
    // NOT stuck at "en-US" with a dangling Committing WAL!
    let coord2 = make_coord();
    let res_b = coord2
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_b,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();
    assert_eq!(res_b.relocalize_status, RelocalizeHandoffStatus::Applied);
    assert_eq!(
        res_b.localize_result.as_ref().unwrap().locale_status,
        workbench::coordinator::CodexLocaleUpdateStatus::AlreadyApplied,
        "after recovering A's interrupted revert WAL, config.toml is zh-CN matching LocaleFieldPatch (no false user conflict!)"
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .all(|j| !j.state.is_unresolved()),
        "zero unresolved WAL journals may remain under CODEX_HOME after B takes over!"
    );

    // Retry A's uninstall -> completes cleanly while preserving B's "zh-CN" and LocaleFieldPatch!
    let resumed_plan_a = coord2
        .preview_managed_uninstall(&id_a, &sel, &[], &[])
        .unwrap();
    coord2
        .execute_managed_uninstall(&id_a, &resumed_plan_a, &sel, &[], &[], &probe)
        .unwrap();
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );
    assert!(patch_path.is_file());
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .all(|j| !j.state.is_unresolved())
    );

    // --- Sub-case 2: B crashes mid-locale-revert -> C installs with `auto_relocalize: false` -> B retries ---
    let id_b = coord2.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let plan_b = coord2
        .preview_managed_uninstall(&id_b, &sel, &[], &[])
        .unwrap();
    let err_b = coord2
        .execute_managed_uninstall_with_faults(
            &id_b,
            &plan_b,
            &sel,
            &[],
            &[],
            &probe,
            workbench::UninstallFault::None,
            workbench::CrashPoint::MidCommittingAfter(1),
        )
        .unwrap_err();
    assert!(err_b.message.contains("MidCommittingAfter"));

    // Install C WITHOUT auto_relocalize (so C never reads/modifies config.toml)
    let dest_c = apps_dir.join("codex-c");
    coord2
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_c,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();

    // Retry B's uninstall -> even though C exists, B MUST still reconcile the interrupted
    // `uninstall-locale-revert` WAL under CODEX_HOME instead of leaving it in `Committing`!
    let resumed_plan_b = coord2
        .preview_managed_uninstall(&id_b, &sel, &[], &[])
        .unwrap();
    coord2
        .execute_managed_uninstall(&id_b, &resumed_plan_b, &sel, &[], &[], &probe)
        .unwrap();
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .all(|j| !j.state.is_unresolved()),
        "retrying B while C exists must still reconcile interrupted shared-config WAL!"
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );

    // Finally uninstalling C (the last copy) cleanly reverts config.toml back to "en-US" and deletes LocaleFieldPatch!
    let id_c = coord2.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let plan_c = coord2
        .preview_managed_uninstall(&id_c, &sel, &[], &[])
        .unwrap();
    coord2
        .execute_managed_uninstall(&id_c, &plan_c, &sel, &[], &[], &probe)
        .unwrap();
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("en-US")
    );
    assert!(!patch_path.exists());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_1_running_codex_process_blocks_localize_without_mutating_shared_config_or_committing_wal() {
    let base = fresh_base("p1_1_proc_before_wal");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(
        &cfg_path,
        "model = \"o3\"\n[desktop]\nlocaleOverride = \"en-US\"\n",
    )
    .unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    build_codex_portable_zip(&zip_v1, "1.0.0", VALID_CODEX_MAIN_JS);

    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let idle_probe = StaticProbe(vec![]);
    let running_probe = StaticProbe(vec!["Codex.exe".into()]);

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        guard,
        AuditStore::open(audit_path),
        "community",
    )
    .with_codex_config_path(cfg_path.clone());

    let dest_a = apps_dir.join("codex-a");
    let dest_b = apps_dir.join("codex-b");
    let sel = UninstallSelection::default();

    // 1. Install & localize A, then crash A's uninstall mid-`uninstall-locale-revert` WAL!
    coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_a,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    let patch_path = coord.codex_locale_patch_path(&cfg_path).unwrap();
    let id_a = coord.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let plan_a = coord
        .preview_managed_uninstall(&id_a, &sel, &[], &[])
        .unwrap();
    let crash = coord
        .execute_managed_uninstall_with_faults(
            &id_a,
            &plan_a,
            &sel,
            &[],
            &[],
            &idle_probe,
            workbench::UninstallFault::None,
            workbench::CrashPoint::MidCommittingAfter(1),
        )
        .unwrap_err();
    assert!(crash.message.contains("MidCommittingAfter"));

    // 2. Install B without auto_relocalize so A's `Committing` WAL stays intact under `CODEX_HOME`
    let install_b = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_b,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    let target_b = coord
        .resolve_install_target_from_asar("codex", Path::new(&install_b.asar_path))
        .unwrap();

    let cfg_bytes_before = fs::read(&cfg_path).unwrap();
    let patch_bytes_before = fs::read(&patch_path).unwrap();
    let shared_root = SharedStateRoot::with_base_dir(shared_dir);
    let (_, cfg_state_dir) = shared_root.install_dir_for(&codex_home).unwrap();
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .any(|j| j.state == tx_engine::TxState::Committing
                && j.action == "uninstall-locale-revert")
    );

    // 3. While `Codex.exe` is RUNNING, call B's normal localize entry -> MUST reject BEFORE
    //    rolling back WAL or mutating `config.toml`!
    let proc_err = coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-b-running-blocked",
            &ConservativeDefaultSignatureVerifier,
            &running_probe,
        )
        .unwrap_err();
    assert!(
        proc_err.message.contains("Codex")
            || proc_err.message.contains("退出")
            || proc_err.message.contains("运行"),
        "expected running-process guidance, got: {proc_err}"
    );
    assert_eq!(
        fs::read(&cfg_path).unwrap(),
        cfg_bytes_before,
        "config.toml MUST NOT be modified while Codex.exe is running!"
    );
    assert_eq!(
        fs::read(&patch_path).unwrap(),
        patch_bytes_before,
        "LocaleFieldPatch MUST NOT be modified while Codex.exe is running!"
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .any(|j| j.state == tx_engine::TxState::Committing
                && j.action == "uninstall-locale-revert"),
        "Committing WAL MUST remain Committing when request is rejected by ProcessGuard!"
    );

    // 4. Once Codex exits, B's localize recovers the WAL cleanly and restores "zh-CN"!
    let loc_ok = coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-b-idle-ok",
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    assert_eq!(
        loc_ok.locale_status,
        workbench::coordinator::CodexLocaleUpdateStatus::AlreadyApplied
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .iter()
            .all(|j| !j.state.is_unresolved())
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn p1_2_explicit_install_id_reuse_across_roots_rejected_and_inventory_checks_root_and_id() {
    let base = fresh_base("p1_2_explicit_id");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let chat_db = codex_home.join("state_5.sqlite");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    fs::write(&chat_db, b"EXPLICIT-ID-CHATS").unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    build_codex_portable_zip(&zip_v1, "1.0.0", VALID_CODEX_MAIN_JS);

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(cfg_path);

    let probe = StaticProbe(vec![]);
    let dest_a = apps_dir.join("codex-a");
    let custom_b = codex_home.join("custom-b");

    // 1. Install A with explicit `install_id = "shared-id"`
    coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &dest_a,
            &CodexArchiveInstallOptions {
                install_id: Some("shared-id".into()),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap();

    // 2. Attempting to install B at a DIFFERENT physical root reusing `"shared-id"` MUST be rejected!
    let reuse_err = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &custom_b,
            &CodexArchiveInstallOptions {
                install_id: Some("shared-id".into()),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap_err();
    assert_eq!(reuse_err.code, workbench::ErrorCode::InstallIdConflict);
    assert!(
        reuse_err.message.contains("已绑定到其他安装目录") || reuse_err.message.contains("复用"),
        "reusing registered install_id on a different root must be rejected, got: {reuse_err}"
    );
    assert!(!custom_b.exists());

    // 3. Defense-in-depth: even if a synthetic `dir-publish.json` for `custom_b` carries `"shared-id"`,
    //    `other_known_install_roots` checks BOTH `install_id` AND physical root so A's L4 preview & execute
    //    STILL block deletion of `codex_home`!
    fs::create_dir_all(&custom_b).unwrap();
    fs::write(custom_b.join("Codex.exe"), b"B-EXE").unwrap();
    let (_, b_state_dir) = coord.shared_state.install_dir_for(&custom_b).unwrap();
    fs::create_dir_all(&b_state_dir).unwrap();
    let synthetic_jrn = installer::DirPublishJournal {
        schema_version: 1,
        tx_id: "synth-b".into(),
        install_id: "shared-id".into(),
        app_id: "codex".into(),
        version: "1.0.0".into(),
        artifact_sha256: "a".repeat(64),
        provenance: workbench::ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1,
            manifest_sha256: "a".repeat(64),
        },
        phase: installer::DirPublishPhase::NewPublished,
        dest_root: custom_b.display().to_string(),
        staging_dir: custom_b.with_extension("new").display().to_string(),
        old_backup_dir: custom_b.with_extension("old").display().to_string(),
        had_previous_install: false,
        previous_old_fingerprint: None,
        expected_new_fingerprint: Some("b".repeat(64)),
        record_persisted: false,
        audit_committed: false,
        preserved_user_files_dir: None,
    };
    fs::write(
        b_state_dir.join("dir-publish.json"),
        serde_json::to_vec_pretty(&synthetic_jrn).unwrap(),
    )
    .unwrap();

    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let preview_err = coord
        .preview_managed_uninstall("shared-id", &l4_sel, &[], &[])
        .unwrap_err();
    assert!(
        preview_err.message.contains("并存安装") || preview_err.message.contains("包含另一处"),
        "inventory must compare BOTH install_id and physical root, got: {preview_err}"
    );
    assert!(custom_b.join("Codex.exe").is_file());
    assert_eq!(fs::read(&chat_db).unwrap(), b"EXPLICIT-ID-CHATS");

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
            "community",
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

#[test]
fn p1_reverse_order_publish_recovery_rejects_install_id_rebind_and_preserves_a_and_b_journal() {
    let base = fresh_base("p1_reverse_id_rebind");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    let zip_b = downloads.join("codex-2.0.0.zip");
    let zip_a = downloads.join("codex-1.0.0.zip");
    build_codex_portable_zip(&zip_b, "2.0.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_a, "1.0.0", VALID_CODEX_MAIN_JS);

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
            "community",
        )
        .with_codex_config_path(cfg_path.clone())
    };

    let dest_b = apps_dir.join("codex-b");
    let dest_a = apps_dir.join("codex-a");
    let b_marker_path;
    let b_marker_bytes_before;
    let b_asar_bytes_before;
    let a_record_before;

    // 1. B 2.0 publishes into `dest_b` with explicit `install_id = "shared-id"` and crashes
    //    AFTER directory rename and BEFORE managed registration & audit!
    {
        let coord = make_coord();
        let crash_err = coord
            .install_or_update_codex_portable_from_archive_with_fault(
                &zip_b,
                &dest_b,
                &CodexArchiveInstallOptions {
                    install_id: Some("shared-id".into()),
                    auto_relocalize: false,
                    ..CodexArchiveInstallOptions::default()
                },
                None,
                &ConservativeDefaultSignatureVerifier,
                &probe,
                installer::DirPublishFault::AfterNewPublishedBeforeAudit,
            )
            .unwrap_err();
        assert!(crash_err.message.contains("AfterNewPublishedBeforeAudit"));
        assert!(
            coord.list_managed_installations().unwrap().is_empty(),
            "B crashed before registration so managed registry must still be empty"
        );
        assert!(dest_b.join("Codex.exe").is_file());
        let (_, b_state_dir) = coord.shared_state.install_dir_for(&dest_b).unwrap();
        b_marker_path = b_state_dir.join("dir-publish.json");
        assert!(b_marker_path.is_file());
        b_marker_bytes_before = fs::read(&b_marker_path).unwrap();
        b_asar_bytes_before = fs::read(dest_b.join("resources").join("app.asar")).unwrap();

        // 2. A 1.0 installs at a DIFFERENT root `dest_a` using the SAME explicit `install_id = "shared-id"`.
        coord
            .install_or_update_codex_portable_from_archive(
                &zip_a,
                &dest_a,
                &CodexArchiveInstallOptions {
                    install_id: Some("shared-id".into()),
                    auto_relocalize: false,
                    ..CodexArchiveInstallOptions::default()
                },
                &ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();
        let managed = coord.list_managed_installations().unwrap();
        assert_eq!(managed.len(), 1);
        a_record_before = managed[0].clone();
        assert_eq!(a_record_before.install_id, "shared-id");
        assert_eq!(a_record_before.version, "1.0.0");
        assert_eq!(
            tx_engine::checked_path(&a_record_before.install_root).unwrap(),
            tx_engine::checked_path(&dest_a).unwrap()
        );
    }

    // 3. Restart -> scan -> invoke the normal desktop localize entry for B!
    //    Recovery MUST verify `(install_id, physical_root)` under `managed-installs.lock` and
    //    REJECT rebinding `"shared-id"` from A to B while preserving A's registration & B's journal!
    let coord_restarted = make_coord();
    let scan_report = workbench::scan::scan_all_apps(&coord_restarted, false).unwrap();
    assert!(scan_report.codex.detected);
    let b_asar = dest_b.join("resources").join("app.asar");
    let target_b = coord_restarted
        .resolve_install_target_from_asar("codex", &b_asar)
        .expect("restart scan must authorize pending dir-publish target B");

    let recover_err = coord_restarted
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "loc-b-after-a-bound",
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap_err();
    assert_eq!(recover_err.code, workbench::ErrorCode::InstallIdConflict);
    assert!(
        recover_err.message.contains("已绑定到其他安装目录") || recover_err.message.contains("复用"),
        "B publish recovery must reject cross-root install_id rebind under registry lock, got: {recover_err}"
    );

    // 4. Verify A's registration is 100% preserved, B's recovery journal is untouched, B was NOT
    //    localized, and zero bogus `app-install` audit was written for B!
    let managed_after = coord_restarted.list_managed_installations().unwrap();
    assert_eq!(
        managed_after.len(),
        1,
        "A must remain the sole managed record"
    );
    assert_eq!(
        managed_after[0], a_record_before,
        "A's ManagedInstallRecord must be completely untouched"
    );
    assert!(dest_a.join("Codex.exe").is_file());
    assert!(
        b_marker_path.is_file(),
        "B's dir-publish.json recovery journal MUST be preserved on ID binding conflict"
    );
    assert_eq!(
        fs::read(&b_marker_path).unwrap(),
        b_marker_bytes_before,
        "B's dir-publish.json must remain untouched (record_persisted=false, audit_committed=false)"
    );
    assert_eq!(
        fs::read(&b_asar).unwrap(),
        b_asar_bytes_before,
        "B's app.asar must NOT be modified when publish recovery is rejected"
    );
    assert_eq!(
        coord_restarted
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "app-install")
            .count(),
        1,
        "only A's app-install audit may exist; B's conflicted recovery must NOT write audit"
    );

    // 5. Retrying the public archive install entry on B must ALSO reject and preserve A + B's journal!
    let retry_err = coord_restarted
        .install_or_update_codex_portable_from_archive(
            &zip_b,
            &dest_b,
            &CodexArchiveInstallOptions {
                install_id: Some("shared-id".into()),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &probe,
        )
        .unwrap_err();
    assert!(
        retry_err.message.contains("已绑定到其他安装目录") || retry_err.message.contains("复用"),
        "retrying B archive install must also reject cross-root install_id rebind, got: {retry_err}"
    );
    assert_eq!(
        coord_restarted.list_managed_installations().unwrap(),
        vec![a_record_before]
    );
    assert!(b_marker_path.is_file());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_portable_clone_writes_owned_files_and_launch_spawner_enforces_isolation_and_audit() {
    let base = fresh_base("m2_2h_clone_launch");
    let msix_src = base.join("msix_source");
    let msix_app = msix_src.join("app");
    let portable_dest = base.join("portable_out");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    // Build a synthetic Codex 26.915+ MSIX source (`app/ChatGPT.exe` + `codexWindowsAppContainedCore: "1"` + `resources/codex.exe`).
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"name":"codex-desktop","version":"26.915.31029","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
    let header_sha = builder
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();
    fs::write(
        msix_app.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&msix_src).unwrap();
    guard.allow_root(&portable_dest).unwrap();
    guard.allow_root(&codex_home).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(cfg_path);

    let probe = StaticProbe(vec![]);
    let report = coord
        .prepare_codex_portable_copy(&msix_src, &portable_dest, &probe)
        .unwrap();
    assert_eq!(report.app_version, "26.915.31029");
    assert_eq!(report.copied_file_count, 3);

    // 1. MSIX portable clone MUST write authoritative `cca-owned-files.txt`!
    let owned_manifest =
        fs::read_to_string(portable_dest.join(workbench::OWNED_FILES_MANIFEST_NAME)).unwrap();
    assert!(owned_manifest.contains("ChatGPT.exe"));
    assert!(owned_manifest.contains("resources/app.asar"));
    assert!(owned_manifest.contains("resources/codex.exe"));
    assert!(owned_manifest.contains(workbench::OWNED_FILES_MANIFEST_NAME));

    // 2. Safe portable launch enforces child-only env isolation & logs `launch-portable` audit!
    let mut captured_program: Option<PathBuf> = None;
    let mut captured_sparkle: Option<String> = None;
    let mut captured_cli: Option<PathBuf> = None;
    let mut removed_reg_core = false;

    let spec = coord
        .launch_codex_portable_with_spawner(&portable_dest, |cmd| {
            captured_program = Some(PathBuf::from(cmd.get_program()));
            for (k, v) in cmd.get_envs() {
                if k == "CODEX_SPARKLE_ENABLED" {
                    captured_sparkle = v.map(|s| s.to_string_lossy().into_owned());
                }
                if k == "CODEX_CLI_PATH" {
                    captured_cli = v.map(PathBuf::from);
                }
                if k == "CODEX_WINDOWS_REGISTERED_CORE" && v.is_none() {
                    removed_reg_core = true;
                }
            }
            Ok(())
        })
        .unwrap();

    assert!(spec.requires_bundled_cli);
    assert!(spec.disable_sparkle);
    assert_eq!(
        captured_program.unwrap().canonicalize().unwrap(),
        portable_dest.join("ChatGPT.exe").canonicalize().unwrap()
    );
    assert_eq!(captured_sparkle.as_deref(), Some("false"));
    assert!(removed_reg_core);
    if !spec.uses_user_cli_override {
        assert_eq!(
            captured_cli.unwrap().canonicalize().unwrap(),
            portable_dest
                .join("resources")
                .join("codex.exe")
                .canonicalize()
                .unwrap()
        );
    }
    assert!(coord
        .audit_store
        .list()
        .unwrap()
        .iter()
        .any(|r| r.action == "launch-portable" && r.app == "codex"));

    let _ = fs::remove_dir_all(&base);
}

fn encode_base64_for_blockmap(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn build_appx_blockmap_xml(rel_name: &str, bytes: &[u8]) -> String {
    let mut blocks = String::new();
    for chunk in bytes.chunks(65_536) {
        let hex = asar_core::sha256_hex(chunk);
        let raw: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let b64 = encode_base64_for_blockmap(&raw);
        blocks.push_str(&format!(
            "    <Block Hash=\"{b64}\" Size=\"{}\"/>\n",
            chunk.len()
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<BlockMap xmlns="http://schemas.microsoft.com/appx/2010/blockmap" HashMethod="http://www.w3.org/2001/04/xmlenc#sha256">
  <File Name="{rel_name}" Size="{}" LfhSize="171">
{blocks}  </File>
</BlockMap>
"#,
        bytes.len()
    )
}

#[test]
fn m2_2h_official_store_dual_exe_blockmap_clone_localize_launch_upgrade_and_chatgpt_guard() {
    use workbench::process_guard::ActiveProcessInfo;

    struct PathAwareProbe(Vec<ActiveProcessInfo>);
    impl ProcessProbe for PathAwareProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(self.0.iter().map(|p| p.name.clone()).collect())
        }
        fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
            Ok(self.0.clone())
        }
    }

    let base = fresh_base("m2_2h_store_full");
    let msix_src = base.join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
    let msix_app = msix_src.join("app");
    let portable_dest = base.join("portable_codex");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    // 1. Construct realistic official Store MSIX layout:
    //    - `AppxManifest.xml` declaring `Executable="app/ChatGPT.exe"`
    //    - BOTH real `app/ChatGPT.exe` (with embedded ASAR hash) AND 20 KB stub `app/Codex.exe` (NO hash)
    //    - Store-resigned `bindings.node` PE binary larger than ASAR's `meta.size`, verified by `AppxBlockMap.xml`
    let mut orig_bindings = b"MZ\x90\x00".to_vec();
    orig_bindings.resize(70_000, 0x41);
    let mut store_resigned_bindings = orig_bindings.clone();
    store_resigned_bindings.extend_from_slice(&vec![0x5A; 15_664]); // Simulates Store Authenticode signature growth

    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"name":"openai-codex-electron","version":"26.1120.41243","productName":"Codex","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
        .add_unpacked_file("node_modules/native/bindings.node", orig_bindings);
    let header_sha = builder
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();

    // Overwrite unpacked bindings.node with Store-resigned PE binary & write matching AppxBlockMap.xml
    let bindings_disk_path = msix_app
        .join("resources")
        .join("app.asar.unpacked")
        .join("node_modules")
        .join("native")
        .join("bindings.node");
    fs::write(&bindings_disk_path, &store_resigned_bindings).unwrap();
    fs::write(
        msix_src.join("AppxBlockMap.xml"),
        build_appx_blockmap_xml(
            r"app\resources\app.asar.unpacked\node_modules\native\bindings.node",
            &store_resigned_bindings,
        ),
    )
    .unwrap();
    fs::write(
        msix_src.join("AppxManifest.xml"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">
  <Identity Name="OpenAI.Codex" Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" Version="26.1120.5083.0" ProcessorArchitecture="x64"/>
  <Applications>
    <Application Id="App" Executable="app/ChatGPT.exe" EntryPoint="Windows.FullTrustApplication" />
  </Applications>
</Package>"#,
    )
    .unwrap();

    fs::write(
        msix_app.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();
    // Auxiliary 20 KB stub `Codex.exe` (no ASAR hash) must NEVER be selected over `ChatGPT.exe`!
    fs::write(msix_app.join("Codex.exe"), vec![b'S'; 20_272]).unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&msix_src).unwrap();
    guard.allow_root(&portable_dest).unwrap();
    guard.allow_root(&codex_home).unwrap();
    guard.allow_root(&base).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();

    let guard_unverified = PathGuard::empty();
    guard_unverified.allow_root(&msix_src).unwrap();
    guard_unverified.allow_root(&portable_dest).unwrap();
    guard_unverified.allow_root(&codex_home).unwrap();
    guard_unverified.allow_root(&base).unwrap();
    guard_unverified
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();
    let coord_unverified = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_unverified")),
        guard_unverified,
        AuditStore::open(base.join("audit_unverified.jsonl")),
        "community",
    )
    .with_codex_config_path(cfg_path.clone());

    let stopped = StaticProbe(vec![]);

    // 1b. P1-2 negative check: untrusted/unsigned directory with Store-resigned `bindings.node`
    //     and `AppxBlockMap.xml` MUST be rejected — `AppxBlockMap.xml` is NEVER trusted without
    //     verified official Store provenance!
    let unverified_err = coord_unverified
        .prepare_codex_portable_copy(&msix_src, &base.join("unverified_out"), &stopped)
        .unwrap_err();
    assert!(
        unverified_err.message.contains("unpacked")
            || unverified_err.message.contains("长度不一致")
            || unverified_err.message.contains("完整性")
            || unverified_err.message.contains("签名"),
        "unverified Store source with oversized bindings.node must be rejected, got: {unverified_err}"
    );
    assert!(!base.join("unverified_out").exists());

    // 1c. P1-2 negative check: plain ZIP smuggling `AppxBlockMap.xml` + oversized `bindings.node`
    //     MUST also be rejected!
    let smuggled_zip = base.join("smuggled-blockmap.zip");
    {
        let mut files = BTreeMap::new();
        files.insert(
            "ChatGPT.exe".to_string(),
            fs::read(msix_app.join("ChatGPT.exe")).unwrap(),
        );
        files.insert(
            "resources/app.asar".to_string(),
            fs::read(msix_app.join("resources").join("app.asar")).unwrap(),
        );
        files.insert(
            "resources/codex.exe".to_string(),
            fs::read(msix_app.join("resources").join("codex.exe")).unwrap(),
        );
        files.insert(
            "resources/app.asar.unpacked/node_modules/native/bindings.node".to_string(),
            store_resigned_bindings.clone(),
        );
        files.insert(
            "AppxBlockMap.xml".to_string(),
            build_appx_blockmap_xml(
                r"resources\app.asar.unpacked\node_modules\native\bindings.node",
                &store_resigned_bindings,
            )
            .into_bytes(),
        );
        fs::write(&smuggled_zip, build_zip_from_files(&files).unwrap()).unwrap();
    }
    let smuggled_err = coord_unverified
        .install_or_update_codex_portable_from_archive(
            &smuggled_zip,
            &base.join("smuggled_zip_out"),
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        smuggled_err.message.contains("unpacked")
            || smuggled_err.message.contains("长度不一致")
            || smuggled_err.message.contains("校验"),
        "plain ZIP smuggling AppxBlockMap.xml must be rejected, got: {smuggled_err}"
    );
    assert!(!base.join("smuggled_zip_out").exists());

    // 1d. P2-1 negative check: Store source declaring `codexWindowsAppContainedCore: "1"` WITHOUT
    //     bundled `resources/codex.exe` MUST fail during clone BEFORE creating dest_root or ManagedInstallRecord!
    let broken_clone_src = base.join("broken_contained_core_src");
    fs::create_dir_all(broken_clone_src.join("app").join("resources")).unwrap();
    {
        let mut bc = AsarFixtureBuilder::new();
        bc.add_text(
            "package.json",
            r#"{"name":"openai-codex-electron","version":"26.1120.41243","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let bh = bc
            .write_to_disk(
                &broken_clone_src
                    .join("app")
                    .join("resources")
                    .join("app.asar"),
            )
            .unwrap();
        fs::write(
            broken_clone_src.join("app").join("ChatGPT.exe"),
            build_synthetic_electron_exe(&[("app.asar", &bh)]),
        )
        .unwrap();
        // Deliberately omit `app/resources/codex.exe`!
    }
    let broken_clone_dest = base.join("broken_clone_dest");
    let broken_guard = PathGuard::empty();
    broken_guard.allow_root(&base).unwrap();
    broken_guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: broken_clone_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();
    let broken_coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_broken_clone")),
        broken_guard,
        AuditStore::open(base.join("audit_broken_clone.jsonl")),
        "community",
    )
    .with_codex_config_path(cfg_path.clone());
    let broken_clone_err = broken_coord
        .prepare_codex_portable_copy(&broken_clone_src, &broken_clone_dest, &stopped)
        .unwrap_err();
    assert!(
        broken_clone_err.message.contains("codex.exe")
            || broken_clone_err.message.contains("无法启动")
            || broken_clone_err.message.contains("CLI"),
        "cloning containedCore source without bundled codex.exe must fail, got: {broken_clone_err}"
    );
    assert!(!broken_clone_dest.exists());
    assert!(broken_coord
        .list_managed_installations()
        .unwrap()
        .is_empty());

    // 1e. H-P1-3 negative check: a signed EXE alone (`verify_installation` == VerifiedOfficial,
    //     `verify_store_package_provenance` == UnsignedOrUnverified) sitting next to arbitrary
    //     `AppxManifest.xml` + `AppxBlockMap.xml` MUST NOT authorize Store BlockMap verification!
    struct SignedExeOnlySig;
    impl electron_state::SignatureVerifier for SignedExeOnlySig {
        fn verify_installation(
            &self,
            _install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            electron_state::CodeSignatureStatus::VerifiedOfficial {
                publisher: "OpenAI OpCo, LLC (EXE only)".into(),
            }
        }
    }
    let guard_exe_only = PathGuard::empty();
    guard_exe_only.allow_root(&base).unwrap();
    guard_exe_only
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();
    let coord_exe_only = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_exe_only")),
        guard_exe_only,
        AuditStore::open(base.join("audit_exe_only.jsonl")),
        "community",
    )
    .with_codex_config_path(cfg_path.clone())
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("codex", std::sync::Arc::new(SignedExeOnlySig)),
    );
    let exe_only_err = coord_exe_only
        .prepare_codex_portable_copy(&msix_src, &base.join("exe_only_out"), &stopped)
        .unwrap_err();
    assert!(
        exe_only_err.message.contains("unpacked")
            || exe_only_err.message.contains("长度不一致")
            || exe_only_err.message.contains("完整性"),
        "signed EXE alone without package-level Store provenance must reject BlockMap, got: {exe_only_err}"
    );
    assert!(!base.join("exe_only_out").exists());

    // Now configure an official package-level Store verifier for `msix_src`!
    struct VerifiedOfficialStoreSig {
        trusted_source: PathBuf,
    }
    impl electron_state::SignatureVerifier for VerifiedOfficialStoreSig {
        fn verify_installation(
            &self,
            install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            if fs::canonicalize(install_root).ok() == fs::canonicalize(&self.trusted_source).ok() {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }

        fn verify_store_package_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && fs::canonicalize(package_root).ok()
                    == fs::canonicalize(&self.trusted_source).ok()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official (CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B)"
                        .into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }
    let sig_registry = workbench::SignatureVerifierRegistry::conservative().with_verifier_override(
        "codex",
        std::sync::Arc::new(VerifiedOfficialStoreSig {
            trusted_source: msix_src.clone(),
        }),
    );

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(cfg_path)
    .with_signature_verifiers(sig_registry);

    // 2. Verified Store clone succeeds, selects `ChatGPT.exe`, copies `AppxBlockMap.xml`,
    //    records out-of-band `store-provenance.json`, AND registers ManagedInstallRecord!
    let report = coord
        .prepare_codex_portable_copy(&msix_src, &portable_dest, &stopped)
        .unwrap();
    assert_eq!(report.app_version, "26.1120.41243");
    assert!(
        report.exe_path.as_deref().unwrap().ends_with("ChatGPT.exe"),
        "expected ChatGPT.exe, got {:?}",
        report.exe_path
    );
    assert!(portable_dest.join("AppxBlockMap.xml").is_file());
    let (_, dest_state_dir) = coord.shared_state.install_dir_for(&portable_dest).unwrap();
    assert!(
        electron_state::store_provenance_path_for_state_dir(&dest_state_dir).is_file(),
        "Store clone must persist out-of-band store-provenance.json under shared state"
    );
    let managed_after_clone = coord.list_managed_installations().unwrap();
    assert_eq!(managed_after_clone.len(), 1);
    let clone_install_id = managed_after_clone[0].install_id.clone();

    // 3. Target-scoped ProcessGuard: standalone ChatGPT.exe elsewhere must NOT block;
    //    Codex's own `portable_dest/ChatGPT.exe` MUST block!
    let target = coord
        .resolve_install_target_from_asar(
            "codex",
            &portable_dest.join("resources").join("app.asar"),
        )
        .unwrap();
    let standalone_probe = PathAwareProbe(vec![ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(base.join("OtherChatGPT").join("ChatGPT.exe")),
    }]);
    let codex_running_probe = PathAwareProbe(vec![ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(portable_dest.join("ChatGPT.exe")),
    }]);

    let blocked_err = coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-blocked-by-own-chatgpt",
            &ConservativeDefaultSignatureVerifier,
            &codex_running_probe,
        )
        .unwrap_err();
    assert!(
        blocked_err.message.contains("ChatGPT.exe"),
        "got: {blocked_err}"
    );

    // Standalone ChatGPT elsewhere does NOT block, AND provenance-verified AppxBlockMap.xml lets
    // Store-resigned bindings.node pass baseline verification cleanly!
    let loc = coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-store-clone-loc",
            &ConservativeDefaultSignatureVerifier,
            &standalone_probe,
        )
        .unwrap();
    assert_eq!(loc.menu_stats.replaced_count, 3);

    // 3b. P1-2 tamper check: modifying `AppxBlockMap.xml` inside `portable_dest` MUST fail closed!
    let orig_blockmap_bytes = fs::read(portable_dest.join("AppxBlockMap.xml")).unwrap();
    let mut tampered_blockmap = orig_blockmap_bytes.clone();
    tampered_blockmap.extend_from_slice(b"<!-- tampered -->");
    fs::write(portable_dest.join("AppxBlockMap.xml"), &tampered_blockmap).unwrap();
    let tampered_cls = coord
        .inspect_baseline(&target, &ConservativeDefaultSignatureVerifier)
        .unwrap();
    assert_eq!(
        tampered_cls.state,
        electron_state::InstallBaselineState::UnknownModified,
        "tampering AppxBlockMap.xml against store-provenance.json must fail closed: {:?}",
        tampered_cls
    );
    fs::write(portable_dest.join("AppxBlockMap.xml"), &orig_blockmap_bytes).unwrap();
    let restored_cls = coord
        .inspect_baseline(&target, &ConservativeDefaultSignatureVerifier)
        .unwrap();
    assert_eq!(
        restored_cls.state,
        electron_state::InstallBaselineState::PatchedByCca
    );

    // 4. Safe launch plan resolves `ChatGPT.exe` + bundled `resources/codex.exe`!
    let launch_spec = coord.plan_codex_portable_launch(&portable_dest).unwrap();
    assert_eq!(
        launch_spec.exe_path.canonicalize().unwrap(),
        portable_dest.join("ChatGPT.exe").canonicalize().unwrap()
    );
    assert!(launch_spec.requires_bundled_cli);

    // 4b. H-P1-1 regression: if the registered `ChatGPT.exe` disappears while auxiliary stub `Codex.exe`
    //     is still present, BOTH direct `plan_codex_portable_launch` AND `plan_codex_portable_launch`
    //     AFTER running desktop startup `scan_all_apps(false)` MUST FAIL CLOSED (NEVER return `Ok(Codex.exe)`)!
    let moved_chatgpt = base.join("ChatGPT.exe.moved_away");
    fs::rename(portable_dest.join("ChatGPT.exe"), &moved_chatgpt).unwrap();
    assert!(portable_dest.join("Codex.exe").is_file());
    let missing_gui_err = coord
        .plan_codex_portable_launch(&portable_dest)
        .unwrap_err();
    assert!(
        missing_gui_err.message.contains("已登记")
            || missing_gui_err.message.contains("ChatGPT.exe")
            || missing_gui_err.message.contains("重新克隆"),
        "missing registered GUI must fail closed instead of falling back to Codex.exe, got: {missing_gui_err}"
    );
    let scan_after_move = workbench::scan::scan_all_apps(&coord, false).unwrap();
    assert!(
        scan_after_move
            .codex
            .exe_path
            .as_deref()
            .is_some_and(|p| p.ends_with("ChatGPT.exe")),
        "scan_all_apps(false) must preserve registered ChatGPT.exe conflict instead of falling back to Codex.exe: {:?}",
        scan_after_move.codex.exe_path
    );
    let missing_gui_after_scan_err = coord
        .plan_codex_portable_launch(&portable_dest)
        .unwrap_err();
    assert!(
        missing_gui_after_scan_err.message.contains("已登记")
            || missing_gui_after_scan_err.message.contains("ChatGPT.exe"),
        "plan_codex_portable_launch after scan_all_apps(false) must STILL reject missing registered GUI, got: {missing_gui_after_scan_err}"
    );
    fs::rename(&moved_chatgpt, portable_dest.join("ChatGPT.exe")).unwrap();
    let _ = workbench::scan::scan_all_apps(&coord, false).unwrap();
    assert!(coord.plan_codex_portable_launch(&portable_dest).is_ok());

    // 5. Add a user-created file inside the cloned portable directory, then upgrade IN-PLACE via ZIP!
    let user_note = portable_dest.join("my-custom-notes.txt");
    fs::write(&user_note, b"USER-CUSTOM-DATA-KEEP-ME").unwrap();

    let zip_v2 = base.join("codex-v2.zip");
    build_codex_portable_zip(&zip_v2, "26.1200.1", VALID_CODEX_MAIN_JS);
    let upg = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &portable_dest,
            &CodexArchiveInstallOptions {
                install_id: Some(clone_install_id.clone()),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(upg.publish.version, "26.1200.1");
    let preserved_dir = upg
        .publish
        .preserved_user_files_dir
        .expect("in-place upgrade of Store clone must preserve user-added files");
    assert_eq!(
        fs::read(preserved_dir.join("my-custom-notes.txt")).unwrap(),
        b"USER-CUSTOM-DATA-KEEP-ME"
    );

    // 6. Unlaunchable v3 ZIP (`codexWindowsAppContainedCore: "1"` WITHOUT bundled `resources/codex.exe`)
    //    MUST be rejected BEFORE swapping directories, leaving v2 intact!
    let zip_v3_broken = base.join("codex-v3-unlaunchable.zip");
    {
        let tmp_stage = base.join("stage_v3_broken");
        let asar_path = tmp_stage.join("resources").join("app.asar");
        let mut b3 = AsarFixtureBuilder::new();
        b3.add_text(
            "package.json",
            r#"{"name":"openai-codex-electron","version":"26.1300.0","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let h3 = b3.write_to_disk(&asar_path).unwrap();
        let mut files = BTreeMap::new();
        files.insert(
            "ChatGPT.exe".to_string(),
            build_synthetic_electron_exe(&[("app.asar", &h3)]),
        );
        files.insert(
            "resources/app.asar".to_string(),
            fs::read(&asar_path).unwrap(),
        );
        // Deliberately omit `resources/codex.exe`!
        fs::write(&zip_v3_broken, build_zip_from_files(&files).unwrap()).unwrap();
    }
    let broken_err = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v3_broken,
            &portable_dest,
            &CodexArchiveInstallOptions {
                install_id: Some(clone_install_id),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        broken_err.message.contains("codex.exe")
            || broken_err.message.contains("无法启动")
            || broken_err.message.contains("CLI"),
        "expected unlaunchable containedCore rejection, got: {broken_err}"
    );
    // Old v2 remains intact and registered, AND Store provenance was cleared on ZIP upgrade!
    let managed_after_reject = coord.list_managed_installations().unwrap();
    assert_eq!(managed_after_reject.len(), 1);
    assert_eq!(managed_after_reject[0].version, "26.1200.1");
    assert!(portable_dest.join("Codex.exe").is_file());
    assert!(
        !electron_state::store_provenance_path_for_state_dir(&dest_state_dir).exists(),
        "ZIP upgrade must clear stale Store provenance record"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p1_running_chatgpt_exe_blocks_cross_copy_shared_wal_without_mutating_config_or_journal() {
    use workbench::process_guard::ActiveProcessInfo;

    struct PathAwareProbe(Vec<ActiveProcessInfo>);
    impl ProcessProbe for PathAwareProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(self.0.iter().map(|p| p.name.clone()).collect())
        }
        fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
            Ok(self.0.clone())
        }
    }

    let base = fresh_base("m2_2h_chatgpt_cross_wal");
    let apps_dir = base.join("apps");
    let codex_home = base.join("codex-home");
    let downloads = base.join("downloads");
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::create_dir_all(&downloads).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    // Build synthetic Codex ZIP using new GUI binary `ChatGPT.exe` (26.915+ layout)
    let zip_chatgpt = downloads.join("codex-chatgpt-1.0.0.zip");
    {
        let tmp_stage = base.join("stage_zip_chatgpt");
        let asar_path = tmp_stage.join("resources").join("app.asar");
        let mut b = AsarFixtureBuilder::new();
        b.add_text(
            "package.json",
            r#"{"name":"codex-desktop","version":"26.1120.1"}"#,
        )
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
        let h = b.write_to_disk(&asar_path).unwrap();
        let mut files = BTreeMap::new();
        files.insert(
            "ChatGPT.exe".to_string(),
            build_synthetic_electron_exe(&[("app.asar", &h)]),
        );
        files.insert(
            "resources/app.asar".to_string(),
            fs::read(&asar_path).unwrap(),
        );
        fs::write(&zip_chatgpt, build_zip_from_files(&files).unwrap()).unwrap();
    }

    let shared_dir = base.join("shared");
    let idle_probe = PathAwareProbe(vec![]);
    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(cfg_path.clone());

    let dest_a = apps_dir.join("codex-a");
    let dest_b = apps_dir.join("codex-b");
    let sel = UninstallSelection::default();

    // 1. Install & localize A (`ChatGPT.exe`), then crash A's uninstall mid-`uninstall-locale-revert` WAL!
    coord
        .install_or_update_codex_portable_from_archive(
            &zip_chatgpt,
            &dest_a,
            &CodexArchiveInstallOptions::default(),
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    let patch_path = coord.codex_locale_patch_path(&cfg_path).unwrap();
    let id_a = coord.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let plan_a = coord
        .preview_managed_uninstall(&id_a, &sel, &[], &[])
        .unwrap();
    let crash = coord
        .execute_managed_uninstall_with_faults(
            &id_a,
            &plan_a,
            &sel,
            &[],
            &[],
            &idle_probe,
            workbench::UninstallFault::None,
            workbench::CrashPoint::MidCommittingAfter(1),
        )
        .unwrap_err();
    assert!(crash.message.contains("MidCommittingAfter"));

    // 2. Install B (`ChatGPT.exe`) without auto_relocalize so A's `Committing` WAL remains pending.
    let install_b = coord
        .install_or_update_codex_portable_from_archive(
            &zip_chatgpt,
            &dest_b,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    let target_b = coord
        .resolve_install_target_from_asar("codex", Path::new(&install_b.asar_path))
        .unwrap();

    let cfg_bytes_before = fs::read(&cfg_path).unwrap();
    let patch_bytes_before = fs::read(&patch_path).unwrap();
    let shared_root = SharedStateRoot::with_base_dir(shared_dir);
    let (_, cfg_state_dir) = shared_root.install_dir_for(&codex_home).unwrap();
    let pending_before = tx_engine::discover_pending_journals_readonly(&cfg_state_dir).unwrap();
    assert_eq!(pending_before.len(), 1);
    assert_eq!(pending_before[0].state, tx_engine::TxState::Committing);
    assert_eq!(pending_before[0].action, "uninstall-locale-revert");
    let journal_path = tx_engine::journal_file_path(
        &shared_root.tx_dir_for(&cfg_state_dir),
        &pending_before[0].tx_id,
    );
    let journal_bytes_before = fs::read(&journal_path).unwrap();

    // 3a. Keep B's `ChatGPT.exe` RUNNING and call B's localize -> MUST reject BEFORE mutating
    //     `config.toml`, `LocaleFieldPatch`, OR A's `Committing` journal!
    let b_running_probe = PathAwareProbe(vec![ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(dest_b.join("ChatGPT.exe")),
    }]);
    let err_b = coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-b-chatgpt-running",
            &ConservativeDefaultSignatureVerifier,
            &b_running_probe,
        )
        .unwrap_err();
    assert!(
        err_b.message.contains("ChatGPT.exe") || err_b.message.contains("退出"),
        "expected ChatGPT.exe running rejection, got: {err_b}"
    );
    assert_eq!(
        fs::read(&cfg_path).unwrap(),
        cfg_bytes_before,
        "config.toml bytes MUST stay unchanged when B's ChatGPT.exe is running!"
    );
    assert_eq!(
        fs::read(&patch_path).unwrap(),
        patch_bytes_before,
        "LocaleFieldPatch bytes MUST stay unchanged!"
    );
    assert_eq!(
        fs::read(&journal_path).unwrap(),
        journal_bytes_before,
        "A's Committing WAL journal bytes MUST stay completely untouched!"
    );

    // 3b. Even if B is stopped, keeping A's `ChatGPT.exe` RUNNING must ALSO reject before
    //     mutating shared `config.toml` or A's `Committing` journal!
    let a_running_probe = PathAwareProbe(vec![ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(dest_a.join("ChatGPT.exe")),
    }]);
    let err_a = coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-a-chatgpt-running",
            &ConservativeDefaultSignatureVerifier,
            &a_running_probe,
        )
        .unwrap_err();
    assert!(
        err_a.message.contains("ChatGPT.exe") || err_a.message.contains("退出"),
        "expected A's ChatGPT.exe running rejection, got: {err_a}"
    );
    assert_eq!(fs::read(&cfg_path).unwrap(), cfg_bytes_before);
    assert_eq!(fs::read(&patch_path).unwrap(), patch_bytes_before);
    assert_eq!(fs::read(&journal_path).unwrap(), journal_bytes_before);

    // 4. Once all Codex `ChatGPT.exe` processes exit, B's localize recovers cleanly AND
    //    H-P1-2: the shared-config WAL rollback window itself MUST be protected by
    //    `OperationPhase::Committing` / `QuitPolicy::Block` from BEFORE `RollingBack` starts
    //    until AFTER rollback finishes!
    let observed_recovery_events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(
        Option<String>,
        workbench::OperationPhase,
        bool,
        Vec<tx_engine::TxState>,
    )>::new()));
    let obs_clone = std::sync::Arc::clone(&observed_recovery_events);
    let cfg_state_for_obs = cfg_state_dir.clone();
    coord.operation_tracker.set_phase_observer(Some(
        move |snap: &workbench::ActiveOperationSnapshot, policy: &workbench::QuitPolicy| {
            let wal_states = tx_engine::discover_pending_journals_readonly(&cfg_state_for_obs)
                .unwrap_or_default()
                .into_iter()
                .map(|j| j.state)
                .collect();
            let is_blocked = matches!(policy, workbench::QuitPolicy::Block { .. });
            obs_clone.lock().unwrap().push((
                snap.operation_kind.clone(),
                snap.phase,
                is_blocked,
                wal_states,
            ));
        },
    ));

    coord
        .execute_guarded_codex_localize(
            &target_b,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-b-chatgpt-idle-ok",
            &ConservativeDefaultSignatureVerifier,
            &idle_probe,
        )
        .unwrap();
    coord
        .operation_tracker
        .set_phase_observer::<fn(&workbench::ActiveOperationSnapshot, &workbench::QuitPolicy)>(
            None,
        );

    let events = observed_recovery_events.lock().unwrap();
    let enter_idx = events
        .iter()
        .position(|(kind, phase, blocked, wal)| {
            kind.as_deref() == Some("codex-shared-wal-recovery")
                && *phase == workbench::OperationPhase::Committing
                && *blocked
                && wal.contains(&tx_engine::TxState::Committing)
        })
        .expect("shared WAL recovery MUST arm OperationPhase::Committing + QuitPolicy::Block BEFORE WAL transitions to RollingBack");
    let after_exit = events
        .iter()
        .skip(enter_idx + 1)
        .find(|(kind, _, _, _)| kind.as_deref() != Some("codex-shared-wal-recovery"))
        .expect("shared WAL recovery guard must exit after rollback finishes");
    assert!(
        after_exit.3.is_empty(),
        "QuitPolicy::Block for shared WAL recovery must stay held until WAL rollback finishes completely, observed: {:?}",
        *events
    );

    let final_cfg = fs::read_to_string(&cfg_path).unwrap();
    assert!(
        final_cfg.contains("localeOverride = \"zh-CN\""),
        "cfg={final_cfg}"
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&cfg_state_dir)
            .unwrap()
            .is_empty(),
        "pending journals must reach zero after clean retry"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_legacy_registered_store_copy_without_managed_record_upgrades_in_place_and_preserves_user_files(
) {
    let base = fresh_base("m2_2h_legacy_store_upgrade");
    let legacy_dest = base.join("legacy_store_clone");
    let unmanaged_dir = base.join("unmanaged_nonempty");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(legacy_dest.join("resources")).unwrap();
    fs::create_dir_all(&unmanaged_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();
    fs::write(unmanaged_dir.join("random.txt"), b"DO-NOT-TOUCH").unwrap();

    // 1. Construct a pre-`287e3b8` legacy Store portable copy:
    //    - Valid `ChatGPT.exe` + `resources/app.asar` + `resources/codex.exe`
    //    - User-created file `legacy-user-note.txt`
    //    - NO `cca-owned-files.txt`
    //    - Registered ONLY in `registered-installations.json`, ABSENT from `managed-installs.json`!
    let mut b1 = AsarFixtureBuilder::new();
    b1.add_text(
        "package.json",
        r#"{"name":"openai-codex-electron","version":"26.915.31029","codexWindowsAppContainedCore":"1"}"#,
    )
    .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
    let h1 = b1
        .write_to_disk(&legacy_dest.join("resources").join("app.asar"))
        .unwrap();
    fs::write(
        legacy_dest.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &h1)]),
    )
    .unwrap();
    fs::write(
        legacy_dest.join("resources").join("codex.exe"),
        b"BUNDLED-CLI",
    )
    .unwrap();
    fs::write(
        legacy_dest.join("legacy-user-note.txt"),
        b"LEGACY-USER-KEEP",
    )
    .unwrap();
    assert!(!legacy_dest
        .join(workbench::OWNED_FILES_MANIFEST_NAME)
        .exists());

    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(codex_home.join("config.toml"));

    // Seed ONLY `registered-installations.json` (the exact pre-`287e3b8` Store clone state,
    // with ZERO entry in `managed-installs.json`)!
    let shared_dir = base.join("shared");
    fs::create_dir_all(&shared_dir).unwrap();
    let legacy_registry = serde_json::json!({
        "schemaVersion": 1,
        "entries": [{
            "app": "codex",
            "installRoot": legacy_dest.canonicalize().unwrap().display().to_string(),
            "primaryAsar": legacy_dest.join("resources").join("app.asar").canonicalize().unwrap().display().to_string(),
            "exePath": legacy_dest.join("ChatGPT.exe").canonicalize().unwrap().display().to_string(),
            "registeredAt": "2026-11-20T00:00:00Z"
        }]
    });
    fs::write(
        shared_dir.join("registered-installations.json"),
        serde_json::to_vec_pretty(&legacy_registry).unwrap(),
    )
    .unwrap();
    assert!(coord.list_managed_installations().unwrap().is_empty());

    let zip_v2 = base.join("codex-v2.zip");
    build_codex_portable_zip(&zip_v2, "26.1200.2", VALID_CODEX_MAIN_JS);
    let stopped = StaticProbe(vec![]);

    // 2. Unregistered arbitrary non-empty directory is STILL strictly rejected!
    let unmanaged_err = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &unmanaged_dir,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        unmanaged_err.message.contains("非空") || unmanaged_err.message.contains("拒绝"),
        "arbitrary non-empty dir must still be refused, got: {unmanaged_err}"
    );
    assert_eq!(
        fs::read(unmanaged_dir.join("random.txt")).unwrap(),
        b"DO-NOT-TOUCH"
    );

    // 3. Verified legacy registered Store copy upgrades IN-PLACE via ZIP, backfills
    //    `ManagedInstallRecord`, AND preserves `legacy-user-note.txt`!
    let upg = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &legacy_dest,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(upg.publish.version, "26.1200.2");
    let preserved = upg
        .publish
        .preserved_user_files_dir
        .expect("legacy no-manifest Store copy upgrade must preserve user files");
    assert_eq!(
        fs::read(preserved.join("legacy-user-note.txt")).unwrap(),
        b"LEGACY-USER-KEEP"
    );
    let managed = coord.list_managed_installations().unwrap();
    assert_eq!(managed.len(), 1);
    assert_eq!(managed[0].version, "26.1200.2");
    assert!(legacy_dest
        .join(workbench::OWNED_FILES_MANIFEST_NAME)
        .is_file());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p1_store_clone_zip_upgrade_swap_crash_recovery_clears_stale_provenance_and_replays_cleanup_failure(
) {
    struct VerifiedStoreSource(PathBuf);
    impl electron_state::SignatureVerifier for VerifiedStoreSource {
        fn verify_installation(
            &self,
            install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            if fs::canonicalize(install_root).ok() == fs::canonicalize(&self.0).ok() {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
        fn verify_store_package_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && fs::canonicalize(package_root).ok() == fs::canonicalize(&self.0).ok()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }

    let base = fresh_base("m2_2h_swap_crash_prov_cleanup");
    let msix_src = base.join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
    let msix_app = msix_src.join("app");
    let portable_dest = base.join("portable_codex");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    // 1. Create verified official Store source with Store-resigned bindings.node + AppxBlockMap.xml.
    let mut orig_bindings = b"MZ\x90\x00".to_vec();
    orig_bindings.resize(70_000, 0x41);
    let mut resigned_bindings = orig_bindings.clone();
    resigned_bindings.extend_from_slice(&vec![0x5A; 15_664]);
    let mut b1 = AsarFixtureBuilder::new();
    b1.add_text(
        "package.json",
        r#"{"name":"openai-codex-electron","version":"26.1120.41243","codexWindowsAppContainedCore":"1"}"#,
    )
    .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
    .add_unpacked_file("node_modules/native/bindings.node", orig_bindings);
    let h1 = b1
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();
    fs::write(
        msix_app
            .join("resources")
            .join("app.asar.unpacked")
            .join("node_modules")
            .join("native")
            .join("bindings.node"),
        &resigned_bindings,
    )
    .unwrap();
    fs::write(
        msix_src.join("AppxBlockMap.xml"),
        build_appx_blockmap_xml(
            r"app\resources\app.asar.unpacked\node_modules\native\bindings.node",
            &resigned_bindings,
        ),
    )
    .unwrap();
    fs::write(
        msix_src.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1120.5083.0"/><Applications><Application Id="App" Executable="app/ChatGPT.exe"/></Applications></Package>"#,
    )
    .unwrap();
    fs::write(
        msix_app.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &h1)]),
    )
    .unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: msix_src.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();

    let shared_root = SharedStateRoot::with_base_dir(base.join("shared"));
    let coord = OperationCoordinator::new(
        shared_root.clone(),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(codex_home.join("config.toml"))
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative().with_verifier_override(
            "codex",
            std::sync::Arc::new(VerifiedStoreSource(msix_src.clone())),
        ),
    );
    let stopped = StaticProbe(vec![]);

    coord
        .prepare_codex_portable_copy(&msix_src, &portable_dest, &stopped)
        .unwrap();
    let clone_id = coord.list_managed_installations().unwrap()[0]
        .install_id
        .clone();
    let (_, dest_state_dir) = shared_root.install_dir_for(&portable_dest).unwrap();
    let prov_path = electron_state::store_provenance_path_for_state_dir(&dest_state_dir);
    let marker_path = dest_state_dir.join("dir-publish.json");
    assert!(prov_path.is_file());

    // 2. Upgrade Store clone to v2 ZIP, injecting crash right after directory swap and BEFORE
    //    `dir-publish.json` transitions to `NewPublished`!
    let zip_v2 = base.join("codex-v2-clean.zip");
    build_codex_portable_zip(&zip_v2, "26.1200.9", VALID_CODEX_MAIN_JS);
    let crash_err = coord
        .install_or_update_codex_portable_from_archive_with_fault(
            &zip_v2,
            &portable_dest,
            &CodexArchiveInstallOptions {
                install_id: Some(clone_id),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            None,
            &ConservativeDefaultSignatureVerifier,
            &stopped,
            workbench::DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
        )
        .unwrap_err();
    assert!(crash_err
        .message
        .contains("AfterNewRenamedBeforeNewPublishedJournal"));
    assert!(marker_path.is_file());
    assert!(prov_path.is_file());

    // 2b. Verify replayable cleanup-failure handling directly: if post-publish cleanup fails,
    //     `dir-publish.json` MUST remain on disk so the subsequent recovery retries cleanly!
    {
        let lock = shared_root
            .try_acquire_lock(&portable_dest, "community", "tx-fail-clean", "test")
            .unwrap();
        let failing_cleanup = |_lk: &electron_state::TargetLockGuard| -> Result<(), String> {
            Err("simulated transient store-provenance lock".into())
        };
        let fail_err = installer::recover_interrupted_dir_publish_under_lock_with_cleanup(
            &shared_root,
            &lock,
            &coord.audit_store,
            Some(&failing_cleanup),
        )
        .unwrap_err();
        assert!(fail_err.to_string().contains("simulated transient"));
        assert!(
            marker_path.is_file(),
            "dir-publish.json MUST remain preserved when post-publish provenance cleanup fails"
        );
        assert!(prov_path.is_file());
    }

    // 3. Now recover through the public `execute_guarded_codex_localize` entry point:
    //    MUST clear `store-provenance.json`, remove `dir-publish.json`, and localize v2 ZIP cleanly
    //    (NEVER failing with `UnknownModified` due to stale Store provenance)!
    let target = coord
        .resolve_install_target_from_asar(
            "codex",
            &portable_dest.join("resources").join("app.asar"),
        )
        .unwrap();
    let loc = coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-recover-and-localize-v2",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(loc.menu_stats.replaced_count, 3);
    assert!(!marker_path.exists(), "dir-publish.json should be cleaned");
    assert!(
        !prov_path.exists(),
        "stale store-provenance.json MUST be removed during replayable publish recovery!"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_legacy_287e3b8_store_clone_backfills_provenance_from_verified_store_or_guides_reclone()
{
    struct VerifiedLiveStore(PathBuf);
    impl electron_state::SignatureVerifier for VerifiedLiveStore {
        fn verify_installation(
            &self,
            _install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            electron_state::CodeSignatureStatus::UnsignedOrUnverified
        }
        fn verify_store_package_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && fs::canonicalize(package_root).ok() == fs::canonicalize(&self.0).ok()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }

    let base = fresh_base("m2_2h_legacy_287_backfill");
    let msix_src = base.join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
    let msix_app = msix_src.join("app");
    let legacy_clone = base.join("legacy_287e3b8_clone");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(legacy_clone.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    // Build live official Store package AND an authentic `287e3b8` clone (has copied AppxBlockMap.xml
    // and Store-resigned bindings.node, NO AppxManifest.xml, NO store-provenance.json).
    let mut orig_bindings = b"MZ\x90\x00".to_vec();
    orig_bindings.resize(70_000, 0x41);
    let mut resigned_bindings = orig_bindings.clone();
    resigned_bindings.extend_from_slice(&vec![0x5A; 15_664]);
    let mut b1 = AsarFixtureBuilder::new();
    b1.add_text(
        "package.json",
        r#"{"name":"openai-codex-electron","version":"26.1120.41243","codexWindowsAppContainedCore":"1"}"#,
    )
    .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
    .add_unpacked_file("node_modules/native/bindings.node", orig_bindings);
    let h1 = b1
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();
    let exe_bytes = build_synthetic_electron_exe(&[("app.asar", &h1)]);
    let blockmap_xml = build_appx_blockmap_xml(
        r"app\resources\app.asar.unpacked\node_modules\native\bindings.node",
        &resigned_bindings,
    );
    fs::write(
        msix_app
            .join("resources")
            .join("app.asar.unpacked")
            .join("node_modules")
            .join("native")
            .join("bindings.node"),
        &resigned_bindings,
    )
    .unwrap();
    fs::write(msix_src.join("AppxBlockMap.xml"), &blockmap_xml).unwrap();
    fs::write(
        msix_src.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1120.5083.0"/><Applications><Application Id="App" Executable="app/ChatGPT.exe"/></Applications></Package>"#,
    )
    .unwrap();
    fs::write(msix_app.join("ChatGPT.exe"), &exe_bytes).unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    // Populate the `287e3b8` clone directory WITHOUT `AppxManifest.xml` and WITHOUT `store-provenance.json`!
    fs::copy(
        msix_app.join("resources").join("app.asar"),
        legacy_clone.join("resources").join("app.asar"),
    )
    .unwrap();
    let legacy_unpacked = legacy_clone
        .join("resources")
        .join("app.asar.unpacked")
        .join("node_modules")
        .join("native");
    fs::create_dir_all(&legacy_unpacked).unwrap();
    fs::write(legacy_unpacked.join("bindings.node"), &resigned_bindings).unwrap();
    fs::write(legacy_clone.join("ChatGPT.exe"), &exe_bytes).unwrap();
    fs::write(
        legacy_clone.join("resources").join("codex.exe"),
        b"BUNDLED-CLI",
    )
    .unwrap();
    fs::write(legacy_clone.join("AppxBlockMap.xml"), &blockmap_xml).unwrap();

    let target = electron_state::InstallTargetFiles {
        app: "codex".into(),
        install_root: legacy_clone.clone(),
        primary_asar: legacy_clone.join("resources").join("app.asar"),
        secondary_asar: None,
        exe_path: Some(legacy_clone.join("ChatGPT.exe")),
        explicit_app_version: None,
    };
    let stopped = StaticProbe(vec![]);

    // Case A: WITHOUT a matching live verified official Store source, direct localize MUST reject
    //         AND return clear actionable guidance to re-clone or upgrade via ZIP!
    let guard_no_store = PathGuard::empty();
    guard_no_store.allow_root(&base).unwrap();
    guard_no_store
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: legacy_clone.clone(),
                read_only: false,
            }],
            vec![target.clone()],
        )
        .unwrap();
    let coord_no_store = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_no_store")),
        guard_no_store,
        AuditStore::open(base.join("audit_no_store.jsonl")),
        "community",
    )
    .with_codex_config_path(codex_home.join("config.toml"));
    let guidance_err = coord_no_store
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-legacy-no-store",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap_err();
    assert!(
        guidance_err.message.contains("重新克隆") && guidance_err.message.contains("原地升级"),
        "expected actionable re-clone / ZIP upgrade guidance for unmatched legacy Store clone, got: {guidance_err}"
    );
    let (_, no_store_state) = coord_no_store
        .shared_state
        .install_dir_for(&legacy_clone)
        .unwrap();
    assert!(
        !electron_state::store_provenance_path_for_state_dir(&no_store_state).exists(),
        "unmatched legacy clone must NOT fabricate store-provenance.json"
    );

    // Case B: WITH the live verified official Store source present (identical AppxBlockMap.xml SHA-256),
    //         direct localize transparently backfills `store-provenance.json` and succeeds!
    let guard_with_store = PathGuard::empty();
    guard_with_store.allow_root(&base).unwrap();
    guard_with_store
        .set_scan(
            vec![
                workbench::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: msix_src.clone(),
                    read_only: true,
                },
                workbench::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: legacy_clone.clone(),
                    read_only: false,
                },
            ],
            vec![target.clone()],
        )
        .unwrap();
    let coord_with_store = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_with_store")),
        guard_with_store,
        AuditStore::open(base.join("audit_with_store.jsonl")),
        "community",
    )
    .with_codex_config_path(codex_home.join("config.toml"))
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("codex", std::sync::Arc::new(VerifiedLiveStore(msix_src))),
    );
    let loc = coord_with_store
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-legacy-backfill-ok",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(loc.menu_stats.replaced_count, 3);
    let (_, with_store_state) = coord_with_store
        .shared_state
        .install_dir_for(&legacy_clone)
        .unwrap();
    let prov_path = electron_state::store_provenance_path_for_state_dir(&with_store_state);
    assert!(
        prov_path.is_file(),
        "verified live Store match must backfill out-of-band store-provenance.json"
    );

    // Case C: Simulate a `287e3b8` localized Store clone that already has an original backup set
    //         but lacks `store-provenance.json`:
    //         1) Read-only `has_compatible_backup` MUST return `Ok(true)` WITHOUT writing provenance
    //            so the desktop UI Restore button stays enabled!
    //         2) `execute_guarded_codex_restore` MUST transparently backfill `store-provenance.json`
    //            and restore `app.asar` byte-identically to the original Store package!
    fs::remove_file(&prov_path).unwrap();
    assert!(!prov_path.exists());
    let has_backup = coord_with_store
        .has_compatible_backup(&target, &ConservativeDefaultSignatureVerifier)
        .unwrap();
    assert!(
        has_backup,
        "read-only has_compatible_backup MUST return true for legacy 287e3b8 Store clone with matching live Store package"
    );
    assert!(
        !prov_path.exists(),
        "read-only has_compatible_backup MUST NOT write store-provenance.json"
    );
    let orig_store_asar = fs::read(msix_app.join("resources").join("app.asar")).unwrap();
    coord_with_store
        .execute_guarded_codex_restore(
            &target,
            "tx-legacy-restore-backfill",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert!(
        prov_path.is_file(),
        "execute_guarded_codex_restore MUST backfill store-provenance.json for legacy 287e3b8 Store clone"
    );
    assert_eq!(
        fs::read(&target.primary_asar).unwrap(),
        orig_store_asar,
        "restored legacy 287e3b8 Store clone app.asar must match original Store app.asar byte-for-byte"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_install_root_terminal_wal_audit_replay_holds_finishing_quit_block() {
    let base = fresh_base("m2_2h_install_wal_finishing_guard");
    let portable_dir = base.join("codex-portable");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(portable_dir.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    let mut b = AsarFixtureBuilder::new();
    b.with_package_version("openai-codex-electron", "1.5.0")
        .add_text("dist/main.js", VALID_CODEX_MAIN_JS);
    let h = b
        .write_to_disk(&portable_dir.join("resources").join("app.asar"))
        .unwrap();
    fs::write(
        portable_dir.join("ChatGPT.exe"),
        build_synthetic_electron_exe(&[("app.asar", &h)]),
    )
    .unwrap();
    fs::write(
        portable_dir.join("resources").join("codex.exe"),
        b"BUNDLED-CLI",
    )
    .unwrap();

    let target = electron_state::InstallTargetFiles {
        app: "codex".into(),
        install_root: portable_dir.clone(),
        primary_asar: portable_dir.join("resources").join("app.asar"),
        secondary_asar: None,
        exe_path: Some(portable_dir.join("ChatGPT.exe")),
        explicit_app_version: None,
    };
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: portable_dir.clone(),
                read_only: false,
            }],
            vec![target.clone()],
        )
        .unwrap();

    let shared_root = SharedStateRoot::with_base_dir(base.join("shared"));
    let coord = OperationCoordinator::new(
        shared_root.clone(),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(codex_home.join("config.toml"));
    let stopped = StaticProbe(vec![]);

    // 1. Crash localize right AFTER commit and BEFORE audit persistence, leaving a terminal
    //    `Committed` WAL with `audit_committed == false` on the install root!
    let crash = tx_engine::fault_injection::with(
        electron_state::CrashPoint::AfterTerminalBeforeAudit,
        || {
            coord.execute_guarded_codex_localize(
                &target,
                &workbench::coordinator::CodexLocalizeOptions::default(),
                "tx-crash-before-audit",
                &ConservativeDefaultSignatureVerifier,
                &stopped,
            )
        },
    )
    .unwrap_err();
    assert!(crash.message.contains("AfterTerminalBeforeAudit"));

    let (_, install_state_dir) = shared_root.install_dir_for(&portable_dir).unwrap();
    let pending = tx_engine::discover_pending_journals_readonly(&install_state_dir).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, tx_engine::TxState::Committed);
    assert!(!pending[0].audit_committed);

    // 2. Attach phase observer and run the next localize attempt: install-root terminal WAL
    //    finalization MUST arm `OperationPhase::Finishing` + `QuitPolicy::Block` while
    //    `audit_committed` is still `false`, and only release AFTER the journal is finalized!
    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(
        Option<String>,
        workbench::OperationPhase,
        bool,
        Vec<(tx_engine::TxState, bool)>,
    )>::new()));
    let obs_clone = std::sync::Arc::clone(&observed);
    let state_for_obs = install_state_dir.clone();
    coord.operation_tracker.set_phase_observer(Some(
        move |snap: &workbench::ActiveOperationSnapshot, policy: &workbench::QuitPolicy| {
            let wal_summary = tx_engine::discover_pending_journals_readonly(&state_for_obs)
                .unwrap_or_default()
                .into_iter()
                .map(|j| (j.state, j.audit_committed))
                .collect();
            let is_blocked = matches!(policy, workbench::QuitPolicy::Block { .. });
            obs_clone.lock().unwrap().push((
                snap.operation_kind.clone(),
                snap.phase,
                is_blocked,
                wal_summary,
            ));
        },
    ));

    coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-replay-install-audit",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    coord
        .operation_tracker
        .set_phase_observer::<fn(&workbench::ActiveOperationSnapshot, &workbench::QuitPolicy)>(
            None,
        );

    let events = observed.lock().unwrap();
    let enter_idx = events
        .iter()
        .position(|(kind, phase, blocked, wal)| {
            kind.as_deref() == Some("codex-install-wal-finalize")
                && *phase == workbench::OperationPhase::Finishing
                && *blocked
                && wal.contains(&(tx_engine::TxState::Committed, false))
        })
        .expect("install-root terminal WAL finalization MUST arm OperationPhase::Finishing + QuitPolicy::Block BEFORE audit replay completes");
    let after_exit = events
        .iter()
        .skip(enter_idx + 1)
        .find(|(kind, _, _, _)| kind.as_deref() != Some("codex-install-wal-finalize"))
        .expect("install-root WAL finalization guard must exit after finalization completes");
    assert!(
        after_exit.3.is_empty(),
        "QuitPolicy::Block for install-root terminal WAL finalization must stay held until pending journal clears, observed: {:?}",
        *events
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&install_state_dir)
            .unwrap()
            .is_empty()
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_legacy_287e3b8_store_clone_recovers_via_registered_install_location_when_parent_unenumerable(
) {
    struct RegisteredOnlyStoreVerifier(PathBuf);
    impl electron_state::SignatureVerifier for RegisteredOnlyStoreVerifier {
        fn verify_installation(
            &self,
            _install_root: &Path,
            _exe_path: Option<&Path>,
        ) -> electron_state::CodeSignatureStatus {
            electron_state::CodeSignatureStatus::UnsignedOrUnverified
        }
        fn verify_store_package_provenance(
            &self,
            package_root: &Path,
            expected_package_name: &str,
        ) -> electron_state::CodeSignatureStatus {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex")
                && fs::canonicalize(package_root).ok() == fs::canonicalize(&self.0).ok()
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial {
                    publisher: "OpenAI Codex Official".into(),
                }
            } else {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
        fn discover_store_package_roots(&self, expected_package_name: &str) -> Vec<PathBuf> {
            if expected_package_name.eq_ignore_ascii_case("OpenAI.Codex") {
                vec![self.0.clone()]
            } else {
                Vec::new()
            }
        }
    }

    let base = fresh_base("m2_2h_reg_install_loc_unenumerable");
    // Store package lives under a hidden directory NOT registered in PathGuard and NOT in WindowsApps
    // (simulating standard Windows user where `read_dir(WindowsApps)` returns Access Denied while
    // `Get-AppxPackage` still returns the directly readable `InstallLocation`).
    let msix_src = base
        .join("opaque_parent")
        .join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
    let msix_app = msix_src.join("app");
    let legacy_clone = base.join("default_portable_clone");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(msix_app.join("resources")).unwrap();
    fs::create_dir_all(legacy_clone.join("resources")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    let mut orig_bindings = b"MZ\x90\x00".to_vec();
    orig_bindings.resize(70_000, 0x41);
    let mut resigned_bindings = orig_bindings.clone();
    resigned_bindings.extend_from_slice(&vec![0x5A; 15_664]);
    let mut b1 = AsarFixtureBuilder::new();
    b1.add_text(
        "package.json",
        r#"{"name":"openai-codex-electron","version":"26.1120.41243","codexWindowsAppContainedCore":"1"}"#,
    )
    .add_text("dist/main.js", VALID_CODEX_MAIN_JS)
    .add_unpacked_file("node_modules/native/bindings.node", orig_bindings);
    let h1 = b1
        .write_to_disk(&msix_app.join("resources").join("app.asar"))
        .unwrap();
    let exe_bytes = build_synthetic_electron_exe(&[("app.asar", &h1)]);
    let blockmap_xml = build_appx_blockmap_xml(
        r"app\resources\app.asar.unpacked\node_modules\native\bindings.node",
        &resigned_bindings,
    );
    fs::write(
        msix_app
            .join("resources")
            .join("app.asar.unpacked")
            .join("node_modules")
            .join("native")
            .join("bindings.node"),
        &resigned_bindings,
    )
    .unwrap();
    fs::write(msix_src.join("AppxBlockMap.xml"), &blockmap_xml).unwrap();
    fs::write(
        msix_src.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1120.5083.0"/><Applications><Application Id="App" Executable="app/ChatGPT.exe"/></Applications></Package>"#,
    )
    .unwrap();
    fs::write(msix_app.join("ChatGPT.exe"), &exe_bytes).unwrap();
    fs::write(msix_app.join("resources").join("codex.exe"), b"BUNDLED-CLI").unwrap();

    // Populate the `287e3b8` clone directory WITHOUT `store-provenance.json`.
    let orig_store_asar = fs::read(msix_app.join("resources").join("app.asar")).unwrap();
    fs::write(
        legacy_clone.join("resources").join("app.asar"),
        &orig_store_asar,
    )
    .unwrap();
    let legacy_unpacked = legacy_clone
        .join("resources")
        .join("app.asar.unpacked")
        .join("node_modules")
        .join("native");
    fs::create_dir_all(&legacy_unpacked).unwrap();
    fs::write(legacy_unpacked.join("bindings.node"), &resigned_bindings).unwrap();
    fs::write(legacy_clone.join("ChatGPT.exe"), &exe_bytes).unwrap();
    fs::write(
        legacy_clone.join("resources").join("codex.exe"),
        b"BUNDLED-CLI",
    )
    .unwrap();
    fs::write(legacy_clone.join("AppxBlockMap.xml"), &blockmap_xml).unwrap();

    let target = electron_state::InstallTargetFiles {
        app: "codex".into(),
        install_root: legacy_clone.clone(),
        primary_asar: legacy_clone.join("resources").join("app.asar"),
        secondary_asar: None,
        exe_path: Some(legacy_clone.join("ChatGPT.exe")),
        explicit_app_version: None,
    };
    let stopped = StaticProbe(vec![]);

    // PathGuard knows ONLY the portable clone (NOT `msix_src`!), simulating a default portable
    // installation on a host where `WindowsApps` parent enumeration fails!
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .set_scan(
            vec![workbench::path_guard::DetectedRoot {
                app: "codex".into(),
                path: legacy_clone.clone(),
                read_only: false,
            }],
            vec![target.clone()],
        )
        .unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(codex_home.join("config.toml"))
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative().with_verifier_override(
            "codex",
            std::sync::Arc::new(RegisteredOnlyStoreVerifier(msix_src)),
        ),
    );

    // 1. Localize discovers the registered Store InstallLocation, backfills provenance, creates backup.
    let loc = coord
        .execute_guarded_codex_localize(
            &target,
            &workbench::coordinator::CodexLocalizeOptions::default(),
            "tx-reg-only-loc",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert_eq!(loc.menu_stats.replaced_count, 3);

    // 2. Remove `store-provenance.json` to simulate a `287e3b8` localized clone with backup but no provenance.
    let (_, state_dir) = coord.shared_state.install_dir_for(&legacy_clone).unwrap();
    let prov_path = electron_state::store_provenance_path_for_state_dir(&state_dir);
    fs::remove_file(&prov_path).unwrap();

    // Read-only `has_compatible_backup` MUST find the registered InstallLocation and return `Ok(true)`
    // WITHOUT writing `store-provenance.json`!
    assert!(coord
        .has_compatible_backup(&target, &ConservativeDefaultSignatureVerifier)
        .unwrap());
    assert!(!prov_path.exists());

    // First restore MUST backfill `store-provenance.json` and restore original Store `app.asar` byte-for-byte!
    coord
        .execute_guarded_codex_restore(
            &target,
            "tx-reg-only-rst",
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    assert!(prov_path.is_file());
    assert_eq!(fs::read(&target.primary_asar).unwrap(), orig_store_asar);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m2_2h_p2_zip_upgrade_preflight_wal_audit_replay_holds_finishing_quit_block() {
    let base = fresh_base("m2_2h_zip_upgrade_wal_finishing_guard");
    let portable_dir = base.join("codex-portable");
    let codex_home = base.join("codex-home");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "model = \"o3\"\n").unwrap();

    let zip_v1 = base.join("codex-v1.zip");
    let zip_v2 = base.join("codex-v2.zip");
    build_codex_portable_zip(&zip_v1, "1.5.0", VALID_CODEX_MAIN_JS);
    build_codex_portable_zip(&zip_v2, "1.6.0", VALID_CODEX_MAIN_JS);

    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    let shared_root = SharedStateRoot::with_base_dir(base.join("shared"));
    let coord = OperationCoordinator::new(
        shared_root.clone(),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "community",
    )
    .with_codex_config_path(codex_home.join("config.toml"));
    let stopped = StaticProbe(vec![]);

    // 1. Install v1 without auto-localize, then crash localize at `AfterTerminalBeforeAudit`
    //    so a `Committed` + `audit_committed=false` WAL sits on the install root.
    let v1 = coord
        .install_or_update_codex_portable_from_archive(
            &zip_v1,
            &portable_dir,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    let target = coord
        .resolve_install_target_from_asar("codex", Path::new(&v1.asar_path))
        .unwrap();
    let crash = tx_engine::fault_injection::with(
        electron_state::CrashPoint::AfterTerminalBeforeAudit,
        || {
            coord.execute_guarded_codex_localize(
                &target,
                &workbench::coordinator::CodexLocalizeOptions::default(),
                "tx-crash-before-upgrade-preflight",
                &ConservativeDefaultSignatureVerifier,
                &stopped,
            )
        },
    )
    .unwrap_err();
    assert!(crash.message.contains("AfterTerminalBeforeAudit"));

    let (_, install_state_dir) = shared_root.install_dir_for(&portable_dir).unwrap();
    let pending = tx_engine::discover_pending_journals_readonly(&install_state_dir).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, tx_engine::TxState::Committed);
    assert!(!pending[0].audit_committed);

    // 2. Attach phase observer and run a normal ZIP upgrade: the preflight terminal WAL audit
    //    replay MUST enter `OperationPhase::Finishing` + `QuitPolicy::Block` (NOT `Idle / Allow`)
    //    while `audit_committed == false` and release only after the journal clears!
    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(
        Option<String>,
        workbench::OperationPhase,
        bool,
        Vec<(tx_engine::TxState, bool)>,
    )>::new()));
    let obs_clone = std::sync::Arc::clone(&observed);
    let state_for_obs = install_state_dir.clone();
    coord.operation_tracker.set_phase_observer(Some(
        move |snap: &workbench::ActiveOperationSnapshot, policy: &workbench::QuitPolicy| {
            let wal_summary = tx_engine::discover_pending_journals_readonly(&state_for_obs)
                .unwrap_or_default()
                .into_iter()
                .map(|j| (j.state, j.audit_committed))
                .collect();
            let is_blocked = matches!(policy, workbench::QuitPolicy::Block { .. });
            obs_clone.lock().unwrap().push((
                snap.operation_kind.clone(),
                snap.phase,
                is_blocked,
                wal_summary,
            ));
        },
    ));

    coord
        .install_or_update_codex_portable_from_archive(
            &zip_v2,
            &portable_dir,
            &CodexArchiveInstallOptions {
                install_id: Some(v1.publish.install_id),
                auto_relocalize: false,
                ..CodexArchiveInstallOptions::default()
            },
            &ConservativeDefaultSignatureVerifier,
            &stopped,
        )
        .unwrap();
    coord
        .operation_tracker
        .set_phase_observer::<fn(&workbench::ActiveOperationSnapshot, &workbench::QuitPolicy)>(
            None,
        );

    let events = observed.lock().unwrap();
    let enter_idx = events
        .iter()
        .position(|(kind, phase, blocked, wal)| {
            kind.as_deref() == Some("install-wal-finalize")
                && *phase == workbench::OperationPhase::Finishing
                && *blocked
                && wal.contains(&(tx_engine::TxState::Committed, false))
        })
        .expect("ZIP upgrade preflight terminal WAL finalization MUST arm OperationPhase::Finishing + QuitPolicy::Block BEFORE audit replay completes");
    let after_exit = events
        .iter()
        .skip(enter_idx + 1)
        .find(|(kind, _, _, _)| kind.as_deref() != Some("install-wal-finalize"))
        .expect(
            "ZIP upgrade preflight WAL finalization guard must exit after finalization completes",
        );
    assert!(
        after_exit.3.is_empty(),
        "QuitPolicy::Block for ZIP upgrade preflight WAL finalization must stay held until pending journal clears, observed: {:?}",
        *events
    );
    assert!(
        tx_engine::discover_pending_journals_readonly(&install_state_dir)
            .unwrap()
            .is_empty()
    );

    let _ = fs::remove_dir_all(&base);
}
