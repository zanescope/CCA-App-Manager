//! Durable JSONL ledger. A stable sibling lock serializes rotation, WAL replay and legacy upgrades.
//! SPDX-License-Identifier: AGPL-3.0-only

mod index;
mod segments;

pub(crate) use segments::BoundedAuditTail;

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use tx_engine::{
    atomic_replace_file_with_tx_id, create_synced_directories, sync_parent, write_atomic_json,
    AuditRecord, AuditSink,
};

pub use crate::redaction::{mask_sensitive, redact_audit_record, sanitize_endpoint_url_for_audit};

const MAX_DISPLAY_RECORDS: usize = 500;
const ROTATE_BYTES: u64 = 10_000_000;
// A burst at the 10 MB rollover boundary can serialize multiple full
// legacy scans. Bound the queue without dropping a competing WAL writer.
const WRITER_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

pub struct AuditStore {
    log_path: PathBuf,
    rotate_bytes: u64,
    index: std::sync::Mutex<index::LedgerIndex>,
}

#[derive(Default, Clone, Copy)]
struct Tail {
    valid_len: u64,
    needs_newline: bool,
}

fn parse_line(line: &[u8], complete: bool) -> io::Result<Option<AuditRecord>> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    match serde_json::from_slice::<AuditRecord>(line) {
        Ok(mut record) => {
            sanitize_record(&mut record);
            Ok(Some(record))
        }
        Err(_) if !complete => Ok(None),
        Err(e) => Err(io::Error::new(io::ErrorKind::InvalidData, e)),
    }
}

fn scan(
    file: &File,
    active: bool,
    mut visit: impl FnMut(AuditRecord) -> io::Result<()>,
) -> io::Result<Tail> {
    scan_offsets(file, active, |row, _| visit(row))
}
fn scan_offsets(
    file: &File,
    active: bool,
    mut visit: impl FnMut(AuditRecord, u64) -> io::Result<()>,
) -> io::Result<Tail> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut tail = Tail::default();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(tail);
        }
        let complete = line.last() == Some(&b'\n');
        match parse_line(&line, complete || !active)? {
            Some(record) => visit(record, tail.valid_len)?,
            None if !line.iter().all(u8::is_ascii_whitespace) => return Ok(tail),
            None => {}
        }
        tail.valid_len += line.len() as u64;
        tail.needs_newline = !complete;
    }
}

fn same_event(record: &AuditRecord, older: &AuditRecord) -> bool {
    if record.tx_id.is_none() || older.tx_id != record.tx_id {
        return false;
    }
    let legacy_rollback = record.action == "crash-recovery-rollback"
        && older.files.is_empty()
        && older.action.ends_with("-rollback");
    let same_installation = match (&record.root_id, &older.root_id) {
        (Some(a), Some(b)) => a == b,
        _ => {
            record.target_path == older.target_path
                || record
                    .files
                    .iter()
                    .any(|f| f.target_path == older.target_path)
        }
    };
    same_installation && (older.action == record.action || legacy_rollback)
}

// Clearing the visible ledger does not authorize a WAL callback to recreate
// a deleted event. Only irreversible transaction fingerprints survive the clear.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ClearWatermark {
    generation: u64,
    keys: std::collections::BTreeSet<String>,
}

impl ClearWatermark {
    fn event_key(event: &AuditRecord, action: &str, root: Option<&str>, path: &str) -> String {
        let identity = match root {
            Some(id) => ("root", id),
            None => ("path", path),
        };
        let encoded = serde_json::to_vec(&(&event.tx_id, action, identity))
            .expect("string tuple serialization is infallible");
        tx_engine::sha256_hex(&encoded)
    }

    fn record(&mut self, row: &AuditRecord) {
        if row.tx_id.is_none() {
            return;
        }
        let mut insert = |action: &str| {
            self.keys.insert(Self::event_key(
                row,
                action,
                row.root_id.as_deref(),
                &row.target_path,
            ));
        };
        insert(&row.action);
        if row.files.is_empty() && row.action.ends_with("-rollback") {
            insert("crash-recovery-rollback");
        }
    }

    fn contains(&self, row: &AuditRecord) -> bool {
        if row.tx_id.is_none() || self.keys.is_empty() {
            return false;
        }
        let matches = |root, path: &str| {
            self.keys
                .contains(&Self::event_key(row, &row.action, root, path))
        };
        matches(row.root_id.as_deref(), &row.target_path)
            || matches(None, &row.target_path)
            || row.files.iter().any(|f| matches(None, &f.target_path))
    }
}

impl AuditStore {
    pub fn open(log_path: PathBuf) -> Self {
        Self {
            log_path,
            rotate_bytes: ROTATE_BYTES,
            index: Default::default(),
        }
    }

    pub fn default_log_path() -> Result<PathBuf, String> {
        let base = directories::BaseDirs::new().ok_or("无法确定持久化审计目录")?;
        Ok(base
            .data_dir()
            .join("CCA-App-Manager")
            .join("audit")
            .join("audit.jsonl"))
    }

    pub fn log_path(&self) -> &PathBuf {
        &self.log_path
    }

    pub fn try_push(&self, mut record: AuditRecord) -> Result<(), crate::WorkbenchError> {
        sanitize_record(&mut record);
        self.persist(&record)
            .map_err(|e| crate::WorkbenchError::from(e).context("persist audit log failed"))
    }

    fn lock_path(&self) -> PathBuf {
        self.log_path.with_added_extension("lock")
    }

