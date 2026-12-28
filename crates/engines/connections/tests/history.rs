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

#[cfg(unix)]
#[test]
fn linked_archive_is_rejected_before_creating_database_snapshots() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let home = root.join("home");
    let work = root.join("work");
    let db = db_at(&home.join("state_5.sqlite"));
    let external = file(&root, "external/old.jsonl", LONG_HEADER);
    let before = fs::read(&external).unwrap();
    std::os::unix::fs::symlink(root.join("external"), home.join("archived_sessions")).unwrap();

    assert!(matches!(
        preview(&home, OFFICIAL, API, None),
        Err(HistoryError::UnsafePath)
    ));
    assert!(matches!(
        prepare(&home, &work, OFFICIAL, API, None),
        Err(HistoryError::UnsafePath)
    ));
    assert_eq!(state(&db, "original").as_deref(), Some(OFFICIAL));
    assert_eq!(fs::read(external).unwrap(), before);
    assert!(!work.join("history/root.sqlite").exists());
}

#[cfg(unix)]
#[test]
fn linked_archive_after_prepare_cannot_partially_switch_history() {
    for has_archive in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let home = root.join("home");
        let work = root.join("work");
        let db = db_at(&home.join("state_5.sqlite"));
        let live = file(&home, "sessions/live.jsonl", LONG_HEADER);
        let before = fs::read(&live).unwrap();
        let archive = home.join("archived_sessions");
        let outside = root.join("other");
        if has_archive {
            file(&archive, "old.jsonl", &basic("omitted", None));
        }
        let (plan, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
        if has_archive {
            fs::rename(&archive, &outside).unwrap();
        } else {
            file(&outside, "old.jsonl", LONG_HEADER);
        }
        let archived = outside.join("old.jsonl");
        let old = fs::read(&archived).unwrap();
        std::os::unix::fs::symlink(&outside, &archive).unwrap();
        let outcome = apply(&home, &work, &plan);
        assert_eq!(state(&db, "original").as_deref(), Some(OFFICIAL));
        assert_eq!(state(&db, "omitted"), None);
        assert_eq!(fs::read(&live).unwrap(), before);
        assert_eq!(fs::read(&archived).unwrap(), old);
        assert!(matches!(outcome, Err(HistoryError::UnsafePath)));
        fs::remove_file(&archive).unwrap();
        if has_archive {
            fs::rename(&outside, &archive).unwrap();
        }
        apply(&home, &work, &plan).unwrap();
        assert_eq!(state(&db, "original").as_deref(), Some(API));
        rollback(&home, &work, &plan).unwrap();
        assert_eq!(state(&db, "original").as_deref(), Some(OFFICIAL));
        assert_eq!(fs::read(live).unwrap(), before);
        if has_archive {
            assert_eq!(fs::read(archive.join("old.jsonl")).unwrap(), old);
        }
    }
}

