//! Installation-root mutation authority. The locks and quit guard live for the entire write.
use super::*;
use crate::operation_guard::OperationPhaseGuard;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InstallMutation {
    Localize(TargetApp),
    Patch,
    Restore,
    CodexRestore,
    CodexSidebarInstall,
    CodexSidebarRemove,
    AntigravityPortalInstall,
    AntigravityPortalRemove,
    ClaudePortalInstall,
    ClaudePortalRemove,
    Backup,
    AcceptBaseline,
}

impl InstallMutation {
    fn action(self) -> &'static str {
        match self {
            Self::Localize(_) | Self::Patch => "localize",
            Self::Restore | Self::CodexRestore => "restore",
            Self::CodexSidebarInstall => "sidebar-install",
            Self::CodexSidebarRemove => "sidebar-remove",
            Self::AntigravityPortalInstall => "antigravity-portal-install",
            Self::AntigravityPortalRemove => "antigravity-portal-remove",
            Self::ClaudePortalInstall => "claude-portal-install",
            Self::ClaudePortalRemove => "claude-portal-remove",
            Self::Backup => "backup",
            Self::AcceptBaseline => "accept-local-baseline",
        }
    }

    fn adapter_specific(self) -> bool {
        matches!(
            self,
            Self::Localize(_)
                | Self::CodexRestore
                | Self::CodexSidebarInstall
                | Self::CodexSidebarRemove
                | Self::AntigravityPortalInstall
                | Self::AntigravityPortalRemove
                | Self::ClaudePortalInstall
                | Self::ClaudePortalRemove
        )
    }
}

pub(super) struct GuardedMutationSession<'a, T = InstallTargetFiles> {
    // Fields drop in declaration order. Release the OS locks before waking the next writer.
    pub(super) locks: GuardedTargetLocks,
    pub(super) phase: OperationPhaseGuard<'a>,
    pub(super) target: T,
    pub(super) adapter: &'static ClientAdapter,
}

impl<T> GuardedMutationSession<'_, T> {
    pub(super) fn enter_committing(&self) -> Result<(), WorkbenchError> {
        self.phase.transition(OperationPhase::Committing)
    }

    pub(super) fn enter_wal_commit(&self) -> tx_engine::Result<()> {
        self.enter_committing()
            .map_err(|err| tx_engine::TxError::CommitGate(Box::new(err)))
    }

    pub(super) fn enter_finishing(&self) -> Result<(), WorkbenchError> {
        self.phase.transition(OperationPhase::Finishing)
    }
}

/// Keep the shared config's owner visible across a process crash. Clearing a claim on scope
/// exit is safe only once its specific WAL is absent or fully finalized (including rollback).
pub(super) struct SharedWriteClaim<'a> {
    coordinator: &'a OperationCoordinator,
    locks: &'a GuardedTargetLocks,
}

impl Drop for SharedWriteClaim<'_> {
    fn drop(&mut self) {
        self.coordinator
            .clear_shared_codex_claim_if_safe(self.locks, &self.locks.install.owner().tx_id);
    }
}

