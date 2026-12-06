//! Unified Rust `OperationCoordinator` enforcing the complete M1 safety pipeline across
//! every mutation and crash-recovery entry point:
//!
//! 1. Read-only pending discovery (Phase A, zero disk writes)
//! 2. Cross-process / cross-flavor `TargetLock`
//! 3. Lock-inner journal re-read & idempotent post-terminal finalization
//! 4. `PathGuard` allowlist enforcement
//! 5. Read-only `ProcessGuard` blocking while target clients run
//! 6. 7-state baseline classification & version-bound `BackupSet`
//! 7. WAL `tx-journal.json` commit / re-entrant recovery
//! 8. Persistent idempotent JSONL `AuditStore`
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use adapter_codex::{
    plan_apply_locale_override, plan_codex_asar_file, plan_revert_locale_override,
    resolve_codex_payload_root, validate_codex_portable_source,
    validate_codex_portable_source_with_trusted_blockmap,
    verify_codex_portable_destination_with_trusted_blockmap, CodexPortableCloneReport,
    ExpectedCodexPortableDigest, I18nGateResult, JsLiteralPatchStats, LocaleApplyPlan,
    LocaleFieldPatch, LocaleRevertPlan,
};
use asar_core::AsarPatchSpec;
use electron_state::{
    accept_unverified_version_as_local_baseline_with_bundle_sync, classify_install_baseline,
    create_versioned_backup_set_with_bundle_sync, discover_pending_journals_readonly,
    execute_versioned_asar_patch_with_precommit, execute_versioned_restore_with_precommit,
    load_active_backup, load_journal_under_lock, recover_journal_under_lock,
    reread_and_finalize_under_lock, resolve_blocked_journal_manually_under_lock,
    tx_scoped_sibling_path, AuditFileRecord, AuditRecord, BackupSetManifest,
    BaselineClassification, BaselineProvenance, CrashPoint, InstallBaselineState,
    InstallTargetFiles, RecoveryOutcome, SharedStateRoot, SignatureVerifier, StagedFileWrite,
    TargetLockGuard, TxJournal, TxState, VersionedPatchResult,
};
use i18n_pack::{resolve_pack, PackLocale, TargetApp};
use serde::{Deserialize, Serialize};
use tx_engine::sha256_hex;

use crate::audit_store::AuditStore;
use crate::operation_guard::{
    ActiveOperationSnapshot, OperationPhase, OperationStateTracker, QuitPolicy,
};
use crate::path_guard::PathGuard;
use crate::process_guard::{check_app_processes_for_target_with_probe, ProcessProbe};
use crate::signature_registry::SignatureVerifierRegistry;
use crate::{ErrorCode, WorkbenchError};

mod antigravity;
mod antigravity_plugin;
mod antigravity_portal;
mod claude;
mod claude_portable;
mod claude_portal;
mod claude_statusline;
mod codex;
mod codex_account_sidebar;
mod codex_native_mcp;
pub(crate) mod connections;
mod installations;
mod lifecycle;
mod mutation;
pub(crate) mod portable;
mod recovery;

#[cfg(test)]
mod tests;

pub use antigravity::{
    AntigravityLocalizeOptions, AntigravityLocalizeResult, AntigravityRestoreResult,
};
pub use antigravity_plugin::AntigravityAppPluginInstallResult;
pub use antigravity_portal::{
    AntigravityPortalApplyResult, AntigravityPortalRemoveResult, AntigravityPortalRouteState,
};
pub use claude::{ClaudeLocalizeOptions, ClaudeLocalizeResult};
pub use claude_portable::{default_claude_portable_dir, ClaudePortableCloneReport};
pub use claude_portal::{ClaudePortalApplyResult, ClaudePortalRemoveResult};
pub use claude_statusline::{ClaudeStatusLineApplyResult, ClaudeStatusLineRemoveResult};
pub use codex::{
    CodexLocaleRevertStatus, CodexLocaleUpdateStatus, CodexLocalizeOptions, CodexLocalizeResult,
    CodexRestoreResult,
};
pub use codex_account_sidebar::{CodexAccountSidebarAction, CodexAccountSidebarPreview};
pub use codex_native_mcp::CodexNativeMcpInstallReport;
pub use lifecycle::{
    default_managed_app_dir, CodexArchiveInstallOptions, CodexArchiveInstallResult,
    RelocalizeHandoffStatus,
};
pub use portable::{PortableCopyFault, RegisteredPortableEntry};

use crate::client_adapter::ClientAdapter;
use mutation::InstallMutation;

pub(super) struct GuardedTargetLocks {
    pub(super) install: TargetLockGuard,
    pub(super) codex_config: Option<TargetLockGuard>,
    pub(super) codex_external_files: Option<(PathBuf, PathBuf)>,
}

