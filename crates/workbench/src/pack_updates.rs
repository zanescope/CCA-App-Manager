//! Remote localization pack SHA-256 hot-update and verified local override store.
//!
//! Security & reliability guarantees:
//! - Manual updates take precedence. Signed compatibility feeds can also stage
//!   an isolated, pinned set of packs when the user enables automatic sync.
//! - Production transport enforces `AddressPolicy::PublicHttps` with zero redirects.
//! - Verifies a supplied SHA-256 pin before parsing the manifest or fetching packs.
//! - Resolves every pack file strictly within the manifest's exact HTTPS origin and safe single-segment filename.
//! - Verifies SHA-256, metadata (`app`, `locale`, `packVersion`), and `i18n_pack::lint_pack` for
//!   all selected packs BEFORE touching disk; publishes atomically under cross-process lock with
//!   `manifest.json` committed last so crashes never leave half-updated overrides.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use chrono::Utc;
use i18n_pack::{
    lint_pack, resolve_pack, verify_pack_file_sha256, LocalizationPack, PackLocale, PackManifest,
    PackSummary, TargetApp,
};
use installer::{
    fetch_bounded_bytes_with_policy, fetch_bounded_bytes_with_redirects, AddressPolicy,
};
use serde::{Deserialize, Serialize};
use tx_engine::{
    atomic_replace_file_with_tx_id, create_synced_directories, is_sha256_hex, next_tx_id,
    sha256_hex, AuditRecord,
};
use url::Url;

use crate::coordinator::OperationCoordinator;
use crate::operation_guard::OperationPhase;
use crate::{ErrorCode, WorkbenchError};

pub const OVERRIDE_PACKS_SUBDIR: &str = "i18n-packs";
pub(crate) const SIGNED_CHANNEL: &str = "signed-channel";
const MANUAL_OVERRIDE: &str = "verified-override";
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
pub const MAX_PACK_FILE_BYTES: usize = 8 * 1024 * 1024;
const REMOTE_PACK_TIMEOUT_SECS: u64 = 20;

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemotePackSyncReport {
    pub manifest_source: String,
    pub published_at: String,
    pub manifest_sha256: String,
    pub updated_packs: Vec<PackSummary>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClearOverridePacksReport {
    pub removed_files: usize,
    pub active_packs: Vec<PackSummary>,
}

fn validate_sha256_pin(raw: &str) -> Result<String, WorkbenchError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if !is_sha256_hex(&trimmed) {
        return Err(WorkbenchError::precondition(
            "词库清单 SHA-256 摘要必须为 64 位十六进制字符。",
        ));
    }
    Ok(trimmed)
}

fn sanitize_published_at(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(64).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "unknown".into()
    } else {
        trimmed.to_string()
    }
}

fn is_safe_manifest_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".json")
        && lower != "manifest.json"
        && !name.contains("..")
        && tx_engine::validate_id(name).is_ok()
}

fn is_managed_payload(name: &str) -> bool {
    name.strip_prefix("pack-")
        .and_then(|s| s.strip_suffix(".json"))
        .is_some_and(is_sha256_hex)
}

fn pack_release(version: &str) -> &str {
    // Pack suffixes identify distribution channels, not prereleases.
    version.split(['-', '+']).next().unwrap_or_default()
}

// Validate the complete remote index before filtering it. Only fetch and publish
// slots supported by this build. Never replace a good local index with an empty one.
pub(crate) fn select_bundled_packs(manifest: &mut PackManifest) -> Result<(), WorkbenchError> {
    let mut seen_slots = HashSet::new();
    let mut seen_files_lower = HashSet::new();
    for entry in &manifest.files {
        if !is_safe_manifest_filename(&entry.filename) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("词库清单包含不安全的文件名：{}", entry.filename),
            ));
        }
        if !is_sha256_hex(entry.sha256.trim()) {
            return Err(WorkbenchError::precondition(format!(
                "词库文件 '{}' 的 SHA-256 摘要格式无效。",
                entry.filename
            )));
        }
        if !seen_slots.insert((entry.app, entry.locale)) {
            return Err(WorkbenchError::precondition(format!(
                "词库清单包含重复的应用与语言槽位：{:?}/{:?}",
                entry.app, entry.locale
            )));
        }
        if !seen_files_lower.insert(entry.filename.to_ascii_lowercase()) {
            return Err(WorkbenchError::precondition(format!(
                "词库清单包含重复的文件名：{}",
                entry.filename
            )));
        }
    }
    // Publish only real, verified slots. Legacy snapshots may have zh-TW
    // without zh-HK. Fallback happens on lookup so the source payload's
    // locale, bytes and digest always agree with its manifest entry.
    manifest.files.retain(|entry| entry.locale.is_bundled());
    if manifest.files.is_empty() {
        return Err(WorkbenchError::precondition(
            "词库清单未包含当前构建支持的语言。",
        ));
    }
    Ok(())
}

