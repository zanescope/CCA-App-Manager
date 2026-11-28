//! Durable JSONL audit ledger. Writers serialize replay detection, torn-tail repair and append.
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::PathBuf;

use tx_engine::{
    atomic_replace_file_with_tx_id, create_synced_directories, sync_parent, AuditRecord, AuditSink,
};

pub use crate::redaction::{mask_sensitive, redact_audit_record, sanitize_endpoint_url_for_audit};

const MAX_DISPLAY_RECORDS: usize = 500;

pub struct AuditStore {
    log_path: PathBuf,
}

/// A crash before the newline can leave either a complete event or partial UTF-8/JSON.
#[derive(Default)]
struct Tail {
    valid_len: u64,
    needs_newline: bool,
}

fn scan(file: &File, mut visit: impl FnMut(AuditRecord) -> io::Result<()>) -> io::Result<Tail> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut tail = Tail::default();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(tail);
        }
        let complete = line.last() == Some(&b'\n');
        if !line.iter().all(u8::is_ascii_whitespace) {
            match serde_json::from_slice::<AuditRecord>(&line) {
                Ok(mut record) => {
                    sanitize_record(&mut record);
                    visit(record)?;
                }
                Err(_) if !complete => return Ok(tail),
                Err(err) => return Err(io::Error::new(io::ErrorKind::InvalidData, err)),
            }
        }
        tail.valid_len += line.len() as u64;
        tail.needs_newline = !complete;
    }
}

impl AuditStore {
    pub fn open(log_path: PathBuf) -> Self {
        Self { log_path }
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

    pub fn try_push(&self, record: AuditRecord) -> Result<(), String> {
        self.append_idempotent(record)
    }

    // Use a stable sibling lock: replaying a partially finalized older, per-file journal
    // can require replacing the ledger inode. A lock on that inode would then be lost.
    fn lock_path(&self) -> PathBuf {
        self.log_path.with_added_extension("lock")
    }

    fn read_records(&self, limit: Option<usize>) -> io::Result<Vec<AuditRecord>> {
        let _lock = match File::open(self.lock_path()) {
            Ok(lock) => {
                lock.lock_shared()?;
                Some(lock)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let file = match File::open(&self.log_path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut records = VecDeque::new();
        scan(&file, |r| {
            if limit == Some(records.len()) {
                records.pop_front();
            }
            records.push_back(r);
            Ok(())
        })?;
        Ok(records.into_iter().rev().collect())
    }

    pub fn list(&self) -> Result<Vec<AuditRecord>, String> {
        self.list_with_privacy(false)
    }

    /// Return recent audit records, applying the single unified [`redact_audit_record`] policy
    /// when `privacy_mode` is enabled so unredacted secrets never cross the IPC boundary.
    pub fn list_with_privacy(&self, privacy_mode: bool) -> Result<Vec<AuditRecord>, String> {
        let mut records = self
            .read_records(Some(MAX_DISPLAY_RECORDS))
            .map_err(|e| e.to_string())?;
        if privacy_mode {
            for rec in &mut records {
                redact_audit_record(rec);
            }
        }
        Ok(records)
    }

    pub fn export_json(&self, privacy_mode: bool) -> Result<String, String> {
        let mut records = self.read_records(None).map_err(|e| e.to_string())?;
        if privacy_mode {
            for rec in &mut records {
                redact_audit_record(rec);
            }
        }
        serde_json::to_string_pretty(&records).map_err(|e| e.to_string())
    }

    fn persist(&self, record: &AuditRecord) -> io::Result<()> {
        if let Some(parent) = self.log_path.parent() {
            create_synced_directories(parent)?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.lock_path())?;
        lock.lock()?;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.log_path)?;
        let matches = |r: &AuditRecord| {
            let legacy_rollback = record.action == "crash-recovery-rollback"
                && r.files.is_empty()
                && r.action.ends_with("-rollback");
            // Older per-file rows have no root ID. Match only the targets in this event.
            let same_installation = match (&record.root_id, &r.root_id) {
                (Some(a), Some(b)) => a == b,
                _ => {
                    record.target_path == r.target_path
                        || record.files.iter().any(|f| f.target_path == r.target_path)
                }
            };
            same_installation
                && record.tx_id.is_some()
                && r.tx_id == record.tx_id
                && (r.action == record.action || legacy_rollback)
        };
        let mut found = false;
        let mut legacy = false;
        let tail = scan(&file, |r| {
            if matches(&r) {
                found = true;
                legacy |= r.files.is_empty() && !record.files.is_empty();
            }
            Ok(())
        })?;

        if legacy {
            // Recover a legacy WAL that already wrote one or more per-file rows.
            // Retain unrelated history while replacing that group by one complete event.
            let tmp = self.log_path.with_added_extension("upgrade.tmp");
            match fs::remove_file(&tmp) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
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
            #[cfg(unix)]
            staged.set_permissions(file.metadata()?.permissions())?;
            file.rewind()?;
            scan(&file, |r| {
                if !matches(&r) {
                    write_event(&mut staged, &r)?;
                }
                Ok(())
            })?;
            write_event(&mut staged, record)?;
            staged.sync_all()?;
            drop(staged);
            drop(file);
            atomic_replace_file_with_tx_id(&tmp, &self.log_path, "audit-upgrade")?;
            return Ok(());
        }

        if file.metadata()?.len() != tail.valid_len {
            file.set_len(tail.valid_len)?;
        }
        file.seek(SeekFrom::End(0))?;
        if tail.needs_newline {
            file.write_all(b"\n")?;
        }
        if !found {
            write_event(&mut file, record)?;
        }
        // Also sync a replay: the previous writer may have failed its own sync.
        file.sync_all()?;
        sync_parent(&self.log_path)
    }
}

fn write_event(file: &mut File, record: &AuditRecord) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(record)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

impl AuditSink for AuditStore {
    fn append_idempotent(&self, mut record: AuditRecord) -> Result<(), String> {
        sanitize_record(&mut record);
        self.persist(&record)
            .map_err(|e| format!("persist audit log failed: {e}"))
    }
}

fn sanitize_record(record: &mut AuditRecord) {
    if record.action == "verify-models" {
        record.target_path = sanitize_endpoint_url_for_audit(&record.target_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tx_engine::{
        execute_journaled_file_transaction, load_journal_under_lock,
        reread_and_finalize_under_lock, AuditFileRecord, CrashPoint, SharedStateRoot,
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
    #[ignore = "child process of audit_replay_across_processes"]
    fn child_persist_audit() {
        struct ExitAfterSync(AuditStore);
        impl AuditSink for ExitAfterSync {
            fn append_idempotent(&self, record: AuditRecord) -> Result<(), String> {
                self.0.try_push(record)?;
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
                new_bytes: Some(vec![2]),
            })
            .collect();
        execute_journaled_file_transaction(
            &lock,
            "tx-exit",
            "codex",
            "localize",
            "writer",
            "",
            &writes,
            &ExitAfterSync(AuditStore::open(path)),
            CrashPoint::None,
        )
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
        let lock = shared
            .try_acquire_lock(&app, "recovery", "boot", "recover")
            .unwrap();
        let journal = load_journal_under_lock(&lock, "tx-exit").unwrap();
        assert_eq!(journal.state, TxState::Committed);
        assert!(!journal.audit_committed && !journal.temp_cleaned);
        reread_and_finalize_under_lock(&lock, &store).unwrap();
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
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
        assert_eq!(reopened.list().unwrap()[0].files.len(), 2);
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
