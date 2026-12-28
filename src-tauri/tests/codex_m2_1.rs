//! Verify the Codex desktop JSON IPC contract through the real Tauri registration.
//! All installations are synthetic fixtures in an isolated temporary directory.

use std::fs;
use std::path::{Path, PathBuf};

use asar_core::fixture::{build_synthetic_electron_exe, snapshot_dir_sha256, AsarFixtureBuilder};
use cca_app_manager_lib::audit_store::AuditStore;
use cca_app_manager_lib::coordinator::{
    CodexLocaleRevertStatus, CodexLocaleUpdateStatus, CodexLocalizeResult, CodexRestoreResult,
    OperationCoordinator,
};
use cca_app_manager_lib::path_guard::{DetectedRoot, PathGuard};
use cca_app_manager_lib::process_guard::ProcessProbe;
use cca_app_manager_lib::{
    configure, read_current_locale_override, AppState, AuditRecord, CodexPortableCloneReport,
    I18nGateStatus, InstallTargetFiles, PackLocale, SharedStateRoot,
};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
use tauri::webview::InvokeRequest;

struct StaticProbe(Vec<String>);
impl ProcessProbe for StaticProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.clone())
    }
}

const CODEX_SYNTHETIC_MAIN_JS: &str = r#"
// New Thread comment must stay intact
/* Quit Codex block comment */
import modA from "New Thread";
const modB = require("Quit Codex");
const rx = /"New Thread"/g;
const statsig = { get: (key, fallback) => fallback }, flags = statsig;
const i18nEnabled = statsig.get("enable_i18n", false);
const i18nAlt = flags?.get('enable_i18n', !1);
if (item.role === "Quit Codex" || label !== "New Thread") {
  console.log("logic guard");
}
const menuTemplate = [
  { role: "Quit Codex", icon: "New Thread", label: "New Thread" },
  { type: "Quit Codex", label: "Open Folder..." },
  { "New Thread": "Settings", title: "Quit Codex", label: cond ? "Reload Window" : "Quit Codex" },
];
"#;

fn build_synthetic_codex_install(root: &Path, version: &str, main_js: &str) -> InstallTargetFiles {
    let asar_path = root.join("resources").join("app.asar");
    let exe_path = root.join("Codex.exe");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("codex-desktop", version)
        .add_text("dist/main.js", main_js)
        .add_text(
            "dist/renderer.js",
            r#"export const heading = "Approval Policy";"#,
        )
        .add_unpacked_file("native/addon.node", vec![0xDE, 0xAD, 0xBE, 0xEF])
        .add_symlink("bin/codex-cli", "../dist/main.js");
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();

    InstallTargetFiles {
        app: "codex".into(),
        install_root: root.to_path_buf(),
        primary_asar: asar_path,
        secondary_asar: None,
        exe_path: Some(exe_path),
        explicit_app_version: None,
    }
}

