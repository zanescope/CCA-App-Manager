use super::*;
use cca_app_manager_lib::flavor::ConnectionPreset;
use tauri::Manager;

const DIRECT: &str = "cca://import?app=codex&baseUrl=https%3A%2F%2Fgateway.fixture.test%2Fprivate-path&model=private-model";
const COMPATIBLE: &str = "cca://v1/import?resource=provider&app=codex&endpoint=https%3A%2F%2Fgateway.fixture.test%2Fv1&model=fixture-model";

// The fixture strings describe the stock routes. Preserve everything after the
// scheme verbatim, including intentionally malformed paths and query strings.
fn fixture_uri(raw: &str) -> String {
    match raw.strip_prefix("cca://") {
        Some(route) => format!("{}://{route}", external_scheme()),
        None => raw.to_owned(),
    }
}

fn pending(view: &tauri::WebviewWindow<MockRuntime>) -> Value {
    invoke(view, "get_pending_connection_import", json!({})).unwrap()
}

#[test]
fn local_route_is_manual_only_even_if_a_link_references_a_saved_slot() {
    let f = Fixture::new();
    // Keep the custom endpoint policy, but isolate the candidate even on a host
    // where the actual configured edition is already registered.
    let mut flavor = BuildFlavor::embedded().clone();
    flavor.flavor_id = workbench::next_tx_id("cc-switch-test");
    flavor.allow_custom_endpoints = true;
    flavor.allowed_endpoint_hosts.clear();
    flavor.presets.clear();
    flavor.default_preset_id = None;
    let (app, view) = f.with_flavor(flavor);
    let state = app.state::<ConnectionIpcState>();
    // Exercise the compatibility parser itself. An opted-out handler would
    // reject even the positive control before looking at the endpoint.
    invoke(
        &view,
        "set_cc_switch_import_enabled",
        json!({"enabled":true}),
    )
    .unwrap();
    assert_eq!(receive(&app, &view, COMPATIBLE)["kind"], "provider");
    for authority in [
        "http%3A%2F%2Flocalhost",
        "https%3A%2F%2F127.0.0.1",
        "https%3A%2F%2F10.0.0.1",
    ] {
        let url = format!("cca://import?app=codex&baseUrl={authority}%2Fv1&model=demo");
        assert_eq!(receive(&app, &view, &url)["kind"], "rejected");
        let rejected = pending(&view);
        let url = format!(
            "cca://v1/import?resource=provider&app=codex&endpoint={authority}%2Fv1&model=demo"
        );
        // Unlike a native import, malformed compatibility links are ignored
        // entirely. They must not even replace the pending rejection notice.
        for raw in [fixture_uri(&url), url.replacen("cca:", "ccswitch:", 1)] {
            assert!(!state.receive_connection_link(&raw));
            let current = pending(&view);
            assert_eq!(current["kind"], "rejected");
            assert_eq!(current, rejected);
            assert!(import_preview(&view, &current, Some(KEY)).is_err());
        }
    }
    assert!(f.memory.values.lock().unwrap().is_empty());
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    let selection = json!({"kind":"provider","baseUrl":" HTTP://localhost:80/v1 ","model":"demo","apiKey":"local"});
    let initial = preview(&view, selection);
    assert_eq!(initial["providerHost"], "localhost");
    assert_eq!(confirm(&view, &initial).unwrap(), "Provider");
    let config = fs::read_to_string(f.home.join("config.toml")).unwrap();
    assert!(config.contains("http://localhost"));
    let back = preview(&view, json!({"kind":"official"}));
    assert_eq!(confirm(&view, &back).unwrap(), "Official");
    let link = receive(&app, &view, "cca://switch-mode?app=codex&mode=provider");
    assert!(import_preview(&view, &link, None).is_err());
    assert_eq!(status(&view)["slot"], "Official");
    let manual = preview(&view, json!({"kind":"savedProvider"}));
    assert_eq!(confirm(&view, &manual).unwrap(), "Provider");
}

