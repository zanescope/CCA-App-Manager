//! Multi-source resumable downloader and offline local package importer.
//!
//! Security & reliability guarantees:
//! - Enforces `https://` for remote sources (private and loopback addresses are rejected)
//! - Forbids arbitrary cross-origin 3xx redirects (allows only same-origin or explicit host allowlist,
//!   never downgrading HTTPS -> HTTP)
//! - Orders sources by preferred `regionHint` (e.g. `"cn"`) + ascending `priority`
//! - Streams to `<staging>/<download_id>.part` with HTTP `Range` resume and strict byte ceiling
//! - Verifies BOTH `size_bytes` AND `sha256` before accepting; deletes `.part` and fails over on mismatch
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use http_transport::{AddressPolicy, CancellationToken, PinnedClients, MAX_REDIRECTS};
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_RANGE, LOCATION, RANGE};
use reqwest::StatusCode;
use tx_engine::{create_synced_directories, retry_transient_fs, validate_id};
use url::Url;

use crate::manifest::{CatalogAppEntry, CatalogSource};
use crate::{InstallerError, Result};

pub const DEFAULT_MAX_ARTIFACT_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub preferred_region: Option<String>,
    pub allowed_redirect_hosts: Vec<String>,
    /// Maximum inactivity while waiting for headers or the next body chunk.
    pub timeout_secs: u64,
    pub max_artifact_bytes: u64,
    pub resume_policy: ResumePolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumePolicy {
    // Background jobs without interactive controls retain their previous behavior.
    AllowRestart,
    RequireRange,
    // Only a transfer still at the offset explicitly confirmed may restart.
    RestartAt(u64),
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            preferred_region: Some("cn".into()),
            allowed_redirect_hosts: Vec::new(),
            timeout_secs: http_transport::READ_TIMEOUT.as_secs(),
            max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            resume_policy: ResumePolicy::AllowRestart,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedArtifact {
    pub path: PathBuf,
    pub source_url: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub resumed_from_bytes: u64,
    pub failed_sources: Vec<String>,
}

fn sanitize_location_for_error(raw: &str) -> String {
    Url::parse(raw.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_else(|| "<redacted-location>".into())
}

// Successful source provenance distinguishes artifacts on one mirror. Query tickets
// and fragments are not needed to identify the verified payload.
fn source_provenance(url: &Url) -> String {
    let mut clean = url.clone();
    clean.set_query(None);
    clean.set_fragment(None);
    clean.to_string()
}

struct DownloadPolicy<'a> {
    pool: &'a PinnedClients,
    address_policy: AddressPolicy,
    redirect_hosts: &'a [String],
}

fn host_matches_allowed_redirect(host: &str, pattern: &str) -> bool {
    let host = host.trim_end_matches('.');
    let pattern = pattern.trim().trim_end_matches('.');
    if let Some(suffix) = pattern.strip_prefix("*.") {
        // Require at least one dot in the base domain (e.g. `*.gh-proxy.com`).
        if !suffix.contains('.') || suffix.starts_with('.') {
            return false;
        }
        host.eq_ignore_ascii_case(suffix)
            || host
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", suffix.to_ascii_lowercase()))
    } else {
        host.eq_ignore_ascii_case(pattern)
    }
}

impl DownloadPolicy<'_> {
    fn production(options: &DownloadOptions) -> DownloadPolicy<'_> {
        DownloadPolicy {
            pool: PinnedClients::shared(),
            address_policy: AddressPolicy::PublicHttps,
            redirect_hosts: &options.allowed_redirect_hosts,
        }
    }

    fn parse(&self, raw: &str) -> Result<Url> {
        let url = Url::parse(raw.trim()).map_err(|e| InstallerError::InvalidUrl(e.to_string()))?;
        self.address_policy
            .validate(&url)
            .map_err(|e| InstallerError::InvalidUrl(e.into()))?;
        Ok(url)
    }

    fn allows_redirect(&self, from: &Url, to: &Url) -> bool {
        self.address_policy.validate(to).is_ok()
            && (from.origin() == to.origin()
                || (to.scheme() == "https"
                    && to.host_str().is_some_and(|host| {
                        self.redirect_hosts
                            .iter()
                            .any(|h| host_matches_allowed_redirect(host, h))
                    })))
    }

    async fn get(&self, mut url: Url, resume: u64, timeout: Duration) -> Result<reqwest::Response> {
        let mut headers = HeaderMap::new();
        if resume > 0 {
            headers.insert(
                RANGE,
                HeaderValue::from_str(&format!("bytes={resume}-")).expect("numeric range"),
            );
        }
        for hop in 0..=MAX_REDIRECTS {
            let response = self
                .pool
                .get(self.address_policy, &url, headers.clone(), timeout)
                .await
                .map_err(|e| match e {
                    http_transport::TransportError::Http(e) => InstallerError::Http(e),
                    http_transport::TransportError::Policy(message) => {
                        InstallerError::InvalidUrl(message.into())
                    }
                    http_transport::TransportError::Dns => InstallerError::Dns,
                })?;
            match http_transport::redirect_target(&response) {
                Some(next) if hop < MAX_REDIRECTS && self.allows_redirect(&url, &next) => {
                    url = next
                }
                _ => return Ok(response),
            }
        }
        unreachable!()
    }
}

