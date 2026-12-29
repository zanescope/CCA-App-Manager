//! One policy and upgrade history for the three desktop clients. The renderer
//! never supplies installation paths or claims that a signature is trusted.
mod config_plugin;
mod handoff;
pub use config_plugin::{ConfigPluginAction, ExpectedPlugin};
mod language;
mod policy;
mod preferences;
mod probe;
mod reconcile;
mod recovery;

use crate::{
    compatibility_feed::{self, CompatibilityFeed},
    coordinator::OperationCoordinator,
    process_guard::ProcessProbe,
    scan::AllAppsScanReport,
    BrandTitleMode, ErrorCode, InstallTargetFiles, PackLocale, TargetApp, WorkbenchError,
};
use installer::compare_dotted_versions;
use policy::Policy;
use preferences::{Intent, Language, Plugin, Settings};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

pub(crate) use language::unavailable as missing_pack;
pub(crate) use policy::enforce;
pub(crate) use recovery::{before_archive_commit, defer_recovery_plugin, recovery_plugin};

fn automatic_allowed(
    coord: &OperationCoordinator,
    feed: &CompatibilityFeed,
    settings: Settings,
) -> bool {
    settings.auto_restore
        && (!feed.configured || feed.revision > 0)
        && ((!feed.expired && !feed.pending_assets) || (feed.expired && feed.confirmed_expiry))
        && !coord
            .compatibility_history_error
            .load(std::sync::atomic::Ordering::Acquire)
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ClientCompatibility {
    pub app: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub instance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    /// An explicit choice saved for this physical installation.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preferred_locale: Option<PackLocale>,
    pub match_kind: String,
    /// Structural review of this physical copy. Absent until an eligible scan.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub probe_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skipped_enhancements: Option<Vec<String>>,
    pub localization: String,
    pub plugin: String,
    pub plugin_revision: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct CompatibilityReport {
    pub configured: bool,
    pub expired: bool,
    pub pending_assets: bool,
    pub sync_enabled: bool,
    pub auto_restore: bool,
    pub revision: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expires_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub warning: Option<String>,
    pub changed: bool,
    pub clients: Vec<ClientCompatibility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub manager_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub catalog_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub catalog_sha256: Option<String>,
}

pub struct Snapshot {
    settings: Settings,
    feed: CompatibilityFeed,
}

/// A newer veto can be effective while the last usable dictionary still
/// belongs to the preceding publication. Neither generation is interchangeable.
#[derive(Clone, PartialEq, Eq)]
struct ExpiryProof {
    floor: u32,
    published: u32,
    manifest: Option<String>,
}

impl ExpiryProof {
    fn read(coord: &OperationCoordinator, feed: &CompatibilityFeed) -> Option<Self> {
        if !feed.expired || feed.revision == 0 || feed.veto_floor == 0 {
            return None;
        }
        if let Some(hash) = feed.manifest_sha256.as_deref() {
            if !compatibility_feed::active_pack_dir(coord)?.ends_with(format!("packs-{hash}")) {
                return None;
            }
        } else if feed.pending_assets {
            return None;
        }
        Some(Self {
            floor: feed.veto_floor,
            published: feed.revision,
            manifest: feed.manifest_sha256.clone(),
        })
    }
}

/// A one-shot local confirmation. It never refreshes a channel, changes user
/// settings, or restores an expired release's positive matching metadata.
pub fn confirm_expired_recovery(
    coordinator: &OperationCoordinator,
    revision: u32,
) -> Result<Snapshot, WorkbenchError> {
    let mut feed = compatibility_feed::observe_expiry(coordinator)?;
    let settings = preferences::settings(coordinator, None, None)?;
    if !settings.auto_restore
        || feed.veto_floor != revision
        || ExpiryProof::read(coordinator, &feed).is_none()
    {
        return Err(WorkbenchError::precondition(
            "兼容状态已变化，请重新检查后确认。",
        ));
    }
    feed.confirmed_expiry = true;
    Ok(Snapshot { settings, feed })
}

/// Captured before the Store payload replaces the selected portable copy.
/// Bind the operation to this installation, policy revision and exact intent.
pub(crate) struct StoreLanguage {
    key: PathBuf,
    revision: u32,
    intent: Intent,
    locale: Option<PackLocale>,
}

impl StoreLanguage {
    pub(crate) fn needs_selection(&self) -> bool {
        self.locale.is_none()
    }
}

/// Owned configuration kept only within the synchronous recovery scope. No
/// caller-supplied JS, executable path or secret is persisted in Intent.
#[derive(Clone)]
pub enum RecoveryPlugin {
    Claude(Box<crate::ClaudePortalConfig>),
    Antigravity(Box<crate::AntigravityPortalConfig>),
    Codex(
        crate::AccountSidebarAssets<'static>,
        Box<crate::AccountSidebarPolicy>,
    ),
}

/// The host owns the compiled flavor, endpoint allowlists and plugin assets.
pub trait PluginHost {
    fn enabled(&self, app: TargetApp) -> bool;
    /// Compiled bytes only. This must never deploy the addon during a scan.
    fn native_addon(
        &self,
        _app: TargetApp,
        _path: &Path,
    ) -> Result<Option<&'static [u8]>, WorkbenchError> {
        Ok(None)
    }
    fn codex_assets(&self) -> Option<crate::AccountSidebarAssets<'_>> {
        None
    }
    fn install(&self, app: TargetApp, path: &Path) -> Result<(), WorkbenchError>;
    fn recovery_plugin(
        &self,
        app: TargetApp,
        addon: Option<&'static [u8]>,
    ) -> Result<Option<RecoveryPlugin>, WorkbenchError>;
    fn prepare_recovery(&self, app: TargetApp, path: &Path) -> Result<(), WorkbenchError>;
    fn finish_recovery(&self, app: TargetApp);
}

