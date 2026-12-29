//! Check, download, and SHA-256 verify CCA-App-Manager releases over the user-selected route.
//!
//! Security & reliability guarantees:
//! - GitHub release metadata is direct. Only release assets use the selected mirror;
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
    allowed_installer_extension_for_platform, export_verified_to_downloads,
    is_github_release_asset, mirror_allowed_redirect_hosts, resolve_with_mirror_prefix_with_policy,
};
use crate::operation_guard::OperationPhase;
use crate::WorkbenchError;

mod tickets;
pub(crate) use tickets::UpdateTickets;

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
    pub flavor_id: String,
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
        flavor_id: crate::default_flavor_id().into(),
        current_version: clean_version(current_version),
        platform: crate::installer_trust::manager_platform(),
        default_release_page_url: DEFAULT_MANAGER_RELEASE_PAGE_URL.to_string(),
        default_update_url: DEFAULT_MANAGER_UPDATE_URL.to_string(),
    }
}

fn clean_version(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix(['v', 'V'])
        .unwrap_or(trimmed)
        .to_string()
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
        let repo = segments[1].strip_suffix(".git").unwrap_or(segments[1]);
        if !is_valid_github_segment(repo) {
            return Err(WorkbenchError::precondition("GitHub 仓库名称无效。"));
        }
        return Ok((
            format!("https://api.github.com/repos/{owner}/{repo}/releases/latest"),
            format!("https://github.com/{owner}/{repo}/releases"),
        ));
    }

    if host == "github.com" {
        return Err(WorkbenchError::precondition(
            "请填写 GitHub 仓库或 Releases 页面地址。",
        ));
    }
    if host == "api.github.com"
        && segments.len() == 5
        && segments[0].eq_ignore_ascii_case("repos")
        && segments[3].eq_ignore_ascii_case("releases")
        && segments[4].eq_ignore_ascii_case("latest")
        && is_valid_github_segment(segments[1])
        && is_valid_github_segment(segments[2])
    {
        let repo = segments[2].strip_suffix(".git").unwrap_or(segments[2]);
        if !is_valid_github_segment(repo) {
            return Err(WorkbenchError::precondition("GitHub 仓库名称无效。"));
        }
        let fallback_page = format!("https://github.com/{}/{repo}/releases", segments[1]);
        let mut api = parsed.clone();
        if repo != segments[2] {
            let mut parts = segments.clone();
            parts[2] = repo;
            api.set_path(&parts.join("/"));
        }
        return Ok((api.to_string(), fallback_page));
    }

    if host == "api.github.com" {
        return Err(WorkbenchError::precondition(
            "请填写 GitHub 仓库的最新发行版 API 地址。",
        ));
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
    let tokens = lower.replace("x86_64", "x64");
    if (is_arm && is_x64)
        || tokens
            .split(['.', '_', '-'])
            .any(|token| matches!(token, "x86" | "i386" | "i686" | "ia32" | "armv7" | "armhf"))
    {
        return None;
    }
    if platform.starts_with("macos-") && lower.ends_with("_universal.dmg") {
        return Some(1);
    }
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
    compare_dotted_versions(current, latest) == Some(std::cmp::Ordering::Less)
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

fn fallback_release(
    current: &str,
    platform: &str,
    page: &str,
    mirror: &str,
    location: &str,
) -> Result<ManagerUpdateCheckReport, WorkbenchError> {
    let invalid = || WorkbenchError::precondition("无法从发布页跳转核对目标版本。");
    let release_url = location.strip_prefix(mirror).unwrap_or(location);
    let tag = release_url
        .strip_prefix(&format!("{page}/tag/"))
        .ok_or_else(invalid)?;
    let version = clean_version(tag);
    if !is_valid_github_segment(tag) || compare_dotted_versions(&version, &version).is_none() {
        return Err(invalid());
    }
    // A mirror may report a release tag, but never authorize a download or
    // executable without a checked asset from the direct metadata response.
    Ok(ManagerUpdateCheckReport {
        current_version: clean_version(current),
        has_update: is_newer_version(current, &version),
        latest_version: version,
        platform: platform.into(),
        release_url: release_url.into(),
        release_name: None,
        published_at: None,
        release_notes: Some(
            "版本来自发布页跳转。直连版本信息超时，请重新检查后再下载安装包。".into(),
        ),
        checked_source_url: format!("{mirror}{page}/latest"),
        asset: None,
    })
}

fn is_upstream_manager_page(page: &Url) -> bool {
    let target = page.path().to_ascii_lowercase();
    let path = target.trim_end_matches('/');
    match page.host_str().map(|name| name.trim_end_matches('.')) {
        Some("github.com" | "www.github.com") => {
            let repository = DEFAULT_MANAGER_RELEASE_PAGE_URL
                .strip_prefix("https://github.com")
                .unwrap()
                .trim_end_matches("/releases")
                .to_ascii_lowercase();
            path == repository
                || path.starts_with(&format!("{repository}/"))
                || path == format!("{repository}.git")
        }
        Some("api.github.com") => {
            let upstream = DEFAULT_MANAGER_UPDATE_URL
                .strip_prefix("https://api.github.com")
                .unwrap()
                .trim_end_matches("/releases/latest")
                .to_ascii_lowercase();
            path == upstream || path.starts_with(&format!("{upstream}/"))
        }
        _ => false,
    }
}

pub fn validate_manager_release_page_url(raw: Option<&str>) -> Result<Url, WorkbenchError> {
    let target = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| WorkbenchError::precondition("未配置管理器发布页。"))?;
    let parsed =
        Url::parse(target).map_err(|_| WorkbenchError::precondition("发布页地址格式无效。"))?;
    AddressPolicy::PublicHttps
        .validate(&parsed)
        .map_err(|msg| WorkbenchError::precondition(format!("发布页地址不受允许：{msg}")))?;
    Ok(parsed)
}

