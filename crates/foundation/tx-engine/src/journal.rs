//! Installation-scoped multi-file WAL transaction journal (`tx-journal.json`), per-transaction `preimages/`,
//! lock-inner re-read, re-entrant crash recovery, and idempotent post-terminal finalization.
//!
//! Terminal finalization also updates the Electron installation BackupSet. This module
//! is an installation lifecycle service, not a standalone generic filesystem transaction API.
//!
//! Strictly separates:
//! - Long-term `BackupSet` (factory/local baseline for user-triggered restore)
//! - Per-transaction `preimages/` (exact pre-op bytes or `existed: false`, used by crash recovery
//!   so Patch A -> Patch B crashes roll back cleanly to Patch A even if rollback itself crashes!)
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::fs_retry::{
    atomic_replace_file_with_tx_id, retry_transient_fs, tx_scoped_sibling_path, write_atomic_json,
    write_synced_bytes,
};
use crate::shared_state::{checked_path, validate_id, TargetLockGuard};
use crate::{
    file_sha256_hex, sha256_hex, AuditFileRecord, AuditRecord, AuditSink, Result, TxError,
};

/// Optional post-commit metadata hook invoked during terminal finalization when a
/// transaction carries `post_commit_patched_hashes` (used by `electron-state` to update
/// active `BackupSet.last_patched_files` idempotently across crashes without coupling
/// `tx-engine` to Electron baselines).
pub trait PostCommitSync {
    fn sync_post_commit(&self, backups_dir: &Path, hashes: BTreeMap<String, String>) -> Result<()>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TxState {
    Preparing,
    Committing,
    RollingBack,
    RecoveryBlockedExternalChange,
    Committed,
    RolledBack,
    ResolvedManually,
}

impl TxState {
    pub fn is_unresolved(self) -> bool {
        matches!(
            self,
            TxState::Preparing
                | TxState::Committing
                | TxState::RollingBack
                | TxState::RecoveryBlockedExternalChange
        )
    }

