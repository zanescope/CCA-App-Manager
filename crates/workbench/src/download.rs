//! Fetch verified open software catalogs and download one artifact from a user-selected source.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use chrono::Utc;
use fs_guard::is_symlink_or_reparse;
use installer::{
    download_verified_artifact_controlled, fetch_bounded_bytes_with_policy,
    verify_and_parse_manifest, AddressPolicy, CatalogAppKind, CatalogSource, CatalogTrustPolicy,
    DownloadOptions, InstallerKind,
};
use serde::{Deserialize, Serialize};
use tx_engine::{file_sha256_hex, next_tx_id, AuditRecord};
use url::Url;

use crate::{
    coordinator::OperationCoordinator, operation_guard::OperationPhase, ErrorCode, WorkbenchError,
};

const MAX_CATALOG_MANIFEST_BYTES: usize = 512 * 1024;
const CATALOG_FETCH_TIMEOUT_SECS: u64 = 20;

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSourceInfo {
    pub kind: String,
    pub region_hint: Option<String>,
    pub priority: u32,
    pub host: String,
    pub url: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogArtifactSummary {
    pub id: String,
    pub kind: CatalogAppKind,
    pub platform: String,
    pub version: String,
    pub installer_kind: InstallerKind,
    pub size_bytes: u64,
    pub sha256: String,
    pub release_notes_url: Option<String>,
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
pub struct CatalogDownloadResult {
    pub app_id: String,
    pub version: String,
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

fn sanitize_url_without_query(raw: &str) -> String {
    match Url::parse(raw.trim()) {
        Ok(mut url) => {
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        }
        Err(_) => "<invalid-url>".into(),
    }
}

fn validate_mirror_prefix(raw: &str) -> Result<String, WorkbenchError> {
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
    AddressPolicy::PublicHttps
        .validate(&parsed)
        .map_err(|msg| WorkbenchError::precondition(format!("镜像代理前缀不受允许：{msg}")))?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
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

fn resolve_with_mirror_prefix(
    target_url: &str,
    mirror_prefix: Option<&str>,
) -> Result<String, WorkbenchError> {
    let trimmed_target = target_url.trim();
    let parsed_target = Url::parse(trimmed_target)
        .map_err(|_| WorkbenchError::precondition("目标地址必须是合法的公网 HTTPS URL。"))?;
    AddressPolicy::PublicHttps
        .validate(&parsed_target)
        .map_err(|msg| WorkbenchError::precondition(format!("目标地址不受允许：{msg}")))?;

    let Some(raw_prefix) = mirror_prefix.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(trimmed_target.to_string());
    };
    let prefix = validate_mirror_prefix(raw_prefix)?;
    if trimmed_target.starts_with(&prefix) {
        return Ok(trimmed_target.to_string());
    }
    let combined = format!("{prefix}{trimmed_target}");
    let parsed_combined = Url::parse(&combined)
        .map_err(|_| WorkbenchError::precondition("拼接镜像代理后的下载地址无效。"))?;
    AddressPolicy::PublicHttps
        .validate(&parsed_combined)
        .map_err(|msg| WorkbenchError::precondition(format!("镜像代理目标地址不受允许：{msg}")))?;
    Ok(combined)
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

fn infer_artifact_extension(
    source_url: &str,
    installer_kind: InstallerKind,
    platform: &str,
) -> &'static str {
    if let Ok(url) = Url::parse(source_url) {
        if let Some(last) = url.path_segments().and_then(|mut segs| segs.next_back()) {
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
                ".dmg"
            } else {
                ".AppImage"
            }
        }
    }
}

fn build_export_filename(
    app_id: &str,
    version: &str,
    platform: &str,
    source_url: &str,
    installer_kind: InstallerKind,
) -> String {
    let ext = infer_artifact_extension(source_url, installer_kind, platform);
    format!(
        "{}-{}-{}{}",
        sanitize_filename_segment(app_id),
        sanitize_filename_segment(version),
        sanitize_filename_segment(platform),
        ext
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

fn export_verified_to_downloads(
    verified_src: &Path,
    downloads_dir: &Path,
    preferred_name: &str,
    expected_sha256: &str,
) -> Result<(String, PathBuf), WorkbenchError> {
    if !downloads_dir.exists() {
        fs::create_dir_all(downloads_dir)?;
    }
    if is_symlink_or_reparse(downloads_dir)? || !downloads_dir.is_dir() {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "系统下载目录为符号链接或无效目录，已跳过导出。",
        ));
    }

    let (stem, ext) = split_stem_ext(preferred_name);
    for attempt in 1..=200u32 {
        let candidate_name = if attempt == 1 {
            preferred_name.to_string()
        } else {
            format!("{stem}-{attempt}{ext}")
        };
        let target = downloads_dir.join(&candidate_name);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if !meta.file_type().is_symlink()
                && meta.is_file()
                && file_sha256_hex(&target)
                    .is_ok_and(|sha| sha.eq_ignore_ascii_case(expected_sha256))
            {
                return Ok((candidate_name, target));
            }
            continue;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut dst) => {
                let mut src = fs::File::open(verified_src)?;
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

impl OperationCoordinator {
    /// Fetch and validate a remote `CatalogManifest` strictly on explicit user action.
    /// Uses ONLY the specified source (optionally via a user-selected HTTPS mirror prefix)
    /// without silent fallback to another host.
    pub async fn fetch_catalog_manifest(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: Option<&str>,
        mirror_prefix: Option<&str>,
    ) -> Result<FetchedCatalogManifest, WorkbenchError> {
        let guard = self
            .operation_tracker
            .enter("catalog-fetch", "", OperationPhase::Preparing);
        let cleaned_pin = expected_manifest_sha256
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        if let Some(pin) = &cleaned_pin {
            if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(WorkbenchError::precondition(
                    "清单 SHA-256 钉扎摘要必须为 64 位十六进制字符。",
                ));
            }
        }
        let effective_url = resolve_with_mirror_prefix(manifest_url, mirror_prefix)?;
        guard.transition(OperationPhase::Downloading)?;
        let (bytes, provenance_url) = fetch_bounded_bytes_with_policy(
            &effective_url,
            MAX_CATALOG_MANIFEST_BYTES,
            CATALOG_FETCH_TIMEOUT_SECS,
            AddressPolicy::PublicHttps,
            guard.token(),
        )
        .await?;
        guard.transition(OperationPhase::Verifying)?;
        let raw_catalog = String::from_utf8(bytes)
            .map_err(|_| WorkbenchError::precondition("远程软件清单不是有效的 UTF-8 JSON。"))?;
        let verified = verify_and_parse_manifest(
            raw_catalog.as_bytes(),
            &provenance_url,
            None,
            &CatalogTrustPolicy {
                expected_manifest_sha256: cleaned_pin.clone(),
                require_pinned_digest: cleaned_pin.is_some(),
            },
        )?;
        let apps = verified
            .manifest
            .apps
            .iter()
            .map(|entry| CatalogArtifactSummary {
                id: entry.id.clone(),
                kind: entry.kind,
                platform: entry.platform.clone(),
                version: entry.version.clone(),
                installer_kind: entry.installer_kind,
                size_bytes: entry.size_bytes,
                sha256: entry.sha256.to_ascii_lowercase(),
                release_notes_url: entry.release_notes_url.clone(),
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
        let guard = self
            .operation_tracker
            .enter("catalog-download", "", OperationPhase::Preparing);
        let catalog = verify_and_parse_manifest(
            catalog.as_bytes(),
            "user-pinned",
            None,
            &CatalogTrustPolicy {
                expected_manifest_sha256: Some(manifest_sha256.into()),
                require_pinned_digest: true,
            },
        )?;
        let mut matches = catalog
            .manifest
            .apps
            .iter()
            .filter(|a| a.id == app_id && a.version == version && a.platform == platform);
        let entry = matches
            .next()
            .ok_or_else(|| WorkbenchError::precondition("清单中没有所选应用、版本与平台。"))?;
        if matches.next().is_some() {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "清单包含多个匹配所选应用、版本与平台的条目。",
            ));
        }
        let id = entry.sha256.to_ascii_lowercase();
        let staging = self.shared_state.base_dir().join("downloads");
        // A content-addressed slot permits a later operation to resume a partial transfer.
        // Serialize writers across workbench instances as well as within this process.
        let _lock = self.shared_state.try_acquire_lock(
            &staging.join(&id),
            &self.flavor_id,
            &id,
            "catalog-download",
        )?;
        let options = DownloadOptions {
            allowed_redirect_hosts: catalog
                .manifest
                .allowed_redirect_hosts
                .iter()
                .map(|host| {
                    url::Host::parse(host)
                        .map(|h| h.to_string())
                        .map_err(|e| WorkbenchError::precondition(e.to_string()))
                })
                .collect::<Result<_, _>>()?,
            ..DownloadOptions::default()
        };
        guard.transition(OperationPhase::Downloading)?;
        let artifact = download_verified_artifact_controlled(
            entry,
            &staging,
            &id,
            &options,
            guard.token(),
            &|received, total| guard.report_bytes(received, total),
        )
        .await?;
        // A completed, verified content-addressed artifact remains reusable if cancellation
        // wins this last race; an interrupted operation never hands the path to its caller.
        guard.transition(OperationPhase::Finishing)?;
        Ok(artifact.path)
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
        let guard = self
            .operation_tracker
            .enter("catalog-download", "", OperationPhase::Preparing);
        let parsed = verify_and_parse_manifest(
            catalog.as_bytes(),
            "user-pinned",
            None,
            &CatalogTrustPolicy {
                expected_manifest_sha256: Some(manifest_sha256.into()),
                require_pinned_digest: true,
            },
        )?;
        let mut matches = parsed
            .manifest
            .apps
            .iter()
            .filter(|a| a.id == app_id && a.version == version && a.platform == platform);
        let original_entry = matches
            .next()
            .ok_or_else(|| WorkbenchError::precondition("清单中没有所选应用、版本与平台。"))?;
        if matches.next().is_some() {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "清单包含多个匹配所选应用、版本与平台的条目。",
            ));
        }

        let chosen_source: CatalogSource =
            match selected_source_url.map(str::trim).filter(|s| !s.is_empty()) {
                Some(url) => original_entry
                    .sources
                    .iter()
                    .find(|s| s.url == url)
                    .cloned()
                    .ok_or_else(|| {
                        WorkbenchError::precondition("所选下载源不在当前软件清单的条目中。")
                    })?,
                None => original_entry
                    .sources
                    .iter()
                    .min_by_key(|s| s.priority)
                    .cloned()
                    .ok_or_else(|| WorkbenchError::precondition("该条目缺少可用下载源。"))?,
            };
        let original_source_url = chosen_source.url.clone();
        let resolved_url = resolve_with_mirror_prefix(&original_source_url, mirror_prefix)?;
        let mut single_source_entry = original_entry.clone();
        single_source_entry.sources = vec![CatalogSource {
            url: resolved_url,
            ..chosen_source
        }];

        let id = single_source_entry.sha256.to_ascii_lowercase();
        let staging = self.shared_state.base_dir().join("downloads");
        let _lock = self.shared_state.try_acquire_lock(
            &staging.join(&id),
            &self.flavor_id,
            &id,
            "catalog-download",
        )?;
        let options = DownloadOptions {
            preferred_region: None,
            allowed_redirect_hosts: parsed
                .manifest
                .allowed_redirect_hosts
                .iter()
                .map(|host| {
                    url::Host::parse(host)
                        .map(|h| h.to_string())
                        .map_err(|e| WorkbenchError::precondition(e.to_string()))
                })
                .collect::<Result<_, _>>()?,
            ..DownloadOptions::default()
        };

        guard.transition(OperationPhase::Downloading)?;
        let artifact = download_verified_artifact_controlled(
            &single_source_entry,
            &staging,
            &id,
            &options,
            guard.token(),
            &|received, total| guard.report_bytes(received, total),
        )
        .await?;

        guard.transition(OperationPhase::Finishing)?;
        let preferred_name = build_export_filename(
            &single_source_entry.id,
            &single_source_entry.version,
            &single_source_entry.platform,
            &original_source_url,
            single_source_entry.installer_kind,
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
        let clean_source = sanitize_url_without_query(&artifact.source_url);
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
                "已从所选源下载并校验 {} {}（{} 字节，来源 {}）",
                single_source_entry.id,
                single_source_entry.version,
                artifact.size_bytes,
                clean_source
            ),
            files: Vec::new(),
        })?;

        Ok(CatalogDownloadResult {
            app_id: single_source_entry.id,
            version: single_source_entry.version,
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};
    use std::{fs, sync::Arc};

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
            "community",
        ));
        let weak = Arc::downgrade(&coord);
        let old = Arc::new(std::sync::Mutex::new(String::new()));
        let remember = old.clone();
        coord.operation_tracker.set_progress_observer(move |p| {
            if p.phase == OperationPhase::Downloading && p.cancellable {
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
            if p.phase == OperationPhase::Downloading {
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
            "community",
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
                "26.1120.0",
                "windows-x64",
                "https://mirror.example.invalid/dl/codex-desktop/26.1120.0/Codex-win-x64.msix",
                InstallerKind::NativeInstaller,
            ),
            "codex-desktop-26.1120.0-windows-x64.msix"
        );
        assert_eq!(
            build_export_filename(
                "claude-desktop",
                "1.2.0",
                "windows-x64",
                "https://mirror.example.invalid/dl/claude-desktop/1.2.0/Claude-win.msixbundle",
                InstallerKind::NativeInstaller,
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
}
