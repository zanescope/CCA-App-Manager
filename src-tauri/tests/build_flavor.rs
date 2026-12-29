//! Build-time policy projection and the configuration compiled into the desktop executable.
use cca_app_manager_lib::flavor as flavor_schema;
#[path = "../build_support/flavor_config.rs"]
mod flavor_config;
#[path = "support/flavor_presentation_cases.rs"]
mod presentation_cases;

use std::path::Path;

fn compile(source: Option<&[u8]>) -> Result<flavor_schema::BuildFlavor, &'static str> {
    flavor_config::compile(source, None, |_| Err("fixture has no image"))
        .map(|compiled| compiled.public)
}

#[test]
fn installers_register_the_runtime_protocol_only_for_supported_portal_builds() {
    use std::process::Command;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = root.join("../scripts/check-portal-bundle.mjs");
    let fixture = root.join("tests/fixtures/portal-locked.json");
    let tmp = tempfile::tempdir().unwrap();
    let ide_only = tmp.path().join("ide-only.json");
    let mut source: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&fixture).unwrap()).unwrap();
    source["clientPortal"]["clients"]["codex"]["enabled"] = false.into();
    source["clientPortal"]["clients"]["claude"]["enabled"] = false.into();
    std::fs::write(&ide_only, serde_json::to_vec(&source).unwrap()).unwrap();
    let write = |name: &str, source: &Value| {
        let path = tmp.path().join(name);
        let bytes = serde_json::to_vec(source).unwrap();
        let portal = compile(Some(&bytes)).unwrap().client_portal.unwrap();
        assert!(portal.clients.antigravity && !portal.clients.codex && !portal.clients.claude);
        std::fs::write(&path, bytes).unwrap();
        (path, portal)
    };
    let (_, ide) = write("ide-projection.json", &source);
    assert!(ide.status_enabled);
    assert_eq!(
        ide.presentations.antigravity,
        Some(flavor_schema::PortalPresentation::IdeStatusBar)
    );
    let mut app = source.clone();
    app["clientPortal"]["clients"]["antigravity"] = serde_json::json!({"enabled":true});
    app["clientPortal"]["liveBalance"]["enabled"] = false.into();
    let (key_only, key) = write("key.json", &app);
    assert!(key.status_enabled && key.presentations.antigravity.is_none());
    app["clientPortal"]["keyValidation"]["enabled"] = false.into();
    let (website_only, website) = write("website.json", &app);
    assert!(!website.status_enabled);
    app["clientPortal"]["liveBalance"]["enabled"] = true.into();
    let (balance_only, balance) = write("balance.json", &app);
    assert!(balance.status_enabled && balance.balance_enabled);
    source["clientPortal"]["antigravityAppMcpUrl"] = "https://api.example.com/mcp".into();
    source["clientPortal"]["actions"][0]["visibleWhen"] = "key_invalid".into();
    let (app_with_remote, mixed) = write("app-and-mcp.json", &source);
    assert!(mixed.status_enabled && mixed.presentations.antigravity.is_none());
    source["clientPortal"]["liveBalance"]["enabled"] = false.into();
    source["clientPortal"]["keyValidation"]["enabled"] = false.into();
    let (remote_only, remote) = write("mcp-only.json", &source);
    assert!(!remote.status_enabled && remote.antigravity_app_mcp_url.is_some());

    for (platform, mode, flavor, expected) in [
        ("windows", "default", None, true),
        ("windows", "portal", None, false),
        ("windows", "default", Some(&fixture), false),
        ("windows", "portal", Some(&fixture), true),
        ("linux", "portal", Some(&fixture), true),
        ("darwin", "portal", Some(&fixture), false),
        ("windows", "portal", Some(&ide_only), false),
        ("windows", "default", Some(&ide_only), true),
        ("linux", "portal", Some(&ide_only), false),
        ("windows", "default", Some(&key_only), false),
        ("windows", "portal", Some(&key_only), true),
        ("linux", "portal", Some(&balance_only), true),
        ("linux", "default", Some(&balance_only), false),
        ("darwin", "default", Some(&key_only), true),
        ("darwin", "portal", Some(&balance_only), false),
        ("windows", "portal", Some(&website_only), false),
        ("windows", "default", Some(&website_only), true),
        ("windows", "portal", Some(&app_with_remote), true),
        ("linux", "portal", Some(&remote_only), false),
        ("linux", "default", Some(&remote_only), true),
    ] {
        let mut command = Command::new("node");
        command
            .arg(&script)
            .arg(mode)
            .env("TAURI_ENV_PLATFORM", platform);
        command.env_remove("CCA_FLAVOR_CONFIG");
        if let Some(path) = flavor {
            command.env("CCA_FLAVOR_CONFIG", path);
        }
        let output = command.output().unwrap();
        assert_eq!(
            output.status.success(),
            expected,
            "{platform} {mode} {flavor:?}"
        );
    }
}
use serde_json::{json, Value};

