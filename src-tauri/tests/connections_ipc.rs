//! Exercise the actual production handler with a disposable profile and a native-owned
//! flavor/vault. The request never supplies a config root, policy, or credential-store ID.
use cca_app_manager_lib::{
    audit_store::AuditStore, configure_with_connections, connections::ConnectionIpcState,
    coordinator::OperationCoordinator, flavor::BuildFlavor, path_guard::PathGuard,
    process_guard::ProcessProbe, AppState, SharedStateRoot,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{
    get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY,
};
use tauri::webview::InvokeRequest;
use workbench::{ConnectionError, CredentialVault, SecretBytes};

#[path = "support/desktop_scheme.rs"]
mod desktop_scheme;
use desktop_scheme::external_scheme;

#[path = "support/connection_import_cases.rs"]
mod connection_import_cases;
#[path = "support/local_portal_cases.rs"]
mod local_portal_cases;
#[path = "support/localization_portal_cases.rs"]
mod localization_portal_cases;
#[path = "support/portal_account_cases.rs"]
mod portal_account_cases;
#[path = "support/portal_cases.rs"]
mod portal_cases;
#[path = "support/privacy_mode_cases.rs"]
mod privacy_mode_cases;

const KEY: &str = "fixture-Tab3-private-api-key";
const OAUTH: &str = "fixture-Tab3-private-oauth";
const CONFIG: &str = "# preserve comments\r\nmodel = 'subscription-model'\r\n";
struct Stopped;
impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

#[derive(Default)]
struct Memory {
    values: Mutex<BTreeMap<String, Vec<u8>>>,
    full_on_intent_write: AtomicBool,
    fail_intent: AtomicBool,
    fail_slot: AtomicBool,
    fail_library_publish: AtomicBool,
    fail_draft_retirement: AtomicBool,
}
struct Vault(Arc<Memory>);
impl CredentialVault for Vault {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        if (id.ends_with("-intent") && self.0.fail_intent.swap(false, Ordering::SeqCst))
            || (id.ends_with("-slot") && self.0.fail_slot.swap(false, Ordering::SeqCst))
        {
            // The full driver error must stay native during both recovery and account reads.
            return Err(ConnectionError::Vault(format!(
                "fixture driver error {KEY} {OAUTH}"
            )));
        }
        Ok(self
            .0
            .values
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(SecretBytes::new))
    }
    fn put(&self, id: &str, b: &[u8]) -> Result<(), ConnectionError> {
        if id.ends_with("-provider-library")
            && self.0.fail_library_publish.swap(false, Ordering::SeqCst)
        {
            return Err(ConnectionError::VaultFull);
        }
        if id.ends_with("-intent") && self.0.full_on_intent_write.swap(false, Ordering::SeqCst) {
            return Err(ConnectionError::VaultFull);
        }
        self.0.values.lock().unwrap().insert(id.into(), b.to_vec());
        Ok(())
    }
    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        if id.ends_with("-pending") && self.0.fail_draft_retirement.swap(false, Ordering::SeqCst) {
            return Err(ConnectionError::Busy);
        }
        self.0.values.lock().unwrap().remove(id);
        Ok(())
    }
}
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    auth: Vec<u8>,
    memory: Arc<Memory>,
    opened: Arc<Mutex<Vec<String>>>,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("codex");
        fs::create_dir(&home).unwrap();
        let auth = format!("{{\"tokens\":{{\"access_token\":\"{OAUTH}\"}},\"other\":true}}\r\n")
            .into_bytes();
        fs::write(home.join("auth.json"), &auth).unwrap();
        fs::write(home.join("config.toml"), CONFIG).unwrap();
        Self {
            _temp: temp,
            root,
            home,
            auth,
            memory: Arc::default(),
            opened: Arc::default(),
        }
    }
    fn open(
        &self,
        allowed: &[&str],
    ) -> (tauri::App<MockRuntime>, tauri::WebviewWindow<MockRuntime>) {
        self.open_with_policy(allowed, false)
    }
    fn open_with_policy(
        &self,
        allowed: &[&str],
        custom: bool,
    ) -> (tauri::App<MockRuntime>, tauri::WebviewWindow<MockRuntime>) {
        self.open_with_presets(allowed, custom, Vec::new())
    }
    fn open_with_presets(
        &self,
        allowed: &[&str],
        custom: bool,
        presets: Vec<cca_app_manager_lib::flavor::ConnectionPreset>,
    ) -> (tauri::App<MockRuntime>, tauri::WebviewWindow<MockRuntime>) {
        let flavor_id = if custom {
            workbench::default_flavor_id()
        } else {
            "locked-test"
        };
        let mut flavor = BuildFlavor::embedded().clone();
        flavor.flavor_id = flavor_id.into();
        flavor.allow_custom_endpoints = custom;
        flavor.allowed_endpoint_hosts = allowed.iter().map(|h| h.to_string()).collect();
        flavor.presets = presets;
        flavor.default_preset_id = None;
        self.with_flavor(flavor)
    }

    fn with_flavor(
        &self,
        flavor: BuildFlavor,
    ) -> (tauri::App<MockRuntime>, tauri::WebviewWindow<MockRuntime>) {
        self.with_portal_account(flavor, None)
    }
    fn with_portal_account(
        &self,
        flavor: BuildFlavor,
        account: Option<cca_app_manager_lib::portal_account::PortalAccount>,
    ) -> (tauri::App<MockRuntime>, tauri::WebviewWindow<MockRuntime>) {
        self.surface(flavor, account, None)
    }

    fn surface(
        &self,
        flavor: BuildFlavor,
        account: Option<cca_app_manager_lib::portal_account::PortalAccount>,
        component: Option<cca_app_manager_lib::local_portal::LocalPortal>,
    ) -> (tauri::App<MockRuntime>, tauri::WebviewWindow<MockRuntime>) {
        let guard = PathGuard::empty();
        guard.allow_root(&self.home).unwrap();
        let state = AppState {
            coordinator: OperationCoordinator::new(
                SharedStateRoot::with_base_dir(self.root.join("state")),
                guard,
                AuditStore::open(self.root.join("audit.jsonl")),
                &flavor.flavor_id,
            )
            .with_codex_config_path(self.home.join("config.toml")),
            process_probe: Box::new(Stopped),
        };
        let opened = self.opened.clone();
        let desktop = cca_app_manager_lib::portal::PortalDesktop::new(
            Some(self.root.join("downloads")),
            move |url| {
                opened.lock().unwrap().push(url.to_string());
                Ok(())
            },
        );
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let desktop = desktop.with_user_home(Some(self.home.clone()));
        let services = ConnectionIpcState::new(flavor, Box::new(Vault(Arc::clone(&self.memory))));
        let services = match account {
            Some(account) => services.with_portal_account(account),
            None => services,
        };
        let builder = mock_builder().manage(desktop);
        if let Some(target) = component {
            let app = cca_app_manager_lib::local_portal::configure_local_portal(
                builder, state, services, target,
            )
            .build(mock_context(noop_assets()))
            .unwrap();
            let view = cca_app_manager_lib::local_portal::create_window(app.handle()).unwrap();
            return (app, view);
        }
        let app = configure_with_connections(builder, state, services)
            .build(mock_context(noop_assets()))
            .unwrap();
        let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        (app, view)
    }
}
const OTHER_KEY: &str = "fixture-Tab3-alternate-api-key";
fn confidential(v: &Value) {
    let text = v.to_string();
    for s in [KEY, OTHER_KEY, OAUTH] {
        assert!(!text.contains(s), "sensitive fixture reached a response");
        let encoded = s
            .as_bytes()
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(",");
        assert!(
            !text.contains(&encoded),
            "sensitive byte array reached a response"
        );
    }
}
fn invoke(v: &tauri::WebviewWindow<MockRuntime>, cmd: &str, args: Value) -> Result<Value, Value> {
    let result = get_ipc_response(
        v,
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
            body: InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .map(|b| b.deserialize().unwrap());
    match &result {
        Ok(v) | Err(v) => confidential(v),
    };
    result
}
fn selection(host: &str) -> Value {
    json!({"kind":"provider","baseUrl":format!("https://{host}/v1"),"model":"synthetic-model","apiKey":KEY})
}
fn preview(view: &tauri::WebviewWindow<MockRuntime>, selection: Value) -> Value {
    invoke(
        view,
        "preview_connection_switch",
        json!({"client":"codex","selection":selection}),
    )
    .unwrap()
}
fn confirm(view: &tauri::WebviewWindow<MockRuntime>, p: &Value) -> Result<Value, Value> {
    invoke(
        view,
        "confirm_connection_switch",
        json!({"client":"codex","confirmation":p["confirmation"]}),
    )
}
fn clean_logs(view: &tauri::WebviewWindow<MockRuntime>) {
    for privacy_mode in [false, true] {
        let args = json!({"privacyMode":privacy_mode});
        let logs = invoke(view, "get_audit_logs", args.clone()).unwrap();
        assert!(logs
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["app"] == "connections"));
        let export = invoke(view, "export_audit_logs", args).unwrap();
        confidential(&serde_json::from_str(export.as_str().unwrap()).unwrap());
    }
}
fn status(view: &tauri::WebviewWindow<MockRuntime>) -> Value {
    invoke(view, "get_connection_status", json!({"client":"codex"})).unwrap()
}
fn scan_journals(root: &Path) {
    for e in fs::read_dir(root).unwrap() {
        let path = e.unwrap().path();
        if path.is_dir() {
            scan_journals(&path);
        } else if path.extension().is_some_and(|e| e == "json") {
            confidential(&serde_json::from_slice(&fs::read(path).unwrap()).unwrap());
        }
    }
}
#[test]
fn desktop_preview_receipts_are_private_client_bound_single_use_and_enforce_locked_routing() {
    let f = Fixture::new();
    let (app, view) = f.open(&["gateway.fixture.test"]);
    for (cmd, keys) in [
        ("get_connection_status", &["client"][..]),
        ("preview_connection_switch", &["client", "selection"][..]),
        ("verify_connection_preview", &["client", "confirmation"][..]),
        ("confirm_connection_switch", &["client", "confirmation"][..]),
        ("discard_connection_preview", &["confirmation"][..]),
        ("recover_connection_switch", &["client"][..]),
    ] {
        for key in keys {
            let mut args =
                json!({"client":"codex","selection":{"kind":"official"},"confirmation":"unknown"});
            args.as_object_mut().unwrap().remove(*key);
            let rejection = invoke(&view, cmd, args).unwrap_err();
            assert!(rejection.as_str().is_some_and(
                |e| e.starts_with(&format!("invalid args `{key}` for command `{cmd}`:"))
            ));
        }
    }
    let flavor = invoke(&view, "get_build_flavor", json!({})).unwrap();
    assert_eq!(flavor["allowCustomEndpoints"], false);
    assert_eq!(
        status(&view),
        json!({"slot":"Official","hasSavedProvider":false,"hasStagedProvider":false,"recoveryPending":false,"canReturnOfficial":false})
    );
    let untrusted = json!({"client":"codex","selection":selection("gateway.fixture.test.other"),"policy":{"allowCustomEndpoints":true},"flavor":{"allowedEndpointHosts":["gateway.fixture.test.other"]}});
    assert_eq!(
        invoke(&view, "preview_connection_switch", untrusted).unwrap_err()["code"],
        "precondition_failed"
    );
    for body in [
        json!({"client":KEY,"selection":{"kind":"official"}}),
        json!({"client":"codex","selection":{"kind":KEY}}),
        json!({"client":"codex","selection":{"kind":"provider","apiKey":KEY,"model":"m","baseUrl":42}}),
    ] {
        assert!(invoke(&view, "preview_connection_switch", body).is_err());
    }
    assert!(f.memory.values.lock().unwrap().is_empty());
    let first = preview(&view, selection("gateway.fixture.test"));
    assert_eq!(first["from"], "Official");
    assert_eq!(first["to"], "Provider");
    assert_eq!(first["providerHost"], "gateway.fixture.test");
    assert_eq!(first["synchronizeHistory"], true);
    assert!(first["fields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["field"] == "model_provider"));
    assert!(first["files"]
        .as_array()
        .unwrap()
        .contains(&json!(["config.toml", "Update"])));
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert!(!f.root.join("state").exists());
    assert!(f.memory.values.lock().unwrap().is_empty());
    let next = preview(&view, selection("gateway.fixture.test"));
    assert!(confirm(&view, &first).is_err());
    assert!(invoke(
        &view,
        "confirm_connection_switch",
        json!({"client":"claude-code","confirmation":next["confirmation"]})
    )
    .is_err());
    assert_eq!(
        invoke(
            &view,
            "discard_connection_preview",
            json!({"confirmation":next["confirmation"]})
        )
        .unwrap(),
        true
    );
    assert!(confirm(&view, &next).is_err());
    let stale = preview(&view, selection("gateway.fixture.test"));
    fs::write(f.home.join("config.toml"), format!("{CONFIG}# changed\r\n")).unwrap();
    assert_eq!(
        confirm(&view, &stale).unwrap_err()["code"],
        "precondition_failed"
    );
    let profiles = || invoke(&view, "list_connection_profiles", json!({"client":"codex"})).unwrap();
    assert_eq!(
        profiles(),
        json!([]),
        "stale confirmation must not publish a profile"
    );
    fs::write(f.home.join("config.toml"), CONFIG).unwrap();
    let provider = preview(&view, selection("gateway.fixture.test"));
    assert_eq!(confirm(&view, &provider).unwrap(), "Provider");
    assert!(confirm(&view, &provider).is_err());
    assert_eq!(profiles().as_array().unwrap().len(), 1);
    // A saved credential cannot be redirected to another host, even by a
    // caller bypassing the shortcut UI. Neither verification path may connect.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let other = format!("http://{}/v1", listener.local_addr().unwrap());
    let id = profiles()[0]["id"].clone();
    let revision = profiles()[0]["verificationRevision"].clone();
    assert!(revision.is_string());
    let rejected = invoke(
        &view,
        "verify_endpoint_models",
        json!({
            "baseUrl": other, "protocol": "openai", "apiKey": "",
            "profileClient": "codex", "profileId": id, "profileRevision": revision
        }),
    )
    .unwrap_err();
    assert_eq!(rejected["code"], "precondition_failed");
    let rejected_deep = invoke(&view, "run_model_verification", json!({
        "selection": { "baseUrl": other, "protocol": "open-ai", "model": "synthetic-model",
            "checks": ["longContext"], "contextLength": "standard", "samplesPerGroup": 12, "baseline": null },
        "planId": "invalid", "apiKey": "", "profileClient": "codex", "profileId": id,
        "profileRevision": revision
    })).unwrap_err();
    assert_eq!(rejected_deep, rejected);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );

    assert_eq!(status(&view)["hasSavedProvider"], true);
    assert!(fs::read_to_string(f.home.join("config.toml"))
        .unwrap()
        .contains(KEY));
    drop(view);
    drop(app);
    let (_app, view) = f.open(&[]);
    assert_eq!(
        confirm(&view, &preview(&view, json!({"kind":"official"}))).unwrap(),
        "Official"
    );
    assert!(invoke(
        &view,
        "preview_connection_switch",
        json!({"client":"codex","selection":{"kind":"savedProvider"}})
    )
    .is_err());
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    clean_logs(&view);
    scan_journals(&f.root.join("state"));
}

#[test]
fn credential_store_full_rolls_back_prepared_snapshot_and_allows_retry() {
    let f = Fixture::new();
    let host = "gateway.fixture.test";
    let (_app, view) = f.open(&[host]);
    let p = preview(&view, selection(host));
    f.memory.full_on_intent_write.store(true, Ordering::SeqCst);
    let error = confirm(&view, &p).unwrap_err();
    assert_eq!(error["code"], "credential_store_full");
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("凭据库空间不足"));
    let current = status(&view);
    assert_eq!(current["slot"], "Official");
    assert_eq!(current["recoveryPending"], false);
    assert!(f.memory.values.lock().unwrap().is_empty());
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    let retry = preview(&view, selection(host));
    assert_eq!(confirm(&view, &retry).unwrap(), "Provider");
}

