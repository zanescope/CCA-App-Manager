//! Only explicit, single-snapshot removal. The approval binds the exact
//! ciphertext set and survives a process exit while the vault is unlocked.
use super::*;
use tx_engine::TargetLockGuard;

pub(super) const MARKER: &str = "delete-intent.json";
const DELETE: &str = "delete-downgrade-snapshot";

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Approval {
    manifest: String,
    ciphertext: Vec<String>,
}

fn safe_file(path: &Path) -> Result<(), WorkbenchError> {
    if tx_engine::checked_path(path)? != path || !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn pending(dir: &Path) -> Result<bool, WorkbenchError> {
    Ok(tx_engine::checked_path(&dir.join(MARKER))?.try_exists()?)
}

fn files(
    dir: &Path,
    manifest: &Manifest,
    prepared: Option<&Approval>,
) -> Result<Approval, WorkbenchError> {
    let hash = digest(manifest)?;
    let size = manifest.inventory.files.len();
    if prepared.is_some_and(|proof| proof.manifest != hash || proof.ciphertext.len() != size) {
        return Err(invalid());
    }
    let mut hashes = Vec::with_capacity(size);
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        safe_file(&entry.path())?;
        let name = entry.file_name().into_string().map_err(|_| invalid())?;
        match name.as_str() {
            "manifest.json" => {}
            "owner.sha256"
                if entry.metadata()?.len() == 64
                    && fs::read_to_string(entry.path())? == archive::owner(manifest)? => {}
            MARKER if prepared.is_some() => {}
            _ if name
                .strip_suffix(".bin")
                .and_then(|i| i.parse::<usize>().ok())
                .is_some_and(|i| i < size && name == format!("{i}.bin")) => {}
            _ => return Err(invalid()),
        }
    }
    for index in 0..size {
        let path = dir.join(format!("{index}.bin"));
        if let Some(proof) = prepared {
            if !path.try_exists()? {
                hashes.push(proof.ciphertext[index].clone());
                continue;
            }
        }
        safe_file(&path)?;
        let sha = tx_engine::file_sha256_hex(&path)?;
        if prepared.is_some_and(|proof| proof.ciphertext[index] != sha) {
            return Err(invalid());
        }
        hashes.push(sha);
    }
    Ok(Approval {
        manifest: hash,
        ciphertext: hashes,
    })
}

fn proof(dir: &Path) -> Result<Option<Approval>, WorkbenchError> {
    if !pending(dir)? {
        return Ok(None);
    }
    let path = dir.join(MARKER);
    safe_file(&path)?;
    if fs::metadata(&path)?.len() > 512 * 1024 {
        return Err(invalid());
    }
    Ok(Some(
        serde_json::from_slice(&fs::read(path)?).map_err(|_| invalid())?,
    ))
}

impl OperationCoordinator {
    pub fn delete_downgrade_snapshot(
        &self,
        app: TargetApp,
        id: &str,
        confirmed: bool,
    ) -> Result<(), WorkbenchError> {
        self.delete_downgrade_snapshot_with_vault(app, id, confirmed, &SystemVault)
    }

