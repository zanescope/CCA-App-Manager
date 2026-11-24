//! High-level versioned ASAR patch and restore transactions built on `tx-engine`,
//! 7-state `BackupSet` baselines, and `asar-core`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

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
    compute_macos_integrity_dictionary_digest, sync_electron_framework_digest_slots,
    sync_embedded_asar_hash_bytes, sync_macos_plist_bytes_asar_integrity,
};
use asar_core::parser::{parse_asar_bytes, sha256_hex};
use asar_core::patcher::{patch_asar_with_spec, AsarPatchSpec};
use tx_engine::{
    execute_with_expected_sources_and_sync, AuditSink, CrashPoint, LockInspectionSummary,
    PostCommitSync, RecoveryOutcome, StagedFileWrite, TargetLockGuard, TxError, TxJournal,
};

/// Post-commit hook wiring `tx-engine` terminal finalization back into Electron's `BackupSet`.
pub struct ElectronBackupPostCommitSync;

impl PostCommitSync for ElectronBackupPostCommitSync {
    fn sync_post_commit(
        &self,
        backups_dir: &Path,
        hashes: BTreeMap<String, String>,
    ) -> tx_engine::Result<()> {
        let _ = record_last_patched_hashes_in_dir(backups_dir, hashes)
            .map_err(|err| TxError::ValidationFailed(err.to_string()))?;
        Ok(())
    }
}

