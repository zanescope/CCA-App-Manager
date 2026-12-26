use super::*;
use serde_json::Value;

const SNAPSHOT: &str = include_str!("../../../../../tests/fixtures/portal-official-roundtrip.json");

#[test]
fn legacy_slots_that_captured_user_fields_still_restore_only_managed_changes() {
    for (client, config) in [
        (Client::Codex, "config.toml"),
        (Client::ClaudeDesktop, "claude_desktop_config.json"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        switch_with_entry(&e, &f.home, client, &profile());
        let fixture: Value = serde_json::from_str(SNAPSHOT).unwrap();
        let file = f.home.join(config);
        let auth = f.home.join("auth.json");
        let contents = if client == Client::Codex {
            fs::write(&auth, fixture["auth"].as_str().unwrap()).unwrap();
            fs::read_to_string(&file).unwrap() + fixture["codexToml"].as_str().unwrap()
        } else {
            let mut obj = json_file(&file);
            obj["mcpServers"] = fixture["mcp"].clone();
            serde_json::to_string_pretty(&obj).unwrap()
        };
        fs::write(&file, &contents).unwrap();
        {
            let mut vault = f.vault.0.lock().unwrap();
            let slot = vault
                .iter_mut()
                .find(|(key, _)| key.ends_with("-slot"))
                .unwrap()
                .1;
            let mut value: Value = serde_json::from_slice(slot).unwrap();
            value["applied"][config] = contents.into();
            if client == Client::Codex {
                value["applied"]["auth.json"] = fixture["auth"].clone();
            }
            *slot = serde_json::to_vec(&value).unwrap();
        }
        let preview = e.preview(&f.home, client, official()).unwrap();
        e.confirm(&f.home, client, official(), &preview.confirmation, CLOSED)
            .unwrap();
        let result = fs::read_to_string(&file).unwrap();
        assert!(result.contains("fixture-post-switch-mcp"), "{client:?}");
        if client == Client::Codex {
            assert_eq!(fs::read_to_string(auth).unwrap(), fixture["auth"]);
        }
    }
}

#[test]
fn portal_edit_never_adopts_post_switch_configuration_or_oauth() {
    for (client, dir, config) in [
        (Client::Codex, "connection-codex", "config.toml"),
        (
            Client::ClaudeDesktop,
            "connection-claude-desktop",
            "claude_desktop_config.json",
        ),
        (Client::Antigravity, "connection-antigravity", "config.json"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        switch_with_entry(&e, &f.home, client, &profile());
        let fixture: Value = serde_json::from_str(SNAPSHOT).unwrap();
        let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
        let path = root.join(dir).join("current.json");
        let mut expected = fixture["current"].clone();
        expected["provider"] = json_file(&path)["provider"].clone();
        assert_eq!(json_file(&path), expected);
        fs::write(&path, serde_json::to_vec_pretty(&expected).unwrap()).unwrap();
        let file = f.home.join(config);
        let auth = f.home.join("auth.json");
        if client == Client::Codex {
            let mut cfg = fs::read_to_string(&file).unwrap();
            cfg.push_str(fixture["codexToml"].as_str().unwrap());
            fs::write(&file, cfg).unwrap();
            fs::write(&auth, fixture["auth"].as_str().unwrap()).unwrap();
        } else {
            let mut cfg = json_file(&file);
            cfg["mcpServers"] = fixture["mcp"].clone();
            cfg["plugins"] = fixture["plugins"].clone();
            fs::write(&file, serde_json::to_vec_pretty(&cfg).unwrap()).unwrap();
        }
        let target = e.portal_key_target(&f.home, client).unwrap();
        let updated = ProviderProfile {
            model: "rotation-model".into(),
            ..profile()
        };
        e.apply_portal_key(&f.home, client, &target, &updated, "rotation-key")
            .unwrap();
        let contains_extra = {
            let vault = f.vault.0.lock().unwrap();
            let slot = vault
                .iter()
                .find(|(key, _)| key.ends_with("-slot"))
                .unwrap()
                .1;
            let data: Value = serde_json::from_slice(slot).unwrap();
            data["applied"].to_string().contains("fixture-post-switch-")
        };
        let preview = e.preview(&f.home, client, official()).unwrap();
        assert_eq!(
            e.confirm(&f.home, client, official(), &preview.confirmation, CLOSED)
                .unwrap(),
            Slot::Official
        );
        let current = fs::read_to_string(&file).unwrap();
        assert!(current.contains("fixture-post-switch-mcp"), "{client:?}");
        if client == Client::Codex {
            assert!(current.contains("trust_level = 'trusted'"));
            assert_eq!(fs::read_to_string(&auth).unwrap(), fixture["auth"]);
        } else {
            assert_eq!(json_file(&file)["plugins"], fixture["plugins"]);
            assert_eq!(json_file(&file)["mcpServers"], fixture["mcp"]);
        }
        assert!(!contains_extra, "{client:?} captured user fields");
    }
}
