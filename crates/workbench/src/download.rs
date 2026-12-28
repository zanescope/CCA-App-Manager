//! Fetch verified open software catalogs and download one artifact from a user-selected source.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use chrono::Utc;
use fs_guard::{is_symlink_or_reparse, metadata_is_link};
use installer::{
    download_verified_artifact_controlled, fetch_bounded_bytes_with_policy,
    fetch_bounded_bytes_with_redirects, verify_and_parse_manifest, AddressPolicy, CatalogAppEntry,
    CatalogAppKind, CatalogSource, CatalogTrustPolicy, DownloadOptions, DownloadedArtifact,
    InstallerKind,
};
use serde::{Deserialize, Serialize};
use tx_engine::{file_sha256_hex, is_sha256_hex, next_tx_id, AuditRecord, TargetLockGuard};
use url::Url;

use crate::store_upgrade::{
    cached_codex_store_versions, CodexStorePackageVersions, WindowsStoreUpgradeDriver,
};
use crate::{
    coordinator::OperationCoordinator,
    operation_guard::{OperationPhase, OperationPhaseGuard},
    ErrorCode, WorkbenchError,
};

const MAX_CATALOG_MANIFEST_BYTES: usize = 512 * 1024;
const CATALOG_FETCH_TIMEOUT_SECS: u64 = 20;

pub(crate) mod package_cache;
mod release_history;
mod route_history;
mod transfer;

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSourceInfo {
    pub kind: String,
    pub region_hint: Option<String>,
    pub priority: u32,
    pub host: String,
    pub url: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CatalogInstallActions {
    pub portable: bool,
    pub native: bool,
    pub store: bool,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogArtifactSummary {
    pub actions: CatalogInstallActions,
    pub id: String,
    pub kind: CatalogAppKind,
    pub platform: String,
    // Keep the original catalog key intact for v1 callers. Never derive
    // a payload version by truncating a package number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub package_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub package_format: Option<String>,
    pub version: String,
    pub installer_kind: InstallerKind,
    pub size_bytes: u64,
    pub sha256: String,
    pub release_notes_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub system_product_id: Option<String>,
    pub binary_name: Option<String>,
    pub sources: Vec<CatalogSourceInfo>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FetchedCatalogManifest {
    pub manifest_source: String,
    pub published_at: String,
    pub manifest_sha256: String,
    pub pinned: bool,
    pub raw_catalog: String,
    pub apps: Vec<CatalogArtifactSummary>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CachedCatalogArtifact {
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_store_versions: Option<CodexStorePackageVersions>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDownloadResult {
    pub actions: CatalogInstallActions,
    pub app_id: String,
    // Keep the original catalog key intact for v1 callers. Never derive
    // a payload version by truncating a package number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub package_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub package_format: Option<String>,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub msix_package_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub msix_app_version: Option<String>,
    pub platform: String,
    pub installer_kind: InstallerKind,
    pub verified_path: String,
    pub exported_path: Option<String>,
    pub file_name: String,
    pub source_url: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub resumed_from_bytes: u64,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NativeInstallStatus {
    Launched,
    Verified,
    Reconciled,
    Failed,
    Unconfirmed,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum InstallStepStatus {
    #[default]
    NotRequested,
    Completed,
    Failed,
}

#[derive(Debug, Default)]
pub(crate) struct PortableHandoff {
    pub sync: InstallStepStatus,
    pub localization: InstallStepStatus,
    pub note: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedInstallerLaunchResult {
    pub status: NativeInstallStatus,
    pub expected_version: String,
    pub observed_version: Option<String>,
    pub portable_sync: InstallStepStatus,
    pub relocalization: InstallStepStatus,
    pub app_id: String,
    pub file_name: String,
    pub target_path: String,
    pub sha256: String,
    pub launch_mode: String,
    pub exit_code: Option<i32>,
    pub waited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub portable_sync_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedInstallerFile {
    pub path: PathBuf,
    pub file_name: String,
    pub extension: &'static str,
    pub sha256: String,
}

pub fn validate_app_id_for_launch(app_id: &str) -> Result<String, WorkbenchError> {
    let trimmed = app_id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(WorkbenchError::precondition("无效的应用标识。"));
    }
    Ok(trimmed.to_string())
}

fn validate_single_download_filename(file_name: &str) -> Result<&str, WorkbenchError> {
    if file_name.is_empty()
        || file_name == "."
        || file_name == ".."
        || file_name.starts_with('.')
        || file_name.contains("..")
        || file_name.contains(['/', '\\', ':', '\0'])
        || !file_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(WorkbenchError::precondition("无效的下载文件名。"));
    }
    Ok(file_name)
}

fn validate_sha256_hex(expected_sha256: &str) -> Result<String, WorkbenchError> {
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if !is_sha256_hex(&expected) {
        return Err(WorkbenchError::precondition("无效的安装包 SHA-256 摘要。"));
    }
    Ok(expected)
}

pub fn allowed_installer_extension_for_platform(
    file_name: &str,
    target_os: &str,
) -> Option<&'static str> {
    let lower = file_name.to_ascii_lowercase();
    let allowed: &[&'static str] = match target_os {
        "windows" => &[".msixbundle", ".msix", ".exe", ".msi"],
        "macos" => &[".dmg", ".pkg"],
        "linux" => &[".deb", ".rpm"],
        _ => &[],
    };
    allowed.iter().copied().find(|ext| lower.ends_with(ext))
}

/// Re-verify that `file_name` is a single-segment non-symlink regular file contained inside the
/// non-symlink `downloads_dir` whose on-disk SHA-256 matches `expected_sha256` exactly.
pub fn validate_verified_download_file(
    downloads_dir: &Path,
    file_name: &str,
    expected_sha256: &str,
) -> Result<(PathBuf, String), WorkbenchError> {
    let clean_name = validate_single_download_filename(file_name)?;
    let expected = validate_sha256_hex(expected_sha256)?;
    tx_engine::checked_path(downloads_dir)?;
    if !downloads_dir.is_dir() || is_symlink_or_reparse(downloads_dir)? {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "系统下载目录不存在或为符号链接，已拒绝访问。",
        ));
    }
    let target = downloads_dir.join(clean_name);
    tx_engine::checked_path(&target)?;
    let meta = fs::symlink_metadata(&target).map_err(|_| {
        WorkbenchError::precondition("在下载目录中未找到该安装包文件（可能已被移动或删除）。")
    })?;
    if metadata_is_link(&meta) || !meta.is_file() {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "拒绝访问符号链接、重解析点或非普通文件。",
        ));
    }
    let canon_dir = downloads_dir
        .canonicalize()
        .map_err(|_| WorkbenchError::new(ErrorCode::UnsafePath, "无法规范化系统下载目录路径。"))?;
    let canon_target = target
        .canonicalize()
        .map_err(|_| WorkbenchError::new(ErrorCode::UnsafePath, "无法规范化安装包文件路径。"))?;
    if !canon_target.starts_with(&canon_dir) {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "目标文件路径越出系统下载目录，已拒绝访问。",
        ));
    }
    let actual = file_sha256_hex(&target)
        .map_err(|_| WorkbenchError::precondition("无法校验下载文件完整性。"))?;
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(WorkbenchError::precondition(
            "下载目录中的文件摘要与已校验结果不一致，已拒绝操作。",
        ));
    }
    Ok((target, actual))
}

/// Strictly gate in-app installer execution to SHA-256-verified regular installer files inside
/// `downloads_dir` matching the current OS installer extension allowlist.
pub fn validate_verified_installer_for_execution(
    downloads_dir: &Path,
    file_name: &str,
    expected_sha256: &str,
) -> Result<VerifiedInstallerFile, WorkbenchError> {
    let clean_name = validate_single_download_filename(file_name)?;
    let extension = allowed_installer_extension_for_platform(clean_name, std::env::consts::OS)
        .ok_or_else(|| {
            WorkbenchError::precondition(
                "当前系统不支持直接运行该类型的安装包，请点击「打开所在目录」手动查看，或使用便携导入功能。",
            )
        })?;
    let (path, sha256) =
        validate_verified_download_file(downloads_dir, clean_name, expected_sha256)?;
    Ok(VerifiedInstallerFile {
        path,
        file_name: clean_name.to_string(),
        extension,
        sha256,
    })
}

