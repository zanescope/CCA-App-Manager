//! High-level versioned ASAR patch and restore transactions built on `tx-engine`,
//! 7-state `BackupSet` baselines, and `asar-core`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

mod archive;
use archive::Input;
pub use archive::{ArchiveAction, ArchivePlan};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::baseline::{
    backup_stored_file_path, classify_install_baseline,
    create_versioned_backup_set_with_bundle_sync, discover_macos_bundle_sync_targets,
    record_last_patched_hashes_in_dir, verified_restore_basis,
    verify_macos_bundle_headers_from_plist_bytes, BaselineClassification, BaselineProvenance,
    InstallBaselineState, InstallTargetFiles, MacosBundleSyncMode, SignatureVerifier,
};
use crate::{InstallStateError, Result};
use asar_core::integrity::{
    compute_macos_integrity_dictionary_digest, sync_embedded_asar_hash_file,
    sync_framework_slots_file, sync_macos_plist_bytes_asar_integrity,
};
use asar_core::parser::sha256_hex;
use asar_core::{open_header, patch_asar_to_staged_file, AsarPatchSpec};
use tx_engine::StagedPayload;
use tx_engine::{
    AuditSink, LockInspectionSummary, PostCommitSync, RecoveryOutcome, StagedFileWrite,
    TargetLockGuard, TxError, TxJournal, TxRequest,
};

/// Post-commit hook wiring `tx-engine` terminal finalization back into Electron's `BackupSet`.
pub struct ElectronBackupPostCommitSync;

impl PostCommitSync for ElectronBackupPostCommitSync {
    fn sync_post_commit(
        &self,
        state_dir: &Path,
        payload: &serde_json::Value,
    ) -> tx_engine::Result<()> {
        let hashes = serde_json::from_value(payload.clone())?;
        let _ = record_last_patched_hashes_in_dir(&state_dir.join("backups"), hashes)
            .map_err(|err| TxError::ValidationFailed(err.to_string()))?;
        Ok(())
    }
}

/// Electron-aware wrapper around `tx_engine::reread_and_finalize_under_lock_with_sync`.
pub fn reread_and_finalize_under_lock(
    lock: &TargetLockGuard,
    audit_sink: &dyn AuditSink,
) -> Result<LockInspectionSummary> {
    crate::bundle_signing::recover_backup_expansion(lock)?;
    crate::PatchScratch::reclaim_abandoned(lock)?;
    Ok(tx_engine::reread_and_finalize_under_lock_with_sync(
        lock,
        audit_sink,
        Some(&ElectronBackupPostCommitSync),
    )?)
}

/// Electron-aware wrapper around `tx_engine::recover_journal_under_lock_with_sync`.
pub fn recover_journal_under_lock(
    lock: &TargetLockGuard,
    tx_id: &str,
    audit_sink: &dyn AuditSink,
    path_validator: &dyn Fn(&Path) -> std::result::Result<(), String>,
) -> Result<RecoveryOutcome> {
    crate::bundle_signing::recover_backup_expansion(lock)?;
    crate::PatchScratch::reclaim_abandoned(lock)?;
    Ok(tx_engine::recover_journal_under_lock_with_sync(
        lock,
        tx_id,
        audit_sink,
        Some(&ElectronBackupPostCommitSync),
        path_validator,
    )?)
}

/// Electron-aware wrapper around `tx_engine::resolve_blocked_journal_manually_under_lock`.
pub fn resolve_blocked_journal_manually_under_lock(
    lock: &TargetLockGuard,
    tx_id: &str,
    resolution_note: &str,
    audit_sink: &dyn AuditSink,
) -> Result<TxJournal> {
    Ok(tx_engine::resolve_blocked_journal_manually_under_lock(
        lock,
        tx_id,
        resolution_note,
        audit_sink,
    )?)
}

/// Legacy unversioned `.cca.bak` sidecar path — retained solely to detect and warn
/// about stale backups left by earlier prototypes; never used for restore.
pub fn default_backup_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".cca.bak");
    PathBuf::from(os)
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionedPatchResult {
    pub tx_id: String,
    pub baseline_state_before: InstallBaselineState,
    pub backup_id: String,
    pub baseline_provenance: BaselineProvenance,
    pub new_primary_header_sha256: String,
    pub replaced_count: usize,
    pub inserted_count: usize,
    pub journal: TxJournal,
}

