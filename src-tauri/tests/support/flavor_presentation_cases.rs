use super::{compile, flavor_config, flavor_schema::PortalAction, locked_source};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn configured() -> Value {
    let mut s = locked_source();
    s["branding"] = json!({
        "appName":"Fixture Workbench", "subtitle":"Client connections", "badgeText":"Fixture",
        "footerText":"Public documentation", "themeAccent":"#2277AA",
        "supportLinks":[{"label":"Help","url":"https://help.example/docs"}]
    });
    s["clientPortal"] = json!({
        "enabled":true,"portalId":"fixture-entry","displayName":"Service account",
        "allowedPortalHosts":["PORTAL.example"],"defaultOptIn":false,"allowUserToggle":true,
        "showOfficialSwitchAction":true,"clients":{"codex":{"enabled":true,"primaryPlacement":"sidebar_bottom"}},
        "actions":[{"kind":"open_url","id":"balance","label":"Balance","url":"https://portal.example/account"},
            {"kind":"open_url","id":"homepage","label":"Homepage","url":"https://portal.example/","visibleWhen":"key_invalid"},
            {"kind":"manager_deep_link","id":"switch_official","label":"Official","route":"switch-mode"}],
        "keyValidation":{"enabled":true,"authHeader":"bearer","endpointUrl":"https://portal.example/models"},
        "liveBalance":{"enabled":true,"mode":"adaptive","endpointUrl":"https://portal.example/balance"}
    });
    s
}

fn project(s: &Value) -> Result<super::flavor_schema::BuildFlavor, &'static str> {
    compile(Some(&serde_json::to_vec(s).unwrap()))
}

#[test]
fn portal_validation_protocol_is_explicit_and_rejects_mixed_authentication() {
    for (protocol, header) in [
        ("openai", "bearer"),
        ("anthropic", "bearer"),
        ("anthropic", "x-api-key"),
        ("gemini", "x-goog-api-key"),
    ] {
        let mut source = configured();
        source["clientPortal"]["keyValidation"]["protocol"] = json!(protocol);
        source["clientPortal"]["keyValidation"]["authHeader"] = json!(header);
        project(&source).unwrap();
    }
    for (protocol, header) in [
        ("unknown", "bearer"),
        ("gemini", "bearer"),
        ("openai", "x-goog-api-key"),
        ("anthropic", "x-goog-api-key"),
        ("anthropic", "cookie"),
    ] {
        let mut source = configured();
        source["clientPortal"]["keyValidation"]["protocol"] = json!(protocol);
        source["clientPortal"]["keyValidation"]["authHeader"] = json!(header);
        assert!(project(&source).is_err(), "{protocol}/{header}");
    }
}

#[test]
fn codex_in_process_sidebar_requires_explicit_opt_in_and_approved_same_origin_probes() {
    let mut source = configured();
    assert!(
        !project(&source)
            .unwrap()
            .client_portal
            .unwrap()
            .codex_in_process_sidebar
    );
    source["allowedEndpointHosts"] = json!(["portal.example"]);
    source["clientPortal"]["codexInProcessSidebar"] = json!(true);
    source["clientPortal"]["clients"]["codex"]["presentation"] = json!("sidebar");
    assert!(
        project(&source)
            .unwrap()
            .client_portal
            .unwrap()
            .codex_in_process_sidebar
    );
    for (pointer, replacement) in [
        ("/flavorId", json!(workbench::default_flavor_id())),
        ("/allowedEndpointHosts", json!([])),
        ("/clientPortal/clients/codex/enabled", json!(false)),
        (
            "/clientPortal/liveBalance/endpointUrl",
            json!("https://portal.example:444/balance"),
        ),
        ("/clientPortal/keyValidation/enabled", json!(false)),
        (
            "/clientPortal/keyValidation/endpointUrl",
            json!("https://portal.example:444/models"),
        ),
        (
            "/clientPortal/keyValidation/endpointUrl",
            json!("https://x:y@portal.example/models"),
        ),
    ] {
        let mut invalid = source.clone();
        *invalid.pointer_mut(pointer).unwrap() = replacement;
        assert!(project(&invalid).is_err(), "{pointer}");
    }
}

#[test]
fn available_model_picker_requires_the_native_key_probe_and_defaults_to_input() {
    let mut source = configured();
    source["allowedEndpointHosts"] = json!(["portal.example"]);
    let compile = |source: &Value| {
        flavor_config::compile(Some(&serde_json::to_vec(source).unwrap()), None, |_| {
            Err("fixture has no image")
        })
    };
    let default = compile(&source).unwrap();
    assert!(!default.account.available_models);
    for invalid in [
        json!("available"),
        json!("input"),
        json!("true"),
        json!(1),
        json!(null),
    ] {
        source["clientPortal"]["modelPicker"] = invalid;
        assert!(compile(&source).is_err());
    }
    source["clientPortal"]["modelPicker"] = json!(false);
    assert!(!compile(&source).unwrap().account.available_models);
    source["clientPortal"]["modelPicker"] = json!(true);
    let picker = compile(&source).unwrap();
    assert!(picker.account.available_models);
    assert_eq!(picker.public, default.public);
    source["clientPortal"]["keyValidation"]["enabled"] = json!(false);
    assert!(compile(&source).is_err());
}

