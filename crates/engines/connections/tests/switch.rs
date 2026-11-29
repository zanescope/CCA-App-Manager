//! Public connection-switch entry points with synthetic client files and an isolated vault.
use connections::{
    profiles::CODEX_PROVIDER_ID, vault::CredentialVault, Client, ConnectionEngine, ConnectionError,
    EndpointPolicy, OfficialProfile, ProviderProfile, SecretBytes, Selection, Slot,
};
use rusqlite::{params, Connection};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};
use tx_engine::{AuditRecord, AuditSink, SharedStateRoot};

const KEY: &str = "synthetic-api-key-not-for-network-use";
const AUTH: &[u8] =
    b"{ \"tokens\" : {\"access_token\":\"initial-synthetic-oauth\"}, \"unknown\": 17 }\r\n";
const REFRESHED: &[u8] =
    b"{ \"tokens\" : {\"refresh_token\":\"refreshed-synthetic-oauth\"}, \"unknown\": [7, 9] }\r\n";
const CONFIG: &[u8] = b"# Keep this comment\r\nmodel = 'subscription-model'\r\n";
const BODY: &[u8] =
    b"{\"type\":\"response_item\",\"payload\":{\"content\":\"hello from fixture\"}}\r\n";
const CLOSED: &dyn Fn() -> Result<(), ConnectionError> = &|| Ok(());

#[derive(Default)]
struct Vault(Mutex<BTreeMap<String, Vec<u8>>>);
impl CredentialVault for Vault {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(SecretBytes::new))
    }
    fn put(&self, id: &str, data: &[u8]) -> Result<(), ConnectionError> {
        self.0.lock().unwrap().insert(id.into(), data.into());
        Ok(())
    }
    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

#[derive(Default)]
struct Audit(RefCell<Vec<AuditRecord>>);
impl AuditSink for Audit {
    fn append_idempotent(&self, record: AuditRecord) -> Result<(), String> {
        let mut records = self.0.borrow_mut();
        if !records
            .iter()
            .any(|r| r.tx_id == record.tx_id && r.action == record.action)
        {
            records.push(record);
        }
        Ok(())
    }
}
fn policy() -> EndpointPolicy {
    EndpointPolicy {
        allow_custom_endpoints: false,
        allowed_hosts: ["gateway.fixture.test".into()].into(),
    }
}
fn profile() -> ProviderProfile {
    ProviderProfile {
        base_url: "https://gateway.fixture.test/v1".into(),
        model: "third-party".into(),
        sonnet_model: None,
        opus_model: None,
        haiku_model: None,
        subagent_model: None,
    }
}
fn official() -> Selection<'static> {
    Selection::Official(OfficialProfile)
}
struct Fixture {
    home: PathBuf,
    shared: SharedStateRoot,
    vault: Vault,
    audit: Audit,
    endpoints: EndpointPolicy,
}
impl Fixture {
    fn at(root: &Path) -> Self {
        // macOS may expose its physical temporary directory through the /var symlink.
        #[cfg(target_os = "macos")]
        let root = root.canonicalize().unwrap();
        Self {
            home: root.join("client"),
            shared: SharedStateRoot::with_base_dir(root.join("state")),
            vault: Vault::default(),
            audit: Audit::default(),
            endpoints: policy(),
        }
    }
    fn engine(&self) -> ConnectionEngine<'_> {
        self.with_policy(&self.endpoints)
    }
    fn with_policy<'a>(&'a self, endpoints: &'a EndpointPolicy) -> ConnectionEngine<'a> {
        ConnectionEngine {
            shared: &self.shared,
            vault: &self.vault,
            audit: &self.audit,
            flavor: "test",
            endpoints,
        }
    }
    fn initialize(&self) {
        fs::create_dir_all(self.home.join("sessions")).unwrap();
        fs::create_dir_all(self.home.join("archived_sessions")).unwrap();
        fs::write(self.home.join("config.toml"), CONFIG).unwrap();
        fs::write(self.home.join("auth.json"), AUTH).unwrap();
        self.db().execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE threads(id TEXT PRIMARY KEY,model_provider TEXT,title TEXT,has_user_event INTEGER);
            INSERT INTO threads VALUES('original','openai','original title',1);").unwrap();
        self.rollout("sessions/original.jsonl", "original", "openai");
    }
    fn rollout(&self, rel: &str, id: &str, provider: &str) -> PathBuf {
        let header = format!(
            r#"{{"type":"session_meta","payload":{{"id":"{id}","model_provider":"{provider}","future":9}}}}"#
        );
        let path = self.home.join(rel);
        fs::write(&path, [header.as_bytes(), b"\r\n", BODY].concat()).unwrap();
        path
    }
    fn db(&self) -> Connection {
        Connection::open(self.home.join("state_5.sqlite")).unwrap()
    }
    fn check_thread(&self, id: &str, provider: &str, title: &str) {
        let result = self
            .db()
            .query_row(
                "SELECT model_provider,title,has_user_event FROM threads WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(result, (provider.into(), title.into(), 1));
    }
    fn select(&self, target: Selection<'_>) -> Slot {
        let engine = self.engine();
        let p = engine.preview(&self.home, Client::Codex, target).unwrap();
        engine
            .confirm(&self.home, Client::Codex, target, &p.confirmation, CLOSED)
            .unwrap()
    }
}
fn assert_file(path: &Path, expected: &[u8]) {
    assert_eq!(fs::read(path).unwrap(), expected);
}
fn assert_jsonl(path: &Path, id: &str, provider: &str) {
    let bytes = fs::read(path).unwrap();
    let first = bytes.iter().position(|&b| b == b'\n').unwrap();
    let meta: serde_json::Value = serde_json::from_slice(&bytes[..first]).unwrap();
    assert_eq!(meta["payload"]["model_provider"], provider);
    assert_eq!(meta["payload"]["id"], id);
    assert_eq!(meta["payload"]["future"], 9);
    assert_eq!(&bytes[first + 1..], BODY);
}

