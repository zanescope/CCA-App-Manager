//! Tauri-independent workbench use cases, safety guards, installation scanning,
//! and durable audit storage.
//!
//! Serves as the single application-layer boundary for `src-tauri` (and any future CLI/headless host).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

mod analysis_cache;
#[path = "../../../compatibility/identity.rs"]
mod identity;
pub use analysis_cache::configure_analysis_cache;
pub use identity::default_flavor_id;

/// Keep opt-ins and Windows protocol associations stable across channel renames.
pub fn flavor_state_id(flavor: &str) -> String {
    if flavor == default_flavor_id() {
        identity::default_channel().state_id.to_owned()
    } else {
        tx_engine::sha256_hex(flavor.as_bytes())
    }
}

pub mod audit_store;
pub mod claude_protocol;
mod client_adapter;
pub mod compatibility;
pub mod compatibility_feed;
pub use compatibility::{ClientCompatibility, CompatibilityReport, ConfigPluginAction};
pub mod config_health;
pub mod coordinator;
pub mod deep_clean;
pub mod diagnostics;
mod download;
pub mod error;
pub mod host_integration;
mod installer_trust;
pub mod manager_update;
pub mod operation_guard;
pub mod pack_updates;
pub mod path_guard;
mod privacy_mode;
mod probe_cooldown;
pub mod process_guard;
pub mod queries;
pub mod redaction;
pub mod scan;
pub mod shortcut_manager;
pub mod signature_registry;
#[cfg(any(windows, test))]
mod store_family;
pub mod store_upgrade;
pub mod verification;

pub use adapter_antigravity::portal_patch::AntigravityPortalConfig;
pub use adapter_antigravity::{
    AntigravityGatewayRoute, AntigravityGatewayWireProtocol, BrandTitleMode,
};
pub use adapter_claude::ClaudePortalConfig;
pub use adapter_claude::{format_claude_statusline, ClaudeStatusLineInput, CCA_STATUSLINE_MARKER};
pub use adapter_codex::account_portal::{
    AccountSidebarAssets, AccountSidebarBalanceCurrency, AccountSidebarBalanceFormat,
    AccountSidebarNewApiBalanceScope, AccountSidebarPolicy, CODEX_ACCOUNT_PORTAL_MAIN_CJS,
};
pub use adapter_codex::{
    default_codex_config_path, default_codex_portable_dir, read_current_locale_override,
    read_local_codex_route_summary, CodexPortableCloneReport, CodexPortableLaunchSpec,
    I18nGateStatus, LocalCodexRouteSummary,
};
pub use fs_guard::is_symlink_or_reparse;

