use super::*;
use serde_json::Value;

#[path = "gateway_recovery.rs"]
mod gateway_recovery;

const SNAPSHOT: &str = include_str!("../../../../../tests/fixtures/portal-official-roundtrip.json");

#[test]
fn last_gateway_removal_is_gated_by_official_and_cannot_resurrect_deleted_credentials() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Antigravity;
    let id = switch_with_entry(&engine, &f.home, client, &profile());
    let clear = |slot| {
        if slot == Slot::Official {
            Ok(())
        } else {
            Err(ConnectionError::Conflict)
        }
    };
    assert!(engine
        .delete_provider_with_cleanup(&f.home, client, &id, clear)
        .is_err());
    assert_eq!(
        engine
            .list_provider_profiles(&f.home, client)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        select_on(&engine, &f.home, client, official()),
        Slot::Official
    );
    engine
        .delete_provider_with_cleanup(&f.home, client, &id, clear)
        .unwrap();
    assert!(!engine.status(&f.home, client).unwrap().has_saved_provider);
    assert!(engine
        .saved_provider_credentials(&f.home, client)
        .unwrap()
        .is_none());
    assert!(engine
        .preview(&f.home, client, Selection::SavedProvider)
        .is_err());
    assert!(!f
        .vault
        .0
        .lock()
        .unwrap()
        .keys()
        .any(|key| key.ends_with("-slot")));
}

#[test]
fn projected_gateway_never_persists_a_second_plaintext_key_and_is_reversible() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Antigravity;
    let path = f.home.join("config.json");
    fs::write(&path, b"{\"plugins\":{\"custom\":true}}").unwrap();
    let p = profile();
    let choice = Selection::Provider(&p, KEY);
    let preview = engine.preview_portal_gateway(&f.home, choice).unwrap();
    engine
        .confirm_portal_gateway(
            &f.home,
            connections::ProfileChoice {
                selection: choice,
                entry: Some(connections::ProfileEntry {
                    id: None,
                    name: None,
                }),
            },
            &preview.confirmation,
            CLOSED,
            CLOSED,
        )
        .unwrap();
    let live = json_file(&path);
    assert!(live["gateway"].get("apiKey").is_none());
    let target = engine.portal_key_target(&f.home, client).unwrap();
    engine
        .apply_portal_key(&f.home, client, &target, &p, "next-key")
        .unwrap();
    assert!(json_file(&path)["gateway"].get("apiKey").is_none());
    engine
        .project_native_gateway(&f.home, Slot::Provider)
        .unwrap();
    assert_eq!(json_file(&path)["gateway"]["apiKey"], "next-key");
    assert_eq!(json_file(&path)["plugins"], live["plugins"]);
    assert_eq!(
        select_on(&engine, &f.home, client, official()),
        Slot::Official
    );
    assert!(!fs::read_to_string(&path).unwrap().contains("next-key"));
}

#[test]
fn portal_key_rotation_keeps_host_selected_official_and_protected_gateway() {
    for removed in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        let client = Client::Antigravity;
        switch_with_entry(&engine, &f.home, client, &profile());
        engine
            .project_protected_gateway(&f.home, Slot::Provider)
            .unwrap();
        let path = f.home.join("config.json");
        let mut live = json_file(&path);
        if removed {
            live.as_object_mut().unwrap().remove("gateway");
        } else {
            live["gateway"]["enabled"] = false.into();
        }
        fs::write(&path, serde_json::to_vec(&live).unwrap()).unwrap();
        let target = engine.portal_key_target(&f.home, client).unwrap();
        assert_eq!(
            engine.portal_home_id(&f.home, client).unwrap(),
            target.home_id()
        );
        live["plugins"] = serde_json::json!({"discovered":true});
        fs::write(&path, serde_json::to_vec(&live).unwrap()).unwrap();
        engine
            .apply_portal_key(&f.home, client, &target, &profile(), ROTATED_KEY)
            .unwrap();
        assert_eq!(json_file(&path), live);
        assert_eq!(
            engine.status(&f.home, client).unwrap().slot,
            Some(Slot::Official)
        );
        assert_eq!(
            engine
                .saved_provider_credentials(&f.home, client)
                .unwrap()
                .unwrap()
                .2
                .as_str(),
            ROTATED_KEY
        );
        assert_eq!(
            select_on(&engine, &f.home, client, official()),
            Slot::Official
        );
        assert_eq!(json_file(&path)["plugins"], live["plugins"]);
    }
}

