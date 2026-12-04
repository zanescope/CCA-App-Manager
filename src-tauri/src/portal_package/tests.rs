use super::*;
use crate::flavor::Branding;
use installer::{extract_zip_bytes_safely, ExtractLimits};
use std::{fs, path::Path, process::Command};
use tempfile::{tempdir, TempDir};

pub(super) fn flavor() -> BuildFlavor {
    serde_json::from_value(json!({
        "schemaVersion": 2, "flavorId": "North_1", "allowCustomEndpoints": false,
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
    let skill = root
        .join(manifest["skills"].as_str().unwrap())
        .join("cca-portal");
    assert_eq!(
        fs::read_to_string(skill.join("agents/openai.yaml")).unwrap(),
        "policy:\n  allow_implicit_invocation: false\n"
    );
    let text = fs::read_to_string(skill.join("SKILL.md")).unwrap();
    assert!(text.contains("[对账 \\[明细\\]](<https://service.example/reports/(current)>)"));
    assert!(text
        .contains("cca://portal?flavor=North_1&portal=my-portal&app=codex&action=switch_official"));
    assert!(!text.contains("private-"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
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
        assert!(!text.contains("cca://") && !text.contains("cca-portal://"));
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
    assert!(readme.contains("服务商启用右侧面板后"));
    assert!(readme.contains("右上角「⋯ → 插件」"));
    assert!(readme.contains("移除（Remove）"));
    assert!(!readme.contains("cca://") && !readme.contains("cca-portal://"));
    let connector = fs::read_to_string(dir.path().join("CONNECTOR.md")).unwrap();
    assert!(connector.contains("\"type\": \"global\""));
    assert!(connector.contains("\"type\": \"aux_pane\""));
    assert!(connector.contains("使在途请求失效"));
    assert!(connector.contains("Antigravity CLI"));
    assert!(connector.contains("Windows 冷启动与 MCP 会话"));
    assert!(connector.contains("Mcp-Session-Id"));
    assert!(connector.contains(include_str!("antigravity-account-protocol.js")));
    assert!(connector.contains(include_str!("antigravity-account-visibility.js")));
    assert!(!connector.contains(url));
    let manifest = read_json(&dir.path().join("plugin.json"));
    assert_eq!(manifest["version"], ANTIGRAVITY_APP_PLUGIN_VERSION);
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
    assert!(readme.contains("停用后重新启用，再打开账户面板"));
    assert!(!readme.contains("切回官方") && !readme.contains("cca-portal://"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    assert!(super::statusbar::export_statusbar(&flavor).is_err());
}

#[test]
fn claude_bundle_serves_only_a_user_selected_mcp_prompt_over_stdio() {
    let dir = unpack(&flavor(), PortalClient::Claude, "claude.mcpb");
    let manifest = read_json(&dir.path().join("manifest.json"));
    assert_eq!(manifest["manifest_version"], "0.3");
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
    assert!(text.contains(
        "cca://portal?flavor=North_1&portal=my-portal&app=claude&action=switch_official"
    ));
    assert!(text.contains("https://service.example/reports/(current)"));
    assert!(!text.contains("private-"));
}

#[test]
fn disabled_clients_community_empty_catalog_and_invalid_destinations_cannot_export() {
    let mut config = flavor();
    config.flavor_id = "community".into();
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
