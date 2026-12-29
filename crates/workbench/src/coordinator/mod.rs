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
    plan_apply_locale_override, plan_codex_bundled_plugins, plan_codex_for_installation,
    plan_revert_locale_override, resolve_codex_payload_root,
    validate_codex_portable_source_with_trusted_blockmap,
    verify_codex_portable_destination_with_trusted_blockmap, BundledPluginBackupEntry,
    BundledPluginBackupRecord, CodexPortableCloneReport, ExpectedCodexPortableDigest,
    I18nGateResult, JsLiteralPatchStats, LocaleApplyPlan, LocaleFieldPatch, LocaleRevertPlan,
};
use asar_core::AsarPatchSpec;
use electron_state::{
    accept_unverified_version_as_local_baseline_with_bundle_sync, classify_install_baseline,
    create_versioned_backup_set_with_bundle_sync, discover_pending_journals_readonly,
    execute_versioned_restore_with_precommit, load_active_backup, load_journal_under_lock,
    recover_journal_under_lock, reread_and_finalize_under_lock,
    resolve_blocked_journal_manually_under_lock, tx_scoped_sibling_path, AuditFileRecord,
    AuditRecord, BackupSetManifest, BaselineClassification, BaselineProvenance, CrashPoint,
    InstallBaselineState, InstallTargetFiles, RecoveryOutcome, SharedStateRoot, SignatureVerifier,
    StagedFileWrite, TargetLockGuard, TxJournal, TxState, VersionedPatchResult,
};
use i18n_pack::{PackLocale, TargetApp};
use serde::{Deserialize, Serialize};
use tx_engine::sha256_hex;

// Re-translation must start from this build's authenticated English archive. The
// transaction still backs up and checks the *live* bytes, including existing edits.
pub(crate) struct TranslationInput {
    pub(crate) path: PathBuf,
    pub(crate) original_sha: String,
    pub(crate) live_sha: String,
}

impl TranslationInput {
    fn new(
        lock: &TargetLockGuard,
        app: &str,
        role: &str,
        live: &Path,
    ) -> Result<Self, WorkbenchError> {
        Self::from_backup(lock.backups_dir(), lock.root_id(), app, role, live)
    }

    pub(crate) fn from_backup(
        dir: PathBuf,
        root_id: &str,
        app: &str,
        role: &str,
        live: &Path,
    ) -> Result<Self, WorkbenchError> {
        let live_sha = tx_engine::file_sha256_hex(live)?;
        let active = load_active_backup(&dir)?.filter(|b| {
            !b.archived
                && b.root_id == root_id
                && b.app == app
                && b.last_patched_files.get(role) == Some(&live_sha)
        });
        if let Some(backup) = active {
            let entry = backup
                .files
                .iter()
                .find(|f| f.role == role)
                .ok_or_else(|| WorkbenchError::precondition("活动备份缺少待汉化的原始文件。"))?;
            let path = electron_state::baseline::backup_stored_file_path(
                &dir,
                &backup.backup_id,
                &entry.stored_filename,
            );
            if tx_engine::file_sha256_hex(&path)? != entry.original_sha256 {
                return Err(WorkbenchError::new(
                    ErrorCode::IntegrityMismatch,
                    "原始汉化备份摘要不一致。",
                ));
            }
            return Ok(Self {
                path,
                original_sha: entry.original_sha256.clone(),
                live_sha,
            });
        }
        Ok(Self {
            path: live.into(),
            original_sha: live_sha.clone(),
            live_sha,
        })
    }
}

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
mod claude_runtime;
pub(crate) use claude_portal::has_coexisting_claude_localization;
pub use claude_runtime::{ClaudeRuntimeRequest, ClaudeRuntimeStatus};
pub(crate) mod archive_guard;
mod claude_statusline;
mod code_cache;
mod composition;
use composition::ClientDriver;
mod codex;
mod codex_account_sidebar;
mod codex_native_mcp;
pub(crate) mod connections;
pub use connections::{portal_draft_endpoint, PortalDraft};

pub fn portal_verification_slot(flavor: &str, client: &str, check: &str) -> String {
    let scope = tx_engine::sha256_hex(
        format!("portal-verification-v1\0{flavor}\0{client}\0{check}").as_bytes(),
    );
    format!("portal-verification-{scope}")
}

pub mod downgrade;
mod installations;
mod lifecycle;
mod mutation;
pub(crate) mod portable;
mod recovery;
pub mod replacement;

#[cfg(test)]
mod tests;

