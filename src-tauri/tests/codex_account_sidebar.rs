//! Windows acceptance of the account sidebar through the registered IPC and versioned WAL.
#![cfg(windows)]

use cca_app_manager_lib::{
    audit_store::AuditStore,
    configure_with_connections,
    connections::ConnectionIpcState,
    coordinator::OperationCoordinator,
    flavor::{BalanceEndpoint, BuildFlavor, PortalAccountPolicy, ProbeEndpoint},
    path_guard::{DetectedRoot, PathGuard},
    portal_account::PortalAccount,
    process_guard::{ActiveProcessInfo, ProcessProbe, SystemProcessProbe},
    AppState, SharedStateRoot,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tauri::{
    ipc::{CallbackFn, InvokeBody},
    test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY},
    webview::InvokeRequest,
    Manager, WebviewWindow,
};
use workbench::{
    AccountSidebarAssets, AccountSidebarPolicy, CodexAccountSidebarAction as Action,
    InstallTargetFiles, SignatureVerifierRegistry, SystemVault,
};

const CONFIG: &str = "# synthetic route preference\nmodel = 'fixture-model'\n";
const HISTORY: &str = "{\"id\":\"acceptance-thread\"}\n";

struct Probe {
    running: Arc<AtomicBool>,
    portable: PathBuf,
}

impl ProcessProbe for Probe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self
            .list_active_processes()?
            .into_iter()
            .map(|p| p.name)
            .collect())
    }

    fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
        let mut processes = SystemProcessProbe.list_active_processes()?;
        // The only processes relevant to this disposable run belong to its dedicated paths.
        let lab = installer::records::normalize_path_key(self.portable.parent().unwrap()) + "/";
        processes.retain(|process| {
            process
                .executable_path
                .as_deref()
                .is_some_and(|path| installer::records::normalize_path_key(path).starts_with(&lab))
        });
        if self.running.load(Ordering::SeqCst) {
            processes.push(ActiveProcessInfo {
                name: "ChatGPT.exe".into(),
                executable_path: Some(self.portable.join("ChatGPT.exe")),
            });
        }
        Ok(processes)
    }
}

fn edition(validation_only: bool) -> ConnectionIpcState {
    let mut flavor = BuildFlavor::embedded().clone();
    flavor.flavor_id = "codex-sidebar-fixture".into();
    flavor.allow_custom_endpoints = false;
    flavor.allowed_endpoint_hosts = vec!["api.example.com".into()];
    flavor.client_portal = Some(serde_json::from_value(json!({
        "portalId": "codex-sidebar", "displayName": "Fixture", "allowedPortalHosts": ["api.example.com"],
        "defaultOptIn": false, "clients": {"codex":true,"claude":false,"antigravity":false},
        "presentations": {"codex":"sidebar"}, "codexInProcessSidebar":true, "statusEnabled":true,
        "actions":[{"kind":"open_url","id":"balance","label":"查看余额","url":"https://api.example.com/account"}],
        "requestedHostPlacements":["codexNativeMenu"]
    })).unwrap());
    let probe = |path: &str| ProbeEndpoint {
        url: format!("https://api.example.com{path}"),
        cooldown_secs: 15,
    };
    let policy = PortalAccountPolicy {
        balance: (!validation_only).then(|| BalanceEndpoint {
            endpoint: probe("/balance"),
            low_cny: 0.0,
        }),
        validation: Some(probe("/v1/models")),
        homepage: Some(
            serde_json::from_value(json!({
                "id":"homepage", "label":"访问官网", "url":"https://api.example.com/"
            }))
            .unwrap(),
        ),
        ..PortalAccountPolicy::default()
    };
    ConnectionIpcState::new(flavor, Box::new(SystemVault))
        .with_portal_account(PortalAccount::new(policy, |_, _, _| {
            panic!("installing a sidebar must not call a provider")
        }))
}

fn target(root: &Path) -> InstallTargetFiles {
    InstallTargetFiles {
        app: "codex".into(),
        install_root: root.to_owned(),
        primary_asar: root.join("resources/app.asar"),
        secondary_asar: None,
        exe_path: Some(root.join("ChatGPT.exe")),
        explicit_app_version: None,
    }
}