/// Electron-aware wrapper around `tx_engine::reread_and_finalize_under_lock_with_sync`.
pub fn reread_and_finalize_under_lock(
    lock: &TargetLockGuard,
    audit_sink: &dyn AuditSink,
) -> Result<LockInspectionSummary> {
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
    crash_point: CrashPoint,
) -> Result<RecoveryOutcome> {
    Ok(tx_engine::recover_journal_under_lock_with_sync(
        lock,
        tx_id,
        audit_sink,
        Some(&ElectronBackupPostCommitSync),
        path_validator,
        crash_point,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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

fn read_patch_source(
    path: &Path,
    classification: &BaselineClassification,
    role: &str,
) -> Result<Vec<u8>> {
    let bytes = fs::read(path)?;
    if classification.current_file_hashes.get(role) != Some(&sha256_hex(&bytes)) {
        return Err(InstallStateError::RecoveryBlockedExternalChange(format!(
            "Target changed after baseline inspection: {}",
            path.display()
        )));
    }
    Ok(bytes)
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
    if tx_engine::journal_dir(&lock.tx_dir(), tx_id).try_exists()? {
        return Err(InstallStateError::ValidationFailed(format!(
            "Transaction already exists: {tx_id}"
        )));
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
    crash_point: CrashPoint,
) -> Result<VersionedPatchResult> {
    execute_versioned_asar_patch_with_expected_extras(
        lock,
        target,
        primary_spec,
        secondary_spec,
        extra_writes,
        None,
        tx_id,
        flavor_id,
        note,
        sig_verifier,
        audit_sink,
        crash_point,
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
    crash_point: CrashPoint,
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
        crash_point,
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
    crash_point: CrashPoint,
) -> Result<VersionedPatchResult> {
    validate_start(lock, target, tx_id, extra_writes, audit_sink)?;
    let backups_dir = lock.backups_dir();
    let classification: BaselineClassification =
        classify_install_baseline(target, &backups_dir, sig_verifier)?;

    let bundle_targets = discover_macos_bundle_sync_targets(target, bundle_sync)?;

    let mut reused_existing_backup = false;
    let backup_manifest = match classification.state {
        InstallBaselineState::UnknownModified
        | InstallBaselineState::UpgradeIncomplete
        | InstallBaselineState::UnverifiedVersionChange => {
            return Err(InstallStateError::BaselineBlocked {
                state: format!("{:?}", classification.state),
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
                    reused_existing_backup = true;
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
                    reused_existing_backup = true;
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
            reused_existing_backup = true;
            let existing = classification.active_backup.clone().ok_or_else(|| {
                InstallStateError::MissingBackup("active BackupSet missing for PatchedByCca".into())
            })?;
            crate::baseline::verify_backup_contents(&backups_dir, &existing)?;
            existing
        }
    };

    let _ = reused_existing_backup;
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

    // Patch primary ASAR in memory (self-verifying).
    let primary_src = read_patch_source(&target.primary_asar, &classification, "primary_asar")?;
    let primary_outcome = patch_asar_with_spec(primary_src, primary_spec)?;
    let mut replaced_count = primary_outcome.replaced_count;
    let mut inserted_count = primary_outcome.inserted_count;

    let mut writes = vec![StagedFileWrite {
        role: "primary_asar".into(),
        target_path: target.primary_asar.clone(),
        new_bytes: Some(primary_outcome.bytes),
    }];

    // Optionally patch secondary ASAR.
    let mut secondary_header_sha = None;
    if let (Some(sec_path), Some(sec_spec)) = (&target.secondary_asar, secondary_spec) {
        let sec_src = read_patch_source(sec_path, &classification, "secondary_asar")?;
        let sec_outcome = patch_asar_with_spec(sec_src, sec_spec)?;
        replaced_count += sec_outcome.replaced_count;
        inserted_count += sec_outcome.inserted_count;
        secondary_header_sha = Some(sec_outcome.header_sha256);
        writes.push(StagedFileWrite {
            role: "secondary_asar".into(),
            target_path: sec_path.clone(),
            new_bytes: Some(sec_outcome.bytes),
        });
    }

    // Optionally synchronize executable embedded ASAR integrity hash(es) without altering size.
    if let Some(exe_path) = &target.exe_path {
        let mut exe_bytes = read_patch_source(exe_path, &classification, "exe")?;
        let orig_len = exe_bytes.len();
        let primary_name = target
            .primary_asar
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("app.asar");
        let _ = sync_embedded_asar_hash_bytes(
            &mut exe_bytes,
            primary_name,
            &primary_outcome.header_sha256,
        )?;
        if let (Some(sec_path), Some(sec_hash)) = (&target.secondary_asar, &secondary_header_sha) {
            let sec_name = sec_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("ion-dist.asar");
            let _ = sync_embedded_asar_hash_bytes(&mut exe_bytes, sec_name, sec_hash)?;
        }
        if exe_bytes.len() != orig_len {
            return Err(InstallStateError::ValidationFailed(
                "executable size changed during hash sync".into(),
            ));
        }
        writes.push(StagedFileWrite {
            role: "exe".into(),
            target_path: exe_path.clone(),
            new_bytes: Some(exe_bytes),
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

    if let Some(bundle) = &bundle_targets {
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
            new_bytes: Some(new_plist_bytes),
        });

        if let Some(fw_path) = &bundle.electron_framework {
            lock.validate_target(fw_path)?;
            let mut fw_bytes = fs::read(fw_path)?;
            let orig_fw_sha = sha256_hex(&fw_bytes);
            if let Some(classified_sha) =
                classification.current_file_hashes.get("electron_framework")
            {
                if classified_sha != &orig_fw_sha {
                    return Err(InstallStateError::RecoveryBlockedExternalChange(format!(
                        "Target changed after baseline inspection: {}",
                        fw_path.display()
                    )));
                }
            }
            expected_sources.insert("electron_framework".into(), Some(orig_fw_sha));

            let orig_len = fw_bytes.len();
            let new_digest = compute_macos_integrity_dictionary_digest(&updated_entries);
            let _ = sync_electron_framework_digest_slots(&mut fw_bytes, &new_digest)?;
            if fw_bytes.len() != orig_len {
                return Err(InstallStateError::ValidationFailed(
                    "Electron Framework size changed during IntegrityDictionaryDigestSlot sync"
                        .into(),
                ));
            }
            writes.push(StagedFileWrite {
                role: "electron_framework".into(),
                target_path: fw_path.clone(),
                new_bytes: Some(fw_bytes),
            });
        }
    } else {
        crate::baseline::verify_macos_bundle_headers(target, &candidate_headers)?;
    }

    // Compute expected post-commit core file hashes so `BackupSet.last_patched_files` is synced
    // durably inside terminal finalization even if the process crashes right after `COMMITTED`!
    let mut expected_core_patched = std::collections::BTreeMap::new();
    for role in [
        "primary_asar",
        "secondary_asar",
        "exe",
        "info_plist",
        "electron_framework",
    ] {
        if let Some(w) = writes.iter().find(|w| w.role == role) {
            if let Some(ref b) = w.new_bytes {
                expected_core_patched.insert(role.to_string(), sha256_hex(b));
            }
        } else if let Some(existing) = classification.current_file_hashes.get(role) {
            expected_core_patched.insert(role.to_string(), existing.clone());
        }
    }

    writes.extend(extra_writes.iter().cloned());

    if let Some(extras) = extra_expected_before {
        for (role, hash) in extras {
            expected_sources.insert(role.clone(), hash.clone());
        }
    }

    let (journal, _final_hashes) = execute_with_expected_sources_and_sync(
        lock,
        tx_id,
        &target.app,
        "localize",
        flavor_id,
        note,
        &writes,
        Some(expected_core_patched),
        Some(&expected_sources),
        audit_sink,
        Some(&ElectronBackupPostCommitSync),
        crash_point,
    )?;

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
    crash_point: CrashPoint,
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
        crash_point,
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
    crash_point: CrashPoint,
) -> Result<TxJournal> {
    validate_start(lock, target, tx_id, extra_writes, audit_sink)?;
    let (manifest, classification) = verified_restore_basis(lock, target, sig_verifier)?;
    let backups_dir = lock.backups_dir();
    let mut writes = Vec::new();
    let mut restored_plist_bytes: Option<Vec<u8>> = None;
    for f in &manifest.files {
        let bak_path =
            backup_stored_file_path(&backups_dir, &manifest.backup_id, &f.stored_filename);
        let bak_bytes = fs::read(&bak_path)?;
        let actual = sha256_hex(&bak_bytes);
        if actual != f.original_sha256 {
            return Err(InstallStateError::BackupIntegrityMismatch {
                path: bak_path.display().to_string(),
                expected: f.original_sha256.clone(),
                actual,
            });
        }
        // Self-verify backup ASAR parseability before staging restore.
        if f.role.ends_with("_asar") {
            let _ = parse_asar_bytes(bak_bytes.clone())?;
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
        if f.role == "info_plist" {
            restored_plist_bytes = Some(bak_bytes.clone());
        }
        writes.push(StagedFileWrite {
            role: f.role.clone(),
            target_path,
            new_bytes: Some(bak_bytes),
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

    let (journal, _) = execute_with_expected_sources_and_sync(
        lock,
        tx_id,
        &target.app,
        "restore",
        flavor_id,
        &note,
        &writes,
        Some(std::collections::BTreeMap::new()),
        Some(&expected_sources),
        audit_sink,
        Some(&ElectronBackupPostCommitSync),
        crash_point,
    )?;

    Ok(journal)
}
