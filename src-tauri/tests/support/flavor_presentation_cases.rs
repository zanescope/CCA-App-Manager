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
fn community_is_neutral_and_disabled_portals_produce_no_public_descriptor() {
    let default = compile(None).unwrap();
    assert_eq!(default.branding.app_name, "CCA-App-Manager");
    assert!(default.branding.support_links.is_empty() && default.branding.logo_data_url.is_none());
    assert!(default.client_portal.is_none());
    let mut source = configured();
    source["flavorId"] = json!("community");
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
    let image = result.branding.logo_data_url.unwrap();
    assert_eq!(
        result.client_portal.unwrap().badge_icon_data_url.as_deref(),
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
            f.branding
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
    let portal = flavor.client_portal.unwrap();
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
fn antigravity_alone_requires_a_visible_public_url_until_it_has_connection_slots() {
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
