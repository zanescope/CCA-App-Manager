//! Keep transport integrity separate from authority to start a desktop installer.
//! SPDX-License-Identifier: AGPL-3.0-only

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;
use std::sync::Mutex;

use crate::coordinator::OperationCoordinator;
use crate::download::{
    allowed_installer_extension_for_platform, infer_artifact_extension, CatalogInstallActions,
    NativeInstallStatus, PortableHandoff,
};
use crate::operation_guard::OperationPhase;
use crate::process_guard::{check_app_processes_for_installer_launch, ProcessProbe};
use crate::store_upgrade::{
    compare_dotted_versions, StoreUpgradeDriver, WindowsStoreUpgradeDriver,
};
use crate::{ErrorCode, VerifiedInstallerFile, VerifiedInstallerLaunchResult, WorkbenchError};
use installer::{
    CatalogAppEntry, ManifestProvenance, NativeExecOutcome, NativeInstallerDriver, VerifiedCatalog,
};

use installer::manifest::CatalogPackageMetadata;

#[derive(Clone)]
pub(crate) struct DownloadEvidence {
    pub entry: CatalogAppEntry,
    pub provenance: ManifestProvenance,
    pub declared: Option<CatalogPackageMetadata>,
}

impl DownloadEvidence {
    pub fn application(&self) -> Option<&str> {
        declared_application(&self.entry, self.declared.as_ref())
    }
}

// A native installer may report a platform build number alongside the
// application release. A package-only record is insufficient for launch.
fn declared_application<'a>(
    entry: &'a CatalogAppEntry,
    meta: Option<&'a CatalogPackageMetadata>,
) -> Option<&'a str> {
    match meta {
        Some(m) if m.app_version.is_some() => m.app_version.as_deref(),
        Some(m) if m.package_version.is_some() => None,
        _ => Some(&entry.version),
    }
}

pub(crate) fn declared_actions(
    entry: &CatalogAppEntry,
    provenance: &ManifestProvenance,
    name: Option<&str>,
    meta: Option<&CatalogPackageMetadata>,
) -> CatalogInstallActions {
    let mut actions = catalog_actions(entry, provenance, name);
    if declared_application(entry, meta).is_none() {
        actions.native = false;
    }
    actions
}

#[derive(Default)]
pub(crate) struct CatalogEvidence {
    manifests: Mutex<BTreeMap<String, ManifestProvenance>>,
    downloads: Mutex<BTreeMap<String, DownloadEvidence>>,
}

fn unavailable() -> WorkbenchError {
    WorkbenchError::precondition("无法核对下载记录，请重新拉取清单。")
}

impl CatalogEvidence {
    pub fn remember_manifest(&self, catalog: &VerifiedCatalog) -> Result<(), WorkbenchError> {
        let mut entries = self.manifests.lock().map_err(|_| unavailable())?;
        if entries.len() >= 64 {
            entries.clear();
        }
        entries.insert(catalog.manifest_sha256.clone(), catalog.provenance.clone());
        Ok(())
    }

    pub fn recheck(&self, raw: &str, digest: &str) -> Result<VerifiedCatalog, WorkbenchError> {
        let mut catalog = installer::verify_and_parse_manifest(
            raw.as_bytes(),
            "cached-catalog",
            None,
            &installer::CatalogTrustPolicy::default(),
        )?;
        if !catalog.manifest_sha256.eq_ignore_ascii_case(digest.trim()) {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                "清单内容与获取时的摘要不一致。",
            ));
        }
        // An old localStorage snapshot is still useful for downloading. Its own
        // digest is never evidence of an independent pin.
        if let Some(evidence) = self
            .manifests
            .lock()
            .map_err(|_| unavailable())?
            .get(&catalog.manifest_sha256)
        {
            catalog.provenance = evidence.clone();
        }
        Ok(catalog)
    }

    pub(super) fn codex_archive(&self, digest: &str) -> Result<ManifestProvenance, WorkbenchError> {
        let downloads = self.downloads.lock().map_err(|_| unavailable())?;
        downloads
            .iter()
            .find(|(name, record)| {
                let actions = catalog_actions(&record.entry, &record.provenance, Some(name));
                (actions.portable || actions.store)
                    && record.entry.sha256.eq_ignore_ascii_case(digest)
            })
            .map(|(_, record)| record.provenance.clone())
            .ok_or_else(unavailable)
    }

    pub(crate) fn reviewed_entry(&self, name: &str) -> Result<DownloadEvidence, WorkbenchError> {
        self.downloads
            .lock()
            .map_err(|_| unavailable())?
            .get(name)
            .cloned()
            .ok_or_else(unavailable)
    }

    #[cfg(test)]
    pub fn remember_download(
        &self,
        name: &str,
        entry: &CatalogAppEntry,
        provenance: ManifestProvenance,
    ) -> Result<(), WorkbenchError> {
        self.record_download(name, entry, provenance, None)
    }

    pub(crate) fn record_download(
        &self,
        name: &str,
        entry: &CatalogAppEntry,
        provenance: ManifestProvenance,
        declared: Option<CatalogPackageMetadata>,
    ) -> Result<(), WorkbenchError> {
        let mut entries = self.downloads.lock().map_err(|_| unavailable())?;
        if entries.len() >= 128 {
            entries.clear();
        }
        entries.insert(
            name.to_owned(),
            DownloadEvidence {
                entry: entry.clone(),
                provenance,
                declared,
            },
        );
        Ok(())
    }
}