fn check_no_symlink_file(path: &Path, label: &str) -> Result<bool, WorkbenchError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if fs_guard::is_redirect(path, &meta)? || !meta.is_file() {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    format!("词库覆盖目录中存在不安全的符号链接或非文件条目：{label}"),
                ));
            }
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn check_no_symlink_dir(path: &Path) -> Result<bool, WorkbenchError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if fs_guard::is_redirect(path, &meta)? || !meta.is_dir() {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "托管词库覆盖目录为不安全的符号链接或非目录。",
                ));
            }
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn write_verified_temp_and_replace(
    dir: &Path,
    filename: &str,
    bytes: &[u8],
    tx_id: &str,
) -> Result<(), WorkbenchError> {
    let target = dir.join(filename);
    check_no_symlink_file(&target, filename)?;
    let tmp = dir.join(format!(".{filename}.{tx_id}.tmp"));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    drop(file);
    if let Err(err) = atomic_replace_file_with_tx_id(&tmp, &target, tx_id) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

impl OperationCoordinator {
    /// Directory storing SHA-256 verified hot-updated localization pack overrides.
    pub fn managed_override_packs_dir(&self) -> PathBuf {
        self.shared_state.base_dir().join(OVERRIDE_PACKS_SUBDIR)
    }

    fn manual_pack_dir(&self) -> Option<PathBuf> {
        let managed = self.managed_override_packs_dir();
        let manifest = managed.join("manifest.json");
        (matches!(check_no_symlink_dir(&managed), Ok(true))
            && matches!(check_no_symlink_file(&manifest, "manifest.json"), Ok(true)))
        .then_some(managed)
    }

    /// The first available directory. Actual pack selection is per app and locale.
    pub fn resolve_effective_pack_dir(&self, explicit_override: Option<&Path>) -> Option<PathBuf> {
        explicit_override
            .map(Path::to_path_buf)
            .or_else(|| self.manual_pack_dir())
            .or_else(|| crate::compatibility_feed::active_pack_dir(self))
    }

    pub(crate) fn resolve_localization_pack(
        &self,
        explicit: Option<&Path>,
        app: TargetApp,
        locale: PackLocale,
    ) -> Result<(LocalizationPack, String), WorkbenchError> {
        if explicit.is_some() {
            return Ok(resolve_pack(explicit, app, locale)?);
        }
        Self::resolve_cached_pack(
            self.manual_pack_dir().as_deref(),
            crate::compatibility_feed::active_pack_dir(self).as_deref(),
            app,
            locale,
        )
    }

    /// A partial manual snapshot should not hide other apps' signed packs.
    fn resolve_cached_pack(
        manual: Option<&Path>,
        signed: Option<&Path>,
        app: TargetApp,
        locale: PackLocale,
    ) -> Result<(LocalizationPack, String), WorkbenchError> {
        let mut fallback = None;
        for (dir, source) in [(manual, MANUAL_OVERRIDE), (signed, SIGNED_CHANNEL)] {
            let Some(dir) = dir else { continue };
            let candidate = match resolve_pack(Some(dir), app, locale) {
                Ok((pack, kind)) if kind == MANUAL_OVERRIDE => pack,
                Ok((builtin, _)) => {
                    fallback = Some(builtin);
                    continue;
                }
                // A missing optional region is resolved by resolve_pack. Never
                // substitute another region when its integrity check failed.
                Err(_) if locale.fallback().is_none() => continue,
                Err(e) => return Err(e.into()),
            };
            // A previous installation may have cached a complete, signed-off
            // snapshot that predates the bundled UI. Never let it hide newer
            // built-in messages. Same-version hotfixes and explicit paths win.
            let builtin = match fallback {
                Some(builtin) => builtin,
                None => i18n_pack::builtin_pack(app, locale)?,
            };
            if installer::compare_dotted_versions(
                pack_release(&candidate.pack_version),
                pack_release(&builtin.pack_version),
            )
            .is_some_and(|order| !order.is_lt())
            {
                return Ok((candidate, source.to_owned()));
            }
            fallback = Some(builtin);
        }
        match fallback {
            Some(pack) => Ok((pack, "builtin".into())),
            None => Ok(resolve_pack(None, app, locale)?),
        }
    }

    /// Report each selectable region, including HK derived from verified TW snapshots.
    pub fn get_active_pack_summaries(&self) -> Result<Vec<PackSummary>, WorkbenchError> {
        let manual = self.manual_pack_dir();
        let signed = crate::compatibility_feed::active_pack_dir(self);
        let mut out = Vec::with_capacity(3 * PackLocale::bundled().len());
        for &locale in PackLocale::bundled() {
            for app in [TargetApp::Codex, TargetApp::Claude, TargetApp::Antigravity] {
                let (pack, source_kind) =
                    Self::resolve_cached_pack(manual.as_deref(), signed.as_deref(), app, locale)?;
                out.push(pack.summarize(&source_kind)?);
            }
        }
        Ok(out)
    }

    /// Download, SHA-256 verify, lint, and atomically publish remote localization packs over strict HTTPS
    /// with a mandatory pinned manifest SHA-256 digest.
    pub async fn sync_remote_i18n_packs(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: &str,
    ) -> Result<RemotePackSyncReport, WorkbenchError> {
        let pinned_sha = validate_sha256_pin(expected_manifest_sha256)?;
        self.sync_remote_i18n_packs_with_options_and_policy(
            manifest_url,
            Some(&pinned_sha),
            None,
            AddressPolicy::PublicHttps,
        )
        .await
    }

    /// Download, verify, lint, and atomically publish remote localization packs over strict HTTPS.
    /// Supports an optional manifest SHA-256 pin (per-pack SHA-256 verification and `lint_pack` remain
    /// strictly mandatory) and an optional HTTPS mirror proxy prefix (e.g. `https://gh-proxy.com/`).
    pub async fn sync_remote_i18n_packs_with_options(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: Option<&str>,
        mirror_prefix: Option<&str>,
    ) -> Result<RemotePackSyncReport, WorkbenchError> {
        self.sync_remote_i18n_packs_with_options_and_policy(
            manifest_url,
            expected_manifest_sha256,
            mirror_prefix,
            AddressPolicy::PublicHttps,
        )
        .await
    }

    /// Backwards-compatible loopback-test helper requiring a pinned manifest SHA-256 digest.
    pub async fn sync_remote_i18n_packs_with_policy(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: &str,
        address_policy: AddressPolicy,
    ) -> Result<RemotePackSyncReport, WorkbenchError> {
        let pinned_sha = validate_sha256_pin(expected_manifest_sha256)?;
        self.sync_remote_i18n_packs_with_options_and_policy(
            manifest_url,
            Some(&pinned_sha),
            None,
            address_policy,
        )
        .await
    }

    /// Core implementation parameterized by `AddressPolicy` so loopback integration tests can
    /// exercise every HTTP/SHA-256/mirror-prefix/lint/atomic-publish branch while production stays strict HTTPS.
    pub async fn sync_remote_i18n_packs_with_options_and_policy(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: Option<&str>,
        mirror_prefix: Option<&str>,
        address_policy: AddressPolicy,
    ) -> Result<RemotePackSyncReport, WorkbenchError> {
        self.sync_remote_i18n_packs_into(
            manifest_url,
            expected_manifest_sha256,
            mirror_prefix,
            address_policy,
            None,
        )
        .await
    }

    pub(crate) async fn sync_remote_i18n_packs_into(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: Option<&str>,
        mirror_prefix: Option<&str>,
        address_policy: AddressPolicy,
        signed_generation: Option<&Path>,
    ) -> Result<RemotePackSyncReport, WorkbenchError> {
        let pinned_sha = match expected_manifest_sha256
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(validate_sha256_pin(raw)?),
            None => None,
        };
        let effective_manifest_url = crate::download::resolve_with_mirror_prefix_with_policy(
            manifest_url,
            mirror_prefix,
            address_policy,
        )?;
        let parsed_manifest_url = Url::parse(&effective_manifest_url)
            .map_err(|e| WorkbenchError::precondition(format!("词库清单地址格式无效：{e}")))?;
        address_policy
            .validate(&parsed_manifest_url)
            .map_err(|msg| WorkbenchError::precondition(format!("词库清单地址不安全：{msg}")))?;

        let tx_id = next_tx_id("i18n-pack-sync");
        let guard = self.operation_tracker.try_enter(
            "i18n-pack-sync",
            &tx_id,
            OperationPhase::Preparing,
        )?;
        guard.transition(OperationPhase::Downloading)?;

        let active_mirror = mirror_prefix.map(str::trim).filter(|s| !s.is_empty());
        let mirror_redirect_hosts: Vec<String> = active_mirror
            .map(crate::download::mirror_allowed_redirect_hosts)
            .unwrap_or_default();

        let (manifest_bytes, clean_manifest_url) = if active_mirror.is_some() {
            fetch_bounded_bytes_with_redirects(
                parsed_manifest_url.as_str(),
                MAX_MANIFEST_BYTES,
                REMOTE_PACK_TIMEOUT_SECS,
                address_policy,
                &mirror_redirect_hosts,
                None,
                guard.token(),
            )
            .await?
        } else {
            fetch_bounded_bytes_with_policy(
                parsed_manifest_url.as_str(),
                MAX_MANIFEST_BYTES,
                REMOTE_PACK_TIMEOUT_SECS,
                address_policy,
                guard.token(),
            )
            .await?
        };

        let actual_manifest_sha = sha256_hex(&manifest_bytes);
        if let Some(expected_sha) = &pinned_sha {
            if !actual_manifest_sha.eq_ignore_ascii_case(expected_sha) {
                return Err(WorkbenchError::new(
                    ErrorCode::PreconditionFailed,
                    format!(
                        "词库清单 SHA-256 不匹配：期望 {expected_sha}，实际 {actual_manifest_sha}"
                    ),
                ));
            }
        }

        let mut manifest: PackManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|e| WorkbenchError::precondition(format!("词库清单 JSON 格式无效：{e}")))?;
        if manifest.schema_version != 1 {
            return Err(WorkbenchError::precondition(format!(
                "不支持的词库清单版本 schemaVersion={}。",
                manifest.schema_version
            )));
        }
        select_bundled_packs(&mut manifest)?;
        let published_at = sanitize_published_at(&manifest.published_at);

        let mut staged_packs: Vec<(String, Vec<u8>, PackSummary)> =
            Vec::with_capacity(manifest.files.len());

        for entry in &manifest.files {
            guard.checkpoint()?;
            let pack_url = parsed_manifest_url
                .join(&entry.filename)
                .map_err(|e| WorkbenchError::precondition(format!("无法构造词库文件地址：{e}")))?;
            if pack_url.origin() != parsed_manifest_url.origin() {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    format!("词库文件越出清单同源边界：{}", entry.filename),
                ));
            }

            let (pack_bytes, _) = if active_mirror.is_some() {
                fetch_bounded_bytes_with_redirects(
                    pack_url.as_str(),
                    MAX_PACK_FILE_BYTES,
                    REMOTE_PACK_TIMEOUT_SECS,
                    address_policy,
                    &mirror_redirect_hosts,
                    None,
                    guard.token(),
                )
                .await?
            } else {
                fetch_bounded_bytes_with_policy(
                    pack_url.as_str(),
                    MAX_PACK_FILE_BYTES,
                    REMOTE_PACK_TIMEOUT_SECS,
                    address_policy,
                    guard.token(),
                )
                .await?
            };

            verify_pack_file_sha256(&entry.filename, &pack_bytes, &entry.sha256)?;
            let pack: LocalizationPack = serde_json::from_slice(&pack_bytes).map_err(|e| {
                WorkbenchError::precondition(format!(
                    "词库文件 '{}' JSON 格式无效：{e}",
                    entry.filename
                ))
            })?;
            if pack.app != entry.app
                || pack.locale != entry.locale
                || pack.pack_version != entry.pack_version
            {
                return Err(WorkbenchError::precondition(format!(
                    "词库文件 '{}' 元数据与清单声明不一致。",
                    entry.filename
                )));
            }
            let lint = lint_pack(&pack);
            if !lint.ok {
                let first = lint
                    .issues
                    .first()
                    .map(|i| i.message.clone())
                    .unwrap_or_default();
                return Err(WorkbenchError::precondition(format!(
                    "词库文件 '{}' 未通过质量检查（{} 处错误）：{first}",
                    entry.filename, lint.error_count
                )));
            }
            let summary = pack.summarize(if signed_generation.is_some() {
                SIGNED_CHANNEL
            } else {
                MANUAL_OVERRIDE
            })?;
            staged_packs.push((entry.filename.clone(), pack_bytes, summary));
        }

        guard.transition(OperationPhase::Committing)?;
        let packs_dir =
            signed_generation.map_or_else(|| self.managed_override_packs_dir(), Path::to_path_buf);
        let _lock = self.shared_state.try_acquire_lock(
            &packs_dir,
            &self.flavor_id,
            &tx_id,
            "i18n-pack-sync",
        )?;
        check_no_symlink_dir(&packs_dir)?;
        create_synced_directories(&packs_dir)?;

        // For manual downloads, only local filenames change. Signed generations
        // retain exact manifest bytes for re-verification against the signed pin.
        let mut local = manifest;
        let index = packs_dir.join("manifest.json");
        let mut retained = HashSet::new();
        if check_no_symlink_file(&index, "manifest.json")?
            && index.metadata()?.len() <= MAX_MANIFEST_BYTES as u64
        {
            if let Ok(previous) = serde_json::from_slice::<PackManifest>(&fs::read(&index)?) {
                retained.extend(
                    previous
                        .files
                        .into_iter()
                        .map(|f| f.filename.to_ascii_lowercase()),
                );
            }
        }
        for (entry, (remote_name, bytes, _)) in local.files.iter_mut().zip(&staged_packs) {
            check_no_symlink_file(&packs_dir.join(remote_name), remote_name)?;
            let digest = entry.sha256.trim().to_ascii_lowercase();
            let name = if signed_generation.is_some() {
                remote_name.clone()
            } else {
                format!("pack-{digest}.json")
            };
            let file = packs_dir.join(&name);
            if !check_no_symlink_file(&file, &name)?
                || file.metadata()?.len() != bytes.len() as u64
                || sha256_hex(&fs::read(&file)?) != digest
            {
                write_verified_temp_and_replace(&packs_dir, &name, bytes, &tx_id)?;
            }
            retained.insert(name.clone());
            entry.filename = name;
        }
        let index_bytes = if signed_generation.is_some() {
            manifest_bytes
        } else {
            serde_json::to_vec(&local)?
        };
        write_verified_temp_and_replace(&packs_dir, "manifest.json", &index_bytes, &tx_id)?;
        // Keep the preceding generation; only collect our own unreferenced payloads.
        if let Ok(entries) = fs::read_dir(&packs_dir) {
            for item in entries.flatten() {
                let path = item.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if is_managed_payload(name)
                    && !retained.contains(name)
                    && matches!(check_no_symlink_file(&path, name), Ok(true))
                {
                    let _ = fs::remove_file(path);
                }
            }
        }
        guard.transition(OperationPhase::Finishing)?;
        let summaries: Vec<PackSummary> = staged_packs.into_iter().map(|(_, _, s)| s).collect();
        let record = AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "i18n-packs".into(),
            action: "i18n-pack-sync".into(),
            root_id: None,
            tx_id: Some(tx_id),
            target_path: packs_dir.to_string_lossy().to_string(),
            before_sha256: None,
            after_sha256: Some(actual_manifest_sha.clone()),
            backup_path: None,
            files: Vec::new(),
            note: format!(
                "已同步并核验 {} 份远程词库（来源 {}，发布时间 {}，{}）",
                summaries.len(),
                clean_manifest_url,
                published_at,
                if pinned_sha.is_some() {
                    "已通过清单 SHA-256 钉扎校验"
                } else {
                    "已逐一核验各词库 SHA-256 与质量检查"
                }
            ),
        };
        self.audit_store.try_push(record)?;

        Ok(RemotePackSyncReport {
            manifest_source: clean_manifest_url,
            published_at,
            manifest_sha256: actual_manifest_sha,
            updated_packs: summaries,
        })
    }

    /// Clear manual overrides, revealing the signed channel or built-in packs.
    pub fn clear_override_i18n_packs(&self) -> Result<ClearOverridePacksReport, WorkbenchError> {
        let tx_id = next_tx_id("i18n-pack-clear");
        let guard = self.operation_tracker.try_enter(
            "i18n-pack-clear",
            &tx_id,
            OperationPhase::Committing,
        )?;
        let packs_dir = self.managed_override_packs_dir();
        let mut removed_files = 0usize;

        let _lock = self.shared_state.try_acquire_lock(
            &packs_dir,
            &self.flavor_id,
            &tx_id,
            "i18n-pack-clear",
        )?;

        if check_no_symlink_dir(&packs_dir)? {
            // Remove manifest.json FIRST to atomically disable overrides.
            let manifest_path = packs_dir.join("manifest.json");
            if check_no_symlink_file(&manifest_path, "manifest.json")? {
                fs::remove_file(&manifest_path)?;
                removed_files += 1;
            }
            // Old named files and unrelated JSON have no provable ownership.
            for item in fs::read_dir(&packs_dir)? {
                let item = item?;
                if !item.file_name().to_str().is_some_and(is_managed_payload) {
                    continue;
                }
                let path = item.path();
                let meta = fs::symlink_metadata(&path)?;
                if !fs_guard::is_redirect(&path, &meta)? && meta.is_file() {
                    fs::remove_file(path)?;
                    removed_files += 1;
                }
            }
        }

        guard.transition(OperationPhase::Finishing)?;
        let active_packs = self.get_active_pack_summaries()?;
        let record = AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "i18n-packs".into(),
            action: "i18n-pack-clear".into(),
            root_id: None,
            tx_id: Some(tx_id),
            target_path: packs_dir.to_string_lossy().to_string(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: Vec::new(),
            note: format!("已清理 {removed_files} 个手动下载的覆盖词库文件"),
        };
        self.audit_store.try_push(record)?;

        Ok(ClearOverridePacksReport {
            removed_files,
            active_packs,
        })
    }
}

