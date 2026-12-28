//! Receipt for copies abandoned before publication. Never classify a
//! non-archived v1 directory as abandoned solely because it is not active.
use super::*;
use std::path::PathBuf;

fn directory(lock: &TargetLockGuard) -> Result<PathBuf> {
    let root = lock.install_state_dir();
    let pending = root.join("backup-preparing");
    reject_linked_members(root, &pending)?;
    Ok(pending)
}

pub(super) fn has_receipts(lock: &TargetLockGuard) -> Result<bool> {
    Ok(directory(lock)?.try_exists()?)
}

pub(crate) fn prepare(lock: &TargetLockGuard, manifest: &BackupSetManifest) -> Result<PathBuf> {
    let pending = directory(lock)?;
    let destination = lock.backups_dir().join(&manifest.backup_id);
    reject_linked_members(&lock.backups_dir(), &destination)?;
    let receipt = pending.join(format!("{}.json", manifest.backup_id));
    reject_linked_members(lock.install_state_dir(), &receipt)?;
    if destination.try_exists()? || receipt.try_exists()? {
        return Err(unsafe_state(&destination));
    }
    tx_engine::create_synced_directories(&pending)?;
    tx_engine::write_atomic_json(&receipt, manifest, &tx_engine::next_tx_id("backup-start"))?;
    Ok(receipt)
}

fn owned_contents(root: &Path, plan: &BackupSetManifest) -> Result<bool> {
    if !root.try_exists()? {
        return Ok(true);
    }
    let manifest = root.join("backup-manifest.json");
    reject_linked_members(root, &manifest)?;
    if manifest.try_exists()? && fs::read(manifest)? != serde_json::to_vec_pretty(plan)? {
        return Ok(false);
    }
    // Only exact named preimages are ours. A torn, replaced or additional
    // file is evidence to preserve, even when its directory is ours.
    if super::verify_members(root, plan, false).is_err() {
        return Ok(false);
    }
    for file in &plan.files {
        let path = root.join("files").join(&file.stored_filename);
        if path.try_exists()? && tx_engine::file_sha256_hex(&path)? != file.original_sha256 {
            return Ok(false);
        }
    }
    Ok(true)
}

fn remove_members(root: &Path, plan: &BackupSetManifest) -> Result<()> {
    if !root.try_exists()? {
        return Ok(());
    }
    let files = root.join("files");
    for member in &plan.files {
        let path = files.join(&member.stored_filename);
        reject_linked_members(root, &path)?;
        if path.try_exists()? {
            if tx_engine::file_sha256_hex(&path)? != member.original_sha256 {
                return Err(unsafe_state(&path));
            }
            fs::remove_file(&path)?;
        }
    }
    if files.try_exists()? {
        fs::remove_dir(&files)?;
    }
    let path = root.join("backup-manifest.json");
    reject_linked_members(root, &path)?;
    if path.try_exists()? {
        if fs::read(&path)? != serde_json::to_vec_pretty(plan)? {
            return Err(unsafe_state(&path));
        }
        fs::remove_file(path)?;
    }
    fs::remove_dir(root)?;
    tx_engine::sync_parent(root)?;
    Ok(())
}

pub(super) fn recover(
    lock: &TargetLockGuard,
    active: Option<&BackupSetManifest>,
    previous: Option<&str>,
    audit: &dyn AuditSink,
) -> Result<()> {
    let pending = directory(lock)?;
    if !pending.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(&pending)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file() || path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        reject_linked_members(&pending, &path)?;
        let bytes = fs::read(&path)?;
        let Ok(plan) = serde_json::from_slice::<BackupSetManifest>(&bytes) else {
            continue;
        };
        let id = plan.backup_id.as_str();
        if plan.schema_version != 1
            || plan.root_id != lock.root_id()
            || plan.archived
            || !plan.last_patched_files.is_empty()
            || plan.files.is_empty()
            || !plan.files.iter().any(|file| file.role == "primary_asar")
            || tx_engine::validate_id(id).is_err()
            || path.file_stem() != Some(id.as_ref())
            || active.is_some_and(|a| a.app != plan.app)
            || bytes != serde_json::to_vec_pretty(&plan)?
        {
            continue;
        }
        let source = lock.backups_dir().join(id);
        reject_linked_members(&lock.backups_dir(), &source)?;
        if active.is_none_or(|a| a.backup_id != id) && previous != Some(id) {
            if !owned_contents(&source, &plan)? {
                continue;
            }
            let record = |action: &str| AuditRecord {
                timestamp: plan.created_at.clone(),
                app: plan.app.clone(),
                action: action.into(),
                tx_id: Some(format!(
                    "backup-unpublished-{}",
                    tx_engine::sha256_hex(&bytes)
                )),
                root_id: Some(plan.root_id.clone()),
                target_path: source.display().to_string(),
                before_sha256: None,
                after_sha256: None,
                backup_path: Some(source.display().to_string()),
                files: Vec::new(),
                note: format!("清理中断的未发布备份 {id}，保留已发布基线"),
            };
            audit
                .append_idempotent(record("backup_gc_planned"))
                .map_err(InstallStateError::ValidationFailed)?;
            remove_members(&source, &plan)?;
            audit
                .append_idempotent(record("backup_gc"))
                .map_err(InstallStateError::ValidationFailed)?;
        }
        fs::remove_file(&path)?;
        tx_engine::sync_parent(&path)?;
    }
    Ok(())
}
