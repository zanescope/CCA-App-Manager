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
use tx_engine::{is_sha256_hex, sha256_hex};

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
    // Kept out of CatalogAppEntry: version and the legacy slot key remain
    // unchanged. Metadata is read only from the same digest-checked bytes.
    packages: std::collections::BTreeMap<String, CatalogPackageMetadata>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPackageMetadata {
    #[serde(
        default,
        deserialize_with = "declared",
        skip_serializing_if = "Option::is_none"
    )]
    pub app_version: Option<String>,
    #[serde(
        default,
        deserialize_with = "declared",
        skip_serializing_if = "Option::is_none"
    )]
    pub package_version: Option<String>,
    #[serde(
        default,
        deserialize_with = "declared",
        skip_serializing_if = "Option::is_none"
    )]
    pub package_format: Option<String>,
}

// An omitted declaration is distinct from a broken null, duplicate or
// non-string declaration. Serde's struct reader also rejects duplicate keys.
fn declared<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

#[derive(Deserialize)]
struct PackageRows {
    apps: Vec<CatalogPackageMetadata>,
}

fn compatible_format(platform: &str, format: &str) -> bool {
    match format {
        "zip" => true,
        "msix" | "msixbundle" | "appx" | "appxbundle" | "exe" | "msi" => {
            platform.starts_with("windows-")
        }
        "dmg" | "pkg" => platform.starts_with("macos-"),
        "deb" | "rpm" | "appimage" => platform.starts_with("linux-"),
        _ => false,
    }
}

fn source_format(source: &CatalogSource) -> Option<String> {
    let url = url::Url::parse(&source.url).ok()?;
    let mut parts = url.path_segments()?;
    let name = match parts.next_back()? {
        "download" if url.host_str() == Some("api.gitcode.com") => parts.next_back()?,
        name => name,
    };
    let format = name.rsplit_once('.')?.1.to_ascii_lowercase();
    matches!(
        format.as_str(),
        "zip"
            | "msix"
            | "msixbundle"
            | "appx"
            | "appxbundle"
            | "exe"
            | "msi"
            | "dmg"
            | "pkg"
            | "deb"
            | "rpm"
            | "appimage"
    )
    .then_some(format)
}

impl CatalogPackageMetadata {
    fn empty(&self) -> bool {
        self.app_version.is_none()
            && self.package_version.is_none()
            && self.package_format.is_none()
    }

