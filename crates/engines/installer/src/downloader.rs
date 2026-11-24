//! Multi-source resumable downloader and offline local package importer.
//!
//! Security & reliability guarantees:
//! - Enforces `https://` for remote sources (plaintext `http://` only for loopback hosts)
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

use reqwest::header::{CONTENT_RANGE, LOCATION, RANGE};
use reqwest::redirect::Policy;
use reqwest::StatusCode;
use tx_engine::{create_synced_directories, file_sha256_hex, retry_transient_fs, validate_id};
use url::Url;

use crate::manifest::{CatalogAppEntry, CatalogSource};
use crate::{InstallerError, Result};

pub const DEFAULT_MAX_ARTIFACT_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub preferred_region: Option<String>,
    pub allowed_redirect_hosts: Vec<String>,
    pub timeout_secs: u64,
    pub max_artifact_bytes: u64,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            preferred_region: Some("cn".into()),
            allowed_redirect_hosts: Vec::new(),
            timeout_secs: 60,
            max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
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
    match Url::parse(raw.trim()) {
        Ok(u) => {
            let host = u.host_str().unwrap_or("unknown");
            match u.port() {
                Some(port) => format!("{}://{host}:{port}{}", u.scheme(), u.path()),
                None => format!("{}://{host}{}", u.scheme(), u.path()),
            }
        }
        Err(_) => "<redacted-location>".into(),
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

pub fn validate_download_url(raw: &str) -> Result<Url> {
    let parsed = Url::parse(raw.trim()).map_err(|e| InstallerError::InvalidUrl(e.to_string()))?;
    let Some(host) = parsed.host_str() else {
        return Err(InstallerError::InvalidUrl("下载地址缺少主机名".into()));
    };
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback_host(host) => {}
        "http" => {
            return Err(InstallerError::InvalidUrl(
                "远程下载源必须使用 https://（仅本机回环地址允许 http://）".into(),
            ));
        }
        other => {
            return Err(InstallerError::InvalidUrl(format!(
                "不支持的下载协议: {other}"
            )));
        }
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(InstallerError::InvalidUrl("下载地址不得内嵌凭据".into()));
    }
    Ok(parsed)
}