    fn upgrade_path(&self) -> PathBuf {
        self.log_path.with_added_extension("upgrade.json")
    }

    /// A published intent represents exactly one complete replacement, even if the process
    /// exited between rewriting two files. Only the writer materializes it on disk.
    fn pending_upgrade(&self) -> io::Result<Option<AuditRecord>> {
        match segments::open_file(&self.upgrade_path()) {
            Ok(file) => {
                let mut record: AuditRecord = serde_json::from_reader(file)?;
                if record.tx_id.is_none() || record.files.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid audit upgrade intent",
                    ));
                }
                sanitize_record(&mut record);
                Ok(Some(record))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn snapshot<T>(&self, read: impl Fn() -> io::Result<T>) -> io::Result<T> {
        segments::check_path(&self.log_path)?;
        let path = self.lock_path();
        segments::check_path(&path)?;
        if fs_guard::is_symlink_or_reparse(&path).unwrap_or(false) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlinked audit lock file",
            ));
        }
        let lock = match File::open(&path) {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Opening the first writer lock can race with a read of a legacy ledger.
                // Preserve read-only discovery; retry under the lock if a writer appeared.
                let snapshot = read();
                if fs_guard::is_symlink_or_reparse(&path).unwrap_or(false) {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "refusing symlinked audit lock file",
                    ));
                }
                match File::open(path) {
                    Ok(lock) => lock,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return snapshot,
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        };
        tx_engine::lock_file_shared(&lock)?;
        read()
    }

    fn paths(&self) -> io::Result<Vec<PathBuf>> {
        let mut paths: Vec<_> = segments::archives(&self.log_path)?
            .into_iter()
            .map(|(_, _, p)| p)
            .collect();
        match fs::symlink_metadata(&self.log_path) {
            Ok(_) => paths.push(self.log_path.clone()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(paths)
    }

    fn read_records(&self, limit: Option<usize>) -> io::Result<Vec<AuditRecord>> {
        self.snapshot(|| {
            let upgrade = self.pending_upgrade()?;
            let mut records: Vec<_> = upgrade.iter().cloned().collect();
            for path in self.paths()?.into_iter().rev() {
                if Some(records.len()) == limit {
                    break;
                }
                let mut file = segments::open_file(&path)?;
                segments::recent(&mut file, path == self.log_path, |row| {
                    if !upgrade.as_ref().is_some_and(|r| same_event(r, &row)) {
                        records.push(row);
                    }
                    Some(records.len()) != limit
                })?;
            }
            Ok(records)
        })
    }

    /// Read the last bytes of the physical ledger as one locked snapshot, with a
    /// single lookbehind byte for a line that starts exactly at the budget boundary.
    pub(crate) fn tail_bytes(&self, limit: usize) -> Result<Option<BoundedAuditTail>, String> {
        self.snapshot(|| {
            let paths = self.paths()?;
            if paths.is_empty() {
                return Ok(None);
            }
            let mut remaining = limit.saturating_add(1);
            let mut parts = Vec::new();
            for path in paths.into_iter().rev() {
                let mut file = segments::open_file(&path)?;
                let len = file.metadata()?.len();
                let count = len.min(remaining as u64) as usize;
                if count != 0 {
                    file.seek(SeekFrom::Start(len - count as u64))?;
                    let mut suffix = vec![0; count];
                    file.read_exact(&mut suffix)?;
                    parts.push(suffix);
                    remaining -= count;
                }
                if remaining == 0 {
                    break;
                }
            }
            let mut buf: Vec<u8> = parts.into_iter().rev().flatten().collect();
            let truncated = buf.len() > limit;
            let starts_on_line_boundary = !truncated || buf.remove(0) == b'\n';
            Ok(Some(BoundedAuditTail {
                bytes_read: buf.len(),
                buf,
                truncated,
                starts_on_line_boundary,
            }))
        })
        .map_err(|e| e.to_string())
    }

    // A recovery receipt can predate both the UI tail and the last rotation.
    // Use a locked, streaming view with the same legacy-upgrade projection.
    pub(crate) fn contains_receipt(
        &self,
        matches: impl Fn(&AuditRecord) -> bool,
    ) -> Result<bool, crate::WorkbenchError> {
        self.snapshot(|| {
            let upgrade = self.pending_upgrade()?;
            if upgrade.as_ref().is_some_and(&matches) {
                return Ok(true);
            }
            for path in self.paths()?.into_iter().rev() {
                let mut file = segments::open_file(&path)?;
                let mut found = false;
                segments::recent(&mut file, path == self.log_path, |row| {
                    found = !upgrade.as_ref().is_some_and(|r| same_event(r, &row)) && matches(&row);
                    !found
                })?;
                if found {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .map_err(Into::into)
    }

    pub(crate) fn validate_history(&self) -> Result<(), String> {
        self.snapshot(|| {
            self.pending_upgrade()?;
            for path in self.paths()? {
                scan(&segments::open_file(&path)?, path == self.log_path, |_| {
                    Ok(())
                })?;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())
    }

    pub fn list(&self) -> Result<Vec<AuditRecord>, crate::WorkbenchError> {
        self.list_with_privacy(false)
    }

    pub fn list_with_privacy(
        &self,
        privacy_mode: bool,
    ) -> Result<Vec<AuditRecord>, crate::WorkbenchError> {
        self.project(Some(MAX_DISPLAY_RECORDS), privacy_mode)
    }

    fn project(
        &self,
        limit: Option<usize>,
        privacy_mode: bool,
    ) -> Result<Vec<AuditRecord>, crate::WorkbenchError> {
        let mut records = self.read_records(limit)?;
        if privacy_mode {
            for rec in &mut records {
                redact_audit_record(rec);
            }
        }
        Ok(records)
    }

    pub fn export_json(&self, privacy_mode: bool) -> Result<String, crate::WorkbenchError> {
        serde_json::to_string_pretty(&self.project(None, privacy_mode)?).map_err(Into::into)
    }

    fn watermark_path(&self) -> PathBuf {
        self.log_path.with_added_extension("clear.json")
    }

    fn watermark(&self) -> io::Result<ClearWatermark> {
        let file = match segments::open_file(&self.watermark_path()) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ClearWatermark::default()),
            Err(e) => return Err(e),
        };
        let mark: ClearWatermark = serde_json::from_reader(BufReader::new(file))?;
        if mark.generation == 0 || !mark.keys.iter().all(|key| tx_engine::is_sha256_hex(key)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid audit clear marker",
            ));
        }
        Ok(mark)
    }

    pub fn clear(&self) -> Result<usize, crate::WorkbenchError> {
        self.clear_checked(|| Ok(()))
    }

    pub(crate) fn clear_checked(
        &self,
        check: impl FnOnce() -> io::Result<()>,
    ) -> Result<usize, crate::WorkbenchError> {
        self.clear_inner(check)
            .map_err(|e| crate::WorkbenchError::from(e).context("clear audit log failed"))
    }

    fn clear_inner(&self, check: impl FnOnce() -> io::Result<()>) -> io::Result<usize> {
        segments::check_path(&self.log_path)?;
        segments::check_path(&self.watermark_path())?;
        let parent = segments::parent(&self.log_path);
        if !parent.exists() {
            return Ok(0);
        }
        let lock_path = self.lock_path();
        segments::check_path(&lock_path)?;
        if fs_guard::is_symlink_or_reparse(&lock_path).unwrap_or(false) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlinked audit lock file",
            ));
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        tx_engine::lock_file_for(&lock, WRITER_WAIT)?;
        check()?;

        if let Some(pending) = self.pending_upgrade()? {
            self.finish_upgrade(&pending)?;
        }
        let mut watermark = self.watermark()?;
        let mut cleared = 0usize;
        for path in self.paths()? {
            let file = segments::open_file(&path)?;
            scan(&file, path == self.log_path, |row| {
                watermark.record(&row);
                cleared += 1;
                Ok(())
            })?;
        }
        watermark.generation = watermark
            .generation
            .checked_add(1)
            .ok_or_else(|| io::Error::other("audit clear generation exhausted"))?;
        write_atomic_json(
            &self.watermark_path(),
            &watermark,
            &tx_engine::next_tx_id("clear"),
        )?;
        for (_, _, archive) in segments::archives(&self.log_path)? {
            if fs_guard::is_symlink_or_reparse(&archive).unwrap_or(false) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "refusing symlinked audit archive file",
                ));
            }
            match fs::remove_file(&archive) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        let upgrade = self.upgrade_path();
        if fs_guard::is_symlink_or_reparse(&upgrade).unwrap_or(false) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlinked audit upgrade file",
            ));
        }
        match fs::remove_file(&upgrade) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        if fs_guard::is_symlink_or_reparse(&self.log_path).unwrap_or(false) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlinked audit log file",
            ));
        }
        match fs::remove_file(&self.log_path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        sync_parent(&self.log_path)?;
        Ok(cleared)
    }

    fn active_writer(&self) -> io::Result<File> {
        match segments::open_file(&self.log_path) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&self.log_path)
    }

    fn rotate_if_needed(&self) -> io::Result<()> {
        if fs::metadata(&self.log_path)?.len() > self.rotate_bytes {
            segments::rotate(&self.log_path)?;
        }
        Ok(())
    }

    // A legacy per-file group can straddle several archive segments. The durable intent
    // makes the operation retryable and gives concurrent / first-after-crash readers one view.
    fn finish_upgrade(&self, record: &AuditRecord) -> io::Result<()> {
        for path in self.paths()? {
            if path == self.log_path {
                continue;
            }
            let file = segments::open_file(&path)?;
            let mut matched = false;
            scan(&file, false, |row| {
                matched |= same_event(record, &row);
                Ok(())
            })?;
            if matched {
                rewrite_segment(&path, file, record, false)?;
            }
        }
        rewrite_segment(&self.log_path, self.active_writer()?, record, true)?;
        fs::remove_file(self.upgrade_path())?;
        sync_parent(&self.log_path)?;
        self.rotate_if_needed()
    }

    fn persist(&self, record: &AuditRecord) -> io::Result<()> {
        segments::check_path(&self.log_path)?;
        create_synced_directories(segments::parent(&self.log_path))?;
        let lock_path = self.lock_path();
        segments::check_path(&lock_path)?;
        if fs_guard::is_symlink_or_reparse(&lock_path).unwrap_or(false) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlinked audit lock file",
            ));
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        tx_engine::lock_file_for(&lock, WRITER_WAIT)?;
        if let Some(pending) = self.pending_upgrade()? {
            self.finish_upgrade(&pending)?;
        }

        if record.tx_id.is_some() && self.watermark()?.contains(record) {
            return Ok(());
        }
        let mut found = false;
        let mut legacy = false;
        let mut inspect = |row: AuditRecord| {
            if same_event(record, &row) {
                found = true;
                legacy |= row.files.is_empty() && !record.files.is_empty();
            }
            Ok(())
        };
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        // Non-transaction events are independent appends. WAL replay must search every
        // segment, even when there is already a full match in the active file.
        if record.tx_id.is_some() {
            for (_, _, archive) in segments::archives(&self.log_path)? {
                let file = segments::open_file(&archive)?;
                index.inspect(
                    &archive,
                    &file,
                    false,
                    electron_state::FileStamp::read(&archive),
                    record.tx_id.as_deref(),
                    &mut inspect,
                )?;
            }
        }
        // Windows stamps require an unshared writer. Sample before opening
        // for write and again after closing, with the ledger lock held.
        let stamp = electron_state::FileStamp::read(&self.log_path);
        let mut active = self.active_writer()?;
        let tail = index.inspect(
            &self.log_path,
            &active,
            true,
            stamp,
            record.tx_id.as_deref(),
            &mut inspect,
        )?;
        if legacy {
            drop(active);
            write_atomic_json(&self.upgrade_path(), record, "audit-upgrade")?;
            return self.finish_upgrade(record);
        }
        if active.metadata()?.len() != tail.valid_len {
            active.set_len(tail.valid_len)?;
        }
        active.seek(SeekFrom::End(0))?;
        if tail.needs_newline {
            active.write_all(b"\n")?;
        }
        if !found {
            write_event(&mut active, record)?;
        }
        active.sync_all()?;
        let len = active.metadata()?.len();
        drop(active);
        index.synced(&self.log_path, (!found).then_some(record), len);
        sync_parent(&self.log_path)?;
        self.rotate_if_needed()
    }
}