#[test]
fn provided_api_key_is_saved_once_and_never_applied_or_returned() {
    let f = Fixture::new();
    let (app, view) = f.open_with_policy(&[], true);
    let command = "import_provided_profile";
    let args = json!({
        "client":"codex","apiKey":KEY,
        "provider":{"app":"codex","endpoint":"https://gateway.fixture.test/v1","model":"fixture-model"}
    });
    let other = tauri::WebviewWindowBuilder::new(&app, "other", Default::default())
        .build()
        .unwrap();
    assert!(invoke(&other, command, args.clone()).is_err());
    let save_pending = "save_pending_connection_profile";
    let draft = receive(&app, &view, DIRECT);
    let args_id = json!({"importId":draft["id"]});
    assert!(invoke(&other, save_pending, args_id.clone()).is_err());
    assert!(invoke(&view, save_pending, args_id).is_err());
    assert_eq!(pending(&view), draft);
    assert!(invoke(
        &view,
        "discard_connection_import",
        json!({"importId":draft["id"]})
    )
    .unwrap()
    .as_bool()
    .unwrap());
    let mut mismatch = args.clone();
    mismatch["provider"]["app"] = json!("claude");
    assert!(invoke(&view, command, mismatch).is_err());
    let mut unsafe_route = args.clone();
    unsafe_route["provider"]["model"] = json!(KEY);
    assert!(invoke(&view, command, unsafe_route).is_err());
    assert!(f.memory.values.lock().unwrap().is_empty());
    let first = invoke(&view, command, args.clone()).unwrap();
    assert!(first.is_string());
    assert_eq!(first, invoke(&view, command, args.clone()).unwrap());
    let mut second = args;
    second["apiKey"] = json!(OTHER_KEY);
    assert_ne!(first, invoke(&view, command, second).unwrap());
    let list = invoke(&view, "list_connection_profiles", json!({"client":"codex"})).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert!(list
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["isActive"] == false));
    confidential(&list);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert!(pending(&view).is_null());
    // Library-only imports must not create a switch record.
    assert_eq!(status(&view)["slot"], "Official");
    for privacy in [false, true] {
        let args = json!({"privacyMode":privacy});
        let logs = invoke(&view, "get_audit_logs", args.clone()).unwrap();
        assert!(logs.as_array().unwrap().is_empty());
        confidential(&invoke(&view, "export_audit_logs", args).unwrap());
    }
    scan_journals(&f.root.join("state"));
}

#[test]
fn sync_only_returns_public_routes_for_the_selected_client_and_edition() {
    let f = Fixture::new();
    let config = r#"model_provider = "demo"
model = "fixture-model"
[model_providers.demo]
base_url = "https://gateway.fixture.test/v1"
wire_api = "responses"
extra_note = "not-for-the-ui"
"#;
    fs::write(f.home.join("config.toml"), config).unwrap();
    let (app, view) = f.open_with_policy(&[], true);
    let command = "discover_connection_profiles";
    let args = json!({"client":"codex","source":"local"});
    let result = invoke(&view, command, args.clone()).unwrap();
    assert_eq!(result.as_array().unwrap().len(), 1);
    assert_eq!(result[0]["model"], "fixture-model");
    assert_eq!(result[0]["base_url"], "https://gateway.fixture.test/v1");
    assert!(!result.to_string().contains("not-for-the-ui"));
    assert!(invoke(
        &view,
        command,
        json!({"client":"codex","source":"../profile"})
    )
    .is_err());
    let other = tauri::WebviewWindowBuilder::new(&app, "other", Default::default())
        .build()
        .unwrap();
    assert!(invoke(&other, command, args.clone()).is_err());
    let (_locked, locked_view) = f.open(&["other.fixture.test"]);
    assert_eq!(
        invoke(&locked_view, command, args.clone()).unwrap(),
        json!([])
    );
    let preset: ConnectionPreset = serde_json::from_value(json!({
        "id":"demo","name":"Demo","baseUrl":"https://gateway.fixture.test/v1",
        "clients":["codex"],"model":"default"
    }))
    .unwrap();
    let (_edition, branded) = f.open_with_presets(&["gateway.fixture.test"], false, vec![preset]);
    assert_eq!(invoke(&branded, command, args.clone()).unwrap(), result);
    assert_eq!(
        fs::read_to_string(f.home.join("config.toml")).unwrap(),
        config
    );
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert!(f.memory.values.lock().unwrap().is_empty());
    assert!(pending(&view).is_null());
    fs::write(
        f.home.join("config.toml"),
        config.replace("fixture-model", "sk-redacted-fixture"),
    )
    .unwrap();
    assert_eq!(invoke(&view, command, args).unwrap(), json!([]));
}