pub use antigravity::{
    AntigravityLocalizeOptions, AntigravityLocalizeResult, AntigravityRestoreResult,
};
pub use antigravity_plugin::AntigravityAppPluginInstallResult;
pub use antigravity_portal::{
    AntigravityPortalApplyResult, AntigravityPortalExtras, AntigravityPortalRemoveResult,
    AntigravityPortalRouteState, AntigravityPortalWebAction,
};
pub use claude::{ClaudeLocalizeOptions, ClaudeLocalizeResult};
pub use claude_portable::{default_claude_portable_dir, ClaudePortableCloneReport};
pub use claude_portal::{
    ClaudePortalApplyResult, ClaudePortalExtras, ClaudePortalRemoveResult, ClaudePortalWebAction,
};
pub use claude_statusline::{ClaudeStatusLineApplyResult, ClaudeStatusLineRemoveResult};
pub use codex::{
    CodexLocaleRevertStatus, CodexLocaleUpdateStatus, CodexLocalizeOptions, CodexLocalizeResult,
    CodexRestoreResult,
};
pub use codex_account_sidebar::{CodexAccountSidebarAction, CodexAccountSidebarPreview};
pub use codex_native_mcp::CodexNativeMcpInstallReport;
pub use installations::AcceptUnverifiedVersionReport;
pub use lifecycle::{
    default_managed_app_dir, CodexArchiveInstallOptions, CodexArchiveInstallResult,
    RelocalizeHandoffStatus,
};
pub use portable::{PortableCopyFault, RegisteredPortableEntry};

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LaunchDesktopAppReport {
    pub app: String,
    pub install_root: String,
    pub launched_path: String,
}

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

mod active_installation;

pub struct OperationCoordinator {
    #[cfg(windows)]
    codex_launch: std::sync::Mutex<()>,
    selection_locks: [std::sync::RwLock<()>; 4],
    #[cfg(test)]
    pub(crate) test_compatibility_source: Option<crate::compatibility_feed::Source>,
    pub(crate) compatibility_history_error: std::sync::atomic::AtomicBool,
    pub shared_state: SharedStateRoot,
    pub path_guard: PathGuard,
    pub audit_store: AuditStore,
    pub flavor_id: String,
    pub codex_config_path: Option<PathBuf>,
    pub operation_tracker: OperationStateTracker,
    pub(crate) replacement_tickets: replacement::Tickets,
    pub(crate) manager_updates: crate::manager_update::UpdateTickets,
    code_cache: code_cache::CodeCache,
    antigravity_route_mirror: bool,
    #[cfg(any(windows, test))]
    unpackaged_claude_host: bool,
    antigravity_config: Option<PathBuf>,
    gateway_store: ::connections::vault::GatewayStore,
    antigravity_portal_warning: std::sync::OnceLock<Box<dyn Fn(&'static str) + Send + Sync>>,
    pub signature_verifiers: SignatureVerifierRegistry,
    bundle_signer: std::sync::Arc<dyn electron_state::PreCommitBundleSigner>,
    pub(crate) catalog_evidence: crate::installer_trust::CatalogEvidence,
    pub(super) scan_digests: electron_state::ScanDigestCache,
    pub(crate) last_scan_summary: std::sync::Mutex<Option<AuditRecord>>,
    pub(crate) host_integration: std::sync::Arc<dyn crate::host_integration::HostIntegration>,
}

impl OperationCoordinator {
    pub fn new(
        shared_state: SharedStateRoot,
        path_guard: PathGuard,
        audit_store: AuditStore,
        flavor_id: impl Into<String>,
    ) -> Self {
        Self {
            #[cfg(test)]
            test_compatibility_source: None,
            compatibility_history_error: Default::default(),
            selection_locks: Default::default(),
            #[cfg(windows)]
            codex_launch: Default::default(),
            shared_state,
            path_guard,
            audit_store,
            flavor_id: flavor_id.into(),
            codex_config_path: None,
            operation_tracker: OperationStateTracker::new(),
            replacement_tickets: Default::default(),
            manager_updates: Default::default(),
            code_cache: Default::default(),
            antigravity_route_mirror: false,
            #[cfg(any(windows, test))]
            unpackaged_claude_host: false,
            antigravity_config: None,
            gateway_store: Default::default(),
            antigravity_portal_warning: Default::default(),
            signature_verifiers: SignatureVerifierRegistry::conservative(),
            bundle_signer: std::sync::Arc::new(electron_state::PlatformBundleSigner),
            scan_digests: Default::default(),
            last_scan_summary: Default::default(),
            catalog_evidence: Default::default(),
            host_integration: std::sync::Arc::new(crate::host_integration::NoopHostIntegration),
        }
    }
    pub fn with_host_integration(
        mut self,
        host_integration: std::sync::Arc<dyn crate::host_integration::HostIntegration>,
    ) -> Self {
        self.host_integration = host_integration;
        self
    }
    pub fn with_codex_config_path(mut self, path: PathBuf) -> Self {
        self.codex_config_path = Some(path);
        self
    }
    /// Bind both parts of an isolated Windows host together. No IPC command
    /// can choose a profile path or replace the credential backend.
    #[cfg(windows)]
    pub fn with_antigravity_host(
        mut self,
        home: PathBuf,
        backend: Box<dyn crate::CredentialVault>,
    ) -> Self {
        self.antigravity_config = Some(home);
        self.gateway_store = ::connections::vault::GatewayStore::with_backend(backend);
        self
    }
    /// Only the Windows in-process portal consumes the dedicated gateway mirror.
    /// The desktop shell supplies this capability from its embedded flavor.
    pub fn with_antigravity_route_mirror(mut self, enabled: bool) -> Self {
        self.antigravity_route_mirror = cfg!(windows)
            && enabled
            && !self
                .flavor_id
                .eq_ignore_ascii_case(crate::default_flavor_id());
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

    #[cfg(windows)]
    fn prepare_codex_launch(
        &self,
        root: &Path,
    ) -> Result<std::sync::MutexGuard<'_, ()>, WorkbenchError> {
        let guard = self.codex_launch.try_lock().map_err(|_| {
            WorkbenchError::new(crate::ErrorCode::OperationBusy, "Codex 正在启动，请稍候。")
        })?;
        if let Some(home) = self.codex_config_path.as_deref().and_then(Path::parent) {
            crate::process_guard::wait_for_codex_release(home, Some(root))?;
        }
        Ok(guard)
    }

