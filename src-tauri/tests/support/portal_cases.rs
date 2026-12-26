use super::*;
use cca_app_manager_lib::flavor::{ClientPortal, SupportLink};
use tauri::{Listener, Manager};

pub(super) fn locked_fixture() -> BuildFlavor {
    let mut flavor = BuildFlavor::embedded().clone();
    flavor.flavor_id = "test-distribution".into();
    flavor.allow_custom_endpoints = false;
    flavor.allowed_endpoint_hosts = vec!["gateway.fixture.test".into()];
    flavor.client_portal = Some(serde_json::from_value::<ClientPortal>(json!({
        "portalId":"account", "displayName":"Account", "defaultOptIn":true,
        "allowedPortalHosts":["account.example.org"], "clients":{"codex":true,"claude":false,"antigravity":true},
        "presentations":{"codex":"sidebar","claude":"sidebar"},
        "actions":[{"kind":"open_url","id":"balance","label":"Account","url":"https://account.example.org/account"},
                   {"kind":"manager_deep_link","id":"switch_official","label":"Official"}]
    })).unwrap());
    flavor.branding.support_links = vec![SupportLink {
        id: "help".into(),
        label: "Help".into(),
        url: "https://help.example.org/guide".into(),
    }];
    flavor
}

#[test]
fn codex_provider_label_comes_from_the_enabled_build_portal() {
    let f = Fixture::new();
    let mut flavor = locked_fixture();
    flavor.client_portal.as_mut().unwrap().clients.codex = false;
    assert!(flavor.endpoint_policy().codex_provider_name.is_none());
    flavor.client_portal.as_mut().unwrap().clients.codex = true;
    let (_app, view) = f.with_flavor(flavor);
    let provider = preview(&view, selection("gateway.fixture.test"));
    assert_eq!(confirm(&view, &provider).unwrap(), "Provider");
    let config = fs::read_to_string(f.home.join("config.toml")).unwrap();
    assert!(config.contains("[model_providers.cca_managed]"));
    assert!(config.contains("name = \"Account\""));
}

#[test]
fn portal_click_and_exported_link_require_new_explicit_consent_before_restoring_official() {
    let f = Fixture::new();
    let (app, view) = f.with_flavor(locked_fixture());
    let provider = preview(&view, selection("gateway.fixture.test"));
    assert_eq!(confirm(&view, &provider).unwrap(), "Provider");
    let auth = f.home.join("auth.json");
    let config = f.home.join("config.toml");
    let provider_auth = fs::read(&auth).unwrap();
    let provider_config = fs::read(&config).unwrap();
    let pending = || invoke(&view, "get_pending_connection_import", json!({})).unwrap();
    let show = |draft: &Value| {
        invoke(
            &view,
            "preview_connection_import",
            json!({"importId":draft["id"]}),
        )
        .unwrap()
    };
    let (tx, rx) = std::sync::mpsc::channel();
    view.listen("cca://connection-import", move |event| {
        tx.send(event.payload().to_string()).unwrap()
    });
    let result = invoke(&view, "activate_client_portal_action", json!({
        "client":"codex","actionId":"switch_official","confirm":true,"mode":"provider","url":"https://outside.invalid"
    })).unwrap();
    assert!(result.is_null());
    assert_eq!(rx.try_recv().unwrap(), "null");
    let draft = pending();
    assert_eq!(draft["kind"], "official");
    assert_eq!(draft["previewOnOpen"], true);
    assert!(invoke(
        &view,
        "confirm_connection_switch",
        json!({"client":"codex","confirmation":draft["id"]})
    )
    .is_err());
    let receipt = show(&draft);
    assert_eq!(fs::read(&auth).unwrap(), provider_auth);
    assert_eq!(fs::read(&config).unwrap(), provider_config);
    assert_eq!(
        invoke(
            &view,
            "discard_connection_import",
            json!({"importId":draft["id"]})
        )
        .unwrap(),
        true
    );
    assert!(confirm(&view, &receipt).is_err());
    let expected = format!(
        "{}://portal?flavor=test-distribution&portal=account&app=codex&action=switch_official",
        external_scheme()
    );
    let link = expected.as_str();
    #[cfg(cca_client_portal)]
    let exported =
        legacy_equivalent_of_exported_sidebar_link(&f, &view, "codex", "switch_official");
    #[cfg(cca_client_portal)]
    let link = {
        assert_eq!(exported, link);
        exported.as_str()
    };
    let receiver = app.state::<ConnectionIpcState>();
    for bad in [
        link.replace("test-distribution", "other"),
        link.replace("account", "retired"),
        link.replace("codex", "claude"),
        link.replace("codex", "antigravity"),
        link.replace("switch_official", "balance"),
        format!("{link}&confirm=true"),
    ] {
        assert!(receiver.receive_connection_link(&bad));
        assert_eq!(pending()["kind"], "rejected");
    }
    assert!(receiver.receive_connection_link(link));
    let from_sidebar = pending();
    assert_eq!(from_sidebar["previewOnOpen"], true);
    let current = show(&from_sidebar);
    assert_ne!(current["confirmation"], receipt["confirmation"]);
    // Late cleanup from the dismissed preview must leave its successor usable.
    assert_eq!(
        invoke(
            &view,
            "discard_connection_preview",
            json!({"confirmation":receipt["confirmation"]}),
        )
        .unwrap(),
        false
    );
    assert_eq!(pending(), from_sidebar);
    assert_eq!(fs::read(&config).unwrap(), provider_config);
    assert_eq!(confirm(&view, &current).unwrap(), "Official");
    assert!(confirm(&view, &current).is_err());
    assert_eq!(fs::read(&config).unwrap(), CONFIG.as_bytes());
    assert_eq!(fs::read(&auth).unwrap(), f.auth);
    assert!(f.opened.lock().unwrap().is_empty());
}