impl GuardedTargetLocks {
    /// State directory holding `active-shared-tx.json` for Codex's shared `config.toml`.
    /// When `CODEX_HOME` is the installation root itself, `codex_config` is `None` to avoid
    /// double-locking the same lock file, so we reuse `install.install_state_dir()` which
    /// already holds the exact exclusive OS file lock for that directory.
    pub(super) fn shared_claim_state_dir(&self) -> Option<&Path> {
        if let Some(ref cfg_lock) = self.codex_config {
            Some(cfg_lock.install_state_dir())
        } else if self.codex_external_files.is_some() {
            Some(self.install.install_state_dir())
        } else {
            None
        }
    }
}

pub struct OperationCoordinator {
    pub shared_state: SharedStateRoot,
    pub path_guard: PathGuard,
    pub audit_store: AuditStore,
    pub flavor_id: String,
    pub codex_config_path: Option<PathBuf>,
    pub operation_tracker: OperationStateTracker,
    pub signature_verifiers: SignatureVerifierRegistry,
    bundle_signer: std::sync::Arc<dyn electron_state::PreCommitBundleSigner>,
    pub(super) scan_digests: electron_state::ScanDigestCache,
}

impl OperationCoordinator {
    pub fn new(
        shared_state: SharedStateRoot,
        path_guard: PathGuard,
        audit_store: AuditStore,
        flavor_id: impl Into<String>,
    ) -> Self {
        Self {
            shared_state,
            path_guard,
            audit_store,
            flavor_id: flavor_id.into(),
            codex_config_path: None,
            operation_tracker: OperationStateTracker::new(),
            signature_verifiers: SignatureVerifierRegistry::conservative(),
            bundle_signer: std::sync::Arc::new(electron_state::PlatformBundleSigner),
            scan_digests: Default::default(),
        }
    }
    pub fn with_codex_config_path(mut self, path: PathBuf) -> Self {
        self.codex_config_path = Some(path);
        self
    }
    pub fn with_signature_verifiers(mut self, registry: SignatureVerifierRegistry) -> Self {
        self.signature_verifiers = registry;
        self
    }
    pub fn with_bundle_signer(
        mut self,
        signer: std::sync::Arc<dyn electron_state::PreCommitBundleSigner>,
    ) -> Self {
        self.bundle_signer = signer;
        self
    }
    pub fn signature_verifier_for(&self, app: &str) -> Box<dyn SignatureVerifier> {
        self.signature_verifiers.verifier_for(app)
    }
    pub fn operation_snapshot(&self) -> ActiveOperationSnapshot {
        self.operation_tracker.snapshot()
    }
    pub fn evaluate_quit_policy(&self, force_quit: bool, confirm_close: bool) -> QuitPolicy {
        self.operation_tracker
            .evaluate_quit_policy(force_quit, confirm_close)
    }
    /// Build a read-only portable launch plan for an authorized Codex installation directory
    /// (enforcing `PathGuard`, skipping wrapper PE launchers, checking `codexWindowsAppContainedCore`,
    /// injecting child-only `CODEX_CLI_PATH`, disabling Sparkle, and setting CWD to user home).
    pub fn plan_codex_portable_launch(
        &self,
        install_root: &Path,
    ) -> Result<adapter_codex::CodexPortableLaunchSpec, WorkbenchError> {
        let detected = self.path_guard.install_root(install_root)?;
        if detected.app != "codex" {
            return Err(WorkbenchError::precondition(
                "便携启动规划仅适用于已扫描授权的 Codex 安装目录。",
            ));
        }
        if detected.read_only {
            return Err(WorkbenchError::precondition(
                "只读商店目录请先创建便携副本后再使用便携启动。",
            ));
        }
        let spec = adapter_codex::plan_codex_portable_launch_with_process_env(&detected.path)?;
        // Verify resolved executable & bundled CLI strictly reside inside the authorized install_root
        // AND match any exe_path bound during scan/registration (preventing post-scan binary swap/drift).
        let canonical_root = self.path_guard.validate_allowed(&detected.path)?;
        let canonical_exe = self.path_guard.validate_allowed(&spec.exe_path)?;
        if !canonical_exe.starts_with(&canonical_root) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "解析出的 Codex 主程序越出已授权的安装目录，已拒绝启动。",
            ));
        }
        if let Some(ref cli) = spec.bundled_cli_path {
            let canonical_cli = self.path_guard.validate_allowed(cli)?;
            if !canonical_cli.starts_with(&canonical_root) {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "随包 CLI 路径越出已授权的安装目录，已拒绝启动。",
                ));
            }
        }
        let verify_bound_exe = |recorded_exe: &Path| -> Result<(), WorkbenchError> {
            match recorded_exe.canonicalize() {
                Ok(canonical_recorded) => {
                    if canonical_recorded != canonical_exe {
                        return Err(WorkbenchError::new(ErrorCode::UnsafePath, format!(
                            "便携目录主程序已发生变化（登记：{}，当前：{}），已拒绝回退至其他可执行文件，请核查安装目录或重新克隆后再启动。",
                            canonical_recorded.display(),
                            canonical_exe.display()
                        )));
                    }
                    Ok(())
                }
                Err(err) => Err(WorkbenchError::new(ErrorCode::UnsafePath, format!(
                    "已登记的 Codex 主程序 {} 缺失或无法访问（{err}），已拒绝回退至其他可执行文件，请核查安装目录或重新克隆后再启动。",
                    recorded_exe.display()
                ))),
            }
        };
        if let Some(recorded) = self
            .path_guard
            .installation_by_root("codex", &detected.path)
        {
            if let Some(ref recorded_exe) = recorded.exe_path {
                verify_bound_exe(recorded_exe)?;
            }
        }
        // Also cross-check on-disk `registered-installations.json` directly so even after a
        // fresh `scan_all_apps` or alternate root discovery, a missing bound GUI NEVER silently
        // falls back to an auxiliary stub such as `Codex.exe`!
        let registered = self.load_registered_portable_installations_checked()?;
        let norm_key = |p: &Path| -> String {
            let s = p
                .canonicalize()
                .unwrap_or_else(|_| p.to_path_buf())
                .to_string_lossy()
                .replace('\\', "/");
            #[cfg(windows)]
            {
                s.to_ascii_lowercase()
            }
            #[cfg(not(windows))]
            {
                s
            }
        };
        let target_key = norm_key(&canonical_root);
        for entry in registered {
            if entry.app != "codex" {
                continue;
            }
            if norm_key(Path::new(&entry.install_root)) == target_key {
                if let Some(ref recorded_exe) = entry.exe_path {
                    if !recorded_exe.trim().is_empty() {
                        verify_bound_exe(Path::new(recorded_exe))?;
                    }
                }
            }
        }
        Ok(spec)
    }
    /// Safely spawn a scanned portable Codex copy with child-only `CODEX_CLI_PATH`,
    /// `CODEX_SPARKLE_ENABLED=false`, removed `CODEX_WINDOWS_REGISTERED_CORE`, and user-home CWD.
    pub fn launch_codex_portable(
        &self,
        install_root: &Path,
    ) -> Result<adapter_codex::CodexPortableLaunchSpec, WorkbenchError> {
        self.spawn_codex_portable(install_root, |cmd| {
            cmd.spawn()
                .map(|_| ())
                .map_err(|e| WorkbenchError::from(e).context("启动便携版 Codex 失败"))
        })
    }
    /// Same as `launch_codex_portable`, accepting an injectable spawner for deterministic tests
    /// without launching real external GUI processes.
    pub fn launch_codex_portable_with_spawner<F>(
        &self,
        install_root: &Path,
        spawner: F,
    ) -> Result<adapter_codex::CodexPortableLaunchSpec, WorkbenchError>
    where
        F: FnOnce(&mut std::process::Command) -> Result<(), String>,
    {
        self.spawn_codex_portable(install_root, |cmd| {
            spawner(cmd).map_err(WorkbenchError::unknown)
        })
    }

    fn spawn_codex_portable(
        &self,
        install_root: &Path,
        spawner: impl FnOnce(&mut std::process::Command) -> Result<(), WorkbenchError>,
    ) -> Result<adapter_codex::CodexPortableLaunchSpec, WorkbenchError> {
        let spec = self.plan_codex_portable_launch(install_root)?;
        let mut cmd = adapter_codex::build_codex_portable_command(&spec);
        spawner(&mut cmd)?;
        let (_, root_id) = tx_engine::canonical_install_root_id(&spec.install_root)?;
        let cli_note = if spec.uses_user_cli_override {
            "沿用用户显式 CODEX_CLI_PATH"
        } else if spec.bundled_cli_path.is_some() {
            "已按子进程隔离注入随包 CLI"
        } else {
            "传统免 CLI 形态启动"
        };
        let _ = self.audit_store.try_push(AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: "codex".into(),
            action: "launch-portable".into(),
            root_id: Some(root_id),
            tx_id: None,
            target_path: spec.exe_path.display().to_string(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: format!(
                "已安全启动便携版 Codex（{cli_note}；已禁用后台自更新；工作目录 {}）",
                spec.working_dir.display()
            ),
        });
        Ok(spec)
    }
    fn ensure_writable_installation(
        &self,
        target: &InstallTargetFiles,
    ) -> Result<(), WorkbenchError> {
        if self.path_guard.writable_app(&target.install_root)? != target.app {
            return Err(WorkbenchError::precondition(
                "应用与已扫描的安装目录不匹配。",
            ));
        }
        Ok(())
    }
    fn validate_target_paths(&self, target: &InstallTargetFiles) -> Result<(), WorkbenchError> {
        let root = self.path_guard.validate_allowed(&target.install_root)?;
        for path in std::iter::once(&target.primary_asar)
            .chain(target.secondary_asar.iter())
            .chain(target.exe_path.iter())
        {
            if !self.path_guard.validate_allowed(path)?.starts_with(&root) {
                return Err(WorkbenchError::precondition("目标文件不属于所选安装目录"));
            }
        }
        Ok(())
    }
    pub fn resolve_install_target_from_asar(
        &self,
        app: &str,
        asar_path: &Path,
    ) -> Result<InstallTargetFiles, WorkbenchError> {
        let target = self.path_guard.installation_by_asar(app, asar_path)?;
        self.validate_target_paths(&target)?;
        self.ensure_writable_installation(&target)?;
        Ok(target)
    }
}