pub fn validate_download_url(raw: &str) -> Result<Url> {
    DownloadPolicy {
        pool: PinnedClients::shared(),
        address_policy: AddressPolicy::PublicHttps,
        redirect_hosts: &[],
    }
    .parse(raw)
}

pub fn rank_sources<'a>(
    sources: &'a [CatalogSource],
    preferred_region: Option<&str>,
) -> Vec<&'a CatalogSource> {
    let mut ranked: Vec<&CatalogSource> = sources.iter().collect();
    ranked.sort_by_key(|s| {
        let region_rank = match (preferred_region, s.region_hint.as_deref()) {
            (Some(pref), Some(hint)) if pref.eq_ignore_ascii_case(hint) => 0u8,
            _ => 1u8,
        };
        (region_rank, s.priority)
    });
    ranked
}

fn verify_completed_file(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
    cancel: &CancellationToken,
) -> Result<String> {
    let actual_size = fs::metadata(path)?.len();
    if actual_size != expected_size {
        return Err(InstallerError::IntegrityMismatch(format!(
            "文件大小不符：期望 {expected_size} 字节，实际 {actual_size} 字节"
        )));
    }
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        check_cancelled(cancel)?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual_sha = format!("{:x}", hasher.finalize());
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(InstallerError::IntegrityMismatch(format!(
            "SHA-256 不一致：期望 {expected_sha256}，实际 {actual_sha}"
        )));
    }
    Ok(actual_sha)
}

/// Download a verified artifact from `entry.sources` with failover, `Range` resume,
/// strict cross-origin redirect blocking, and mandatory `size_bytes + sha256` verification.
pub async fn download_verified_artifact(
    entry: &CatalogAppEntry,
    staging_dir: &Path,
    download_id: &str,
    options: &DownloadOptions,
) -> Result<DownloadedArtifact> {
    download_verified_artifact_controlled(
        entry,
        staging_dir,
        download_id,
        options,
        &CancellationToken::new(),
        &|_, _| {},
    )
    .await
}

/// Download progress counts verified-size-bounded bytes received. Cancellation drops a
/// pending DNS, header, or body future and cleans the abandoned partial file.
pub async fn download_verified_artifact_controlled(
    entry: &CatalogAppEntry,
    staging_dir: &Path,
    download_id: &str,
    options: &DownloadOptions,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u64, u64) + Sync),
) -> Result<DownloadedArtifact> {
    let policy = DownloadPolicy::production(options);
    download_with_policy(
        entry,
        staging_dir,
        download_id,
        options,
        cancel,
        progress,
        &policy,
    )
    .await
}