#[test]
fn codex_official_provider_and_saved_provider_preserve_raw_oauth_and_all_chat_records() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let profile = profile();
    let original = f.home.join("sessions/original.jsonl");
    let original_bytes = fs::read(&original).unwrap();
    let target = Selection::Provider(&profile, KEY);
    let engine = f.engine();
    let preview = engine.preview(&f.home, Client::Codex, target).unwrap();
    assert_eq!((preview.from, preview.to), (Slot::Official, Slot::Provider));
    assert!(preview.synchronize_history);
    assert!(!f.shared.base_dir().exists());
    let text = serde_json::to_string(&preview).unwrap();
    assert!(!text.contains(KEY) && !text.contains("initial-synthetic-oauth"));
    assert_eq!(f.select(target), Slot::Provider);
    assert_file(&f.home.join("auth.json"), AUTH);
    assert_jsonl(&original, "original", CODEX_PROVIDER_ID);
    f.check_thread("original", CODEX_PROVIDER_ID, "original title");
    let active = fs::read(f.home.join("config.toml")).unwrap();
    assert!(std::str::from_utf8(&active).unwrap().contains(KEY));

    let db = f.db();
    db.execute(
        "INSERT INTO threads VALUES('new',?1,'API session',1)",
        params![CODEX_PROVIDER_ID],
    )
    .unwrap();
    db.execute("UPDATE threads SET title='renamed' WHERE id='original'", [])
        .unwrap();
    drop(db);
    let archived = f.home.join("archived_sessions/original.jsonl");
    fs::rename(&original, &archived).unwrap();
    let new = f.rollout("archived_sessions/new.jsonl", "new", CODEX_PROVIDER_ID);
    fs::write(f.home.join("auth.json"), REFRESHED).unwrap();
    assert_eq!(f.select(official()), Slot::Official);
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), REFRESHED);
    assert_file(&archived, &original_bytes);
    assert_jsonl(&new, "new", "openai");
    f.check_thread("new", "openai", "API session");
    f.check_thread("original", "openai", "renamed");

    assert_eq!(f.select(Selection::SavedProvider), Slot::Provider);
    assert_file(&f.home.join("config.toml"), &active);
    assert_jsonl(&new, "new", CODEX_PROVIDER_ID);
    f.check_thread("new", CODEX_PROVIDER_ID, "API session");
    // Edit an independent root setting while the provider is active.
    let config_edit = [b"theme = 'dark'\r\n".as_slice(), active.as_slice()].concat();
    fs::write(f.home.join("config.toml"), config_edit).unwrap();
    fs::remove_file(f.home.join("auth.json")).unwrap();
    assert_eq!(f.select(official()), Slot::Official);
    assert_file(&f.home.join("auth.json"), REFRESHED);
    assert_file(
        &f.home.join("config.toml"),
        &[b"theme = 'dark'\r\n".as_slice(), CONFIG].concat(),
    );
    assert_file(&archived, &original_bytes);
    assert_jsonl(&new, "new", "openai");
    let audit = serde_json::to_string(&*f.audit.0.borrow()).unwrap();
    assert!(!audit.contains(KEY) && !audit.contains("synthetic-oauth"));
    assert_eq!(f.vault.0.lock().unwrap().len(), 1);
}

