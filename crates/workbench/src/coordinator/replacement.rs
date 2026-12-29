//! Two-step, client-bound reinstall and rollback. The renderer never supplies
//! the executable path, grants force flags, or controls a cleanup selection.
use super::downgrade::DowngradeSnapshotPreview;
use super::*;
use crate::deep_clean::{DeepCleanCategory, DeepCleanMode, DeepCleanSelection};
use crate::download::{NativeInstallStatus, VerifiedInstallerFile};
use crate::installer_trust::{catalog_actions, desktop_client, lock_installer};
use crate::store_upgrade::{self, StoreReview, StoreUpgradeDriver, WindowsStoreUpgradeDriver};
use installer::{
    compare_dotted_versions,
    native_installer::{
        settle_reviewed_desktop_handoff, DesktopHandoffAction, ReviewedDesktopHandoff,
    },
};
use std::{
    cmp::Ordering,
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub enum ReplacementTrack {
    Native,
    Store,
    Portable,
    Separate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplacementRequest {
    pub app_id: String,
    pub version: String,
    pub sha256: String,
    pub file_name: String,
    pub install_root: String,
    pub track: ReplacementTrack,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ReplacementPackages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from_package_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub to_package_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ReplacementPreview {
    pub app: TargetApp,
    pub from_version: String,
    pub to_version: String,
    #[serde(flatten)]
    pub packages: ReplacementPackages,
    pub track: ReplacementTrack,
    pub downgrade: bool,
    pub requires_l1: bool,
    pub snapshot: Option<DowngradeSnapshotPreview>,
    pub confirmation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ReplacementStatus {
    pub app: TargetApp,
    pub from_version: String,
    pub to_version: String,
    #[serde(flatten)]
    pub packages: ReplacementPackages,
    pub track: ReplacementTrack,
    pub downgrade: bool,
    pub snapshot_id: Option<String>,
    pub confirmation: String,
}

#[derive(Serialize, Deserialize)]
struct Health {
    status: ReplacementStatus,
    flavor: String,
    source: PathBuf,
    destination: PathBuf,
    package: Option<String>,
    expected_app: String,
    owner: Option<(u32, u64)>,
    native: Option<NativeReceipt>,
}

#[derive(Serialize, Deserialize)]
struct NativeReceipt {
    tx_id: String,
    digest: String,
    previous: Option<String>,
    target_root_id: Option<String>,
}

impl Health {
    fn ready(&self, confirmation: &str) -> Result<(), WorkbenchError> {
        if self.status.confirmation != confirmation {
            return Err(changed());
        }
        self.require_idle()
    }
    fn require_idle(&self) -> Result<(), WorkbenchError> {
        if self
            .owner
            .is_some_and(|(pid, t)| installer::process_identity::may_be_running(pid, t))
        {
            return Err(WorkbenchError::precondition(
                "安装操作仍在进行，请等待安装程序返回。",
            ));
        }
        Ok(())
    }
    fn accepts_root(&self, root: &Path) -> bool {
        self.destination == root
            || (self.status.track == ReplacementTrack::Native
                && self.status.app == TargetApp::Claude
                && cfg!(windows)
                && self.source.parent() == root.parent()
                && root
                    .file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(|n| n.starts_with("app-")))
    }
    fn settle_native(
        &self,
        c: &OperationCoordinator,
        action: DesktopHandoffAction,
    ) -> Result<(), WorkbenchError> {
        if self.status.track != ReplacementTrack::Native {
            return Ok(());
        }
        let native = self.native.as_ref().ok_or_else(changed)?;
        let client = self.status.app.as_str();
        let proof = ReviewedDesktopHandoff {
            tx_id: &native.tx_id,
            client,
            installer_sha256: &native.digest,
            expected_version: &self.expected_app,
            previous_version: native.previous.as_deref(),
            target_root_id: native.target_root_id.as_deref(),
        };
        let observe = || -> Result<Option<String>, WorkbenchError> {
            let track = crate::claude_protocol::read_client_track(&c.shared_state, client);
            let (version, root) = c.discover_native_target(client, track.as_deref())?;
            if let Some(p) = root {
                if !self.accepts_root(&tx_engine::checked_path(&p)?) {
                    return if action == DesktopHandoffAction::DismissReviewed {
                        Ok(None)
                    } else {
                        Err(changed())
                    };
                }
            } else if version.is_some() || self.source.try_exists()? {
                return if action == DesktopHandoffAction::DismissReviewed {
                    Ok(None)
                } else {
                    Err(changed())
                };
            }
            Ok(version)
        };
        settle_reviewed_desktop_handoff(
            &c.shared_state,
            &c.flavor_id,
            &c.audit_store,
            &proof,
            action,
            || observe().map_err(|e| installer::InstallerError::Hook(Box::new(e))),
        )?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Approval {
    request: ReplacementRequest,
    preview: ReplacementPreview,
    source: PathBuf,
    destination: PathBuf,
    previous_digest: String,
    msix: Option<StoreReview>,
    l1: Option<String>,
    archive: PathBuf,
    deployment_snapshot: Option<String>,
}

struct Ticket {
    review: Approval,
    issued: Instant,
    _lease: fs::File,
}
#[derive(Default)]
pub(crate) struct Tickets(Mutex<BTreeMap<String, Ticket>>);
const TTL: Duration = Duration::from_secs(5 * 60);
fn changed() -> WorkbenchError {
    WorkbenchError::precondition("所选副本、安装包或配置已变化，请重新预览。")
}
impl Tickets {
    pub(crate) fn expire(&self) {
        if let Ok(mut entries) = self.0.lock() {
            entries.retain(|_, ticket| ticket.issued.elapsed() < TTL);
        }
    }
    fn insert(&self, ticket: Ticket) -> Result<(), WorkbenchError> {
        self.expire();
        let mut entries = self.0.lock().map_err(|_| changed())?;
        entries.retain(|_, t| t.review.preview.app != ticket.review.preview.app);
        entries.insert(ticket.review.preview.confirmation.clone(), ticket);
        Ok(())
    }
    fn take(&self, id: &str) -> Result<Option<Ticket>, WorkbenchError> {
        self.expire();
        Ok(self.0.lock().map_err(|_| changed())?.remove(id))
    }
}
fn core_image(
    manager: &OperationCoordinator,
    app: TargetApp,
    root: &Path,
) -> Result<(String, String), WorkbenchError> {
    let asar = manager
        .path_guard
        .installation_by_root(app.as_str(), root)
        .map(|t| t.primary_asar)
        .unwrap_or_else(|| {
            let inside = root.join("app/resources/app.asar");
            if inside.is_file() {
                inside
            } else {
                root.join("resources/app.asar")
            }
        });
    let file = tx_engine::checked_path(&asar)?;
    if !file.starts_with(tx_engine::checked_path(root)?) {
        return Err(changed());
    }
    let archive = asar_core::open_header(&file)?;
    let version = archive.extract_package_version().ok_or_else(changed)?;
    Ok((version, tx_engine::file_sha256_hex(&file)?))
}
fn official_only() -> DeepCleanSelection {
    DeepCleanSelection {
        mode: DeepCleanMode::UninstallAndClean,
        include_l1_app_body: true,
        include_l2_tool_state: false,
        include_l3_caches_and_vm: false,
        include_l3_session_and_traces: false,
        include_l3_registry_and_shortcuts: false,
        include_l3_credentials: false,
        include_l4_user_data: false,
        confirm_l4_data_loss: false,
        selected_l1_targets: Some(vec!["official".into()]),
    }
}

impl Approval {
    pub(crate) fn verify_deployment_snapshot(
        &self,
        manager: &OperationCoordinator,
    ) -> Result<(), WorkbenchError> {
        if self.preview.downgrade {
            let snapshot = self.deployment_snapshot.as_deref().ok_or_else(changed)?;
            manager.require_available_snapshot(self.preview.app, snapshot)?;
        }
        Ok(())
    }

    pub(crate) fn native_tx_id(&self) -> &str {
        &self.preview.confirmation
    }
    pub(crate) fn verify_native(
        &self,
        client: &str,
        root: Option<&Path>,
        version: Option<&str>,
        expected: &str,
        digest: &str,
    ) -> Result<(), WorkbenchError> {
        let origin = if self.l1.is_some() {
            version.is_none() && root.is_none()
        } else {
            version.is_some_and(|v| {
                compare_dotted_versions(v, &self.preview.from_version) == Some(Ordering::Equal)
            }) && root.is_some_and(|p| tx_engine::checked_path(p).is_ok_and(|p| p == self.source))
        };
        if self.preview.track != ReplacementTrack::Native
            || !origin
            || self.preview.app.as_str() != client
            || compare_dotted_versions(expected, &self.preview.to_version) != Some(Ordering::Equal)
            || !self.request.sha256.eq_ignore_ascii_case(digest)
        {
            return Err(changed());
        }
        Ok(())
    }
    pub(crate) fn verify_portable(
        &self,
        dest: &Path,
        version: &str,
        package: Option<&str>,
        digest: &str,
    ) -> Result<(), WorkbenchError> {
        if !matches!(
            self.preview.track,
            ReplacementTrack::Portable | ReplacementTrack::Separate
        ) || self.destination != dest
            || self.preview.to_version != version
            || self.preview.packages.to_package_version.as_deref() != package
            || !self.request.sha256.eq_ignore_ascii_case(digest)
        {
            return Err(changed());
        }
        Ok(())
    }
    pub(crate) fn verify_origin(
        &self,
        c: &OperationCoordinator,
        probe: &dyn ProcessProbe,
    ) -> Result<(), WorkbenchError> {
        let app = self.preview.app;
        c.require_active_root(app.as_str(), &self.source)?;
        if core_image(c, app, &self.source)?.1 != self.previous_digest {
            return Err(changed());
        }
        if matches!(
            self.preview.track,
            ReplacementTrack::Portable | ReplacementTrack::Separate
        ) && crate::scan::codex_portable_origin(c, &self.source)?
            != self.preview.packages.from_package_version
        {
            return Err(changed());
        }
        c.downgrade_clients_closed(app, probe)?;
        if let Some(err) =
            check_app_processes_for_target_with_probe(app.as_str(), Some(&self.source), None, probe)
                .into_blocking_error()
        {
            return Err(err);
        }
        Ok(())
    }
}

impl OperationCoordinator {
    fn health_path(&self, app: &str) -> Result<PathBuf, WorkbenchError> {
        ClientAdapter::for_install(app)?;
        let root = self.shared_state.base_dir().join("installation-health");
        Ok(tx_engine::checked_path(&root.join(format!("{app}.json")))?)
    }
    pub fn pending_install_health(&self, app: &str) -> Result<bool, WorkbenchError> {
        Ok(self.health_path(app)?.try_exists()?)
    }
    pub(super) fn require_inactive_replacement(
        &self,
        app: TargetApp,
    ) -> Result<(), WorkbenchError> {
        if let Some(health) = self.replacement_health(app)? {
            health.require_idle()?;
        }
        Ok(())
    }
    fn replacement_health(&self, app: TargetApp) -> Result<Option<Health>, WorkbenchError> {
        let health = self.shared_replacement_health(app)?;
        if health.as_ref().is_some_and(|h| h.flavor != self.flavor_id) {
            return Err(changed());
        }
        Ok(health)
    }
    // All builds share the physical audit ledger. Only check whether a
    // deployment still needs its capture seal, never expose another build's
    // status or allow this build to settle its handoff.
    pub(super) fn require_unleased_snapshot_receipts(&self) -> Result<(), WorkbenchError> {
        for app in [TargetApp::Codex, TargetApp::Claude, TargetApp::Antigravity] {
            if let Some(health) = self
                .shared_replacement_health(app)?
                .filter(|h| h.status.snapshot_id.is_some())
            {
                health.require_idle()?;
            }
        }
        Ok(())
    }
    fn shared_replacement_health(&self, app: TargetApp) -> Result<Option<Health>, WorkbenchError> {
        let p = self.health_path(app.as_str())?;
        if !p.try_exists()? {
            return Ok(None);
        }
        if !p.is_file() || p.metadata()?.len() > 65536 {
            return Err(changed());
        }
        let h: Health = serde_json::from_slice(&fs::read(p)?)?;
        if h.status.app != app {
            return Err(changed());
        }
        Ok(Some(h))
    }
    pub fn get_catalog_replacement(
        &self,
        app: TargetApp,
    ) -> Result<Option<ReplacementStatus>, WorkbenchError> {
        Ok(self.replacement_health(app)?.map(|h| h.status))
    }
    fn inspect_replacement(
        &self,
        req: &ReplacementRequest,
        probe: &dyn ProcessProbe,
        confirmation: String,
    ) -> Result<Ticket, WorkbenchError> {
        use ReplacementTrack::*;
        let evidence = self.catalog_evidence.reviewed_entry(&req.file_name)?;
        let entry = &evidence.entry;
        let name = desktop_client(&req.app_id).ok_or_else(changed)?;
        let app = ClientAdapter::for_install(name)?.kind;
        if self.pending_install_health(name)? {
            return Err(WorkbenchError::precondition("请先核对上次安装结果。"));
        }
        let actions = catalog_actions(entry, &evidence.provenance, Some(&req.file_name));
        if entry.id != req.app_id
            || entry.version != req.version
            || !entry.sha256.eq_ignore_ascii_case(&req.sha256)
            || !installer::is_stable_version(&req.version)
            || !tx_engine::is_sha256_hex(&req.sha256)
            || !match req.track {
                Native => actions.native,
                Store => actions.store,
                Portable | Separate => actions.portable,
            }
        {
            return Err(changed());
        }
        let portable = matches!(req.track, Portable | Separate);
        self.check_update_target(name, Some(&req.install_root), portable)?;
        let active = self.require_active_root(name, Path::new(&req.install_root))?;
        let source = active.path;
        if portable {
            if active.read_only {
                return Err(changed());
            }
            let records = self.list_managed_installations()?;
            let mut owners = records
                .iter()
                .filter(|r| tx_engine::checked_path(&r.install_root).is_ok_and(|p| p == source));
            if let Some(record) = owners.next() {
                if owners.next().is_some()
                    || record.app_id != name
                    || record.install_method != installer::InstallerKind::PortableZip
                {
                    return Err(changed());
                }
            } else {
                let (_, hash) = tx_engine::canonical_install_root_id(&source)?;
                let id = format!("codex-portable-{}", &hash[..12]);
                if name != "codex"
                    || records.iter().any(|r| r.install_id == id)
                    || self.legacy_codex_record(&source, &id)?.is_none()
                {
                    return Err(changed());
                }
            }
        }
        let (from, previous_digest) = core_image(self, app, &source)?;
        let archive = tx_engine::checked_path(
            &self
                .shared_state
                .base_dir()
                .join("downloads")
                .join(format!("{}.verified", req.sha256.to_ascii_lowercase())),
        )?;
        let lease = crate::download::package_cache::pin_archive(&archive)?;
        if lease.metadata()?.len() != entry.size_bytes
            || !tx_engine::file_sha256_hex(&archive)?.eq_ignore_ascii_case(&entry.sha256)
        {
            return Err(changed());
        }
        let mut to = if req.track == Native {
            evidence.application().ok_or_else(changed)?.to_owned()
        } else {
            entry.version.clone()
        };
        let mut msix = None;
        let mut from_package_version = None;
        let mut to_package_version = None;
        if req.track == Store {
            let current = WindowsStoreUpgradeDriver
                .query_installed_store_codex()?
                .ok_or_else(changed)?;
            if tx_engine::checked_path(&current.install_location)? != source
                || current.app_version.as_ref() != Some(&from)
            {
                return Err(changed());
            }
            let planned =
                store_upgrade::review_store_package(&archive, &req.version, &req.sha256, current)?;
            to = planned.app_version.clone();
            from_package_version = Some(planned.source_package_version().to_owned());
            to_package_version = Some(planned.package_version.clone());
            msix = Some(planned);
        } else if portable {
            store_upgrade::validate_codex_catalog_version(&req.version)?;
            from_package_version = crate::scan::codex_portable_origin(self, &source)?;
            to_package_version = store_upgrade::codex_msix_package_version(&archive);
            if req.file_name.to_ascii_lowercase().ends_with(".msix") {
                let (package, release) = store_upgrade::inspect_codex_payload(&archive)?;
                if !package.name.eq_ignore_ascii_case("OpenAI.Codex")
                    || !package.has_signature
                    || !package.has_blockmap
                    || !store_upgrade::matches_package_architecture(
                        package.architecture.as_deref(),
                        store_upgrade::windows_package_target(),
                    )
                {
                    return Err(changed());
                }
                to = release;
                store_upgrade::check_codex_version(
                    &entry.version,
                    Some(&package.version),
                    Some(&to),
                )?;
            } else if req.file_name.to_ascii_lowercase().ends_with(".zip") {
                let actual = crate::download::metadata::zip_application_version(&archive)?
                    .ok_or_else(changed)?;
                store_upgrade::check_codex_version(
                    &entry.version,
                    to_package_version.as_deref(),
                    Some(&actual),
                )?;
                to = actual;
            }
        }
        if !installer::is_stable_version(&to) {
            return Err(changed());
        }
        let destination = if req.track == Separate {
            store_upgrade::validate_codex_catalog_version(&to)?;
            let dest = source
                .parent()
                .ok_or_else(changed)?
                .join(format!("CodexPortable-{to}"));
            if dest.try_exists()? {
                return Err(WorkbenchError::precondition(
                    "并列版本目录已存在，请使用原副本或重新选择。",
                ));
            }
            self.path_guard.validate_writable_destination(&dest)?
        } else {
            source.clone()
        };
        // The preview and the receipt describe the application. The v1
        // snapshot is bound to the axis that actually requires rollback.
        let (prior, next) = msix
            .as_ref()
            .map(StoreReview::comparison_versions)
            .unwrap_or_else(|| {
                store_upgrade::rollback_axis(
                    &from,
                    &to,
                    from_package_version.as_deref(),
                    to_package_version.as_deref(),
                )
            });
        let order = compare_dotted_versions(prior, next).ok_or_else(changed)?;
        if order.is_lt() {
            return Err(WorkbenchError::precondition(
                "目标版本较新，请使用正常升级入口。",
            ));
        }
        let downgrade = order.is_gt();
        let snapshot = if downgrade {
            Some(self.preview_downgrade_snapshot(app, prior, next, probe)?)
        } else {
            None
        };
        let l1 = if cfg!(windows)
            && app == TargetApp::Claude
            && req.track == Native
            && downgrade
            && source
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|s| s.starts_with("app-"))
        {
            let parent = source.parent().ok_or_else(changed)?;
            if !parent.join("Update.exe").is_file() {
                return Err(changed());
            }
            let plan = self.preview_deep_clean(app, &official_only(), probe)?;
            let targets = plan
                .items
                .iter()
                .filter(|row| row.will_remove)
                .collect::<Vec<_>>();
            if plan.blocking_reasons.is_some()
                || targets.is_empty()
                || targets.iter().any(|row| {
                    row.category != DeepCleanCategory::L1AppBody
                        || row.body_group.as_deref() != Some("official")
                        || !tx_engine::checked_path(Path::new(&row.target))
                            .is_ok_and(|p| p == parent || p == parent.join("Update.exe"))
                })
            {
                return Err(WorkbenchError::precondition(
                    "无法单独核实 Squirrel 安装目录，已停止操作。",
                ));
            }
            Some(plan.plan_digest)
        } else {
            None
        };
        let preview = ReplacementPreview {
            app,
            from_version: from,
            to_version: to,
            packages: ReplacementPackages {
                from_package_version,
                to_package_version,
            },
            track: req.track,
            downgrade,
            requires_l1: l1.is_some(),
            snapshot,
            confirmation,
        };
        let review = Approval {
            request: req.clone(),
            preview,
            source,
            destination,
            previous_digest,
            msix,
            l1,
            archive,
            deployment_snapshot: None,
        };
        review.verify_origin(self, probe)?;
        Ok(Ticket {
            review,
            issued: Instant::now(),
            _lease: lease,
        })
    }

    pub fn preview_catalog_replacement(
        &self,
        request: ReplacementRequest,
        probe: &dyn ProcessProbe,
    ) -> Result<ReplacementPreview, WorkbenchError> {
        let _selection = self.hold_selection(&request.app_id)?;
        let ticket = self.inspect_replacement(&request, probe, tx_engine::next_tx_id("replace"))?;
        let preview = ticket.review.preview.clone();
        self.replacement_tickets.insert(ticket)?;
        Ok(preview)
    }

    pub fn discard_catalog_replacement(&self, id: &str) -> Result<bool, WorkbenchError> {
        Ok(self.replacement_tickets.take(id)?.is_some())
    }

    fn health_lock(&self, app: TargetApp) -> Result<TargetLockGuard, WorkbenchError> {
        Ok(self.shared_state.try_acquire_lock(
            &self.health_path(app.as_str())?,
            &self.flavor_id,
            &tx_engine::next_tx_id("health"),
            "install-health",
        )?)
    }

    pub fn abandon_catalog_replacement(
        &self,
        app: TargetApp,
        confirmation: &str,
    ) -> Result<bool, WorkbenchError> {
        let _selection = self.hold_selection(app.as_str())?;
        let _lease = self.health_lock(app)?;
        let Some(health) = self.replacement_health(app)? else {
            return Ok(false);
        };
        health.ready(confirmation)?;
        health.settle_native(self, DesktopHandoffAction::DismissReviewed)?;
        fs::remove_file(self.health_path(app.as_str())?)?;
        Ok(true)
    }

    pub fn confirm_replacement_health(
        &self,
        app: TargetApp,
        install_root: &Path,
        confirmation: &str,
        confirmed: bool,
        probe: &dyn ProcessProbe,
    ) -> Result<bool, WorkbenchError> {
        if !confirmed {
            return Err(changed());
        }
        let name = app.as_str();
        let _selection = self.hold_selection(name)?;
        let _lease = self.health_lock(app)?;
        let h = self.replacement_health(app)?.ok_or_else(changed)?;
        h.ready(confirmation)?;
        let root = self.require_active_root(name, install_root)?;
        self.downgrade_clients_closed(app, probe)?;
        let (version, _) = core_image(self, app, &root.path)?;
        if compare_dotted_versions(&version, &h.expected_app) != Some(Ordering::Equal) {
            return Err(changed());
        }
        if h.status.track == ReplacementTrack::Store {
            let pkg = WindowsStoreUpgradeDriver
                .query_installed_store_codex()?
                .ok_or_else(changed)?;
            if tx_engine::checked_path(&pkg.install_location)? != root.path
                || pkg.app_version.as_ref() != Some(&version)
                || Some(&pkg.package_version) != h.package.as_ref()
            {
                return Err(changed());
            }
        } else {
            if matches!(
                h.status.track,
                ReplacementTrack::Portable | ReplacementTrack::Separate
            ) && h.status.packages.to_package_version.is_some()
                && crate::scan::codex_portable_origin(self, &root.path)?
                    != h.status.packages.to_package_version
            {
                return Err(changed());
            }
            if !h.accepts_root(&root.path) {
                return Err(changed());
            }
            let target = self
                .path_guard
                .installation_by_root(name, &root.path)
                .ok_or_else(changed)?;
            h.settle_native(self, DesktopHandoffAction::Confirm)?;
            self.authorize_reinstall_recovery_if_supported(&target, &h.source)?;
        }
        fs::remove_file(self.health_path(name)?)?;
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn confirm_catalog_replacement(
        &self,
        id: &str,
        confirmed: bool,
        accept_data_risk: bool,
        confirm_l1: bool,
        downloads: Option<&Path>,
        probe: &dyn ProcessProbe,
        launch: impl Fn(&VerifiedInstallerFile) -> std::io::Result<(String, Option<i32>, bool)>,
    ) -> Result<ReplacementStatus, WorkbenchError> {
        self.apply_review(
            id,
            (confirmed, accept_data_risk, confirm_l1),
            downloads,
            probe,
            launch,
            &::connections::vault::SystemVault,
        )
    }

    fn apply_review(
        &self,
        id: &str,
        consent: (bool, bool, bool),
        downloads: Option<&Path>,
        probe: &dyn ProcessProbe,
        launch: impl Fn(&VerifiedInstallerFile) -> std::io::Result<(String, Option<i32>, bool)>,
        vault: &dyn ::connections::vault::CredentialVault,
    ) -> Result<ReplacementStatus, WorkbenchError> {
        let (confirmed, accept_data_risk, confirm_l1) = consent;
        let receipt = self.replacement_tickets.take(id)?.ok_or_else(changed)?;
        let review = &receipt.review;
        let plan = &review.preview;
        if !confirmed || (plan.downgrade && !accept_data_risk) || (plan.requires_l1 && !confirm_l1)
        {
            return Err(changed());
        }
        let request = &review.request;
        let _selection = self.hold_selection(&request.app_id)?;
        let current = self.inspect_replacement(request, probe, id.to_owned())?;
        if current.review != *review {
            return Err(changed());
        }
        let native = if plan.track == ReplacementTrack::Native {
            let verified = crate::download::validate_verified_installer_for_execution(
                downloads.ok_or_else(changed)?,
                &request.file_name,
                &request.sha256,
            )?;
            let lock = lock_installer(&verified.path)?;
            #[cfg(windows)]
            if compare_dotted_versions(
                &crate::installer_trust::verify_windows_installer(
                    &verified.path,
                    plan.app.as_str(),
                )?,
                &plan.to_version,
            ) != Some(Ordering::Equal)
            {
                return Err(changed());
            }
            Some((verified, lock))
        } else {
            None
        };
        // Native installers run from the separately verified export. They
        // neither consume nor reserve the cached archive after this point.
        drop(current);
        if native.is_some() {
            drop(receipt._lease);
        }
        let snapshot = if let Some(snapshot) = &plan.snapshot {
            let operation = self.operation_tracker.try_enter(
                "downgrade-prepare",
                id,
                OperationPhase::Preparing,
            )?;
            let check = || {
                operation.checkpoint()?;
                review.verify_origin(self, probe)
            };
            let result = self.create_downgrade_snapshot_with_commit_gate(
                super::downgrade::CaptureRequest {
                    app: plan.app,
                    from_version: &snapshot.from_version,
                    to_version: &snapshot.to_version,
                    confirmation: &snapshot.confirmation,
                    confirmed: accept_data_risk,
                },
                &check,
                vault,
                &|| operation.transition(OperationPhase::Committing),
            )?;
            operation.transition(OperationPhase::Finishing)?;
            Some(result.id)
        } else {
            None
        };
        review.verify_origin(self, probe)?;
        let status = ReplacementStatus {
            app: plan.app,
            from_version: plan.from_version.clone(),
            to_version: plan.to_version.clone(),
            packages: plan.packages.clone(),
            track: plan.track,
            downgrade: plan.downgrade,
            snapshot_id: snapshot,
            confirmation: tx_engine::next_tx_id("health"),
        };
        let lease = if status.snapshot_id.is_some() {
            self.lock_snapshot_handoff(plan.app, id)?
        } else {
            vec![self.health_lock(plan.app)?]
        };
        if self.pending_install_health(plan.app.as_str())? {
            return Err(changed());
        }
        // Snapshot deletion takes the same health lock. Validate after
        // acquiring it so a retiring snapshot cannot back a new deployment.
        if let Some(id) = status.snapshot_id.as_deref() {
            self.require_available_snapshot(plan.app, id)?;
        }
        let pid = std::process::id();
        let started = installer::process_identity::creation_time(pid).ok_or_else(changed)?;
        let target_root_id = if cfg!(target_os = "macos") && native.is_some() {
            Some(crate::installer_trust::native_root_id(&review.source)?)
        } else {
            None
        };
        let mut health = Health {
            owner: Some((pid, started)),
            native: native.as_ref().map(|_| NativeReceipt {
                tx_id: id.to_owned(),
                digest: request.sha256.clone(),
                previous: review.l1.is_none().then(|| plan.from_version.clone()),
                target_root_id,
            }),
            status: status.clone(),
            flavor: self.flavor_id.clone(),
            source: review.source.clone(),
            destination: review.destination.clone(),
            expected_app: review
                .msix
                .as_ref()
                .map(|m| m.app_version.clone())
                .unwrap_or_else(|| plan.to_version.clone()),
            package: review.msix.as_ref().map(|m| m.package_version.clone()),
        };
        let path = self.health_path(plan.app.as_str())?;
        tx_engine::create_synced_directories(path.parent().ok_or_else(changed)?)?;
        tx_engine::write_atomic_json(&path, &health, id)?;
        drop(lease);
        let mut deployment = review.clone();
        deployment
            .deployment_snapshot
            .clone_from(&status.snapshot_id);
        let mut deployment_owner = None;
        let result = (|| -> Result<(), WorkbenchError> {
            // From this point even an interrupted installer leaves a visible
            // health handoff. Clearing it explicitly never removes the snapshot.
            match plan.track {
                ReplacementTrack::Portable | ReplacementTrack::Separate => {
                    let options = CodexArchiveInstallOptions {
                        expected_sha256: Some(request.sha256.clone()),
                        app_version: Some(request.version.clone()),
                        defer_relocalize: true,
                        auto_relocalize: false,
                        ..Default::default()
                    };
                    let verifier = self.signature_verifier_for("codex");
                    self.publish_codex_archive(
                        &review.archive,
                        &review.destination,
                        &options,
                        None,
                        verifier.as_ref(),
                        probe,
                        installer::DirPublishFault::None,
                        Some(&deployment),
                    )?;
                }
                ReplacementTrack::Store => {
                    let msix = review.msix.as_ref().ok_or_else(changed)?;
                    let options = store_upgrade::CodexStoreUpgradeOptions {
                        archive_path: Some(review.archive.clone()),
                        expected_sha256: Some(request.sha256.clone()),
                        catalog_version: Some(request.version.clone()),
                        store_product_id: None,
                    };
                    self.deploy_store_tracked(
                        &options,
                        &WindowsStoreUpgradeDriver,
                        probe,
                        Some(msix),
                        status.snapshot_id.as_deref(),
                        &mut deployment_owner,
                    )?;
                }
                ReplacementTrack::Native => {
                    let (file, _lock) = native.ok_or_else(changed)?;
                    if let Some(digest) = review.l1.as_deref() {
                        deployment.verify_deployment_snapshot(self)?;
                        let report =
                            self.execute_deep_clean(plan.app, digest, &official_only(), probe)?;
                        if !report.failed_items.is_empty() || review.source.try_exists()? {
                            return Err(WorkbenchError::precondition(
                                "高版本本体尚未完整移除，已保留配置和快照。",
                            ));
                        }
                    }
                    let result = self.launch_catalog_with_review(
                        &request.app_id,
                        &file,
                        probe,
                        || launch(&file),
                        Some(&deployment),
                    )?;
                    self.record_verified_installer_launch(&result)?;
                    if matches!(
                        result.status,
                        NativeInstallStatus::Failed | NativeInstallStatus::Unconfirmed
                    ) {
                        return Err(WorkbenchError::precondition(
                            "安装未确认，请核对安装结果后选择保留或恢复快照。",
                        ));
                    }
                }
            }
            Ok(())
        })();
        // An audit scan may briefly hold this target shared. Use the bounded
        // wait only for finalization, or an already finished installation
        // could stay bound to the manager PID until the manager exits.
        let _lease = self.shared_state.acquire_lock_waiting_for(
            &path,
            &self.flavor_id,
            id,
            "install-health",
            |_| true,
        )?;
        if self
            .replacement_health(plan.app)?
            .is_none_or(|h| h.status.confirmation != status.confirmation || h.owner != health.owner)
        {
            return Err(changed());
        }
        health.owner = deployment_owner;
        tx_engine::write_atomic_json(&path, &health, &tx_engine::next_tx_id("handoff"))?;
        result?;
        Ok(status)
    }
}

#[cfg(all(test, windows))]
mod tests;