    fn spawn_codex_portable(
        &self,
        install_root: &Path,
        spawner: impl FnOnce(&mut std::process::Command) -> Result<(), WorkbenchError>,
    ) -> Result<adapter_codex::CodexPortableLaunchSpec, WorkbenchError> {
        // Resolve the launch plan after the wait so its path checks stay fresh.
        #[cfg(windows)]
        let _launch =
            self.prepare_codex_launch(&self.path_guard.install_root(install_root)?.path)?;
        let spec = self.plan_codex_portable_launch(install_root)?;
        let _ = self.sync_client_host_bindings_for_target(
            "codex",
            &spec.install_root,
            Some(&spec.exe_path),
            "portable",
        );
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
    /// Safely launch a detected desktop client (`claude`, `codex`, or `antigravity`) inside an
    /// authorized `PathGuard` installation root (delegating portable Windows Codex copies to
    /// `launch_codex_portable` so child-only CLI and no-auto-update isolation are preserved).
    pub fn launch_desktop_app(
        &self,
        app: &str,
        install_root: &Path,
    ) -> Result<LaunchDesktopAppReport, WorkbenchError> {
        self.launch_desktop_app_with_spawner(app, install_root, |cmd| {
            cmd.spawn()
                .map(|_| ())
                .map_err(|e| format!("启动客户端失败：{e}"))
        })
    }

    /// Same as `launch_desktop_app`, accepting an injectable spawner for deterministic tests
    /// without spawning external GUI processes.
    pub fn launch_desktop_app_with_spawner<F>(
        &self,
        app: &str,
        install_root: &Path,
        spawner: F,
    ) -> Result<LaunchDesktopAppReport, WorkbenchError>
    where
        F: FnOnce(&mut std::process::Command) -> Result<(), String>,
    {
        let adapter = ClientAdapter::for_install(app)?;
        let detected = self.path_guard.install_root(install_root)?;
        if detected.app != app {
            return Err(WorkbenchError::precondition(
                "应用与已扫描的安装目录不匹配。",
            ));
        }

        if cfg!(windows) && adapter.kind == TargetApp::Codex && !detected.read_only {
            let spec = self.launch_codex_portable_with_spawner(&detected.path, spawner)?;
            return Ok(LaunchDesktopAppReport {
                app: app.to_string(),
                install_root: spec.install_root.display().to_string(),
                launched_path: spec.exe_path.display().to_string(),
            });
        }

        #[cfg(windows)]
        let _launch = (adapter.kind == TargetApp::Codex)
            .then(|| self.prepare_codex_launch(&detected.path))
            .transpose()?;
        let canonical_root = self.path_guard.validate_allowed(&detected.path)?;
        let working_dir = user_home_dir_for_launch(&canonical_root);

        #[cfg(windows)]
        if matches!(adapter.kind, TargetApp::Codex | TargetApp::Claude) && detected.read_only {
            if let Some(aumid) = resolve_windows_store_aumid(&canonical_root) {
                let mut cmd = std::process::Command::new("explorer.exe");
                cmd.arg(format!("shell:AppsFolder\\{aumid}"))
                    .current_dir(&working_dir);
                spawner(&mut cmd).map_err(WorkbenchError::unknown)?;
                let (_, root_id) = tx_engine::canonical_install_root_id(&canonical_root)?;
                let _ = self.audit_store.try_push(AuditRecord {
                    timestamp: chrono::Utc::now().to_rfc3339(),
                    app: app.to_string(),
                    action: "launch-app".into(),
                    root_id: Some(root_id),
                    tx_id: None,
                    target_path: format!("shell:AppsFolder\\{aumid}"),
                    before_sha256: None,
                    after_sha256: None,
                    backup_path: None,
                    files: vec![],
                    note: format!("已向 Windows 发送启动请求 {app}（{aumid}）"),
                });
                return Ok(LaunchDesktopAppReport {
                    app: app.to_string(),
                    install_root: canonical_root.display().to_string(),
                    launched_path: format!("shell:AppsFolder\\{aumid}"),
                });
            }
        }

        #[cfg(target_os = "macos")]
        let (mut cmd, launched_path) = {
            if fs_guard::is_symlink_or_reparse(&canonical_root)? || !canonical_root.is_dir() {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "目标应用包目录不可信或不存在，已拒绝启动。",
                ));
            }
            let mut c = std::process::Command::new("/usr/bin/open");
            c.arg("-a").arg(&canonical_root).current_dir(&working_dir);
            (c, canonical_root.clone())
        };

