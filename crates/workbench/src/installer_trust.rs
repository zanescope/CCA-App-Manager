//! Keep transport integrity separate from authority to start a desktop installer.
//! SPDX-License-Identifier: AGPL-3.0-only

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;
use std::sync::Mutex;

use crate::coordinator::OperationCoordinator;
use crate::operation_guard::OperationPhase;
use crate::process_guard::{check_app_processes_for_installer_launch, ProcessProbe};
use crate::store_upgrade::{
    compare_dotted_versions, StoreUpgradeDriver, WindowsStoreUpgradeDriver,
};
use crate::{ErrorCode, VerifiedInstallerFile, VerifiedInstallerLaunchResult, WorkbenchError};
use installer::{
    CatalogAppEntry, ManifestProvenance, NativeExecOutcome, NativeInstallerDriver, VerifiedCatalog,
};

#[derive(Default)]
pub(crate) struct CatalogEvidence {
    manifests: Mutex<BTreeMap<String, ManifestProvenance>>,
    downloads: Mutex<BTreeMap<String, (CatalogAppEntry, ManifestProvenance)>>,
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
            .values()
            .find(|(entry, _)| {
                matches!(entry.id.as_str(), "codex" | "codex-desktop")
                    && entry.platform == host_platform()
                    && entry.sha256.eq_ignore_ascii_case(digest)
            })
            .map(|(_, provenance)| provenance.clone())
            .ok_or_else(unavailable)
    }

    pub fn remember_download(
        &self,
        name: &str,
        entry: &CatalogAppEntry,
        provenance: ManifestProvenance,
    ) -> Result<(), WorkbenchError> {
        let mut entries = self.downloads.lock().map_err(|_| unavailable())?;
        if entries.len() >= 128 {
            entries.clear();
        }
        entries.insert(name.to_owned(), (entry.clone(), provenance));
        Ok(())
    }
}

fn host_platform() -> String {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{}-{arch}", std::env::consts::OS)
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

#[cfg(windows)]
pub(crate) fn verify_windows_installer(
    file: &Path,
    client: &str,
) -> Result<String, WorkbenchError> {
    use electron_state::platform_signature::{
        evaluate_authenticode_report, probe_windows_authenticode, OfficialPublisherPin,
    };
    let untrusted = || {
        WorkbenchError::new(
            ErrorCode::SignatureFailed,
            "无法确认安装包的官方签名和产品身份，已停止自动安装。",
        )
    };
    let report = probe_windows_authenticode(file).map_err(|_| untrusted())?;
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

struct DesktopInstaller<'a, F> {
    coordinator: &'a OperationCoordinator,
    client: &'a str,
    invoke: F,
    result: RefCell<Option<(String, Option<i32>, bool)>>,
}

impl<F: Fn() -> std::io::Result<(String, Option<i32>, bool)>> DesktopInstaller<'_, F> {
    fn discover(&self) -> Result<(Option<String>, Option<std::path::PathBuf>), WorkbenchError> {
        if self.client == "codex" {
            let pkg = WindowsStoreUpgradeDriver::new(
                self.coordinator.shared_state.base_dir().join("downloads"),
            )
            .query_installed_store_codex()?;
            return Ok(pkg
                .map(|p| (Some(p.package_version), Some(p.install_location)))
                .unwrap_or_default());
        }
        if self.client == "claude" {
            let (native_ver, native_root, _is_store) =
                crate::scan::discover_native_claude_installation(self.coordinator);
            if native_root.is_some() || native_ver.is_some() {
                return Ok((native_ver, native_root));
            }
        }
        let scan = crate::scan::scan_all_apps(self.coordinator, true)?;
        let (version, root) = if self.client == "claude" {
            (scan.claude.app_version, scan.claude.install_root)
        } else {
            (scan.antigravity.app_version, scan.antigravity.install_root)
        };
        Ok((version, root.map(Into::into)))
    }
}