#[test]
fn native_model_discovery_is_an_independent_build_opt_in_bound_to_key_validation() {
    let mut source = configured();
    source["allowedEndpointHosts"] = json!(["portal.example"]);
    let compile = |source: &Value| {
        flavor_config::compile(Some(&serde_json::to_vec(source).unwrap()), None, |_| {
            Err("fixture has no image")
        })
    };
    let default = compile(&source).unwrap();
    source["clientPortal"]["managedModelDiscovery"] = json!(true);
    assert!(compile(&source).is_err());
    source["clientPortal"]["keyValidation"]["endpointUrl"] =
        json!("https://portal.example/v1/models");
    let enabled = compile(&source).unwrap();
    assert_eq!(enabled.public, default.public);
    assert!(!enabled.account.available_models);
    assert_eq!(
        serde_json::to_value(enabled.account).unwrap()["managed_model_discovery"],
        true
    );
    source["clientPortal"]["keyValidation"]["enabled"] = json!(false);
    assert!(compile(&source).is_err());
}

#[test]
fn codex_native_sidebar_can_use_only_an_authorized_key_probe() {
    let mut source = configured();
    source["allowedEndpointHosts"] = json!(["portal.example"]);
    source["clientPortal"]["codexInProcessSidebar"] = json!(true);
    source["clientPortal"]["clients"]["codex"]["presentation"] = json!("sidebar");
    let compile = |source: &Value| {
        flavor_config::compile(Some(&serde_json::to_vec(source).unwrap()), None, |_| {
            Err("fixture has no image")
        })
    };
    let full = compile(&source).unwrap();
    source["clientPortal"]["liveBalance"]["enabled"] = json!(false);
    let disabled = compile(&source).unwrap();
    source["clientPortal"]
        .as_object_mut()
        .unwrap()
        .remove("liveBalance");
    let absent = compile(&source).unwrap();
    // The UI may learn whether to show the manual query button, never the
    // credential destination or its policy.
    let mut without_balance = full.public;
    let portal = without_balance.client_portal.as_mut().unwrap();
    assert!(portal.balance_enabled);
    portal.balance_enabled = false;
    for compiled in [disabled, absent] {
        assert_eq!(compiled.public, without_balance);
        assert!(compiled.account.balance.is_none());
        assert!(compiled.account.codex_in_process_balance.is_none());
        assert_eq!(
            compiled.account.validation.unwrap().url,
            "https://portal.example/models"
        );
    }
    source["clientPortal"]["keyValidation"]["enabled"] = json!(false);
    assert!(compile(&source).is_err());
}

#[test]
fn codex_balance_endpoint_has_a_separate_explicit_credential_destination() {
    let mut source = configured();
    source["allowedEndpointHosts"] = json!(["portal.example"]);
    source["clientPortal"]["allowedPortalHosts"] = json!(["portal.example", "balance.example"]);
    source["clientPortal"]["codexInProcessSidebar"] = json!(true);
    source["clientPortal"]["clients"]["codex"]["presentation"] = json!("sidebar");
    source["clientPortal"]["liveBalance"]["enabled"] = json!(false);
    source["clientPortal"]["codexInProcessBalance"] = json!({
        "endpointUrl": "https://balance.example/remaining",
        "format": "usdKeyBudget",
        "allowModelKeyOnBalanceOrigin": true
    });
    let compile = |source: &Value| {
        flavor_config::compile(Some(&serde_json::to_vec(source).unwrap()), None, |_| {
            Err("fixture has no image")
        })
    };
    let compiled = compile(&source).unwrap();
    assert!(compiled.account.balance.is_none());
    let approved = compiled.account.codex_in_process_balance.unwrap();
    assert_eq!(approved.endpoint.url, "https://balance.example/remaining");
    for format in [
        "reportedBalance",
        "cnyUsage",
        "usdKeyBudget",
        "usdKeyLimit",
        "sub2ApiUsage",
    ] {
        let mut configured = source.clone();
        configured["clientPortal"]["codexInProcessBalance"]["format"] = json!(format);
        let policy = compile(&configured)
            .unwrap()
            .account
            .codex_in_process_balance
            .unwrap();
        assert_eq!(serde_json::to_value(policy.format).unwrap(), json!(format));
    }
    assert!(compiled
        .public
        .allowed_endpoint_hosts
        .iter()
        .any(|host| host == "portal.example"));
    assert!(!compiled
        .public
        .allowed_endpoint_hosts
        .iter()
        .any(|host| host == "balance.example"));
    for (pointer, replacement) in [
        (
            "/clientPortal/codexInProcessBalance/allowModelKeyOnBalanceOrigin",
            json!(false),
        ),
        (
            "/clientPortal/codexInProcessBalance/endpointUrl",
            json!("https://outside.example/balance"),
        ),
        (
            "/clientPortal/codexInProcessBalance/endpointUrl",
            json!("https://balance.example/remaining?key=x"),
        ),
        (
            "/clientPortal/codexInProcessBalance/format",
            json!("undefinedFormat"),
        ),
        ("/clientPortal/codexInProcessSidebar", json!(false)),
        ("/allowedEndpointHosts", json!(["balance.example"])),
    ] {
        let mut invalid = source.clone();
        *invalid.pointer_mut(pointer).unwrap() = replacement;
        assert!(compile(&invalid).is_err(), "{pointer}");
    }
}