#[test]
fn portal_rotation_refuses_foreign_gateway_credentials_and_protocol_changes() {
    for protected in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        let client = Client::Antigravity;
        switch_with_entry(&engine, &f.home, client, &profile());
        if protected {
            engine
                .project_protected_gateway(&f.home, Slot::Provider)
                .unwrap();
        }
        let path = f.home.join("config.json");
        let original = json_file(&path);
        for (field, replacement) in [
            ("apiKey", "fixture-foreign-key"),
            ("wireProtocol", "genai"),
            ("url", "https://foreign.example"),
        ] {
            for enabled in [true, false] {
                let mut live = original.clone();
                live["gateway"][field] = replacement.into();
                live["gateway"]["enabled"] = enabled.into();
                fs::write(&path, serde_json::to_vec(&live).unwrap()).unwrap();
                assert!(matches!(
                    engine.portal_key_target(&f.home, client),
                    Err(ConnectionError::Conflict)
                ));
                if enabled {
                    assert_eq!(engine.status(&f.home, client).unwrap().slot, None);
                    assert!(!engine.list_provider_profiles(&f.home, client).unwrap()[0].is_active);
                    assert!(matches!(
                        engine.project_native_gateway(&f.home, Slot::Provider),
                        Err(ConnectionError::Conflict)
                    ));
                }
                assert_eq!(json_file(&path), live);
            }
        }
    }
}

#[test]
fn thread_replay_requires_unique_database_and_rollout_ownership_for_both_entry_points() {
    for live in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let id = "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0";
        let path = f
            .rollout("sessions/one.jsonl", id, "openai")
            .canonicalize()
            .unwrap();
        let db = f.db();
        db.execute_batch("ALTER TABLE threads ADD COLUMN rollout_path TEXT;")
            .unwrap();
        let full = path.to_str().unwrap();
        db.execute(
            "INSERT INTO threads VALUES(?1,'cca_managed','one',1,?2)",
            params![id, full],
        )
        .unwrap();
        let (_, state) = f.shared.install_dir_for(&f.home).unwrap();
        let dir = state.join("connection-codex");
        fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("thread-sync.json");
        let receipt=serde_json::to_vec(&serde_json::json!({
            "version":1,"phase":"header","database":"state_5.sqlite","relative":"sessions/one.jsonl","tag":"history-test",
            "change":{"id":id,"before":"\"openai\"","after":"\"cca_managed\""}
        })).unwrap();
        fs::write(&marker, &receipt).unwrap();
        let original = fs::read(&path).unwrap();
        let recover = || {
            if live {
                f.engine().recover_codex_live(&f.home, None)
            } else {
                f.engine().recover(&f.home, Client::Codex, CLOSED)
            }
        };
        let reject = || {
            assert!(matches!(recover(), Err(ConnectionError::Conflict)));
            assert_eq!(fs::read(&marker).unwrap(), receipt);
            assert_eq!(fs::read(&path).unwrap(), original);
            f.check_thread(id, "cca_managed", "one");
        };
        fs::create_dir_all(f.home.join("sqlite")).unwrap();
        let other = Connection::open(f.home.join("sqlite/state_5.sqlite")).unwrap();
        other
            .execute_batch("CREATE TABLE threads(id TEXT,model_provider TEXT,rollout_path TEXT);")
            .unwrap();
        other
            .execute(
                "INSERT INTO threads VALUES(?1,'openai',?2)",
                params![id, full],
            )
            .unwrap();
        reject();
        other
            .execute("DELETE FROM threads WHERE id=?1", [id])
            .unwrap();
        #[cfg(windows)]
        let alias = full
            .strip_prefix(r"\\?\")
            .unwrap_or(full)
            .replace('\\', "/")
            .to_ascii_lowercase();
        #[cfg(not(windows))]
        let alias = full.to_owned();
        db.execute(
            "INSERT INTO threads VALUES('other','openai','other',1,?1)",
            [&alias],
        )
        .unwrap();
        reject();
        db.execute("DELETE FROM threads WHERE id='other'", [])
            .unwrap();
        other
            .execute("INSERT INTO threads VALUES('other','openai',?1)", [&alias])
            .unwrap();
        reject();
        other
            .execute("DELETE FROM threads WHERE id='other'", [])
            .unwrap();
        let sibling = f.rollout("archived_sessions/branch.jsonl", id, "openai");
        reject();
        fs::remove_file(sibling).unwrap();
        assert_eq!(recover().unwrap(), Slot::Official);
        assert!(!marker.exists());
        assert_jsonl(&path, id, "cca_managed");
    }
}

