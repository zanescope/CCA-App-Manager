use super::*;
use crate::portal_package::tests::{assert_public_files, flavor, flavor_with_saved_provider};
use installer::{extract_zip_bytes_safely, ExtractLimits};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::tempdir;

fn unpack(root: &Path, client: PortalClient) {
    let flavor = flavor_with_saved_provider();
    let package = export(&flavor, client).unwrap();
    assert_eq!(package.bytes, export(&flavor, client).unwrap().bytes);
    extract_zip_bytes_safely(&package.bytes, root, ExtractLimits::default()).unwrap();
    assert_public_files(root);
}

fn json_file(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn check_view(path: &Path) {
    let test = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/portal_sidebar_view.cjs");
    let out = Command::new("node").arg(test).arg(path).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn configured_claude_account_package_only_contains_public_connector_setup() {
    let mut flavor = flavor();
    let portal = flavor.client_portal.as_mut().unwrap();
    let endpoint = "https://service.example/readonly/mcp";
    portal.claude_app_mcp_url = Some(endpoint.into());
    let package = export(&flavor, PortalClient::Claude).unwrap();
    assert_eq!(
        package.bytes,
        export(&flavor, PortalClient::Claude).unwrap().bytes
    );
    assert!(package.filename.ends_with("claude-account-connector.zip"));
    let root = tempdir().unwrap();
    extract_zip_bytes_safely(&package.bytes, root.path(), ExtractLimits::default()).unwrap();
    let instructions = fs::read_to_string(root.path().join("README.md")).unwrap();
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    assert_public_files(root.path());
    assert!(instructions.contains(endpoint));
    assert!(instructions.contains("Add custom connector"));
    assert!(instructions.contains("Artifacts"));
    assert!(instructions.contains("Test this connection"));
    let (_, third_party_setup) = instructions
        .split_once("## Claude Desktop 第三方 API（3P）")
        .expect("The exported guide includes third-party setup");
    assert!(third_party_setup.contains("Pin（固定）"));
    assert!(third_party_setup.contains("Pinned（已固定）点击同一会话"));
    assert!(third_party_setup.contains("Expand view（展开视图）"));
    assert!(third_party_setup.contains("若重启后未看到面板，在原会话重新请 Claude 打开账户面板"));
    assert!(third_party_setup.contains("disableNonessentialServices: true"));
    assert!(third_party_setup.contains("*.claudemcpcontent.com"));
    assert!(third_party_setup.contains("请由部署管理员核对 MCP Apps 渲染策略和网络访问"));
    assert!(instructions.contains("`managedMcpServers` 数组"));
    assert!(!instructions.contains("cca-portal://"));
    assert_eq!(
        json_file(&root.path().join("managed-mcp-server.json")),
        json!({
            "name": package.filename.strip_suffix("-claude-account-connector.zip").unwrap(),
            "transport": "http",
            "url": endpoint,
        }),
    );
}

#[test]
fn claude_account_package_exports_pre_registered_oauth_only_for_the_managed_connector() {
    let mut flavor = flavor();
    let portal = flavor.client_portal.as_mut().unwrap();
    let endpoint = "https://service.example/account/mcp";
    portal.claude_app_mcp_url = Some(endpoint.into());
    portal.claude_app_oauth = Some(crate::flavor::ClaudeAppOAuth {
        client_id: "registered-desktop-client".into(),
        scope: Some("account:read".into()),
        authorization_server: Some(vec!["https://id.example".into()]),
    });
    let package = export(&flavor, PortalClient::Claude).unwrap();
    assert_eq!(
        package.bytes,
        export(&flavor, PortalClient::Claude).unwrap().bytes
    );
    let root = tempdir().unwrap();
    extract_zip_bytes_safely(&package.bytes, root.path(), ExtractLimits::default()).unwrap();
    assert_public_files(root.path());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    assert_eq!(
        json_file(&root.path().join("managed-mcp-server.json")),
        json!({
            "name": package.filename.strip_suffix("-claude-account-connector.zip").unwrap(),
            "transport": "http",
            "url": endpoint,
            "oauth": {
                "clientId": "registered-desktop-client",
                "scope": "account:read",
                "authorizationServer": ["https://id.example"]
            }
        }),
    );
    let readme = fs::read_to_string(root.path().join("README.md")).unwrap();
    let (standard, third_party) = readme
        .split_once("## Claude Desktop 第三方 API（3P）")
        .unwrap();
    assert!(!standard.contains("Bring your own client"));
    assert!(third_party.contains("Bring your own client"));
    assert!(!standard.contains("Customize → Connectors"));
    assert!(third_party.contains("「Customize → Connectors」，在该连接器右侧点「Connect」"));
}

#[test]
fn sidebar_packages_have_distinct_identities_transports_and_explicit_global_entrypoints() {
    for client in [PortalClient::Codex, PortalClient::Claude] {
        let tmp = tempdir().unwrap();
        unpack(tmp.path(), client);
        if client == PortalClient::Claude {
            check_view(&tmp.path().join("view.html"));
            let guide = fs::read_to_string(tmp.path().join("README.md")).unwrap();
            assert!(guide.contains("Claude Desktop") && guide.contains("预览变更"));
            assert!(!guide.contains("「接口配置」"));
            assert!(tmp.path().join("claude_http.cjs").is_file());
            assert!(!tmp.path().join("manifest.json").exists());
            assert!(!tmp.path().join("stdio.cjs").exists());
            continue;
        }
        let instructions = fs::read_to_string(tmp.path().join("README.md")).unwrap();
        assert!(!instructions.contains("查看本机账户状态时"));
        assert!(instructions.contains("预览并确认"));
        let market = json_file(&tmp.path().join(".agents/plugins/marketplace.json"));
        let root = tmp
            .path()
            .join(market["plugins"][0]["source"]["path"].as_str().unwrap());
        let manifest = json_file(&root.join(".codex-plugin/plugin.json"));
        assert!(manifest["name"].as_str().unwrap().ends_with("-sidebar"));
        assert_eq!(manifest["name"], market["name"]);
        assert_eq!(manifest["version"], CODEX_PLUGIN_VERSION);
        assert_eq!(
            json_file(&root.join("server/catalog.json"))["version"],
            manifest["version"]
        );
        assert_eq!(manifest["requires_local_executor"], true);
        let catalog = json_file(&root.join("server/catalog.json"));
        assert!(catalog["bridgeId"].is_string());
        assert!(catalog["officialPreviewUrl"].is_string());
        assert!(catalog["savedProviderPreviewUrl"].is_string());
        assert!(catalog.get("accountStatusUrl").is_none());
        assert!(!root.join("server/account.cjs").exists());
        assert!(root.join("skills/cca-portal/SKILL.md").is_file());
        let servers = json_file(&root.join(manifest["mcpServers"].as_str().unwrap()));
        let server = &servers["mcpServers"]["cca_portal"];
        assert_eq!(server["cwd"], ".");
        let entry = server["args"][0]
            .as_str()
            .unwrap()
            .strip_prefix("./")
            .unwrap();
        assert_eq!(server["command"], "node");
        assert!(!root.join("server/claude_http.cjs").exists());
        let script = root.join(entry);
        check_view(&root.join("server/view.html"));
        let mut child = Command::new("node")
            .arg(&script)
            .current_dir(tmp.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let modern = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}});
        let requests = [
            json!({"id":1,"method":"tools/list"}),
            json!({"id":2,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"method":"notifications/initialized"}),
            json!({"id":3,"method":"tools/list"}),
            json!({"id":4,"method":"tools/call","params":{"name":"open_portal","arguments":{}}}),
            json!({"id":5,"method":"tools/call","params":{"name":"open_portal","arguments":{"url":"https://unknown.example"}}}),
            json!({"id":6,"method":"tools/call","params":{"name":"switch_official"}}),
            json!({"id":7,"method":"resources/read","params":{"uri":"file:///private"}}),
            json!({"id":8,"method":"resources/list"}),
            json!({"id":9,"method":"resources/read","params":{"uri":"ui://cca-portal/catalog.html"}}),
            json!({"id":10,"method":"server/discover","params":{"_meta":modern}}),
            json!({"id":11,"method":"tools/list","params":{"_meta":modern}}),
        ];
        {
            let mut stdin = child.stdin.take().unwrap();
            for mut req in requests {
                req["jsonrpc"] = json!("2.0");
                writeln!(stdin, "{req}").unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let replies: Vec<Value> = std::str::from_utf8(&out.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 11);
        assert_eq!(replies[0]["error"]["code"], -32600);
        assert_eq!(
            replies[1]["result"]["capabilities"],
            json!({"tools":{},"resources":{}})
        );
        let tool = &replies[2]["result"]["tools"][0];
        assert_eq!(tool["name"], "open_portal");
        assert_eq!(
            tool["_meta"]["openai/ui"]["entrypoints"],
            json!([{"type":"global"}])
        );
        assert_eq!(tool["_meta"]["ui"]["visibility"], json!(["app"]));
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert!(replies[3]["result"]["content"].is_array());
        for reply in &replies[4..7] {
            assert!(reply.get("error").is_some());
        }
        let uri = &tool["_meta"]["ui"]["resourceUri"];
        assert_eq!(&replies[7]["result"]["resources"][0]["uri"], uri);
        let resource = &replies[8]["result"]["contents"][0];
        assert_eq!(&resource["uri"], uri);
        assert_eq!(resource["mimeType"], "text/html;profile=mcp-app");
        assert_eq!(resource["_meta"]["ui"]["csp"]["connectDomains"], json!([]));
        let view = resource["text"].as_str().unwrap();
        assert!(view.contains("id=\"official-preview\""));
        assert!(view.contains(&format!("确认后切换 · Codex 侧栏 {CODEX_PLUGIN_VERSION}")));
        assert!(!view.contains("action=switch_official"));
        assert!(view.contains("id=\"saved-provider-preview\""));
        assert!(!view.contains("action=switch_saved_provider"));
        assert!(view.contains("https://service.example/reports/(current)"));
        assert_eq!(replies[9]["result"]["supportedVersions"][0], "2026-07-28");
        assert_eq!(&replies[10]["result"]["tools"][0], tool);
        let tools = replies[10]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[1]["name"], "open_codex_official_preview");
        assert_eq!(tools[1]["_meta"]["ui"]["visibility"], json!(["app"]));
        assert_eq!(tools[2]["name"], "open_codex_saved_provider_preview");
        assert_eq!(tools[2]["_meta"]["ui"]["visibility"], json!(["app"]));
    }
}

#[test]
fn preview_buttons_and_routes_follow_the_enabled_actions_independently_of_account_status() {
    for (official, saved, status_enabled) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (false, true, false),
    ] {
        let mut flavor = flavor_with_saved_provider();
        let portal = flavor.client_portal.as_mut().unwrap();
        portal.status_enabled = status_enabled;
        portal.actions.retain(|action| match action {
            PortalAction::ManagerDeepLink { id, .. } if id == "switch_official" => official,
            PortalAction::ManagerDeepLink { id, .. } if id == "switch_saved_provider" => saved,
            _ => true,
        });
        let pkg = export(&flavor, PortalClient::Codex).unwrap();
        let tmp = tempdir().unwrap();
        extract_zip_bytes_safely(&pkg.bytes, tmp.path(), ExtractLimits::default()).unwrap();
        let market = json_file(&tmp.path().join(".agents/plugins/marketplace.json"));
        let server = tmp
            .path()
            .join(market["plugins"][0]["source"]["path"].as_str().unwrap())
            .join("server");
        let catalog = json_file(&server.join("catalog.json"));
        assert_eq!(catalog.get("officialPreviewUrl").is_some(), official);
        assert_eq!(catalog.get("savedProviderPreviewUrl").is_some(), saved);
        let has_bridge = official || saved || status_enabled;
        assert_eq!(catalog.get("bridgeId").is_some(), has_bridge);
        assert_eq!(catalog.get("accountStatusUrl").is_some(), status_enabled);
        assert_eq!(server.join("navigation.cjs").exists(), has_bridge);
        assert_eq!(server.join("manager-peer.cjs").exists(), status_enabled);
        assert_eq!(server.join("locator-acl.ps1").exists(), status_enabled);
        assert_eq!(server.join("account.cjs").exists(), status_enabled);
        let view = fs::read_to_string(server.join("view.html")).unwrap();
        assert_eq!(view.contains("id=\"official-preview\""), official);
        assert_eq!(view.contains("id=\"saved-provider-preview\""), saved);
        assert_eq!(view.contains("id=\"account-open\""), status_enabled);
    }
}