pub(crate) fn desktop_client(id: &str) -> Option<&'static str> {
    match id {
        "claude" | "claude-desktop" => Some("claude"),
        "antigravity" | "antigravity-desktop" => Some("antigravity"),
        "codex" | "codex-desktop" => Some("codex"),
        _ => None,
    }
}

// Same policy for catalog rows, verified downloads and launch-time evidence.
// A preview can advertise formats from multiple mirrors. After download only
// the actual exported filename is authoritative.
pub(crate) fn catalog_actions(
    entry: &CatalogAppEntry,
    provenance: &ManifestProvenance,
    file: Option<&str>,
) -> CatalogInstallActions {
    install_actions(
        entry,
        &host_platform(),
        matches!(provenance, ManifestProvenance::TrustedPinnedDigest { .. }),
        file,
    )
}

fn install_actions(
    entry: &CatalogAppEntry,
    host: &str,
    pinned: bool,
    file: Option<&str>,
) -> CatalogInstallActions {
    use installer::{CatalogAppKind, InstallerKind};
    let mut actions = CatalogInstallActions::default();
    let Some((os, arch)) = host.split_once('-') else {
        return actions;
    };
    let Some(client) = desktop_client(&entry.id) else {
        return actions;
    };
    if entry.kind != CatalogAppKind::Desktop
        || entry.installer_kind == InstallerKind::CliBinary
        || entry.platform != host
        || !matches!(arch, "x64" | "arm64")
        || entry.version.trim().is_empty()
        || entry.sources.is_empty()
        || (os != "windows" && !pinned)
    {
        return actions;
    }
    let codex = client == "codex" && os == "windows";
    let native = entry.installer_kind == InstallerKind::NativeInstaller;
    if codex
        && crate::store_upgrade::validate_store_product_id(entry.system_product_id.as_deref())
            .is_err()
    {
        return actions;
    }
    let mut include = |name: &str| {
        let lower = name.to_ascii_lowercase();
        let is_archive = lower.ends_with(".msix") || lower.ends_with(".zip");
        let supported = allowed_installer_extension_for_platform(&lower, os).is_some();
        actions.portable |= codex && is_archive;
        // Windows Codex uses only the signed MSIX path. Never launch the
        // Store bootstrapper (.exe) or invoke the shell on a loose MSIX.
        actions.native |= !codex && native && supported;
        actions.store |= codex && lower.ends_with(".msix");
    };
    match file {
        Some(name) => include(name),
        None => {
            for source in &entry.sources {
                include(infer_artifact_extension(
                    &source.url,
                    entry.installer_kind,
                    &entry.platform,
                ));
            }
        }
    }
    actions
}