#[test]
fn new_api_quota_requires_an_explicit_currency_scope_and_conversion() {
    let mut source = configured();
    source["allowedEndpointHosts"] = json!(["portal.example"]);
    source["clientPortal"]["codexInProcessSidebar"] = json!(true);
    source["clientPortal"]["clients"]["codex"]["presentation"] = json!("sidebar");
    let quota = json!({
        "scope": "wallet",
        "currency": "CNY",
        "quotaUnitsPerCurrencyUnit": 500000.0 / 7.3
    });
    let format = json!({ "newApiTokenUsage": quota });
    source["clientPortal"]["codexInProcessBalance"] = json!({
        "endpointUrl": "https://portal.example/api/usage/token/",
        "format": format
    });
    let compile = |source: &Value| {
        flavor_config::compile(Some(&serde_json::to_vec(source).unwrap()), None, |_| {
            Err("fixture has no image")
        })
    };
    let compiled = compile(&source).unwrap();
    let balance = compiled.account.codex_in_process_balance.unwrap();
    assert_eq!(serde_json::to_value(balance.format).unwrap(), format);
    let public = serde_json::to_string(&compiled.public).unwrap();
    assert!(!public.contains("newApiTokenUsage"));
    assert!(!public.contains("/api/usage/token/"));

    let mut invalid = vec![json!("newApiTokenUsage")];
    for field in ["scope", "currency", "quotaUnitsPerCurrencyUnit"] {
        let mut incomplete = quota.clone();
        incomplete.as_object_mut().unwrap().remove(field);
        invalid.push(json!({ "newApiTokenUsage": incomplete }));
    }
    for (field, value) in [
        ("scope", json!("subscription")),
        ("currency", json!("EUR")),
        ("quotaUnitsPerCurrencyUnit", json!(0)),
        ("quotaUnitsPerCurrencyUnit", json!(-1)),
        ("quotaUnitsPerCurrencyUnit", json!("500000")),
        ("unexpected", json!(true)),
    ] {
        let mut incompatible = quota.clone();
        incompatible[field] = value;
        invalid.push(json!({ "newApiTokenUsage": incompatible }));
    }
    for format in invalid {
        let mut rejected = source.clone();
        rejected["clientPortal"]["codexInProcessBalance"]["format"] = format;
        assert!(compile(&rejected).is_err());
    }
}

#[test]
fn default_build_is_neutral_and_disabled_portals_produce_no_public_descriptor() {
    let default = compile(None).unwrap();
    assert_eq!(default.branding.app_name, "CCA-App-Manager");
    assert!(default.branding.support_links.is_empty() && default.branding.logo_data_url.is_none());
    assert!(default.client_portal.is_none());
    let mut source = configured();
    source["flavorId"] = json!(workbench::default_flavor_id());
    assert!(project(&source).is_err());
    source["clientPortal"]["enabled"] = json!(false);
    assert!(project(&source).unwrap().client_portal.is_none());
    source["clientPortal"] = Value::Null;
    assert!(project(&source).unwrap().client_portal.is_none());
}

#[test]
fn only_public_branding_and_unconditional_static_actions_reach_the_runtime() {
    let f = project(&configured()).unwrap();
    assert_eq!(f.branding.theme_accent.as_deref(), Some("#2277AA"));
    assert_eq!(f.branding.support_links[0].id, "support-1");
    assert_eq!(f.branding.support_links[0].label, "Help");
    assert_eq!(f.branding.footer_text, "Public documentation");
    let p = f.client_portal.unwrap();
    assert_eq!(p.allowed_portal_hosts, ["portal.example"]);
    assert!(!p.default_opt_in && p.clients.codex && !p.clients.claude && !p.clients.antigravity);
    assert!(matches!(&p.actions[..], [
        PortalAction::OpenUrl { id, url, .. }, PortalAction::ManagerDeepLink {id: official, ..}
    ] if id == "balance" && url == "https://portal.example/account" && official == "switch_official"));
    let wire = serde_json::to_string(&p).unwrap();
    for private in [
        "keyValidation",
        "/models",
        "/balance",
        "liveBalance",
        "Homepage",
        "key_invalid",
    ] {
        assert!(!wire.contains(private));
    }
}

