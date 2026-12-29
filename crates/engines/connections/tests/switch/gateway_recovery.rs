use super::*;
use connections::PortalProbeContext;
use serde_json::json;

#[test]
fn external_gateway_archive_uses_one_nonsecret_slot_and_retains_only_distinct_external_routes() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Antigravity;
    let config = f.home.join("config.json");
    let scope = engine.portal_home_id(&f.home, client).unwrap();
    let slot = format!(
        "external-gateway-{scope}-{}",
        tx_engine::sha256_hex(engine.flavor.as_bytes())
    );
    for id in [0, 1, 2, 3, 4, 5, 2] {
        let outside = json!({"enabled":true, "url":"https://external.example", "wireProtocol":"genai", "apiKey":format!("external-{id}")});
        fs::write(
            &config,
            serde_json::to_vec(&json!({"gateway":outside,"plugins":{"user":true}})).unwrap(),
        )
        .unwrap();
        let user = fs::read(&config).unwrap();
        let p = profile();
        let selection = Selection::Provider(&p, KEY);
        let preview = engine.preview(&f.home, client, selection).unwrap();
        assert_eq!(fs::read(&config).unwrap(), user);
        engine
            .confirm(&f.home, client, selection, &preview.confirmation, CLOSED)
            .unwrap();
        let archive = f
            .vault
            .get(&slot)
            .unwrap()
            .expect("the slot must be derivable before a credential is known");
        let mut changed = p.clone();
        changed.model = "other-model".into();
        select_on(
            &engine,
            &f.home,
            client,
            Selection::Provider(&changed, ROTATED_KEY),
        );
        assert!(f.vault.get(&slot).unwrap().unwrap().as_slice() == archive.as_slice());
        assert_eq!(
            select_on(&engine, &f.home, client, official()),
            Slot::Official
        );
        assert_eq!(json_file(&config)["plugins"]["user"], true);
        assert!(json_file(&config).get("gateway").is_none());
    }
    let before = f.vault.0.lock().unwrap().clone();
    let inspected = f.engine().preserved_external_gateways(&f.home).unwrap();
    let store = f.vault.0.lock().unwrap();
    assert!(*store == before);
    assert_eq!(
        store
            .keys()
            .filter(|name| name.starts_with("external-gateway-"))
            .count(),
        1
    );
    let records: Vec<Value> = serde_json::from_slice(&store[&slot]).unwrap();
    assert_eq!(
        inspected
            .iter()
            .map(|bytes| serde_json::from_slice::<Value>(bytes.as_slice()).unwrap())
            .collect::<Vec<_>>(),
        records
    );
    assert_eq!(records.len(), 5);
    let expected = [2, 5, 4, 3, 1].map(|i| format!("external-{i}"));
    assert_eq!(
        records
            .iter()
            .map(|row| row["apiKey"].as_str().unwrap())
            .collect::<Vec<_>>(),
        expected
    );
}

#[test]
fn native_projection_never_reactivates_a_foreign_or_incomplete_gateway() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    switch_with_entry(&engine, &f.home, Client::Antigravity, &profile());
    engine
        .project_protected_gateway(&f.home, Slot::Provider)
        .unwrap();
    let file = f.home.join("config.json");
    let mut disabled = json_file(&file);
    disabled["gateway"]["enabled"] = false.into();
    for (name, bad) in [
        ("url", json!("https://foreign.example")),
        ("wireProtocol", json!("genai")),
        ("apiKey", json!("external")),
        ("customHeaders", json!({"x-other": "value"})),
        ("proxy", json!("https://foreign.example")),
        ("enabled", json!("false")),
    ] {
        let mut changed = disabled.clone();
        changed["gateway"][name] = bad;
        let bytes = serde_json::to_vec(&changed).unwrap();
        fs::write(&file, &bytes).unwrap();
        assert!(
            engine
                .preview_native_gateway(&f.home, Slot::Provider, |_, _| Ok(()))
                .is_err(),
            "{name}"
        );
        assert!(
            engine
                .project_native_gateway(&f.home, Slot::Provider)
                .is_err(),
            "{name}"
        );
        assert_eq!(fs::read(&file).unwrap(), bytes);
    }
    for bad in [
        "{",
        "[]",
        "{}",
        r#"{"gateway":null}"#,
        r#"{"gateway":{"enabled":true}}"#,
    ] {
        fs::write(&file, bad).unwrap();
        assert!(engine
            .project_native_gateway(&f.home, Slot::Provider)
            .is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), bad);
    }
}

