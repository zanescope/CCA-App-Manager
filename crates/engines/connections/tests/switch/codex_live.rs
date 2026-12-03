use super::*;
use serde_json::Value;

fn configured() -> (tempfile::TempDir, Fixture) {
    let tmp = tempfile::tempdir().unwrap();
    let fixture = Fixture::at(tmp.path());
    fixture.initialize();
    fixture.select(Selection::Provider(&profile(), KEY));
    fixture.select(official());
    (tmp, fixture)
}

fn prepare(engine: &ConnectionEngine<'_>, home: &Path, to: Slot) -> connections::CodexLiveCommit {
    let review = engine.preview_codex_live(home, to).unwrap();
    assert!(!review.synchronize_history);
    assert!(review
        .fields
        .iter()
        .all(|field| field.file == "config.toml"));
    let preview = serde_json::to_string(&review).unwrap();
    assert!(!preview.contains(KEY));
    engine
        .prepare_codex_live(home, to, &review.confirmation)
        .unwrap()
}

fn app_server_write(home: &Path, commit: &connections::CodexLiveCommit) {
    let file = home.join("config.toml");
    let mut config: toml_edit::DocumentMut = fs::read_to_string(&file).unwrap().parse().unwrap();
    let edits = serde_json::to_value(&commit.edits).unwrap();
    for edit in edits.as_array().unwrap() {
        assert_eq!(edit["mergeStrategy"], "replace");
        let val = &edit["value"];
        match edit["keyPath"].as_str().unwrap() {
            name @ ("model_provider" | "model") => {
                if val.is_null() {
                    config.remove(name);
                } else {
                    config[name] = toml_edit::value(val.as_str().unwrap());
                }
            }
            "model_providers.cca_managed" => {
                if val.is_null() {
                    config["model_providers"]
                        .as_table_mut()
                        .unwrap()
                        .remove("cca_managed");
                } else {
                    if !config.contains_key("model_providers") {
                        config["model_providers"] = toml_edit::Item::Table(toml_edit::Table::new());
                    }
                    let mut route = toml_edit::Table::new();
                    for (key, value) in val.as_object().unwrap() {
                        route.insert(
                            key,
                            match value {
                                Value::String(s) => toml_edit::value(s.as_str()),
                                Value::Bool(b) => toml_edit::value(*b),
                                _ => panic!("unexpected edit type"),
                            },
                        );
                    }
                    config["model_providers"]["cca_managed"] = toml_edit::Item::Table(route);
                }
            }
            _ => panic!("unexpected edit path"),
        }
    }
    fs::write(file, config.to_string()).unwrap();
}

#[test]
fn lost_reply_publishes_the_shared_saved_slot_and_leaves_oauth_and_all_history_alone() {
    let (_tmp, fixture) = configured();
    let engine = fixture.engine();
    let home = &fixture.home;
    let live = fixture.rollout("sessions/live.jsonl", "provider", CODEX_PROVIDER_ID);
    let archived = fixture.rollout("archived_sessions/archived.jsonl", "archived", "openai");
    let auth = home.join("auth.json");
    let original = fs::read(home.join("config.toml")).unwrap();
    let commit = prepare(&engine, home, Slot::Provider);
    assert_file(&home.join("config.toml"), &original);
    assert_file(&auth, AUTH);
    assert!(engine.status(home, Client::Codex).unwrap().recovery_pending);
    assert!(matches!(
        engine.recover_codex_live(home, Some(&commit.transaction)),
        Err(ConnectionError::Pending)
    ));

    app_server_write(home, &commit);
    // A different engine invocation sees only the durable App Server effect.
    assert_eq!(
        fixture.engine().recover_codex_live(home, None).unwrap(),
        Slot::Provider
    );
    let status = engine.status(home, Client::Codex).unwrap();
    assert_eq!(status.slot, Some(Slot::Provider));
    assert!(status.has_saved_provider && !status.recovery_pending);
    assert_file(&auth, AUTH);

    // The restricted build still accepts a return to the preserved login.
    let restricted = EndpointPolicy::default();
    let engine = fixture.with_policy(&restricted);
    let review = prepare(&engine, home, Slot::Official);
    fs::write(&auth, REFRESHED).unwrap();
    app_server_write(home, &review);
    assert_eq!(
        engine.recover(home, Client::Codex, CLOSED).unwrap(),
        Slot::Official
    );
    assert_eq!(
        engine.recover_codex_live(home, None).unwrap(),
        Slot::Official
    );
    assert!(matches!(
        engine.preview_codex_live(home, Slot::Provider),
        Err(ConnectionError::Endpoint)
    ));
    assert_file(&auth, REFRESHED);
    assert_jsonl(&live, "provider", CODEX_PROVIDER_ID);
    assert_jsonl(&archived, "archived", "openai");
    assert_jsonl(&home.join("sessions/original.jsonl"), "original", "openai");
    fixture.check_thread("original", "openai", "original title");
    let audit = fixture.audit.0.borrow();
    assert_eq!(
        audit
            .iter()
            .filter(|row| row.action == "codex-live-switch")
            .count(),
        2
    );
    assert!(!serde_json::to_string(&*audit).unwrap().contains(KEY));
}