#[test]
fn claude_shortcut_selects_desktop_and_leaves_other_slots_untouched() {
    let f = Fixture::new();
    let mut flavor = locked_fixture();
    let clients = &mut flavor.client_portal.as_mut().unwrap().clients;
    clients.claude = true;
    clients.codex = false;
    let (app, view) = f.with_flavor(flavor);
    let pending = || invoke(&view, "get_pending_connection_import", json!({})).unwrap();
    let receiver = app.state::<ConnectionIpcState>();
    let expected = format!(
        "{}://portal?flavor=test-distribution&portal=account&app=claude&action=switch_official",
        external_scheme()
    );
    let link = expected.as_str();
    #[cfg(cca_client_portal)]
    let exported =
        legacy_equivalent_of_exported_sidebar_link(&f, &view, "claude", "switch_official");
    #[cfg(cca_client_portal)]
    let link = {
        assert_eq!(exported, link);
        exported.as_str()
    };
    assert!(receiver.receive_connection_link(link));
    let from_link = pending();
    assert_eq!(from_link["client"], "claude-desktop");
    assert_eq!(from_link["kind"], "official");
    assert!(from_link.get("previewOnOpen").is_none());
    invoke(
        &view,
        "activate_client_portal_action",
        json!({"actionId":"switch_official","client":"claude"}),
    )
    .unwrap();
    assert_eq!(pending()["client"], "claude-desktop");
    assert_ne!(pending()["id"], from_link["id"]);
    assert!(invoke(
        &view,
        "preview_connection_import",
        json!({"importId":from_link["id"]})
    )
    .is_err());
    assert!(invoke(
        &view,
        "confirm_connection_switch",
        json!({"client":"claude-desktop","confirmation":pending()["id"]})
    )
    .is_err());
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert!(f.memory.values.lock().unwrap().is_empty());
}

#[test]
fn portal_and_support_ids_resolve_only_in_their_own_compiled_catalogue() {
    let f = Fixture::new();
    let (_app, view) = f.with_flavor(locked_fixture());
    assert!(invoke(&view, "open_brand_support_link", json!({"id":"balance"})).is_err());
    for (client, id) in [
        ("claude", "balance"),
        ("codex", "help"),
        ("codex", "https://outside.invalid"),
        ("antigravity", "switch_official"),
    ] {
        assert!(invoke(
            &view,
            "activate_client_portal_action",
            json!({"client":client,"actionId":id})
        )
        .is_err());
    }
    assert!(f.opened.lock().unwrap().is_empty());
    invoke(
        &view,
        "activate_client_portal_action",
        json!({"client":"codex","actionId":"balance","url":"https://outside.invalid"}),
    )
    .unwrap();
    invoke(
        &view,
        "open_brand_support_link",
        json!({"id":"help","url":"https://outside.invalid"}),
    )
    .unwrap();
    assert_eq!(
        *f.opened.lock().unwrap(),
        [
            "https://account.example.org/account",
            "https://help.example.org/guide"
        ]
    );
    assert!(invoke(&view, "get_pending_connection_import", json!({}))
        .unwrap()
        .is_null());
}

