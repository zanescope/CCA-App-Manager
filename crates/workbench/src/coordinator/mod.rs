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
    plan_apply_locale_override, plan_codex_asar_file, plan_codex_bundled_plugins,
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
    execute_versioned_asar_patch_with_precommit, execute_versioned_restore_with_precommit,
    load_active_backup, load_journal_under_lock, recover_journal_under_lock,
    reread_and_finalize_under_lock, resolve_blocked_journal_manually_under_lock,
    tx_scoped_sibling_path, AuditFileRecord, AuditRecord, BackupSetManifest,
    BaselineClassification, BaselineProvenance, CrashPoint, InstallBaselineState,
    InstallTargetFiles, RecoveryOutcome, SharedStateRoot, SignatureVerifier, StagedFileWrite,
    TargetLockGuard, TxJournal, TxState, VersionedPatchResult,
};
use i18n_pack::{PackLocale, TargetApp};
use serde::{Deserialize, Serialize};
use tx_engine::sha256_hex;

// Re-translation must start from this build's authenticated English archive. The
// transaction still backs up and checks the *live* bytes, including existing edits.
struct TranslationInput {
    path: PathBuf,
    original_sha: String,
    live_sha: String,
}

impl TranslationInput {
    fn new(
        lock: &TargetLockGuard,
        app: &str,
        role: &str,
        live: &Path,
    ) -> Result<Self, WorkbenchError> {
        let live_sha = tx_engine::file_sha256_hex(live)?;
        let dir = lock.backups_dir();
        let active = load_active_backup(&dir)?.filter(|b| {
            !b.archived
                && b.root_id == lock.root_id()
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

    fn bind(&self, live: &Path, spec: &mut AsarPatchSpec) -> Result<(), WorkbenchError> {
        if self.path != live {
            if tx_engine::file_sha256_hex(&self.path)? != self.original_sha {
                return Err(WorkbenchError::new(
                    ErrorCode::IntegrityMismatch,
                    "规划期间原始备份已变化。",
                ));
            }
            let archive = asar_core::open_header(live)?;
            spec.source_header_sha256 = AsarPatchSpec::for_archive(&archive).source_header_sha256;
            let mut replacements = std::mem::take(&mut spec.replacements);
            for (name, data) in std::mem::take(&mut spec.insertions) {
                if archive.entry(&name).is_some() {
                    replacements.insert(name, data);
                } else {
                    spec.insertions.insert(name, data);
                }
            }
            for (name, data) in replacements {
                if archive.read_entry_bytes(&name)? != data.read_bytes()? {
                    spec.replacements.insert(name, data);
                }
            }
        }
        spec.source_archive_sha256 = Some(self.live_sha.clone());
        Ok(())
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

pub struct OperationCoordinator {
    pub shared_state: SharedStateRoot,
    pub path_guard: PathGuard,
    pub audit_store: AuditStore,
    pub flavor_id: String,
    pub codex_config_path: Option<PathBuf>,
    pub operation_tracker: OperationStateTracker,
    pub signature_verifiers: SignatureVerifierRegistry,
    bundle_signer: std::sync::Arc<dyn electron_state::PreCommitBundleSigner>,
    pub(crate) catalog_evidence: crate::installer_trust::CatalogEvidence,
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
            catalog_evidence: Default::default(),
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

        let canonical_root = self.path_guard.validate_allowed(&detected.path)?;
        let working_dir = user_home_dir_for_launch(&canonical_root);

        #[cfg(windows)]
        if adapter.kind == TargetApp::Codex && detected.read_only {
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
                    note: format!("已通过微软商店入口打开 {app}（{aumid}）"),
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
        let adapter = ClientAdapter::for_install(app)?;
        let mut roots: Vec<PathBuf> = Vec::new();
        let mut target_exes: Vec<PathBuf> = Vec::new();

        if let Some(root) = install_root {
            let detected = self.path_guard.install_root(root)?;
            if detected.app != app {
                return Err(WorkbenchError::precondition(
                    "应用与已扫描的安装目录不匹配。",
                ));
            }
            if let Some(target) = self.path_guard.installation_by_root(app, &detected.path) {
                if let Some(exe) = target.exe_path {
                    target_exes.push(exe);
                }
            }
            roots.push(detected.path.clone());
            // When cloning a read-only Store copy into the default portable destination,
            // `prepare_codex_portable_copy` also guards the portable destination root.
            if adapter.kind == TargetApp::Codex && detected.read_only {
                if let Some(default_portable) = adapter_codex::default_codex_portable_dir() {
                    if let Ok(validated) = self.path_guard.validate_allowed(&default_portable) {
                        if !roots.contains(&validated) {
                            roots.push(validated);
                        }
                    }
                }
            }
        } else {
            for detected in self.path_guard.snapshot_roots() {
                if detected.app == app {
                    if let Some(target) = self.path_guard.installation_by_root(app, &detected.path)
                    {
                        if let Some(exe) = target.exe_path {
                            if !target_exes.contains(&exe) {
                                target_exes.push(exe);
                            }
                        }
                    }
                    if !roots.contains(&detected.path) {
                        roots.push(detected.path);
                    }
                }
            }
        }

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
    let app_id = xml
        .find("<Application ")
        .and_then(|start| {
            let end = xml[start..].find('>')? + start;
            let tag = &xml[start..=end];
            let needle = "Id=\"";
            let pos = tag.find(needle)?;
            let rest = &tag[pos + needle.len()..];
            let close = rest.find('"')?;
            let id = rest[..close].trim();
            valid_token(id).then(|| id.to_string())
        })
        .unwrap_or_else(|| "App".to_string());
    Some(format!("{pkg_name}_{publisher_id}!{app_id}"))
}
