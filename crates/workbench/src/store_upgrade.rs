//! Hybrid Windows Microsoft Store MSIX upgrade for Codex Desktop (`OpenAI.Codex`).
//!
//! Upgrade order ("两者结合"):
//! 1. Mirror `.msix` in-place Store upgrade via `Add-AppxPackage` (after verifying SHA-256 and
//!    confirming internal `AppxManifest.xml` version is newer than the installed Store package).
//! 2. Automatic fallback to `winget` (`msstore`, Product ID `9PLM9XGG6VKS`) when the mirror `.msix`
//!    lags behind the Store or local AppX deployment fails.
//! 3. Clean fallback to Microsoft Store page (`ms-windows-store://pdp/?productid=...`) or portable
//!    extraction when Store/winget is unavailable (e.g., Windows LTSC without Microsoft Store).
//! 4. If the user already has a registered/managed portable copy, atomically sync it from the
//!    newly upgraded Store installation so Store and portable versions never drift out of sync.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use electron_state::{InstallTargetFiles, SignatureVerifier};
use i18n_pack::PackLocale;
use installer::inspect_msix_manifest_identity;
use serde::{Deserialize, Serialize};
use tx_engine::{file_sha256_hex, next_tx_id, AuditRecord};

use crate::coordinator::{
    CodexArchiveInstallOptions, CodexLocalizeOptions, OperationCoordinator, RelocalizeHandoffStatus,
};
use crate::operation_guard::OperationPhase;
use crate::process_guard::{check_app_processes_for_target_with_probe, ProcessProbe};
use crate::scan::detect_local_app_version;
use crate::{ErrorCode, WorkbenchError};

pub const DEFAULT_CODEX_STORE_PRODUCT_ID: &str = "9PLM9XGG6VKS";
const CODEX_STORE_PACKAGE_NAME: &str = "OpenAI.Codex";