pub async fn refresh(
    coordinator: &OperationCoordinator,
    force: bool,
    auto_restore: Option<bool>,
    sync_enabled: Option<bool>,
) -> Result<Snapshot, WorkbenchError> {
    refresh_with_mirror(coordinator, force, auto_restore, sync_enabled, None).await
}

pub async fn refresh_with_mirror(
    coordinator: &OperationCoordinator,
    force: bool,
    auto_restore: Option<bool>,
    sync_enabled: Option<bool>,
    mirror_prefix: Option<&str>,
) -> Result<Snapshot, WorkbenchError> {
    let settings = preferences::settings(coordinator, auto_restore, sync_enabled)?;
    let mut feed = if force || settings.sync_enabled {
        compatibility_feed::sync_with_mirror(coordinator, force, mirror_prefix)
            .await
            .unwrap_or_else(|_| {
                let mut cached = compatibility_feed::load(coordinator);
                if cached.revision > 0 && cached.warning.is_none() {
                    cached.warning = Some("同步失败，继续使用有效的已签名缓存。".into());
                }
                cached
            })
    } else {
        compatibility_feed::observe_expiry(coordinator)?
    };
    // A throttled retry returns an empty snapshot too. Preserve the reason for
    // pausing writes on every scan, including after reopening the application.
    if feed.configured && feed.revision == 0 && feed.warning.is_none() {
        feed.warning = Some(
            if settings.sync_enabled {
                "尚未取得已验证的兼容规则，已暂停自动恢复。联网后会重试，也可立即同步。"
            } else {
                "未启用同步且没有已验证的兼容规则，已暂停自动恢复。可立即同步。"
            }
            .into(),
        );
    }
    Ok(Snapshot { settings, feed })
}

#[derive(Default)]
pub struct CompatibilityRuntime {
    // A complete native scan can be consumed once by the following UI refresh.
    recent: Mutex<Option<(Instant, AllAppsScanReport)>>,
    state: Mutex<reconcile::RunState>,
}

impl CompatibilityRuntime {
    pub fn invalidate_scan(&self) {
        self.recent.lock().unwrap_or_else(|p| p.into_inner()).take();
    }

    pub fn scanned(&self, report: &AllAppsScanReport) {
        *self.recent.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((Instant::now(), report.clone()));
    }

