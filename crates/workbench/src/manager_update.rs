//! Check, download, and SHA-256 verify CCA-App-Manager releases over the user-selected route.
//!
//! Security & reliability guarantees:
//! - Default GitHub URLs follow the user's selected mirror proxy (e.g. `https://gh-proxy.com/`);
//!   custom non-GitHub URLs are fetched directly without ever being sent through a third-party proxy.
//! - Uses strict `AddressPolicy::PublicHttps` in production with bounded response sizes and
//!   allowlisted HTTPS-only redirects.
//! - Downloads verify exact `size_bytes` and `sha256` before exporting to the user's Downloads
//!   directory; the manager never silently overwrites itself without explicit user action.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::Path;

use chrono::Utc;
use installer::{
    compare_dotted_versions, download_verified_artifact_controlled,
    fetch_bounded_bytes_with_redirects, AddressPolicy, CatalogAppEntry, CatalogAppKind,
    CatalogSource, DownloadOptions, InstallerKind,
};
use serde::{Deserialize, Serialize};
use tx_engine::{is_sha256_hex, next_tx_id, AuditRecord};
use url::Url;

use crate::coordinator::OperationCoordinator;
use crate::download::{
    allowed_installer_extension_for_platform, export_verified_to_downloads, is_github_hosted_url,
    mirror_allowed_redirect_hosts, resolve_with_mirror_prefix_with_policy,
};
use crate::operation_guard::OperationPhase;
use crate::WorkbenchError;

pub const DEFAULT_MANAGER_RELEASE_PAGE_URL: &str =
    "https://github.com/zanescope/CCA-App-Manager/releases";
pub const DEFAULT_MANAGER_UPDATE_URL: &str =
    "https://api.github.com/repos/zanescope/CCA-App-Manager/releases/latest";

