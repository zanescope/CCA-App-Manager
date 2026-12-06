//! User-initiated remote localization pack SHA-256 hot-update and verified local override store.
//!
//! Security & reliability guarantees:
//! - Strictly user-initiated: never performs background polling or startup network calls.
//! - Production transport enforces `AddressPolicy::PublicHttps` with zero redirects.
//! - Requires a pinned 64-hex SHA-256 digest of `manifest.json` before parsing or fetching packs.
//! - Resolves every pack file strictly within the manifest's exact HTTPS origin and safe single-segment filename.
//! - Verifies SHA-256, metadata (`app`, `locale`, `packVersion`), and `i18n_pack::lint_pack` for
//!   ALL pack files BEFORE touching disk; publishes atomically under cross-process lock with
//!   `manifest.json` committed last so crashes never leave half-updated overrides.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use chrono::Utc;
use fs_guard::{is_symlink_or_reparse, metadata_is_link};
use i18n_pack::{
    lint_pack, resolve_pack, verify_pack_file_sha256, LocalizationPack, PackLocale, PackManifest,
    PackSummary, TargetApp,
};
use installer::{fetch_bounded_bytes_with_policy, AddressPolicy};
use serde::{Deserialize, Serialize};
use tx_engine::{
    atomic_replace_file_with_tx_id, create_synced_directories, next_tx_id, sha256_hex, AuditRecord,
};
use url::Url;

use crate::coordinator::OperationCoordinator;
use crate::operation_guard::OperationPhase;
use crate::{ErrorCode, WorkbenchError};