/// Resolve `~/.claude/settings.json` (or `$CLAUDE_CONFIG_DIR/settings.json`) read-only.
pub fn claude_code_settings_path_readonly() -> Option<std::path::PathBuf> {
    coordinator::connections::claude_code_home().map(|dir| dir.join("settings.json"))
}
pub use claude_protocol::{
    ClaudeInstallOption, ClaudeProtocolApplyResult, ClaudeProtocolStatus, ClientProtocolStatus,
    ANTIGRAVITY_WIN32_PROGID, CLAUDE_WIN32_PROGID, CODEX_WIN32_PROGID,
};
pub use config_health::{
    inspect_config_health, ConfigHealthIssue, ConfigHealthReport, ConfigHealthStatus,
    PendingTransactionSummary,
};
pub use connections::{
    vault::{CredentialVault, SystemVault},
    Client as ConnectionClient, ConnectionError, ConnectionStatus, EndpointPolicy, OfficialProfile,
    PortalKeyTarget, PortalProbeContext, PortalProbeCredential, ProfileChoice, ProfileEntry,
    ProviderProfile, SavedConnectionProfile, SecretBytes, Selection as ConnectionSelection,
    Slot as ConnectionSlot, SwitchPreview,
};
pub use coordinator::{
    default_claude_portable_dir, AcceptUnverifiedVersionReport, AntigravityAppPluginInstallResult,
    AntigravityPortalApplyResult, AntigravityPortalExtras, AntigravityPortalRemoveResult,
    AntigravityPortalRouteState, AntigravityPortalWebAction, ClaudePortableCloneReport,
    ClaudePortalApplyResult, ClaudePortalExtras, ClaudePortalRemoveResult, ClaudePortalWebAction,
    ClaudeRuntimeRequest, ClaudeRuntimeStatus, ClaudeStatusLineApplyResult,
    ClaudeStatusLineRemoveResult, CodexAccountSidebarAction, CodexAccountSidebarPreview,
    CodexNativeMcpInstallReport, LaunchDesktopAppReport,
};
pub use deep_clean::{
    DeepCleanCategory, DeepCleanExecutionReport, DeepCleanFailure, DeepCleanItemKind,
    DeepCleanMode, DeepCleanPlan, DeepCleanPlanItem, DeepCleanProtectedSummary, DeepCleanSelection,
};
pub use diagnostics::{
    collect_diagnostics, export_diagnostics_json, scrub_diagnostics_text, DiagnosticReport,
};
pub use download::{
    allowed_installer_extension_for_platform, validate_app_id_for_launch,
    validate_verified_download_file, validate_verified_installer_for_execution,
    CachedCatalogArtifact, CatalogArtifactSummary, CatalogDownloadResult, CatalogInstallActions,
    CatalogSourceInfo, FetchedCatalogManifest, InstallStepStatus, NativeInstallStatus,
    VerifiedInstallerFile, VerifiedInstallerLaunchResult,
};
pub use electron_state::{
    ConservativeDefaultSignatureVerifier, InstallTargetFiles, OfficialPublisherPin,
    PlatformSignatureVerifier,
};
pub use error::{ErrorCode, IpcError, WorkbenchError};
pub use host_integration::{
    HostIntegration, NoopHostIntegration, ProtocolSyncRequest, SystemHostIntegration,
};
pub use i18n_pack::{PackLocale, TargetApp};
pub use installer::{
    build_zip_from_files, CatalogAppKind, DirPublishFault, DirPublishOutcome, InstallerKind,
    ManagedInstallRecord, ManifestProvenance, UninstallExecutionReport, UninstallFault,
    UninstallPlan, UninstallSelection, UninstallTier, OWNED_FILES_MANIFEST_NAME,
};
pub use manager_update::{
    manager_version_info, validate_manager_release_page_url, ManagerUpdateAsset,
    ManagerUpdateCheckReport, ManagerUpdateDownloadResult, ManagerVersionInfo,
    DEFAULT_MANAGER_RELEASE_PAGE_URL, DEFAULT_MANAGER_UPDATE_URL,
};
pub use operation_guard::{
    ActiveOperationSnapshot, CancelOutcome, OperationPhase, OperationProgress,
    OperationStateTracker, QuitPolicy,
};
pub use pack_updates::{ClearOverridePacksReport, RemotePackSyncReport};
pub use privacy_mode::PrivacyMode;
pub use probe_cooldown::PortalProbeCooldown;
pub use shortcut_manager::{ShortcutDirs, ShortcutSyncSpec, CODEX_LAUNCHER_EXE_NAME};
pub use signature_registry::{SignatureVerifierPolicy, SignatureVerifierRegistry};
pub use store_upgrade::{
    CodexStorePackageVersions, CodexStoreUpgradeMethod, CodexStoreUpgradeOptions,
    CodexStoreUpgradeResult, DEFAULT_CODEX_STORE_PRODUCT_ID,
};
pub use tx_engine::{
    file_sha256_hex, is_sha256_hex, next_tx_id, sha256_hex, AuditRecord, CrashPoint,
    RecoveryOutcome, SharedStateRoot, TxJournal,
};
pub use verifier::evidence::{VerificationEstimate, VerificationEvidence, VerificationSelection};
pub use verifier::{
    local_portal_models, portal_models, portal_models_with_protocol, probe_portal_account,
    probe_portal_account_with_protocol, ApiProtocol, AuthEvidence, ModelsCheckReport,
    PortalProbeKind, PortalProbeResult,
};

/// The launcher is a separate process and follows the physical OS, even
/// when this manager is running under emulation.
pub fn windows_launcher(x64: &'static [u8], arm64: &'static [u8]) -> Option<&'static [u8]> {
    match installer_trust::system_architecture() {
        "x86_64" => Some(x64),
        "aarch64" => Some(arm64),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub use connections::vault::configure_linux_store;
