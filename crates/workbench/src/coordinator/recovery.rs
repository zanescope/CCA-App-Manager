//! Guarded discovery, recovery and manual resolution.

use super::*;

impl OperationCoordinator {
    pub(super) fn validate_recovery_path(
        &self,
        app: &str,
        tx_id: &str,
        path: &Path,
    ) -> Result<(), WorkbenchError> {
        if self.path_guard.validate_allowed(path).is_ok() {
            return Ok(());
        }
        if app == "codex" {
            if let Ok(base) = tx_engine::checked_path(self.shared_state.base_dir()) {
                let plugins_dir = base.join("codex-plugins");
                if path.parent() == Some(plugins_dir.as_path()) {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        let valid_name = !name.contains("..")
                            && (name.ends_with(".json")
                                || name.ends_with(&format!(".{tx_id}.tmp"))
                                || name.ends_with(&format!(".{tx_id}.prev"))
                                || name.ends_with(&format!(".{tx_id}.rb.tmp")));
                        if valid_name {
                            return Ok(());
                        }
                    }
                }
            }
            if let Some(raw_cfg) = self.codex_config_path.as_ref() {
                if let Ok(patch_path) = self.codex_locale_patch_path(raw_cfg) {
                    let allowed_artifacts = [
                        patch_path.clone(),
                        tx_scoped_sibling_path(&patch_path, tx_id, "tmp"),
                        tx_scoped_sibling_path(&patch_path, tx_id, "prev"),
                        tx_scoped_sibling_path(&patch_path, tx_id, "rb.tmp"),
                    ];
                    if allowed_artifacts.iter().any(|candidate| candidate == path) {
                        return Ok(());
                    }
                }
            }
        }
        Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            format!(
                "恢复路径不在已授权白名单或受信任状态路径内，已拒绝操作: {}",
                path.display()
            ),
        ))
    }
    /// Finalize completed transactions before clearing the user-visible audit.
    /// A live or unresolved transaction retains its recovery evidence.
    pub fn clear_settled_audit(&self) -> Result<usize, WorkbenchError> {
        let tx = tx_engine::next_tx_id("audit-clear");
        let _phase =
            self.operation_tracker
                .try_enter("audit-clear", &tx, OperationPhase::Finishing)?;
        let base = tx_engine::checked_path(self.shared_state.base_dir())?;
        let clear = || {
            self.audit_store.clear_checked(|| {
                self.require_unleased_snapshot_receipts()
                    .map_err(std::io::Error::other)?;
                if super::downgrade::pending_deletion(&base)? {
                    return Err(std::io::Error::other("请先完成回退快照删除，再清空审计。"));
                }
                Ok(())
            })
        };
        if !base.try_exists()? {
            return clear();
        }
        self.settle_retired_snapshots(&tx)?;
        let mut known = self
            .path_guard
            .snapshot_roots()
            .into_iter()
            .map(|item| item.path)
            .collect::<Vec<_>>();
        if let Some(home) = self.codex_config_path.as_deref().and_then(Path::parent) {
            known.push(home.to_owned());
        }
        let mut resources = Vec::new();
        for root in known {
            let (_, dir) = self.shared_state.install_dir_for(&root)?;
            if dir.try_exists()? {
                resources.push(root);
            }
        }
        let guards = self.shared_state.acquire_ordered_locks(
            &resources,
            &self.flavor_id,
            &tx,
            "audit-clear",
        )?;
        let pending = || WorkbenchError::precondition("请先恢复未结算的事务，再清空审计。");
        let mut orphan_locks = Vec::new();
        for entry in fs::read_dir(&base)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|id| tx_engine::is_sha256_hex(id)) else {
                continue;
            };
            let state = tx_engine::checked_path(&entry.path())?;
            if !state.is_dir() {
                continue;
            }
            if let Some(guard) = guards.iter().find(|g| g.root_id() == id) {
                // Already in Finishing. Do not admit nested operations during the clear.
                if !reread_and_finalize_under_lock(guard, &self.audit_store)?
                    .unresolved_journals
                    .is_empty()
                {
                    return Err(pending());
                }
            } else {
                // Unregistered installs and shared profile homes have no safe
                // mutation authority here. Hold their read locks through clear.
                let path = tx_engine::checked_path(&state.join("target.lock"))?;
                match fs::File::open(&path) {
                    Ok(file) => {
                        tx_engine::lock_file_shared(&file).map_err(|_| pending())?;
                        orphan_locks.push(file);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                }
                if !discover_pending_journals_readonly(&state)?.is_empty() {
                    return Err(pending());
                }
            }
            if tx_engine::has_pending_backup_work(&state)? {
                return Err(pending());
            }
            installer::cli_manager::require_no_pending_cli_install(&state)?;
            for marker in [
                "native-intent.json",
                "dir-publish.json",
                "portable-staging.json",
                "uninstall-tx.json",
                "active-shared-tx.json",
            ] {
                if tx_engine::checked_path(&state.join(marker))?.try_exists()? {
                    return Err(pending());
                }
            }
            use ::connections::Client;
            for client in [
                Client::Codex,
                Client::ClaudeDesktop,
                Client::ClaudeCode,
                Client::Antigravity,
            ] {
                ::connections::require_no_pending_switch(&state, client).map_err(|_| pending())?;
            }
        }
        clear()
    }

    /// Phase A: strictly read-only discovery of any unresolved or unfinalized journals
    /// for `install_root`. Performs ZERO disk writes.
    pub fn discover_pending(&self, install_root: &Path) -> Result<Vec<TxJournal>, WorkbenchError> {
        self.path_guard.install_root(install_root)?;
        let (_, state_dir) = self.shared_state.install_dir_for(install_root)?;
        discover_pending_journals_readonly(&state_dir).map_err(WorkbenchError::from)
    }
    /// Phase B: Guarded crash recovery under `TargetLock` -> lock-inner re-read -> `PathGuard` -> `ProcessGuard`.
    pub fn recover_pending(
        &self,
        app: &str,
        install_root: &Path,
        tx_id: &str,
        probe: &dyn ProcessProbe,
    ) -> Result<RecoveryOutcome, WorkbenchError> {
        let session =
            self.lock_mutation_root(app, install_root, tx_id, "recover-pending", "recover")?;
        let locks = &session.locks;
        self.check_and_reconcile_shared_codex_claim(locks, Some(tx_id), Some(probe))?;
        let lock = &locks.install;
        let journal = load_journal_under_lock(lock, tx_id)?;
        if !journal.state.is_terminal() && journal.state != TxState::RecoveryBlockedExternalChange {
            if journal.app != app {
                return Err(WorkbenchError::new(
                    ErrorCode::PreconditionFailed,
                    "事务记录的应用与安装目录不匹配。",
                ));
            }
            let report = check_app_processes_for_target_with_probe(
                &journal.app,
                Some(install_root),
                None,
                probe,
            );
            if let Some(blocked) = report.into_blocking_error() {
                return Err(blocked);
            }
        }

        // The handoff is a single file in the locked installation's
        // state, outside the client path allowlist. Include only its exact
        // WAL participant and this transaction's derived staging path.
        let handoff = if app == "antigravity"
            && journal.is_blocking()
            && journal
                .files
                .iter()
                .any(|item| item.role == super::antigravity_portal::HANDOFF_ROLE)
        {
            let path = lock.validate_target(
                &lock
                    .install_state_dir()
                    .join(tx_engine::shared_state::GATEWAY_HANDOFF_FILE),
            )?;
            let tmp = tx_scoped_sibling_path(&path, tx_id, "tmp");
            Some([path, tmp])
        } else {
            None
        };
        session.enter_committing()?;
        let outcome = recover_journal_under_lock(lock, tx_id, &self.audit_store, &|p| {
            if handoff
                .as_ref()
                .is_some_and(|pair| pair.iter().any(|path| path == p))
            {
                return Ok(());
            }
            self.validate_recovery_path(app, tx_id, p)
                .map_err(|err| err.to_string())
        })?;
        session.enter_finishing()?;
        self.clear_shared_codex_claim_if_safe(locks, tx_id);
        Ok(outcome)
    }
    /// Explicitly mark a `RECOVERY_BLOCKED_EXTERNAL_CHANGE` journal resolved after user inspection.
    pub fn resolve_blocked_manually(
        &self,
        install_root: &Path,
        tx_id: &str,
        resolution_note: &str,
    ) -> Result<TxJournal, WorkbenchError> {
        let expected_app = self.path_guard.writable_app(install_root)?;
        let session = self.lock_mutation_root(
            &expected_app,
            install_root,
            tx_id,
            "resolve-blocked",
            "resolve-blocked",
        )?;
        let locks = &session.locks;
        self.check_and_reconcile_shared_codex_claim(locks, Some(tx_id), None)?;
        session.enter_committing()?;
        let journal = resolve_blocked_journal_manually_under_lock(
            &locks.install,
            tx_id,
            resolution_note,
            &self.audit_store,
        )?;
        session.enter_finishing()?;
        self.clear_shared_codex_claim_if_safe(locks, tx_id);
        Ok(journal)
    }
}