fn relocalization_locale(configured: &str) -> PackLocale {
    let requested = match configured {
        "zh-Hant" => PackLocale::ZhTw.as_str(),
        other => other,
    };
    PackLocale::bundled()
        .iter()
        .copied()
        .find(|locale| locale.as_str() == requested)
        .unwrap_or(PackLocale::ZhCn)
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CodexStoreUpgradeMethod {
    MirrorMsixAppx,
    WingetMsstore,
    AlreadyUpToDate,
    OpenedMsstore,
    PortableFallback,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexStoreUpgradeResult {
    pub method: CodexStoreUpgradeMethod,
    pub before_version: Option<String>,
    pub after_version: Option<String>,
    pub before_package_version: Option<String>,
    pub after_package_version: Option<String>,
    pub store_install_root: Option<String>,
    pub mirror_skipped_reason: Option<String>,
    pub portable_synced: bool,
    pub portable_install_root: Option<String>,
    pub relocalize_status: Option<RelocalizeHandoffStatus>,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct CodexStoreUpgradeOptions {
    pub archive_path: Option<PathBuf>,
    pub expected_sha256: Option<String>,
    pub catalog_version: Option<String>,
    pub store_product_id: Option<String>,
    pub sync_portable_if_present: bool,
    pub auto_relocalize: bool,
    pub accept_unverified_upgrade: bool,
    pub open_store_on_fallback: bool,
}

impl Default for CodexStoreUpgradeOptions {
    fn default() -> Self {
        Self {
            archive_path: None,
            expected_sha256: None,
            catalog_version: None,
            store_product_id: None,
            sync_portable_if_present: true,
            auto_relocalize: true,
            accept_unverified_upgrade: false,
            open_store_on_fallback: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledStorePackage {
    pub name: String,
    pub package_family_name: Option<String>,
    pub package_version: String,
    pub install_location: PathBuf,
    pub app_version: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexStorePackageVersions {
    pub cached_package_version: String,
    pub installed_package_version: Option<String>,
    pub installed_app_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WingetOutcome {
    Upgraded,
    AlreadyUpToDate,
    Unavailable(String),
    Failed(String),
}

pub trait StoreUpgradeDriver: Send + Sync {
    fn query_installed_store_codex(&self) -> Result<Option<InstalledStorePackage>, WorkbenchError>;
    fn install_msix_via_appx(&self, msix_path: &Path) -> Result<(), WorkbenchError>;
    fn upgrade_via_winget(
        &self,
        product_id: &str,
        already_installed: bool,
    ) -> Result<WingetOutcome, WorkbenchError>;
    fn open_microsoft_store_page(&self, product_id: &str) -> Result<(), WorkbenchError>;
}

pub(crate) fn codex_msix_package_version(path: &Path) -> Option<String> {
    let identity = inspect_msix_manifest_identity(path).ok()?;
    let mut version_parts = identity.version.split('.');
    if !identity.name.eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME)
        || version_parts.clone().count() != 4
        || !version_parts.all(|part| part.parse::<u16>().is_ok())
    {
        return None;
    }
    Some(identity.version)
}

pub(crate) fn cached_codex_store_versions(
    path: &Path,
    sha256: &str,
    driver: &dyn StoreUpgradeDriver,
) -> Option<CodexStorePackageVersions> {
    let cached_package_version = codex_msix_package_version(path)?;
    if !file_sha256_hex(path).ok()?.eq_ignore_ascii_case(sha256) {
        return None;
    }
    let installed = driver.query_installed_store_codex().ok().flatten();
    Some(CodexStorePackageVersions {
        cached_package_version,
        installed_package_version: installed
            .as_ref()
            .map(|package| package.package_version.clone()),
        installed_app_version: installed.and_then(|package| package.app_version),
    })
}

pub fn validate_store_product_id(raw: Option<&str>) -> Result<String, WorkbenchError> {
    let candidate = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_CODEX_STORE_PRODUCT_ID)
        .to_ascii_uppercase();
    if candidate != DEFAULT_CODEX_STORE_PRODUCT_ID {
        return Err(WorkbenchError::precondition(format!(
            "无效的 Microsoft Store 产品 ID：{candidate}"
        )));
    }
    Ok(candidate)
}

pub use installer::compare_dotted_versions;

pub(crate) fn ensure_no_portable_downgrade(root: &Path, next: &str) -> Result<(), WorkbenchError> {
    if !root.is_dir() || fs::read_dir(root)?.next().is_none() {
        return Ok(());
    }
    let current = detect_codex_app_version_in_root(root)
        .ok_or_else(|| WorkbenchError::precondition("无法核对便携版当前版本，已保留原目录。"))?;
    if !matches!(
        compare_dotted_versions(&current, next),
        Some(Ordering::Less | Ordering::Equal)
    ) {
        return Err(WorkbenchError::precondition(format!(
            "拒绝用 v{next} 覆盖当前便携版 v{current}，请核对版本或选择新目录。"
        )));
    }
    Ok(())
}

pub(crate) fn detect_codex_app_version_in_root(root: &Path) -> Option<String> {
    let payload =
        adapter_codex::resolve_codex_payload_root(root).unwrap_or_else(|_| root.to_path_buf());
    let asar = payload.join("resources").join("app.asar");
    let asar_str = asar.is_file().then(|| asar.to_string_lossy().into_owned());
    let root_str = root.to_string_lossy().into_owned();
    detect_local_app_version(asar_str.as_deref(), Some(&root_str))
}

#[cfg(windows)]
fn is_in_use_appx_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("0x80073d02")
        || lower.contains("resources it modifies are currently in use")
        || text.contains("正在使用它修改的资源")
}

#[cfg(windows)]
fn classify_winget_output(exit_code: Option<i32>, combined: &str) -> WingetOutcome {
    const UPDATE_NOT_APPLICABLE: i32 = -1_978_335_189; // 0x8A15002B
    const PACKAGE_ALREADY_INSTALLED: i32 = -1_978_335_135; // 0x8A150061
    const NO_APPLICABLE_INSTALLER: i32 = -1_978_335_216; // 0x8A150010

    if exit_code == Some(0) {
        let lower = combined.to_ascii_lowercase();
        if lower.contains("no available upgrade found")
            || lower.contains("no applicable upgrade found")
            || combined.contains("找不到可用升级")
            || combined.contains("没有可用的升级")
        {
            return WingetOutcome::AlreadyUpToDate;
        }
        return WingetOutcome::Upgraded;
    }
    if matches!(
        exit_code,
        Some(UPDATE_NOT_APPLICABLE) | Some(PACKAGE_ALREADY_INSTALLED)
    ) {
        return WingetOutcome::AlreadyUpToDate;
    }
    let lower = combined.to_ascii_lowercase();
    if lower.contains("no available upgrade found")
        || lower.contains("no applicable upgrade found")
        || combined.contains("找不到可用升级")
        || combined.contains("没有可用的升级")
    {
        return WingetOutcome::AlreadyUpToDate;
    }
    let detail = summarize_command_error(combined, exit_code, NO_APPLICABLE_INSTALLER);
    WingetOutcome::Failed(detail)
}

#[cfg(windows)]
fn summarize_command_error(output: &str, exit_code: Option<i32>, _hint: i32) -> String {
    let trimmed = output
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l
                    .chars()
                    .all(|c| matches!(c, '-' | '\\' | '|' | '/' | '█' | '▒'))
        })
        .collect::<Vec<_>>()
        .join(" ");
    let snippet: String = trimmed.chars().take(240).collect();
    match (snippet.is_empty(), exit_code) {
        (false, Some(code)) => format!("{snippet}（退出码 {code}）"),
        (false, None) => snippet,
        (true, Some(code)) => format!("命令退出码 {code}"),
        (true, None) => "未知错误".to_string(),
    }
}

pub struct WindowsStoreUpgradeDriver {
    #[cfg_attr(not(windows), allow(dead_code))]
    staging_dir: PathBuf,
}

impl WindowsStoreUpgradeDriver {
    pub fn new(staging_dir: PathBuf) -> Self {
        Self { staging_dir }
    }
}

#[cfg(windows)]
struct TempMsixLinkGuard(Option<PathBuf>);

#[cfg(windows)]
impl Drop for TempMsixLinkGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(windows)]
fn resolve_powershell_exe() -> PathBuf {
    if let Some(sys_root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(sys_root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("powershell.exe")
}

#[cfg(windows)]
fn resolve_winget_exe() -> PathBuf {
    if let Some(local_app) = std::env::var_os("LOCALAPPDATA") {
        let alias = PathBuf::from(local_app)
            .join("Microsoft")
            .join("WindowsApps")
            .join("winget.exe");
        if alias.exists() {
            return alias;
        }
    }
    PathBuf::from("winget.exe")
}

#[cfg(windows)]
impl StoreUpgradeDriver for WindowsStoreUpgradeDriver {
    fn query_installed_store_codex(&self) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PsAppxInfo {
            name: String,
            package_family_name: Option<String>,
            version: String,
            install_location: String,
        }

        let ps_cmd = "$p = Get-AppxPackage -Name 'OpenAI.Codex' | Sort-Object { [version]$_.Version } -Descending | Select-Object -First 1; if ($p) { [pscustomobject]@{ name = $p.Name; packageFamilyName = $p.PackageFamilyName; version = [string]$p.Version; installLocation = $p.InstallLocation } | ConvertTo-Json -Compress }";
        let output = Command::new(resolve_powershell_exe())
            .args(["-NoProfile", "-NonInteractive", "-Command", ps_cmd])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| WorkbenchError::from(e).context("查询微软商店 Codex 安装状态失败"))?;

        if !output.status.success() {
            return Ok(None);
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout.is_empty() {
            return Ok(None);
        }
        let parsed: PsAppxInfo = serde_json::from_str(&stdout)
            .map_err(|e| WorkbenchError::precondition(format!("解析微软商店包信息失败：{e}")))?;
        let install_location = PathBuf::from(&parsed.install_location);
        if !install_location.is_dir() {
            return Ok(None);
        }
        let app_version = detect_codex_app_version_in_root(&install_location);
        Ok(Some(InstalledStorePackage {
            name: parsed.name,
            package_family_name: parsed.package_family_name,
            package_version: parsed.version,
            install_location,
            app_version,
        }))
    }

    fn install_msix_via_appx(&self, msix_path: &Path) -> Result<(), WorkbenchError> {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        if fs_guard::is_symlink_or_reparse(msix_path)? {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "拒绝通过符号链接安装 MSIX 文件。",
            ));
        }

        // `Add-AppxPackage` requires a `.msix` or `.msixbundle` extension; staged verified cache
        // files end in `.verified`, so bind a short-lived hardlink/copy with `.msix` extension.
        let ext = msix_path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let mut _temp_guard = TempMsixLinkGuard(None);
        let effective_path = if ext == "msix" || ext == "msixbundle" {
            msix_path.to_path_buf()
        } else {
            fs::create_dir_all(&self.staging_dir)?;
            let link_path = self
                .staging_dir
                .join(format!("cca-appx-{}.msix", next_tx_id("msix")));
            if fs::hard_link(msix_path, &link_path).is_err() {
                fs::copy(msix_path, &link_path)?;
            }
            _temp_guard = TempMsixLinkGuard(Some(link_path.clone()));
            link_path
        };

        let _read_lock = crate::installer_trust::lock_installer(&effective_path)?;
        if effective_path != msix_path
            && file_sha256_hex(&effective_path)? != file_sha256_hex(msix_path)?
        {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                "MSIX 暂存副本校验失败。",
            ));
        }
        crate::installer_trust::verify_windows_installer(&effective_path, "codex")?;
        // Pre-check above already confirmed no user-facing Codex GUI is running; pass
        // `-ForceTargetApplicationShutdown` so Windows AppXSVC (LocalSystem) can stop
        // Codex's auto-start packaged service (`CodexSandboxService.OpenAI.Codex`) and
        // native helpers during registration instead of aborting with 0x80073D02.
        let output = Command::new(resolve_powershell_exe())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Add-AppxPackage -Path $env:CCA_MSIX_PATH -ForceTargetApplicationShutdown -ErrorAction Stop",
            ])
            .env("CCA_MSIX_PATH", &effective_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| WorkbenchError::from(e).context("调用 Add-AppxPackage 安装 MSIX 失败"))?;

        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let combined = format!("{stderr}\n{stdout}");
        if is_in_use_appx_error(&combined) {
            return Err(WorkbenchError::new(
                ErrorCode::ProcessRunning,
                "Windows AppX 提示 Codex 应用资源仍被占用（0x80073D02），可能是 Codex 窗口或后台沙盒服务（CodexSandboxService）仍在运行。",
            ));
        }
        Err(WorkbenchError::precondition(format!(
            "Add-AppxPackage 安装失败：{}",
            summarize_command_error(&combined, output.status.code(), 0)
        )))
    }

    fn upgrade_via_winget(
        &self,
        product_id: &str,
        already_installed: bool,
    ) -> Result<WingetOutcome, WorkbenchError> {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        // Microsoft Store (`msstore`) manifests return `PackageVersion: "Unknown"` from
        // StoreEdgeFD, causing `winget upgrade` to abort with `0x8A15002B` (UPDATE_NOT_APPLICABLE)
        // whenever a known local version is installed. `winget install --source msstore --force`
        // bypasses the Unknown version pre-check and delegates directly to Store InstallService.
        let args: Vec<&str> = if already_installed {
            vec![
                "install",
                "--id",
                product_id,
                "--exact",
                "--source",
                "msstore",
                "--scope",
                "user",
                "--force",
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--disable-interactivity",
            ]
        } else {
            vec![
                "install",
                "--id",
                product_id,
                "--exact",
                "--source",
                "msstore",
                "--scope",
                "user",
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--disable-interactivity",
            ]
        };

        let output = match Command::new(resolve_winget_exe())
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            Ok(out) => out,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(WingetOutcome::Unavailable(
                    "系统未安装 winget（应用安装程序）".to_string(),
                ));
            }
            Err(err) => {
                return Ok(WingetOutcome::Unavailable(format!(
                    "无法启动 winget：{err}"
                )));
            }
        };

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = format!("{stdout}\n{stderr}");
        if is_in_use_appx_error(&combined) {
            return Err(WorkbenchError::new(
                ErrorCode::ProcessRunning,
                "Windows AppX/winget 提示 Codex 应用资源仍被占用（0x80073D02），可能是 Codex 窗口或后台沙盒服务（CodexSandboxService）仍在运行。",
            ));
        }
        Ok(classify_winget_output(output.status.code(), &combined))
    }

    fn open_microsoft_store_page(&self, product_id: &str) -> Result<(), WorkbenchError> {
        use std::process::{Command, Stdio};
        let uri = format!("ms-windows-store://pdp/?productid={product_id}");
        Command::new("explorer.exe")
            .arg(&uri)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| WorkbenchError::from(e).context("打开 Microsoft Store 页面失败"))?;
        Ok(())
    }
}

