//! Native system installer intent journal and post-crash actual-version reconciliation.
//!
//! Before invoking an external OS installer (`.exe` / `.msi` / `.dmg`), persists a durable
//! `native-intent.json` recording `product_id`, `expected_version`, and `installer_sha256`.
//! If CCA crashes or loses the installer's exit status, the next run queries the OS for the
//! actually installed version FIRST — never blindly relaunching an installer that already
//! succeeded (Suite E-#4).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tx_engine::{
    file_sha256_hex, retry_transient_fs, validate_id, write_atomic_json, AuditRecord, AuditSink,
    SharedStateRoot, TargetLockGuard,
};

use crate::manifest::{CatalogAppKind, InstallerKind, ManifestProvenance};
use crate::records::{
    get_managed_install, upsert_managed_install, verify_managed_install_binding,
    ManagedInstallRecord,
};
use crate::{compare_dotted_versions, InstallerError, Result};

fn same_version(a: &str, b: &str) -> bool {
    a == b || compare_dotted_versions(a, b) == Some(Ordering::Equal)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeExecOutcome {
    Succeeded,
    Failed(i32),
    /// Simulates process crash or broken handle where exit status was lost after launching.
    LostExitStatus,
}

/// Injectable driver for system installers / uninstallers (testable without real OS installers).
pub trait NativeInstallerDriver {
    /// A user can cancel an interactive handoff without an exit status.
    fn interactive_handoff(&self) -> bool {
        false
    }
    /// Only the Mac driver can identify the physical bundle before an upgrade.
    /// First installs and product-wide installers have no prior bundle.
    fn target_root_id(&self) -> Option<&str> {
        None
    }
    /// The coordinator supplies the exact preflight version only for a
    /// user-reviewed replacement. Normal callers remain upgrade-only.
    fn reviewed_previous_version(&self) -> Option<&str> {
        None
    }
    fn query_installed_version(&self, product_id: &str) -> Result<Option<String>>;
    fn run_installer(
        &self,
        installer_path: &Path,
        product_id: &str,
        expected_version: &str,
    ) -> Result<NativeExecOutcome>;
    fn run_uninstaller(&self, product_id: &str) -> Result<NativeExecOutcome>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum NativeIntentState {
    Pending,
    Completed,
    NeedsManualReview,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeInstallerIntent {
    pub schema_version: u32,
    pub tx_id: String,
    pub install_id: String,
    pub app_id: String,
    pub product_id: String,
    pub expected_version: String,
    /// The version before the user opened the installer. Older journals have
    /// no such evidence, so they keep their conservative recovery behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_root_id: Option<String>,
    pub installer_sha256: String,
    pub provenance: ManifestProvenance,
    pub state: NativeIntentState,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeInstallResolution {
    InstalledFresh {
        version: String,
        invoked_installer: bool,
    },
    ReconciledAlreadyInstalled {
        version: String,
        invoked_installer: bool,
    },
}

fn intent_file_path(lock: &TargetLockGuard) -> PathBuf {
    lock.install_state_dir().join("native-intent.json")
}

pub(crate) fn product_lock_anchor(shared: &SharedStateRoot, product_id: &str) -> PathBuf {
    shared.base_dir().join("native-products").join(product_id)
}

/// Scan-only projection. A pending handoff never creates a product lock or
/// completes a registration until the user confirms the selected copy.
pub fn pending_desktop_handoff(shared: &SharedStateRoot, client: &str) -> Result<bool> {
    validate_id(client)?;
    let (_, state) = shared.install_dir_for(&product_lock_anchor(shared, client))?;
    let path = tx_engine::checked_path(&state.join("native-intent.json"))?;
    Ok(path.try_exists()?)
}

/// A desktop handoff tracks a product, not a particular copy of its bundle.
/// Forget only that record after the last copy has moved to the Trash.
pub fn forget_removed_desktop(
    shared: &SharedStateRoot,
    client: &str,
    flavor_id: &str,
    absent: impl FnOnce() -> Result<bool>,
) -> Result<()> {
    validate_id(client)?;
    let id = format!("{client}-native");
    if get_managed_install(shared, &id)?.is_none() {
        return Ok(());
    }
    let anchor = product_lock_anchor(shared, client);
    let lock = shared.try_acquire_lock(
        &anchor,
        flavor_id,
        &tx_engine::next_tx_id("forget"),
        "native-unregister",
    )?;
    if intent_file_path(&lock).try_exists()?
        || lock
            .install_state_dir()
            .join("uninstall-tx.json")
            .try_exists()?
        || !absent()?
    {
        return Ok(());
    }
    verify_managed_install_binding(
        shared,
        &id,
        client,
        CatalogAppKind::Desktop,
        InstallerKind::NativeInstaller,
        &anchor,
        None,
        Some(client),
    )?;
    crate::records::remove_managed_install(shared, &id)?;
    Ok(())
}

/// Finish an asynchronous desktop handoff only after fresh, unambiguous
/// discovery under the product lock. This entry point cannot run an installer.
/// Absence, cancellation and a still-running wizard leave the intent pending.
pub fn reconcile_desktop_handoff(
    shared: &SharedStateRoot,
    client: &str,
    flavor_id: &str,
    audit: &dyn AuditSink,
    observe: impl FnOnce() -> Result<Option<String>>,
) -> Result<Option<String>> {
    reconcile_desktop_handoff_for_root(shared, client, flavor_id, audit, None, observe)
}

pub fn reconcile_desktop_handoff_for_root(
    shared: &SharedStateRoot,
    client: &str,
    flavor_id: &str,
    audit: &dyn AuditSink,
    target_root_id: Option<&str>,
    observe: impl FnOnce() -> Result<Option<String>>,
) -> Result<Option<String>> {
    validate_id(client)?;
    let anchor = product_lock_anchor(shared, client);
    let (_, state) = shared.install_dir_for(&anchor)?;
    let path = state.join("native-intent.json");
    if !path.try_exists()? {
        return Ok(None);
    }
    let lock = shared.try_acquire_lock(
        &anchor,
        flavor_id,
        &tx_engine::next_tx_id("recheck"),
        "native-recheck",
    )?;
    let path = intent_file_path(&lock);
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut intent = read_intent(&path, &format!("{client}-native"), client, client)?;
    if intent
        .target_root_id
        .as_deref()
        .is_some_and(|expected| Some(expected) != target_root_id)
    {
        return Ok(None);
    }
    if !matches!(&intent.provenance, ManifestProvenance::TrustedPinnedDigest { manifest_sha256, .. }
        if tx_engine::is_sha256_hex(manifest_sha256))
    {
        return Err(InstallerError::ManualReviewRequired(
            "原生安装缺少受信任的目录记录。".into(),
        ));
    }
    let Some(version) = observe()? else {
        return Ok(None);
    };
    if !same_version(&version, &intent.expected_version) {
        return Ok(None);
    }
    verify_managed_install_binding(
        shared,
        &intent.install_id,
        client,
        CatalogAppKind::Desktop,
        InstallerKind::NativeInstaller,
        &anchor,
        None,
        Some(client),
    )?;
    persist_native_completion(shared, &lock, &intent, audit, true)?;
    intent.state = NativeIntentState::Completed;
    intent.updated_at = Utc::now().to_rfc3339();
    write_atomic_json(&path, &intent, &format!("intent-{}", intent.tx_id))?;
    retry_transient_fs(|| fs::remove_file(&path))?;
    Ok(Some(version))
}

/// Evidence captured by the native replacement coordinator before launching.
/// No filesystem path from the UI is part of the reconciliation API.
#[derive(Clone, Copy)]
pub struct ReviewedDesktopHandoff<'a> {
    pub client: &'a str,
    pub tx_id: &'a str,
    pub installer_sha256: &'a str,
    pub expected_version: &'a str,
    pub previous_version: Option<&'a str>,
    pub target_root_id: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopHandoffAction {
    Confirm,
    Abandon,
    /// Explicit user dismissal of a superseded, precisely bound request.
    /// This never uninstalls or takes ownership of a different build.
    DismissReviewed,
}

fn changed_handoff() -> InstallerError {
    InstallerError::ManualReviewRequired(
        "原生安装请求或实际安装结果已变化，请先核对原安装记录。".into(),
    )
}

fn same_previous(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same_version(a, b),
        _ => false,
    }
}

fn remove_intent(path: &Path) -> Result<()> {
    retry_transient_fs(|| fs::remove_file(path))?;
    tx_engine::sync_parent(path)?;
    Ok(())
}

/// Settle only the exact reviewed handoff. A completed install remains a
/// managed product even when the user declines automatic feature recovery.
/// An unchanged/cancelled wizard never creates or deregisters a product.
pub fn settle_reviewed_desktop_handoff(
    shared: &SharedStateRoot,
    flavor_id: &str,
    audit: &dyn AuditSink,
    expected: &ReviewedDesktopHandoff<'_>,
    action: DesktopHandoffAction,
    observe: impl FnOnce() -> Result<Option<String>>,
) -> Result<bool> {
    let client = expected.client;
    if !matches!(client, "codex" | "claude" | "antigravity")
        || !tx_engine::is_sha256_hex(expected.installer_sha256)
        || expected
            .target_root_id
            .is_some_and(|id| !tx_engine::is_sha256_hex(id))
        || compare_dotted_versions(expected.expected_version, expected.expected_version).is_none()
        || expected
            .previous_version
            .is_some_and(|v| compare_dotted_versions(v, v).is_none())
    {
        return Err(changed_handoff());
    }
    validate_id(expected.tx_id)?;
    let anchor = product_lock_anchor(shared, client);
    let lock = shared.try_acquire_lock(
        &anchor,
        flavor_id,
        &tx_engine::next_tx_id("native-review"),
        "native-review",
    )?;
    let path = tx_engine::checked_path(&intent_file_path(&lock))?;
    if !path.try_exists()? {
        return Ok(false);
    }
    if lock
        .install_state_dir()
        .join("uninstall-tx.json")
        .try_exists()?
    {
        return Err(changed_handoff());
    }
    let install_id = format!("{client}-native");
    let read = || read_intent(&path, &install_id, client, client);
    let mut intent = read()?;
    let trusted = match &intent.provenance {
        ManifestProvenance::TrustedPinnedDigest {
            manifest_sha256, ..
        } => tx_engine::is_sha256_hex(manifest_sha256),
        // Windows additionally verifies the product publisher and version
        // before the coordinator issues a launch receipt.
        ManifestProvenance::UnverifiedRemote {
            manifest_sha256, ..
        } => cfg!(windows) && tx_engine::is_sha256_hex(manifest_sha256),
        ManifestProvenance::UserSuppliedLocal { .. } => false,
    };
    if !trusted
        || intent.tx_id != expected.tx_id
        || !intent
            .installer_sha256
            .eq_ignore_ascii_case(expected.installer_sha256)
        || !same_version(&intent.expected_version, expected.expected_version)
        || !same_previous(
            intent.previous_version.as_deref(),
            expected.previous_version,
        )
        || intent.target_root_id.as_deref() != expected.target_root_id
    {
        return Err(changed_handoff());
    }
    let observed = observe()?;
    if read()? != intent {
        return Err(changed_handoff());
    }
    let unchanged = same_previous(observed.as_deref(), intent.previous_version.as_deref());
    let expected_installed = observed
        .as_deref()
        .is_some_and(|v| same_version(v, &intent.expected_version));
    let cancelled = match action {
        DesktopHandoffAction::Confirm => false,
        DesktopHandoffAction::Abandon => intent.state == NativeIntentState::Pending && unchanged,
        DesktopHandoffAction::DismissReviewed => {
            intent.state != NativeIntentState::Completed
                && (unchanged
                    || !expected_installed
                    || intent.state == NativeIntentState::NeedsManualReview)
        }
    };
    if cancelled {
        audit
            .append_idempotent(AuditRecord {
                timestamp: Utc::now().to_rfc3339(),
                app: client.into(),
                action: "native-app-handoff-cancelled".into(),
                tx_id: Some(intent.tx_id.clone()),
                root_id: Some(lock.root_id().into()),
                target_path: format!("system-product://{client}"),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: Vec::new(),
                note: "用户已放弃安装交接，未改变原生产品登记。".into(),
            })
            .map_err(InstallerError::PreconditionFailed)?;
        if read()? != intent {
            return Err(changed_handoff());
        }
        remove_intent(&path)?;
        return Ok(true);
    }
    if !expected_installed {
        return Err(changed_handoff());
    }
    verify_managed_install_binding(
        shared,
        &install_id,
        client,
        CatalogAppKind::Desktop,
        InstallerKind::NativeInstaller,
        &anchor,
        None,
        Some(client),
    )?;
    persist_native_completion(shared, &lock, &intent, audit, true)?;
    if read()? != intent {
        return Err(changed_handoff());
    }
    intent.state = NativeIntentState::Completed;
    intent.updated_at = Utc::now().to_rfc3339();
    write_atomic_json(&path, &intent, &format!("intent-{}", intent.tx_id))?;
    remove_intent(&path)?;
    Ok(true)
}

fn prior_satisfies(
    intent: &NativeInstallerIntent,
    driver: &dyn NativeInstallerDriver,
    tx_id: &str,
    sha: &str,
) -> Result<bool> {
    let same_package = intent.installer_sha256.eq_ignore_ascii_case(sha);
    // A new, explicitly approved reinstall is a separate action even when
    // the installer bytes happen to be identical to the old package.
    if driver.reviewed_previous_version().is_some() && intent.tx_id != tx_id {
        return Ok(false);
    }
    if !same_package {
        return Err(InstallerError::PreconditionFailed(
            "已核实上次安装。当前同版本安装包的摘要不同，请重新确认重装。".into(),
        ));
    }
    Ok(true)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LaunchOwner {
    pid: u32,
    started: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LaunchRecord {
    #[serde(flatten)]
    intent: NativeInstallerIntent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch_owner: Option<LaunchOwner>,
}

fn read_intent(
    path: &Path,
    install_id: &str,
    app_id: &str,
    product_id: &str,
) -> Result<NativeInstallerIntent> {
    let meta = fs::symlink_metadata(path)?;
    tx_engine::checked_path(path)?;
    if !meta.is_file() || meta.len() > 128 * 1024 {
        return Err(InstallerError::ManualReviewRequired(
            "原生安装记录的文件类型或路径异常。".into(),
        ));
    }
    let record: LaunchRecord = serde_json::from_slice(&fs::read(path)?)?;
    if record.launch_owner.is_some_and(|owner| {
        owner.pid == 0
            || owner.started == 0
            || crate::process_identity::may_be_running(owner.pid, owner.started)
    }) {
        return Err(InstallerError::PreconditionFailed(
            "安装程序仍在等待用户操作，请先完成向导。".into(),
        ));
    }
    let prev = record.intent;
    validate_id(&prev.tx_id)?;
    if prev.schema_version != 1
        || prev.product_id != product_id
        || prev.app_id != app_id
        || prev.install_id != install_id
        || !tx_engine::is_sha256_hex(&prev.installer_sha256)
        || prev
            .target_root_id
            .as_deref()
            .is_some_and(|id| !tx_engine::is_sha256_hex(id))
        || compare_dotted_versions(&prev.expected_version, &prev.expected_version).is_none()
    {
        return Err(InstallerError::ManualReviewRequired(
            "原生安装记录与当前产品不匹配。".into(),
        ));
    }
    Ok(prev)
}

fn persist_native_completion(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    intent: &NativeInstallerIntent,
    audit_sink: &dyn AuditSink,
    reconciled: bool,
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    upsert_managed_install(
        shared,
        ManagedInstallRecord {
            install_id: intent.install_id.clone(),
            app_id: intent.app_id.clone(),
            kind: CatalogAppKind::Desktop,
            scope: "user".into(),
            install_method: InstallerKind::NativeInstaller,
            version: intent.expected_version.clone(),
            artifact_sha256: intent.installer_sha256.clone(),
            install_root: product_lock_anchor(shared, &intent.product_id),
            binary_path: None,
            system_product_id: Some(intent.product_id.clone()),
            owned_shortcuts: Vec::new(),
            owned_path_entries: Vec::new(),
            provenance: intent.provenance.clone(),
            installed_at: now.clone(),
            updated_at: now.clone(),
        },
    )?;

    audit_sink
        .append_idempotent(AuditRecord {
            timestamp: now,
            app: intent.app_id.clone(),
            action: "native-app-install".into(),
            tx_id: Some(intent.tx_id.clone()),
            root_id: Some(lock.root_id().to_string()),
            target_path: format!("system-product://{}", intent.product_id),
            before_sha256: None,
            after_sha256: Some(intent.installer_sha256.clone()),
            backup_path: None,
            files: vec![],
            note: if reconciled {
                format!(
                    "重新核对实际安装版本已为 {}，未重复启动安装程序",
                    intent.expected_version
                )
            } else {
                format!("系统安装程序已完成版本 {} 安装", intent.expected_version)
            },
        })
        .map_err(InstallerError::PreconditionFailed)?;
    Ok(())
}

/// Execute or recover a system native installer under an exclusive product lock.
/// If a prior attempt left `native-intent.json` in `Pending`, queries `driver.query_installed_version`
/// FIRST and reconciles without re-running the installer when the expected version is already present!
#[allow(clippy::too_many_arguments)]
pub fn run_or_reconcile_native_installer(
    shared: &SharedStateRoot,
    install_id: &str,
    app_id: &str,
    product_id: &str,
    expected_version: &str,
    installer_path: &Path,
    expected_installer_sha256: &str,
    provenance: ManifestProvenance,
    driver: &dyn NativeInstallerDriver,
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
) -> Result<NativeInstallResolution> {
    validate_id(install_id)?;
    validate_id(product_id)?;
    validate_id(tx_id)?;

    let anchor = product_lock_anchor(shared, product_id);
    let lock = shared.try_acquire_lock(&anchor, flavor_id, tx_id, "native-install")?;
    if crate::uninstall::has_unfinished_uninstall_tx(lock.install_state_dir(), &|| Ok(()))? {
        return Err(InstallerError::PreconditionFailed(
            "存在未结算的原生卸载，请先确认卸载结果。".into(),
        ));
    }
    let intent_path = intent_file_path(&lock);

    // 1. Check any prior unfinished intent FIRST — even if the temporary installer file was
    //    already deleted after a crash, query the OS version before touching `installer_path`!
    if intent_path.try_exists()? {
        let mut prev = read_intent(&intent_path, install_id, app_id, product_id)?;
        if prev
            .target_root_id
            .as_deref()
            .is_some_and(|id| Some(id) != driver.target_root_id())
        {
            return Err(InstallerError::ManualReviewRequired(
                "上次安装针对另一份应用包，请先切换回该副本并核对安装结果。".into(),
            ));
        }
        if matches!(
            prev.state,
            NativeIntentState::Pending | NativeIntentState::NeedsManualReview
        ) {
            let observed = driver.query_installed_version(&prev.product_id)?;
            if observed
                .as_deref()
                .is_some_and(|v| same_version(v, &prev.expected_version))
            {
                verify_managed_install_binding(
                    shared,
                    install_id,
                    app_id,
                    CatalogAppKind::Desktop,
                    InstallerKind::NativeInstaller,
                    &anchor,
                    None,
                    Some(product_id),
                )?;
                persist_native_completion(shared, &lock, &prev, audit_sink, true)?;
                prev.state = NativeIntentState::Completed;
                prev.updated_at = Utc::now().to_rfc3339();
                write_atomic_json(&intent_path, &prev, &format!("intent-{}", prev.tx_id))?;
                remove_intent(&intent_path)?;
                if same_version(&prev.expected_version, expected_version)
                    && prior_satisfies(&prev, driver, tx_id, expected_installer_sha256)?
                {
                    return Ok(NativeInstallResolution::ReconciledAlreadyInstalled {
                        version: observed.expect("version was checked"),
                        invoked_installer: false,
                    });
                }
                // The previous version finished late. The caller requested another
                // release, so verify its artifact and proceed with that request below.
            } else if let Some(other_ver) = observed {
                let cancelled = driver.interactive_handoff()
                    && prev
                        .previous_version
                        .as_deref()
                        .is_some_and(|old| same_version(&other_ver, old));
                if !same_version(&other_ver, expected_version) && !cancelled {
                    prev.state = NativeIntentState::NeedsManualReview;
                    prev.updated_at = Utc::now().to_rfc3339();
                    write_atomic_json(&intent_path, &prev, &format!("intent-{}", prev.tx_id))?;
                    return Err(InstallerError::ManualReviewRequired(format!(
                        "上次安装中断后检测到系统实际版本为 {other_ver}（预期 {}），已暂停重复安装，请人工核对。",
                        prev.expected_version
                    )));
                }
            }
            // Observed None -> prior installer did not install; safe to clean stale pending intent and retry.
            let _ = retry_transient_fs(|| fs::remove_file(&intent_path));
        } else if prev.state == NativeIntentState::Completed {
            // P2-B: Crash occurred right after marking `Completed` and BEFORE deleting `native-intent.json`.
            // Query OS version & ensure record/audit completion FIRST — ONLY delete `native-intent.json`
            // AFTER reconciliation succeeds, so a transient OS query failure never loses the Completed marker!
            if same_version(&prev.expected_version, expected_version) {
                let observed = driver.query_installed_version(&prev.product_id)?;
                if observed
                    .as_deref()
                    .is_some_and(|v| same_version(v, expected_version))
                {
                    match get_managed_install(shared, &prev.install_id)? {
                        None => persist_native_completion(shared, &lock, &prev, audit_sink, true)?,
                        Some(_) => verify_managed_install_binding(
                            shared,
                            &prev.install_id,
                            &prev.app_id,
                            CatalogAppKind::Desktop,
                            InstallerKind::NativeInstaller,
                            &product_lock_anchor(shared, &prev.product_id),
                            None,
                            Some(prev.product_id.as_str()),
                        )?,
                    }
                    remove_intent(&intent_path)?;
                    if prior_satisfies(&prev, driver, tx_id, expected_installer_sha256)? {
                        return Ok(NativeInstallResolution::ReconciledAlreadyInstalled {
                            version: observed.expect("version was checked"),
                            invoked_installer: false,
                        });
                    }
                }
            }
            let _ = retry_transient_fs(|| fs::remove_file(&intent_path));
        }
    }

    // Reject reusing an existing `install_id` already bound to a different product or app.
    verify_managed_install_binding(
        shared,
        install_id,
        app_id,
        CatalogAppKind::Desktop,
        InstallerKind::NativeInstaller,
        &anchor,
        None,
        Some(product_id),
    )?;

    // 2. Verify installer digest only when we actually need to invoke the external installer.
    let actual_sha = file_sha256_hex(installer_path)?;
    if !actual_sha.eq_ignore_ascii_case(expected_installer_sha256) {
        return Err(InstallerError::IntegrityMismatch(format!(
            "系统安装包 SHA-256 不一致：期望 {expected_installer_sha256}，实际 {actual_sha}"
        )));
    }

    // A cancelled wizard can return zero. Keep it retryable when the installed
    // version is demonstrably unchanged, including a cancelled first install.
    let before = driver.query_installed_version(product_id)?;
    let reviewed = driver.reviewed_previous_version();
    if reviewed.is_some_and(|v| before.as_deref() != Some(v)) {
        return Err(InstallerError::PreconditionFailed(
            "系统安装版本已变化，请重新确认。".into(),
        ));
    }
    // A same-version drag cannot be distinguished from a cancelled drag.
    // Avoid recording ownership of an existing installation in that case.
    if driver.interactive_handoff()
        && reviewed.is_none()
        && before
            .as_deref()
            .is_some_and(|v| same_version(v, expected_version))
    {
        return Err(InstallerError::PreconditionFailed(
            "已安装目标版本，无需再次打开安装包。".into(),
        ));
    }
    // Another update can finish between the workbench preflight and this product lock.
    if reviewed.is_none()
        && before.as_deref().is_some_and(|v| {
            !matches!(
                compare_dotted_versions(v, expected_version),
                Some(Ordering::Less | Ordering::Equal)
            )
        })
    {
        return Err(InstallerError::PreconditionFailed(
            "安装包版本较低或无法比较，已保留当前版本。".into(),
        ));
    }
    // 3. Persist durable `Pending` intent BEFORE invoking external installer.
    let now = Utc::now().to_rfc3339();
    let mut intent = NativeInstallerIntent {
        schema_version: 1,
        tx_id: tx_id.to_string(),
        install_id: install_id.to_string(),
        app_id: app_id.to_string(),
        product_id: product_id.to_string(),
        expected_version: expected_version.to_string(),
        target_root_id: driver.target_root_id().map(str::to_owned),
        previous_version: if driver.interactive_handoff() || reviewed.is_some() {
            before.clone()
        } else {
            None
        },
        installer_sha256: actual_sha,
        provenance,
        state: NativeIntentState::Pending,
        created_at: now.clone(),
        updated_at: now,
    };
    // The durable pending record reserves the product while the native UI
    // owns the interaction. Never hold a target file lock across UAC.
    let pid = std::process::id();
    let started = crate::process_identity::creation_time(pid)
        .filter(|started| *started != 0)
        .ok_or_else(changed_handoff)?;
    let launch = LaunchRecord {
        intent: intent.clone(),
        launch_owner: Some(LaunchOwner { pid, started }),
    };
    let identity = tx_engine::sha256_hex(&serde_json::to_vec_pretty(&launch)?);
    write_atomic_json(&intent_path, &launch, &format!("intent-{tx_id}"))?;
    drop(lock);

    let outcome = driver.run_installer(installer_path, product_id, expected_version);
    let lock =
        shared.acquire_lock_waiting_for(&anchor, flavor_id, tx_id, "native-finish", |_| true)?;
    let current = tx_engine::checked_path(&intent_file_path(&lock))?;
    if current != intent_path || !current.is_file() || file_sha256_hex(&current)? != identity {
        return Err(changed_handoff());
    }
    write_atomic_json(&intent_path, &intent, &format!("intent-{tx_id}"))?;
    if crate::uninstall::has_unfinished_uninstall_tx(lock.install_state_dir(), &|| Ok(()))? {
        return Err(changed_handoff());
    }
    match outcome? {
        NativeExecOutcome::Succeeded => {
            let observed = driver.query_installed_version(product_id)?;
            if !observed
                .as_deref()
                .is_some_and(|v| same_version(v, expected_version))
            {
                if observed == before {
                    retry_transient_fs(|| fs::remove_file(&intent_path))?;
                    return Err(InstallerError::PreconditionFailed(format!(
                        "安装程序已退出，但未检测到目标版本 {expected_version}。请稍后重新扫描后再决定是否重试。"
                    )));
                }
                intent.state = NativeIntentState::NeedsManualReview;
                intent.updated_at = Utc::now().to_rfc3339();
                write_atomic_json(&intent_path, &intent, &format!("intent-{tx_id}"))?;
                return Err(InstallerError::ManualReviewRequired(format!(
                    "系统安装程序返回成功，但查询系统实际版本为 {:?}（预期 {expected_version}）。",
                    observed
                )));
            }
            persist_native_completion(shared, &lock, &intent, audit_sink, false)?;
            let _ = retry_transient_fs(|| fs::remove_file(&intent_path));
            Ok(NativeInstallResolution::InstalledFresh {
                version: observed.expect("version was checked"),
                invoked_installer: true,
            })
        }
        NativeExecOutcome::Failed(code) => {
            let _ = retry_transient_fs(|| fs::remove_file(&intent_path));
            Err(InstallerError::PreconditionFailed(format!(
                "系统安装程序执行失败（退出码 {code}）"
            )))
        }
        NativeExecOutcome::LostExitStatus => {
            // Keep durable `Pending` intent on disk so next run queries actual version first!
            Err(InstallerError::ManualReviewRequired(
                "系统安装程序退出状态丢失；已保留意图记录，重启后将先核对实际安装版本再决定后续动作。".into(),
            ))
        }
    }
}