    pub(super) fn delete_downgrade_snapshot_with_vault(
        &self,
        app: TargetApp,
        id: &str,
        confirmed: bool,
        vault: &dyn CredentialVault,
    ) -> Result<(), WorkbenchError> {
        consent(confirmed)?;
        if !valid_id(id) {
            return Err(invalid());
        }
        let _selection = self.hold_selection(app.as_str())?;
        let tx = format!("delete-{id}");
        let op = self
            .operation_tracker
            .try_enter(DELETE, &tx, OperationPhase::Preparing)?;
        let scope = Scope::new(self, app)?;
        let root = snapshot_root(self)?;
        let dir = root.join(id);
        let manifest = archive::read(&root, id)?;
        let bindings = scope.bindings()?;
        if manifest.snapshot.app != app
            || manifest.flavor_digest != sha256_hex(self.flavor_id.as_bytes())
            || manifest.inventory.bindings != bindings
        {
            return Err(changed());
        }
        let mut targets = scope.resources.clone();
        targets.push(dir.clone());
        targets.push(
            self.shared_state
                .base_dir()
                .join("installation-health")
                .join(format!("{}.json", app.as_str())),
        );
        let available = || {
            scope.check_pending(self, None)?;
            if self.pending_install_health(app.as_str())? {
                return Err(homes::pending());
            }
            if digest(&archive::read(&root, id)?)? != digest(&manifest)?
                || scope.bindings()? != bindings
            {
                return Err(changed());
            }
            Ok(())
        };
        let acquire = || -> Result<Vec<TargetLockGuard>, WorkbenchError> {
            let locks =
                self.shared_state
                    .acquire_ordered_locks(&targets, &self.flavor_id, &tx, DELETE)?;
            available()?;
            Ok(locks)
        };
        available()?;
        let marker = dir.join(MARKER);
        let slot = archive::slot(&manifest);
        // Resolve the vault before any local file lock. Deletion may retire a
        // previous generation, but never grants permission to restore it.
        let key = if pending(&dir)? && vault.get(&slot)?.is_none() {
            None
        } else {
            Some(archive::ArchiveKey::load(&manifest, vault)?)
        };
        let approved = {
            let locks = acquire()?;
            let existing = proof(&dir)?;
            let exact = files(&dir, &manifest, existing.as_ref())?;
            let seal = digest(&exact)?;
            let primary = self.shared_state.install_dir_for(scope.primary()?)?.0;
            if let Some(key) = key.as_ref() {
                let locked = locks
                    .iter()
                    .find(|l| l.root_id() == primary)
                    .ok_or_else(invalid)?;
                drop(archive::unpack(&manifest, &dir, locked, key, false)?);
                if files(&dir, &manifest, existing.as_ref())? != exact {
                    return Err(changed());
                }
                op.transition(OperationPhase::Committing)?;
                // Publish before the approval: a concurrent clear checks this
                // marker under the same ledger lock as the audit append.
                if existing.is_none() {
                    tx_engine::write_atomic_json(&marker, &exact, &tx)?;
                }
                self.audit_store
                    .append_idempotent(AuditRecord {
                        timestamp: chrono::Utc::now().to_rfc3339(),
                        app: app.as_str().to_owned(),
                        action: "approve-downgrade-snapshot-deletion".into(),
                        tx_id: Some(tx.clone()),
                        root_id: Some(primary.clone()),
                        target_path: id.to_owned(),
                        before_sha256: Some(seal.clone()),
                        after_sha256: None,
                        backup_path: None,
                        files: Vec::new(),
                        note: "已确认删除指定的回退快照。".into(),
                    })
                    .map_err(WorkbenchError::unknown)?;
            } else if existing.is_none() {
                return Err(invalid());
            }
            // An idempotent append can succeed because a different receipt
            // shares the same event identity, or a clear watermark covers it.
            // Prove the actual seal before retiring the vault entry, and on
            // every retry after a lost response.
            if !self.audit_store.contains_receipt(|r| {
                r.action == "approve-downgrade-snapshot-deletion"
                    && r.app == app.as_str()
                    && r.tx_id.as_deref() == Some(tx.as_str())
                    && r.before_sha256.as_ref() == Some(&seal)
                    && r.target_path == id
                    && r.root_id.as_ref() == Some(&primary)
            })? {
                if existing.is_none() && proof(&dir)?.as_ref() == Some(&exact) {
                    fs::remove_file(&marker)?;
                    tx_engine::sync_parent(&marker)?;
                }
                return Err(invalid());
            }
            if key.is_none() {
                op.transition(OperationPhase::Committing)?;
            }
            exact
        };
        if key.is_some() {
            vault.remove(&slot)?;
            if vault.get(&slot)?.is_some() {
                return Err(WorkbenchError::new(
                    ErrorCode::CredentialStoreUnavailable,
                    "无法确认快照密钥已清理，请重试删除。",
                ));
            }
        }
        let _locks = acquire()?;
        if proof(&dir)?.as_ref() != Some(&approved)
            || files(&dir, &manifest, Some(&approved))? != approved
        {
            return Err(changed());
        }
        op.transition(OperationPhase::Finishing)?;
        for index in 0..approved.ciphertext.len() {
            let path = dir.join(format!("{index}.bin"));
            if path.try_exists()? {
                safe_file(&path)?;
                fs::remove_file(path)?;
            }
        }
        let hint = dir.join("owner.sha256");
        if hint.try_exists()? {
            safe_file(&hint)?;
            fs::remove_file(hint)?;
        }
        self.audit_store
            .append_idempotent(AuditRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                app: app.as_str().to_owned(),
                action: DELETE.into(),
                tx_id: Some(tx.clone()),
                root_id: Some(self.shared_state.install_dir_for(scope.primary()?)?.0),
                target_path: id.into(),
                before_sha256: Some(approved.manifest),
                after_sha256: None,
                backup_path: None,
                files: Vec::new(),
                note: "已删除指定快照的密文及本地密钥。".into(),
            })
            .map_err(WorkbenchError::unknown)?;
        fs::remove_file(dir.join("manifest.json"))?;
        fs::remove_file(marker)?;
        fs::remove_dir(&dir)?;
        tx_engine::sync_parent(&dir)?;
        Ok(())
    }
}