impl<F: Fn() -> std::io::Result<(String, Option<i32>, bool)>> NativeInstallerDriver
    for DesktopInstaller<'_, F>
{
    fn query_installed_version(&self, _: &str) -> installer::Result<Option<String>> {
        self.discover()
            .map(|r| r.0)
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
    pub fn launch_catalog_installer(
        &self,
        app_id: &str,
        file: &VerifiedInstallerFile,
        probe: &dyn ProcessProbe,
        launch: impl Fn() -> std::io::Result<(String, Option<i32>, bool)>,
    ) -> Result<VerifiedInstallerLaunchResult, WorkbenchError> {
        let client = match app_id {
            "claude" | "claude-desktop" => "claude",
            "antigravity" | "antigravity-desktop" => "antigravity",
            "codex" | "codex-desktop" => "codex",
            _ => return Err(unavailable()),
        };
        let (entry, provenance) = self
            .catalog_evidence
            .downloads
            .lock()
            .map_err(|_| unavailable())?
            .get(&file.file_name)
            .cloned()
            .ok_or_else(unavailable)?;
        if entry.id != app_id
            || entry.platform != host_platform()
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
        let expected = verify_windows_installer(&file.path, client)?;
        #[cfg(not(windows))]
        let expected = if matches!(&provenance, ManifestProvenance::TrustedPinnedDigest { .. }) {
            entry.version.clone()
        } else {
            return Err(WorkbenchError::new(
                ErrorCode::SignatureFailed,
                "此平台未核实安装包发布者。请核验来源或指定独立的清单摘要后再安装。",
            ));
        };
        let driver = DesktopInstaller {
            coordinator: self,
            client,
            invoke: launch,
            result: RefCell::default(),
        };
        let (current, root) = driver.discover()?;
        // Compare versions BEFORE asking the user to close a running client so an older or
        // incomparable installer never kills an active app just to abort with a downgrade error.
        if current.as_deref().is_some_and(|v| {
            !matches!(
                compare_dotted_versions(v, &expected),
                Some(Ordering::Less | Ordering::Equal)
            )
        }) {
            return Err(WorkbenchError::precondition(
                "安装包版本较低或无法比较，已保留当前版本。",
            ));
        }
        if let Some(blocked) =
            check_app_processes_for_installer_launch(client, root.as_deref(), probe)
                .into_blocking_error()
        {
            return Err(blocked);
        }
        let tx_id = tx_engine::next_tx_id("native");
        let _guard = self.operation_tracker.enter(
            format!("installer-launch:{client}"),
            tx_id.clone(),
            OperationPhase::Applying,
        );
        let resolution = installer::run_or_reconcile_native_installer(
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
        );
        let observed = driver.result.into_inner();
        // Shell launches are asynchronous. Keep the pending record and explicitly
        // report only that the installer was opened, never that installation succeeded.
        if !matches!(&observed, Some((_, _, false))) {
            resolution?;
        }
        let (launch_mode, exit_code, waited) =
            observed.unwrap_or_else(|| ("reconciled".into(), Some(0), true));
        let portable_sync_note = if client == "claude" && waited && exit_code == Some(0) {
            let (after_ver, after_root, is_store) =
                crate::scan::discover_native_claude_installation(self);
            if is_store {
                if let (Some(store_root), Some(store_ver)) = (after_root, after_ver) {
                    let sig_verifier = self.signature_verifier_for("claude");
                    self.sync_existing_claude_portable_after_store_upgrade(
                        &store_root,
                        &store_ver,
                        sig_verifier.as_ref(),
                        probe,
                    )?
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        Ok(VerifiedInstallerLaunchResult {
            app_id: app_id.into(),
            file_name: file.file_name.clone(),
            target_path: file.path.display().to_string(),
            sha256: file.sha256.clone(),
            launch_mode,
            exit_code,
            waited,
            portable_sync_note,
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
            verify_windows_installer(&path, client).unwrap(),
            version,
            "{client}"
        );
        let wrong = if client == "claude" {
            "antigravity"
        } else {
            "claude"
        };
        assert!(verify_windows_installer(&path, wrong).is_err());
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
        .remember_download("archive", &entry, catalog.provenance)
        .unwrap();
    assert!(matches!(
        evidence.codex_archive(&entry.sha256).unwrap(),
        ManifestProvenance::UnverifiedRemote { .. }
    ));
    entry.id = "claude-desktop".into();
    evidence
        .remember_download("archive", &entry, pinned.provenance)
        .unwrap();
    assert!(evidence.codex_archive(&entry.sha256).is_err());
}
