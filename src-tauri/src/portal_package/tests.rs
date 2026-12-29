use super::*;
use crate::desktop_scheme;
use crate::flavor::Branding;
use installer::{extract_zip_bytes_safely, ExtractLimits};
use std::{fs, path::Path, process::Command};
use tempfile::{tempdir, TempDir};

pub(super) fn flavor() -> BuildFlavor {
    serde_json::from_value(json!({
        "schemaVersion": 1, "flavorId": "North_1", "allowCustomEndpoints": false,
        "alwaysAllowOfficialSubscription": true, "branding": Branding::default(),
        "presets": [{"id": "private-endpoint","name":"unused-preset","baseUrl":"https://private.invalid","model":"private-model"}],
        "clientPortal": {"portalId":"my-portal","displayName":"服务入口","defaultOptIn":false,
            "allowedPortalHosts":["service.example"],"clients":{"codex":true,"claude":true,"antigravity":true},
            "actions":[
                {"kind":"open_url", "id":"usage","label":"对账 [明细]", "url":"https://service.example/reports/(current)"},
                {"kind":"manager_deep_link", "id":"switch_official","label":"切回官方"}
            ]}
    })).unwrap()
}

#[test]
fn plugin_logo_uses_only_the_allowed_brand_website() {
    use crate::portal::plugin_web_actions;

    for client in [
        PortalClient::Codex,
        PortalClient::Claude,
        PortalClient::Antigravity,
    ] {
        let mut config = flavor();
        let website = |flavor: &BuildFlavor| {
            plugin_web_actions(flavor, client)
                .find(|(id, _, _)| *id == "website")
                .map(|(_, _, url)| url.to_owned())
        };
        // The ordinary reports link must never become the logo destination.
        assert_eq!(website(&config), None);
        config
            .branding
            .support_links
            .push(crate::flavor::SupportLink {
                id: "website".into(),
                label: "官网".into(),
                url: "https://service.example/".into(),
            });
        assert_eq!(
            website(&config).as_deref(),
            Some("https://service.example/")
        );
        for invalid in ["https://elsewhere.example/", "http://service.example/"] {
            config.branding.support_links[0].url = invalid.into();
            assert_eq!(website(&config), None);
        }
    }
}

pub(super) fn flavor_with_saved_provider() -> BuildFlavor {
    let mut fixture = flavor();
    fixture
        .client_portal
        .as_mut()
        .unwrap()
        .actions
        .push(PortalAction::ManagerDeepLink {
            id: "switch_saved_provider".into(),
            label: "切至已保存的 API 线路".into(),
        });
    fixture
}

fn unpack(flavor: &BuildFlavor, client: PortalClient, suffix: &str) -> TempDir {
    let package = export(flavor, client).unwrap();
    assert!(package.filename.starts_with("cca-portal-"));
    assert!(package.filename.ends_with(suffix));
    assert_eq!(package.bytes, export(flavor, client).unwrap().bytes);
    let directory = tempdir().unwrap();
    extract_zip_bytes_safely(&package.bytes, directory.path(), ExtractLimits::default()).unwrap();
    assert_public_files(directory.path());
    directory
}

pub(super) fn assert_public_files(directory: &Path) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_public_files(&path);
        } else {
            let bytes = fs::read(path).unwrap();
            let contents = String::from_utf8_lossy(&bytes);
            assert!(!contents.contains("private-") && !contents.contains("private.invalid"));
        }
    }
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn exported_scheme() -> String {
    let desktop = desktop_scheme::external_scheme();
    if cfg!(target_os = "macos") {
        desktop.to_owned()
    } else {
        format!("{desktop}-portal")
    }
}

fn assert_no_manager_link(text: &str) {
    let desktop = desktop_scheme::external_scheme();
    for scheme in ["cca", desktop] {
        assert!(!text.contains(&format!("{scheme}://")));
        assert!(!text.contains(&format!("{scheme}-portal://")));
    }
}