fn locked_source() -> Value {
    json!({
        "schemaVersion": 1,
        "flavorId": "fixture-locked",
        "allowCustomEndpoints": false,
        "alwaysAllowOfficialSubscription": true,
        "allowedEndpointHosts": ["GATEWAY.example", "例子.test"],
        "defaultPresetId":"main",
        "presets": [{
            "id":"main","name":"Test route","group":"Routes","baseUrl":"https://alt.example/api/v1",
            "model":"model-test", "sonnetModel":"sonnet-test"
        }]
    })
}

#[test]
fn current_and_legacy_flavors_project_the_same_canonical_policy() {
    let mut source = locked_source();
    source["flavorId"] = json!("Fixture_Case");
    let public = |s: &Value| compile(Some(&serde_json::to_vec(s).unwrap())).unwrap();
    let v1 = public(&source);
    assert_eq!(v1.schema_version, 1);
    assert_eq!(v1.flavor_id, "Fixture_Case");
    assert_eq!(compile(None).unwrap().schema_version, 1);
    source["schemaVersion"] = json!(2);
    assert_eq!(public(&source), v1);
    source["alwaysAllowOfficialSubscription"] = json!(false);
    assert!(compile(Some(&serde_json::to_vec(&source).unwrap())).is_err());
    let repeated = br#"{"schemaVersion":2,"flavorId":"f","allowCustomEndpoints":false,"allowCustomEndpoints":true,"alwaysAllowOfficialSubscription":true}"#;
    assert!(compile(Some(repeated)).is_err());
}

#[test]
fn default_build_accepts_custom_endpoints_and_has_no_distributor_presets() {
    let default_build = compile(None).unwrap();
    assert!(
        default_build.allow_custom_endpoints && default_build.always_allow_official_subscription
    );
    assert_eq!(default_build.flavor_id, workbench::default_flavor_id());
    assert!(default_build.allowed_endpoint_hosts.is_empty() && default_build.presets.is_empty());
    let mut source = locked_source();
    source["flavorId"] = json!(default_build.flavor_id.to_ascii_uppercase());
    let normalized = compile(Some(&serde_json::to_vec(&source).unwrap())).unwrap();
    assert_eq!(normalized.flavor_id, default_build.flavor_id);
}

#[test]
fn locked_policy_uses_exact_normalized_hosts_and_includes_preset_hosts() {
    let mut source = locked_source();
    source["allowedEndpointHosts"]
        .as_array_mut()
        .unwrap()
        .push(json!("alt.example"));
    let output = compile(Some(&serde_json::to_vec(&source).unwrap())).unwrap();
    let policy = output.endpoint_policy();
    assert!(!policy.allow_custom_endpoints);
    assert!(output.always_allow_official_subscription);
    assert_eq!(output.default_preset_id.as_deref(), Some("main"));
    assert_eq!(output.presets[0].group.as_deref(), Some("Routes"));
    assert_eq!(
        output.presets[0].sonnet_model.as_deref(),
        Some("sonnet-test")
    );
    assert!(output.presets[0].clients.is_empty());
    assert!(output.presets[0].wire_protocol.is_none());

    let mut scoped = locked_source();
    scoped["presets"][0]["clients"] = json!(["claude-desktop", "claude-code"]);
    scoped["presets"].as_array_mut().unwrap().push(json!({
        "id": "ag-genai",
        "name": "Gemini Route",
        "group": "Gemini",
        "clients": ["antigravity"],
        "baseUrl": "https://alt.example",
        "model": "gemini-test",
        "wireProtocol": "genai"
    }));
    let scoped_out = compile(Some(&serde_json::to_vec(&scoped).unwrap())).unwrap();
    assert_eq!(
        scoped_out.presets[0].clients,
        vec!["claude-desktop".to_string(), "claude-code".to_string()]
    );
    assert_eq!(
        scoped_out.presets[1].clients,
        vec!["antigravity".to_string()]
    );
    assert_eq!(
        scoped_out.presets[1].wire_protocol.as_deref(),
        Some("genai")
    );
    assert_eq!(
        policy.allowed_hosts,
        ["alt.example", "gateway.example", "xn--fsqu00a.test"]
            .map(String::from)
            .into()
    );
    let minimal = json!({"schemaVersion":1,"flavorId":"locked","allowCustomEndpoints":false,"alwaysAllowOfficialSubscription":true});
    let no_routes = compile(Some(&serde_json::to_vec(&minimal).unwrap())).unwrap();
    assert!(!no_routes.allow_custom_endpoints && no_routes.always_allow_official_subscription);
    assert!(no_routes.allowed_endpoint_hosts.is_empty());
}