#[cfg(unix)]
#[test]
fn linked_history_descendant_stops_writes_but_does_not_block_database_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let home = root.join("home");
    let work = root.join("work");
    let db = db_at(&home.join("state_5.sqlite"));
    let earlier = file(
        &home,
        "archived_sessions/old.jsonl",
        &basic("omitted", None),
    );
    let before = fs::read(&earlier).unwrap();
    let dir = home.join("sessions/subdir");
    let outside = root.join("external");
    let active = file(&dir, "live.jsonl", LONG_HEADER);
    let original = fs::read(&active).unwrap();
    let (plan, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    fs::rename(&dir, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &dir).unwrap();
    assert!(matches!(
        apply(&home, &work, &plan),
        Err(HistoryError::UnsafePath)
    ));
    assert_eq!(state(&db, "original").as_deref(), Some(OFFICIAL));
    assert_eq!(fs::read(&earlier).unwrap(), before);

    // Stand in for a previous writer interrupted after updating only the database.
    db.execute(
        "UPDATE threads SET model_provider=?1 WHERE id='original'",
        [API],
    )
    .unwrap();
    assert!(matches!(
        rollback(&home, &work, &plan),
        Err(HistoryError::UnsafePath)
    ));
    assert_eq!(state(&db, "original").as_deref(), Some(OFFICIAL));
    assert_eq!(fs::read(outside.join("live.jsonl")).unwrap(), original);
    fs::remove_file(dir.as_path()).unwrap();
    fs::rename(outside, dir).unwrap();
    rollback(&home, &work, &plan).unwrap();
    assert_eq!(fs::read(active).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn linked_second_database_sidecar_stops_db_only_plan_before_first_write() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let home = root.join("home");
    let work = root.join("work");
    let first = db_at(&home.join("sqlite/state_5.sqlite"));
    let second = db_at(&home.join("state_5.sqlite"));
    let (plan, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    let link = home.join("state_5.sqlite-journal");
    let external = root.join("absent");
    std::os::unix::fs::symlink(&external, &link).unwrap();
    assert!(matches!(
        apply(&home, &work, &plan),
        Err(HistoryError::UnsafePath)
    ));
    assert_eq!(fs::read_link(&link).unwrap(), external);
    assert!(!external.exists());
    fs::remove_file(link).unwrap();
    assert_eq!(state(&first, "original").as_deref(), Some(OFFICIAL));
    assert_eq!(state(&second, "original").as_deref(), Some(OFFICIAL));
}

#[test]
fn evolving_schema_selects_highest_numeric_database_in_both_layouts_and_preserves_old_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let old = db_at(&home.join("state_5.sqlite"));
    let legacy = dir.path().join("legacy");
    let (old_plan, _) = prepare(&home, &legacy, OFFICIAL, API, None).unwrap();
    apply(&home, &legacy, &old_plan).unwrap();
    let active = db_at(&home.join("state_6.sqlite"));
    let nested = db_at(&home.join("sqlite/state_6.sqlite"));
    let ignored = db_at(&home.join("state_06.sqlite"));
    rollback(&home, &legacy, &old_plan).unwrap();
    let history = file(&home, "sessions/rollout-active.jsonl", LONG_HEADER);
    let token = preview(&home, OFFICIAL, API, None).unwrap();
    let work = dir.path().join("new");
    let (plan, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    assert_eq!(plan.fingerprint(), token);
    assert_eq!(plan.database_change_count(), 4);
    apply(&home, &work, &plan).unwrap();
    for db in [&active, &nested] {
        assert_eq!(state(db, "original").as_deref(), Some(API));
    }
    for db in [&old, &ignored] {
        assert_eq!(state(db, "original").as_deref(), Some(OFFICIAL));
    }
    assert_eq!(provider(&history), Some(API.into()));
    rollback(&home, &work, &plan).unwrap();
    let later = db_at(&home.join("sqlite/state_12.sqlite"));
    assert!(apply(&home, &work, &plan).is_err());
    assert_eq!(state(&later, "original").as_deref(), Some(OFFICIAL));
    assert_eq!(state(&active, "original").as_deref(), Some(OFFICIAL));
    let work = dir.path().join("latest");
    let (plan, _) = prepare(&home, &work, OFFICIAL, API, None).unwrap();
    assert_eq!(plan.database_change_count(), 2);
    apply(&home, &work, &plan).unwrap();
    assert_eq!(state(&later, "original").as_deref(), Some(API));
    assert_eq!(state(&active, "original").as_deref(), Some(OFFICIAL));
}

#[test]
fn malformed_newest_database_never_causes_a_write_to_an_obsolete_copy() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let old = db_at(&home.join("state_5.sqlite"));
    fs::write(home.join("state_6.sqlite"), b"unknown format").unwrap();
    assert!(preview(&home, OFFICIAL, API, None).is_err());
    assert_eq!(state(&old, "original").as_deref(), Some(OFFICIAL));
}

#[test]
fn state_upgrade_carries_protected_and_nullable_origins_to_the_newest_layout() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let old = db_at(&home.join("state_5.sqlite"));
    let out = dir.path().join("forward");
    let (plan, origin) = prepare(&home, &out, OFFICIAL, API, None).unwrap();
    apply(&home, &out, &plan).unwrap();
    // The upgraded client copied rows after the switch, including a row
    // owned by the other slot and a previously NULL provider.
    let active = home.join("state_6.sqlite");
    old.backup("main", &active, None).unwrap();
    let db = Connection::open(&active).unwrap();
    let back = dir.path().join("return");
    let (plan, _) = prepare(&home, &back, API, OFFICIAL, Some(&origin)).unwrap();
    apply(&home, &back, &plan).unwrap();
    assert_eq!(state(&db, "omitted"), None);
    assert_eq!(state(&db, "original").as_deref(), Some(OFFICIAL));
    assert_eq!(state(&db, "already").as_deref(), Some(API));
    assert_eq!(state(&old, "original").as_deref(), Some(API));
}