fn platform_for(os: &str, arch: &str) -> String {
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

#[cfg(test)]
use adapter_shared::windows_native_arch;

/// Catalog assets target the system. The updater targets this process.
pub(crate) fn system_architecture() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        let mut translated = 0i32;
        let mut size = std::mem::size_of_val(&translated);
        // SAFETY: read one integer, with the exact output buffer length.
        let result = unsafe {
            libc::sysctlbyname(
                c"sysctl.proc_translated".as_ptr(),
                std::ptr::addr_of_mut!(translated).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 && size == std::mem::size_of_val(&translated) && translated == 1 {
            return "aarch64";
        }
    }
    adapter_shared::system_architecture()
}

pub(crate) fn manager_platform() -> String {
    platform_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub(crate) fn host_platform() -> String {
    platform_for(std::env::consts::OS, system_architecture())
}

#[test]
fn translated_package_selection_is_independent_from_manager_update_target() {
    assert_eq!(
        platform_for("windows", windows_native_arch(0xaa64).unwrap()),
        "windows-arm64"
    );
    assert_eq!(
        platform_for("windows", windows_native_arch(0x8664).unwrap()),
        "windows-x64"
    );
    assert!(windows_native_arch(0).is_none());
    assert_eq!(platform_for("macos", "aarch64"), "macos-arm64");
    assert_eq!(
        manager_platform(),
        platform_for(std::env::consts::OS, std::env::consts::ARCH)
    );
}

pub(crate) fn lock_installer(path: &Path) -> Result<File, WorkbenchError> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ only, throughout verification and launch
    }
    Ok(options.open(path)?)
}

#[cfg(any(windows, test))]
fn installer_probe_failure(kind: std::io::ErrorKind) -> WorkbenchError {
    let (code, message) = if kind == std::io::ErrorKind::TimedOut {
        (
            ErrorCode::Timeout,
            "Windows 安装包签名校验超时，已停止自动安装。请稍后重试。",
        )
    } else {
        (
            ErrorCode::PreconditionFailed,
            "Windows 安装包签名核验未完成，已停止自动安装。请稍后重试。",
        )
    };
    WorkbenchError {
        code,
        message: message.into(),
        signature_pending: true,
    }
}

#[cfg(windows)]
pub(crate) fn verify_windows_installer(
    file: &Path,
    client: &str,
) -> Result<String, WorkbenchError> {
    use electron_state::platform_signature::{
        evaluate_authenticode_report, probe_windows_authenticode_with_timeout, OfficialPublisherPin,
    };
    let untrusted = || {
        WorkbenchError::new(
            ErrorCode::SignatureFailed,
            "无法确认安装包的官方签名和产品身份，已停止自动安装。",
        )
    };
    // Large MSIX packages and certificate lookups can exceed the normal scan budget.
    // A timeout still blocks execution, but it is safe to retry verification.
    let report = probe_windows_authenticode_with_timeout(file, std::time::Duration::from_secs(90))
        .map_err(|err| installer_probe_failure(err.kind()))?;
    let (pin, version) = match client {
        "antigravity" if report.product_name == "Antigravity" => (
            OfficialPublisherPin::google_antigravity_windows(),
            report.product_version.clone(),
        ),
        "claude"
            if matches!(
                report.product_name.as_str(),
                "Desktop application for Claude.ai" | "Claude" | "Claude Desktop"
            ) =>
        {
            (
                OfficialPublisherPin::anthropic_claude_windows(),
                report.product_version.clone(),
            )
        }
        "codex" => {
            let identity =
                installer::inspect_msix_manifest_identity(file).map_err(|_| untrusted())?;
            if !identity.name.eq_ignore_ascii_case("OpenAI.Codex")
                || !crate::store_upgrade::matches_package_architecture(
                    identity.architecture.as_deref(),
                    crate::store_upgrade::windows_package_target(),
                )
                || !identity.has_signature
                || !identity
                    .publisher
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(&report.subject))
            {
                return Err(untrusted());
            }
            (OfficialPublisherPin::openai_codex(), identity.version)
        }
        _ => return Err(untrusted()),
    };
    if !matches!(
        evaluate_authenticode_report(&report, &pin),
        electron_state::CodeSignatureStatus::VerifiedOfficial { .. }
    ) || version.is_empty()
    {
        return Err(untrusted());
    }
    Ok(version)
}

#[derive(Debug, PartialEq, Eq)]
enum DesktopAction {
    Launch,
    ReconcileOnly,
}