#[test]
fn saved_provider_action_is_optional_and_cannot_replace_the_official_action() {
    let mut source = configured();
    let action = json!({"kind":"manager_deep_link","id":"switch_saved_provider","label":"Saved API","route":"switch-mode"});
    source["clientPortal"]["actions"]
        .as_array_mut()
        .unwrap()
        .push(action.clone());
    let portal = project(&source).unwrap().client_portal.unwrap();
    assert!(
        matches!(portal.actions.last(), Some(PortalAction::ManagerDeepLink { id, .. }) if id == "switch_saved_provider")
    );
    for (field, value) in [
        ("route", "confirm"),
        ("visibleWhen", "key_invalid"),
        ("mode", "provider"),
        ("baseUrl", "https://portal.example"),
        ("apiKey", "private-fixture"),
        ("confirmation", "private-fixture"),
    ] {
        let mut invalid = source.clone();
        invalid["clientPortal"]["actions"][3][field] = json!(value);
        assert!(!project(&invalid).unwrap_err().contains("private-fixture"));
    }
    source["clientPortal"]["actions"]
        .as_array_mut()
        .unwrap()
        .remove(2);
    assert!(project(&source).is_err());
}

#[test]
fn invalid_destinations_controls_duplicate_ids_and_injected_input_fail_at_build_time() {
    let original = configured();
    for bad in [
        "http://portal.example/x",
        "https://portal.example.unlisted.test/x",
        "file:///fixture",
        "https://abc:private-fixture@portal.example",
        "https://portal.example/x?access_token=private-fixture",
        "https://portal.example/#private-fixture",
        "https://por%74al.example/x",
        "https://portal.example\\@outside.example",
    ] {
        for pointer in [
            "/clientPortal/actions/0/url",
            "/clientPortal/actions/1/url",
            "/clientPortal/liveBalance/endpointUrl",
            "/clientPortal/keyValidation/endpointUrl",
        ] {
            let mut s = original.clone();
            *s.pointer_mut(pointer).unwrap() = json!(bad);
            assert!(!project(&s).unwrap_err().contains("private-fixture"));
        }
    }
    for (pointer, value) in [
        ("/clientPortal/allowUserToggle", json!(false)),
        ("/clientPortal/showOfficialSwitchAction", json!(false)),
        ("/clientPortal/actions/1/id", json!("balance")),
        ("/clientPortal/actions/0/id", json!("switch_official")),
        ("/clientPortal/actions/2/route", json!("confirm")),
        ("/clientPortal/allowedPortalHosts/0", json!("*.example")),
        (
            "/branding/themeAccent",
            json!("url(https://outside.example)"),
        ),
        ("/branding/supportLinks/0/url", json!("javascript:alert(1)")),
    ] {
        let mut s = original.clone();
        *s.pointer_mut(pointer).unwrap() = value;
        assert!(project(&s).is_err());
    }
    for field in ["apiKey", "confirmation", "url", "mode"] {
        let mut s = original.clone();
        s["clientPortal"]["actions"][2][field] = json!("private-fixture");
        assert!(!project(&s).unwrap_err().contains("private-fixture"));
    }
    let mut s = original.clone();
    s["clientPortal"]["actions"][2]["visibleWhen"] = json!("key_invalid");
    assert!(project(&s).is_err());
    s["clientPortal"]["actions"].as_array_mut().unwrap().pop();
    assert!(project(&s).is_err());
    let mut s = original.clone();
    s["branding"]["supportLinks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"support-1","label":"duplicate","url":"https://help.example"}));
    assert!(project(&s).is_err());
    let mut s = original;
    s["branding"]["logoDataUrl"] = json!("data:text/html,private-fixture");
    assert!(project(&s).is_err());
}

const SHAPE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><!--private-source-note--><path fill="#333" d="M0 0L4 4"/></svg>"##;

#[test]
fn compile_reads_assets_relative_to_the_flavor_watches_them_and_discards_source_metadata() {
    let root = tempfile::tempdir().unwrap();
    let logo = root.path().join("not-public-logo-name.svg");
    let badge = root.path().join("not-public-badge-name.svg");
    let config = root.path().join("flavor.json");
    let mut s = configured();
    s["clientPortal"]["badgeIconSvgPath"] = json!("not-public-badge-name.svg");
    fs::write(&config, s.to_string()).unwrap();
    fs::write(&logo, SHAPE).unwrap();
    fs::write(&badge, SHAPE).unwrap();
    let mut watched = Vec::new();
    let result = flavor_config::compile_from_paths(
        Some(&config),
        Some(Path::new("not-public-logo-name.svg")),
        |path| watched.push(path.to_owned()),
    )
    .unwrap();
    assert_eq!(watched, [config.clone(), logo.clone(), badge.clone()]);
    let image = result.public.branding.logo_data_url.unwrap();
    assert_eq!(
        result
            .public
            .client_portal
            .unwrap()
            .badge_icon_data_url
            .as_deref(),
        Some(image.as_str())
    );
    let data = STANDARD
        .decode(image.strip_prefix("data:image/svg+xml;base64,").unwrap())
        .unwrap();
    let geometry = std::str::from_utf8(&data).unwrap();
    assert!(geometry.contains("<path") && !geometry.contains("private"));
    for bad in [
        r#"<svg xmlns="http://www.w3.org/2000/svg" onload="test()"/>"#,
        r#"<svg xmlns="http://www.w3.org/2000/svg"><image href="https://outside.example"/></svg>"#,
        r#"<svg xmlns="http://www.w3.org/2000/svg"><path fill="url(https://outside.example)"/></svg>"#,
        r#"<svg xmlns="http://www.w3.org/2000/svg"><script>test()</script></svg>"#,
        r#"<?xml-stylesheet href="https://outside.example"?><svg xmlns="http://www.w3.org/2000/svg"/>"#,
        r#"<!DOCTYPE svg [<!ENTITY x "private">]><svg xmlns="http://www.w3.org/2000/svg">&x;</svg>"#,
    ] {
        fs::write(&badge, bad).unwrap();
        let e = flavor_config::compile_from_paths(Some(&config), Some(&logo), |_| {}).unwrap_err();
        assert!(!e.contains("private") && !e.contains("outside.example"));
    }
}

#[test]
fn only_decoded_static_bounded_png_pixels_are_published() {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .add_text_chunk("Comment".into(), "private-source-note".into())
        .unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[0, 0, 0, 255]).unwrap();
    writer.finish().unwrap();
    bytes.extend_from_slice(b"private-trailer");
    let logo = Some(Path::new("fixture.png"));
    let f = flavor_config::compile(None, logo, |_| Ok(bytes.clone())).unwrap();
    let data = STANDARD
        .decode(
            f.public
                .branding
                .logo_data_url
                .unwrap()
                .strip_prefix("data:image/png;base64,")
                .unwrap(),
        )
        .unwrap();
    assert!(!data.windows(7).any(|w| w == b"private"));
    assert!(flavor_config::compile(None, logo, |_| Ok(vec![0; 512 * 1024 + 1])).is_err());
}