        #[cfg(not(target_os = "macos"))]
        let (mut cmd, launched_path) = {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Some(recorded) = self.path_guard.installation_by_root(app, &detected.path) {
                if let Some(exe) = recorded.exe_path {
                    candidates.push(exe);
                }
            }
            #[cfg(windows)]
            let rel_candidates: &[&str] = match adapter.kind {
                TargetApp::Antigravity => &["Antigravity.exe"],
                TargetApp::Claude => &["Claude.exe", "app/Claude.exe"],
                TargetApp::Codex => &["Codex.exe", "app/Codex.exe"],
            };
            #[cfg(not(windows))]
            let rel_candidates: &[&str] = match adapter.kind {
                TargetApp::Antigravity => &["antigravity", "Antigravity"],
                TargetApp::Claude => &["claude-desktop", "claude", "Claude"],
                TargetApp::Codex => &["codex", "Codex"],
            };
            for rel in rel_candidates {
                candidates.push(canonical_root.join(rel));
            }

            let mut resolved_exe: Option<PathBuf> = None;
            for cand in candidates {
                if !cand.is_file() || fs_guard::is_symlink_or_reparse(&cand).unwrap_or(true) {
                    continue;
                }
                if let Ok(canon) = self.path_guard.validate_allowed(&cand) {
                    if canon.starts_with(&canonical_root) {
                        resolved_exe = Some(canon);
                        break;
                    }
                }
            }
            let exe = resolved_exe.ok_or_else(|| {
                WorkbenchError::precondition(format!(
                    "未在安装目录 {} 中找到可启动的 {app} 主程序，请刷新扫描后重试。",
                    canonical_root.display()
                ))
            })?;
            let mut c = std::process::Command::new(&exe);
            c.current_dir(&working_dir);
            (c, exe)
        };

        #[cfg(not(target_os = "macos"))]
        if !detected.read_only {
            let active_kind = match adapter.kind {
                TargetApp::Claude => {
                    if self
                        .load_registered_portable_installations_checked()
                        .unwrap_or_default()
                        .iter()
                        .any(|e| {
                            e.app.eq_ignore_ascii_case("claude")
                                && crate::claude_protocol::path_is_inside_root(
                                    &e.install_root,
                                    &canonical_root,
                                )
                        })
                    {
                        "portable"
                    } else {
                        "official-installer"
                    }
                }
                TargetApp::Antigravity => "windows-user",
                TargetApp::Codex => "portable",
            };
            let _ = self.sync_client_host_bindings_for_target(
                app,
                &canonical_root,
                Some(&launched_path),
                active_kind,
            );
        }

        spawner(&mut cmd).map_err(WorkbenchError::unknown)?;
        let (_, root_id) = tx_engine::canonical_install_root_id(&canonical_root)?;
        let _ = self.audit_store.try_push(AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: app.to_string(),
            action: "launch-app".into(),
            root_id: Some(root_id),
            tx_id: None,
            target_path: launched_path.display().to_string(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: format!(
                "已从汉化工作台打开 {app}（工作目录 {}）",
                working_dir.display()
            ),
        });
        Ok(LaunchDesktopAppReport {
            app: app.to_string(),
            install_root: canonical_root.display().to_string(),
            launched_path: launched_path.display().to_string(),
        })
    }

