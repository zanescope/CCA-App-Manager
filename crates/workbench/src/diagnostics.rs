//! Privacy-safe read-only diagnostic bundle collector (`P1-4`).
//!
//! Strictly enforces:
//! - Read-only operation (ZERO disk writes)
//! - Allowlisted enum/token fields only (NEVER includes raw chat logs, API keys, raw user paths,
//!   or arbitrary free-form error strings without scrubbing)
//! - Bounded 16 KiB tail read of `audit.jsonl` (never loads unbounded logs into memory)
//! - Bounded directory walk across shared state
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use chrono::Utc;
use electron_state::{discover_pending_journals_readonly, load_active_backup};
use serde::{Deserialize, Serialize};
use tx_engine::AuditRecord;

use crate::config_health::{
    inspect_config_health_with_preloaded_tail, BoundedAuditTail, ConfigHealthReport,
    ConfigHealthStatus,
};
use crate::coordinator::OperationCoordinator;
use crate::operation_guard::ActiveOperationSnapshot;
use crate::redaction::mask_sensitive;
use crate::signature_registry::SignatureVerifierPolicy;

/// Maximum tail bytes read from `audit.jsonl` when assembling diagnostics (16 KiB).
pub const MAX_AUDIT_TAIL_BYTES: usize = 16 * 1024;
const MAX_DIAGNOSTIC_AUDIT_EVENTS: usize = 60;
const MAX_DIAGNOSTIC_ROOTS: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticRootSummary {
    pub app: String,
    pub read_only: bool,
    pub has_active_backup: bool,
    pub pending_tx_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticInstallSummary {
    pub app_id: String,
    pub kind: String,
    pub install_method: String,
    pub version: String,
    pub artifact_sha256_prefix: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticAuditEvent {
    pub timestamp: String,
    pub app: String,
    pub action: String,
    pub file_count: usize,
    pub has_before_sha: bool,
    pub has_after_sha: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticHealthIssue {
    pub code: String,
    pub severity: String,
    pub component: String,
    pub app: Option<String>,
    pub tx_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub schema_version: u32,
    pub generated_at: String,
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub flavor_id: String,
    pub signature_policy: String,
    pub pinned_apps: Vec<String>,
    pub operation_snapshot: ActiveOperationSnapshot,
    pub health_status: ConfigHealthStatus,
    pub health_issues: Vec<DiagnosticHealthIssue>,
    pub scanned_roots: Vec<DiagnosticRootSummary>,
    pub managed_installs: Vec<DiagnosticInstallSummary>,
    pub audit_tail_bytes_read: usize,
    pub audit_tail_truncated: bool,
    pub recent_audit_events: Vec<DiagnosticAuditEvent>,
}

/// Scrub any residual path usernames, URLs, bearer tokens, or common API key shapes.
pub fn scrub_diagnostics_text(input: &str) -> String {
    let mut out = mask_sensitive(input);
    // Mask Windows drive-letter paths outside standard masking (`D:\...`, `C:\...`)
    let mut redacted_tokens = Vec::new();
    for token in out.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | ',' | ';'));
        if trimmed.starts_with("sk-")
            || trimmed.starts_with("AIza")
            || trimmed.starts_with("ghp_")
            || trimmed.starts_with("xoxb-")
            || trimmed.to_ascii_lowercase().contains("api_key=")
            || trimmed.to_ascii_lowercase().contains("apikey=")
            || trimmed.to_ascii_lowercase().contains("token=")
            || trimmed.to_ascii_lowercase().contains("secret=")
        {
            redacted_tokens.push(trimmed.to_string());
        }
    }
    for tok in redacted_tokens {
        out = out.replace(&tok, "***");
    }
    out
}

fn sanitize_action_token(action: &str) -> String {
    static LABELS: std::sync::LazyLock<std::collections::BTreeMap<&str, &str>> =
        std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("audit_actions.json")).expect("checked action labels")
        });
    let mut action = action.to_owned();
    crate::operation_guard::display_kind(&mut action);
    if LABELS.contains_key(action.as_str()) {
        action
    } else {
        "other".to_string()
    }
}