fn rewrite_segment(
    path: &Path,
    mut source: File,
    record: &AuditRecord,
    active: bool,
) -> io::Result<()> {
    let tmp = path.with_added_extension("upgrade.tmp");
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut staged = opts.open(&tmp)?;
    source.rewind()?;
    scan(&source, active, |row| {
        if !same_event(record, &row) {
            write_event(&mut staged, &row)?;
        }
        Ok(())
    })?;
    if active {
        write_event(&mut staged, record)?;
    }
    staged.sync_all()?;
    drop(staged);
    drop(source);
    atomic_replace_file_with_tx_id(&tmp, path, "audit-upgrade")
}

fn write_event(file: &mut File, record: &AuditRecord) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(record)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

impl AuditSink for AuditStore {
    fn append_idempotent(&self, record: AuditRecord) -> Result<(), String> {
        self.try_push(record).map_err(|e| e.to_string())
    }
}

fn sanitize_record(record: &mut AuditRecord) {
    if matches!(record.action.as_str(), "verify-models" | "verify-evidence") {
        record.target_path = sanitize_endpoint_url_for_audit(&record.target_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod rotation;
    use std::process::Command;
    use tx_engine::{
        load_journal_under_lock, reread_and_finalize_under_lock, AuditFileRecord, SharedStateRoot,
        StagedFileWrite, TxState,
    };

    fn event() -> AuditRecord {
        let path = r"C:\Users\alice\AppData\Local\Codex\app.asar".to_owned();
        AuditRecord {
            timestamp: "2026-11-24T01:00:00Z".into(),
            app: "codex".into(),
            action: "localize".into(),
            tx_id: Some("tx-dedup-1".into()),
            root_id: Some("root-1".into()),
            target_path: path.clone(),
            before_sha256: Some("0".repeat(64)),
            after_sha256: Some("a".repeat(64)),
            backup_path: None,
            files: vec![
                AuditFileRecord {
                    target_path: path,
                    before_sha256: Some("0".repeat(64)),
                    after_sha256: Some("a".repeat(64)),
                },
                AuditFileRecord {
                    target_path: "/Users/bob/Codex.exe".into(),
                    before_sha256: Some("1".repeat(64)),
                    after_sha256: Some("b".repeat(64)),
                },
            ],
            note: "endpoint https://private.example/v1 checked".into(),
        }
    }

    fn temp_log(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("cca-audit-{}-{name}", std::process::id()))
            .join("audit.jsonl")
    }

    #[test]
    fn repeated_appends_index_segments_and_revalidate_after_external_replacement() {
        let path = temp_log(&tx_engine::next_tx_id("indexed"));
        let store = AuditStore::open(path.clone());
        let mut row = event();
        store.try_push(row.clone()).unwrap();
        segments::rotate(&path).unwrap();
        let archive = segments::archives(&path).unwrap().pop().unwrap().2;
        let started = std::time::Instant::now();
        for i in 0..100 {
            row.tx_id = Some(format!("entry-{i}"));
            store.try_push(row.clone()).unwrap();
        }
        eprintln!("100 indexed durable appends {:?}", started.elapsed());
        let scanned = store.index.lock().unwrap().rebuilds;
        assert!(scanned <= 4, "unexpected full scans {scanned}");
        store.try_push(event()).unwrap();
        assert_eq!(store.index.lock().unwrap().rebuilds, scanned);
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 100);
        let original = fs::read(&archive).unwrap();
        let mut damaged = original.clone();
        damaged[0] = b'?';
        fs::write(&archive, damaged).unwrap();
        assert!(store.try_push(row.clone()).is_err());
        fs::write(&archive, original).unwrap();
        store.try_push(row).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 100);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    #[ignore = "child process of audit_replay_across_processes"]
    fn child_persist_audit() {
        struct ExitAfterSync(AuditStore);
        impl AuditSink for ExitAfterSync {
            fn append_idempotent(&self, record: AuditRecord) -> Result<(), String> {
                self.0.try_push(record).map_err(|e| e.to_string())?;
                // Exit while the kernel lock is still held, before audit_committed is saved.
                std::process::exit(73);
            }
        }
        let path = PathBuf::from(std::env::var_os("CCA_TEST_AUDIT_LEDGER").unwrap());
        let base = path.parent().unwrap();
        let app = base.join("app");
        let shared = SharedStateRoot::with_base_dir(base.join("shared"));
        let lock = shared
            .try_acquire_lock(&app, "writer", "tx-exit", "localize")
            .unwrap();
        let writes: Vec<_> = ["main", "helper"]
            .into_iter()
            .map(|name| StagedFileWrite {
                role: name.into(),
                target_path: app.join(name),
                payload: Some(vec![2].into()),
            })
            .collect();
        tx_engine::TxRequest::new("tx-exit", "codex", "localize", "writer", &writes)
            .execute(&lock, &ExitAfterSync(AuditStore::open(path)))
            .unwrap();
        panic!("child must exit immediately after audit sync");
    }

    #[test]
    fn audit_replay_across_processes() {
        let path = temp_log("replay");
        let base = path.parent().unwrap();
        let app = base.join("app");
        fs::create_dir_all(&app).unwrap();
        for name in ["main", "helper"] {
            fs::write(app.join(name), [1]).unwrap();
        }
        let shared = SharedStateRoot::with_base_dir(base.join("shared"));
        let store = AuditStore::open(path.clone());
        assert!(store.list().unwrap().is_empty());
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "audit_store::tests::child_persist_audit",
                "--ignored",
            ])
            .env("CCA_TEST_AUDIT_LEDGER", &path)
            .status()
            .unwrap();
        assert_eq!(child.code(), Some(73));
        // The child exited after the actual fsync and before the WAL recorded
        // auditCommitted. Age that row out of both active and latest segments.
        let rotating = AuditStore {
            log_path: path.clone(),
            rotate_bytes: 1,
            index: Default::default(),
        };
        for i in 0..2 {
            let mut filler = event();
            filler.tx_id = Some(format!("history-{i}"));
            rotating.try_push(filler).unwrap();
        }
        let segments = segments::archives(&path).unwrap();
        assert_eq!(segments.len(), 2);
        let mut active = event();
        active.tx_id = Some("active-history".into());
        store.try_push(active).unwrap();
        assert!(fs::read_to_string(&segments[0].2)
            .unwrap()
            .contains("tx-exit"));
        assert!(!fs::read_to_string(&segments[1].2)
            .unwrap()
            .contains("tx-exit"));
        let lock = shared
            .try_acquire_lock(&app, "recovery", "boot", "recover")
            .unwrap();
        let journal = load_journal_under_lock(&lock, "tx-exit").unwrap();
        assert_eq!(journal.state, TxState::Committed);
        assert!(!journal.audit_committed && !journal.temp_cleaned);
        let restarted = AuditStore::open(path.clone());
        reread_and_finalize_under_lock(&lock, &restarted).unwrap();
        drop(lock);
        let lock = shared
            .try_acquire_lock(&app, "recovery", "boot2", "recover")
            .unwrap();
        let reopened = AuditStore::open(path.clone());
        reread_and_finalize_under_lock(&lock, &reopened).unwrap();
        let journal = load_journal_under_lock(&lock, "tx-exit").unwrap();
        assert!(journal.audit_committed && journal.temp_cleaned);
        assert!(!lock.tx_dir().join("tx-exit/preimages").exists());
        for name in ["main", "helper"] {
            assert_eq!(fs::read(app.join(name)).unwrap(), [2]);
        }
        drop(lock);
        for privacy in [false, true] {
            let rows: Vec<AuditRecord> =
                serde_json::from_str(&reopened.export_json(privacy).unwrap()).unwrap();
            let ids: Vec<_> = rows.iter().map(|r| r.tx_id.as_deref().unwrap()).collect();
            assert_eq!(ids, ["active-history", "history-1", "history-0", "tx-exit"]);
            assert_eq!(rows[3].files.len(), 2);
            assert_eq!(rows, reopened.list_with_privacy(privacy).unwrap());
        }
        store.try_push(event()).unwrap();
        let masked = store.export_json(true).unwrap();
        for private in ["alice", "bob", "private.example"] {
            assert!(!masked.contains(private));
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn replay_repairs_torn_tail_and_preserves_complete_unterminated_record() {
        let path = temp_log("tail");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let store = AuditStore::open(path.clone());
        let mut older = event();
        older.tx_id = None;
        let mut bytes = serde_json::to_vec(&older).unwrap();
        bytes.extend_from_slice(b"\n{\"note\":\"\xe4\xb8");
        fs::write(&path, bytes).unwrap();
        store.try_push(event()).unwrap();
        assert_eq!(store.list().unwrap(), [event(), older]);
        fs::write(&path, serde_json::to_vec(&event()).unwrap()).unwrap();
        store.try_push(event()).unwrap();
        assert_eq!(store.list().unwrap(), [event()]);
        assert!(fs::read(&path).unwrap().ends_with(b"\n"));
        fs::write(&path, b"unreadable complete line\n").unwrap();
        assert!(store.try_push(event()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"unreadable complete line\n");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn redirected_parent_cannot_export_append_or_clear_an_external_ledger() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let real = base.join("external");
        let alias = base.join("alias");
        fs::create_dir_all(real.join("audit")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        #[cfg(windows)]
        assert!(Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J", "alias", "external"])
            .current_dir(&base)
            .status()
            .unwrap()
            .success());
        let ledger = real.join("audit/audit.jsonl");
        let archive = real.join("audit/audit-202512-001.jsonl");
        let bytes = serde_json::to_vec(&event()).unwrap();
        fs::write(&ledger, &bytes).unwrap();
        fs::write(&archive, [bytes.as_slice(), b"\n"].concat()).unwrap();
        let store = AuditStore::open(alias.join("audit/audit.jsonl"));
        assert!(store.export_json(false).is_err());
        assert!(store.try_push(event()).is_err());
        assert!(store.clear().is_err());
        assert_eq!(fs::read(&ledger).unwrap(), bytes);
        assert!(archive.is_file());
        assert_eq!(fs::read_dir(real.join("audit")).unwrap().count(), 2);
    }

    #[test]
    fn clear_settles_upgrade_and_suppresses_deleted_wal_replay_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        let store = AuditStore::open(path.clone());
        let mut legacy = event();
        legacy.files.clear();
        store.try_push(legacy).unwrap();
        write_atomic_json(&store.upgrade_path(), &event(), "upgrade").unwrap();
        assert_eq!(store.clear().unwrap(), 1);
        assert!(!store.upgrade_path().exists());
        let reopened = AuditStore::open(path);
        reopened.try_push(event()).unwrap();
        assert!(reopened.list().unwrap().is_empty());
        let mut other = event();
        other.root_id = Some("another-root".into());
        reopened.try_push(other.clone()).unwrap();
        assert_eq!(reopened.list().unwrap(), [other]);
    }

    #[test]
    fn legacy_per_file_replay_keeps_history_and_restores_missing_details() {
        let path = temp_log("legacy");
        let store = AuditStore::open(path.clone());
        let mut legacy = event();
        legacy.files.clear();
        legacy.root_id = None;
        let mut unrelated = legacy.clone();
        unrelated.action = "backup".into();
        store.try_push(unrelated.clone()).unwrap();
        store.try_push(legacy).unwrap();
        store.try_push(event()).unwrap();
        store.try_push(event()).unwrap();
        assert_eq!(store.list().unwrap(), [event(), unrelated]);
        let bad = AuditStore::open(path.parent().unwrap().into());
        assert!(bad.try_push(event()).is_err());
        fs::remove_file(bad.lock_path()).unwrap();
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn distinct_roots_keep_both_events_and_legacy_endpoint_reads_are_sanitized() {
        let path = temp_log("two-roots");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut old = event();
        old.action = "verify-models".into();
        old.target_path = "https://name:pw@example.org/v1/models?key=private_value".into();
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let store = AuditStore::open(path.clone());
        let mut other = event();
        other.root_id = Some("root-2".into());
        for record in [event(), other.clone(), other, event()] {
            store.try_push(record).unwrap();
        }
        let records = store.list().unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[2].target_path, "https://example.org/v1/models");
        assert!(!store.export_json(false).unwrap().contains("private_value"));
        assert!(!store.export_json(true).unwrap().contains("name:pw"));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn clear_removes_active_and_rotated_segments_and_allows_subsequent_writes() {
        let path = temp_log("clear");
        let _ = fs::remove_dir_all(path.parent().unwrap());
        let rotating = AuditStore {
            log_path: path.clone(),
            rotate_bytes: 1,
            index: Default::default(),
        };
        assert_eq!(rotating.clear().unwrap(), 0);
        for i in 0..3 {
            let mut rec = event();
            rec.tx_id = Some(format!("clear-tx-{i}"));
            rotating.try_push(rec).unwrap();
        }
        assert_eq!(rotating.list().unwrap().len(), 3);
        assert!(!segments::archives(&path).unwrap().is_empty());

        let removed = rotating.clear().unwrap();
        assert_eq!(removed, 3);
        assert!(rotating.list().unwrap().is_empty());
        assert!(segments::archives(&path).unwrap().is_empty());

        let mut after = event();
        after.tx_id = Some("after-clear".into());
        rotating.try_push(after).unwrap();
        assert_eq!(rotating.list().unwrap().len(), 1);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn mask_sensitive_handles_usernames_with_spaces_apostrophes_and_multiple_paths() {
        let samples = [
            (
                r"C:\Users\John Doe\AppData\Local\Codex\app.asar",
                r"C:\Users\***\AppData\Local\Codex\app.asar",
                vec!["John", "Doe"],
            ),
            (
                r"C:\Users\O'Connor\AppData\Local\Codex\app.asar",
                r"C:\Users\***\AppData\Local\Codex\app.asar",
                vec!["O'Connor", "Connor"],
            ),
            (
                r"C:\Users\John O'Connor\AppData\Local\Codex\app.asar",
                r"C:\Users\***\AppData\Local\Codex\app.asar",
                vec!["John", "Connor"],
            ),
            (
                r#"{"targetPath":"C:\\Users\\John Doe\\AppData","home":"C:\\Users\\O'Connor"}"#,
                r#"{"targetPath":"C:\\Users\\***\\AppData","home":"C:\\Users\\***"}"#,
                vec!["John", "Doe", "Connor"],
            ),
            (
                "/Users/Jane O'Neill/Library/Application Support/Claude",
                "/Users/***/Library/Application Support/Claude",
                vec!["Jane", "Neill"],
            ),
            (
                r"copied C:\Users\alice and D:\Users\Bob Smith\Logs",
                r"copied C:\Users\*** and D:\Users\***\Logs",
                vec!["alice", "Bob", "Smith"],
            ),
            (r"C:\Users\John Doe", r"C:\Users\***", vec!["John", "Doe"]),
            (
                r"error for 'C:\Users\O'Connor', retry",
                r"error for 'C:\Users\***', retry",
                vec!["O'Connor", "Connor"],
            ),
            (
                r"failed to open 'C:\Users\Test Surname'",
                r"failed to open 'C:\Users\***'",
                vec!["Test", "Surname"],
            ),
            (
                r"failed to open 'C:\Users\John O'Connor' and 'D:\Users\Bob Smith'",
                r"failed to open 'C:\Users\***' and 'D:\Users\***'",
                vec!["John", "Connor", "Bob", "Smith"],
            ),
            (
                "failed to open '/Users/Jane O'Neill'",
                "failed to open '/Users/***'",
                vec!["Jane", "Neill"],
            ),
            (
                r"failed to open 'C:\Users\D'Élodie Martin'",
                r"failed to open 'C:\Users\***'",
                vec!["Élodie", "Martin"],
            ),
            (
                r"failed to open C:\Users\Test Surname",
                r"failed to open C:\Users\***",
                vec!["Test", "Surname"],
            ),
            (
                r"无法打开 C:\Users\D'Élodie Martin。",
                r"无法打开 C:\Users\***。",
                vec!["Élodie", "Martin"],
            ),
            (
                r"无法规范化路径 C:\Users\Test Surname: Access is denied.",
                r"无法规范化路径 C:\Users\***: Access is denied.",
                vec!["Test", "Surname"],
            ),
            (
                r"无法规范化路径 C:\Users\D'Élodie Martin：拒绝访问",
                r"无法规范化路径 C:\Users\***：拒绝访问",
                vec!["Élodie", "Martin"],
            ),
            (
                "failed to open /Users/Test Surname: Permission denied",
                "failed to open /Users/***: Permission denied",
                vec!["Test", "Surname"],
            ),
            (
                r"C:\Users\alice https://example.com/v1/test",
                r"C:\Users\*** https://***/v1/test",
                vec!["alice", "example.com"],
            ),
            (
                r"C:\Users\Test Surname https://example.com/v1/test",
                r"C:\Users\*** https://***/v1/test",
                vec!["Test", "Surname", "example.com"],
            ),
            (
                "/Users/Test Surname http://example.com/v1/test",
                "/Users/*** http://***/v1/test",
                vec!["Test", "Surname", "example.com"],
            ),
            (
                r"failed to open C:\Users\Test Surname, retry",
                r"failed to open C:\Users\***, retry",
                vec!["Test", "Surname"],
            ),
            (
                r"failed to open C:\Users\D'Élodie Martin; retry",
                r"failed to open C:\Users\***; retry",
                vec!["Élodie", "Martin"],
            ),
            (
                "C:\\Users\\Test Surname\u{3000}http://example.test/v1",
                "C:\\Users\\***\u{3000}http://***/v1",
                vec!["Test", "Surname", "example.test"],
            ),
            (
                "C:\\Users\\Test\u{3000}http://example.test/v1",
                "C:\\Users\\***\u{3000}http://***/v1",
                vec!["Test", "example.test"],
            ),
            (
                "C:\\Users\\Test Surname\thttps://example.test/v1",
                "C:\\Users\\***\thttps://***/v1",
                vec!["Test", "Surname", "example.test"],
            ),
            (
                "C:\\Users\\Test Surname\u{3000}HTTP://example.test/v1",
                "C:\\Users\\***\u{3000}HTTP://***/v1",
                vec!["Test", "Surname", "example.test"],
            ),
            (
                "upstream redirected to HTTPS://API.EXAMPLE.TEST/v1/models",
                "upstream redirected to HTTPS://***/v1/models",
                vec!["API.EXAMPLE.TEST", "EXAMPLE"],
            ),
            (
                "HTTPS://first.example,https://second.example/v1",
                "HTTPS://***,https://***/v1",
                vec!["first.example", "second.example"],
            ),
            (
                "HTTP://a.example;HTTPS://b.example:8443/api (http://[2001:db8::1]:8080/v1)",
                "HTTP://***;HTTPS://***/api (http://***/v1)",
                vec!["a.example", "b.example", "2001:db8"],
            ),
            (
                "目标：https://cn-a.example，http://cn-b.example/v1",
                "目标：https://***，http://***/v1",
                vec!["cn-a.example", "cn-b.example"],
            ),
            (
                "https://service.example?token=secret_tok_987",
                "https://***?***",
                vec!["service.example", "token", "secret_tok_987"],
            ),
            (
                "https://service.example/v1/models?api_key=leak_key_1&x=1#frag_secret",
                "https://***/v1/models?***",
                vec!["service.example", "leak_key_1", "frag_secret"],
            ),
            (
                "https://user:pass,word@service.example/v1",
                "https://***/v1",
                vec!["user", "pass", "word", "service.example"],
            ),
            (
                "https://u:p,w@first.example,https://u2:p2;w2@second.example/v1?token=s2",
                "https://***,https://***/v1?***",
                vec!["p,w", "first.example", "p2;w2", "second.example", "s2"],
            ),
            (
                "Authorization: Bearer super_secret_jwt and sk-live-secret-987654",
                "Authorization: Bearer *** and ***",
                vec!["super_secret_jwt", "sk-live-secret-987654"],
            ),
            (
                "https://user:p'w@service.example/v1",
                "https://***/v1",
                vec!["user", "p'w", "service.example"],
            ),
            (
                "error for 'https://user:p'w@service.example/v1?token=a'b,FICTITIOUS_SUFFIX', retry",
                "error for 'https://***/v1?***', retry",
                vec!["user", "p'w", "service.example", "FICTITIOUS_SUFFIX"],
            ),
            (
                "https://service.example?token=x,FICTITIOUS_SUFFIX",
                "https://***?***",
                vec!["service.example", "token", "FICTITIOUS_SUFFIX"],
            ),
            (
                "https://service.example/v1?token=a;b=c(d)'e,FICTITIOUS_SUFFIX",
                "https://***/v1?***",
                vec!["service.example", "FICTITIOUS_SUFFIX"],
            ),
            (
                "standalone ?token=x,FICTITIOUS_SUFFIX&ok=1 and Bearer tok,suffix;part2",
                "standalone ?token=***&ok=1 and Bearer ***",
                vec!["FICTITIOUS_SUFFIX", "tok,suffix", "part2"],
            ),
            (
                "https://first.example/v1/https://second.example/v1",
                "https://***/v1/https://***/v1",
                vec!["first.example", "second.example"],
            ),
            (
                "https://first.example/v1/http://second.example/v1?token=s1,FICTITIOUS_SUFFIX",
                "https://***/v1/http://***/v1?***",
                vec!["first.example", "second.example", "FICTITIOUS_SUFFIX"],
            ),
            (
                r#"GET "https://service.example/v1" failed"#,
                r#"GET "https://***/v1" failed"#,
                vec!["service.example"],
            ),
        ];

        for (raw, expected, forbidden) in samples {
            let masked = mask_sensitive(raw);
            assert_eq!(masked, expected, "raw={raw}");
            for leak in forbidden {
                assert!(
                    !masked.contains(leak),
                    "masked output leaked '{leak}': raw={raw} -> masked={masked}"
                );
            }
        }

        // Also exercise real `AuditStore::export_json(true)` end-to-end with U+3000 + tab + HTTP://,
        // query tokens with commas, single-quoted/comma passwords, proxy-path nested URLs, and
        // quoted URLs (verifying valid JSON output!).
        let log_path = temp_log("privacy_export_multibyte");
        let base = log_path.parent().unwrap().to_path_buf();
        let _ = fs::remove_dir_all(&base);
        let store = AuditStore::open(log_path);
        let mut rec = event();
        rec.target_path = "C:\\Users\\Test Surname\u{3000}HTTP://example.test/v1".into();
        rec.note = "failed\tC:\\Users\\Test Surname\tHTTPS://first.example,https://second.example/v1 https://service.example?token=x,FICTITIOUS_SUFFIX https://user:p'w@secret-sq.host/v1 https://user:pass,word@secret.host/v1 https://proxy1.example/v1/https://proxy2.example/v1 GET \"https://quoted.example/v1\" failed İstanbul response ?token=FICTITIOUS_SECRET standalone ?token=abc,'FICTITIOUS_QUOTE_SUFFIX https://user:pass。FICTITIOUS_PW@idna-pw.example/v1 https://sub。idna-host.example/v1 无法打开 https://api.example.com/v1。请重试".into();
        store.try_push(rec).unwrap();
        let listed_private = store.list_with_privacy(true).unwrap();
        assert_eq!(listed_private.len(), 1);
        let exported = store.export_json(true).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&exported)
            .expect("AuditStore::export_json(true) must produce valid JSON");
        assert_eq!(parsed.as_array().map(Vec::len), Some(1));
        assert_eq!(
            parsed[0]["note"].as_str(),
            Some(listed_private[0].note.as_str()),
            "list_with_privacy(true) and export_json(true) MUST share identical redaction policy"
        );
        assert_eq!(
            parsed[0]["targetPath"].as_str(),
            Some(listed_private[0].target_path.as_str())
        );
        for leak in [
            "Test",
            "Surname",
            "example.test",
            "first.example",
            "second.example",
            "service.example",
            "FICTITIOUS_SUFFIX",
            "FICTITIOUS_SECRET",
            "FICTITIOUS_QUOTE_SUFFIX",
            "FICTITIOUS_PW",
            "idna-pw.example",
            "idna-host.example",
            "api.example.com",
            "p'w",
            "secret-sq.host",
            "pass",
            "word",
            "secret.host",
            "proxy1.example",
            "proxy2.example",
            "quoted.example",
        ] {
            assert!(
                !exported.contains(leak),
                "AuditStore::export_json(true) leaked '{leak}': {exported}"
            );
            assert!(
                !listed_private[0].note.contains(leak)
                    && !listed_private[0].target_path.contains(leak),
                "AuditStore::list_with_privacy(true) leaked '{leak}': {:?}",
                listed_private[0]
            );
        }
        assert!(exported.contains("。请重试"));
        assert!(exported.contains("HTTP://***/v1"));
        assert!(exported.contains("HTTPS://***,https://***/v1"));
        assert!(exported.contains("https://***?***"));
        assert!(exported.contains("https://***/v1/https://***/v1"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn sanitize_endpoint_url_strips_userinfo_query_and_fragment_credentials() {
        assert_eq!(
            sanitize_endpoint_url_for_audit(
                "https://user:secretpass@api.example.com:8443/v1/models?key=sk-12345&x=1#frag"
            ),
            "https://api.example.com:8443/v1/models"
        );
        assert_eq!(
            sanitize_endpoint_url_for_audit("https://sk-token@api.example.com/v1/models"),
            "https://api.example.com/v1/models"
        );
        assert_eq!(
            sanitize_endpoint_url_for_audit("not a valid url?api_key=sk-secret"),
            "<redacted-invalid-url>"
        );
    }
}
