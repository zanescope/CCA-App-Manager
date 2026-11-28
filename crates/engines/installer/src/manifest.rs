//! Open `CatalogManifest` schema and manifest-vs-mirror trust separation.
//!
//! Public repository ships ZERO proprietary binaries or private CDN domains.
//! Callers supply a trusted manifest digest (pinned at build time by downstream flavors or
//! explicitly trusted by the user) so a compromised mirror replacing both package and hash
//! cannot spoof trusted provenance.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tx_engine::sha256_hex;

use crate::{InstallerError, Result};

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CatalogAppKind {
    Desktop,
    Cli,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum InstallerKind {
    PortableZip,
    NativeInstaller,
    CliBinary,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSource {
    pub kind: String,
    #[serde(default)]
    pub region_hint: Option<String>,
    #[serde(default)]
    pub priority: u32,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogAppEntry {
    pub id: String,
    pub kind: CatalogAppKind,
    pub platform: String,
    pub version: String,
    pub installer_kind: InstallerKind,
    pub size_bytes: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_product_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_name: Option<String>,
    pub sources: Vec<CatalogSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogManifest {
    pub schema_version: u32,
    pub published_at: String,
    pub apps: Vec<CatalogAppEntry>,
    /// Cross-origin CDN redirects are opt-in and covered by the manifest digest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_redirect_hosts: Vec<String>,
}

/// Separate trust evidence for the catalog manifest itself (independent from download mirrors).
#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ManifestProvenance {
    /// Manifest bytes matched an independently pinned SHA-256 digest (e.g., build-time flavor or user pin).
    TrustedPinnedDigest {
        source_label: String,
        manifest_sha256: String,
    },
    /// Manifest or archive was supplied locally by the user (local provenance, never claims official publisher).
    UserSuppliedLocal {
        source_path: PathBuf,
        manifest_sha256: String,
    },
    /// Manifest was fetched without an independent pinned digest; cannot certify official provenance.
    UnverifiedRemote {
        source_label: String,
        manifest_sha256: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct CatalogTrustPolicy {
    /// Independently trusted SHA-256 digest of the manifest bytes.
    pub expected_manifest_sha256: Option<String>,
    /// If `true`, reject any manifest that does not carry a matching `expected_manifest_sha256`.
    pub require_pinned_digest: bool,
}

#[derive(Debug, Clone)]
pub struct VerifiedCatalog {
    pub manifest: CatalogManifest,
    pub manifest_sha256: String,
    pub provenance: ManifestProvenance,
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn validate_manifest_structure(manifest: &CatalogManifest) -> Result<()> {
    if manifest.schema_version != 1 {
        return Err(InstallerError::InvalidManifest(format!(
            "不支持的清单 schemaVersion: {}",
            manifest.schema_version
        )));
    }
    if manifest.apps.is_empty() {
        return Err(InstallerError::InvalidManifest(
            "清单中未包含任何应用条目".into(),
        ));
    }
    for host in &manifest.allowed_redirect_hosts {
        if host.is_empty()
            || host.contains(['/', ':', '@', '*', '?', '#', '\\'])
            || url::Host::parse(host).is_err()
        {
            return Err(InstallerError::InvalidManifest(
                "重定向白名单仅接受完整的 CDN 主机名。".into(),
            ));
        }
    }
    for app in &manifest.apps {
        if app.id.trim().is_empty() || app.version.trim().is_empty() {
            return Err(InstallerError::InvalidManifest(
                "清单条目缺少有效的 id 或 version".into(),
            ));
        }
        if app.size_bytes == 0 {
            return Err(InstallerError::InvalidManifest(format!(
                "条目 {} 的 sizeBytes 不能为 0",
                app.id
            )));
        }
        if !is_valid_sha256_hex(&app.sha256) {
            return Err(InstallerError::InvalidManifest(format!(
                "条目 {} 的 sha256 格式无效（需 64 位十六进制）",
                app.id
            )));
        }
        if app.sources.is_empty() {
            return Err(InstallerError::InvalidManifest(format!(
                "条目 {} 缺少下载源列表",
                app.id
            )));
        }
        for source in &app.sources {
            crate::downloader::validate_download_url(&source.url)?;
        }
    }
    Ok(())
}

/// Verify raw catalog manifest bytes against `trust_policy` before parsing or trusting
/// any download URLs or artifact hashes inside the manifest.
pub fn verify_and_parse_manifest(
    raw_bytes: &[u8],
    source_label: &str,
    local_source_path: Option<PathBuf>,
    trust_policy: &CatalogTrustPolicy,
) -> Result<VerifiedCatalog> {
    let actual_sha = sha256_hex(raw_bytes);

    let provenance = match (&trust_policy.expected_manifest_sha256, local_source_path) {
        (Some(expected), _) => {
            if !is_valid_sha256_hex(expected) {
                return Err(InstallerError::InvalidManifest(
                    "配置的清单期望摘要不是有效的 64 位 SHA-256".into(),
                ));
            }
            if !actual_sha.eq_ignore_ascii_case(expected) {
                return Err(InstallerError::ManifestTrustMismatch {
                    expected: expected.to_ascii_lowercase(),
                    actual: actual_sha,
                });
            }
            ManifestProvenance::TrustedPinnedDigest {
                source_label: source_label.to_string(),
                manifest_sha256: actual_sha.clone(),
            }
        }
        (None, _) if trust_policy.require_pinned_digest => {
            return Err(InstallerError::InvalidManifest(
                "当前策略要求提供独立信任的清单摘要，已拒绝未经校验的清单".into(),
            ));
        }
        (None, Some(path)) => ManifestProvenance::UserSuppliedLocal {
            source_path: path,
            manifest_sha256: actual_sha.clone(),
        },
        (None, None) => ManifestProvenance::UnverifiedRemote {
            source_label: source_label.to_string(),
            manifest_sha256: actual_sha.clone(),
        },
    };

    let manifest: CatalogManifest = serde_json::from_slice(raw_bytes)?;
    validate_manifest_structure(&manifest)?;

    Ok(VerifiedCatalog {
        manifest,
        manifest_sha256: actual_sha,
        provenance,
    })
}

impl VerifiedCatalog {
    pub fn find_entry(&self, app_id: &str, platform: &str) -> Option<&CatalogAppEntry> {
        self.manifest
            .apps
            .iter()
            .find(|a| a.id == app_id && a.platform == platform)
    }
}
