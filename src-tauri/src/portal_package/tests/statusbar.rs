use super::super::statusbar::export_statusbar;
use super::*;
use std::{env, ffi::OsStr, path::PathBuf};

fn extract(config: &BuildFlavor) -> (ClientPortalPackage, TempDir) {
    let pkg = export_statusbar(config).unwrap();
    let dir = tempdir().unwrap();
    extract_zip_bytes_safely(&pkg.bytes, dir.path(), ExtractLimits::default()).unwrap();
    assert_public_files(dir.path());
    (pkg, dir)
}

#[test]
fn deterministic_vsix_declares_ui_only_status_bar_and_lists_only_authorized_websites() {
    let cfg = flavor();
    let (pkg, dir) = extract(&cfg);
    assert_eq!(pkg.bytes, export_statusbar(&cfg).unwrap().bytes);
    let extension = dir.path().join("extension");
    let manifest = read_json(&extension.join("package.json"));
    let catalog = read_json(&extension.join("portal.json"));
    let name = manifest["name"].as_str().unwrap();
    let setting = catalog["setting"].as_str().unwrap();
    assert_eq!(pkg.filename, format!("{name}-antigravity-ide.vsix"));
    assert_eq!(fs::read_dir(&extension).unwrap().count(), 3);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    assert_eq!(catalog["name"], name);
    assert_eq!(
        catalog["actions"],
        json!([{"label":"对账 [明细]","url":"https://service.example/reports/(current)"}])
    );
    assert_eq!(manifest["extensionKind"], json!(["ui"]));
    assert_eq!(manifest["activationEvents"], json!(["onStartupFinished"]));
    let prop = &manifest["contributes"]["configuration"]["properties"][setting];
    assert_eq!(prop["default"], false);
    assert_eq!(prop["scope"], "application");
    assert_eq!(
        manifest["contributes"]["commands"][0]["command"],
        catalog["command"]
    );
    assert_eq!(
        manifest["contributes"]["menus"]["commandPalette"][0]["when"],
        format!("config.{setting}")
    );
    assert!(extension.join(manifest["main"].as_str().unwrap()).is_file());
    let xml = fs::read_to_string(dir.path().join("extension.vsixmanifest")).unwrap();
    let root = roxmltree::Document::parse(&xml).unwrap();
    let identity = root
        .descendants()
        .find(|n| n.has_tag_name("Identity"))
        .unwrap();
    assert_eq!(identity.attribute("Id"), Some(name));
    assert_eq!(
        identity.attribute("Publisher"),
        manifest["publisher"].as_str()
    );
    assert!(root.descendants().any(|n| n.attribute("Type")
        == Some("Microsoft.VisualStudio.Code.Manifest")
        && n.attribute("Path") == Some("extension/package.json")));
    let types = fs::read_to_string(dir.path().join("[Content_Types].xml")).unwrap();
    assert!(roxmltree::Document::parse(&types)
        .unwrap()
        .descendants()
        .any(|n| n.attribute("Extension") == Some("cjs")));
    let mut other = cfg;
    other.flavor_id.push('2');
    other.client_portal.as_mut().unwrap().default_opt_in = true;
    let (other_pkg, other_dir) = extract(&other);
    assert_ne!(other_pkg.filename, pkg.filename);
    let other_manifest = read_json(&other_dir.path().join("extension/package.json"));
    let other_setting = format!(
        "{}.statusBarEnabled",
        other_manifest["name"].as_str().unwrap()
    );
    assert_eq!(
        other_manifest["contributes"]["configuration"]["properties"][other_setting]["default"],
        true
    );
}

#[test]
fn refuses_default_build_disabled_and_unauthorized_or_missing_web_actions() {
    let mut cfg = flavor();
    cfg.flavor_id = workbench::default_flavor_id().into();
    assert!(export_statusbar(&cfg).is_err());
    cfg.flavor_id = "custom".into();
    cfg.client_portal.as_mut().unwrap().clients.antigravity = false;
    assert!(export_statusbar(&cfg).is_err());
    cfg.client_portal.as_mut().unwrap().clients.antigravity = true;
    cfg.client_portal
        .as_mut()
        .unwrap()
        .allowed_portal_hosts
        .clear();
    assert!(export_statusbar(&cfg).is_err());
    cfg.client_portal.as_mut().unwrap().actions.remove(0);
    assert!(export_statusbar(&cfg).is_err());
}

#[test]
fn generated_script_uses_explicit_pick_and_honors_disablement_and_unload() {
    let (_, dir) = extract(&flavor());
    let output = Command::new("node")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/portal_package/tests/statusbar-host.cjs"),
        )
        .arg(dir.path().join("extension"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Set both variables to a trusted local Antigravity IDE (or VS Code) installation.
/// A fresh user-data and extensions directory keep the user's editor profile isolated.
#[test]
#[ignore = "requires CCA_TEST_EDITOR_CLI and CCA_TEST_EDITOR_APP_ROOT"]
fn real_editor_cli_installs_and_uninstalls_vsix_with_byte_identical_host() {
    let cli = PathBuf::from(env::var_os("CCA_TEST_EDITOR_CLI").unwrap());
    let host = PathBuf::from(env::var_os("CCA_TEST_EDITOR_APP_ROOT").unwrap());
    assert!(cli.is_absolute() && host.is_absolute());
    assert!(cli
        .canonicalize()
        .unwrap()
        .starts_with(host.canonicalize().unwrap()));
    let (pkg, dir) = extract(&flavor());
    let manifest = read_json(&dir.path().join("extension/package.json"));
    let identity = format!(
        "{}.{}",
        manifest["publisher"].as_str().unwrap(),
        manifest["name"].as_str().unwrap()
    );
    let vsix = dir.path().join(pkg.filename);
    fs::write(&vsix, pkg.bytes).unwrap();
    let user = dir.path().join("profile");
    let extensions = dir.path().join("installed");
    fs::create_dir_all(&user).unwrap();
    fs::create_dir_all(&extensions).unwrap();
    let run = |args: &[&OsStr]| -> String {
        let out = Command::new(&cli)
            .arg("--user-data-dir")
            .arg(&user)
            .arg("--extensions-dir")
            .arg(&extensions)
            .args(args)
            .env_remove("VSCODE_IPC_HOOK_CLI")
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let version = run(&[OsStr::new("--version")]);
    let snapshot = || {
        let output = Command::new("node")
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/portal_package/tests/statusbar-host-digest.cjs"),
            )
            .arg(&host)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let before = snapshot();
    assert!(before["files"].as_u64().unwrap() > 0);
    println!(
        "Editor {}: captured hashes for {} files",
        version.trim(),
        before["files"]
    );
    let installed = || {
        run(&[OsStr::new("--list-extensions")])
            .lines()
            .any(|line| line.trim() == identity)
    };
    assert!(!installed());
    run(&[OsStr::new("--install-extension"), vsix.as_os_str()]);
    assert!(installed());
    run(&[OsStr::new("--uninstall-extension"), OsStr::new(&identity)]);
    assert!(!installed());
    let after = snapshot();
    assert_eq!(before, after, "editor installation changed");
    println!(
        "Editor {}: {} host files byte-identical; isolated install and uninstall succeeded",
        version.lines().next().unwrap_or(""),
        before["files"]
    );
}