    fn validate(&self, entry: &CatalogAppEntry) -> Result<()> {
        if self.empty() {
            return Ok(());
        }
        let invalid = || {
            InstallerError::InvalidManifest(format!(
                "条目 {} 的应用版本、安装包版本或格式与清单不一致",
                entry.id
            ))
        };
        let versions = [self.app_version.as_deref(), self.package_version.as_deref()];
        if entry.kind != CatalogAppKind::Desktop
            || versions.iter().flatten().any(|v| {
                v.trim() != *v || v.len() > 128 || crate::compare_dotted_versions(v, v).is_none()
            })
            || (versions.iter().any(Option::is_some)
                && !versions.contains(&Some(entry.version.as_str())))
        {
            return Err(invalid());
        }
        let formats = entry
            .sources
            .iter()
            .filter_map(source_format)
            .collect::<std::collections::BTreeSet<_>>();
        if let Some(format) = &self.package_format {
            if !compatible_format(&entry.platform, format)
                || formats.iter().any(|ext| ext != format)
                || (entry.installer_kind == InstallerKind::PortableZip && format != "zip")
            {
                return Err(invalid());
            }
        }
        let store = self
            .package_format
            .iter()
            .chain(formats.iter())
            .any(|format| {
                matches!(
                    format.as_str(),
                    "msix" | "msixbundle" | "appx" | "appxbundle"
                )
            });
        if store
            && entry.platform.starts_with("windows-")
            && matches!(entry.id.as_str(), "codex-desktop" | "codex")
            && versions.iter().any(Option::is_some)
        {
            // Old readers display a four-part Codex label as an MSIX
            // version. A supplied label cannot contradict that convention.
            let label = entry
                .version
                .strip_prefix(['v', 'V'])
                .unwrap_or(&entry.version);
            let package_label = label.split('.').count() == 4
                && label
                    .split('.')
                    .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            let expected = if package_label {
                self.package_version.as_ref()
            } else {
                self.app_version.as_ref()
            };
            if expected != Some(&entry.version) {
                return Err(invalid());
            }
        }
        if store
            && self.package_version.as_deref().is_some_and(|version| {
                version.split('.').count() != 4
                    || version.split('.').any(|part| {
                        !part.bytes().all(|b| b.is_ascii_digit()) || part.parse::<u16>().is_err()
                    })
            })
        {
            return Err(invalid());
        }
        Ok(())
    }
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
        if !is_sha256_hex(&app.sha256) {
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
            if !is_sha256_hex(expected) {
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
    let observed = serde_json::from_slice::<PackageRows>(raw_bytes)?.apps;
    let mut packages = std::collections::BTreeMap::new();
    for (entry, metadata) in manifest.apps.iter().zip(observed) {
        metadata.validate(entry)?;
        let key = sha256_hex(&serde_json::to_vec(entry)?);
        if packages.get(&key).is_some_and(|prior| prior != &metadata) {
            return Err(InstallerError::InvalidManifest(
                "同一安装包存在冲突的版本信息".into(),
            ));
        }
        packages.insert(key, metadata);
    }

    Ok(VerifiedCatalog {
        manifest,
        manifest_sha256: actual_sha,
        provenance,
        packages,
    })
}

impl VerifiedCatalog {
    /// Look up the original catalog row before selecting/reordering mirrors.
    /// A reconstructed entry with changed sources, platform or digest cannot
    /// borrow another artifact's version evidence.
    pub fn package_metadata(&self, entry: &CatalogAppEntry) -> Option<&CatalogPackageMetadata> {
        let key = sha256_hex(&serde_json::to_vec(entry).ok()?);
        self.packages.get(&key).filter(|m| !m.empty())
    }

    pub fn find_entry(&self, app_id: &str, platform: &str) -> Option<&CatalogAppEntry> {
        self.manifest
            .apps
            .iter()
            .find(|a| a.id == app_id && a.platform == platform)
    }
}

#[cfg(test)]
mod package_metadata_tests {
    use super::*;
    use serde_json::{json, Value};

    fn sample() -> Value {
        json!({
            "schemaVersion":1,"publishedAt":"2026-12-25T00:00:00Z",
            "apps":[{
                "id":"codex-desktop","version":"26.1218.42000","kind":"desktop",
                "platform":"windows-x64","installerKind":"native-installer",
                "sha256":"ab".repeat(32),"sizeBytes":1024,
                "sources":[{"kind":"mirror","url":"https://mirror.example.test/Codex-windows-x64.msix"}]
            }]
        })
    }

    fn verified(value: &Value) -> Result<VerifiedCatalog> {
        let bytes = serde_json::to_vec(value).unwrap();
        verify_and_parse_manifest(
            &bytes,
            "fixture",
            None,
            &CatalogTrustPolicy {
                expected_manifest_sha256: Some(sha256_hex(&bytes)),
                require_pinned_digest: true,
            },
        )
    }

    #[test]
    fn original_catalog_projection_keeps_the_exact_v1_label_and_ignores_extensions() {
        let original = sample();
        let before: CatalogManifest = serde_json::from_value(original.clone()).unwrap();
        let mut extended = original.clone();
        extended["apps"][0]["appVersion"] = json!("26.1218.42000");
        extended["apps"][0]["packageVersion"] = json!("26.1218.5800.0");
        extended["apps"][0]["packageFormat"] = json!("msix");
        extended["apps"][0]["futureField"] = json!({"nested":true});
        // This is the unchanged schema-v1 parser shipped in previous managers.
        assert_eq!(
            serde_json::from_value::<CatalogManifest>(extended.clone()).unwrap(),
            before
        );
        let parsed = verified(&extended).unwrap();
        assert_eq!(parsed.manifest, before);
        assert!(verified(&original)
            .unwrap()
            .package_metadata(&before.apps[0])
            .is_none());
        let metadata = parsed.package_metadata(&before.apps[0]).unwrap();
        assert_eq!(metadata.app_version.as_deref(), Some("26.1218.42000"));
        assert_eq!(metadata.package_version.as_deref(), Some("26.1218.5800.0"));
        assert_eq!(metadata.package_format.as_deref(), Some("msix"));
        let mut different = before.apps[0].clone();
        different.platform = "windows-arm64".into();
        assert!(parsed.package_metadata(&different).is_none());
        different = before.apps[0].clone();
        different.sha256 = "cd".repeat(32);
        assert!(parsed.package_metadata(&different).is_none());
        different = before.apps[0].clone();
        different.sources[0].url = "https://mirror.example.test/other.msix".into();
        assert!(parsed.package_metadata(&different).is_none());
        assert_ne!(
            parsed.manifest_sha256,
            verified(&original).unwrap().manifest_sha256
        );
        assert!(verify_and_parse_manifest(
            &serde_json::to_vec(&original).unwrap(),
            "fixture",
            None,
            &CatalogTrustPolicy {
                expected_manifest_sha256: Some(parsed.manifest_sha256),
                require_pinned_digest: true
            }
        )
        .is_err());
    }

    #[test]
    fn windows_codex_keeps_legacy_package_and_application_labels_unambiguous() {
        let mut input = sample();
        let app = "26.1218.42000";
        let package = "26.1218.5800.0";
        input["apps"][0]["packageVersion"] = json!(package);
        input["apps"][0]["appVersion"] = json!(app);
        input["apps"][0]["packageFormat"] = json!("msix");
        for label in [app, package] {
            input["apps"][0]["version"] = json!(label);
            let parsed = verified(&input).unwrap();
            let row = &parsed.manifest.apps[0];
            assert_eq!(row.version, label);
            let meta = parsed.package_metadata(row).unwrap();
            assert_eq!(meta.app_version.as_deref(), Some(app));
            assert_eq!(meta.package_version.as_deref(), Some(package));
        }
        input["apps"][0]["appVersion"] = json!("26.1218.5801.0");
        input["apps"][0]["version"] = json!("26.1218.5801.0");
        assert!(verified(&input).is_err());
        input["apps"][0]["version"] = json!(package);
        input["apps"][0]
            .as_object_mut()
            .unwrap()
            .remove("appVersion");
        let parsed = verified(&input).unwrap();
        assert!(parsed
            .package_metadata(&parsed.manifest.apps[0])
            .unwrap()
            .app_version
            .is_none());
    }

    #[test]
    fn inconsistent_extended_versions_and_formats_are_rejected_even_with_a_valid_pin() {
        for extension in [
            json!({"appVersion":"26.1219.42000","packageVersion":"26.1218.5800.0"}),
            json!({"appVersion":"26.1218.42000","packageVersion":"26.1218.0","packageFormat":"msix"}),
            json!({"appVersion":"26.1218.42000","packageVersion":"26.1218.65536.0","packageFormat":"msix"}),
            json!({"appVersion":"not-a-version"}),
            json!({"packageFormat":"MSIX"}),
            json!({"packageFormat":"zip"}),
            json!({"packageFormat":"dmg"}),
            json!({"packageFormat":"unknown"}),
            json!({"packageFormat":null}),
        ] {
            let mut input = sample();
            input["apps"][0]
                .as_object_mut()
                .unwrap()
                .extend(extension.as_object().unwrap().clone());
            assert!(verified(&input).is_err(), "{extension}");
        }
    }
}