fn invoke(view: &WebviewWindow<MockRuntime>, name: &str, args: Value) -> Result<Value, Value> {
    get_ipc_response(
        view,
        InvokeRequest {
            cmd: name.into(),
            callback: CallbackFn(1),
            error: CallbackFn(2),
            url: "http://tauri.localhost".parse().unwrap(),
            body: InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .map(|result| result.deserialize().unwrap())
}

fn review(view: &WebviewWindow<MockRuntime>, asar: &Path, action: &str) -> Value {
    invoke(
        view,
        "preview_codex_account_sidebar",
        json!({"asarPath":asar,"action":action}),
    )
    .unwrap()
}

fn apply(
    view: &WebviewWindow<MockRuntime>,
    asar: &Path,
    action: &str,
    receipt: &Value,
) -> Result<Value, Value> {
    invoke(
        view,
        "apply_codex_account_sidebar",
        json!({
            "asarPath":asar,"action":action,"confirmation":receipt,
        }),
    )
}

fn assert_commit(value: Value) {
    let journal: workbench::TxJournal = serde_json::from_value(value).unwrap();
    assert!(!journal.is_blocking());
    assert!(journal.audit_committed && journal.post_commit_synced);
    let mut roles: Vec<_> = journal
        .files
        .iter()
        .map(|file| file.role.as_str())
        .collect();
    roles.sort_unstable();
    assert_eq!(roles, ["exe", "primary_asar"]);
}

fn hashes(root: &Path) -> [String; 2] {
    let files = target(root);
    [
        asar_core::file_sha256_hex(&files.primary_asar).unwrap(),
        asar_core::file_sha256_hex(files.exe_path.as_ref().unwrap()).unwrap(),
    ]
}

fn webview_hash(root: &Path) -> Option<String> {
    let path = root.join("resources/webview.asar");
    path.is_file()
        .then(|| asar_core::file_sha256_hex(&path).unwrap())
}

#[test]
#[ignore = "requires the pinned registered Windows Store source and opted-in fixture build"]
fn windows_stock_sidebar_install_query_fixture_and_restore() {
    exercise_stock_sidebar(false);
}

#[test]
#[ignore = "requires the pinned registered Windows Store source and opted-in fixture build"]
fn windows_stock_sidebar_validation_only_install_and_restore() {
    exercise_stock_sidebar(true);
}

fn exercise_stock_sidebar(validation_only: bool) {
    let lab = std::env::var_os("CCA_CODEX_SIDEBAR_LAB")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/m3a-codex-in-process")
        })
        .canonicalize()
        .unwrap();
    let version = if lab.ends_with("target/m3a-codex-26.1123") {
        "26.1123.13983.0"
    } else {
        assert!(lab.ends_with("target/m3a-codex-in-process"));
        "26.1120.6357.0"
    };
    let source = PathBuf::from(
        std::env::var_os("CCA_CODEX_SIDEBAR_STORE_ROOT")
            .expect("set the read-only registered Store source"),
    );
    let source_payload = source.join("app");
    let (dest_name, state_name) = if validation_only {
        ("candidate-validation-only", "manager-validation-only-state")
    } else {
        ("candidate-managed", "manager-acceptance-state")
    };
    let dest = lab.join(dest_name);
    let state = lab.join(state_name);
    let home = state.join("codex");
    let remove = std::env::var("CCA_CODEX_SIDEBAR_TEST_PHASE").as_deref() == Ok("remove");
    assert!(source.is_dir());
    if !remove {
        assert!(
            BuildFlavor::embedded()
                .client_portal
                .as_ref()
                .is_some_and(|portal| portal.codex_in_process_sidebar),
            "build this test with a CCA_FLAVOR_CONFIG that enables codexInProcessSidebar"
        );
        assert!(
            !dest.exists() && !state.exists(),
            "the install phase requires a fresh fixture"
        );
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("config.toml"), CONFIG).unwrap();
        fs::write(home.join("history.jsonl"), HISTORY).unwrap();
    }
    let guard = PathGuard::empty();
    guard.allow_root(&lab).unwrap();
    let mut stock = target(&source_payload);
    stock.install_root = source.clone();
    guard
        .set_scan(
            vec![DetectedRoot {
                app: "codex".into(),
                path: source.clone(),
                read_only: true,
            }],
            vec![stock.clone()],
        )
        .unwrap();
    if remove {
        guard.register_writable_installation(target(&dest)).unwrap();
    }
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(state.join("shared")),
        guard,
        AuditStore::open(state.join("audit.jsonl")),
        "codex-sidebar-fixture",
    )
    .with_codex_config_path(home.join("config.toml"))
    .with_signature_verifiers(SignatureVerifierRegistry::production());
    let running = Arc::new(AtomicBool::new(false));
    let app = configure_with_connections(
        mock_builder(),
        AppState {
            coordinator,
            process_probe: Box::new(Probe {
                running: running.clone(),
                portable: dest.clone(),
            }),
        },
        edition(validation_only),
    )
    .build(mock_context(noop_assets()))
    .unwrap();
    let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let asar = target(&dest).primary_asar;
    let original = hashes(&source_payload);
    let webview = webview_hash(&source_payload);
    assert_eq!(webview.is_some(), version == "26.1123.13983.0");
    if remove {
        if validation_only {
            assert_sidebar_payload(&asar, true);
        }
        let removal = review(&view, &asar, "remove");
        assert_eq!(removal["version"], version);
        assert!(removal["providerOrigin"].is_null());
        assert_commit(apply(&view, &asar, "remove", &removal["confirmation"]).unwrap());
        assert_eq!(hashes(&dest), original);
        assert!(invoke(
            &view,
            "preview_codex_account_sidebar",
            json!({"asarPath":asar,"action":"remove"})
        )
        .is_err());
    } else {
        assert!(invoke(
            &view,
            "preview_codex_account_sidebar",
            json!({"asarPath":stock.primary_asar,"action":"install"})
        )
        .is_err());
        let cloned = invoke(
            &view,
            "prepare_codex_portable_copy",
            json!({
                "sourceRoot":source,"destRoot":dest,
            }),
        )
        .unwrap();
        assert_eq!(cloned["asarSha256"], original[0]);
        assert_eq!(cloned["exeSha256"], original[1]);
        assert_eq!(webview_hash(&dest), webview);
        let stale = review(&view, &asar, "install");
        let latest = review(&view, &asar, "install");
        assert_ne!(latest["confirmation"], stale["confirmation"]);
        assert_eq!(latest["version"], version);
        assert_eq!(latest["providerOrigin"], "https://api.example.com");
        for error in [
            apply(&view, &asar, "install", &stale["confirmation"]).unwrap_err(),
            apply(&view, &asar, "remove", &latest["confirmation"]).unwrap_err(),
        ] {
            assert_eq!(error["code"], "precondition_failed", "{error}");
        }
        running.store(true, Ordering::SeqCst);
        let blocked = apply(&view, &asar, "install", &latest["confirmation"]).unwrap_err();
        assert_eq!(blocked["code"], "process_running", "{blocked}");
        running.store(false, Ordering::SeqCst);
        assert_eq!(hashes(&dest), original);
        let latest = review(&view, &asar, "install");
        if webview.is_some() {
            let renderer = dest.join("resources/webview.asar");
            let mut changed = fs::OpenOptions::new().append(true).open(&renderer).unwrap();
            let size = changed.metadata().unwrap().len();
            changed.write_all(&[0]).unwrap();
            drop(changed);
            let refused = apply(&view, &asar, "install", &latest["confirmation"]).unwrap_err();
            assert_eq!(refused["code"], "precondition_failed", "{refused}");
            assert_eq!(hashes(&dest), original);
            fs::OpenOptions::new()
                .write(true)
                .open(&renderer)
                .unwrap()
                .set_len(size)
                .unwrap();
            assert_eq!(webview_hash(&dest), webview);
        }
        let latest = review(&view, &asar, "install");
        assert_commit(apply(&view, &asar, "install", &latest["confirmation"]).unwrap());
        assert_sidebar_payload(&asar, validation_only);
        assert!(apply(&view, &asar, "install", &latest["confirmation"]).is_err());
        assert_ne!(hashes(&dest), original);
        assert!(invoke(&view, "localize_codex", json!({"asarPath":asar})).is_err());
        // The HTTPS release policy was exercised above. Use the same engine with an isolated
        // synthetic loopback service for real host UI and process measurements.
        let removal = review(&view, &asar, "remove");
        assert_eq!(removal["version"], version);
        assert_commit(apply(&view, &asar, "remove", &removal["confirmation"]).unwrap());
        assert_eq!(hashes(&dest), original);
        if !validation_only {
            stage_loopback_fixture(&app.state::<AppState>(), &asar);
            let patched = hashes(&dest);
            assert_ne!(patched, original);
            println!("fixture ASAR {} and launcher {}", patched[0], patched[1]);
        }
    }
    assert_eq!(hashes(&source_payload), original);
    assert_eq!(webview_hash(&source_payload), webview);
    assert_eq!(webview_hash(&dest), webview);
    assert_eq!(
        fs::read_to_string(home.join("config.toml")).unwrap(),
        CONFIG
    );
    assert_eq!(
        fs::read_to_string(home.join("history.jsonl")).unwrap(),
        HISTORY
    );
    assert!(!fs::read_to_string(state.join("audit.jsonl"))
        .unwrap()
        .contains("experimental_bearer_token"));
}