fn plan_desktop_install(
    client: &str,
    root: Option<&Path>,
    current: Option<&str>,
    expected: &str,
    interactive_handoff: bool,
    probe: &dyn ProcessProbe,
) -> Result<DesktopAction, WorkbenchError> {
    // Ask to quit a running client only when the installer can actually run.
    if let Some(version) = current {
        match compare_dotted_versions(version, expected) {
            Some(Ordering::Equal) if interactive_handoff => {
                return Ok(DesktopAction::ReconcileOnly)
            }
            Some(Ordering::Less | Ordering::Equal) => (),
            _ => {
                return Err(WorkbenchError::precondition(
                    "安装包版本较低或无法比较，已保留当前版本。",
                ))
            }
        }
    }
    if let Some(blocked) =
        check_app_processes_for_installer_launch(client, root, probe).into_blocking_error()
    {
        return Err(blocked);
    }
    Ok(DesktopAction::Launch)
}

pub(crate) fn native_root_id(path: &Path) -> Result<String, WorkbenchError> {
    let physical = tx_engine::checked_path(path)?;
    Ok(tx_engine::sha256_hex(
        physical.as_os_str().as_encoded_bytes(),
    ))
}

struct DesktopInstaller<'a, F> {
    coordinator: &'a OperationCoordinator,
    client: &'a str,
    macos_track: Option<String>,
    target_root_id: Option<String>,
    invoke: F,
    result: RefCell<Option<(String, Option<i32>, bool)>>,
    observed: RefCell<Option<String>>,
    replacement_from: Option<String>,
}

impl<F: Fn() -> std::io::Result<(String, Option<i32>, bool)>> DesktopInstaller<'_, F> {
    fn discover(&self) -> Result<(Option<String>, Option<std::path::PathBuf>), WorkbenchError> {
        self.coordinator
            .discover_native_target(self.client, self.macos_track.as_deref())
    }
}

impl OperationCoordinator {
    pub(crate) fn discover_native_target(
        &self,
        client: &str,
        track: Option<&str>,
    ) -> Result<(Option<String>, Option<std::path::PathBuf>), WorkbenchError> {
        if cfg!(target_os = "macos") {
            return crate::scan::macos::discover_selected(client, track);
        }
        if cfg!(windows) && client == "codex" {
            let pkg = WindowsStoreUpgradeDriver.query_installed_store_codex()?;
            return Ok(pkg
                .map(|p| (Some(p.package_version), Some(p.install_location)))
                .unwrap_or_default());
        }
        if client == "claude" {
            // The official installer only writes to the native installation.
            // Never poll the active Store/portable copy for its result.
            let (version, root, store) = crate::scan::discover_native_claude_installation(self);
            return Ok(if store { (None, None) } else { (version, root) });
        }
        // Installer polling only consumes version and root. Do not revalidate
        // all clients' backups or log each poll as a manual refresh.
        let scan = crate::scan::scan_all_apps_discovery_only(self)?;
        let (version, root) = match client {
            "codex" => (scan.codex.app_version, scan.codex.install_root),
            "antigravity"
                if scan.antigravity.install_kind.ends_with("portable") && cfg!(windows) =>
            {
                (None, None)
            }
            _ => (scan.antigravity.app_version, scan.antigravity.install_root),
        };
        Ok((version, root.map(Into::into)))
    }
}

impl<F: Fn() -> std::io::Result<(String, Option<i32>, bool)>> NativeInstallerDriver
    for DesktopInstaller<'_, F>
{
    fn interactive_handoff(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn reviewed_previous_version(&self) -> Option<&str> {
        self.replacement_from.as_deref()
    }

    fn target_root_id(&self) -> Option<&str> {
        self.target_root_id.as_deref()
    }

    fn query_installed_version(&self, _: &str) -> installer::Result<Option<String>> {
        self.discover()
            .and_then(|(version, root)| {
                if let Some(expected) = self.target_root_id() {
                    if root.as_deref().map(native_root_id).transpose()?.as_deref() != Some(expected)
                    {
                        return Err(WorkbenchError::precondition(
                            "安装位置已变化，请重新选择应用包。",
                        ));
                    }
                }
                if self.result.borrow().is_some() {
                    self.observed.replace(version.clone());
                }
                Ok(version)
            })
            .map_err(|e| installer::InstallerError::Hook(Box::new(e)))
    }
    fn run_installer(&self, _: &Path, _: &str, _: &str) -> installer::Result<NativeExecOutcome> {
        let outcome = (self.invoke)()?;
        let result = match (outcome.2, outcome.1) {
            (true, Some(0)) => NativeExecOutcome::Succeeded,
            (true, Some(code)) => NativeExecOutcome::Failed(code),
            _ => NativeExecOutcome::LostExitStatus,
        };
        self.result.replace(Some(outcome));
        Ok(result)
    }
    fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
        Err(installer::InstallerError::PreconditionFailed(
            "请通过系统卸载原生客户端。".into(),
        ))
    }
}

