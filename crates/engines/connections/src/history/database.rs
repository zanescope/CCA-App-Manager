use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{
    backup::Backup, params, Connection, OpenFlags, OptionalExtension, TransactionBehavior,
};

use super::{deny_link, scoped_path, Change, HistoryError, Origin, Result};

pub(super) const NAMES: [&str; 2] = ["state_5.sqlite", "sqlite/state_5.sqlite"];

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

fn check_sidecars(path: &Path) -> Result<()> {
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
    let file = match name {
        "state_5.sqlite" => "history/root.sqlite",
        "sqlite/state_5.sqlite" => "history/nested.sqlite",
        _ => return Err(HistoryError::UnsafePath),
    };
    scoped_path(work, Path::new(file))
}

fn save_backup(source: &Connection, dst: &Path) -> Result<String> {
    // Reserve a private file; never open or truncate another transaction's backup.
    tx_engine::write_synced_bytes(dst, &[])?;
    {
        let mut target = open(fs::canonicalize(dst)?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        Backup::new(source, &mut target)?.run_to_completion(128, Duration::from_millis(5), None)?;
        target.pragma_update(None, "journal_mode", "delete")?;
    }
    OpenOptions::new().write(true).open(dst)?.sync_all()?;
    tx_engine::sync_parent(dst)?;
    Ok(tx_engine::file_sha256_hex(dst)?)
}

type RowChanges = Vec<Change<Option<String>>>;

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
        backup = Some(save_backup(&read, &backup_path(work, name)?)?);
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