fn validate_mirror_prefix_with_policy(
    raw: &str,
    address_policy: AddressPolicy,
) -> Result<String, WorkbenchError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(WorkbenchError::precondition("镜像代理前缀不能为空。"));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(WorkbenchError::precondition(
            "镜像代理前缀不能包含空白或控制字符。",
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|_| WorkbenchError::precondition("镜像代理前缀必须是合法的 HTTPS 地址。"))?;
    address_policy
        .validate(&parsed)
        .map_err(|msg| WorkbenchError::precondition(format!("镜像代理前缀不受允许：{msg}")))?;
    let disallow_explicit_port = matches!(address_policy, AddressPolicy::PublicHttps);
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || (disallow_explicit_port && parsed.port().is_some())
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(WorkbenchError::precondition(
            "镜像代理前缀不能包含凭据、非标准端口、查询参数或锚点。",
        ));
    }
    let mut normalized = parsed.to_string();
    if !normalized.ends_with('/') {
        normalized.push('/');
    }
    Ok(normalized)
}

pub(crate) fn resolve_with_mirror_prefix_with_policy(
    target_url: &str,
    mirror_prefix: Option<&str>,
    address_policy: AddressPolicy,
) -> Result<String, WorkbenchError> {
    let trimmed_target = target_url.trim();
    let parsed_target = Url::parse(trimmed_target)
        .map_err(|_| WorkbenchError::precondition("目标地址必须是合法的公网 HTTPS URL。"))?;
    address_policy
        .validate(&parsed_target)
        .map_err(|msg| WorkbenchError::precondition(format!("目标地址不受允许：{msg}")))?;

    // The GitHub API only serves metadata here. Release mirrors accept the
    // asset URL, not the API URL. Keep this invariant for every caller.
    if parsed_target.host_str() == Some("api.github.com") {
        return Ok(trimmed_target.to_string());
    }
    let Some(raw_prefix) = mirror_prefix.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(trimmed_target.to_string());
    };
    let prefix = validate_mirror_prefix_with_policy(raw_prefix, address_policy)?;
    if trimmed_target.starts_with(&prefix) {
        return Ok(trimmed_target.to_string());
    }
    let combined = format!("{prefix}{trimmed_target}");
    let parsed_combined = Url::parse(&combined)
        .map_err(|_| WorkbenchError::precondition("拼接镜像代理后的下载地址无效。"))?;
    address_policy
        .validate(&parsed_combined)
        .map_err(|msg| WorkbenchError::precondition(format!("镜像代理目标地址不受允许：{msg}")))?;
    Ok(combined)
}

pub(crate) fn is_github_hosted_url(raw: &str) -> bool {
    Url::parse(raw.trim()).is_ok_and(|u| {
        u.scheme() == "https"
            && matches!(
                u.host_str().map(str::to_ascii_lowercase).as_deref(),
                Some(
                    "github.com"
                        | "raw.githubusercontent.com"
                        | "objects.githubusercontent.com"
                        | "release-assets.githubusercontent.com"
                        | "github-releases.githubusercontent.com"
                )
            )
    })
}

pub(crate) fn is_github_release_asset(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.port().is_none()
            && matches!(
                url.path_segments().into_iter().flatten().collect::<Vec<_>>().as_slice(),
                [owner, repo, "releases", "download", tag, name]
                    if [owner, repo, tag, name].iter().all(|part| !part.is_empty())
            )
    })
}

pub(crate) fn mirror_allowed_redirect_hosts(mirror_prefix: &str) -> Vec<String> {
    let mut hosts = vec![
        "github.com".to_string(),
        "raw.githubusercontent.com".to_string(),
        "objects.githubusercontent.com".to_string(),
        "release-assets.githubusercontent.com".to_string(),
        "github-releases.githubusercontent.com".to_string(),
    ];
    if let Ok(parsed) = Url::parse(mirror_prefix.trim()) {
        if let Some(host) = parsed.host_str() {
            let clean = host.trim_end_matches('.');
            if !clean.is_empty() {
                hosts.push(clean.to_string());
                if clean.contains('.') {
                    hosts.push(format!("*.{clean}"));
                }
            }
        }
    }
    hosts
}

pub(crate) fn resolve_with_mirror_prefix(
    target_url: &str,
    mirror_prefix: Option<&str>,
) -> Result<String, WorkbenchError> {
    resolve_with_mirror_prefix_with_policy(target_url, mirror_prefix, AddressPolicy::PublicHttps)
}

fn sanitize_filename_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let collapsed = cleaned.trim_matches(['.', '-']);
    if collapsed.is_empty() {
        "artifact".into()
    } else {
        collapsed.replace("..", "-")
    }
}

#[cfg(test)]
mod artifact_format_tests;

// GitCode's release API names the attachment before a final /download.
// Other opaque endpoints must not derive an executable suffix from a
// directory, query string or an unrelated path on the same host.
fn artifact_source_name(url: &Url) -> Option<&str> {
    let last = url.path_segments()?.next_back()?;
    if last != "download" {
        return Some(last);
    }
    if url.scheme() != "https"
        || url.host_str() != Some("api.gitcode.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let parts: Vec<_> = url.path_segments()?.take(11).collect();
    let ["api", "v5", "repos", owner, repo, "releases", tag, "attach_files", file, "download"] =
        parts.as_slice()
    else {
        return None;
    };
    [owner, repo, tag, file]
        .iter()
        .all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.contains("..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        .then_some(*file)
}

pub(crate) fn infer_artifact_extension(
    source_url: &str,
    installer_kind: InstallerKind,
    platform: &str,
) -> &'static str {
    if let Ok(url) = Url::parse(source_url) {
        if let Some(last) = artifact_source_name(&url) {
            let lower = last.to_ascii_lowercase();
            for ext in [
                ".tar.gz",
                ".msixbundle",
                ".msix",
                ".zip",
                ".exe",
                ".msi",
                ".dmg",
                ".deb",
                ".rpm",
                ".appimage",
                ".tgz",
                ".pkg",
            ] {
                if lower.ends_with(ext) {
                    return if ext == ".appimage" { ".AppImage" } else { ext };
                }
            }
        }
    }
    match installer_kind {
        InstallerKind::PortableZip => ".zip",
        InstallerKind::CliBinary => {
            if platform.starts_with("windows") {
                ".exe"
            } else {
                ".bin"
            }
        }
        InstallerKind::NativeInstaller => {
            if platform.starts_with("windows") {
                ".exe"
            } else if platform.starts_with("macos") {
                // Opaque download routes can serve a ZIP as well as a DMG or
                // PKG. Never manufacture a launchable suffix on macOS.
                ".bin"
            } else {
                ".AppImage"
            }
        }
    }
}

fn build_export_filename(
    app_id: &str,
    version: Option<&str>,
    platform: &str,
    extension: &str,
) -> String {
    let version_suffix = version
        .map(|value| format!("-{}", sanitize_filename_segment(value)))
        .unwrap_or_default();
    format!(
        "{}{version_suffix}-{}{}",
        sanitize_filename_segment(app_id),
        sanitize_filename_segment(platform),
        extension
    )
}

fn split_stem_ext(filename: &str) -> (&str, &str) {
    if let Some(stem) = filename.strip_suffix(".tar.gz") {
        return (stem, ".tar.gz");
    }
    if let Some((stem, ext)) = filename.rsplit_once('.') {
        let dot_pos = stem.len();
        if !stem.is_empty() && !ext.is_empty() {
            return (&filename[..dot_pos], &filename[dot_pos..]);
        }
    }
    (filename, "")
}

pub(crate) fn export_verified_to_downloads(
    verified_src: &Path,
    downloads_dir: &Path,
    preferred_name: &str,
    expected_sha256: &str,
) -> Result<(String, PathBuf), WorkbenchError> {
    let preferred_name = validate_single_download_filename(preferred_name)?;
    tx_engine::checked_path(verified_src)?;
    tx_engine::checked_path(downloads_dir)?;
    if !downloads_dir.exists() {
        fs::create_dir_all(downloads_dir)?;
    }
    tx_engine::checked_path(downloads_dir)?;
    if is_symlink_or_reparse(downloads_dir)? || !downloads_dir.is_dir() {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "系统下载目录为符号链接或无效目录，已跳过导出。",
        ));
    }

    // Open first so a missing cache file leaves no empty export behind.
    let mut src = fs::File::open(verified_src)?;
    let size = src.metadata()?.len();
    let (stem, ext) = split_stem_ext(preferred_name);
    for attempt in 1..=200u32 {
        let candidate_name = if attempt == 1 {
            preferred_name.to_string()
        } else {
            format!("{stem}-{attempt}{ext}")
        };
        let target = downloads_dir.join(&candidate_name);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if !fs_guard::is_redirect(&target, &meta)?
                && meta.is_file()
                && meta.len() == size
                && file_sha256_hex(&target)
                    .is_ok_and(|sha| sha.eq_ignore_ascii_case(expected_sha256))
            {
                return Ok((candidate_name, target));
            }
            continue;
        }
        tx_engine::checked_path(&target)?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut dst) => {
                if let Err(err) = io::copy(&mut src, &mut dst).and_then(|_| dst.sync_all()) {
                    drop(dst);
                    let _ = fs::remove_file(&target);
                    return Err(err.into());
                }
                return Ok((candidate_name, target));
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }

    Err(WorkbenchError::precondition(
        "下载目录中存在过多同名安装包，请清理后重试。",
    ))
}

