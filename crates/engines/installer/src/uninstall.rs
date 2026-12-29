//! L1-L4 tiered safe uninstall dry-run preview (`UninstallPlan`) and durable crash-recoverable
//! guarded execution (`uninstall-tx.json`).
//!
//! Guarantees (Suite E-#6):
//! - Generates a read-only `UninstallPlan` with a deterministic `plan_digest` binding exact
//!   `install_id`, `version`, `artifact_sha256`, `install_updated_at`, paths, tiers, preserved
//!   user data, and PATH entries — even same-version republishes with different package contents
//!   invalidate old previews!
//! - Re-reads `ManagedInstallRecord` strictly INSIDE the held `TargetLockGuard` before executing.
//! - Rejects dangerous L1/L4 overlap BEFORE deleting a single file: when L4 is preserved and any
//!   preserved user-data directory equals or lies inside a path slated for removal, refuses both
//!   preview and execution.
//! - Enforces exact replay scope consistency: if an interrupted `uninstall-tx.json` exists, a
//!   restart MUST preview/submit a plan matching the interrupted transaction's `plan_digest` and
//!   tier flags (never silently deleting L4 under a default "preserve L4" preview!).
//! - Executes an optional `post_audit_hook` (e.g. workbench portable unregistration & Codex shared
//!   `localeOverride` revert) AFTER audit commits and STRICTLY BEFORE removing `ManagedInstallRecord`
//!   and `uninstall-tx.json`, so any crash in workbench finalization stays 100% retryable with
//!   exactly 1 audit record.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use crate::paths::is_symlink_or_reparse;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tx_engine::{
    discover_pending_journals_readonly, file_sha256_hex, retry_transient_fs, sha256_hex,
    validate_id, write_atomic_json, AuditRecord, AuditSink, SharedStateRoot, TargetLockGuard,
};