    pub fn reconcile(
        &self,
        coordinator: &OperationCoordinator,
        process: &dyn ProcessProbe,
        snapshot: Snapshot,
        plugins: &dyn PluginHost,
    ) -> Result<CompatibilityReport, WorkbenchError> {
        let mut state = self
            .state
            .try_lock()
            .map_err(|_| WorkbenchError::new(ErrorCode::OperationBusy, "正在检查客户端兼容性。"))?;
        let recent = self.recent.lock().unwrap_or_else(|p| p.into_inner()).take();
        let report = match recent {
            Some((at, report))
                if at.elapsed() < Duration::from_secs(30)
                    && [
                        ("codex", &report.codex.install_root),
                        ("claude", &report.claude.install_root),
                        ("antigravity", &report.antigravity.install_root),
                    ]
                    .into_iter()
                    .all(|(app, root)| match root {
                        Some(path) => coordinator
                            .require_active_root(app, Path::new(path))
                            .is_ok(),
                        None => coordinator.active_root(app).is_none(),
                    }) =>
            {
                report
            }
            _ => crate::scan::scan_all_apps(coordinator, false)?,
        };
        let Snapshot { settings, mut feed } = snapshot;
        let can_confirm = state.review_expiry(coordinator, &feed)?;
        if feed.expired && feed.pending_assets && can_confirm {
            feed.warning = Some(format!(
                "兼容规则 r{} 已过期，禁用规则仍然有效。仅在确认后使用上次验证的词库 r{}。",
                feed.veto_floor, feed.revision
            ));
        }
        if coordinator
            .compatibility_history_error
            .load(std::sync::atomic::Ordering::Acquire)
        {
            feed.warning =
                Some("无法保存上次的功能选择，已暂停自动恢复，请检查本地状态目录。".into());
        }
        let run = reconcile::Run {
            coordinator,
            process,
            feed: &feed,
            settings,
            plugins,
        };
        let (mut clients, changed) = state.inspect(&run, &report);
        if feed.expired && !can_confirm {
            feed.warning = Some("兼容规则已过期，未找到可验证的词库，请重新同步。".into());
            for client in &mut clients {
                for status in [&mut client.plugin, &mut client.localization] {
                    if *status == "deferred" {
                        *status = "pendingAssets".into();
                    }
                }
            }
        }
        Ok(CompatibilityReport {
            configured: feed.configured,
            expired: feed.expired,
            pending_assets: feed.pending_assets,
            sync_enabled: settings.sync_enabled,
            auto_restore: settings.auto_restore,
            revision: feed.veto_floor.max(feed.revision),
            expires_at: feed.expires_at,
            warning: feed.warning,
            changed,
            clients,
            manager_url: feed.manager_url,
            catalog_url: feed.catalog_url,
            catalog_sha256: feed.catalog_sha256,
        })
    }
}

#[derive(Clone)]
pub(crate) enum Change {
    Language {
        locale: PackLocale,
        brand: BrandTitleMode,
        patch_config: bool,
        signed: bool,
    },
    ForgetLanguage,
    CustomLanguage(preferences::CustomSnapshot),
    Plugin(bool),
    // Only the plugin was applied or removed. A pending language remains
    // part of the desired intent, but is absent from the installed receipt.
    PluginOnly(bool),
    Combined(Box<Change>, bool),
    Reset,
}

impl Change {
    pub(crate) fn plugin(enabled: bool, retained_language: bool) -> Self {
        if retained_language {
            Self::Plugin(enabled)
        } else {
            Self::PluginOnly(enabled)
        }
    }

    fn apply(self, intent: &mut Intent, version: &str, manifest: Option<&str>, revision: u32) {
        match self {
            Self::Language {
                locale,
                brand,
                patch_config,
                signed,
            } => {
                intent.custom_language = None;
                intent.custom_snapshot = None;
                intent.language = Some(Language {
                    version: version.into(),
                    locale,
                    brand,
                    patch_config,
                    manifest: manifest.filter(|_| signed).map(str::to_owned),
                });
            }
            Self::CustomLanguage(snapshot) => {
                intent.language = None;
                intent.custom_language = Some(version.into());
                intent.custom_snapshot = Some(snapshot);
            }
            Self::ForgetLanguage => intent.forget_language(),
            Self::Plugin(enabled) | Self::PluginOnly(enabled) => {
                intent.plugin = enabled.then(|| Plugin {
                    version: version.into(),
                    revision,
                });
            }
            Self::Combined(language, enabled) => {
                language.apply(intent, version, manifest, revision);
                Self::Plugin(enabled).apply(intent, version, manifest, revision);
            }
            Self::Reset => *intent = Intent::default(),
        }
    }
}