// v1 labels may be checked against the real package after download.
// New explicit declarations must also agree with both inspected identities.
fn check_package_metadata(
    declared: Option<&installer::manifest::CatalogPackageMetadata>,
    package: Option<&str>,
    app: Option<&str>,
) -> Result<(), WorkbenchError> {
    let Some(meta) = declared else { return Ok(()) };
    if meta.package_format.as_deref() == Some("msix") && package.is_none()
        || package.is_some() && meta.package_format.as_deref().is_some_and(|f| f != "msix")
        || meta
            .package_version
            .as_deref()
            .is_some_and(|v| Some(v) != package)
        || (package.is_some() && meta.app_version.as_deref().is_some_and(|v| Some(v) != app))
    {
        return Err(WorkbenchError::new(
            ErrorCode::IntegrityMismatch,
            "安装包实测应用版本、MSIX 包版本或格式与目录声明不符，已停止导出。",
        ));
    }
    Ok(())
}

fn select_catalog_entry(
    entries: &[CatalogAppEntry],
    app_id: &str,
    version: &str,
    platform: &str,
) -> Result<CatalogAppEntry, WorkbenchError> {
    let mut matches = entries
        .iter()
        .filter(|a| a.id == app_id && a.version == version && a.platform == platform);
    let entry = matches
        .next()
        .ok_or_else(|| WorkbenchError::precondition("清单中没有所选应用、版本与平台。"))?;
    if matches.next().is_some() {
        return Err(WorkbenchError::precondition(
            "清单包含多个匹配所选应用、版本与平台的条目。",
        ));
    }
    Ok(entry.clone())
}

fn catalog_download_operation_kind(app_id: &str) -> String {
    let lower = app_id.trim().to_ascii_lowercase();
    let client = match lower.as_str() {
        "codex-cli" => Some("codex"),
        "claude-code" => Some("claude"),
        id => crate::installer_trust::desktop_client(id),
    };
    client.map_or_else(
        || "catalog-download".into(),
        |id| format!("catalog-download:{id}"),
    )
}

impl OperationCoordinator {
    /// Read the actual resumable length, or cancel only the partial file seen by the user.
    pub fn catalog_partial_bytes(
        &self,
        sha256: &str,
        clear_at: Option<u64>,
    ) -> Result<u64, WorkbenchError> {
        let id = validate_sha256_hex(sha256)?;
        let staging = self.shared_state.base_dir().join("downloads");
        let _lock = self.shared_state.try_acquire_lock(
            &staging.join(&id),
            &self.flavor_id,
            &id,
            "catalog-download",
        )?;
        let mut bytes = installer::downloader::partial_download_size(&staging, &id)?;
        // A pause can land after the last write and atomic rename. This is a
        // display hint only. The downloader rehashes .verified before reuse.
        if bytes == 0 {
            if let Ok(meta) = fs::symlink_metadata(staging.join(format!("{id}.verified"))) {
                if !metadata_is_link(&meta) && meta.is_file() {
                    bytes = meta.len();
                }
            }
        }
        if let Some(expected) = clear_at {
            if bytes != expected {
                return Err(WorkbenchError::precondition(
                    "下载进度已变化，请刷新后再清除。",
                ));
            }
            installer::downloader::discard_partial_download(&staging, &id)?;
            return Ok(0);
        }
        Ok(bytes)
    }

    /// Fetch and validate a remote `CatalogManifest` on request or after cache expiry.
    /// Uses ONLY the specified source (optionally via a user-selected HTTPS mirror prefix)
    /// without silent fallback to another host.
    pub async fn fetch_catalog_manifest(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: Option<&str>,
        mirror_prefix: Option<&str>,
    ) -> Result<FetchedCatalogManifest, WorkbenchError> {
        self.fetch_catalog_for_request(manifest_url, expected_manifest_sha256, mirror_prefix, true)
            .await
    }