#[test]
fn embedded_portal_exports_only_enabled_clients_to_the_native_download_folder() {
    let f = Fixture::new();
    let flavor = BuildFlavor::embedded();
    let (_app, view) = f.with_flavor(flavor.clone());
    let public = invoke(&view, "get_build_flavor", json!({})).unwrap();
    let downloads = f.root.join("downloads");
    assert!(!downloads.exists());
    assert_eq!(public, serde_json::to_value(flavor).unwrap());
    for client in ["codex", "claude", "antigravity"] {
        // A caller-supplied filename, path or portal object has no effect.
        let result = invoke(
            &view,
            "export_client_portal_package",
            json!({
                "client":client,"path":f.root.join("injected"),"filename":"other.txt","clientPortal":{"enabled":true}
            }),
        );
        let has_action = public["clientPortal"]["actions"]
            .as_array()
            .is_some_and(|actions| {
                actions
                    .iter()
                    .any(|a| a["kind"] == "open_url" || client != "antigravity")
            });
        let has_app_account_panel =
            client == "antigravity" && public["clientPortal"]["antigravityAppMcpUrl"].is_string();
        if public["clientPortal"]["clients"][client] == true
            && (has_action || has_app_account_panel)
        {
            let filename = result.unwrap().as_str().unwrap().to_owned();
            assert!(filename.ends_with(if client == "claude" { ".mcpb" } else { ".zip" }));
            assert!(fs::read(downloads.join(filename))
                .unwrap()
                .starts_with(b"PK"));
        } else {
            assert!(result.is_err());
        }
    }
    for client in ["codex", "claude", "antigravity"] {
        for mode in ["sidebar", "ideStatusBar", "macServicesMenu"] {
            let result = invoke(
                &view,
                "export_client_portal_package",
                json!({
                    "client": client, "presentation": mode, "enabled": true, "confirm": true
                }),
            );
            let native_menu = mode == "macServicesMenu"
                && client != "antigravity"
                && public["clientPortal"]["requestedHostPlacements"]
                    .as_array()
                    .is_some_and(|items| items.contains(&json!(format!("{client}NativeMenu"))));
            let expected =
                native_menu
                    || public["clientPortal"]["presentations"][client] == mode
                        && (client != "antigravity"
                            || public["clientPortal"]["actions"].as_array().is_some_and(
                                |actions| actions.iter().any(|action| action["kind"] == "open_url"),
                            ));
            assert_eq!(result.is_ok(), expected, "{client} {mode}");
            if let Ok(file) = result {
                let name = file.as_str().unwrap();
                assert!(name.ends_with(if mode == "ideStatusBar" {
                    ".vsix"
                } else {
                    ".zip"
                }));
                assert!(fs::read(downloads.join(name)).unwrap().starts_with(b"PK"));
            }
        }
    }
    assert!(invoke(&view, "get_pending_connection_import", json!({}))
        .unwrap()
        .is_null());
    if flavor.client_portal.is_none() {
        assert!(!downloads.exists());
        assert!(invoke(
            &view,
            "activate_client_portal_action",
            json!({"client":"codex","actionId":"switch_official"})
        )
        .is_err());
        assert!(invoke(&view, "get_pending_connection_import", json!({}))
            .unwrap()
            .is_null());
    }
    assert!(!f.root.join("injected").exists());
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert!(f.memory.values.lock().unwrap().is_empty());
}

#[cfg(all(target_os = "macos", cca_client_portal))]
#[test]
fn mac_app_plugin_with_only_public_links_can_be_installed_without_a_connector() {
    let f = Fixture::new();
    let flavor = locked_fixture();
    let (_app, view) = f.with_flavor(flavor);
    let plugins = f.home.join(".gemini/config/plugins");
    let file = invoke(
        &view,
        "export_client_portal_package",
        json!({"client":"antigravity"}),
    )
    .unwrap();
    assert!(!plugins.exists());
    let zip = fs::read(f.root.join("downloads").join(file.as_str().unwrap())).unwrap();
    let exported = f.root.join("unpacked-static");
    installer::extract_zip_bytes_safely(&zip, &exported, installer::ExtractLimits::default())
        .unwrap();
    let install = || invoke(&view, "install_antigravity_app_plugin", json!({})).unwrap();
    assert_eq!(install(), "installed");
    let mut entries = fs::read_dir(&plugins).unwrap();
    let path = entries.next().unwrap().unwrap().path();
    assert!(entries.next().is_none());
    assert!(!path.join("mcp_config.json").exists());
    for item in ["plugin.json", "README.md", "skills/cca-portal/SKILL.md"] {
        assert_eq!(
            fs::read(path.join(item)).unwrap(),
            fs::read(exported.join(item)).unwrap()
        );
    }
    assert_eq!(install(), "already-exists");
    assert!(f.memory.values.lock().unwrap().is_empty());
    assert!(f.opened.lock().unwrap().is_empty());
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
}