#[test]
fn hot_updates_publish_only_supported_languages_and_validate_the_full_index() {
    let original: PackManifest = serde_json::from_str(include_str!(
        "../../foundation/i18n-pack/packs/manifest.json"
    ))
    .unwrap();
    let mut complete = original.clone();
    assert_eq!(complete.files.len(), 9);
    select_bundled_packs(&mut complete).unwrap();
    assert_eq!(complete.files.len(), 3 * PackLocale::bundled().len());
    // A complete historic snapshot has only two physical locales per client.
    let mut selected = original.clone();
    selected
        .files
        .retain(|entry| entry.locale != PackLocale::ZhHk);
    select_bundled_packs(&mut selected).unwrap();
    let expected_locales = PackLocale::bundled()
        .iter()
        .filter(|locale| locale.fallback().is_none())
        .count();
    assert_eq!(selected.files.len(), 3 * expected_locales);
    assert!(selected.files.iter().all(|entry| entry.locale.is_bundled()));

    let mut unsupported = original.clone();
    unsupported.files.retain(|entry| !entry.locale.is_bundled());
    assert!(select_bundled_packs(&mut unsupported).is_err());

    let mut malformed = original;
    malformed
        .files
        .iter_mut()
        .find(|entry| entry.locale == PackLocale::ZhTw)
        .unwrap()
        .filename = "../untrusted.json".into();
    assert_eq!(
        select_bundled_packs(&mut malformed).unwrap_err().code,
        ErrorCode::UnsafePath
    );

    // Even a locale excluded from a release build must have a safe, valid
    // descriptor. A repeated slot cannot shadow a previously verified one.
    let mut hk = selected.files[0].clone();
    hk.locale = PackLocale::ZhHk;
    hk.filename = "regional.zh-HK.json".into();
    hk.sha256 = "invalid".into();
    selected.files.push(hk.clone());
    assert!(select_bundled_packs(&mut selected).is_err());
    selected.files.pop();
    hk.sha256 = "a".repeat(64);
    selected.files.push(hk.clone());
    hk.filename = "duplicate.zh-HK.json".into();
    selected.files.push(hk);
    assert!(select_bundled_packs(&mut selected).is_err());
}