impl OperationCoordinator {
    /// Use the same identities as TargetLock, including a shared CODEX_HOME
    /// even when two Codex installations have different installation roots.
    pub(super) fn enter_install_operation(
        &self,
        app: &str,
        root: &Path,
        label: &str,
        tx_id: &str,
    ) -> Result<OperationPhaseGuard<'_>, WorkbenchError> {
        let mut targets = vec![tx_engine::canonical_install_root_id(root)?.1];
        if app == "codex" {
            if let Some(home) = self.codex_config_path.as_deref().and_then(Path::parent) {
                targets.push(tx_engine::canonical_install_root_id(home)?.1);
            }
        }
        self.operation_tracker
            .enter_for_targets(label, tx_id, targets)
    }

    pub(super) fn claim_for_writes<'a, T>(
        &'a self,
        session: &'a GuardedMutationSession<'_, T>,
        writes: &[StagedFileWrite],
    ) -> Result<Option<SharedWriteClaim<'a>>, WorkbenchError> {
        if writes.is_empty() || session.locks.shared_claim_state_dir().is_none() {
            return Ok(None);
        }
        session.phase.checkpoint()?;
        let owner = session.locks.install.owner();
        tx_engine::require_new_tx_id(&session.locks.install, &owner.tx_id)?;
        self.record_shared_codex_claim(&session.locks, &owner.tx_id, &owner.operation)?;
        Ok(Some(SharedWriteClaim {
            coordinator: self,
            locks: &session.locks,
        }))
    }

    /// A recovery request can be valid even when the damaged root no longer has an ASAR.
    /// This stage admits only the registered writable app and owns both locks in fixed order.
    pub(super) fn lock_mutation_root(
        &self,
        app: &str,
        root: &Path,
        tx_id: &str,
        label: &str,
        action: &str,
    ) -> Result<GuardedMutationSession<'_, ()>, WorkbenchError> {
        if self.path_guard.writable_app(root)? != app {
            return Err(WorkbenchError::precondition(
                "应用与已扫描的安装目录不匹配。",
            ));
        }
        let adapter = ClientAdapter::for_install(app)?;
        let phase = self.enter_install_operation(app, root, label, tx_id)?;
        // The preceding task may have unregistered the installation while we waited.
        if phase.was_queued && self.path_guard.writable_app(root)? != app {
            return Err(WorkbenchError::precondition(
                "应用与已扫描的安装目录不匹配。",
            ));
        }
        let locks = self.acquire_install_and_shared_locks(app, root, tx_id, action)?;
        Ok(GuardedMutationSession {
            locks,
            phase,
            target: (),
            adapter,
        })
    }

    /// Validate every user path before creating lock state. While both locks are held, replay
    /// terminal work, exclude pending writes, check live processes, and rebind any recovered
    /// portable layout. The caller can only move past Preparing through the returned session.
    pub(super) fn begin_mutation<'a, 'p>(
        &'a self,
        target: &InstallTargetFiles,
        operation: InstallMutation,
        tx_id: &str,
        additional_paths: impl IntoIterator<Item = &'p Path>,
        verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<GuardedMutationSession<'a>, WorkbenchError> {
        let adapter = ClientAdapter::for_install(&target.app)?;
        let expected = match operation {
            InstallMutation::Localize(kind) => Some(kind),
            InstallMutation::CodexRestore
            | InstallMutation::CodexSidebarInstall
            | InstallMutation::CodexSidebarRemove => Some(TargetApp::Codex),
            InstallMutation::AntigravityPortalInstall
            | InstallMutation::AntigravityPortalRemove => Some(TargetApp::Antigravity),
            InstallMutation::ClaudePortalInstall | InstallMutation::ClaudePortalRemove => {
                Some(TargetApp::Claude)
            }
            _ => None,
        };
        if expected.is_some_and(|kind| kind != adapter.kind) {
            return Err(WorkbenchError::precondition("所选适配器与安装目标不匹配。"));
        }
        self.validate_target_paths(target)?;
        for path in additional_paths {
            self.path_guard.validate_allowed(path)?;
        }

        #[cfg(windows)]
        self.prepare_store_code_cache(target);
        let action = operation.action();
        let label = match operation {
            InstallMutation::Patch | InstallMutation::AcceptBaseline => action.to_owned(),
            _ => format!("{}-{action}", target.app),
        };
        let session =
            self.lock_mutation_root(&target.app, &target.install_root, tx_id, &label, action)?;
        let locks = &session.locks;
        let phase = &session.phase;
        if phase.was_queued {
            self.validate_target_paths(target)?;
        }
        let lock = &locks.install;
        if matches!(operation, InstallMutation::Localize(_)) {
            tx_engine::require_new_tx_id(lock, tx_id)?;
        }
        let finalize_label = if operation.adapter_specific() {
            format!("{}-install-wal-finalize", target.app)
        } else {
            "install-wal-finalize".to_owned()
        };
        self.reconcile_before_install_write(locks, &finalize_label, Some(probe))?;
        if target.app == "antigravity"
            && !matches!(
                operation,
                InstallMutation::Restore
                    | InstallMutation::AntigravityPortalRemove
                    | InstallMutation::AntigravityPortalInstall
            )
            && tx_engine::checked_path(
                &lock
                    .install_state_dir()
                    .join(tx_engine::shared_state::GATEWAY_HANDOFF_FILE),
            )?
            .try_exists()?
        {
            return Err(WorkbenchError::precondition(
                "Antigravity 网关配置移交未完成。请重试还原或重新安装插件。",
            ));
        }
        let uninstall = lock.install_state_dir().join("uninstall-tx.json");
        if uninstall.try_exists()? {
            if fs_guard::is_symlink_or_reparse(&uninstall)? {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "卸载日志路径不是受信任的普通文件。",
                ));
            }
            // The installer can retire a fully completed marker but must refuse a pending
            // uninstall. Preserve the parent Preparing phase while protecting that cleanup.
            let cleanup = std::cell::OnceCell::new();
            installer::portable_publish::ensure_directory_publish_ready(lock, &|| {
                cleanup.get_or_init(|| {
                    self.operation_tracker.enter(
                        "uninstall-marker-finalize",
                        tx_id,
                        OperationPhase::Finishing,
                    )
                });
                Ok(())
            })?;
        }
        let check_processes = |target: &InstallTargetFiles| {
            let report = check_app_processes_for_target_with_probe(
                &target.app,
                Some(&target.install_root),
                target.exe_path.as_deref(),
                probe,
            );
            match report.into_blocking_error() {
                Some(blocked) => Err(blocked),
                None => Ok(()),
            }
        };
        check_processes(target)?;
        let target = if adapter.handles_store_publish() {
            let recovery = self.reconcile_all_pending_publishes_under_lock(lock, &target.app)?;
            let changed = recovery.recovered_any;
            let refreshed = Self::apply_recovered_target(target, recovery);
            if changed {
                // Recovery can replace a flat Codex.exe target with a nested ChatGPT.exe target.
                // Reapply the process policy to that published generation before touching it.
                check_processes(&refreshed)?;
            }
            self.validate_target_paths(&refreshed)?;
            if !matches!(
                operation,
                InstallMutation::AcceptBaseline | InstallMutation::Patch
            ) {
                self.try_backfill_legacy_store_provenance_under_lock(
                    phase, lock, &refreshed, verifier,
                )?;
            }
            refreshed
        } else {
            target.clone()
        };
        if matches!(
            operation,
            InstallMutation::Localize(_)
                | InstallMutation::Patch
                | InstallMutation::CodexSidebarInstall
                | InstallMutation::ClaudePortalInstall
                | InstallMutation::AntigravityPortalInstall
        ) {
            archive_guard::check_host(&target)?;
        }
        // A signed rule can veto an installation, including the upgrade handoff.
        // It can never authorize a target, bypass baseline checks or block removal.
        match operation {
            InstallMutation::Localize(_) | InstallMutation::Patch => {
                electron_state::preflight_macos_bundle_write(&target)?;
                crate::compatibility::enforce(self, &target, false)?;
            }
            InstallMutation::CodexSidebarInstall
            | InstallMutation::ClaudePortalInstall
            | InstallMutation::AntigravityPortalInstall => {
                crate::compatibility::enforce(self, &target, true)?;
            }
            _ => {}
        }
        phase.checkpoint()?;
        Ok(GuardedMutationSession {
            locks: session.locks,
            phase: session.phase,
            target,
            adapter,
        })
    }

    pub(super) fn reconcile_before_install_write(
        &self,
        locks: &GuardedTargetLocks,
        finalize_label: &str,
        probe: Option<&dyn ProcessProbe>,
    ) -> Result<electron_state::LockInspectionSummary, WorkbenchError> {
        let mut inspection =
            self.finalize_terminal_journals_under_lock(&locks.install, finalize_label)?;
        self.check_and_reconcile_shared_codex_claim(locks, None, probe)?;
        // CODEX_HOME can be this very install root; claim reconciliation can have just replayed
        // its uninstall-locale journal. Never use the pre-replay snapshot to block the next write.
        if inspection
            .unresolved_journals
            .iter()
            .any(|journal| journal.action == "uninstall-locale-revert")
        {
            let refreshed =
                self.finalize_terminal_journals_under_lock(&locks.install, finalize_label)?;
            inspection.unresolved_journals = refreshed.unresolved_journals;
            inspection
                .finalized_terminal_tx_ids
                .extend(refreshed.finalized_terminal_tx_ids);
        }
        if let Some(blocking) = inspection.unresolved_journals.first() {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!(
                    "存在未解决事务 {}（{:?}），请先执行受控恢复。",
                    blocking.tx_id, blocking.state
                ),
            ));
        }
        Ok(inspection)
    }
}
