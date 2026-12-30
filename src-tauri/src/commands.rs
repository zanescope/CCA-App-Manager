//! Typed IPC commands exposed to the React frontend.
//! All mutating and recovery operations route through `OperationCoordinator`, run on Tauri's
//! async worker pool (`#[tauri::command(async)]`) so window/app quit gating stays responsive,
//! and return structured `IpcError { code, message }` values directly consumable by the UI.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::PathBuf;

use tauri::State;
use workbench::queries::{AsarSummary, LocalizationTerm, PackSummary};
use workbench::{
    default_codex_portable_dir, AcceptUnverifiedVersionReport, ActiveOperationSnapshot,
    AntigravityAppPluginInstallResult, AntigravityPortalApplyResult, AntigravityPortalRemoveResult,
    AuditRecord, BrandTitleMode, CachedCatalogArtifact, CatalogDownloadResult,
    ClaudePortableCloneReport, ClaudePortalApplyResult, ClaudePortalRemoveResult,
    ClaudeStatusLineApplyResult, ClaudeStatusLineRemoveResult, ClearOverridePacksReport,
    CodexAccountSidebarAction, CodexAccountSidebarPreview, CodexNativeMcpInstallReport,
    CodexPortableCloneReport, CodexPortableLaunchSpec, CodexStoreUpgradeOptions,
    CodexStoreUpgradeResult, ConfigHealthReport, DeepCleanExecutionReport, DeepCleanPlan,
    DeepCleanSelection, FetchedCatalogManifest, IpcError, LaunchDesktopAppReport,
    ManagedInstallRecord, ModelsCheckReport, PackLocale, RecoveryOutcome, RemotePackSyncReport,
    TargetApp, TxJournal, UninstallExecutionReport, UninstallPlan, UninstallSelection,
    VerifiedInstallerLaunchResult, CCA_STATUSLINE_MARKER,
};

use crate::codex_sidebar::{installation_assets, installation_policy, CodexSidebarReviews};
use crate::connections::{
    connection_import::{
        allow_discovered_profile, CcSwitchProvider, ImportApiKey, PendingConnectionImport,
    },
    public_error, ConnectionIpcState, ConnectionRequest,
};
use crate::coordinator::{
    default_managed_app_dir, AntigravityLocalizeOptions, AntigravityLocalizeResult,
    AntigravityRestoreResult, ClaudeLocalizeOptions, ClaudeLocalizeResult,
    CodexArchiveInstallOptions, CodexArchiveInstallResult, CodexLocalizeOptions,
    CodexLocalizeResult, CodexRestoreResult,
};
use crate::flavor::{BuildFlavor, PortalPresentation};
use crate::portal::{self, Destination, PortalClient, PortalDesktop};
use crate::portal_account::{PortalAccountMode, PortalAccountStatus, ProfileAmount, Read};
use crate::process_guard::{
    check_app_processes as run_process_check, CloseAppProcessesReport, ProcessCheckReport,
};
use crate::AppState;
use workbench::{
    ConnectionClient, ConnectionSlot, ConnectionStatus, SavedConnectionProfile, SwitchPreview,
};

pub use workbench::scan::AllAppsScanReport;

use workbench::coordinator::{
    downgrade::{DowngradeSnapshot, DowngradeSnapshotPreview},
    replacement::{ReplacementPreview, ReplacementRequest, ReplacementStatus},
};
use workbench::WorkbenchError;

pub type IpcResult<T> = Result<T, IpcError>;

/// Only report whether the calling workbench is in front. WebView2 can keep
/// DOM focus when its top-level window is obscured by another application.
#[tauri::command]
pub fn balance_window_active<R: tauri::Runtime>(webview: tauri::Webview<R>) -> bool {
    let window = webview.window();
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, IsIconic, IsWindowVisible,
        };
        let Ok(handle) = window.hwnd() else {
            return false;
        };
        let hwnd = handle.0;
        // SAFETY: the handle belongs to this Tauri window. These read-only
        // queries neither dereference a pointer nor retain the handle.
        unsafe {
            !hwnd.is_null()
                && GetForegroundWindow() == hwnd
                && IsIconic(hwnd) == 0
                && IsWindowVisible(hwnd) != 0
        }
    }
    #[cfg(not(windows))]
    {
        window.is_focused().unwrap_or(false)
            && window.is_visible().unwrap_or(false)
            && !window.is_minimized().unwrap_or(true)
    }
}

#[tauri::command(async)]
pub fn scan_all_apps<R: tauri::Runtime>(
    state: State<'_, AppState>,
    compatibility: State<'_, workbench::compatibility::CompatibilityRuntime>,
    webview: tauri::Webview<R>,
    manual: Option<bool>,
    on_discovery: Option<tauri::ipc::JavaScriptChannelId>,
) -> IpcResult<AllAppsScanReport> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct ScanProgress<'a> {
        #[serde(flatten)]
        report: &'a AllAppsScanReport,
        pending_backups: &'a [&'a str],
    }
    let channel = on_discovery.map(|id| id.channel_on::<R, serde_json::Value>(webview));
    let report = workbench::scan::scan_all_apps_with_progress(
        &state.coordinator,
        manual.unwrap_or(false),
        |report, pending_backups| {
            if let Some(channel) = &channel {
                if let Ok(value) = serde_json::to_value(ScanProgress {
                    report,
                    pending_backups,
                }) {
                    let _ = channel.send(value);
                }
            }
        },
    )?;
    compatibility.scanned(&report);
    Ok(report)
}

#[tauri::command]
pub async fn reconcile_client_compatibility<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
    force_sync: Option<bool>,
    auto_restore: Option<bool>,
    sync_enabled: Option<bool>,
    mirror_prefix: Option<String>,
    confirm_expired_revision: Option<u32>,
) -> IpcResult<workbench::CompatibilityReport> {
    use tauri::Manager;
    use workbench::compatibility::{self, CompatibilityRuntime};
    let snapshot = if let Some(revision) = confirm_expired_revision {
        require_import_window(&webview)?;
        if force_sync.unwrap_or(false)
            || auto_restore.is_some()
            || sync_enabled.is_some()
            || mirror_prefix.is_some()
        {
            return Err(WorkbenchError::precondition("确认恢复时请勿同时修改兼容设置。").into());
        }
        compatibility::confirm_expired_recovery(&state.coordinator, revision)?
    } else {
        compatibility::refresh_with_mirror(
            &state.coordinator,
            force_sync.unwrap_or(false),
            auto_restore,
            sync_enabled,
            mirror_prefix.as_deref(),
        )
        .await?
    };
    let handle = webview.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let host = DesktopPlugins {
            state: handle.state(),
            connections: handle.state(),
        };
        handle.state::<CompatibilityRuntime>().reconcile(
            &host.state.coordinator,
            host.state.process_probe.as_ref(),
            snapshot,
            &host,
        )
    })
    .await
    .map_err(|_| WorkbenchError::precondition("兼容性检查任务未完成。"))?
    .map_err(Into::into)
}

struct DesktopPlugins<'a> {
    state: State<'a, AppState>,
    connections: State<'a, ConnectionIpcState>,
}

impl workbench::compatibility::PluginHost for DesktopPlugins<'_> {
    fn enabled(&self, app: TargetApp) -> bool {
        let flavor = &self.connections.flavor;
        match app {
            TargetApp::Codex => {
                cfg!(all(windows, cca_codex_account_sidebar))
                    && portal::enabled_portal(flavor, PortalClient::Codex).is_some_and(|portal| {
                        portal.codex_in_process_sidebar
                            && portal.presentations.codex == Some(PortalPresentation::Sidebar)
                    })
            }
            TargetApp::Claude => portal::enabled_portal(flavor, PortalClient::Claude).is_some(),
            TargetApp::Antigravity => {
                portal::enabled_portal(flavor, PortalClient::Antigravity).is_some()
            }
        }
    }

    fn native_addon(
        &self,
        app: TargetApp,
        path: &std::path::Path,
    ) -> Result<Option<&'static [u8]>, WorkbenchError> {
        portal_binary(&self.state, app.as_str(), path)
    }

    fn recovery_plugin(
        &self,
        app: TargetApp,
        addon: Option<&'static [u8]>,
    ) -> Result<Option<workbench::compatibility::RecoveryPlugin>, WorkbenchError> {
        if !self.enabled(app) {
            return Ok(None);
        }
        #[cfg(not(any(cca_client_portal, test)))]
        {
            let _ = addon;
            Ok(None)
        }
        #[cfg(any(cca_client_portal, test))]
        {
            use workbench::compatibility::RecoveryPlugin;
            match app {
                TargetApp::Codex => Ok(installation_assets(addon)
                    .zip(installation_policy(
                        &self.connections,
                        CodexAccountSidebarAction::Install,
                        addon,
                    )?)
                    .map(|(assets, policy)| RecoveryPlugin::Codex(assets, Box::new(policy)))),
                TargetApp::Claude => claude_portal_config(&self.connections, addon)
                    .map(|config| Some(RecoveryPlugin::Claude(Box::new(config))))
                    .map_err(|error| WorkbenchError::new(error.code, error.message)),
                TargetApp::Antigravity => {
                    antigravity_portal_config(&self.state, &self.connections, addon)
                        .map(|config| Some(RecoveryPlugin::Antigravity(Box::new(config))))
                        .map_err(|error| WorkbenchError::new(error.code, error.message))
                }
            }
        }
    }

    fn prepare_recovery(
        &self,
        app: TargetApp,
        path: &std::path::Path,
    ) -> Result<(), WorkbenchError> {
        self.state
            .coordinator
            .check_plugin_target(app.as_str(), path)?;
        let plugin = self
            .recovery_plugin(app, self.native_addon(app, path)?)?
            .ok_or_else(|| WorkbenchError::precondition("未启用当前客户端的配置插件。"))?;
        install_portal_native(
            &self.state,
            &self.connections,
            app.as_str(),
            path,
            plugin.expected(),
        )
    }

    fn finish_recovery(&self, app: TargetApp) {
        let policy = self.connections.flavor.endpoint_policy();
        let vault = self.connections.vault.as_ref();
        match app {
            TargetApp::Codex => {}
            TargetApp::Antigravity => self
                .state
                .coordinator
                .sync_installed_antigravity_portal(&policy, vault),
            TargetApp::Claude => {
                let _ = self
                    .state
                    .coordinator
                    .sync_claude_desktop_dormant_provider_with_services(&policy, vault);
            }
        }
    }

    fn install(&self, app: TargetApp, path: &std::path::Path) -> Result<(), WorkbenchError> {
        let asar = path
            .to_str()
            .ok_or_else(|| WorkbenchError::precondition("无法读取安装路径。"))?;
        match app {
            TargetApp::Codex => {
                // Compute and consume the same preview digest natively, scoped to
                // the previously opted-in copy. No renderer confirmation is reused.
                apply_checked_codex_sidebar(
                    &self.state,
                    &self.connections,
                    path,
                    CodexAccountSidebarAction::Install,
                    None,
                )?;
                return Ok(());
            }
            TargetApp::Claude => apply_claude_in_process_portal(
                asar.to_owned(),
                self.state.clone(),
                self.connections.clone(),
            )
            .map(|_| ()),
            TargetApp::Antigravity => apply_antigravity_in_process_portal(
                asar.to_owned(),
                self.state.clone(),
                self.connections.clone(),
            )
            .map(|_| ()),
        }
        .map_err(|error| WorkbenchError::new(error.code, error.message))
    }
}

#[cfg(any(cca_client_portal, test))]
fn managed_model_endpoint(connections: &ConnectionIpcState) -> (Option<String>, Option<String>) {
    let policy = &connections.account.policy;
    match &policy.validation {
        Some(endpoint) if policy.managed_model_discovery => (
            Some(endpoint.url.clone()),
            policy.validation_protocol.clone(),
        ),
        _ => (None, None),
    }
}