fn sanitize_app_token(app: &str) -> String {
    match app {
        "codex"
        | "claude"
        | "claude-code"
        | "antigravity"
        | "i18n-packs"
        | "verifier"
        | "system"
        | "manager"
        | "catalog"
        | "connections"
        | "codex-cli"
        | "codex-desktop"
        | "claude-desktop"
        | "antigravity-desktop"
        | "claude-code-cli"
        | "claude-code-runtime"
        | "cca-app-manager" => app.to_string(),
        _ => "other".to_string(),
    }
}

const ALLOWED_VERSION_PRERELEASE_CHANNELS: &[&str] = &[
    "alpha", "beta", "rc", "nightly", "canary", "preview", "dev", "insiders",
];

/// Strictly allowlist version strings to numeric dotted versions (`1.2.3`, `26.1120.5083.0`)
/// plus optional standard prerelease channel tags (`-beta.1`, `-rc.2`). Rejects SemVer `+build`
/// metadata, custom suffixes, paths, and arbitrary identifiers so package metadata can NEVER
/// leak confidential recipient/customer strings into exported diagnostics.
fn sanitize_version_token(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "unknown" {
        return "unknown".to_string();
    }
    if trimmed.is_empty() || trimmed.len() > 32 || trimmed.contains('+') {
        return "<redacted>".to_string();
    }
    let body = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let (core, pre_opt) = match body.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (body, None),
    };
    let core_parts: Vec<&str> = core.split('.').collect();
    if core_parts.is_empty()
        || core_parts.len() > 4
        || !core_parts.iter().all(|seg| {
            !seg.is_empty() && seg.len() <= 10 && seg.bytes().all(|b| b.is_ascii_digit())
        })
    {
        return "<redacted>".to_string();
    }
    if let Some(pre) = pre_opt {
        let pre_parts: Vec<&str> = pre.split('.').collect();
        if pre_parts.is_empty() || pre_parts.len() > 3 {
            return "<redacted>".to_string();
        }
        let channel = pre_parts[0].to_ascii_lowercase();
        if !ALLOWED_VERSION_PRERELEASE_CHANNELS.contains(&channel.as_str()) {
            return "<redacted>".to_string();
        }
        if !pre_parts[1..].iter().all(|seg| {
            !seg.is_empty() && seg.len() <= 10 && seg.bytes().all(|b| b.is_ascii_digit())
        }) {
            return "<redacted>".to_string();
        }
    }
    trimmed.to_string()
}

fn sanitize_safe_id_token(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 48
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return "<redacted>".to_string();
    }
    trimmed.to_string()
}

fn sanitize_sha_prefix(raw: &str) -> String {
    let prefix: String = raw.trim().chars().take(12).collect();
    if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return "<redacted>".to_string();
    }
    prefix
}

/// Parse allowlisted event metadata from a preloaded bounded 16 KiB `audit.jsonl` tail
/// (never copying raw paths, URLs, or free-form notes).
fn extract_audit_events_from_tail(
    tail: &BoundedAuditTail,
) -> (usize, bool, Vec<DiagnosticAuditEvent>) {
    let Some(slice) = tail.complete_lines_slice() else {
        return (tail.bytes_read, tail.truncated, Vec::new());
    };
    let mut events = Vec::new();
    for line in slice.split(|&b| b == b'\n') {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if let Ok(rec) = serde_json::from_slice::<AuditRecord>(line) {
            events.push(DiagnosticAuditEvent {
                timestamp: rec.timestamp,
                app: sanitize_app_token(&rec.app),
                action: sanitize_action_token(&rec.action),
                file_count: rec.files.len(),
                has_before_sha: rec.before_sha256.is_some(),
                has_after_sha: rec.after_sha256.is_some(),
            });
        }
    }
    if events.len() > MAX_DIAGNOSTIC_AUDIT_EVENTS {
        events = events.split_off(events.len() - MAX_DIAGNOSTIC_AUDIT_EVENTS);
    }
    events.reverse();
    (tail.bytes_read, tail.truncated, events)
}