pub const OVERRIDE_PACKS_SUBDIR: &str = "i18n-packs";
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
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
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
    !name.is_empty()
        && lower.ends_with(".json")
        && lower != "manifest.json"
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains(':')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn check_no_symlink_file(path: &Path, label: &str) -> Result<bool, WorkbenchError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if metadata_is_link(&meta) || !meta.is_file() {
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
            if metadata_is_link(&meta) || !meta.is_dir() {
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

    /// Resolve effective override directory for localization: explicit caller override wins,
    /// otherwise falls back to the managed verified override directory if a valid manifest is present.
    pub fn resolve_effective_pack_dir(&self, explicit_override: Option<&Path>) -> Option<PathBuf> {
        if let Some(dir) = explicit_override {
            return Some(dir.to_path_buf());
        }
        let managed = self.managed_override_packs_dir();
        if !matches!(check_no_symlink_dir(&managed), Ok(true)) {
            return None;
        }
        let manifest = managed.join("manifest.json");
        if matches!(check_no_symlink_file(&manifest, "manifest.json"), Ok(true)) {
            Some(managed)
        } else {
            None
        }
    }

    /// Return active localization pack summaries for all three clients (`verified-override` or `builtin`).
    /// If a managed override entry is corrupted on disk, gracefully degrades to the builtin pack
    /// instead of permanently breaking the localization overview page.
    pub fn get_active_pack_summaries(&self) -> Result<Vec<PackSummary>, WorkbenchError> {
        let override_dir = self.resolve_effective_pack_dir(None);
        let mut out = Vec::with_capacity(3);
        for app in [TargetApp::Codex, TargetApp::Claude, TargetApp::Antigravity] {
            let (pack, source_kind) =
                match resolve_pack(override_dir.as_deref(), app, PackLocale::ZhCn) {
                    Ok(found) => found,
                    Err(_) if override_dir.is_some() => resolve_pack(None, app, PackLocale::ZhCn)?,
                    Err(e) => return Err(e.into()),
                };
            out.push(pack.summarize(&source_kind)?);
        }
        Ok(out)
    }

    /// Download, SHA-256 verify, lint, and atomically publish remote localization packs over strict HTTPS.
    pub async fn sync_remote_i18n_packs(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: &str,
    ) -> Result<RemotePackSyncReport, WorkbenchError> {
        self.sync_remote_i18n_packs_with_policy(
            manifest_url,
            expected_manifest_sha256,
            AddressPolicy::PublicHttps,
        )
        .await
    }

    /// Core implementation parameterized by `AddressPolicy` so loopback integration tests can
    /// exercise every HTTP/SHA-256/lint/atomic-publish branch while production stays strict HTTPS.
    pub async fn sync_remote_i18n_packs_with_policy(
        &self,
        manifest_url: &str,
        expected_manifest_sha256: &str,
        address_policy: AddressPolicy,
    ) -> Result<RemotePackSyncReport, WorkbenchError> {
        let pinned_sha = validate_sha256_pin(expected_manifest_sha256)?;
        let parsed_manifest_url = Url::parse(manifest_url.trim())
            .map_err(|e| WorkbenchError::precondition(format!("词库清单地址格式无效：{e}")))?;
        address_policy
            .validate(&parsed_manifest_url)
            .map_err(|msg| WorkbenchError::precondition(format!("词库清单地址不安全：{msg}")))?;

        let tx_id = next_tx_id("i18n-pack-sync");
        let guard =
            self.operation_tracker
                .enter("i18n-pack-sync", &tx_id, OperationPhase::Preparing);
        guard.transition(OperationPhase::Downloading)?;

        let (manifest_bytes, clean_manifest_url) = fetch_bounded_bytes_with_policy(
            parsed_manifest_url.as_str(),
            MAX_MANIFEST_BYTES,
            REMOTE_PACK_TIMEOUT_SECS,
            address_policy,
            guard.token(),
        )
        .await?;

        let actual_manifest_sha = sha256_hex(&manifest_bytes);
        if !actual_manifest_sha.eq_ignore_ascii_case(&pinned_sha) {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                format!("词库清单 SHA-256 不匹配：期望 {pinned_sha}，实际 {actual_manifest_sha}"),
            ));
        }

        let manifest: PackManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|e| WorkbenchError::precondition(format!("词库清单 JSON 格式无效：{e}")))?;
        if manifest.schema_version != 1 {
            return Err(WorkbenchError::precondition(format!(
                "不支持的词库清单版本 schemaVersion={}。",
                manifest.schema_version
            )));
        }
        if manifest.files.is_empty() {
            return Err(WorkbenchError::precondition("词库清单未包含任何词库文件。"));
        }
        let published_at = sanitize_published_at(&manifest.published_at);

        let mut seen_slots = HashSet::new();
        let mut seen_files_lower = HashSet::new();
        let mut staged_packs: Vec<(String, Vec<u8>, PackSummary)> =
            Vec::with_capacity(manifest.files.len());

        for entry in &manifest.files {
            guard.checkpoint()?;
            if !is_safe_manifest_filename(&entry.filename) {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    format!("词库清单包含不安全的文件名：{}", entry.filename),
                ));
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

            let pack_url = parsed_manifest_url
                .join(&entry.filename)
                .map_err(|e| WorkbenchError::precondition(format!("无法构造词库文件地址：{e}")))?;
            if pack_url.origin() != parsed_manifest_url.origin() {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    format!("词库文件越出清单同源边界：{}", entry.filename),
                ));
            }

            let (pack_bytes, _) = fetch_bounded_bytes_with_policy(
                pack_url.as_str(),
                MAX_PACK_FILE_BYTES,
                REMOTE_PACK_TIMEOUT_SECS,
                address_policy,
                guard.token(),
            )
            .await?;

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
            let summary = pack.summarize("verified-override")?;
            staged_packs.push((entry.filename.clone(), pack_bytes, summary));
        }

        guard.transition(OperationPhase::Committing)?;
        let packs_dir = self.managed_override_packs_dir();
        let _lock = self.shared_state.try_acquire_lock(
            &packs_dir,
            &self.flavor_id,
            &tx_id,
            "i18n-pack-sync",
        )?;
        check_no_symlink_dir(&packs_dir)?;
        create_synced_directories(&packs_dir)?;

        // Write every verified pack payload first; commit manifest.json LAST so crash recovery
        // never observes a manifest pointing to missing or half-written pack files.
        for (filename, bytes, _) in &staged_packs {
            write_verified_temp_and_replace(&packs_dir, filename, bytes, &tx_id)?;
        }
        write_verified_temp_and_replace(&packs_dir, "manifest.json", &manifest_bytes, &tx_id)?;

        // Best-effort cleanup of stale pack JSON files no longer referenced by manifest.json.
        if let Ok(entries) = fs::read_dir(&packs_dir) {
            for item in entries.flatten() {
                let path = item.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let lower = name.to_ascii_lowercase();
                if lower.ends_with(".json")
                    && lower != "manifest.json"
                    && !seen_files_lower.contains(&lower)
                    && !is_symlink_or_reparse(&path).unwrap_or(true)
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
                "已同步并核验 {} 份远程词库（来源 {}，发布时间 {}）",
                summaries.len(),
                clean_manifest_url,
                published_at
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

    /// Remove locally cached remote override packs and revert all three clients cleanly to builtin packs.
    pub fn clear_override_i18n_packs(&self) -> Result<ClearOverridePacksReport, WorkbenchError> {
        let tx_id = next_tx_id("i18n-pack-clear");
        let guard =
            self.operation_tracker
                .enter("i18n-pack-clear", &tx_id, OperationPhase::Committing);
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
            if let Ok(entries) = fs::read_dir(&packs_dir) {
                for item in entries.flatten() {
                    let path = item.path();
                    let Ok(meta) = fs::symlink_metadata(&path) else {
                        continue;
                    };
                    if metadata_is_link(&meta) || !meta.is_file() {
                        continue;
                    }
                    if path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                    {
                        fs::remove_file(&path)?;
                        removed_files += 1;
                    }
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
            note: format!("已清理 {removed_files} 个外部覆盖词库文件，恢复使用内置离线词库"),
        };
        self.audit_store.try_push(record)?;

        Ok(ClearOverridePacksReport {
            removed_files,
            active_packs,
        })
    }
}
