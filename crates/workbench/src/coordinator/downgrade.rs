//! Explicit, client-scoped profile snapshots for controlled downgrades.
//! Never receive a filesystem path or a credential reference from the renderer.
use super::*;
use ::connections::{
    vault::{CredentialVault, SystemVault},
    Client,
};
use homes::{Inventory, Scope};
use tx_engine::AuditSink;

mod archive;
mod deletion;
mod homes;
mod restore;
#[cfg(test)]
mod tests;

const RESTORE: &str = "restore-downgrade-snapshot";
const CREATE: &str = "create-downgrade-snapshot";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DowngradeSnapshot {
    pub id: String,
    pub app: TargetApp,
    pub from_version: String,
    pub to_version: String,
    pub created_at: String,
    pub file_count: u32,
    pub database_count: u32,
    #[ts(type = "number")]
    pub total_bytes: u64,
    pub restore_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub damaged_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct DowngradeSnapshotPreview {
    pub snapshot_id: Option<String>,
    pub app: TargetApp,
    pub from_version: String,
    pub to_version: String,
    pub file_count: u32,
    pub database_count: u32,
    #[ts(type = "number")]
    pub total_bytes: u64,
    pub confirmation: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    snapshot: DowngradeSnapshot,
    flavor_digest: String,
    inventory: Inventory,
}

fn invalid() -> WorkbenchError {
    WorkbenchError::new(
        ErrorCode::IntegrityMismatch,
        "配置快照或 SQLite 一致性校验失败，已停止操作。",
    )
}

fn changed() -> WorkbenchError {
    WorkbenchError::precondition("客户端配置、连接状态或安装目录已变化，请重新预览并确认。")
}

fn consent(confirmed: bool) -> Result<(), WorkbenchError> {
    if !confirmed {
        return Err(WorkbenchError::precondition("请先明确确认配置快照操作。"));
    }
    Ok(())
}

fn digest(value: &impl Serialize) -> Result<String, WorkbenchError> {
    Ok(sha256_hex(&serde_json::to_vec(value)?))
}

fn versions(from: &str, to: &str) -> Result<(), WorkbenchError> {
    if from.trim() != from
        || to.trim() != to
        || from.len() > 128
        || to.len() > 128
        || !installer::is_stable_version(to)
        || installer::compare_dotted_versions(from, to) != Some(std::cmp::Ordering::Greater)
    {
        return Err(WorkbenchError::precondition(
            "请明确指定当前版本与较低的稳定目标版本。",
        ));
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix("downgrade-").is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

fn owns(journal: &TxJournal, manager: &OperationCoordinator, app: TargetApp, id: &str) -> bool {
    journal.action == RESTORE
        && journal.app == app.as_str()
        && journal.flavor_id == manager.flavor_id
        && journal
            .tx_id
            .strip_prefix(&format!("restore-{id}-"))
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn snapshot_root(manager: &OperationCoordinator) -> Result<PathBuf, WorkbenchError> {
    Ok(tx_engine::checked_path(
        &manager.shared_state.base_dir().join("downgrade-snapshots"),
    )?)
}

fn capture_plan(
    manager: &OperationCoordinator,
    scope: &Scope,
    from: &str,
    to: &str,
) -> Result<(DowngradeSnapshotPreview, Inventory), WorkbenchError> {
    versions(from, to)?;
    manager.require_inactive_replacement(scope.app)?;
    scope.check_pending(manager, None)?;
    let current = scope.inventory(manager)?;
    let (file_count, database_count, total_bytes) = current.counts()?;
    let confirmation = digest(&(
        CREATE,
        &manager.flavor_id,
        scope.app,
        from,
        to,
        &current,
        &scope.resources,
    ))?;
    Ok((
        DowngradeSnapshotPreview {
            snapshot_id: None,
            app: scope.app,
            from_version: from.into(),
            to_version: to.into(),
            file_count,
            database_count,
            total_bytes,
            confirmation,
        },
        current,
    ))
}

pub(super) struct CaptureRequest<'a> {
    pub app: TargetApp,
    pub from_version: &'a str,
    pub to_version: &'a str,
    pub confirmation: &'a str,
    pub confirmed: bool,
}

impl OperationCoordinator {
    /// Check under the installation-health lease before publishing a receipt,
    /// and again at the last deployment gate. Deletion requires the same lease
    /// and refuses an active receipt. This read never opens the vault.
    pub(crate) fn require_available_snapshot(
        &self,
        app: TargetApp,
        id: &str,
    ) -> Result<(), WorkbenchError> {
        let scope = Scope::new(self, app)?;
        let manifest = self.available_snapshot(&scope, id)?;
        scope.check_pending(self, None)?;
        // This gate is only for a new deployment. Historical restores remain
        // independent of audit retention and use the authenticated vault key.
        let seal = deletion::snapshot_seal(&snapshot_root(self)?.join(id), &manifest)?;
        let primary = self.shared_state.install_dir_for(scope.primary()?)?.0;
        if !self.audit_store.contains_receipt(|r| {
            r.action == CREATE
                && r.app == app.as_str()
                && r.tx_id.as_deref() == Some(id)
                && r.root_id.as_ref() == Some(&primary)
                && r.target_path == id
                && r.after_sha256.as_ref() == Some(&seal)
        })? {
            return Err(invalid());
        }
        if scope.inventory(self)? != manifest.inventory {
            return Err(changed());
        }
        Ok(())
    }

    /// Keep restoration and a new deployment from crossing between the last
    /// profile check and publication of the installation-health receipt.
    pub(super) fn lock_snapshot_handoff(
        &self,
        app: TargetApp,
        tx: &str,
    ) -> Result<Vec<TargetLockGuard>, WorkbenchError> {
        let scope = Scope::new(self, app)?;
        Ok(self.shared_state.acquire_ordered_locks(
            &scope.handoff_resources(self),
            &self.flavor_id,
            tx,
            "install-health",
        )?)
    }

    fn available_snapshot(&self, scope: &Scope, id: &str) -> Result<Manifest, WorkbenchError> {
        let root = snapshot_root(self)?;
        let manifest = archive::read(&root, id)?;
        if deletion::pending(&root.join(id))? {
            return Err(WorkbenchError::precondition(
                "该快照正在删除，请先完成删除操作。",
            ));
        }
        if manifest.snapshot.app != scope.app
            || manifest.flavor_digest != sha256_hex(self.flavor_id.as_bytes())
            || manifest.inventory.bindings != scope.bindings()?
            || manifest.inventory.generation != scope.generation(self)?
        {
            return Err(changed());
        }
        for member in &manifest.inventory.files {
            scope.target(member.home, &member.name)?;
        }
        Ok(manifest)
    }

    fn closed_snapshot_scope(
        &self,
        app: TargetApp,
        probe: &dyn ProcessProbe,
    ) -> Result<(std::sync::RwLockReadGuard<'_, ()>, Scope), WorkbenchError> {
        let selection = self.hold_selection(app.as_str())?;
        self.downgrade_clients_closed(app, probe)?;
        Ok((selection, Scope::new(self, app)?))
    }

    pub(crate) fn downgrade_clients_closed(
        &self,
        app: TargetApp,
        probe: &dyn ProcessProbe,
    ) -> Result<(), WorkbenchError> {
        self.connection_client_closed(homes::client(app), probe)
    }

    pub fn preview_downgrade_snapshot(
        &self,
        app: TargetApp,
        from_version: &str,
        to_version: &str,
        probe: &dyn ProcessProbe,
    ) -> Result<DowngradeSnapshotPreview, WorkbenchError> {
        let (_selection, scope) = self.closed_snapshot_scope(app, probe)?;
        Ok(capture_plan(self, &scope, from_version, to_version)?.0)
    }

    pub fn create_downgrade_snapshot(
        &self,
        app: TargetApp,
        from_version: &str,
        to_version: &str,
        confirmation: &str,
        confirmed: bool,
        probe: &dyn ProcessProbe,
    ) -> Result<DowngradeSnapshot, WorkbenchError> {
        consent(confirmed)?;
        let _selection = self.hold_selection(app.as_str())?;
        let operation = self.operation_tracker.try_enter(
            CREATE,
            tx_engine::next_tx_id("snapshot"),
            OperationPhase::Preparing,
        )?;
        let closed = || {
            operation.checkpoint()?;
            self.downgrade_clients_closed(app, probe)
        };
        let snapshot = self.create_downgrade_snapshot_with_commit_gate(
            CaptureRequest {
                app,
                from_version,
                to_version,
                confirmation,
                confirmed,
            },
            &closed,
            &SystemVault,
            &|| operation.transition(OperationPhase::Committing),
        )?;
        operation.transition(OperationPhase::Finishing)?;
        Ok(snapshot)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn create_downgrade_snapshot_with_vault(
        &self,
        app: TargetApp,
        from_version: &str,
        to_version: &str,
        confirmation: &str,
        confirmed: bool,
        check_closed: &dyn Fn() -> Result<(), WorkbenchError>,
        vault: &dyn CredentialVault,
    ) -> Result<DowngradeSnapshot, WorkbenchError> {
        self.create_downgrade_snapshot_with_commit_gate(
            CaptureRequest {
                app,
                from_version,
                to_version,
                confirmation,
                confirmed,
            },
            check_closed,
            vault,
            &|| Ok(()),
        )
    }

    /// The deployment owns the operation ticket and selection guard. No
    /// installation/profile lock may be held when entering this function.
    pub(super) fn create_downgrade_snapshot_with_commit_gate(
        &self,
        request: CaptureRequest<'_>,
        check_closed: &dyn Fn() -> Result<(), WorkbenchError>,
        vault: &dyn CredentialVault,
        begin_commit: &dyn Fn() -> Result<(), WorkbenchError>,
    ) -> Result<DowngradeSnapshot, WorkbenchError> {
        let CaptureRequest {
            app,
            from_version,
            to_version,
            confirmation,
            confirmed,
        } = request;
        consent(confirmed)?;
        check_closed()?;
        let scope = Scope::new(self, app)?;
        let (plan, inventory) = capture_plan(self, &scope, from_version, to_version)?;
        if plan.confirmation != confirmation {
            return Err(changed());
        }
        let id = format!("downgrade-{}", uuid::Uuid::new_v4().simple());
        let manifest = Manifest {
            schema_version: 1,
            flavor_digest: sha256_hex(self.flavor_id.as_bytes()),
            snapshot: DowngradeSnapshot {
                id,
                app,
                from_version: from_version.into(),
                to_version: to_version.into(),
                created_at: chrono::Utc::now().to_rfc3339(),
                file_count: plan.file_count,
                database_count: plan.database_count,
                total_bytes: plan.total_bytes,
                restore_pending: false,
                damaged_count: None,
            },
            inventory,
        };
        let seal = archive::with_key(self, &manifest, vault, |key| {
            let locks = self.shared_state.acquire_ordered_locks(
                &scope.handoff_resources(self),
                &self.flavor_id,
                &manifest.snapshot.id,
                CREATE,
            )?;
            check_closed()?;
            if capture_plan(self, &scope, from_version, to_version)?
                .0
                .confirmation
                != confirmation
            {
                return Err(changed());
            }
            check_closed()?;
            let root_id = self.shared_state.install_dir_for(scope.primary()?)?.0;
            let primary = locks
                .iter()
                .find(|lock| lock.root_id() == root_id)
                .ok_or_else(invalid)?;
            archive::publish(self, &scope, &manifest, primary, key, &|| {
                check_closed()?;
                if capture_plan(self, &scope, from_version, to_version)?
                    .0
                    .confirmation
                    != confirmation
                {
                    return Err(changed());
                }
                begin_commit()
            })
        })?;
        let snapshot = manifest.snapshot;
        self.audit_store
            .append_idempotent(AuditRecord {
                timestamp: snapshot.created_at.clone(),
                app: app.as_str().into(),
                action: CREATE.into(),
                tx_id: Some(snapshot.id.clone()),
                root_id: Some(self.shared_state.install_dir_for(scope.primary()?)?.0),
                target_path: snapshot.id.clone(),
                before_sha256: None,
                after_sha256: Some(seal),
                backup_path: None,
                files: Vec::new(),
                note: format!(
                    "{} → {}，{} 个配置和索引文件",
                    from_version, to_version, snapshot.file_count
                ),
            })
            .map_err(|_| {
                WorkbenchError::unknown("配置快照已保留，但审计记录未完成，已暂停回退。")
            })?;
        Ok(snapshot)
    }

    pub fn list_downgrade_snapshots(
        &self,
        app: TargetApp,
    ) -> Result<Vec<DowngradeSnapshot>, WorkbenchError> {
        let root = snapshot_root(self)?;
        if !root.try_exists()? {
            return Ok(Vec::new());
        }
        let _selection = self.hold_selection(app.as_str())?;
        let scope = Scope::new(self, app)?;
        let (_, state) = self.shared_state.install_dir_for(scope.primary()?)?;
        let pending = discover_pending_journals_readonly(&state)?;
        let mut snapshots = Vec::new();
        let mut damaged = 0u32;
        let expected = digest(&(
            app,
            sha256_hex(self.flavor_id.as_bytes()),
            scope.bindings()?,
        ))?;
        let mut unknown = 0u32;
        let mut foreign = false;
        for item in fs::read_dir(&root)? {
            let item = item?;
            let Some(id) = item
                .file_name()
                .to_str()
                .map(str::to_owned)
                .filter(|id| valid_id(id))
            else {
                continue;
            };
            let Ok(manifest) = archive::read(&root, &id) else {
                if matches!(
                    deletion::completed_residue(self, &scope, &id, &item.path()),
                    Ok(Some(_))
                ) {
                    continue;
                }
                match archive::owner_hint(&item.path()) {
                    Some(origin) if origin == expected => damaged = damaged.saturating_add(1),
                    Some(_) => foreign = true,
                    None => unknown = unknown.saturating_add(1),
                }
                continue;
            };
            if archive::owner(&manifest)? != expected {
                foreign = true;
                continue;
            }
            let mut snapshot = manifest.snapshot;
            snapshot.restore_pending = pending.iter().any(|journal| owns(journal, self, app, &id));
            snapshots.push(snapshot);
        }
        snapshots.sort_by(|a, b| {
            b.restore_pending
                .cmp(&a.restore_pending)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });
        // Pre-hint folders with an unreadable manifest cannot be assigned
        // across multiple clients. Retain the single-owner legacy warning.
        if !foreign && !snapshots.is_empty() {
            damaged = damaged.saturating_add(unknown);
        }
        if damaged > 0 {
            if let Some(first) = snapshots.first_mut() {
                first.damaged_count = Some(damaged);
            } else {
                return Err(invalid());
            }
        }
        Ok(snapshots)
    }
}

// Called with the ledger lock held. Do not acquire a resource lock or
// access the vault here. A completed delete may leave only an empty marker
// after the manifest and all ciphertext have already been retired.
pub(super) fn pending_deletion(base: &Path) -> std::io::Result<bool> {
    let checked = |path: &Path| tx_engine::checked_path(path).map_err(std::io::Error::other);
    let dir = checked(&base.join("downgrade-snapshots"))?;
    if !dir.try_exists()? {
        return Ok(false);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(valid_id) {
            continue;
        }
        let path = checked(&entry.path())?;
        if deletion::pending(&path).map_err(std::io::Error::other)? {
            for item in fs::read_dir(path)? {
                if item?.file_name() != deletion::MARKER {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}