#[test]
fn endpoint_policy_is_enforced_again_at_confirm_but_official_is_always_allowed() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let mut candidate = profile();
    candidate.base_url = "https://gateway.fixture.test.other/v1".into();
    assert!(matches!(
        f.engine()
            .preview(&f.home, Client::Codex, Selection::Provider(&candidate, KEY)),
        Err(ConnectionError::Endpoint)
    ));
    let candidate = profile();
    let third = Selection::Provider(&candidate, KEY);
    let allowed = f.engine().preview(&f.home, Client::Codex, third).unwrap();
    let locked = EndpointPolicy::default();
    let restricted = f.with_policy(&locked);
    assert!(matches!(
        restricted.confirm(&f.home, Client::Codex, third, &allowed.confirmation, CLOSED),
        Err(ConnectionError::Endpoint)
    ));
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_eq!(f.select(third), Slot::Provider);
    let back = restricted
        .preview(&f.home, Client::Codex, official())
        .unwrap();
    assert_eq!(
        restricted
            .confirm(
                &f.home,
                Client::Codex,
                official(),
                &back.confirmation,
                CLOSED
            )
            .unwrap(),
        Slot::Official
    );
    assert_file(&f.home.join("auth.json"), AUTH);
    assert!(matches!(
        restricted.preview(&f.home, Client::Codex, Selection::SavedProvider),
        Err(ConnectionError::Endpoint)
    ));
}

#[test]
fn changed_history_or_config_and_client_reopening_invalidate_confirm() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let candidate = profile();
    let target = Selection::Provider(&candidate, KEY);
    let preview = || engine.preview(&f.home, Client::Codex, target).unwrap();
    let first = preview();
    fs::OpenOptions::new()
        .append(true)
        .open(f.home.join("config.toml"))
        .unwrap()
        .write_all(b"# external edit\r\n")
        .unwrap();
    let confirm = |token: &str, gate: &dyn Fn() -> Result<(), ConnectionError>| {
        engine.confirm(&f.home, Client::Codex, target, token, gate)
    };
    assert!(matches!(
        confirm(&first.confirmation, CLOSED),
        Err(ConnectionError::Conflict)
    ));
    let second = preview();
    let new = f.rollout("sessions/new.jsonl", "new", "openai");
    let new_bytes = fs::read(&new).unwrap();
    assert!(matches!(
        confirm(&second.confirmation, CLOSED),
        Err(ConnectionError::Conflict)
    ));
    let third = preview();
    assert!(matches!(
        confirm(&third.confirmation, &|| Err(ConnectionError::Busy)),
        Err(ConnectionError::Busy)
    ));
    let n = Cell::new(0);
    let last_gate = || {
        n.set(n.get() + 1);
        if n.get() == 2 {
            Err(ConnectionError::Busy)
        } else {
            Ok(())
        }
    };
    assert!(confirm(&third.confirmation, &last_gate).is_err());
    assert_eq!(n.get(), 2);
    assert_file(&new, &new_bytes);
    f.check_thread("original", "openai", "original title");
    assert_eq!(
        engine.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Official
    );
    assert_file(&f.home.join("auth.json"), AUTH);
    assert!(f.vault.0.lock().unwrap().is_empty());
}