    /// Best-effort unified protocol + shortcut synchronizer for all 3 clients (`claude`, `codex`,
    /// `antigravity`). Always routes through `self.host_integration` (no-op in tests, native OS
    /// Registry/COM in production builds).
    pub(crate) fn sync_client_host_bindings_for_target(
        &self,
        app: &str,
        install_root: &Path,
        exe_path: Option<&Path>,
        install_kind: &str,
    ) -> Result<Option<PathBuf>, WorkbenchError> {
        match app {
            "codex" => {
                if install_kind == "portable" {
                    let (launch_exe, icon_exe) = if let Some(bytes) =
                        self.host_integration.embedded_codex_launcher_bytes()
                    {
                        crate::shortcut_manager::ensure_codex_portable_launcher(
                            install_root,
                            bytes,
                        )?
                    } else if let Some(exe) = exe_path {
                        (exe.to_path_buf(), exe.to_path_buf())
                    } else {
                        return Ok(None);
                    };
                    let display_name =
                        crate::claude_protocol::client_progid_display_name("codex", "portable")
                            .to_string();
                    let _ = self.host_integration.sync_protocol(
                        &self.shared_state,
                        &crate::host_integration::ProtocolSyncRequest {
                            app: "codex".into(),
                            install_root: install_root.to_path_buf(),
                            target_exe: launch_exe.clone(),
                            icon_exe: icon_exe.clone(),
                            display_name: display_name.clone(),
                        },
                    );
                    let _ = self.host_integration.sync_shortcuts(
                        &self.shared_state,
                        &crate::shortcut_manager::ShortcutSyncSpec {
                            app: "codex".into(),
                            install_root: install_root.to_path_buf(),
                            launch_exe: launch_exe.clone(),
                            icon_exe,
                            description: display_name,
                            is_portable_copy: true,
                        },
                    );
                    Ok(Some(launch_exe))
                } else {
                    let _ = self.host_integration.clear_or_restore_protocol(
                        &self.shared_state,
                        "codex",
                        None,
                        None,
                    );
                    let _ =
                        self.host_integration
                            .restore_shortcuts(&self.shared_state, "codex", None);
                    Ok(None)
                }
            }
            "claude" => {
                if install_kind == "msix-store" {
                    let _ = self.host_integration.clear_or_restore_protocol(
                        &self.shared_state,
                        "claude",
                        None,
                        None,
                    );
                    let _ =
                        self.host_integration
                            .restore_shortcuts(&self.shared_state, "claude", None);
                    return Ok(None);
                }
                let Some(exe) = exe_path else {
                    return Ok(None);
                };
                let display_name =
                    crate::claude_protocol::client_progid_display_name("claude", install_kind)
                        .to_string();
                let _ = self.host_integration.sync_protocol(
                    &self.shared_state,
                    &crate::host_integration::ProtocolSyncRequest {
                        app: "claude".into(),
                        install_root: install_root.to_path_buf(),
                        target_exe: exe.to_path_buf(),
                        icon_exe: exe.to_path_buf(),
                        display_name: display_name.clone(),
                    },
                );
                if install_kind == "portable" {
                    let _ = self.host_integration.sync_shortcuts(
                        &self.shared_state,
                        &crate::shortcut_manager::ShortcutSyncSpec {
                            app: "claude".into(),
                            install_root: install_root.to_path_buf(),
                            launch_exe: exe.to_path_buf(),
                            icon_exe: exe.to_path_buf(),
                            description: display_name,
                            is_portable_copy: true,
                        },
                    );
                } else {
                    // Switching back to Official Claude restores any backed-up official shortcuts
                    // and removes the CCA-created portable Start Menu shortcut cleanly.
                    let _ =
                        self.host_integration
                            .restore_shortcuts(&self.shared_state, "claude", None);
                }
                Ok(Some(exe.to_path_buf()))
            }
            "antigravity" => {
                let Some(exe) = exe_path else {
                    return Ok(None);
                };
                let status = self
                    .host_integration
                    .probe_protocol("antigravity", Some(&exe.display().to_string()));
                if status.as_ref().is_some_and(|s| !s.matches_active_exe) {
                    let _ = self.host_integration.sync_protocol(
                        &self.shared_state,
                        &crate::host_integration::ProtocolSyncRequest {
                            app: "antigravity".into(),
                            install_root: install_root.to_path_buf(),
                            target_exe: exe.to_path_buf(),
                            icon_exe: exe.to_path_buf(),
                            display_name: crate::claude_protocol::client_progid_display_name(
                                "antigravity",
                                install_kind,
                            )
                            .to_string(),
                        },
                    );
                }
                Ok(Some(exe.to_path_buf()))
            }
            _ => Ok(None),
        }
    }

