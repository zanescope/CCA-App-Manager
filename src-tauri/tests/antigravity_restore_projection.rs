//! Full restore must not strand a protected gateway when it removes the portal.
#![cfg(windows)]

use std::{collections::BTreeMap, fs, sync::Mutex};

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
use serde_json::{json, Value};
use tauri::{
    ipc::{CallbackFn, InvokeBody},
    test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY},
    webview::InvokeRequest,
};
use workbench::{
    ConnectionClient, ConnectionError, ConnectionSelection, ConnectionSlot, CredentialVault,
    ProfileChoice, ProfileEntry, ProviderProfile, SecretBytes,
};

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

#[derive(Default)]
struct MemoryVault(Mutex<BTreeMap<String, Vec<u8>>>);
impl CredentialVault for MemoryVault {
    fn is_system_vault(&self) -> bool {
        true
    }
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(SecretBytes::new))
    }
    fn put(&self, id: &str, bytes: &[u8]) -> Result<(), ConnectionError> {
        self.0.lock().unwrap().insert(id.into(), bytes.to_vec());
        Ok(())
    }
    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

fn check_restore(command: &str, portal: bool) {
    exercise_restore(command, portal, false);
}

fn exercise_restore(command: &str, portal: bool, hot_switch: bool) {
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
    let home = temp.path().join("config");
    let config = home.join("config.json");
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(temp.path().join("state")),
        guard,
        AuditStore::open(temp.path().join("audit.jsonl")),
        "projection-test",
    )
    .with_antigravity_route_mirror(true)
    .with_antigravity_host(home.clone(), Box::<MemoryVault>::default());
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
    let localized = fs::read(&archive).unwrap();
    if portal {
        let config = serde_json::from_value(json!({
            "brandName":"Fixture",
            "routeStatePath":coord.antigravity_portal_route_state_path(),
            "allowRouteSwitch":true,
        }))
        .unwrap();
        coord
            .apply_antigravity_portal_config(&archive, config, &Stopped)
            .unwrap();
    }
    let route = coord.antigravity_portal_route_state_path();
    fs::create_dir_all(route.parent().unwrap()).unwrap();
    let mut flavor = BuildFlavor::embedded().clone();
    let read = |path: &std::path::Path| -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    };
    let write = |path: &std::path::Path, value: &Value| {
        fs::write(path, serde_json::to_vec(value).unwrap()).unwrap()
    };
    let vault: Box<dyn CredentialVault> = if hot_switch {
        fs::create_dir_all(&home).unwrap();
        flavor.allowed_endpoint_hosts = vec!["gateway.example".into()];
        let vault = Box::<MemoryVault>::default();
        let client = ConnectionClient::Antigravity;
        let policy = flavor.endpoint_policy();
        let profile: ProviderProfile = serde_json::from_value(json!({
            "base_url":"https://gateway.example/v1", "model":"managed", "wire_protocol":"openai"
        }))
        .unwrap();
        let selection = ConnectionSelection::Provider(&profile, "fixture-key");
        let preview = coord
            .preview_connection_with_services(client, selection, &policy, vault.as_ref())
            .unwrap();
        assert_eq!(
            coord
                .confirm_connection_with_services(
                    client,
                    ProfileChoice {
                        selection,
                        entry: Some(ProfileEntry {
                            id: None,
                            name: None
                        })
                    },
                    &policy,
                    &preview.confirmation,
                    vault.as_ref(),
                    &Stopped,
                )
                .unwrap(),
            ConnectionSlot::Provider
        );
        let mut native = read(&config);
        assert_eq!(native["gateway"]["enabled"], true);
        assert!(native["gateway"].get("apiKey").is_none());
        let mut pointer = read(&route);
        assert_eq!(pointer["slot"], "provider");
        assert!(!pointer["generation"].as_str().unwrap().is_empty());
        // The portal disables the native gateway when switching to OAuth,
        // then restores the provider via the process environment only.
        native["gateway"]["enabled"] = false.into();
        native["plugins"] = json!({"personal": true});
        native["models"]["defaultModelId"] = "host-choice".into();
        write(&config, &native);
        pointer["slot"] = "official".into();
        write(&route, &pointer);
        pointer["slot"] = "provider".into();
        write(&route, &pointer);
        vault
    } else {
        fs::write(&route, b"{broken pointer").unwrap();
        Box::new(IsolatedVault)
    };
    let before = fs::read(&archive).unwrap();
    let connections = ConnectionIpcState::new(flavor, vault);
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
    if hot_switch {
        let pointer = read(&route);
        let original = read(&config);
        let mut stale = pointer.clone();
        stale["generation"] = "other-generation".into();
        write(&route, &stale);
        assert!(restore().is_err());
        assert!(
            fs::read(&archive).unwrap() == before,
            "stale pointer changed the archive"
        );
        write(&route, &pointer);
        for invalid in [
            "{",
            r#"{"gateway":{"enabled":false,"url":"https://external.example"}}"#,
            r#"{"gateway":{"enabled":false,"apiKey":"external"}}"#,
            r#"{"gateway":{"enabled":false,"wireProtocol":"genai"}}"#,
            r#"{"gateway":{"enabled":false,"unexpectedHeader":"external"}}"#,
        ] {
            fs::write(&config, invalid).unwrap();
            assert!(
                restore().is_err(),
                "{command} accepted a bad user configuration"
            );
            assert!(
                fs::read(&archive).unwrap() == before,
                "{command} committed before validating config"
            );
            assert_eq!(fs::read_to_string(&config).unwrap(), invalid);
            assert_eq!(read(&route), pointer);
        }
        write(&config, &original);
    } else if portal {
        assert!(
            restore().is_err(),
            "{command} must verify the gateway before removing its portal"
        );
        assert_eq!(fs::read(&route).unwrap(), b"{broken pointer");
        assert_eq!(fs::read(&archive).unwrap(), before);
        fs::remove_file(&route).unwrap();
    }
    restore().unwrap();
    if hot_switch {
        let restored = read(&config);
        assert_eq!(restored["gateway"]["enabled"], true);
        assert_eq!(restored["gateway"]["url"], read(&route)["gatewayUrl"]);
        assert_eq!(restored["gateway"]["wireProtocol"], "openai");
        assert_eq!(restored["gateway"]["apiKey"], "fixture-key");
        assert_eq!(restored["plugins"], json!({"personal": true}));
        assert_eq!(restored["models"]["defaultModelId"], "host-choice");
        assert!(!fs::read_to_string(&route).unwrap().contains("fixture-key"));
    }
    if command == "remove_antigravity_in_process_portal" {
        assert_eq!(fs::read(&archive).unwrap(), localized);
    } else {
        assert_eq!(fs::read(&archive).unwrap(), stock);
    }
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
fn standalone_portal_removal_checks_the_gateway_before_touching_asar() {
    check_restore("remove_antigravity_in_process_portal", true);
}

#[test]
fn standalone_portal_removal_restores_the_hot_switched_provider() {
    exercise_restore("remove_antigravity_in_process_portal", true, true);
}

#[test]
fn full_restore_reinstates_the_hot_switched_provider() {
    exercise_restore("restore_antigravity_localization", true, true);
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