    pub fn is_terminal(self) -> bool {
        !self.is_unresolved()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TxFileEntry {
    pub role: String,
    pub target_path: String,
    pub existed_before: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_mode: Option<u32>,
    pub expected_before_sha256: Option<String>,
    /// `None` means the transaction deletes the target file.
    pub expected_after_sha256: Option<String>,
    /// Stored filename under `<tx_dir>/<tx_id>/preimages/` when `existed_before == true`.
    pub preimage_filename: Option<String>,
    /// `tx_id`-scoped staged file path (`<target>.cca.<tx_id>.tmp`).
    pub staged_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TxJournal {
    pub schema_version: u32,
    pub tx_id: String,
    pub root_id: String,
    pub app: String,
    pub action: String,
    pub flavor_id: String,
    pub state: TxState,
    pub audit_committed: bool,
    pub temp_cleaned: bool,
    #[serde(default)]
    pub backup_state_synced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_commit_patched_hashes: Option<BTreeMap<String, String>>,
    pub created_at: String,
    pub updated_at: String,
    pub note: String,
    pub block_reason: Option<String>,
    pub files: Vec<TxFileEntry>,
}

/// Desired multi-file write operation passed into the WAL executor.
#[derive(Debug, Clone)]
pub struct StagedFileWrite {
    pub role: String,
    pub target_path: PathBuf,
    /// `Some(bytes)` writes new bytes; `None` deletes the file during commit.
    pub new_bytes: Option<Vec<u8>>,
}

/// Deterministic crash injection hooks for Suite C verification tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    None,
    /// Abort immediately after persisting the first `PREPARING` `tx-journal.json` BEFORE writing
    /// any `preimages/` or `.cca.<tx_id>.tmp` files.
    AfterPreparingJournalBeforePreimages,
    /// Abort right after persisting `PREPARING` and staging `.cca.<tx_id>.tmp` files (no live swap).
    AfterPreparing,
    /// Abort during `COMMITTING` after swapping exactly `usize` files.
    MidCommittingAfter(usize),
    /// Abort right after persisting terminal state (`COMMITTED` or `ROLLED_BACK`) BEFORE writing audit or cleaning temp.
    AfterTerminalBeforeAudit,
    /// Abort right after setting `audit_committed = true` BEFORE cleaning temp files.
    AfterAuditBeforeCleanup,
    /// Abort during `ROLLING_BACK` after restoring `usize` files (tests re-entrant double-interrupted rollback!).
    MidRollingBackAfter(usize),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LockInspectionSummary {
    pub finalized_terminal_tx_ids: Vec<String>,
    pub unresolved_journals: Vec<TxJournal>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryOutcome {
    pub tx_id: String,
    pub final_state: TxState,
    pub rolled_back_files: usize,
    pub detail: String,
}

pub fn journal_dir(tx_root: &Path, tx_id: &str) -> PathBuf {
    tx_root.join(tx_id)
}

pub fn journal_file_path(tx_root: &Path, tx_id: &str) -> PathBuf {
    journal_dir(tx_root, tx_id).join("tx-journal.json")
}

pub fn preimage_file_path(tx_root: &Path, tx_id: &str, filename: &str) -> PathBuf {
    journal_dir(tx_root, tx_id).join("preimages").join(filename)
}

fn save_journal(tx_root: &Path, journal: &mut TxJournal) -> Result<()> {
    journal.updated_at = Utc::now().to_rfc3339();
    let path = journal_file_path(tx_root, &journal.tx_id);
    write_atomic_json(&path, journal, &format!("jrn-{}", journal.tx_id))?;
    Ok(())
}

fn build_orphan_blocked_journal(dir: &Path, root_id: &str, reason: String) -> TxJournal {
    let tx_id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("orphan-tx")
        .to_string();
    let now = Utc::now().to_rfc3339();
    TxJournal {
        schema_version: 1,
        tx_id,
        root_id: root_id.to_string(),
        app: "unknown".into(),
        action: "unknown".into(),
        flavor_id: "unknown".into(),
        state: TxState::RecoveryBlockedExternalChange,
        audit_committed: false,
        temp_cleaned: false,
        backup_state_synced: true,
        post_commit_patched_hashes: None,
        created_at: now.clone(),
        updated_at: now,
        note: "发现缺少或损坏 tx-journal.json 的孤立事务目录".into(),
        block_reason: Some(reason),
        files: Vec::new(),
    }
}

fn transaction_directories(tx_root: &Path) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(tx_root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut directories = Vec::new();
    for entry in entries {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            return Err(TxError::UnsafePath(entry.path().display().to_string()));
        }
        if ty.is_dir() {
            directories.push(entry.path());
        }
    }
    directories.sort();
    Ok(directories)
}

/// Phase A — Strictly READ-ONLY discovery of any unresolved OR unfinalized-terminal journals,
/// including orphan or corrupted `tx/<id>/` directories missing a valid `tx-journal.json`.
/// Performs ZERO filesystem writes. Result is advisory only; decisions MUST re-read inside `TargetLock`.
pub fn discover_pending_journals_readonly(install_state_dir: &Path) -> Result<Vec<TxJournal>> {
    let tx_root = install_state_dir.join("tx");
    let root_id = install_state_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");
    let mut pending = Vec::new();
    let checked_tx = checked_path(&tx_root)?;
    let expected_tx = checked_path(install_state_dir)?.join("tx");
    if checked_tx != expected_tx {
        return Err(TxError::UnsafePath(tx_root.display().to_string()));
    }
    for dir in transaction_directories(&checked_tx)? {
        let id = dir
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| TxError::UnsafePath(dir.display().to_string()))?;
        validate_id(id)?;
        if checked_path(&dir)? != dir
            || checked_path(&dir.join("tx-journal.json"))? != dir.join("tx-journal.json")
        {
            return Err(TxError::UnsafePath(dir.display().to_string()));
        }
        let jpath = dir.join("tx-journal.json");
        if !jpath.is_file() {
            pending.push(build_orphan_blocked_journal(
                &dir,
                root_id,
                format!("发现缺少 tx-journal.json 的孤立事务目录: {}", dir.display()),
            ));
            continue;
        }
        match fs::read(&jpath).and_then(|bytes| {
            serde_json::from_slice::<TxJournal>(&bytes)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        }) {
            Ok(jrn) => {
                if id != jrn.tx_id || root_id != jrn.root_id || jrn.schema_version != 1 {
                    pending.push(build_orphan_blocked_journal(
                        &dir,
                        root_id,
                        "Transaction identity mismatch".into(),
                    ));
                    continue;
                }
                let needs_backup_sync = jrn.state == TxState::Committed
                    && jrn.post_commit_patched_hashes.is_some()
                    && !jrn.backup_state_synced;
                if jrn.state.is_unresolved()
                    || !jrn.audit_committed
                    || !jrn.temp_cleaned
                    || needs_backup_sync
                {
                    pending.push(jrn);
                }
            }
            Err(err) => {
                pending.push(build_orphan_blocked_journal(
                    &dir,
                    root_id,
                    format!("事务日志损坏或无法解析 {}: {err}", jpath.display()),
                ));
            }
        }
    }
    Ok(pending)
}

fn build_terminal_audit_record(journal: &TxJournal) -> AuditRecord {
    let files: Vec<_> = journal
        .files
        .iter()
        .map(|f| AuditFileRecord {
            target_path: f.target_path.clone(),
            before_sha256: f.expected_before_sha256.clone(),
            after_sha256: match journal.state {
                TxState::Committed => f.expected_after_sha256.clone(),
                TxState::RolledBack => f.expected_before_sha256.clone(),
                _ => None,
            },
        })
        .collect();
    let first = files.first();
    let (action, note) = match journal.state {
        TxState::RolledBack => ("crash-recovery-rollback".into(), journal.note.clone()),
        TxState::ResolvedManually => (
            "resolve-blocked-tx".into(),
            journal.block_reason.clone().unwrap_or_default(),
        ),
        _ => (journal.action.clone(), journal.note.clone()),
    };
    AuditRecord {
        timestamp: journal.updated_at.clone(),
        app: journal.app.clone(),
        action,
        tx_id: Some(journal.tx_id.clone()),
        root_id: Some(journal.root_id.clone()),
        target_path: first
            .map(|f| f.target_path.clone())
            .unwrap_or_else(|| journal.root_id.clone()),
        before_sha256: first.and_then(|f| f.before_sha256.clone()),
        after_sha256: first.and_then(|f| f.after_sha256.clone()),
        backup_path: None,
        note,
        files,
    }
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    retry_transient_fs(|| match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    })
}

fn remove_dir_all_if_exists(path: &Path) -> std::io::Result<()> {
    retry_transient_fs(|| match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    })
}

/// Remove all transaction temporary files and `preimages/`.
/// Ignores only `ErrorKind::NotFound`; propagates real I/O errors (e.g. Windows file locks)
/// so `temp_cleaned` is NEVER set to `true` while preimages or temp files remain on disk.
fn cleanup_tx_temp_artifacts(tx_root: &Path, journal: &TxJournal) -> Result<()> {
    let mut first_err: Option<std::io::Error> = None;
    let mut record = |res: std::io::Result<()>| {
        if let Err(e) = res {
            if first_err.is_none() {
                first_err = Some(e);
            }
        }
    };

    for entry in &journal.files {
        let target = PathBuf::from(&entry.target_path);
        record(remove_file_if_exists(Path::new(&entry.staged_path)));
        record(remove_file_if_exists(&tx_scoped_sibling_path(
            &target,
            &journal.tx_id,
            "prev",
        )));
        record(remove_file_if_exists(&tx_scoped_sibling_path(
            &target,
            &journal.tx_id,
            "rb.tmp",
        )));
    }
    let preimages_dir = journal_dir(tx_root, &journal.tx_id).join("preimages");
    record(remove_dir_all_if_exists(&preimages_dir));

    if let Some(err) = first_err {
        return Err(err.into());
    }
    Ok(())
}

/// Complete idempotent post-terminal finalization (backup-state sync + per-file audit append
/// + error-propagating temp cleanup) without touching any live target files.
/// Safe to call repeatedly across crashes/restarts.
fn finalize_terminal_journal(
    tx_root: &Path,
    backups_dir: Option<&Path>,
    journal: &mut TxJournal,
    audit_sink: &dyn AuditSink,
    post_commit_sync: Option<&dyn PostCommitSync>,
    crash_point: CrashPoint,
) -> Result<()> {
    debug_assert!(journal.state.is_terminal());

    if crash_point == CrashPoint::AfterTerminalBeforeAudit {
        return Err(TxError::ValidationFailed(
            "injected crash: AfterTerminalBeforeAudit".into(),
        ));
    }

    if journal.state == TxState::Committed && !journal.backup_state_synced {
        if let Some(hashes) = journal.post_commit_patched_hashes.clone() {
            let sync = post_commit_sync.ok_or_else(|| {
                TxError::ValidationFailed(
                    "Transaction requires post-commit state sync hook before finalization".into(),
                )
            })?;
            let bdir = backups_dir.ok_or_else(|| {
                TxError::ValidationFailed(
                    "Missing backups directory for post-commit state sync".into(),
                )
            })?;
            sync.sync_post_commit(bdir, hashes)?;
        }
        journal.backup_state_synced = true;
        save_journal(tx_root, journal)?;
    }

    if !journal.audit_committed {
        audit_sink
            .append_idempotent(build_terminal_audit_record(journal))
            .map_err(TxError::ValidationFailed)?;
        journal.audit_committed = true;
        save_journal(tx_root, journal)?;
    }

    if crash_point == CrashPoint::AfterAuditBeforeCleanup {
        return Err(TxError::ValidationFailed(
            "injected crash: AfterAuditBeforeCleanup".into(),
        ));
    }

    if !journal.temp_cleaned {
        cleanup_tx_temp_artifacts(tx_root, journal)?;
        journal.temp_cleaned = true;
        save_journal(tx_root, journal)?;
    }

    Ok(())
}

fn validate_state_path(lock: &TargetLockGuard, path: &Path) -> Result<()> {
    // The state root was canonicalized before the kernel lock was acquired.
    if !path.starts_with(lock.install_state_dir()) || checked_path(path)? != path {
        return Err(TxError::UnsafePath(path.display().to_string()));
    }
    Ok(())
}

fn validate_journal(lock: &TargetLockGuard, id: &str, journal: &TxJournal) -> Result<()> {
    validate_id(id)?;
    if journal.schema_version != 1 || journal.tx_id != id || journal.root_id != lock.root_id() {
        return Err(TxError::UnsafePath(
            "Transaction identity does not match locked directory".into(),
        ));
    }
    // Historical journals no longer authorize any mutation. A client upgrade is
    // free to remove or redirect its old resource paths after cleanup completed.
    if journal.state.is_terminal()
        && journal.audit_committed
        && journal.temp_cleaned
        && (journal.state != TxState::Committed
            || journal.backup_state_synced
            || journal.post_commit_patched_hashes.is_none())
    {
        return Ok(());
    }
    let dir = journal_dir(&lock.tx_dir(), id);
    validate_state_path(lock, &dir)?;
    validate_state_path(lock, &dir.join("preimages"))?;
    validate_state_path(lock, &dir.join("tx-journal.json"))?;
    let mut names = HashSet::new();
    for (index, f) in journal.files.iter().enumerate() {
        validate_id(&f.role)?;
        let target = Path::new(&f.target_path);
        let physical = lock.validate_target(target)?;
        // The live file and each derived name must have different identities across all writes.
        let mut register = |path: PathBuf| -> Result<()> {
            #[cfg(windows)]
            let path = PathBuf::from(path.to_string_lossy().to_lowercase());
            if !names.insert(path.clone()) {
                return Err(TxError::UnsafePath(format!(
                    "Overlapping transaction path: {}",
                    path.display()
                )));
            }
            Ok(())
        };
        register(physical.clone())?;
        if Path::new(&f.staged_path) != tx_scoped_sibling_path(target, id, "tmp") {
            return Err(TxError::UnsafePath("Unexpected staged file name".into()));
        }
        for suffix in ["tmp", "prev", "rb.tmp"] {
            let candidate = tx_scoped_sibling_path(target, id, suffix);
            let expected = tx_scoped_sibling_path(&physical, id, suffix);
            if checked_path(&candidate)? != expected {
                return Err(TxError::UnsafePath(candidate.display().to_string()));
            }
            register(expected)?;
        }
        let expected = f
            .existed_before
            .then(|| format!("{index:02}_{}.pre", f.role));
        if f.preimage_filename != expected || f.expected_before_sha256.is_some() != f.existed_before
        {
            return Err(TxError::UnsafePath("Unexpected preimage metadata".into()));
        }
        if let Some(name) = expected {
            validate_state_path(lock, &dir.join("preimages").join(name))?;
        }
    }
    Ok(())
}

/// Load one transaction under its installation lock. Invalid ownership never grants access
/// to files named by the journal; missing or malformed WAL data blocks further writes.
pub fn load_journal_under_lock(lock: &TargetLockGuard, id: &str) -> Result<TxJournal> {
    validate_id(id)?;
    let dir = journal_dir(&lock.tx_dir(), id);
    validate_state_path(lock, &dir)?;
    if !dir.is_dir() {
        return Err(TxError::EntryNotFound(dir.display().to_string()));
    }
    let path = dir.join("tx-journal.json");
    validate_state_path(lock, &path)?;
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(build_orphan_blocked_journal(
                &dir,
                lock.root_id(),
                e.to_string(),
            ));
        }
        Err(e) => return Err(e.into()),
    };
    let journal: TxJournal = match serde_json::from_slice(&bytes) {
        Ok(journal) => journal,
        Err(e) => {
            return Ok(build_orphan_blocked_journal(
                &dir,
                lock.root_id(),
                e.to_string(),
            ))
        }
    };
    validate_journal(lock, id, &journal)?;
    Ok(journal)
}