#[cfg(any(cca_client_portal, test))]
fn antigravity_portal_config(
    state: &AppState,
    connections: &ConnectionIpcState,
    addon: Option<&'static [u8]>,
) -> IpcResult<workbench::AntigravityPortalConfig> {
    let flavor = &connections.flavor;
    let Some(portal) = portal::enabled_portal(flavor, PortalClient::Antigravity) else {
        return Err(
            WorkbenchError::precondition("此发行版未启用 Antigravity 进程内固定底栏。").into(),
        );
    };
    let balance_endpoint_url = connections
        .account
        .policy
        .balance
        .as_ref()
        .map(|b| b.endpoint.url.clone());
    let website_url = always_visible_portal_website(flavor, PortalClient::Antigravity);
    let actions = portal::plugin_web_actions(flavor, PortalClient::Antigravity)
        .map(|(id, label, url)| workbench::AntigravityPortalWebAction {
            id: id.into(),
            label: label.into(),
            url: url.into(),
        })
        .collect();
    // Offer the official subscription unconditionally. Only the native host
    // supplies portal settings, allowed links and the balance helper identity.
    let (model_endpoint, validation_protocol) = managed_model_endpoint(connections);
    Ok(workbench::AntigravityPortalConfig {
        brand_name: portal.display_name.trim().to_owned(),
        model_endpoint,
        validation_protocol,
        allow_custom_endpoints: flavor.allow_custom_endpoints,
        website_url,
        route_state_path: state
            .coordinator
            .antigravity_portal_route_state_path()
            .display()
            .to_string(),
        balance_endpoint_url,
        allow_route_switch: true,
        balance_helper: pinned_balance_helper(connections, addon)?,
        badge_icon_data_url: portal
            .badge_icon_data_url
            .clone()
            .or_else(|| flavor.branding.logo_data_url.clone()),
        theme_accent: flavor.branding.theme_accent.clone(),
        actions,
    })
}

#[cfg(any(cca_client_portal, test))]
fn claude_portal_config(
    connections: &ConnectionIpcState,
    addon: Option<&'static [u8]>,
) -> IpcResult<workbench::ClaudePortalConfig> {
    let flavor = &connections.flavor;
    let Some(portal) = portal::enabled_portal(flavor, PortalClient::Claude) else {
        return Err(
            WorkbenchError::precondition("此发行版未启用 Claude Desktop 进程内入口。").into(),
        );
    };
    let website_url = always_visible_portal_website(flavor, PortalClient::Claude);
    let actions = portal::plugin_web_actions(flavor, PortalClient::Claude)
        .map(|(id, label, url)| workbench::ClaudePortalWebAction {
            id: id.into(),
            label: label.into(),
            url: url.into(),
        })
        .collect();
    // Offer the official subscription unconditionally. Only the native host
    // supplies portal settings, allowed links and the balance helper identity.
    let (model_endpoint, validation_protocol) = managed_model_endpoint(connections);
    Ok(workbench::ClaudePortalConfig {
        brand_name: portal.display_name.trim().to_owned(),
        model_endpoint,
        validation_protocol,
        allow_custom_endpoints: flavor.allow_custom_endpoints,
        website_url,
        allow_mode_relaunch: true,
        balance_helper: pinned_balance_helper(connections, addon)?,
        badge_icon_data_url: portal
            .badge_icon_data_url
            .clone()
            .or_else(|| flavor.branding.logo_data_url.clone()),
        theme_accent: flavor.branding.theme_accent.clone(),
        actions,
    })
}

#[tauri::command]
pub async fn inspect_config_plugin<R: tauri::Runtime>(
    client: PortalClient,
    asar_path: String,
    webview: tauri::Webview<R>,
) -> IpcResult<workbench::ConfigPluginAction> {
    use tauri::Manager;
    let handle = webview.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        inspect_config_plugin_blocking(client, asar_path, handle.state(), handle.state())
    })
    .await
    .map_err(|_| WorkbenchError::precondition("配置插件检查任务未完成。"))?
}

fn inspect_config_plugin_blocking(
    client: PortalClient,
    asar_path: String,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<workbench::ConfigPluginAction> {
    #[cfg(not(any(cca_client_portal, test)))]
    {
        let _ = (client, asar_path, state, connections);
        Err(portal::unavailable())
    }
    #[cfg(any(cca_client_portal, test))]
    {
        use workbench::compatibility::ExpectedPlugin;
        let path = std::path::Path::new(&asar_path);
        let app = match client {
            PortalClient::Claude => "claude",
            PortalClient::Antigravity => "antigravity",
            PortalClient::Codex => "codex",
        };
        let _selection = state.coordinator.hold_selection(app)?;
        state.coordinator.check_plugin_target(app, path)?;
        let addon = portal_binary(&state, app, path)?;
        let inspect = |plugin: ExpectedPlugin<'_>| {
            #[cfg(all(windows, cca_codex_route_switch))]
            {
                let required = matches!(plugin,ExpectedPlugin::Codex(assets,_) if assets.route_switch.is_some())
                    || pinned_balance_helper(&connections, addon)?.is_some();
                if required
                    && state
                        .coordinator
                        .validate_portal_native(app, path, addon.ok_or_else(portal::unavailable)?)
                        .is_err()
                {
                    return Ok(workbench::ConfigPluginAction::Blocked);
                }
            }
            state
                .coordinator
                .inspect_config_plugin(path, plugin)
                .map_err(IpcError::from)
        };
        match client {
            PortalClient::Claude => inspect(ExpectedPlugin::Claude(&claude_portal_config(
                &connections,
                addon,
            )?)),
            PortalClient::Antigravity => inspect(ExpectedPlugin::Antigravity(
                &antigravity_portal_config(&state, &connections, addon)?,
            )),
            PortalClient::Codex => {
                let assets = installation_assets(addon).ok_or_else(portal::unavailable)?;
                let policy =
                    installation_policy(&connections, CodexAccountSidebarAction::Install, addon)?
                        .ok_or_else(portal::unavailable)?;
                inspect(ExpectedPlugin::Codex(assets, &policy))
            }
        }
    }
}

