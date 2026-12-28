//! Full-lifecycle application and CLI installer engine (`crates/engines/installer`).
//!
//! Uses `foundation/tx-engine` for durable writes and `foundation/http-transport`
//! for address filtering and pinned HTTP clients. Client rules are supplied by the workbench.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub mod archive;
pub mod cli_manager;
pub mod downloader;
pub mod error;
pub mod manifest;
pub mod native_installer;
mod paths;
pub mod portable_publish;
pub mod process_identity;
pub mod records;
pub mod uninstall;
mod version;

pub use version::{compare_dotted_versions, is_stable_version};

pub use archive::{
    build_zip_from_files, extract_zip_bytes_safely, extract_zip_file_safely,
    inspect_msix_manifest_identity, ExtractLimits, ExtractedArchiveSummary, MsixManifestIdentity,
};
pub use cli_manager::{
    install_or_upgrade_cli_binary, install_or_upgrade_cli_binary_with_fault, uninstall_managed_cli,
    CliInstallFault, CliInstallOutcome, FilePathEnvStore, PathEnvStore,
};
pub use downloader::{
    download_verified_artifact, download_verified_artifact_controlled,
    fetch_bounded_bytes_controlled, fetch_bounded_bytes_with_https_date,
    fetch_bounded_bytes_with_policy, fetch_bounded_bytes_with_redirects, import_local_package,
    import_local_package_controlled, import_local_package_with_limit, rank_sources,
    validate_download_url, DownloadOptions, DownloadedArtifact, DEFAULT_MAX_ARTIFACT_BYTES,
};
pub use error::{InstallerError, Result};
pub use http_transport::{AddressPolicy, CancellationToken};
pub use manifest::{
    validate_manifest_structure, verify_and_parse_manifest, CatalogAppEntry, CatalogAppKind,
    CatalogManifest, CatalogSource, CatalogTrustPolicy, InstallerKind, ManifestProvenance,
    VerifiedCatalog,
};
pub use native_installer::{
    run_or_reconcile_native_installer, NativeExecOutcome, NativeInstallResolution,
    NativeInstallerDriver, NativeInstallerIntent, NativeIntentState,
};
pub use portable_publish::{
    compute_dir_tree_fingerprint, publish_portable_zip_install,
    publish_portable_zip_install_with_cleanup, recover_interrupted_dir_publish_under_lock,
    recover_interrupted_dir_publish_under_lock_with_cleanup, DirPublishFault, DirPublishJournal,
    DirPublishOutcome, DirPublishPhase, OWNED_FILES_MANIFEST_NAME,
};
pub use records::{
    get_managed_install, list_managed_installs, remove_managed_install, upsert_managed_install,
    verify_managed_install_binding, ManagedInstallRecord, OwnedPathEntry,
};
pub use uninstall::{
    build_uninstall_plan, execute_uninstall_plan, execute_uninstall_plan_with_fault,
    execute_uninstall_plan_with_hooks, inspect_pending_uninstall_plan, path_contains_or_equals,
    UninstallExecutionReport, UninstallFault, UninstallPlan, UninstallPlanItem, UninstallSelection,
    UninstallTier,
};
