use connections::history::{
    apply, prepare, preview, rollback, HistoryError, HistoryOrigin, HistoryPlan,
};
use rusqlite::{params, Connection};
use std::{
    fs,
    path::{Path, PathBuf},
};

const OFFICIAL: &str = "openai";
const API: &str = "cca_gateway";
const EVENTS: &[u8] =
    b"{\"type\":\"response_item\",\"payload\":\"existing chat\"}\r\n{\"newline\":\"preserve\"}\n";
const LONG_HEADER: &str = r#"{ "timestamp":"t", "type":"session_meta","payload": { "unknown":{"kind":"openai","other":[1,2]}, "model_provider" : "op\u0065nai", "id" : "original", "cwd":"C:\\project" } }"#;

fn file(home: &Path, rel: &str, header: &str) -> PathBuf {
    let p = home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut bytes = header.as_bytes().to_vec();
    bytes.extend_from_slice(b"\r\n");
    bytes.extend_from_slice(EVENTS);
    fs::write(&p, bytes).unwrap();
    p
}
fn basic(id: &str, provider: Option<&str>) -> String {
    let provider = provider
        .map(|token| format!(", \"model_provider\" : {token}"))
        .unwrap_or_default();
    format!(r#"{{"type":"session_meta","payload":{{ "id":"{id}"{provider}, "unknown":42}}}}"#)
}
fn db_at(path: &Path) -> Connection {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = Connection::open(path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        CREATE TABLE threads(id TEXT PRIMARY KEY, model_provider TEXT, rollout_path TEXT, has_user_event INTEGER, title TEXT);
        CREATE TABLE events(thread TEXT,body BLOB);
        INSERT INTO events VALUES('original',x'00ff05');").unwrap();
    for (id, provider) in [
        ("original", Some(OFFICIAL)),
        ("omitted", None),
        ("already", Some(API)),
        ("foreign", Some("other")),
    ] {
        db.execute(
            "INSERT INTO threads VALUES(?1,?2,?3,1,'original title')",
            params![id, provider, r"\\?\C:\test\sessions\rollout.jsonl"],
        )
        .unwrap();
    }
    db
}
fn state(db: &Connection, id: &str) -> Option<String> {
    db.query_row(
        "SELECT model_provider FROM threads WHERE id=?1",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}
fn provider(file: &Path) -> Option<serde_json::Value> {
    let f = fs::read(file).unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(f.split(|&b| b == b'\n').next().unwrap()).unwrap();
    v["payload"].get("model_provider").cloned()
}

#[test]
fn switching_back_preserves_official_and_new_history_in_wal_both_layouts_and_archived_rollouts() {
    let tmp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap().join("home");
    let live = db_at(&home.join("sqlite/state_5.sqlite"));
    let second = db_at(&home.join("state_5.sqlite"));
    let original = file(&home, "sessions/2026/rollout-a.jsonl", LONG_HEADER);
    let omitted = file(
        &home,
        "archived_sessions/rollout-b.jsonl",
        &basic("omitted", None),
    );
    let null = file(
        &home,
        "sessions/rollout-null.jsonl",
        &basic("null", Some("null")),
    );
    let foreign = file(
        &home,
        "sessions/rollout-other.jsonl",
        &basic("foreign", Some("\"other\"")),
    );
    let protected = file(
        &home,
        "sessions/rollout-already.jsonl",
        &basic("already", Some("\"cca_gateway\"")),
    );
    let originals =
        [&original, &omitted, &null, &foreign, &protected].map(|p| fs::read(p).unwrap());
    let out = tmp.path().join("out");
    let fingerprint = preview(&home, OFFICIAL, API, None).unwrap();
    assert!(!out.exists());
    let (plan, origin) = prepare(&home, &out, OFFICIAL, API, None).unwrap();
    assert_eq!(fingerprint, plan.fingerprint());
    let snapshot = Connection::open(out.join("history/nested.sqlite")).unwrap();
    assert_eq!(state(&snapshot, "original").as_deref(), Some(OFFICIAL));
    assert_eq!(
        snapshot
            .query_row("SELECT body FROM events", [], |r| r.get::<_, Vec<u8>>(0))
            .unwrap(),
        [0, 255, 5]
    );
    let persisted = serde_json::to_string(&plan).unwrap();
    assert!(!persisted.contains("existing chat"));
    let plan: HistoryPlan = serde_json::from_str(&persisted).unwrap();
    apply(&home, &out, &plan).unwrap();
    apply(&home, &out, &plan).unwrap();
    for db in [&live, &second] {
        assert_eq!(state(db, "original").as_deref(), Some(API));
        assert_eq!(state(db, "omitted").as_deref(), Some(API));
        assert_eq!(state(db, "foreign").as_deref(), Some("other"));
    }
    for p in [&original, &omitted, &null] {
        assert_eq!(provider(p).unwrap(), API);
    }
    assert_eq!(fs::read(&foreign).unwrap(), originals[3]);
    live.execute("UPDATE threads SET title='renamed' WHERE id='original'", [])
        .unwrap();
    live.execute(
        "INSERT INTO threads VALUES('new',?1,'new-path',0,'new title')",
        [API],
    )
    .unwrap();
    let new = file(
        &home,
        "sessions/new.jsonl",
        &basic("new", Some("\"cca_gateway\"")),
    );
    let relocated = home.join("archived_sessions/moved.jsonl");
    fs::rename(&original, &relocated).unwrap();
    let extra = b"{\"extra\":\"new user event\"}\n";
    {
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(&relocated)
            .unwrap()
            .write_all(extra)
            .unwrap();
    }
    let origin: HistoryOrigin =
        serde_json::from_slice(&serde_json::to_vec(&origin).unwrap()).unwrap();
    let back = tmp.path().join("back");
    let (return_plan, _) = prepare(&home, &back, API, OFFICIAL, Some(&origin)).unwrap();
    apply(&home, &back, &return_plan).unwrap();
    for db in [&live, &second] {
        assert_eq!(state(db, "original").as_deref(), Some(OFFICIAL));
        assert_eq!(state(db, "omitted"), None);
        assert_eq!(state(db, "already").as_deref(), Some(API));
        assert_eq!(state(db, "foreign").as_deref(), Some("other"));
    }
    let tuple = live
        .query_row(
            "SELECT rollout_path,has_user_event,title FROM threads WHERE id='original'",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u8>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        tuple,
        (
            r"\\?\C:\test\sessions\rollout.jsonl".to_owned(),
            1,
            "renamed".to_owned()
        )
    );
    assert_eq!(state(&live, "new").as_deref(), Some(OFFICIAL));
    assert_eq!(provider(&new).unwrap(), OFFICIAL);
    let mut expected = originals[0].clone();
    expected.extend_from_slice(extra);
    assert_eq!(fs::read(relocated).unwrap(), expected);
    for (path, initial) in [&omitted, &null, &foreign, &protected]
        .into_iter()
        .zip(&originals[1..])
    {
        assert_eq!(&fs::read(path).unwrap(), initial);
    }
}

#[test]
fn changed_provider_is_never_overwritten_and_partial_commit_can_rollback_without_replacing_database(
) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let db = db_at(&home.join("state_5.sqlite"));
    let first = file(&home, "sessions/a.jsonl", LONG_HEADER);
    let second = file(
        &home,
        "sessions/b.jsonl",
        &basic("second", Some("\"openai\"")),
    );
    let second_before = fs::read(&second).unwrap();
    let before = fs::read(&first).unwrap();
    let work = tmp.path().join("op");
    let (plan, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    file(
        &home,
        "sessions/b.jsonl",
        &basic("second", Some("\"manually_selected\"")),
    );
    assert!(matches!(
        apply(&home, &work, &plan),
        Err(HistoryError::Conflict)
    ));
    assert_eq!(state(&db, "original").as_deref(), Some(API));
    assert_eq!(provider(&first).unwrap(), API);
    assert_eq!(provider(&second).unwrap(), "manually_selected");
    db.execute("INSERT INTO events VALUES('new',x'42')", [])
        .unwrap();
    fs::write(&second, second_before).unwrap();
    let reloaded = serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
    rollback(&home, &work, &reloaded).unwrap();
    rollback(&home, &work, &reloaded).unwrap();
    assert_eq!(state(&db, "original").as_deref(), Some(OFFICIAL));
    assert_eq!(fs::read(&first).unwrap(), before);
    assert_eq!(
        db.query_row("SELECT body FROM events WHERE thread='new'", [], |r| r
            .get::<_, Vec<u8>>(0))
            .unwrap(),
        [0x42]
    );
}

#[test]
fn missing_and_unrelated_history_need_no_snapshot_and_preview_detects_new_eligible_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    let initial = preview(&home, OFFICIAL, API, None).unwrap();
    assert!(!home.exists());
    let (empty, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    assert_eq!(empty.fingerprint(), initial);
    apply(&home, &work, &empty).unwrap();
    assert!(!work.exists());
    let db = db_at(&home.join("state_5.sqlite"));
    db.execute("UPDATE threads SET model_provider='unrelated'", [])
        .unwrap();
    drop(db);
    assert!(!home.join("state_5.sqlite-shm").exists());
    let (nothing, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    assert!(!work.exists());
    assert!(!home.join("state_5.sqlite-shm").exists());
    file(
        &home,
        "sessions/new.jsonl",
        &basic("new", Some("\"openai\"")),
    );
    assert_ne!(
        nothing.fingerprint(),
        preview(&home, OFFICIAL, API, None).unwrap()
    );
}

#[cfg(windows)]
#[test]
fn long_verbatim_home_and_private_backup_paths_support_wal_and_uri_characters() {
    use rusqlite::OpenFlags;
    let tmp = tempfile::tempdir().unwrap();
    let long = tmp
        .path()
        .join("长 history %20 + #")
        .join("abcdefg".repeat(18))
        .join("vwxyz".repeat(21))
        .join("longpath".repeat(12));
    let home = long.join("client");
    fs::create_dir_all(&home).unwrap();
    let home = fs::canonicalize(home).unwrap();
    let path = home.join("state_5.sqlite");
    fs::write(&path, []).unwrap();
    assert!(path.as_os_str().len() > 300);
    let db = Connection::open_with_flags_and_vfs(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE,
        "win32-longpath",
    )
    .unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; CREATE TABLE threads(id TEXT PRIMARY KEY,model_provider TEXT);
        INSERT INTO threads VALUES('original','openai');",
    )
    .unwrap();
    let work = long.join("private transaction");
    let token = preview(&home, OFFICIAL, API, None).unwrap();
    let (plan, origin) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    assert_eq!(plan.fingerprint(), token);
    assert!(work.join("history/root.sqlite").is_file());
    apply(&home, &work, &plan).unwrap();
    assert_eq!(state(&db, "original").as_deref(), Some(API));
    drop(db);
    let back = long.join("second transaction");
    let (plan, _) = prepare(&home, &back, API, OFFICIAL, Some(&origin)).unwrap();
    apply(&home, &back, &plan).unwrap();
    let db = Connection::open_with_flags_and_vfs(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
        "win32-longpath",
    )
    .unwrap();
    assert_eq!(state(&db, "original").as_deref(), Some(OFFICIAL));
}

#[test]
fn replay_follows_a_single_archived_id_but_rejects_ambiguous_copies_and_reused_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("client");
    let work = tmp.path().join("decision");
    let candidate = file(
        &home,
        "sessions/active.jsonl",
        &basic("original", Some("\"openai\"")),
    );
    let (plan, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    let copy = file(
        &home,
        "archived_sessions/first.jsonl",
        &basic("original", Some("\"openai\"")),
    );
    let second = file(
        &home,
        "archived_sessions/second.jsonl",
        &basic("original", Some("\"openai\"")),
    );
    fs::remove_file(&candidate).unwrap();
    assert!(matches!(
        apply(&home, &work, &plan),
        Err(HistoryError::Conflict)
    ));
    assert_eq!(provider(&copy).unwrap(), OFFICIAL);
    assert_eq!(provider(&second).unwrap(), OFFICIAL);
    fs::remove_file(&second).unwrap();
    file(
        &home,
        "sessions/active.jsonl",
        &basic("different", Some("\"openai\"")),
    );
    assert!(matches!(
        apply(&home, &work, &plan),
        Err(HistoryError::Conflict)
    ));
    assert_eq!(provider(&candidate).unwrap(), OFFICIAL);
    fs::remove_file(&candidate).unwrap();
    apply(&home, &work, &plan).unwrap();
    assert_eq!(provider(&copy).unwrap(), API);
}

#[test]
fn forked_codex_rollout_siblings_sharing_session_id_preview_apply_and_restore_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    let main_rollout = file(
        &home,
        "sessions/2026/12/12/rollout-2026-12-12T21-43-27-01a26a7e.jsonl",
        &basic("01a26a7e", Some("\"openai\"")),
    );
    let forked_rollout = file(
        &home,
        "sessions/2026/12/12/rollout-2026-12-12T21-48-13-01a26a7e_01a26a82.jsonl",
        &basic("01a26a7e", None),
    );
    let main_before = fs::read(&main_rollout).unwrap();
    let forked_before = fs::read(&forked_rollout).unwrap();

    let fp = preview(&home, OFFICIAL, API, None).unwrap();
    let (plan, origin) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    assert_eq!(fp, plan.fingerprint());
    apply(&home, &work, &plan).unwrap();
    assert_eq!(provider(&main_rollout).unwrap(), API);
    assert_eq!(provider(&forked_rollout).unwrap(), API);

    let back = tmp.path().join("back");
    let (return_plan, _) = prepare(&home, &back, API, OFFICIAL, Some(&origin)).unwrap();
    apply(&home, &back, &return_plan).unwrap();
    assert_eq!(fs::read(&main_rollout).unwrap(), main_before);
    assert_eq!(fs::read(&forked_rollout).unwrap(), forked_before);
}