    /// A runtime refresh only needs the signed pinned component. Desktop
    /// release history would make an unrelated network request to the API.
    pub async fn fetch_catalog_for_request(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: Option<&str>,
        mirror_prefix: Option<&str>,
        include_desktop_history: bool,
    ) -> Result<FetchedCatalogManifest, WorkbenchError> {
        let guard =
            self.operation_tracker
                .try_enter("catalog-fetch", "", OperationPhase::Preparing)?;
        let cleaned_pin = expected_manifest_sha256
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        if let Some(pin) = &cleaned_pin {
            if !is_sha256_hex(pin) {
                return Err(WorkbenchError::precondition(
                    "清单 SHA-256 钉扎摘要必须为 64 位十六进制字符。",
                ));
            }
        }
        let active_mirror = mirror_prefix.map(str::trim).filter(|s| !s.is_empty());
        let effective_url = resolve_with_mirror_prefix(manifest_url, active_mirror)?;
        guard.transition(OperationPhase::Downloading)?;
        let (bytes, provenance_url) = if let Some(prefix) = active_mirror {
            let redirect_hosts = mirror_allowed_redirect_hosts(prefix);
            fetch_bounded_bytes_with_redirects(
                &effective_url,
                MAX_CATALOG_MANIFEST_BYTES,
                CATALOG_FETCH_TIMEOUT_SECS,
                AddressPolicy::PublicHttps,
                &redirect_hosts,
                None,
                guard.token(),
            )
            .await?
        } else {
            fetch_bounded_bytes_with_policy(
                &effective_url,
                MAX_CATALOG_MANIFEST_BYTES,
                CATALOG_FETCH_TIMEOUT_SECS,
                AddressPolicy::PublicHttps,
                guard.token(),
            )
            .await?
        };
        guard.transition(OperationPhase::Verifying)?;
        let mut raw_catalog = String::from_utf8(bytes)
            .map_err(|_| WorkbenchError::precondition("远程软件清单不是有效的 UTF-8 JSON。"))?;
        let mut verified = verify_and_parse_manifest(
            raw_catalog.as_bytes(),
            &provenance_url,
            None,
            &CatalogTrustPolicy {
                expected_manifest_sha256: cleaned_pin.clone(),
                require_pinned_digest: cleaned_pin.is_some(),
            },
        )?;
        // Only the built-in, unpinned public mirror can be augmented. Preserve
        // signed, pinned and custom manifests byte-for-byte.
        if include_desktop_history
            && cleaned_pin.is_none()
            && release_history::is_public(manifest_url)
        {
            if let Some(expanded) =
                release_history::expand(&verified.manifest, &raw_catalog, mirror_prefix, &guard)
                    .await?
            {
                verified = verify_and_parse_manifest(
                    expanded.as_bytes(),
                    &provenance_url,
                    None,
                    &CatalogTrustPolicy::default(),
                )?;
                raw_catalog = expanded;
            }
        }
        self.catalog_evidence.remember_manifest(&verified)?;
        let apps = release_history::catalog_window(&verified)
            .into_iter()
            .map(|entry| {
                let declared = verified.package_metadata(entry);
                CatalogArtifactSummary {
                    app_version: declared.and_then(|m| m.app_version.clone()),
                    package_version: declared.and_then(|m| m.package_version.clone()),
                    package_format: declared.and_then(|m| m.package_format.clone()),
                    actions: crate::installer_trust::declared_actions(
                        entry,
                        &verified.provenance,
                        None,
                        declared,
                    ),
                    id: entry.id.clone(),
                    kind: entry.kind,
                    platform: entry.platform.clone(),
                    version: entry.version.clone(),
                    installer_kind: entry.installer_kind,
                    size_bytes: entry.size_bytes,
                    sha256: entry.sha256.to_ascii_lowercase(),
                    release_notes_url: entry.release_notes_url.clone(),
                    system_product_id: entry.system_product_id.clone(),
                    binary_name: entry.binary_name.clone(),
                    sources: entry
                        .sources
                        .iter()
                        .map(|src| {
                            let host = Url::parse(&src.url)
                                .ok()
                                .and_then(|u| u.host_str().map(String::from))
                                .unwrap_or_else(|| "unknown".into());
                            CatalogSourceInfo {
                                kind: src.kind.clone(),
                                region_hint: src.region_hint.clone(),
                                priority: src.priority,
                                host,
                                url: src.url.clone(),
                            }
                        })
                        .collect(),
                }
            })
            .collect::<Vec<_>>();

        self.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "catalog".into(),
            action: "fetch_catalog_manifest".into(),
            root_id: None,
            tx_id: Some(next_tx_id("catalog-fetch")),
            target_path: provenance_url.clone(),
            before_sha256: None,
            after_sha256: Some(verified.manifest_sha256.clone()),
            backup_path: None,
            note: format!(
                "已拉取软件清单（{} 条记录，{}）",
                apps.len(),
                if cleaned_pin.is_some() {
                    "已通过 SHA-256 钉扎校验"
                } else {
                    "未钉扎清单摘要，下载时仍强制校验安装包 SHA-256"
                }
            ),
            files: Vec::new(),
        })?;
        guard.transition(OperationPhase::Finishing)?;
        Ok(FetchedCatalogManifest {
            manifest_source: provenance_url,
            published_at: verified.manifest.published_at,
            manifest_sha256: verified.manifest_sha256,
            pinned: cleaned_pin.is_some(),
            raw_catalog,
            apps,
        })
    }

    pub async fn download_catalog_artifact(
        &self,
        catalog: &str,
        manifest_sha256: &str,
        app_id: &str,
        version: &str,
        platform: &str,
    ) -> Result<PathBuf, WorkbenchError> {
        let guard = self.operation_tracker.try_enter(
            catalog_download_operation_kind(app_id),
            "",
            OperationPhase::Preparing,
        )?;
        let catalog = self.catalog_evidence.recheck(catalog, manifest_sha256)?;
        let entry = select_catalog_entry(&catalog.manifest.apps, app_id, version, platform)?;
        let (artifact, _lock) = self
            .download_catalog_entry(&entry, &catalog.manifest.allowed_redirect_hosts, &guard)
            .await?;
        if let Some(declared) = catalog.package_metadata(&entry) {
            if entry.platform.starts_with("windows-")
                && crate::installer_trust::desktop_client(&entry.id) == Some("codex")
            {
                let package =
                    crate::store_upgrade::checked_package_version(&artifact.path, platform)?;
                let app = package
                    .as_ref()
                    .and_then(|_| crate::store_upgrade::archived_codex_app_version(&artifact.path));
                check_package_metadata(Some(declared), package.as_deref(), app.as_deref())?;
            }
        }
        Ok(artifact.path)
    }

    // Keep the slot locked in the caller until any export and evidence writes finish.
    pub(crate) async fn download_catalog_entry(
        &self,
        entry: &CatalogAppEntry,
        allowed_redirect_hosts: &[String],
        guard: &OperationPhaseGuard<'_>,
    ) -> Result<(DownloadedArtifact, TargetLockGuard), WorkbenchError> {
        self.download_entry_with_routes(entry, allowed_redirect_hosts, guard, None)
            .await
    }

    async fn download_entry_with_routes(
        &self,
        entry: &CatalogAppEntry,
        allowed_redirect_hosts: &[String],
        guard: &OperationPhaseGuard<'_>,
        routes: Option<transfer::Routes>,
    ) -> Result<(DownloadedArtifact, TargetLockGuard), WorkbenchError> {
        let id = entry.sha256.to_ascii_lowercase();
        let staging = self.shared_state.base_dir().join("downloads");
        // A content-addressed slot permits a later operation to resume a partial transfer.
        // Serialize writers across workbench instances as well as within this process.
        let lock = self.shared_state.try_acquire_lock(
            &staging.join(&id),
            &self.flavor_id,
            &id,
            "catalog-download",
        )?;
        let options = DownloadOptions {
            allowed_redirect_hosts: allowed_redirect_hosts
                .iter()
                .map(|host| {
                    url::Host::parse(host)
                        .map(|h| h.to_string())
                        .map_err(|e| WorkbenchError::precondition(e.to_string()))
                })
                .collect::<Result<_, _>>()?,
            ..DownloadOptions::default()
        };
        let cached_candidate = staging.join(format!("{id}.verified"));
        let started_as_cache = cached_candidate.is_file();
        guard.transition(if started_as_cache {
            OperationPhase::Verifying
        } else {
            OperationPhase::Downloading
        })?;
        let artifact = if let Some(routes) = routes {
            transfer::transfer(entry, &staging, &id, options, guard, routes).await?
        } else {
            download_verified_artifact_controlled(
                entry,
                &staging,
                &id,
                &options,
                guard.token(),
                &|received, total| {
                    if started_as_cache && total > 0 && received < total {
                        let _ = guard.transition(OperationPhase::Downloading);
                    }
                    guard.report_bytes(received, total);
                },
            )
            .await?
        };
        self.replacement_tickets.expire();
        self.manager_updates.expire();
        package_cache::touch(&self.shared_state, &self.flavor_id, &entry.id, &id)?;
        // A completed, verified content-addressed artifact remains reusable if cancellation
        // wins this last race; an interrupted operation never hands the path to its caller.
        guard.transition(OperationPhase::Finishing)?;
        Ok((artifact, lock))
    }

    /// Download one catalog artifact using ONLY the user-selected source (and optional mirror proxy),
    /// verify exact `sizeBytes` + `sha256`, and optionally stage a readable copy into `downloads_dir`.
    /// Never silently fails over to another source when the chosen source fails or times out.
    #[allow(clippy::too_many_arguments)]
    pub async fn download_and_stage_catalog_artifact(
        &self,
        catalog: &str,
        manifest_sha256: &str,
        app_id: &str,
        version: &str,
        platform: &str,
        selected_source_url: Option<&str>,
        mirror_prefix: Option<&str>,
        downloads_dir: Option<&Path>,
    ) -> Result<CatalogDownloadResult, WorkbenchError> {
        self.download_and_stage_with_routes(
            catalog,
            manifest_sha256,
            app_id,
            version,
            platform,
            selected_source_url,
            mirror_prefix,
            downloads_dir,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn download_and_stage_with_routes(
        &self,
        catalog: &str,
        manifest_sha256: &str,
        app_id: &str,
        version: &str,
        platform: &str,
        selected_source_url: Option<&str>,
        mirror_prefix: Option<&str>,
        downloads_dir: Option<&Path>,
        resume: Option<(bool, &[String])>,
    ) -> Result<CatalogDownloadResult, WorkbenchError> {
        let guard = self.operation_tracker.try_enter(
            catalog_download_operation_kind(app_id),
            "",
            OperationPhase::Preparing,
        )?;
        let parsed = self.catalog_evidence.recheck(catalog, manifest_sha256)?;
        let mut single_source_entry =
            select_catalog_entry(&parsed.manifest.apps, app_id, version, platform)?;
        let declared = parsed.package_metadata(&single_source_entry);

        let candidates = single_source_entry.sources.clone();
        let chosen_source: CatalogSource =
            match selected_source_url.map(str::trim).filter(|s| !s.is_empty()) {
                Some(url) => single_source_entry
                    .sources
                    .into_iter()
                    .find(|s| s.url == url)
                    .ok_or_else(|| {
                        WorkbenchError::precondition("所选下载源不在当前软件清单的条目中。")
                    })?,
                None => single_source_entry
                    .sources
                    .into_iter()
                    .min_by_key(|s| s.priority)
                    .ok_or_else(|| WorkbenchError::precondition("该条目缺少可用下载源。"))?,
            };
        let inferred_extension = infer_artifact_extension(
            &chosen_source.url,
            single_source_entry.installer_kind,
            &single_source_entry.platform,
        );
        single_source_entry.sources = vec![CatalogSource {
            url: resolve_with_mirror_prefix(&chosen_source.url, mirror_prefix)?,
            ..chosen_source
        }];
        let routes = resume.map(|(automatic, mirrors)| {
            transfer::Routes::new(
                single_source_entry.sources[0].clone(),
                candidates,
                automatic,
                mirrors,
            )
        });
        let (artifact, _lock) = self
            .download_entry_with_routes(
                &single_source_entry,
                &parsed.manifest.allowed_redirect_hosts,
                &guard,
                routes,
            )
            .await?;
        let is_codex_msix_candidate = single_source_entry.platform.starts_with("windows")
            && single_source_entry.kind == CatalogAppKind::Desktop
            && crate::installer_trust::desktop_client(&single_source_entry.id.to_ascii_lowercase())
                == Some("codex")
            && (single_source_entry.installer_kind == InstallerKind::NativeInstaller
                || single_source_entry.system_product_id.is_some()
                || inferred_extension == ".msix");
        let msix_package_version = if is_codex_msix_candidate {
            crate::store_upgrade::checked_package_version(
                &artifact.path,
                &single_source_entry.platform,
            )?
        } else {
            None
        };
        let msix_app_version = msix_package_version
            .as_ref()
            .and_then(|_| crate::store_upgrade::archived_codex_app_version(&artifact.path));
        if is_codex_msix_candidate {
            check_package_metadata(
                declared,
                msix_package_version.as_deref(),
                msix_app_version.as_deref(),
            )?;
        }
        let export_version = if is_codex_msix_candidate {
            msix_package_version.as_deref()
        } else {
            Some(single_source_entry.version.as_str())
        };
        let preferred_name = build_export_filename(
            &single_source_entry.id,
            export_version,
            &single_source_entry.platform,
            if msix_package_version.is_some() {
                ".msix"
            } else {
                inferred_extension
            },
        );
        let (file_name, exported_path) = match downloads_dir {
            Some(dir) => {
                let (name, path) = export_verified_to_downloads(
                    &artifact.path,
                    dir,
                    &preferred_name,
                    &artifact.sha256,
                )?;
                (name, Some(path.to_string_lossy().into_owned()))
            }
            None => (preferred_name, None),
        };
        if exported_path.is_some() && single_source_entry.kind == CatalogAppKind::Desktop {
            self.catalog_evidence.record_download(
                &file_name,
                &single_source_entry,
                parsed.provenance.clone(),
                declared.cloned(),
            )?;
        }
        // The downloader strips query/fragment tickets and labels cache hits "local-cache".
        let clean_source = artifact.source_url;
        let version_label = export_version
            .map(|version| format!(" v{version}"))
            .unwrap_or_default();
        self.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: single_source_entry.id.clone(),
            action: "download_catalog_artifact".into(),
            root_id: None,
            tx_id: Some(next_tx_id("catalog-download")),
            target_path: exported_path
                .clone()
                .unwrap_or_else(|| artifact.path.to_string_lossy().into_owned()),
            before_sha256: None,
            after_sha256: Some(artifact.sha256.clone()),
            backup_path: None,
            note: format!(
                "已校验 {}{version_label}（{} 字节，来源 {}）",
                single_source_entry.id, artifact.size_bytes, clean_source
            ),
            files: Vec::new(),
        })?;

        Ok(CatalogDownloadResult {
            actions: crate::installer_trust::declared_actions(
                &single_source_entry,
                &parsed.provenance,
                Some(&file_name),
                declared,
            ),
            app_version: msix_app_version
                .clone()
                .or_else(|| declared.and_then(|m| m.app_version.clone())),
            package_version: msix_package_version
                .clone()
                .or_else(|| declared.and_then(|m| m.package_version.clone())),
            package_format: if msix_package_version.is_some() {
                Some("msix".into())
            } else {
                declared.and_then(|m| m.package_format.clone())
            },
            app_id: single_source_entry.id,
            version: single_source_entry.version,
            msix_app_version,
            msix_package_version,
            platform: single_source_entry.platform,
            installer_kind: single_source_entry.installer_kind,
            verified_path: artifact.path.to_string_lossy().into_owned(),
            exported_path,
            file_name,
            source_url: clean_source,
            size_bytes: artifact.size_bytes,
            sha256: artifact.sha256,
            resumed_from_bytes: artifact.resumed_from_bytes,
        })
    }

    /// List locally staged artifacts without returning host paths or making network requests.
    /// Inspect and rehash only the selected Codex Store candidate for the version comparison.
    pub fn list_cached_catalog_artifacts(
        &self,
        codex_store_candidate_sha256: Option<&str>,
    ) -> Result<Vec<CachedCatalogArtifact>, WorkbenchError> {
        let staging = self.shared_state.base_dir().join("downloads");
        if !staging.is_dir() || is_symlink_or_reparse(&staging)? {
            return Ok(Vec::new());
        }
        let mut items = Vec::new();
        for entry in fs::read_dir(&staging)? {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let Some(hex) = name.strip_suffix(".verified") else {
                continue;
            };
            if !is_sha256_hex(hex) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if metadata_is_link(&meta) || !meta.is_file() {
                continue;
            }
            let codex_store_versions = if cfg!(windows)
                && codex_store_candidate_sha256.is_some_and(|sha| sha.eq_ignore_ascii_case(hex))
            {
                let driver = WindowsStoreUpgradeDriver;
                cached_codex_store_versions(&entry.path(), hex, &driver)
            } else {
                None
            };
            items.push(CachedCatalogArtifact {
                sha256: hex.to_ascii_lowercase(),
                size_bytes: meta.len(),
                codex_store_versions,
            });
        }
        items.sort_by(|a, b| a.sha256.cmp(&b.sha256));
        Ok(items)
    }

    pub fn record_verified_installer_launch(
        &self,
        result: &VerifiedInstallerLaunchResult,
    ) -> Result<(), WorkbenchError> {
        let outcome_text = match (&result.status, result.exit_code) {
            (NativeInstallStatus::Reconciled, _) => {
                "已核实上次安装结果，未再次运行安装程序".to_string()
            }
            (NativeInstallStatus::Launched, _) => "已移交系统安装程序运行".to_string(),
            (_, Some(0)) => "安装程序已正常退出（退出码 0）".to_string(),
            (_, Some(code)) => format!("安装程序已退出（退出码 {code}）"),
            (_, None) => "未取得安装程序退出码".to_string(),
        };
        let sync_suffix = result
            .portable_sync_note
            .as_deref()
            .map(|note| format!("；{note}"))
            .unwrap_or_default();
        self.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: result.app_id.clone(),
            action: "launch_verified_installer".into(),
            root_id: None,
            tx_id: Some(next_tx_id("installer-launch")),
            target_path: result.target_path.clone(),
            before_sha256: None,
            after_sha256: Some(result.sha256.clone()),
            backup_path: None,
            note: format!(
                "已启动经 SHA-256 校验的安装程序 {}（模式：{}，{}）{}",
                result.file_name, result.launch_mode, outcome_text, sync_suffix
            ),
            files: Vec::new(),
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};
    use std::{fs, sync::Arc};

    #[test]
    fn download_progress_labels_only_match_known_app_ids() {
        for (id, kind) in [
            ("Codex-Desktop", "catalog-download:codex"),
            ("claude-code", "catalog-download:claude"),
            ("antigravity", "catalog-download:antigravity"),
            ("third-party-codex-tool", "catalog-download"),
        ] {
            assert_eq!(catalog_download_operation_kind(id), kind);
        }
    }

    #[test]
    fn restored_progress_is_locked_and_clears_only_the_observed_partial_file() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let staging = state.join("downloads");
        fs::create_dir_all(&staging).unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(state),
            PathGuard::empty(),
            AuditStore::open(root.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let id = "ab".repeat(32);
        assert!(coord.catalog_partial_bytes("../file", Some(0)).is_err());
        assert_eq!(coord.catalog_partial_bytes(&id, None).unwrap(), 0);
        let part = staging.join(format!("{id}.part"));
        fs::write(&part, b"progress").unwrap();
        assert_eq!(
            coord
                .catalog_partial_bytes(&id.to_uppercase(), None)
                .unwrap(),
            8
        );
        let lock = coord
            .shared_state
            .try_acquire_lock(
                &staging.join(&id),
                &coord.flavor_id,
                &id,
                "catalog-download",
            )
            .unwrap();
        assert!(coord.catalog_partial_bytes(&id, Some(8)).is_err());
        drop(lock);
        assert!(coord.catalog_partial_bytes(&id, Some(7)).is_err());
        assert_eq!(fs::read(&part).unwrap(), b"progress");
        assert_eq!(coord.catalog_partial_bytes(&id, Some(8)).unwrap(), 0);
        assert!(!part.exists());
        let verified = staging.join(format!("{id}.verified"));
        fs::write(&verified, b"complete").unwrap();
        assert_eq!(coord.catalog_partial_bytes(&id, None).unwrap(), 8);
        assert_eq!(coord.catalog_partial_bytes(&id, Some(8)).unwrap(), 0);
        assert!(verified.exists());
    }

    #[test]
    fn redirected_download_parent_cannot_export_or_launch() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let real = base.join("external");
        let alias = base.join("alias");
        fs::create_dir_all(real.join("Downloads")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J", "alias", "external"])
            .current_dir(&base)
            .status()
            .unwrap()
            .success());
        let source = base.join("fixture.verified");
        fs::write(&source, b"verified").unwrap();
        let sha = tx_engine::sha256_hex(b"verified");
        fs::write(real.join("Downloads/app.exe"), b"verified").unwrap();
        assert!(
            validate_verified_download_file(&alias.join("Downloads"), "app.exe", &sha).is_err()
        );
        assert!(
            export_verified_to_downloads(&source, &alias.join("uncreated"), "app.exe", &sha)
                .is_err()
        );
        assert!(!real.join("uncreated").exists());
        assert!(
            export_verified_to_downloads(&source, &base.join("normal"), "../escape.exe", &sha)
                .is_err()
        );
        assert!(!base.join("escape.exe").exists());
    }

    #[test]
    fn missing_cache_file_leaves_no_empty_export() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.verified");
        assert!(
            export_verified_to_downloads(&missing, dir.path(), "app.exe", &"0".repeat(64)).is_err()
        );
        assert!(!dir.path().join("app.exe").exists());
    }

    #[tokio::test]
    async fn pinned_catalog_download_reuses_only_verified_content_and_rejects_stale_cancellation() {
        let root = std::env::temp_dir().join(format!("cca-catalog-{}", uuid::Uuid::new_v4()));
        let downloads = root.join("state/downloads");
        fs::create_dir_all(&downloads).unwrap();
        let artifact = b"portable fixture";
        let digest = tx_engine::sha256_hex(artifact);
        let catalog = serde_json::json!({
            "schemaVersion":1, "publishedAt":"2026-01-01", "apps":[{
                "id":"codex", "version":"1", "kind":"desktop", "platform":"windows-x64",
                "installerKind":"portable-zip", "sizeBytes":artifact.len(), "sha256":digest,
                "sources":[{"kind":"official","url":"https://downloads.example.invalid/app.zip"}]
            }]
        })
        .to_string();
        let pin = tx_engine::sha256_hex(catalog.as_bytes());
        let verified = downloads.join(format!("{digest}.verified"));
        fs::write(&verified, artifact).unwrap();
        let coord = Arc::new(OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            PathGuard::empty(),
            AuditStore::open(root.join("audit.jsonl")),
            crate::default_flavor_id(),
        ));
        let weak = Arc::downgrade(&coord);
        let old = Arc::new(std::sync::Mutex::new(String::new()));
        let remember = old.clone();
        coord.operation_tracker.set_progress_observer(move |p| {
            if p.phase == OperationPhase::Verifying && p.cancellable {
                *remember.lock().unwrap() = p.operation_id.clone();
                assert_eq!(
                    weak.upgrade()
                        .unwrap()
                        .operation_tracker
                        .cancel(&p.operation_id),
                    crate::CancelOutcome::Accepted
                );
            }
        });
        let run = || coord.download_catalog_artifact(&catalog, &pin, "codex", "1", "windows-x64");
        assert_eq!(run().await.unwrap_err().code, ErrorCode::OperationCancelled);
        let weak = Arc::downgrade(&coord);
        coord.operation_tracker.set_progress_observer(move |p| {
            if p.phase == OperationPhase::Verifying {
                assert_eq!(
                    weak.upgrade()
                        .unwrap()
                        .operation_tracker
                        .cancel(&old.lock().unwrap()),
                    crate::CancelOutcome::NotActive
                );
            }
        });
        assert_eq!(run().await.unwrap(), verified);
        assert!(coord
            .download_catalog_artifact(&catalog, &"0".repeat(64), "codex", "1", "windows-x64")
            .await
            .is_err());
        assert!(!coord.operation_snapshot().busy);
        fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test]
    async fn staged_catalog_download_exports_collision_safe_file_and_enforces_selected_source() {
        let root = std::env::temp_dir().join(format!("cca-catalog-stage-{}", uuid::Uuid::new_v4()));
        let state_downloads = root.join("state/downloads");
        let user_downloads = root.join("user-downloads");
        fs::create_dir_all(&state_downloads).unwrap();
        fs::create_dir_all(&user_downloads).unwrap();
        let artifact = b"claude installer bytes";
        let digest = tx_engine::sha256_hex(artifact);
        let catalog = serde_json::json!({
            "schemaVersion":1, "publishedAt":"2026-12-07T00:00:00Z", "apps":[{
                "id":"claude-desktop", "version":"1.2.0", "kind":"desktop", "platform":"windows-x64",
                "installerKind":"native-installer", "sizeBytes":artifact.len(), "sha256":digest,
                "sources":[
                    {"kind":"official","regionHint":"global","priority":1,"url":"https://official.example.invalid/Claude-Setup-x64.exe"},
                    {"kind":"mirror","regionHint":"cn","priority":2,"url":"https://mirror.example.invalid/Claude-Setup-x64.exe"}
                ]
            }]
        })
        .to_string();
        let pin = tx_engine::sha256_hex(catalog.as_bytes());
        fs::write(state_downloads.join(format!("{digest}.verified")), artifact).unwrap();
        // Pre-occupy the preferred name with different bytes -> export must use `-2.exe`!
        fs::write(
            user_downloads.join("claude-desktop-1.2.0-windows-x64.exe"),
            b"other user file",
        )
        .unwrap();

        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            PathGuard::empty(),
            AuditStore::open(root.join("audit.jsonl")),
            crate::default_flavor_id(),
        );

        // Rejects unknown source URL not present in manifest
        assert!(coord
            .download_and_stage_catalog_artifact(
                &catalog,
                &pin,
                "claude-desktop",
                "1.2.0",
                "windows-x64",
                Some("https://evil.example.invalid/Claude.exe"),
                None,
                Some(&user_downloads),
            )
            .await
            .is_err());

        // Succeeds with valid selected source and stages collision-safe `-2.exe`
        let res = coord
            .download_and_stage_catalog_artifact(
                &catalog,
                &pin,
                "claude-desktop",
                "1.2.0",
                "windows-x64",
                Some("https://mirror.example.invalid/Claude-Setup-x64.exe"),
                Some("https://proxy.example.invalid/"),
                Some(&user_downloads),
            )
            .await
            .unwrap();
        assert_eq!(res.file_name, "claude-desktop-1.2.0-windows-x64-2.exe");
        assert_eq!(res.source_url, "local-cache");
        assert_eq!(
            fs::read(user_downloads.join(&res.file_name)).unwrap(),
            artifact
        );
        // Existing unrelated user file remains untouched
        assert_eq!(
            fs::read(user_downloads.join("claude-desktop-1.2.0-windows-x64.exe")).unwrap(),
            b"other user file"
        );
        // Re-running reuses the existing matching SHA-256 export without creating `-3.exe`
        let res2 = coord
            .download_and_stage_catalog_artifact(
                &catalog,
                &pin,
                "claude-desktop",
                "1.2.0",
                "windows-x64",
                Some("https://mirror.example.invalid/Claude-Setup-x64.exe"),
                None,
                Some(&user_downloads),
            )
            .await
            .unwrap();
        assert_eq!(res2.file_name, "claude-desktop-1.2.0-windows-x64-2.exe");
        fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test]
    async fn declared_dual_versions_must_match_the_checked_package_before_export() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("state");
        let downloads = root.join("downloads");
        fs::create_dir_all(&downloads).unwrap();
        let mut files = std::collections::BTreeMap::new();
        files.insert("AppxManifest.xml".into(),br#"<Package><Identity Name="OpenAI.Codex" Version="26.1209.2770.0" ProcessorArchitecture="x64" /></Package>"#.to_vec());
        let (asar, _) = asar_core::fixture::AsarFixtureBuilder::new()
            .with_package_version("codex-desktop", "26.1209.32027")
            .build_bytes()
            .unwrap();
        files.insert("app/resources/app.asar".into(), asar);
        let archive = installer::build_zip_from_files(&files).unwrap();
        let digest = tx_engine::sha256_hex(&archive);
        fs::write(downloads.join(format!("{digest}.verified")), &archive).unwrap();
        let owner = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root),
            PathGuard::empty(),
            AuditStore::open(temp.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let out = temp.path().join("export");
        for (app, pkg, platform, valid) in [
            ("26.1209.32027", "26.1209.2770.0", "windows-arm64", false),
            ("26.1209.32028", "26.1209.2770.0", "windows-x64", false),
            ("26.1209.32027", "26.1209.2771.0", "windows-x64", false),
            ("26.1209.32027", "26.1209.2770.0", "windows-x64", true),
        ] {
            let catalog=serde_json::json!({
                "schemaVersion":1, "publishedAt":"2026-12-12T00:00:00Z", "apps":[{
                    "id":"codex-desktop","kind":"desktop","platform":platform,"installerKind":"native-installer",
                    "version":pkg,"appVersion":app,"packageVersion":pkg,"packageFormat":"msix",
                    "sizeBytes":archive.len(),"sha256":digest,
                    "sources":[{"kind":"official","url":"https://example.invalid/client.msix"}]
                }]
            }).to_string();
            let result = owner
                .download_and_stage_catalog_artifact(
                    &catalog,
                    &tx_engine::sha256_hex(catalog.as_bytes()),
                    "codex-desktop",
                    pkg,
                    platform,
                    None,
                    None,
                    Some(&out),
                )
                .await;
            if !valid {
                assert_eq!(result.unwrap_err().code, ErrorCode::IntegrityMismatch);
                assert!(!out.exists());
            } else {
                let dto = serde_json::to_value(result.unwrap()).unwrap();
                assert_eq!(dto["version"], pkg);
                assert_eq!(dto["appVersion"], app);
                assert_eq!(dto["packageVersion"], pkg);
                assert_eq!(dto["packageFormat"], "msix");
            }
        }
    }

    #[tokio::test]
    async fn verified_codex_msix_export_uses_its_manifest_version_and_extension() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let staging = state.join("downloads");
        fs::create_dir_all(&staging).unwrap();
        let archive = installer::build_zip_from_files(&std::collections::BTreeMap::from([(
            "AppxManifest.xml".to_owned(),
            br#"<Package><Identity Name="OpenAI.Codex" Version="26.1209.2770.0" /></Package>"#
                .to_vec(),
        )]))
        .unwrap();
        let digest = tx_engine::sha256_hex(&archive);
        fs::write(staging.join(format!("{digest}.verified")), &archive).unwrap();
        let catalog = serde_json::json!({
            "schemaVersion": 1, "publishedAt": "2026-12-12T00:00:00Z", "apps": [{
                "id": "codex-desktop", "version": "26.1209.32027", "kind": "desktop",
                "platform": "windows-x64", "installerKind": "native-installer",
                "sizeBytes": archive.len(), "sha256": digest,
                "sources": [{ "kind": "official", "url": "https://downloads.example.invalid/codex" }]
            }]
        }).to_string();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(state),
            PathGuard::empty(),
            AuditStore::open(temp.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let downloads = temp.path().join("export");
        let result = coordinator
            .download_and_stage_catalog_artifact(
                &catalog,
                &tx_engine::sha256_hex(catalog.as_bytes()),
                "codex-desktop",
                "26.1209.32027",
                "windows-x64",
                None,
                None,
                Some(&downloads),
            )
            .await
            .unwrap();
        assert_eq!(result.version, "26.1209.32027");
        assert_eq!(
            result.msix_package_version.as_deref(),
            Some("26.1209.2770.0")
        );
        assert_eq!(
            result.file_name,
            "codex-desktop-26.1209.2770.0-windows-x64.msix"
        );
        assert_eq!(fs::read(downloads.join(result.file_name)).unwrap(), archive);
    }

    #[test]
    fn mirror_prefix_rejects_http_loopback_and_credentials() {
        assert!(resolve_with_mirror_prefix(
            "https://github.com/example/app.zip",
            Some("http://mirror.example.invalid/")
        )
        .is_err());
        assert!(resolve_with_mirror_prefix(
            "https://github.com/example/app.zip",
            Some("https://127.0.0.1/")
        )
        .is_err());
        assert!(resolve_with_mirror_prefix(
            "https://github.com/example/app.zip",
            Some("https://user:pass@mirror.example.invalid/")
        )
        .is_err());
        assert!(resolve_with_mirror_prefix(
            "https://github.com/example/app.zip",
            Some("https://mirror.example.invalid:8443/")
        )
        .is_err());
        let ok = resolve_with_mirror_prefix(
            "https://github.com/example/app.zip",
            Some("https://mirror.example.invalid"),
        )
        .unwrap();
        assert_eq!(
            ok,
            "https://mirror.example.invalid/https://github.com/example/app.zip"
        );
        // Never double-prepend when target URL already begins with the exact mirror prefix
        let idempotent =
            resolve_with_mirror_prefix(&ok, Some("https://mirror.example.invalid/")).unwrap();
        assert_eq!(idempotent, ok);
    }

    #[test]
    fn export_filename_preserves_msix_and_example_catalog_passes_manifest_schema() {
        assert_eq!(
            build_export_filename(
                "codex-desktop",
                Some("26.1120.0"),
                "windows-x64",
                infer_artifact_extension(
                    "https://mirror.example.invalid/dl/codex-desktop/26.1120.0/Codex-win-x64.msix",
                    InstallerKind::NativeInstaller,
                    "windows-x64",
                ),
            ),
            "codex-desktop-26.1120.0-windows-x64.msix"
        );
        assert_eq!(
            build_export_filename(
                "claude-desktop",
                Some("1.2.0"),
                "windows-x64",
                infer_artifact_extension(
                    "https://mirror.example.invalid/dl/claude-desktop/1.2.0/Claude-win.msixbundle",
                    InstallerKind::NativeInstaller,
                    "windows-x64",
                ),
            ),
            "claude-desktop-1.2.0-windows-x64.msixbundle"
        );
        let example_bytes = include_bytes!("../../../catalog/catalog.example.json");
        let verified = verify_and_parse_manifest(
            example_bytes,
            "catalog.example.json",
            None,
            &CatalogTrustPolicy::default(),
        )
        .expect("catalog.example.json must stay strictly schema-valid");
        assert!(verified.manifest.apps.len() >= 3);
        assert!(verified
            .manifest
            .allowed_redirect_hosts
            .iter()
            .any(|h| h == "release-assets.githubusercontent.com"));
    }

    #[test]
    fn allowed_installer_extension_enforces_per_platform_allowlist() {
        assert_eq!(
            allowed_installer_extension_for_platform("Claude-1.0.exe", "windows"),
            Some(".exe")
        );
        assert_eq!(
            allowed_installer_extension_for_platform("Codex-26.1.msix", "windows"),
            Some(".msix")
        );
        assert_eq!(
            allowed_installer_extension_for_platform("App.msixbundle", "windows"),
            Some(".msixbundle")
        );
        assert_eq!(
            allowed_installer_extension_for_platform("App.msi", "windows"),
            Some(".msi")
        );
        for blocked in [
            "run.bat",
            "run.cmd",
            "script.ps1",
            "evil.vbs",
            "portable.zip",
            "archive.tar.gz",
            "installer.dmg",
            "readme.txt",
        ] {
            assert_eq!(
                allowed_installer_extension_for_platform(blocked, "windows"),
                None,
                "windows must reject {blocked}"
            );
        }
        assert_eq!(
            allowed_installer_extension_for_platform("Claude.dmg", "macos"),
            Some(".dmg")
        );
        assert_eq!(
            allowed_installer_extension_for_platform("Claude.pkg", "macos"),
            Some(".pkg")
        );
        assert_eq!(
            allowed_installer_extension_for_platform("Claude.exe", "macos"),
            None
        );
        assert_eq!(
            allowed_installer_extension_for_platform("Claude.deb", "linux"),
            Some(".deb")
        );
        assert_eq!(
            allowed_installer_extension_for_platform("Claude.rpm", "linux"),
            Some(".rpm")
        );
        assert_eq!(
            allowed_installer_extension_for_platform("script.sh", "linux"),
            None
        );
    }

    #[test]
    fn verified_installer_validation_enforces_filename_extension_sha256_and_audit() {
        let root = std::env::temp_dir().join(format!("cca-launch-val-{}", uuid::Uuid::new_v4()));
        let downloads = root.join("downloads");
        fs::create_dir_all(&downloads).unwrap();

        let ext = match std::env::consts::OS {
            "windows" => ".exe",
            "macos" => ".dmg",
            "linux" => ".deb",
            _ => ".exe",
        };
        let valid_name = format!("claude-desktop-1.2.0{ext}");
        let bytes = b"signed installer fixture bytes";
        let sha = tx_engine::sha256_hex(bytes);
        fs::write(downloads.join(&valid_name), bytes).unwrap();
        fs::write(downloads.join("evil.bat"), bytes).unwrap();
        fs::write(downloads.join("codex.zip"), bytes).unwrap();

        // Valid installer with exact SHA-256 passes
        let verified = validate_verified_installer_for_execution(&downloads, &valid_name, &sha)
            .expect("valid verified installer should pass");
        assert_eq!(verified.file_name, valid_name);
        assert_eq!(verified.extension, ext);
        assert_eq!(verified.sha256, sha);

        // Wrong SHA-256 is rejected
        assert!(validate_verified_installer_for_execution(
            &downloads,
            &valid_name,
            &"0".repeat(64)
        )
        .is_err());
        // Malformed SHA-256 is rejected
        assert!(
            validate_verified_installer_for_execution(&downloads, &valid_name, "not-a-sha")
                .is_err()
        );
        // Path traversal / separators / leading dot are rejected
        for bad in [
            "../claude-desktop-1.2.0.exe",
            "sub/claude-desktop-1.2.0.exe",
            "sub\\claude-desktop-1.2.0.exe",
            ".hidden.exe",
            "evil.bat",
            "codex.zip",
        ] {
            assert!(
                validate_verified_installer_for_execution(&downloads, bad, &sha).is_err(),
                "must reject {bad}"
            );
        }
        // App ID validation
        assert_eq!(
            validate_app_id_for_launch("claude-desktop").unwrap(),
            "claude-desktop"
        );
        assert!(validate_app_id_for_launch("").is_err());
        assert!(validate_app_id_for_launch("../evil").is_err());

        // Audit record persistence
        let audit_path = root.join("audit.jsonl");
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            PathGuard::empty(),
            AuditStore::open(audit_path),
            crate::default_flavor_id(),
        );
        let result = VerifiedInstallerLaunchResult {
            status: NativeInstallStatus::Verified,
            expected_version: "1.2.3".into(),
            observed_version: Some("1.2.3".into()),
            relocalization: InstallStepStatus::NotRequested,
            portable_sync: InstallStepStatus::NotRequested,
            app_id: "claude-desktop".into(),
            file_name: valid_name.clone(),
            target_path: verified.path.to_string_lossy().into_owned(),
            sha256: sha.clone(),
            launch_mode: "direct-exe".into(),
            exit_code: Some(0),
            waited: true,
            portable_sync_note: None,
        };
        coord.record_verified_installer_launch(&result).unwrap();
        let records = coord.audit_store.list_with_privacy(false).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].action, "launch_verified_installer");
        assert_eq!(records[0].app, "claude-desktop");
        assert_eq!(records[0].after_sha256.as_deref(), Some(sha.as_str()));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn list_cached_catalog_artifacts_returns_only_valid_verified_files() {
        let root = std::env::temp_dir().join(format!(
            "cca-cached-list-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let state_dir = root.join("state");
        let downloads = state_dir.join("downloads");
        fs::create_dir_all(&downloads).unwrap();

        let sha_a = "a".repeat(64);
        let sha_b = "B".repeat(64);
        fs::write(downloads.join(format!("{sha_a}.verified")), b"12345").unwrap();
        fs::write(downloads.join(format!("{sha_b}.verified")), b"12345678").unwrap();
        fs::write(downloads.join(format!("{sha_a}.part")), b"partial").unwrap();
        fs::write(downloads.join("not-a-sha.verified"), b"ignore").unwrap();

        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(state_dir),
            PathGuard::empty(),
            AuditStore::open(root.join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let items = coord.list_cached_catalog_artifacts(None).unwrap();
        assert_eq!(
            items,
            vec![
                CachedCatalogArtifact {
                    sha256: "a".repeat(64),
                    size_bytes: 5,
                    codex_store_versions: None,
                },
                CachedCatalogArtifact {
                    sha256: "b".repeat(64),
                    size_bytes: 8,
                    codex_store_versions: None,
                },
            ]
        );
        fs::remove_dir_all(&root).unwrap();
    }
}