async fn download_with_policy(
    entry: &CatalogAppEntry,
    staging_dir: &Path,
    download_id: &str,
    options: &DownloadOptions,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u64, u64) + Sync),
    policy: &DownloadPolicy<'_>,
) -> Result<DownloadedArtifact> {
    validate_id(download_id)?;
    check_cancelled(cancel)?;
    let part = staging_dir.join(format!("{download_id}.part"));
    let verified = staging_dir.join(format!("{download_id}.verified"));
    validate_staging_paths(staging_dir, &[&part, &verified])?;
    let result = run_download(
        entry,
        staging_dir,
        download_id,
        options,
        cancel,
        progress,
        policy,
    )
    .await;
    if matches!(result, Err(InstallerError::Cancelled)) {
        validate_staging_paths(staging_dir, &[&part])?;
        match fs::remove_file(&part) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    result
}

// An operation owns this staging directory under its caller's lock. Revalidate it
// after waiting for the network before opening or publishing either named file.
fn validate_staging_paths(dir: &Path, files: &[&Path]) -> Result<()> {
    let absolute = std::path::absolute(dir)?;
    if dir
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(InstallerError::UnsafePath(dir.display().to_string()));
    }
    // The OS temporary directory may itself live below a platform alias (e.g. /var on macOS).
    let temp = std::env::temp_dir();
    let base = if absolute.starts_with(&temp) {
        temp.as_path()
    } else {
        absolute.ancestors().last().unwrap()
    };
    crate::paths::reject_symlink_chain_within(base, &absolute)?;
    for file in files {
        crate::paths::reject_symlink_chain_within(&absolute, &std::path::absolute(file)?)?;
    }
    Ok(())
}

/// Call only while holding the exclusive content lock for this download.
pub fn partial_download_size(staging: &Path, id: &str) -> Result<u64> {
    validate_id(id)?;
    let path = staging.join(format!("{id}.part"));
    validate_staging_paths(staging, &[&path])?;
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() => Ok(meta.len()),
        Ok(_) => Err(InstallerError::UnsafePath(path.display().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e.into()),
    }
}

