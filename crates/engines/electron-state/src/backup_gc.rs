//! Bounded backup retention under the same installation lock used to change the active pointer.
use std::{fs, path::Path};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tx_engine::{AuditRecord, AuditSink, TargetLockGuard};

use crate::baseline::{backup_manifest_path, reject_linked_members};
use crate::{load_active_backup, BackupSetManifest, InstallStateError, Result};
mod preparing;
pub(crate) use preparing::prepare;

#[derive(Serialize, Deserialize)]
struct PendingDeletion {
    root_id: String,
    app: String,
    backup_id: String,
    tx_id: String,
    started_at: String,
}

fn unsafe_state(path: &Path) -> InstallStateError {
    InstallStateError::IncompatibleBackup(format!(
        "Invalid backup retention state: {}",
        path.display()
    ))
}

fn archives(
    lock: &TargetLockGuard,
    active: &BackupSetManifest,
) -> Result<Vec<(DateTime<chrono::FixedOffset>, String)>> {
    let root = lock.backups_dir();
    let mut archives = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if name == "active.json" || name == ".gc-trash" || name == active.backup_id.as_str() {
            continue;
        }
        reject_linked_members(&root, &path)?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let id = name.to_str().ok_or_else(|| unsafe_state(&path))?;
        tx_engine::validate_id(id)?;
        let manifest_path = backup_manifest_path(&root, id);
        reject_linked_members(&root, &manifest_path)?;
        // An interrupted backup creation has never been published as an archive.
        let body = match fs::read(&manifest_path) {
            Ok(body) => body,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        let manifest: BackupSetManifest = serde_json::from_slice(&body)?;
        if manifest.backup_id != id
            || manifest.root_id != lock.root_id()
            || manifest.app != active.app
            || manifest.schema_version != 1
        {
            return Err(unsafe_state(&path));
        }
        if manifest.archived {
            let created = DateTime::parse_from_rfc3339(&manifest.created_at)
                .map_err(|_| unsafe_state(&path))?;
            archives.push((created, id.to_owned()));
        }
    }
    archives.sort();
    Ok(archives)
}

/// An interrupted directory publication can still refer to the current
/// pointer. Check before rotating it as well as before retiring archives.
pub(crate) fn require_settled_backups(lock: &TargetLockGuard) -> Result<()> {
    let state = lock.install_state_dir();
    if let Some(journal) = tx_engine::discover_pending_journals_readonly(state)?
        .into_iter()
        .next()
    {
        return Err(InstallStateError::UnresolvedTransaction {
            tx_id: journal.tx_id,
            state: format!("{:?}", journal.state),
            detail: "backup retention requires a resolved installation".into(),
        });
    }
    for marker in [
        "dir-publish.json",
        "portable-staging.json",
        "uninstall-tx.json",
    ] {
        let path = state.join(marker);
        reject_linked_members(state, &path)?;
        if path.try_exists()? {
            return Err(InstallStateError::UnresolvedTransaction {
                tx_id: marker.into(),
                state: "directory publish".into(),
                detail: "backup retention requires completed publication".into(),
            });
        }
    }
    Ok(())
}

