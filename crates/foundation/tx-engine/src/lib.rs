//! Generic cross-process locking, transient Windows filesystem retries, atomic replacement,
//! recoverable multi-file WAL journals, and audit record schemas.
//!
//! Completely independent of Electron, ASAR, or specific client products.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub mod audit;
pub mod error;
#[doc(hidden)]
pub mod fault_injection;
mod file_lock;
pub use file_lock::{lock_file, lock_file_for, lock_file_shared};
pub mod fs_retry;
pub mod hash;
pub mod journal;
#[cfg(unix)]
pub mod private_store;
pub mod process_capture;
mod scratch;
mod tree;
pub use tree::{ensure_tree_has_no_links, remove_tree_no_links};
mod tx_id;
pub use tx_id::next_tx_id;
pub mod shared_state;
pub use scratch::LockedScratch;

pub use audit::{AuditFileRecord, AuditRecord, AuditSink};
pub use error::{Result, TxError};
pub use fs_retry::{
    atomic_replace_file_with_tx_id, copy_synced_with_hash, create_synced_directories,
    is_transient_windows_fs_error, publish_new, retry_transient_fs, retry_transient_fs_with_delays,
    sync_parent, tx_scoped_sibling_path, write_atomic_json, write_synced_bytes,
    WINDOWS_FS_RETRY_DELAYS_MS,
};
pub use hash::{file_sha256_hex, is_sha256_hex, sha256_hex};
pub use journal::{
    discover_pending_journals_readonly, existing_journal_dir, journal_dir, journal_file_path,
    load_journal_under_lock, preimage_file_path, recover_journal_under_lock,
    recover_journal_under_lock_with_sync, require_new_tx_id, reread_and_finalize_under_lock,
    reread_and_finalize_under_lock_with_sync, resolve_blocked_journal_manually_under_lock,
    CrashPoint, LockInspectionSummary, PostCommitSync, RecoveryOutcome, StagedFileWrite,
    StagedPayload, TxFileEntry, TxJournal, TxRequest, TxState, TX_JOURNAL_VERSION,
};
pub use process_capture::{
    decode_process_output, run_command_captured, ProcessCaptureConfig, ProcessCaptureError,
    ProcessCaptureOutput,
};
pub use shared_state::{
    canonical_install_root_id, checked_path, has_pending_backup_work, validate_id,
    LockOwnerMetadata, SharedStateRoot, TargetLockGuard,
};