#[test]
fn stale_preview_and_unapplied_rpc_cannot_publish_or_discard_while_host_is_open() {
    let (_tmp, fixture) = configured();
    let home = &fixture.home;
    let engine = fixture.engine();
    let file = home.join("config.toml");
    let review = engine.preview_codex_live(home, Slot::Provider).unwrap();
    fs::write(
        &file,
        "# external preference\nmodel = 'subscription-model'\n",
    )
    .unwrap();
    assert!(matches!(
        engine.prepare_codex_live(home, Slot::Provider, &review.confirmation),
        Err(ConnectionError::Conflict)
    ));
    assert!(!engine.status(home, Client::Codex).unwrap().recovery_pending);
    let before = fs::read(&file).unwrap();
    prepare(&engine, home, Slot::Provider);
    assert!(matches!(
        engine.recover_codex_live(home, None),
        Err(ConnectionError::Pending)
    ));
    assert!(matches!(
        engine.recover(home, Client::Codex, &|| Err(ConnectionError::Busy)),
        Err(ConnectionError::Busy)
    ));
    assert_file(&file, &before);
    fs::write(&file, "model = 'someone-elses-model'\n").unwrap();
    assert!(matches!(
        engine.recover(home, Client::Codex, CLOSED),
        Err(ConnectionError::Conflict)
    ));
    assert_file(&file, b"model = 'someone-elses-model'\n");
    fs::write(&file, &before).unwrap();
    assert_eq!(
        engine.recover(home, Client::Codex, CLOSED).unwrap(),
        Slot::Official
    );
    assert!(!engine.status(home, Client::Codex).unwrap().recovery_pending);
}

struct CleanupInterrupted<'a>(&'a Vault);
impl CredentialVault for CleanupInterrupted<'_> {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        self.0.get(id)
    }
    fn put(&self, id: &str, data: &[u8]) -> Result<(), ConnectionError> {
        self.0.put(id, data)
    }
    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        self.0.remove(id)?;
        if id.ends_with("-intent") {
            return Err(ConnectionError::Invalid);
        }
        Ok(())
    }
}

#[test]
fn settled_marker_can_finish_cleanup_after_the_protected_intent_is_gone() {
    let (_tmp, fixture) = configured();
    let home = &fixture.home;
    let engine = fixture.engine();
    let commit = prepare(&engine, home, Slot::Provider);
    app_server_write(home, &commit);
    let interrupted = ConnectionEngine {
        vault: &CleanupInterrupted(&fixture.vault),
        ..fixture.engine()
    };
    assert!(interrupted.recover_codex_live(home, None).is_err());
    assert!(engine.status(home, Client::Codex).unwrap().recovery_pending);
    assert_eq!(
        engine.recover_codex_live(home, None).unwrap(),
        Slot::Provider
    );
    assert_eq!(
        fixture
            .audit
            .0
            .borrow()
            .iter()
            .filter(|r| r.action == "codex-live-switch")
            .count(),
        1
    );
    assert!(!engine.status(home, Client::Codex).unwrap().recovery_pending);
    assert!(engine.preview(home, Client::Codex, official()).is_ok());
}
