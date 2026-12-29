use super::*;
use serde_json::Value;

const THREAD: &str = "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0";
const OTHER: &str = "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab1";

#[test]
fn batch_commit_keeps_its_plan_until_audit_and_recovery_complete() {
    struct InterruptedAudit;
    impl AuditSink for InterruptedAudit {
        fn append_idempotent(&self, record: AuditRecord) -> Result<(), String> {
            assert_eq!(record.action, "codex-history-sync");
            Err("fixture audit interrupted".into())
        }
    }
    let (_tmp, f, file) = thread_fixture();
    let interrupted = ConnectionEngine {
        audit: &InterruptedAudit,
        ..f.engine()
    };
    assert!(interrupted.sync_codex_history(&f.home).is_err());
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let state = root.join("connection-codex");
    let marker = state.join("history-sync.json");
    let receipt = json_file(&marker);
    let tx = receipt["tx"].as_str().unwrap();
    let work = state.join("sync-work").join(tx);
    let plan = fs::read(work.join("plan.json")).unwrap();
    assert_eq!(receipt["phase"]["Applying"], tx_engine::sha256_hex(&plan));
    assert!(work.join("history/root.sqlite").is_file());
    assert_jsonl(&file, THREAD, CODEX_PROVIDER_ID);
    assert!(matches!(
        connections::require_no_pending_switch(&root, Client::Codex),
        Err(ConnectionError::Pending)
    ));
    let pending = state.join("thread-sync.json");
    fs::write(&pending, b"{blocked").unwrap();
    assert!(matches!(
        f.engine().recover(&f.home, Client::Codex, CLOSED),
        Err(ConnectionError::Pending)
    ));
    fs::remove_file(pending).unwrap();
    for _ in 0..2 {
        f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap();
        assert!(!work.exists() && !marker.exists());
        assert_eq!(
            f.audit
                .0
                .borrow()
                .iter()
                .filter(|row| row.tx_id.as_deref() == Some(tx))
                .count(),
            1
        );
    }
}

#[test]
fn interrupted_batch_compensation_reverses_metadata_only() {
    let (_tmp, f, file) = thread_fixture();
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let state = root.join("connection-codex");
    let tx = tx_engine::next_tx_id("history-sync");
    let work = state.join("sync-work").join(&tx);
    fs::create_dir_all(&work).unwrap();
    let (plan, _) =
        connections::history::prepare(&f.home, &work, "openai", CODEX_PROVIDER_ID, None).unwrap();
    connections::history::apply(&f.home, &work, &plan).unwrap();
    f.db()
        .execute("UPDATE threads SET title='edited' WHERE id=?1", [THREAD])
        .unwrap();
    let bytes = serde_json::to_vec(&plan).unwrap();
    let marker = state.join("history-sync.json");
    fs::write(work.join("plan.json"), &bytes).unwrap();
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "version":1, "tx":tx, "slot":"Provider",
            "phase":{"RollingBack":tx_engine::sha256_hex(&bytes)}
        }))
        .unwrap(),
    )
    .unwrap();
    f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap();
    f.check_thread(THREAD, "openai", "edited");
    assert_jsonl(&file, THREAD, "openai");
    assert!(!work.exists() && !marker.exists());
}