impl OperationCoordinator {
    /// A selected archive may target a different portable copy than the last
    /// scan. Prefer that destination's on-disk choices, including patch_config.
    pub(crate) fn archive_locale_options(
        &self,
        target: &InstallTargetFiles,
        requested: &crate::coordinator::CodexLocalizeOptions,
    ) -> Result<crate::coordinator::CodexLocalizeOptions, WorkbenchError> {
        let history = preferences::key(self, target)?;
        let intent = preferences::read::<Intent>(&history)?;
        let mut options = requested.clone();
        if options.override_pack_dir.is_none() {
            if intent.custom_language.is_some() {
                let snapshot = intent.custom_snapshot.as_ref().ok_or_else(missing_pack)?;
                options.locale = snapshot.locale;
                options.patch_config_toml = snapshot.patch_config;
            } else if let Some(language) = intent.language {
                options.locale = language.locale;
                options.patch_config_toml = language.patch_config;
            }
            if !options.locale.is_bundled() {
                return Err(WorkbenchError::precondition(
                    "当前构建缺少原先选择的语种，已保留语言偏好。",
                ));
            }
        }
        Ok(options)
    }

    /// A user-confirmed archive handoff can follow an explicitly accepted
    /// local baseline. Bind a cached custom choice to this destination, then
    /// repeat the preference and build checks under its mutation lock.
    pub(crate) fn with_archive_language<T>(
        &self,
        target: &InstallTargetFiles,
        requested: &crate::coordinator::CodexLocalizeOptions,
        operation: impl FnOnce(&crate::coordinator::CodexLocalizeOptions) -> Result<T, WorkbenchError>,
    ) -> Result<T, WorkbenchError> {
        let key = preferences::key(self, target)?;
        let before = preferences::read::<Intent>(&key)?;
        let options = self.archive_locale_options(target, requested)?;
        if before != preferences::read::<Intent>(&key)? {
            return Err(WorkbenchError::precondition("词库选择已变化，请重新确认。"));
        }
        if before.custom_language.is_none() || options.override_pack_dir.is_some() {
            return operation(&options);
        }
        let version = crate::scan::detect_local_app_version(
            target.primary_asar.to_str(),
            target.install_root.to_str(),
        )
        .ok_or_else(|| WorkbenchError::precondition("无法确认离线安装版本。"))?;
        recovery::apply(
            &key,
            &version,
            compatibility_feed::load(self).revision,
            recovery::Feature::Archive(Box::new(before)),
            || operation(&options),
        )
    }

    /// A committed plugin patch sets is_patched by itself. Only label it as
    /// translated if a language was also applied to this version.
    pub(crate) fn portal_has_language(
        &self,
        target: &InstallTargetFiles,
        version: Option<&str>,
    ) -> bool {
        let Ok(app) = crate::client_adapter::ClientAdapter::for_install(&target.app) else {
            return false;
        };
        let Ok(live) = asar_core::open_header(&target.primary_asar) else {
            return false;
        };
        let version = policy::unprefixed(version.unwrap_or_default());
        match language::portal_language(self, app.kind, target, &live, version) {
            Ok(Some(present)) => present,
            Ok(None)
                if app.kind == TargetApp::Codex
                    && adapter_codex::account_portal::needs_sidebar_stock_restore(&live)
                        .unwrap_or(false) =>
            {
                preferences::key(self, target)
                    .and_then(|path| preferences::read::<Intent>(&path))
                    .is_ok_and(|intent| intent.has_language_on(version))
            }
            _ => false,
        }
    }

    // Store handoffs run before the next scan. Share the same preferences and
    // distinguish a portal-only patch from a previous language installation.
    pub(crate) fn handoff_language(
        &self,
        target: &InstallTargetFiles,
        verifier: &dyn electron_state::SignatureVerifier,
    ) -> Option<StoreLanguage> {
        let feed = compatibility_feed::load(self);
        if !automatic_allowed(self, &feed, preferences::settings(self, None, None).ok()?)
            || !self.scan_backup_status(target, verifier).ok()?.is_patched
        {
            return None;
        }
        let key = preferences::key(self, target).ok()?;
        let intent = preferences::read::<Intent>(&key).ok()?;
        let live = asar_core::open_header(&target.primary_asar).ok()?;
        let version = live.extract_package_version()?;
        let app = crate::client_adapter::ClientAdapter::for_install(&target.app)
            .ok()?
            .kind;
        if language::portal_language(self, app, target, &live, policy::unprefixed(&version)).ok()?
            == Some(false)
        {
            return None;
        }
        let locale = if intent.custom_language.is_some() {
            // An uncached legacy choice still needs an explicit replacement
            // prompt after synchronization. Never infer a bundled substitute.
            intent.custom_snapshot.as_ref().map(|choice| choice.locale)
        } else if key.try_exists().ok()? {
            let locale = intent.language.as_ref()?.locale;
            if !locale.is_bundled() {
                return None;
            }
            Some(locale)
        } else {
            let parsed = asar_core::open_header(&target.primary_asar).ok()?;
            let (app, portal) = match target.app.as_str() {
                "codex" => (
                    TargetApp::Codex,
                    adapter_codex::account_portal::has_account_sidebar_in_parsed(&parsed).ok()?,
                ),
                "claude" => (
                    TargetApp::Claude,
                    adapter_claude::portal_patch::inspect_claude_portal_in_archive(&parsed).ok()?,
                ),
                _ => return None,
            };
            if portal && !reconcile::combined_localization(self, app, target, &parsed).ok()? {
                return None;
            }
            // A historical patch can prove translation was present, but not
            // which locale or dictionary its owner chose.
            None
        };
        Some(StoreLanguage {
            key,
            revision: feed.revision,
            intent,
            locale,
        })
    }