#[test]
fn antigravity_plugin_install_is_opt_in_and_publishes_the_same_artifact_as_export() {
    verify_antigravity_plugin_install(false);
}

#[test]
fn antigravity_account_panel_only_installs_without_enabling_switches() {
    verify_antigravity_plugin_install(true);
}

fn verify_antigravity_plugin_install(account_panel_only: bool) {
    let f = Fixture::new();
    let mut flavor = locked_fixture();
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.antigravity_app_mcp_url = Some("https://account.example.org/mcp".into());
    if account_panel_only {
        portal.clients.codex = false;
        portal.clients.claude = false;
        portal.actions.clear();
        portal.antigravity_app_oauth = Some(cca_app_manager_lib::flavor::AntigravityAppOAuth {
            client_id: "fixture-registered-connector".into(),
        });
    }
    let (_app, view) = f.with_flavor(flavor.clone());
    let request = json!({
        "path":f.root.join("injected"), "url":"https://outside.invalid/mcp",
        "oauth":{"clientId":"injected-registration"}
    });
    let plugins = f.home.join(".gemini/config/plugins");
    assert!(!plugins.exists());
    let result = invoke(&view, "install_antigravity_app_plugin", request);
    if cfg!(all(
        any(windows, target_os = "linux", target_os = "macos"),
        cca_client_portal
    )) {
        assert_eq!(result.unwrap(), "installed");
        let mut entries = fs::read_dir(&plugins).unwrap();
        let installed = entries.next().unwrap().unwrap().path();
        assert!(entries.next().is_none());
        let name = invoke(
            &view,
            "export_client_portal_package",
            json!({"client":"antigravity"}),
        )
        .unwrap();
        let zip = fs::read(f.root.join("downloads").join(name.as_str().unwrap())).unwrap();
        let exported = f.root.join("unpacked-export");
        installer::extract_zip_bytes_safely(&zip, &exported, installer::ExtractLimits::default())
            .unwrap();
        let mut package_paths = vec![
            "plugin.json",
            "mcp_config.json",
            "README.md",
            "CONNECTOR.md",
        ];
        if !account_panel_only {
            package_paths.push("skills/cca-portal/SKILL.md");
        }
        for name in package_paths {
            assert_eq!(
                fs::read(installed.join(name)).unwrap(),
                fs::read(exported.join(name)).unwrap(),
                "{name}"
            );
        }
        let config: Value =
            serde_json::from_slice(&fs::read(installed.join("mcp_config.json")).unwrap()).unwrap();
        let account = &config["mcpServers"]["account"];
        assert_eq!(account["serverUrl"], "https://account.example.org/mcp");
        if account_panel_only {
            assert_eq!(
                account["oauth"],
                json!({"clientId":"fixture-registered-connector"})
            );
        } else {
            assert!(account.get("oauth").is_none());
        }
        assert_eq!(installed.join("skills").exists(), !account_panel_only);
        let manifest = installed.join("plugin.json");
        fs::write(&manifest, b"fixture user changes").unwrap();
        assert_eq!(
            invoke(&view, "install_antigravity_app_plugin", json!({})).unwrap(),
            "already-exists"
        );
        assert_eq!(fs::read(manifest).unwrap(), b"fixture user changes");
    } else {
        assert!(result.is_err());
        assert!(!plugins.exists());
    }
    assert!(!f.root.join("injected").exists());
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert!(f.memory.values.lock().unwrap().is_empty());
    if account_panel_only {
        for action in ["switch_official", "switch_saved_provider"] {
            assert!(invoke(
                &view,
                "activate_client_portal_action",
                json!({"client":"antigravity","actionId":action}),
            )
            .is_err());
        }
        assert!(invoke(&view, "get_pending_connection_import", json!({}))
            .unwrap()
            .is_null());
    }

    let disabled = Fixture::new();
    flavor.client_portal.as_mut().unwrap().clients.antigravity = false;
    let (_app, disabled_view) = disabled.with_flavor(flavor);
    assert!(invoke(
        &disabled_view,
        "install_antigravity_app_plugin",
        json!({"enabled":true})
    )
    .is_err());
    assert!(!disabled.home.join(".gemini").exists());
}

