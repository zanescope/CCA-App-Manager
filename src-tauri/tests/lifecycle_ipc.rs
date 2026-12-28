//! Desktop Tauri IPC registration tests for full-lifecycle installation & L1-L4 safe uninstall.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use asar_core::fixture::{
    build_synthetic_electron_exe, build_synthetic_host_pe, AsarFixtureBuilder,
};
use cca_app_manager_lib::audit_store::AuditStore;
use cca_app_manager_lib::coordinator::{
    CodexArchiveInstallResult, OperationCoordinator, RelocalizeHandoffStatus,
};
use cca_app_manager_lib::path_guard::PathGuard;
use cca_app_manager_lib::process_guard::ProcessProbe;
use cca_app_manager_lib::{configure, read_current_locale_override, AppState, SharedStateRoot};
use installer::build_zip_from_files;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use workbench::{
    ManagedInstallRecord, UninstallExecutionReport, UninstallPlan, UninstallSelection,
};

struct StaticProbe(Vec<String>);
impl ProcessProbe for StaticProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.clone())
    }
}

const CODEX_JS: &str = r#"
const statsig = { get: (key, fallback) => fallback };
const i18nEnabled = statsig.get("enable_i18n", false);
const menu = [{ label: "New Thread" }, { label: "Quit Codex" }];
"#;

fn file_sha256_hex(path: &Path) -> String {
    let bytes = fs::read(path).unwrap();
    hex::encode(ring::digest::digest(&ring::digest::SHA256, &bytes))
}

fn make_codex_zip(out_zip: &Path, version: &str) {
    let stage = out_zip.with_extension("stage");
    let _ = fs::remove_dir_all(&stage);
    let asar_path = stage.join("resources").join("app.asar");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("codex-desktop", version)
        .add_text("dist/main.js", CODEX_JS);
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    let asar_bytes = fs::read(&asar_path).unwrap();
    let exe_bytes = build_synthetic_host_pe(&[("app.asar", &header_sha)]);
    let _ = fs::remove_dir_all(&stage);

    let mut files = BTreeMap::new();
    files.insert("Codex.exe".to_string(), exe_bytes);
    files.insert("resources/app.asar".to_string(), asar_bytes);
    fs::write(out_zip, build_zip_from_files(&files).unwrap()).unwrap();
}

