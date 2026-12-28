use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rusqlite::{
    backup::{Backup, StepResult},
    params, Connection, OpenFlags, OptionalExtension, TransactionBehavior,
};

use super::{deny_link, scoped_path, Change, HistoryError, Origin, Result};

// Old receipts contain exact relative paths. Accept only the canonical
// decimal spelling in the two managed directories, never an arbitrary path
// provided by a journal. A corrupt highest generation is not a reason to
// write the previous one.
pub(super) fn generation(name: &str) -> Option<(u64, bool)> {
    let nested = name.starts_with("sqlite/");
    let file = name.strip_prefix("sqlite/").unwrap_or(name);
    let digits = file.strip_prefix("state_")?.strip_suffix(".sqlite")?;
    if digits.starts_with('0') || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((digits.parse().ok()?, nested))
}

pub(super) fn active(home: &Path) -> Result<Vec<String>> {
    let mut newest = 0;
    let mut found = Vec::new();
    for sub in ["", "sqlite"] {
        let dir = scoped_path(home, Path::new(sub))?;
        if !dir.try_exists()? {
            continue;
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some((version, false)) = generation(&file) else {
                continue;
            };
            if version < newest {
                continue;
            }
            if version > newest {
                found.clear();
                newest = version;
            }
            found.push(if sub.is_empty() {
                file
            } else {
                format!("sqlite/{file}")
            });
        }
    }
    for name in &found {
        let path = scoped_path(home, Path::new(name))?;
        if !fs::metadata(&path)?.is_file() {
            return Err(HistoryError::UnsafePath);
        }
        check_sidecars(&path)?;
    }
    Ok(found)
}

pub(super) struct Migration<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub previous: Option<Option<&'a Origin<Option<String>>>>,
    pub origin: &'a mut Origin<Option<String>>,
}

fn sidecar(path: &Path, extension: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(extension);
    PathBuf::from(name)
}

pub(super) fn check_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        deny_link(&sidecar(path, suffix))?;
    }
    Ok(())
}

fn open(path: impl AsRef<Path>, flags: OpenFlags) -> rusqlite::Result<Connection> {
    #[cfg(windows)]
    {
        Connection::open_with_flags_and_vfs(path, flags, "win32-longpath")
    }
    #[cfg(not(windows))]
    {
        Connection::open_with_flags(path, flags)
    }
}

fn readonly(path: &Path) -> Result<Connection> {
    check_sidecars(path)?;
    let wal = sidecar(path, "-wal");
    let canonical = fs::canonicalize(path)?;
    // Percent-encode the entire filename so that SQLite, not a URL parser, sees the
    // native absolute path. In particular a literal Windows verbatim '?' is not a query.
    #[cfg(windows)]
    let mut sqlite_uri = {
        let native = canonical.to_str().ok_or(HistoryError::UnsafePath)?;
        let encoded: String = url::form_urlencoded::byte_serialize(native.as_bytes()).collect();
        format!("file:{}", encoded.replace('+', "%20"))
    };
    #[cfg(not(windows))]
    let mut sqlite_uri = url::Url::from_file_path(canonical)
        .map_err(|()| HistoryError::UnsafePath)?
        .to_string();
    // Without a live WAL, immutable mode prevents preview from creating empty -wal/-shm
    // beside a clean WAL-mode database. A transaction holding the home lock rechecks it.
    if !wal.try_exists()? {
        if sidecar(path, "-journal").try_exists()? {
            return Err(HistoryError::Conflict);
        }
        sqlite_uri.push_str("?immutable=1");
    } else if !sidecar(path, "-shm").is_file() {
        return Err(HistoryError::Conflict);
    }
    Ok(open(
        sqlite_uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?)
}

pub(super) fn backup_path(work: &Path, name: &str) -> Result<PathBuf> {
    let (version, nested) = generation(name).ok_or(HistoryError::UnsafePath)?;
    let layout = if nested { "nested" } else { "root" };
    // Existing v5 backup paths must remain readable during interrupted recovery.
    let file = if version == 5 {
        format!("history/{layout}.sqlite")
    } else {
        format!("history/{layout}-{version}.sqlite")
    };
    scoped_path(work, Path::new(&file))
}

fn save_backup(source: &Connection, dst: &Path, deadline: Option<Instant>) -> Result<()> {
    // Reserve a private file; never open or truncate another transaction's backup.
    tx_engine::write_synced_bytes(dst, &[])?;
    {
        let mut target = open(fs::canonicalize(dst)?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        if deadline.is_some() {
            target.busy_timeout(Duration::from_millis(100))?;
            let copy = Backup::new(source, &mut target)?;
            loop {
                super::check_deadline(deadline)?;
                match copy.step(128)? {
                    StepResult::Done => break,
                    StepResult::More => continue,
                    _ => return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock).into()),
                }
            }
        } else {
            Backup::new(source, &mut target)?.run_to_completion(
                128,
                Duration::from_millis(5),
                None,
            )?;
        }
        target.pragma_update(None, "journal_mode", "delete")?;
    }
    OpenOptions::new().write(true).open(dst)?.sync_all()?;
    tx_engine::sync_parent(dst)?;
    Ok(())
}