#[cfg(cca_client_portal)]
fn legacy_equivalent_of_exported_sidebar_link(
    f: &Fixture,
    view: &tauri::WebviewWindow<MockRuntime>,
    client: &str,
    action: &str,
) -> String {
    use installer::{extract_zip_bytes_safely, ExtractLimits};
    let name = invoke(
        view,
        "export_client_portal_package",
        json!({"client": client, "presentation": "sidebar"}),
    )
    .unwrap();
    let bytes = fs::read(f.root.join("downloads").join(name.as_str().unwrap())).unwrap();
    let dir = tempfile::tempdir().unwrap();
    extract_zip_bytes_safely(&bytes, dir.path(), ExtractLimits::default()).unwrap();
    let view_path = if client == "codex" {
        let market: Value = serde_json::from_slice(
            &fs::read(dir.path().join(".agents/plugins/marketplace.json")).unwrap(),
        )
        .unwrap();
        dir.path()
            .join("plugins")
            .join(market["name"].as_str().unwrap())
            .join("server/view.html")
    } else {
        dir.path().join("view.html")
    };
    let html = fs::read_to_string(&view_path).unwrap();
    let action_suffix = format!("&action={action}");
    let scheme = external_scheme();
    let component = format!("{scheme}-portal:");
    let prefix = if cfg!(target_os = "macos") {
        format!("{scheme}://portal?")
    } else {
        format!("{component}//portal?")
    };
    let find_link = |attribute| {
        html.split(attribute)
            .skip(1)
            .filter_map(|rest| {
                rest.split_once('"')
                    .map(|(link, _)| link.replace("&amp;", "&"))
            })
            .find(|link| link.starts_with(&prefix) && link.ends_with(&action_suffix))
    };
    let exported = if client == "codex" {
        let (button, route_field) = match action {
            "account_status" => ("account-open", "accountStatusUrl"),
            "switch_official" => ("official-preview", "officialPreviewUrl"),
            "switch_saved_provider" => ("saved-provider-preview", "savedProviderPreviewUrl"),
            _ => panic!("Unexpected local sidebar action {action}"),
        };
        assert!(html.contains(&format!("id=\"{button}\"")));
        assert!(find_link("data-url=\"").is_none());
        let catalog: Value =
            serde_json::from_slice(&fs::read(view_path.with_file_name("catalog.json")).unwrap())
                .unwrap();
        let fixed_route = catalog[route_field].as_str().unwrap();
        if action == "account_status" {
            assert_eq!(find_link("data-manager=\"").as_deref(), Some(fixed_route));
        }
        fixed_route.to_owned()
    } else {
        find_link("data-url=\"").expect("exported sidebar action")
    };
    if cfg!(target_os = "macos") {
        assert!(exported.starts_with(&prefix));
        return exported;
    }
    let flavor =
        serde_json::from_value(invoke(view, "get_build_flavor", json!({})).unwrap()).unwrap();
    assert!(cca_app_manager_lib::local_portal::LocalPortal::from_uri(&exported, &flavor).is_some());
    // These tests exercise the full manager's historical Tab 3 contract. Its
    // links bind the same action but are delivered to the original scheme.
    format!("{scheme}:{}", exported.strip_prefix(&component).unwrap())
}

#[cfg(cca_client_portal)]
fn saved_provider_fixture() -> BuildFlavor {
    let mut flavor = locked_fixture();
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.clients.claude = true;
    portal
        .actions
        .push(cca_app_manager_lib::flavor::PortalAction::ManagerDeepLink {
            id: "switch_saved_provider".into(),
            label: "Restore saved provider".into(),
        });
    flavor
}