#[test]
fn private_material_and_future_feature_data_never_enter_public_projection_or_errors() {
    const SECRET: &str = "test-only-unpublished-value";
    let mut source = locked_source();
    source["remotePresetManifestUrl"] = json!(SECRET);
    let public = compile(Some(&serde_json::to_vec(&source).unwrap())).unwrap();
    assert!(!serde_json::to_string(&public).unwrap().contains(SECRET));
    for (field, value) in [
        ("branding", json!({"privateNote": SECRET})),
        (
            "clientPortal",
            json!({"enabled": true, "futureSetting": SECRET}),
        ),
    ] {
        source[field] = value;
        assert!(!compile(Some(&serde_json::to_vec(&source).unwrap()))
            .unwrap_err()
            .contains(SECRET));
        source.as_object_mut().unwrap().remove(field);
    }
    source["presets"][0]["apiKey"] = json!(SECRET);
    assert!(!compile(Some(&serde_json::to_vec(&source).unwrap()))
        .unwrap_err()
        .contains(SECRET));
    source["presets"][0]
        .as_object_mut()
        .unwrap()
        .remove("apiKey");
    for url in [
        format!("https://user:{SECRET}@gateway.example"),
        format!("https://gateway.example/api?key={SECRET}"),
        format!("https://gateway.example/#{SECRET}"),
        "http://gateway.example".into(),
        "https:////gateway.example".into(),
        "https:gateway.example/path://x".into(),
    ] {
        source["presets"][0]["baseUrl"] = json!(url);
        assert!(!compile(Some(&serde_json::to_vec(&source).unwrap()))
            .unwrap_err()
            .contains(SECRET));
    }
}

#[test]
fn malformed_or_ambiguous_policies_fail_closed() {
    for (field, value) in [
        ("schemaVersion", json!(0)),
        ("schemaVersion", json!(3)),
        ("allowCustomEndpoints", json!("false")),
        ("alwaysAllowOfficialSubscription", json!(false)),
        ("authorizedEndpointHosts", json!(["typo.example"])),
        ("allowedEndpointHosts", json!(["*.example"])),
        ("allowedEndpointHosts", json!(["gateway.example:443"])),
        ("allowedEndpointHosts", json!(["gate%77ay.example"])),
        ("allowedEndpointHosts", json!(["gateway.example/path"])),
        ("defaultPresetId", json!("unknown")),
    ] {
        let mut source = locked_source();
        source[field] = value;
        assert!(
            compile(Some(&serde_json::to_vec(&source).unwrap())).is_err(),
            "{field}"
        );
    }
    let mut source = locked_source();
    source["presets"] = json!([source["presets"][0], source["presets"][0]]);
    assert!(compile(Some(&serde_json::to_vec(&source).unwrap())).is_err());
    for (patch_key, patch_val) in [
        ("clients", json!(["unknown-client"])),
        ("clients", json!(["codex", "codex"])),
        ("wireProtocol", json!("invalid-proto")),
    ] {
        let mut bad_preset = locked_source();
        bad_preset["presets"][0][patch_key] = patch_val;
        assert!(
            compile(Some(&serde_json::to_vec(&bad_preset).unwrap())).is_err(),
            "preset.{patch_key}"
        );
    }
    let repeated = br#"{"schemaVersion":1,"flavorId":"f","allowCustomEndpoints":false,"allowCustomEndpoints":true,"alwaysAllowOfficialSubscription":true}"#;
    assert!(compile(Some(repeated)).is_err());
}