#[test]
fn native_projection_restores_a_hot_switched_protected_route_without_changing_user_data() {
    for sparse in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        let client = Client::Antigravity;
        switch_with_entry(&engine, &f.home, client, &profile());
        let file = f.home.join("config.json");
        let gateway = json_file(&file)["gateway"].clone();
        engine
            .project_protected_gateway(&f.home, Slot::Provider)
            .unwrap();
        let mut config = json_file(&file);
        if sparse {
            config["gateway"] = json!({"enabled": false});
        } else {
            config["gateway"]["enabled"] = false.into();
        }
        config["plugins"] = json!({"personal": true});
        config["models"]["defaultModelId"] = "host-choice".into();
        fs::write(&file, serde_json::to_vec(&config).unwrap()).unwrap();
        let before = fs::read(&file).unwrap();
        let credentials = f.vault.0.lock().unwrap().clone();
        engine
            .preview_native_gateway(&f.home, Slot::Provider, |_, key| {
                assert_eq!(key, KEY);
                Ok(())
            })
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(*f.vault.0.lock().unwrap() == credentials);
        assert!(engine
            .project_verified_native_gateway(&f.home, Slot::Provider, |_, _| Err(
                ConnectionError::Conflict
            ))
            .is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(*f.vault.0.lock().unwrap() == credentials);
        assert!(engine
            .project_protected_gateway(&f.home, Slot::Provider)
            .is_err());
        assert!(engine
            .project_native_gateway(&f.home, Slot::Official)
            .is_err());
        assert_eq!(json_file(&file), config);
        engine
            .project_native_gateway(&f.home, Slot::Provider)
            .unwrap();
        config["gateway"] = gateway;
        assert_eq!(json_file(&file), config);
        engine
            .project_native_gateway(&f.home, Slot::Provider)
            .unwrap();
        assert_eq!(json_file(&file), config);
        assert_eq!(
            select_on(&engine, &f.home, client, official()),
            Slot::Official
        );
        assert_eq!(json_file(&file)["plugins"], config["plugins"]);
        assert!(json_file(&file).get("gateway").is_none());
    }
}

#[test]
fn missing_v3_dormant_proof_is_replaced_only_by_an_explicit_exact_save() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let cfg = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"deploymentMode":"1p","mcpServers":{"mine":{}}}"#,
    );
    let engine = f.engine();
    let p = profile();
    engine.save_provider(&f.home, client, &p, KEY).unwrap();
    let cursor = claude_state(&f).join("current.json");
    let first = fs::read(&cursor).unwrap();
    assert_eq!(json_file(&cursor)["format"], "DesktopOfficialV3");
    let proof = f
        .vault
        .0
        .lock()
        .unwrap()
        .keys()
        .find(|id| id.ends_with("-dormant-gateway"))
        .unwrap()
        .clone();
    f.vault.remove(&proof).unwrap();
    let before = f.vault.0.lock().unwrap().clone();
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let meta = f.home.join("configLibrary/_meta.json");
    assert!(engine
        .preview(&f.home, client, Selection::SavedProvider)
        .is_err());
    assert_eq!(
        engine.status(&f.home, client).unwrap().slot,
        Some(Slot::Official)
    );
    assert_eq!(
        engine.recover(&f.home, client, CLOSED).unwrap(),
        Slot::Official
    );
    assert!(!engine
        .sync_desktop_dormant_provider(&f.home, client)
        .unwrap());
    assert!(*f.vault.0.lock().unwrap() == before);
    for (path, field, value) in [
        (&gateway, "inferenceGatewayApiKey", json!("external")),
        (
            &gateway,
            "inferenceGatewayBaseUrl",
            json!("https://other.example"),
        ),
        (&cfg, "deploymentMode", json!("3p")),
        (&cfg, "mcpServers", json!({"other":{}})),
        (&meta, "appliedId", json!("external")),
    ] {
        let old = fs::read(path).unwrap();
        let mut live = json_file(path);
        live[field] = value;
        let altered = serde_json::to_vec(&live).unwrap();
        fs::write(path, &altered).unwrap();
        assert!(
            engine
                .save_provider(&f.home, client, &p, ROTATED_KEY)
                .is_err(),
            "{field}"
        );
        assert_eq!(fs::read(path).unwrap(), altered);
        assert_eq!(fs::read(&cursor).unwrap(), first);
        assert!(*f.vault.0.lock().unwrap() == before);
        fs::write(path, old).unwrap();
    }
    f.vault.put(&proof, b"{").unwrap();
    assert!(engine
        .save_provider(&f.home, client, &p, ROTATED_KEY)
        .is_err());
    assert_eq!(fs::read(&cursor).unwrap(), first);
    f.vault.remove(&proof).unwrap();
    engine
        .save_provider(&f.home, client, &p, ROTATED_KEY)
        .unwrap();
    assert_ne!(fs::read(&cursor).unwrap(), first);
    assert_eq!(json_file(&cfg)["deploymentMode"], "1p");
    assert_eq!(json_file(&cfg)["mcpServers"], json!({"mine":{}}));
    assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], ROTATED_KEY);
    assert!(!claude_state(&f).join("pending.json").exists());
    assert_eq!(
        select_on(&engine, &f.home, client, Selection::SavedProvider),
        Slot::Provider
    );
}