#[test]
fn blueprint_flavor_example_compiles_to_all_three_clients_and_static_entry_actions() {
    let doc = include_str!("../../../docs/design/client-portal.md").replace("\r\n", "\n");
    let example = doc
        .split_once("```json\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    let flavor = flavor_config::compile(Some(example.as_bytes()), None, |_| {
        Ok(SHAPE.as_bytes().to_vec())
    })
    .unwrap();
    let portal = flavor.public.client_portal.unwrap();
    assert!(portal.clients.codex && portal.clients.claude && portal.clients.antigravity);
    assert!(portal.badge_icon_data_url.is_some() && portal.default_opt_in);
    assert!(
        matches!(portal.actions.last(), Some(PortalAction::ManagerDeepLink { id, .. }) if id == "switch_official")
    );
    assert!(portal
        .actions
        .iter()
        .all(|a| !matches!(a, PortalAction::OpenUrl { id, .. } if id == "homepage")));
}

#[test]
fn antigravity_alone_without_an_account_panel_requires_a_visible_public_url() {
    let mut s = configured();
    s["clientPortal"]["clients"] = json!({"antigravity":{"enabled":true}});
    s["clientPortal"]["actions"][0]["visibleWhen"] = json!("key_invalid");
    assert!(project(&s).is_err());
    s["clientPortal"]["clients"]["claude"] = json!({"enabled":true});
    assert!(project(&s).is_ok());
    s["clientPortal"]["clients"]["claude"]["enabled"] = json!(false);
    s["clientPortal"]["actions"][0]["visibleWhen"] = json!("always");
    assert!(project(&s).is_ok());
}