#[test]
fn codex_live_recovery_settles_interrupted_thread_before_returning_the_active_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let id = "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0";
    let path = f
        .rollout("sessions/one.jsonl", id, "openai")
        .canonicalize()
        .unwrap();
    let db = f.db();
    db.execute_batch("ALTER TABLE threads ADD COLUMN rollout_path TEXT;")
        .unwrap();
    db.execute(
        "INSERT INTO threads VALUES(?1,'cca_managed','one',1,?2)",
        params![id, path.to_str().unwrap()],
    )
    .unwrap();
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let dir = root.join("connection-codex");
    fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("thread-sync.json");
    fs::write(&marker,serde_json::to_vec(&serde_json::json!({
        "version":1,"phase":"header","database":"state_5.sqlite","relative":"sessions/one.jsonl","tag":"history-test",
        "change":{"id":id,"before":"\"openai\"","after":"\"cca_managed\""}
    })).unwrap()).unwrap();
    let late = b"{\"type\":\"message\",\"text\":\"new turn\"}\n";
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(late)
        .unwrap();
    // A legacy or copied state tree can contain another owner's marker at the
    // same time. No caller may reconcile the rollout before checking that gate.
    let untouched = fs::read(&path).unwrap();
    let receipt = fs::read(&marker).unwrap();
    for blocking in [
        root.join("active-shared-tx.json"),
        dir.join("pending.json"),
        dir.join("library-publish.json"),
    ] {
        fs::write(&blocking, b"foreign").unwrap();
        for live in [true, false] {
            let result = if live {
                f.engine().recover_codex_live(&f.home, None)
            } else {
                f.engine().recover(&f.home, Client::Codex, &|| Ok(()))
            };
            assert!(
                matches!(result, Err(ConnectionError::Pending)),
                "{result:?}"
            );
            assert_eq!(fs::read(&path).unwrap(), untouched);
            assert_eq!(fs::read(&marker).unwrap(), receipt);
            assert_eq!(fs::read(&blocking).unwrap(), b"foreign");
            f.check_thread(id, "cca_managed", "one");
        }
        fs::remove_file(blocking).unwrap();
    }
    let orphan = root.join("tx/foreign-writer");
    fs::create_dir_all(&orphan).unwrap();
    for live in [true, false] {
        let result = if live {
            f.engine().recover_codex_live(&f.home, None)
        } else {
            f.engine().recover(&f.home, Client::Codex, &|| Ok(()))
        };
        assert!(
            matches!(result, Err(ConnectionError::Pending)),
            "{result:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), untouched);
        assert_eq!(fs::read(&marker).unwrap(), receipt);
        assert!(orphan.is_dir());
    }
    fs::remove_dir(orphan).unwrap();
    for _ in 0..2 {
        assert_eq!(
            f.engine().recover_codex_live(&f.home, None).unwrap(),
            Slot::Official
        );
        assert!(!marker.exists());
        connections::require_no_pending_switch(&root, Client::Codex).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("\"model_provider\":\"cca_managed\""));
        assert!(bytes.ends_with(late));
        f.check_thread(id, "cca_managed", "one");
    }
}

#[test]
fn interrupted_single_thread_reconciles_the_header_without_losing_later_turns() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let id = "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0";
    let path = f
        .rollout("sessions/one.jsonl", id, CODEX_PROVIDER_ID)
        .canonicalize()
        .unwrap();
    let db = f.db();
    db.execute_batch("ALTER TABLE threads ADD COLUMN rollout_path TEXT;")
        .unwrap();
    db.execute(
        "INSERT INTO threads VALUES(?1,'openai','one',1,?2)",
        params![id, path.to_str().unwrap()],
    )
    .unwrap();
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let dir = root.join("connection-codex");
    fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("thread-sync.json");
    fs::write(&marker,serde_json::to_vec(&serde_json::json!({
        "version":1,"phase":"header","database":"state_5.sqlite","relative":"sessions/one.jsonl","tag":"history-test",
        "change":{"id":id,"before":"\"openai\"","after":"\"cca_managed\""}
    })).unwrap()).unwrap();
    assert!(matches!(
        connections::require_no_pending_switch(&root, Client::Codex),
        Err(ConnectionError::Pending)
    ));
    let late = b"{\"type\":\"message\",\"text\":\"new turn\"}\n";
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(late)
        .unwrap();
    assert_eq!(
        f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Official
    );
    assert!(!marker.exists());
    connections::require_no_pending_switch(&root, Client::Codex).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("\"model_provider\":\"openai\""));
    assert!(bytes.ends_with(late));
    f.check_thread(id, "openai", "one");
}