#[test]
fn desktop_policy_matches_the_public_projection_of_its_build_input() {
    // Cargo tests run with the build environment. The same assertion verifies downstream locked
    // builds and the default executable, including changes to a watched file in place.
    let input = std::env::var_os("CCA_FLAVOR_CONFIG");
    let logo = std::env::var_os("CCA_FLAVOR_LOGO_PATH");
    let expected = flavor_config::compile_from_paths(
        input.as_deref().map(Path::new),
        logo.as_deref().map(Path::new),
        |_| {},
    )
    .unwrap();
    assert_eq!(flavor_schema::BuildFlavor::embedded(), &expected.public);
}

#[test]
fn installed_invoke_handler_reads_compiled_policy_for_custom_endpoint_and_official_preview() {
    use cca_app_manager_lib::{
        audit_store::AuditStore, configure, coordinator::OperationCoordinator,
        path_guard::PathGuard, process_guard::SystemProcessProbe, AppState, SharedStateRoot,
    };
    use tauri::{
        ipc::{CallbackFn, InvokeBody},
        test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY},
        webview::InvokeRequest,
    };

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("fixture-client");
    std::fs::create_dir(&home).unwrap();
    let paths = PathGuard::empty();
    paths.allow_root(&home).unwrap();
    let flavor = flavor_schema::BuildFlavor::embedded();
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            paths,
            AuditStore::open(root.join("audit.jsonl")),
            &flavor.flavor_id,
        )
        .with_codex_config_path(home.join("config.toml")),
        process_probe: Box::new(SystemProcessProbe),
    };
    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let invoke = |name: &str, body: Value| -> Result<Value, Value> {
        get_ipc_response(
            &view,
            InvokeRequest {
                cmd: name.into(),
                callback: CallbackFn(1),
                error: CallbackFn(2),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
                body: InvokeBody::Json(body),
            },
        )
        .map(|reply| reply.deserialize().unwrap())
    };
    assert_eq!(
        invoke("get_build_flavor", json!({})).unwrap(),
        serde_json::to_value(flavor).unwrap()
    );
    let outside = (0..)
        .map(|i| format!("outside-{i}.invalid"))
        .find(|h| !flavor.allowed_endpoint_hosts.contains(h))
        .unwrap();
    let provider = invoke(
        "preview_connection_switch",
        json!({
            "client":"codex","allowCustomEndpoints":true,
            "selection":{"kind":"provider","baseUrl":format!("https://{outside}/v1"),"model":"model-test","apiKey":"test-only-key"}
        }),
    );
    if flavor.allow_custom_endpoints {
        assert!(provider.unwrap()["confirmation"].is_string());
    } else {
        let error = provider.unwrap_err();
        assert_eq!(error["code"], "precondition_failed");
        assert!(error["message"].is_string());
        assert!(!error.to_string().contains("test-only-key"));
        if let Some(preset) = flavor.presets.first() {
            let allowed=invoke("preview_connection_switch",json!({
                "client":"codex","selection":{"kind":"provider","baseUrl":preset.base_url,"model":preset.model,"apiKey":"test-only-key"}
            })).unwrap();
            assert!(allowed["confirmation"].is_string());
        }
    }
    let official = invoke(
        "preview_connection_switch",
        json!({"client":"codex","selection":{"kind":"official"}}),
    )
    .unwrap();
    assert!(official["confirmation"].is_string());

    use cca_app_manager_lib::connections::ConnectionIpcState;
    use tauri::Manager;
    let receiver = app.state::<ConnectionIpcState>();
    let pending = || invoke("get_pending_connection_import", json!({})).unwrap();
    let route =
        format!("cca://import?app=codex&baseUrl=https%3A%2F%2F{outside}%2Fv1&model=fixture");
    assert!(receiver.receive_connection_link(&route));
    let draft = pending();
    let attempt = invoke(
        "preview_connection_import",
        json!({"importId":draft["id"],"apiKey":"test-only-key","allowCustomEndpoints":true}),
    );
    if flavor.allow_custom_endpoints {
        assert_eq!(draft["kind"], "provider");
        assert_eq!(attempt.unwrap()["providerHost"], outside);
    } else {
        assert_eq!(draft["kind"], "rejected");
        assert!(!draft.to_string().contains(&outside));
        assert!(!attempt.unwrap_err().to_string().contains("test-only-key"));
    }
    if let Some(preset) = flavor.presets.first() {
        assert!(receiver
            .receive_connection_link(&format!("cca://import?app=codex&preset={}", preset.id)));
        let request = pending();
        let allowed = invoke(
            "preview_connection_import",
            json!({"importId":request["id"],"apiKey":"test-only-key"}),
        )
        .unwrap();
        assert_eq!(allowed["to"], "Provider");
    }
    assert!(receiver.receive_connection_link("cca://switch-mode?app=codex&mode=official"));
    let request = pending();
    let preview = invoke(
        "preview_connection_import",
        json!({"importId":request["id"]}),
    )
    .unwrap();
    assert_eq!(preview["to"], "Official");
    assert_eq!(
        invoke(
            "discard_connection_import",
            json!({"importId":request["id"]})
        )
        .unwrap(),
        true
    );
    assert!(invoke(
        "confirm_connection_switch",
        json!({"client":"codex","confirmation":preview["confirmation"]})
    )
    .is_err());
    assert!(std::fs::read_dir(home).unwrap().next().is_none());
}

