//! Tauri-independent workbench use cases, safety guards, installation scanning,
//! and durable audit storage.
//!
//! Serves as the single application-layer boundary for `src-tauri` (and any future CLI/headless host).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub mod audit_store;
pub mod coordinator;
pub mod path_guard;
pub mod process_guard;
pub mod queries;
pub mod scan;
pub mod verification;

pub use adapter_codex::{
    default_codex_config_path, default_codex_portable_dir, read_current_locale_override,
    CodexPortableCloneReport, I18nGateStatus,
};
pub use electron_state::{ConservativeDefaultSignatureVerifier, InstallTargetFiles};
pub use i18n_pack::PackLocale;
pub use installer::{
    DirPublishFault, DirPublishOutcome, ManagedInstallRecord, ManifestProvenance,
    UninstallExecutionReport, UninstallFault, UninstallPlan, UninstallSelection, UninstallTier,
};
pub use tx_engine::{AuditRecord, CrashPoint, RecoveryOutcome, SharedStateRoot, TxJournal};
pub use verifier::ModelsCheckReport;
