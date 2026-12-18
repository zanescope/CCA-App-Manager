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
            workbench::default_flavor_id(),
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
            workbench::default_flavor_id(),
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
    assert_eq!(ipc_err.code, workbench::ErrorCode::OperationBusy);
    assert!(!ipc_err.message.is_empty());

    // This caller-supplied value is echoed in the diagnostic. Only the rejecting branch owns its code.
    let unsupported_locale = "正在运行 SHA-256 timeout signature";
    let invalid = get_ipc_response(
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
            body: InvokeBody::Json(
                serde_json::json!({"asarPath": claude_primary, "locale": unsupported_locale}),
            ),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .expect_err("unsupported locale");
    assert_eq!(invalid["code"], "precondition_failed");
    assert!(invalid["message"]
        .as_str()
        .unwrap()
        .contains(unsupported_locale));

    drop(held_lock);
    drop(webview);
    drop(app);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn m24_ipc_audit_privacy_view_and_export_redact_consistently() {
    let tmp = std::env::temp_dir().join(format!(
        "cca_m24_ipc_privacy_{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&tmp);
    let shared = SharedStateRoot::with_base_dir(tmp.join("shared"));
    let audit = AuditStore::open(tmp.join("audit").join("audit.jsonl"));
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:00:00Z".into(),
            app: "codex".into(),
            action: "localize".into(),
            tx_id: Some("tx-privacy-1".into()),
            root_id: Some("root-privacy-1".into()),
            target_path: r"C:\Users\John O'Connor\AppData\Local\Codex\app.asar".into(),
            before_sha256: Some("0".repeat(64)),
            after_sha256: Some("a".repeat(64)),
            backup_path: Some(r"C:\Users\John O'Connor\Backups\app.asar.bak".into()),
            files: vec![],
            note: "İstanbul response ?token=FICTITIOUS_SECRET | ?token=abc,'FICTITIOUS_QUOTE_SUFFIX | https://user:pass。FICTITIOUS_PW@idna-pw.example/v1 | https://sub。idna-host.example/v1 | https://sub。秘密.example/v1 | ?token=abc。秘密MARKER | https://service.example/v1?token=abc。测试密钥 | https://comma.example/v1?token=abc，逗号密钥 | https://semi.example/v1?token=abc；分号密钥 | https://bracket.example/v1?token=abc【方括号密钥】 | 【日志：https://wrapped.example/v1?token=abc【内嵌密钥】】，请检查 | 【日志：https://nested.example/v1?token=abc【x，】内部密钥】，结束 | 【日志：https://brace.example/v1?token=abc【x{花括号密钥}，】尾部密钥】，结束 | 请求地址=\"https://api.service。引号客户专域\"，结束 | 请求地址=“https://api.service。双弯引号租户”，结束 | 请求地址=‘https://api.service。单弯引号租户’，结束 | 地址‘https://test.example。紧接汉字租户’已停用。 | 地址'https://test.example。直单引号租户'已停用。 | 地址‘https://test.example/search?q=d’été’已停用。 | ‘错误：https://test.example/search?q=d’été’已停用。 | 地址'https://test.example/search?q=d'été'已停用。 | 地址'https://test.example/search?q=d'%C3%A9t%C3%A9'已停用。 | 地址‘https://test.example/search?q=d’%C3%A9t%C3%A9’已停用。 | https://api。客户专域。中国 | https://api.service。混合专域。中国/v1 | 无法打开 https://api.example.com/v1。请重试 | 无法打开 https://prose.example.com。请重试。 | https://tail.example/v1?token=abc。尾部测试密钥".into(),
        })
        .unwrap();
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:01:00Z".into(),
            app: "codex".into(),
            action: "verify-models".into(),
            tx_id: Some("tx-privacy-2".into()),
            root_id: None,
            target_path: "https://api.service。目标专域。中国/v1?token=abc【目标方括号密钥】"
                .into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: Some("https://api.example.com。单段秘密域".into()),
            files: vec![],
            note: "核验接口 https://api.service。说明专域。中国/v1?token=abc【说明密钥】 完成。"
                .into(),
        })
        .unwrap();
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:02:00Z".into(),
            app: "codex".into(),
            action: "inspect".into(),
            tx_id: Some("tx-privacy-3".into()),
            root_id: None,
            target_path: "https://api.service。原始专域。中国/v1?token=abc【原始方括号密钥】"
                .into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: Some("https://api.example.com。单段秘密域".into()),
            files: vec![],
            note: "检查结束".into(),
        })
        .unwrap();
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:03:00Z".into(),
            app: "codex".into(),
            action: "inspect".into(),
            tx_id: Some("tx-privacy-4".into()),
            root_id: None,
            target_path: "https://api.service。目标单段专域".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: "https://api.service。备注单段专域".into(),
        })
        .unwrap();
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:04:00Z".into(),
            app: "codex".into(),
            action: "inspect".into(),
            tx_id: Some("tx-privacy-5".into()),
            root_id: None,
            target_path: "https://api.example.com/v1/sk-targetpathsecret99".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: Some("https://api.example.com/v1/AIzaSyBackupSecret999".into()),
            files: vec![],
            note: "https://api.example.com/v1/sk-standalonenotesecret88".into(),
        })
        .unwrap();
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:05:00Z".into(),
            app: "codex".into(),
            action: "localize".into(),
            tx_id: Some("tx-privacy-6".into()),
            root_id: None,
            target_path: "/Users/Doe, Jane/work/app.asar".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: Some("C:\\Users\\O\u{2019}Connor\\Backups\\app.asar.bak".into()),
            files: serde_json::from_value(serde_json::json!([
                {
                    "targetPath": "/Users/Doe, Jane/work/Codex.exe",
                    "beforeSha256": null,
                    "afterSha256": null
                },
                {
                    "targetPath": "C:\\Users\\O\u{2019}Connor\\AppData\\Local\\Codex\\app.asar",
                    "beforeSha256": null,
                    "afterSha256": null
                }
            ]))
            .unwrap(),
            note: "处理 /Users/Doe, Jane/work 与 C:\\Users\\O\u{2019}Connor\\AppData 完成".into(),
        })
        .unwrap();
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:06:00Z".into(),
            app: "verifier".into(),
            action: "verify-models".into(),
            tx_id: Some("tx-privacy-7".into()),
            root_id: None,
            target_path: "https://legacy-relay.example/tenant/LEGACY_VERIFY_KEY_99/v1/models"
                .into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: "最终地址=https://legacy-relay.example/tenant/LEGACY_VERIFY_KEY_99/v1/models（15 ms）"
                .into(),
        })
        .unwrap();
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:07:00Z".into(),
            app: "verifier".into(),
            action: "verify-models".into(),
            tx_id: Some("tx-privacy-8".into()),
            root_id: None,
            target_path: "https://legacy-apos.example/tenant/Example%20O'Connor/v1/models".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note:
                "最终地址=https://legacy-apos.example/tenant/Example%20O'Connor/v1/models（15 ms）"
                    .into(),
        })
        .unwrap();
    audit
        .try_push(workbench::AuditRecord {
            timestamp: "2026-11-26T08:08:00Z".into(),
            app: "verifier".into(),
            action: "verify-models".into(),
            tx_id: Some("tx-privacy-9".into()),
            root_id: None,
            target_path:
                "https://legacy-curly.example/tenant/Example%20O\u{2019}Connor/v1/models".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: "最终地址=https://legacy-curly.example/tenant/Example%20O\u{2019}Connor/v1/models（15 ms）"
                .into(),
        })
        .unwrap();

    let state = AppState {
        coordinator: OperationCoordinator::new(
            shared,
            PathGuard::empty(),
            audit,
            workbench::default_flavor_id(),
        ),
        process_probe: Box::new(Stopped),
    };
    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    // 1. Privacy-mode `get_audit_logs` redacts on the Rust side BEFORE crossing IPC!
    let private_logs: Vec<workbench::AuditRecord> = call_ipc(
        &webview,
        "get_audit_logs",
        serde_json::json!({ "privacyMode": true }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(private_logs.len(), 9);

    // 2. Privacy-mode `export_audit_logs` produces valid JSON matching `get_audit_logs(true)`!
    let exported_json: String = call_ipc(
        &webview,
        "export_audit_logs",
        serde_json::json!({ "privacyMode": true }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    let exported_records: Vec<workbench::AuditRecord> =
        serde_json::from_str(&exported_json).expect("exported audit JSON must parse cleanly");
    assert_eq!(exported_records.len(), 9);
    for idx in 0..9 {
        assert_eq!(
            private_logs[idx].target_path,
            exported_records[idx].target_path
        );
        assert_eq!(
            private_logs[idx].backup_path,
            exported_records[idx].backup_path
        );
        assert_eq!(private_logs[idx].note, exported_records[idx].note);
    }
    for tx_id in ["tx-privacy-8", "tx-privacy-9"] {
        let row = private_logs
            .iter()
            .find(|r| r.tx_id.as_deref() == Some(tx_id))
            .unwrap_or_else(|| panic!("missing {tx_id} in private_logs"));
        assert_eq!(row.target_path, "https://***/***/***/v1/models");
        assert_eq!(row.note, "最终地址=https://***/***/***/v1/models（15 ms）");
    }

    for leak in [
        "John",
        "Connor",
        "Example",
        "legacy-apos.example",
        "legacy-curly.example",
        "Doe",
        "Jane",
        "O\u{2019}Connor",
        "LEGACY_VERIFY_KEY_99",
        "legacy-relay.example",
        "FICTITIOUS_SECRET",
        "FICTITIOUS_QUOTE_SUFFIX",
        "FICTITIOUS_PW",
        "idna-pw.example",
        "idna-host.example",
        "秘密",
        "MARKER",
        "测试密钥",
        "逗号密钥",
        "分号密钥",
        "方括号密钥",
        "内嵌密钥",
        "内部密钥",
        "花括号密钥",
        "尾部密钥",
        "引号客户专域",
        "双弯引号租户",
        "单弯引号租户",
        "紧接汉字租户",
        "直单引号租户",
        "été",
        "%C3%A9t%C3%A9",
        "test.example",
        "sk-targetpathsecret99",
        "sk-standalonenotesecret88",
        "AIzaSyBackupSecret999",
        "brace.example",
        "目标方括号密钥",
        "原始方括号密钥",
        "说明密钥",
        "客户专域",
        "混合专域",
        "目标专域",
        "原始专域",
        "说明专域",
        "单段秘密域",
        "目标单段专域",
        "备注单段专域",
        "中国",
        "comma.example",
        "semi.example",
        "bracket.example",
        "wrapped.example",
        "nested.example",
        "prose.example.com",
        "尾部测试密钥",
        "tail.example",
        "api.example.com",
        "api.service",
    ] {
        assert!(
            !exported_json.contains(leak),
            "IPC export_audit_logs(true) leaked '{leak}': {exported_json}"
        );
        for rec in &private_logs {
            assert!(
                !rec.note.contains(leak)
                    && !rec.target_path.contains(leak)
                    && !rec.backup_path.as_deref().unwrap_or("").contains(leak),
                "IPC get_audit_logs(true) leaked '{leak}': {:?}",
                rec
            );
        }
    }
    let rec1 = private_logs
        .iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-privacy-1"))
        .expect("find tx-privacy-1 in privacy logs");
    let rec2 = private_logs
        .iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-privacy-2"))
        .expect("find tx-privacy-2 in privacy logs");
    let rec3 = private_logs
        .iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-privacy-3"))
        .expect("find tx-privacy-3 in privacy logs");
    let rec4 = private_logs
        .iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-privacy-4"))
        .expect("find tx-privacy-4 in privacy logs");
    let rec5 = private_logs
        .iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-privacy-5"))
        .expect("find tx-privacy-5 in privacy logs");
    assert!(rec1.note.contains("。请重试"));
    assert!(rec1.note.contains("。请重试。"));
    assert!(rec1.note.contains("】，请检查"));
    assert!(rec1.note.contains("】，结束"));
    assert!(rec1.note.contains("请求地址=\"https://***\"，结束"));
    assert!(rec1.note.contains("请求地址=“https://***”，结束"));
    assert!(rec1.note.contains("请求地址=‘https://***’，结束"));
    assert!(rec1.note.contains("地址‘https://***’已停用。"));
    assert!(rec1.note.contains("地址‘https://***/search?***’已停用。"));
    assert!(rec1.note.contains("‘错误：https://***/search?***’已停用。"));
    assert!(rec1.note.contains("地址'https://***'已停用。"));
    assert!(rec1.note.contains("地址'https://***/search?***'已停用。"));
    assert_eq!(rec2.target_path, "https://***/v1");
    assert_eq!(rec2.backup_path.as_deref(), Some("https://***"));
    assert_eq!(rec3.target_path, "https://***/v1?***");
    assert_eq!(rec3.backup_path.as_deref(), Some("https://***"));
    assert_eq!(rec4.target_path, "https://***");
    assert_eq!(rec4.note, "https://***");
    assert_eq!(rec5.target_path, "https://***/v1/***");
    assert_eq!(rec5.backup_path.as_deref(), Some("https://***/v1/***"));
    assert_eq!(rec5.note, "https://***/v1/***");
    let rec6 = private_logs
        .iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-privacy-6"))
        .expect("find tx-privacy-6 in privacy logs");
    assert_eq!(rec6.target_path, "/Users/***/work/app.asar");
    assert_eq!(
        rec6.backup_path.as_deref(),
        Some(r"C:\Users\***\Backups\app.asar.bak")
    );
    assert_eq!(rec6.files[0].target_path, "/Users/***/work/Codex.exe");
    assert_eq!(
        rec6.files[1].target_path,
        r"C:\Users\***\AppData\Local\Codex\app.asar"
    );
    let rec7 = private_logs
        .iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-privacy-7"))
        .expect("find tx-privacy-7 in privacy logs");
    assert_eq!(rec7.target_path, "https://***/***/***/v1/models");

    // 3. Non-privacy mode (`privacyMode: false`) still returns full local records.
    let raw_logs: Vec<workbench::AuditRecord> = call_ipc(
        &webview,
        "get_audit_logs",
        serde_json::json!({ "privacyMode": false }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(raw_logs.len(), 9);
    let raw_rec1 = raw_logs
        .iter()
        .find(|r| r.tx_id.as_deref() == Some("tx-privacy-1"))
        .expect("find tx-privacy-1 in raw logs");
    assert!(raw_rec1.target_path.contains("John O'Connor"));

    drop(webview);
    drop(app);
    let _ = fs::remove_dir_all(&tmp);
}