#[tauri::command(async)]
pub fn inspect_asar_summary(
    asar_path: String,
    state: State<'_, AppState>,
) -> IpcResult<AsarSummary> {
    workbench::queries::inspect_asar_summary(&state.coordinator, &PathBuf::from(&asar_path))
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn create_asar_backup(
    app: String,
    asar_path: String,
    process_review: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<AuditRecord> {
    let probe = workbench::process_guard::OperationProbe::new(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        None,
    )?;
    let verifier = state.coordinator.signature_verifier_for(&app);
    state
        .coordinator
        .execute_guarded_versioned_backup(
            &app,
            &PathBuf::from(&asar_path),
            verifier.as_ref(),
            probe.probe(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn accept_unverified_version(
    app: String,
    asar_path: String,
    process_review: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<AcceptUnverifiedVersionReport> {
    let probe = workbench::process_guard::OperationProbe::new(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        None,
    )?;
    let verifier = state.coordinator.signature_verifier_for(&app);
    state
        .coordinator
        .execute_accept_unverified_version_by_asar_path(
            &app,
            &PathBuf::from(&asar_path),
            verifier.as_ref(),
            probe.probe(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn prepare_codex_portable_copy(
    source_root: String,
    dest_root: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<CodexPortableCloneReport> {
    let dest = match dest_root.filter(|s| !s.trim().is_empty()) {
        Some(path) => PathBuf::from(path),
        None => default_codex_portable_dir().ok_or_else(|| {
            WorkbenchError::precondition("无法确定默认 Codex 便携副本目录，请手动指定目标路径。")
        })?,
    };
    state
        .coordinator
        .prepare_codex_portable_copy(
            &PathBuf::from(&source_root),
            &dest,
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn preview_codex_account_sidebar(
    asar_path: String,
    action: CodexAccountSidebarAction,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
    reviews: State<'_, CodexSidebarReviews>,
) -> IpcResult<CodexAccountSidebarPreview> {
    let _selection = state.coordinator.hold_selection("codex")?;
    state
        .coordinator
        .check_plugin_target("codex", std::path::Path::new(&asar_path))?;
    let addon = if action == CodexAccountSidebarAction::Install {
        portal_binary(&state, "codex", std::path::Path::new(&asar_path))?
    } else {
        None
    };
    let policy = installation_policy(&connections, action, addon)?;
    let receipt = reviews.start(&asar_path, action)?;
    let mut preview = state.coordinator.preview_codex_account_sidebar(
        &PathBuf::from(asar_path),
        action,
        policy.as_ref(),
    )?;
    reviews.publish(&receipt, std::mem::take(&mut preview.confirmation))?;
    preview.confirmation = receipt;
    Ok(preview)
}

#[tauri::command(async)]
pub fn apply_codex_account_sidebar(
    asar_path: String,
    action: CodexAccountSidebarAction,
    confirmation: String,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
    reviews: State<'_, CodexSidebarReviews>,
) -> IpcResult<TxJournal> {
    apply_checked_codex_sidebar(
        &state,
        &connections,
        std::path::Path::new(&asar_path),
        action,
        Some((&reviews, &confirmation)),
    )
    .map_err(Into::into)
}

fn apply_checked_codex_sidebar(
    state: &AppState,
    connections: &ConnectionIpcState,
    asar: &std::path::Path,
    action: CodexAccountSidebarAction,
    manual: Option<(&CodexSidebarReviews, &str)>,
) -> Result<TxJournal, WorkbenchError> {
    let _selection = state.coordinator.hold_selection("codex")?;
    state.coordinator.check_plugin_target("codex", asar)?;
    let addon = if action == CodexAccountSidebarAction::Install {
        portal_binary(state, "codex", asar)?
    } else {
        None
    };
    let policy = installation_policy(connections, action, addon)?;
    let digest = match manual {
        Some((reviews, confirmation)) => reviews.take(
            asar.to_str()
                .ok_or_else(|| WorkbenchError::precondition("无法读取安装路径。"))?,
            action,
            confirmation,
        )?,
        None => {
            state
                .coordinator
                .preview_codex_account_sidebar(asar, action, policy.as_ref())?
                .confirmation
        }
    };
    if let Some(policy) = policy.as_ref() {
        let assets = installation_assets(addon)
            .ok_or_else(|| WorkbenchError::precondition("未包含侧栏资源。"))?;
        install_portal_native(
            state,
            connections,
            "codex",
            asar,
            workbench::compatibility::ExpectedPlugin::Codex(assets, policy),
        )?;
    }
    state.coordinator.apply_codex_account_sidebar(
        asar,
        action,
        &digest,
        policy.as_ref().zip(installation_assets(addon)),
        state.process_probe.as_ref(),
    )
}

fn parse_pack_locale(locale: Option<&str>) -> IpcResult<PackLocale> {
    let requested = locale.unwrap_or("zh-CN");
    PackLocale::bundled()
        .iter()
        .copied()
        .find(|locale| locale.as_str() == requested)
        .ok_or_else(|| {
            WorkbenchError::precondition(format!("当前构建不支持语言标识「{requested}」。")).into()
        })
}

#[test]
fn localization_commands_accept_only_bundled_locales() {
    assert_eq!(parse_pack_locale(None).unwrap(), PackLocale::ZhCn);
    assert!(parse_pack_locale(Some("xx")).is_err());
    for locale in [PackLocale::ZhTw, PackLocale::ZhHk] {
        assert_eq!(
            parse_pack_locale(Some(locale.as_str())).ok(),
            locale.is_bundled().then_some(locale)
        );
    }
}

#[tauri::command(async)]
pub fn localize_codex(
    asar_path: String,
    locale: Option<String>,
    force_locale_override: Option<bool>,
    patch_config_toml: Option<bool>,
    override_pack_dir: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<CodexLocalizeResult> {
    let parsed_locale = parse_pack_locale(locale.as_deref())?;
    let target = state
        .coordinator
        .resolve_install_target_from_asar("codex", &PathBuf::from(&asar_path))?;
    let tx_id = workbench::next_tx_id("codex-loc");
    let options = CodexLocalizeOptions {
        locale: parsed_locale,
        override_pack_dir: override_pack_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from),
        force_locale_override: force_locale_override.unwrap_or(false),
        patch_config_toml: patch_config_toml.unwrap_or(true),
    };
    let verifier = state.coordinator.signature_verifier_for("codex");
    state
        .coordinator
        .execute_guarded_codex_localize(
            &target,
            &options,
            &tx_id,
            verifier.as_ref(),
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn disable_client_language(
    app: TargetApp,
    asar_path: String,
    process_review: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<TxJournal> {
    let probe = workbench::process_guard::OperationProbe::new(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        None,
    )?;
    state
        .coordinator
        .disable_client_language(app, std::path::Path::new(&asar_path), probe.probe())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn restore_codex_localization(
    asar_path: String,
    state: State<'_, AppState>,
) -> IpcResult<CodexRestoreResult> {
    let target = state
        .coordinator
        .resolve_install_target_from_asar("codex", &PathBuf::from(&asar_path))?;
    let tx_id = workbench::next_tx_id("codex-rst");
    let verifier = state.coordinator.signature_verifier_for("codex");
    state
        .coordinator
        .execute_guarded_codex_restore(
            &target,
            &tx_id,
            verifier.as_ref(),
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn resolve_codex_locale_conflict(
    install_root: String,
    resolution_note: String,
    state: State<'_, AppState>,
) -> IpcResult<AuditRecord> {
    state
        .coordinator
        .resolve_codex_locale_conflict(&PathBuf::from(&install_root), &resolution_note)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn discover_pending_transactions(
    install_root: String,
    state: State<'_, AppState>,
) -> IpcResult<Vec<TxJournal>> {
    state
        .coordinator
        .discover_pending(&PathBuf::from(&install_root))
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn recover_pending_transaction(
    app: String,
    install_root: String,
    tx_id: String,
    state: State<'_, AppState>,
) -> IpcResult<RecoveryOutcome> {
    state
        .coordinator
        .recover_pending(
            &app,
            &PathBuf::from(&install_root),
            &tx_id,
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn resolve_blocked_transaction(
    install_root: String,
    tx_id: String,
    resolution_note: String,
    state: State<'_, AppState>,
) -> IpcResult<TxJournal> {
    state
        .coordinator
        .resolve_blocked_manually(&PathBuf::from(&install_root), &tx_id, &resolution_note)
        .map_err(Into::into)
}

// Resolve saved credentials only for the exact client, profile and original URL.
// A manual key and a saved credential are mutually exclusive.
fn verification_key(
    api_key: String,
    client: Option<ConnectionClient>,
    profile: (Option<String>, Option<String>),
    base_url: &str,
    gemini: bool,
    state: &AppState,
    connections: &ConnectionIpcState,
) -> IpcResult<String> {
    match (client, profile) {
        (None, (None, None)) => Ok(api_key),
        (Some(client), (Some(id), Some(revision))) if api_key.is_empty() => state
            .coordinator
            .connection_profile_key(
                client,
                &id,
                base_url,
                Some((&revision, gemini)),
                &connections.flavor.endpoint_policy(),
                connections.vault.as_ref(),
            )
            .map(|key| key.as_str().to_owned())
            .map_err(public_error),
        _ => Err(WorkbenchError::precondition("请重新选择配置或手动填写密钥。").into()),
    }
}

#[tauri::command]
#[allow(
    clippy::too_many_arguments,
    reason = "Preserve the flat IPC arguments and injected Tauri state"
)]
pub async fn verify_endpoint_models(
    base_url: String,
    api_key: String,
    protocol: String,
    allow_same_origin_redirects: Option<bool>,
    profile_client: Option<ConnectionClient>,
    profile_id: Option<String>,
    profile_revision: Option<String>,
    connections: State<'_, ConnectionIpcState>,
    state: State<'_, AppState>,
) -> IpcResult<ModelsCheckReport> {
    let api_key = verification_key(
        api_key,
        profile_client,
        (profile_id, profile_revision),
        &base_url,
        protocol == "gemini",
        &state,
        &connections,
    )?;
    workbench::verification::verify_endpoint_models_with_redirects(
        base_url,
        api_key,
        protocol,
        allow_same_origin_redirects.unwrap_or(false),
        profile_client,
        &state.coordinator,
    )
    .await
    .map_err(Into::into)
}

pub struct VerificationInput(workbench::VerificationSelection);

impl<'de> serde::Deserialize<'de> for VerificationInput {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        <workbench::VerificationSelection as serde::Deserialize>::deserialize(input)
            .map(Self)
            .map_err(|_| serde::de::Error::custom("核验选项格式无效"))
    }
}

#[tauri::command]
pub fn estimate_model_verification(
    selection: VerificationInput,
) -> IpcResult<workbench::VerificationEstimate> {
    workbench::verification::estimate_model_verification(&selection.0).map_err(Into::into)
}

#[tauri::command]
#[allow(
    clippy::too_many_arguments,
    reason = "Preserve the flat IPC arguments and injected Tauri state"
)]
pub async fn run_model_verification(
    selection: VerificationInput,
    api_key: String,
    baseline_api_key: Option<String>,
    plan_id: String,
    profile_client: Option<ConnectionClient>,
    profile_id: Option<String>,
    profile_revision: Option<String>,
    connections: State<'_, ConnectionIpcState>,
    state: State<'_, AppState>,
) -> IpcResult<workbench::VerificationEvidence> {
    let api_key = verification_key(
        api_key,
        profile_client,
        (profile_id, profile_revision),
        &selection.0.base_url,
        selection.0.protocol == workbench::ApiProtocol::Gemini,
        &state,
        &connections,
    )?;
    workbench::verification::run_model_verification(
        selection.0,
        api_key,
        baseline_api_key,
        plan_id,
        profile_client,
        &state.coordinator,
    )
    .await
    .map_err(Into::into)
}

#[tauri::command(async)]
pub fn get_audit_logs(
    privacy_mode: Option<bool>,
    state: State<'_, AppState>,
) -> IpcResult<Vec<AuditRecord>> {
    state
        .coordinator
        .audit_store
        .list_with_privacy(privacy_mode.unwrap_or(false))
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn export_audit_logs(privacy_mode: bool, state: State<'_, AppState>) -> IpcResult<String> {
    state
        .coordinator
        .audit_store
        .export_json(privacy_mode)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn save_scan_summary(state: State<'_, AppState>) -> IpcResult<()> {
    workbench::scan::save_scan_summary(&state.coordinator).map_err(Into::into)
}

#[tauri::command(async)]
pub fn clear_audit_logs(state: State<'_, AppState>) -> IpcResult<u64> {
    state
        .coordinator
        .clear_settled_audit()
        .map(|count| count as u64)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn check_app_processes(app: String) -> ProcessCheckReport {
    run_process_check(&app)
}

#[tauri::command(async)]
pub fn review_linux_process_exit<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    app: String,
    install_root: String,
    ticket: Option<String>,
    cleanup_plan: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<Option<String>> {
    require_import_window(&webview)?;
    #[cfg(target_os = "linux")]
    {
        if let Some(plan) = cleanup_plan {
            if !install_root.is_empty() {
                return Err(WorkbenchError::precondition("清理范围已变化，请重新预览。").into());
            }
            return workbench::process_guard::review_linux_cleanup(&app, ticket.as_deref(), &plan)
                .map_err(Into::into);
        }
        if install_root.is_empty() {
            return workbench::process_guard::review_linux_exit(&app, None, ticket.as_deref())
                .map_err(Into::into);
        }
        let _selected = state.coordinator.hold_selection(&app)?;
        let root = state
            .coordinator
            .require_active_root(&app, std::path::Path::new(&install_root))?;
        workbench::process_guard::review_linux_exit(&app, Some(&root.path), ticket.as_deref())
            .map_err(Into::into)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, install_root, ticket, cleanup_plan, state);
        Err(WorkbenchError::precondition("此选项仅适用于 Linux 桌面。").into())
    }
}

#[tauri::command]
pub async fn configure_linux_vault<R: tauri::Runtime>(
    action: String,
    webview: tauri::Webview<R>,
) -> IpcResult<String> {
    require_import_window(&webview)?;
    if !matches!(action.as_str(), "status" | "unlock" | "enableLocal") {
        return Err(WorkbenchError::precondition("不支持的凭据库操作。").into());
    }
    #[cfg(target_os = "linux")]
    {
        tauri::async_runtime::spawn_blocking(move || workbench::configure_linux_store(&action))
            .await
            .map_err(|_| WorkbenchError::precondition("无法完成凭据库请求。"))?
            .map_err(|e| WorkbenchError::from(e).into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = action;
        Err(WorkbenchError::precondition("此选项仅适用于 Linux 桌面。").into())
    }
}

#[tauri::command(async)]
pub fn close_app_processes(
    app: String,
    install_root: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<CloseAppProcessesReport> {
    let root = install_root
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    state
        .coordinator
        .close_app_processes(&app, root.as_deref(), state.process_probe.as_ref())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn get_localization_terms(
    app: TargetApp,
    locale: Option<String>,
) -> IpcResult<Vec<LocalizationTerm>> {
    workbench::queries::get_localization_terms(app, parse_pack_locale(locale.as_deref())?)
        .map_err(Into::into)
}

#[tauri::command]
pub fn get_builtin_pack_summaries() -> IpcResult<Vec<PackSummary>> {
    workbench::queries::get_builtin_pack_summaries().map_err(Into::into)
}

#[tauri::command(async)]
pub fn get_active_pack_summaries(state: State<'_, AppState>) -> IpcResult<Vec<PackSummary>> {
    state
        .coordinator
        .get_active_pack_summaries()
        .map_err(Into::into)
}

#[tauri::command]
pub async fn sync_remote_i18n_packs(
    manifest_url: String,
    expected_manifest_sha256: Option<String>,
    mirror_prefix: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<RemotePackSyncReport> {
    state
        .coordinator
        .sync_remote_i18n_packs_with_options(
            &manifest_url,
            expected_manifest_sha256.as_deref(),
            mirror_prefix.as_deref(),
        )
        .await
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn clear_override_i18n_packs(
    state: State<'_, AppState>,
) -> IpcResult<ClearOverridePacksReport> {
    state
        .coordinator
        .clear_override_i18n_packs()
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn list_managed_installations(
    state: State<'_, AppState>,
) -> IpcResult<Vec<ManagedInstallRecord>> {
    state
        .coordinator
        .list_managed_installations()
        .map_err(Into::into)
}

#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub fn import_local_codex_archive(
    archive_path: String,
    dest_root: Option<String>,
    expected_sha256: Option<String>,
    catalog_version: Option<String>,
    expected_install_root: Option<String>,
    auto_relocalize: Option<bool>,
    defer_relocalize: Option<bool>,
    accept_unverified_upgrade: Option<bool>,
    locale: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<CodexArchiveInstallResult> {
    let _selection = state.coordinator.hold_selection("codex")?;
    state
        .coordinator
        .check_update_target("codex", expected_install_root.as_deref(), true)?;
    if let Some(expected) = expected_install_root.as_deref() {
        if dest_root.as_deref() != Some(expected) {
            return Err(WorkbenchError::precondition("便携版更新目录与当前选择不一致。").into());
        }
    }
    if accept_unverified_upgrade == Some(true)
        && !expected_sha256
            .as_deref()
            .is_some_and(|sha| workbench::is_sha256_hex(sha.trim()))
    {
        return Err(WorkbenchError::precondition(
            "确认未验证的升级前，请先填写该安装包的 SHA-256。",
        )
        .into());
    }
    let parsed_locale = parse_pack_locale(locale.as_deref())?;
    if let Some(version) = catalog_version.as_deref() {
        workbench::store_upgrade::validate_codex_catalog_version(version)?;
        if !expected_sha256
            .as_deref()
            .is_some_and(workbench::is_sha256_hex)
        {
            return Err(WorkbenchError::precondition("所选版本缺少有效的安装包 SHA-256。").into());
        }
    }
    let dest = match (
        dest_root.filter(|s| !s.trim().is_empty()),
        catalog_version.as_deref(),
    ) {
        (Some(path), _) => PathBuf::from(path),
        // Use a sibling of the legacy "codex" root. Removing or upgrading
        // that copy must not delete another selected version nested inside it.
        (None, Some(version)) => default_managed_app_dir(&format!("codex-{version}"))
            .ok_or_else(|| WorkbenchError::precondition("无法确定 Codex 版本安装目录。"))?,
        (None, None) => default_managed_app_dir("codex")
            .or_else(default_codex_portable_dir)
            .ok_or_else(|| {
                WorkbenchError::precondition(
                    "无法确定默认 Codex 便携安装目录，请手动指定目标路径。",
                )
            })?,
    };
    let options = CodexArchiveInstallOptions {
        install_id: None,
        app_version: catalog_version,
        expected_sha256: expected_sha256.filter(|s| !s.trim().is_empty()),
        auto_relocalize: auto_relocalize.unwrap_or(true),
        defer_relocalize: defer_relocalize.unwrap_or(false),
        accept_unverified_upgrade: accept_unverified_upgrade.unwrap_or(false),
        locale_options: CodexLocalizeOptions {
            locale: parsed_locale,
            ..CodexLocalizeOptions::default()
        },
    };
    let verifier = state.coordinator.signature_verifier_for("codex");
    state
        .coordinator
        .install_or_update_codex_portable_from_archive(
            &PathBuf::from(&archive_path),
            &dest,
            &options,
            verifier.as_ref(),
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn preview_uninstall_plan(
    install_id: String,
    selection: UninstallSelection,
    state: State<'_, AppState>,
) -> IpcResult<UninstallPlan> {
    state
        .coordinator
        .preview_managed_uninstall(&install_id, &selection, &[], &[])
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn execute_uninstall_plan(
    install_id: String,
    expected_plan: UninstallPlan,
    selection: UninstallSelection,
    process_review: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<UninstallExecutionReport> {
    let probe = if selection.include_l3_caches || selection.include_l4_user_data {
        workbench::process_guard::OperationProbe::cleanup(
            state.process_probe.as_ref(),
            process_review.as_deref(),
            &expected_plan.app_id,
            &format!("uninstall-{}", expected_plan.plan_digest),
        )?
    } else {
        workbench::process_guard::OperationProbe::new(
            state.process_probe.as_ref(),
            process_review.as_deref(),
            None,
        )?
    };
    state
        .coordinator
        .execute_managed_uninstall(
            &install_id,
            &expected_plan,
            &selection,
            &[],
            &[],
            probe.probe(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn preview_deep_clean(
    app: TargetApp,
    clean_selection: DeepCleanSelection,
    state: State<'_, AppState>,
) -> IpcResult<DeepCleanPlan> {
    state
        .coordinator
        .preview_deep_clean(app, &clean_selection, state.process_probe.as_ref())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn execute_deep_clean(
    app: TargetApp,
    expected_plan_digest: String,
    clean_selection: DeepCleanSelection,
    process_review: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<DeepCleanExecutionReport> {
    let probe = workbench::process_guard::OperationProbe::cleanup(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        app.as_str(),
        &format!("clean-{expected_plan_digest}"),
    )?;
    state
        .coordinator
        .execute_deep_clean(app, &expected_plan_digest, &clean_selection, probe.probe())
        .map_err(Into::into)
}

#[tauri::command]
pub async fn download_catalog_artifact(
    catalog: String,
    manifest_sha256: String,
    app_id: String,
    version: String,
    platform: String,
    state: State<'_, AppState>,
) -> IpcResult<PathBuf> {
    state
        .coordinator
        .download_catalog_artifact(&catalog, &manifest_sha256, &app_id, &version, &platform)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn fetch_catalog_manifest(
    manifest_url: String,
    expected_manifest_sha256: Option<String>,
    mirror_prefix: Option<String>,
    runtime_only: Option<bool>,
    state: State<'_, AppState>,
) -> IpcResult<FetchedCatalogManifest> {
    state
        .coordinator
        .fetch_catalog_for_request(
            &manifest_url,
            expected_manifest_sha256.as_deref(),
            mirror_prefix.as_deref(),
            !runtime_only.unwrap_or(false),
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn download_and_stage_catalog_artifact(
    catalog: String,
    manifest_sha256: String,
    app_id: String,
    version: String,
    platform: String,
    selected_source_url: Option<String>,
    mirror_prefix: Option<String>,
    export_to_downloads: Option<bool>,
    automatic_routes: Option<bool>,
    resume_mirrors: Option<Vec<String>>,
    state: State<'_, AppState>,
    desktop: State<'_, PortalDesktop>,
) -> IpcResult<CatalogDownloadResult> {
    let downloads_dir = if export_to_downloads.unwrap_or(true) {
        desktop.downloads_dir()
    } else {
        None
    };
    state
        .coordinator
        .download_and_stage_with_routes(
            &catalog,
            &manifest_sha256,
            &app_id,
            &version,
            &platform,
            selected_source_url.as_deref(),
            mirror_prefix.as_deref(),
            downloads_dir,
            Some((
                automatic_routes.unwrap_or(false),
                resume_mirrors.as_deref().unwrap_or_default(),
            )),
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub fn reveal_downloaded_artifact(
    file_name: String,
    expected_sha256: String,
    desktop: State<'_, PortalDesktop>,
) -> IpcResult<()> {
    desktop.reveal_in_downloads(&file_name, &expected_sha256)
}

#[tauri::command(async)]
pub fn list_cached_catalog_artifacts(
    codex_store_candidate_sha256: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<Vec<CachedCatalogArtifact>> {
    state
        .coordinator
        .list_cached_catalog_artifacts(codex_store_candidate_sha256.as_deref())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn preview_catalog_replacement<R: tauri::Runtime>(
    request: ReplacementRequest,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<ReplacementPreview> {
    require_import_window(&webview)?;
    state
        .coordinator
        .preview_catalog_replacement(request, state.process_probe.as_ref())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn confirm_catalog_replacement<R: tauri::Runtime>(
    confirmation: String,
    confirmed: bool,
    accept_data_risk: bool,
    confirm_l1: bool,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
    desktop: State<'_, PortalDesktop>,
) -> IpcResult<ReplacementStatus> {
    require_import_window(&webview)?;
    desktop.confirm_catalog_replacement(
        &state,
        &confirmation,
        confirmed,
        accept_data_risk,
        confirm_l1,
    )
}

#[tauri::command(async)]
pub fn discard_catalog_replacement<R: tauri::Runtime>(
    confirmation: String,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<bool> {
    require_import_window(&webview)?;
    state
        .coordinator
        .discard_catalog_replacement(&confirmation)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn get_catalog_replacement<R: tauri::Runtime>(
    app: TargetApp,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<Option<ReplacementStatus>> {
    require_import_window(&webview)?;
    state
        .coordinator
        .get_catalog_replacement(app)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn confirm_replacement_health<R: tauri::Runtime>(
    app: TargetApp,
    install_root: String,
    confirmation: String,
    confirmed: bool,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<bool> {
    require_import_window(&webview)?;
    state
        .coordinator
        .confirm_replacement_health(
            app,
            std::path::Path::new(&install_root),
            &confirmation,
            confirmed,
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn abandon_catalog_replacement<R: tauri::Runtime>(
    app: TargetApp,
    confirmation: String,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<bool> {
    require_import_window(&webview)?;
    state
        .coordinator
        .abandon_catalog_replacement(app, &confirmation)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn list_downgrade_snapshots<R: tauri::Runtime>(
    app: TargetApp,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<Vec<DowngradeSnapshot>> {
    require_import_window(&webview)?;
    state
        .coordinator
        .list_downgrade_snapshots(app)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn delete_downgrade_snapshot<R: tauri::Runtime>(
    app: TargetApp,
    snapshot_id: String,
    confirmed: bool,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<()> {
    require_import_window(&webview)?;
    state
        .coordinator
        .delete_downgrade_snapshot(app, &snapshot_id, confirmed)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn preview_downgrade_restore<R: tauri::Runtime>(
    app: TargetApp,
    snapshot_id: String,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<DowngradeSnapshotPreview> {
    require_import_window(&webview)?;
    state
        .coordinator
        .preview_downgrade_restore(app, &snapshot_id, state.process_probe.as_ref())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn restore_downgrade_snapshot<R: tauri::Runtime>(
    app: TargetApp,
    snapshot_id: String,
    confirmation: String,
    confirmed: bool,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<DowngradeSnapshot> {
    require_import_window(&webview)?;
    state
        .coordinator
        .restore_downgrade_snapshot(
            app,
            &snapshot_id,
            &confirmation,
            confirmed,
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn launch_verified_installer(
    app_id: String,
    file_name: String,
    expected_sha256: String,
    expected_install_root: Option<String>,
    process_review: Option<String>,
    state: State<'_, AppState>,
    desktop: State<'_, PortalDesktop>,
) -> IpcResult<VerifiedInstallerLaunchResult> {
    let probe = workbench::process_guard::OperationProbe::new(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        None,
    )?;
    let _selection = state.coordinator.hold_selection(&app_id)?;
    state
        .coordinator
        .check_update_target(&app_id, expected_install_root.as_deref(), false)?;
    let result = desktop.launch_verified_installer(
        &state,
        &app_id,
        &file_name,
        &expected_sha256,
        probe.probe(),
    )?;
    state
        .coordinator
        .record_verified_installer_launch(&result)?;
    Ok(result)
}

#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub fn upgrade_codex_msix_store(
    archive_path: Option<String>,
    expected_sha256: Option<String>,
    catalog_version: Option<String>,
    store_product_id: Option<String>,
    sync_portable_if_present: Option<bool>,
    auto_relocalize: Option<bool>,
    accept_unverified_upgrade: Option<bool>,
    open_store_on_fallback: Option<bool>,
    expected_install_root: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<CodexStoreUpgradeResult> {
    let _selection = state.coordinator.hold_selection("codex")?;
    state
        .coordinator
        .check_update_target("codex", expected_install_root.as_deref(), false)?;
    // Preserve the IPC envelope for existing callers, but a selected MSIX
    // must never trigger a different installer or modify a portable copy.
    let _ = (
        sync_portable_if_present,
        auto_relocalize,
        accept_unverified_upgrade,
        open_store_on_fallback,
    );
    let options = CodexStoreUpgradeOptions {
        archive_path: archive_path
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        expected_sha256: expected_sha256
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        catalog_version: catalog_version
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        store_product_id: store_product_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    };
    state
        .coordinator
        .upgrade_codex_msix_store(&options, state.process_probe.as_ref())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn catalog_partial_bytes(
    sha256: String,
    clear_at: Option<u64>,
    state: State<'_, AppState>,
) -> IpcResult<u64> {
    state
        .coordinator
        .catalog_partial_bytes(&sha256, clear_at)
        .map_err(Into::into)
}

#[tauri::command]
pub fn control_catalog_download(
    operation_id: String,
    action: String,
    revision: u64,
    state: State<'_, AppState>,
) -> bool {
    state
        .coordinator
        .operation_tracker
        .control_download(&operation_id, &action, revision)
}

#[tauri::command]
pub fn cancel_operation(
    operation_id: String,
    state: State<'_, AppState>,
) -> workbench::CancelOutcome {
    state.coordinator.operation_tracker.cancel(&operation_id)
}

#[tauri::command]
pub fn get_operation_snapshot(state: State<'_, AppState>) -> ActiveOperationSnapshot {
    state.coordinator.operation_snapshot().for_display()
}

#[tauri::command(async)]
pub fn launch_codex_portable(
    install_root: String,
    state: State<'_, AppState>,
) -> IpcResult<CodexPortableLaunchSpec> {
    state
        .coordinator
        .launch_codex_portable(&PathBuf::from(&install_root))
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn launch_desktop_app(
    app: String,
    install_root: String,
    state: State<'_, AppState>,
) -> IpcResult<LaunchDesktopAppReport> {
    state
        .coordinator
        .launch_desktop_app(&app, &PathBuf::from(&install_root))
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn localize_claude(
    asar_path: String,
    locale: Option<String>,
    override_pack_dir: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<ClaudeLocalizeResult> {
    let parsed_locale = parse_pack_locale(locale.as_deref())?;
    let target = state
        .coordinator
        .resolve_install_target_from_asar("claude", &PathBuf::from(&asar_path))?;
    let tx_id = workbench::next_tx_id("claude-loc");
    let options = ClaudeLocalizeOptions {
        locale: parsed_locale,
        override_pack_dir: override_pack_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from),
    };
    let verifier = state.coordinator.signature_verifier_for("claude");
    state
        .coordinator
        .execute_guarded_claude_localize(
            &target,
            &options,
            &tx_id,
            verifier.as_ref(),
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn restore_claude_localization(
    asar_path: String,
    state: State<'_, AppState>,
) -> IpcResult<TxJournal> {
    let target = state
        .coordinator
        .resolve_install_target_from_asar("claude", &PathBuf::from(&asar_path))?;
    let tx_id = workbench::next_tx_id("claude-rst");
    let verifier = state.coordinator.signature_verifier_for("claude");
    state
        .coordinator
        .execute_guarded_claude_restore(
            &target,
            &tx_id,
            verifier.as_ref(),
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn localize_antigravity(
    asar_path: String,
    locale: Option<String>,
    brand_title_mode: Option<BrandTitleMode>,
    clear_caches: Option<bool>,
    override_pack_dir: Option<String>,
    process_review: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<AntigravityLocalizeResult> {
    let probe = workbench::process_guard::OperationProbe::new(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        None,
    )?;
    let parsed_locale = parse_pack_locale(locale.as_deref())?;
    let target = state
        .coordinator
        .resolve_install_target_from_asar("antigravity", &PathBuf::from(&asar_path))?;
    let tx_id = workbench::next_tx_id("ag-loc");
    let options = AntigravityLocalizeOptions {
        locale: parsed_locale,
        brand_title_mode: brand_title_mode.unwrap_or(BrandTitleMode::English),
        override_pack_dir: override_pack_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from),
        clear_caches: clear_caches.unwrap_or(true),
        cache_data_roots: None,
    };
    let verifier = state.coordinator.signature_verifier_for("antigravity");
    state
        .coordinator
        .execute_guarded_antigravity_localize(
            &target,
            &options,
            &tx_id,
            verifier.as_ref(),
            probe.probe(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn restore_antigravity_localization(
    asar_path: String,
    clear_caches: Option<bool>,
    process_review: Option<String>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<AntigravityRestoreResult> {
    let probe = workbench::process_guard::OperationProbe::new(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        None,
    )?;
    let target = state
        .coordinator
        .resolve_install_target_from_asar("antigravity", &PathBuf::from(&asar_path))?;
    let tx_id = workbench::next_tx_id("ag-rst");
    let verifier = state.coordinator.signature_verifier_for("antigravity");
    state
        .coordinator
        .execute_antigravity_restore_with_gateway(
            &target,
            &tx_id,
            (clear_caches == Some(false)).then(Vec::new),
            verifier.as_ref(),
            probe.probe(),
            Some((
                &connections.flavor.endpoint_policy(),
                connections.vault.as_ref(),
            )),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn get_config_health(state: State<'_, AppState>) -> ConfigHealthReport {
    workbench::inspect_config_health(&state.coordinator)
}

#[tauri::command(async)]
pub fn collect_diagnostics(state: State<'_, AppState>) -> IpcResult<String> {
    workbench::export_diagnostics_json(&state.coordinator)
        .map_err(WorkbenchError::unknown)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn open_brand_support_link(
    id: String,
    desktop: State<'_, PortalDesktop>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<()> {
    desktop.open_website(&portal::support_url(&connections.flavor, &id)?)
}

#[tauri::command(async)]
pub fn open_repository_url(desktop: State<'_, PortalDesktop>) -> IpcResult<()> {
    let url = url::Url::parse(env!("CARGO_PKG_REPOSITORY"))
        .map_err(|_| WorkbenchError::precondition("仓库地址配置无效。"))?;
    desktop.open_website(&url)
}

#[tauri::command(async)]
pub fn get_manager_version(state: State<'_, AppState>) -> IpcResult<workbench::ManagerVersionInfo> {
    Ok(state
        .coordinator
        .manager_version_info(env!("CARGO_PKG_VERSION")))
}

#[tauri::command]
pub async fn check_manager_update(
    update_url: Option<String>,
    mirror_prefix: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<workbench::ManagerUpdateCheckReport> {
    state
        .coordinator
        .check_manager_update(
            env!("CARGO_PKG_VERSION"),
            update_url.as_deref(),
            mirror_prefix.as_deref(),
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn download_manager_update(
    download_url: String,
    file_name: String,
    expected_size_bytes: u64,
    expected_sha256: String,
    mirror_prefix: Option<String>,
    state: State<'_, AppState>,
    desktop: State<'_, PortalDesktop>,
) -> IpcResult<workbench::ManagerUpdateDownloadResult> {
    let downloads_dir = desktop
        .downloads_dir()
        .ok_or_else(|| WorkbenchError::precondition("无法定位系统下载目录。"))?;
    state
        .coordinator
        .download_manager_update(
            &download_url,
            &file_name,
            expected_size_bytes,
            &expected_sha256,
            mirror_prefix.as_deref(),
            downloads_dir,
        )
        .await
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn launch_manager_installer<R: tauri::Runtime>(
    file_name: String,
    expected_sha256: String,
    state: State<'_, AppState>,
    webview: tauri::Webview<R>,
) -> IpcResult<String> {
    use tauri::Manager;
    let mode = state.coordinator.launch_manager_installer(
        &file_name,
        &expected_sha256,
        PortalDesktop::launch_manager_installer,
    )?;
    webview.app_handle().exit(0);
    Ok(mode)
}

#[tauri::command(async)]
pub fn open_manager_release_url<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    url: Option<String>,
    state: State<'_, AppState>,
    desktop: State<'_, PortalDesktop>,
) -> IpcResult<()> {
    require_import_window(&webview)?;
    let parsed = state.coordinator.manager_release_page(url.as_deref())?;
    desktop.open_website(&parsed)
}

pub(crate) async fn read_portal_account<R: tauri::Runtime>(
    client: PortalClient,
    intent: Read,
    app: &tauri::AppHandle<R>,
    connections: &ConnectionIpcState,
) -> IpcResult<PortalAccountStatus> {
    use tauri::Manager;
    portal::enabled_portal(&connections.flavor, client)
        .filter(|p| p.status_enabled)
        .ok_or_else(portal::unavailable)?;
    Ok(connections
        .account
        .read(client, intent, || {
            let app = app.clone();
            async move {
                tauri::async_runtime::spawn_blocking(move || {
                    let target = client.status_connection();
                    let services = app.state::<ConnectionIpcState>();
                    let policy = &services.account.policy;
                    let urls: Vec<_> = policy
                        .balance
                        .iter()
                        .map(|balance| balance.endpoint.url.as_str())
                        .chain(policy.validation.iter().map(|probe| probe.url.as_str()))
                        .collect();
                    app.state::<AppState>()
                        .coordinator
                        .portal_probe_context(
                            target,
                            &services.flavor.endpoint_policy(),
                            services.vault.as_ref(),
                            &urls,
                        )
                        .unwrap_or(workbench::PortalProbeContext::Unavailable)
                })
                .await
                .unwrap_or(workbench::PortalProbeContext::Unavailable)
            }
        })
        .await)
}

#[tauri::command(async)]
pub fn get_privacy_mode(privacy: State<'_, workbench::PrivacyMode>) -> IpcResult<bool> {
    privacy.read().map_err(Into::into)
}

#[tauri::command(async)]
pub fn set_privacy_mode(
    privacy_mode: bool,
    privacy: State<'_, workbench::PrivacyMode>,
) -> IpcResult<()> {
    privacy.set(privacy_mode).map_err(Into::into)
}

#[tauri::command]
pub async fn get_client_portal_status<R: tauri::Runtime>(
    client: PortalClient,
    refresh: bool,
    webview: tauri::Webview<R>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<PortalAccountStatus> {
    let intent = if refresh {
        Read::WorkbenchRefresh
    } else {
        Read::Workbench
    };
    use tauri::Manager;
    read_portal_account(client, intent, webview.app_handle(), &connections).await
}

#[tauri::command]
pub async fn activate_client_portal_action<R: tauri::Runtime>(
    client: PortalClient,
    action_id: String,
    webview: tauri::Webview<R>,
    desktop: State<'_, PortalDesktop>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<()> {
    use tauri::Manager;
    if action_id == "homepage" {
        let home = connections
            .account
            .policy
            .homepage
            .as_ref()
            .ok_or_else(portal::unavailable)?;
        let status =
            read_portal_account(client, Read::Cached, webview.app_handle(), &connections).await?;
        if status.mode != PortalAccountMode::InvalidKey {
            return Err(portal::unavailable());
        }
        return desktop.open_website(&portal::account_website(
            &connections.flavor,
            client,
            &home.url,
        )?);
    }
    match portal::destination(&connections.flavor, client, &action_id)? {
        Destination::Website(url) => desktop.open_website(&url),
        Destination::SwitchPreview(link) => {
            connections.receive_connection_link(&link);
            crate::protocol_activation::wake_main(webview.app_handle());
            Ok(())
        }
    }
}

#[tauri::command(async)]
pub fn export_client_portal_package(
    client: PortalClient,
    presentation: Option<PortalPresentation>,
    desktop: State<'_, PortalDesktop>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<String> {
    portal::export(&desktop, &connections.flavor, client, presentation)
}

#[tauri::command(async)]
pub fn install_antigravity_app_plugin(
    desktop: State<'_, PortalDesktop>,
    connections: State<'_, ConnectionIpcState>,
    state: State<'_, AppState>,
) -> IpcResult<AntigravityAppPluginInstallResult> {
    portal::install_antigravity_app_plugin(&desktop, &connections.flavor, &state.coordinator)
}

#[tauri::command]
pub fn get_build_flavor(connections: State<'_, ConnectionIpcState>) -> IpcResult<BuildFlavor> {
    Ok(connections.flavor.clone())
}

#[tauri::command(async)]
pub fn get_connection_status(
    client: ConnectionClient,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<ConnectionStatus> {
    // Let Tauri's multi-thread runtime schedule other tasks during file-lock
    // contention or a synchronous system vault read.
    tokio::task::block_in_place(|| {
        state
            .coordinator
            .connection_status_with_services(
                client,
                &connections.flavor.endpoint_policy(),
                connections.vault.as_ref(),
            )
            .map_err(public_error)
    })
}

#[derive(serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct StagedProviderPreview {
    pub confirmation: String,
    pub provider_host: Option<String>,
}

#[tauri::command(async)]
pub fn list_connection_profiles(
    client: ConnectionClient,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<Vec<SavedConnectionProfile>> {
    tokio::task::block_in_place(|| {
        state
            .coordinator
            .list_connection_profiles(
                client,
                &connections.flavor.endpoint_policy(),
                connections.vault.as_ref(),
            )
            .map_err(public_error)
    })
}

/// Query once per native identity, then only on an explicit refresh.
/// Never accept a URL or credential from the renderer.
#[tauri::command]
pub async fn query_profile_balance(
    client: PortalClient,
    profile_id: String,
    force_refresh: Option<bool>,
    privacy: State<'_, workbench::PrivacyMode>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<Option<ProfileAmount>> {
    let snapshot = read_profile_balance(
        client,
        ProfileBalanceRead::Workbench {
            profile_id: &profile_id,
            manual: force_refresh.unwrap_or(false),
        },
        &privacy,
        &state,
        &connections,
    )
    .await?;
    Ok(snapshot.and_then(|(_, amount)| amount))
}

/// CLI helpers manage their own refresh policy and always need a fresh snapshot.
pub(crate) async fn profile_balance_snapshot(
    client: PortalClient,
    reason: &str,
    privacy: &workbench::PrivacyMode,
    state: &AppState,
    connections: &ConnectionIpcState,
) -> IpcResult<Option<(String, Option<ProfileAmount>)>> {
    read_profile_balance(
        client,
        ProfileBalanceRead::Plugin { reason },
        privacy,
        state,
        connections,
    )
    .await
}

enum ProfileBalanceRead<'a> {
    Workbench { profile_id: &'a str, manual: bool },
    Plugin { reason: &'a str },
}

/// Native callers may keep a previous amount only for the same validated identity.
/// A transient failure preserves the identity. Access denial or a switch discards both.
async fn read_profile_balance(
    client: PortalClient,
    read: ProfileBalanceRead<'_>,
    privacy: &workbench::PrivacyMode,
    state: &AppState,
    connections: &ConnectionIpcState,
) -> IpcResult<Option<(String, Option<ProfileAmount>)>> {
    portal::enabled_portal(&connections.flavor, client).ok_or_else(portal::unavailable)?;
    let account = &connections.account;
    let Some(balance) = &account.policy.balance else {
        return Ok(None);
    };
    let policy = connections.flavor.endpoint_policy();
    let endpoint = &balance.endpoint.url;
    let target = client.status_connection();
    let vault = connections.vault.as_ref();
    let resolve = |profile_id: Option<&str>| {
        tokio::task::block_in_place(|| {
            if privacy.read().ok()? {
                return None;
            }
            let credential = state
                .coordinator
                .profile_balance_credential(target, profile_id, endpoint, &policy, vault)
                .ok()??;
            // Consent can change while a competing reader holds the home lock.
            (!privacy.read().ok()?).then_some(credential)
        })
    };
    let reason = match read {
        ProfileBalanceRead::Workbench { profile_id, manual } => {
            return Ok(account
                .saved_profile_balance(endpoint, manual, || resolve(Some(profile_id)))
                .await);
        }
        ProfileBalanceRead::Plugin { reason } => reason,
    };
    let Some(credential) = resolve(None) else {
        return Ok(None);
    };
    let identity = credential.identity().to_owned();
    let snapshot = account
        .plugin_profile_balance(
            endpoint,
            credential.key(),
            client.balance_probe(reason),
            identity,
        )
        .await;
    let Some((identity, amount)) = snapshot else {
        return Ok(None);
    };
    drop(credential);
    if resolve(None).is_some_and(|current| current.identity() == identity) {
        Ok(Some((identity, amount)))
    } else {
        Ok(None)
    }
}

#[tauri::command(async)]
pub fn delete_connection_profile(
    client: ConnectionClient,
    profile_id: String,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<()> {
    let _selection = state.coordinator.hold_selection(selection_client(client))?;
    let draft = capture_portal_draft(client, &state, &connections)?;
    state
        .coordinator
        .delete_connection_profile_with_draft(
            client,
            &profile_id,
            &connections.flavor.endpoint_policy(),
            connections.vault.as_ref(),
            draft.as_ref(),
        )
        .map(|_| ())
        .map_err(public_error)
}

fn profile_choice(request: &ConnectionRequest) -> workbench::ProfileChoice<'_> {
    workbench::ProfileChoice {
        selection: request.selection(),
        entry: request
            .profile_identity()
            .map(|identity| workbench::ProfileEntry {
                id: identity.id.as_deref(),
                name: identity.name.as_deref(),
            }),
    }
}

#[tauri::command(async)]
pub fn stage_connection_provider(
    client: ConnectionClient,
    mut selection: ConnectionRequest,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<StagedProviderPreview> {
    let _selection = state.coordinator.hold_selection(selection_client(client))?;
    let binding = state
        .coordinator
        .connection_binding(client)
        .map_err(public_error)?;
    selection
        .resolve_saved_key(
            client,
            &state.coordinator,
            &connections.flavor.endpoint_policy(),
            connections.vault.as_ref(),
        )
        .map_err(public_error)?;
    let receipt = connections.reserve(client);
    let provider_host = state
        .coordinator
        .stage_connection_provider(selection.selection(), &connections.flavor.endpoint_policy())
        .map_err(public_error)
        .inspect_err(|_| connections.preview_failed(&receipt))?;
    connections.finish(client, &receipt, selection, format!("{binding}:{receipt}"))?;
    Ok(StagedProviderPreview {
        confirmation: receipt,
        provider_host,
    })
}

#[tauri::command(async)]
pub fn save_connection_provider(
    client: ConnectionClient,
    confirmation: String,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<ConnectionStatus> {
    let (selection, bound) = connections.take(client, &confirmation)?;
    let _selection = state.coordinator.hold_selection(selection_client(client))?;
    let binding = state
        .coordinator
        .connection_binding(client)
        .map_err(public_error)?;
    if !bound.starts_with(&format!("{binding}:")) {
        return Err(WorkbenchError::precondition("配置目录或当前版本已切换，请重新保存。").into());
    }
    state
        .coordinator
        .save_connection_provider_with_services(
            client,
            profile_choice(&selection),
            &connections.flavor.endpoint_policy(),
            connections.vault.as_ref(),
        )
        .map_err(public_error)
}

/// Issue an ordinary short-lived, client-bound ticket, but authorize only
/// the selected session transfer. It cannot commit a profile or retire drafts.
#[tauri::command(async)]
pub fn preview_claude_session_repair<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<SwitchPreview> {
    require_import_window(&webview)?;
    #[cfg(not(windows))]
    {
        let _ = (state, connections);
        Err(WorkbenchError::precondition("当前系统无法核实 Claude 会话目录。").into())
    }
    #[cfg(windows)]
    {
        let client = ConnectionClient::ClaudeDesktop;
        let _selection = state.coordinator.hold_selection(selection_client(client))?;
        let receipt = connections.reserve(client);
        let binding = state
            .coordinator
            .connection_binding(client)
            .map_err(public_error)
            .inspect_err(|_| connections.preview_failed(&receipt))?;
        let mut preview = state
            .coordinator
            .preview_claude_session_repair(
                &connections.flavor.endpoint_policy(),
                connections.vault.as_ref(),
            )
            .map_err(public_error)
            .inspect_err(|_| connections.preview_failed(&receipt))?;
        let digest = std::mem::replace(&mut preview.confirmation, receipt.clone());
        connections.finish(
            client,
            &receipt,
            ConnectionRequest::session_destination(preview.to),
            format!("{binding}:session-repair:{digest}"),
        )?;
        Ok(preview)
    }
}

#[tauri::command(async)]
pub fn preview_connection_switch(
    client: ConnectionClient,
    selection: ConnectionRequest,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<SwitchPreview> {
    let receipt = connections.reserve(client);
    finish_connection_preview(client, selection, receipt, false, &state, &connections)
}

#[tauri::command]
pub fn get_pending_connection_import(
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<Option<PendingConnectionImport>> {
    Ok(connections.pending_import())
}

fn require_import_window<R: tauri::Runtime>(webview: &tauri::Webview<R>) -> IpcResult<()> {
    if webview.label() != "main" {
        return Err(WorkbenchError::precondition("请在管理器主窗口操作。").into());
    }
    Ok(())
}

#[tauri::command(async)]
pub fn discover_connection_profiles<R: tauri::Runtime>(
    client: ConnectionClient,
    source: String,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<Vec<workbench::ProviderProfile>> {
    require_import_window(&webview)?;
    let mut profiles = state
        .coordinator
        .discover_connection_profiles(client, &source)
        .map_err(public_error)?;
    profiles.retain(|profile| allow_discovered_profile(profile, client, &connections.flavor));
    Ok(profiles)
}

#[tauri::command(async)]
pub fn import_provided_profile<R: tauri::Runtime>(
    client: ConnectionClient,
    provider: CcSwitchProvider,
    api_key: ImportApiKey,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<String> {
    require_import_window(&webview)?;
    let request = crate::connections::connection_import::provided_profile(
        provider,
        client,
        api_key,
        &connections.flavor,
    )?;
    save_imported_profile(client, request, &state, &connections)
}

#[tauri::command(async)]
pub fn save_pending_connection_profile<R: tauri::Runtime>(
    import_id: String,
    key_name: Option<String>,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<String> {
    require_import_window(&webview)?;
    let (client, request) = connections.take_library_import(&import_id, key_name.as_deref())?;
    save_imported_profile(client, request, &state, &connections)
}

fn save_imported_profile(
    client: ConnectionClient,
    request: ConnectionRequest,
    state: &AppState,
    connections: &ConnectionIpcState,
) -> IpcResult<String> {
    let _selection = state.coordinator.hold_selection(selection_client(client))?;
    state
        .coordinator
        .import_provided_profile(
            client,
            request.selection(),
            request.profile_identity().and_then(|id| id.name.as_deref()),
            &connections.flavor.endpoint_policy(),
            connections.vault.as_ref(),
        )
        .map_err(public_error)
}

#[tauri::command(async)]
pub fn get_cc_switch_import_enabled<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<bool> {
    require_import_window(&webview)?;
    Ok(connections.cc_switch_enabled())
}

#[tauri::command(async)]
pub fn get_cc_switch_default_status<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<Option<bool>> {
    require_import_window(&webview)?;
    Ok(connections.cc_switch_is_default())
}

#[tauri::command(async)]
pub fn open_cc_switch_default_apps<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<()> {
    require_import_window(&webview)?;
    connections.open_cc_switch_defaults()
}

#[tauri::command(async)]
pub fn set_cc_switch_import_enabled<R: tauri::Runtime>(
    enabled: bool,
    webview: tauri::Webview<R>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<()> {
    require_import_window(&webview)?;
    connections.set_cc_switch_enabled(enabled)
}

#[tauri::command]
pub fn queue_cc_switch_import<R: tauri::Runtime>(
    provider: CcSwitchProvider,
    webview: tauri::Webview<R>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<()> {
    use tauri::Manager;
    require_import_window(&webview)?;
    connections.queue_cc_switch_import(provider)?;
    crate::protocol_activation::wake_main(webview.app_handle());
    Ok(())
}

#[tauri::command(async)]
pub fn preview_connection_import(
    import_id: String,
    api_key: Option<ImportApiKey>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<SwitchPreview> {
    let (client, receipt, selection) = connections.begin_import(&import_id, api_key)?;
    let require_visible_host = selection.is_portal_restore()
        || matches!(
            selection.selection(),
            workbench::ConnectionSelection::Provider(..)
        );
    finish_connection_preview(
        client,
        selection,
        receipt,
        require_visible_host,
        &state,
        &connections,
    )
}

#[tauri::command]
pub fn discard_connection_import(
    import_id: String,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<bool> {
    Ok(connections.discard_import(&import_id))
}

fn selection_client(client: ConnectionClient) -> &'static str {
    match client {
        ConnectionClient::ClaudeDesktop => "claude",
        ConnectionClient::ClaudeCode => "claude-code",
        ConnectionClient::Codex => "codex",
        ConnectionClient::Antigravity => "antigravity",
    }
}

fn finish_connection_preview(
    client: ConnectionClient,
    mut selection: ConnectionRequest,
    receipt: String,
    require_visible_host: bool,
    state: &AppState,
    connections: &ConnectionIpcState,
) -> IpcResult<SwitchPreview> {
    let _selection = state
        .coordinator
        .hold_selection(selection_client(client))
        .inspect_err(|_| connections.preview_failed(&receipt))?;
    let binding = state
        .coordinator
        .connection_binding(client)
        .map_err(public_error)
        .inspect_err(|_| connections.preview_failed(&receipt))?;
    selection
        .resolve_saved_key(
            client,
            &state.coordinator,
            &connections.flavor.endpoint_policy(),
            connections.vault.as_ref(),
        )
        .map_err(public_error)
        .inspect_err(|_| connections.preview_failed(&receipt))?;
    let result = state
        .coordinator
        .preview_connection_with_services(
            client,
            selection.selection(),
            &connections.flavor.endpoint_policy(),
            connections.vault.as_ref(),
        )
        .map_err(public_error)
        .and_then(|preview| {
            if selection.is_portal_restore() && preview.from != ConnectionSlot::Official {
                return Err(WorkbenchError::precondition(
                    "此入口只适用于从官方订阅切回已保存的线路。",
                )
                .into());
            }
            if require_visible_host && preview.provider_host.is_none() {
                return Err(
                    WorkbenchError::precondition("无法安全显示导入目标主机，请核对来源。").into(),
                );
            }
            Ok(preview)
        });
    let mut preview = result.inspect_err(|_| connections.preview_failed(&receipt))?;
    let digest = std::mem::replace(&mut preview.confirmation, receipt.clone());
    connections.finish(client, &receipt, selection, format!("{binding}:{digest}"))?;
    Ok(preview)
}

#[tauri::command]
pub async fn verify_connection_preview(
    client: ConnectionClient,
    confirmation: String,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<ModelsCheckReport> {
    let (base_url, api_key, protocol) =
        connections.peek_provider_verification(client, &confirmation)?;
    workbench::verification::verify_endpoint_models_with_redirects(
        base_url,
        api_key.as_str().to_owned(),
        protocol.to_owned(),
        false,
        Some(client),
        &state.coordinator,
    )
    .await
    .map_err(Into::into)
}

fn capture_portal_draft<'a>(
    client: ConnectionClient,
    state: &'a AppState,
    services: &ConnectionIpcState,
) -> IpcResult<Option<workbench::coordinator::PortalDraft<'a>>> {
    let desktop = match client {
        ConnectionClient::Codex => Some(PortalClient::Codex),
        ConnectionClient::ClaudeDesktop => Some(PortalClient::Claude),
        ConnectionClient::Antigravity => Some(PortalClient::Antigravity),
        ConnectionClient::ClaudeCode => None,
    };
    let vault = services.vault.as_ref();
    Ok(
        if cfg!(windows)
            && desktop.is_some_and(|app| portal::enabled_portal(&services.flavor, app).is_some())
        {
            let policy = &services.account.policy;
            let balance = policy.balance.as_ref().map(|b| b.endpoint.url.as_str());
            let check = workbench::coordinator::portal_draft_endpoint(
                balance,
                policy.validation.as_ref().map(|v| v.url.as_str()),
            );
            state.coordinator.portal_draft_before_switch(
                client,
                check,
                &services.flavor.endpoint_policy(),
                vault,
            )?
        } else {
            None
        },
    )
}

fn switch_and_retire_draft<T>(
    client: ConnectionClient,
    state: &AppState,
    services: &ConnectionIpcState,
    apply: impl FnOnce() -> Result<(T, bool), WorkbenchError>,
) -> IpcResult<T> {
    let draft = capture_portal_draft(client, state, services)?;
    let (slot, committed) = apply().map_err(public_error)?;
    if let Some(pending) = draft.filter(|_| committed) {
        pending.retire(services.vault.as_ref()).map_err(|_| {
            WorkbenchError::precondition(
                "线路已切换，旧门户草稿尚未清除。请在客户端检查并丢弃旧草稿。",
            )
        })?;
    }
    Ok(slot)
}

#[tauri::command(async)]
pub fn confirm_connection_switch(
    client: ConnectionClient,
    confirmation: String,
    process_review: Option<String>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<ConnectionSlot> {
    let (receipt, sessions) = match confirmation.split_once('.') {
        Some((receipt, rest)) if client == ConnectionClient::ClaudeDesktop => (receipt, Some(rest)),
        _ => (confirmation.as_str(), None),
    };
    // A failed process check or a concurrent installation change must not
    // leave the key and ticket reusable after the UI has dismissed the preview.
    let (selection, mut bound) = connections.take(client, receipt)?;
    let probe = workbench::process_guard::OperationProbe::new(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        Some(selection_client(client)),
    )?;
    let _selection = state.coordinator.hold_selection(selection_client(client))?;
    if let Some(pair) = sessions {
        let (source, target) = pair
            .split_once('.')
            .filter(|(a, b)| workbench::is_sha256_hex(a) && workbench::is_sha256_hex(b))
            .ok_or_else(|| WorkbenchError::precondition("请重新选择 Claude 会话同步范围。"))?;
        bound.push_str(&format!(":{source}:{target}"));
    }
    let binding = state
        .coordinator
        .connection_binding(client)
        .map_err(public_error)?;
    let digest = bound.strip_prefix(&format!("{binding}:")).ok_or_else(|| {
        WorkbenchError::precondition("配置目录或当前版本已切换，请重新预览后再应用。")
    })?;
    #[cfg(windows)]
    if let Some(token) = digest.strip_prefix("session-repair:") {
        if client != ConnectionClient::ClaudeDesktop || sessions.is_none() {
            return Err(WorkbenchError::precondition("请重新选择 Claude 会话同步范围。").into());
        }
        return state
            .coordinator
            .confirm_claude_session_repair(
                &connections.flavor.endpoint_policy(),
                connections.vault.as_ref(),
                token,
                probe.probe(),
            )
            .map_err(public_error);
    }
    switch_and_retire_draft(client, &state, &connections, || {
        state
            .coordinator
            .confirm_connection_with_services(
                client,
                profile_choice(&selection),
                &connections.flavor.endpoint_policy(),
                digest,
                connections.vault.as_ref(),
                probe.probe(),
            )
            .map(|slot| (slot, true))
    })
}

#[tauri::command]
pub fn discard_connection_preview(
    confirmation: String,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<bool> {
    Ok(connections.discard(&confirmation))
}

#[tauri::command(async)]
pub fn recover_connection_switch(
    client: ConnectionClient,
    process_review: Option<String>,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<ConnectionSlot> {
    let probe = workbench::process_guard::OperationProbe::new(
        state.process_probe.as_ref(),
        process_review.as_deref(),
        Some(selection_client(client)),
    )?;
    let _selection = state.coordinator.hold_selection(selection_client(client))?;
    switch_and_retire_draft(client, &state, &connections, || {
        state.coordinator.recover_connection_with_commit(
            client,
            &connections.flavor.endpoint_policy(),
            connections.vault.as_ref(),
            probe.probe(),
        )
    })
}

#[tauri::command(async)]
pub async fn prepare_claude_runtime(
    request: workbench::ClaudeRuntimeRequest,
    state: State<'_, AppState>,
    desktop: State<'_, PortalDesktop>,
) -> IpcResult<workbench::ClaudeRuntimeStatus> {
    state
        .coordinator
        .prepare_claude_runtime(request, desktop.downloads_dir())
        .await
        .map_err(Into::into)
}

/// The original command keeps its v1 envelope. New clients bind a
/// reviewed Store source package to the selected portable destination.
#[tauri::command(async)]
pub fn sync_claude_portable_release<R: tauri::Runtime>(
    expected_version: String,
    expected_package_version: String,
    expected_install_root: String,
    confirm_package_revision: bool,
    webview: tauri::Webview<R>,
    state: State<'_, AppState>,
) -> IpcResult<String> {
    require_import_window(&webview)?;
    let coordinator = &state.coordinator;
    let _selection = coordinator.hold_selection("claude")?;
    coordinator.require_active_root("claude", std::path::Path::new(&expected_install_root))?;
    coordinator.check_update_target("claude", Some(&expected_install_root), true)?;
    coordinator
        .sync_claude_portable_from_store_with_package(
            &expected_version,
            Some(&expected_package_version),
            confirm_package_revision,
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn sync_claude_portable_from_store(
    expected_version: String,
    expected_install_root: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<String> {
    let _selection = state.coordinator.hold_selection("claude")?;
    state
        .coordinator
        .check_update_target("claude", expected_install_root.as_deref(), true)?;
    state
        .coordinator
        .sync_claude_portable_from_store(&expected_version, state.process_probe.as_ref())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn prepare_claude_portable_copy(
    source_root: String,
    dest_root: Option<String>,
    state: State<'_, AppState>,
) -> IpcResult<ClaudePortableCloneReport> {
    let dest = dest_root
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    state
        .coordinator
        .prepare_claude_portable_copy(
            &PathBuf::from(&source_root),
            dest.as_deref(),
            state.process_probe.as_ref(),
        )
        .map_err(Into::into)
}

fn portal_binary(
    state: &AppState,
    app: &str,
    asar: &std::path::Path,
) -> Result<Option<&'static [u8]>, WorkbenchError> {
    #[cfg(all(windows, cca_codex_route_switch))]
    {
        state
            .coordinator
            .select_portal_native(
                app,
                asar,
                include_bytes!(concat!(
                    env!("OUT_DIR"),
                    "/x86_64-pc-windows-msvc-codex_sidebar_native.dll"
                )),
                include_bytes!(concat!(
                    env!("OUT_DIR"),
                    "/aarch64-pc-windows-msvc-codex_sidebar_native.dll"
                )),
            )
            .map(Some)
    }
    #[cfg(not(all(windows, cca_codex_route_switch)))]
    {
        let _ = (state, app, asar);
        Ok(None)
    }
}

pub(crate) fn pinned_balance_helper(
    connections: &ConnectionIpcState,
    _addon: Option<&'static [u8]>,
) -> Result<Option<(String, String)>, WorkbenchError> {
    let needs_credential_reader =
        portal::enabled_portal(&connections.flavor, PortalClient::Antigravity).is_some();
    if !cfg!(windows) || (connections.account.policy.balance.is_none() && !needs_credential_reader)
    {
        return Ok(None);
    }
    #[cfg(all(windows, cca_codex_route_switch))]
    {
        let shared = workbench::SharedStateRoot::default_persistent()
            .map_err(|_| WorkbenchError::precondition("无法定位插件目录。"))?;
        let digest = workbench::sha256_hex(
            _addon.ok_or_else(|| WorkbenchError::precondition("缺少与客户端匹配的原生模块。"))?,
        );
        let file = shared
            .base_dir()
            .join("portal-native")
            .join(format!("portal-{digest}.node"));
        let path = file
            .to_str()
            .ok_or_else(|| WorkbenchError::precondition("插件目录路径无效。"))?;
        Ok(Some((
            path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
            digest,
        )))
    }
    #[cfg(not(all(windows, cca_codex_route_switch)))]
    Err(WorkbenchError::precondition(
        "此构建未包含匹配的原生插件模块，请重新构建定制插件。",
    ))
}

fn install_portal_native(
    state: &AppState,
    connections: &ConnectionIpcState,
    app: &str,
    asar: &std::path::Path,
    expected: workbench::compatibility::ExpectedPlugin<'_>,
) -> Result<(), WorkbenchError> {
    let addon = portal_binary(state, app, asar)?;
    let Some((file, _)) = pinned_balance_helper(connections, addon)? else {
        return Ok(());
    };
    #[cfg(all(windows, cca_codex_route_switch))]
    {
        let bytes =
            addon.ok_or_else(|| WorkbenchError::precondition("缺少与客户端匹配的原生模块。"))?;
        state.coordinator.validate_portal_native(app, asar, bytes)?;
        state.coordinator.preflight_config_plugin(asar, expected)?;
        publish_portal_native(std::path::Path::new(&file), bytes)?;
    }
    #[cfg(not(all(windows, cca_codex_route_switch)))]
    let _ = (state, app, asar, file, expected);
    Ok(())
}

// A running Electron instance can keep an older module mapped. Publish new
// content under its own digest, never overwrite a loaded or unexpected file.
#[cfg(any(test, all(windows, cca_codex_route_switch)))]
fn publish_portal_native(file: &std::path::Path, bytes: &[u8]) -> Result<(), WorkbenchError> {
    use std::io::Write;
    let failed = || WorkbenchError::precondition("无法安装或校验插件原生模块。");
    let dir = file.parent().ok_or_else(failed)?;
    std::fs::create_dir_all(dir).map_err(|_| failed())?;
    if dir
        .ancestors()
        .any(|p| workbench::is_symlink_or_reparse(p).unwrap_or(true))
    {
        return Err(failed());
    }
    if !file.exists() {
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| failed())?;
        tmp.write_all(bytes).map_err(|_| failed())?;
        tmp.as_file().sync_all().map_err(|_| failed())?;
        if tmp.persist_noclobber(file).is_err() && !file.exists() {
            return Err(failed());
        }
    }
    let metadata = std::fs::symlink_metadata(file).map_err(|_| failed())?;
    if !metadata.is_file()
        || workbench::is_symlink_or_reparse(file).unwrap_or(true)
        || workbench::file_sha256_hex(file).map_err(|_| failed())? != workbench::sha256_hex(bytes)
    {
        return Err(failed());
    }
    Ok(())
}

#[test]
fn portal_native_is_immutable_and_requires_no_manager_executable() {
    let tmp = tempfile::tempdir().unwrap();
    // macOS may expose the system temp directory through /var -> /private/var.
    // Resolve only the test root, leaving the publisher's link checks intact.
    let root = tmp.path().canonicalize().unwrap();
    let file = root.join("portal-native").join("fixture.node");
    publish_portal_native(&file, b"one").unwrap();
    publish_portal_native(&file, b"one").unwrap();
    assert!(publish_portal_native(&file, b"two").is_err());
    assert_eq!(std::fs::read(file).unwrap(), b"one");

    #[cfg(unix)]
    {
        let alias = root.join("linked");
        std::os::unix::fs::symlink(root.join("portal-native"), &alias).unwrap();
        assert!(publish_portal_native(&alias.join("fixture.node"), b"one").is_err());
    }
}

#[cfg(any(cca_client_portal, test))]
fn always_visible_portal_website(flavor: &BuildFlavor, client: PortalClient) -> Option<String> {
    let portal = portal::enabled_portal(flavor, client)?;
    for action in &portal.actions {
        if let crate::flavor::PortalAction::OpenUrl { id, url, .. } = action {
            if id != "homepage" {
                if let Ok(valid) = portal::account_website(flavor, client, url) {
                    return Some(valid.to_string());
                }
            }
        }
    }
    None
}

fn format_safe_statusline_command(exe: &std::path::Path) -> Result<String, WorkbenchError> {
    if !exe.is_absolute() || !exe.is_file() {
        return Err(WorkbenchError::precondition(
            "当前 CCA 可执行文件路径无效，已拒绝写入 statusLine。",
        ));
    }
    for ancestor in exe.ancestors() {
        if ancestor.file_name().is_some()
            && workbench::is_symlink_or_reparse(ancestor).unwrap_or(true)
        {
            return Err(WorkbenchError::new(
                workbench::ErrorCode::UnsafePath,
                "CCA 可执行文件路径包含符号链接或重解析点，已拒绝写入 statusLine。",
            ));
        }
    }
    #[cfg(target_os = "macos")]
    workbench::path_guard::require_persistent_manager_path(exe)?;
    let raw = exe
        .to_str()
        .ok_or_else(|| WorkbenchError::precondition("CCA 可执行文件路径包含非 UTF-8 字符。"))?;
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    if clean.is_empty()
        || clean.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '"' | '\'' | '$' | '`' | '%' | '&' | '|' | '^' | '<' | '>' | '!' | ';'
                )
        })
    {
        return Err(WorkbenchError::new(
            workbench::ErrorCode::UnsafePath,
            "CCA 可执行文件路径包含不安全的 Shell 元字符，请将应用移动到常规目录后重试。",
        ));
    }
    #[cfg(windows)]
    {
        Ok(format!("\"{clean}\" {CCA_STATUSLINE_MARKER}"))
    }
    #[cfg(not(windows))]
    {
        Ok(format!("'{clean}' {CCA_STATUSLINE_MARKER}"))
    }
}

#[tauri::command(async)]
pub fn apply_antigravity_in_process_portal(
    asar_path: String,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<AntigravityPortalApplyResult> {
    #[cfg(not(any(cca_client_portal, test)))]
    {
        let _ = (asar_path, state, connections);
        Err(portal::unavailable())
    }
    #[cfg(any(cca_client_portal, test))]
    {
        let _selection = state.coordinator.hold_selection("antigravity")?;
        state
            .coordinator
            .check_plugin_target("antigravity", std::path::Path::new(&asar_path))?;
        let addon = portal_binary(&state, "antigravity", std::path::Path::new(&asar_path))?;
        let config = antigravity_portal_config(&state, &connections, addon)?;
        install_portal_native(
            &state,
            &connections,
            "antigravity",
            std::path::Path::new(&asar_path),
            workbench::compatibility::ExpectedPlugin::Antigravity(&config),
        )?;
        let result = state.coordinator.apply_antigravity_portal_config(
            &PathBuf::from(&asar_path),
            config,
            state.process_probe.as_ref(),
        )?;
        state.coordinator.sync_installed_antigravity_portal(
            &connections.flavor.endpoint_policy(),
            connections.vault.as_ref(),
        );
        Ok(result)
    }
}

#[tauri::command(async)]
pub fn remove_antigravity_in_process_portal(
    asar_path: String,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<AntigravityPortalRemoveResult> {
    let _selection = state.coordinator.hold_selection("antigravity")?;
    state
        .coordinator
        .check_plugin_target("antigravity", std::path::Path::new(&asar_path))?;
    state
        .coordinator
        .remove_antigravity_with_projection(
            &PathBuf::from(&asar_path),
            state.process_probe.as_ref(),
            Some((
                &connections.flavor.endpoint_policy(),
                connections.vault.as_ref(),
            )),
        )
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn apply_claude_code_statusline(
    state: State<'_, AppState>,
) -> IpcResult<ClaudeStatusLineApplyResult> {
    let exe = std::env::current_exe().map_err(|e| {
        WorkbenchError::precondition(format!("无法确定当前 CCA 可执行文件路径：{e}"))
    })?;
    let cmd = format_safe_statusline_command(&exe)?;
    state
        .coordinator
        .apply_claude_code_statusline(&cmd)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn remove_claude_code_statusline(
    state: State<'_, AppState>,
) -> IpcResult<ClaudeStatusLineRemoveResult> {
    state
        .coordinator
        .remove_claude_code_statusline()
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn apply_claude_in_process_portal(
    asar_path: String,
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<ClaudePortalApplyResult> {
    #[cfg(not(any(cca_client_portal, test)))]
    {
        let _ = (asar_path, state, connections);
        Err(portal::unavailable())
    }
    #[cfg(any(cca_client_portal, test))]
    {
        let _selection = state.coordinator.hold_selection("claude")?;
        state
            .coordinator
            .check_plugin_target("claude", std::path::Path::new(&asar_path))?;
        let addon = portal_binary(&state, "claude", std::path::Path::new(&asar_path))?;
        let config = claude_portal_config(&connections, addon)?;
        install_portal_native(
            &state,
            &connections,
            "claude",
            std::path::Path::new(&asar_path),
            workbench::compatibility::ExpectedPlugin::Claude(&config),
        )?;
        let result = state.coordinator.apply_claude_portal_config(
            &PathBuf::from(&asar_path),
            config,
            state.process_probe.as_ref(),
        )?;
        let _ = state
            .coordinator
            .sync_claude_desktop_dormant_provider_with_services(
                &connections.flavor.endpoint_policy(),
                connections.vault.as_ref(),
            );
        Ok(result)
    }
}

#[tauri::command(async)]
pub fn remove_claude_in_process_portal(
    asar_path: String,
    state: State<'_, AppState>,
) -> IpcResult<ClaudePortalRemoveResult> {
    let _selection = state.coordinator.hold_selection("claude")?;
    state
        .coordinator
        .check_plugin_target("claude", std::path::Path::new(&asar_path))?;
    state
        .coordinator
        .remove_claude_in_process_portal(&PathBuf::from(&asar_path), state.process_probe.as_ref())
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn install_codex_native_mcp_plugin(
    state: State<'_, AppState>,
    connections: State<'_, ConnectionIpcState>,
) -> IpcResult<CodexNativeMcpInstallReport> {
    portal::install_codex_native_mcp_plugin(&connections.flavor, &state.coordinator)
}

#[tauri::command(async)]
pub fn configure_claude_protocol_handler(
    target_track: Option<String>,
    open_system_settings: Option<bool>,
    state: State<'_, AppState>,
    compatibility: State<'_, workbench::compatibility::CompatibilityRuntime>,
) -> IpcResult<workbench::ClaudeProtocolApplyResult> {
    let result = state.coordinator.configure_claude_protocol_handler(
        target_track.as_deref(),
        open_system_settings.unwrap_or(false),
    )?;
    compatibility.invalidate_scan();
    Ok(result)
}

#[tauri::command(async)]
pub fn confirm_macos_installation(
    app: String,
    track: String,
    state: State<'_, AppState>,
) -> IpcResult<String> {
    state
        .coordinator
        .confirm_macos_installation(&app, &track)
        .map_err(Into::into)
}

#[tauri::command(async)]
pub fn sync_client_protocol_handler(
    app: String,
    target_track: Option<String>,
    open_system_settings: Option<bool>,
    state: State<'_, AppState>,
    compatibility: State<'_, workbench::compatibility::CompatibilityRuntime>,
) -> IpcResult<workbench::ClaudeProtocolApplyResult> {
    let result = state.coordinator.sync_client_protocol_handler(
        &app,
        target_track.as_deref(),
        open_system_settings.unwrap_or(false),
    )?;
    compatibility.invalidate_scan();
    Ok(result)
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_statusline_requires_a_persistent_executable() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    for (folder, persistent) in [
        ("Applications/测试 工作台.app", true),
        ("AppTranslocation 示例/测试 工作台.app", true),
        (
            "T/AppTranslocation/A20BBC31-232D-41BA-AAFA-8408E3C4FE2D/d/测试 工作台.app",
            false,
        ),
    ] {
        let exe = root.join(folder).join("Contents/MacOS/manager");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"fixture").unwrap();
        let command = format_safe_statusline_command(&exe);
        if persistent {
            assert!(command.unwrap().ends_with(CCA_STATUSLINE_MARKER));
        } else {
            let error = command.unwrap_err();
            assert_eq!(error.code, workbench::ErrorCode::PreconditionFailed);
            assert!(error.message.contains("应用程序"));
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/package_replay.rs"]
mod package_replay;
