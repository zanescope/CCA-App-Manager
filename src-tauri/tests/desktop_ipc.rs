//! Exercise the desktop command registration, JSON argument names, and normal restore path
//! with local fixtures and a stopped process probe.
use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
use cca_app_manager_lib::{
    audit_store::AuditStore, configure, coordinator::OperationCoordinator, path_guard::PathGuard,
    process_guard::ProcessProbe, AppState, AuditRecord, InstallTargetFiles, SharedStateRoot,
};
use std::{fs, path::Path};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
use tauri::webview::InvokeRequest;

struct Stopped;

impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

fn install(asar: &Path, exe: &Path, version: &str) {
    let mut archive = AsarFixtureBuilder::new();
    archive
        .with_package_version("claude", version)
        .add_text("main.js", version);
    let hash = archive.write_to_disk(asar).unwrap();
    fs::write(exe, build_synthetic_electron_exe(&[("app.asar", &hash)])).unwrap();
}

#[test]
fn desktop_restore_refuses_stale_backup_after_upgrade() {
    let tmp = std::env::temp_dir().join(format!("cca-ipc-restore-{}", std::process::id()));
    let root = tmp.join("Claude");
    let asar = root.join("resources/app.asar");
    let exe = root.join("Claude.exe");
    install(&asar, &exe, "1.0.0");
    let guard = PathGuard::empty();
    guard
        .set_detected_installations(vec![InstallTargetFiles {
            app: "claude".into(),
            install_root: root,
            primary_asar: asar.clone(),
            secondary_asar: None,
            exe_path: Some(exe.clone()),
            explicit_app_version: None,
        }])
        .unwrap();
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(tmp.join("shared")),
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
    let invoke = |cmd: &str| {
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
                body: InvokeBody::Json(serde_json::json!({"app": "claude", "asarPath": &asar})),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
    };

    let old = fs::read(&asar).unwrap();
    fs::write(asar.with_extension("asar.cca.bak"), &old).unwrap();
    assert!(invoke("restore_claude_localization").is_err());
    let backup = invoke("create_asar_backup")
        .unwrap()
        .deserialize::<AuditRecord>()
        .unwrap();
    assert_eq!(backup.files.len(), 2);
    let restored = invoke("restore_claude_localization")
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
    let restore = invoke("get_audit_logs")
        .unwrap()
        .deserialize::<Vec<AuditRecord>>()
        .unwrap()
        .into_iter()
        .find(|r| {
            r.tx_id
                .as_deref()
                .is_some_and(|id| Some(id) == restored["txId"].as_str())
        })
        .unwrap();
    assert_eq!(restore.files.len(), 2);

    install(&asar, &exe, "2.0.0");
    let upgraded = (fs::read(&asar).unwrap(), fs::read(&exe).unwrap());
    assert_ne!(old, upgraded.0);
    let error = invoke("restore_claude_localization")
        .unwrap_err()
        .to_string();
    assert!(error.contains("UnverifiedVersionChange"), "{error}");
    assert_eq!(
        upgraded,
        (fs::read(&asar).unwrap(), fs::read(&exe).unwrap())
    );
    drop(webview);
    drop(app);
    fs::remove_dir_all(tmp).unwrap();
}