#[test]
fn interrupted_switch_reopens_with_no_receipt_rechecks_flavor_and_replays_official_under_lockdown()
{
    let f = Fixture::new();
    let host = &["gateway.fixture.test"];
    let (app, view) = f.open(host);
    let p = preview(&view, selection(host[0]));
    f.memory.fail_intent.store(true, Ordering::SeqCst);
    let error = confirm(&view, &p).unwrap_err();
    assert_eq!(error["code"], "credential_store_unavailable");
    assert!(error["message"].as_str().unwrap().contains("凭据库不可用"));
    assert_eq!(status(&view)["recoveryPending"], true);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    drop(view);
    drop(app);
    let (app, view) = f.open(&[]);
    let recovery = "recover_connection_switch";
    let forged = json!({"client":"codex","allowCustomEndpoints":true,"allowedEndpointHosts":host});
    assert!(invoke(&view, recovery, forged).is_err());
    assert!(confirm(&view, &p).is_err());
    assert_eq!(status(&view)["slot"], Value::Null);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    drop(view);
    drop(app);
    let (app, view) = f.open(host);
    assert_eq!(
        invoke(&view, recovery, json!({"client":"codex"})).unwrap(),
        "Provider"
    );
    let official = preview(&view, json!({"kind":"official"}));
    f.memory.fail_intent.store(true, Ordering::SeqCst);
    assert!(confirm(&view, &official).is_err());
    drop(view);
    drop(app);
    let (_app, view) = f.open(&[]);
    for _ in 0..2 {
        assert_eq!(
            invoke(&view, recovery, json!({"client":"codex"})).unwrap(),
            "Official"
        );
    }
    assert_eq!(
        status(&view),
        json!({"slot":"Official","hasSavedProvider":true,"hasStagedProvider":false,"savedKeyHint":"fixt...-key","recoveryPending":false,"canReturnOfficial":false})
    );
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    clean_logs(&view);
    scan_journals(&f.root.join("state"));
}

