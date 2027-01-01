//! Tauri v2 application entry point and unified `OperationCoordinator` state registry.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub mod cli_helpers;
mod codex_sidebar;
pub mod commands;
pub mod connections;
#[cfg(test)]
#[path = "../tests/support/desktop_scheme.rs"]
mod desktop_scheme;
pub mod flavor;
pub mod local_portal;
#[cfg(target_os = "macos")]
mod macos_focus;
#[cfg(target_os = "macos")]
mod macos_quit;
#[cfg(target_os = "macos")]
pub use macos_quit::install as install_macos_quit_guard;
pub mod portal;
pub mod portal_account;
#[cfg(any(cca_client_portal, test))]
mod portal_package;
mod protocol_activation;
#[cfg(any(cca_client_portal, test))]
mod sidebar_bridge;
pub use protocol_activation::with_desktop_protocol;
pub use workbench::{
    audit_store, coordinator, path_guard, process_guard, read_current_locale_override, AuditRecord,
    CodexPortableCloneReport, I18nGateStatus, InstallTargetFiles, PackLocale, SharedStateRoot,
};

use coordinator::OperationCoordinator;
use tauri::{Emitter, Manager};

fn embedded_launcher() -> Option<&'static [u8]> {
    #[cfg(cca_codex_portable_launcher)]
    {
        workbench::windows_launcher(
            include_bytes!(concat!(
                env!("OUT_DIR"),
                "/x86_64-pc-windows-msvc-LaunchCodex.exe"
            )),
            include_bytes!(concat!(
                env!("OUT_DIR"),
                "/aarch64-pc-windows-msvc-LaunchCodex.exe"
            )),
        )
    }
    #[cfg(not(cca_codex_portable_launcher))]
    {
        None
    }
}

pub struct AppState {
    pub coordinator: OperationCoordinator,
    pub process_probe: Box<dyn process_guard::ProcessProbe + Send + Sync>,
}

impl AppState {
    fn production() -> Result<Self, String> {
        Ok(Self {
            coordinator: {
                let flavor = flavor::BuildFlavor::embedded();
                let mut coordinator = OperationCoordinator::new(
                    workbench::SharedStateRoot::default_persistent().map_err(|e| e.to_string())?,
                    path_guard::PathGuard::new(),
                    audit_store::AuditStore::open(audit_store::AuditStore::default_log_path()?),
                    flavor.flavor_id.clone(),
                )
                .with_antigravity_route_mirror(
                    portal::enabled_portal(flavor, portal::PortalClient::Antigravity).is_some(),
                )
                .with_signature_verifiers(workbench::SignatureVerifierRegistry::production())
                .with_host_integration(std::sync::Arc::new(
                    workbench::SystemHostIntegration::new(embedded_launcher()),
                ));
                if let Some(path) = workbench::default_codex_config_path() {
                    coordinator = coordinator.with_codex_config_path(path);
                }
                coordinator.with_client_code_caches()
            },
            process_probe: Box::new(process_guard::SystemProcessProbe),
        })
    }
}

pub fn evaluate_quit_block(state: &AppState) -> Option<workbench::QuitPolicy> {
    let policy = state.coordinator.evaluate_quit_policy(false, false);
    if matches!(policy, workbench::QuitPolicy::Block { .. }) {
        Some(policy)
    } else {
        None
    }
}

/// Both AppKit and Tauri can request termination. Report the same policy to the UI.
pub fn block_application_exit<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> bool {
    let Some(policy) = evaluate_quit_block(&app.state::<AppState>()) else {
        return false;
    };
    let _ = app.emit("cca://quit-blocked", &policy);
    true
}

/// Shared by the desktop application and the isolated native window tests.
pub fn desktop_window_event<R: tauri::Runtime>(
    window: &tauri::Window<R>,
    event: &tauri::WindowEvent,
) {
    #[cfg(target_os = "macos")]
    if matches!(
        event,
        tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Focused(true)
    ) {
        macos_focus::restore(window);
    }
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        let state = window.state::<AppState>();
        if let Some(policy) = evaluate_quit_block(&state) {
            api.prevent_close();
            let _ = window.emit("cca://quit-blocked", &policy);
        }
    }
}

pub fn configure<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
    state: AppState,
) -> tauri::Builder<R> {
    configure_with_connections(
        builder,
        state,
        connections::ConnectionIpcState::production(),
    )
}

