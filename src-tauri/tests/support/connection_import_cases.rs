use super::*;
use cca_app_manager_lib::flavor::ConnectionPreset;
use tauri::Manager;

const DIRECT: &str = "cca://import?app=codex&baseUrl=https%3A%2F%2Fgateway.fixture.test%2Fprivate-path&model=private-model";

fn pending(view: &tauri::WebviewWindow<MockRuntime>) -> Value {
    invoke(view, "get_pending_connection_import", json!({})).unwrap()
}

#[test]
fn shell_root_path_preserves_the_existing_route_and_exact_portal_authorization() {
    let fixture = Fixture::new();
    let mut flavor = super::portal_cases::locked_fixture();
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.status_enabled = true;
    portal.clients.claude = true;
    flavor.presets = vec![serde_json::from_value(json!({
        "id":"public-demo","name":"Demo","baseUrl":"https://gateway.fixture.test/v1","model":"preset-model"
    })).unwrap()];
    let (app, view) = fixture.with_flavor(flavor);

    let query = "flavor=test-distribution&portal=account&app=claude&action=account_status";
    let status = format!("cca://portal?{query}");
    let official = status.replace("account_status", "switch_official");
    for (link, kind, client) in [
        (status.as_str(), "portalStatus", "claude-desktop"),
        (official.as_str(), "official", "claude-desktop"),
        (
            "cca://switch-mode?app=codex&mode=official",
            "official",
            "codex",
        ),
        (
            "cca://switch-mode?app=codex&mode=provider",
            "savedProvider",
            "codex",
        ),
        (
            "cca://import?app=codex&preset=public-demo",
            "provider",
            "codex",
        ),
        (DIRECT, "provider", "codex"),
    ] {
        for raw in [link.to_owned(), link.replacen('?', "/?", 1)] {
            let draft = receive(&app, &view, &raw);
            assert_eq!(
                (draft["kind"].as_str(), draft["client"].as_str()),
                (Some(kind), Some(client))
            );
            assert!(invoke(
                &view,
                "confirm_connection_switch",
                json!({"client":client,"confirmation":draft["id"]})
            )
            .is_err());
        }
    }

    for path in [
        "//", "/.", "/./", "/..", "/sub/../", "/%2e/", "/%2F", "%2F", "\\",
    ] {
        for (route, fields) in [
            ("portal", query),
            ("switch-mode", "app=codex&mode=official"),
            ("import", "app=codex&preset=public-demo"),
        ] {
            assert_eq!(
                receive(&app, &view, &format!("cca://{route}{path}?{fields}"))["kind"],
                "rejected"
            );
        }
    }
    for raw in [
        format!("cca://user@portal/?{query}"),
        format!("cca://portal:80/?{query}"),
        format!("cca://portal/?{query}&app=claude"),
        format!("cca://portal/?{query}#fragment"),
        format!(
            "cca://portal/?{}",
            query.replace("test-distribution", "another-distribution")
        ),
        format!(
            "cca://portal/?{}",
            query.replace("portal=account", "portal=another")
        ),
        format!(
            "cca://portal/?{}",
            query.replace("app=claude", "app=antigravity")
        ),
        format!(
            "cca://portal/?{}",
            query.replace("action=account_status", "action=homepage")
        ),
        format!(
            "cca://portal/?{}",
            query.replace("app=claude", "app=%63laude")
        ),
        format!(
            "cca://portal/?{}",
            query.replace(
                "&app=claude&action=account_status",
                "&action=account_status&app=claude"
            )
        ),
        "cca://switch-mode/?app=codex&mode=official&app=codex".to_owned(),
        "cca://import/?app=codex&preset=public-demo&preset=public-demo".to_owned(),
    ] {
        assert_eq!(receive(&app, &view, &raw)["kind"], "rejected");
    }
    assert_eq!(
        fs::read(fixture.home.join("auth.json")).unwrap(),
        fixture.auth
    );
    assert_eq!(
        fs::read(fixture.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert!(fixture.memory.values.lock().unwrap().is_empty());
    assert!(fixture.opened.lock().unwrap().is_empty());
}
pub(super) fn receive(
    app: &tauri::App<MockRuntime>,
    view: &tauri::WebviewWindow<MockRuntime>,
    raw: &str,
) -> Value {
    assert!(app
        .state::<ConnectionIpcState>()
        .receive_connection_link(raw));
    pending(view)
}
pub(super) fn import_preview(
    view: &tauri::WebviewWindow<MockRuntime>,
    draft: &Value,
    key: Option<&str>,
) -> Result<Value, Value> {
    let mut args = json!({"importId":draft["id"]});
    if let Some(key) = key {
        args["apiKey"] = json!(key);
    }
    invoke(view, "preview_connection_import", args)
}

#[test]
fn direct_import_requires_a_local_key_and_explicit_native_confirmation() {
    let f = Fixture::new();
    let (app, view) = f.open_with_policy(&[], true);
    let draft = receive(&app, &view, DIRECT);
    assert_eq!(
        draft,
        json!({"id":draft["id"], "client":"codex", "kind":"provider", "providerHost":null})
    );
    assert!(import_preview(&view, &draft, None).is_err());
    assert!(invoke(
        &view,
        "preview_connection_import",
        json!({"importId":draft["id"],"apiKey":{KEY:KEY}})
    )
    .is_err());
    let preview = import_preview(&view, &draft, Some(KEY)).unwrap();
    assert_eq!(preview["providerHost"], "gateway.fixture.test");
    for value in [&draft, &preview] {
        assert!(!value.to_string().contains("private-model"));
        assert!(!value.to_string().contains("private-path"));
    }
    assert_eq!(pending(&view), draft);
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert!(f.memory.values.lock().unwrap().is_empty());
    assert!(invoke(
        &view,
        "confirm_connection_switch",
        json!({"client":"claude-code","confirmation":preview["confirmation"]})
    )
    .is_err());
    assert!(invoke(
        &view,
        "confirm_connection_switch",
        json!({"client":"codex","confirmation":draft["id"]})
    )
    .is_err());
    assert_eq!(confirm(&view, &preview).unwrap(), "Provider");
    assert!(pending(&view).is_null());
    assert!(confirm(&view, &preview).is_err());
    let config = fs::read_to_string(f.home.join("config.toml")).unwrap();
    assert!(config.contains("private-model") && config.contains("private-path"));
    let official = receive(&app, &view, "cca://switch-mode?app=codex&mode=official");
    assert_eq!(official["kind"], "official");
    assert!(import_preview(&view, &official, Some(KEY)).is_err());
    let p = import_preview(&view, &official, None).unwrap();
    assert_eq!(confirm(&view, &p).unwrap(), "Official");
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    let saved = receive(&app, &view, "cca://switch-mode?app=codex&mode=provider");
    assert_eq!(saved["kind"], "savedProvider");
    let p = import_preview(&view, &saved, None).unwrap();
    assert_eq!(confirm(&view, &p).unwrap(), "Provider");
    clean_logs(&view);
    scan_journals(&f.root.join("state"));

    let before = fs::read(f.home.join("config.toml")).unwrap();
    let secret_host = format!("{}.fixture.test", KEY.to_ascii_lowercase());
    let raw = format!("cca://import?app=codex&baseUrl=https%3A%2F%2F{secret_host}&model=m");
    let draft = receive(&app, &view, &raw);
    assert_eq!(draft["kind"], "provider");
    assert!(draft["providerHost"].is_null());
    let rejected = import_preview(&view, &draft, Some("another-private-credential")).unwrap_err();
    assert!(!rejected
        .to_string()
        .to_ascii_lowercase()
        .contains(&secret_host));
    assert!(rejected.get("confirmation").is_none());
    assert!(invoke(
        &view,
        "confirm_connection_switch",
        json!({"client":"codex","confirmation":draft["id"]})
    )
    .is_err());
    assert_eq!(fs::read(f.home.join("config.toml")).unwrap(), before);
    let recognizable = receive(
        &app,
        &view,
        "cca://import?app=codex&baseUrl=https%3A%2F%2Fsk-privatefixture.fixture.test&model=m",
    );
    assert_eq!(recognizable["kind"], "rejected");
    assert!(recognizable["providerHost"].is_null());
}

#[test]
fn restricted_drafts_and_receipts_follow_the_latest_native_delivery() {
    let f = Fixture::new();
    let preset: ConnectionPreset = serde_json::from_value(json!({"id":"public-demo","name":"Demo","baseUrl":"https://gateway.fixture.test/v1","model":"preset-model"})).unwrap();
    let (app, view) = f.open_with_presets(&["gateway.fixture.test"], false, vec![preset]);
    let saved = receive(&app, &view, "cca://switch-mode?app=codex&mode=provider");
    assert!(import_preview(&view, &saved, None).is_err());
    assert_eq!(pending(&view), saved);
    let preset = receive(&app, &view, "cca://import?app=codex&preset=public-demo");
    let p = import_preview(&view, &preset, Some(KEY)).unwrap();
    assert_eq!(p["providerHost"], "gateway.fixture.test");
    assert_eq!(confirm(&view, &p).unwrap(), "Provider");
    assert!(fs::read_to_string(f.home.join("config.toml"))
        .unwrap()
        .contains("preset-model"));
    let official = receive(&app, &view, "cca://switch-mode?app=codex&mode=official");
    let p = import_preview(&view, &official, None).unwrap();
    let newer = receive(&app, &view, "cca://switch-mode?app=claude&mode=official");
    assert_eq!(newer["client"], "claude-desktop");
    assert!(confirm(&view, &p).is_err());
    assert!(!invoke(
        &view,
        "discard_connection_import",
        json!({"importId":official["id"]})
    )
    .unwrap()
    .as_bool()
    .unwrap());
    assert_eq!(pending(&view), newer);
    assert_eq!(
        invoke(
            &view,
            "discard_connection_import",
            json!({"importId":newer["id"]})
        )
        .unwrap(),
        true
    );
    let c = receive(
        &app,
        &view,
        "cca://switch-mode?app=claude-code&mode=provider",
    );
    assert_eq!(c["client"], "claude-code");
    let allowed = receive(&app, &view, DIRECT);
    let p = import_preview(&view, &allowed, Some(KEY)).unwrap();
    assert_eq!(
        invoke(
            &view,
            "discard_connection_preview",
            json!({"confirmation":p["confirmation"]})
        )
        .unwrap(),
        true
    );
    assert!(pending(&view).is_null());
    assert!(confirm(&view, &p).is_err());
}

#[test]
fn invalid_or_disallowed_link_has_only_a_generic_description_and_no_effect() {
    let f = Fixture::new();
    let (app, view) = f.open(&["gateway.fixture.test"]);
    assert!(!app
        .state::<ConnectionIpcState>()
        .receive_connection_link("https://example.test/"));
    assert!(pending(&view).is_null());
    let official = receive(&app, &view, "cca://switch-mode?app=codex&mode=official");
    let receipt = import_preview(&view, &official, None).unwrap();
    for raw in [
        "cca://other?app=codex", "cca://switch-mode/path?app=codex&mode=official",
        "cca://switch-mode?app=unknown-app&mode=official", "cca://switch-mode?app=codex&mode=apply",
        "cca://import?app=codex&preset=unknown", "cca://import?app=codex&preset=public&model=other",
        "cca://switch-mode?app=codex&mode=official&app=claude", "cca://switch-mode?app=codex&mode=official&confirm=true",
        "cca://switch-mode?app=codex&mode=official&policy=unrestricted",
        "cca://switch-mode?app=codex&mode=official#ignored", "cca://switch-mode?app=codex&mode=official&apiKey=fixture-Tab3-private-api-key",
        "cca://import?app=codex&baseUrl=https%3A%2F%2Funlisted.fixture.test&model=x",
        "cca://import?app=codex&baseUrl=http%3A%2F%2Fgateway.fixture.test&model=x",
        "cca://import?app=codex&baseUrl=https%3A%2F%2Fuser%40gateway.fixture.test&model=x",
        "cca://import?app=codex&baseUrl=https%3A%2F%2Fgateway.fixture.test%3Ftoken%3Dfixture&model=x",
        "cca://import?app=codex&baseUrl=https%3A%2F%2Fgateway.fixture.test&model=%ff",
        "cca://import?app=codex&baseUrl=https%3A%2F%2Fgateway.fixture.test&model=x%0Ainjected",
        "cca://import?app=codex&baseUrl=https%3A%2F%2Fgateway.fixture.test&model=x%2",
        &format!("cca://import?app=codex&preset={}", "x".repeat(8192)),
    ] {
        let d = receive(&app, &view, raw);
        assert_eq!(d,json!({"id":d["id"],"kind":"rejected","client":null,"providerHost":null}));
        assert!(import_preview(&view, &d, Some(KEY)).is_err());
    }
    assert!(confirm(&view, &receipt).is_err());
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert!(f.memory.values.lock().unwrap().is_empty());
    assert!(
        invoke(&view, "get_audit_logs", json!({"privacyMode":false}))
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn current_build_policy_controls_saved_provider_but_keeps_official_return_available() {
    let fixture = Fixture::new();
    {
        let (app, view) = fixture.open(&["gateway.fixture.test"]);
        let draft = receive(&app, &view, DIRECT);
        let p = import_preview(&view, &draft, Some(KEY)).unwrap();
        assert_eq!(confirm(&view, &p).unwrap(), "Provider");
    }
    let (app, view) = fixture.open(&["different.fixture.test"]);
    let official = receive(&app, &view, "cca://switch-mode?app=codex&mode=official");
    let p = import_preview(&view, &official, None).unwrap();
    assert_eq!(confirm(&view, &p).unwrap(), "Official");
    let saved = receive(&app, &view, "cca://switch-mode?app=codex&mode=provider");
    assert!(import_preview(&view, &saved, None).is_err());
    assert_eq!(pending(&view), saved);
    assert_eq!(
        fs::read(fixture.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(
        fs::read(fixture.home.join("auth.json")).unwrap(),
        fixture.auth
    );
}
