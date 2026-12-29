//! Restores only authenticated snapshot members and the sidecars belonging
//! to their databases. New user files and unrelated sessions are untouched.
use super::*;
use std::collections::BTreeSet;
use tx_engine::{StagedPayload, TxError, TxRequest};

struct RestorePlan {
    manifest: Manifest,
    pending: Option<TxJournal>,
    live: Option<Inventory>,
    confirmation: String,
}

// A captured endpoint and key are a single generation. If only one file
// existed, restoring changed bytes must not pair them with a newer companion.
// A database-only restore never claims a user-created profile.
fn check_codex_pair(scope: &Scope, inventory: &Inventory) -> Result<(), WorkbenchError> {
    if scope.app != TargetApp::Codex {
        return Ok(());
    }
    let member = |name: &str| {
        inventory
            .files
            .iter()
            .find(|f| f.home == homes::Home::Codex && f.name == name)
    };
    let (old, new) = match (member("config.toml"), member("auth.json")) {
        (Some(config), None) => (config, "auth.json"),
        (None, Some(auth)) => (auth, "config.toml"),
        _ => return Ok(()),
    };
    let original = scope.target(homes::Home::Codex, &old.name)?;
    if scope.target(homes::Home::Codex, new)?.try_exists()?
        && (!original.try_exists()? || tx_engine::file_sha256_hex(&original)? != old.digest)
    {
        return Err(WorkbenchError::precondition(
            "快照缺少与当前 Codex 配置配套的认证或服务地址文件。已保留新增文件，无法安全混合恢复。",
        ));
    }
    Ok(())
}

fn check_claude_pairs(snapshot: &Inventory, current: &Inventory) -> Result<(), WorkbenchError> {
    use homes::{Home, Selector};
    const DESKTOP: &str = "claude_desktop_config.json";
    const META: &str = "configLibrary/_meta.json";
    let stale = || {
        WorkbenchError::precondition(
            "Claude 配置和当前服务条目来自不同快照，已保留现有配置。请先核对桌面端配置库。",
        )
    };
    fn files(inventory: &Inventory, home: Home) -> BTreeMap<&str, &homes::Member> {
        inventory
            .files
            .iter()
            .filter(|file| file.home == home)
            .map(|file| (file.name.as_str(), file))
            .collect()
    }
    for home in [Home::Desktop, Home::DesktopLocal3p, Home::DesktopRoaming3p] {
        let before = files(snapshot, home);
        let live = files(current, home);
        let effective = |name: &str| before.get(name).or_else(|| live.get(name));
        let Some(desktop) = effective(DESKTOP) else {
            continue;
        };
        // A first-party selection cannot activate newly introduced gateways.
        if desktop.selector == Some(Selector::Official) {
            continue;
        }
        // Without a saved appliedId we cannot prove a newly added entry
        // is dormant. In that case guard the complete library namespace.
        let selected = match effective(META).and_then(|meta| meta.selector.as_ref()) {
            Some(Selector::Profile(hash)) => Some(hash),
            Some(Selector::Inactive) => continue,
            _ => None,
        };
        let relevant = |name: &str| {
            name == DESKTOP
                || name == META
                || (name.starts_with("configLibrary/")
                    && selected.is_none_or(|id| *id == homes::profile_key(name)))
        };
        let changed = before.iter().any(|(name, stored)| {
            relevant(name) && live.get(name).is_none_or(|now| now.digest != stored.digest)
        });
        if changed
            && live
                .keys()
                .any(|name| relevant(name) && !before.contains_key(name))
        {
            return Err(stale());
        }
    }
    Ok(())
}