#[test]
fn gateway_user_catalog_needs_no_receipt_and_survives_key_changes_projection_and_return() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Antigravity;
    switch_with_entry(&engine, &f.home, client, &profile());
    let path = f.home.join("config.json");
    let journal = f.home.join("cca-ag-startup-models.json");
    let mut cfg = json_file(&path);
    let catalog = json!([{"modelId":"external","displayName":"Personal","custom":{"mine":true}}]);
    cfg["models"]["list"] = catalog.clone();
    cfg["plugins"] = json!({"external":true});
    let raw = serde_json::to_vec(&cfg).unwrap();
    fs::write(&path, &raw).unwrap();

    // No authority to delete user data can be inferred from an unrelated file.
    fs::write(&journal, br#"{"version":2,"profile":"foreign"}"#).unwrap();
    assert!(engine.portal_key_target(&f.home, client).is_err());
    assert!(engine
        .project_protected_gateway(&f.home, Slot::Provider)
        .is_err());
    assert!(engine.preview(&f.home, client, official()).is_err());
    assert_eq!(fs::read(&path).unwrap(), raw);
    fs::remove_file(&journal).unwrap();

    let target = engine.portal_key_target(&f.home, client).unwrap();
    assert_eq!(fs::read(&path).unwrap(), raw);
    engine
        .apply_portal_key(&f.home, client, &target, &profile(), ROTATED_KEY)
        .unwrap();
    assert_eq!(json_file(&path)["gateway"]["apiKey"], ROTATED_KEY);
    for protected in [true, false] {
        if protected {
            engine
                .project_protected_gateway(&f.home, Slot::Provider)
                .unwrap();
        } else {
            engine
                .project_native_gateway(&f.home, Slot::Provider)
                .unwrap();
        }
        let current = json_file(&path);
        assert_eq!(current["models"]["list"], catalog);
        assert_eq!(current["plugins"], cfg["plugins"]);
        assert_eq!(current["gateway"]["apiKey"].is_null(), protected);
    }
    assert_eq!(
        select_on(&engine, &f.home, client, official()),
        Slot::Official
    );
    let current = json_file(&path);
    assert_eq!(current["models"]["list"], catalog);
    assert_eq!(current["plugins"], cfg["plugins"]);
    assert!(current.get("gateway").is_none());
    assert!(!journal.exists());
}

#[test]
fn startup_models_recover_only_with_a_matching_receipt_without_preview_writes() {
    for version in [1, 2] {
        check_startup_receipt(version);
    }
}