type RowChanges = Vec<Change<Option<String>>>;

/// Single-thread sync runs while unrelated threads may still be live. Require
/// one authoritative row, including its rollout binding, across both layouts.
/// No path read from SQLite is ever opened. Only the path found below CODEX_HOME
/// is used, allowing Windows' verbatim and ordinary spellings of the same file.
pub(super) fn recover_thread_provider(
    home: &Path,
    name: &str,
    id: &str,
    rollout: &Path,
    settle_header: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    if generation(name).is_none() {
        return Err(HistoryError::UnsafePath);
    }
    let unique = super::rollout::unique_thread_path(
        home,
        id,
        Instant::now() + super::THREAD_PREPARE_BUDGET,
    )?;
    let actual = fs::canonicalize(rollout)?;
    if fs::canonicalize(unique)? != actual {
        return Err(HistoryError::Conflict);
    }
    let full = actual.to_str().ok_or(HistoryError::UnsafePath)?;
    let path = scoped_path(home, Path::new(name))?;
    check_sidecars(&path)?;
    let mut db = open(fs::canonicalize(&path)?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_millis(100))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let provider = thread_binding(&tx, id, full)?.ok_or(HistoryError::Conflict)?;
    // A second layout may have appeared after the interruption. Never
    // rewrite a shared header if another row could own it, even on an alias.
    for other in active(home)?.into_iter().filter(|other| other != name) {
        let path = scoped_path(home, Path::new(&other))?;
        if path.try_exists()? {
            let db = readonly(&path)?;
            db.busy_timeout(Duration::from_millis(100))?;
            if thread_binding(&db, id, full)?.is_some() {
                return Err(HistoryError::Conflict);
            }
        }
    }
    settle_header(&provider)?;
    tx.commit()?;
    Ok(())
}

fn thread_binding(db: &Connection, id: &str, full: &str) -> Result<Option<String>> {
    // A desktop profile may have persisted mixed separators or different drive
    // letter casing. Compare spellings, never resolve an untrusted DB path.
    #[cfg(windows)]
    let normalized = full.replace('\\', "/");
    #[cfg(windows)]
    let full = normalized.as_str();
    let plain = full.strip_prefix("//?/").unwrap_or(full);
    #[cfg(windows)]
    let sql = "SELECT id, model_provider, rollout_path FROM threads
                   WHERE id=?1 COLLATE BINARY
                   OR replace(rollout_path,char(92),'/') COLLATE NOCASE IN (?2,?3)";
    #[cfg(not(windows))]
    let sql = "SELECT id, model_provider, rollout_path FROM threads
                   WHERE id=?1 COLLATE BINARY OR rollout_path IN (?2,?3)";
    let mut query = db.prepare(sql)?;
    let mut rows = query.query(params![id, full, plain])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let provider: Option<String> = row.get(1)?;
    let recorded = row
        .get::<_, Option<String>>(2)?
        .ok_or(HistoryError::Conflict)?;
    #[cfg(windows)]
    let same_file = {
        let normalized = recorded.replace('\\', "/");
        normalized.eq_ignore_ascii_case(full) || normalized.eq_ignore_ascii_case(plain)
    };
    #[cfg(not(windows))]
    let same_file = recorded == full;
    if row.get::<_, String>(0)? != id || !same_file || rows.next()?.is_some() {
        return Err(HistoryError::Conflict);
    }
    Ok(Some(provider.unwrap_or_else(|| "openai".into())))
}