#[test]
fn observed_slot_detects_live_official_and_refuses_an_external_gateway() {
    for client in [Client::Antigravity, Client::Codex] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        switch_with_entry(&engine, &f.home, client, &profile());
        let config = f.home.join(if client == Client::Codex {
            "config.toml"
        } else {
            "config.json"
        });
        let managed = fs::read_to_string(&config).unwrap();
        fs::write(
            &config,
            managed.replace("gateway.fixture.test", "unmanaged.example"),
        )
        .unwrap();
        assert_eq!(engine.status(&f.home, client).unwrap().slot, None);
        assert!(!engine.list_provider_profiles(&f.home, client).unwrap()[0].is_active);
        if client == Client::Codex {
            fs::write(&config, CONFIG).unwrap();
        } else {
            fs::write(&config, b"{}").unwrap();
        }
        assert_eq!(
            engine.status(&f.home, client).unwrap().slot,
            Some(Slot::Official)
        );
        assert!(!engine.list_provider_profiles(&f.home, client).unwrap()[0].is_active);
    }
}

#[test]
fn antigravity_returns_from_disabled_or_removed_gateway_after_host_edits() {
    for removed in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        let client = Client::Antigravity;
        let path = f.home.join("config.json");
        fs::write(
            &path,
            br#"{"models":{"defaultModelId":"original"},"plugins":{"a":true}}"#,
        )
        .unwrap();
        switch_with_entry(&engine, &f.home, client, &profile());
        let mut live = json_file(&path);
        live["plugins"]["added"] = true.into();
        live["models"]["defaultModelId"] = "user-choice".into();
        if removed {
            live.as_object_mut().unwrap().remove("gateway");
        } else {
            live["gateway"]["enabled"] = false.into();
        }
        fs::write(&path, serde_json::to_vec(&live).unwrap()).unwrap();
        assert_eq!(
            select_on(&engine, &f.home, client, official()),
            Slot::Official
        );
        let restored = json_file(&path);
        assert_eq!(restored["plugins"], live["plugins"]);
        assert_eq!(restored["models"]["defaultModelId"], "original");
        assert!(restored.get("gateway").is_none());
    }
}

#[test]
fn taking_over_an_external_gateway_preserves_a_separate_verified_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Antigravity;
    let path = f.home.join("config.json");
    let before=br#"{"gateway":{"url":"https://external.example","wireProtocol":"genai","enabled":true,"apiKey":"fixture-handwritten-key"},"plugins":{"a":true}}"#;
    fs::write(&path, before).unwrap();
    let profile = profile();
    let choice = Selection::Provider(&profile, KEY);
    let preview = engine.preview(&f.home, client, choice).unwrap();
    assert!(f.vault.0.lock().unwrap().is_empty());
    assert_file(&path, before);
    engine
        .confirm(&f.home, client, choice, &preview.confirmation, CLOSED)
        .unwrap();
    assert!(f
        .vault
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|(id, bytes)| id.contains("external-gateway")
            && String::from_utf8_lossy(bytes).contains("fixture-handwritten-key")));
    assert_eq!(json_file(&path)["gateway"]["apiKey"], KEY);
}

#[test]
fn codex_context_window_interrupted_replacement_uses_the_matching_profile_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let mut first = profile();
    first.context_window = Some(1_000_000);
    committed_provider(&f, Client::Codex, &first, KEY, false);
    let mut next = profile();
    next.base_url.push_str("/next");
    committed_provider(&f, Client::Codex, &next, ROTATED_KEY, true);
    let file = f.home.join("config.toml");
    let previous = fs::read_to_string(&file).unwrap();
    assert!(previous.contains("model_context_window = 1000000"));
    let user_edit = "theme = 'light'\r\n";
    fs::write(&file, format!("{user_edit}{previous}")).unwrap();
    let locked = EndpointPolicy::default();
    assert_eq!(
        select_on(&f.with_policy(&locked), &f.home, Client::Codex, official()),
        Slot::Official
    );
    assert_file(&file, &[user_edit.as_bytes(), CONFIG].concat());
}

