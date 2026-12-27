//! Opt-in Windows WebView2 regression using the built HTML, native IPC, and disposable
//! client files. Neither the manager builder nor the operating system vault is used.
#![cfg(all(windows, cca_client_portal))]

use cca_app_manager_lib::{
    audit_store::AuditStore,
    connections::ConnectionIpcState,
    coordinator::OperationCoordinator,
    flavor::{BalanceEndpoint, BuildFlavor, PortalAccountPolicy, ProbeEndpoint, SupportLink},
    local_portal::{configure_local_portal, create_window, LocalPortal},
    path_guard::PathGuard,
    portal::PortalDesktop,
    portal_account::PortalAccount,
    process_guard::ProcessProbe,
    AppState, SharedStateRoot,
};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::Command,
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};
use workbench::{
    ConnectionClient, ConnectionError, ConnectionSelection, CredentialVault, OfficialProfile,
    PortalProbeKind, PortalProbeResult, PrivacyMode, ProviderProfile, SecretBytes,
};

const CASE: &str = "CCA_TEST_LOCAL_PORTAL_WINDOW";
const KEY: &str = "test-only-local-portal-key";
const AUTH: &[u8] = br#"{"tokens":{"access_token":"test-only-official-login"}}"#;
const CONFIG: &[u8] = b"model = 'official-fixture'\n";