/// Explicit cancellation while a transfer is suspended has no active HTTP future.
pub fn discard_partial_download(staging: &Path, id: &str) -> Result<()> {
    validate_id(id)?;
    let path = staging.join(format!("{id}.part"));
    validate_staging_paths(staging, &[&path])?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

async fn run_download(
    entry: &CatalogAppEntry,
    staging_dir: &Path,
    download_id: &str,
    options: &DownloadOptions,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u64, u64) + Sync),
    policy: &DownloadPolicy<'_>,
) -> Result<DownloadedArtifact> {
    if entry.size_bytes > options.max_artifact_bytes {
        return Err(InstallerError::PreconditionFailed(format!(
            "安装包声明大小 ({}) 超过允许上限 ({})",
            entry.size_bytes, options.max_artifact_bytes
        )));
    }
    create_synced_directories(staging_dir)?;

    let part_path = staging_dir.join(format!("{download_id}.part"));
    let final_path = staging_dir.join(format!("{download_id}.verified"));

    // Fast path: if an already-verified file exists and still matches size + SHA-256, reuse it.
    if final_path.is_file() {
        if let Ok(sha) = verify_completed_file(&final_path, entry.size_bytes, &entry.sha256, cancel)
        {
            progress(entry.size_bytes, entry.size_bytes);
            check_cancelled(cancel)?;
            return Ok(DownloadedArtifact {
                path: final_path,
                source_url: "local-cache".into(),
                size_bytes: entry.size_bytes,
                sha256: sha,
                resumed_from_bytes: entry.size_bytes,
                failed_sources: Vec::new(),
            });
        }
        check_cancelled(cancel)?;
        let _ = fs::remove_file(&final_path);
    }

    let ranked = rank_sources(&entry.sources, options.preferred_region.as_deref());
    let mut failures = SourceFailures::default();

    for source in ranked {
        check_cancelled(cancel)?;
        let display_url = sanitize_location_for_error(&source.url);
        let parsed = match policy.parse(&source.url) {
            Ok(u) => u,
            Err(err) => {
                failures.record(&display_url, err);
                continue;
            }
        };

        validate_staging_paths(staging_dir, &[&part_path, &final_path])?;
        let existing_len = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        let resume_offset = if existing_len > 0 && existing_len < entry.size_bytes {
            existing_len
        } else {
            if existing_len >= entry.size_bytes {
                // Might already be complete in `.part` — check before deleting!
                if existing_len == entry.size_bytes {
                    if let Ok(sha) =
                        verify_completed_file(&part_path, entry.size_bytes, &entry.sha256, cancel)
                    {
                        progress(existing_len, entry.size_bytes);
                        check_cancelled(cancel)?;
                        validate_staging_paths(staging_dir, &[&part_path, &final_path])?;
                        tx_engine::atomic_replace_file_with_tx_id(
                            &part_path,
                            &final_path,
                            download_id,
                        )?;
                        return Ok(DownloadedArtifact {
                            path: final_path,
                            source_url: source_provenance(&parsed),
                            size_bytes: entry.size_bytes,
                            sha256: sha,
                            resumed_from_bytes: existing_len,
                            failed_sources: failures.messages,
                        });
                    }
                }
                check_cancelled(cancel)?;
                let _ = fs::remove_file(&part_path);
            }
            0
        };

        // Don't discard a partial file to probe a mirror. Even after confirmation
        // wait for an actual full response before replacing the old progress.
        let restart =
            resume_offset > 0 && options.resume_policy == ResumePolicy::RestartAt(resume_offset);
        let protected = resume_offset > 0 && options.resume_policy != ResumePolicy::AllowRestart;
        let request = policy.get(
            parsed.clone(),
            if restart { 0 } else { resume_offset },
            Duration::from_secs(options.timeout_secs),
        );
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(InstallerError::Cancelled),
            response = request => response,
        };
        let resp = match result {
            Ok(r) => r,
            Err(err) => {
                failures.record(&display_url, err);
                continue;
            }
        };

        let status = resp.status();
        if status.is_redirection() {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(sanitize_location_for_error)
                .unwrap_or_else(|| "unknown".into());
            failures.record(
                &display_url,
                InstallerError::RedirectBlocked(format!("HTTP {} -> {loc}", status.as_u16())),
            );
            continue;
        }

        validate_staging_paths(staging_dir, &[&part_path, &final_path])?;
        let (append_mode, actual_resumed) = match status {
            StatusCode::OK | StatusCode::RANGE_NOT_SATISFIABLE if protected && !restart => {
                return Err(InstallerError::ResumeUnsupported(resume_offset));
            }
            StatusCode::PARTIAL_CONTENT if resume_offset > 0 && !restart => {
                let valid_range = resp
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|cr| {
                        cr == format!(
                            "bytes {resume_offset}-{}/{}",
                            entry.size_bytes - 1,
                            entry.size_bytes
                        )
                    });
                if valid_range {
                    (true, resume_offset)
                } else if protected {
                    return Err(InstallerError::ResumeUnsupported(resume_offset));
                } else {
                    let _ = fs::remove_file(&part_path);
                    failures.record(
                        &display_url,
                        InstallerError::BadResponse("Content-Range 与续传偏移不匹配".into()),
                    );
                    continue;
                }
            }
            StatusCode::OK => {
                if protected
                    && (!restart
                        || partial_download_size(staging_dir, download_id)? != resume_offset)
                {
                    return Err(InstallerError::ResumeUnsupported(resume_offset));
                }
                (false, 0)
            }
            other => {
                failures.record(
                    &display_url,
                    InstallerError::BadResponse(format!("HTTP {}", other.as_u16())),
                );
                continue;
            }
        };

        if restart && resp.content_length().is_some_and(|n| n != entry.size_bytes) {
            return Err(InstallerError::BadResponse(
                "完整响应与清单大小不符，已保留进度".into(),
            ));
        }
        let mut resp = resp;
        let write_res: Result<()> = async {
            let mut file = if append_mode {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&part_path)?
            } else {
                OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&part_path)?
            };
            let mut written = actual_resumed;
            progress(written, entry.size_bytes);
            loop {
                let chunk = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(InstallerError::Cancelled),
                    chunk = resp.chunk() => chunk.map_err(|e|InstallerError::Http(e.without_url()))?,
                };
                let Some(chunk) = chunk else { break };

                written = written.saturating_add(chunk.len() as u64);
                if written > entry.size_bytes || written > options.max_artifact_bytes {
                    return Err(InstallerError::IntegrityMismatch(format!(
                        "下载流字节数 ({written}) 超过声明上限 ({})",
                        entry.size_bytes
                    )));
                }
                file.write_all(&chunk)?;
                progress(written, entry.size_bytes);
            }
            file.sync_all()?;
            // An early EOF without a Content-Length is an interrupted stream.
            // Keep the bytes and verify the complete digest only after recovery.
            if written < entry.size_bytes && options.resume_policy != ResumePolicy::AllowRestart {
                return Err(InstallerError::BadResponse("下载提前中断，已保留进度".into()));
            }
            Ok(())
        }
        .await;

        if let Err(err) = write_res {
            if matches!(err, InstallerError::Cancelled) {
                return Err(err);
            }
            if matches!(err, InstallerError::IntegrityMismatch(_)) {
                let _ = fs::remove_file(&part_path);
            }
            failures.record(&display_url, err);
            continue;
        }

        validate_staging_paths(staging_dir, &[&part_path, &final_path])?;
        match verify_completed_file(&part_path, entry.size_bytes, &entry.sha256, cancel) {
            Ok(sha) => {
                check_cancelled(cancel)?;
                validate_staging_paths(staging_dir, &[&part_path, &final_path])?;
                tx_engine::atomic_replace_file_with_tx_id(&part_path, &final_path, download_id)?;
                return Ok(DownloadedArtifact {
                    path: final_path,
                    source_url: source_provenance(&parsed),
                    size_bytes: entry.size_bytes,
                    sha256: sha,
                    resumed_from_bytes: actual_resumed,
                    failed_sources: failures.messages,
                });
            }
            Err(InstallerError::Cancelled) => return Err(InstallerError::Cancelled),
            Err(err) => {
                let _ = retry_transient_fs(|| fs::remove_file(&part_path));
                failures.record(&display_url, err);
            }
        }
    }

    Err(InstallerError::AllSourcesFailed {
        detail: failures.messages.join("；"),
        last: failures.last,
    })
}

