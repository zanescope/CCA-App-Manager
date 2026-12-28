//! Full restore must not strand a protected gateway when it removes the portal.
#![cfg(windows)]

use std::fs;

use cca_app_manager_lib::{
    audit_store::AuditStore,
    configure_with_connections,
    connections::ConnectionIpcState,
    coordinator::{AntigravityLocalizeOptions, OperationCoordinator},
    flavor::BuildFlavor,
    path_guard::PathGuard,
    process_guard::ProcessProbe,
    AppState, InstallTargetFiles, SharedStateRoot,
};
use tauri::{
    ipc::{CallbackFn, InvokeBody},
    test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY},
    webview::InvokeRequest,
};
use workbench::{ConnectionError, CredentialVault, SecretBytes};

#[path = "../../crates/workbench/tests/support/antigravity_fixture.rs"]
mod fixture;

struct Stopped;
impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

// Exercise the protected route policy, never the user's real credential store.
struct IsolatedVault;
impl CredentialVault for IsolatedVault {
    fn is_system_vault(&self) -> bool {
        true
    }
    fn get(&self, _: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        panic!("an absent or malformed pointer cannot authorize reading credentials")
    }
    fn put(&self, _: &str, _: &[u8]) -> Result<(), ConnectionError> {
        panic!("unexpected credential publication")
    }
    fn remove(&self, _: &str) -> Result<(), ConnectionError> {
        panic!("unexpected credential deletion")
    }
}

fn check_restore(command: &str, portal: bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Antigravity");
    let archive = root.join("resources/app.asar");
    let stock = fixture::antigravity_asar("2.38.0");
    fs::create_dir_all(archive.parent().unwrap()).unwrap();
    fs::write(&archive, &stock).unwrap();
    fs::write(root.join("Antigravity.exe"), b"UNCHANGED").unwrap();
    let guard = PathGuard::empty();
    guard.allow_root(&root).unwrap();
    let target = InstallTargetFiles {
        app: "antigravity".into(),
        install_root: root.clone(),
        primary_asar: archive.clone(),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: Some("2.38.0".into()),
    };
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(temp.path().join("state")),
        guard,
        AuditStore::open(temp.path().join("audit.jsonl")),
        "projection-test",
    )
    .with_antigravity_route_mirror(true);
    let verifier = coord.signature_verifier_for("antigravity");
    coord
        .execute_guarded_antigravity_localize(
            &target,
            &AntigravityLocalizeOptions {
                clear_caches: false,
                cache_data_roots: Some(vec![]),
                ..Default::default()
            },
            "projection-language",
            verifier.as_ref(),
            &Stopped,
        )
        .unwrap();
    if portal {
        coord
            .apply_antigravity_in_process_portal(&archive, "Fixture", None, None, true, &Stopped)
            .unwrap();
    }
    let route = coord.antigravity_portal_route_state_path();
    fs::create_dir_all(route.parent().unwrap()).unwrap();
    fs::write(&route, b"{broken pointer").unwrap();
    let before = fs::read(&archive).unwrap();
    let connections =
        ConnectionIpcState::new(BuildFlavor::embedded().clone(), Box::new(IsolatedVault));
    let app = configure_with_connections(
        mock_builder(),
        AppState {
            coordinator: coord,
            process_probe: Box::new(Stopped),
        },
        connections,
    )
    .build(mock_context(noop_assets()))
    .unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let restore = || -> Result<(), String> {
        if command == "coordinator" {
            use tauri::Manager;
            let state = app.state::<AppState>();
            return state
                .coordinator
                .execute_versioned_restore_with_gateway(
                    "antigravity",
                    &archive,
                    verifier.as_ref(),
                    &Stopped,
                    Some((&BuildFlavor::embedded().endpoint_policy(), &IsolatedVault)),
                )
                .map(|_| ())
                .map_err(|e| e.to_string());
        }
        get_ipc_response(
            &window,
            InvokeRequest {
                cmd: command.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: "http://tauri.localhost".parse().unwrap(),
                body: InvokeBody::Json(serde_json::json!({"asarPath":archive,"clearCaches":false})),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    };
    if portal {
        assert!(
            restore().is_err(),
            "{command} must verify the gateway before removing its portal"
        );
        assert_eq!(fs::read(&route).unwrap(), b"{broken pointer");
        assert_eq!(fs::read(&archive).unwrap(), before);
        fs::remove_file(&route).unwrap();
    }
    restore().unwrap();
    assert_eq!(fs::read(&archive).unwrap(), stock);
    assert_eq!(
        fs::read(root.join("Antigravity.exe")).unwrap(),
        b"UNCHANGED"
    );
    if !portal {
        assert_eq!(fs::read(route).unwrap(), b"{broken pointer");
    }
}

#[test]
fn generic_restore_checks_the_gateway_before_removing_a_portal() {
    check_restore("coordinator", true);
}

#[test]
fn localization_restore_checks_the_gateway_before_removing_a_portal() {
    check_restore("restore_antigravity_localization", true);
}

#[test]
fn localization_without_a_portal_ignores_unrelated_gateway_state() {
    check_restore("restore_antigravity_localization", false);
    check_restore("coordinator", false);
}