#[cfg(not(windows))]
impl StoreUpgradeDriver for WindowsStoreUpgradeDriver {
    fn query_installed_store_codex(&self) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
        Ok(None)
    }

    fn install_msix_via_appx(&self, _msix_path: &Path) -> Result<(), WorkbenchError> {
        Err(WorkbenchError::precondition(
            "微软商店 MSIX 原地升级仅支持 Windows 系统。",
        ))
    }

    fn upgrade_via_winget(
        &self,
        _product_id: &str,
        _already_installed: bool,
    ) -> Result<WingetOutcome, WorkbenchError> {
        Ok(WingetOutcome::Unavailable(
            "winget 微软商店升级仅支持 Windows 系统".to_string(),
        ))
    }

    fn open_microsoft_store_page(&self, _product_id: &str) -> Result<(), WorkbenchError> {
        Err(WorkbenchError::precondition(
            "Microsoft Store 页面仅支持 Windows 系统。",
        ))
    }
}

impl OperationCoordinator {
    /// Hybrid Codex Desktop upgrade for Windows Microsoft Store:
    /// prefers the fast mirror `.msix` via `Add-AppxPackage` when newer, automatically falls back
    /// to `winget` (`msstore`) when the mirror package lags or fails, and falls back to Microsoft
    /// Store / portable install when `winget` is unavailable.
    pub fn upgrade_codex_msix_store(
        &self,
        options: &CodexStoreUpgradeOptions,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexStoreUpgradeResult, WorkbenchError> {
        let driver = WindowsStoreUpgradeDriver::new(self.shared_state.base_dir().join("downloads"));
        self.upgrade_codex_msix_store_with_driver(options, &driver, sig_verifier, probe)
    }

    pub fn upgrade_codex_msix_store_with_driver(
        &self,
        options: &CodexStoreUpgradeOptions,
        driver: &dyn StoreUpgradeDriver,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexStoreUpgradeResult, WorkbenchError> {
        let tx_id = next_tx_id("store-upgrade");
        let phase_guard =
            self.operation_tracker
                .enter("codex-store-upgrade", &tx_id, OperationPhase::Preparing);
        phase_guard.checkpoint()?;

        let product_id = validate_store_product_id(options.store_product_id.as_deref())?;

        let before = driver.query_installed_store_codex()?;
        let mut locale_options = CodexLocalizeOptions::default();
        if options.auto_relocalize && PackLocale::bundled().len() > 1 {
            if let Some(locale) = self
                .codex_config_path
                .as_deref()
                .and_then(|path| fs::read_to_string(path).ok())
                .and_then(|cfg| {
                    adapter_codex::read_current_locale_override(&cfg)
                        .ok()
                        .flatten()
                })
            {
                locale_options.locale = relocalization_locale(&locale);
            }
        }
        let before_version = before.as_ref().and_then(|pkg| {
            pkg.app_version
                .clone()
                .or_else(|| Some(pkg.package_version.clone()))
        });
        let before_pkg_version = before.as_ref().map(|pkg| pkg.package_version.clone());

        let local_comparable = match options.catalog_version.as_deref() {
            Some(v) if v.split('.').count() == 4 => before_pkg_version.as_deref(),
            _ => before.as_ref().and_then(|p| p.app_version.as_deref()),
        };
        let catalog_expects_newer = match (local_comparable, options.catalog_version.as_deref()) {
            (Some(local), Some(remote)) => !matches!(
                compare_dotted_versions(local, remote),
                Some(Ordering::Equal | Ordering::Greater)
            ),
            (None, Some(_)) => true,
            _ => before.is_none(),
        };

        let mut mirror_skipped_reason: Option<String> = None;
        let mut chosen_method: Option<CodexStoreUpgradeMethod> = None;
        let mut after: Option<InstalledStorePackage> = before.clone();

        // Read-only pre-inspection of the staged mirror `.msix` BEFORE prompting/closing a running
        // Codex app or launching `winget`: if the installed Store package is already equal to or
        // newer than both the downloaded `.msix` and the catalog version, short-circuit cleanly.
        let mut verified_newer_mirror: Option<(PathBuf, String, fs::File)> = None;
        let mut stale_mirror_pkg_version: Option<String> = None;

        if let Some(archive_path) = options.archive_path.as_deref() {
            phase_guard.transition(OperationPhase::Verifying)?;
            if fs_guard::is_symlink_or_reparse(archive_path)? || !archive_path.is_file() {
                mirror_skipped_reason =
                    Some("本地镜像安装包不存在或路径无效，已切换微软商店通道。".into());
            } else {
                let source_lock = crate::installer_trust::lock_installer(archive_path)?;
                if let Some(expected) = options
                    .expected_sha256
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let actual = file_sha256_hex(archive_path)?;
                    if !actual.eq_ignore_ascii_case(expected) {
                        return Err(WorkbenchError::new(
                            ErrorCode::IntegrityMismatch,
                            format!("镜像 MSIX 校验失败（期望 {}，实际 {}）。", expected, actual),
                        ));
                    }
                }
                match inspect_msix_manifest_identity(archive_path) {
                    Ok(identity)
                        if identity.name.eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME) =>
                    {
                        let mirror_is_stale =
                            before_pkg_version.as_deref().is_some_and(|installed| {
                                matches!(
                                    compare_dotted_versions(&identity.version, installed),
                                    Some(Ordering::Less | Ordering::Equal)
                                )
                            });
                        if mirror_is_stale {
                            stale_mirror_pkg_version = Some(identity.version);
                        } else {
                            verified_newer_mirror =
                                Some((archive_path.to_path_buf(), identity.version, source_lock));
                        }
                    }
                    Ok(other) => {
                        mirror_skipped_reason = Some(format!(
                            "镜像包应用标识为 {}（非 {}），已跳过并回退微软商店通道。",
                            other.name, CODEX_STORE_PACKAGE_NAME
                        ));
                    }
                    Err(err) => {
                        mirror_skipped_reason = Some(format!(
                            "镜像包无法按标准 MSIX 识别（{err}），已回退微软商店通道。"
                        ));
                    }
                }
            }
        }

        let already_up_to_date_skip_store = before.is_some()
            && verified_newer_mirror.is_none()
            && !catalog_expects_newer
            && (stale_mirror_pkg_version.is_some() || options.catalog_version.is_some());

        if already_up_to_date_skip_store {
            chosen_method = Some(CodexStoreUpgradeMethod::AlreadyUpToDate);
        } else {
            if let Some(ref stale_ver) = stale_mirror_pkg_version {
                let installed_ver = before_pkg_version.as_deref().unwrap_or("");
                mirror_skipped_reason = Some(format!(
                    "镜像源安装包内实际版本（{}）未高于当前微软商店版（{}），已自动回退微软商店通道。",
                    stale_ver, installed_ver
                ));
            }
            // Only require closing a running Codex app once we have confirmed a Store upgrade
            // (`Add-AppxPackage` or `winget`) actually needs to execute.
            let report = check_app_processes_for_target_with_probe(
                "codex",
                before.as_ref().map(|pkg| pkg.install_location.as_path()),
                None,
                probe,
            );
            if let Some(blocked) = report.into_blocking_error() {
                return Err(blocked);
            }
        }

        // Phase 1: Try verified newer mirror `.msix` in-place via `Add-AppxPackage`.
        if let Some((archive_path, identity_version, _source_lock)) = verified_newer_mirror {
            phase_guard.transition(OperationPhase::Committing)?;
            match driver.install_msix_via_appx(&archive_path) {
                Ok(()) => {
                    after = driver.query_installed_store_codex()?;
                    if !after.as_ref().is_some_and(|pkg| {
                        pkg.name.eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME)
                            && matches!(
                                compare_dotted_versions(&pkg.package_version, &identity_version),
                                Some(Ordering::Equal | Ordering::Greater)
                            )
                    }) {
                        return Err(WorkbenchError::precondition(
                            "部署命令已退出，但尚未检测到预期的 Codex 商店包版本。请重新扫描后再决定是否重试。",
                        ));
                    }
                    chosen_method = Some(CodexStoreUpgradeMethod::MirrorMsixAppx);
                }
                Err(err)
                    if matches!(
                        err.code,
                        ErrorCode::SignatureFailed | ErrorCode::IntegrityMismatch
                    ) =>
                {
                    return Err(err);
                }
                Err(err) if err.code == ErrorCode::ProcessRunning => {
                    let recheck = check_app_processes_for_target_with_probe(
                        "codex",
                        before.as_ref().map(|pkg| pkg.install_location.as_path()),
                        None,
                        probe,
                    );
                    if let Some(blocked) = recheck.into_blocking_error() {
                        return Err(blocked);
                    }
                    mirror_skipped_reason = Some(
                        "镜像 MSIX 原地安装被 Codex 后台系统服务（CodexSandboxService）占用，已自动切换微软商店通道。".into(),
                    );
                }
                Err(err) => {
                    mirror_skipped_reason = Some(format!(
                        "镜像 .msix 原地安装未通过（{}），已自动回退微软商店通道。",
                        err.message
                    ));
                }
            }
        }