#[test]
fn interrupted_batch_sync_completes_remaining_headers_and_keeps_appended_turns() {
    let (_tmp, f, file) = thread_fixture();
    let engine = f.engine();
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let state = root.join("connection-codex");
    let tx = tx_engine::next_tx_id("history-sync");
    let work = state.join("sync-work").join(&tx);
    fs::create_dir_all(&work).unwrap();
    let (plan, _) =
        connections::history::prepare(&f.home, &work, "openai", CODEX_PROVIDER_ID, None).unwrap();
    let bytes = serde_json::to_vec(&plan).unwrap();
    let marker = state.join("history-sync.json");
    fs::write(work.join("plan.json"), &bytes).unwrap();
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "version":1, "tx":tx, "slot":"Provider",
            "phase":{"Applying":tx_engine::sha256_hex(&bytes)}
        }))
        .unwrap(),
    )
    .unwrap();
    f.db()
        .execute(
            "UPDATE threads SET model_provider=?1 WHERE model_provider='openai'",
            [CODEX_PROVIDER_ID],
        )
        .unwrap();
    let late = b"{\"type\":\"message\",\"text\":\"late turn\"}\n";
    fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap()
        .write_all(late)
        .unwrap();
    let before = fs::read(&file).unwrap();
    assert!(
        engine
            .status(&f.home, Client::Codex)
            .unwrap()
            .recovery_pending
    );
    assert!(matches!(
        engine.recover_codex_live(&f.home, None),
        Err(ConnectionError::Pending)
    ));
    fs::write(work.join("plan.json"), b"{}").unwrap();
    assert!(engine.recover(&f.home, Client::Codex, CLOSED).is_err());
    assert!(marker.is_file() && work.is_dir());
    assert_eq!(fs::read(&file).unwrap(), before);
    fs::write(work.join("plan.json"), &bytes).unwrap();
    for _ in 0..2 {
        assert_eq!(
            f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
            Slot::Provider
        );
        f.check_thread(THREAD, CODEX_PROVIDER_ID, "one");
        let contents = fs::read(&file).unwrap();
        let first = contents.iter().position(|&b| b == b'\n').unwrap();
        let meta: Value = serde_json::from_slice(&contents[..first]).unwrap();
        assert_eq!(meta["payload"]["id"], THREAD);
        assert_eq!(meta["payload"]["model_provider"], CODEX_PROVIDER_ID);
        assert_eq!(&contents[first + 1..], [BODY, late.as_slice()].concat());
        assert!(!work.exists() && !marker.exists());
    }
}