#[cfg(cca_client_portal)]
#[test]
fn exported_saved_provider_shortcut_restores_codex_only_after_confirming_the_current_preview() {
    use super::connection_import_cases::{import_preview, receive};
    let f = Fixture::new();
    let (app, view) = f.with_flavor(saved_provider_fixture());
    let link =
        legacy_equivalent_of_exported_sidebar_link(&f, &view, "codex", "switch_saved_provider");
    let link = link.replacen('?', "/?", 1); // Windows protocol dispatch may add a root slash.
    let history = f.home.join("sessions/rollout-portal.jsonl");
    fs::create_dir(history.parent().unwrap()).unwrap();
    let original = concat!(
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"portal\",\"model_provider\":\"openai\"}}\r\n",
        "{\"type\":\"response_item\",\"payload\":\"preserve this chat\"}\r\n",
    );
    fs::write(&history, original).unwrap();
    let files = || {
        [
            fs::read(f.home.join("config.toml")).unwrap(),
            fs::read(f.home.join("auth.json")).unwrap(),
            fs::read(&history).unwrap(),
        ]
    };
    let official_files = files();
    let missing = receive(&app, &view, &link);
    assert!(import_preview(&view, &missing, None).is_err());
    assert_eq!(files(), official_files);
    assert!(f.memory.values.lock().unwrap().is_empty());

    let initial = preview(&view, selection("gateway.fixture.test"));
    assert_eq!(confirm(&view, &initial).unwrap(), "Provider");
    let provider_files = files();
    assert_eq!(
        provider_files[2],
        original.replace("openai", "cca_managed").as_bytes()
    );
    let already_active = receive(&app, &view, &link);
    assert!(import_preview(&view, &already_active, None).is_err());
    assert_eq!(files(), provider_files);
    let official = preview(&view, json!({"kind":"official"}));
    assert_eq!(confirm(&view, &official).unwrap(), "Official");
    assert_eq!(files(), official_files);
    let stored = f.memory.values.lock().unwrap().clone();

    invoke(
        &view,
        "activate_client_portal_action",
        json!({
            "client":"codex", "actionId":"switch_saved_provider"
        }),
    )
    .unwrap();
    let draft = invoke(&view, "get_pending_connection_import", json!({})).unwrap();
    assert_eq!(draft["kind"], "savedProvider");
    assert_eq!(draft["previewOnOpen"], true);
    let cancelled = import_preview(&view, &draft, None).unwrap();
    assert_eq!(
        invoke(
            &view,
            "discard_connection_import",
            json!({"importId": draft["id"]})
        )
        .unwrap(),
        true
    );
    assert!(confirm(&view, &cancelled).is_err());
    let superseded = receive(&app, &view, &link);
    let stale = import_preview(&view, &superseded, None).unwrap();
    let current = receive(&app, &view, &link);
    assert!(confirm(&view, &stale).is_err());
    assert!(invoke(
        &view,
        "confirm_connection_switch",
        json!({
            "client":"codex", "confirmation":current["id"]
        })
    )
    .is_err());
    let receipt = import_preview(&view, &current, None).unwrap();
    assert_eq!(receipt["from"], "Official");
    assert_eq!(receipt["to"], "Provider");
    assert_eq!(receipt["providerHost"], "gateway.fixture.test");
    assert_eq!(files(), official_files);
    assert_eq!(*f.memory.values.lock().unwrap(), stored);
    assert_eq!(confirm(&view, &receipt).unwrap(), "Provider");
    assert!(confirm(&view, &receipt).is_err());
    assert_eq!(files(), provider_files);
    clean_logs(&view);
}

#[cfg(cca_client_portal)]
#[test]
fn exported_saved_provider_links_are_client_bound_opt_in_and_recheck_the_receiving_policy() {
    use super::connection_import_cases::{import_preview, receive};
    let f = Fixture::new();
    let mut flavor = saved_provider_fixture();
    let (app, view) = f.with_flavor(flavor.clone());
    let codex =
        legacy_equivalent_of_exported_sidebar_link(&f, &view, "codex", "switch_saved_provider");
    let claude =
        legacy_equivalent_of_exported_sidebar_link(&f, &view, "claude", "switch_saved_provider");
    let draft = receive(&app, &view, &claude);
    assert_eq!(draft["client"], "claude-desktop");
    assert_eq!(draft["kind"], "savedProvider");
    assert_eq!(draft["previewOnOpen"], true);
    for invalid in [
        codex.replace("app=codex", "app=antigravity"),
        codex.replace("portal=account", "portal=other"),
        codex.replace("test-distribution", "other-distribution"),
        format!("{claude}&confirm=true"),
    ] {
        assert_eq!(receive(&app, &view, &invalid)["kind"], "rejected");
    }
    let provider = preview(&view, selection("gateway.fixture.test"));
    assert_eq!(confirm(&view, &provider).unwrap(), "Provider");
    let official = preview(&view, json!({"kind":"official"}));
    assert_eq!(confirm(&view, &official).unwrap(), "Official");
    let stored = f.memory.values.lock().unwrap().clone();
    drop(view);
    drop(app);

    // Same distribution and portal IDs, but the saved endpoint is no longer authorized.
    flavor.presets.clear();
    flavor.allowed_endpoint_hosts = vec!["new-gateway.fixture.test".into()];
    let (app, view) = f.with_flavor(flavor);
    let denied = receive(&app, &view, &codex);
    assert_eq!(denied["kind"], "savedProvider");
    assert!(import_preview(&view, &denied, None).is_err());
    let (old_app, old_view) = f.with_flavor(locked_fixture());
    assert_eq!(receive(&old_app, &old_view, &codex)["kind"], "rejected");
    assert!(invoke(
        &old_view,
        "activate_client_portal_action",
        json!({
            "client":"codex", "actionId":"switch_saved_provider"
        })
    )
    .is_err());
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(*f.memory.values.lock().unwrap(), stored);
    assert!(f.opened.lock().unwrap().is_empty());
}

