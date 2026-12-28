//! Electron 7-state installation baselines, version-bound `BackupSet` management,
//! and versioned ASAR/executable patch and restore transactions built on `tx-engine` and `asar-core`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

mod backup_gc;
mod bundle_signing;
pub use backup_gc::collect_archived_backups;
pub use bundle_signing::{
    has_macho_magic, macos_bundle_write_restriction, preflight_macos_bundle_write,
    PlatformBundleSigner, PreCommitBundleSigner,
};
pub mod baseline;
pub mod error;
pub mod platform_signature;
mod scan_cache;
mod scratch;
pub use scan_cache::{ScanDigestCache, Stamp as FileStamp};
pub mod tx;
pub use scratch::PatchScratch;

pub use baseline::{
    accept_unverified_version_as_local_baseline,
    accept_unverified_version_as_local_baseline_with_bundle_sync,
    backup_needs_macos_bundle_metadata_upgrade, classify_install_baseline,
    classify_install_baseline_with_verified_blockmap, clear_store_provenance_in_state_dir,
    create_versioned_backup_set, create_versioned_backup_set_with_bundle_sync, load_active_backup,
    load_verified_store_blockmap_for_backups_dir, record_last_patched_hashes,
    store_provenance_path_for_state_dir, verify_backup_compatible_for_restore,
    verify_macos_bundle_sync_compatible, write_store_provenance, BackupFileEntry,
    BackupSetManifest, BaselineClassification, BaselineProvenance, CodeSignatureStatus,
    ConservativeDefaultSignatureVerifier, InstallBaselineState, InstallTargetFiles,
    MacosBundleSyncMode, SignatureVerifier, StoreProvenanceRecord,
};
pub use error::{InstallStateError, Result};
pub use platform_signature::{
    build_windows_authenticode_ps_script, build_windows_store_discovery_ps_script,
    build_windows_store_package_ps_script, evaluate_authenticode_report,
    evaluate_macos_codesign_gate, evaluate_windows_store_package_provenance,
    parse_authenticode_json, parse_macos_team_identifier, parse_plist_bundle_identifier,
    parse_windows_store_discovery_json, parse_windows_store_package_json,
    parse_xml_bundle_identifier, AuthenticodeProbeOutput, OfficialPublisherPin,
    PlatformSignatureVerifier, WindowsStorePackageProbe,
};
pub use tx::{
    default_backup_path, execute_versioned_archive_plan_with_precommit,
    execute_versioned_asar_patch, execute_versioned_asar_patch_with_bundle_sync,
    execute_versioned_asar_patch_with_expected_extras, execute_versioned_asar_patch_with_precommit,
    execute_versioned_restore, execute_versioned_restore_with_expected_extras,
    execute_versioned_restore_with_precommit, recover_journal_under_lock,
    reread_and_finalize_under_lock, resolve_blocked_journal_manually_under_lock, ArchiveAction,
    ArchivePlan, ElectronBackupPostCommitSync, VersionedPatchResult,
};
pub use tx_engine::{
    discover_pending_journals_readonly, journal_file_path, load_journal_under_lock,
    preimage_file_path, tx_scoped_sibling_path, AuditFileRecord, AuditRecord, AuditSink,
    CrashPoint, LockInspectionSummary, LockOwnerMetadata, RecoveryOutcome, SharedStateRoot,
    StagedFileWrite, TargetLockGuard, TxFileEntry, TxJournal, TxState,
};

#[cfg(test)]
mod tests;