#[test]
fn codex_marketplace_resolves_optional_local_plugin_and_explicit_only_skill() {
    let dir = unpack(&flavor(), PortalClient::Codex, "codex.zip");
    let market = read_json(&dir.path().join(".agents/plugins/marketplace.json"));
    let entry = &market["plugins"][0];
    assert_eq!(entry["source"]["source"], "local");
    assert_eq!(entry["policy"]["installation"], "AVAILABLE");
    let root = dir.path().join(entry["source"]["path"].as_str().unwrap());
    let manifest = read_json(&root.join(".codex-plugin/plugin.json"));
    assert_eq!(manifest["name"], entry["name"]);
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    let skill = root
        .join(manifest["skills"].as_str().unwrap())
        .join("cca-portal");
    assert_eq!(
        fs::read_to_string(skill.join("agents/openai.yaml")).unwrap(),
        "policy:\n  allow_implicit_invocation: false\n"
    );
    let text = fs::read_to_string(skill.join("SKILL.md")).unwrap();
    assert!(!text.contains("switch_saved_provider"));
    assert!(text.contains("[对账 \\[明细\\]](<https://service.example/reports/(current)>)"));
    assert!(text.contains(&format!(
        "{}://portal?flavor=North_1&portal=my-portal&app=codex&action=switch_official",
        exported_scheme()
    )));
    assert!(!text.contains("private-"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
}

#[test]
fn antigravity_app_account_link_is_read_only_and_never_enters_an_ide_extension() {
    let mut config = flavor_with_saved_provider();
    let portal = config.client_portal.as_mut().unwrap();
    portal.clients.codex = false;
    portal.clients.claude = false;
    portal.status_enabled = true;
    let direct_ide = super::statusbar::export_statusbar(&config).unwrap();
    let package = unpack(&config, PortalClient::Antigravity, "antigravity.zip");
    let link = format!(
        "{}://portal?flavor=North_1&portal=my-portal&app=antigravity&action=account_status",
        exported_scheme()
    );
    for file in ["README.md", "skills/cca-portal/SKILL.md"] {
        let text = fs::read_to_string(package.path().join(file)).unwrap();
        assert!(text.contains(&link));
        assert!(text.contains("Antigravity App"));
        assert!(!text.contains("switch_official") && !text.contains("switch_saved_provider"));
    }
    config
        .client_portal
        .as_mut()
        .unwrap()
        .presentations
        .antigravity = Some(crate::flavor::PortalPresentation::IdeStatusBar);
    let package = unpack(&config, PortalClient::Antigravity, "antigravity.zip");
    assert_no_manager_link(&fs::read_to_string(package.path().join("README.md")).unwrap());
    let vsix = super::statusbar::export_statusbar(&config).unwrap();
    assert_eq!(vsix.bytes, direct_ide.bytes);
    let dir = tempdir().unwrap();
    extract_zip_bytes_safely(&vsix.bytes, dir.path(), ExtractLimits::default()).unwrap();
    let contents = fs::read_to_string(dir.path().join("extension/portal.json")).unwrap();
    assert_no_manager_link(&contents);
    assert!(contents.contains("https://service.example/"));
}

#[test]
fn antigravity_plugin_exposes_desktop_starter_and_readme_without_connection_switch() {
    let dir = unpack(&flavor(), PortalClient::Antigravity, "antigravity.zip");
    let manifest = read_json(&dir.path().join("plugin.json"));
    assert!(manifest["name"]
        .as_str()
        .unwrap()
        .starts_with("cca-portal-"));
    assert_eq!(manifest["suggestedPrompts"], json!([PROMPT]));
    let skill = fs::read_to_string(dir.path().join("skills/cca-portal/SKILL.md")).unwrap();
    assert!(skill.starts_with("---\nname: cca-portal\n"));
    assert!(!dir.path().join("CONNECTOR.md").exists());
    for text in [
        skill,
        fs::read_to_string(dir.path().join("README.md")).unwrap(),
    ] {
        assert!(text.contains("https://service.example/reports/(current)"));
        assert_no_manager_link(&text);
        assert!(!text.contains("private-"));
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn antigravity_app_account_panel_exports_only_the_approved_remote_server() {
    let mut flavor = flavor();
    let url = "https://service.example/mcp";
    flavor
        .client_portal
        .as_mut()
        .unwrap()
        .antigravity_app_mcp_url = Some(url.into());
    let dir = unpack(&flavor, PortalClient::Antigravity, "antigravity.zip");
    let config = read_json(&dir.path().join("mcp_config.json"));
    assert_eq!(
        config,
        json!({"mcpServers":{"account":{
            "serverUrl":url, "enabledTools":["account_status"], "timeoutSeconds":15
        }}})
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
    let readme = fs::read_to_string(dir.path().join("README.md")).unwrap();
    assert!(readme.contains("~/.gemini/config/plugins/"));
    assert!(readme.contains("账户面板"));
    assert!(readme.contains("Accounts（账户）"));
    assert!(readme.contains("Go to Accounts"));
    assert!(readme.contains("服务商启用右侧面板后"));
    assert!(readme.contains("右上角「⋯ → 插件」"));
    assert!(readme.contains("移除（Remove）"));
    assert_no_manager_link(&readme);
    let connector = fs::read_to_string(dir.path().join("CONNECTOR.md")).unwrap();
    assert!(connector.contains("\"type\": \"global\""));
    assert!(connector.contains("\"type\": \"aux_pane\""));
    assert!(connector.contains("使在途请求失效"));
    assert!(connector.contains("Antigravity CLI"));
    assert!(connector.contains("Windows App 挂载与线路"));
    assert!(connector.contains("Google AI Studio 密钥"));
    assert!(connector.contains("Windows 冷启动与 MCP 会话"));
    assert!(connector.contains("Mcp-Session-Id"));
    assert!(connector.contains("`2026-07-28`"));
    assert!(connector.contains("params._meta[\"io.modelcontextprotocol/clientCapabilities\"]"));
    assert!(connector.contains("发现请求的能力只用于那一次请求"));
    assert!(connector.contains(include_str!("antigravity-account-protocol.js")));
    assert!(connector.contains(include_str!("antigravity-account-visibility.js")));
    assert!(!connector.contains(url));
    let manifest = read_json(&dir.path().join("plugin.json"));
    assert_eq!(manifest["version"], ANTIGRAVITY_APP_PLUGIN_VERSION);
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn antigravity_app_package_exports_the_public_pkce_registration() {
    let mut flavor = flavor();
    let portal = flavor.client_portal.as_mut().unwrap();
    let url = "https://service.example/mcp";
    let client_id = "fixture-antigravity-public-registration";
    portal.antigravity_app_mcp_url = Some(url.into());
    portal.antigravity_app_oauth = Some(crate::flavor::AntigravityAppOAuth {
        client_id: client_id.into(),
    });
    let dir = unpack(&flavor, PortalClient::Antigravity, "antigravity.zip");
    assert_eq!(
        read_json(&dir.path().join("mcp_config.json")),
        json!({"mcpServers":{"account":{
            "serverUrl":url, "enabledTools":["account_status"], "timeoutSeconds":15,
            "oauth":{"clientId":client_id}
        }}})
    );
    let connector = fs::read_to_string(dir.path().join("CONNECTOR.md")).unwrap();
    assert!(connector.contains("https://antigravity.google/oauth-callback"));
    assert!(!connector.contains(client_id));
}

#[test]
fn antigravity_account_panel_only_exports_a_read_only_app_package() {
    let mut flavor = flavor();
    let portal = flavor.client_portal.as_mut().unwrap();
    let url = "https://service.example/account/mcp";
    portal
        .actions
        .retain(|action| matches!(action, PortalAction::ManagerDeepLink { .. }));
    portal.antigravity_app_mcp_url = Some(url.into());
    let dir = unpack(&flavor, PortalClient::Antigravity, "antigravity.zip");
    let config = read_json(&dir.path().join("mcp_config.json"));
    assert_eq!(
        config,
        json!({"mcpServers":{"account":{
            "serverUrl":url, "enabledTools":["account_status"], "timeoutSeconds":15
        }}})
    );
    let manifest = read_json(&dir.path().join("plugin.json"));
    assert!(manifest.get("suggestedPrompts").is_none());
    assert!(!dir.path().join("skills").exists());
    let readme = fs::read_to_string(dir.path().join("README.md")).unwrap();
    assert!(readme.contains("在左侧「插件」打开账户面板"));
    let connector = fs::read_to_string(dir.path().join("CONNECTOR.md")).unwrap();
    let first_install_recovery = concat!(
        "首次安装后，若「已安装」列出插件但左侧账户入口尚未出现，",
        "从插件的「⋯」菜单停用后重新启用。"
    );
    let restart_server = concat!(
        "进入「MCP」，从账户服务的「⋯」菜单选择「Restart（重启）」。",
        "重启后，从左侧重新打开全页面板。右侧面板需先关闭旧标签再打开。"
    );
    let recovery = concat!(
        "从插件的「⋯」菜单停用后重新启用，再打开面板。",
        "入口仍未出现、连接一直显示 Starting… 或重试后仍无法查询时，请完全退出 Antigravity App 再打开。"
    );
    for guide in [&readme, &connector] {
        let (before_restart, after_restart) = guide
            .split_once(restart_server)
            .expect("The App guide includes server restart and panel reopen steps");
        assert!(before_restart.contains(first_install_recovery));
        assert!(after_restart.contains(recovery));
    }
    assert!(!readme.contains("切回官方"));
    assert_no_manager_link(&readme);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    assert!(super::statusbar::export_statusbar(&flavor).is_err());
}

#[test]
fn claude_bundle_serves_only_a_user_selected_mcp_prompt_over_stdio() {
    let dir = unpack(&flavor(), PortalClient::Claude, "claude.mcpb");
    let manifest = read_json(&dir.path().join("manifest.json"));
    assert_eq!(manifest["manifest_version"], "0.3");
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    assert!(manifest.get("tools").is_none());
    assert!(manifest.get("user_config").is_none());
    let server = &manifest["server"];
    let entry = server["entry_point"].as_str().unwrap();
    assert_eq!(
        server["mcp_config"],
        json!({"command":"node","args":[format!("${{__dirname}}/{entry}")]})
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    let output = Command::new("node")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/portal_package/tests/claude-prompt.cjs"),
        )
        .arg(dir.path())
        .output()
        .expect("MCP bundle requires Node.js");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(manifest["version"], CLAUDE_MCPB_VERSION);
    let text = manifest["prompts"][0]["text"].as_str().unwrap();
    assert!(!text.contains("switch_saved_provider"));
    assert!(text.contains(&format!(
        "{}://portal?flavor=North_1&portal=my-portal&app=claude&action=switch_official",
        exported_scheme()
    )));
    assert!(text.contains("https://service.example/reports/(current)"));
    assert!(!text.contains("private-"));
}

#[test]
fn saved_provider_directory_entries_bind_the_client_and_describe_the_matching_fallback() {
    let mut fixture = flavor_with_saved_provider();
    let portal = fixture.client_portal.as_mut().unwrap();
    portal.status_enabled = true;
    portal.display_name = "服务 [入口]".into();
    let codex = unpack(&fixture, PortalClient::Codex, "codex.zip");
    let market = read_json(&codex.path().join(".agents/plugins/marketplace.json"));
    let plugin = codex
        .path()
        .join(market["plugins"][0]["source"]["path"].as_str().unwrap());
    assert_eq!(
        read_json(&plugin.join(".codex-plugin/plugin.json"))["version"],
        CODEX_DIRECTORY_VERSION
    );
    let skill = fs::read_to_string(plugin.join("skills/cca-portal/SKILL.md")).unwrap();
    let claude = unpack(&fixture, PortalClient::Claude, "claude.mcpb");
    let manifest = read_json(&claude.path().join("manifest.json"));
    assert_eq!(manifest["version"], CLAUDE_MCPB_VERSION);
    assert_eq!(manifest["prompts"].as_array().unwrap().len(), 1);
    assert!(manifest.get("tools").is_none());
    for (app, text) in [
        ("codex", skill.as_str()),
        ("claude", manifest["prompts"][0]["text"].as_str().unwrap()),
    ] {
        let client = if app == "codex" {
            "Codex Desktop"
        } else {
            "Claude Desktop"
        };
        for (action, expected) in [
            ("switch_saved_provider", "「切至已保存的 API 线路」"),
            ("switch_official", "「切回官方」"),
            ("account_status", "查看账户状态"),
        ] {
            let url = format!(
                "{}://portal?flavor=North_1&portal=my-portal&app={app}&action={action}",
                exported_scheme()
            );
            let (_, rest) = text.split_once(&url).unwrap();
            let fallback = rest.lines().nth(1).unwrap();
            assert!(fallback.contains(r"高级工具 → 服务 \[入口\]"), "{fallback}");
            assert!(fallback.contains(&format!("「{client}」")));
            assert!(fallback.contains(expected), "{fallback}");
            assert!(!fallback.contains("「接口配置」"));
            if action != "account_status" {
                assert!(fallback.contains("预览") && fallback.contains("确认"));
            }
        }
    }
    assert_eq!(
        export(&flavor_with_saved_provider(), PortalClient::Antigravity)
            .unwrap()
            .bytes,
        export(&flavor(), PortalClient::Antigravity).unwrap().bytes
    );
}

#[test]
fn disabled_clients_default_build_empty_catalog_and_invalid_destinations_cannot_export() {
    let mut config = flavor();
    config.flavor_id = workbench::default_flavor_id().into();
    for client in [
        PortalClient::Codex,
        PortalClient::Claude,
        PortalClient::Antigravity,
    ] {
        assert!(export(&config, client).is_err());
    }
    config.flavor_id = "custom".into();
    config.client_portal.as_mut().unwrap().clients.claude = false;
    assert!(export(&config, PortalClient::Claude).is_err());
    config
        .client_portal
        .as_mut()
        .unwrap()
        .allowed_portal_hosts
        .clear();
    assert!(export(&config, PortalClient::Codex).is_err());
    config.client_portal.as_mut().unwrap().actions.remove(0);
    assert!(export(&config, PortalClient::Antigravity).is_err());
    assert!(export(&config, PortalClient::Codex).is_ok());
}

#[test]
#[ignore = "requires a local Codex CLI with plugin marketplace support"]
fn codex_cli_installs_and_removes_the_export_in_an_isolated_profile() {
    let dir = unpack(&flavor(), PortalClient::Codex, "codex.zip");
    let profile = tempdir().unwrap();
    let market = read_json(&dir.path().join(".agents/plugins/marketplace.json"));
    let name = market["name"].as_str().unwrap();
    let selector = format!("{name}@{name}");
    for args in [
        vec!["marketplace", "add", "."],
        vec!["add", &selector],
        vec!["remove", &selector],
        vec!["marketplace", "remove", name],
    ] {
        let output = Command::new("codex")
            .arg("plugin")
            .args(&args)
            .env("CODEX_HOME", profile.path())
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

mod http;
mod statusbar;