#[cfg(cca_client_portal)]
#[test]
fn portal_saved_provider_requires_a_displayable_host_before_issuing_a_receipt() {
    use super::connection_import_cases::{import_preview, receive};
    let f = Fixture::new();
    let (app, view) = f.with_flavor(saved_provider_fixture());
    let mut route = selection("gateway.fixture.test");
    // A previously saved credential can overlap an otherwise permitted host label.
    route["apiKey"] = json!("GATEWAY.FIXTURE");
    let initial = preview(&view, route);
    assert!(initial["providerHost"].is_null());
    assert_eq!(confirm(&view, &initial).unwrap(), "Provider");
    let official = preview(&view, json!({"kind":"official"}));
    assert_eq!(confirm(&view, &official).unwrap(), "Official");
    let stored = f.memory.values.lock().unwrap().clone();

    let link =
        legacy_equivalent_of_exported_sidebar_link(&f, &view, "codex", "switch_saved_provider");
    let draft = receive(&app, &view, &link);
    let error = import_preview(&view, &draft, None).unwrap_err();
    assert_eq!(error["code"], "precondition_failed");
    assert!(!error.to_string().to_lowercase().contains("gateway.fixture"));
    assert!(error.get("confirmation").is_none());
    assert!(invoke(
        &view,
        "confirm_connection_switch",
        json!({
            "client":"codex", "confirmation":draft["id"]
        })
    )
    .is_err());
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(*f.memory.values.lock().unwrap(), stored);

    let local = preview(&view, json!({"kind":"savedProvider"}));
    assert!(local["providerHost"].is_null());
    let generic = receive(&app, &view, "cca://switch-mode?app=codex&mode=provider");
    assert!(generic.get("previewOnOpen").is_none());
    let generic_preview = import_preview(&view, &generic, None).unwrap();
    assert!(generic_preview["providerHost"].is_null());
    assert_eq!(confirm(&view, &generic_preview).unwrap(), "Provider");
}