fn checked_copy(source: &Path, destination: &Path, expected: Option<&String>) -> Result<String> {
    let hash = tx_engine::copy_synced_with_hash(source, destination)?;
    if expected.is_some_and(|v| *v != hash) {
        return Err(InstallStateError::RecoveryBlockedExternalChange(format!(
            "Target changed after baseline inspection: {}",
            source.display()
        )));
    }
    Ok(hash)
}

fn validate_start(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    tx_id: &str,
    extra: &[StagedFileWrite],
    audit: &dyn AuditSink,
) -> Result<()> {
    tx_engine::validate_id(tx_id)?;
    if tx_engine::canonical_install_root_id(&target.install_root)?.1 != lock.root_id() {
        return Err(InstallStateError::UnsafePath(
            "Installation does not match held lock".into(),
        ));
    }
    for path in std::iter::once(&target.primary_asar)
        .chain(target.secondary_asar.iter())
        .chain(target.exe_path.iter())
        .chain(extra.iter().map(|f| &f.target_path))
    {
        lock.validate_target(path)?;
    }
    // Code-signature metadata belongs to the platform bundle transaction. A generic
    // extra write cannot change Info.plist, the framework, or any other bundle member.
    let root = target.install_root.canonicalize()?;
    if let Some(bundle) = root
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
    {
        for write in extra {
            if lock
                .validate_target(&write.target_path)?
                .starts_with(bundle)
            {
                return Err(InstallStateError::UnsafePath(
                    "Additional bundle writes require a signature-aware operation".into(),
                ));
            }
        }
    }
    if let Some(journal) = reread_and_finalize_under_lock(lock, audit)?
        .unresolved_journals
        .into_iter()
        .next()
    {
        return Err(InstallStateError::UnresolvedTransaction {
            tx_id: journal.tx_id,
            state: format!("{:?}", journal.state),
            detail: journal.block_reason.unwrap_or_default(),
        });
    }
    tx_engine::require_new_tx_id(lock, tx_id)?;
    Ok(())
}

fn verify_reviewed_core(
    classification: &BaselineClassification,
    reviewed: Option<&BTreeMap<String, Option<String>>>,
) -> Result<()> {
    for (role, expected) in reviewed.into_iter().flatten() {
        if matches!(role.as_str(), "primary_asar" | "secondary_asar" | "exe")
            && classification.current_file_hashes.get(role) != expected.as_ref()
        {
            return Err(InstallStateError::RecoveryBlockedExternalChange(format!(
                "Target changed after preview: {role}"
            )));
        }
    }
    Ok(())
}

