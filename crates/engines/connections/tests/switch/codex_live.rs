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

pub(super) fn prepare(
    engine: &ConnectionEngine<'_>,
    home: &Path,
    to: Slot,
) -> connections::CodexLiveCommit {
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

#[test]
fn workbench_offline_switch_migrates_bidirectionally_even_after_live_hot_switch() {
    let (_tmp, fixture) = configured();
    let home = &fixture.home;
    let engine = fixture.engine();

    // 1. Hot-switch Official -> Provider inside Codex (stamps CodexLiveV4, leaves history alone)
    let commit = prepare(&engine, home, Slot::Provider);
    app_server_write(home, &commit);
    assert_eq!(
        engine
            .recover_codex_live(home, Some(&commit.transaction))
            .unwrap(),
        Slot::Provider
    );

    // 2. While on gateway, user creates a new gateway conversation
    fixture
        .db()
        .execute(
            "INSERT INTO threads VALUES ('gateway-live',?1,'gateway live chat',1)",
            [CODEX_PROVIDER_ID],
        )
        .unwrap();
    let live_rollout = fixture.rollout(
        "sessions/gateway-live.jsonl",
        "gateway-live",
        CODEX_PROVIDER_ID,
    );

    // 3. Close Codex and switch back to Official via Workbench -> MUST migrate gateway sessions to openai
    let back_preview = engine.preview(home, Client::Codex, official()).unwrap();
    assert_eq!(
        (back_preview.from, back_preview.to),
        (Slot::Provider, Slot::Official)
    );
    assert!(back_preview.synchronize_history);
    assert_eq!(
        engine
            .confirm(
                home,
                Client::Codex,
                official(),
                &back_preview.confirmation,
                CLOSED
            )
            .unwrap(),
        Slot::Official
    );
    fixture.check_thread("original", "openai", "original title");
    fixture.check_thread("gateway-live", "openai", "gateway live chat");
    assert_jsonl(&live_rollout, "gateway-live", "openai");

    // 4. Next cycle: Workbench full switch Official -> Provider migrates all openai threads to gateway
    let fwd_preview = engine
        .preview(home, Client::Codex, Selection::SavedProvider)
        .unwrap();
    assert!(fwd_preview.synchronize_history);
    assert_eq!(
        engine
            .confirm(
                home,
                Client::Codex,
                Selection::SavedProvider,
                &fwd_preview.confirmation,
                CLOSED
            )
            .unwrap(),
        Slot::Provider
    );
    fixture.check_thread("original", CODEX_PROVIDER_ID, "original title");
    fixture.check_thread("gateway-live", CODEX_PROVIDER_ID, "gateway live chat");
    assert_jsonl(&live_rollout, "gateway-live", CODEX_PROVIDER_ID);

    // 5. User creates another session while on gateway, then 5h later switches back to Official
    fixture
        .db()
        .execute(
            "INSERT INTO threads VALUES ('gateway-full',?1,'gateway full chat',1)",
            [CODEX_PROVIDER_ID],
        )
        .unwrap();
    let full_rollout = fixture.rollout(
        "sessions/gateway-full.jsonl",
        "gateway-full",
        CODEX_PROVIDER_ID,
    );
    let back2 = engine.preview(home, Client::Codex, official()).unwrap();
    assert!(back2.synchronize_history);
    assert_eq!(
        engine
            .confirm(home, Client::Codex, official(), &back2.confirmation, CLOSED)
            .unwrap(),
        Slot::Official
    );
    fixture.check_thread("original", "openai", "original title");
    fixture.check_thread("gateway-live", "openai", "gateway live chat");
    fixture.check_thread("gateway-full", "openai", "gateway full chat");
    assert_jsonl(&live_rollout, "gateway-live", "openai");
    assert_jsonl(&full_rollout, "gateway-full", "openai");
}

#[test]
fn codex_live_return_to_official_succeeds_after_in_app_model_change() {
    let (_tmp, fixture) = configured();
    let home = &fixture.home;
    let engine = fixture.engine();

    let to_provider = prepare(&engine, home, Slot::Provider);
    app_server_write(home, &to_provider);
    assert_eq!(
        engine
            .recover_codex_live(home, Some(&to_provider.transaction))
            .unwrap(),
        Slot::Provider
    );

    // Simulate user picking a different model inside Codex Desktop (e.g. gpt-6.3-astra)
    let config_path = home.join("config.toml");
    let live_cfg = fs::read_to_string(&config_path).unwrap();
    let updated_cfg = live_cfg.replace("third-party", "gpt-6.3-astra");
    assert_ne!(live_cfg, updated_cfg);
    fs::write(&config_path, updated_cfg).unwrap();

    // Returning to Official via live switch must NOT fail with Conflict ("stale")
    let to_official = prepare(&engine, home, Slot::Official);
    app_server_write(home, &to_official);
    assert_eq!(
        engine
            .recover_codex_live(home, Some(&to_official.transaction))
            .unwrap(),
        Slot::Official
    );
    let final_cfg = fs::read_to_string(&config_path).unwrap();
    assert!(!final_cfg.contains("cca_managed"));
    assert!(!final_cfg.contains("gpt-6.3-astra"));
}

#[test]
fn codex_history_summary_and_sync_align_all_sessions_bidirectionally() {
    let (_tmp, fixture) = configured();
    let home = &fixture.home;
    let engine = fixture.engine();

    // Seed two official sessions + one custom-provider session (untouched)
    fixture
        .db()
        .execute(
            "INSERT INTO threads VALUES ('official-1','openai','chat 1',1)",
            [],
        )
        .unwrap();
    let r1 = fixture.rollout("sessions/official-1.jsonl", "official-1", "openai");
    fixture
        .db()
        .execute(
            "INSERT INTO threads VALUES ('custom-1','ollama','local',1)",
            [],
        )
        .unwrap();

    // Hot-switch Official -> Provider without migrating history yet
    let to_provider = prepare(&engine, home, Slot::Provider);
    app_server_write(home, &to_provider);
    assert_eq!(
        engine
            .recover_codex_live(home, Some(&to_provider.transaction))
            .unwrap(),
        Slot::Provider
    );

    // Summary must immediately report mismatched official threads (fixture's 'original' + 'official-1')
    let before_sync = engine.codex_history_summary(home).unwrap();
    assert_eq!(before_sync.active_slot, Slot::Provider);
    assert_eq!(before_sync.mismatched_threads, 2);
    assert_eq!(before_sync.matching_threads, 0);

    // On-demand sync aligns all official sessions to cca_managed (and leaves ollama untouched)
    let synced = engine.sync_codex_history(home).unwrap();
    assert_eq!(synced.slot, Slot::Provider);
    assert_eq!(synced.migrated_databases, 2);
    assert_eq!(synced.migrated_rollouts, 2);
    fixture.check_thread("original", CODEX_PROVIDER_ID, "original title");
    fixture.check_thread("official-1", CODEX_PROVIDER_ID, "chat 1");
    fixture.check_thread("custom-1", "ollama", "local");
    assert_jsonl(&r1, "official-1", CODEX_PROVIDER_ID);

    let after_sync = engine.codex_history_summary(home).unwrap();
    assert_eq!(after_sync.mismatched_threads, 0);
    assert_eq!(after_sync.matching_threads, 2);

    // Create a new session while on gateway, then hot-switch back to Official
    fixture
        .db()
        .execute(
            "INSERT INTO threads VALUES ('gateway-2',?1,'chat 2',1)",
            [CODEX_PROVIDER_ID],
        )
        .unwrap();
    let r2 = fixture.rollout("sessions/gateway-2.jsonl", "gateway-2", CODEX_PROVIDER_ID);
    let to_official = prepare(&engine, home, Slot::Official);
    app_server_write(home, &to_official);
    assert_eq!(
        engine
            .recover_codex_live(home, Some(&to_official.transaction))
            .unwrap(),
        Slot::Official
    );

    // All 3 sessions are now mismatched against Official
    let back_summary = engine.codex_history_summary(home).unwrap();
    assert_eq!(back_summary.active_slot, Slot::Official);
    assert_eq!(back_summary.mismatched_threads, 3);

    // On-demand sync moves all 3 back to Official ("openai")
    let synced_back = engine.sync_codex_history(home).unwrap();
    assert_eq!(synced_back.slot, Slot::Official);
    assert_eq!(synced_back.migrated_databases, 3);
    assert_eq!(synced_back.migrated_rollouts, 3);
    fixture.check_thread("original", "openai", "original title");
    fixture.check_thread("official-1", "openai", "chat 1");
    fixture.check_thread("gateway-2", "openai", "chat 2");
    fixture.check_thread("custom-1", "ollama", "local");
    assert_jsonl(&r1, "official-1", "openai");
    assert_jsonl(&r2, "gateway-2", "openai");

    let final_summary = engine.codex_history_summary(home).unwrap();
    assert_eq!(final_summary.mismatched_threads, 0);
    assert_eq!(final_summary.matching_threads, 3);
}