#[test]
fn locked_build_returns_directly_to_official_from_a_disallowed_pending_provider() {
    let fixture = Fixture::new();
    let sessions = fixture.home.join("sessions");
    fs::create_dir(&sessions).unwrap();
    let rollout = sessions.join("fixture.jsonl");
    let original=b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"original\",\"model_provider\":\"openai\"}}\r\n{\"type\":\"response_item\",\"payload\":{\"content\":\"original text\"}}\r\n";
    fs::write(&rollout, original).unwrap();
    let (app, view) = fixture.open_with_policy(&[], true);
    let p = preview(&view, selection("unlisted.fixture.test"));
    fixture.memory.fail_intent.store(true, Ordering::SeqCst);
    assert!(confirm(&view, &p).is_err());
    drop(view);
    drop(app);
    let (_app, view) = fixture.open(&[]);
    assert_eq!(status(&view)["canReturnOfficial"], true);
    assert!(invoke(
        &view,
        "recover_connection_switch",
        json!({"client":"codex"})
    )
    .is_err());
    let official = preview(&view, json!({"kind":"official"}));
    assert_eq!(official["to"], "Official");
    assert_eq!(fs::read(&rollout).unwrap(), original);
    assert_eq!(
        fs::read(fixture.home.join("auth.json")).unwrap(),
        fixture.auth
    );
    assert_eq!(confirm(&view, &official).unwrap(), "Official");
    let current = status(&view);
    assert_eq!(current["recoveryPending"], false);
    assert_eq!(current["canReturnOfficial"], false);
    assert_eq!(current["slot"], "Official");
    assert_eq!(fs::read(&rollout).unwrap(), original);
    assert_eq!(
        fs::read(fixture.home.join("auth.json")).unwrap(),
        fixture.auth
    );
    assert_eq!(
        fs::read(fixture.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    clean_logs(&view);
    scan_journals(&fixture.root.join("state"));
}

#[test]
fn direct_apply_saves_new_and_edited_provider_without_a_separate_save() {
    let f = Fixture::new();
    let (_app, view) = f.open(&["gateway.fixture.test"]);
    let list = || invoke(&view, "list_connection_profiles", json!({"client":"codex"})).unwrap();
    let config = || fs::read_to_string(f.home.join("config.toml")).unwrap();
    let mut request = selection("gateway.fixture.test");
    request["profileName"] = json!("Original");
    let first = preview(&view, request.clone());
    assert_eq!(list(), json!([]));
    assert_eq!(confirm(&view, &first).unwrap(), "Provider");
    let original = list();
    assert_eq!(original.as_array().unwrap().len(), 1);
    assert_eq!(original[0]["isActive"], true);
    assert_eq!(original[0]["name"], "Original");
    let id = &original[0]["id"];
    assert!(id.is_string());
    let before = config();
    assert!(before.contains(KEY));

    request["profileId"] = id.clone();
    request["model"] = json!("edited-model");
    request["apiKey"] = json!(OTHER_KEY);
    // A rejected library edit must not change the active client or the saved row.
    request["profileName"] = json!("x".repeat(121));
    assert!(confirm(&view, &preview(&view, request.clone())).is_err());
    assert_eq!(list(), original);
    assert!(config() == before);

    request["profileName"] = json!("Edited");
    assert_eq!(
        confirm(&view, &preview(&view, request)).unwrap(),
        "Provider"
    );
    let edited = list();
    assert_eq!(edited.as_array().unwrap().len(), 1);
    assert_eq!(&edited[0]["id"], id);
    assert_eq!(edited[0]["name"], "Edited");
    assert_eq!(edited[0]["profile"]["model"], "edited-model");
    assert_eq!(edited[0]["isActive"], true);
    assert_eq!(edited[0]["hasPendingChanges"], false);
    let after = config();
    assert!(after.contains("edited-model") && after.contains(OTHER_KEY) && !after.contains(KEY));
}

#[test]
fn saved_profiles_select_exact_key_on_the_same_endpoint_in_both_flavors() {
    for custom in [false, true] {
        let f = Fixture::new();
        let (_app, view) = f.open_with_policy(&["gateway.fixture.test"], custom);
        let list = || invoke(&view, "list_connection_profiles", json!({"client":"codex"})).unwrap();
        let request = |name: &str, key: &str, id: &Value| {
            let mut body = selection("gateway.fixture.test");
            body["apiKey"] = json!(key);
            body["profileName"] = json!(name);
            body["profileId"] = id.clone();
            body
        };
        let save = |body: Value| {
            let ticket = invoke(
                &view,
                "stage_connection_provider",
                json!({"client":"codex","selection":body}),
            )
            .unwrap();
            invoke(
                &view,
                "save_connection_provider",
                json!({"client":"codex","confirmation":ticket["confirmation"]}),
            )
            .unwrap()
        };
        assert_eq!(list(), json!([]));
        let primary = save(request("Primary", KEY, &Value::Null));
        let secondary = save(request("Secondary", OTHER_KEY, &Value::Null));
        assert_eq!(
            fs::read(f.home.join("config.toml")).unwrap(),
            CONFIG.as_bytes()
        );
        let rows = list();
        assert_eq!(rows.as_array().unwrap().len(), 2);
        let id = |name: &str| {
            rows.as_array()
                .unwrap()
                .iter()
                .find(|row| row["name"] == name)
                .unwrap()["id"]
                .clone()
        };
        let a = id("Primary");
        let b = id("Secondary");
        assert_ne!(a, b);
        assert_eq!(primary["savedProfileId"], a);
        assert_eq!(secondary["savedProfileId"], b);
        assert!(status(&view).get("savedProfileId").is_none());
        assert_eq!(save(request("Renamed", "", &a))["savedProfileId"], a);
        for (name, selected, expected, other) in [
            ("Renamed", &a, KEY, OTHER_KEY),
            ("Secondary", &b, OTHER_KEY, KEY),
            ("Renamed", &a, KEY, OTHER_KEY),
        ] {
            let plan = preview(&view, request(name, "", selected));
            assert_eq!(confirm(&view, &plan).unwrap(), "Provider");
            let config = fs::read_to_string(f.home.join("config.toml")).unwrap();
            assert!(config.contains(expected) && !config.contains(other));
            let current = list();
            let entries = current.as_array().unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!(
                entries.iter().filter(|row| row["isActive"] == true).count(),
                1
            );
            let active = entries.iter().find(|row| row["isActive"] == true).unwrap();
            assert_eq!(&active["id"], selected);
            assert_eq!(active["name"], name);
        }
        save(request("Live", "", &a));
        assert_eq!(status(&view)["hasStagedProvider"], false);
        assert_eq!(list()[0]["isActive"], true);
        assert_eq!(list()[0]["hasPendingChanges"], false);
        let rotated = "fixture-rotated-provider-key";
        let previous = list()[0].clone();
        save(request("Live", rotated, &a));
        let current = list()[0].clone();
        assert_ne!(
            previous["verificationRevision"],
            current["verificationRevision"]
        );
        // Even with an unchanged endpoint and row ID a stale key selection
        // must fail before evaluating the plan. Neither path can issue HTTP.
        let check = |row: &Value| {
            invoke(&view, "run_model_verification", json!({
            "selection": { "baseUrl": row["profile"]["base_url"], "protocol": "open-ai",
                "model": "synthetic-model", "checks": ["tokenCount"], "contextLength": "standard",
                "samplesPerGroup": 8, "baseline": null },
            "planId": "invalid", "apiKey": "", "profileClient": "codex",
            "profileId": a, "profileRevision": row["verificationRevision"]
        })).unwrap_err()
        };
        let stale = check(&previous);
        let valid = check(&current);
        assert_eq!(stale["code"], "precondition_failed");
        assert!(!stale.to_string().contains(rotated));
        assert_ne!(stale, valid);
        assert!(valid["message"].as_str().unwrap().contains("预算"));
        assert_eq!(list()[0]["hasPendingChanges"], true);
        save(request("Live", KEY, &a));
        assert_eq!(status(&view)["hasStagedProvider"], false);
        assert_eq!(list()[0]["isActive"], true);
        save(request("Live", rotated, &a));
        save(request("Secondary", "", &b));
        assert_eq!(list()[0]["hasPendingChanges"], true);
        assert_eq!(list()[0]["isActive"], false);
        assert_eq!(list()[1]["hasPendingChanges"], false);
        assert!(fs::read_to_string(f.home.join("config.toml"))
            .unwrap()
            .contains(KEY));
        confirm(&view, &preview(&view, request("Live", "", &a))).unwrap();
        assert_eq!(list()[0]["hasPendingChanges"], false);
        assert_eq!(list()[0]["isActive"], true);
        assert!(fs::read_to_string(f.home.join("config.toml"))
            .unwrap()
            .contains(rotated));
        let delete = |selected: &Value| {
            invoke(
                &view,
                "delete_connection_profile",
                json!({"client":"codex","profileId":selected}),
            )
        };
        delete(&a).unwrap();
        let denied = delete(&b).unwrap_err();
        assert_eq!(denied["code"], "precondition_failed");
        assert_eq!(denied["message"], "请先切回官方，再删除最后一个档案。");
        assert_eq!(list().as_array().unwrap().len(), 1);
        assert!(fs::read_to_string(f.home.join("config.toml"))
            .unwrap()
            .contains(rotated));
        assert_eq!(
            confirm(&view, &preview(&view, json!({"kind":"official"}))).unwrap(),
            "Official"
        );
        delete(&b).unwrap();
        assert_eq!(list(), json!([]));
        assert_eq!(
            fs::read(f.home.join("config.toml")).unwrap(),
            CONFIG.as_bytes()
        );
        assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
        clean_logs(&view);
        scan_journals(&f.root.join("state"));
    }
}

#[test]
fn only_codex_can_stage_a_context_window_and_the_preview_is_read_only() {
    let fixture = Fixture::new();
    let (_app, view) = fixture.open(&["gateway.fixture.test"]);
    let mut request = selection("gateway.fixture.test");
    request["contextWindow"] = json!(128000);
    for client in ["claude-code", "antigravity", "claude-desktop"] {
        let reply = invoke(
            &view,
            "stage_connection_provider",
            json!({"client":client,"selection":request}),
        );
        assert!(
            matches!(reply, Err(ref error) if error["code"] == "precondition_failed"),
            "{client}"
        );
    }
    let preview = preview(&view, request);
    let fields = preview["fields"].as_array().unwrap();
    for field in ["model_context_window", "model_auto_compact_token_limit"] {
        assert!(fields.contains(&json!({"file":"config.toml","field":field})));
    }
    assert!(!preview["fields"].to_string().contains("128000"));
    assert_eq!(
        fs::read(fixture.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(
        fs::read(fixture.home.join("auth.json")).unwrap(),
        fixture.auth
    );
    assert_eq!(confirm(&view, &preview).unwrap(), "Provider");
    let toml = fs::read_to_string(fixture.home.join("config.toml")).unwrap();
    assert!(toml.contains("model_context_window = 128000"));
    assert!(toml.contains("model_auto_compact_token_limit = 115200"));
}

#[test]
fn failed_review_retires_only_the_matching_confirmation() {
    let fixture = Fixture::new();
    let (_app, view) = fixture.open(&["gateway.fixture.test"]);
    let p = preview(&view, selection("gateway.fixture.test"));
    let expired =
        json!({"client":"codex", "confirmation":p["confirmation"], "processReview":"expired"});
    let first = invoke(&view, "confirm_connection_switch", expired);
    let replay = confirm(&view, &p);
    assert!(first.is_err());
    assert!(replay.is_err());
    assert_eq!(
        fs::read(fixture.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(
        fs::read(fixture.home.join("auth.json")).unwrap(),
        fixture.auth
    );
    let next = preview(&view, selection("gateway.fixture.test"));
    assert_eq!(confirm(&view, &next).unwrap(), "Provider");
}

#[test]
fn invalid_process_approval_never_consumes_or_rewrites_a_pending_switch() {
    let fixture = Fixture::new();
    let (_app, view) = fixture.open(&["gateway.fixture.test"]);
    let request = preview(&view, selection("gateway.fixture.test"));
    fixture.memory.fail_intent.store(true, Ordering::SeqCst);
    assert_eq!(
        confirm(&view, &request).unwrap_err()["code"],
        "credential_store_unavailable"
    );
    let recovery = "recover_connection_switch";
    let invalid = json!({"client":"codex", "processReview":"expired"});
    assert_eq!(
        invoke(&view, recovery, invalid).unwrap_err()["code"],
        "precondition_failed"
    );
    assert_eq!(status(&view)["recoveryPending"], true);
    assert_eq!(
        fs::read(fixture.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(
        fs::read(fixture.home.join("auth.json")).unwrap(),
        fixture.auth
    );
    assert_eq!(
        invoke(&view, recovery, json!({"client":"codex"})).unwrap(),
        "Provider"
    );
    assert_eq!(status(&view)["recoveryPending"], false);
}
