//! Tauri v2 application entry point and state registry.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub mod commands;

use std::sync::Mutex;

use asar_core::AuditRecord;

#[derive(Default)]
pub struct AppState {
    pub audit_logs: Mutex<Vec<AuditRecord>>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            commands::scan_all_apps,
            commands::inspect_asar_summary,
            commands::create_asar_backup,
            commands::restore_asar_backup,
            commands::verify_endpoint_models,
            commands::get_audit_logs,
        ])
        .run(tauri::generate_context!())
        .expect("error while running CCA-App-Manager");
}
