//! Typed IPC commands exposed to the React frontend.
//! Every filesystem mutation records a pre/post SHA-256 AuditRecord.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::PathBuf;

use app_antigravity::{detect_antigravity_installation, AntigravityInstallation};
use app_claude::{detect_claude_installation, ClaudeInstallation};
use app_codex::{detect_codex_installation, CodexInstallation};
use asar_core::{
    ensure_original_backup, parse_asar_file, restore_original_backup, AsarSummary, AuditRecord,
};
use chrono::Utc;
use model_verifier::{verify_models_zero_cost, ApiProtocol, ModelsCheckReport};
use serde::Serialize;
use tauri::State;

use crate::AppState;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllAppsScanReport {
    pub scanned_at: String,
    pub os: String,
    pub arch: String,
    pub codex: CodexInstallation,
    pub claude: ClaudeInstallation,
    pub antigravity: AntigravityInstallation,
}

fn push_audit(state: &State<'_, AppState>, record: AuditRecord) {
    if let Ok(mut logs) = state.audit_logs.lock() {
        logs.insert(0, record);
        if logs.len() > 200 {
            logs.truncate(200);
        }
    }
}

#[tauri::command]
pub fn scan_all_apps(state: State<'_, AppState>) -> AllAppsScanReport {
    let report = AllAppsScanReport {
        scanned_at: Utc::now().to_rfc3339(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        codex: detect_codex_installation(),
        claude: detect_claude_installation(),
        antigravity: detect_antigravity_installation(),
    };

    push_audit(
        &state,
        AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "system".into(),
            action: "scan".into(),
            target_path: "local-default-install-paths".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            note: format!(
                "只读扫描完成：Codex={} / Claude={} / Antigravity={}",
                report.codex.detected, report.claude.detected, report.antigravity.detected
            ),
        },
    );

    report
}

#[tauri::command]
pub fn inspect_asar_summary(asar_path: String) -> Result<AsarSummary, String> {
    let path = PathBuf::from(&asar_path);
    let parsed = parse_asar_file(&path).map_err(|e| e.to_string())?;
    parsed.summarize(&path).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_asar_backup(
    app: String,
    asar_path: String,
    state: State<'_, AppState>,
) -> Result<AuditRecord, String> {
    let path = PathBuf::from(&asar_path);
    let record = ensure_original_backup(&app, &path).map_err(|e| e.to_string())?;
    push_audit(&state, record.clone());
    Ok(record)
}

#[tauri::command]
pub fn restore_asar_backup(
    app: String,
    asar_path: String,
    state: State<'_, AppState>,
) -> Result<AuditRecord, String> {
    let path = PathBuf::from(&asar_path);
    let record = restore_original_backup(&app, &path).map_err(|e| e.to_string())?;
    push_audit(&state, record.clone());
    Ok(record)
}

#[tauri::command]
pub async fn verify_endpoint_models(
    base_url: String,
    api_key: String,
    protocol: String,
    state: State<'_, AppState>,
) -> Result<ModelsCheckReport, String> {
    let proto = match protocol.as_str() {
        "anthropic" => ApiProtocol::Anthropic,
        _ => ApiProtocol::OpenAi,
    };
    let report = verify_models_zero_cost(&base_url, &api_key, proto)
        .await
        .map_err(|e| e.to_string())?;

    push_audit(
        &state,
        AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "verifier".into(),
            action: "verify-models".into(),
            target_path: report.endpoint_checked.clone(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            note: format!(
                "零成本验 Key：HTTP {}，可见模型 {} 个（{} ms）",
                report.status_code, report.model_count, report.latency_ms
            ),
        },
    );

    Ok(report)
}

#[tauri::command]
pub fn get_audit_logs(state: State<'_, AppState>) -> Vec<AuditRecord> {
    state
        .audit_logs
        .lock()
        .map(|logs| logs.clone())
        .unwrap_or_default()
}