pub fn configure_with_connections<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
    state: AppState,
    connections: connections::ConnectionIpcState,
) -> tauri::Builder<R> {
    let privacy = workbench::PrivacyMode::new(state.coordinator.shared_state.base_dir());
    let connections =
        connections.with_import_preferences(state.coordinator.shared_state.base_dir());
    builder
        .manage(privacy)
        .manage(state)
        .manage(connections)
        .manage(codex_sidebar::CodexSidebarReviews::default())
        .manage(workbench::compatibility::CompatibilityRuntime::default())
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                let embedded = flavor::BuildFlavor::embedded();
                if !embedded
                    .flavor_id
                    .eq_ignore_ascii_case(workbench::default_flavor_id())
                    && !embedded.branding.app_name.trim().is_empty()
                {
                    let _ = window.set_title(&embedded.branding.app_name);
                }
                #[cfg(cca_flavor_window_icon)]
                {
                    const ICON_BIN: &[u8] =
                        include_bytes!(concat!(env!("OUT_DIR"), "/flavor-window-icon.bin"));
                    if ICON_BIN.len() > 8 {
                        let width = u32::from_le_bytes([
                            ICON_BIN[0],
                            ICON_BIN[1],
                            ICON_BIN[2],
                            ICON_BIN[3],
                        ]);
                        let height = u32::from_le_bytes([
                            ICON_BIN[4],
                            ICON_BIN[5],
                            ICON_BIN[6],
                            ICON_BIN[7],
                        ]);
                        let rgba = &ICON_BIN[8..];
                        if rgba.len() == (width as usize) * (height as usize) * 4 {
                            let _ = window.set_icon(tauri::image::Image::new(rgba, width, height));
                        }
                    }
                }
            }
            if app.try_state::<portal::PortalDesktop>().is_none() {
                app.manage(portal::PortalDesktop::system(app));
            }
            let notifications = app.handle().clone();
            app.state::<AppState>()
                .coordinator
                .observe_antigravity_portal_warnings(move |message| {
                    let _ =
                        notifications.emit_to("main", "cca://antigravity-portal-warning", message);
                });
            let handle = app.handle().clone();
            app.state::<AppState>()
                .coordinator
                .operation_tracker
                .set_progress_observer(move |progress| {
                    let _ = handle.emit("cca://operation-progress", progress.for_display());
                });
            Ok(())
        })
        .on_window_event(desktop_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::scan_all_apps,
            commands::reconcile_client_compatibility,
            commands::inspect_asar_summary,
            commands::create_asar_backup,
            commands::accept_unverified_version,
            commands::prepare_codex_portable_copy,
            commands::prepare_claude_portable_copy,
            commands::sync_claude_portable_from_store,
            commands::sync_claude_portable_release,
            commands::prepare_claude_runtime,
            commands::inspect_config_plugin,
            commands::preview_codex_account_sidebar,
            commands::apply_codex_account_sidebar,
            commands::localize_codex,
            commands::disable_client_language,
            commands::restore_codex_localization,
            commands::resolve_codex_locale_conflict,
            commands::discover_pending_transactions,
            commands::recover_pending_transaction,
            commands::resolve_blocked_transaction,
            commands::verify_endpoint_models,
            commands::estimate_model_verification,
            commands::run_model_verification,
            commands::get_audit_logs,
            commands::export_audit_logs,
            commands::clear_audit_logs,
            commands::save_scan_summary,
            commands::check_app_processes,
            commands::review_linux_process_exit,
            commands::configure_linux_vault,
            commands::close_app_processes,
            commands::get_builtin_pack_summaries,
            commands::get_localization_terms,
            commands::get_active_pack_summaries,
            commands::sync_remote_i18n_packs,
            commands::clear_override_i18n_packs,
            commands::list_managed_installations,
            commands::import_local_codex_archive,
            commands::preview_uninstall_plan,
            commands::execute_uninstall_plan,
            commands::preview_deep_clean,
            commands::execute_deep_clean,
            commands::get_operation_snapshot,
            commands::cancel_operation,
            commands::catalog_partial_bytes,
            commands::control_catalog_download,
            commands::download_catalog_artifact,
            commands::fetch_catalog_manifest,
            commands::download_and_stage_catalog_artifact,
            commands::list_cached_catalog_artifacts,
            commands::reveal_downloaded_artifact,
            commands::preview_catalog_replacement,
            commands::confirm_catalog_replacement,
            commands::discard_catalog_replacement,
            commands::get_catalog_replacement,
            commands::confirm_replacement_health,
            commands::abandon_catalog_replacement,
            commands::list_downgrade_snapshots,
            commands::delete_downgrade_snapshot,
            commands::preview_downgrade_restore,
            commands::restore_downgrade_snapshot,
            commands::launch_verified_installer,
            commands::upgrade_codex_msix_store,
            commands::launch_codex_portable,
            commands::launch_desktop_app,
            commands::localize_claude,
            commands::restore_claude_localization,
            commands::localize_antigravity,
            commands::restore_antigravity_localization,
            commands::apply_antigravity_in_process_portal,
            commands::remove_antigravity_in_process_portal,
            commands::apply_claude_in_process_portal,
            commands::remove_claude_in_process_portal,
            commands::apply_claude_code_statusline,
            commands::remove_claude_code_statusline,
            commands::configure_claude_protocol_handler,
            commands::sync_client_protocol_handler,
            commands::confirm_macos_installation,
            commands::install_codex_native_mcp_plugin,
            commands::get_build_flavor,
            commands::open_brand_support_link,
            commands::open_repository_url,
            commands::get_manager_version,
            commands::check_manager_update,
            commands::download_manager_update,
            commands::launch_manager_installer,
            commands::open_manager_release_url,
            commands::activate_client_portal_action,
            commands::get_client_portal_status,
            commands::get_privacy_mode,
            commands::set_privacy_mode,
            commands::export_client_portal_package,
            commands::install_antigravity_app_plugin,
            commands::get_connection_status,
            commands::stage_connection_provider,
            commands::list_connection_profiles,
            commands::balance_window_active,
            commands::query_profile_balance,
            commands::delete_connection_profile,
            commands::save_connection_provider,
            commands::preview_claude_session_repair,
            commands::preview_connection_switch,
            commands::verify_connection_preview,
            commands::confirm_connection_switch,
            commands::discard_connection_preview,
            commands::recover_connection_switch,
            commands::get_pending_connection_import,
            commands::discover_connection_profiles,
            commands::import_provided_profile,
            commands::save_pending_connection_profile,
            commands::get_cc_switch_import_enabled,
            commands::get_cc_switch_default_status,
            commands::open_cc_switch_default_apps,
            commands::set_cc_switch_import_enabled,
            commands::queue_cc_switch_import,
            commands::preview_connection_import,
            commands::discard_connection_import,
            commands::get_config_health,
            commands::collect_diagnostics,
        ])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    if std::env::args_os().skip(1).eq([std::ffi::OsString::from(
        "--cca-withdraw-import-registration",
    )]) {
        // Uninstall runs before the executable is removed. Do not start the
        // workbench, load the user's settings or enter the protocol inbox.
        if connections::release_import_registration().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if let Some(exit_code) = cli_helpers::maybe_run_cli_helper(std::env::args_os().skip(1)) {
        if exit_code != 0 {
            std::process::exit(exit_code);
        }
        return;
    }
    let context = tauri::generate_context!();
    match local_portal::launch_target(std::env::args_os().skip(1), flavor::BuildFlavor::embedded())
    {
        local_portal::Launch::Manager => {}
        local_portal::Launch::Denied => return,
        local_portal::Launch::Component(target) => {
            #[cfg(any(windows, target_os = "linux"))]
            local_portal::run(context, target);
            #[cfg(not(any(windows, target_os = "linux")))]
            drop(target);
            return;
        }
    }
    let state = AppState::production().expect("unable to locate persistent CCA state directories");
    // Only the manager owns this cache. An unavailable cache must not block startup.
    workbench::configure_analysis_cache(
        &state
            .coordinator
            .shared_state
            .base_dir()
            .join("js-analysis-cache"),
    );
    // A cold activation is processed before the builder manages the IPC state.
    let connections = connections::ConnectionIpcState::production()
        .with_import_preferences(state.coordinator.shared_state.base_dir());
    let builder = with_desktop_protocol(tauri::Builder::default(), &connections);
    #[cfg(cca_client_portal)]
    let builder = builder.on_page_load(|view, payload| {
        if view.label() == "main" && payload.event() == tauri::webview::PageLoadEvent::Started {
            view.state::<workbench::PrivacyMode>().reset_sidebar();
        }
    });
    let app = configure_with_connections(builder, state, connections)
        .build(context)
        .expect("error while building CCA-App-Manager");
    // Keep startup scans read-only and move filesystem work off the UI thread.
    // Revisit quota excess after preview and updater leases have expired.
    let maintenance = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        loop {
            #[cfg(windows)]
            {
                let handle = maintenance.clone();
                if let Ok(Err(error)) = tauri::async_runtime::spawn_blocking(move || {
                    handle
                        .state::<AppState>()
                        .coordinator
                        .settle_completed_msix(&workbench::store_upgrade::WindowsStoreUpgradeDriver)
                })
                .await
                {
                    eprintln!("AppX staging retained ({:?})", error.code);
                }
            }
            let handle = maintenance.clone();
            match tauri::async_runtime::spawn_blocking(move || {
                handle
                    .state::<AppState>()
                    .coordinator
                    .maintain_download_cache()
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    eprintln!("Download cache maintenance deferred ({:?})", error.code)
                }
                Err(_) => break,
            }
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    });
    #[cfg(target_os = "macos")]
    install_macos_quit_guard(app.handle()).expect("unable to install native quit guard");
    #[cfg(cca_client_portal)]
    let mut sidebar = sidebar_bridge::start(app.handle());
    #[cfg(target_os = "macos")]
    let mut mac_opens = protocol_activation::MacOpenBatch::default();
    app.run(move |app_handle, event| {
        #[cfg(cca_client_portal)]
        match &event {
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::Destroyed,
                ..
            } if label == "main" => {
                app_handle.state::<workbench::PrivacyMode>().reset_sidebar();
            }
            tauri::RunEvent::Exit => {
                sidebar.take();
            }
            _ => {}
        }
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Opened { urls } = event {
            mac_opens.receive(app_handle, urls);
            return;
        }
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            if block_application_exit(app_handle) {
                api.prevent_exit();
            }
        }
    });
}