const MAX_RELEASE_METADATA_BYTES: usize = 512 * 1024;
const MAX_SHA256SUMS_BYTES: usize = 128 * 1024;
const RELEASE_CHECK_TIMEOUT_SECS: u64 = 20;
const MAX_RELEASE_NOTES_CHARS: usize = 16_384;
const GITHUB_API_ACCEPT: &str = "application/vnd.github+json";

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagerVersionInfo {
    pub current_version: String,
    pub platform: String,
    pub default_release_page_url: String,
    pub default_update_url: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagerUpdateAsset {
    pub file_name: String,
    pub download_url: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sha256: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagerUpdateCheckReport {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub platform: String,
    pub release_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub release_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub release_notes: Option<String>,
    pub checked_source_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub asset: Option<ManagerUpdateAsset>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagerUpdateDownloadResult {
    pub file_name: String,
    pub verified_path: String,
    pub exported_path: String,
    pub source_url: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomManagerRelease {
    version: String,
    #[serde(default, alias = "name")]
    release_name: Option<String>,
    #[serde(default, alias = "notes", alias = "body")]
    release_notes: Option<String>,
    #[serde(default, alias = "htmlUrl")]
    release_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<CustomManagerAsset>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomManagerAsset {
    #[serde(default)]
    platform: Option<String>,
    #[serde(alias = "name")]
    file_name: String,
    #[serde(alias = "url")]
    download_url: String,
    #[serde(default, alias = "size")]
    size_bytes: u64,
    #[serde(default)]
    sha256: Option<String>,
}

pub fn manager_version_info(current_version: &str) -> ManagerVersionInfo {
    ManagerVersionInfo {
        current_version: clean_version(current_version),
        platform: crate::installer_trust::host_platform(),
        default_release_page_url: DEFAULT_MANAGER_RELEASE_PAGE_URL.to_string(),
        default_update_url: DEFAULT_MANAGER_UPDATE_URL.to_string(),
    }
}

fn clean_version(raw: &str) -> String {
    raw.trim().trim_start_matches(['v', 'V']).to_string()
}

fn is_valid_github_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && seg.len() <= 100
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Normalize a user-supplied manager update URL into `(metadata_url, fallback_release_page_url)`.
///
/// Accepts:
/// - Empty / omitted -> official GitHub Releases API latest endpoint
/// - GitHub repo or releases URLs (`https://github.com/owner/repo[/releases[/latest]]`)
/// - Direct GitHub Releases API URLs (`https://api.github.com/repos/owner/repo/releases/latest`)
/// - Custom HTTPS JSON endpoints (`https://updates.example.com/cca/latest.json`)
pub fn normalize_manager_update_url(
    raw: Option<&str>,
    address_policy: AddressPolicy,
) -> Result<(String, String), WorkbenchError> {
    let trimmed = raw.map(str::trim).filter(|s| !s.is_empty());
    let Some(raw_url) = trimmed else {
        return Ok((
            DEFAULT_MANAGER_UPDATE_URL.to_string(),
            DEFAULT_MANAGER_RELEASE_PAGE_URL.to_string(),
        ));
    };
    if raw_url.len() > 2048 || raw_url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(WorkbenchError::precondition("管理器更新地址格式无效。"));
    }
    let parsed = Url::parse(raw_url)
        .map_err(|_| WorkbenchError::precondition("管理器更新地址必须是合法的 HTTPS URL。"))?;
    address_policy
        .validate(&parsed)
        .map_err(|msg| WorkbenchError::precondition(format!("管理器更新地址不受允许：{msg}")))?;

    let host = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|segs| segs.filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();

    if host == "github.com"
        && segments.len() >= 2
        && is_valid_github_segment(segments[0])
        && is_valid_github_segment(segments[1])
        && (segments.len() == 2
            || (segments.len() == 3 && segments[2].eq_ignore_ascii_case("releases"))
            || (segments.len() == 4
                && segments[2].eq_ignore_ascii_case("releases")
                && segments[3].eq_ignore_ascii_case("latest")))
    {
        let owner = segments[0];
        let repo = segments[1].trim_end_matches(".git");
        return Ok((
            format!("https://api.github.com/repos/{owner}/{repo}/releases/latest"),
            format!("https://github.com/{owner}/{repo}/releases"),
        ));
    }

    if host == "api.github.com"
        && segments.len() >= 4
        && segments[0].eq_ignore_ascii_case("repos")
        && is_valid_github_segment(segments[1])
        && is_valid_github_segment(segments[2])
    {
        let fallback_page = format!(
            "https://github.com/{}/{}/releases",
            segments[1], segments[2]
        );
        return Ok((parsed.to_string(), fallback_page));
    }

    Ok((parsed.to_string(), parsed.to_string()))
}

fn sanitize_release_notes(raw: Option<String>) -> Option<String> {
    let text = raw?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::new();
    for ch in trimmed.chars().take(MAX_RELEASE_NOTES_CHARS) {
        if !ch.is_control() || matches!(ch, '\n' | '\r' | '\t') {
            out.push(ch);
        }
    }
    if trimmed.chars().count() > MAX_RELEASE_NOTES_CHARS {
        out.push_str("\n\n…（发布说明较长，请点击下方链接查看完整说明）");
    }
    Some(out)
}

fn extract_sha256_digest(raw: Option<&str>) -> Option<String> {
    let cleaned = raw?.trim();
    let hex = cleaned
        .strip_prefix("sha256:")
        .or_else(|| cleaned.strip_prefix("SHA256:"))
        .unwrap_or(cleaned)
        .trim();
    is_sha256_hex(hex).then(|| hex.to_ascii_lowercase())
}

pub(crate) fn parse_sha256sums_for_file(content: &str, file_name: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        if !is_sha256_hex(hash) {
            continue;
        }
        let clean_name = name_raw.trim_start_matches('*');
        let base_name = clean_name.rsplit(['/', '\\']).next().unwrap_or(clean_name);
        if base_name == file_name {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn validate_asset_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.starts_with('.')
        && !name.contains("..")
        && !name.contains(['/', '\\', ':', '\0'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn asset_rank_for_platform(file_name: &str, platform: &str) -> Option<u8> {
    if !validate_asset_filename(file_name) {
        return None;
    }
    let lower = file_name.to_ascii_lowercase();
    let is_arm = lower.contains("arm64") || lower.contains("aarch64");
    let is_x64 = lower.contains("x64") || lower.contains("x86_64") || lower.contains("amd64");
    match platform {
        "windows-x64" => {
            if is_arm {
                return None;
            }
            if lower.ends_with("-setup.exe") {
                Some(0)
            } else if lower.ends_with(".exe") {
                Some(1)
            } else if lower.ends_with(".msi") {
                Some(2)
            } else {
                None
            }
        }
        "windows-arm64" => {
            if !is_arm {
                return None;
            }
            if lower.ends_with("-setup.exe") {
                Some(0)
            } else if lower.ends_with(".exe") {
                Some(1)
            } else if lower.ends_with(".msi") {
                Some(2)
            } else {
                None
            }
        }
        "macos-arm64" => {
            if lower.ends_with(".dmg") && is_arm {
                Some(0)
            } else if lower.ends_with(".pkg") && is_arm {
                Some(1)
            } else {
                None
            }
        }
        "macos-x64" => {
            if lower.ends_with(".dmg") && (is_x64 || !is_arm) {
                Some(if is_x64 { 0 } else { 1 })
            } else if lower.ends_with(".pkg") && (is_x64 || !is_arm) {
                Some(2)
            } else {
                None
            }
        }
        "linux-x64" => {
            if is_arm {
                return None;
            }
            if lower.ends_with(".deb") {
                Some(0)
            } else if lower.ends_with(".rpm") {
                Some(1)
            } else if lower.ends_with(".appimage") {
                Some(2)
            } else {
                None
            }
        }
        "linux-arm64" => {
            if !is_arm {
                return None;
            }
            if lower.ends_with(".deb") {
                Some(0)
            } else if lower.ends_with(".rpm") {
                Some(1)
            } else if lower.ends_with(".appimage") {
                Some(2)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_newer_version(current: &str, latest: &str) -> bool {
    let cur = clean_version(current);
    let lat = clean_version(latest);
    if cur.is_empty() || lat.is_empty() || cur == lat {
        return false;
    }
    let cur_core = cur.split(['-', '+']).next().unwrap_or(&cur);
    let lat_core = lat.split(['-', '+']).next().unwrap_or(&lat);
    match compare_dotted_versions(cur_core, lat_core) {
        Some(std::cmp::Ordering::Less) => true,
        Some(std::cmp::Ordering::Greater) => false,
        Some(std::cmp::Ordering::Equal) => {
            // Stable release is newer than prerelease of the same numeric core.
            cur.contains('-') && !lat.contains('-')
        }
        None => false,
    }
}

fn validate_safe_https_url(raw: &str, policy: AddressPolicy) -> Option<String> {
    let parsed = Url::parse(raw.trim()).ok()?;
    policy.validate(&parsed).ok()?;
    Some(parsed.to_string())
}

fn allowed_manager_download_extension(file_name: &str, target_os: &str) -> Option<&'static str> {
    if let Some(ext) = allowed_installer_extension_for_platform(file_name, target_os) {
        return Some(ext);
    }
    if target_os == "linux" && file_name.to_ascii_lowercase().ends_with(".appimage") {
        return Some(".AppImage");
    }
    None
}

pub fn validate_manager_release_page_url(raw: Option<&str>) -> Result<Url, WorkbenchError> {
    let target = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_MANAGER_RELEASE_PAGE_URL);
    let parsed =
        Url::parse(target).map_err(|_| WorkbenchError::precondition("发布页地址格式无效。"))?;
    AddressPolicy::PublicHttps
        .validate(&parsed)
        .map_err(|msg| WorkbenchError::precondition(format!("发布页地址不受允许：{msg}")))?;
    Ok(parsed)
}

impl OperationCoordinator {
    pub fn record_manager_installer_launch(
        &self,
        file_name: &str,
        expected_sha256: &str,
        mode: &str,
    ) -> Result<(), WorkbenchError> {
        self.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "manager".into(),
            action: "launch_manager_installer".into(),
            root_id: None,
            tx_id: Some(next_tx_id("manager-launch")),
            target_path: file_name.to_string(),
            before_sha256: None,
            after_sha256: Some(expected_sha256.trim().to_ascii_lowercase()),
            backup_path: None,
            files: Vec::new(),
            note: format!("已启动已校验的管理器安装程序（模式：{mode}）"),
        })?;
        Ok(())
    }

    pub async fn check_manager_update(
        &self,
        current_version: &str,
        update_url: Option<&str>,
        mirror_prefix: Option<&str>,
    ) -> Result<ManagerUpdateCheckReport, WorkbenchError> {
        self.check_manager_update_with_policy(
            current_version,
            update_url,
            mirror_prefix,
            &crate::installer_trust::host_platform(),
            AddressPolicy::PublicHttps,
        )
        .await
    }

    pub async fn check_manager_update_with_policy(
        &self,
        current_version: &str,
        update_url: Option<&str>,
        mirror_prefix: Option<&str>,
        platform: &str,
        address_policy: AddressPolicy,
    ) -> Result<ManagerUpdateCheckReport, WorkbenchError> {
        let (fetch_url, fallback_page) = normalize_manager_update_url(update_url, address_policy)?;
        let active_mirror = mirror_prefix
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter(|_| is_github_hosted_url(&fetch_url));
        let effective_url =
            resolve_with_mirror_prefix_with_policy(&fetch_url, active_mirror, address_policy)?;
        let mut redirect_hosts = active_mirror
            .map(mirror_allowed_redirect_hosts)
            .unwrap_or_default();
        if is_github_hosted_url(&fetch_url) {
            redirect_hosts.extend([
                "api.github.com".to_string(),
                "github.com".to_string(),
                "raw.githubusercontent.com".to_string(),
            ]);
        }

        let guard =
            self.operation_tracker
                .enter("manager-update-check", "", OperationPhase::Preparing);
        guard.transition(OperationPhase::Downloading)?;

        let accept = is_github_hosted_url(&fetch_url).then_some(GITHUB_API_ACCEPT);
        let (bytes, provenance_url) = fetch_bounded_bytes_with_redirects(
            &effective_url,
            MAX_RELEASE_METADATA_BYTES,
            RELEASE_CHECK_TIMEOUT_SECS,
            address_policy,
            &redirect_hosts,
            accept,
            guard.token(),
        )
        .await?;

        guard.transition(OperationPhase::Verifying)?;
        let report = if let Ok(gh) = serde_json::from_slice::<GitHubRelease>(&bytes) {
            if gh.draft {
                return Err(WorkbenchError::precondition(
                    "目标地址仅返回草稿版本，暂无正式发布。",
                ));
            }
            let latest_version = clean_version(&gh.tag_name);
            if latest_version.is_empty() {
                return Err(WorkbenchError::precondition("发布信息缺少有效版本号。"));
            }
            let release_url = gh
                .html_url
                .as_deref()
                .and_then(|u| validate_safe_https_url(u, address_policy))
                .unwrap_or(fallback_page);

            let mut selected = gh
                .assets
                .iter()
                .filter(|a| a.state.as_deref().is_none_or(|s| s == "uploaded") && a.size > 0)
                .filter_map(|a| {
                    let rank = asset_rank_for_platform(&a.name, platform)?;
                    let url = validate_safe_https_url(&a.browser_download_url, address_policy)?;
                    Some((
                        rank,
                        ManagerUpdateAsset {
                            file_name: a.name.clone(),
                            download_url: url,
                            size_bytes: a.size,
                            sha256: extract_sha256_digest(a.digest.as_deref()),
                        },
                    ))
                })
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, asset)| asset);

            // If GitHub did not include asset.digest, fetch SHA256SUMS.txt over the exact same route.
            if let Some(asset) = selected.as_mut() {
                if asset.sha256.is_none() {
                    if let Some(sums_asset) = gh.assets.iter().find(|a| {
                        a.name.eq_ignore_ascii_case("SHA256SUMS.txt")
                            && a.size > 0
                            && a.size <= MAX_SHA256SUMS_BYTES as u64
                    }) {
                        if let Some(sums_url) = validate_safe_https_url(
                            &sums_asset.browser_download_url,
                            address_policy,
                        ) {
                            let sums_mirror = mirror_prefix
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .filter(|_| is_github_hosted_url(&sums_url));
                            if let Ok(resolved_sums) = resolve_with_mirror_prefix_with_policy(
                                &sums_url,
                                sums_mirror,
                                address_policy,
                            ) {
                                let mut sums_redirects = sums_mirror
                                    .map(mirror_allowed_redirect_hosts)
                                    .unwrap_or_default();
                                if is_github_hosted_url(&sums_url) {
                                    sums_redirects.extend([
                                        "github.com".to_string(),
                                        "objects.githubusercontent.com".to_string(),
                                        "release-assets.githubusercontent.com".to_string(),
                                        "github-releases.githubusercontent.com".to_string(),
                                    ]);
                                }
                                if let Ok((sums_bytes, _)) = fetch_bounded_bytes_with_redirects(
                                    &resolved_sums,
                                    MAX_SHA256SUMS_BYTES,
                                    RELEASE_CHECK_TIMEOUT_SECS,
                                    address_policy,
                                    &sums_redirects,
                                    None,
                                    guard.token(),
                                )
                                .await
                                {
                                    if let Ok(text) = std::str::from_utf8(&sums_bytes) {
                                        asset.sha256 =
                                            parse_sha256sums_for_file(text, &asset.file_name);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            ManagerUpdateCheckReport {
                current_version: clean_version(current_version),
                has_update: is_newer_version(current_version, &latest_version),
                latest_version,
                platform: platform.to_string(),
                release_url,
                release_name: gh.name.filter(|s| !s.trim().is_empty()),
                published_at: gh.published_at.filter(|s| !s.trim().is_empty()),
                release_notes: sanitize_release_notes(gh.body),
                checked_source_url: provenance_url,
                asset: selected,
            }
        } else if let Ok(custom) = serde_json::from_slice::<CustomManagerRelease>(&bytes) {
            let latest_version = clean_version(&custom.version);
            if latest_version.is_empty() {
                return Err(WorkbenchError::precondition("自定义更新清单缺少版本号。"));
            }
            let release_url = custom
                .release_url
                .as_deref()
                .and_then(|u| validate_safe_https_url(u, address_policy))
                .unwrap_or(fallback_page);
            let selected = custom
                .assets
                .iter()
                .filter(|a| a.size_bytes > 0 && validate_asset_filename(&a.file_name))
                .filter_map(|a| {
                    let rank = if let Some(plat) = a.platform.as_deref() {
                        if plat.eq_ignore_ascii_case(platform) {
                            0u8
                        } else {
                            return None;
                        }
                    } else {
                        asset_rank_for_platform(&a.file_name, platform)?
                    };
                    let url = validate_safe_https_url(&a.download_url, address_policy)?;
                    Some((
                        rank,
                        ManagerUpdateAsset {
                            file_name: a.file_name.clone(),
                            download_url: url,
                            size_bytes: a.size_bytes,
                            sha256: extract_sha256_digest(a.sha256.as_deref()),
                        },
                    ))
                })
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, asset)| asset);

            ManagerUpdateCheckReport {
                current_version: clean_version(current_version),
                has_update: is_newer_version(current_version, &latest_version),
                latest_version,
                platform: platform.to_string(),
                release_url,
                release_name: custom.release_name.filter(|s| !s.trim().is_empty()),
                published_at: custom.published_at.filter(|s| !s.trim().is_empty()),
                release_notes: sanitize_release_notes(custom.release_notes),
                checked_source_url: provenance_url,
                asset: selected,
            }
        } else {
            return Err(WorkbenchError::precondition(
                "更新源返回的内容不是受支持的 GitHub Release 或管理器更新清单 JSON。",
            ));
        };

        guard.transition(OperationPhase::Finishing)?;
        Ok(report)
    }

    pub async fn download_manager_update(
        &self,
        download_url: &str,
        file_name: &str,
        expected_size_bytes: u64,
        expected_sha256: &str,
        mirror_prefix: Option<&str>,
        downloads_dir: &Path,
    ) -> Result<ManagerUpdateDownloadResult, WorkbenchError> {
        let clean_name = file_name.trim();
        if !validate_asset_filename(clean_name)
            || allowed_manager_download_extension(clean_name, std::env::consts::OS).is_none()
        {
            return Err(WorkbenchError::precondition(
                "管理器安装包文件名或扩展名不受当前系统支持。",
            ));
        }
        if expected_size_bytes == 0 || expected_size_bytes > installer::DEFAULT_MAX_ARTIFACT_BYTES {
            return Err(WorkbenchError::precondition("管理器安装包声明大小无效。"));
        }
        let sha = expected_sha256.trim().to_ascii_lowercase();
        if !is_sha256_hex(&sha) {
            return Err(WorkbenchError::precondition(
                "缺少有效的 64 位 SHA-256 校验摘要，请前往发布页核对后手动下载。",
            ));
        }

        let active_mirror = mirror_prefix
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter(|_| is_github_hosted_url(download_url));
        let effective_url = resolve_with_mirror_prefix_with_policy(
            download_url,
            active_mirror,
            AddressPolicy::PublicHttps,
        )?;

        let mut allowed_redirect_hosts = active_mirror
            .map(mirror_allowed_redirect_hosts)
            .unwrap_or_default();
        if is_github_hosted_url(download_url) {
            for host in [
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
                "github-releases.githubusercontent.com",
            ] {
                if !allowed_redirect_hosts.iter().any(|h| h == host) {
                    allowed_redirect_hosts.push(host.to_string());
                }
            }
        }

        let guard =
            self.operation_tracker
                .enter("manager-update-download", "", OperationPhase::Preparing);
        let staging = self.shared_state.base_dir().join("downloads");
        let _lock = self.shared_state.try_acquire_lock(
            &staging.join(&sha),
            &self.flavor_id,
            &sha,
            "manager-update-download",
        )?;

        let entry = CatalogAppEntry {
            id: "cca-app-manager".into(),
            kind: CatalogAppKind::Desktop,
            version: "update".into(),
            platform: crate::installer_trust::host_platform(),
            installer_kind: InstallerKind::NativeInstaller,
            system_product_id: None,
            size_bytes: expected_size_bytes,
            sha256: sha.clone(),
            sources: vec![CatalogSource {
                kind: if active_mirror.is_some() {
                    "mirror".into()
                } else {
                    "official".into()
                },
                region_hint: None,
                priority: 1,
                url: effective_url,
            }],
            release_notes_url: None,
            binary_name: None,
        };
        let options = DownloadOptions {
            allowed_redirect_hosts,
            ..DownloadOptions::default()
        };

        guard.transition(OperationPhase::Downloading)?;
        let progress = |received: u64, total: u64| {
            if received == total {
                guard.download_status("verifying", received, total);
            } else {
                guard.report_bytes(received, total);
            }
        };
        let artifact = download_verified_artifact_controlled(
            &entry,
            &staging,
            &sha,
            &options,
            guard.token(),
            &progress,
        )
        .await?;

        guard.transition(OperationPhase::Committing)?;
        let (exported_name, exported_path) =
            export_verified_to_downloads(&artifact.path, downloads_dir, clean_name, &sha)?;

        self.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "manager".into(),
            action: "manager_update_download".into(),
            root_id: None,
            tx_id: Some(next_tx_id("manager-update")),
            target_path: exported_path.to_string_lossy().to_string(),
            before_sha256: None,
            after_sha256: Some(artifact.sha256.clone()),
            backup_path: None,
            files: Vec::new(),
            note: format!(
                "已下载并核验管理器安装包 {exported_name}（来源 {}）",
                artifact.source_url
            ),
        })?;

        guard.transition(OperationPhase::Finishing)?;
        Ok(ManagerUpdateDownloadResult {
            file_name: exported_name,
            verified_path: artifact.path.to_string_lossy().to_string(),
            exported_path: exported_path.to_string_lossy().to_string(),
            source_url: artifact.source_url,
            size_bytes: artifact.size_bytes,
            sha256: artifact.sha256,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_github_repo_and_releases_urls_and_preserves_custom_json_urls() {
        assert_eq!(
            normalize_manager_update_url(None, AddressPolicy::PublicHttps).unwrap(),
            (
                DEFAULT_MANAGER_UPDATE_URL.to_string(),
                DEFAULT_MANAGER_RELEASE_PAGE_URL.to_string()
            )
        );
        assert_eq!(
            normalize_manager_update_url(
                Some("https://github.com/zanescope/CCA-App-Manager/releases"),
                AddressPolicy::PublicHttps
            )
            .unwrap(),
            (
                "https://api.github.com/repos/zanescope/CCA-App-Manager/releases/latest"
                    .to_string(),
                "https://github.com/zanescope/CCA-App-Manager/releases".to_string()
            )
        );
        assert_eq!(
            normalize_manager_update_url(
                Some("https://github.com/example/custom-fork"),
                AddressPolicy::PublicHttps
            )
            .unwrap(),
            (
                "https://api.github.com/repos/example/custom-fork/releases/latest".to_string(),
                "https://github.com/example/custom-fork/releases".to_string()
            )
        );
        assert_eq!(
            normalize_manager_update_url(
                Some("https://updates.example.com/cca/latest.json"),
                AddressPolicy::PublicHttps
            )
            .unwrap(),
            (
                "https://updates.example.com/cca/latest.json".to_string(),
                "https://updates.example.com/cca/latest.json".to_string()
            )
        );
        assert!(normalize_manager_update_url(
            Some("http://updates.example.com/latest.json"),
            AddressPolicy::PublicHttps
        )
        .is_err());
    }

    #[test]
    fn selects_platform_assets_and_parses_sha256sums() {
        assert_eq!(
            asset_rank_for_platform("CCA-App-Manager_1.1.0_x64-setup.exe", "windows-x64"),
            Some(0)
        );
        assert_eq!(
            asset_rank_for_platform("CCA-App-Manager_1.1.0_x64_en-US.msi", "windows-x64"),
            Some(2)
        );
        assert_eq!(
            asset_rank_for_platform("CCA-App-Manager_1.1.0_arm64-setup.exe", "windows-x64"),
            None
        );
        assert_eq!(
            asset_rank_for_platform("CCA-App-Manager_1.1.0_aarch64.dmg", "macos-arm64"),
            Some(0)
        );
        assert_eq!(
            asset_rank_for_platform("CCA-App-Manager_1.1.0_x64.dmg", "macos-arm64"),
            None
        );

        let digest = "a".repeat(64);
        let sums = format!(
            "{digest}  CCA-App-Manager_1.1.0_x64-setup.exe\n{} *other.dmg\n",
            "b".repeat(64)
        );
        assert_eq!(
            parse_sha256sums_for_file(&sums, "CCA-App-Manager_1.1.0_x64-setup.exe"),
            Some(digest)
        );
        assert_eq!(
            parse_sha256sums_for_file(&sums, "other.dmg"),
            Some("b".repeat(64))
        );
        assert_eq!(parse_sha256sums_for_file(&sums, "missing.exe"), None);
    }

    #[test]
    fn compares_versions_including_prereleases() {
        assert!(is_newer_version("1.0.0", "1.0.1"));
        assert!(is_newer_version("v1.0.0", "v1.2.0"));
        assert!(is_newer_version("1.0.0-rc.1", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer_version("1.1.0", "1.0.9"));
    }
}