fn new_test_base(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("cca_m21_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    base
}

/// Real Tauri Desktop IPC Registration Test covering all M2.1 Codex commands end-to-end.
#[test]
fn desktop_ipc_exercises_codex_portable_clone_localize_and_restore() {
    let base = new_test_base("ipc_codex");
    let msix_root = base.join("WindowsApps").join("OpenAI.Codex_1.3.0_x64");
    let msix_app_dir = msix_root.join("app");
    let mut msix_target =
        build_synthetic_codex_install(&msix_app_dir, "1.3.0", CODEX_SYNTHETIC_MAIN_JS);
    msix_target.install_root = msix_root.clone();

    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&codex_home).unwrap();
    let portable_dest = codex_home.join("zh-cn-patched");
    let config_path = codex_home.join("config.toml");

    let guard = PathGuard::empty();
    guard.allow_root(&codex_home).unwrap();
    guard
        .set_scan(
            vec![DetectedRoot {
                app: "codex".into(),
                path: msix_root.clone(),
                read_only: true,
            }],
            vec![msix_target],
        )
        .unwrap();

    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("shared")),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(config_path.clone()),
        process_probe: Box::new(StaticProbe(vec![])),
    };

    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let invoke = |cmd: &str, body: serde_json::Value| {
        get_ipc_response(
            &webview,
            InvokeRequest {
                cmd: cmd.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
    };

    // 1. IPC: prepare_codex_portable_copy
    let cloned: CodexPortableCloneReport = invoke(
        "prepare_codex_portable_copy",
        serde_json::json!({
            "sourceRoot": &msix_root,
            "destRoot": &portable_dest,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    let portable_orig_snap = snapshot_dir_sha256(&portable_dest, false).unwrap();

    // 2. IPC: localize_codex
    let loc1: CodexLocalizeResult = invoke(
        "localize_codex",
        serde_json::json!({
            "asarPath": &cloned.asar_path,
            "locale": PackLocale::ZhCn.as_str(),
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(loc1.i18n_gate.status, I18nGateStatus::Patched);
    assert_eq!(loc1.locale_status, CodexLocaleUpdateStatus::Applied);
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&config_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );

    // 3. User modifies config.toml -> "ja-JP" + adds a custom model -> IPC repeat localize_codex preserves it!
    let user_cfg = fs::read_to_string(&config_path)
        .unwrap()
        .replace("\"zh-CN\"", "\"ja-JP\"")
        + "\nmodel = \"custom-model\"\n";
    fs::write(&config_path, &user_cfg).unwrap();

    let loc2: CodexLocalizeResult = invoke(
        "localize_codex",
        serde_json::json!({
            "asarPath": &cloned.asar_path,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(
        loc2.locale_status,
        CodexLocaleUpdateStatus::SkippedUserModified
    );
    assert_eq!(fs::read_to_string(&config_path).unwrap(), user_cfg);

    // Exercise the desktop restore command and check its actual durable audit row.
    let restored: serde_json::Value = invoke(
        "restore_codex_localization",
        serde_json::json!({"asarPath": &cloned.asar_path}),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    let records = invoke("get_audit_logs", serde_json::json!({}))
        .unwrap()
        .deserialize::<Vec<AuditRecord>>()
        .unwrap();
    assert!(records
        .iter()
        .any(|r| r.action == "codex-locale-conflict-preserved"
            && r.tx_id
                .as_deref()
                .is_some_and(|id| Some(id) == restored["journal"]["txId"].as_str())));
    let rst_rec: AuditRecord = records
        .into_iter()
        .find(|r| {
            r.action == "restore"
                && r.tx_id
                    .as_deref()
                    .is_some_and(|id| Some(id) == restored["journal"]["txId"].as_str())
        })
        .unwrap();
    assert_eq!(rst_rec.action, "restore");
    assert_eq!(
        portable_orig_snap,
        snapshot_dir_sha256(&portable_dest, false).unwrap()
    );
    assert_eq!(fs::read_to_string(&config_path).unwrap(), user_cfg);

    // 5. IPC: resolve_codex_locale_conflict clears retained patch baseline cleanly!
    let resolved: AuditRecord = invoke(
        "resolve_codex_locale_conflict",
        serde_json::json!({
            "installRoot": &cloned.dest_root,
            "resolutionNote": "kept ja-JP manually",
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(resolved.action, "codex-locale-conflict-resolved");

    // 6. IPC: re-localize (without conflict now) + dedicated restore_codex_localization restores cleanly!
    let _loc3: CodexLocalizeResult = invoke(
        "localize_codex",
        serde_json::json!({
            "asarPath": &cloned.asar_path,
            "forceLocaleOverride": false,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    let rst2: CodexRestoreResult = invoke(
        "restore_codex_localization",
        serde_json::json!({
            "asarPath": &cloned.asar_path,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(rst2.locale_status, CodexLocaleRevertStatus::Reverted);
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&config_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("ja-JP")
    );
    assert!(fs::read_to_string(&config_path)
        .unwrap()
        .contains("model = \"custom-model\""));

    drop(webview);
    drop(app);
    let _ = fs::remove_dir_all(&base);
}

/// Codex Re-Audit Assertion #3:
/// Co-exist a valid default portable copy (`<codex_home>/zh-cn-patched`) AND a custom portable
/// copy (`<codex_home>/custom-portable-slot-99`). After refresh and full `AppState` restart,
/// drive localize and restore ONLY using the `asarPath` returned by `scan_all_apps` (exact UI
/// path in `LocalizationPage.tsx`), and assert the custom copy updates & restores byte-for-byte
/// while the default copy stays 100% untouched byte-for-byte throughout.
#[test]
fn desktop_ipc_custom_portable_dir_survives_refresh_and_restart() {
    let base = new_test_base("ipc_custom_portable_persist");
    let msix_root = base.join("WindowsApps").join("OpenAI.Codex_1.9.5_x64");
    let msix_app_dir = msix_root.join("app");
    let mut msix_target =
        build_synthetic_codex_install(&msix_app_dir, "1.9.5", CODEX_SYNTHETIC_MAIN_JS);
    msix_target.install_root = msix_root.clone();

    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&codex_home).unwrap();
    // Pre-populate a valid DEFAULT portable copy at `<codex_home>/zh-cn-patched`!
    let default_portable_dest = codex_home.join("zh-cn-patched");
    let _default_target =
        build_synthetic_codex_install(&default_portable_dest, "1.4.0", CODEX_SYNTHETIC_MAIN_JS);
    let default_snap = snapshot_dir_sha256(&default_portable_dest, false).unwrap();

    // Non-default custom subdirectory name outside any hardcoded detector path!
    let custom_portable_dest = codex_home.join("custom-portable-slot-99");
    let config_path = codex_home.join("config.toml");
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");

    let run_ipc = |webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
                   cmd: &str,
                   body: serde_json::Value| {
        get_ipc_response(
            webview,
            InvokeRequest {
                cmd: cmd.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
    };

    // --- Session 1: Clone into custom dir, run `scan_all_apps`, localize using ONLY scanned path ---
    let orig_snap;
    {
        let guard = PathGuard::empty();
        guard.allow_root(&codex_home).unwrap();
        guard
            .set_scan(
                vec![DetectedRoot {
                    app: "codex".into(),
                    path: msix_root.clone(),
                    read_only: true,
                }],
                vec![msix_target],
            )
            .unwrap();

        let state = AppState {
            coordinator: OperationCoordinator::new(
                SharedStateRoot::with_base_dir(shared_dir.clone()),
                guard,
                AuditStore::open(audit_path.clone()),
                workbench::default_flavor_id(),
            )
            .with_codex_config_path(config_path.clone()),
            process_probe: Box::new(StaticProbe(vec![])),
        };
        let app = configure(mock_builder(), state)
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();

        let _cloned: CodexPortableCloneReport = run_ipc(
            &webview,
            "prepare_codex_portable_copy",
            serde_json::json!({
                "sourceRoot": &msix_root,
                "destRoot": &custom_portable_dest,
            }),
        )
        .unwrap()
        .deserialize()
        .unwrap();
        orig_snap = snapshot_dir_sha256(&custom_portable_dest, false).unwrap();

        // Trigger full scan refresh (`set_scan` replaces in-memory PathGuard inventory!).
        let scan_rep: serde_json::Value = run_ipc(
            &webview,
            "scan_all_apps",
            serde_json::json!({ "manual": true }),
        )
        .unwrap()
        .deserialize()
        .unwrap();

        let scanned_root = scan_rep["codex"]["installRoot"].as_str().unwrap();
        let scanned_asar = scan_rep["codex"]["asarPath"].as_str().unwrap();
        assert_eq!(
            PathBuf::from(scanned_root).canonicalize().unwrap(),
            custom_portable_dest.canonicalize().unwrap(),
            "scan_all_apps must select custom portable copy over co-existing default copy"
        );

        // Localize using ONLY `scanned_asar` returned by `scan_all_apps`!
        let loc: CodexLocalizeResult = run_ipc(
            &webview,
            "localize_codex",
            serde_json::json!({ "asarPath": scanned_asar }),
        )
        .unwrap()
        .deserialize()
        .unwrap();
        assert_eq!(loc.i18n_gate.status, I18nGateStatus::Patched);
        assert_eq!(loc.locale_status, CodexLocaleUpdateStatus::Applied);
        assert_ne!(
            orig_snap,
            snapshot_dir_sha256(&custom_portable_dest, false).unwrap(),
            "custom portable copy must be localized"
        );
        assert_eq!(
            default_snap,
            snapshot_dir_sha256(&default_portable_dest, false).unwrap(),
            "default portable copy must remain 100% untouched"
        );
    }

    // --- Session 2 (simulated full app restart): fresh PathGuard + fresh AppState! ---
    {
        let fresh_guard = PathGuard::empty();
        fresh_guard.allow_root(&codex_home).unwrap();
        let state = AppState {
            coordinator: OperationCoordinator::new(
                SharedStateRoot::with_base_dir(shared_dir),
                fresh_guard,
                AuditStore::open(audit_path),
                workbench::default_flavor_id(),
            )
            .with_codex_config_path(config_path),
            process_probe: Box::new(StaticProbe(vec![])),
        };
        let app = configure(mock_builder(), state)
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();

        // Startup scan discovers BOTH default & custom, returning the custom copy to the UI!
        let scan_rep: serde_json::Value = run_ipc(
            &webview,
            "scan_all_apps",
            serde_json::json!({ "manual": false }),
        )
        .unwrap()
        .deserialize()
        .unwrap();

        let scanned_root = scan_rep["codex"]["installRoot"].as_str().unwrap();
        let scanned_asar = scan_rep["codex"]["asarPath"].as_str().unwrap();
        assert_eq!(
            PathBuf::from(scanned_root).canonicalize().unwrap(),
            custom_portable_dest.canonicalize().unwrap(),
            "post-restart scan must still point UI to the custom portable dir"
        );
        assert_eq!(scan_rep["codex"]["hasBackup"].as_bool(), Some(true));

        // Restore using ONLY `scanned_asar` from the fresh post-restart scan!
        let restored: serde_json::Value = run_ipc(
            &webview,
            "restore_codex_localization",
            serde_json::json!({"asarPath": scanned_asar}),
        )
        .unwrap()
        .deserialize()
        .unwrap();
        let rst: AuditRecord = run_ipc(&webview, "get_audit_logs", serde_json::json!({}))
            .unwrap()
            .deserialize::<Vec<AuditRecord>>()
            .unwrap()
            .into_iter()
            .find(|r| {
                r.action == "restore"
                    && r.tx_id
                        .as_deref()
                        .is_some_and(|id| Some(id) == restored["journal"]["txId"].as_str())
            })
            .unwrap();
        assert_eq!(rst.action, "restore");
        assert_eq!(
            orig_snap,
            snapshot_dir_sha256(&custom_portable_dest, false).unwrap(),
            "custom portable copy must restore byte-for-byte"
        );
        assert_eq!(
            default_snap,
            snapshot_dir_sha256(&default_portable_dest, false).unwrap(),
            "default portable copy must remain 100% untouched throughout"
        );
    }

    let _ = fs::remove_dir_all(&base);
}

/// Codex Re-Audit Assertion #2 (Desktop Restart Path):
/// At BOTH post-rename crash points (`AfterRenameBeforePublishedMarker` and `AfterPublishBeforeAudit`),
/// rebuild a fresh `AppState`, run `scan_all_apps` from the default portable directory (where the UI
/// switches to「一键汉化」rather than「创建便携副本」), execute `localize_codex` using the scanned
/// path, and assert the original portable publish finalizes cleanly with EXACTLY ONE registration
/// entry and EXACTLY ONE `codex-portable-clone` audit record.
#[test]
fn desktop_ipc_portable_publish_crash_recovers_after_restart_via_scanned_localize() {
    use cca_app_manager_lib::coordinator::PortableCopyFault;

    let run_ipc = |webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
                   cmd: &str,
                   body: serde_json::Value| {
        get_ipc_response(
            webview,
            InvokeRequest {
                cmd: cmd.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
    };

    for (idx, fault) in [
        PortableCopyFault::AfterRenameBeforePublishedMarker,
        PortableCopyFault::AfterPublishBeforeAudit,
    ]
    .into_iter()
    .enumerate()
    {
        let base = new_test_base(&format!("ipc_publish_restart_{idx}"));
        let msix_root = base.join("WindowsApps").join("OpenAI.Codex_1.6.0_x64");
        let msix_app_dir = msix_root.join("app");
        let mut msix_target =
            build_synthetic_codex_install(&msix_app_dir, "1.6.0", CODEX_SYNTHETIC_MAIN_JS);
        msix_target.install_root = msix_root.clone();

        let codex_home = base.join("user_home").join(".codex");
        fs::create_dir_all(&codex_home).unwrap();
        let default_portable_dest = codex_home.join("zh-cn-patched");
        let config_path = codex_home.join("config.toml");
        let shared_dir = base.join("shared");
        let audit_path = base.join("audit.jsonl");

        // Session 1: crash portable publish right after rename into default portable directory!
        {
            let guard = PathGuard::empty();
            guard.allow_root(&codex_home).unwrap();
            guard
                .set_scan(
                    vec![DetectedRoot {
                        app: "codex".into(),
                        path: msix_root.clone(),
                        read_only: true,
                    }],
                    vec![msix_target],
                )
                .unwrap();
            let coordinator = OperationCoordinator::new(
                SharedStateRoot::with_base_dir(shared_dir.clone()),
                guard,
                AuditStore::open(audit_path.clone()),
                workbench::default_flavor_id(),
            )
            .with_codex_config_path(config_path.clone());
            let err = coordinator
                .prepare_codex_portable_copy_with_fault(
                    &msix_root,
                    &default_portable_dest,
                    &StaticProbe(vec![]),
                    fault,
                )
                .unwrap_err();
            assert!(err.message.contains("injected fault"));
            assert!(default_portable_dest.is_dir());
            assert!(
                coordinator
                    .audit_store
                    .list()
                    .unwrap()
                    .iter()
                    .all(|r| r.action != "codex-portable-clone"),
                "clone audit must not be written yet at crash point"
            );
        }

        // Session 2 (full restart): brand-new AppState, scan default dir, localize via UI path!
        {
            let fresh_guard = PathGuard::empty();
            fresh_guard.allow_root(&codex_home).unwrap();
            let fresh_shared = SharedStateRoot::with_base_dir(shared_dir.clone());
            let state = AppState {
                coordinator: OperationCoordinator::new(
                    fresh_shared.clone(),
                    fresh_guard,
                    AuditStore::open(audit_path.clone()),
                    workbench::default_flavor_id(),
                )
                .with_codex_config_path(config_path),
                process_probe: Box::new(StaticProbe(vec![])),
            };
            let app = configure(mock_builder(), state)
                .build(mock_context(noop_assets()))
                .unwrap();
            let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
                .build()
                .unwrap();

            // Read-only startup scan detects the default portable dir (UI shows Localize, not Clone).
            let scan_rep: serde_json::Value = run_ipc(
                &webview,
                "scan_all_apps",
                serde_json::json!({ "manual": false }),
            )
            .unwrap()
            .deserialize()
            .unwrap();
            assert_eq!(scan_rep["codex"]["installKind"].as_str(), Some("portable"));
            assert_eq!(
                scan_rep["codex"]["portableRecommended"].as_bool(),
                Some(false)
            );
            let scanned_asar = scan_rep["codex"]["asarPath"].as_str().unwrap();

            // Scan remained strictly read-only: clone audit is still 0 before user clicks Localize!
            let check_audit = AuditStore::open(audit_path.clone());
            assert_eq!(
                check_audit
                    .list()
                    .unwrap()
                    .iter()
                    .filter(|r| r.action == "codex-portable-clone")
                    .count(),
                0
            );

            // Desktop user clicks「一键汉化」(`localize_codex`) using `scanned_asar`!
            let loc: CodexLocalizeResult = run_ipc(
                &webview,
                "localize_codex",
                serde_json::json!({ "asarPath": scanned_asar }),
            )
            .unwrap()
            .deserialize()
            .unwrap();
            assert_eq!(loc.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(loc.locale_status, CodexLocaleUpdateStatus::Applied);

            // Original publish MUST now be finalized: exactly 1 registration, exactly 1 clone audit, 0 marker!
            let (_, state_dir) = fresh_shared
                .install_dir_for(&default_portable_dest)
                .unwrap();
            assert!(!state_dir.join("dir-publish.json").exists());

            let reg_raw =
                fs::read_to_string(shared_dir.join("registered-installations.json")).unwrap();
            let reg_json: serde_json::Value = serde_json::from_str(&reg_raw).unwrap();
            assert_eq!(reg_json["entries"].as_array().unwrap().len(), 1);

            let audits = check_audit.list().unwrap();
            assert_eq!(
                audits
                    .iter()
                    .filter(|r| r.action == "codex-portable-clone")
                    .count(),
                1,
                "must have exactly ONE codex-portable-clone audit entry"
            );
            assert_eq!(
                audits.iter().filter(|r| r.action == "localize").count(),
                1,
                "must have exactly ONE localize audit entry"
            );
        }

        let _ = fs::remove_dir_all(&base);
    }
}