/// Offline local package import (ZERO network): enforces size ceiling, streams copy while
/// computing SHA-256 in one pass (avoiding whole-file RAM buffering), validates optional expected
/// size & SHA-256, and stages an immutable verified copy in `staging_dir`.
pub fn import_local_package(
    local_path: &Path,
    expected_size_bytes: Option<u64>,
    expected_sha256: Option<&str>,
    staging_dir: &Path,
    import_id: &str,
) -> Result<DownloadedArtifact> {
    import_local_package_with_limit(
        local_path,
        expected_size_bytes,
        expected_sha256,
        staging_dir,
        import_id,
        DEFAULT_MAX_ARTIFACT_BYTES,
    )
}

pub fn import_local_package_with_limit(
    local_path: &Path,
    expected_size_bytes: Option<u64>,
    expected_sha256: Option<&str>,
    staging_dir: &Path,
    import_id: &str,
    max_bytes: u64,
) -> Result<DownloadedArtifact> {
    import_with_limit(
        local_path,
        expected_size_bytes,
        expected_sha256,
        staging_dir,
        import_id,
        max_bytes,
        &CancellationToken::new(),
    )
}

#[derive(Default)]
struct SourceFailures {
    messages: Vec<String>,
    last: Option<Box<InstallerError>>,
}