// The parent retains a synthetic credential store across the abrupt child exit. Its
// contents travel through a captured pipe, never through a real credential backend.
fn run_until_exit(f: &Fixture, phase: usize) -> ! {
    let candidate = profile();
    let selection = Selection::Provider(&candidate, KEY);
    let engine = f.engine();
    let token = engine
        .preview(&f.home, Client::Codex, selection)
        .unwrap()
        .confirmation;
    let gates = Cell::new(0);
    let gate = || {
        gates.set(gates.get() + 1);
        if gates.get() == phase {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(b"\nFIXTURE_VAULT=").unwrap();
            serde_json::to_writer(&mut stdout, &*f.vault.0.lock().unwrap()).unwrap();
            stdout.write_all(b"\n").unwrap();
            stdout.flush().unwrap();
            std::process::exit(75);
        }
        Ok(())
    };
    let result = engine.confirm(&f.home, Client::Codex, selection, &token, &gate);
    panic!("did not reach planned process-exit boundary: {result:?}")
}

#[test]
fn restart_after_actual_process_exit_obeys_commit_decision_policy_and_preserves_new_data() {
    const TEST: &str =
        "restart_after_actual_process_exit_obeys_commit_decision_policy_and_preserves_new_data";
    const ROOT: &str = "CCA_SYNTHETIC_TEST_SWITCH_PROCESS_ROOT";
    const PHASE: &str = "CCA_SYNTHETIC_TEST_SWITCH_PROCESS_PHASE";
    if let Some(root) = std::env::var_os(ROOT) {
        let f = Fixture::at(Path::new(&root));
        // Only the enclosing test creates a synthetic profile and passes it to this child.
        assert_file(&f.home.join("auth.json"), AUTH);
        run_until_exit(&f, std::env::var(PHASE).unwrap().parse().unwrap());
    }
    for phase in [2, 3] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(ROOT, tmp.path())
            .env(PHASE, phase.to_string())
            .output()
            .unwrap();
        assert_eq!(
            child.status.code(),
            Some(75),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        let stdout = std::str::from_utf8(&child.stdout).unwrap();
        let vault = stdout
            .lines()
            .find_map(|line| line.strip_prefix("FIXTURE_VAULT="))
            .unwrap();
        *f.vault.0.lock().unwrap() = serde_json::from_str(vault).unwrap();
        assert!(matches!(
            f.engine().preview(&f.home, Client::Codex, official()),
            Err(ConnectionError::Pending)
        ));
        assert_file(&f.home.join("config.toml"), CONFIG);
        assert_file(&f.home.join("auth.json"), AUTH);
        f.check_thread("original", "openai", "original title");
        // Session data added after the decision must survive either direction of recovery.
        f.db()
            .execute(
                "UPDATE threads SET title='edited after exit' WHERE id='original'",
                [],
            )
            .unwrap();
        let new = f.rollout("sessions/late.jsonl", "late", "external");
        let late = fs::read(&new).unwrap();
        assert!(matches!(
            f.engine()
                .recover(&f.home, Client::Codex, &|| Err(ConnectionError::Busy)),
            Err(ConnectionError::Busy)
        ));
        let locked = EndpointPolicy::default();
        if phase == 3 {
            assert!(f
                .with_policy(&locked)
                .recover(&f.home, Client::Codex, CLOSED)
                .is_err());
            assert_file(&f.home.join("config.toml"), CONFIG);
            f.check_thread("original", "openai", "edited after exit");
            assert!(matches!(
                f.engine().preview(&f.home, Client::Codex, official()),
                Err(ConnectionError::Pending)
            ));
        }
        let expected = if phase == 2 {
            Slot::Official
        } else {
            Slot::Provider
        };
        for _ in 0..2 {
            assert_eq!(
                f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
                expected
            );
        }
        assert_file(&new, &late);
        assert_file(&f.home.join("auth.json"), AUTH);
        let name = if expected == Slot::Provider {
            CODEX_PROVIDER_ID
        } else {
            "openai"
        };
        assert_jsonl(&f.home.join("sessions/original.jsonl"), "original", name);
        f.check_thread("original", name, "edited after exit");
        if expected == Slot::Provider {
            assert!(fs::read_to_string(f.home.join("config.toml"))
                .unwrap()
                .contains(KEY));
            assert_eq!(f.select(official()), Slot::Official);
            assert_file(&f.home.join("config.toml"), CONFIG);
        } else {
            assert!(f.vault.0.lock().unwrap().is_empty());
        }
    }
}