/// High-level versioned ASAR + EXE transactional patch executing under `TargetLockGuard`:
/// 1. Classifies installation into the 7 canonical baseline states
/// 2. Rejects `UnknownModified`, `UpgradeIncomplete`, and `UnverifiedVersionChange` (retaining old BackupSet!)
/// 3. Creates/reuses version-bound `BackupSet` (archiving old BackupSet ONLY on `VerifiedUpstreamUpgrade`)
/// 4. Builds & self-verifies patched ASAR + in-place synced EXE bytes in memory
/// 5. Commits all files atomically via `execute_journaled_file_transaction` (with per-tx `preimages/`)
/// 6. Updates `last_patched_files` on the active `BackupSet`
#[allow(clippy::too_many_arguments)]
pub fn execute_versioned_asar_patch(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    primary_spec: &AsarPatchSpec,
    secondary_spec: Option<&AsarPatchSpec>,
    extra_writes: &[StagedFileWrite],
    tx_id: &str,
    flavor_id: &str,
    note: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
) -> Result<VersionedPatchResult> {
    execute_versioned_asar_patch_with_precommit(
        lock,
        target,
        primary_spec,
        secondary_spec,
        extra_writes,
        None,
        MacosBundleSyncMode::Disabled,
        tx_id,
        flavor_id,
        note,
        sig_verifier,
        audit_sink,
        &crate::PlatformBundleSigner,
        &mut || Ok(()),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_versioned_asar_patch_with_expected_extras(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    primary_spec: &AsarPatchSpec,
    secondary_spec: Option<&AsarPatchSpec>,
    extra_writes: &[StagedFileWrite],
    extra_expected_before: Option<&std::collections::BTreeMap<String, Option<String>>>,
    tx_id: &str,
    flavor_id: &str,
    note: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
) -> Result<VersionedPatchResult> {
    execute_versioned_asar_patch_with_bundle_sync(
        lock,
        target,
        primary_spec,
        secondary_spec,
        extra_writes,
        extra_expected_before,
        MacosBundleSyncMode::Disabled,
        tx_id,
        flavor_id,
        note,
        sig_verifier,
        audit_sink,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_versioned_asar_patch_with_bundle_sync(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    primary_spec: &AsarPatchSpec,
    secondary_spec: Option<&AsarPatchSpec>,
    extra_writes: &[StagedFileWrite],
    extra_expected_before: Option<&std::collections::BTreeMap<String, Option<String>>>,
    bundle_sync: MacosBundleSyncMode,
    tx_id: &str,
    flavor_id: &str,
    note: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
) -> Result<VersionedPatchResult> {
    execute_versioned_asar_patch_with_precommit(
        lock,
        target,
        primary_spec,
        secondary_spec,
        extra_writes,
        extra_expected_before,
        bundle_sync,
        tx_id,
        flavor_id,
        note,
        sig_verifier,
        audit_sink,
        &crate::PlatformBundleSigner,
        &mut || Ok(()),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_versioned_asar_patch_with_precommit(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    primary_spec: &AsarPatchSpec,
    secondary_spec: Option<&AsarPatchSpec>,
    extra_writes: &[StagedFileWrite],
    extra_expected_before: Option<&std::collections::BTreeMap<String, Option<String>>>,
    bundle_sync: MacosBundleSyncMode,
    tx_id: &str,
    flavor_id: &str,
    note: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
    signer: &dyn crate::PreCommitBundleSigner,
    enter_committing: &mut dyn FnMut() -> tx_engine::Result<()>,
) -> Result<VersionedPatchResult> {
    execute_pinned_patch(
        lock,
        target,
        Input::Current(primary_spec),
        secondary_spec.map(Input::Current),
        extra_writes,
        extra_expected_before,
        bundle_sync,
        tx_id,
        flavor_id,
        note,
        sig_verifier,
        audit_sink,
        signer,
        enter_committing,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_versioned_archive_plan_with_precommit(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    primary_spec: &ArchivePlan,
    secondary_spec: Option<&ArchivePlan>,
    extra_writes: &[StagedFileWrite],
    extra_expected_before: Option<&std::collections::BTreeMap<String, Option<String>>>,
    bundle_sync: MacosBundleSyncMode,
    tx_id: &str,
    flavor_id: &str,
    note: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
    signer: &dyn crate::PreCommitBundleSigner,
    enter_committing: &mut dyn FnMut() -> tx_engine::Result<()>,
) -> Result<VersionedPatchResult> {
    execute_pinned_patch(
        lock,
        target,
        Input::Planned(primary_spec),
        secondary_spec.map(Input::Planned),
        extra_writes,
        extra_expected_before,
        bundle_sync,
        tx_id,
        flavor_id,
        note,
        sig_verifier,
        audit_sink,
        signer,
        enter_committing,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_pinned_patch(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    primary_spec: Input<'_>,
    secondary_spec: Option<Input<'_>>,
    extra_writes: &[StagedFileWrite],
    extra_expected_before: Option<&std::collections::BTreeMap<String, Option<String>>>,
    bundle_sync: MacosBundleSyncMode,
    tx_id: &str,
    flavor_id: &str,
    note: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
    signer: &dyn crate::PreCommitBundleSigner,
    enter_committing: &mut dyn FnMut() -> tx_engine::Result<()>,
) -> Result<VersionedPatchResult> {
    validate_start(lock, target, tx_id, extra_writes, audit_sink)?;
    let backups_dir = lock.backups_dir();
    let classification: BaselineClassification =
        classify_install_baseline(target, &backups_dir, sig_verifier)?;
    verify_reviewed_core(&classification, extra_expected_before)?;
    primary_spec.verify_live("primary_asar", &classification)?;
    if let Some(second) = secondary_spec {
        if target.secondary_asar.is_none() {
            return Err(InstallStateError::UnsafePath(
                "归档计划缺少副包目标。".into(),
            ));
        }
        second.verify_live("secondary_asar", &classification)?;
    }

    let requires_signing = crate::bundle_signing::signing_required(target, bundle_sync, signer)?;
    if requires_signing {
        signer.verify_source(target, &classification)?;
    }
    let bundle_targets = discover_macos_bundle_sync_targets(target, bundle_sync)?;

    let mut backup_manifest = match classification.state {
        InstallBaselineState::UnknownModified
        | InstallBaselineState::UpgradeIncomplete
        | InstallBaselineState::UnverifiedVersionChange => {
            return Err(InstallStateError::BaselineBlocked {
                state: classification.state,
                signature_failed: matches!(
                    classification.signature_status,
                    crate::CodeSignatureStatus::VerificationFailed { .. }
                ),
                detail: classification.detail,
            });
        }
        InstallBaselineState::VerifiedOfficialBaseline => match &classification.active_backup {
            Some(existing) => {
                crate::baseline::verify_backup_contents(&backups_dir, existing)?;
                if crate::baseline::backup_needs_macos_bundle_metadata_upgrade(
                    target,
                    existing,
                    bundle_sync,
                )? {
                    let upgrade_id = if existing.backup_id == format!("bak-{tx_id}") {
                        format!("bak-meta-{tx_id}")
                    } else {
                        format!("bak-{tx_id}")
                    };
                    create_versioned_backup_set_with_bundle_sync(
                        lock,
                        target,
                        &classification,
                        existing.baseline_provenance,
                        &upgrade_id,
                        true,
                        bundle_sync,
                    )?
                } else {
                    existing.clone()
                }
            }
            None => create_versioned_backup_set_with_bundle_sync(
                lock,
                target,
                &classification,
                BaselineProvenance::VerifiedOfficialBaseline,
                &format!("bak-{tx_id}"),
                false,
                bundle_sync,
            )?,
        },
        InstallBaselineState::RecordedLocalInitialBaseline => match &classification.active_backup {
            Some(existing) => {
                crate::baseline::verify_backup_contents(&backups_dir, existing)?;
                if crate::baseline::backup_needs_macos_bundle_metadata_upgrade(
                    target,
                    existing,
                    bundle_sync,
                )? {
                    let upgrade_id = if existing.backup_id == format!("bak-{tx_id}") {
                        format!("bak-meta-{tx_id}")
                    } else {
                        format!("bak-{tx_id}")
                    };
                    create_versioned_backup_set_with_bundle_sync(
                        lock,
                        target,
                        &classification,
                        existing.baseline_provenance,
                        &upgrade_id,
                        true,
                        bundle_sync,
                    )?
                } else {
                    existing.clone()
                }
            }
            None => create_versioned_backup_set_with_bundle_sync(
                lock,
                target,
                &classification,
                BaselineProvenance::RecordedLocalInitialBaseline,
                &format!("bak-{tx_id}"),
                false,
                bundle_sync,
            )?,
        },
        InstallBaselineState::VerifiedUpstreamUpgrade => {
            create_versioned_backup_set_with_bundle_sync(
                lock,
                target,
                &classification,
                BaselineProvenance::VerifiedOfficialBaseline,
                &format!("bak-{tx_id}"),
                true,
                bundle_sync,
            )?
        }
        InstallBaselineState::PatchedByCca => {
            let existing = classification.active_backup.clone().ok_or_else(|| {
                InstallStateError::MissingBackup("active BackupSet missing for PatchedByCca".into())
            })?;
            crate::baseline::verify_backup_contents(&backups_dir, &existing)?;
            existing
        }
    };

    crate::collect_archived_backups(lock, audit_sink)?;
    if let Some(ref bundle) = bundle_targets {
        if !backup_manifest.files.iter().any(|f| f.role == "info_plist") {
            return Err(InstallStateError::IncompatibleBackup(
                "已有备份集缺少 Contents/Info.plist 原版备份，已拒绝修改 macOS 应用包完整性元数据。".into(),
            ));
        }
        if bundle.electron_framework.is_some()
            && !backup_manifest
                .files
                .iter()
                .any(|f| f.role == "electron_framework")
        {
            return Err(InstallStateError::IncompatibleBackup(
                "已有备份集缺少 Electron Framework 原版备份，已拒绝修改 macOS 框架完整性哈希。"
                    .into(),
            ));
        }
    }

    // Gate-free Codex releases can use their own locale through config.toml.
    // Repacking an empty plan would normalize the ASAR header and invalidate
    // a perfectly good Developer ID signature. Keep the external writes in
    // the same audited transaction, including the process and hash guards.
    if requires_signing
        && target.app == "codex"
        && target.exe_path.is_none()
        && target.secondary_asar.is_none()
        && secondary_spec.is_none()
        && primary_spec.keep()
        && matches!(
            classification.signature_status,
            crate::CodeSignatureStatus::VerifiedOfficial { .. }
        )
        && matches!(
            classification.state,
            InstallBaselineState::VerifiedOfficialBaseline
                | InstallBaselineState::VerifiedUpstreamUpgrade
        )
    {
        let archive = open_header(&target.primary_asar)?;
        if let Input::Current(spec) = primary_spec {
            spec.verify_source(&archive)?;
        }
        archive.verify_integrity()?;
        crate::verify_macos_bundle_sync_compatible(
            target,
            &classification.current_header_hashes,
            bundle_sync,
        )?;
        let hashes: BTreeMap<_, _> = backup_manifest
            .files
            .iter()
            .map(|entry| (entry.role.clone(), entry.original_sha256.clone()))
            .collect();
        let sources = extra_expected_before.cloned().unwrap_or_default();
        let (journal, _) = TxRequest::new(tx_id, &target.app, "localize", flavor_id, extra_writes)
            .note(note)
            .expected_sources(&sources)
            .before_commit(enter_committing)
            .post_commit(serde_json::to_value(hashes)?, &ElectronBackupPostCommitSync)
            .execute(lock, audit_sink)?;
        return Ok(VersionedPatchResult {
            tx_id: tx_id.to_string(),
            baseline_state_before: classification.state,
            backup_id: backup_manifest.backup_id,
            baseline_provenance: backup_manifest.baseline_provenance,
            new_primary_header_sha256: archive.header_sha256(),
            replaced_count: 0,
            inserted_count: 0,
            journal,
        });
    }

    let scratch = crate::PatchScratch::repacking(lock)?;
    let mut writes = Vec::new();
    let primary_outcome = primary_spec.stage(
        "primary_asar",
        &target.primary_asar,
        scratch.path().join("primary.asar"),
        &backups_dir,
        &backup_manifest,
        &mut writes,
    )?;
    let mut replaced_count = primary_outcome.replaced_count;
    let mut inserted_count = primary_outcome.inserted_count;
    let mut expected_core_patched =
        BTreeMap::from([("primary_asar".to_owned(), primary_outcome.archive_sha256)]);
    let mut secondary_header_sha = None;
    if let (Some(sec_path), Some(spec)) = (&target.secondary_asar, secondary_spec) {
        let result = spec.stage(
            "secondary_asar",
            sec_path,
            scratch.path().join("secondary.asar"),
            &backups_dir,
            &backup_manifest,
            &mut writes,
        )?;
        replaced_count += result.replaced_count;
        inserted_count += result.inserted_count;
        secondary_header_sha = Some(result.header_sha256);
        expected_core_patched.insert("secondary_asar".into(), result.archive_sha256);
    }
    let changed = !writes.is_empty();

    if let Some(exe_path) = target.exe_path.as_ref().filter(|_| changed) {
        let staged = scratch.path().join("launcher");
        checked_copy(
            exe_path,
            &staged,
            classification.current_file_hashes.get("exe"),
        )?;
        let primary_name = target
            .primary_asar
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("app.asar");
        sync_embedded_asar_hash_file(&staged, primary_name, &primary_outcome.header_sha256)?;
        if let (Some(sec_path), Some(hash)) = (&target.secondary_asar, &secondary_header_sha) {
            let name = sec_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("ion-dist.asar");
            sync_embedded_asar_hash_file(&staged, name, hash)?;
        }
        writes.push(StagedFileWrite {
            role: "exe".into(),
            target_path: exe_path.clone(),
            payload: Some(StagedPayload::TempFile(staged)),
        });
    }

    let mut candidate_headers = classification.current_header_hashes.clone();
    candidate_headers.insert("primary_asar".into(), primary_outcome.header_sha256.clone());
    if let Some(ref secondary) = secondary_header_sha {
        candidate_headers.insert("secondary_asar".into(), secondary.clone());
    }

    let mut expected_sources: std::collections::BTreeMap<String, Option<String>> = classification
        .current_file_hashes
        .iter()
        .map(|(k, v)| (k.clone(), Some(v.clone())))
        .collect();

    if let Some(bundle) = bundle_targets.as_ref().filter(|_| changed) {
        lock.validate_target(&bundle.info_plist)?;
        let orig_plist_bytes = fs::read(&bundle.info_plist)?;
        let orig_plist_sha = sha256_hex(&orig_plist_bytes);
        if let Some(classified_sha) = classification.current_file_hashes.get("info_plist") {
            if classified_sha != &orig_plist_sha {
                return Err(InstallStateError::RecoveryBlockedExternalChange(format!(
                    "Target changed after baseline inspection: {}",
                    bundle.info_plist.display()
                )));
            }
        }
        expected_sources.insert("info_plist".into(), Some(orig_plist_sha));

        let contents_canon = fs::canonicalize(&bundle.contents_dir)?;
        let mut plist_updates = BTreeMap::new();
        let primary_rel = fs::canonicalize(&target.primary_asar)?
            .strip_prefix(&contents_canon)
            .map_err(|_| InstallStateError::UnsafePath(target.primary_asar.display().to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
        plist_updates.insert(primary_rel, primary_outcome.header_sha256.clone());
        if let (Some(sec_path), Some(sec_hash)) = (&target.secondary_asar, &secondary_header_sha) {
            let sec_rel = fs::canonicalize(sec_path)?
                .strip_prefix(&contents_canon)
                .map_err(|_| InstallStateError::UnsafePath(sec_path.display().to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            plist_updates.insert(sec_rel, sec_hash.clone());
        }
        let (new_plist_bytes, updated_entries) =
            sync_macos_plist_bytes_asar_integrity(&orig_plist_bytes, &plist_updates)?;
        verify_macos_bundle_headers_from_plist_bytes(
            target,
            &bundle.bundle_root,
            &new_plist_bytes,
            &candidate_headers,
        )?;
        writes.push(StagedFileWrite {
            role: "info_plist".into(),
            target_path: bundle.info_plist.clone(),
            payload: Some(new_plist_bytes.into()),
        });

        if let Some(fw_path) = &bundle.electron_framework {
            lock.validate_target(fw_path)?;
            let staged = scratch.path().join("framework");
            let orig_fw_sha = checked_copy(
                fw_path,
                &staged,
                classification.current_file_hashes.get("electron_framework"),
            )?;
            expected_sources.insert("electron_framework".into(), Some(orig_fw_sha));
            let digest = compute_macos_integrity_dictionary_digest(&updated_entries);
            sync_framework_slots_file(&staged, &digest)?;
            writes.push(StagedFileWrite {
                role: "electron_framework".into(),
                target_path: fw_path.clone(),
                payload: Some(StagedPayload::TempFile(staged)),
            });
        }
    } else {
        crate::baseline::verify_macos_bundle_headers(target, &candidate_headers)?;
    }

    if requires_signing && changed {
        crate::bundle_signing::prepare_signed_bundle(
            lock,
            target,
            scratch.path(),
            signer,
            crate::bundle_signing::BundleCandidates {
                writes: &mut writes,
                backup: &mut backup_manifest,
                sources: &mut expected_sources,
                outputs: &mut expected_core_patched,
                headers: &candidate_headers,
                mode: bundle_sync,
            },
        )?;
    }
    // Compute expected post-commit core file hashes so `BackupSet.last_patched_files` is synced
    // durably inside terminal finalization even if the process crashes right after `COMMITTED`!

    for role in [
        "primary_asar",
        "secondary_asar",
        "exe",
        "info_plist",
        "electron_framework",
    ] {
        if expected_core_patched.contains_key(role) {
            continue;
        }
        if let Some(w) = writes.iter().find(|w| w.role == role) {
            if let Some(ref payload) = w.payload {
                expected_core_patched.insert(role.to_string(), payload.sha256()?);
            }
        } else if let Some(existing) = classification.current_file_hashes.get(role) {
            expected_core_patched.insert(role.to_string(), existing.clone());
        }
    }

    for entry in &backup_manifest.files {
        if crate::bundle_signing::matches_signing_role(&entry.role, &entry.relative_path) {
            if let Some(original) = classification.current_file_hashes.get(&entry.role) {
                expected_core_patched
                    .entry(entry.role.clone())
                    .or_insert_with(|| original.clone());
            }
        }
    }
    writes.extend(extra_writes.iter().cloned());

    if let Some(extras) = extra_expected_before {
        for (role, hash) in extras {
            expected_sources.insert(role.clone(), hash.clone());
        }
    }

    let payload = serde_json::to_value(&expected_core_patched)?;
    // Non-written core files still participate in the final precondition.
    // No extra WAL entry or preimage is created for KeepLive.
    let mut guarded_commit = || {
        for (role, path) in [
            ("primary_asar", Some(&target.primary_asar)),
            ("secondary_asar", target.secondary_asar.as_ref()),
            ("exe", target.exe_path.as_ref()),
        ] {
            if let Some(path) = path {
                if !writes.iter().any(|w| w.role == role) {
                    lock.validate_target(path)?;
                    if classification.current_file_hashes.get(role)
                        != Some(&tx_engine::file_sha256_hex(path)?)
                    {
                        return Err(TxError::RecoveryBlockedExternalChange(format!(
                            "只读核对文件发生变化：{role}"
                        )));
                    }
                }
            }
        }
        enter_committing()
    };
    let (journal, _) = TxRequest::new(tx_id, &target.app, "localize", flavor_id, &writes)
        .note(note)
        .expected_sources(&expected_sources)
        .expected_outputs(&expected_core_patched)
        .before_commit(&mut guarded_commit)
        .post_commit(payload, &ElectronBackupPostCommitSync)
        .execute(lock, audit_sink)?;

    Ok(VersionedPatchResult {
        tx_id: tx_id.to_string(),
        baseline_state_before: classification.state,
        backup_id: backup_manifest.backup_id,
        baseline_provenance: backup_manifest.baseline_provenance,
        new_primary_header_sha256: primary_outcome.header_sha256,
        replaced_count,
        inserted_count,
        journal,
    })
}

/// High-level versioned restore executing under `TargetLockGuard` using `tx-journal.json`
/// and verified `.cca.<tx_id>.tmp` atomic swaps (never bare `fs::copy`).
#[allow(clippy::too_many_arguments)]
pub fn execute_versioned_restore(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    extra_writes: &[StagedFileWrite],
    tx_id: &str,
    flavor_id: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
) -> Result<TxJournal> {
    execute_versioned_restore_with_expected_extras(
        lock,
        target,
        extra_writes,
        None,
        tx_id,
        flavor_id,
        sig_verifier,
        audit_sink,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_versioned_restore_with_expected_extras(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    extra_writes: &[StagedFileWrite],
    extra_expected_before: Option<&std::collections::BTreeMap<String, Option<String>>>,
    tx_id: &str,
    flavor_id: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
) -> Result<TxJournal> {
    execute_versioned_restore_with_precommit(
        lock,
        target,
        extra_writes,
        extra_expected_before,
        tx_id,
        flavor_id,
        sig_verifier,
        audit_sink,
        &mut || Ok(()),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_versioned_restore_with_precommit(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    extra_writes: &[StagedFileWrite],
    extra_expected_before: Option<&std::collections::BTreeMap<String, Option<String>>>,
    tx_id: &str,
    flavor_id: &str,
    sig_verifier: &dyn SignatureVerifier,
    audit_sink: &dyn AuditSink,
    enter_committing: &mut dyn FnMut() -> tx_engine::Result<()>,
) -> Result<TxJournal> {
    validate_start(lock, target, tx_id, extra_writes, audit_sink)?;
    let (manifest, classification) = verified_restore_basis(lock, target, sig_verifier)?;
    verify_reviewed_core(&classification, extra_expected_before)?;
    let backups_dir = lock.backups_dir();
    let mut writes = Vec::new();
    let scratch = crate::PatchScratch::repacking(lock)?;
    let mut restored_plist_bytes: Option<Vec<u8>> = None;
    for (index, f) in manifest.files.iter().enumerate() {
        let bak_path =
            backup_stored_file_path(&backups_dir, &manifest.backup_id, &f.stored_filename);
        let staged = scratch.path().join(format!("restore-{index}"));
        let actual = tx_engine::copy_synced_with_hash(&bak_path, &staged)?;
        if actual != f.original_sha256 {
            return Err(InstallStateError::BackupIntegrityMismatch {
                path: bak_path.display().to_string(),
                expected: f.original_sha256.clone(),
                actual,
            });
        }
        // Self-verify backup ASAR parseability before staging restore.
        if f.role.ends_with("_asar") {
            open_header(&staged)?.verify_integrity()?;
        }
        let target_path = match f.role.as_str() {
            "primary_asar" => target.primary_asar.clone(),
            "secondary_asar" => target
                .secondary_asar
                .clone()
                .unwrap_or_else(|| target.install_root.join(&f.relative_path)),
            "exe" => target
                .exe_path
                .clone()
                .unwrap_or_else(|| target.install_root.join(&f.relative_path)),
            _ => target.install_root.join(&f.relative_path),
        };
        lock.validate_target(&target_path)?;
        // verified_restore_basis checked the backup and the entire generation.
        // Gatekeeper may be unavailable on restore. In that case do not grant
        // write trust, but still leave byte-identical originals in place.
        if cfg!(target_os = "macos")
            && target.app == "codex"
            && manifest.baseline_provenance == BaselineProvenance::VerifiedOfficialBaseline
            && matches!(
                classification.state,
                InstallBaselineState::VerifiedOfficialBaseline
                    | InstallBaselineState::RecordedLocalInitialBaseline
            )
            && classification.current_file_hashes.get(&f.role) == Some(&f.original_sha256)
        {
            continue;
        }
        if f.role == "info_plist" {
            restored_plist_bytes = Some(fs::read(&staged)?);
        }
        writes.push(StagedFileWrite {
            role: f.role.clone(),
            target_path,
            payload: Some(StagedPayload::TempFile(staged)),
        });
    }
    let restore_headers = manifest
        .files
        .iter()
        .filter_map(|f| {
            f.original_header_sha256
                .as_ref()
                .map(|hash| (f.role.clone(), hash.clone()))
        })
        .collect();
    if let Some(ref plist_bytes) = restored_plist_bytes {
        let bundle_root = fs::canonicalize(&target.install_root)?;
        verify_macos_bundle_headers_from_plist_bytes(
            target,
            &bundle_root,
            plist_bytes,
            &restore_headers,
        )?;
    } else {
        crate::baseline::verify_macos_bundle_headers(target, &restore_headers)?;
    }
    writes.extend(extra_writes.iter().cloned());

    let note = format!(
        "已从版本绑定备份集 {}（{} / {:?}）事务性原子还原",
        manifest.backup_id, manifest.app_version, manifest.baseline_provenance
    );
    let mut expected_sources: std::collections::BTreeMap<String, Option<String>> = classification
        .current_file_hashes
        .iter()
        .map(|(k, v)| (k.clone(), Some(v.clone())))
        .collect();
    if let Some(extras) = extra_expected_before {
        for (role, hash) in extras {
            expected_sources.insert(role.clone(), hash.clone());
        }
    }

    let (journal, _) = TxRequest::new(tx_id, &target.app, "restore", flavor_id, &writes)
        .before_commit(enter_committing)
        .note(&note)
        .expected_sources(&expected_sources)
        .post_commit(serde_json::json!({}), &ElectronBackupPostCommitSync)
        .execute(lock, audit_sink)?;

    Ok(journal)
}