impl SourceFailures {
    fn record(&mut self, origin: &str, error: InstallerError) {
        self.messages.push(format!("{origin}: {error}"));
        self.last = Some(Box::new(error));
    }
}

fn check_cancelled(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        Err(InstallerError::Cancelled)
    } else {
        Ok(())
    }
}

pub fn import_local_package_controlled(
    local_path: &Path,
    expected_size_bytes: Option<u64>,
    expected_sha256: Option<&str>,
    staging_dir: &Path,
    import_id: &str,
    cancel: &CancellationToken,
) -> Result<DownloadedArtifact> {
    import_with_limit(
        local_path,
        expected_size_bytes,
        expected_sha256,
        staging_dir,
        import_id,
        DEFAULT_MAX_ARTIFACT_BYTES,
        cancel,
    )
}

fn import_with_limit(
    local_path: &Path,
    expected_size_bytes: Option<u64>,
    expected_sha256: Option<&str>,
    staging_dir: &Path,
    import_id: &str,
    max_bytes: u64,
    cancel: &CancellationToken,
) -> Result<DownloadedArtifact> {
    check_cancelled(cancel)?;
    use sha2::{Digest, Sha256};
    use std::io::{BufReader, BufWriter, Read};

    validate_id(import_id)?;
    let physical = tx_engine::checked_path(local_path)?;
    if !physical.is_file() {
        return Err(InstallerError::PreconditionFailed(format!(
            "离线安装包不存在或不是文件: {}",
            physical.display()
        )));
    }
    let meta_len = fs::metadata(&physical)?.len();
    if meta_len > max_bytes {
        return Err(InstallerError::PreconditionFailed(format!(
            "离线安装包大小（{meta_len} 字节）超过允许上限（{max_bytes} 字节），已拒绝导入。"
        )));
    }
    if let Some(exp_size) = expected_size_bytes {
        if meta_len != exp_size {
            return Err(InstallerError::IntegrityMismatch(format!(
                "离线包大小不符：期望 {exp_size} 字节，实际 {meta_len} 字节"
            )));
        }
    }

    let part_copy = staging_dir.join(format!("{import_id}.import.part"));
    let staged_copy = staging_dir.join(format!("{import_id}.verified"));
    validate_staging_paths(staging_dir, &[&part_copy, &staged_copy])?;
    create_synced_directories(staging_dir)?;
    let _ = fs::remove_file(&part_copy);

    let mut reader = BufReader::new(fs::File::open(&physical)?);
    let mut writer = BufWriter::new(fs::File::create(&part_copy)?);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut copied: u64 = 0;

    let stream_res: Result<()> = (|| {
        loop {
            check_cancelled(cancel)?;
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            copied = copied.saturating_add(n as u64);
            if copied > max_bytes {
                return Err(InstallerError::PreconditionFailed(format!(
                    "离线安装包读取字节数（{copied}）超过允许上限（{max_bytes}），已中止导入。"
                )));
            }
            hasher.update(&buf[..n]);
            writer.write_all(&buf[..n])?;
        }
        writer.flush()?;
        writer
            .into_inner()
            .map_err(|e| e.into_error())?
            .sync_all()?;
        Ok(())
    })();

    if let Err(err) = stream_res {
        let _ = fs::remove_file(&part_copy);
        return Err(err);
    }

    let sha = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();

    if let Some(exp_size) = expected_size_bytes {
        if copied != exp_size {
            let _ = fs::remove_file(&part_copy);
            return Err(InstallerError::IntegrityMismatch(format!(
                "离线包实际读取大小不符：期望 {exp_size} 字节，实际 {copied} 字节"
            )));
        }
    }
    if let Some(exp_sha) = expected_sha256 {
        if !sha.eq_ignore_ascii_case(exp_sha) {
            let _ = fs::remove_file(&part_copy);
            return Err(InstallerError::IntegrityMismatch(format!(
                "离线包 SHA-256 不一致：期望 {exp_sha}，实际 {sha}"
            )));
        }
    }

    if cancel.is_cancelled() {
        fs::remove_file(&part_copy)?;
        return Err(InstallerError::Cancelled);
    }
    validate_staging_paths(staging_dir, &[&part_copy, &staged_copy])?;
    tx_engine::atomic_replace_file_with_tx_id(&part_copy, &staged_copy, import_id)?;
    Ok(DownloadedArtifact {
        path: staged_copy,
        source_url: format!("local-file://{}", physical.display()),
        size_bytes: copied,
        sha256: sha,
        resumed_from_bytes: 0,
        failed_sources: Vec::new(),
    })
}