fn assert_no_secret(bytes: &[u8]) {
    for secret in [KEY, "initial-synthetic-oauth", "refreshed-synthetic-oauth"] {
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
        // ProfileFiles stores raw bytes. A printable JSON number array is reversible too.
        let decimal = secret
            .bytes()
            .map(|b| b.to_string())
            .collect::<Vec<_>>()
            .join(",");
        assert!(!bytes
            .windows(decimal.len())
            .any(|w| w == decimal.as_bytes()));
    }
}

fn check_public_state(dir: &Path) {
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            check_public_state(&path);
        } else {
            assert_no_secret(&fs::read(path).unwrap());
        }
    }
}

#[test]
fn mid_commit_rolls_back_and_post_audit_cleanup_preserves_changes_without_duplicate_records() {
    use tx_engine::CrashPoint;
    for (fault, expected) in [
        (CrashPoint::MidCommittingAfter(1), Slot::Official),
        (CrashPoint::AfterAuditBeforeCleanup, Slot::Provider),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let profile = profile();
        let target = Selection::Provider(&profile, KEY);
        let p = e.preview(&f.home, Client::Codex, target).unwrap();
        let result = tx_engine::fault_injection::with(fault, || {
            e.confirm(&f.home, Client::Codex, target, &p.confirmation, CLOSED)
        });
        assert!(result.is_err());
        check_public_state(f.shared.base_dir());
        let before = fs::read(f.home.join("config.toml")).unwrap();
        if expected == Slot::Official {
            assert_eq!(before, CONFIG);
            assert!(f.audit.0.borrow().is_empty());
        } else {
            assert!(std::str::from_utf8(&before).unwrap().contains(KEY));
            assert_eq!(f.audit.0.borrow().len(), 1);
        }
        fs::write(f.home.join("auth.json"), REFRESHED).unwrap();
        f.db()
            .execute(
                "UPDATE threads SET title='edited before recovery' WHERE id='original'",
                [],
            )
            .unwrap();
        for _ in 0..2 {
            assert_eq!(
                f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
                expected
            );
        }
        assert_eq!(f.audit.0.borrow().len(), 1);
        assert_no_secret(&serde_json::to_vec(&*f.audit.0.borrow()).unwrap());
        assert_file(&f.home.join("config.toml"), &before);
        assert_file(&f.home.join("auth.json"), REFRESHED);
        let provider = if expected == Slot::Official {
            "openai"
        } else {
            CODEX_PROVIDER_ID
        };
        f.check_thread("original", provider, "edited before recovery");
        check_public_state(f.shared.base_dir());
    }
}