        // Phase 2: Automatic fallback to `winget` (`msstore`, `9PLM9XGG6VKS`).
        let mut winget_failure_reason: Option<String> = None;
        if chosen_method.is_none() {
            // winget can deploy the package in the same invocation. Keep the commit guard
            // active when falling back after an AppX deployment attempt.
            phase_guard.transition(OperationPhase::Committing)?;
            let winget_outcome = match driver.upgrade_via_winget(&product_id, before.is_some()) {
                Ok(outcome) => outcome,
                Err(err) if err.code == ErrorCode::ProcessRunning => {
                    let recheck = check_app_processes_for_target_with_probe(
                        "codex",
                        before.as_ref().map(|pkg| pkg.install_location.as_path()),
                        None,
                        probe,
                    );
                    if let Some(blocked) = recheck.into_blocking_error() {
                        return Err(blocked);
                    }
                    WingetOutcome::Failed(
                        "Codex 后台系统服务（CodexSandboxService.OpenAI.Codex）正占用安装目录，普通权限无法停止该系统服务".into(),
                    )
                }
                Err(err) => return Err(err),
            };
            match winget_outcome {
                WingetOutcome::Upgraded => {
                    after = driver.query_installed_store_codex()?;
                    let bumped = match (
                        &before_pkg_version,
                        after.as_ref().map(|p| p.package_version.as_str()),
                    ) {
                        (None, Some(_)) => true,
                        (Some(prev), Some(next)) => {
                            matches!(compare_dotted_versions(next, prev), Some(Ordering::Greater))
                        }
                        _ => false,
                    };
                    if bumped {
                        chosen_method = Some(CodexStoreUpgradeMethod::WingetMsstore);
                    } else if catalog_expects_newer {
                        winget_failure_reason = Some(format!(
                            "winget 执行后版本号未变化（仍为 {}），未能自动拉取新版",
                            before_pkg_version.as_deref().unwrap_or("未知")
                        ));
                    } else {
                        chosen_method = Some(CodexStoreUpgradeMethod::AlreadyUpToDate);
                    }
                }
                WingetOutcome::AlreadyUpToDate => {
                    after = driver.query_installed_store_codex()?.or(before.clone());
                    if catalog_expects_newer {
                        winget_failure_reason = Some(format!(
                            "winget 未检测到高于 {} 的商店更新",
                            before_pkg_version.as_deref().unwrap_or("当前版本")
                        ));
                    } else {
                        chosen_method = Some(CodexStoreUpgradeMethod::AlreadyUpToDate);
                    }
                }
                WingetOutcome::Unavailable(reason) | WingetOutcome::Failed(reason) => {
                    winget_failure_reason = Some(reason);
                }
            }
        }

        // Phase 3: Fall back to portable archive install (if no Store exists at all) or open Store page.
        if chosen_method.is_none() {
            if before.is_none() {
                if let Some(archive_path) = options.archive_path.as_deref().filter(|p| p.is_file())
                {
                    let dest_root = self
                        .load_registered_portable_installations_checked()?
                        .into_iter()
                        .rev()
                        .find(|e| {
                            e.app.eq_ignore_ascii_case("codex")
                                && Path::new(&e.install_root).is_dir()
                        })
                        .map(|e| PathBuf::from(e.install_root))
                        .or_else(|| crate::coordinator::default_managed_app_dir("codex"))
                        .or_else(adapter_codex::default_codex_portable_dir)
                        .ok_or_else(|| {
                            WorkbenchError::precondition("无法解析默认 Codex 便携安装目录。")
                        })?;
                    let portable_opts = CodexArchiveInstallOptions {
                        expected_sha256: options.expected_sha256.clone(),
                        auto_relocalize: options.auto_relocalize,
                        locale_options: locale_options.clone(),
                        accept_unverified_upgrade: false,
                        ..Default::default()
                    };
                    drop(phase_guard);
                    let portable_res = self.install_or_update_codex_portable_from_archive(
                        archive_path,
                        &dest_root,
                        &portable_opts,
                        sig_verifier,
                        probe,
                    )?;
                    let summary = format!(
                        "当前系统无法使用微软商店/winget 原地安装，已回退为便携目录安装（v{}）。{}",
                        portable_res.detected_version, portable_res.relocalize_detail
                    );
                    return Ok(CodexStoreUpgradeResult {
                        method: CodexStoreUpgradeMethod::PortableFallback,
                        before_version,
                        after_version: Some(portable_res.detected_version),
                        before_package_version: before_pkg_version,
                        after_package_version: None,
                        store_install_root: None,
                        mirror_skipped_reason,
                        portable_synced: true,
                        portable_install_root: Some(portable_res.install_root),
                        relocalize_status: Some(portable_res.relocalize_status),
                        summary,
                    });
                }
            }

            if options.open_store_on_fallback
                && driver.open_microsoft_store_page(&product_id).is_ok()
            {
                let reason_note = winget_failure_reason
                    .as_deref()
                    .map(|r| format!("（winget 未完成：{r}）"))
                    .unwrap_or_default();
                let summary = format!(
                    "已为你打开 Microsoft Store 中的 Codex 页面，请点击「更新」完成升级{reason_note}；完成后点击右上角「重新扫描」即可。"
                );
                let _ = self.audit_store.try_push(AuditRecord {
                    timestamp: Utc::now().to_rfc3339(),
                    app: "codex".into(),
                    action: "codex-store-upgrade".into(),
                    root_id: None,
                    tx_id: Some(tx_id),
                    target_path: format!("ms-windows-store://pdp/?productid={product_id}"),
                    before_sha256: None,
                    after_sha256: None,
                    backup_path: None,
                    files: vec![],
                    note: summary.clone(),
                });
                return Ok(CodexStoreUpgradeResult {
                    method: CodexStoreUpgradeMethod::OpenedMsstore,
                    before_version: before_version.clone(),
                    after_version: before_version,
                    before_package_version: before_pkg_version,
                    after_package_version: after.as_ref().map(|p| p.package_version.clone()),
                    store_install_root: after
                        .as_ref()
                        .map(|p| p.install_location.display().to_string()),
                    mirror_skipped_reason,
                    portable_synced: false,
                    portable_install_root: None,
                    relocalize_status: None,
                    summary,
                });
            }

            let detail = match (
                mirror_skipped_reason.as_deref(),
                winget_failure_reason.as_deref(),
            ) {
                (Some(m), Some(w)) => format!("{m} 同时 winget 升级失败：{w}"),
                (None, Some(w)) => format!("winget 升级微软商店版失败：{w}"),
                (Some(m), None) => m.to_string(),
                (None, None) => {
                    "未能完成微软商店版 Codex 升级，请尝试在 Microsoft Store 中手动更新。"
                        .to_string()
                }
            };
            return Err(WorkbenchError::precondition(detail));
        }