/// Inspect one Location header without following it, downloading the HTML,
/// or allowing the response to change the caller's trust policy.
pub async fn probe_https_redirect(
    raw: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<Url> {
    let url = Url::parse(raw).map_err(|e| InstallerError::InvalidUrl(e.to_string()))?;
    let policy = AddressPolicy::PublicHttps;
    policy
        .validate(&url)
        .map_err(|msg| InstallerError::InvalidUrl(msg.into()))?;
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(InstallerError::Cancelled),
        res = PinnedClients::shared().get(
            policy, &url, HeaderMap::new(), Duration::from_secs(timeout_secs.max(1)),
        ) => res.map_err(|error| match error {
            http_transport::TransportError::Http(e) => InstallerError::Http(e.without_url()),
            http_transport::TransportError::Policy(msg) => InstallerError::InvalidUrl(msg.into()),
            http_transport::TransportError::Dns => InstallerError::Dns,
        })?,
    };
    http_transport::redirect_target(&response)
        .filter(|target| response.status() == StatusCode::FOUND && policy.validate(target).is_ok())
        .ok_or_else(|| InstallerError::BadResponse("发布页未返回有效的 HTTPS 跳转。".into()))
}

/// Fetch a bounded response body over strict public HTTPS with zero redirects and cancellation.
/// Used by manifest-pinned hot-update flows (such as remote i18n localization packs).
pub async fn fetch_bounded_bytes_controlled(
    raw_url: &str,
    max_bytes: usize,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, String)> {
    fetch_bounded_bytes_with_policy(
        raw_url,
        max_bytes,
        timeout_secs,
        AddressPolicy::PublicHttps,
        cancel,
    )
    .await
}

/// Fetch a bounded response body using an explicit `AddressPolicy` (zero redirects, cancellable).
pub async fn fetch_bounded_bytes_with_policy(
    raw_url: &str,
    max_bytes: usize,
    timeout_secs: u64,
    address_policy: AddressPolicy,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, String)> {
    fetch_bounded_bytes_with_options(
        PinnedClients::shared(),
        raw_url,
        max_bytes,
        timeout_secs,
        address_policy,
        &[],
        false,
        None,
        cancel,
    )
    .await
    .map(|(bytes, origin, _)| (bytes, origin))
}

/// Compatibility snapshots can use an authenticated origin's time alongside
/// their signature. Never rely on a proxy, redirect or loopback Date header.
pub async fn fetch_bounded_bytes_with_https_date(
    raw_url: &str,
    max_bytes: usize,
    timeout_secs: u64,
    address_policy: AddressPolicy,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, Option<String>)> {
    fetch_bounded_bytes_with_options(
        PinnedClients::shared(),
        raw_url,
        max_bytes,
        timeout_secs,
        address_policy,
        &[],
        false,
        None,
        cancel,
    )
    .await
    .map(|(bytes, _, date)| (bytes, date))
}