#[test]
fn antigravity_account_panel_only_is_a_usable_portal() {
    let mut source = configured();
    source["clientPortal"] = json!({
        "enabled": true, "portalId": "app-account", "displayName": "账户面板",
        "allowedPortalHosts": ["portal.example"], "showOfficialSwitchAction": false,
        "clients": {"antigravity": {"enabled": true, "presentation": "ideStatusBar"}},
        "antigravityAppMcpUrl": "https://portal.example/account/mcp"
    });
    let portal = project(&source).unwrap().client_portal.unwrap();
    assert!(portal.clients.antigravity);
    assert_eq!(
        portal.antigravity_app_mcp_url.as_deref(),
        Some("https://portal.example/account/mcp")
    );
    assert!(portal.actions.is_empty());
    assert!(portal.presentations.antigravity.is_none());
    assert!(!portal.status_enabled);

    source["clientPortal"]["actions"] = json!([{
        "kind": "manager_deep_link", "id": "switch_official", "label": "切回官方",
        "route": "switch-mode"
    }]);
    let legacy = project(&source).unwrap().client_portal.unwrap();
    assert!(legacy.actions.is_empty());

    source["clientPortal"]["actions"] = json!([]);
    source["clientPortal"]["clients"]["codex"] = json!({"enabled": true});
    source["clientPortal"]["showOfficialSwitchAction"] = json!(true);
    assert!(project(&source).is_err());
}

#[test]
fn claude_account_connector_defaults_to_sidebar_and_requires_approved_public_443() {
    use super::flavor_schema::PortalPresentation;

    let mut source = configured();
    source["clientPortal"]["clients"]["claude"] = json!({"enabled":true});
    source["clientPortal"]["allowedPortalHosts"] =
        json!(["portal.example", "test.local", "loop.localhost"]);
    source["clientPortal"]["claudeAppMcpUrl"] = json!("https://PORTAL.example:443/read/mcp");
    let portal = project(&source).unwrap().client_portal.unwrap();
    assert_eq!(
        portal.presentations.claude,
        Some(PortalPresentation::Sidebar)
    );
    assert_eq!(
        portal.claude_app_mcp_url.as_deref(),
        Some("https://portal.example/read/mcp")
    );

    for url in [
        "http://portal.example/mcp",
        "https://another.example/mcp",
        "https://portal.example:8443/mcp",
        "https://user:secret@portal.example/mcp",
        "https://portal.example/mcp?token=secret",
        "https://portal.example/mcp#secret",
        "https://test.local/mcp",
        "https://loop.localhost/mcp",
    ] {
        let mut rejected = source.clone();
        rejected["clientPortal"]["claudeAppMcpUrl"] = json!(url);
        assert!(project(&rejected).is_err(), "unexpectedly accepted {url}");
    }
    source["clientPortal"]["clients"]["claude"]["enabled"] = json!(false);
    assert!(project(&source).is_err());
}

#[test]
fn claude_account_oauth_keeps_the_public_registration_and_rejects_unsafe_input() {
    let mut source = configured();
    source["clientPortal"]["clients"]["claude"] = json!({"enabled":true});
    source["clientPortal"]["allowedPortalHosts"] =
        json!(["portal.example", "id.example", "id.local", "127.0.0.1"]);
    source["clientPortal"]["claudeAppMcpUrl"] = json!("https://portal.example/mcp");
    let oauth = json!({
        "clientId": "registered-desktop-client",
        "scope": "account:read offline_access",
        "authorizationServer": ["https://id.example", "https://id.example/provider"]
    });
    source["clientPortal"]["claudeAppOAuth"] = oauth.clone();
    let portal = project(&source).unwrap().client_portal.unwrap();
    assert_eq!(
        serde_json::to_value(portal).unwrap()["claudeAppOAuth"],
        oauth
    );

    let mut without_connector = source.clone();
    without_connector["clientPortal"]
        .as_object_mut()
        .unwrap()
        .remove("claudeAppMcpUrl");
    assert!(project(&without_connector).is_err());

    for invalid in [
        json!({"scope":"account:read"}),
        json!({"clientId":""}),
        json!({"clientId":"public", "scope":""}),
        json!({"clientId":"public", "scope":"account:read\tprofile:read"}),
        json!({"clientId":"public", "scope":"account:\"read\""}),
        json!({"clientId":"public", "authorizationServer":[]}),
        json!({"clientId":"public", "clientSecret":"fixture-only"}),
        json!({"clientId":"public", "omitResource":true}),
        json!({"clientId":"public", "headers":{"authorization":"fixture-only"}}),
    ] {
        let mut rejected = source.clone();
        rejected["clientPortal"]["claudeAppOAuth"] = invalid;
        assert!(project(&rejected).is_err());
    }
    for issuer in [
        "http://id.example",
        "https://unlisted.example",
        "https://id.example:8443",
        "https://user@id.example",
        "https://id.example/?token=fixture-only",
        "https://id.example/#fragment",
        "https://id.local",
        "https://127.0.0.1",
    ] {
        let mut rejected = source.clone();
        rejected["clientPortal"]["claudeAppOAuth"]["authorizationServer"] = json!([issuer]);
        assert!(
            project(&rejected).is_err(),
            "unexpectedly accepted {issuer}"
        );
    }
}