/// Phase B step ② — MUST be called inside `TargetLockGuard`!
/// Re-reads the shared journal directory from disk, idempotently finalizes any unfinalized
/// terminal journals (ZERO modification of live target files), and returns any unresolved journals
/// (`PREPARING`, `COMMITTING`, `ROLLING_BACK`, `RECOVERY_BLOCKED_EXTERNAL_CHANGE`).
pub fn reread_and_finalize_under_lock(
    lock: &TargetLockGuard,
    audit_sink: &dyn AuditSink,
) -> Result<LockInspectionSummary> {
    reread_and_finalize_under_lock_with_sync(lock, audit_sink, None)
}

pub fn reread_and_finalize_under_lock_with_sync(
    lock: &TargetLockGuard,
    audit_sink: &dyn AuditSink,
    post_commit_sync: Option<&dyn PostCommitSync>,
) -> Result<LockInspectionSummary> {
    let tx_root = lock.tx_dir();
    let mut finalized_terminal_tx_ids = Vec::new();
    let mut unresolved_journals = Vec::new();

    validate_state_path(lock, &tx_root)?;
    let backups_dir = lock.backups_dir();
    for dir in transaction_directories(&tx_root)? {
        let id = dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| TxError::UnsafePath(dir.display().to_string()))?;
        let mut journal = load_journal_under_lock(lock, id)?;
        if journal.state.is_terminal() {
            let needs_backup_sync = journal.state == TxState::Committed
                && journal.post_commit_patched_hashes.is_some()
                && !journal.backup_state_synced;
            if !journal.audit_committed || !journal.temp_cleaned || needs_backup_sync {
                finalize_terminal_journal(
                    &tx_root,
                    Some(&backups_dir),
                    &mut journal,
                    audit_sink,
                    post_commit_sync,
                    CrashPoint::None,
                )?;
                finalized_terminal_tx_ids.push(journal.tx_id);
            }
        } else {
            unresolved_journals.push(journal);
        }
    }

    Ok(LockInspectionSummary {
        finalized_terminal_tx_ids,
        unresolved_journals,
    })
}