use crate::cli_manager::{reconcile_path_entries_after_removal, PathEnvStore};
use crate::manifest::InstallerKind;
use crate::native_installer::{NativeExecOutcome, NativeInstallerDriver};
use crate::records::{
    get_managed_install, list_managed_installs, normalize_path_key, remove_managed_install,
    ManagedInstallRecord, OwnedPathEntry,
};
use crate::{InstallerError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UninstallFault {
    None,
    /// Simulates crash right after persisting `uninstall-tx.json` and BEFORE deleting any file.
    BeforeDeleteAfterJournal,
    AfterDeleteBeforePathCleanup,
    AfterPathBeforeAudit,
    /// Simulates crash right after `app-uninstall` audit committed and BEFORE workbench
    /// post-uninstall finalization (`remove_registered_portable` + `localeOverride` revert).
    AfterAuditBeforePostHook,
    /// Simulates crash right after removing `ManagedInstallRecord` and BEFORE removing `uninstall-tx.json`.
    AfterRecordRemovalBeforeMarkerCleanup,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum UninstallTier {
    L1AppBody,
    L2ToolState,
    L3CachesAndTemps,
    L4UserDataAndChats,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UninstallSelection {
    pub include_l2_tool_state: bool,
    pub include_l3_caches: bool,
    pub include_l4_user_data: bool,
    /// Explicit second-confirmation flag required whenever `include_l4_user_data == true`.
    pub confirm_l4_data_loss: bool,
}

impl Default for UninstallSelection {
    fn default() -> Self {
        Self {
            include_l2_tool_state: true,
            include_l3_caches: false,
            include_l4_user_data: false,
            confirm_l4_data_loss: false,
        }
    }
}

impl UninstallSelection {
    fn includes(&self, tier: UninstallTier) -> bool {
        match tier {
            UninstallTier::L1AppBody => true,
            UninstallTier::L2ToolState => self.include_l2_tool_state,
            UninstallTier::L3CachesAndTemps => self.include_l3_caches,
            UninstallTier::L4UserDataAndChats => self.include_l4_user_data,
        }
    }

    pub fn same_tiers(&self, other: &Self) -> bool {
        self.include_l2_tool_state == other.include_l2_tool_state
            && self.include_l3_caches == other.include_l3_caches
            && self.include_l4_user_data == other.include_l4_user_data
    }
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UninstallPlanItem {
    pub tier: UninstallTier,
    pub path: PathBuf,
    pub description: String,
    pub bytes: u64,
    pub will_remove: bool,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UninstallPlan {
    pub install_id: String,
    pub app_id: String,
    pub version: String,
    pub artifact_sha256: String,
    pub install_updated_at: String,
    pub install_method: InstallerKind,
    pub install_root: PathBuf,
    pub items: Vec<UninstallPlanItem>,
    pub preserved_user_data: Vec<PathBuf>,
    pub path_entries_to_remove: Vec<PathBuf>,
    pub path_entries_kept_shared: Vec<PathBuf>,
    pub total_remove_bytes: u64,
    pub l4_confirmation_required: bool,
    /// `true` when this plan was loaded from a persisted unfinished `uninstall-tx.json`.
    #[serde(default)]
    pub resuming_interrupted_tx: bool,
    /// `true` when an interrupted `uninstall-tx.json` already completed file deletion
    /// (`files_deleted == true`) and only needs PATH/audit/post-hook/record finalization.
    #[serde(default)]
    pub files_already_deleted: bool,
    /// Exact tier selection bound to this plan (`confirm_l4_data_loss` always `false` in preview).
    #[serde(default)]
    pub effective_selection: UninstallSelection,
    /// Deterministic SHA-256 digest binding the exact reviewed preview & install generation to execution.
    pub plan_digest: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UninstallExecutionReport {
    pub install_id: String,
    pub removed_paths: Vec<PathBuf>,
    pub preserved_user_data: Vec<PathBuf>,
    pub removed_path_entries: Vec<PathBuf>,
}

/// Previous v1 plans omitted an empty tx directory. In that case the
/// reviewed paths alone cannot identify the inventory rules. Keep this
/// discriminator inside the extensible plan, off the wire and outside the
/// closed journal envelope. Older readers can still decode the flat plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedPlan {
    #[serde(flatten)]
    plan: UninstallPlan,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    archive_inventory: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UninstallTxJournal {
    schema_version: u32,
    tx_id: String,
    install_id: String,
    app_id: String,
    version: String,
    install_root: PathBuf,
    artifact_sha256: String,
    plan_digest: String,
    selection: UninstallSelection,
    original_plan: RecordedPlan,
    items_to_delete: Vec<PathBuf>,
    preserved_user_data: Vec<PathBuf>,
    owned_path_entries: Vec<OwnedPathEntry>,
    /// Before any vendor UI, bind the complete managed record. Older v1
    /// journals were created after the wizard and have no such phase.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "handoff_digest"
    )]
    native_handoff: Option<String>,
    #[serde(default)]
    removed_paths: Vec<PathBuf>,
    #[serde(default)]
    removed_path_entries: Vec<PathBuf>,
    #[serde(default)]
    files_deleted: bool,
    #[serde(default)]
    path_cleaned: bool,
    #[serde(default)]
    audit_committed: bool,
    #[serde(default)]
    post_hook_completed: bool,
}

// Until departure has been proven, neither txId nor originalPlan may be at
// the top level. An older manager must reject this marker, even though its
// v1 reader silently ignores unknown fields.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PendingNative<T> {
    pending_native_uninstall: T,
}

fn handoff_digest<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<String>, D::Error> {
    let digest = String::deserialize(input)?;
    if !tx_engine::is_sha256_hex(&digest) {
        return Err(serde::de::Error::custom("invalid native uninstall digest"));
    }
    Ok(Some(digest))
}

impl UninstallTxJournal {
    /// Return whether an old inline handoff needs fencing on explicit recovery.
    /// Both shapes reject unknown top-level fields, including mixed records.
    fn decode(raw: &[u8]) -> Result<(Self, bool)> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Marker {
            Awaiting(PendingNative<UninstallTxJournal>),
            Flat(UninstallTxJournal),
        }
        let (journal, wrapped) = match serde_json::from_slice::<Marker>(raw)? {
            Marker::Awaiting(v) => (v.pending_native_uninstall, true),
            Marker::Flat(v) => (v, false),
        };
        let pending = journal.native_handoff.is_some();
        if journal.schema_version != 1
            || (wrapped && !pending)
            || (pending
                && (journal.original_plan.plan.install_method != InstallerKind::NativeInstaller
                    || journal.files_deleted
                    || journal.path_cleaned
                    || journal.audit_committed
                    || journal.post_hook_completed
                    || !journal.removed_paths.is_empty()
                    || !journal.removed_path_entries.is_empty()))
        {
            return Err(InstallerError::ManualReviewRequired(
                "原生卸载交接记录损坏，已保留所有清理项目。".into(),
            ));
        }
        Ok((journal, pending && !wrapped))
    }

    fn persist_pending(&self, marker: &Path) -> Result<()> {
        write_atomic_json(
            marker,
            &PendingNative {
                pending_native_uninstall: self,
            },
            &format!("uninst-{}", self.tx_id),
        )?;
        Ok(())
    }

    fn is_fully_completed(&self) -> bool {
        self.files_deleted && self.path_cleaned && self.audit_committed && self.post_hook_completed
    }

    // The journal contains redundant execution fields, including a raw list
    // of recursive removals. Never treat those fields as independent authority.
    fn validate_replay(&self, shared: &SharedStateRoot, root: &Path) -> Result<()> {
        let plan = &self.original_plan.plan;
        let invalid = || {
            InstallerError::ManualReviewRequired(
                "卸载恢复记录与原预览或当前安装登记不一致，已中止操作并保留恢复记录。".into(),
            )
        };
        validate_id(&self.tx_id)?;
        if self.schema_version != 1
            || self.install_id != plan.install_id
            || self.app_id != plan.app_id
            || self.version != plan.version
            || self.artifact_sha256 != plan.artifact_sha256
            || self.install_root != plan.install_root
            || normalize_path_key(root) != normalize_path_key(&plan.install_root)
            || self.plan_digest != plan.plan_digest
            || self.plan_digest != compute_plan_digest(plan)?
            || !self.selection.same_tiers(&plan.effective_selection)
            || plan
                .items
                .iter()
                .any(|i| i.will_remove != self.selection.includes(i.tier))
            || self.items_to_delete != removal_paths(plan)
            || self.preserved_user_data != plan.preserved_user_data
            || (self.native_handoff.is_some()
                && (plan.install_method != InstallerKind::NativeInstaller || self.files_deleted))
            || (self.path_cleaned && !self.files_deleted)
            || (self.audit_committed && !self.path_cleaned)
            || (self.post_hook_completed && !self.audit_committed)
        {
            return Err(invalid());
        }
        // After a crash during final marker cleanup there may no longer be a record.
        let Some(record) = get_managed_install(shared, &self.install_id)? else {
            return if self.is_fully_completed() {
                Ok(())
            } else {
                Err(invalid())
            };
        };
        let primary = match record.install_method {
            InstallerKind::CliBinary => record.binary_path.as_ref().ok_or_else(invalid)?,
            _ => &record.install_root,
        };
        if let Some(expected) = &self.native_handoff {
            if *expected != sha256_hex(&serde_json::to_vec(&record)?) {
                return Err(invalid());
            }
        }
        let registered_l1 = std::iter::once(primary).chain(&record.owned_shortcuts);
        let planned_l1 = plan
            .items
            .iter()
            .filter(|i| i.tier == UninstallTier::L1AppBody)
            .map(|i| &i.path);
        let (_, state) = shared.install_dir_for(root)?;
        let allowed_l2 = l2_targets(shared, &state).map(|(path, _)| path);
        // Existing v1 plans named the hot directory. Preserve their exact
        // scope, still subject to the pending-work barrier before replay.
        let legacy_tx = shared.tx_dir_for(&state);
        if record.install_root != plan.install_root
            || record.app_id != plan.app_id
            || record.install_method != plan.install_method
            || record.version != plan.version
            || record.updated_at != plan.install_updated_at
            || record.artifact_sha256 != plan.artifact_sha256
            || record.owned_path_entries != self.owned_path_entries
            || !registered_l1.eq(planned_l1)
            || plan.items.iter().any(|i| {
                i.tier == UninstallTier::L2ToolState
                    && i.path != legacy_tx
                    && !allowed_l2.contains(&i.path)
            })
        {
            return Err(invalid());
        }
        if !self.files_deleted {
            assert_no_preserved_user_data_overlap(&plan.items, &plan.preserved_user_data)?;
        }
        Ok(())
    }
}

fn removal_paths(plan: &UninstallPlan) -> Vec<PathBuf> {
    plan.items
        .iter()
        .filter(|i| i.will_remove && plan.effective_selection.includes(i.tier))
        .filter(|i| {
            !(i.tier == UninstallTier::L1AppBody
                && plan.install_method == InstallerKind::NativeInstaller
                && i.path == plan.install_root)
        })
        .map(|i| i.path.clone())
        .collect()
}

fn uninstall_tx_marker(lock: &TargetLockGuard) -> PathBuf {
    lock.install_state_dir().join("uninstall-tx.json")
}

/// Check whether `state_dir` has a genuinely unfinished `uninstall-tx.json`.
/// If a leftover marker is already 100% completed (crash happened between removing `ManagedInstallRecord`
/// and removing the marker file), cleans up the stale marker automatically so future installs are not blocked.
pub(crate) fn has_unfinished_uninstall_tx(
    state_dir: &Path,
    before_cleanup: &dyn Fn() -> Result<()>,
) -> Result<bool> {
    let marker = state_dir.join("uninstall-tx.json");
    if !marker.try_exists()? {
        return Ok(false);
    }
    let (jrn, _) = UninstallTxJournal::decode(&fs::read(tx_engine::checked_path(&marker)?)?)?;
    if jrn.is_fully_completed() {
        // A completed native receipt may still own its registration if the
        // process stopped between the post-hook checkpoint and unregistering.
        if jrn.original_plan.plan.install_method == InstallerKind::NativeInstaller {
            let parent = state_dir.parent().ok_or_else(|| {
                InstallerError::UnsafePath("无法核对原生卸载的共享状态目录。".into())
            })?;
            let shared = SharedStateRoot::with_base_dir(parent.to_owned());
            if get_managed_install(&shared, &jrn.install_id)?.is_some() {
                return Ok(true);
            }
        }
        before_cleanup()?;
        retry_transient_fs(|| fs::remove_file(&marker))?;
        return Ok(false);
    }
    Ok(true)
}

/// Strictly read-only inspection of an unfinished `uninstall-tx.json` (if any) for `install_root`.
pub fn inspect_pending_uninstall_plan(
    shared: &SharedStateRoot,
    install_root: &Path,
) -> Result<Option<(UninstallPlan, UninstallSelection)>> {
    let Ok((_, state_dir)) = shared.install_dir_for(install_root) else {
        return Ok(None);
    };
    let marker = state_dir.join("uninstall-tx.json");
    if !marker.try_exists()? {
        return Ok(None);
    }
    let (jrn, _) = UninstallTxJournal::decode(&fs::read(tx_engine::checked_path(&marker)?)?)?;
    jrn.validate_replay(shared, install_root)?;
    if jrn.is_fully_completed()
        && (jrn.original_plan.plan.install_method != InstallerKind::NativeInstaller
            || get_managed_install(shared, &jrn.install_id)?.is_none())
    {
        return Ok(None);
    }
    let mut plan = jrn.original_plan.plan;
    plan.files_already_deleted = jrn.files_deleted;
    Ok(Some((plan, jrn.selection)))
}

/// Returns `true` if `container` equals `inner` or is a parent directory containing `inner`.
/// Deleting `container` recursively would also delete `inner`!
pub fn path_contains_or_equals(container: &Path, inner: &Path) -> bool {
    let c = normalize_path_key(container);
    let i = normalize_path_key(inner);
    let c_trimmed = c.trim_end_matches('/');
    let i_trimmed = i.trim_end_matches('/');
    i_trimmed == c_trimmed || i_trimmed.starts_with(&format!("{c_trimmed}/"))
}

fn measure_path_bytes_no_follow(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if is_symlink_or_reparse(path).unwrap_or(true) {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if meta.is_dir() {
        let mut total = 0u64;
        if let Ok(entries) = fs::read_dir(path) {
            for e in entries.flatten() {
                total = total.saturating_add(measure_path_bytes_no_follow(&e.path()));
            }
        }
        return total;
    }
    0
}

fn verify_removal_target(path: &Path) -> Result<()> {
    // Traversal is a malformed transaction target. A link anywhere along an
    // otherwise valid absolute path is an unsafe installer removal candidate.
    let physical = tx_engine::checked_path(path).map_err(|err| {
        if path.is_absolute()
            && !path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            tree_error(err)
        } else {
            InstallerError::Tx(err)
        }
    })?;
    if physical.parent().is_none() {
        return Err(InstallerError::UnsafePath(path.display().to_string()));
    }
    tx_engine::ensure_tree_has_no_links(path).map_err(tree_error)
}

fn is_file_target(plan: &UninstallPlan, path: &Path) -> bool {
    plan.items.iter().any(|item| {
        item.path == path
            && match item.tier {
                UninstallTier::L1AppBody => {
                    plan.install_method == InstallerKind::CliBinary || path != plan.install_root
                }
                UninstallTier::L2ToolState => {
                    path.file_name().is_some_and(|name| name == PROVENANCE)
                }
                _ => false,
            }
    })
}

fn verify_app_body(plan: &UninstallPlan) -> Result<()> {
    if plan.install_method == InstallerKind::PortableZip && plan.install_root.try_exists()? {
        if !plan.install_root.is_dir() || plan.install_root.parent().is_none() {
            return Err(InstallerError::UnsafePath(
                plan.install_root.display().to_string(),
            ));
        }
        crate::portable_publish::ensure_no_unowned_files(&plan.install_root, &plan.app_id)?;
    }
    for item in plan.items.iter().filter(|i| i.will_remove) {
        let file_target = is_file_target(plan, &item.path);
        if item.tier == UninstallTier::L2ToolState
            && !file_target
            && item.path.try_exists()?
            && !item.path.is_dir()
        {
            return Err(InstallerError::PreconditionFailed(format!(
                "备份或事务目录 {} 已被其他对象替换，已中止卸载。",
                item.path.display()
            )));
        }
        if file_target && item.path.try_exists()? && !item.path.is_file() {
            return Err(InstallerError::PreconditionFailed(format!(
                "受管文件 {} 已被目录或其他类型的对象替换，已中止卸载。",
                item.path.display()
            )));
        }
    }
    Ok(())
}

fn verify_cli_binary(plan: &UninstallPlan) -> Result<()> {
    if plan.install_method == InstallerKind::CliBinary {
        let bin = &plan
            .items
            .first()
            .ok_or_else(|| {
                InstallerError::PreconditionFailed("安装记录缺少受管命令行程序路径。".into())
            })?
            .path;
        if bin.try_exists()? && !file_sha256_hex(bin)?.eq_ignore_ascii_case(&plan.artifact_sha256) {
            return Err(InstallerError::PreconditionFailed(format!(
                "检测到受管 CLI 文件 {} 已被用户或外部程序替换，已保留该文件并中止卸载。",
                bin.display()
            )));
        }
    }
    Ok(())
}

fn tree_error(err: tx_engine::TxError) -> InstallerError {
    match err {
        tx_engine::TxError::UnsafePath(path) => InstallerError::UnsafePath(path),
        tx_engine::TxError::Io(err) => InstallerError::Io(err),
        other => other.into(),
    }
}

#[derive(Serialize)]
struct CanonicalPlanDigestInput<'a> {
    install_id: &'a str,
    app_id: &'a str,
    version: &'a str,
    artifact_sha256: &'a str,
    install_updated_at: &'a str,
    install_method: InstallerKind,
    install_root: String,
    items: Vec<(UninstallTier, String, bool)>,
    preserved_user_data: Vec<String>,
    path_entries_to_remove: Vec<String>,
    path_entries_kept_shared: Vec<String>,
}

fn compute_plan_digest(plan: &UninstallPlan) -> Result<String> {
    let input = CanonicalPlanDigestInput {
        install_id: &plan.install_id,
        app_id: &plan.app_id,
        version: &plan.version,
        artifact_sha256: &plan.artifact_sha256,
        install_updated_at: &plan.install_updated_at,
        install_method: plan.install_method,
        install_root: normalize_path_key(&plan.install_root),
        items: plan
            .items
            .iter()
            .map(|i| (i.tier, normalize_path_key(&i.path), i.will_remove))
            .collect(),
        preserved_user_data: plan
            .preserved_user_data
            .iter()
            .map(|p| normalize_path_key(p))
            .collect(),
        path_entries_to_remove: plan
            .path_entries_to_remove
            .iter()
            .map(|p| normalize_path_key(p))
            .collect(),
        path_entries_kept_shared: plan
            .path_entries_kept_shared
            .iter()
            .map(|p| normalize_path_key(p))
            .collect(),
    };
    let bytes = serde_json::to_vec(&input)?;
    Ok(sha256_hex(&bytes))
}

fn assert_no_preserved_user_data_overlap(
    items: &[UninstallPlanItem],
    preserved_user_data: &[PathBuf],
) -> Result<()> {
    for protected in preserved_user_data {
        for item in items.iter().filter(|i| i.will_remove) {
            if path_contains_or_equals(&item.path, protected) {
                return Err(InstallerError::PreconditionFailed(format!(
                    "检测到受保护的用户数据目录（{}）与待删除路径（{}）重合或位于其下，无法安全区分归属；为避免误删配置与聊天记录，已中止卸载。",
                    protected.display(),
                    item.path.display()
                )));
            }
        }
    }
    Ok(())
}

/// Generate a strictly READ-ONLY L1-L4 `UninstallPlan` dry-run preview.
/// If an unfinished `uninstall-tx.json` already exists for `record.install_root`, returns that
/// persisted original plan directly with `resuming_interrupted_tx = true` and its exact locked
/// `effective_selection` (with `confirm_l4_data_loss = false` so L4 always requires fresh explicit
/// confirmation after restart!), allowing Tab 2 to display and resume any interrupted non-default
/// uninstall on the very first preview click.
pub fn build_uninstall_plan(
    shared: &SharedStateRoot,
    record: &ManagedInstallRecord,
    selection: &UninstallSelection,
    cache_paths: &[PathBuf],
    user_data_paths: &[PathBuf],
) -> Result<UninstallPlan> {
    if let Some((mut pending_plan, pending_sel)) =
        inspect_pending_uninstall_plan(shared, &record.install_root)?
    {
        if pending_plan.install_id != record.install_id {
            return Err(InstallerError::ManualReviewRequired(
                "同一目录有其他安装的未完成卸载，请先恢复原计划。".into(),
            ));
        }
        pending_plan.resuming_interrupted_tx = true;
        pending_plan.effective_selection = UninstallSelection {
            include_l2_tool_state: pending_sel.include_l2_tool_state,
            include_l3_caches: pending_sel.include_l3_caches,
            include_l4_user_data: pending_sel.include_l4_user_data,
            confirm_l4_data_loss: false,
        };
        pending_plan.l4_confirmation_required = pending_sel.include_l4_user_data;
        if !pending_plan.files_already_deleted {
            verify_app_body(&pending_plan)?;
            if pending_plan.install_method == InstallerKind::NativeInstaller {
                // A user can re-preview after a wizard changed a cache. Never
                // expand the paths or tiers from the original decision.
                for item in &mut pending_plan.items {
                    if item.will_remove && item.tier != UninstallTier::L1AppBody {
                        item.bytes = measure_path_bytes_no_follow(&item.path);
                    }
                }
                pending_plan.total_remove_bytes = pending_plan
                    .items
                    .iter()
                    .filter(|item| item.will_remove)
                    .map(|item| item.bytes)
                    .fold(0, u64::saturating_add);
            }
        }
        return Ok(pending_plan);
    }
    current_uninstall_plan(
        shared,
        record,
        selection,
        cache_paths,
        user_data_paths,
        None,
    )
}

pub const PROVENANCE: &str = "store-provenance.json";

/// Inventory shared by managed uninstall and the desktop cleanup preview.
/// The live tx directory is never a candidate for a new plan.
pub fn l2_targets(shared: &SharedStateRoot, state: &Path) -> [(PathBuf, &'static str); 3] {
    [
        (shared.backups_dir_for(state), "本工具创建的版本绑定备份集"),
        (state.join("tx-archive"), "已完成的历史事务日志目录"),
        (state.join(PROVENANCE), "商店安装包来源记录"),
    ]
}

fn has_other_owner(records: &[ManagedInstallRecord], install_id: &str, root: &Path) -> bool {
    let key = normalize_path_key(root);
    records.iter().any(|other| {
        other.install_id != install_id && normalize_path_key(&other.install_root) == key
    })
}

fn current_uninstall_plan(
    shared: &SharedStateRoot,
    record: &ManagedInstallRecord,
    selection: &UninstallSelection,
    cache_paths: &[PathBuf],
    user_data_paths: &[PathBuf],
    native_replay: Option<&RecordedPlan>,
) -> Result<UninstallPlan> {
    let mut items = Vec::new();

    // L1: App body (mandatory)
    match record.install_method {
        InstallerKind::PortableZip => {
            items.push(UninstallPlanItem {
                tier: UninstallTier::L1AppBody,
                path: record.install_root.clone(),
                description: "受管便携应用目录".into(),
                bytes: measure_path_bytes_no_follow(&record.install_root),
                will_remove: true,
            });
        }
        InstallerKind::CliBinary => {
            let bin = record.binary_path.as_ref().ok_or_else(|| {
                InstallerError::PreconditionFailed("安装记录缺少受管命令行程序路径。".into())
            })?;
            items.push(UninstallPlanItem {
                tier: UninstallTier::L1AppBody,
                path: bin.clone(),
                description: "受管命令行可执行文件".into(),
                bytes: measure_path_bytes_no_follow(bin),
                will_remove: true,
            });
        }
        InstallerKind::NativeInstaller => {
            items.push(UninstallPlanItem {
                tier: UninstallTier::L1AppBody,
                path: record.install_root.clone(),
                description: format!(
                    "系统注册应用卸载（{}）",
                    record
                        .system_product_id
                        .as_deref()
                        .unwrap_or(&record.app_id)
                ),
                bytes: 0,
                will_remove: true,
            });
        }
    }

    for sc in &record.owned_shortcuts {
        items.push(UninstallPlanItem {
            tier: UninstallTier::L1AppBody,
            path: sc.clone(),
            description: "由本工具创建的快捷方式".into(),
            bytes: measure_path_bytes_no_follow(sc),
            will_remove: true,
        });
    }

    // L2: Tool state (BackupSet & completed tx history under shared state)
    let (_, state_dir) = shared.install_dir_for(&record.install_root)?;
    let [backups, archive, provenance] = l2_targets(shared, &state_dir);
    let hot = shared.tx_dir_for(&state_dir);
    // Replay only the layout reviewed before launching the native wizard.
    // Journals written during the transition may already name archive files.
    let mut targets = vec![backups];
    if native_replay.is_some_and(|recorded| {
        !recorded.archive_inventory
            && !recorded.plan.items.iter().any(|item| {
                item.tier == UninstallTier::L2ToolState
                    && (item.path == archive.0 || item.path == provenance.0)
            })
    }) {
        let hot = tx_engine::checked_path(&hot)?;
        if hot.is_dir() && fs::read_dir(&hot)?.next().transpose()?.is_some() {
            targets.push((hot, archive.1));
        }
    } else {
        targets.extend([archive, provenance]);
    }
    let all_records = list_managed_installs(shared)?;
    // CLI tools can share one physical bin directory and therefore one
    // archive. No per-file proof authorizes retiring a sibling's journal.
    if has_other_owner(&all_records, &record.install_id, &record.install_root) {
        targets.clear();
    }
    for (path, description) in targets {
        if path.try_exists()? {
            items.push(UninstallPlanItem {
                tier: UninstallTier::L2ToolState,
                bytes: measure_path_bytes_no_follow(&path),
                path,
                description: description.into(),
                will_remove: selection.include_l2_tool_state,
            });
        }
    }

    // L3: Caches & temporary download files
    for cache in cache_paths {
        items.push(UninstallPlanItem {
            tier: UninstallTier::L3CachesAndTemps,
            path: cache.clone(),
            description: "应用缓存或下载临时目录".into(),
            bytes: measure_path_bytes_no_follow(cache),
            will_remove: selection.include_l3_caches,
        });
    }

    // L4: User configuration & chat history (default preserved!)
    let mut preserved_user_data = Vec::new();
    for data_path in user_data_paths {
        items.push(UninstallPlanItem {
            tier: UninstallTier::L4UserDataAndChats,
            path: data_path.clone(),
            description: "用户个人配置与历史聊天记录（删除后不可恢复）".into(),
            bytes: measure_path_bytes_no_follow(data_path),
            will_remove: selection.include_l4_user_data,
        });
        if !selection.include_l4_user_data {
            preserved_user_data.push(data_path.clone());
        }
    }

    // P1-2: Refuse immediately if any preserved L4 directory overlaps with any path slated for deletion!
    assert_no_preserved_user_data_overlap(&items, &preserved_user_data)?;

    // Compute which owned PATH entries would be removed vs kept because another managed CLI uses them.
    let mut path_entries_to_remove = Vec::new();
    let mut path_entries_kept_shared = Vec::new();
    for pe in &record.owned_path_entries {
        if !pe.added_by_cca {
            continue;
        }
        let key = normalize_path_key(&pe.dir);
        let used_by_other = all_records.iter().any(|other| {
            other.install_id != record.install_id
                && other
                    .owned_path_entries
                    .iter()
                    .any(|o| normalize_path_key(&o.dir) == key)
        });
        if used_by_other {
            path_entries_kept_shared.push(pe.dir.clone());
        } else {
            path_entries_to_remove.push(pe.dir.clone());
        }
    }

    let total_remove_bytes = items
        .iter()
        .filter(|i| i.will_remove)
        .map(|i| i.bytes)
        .fold(0u64, u64::saturating_add);

    let mut plan = UninstallPlan {
        install_id: record.install_id.clone(),
        app_id: record.app_id.clone(),
        version: record.version.clone(),
        artifact_sha256: record.artifact_sha256.clone(),
        install_updated_at: record.updated_at.clone(),
        install_method: record.install_method,
        install_root: record.install_root.clone(),
        items,
        preserved_user_data,
        path_entries_to_remove,
        path_entries_kept_shared,
        total_remove_bytes,
        l4_confirmation_required: selection.include_l4_user_data,
        resuming_interrupted_tx: false,
        files_already_deleted: false,
        effective_selection: UninstallSelection {
            include_l2_tool_state: selection.include_l2_tool_state,
            include_l3_caches: selection.include_l3_caches,
            include_l4_user_data: selection.include_l4_user_data,
            confirm_l4_data_loss: false,
        },
        plan_digest: String::new(),
    };
    verify_app_body(&plan)?;
    plan.plan_digest = compute_plan_digest(&plan)?;
    Ok(plan)
}

#[allow(clippy::too_many_arguments)]
fn finalize_uninstall_tx(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    marker: &Path,
    mut jrn: UninstallTxJournal,
    path_store: Option<&dyn PathEnvStore>,
    path_lock: Option<&TargetLockGuard>,
    audit_sink: &dyn AuditSink,
    post_audit_hook: impl FnOnce() -> Result<()>,
    fault: UninstallFault,
) -> Result<UninstallExecutionReport> {
    if fault == UninstallFault::BeforeDeleteAfterJournal {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: BeforeDeleteAfterJournal".into(),
        ));
    }

    if !jrn.files_deleted {
        // A sibling CLI may have arrived after this plan was journaled.
        // Narrow the actual removals under the root lock, without changing
        // the durable v1 preview or adding a path on replay.
        let shared_root = has_other_owner(
            &list_managed_installs(shared)?,
            &jrn.install_id,
            &jrn.install_root,
        );
        let plan = &jrn.original_plan.plan;
        let mut removals = Vec::new();
        for path in &jrn.items_to_delete {
            let state_entry = plan
                .items
                .iter()
                .any(|item| item.tier == UninstallTier::L2ToolState && item.path == *path);
            if shared_root && state_entry {
                continue;
            }
            verify_removal_target(path)?;
            removals.push((path, state_entry));
        }
        for (path, state_entry) in removals {
            if !path.try_exists()? {
                continue;
            }
            if is_file_target(plan, path) {
                retry_transient_fs(|| fs::remove_file(path))?;
            } else if state_entry {
                // Never fall back to unlinking a file that replaced this directory.
                verify_removal_target(path)?;
                retry_transient_fs(|| fs::remove_dir_all(path))?;
            } else {
                tx_engine::remove_tree_no_links(path).map_err(tree_error)?;
            }
            if !jrn.removed_paths.contains(path) {
                jrn.removed_paths.push(path.clone());
            }
        }
        jrn.files_deleted = true;
        write_atomic_json(marker, &jrn, &format!("uninst-{}", jrn.tx_id))?;
    }

    if fault == UninstallFault::AfterDeleteBeforePathCleanup {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterDeleteBeforePathCleanup".into(),
        ));
    }

    if !jrn.path_cleaned {
        if let Some(store) = path_store {
            let remaining: Vec<ManagedInstallRecord> = list_managed_installs(shared)?
                .into_iter()
                .filter(|r| r.install_id != jrn.install_id)
                .collect();
            jrn.removed_path_entries = reconcile_path_entries_after_removal(
                path_lock.ok_or_else(|| InstallerError::UnsafePath("共享 PATH 未加锁。".into()))?,
                &jrn.owned_path_entries,
                &remaining,
                store,
                &jrn.tx_id,
            )?;
        }
        jrn.path_cleaned = true;
        write_atomic_json(marker, &jrn, &format!("uninst-{}", jrn.tx_id))?;
    }

    if fault == UninstallFault::AfterPathBeforeAudit {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterPathBeforeAudit".into(),
        ));
    }

    if !jrn.audit_committed {
        audit_sink
            .append_idempotent(AuditRecord {
                timestamp: Utc::now().to_rfc3339(),
                app: jrn.app_id.clone(),
                action: "app-uninstall".into(),
                tx_id: Some(jrn.tx_id.clone()),
                root_id: Some(lock.root_id().to_string()),
                target_path: jrn.install_root.display().to_string(),
                before_sha256: Some(jrn.artifact_sha256.clone()),
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: format!(
                    "分级卸载完成（版本 {}，移除 {} 项，保留用户数据 {} 项，移除 PATH 条目 {} 项）",
                    jrn.version,
                    jrn.removed_paths.len(),
                    jrn.preserved_user_data.len(),
                    jrn.removed_path_entries.len()
                ),
            })
            .map_err(InstallerError::PreconditionFailed)?;
        jrn.audit_committed = true;
        write_atomic_json(marker, &jrn, &format!("uninst-{}", jrn.tx_id))?;
    }

    if fault == UninstallFault::AfterAuditBeforePostHook {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterAuditBeforePostHook".into(),
        ));
    }

    // P1-C: Execute workbench post-audit finalization (portable unregistration + conditional
    // shared Codex `localeOverride` revert) BEFORE removing `ManagedInstallRecord` and marker!
    if !jrn.post_hook_completed {
        post_audit_hook()?;
        jrn.post_hook_completed = true;
        write_atomic_json(marker, &jrn, &format!("uninst-{}", jrn.tx_id))?;
    }

    // Remove ManagedInstallRecord LAST so any earlier crash can still locate the record and replay!
    let _ = remove_managed_install(shared, &jrn.install_id)?;

    if fault == UninstallFault::AfterRecordRemovalBeforeMarkerCleanup {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterRecordRemovalBeforeMarkerCleanup".into(),
        ));
    }

    let _ = retry_transient_fs(|| fs::remove_file(marker));

    Ok(UninstallExecutionReport {
        install_id: jrn.install_id,
        removed_paths: jrn.removed_paths,
        preserved_user_data: jrn.preserved_user_data,
        removed_path_entries: jrn.removed_path_entries,
    })
}

