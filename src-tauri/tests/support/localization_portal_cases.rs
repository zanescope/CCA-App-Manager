use super::*;
use asar_core::fixture::{build_synthetic_electron_exe, snapshot_dir_sha256, AsarFixtureBuilder};
use cca_app_manager_lib::{flavor as flavor_schema, InstallTargetFiles};
use tauri::Manager;

#[path = "../../build_support/flavor_config.rs"]
mod flavor_config;

fn host_installation(root: &Path, app: &str) -> InstallTargetFiles {
    let root = root.join(app);
    let primary = root.join("resources/app.asar");
    let mut archive = AsarFixtureBuilder::new();
    archive.with_package_version(app, "1.2.0");
    let (entry, source) = match app {
        "codex" => (
            "dist/main.js",
            r#"const statsig={get:(key,fallback)=>fallback}; const enabled=statsig.get("enable_i18n", false); const menu={label:"New Thread"};"#,
        ),
        "claude" => ("main.js", r#"const menu={label:"Quit Claude"};"#),
        "antigravity" => ("preload.js", "window.__boot=true;"),
        _ => unreachable!(),
    };
    archive.add_text(entry, source);
    let hash = archive.write_to_disk(&primary).unwrap();
    let mut secondary = None;
    let exe = match app {
        "codex" => Some((
            "Codex.exe",
            build_synthetic_electron_exe(&[("app.asar", &hash)]),
        )),
        "claude" => {
            let path = root.join("resources/ion-dist.asar");
            let second = AsarFixtureBuilder::new()
                .add_text("ui.js", r#"const menu={title:"New Conversation"};"#)
                .write_to_disk(&path)
                .unwrap();
            secondary = Some(path);
            Some((
                "Claude.exe",
                build_synthetic_electron_exe(&[("app.asar", &hash), ("ion-dist.asar", &second)]),
            ))
        }
        _ => {
            fs::write(root.join("Antigravity.exe"), b"fixture: immutable host").unwrap();
            None
        }
    };
    InstallTargetFiles {
        app: app.into(),
        primary_asar: primary,
        secondary_asar: secondary,
        exe_path: exe.map(|(name, bytes)| {
            let path = root.join(name);
            fs::write(&path, bytes).unwrap();
            path
        }),
        install_root: root,
        explicit_app_version: None,
    }
}

/// Compare the complete installed payload across two build policies, using production
/// handlers and the same input bytes. Catalogs and external Services packages belong
/// outside the installed hosts, including when all three portal clients are enabled.
#[test]
fn three_host_localizations_are_portal_independent_and_preserve_provider_credentials() {
    // A standalone acceptance binary can outlive its build tree or run as a different user.
    let inputs = tempfile::tempdir().unwrap();
    let locked = inputs.path().join("portal-locked.json");
    fs::write(&locked, include_bytes!("../fixtures/portal-locked.json")).unwrap();
    let mut baseline = Vec::new();
    for source in [None, Some(locked.as_path())] {
        let compiled = flavor_config::compile_from_paths(source, None, |_| {}).unwrap();
        assert_eq!(compiled.account.balance.is_some(), source.is_some());
        let flavor = compiled.public;
        let f = Fixture::new();
        let config = f.home.join("config.toml");
        let auth = f.home.join("auth.json");
        // With an existing locale field we can verify that it is the sole config edit.
        let original = format!("{CONFIG}\r\n[desktop]\r\nlocaleOverride = \"en-US\"\r\n");
        fs::write(&config, &original).unwrap();
        let (app, view) = f.with_flavor(flavor.clone());
        let public = invoke(&view, "get_build_flavor", json!({})).unwrap();
        assert_eq!(public, serde_json::to_value(&flavor).unwrap());
        assert_eq!(public["allowCustomEndpoints"], source.is_none());
        if source.is_some() {
            for host in ["codex", "claude", "antigravity"] {
                assert_eq!(public["clientPortal"]["clients"][host], true);
            }
        } else {
            assert!(public["clientPortal"].is_null());
        }
        let targets = ["codex", "claude", "antigravity"]
            .map(|host| host_installation(&f.root.join("hosts"), host));
        app.state::<AppState>()
            .coordinator
            .path_guard
            .set_detected_installations(targets.to_vec())
            .unwrap();
        let provider = preview(&view, selection("gateway.example"));
        assert_eq!(confirm(&view, &provider).unwrap(), "Provider");
        let provider_config = fs::read_to_string(&config).unwrap();
        assert!(provider_config.contains(KEY));
        let provider_auth = fs::read(&auth).unwrap();
        let vault = f.memory.values.lock().unwrap().clone();
        assert!(!vault.is_empty());
        let provider_status = status(&view);
        assert_eq!(provider_status["slot"], "Provider");
        let assert_provider = || {
            assert_eq!(status(&view), provider_status);
            assert!(fs::read(&auth).unwrap() == provider_auth);
            assert!(*f.memory.values.lock().unwrap() == vault);
        };

        for (index, target) in targets.iter().enumerate() {
            let host = target.app.as_str();
            let before = snapshot_dir_sha256(&target.install_root, false).unwrap();
            // Antigravity defaults to system cache discovery unless this is disabled.
            let args = json!({"asarPath": target.primary_asar, "clearCaches": false});
            let result = invoke(&view, &format!("localize_{host}"), args.clone()).unwrap();
            match host {
                "codex" => {
                    assert_eq!(result["i18nGate"]["status"], "patched");
                    assert_eq!(result["menuStats"]["replacedCount"], 1);
                    assert_eq!(result["localeStatus"], "applied");
                    let actual = fs::read_to_string(&config).unwrap();
                    let expected = provider_config.replace("\"en-US\"", "\"zh-CN\"");
                    assert!(
                        actual == expected,
                        "Codex modified provider configuration outside the locale field"
                    );
                }
                "claude" => assert_eq!(result["totalStats"]["replacedCount"], 2),
                "antigravity" => assert_eq!(result["preloadEntryPath"], "preload.js"),
                _ => unreachable!(),
            }
            if host != "codex" {
                assert!(fs::read_to_string(&config).unwrap() == provider_config);
            }
            assert_provider();
            let patched = snapshot_dir_sha256(&target.install_root, false).unwrap();
            assert_ne!(before["resources/app.asar"], patched["resources/app.asar"]);
            if host == "antigravity" {
                assert_eq!(before["Antigravity.exe"], patched["Antigravity.exe"]);
            }
            for name in patched.keys() {
                let content = fs::read(target.install_root.join(name)).unwrap();
                for marker in ["cca://portal", "Fixture Portal", "accounts.example.org"] {
                    assert!(
                        !content
                            .windows(marker.len())
                            .any(|s| s == marker.as_bytes()),
                        "{host}/{name} contains {marker}"
                    );
                }
            }
            if source.is_none() {
                baseline.push(patched);
            } else {
                assert_eq!(
                    patched, baseline[index],
                    "{host} payload differs between flavors"
                );
            }
            invoke(&view, &format!("restore_{host}_localization"), args).unwrap();
            assert_eq!(
                snapshot_dir_sha256(&target.install_root, false).unwrap(),
                before
            );
            assert!(fs::read_to_string(&config).unwrap() == provider_config);
            assert_provider();
        }
        assert!(f.opened.lock().unwrap().is_empty());
        assert!(!f.root.join("downloads").exists());
        assert_eq!(
            confirm(&view, &preview(&view, json!({"kind":"official"}))).unwrap(),
            "Official"
        );
        assert!(fs::read(&auth).unwrap() == f.auth);
        assert!(fs::read_to_string(config).unwrap() == original);
    }
}