impl OperationCoordinator {
    pub(crate) fn reconcile_macos_handoff(
        &self,
        client: &str,
        root: Option<&Path>,
        version: Option<&str>,
        track: Option<&str>,
    ) -> installer::Result<Option<String>> {
        let root_id = root
            .map(native_root_id)
            .transpose()
            .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?;
        installer::native_installer::reconcile_desktop_handoff_for_root(
            &self.shared_state,
            client,
            &self.flavor_id,
            &self.audit_store,
            root_id.as_deref(),
            || {
                let (observed, path) = crate::scan::macos::discover_selected(client, track)
                    .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?;
                if path
                    .as_deref()
                    .map(native_root_id)
                    .transpose()
                    .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?
                    != root_id
                    || !observed.as_deref().zip(version).is_some_and(|(a, b)| {
                        compare_dotted_versions(a, b) == Some(Ordering::Equal)
                    })
                {
                    return Ok(None);
                }
                Ok(observed)
            },
        )
    }

    /// Only an explicit confirmation can settle an asynchronous DMG handoff.
    pub fn confirm_macos_installation(
        &self,
        client: &str,
        track: &str,
    ) -> Result<String, WorkbenchError> {
        if !cfg!(target_os = "macos") || !track.starts_with("macos-") {
            return Err(WorkbenchError::precondition("此平台不支持应用包安装确认。"));
        }
        let _selection = self.hold_selection(client)?;
        let candidate = crate::scan::macos::discover_selected(client, Some(track))?;
        let root = candidate.1.as_deref().ok_or_else(unavailable)?;
        self.require_active_root(client, root)?;
        let _operation = self.operation_tracker.try_enter(
            "macos-install-confirm",
            tx_engine::next_tx_id("macos-handoff"),
            OperationPhase::Finishing,
        )?;
        self.reconcile_macos_handoff(client, Some(root), candidate.0.as_deref(), Some(track))?
            .ok_or_else(|| {
                WorkbenchError::precondition(
                    "尚未核对到目标安装包。请确认已完成复制并选中正确的应用程序目录。",
                )
            })
    }

    pub fn launch_catalog_installer(
        &self,
        app_id: &str,
        file: &VerifiedInstallerFile,
        probe: &dyn ProcessProbe,
        launch: impl Fn() -> std::io::Result<(String, Option<i32>, bool)>,
    ) -> Result<VerifiedInstallerLaunchResult, WorkbenchError> {
        self.launch_catalog_with_review(app_id, file, probe, launch, None)
    }