        let method = chosen_method.unwrap();
        let after_version = after.as_ref().and_then(|pkg| {
            pkg.app_version
                .clone()
                .or_else(|| Some(pkg.package_version.clone()))
        });
        let after_pkg_version = after.as_ref().map(|pkg| pkg.package_version.clone());
        let store_install_root = after
            .as_ref()
            .map(|pkg| pkg.install_location.display().to_string());

        // Phase 4: If the user already has a registered portable copy AND Store now has a valid
        // installation (either just upgraded or newer than the portable copy), sync the portable
        // copy atomically so both Store and portable copies stay on the exact same version.
        let mut portable_synced = false;
        let mut portable_install_root: Option<String> = None;
        let mut relocalize_status: Option<RelocalizeHandoffStatus> = None;
        let mut portable_sync_note: Option<String> = None;

        if options.sync_portable_if_present {
            if let Some(ref store_pkg) = after {
                if let Some(existing_portable) = self
                    .load_registered_portable_installations_checked()?
                    .into_iter()
                    .rev()
                    .find(|e| {
                        e.app.eq_ignore_ascii_case("codex") && Path::new(&e.install_root).is_dir()
                    })
                {
                    let portable_root = PathBuf::from(&existing_portable.install_root);
                    let portable_ver = detect_codex_app_version_in_root(&portable_root);
                    let needs_sync =
                        match (portable_ver.as_deref(), store_pkg.app_version.as_deref()) {
                            (Some(pv), Some(sv)) => {
                                matches!(compare_dotted_versions(pv, sv), Some(Ordering::Less))
                            }
                            _ => false,
                        };

                    if needs_sync {
                        let portable_target_before = InstallTargetFiles {
                            app: "codex".into(),
                            install_root: portable_root.clone(),
                            primary_asar: PathBuf::from(&existing_portable.primary_asar),
                            secondary_asar: None,
                            exe_path: existing_portable.exe_path.as_ref().map(PathBuf::from),
                            explicit_app_version: None,
                        };
                        let language = self.handoff_language(&portable_target_before, sig_verifier);

                        let _ = self
                            .path_guard
                            .register_read_only_root("codex", &store_pkg.install_location);
                        match self.sync_codex_portable_from_store_root(
                            &store_pkg.install_location,
                            &portable_root,
                            probe,
                        ) {
                            Ok(sync_report) => {
                                portable_synced = true;
                                portable_install_root = Some(sync_report.dest_root.clone());
                                if let Some((locale, patch_config)) =
                                    language.filter(|_| options.auto_relocalize)
                                {
                                    locale_options.locale = locale;
                                    locale_options.patch_config_toml = patch_config;
                                    let synced_target = InstallTargetFiles {
                                        app: "codex".into(),
                                        install_root: PathBuf::from(&sync_report.dest_root),
                                        primary_asar: PathBuf::from(&sync_report.asar_path),
                                        secondary_asar: None,
                                        exe_path: sync_report.exe_path.map(PathBuf::from),
                                        explicit_app_version: None,
                                    };
                                    let loc_tx_id = next_tx_id("store-handoff-loc");
                                    match self.execute_guarded_codex_localize(
                                        &synced_target,
                                        &locale_options,
                                        &loc_tx_id,
                                        sig_verifier,
                                        probe,
                                    ) {
                                        Ok(result) => {
                                            relocalize_status =
                                                Some(RelocalizeHandoffStatus::Applied);
                                            portable_sync_note = Some(match result.language_notice() {
                                                Some(notice) => format!("便携副本已同步。{notice}"),
                                                None => "同时已同步更新本机既有便携副本并重新应用汉化增强。".into(),
                                            });
                                        }
                                        Err(err) => {
                                            if self
                                                .discover_pending(&synced_target.install_root)?
                                                .iter()
                                                .any(|j| j.state.is_unresolved())
                                            {
                                                return Err(err);
                                            }
                                            portable_sync_note = Some(format!(
                                                "便携版已同步，但自动汉化未完成，请检查后重试：{}",
                                                err.message
                                            ));
                                            mirror_skipped_reason = portable_sync_note.clone();
                                        }
                                    }
                                } else {
                                    portable_sync_note = Some(
                                        "同时已同步更新本机既有便携副本，保持两边版本一致。".into(),
                                    );
                                }
                            }
                            Err(err) => {
                                portable_sync_note =
                                    Some(format!("同步既有便携副本未完成：{}", err.message));
                                mirror_skipped_reason = portable_sync_note.clone();
                            }
                        }
                    }
                }
            }
        }

        let transition_text = match (&before_pkg_version, &after_pkg_version) {
            (Some(b), Some(a)) if b != a => format!("商店包 v{b} → v{a}"),
            (_, Some(a)) => format!("商店包 v{a}"),
            _ => "版本待确认".to_string(),
        };
        let app_version_note = after_version
            .as_deref()
            .filter(|app_v| after_pkg_version.as_deref() != Some(*app_v))
            .map(|app_v| format!("，应用内版本 {app_v}"))
            .unwrap_or_default();

        let mut summary = match method {
            CodexStoreUpgradeMethod::MirrorMsixAppx => {
                format!("已优先原地升级微软商店原版 Codex（{transition_text}{app_version_note}）。")
            }
            CodexStoreUpgradeMethod::WingetMsstore => {
                if mirror_skipped_reason.is_some() {
                    format!(
                        "已自动通过微软商店（winget）原地升级 Codex 原版（{transition_text}{app_version_note}）。"
                    )
                } else {
                    format!(
                        "已通过微软商店（winget）原地升级 Codex 原版（{transition_text}{app_version_note}）。"
                    )
                }
            }
            CodexStoreUpgradeMethod::AlreadyUpToDate => {
                if already_up_to_date_skip_store {
                    let downloaded_note = stale_mirror_pkg_version
                        .as_deref()
                        .map(|v| format!("，已下载安装包为 v{v}"))
                        .unwrap_or_default();
                    format!(
                        "当前微软商店原版 Codex 已是最新或更高版本（{transition_text}{app_version_note}{downloaded_note}），无需关闭应用或重复升级。"
                    )
                } else {
                    format!(
                        "微软商店原版 Codex 暂无更高版本（当前{transition_text}{app_version_note}）。"
                    )
                }
            }
            CodexStoreUpgradeMethod::OpenedMsstore | CodexStoreUpgradeMethod::PortableFallback => {
                unreachable!()
            }
        };
        if let Some(note) = portable_sync_note {
            summary.push_str(&note);
        }

