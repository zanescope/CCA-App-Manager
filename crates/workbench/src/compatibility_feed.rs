//! Signed, declarative client compatibility policy. Reading it never goes online.
//! Only the publisher can change the rules. A feed cannot supply scripts, change
//! the public key or override local archive, publisher and installation guards.
// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use installer::{
    fetch_bounded_bytes_with_policy, fetch_bounded_bytes_with_redirects, AddressPolicy,
};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use tx_engine::{
    checked_path, create_synced_directories, is_sha256_hex, next_tx_id, sha256_hex,
    write_atomic_json,
};
use url::Url;

use crate::{coordinator::OperationCoordinator, ErrorCode, WorkbenchError};

const DOMAIN: &[u8] = b"CCA compatibility feed v1\n";
const MAX_BYTES: usize = 256 * 1024;
const CHECK_INTERVAL: i64 = 6 * 60 * 60;
const RETRY_INTERVAL: i64 = 15 * 60;
// A first launch can precede network availability. Keep the normal refresh
// interval for existing snapshots, including the rollback floor of expired ones.
const FIRST_SYNC_RETRY: i64 = 60;
const TIMEOUT_SECONDS: u64 = 15;

#[derive(Clone, Debug, Default)]
pub struct CompatibilityFeed {
    pub configured: bool,
    pub revision: u32,
    pub expires_at: Option<String>,
    pub warning: Option<String>,
    pub rules: Vec<CompatibilityRule>,
    pub manager_url: Option<String>,
    pub catalog_url: Option<String>,
    pub catalog_sha256: Option<String>,
    pub manifest_sha256: Option<String>,
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompatibilityRule {
    pub app: String,
    pub platform: Option<String>,
    pub version: Option<String>,
    pub asar_sha256: Option<String>,
    pub secondary_asar_sha256: Option<String>,
    #[serde(default = "enabled")]
    pub localization: bool,
    #[serde(default = "enabled")]
    pub plugin: bool,
    #[serde(default)]
    pub verified: bool,
    pub plugin_revision: Option<u32>,
    pub minimum_manager_version: Option<String>,
}

impl CompatibilityRule {
    pub(crate) fn applies_to(&self, app: &str, version: Option<&str>, platform: &str) -> bool {
        self.app == app
            && self.platform.as_deref().is_none_or(|p| p == platform)
            && self.version.as_deref().is_none_or(|v| Some(v) == version)
    }

    // Earlier feeds had no platform selector. Keep their restrictions, but
    // never present a Windows review as approval of a macOS bundle.
    pub(crate) fn reviewed_for(&self, platform: &str, dual: bool) -> bool {
        self.verified
            && (!platform.starts_with("macos-")
                || (self.platform.as_deref() == Some(platform)
                    && self.asar_sha256.is_some()
                    && (!dual || self.secondary_asar_sha256.is_some())))
    }
}

impl CompatibilityFeed {
    /// An exact archive takes precedence over a version, then the app default.
    /// A digest-bound rule never matches an unknown or changed archive.
    pub fn rule_for(
        &self,
        app: &str,
        version: Option<&str>,
        asar_sha256: Option<&str>,
    ) -> Option<&CompatibilityRule> {
        self.rule_for_platform(
            app,
            version,
            &crate::installer_trust::host_platform(),
            asar_sha256,
            None,
        )
    }

    pub(crate) fn rule_for_platform(
        &self,
        app: &str,
        version: Option<&str>,
        platform: &str,
        primary: Option<&str>,
        secondary: Option<&str>,
    ) -> Option<&CompatibilityRule> {
        let matches = |expected: Option<&str>, actual: Option<&str>| {
            expected.is_none_or(|hash| actual.is_some_and(|value| value.eq_ignore_ascii_case(hash)))
        };
        self.rules
            .iter()
            .filter(|r| {
                r.applies_to(app, version, platform)
                    && matches(r.asar_sha256.as_deref(), primary)
                    && matches(r.secondary_asar_sha256.as_deref(), secondary)
            })
            .max_by_key(|r| {
                (
                    r.secondary_asar_sha256.is_some(),
                    r.asar_sha256.is_some(),
                    r.version.is_some(),
                    r.platform.is_some(),
                )
            })
    }