fn fresh_base(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cca-ipc-lifecycle-{name}-{}-{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis() * 1_000_000)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

#[test]
fn desktop_ipc_exercises_codex_archive_install_managed_list_and_tiered_uninstall() {
    let base = fresh_base("roundtrip");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let chat_file = codex_home.join("history.sqlite");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    fs::write(&chat_file, b"KEEP-CHATS").unwrap();

    let zip_v1 = downloads.join("codex-1.4.0.zip");
    make_codex_zip(&zip_v1, "1.4.0");
    let dest = apps_dir.join("codex-desktop");

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();

    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("shared")),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone()),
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

    // 1. Read-only list before any install is empty and creates zero files
    let empty_list: Vec<ManagedInstallRecord> =
        invoke("list_managed_installations", serde_json::json!({}))
            .unwrap()
            .deserialize()
            .unwrap();
    assert!(empty_list.is_empty());

    // A valid ASAR integrity marker alone is not a CPU identity. Keep
    // the original marker-only fixture as an explicit refusal case.
    let unknown = downloads.join("unidentified.zip");
    let (asar, hash) = AsarFixtureBuilder::new()
        .with_package_version("codex-desktop", "1.4.0")
        .add_text("dist/main.js", CODEX_JS)
        .build_bytes()
        .unwrap();
    let files = BTreeMap::from([
        ("resources/app.asar".to_owned(), asar),
        (
            "Codex.exe".to_owned(),
            build_synthetic_electron_exe(&[("app.asar", &hash)]),
        ),
    ]);
    fs::write(&unknown, build_zip_from_files(&files).unwrap()).unwrap();
    let rejected=invoke("import_local_codex_archive",serde_json::json!({
        "archivePath":unknown,"destRoot":dest,"autoRelocalize":true,"acceptUnverifiedUpgrade":false,
    })).unwrap_err();
    assert_eq!(rejected["code"], "integrity_mismatch");
    assert!(!dest.exists());

    // 2. Import local Codex archive & auto-localize via IPC
    let installed: CodexArchiveInstallResult = invoke(
        "import_local_codex_archive",
        serde_json::json!({
            "archivePath": &zip_v1,
            "destRoot": &dest,
            "autoRelocalize": true,
            "acceptUnverifiedUpgrade": false,
            // Older callers omit the locale and receive the standard zh-CN installation.
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(installed.detected_version, "1.4.0");
    assert_eq!(
        installed.relocalize_status,
        RelocalizeHandoffStatus::Applied
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );

    // 3. Managed list now contains the installed Codex portable app, and `app-install` audit has real version!
    let managed: Vec<ManagedInstallRecord> =
        invoke("list_managed_installations", serde_json::json!({}))
            .unwrap()
            .deserialize()
            .unwrap();
    assert_eq!(managed.len(), 1);
    let install_id = managed[0].install_id.clone();

    let audits: Vec<workbench::AuditRecord> = invoke("get_audit_logs", serde_json::json!({}))
        .unwrap()
        .deserialize()
        .unwrap();
    let app_install = audits
        .iter()
        .find(|r| r.action == "app-install")
        .expect("app-install audit must exist");
    assert!(
        app_install.note.contains("1.4.0") && !app_install.note.contains("pending"),
        "app-install audit must contain real version 1.4.0, got: {}",
        app_install.note
    );

    // 4. L4 uninstall without confirm_l4_data_loss is rejected via IPC
    let unconfirmed_l4 = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: false,
    };
    let l4_plan: UninstallPlan = invoke(
        "preview_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "selection": &unconfirmed_l4,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert!(l4_plan.l4_confirmation_required);

    let l4_err = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "expectedPlan": &l4_plan,
            "selection": &unconfirmed_l4,
        }),
    )
    .unwrap_err();
    assert!(
        l4_err.to_string().contains("二次确认") || l4_err.to_string().contains("L4"),
        "expected L4 confirmation error, got {l4_err}"
    );

    // 5. Preview v1.4.0 default plan, then upgrade to v1.5.0 -> stale v1.4.0 plan MUST be rejected!
    let default_sel = UninstallSelection::default();
    let stale_plan_v14: UninstallPlan = invoke(
        "preview_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "selection": &default_sel,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(stale_plan_v14.preserved_user_data, vec![codex_home.clone()]);

    let zip_v2 = downloads.join("codex-1.5.0.zip");
    make_codex_zip(&zip_v2, "1.5.0");
    let missing_sha_err = invoke(
        "import_local_codex_archive",
        serde_json::json!({
            "archivePath": &zip_v2,
            "destRoot": &dest,
            "autoRelocalize": true,
            "acceptUnverifiedUpgrade": true,
            "locale": "zh-CN",
        }),
    )
    .unwrap_err();
    assert!(
        missing_sha_err.to_string().contains("SHA-256"),
        "acceptUnverifiedUpgrade without expectedSha256 must fail closed, got {missing_sha_err}"
    );
    let zip_v2_sha = file_sha256_hex(&zip_v2);
    for invalid in ["../codex", "1.4.9"] {
        let err = invoke(
            "import_local_codex_archive",
            serde_json::json!({
                "archivePath": &zip_v2,
                "destRoot": &dest,
                "expectedSha256": &zip_v2_sha,
                "catalogVersion": invalid,
            }),
        )
        .unwrap_err();
        assert!(err.to_string().contains("版本"), "{err}");
    }
    let upgraded: CodexArchiveInstallResult = invoke(
        "import_local_codex_archive",
        serde_json::json!({
            "archivePath": &zip_v2,
            "destRoot": &dest,
            "expectedSha256": &zip_v2_sha,
            "catalogVersion": "1.5.0",
            "autoRelocalize": true,
            "acceptUnverifiedUpgrade": true,
            "locale": "zh-CN",
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(upgraded.detected_version, "1.5.0");

    // Stale v1.4.0 plan MUST fail!
    let stale_err = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "expectedPlan": &stale_plan_v14,
            "selection": &default_sel,
        }),
    )
    .unwrap_err();
    assert!(
        stale_err.to_string().contains("重新预览") || stale_err.to_string().contains("变化"),
        "expected stale plan rejection, got {stale_err}"
    );
    assert!(dest.is_dir(), "upgraded v1.5.0 install must remain intact");

    // Mismatched installId vs expectedPlan MUST fail!
    let mismatch_err = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": "wrong-target-id",
            "expectedPlan": &stale_plan_v14,
            "selection": &default_sel,
        }),
    )
    .unwrap_err();
    assert!(
        mismatch_err.to_string().contains("不一致"),
        "expected mismatched target rejection, got {mismatch_err}"
    );

    // 6. Re-preview fresh v1.5.0 plan & execute via IPC -> user data & chats preserved!
    let fresh_plan_v15: UninstallPlan = invoke(
        "preview_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "selection": &default_sel,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(fresh_plan_v15.version, "1.5.0");
    assert_ne!(fresh_plan_v15.plan_digest, stale_plan_v14.plan_digest);

    let report: UninstallExecutionReport = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "expectedPlan": &fresh_plan_v15,
            "selection": &default_sel,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert!(!dest.exists());
    assert_eq!(report.preserved_user_data, vec![codex_home]);
    assert_eq!(fs::read(&chat_file).unwrap(), b"KEEP-CHATS");
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&cfg_path).unwrap()).unwrap(),
        None
    );

    let _ = fs::remove_dir_all(&base);
}