    pub(crate) fn launch_catalog_with_review(
        &self,
        app_id: &str,
        file: &VerifiedInstallerFile,
        probe: &dyn ProcessProbe,
        launch: impl Fn() -> std::io::Result<(String, Option<i32>, bool)>,
        approval: Option<&crate::coordinator::replacement::Approval>,
    ) -> Result<VerifiedInstallerLaunchResult, WorkbenchError> {
        let client = desktop_client(app_id).ok_or_else(unavailable)?;
        let record = self.catalog_evidence.reviewed_entry(&file.file_name)?;
        let application = record.application().ok_or_else(unavailable)?.to_owned();
        let DownloadEvidence {
            entry, provenance, ..
        } = record;
        if entry.id != app_id
            || !catalog_actions(&entry, &provenance, Some(&file.file_name)).native
            || !entry.sha256.eq_ignore_ascii_case(&file.sha256)
        {
            return Err(unavailable());
        }
        let _locked = lock_installer(&file.path)?;
        if tx_engine::file_sha256_hex(&file.path)? != file.sha256 {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                "安装文件已变更。",
            ));
        }
        #[cfg(windows)]
        let expected = {
            let version = verify_windows_installer(&file.path, client)?;
            if compare_dotted_versions(&version, &application) != Some(Ordering::Equal) {
                return Err(WorkbenchError::new(
                    ErrorCode::IntegrityMismatch,
                    format!(
                        "所选版本 v{} 与已签名安装包的产品版本 v{version} 不符，已停止安装。",
                        application
                    ),
                ));
            }
            version
        };
        #[cfg(not(windows))]
        let expected = application;
        let _selection = self.hold_selection(client)?;
        let mut driver = DesktopInstaller {
            coordinator: self,
            client,
            macos_track: cfg!(target_os = "macos")
                .then(|| crate::claude_protocol::read_client_track(&self.shared_state, client))
                .flatten(),
            target_root_id: None,
            invoke: launch,
            result: RefCell::default(),
            observed: RefCell::default(),
            replacement_from: None,
        };
        let (current, root) = driver.discover()?;
        self.check_linux_installer_target(client, root.as_deref())?;
        if driver.interactive_handoff() {
            driver.target_root_id = root.as_deref().map(native_root_id).transpose()?;
        }
        let action = if let Some(approval) = approval {
            approval.verify_native(
                client,
                root.as_deref(),
                current.as_deref(),
                &expected,
                &file.sha256,
            )?;
            if let Some(blocked) =
                check_app_processes_for_installer_launch(client, root.as_deref(), probe)
                    .into_blocking_error()
            {
                return Err(blocked);
            }
            approval.verify_deployment_snapshot(self)?;
            driver.replacement_from = current;
            DesktopAction::Launch
        } else {
            plan_desktop_install(
                client,
                root.as_deref(),
                current.as_deref(),
                &expected,
                driver.interactive_handoff(),
                probe,
            )?
        };
        let tx_id = approval
            .map(|r| r.native_tx_id().to_owned())
            .unwrap_or_else(|| tx_engine::next_tx_id("native"));
        let _guard = self.operation_tracker.try_enter(
            format!("installer-launch:{client}"),
            tx_id.clone(),
            OperationPhase::Applying,
        )?;
        use installer::{InstallerError, NativeInstallResolution};
        let resolution = match action {
            DesktopAction::ReconcileOnly => {
                // The client may be running. Recheck under the product lock, without
                // ever falling through to a launch if the app changed in the meantime.
                let version = self
                    .reconcile_macos_handoff(
                        client,
                        root.as_deref(),
                        Some(&expected),
                        driver.macos_track.as_deref(),
                    )?
                    .ok_or_else(|| {
                        WorkbenchError::precondition("已安装目标版本，无需再次打开安装包。")
                    })?;
                Ok(NativeInstallResolution::ReconciledAlreadyInstalled {
                    version,
                    invoked_installer: false,
                })
            }
            DesktopAction::Launch => installer::run_or_reconcile_native_installer(
                &self.shared_state,
                &format!("{client}-native"),
                client,
                client,
                &expected,
                &file.path,
                &file.sha256,
                provenance,
                &driver,
                &tx_id,
                &self.flavor_id,
                &self.audit_store,
            ),
        };
        let process = driver.result.into_inner();
        let (launch_mode, exit_code, waited) =
            process.unwrap_or_else(|| ("reconciled".into(), None, false));
        // An asynchronous handoff leaves a durable pending intent. Preserve real
        // exit codes and observed versions. Never invent a successful process.
        let (status, observed_version) = match resolution {
            Ok(NativeInstallResolution::InstalledFresh { version, .. }) => {
                (NativeInstallStatus::Verified, Some(version))
            }
            Ok(NativeInstallResolution::ReconciledAlreadyInstalled { version, .. }) => {
                (NativeInstallStatus::Reconciled, Some(version))
            }
            Err(InstallerError::ManualReviewRequired(_))
                if !waited && launch_mode != "reconciled" =>
            {
                (NativeInstallStatus::Launched, None)
            }
            Err(InstallerError::PreconditionFailed(_))
                if waited && exit_code.is_some_and(|code| code != 0) =>
            {
                (NativeInstallStatus::Failed, None)
            }
            Err(InstallerError::PreconditionFailed(_)) if waited && exit_code == Some(0) => (
                NativeInstallStatus::Unconfirmed,
                driver.observed.into_inner(),
            ),
            Err(error) => return Err(error.into()),
        };
        // An official install must never synchronize a different channel.
        let handoff = PortableHandoff::default();
        Ok(VerifiedInstallerLaunchResult {
            status,
            expected_version: expected,
            observed_version,
            portable_sync: handoff.sync,
            relocalization: handoff.localization,
            app_id: app_id.into(),
            file_name: file.file_name.clone(),
            target_path: file.path.display().to_string(),
            sha256: file.sha256.clone(),
            launch_mode,
            exit_code,
            waited,
            portable_sync_note: handoff.note,
        })
    }
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "Requires signed desktop installers in CCA_SIGNED_FIXTURES. No installer is launched."]
fn signed_desktop_installers_match_only_their_own_product() {
    let root = std::path::PathBuf::from(std::env::var_os("CCA_SIGNED_FIXTURES").unwrap());
    for (client, file, version) in [
        (
            "codex",
            "codex-desktop-26.1209.32027-windows-x64.msix",
            "26.1209.2770.0",
        ),
        (
            "claude",
            "claude-desktop-19.9903.0-windows-x64.exe",
            "19.9903.0",
        ),
        (
            "antigravity",
            "antigravity-desktop-2.40.0-windows-x64.exe",
            "2.40.0",
        ),
    ] {
        let path = root.join(file);
        let _guard = lock_installer(&path).unwrap();
        assert_eq!(
            verify_windows_installer(&path, client).unwrap_or_else(|err| panic!("{client}: {err}")),
            version,
            "{client}"
        );
        let wrong = if client == "claude" {
            "antigravity"
        } else {
            "claude"
        };
        let error = verify_windows_installer(&path, wrong).unwrap_err();
        assert_eq!(
            error.code,
            ErrorCode::SignatureFailed,
            "{client} as {wrong}"
        );
    }
}