/// Fetch a bounded response body allowing up to `MAX_REDIRECTS` redirects within the same origin
/// or explicitly allowlisted HTTPS hosts (including `*.domain` proxy subdomains).
#[allow(clippy::too_many_arguments)]
pub async fn fetch_bounded_bytes_with_redirects(
    raw_url: &str,
    max_bytes: usize,
    timeout_secs: u64,
    address_policy: AddressPolicy,
    allowed_redirect_hosts: &[String],
    accept_header: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, String)> {
    fetch_bounded_bytes_with_options(
        PinnedClients::shared(),
        raw_url,
        max_bytes,
        timeout_secs,
        address_policy,
        allowed_redirect_hosts,
        true,
        accept_header,
        cancel,
    )
    .await
    .map(|(bytes, origin, _)| (bytes, origin))
}

#[allow(clippy::too_many_arguments)]
async fn fetch_bounded_bytes_with_options(
    pool: &PinnedClients,
    raw_url: &str,
    max_bytes: usize,
    timeout_secs: u64,
    address_policy: AddressPolicy,
    allowed_redirect_hosts: &[String],
    allow_redirects: bool,
    accept_header: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, String, Option<String>)> {
    check_cancelled(cancel)?;
    let mut url =
        Url::parse(raw_url.trim()).map_err(|e| InstallerError::InvalidUrl(e.to_string()))?;
    address_policy
        .validate(&url)
        .map_err(|e| InstallerError::InvalidUrl(e.into()))?;
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let mut headers = HeaderMap::new();
    if let Some(accept) = accept_header {
        if let Ok(val) = HeaderValue::from_str(accept) {
            headers.insert(reqwest::header::ACCEPT, val);
        }
    }
    let mut response = {
        let mut hops = 0usize;
        loop {
            let request = pool.get(address_policy, &url, headers.clone(), timeout);
            let resp = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(InstallerError::Cancelled),
                res = request => res.map_err(|e| match e {
                    http_transport::TransportError::Http(e) => InstallerError::Http(e.without_url()),
                    http_transport::TransportError::Policy(msg) => InstallerError::InvalidUrl(msg.into()),
                    http_transport::TransportError::Dns => InstallerError::Dns,
                })?,
            };
            if allow_redirects && hops < MAX_REDIRECTS {
                if let Some(next) = http_transport::redirect_target(&resp) {
                    let allowed = address_policy.validate(&next).is_ok()
                        && (url.origin() == next.origin()
                            || (next.scheme() == "https"
                                && next.host_str().is_some_and(|host| {
                                    allowed_redirect_hosts
                                        .iter()
                                        .any(|h| host_matches_allowed_redirect(host, h))
                                })));
                    if allowed {
                        url = next;
                        hops += 1;
                        continue;
                    }
                }
            }
            break resp;
        }
    };
    let status = response.status();
    if status.is_redirection() {
        let loc = response
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(sanitize_location_for_error)
            .unwrap_or_else(|| "unknown".into());
        return Err(InstallerError::RedirectBlocked(format!(
            "HTTP {} -> {loc}",
            status.as_u16()
        )));
    }
    if status != StatusCode::OK {
        return Err(InstallerError::BadResponse(format!(
            "HTTP {}",
            status.as_u16()
        )));
    }
    if let Some(declared) = response.content_length() {
        if declared > max_bytes as u64 {
            return Err(InstallerError::PreconditionFailed(format!(
                "响应声明大小（{declared} 字节）超过允许上限（{max_bytes} 字节）。"
            )));
        }
    }
    let mut out = Vec::new();
    loop {
        let next_chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(InstallerError::Cancelled),
            chunk = response.chunk() => chunk.map_err(|e| InstallerError::Http(e.without_url()))?,
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(InstallerError::PreconditionFailed(format!(
                "响应体实际大小超过允许上限（{max_bytes} 字节）。"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    let date = if address_policy == AddressPolicy::PublicHttps
        && !allow_redirects
        && url.scheme() == "https"
    {
        response
            .headers()
            .get(reqwest::header::DATE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    } else {
        None
    };
    Ok((out, source_provenance(&url), date))
}

#[cfg(test)]
mod network_tests;
