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
        let expected_app = self.path_guard.writable_app(install_root)?;
        if app != expected_app {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "请求的应用与已扫描的安装目录不匹配。",
            ));
        }
        let phase_guard =
            self.operation_tracker
                .enter("recover-pending", tx_id, OperationPhase::Preparing);
        phase_guard.checkpoint()?;
        let locks =
            self.acquire_install_and_shared_locks(&expected_app, install_root, tx_id, "recover")?;
        self.check_and_reconcile_shared_codex_claim(&locks, Some(tx_id), Some(probe))?;
        let lock = &locks.install;
        let journal = load_journal_under_lock(lock, tx_id)?;
        if !journal.state.is_terminal() && journal.state != TxState::RecoveryBlockedExternalChange {
            if journal.app != expected_app {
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

        phase_guard.transition(OperationPhase::Committing)?;
        let outcome = recover_journal_under_lock(lock, tx_id, &self.audit_store, &|p| {
            self.validate_recovery_path(&expected_app, tx_id, p)
                .map_err(|err| err.to_string())
        })?;
        phase_guard.transition(OperationPhase::Finishing)?;
        self.clear_shared_codex_claim_if_safe(&locks, tx_id);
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
        let phase_guard =
            self.operation_tracker
                .enter("resolve-blocked", tx_id, OperationPhase::Preparing);
        phase_guard.checkpoint()?;
        let locks = self.acquire_install_and_shared_locks(
            &expected_app,
            install_root,
            tx_id,
            "resolve-blocked",
        )?;
        self.check_and_reconcile_shared_codex_claim(&locks, Some(tx_id), None)?;
        phase_guard.transition(OperationPhase::Committing)?;
        let journal = resolve_blocked_journal_manually_under_lock(
            &locks.install,
            tx_id,
            resolution_note,
            &self.audit_store,
        )?;
        phase_guard.transition(OperationPhase::Finishing)?;
        self.clear_shared_codex_claim_if_safe(&locks, tx_id);
        Ok(journal)
    }
}