/// Keeps the active set and the newest archive. Audit append and retirement of an older
/// directory can be retried after interruption, including a partially removed trash tree.
pub fn collect_archived_backups(lock: &TargetLockGuard, audit: &dyn AuditSink) -> Result<()> {
    let state = lock.install_state_dir();
    // A committed archive can still have a pending gateway handoff. Leave
    // every generation intact while allowing the owning operation to retry.
    if tx_engine::checked_path(&state.join(tx_engine::shared_state::GATEWAY_HANDOFF_FILE))?
        .try_exists()?
    {
        return Ok(());
    }
    let backups = lock.backups_dir();
    reject_linked_members(state, &backups)?;
    let Some(active) = load_active_backup(&backups)? else {
        if preparing::has_receipts(lock)? {
            require_settled_backups(lock)?;
            preparing::recover(lock, None, None, audit)?;
        }
        return Ok(());
    };
    if active.root_id != lock.root_id() || active.archived {
        return Err(unsafe_state(&backups));
    }
    require_settled_backups(lock)?;
    crate::bundle_signing::recover_backup_expansion(lock)?;
    let intent = state.join("backup-gc.json");
    let trash = backups.join(".gc-trash");
    reject_linked_members(state, &intent)?;
    reject_linked_members(&backups, &trash)?;
    let previous = crate::baseline::complete_archive_pointer(&backups, &active)?;
    preparing::recover(lock, Some(&active), previous.as_deref(), audit)?;
    let mut candidates = archives(lock, &active)?;
    let retained = previous.or_else(|| candidates.last().map(|(_, id)| id.clone()));
    candidates.retain(|(_, id)| Some(id) != retained.as_ref());
    let pending: Option<PendingDeletion> = match fs::read(&intent) {
        Ok(bytes) => Some(serde_json::from_slice(&bytes)?),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    if let Some(ref p) = pending {
        tx_engine::validate_id(&p.backup_id)?;
        tx_engine::validate_id(&p.tx_id)?;
        if p.root_id != active.root_id
            || p.app != active.app
            || p.backup_id == active.backup_id
            || retained.as_ref() == Some(&p.backup_id)
        {
            return Err(unsafe_state(&intent));
        }
        let source = backups.join(&p.backup_id);
        if source.try_exists()? && !candidates.iter().any(|(_, id)| id == &p.backup_id) {
            return Err(unsafe_state(&source));
        }
        finish(&backups, &intent, &trash, p, audit)?;
        candidates.retain(|(_, id)| id != &p.backup_id);
    } else if trash.try_exists()? {
        return Err(unsafe_state(&trash));
    }
    for (_, backup_id) in candidates {
        verify_archive_layout(&backups, &backup_id)?;
        let p = PendingDeletion {
            app: active.app.clone(),
            root_id: active.root_id.clone(),
            backup_id,
            started_at: Utc::now().to_rfc3339(),
            tx_id: tx_engine::next_tx_id("backup-gc"),
        };
        tx_engine::write_atomic_json(&intent, &p, &p.tx_id)?;
        finish(&backups, &intent, &trash, &p, audit)?;
    }
    Ok(())
}

fn verify_archive_layout(backups: &Path, id: &str) -> Result<()> {
    let root = backups.join(id);
    let manifest_path = backup_manifest_path(backups, id);
    reject_linked_members(backups, &manifest_path)?;
    let manifest: BackupSetManifest = serde_json::from_slice(&fs::read(manifest_path)?)?;
    verify_members(&root, &manifest, true)
}

fn verify_members(root: &Path, manifest: &BackupSetManifest, complete: bool) -> Result<()> {
    let files = root.join("files");
    let manifest_path = root.join("backup-manifest.json");
    reject_linked_members(root, &files)?;
    let mut expected = std::collections::BTreeSet::new();
    for file in &manifest.files {
        if file.stored_filename != format!("{}.bak", file.role)
            || !expected.insert(file.stored_filename.clone())
        {
            return Err(unsafe_state(root));
        }
        tx_engine::validate_id(&file.role)?;
    }
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path != manifest_path && path != files {
            return Err(unsafe_state(&path));
        }
    }
    if !complete && !files.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(&files)? {
        let entry = entry?;
        let path = entry.path();
        reject_linked_members(root, &path)?;
        if !entry.file_type()?.is_file()
            || !entry
                .file_name()
                .to_str()
                .is_some_and(|s| expected.remove(s))
        {
            return Err(unsafe_state(&path));
        }
    }
    if complete && !expected.is_empty() {
        return Err(unsafe_state(&files));
    }
    Ok(())
}

fn finish(
    backups: &Path,
    intent: &Path,
    trash: &Path,
    p: &PendingDeletion,
    audit: &dyn AuditSink,
) -> Result<()> {
    let source = backups.join(&p.backup_id);
    let record = |action: &str| AuditRecord {
        timestamp: p.started_at.clone(),
        app: p.app.clone(),
        action: action.into(),
        tx_id: Some(p.tx_id.clone()),
        root_id: Some(p.root_id.clone()),
        target_path: source.display().to_string(),
        before_sha256: None,
        after_sha256: None,
        backup_path: Some(source.display().to_string()),
        files: Vec::new(),
        note: format!("归档备份 {}，保留活跃基线和最近归档", p.backup_id),
    };
    audit
        .append_idempotent(record("backup_gc_planned"))
        .map_err(InstallStateError::ValidationFailed)?;
    if source.try_exists()? {
        if trash.try_exists()? {
            return Err(unsafe_state(trash));
        }
        verify_archive_layout(backups, &p.backup_id)?;
        fs::rename(&source, trash)?;
        tx_engine::sync_parent(trash)?;
    }
    if trash.try_exists()? {
        reject_linked_members(backups, trash)?;
        remove_retired_archive(trash, p)?;
        tx_engine::sync_parent(trash)?;
    }
    audit
        .append_idempotent(record("backup_gc"))
        .map_err(InstallStateError::ValidationFailed)?;
    fs::remove_file(intent)?;
    tx_engine::sync_parent(intent)?;
    Ok(())
}

// Delete only manifest-owned files. Keep its identity until the last payload has been
// retired, so a retry can never mistake an unrelated directory for this archive's trash.
fn remove_retired_archive(trash: &Path, plan: &PendingDeletion) -> Result<()> {
    let manifest_path = trash.join("backup-manifest.json");
    reject_linked_members(trash, &manifest_path)?;
    if manifest_path.try_exists()? {
        let manifest: BackupSetManifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
        if !manifest.archived
            || manifest.schema_version != 1
            || manifest.root_id != plan.root_id
            || manifest.app != plan.app
            || manifest.backup_id != plan.backup_id
        {
            return Err(unsafe_state(&manifest_path));
        }
        verify_members(trash, &manifest, false)?;
        let files = trash.join("files");
        for entry in &manifest.files {
            let member = files.join(&entry.stored_filename);
            reject_linked_members(trash, &member)?;
            if member.try_exists()? {
                fs::remove_file(member)?;
            }
        }
        if files.try_exists()? {
            fs::remove_dir(&files)?;
            tx_engine::sync_parent(&files)?;
        }
        fs::remove_file(&manifest_path)?;
        tx_engine::sync_parent(&manifest_path)?;
    }
    fs::remove_dir(trash)?;
    Ok(())
}