fn build_download_redirect_policy(allowed_hosts: Vec<String>) -> Policy {
    Policy::custom(move |attempt| {
        if attempt.previous().len() >= 3 {
            return attempt.stop();
        }
        let Some(prev) = attempt.previous().last() else {
            return attempt.stop();
        };
        let next = attempt.url();
        // Never downgrade HTTPS -> HTTP.
        if prev.scheme() == "https" && next.scheme() != "https" {
            return attempt.stop();
        }
        let Some(prev_host) = prev.host_str() else {
            return attempt.stop();
        };
        let Some(next_host) = next.host_str() else {
            return attempt.stop();
        };
        let same_origin = prev.scheme() == next.scheme()
            && prev_host.eq_ignore_ascii_case(next_host)
            && prev.port_or_known_default() == next.port_or_known_default();
        let allowlisted_https = next.scheme() == "https"
            && allowed_hosts
                .iter()
                .any(|h| h.eq_ignore_ascii_case(next_host));
        if same_origin || allowlisted_https {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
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

fn verify_completed_file(path: &Path, expected_size: u64, expected_sha256: &str) -> Result<String> {
    let actual_size = fs::metadata(path)?.len();
    if actual_size != expected_size {
        return Err(InstallerError::IntegrityMismatch(format!(
            "文件大小不符：期望 {expected_size} 字节，实际 {actual_size} 字节"
        )));
    }
    let actual_sha = file_sha256_hex(path)?;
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
    validate_id(download_id)?;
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
        if let Ok(sha) = verify_completed_file(&final_path, entry.size_bytes, &entry.sha256) {
            return Ok(DownloadedArtifact {
                path: final_path,
                source_url: "local-cache".into(),
                size_bytes: entry.size_bytes,
                sha256: sha,
                resumed_from_bytes: entry.size_bytes,
                failed_sources: Vec::new(),
            });
        }
        let _ = fs::remove_file(&final_path);
    }

    let ranked = rank_sources(&entry.sources, options.preferred_region.as_deref());
    let mut failed_sources = Vec::new();

    for source in ranked {
        let parsed = match validate_download_url(&source.url) {
            Ok(u) => u,
            Err(err) => {
                failed_sources.push(format!("{}: {err}", source.url));
                continue;
            }
        };

        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(options.timeout_secs))
            .redirect(build_download_redirect_policy(
                options.allowed_redirect_hosts.clone(),
            ))
            .user_agent("CCA-App-Manager/0.1.0");
        if parsed.host_str().is_some_and(is_loopback_host) {
            builder = builder.no_proxy();
        }
        let client = builder.build()?;

        let existing_len = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        let resume_offset = if existing_len > 0 && existing_len < entry.size_bytes {
            existing_len
        } else {
            if existing_len >= entry.size_bytes {
                // Might already be complete in `.part` — check before deleting!
                if existing_len == entry.size_bytes {
                    if let Ok(sha) =
                        verify_completed_file(&part_path, entry.size_bytes, &entry.sha256)
                    {
                        tx_engine::atomic_replace_file_with_tx_id(
                            &part_path,
                            &final_path,
                            download_id,
                        )?;
                        return Ok(DownloadedArtifact {
                            path: final_path,
                            source_url: source.url.clone(),
                            size_bytes: entry.size_bytes,
                            sha256: sha,
                            resumed_from_bytes: existing_len,
                            failed_sources,
                        });
                    }
                }
                let _ = fs::remove_file(&part_path);
            }
            0
        };

        let mut req = client.get(parsed.clone());
        if resume_offset > 0 {
            req = req.header(RANGE, format!("bytes={resume_offset}-"));
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                failed_sources.push(format!("{}: {err}", source.url));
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
            failed_sources.push(format!(
                "{}: {}",
                source.url,
                InstallerError::RedirectBlocked(format!("HTTP {} -> {loc}", status.as_u16()))
            ));
            continue;
        }

        let (append_mode, actual_resumed) = match status {
            StatusCode::PARTIAL_CONTENT if resume_offset > 0 => {
                let valid_range = resp
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|cr| cr.starts_with(&format!("bytes {resume_offset}-")));
                if valid_range {
                    (true, resume_offset)
                } else {
                    let _ = fs::remove_file(&part_path);
                    failed_sources.push(format!("{}: Content-Range 与续传偏移不匹配", source.url));
                    continue;
                }
            }
            StatusCode::OK => (false, 0),
            other => {
                failed_sources.push(format!("{}: HTTP {}", source.url, other.as_u16()));
                continue;
            }
        };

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
            while let Some(chunk) = resp.chunk().await? {
                written = written.saturating_add(chunk.len() as u64);
                if written > entry.size_bytes || written > options.max_artifact_bytes {
                    return Err(InstallerError::IntegrityMismatch(format!(
                        "下载流字节数 ({written}) 超过声明上限 ({})",
                        entry.size_bytes
                    )));
                }
                file.write_all(&chunk)?;
            }
            file.sync_all()?;
            Ok(())
        }
        .await;

        if let Err(err) = write_res {
            if matches!(err, InstallerError::IntegrityMismatch(_)) {
                let _ = fs::remove_file(&part_path);
            }
            failed_sources.push(format!("{}: {err}", source.url));
            continue;
        }

        match verify_completed_file(&part_path, entry.size_bytes, &entry.sha256) {
            Ok(sha) => {
                tx_engine::atomic_replace_file_with_tx_id(&part_path, &final_path, download_id)?;
                return Ok(DownloadedArtifact {
                    path: final_path,
                    source_url: source.url.clone(),
                    size_bytes: entry.size_bytes,
                    sha256: sha,
                    resumed_from_bytes: actual_resumed,
                    failed_sources,
                });
            }
            Err(err) => {
                let _ = retry_transient_fs(|| fs::remove_file(&part_path));
                failed_sources.push(format!("{}: {err}", source.url));
            }
        }
    }

    Err(InstallerError::AllSourcesFailed(failed_sources.join("；")))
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

    create_synced_directories(staging_dir)?;
    let part_copy = staging_dir.join(format!("{import_id}.import.part"));
    let staged_copy = staging_dir.join(format!("{import_id}.verified"));
    let _ = fs::remove_file(&part_copy);

    let mut reader = BufReader::new(fs::File::open(&physical)?);
    let mut writer = BufWriter::new(fs::File::create(&part_copy)?);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut copied: u64 = 0;

    let stream_res: Result<()> = (|| {
        loop {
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