fn check_startup_receipt(version: u8) {
    for (key_change, host_selected) in [(false, false), (true, false), (false, true), (true, true)]
    {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        let client = Client::Antigravity;
        switch_with_entry(&engine, &f.home, client, &profile());
        let path = f.home.join("config.json");
        let journal = f.home.join("cca-ag-startup-models.json");
        let mut cfg = json_file(&path);
        let previous = if host_selected {
            json!({"defaultModelId":"synthetic-high"})
        } else {
            cfg["models"].clone()
        };
        cfg["plugins"] = json!({"external":true});
        cfg["models"] = json!({"defaultModelId":"synthetic-high","list":[{"modelId":"synthetic-high","displayName":"Synthetic (High)","thinkingBudget":24576}]});
        let bytes = serde_json::to_vec(&cfg).unwrap();
        fs::write(&path, &bytes).unwrap();
        let mut canonical = cfg["models"].clone();
        canonical.sort_all_objects();
        let hash = |value: &Value| tx_engine::sha256_hex(&serde_json::to_vec(value).unwrap());
        let mut proof = json!({
            "version":version,"previous":previous,
            "profile":hash(&json!(path.to_str().unwrap())),
            "installed":hash(&Value::String(serde_json::to_string(&canonical).unwrap()))
        });
        if host_selected {
            proof["binding"] = hash(&json!([
                proof["profile"],
                previous["defaultModelId"],
                proof["installed"]
            ]))
            .into();
        }
        let can_edit = || {
            if key_change {
                engine.portal_key_target(&f.home, client).is_ok()
            } else {
                engine.preview(&f.home, client, official()).is_ok()
            }
        };
        for (field, foreign) in [
            ("version", json!(3)),
            ("profile", json!("different")),
            ("installed", json!("different")),
            ("previous", json!({"defaultModelId":"other"})),
        ] {
            let mut altered = proof.clone();
            altered[field] = foreign;
            fs::write(&journal, serde_json::to_vec(&altered).unwrap()).unwrap();
            assert!(!can_edit(), "{field}");
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        let receipt = serde_json::to_vec(&proof).unwrap();
        fs::write(&journal, &receipt).unwrap();
        assert!(can_edit());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(&journal).unwrap(), receipt);
        if key_change {
            let target = engine.portal_key_target(&f.home, client).unwrap();
            engine
                .apply_portal_key(&f.home, client, &target, &profile(), ROTATED_KEY)
                .unwrap();
            assert_eq!(json_file(&path)["models"], previous);
            assert_eq!(json_file(&path)["gateway"]["apiKey"], ROTATED_KEY);
        } else {
            assert_eq!(
                select_on(&engine, &f.home, client, official()),
                Slot::Official
            );
            assert!(json_file(&path).get("models").is_none());
        }
        assert_eq!(json_file(&path)["plugins"], cfg["plugins"]);
    }
}

struct Fault<'a> {
    vault: &'a Vault,
    marker: PathBuf,
    role: &'static str,
}

impl CredentialVault for Fault<'_> {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        if self.role == "replay"
            && id.ends_with("-intent")
            && self.marker.exists()
            && json_file(&self.marker)["phase"].get("Applying").is_some()
        {
            return Err(ConnectionError::Vault("interrupted after prepare".into()));
        }
        self.vault.get(id)
    }
    fn put(&self, id: &str, bytes: &[u8]) -> Result<(), ConnectionError> {
        if id.ends_with(self.role) {
            return Err(ConnectionError::Vault("fixture vault denied".into()));
        }
        if self.role == "lost-proof" && id.ends_with("-dormant-gateway") {
            return Ok(());
        }
        self.vault.put(id, bytes)
    }
    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        self.vault.remove(id)
    }
}

fn claude_state(f: &Fixture) -> PathBuf {
    f.shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-claude-desktop")
}

#[test]
fn dormant_save_and_migration_verify_vault_before_touching_the_host() {
    for role in ["-dormant-gateway", "-slot", "-intent", "lost-proof"] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        let client = Client::ClaudeDesktop;
        let cfg = fixture_file(
            &f.home,
            "claude_desktop_config.json",
            br#"{"deploymentMode":"1p","mcpServers":{"mine":{}}}"#,
        );
        let original = fs::read(&cfg).unwrap();
        let dir = claude_state(&f);
        let failure = Fault {
            vault: &f.vault,
            marker: dir.join("pending.json"),
            role,
        };
        let broken = ConnectionEngine {
            vault: &failure,
            ..f.engine()
        };
        assert!(
            broken
                .save_provider(&f.home, client, &profile(), KEY)
                .is_err(),
            "{role}"
        );
        assert_eq!(fs::read(&cfg).unwrap(), original);
        assert!(!f.home.join(DESKTOP_GATEWAY).exists() && !dir.join("current.json").exists());
        assert!(!failure.marker.exists());
        f.engine()
            .save_provider(&f.home, client, &profile(), KEY)
            .unwrap();
        let cursor = dir.join("current.json");
        let mut legacy = json_file(&cursor);
        legacy["format"] = "V1".into();
        fs::write(&cursor, serde_json::to_vec(&legacy).unwrap()).unwrap();
        fs::remove_file(f.home.join(DESKTOP_GATEWAY)).unwrap();
        fs::remove_file(f.home.join("configLibrary/_meta.json")).unwrap();
        assert!(
            broken
                .sync_desktop_dormant_provider(&f.home, client)
                .is_err(),
            "{role}"
        );
        assert_eq!(json_file(&cursor), legacy);
        assert!(!f.home.join(DESKTOP_GATEWAY).exists() && !failure.marker.exists());
        assert!(f
            .engine()
            .sync_desktop_dormant_provider(&f.home, client)
            .unwrap());
    }
}