fn make_codex_zip_custom(out_zip: &Path, version: &str, extra_comment: &str, nested_app_dir: bool) {
    let stage = out_zip.with_extension("stage");
    let _ = fs::remove_dir_all(&stage);
    let asar_path = stage.join("resources").join("app.asar");
    let main_js = format!("{CODEX_JS}\n// {extra_comment}\n");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("codex-desktop", version)
        .add_text("dist/main.js", &main_js);
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    let asar_bytes = fs::read(&asar_path).unwrap();
    let exe_bytes = build_synthetic_host_pe(&[("app.asar", &header_sha)]);
    let _ = fs::remove_dir_all(&stage);

    let mut files = BTreeMap::new();
    if nested_app_dir {
        files.insert("app/Codex.exe".to_string(), exe_bytes);
        files.insert("app/resources/app.asar".to_string(), asar_bytes);
    } else {
        files.insert("Codex.exe".to_string(), exe_bytes);
        files.insert("resources/app.asar".to_string(), asar_bytes);
    }
    fs::write(out_zip, build_zip_from_files(&files).unwrap()).unwrap();
}

#[test]
fn desktop_ipc_rejects_stale_plan_after_same_version_different_content_republish() {
    let base = fresh_base("same_ver_sha");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    let zip_a = downloads.join("codex-1.4.0-buildA.zip");
    let zip_b = downloads.join("codex-1.4.0-buildB.zip");
    make_codex_zip_custom(&zip_a, "1.4.0", "build-A", false);
    make_codex_zip_custom(&zip_b, "1.4.0", "build-B-repackaged", false);
    let dest = apps_dir.join("codex-desktop");

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("shared")),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path),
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

    let _: CodexArchiveInstallResult = invoke(
        "import_local_codex_archive",
        serde_json::json!({
            "archivePath": &zip_a,
            "destRoot": &dest,
            "autoRelocalize": false,
            "acceptUnverifiedUpgrade": false,
            "locale": "zh-CN",
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();

    let managed: Vec<ManagedInstallRecord> =
        invoke("list_managed_installations", serde_json::json!({}))
            .unwrap()
            .deserialize()
            .unwrap();
    let install_id = managed[0].install_id.clone();
    let default_sel = UninstallSelection::default();

    // Preview build A (v1.4.0)
    let plan_a: UninstallPlan = invoke(
        "preview_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "selection": &default_sel,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();

    // Republish SAME version string "1.4.0" with different build-B package bytes!
    let zip_b_sha = file_sha256_hex(&zip_b);
    let _: CodexArchiveInstallResult = invoke(
        "import_local_codex_archive",
        serde_json::json!({
            "archivePath": &zip_b,
            "destRoot": &dest,
            "expectedSha256": &zip_b_sha,
            "autoRelocalize": false,
            "acceptUnverifiedUpgrade": true,
            "locale": "zh-CN",
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();

    // Executing stale build-A plan MUST be rejected even though version string is still "1.4.0"!
    let stale_err = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "expectedPlan": &plan_a,
            "selection": &default_sel,
        }),
    )
    .unwrap_err();
    assert!(
        stale_err.to_string().contains("重新预览") || stale_err.to_string().contains("变化"),
        "same-version different-SHA stale plan must be rejected via IPC, got {stale_err}"
    );
    assert!(dest.is_dir());

    // Fresh preview reflects new artifactSha256 and executes cleanly
    let plan_b: UninstallPlan = invoke(
        "preview_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "selection": &default_sel,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_ne!(plan_b.artifact_sha256, plan_a.artifact_sha256);
    assert_ne!(plan_b.plan_digest, plan_a.plan_digest);

    let _: UninstallExecutionReport = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "expectedPlan": &plan_b,
            "selection": &default_sel,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert!(!dest.exists());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn desktop_ipc_restart_recovers_absent_dest_upgrade_and_nested_app_layout_via_scan_and_localize() {
    let base = fresh_base("ipc_restart_rec");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    let probe = StaticProbe(vec![]);

    let run_ipc_restart_and_localize =
        |shared_dir: &Path,
         audit_path: &Path,
         expected_suffix: &str,
         expected_ver: &str,
         expected_audit_action: &str| {
            let guard = PathGuard::empty();
            guard.allow_root(&apps_dir).unwrap();
            guard.allow_root(&codex_home).unwrap();
            let state = AppState {
                coordinator: OperationCoordinator::new(
                    SharedStateRoot::with_base_dir(shared_dir.to_path_buf()),
                    guard,
                    AuditStore::open(audit_path.to_path_buf()),
                    workbench::default_flavor_id(),
                )
                .with_codex_config_path(cfg_path.clone()),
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

            // 1. Real desktop IPC `scan_all_apps` discovers the crashed publish target!
            let scan_val: serde_json::Value =
                invoke("scan_all_apps", serde_json::json!({ "manual": false }))
                    .unwrap()
                    .deserialize()
                    .unwrap();
            assert_eq!(scan_val["codex"]["detected"], serde_json::json!(true));
            let scanned_asar = scan_val["codex"]["asarPath"]
                .as_str()
                .expect("scan_all_apps must return asarPath for crashed publish");
            let normalized_asar = scanned_asar.replace('\\', "/");
            assert!(
                normalized_asar.ends_with(expected_suffix),
                "expected scanned asar ending with `{expected_suffix}`, got `{normalized_asar}`"
            );

            // 2. Real desktop IPC `localize_codex` recovers `dir-publish.json` FIRST and localizes cleanly!
            let loc_res: cca_app_manager_lib::coordinator::CodexLocalizeResult = invoke(
                "localize_codex",
                serde_json::json!({
                    "asarPath": scanned_asar,
                    "locale": "zh-CN",
                    "forceLocaleOverride": false,
                    "patchConfigToml": true,
                    "overridePackDir": null,
                }),
            )
            .unwrap()
            .deserialize()
            .unwrap();
            assert_eq!(
                loc_res.i18n_gate.status,
                cca_app_manager_lib::I18nGateStatus::Patched
            );

            let managed: Vec<ManagedInstallRecord> =
                invoke("list_managed_installations", serde_json::json!({}))
                    .unwrap()
                    .deserialize()
                    .unwrap();
            assert_eq!(managed.len(), 1);
            assert_eq!(managed[0].version, expected_ver);

            let audits: Vec<workbench::AuditRecord> =
                invoke("get_audit_logs", serde_json::json!({}))
                    .unwrap()
                    .deserialize()
                    .unwrap();
            let matching_audits: Vec<_> = audits
                .iter()
                .filter(|r| r.action == expected_audit_action)
                .collect();
            assert_eq!(matching_audits.len(), 1);
            assert!(matching_audits[0].note.contains(expected_ver));
        };

    // --- Scenario A: Upgrade crashes at `AfterOldMovedBeforeOldMovedJournal` (`dest` temporarily ABSENT!) ---
    {
        let shared_a = base.join("shared_a");
        let audit_a = base.join("audit_a.jsonl");
        let dest_a = apps_dir.join("codex-absent-dest");
        let zip_v1 = downloads.join("flat-1.0.0.zip");
        let zip_v2 = downloads.join("flat-2.0.0.zip");
        make_codex_zip_custom(&zip_v1, "1.0.0", "v1", false);
        make_codex_zip_custom(&zip_v2, "2.0.0", "v2", false);

        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_a.clone()),
            guard,
            AuditStore::open(audit_a.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone());

        // Fresh v1 install (without localization so v2 localize starts clean on v2)
        coord
            .install_or_update_codex_portable_from_archive(
                &zip_v1,
                &dest_a,
                &workbench::coordinator::CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..Default::default()
                },
                &workbench::ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();

        // Upgrade to v2 crashes right after moving `dest` to `.old` (`dest` is now ABSENT on disk!)
        let err = coord
            .install_or_update_codex_portable_from_archive_with_fault(
                &zip_v2,
                &dest_a,
                &workbench::coordinator::CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..Default::default()
                },
                None,
                &workbench::ConservativeDefaultSignatureVerifier,
                &probe,
                workbench::DirPublishFault::AfterOldMovedBeforeOldMovedJournal,
            )
            .unwrap_err();
        assert!(err.message.contains("AfterOldMovedBeforeOldMovedJournal"));
        assert!(
            !dest_a.exists(),
            "dest must be temporarily absent after OldMovedAside crash"
        );

        // Delete BOTH `.zip` files before restarting desktop app!
        fs::remove_file(&zip_v1).unwrap();
        fs::remove_file(&zip_v2).unwrap();

        run_ipc_restart_and_localize(
            &shared_a,
            &audit_a,
            "/resources/app.asar",
            "2.0.0",
            "app-update",
        );
        assert!(dest_a.join("resources").join("app.asar").is_file());
    }

    // --- Scenario B: Nested `app/resources/app.asar` + `app/Codex.exe` crashes after rename ---
    {
        let shared_b = base.join("shared_b");
        let audit_b = base.join("audit_b.jsonl");
        let dest_b = apps_dir.join("codex-nested-layout");
        let zip_nested = downloads.join("nested-1.8.0.zip");
        make_codex_zip_custom(&zip_nested, "1.8.0", "nested", true);

        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_b.clone()),
            guard,
            AuditStore::open(audit_b.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone());

        let err = coord
            .install_or_update_codex_portable_from_archive_with_fault(
                &zip_nested,
                &dest_b,
                &workbench::coordinator::CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..Default::default()
                },
                None,
                &workbench::ConservativeDefaultSignatureVerifier,
                &probe,
                workbench::DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
            )
            .unwrap_err();
        assert!(err
            .message
            .contains("AfterNewRenamedBeforeNewPublishedJournal"));
        fs::remove_file(&zip_nested).unwrap();

        run_ipc_restart_and_localize(
            &shared_b,
            &audit_b,
            "/app/resources/app.asar",
            "1.8.0",
            "app-install",
        );
        assert!(dest_b
            .join("app")
            .join("resources")
            .join("app.asar")
            .is_file());
    }

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn desktop_ipc_interrupted_l4_uninstall_resumes_directly_from_fresh_tab2_default_preview() {
    let base = fresh_base("ipc_l4_resume");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    let chat_file = codex_home.join("history.sqlite");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();
    fs::write(&chat_file, b"L4-CHATS-PERSISTED").unwrap();

    let zip_v1 = downloads.join("codex-1.4.0.zip");
    make_codex_zip(&zip_v1, "1.4.0");
    let dest = apps_dir.join("codex-l4-resume");
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let probe = StaticProbe(vec![]);

    // 1. Install v1.4.0 and crash an L4-confirmed uninstall right after writing `uninstall-tx.json`!
    let install_id;
    let orig_l4_digest;
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone());

        coord
            .install_or_update_codex_portable_from_archive(
                &zip_v1,
                &dest,
                &workbench::coordinator::CodexArchiveInstallOptions::default(),
                &workbench::ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();
        install_id = coord.list_managed_installations().unwrap()[0]
            .install_id
            .clone();

        let l4_sel = UninstallSelection {
            include_l2_tool_state: true,
            include_l3_caches: false,
            include_l4_user_data: true,
            confirm_l4_data_loss: true,
        };
        let l4_plan = coord
            .preview_managed_uninstall(&install_id, &l4_sel, &[], &[])
            .unwrap();
        orig_l4_digest = l4_plan.plan_digest.clone();
        let crash_err = coord
            .execute_managed_uninstall_with_fault(
                &install_id,
                &l4_plan,
                &l4_sel,
                &[],
                &[],
                &probe,
                workbench::UninstallFault::BeforeDeleteAfterJournal,
            )
            .unwrap_err();
        assert!(
            crash_err.message.contains("BeforeDeleteAfterJournal"),
            "unexpected pre-delete error: {crash_err}"
        );
    }
    assert!(
        chat_file.is_file(),
        "L4 files untouched at pre-delete crash"
    );

    // 2. Restart desktop app with brand-new AppState (fresh Tab 2 defaults to L4=false)!
    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir),
            guard,
            AuditStore::open(audit_path),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path),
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

    // 3. Fresh Tab 2 first preview click sends DEFAULT selection (L4=false) ->
    //    backend MUST return the persisted interrupted L4 plan so the UI never dead-ends!
    let default_sel = UninstallSelection::default();
    let resumed_plan: UninstallPlan = invoke(
        "preview_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "selection": &default_sel,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert!(resumed_plan.resuming_interrupted_tx);
    assert_eq!(resumed_plan.plan_digest, orig_l4_digest);
    assert!(resumed_plan.effective_selection.include_l4_user_data);
    assert!(!resumed_plan.effective_selection.confirm_l4_data_loss);
    assert!(resumed_plan.l4_confirmation_required);
    assert!(resumed_plan
        .items
        .iter()
        .any(|i| i.tier == workbench::UninstallTier::L4UserDataAndChats && i.will_remove));

    // 4a. Executing with mismatched default selection MUST fail without touching L4!
    let mismatch_err = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "expectedPlan": &resumed_plan,
            "selection": &default_sel,
        }),
    )
    .unwrap_err();
    assert!(
        mismatch_err.to_string().contains("不一致")
            || mismatch_err.to_string().contains("重新预览"),
        "expected tier mismatch refusal, got {mismatch_err}"
    );
    assert!(chat_file.is_file());

    // 4b. Executing with synced `effective_selection` BEFORE re-checking L4 confirm MUST fail!
    let unconfirmed_err = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "expectedPlan": &resumed_plan,
            "selection": &resumed_plan.effective_selection,
        }),
    )
    .unwrap_err();
    assert!(
        unconfirmed_err.to_string().contains("二次确认")
            || unconfirmed_err.to_string().contains("L4"),
        "expected L4 confirmation refusal, got {unconfirmed_err}"
    );
    assert!(chat_file.is_file());

    // 5. User re-checks L4 confirmation in Tab 2 -> execute completes cleanly!
    let confirmed_sel = UninstallSelection {
        confirm_l4_data_loss: true,
        ..resumed_plan.effective_selection.clone()
    };
    let report: UninstallExecutionReport = invoke(
        "execute_uninstall_plan",
        serde_json::json!({
            "installId": &install_id,
            "expectedPlan": &resumed_plan,
            "selection": &confirmed_sel,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(report.install_id, install_id);
    assert!(!dest.exists());
    assert!(!codex_home.exists());

    let managed_after: Vec<ManagedInstallRecord> =
        invoke("list_managed_installations", serde_json::json!({}))
            .unwrap()
            .deserialize()
            .unwrap();
    assert!(managed_after.is_empty());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn desktop_ipc_scan_prioritizes_pending_recovery_install_over_later_registered_copy() {
    let base = fresh_base("ipc_multi_scan");
    let downloads = base.join("downloads");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&downloads).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    let zip_v1 = downloads.join("codex-1.0.0.zip");
    let zip_v2 = downloads.join("codex-2.0.0.zip");
    make_codex_zip_custom(&zip_v1, "1.0.0", "v1", false);
    make_codex_zip_custom(&zip_v2, "2.0.0", "v2", false);

    let dest_a = apps_dir.join("codex-a");
    let dest_b = apps_dir.join("codex-b");
    let shared_dir = base.join("shared");
    let audit_path = base.join("audit.jsonl");
    let probe = StaticProbe(vec![]);

    // 1. Register A FIRST, then register B LATER, then crash an upgrade on A so A is pending recovery!
    {
        let guard = PathGuard::empty();
        guard.allow_root(&apps_dir).unwrap();
        guard.allow_root(&codex_home).unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir.clone()),
            guard,
            AuditStore::open(audit_path.clone()),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path.clone());

        coord
            .install_or_update_codex_portable_from_archive(
                &zip_v1,
                &dest_a,
                &workbench::coordinator::CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..Default::default()
                },
                &workbench::ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();
        coord
            .install_or_update_codex_portable_from_archive(
                &zip_v1,
                &dest_b,
                &workbench::coordinator::CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..Default::default()
                },
                &workbench::ConservativeDefaultSignatureVerifier,
                &probe,
            )
            .unwrap();

        // Crash upgrade of A at `AfterNewRenamedBeforeNewPublishedJournal` (A has pending dir-publish.json!)
        let err = coord
            .install_or_update_codex_portable_from_archive_with_fault(
                &zip_v2,
                &dest_a,
                &workbench::coordinator::CodexArchiveInstallOptions {
                    auto_relocalize: false,
                    ..Default::default()
                },
                None,
                &workbench::ConservativeDefaultSignatureVerifier,
                &probe,
                workbench::DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
            )
            .unwrap_err();
        assert!(err
            .message
            .contains("AfterNewRenamedBeforeNewPublishedJournal"));
    }
    fs::remove_file(&zip_v1).unwrap();
    fs::remove_file(&zip_v2).unwrap();

    // 2. Restart desktop app -> `scan_all_apps` MUST prioritize pending-recovery A over later-registered B!
    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared_dir),
            guard,
            AuditStore::open(audit_path),
            workbench::default_flavor_id(),
        )
        .with_codex_config_path(cfg_path),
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

    let scan_val: serde_json::Value =
        invoke("scan_all_apps", serde_json::json!({ "manual": false }))
            .unwrap()
            .deserialize()
            .unwrap();
    let scanned_root = scan_val["codex"]["installRoot"]
        .as_str()
        .expect("scan must return codex installRoot")
        .replace('\\', "/");
    assert!(
        scanned_root.ends_with("/codex-a"),
        "pending-recovery install A must take priority over later-registered B, got {scanned_root}"
    );
    let scanned_asar_a = scan_val["codex"]["asarPath"].as_str().unwrap().to_string();

    // Localize A -> recovers A's pending publish to v2.0.0 cleanly, while B also remains registered & localizable!
    let loc_a: cca_app_manager_lib::coordinator::CodexLocalizeResult = invoke(
        "localize_codex",
        serde_json::json!({
            "asarPath": &scanned_asar_a,
            "locale": "zh-CN",
            "forceLocaleOverride": false,
            "patchConfigToml": true,
            "overridePackDir": null,
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(
        loc_a.i18n_gate.status,
        cca_app_manager_lib::I18nGateStatus::Patched
    );

    let managed: Vec<ManagedInstallRecord> =
        invoke("list_managed_installations", serde_json::json!({}))
            .unwrap()
            .deserialize()
            .unwrap();
    let rec_a = managed
        .iter()
        .find(|r| {
            r.install_root
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("/codex-a")
        })
        .expect("record A must exist");
    assert_eq!(rec_a.version, "2.0.0");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn desktop_ipc_quit_policy_operation_snapshot_and_codex_portable_launch_plan() {
    let base = fresh_base("m2_2h_ipc");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    // Create a Codex 26.915+ nested portable installation with `codexWindowsAppContainedCore: "1"`
    // and bundled `app/resources/codex.exe`.
    let dest = apps_dir.join("codex-nested-26915");
    let nested = dest.join("app");
    fs::create_dir_all(nested.join("resources")).unwrap();
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"name":"codex-desktop","version":"26.915.31029","codexWindowsAppContainedCore":"1"}"#,
        )
        .add_text("dist/main.js", CODEX_JS);
    let header_sha = builder
        .write_to_disk(&nested.join("resources").join("app.asar"))
        .unwrap();
    let real_exe = nested.join("ChatGPT.exe");
    fs::write(
        &real_exe,
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();
    let bundled_cli = nested.join("resources").join("codex.exe");
    fs::write(&bundled_cli, b"BUNDLED-CODEX-CLI").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    guard
        .register_writable_installation(cca_app_manager_lib::InstallTargetFiles {
            app: "codex".into(),
            install_root: dest.clone(),
            primary_asar: nested.join("resources").join("app.asar"),
            secondary_asar: None,
            exe_path: Some(real_exe.clone()),
            explicit_app_version: None,
        })
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path);

    let state = AppState {
        coordinator,
        process_probe: Box::new(StaticProbe(vec![])),
    };
    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .expect("build mock Tauri app");
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("build mock webview");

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

    // 1. Idle state: operation snapshot is Idle and quit policy returns Allow / Confirm.
    let idle_snap: workbench::ActiveOperationSnapshot =
        invoke("get_operation_snapshot", serde_json::json!({}))
            .unwrap()
            .deserialize()
            .unwrap();
    assert!(!idle_snap.busy);
    assert_eq!(idle_snap.phase, workbench::OperationPhase::Idle);
    let allow: workbench::QuitPolicy = invoke(
        "evaluate_quit_policy",
        serde_json::json!({ "forceQuit": false, "confirmClose": false }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(allow, workbench::QuitPolicy::Allow);

    // 2. Active `Committing` phase: quit policy MUST return `Block` (and forceQuit overrides).
    {
        use tauri::Manager;
        let managed_state = app.state::<AppState>();
        let phase_guard = managed_state.coordinator.operation_tracker.enter(
            "codex-localize",
            "tx-ipc-commit",
            workbench::OperationPhase::Committing,
        );
        let blocked: workbench::QuitPolicy = invoke(
            "evaluate_quit_policy",
            serde_json::json!({ "forceQuit": false, "confirmClose": false }),
        )
        .unwrap()
        .deserialize()
        .unwrap();
        assert!(matches!(
            blocked,
            workbench::QuitPolicy::Block {
                phase: workbench::OperationPhase::Committing,
                ..
            }
        ));
        let forced: workbench::QuitPolicy = invoke(
            "evaluate_quit_policy",
            serde_json::json!({ "forceQuit": true, "confirmClose": true }),
        )
        .unwrap()
        .deserialize()
        .unwrap();
        assert_eq!(forced, workbench::QuitPolicy::Allow);
        drop(phase_guard);
    }

    // 3. `plan_codex_portable_launch` resolves nested `ChatGPT.exe`, detects `requiresBundledCli`,
    //    locates bundled `resources/codex.exe`, and disables Sparkle!
    let launch_spec: workbench::CodexPortableLaunchSpec = invoke(
        "plan_codex_portable_launch",
        serde_json::json!({ "installRoot": dest.display().to_string() }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert!(launch_spec.requires_bundled_cli);
    assert!(launch_spec.disable_sparkle);
    assert!(launch_spec.clear_registered_core_env);
    assert_eq!(
        launch_spec.exe_path.canonicalize().unwrap(),
        real_exe.canonicalize().unwrap()
    );
    assert_eq!(
        launch_spec
            .bundled_cli_path
            .as_ref()
            .unwrap()
            .canonicalize()
            .unwrap(),
        bundled_cli.canonicalize().unwrap()
    );

    // 4. `launch_codex_portable` rejects any unauthorized path via `PathGuard` before spawning!
    let unauth_err = invoke(
        "launch_codex_portable",
        serde_json::json!({ "installRoot": base.join("unscanned-dir").display().to_string() }),
    );
    assert!(
        unauth_err.is_err(),
        "launch_codex_portable must reject unscanned paths via PathGuard"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn desktop_ipc_production_signature_verifier_routes_codex_safely_for_unsigned_fixture() {
    let base = fresh_base("m2_2h_prod_sig");
    let apps_dir = base.join("apps");
    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    let cfg_path = codex_home.join("config.toml");
    fs::write(&cfg_path, "model = \"o3\"\n").unwrap();

    let dest = apps_dir.join("codex-unsigned");
    fs::create_dir_all(dest.join("resources")).unwrap();
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("codex-desktop", "1.9.0")
        .add_text("dist/main.js", CODEX_JS);
    let asar_path = dest.join("resources").join("app.asar");
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    let exe_path = dest.join("Codex.exe");
    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&apps_dir).unwrap();
    guard.allow_root(&codex_home).unwrap();
    guard
        .register_writable_installation(cca_app_manager_lib::InstallTargetFiles {
            app: "codex".into(),
            install_root: dest.clone(),
            primary_asar: asar_path.clone(),
            secondary_asar: None,
            exe_path: Some(exe_path),
            explicit_app_version: None,
        })
        .unwrap();

    // Wire PRODUCTION `SignatureVerifierRegistry` into `OperationCoordinator` (same as `AppState::production()`).
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(cfg_path)
    .with_signature_verifiers(workbench::SignatureVerifierRegistry::production());

    let state = AppState {
        coordinator,
        process_probe: Box::new(StaticProbe(vec![])),
    };
    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .expect("build mock Tauri app");
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("build mock webview");

    let backup_rec: workbench::AuditRecord = get_ipc_response(
        &webview,
        InvokeRequest {
            cmd: "create_asar_backup".into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: InvokeBody::Json(serde_json::json!({
                "app": "codex",
                "asarPath": asar_path.display().to_string(),
            })),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .unwrap()
    .deserialize()
    .unwrap();

    // Real Authenticode verifier on Windows inspects the unsigned synthetic EXE and MUST classify
    // it conservatively as `RecordedLocalInitialBaseline` (NEVER falsely `VerifiedOfficialBaseline`).
    assert_eq!(backup_rec.action, "backup");
    assert!(
        backup_rec.note.contains("RecordedLocalInitialBaseline"),
        "unsigned fixture under production verifier must not claim official provenance: {}",
        backup_rec.note
    );

    let _ = fs::remove_dir_all(&base);
}