impl OperationCoordinator {
    pub fn manager_release_page(&self, raw: Option<&str>) -> Result<Url, WorkbenchError> {
        let is_default = self
            .flavor_id
            .eq_ignore_ascii_case(crate::default_flavor_id());
        let denied = || WorkbenchError::precondition("当前构建没有匹配的发布页，请先检查更新。");
        let default_page = is_default.then_some(DEFAULT_MANAGER_RELEASE_PAGE_URL);
        let feed = crate::compatibility_feed::load(self);
        let configured = feed
            .manager_url
            .as_deref()
            .filter(|_| !feed.invalid_cache && !feed.expired && !feed.pending_assets);
        let recent = self.manager_updates.release_page(&self.flavor_id)?;
        let requested = raw
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or(configured)
            .or(default_page);
        let page = validate_manager_release_page_url(requested)?;
        if !is_default && is_upstream_manager_page(&page) {
            return Err(denied());
        }
        let allowed = [default_page, configured, recent.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(|value| validate_manager_release_page_url(Some(value)).ok())
            .any(|candidate| candidate == page);
        allowed.then_some(page).ok_or_else(denied)
    }

    pub fn manager_version_info(&self, current_version: &str) -> ManagerVersionInfo {
        let mut info = manager_version_info(current_version);
        info.flavor_id.clone_from(&self.flavor_id);
        if !self
            .flavor_id
            .eq_ignore_ascii_case(crate::default_flavor_id())
        {
            info.default_update_url.clear();
            info.default_release_page_url.clear();
        }
        info
    }

    pub fn launch_manager_installer(
        &self,
        file_name: &str,
        expected_sha256: &str,
        launch: impl FnOnce(&Path, &str, &Path) -> std::io::Result<String>,
    ) -> Result<String, WorkbenchError> {
        let exit = self.operation_tracker.reserve_update_exit()?;
        let ticket =
            self.manager_updates
                .take_for_launch(&self.flavor_id, file_name, expected_sha256)?;
        let extension =
            allowed_installer_extension_for_platform(&ticket.asset.file_name, std::env::consts::OS)
                .ok_or_else(|| WorkbenchError::precondition("请打开所在目录手动处理此安装包。"))?;

        // The export in the user's Downloads is only for manual use. Launch
        // from the manager's checked directory with a backend-selected name.
        let dir = self.shared_state.base_dir().join("downloads");
        let verified = dir.join(format!("{expected_sha256}.verified"));
        tx_engine::checked_path(&verified)?;
        let launch_name = format!("manager-{expected_sha256}{extension}");
        let path = dir.join(&launch_name);
        tx_engine::checked_path(&path)?;
        let source = crate::download::package_cache::pin_archive(&verified)?;
        if source.metadata()?.len() != ticket.asset.size_bytes
            || tx_engine::file_sha256_hex(&verified)? != expected_sha256
        {
            return Err(WorkbenchError::new(
                crate::ErrorCode::IntegrityMismatch,
                "管理器安装包已变更。",
            ));
        }
        if !path.try_exists()? && std::fs::hard_link(&verified, &path).is_err() {
            // FAT and some sandboxed filesystems cannot create hard links.
            // create_new in the export helper prevents a concurrent replacement.
            export_verified_to_downloads(&verified, &dir, &launch_name, expected_sha256)?;
        }
        tx_engine::checked_path(&path)?;
        let locked = crate::download::package_cache::pin_archive(&path)?;
        drop(source);
        if !locked.metadata()?.is_file()
            || locked.metadata()?.len() != ticket.asset.size_bytes
            || tx_engine::file_sha256_hex(&path)? != expected_sha256
        {
            return Err(WorkbenchError::new(
                crate::ErrorCode::IntegrityMismatch,
                "管理器安装包校验失败。",
            ));
        }
        // try_push synchronously flushes the append. Failure must abort the
        // handoff before an external process can be created.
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
            note: format!(
                "管理器安装包已校验，准备交接系统安装程序（{}）。",
                ticket.version
            ),
        })?;
        let mode = launch(&path, extension, &dir).map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut {
                WorkbenchError::new(
                    crate::ErrorCode::Timeout,
                    "系统未及时确认安装程序是否已打开。请先检查系统安装窗口，再决定是否重新检查更新。",
                )
            } else {
                WorkbenchError::precondition("无法启动管理器安装程序，请重新检查更新并校验安装包。")
            }
        })?;
        exit.handoff();
        Ok(mode)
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
            &crate::installer_trust::manager_platform(),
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
        let guard = self.operation_tracker.try_enter(
            "manager-update-check",
            "",
            OperationPhase::Preparing,
        )?;
        let generation = self.manager_updates.begin_check()?;
        let (fetch_url, fallback_page) = normalize_manager_update_url(update_url, address_policy)?;
        if !self
            .flavor_id
            .eq_ignore_ascii_case(crate::default_flavor_id())
            && fallback_page.eq_ignore_ascii_case(DEFAULT_MANAGER_RELEASE_PAGE_URL)
        {
            return Err(WorkbenchError::precondition(
                "当前构建未配置专属更新源，不能使用默认仓库。",
            ));
        }

        guard.transition(OperationPhase::Downloading)?;

        let accept = fetch_url
            .starts_with("https://api.github.com/")
            .then_some(GITHUB_API_ACCEPT);
        let metadata = fetch_bounded_bytes_with_redirects(
            &fetch_url,
            MAX_RELEASE_METADATA_BYTES,
            RELEASE_CHECK_TIMEOUT_SECS,
            address_policy,
            &[],
            accept,
            guard.token(),
        )
        .await;
        let (bytes, provenance_url) = match metadata {
            Ok(response) => response,
            Err(installer::InstallerError::Http(error))
                if error.is_timeout()
                    && accept.is_some()
                    && fetch_url.ends_with("/releases/latest")
                    && fallback_page.starts_with("https://github.com/")
                    && mirror_prefix.is_some_and(|s| !s.trim().is_empty()) =>
            {
                let latest = format!("{fallback_page}/latest");
                let mirrored =
                    resolve_with_mirror_prefix_with_policy(&latest, mirror_prefix, address_policy)?;
                let prefix = mirrored
                    .strip_suffix(&latest)
                    .ok_or_else(|| WorkbenchError::precondition("更新镜像前缀无效。"))?;
                let location = installer::downloader::probe_https_redirect(
                    &mirrored,
                    RELEASE_CHECK_TIMEOUT_SECS,
                    guard.token(),
                )
                .await?;
                let report = fallback_release(
                    current_version,
                    platform,
                    &fallback_page,
                    prefix,
                    location.as_str(),
                )?;
                guard.transition(OperationPhase::Finishing)?;
                self.manager_updates
                    .checked(generation, &self.flavor_id, &report)?;
                return Ok(report);
            }
            Err(error) => return Err(error.into()),
        };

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

            // When the API has no per-installer digest, bind the checksums
            // file to the direct response before trusting a mirror's bytes.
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
                            let sums_digest = extract_sha256_digest(sums_asset.digest.as_deref());
                            let sums_mirror = mirror_prefix
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .filter(|_| is_github_release_asset(&sums_url));
                            if let Ok(resolved_sums) = resolve_with_mirror_prefix_with_policy(
                                &sums_url,
                                sums_mirror,
                                address_policy,
                            ) {
                                let mut sums_redirects = sums_mirror
                                    .map(mirror_allowed_redirect_hosts)
                                    .unwrap_or_default();
                                if is_github_release_asset(&sums_url) {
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
                                    // Older releases may lack digests for both
                                    // files. Never trust the same proxy as the
                                    // sole source of the executable and hash.
                                    if sums_mirror.is_some() && sums_digest.is_none() {
                                        let direct_hosts = mirror_allowed_redirect_hosts("");
                                        let (direct, _) = fetch_bounded_bytes_with_redirects(
                                            &sums_url,
                                            MAX_SHA256SUMS_BYTES,
                                            RELEASE_CHECK_TIMEOUT_SECS,
                                            address_policy,
                                            &direct_hosts,
                                            None,
                                            guard.token(),
                                        )
                                        .await?;
                                        if direct != sums_bytes {
                                            return Err(WorkbenchError::new(
                                                crate::ErrorCode::IntegrityMismatch,
                                                "镜像校验清单与发布源不一致。",
                                            ));
                                        }
                                    }
                                    if sums_bytes.len() as u64 != sums_asset.size
                                        || sums_digest.is_some_and(|hash| {
                                            hash != tx_engine::sha256_hex(&sums_bytes)
                                        })
                                    {
                                        return Err(WorkbenchError::new(
                                            crate::ErrorCode::IntegrityMismatch,
                                            "安装包校验清单与版本信息不一致。",
                                        ));
                                    }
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
                    let rank = match a.platform.as_deref() {
                        Some(plat) if !plat.eq_ignore_ascii_case(platform) => return None,
                        Some(_) => {
                            // A manifest can label a neutral file explicitly,
                            // but cannot override a contradictory ABI or extension.
                            let name = a.file_name.to_ascii_lowercase();
                            let arch_hint = [
                                "arm64", "aarch64", "x64", "x86", "amd64", "i386", "i686", "ia32",
                                "armv7", "armhf",
                            ]
                            .iter()
                            .any(|cpu| name.contains(*cpu));
                            if arch_hint {
                                asset_rank_for_platform(&name, platform)?
                            } else {
                                let os = platform.split_once('-')?.0;
                                allowed_manager_download_extension(&name, os)?;
                                0
                            }
                        }
                        None => asset_rank_for_platform(&a.file_name, platform)?,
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
        if address_policy == AddressPolicy::PublicHttps {
            self.manager_updates
                .checked(generation, &self.flavor_id, &report)?;
        }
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

        let guard = self.operation_tracker.try_enter(
            "manager-update-download",
            "",
            OperationPhase::Preparing,
        )?;
        let ticket = self.manager_updates.download(
            &self.flavor_id,
            &ManagerUpdateAsset {
                file_name: clean_name.into(),
                download_url: download_url.into(),
                size_bytes: expected_size_bytes,
                sha256: Some(sha.clone()),
            },
        )?;
        let active_mirror = mirror_prefix
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter(|_| is_github_release_asset(download_url));
        let effective_url = resolve_with_mirror_prefix_with_policy(
            download_url,
            active_mirror,
            AddressPolicy::PublicHttps,
        )?;

        let mut allowed_redirect_hosts = active_mirror
            .map(mirror_allowed_redirect_hosts)
            .unwrap_or_default();
        if is_github_release_asset(download_url) {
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
            version: ticket.version,
            platform: crate::installer_trust::manager_platform(),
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

        self.replacement_tickets.expire();
        self.manager_updates
            .pin_download(ticket.generation, &artifact.path)?;
        crate::download::package_cache::touch(
            &self.shared_state,
            &self.flavor_id,
            "cca-app-manager",
            &sha,
        )?;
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
        self.manager_updates
            .verified(ticket.generation, &exported_name)?;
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

    fn coordinator(root: &Path, flavor: &str) -> OperationCoordinator {
        let root = root.canonicalize().unwrap();
        OperationCoordinator::new(
            crate::SharedStateRoot::with_base_dir(root.join("state")),
            crate::path_guard::PathGuard::empty(),
            crate::audit_store::AuditStore::open(root.join("audit.jsonl")),
            flavor,
        )
    }

    #[test]
    fn release_navigation_requires_a_configured_channel_or_a_current_report() {
        let dir = tempfile::tempdir().unwrap();
        let coord = coordinator(dir.path(), "custom");
        let resolve = |url: Option<&str>| coord.manager_release_page(url);
        let default = coordinator(dir.path(), crate::default_flavor_id());
        assert_eq!(
            default.manager_release_page(None).unwrap().as_str(),
            DEFAULT_MANAGER_RELEASE_PAGE_URL
        );
        assert!(default
            .manager_release_page(Some("https://unrelated.example.org/"))
            .is_err());
        assert!(resolve(None).is_err());
        assert!(resolve(Some(DEFAULT_MANAGER_RELEASE_PAGE_URL)).is_err());
        assert!(resolve(Some("https://updates.example.invalid/releases")).is_err());
        let generation = coord.manager_updates.begin_check().unwrap();
        let mut report = ManagerUpdateCheckReport {
            current_version: "1".into(),
            latest_version: "2".into(),
            has_update: true,
            platform: crate::installer_trust::manager_platform(),
            release_url: "https://updates.example.org/releases".into(),
            release_name: None,
            published_at: None,
            release_notes: None,
            checked_source_url: "https://updates.example.org/channel.json".into(),
            asset: None,
        };
        coord
            .manager_updates
            .checked(generation, &coord.flavor_id, &report)
            .unwrap();
        assert!(resolve(Some(&report.release_url)).is_ok());
        assert!(resolve(Some("https://updates.example.org/elsewhere")).is_err());
        let next = coord.manager_updates.begin_check().unwrap();
        assert!(resolve(Some(&report.release_url)).is_err());
        report.release_url = format!("{DEFAULT_MANAGER_RELEASE_PAGE_URL}/tag/v2");
        coord
            .manager_updates
            .checked(next, &coord.flavor_id, &report)
            .unwrap();
        assert!(resolve(Some(&report.release_url)).is_err());
    }

    #[test]
    fn caller_supplied_name_and_hash_do_not_authorize_launch_during_a_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = coordinator(tmp.path(), crate::default_flavor_id());
        let _commit = coord
            .operation_tracker
            .enter("commit", "test", OperationPhase::Committing);
        assert!(coord
            .launch_manager_installer("untrusted.exe", &"b".repeat(64), |_, _, _| panic!(
                "cannot launch during a commit"
            ))
            .is_err());
        drop(_commit);
        assert!(coord
            .launch_manager_installer("untrusted.exe", &"b".repeat(64), |_, _, _| panic!(
                "cannot launch without ticket"
            ))
            .is_err());
        assert!(!tmp.path().join("audit.jsonl").exists());
    }

    #[tokio::test]
    async fn custom_channels_never_fall_back_to_the_default_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = coordinator(tmp.path(), "custom");
        let info = coord.manager_version_info("1.0");
        assert_eq!(info.flavor_id, "custom");
        assert!(info.default_update_url.is_empty());
        assert!(info.default_release_page_url.is_empty());
        for url in [
            None,
            Some(DEFAULT_MANAGER_RELEASE_PAGE_URL),
            Some(DEFAULT_MANAGER_UPDATE_URL),
            Some("https://github.com/zanescope/CCA-App-Manager.git"),
        ] {
            let error = coord
                .check_manager_update("1.0", url, None)
                .await
                .unwrap_err();
            assert!(error.message.contains("专属更新源"));
        }
    }

    #[test]
    fn installation_is_audited_before_handoff_and_failure_reopens_admission() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = coordinator(tmp.path(), crate::default_flavor_id());
        let name = match std::env::consts::OS {
            "windows" => "fixture.exe",
            "macos" => "fixture.dmg",
            "linux" => "fixture.deb",
            _ => return,
        };
        let bytes = b"test installer payload";
        let sha = tx_engine::sha256_hex(bytes);
        let staging = coord.shared_state.base_dir().join("downloads");
        std::fs::create_dir_all(&staging).unwrap();
        let source = staging.join(format!("{sha}.verified"));
        let bind = || {
            let generation = coord.manager_updates.begin_check().unwrap();
            let report = ManagerUpdateCheckReport {
                current_version: "1.0".into(),
                latest_version: "2.0".into(),
                has_update: true,
                platform: crate::installer_trust::manager_platform(),
                release_url: "https://updates.example.org/".into(),
                release_name: None,
                published_at: None,
                release_notes: None,
                checked_source_url: "https://updates.example.org/latest".into(),
                asset: Some(ManagerUpdateAsset {
                    file_name: name.into(),
                    download_url: format!("https://updates.example.org/{name}"),
                    size_bytes: bytes.len() as u64,
                    sha256: Some(sha.clone()),
                }),
            };
            coord
                .manager_updates
                .checked(generation, &coord.flavor_id, &report)
                .unwrap();
            coord.manager_updates.verified(generation, name).unwrap();
        };
        bind();
        std::fs::write(&source, b"tampered").unwrap();
        assert!(coord
            .launch_manager_installer(name, &sha, |_, _, _| panic!("tampered"))
            .is_err());
        assert!(!coord.audit_store.log_path().exists());
        std::fs::write(&source, bytes).unwrap();
        bind();
        assert!(coord
            .launch_manager_installer(name, &sha, |file, _, dir| {
                assert_eq!(dir, staging);
                assert_eq!(std::fs::read(file).unwrap(), bytes);
                let records = coord.audit_store.list_with_privacy(false).unwrap();
                assert_eq!(records[0].action, "launch_manager_installer");
                assert_eq!(records[0].after_sha256.as_deref(), Some(sha.as_str()));
                assert!(coord
                    .operation_tracker
                    .try_enter("late", "", OperationPhase::Applying)
                    .is_err());
                Err(std::io::ErrorKind::PermissionDenied.into())
            })
            .is_err());
        assert!(coord
            .operation_tracker
            .try_enter("retry", "", OperationPhase::Applying)
            .is_ok());
        bind();
        assert_eq!(
            coord
                .launch_manager_installer(name, &sha, |_, _, _| Ok("test".into()))
                .unwrap(),
            "test"
        );
        assert!(coord
            .operation_tracker
            .try_enter("late", "", OperationPhase::Applying)
            .is_err());
    }

    #[test]
    fn fallback_location_cannot_change_repository_or_authorize_an_installer() {
        let prefix = "https://mirror.example.org/";
        let page = DEFAULT_MANAGER_RELEASE_PAGE_URL;
        for html in [
            format!("{page}/tag/v2.0.1"),
            format!("{prefix}{page}/tag/v2.0.1"),
        ] {
            let report = fallback_release("1.0", "windows-x64", page, prefix, &html).unwrap();
            assert_eq!(report.latest_version, "2.0.1");
            assert!(report.has_update && report.asset.is_none());
            assert_eq!(report.release_url, format!("{page}/tag/v2.0.1"));
        }
        for html in [
            "https://github.com/other/repo/releases/tag/v2",
            "https://mirror.example.org/https://github.com/other/repo/releases/tag/v2",
            "https://github.com/zanescope/CCA-App-Manager/releases/tag/v2/extra",
            "https://github.com/zanescope/CCA-App-Manager/releases/tag/v2?x",
        ] {
            assert!(fallback_release("1.0", "windows-x64", page, prefix, html).is_err());
        }
    }

    #[test]
    fn github_api_is_direct_and_only_release_assets_use_the_selected_proxy() {
        let proxy = "https://mirror.example.org/";
        let resolve = |url: &str| {
            resolve_with_mirror_prefix_with_policy(url, Some(proxy), AddressPolicy::PublicHttps)
                .unwrap()
        };
        assert_eq!(
            resolve(DEFAULT_MANAGER_UPDATE_URL),
            DEFAULT_MANAGER_UPDATE_URL
        );
        for name in ["installer.exe", "SHA256SUMS.txt"] {
            let asset = format!("https://github.com/org/repo/releases/download/v2/{name}");
            assert_eq!(resolve(&asset), format!("{proxy}{asset}"));
        }
    }

    #[test]
    fn empty_repository_names_and_wrong_cpu_are_rejected_and_universal_is_portable() {
        assert!(normalize_manager_update_url(
            Some("https://github.com/example/.git"),
            AddressPolicy::PublicHttps
        )
        .is_err());
        for arch in ["arm64", "x64"] {
            let platform = format!("macos-{arch}");
            let universal = asset_rank_for_platform("CCA-App-Manager_universal.dmg", &platform)
                .expect("universal supports both architectures");
            assert!(
                universal
                    > asset_rank_for_platform(&format!("CCA-App-Manager_{arch}.dmg"), &platform)
                        .unwrap()
            );
        }
        assert_eq!(
            asset_rank_for_platform("app_x86-setup.exe", "windows-x64"),
            None
        );
        assert_eq!(
            asset_rank_for_platform("app_arm64_x64.dmg", "macos-x64"),
            None
        );
    }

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
        let cases: Vec<(String, String, Option<i8>)> =
            serde_json::from_str(include_str!("../../../tests/fixtures/client_versions.json"))
                .unwrap();
        for (current, next, order) in cases {
            assert_eq!(
                is_newer_version(&current, &next),
                order == Some(-1),
                "{current} → {next}"
            );
            assert_eq!(
                is_newer_version(&next, &current),
                order == Some(1),
                "{next} → {current}"
            );
        }
        assert!(is_newer_version("1.0.0", "1.0.1"));
        assert!(is_newer_version("v1.0.0", "v1.2.0"));
        assert!(is_newer_version("1.0.0-rc.1", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer_version("1.1.0", "1.0.9"));
    }

    #[test]
    fn manager_opener_timeout_releases_quit_and_requires_fresh_execution_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let coord = coordinator(dir.path(), crate::default_flavor_id());
        let name = match std::env::consts::OS {
            "windows" => "fixture.exe",
            "macos" => "fixture.dmg",
            "linux" => "fixture.deb",
            _ => return,
        };
        let bytes = b"synthetic opener payload";
        let sha = tx_engine::sha256_hex(bytes);
        let staging = coord.shared_state.base_dir().join("downloads");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join(format!("{sha}.verified")), bytes).unwrap();
        let generation = coord.manager_updates.begin_check().unwrap();
        let report = ManagerUpdateCheckReport {
            current_version: "1.0".into(),
            latest_version: "2.0".into(),
            has_update: true,
            platform: crate::installer_trust::manager_platform(),
            release_url: "https://updates.example.org/".into(),
            release_name: None,
            published_at: None,
            release_notes: None,
            checked_source_url: "https://updates.example.org/latest".into(),
            asset: Some(ManagerUpdateAsset {
                file_name: name.into(),
                download_url: format!("https://updates.example.org/{name}"),
                size_bytes: bytes.len() as u64,
                sha256: Some(sha.clone()),
            }),
        };
        coord
            .manager_updates
            .checked(generation, &coord.flavor_id, &report)
            .unwrap();
        coord.manager_updates.verified(generation, name).unwrap();
        let err = coord
            .launch_manager_installer(name, &sha, |_, _, _| {
                assert!(matches!(
                    coord.evaluate_quit_policy(false, false),
                    crate::QuitPolicy::Block { .. }
                ));
                assert_eq!(coord.audit_store.list_with_privacy(false).unwrap().len(), 1);
                Err(std::io::ErrorKind::TimedOut.into())
            })
            .unwrap_err();
        assert_eq!(
            coord.evaluate_quit_policy(false, false),
            crate::QuitPolicy::Allow
        );
        assert!(coord
            .operation_tracker
            .try_enter("new", "", OperationPhase::Applying)
            .is_ok());
        assert!(coord
            .launch_manager_installer(name, &sha, |_, _, _| panic!("one use"))
            .is_err());
        assert_eq!(err.code, crate::ErrorCode::Timeout);
    }
}