#[test]
fn build_flavor_validates_and_projects_optional_catalog_and_mirror_urls() {
    let mut source = locked_source();
    source["catalogManifestUrl"] = json!("https://catalog.example/cca/catalog.json");
    source["catalogVerifySha256"] = json!("A".repeat(64));
    source["mirrorBaseUrls"] = json!(["https://mirror1.example/", "https://mirror2.example/proxy"]);
    let compiled = compile(Some(&serde_json::to_vec(&source).unwrap())).unwrap();
    assert_eq!(
        compiled.catalog_manifest_url.as_deref(),
        Some("https://catalog.example/cca/catalog.json")
    );
    assert_eq!(
        compiled.catalog_verify_sha256.as_deref(),
        Some("a".repeat(64).as_str())
    );
    assert_eq!(
        compiled.mirror_base_urls,
        vec![
            "https://mirror1.example/".to_string(),
            "https://mirror2.example/proxy".to_string()
        ]
    );

    // Rejects insecure HTTP or invalid SHA-256
    source["catalogManifestUrl"] = json!("http://catalog.example/catalog.json");
    assert!(compile(Some(&serde_json::to_vec(&source).unwrap())).is_err());
    source["catalogManifestUrl"] = json!("https://catalog.example/catalog.json");
    source["catalogVerifySha256"] = json!("not-a-sha256");
    assert!(compile(Some(&serde_json::to_vec(&source).unwrap())).is_err());
    source["catalogVerifySha256"] = json!("a".repeat(64));
    source["mirrorBaseUrls"] = json!(["https://user:pass@mirror.example/"]);
    assert!(compile(Some(&serde_json::to_vec(&source).unwrap())).is_err());
}

#[test]
fn window_logo_and_compiled_flavor_share_the_config_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("channels/manager.json");
    let logo = Path::new("assets/icon.png");
    let expected = tmp.path().join("channels/assets/icon.png");
    assert_eq!(
        flavor_config::resolve_asset_path(Some(&config), logo),
        expected
    );
    assert_eq!(
        flavor_config::resolve_asset_path(Some(&config), &expected),
        expected
    );
    assert_eq!(
        flavor_config::resolve_asset_path(None, logo),
        Path::new(".").join(logo)
    );
}

#[test]
fn manager_metadata_uses_the_workspace_version_in_each_shell() {
    let current = env!("CARGO_PKG_VERSION");
    let package: Value = serde_json::from_str(include_str!("../../package.json")).unwrap();
    let npm_lock: Value = serde_json::from_str(include_str!("../../package-lock.json")).unwrap();
    let tauri: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    for recorded in [
        &package["version"],
        &npm_lock["version"],
        &npm_lock["packages"][""]["version"],
        &tauri["version"],
    ] {
        assert_eq!(recorded, current);
    }
}