#[derive(Default)]
struct MemoryVault(Mutex<BTreeMap<String, Vec<u8>>>);
impl CredentialVault for MemoryVault {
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

struct ClosedClient;
impl ProcessProbe for ClosedClient {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

fn evaluate(window: &WebviewWindow, js: &str) -> serde_json::Value {
    let (tx, rx) = mpsc::sync_channel(1);
    window
        .eval_with_callback(js, move |value| {
            let _ = tx.send(value);
        })
        .unwrap();
    serde_json::from_str(&rx.recv_timeout(Duration::from_secs(8)).unwrap()).unwrap()
}

fn wait_for_text(window: &WebviewWindow, expected: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(22);
    loop {
        let value = evaluate(window, "document.body ? document.body.innerText : ''");
        let text = value.as_str().unwrap();
        assert!(!text.contains(KEY) && !text.contains("test-only-official-login"));
        if text.contains(expected) {
            return text.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "expected {expected}; visible content: {text}"
        );
        thread::sleep(Duration::from_millis(80));
    }
}

fn click(window: &WebviewWindow, label: &str) {
    let js = format!("(() => {{const b = [...document.querySelectorAll('button')].find(b => b.textContent.trim() === {label:?} && !b.disabled); if (b) b.click(); return !!b;}})()");
    assert_eq!(evaluate(window, &js), true);
}

fn check_ui(window: &WebviewWindow, home: &Path, case: &str) {
    assert!(window.app_handle().get_webview_window("main").is_none());
    let config = || fs::read(home.join("config.toml")).unwrap();
    let auth = || fs::read(home.join("auth.json")).unwrap();
    let initial = (config(), auth());
    match case {
        "status" => {
            let live = wait_for_text(window, "36.75");
            assert!(live.contains("密钥已验证") && !live.contains("Fixture homepage"));
            click(window, "刷新状态");
            let fallback = wait_for_text(window, "余额查询失败");
            assert!(fallback.contains("Account") && fallback.contains("暂未核验"));
            assert!(!fallback.contains("36.75") && !fallback.contains("Fixture homepage"));
            click(window, "刷新状态");
            let invalid = wait_for_text(window, "Fixture homepage");
            assert!(invalid.contains("密钥已确认无效") && !invalid.contains("36.75"));
            assert_eq!((config(), auth()), initial);
        }
        "cancel" | "official" | "saved" => {
            let preview = wait_for_text(window, "确认切换");
            assert!(preview.contains("Codex Desktop") && preview.contains("→"));
            assert_eq!((config(), auth()), initial);
            if case == "cancel" {
                click(window, "取消预览");
                wait_for_text(window, "预览已取消");
                assert_eq!((config(), auth()), initial);
            } else {
                click(window, "确认切换");
                wait_for_text(window, "已切换至");
                if case == "official" {
                    assert_eq!(config(), CONFIG);
                    assert_eq!(auth(), AUTH);
                } else {
                    assert_ne!(config(), CONFIG);
                    assert!(String::from_utf8(config())
                        .unwrap()
                        .contains("api.example.com"));
                }
            }
        }
        _ => panic!("unknown test case"),
    }
    assert_eq!(
        fs::read(home.join("history.jsonl")).unwrap(),
        b"synthetic history\n"
    );
}

fn run_window(case: String) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("codex");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), CONFIG).unwrap();
    fs::write(home.join("auth.json"), AUTH).unwrap();
    fs::write(home.join("history.jsonl"), b"synthetic history\n").unwrap();
    let state_dir = temp.path().join("state");
    PrivacyMode::new(&state_dir).set(case == "saved").unwrap();
    let flavor = BuildFlavor::embedded().clone();
    let guard = PathGuard::empty();
    guard.allow_root(&home).unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(state_dir),
        guard,
        AuditStore::open(temp.path().join("audit.jsonl")),
        &flavor.flavor_id,
    )
    .with_codex_config_path(home.join("config.toml"));
    let policy = flavor.endpoint_policy();
    let vault = MemoryVault::default();
    let setup = |selection| {
        let preview = coordinator
            .preview_connection_with_services(ConnectionClient::Codex, selection, &policy, &vault)
            .unwrap();
        coordinator
            .confirm_connection_with_services(
                ConnectionClient::Codex,
                selection,
                &policy,
                &preview.confirmation,
                &vault,
                &ClosedClient,
            )
            .unwrap();
    };
    let profile = ProviderProfile {
        base_url: "https://api.example.com/v1".into(),
        model: "example-model".into(),
        sonnet_model: None,
        opus_model: None,
        haiku_model: None,
        subagent_model: None,
        wire_protocol: None,
        context_window: None,
    };
    setup(ConnectionSelection::Provider(&profile, KEY));
    if case == "saved" {
        setup(ConnectionSelection::Official(OfficialProfile));
    }
    let action = match case.as_str() {
        "status" => "account_status",
        "saved" => "switch_saved_provider",
        _ => "switch_official",
    };
    let uri = format!(
        "cca-portal://portal/?flavor={}&portal=fixture-portal&app=codex&action={action}",
        flavor.flavor_id
    );
    let target = LocalPortal::from_uri(&uri, &flavor).unwrap();
    let endpoint = |route| ProbeEndpoint {
        url: format!("https://api.example.com/{route}"),
        cooldown_secs: 60,
    };
    let account_policy = PortalAccountPolicy {
        balance: Some(BalanceEndpoint {
            endpoint: endpoint("balance"),
            low_cny: 10.0,
        }),
        validation: Some(endpoint("models")),
        homepage: Some(SupportLink {
            id: "homepage".into(),
            label: "Fixture homepage".into(),
            url: "https://accounts.example.org/".into(),
        }),
        ..PortalAccountPolicy::default()
    };
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let account = PortalAccount::new(account_policy, move |_, key, kind| {
        assert_eq!(key, KEY);
        let result = match kind {
            PortalProbeKind::Balance => panic!("plugin window sent a workbench probe"),
            PortalProbeKind::PluginBalance { reason, .. } => {
                assert!(matches!(reason, "open" | "manual"));
                match calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                    0 => PortalProbeResult::Balance { amount_cny: 36.75 },
                    1 => PortalProbeResult::Unavailable,
                    _ => PortalProbeResult::AuthRejected,
                }
            }
            PortalProbeKind::KeyValidation => PortalProbeResult::AuthRejected,
        };
        Box::pin(async move { result })
    });
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = format!("org.cca.test.portal.p{}", std::process::id());
    context.config_mut().app.windows.clear();
    let state = AppState {
        coordinator,
        process_probe: Box::new(ClosedClient),
    };
    let services = ConnectionIpcState::new(flavor, Box::new(vault)).with_portal_account(account);
    let builder = tauri::Builder::default()
        .any_thread()
        // Exercise the real single-instance lock using the process-specific identifier above.
        .plugin(tauri_plugin_single_instance::init(|_, _, _| {
            panic!("unexpected second activation of the isolated test portal");
        }))
        .manage(PortalDesktop::new(None, |_| {
            panic!("test unexpectedly launched an external URL")
        }));
    let (result_tx, result_rx) = mpsc::channel();
    let app = configure_local_portal(builder, state, services, target)
        .setup(move |app| {
            let window = create_window(app.handle())?;
            thread::spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    check_ui(&window, &home, &case)
                }));
                let _ = result_tx.send(result);
                let _ = window.close();
            });
            Ok(())
        })
        .build(context)
        .unwrap();
    assert_eq!(cca_app_manager_lib::local_portal::run_window_loop(app), 0);
    if let Err(panic) = result_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
        std::panic::resume_unwind(panic);
    }
}

#[test]
#[ignore = "requires built frontend, the locked fixture, embedded assets and Windows WebView2"]
fn isolated_local_portal_windows() {
    if let Ok(case) = std::env::var(CASE) {
        run_window(case);
        return;
    }
    assert!(
        !tauri::is_dev(),
        "enable tauri/custom-protocol to load the built HTML"
    );
    for case in ["status", "cancel", "official", "saved"] {
        let temp = tempfile::tempdir().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "isolated_local_portal_windows",
                "--nocapture",
            ])
            .env(CASE, case)
            .env_remove("WEBVIEW2_USER_DATA_FOLDER")
            .env("TEMP", temp.path())
            .env("TMP", temp.path())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "independent window failed: {case}");
                assert!(
                    !fs::read_dir(temp.path()).unwrap().any(|entry| entry
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("cca-portal-")),
                    "browser profile outlived the {case} window"
                );
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("independent window timed out: {case}");
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}