    /// Unified protocol & track sync command across Claude, Codex, and Antigravity.
    /// Switches the active installation when requested, synchronizes shortcuts
    /// and HKCU protocol entries automatically, and optionally opens Windows Default Apps when a
    /// competing Microsoft Store MSIX package requires one-time OS user confirmation.
    pub fn sync_client_protocol_handler(
        &self,
        app: &str,
        target_track: Option<&str>,
        open_system_settings: bool,
    ) -> Result<crate::ClaudeProtocolApplyResult, WorkbenchError> {
        let normalized_app = app.trim().to_ascii_lowercase();
        let spec =
            crate::claude_protocol::protocol_spec_for_app(&normalized_app).ok_or_else(|| {
                WorkbenchError::precondition(format!("不支持协议回调同步的客户端：{app}"))
            })?;
        let _selection = self.lock_selection_change(&normalized_app)?;
        let requested = target_track
            .map(|track| crate::claude_protocol::client_track(&normalized_app, track))
            .transpose()?;
        let saved = crate::claude_protocol::read_client_track(&self.shared_state, &normalized_app);
        if cfg!(target_os = "macos")
            || (cfg!(target_os = "linux") && normalized_app == "antigravity")
        {
            let track = requested
                .filter(|id| {
                    id.starts_with(if cfg!(target_os = "macos") {
                        "macos-"
                    } else {
                        "linux-"
                    })
                })
                .ok_or_else(|| WorkbenchError::precondition("请选择本机应用程序目录。"))?;
            let verified =
                if cfg!(target_os = "macos") {
                    let (_, selected) =
                        crate::scan::macos::discover_selected(&normalized_app, Some(track))?;
                    Some(selected.ok_or_else(|| {
                        WorkbenchError::precondition("所选应用已移除，请重新扫描。")
                    })?)
                } else {
                    None
                };
            // Refresh the physical bindings under the same selection lease
            // as the preference write. Neither platform registers Windows
            // shortcuts, protocols or default applications here.
            let report = crate::scan::scan_for_track(self, &normalized_app, track)?;
            let options = match normalized_app.as_str() {
                "claude" => &report.claude_install_options,
                "codex" => &report.codex_install_options,
                _ => &report.antigravity_install_options,
            };
            let select = || {
                let option = options
                    .iter()
                    .find(|o| {
                        o.active
                            && o.track == track
                            && verified
                                .as_deref()
                                .is_none_or(|root| Path::new(&o.install_root) == root)
                    })
                    .ok_or_else(|| WorkbenchError::precondition("安装位置已变化，请重新扫描。"))?;
                self.require_active_root(&normalized_app, Path::new(&option.install_root))?;
                crate::claude_protocol::write_client_track(
                    &self.shared_state,
                    &normalized_app,
                    track,
                )?;
                Ok::<_, WorkbenchError>(option)
            };
            let option = select().inspect_err(|_| {
                let _ = crate::scan::scan_all_apps_discovery_only(self);
            })?;
            return Ok(crate::ClaudeProtocolApplyResult {
                claude_snapshot: None,
                active_track: track.into(),
                display_name: option.label.clone(),
                target_exe: None,
                win32_registered: false,
                requires_system_default_selection: false,
                opened_system_settings: false,
                status: crate::ClaudeProtocolStatus {
                    registered_command_exe: None,
                    msix_protocol_present: false,
                    matches_active_exe: false,
                    win32_progid_registered: false,
                    user_choice_progid: None,
                },
                guidance: format!("已选中{}，打开应用与后续操作将使用此副本。", option.label),
            });
        }
        let remember = || -> Result<(), WorkbenchError> {
            if let Some(track) = requested.filter(|v| saved.as_deref() != Some(*v)) {
                crate::claude_protocol::write_client_track(
                    &self.shared_state,
                    &normalized_app,
                    track,
                )?;
            }
            Ok(())
        };
        let mut claude_snapshot = None;
        let (active_track, install_kind, install_root_opt, exe_opt) = if normalized_app == "claude"
        {
            let snapshot = crate::scan::scan_claude_track(self, requested.or(saved.as_deref()))?;
            let install = &snapshot.claude;
            let active = snapshot
                .claude_install_options
                .iter()
                .find(|o| o.active)
                .map(|o| o.track.clone())
                .unwrap_or_else(|| {
                    if install.install_kind == "official-installer" {
                        "official".into()
                    } else {
                        "store".into()
                    }
                });
            if let Some(track) = requested {
                let legacy_store =
                    track == "store" && matches!(active.as_str(), "msix" | "portable");
                if !install.detected || (track != active && !legacy_store) {
                    return Err(WorkbenchError::precondition(
                        "该 Claude 版本已不可用，请刷新后重新选择。",
                    ));
                }
            }
            let binding = (
                active,
                install.install_kind.clone(),
                install.install_root.clone(),
                install.exe_path.clone(),
            );
            claude_snapshot = Some(snapshot);
            binding
        } else {
            let report = match requested {
                Some(track) => crate::scan::scan_for_track(self, &normalized_app, track)?,
                None => crate::scan::scan_all_apps_discovery_only(self)?,
            };
            let options = match normalized_app.as_str() {
                "codex" => &report.codex_install_options,
                "antigravity" => &report.antigravity_install_options,
                _ => unreachable!(),
            };
            let active = options.iter().find(|option| option.active).ok_or_else(|| {
                WorkbenchError::precondition("未检测到可用的客户端，请刷新后重试。")
            })?;
            if requested.is_some_and(|track| track != active.track)
                || (requested.is_some()
                    && active.install_kind != "msix-store"
                    && active
                        .exe_path
                        .as_deref()
                        .is_none_or(|p| !Path::new(p).is_file()))
            {
                return Err(WorkbenchError::precondition(
                    "所选版本已不可用或正在恢复，请刷新后重新选择。",
                ));
            }
            (
                active.track.clone(),
                active.install_kind.clone(),
                Some(active.install_root.clone()),
                active.exe_path.clone(),
            )
        };

        let display_name =
            crate::claude_protocol::client_progid_display_name(&normalized_app, &install_kind)
                .to_string();

        if install_kind == "msix-store" {
            remember()?;
            let _ = self.host_integration.clear_or_restore_protocol(
                &self.shared_state,
                &normalized_app,
                None,
                None,
            );
            let _ =
                self.host_integration
                    .restore_shortcuts(&self.shared_state, &normalized_app, None);

            let status_client = self
                .host_integration
                .probe_protocol(&normalized_app, exe_opt.as_deref())
                .unwrap_or(crate::ClientProtocolStatus {
                    scheme: spec.scheme.into(),
                    cca_progid: spec.progid.into(),
                    registered_command_exe: None,
                    msix_protocol_present: true,
                    matches_active_exe: false,
                    win32_progid_registered: false,
                    user_choice_progid: None,
                });
            let requires_system_default_selection =
                status_client.user_choice_progid.as_deref() == Some(spec.progid);
            let opened_system_settings =
                if open_system_settings && requires_system_default_selection {
                    self.host_integration.open_default_apps_settings().is_ok()
                } else {
                    false
                };
            let guidance: String = if requires_system_default_selection {
                if opened_system_settings {
                    format!(
                        "已打开系统默认应用设置：请搜索「{}」并将默认应用切回微软商店原版。",
                        spec.scheme
                    )
                } else {
                    format!(
                        "已切换至微软商店版；如需 {}:// 回到商店原版，请在系统默认应用中切回原版。",
                        spec.scheme
                    )
                }
            } else {
                "已切换至系统安装的原版。打开应用将使用原版，汉化需要独立的便携副本。".into()
            };
            let _ = self.audit_store.try_push(AuditRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                app: normalized_app,
                action: "client-track-sync".into(),
                root_id: None,
                tx_id: None,
                target_path: install_root_opt.unwrap_or_default(),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: guidance.clone(),
            });
            return Ok(crate::ClaudeProtocolApplyResult {
                claude_snapshot,
                active_track,
                display_name,
                target_exe: exe_opt,
                win32_registered: false,
                requires_system_default_selection,
                opened_system_settings,
                status: crate::ClaudeProtocolStatus::from(&status_client),
                guidance,
            });
        }