#[test]
fn labels_remain_html_text_and_cannot_create_controls_or_replace_template_slots() {
    let rendered = page(
        CODEX_PLUGIN_VERSION,
        "<i> <!--links-->",
        &[(
            "</button><script>'\"&",
            "https://service.example/?a=1&b=2".into(),
        )],
        None,
        None,
        None,
    );
    assert!(rendered.contains("&lt;i&gt; &lt;!--links--&gt;"));
    assert!(rendered.contains("&lt;/button&gt;&lt;script&gt;&#39;&quot;&amp;"));
    assert_eq!(rendered.matches("<button ").count(), 1);
    assert_eq!(rendered.matches("<script>").count(), 1);
}

#[test]
fn account_tool_and_privacy_lifecycle_are_local_to_the_enabled_codex_sidebar() {
    let mut flavor = flavor_with_saved_provider();
    flavor.client_portal.as_mut().unwrap().status_enabled = true;
    let tmp = tempdir().unwrap();
    let mut servers = Vec::new();
    for client in [PortalClient::Codex, PortalClient::Claude] {
        let pkg = export(&flavor, client).unwrap();
        let root = tmp.path().join(&pkg.filename);
        extract_zip_bytes_safely(&pkg.bytes, &root, ExtractLimits::default()).unwrap();
        assert_public_files(&root);
        let server = if client == PortalClient::Codex {
            let instructions = fs::read_to_string(root.join("README.md")).unwrap();
            assert!(instructions.contains("退出管理器后仍可查看服务目录"));
            assert!(instructions.contains("查看本机账户状态时请先打开管理器"));
            let market = json_file(&root.join(".agents/plugins/marketplace.json"));
            root.join(market["plugins"][0]["source"]["path"].as_str().unwrap())
                .join("server")
        } else {
            root
        };
        assert_eq!(
            server.join("account.cjs").exists(),
            client == PortalClient::Codex
        );
        assert_eq!(
            json_file(&server.join("catalog.json"))["bridgeId"].is_string(),
            client == PortalClient::Codex
        );
        servers.push(server);
    }
    let test =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/portal_sidebar_account.cjs");
    let output = Command::new("node")
        .arg(test)
        .args(servers)
        .arg(tmp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[cfg(windows)]
#[ignore = "runs separately in Windows CI with headless Edge"]
fn codex_sidebar_pointer_keeps_its_target_across_focus_and_account_replies() {
    let mut flavor = flavor_with_saved_provider();
    flavor.client_portal.as_mut().unwrap().status_enabled = true;
    let pkg = export(&flavor, PortalClient::Codex).unwrap();
    let tmp = tempdir().unwrap();
    extract_zip_bytes_safely(&pkg.bytes, tmp.path(), ExtractLimits::default()).unwrap();
    let market = json_file(&tmp.path().join(".agents/plugins/marketplace.json"));
    let view = tmp
        .path()
        .join(market["plugins"][0]["source"]["path"].as_str().unwrap())
        .join("server/view.html");
    let runner =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/test-antigravity-dom-edge.mjs");
    let output = Command::new("node")
        .arg(runner)
        .arg("--sidebar-view")
        .arg(view)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn local_status_navigation_dispatches_only_the_paired_packages_fixed_action() {
    let mut flavor = flavor_with_saved_provider();
    flavor.client_portal.as_mut().unwrap().status_enabled = true;
    let pkg = export(&flavor, PortalClient::Codex).unwrap();
    let tmp = tempdir().unwrap();
    extract_zip_bytes_safely(&pkg.bytes, tmp.path(), ExtractLimits::default()).unwrap();
    let market = json_file(&tmp.path().join(".agents/plugins/marketplace.json"));
    let server = tmp
        .path()
        .join(market["plugins"][0]["source"]["path"].as_str().unwrap())
        .join("server");
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/portal_status_page_tool.cjs");
    let out = Command::new("node")
        .arg(script)
        .arg(server)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn default_build_and_disabled_clients_have_no_sidebar_package() {
    let mut flavor = flavor();
    assert!(export(&flavor, PortalClient::Antigravity).is_err());
    flavor.client_portal.as_mut().unwrap().clients.claude = false;
    assert!(export(&flavor, PortalClient::Claude).is_err());
    flavor.flavor_id = workbench::default_flavor_id().into();
    assert!(export(&flavor, PortalClient::Codex).is_err());
}

#[test]
#[ignore = "requires the installed Codex CLI and its local marketplace support"]
fn codex_sidebar_cli_installs_and_removes_without_editing_the_source_package() {
    let root = tempdir().unwrap();
    unpack(root.path(), PortalClient::Codex);
    let profile = tempdir().unwrap();
    let market = json_file(&root.path().join(".agents/plugins/marketplace.json"));
    let name = market["name"].as_str().unwrap();
    let selector = format!("{name}@{name}");
    let snapshot = |dir: &Path| workbench::build_zip_from_files(&tree(dir, dir)).unwrap();
    let before = snapshot(root.path());
    let cache = profile.path().join("plugins/cache").join(name).join(name);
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
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if args[0] == "add" {
            let copies = tree(&cache, &cache);
            let installed: Vec<_> = copies
                .keys()
                .filter(|path| path.ends_with("/server/stdio.cjs"))
                .collect();
            assert_eq!(installed.len(), 1, "installed cache: {:?}", copies.keys());
            let script = cache.join(installed[0]);
            let src = root.path().join(format!("plugins/{name}/server/stdio.cjs"));
            assert_eq!(fs::read(src).unwrap(), fs::read(&script).unwrap());
            let mut probe = Command::new("node")
                .arg(&script)
                .current_dir(profile.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let discover = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{
                "io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}});
            writeln!(probe.stdin.take().unwrap(), "{discover}").unwrap();
            let output = probe.wait_with_output().unwrap();
            assert!(output.status.success());
            let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(reply["result"]["tools"][0]["name"], "open_portal");
        }
    }
    assert!(!cache.exists() || tree(&cache, &cache).is_empty());
    assert_eq!(before, snapshot(root.path()));
}

#[test]
fn codex_native_mcp_plugin_installs_zero_node_command_and_blocks_default_build() {
    let tmp = tempdir().unwrap();
    let coordinator = workbench::coordinator::OperationCoordinator::new(
        workbench::SharedStateRoot::with_base_dir(tmp.path().join("state")),
        workbench::path_guard::PathGuard::empty(),
        workbench::audit_store::AuditStore::open(tmp.path().join("audit.jsonl")),
        "fixture",
    );

    let mut default_build = flavor_with_saved_provider();
    default_build.flavor_id = workbench::default_flavor_id().into();
    default_build
        .client_portal
        .as_mut()
        .unwrap()
        .presentations
        .codex = Some(crate::flavor::PortalPresentation::Sidebar);
    assert!(crate::portal::install_codex_native_mcp_plugin(&default_build, &coordinator).is_err());

    let without_sidebar = flavor_with_saved_provider();
    assert!(
        crate::portal::install_codex_native_mcp_plugin(&without_sidebar, &coordinator).is_err()
    );

    let mut locked = flavor_with_saved_provider();
    locked.client_portal.as_mut().unwrap().presentations.codex =
        Some(crate::flavor::PortalPresentation::Sidebar);
    let report1 = crate::portal::install_codex_native_mcp_plugin(&locked, &coordinator).unwrap();
    assert!(!report1.already_installed);
    assert!(report1.plugin_name.ends_with("-sidebar"));
    let mcp_path = Path::new(&report1.install_dir)
        .join("plugins")
        .join(&report1.plugin_name)
        .join(".mcp.json");
    let mcp = json_file(&mcp_path);
    let entry = &mcp["mcpServers"]["cca_portal"];
    assert_ne!(entry["command"], "node");
    assert_eq!(entry["args"], json!(["--cca-codex-mcp-stdio", "./server"]));

    let report2 = crate::portal::install_codex_native_mcp_plugin(&locked, &coordinator).unwrap();
    assert!(report2.already_installed);

    // A relocated manager must replace the absolute command, even if the exported files
    // are identical. Repeating the same deployment must then be a no-op.
    let moved = tmp
        .path()
        .canonicalize()
        .unwrap()
        .join("新 位置")
        .join("cca-app-manager");
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::write(&moved, b"fixture").unwrap();
    let package = export(&locked, PortalClient::Codex).unwrap();
    #[cfg(target_os = "macos")]
    {
        let transient = tmp.path().canonicalize().unwrap().join(
            "T/AppTranslocation/9D630C71-CC0B-4019-9632-B88B420A8C33/d/工作台.app/Contents/MacOS/manager",
        );
        fs::create_dir_all(transient.parent().unwrap()).unwrap();
        fs::write(&transient, b"fixture").unwrap();
        let before = fs::read(&mcp_path).unwrap();
        let error = coordinator
            .install_codex_native_mcp_plugin(&report1.plugin_name, &package.bytes, &transient)
            .unwrap_err();
        assert_eq!(error.code, workbench::ErrorCode::PreconditionFailed);
        assert_eq!(fs::read(&mcp_path).unwrap(), before);
    }
    let reinstall = || {
        coordinator
            .install_codex_native_mcp_plugin(&report1.plugin_name, &package.bytes, &moved)
            .unwrap()
    };
    let updated = reinstall();
    assert!(!updated.already_installed);
    assert_eq!(updated.install_dir, report1.install_dir);
    let mcp = json_file(&mcp_path);
    let actual = &mcp["mcpServers"]["cca_portal"];
    let path = moved.to_str().unwrap();
    assert_eq!(
        actual["command"],
        path.strip_prefix(r"\\?\").unwrap_or(path)
    );
    assert_eq!(actual["args"], entry["args"]);
    assert!(reinstall().already_installed);
}

fn tree(root: &Path, dir: &Path) -> Files {
    let mut files = Files::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(tree(root, &path));
        } else {
            files.insert(
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
                fs::read(path).unwrap(),
            );
        }
    }
    files
}