pub(super) fn update_thread(
    home: &Path,
    work: &Path,
    id: &str,
    rollout: &Path,
    (from, to): (&str, &str),
    deadline: Instant,
    replace_header: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    let canonical = fs::canonicalize(rollout)?;
    let full = canonical.to_str().ok_or(HistoryError::UnsafePath)?;
    let matches = |db: &Connection| -> Result<bool> {
        match thread_binding(db, id, full)?.as_deref() {
            Some(provider) if provider == from => Ok(true),
            Some(_) => Err(HistoryError::Conflict),
            None => Ok(false),
        }
    };
    let mut selected = None;
    let candidates = active(home)?;
    for name in candidates.iter().map(String::as_str) {
        super::check_deadline(Some(deadline))?;
        let path = scoped_path(home, Path::new(name))?;
        if !path.try_exists()? {
            continue;
        }
        let mut source = readonly(&path)?;
        source.busy_timeout(Duration::from_millis(100))?;
        let snapshot = source.transaction()?;
        if matches(&snapshot)? {
            if selected.is_some() {
                return Err(HistoryError::Conflict);
            }
            save_backup(&snapshot, &backup_path(work, name)?, Some(deadline))?;
            selected = Some(name);
        }
        snapshot.commit()?;
    }
    let name = selected.ok_or(HistoryError::Conflict)?;
    if active(home)? != candidates {
        return Err(HistoryError::Conflict);
    }
    super::check_deadline(Some(deadline))?;
    let path = scoped_path(home, Path::new(name))?;
    check_sidecars(&path)?;
    let mut db = open(fs::canonicalize(&path)?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_millis(100))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !matches(&tx)?
        || tx.execute(
            "UPDATE threads SET model_provider=?1 WHERE id=?2 COLLATE BINARY",
            params![to, id],
        )? != 1
    {
        return Err(HistoryError::Conflict);
    }
    // Dropping the transaction rolls back the row if the rollout is in use or changed.
    super::check_deadline(Some(deadline))?;
    replace_header(name)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn summarize(
    path: &Path,
    active: &str,
    other: &str,
) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let connection = readonly(path)?;
    let _ = connection.busy_timeout(Duration::from_millis(500));
    let mut query = connection.prepare(
        "SELECT id, model_provider FROM threads
         WHERE model_provider IS NULL OR model_provider COLLATE BINARY IN (?1, ?2)",
    )?;
    let rows = query.query_map([active, other], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    let mut matching = BTreeSet::new();
    let mut mismatched = BTreeSet::new();
    for row in rows {
        let (id, provider) = row?;
        if id.is_empty() {
            continue;
        }
        let effective = provider.as_deref().unwrap_or("openai");
        if effective == active {
            matching.insert(id);
        } else if effective == other {
            mismatched.insert(id);
        }
    }
    Ok((matching, mismatched))
}

pub(super) fn plan(
    path: &Path,
    work: Option<&Path>,
    name: &str,
    migration: &mut Migration<'_>,
) -> Result<(RowChanges, Option<String>)> {
    let mut connection = readonly(path)?;
    let read = connection.transaction()?;
    let mut changes = Vec::new();
    {
        let mut query=read.prepare("SELECT id, model_provider FROM threads
            WHERE model_provider IS NULL OR model_provider COLLATE BINARY IN (?1, ?2) ORDER BY id COLLATE BINARY")?;
        let rows = query.query_map([migration.from, migration.to], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        let mut last_id = None;
        for row in rows {
            let (id, provider) = row?;
            if id.is_empty() || last_id.as_ref() == Some(&id) {
                return Err(HistoryError::Format);
            }
            last_id = Some(id.clone());
            let target = if let Some(prior) = migration.previous {
                let excluded = prior.is_some_and(|p| p.protected.contains(&id));
                if excluded || provider.as_deref() != Some(migration.from) {
                    continue;
                }
                prior
                    .and_then(|p| p.originals.get(&id))
                    .cloned()
                    .unwrap_or_else(|| Some(migration.to.to_owned()))
            } else if provider.as_deref() == Some(migration.to) {
                if !migration.origin.originals.contains_key(&id) {
                    migration.origin.protected.insert(id);
                }
                continue;
            } else if !migration.origin.protected.contains(&id)
                && provider.as_deref().unwrap_or("openai") == migration.from
            {
                migration
                    .origin
                    .originals
                    .entry(id.clone())
                    .or_insert_with(|| provider.clone());
                Some(migration.to.to_owned())
            } else {
                continue;
            };
            changes.push(Change {
                id,
                before: provider,
                after: target,
            });
        }
    }
    let mut backup = None;
    if let Some(work) = work.filter(|_| !changes.is_empty()) {
        let dst = backup_path(work, name)?;
        save_backup(&read, &dst, None)?;
        backup = Some(tx_engine::file_sha256_hex(&dst)?);
    }
    read.commit()?;
    Ok((changes, backup))
}

// SQLite's write lock makes the compare-and-set and all index updates one unit. Never
// restore a whole DB to undo a switch: other columns and sessions may have changed since.
pub(super) fn apply(path: &Path, changes: &[Change<Option<String>>], forward: bool) -> Result<()> {
    check_sidecars(path)?;
    if !fs::metadata(path)?.is_file() {
        return Err(HistoryError::UnsafePath);
    }
    let mut connection = open(fs::canonicalize(path)?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(Duration::from_secs(2))?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let mut current =
            tx.prepare("SELECT model_provider FROM threads WHERE id=?1 COLLATE BINARY")?;
        let mut update=tx.prepare("UPDATE threads SET model_provider=?1 WHERE id=?2 COLLATE BINARY AND model_provider IS ?3 COLLATE BINARY")?;
        for change in changes {
            let (before, after) = change.endpoints(forward);
            let observed: Option<Option<String>> =
                current.query_row([&change.id], |r| r.get(0)).optional()?;
            if observed.as_ref() == Some(after) {
                continue;
            }
            if observed.as_ref() != Some(before)
                || update.execute(params![after, &change.id, before])? != 1
            {
                return Err(HistoryError::Conflict);
            }
        }
    }
    tx.commit()?;
    Ok(())
}