        let install_root_str = install_root_opt.ok_or_else(|| {
            WorkbenchError::precondition(format!("未检测到已安装的 {normalized_app} 客户端目录。"))
        })?;
        let install_root_path = PathBuf::from(&install_root_str);
        self.path_guard.validate_allowed(&install_root_path)?;

        let exe_path_buf = exe_opt.as_ref().map(PathBuf::from);
        if let Some(ref exe) = exe_path_buf {
            self.path_guard.validate_allowed(exe)?;
        }

        let bound_exe = self
            .sync_client_host_bindings_for_target(
                &normalized_app,
                &install_root_path,
                exe_path_buf.as_deref(),
                &install_kind,
            )?
            .or(exe_path_buf)
            .ok_or_else(|| {
                WorkbenchError::precondition(format!(
                    "未检测到可注册 {}:// 协议的 {} 可执行文件。",
                    spec.scheme, normalized_app
                ))
            })?;
        remember()?;
        let bound_exe_str = bound_exe.display().to_string();

        let status_client = self
            .host_integration
            .probe_protocol(&normalized_app, Some(&bound_exe_str))
            .unwrap_or(crate::ClientProtocolStatus {
                scheme: spec.scheme.into(),
                cca_progid: spec.progid.into(),
                registered_command_exe: Some(bound_exe_str.clone()),
                msix_protocol_present: false,
                matches_active_exe: true,
                win32_progid_registered: true,
                user_choice_progid: None,
            });
        let requires_system_default_selection = status_client.msix_protocol_present
            && status_client.user_choice_progid.as_deref() != Some(spec.progid);
        let opened_system_settings = if open_system_settings && requires_system_default_selection {
            self.host_integration.open_default_apps_settings().is_ok()
        } else {
            false
        };

        let guidance = if requires_system_default_selection {
            if opened_system_settings {
                format!(
                    "已打开系统默认应用：请搜索「{}」并选择「{}」确认一次，后续切换版本或升级都会自动跟随。",
                    spec.scheme, display_name
                )
            } else {
                format!(
                    "已切换至「{}」并同步快捷方式与协议注册；因系统装有微软商店版，首次请在默认应用中确认一次 {}://。",
                    display_name, spec.scheme
                )
            }
        } else {
            format!(
                "已同步「{}」的快捷方式与 {}:// 登录回调。",
                display_name, spec.scheme
            )
        };

        let _ = self.audit_store.try_push(AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: normalized_app,
            action: "client-protocol-sync".into(),
            root_id: None,
            tx_id: None,
            target_path: bound_exe_str.clone(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: guidance.clone(),
        });