fn interrupted_codex_window(managed_after: bool, applied_after: bool, user_limits: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let mut first = profile();
    first.context_window = (!managed_after).then_some(1_000_000);
    let mut next = profile();
    next.context_window = managed_after.then_some(1_000_000);
    committed_provider(&f, Client::Codex, &first, KEY, false);
    committed_provider(&f, Client::Codex, &next, KEY, true);
    let file = f.home.join("config.toml");
    let auth = f.home.join("auth.json");
    let intent: Value = {
        let vault = f.vault.0.lock().unwrap();
        let (_, bytes) = vault
            .iter()
            .find(|(id, _)| id.ends_with("-intent"))
            .unwrap();
        serde_json::from_slice(bytes).unwrap()
    };
    assert_eq!(
        intent["before"]["config.toml"],
        fs::read_to_string(&file).unwrap()
    );
    // A crash can bracket the atomic config write. Use the actual WAL images
    // and keep the live preferences and refreshed credentials independent.
    let side = if applied_after { "after" } else { "before" };
    let image = intent[side]["config.toml"].as_str().unwrap();
    assert_eq!(
        image.contains("model_context_window = 1000000"),
        managed_after == applied_after
    );
    let mcp = "\r\n[mcp_servers.mine]\r\ncommand = 'keep-me'\r\n";
    let edited = format!("{user_limits}theme = 'dark'\r\n{image}{mcp}");
    fs::write(&auth, REFRESHED).unwrap();
    let locked = EndpointPolicy::default();
    let engine = f.with_policy(&locked);
    let foreign = edited.replace(KEY, "foreign-credential");
    fs::write(&file, &foreign).unwrap();
    assert!(engine.preview(&f.home, Client::Codex, official()).is_err());
    assert_file(&file, foreign.as_bytes());
    if managed_after == applied_after {
        let malformed =
            edited.replace("model_context_window = 1000000", "model_context_window = 0");
        fs::write(&file, &malformed).unwrap();
        assert!(engine.preview(&f.home, Client::Codex, official()).is_err());
        assert_file(&file, malformed.as_bytes());
    }
    fs::write(&file, &edited).unwrap();
    assert_eq!(
        select_on(&engine, &f.home, Client::Codex, official()),
        Slot::Official
    );
    let restored = fs::read_to_string(&file).unwrap();
    assert!(restored.contains("theme = 'dark'"));
    assert!(restored.contains("[mcp_servers.mine]\r\ncommand = 'keep-me'"));
    assert!(restored.contains("model = 'subscription-model'"));
    assert!(!restored.contains(CODEX_PROVIDER_ID));
    assert_eq!(
        restored.contains("model_context_window"),
        !user_limits.is_empty()
    );
    assert_eq!(
        restored.contains("model_auto_compact_token_limit"),
        !user_limits.is_empty()
    );
    assert!(restored.starts_with(user_limits));
    assert_file(&auth, REFRESHED);
}

#[test]
fn codex_context_window_interrupted_same_gateway_restores_the_applied_side() {
    for applied_after in [false, true] {
        interrupted_codex_window(applied_after, applied_after, "");
        interrupted_codex_window(!applied_after, applied_after, "");
    }
}

#[test]
fn codex_context_window_interrupted_same_gateway_preserves_new_user_limits() {
    for applied_after in [false, true] {
        interrupted_codex_window(
            !applied_after,
            applied_after,
            "model_context_window = 512000 # mine\r\nmodel_auto_compact_token_limit = 460800\r\n",
        );
    }
}

#[test]
fn codex_context_window_captured_by_a_legacy_slot_is_not_managed() {
    for live in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        switch_with_entry(&e, &f.home, Client::Codex, &profile());
        let file = f.home.join("config.toml");
        let original = fs::read_to_string(&file).unwrap();
        let budgets =
            "model_context_window = 512000 # mine\r\nmodel_auto_compact_token_limit = 460800\r\n";
        let captured = format!("{budgets}{original}");
        {
            let mut vault = f.vault.0.lock().unwrap();
            let slot = vault
                .iter_mut()
                .find(|(key, _)| key.ends_with("-slot"))
                .unwrap()
                .1;
            let mut value: Value = serde_json::from_slice(slot).unwrap();
            assert!(value["profile"].get("context_window").is_none());
            value["applied"]["config.toml"] = captured.clone().into();
            *slot = serde_json::to_vec(&value).unwrap();
        }
        let contents = if live {
            captured.replace("460800", "470000")
        } else {
            captured
        };
        fs::write(&file, &contents).unwrap();
        if live {
            let commit = codex_live::prepare(&e, &f.home, Slot::Official);
            assert!(serde_json::to_value(&commit.edits)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .all(|item| !matches!(
                    item["keyPath"].as_str(),
                    Some("model_context_window" | "model_auto_compact_token_limit")
                )));
            codex_live::app_server_write(&f.home, &commit);
            assert_eq!(e.recover_codex_live(&f.home, None).unwrap(), Slot::Official);
        } else {
            assert_eq!(f.select(official()), Slot::Official);
        }
        let restored = fs::read_to_string(&file).unwrap();
        assert!(restored.contains("model_context_window = 512000 # mine"));
        assert!(restored.contains(if live {
            "model_auto_compact_token_limit = 470000"
        } else {
            "model_auto_compact_token_limit = 460800"
        }));
    }
}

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