#[test]
fn committed_intent_waits_for_external_config_conflict_and_keeps_its_history_and_vault() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let profile = profile();
    let target = Selection::Provider(&profile, KEY);
    let p = e.preview(&f.home, Client::Codex, target).unwrap();
    assert!(!p.fields.is_empty());
    assert_no_secret(&serde_json::to_vec(&p).unwrap());
    let result =
        tx_engine::fault_injection::with(tx_engine::CrashPoint::AfterTerminalBeforeAudit, || {
            e.confirm(&f.home, Client::Codex, target, &p.confirmation, CLOSED)
        });
    assert!(result.is_err());
    let unrelated = b"model_provider = 'hand-edited'\n";
    fs::write(f.home.join("config.toml"), unrelated).unwrap();
    assert!(f.engine().recover(&f.home, Client::Codex, CLOSED).is_err());
    assert_file(&f.home.join("config.toml"), unrelated);
    assert_file(&f.home.join("auth.json"), AUTH);
    f.check_thread("original", "openai", "original title");
    assert!(matches!(
        e.preview(&f.home, Client::Codex, official()),
        Err(ConnectionError::Pending)
    ));
    assert!(!f.vault.0.lock().unwrap().is_empty());
    check_public_state(f.shared.base_dir());
    fs::write(f.home.join("config.toml"), CONFIG).unwrap();
    assert_eq!(
        f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Provider
    );
    assert_eq!(f.select(official()), Slot::Official);
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), AUTH);
    f.check_thread("original", "openai", "original title");
    assert_no_secret(&serde_json::to_vec(&*f.audit.0.borrow()).unwrap());
}

#[test]
fn interrupted_round_trip_includes_late_sessions_preserves_ownership_and_follows_archives() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let profile = profile();
    let target = Selection::Provider(&profile, KEY);
    let interrupt = |selection| {
        let p = e.preview(&f.home, Client::Codex, selection).unwrap();
        assert!(tx_engine::fault_injection::with(
            tx_engine::CrashPoint::AfterTerminalBeforeAudit,
            || e.confirm(&f.home, Client::Codex, selection, &p.confirmation, CLOSED)
        )
        .is_err());
    };
    interrupt(target);
    let db = f.db();
    db.execute(
        "INSERT INTO threads VALUES('late-official',NULL,'official latecomer',1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO threads VALUES('late-protected',?1,'existing API history',1)",
        [CODEX_PROVIDER_ID],
    )
    .unwrap();
    let late = f.home.join("sessions/late-official.jsonl");
    let absent = [
        br#"{"type":"session_meta","payload":{"id":"late-official","future":8}}"#.as_slice(),
        b"\r\n",
        BODY,
    ]
    .concat();
    fs::write(&late, &absent).unwrap();
    let protected = f.rollout(
        "sessions/protected.jsonl",
        "late-protected",
        CODEX_PROVIDER_ID,
    );
    let protected_bytes = fs::read(&protected).unwrap();
    assert_eq!(
        e.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Provider
    );
    f.check_thread("late-official", CODEX_PROVIDER_ID, "official latecomer");
    assert!(fs::read_to_string(&late)
        .unwrap()
        .contains(CODEX_PROVIDER_ID));

    interrupt(official());
    let archived = f.home.join("archived_sessions/moved.jsonl");
    fs::rename(f.home.join("sessions/original.jsonl"), &archived).unwrap();
    let added = f.rollout(
        "archived_sessions/late-api.jsonl",
        "late-api",
        CODEX_PROVIDER_ID,
    );
    db.execute(
        "INSERT INTO threads VALUES('late-api',?1,'API latecomer',1)",
        [CODEX_PROVIDER_ID],
    )
    .unwrap();
    assert_eq!(
        e.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Official
    );
    assert_file(&late, &absent);
    assert_file(&protected, &protected_bytes);
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), AUTH);
    assert_jsonl(&archived, "original", "openai");
    assert_jsonl(&added, "late-api", "openai");
    f.check_thread("late-protected", CODEX_PROVIDER_ID, "existing API history");
    f.check_thread("late-api", "openai", "API latecomer");
    assert_eq!(
        db.query_row(
            "SELECT model_provider FROM threads WHERE id='late-official'",
            [],
            |r| r.get::<_, Option<String>>(0)
        )
        .unwrap(),
        None
    );
}