#[test]
fn hot_updates_respect_explicit_versions_and_do_not_reconvert_hong_kong() {
    use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};
    use i18n_pack::{builtin_pack, PackManifestFile};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        PathGuard::empty(),
        AuditStore::open(root.join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    let managed = coord.managed_override_packs_dir();
    let explicit = root.join("explicit");
    let app = TargetApp::Codex;
    let publish = |dir: &Path, mut pack: LocalizationPack, label: &str| {
        fs::create_dir_all(dir).unwrap();
        pack.description = label.into();
        let bytes = serde_json::to_vec(&pack).unwrap();
        let manifest = PackManifest {
            schema_version: 1,
            published_at: String::new(),
            files: vec![PackManifestFile {
                app: pack.app,
                locale: pack.locale,
                filename: "pack.json".into(),
                sha256: sha256_hex(&bytes),
                pack_version: pack.pack_version,
            }],
        };
        fs::write(dir.join("pack.json"), bytes).unwrap();
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    };
    let signed = root.join("signed");
    for &locale in PackLocale::bundled() {
        let resolve = |dir: Option<&Path>| coord.resolve_localization_pack(dir, app, locale);
        let combined = || {
            OperationCoordinator::resolve_cached_pack(Some(&managed), Some(&signed), app, locale)
                .unwrap()
        };
        let builtin = builtin_pack(app, locale).unwrap();
        publish(&signed, builtin.clone(), "channel");
        publish(
            &managed,
            builtin_pack(TargetApp::Claude, locale).unwrap(),
            "other app",
        );
        let (channel, kind) = combined();
        assert_eq!(kind, SIGNED_CHANNEL);
        assert_eq!(channel.description, "channel");
        let mut older = builtin.clone();
        older.pack_version = "0.0.1-legacy".into();
        publish(&managed, older.clone(), "old");
        assert_eq!(combined().1, SIGNED_CHANNEL);
        assert_eq!(resolve(None).unwrap(), (builtin.clone(), "builtin".into()));
        publish(&managed, builtin, "hotfix 網際網路");
        assert_eq!(combined().1, MANUAL_OVERRIDE);
        let (same_version, kind) = resolve(None).unwrap();
        assert_eq!(kind, "verified-override");
        assert_eq!(same_version.description, "hotfix 網際網路");
        publish(&explicit, older, "explicit");
        assert_eq!(resolve(Some(&explicit)).unwrap().0.description, "explicit");
        fs::write(explicit.join("pack.json"), b"bad").unwrap();
        assert!(resolve(Some(&explicit)).is_err());
    }
    if PackLocale::ZhHk.is_bundled() {
        let resolve = || coord.resolve_localization_pack(None, app, PackLocale::ZhHk);
        let hk = builtin_pack(app, PackLocale::ZhHk).unwrap();
        let tw = builtin_pack(app, PackLocale::ZhTw).unwrap();
        publish(&managed, hk, "港版");
        fs::write(managed.join("pack.json"), b"bad").unwrap();
        assert!(resolve().is_err());
        publish(&managed, tw, "舊版網際網路");
        assert_eq!(resolve().unwrap().0.description, "舊版互聯網");
        fs::write(managed.join("pack.json"), b"bad").unwrap();
        assert!(resolve().is_err());
    }
}