    fn empty() -> Self {
        Self {
            configured: true,
            ..Self::default()
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    // The signature covers this exact UTF-8 string. Never reserialize it for verification.
    payload: String,
    signature: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cache {
    checked_at: i64,
    envelope: Envelope,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Release {
    schema_version: u32,
    flavor_id: String,
    revision: u32,
    expires_at: DateTime<Utc>,
    rules: Vec<CompatibilityRule>,
    manager_url: Option<String>,
    catalog_url: Option<String>,
    catalog_sha256: Option<String>,
    manifest_url: Option<String>,
    manifest_sha256: Option<String>,
}

fn invalid() -> WorkbenchError {
    WorkbenchError::precondition("兼容规则的格式、版本或发行渠道不正确，请检查发布配置。")
}

fn signature_failed() -> WorkbenchError {
    WorkbenchError::new(
        ErrorCode::SignatureFailed,
        "兼容规则签名校验失败，已拒绝更新。",
    )
}

fn decode_hex<const N: usize>(raw: &str) -> Option<[u8; N]> {
    if raw.len() != N * 2 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&raw[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn validate_url(raw: &str, policy: AddressPolicy) -> Result<(), WorkbenchError> {
    let url = Url::parse(raw).map_err(|_| invalid())?;
    if raw.len() > 2048
        || !raw.split_once("://").is_some_and(|(scheme, rest)| {
            scheme.eq_ignore_ascii_case(url.scheme()) && !rest.starts_with('/')
        })
        || url
            .domain()
            .is_some_and(|host| host.trim_end_matches('.').ends_with(".localhost"))
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
        || url.query().is_some()
        || url.fragment().is_some()
        || raw.contains('\\')
    {
        return Err(invalid());
    }
    policy.validate(&url).map_err(|_| invalid())
}

fn validate_pair(
    url: &Option<String>,
    hash: &mut Option<String>,
    policy: AddressPolicy,
) -> Result<(), WorkbenchError> {
    match (url, hash) {
        (None, None) => Ok(()),
        (Some(url), Some(hash)) if is_sha256_hex(hash) => {
            hash.make_ascii_lowercase();
            validate_url(url, policy)
        }
        _ => Err(invalid()),
    }
}

fn numeric_version(raw: &str) -> bool {
    raw.len() <= 64
        && raw.split('.').count() <= 4
        && raw
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && installer::compare_dotted_versions(raw, raw).is_some()
}

impl Release {
    fn validate(&mut self, flavor_id: &str, policy: AddressPolicy) -> Result<(), WorkbenchError> {
        if self.schema_version != 1 || self.revision == 0 || self.flavor_id != flavor_id {
            return Err(invalid());
        }
        if let Some(url) = &self.manager_url {
            validate_url(url, AddressPolicy::PublicHttps)?;
        }
        validate_pair(
            &self.catalog_url,
            &mut self.catalog_sha256,
            AddressPolicy::PublicHttps,
        )?;
        validate_pair(&self.manifest_url, &mut self.manifest_sha256, policy)?;
        let mut seen = HashSet::new();
        for rule in &mut self.rules {
            for hash in [&mut rule.asar_sha256, &mut rule.secondary_asar_sha256]
                .into_iter()
                .flatten()
            {
                if !is_sha256_hex(hash) {
                    return Err(invalid());
                }
                hash.make_ascii_lowercase();
            }
            if !matches!(rule.app.as_str(), "codex" | "claude" | "antigravity")
                || rule.platform.as_deref().is_some_and(|p| {
                    !matches!(
                        p,
                        "macos-arm64"
                            | "macos-x64"
                            | "windows-arm64"
                            | "windows-x64"
                            | "linux-arm64"
                            | "linux-x64"
                    )
                })
                || (rule.secondary_asar_sha256.is_some()
                    && (rule.app != "claude" || rule.asar_sha256.is_none()))
                || (rule.verified
                    && rule
                        .platform
                        .as_deref()
                        .is_some_and(|p| p.starts_with("macos-"))
                    && rule.asar_sha256.is_none())
                || rule.version.as_deref().is_some_and(|v| !numeric_version(v))
                || rule
                    .minimum_manager_version
                    .as_deref()
                    .is_some_and(|v| !numeric_version(v))
                || rule.plugin_revision == Some(0)
                || (rule.verified && rule.version.is_none() && rule.asar_sha256.is_none())
                || !seen.insert((
                    &rule.app,
                    &rule.platform,
                    &rule.version,
                    &rule.asar_sha256,
                    &rule.secondary_asar_sha256,
                ))
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    fn active(self) -> CompatibilityFeed {
        let expires_at = Some(self.expires_at.to_rfc3339());
        if self.expires_at <= Utc::now() {
            return CompatibilityFeed {
                warning: Some("兼容规则已过期，正在使用内置规则。".into()),
                expires_at,
                ..CompatibilityFeed::empty()
            };
        }
        CompatibilityFeed {
            configured: true,
            revision: self.revision,
            expires_at,
            warning: None,
            rules: self.rules,
            manager_url: self.manager_url,
            catalog_url: self.catalog_url,
            catalog_sha256: self.catalog_sha256,
            manifest_sha256: self.manifest_sha256,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Source {
    url: String,
    key: [u8; 32],
    policy: AddressPolicy,
}

impl Source {
    fn for_coordinator(coord: &OperationCoordinator) -> Result<Option<Self>, WorkbenchError> {
        #[cfg(test)]
        if let Some(source) = &coord.test_compatibility_source {
            return Ok(Some(source.clone()));
        }
        Self::embedded(&coord.flavor_id)
    }

    fn embedded(flavor: &str) -> Result<Option<Self>, WorkbenchError> {
        let (url, key) = match (
            option_env!("CCA_COMPATIBILITY_URL"),
            option_env!("CCA_COMPATIBILITY_PUBLIC_KEY"),
        ) {
            // The publisher and unconfigured builds share a checked-in trust anchor.
            (None, None) if flavor == crate::default_flavor_id() => {
                let channel = crate::identity::default_channel();
                (channel.url, channel.public_key)
            }
            (url, key) => (
                url.unwrap_or_default().trim(),
                key.unwrap_or_default().trim(),
            ),
        };
        if url.is_empty() && key.is_empty() {
            return Ok(None);
        }
        Self::new(url, key, AddressPolicy::PublicHttps).map(Some)
    }

    fn new(url: &str, key: &str, policy: AddressPolicy) -> Result<Self, WorkbenchError> {
        validate_url(url, policy)?;
        let key = decode_hex(key)
            .filter(|k| *k != [0; 32])
            .ok_or_else(invalid)?;
        Ok(Self {
            url: url.into(),
            key,
            policy,
        })
    }

    fn uses_default_key(&self, flavor: &str) -> bool {
        flavor == crate::default_flavor_id()
            && decode_hex(crate::identity::default_channel().public_key) == Some(self.key)
    }

    fn directory(&self, coord: &OperationCoordinator) -> Result<PathBuf, WorkbenchError> {
        let channel = if self.uses_default_key(&coord.flavor_id) {
            crate::identity::default_channel().cache_id.to_owned()
        } else {
            sha256_hex(&[self.key.as_slice(), coord.flavor_id.as_bytes()].concat())
        };
        let base = checked_path(coord.shared_state.base_dir())?;
        Ok(checked_path(
            &base.join(format!("compatibility-{channel}")),
        )?)
    }

    /// Verify even expired cached releases, since they still set a rollback floor.
    fn verify(&self, envelope: &Envelope, flavor: &str) -> Result<Release, WorkbenchError> {
        let signature = decode_hex::<64>(&envelope.signature).ok_or_else(signature_failed)?;
        let message = [DOMAIN, envelope.payload.as_bytes()].concat();
        UnparsedPublicKey::new(&ED25519, self.key)
            .verify(&message, &signature)
            .map_err(|_| signature_failed())?;
        let mut release: Release =
            serde_json::from_str(&envelope.payload).map_err(|_| invalid())?;
        // Only normalize the parsed view of an authenticated historical payload.
        // Keep its original bytes for signature verification and same-revision checks.
        if release.flavor_id != flavor && self.uses_default_key(flavor) {
            let digest = sha256_hex(envelope.payload.as_bytes());
            if crate::identity::default_channel()
                .previous_payload_sha256
                .contains(&digest.as_str())
            {
                release.flavor_id = flavor.into();
            }
        }
        release.validate(flavor, self.policy)?;
        Ok(release)
    }

    fn cached(&self, dir: &Path, flavor: &str) -> Result<Option<(Cache, Release)>, WorkbenchError> {
        let Some(bytes) = read_file(&dir.join("active.json"), MAX_BYTES + 1024)? else {
            return Ok(None);
        };
        let cache: Cache = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let release = self.verify(&cache.envelope, flavor)?;
        Ok(Some((cache, release)))
    }

    fn load(&self, coord: &OperationCoordinator) -> Result<CompatibilityFeed, WorkbenchError> {
        let dir = self.directory(coord)?;
        Ok(self
            .cached(&dir, &coord.flavor_id)?
            .map_or_else(CompatibilityFeed::empty, |(_, release)| release.active()))
    }

    #[cfg(test)]
    async fn sync(
        &self,
        coord: &OperationCoordinator,
        force: bool,
    ) -> Result<CompatibilityFeed, WorkbenchError> {
        self.sync_with_mirror(coord, force, None).await
    }

    async fn sync_with_mirror(
        &self,
        coord: &OperationCoordinator,
        force: bool,
        mirror_prefix: Option<&str>,
    ) -> Result<CompatibilityFeed, WorkbenchError> {
        let dir = self.directory(coord)?;
        let tx = next_tx_id("compat");
        let _lock = coord.shared_state.try_acquire_lock(
            &dir,
            &coord.flavor_id,
            &tx,
            "compatibility-sync",
        )?;
        create_synced_directories(&dir)?;
        let cached = match self.cached(&dir, &coord.flavor_id) {
            Ok(value) => value,
            // Only an explicit, fully verified refresh may replace an unreadable snapshot.
            Err(e)
                if force
                    && matches!(
                        e.code,
                        ErrorCode::SignatureFailed | ErrorCode::PreconditionFailed
                    ) =>
            {
                None
            }
            Err(e) => return Err(e),
        };
        let now = Utc::now();
        let recent = |timestamp: i64, interval| {
            (0..interval).contains(&now.timestamp().saturating_sub(timestamp))
        };
        let attempt = dir.join("attempt.json");
        if !force {
            let fresh = cached.as_ref().is_some_and(|(cache, release)| {
                release.expires_at > now && recent(cache.checked_at, CHECK_INTERVAL)
            });
            let retry_after = if cached.is_none() {
                FIRST_SYNC_RETRY
            } else {
                RETRY_INTERVAL
            };
            if fresh
                || read_file(&attempt, 64)?
                    .and_then(|b| serde_json::from_slice::<i64>(&b).ok())
                    .is_some_and(|last| recent(last, retry_after))
            {
                return Ok(
                    cached.map_or_else(CompatibilityFeed::empty, |(_, release)| release.active())
                );
            }
        }
        checked_path(&attempt)?;
        write_atomic_json(&attempt, &now.timestamp(), &tx)?;
        let active_mirror = mirror_prefix.map(str::trim).filter(|s| !s.is_empty());
        let feed_mirror =
            active_mirror.filter(|_| crate::download::is_github_hosted_url(&self.url));
        let feed_url = crate::download::resolve_with_mirror_prefix_with_policy(
            &self.url,
            feed_mirror,
            self.policy,
        )?;
        let (bytes, _) = if let Some(prefix) = feed_mirror {
            let redirect_hosts = crate::download::mirror_allowed_redirect_hosts(prefix);
            fetch_bounded_bytes_with_redirects(
                &feed_url,
                MAX_BYTES,
                TIMEOUT_SECONDS,
                self.policy,
                &redirect_hosts,
                None,
                &CancellationToken::new(),
            )
            .await?
        } else {
            fetch_bounded_bytes_with_policy(
                &feed_url,
                MAX_BYTES,
                TIMEOUT_SECONDS,
                self.policy,
                &CancellationToken::new(),
            )
            .await?
        };
        let envelope: Envelope = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let release = self.verify(&envelope, &coord.flavor_id)?;
        if release.expires_at <= Utc::now() {
            return Err(WorkbenchError::precondition(
                "收到的兼容规则已过期，已拒绝更新。",
            ));
        }
        if let Some((cache, previous)) = &cached {
            if release.revision < previous.revision
                || (release.revision == previous.revision
                    && envelope.payload != cache.envelope.payload)
            {
                return Err(WorkbenchError::new(
                    ErrorCode::IntegrityMismatch,
                    "兼容规则版本回退或同版本内容变更，已拒绝更新。",
                ));
            }
        }

        // Stage the pinned packs in a separate generation. Changing active.json is
        // the only action that publishes both rules and associated packs to readers.
        if let (Some(url), Some(hash)) = (&release.manifest_url, &release.manifest_sha256) {
            let packs = checked_path(&dir.join(format!("packs-{hash}")))?;
            if force || !packs_intact(&packs, hash) {
                let pack_mirror =
                    active_mirror.filter(|_| crate::download::is_github_hosted_url(url));
                coord
                    .sync_remote_i18n_packs_into(
                        url,
                        Some(hash),
                        pack_mirror,
                        self.policy,
                        Some(&packs),
                    )
                    .await?;
            }
        }
        if release.expires_at <= Utc::now() {
            return Err(WorkbenchError::precondition(
                "兼容规则在同步期间过期，请重新同步。",
            ));
        }
        let target = checked_path(&dir.join("active.json"))?;
        write_atomic_json(
            &target,
            &Cache {
                checked_at: now.timestamp(),
                envelope,
            },
            &tx,
        )?;
        let previous = cached
            .as_ref()
            .and_then(|(_, release)| release.manifest_sha256.as_deref());
        prune_packs(&dir, release.manifest_sha256.as_deref(), previous);
        Ok(release.active())
    }
}

fn read_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, WorkbenchError> {
    let path = checked_path(path)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= limit as u64 => {}
        Ok(_) => return Err(invalid()),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let mut file = fs::File::open(path)?.take((limit + 1) as u64);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(invalid());
    }
    Ok(Some(bytes))
}

fn manifest_matches(dir: &Path, expected: &str) -> bool {
    read_file(
        &dir.join("manifest.json"),
        crate::pack_updates::MAX_MANIFEST_BYTES,
    )
    .is_ok_and(|bytes| bytes.is_some_and(|raw| sha256_hex(&raw) == expected))
}

fn pinned_manifest(dir: &Path, expected: &str) -> Option<i18n_pack::PackManifest> {
    let bytes = read_file(
        &dir.join("manifest.json"),
        crate::pack_updates::MAX_MANIFEST_BYTES,
    )
    .ok()??;
    if sha256_hex(&bytes) != expected {
        return None;
    }
    let mut manifest = serde_json::from_slice::<i18n_pack::PackManifest>(&bytes).ok()?;
    if manifest.schema_version != 1
        || crate::pack_updates::select_bundled_packs(&mut manifest).is_err()
    {
        return None;
    }
    Some(manifest)
}

fn pack_matches(dir: &Path, entry: &i18n_pack::PackManifestFile) -> bool {
    read_file(
        &dir.join(&entry.filename),
        crate::pack_updates::MAX_PACK_FILE_BYTES,
    )
    .is_ok_and(|file| {
        file.is_some_and(|data| sha256_hex(&data).eq_ignore_ascii_case(entry.sha256.trim()))
    })
}

// Check only during a scheduled refresh. The hot path verifies the selected file
// on demand in i18n_pack. A damaged payload must not stay broken until a new release.
fn packs_intact(dir: &Path, expected: &str) -> bool {
    pinned_manifest(dir, expected)
        .is_some_and(|manifest| manifest.files.iter().all(|entry| pack_matches(dir, entry)))
}

fn prune_packs(root: &Path, current: Option<&str>, previous: Option<&str>) {
    if current == previous {
        return;
    }
    let Ok(items) = fs::read_dir(root) else {
        return;
    };
    for item in items.flatten() {
        let path = item.path();
        let Some(hash) = path
            .file_name()
            .and_then(|f| f.to_str())
            .and_then(|s| s.strip_prefix("packs-"))
        else {
            continue;
        };
        if is_sha256_hex(hash)
            && Some(hash) != current
            && Some(hash) != previous
            && checked_path(&path).is_ok()
        {
            // A user may have added or edited a file. Collect only exact copies
            // of files from the retired generation and never recurse into it.
            let Some(manifest) = pinned_manifest(&path, hash) else {
                continue;
            };
            for entry in &manifest.files {
                if pack_matches(&path, entry) {
                    let _ = fs::remove_file(path.join(&entry.filename));
                }
            }
            let _ = fs::remove_file(path.join("manifest.json"));
            let _ = fs::remove_dir(path);
        }
    }
}

/// Read the locally verified cache only. Never use an expired release for decisions.
pub fn load(coord: &OperationCoordinator) -> CompatibilityFeed {
    match Source::for_coordinator(coord) {
        Ok(Some(source)) => source.load(coord).unwrap_or_else(|_| CompatibilityFeed {
            warning: Some("兼容缓存校验失败，正在使用内置规则。".into()),
            ..CompatibilityFeed::empty()
        }),
        Ok(None) => CompatibilityFeed::default(),
        Err(_) => CompatibilityFeed {
            warning: Some("远端兼容源配置无效，正在使用内置规则。".into()),
            ..CompatibilityFeed::empty()
        },
    }
}

pub async fn sync(
    coord: &OperationCoordinator,
    force: bool,
) -> Result<CompatibilityFeed, WorkbenchError> {
    sync_with_mirror(coord, force, None).await
}

pub async fn sync_with_mirror(
    coord: &OperationCoordinator,
    force: bool,
    mirror_prefix: Option<&str>,
) -> Result<CompatibilityFeed, WorkbenchError> {
    match Source::for_coordinator(coord)? {
        Some(source) => source.sync_with_mirror(coord, force, mirror_prefix).await,
        None => Ok(CompatibilityFeed::default()),
    }
}

pub(crate) fn active_pack_dir(coord: &OperationCoordinator) -> Option<PathBuf> {
    let source = Source::for_coordinator(coord).ok()??;
    let base = source.directory(coord).ok()?;
    let (_, release) = source.cached(&base, &coord.flavor_id).ok()??;
    let hash = release.active().manifest_sha256?;
    let dir = checked_path(&base.join(format!("packs-{hash}"))).ok()?;
    manifest_matches(&dir, &hash).then_some(dir)
}

#[cfg(test)]
pub(crate) mod tests;