        Ok(crate::ClaudeProtocolApplyResult {
            claude_snapshot,
            active_track,
            display_name,
            target_exe: Some(bound_exe_str),
            win32_registered: true,
            requires_system_default_selection,
            opened_system_settings,
            status: crate::ClaudeProtocolStatus::from(&status_client),
            guidance,
        })
    }

    /// Switch the preferred Claude Desktop installation and synchronize
    /// shortcuts & `claude://` OAuth callback routing without deleting any version or history.
    pub fn configure_claude_protocol_handler(
        &self,
        target_track: Option<&str>,
        open_system_settings: bool,
    ) -> Result<crate::ClaudeProtocolApplyResult, WorkbenchError> {
        self.sync_client_protocol_handler("claude", target_track, open_system_settings)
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

    /// Explicitly close running processes belonging to a supported desktop client after user
    /// confirmation, scoped to authorized installation root(s) in `PathGuard`, and record an
    /// audit entry when processes are terminated.
    pub fn close_app_processes(
        &self,
        app: &str,
        install_root: Option<&Path>,
        probe: &dyn ProcessProbe,
    ) -> Result<crate::process_guard::CloseAppProcessesReport, WorkbenchError> {
        ClientAdapter::for_install(app)?;
        let selected = match install_root {
            Some(root) => self.path_guard.install_root(root)?,
            None => {
                let mut candidates = self
                    .path_guard
                    .snapshot_roots()
                    .into_iter()
                    .filter(|entry| entry.app == app);
                let first = candidates.next().ok_or_else(|| {
                    WorkbenchError::precondition("请先扫描并选择要关闭的客户端副本。")
                })?;
                if candidates.any(|entry| entry.path != first.path) {
                    return Err(WorkbenchError::precondition(
                        "检测到多个副本，请选择要关闭的安装目录。",
                    ));
                }
                self.path_guard.install_root(&first.path)?
            }
        };
        if selected.app != app {
            return Err(WorkbenchError::precondition(
                "应用与已扫描的安装目录不匹配。",
            ));
        }
        let target_exes = self
            .path_guard
            .installation_by_root(app, &selected.path)
            .and_then(|target| target.exe_path)
            .into_iter()
            .collect::<Vec<_>>();
        let roots = [selected.path];

        let _phase_guard = self.operation_tracker.try_enter(
            format!("close-app-processes:{app}"),
            "",
            OperationPhase::Applying,
        )?;
        let report = probe.close_matching_processes(app, &roots, &target_exes)?;
        if !report.closed_processes.is_empty() {
            let primary_root = roots.first();
            let root_id = primary_root
                .and_then(|p| tx_engine::canonical_install_root_id(p).ok())
                .map(|(_, id)| id);
            let target_path = primary_root
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| app.to_string());
            let mode = if report.used_force {
                "优雅退出后强制清理残留进程"
            } else {
                "优雅退出"
            };
            let _ = self.audit_store.try_push(AuditRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                app: app.to_string(),
                action: "close-app-processes".into(),
                root_id,
                tx_id: None,
                target_path,
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: format!(
                    "用户确认后关闭运行中的应用进程（{}；方式：{}）",
                    report.closed_processes.join("、"),
                    mode
                ),
            });
        }
        Ok(report)
    }
}

fn user_home_dir_for_launch(fallback_root: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let path = PathBuf::from(profile);
        if path.is_dir() {
            return path;
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home);
        if path.is_dir() {
            return path;
        }
    }
    fallback_root
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| fallback_root.to_path_buf())
}

#[cfg(windows)]
fn resolve_windows_store_aumid(install_root: &Path) -> Option<String> {
    let manifest_path = install_root.join("AppxManifest.xml");
    if !manifest_path.is_file() || fs_guard::is_symlink_or_reparse(&manifest_path).unwrap_or(true) {
        return None;
    }
    let dir_name = install_root.file_name()?.to_str()?;
    let (prefix, publisher_id) = dir_name.rsplit_once("__")?;
    let pkg_name = prefix.split('_').next()?;
    let valid_token = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    if !valid_token(pkg_name) || !valid_token(publisher_id) {
        return None;
    }
    let xml = std::fs::read_to_string(&manifest_path).ok()?;
    let lower_xml = xml.to_ascii_lowercase();
    let app_id = lower_xml
        .match_indices("<application")
        .find_map(|(start, _)| {
            let next_byte = xml.as_bytes().get(start + "<application".len()).copied()?;
            if !next_byte.is_ascii_whitespace() {
                return None;
            }
            let end = xml[start..].find('>')? + start;
            let tag = &xml[start..=end];
            let lower_tag = &lower_xml[start..=end];
            let needle = "id=\"";
            let pos = lower_tag.find(needle)?;
            let rest = &tag[pos + needle.len()..];
            let close = rest.find('"')?;
            let id = rest[..close].trim();
            valid_token(id).then(|| id.to_string())
        })
        .unwrap_or_else(|| "App".to_string());
    Some(format!("{pkg_name}_{publisher_id}!{app_id}"))
}