#[test]
fn official_recovery_preserves_fresh_oauth_or_restores_a_removed_auth_file() {
    let candidate = profile();
    for change in [Some(REFRESHED), None] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        f.select(Selection::Provider(&candidate, KEY));
        let e = f.engine();
        let p = e.preview(&f.home, Client::Codex, official()).unwrap();
        assert!(tx_engine::fault_injection::with(
            tx_engine::CrashPoint::AfterTerminalBeforeAudit,
            || e.confirm(&f.home, Client::Codex, official(), &p.confirmation, CLOSED)
        )
        .is_err());
        let auth = f.home.join("auth.json");
        match change {
            Some(fresh) => fs::write(&auth, fresh).unwrap(),
            None => fs::remove_file(&auth).unwrap(),
        }
        assert_eq!(
            e.recover(&f.home, Client::Codex, CLOSED).unwrap(),
            Slot::Official
        );
        assert_file(&auth, change.unwrap_or(AUTH));
        assert_file(&f.home.join("config.toml"), CONFIG);
        f.check_thread("original", "openai", "original title");
    }
}

fn fixture_file(root: &Path, relative: &str, data: &[u8]) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    path
}
fn json_file(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn claude_code_official_and_saved_provider_preserve_credentials_projects_history_and_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let settings = fixture_file(
        &f.home,
        "settings.json",
        br#"{
      "model":"sonnet","env":{"EDITOR":"vim"},
      "permissions":{"allow":["Read"]},"hooks":{"Stop":[]},"mcpServers":{"mine":{"command":"local"}}
    }"#,
    );
    let oauth=br#"{"claudeAiOauth":{"accessToken":"synthetic-claude-session","refreshToken":"synthetic-claude-refresh","expiresAt":1778000000000,"scopes":["user:inference"]}}"#;
    let credentials = fixture_file(&f.home, ".credentials.json", oauth);
    let chat=br#"{"type":"user","sessionId":"ad59f5e9-c34a-4519-9dfa-1a0fcb233b6b","message":{"role":"user","content":"fixture prompt"}}
"#;
    let project = fixture_file(
        &f.home,
        "projects/example/ad59f5e9-c34a-4519-9dfa-1a0fcb233b6b.jsonl",
        chat,
    );
    let history_line =
        b"{\"display\":\"fixture prompt\",\"project\":\"example\",\"timestamp\":1778000000000}\n";
    let history = fixture_file(&f.home, "history.jsonl", history_line);
    let candidate = profile();
    let target = Selection::Provider(&candidate, KEY);
    let e = f.engine();
    let switch = |selection| {
        let p = e.preview(&f.home, Client::ClaudeCode, selection).unwrap();
        assert!(!p.synchronize_history);
        assert_no_secret(&serde_json::to_vec(&p).unwrap());
        e.confirm(
            &f.home,
            Client::ClaudeCode,
            selection,
            &p.confirmation,
            CLOSED,
        )
        .unwrap()
    };
    assert_eq!(switch(target), Slot::Provider);
    let mut api = json_file(&settings);
    assert_eq!(
        api["env"]["ANTHROPIC_BASE_URL"],
        "https://gateway.fixture.test"
    );
    assert_eq!(api["env"]["ANTHROPIC_AUTH_TOKEN"], KEY);
    assert_eq!(api["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"], "third-party");
    api["env"]["EDITOR"] = "nano".into();
    fs::write(&settings, serde_json::to_vec(&api).unwrap()).unwrap();
    let appended=[chat.as_slice(),b"{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"fixture reply\"}}\n"].concat();
    fs::write(&project, &appended).unwrap();
    for selection in [official(), Selection::SavedProvider, official()] {
        let expected = if matches!(selection, Selection::Official(_)) {
            Slot::Official
        } else {
            Slot::Provider
        };
        assert_eq!(switch(selection), expected);
        let value = json_file(&settings);
        assert_eq!(value["env"]["EDITOR"], "nano");
        assert_eq!(value["hooks"], serde_json::json!({"Stop":[]}));
        assert_eq!(value["permissions"], serde_json::json!({"allow":["Read"]}));
        assert_eq!(value["mcpServers"]["mine"]["command"], "local");
        if expected == Slot::Official {
            assert_eq!(value["model"], "sonnet");
            assert_eq!(value["env"], serde_json::json!({"EDITOR":"nano"}));
        } else {
            assert_eq!(value["env"]["ANTHROPIC_AUTH_TOKEN"], KEY);
        }
        assert_file(&credentials, oauth);
        assert_file(&project, &appended);
        assert_file(&history, history_line);
    }
}