        phase_guard.transition(OperationPhase::Finishing)?;
        let _ = self.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "codex".into(),
            action: "codex-store-upgrade".into(),
            root_id: None,
            tx_id: Some(tx_id),
            target_path: store_install_root
                .clone()
                .unwrap_or_else(|| format!("msstore:{product_id}")),
            before_sha256: None,
            after_sha256: options.expected_sha256.clone(),
            backup_path: None,
            files: vec![],
            note: summary.clone(),
        });

        Ok(CodexStoreUpgradeResult {
            method,
            before_version,
            after_version,
            before_package_version: before_pkg_version,
            after_package_version: after_pkg_version,
            store_install_root,
            mirror_skipped_reason,
            portable_synced,
            portable_install_root,
            relocalize_status,
            summary,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_store::AuditStore;
    use crate::path_guard::PathGuard;
    use crate::SharedStateRoot;
    use electron_state::ConservativeDefaultSignatureVerifier;
    use installer::build_zip_from_files;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[test]
    fn store_relocalization_preserves_only_bundled_locales() {
        for (configured, locale) in [
            ("zh-Hant", PackLocale::ZhTw),
            ("zh-TW", PackLocale::ZhTw),
            ("zh-HK", PackLocale::ZhHk),
            ("zh-CN", PackLocale::ZhCn),
            ("en-US", PackLocale::ZhCn),
        ] {
            let expected = if locale.is_bundled() {
                locale
            } else {
                PackLocale::ZhCn
            };
            assert_eq!(relocalization_locale(configured), expected);
        }
    }

    struct IdleProbe;
    impl ProcessProbe for IdleProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec![])
        }
    }

    struct RunningProbe;
    impl ProcessProbe for RunningProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec!["Codex.exe".into()])
        }
    }

    struct MockDriver {
        installed: Mutex<Option<InstalledStorePackage>>,
        next_after_appx: Option<InstalledStorePackage>,
        next_after_winget: Option<InstalledStorePackage>,
        appx_err: Option<String>,
        winget_result: WingetOutcome,
        appx_calls: Mutex<usize>,
        winget_calls: Mutex<usize>,
        store_open_calls: Mutex<usize>,
    }

    impl StoreUpgradeDriver for MockDriver {
        fn query_installed_store_codex(
            &self,
        ) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
            Ok(self.installed.lock().unwrap().clone())
        }
        fn install_msix_via_appx(&self, _msix_path: &Path) -> Result<(), WorkbenchError> {
            *self.appx_calls.lock().unwrap() += 1;
            if let Some(ref err) = self.appx_err {
                return Err(WorkbenchError::precondition(err.clone()));
            }
            if let Some(ref next) = self.next_after_appx {
                *self.installed.lock().unwrap() = Some(next.clone());
            }
            Ok(())
        }
        fn upgrade_via_winget(
            &self,
            _product_id: &str,
            _already_installed: bool,
        ) -> Result<WingetOutcome, WorkbenchError> {
            *self.winget_calls.lock().unwrap() += 1;
            if matches!(self.winget_result, WingetOutcome::Upgraded) {
                if let Some(ref next) = self.next_after_winget {
                    *self.installed.lock().unwrap() = Some(next.clone());
                }
            }
            Ok(self.winget_result.clone())
        }
        fn open_microsoft_store_page(&self, _product_id: &str) -> Result<(), WorkbenchError> {
            *self.store_open_calls.lock().unwrap() += 1;
            Ok(())
        }
    }

    fn make_msix_fixture(dir: &Path, version: &str) -> (PathBuf, String) {
        let mut files = BTreeMap::new();
        files.insert("[Content_Types].xml".into(), b"<Types/>".to_vec());
        files.insert(
            "AppxManifest.xml".into(),
            format!(
                r#"<?xml version="1.0"?><Package><Identity Name="OpenAI.Codex" Version="{version}" Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" /></Package>"#
            )
            .into_bytes(),
        );
        files.insert("AppxBlockMap.xml".into(), b"<BlockMap/>".to_vec());
        files.insert("AppxSignature.p7x".into(), b"sig".to_vec());
        let bytes = build_zip_from_files(&files).unwrap();
        let path = dir.join(format!("codex-{version}.msix"));
        fs::write(&path, &bytes).unwrap();
        let sha = file_sha256_hex(&path).unwrap();
        (path, sha)
    }

    fn make_coordinator(root: &Path) -> OperationCoordinator {
        OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            PathGuard::empty(),
            AuditStore::open(root.join("audit.jsonl")),
            crate::default_flavor_id(),
        )
    }

    #[test]
    fn cached_store_versions_are_bound_to_the_verified_package_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let (msix, sha) = make_msix_fixture(tmp.path(), "26.1209.2770.0");
        let driver = MockDriver {
            installed: Mutex::new(Some(InstalledStorePackage {
                name: CODEX_STORE_PACKAGE_NAME.into(),
                package_family_name: None,
                package_version: "26.1209.2770.0".into(),
                install_location: tmp.path().join("store"),
                app_version: Some("26.1209.22210".into()),
            })),
            next_after_appx: None,
            next_after_winget: None,
            appx_err: None,
            winget_result: WingetOutcome::Unavailable("unused".into()),
            appx_calls: Mutex::new(0),
            winget_calls: Mutex::new(0),
            store_open_calls: Mutex::new(0),
        };

        assert_eq!(
            cached_codex_store_versions(&msix, &sha, &driver),
            Some(CodexStorePackageVersions {
                cached_package_version: "26.1209.2770.0".into(),
                installed_package_version: Some("26.1209.2770.0".into()),
                installed_app_version: Some("26.1209.22210".into()),
            })
        );
        assert!(cached_codex_store_versions(&msix, &"0".repeat(64), &driver).is_none());
        *driver.installed.lock().unwrap() = None;
        let candidate = cached_codex_store_versions(&msix, &sha, &driver).unwrap();
        assert_eq!(candidate.cached_package_version, "26.1209.2770.0");
        assert_eq!(candidate.installed_package_version, None);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
        assert_eq!(*driver.winget_calls.lock().unwrap(), 0);
    }

    #[test]
    fn stale_mirror_msix_automatically_falls_back_to_winget_store_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let (stale_msix, sha) = make_msix_fixture(tmp.path(), "26.1201.5006.0");

        let driver = MockDriver {
            installed: Mutex::new(Some(InstalledStorePackage {
                name: "OpenAI.Codex".into(),
                package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                package_version: "26.1201.5006.0".into(),
                install_location: tmp.path().join("store-old"),
                app_version: Some("26.1201.41126".into()),
            })),
            next_after_appx: None,
            next_after_winget: Some(InstalledStorePackage {
                name: "OpenAI.Codex".into(),
                package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                package_version: "26.1209.2433.0".into(),
                install_location: tmp.path().join("store-new"),
                app_version: Some("26.1209.21633".into()),
            }),
            appx_err: None,
            winget_result: WingetOutcome::Upgraded,
            appx_calls: Mutex::new(0),
            winget_calls: Mutex::new(0),
            store_open_calls: Mutex::new(0),
        };

        let opts = CodexStoreUpgradeOptions {
            archive_path: Some(stale_msix),
            expected_sha256: Some(sha),
            catalog_version: Some("26.1209.21055".into()),
            sync_portable_if_present: false,
            ..Default::default()
        };
        let res = coord
            .upgrade_codex_msix_store_with_driver(
                &opts,
                &driver,
                &ConservativeDefaultSignatureVerifier,
                &IdleProbe,
            )
            .expect("stale mirror must fall back to winget seamlessly");

        assert_eq!(res.method, CodexStoreUpgradeMethod::WingetMsstore);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
        assert_eq!(*driver.winget_calls.lock().unwrap(), 1);
        assert_eq!(res.before_version.as_deref(), Some("26.1201.41126"));
        assert_eq!(res.after_version.as_deref(), Some("26.1209.21633"));
        assert!(res.mirror_skipped_reason.is_some());
    }

    #[test]
    fn newer_mirror_msix_upgrades_store_in_place_without_calling_winget() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let (new_msix, sha) = make_msix_fixture(tmp.path(), "26.1209.2433.0");

        let driver = MockDriver {
            installed: Mutex::new(Some(InstalledStorePackage {
                name: "OpenAI.Codex".into(),
                package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                package_version: "26.1201.5006.0".into(),
                install_location: tmp.path().join("store-old"),
                app_version: Some("26.1201.41126".into()),
            })),
            next_after_appx: Some(InstalledStorePackage {
                name: "OpenAI.Codex".into(),
                package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                package_version: "26.1209.2433.0".into(),
                install_location: tmp.path().join("store-new"),
                app_version: Some("26.1209.21633".into()),
            }),
            next_after_winget: None,
            appx_err: None,
            winget_result: WingetOutcome::Unavailable("unused".into()),
            appx_calls: Mutex::new(0),
            winget_calls: Mutex::new(0),
            store_open_calls: Mutex::new(0),
        };

        let opts = CodexStoreUpgradeOptions {
            archive_path: Some(new_msix),
            expected_sha256: Some(sha),
            catalog_version: Some("26.1209.21633".into()),
            sync_portable_if_present: false,
            ..Default::default()
        };
        let res = coord
            .upgrade_codex_msix_store_with_driver(
                &opts,
                &driver,
                &ConservativeDefaultSignatureVerifier,
                &IdleProbe,
            )
            .expect("newer mirror msix must install via Add-AppxPackage directly");

        assert_eq!(res.method, CodexStoreUpgradeMethod::MirrorMsixAppx);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 1);
        assert_eq!(*driver.winget_calls.lock().unwrap(), 0);
        assert_eq!(res.after_version.as_deref(), Some("26.1209.21633"));
        assert!(res.summary.contains("微软商店原版 Codex"));
        assert!(res.summary.contains("v26.1201.5006.0 → v26.1209.2433.0"));
        assert!(res.summary.contains("应用内版本 26.1209.21633"));
    }

    #[test]
    fn failed_mirror_appx_install_falls_back_to_winget() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let (new_msix, sha) = make_msix_fixture(tmp.path(), "26.1209.2770.0");
        let installed = InstalledStorePackage {
            name: CODEX_STORE_PACKAGE_NAME.into(),
            package_family_name: None,
            package_version: "26.1209.2433.0".into(),
            install_location: tmp.path().join("store-old"),
            app_version: None,
        };
        let appx_error = "test AppX deployment failure";
        let driver = MockDriver {
            installed: Mutex::new(Some(installed.clone())),
            next_after_appx: None,
            next_after_winget: Some(InstalledStorePackage {
                package_version: "26.1209.2770.0".into(),
                install_location: tmp.path().join("store-new"),
                ..installed
            }),
            appx_err: Some(appx_error.into()),
            winget_result: WingetOutcome::Upgraded,
            appx_calls: Mutex::new(0),
            winget_calls: Mutex::new(0),
            store_open_calls: Mutex::new(0),
        };
        let options = CodexStoreUpgradeOptions {
            archive_path: Some(new_msix),
            expected_sha256: Some(sha),
            ..Default::default()
        };

        let result = coord
            .upgrade_codex_msix_store_with_driver(
                &options,
                &driver,
                &ConservativeDefaultSignatureVerifier,
                &IdleProbe,
            )
            .expect("winget must run after a failed AppX installation");

        assert_eq!(result.method, CodexStoreUpgradeMethod::WingetMsstore);
        assert_eq!(
            result.after_package_version.as_deref(),
            Some("26.1209.2770.0")
        );
        assert!(result.mirror_skipped_reason.unwrap().contains(appx_error));
        assert_eq!(*driver.appx_calls.lock().unwrap(), 1);
        assert_eq!(*driver.winget_calls.lock().unwrap(), 1);
        assert_eq!(coord.operation_snapshot().phase, OperationPhase::Idle);
    }

    #[test]
    fn running_codex_process_returns_process_running_error_before_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let driver = MockDriver {
            installed: Mutex::new(None),
            next_after_appx: None,
            next_after_winget: None,
            appx_err: None,
            winget_result: WingetOutcome::Upgraded,
            appx_calls: Mutex::new(0),
            winget_calls: Mutex::new(0),
            store_open_calls: Mutex::new(0),
        };
        let err = coord
            .upgrade_codex_msix_store_with_driver(
                &CodexStoreUpgradeOptions::default(),
                &driver,
                &ConservativeDefaultSignatureVerifier,
                &RunningProbe,
            )
            .expect_err("must block when Codex is running");
        assert_eq!(err.code, ErrorCode::ProcessRunning);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
        assert_eq!(*driver.winget_calls.lock().unwrap(), 0);
    }

    #[test]
    fn winget_failure_opens_microsoft_store_fallback_page() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let driver = MockDriver {
            installed: Mutex::new(Some(InstalledStorePackage {
                name: "OpenAI.Codex".into(),
                package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                package_version: "26.1201.5006.0".into(),
                install_location: tmp.path().join("store-old"),
                app_version: Some("26.1201.41126".into()),
            })),
            next_after_appx: None,
            next_after_winget: None,
            appx_err: None,
            winget_result: WingetOutcome::Failed("network timeout".into()),
            appx_calls: Mutex::new(0),
            winget_calls: Mutex::new(0),
            store_open_calls: Mutex::new(0),
        };
        let res = coord
            .upgrade_codex_msix_store_with_driver(
                &CodexStoreUpgradeOptions::default(),
                &driver,
                &ConservativeDefaultSignatureVerifier,
                &IdleProbe,
            )
            .expect("must fall back to opening Store page");
        assert_eq!(res.method, CodexStoreUpgradeMethod::OpenedMsstore);
        assert_eq!(*driver.store_open_calls.lock().unwrap(), 1);
    }

    #[test]
    fn winget_no_bump_when_catalog_expects_newer_falls_back_to_store_instead_of_false_up_to_date() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let driver = MockDriver {
            installed: Mutex::new(Some(InstalledStorePackage {
                name: "OpenAI.Codex".into(),
                package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                package_version: "26.1201.5006.0".into(),
                install_location: tmp.path().join("store-old"),
                app_version: Some("26.1201.41126".into()),
            })),
            next_after_appx: None,
            next_after_winget: None,
            appx_err: None,
            winget_result: WingetOutcome::AlreadyUpToDate,
            appx_calls: Mutex::new(0),
            winget_calls: Mutex::new(0),
            store_open_calls: Mutex::new(0),
        };
        let opts = CodexStoreUpgradeOptions {
            catalog_version: Some("26.1209.21055".into()),
            ..Default::default()
        };
        let res = coord
            .upgrade_codex_msix_store_with_driver(
                &opts,
                &driver,
                &ConservativeDefaultSignatureVerifier,
                &IdleProbe,
            )
            .expect("must fall back to Store page instead of falsely claiming up-to-date");
        assert_eq!(res.method, CodexStoreUpgradeMethod::OpenedMsstore);
        assert_eq!(*driver.store_open_calls.lock().unwrap(), 1);
    }

    #[test]
    fn validates_store_product_id_strictly() {
        assert_eq!(validate_store_product_id(None).unwrap(), "9PLM9XGG6VKS");
        assert_eq!(
            validate_store_product_id(Some("9plm9xgg6vks")).unwrap(),
            "9PLM9XGG6VKS"
        );
        assert!(validate_store_product_id(Some("9PLM9XGG6VKS;calc")).is_err());
        assert!(validate_store_product_id(Some("short")).is_err());
    }

    #[test]
    fn appx_in_use_from_packaged_service_without_user_gui_falls_back_to_winget() {
        struct ServiceInUseDriver {
            installed: Mutex<Option<InstalledStorePackage>>,
            next_after_winget: InstalledStorePackage,
            winget_calls: Mutex<usize>,
        }
        impl StoreUpgradeDriver for ServiceInUseDriver {
            fn query_installed_store_codex(
                &self,
            ) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
                Ok(self.installed.lock().unwrap().clone())
            }
            fn install_msix_via_appx(&self, _msix_path: &Path) -> Result<(), WorkbenchError> {
                Err(WorkbenchError::new(
                    ErrorCode::ProcessRunning,
                    "0x80073D02 active packaged service",
                ))
            }
            fn upgrade_via_winget(
                &self,
                _product_id: &str,
                _already_installed: bool,
            ) -> Result<WingetOutcome, WorkbenchError> {
                *self.winget_calls.lock().unwrap() += 1;
                *self.installed.lock().unwrap() = Some(self.next_after_winget.clone());
                Ok(WingetOutcome::Upgraded)
            }
            fn open_microsoft_store_page(&self, _product_id: &str) -> Result<(), WorkbenchError> {
                Ok(())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let (msix, sha) = make_msix_fixture(tmp.path(), "26.1209.4107.0");
        let driver = ServiceInUseDriver {
            installed: Mutex::new(Some(InstalledStorePackage {
                name: CODEX_STORE_PACKAGE_NAME.into(),
                package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                package_version: "26.1209.2770.0".into(),
                install_location: tmp.path().join("store-old"),
                app_version: Some("26.1209.22210".into()),
            })),
            next_after_winget: InstalledStorePackage {
                name: CODEX_STORE_PACKAGE_NAME.into(),
                package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                package_version: "26.1209.4107.0".into(),
                install_location: tmp.path().join("store-new"),
                app_version: Some("26.1209.25000".into()),
            },
            winget_calls: Mutex::new(0),
        };
        let opts = CodexStoreUpgradeOptions {
            archive_path: Some(msix),
            expected_sha256: Some(sha),
            sync_portable_if_present: false,
            ..Default::default()
        };
        let res = coord
            .upgrade_codex_msix_store_with_driver(
                &opts,
                &driver,
                &ConservativeDefaultSignatureVerifier,
                &IdleProbe,
            )
            .expect("packaged service 0x80073D02 with no user GUI must fall back to winget");
        assert_eq!(res.method, CodexStoreUpgradeMethod::WingetMsstore);
        assert_eq!(*driver.winget_calls.lock().unwrap(), 1);
        assert!(res
            .mirror_skipped_reason
            .as_deref()
            .is_some_and(|s| s.contains("CodexSandboxService")));
    }

    #[test]
    fn appx_in_use_with_raced_user_codex_process_still_returns_process_running() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        struct RaceProbe(AtomicUsize);
        impl ProcessProbe for RaceProbe {
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                if self.0.fetch_add(1, AtomicOrdering::SeqCst) == 0 {
                    Ok(vec![])
                } else {
                    Ok(vec!["Codex.exe".into()])
                }
            }
        }
        struct InUseDriver {
            installed: InstalledStorePackage,
            winget_calls: Mutex<usize>,
        }
        impl StoreUpgradeDriver for InUseDriver {
            fn query_installed_store_codex(
                &self,
            ) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
                Ok(Some(self.installed.clone()))
            }
            fn install_msix_via_appx(&self, _msix_path: &Path) -> Result<(), WorkbenchError> {
                Err(WorkbenchError::new(ErrorCode::ProcessRunning, "0x80073D02"))
            }
            fn upgrade_via_winget(
                &self,
                _product_id: &str,
                _already_installed: bool,
            ) -> Result<WingetOutcome, WorkbenchError> {
                *self.winget_calls.lock().unwrap() += 1;
                Ok(WingetOutcome::Upgraded)
            }
            fn open_microsoft_store_page(&self, _product_id: &str) -> Result<(), WorkbenchError> {
                Ok(())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let (msix, sha) = make_msix_fixture(tmp.path(), "26.1209.4107.0");
        let driver = InUseDriver {
            installed: InstalledStorePackage {
                name: CODEX_STORE_PACKAGE_NAME.into(),
                package_family_name: None,
                package_version: "26.1209.2770.0".into(),
                install_location: tmp.path().join("store-old"),
                app_version: None,
            },
            winget_calls: Mutex::new(0),
        };
        let opts = CodexStoreUpgradeOptions {
            archive_path: Some(msix),
            expected_sha256: Some(sha),
            sync_portable_if_present: false,
            ..Default::default()
        };
        let err = coord
            .upgrade_codex_msix_store_with_driver(
                &opts,
                &driver,
                &ConservativeDefaultSignatureVerifier,
                &RaceProbe(AtomicUsize::new(0)),
            )
            .expect_err("raced user Codex.exe must still return ProcessRunning");
        assert_eq!(err.code, ErrorCode::ProcessRunning);
        assert_eq!(*driver.winget_calls.lock().unwrap(), 0);
    }

    #[test]
    fn up_to_date_or_ahead_store_with_running_codex_skips_process_close_and_winget() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        for (mirror_pkg, catalog_ver) in [
            ("26.1209.4107.0", "26.1209.32027"), // equal
            ("26.1209.2770.0", "26.1209.22210"), // local is ahead of both mirror & catalog
        ] {
            let (msix, sha) = make_msix_fixture(tmp.path(), mirror_pkg);
            let driver = MockDriver {
                installed: Mutex::new(Some(InstalledStorePackage {
                    name: CODEX_STORE_PACKAGE_NAME.into(),
                    package_family_name: Some("OpenAI.Codex_2p2nqsd0c76g0".into()),
                    package_version: "26.1209.4107.0".into(),
                    install_location: tmp.path().join("store-current"),
                    app_version: Some("26.1209.32027".into()),
                })),
                next_after_appx: None,
                next_after_winget: None,
                appx_err: None,
                winget_result: WingetOutcome::Upgraded,
                appx_calls: Mutex::new(0),
                winget_calls: Mutex::new(0),
                store_open_calls: Mutex::new(0),
            };
            let opts = CodexStoreUpgradeOptions {
                archive_path: Some(msix),
                expected_sha256: Some(sha),
                catalog_version: Some(catalog_ver.into()),
                sync_portable_if_present: false,
                ..Default::default()
            };
            let res = coord
                .upgrade_codex_msix_store_with_driver(
                    &opts,
                    &driver,
                    &ConservativeDefaultSignatureVerifier,
                    &RunningProbe,
                )
                .expect(
                    "already up-to-date or ahead Store install must NOT ask to close running Codex",
                );
            assert_eq!(res.method, CodexStoreUpgradeMethod::AlreadyUpToDate);
            assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
            assert_eq!(*driver.winget_calls.lock().unwrap(), 0);
            assert_eq!(*driver.store_open_calls.lock().unwrap(), 0);
            assert!(res.mirror_skipped_reason.is_none());
            assert!(res.summary.contains("无需关闭应用"));
        }
    }
}