fn block_external_change<T>(tx_root: &Path, journal: &mut TxJournal, reason: String) -> Result<T> {
    journal.state = TxState::RecoveryBlockedExternalChange;
    journal.block_reason = Some(reason.clone());
    save_journal(tx_root, journal)?;
    Err(TxError::RecoveryBlockedExternalChange(reason))
}

fn verify_before_commit(
    lock: &TargetLockGuard,
    tx_root: &Path,
    journal: &mut TxJournal,
) -> Result<()> {
    for f in &journal.files {
        lock.validate_target(Path::new(&f.target_path))?;
        if current_disk_sha256(Path::new(&f.target_path))? != f.expected_before_sha256 {
            let reason = format!("Target changed before commit: {}", f.target_path);
            return block_external_change(tx_root, journal, reason);
        }
    }
    Ok(())
}

fn current_disk_sha256(path: &Path) -> Result<Option<String>> {
    match file_sha256_hex(path).map_err(TxError::from) {
        Ok(hash) => Ok(Some(hash)),
        Err(TxError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Guarded, re-entrant crash recovery for one unresolved journal under `TargetLockGuard`.
/// Caller MUST have already verified `PathGuard` for every path in `journal.files` and
/// `ProcessGuard` confirming target client processes are not running.
pub fn recover_journal_under_lock(
    lock: &TargetLockGuard,
    tx_id: &str,
    audit_sink: &dyn AuditSink,
    path_validator: &dyn Fn(&Path) -> std::result::Result<(), String>,
    crash_point: CrashPoint,
) -> Result<RecoveryOutcome> {
    recover_journal_under_lock_with_sync(lock, tx_id, audit_sink, None, path_validator, crash_point)
}

pub fn recover_journal_under_lock_with_sync(
    lock: &TargetLockGuard,
    tx_id: &str,
    audit_sink: &dyn AuditSink,
    post_commit_sync: Option<&dyn PostCommitSync>,
    path_validator: &dyn Fn(&Path) -> std::result::Result<(), String>,
    crash_point: CrashPoint,
) -> Result<RecoveryOutcome> {
    let tx_root = lock.tx_dir();
    let mut journal = load_journal_under_lock(lock, tx_id)?;
    // If another instance already finished this transaction before we acquired the lock,
    // NEVER roll it back — only finalize any pending backup-state/audit/temp cleanup!
    let backups_dir = lock.backups_dir();
    if journal.state.is_terminal() {
        let needs_backup_sync = journal.state == TxState::Committed
            && journal.post_commit_patched_hashes.is_some()
            && !journal.backup_state_synced;
        if !journal.audit_committed || !journal.temp_cleaned || needs_backup_sync {
            finalize_terminal_journal(
                &tx_root,
                Some(&backups_dir),
                &mut journal,
                audit_sink,
                post_commit_sync,
                CrashPoint::None,
            )?;
        }
        return Ok(RecoveryOutcome {
            tx_id: journal.tx_id,
            final_state: journal.state,
            rolled_back_files: 0,
            detail: "锁内重读确认该事务已处于终态，未回滚线上文件。".into(),
        });
    }

    if journal.state == TxState::RecoveryBlockedExternalChange {
        return Err(TxError::RecoveryBlockedExternalChange(
            journal
                .block_reason
                .unwrap_or_else(|| "该事务已处于外部修改受阻态，等待人工处理".into()),
        ));
    }

    for f in &journal.files {
        path_validator(Path::new(&f.target_path)).map_err(TxError::UnsafePath)?;
        path_validator(Path::new(&f.staged_path)).map_err(TxError::UnsafePath)?;
    }
    // PREPARING branch: all targets must still match expected_before_sha256 (or absent if !existed_before).
    if journal.state == TxState::Preparing {
        for f in &journal.files {
            let actual = current_disk_sha256(Path::new(&f.target_path))?;
            let expected = if f.existed_before {
                f.expected_before_sha256.clone()
            } else {
                None
            };
            if actual != expected {
                // External modification detected during PREPARING recovery -> preserve scene & block!
                let reason = format!(
                    "PREPARING 阶段恢复发现目标 {} 已被外部修改（期望 {:?}，实际 {:?}），已保留现场并进入受阻态",
                    f.target_path, expected, actual
                );
                journal.state = TxState::RecoveryBlockedExternalChange;
                journal.block_reason = Some(reason.clone());
                save_journal(&tx_root, &mut journal)?;
                return Err(TxError::RecoveryBlockedExternalChange(reason));
            }
        }

        // All match before -> FIRST persist ROLLED_BACK, THEN audit, THEN cleanup temp & preimages!
        journal.state = TxState::RolledBack;
        journal.audit_committed = false;
        journal.temp_cleaned = false;
        save_journal(&tx_root, &mut journal)?;
        finalize_terminal_journal(
            &tx_root,
            Some(&backups_dir),
            &mut journal,
            audit_sink,
            post_commit_sync,
            crash_point,
        )?;
        return Ok(RecoveryOutcome {
            tx_id: journal.tx_id,
            final_state: TxState::RolledBack,
            rolled_back_files: 0,
            detail: "PREPARING 中断事务目标完好，已先持久化 ROLLED_BACK 并清理临时文件。".into(),
        });
    }

    // COMMITTING / ROLLING_BACK branch: verify EVERY target matches {before, after} AND every preimage matches before!
    for f in &journal.files {
        let actual = current_disk_sha256(Path::new(&f.target_path))?;
        let before_opt = if f.existed_before {
            f.expected_before_sha256.clone()
        } else {
            None
        };
        let after_opt = f.expected_after_sha256.clone();

        if actual != before_opt && actual != after_opt {
            let reason = format!(
                "目标 {} 当前哈希（{:?}）既不匹配事务前（{:?}）也不匹配事务后（{:?}），可能已被外部修改或升级，已保留现场并中止回滚",
                f.target_path, actual, before_opt, after_opt
            );
            journal.state = TxState::RecoveryBlockedExternalChange;
            journal.block_reason = Some(reason.clone());
            save_journal(&tx_root, &mut journal)?;
            return Err(TxError::RecoveryBlockedExternalChange(reason));
        }

        if f.existed_before {
            let Some(pre_name) = &f.preimage_filename else {
                let reason = format!("缺少事务前置快照记录: {}", f.target_path);
                journal.state = TxState::RecoveryBlockedExternalChange;
                journal.block_reason = Some(reason.clone());
                save_journal(&tx_root, &mut journal)?;
                return Err(TxError::RecoveryBlockedExternalChange(reason));
            };
            let pre_path = preimage_file_path(&tx_root, &journal.tx_id, pre_name);
            if !pre_path.is_file() {
                let reason = format!("事务前置快照文件丢失: {}", pre_path.display());
                journal.state = TxState::RecoveryBlockedExternalChange;
                journal.block_reason = Some(reason.clone());
                save_journal(&tx_root, &mut journal)?;
                return Err(TxError::RecoveryBlockedExternalChange(reason));
            }
            let pre_sha = file_sha256_hex(&pre_path)?;
            if Some(pre_sha) != f.expected_before_sha256 {
                let reason = format!("事务前置快照哈希校验失败: {}", pre_path.display());
                journal.state = TxState::RecoveryBlockedExternalChange;
                journal.block_reason = Some(reason.clone());
                save_journal(&tx_root, &mut journal)?;
                return Err(TxError::RecoveryBlockedExternalChange(reason));
            }
        }
    }

    // Enter durable ROLLING_BACK state (idempotent if re-entered after double crash).
    if journal.state != TxState::RollingBack {
        journal.state = TxState::RollingBack;
        save_journal(&tx_root, &mut journal)?;
    }

    let mut rolled_back_files = 0usize;
    for f in &journal.files {
        let target = Path::new(&f.target_path);
        let actual = current_disk_sha256(target)?;
        let before_opt = if f.existed_before {
            f.expected_before_sha256.clone()
        } else {
            None
        };
        if actual == before_opt {
            continue;
        }

        if actual != f.expected_after_sha256 {
            let reason = format!("Target changed during rollback: {}", f.target_path);
            return block_external_change(&tx_root, &mut journal, reason);
        }
        if f.existed_before {
            let pre_name = f.preimage_filename.as_deref().unwrap();
            let pre_path = preimage_file_path(&tx_root, &journal.tx_id, pre_name);
            let pre_bytes = fs::read(&pre_path)?;
            let rb_tmp = tx_scoped_sibling_path(target, &journal.tx_id, "rb.tmp");
            remove_file_if_exists(&rb_tmp)?;
            write_synced_bytes(&rb_tmp, &pre_bytes)?;
            #[cfg(unix)]
            if let Some(mode) = f.unix_mode {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&rb_tmp, fs::Permissions::from_mode(mode & 0o7777))?;
            }
            let rb_sha = file_sha256_hex(&rb_tmp)?;
            if Some(rb_sha) != f.expected_before_sha256 {
                let _ = fs::remove_file(&rb_tmp);
                return Err(TxError::ValidationFailed(format!(
                    "rollback staged temp hash mismatch for {}",
                    f.target_path
                )));
            }
            lock.validate_target(target)?;
            let current = current_disk_sha256(target)?;
            if current == before_opt {
                remove_file_if_exists(&rb_tmp)?;
                continue;
            }
            if current != f.expected_after_sha256 {
                let reason = format!("Target changed while staging rollback: {}", f.target_path);
                return block_external_change(&tx_root, &mut journal, reason);
            }
            if let Err(err) = atomic_replace_file_with_tx_id(&rb_tmp, target, &journal.tx_id) {
                let _ = fs::remove_file(&rb_tmp);
                return Err(err.into());
            }
        } else if target.try_exists()? {
            retry_transient_fs(|| fs::remove_file(target))?;
            crate::fs_retry::sync_parent(target)?;
        }

        rolled_back_files += 1;
        if let CrashPoint::MidRollingBackAfter(limit) = crash_point {
            if rolled_back_files >= limit {
                return Err(TxError::ValidationFailed(format!(
                    "injected crash: MidRollingBackAfter({limit})"
                )));
            }
        }
    }

    // Final verification: every target MUST now match expected_before_sha256 (or absent).
    for f in &journal.files {
        let actual = current_disk_sha256(Path::new(&f.target_path))?;
        let before_opt = if f.existed_before {
            f.expected_before_sha256.clone()
        } else {
            None
        };
        if actual != before_opt {
            return Err(TxError::ValidationFailed(format!(
                "post-rollback verification mismatch on {}",
                f.target_path
            )));
        }
    }

    // STRICT WRITE ORDER: persist ROLLED_BACK FIRST -> idempotent audit -> cleanup temps/preimages.
    journal.state = TxState::RolledBack;
    journal.audit_committed = false;
    journal.temp_cleaned = false;
    save_journal(&tx_root, &mut journal)?;
    finalize_terminal_journal(
        &tx_root,
        Some(&backups_dir),
        &mut journal,
        audit_sink,
        post_commit_sync,
        crash_point,
    )?;

    Ok(RecoveryOutcome {
        tx_id: journal.tx_id,
        final_state: TxState::RolledBack,
        rolled_back_files,
        detail: format!(
            "已可重入回滚 {} 个文件到事务前置快照并持久化 ROLLED_BACK。",
            rolled_back_files
        ),
    })
}

/// Explicitly mark a `RECOVERY_BLOCKED_EXTERNAL_CHANGE` journal as `RESOLVED_MANUALLY`
/// after user inspection, recording an idempotent audit event and cleaning stale temps.
pub fn resolve_blocked_journal_manually_under_lock(
    lock: &TargetLockGuard,
    tx_id: &str,
    resolution_note: &str,
    audit_sink: &dyn AuditSink,
) -> Result<TxJournal> {
    let tx_root = lock.tx_dir();
    let mut journal = load_journal_under_lock(lock, tx_id)?;
    if journal.state != TxState::RecoveryBlockedExternalChange {
        return Err(TxError::ValidationFailed(format!(
            "transaction {tx_id} is in state {:?}, not RecoveryBlockedExternalChange",
            journal.state
        )));
    }
    validate_journal(lock, tx_id, &journal)?;
    journal.state = TxState::ResolvedManually;
    journal.block_reason = Some(resolution_note.to_string());
    journal.audit_committed = false;
    journal.temp_cleaned = false;
    save_journal(&tx_root, &mut journal)?;
    finalize_terminal_journal(
        &tx_root,
        Some(&lock.backups_dir()),
        &mut journal,
        audit_sink,
        None,
        CrashPoint::None,
    )?;
    Ok(journal)
}

/// Execute a durable, multi-file WAL transaction under `TargetLockGuard`:
/// 1. Lock-inner re-read & finalize pending terminals; reject if ANY unresolved journal exists
/// 2. Save per-transaction `preimages/` (exact before bytes or `existed: false`)
/// 3. Persist `PREPARING`, stage & verify ALL `.cca.<tx_id>.tmp` candidates before swapping a single live file
/// 4. Persist `COMMITTING`, swap all files atomically with `tx_id`-scoped `.prev` & Win32 retries
/// 5. Verify final disk SHA-256 of every file
/// 6. Persist `COMMITTED (audit_committed=false, temp_cleaned=false)` -> idempotent audit -> temp/preimage cleanup
pub fn execute_journaled_file_transaction(
    lock: &TargetLockGuard,
    tx_id: &str,
    app: &str,
    action: &str,
    flavor_id: &str,
    note: &str,
    writes: &[StagedFileWrite],
    audit_sink: &dyn AuditSink,
    crash_point: CrashPoint,
) -> Result<(TxJournal, BTreeMap<String, String>)> {
    execute_journaled_file_transaction_with_sync(
        lock,
        tx_id,
        app,
        action,
        flavor_id,
        note,
        writes,
        None,
        audit_sink,
        None,
        crash_point,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_journaled_file_transaction_with_sync(
    lock: &TargetLockGuard,
    tx_id: &str,
    app: &str,
    action: &str,
    flavor_id: &str,
    note: &str,
    writes: &[StagedFileWrite],
    post_commit_patched_hashes: Option<BTreeMap<String, String>>,
    audit_sink: &dyn AuditSink,
    post_commit_sync: Option<&dyn PostCommitSync>,
    crash_point: CrashPoint,
) -> Result<(TxJournal, BTreeMap<String, String>)> {
    execute_with_expected_sources_and_sync(
        lock,
        tx_id,
        app,
        action,
        flavor_id,
        note,
        writes,
        post_commit_patched_hashes,
        None,
        audit_sink,
        post_commit_sync,
        crash_point,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_with_expected_sources_and_sync(
    lock: &TargetLockGuard,
    tx_id: &str,
    app: &str,
    action: &str,
    flavor_id: &str,
    note: &str,
    writes: &[StagedFileWrite],
    post_commit_patched_hashes: Option<BTreeMap<String, String>>,
    expected_sources: Option<&BTreeMap<String, Option<String>>>,
    audit_sink: &dyn AuditSink,
    post_commit_sync: Option<&dyn PostCommitSync>,
    crash_point: CrashPoint,
) -> Result<(TxJournal, BTreeMap<String, String>)> {
    // 1. Lock-inner re-read & finalize any unfinalized terminals; block if any unresolved journal exists!
    let inspection = reread_and_finalize_under_lock_with_sync(lock, audit_sink, post_commit_sync)?;
    if let Some(blocking) = inspection.unresolved_journals.first() {
        return Err(TxError::UnresolvedTransaction {
            tx_id: blocking.tx_id.clone(),
            state: format!("{:?}", blocking.state),
            detail: blocking
                .block_reason
                .clone()
                .unwrap_or_else(|| "存在未完成或受阻事务，请先执行受控恢复".into()),
        });
    }

    let tx_root = lock.tx_dir();

    validate_id(tx_id)?;
    let dir = journal_dir(&tx_root, tx_id);
    validate_state_path(lock, &dir)?;
    if dir.try_exists()? {
        return Err(TxError::ValidationFailed(format!(
            "Transaction already exists: {tx_id}"
        )));
    }
    let mut roles = HashSet::new();
    if writes.iter().any(|w| !roles.insert(&w.role)) {
        return Err(TxError::ValidationFailed(
            "Duplicate file role in transaction".into(),
        ));
    }
    // 2. Read original bytes in memory FIRST (zero writes under `tx/<tx_id>/` until
    //    the initial `PREPARING` `tx-journal.json` is durably persisted!).
    let mut entries = Vec::with_capacity(writes.len());
    let mut pending_preimages: Vec<(String, Vec<u8>, String)> = Vec::new();
    for (idx, w) in writes.iter().enumerate() {
        validate_id(&w.role)?;
        lock.validate_target(&w.target_path)?;
        let existed_before = w.target_path.try_exists()?;
        #[cfg(unix)]
        let unix_mode = if existed_before {
            use std::os::unix::fs::PermissionsExt;
            Some(fs::metadata(&w.target_path)?.permissions().mode() & 0o7777)
        } else {
            None
        };
        #[cfg(not(unix))]
        let unix_mode = None;
        let (expected_before_sha256, preimage_filename) = if existed_before {
            let orig_bytes = retry_transient_fs(|| fs::read(&w.target_path))?;
            let orig_sha = sha256_hex(&orig_bytes);
            let pre_name = format!("{idx:02}_{}.pre", w.role);
            pending_preimages.push((pre_name.clone(), orig_bytes, orig_sha.clone()));
            (Some(orig_sha), Some(pre_name))
        } else {
            (None, None)
        };

        if let Some(expected) = expected_sources.and_then(|sources| sources.get(&w.role)) {
            if &expected_before_sha256 != expected {
                return Err(TxError::RecoveryBlockedExternalChange(format!(
                    "Target changed after baseline inspection: {}",
                    w.target_path.display()
                )));
            }
        }
        let expected_after_sha256 = w.new_bytes.as_ref().map(|b| sha256_hex(b));
        let staged_path = tx_scoped_sibling_path(&w.target_path, tx_id, "tmp");

        entries.push(TxFileEntry {
            role: w.role.clone(),
            target_path: w.target_path.display().to_string(),
            existed_before,
            unix_mode,
            expected_before_sha256,
            expected_after_sha256,
            preimage_filename,
            staged_path: staged_path.display().to_string(),
        });
    }

    let now = Utc::now().to_rfc3339();
    let mut journal = TxJournal {
        schema_version: 1,
        tx_id: tx_id.to_string(),
        root_id: lock.root_id().to_string(),
        app: app.to_string(),
        action: action.to_string(),
        flavor_id: flavor_id.to_string(),
        state: TxState::Preparing,
        audit_committed: false,
        temp_cleaned: false,
        backup_state_synced: post_commit_patched_hashes.is_none(),
        post_commit_patched_hashes,
        created_at: now.clone(),
        updated_at: now,
        note: note.to_string(),
        block_reason: None,
        files: entries,
    };

    validate_journal(lock, tx_id, &journal)?;

    // 3a. Persist initial `PREPARING` journal FIRST so no crash can ever leave an unjournaled
    //     orphan `preimages/` directory on disk.
    save_journal(&tx_root, &mut journal)?;
    if crash_point == CrashPoint::AfterPreparingJournalBeforePreimages {
        return Err(TxError::ValidationFailed(
            "injected crash: AfterPreparingJournalBeforePreimages".into(),
        ));
    }

    // 3b. Persist & SHA-256 verify per-transaction `preimages/` ONLY AFTER `PREPARING` is on disk.
    if !pending_preimages.is_empty() {
        let preimages_dir = journal_dir(&tx_root, tx_id).join("preimages");
        crate::fs_retry::create_synced_directories(&preimages_dir)?;
        for (pre_name, orig_bytes, expected_sha) in pending_preimages {
            let pre_path = preimages_dir.join(&pre_name);
            write_synced_bytes(&pre_path, &orig_bytes)?;
            let actual_pre_sha = file_sha256_hex(&pre_path)?;
            if actual_pre_sha != expected_sha {
                return Err(TxError::ValidationFailed(format!(
                    "preimage SHA-256 mismatch for {pre_name}"
                )));
            }
        }
    }

    // 3c. Stage & verify ALL candidate `.cca.<tx_id>.tmp` files on disk.
    let mut staged_mismatch_target: Option<String> = None;
    for (w, entry) in writes.iter().zip(journal.files.iter()) {
        if let Some(new_bytes) = &w.new_bytes {
            let staged = Path::new(&entry.staged_path);
            write_synced_bytes(staged, new_bytes)?;
            let actual_staged_sha = file_sha256_hex(staged)?;
            if Some(actual_staged_sha) != entry.expected_after_sha256 {
                staged_mismatch_target = Some(entry.target_path.clone());
                break;
            }
        }
    }
    if let Some(target_path) = staged_mismatch_target {
        // Pre-commit validation failed -> persist ROLLED_BACK first, then audit & cleanup!
        journal.state = TxState::RolledBack;
        save_journal(&tx_root, &mut journal)?;
        finalize_terminal_journal(
            &tx_root,
            Some(&lock.backups_dir()),
            &mut journal,
            audit_sink,
            post_commit_sync,
            CrashPoint::None,
        )?;
        return Err(TxError::ValidationFailed(format!(
            "staged candidate SHA-256 mismatch for {target_path}"
        )));
    }

    if crash_point == CrashPoint::AfterPreparing {
        return Err(TxError::ValidationFailed(
            "injected crash: AfterPreparing".into(),
        ));
    }

    // Third-party updaters and editors do not share our lock. Check the entire set
    // before the first swap and each file again immediately before replacing it.
    verify_before_commit(lock, &tx_root, &mut journal)?;
    // 4. Transition to durable COMMITTING and atomically swap all files.
    journal.state = TxState::Committing;
    save_journal(&tx_root, &mut journal)?;

    let mut swapped = 0usize;
    for (w, entry) in writes.iter().zip(journal.files.iter()) {
        let target = Path::new(&entry.target_path);
        let staged = Path::new(&entry.staged_path);
        if w.new_bytes.is_some() && current_disk_sha256(staged)? != entry.expected_after_sha256 {
            let reason = format!("Staged bytes changed before commit: {}", entry.target_path);
            return block_external_change(&tx_root, &mut journal, reason);
        }
        lock.validate_target(target)?;
        if current_disk_sha256(target)? != entry.expected_before_sha256 {
            let reason = format!("Target changed during commit: {}", entry.target_path);
            return block_external_change(&tx_root, &mut journal, reason);
        }
        if w.new_bytes.is_some() {
            atomic_replace_file_with_tx_id(staged, target, tx_id)?;
        } else if target.try_exists()? {
            retry_transient_fs(|| fs::remove_file(target))?;
            crate::fs_retry::sync_parent(target)?;
        }
        swapped += 1;
        if let CrashPoint::MidCommittingAfter(limit) = crash_point {
            if swapped >= limit {
                return Err(TxError::ValidationFailed(format!(
                    "injected crash: MidCommittingAfter({limit})"
                )));
            }
        }
    }

    // 5. Verify final disk SHA-256 of EVERY target file.
    let mut final_hashes = BTreeMap::new();
    for entry in &journal.files {
        let actual = current_disk_sha256(Path::new(&entry.target_path))?;
        if actual != entry.expected_after_sha256 {
            return Err(TxError::ValidationFailed(format!(
                "post-commit SHA-256 verification mismatch on {}",
                entry.target_path
            )));
        }
        if let Some(h) = actual {
            final_hashes.insert(entry.role.clone(), h);
        }
    }

    // 6. STRICT ORDER: persist COMMITTED FIRST -> backup state sync -> idempotent audit -> temp/preimage cleanup!
    journal.state = TxState::Committed;
    journal.audit_committed = false;
    journal.temp_cleaned = false;
    save_journal(&tx_root, &mut journal)?;
    finalize_terminal_journal(
        &tx_root,
        Some(&lock.backups_dir()),
        &mut journal,
        audit_sink,
        post_commit_sync,
        crash_point,
    )?;

    Ok((journal, final_hashes))
}

#[cfg(test)]
mod boundary_tests {
    use super::*;
    use crate::shared_state::SharedStateRoot;

    struct Sink;
    impl AuditSink for Sink {
        fn append_idempotent(&self, _: AuditRecord) -> std::result::Result<(), String> {
            Ok(())
        }
    }

    struct Fixture {
        base: PathBuf,
        install: PathBuf,
        shared: SharedStateRoot,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().join(format!("cca-wal-{name}-{}", std::process::id()));
            let install = base.join("app");
            fs::create_dir_all(&install).unwrap();
            let shared = SharedStateRoot::with_base_dir(base.join("shared"));
            Self {
                base,
                install,
                shared,
            }
        }

        fn lock(&self) -> TargetLockGuard {
            self.shared
                .try_acquire_lock(&self.install, "m1", "test", "inspect")
                .unwrap()
        }

        fn stage(&self, lock: &TargetLockGuard, point: CrashPoint) -> PathBuf {
            let live = self.install.join("resource");
            fs::write(&live, b"before").unwrap();
            let writes = [StagedFileWrite {
                role: "config".into(),
                target_path: live.clone(),
                new_bytes: Some(b"after".to_vec()),
            }];
            let result = execute_journaled_file_transaction(
                lock,
                "tx-sample",
                "demo",
                "localize",
                "m1",
                "",
                &writes,
                &Sink,
                point,
            );
            if point == CrashPoint::None {
                result.unwrap();
            } else {
                assert!(result.is_err());
            }
            live
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn changes_while_staging_preserve_external_bytes_and_block_commit() {
        let fixture = Fixture::new("precommit");
        let lock = fixture.lock();
        let target = fixture.stage(&lock, CrashPoint::AfterPreparing);
        let mut journal = load_journal_under_lock(&lock, "tx-sample").unwrap();
        fs::write(&target, b"saved by editor").unwrap();
        assert!(matches!(
            verify_before_commit(&lock, &lock.tx_dir(), &mut journal),
            Err(TxError::RecoveryBlockedExternalChange(_))
        ));
        assert_eq!(fs::read(target).unwrap(), b"saved by editor");
        assert_eq!(
            load_journal_under_lock(&lock, "tx-sample").unwrap().state,
            TxState::RecoveryBlockedExternalChange
        );
    }

    #[test]
    fn unfinished_journal_requires_matching_owner_and_derived_filenames() {
        let fixture = Fixture::new("binding");
        let lock = fixture.lock();
        fixture.stage(&lock, CrashPoint::AfterTerminalBeforeAudit);
        let mut journal = load_journal_under_lock(&lock, "tx-sample").unwrap();
        let path = journal_file_path(&lock.tx_dir(), &journal.tx_id);
        let id = journal.root_id.clone();
        journal.root_id = "wrong-install".into();
        fs::write(&path, serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(reread_and_finalize_under_lock(&lock, &Sink).is_err());
        journal.root_id = id;
        journal.files[0].staged_path = "old-format-name".into();
        fs::write(&path, serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(reread_and_finalize_under_lock(&lock, &Sink).is_err());
        assert!(!journal.audit_committed);
        assert!(path.parent().unwrap().join("preimages").exists());
    }

    #[test]
    fn historical_journal_does_not_require_old_external_file_authority() {
        let fixture = Fixture::new("history");
        let extra = fixture.base.join("external-config");
        let mut lock = fixture.lock();
        lock.allow_external_file(&extra).unwrap();
        let writes = [StagedFileWrite {
            role: "config".into(),
            target_path: extra.clone(),
            new_bytes: Some(b"config".to_vec()),
        }];
        execute_journaled_file_transaction(
            &lock,
            "tx-old",
            "demo",
            "localize",
            "m1",
            "",
            &writes,
            &Sink,
            CrashPoint::None,
        )
        .unwrap();
        drop(lock);
        let current = fixture.lock();
        assert!(current.validate_target(&extra).is_err());
        assert!(reread_and_finalize_under_lock(&current, &Sink)
            .unwrap()
            .unresolved_journals
            .is_empty());
        let result = recover_journal_under_lock(
            &current,
            "tx-old",
            &Sink,
            &|_| Err("former path retired".into()),
            CrashPoint::None,
        )
        .unwrap();
        assert_eq!(result.final_state, TxState::Committed);
        assert_eq!(fs::read(extra).unwrap(), b"config");
    }

    #[cfg(unix)]
    #[test]
    fn rollback_recreates_deleted_executable_with_original_mode() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new("mode");
        let lock = fixture.lock();
        let live = fixture.install.join("launcher");
        fs::write(&live, b"launcher").unwrap();
        fs::set_permissions(&live, fs::Permissions::from_mode(0o751)).unwrap();
        let writes = [StagedFileWrite {
            role: "launcher".into(),
            target_path: live.clone(),
            new_bytes: None,
        }];
        assert!(execute_journaled_file_transaction(
            &lock,
            "tx-delete",
            "demo",
            "remove",
            "m1",
            "",
            &writes,
            &Sink,
            CrashPoint::MidCommittingAfter(1)
        )
        .is_err());
        recover_journal_under_lock(&lock, "tx-delete", &Sink, &|_| Ok(()), CrashPoint::None)
            .unwrap();
        assert_eq!(
            fs::metadata(&live).unwrap().permissions().mode() & 0o777,
            0o751
        );
    }
}