fn acquire_uninstall_locks(
    shared: &SharedStateRoot,
    plan: &UninstallPlan,
    include_path: bool,
    hook_root: Option<&Path>,
    tx_id: &str,
    flavor_id: &str,
) -> Result<(TargetLockGuard, Vec<TargetLockGuard>)> {
    let mut resources = vec![plan.install_root.clone()];
    resources.extend(
        plan.items
            .iter()
            .filter(|i| i.tier == UninstallTier::L4UserDataAndChats && i.will_remove)
            .map(|i| i.path.clone()),
    );
    if include_path {
        resources.push(crate::cli_manager::path_lock_resource(shared));
    }
    if let Some(root) = hook_root {
        resources.push(root.to_owned());
    }
    let mut guards = shared.acquire_ordered_locks(&resources, flavor_id, tx_id, "uninstall")?;
    let (_, target) = tx_engine::canonical_install_root_id(&plan.install_root)?;
    let index = guards
        .iter()
        .position(|lock| lock.root_id() == target)
        .ok_or_else(|| InstallerError::UnsafePath("卸载目录在加锁期间发生变化。".into()))?;
    Ok((guards.remove(index), guards))
}

#[test]
fn native_handoff_rechecks_the_original_l2_layout_without_expanding_it() {
    use crate::manifest::{CatalogAppKind, ManifestProvenance};

    struct Departed;
    impl NativeInstallerDriver for Departed {
        fn query_installed_version(&self, _: &str) -> Result<Option<String>> {
            Ok(None)
        }
        fn run_installer(&self, _: &Path, _: &str, _: &str) -> Result<NativeExecOutcome> {
            panic!("recovery cannot launch an installer")
        }
        fn run_uninstaller(&self, _: &str) -> Result<NativeExecOutcome> {
            panic!("recovery cannot relaunch an uninstaller")
        }
    }
    impl AuditSink for Departed {
        fn append_idempotent(&self, row: AuditRecord) -> std::result::Result<(), String> {
            assert_eq!(row.action, "app-uninstall");
            Ok(())
        }
    }

    for (legacy, remove, has_hot) in [
        (false, true, true),
        (true, true, true),
        (true, false, true),
        (true, true, false),
        (true, false, false),
        (false, true, false),
    ] {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(tx_engine::next_tx_id("handoff-l2"));
        let shared = SharedStateRoot::with_base_dir(root.clone());
        let record = ManagedInstallRecord {
            install_id: "demo-native".into(),
            app_id: "demo".into(),
            kind: CatalogAppKind::Desktop,
            scope: "user".into(),
            install_method: InstallerKind::NativeInstaller,
            version: "1.0".into(),
            artifact_sha256: sha256_hex(b"fixture"),
            install_root: crate::native_installer::product_lock_anchor(&shared, "demo"),
            binary_path: None,
            system_product_id: Some("demo".into()),
            owned_shortcuts: vec![],
            owned_path_entries: vec![],
            provenance: ManifestProvenance::UserSuppliedLocal {
                source_path: root.join("source"),
                manifest_sha256: sha256_hex(b"fixture"),
            },
            installed_at: "initial".into(),
            updated_at: "initial".into(),
        };
        crate::records::upsert_managed_install(&shared, record.clone()).unwrap();
        let selection = UninstallSelection {
            include_l2_tool_state: remove,
            ..Default::default()
        };
        let preview = || build_uninstall_plan(&shared, &record, &selection, &[], &[]).unwrap();
        let (_, state) = shared.install_dir_for(&record.install_root).unwrap();
        let hot = shared.tx_dir_for(&state);
        fs::create_dir_all(&hot).unwrap();
        if has_hot {
            fs::write(hot.join("prior"), b"old").unwrap();
        }
        let mut plan = preview();
        if legacy && has_hot {
            // 46fd782 included the nonempty tx directory even when L2 was unchecked.
            plan.items.push(UninstallPlanItem {
                tier: UninstallTier::L2ToolState,
                path: hot.clone(),
                description: "已完成的历史事务日志目录".into(),
                bytes: 3,
                will_remove: remove,
            });
            if remove {
                plan.total_remove_bytes += 3;
            }
            plan.plan_digest = compute_plan_digest(&plan).unwrap();
        }
        let journal = UninstallTxJournal {
            schema_version: 1,
            tx_id: "review".into(),
            install_id: record.install_id.clone(),
            app_id: record.app_id.clone(),
            version: record.version.clone(),
            install_root: record.install_root.clone(),
            artifact_sha256: record.artifact_sha256.clone(),
            plan_digest: plan.plan_digest.clone(),
            selection: selection.clone(),
            items_to_delete: removal_paths(&plan),
            original_plan: RecordedPlan {
                plan,
                archive_inventory: !legacy,
            },
            preserved_user_data: vec![],
            owned_path_entries: vec![],
            native_handoff: Some(sha256_hex(&serde_json::to_vec(&record).unwrap())),
            removed_paths: vec![],
            removed_path_entries: vec![],
            files_deleted: false,
            path_cleaned: false,
            audit_committed: false,
            post_hook_completed: false,
        };
        let marker = state.join("uninstall-tx.json");
        journal.persist_pending(&marker).unwrap();
        let decoded: serde_json::Value =
            serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        let flat = &decoded["pendingNativeUninstall"]["originalPlan"];
        assert_eq!(flat.get("archiveInventory").is_some(), !legacy);
        assert_eq!(
            serde_json::from_value::<UninstallPlan>(flat.clone()).unwrap(),
            journal.original_plan.plan
        );
        let archive = state.join("tx-archive");
        fs::create_dir_all(&archive).unwrap();
        fs::write(archive.join("history"), b"settled").unwrap();
        fs::write(state.join(PROVENANCE), b"proof").unwrap();
        let reviewed = preview();
        assert!(reviewed.resuming_interrupted_tx);
        let resume = |plan| {
            execute_uninstall_plan(
                &shared,
                plan,
                &selection,
                None,
                Some(&Departed),
                "resume",
                "fixture",
                &Departed,
            )
        };
        if legacy {
            if remove && has_hot {
                fs::write(hot.join("prior"), b"changed length").unwrap();
                assert!(resume(&reviewed).is_err());
                assert!(marker.is_file() && hot.is_dir());
            }
            resume(&preview()).unwrap();
            assert!(!marker.exists());
            assert_eq!(hot.exists(), !remove || !has_hot);
        } else {
            // A new handoff must not accept a changed L2 inventory.
            assert!(resume(&reviewed).is_err());
            assert!(marker.is_file() && hot.is_dir());
        }
        assert_eq!(fs::read(archive.join("history")).unwrap(), b"settled");
        assert_eq!(fs::read(state.join(PROVENANCE)).unwrap(), b"proof");
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn joint_review_managed_removal_preserves_pending_backup_work() {
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(tx_engine::next_tx_id("pending-backup"));
    fs::create_dir(&base).unwrap();
    let state = SharedStateRoot::with_base_dir(base.join("state"));
    let lock = state
        .try_acquire_lock(&base.join("copy"), "test", "check", "uninstall")
        .unwrap();
    let root = lock.install_state_dir();
    let receipts = root.join("backup-preparing");
    fs::create_dir(&receipts).unwrap();
    fs::write(receipts.join("unpublished.tmp"), b"temporary").unwrap();
    ensure_no_pending_mutation(&lock).unwrap();
    for marker in [
        "backup-gc.json",
        "signing-backup-plan.json",
        "backup-preparing/old.json",
    ] {
        let path = root.join(marker);
        fs::write(&path, b"{}").unwrap();
        assert!(ensure_no_pending_mutation(&lock).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{}");
        fs::remove_file(path).unwrap();
    }
    let trash = root.join("backups/.gc-trash");
    fs::create_dir_all(&trash).unwrap();
    assert!(ensure_no_pending_mutation(&lock).is_err());
    fs::remove_dir(trash).unwrap();
    ensure_no_pending_mutation(&lock).unwrap();
    drop(lock);
    fs::remove_dir_all(base).unwrap();
}

fn ensure_no_pending_mutation(lock: &TargetLockGuard) -> Result<()> {
    let state = lock.install_state_dir();
    crate::cli_manager::require_no_pending_cli_install(state)?;
    if tx_engine::has_pending_backup_work(state)? {
        return Err(InstallerError::PreconditionFailed(
            "目标目录有未结算的备份操作，请先完成恢复后再卸载。".into(),
        ));
    }
    let pending = discover_pending_journals_readonly(state)?;
    if let Some(jrn) = pending.iter().find(|j| j.is_blocking()) {
        return Err(InstallerError::ManualReviewRequired(format!(
            "目标目录存在尚未完成恢复或收尾的事务 {}（{:?}），请先完成恢复/收尾后再卸载。",
            jrn.tx_id, jrn.state
        )));
    }
    if state.join("dir-publish.json").try_exists()?
        || state.join("portable-staging.json").try_exists()?
    {
        return Err(InstallerError::PreconditionFailed(
            "目标目录存在尚未恢复的更新中断记录，请先完成恢复后再卸载。".into(),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn execute_uninstall_plan(
    shared: &SharedStateRoot,
    plan: &UninstallPlan,
    selection: &UninstallSelection,
    path_store: Option<&dyn PathEnvStore>,
    native_driver: Option<&dyn NativeInstallerDriver>,
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
) -> Result<UninstallExecutionReport> {
    execute_uninstall_plan_with_hooks(
        shared,
        plan,
        selection,
        path_store,
        native_driver,
        tx_id,
        flavor_id,
        audit_sink,
        None,
        None,
        UninstallFault::None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_uninstall_plan_with_fault(
    shared: &SharedStateRoot,
    plan: &UninstallPlan,
    selection: &UninstallSelection,
    path_store: Option<&dyn PathEnvStore>,
    native_driver: Option<&dyn NativeInstallerDriver>,
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
    fault: UninstallFault,
) -> Result<UninstallExecutionReport> {
    execute_uninstall_plan_with_hooks(
        shared,
        plan,
        selection,
        path_store,
        native_driver,
        tx_id,
        flavor_id,
        audit_sink,
        None,
        None,
        fault,
    )
}

/// Full uninstall execution entry supporting:
/// - `pre_delete_guard`: invoked strictly INSIDE held `install_root` + L4 `TargetLockGuard`s
///   BEFORE persisting `uninstall-tx.json` or deleting a single file (closing TOCTOU races where
///   another instance publishes a coexisting installation into an L4 directory).
/// - `post_audit_hook`: invoked AFTER `app-uninstall` audit commits and strictly BEFORE
///   `ManagedInstallRecord` and `uninstall-tx.json` are deleted.
#[allow(clippy::too_many_arguments)]
pub fn execute_uninstall_plan_with_hooks(
    shared: &SharedStateRoot,
    plan: &UninstallPlan,
    selection: &UninstallSelection,
    path_store: Option<&dyn PathEnvStore>,
    native_driver: Option<&dyn NativeInstallerDriver>,
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
    pre_delete_guard: Option<&dyn Fn() -> Result<()>>,
    post_audit_hook: Option<&dyn Fn() -> Result<()>>,
    fault: UninstallFault,
) -> Result<UninstallExecutionReport> {
    execute_uninstall_plan_with_shared_hook(
        shared,
        plan,
        selection,
        path_store,
        native_driver,
        tx_id,
        flavor_id,
        audit_sink,
        pre_delete_guard,
        None,
        |_| post_audit_hook.map_or(Ok(()), |hook| hook()),
        fault,
    )
}

/// A finalizer can also need a preserved resource, e.g. the profile holding
/// a locale field. Include it in the initial ordered lock set on fresh and
/// resumed uninstalls. The hook never acquires a second copy of a held lock.
#[allow(clippy::too_many_arguments)]
pub fn execute_uninstall_plan_with_shared_hook(
    shared: &SharedStateRoot,
    plan: &UninstallPlan,
    selection: &UninstallSelection,
    path_store: Option<&dyn PathEnvStore>,
    native_driver: Option<&dyn NativeInstallerDriver>,
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
    pre_delete_guard: Option<&dyn Fn() -> Result<()>>,
    hook_root: Option<&Path>,
    post_audit_hook: impl FnOnce(Option<&mut TargetLockGuard>) -> Result<()>,
    fault: UninstallFault,
) -> Result<UninstallExecutionReport> {
    validate_id(tx_id)?;
    if selection.include_l4_user_data && !selection.confirm_l4_data_loss {
        return Err(InstallerError::L4ConfirmationRequired);
    }

    let mut returned: Option<(String, Result<NativeExecOutcome>)> = None;
    loop {
        // Acquire the complete preview set, then recheck the plan digest and
        // ownership under these guards for both replay and a fresh operation.
        let (lock, mut resources) = acquire_uninstall_locks(
            shared,
            plan,
            path_store.is_some(),
            hook_root,
            tx_id,
            flavor_id,
        )?;
        let mut hook_lock = if let Some(root) = hook_root {
            let (_, id) = tx_engine::canonical_install_root_id(root)?;
            if lock.root_id() == id {
                // The installation lock owns this resource. The hook only
                // receives a distinct guard when there is a separate profile.
                None
            } else {
                let index = resources
                    .iter()
                    .position(|held| held.root_id() == id)
                    .ok_or_else(|| {
                        InstallerError::UnsafePath("共享目录在加锁期间发生变化。".into())
                    })?;
                Some(resources.remove(index))
            }
        } else {
            None
        };
        let path_lock = if path_store.is_some() {
            let (_, key) = tx_engine::canonical_install_root_id(
                &crate::cli_manager::path_lock_resource(shared),
            )?;
            let guard = resources
                .iter()
                .find(|guard| guard.root_id() == key)
                .ok_or_else(|| {
                    InstallerError::UnsafePath("卸载目录与共享 PATH 资源重合。".into())
                })?;
            Some(guard)
        } else {
            None
        };
        let marker = uninstall_tx_marker(&lock);

        // P1-B & P1-C: If a previous uninstall attempt crashed, verify exact plan/tier match before replaying!
        if marker.try_exists()? {
            let mut raw = fs::read(tx_engine::checked_path(&marker)?)?;
            if returned
                .as_ref()
                .is_some_and(|(digest, _)| *digest != sha256_hex(&raw))
            {
                return Err(InstallerError::ManualReviewRequired(
                    "卸载向导运行期间出现了其他卸载事务，请重新扫描。".into(),
                ));
            }
            let (mut existing, inline_handoff) = UninstallTxJournal::decode(&raw)?;
            if existing.is_fully_completed()
                && existing.original_plan.plan.install_method == InstallerKind::CliBinary
                && get_managed_install(shared, &existing.install_id)?.is_none()
                && returned.is_none()
                && !plan.resuming_interrupted_tx
            {
                // The previous CLI was unregistered before marker cleanup.
                // Re-enter the normal fresh-plan checks for the surviving CLI.
                existing.validate_replay(shared, lock.install_root())?;
                retry_transient_fs(|| fs::remove_file(&marker))?;
                tx_engine::sync_parent(&marker)?;
                continue;
            }
            if existing.install_id != plan.install_id {
                return Err(InstallerError::ManualReviewRequired(
                    "目标目录存在其他应用的未完成卸载事务，已拒绝继续。".into(),
                ));
            }
            existing.validate_replay(shared, lock.install_root())?;
            if existing.is_fully_completed() {
                if existing.original_plan.plan.install_method == InstallerKind::NativeInstaller
                    && (!plan.resuming_interrupted_tx
                        || !plan.files_already_deleted
                        || plan.plan_digest != existing.plan_digest
                        || compute_plan_digest(plan)? != existing.plan_digest
                        || !selection.same_tiers(&existing.selection)
                        || get_managed_install(shared, &existing.install_id)?.is_none())
                {
                    return Err(InstallerError::PreconditionFailed(
                        "原生卸载登记或确认范围已变化，请重新扫描。".into(),
                    ));
                }
                let _ = remove_managed_install(shared, &existing.install_id)?;
                let _ = retry_transient_fs(|| fs::remove_file(&marker));
                return Ok(UninstallExecutionReport {
                    install_id: existing.install_id,
                    removed_paths: existing.removed_paths,
                    preserved_user_data: existing.preserved_user_data,
                    removed_path_entries: existing.removed_path_entries,
                });
            }
            let supplied_digest = compute_plan_digest(plan)?;
            if existing.plan_digest != plan.plan_digest
                || supplied_digest != existing.plan_digest
                || !selection.same_tiers(&existing.selection)
                || (existing.selection.include_l4_user_data && !selection.confirm_l4_data_loss)
            {
                return Err(InstallerError::PreconditionFailed(
                "当前提交的卸载计划与尚未完成的历史卸载事务范围不一致（可能存在 L4 或清理层级差异），已拒绝继续；请按原中断计划重新预览并确认恢复。".into(),
            ));
            }
            if existing.original_plan.plan.install_method == InstallerKind::NativeInstaller
                && (!existing.files_deleted || !existing.path_cleaned)
            {
                // Inspection stays read-only. Upgrade an already persisted
                // inline handoff only on this locked, confirmed recovery.
                if inline_handoff {
                    existing.persist_pending(&marker)?;
                    raw = fs::read(&marker)?;
                }
                ensure_no_pending_mutation(&lock)?;
                let record =
                    get_managed_install(shared, &existing.install_id)?.ok_or_else(|| {
                        InstallerError::ManualReviewRequired("无法复核中断的原生卸载记录。".into())
                    })?;
                match native_departure(shared, &record, native_driver)? {
                    Departure::Intact if !existing.files_deleted => {
                        // A crash can also happen before dispatch. A verified
                        // intact body permits retiring the request, never a
                        // second implicit invocation or deletion of user data.
                        if fs::read(&marker)? != raw {
                            return Err(InstallerError::ManualReviewRequired(
                                "卸载记录已变化。".into(),
                            ));
                        }
                        retry_transient_fs(|| fs::remove_file(&marker))?;
                        tx_engine::sync_parent(&marker)?;
                        if let Some((_, Err(error))) = returned {
                            return Err(error);
                        }
                        return Err(InstallerError::PreconditionFailed(
                            "已核实原程序仍完整，已撤销未完成的卸载请求。可重新预览后再试。".into(),
                        ));
                    }
                    Departure::Intact => {
                        return Err(InstallerError::ManualReviewRequired(
                            "系统中重新出现了该程序，请核对安装记录后再处理 PATH。".into(),
                        ))
                    }
                    Departure::Absent => {}
                }
                if let Some((_, result)) = returned {
                    let outcome = result?;
                    if outcome != NativeExecOutcome::Succeeded {
                        return Err(InstallerError::PreconditionFailed(format!(
                            "系统卸载状态为 {outcome:?}，请重新预览后核对离场结果。"
                        )));
                    }
                }
                if existing.native_handoff.is_some() {
                    let paths = |tier| {
                        existing
                            .original_plan
                            .plan
                            .items
                            .iter()
                            .filter(|item| item.tier == tier)
                            .map(|item| item.path.clone())
                            .collect::<Vec<_>>()
                    };
                    let live = current_uninstall_plan(
                        shared,
                        &record,
                        selection,
                        &paths(UninstallTier::L3CachesAndTemps),
                        &paths(UninstallTier::L4UserDataAndChats),
                        Some(&existing.original_plan),
                    )?;
                    compare_uninstall_preview(plan, &live, selection)?;
                }
            }
            if !existing.files_deleted {
                ensure_no_pending_mutation(&lock)?;
                if let Some(guard) = pre_delete_guard {
                    guard()?;
                }
                verify_app_body(&existing.original_plan.plan)?;
                verify_cli_binary(&existing.original_plan.plan)?;
            } else if !existing.path_cleaned {
                crate::cli_manager::require_no_pending_cli_install(lock.install_state_dir())?;
            }
            if existing.native_handoff.take().is_some() {
                // Only the wizard needs to re-enumerate the preview. Keep
                // the post-wizard flat v1 journal exactly as originally stored.
                existing.original_plan.archive_inventory = false;
                write_atomic_json(&marker, &existing, &format!("uninst-{}", existing.tx_id))?;
            }
            return finalize_uninstall_tx(
                shared,
                &lock,
                &marker,
                existing,
                path_store,
                path_lock,
                audit_sink,
                || post_audit_hook(hook_lock.as_mut()),
                fault,
            );
        }

        if returned.is_some() || plan.resuming_interrupted_tx {
            return Err(InstallerError::PreconditionFailed(
                "待恢复的卸载记录已变化，请重新预览。".into(),
            ));
        }
        let record = get_managed_install(shared, &plan.install_id)?.ok_or_else(|| {
            InstallerError::PreconditionFailed(format!(
                "卸载目标 {} 不在受管安装记录中，已拒绝卸载外部未纳管应用。",
                plan.install_id
            ))
        })?;
        if normalize_path_key(&record.install_root) != normalize_path_key(lock.install_root()) {
            return Err(InstallerError::PreconditionFailed(
                "目标安装目录自生成卸载预览以来已变更，请重新生成预览清单。".into(),
            ));
        }

        ensure_no_pending_mutation(&lock)?;

        // P1-E: Recompute live plan strictly inside the lock (binding version + artifact_sha256 + updated_at)!
        let cache_paths: Vec<PathBuf> = plan
            .items
            .iter()
            .filter(|i| i.tier == UninstallTier::L3CachesAndTemps)
            .map(|i| i.path.clone())
            .collect();
        let user_data_paths: Vec<PathBuf> = plan
            .items
            .iter()
            .filter(|i| i.tier == UninstallTier::L4UserDataAndChats)
            .map(|i| i.path.clone())
            .collect();

        let fresh_plan =
            build_uninstall_plan(shared, &record, selection, &cache_paths, &user_data_paths)?;
        compare_uninstall_preview(plan, &fresh_plan, selection)?;

        assert_no_preserved_user_data_overlap(&fresh_plan.items, &fresh_plan.preserved_user_data)?;

        // Every L4 path is bound to the just-revalidated digest and already locked.
        if let Some(guard) = pre_delete_guard {
            guard()?;
            verify_app_body(&fresh_plan)?;
        }

        verify_cli_binary(&fresh_plan)?;

        // Pre-validate EVERY path slated for deletion for symlinks / reparse-point escapes BEFORE deleting anything!
        let items_to_delete = removal_paths(&fresh_plan);

        for path in &items_to_delete {
            verify_removal_target(path)?;
        }

        let native = if record.install_method == InstallerKind::NativeInstaller {
            let driver = native_driver
                .ok_or_else(|| InstallerError::PreconditionFailed("缺少系统卸载驱动程序".into()))?;
            let product_id = record
                .system_product_id
                .as_deref()
                .unwrap_or(&record.app_id);
            validate_id(product_id)?;
            if lock
                .install_state_dir()
                .join("native-intent.json")
                .try_exists()?
                || driver.query_installed_version(product_id)?.as_deref()
                    != Some(record.version.as_str())
            {
                return Err(InstallerError::PreconditionFailed(
                    "原生安装版本或待处理的安装事务与预览不符，请重新核对。".into(),
                ));
            }
            Some((
                driver,
                product_id.to_owned(),
                sha256_hex(&serde_json::to_vec(&record)?),
            ))
        } else {
            None
        };

        // Persist durable `uninstall-tx.json` BEFORE deleting the first file!
        let jrn = UninstallTxJournal {
            schema_version: 1,
            tx_id: tx_id.to_string(),
            install_id: record.install_id.clone(),
            app_id: record.app_id.clone(),
            version: record.version.clone(),
            install_root: record.install_root.clone(),
            artifact_sha256: record.artifact_sha256.clone(),
            plan_digest: fresh_plan.plan_digest.clone(),
            selection: selection.clone(),
            original_plan: RecordedPlan {
                plan: fresh_plan.clone(),
                archive_inventory: native.is_some(),
            },
            items_to_delete,
            preserved_user_data: fresh_plan.preserved_user_data,
            owned_path_entries: record.owned_path_entries,
            native_handoff: native.as_ref().map(|(_, _, hash)| hash.clone()),
            removed_paths: Vec::new(),
            removed_path_entries: Vec::new(),
            files_deleted: false,
            path_cleaned: false,
            audit_committed: false,
            post_hook_completed: false,
        };
        if let Some((driver, product, _)) = native {
            jrn.persist_pending(&marker)?;
            let digest = sha256_hex(&fs::read(&marker)?);
            // The vendor may show a wizard or UAC. Persist the decision
            // before releasing every local resource and never dispatch on replay.
            drop(hook_lock);
            drop(resources);
            drop(lock);
            returned = Some((digest, driver.run_uninstaller(&product)));
            continue;
        }

        write_atomic_json(&marker, &jrn, &format!("uninst-{tx_id}"))?;
        return finalize_uninstall_tx(
            shared,
            &lock,
            &marker,
            jrn,
            path_store,
            path_lock,
            audit_sink,
            || post_audit_hook(hook_lock.as_mut()),
            fault,
        );
    }
}

fn compare_uninstall_preview(
    plan: &UninstallPlan,
    live: &UninstallPlan,
    selection: &UninstallSelection,
) -> Result<()> {
    if !selection.same_tiers(&plan.effective_selection)
        || plan.plan_digest != compute_plan_digest(plan)?
        || live.plan_digest != plan.plan_digest
        // The durable v1 digest omits sizes. A new native handoff additionally
        // checks them against the last explicit preview, including after restart.
        || (live.install_method == InstallerKind::NativeInstaller
            && live.items.iter().zip(&plan.items).any(|(now, old)| {
                now.will_remove && now.tier != UninstallTier::L1AppBody && now.bytes != old.bytes
            }))
    {
        return Err(InstallerError::PreconditionFailed(
            "目标安装内容、版本或所选卸载层级自生成预览以来已发生变化，请重新生成预览清单后再确认卸载。".into(),
        ));
    }
    Ok(())
}

enum Departure {
    Absent,
    Intact,
}

fn native_departure(
    shared: &SharedStateRoot,
    record: &ManagedInstallRecord,
    driver: Option<&dyn NativeInstallerDriver>,
) -> Result<Departure> {
    let id = record
        .system_product_id
        .as_deref()
        .unwrap_or(&record.app_id);
    validate_id(id)?;
    let driver = driver.ok_or_else(|| {
        InstallerError::PreconditionFailed("无法重新核验系统卸载结果，已保留后续清理项目。".into())
    })?;
    let (_, state) = shared.install_dir_for(&record.install_root)?;
    // Product-wide records use a synthetic lock anchor. A physical root must
    // additionally have disappeared; never delete it on the vendor's behalf.
    let anchor = crate::native_installer::product_lock_anchor(shared, id);
    let physical = normalize_path_key(&record.install_root) != normalize_path_key(&anchor);
    let physical_exists = physical
        && !matches!(fs::symlink_metadata(&record.install_root), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    if state.join("native-intent.json").try_exists()? {
        return Err(InstallerError::PreconditionFailed(
            "原生安装事务尚未结算。".into(),
        ));
    }
    let current = driver.query_installed_version(id)?;
    if current.as_deref() == Some(record.version.as_str())
        && driver.target_root_id().is_some()
        && (!physical || record.install_root.is_dir())
    {
        return Ok(Departure::Intact);
    }
    if physical_exists || current.is_some() {
        return Err(InstallerError::PreconditionFailed(
            "系统卸载可能已取消或仍在进行，已保留备份、用户数据和 PATH。".into(),
        ));
    }
    Ok(Departure::Absent)
}