#[test]
fn cached_catalog_digest_does_not_establish_publisher_trust() {
    let evidence = CatalogEvidence::default();
    let raw = include_str!("../../../catalog/catalog.example.json");
    let digest = tx_engine::sha256_hex(raw.as_bytes());
    let catalog = evidence.recheck(raw, &digest).unwrap();
    assert!(matches!(
        catalog.provenance,
        ManifestProvenance::UnverifiedRemote { .. }
    ));
    assert!(evidence.recheck(raw, &"0".repeat(64)).is_err());
    assert!(evidence.codex_archive(&digest).is_err());
    let pinned = installer::verify_and_parse_manifest(
        raw.as_bytes(),
        "verified",
        None,
        &installer::CatalogTrustPolicy {
            expected_manifest_sha256: Some(digest.clone()),
            require_pinned_digest: true,
        },
    )
    .unwrap();
    evidence.remember_manifest(&pinned).unwrap();
    assert!(matches!(
        evidence.recheck(raw, &digest).unwrap().provenance,
        ManifestProvenance::TrustedPinnedDigest { .. }
    ));
    let mut entry = catalog.manifest.apps[0].clone();
    entry.id = "codex-desktop".into();
    entry.platform = host_platform();
    evidence
        .remember_download("archive.msix", &entry, catalog.provenance)
        .unwrap();
    assert_eq!(evidence.codex_archive(&entry.sha256).is_ok(), cfg!(windows));
    entry.id = "claude-desktop".into();
    evidence
        .remember_download("archive.msix", &entry, pinned.provenance)
        .unwrap();
    assert!(evidence.codex_archive(&entry.sha256).is_err());
}