fn plan(
    manager: &OperationCoordinator,
    scope: &Scope,
    id: &str,
) -> Result<RestorePlan, WorkbenchError> {
    manager.require_inactive_replacement(scope.app)?;
    let manifest = manager.available_snapshot(scope, id)?;
    let pending = scope.check_pending(manager, Some(id))?;
    // A torn transaction may currently lack one of the sidecars. The journal
    // binds the pre/post images and recovery verifies every live file.
    let live = if pending.is_none() {
        check_codex_pair(scope, &manifest.inventory)?;
        let current = scope.inventory(manager)?;
        if scope.app == TargetApp::Claude {
            check_claude_pairs(&manifest.inventory, &current)?;
        }
        Some(current)
    } else {
        None
    };
    let confirmation = digest(&(RESTORE, &manifest, &pending, &live, &scope.resources))?;
    Ok(RestorePlan {
        manifest,
        pending,
        live,
        confirmation,
    })
}

struct Item {
    path: PathBuf,
    source: Option<(usize, String)>,
    database: bool,
}

fn targets(scope: &Scope, manifest: &Manifest) -> Result<Vec<Item>, WorkbenchError> {
    let mut items = Vec::new();
    for (index, file) in manifest.inventory.files.iter().enumerate() {
        let database = file.home == homes::Home::Codex && homes::is_database(&file.name);
        items.push(Item {
            path: scope.target(file.home, &file.name)?,
            source: Some((index, file.digest.clone())),
            database,
        });
        if database {
            // A newer live WAL must never attach to a clean, older main DB.
            for suffix in ["-wal", "-shm"] {
                let name = format!("{}{suffix}", file.name);
                if !manifest
                    .inventory
                    .files
                    .iter()
                    .any(|f| f.home == file.home && f.name == name)
                {
                    items.push(Item {
                        path: scope.target(file.home, &name)?,
                        source: None,
                        database: false,
                    });
                }
            }
        }
    }
    Ok(items)
}

fn role(index: usize) -> String {
    format!("profile-{index}")
}

fn settle(
    manager: &OperationCoordinator,
    lock: &TargetLockGuard,
    items: &[Item],
    journal: &TxJournal,
) -> Result<TxState, WorkbenchError> {
    if journal.files.len() != items.len() || journal.post_commit_payload.is_some() {
        return Err(invalid());
    }
    let mut allowed = BTreeSet::new();
    for (index, (file, item)) in journal.files.iter().zip(items).enumerate() {
        if file.role != role(index)
            || Path::new(&file.target_path) != item.path
            || file.expected_after_sha256.as_ref() != item.source.as_ref().map(|(_, hash)| hash)
        {
            return Err(invalid());
        }
        allowed.insert(item.path.clone());
        allowed.insert(tx_scoped_sibling_path(&item.path, &journal.tx_id, "tmp"));
    }
    if load_journal_under_lock(lock, &journal.tx_id)? != *journal {
        return Err(changed());
    }
    // Recovery can bypass the full inventory because a sidecar may be
    // between swaps. A rollback journal is outside the WAL's target set,
    // however, and would be replayed against the wrong database image.
    if matches!(journal.state, TxState::Committing | TxState::RollingBack) {
        for item in items.iter().filter(|item| item.database) {
            homes::require_cold_database(&item.path)?;
        }
    }
    Ok(
        recover_journal_under_lock(lock, &journal.tx_id, &manager.audit_store, &|path| {
            if allowed.contains(path) {
                Ok(())
            } else {
                Err("快照恢复事务引用了未授权文件。".into())
            }
        })?
        .final_state,
    )
}

impl OperationCoordinator {
    pub fn preview_downgrade_restore(
        &self,
        app: TargetApp,
        id: &str,
        probe: &dyn ProcessProbe,
    ) -> Result<DowngradeSnapshotPreview, WorkbenchError> {
        let (_selection, scope) = self.closed_snapshot_scope(app, probe)?;
        let restore = plan(self, &scope, id)?;
        let snapshot = restore.manifest.snapshot;
        Ok(DowngradeSnapshotPreview {
            snapshot_id: Some(snapshot.id),
            app,
            from_version: snapshot.from_version,
            to_version: snapshot.to_version,
            file_count: snapshot.file_count,
            database_count: snapshot.database_count,
            total_bytes: snapshot.total_bytes,
            confirmation: restore.confirmation,
        })
    }