    pub(crate) fn with_store_language<T>(
        &self,
        target: &InstallTargetFiles,
        language: StoreLanguage,
        operation: impl FnOnce(PackLocale) -> Result<T, WorkbenchError>,
    ) -> Result<T, WorkbenchError> {
        if preferences::key(self, target)? != language.key {
            return Err(WorkbenchError::precondition("便携副本已变化，请重新选择。"));
        }
        let intent = language.intent;
        let locale = language.locale.ok_or_else(|| {
            if intent.custom_language.is_some() {
                missing_pack()
            } else {
                WorkbenchError::precondition("历史汉化记录未保留语种或词库，请重新选择。")
            }
        })?;
        let version = asar_core::open_header(&target.primary_asar)?
            .extract_package_version()
            .ok_or_else(|| WorkbenchError::precondition("无法确认便携副本的新版本。"))?;
        let prior = intent.custom_language.as_deref().or_else(|| {
            intent
                .language
                .as_ref()
                .map(|choice| choice.version.as_str())
        });
        if prior
            .is_some_and(|old| compare_dotted_versions(&version, old) != Some(Ordering::Greater))
        {
            return Err(WorkbenchError::precondition(
                "便携副本的版本与原语言选择不符。",
            ));
        }
        if intent.custom_language.is_some() {
            let snapshot = intent.custom_snapshot.as_ref().ok_or_else(missing_pack)?;
            let app = crate::client_adapter::ClientAdapter::for_install(&target.app)?.kind;
            language::restore_pack(self, app, snapshot)?;
        }
        recovery::apply(
            &language.key,
            &version,
            language.revision,
            recovery::Feature::Composition {
                intent: Box::new(intent),
                plugin: None,
            },
            || operation(locale),
        )
    }

    // Called after successful commits, while the installation lock is still held.
    // This history is auxiliary. A disk error here cannot undo a committed WAL.
    pub(crate) fn remember_compatibility(&self, target: &InstallTargetFiles, change: Change) {
        let change = if matches!(change, Change::Language { .. } | Change::CustomLanguage(_))
            && recovery::included_plugin()
        {
            Change::Combined(Box::new(change), true)
        } else {
            change
        };
        if self.persist_choice(target, change).is_err() {
            self.compatibility_history_error
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    fn persist_choice(
        &self,
        target: &InstallTargetFiles,
        change: Change,
    ) -> Result<(), WorkbenchError> {
        let path = preferences::key(self, target)?;
        let version = crate::scan::detect_local_app_version(
            target.primary_asar.to_str(),
            target.install_root.to_str(),
        )
        .unwrap_or_default();
        let feed = compatibility_feed::load(self);
        let plugin_only = matches!(change, Change::PluginOnly(_));
        let policy = if matches!(
            change,
            Change::Plugin(true) | Change::PluginOnly(true) | Change::Combined(_, true)
        ) {
            Some(Policy::resolve(self, &feed, target, Some(&version))?)
        } else {
            None
        };
        let mut intent = preferences::try_update(&path, |intent: &mut Intent| {
            let before = intent.clone();
            change.apply(
                intent,
                &version,
                feed.manifest_sha256.as_deref(),
                policy.map_or(1, |p| p.revision),
            );
            recovery::project_choices(&path, &before, intent)
        })?;
        // Project only the applied components. Do not clear the on-disk
        // choice needed for recovery when a veto lifts or a pack is repaired.
        if plugin_only {
            intent.forget_language();
        }
        language::record(self, target, &version, &intent)
    }
}