#[test]
fn catalog_actions_require_matching_client_platform_provenance_and_format() {
    let raw = include_str!("../../../catalog/catalog.example.json");
    let mut entry = serde_json::from_str::<installer::CatalogManifest>(raw)
        .unwrap()
        .apps
        .remove(0);
    entry.kind = installer::CatalogAppKind::Desktop;
    entry.installer_kind = installer::InstallerKind::NativeInstaller;
    entry.system_product_id = None;
    for (os, file) in [
        ("windows", "setup.exe"),
        ("macos", "setup.pkg"),
        ("linux", "setup.deb"),
    ] {
        for (arch, other) in [("x64", "arm64"), ("arm64", "x64")] {
            let host = format!("{os}-{arch}");
            entry.platform = host.clone();
            for id in ["claude-desktop", "codex-desktop", "antigravity"] {
                entry.id = id.into();
                for pinned in [false, true] {
                    let actions = install_actions(&entry, &host, pinned, Some(file));
                    assert_eq!(
                        actions.native,
                        if os == "windows" {
                            id != "codex-desktop"
                        } else {
                            pinned
                        }
                    );
                    assert!(!actions.portable);
                    assert!(!actions.store);
                    assert_eq!(
                        install_actions(&entry, &format!("{os}-{other}"), pinned, Some(file)),
                        CatalogInstallActions::default()
                    );
                    assert_eq!(
                        install_actions(&entry, &host, pinned, Some("unsupported.bin")),
                        CatalogInstallActions::default()
                    );
                }
            }
        }
    }
    entry.platform = "macos-arm64".into();
    entry.id = "codex-desktop".into();
    for url in [
        "https://example.org/download",
        "https://example.org/client.zip",
    ] {
        entry.sources.truncate(1);
        entry.sources[0].url = url.into();
        assert_eq!(
            install_actions(&entry, "macos-arm64", true, None),
            CatalogInstallActions::default()
        );
    }
    entry.platform = "windows-arm64".into();
    entry.id = "codex".into();
    let actions =
        |entry: &CatalogAppEntry, file| install_actions(entry, "windows-arm64", false, file);
    let msix = actions(&entry, Some("verified.MSIX"));
    assert!(!msix.native && msix.portable && msix.store);
    entry.sources.truncate(1);
    for url in [
        "https://persistent.oaistatic.com/codex-app-prod/ChatGPT-arm64.msix",
        "https://github.com/example/mirror/releases/download/26.1209.32027/Codex-windows-arm64.msix",
    ] {
        entry.sources[0].url = url.into();
        assert_eq!(actions(&entry, None), msix);
    }
    entry.installer_kind = installer::InstallerKind::PortableZip;
    entry.sources[0].url = "https://example.org/codex.zip?x=1".into();
    assert_eq!(
        actions(&entry, None),
        CatalogInstallActions {
            portable: true,
            store: false,
            native: false
        }
    );
    entry.version.clear();
    assert_eq!(actions(&entry, None), CatalogInstallActions::default());
    entry.version = "1.2.3".into();
    entry.system_product_id = Some("other".into());
    assert_eq!(
        actions(&entry, Some("verified.msix")),
        CatalogInstallActions::default()
    );
}

#[test]
fn macos_handoff_only_checks_processes_for_a_possible_launch() {
    struct Running;
    impl ProcessProbe for Running {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec!["Claude".into(), "Claude.exe".into()])
        }
    }
    let plan = |current, interactive| {
        plan_desktop_install("claude", None, Some(current), "2.38", interactive, &Running)
    };
    assert_eq!(plan("2.38.0", true).unwrap(), DesktopAction::ReconcileOnly);
    for version in ["2.39", "unknown"] {
        assert_eq!(
            plan(version, true).unwrap_err().code,
            ErrorCode::PreconditionFailed
        );
    }
    assert_eq!(
        plan("2.37", true).unwrap_err().code,
        ErrorCode::ProcessRunning
    );
    assert_eq!(
        plan("2.38", false).unwrap_err().code,
        ErrorCode::ProcessRunning
    );
}

#[cfg(all(test, windows))]
#[test]
fn interrupted_installer_probe_is_not_an_untrusted_publisher() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("missing-fixture.exe");
    for client in ["claude", "antigravity", "codex"] {
        let err = verify_windows_installer(&file, client).unwrap_err();
        assert_eq!(err.code, ErrorCode::PreconditionFailed);
        assert!(err.signature_pending);
        assert!(err.message.contains("重试"));
        assert!(!err.message.contains("missing-fixture"));
    }
}

#[test]
fn installer_probe_failures_preserve_the_caller_timeout_and_incomplete_status() {
    use std::io::ErrorKind;
    for (kind, code) in [
        (ErrorKind::TimedOut, ErrorCode::Timeout),
        (ErrorKind::Other, ErrorCode::PreconditionFailed),
        (ErrorKind::Interrupted, ErrorCode::PreconditionFailed),
        (ErrorKind::InvalidData, ErrorCode::PreconditionFailed),
        (ErrorKind::PermissionDenied, ErrorCode::PreconditionFailed),
    ] {
        let error = installer_probe_failure(kind);
        assert_eq!(error.code, code);
        assert!(error.signature_pending);
        assert!(error.message.contains("已停止自动安装"));
    }
}