    pub fn restore_downgrade_snapshot(
        &self,
        app: TargetApp,
        id: &str,
        confirmation: &str,
        confirmed: bool,
        probe: &dyn ProcessProbe,
    ) -> Result<DowngradeSnapshot, WorkbenchError> {
        self.restore_downgrade_snapshot_with_vault(
            app,
            id,
            confirmation,
            confirmed,
            probe,
            &SystemVault,
        )
    }

    pub(crate) fn restore_downgrade_snapshot_with_vault(
        &self,
        app: TargetApp,
        id: &str,
        confirmation: &str,
        confirmed: bool,
        probe: &dyn ProcessProbe,
        vault: &dyn CredentialVault,
    ) -> Result<DowngradeSnapshot, WorkbenchError> {
        consent(confirmed)?;
        if !valid_id(id) {
            return Err(invalid());
        }
        let _selection = self.hold_selection(app.as_str())?;
        let tx = format!("restore-{id}-{}", uuid::Uuid::new_v4().simple());
        let operation =
            self.operation_tracker
                .try_enter(RESTORE, &tx, OperationPhase::Preparing)?;
        let closed = || self.downgrade_clients_closed(app, probe);
        closed()?;
        let scope = Scope::new(self, app)?;
        let preview = plan(self, &scope, id)?;
        if preview.confirmation != confirmation {
            return Err(changed());
        }
        let key = archive::ArchiveKey::load(&preview.manifest, vault)?;
        let mut locks = self.shared_state.acquire_ordered_locks(
            &scope.handoff_resources(self),
            &self.flavor_id,
            &tx,
            RESTORE,
        )?;
        let primary = self.shared_state.install_dir_for(scope.primary()?)?.0;
        let lock = locks
            .iter_mut()
            .find(|l| l.root_id() == primary)
            .ok_or_else(invalid)?;
        operation.checkpoint()?;
        closed()?;
        let restore = plan(self, &scope, id)?;
        if restore.confirmation != confirmation {
            return Err(changed());
        }
        let manifest = restore.manifest;
        let items = targets(&scope, &manifest)?;
        for item in &items {
            if !item.path.starts_with(scope.primary()?) {
                lock.allow_external_file(&item.path)?;
            }
        }
        let scratch = archive::unpack(&manifest, &snapshot_root(self)?.join(id), lock, &key, true)?;
        operation.checkpoint()?;
        closed()?;
        if plan(self, &scope, id)?.confirmation != confirmation {
            return Err(changed());
        }
        let live = if let Some(previous) = restore.pending {
            operation.transition(OperationPhase::Committing)?;
            if settle(self, lock, &items, &previous)? == TxState::Committed {
                operation.transition(OperationPhase::Finishing)?;
                return Ok(manifest.snapshot);
            }
            // The rollback itself changed the live preimages. A new preview
            // must authorize overwriting these exact recovered bytes.
            return Err(WorkbenchError::precondition(
                "已回滚中断的恢复事务，请重新预览并确认恢复快照。",
            ));
        } else {
            restore.live.ok_or_else(changed)?
        };
        let mut writes = Vec::new();
        let mut before = BTreeMap::new();
        let mut after = BTreeMap::new();
        let preimages = live
            .files
            .iter()
            .map(|file| Ok((scope.target(file.home, &file.name)?, file.digest.clone())))
            .collect::<Result<BTreeMap<_, _>, WorkbenchError>>()?;
        for (index, item) in items.iter().enumerate() {
            let role = role(index);
            before.insert(role.clone(), preimages.get(&item.path).cloned());
            let payload = item.source.as_ref().map(|(index, hash)| {
                after.insert(role.clone(), hash.clone());
                StagedPayload::TempFile(archive::plain(scratch.path(), *index))
            });
            writes.push(StagedFileWrite {
                role,
                target_path: item.path.clone(),
                payload,
            });
        }
        let mut gate = || {
            let check = || {
                closed()?;
                check_codex_pair(&scope, &manifest.inventory)?;
                if scope.inventory_excluding_stage(self, Some(&tx))? != live {
                    return Err(changed());
                }
                for root in scope.homes.values() {
                    let (_, dir) = self.shared_state.install_dir_for(root)?;
                    ::connections::require_no_pending_switch(&dir, homes::client(app))?;
                }
                operation.transition(OperationPhase::Committing)
            };
            check().map_err(|e| TxError::CommitGate(Box::new(e)))
        };
        let result = TxRequest::new(&tx, app.as_str(), RESTORE, &self.flavor_id, &writes)
            .expected_sources(&before)
            .expected_outputs(&after)
            .before_commit(&mut gate)
            .execute(lock, &self.audit_store);
        if let Err(error) = result {
            // A real process loss leaves its WAL for an explicitly confirmed
            // retry. Ordinary I/O failures are compensated under the same locks.
            if tx_engine::fault_injection::current() == CrashPoint::None {
                if let Some(journal) = scope
                    .check_pending(self, Some(id))?
                    .filter(|j| j.tx_id == tx)
                {
                    closed()?;
                    if settle(self, lock, &items, &journal)? == TxState::Committed {
                        operation.transition(OperationPhase::Finishing)?;
                        return Ok(manifest.snapshot);
                    }
                }
            }
            return Err(error.into());
        }
        operation.transition(OperationPhase::Finishing)?;
        Ok(manifest.snapshot)
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    #[test]
    fn claude_restore_cannot_activate_a_configuration_added_after_capture() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let manager = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("state")),
            PathGuard::empty(),
            AuditStore::open(base.join("audit.jsonl")),
            "test",
        );
        let home = base.join("Claude-3p");
        fs::create_dir(&home).unwrap();
        let scope = Scope::from_homes(
            &manager,
            TargetApp::Claude,
            BTreeMap::from([(homes::Home::DesktopLocal3p, home.clone())]),
        )
        .unwrap();
        let config = home.join("claude_desktop_config.json");
        let library = home.join("configLibrary");
        fs::write(&config, r#"{"deploymentMode":"3p"}"#).unwrap();
        let prior = scope.inventory(&manager).unwrap();
        fs::write(&config, r#"{"deploymentMode":"1p"}"#).unwrap();
        fs::create_dir(&library).unwrap();
        fs::write(library.join("_meta.json"), r#"{"appliedId":"later"}"#).unwrap();
        fs::write(
            library.join("later.json"),
            r#"{"deploymentMode":"3p","inferenceGatewayBaseUrl":"https://later.invalid"}"#,
        )
        .unwrap();
        let live = fs::read(&config).unwrap();
        assert!(check_claude_pairs(&prior, &scope.inventory(&manager).unwrap()).is_err());
        assert_eq!(fs::read(&config).unwrap(), live);
        fs::remove_file(library.join("_meta.json")).unwrap();
        assert!(check_claude_pairs(&prior, &scope.inventory(&manager).unwrap()).is_err());
        fs::write(library.join("_meta.json"), r#"{"appliedId":"later"}"#).unwrap();
        fs::write(&config, r#"{"deploymentMode":"3p"}"#).unwrap();
        let whole = scope.inventory(&manager).unwrap();
        fs::write(&config, r#"{"deploymentMode":"1p"}"#).unwrap();
        fs::write(library.join("other.json"), "user").unwrap();
        check_claude_pairs(&whole, &scope.inventory(&manager).unwrap()).unwrap();
        fs::write(library.join("later.json"), "edited").unwrap();
        let mut library_only = whole;
        library_only
            .files
            .retain(|f| f.name.starts_with("configLibrary/"));
        fs::write(&config, r#"{"deploymentMode":"3p"}"#).unwrap();
        assert!(check_claude_pairs(&library_only, &scope.inventory(&manager).unwrap()).is_err());
    }
}