#[test]
fn claude_desktop_switches_only_its_gateway_and_selectors_preserving_cookies_and_session_storage() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let desktop = br#"{ "deploymentMode": "1p", "mcpServers": {"mine":{"command":"local"}} }"#;
    let config = fixture_file(&f.home, "claude_desktop_config.json", desktop);
    let user_id = "0b5b5cca-a0e5-44c4-befc-1a7bbc7e0f8a";
    let meta = fixture_file(
        &f.home,
        "configLibrary/_meta.json",
        &serde_json::to_vec(
            &serde_json::json!({"appliedId":user_id,"entries":[{"id":user_id,"name":"Personal"}]}),
        )
        .unwrap(),
    );
    let user_entry = br#"{ "deploymentMode":"1p","unrelated":true }"#;
    let foreign = fixture_file(
        &f.home,
        &format!("configLibrary/{user_id}.json"),
        user_entry,
    );
    let session_bytes = b"\x03\x10fixture-session-storage-record\0";
    let session = fixture_file(&f.home, "Session Storage/000003.log", session_bytes);
    let old_history = b"{\"id\":\"private-chat\",\"title\":\"Synthetic history\"}\n";
    let history = fixture_file(
        &f.home,
        "local-agent-mode-sessions/session-index.jsonl",
        old_history,
    );
    let cookies = fixture_file(&f.home, "Network/Cookies", &[]);
    let db = Connection::open(&cookies).unwrap();
    db.execute_batch(
        "CREATE TABLE cookies(host_key TEXT,name TEXT,encrypted_value BLOB);
        INSERT INTO cookies VALUES('claude.ai','sessionKey',x'7631300011ff');",
    )
    .unwrap();
    drop(db);
    let cookie_bytes = fs::read(&cookies).unwrap();
    let candidate = profile();
    let e = f.engine();
    let switch = |selection| {
        let p = e
            .preview(&f.home, Client::ClaudeDesktop, selection)
            .unwrap();
        assert!(!p.synchronize_history);
        assert_no_secret(&serde_json::to_vec(&p).unwrap());
        e.confirm(
            &f.home,
            Client::ClaudeDesktop,
            selection,
            &p.confirmation,
            CLOSED,
        )
        .unwrap()
    };
    assert_eq!(switch(Selection::Provider(&candidate, KEY)), Slot::Provider);
    let mut index = json_file(&meta);
    let id = index["appliedId"].as_str().unwrap().to_owned();
    assert_ne!(id, user_id);
    let gateway = f.home.join("configLibrary").join(format!("{id}.json"));
    let mut active = json_file(&gateway);
    assert_eq!(active["inferenceGatewayApiKey"], KEY);
    assert_eq!(
        active["inferenceGatewayBaseUrl"],
        "https://gateway.fixture.test"
    );
    active["inferenceGatewayApiKey"] = "synthetic-client-encrypted-value".into();
    let encrypted = serde_json::to_vec(&active).unwrap();
    fs::write(&gateway, &encrypted).unwrap();
    index["entries"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id":"other-local-entry","name":"Later"}));
    fs::write(&meta, serde_json::to_vec(&index).unwrap()).unwrap();
    for selection in [official(), Selection::SavedProvider, official()] {
        let expected = if matches!(selection, Selection::Official(_)) {
            Slot::Official
        } else {
            Slot::Provider
        };
        assert_eq!(switch(selection), expected);
        let index = json_file(&meta);
        if expected == Slot::Official {
            assert_file(&config, desktop);
            assert_eq!(index["appliedId"], user_id);
        } else {
            assert_eq!(json_file(&config)["deploymentMode"], "3p");
            assert_eq!(index["appliedId"], id);
        }
        assert!(index["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == "other-local-entry"));
        assert_file(&gateway, &encrypted);
        assert_file(&foreign, user_entry);
        assert_file(&session, session_bytes);
        assert_file(&cookies, &cookie_bytes);
        assert_file(&history, old_history);
    }
}