#[test]
fn dormant_replay_refuses_unrelated_edits_then_resumes_exact_preimages() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let cfg = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"deploymentMode":"1p","mcpServers":{"mine":{}}}"#,
    );
    let dir = claude_state(&f);
    let marker = dir.join("pending.json");
    f.engine()
        .save_provider(&f.home, client, &profile(), KEY)
        .unwrap();
    let before = fs::read(&cfg).unwrap();
    let old = fs::read(dir.join("current.json")).unwrap();
    let fault = Fault {
        vault: &f.vault,
        marker: marker.clone(),
        role: "replay",
    };
    let broken = ConnectionEngine {
        vault: &fault,
        ..f.engine()
    };
    assert!(broken
        .save_provider_with_entry(
            &f.home,
            client,
            &profile(),
            ROTATED_KEY,
            Some(connections::ProfileEntry {
                id: None,
                name: Some("next")
            })
        )
        .is_err());
    assert_eq!(fs::read(dir.join("current.json")).unwrap(), old);
    assert_eq!(
        json_file(&f.home.join(DESKTOP_GATEWAY))["inferenceGatewayApiKey"],
        KEY
    );
    assert!(f.engine().status(&f.home, client).unwrap().recovery_pending);
    let raw = fs::read_to_string(&marker).unwrap();
    assert!(!raw.contains(KEY) && !raw.contains(ROTATED_KEY) && !raw.contains("mine"));
    let changed = br#"{"deploymentMode":"1p","mcpServers":{"external":{}}}"#;
    fs::write(&cfg, changed).unwrap();
    assert!(f.engine().recover(&f.home, client, CLOSED).is_err());
    assert_eq!(fs::read(&cfg).unwrap(), changed);
    assert!(marker.exists());
    fs::write(&cfg, before).unwrap();
    // Simulate a crash after the gateway file was installed but before
    // current.json and the profile library were published.
    let revision = json_file(&marker)["tx"].as_str().unwrap().to_owned();
    let staged = f
        .vault
        .0
        .lock()
        .unwrap()
        .iter()
        .find(|(id, _)| id.ends_with(&format!("-{revision}-slot")))
        .map(|(_, bytes)| serde_json::from_slice::<Value>(bytes).unwrap())
        .unwrap();
    fs::write(
        f.home.join(DESKTOP_GATEWAY),
        staged["applied"][DESKTOP_GATEWAY].as_str().unwrap(),
    )
    .unwrap();
    f.vault.1.lock().unwrap().fail_publish = true;
    assert!(f.engine().recover(&f.home, client, CLOSED).is_err());
    assert_eq!(json_file(&dir.join("current.json"))["provider"], revision);
    assert!(marker.exists());
    assert_eq!(
        f.vault
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|name| name.ends_with("-slot"))
            .count(),
        2
    );
    assert_eq!(
        f.engine().recover(&f.home, client, CLOSED).unwrap(),
        Slot::Official
    );
    assert_eq!(
        json_file(&f.home.join(DESKTOP_GATEWAY))["inferenceGatewayApiKey"],
        ROTATED_KEY
    );
    assert_eq!(json_file(&cfg)["mcpServers"]["mine"], json!({}));
    assert!(f
        .engine()
        .list_provider_profiles(&f.home, client)
        .unwrap()
        .iter()
        .any(|row| row.name == "next"));
    assert!(!marker.exists());
    assert_eq!(
        f.vault
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|name| name.ends_with("-slot"))
            .count(),
        1
    );
}

#[test]
fn gateway_probe_checks_protocol_and_headers_on_a_shared_nonroot_path() {
    for protocol in ["genai", "openai"] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        let client = Client::Antigravity;
        let mut p = profile();
        p.base_url = "https://gateway.fixture.test/tenant".into();
        p.wire_protocol = Some(protocol.into());
        switch_with_entry(&engine, &f.home, client, &p);
        let probe = || {
            engine
                .portal_probe_context(&f.home, client, &["https://gateway.fixture.test/balance"])
                .unwrap()
        };
        assert!(matches!(probe(), PortalProbeContext::Ready(_)));
        let path = f.home.join("config.json");
        let original = json_file(&path);
        for (field, value) in [
            (
                "wireProtocol",
                json!(if protocol == "genai" {
                    "openai"
                } else {
                    "genai"
                }),
            ),
            ("wireProtocol", json!("unknown")),
            ("wireProtocol", json!(false)),
            ("customHeaders", json!({"x-api-key":"other"})),
            ("customHeaders", json!(["unknown"])),
        ] {
            let mut changed = original.clone();
            changed["gateway"][field] = value;
            fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
            assert!(
                matches!(probe(), PortalProbeContext::Unavailable),
                "{protocol} {field}"
            );
        }
    }
}