#[test]
fn interrupted_batch_preparation_and_cleanup_retire_only_their_own_workspace() {
    for phase in ["Preparing", "Finished"] {
        let (_tmp, f, file) = thread_fixture();
        let before = fs::read(&file).unwrap();
        let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
        let state = root.join("connection-codex");
        let tx = tx_engine::next_tx_id("history-sync");
        let work = state.join("sync-work").join(&tx);
        let other = state.join("sync-work/other-owner");
        fs::create_dir_all(work.join("history")).unwrap();
        fs::write(work.join("history/state_5.sqlite"), b"partial snapshot").unwrap();
        fs::write(&other, b"keep").unwrap();
        let marker = state.join("history-sync.json");
        fs::write(
            &marker,
            serde_json::to_vec(&serde_json::json!({
                "version":1,"tx":tx,"phase":phase,"slot":"Provider"
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
            Slot::Provider
        );
        assert!(!work.exists() && !marker.exists());
        assert_eq!(fs::read(&other).unwrap(), b"keep");
        assert_eq!(fs::read(&file).unwrap(), before);
    }
}

fn thread_fixture() -> (tempfile::TempDir, Fixture, PathBuf) {
    let (tmp, f) = configured();
    // Windows runners may expose TEMP via an 8.3 alias. Seed the database
    // from the physical file, as the reader never resolves untrusted DB paths.
    let file = f
        .rollout("sessions/one.jsonl", THREAD, "openai")
        .canonicalize()
        .unwrap();
    let db = f.db();
    db.execute_batch("ALTER TABLE threads ADD COLUMN rollout_path TEXT;")
        .unwrap();
    db.execute(
        "INSERT INTO threads VALUES (?1, 'openai', 'one', 1, ?2)",
        params![THREAD, file.to_str().unwrap()],
    )
    .unwrap();
    let commit = prepare(&f.engine(), &f.home, Slot::Provider);
    app_server_write(&f.home, &commit);
    f.engine().recover_codex_live(&f.home, None).unwrap();
    (tmp, f, file)
}

#[test]
fn sync_thread_only_changes_the_selected_conversation_in_both_directions() {
    let (_tmp, f, file) = thread_fixture();
    let engine = f.engine();
    let db = f.db();
    let custom = f
        .rollout("sessions/custom.jsonl", OTHER, "third-party")
        .canonicalize()
        .unwrap();
    db.execute(
        "INSERT INTO threads VALUES (?1, 'third-party', 'custom', 1, ?2)",
        params![OTHER, custom.to_str().unwrap()],
    )
    .unwrap();
    let before = fs::read(f.home.join("config.toml")).unwrap();
    let sync = |slot| engine.sync_codex_thread(&f.home, THREAD, slot);
    assert!(matches!(
        sync(Slot::Official),
        Err(ConnectionError::Conflict)
    ));
    assert!(matches!(
        engine.sync_codex_thread(&f.home, OTHER, Slot::Provider),
        Err(ConnectionError::Conflict)
    ));
    let result = sync(Slot::Provider).unwrap();
    assert_eq!(result.slot, Slot::Provider);
    assert_eq!(
        (result.migrated_databases, result.migrated_rollouts),
        (1, 1)
    );
    assert_file(&f.home.join("config.toml"), &before);
    f.check_thread(THREAD, CODEX_PROVIDER_ID, "one");
    assert_jsonl(&file, THREAD, CODEX_PROVIDER_ID);
    assert!(matches!(
        sync(Slot::Provider),
        Err(ConnectionError::Conflict)
    ));
    f.check_thread("original", "openai", "original title");
    assert_jsonl(
        &f.home.join("sessions/original.jsonl"),
        "original",
        "openai",
    );

    let back = prepare(&engine, &f.home, Slot::Official);
    assert!(matches!(
        sync(Slot::Provider),
        Err(ConnectionError::Pending)
    ));
    app_server_write(&f.home, &back);
    engine.recover_codex_live(&f.home, None).unwrap();
    assert_eq!(sync(Slot::Official).unwrap().slot, Slot::Official);
    f.check_thread(THREAD, "openai", "one");
    assert_jsonl(&file, THREAD, "openai");
    f.check_thread(OTHER, "third-party", "custom");
    assert_jsonl(&custom, OTHER, "third-party");
    assert_file(&f.home.join("auth.json"), AUTH);
}

#[test]
fn sync_thread_refuses_missing_or_ambiguous_identity_and_conflicting_metadata() {
    let (_tmp, f, file) = thread_fixture();
    let engine = f.engine();
    let refuse = |id| {
        assert!(matches!(
            engine.sync_codex_thread(&f.home, id, Slot::Provider),
            Err(ConnectionError::Conflict)
        ));
        f.check_thread(THREAD, "openai", "one");
        assert_jsonl(&file, THREAD, "openai");
        f.check_thread("original", "openai", "original title");
    };
    for id in ["", "../original", "original", OTHER] {
        refuse(id);
    }
    let branch = f.rollout("archived_sessions/branch.jsonl", THREAD, CODEX_PROVIDER_ID);
    refuse(THREAD);
    assert_jsonl(&branch, THREAD, CODEX_PROVIDER_ID);
    fs::remove_file(branch).unwrap();
    let db = f.db();
    db.execute(
        "UPDATE threads SET rollout_path='sessions/original.jsonl' WHERE id=?1",
        [THREAD],
    )
    .unwrap();
    refuse(THREAD);
    db.execute(
        "UPDATE threads SET rollout_path=?1 WHERE id=?2",
        params![file.to_str().unwrap(), THREAD],
    )
    .unwrap();
    db.execute(
        "UPDATE threads SET model_provider='third-party' WHERE id=?1",
        [THREAD],
    )
    .unwrap();
    assert!(matches!(
        engine.sync_codex_thread(&f.home, THREAD, Slot::Provider),
        Err(ConnectionError::Conflict)
    ));
    f.check_thread(THREAD, "third-party", "one");
    assert_jsonl(&file, THREAD, "openai");
    db.execute(
        "UPDATE threads SET model_provider='openai' WHERE id=?1",
        [THREAD],
    )
    .unwrap();
    fs::create_dir_all(f.home.join("sqlite")).unwrap();
    let duplicate = Connection::open(f.home.join("sqlite/state_5.sqlite")).unwrap();
    duplicate
        .execute_batch("CREATE TABLE threads(id TEXT, model_provider TEXT, rollout_path TEXT);")
        .unwrap();
    duplicate
        .execute(
            "INSERT INTO threads VALUES(?1, 'openai', ?2)",
            params![THREAD, file.to_str().unwrap()],
        )
        .unwrap();
    refuse(THREAD);
}

#[test]
fn sync_thread_does_not_write_when_the_database_is_busy() {
    let (_tmp, f, file) = thread_fixture();
    let db = f.db();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(matches!(
        f.engine()
            .sync_codex_thread(&f.home, THREAD, Slot::Provider),
        Err(ConnectionError::Busy)
    ));
    db.execute_batch("ROLLBACK").unwrap();
    f.check_thread(THREAD, "openai", "one");
    assert_jsonl(&file, THREAD, "openai");
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let work = root.join("connection-codex/sync-work");
    assert!(fs::read_dir(work).unwrap().next().is_none());
}

#[cfg(windows)]
#[test]
fn sync_thread_checks_aliases_for_conflicting_bindings() {
    let (_tmp, f, file) = thread_fixture();
    let db = f.db();
    let canonical = file.to_str().unwrap();
    let ordinary = canonical
        .strip_prefix(r"\\?\")
        .unwrap_or(canonical)
        .replace(r"sessions\", "sessions/")
        .to_ascii_lowercase();
    db.execute(
        "INSERT INTO threads VALUES (?1, 'openai', 'other', 1, ?2)",
        params![OTHER, ordinary],
    )
    .unwrap();
    let sync = || {
        f.engine()
            .sync_codex_thread(&f.home, THREAD, Slot::Provider)
    };
    assert!(matches!(sync(), Err(ConnectionError::Conflict)));
    f.check_thread(THREAD, "openai", "one");
    assert_jsonl(&file, THREAD, "openai");
    db.execute("DELETE FROM threads WHERE id=?1", [OTHER])
        .unwrap();
    db.execute(
        "UPDATE threads SET rollout_path=?1 WHERE id=?2",
        params![ordinary, THREAD],
    )
    .unwrap();
    assert_eq!(sync().unwrap().slot, Slot::Provider);
    assert_jsonl(&file, THREAD, CODEX_PROVIDER_ID);
}

#[cfg(windows)]
#[test]
fn sync_thread_refuses_a_live_writer_but_leaves_unrelated_writers_alone() {
    let (_tmp, f, file) = thread_fixture();
    let other = f.home.join("sessions/original.jsonl");
    let _active = fs::OpenOptions::new().append(true).open(&other).unwrap();
    let writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
    let sync = || {
        f.engine()
            .sync_codex_thread(&f.home, THREAD, Slot::Provider)
    };
    assert!(matches!(sync(), Err(ConnectionError::Busy)));
    f.check_thread(THREAD, "openai", "one");
    drop(writer);
    assert_eq!(sync().unwrap().slot, Slot::Provider);
    assert_jsonl(&file, THREAD, CODEX_PROVIDER_ID);
    assert_jsonl(&other, "original", "openai");
}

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

pub(super) fn app_server_write(home: &Path, commit: &connections::CodexLiveCommit) {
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
            name @ ("model_context_window" | "model_auto_compact_token_limit") => {
                if val.is_null() {
                    config.remove(name);
                } else {
                    config[name] = toml_edit::value(val.as_i64().unwrap());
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

fn rewrite_live_receipt(f: &Fixture, tx: &str, change: impl FnOnce(&mut Value)) -> PathBuf {
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let pending = root.join("connection-codex/pending.json");
    let mut marker = json_file(&pending);
    assert_eq!(marker["tx"], tx);
    let mut vault = f.vault.0.lock().unwrap();
    let bytes = vault
        .iter_mut()
        .find(|(id, _)| id.ends_with("-intent"))
        .unwrap()
        .1;
    let mut payload: Value = serde_json::from_slice(bytes).unwrap();
    change(&mut payload);
    *bytes = serde_json::to_vec(&payload).unwrap();
    marker["live"]["Ready"]["intent_hash"] = tx_engine::sha256_hex(bytes).into();
    fs::write(&pending, serde_json::to_vec(&marker).unwrap()).unwrap();
    pending
}

#[test]
fn codex_context_window_recovers_only_a_matching_route() {
    for applied in [false, true] {
        let (_tmp, f) = configured();
        let file = f.home.join("config.toml");
        let config = format!(
            "model_context_window=512000\r\nmodel_auto_compact_token_limit=460800\r\n{}",
            fs::read_to_string(&file).unwrap()
        );
        fs::write(&file, &config).unwrap();
        let commit = prepare(&f.engine(), &f.home, Slot::Provider);
        let pending = f
            .shared
            .install_dir_for(&f.home)
            .unwrap()
            .1
            .join("connection-codex/pending.json");
        let engine = f.engine();
        if applied {
            app_server_write(&f.home, &commit);
            let applied_config = fs::read_to_string(&file).unwrap();
            let foreign = applied_config.replace(KEY, "another-fixture-key");
            assert_ne!(foreign, applied_config);
            fs::write(&file, &foreign).unwrap();
            assert!(matches!(
                engine.recover_codex_live(&f.home, None),
                Err(ConnectionError::Conflict)
            ));
            assert_file(&file, foreign.as_bytes());
            fs::write(&file, &applied_config).unwrap();
            assert_eq!(
                engine.recover_codex_live(&f.home, None).unwrap(),
                Slot::Provider
            );
            assert_file(&file, applied_config.as_bytes());
        } else {
            assert!(matches!(
                engine.recover_codex_live(&f.home, None),
                Err(ConnectionError::Pending)
            ));
            assert_eq!(
                engine.recover(&f.home, Client::Codex, CLOSED).unwrap(),
                Slot::Official
            );
            assert_file(&file, config.as_bytes());
        }
        assert!(!pending.exists());
    }
}

#[test]
fn codex_context_window_recovery_requires_both_recorded_limits() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let mut explicit = profile();
    explicit.context_window = Some(1_000_000);
    f.select(Selection::Provider(&explicit, KEY));
    f.select(official());
    let engine = f.engine();
    let file = f.home.join("config.toml");
    for slot in [Slot::Provider, Slot::Official] {
        let commit = prepare(&engine, &f.home, slot);
        for side in ["before", "after"] {
            for key in ["model_context_window", "model_auto_compact_token_limit"] {
                let mut recorded = Value::Null;
                let pending = rewrite_live_receipt(&f, &commit.transaction, |payload| {
                    recorded = payload[side].as_object_mut().unwrap().remove(key).unwrap();
                });
                let disk = fs::read(&file).unwrap();
                let marker = fs::read(&pending).unwrap();
                assert!(matches!(
                    engine.recover_codex_live(&f.home, None),
                    Err(ConnectionError::Invalid)
                ));
                assert_eq!(fs::read(&file).unwrap(), disk);
                assert_eq!(fs::read(&pending).unwrap(), marker);
                rewrite_live_receipt(&f, &commit.transaction, |payload| {
                    payload[side][key] = recorded;
                });
            }
        }
        assert!(matches!(
            engine.recover_codex_live(&f.home, None),
            Err(ConnectionError::Pending)
        ));
        app_server_write(&f.home, &commit);
        let original = fs::read_to_string(&file).unwrap();
        let mut changed = original.parse::<toml_edit::DocumentMut>().unwrap();
        changed["model_auto_compact_token_limit"] = toml_edit::value(512000);
        fs::write(&file, changed.to_string()).unwrap();
        assert!(matches!(
            engine.recover_codex_live(&f.home, None),
            Err(ConnectionError::Conflict)
        ));
        fs::write(&file, original).unwrap();
        assert_eq!(engine.recover_codex_live(&f.home, None).unwrap(), slot);
    }
    let returned = fs::read_to_string(&file).unwrap();
    assert!(!returned.contains("model_context_window"));
    assert!(!returned.contains("model_auto_compact_token_limit"));
}

#[test]
fn codex_context_window_records_explicit_absence_and_refuses_drift() {
    let (_tmp, f) = configured();
    let commit = prepare(&f.engine(), &f.home, Slot::Provider);
    {
        let vault = f.vault.0.lock().unwrap();
        let bytes = vault
            .iter()
            .find(|(id, _)| id.ends_with("-intent"))
            .unwrap()
            .1;
        let payload: Value = serde_json::from_slice(bytes).unwrap();
        for side in ["before", "after"] {
            for key in ["model_context_window", "model_auto_compact_token_limit"] {
                assert_eq!(payload[side].get(key), Some(&Value::Null));
            }
        }
    }
    app_server_write(&f.home, &commit);
    let file = f.home.join("config.toml");
    let original = fs::read_to_string(&file).unwrap();
    for key in ["model_context_window", "model_auto_compact_token_limit"] {
        let changed = format!("{key}=512000\n{original}");
        fs::write(&file, &changed).unwrap();
        assert!(matches!(
            f.engine().recover(&f.home, Client::Codex, CLOSED),
            Err(ConnectionError::Conflict)
        ));
        assert_file(&file, changed.as_bytes());
    }
    fs::write(&file, original).unwrap();
    assert_eq!(
        f.engine().recover_codex_live(&f.home, None).unwrap(),
        Slot::Provider
    );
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

    // 1. Hot-switch Official -> Provider inside Codex (stamps the live Codex route, leaves history alone)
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

#[test]
fn batch_recovery_rechecks_host_under_home_lock() {
    let (_tmp, f, file) = thread_fixture();
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let state = root.join("connection-codex");
    let tx = tx_engine::next_tx_id("history-sync");
    let work = state.join("sync-work").join(&tx);
    fs::create_dir_all(&work).unwrap();
    let (plan, _) =
        connections::history::prepare(&f.home, &work, "openai", CODEX_PROVIDER_ID, None).unwrap();
    let bytes = serde_json::to_vec(&plan).unwrap();
    let marker = state.join("history-sync.json");
    fs::write(work.join("plan.json"), &bytes).unwrap();
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "version":1, "tx":tx, "slot":"Provider",
            "phase":{"Applying":tx_engine::sha256_hex(&bytes)}
        }))
        .unwrap(),
    )
    .unwrap();
    let before = fs::read(&file).unwrap();
    let checks = Cell::new(0);
    // Simulate a desktop restart after the unlocked first process check.
    let result = f.engine().recover(&f.home, Client::Codex, &|| {
        let n = checks.get() + 1;
        checks.set(n);
        if n == 1 {
            Ok(())
        } else {
            Err(ConnectionError::Busy)
        }
    });
    assert!(
        matches!(result, Err(ConnectionError::Busy)),
        "checks={}, success={}, changed_header={}, marker_present={}",
        checks.get(),
        result.is_ok(),
        fs::read(&file).unwrap() != before,
        marker.exists()
    );
    f.check_thread(THREAD, "openai", "one");
    assert_jsonl(&file, THREAD, "openai");
    assert!(marker.exists() && work.exists());
    f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap();
    f.check_thread(THREAD, CODEX_PROVIDER_ID, "one");
    assert_jsonl(&file, THREAD, CODEX_PROVIDER_ID);
}