#[cfg(cca_client_portal)]
#[test]
fn mac_services_export_requires_build_opt_in_and_queues_only_an_official_draft() {
    use cca_app_manager_lib::flavor::{PortalHostPlacement, PortalPresentations};
    use installer::{extract_zip_bytes_safely, ExtractLimits};
    let f = Fixture::new();
    let mut flavor = locked_fixture();
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.presentations = PortalPresentations::default();
    portal.clients.claude = true;
    let (_unrequested, before) = f.with_flavor(flavor.clone());
    let export = |view: &tauri::WebviewWindow<MockRuntime>, client: &str| {
        invoke(
            view,
            "export_client_portal_package",
            json!({"client": client, "presentation": "macServicesMenu", "injectNativeMenu":true}),
        )
    };
    assert!(export(&before, "codex").is_err());
    assert!(!f.root.join("downloads").exists());
    flavor
        .client_portal
        .as_mut()
        .unwrap()
        .requested_host_placements = vec![
        PortalHostPlacement::CodexNativeMenu,
        PortalHostPlacement::ClaudeNativeMenu,
    ];
    let (app, view) = f.with_flavor(flavor);
    let provider = preview(&view, selection("gateway.fixture.test"));
    assert_eq!(confirm(&view, &provider).unwrap(), "Provider");
    let files = || {
        (
            fs::read(f.home.join("auth.json")).unwrap(),
            fs::read(f.home.join("config.toml")).unwrap(),
        )
    };
    let active = files();
    let receiver = app.state::<ConnectionIpcState>();
    let pending = || invoke(&view, "get_pending_connection_import", json!({})).unwrap();
    for (client, wire) in [("claude", "claude-desktop"), ("codex", "codex")] {
        let name = export(&view, client).unwrap();
        assert!(pending().is_null());
        let dir = tempfile::tempdir().unwrap();
        let bytes = fs::read(f.root.join("downloads").join(name.as_str().unwrap())).unwrap();
        extract_zip_bytes_safely(&bytes, dir.path(), ExtractLimits::default()).unwrap();
        let workflow = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| p.extension().is_some_and(|ext| ext == "workflow"))
            .unwrap();
        let document = fs::read_to_string(workflow.join("Contents/document.wflow")).unwrap();
        let plist = roxmltree::Document::parse(&document).unwrap();
        let params = plist
            .descendants()
            .find(|node| node.has_tag_name("key") && node.text() == Some("ActionParameters"))
            .unwrap()
            .next_sibling_element()
            .unwrap();
        let script = params
            .children()
            .find(|node| node.has_tag_name("key") && node.text() == Some("source"))
            .unwrap()
            .next_sibling_element()
            .unwrap()
            .text()
            .unwrap();
        let link = script
            .split_once("open location \"")
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0;
        assert!(receiver.receive_connection_link(link));
        let draft = pending();
        assert_eq!(draft["kind"], "official");
        assert_eq!(draft["client"], wire);
        assert!(invoke(
            &view,
            "confirm_connection_switch",
            json!({"client":wire,"confirmation":draft["id"]})
        )
        .is_err());
        assert_eq!(files(), active);
        if client == "claude" {
            invoke(
                &view,
                "discard_connection_import",
                json!({"importId":draft["id"]}),
            )
            .unwrap();
        } else {
            let receipt = invoke(
                &view,
                "preview_connection_import",
                json!({"importId":draft["id"]}),
            )
            .unwrap();
            assert_eq!(files(), active);
            assert_eq!(confirm(&view, &receipt).unwrap(), "Official");
            assert!(confirm(&view, &receipt).is_err());
        }
    }
    assert_eq!(files(), (f.auth.clone(), CONFIG.as_bytes().to_vec()));
    assert!(f.opened.lock().unwrap().is_empty());
}

#[cfg(cca_client_portal)]
#[test]
fn exported_account_links_open_only_the_enabled_clients_read_only_view() {
    let fixture = Fixture::new();
    let mut flavor = locked_fixture();
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.clients.claude = true;
    portal.status_enabled = true;
    let (app, view) = fixture.with_flavor(flavor.clone());
    let receiver = app.state::<ConnectionIpcState>();
    let pending = || invoke(&view, "get_pending_connection_import", json!({})).unwrap();
    for (client, wire) in [("codex", "codex"), ("claude", "claude-desktop")] {
        let link =
            legacy_equivalent_of_exported_sidebar_link(&fixture, &view, client, "account_status");
        assert!(receiver.receive_connection_link(&link));
        let request = pending();
        assert_eq!(request["kind"], "portalStatus");
        assert_eq!(request["client"], wire);
        assert!(invoke(
            &view,
            "preview_connection_import",
            json!({"importId":request["id"]})
        )
        .is_err());
        assert!(invoke(
            &view,
            "confirm_connection_switch",
            json!({"client":wire,"confirmation":request["id"]})
        )
        .is_err());
        for forged in [
            format!("{link}&confirm=true"),
            link.replace("test-distribution", "old"),
            link.replace("app=", "target="),
        ] {
            assert!(receiver.receive_connection_link(&forged));
            assert_eq!(pending()["kind"], "rejected");
        }
        flavor.client_portal.as_mut().unwrap().status_enabled = false;
        let (disabled, _) = fixture.with_flavor(flavor.clone());
        assert!(disabled
            .state::<ConnectionIpcState>()
            .receive_connection_link(&link));
        flavor.client_portal.as_mut().unwrap().status_enabled = true;
        let disabled_view = disabled.get_webview_window("main").unwrap();
        assert_eq!(
            invoke(&disabled_view, "get_pending_connection_import", json!({})).unwrap()["kind"],
            "rejected"
        );
    }
    assert!(fixture.memory.values.lock().unwrap().is_empty());
    assert_eq!(
        fs::read(fixture.home.join("auth.json")).unwrap(),
        fixture.auth
    );
    assert!(fixture.opened.lock().unwrap().is_empty());
}