#[test]
fn cc_switch_compatibility_is_opt_in_per_edition_and_preserves_other_imports() {
    let f = Fixture::new();
    // Never open Settings if the real edition is already the Windows default.
    let mut flavor = BuildFlavor::embedded().clone();
    flavor.flavor_id = workbench::next_tx_id("cc-switch-test");
    flavor.allow_custom_endpoints = true;
    flavor.allowed_endpoint_hosts.clear();
    flavor.presets.clear();
    flavor.default_preset_id = None;
    let (app, view) = f.with_flavor(flavor.clone());
    let state = app.state::<ConnectionIpcState>();
    let enabled = |view| invoke(view, "get_cc_switch_import_enabled", json!({})).unwrap();
    let set = |value| {
        invoke(
            &view,
            "set_cc_switch_import_enabled",
            json!({"enabled":value}),
        )
        .unwrap()
    };
    let args = json!({"provider":{"app":"codex","endpoint":"https://gateway.fixture.test/v1","model":"fixture-model"}});
    assert_eq!(enabled(&view), false);
    assert!(invoke(&view, "open_cc_switch_default_apps", json!({})).is_err());
    let existing = receive(&app, &view, DIRECT);
    let external = COMPATIBLE.replacen("cca:", "ccswitch:", 1);
    assert!(!state.receive_connection_link(&external));
    let compatible = fixture_uri(COMPATIBLE);
    assert!(!state.receive_connection_link(&compatible));
    assert!(invoke(&view, "queue_cc_switch_import", args.clone()).is_err());
    assert_eq!(pending(&view), existing);
    set(true);
    assert_eq!(enabled(&view), true);
    let (_new_app, restarted) = f.with_flavor(flavor);
    let (_locked_app, other) = f.open(&["gateway.fixture.test"]);
    assert_eq!(enabled(&restarted), true);
    assert_eq!(enabled(&other), false);
    assert!(!state.receive_connection_link(&external.replace("v1/import", "v1/other")));
    for extra in [
        "&apiKey=invalid",
        "&enabled=true",
        "&usageScript=x",
        "&config=x",
        "&app=claude",
    ] {
        assert!(!state.receive_connection_link(&format!("{compatible}{extra}")));
    }
    assert_eq!(pending(&view), existing);
    set(false);
    assert_eq!(pending(&view), existing);
    set(true);
    let activation = receive(
        &app,
        &view,
        &format!("{external}&apiKey={KEY}&enabled=true"),
    );
    confidential(&activation);
    assert_eq!(activation["client"], "codex");
    assert_eq!(activation["kind"], "provider");
    assert!(import_preview(&view, &activation, None).is_err());
    assert!(f.memory.values.lock().unwrap().is_empty());
    set(false);
    assert!(pending(&view).is_null());
    set(true);
    let draft = receive(&app, &view, COMPATIBLE);
    assert_eq!(draft["kind"], "provider");
    assert!(import_preview(&view, &draft, None).is_err());
    let preview = import_preview(&view, &draft, Some(KEY)).unwrap();
    assert_eq!(preview["providerHost"], "gateway.fixture.test");
    set(false);
    assert!(pending(&view).is_null());
    assert!(confirm(&view, &preview).is_err());
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert!(f.memory.values.lock().unwrap().is_empty());
    set(true);
    invoke(&view, "queue_cc_switch_import", args).unwrap();
    let pasted = pending(&view);
    assert_eq!(pasted["client"], "codex");
    assert!(import_preview(&view, &pasted, None).is_err());
    let preview = import_preview(&view, &pasted, Some(KEY)).unwrap();
    assert_eq!(confirm(&view, &preview).unwrap(), "Provider");
    assert!(fs::read_to_string(f.home.join("config.toml"))
        .unwrap()
        .contains("fixture-model"));
    clean_logs(&view);
}

#[test]
fn cc_switch_paste_rejects_extra_fields_and_honors_the_locked_endpoint_policy() {
    let f = Fixture::new();
    let (app, view) = f.open(&["gateway.fixture.test"]);
    let other = tauri::WebviewWindowBuilder::new(&app, "other", Default::default())
        .build()
        .unwrap();
    let toggle = json!({"enabled":true});
    assert!(invoke(&other, "set_cc_switch_import_enabled", toggle.clone()).is_err());
    for command in [
        "get_cc_switch_default_status",
        "open_cc_switch_default_apps",
    ] {
        assert!(invoke(&other, command, json!({})).is_err());
    }
    invoke(&view, "set_cc_switch_import_enabled", toggle).unwrap();
    let provider = json!({"app":"claude","endpoint":"https://gateway.fixture.test","sonnetModel":"fixture-sonnet"});
    let command = "queue_cc_switch_import";
    assert!(invoke(&other, command, json!({"provider":provider})).is_err());
    for (key, value) in [
        ("apiKey", KEY),
        (KEY, KEY),
        ("usageScript", "unexpected"),
        ("config", "unexpected"),
        ("endpoint", "https://other.fixture.test"),
        ("endpoint", "http://gateway.fixture.test"),
        ("endpoint", "https://user@gateway.fixture.test"),
        ("app", "unknown"),
        ("apiFormat", "openai_chat"),
    ] {
        let mut invalid = provider.clone();
        invalid[key] = json!(value);
        let error = invoke(&view, command, json!({"provider":invalid})).unwrap_err();
        confidential(&error);
        assert!(pending(&view).is_null());
    }
    for (app_name, client) in [
        ("claude", "claude-code"),
        ("claude-desktop", "claude-desktop"),
    ] {
        let mut public = provider.clone();
        public["app"] = json!(app_name);
        invoke(&view, command, json!({"provider":public})).unwrap();
        let draft = pending(&view);
        assert_eq!(draft["client"], client);
        assert_eq!(draft["providerHost"], "gateway.fixture.test");
        assert!(draft.get("previewOnOpen").is_none());
        assert!(!draft.to_string().contains("fixture-sonnet"));
    }
    assert!(f.memory.values.lock().unwrap().is_empty());
    assert!(f.opened.lock().unwrap().is_empty());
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
        .receive_connection_link(&fixture_uri(raw)));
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
    let foreign = if external_scheme() == "cca" {
        "unregistered-fixture"
    } else {
        "cca"
    };
    assert!(!app
        .state::<ConnectionIpcState>()
        .receive_connection_link(&format!("{foreign}://switch-mode?app=codex&mode=official")));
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