#[test]
fn antigravity_app_connector_requires_an_enabled_app_and_public_https_address() {
    let mut source = configured();
    source["clientPortal"]["clients"]["antigravity"] = json!({"enabled":true});
    source["clientPortal"]["antigravityAppMcpUrl"] = json!("https://portal.example/mcp");
    let portal = project(&source).unwrap().client_portal.unwrap();
    assert_eq!(
        portal.antigravity_app_mcp_url.as_deref(),
        Some("https://portal.example/mcp")
    );

    for url in [
        "http://portal.example/mcp",
        "https://unlisted.example/mcp",
        "https://secret@portal.example/mcp",
        "https://portal.example/mcp?key=secret",
        "https://portal.example/mcp#secret",
    ] {
        let mut invalid = source.clone();
        invalid["clientPortal"]["antigravityAppMcpUrl"] = json!(url);
        assert!(
            project(&invalid).is_err(),
            "connector URL must be prevalidated"
        );
    }
    source["clientPortal"]["clients"]["antigravity"]["enabled"] = json!(false);
    assert!(project(&source).is_err());
}

#[test]
fn antigravity_app_oauth_preserves_only_the_public_client_id() {
    let mut source = configured();
    source["clientPortal"]["clients"]["antigravity"] = json!({"enabled":true});
    source["clientPortal"]["antigravityAppMcpUrl"] = json!("https://portal.example/mcp");
    let portal = project(&source).unwrap().client_portal.unwrap();
    assert!(serde_json::to_value(portal)
        .unwrap()
        .get("antigravityAppOAuth")
        .is_none());

    let registration = json!({"clientId":"registered-antigravity-client"});
    source["clientPortal"]["antigravityAppOAuth"] = registration.clone();
    let portal = project(&source).unwrap().client_portal.unwrap();
    assert_eq!(
        serde_json::to_value(portal).unwrap()["antigravityAppOAuth"],
        registration
    );

    let mut without_endpoint = source.clone();
    without_endpoint["clientPortal"]["antigravityAppMcpUrl"] = json!(null);
    assert!(project(&without_endpoint).is_err());
    let mut disabled = source.clone();
    disabled["clientPortal"]["clients"]["antigravity"]["enabled"] = json!(false);
    assert!(project(&disabled).is_err());
    let mut unapproved = source.clone();
    unapproved["clientPortal"]["antigravityAppMcpUrl"] = json!("https://unapproved.example/mcp");
    assert!(project(&unapproved).is_err());

    for invalid in [
        json!({}),
        json!({"clientId":""}),
        json!({"clientId":"test\nregistration"}),
        json!({"clientId":"部门"}),
        json!({"clientId":"client", "clientSecret":"fixture-only"}),
        json!({"clientId":"client", "headers":{"Authorization":"fixture-only"}}),
    ] {
        source["clientPortal"]["antigravityAppOAuth"] = invalid;
        assert!(project(&source).is_err());
    }
}

#[test]
fn host_presentations_are_explicit_and_valid_only_for_the_named_client() {
    use super::flavor_schema::{PortalPresentation, PortalPresentations};
    let mut source = configured();
    assert_eq!(
        project(&source)
            .unwrap()
            .client_portal
            .unwrap()
            .presentations,
        PortalPresentations::default()
    );
    for (client, valid, wrong, expected) in [
        (
            "codex",
            "sidebar",
            "ideStatusBar",
            PortalPresentation::Sidebar,
        ),
        (
            "claude",
            "sidebar",
            "ideStatusBar",
            PortalPresentation::Sidebar,
        ),
        (
            "antigravity",
            "ideStatusBar",
            "sidebar",
            PortalPresentation::IdeStatusBar,
        ),
    ] {
        source["clientPortal"]["clients"][client] = json!({"enabled": true, "presentation": valid});
        let settings = project(&source)
            .unwrap()
            .client_portal
            .unwrap()
            .presentations;
        assert_eq!(
            serde_json::to_value(settings).unwrap()[client],
            serde_json::to_value(expected).unwrap()
        );
        source["clientPortal"]["clients"][client]["presentation"] = json!(wrong);
        assert!(project(&source).is_err());
        source = configured();
    }
    for client in ["codex", "claude", "antigravity"] {
        source["clientPortal"]["clients"][client] =
            json!({"enabled":true,"presentation":"macServicesMenu"});
        assert!(
            project(&source).is_err(),
            "the Services menu requires injectNativeMenu"
        );
        source = configured();
    }
    source["clientPortal"]["clients"]["claude"] = json!({"enabled":false,"presentation":"sidebar"});
    assert_eq!(
        project(&source)
            .unwrap()
            .client_portal
            .unwrap()
            .presentations
            .claude,
        None
    );
}

