use super::*;
use crate::flavor::Branding;
use installer::{extract_zip_bytes_safely, ExtractLimits};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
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
    for text in [
        skill,
        fs::read_to_string(dir.path().join("README.md")).unwrap(),
    ] {
        assert!(text.contains("https://service.example/reports/(current)"));
        assert!(!text.contains("cca://"));
        assert!(!text.contains("private-"));
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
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
    let mut process = Command::new("node")
        .arg(dir.path().join(entry))
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("MCP bundle requires Node.js");
    let modern = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28",
                        "io.modelcontextprotocol/clientCapabilities":{}});
    let requests = [
        json!({"id":10, "method":"server/discover", "params":{"_meta":modern}}),
        json!({"id":11, "method":"prompts/get", "params":{"name":"cca-portal", "_meta":modern}}),
        json!({"id":12, "method":"server/discover", "params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"unknown"}}}),
        json!({"id":1, "method":"initialize", "params":{"protocolVersion":"2025-03-26", "capabilities":{}, "clientInfo":{"name":"test","version":"1"}}}),
        json!({"method":"notifications/initialized"}),
        json!({"id":2, "method":"prompts/list"}),
        json!({"id":3, "method":"prompts/get", "params":{"name":"cca-portal"}}),
        json!({"id":4, "method":"prompts/get", "params":{"name":"cca-portal","arguments":{"url":"https://other.invalid"}}}),
        json!({"id":5, "method":"tools/call", "params":{"name":"open_url"}}),
    ];
    {
        let mut input = process.stdin.take().unwrap();
        for mut request in requests {
            request["jsonrpc"] = json!("2.0");
            writeln!(input, "{request}").unwrap();
        }
    }
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let (modern, replies) = replies.split_at(3);
    assert_eq!(modern[0]["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(modern[0]["result"]["capabilities"], json!({"prompts":{}}));
    assert_eq!(modern[1]["result"]["resultType"], "complete");
    assert_eq!(
        modern[1]["result"]["messages"][0]["content"]["text"],
        manifest["prompts"][0]["text"]
    );
    assert_eq!(modern[2]["error"]["code"], -32022);
    assert_eq!(replies.len(), 5);
    assert_eq!(replies[0]["result"]["capabilities"], json!({"prompts":{}}));
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(replies[1]["result"]["prompts"][0]["name"], "cca-portal");
    let content = &replies[2]["result"]["messages"][0]["content"]["text"];
    assert_eq!(content, &manifest["prompts"][0]["text"]);
    let text = content.as_str().unwrap();
    assert!(text.contains(
        "cca://portal?flavor=North_1&portal=my-portal&app=claude&action=switch_official"
    ));
    assert!(text.contains("https://service.example/reports/(current)"));
    assert!(!text.contains("private-"));
    assert_eq!(replies[3]["error"]["code"], -32602);
    assert_eq!(replies[4]["error"]["code"], -32601);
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
