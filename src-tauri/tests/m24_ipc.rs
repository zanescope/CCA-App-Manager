//! End-to-end Tauri IPC integration tests for M2.2–M2.4:
//! - `localize_claude` & `restore_claude_localization`
//! - `localize_antigravity` & `restore_antigravity_localization`
//! - `get_config_health` & `collect_diagnostics`
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;

use asar_core::fixture::{build_synthetic_electron_exe, snapshot_dir_sha256, AsarFixtureBuilder};
use cca_app_manager_lib::{
    audit_store::AuditStore,
    configure,
    coordinator::{
        AntigravityLocalizeResult, AntigravityRestoreResult, ClaudeLocalizeResult,
        OperationCoordinator,
    },
    path_guard::PathGuard,
    process_guard::ProcessProbe,
    AppState, InstallTargetFiles, SharedStateRoot,
};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use workbench::{ConfigHealthReport, ConfigHealthStatus, TxJournal};

struct Stopped;
impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

fn call_ipc(
    webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    body: serde_json::Value,
) -> Result<tauri::ipc::InvokeResponseBody, String> {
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
    .map_err(|e| format!("{e:?}"))
}

#[test]
fn m24_ipc_exercises_claude_antigravity_localization_config_health_and_privacy_diagnostics() {
    let tmp = std::env::temp_dir().join(format!(
        "cca_m24_ipc_test_{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&tmp);

    // 1. Synthetic Claude dual-ASAR installation
    let claude_root = tmp.join("Users").join("secret_tester").join("Claude");
    let claude_primary = claude_root.join("resources").join("app.asar");
    let claude_secondary = claude_root.join("resources").join("ion-dist.asar");
    let claude_exe = claude_root.join("Claude.exe");
    let mut cb1 = AsarFixtureBuilder::new();
    cb1.with_package_version("claude", "1.0.10")
        .add_text("main.js", r#"const q = { label: "Quit Claude" };"#);
    let h1 = cb1.write_to_disk(&claude_primary).unwrap();
    let mut cb2 = AsarFixtureBuilder::new();
    cb2.add_text("ui.js", r#"const t = { title: "New Conversation" };"#);
    let h2 = cb2.write_to_disk(&claude_secondary).unwrap();
    fs::write(
        &claude_exe,
        build_synthetic_electron_exe(&[("app.asar", &h1), ("ion-dist.asar", &h2)]),
    )
    .unwrap();
    let claude_orig = snapshot_dir_sha256(&claude_root, false).unwrap();

    // 2. Synthetic Antigravity installation
    let ag_root = tmp.join("Users").join("secret_tester").join("Antigravity");
    let ag_asar = ag_root.join("resources").join("app.asar");
    let ag_exe = ag_root.join("Antigravity.exe");
    let mut ab = AsarFixtureBuilder::new();
    ab.with_package_version("antigravity", "0.9.1")
        .add_text("preload.js", "window.__boot = true;\n");
    let _ = ab.write_to_disk(&ag_asar).unwrap();
    fs::write(&ag_exe, b"UNTOUCHED-EXE").unwrap();
    let ag_orig = snapshot_dir_sha256(&ag_root, false).unwrap();

    let guard = PathGuard::empty();
    guard
        .set_detected_installations(vec![
            InstallTargetFiles {
                app: "claude".into(),
                install_root: claude_root.clone(),
                primary_asar: claude_primary.clone(),
                secondary_asar: Some(claude_secondary.clone()),
                exe_path: Some(claude_exe.clone()),
                explicit_app_version: None,
            },
            InstallTargetFiles {
                app: "antigravity".into(),
                install_root: ag_root.clone(),
                primary_asar: ag_asar.clone(),
                secondary_asar: None,
                exe_path: None,
                explicit_app_version: None,
            },
        ])
        .unwrap();

    let shared_dir = tmp.join("shared");
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(tmp.join("audit.jsonl")),
            "community",
        ),
        process_probe: Box::new(Stopped),
    };
    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    // A. Claude localize & restore via IPC
    let claude_res: ClaudeLocalizeResult = call_ipc(
        &webview,
        "localize_claude",
        serde_json::json!({ "asarPath": claude_secondary }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(claude_res.total_stats.replaced_count, 2);

    let claude_rst: TxJournal = call_ipc(
        &webview,
        "restore_claude_localization",
        serde_json::json!({ "asarPath": claude_primary }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(claude_rst.app, "claude");
    assert_eq!(
        claude_orig,
        snapshot_dir_sha256(&claude_root, false).unwrap()
    );

    // B. Antigravity localize (with brandTitleMode = "hidden") & restore via IPC
    let ag_res: AntigravityLocalizeResult = call_ipc(
        &webview,
        "localize_antigravity",
        serde_json::json!({
            "asarPath": ag_asar,
            "brandTitleMode": "hidden",
            "clearCaches": false
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(ag_res.preload_entry_path, "preload.js");
    assert_eq!(fs::read(&ag_exe).unwrap(), b"UNTOUCHED-EXE");

    let ag_rst: AntigravityRestoreResult = call_ipc(
        &webview,
        "restore_antigravity_localization",
        serde_json::json!({ "asarPath": ag_asar, "clearCaches": false }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(ag_rst.journal.app, "antigravity");
    assert_eq!(ag_orig, snapshot_dir_sha256(&ag_root, false).unwrap());

    // C. ConfigHealth starts Healthy, then detects corrupt registry without overwriting
    let health_ok: ConfigHealthReport =
        call_ipc(&webview, "get_config_health", serde_json::json!({}))
            .unwrap()
            .deserialize()
            .unwrap();
    assert_eq!(health_ok.status, ConfigHealthStatus::Healthy);

    let reg_path = shared_dir.join("registered-installations.json");
    fs::write(&reg_path, b"{ corrupt").unwrap();
    let health_bad: ConfigHealthReport =
        call_ipc(&webview, "get_config_health", serde_json::json!({}))
            .unwrap()
            .deserialize()
            .unwrap();
    assert_eq!(health_bad.status, ConfigHealthStatus::Degraded);
    assert!(health_bad
        .issues
        .iter()
        .any(|i| i.code == "corrupt_registered_installations"));

    // D. Privacy-safe diagnostics export contains recent audit events and ZERO username/raw paths!
    let diag_json: String = call_ipc(&webview, "collect_diagnostics", serde_json::json!({}))
        .unwrap()
        .deserialize()
        .unwrap();
    assert!(diag_json.contains("corrupt_registered_installations"));
    assert!(diag_json.contains("\"localize\""));
    assert!(
        !diag_json.contains("secret_tester"),
        "diagnostics must never leak user path segment:\n{diag_json}"
    );

    drop(webview);
    drop(app);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn m24_ipc_returns_structured_ipc_error_corrupt_publish_marker_and_nested_quit_block() {
    use workbench::{IpcError, OperationPhase, QuitPolicy};

    let tmp = std::env::temp_dir().join(format!(
        "cca_m24_ipc_errors_{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&tmp);

    let claude_root = tmp.join("Claude");
    let claude_primary = claude_root.join("resources").join("app.asar");
    let claude_exe = claude_root.join("Claude.exe");
    let mut cb = AsarFixtureBuilder::new();
    cb.with_package_version("claude", "1.0.10")
        .add_text("main.js", r#"const q = { label: "Quit Claude" };"#);
    let h1 = cb.write_to_disk(&claude_primary).unwrap();
    fs::write(
        &claude_exe,
        build_synthetic_electron_exe(&[("app.asar", &h1)]),
    )
    .unwrap();

    let guard = PathGuard::empty();
    guard
        .set_detected_installations(vec![InstallTargetFiles {
            app: "claude".into(),
            install_root: claude_root.clone(),
            primary_asar: claude_primary.clone(),
            secondary_asar: None,
            exe_path: Some(claude_exe),
            explicit_app_version: None,
        }])
        .unwrap();

    let shared_dir = tmp.join("shared");
    let shared = SharedStateRoot::with_base_dir(shared_dir.clone());
    let state = AppState {
        coordinator: OperationCoordinator::new(
            shared.clone(),
            guard,
            AuditStore::open(tmp.join("audit.jsonl")),
            "community",
        ),
        process_probe: Box::new(Stopped),
    };

    // 1. Nested QuitPolicy check via `evaluate_quit_block` (outer Committing + inner Preparing dropped)
    {
        let outer = state.coordinator.operation_tracker.enter(
            "outer-upgrade",
            "tx-outer",
            OperationPhase::Committing,
        );
        {
            let _inner = state.coordinator.operation_tracker.enter(
                "inner-reconcile",
                "tx-inner",
                OperationPhase::Preparing,
            );
            assert!(matches!(
                cca_app_manager_lib::evaluate_quit_block(&state),
                Some(QuitPolicy::Block { .. })
            ));
        }
        // After inner guard drops, outer Committing MUST still block quit!
        assert!(matches!(
            cca_app_manager_lib::evaluate_quit_block(&state),
            Some(QuitPolicy::Block { .. })
        ));
        drop(outer);
        assert!(cca_app_manager_lib::evaluate_quit_block(&state).is_none());
    }

    // 2. Write semantically empty `{}` dir-publish.json and hold TargetLock on Claude root!
    let (_, claude_state_dir) = shared.install_dir_for(&claude_root).unwrap();
    fs::create_dir_all(&claude_state_dir).unwrap();
    fs::write(claude_state_dir.join("dir-publish.json"), b"{}").unwrap();
    let held_lock = shared
        .try_acquire_lock(&claude_root, "peer", "tx-held", "localize")
        .unwrap();

    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    // A. `get_config_health` MUST classify `{}` dir-publish.json as `corrupt_publish_marker` error (Degraded)!
    let health: ConfigHealthReport = call_ipc(&webview, "get_config_health", serde_json::json!({}))
        .unwrap()
        .deserialize()
        .unwrap();
    assert_eq!(health.status, ConfigHealthStatus::Degraded);
    assert!(health
        .issues
        .iter()
        .any(|i| i.code == "corrupt_publish_marker" && i.severity == "error"));

    // B. Calling `localize_claude` while `TargetLock` is held MUST return structured `IpcError`
    //    carrying exact `code = "operation_busy"`!
    let err_body = get_ipc_response(
        &webview,
        InvokeRequest {
            cmd: "localize_claude".into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: InvokeBody::Json(serde_json::json!({ "asarPath": claude_primary })),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .expect_err("locked directory must reject IPC localization");
    let ipc_err: IpcError = serde_json::from_value(err_body)
        .expect("IPC error body must deserialize into structured IpcError { code, message }");
    assert_eq!(ipc_err.code, "operation_busy");
    assert!(!ipc_err.message.is_empty());

    drop(held_lock);
    drop(webview);
    drop(app);
    let _ = fs::remove_dir_all(&tmp);
}