fn summarize_health_for_diagnostics(report: &ConfigHealthReport) -> Vec<DiagnosticHealthIssue> {
    report
        .issues
        .iter()
        .map(|issue| DiagnosticHealthIssue {
            code: issue.code.clone(),
            severity: issue.severity.clone(),
            component: issue.component.clone(),
            app: issue.app.as_deref().map(sanitize_app_token),
            tx_id: issue.tx_id.as_deref().map(sanitize_safe_id_token),
        })
        .collect()
}

/// Assemble a strictly privacy-safe, read-only diagnostic snapshot containing zero raw paths,
/// zero usernames, zero API keys, and zero user chat content.
pub fn collect_diagnostics(coordinator: &OperationCoordinator) -> DiagnosticReport {
    let preloaded_tail = coordinator.audit_store.tail_bytes(MAX_AUDIT_TAIL_BYTES);
    let health = inspect_config_health_with_preloaded_tail(coordinator, Some(&preloaded_tail));

    let mut scanned_roots = Vec::new();
    for root in coordinator
        .path_guard
        .snapshot_roots()
        .into_iter()
        .take(MAX_DIAGNOSTIC_ROOTS)
    {
        let (has_active_backup, pending_tx_count) =
            match coordinator.shared_state.install_dir_for(&root.path) {
                Ok((_, state_dir)) => {
                    let backups_dir = coordinator.shared_state.backups_dir_for(&state_dir);
                    let has_bak = matches!(load_active_backup(&backups_dir), Ok(Some(_)));
                    let pending = discover_pending_journals_readonly(&state_dir)
                        .map(|v| v.len())
                        .unwrap_or(0);
                    (has_bak, pending)
                }
                Err(_) => (false, 0),
            };
        scanned_roots.push(DiagnosticRootSummary {
            app: sanitize_app_token(&root.app),
            read_only: root.read_only,
            has_active_backup,
            pending_tx_count,
        });
    }

    let managed_installs = coordinator
        .list_managed_installations()
        .unwrap_or_default()
        .into_iter()
        .take(MAX_DIAGNOSTIC_ROOTS)
        .map(|rec| DiagnosticInstallSummary {
            app_id: sanitize_app_token(&rec.app_id),
            kind: format!("{:?}", rec.kind).to_ascii_lowercase(),
            install_method: format!("{:?}", rec.install_method).to_ascii_lowercase(),
            version: sanitize_version_token(&rec.version),
            artifact_sha256_prefix: sanitize_sha_prefix(&rec.artifact_sha256),
        })
        .collect();

    let (audit_tail_bytes_read, audit_tail_truncated, recent_audit_events) = match &preloaded_tail {
        Ok(Some(tail)) => extract_audit_events_from_tail(tail),
        _ => (0, false, Vec::new()),
    };

    let signature_policy = match coordinator.signature_verifiers.policy() {
        SignatureVerifierPolicy::Production => "production",
        SignatureVerifierPolicy::Conservative => "conservative",
    }
    .to_string();

    let pinned_apps = ["codex", "claude", "antigravity"]
        .into_iter()
        .filter(|app| coordinator.signature_verifiers.has_active_pin(app))
        .map(str::to_string)
        .collect();

    DiagnosticReport {
        schema_version: 1,
        generated_at: Utc::now().to_rfc3339(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        flavor_id: sanitize_safe_id_token(&coordinator.flavor_id),
        signature_policy,
        pinned_apps,
        operation_snapshot: coordinator.operation_snapshot().for_display(),
        health_status: health.status,
        health_issues: summarize_health_for_diagnostics(&health),
        scanned_roots,
        managed_installs,
        audit_tail_bytes_read,
        audit_tail_truncated,
        recent_audit_events,
    }
}

/// Export diagnostics as pretty JSON after an additional defense-in-depth scrubbing pass.
pub fn export_diagnostics_json(coordinator: &OperationCoordinator) -> Result<String, String> {
    let report = collect_diagnostics(coordinator);
    let raw = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    Ok(scrub_diagnostics_text(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tx_engine::SharedStateRoot;

    use crate::audit_store::AuditStore;
    use crate::path_guard::PathGuard;

    #[test]
    fn diagnostics_enforces_16kib_tail_bound_and_leaks_zero_paths_keys_or_notes() {
        let base = std::env::temp_dir().join(format!(
            "cca_diagnostics_privacy_test_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let secret_user_dir = base.join("Users").join("alice_super_secret").join("Codex");
        fs::create_dir_all(&secret_user_dir).unwrap();

        let audit_path = base.join("audit.jsonl");
        let store = AuditStore::open(audit_path.clone());

        // Prepend a corrupt line at byte 0 (OUTSIDE the last 16 KiB window) to prove diagnostics
        // strictly enforces the 16 KiB tail read and never scans earlier bytes of `audit.jsonl`.
        let mut raw_jsonl = String::from("{corrupt_head_outside_16kib_window\n");
        for i in 0..160 {
            let rec = AuditRecord {
                timestamp: format!("2026-11-24T12:{:02}:{:02}Z", (i / 60) % 60, i % 60),
                app: "codex".into(),
                action: "localize".into(),
                root_id: Some("root-abc".into()),
                tx_id: Some(format!("tx-{i}")),
                target_path: format!(
                    r"C:\Users\alice_super_secret\AppData\Local\Codex\app-{i}.asar"
                ),
                before_sha256: Some("0".repeat(64)),
                after_sha256: Some("f".repeat(64)),
                backup_path: Some(r"C:\Users\alice_super_secret\backup".into()),
                files: vec![],
                note: format!(
                    "PRIVATE_CHAT_CONTENT_DO_NOT_LEAK sk-live-topsecret-99999 AIzaSySecretKey123456 https://private.relay.internal/v1?key=leak{i}"
                ),
            };
            raw_jsonl.push_str(&serde_json::to_string(&rec).unwrap());
            raw_jsonl.push('\n');
        }
        assert!(raw_jsonl.len() > MAX_AUDIT_TAIL_BYTES * 2);
        fs::write(&audit_path, raw_jsonl).unwrap();

        let shared = SharedStateRoot::with_base_dir(base.join("shared"));
        // Persist a managed install with a hostile free-form customer path inside `version`
        // to prove diagnostics strictly allowlists `version` tokens!
        installer::upsert_managed_install(
            &shared,
            installer::ManagedInstallRecord {
                install_id: "codex-hostile-ver".into(),
                app_id: "codex".into(),
                kind: installer::CatalogAppKind::Desktop,
                scope: "user".into(),
                install_method: installer::InstallerKind::PortableZip,
                version: r"1.0.0-C:\Users\bob_hostile\secret".into(),
                artifact_sha256: "abcdef0123456789".into(),
                install_root: secret_user_dir.clone(),
                binary_path: None,
                system_product_id: None,
                owned_shortcuts: vec![],
                owned_path_entries: vec![],
                provenance: installer::ManifestProvenance::UserSuppliedLocal {
                    source_path: secret_user_dir.clone(),
                    manifest_sha256: "abcdef0123456789".into(),
                },
                installed_at: "2026-11-24T00:00:00Z".into(),
                updated_at: "2026-11-24T00:00:00Z".into(),
            },
        )
        .unwrap();

        // Persist a second managed install with SemVer `+build` metadata containing a confidential
        // recipient tag AND a third with a legitimate official Store version to prove strict filtering!
        installer::upsert_managed_install(
            &shared,
            installer::ManagedInstallRecord {
                install_id: "codex-build-meta-ver".into(),
                app_id: "codex".into(),
                kind: installer::CatalogAppKind::Desktop,
                scope: "user".into(),
                install_method: installer::InstallerKind::PortableZip,
                version: "1.0+FAKE_RECIPIENT_CONFIDENTIAL".into(),
                artifact_sha256: "0123456789abcdef".into(),
                install_root: secret_user_dir.join("build-meta"),
                binary_path: None,
                system_product_id: None,
                owned_shortcuts: vec![],
                owned_path_entries: vec![],
                provenance: installer::ManifestProvenance::UserSuppliedLocal {
                    source_path: secret_user_dir.clone(),
                    manifest_sha256: "0123456789abcdef".into(),
                },
                installed_at: "2026-11-24T00:00:00Z".into(),
                updated_at: "2026-11-24T00:00:00Z".into(),
            },
        )
        .unwrap();
        installer::upsert_managed_install(
            &shared,
            installer::ManagedInstallRecord {
                install_id: "codex-valid-store-ver".into(),
                app_id: "codex".into(),
                kind: installer::CatalogAppKind::Desktop,
                scope: "user".into(),
                install_method: installer::InstallerKind::PortableZip,
                version: "26.1120.5083.0".into(),
                artifact_sha256: "fedcba9876543210".into(),
                install_root: secret_user_dir.join("store-valid"),
                binary_path: None,
                system_product_id: None,
                owned_shortcuts: vec![],
                owned_path_entries: vec![],
                provenance: installer::ManifestProvenance::UserSuppliedLocal {
                    source_path: secret_user_dir.clone(),
                    manifest_sha256: "fedcba9876543210".into(),
                },
                installed_at: "2026-11-24T00:00:00Z".into(),
                updated_at: "2026-11-24T00:00:00Z".into(),
            },
        )
        .unwrap();

        let coord = OperationCoordinator::new(
            shared,
            PathGuard::empty(),
            store,
            crate::default_flavor_id(),
        );
        coord
            .path_guard
            .set_scan(
                vec![crate::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: secret_user_dir.clone(),
                    read_only: false,
                }],
                vec![],
            )
            .unwrap();

        let report = collect_diagnostics(&coord);
        assert!(report.audit_tail_truncated);
        assert!(report.audit_tail_bytes_read <= MAX_AUDIT_TAIL_BYTES);
        assert!(
            !report
                .health_issues
                .iter()
                .any(|i| i.code == "corrupt_audit_log"),
            "diagnostics must NOT scan audit.jsonl bytes outside the 16 KiB tail: {:?}",
            report.health_issues
        );
        assert!(!report.recent_audit_events.is_empty());
        assert_eq!(report.scanned_roots.len(), 1);
        assert_eq!(report.scanned_roots[0].app, "codex");
        assert_eq!(report.managed_installs.len(), 3);
        let versions: Vec<&str> = report
            .managed_installs
            .iter()
            .map(|m| m.version.as_str())
            .collect();
        assert_eq!(
            versions.iter().filter(|&&v| v == "<redacted>").count(),
            2,
            "both hostile path version and +build metadata must be redacted: {versions:?}"
        );
        assert!(
            versions.contains(&"26.1120.5083.0"),
            "legitimate numeric version should be preserved: {versions:?}"
        );
        assert_eq!(sanitize_version_token("1.2.3-beta.1"), "1.2.3-beta.1");
        assert_eq!(
            sanitize_version_token("1.0+FAKE_RECIPIENT_CONFIDENTIAL"),
            "<redacted>"
        );
        assert_eq!(
            sanitize_version_token("1.0.0-FAKE_CUSTOMER_NAME"),
            "<redacted>"
        );

        let json = export_diagnostics_json(&coord).unwrap();
        for forbidden in [
            "alice_super_secret",
            "bob_hostile",
            "FAKE_RECIPIENT_CONFIDENTIAL",
            "PRIVATE_CHAT_CONTENT_DO_NOT_LEAK",
            "sk-live-topsecret-99999",
            "AIzaSySecretKey123456",
            "private.relay.internal",
            "AppData",
        ] {
            assert!(
                !json.contains(forbidden),
                "diagnostics leaked forbidden string '{forbidden}':\n{json}"
            );
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn diagnostics_exact_16384_byte_tail_boundary_keeps_complete_last_line_and_drops_truncated_16385(
    ) {
        let base = std::env::temp_dir().join(format!(
            "cca_diagnostics_tail_boundary_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let make_line_of_len = |target_len: usize| -> String {
            let mut rec = AuditRecord {
                timestamp: "2026-11-27T10:00:00Z".into(),
                app: "codex".into(),
                action: "localize".into(),
                root_id: Some("root-tail".into()),
                tx_id: Some("tx-tail-boundary".into()),
                target_path: "/tmp/app.asar".into(),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: String::new(),
            };
            let base_len = serde_json::to_string(&rec).unwrap().len() + 1;
            assert!(target_len > base_len);
            rec.note = "x".repeat(target_len - base_len);
            let mut line = serde_json::to_string(&rec).unwrap();
            line.push('\n');
            assert_eq!(line.len(), target_len);
            line
        };

        let history_line = make_line_of_len(512);
        for (last_len, expected_count) in [(16_383usize, 1usize), (16_384, 1), (16_385, 0)] {
            let case_dir = base.join(format!("case-{last_len}"));
            fs::create_dir_all(&case_dir).unwrap();
            let audit_path = case_dir.join("audit.jsonl");
            let mut content = history_line.clone();
            content.push_str(&make_line_of_len(last_len));
            fs::write(&audit_path, content).unwrap();

            let shared = SharedStateRoot::with_base_dir(case_dir.join("shared"));
            let coord = OperationCoordinator::new(
                shared,
                PathGuard::empty(),
                AuditStore::open(audit_path),
                crate::default_flavor_id(),
            );
            let report = collect_diagnostics(&coord);
            assert!(report.audit_tail_truncated);
            assert_eq!(report.audit_tail_bytes_read, MAX_AUDIT_TAIL_BYTES);
            assert_eq!(
                report.recent_audit_events.len(),
                expected_count,
                "last_len={last_len} should produce {expected_count} recent events"
            );
            assert!(
                !report
                    .health_issues
                    .iter()
                    .any(|i| i.code == "corrupt_audit_log"),
                "valid line of {last_len} bytes must not raise false corrupt_audit_log: {:?}",
                report.health_issues
            );
        }

        let _ = fs::remove_dir_all(&base);
    }
}

#[test]
fn diagnostics_only_allow_known_ledger_tokens() {
    for id in [
        "create-downgrade-snapshot",
        "delete-downgrade-snapshot",
        "codex-store-upgrade",
        "deep_clean_execute",
        "backup_gc_planned",
        "launch_manager_installer",
        "switch",
        "download_catalog_artifact",
    ] {
        assert_eq!(sanitize_action_token(id), id);
    }
    assert_eq!(
        sanitize_action_token("claude-claude-portal-install"),
        "claude-portal-install"
    );
    assert_eq!(sanitize_action_token("claude-unknown"), "other");
}

#[test]
fn diagnostics_preserve_known_app_and_history_tokens_only() {
    for app in [
        "codex-desktop",
        "claude-desktop",
        "antigravity-desktop",
        "claude-code-cli",
        "claude-code-runtime",
        "cca-app-manager",
    ] {
        assert_eq!(sanitize_app_token(app), app);
    }
    for kind in [
        "resolve-blocked-tx",
        "codex-live-switch",
        "codex-history-sync",
    ] {
        assert_eq!(sanitize_action_token(kind), kind);
    }
    assert_eq!(sanitize_app_token("unknown-client"), "other");
}

#[test]
fn portal_labels_in_diagnostics_and_quit_keep_raw_identity_on_disk() {
    use crate::operation_guard::{OperationPhase, QuitPolicy};
    let tmp = tempfile::tempdir().unwrap();
    let raw = "antigravity-antigravity-portal-remove";
    let display = "antigravity-portal-remove";
    let c = crate::coordinator::OperationCoordinator::new(
        tx_engine::SharedStateRoot::with_base_dir(tmp.path().join("state")),
        crate::path_guard::PathGuard::empty(),
        crate::audit_store::AuditStore::open(tmp.path().join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    let _guard = c
        .operation_tracker
        .enter(raw, "test", OperationPhase::Committing);
    let QuitPolicy::Block { operation_kind, .. } = c.evaluate_quit_policy(false, false) else {
        panic!("not protected");
    };
    assert_eq!(operation_kind.as_deref(), Some(display));
    assert_eq!(
        collect_diagnostics(&c)
            .operation_snapshot
            .operation_kind
            .as_deref(),
        Some(display)
    );
    assert_eq!(sanitize_action_token(raw), display);
    assert_eq!(c.operation_snapshot().operation_kind.as_deref(), Some(raw));
}