fn assert_sidebar_payload(asar: &Path, validation_only: bool) {
    let parsed = asar_core::open_header(asar).unwrap();
    let preload = parsed.read_entry_utf8(".vite/build/preload.js").unwrap();
    assert!(
        preload.contains(r#"const webActions = [["balance","查看余额"],["homepage","访问官网"]];"#)
    );
    assert!(!preload.contains("https://api.example.com/account"));
    assert!(preload.contains(if validation_only {
        "const balanceEnabled = false;"
    } else {
        "const balanceEnabled = true;"
    }));
    if validation_only {
        let binding = r#"require("./cca-account-portal.cjs").install("#;
        let policy = parsed
            .entries()
            .iter()
            .filter(|entry| {
                entry
                    .relative_path
                    .starts_with(".vite/build/early-bootstrap-")
                    && entry.relative_path.ends_with(".js")
            })
            .find_map(|entry| {
                let source = parsed.read_entry_utf8(&entry.relative_path).unwrap();
                let (_, arguments) = source.split_once(binding)?;
                let json_start = arguments.find(",{")? + 1;
                serde_json::Deserializer::from_str(&arguments[json_start..])
                    .into_iter::<Value>()
                    .next()
                    .map(Result::unwrap)
            })
            .expect("the patched bootstrap must pass the policy to the portal module");
        assert_eq!(policy["fixture"], false);
        assert_eq!(policy["validation"], "https://api.example.com/v1/models");
        assert_eq!(policy["validationCooldownMs"], 15_000);
        for key in [
            "balance",
            "balanceCooldownMs",
            "balanceFormat",
            "allowModelKeyOnBalanceOrigin",
        ] {
            assert!(policy.get(key).is_none(), "unexpected policy field {key}");
        }
    }
}

fn stage_loopback_fixture(state: &AppState, asar: &Path) {
    let policy = AccountSidebarPolicy::fixture(61913)
        .unwrap()
        .with_windows_menu();
    let preview = state
        .coordinator
        .preview_codex_account_sidebar(asar, Action::Install, Some(&policy))
        .unwrap();
    let assets = AccountSidebarAssets {
        main: include_bytes!("../../crates/adapters/codex/src/account_portal/main.cjs"),
        preload: include_bytes!("../../crates/adapters/codex/src/account_portal/preload.js"),
        route_switch: None,
    };
    let journal = state
        .coordinator
        .apply_codex_account_sidebar(
            asar,
            Action::Install,
            &preview.confirmation,
            Some((&policy, assets)),
            state.process_probe.as_ref(),
        )
        .unwrap();
    assert_commit(serde_json::to_value(journal).unwrap());
}
