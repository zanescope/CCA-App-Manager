use super::*;
use crate::connections::{connection_import::ConnectionImportKind, ConnectionIpcState};
use crate::flavor::{PortalAction, PortalHostPlacement};
use crate::portal_package::tests::{assert_public_files, flavor};
use installer::{extract_zip_bytes_safely, ExtractLimits};
use roxmltree::{Document, Node};
use std::fs;
use tempfile::tempdir;

fn allowed() -> BuildFlavor {
    let mut flavor = flavor();
    flavor.branding.app_name = "示例 [工作台]".into();
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.display_name = "Portal & <service> \"A\"".into();
    portal.requested_host_placements = vec![
        PortalHostPlacement::CodexNativeMenu,
        PortalHostPlacement::ClaudeNativeMenu,
    ];
    flavor
}

fn field<'a, 'input>(dict: Node<'a, 'input>, name: &str) -> Node<'a, 'input> {
    assert!(dict.has_tag_name("dict"));
    let key = dict
        .children()
        .find(|node| node.has_tag_name("key") && node.text() == Some(name))
        .unwrap();
    key.next_sibling_element().unwrap()
}

#[test]
fn workflows_confine_the_native_menu_to_one_bundle_and_dispatch_only_the_preview() {
    let flavor = allowed();
    let inbox = ConnectionIpcState::new(flavor.clone(), Box::new(workbench::SystemVault));
    let mut bundle_names = Vec::new();
    for (client, host, bundle_id, app) in [
        (
            PortalClient::Codex,
            "codex",
            "com.openai.codex",
            workbench::ConnectionClient::Codex,
        ),
        (
            PortalClient::Claude,
            "claude",
            "com.anthropic.claudefordesktop",
            workbench::ConnectionClient::ClaudeDesktop,
        ),
    ] {
        let pkg = export(&flavor, client).unwrap();
        assert_eq!(pkg.bytes, export(&flavor, client).unwrap().bytes);
        assert!(pkg.filename.ends_with(&format!("-{host}-mac-services.zip")));
        let dir = tempdir().unwrap();
        extract_zip_bytes_safely(&pkg.bytes, dir.path(), ExtractLimits::default()).unwrap();
        assert_public_files(dir.path());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        let workflow = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|ext| ext == "workflow"))
            .unwrap();
        bundle_names.push(workflow.file_name().unwrap().to_owned());
        let contents = workflow.join("Contents");
        assert_eq!(fs::read_dir(&contents).unwrap().count(), 2);
        let info = fs::read_to_string(contents.join("Info.plist")).unwrap();
        let plist = Document::parse(&info).unwrap();
        let services = field(
            plist.root_element().first_element_child().unwrap(),
            "NSServices",
        );
        assert_eq!(services.children().filter(Node::is_element).count(), 1);
        let service = services.first_element_child().unwrap();
        assert_eq!(
            field(service, "NSMessage").text(),
            Some("runWorkflowAsService")
        );
        assert_eq!(
            field(
                field(service, "NSRequiredContext"),
                "NSApplicationIdentifier"
            )
            .text(),
            Some(bundle_id)
        );
        assert_eq!(
            field(field(service, "NSMenuItem"), "default").text(),
            Some("Portal & <service> \"A\" · 预览切回官方")
        );
        assert_eq!(
            service.children().filter(|n| n.has_tag_name("key")).count(),
            3
        );
        let readme = fs::read_to_string(dir.path().join("README.md")).unwrap();
        let label = field(field(service, "NSMenuItem"), "default")
            .text()
            .unwrap();
        assert!(readme.contains(&super::super::markdown_label(label)));
        assert!(readme.contains(r"「示例 \[工作台\]」"));
        let document = fs::read_to_string(contents.join("document.wflow")).unwrap();
        let plist = Document::parse(&document).unwrap();
        let root = plist.root_element().first_element_child().unwrap();
        let meta = field(root, "workflowMetaData");
        assert_eq!(
            field(meta, "serviceApplicationBundleID").text(),
            Some(bundle_id)
        );
        assert_eq!(
            field(meta, "serviceInputTypeIdentifier").text(),
            Some("com.apple.Automator.nothing")
        );
        assert_eq!(
            field(meta, "serviceOutputTypeIdentifier").text(),
            Some("com.apple.Automator.nothing")
        );
        let actions = field(root, "actions");
        assert_eq!(actions.children().filter(Node::is_element).count(), 1);
        let action = field(actions.first_element_child().unwrap(), "action");
        assert_eq!(
            field(action, "ActionBundlePath").text(),
            Some("/System/Library/Automator/Run AppleScript.action")
        );
        assert_eq!(
            field(action, "BundleIdentifier").text(),
            Some("com.apple.Automator.RunScript")
        );
        let script = field(field(action, "ActionParameters"), "source")
            .text()
            .unwrap();
        #[cfg(target_os = "macos")]
        {
            use std::process::Command;
            let lint = Command::new("/usr/bin/plutil")
                .arg("-lint")
                .arg(contents.join("Info.plist"))
                .arg(contents.join("document.wflow"))
                .output()
                .unwrap();
            assert!(
                lint.status.success(),
                "{}",
                String::from_utf8_lossy(&lint.stdout)
            );
            let compiled = Command::new("/usr/bin/osacompile")
                .arg("-o")
                .arg(dir.path().join("preview.scpt"))
                .arg("-e")
                .arg(script)
                .output()
                .unwrap();
            assert!(
                compiled.status.success(),
                "{}",
                String::from_utf8_lossy(&compiled.stderr)
            );
        }
        let link = script
            .strip_prefix("on run {input, parameters}\n    open location \"")
            .unwrap()
            .strip_suffix("\"\n    return {}\nend run")
            .unwrap();
        assert_eq!(link, official_link(&flavor, client).unwrap());
        assert!(inbox.receive_connection_link(link));
        let draft = inbox.pending_import().unwrap();
        assert_eq!(draft.client, Some(app));
        assert!(draft.kind == ConnectionImportKind::Official);
    }
    assert_ne!(bundle_names[0], bundle_names[1]);
}

#[test]
fn native_service_exports_require_a_matching_placement_host_and_fixed_safe_preview() {
    let mut config = flavor();
    assert!(export(&config, PortalClient::Claude).is_err());
    config
        .client_portal
        .as_mut()
        .unwrap()
        .requested_host_placements
        .push(PortalHostPlacement::CodexNativeMenu);
    assert!(export(&config, PortalClient::Claude).is_err());
    assert!(export(&config, PortalClient::Antigravity).is_err());
    config.flavor_id = workbench::default_flavor_id().into();
    assert!(export(&config, PortalClient::Codex).is_err());
    config.flavor_id = "bad\"\nreturn".into();
    assert!(export(&config, PortalClient::Codex).is_err());
    config.flavor_id = "valid".into();
    let portal = config.client_portal.as_mut().unwrap();
    portal.clients.codex = false;
    assert!(export(&config, PortalClient::Codex).is_err());
    let portal = config.client_portal.as_mut().unwrap();
    portal.clients.codex = true;
    portal
        .actions
        .retain(|action| matches!(action, PortalAction::OpenUrl { .. }));
    assert!(export(&config, PortalClient::Codex).is_err());
}
