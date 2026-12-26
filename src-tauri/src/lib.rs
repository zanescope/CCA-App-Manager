//! Tauri v2 application entry point and unified `OperationCoordinator` state registry.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub mod cli_helpers;
mod codex_sidebar;
pub mod commands;
pub mod connections;
pub mod flavor;
pub mod local_portal;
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

#[cfg(cca_codex_portable_launcher)]
const EMBEDDED_CODEX_LAUNCHER: Option<&[u8]> =
    Some(include_bytes!(concat!(env!("OUT_DIR"), "/LaunchCodex.exe")));
#[cfg(not(cca_codex_portable_launcher))]
const EMBEDDED_CODEX_LAUNCHER: Option<&[u8]> = None;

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
                    workbench::SystemHostIntegration::new(EMBEDDED_CODEX_LAUNCHER),
                ));
                if let Some(path) = workbench::default_codex_config_path() {
                    coordinator = coordinator.with_codex_config_path(path);
                }
                coordinator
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
                    let _ = handle.emit("cca://operation-progress", progress);
                });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                if let Some(policy) = evaluate_quit_block(&state) {
                    api.prevent_close();
                    let _ = window.emit("cca://quit-blocked", &policy);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::scan_all_apps,
            commands::reconcile_client_compatibility,
            commands::inspect_asar_summary,
            commands::create_asar_backup,
            commands::restore_asar_backup,
            commands::accept_unverified_version,
            commands::prepare_codex_portable_copy,
            commands::prepare_claude_portable_copy,
            commands::sync_claude_portable_from_store,
            commands::prepare_claude_runtime,
            commands::inspect_config_plugin,
            commands::preview_codex_account_sidebar,
            commands::apply_codex_account_sidebar,
            commands::localize_codex,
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
            commands::check_app_processes,
            commands::close_app_processes,
            commands::get_builtin_pack_summaries,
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
            commands::launch_verified_installer,
            commands::upgrade_codex_msix_store,
            commands::evaluate_quit_policy,
            commands::plan_codex_portable_launch,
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
            commands::set_portal_sidebar_privacy,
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
    #[cfg(cca_client_portal)]
    let mut sidebar = sidebar_bridge::start(app.handle());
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
        if let tauri::RunEvent::Opened { ref urls } = event {
            protocol_activation::opened(app_handle, urls);
        }
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            let state = app_handle.state::<AppState>();
            if let Some(policy) = evaluate_quit_block(&state) {
                api.prevent_exit();
                let _ = app_handle.emit("cca://quit-blocked", &policy);
            }
        }
    });
}