#[test]
fn host_placement_diagnostics_follow_only_the_requested_enabled_client() {
    let mut source = configured();
    for (client, field, value, code) in [
        ("codex", "injectNativeMenu", json!(true), "codexNativeMenu"),
        (
            "claude",
            "injectNativeMenu",
            json!(true),
            "claudeNativeMenu",
        ),
        ("claude", "injectTrayMenu", json!(true), "claudeTray"),
        (
            "antigravity",
            "primaryPlacement",
            json!("status_bar_right"),
            "antigravityDesktopStatusBar",
        ),
    ] {
        // Keep another valid client so the per-client disabled branch can be projected.
        let other = if client == "codex" { "claude" } else { "codex" };
        for enabled in [false, true] {
            source["clientPortal"]["clients"] = json!({
                (other): {"enabled": true}, (client): {"enabled": enabled, (field): value}
            });
            let portal = project(&source).unwrap().client_portal.unwrap();
            let expected = if enabled { json!([code]) } else { json!([]) };
            assert_eq!(
                serde_json::to_value(portal.requested_host_placements).unwrap(),
                expected
            );
        }
    }
    source["clientPortal"]["clients"] = json!({
        "codex": {"enabled":true,"injectNativeMenu":false},
        "claude": {"enabled":true,"injectNativeMenu":false,"injectTrayMenu":false},
        "antigravity": {"enabled":true,"presentation":"ideStatusBar"}
    });
    let portal = project(&source).unwrap().client_portal.unwrap();
    assert!(portal.requested_host_placements.is_empty());
    assert_eq!(
        portal.presentations.antigravity,
        Some(super::flavor_schema::PortalPresentation::IdeStatusBar)
    );
    let mut old_wire = serde_json::to_value(portal).unwrap();
    old_wire
        .as_object_mut()
        .unwrap()
        .remove("requestedHostPlacements");
    let old: super::flavor_schema::ClientPortal = serde_json::from_value(old_wire).unwrap();
    assert!(old.requested_host_placements.is_empty());
}

#[test]
fn acceptance_fixture_reports_menu_tray_and_desktop_requests_separately_from_sidebar_and_ide() {
    let mut source: Value =
        serde_json::from_str(include_str!("../fixtures/portal-locked.json")).unwrap();
    let public = serde_json::to_value(project(&source).unwrap().client_portal.unwrap()).unwrap();
    assert_eq!(
        public["requestedHostPlacements"],
        json!([
            "codexNativeMenu",
            "claudeNativeMenu",
            "claudeTray",
            "antigravityDesktopStatusBar"
        ])
    );
    assert_eq!(
        public["presentations"],
        json!({
            "codex":"sidebar", "claude":"sidebar", "antigravity":"ideStatusBar"
        })
    );
    source["clientPortal"]["enabled"] = json!(false);
    assert!(project(&source).unwrap().client_portal.is_none());
    source["flavorId"] = json!(workbench::default_flavor_id());
    assert!(project(&source).unwrap().client_portal.is_none());
}

#[test]
fn account_probe_configuration_is_native_only_and_homepage_always_requires_key_evidence() {
    let mut source = configured();
    source["clientPortal"]["actions"][1]
        .as_object_mut()
        .unwrap()
        .remove("visibleWhen");
    source["clientPortal"]["liveBalance"]["refreshCooldownSec"] = json!(73);
    source["clientPortal"]["liveBalance"]["lowBalanceWarnCny"] = json!(4.25);
    let compile = |s: &Value| {
        flavor_config::compile(
            Some(&serde_json::to_vec(s).unwrap()),
            None,
            |_| unreachable!(),
        )
        .unwrap()
    };
    let compiled = compile(&source);
    assert!(
        compiled
            .public
            .client_portal
            .as_ref()
            .unwrap()
            .status_enabled
    );
    let public = serde_json::to_string(&compiled.public).unwrap();
    for private in ["Homepage", "/models", "/balance", "lowBalanceWarnCny"] {
        assert!(!public.contains(private));
    }
    let balance = compiled.account.balance.unwrap();
    assert_eq!(balance.endpoint.url, "https://portal.example/balance");
    assert_eq!(balance.endpoint.cooldown_secs, 73);
    assert_eq!(balance.low_cny, 4.25);
    assert_eq!(compiled.account.validation.unwrap().cooldown_secs, 60);
    assert_eq!(compiled.account.homepage.unwrap().label, "Homepage");
    source["clientPortal"]["liveBalance"]["enabled"] = json!(false);
    source["clientPortal"]["keyValidation"]["enabled"] = json!(false);
    let disabled = compile(&source);
    assert!(!disabled.public.client_portal.unwrap().status_enabled);
    assert!(disabled.account.balance.is_none() && disabled.account.validation.is_none());
}
