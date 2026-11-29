//! Recoverable extension of the original backup for members changed by signing.
use super::matches_signing_role;
use crate::baseline::{backup_manifest_path, backup_stored_file_path, reject_linked_members};
use crate::{BackupFileEntry, BackupSetManifest, InstallStateError, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tx_engine::{file_sha256_hex, TargetLockGuard};

pub(super) fn publish_expansion(
    lock: &TargetLockGuard,
    root: &Path,
    backup: &mut BackupSetManifest,
    additional: Vec<BackupFileEntry>,
) -> Result<()> {
    if additional.is_empty() {
        return Ok(());
    }
    {
        let intent = expansion_path(lock);
        let plan = BackupExpansion {
            root_id: lock.root_id().into(),
            backup_id: backup.backup_id.clone(),
            files: additional,
        };
        tx_engine::write_atomic_json(&intent, &plan, "signing-plan")?;
        for file in &plan.files {
            let stored = backup_stored_file_path(
                &lock.backups_dir(),
                &backup.backup_id,
                &file.stored_filename,
            );
            reject_linked_members(&lock.backups_dir(), &stored)?;
            persist_signing_preimage(
                &root.join(&file.relative_path),
                &stored,
                &file.original_sha256,
            )?;
            if !backup.last_patched_files.is_empty() {
                backup
                    .last_patched_files
                    .insert(file.role.clone(), file.original_sha256.clone());
            }
            backup.files.push(file.clone());
        }
        tx_engine::write_atomic_json(
            &backup_manifest_path(&lock.backups_dir(), &backup.backup_id),
            backup,
            "signing-backup",
        )?;
        fs::remove_file(&intent)?;
        tx_engine::sync_parent(&intent)?;
    }
    Ok(())
}

// A process death can leave a partial sibling, but can never publish partial backup bytes.
fn persist_signing_preimage(live: &Path, stored: &Path, expected: &str) -> Result<String> {
    if stored.try_exists()? {
        let existing = file_sha256_hex(stored)?;
        if existing == expected {
            return Ok(existing);
        }
        return Err(InstallStateError::BackupIntegrityMismatch {
            path: stored.display().to_string(),
            expected: expected.into(),
            actual: existing,
        });
    }
    let stage = stored.with_extension("signing.tmp");
    if stage.try_exists()? {
        fs::remove_file(&stage)?;
    }
    let hash = tx_engine::copy_synced_with_hash(live, &stage)?;
    if hash != expected {
        fs::remove_file(&stage)?;
        return Err(InstallStateError::RecoveryBlockedExternalChange(
            live.display().to_string(),
        ));
    }
    tx_engine::publish_new(&stage, stored)?;
    Ok(hash)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct BackupExpansion {
    root_id: String,
    backup_id: String,
    files: Vec<BackupFileEntry>,
}

fn expansion_path(lock: &TargetLockGuard) -> PathBuf {
    lock.install_state_dir().join("signing-backup-plan.json")
}

/// Only an atomically published manifest owns the new preimages. A crashed preparation
/// otherwise discards the exact files named by its durable plan before another rotation.
pub(crate) fn recover_backup_expansion(lock: &TargetLockGuard) -> Result<()> {
    let intent = expansion_path(lock);
    reject_linked_members(lock.install_state_dir(), &intent)?;
    let bytes = match fs::read(&intent) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    let plan: BackupExpansion = serde_json::from_slice(&bytes)?;
    tx_engine::validate_id(&plan.backup_id)?;
    let manifests = lock.backups_dir();
    let manifest_path = backup_manifest_path(&manifests, &plan.backup_id);
    reject_linked_members(&manifests, &manifest_path)?;
    let manifest: BackupSetManifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    if plan.root_id != lock.root_id()
        || manifest.root_id != plan.root_id
        || manifest.backup_id != plan.backup_id
    {
        return Err(InstallStateError::IncompatibleBackup(
            "signing backup plan ownership mismatch".into(),
        ));
    }
    for file in &plan.files {
        if !matches_signing_role(&file.role, &file.relative_path)
            || file.stored_filename != format!("{}.bak", file.role)
        {
            return Err(InstallStateError::IncompatibleBackup(
                "invalid signing backup member identity".into(),
            ));
        }
        let stored = backup_stored_file_path(&manifests, &plan.backup_id, &file.stored_filename);
        let stage = stored.with_extension("signing.tmp");
        reject_linked_members(&manifests, &stored)?;
        reject_linked_members(&manifests, &stage)?;
        if stored.try_exists()? {
            let hash = file_sha256_hex(&stored)?;
            if hash != file.original_sha256 {
                return Err(InstallStateError::BackupIntegrityMismatch {
                    path: stored.display().to_string(),
                    expected: file.original_sha256.clone(),
                    actual: hash,
                });
            }
            if !manifest.files.iter().any(|f| f.role == file.role) {
                fs::remove_file(&stored)?;
            }
        } else if manifest.files.iter().any(|f| f.role == file.role) {
            return Err(InstallStateError::MissingBackup(
                stored.display().to_string(),
            ));
        }
        if stage.try_exists()? {
            fs::remove_file(&stage)?;
        }
        tx_engine::sync_parent(&stored)?;
    }
    fs::remove_file(&intent)?;
    tx_engine::sync_parent(&intent)?;
    Ok(())
}
