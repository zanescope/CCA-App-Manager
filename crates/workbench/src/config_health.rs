//! Read-only `ConfigHealth` inspection surfacing corrupt registries, damaged backups,
//! and pending/blocked crash-recovery journals without ever mutating or overwriting disk state.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use chrono::Utc;
use electron_state::{discover_pending_journals_readonly, load_active_backup, TxState};
use serde::{Deserialize, Serialize};
use tx_engine::AuditRecord;

use crate::coordinator::portable::{PortableStagingPhase, PortableStagingRecord};
use crate::coordinator::OperationCoordinator;

const MAX_SHARED_STATE_DIRS_SCAN: usize = 64;

pub(crate) use crate::audit_store::BoundedAuditTail;

pub(crate) fn validate_audit_tail_slice(tail: &BoundedAuditTail) -> Result<(), String> {
    let Some(slice) = tail.complete_lines_slice() else {
        return Ok(());
    };
    let lines: Vec<&[u8]> = slice.split(|&b| b == b'\n').collect();
    let last_idx = lines.len().saturating_sub(1);
    let ends_with_newline = slice.ends_with(b"\n");
    for (idx, line) in lines.into_iter().enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let complete = idx < last_idx || ends_with_newline;
        match serde_json::from_slice::<AuditRecord>(line) {
            Ok(_) => {}
            Err(_) if !complete => break,
            Err(err) => return Err(err.to_string()),
        }
    }
    Ok(())
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigHealthStatus {
    Healthy,
    Warning,
    Degraded,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigHealthIssue {
    pub code: String,
    /// `"error"` | `"warning"`
    pub severity: String,
    pub component: String,
    pub summary: String,
    pub guidance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub install_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tx_id: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PendingTransactionSummary {
    pub app: String,
    pub install_root: String,
    pub tx_id: String,
    pub action: String,
    pub state: String,
    pub blocked_external_change: bool,
    pub updated_at: String,
    pub detail: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigHealthReport {
    pub checked_at: String,
    pub status: ConfigHealthStatus,
    pub issue_count: usize,
    pub pending_transaction_count: usize,
    pub issues: Vec<ConfigHealthIssue>,
    pub pending_transactions: Vec<PendingTransactionSummary>,
}

fn inspect_state_dir_backups_and_markers(
    state_dir: &Path,
    app_hint: Option<&str>,
    root_hint: Option<&str>,
    issues: &mut Vec<ConfigHealthIssue>,
) {
    let backups_dir = state_dir.join("backups");
    if backups_dir.is_dir() {
        match load_active_backup(&backups_dir) {
            Ok(Some(manifest)) => {
                if let Err(err) =
                    electron_state::baseline::verify_backup_contents(&backups_dir, &manifest)
                {
                    issues.push(ConfigHealthIssue {
                        code: "corrupt_backup_contents".into(),
                        severity: "error".into(),
                        component: "backup-set".into(),
                        summary: format!("活动备份集 {} 校验失败", manifest.backup_id),
                        guidance: format!(
                            "已保留原备份现场未做覆盖，请先核查磁盘备份文件后再执行还原或重新建立基线：{err}"
                        ),
                        app: app_hint.map(str::to_string).or(Some(manifest.app)),
                        install_root: root_hint.map(str::to_string),
                        tx_id: None,
                    });
                }
            }
            Ok(None) => {}
            Err(err) => {
                issues.push(ConfigHealthIssue {
                    code: "corrupt_backup_manifest".into(),
                    severity: "error".into(),
                    component: "backup-set".into(),
                    summary: "活动版本绑定备份清单读取失败或已损坏".into(),
                    guidance: format!(
                        "已拒绝自动覆盖损坏的备份清单，请人工核查共享状态目录中的 backups/active.json：{err}"
                    ),
                    app: app_hint.map(str::to_string),
                    install_root: root_hint.map(str::to_string),
                    tx_id: None,
                });
            }
        }
    }

    let portable_marker = state_dir.join("portable-staging.json");
    if portable_marker.is_file() {
        let parsed = fs::read(&portable_marker)
            .ok()
            .and_then(|raw| serde_json::from_slice::<PortableStagingRecord>(&raw).ok())
            .filter(|rec| rec.validate_for_recovery().is_ok());
        match parsed {
            Some(rec) => {
                let phase_label = match rec.phase {
                    PortableStagingPhase::Staging => "staging",
                    PortableStagingPhase::Published => "published",
                };
                issues.push(ConfigHealthIssue {
                    code: "interrupted_publish_marker".into(),
                    severity: "warning".into(),
                    component: "portable-staging.json".into(),
                    summary: format!("检测到未完成的便携副本克隆发布记录（阶段：{phase_label}）"),
                    guidance: "下次执行对应应用的汉化、备份、安装或卸载时会自动校验现场并完成收尾，无需手动删除该文件。".into(),
                    app: app_hint.map(str::to_string),
                    install_root: root_hint.map(str::to_string),
                    tx_id: Some(rec.tx_id),
                });
            }
            None => {
                issues.push(ConfigHealthIssue {
                    code: "corrupt_publish_marker".into(),
                    severity: "error".into(),
                    component: "portable-staging.json".into(),
                    summary: "便携副本克隆发布恢复日志损坏或缺少必需字段".into(),
                    guidance:
                        "已保留现场未做覆盖，请先人工核对目标安装目录和共享状态目录后再重试。"
                            .into(),
                    app: app_hint.map(str::to_string),
                    install_root: root_hint.map(str::to_string),
                    tx_id: None,
                });
            }
        }
    }

    let dir_publish_marker = state_dir.join("dir-publish.json");
    if dir_publish_marker.is_file() {
        let parsed = fs::read(&dir_publish_marker)
            .ok()
            .and_then(|raw| installer::DirPublishJournal::decode(&raw).ok());
        match parsed {
            Some(jrn) => {
                issues.push(ConfigHealthIssue {
                    code: "interrupted_publish_marker".into(),
                    severity: "warning".into(),
                    component: "dir-publish.json".into(),
                    summary: format!(
                        "检测到未完成的便携目录发布记录（阶段：{:?}）",
                        jrn.phase
                    ),
                    guidance: "下次执行对应应用的汉化、备份、安装或卸载时会自动校验现场并完成收尾，无需手动删除该文件。".into(),
                    app: app_hint.map(str::to_string).or(Some(jrn.app_id)),
                    install_root: root_hint.map(str::to_string),
                    tx_id: Some(jrn.tx_id),
                });
            }
            None => {
                issues.push(ConfigHealthIssue {
                    code: "corrupt_publish_marker".into(),
                    severity: "error".into(),
                    component: "dir-publish.json".into(),
                    summary: "便携目录发布恢复日志损坏或缺少必需字段".into(),
                    guidance:
                        "已保留现场未做覆盖，请先人工核对目标安装目录和共享状态目录后再重试。"
                            .into(),
                    app: app_hint.map(str::to_string),
                    install_root: root_hint.map(str::to_string),
                    tx_id: None,
                });
            }
        }
    }
}

/// Pure read-only health audit across registries, audit ledger, backup manifests,
/// interrupted publish markers, and pending WAL journals. Performs ZERO disk writes.
pub fn inspect_config_health(coordinator: &OperationCoordinator) -> ConfigHealthReport {
    inspect_config_health_with_audit_limit(coordinator, None)
}

/// Same as `inspect_config_health`, optionally bounding the `audit.jsonl` inspection to at most
/// the trailing `max_audit_tail_bytes` bytes (used by diagnostics to strictly enforce the 16 KiB cap).
pub fn inspect_config_health_with_audit_limit(
    coordinator: &OperationCoordinator,
    max_audit_tail_bytes: Option<usize>,
) -> ConfigHealthReport {
    let preloaded_tail =
        max_audit_tail_bytes.map(|limit| coordinator.audit_store.tail_bytes(limit));
    inspect_config_health_with_preloaded_tail(coordinator, preloaded_tail.as_ref())
}

/// Share a single bounded `audit.jsonl` tail read between health inspection and diagnostics event
/// extraction so both observe the exact same snapshot and pay at most one 16 KiB I/O read.
pub(crate) fn inspect_config_health_with_preloaded_tail(
    coordinator: &OperationCoordinator,
    preloaded_tail: Option<&Result<Option<BoundedAuditTail>, String>>,
) -> ConfigHealthReport {
    let mut issues = Vec::new();
    let mut pending_transactions = Vec::new();

    // 1. Check custom portable installations registry (`registered-installations.json`).
    if let Err(err) = coordinator.load_registered_portable_installations_checked() {
        issues.push(ConfigHealthIssue {
            code: "corrupt_registered_installations".into(),
            severity: "error".into(),
            component: "registered-installations.json".into(),
            summary: "自定义便携目录清单损坏或无法解析".into(),
            guidance: format!(
                "管理器已拒绝覆盖损坏文件以保留现场，请修复或备份移走该文件后重新扫描：{err}"
            ),
            app: None,
            install_root: None,
            tx_id: None,
        });
    }

    // 2. Check managed lifecycle installations ledger (`managed-installs.json`).
    if let Err(err) = coordinator.list_managed_installations() {
        issues.push(ConfigHealthIssue {
            code: "corrupt_managed_installs".into(),
            severity: "error".into(),
            component: "managed-installs.json".into(),
            summary: "受管安装台账损坏或无法解析".into(),
            guidance: format!(
                "已暂停自动改写受管台账以保护现有记录，请检查共享状态目录中的 managed-installs.json：{err}"
            ),
            app: None,
            install_root: None,
            tx_id: None,
        });
    }

    // 3. Check persistent audit ledger (`audit.jsonl`) — bounded to tail when requested.
    let audit_check = match preloaded_tail {
        Some(Ok(Some(tail))) => validate_audit_tail_slice(tail),
        Some(Ok(None)) => Ok(()),
        Some(Err(err)) => Err(err.clone()),
        None => coordinator.audit_store.validate_history(),
    };
    if let Err(err) = audit_check {
        issues.push(ConfigHealthIssue {
            code: "corrupt_audit_log".into(),
            severity: "error".into(),
            component: "audit.jsonl".into(),
            summary: "审计日志包含无法解析的完整行".into(),
            guidance: format!("已保留原始审计日志未截断，请检查并备份 audit.jsonl 后再继续：{err}"),
            app: None,
            install_root: None,
            tx_id: None,
        });
    }

    // 4. Inspect all scanned installation roots first so actionable install_root paths are known.
    let mut visited_state_dirs: HashSet<String> = HashSet::new();
    for root in coordinator.path_guard.snapshot_roots() {
        let Ok((root_id, state_dir)) = coordinator.shared_state.install_dir_for(&root.path) else {
            continue;
        };
        visited_state_dirs.insert(root_id);
        let root_str = root.path.display().to_string();

        match discover_pending_journals_readonly(&state_dir) {
            Ok(journals) => {
                for jrn in journals {
                    let blocked = jrn.state == TxState::RecoveryBlockedExternalChange;
                    let detail = jrn
                        .block_reason
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| jrn.note.clone());
                    let state_str = format!("{:?}", jrn.state);
                    issues.push(ConfigHealthIssue {
                        code: if blocked {
                            "recovery_blocked_external_change".into()
                        } else {
                            "pending_wal_transaction".into()
                        },
                        severity: if blocked {
                            "error".into()
                        } else {
                            "warning".into()
                        },
                        component: "tx-journal".into(),
                        summary: if blocked {
                            format!(
                                "事务 {}（{}）检测到外部文件变动，已暂停自动回滚",
                                jrn.tx_id, jrn.app
                            )
                        } else {
                            format!(
                                "检测到未完成的事务 {}（{} / {}，状态：{}）",
                                jrn.tx_id, jrn.app, jrn.action, state_str
                            )
                        },
                        guidance: if blocked {
                            "请先核对目标目录文件状态，确认无误后再点击「标记已人工处理」。".into()
                        } else {
                            "请完全退出对应客户端后，点击「继续受控恢复」以安全回滚或完成收尾。"
                                .into()
                        },
                        app: Some(jrn.app.clone()),
                        install_root: Some(root_str.clone()),
                        tx_id: Some(jrn.tx_id.clone()),
                    });
                    pending_transactions.push(PendingTransactionSummary {
                        app: jrn.app,
                        install_root: root_str.clone(),
                        tx_id: jrn.tx_id,
                        action: jrn.action,
                        state: state_str,
                        blocked_external_change: blocked,
                        updated_at: jrn.updated_at,
                        detail,
                    });
                }
            }
            Err(err) => {
                issues.push(ConfigHealthIssue {
                    code: "corrupt_tx_journal".into(),
                    severity: "error".into(),
                    component: "tx-journal".into(),
                    summary: format!("{} 存在损坏的事务日志", root.app),
                    guidance: format!("已保留事务目录现场，请人工核查后再操作：{err}"),
                    app: Some(root.app.clone()),
                    install_root: Some(root_str.clone()),
                    tx_id: None,
                });
            }
        }

        inspect_state_dir_backups_and_markers(
            &state_dir,
            Some(&root.app),
            Some(&root_str),
            &mut issues,
        );
    }

    // 5. Bounded scan of any remaining state directories under `shared_state` (e.g. roots not in current scan).
    let shared_base = coordinator.shared_state.base_dir();
    if shared_base.is_dir() {
        if let Ok(entries) = fs::read_dir(shared_base) {
            let mut scanned_extra = 0usize;
            for entry in entries.flatten() {
                if scanned_extra >= MAX_SHARED_STATE_DIRS_SCAN {
                    break;
                }
                let path = entry.path();
                if !entry.file_type().is_ok_and(|m| m.is_dir())
                    || fs_guard::is_symlink_or_reparse(&path).unwrap_or(true)
                {
                    continue;
                }
                let Some(dir_name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if dir_name.starts_with('.')
                    || dir_name.starts_with("compatibility-")
                    || matches!(
                        dir_name,
                        "codex-locale"
                            | "codex-plugins"
                            | "i18n-packs"
                            | "native-products"
                            | "client-compatibility"
                            | "codex-native-mcp"
                            | "custom-packs"
                            | "deep-clean-recovery"
                            | "downloads"
                            | "downgrade-snapshots"
                            | "js-analysis-cache"
                            | "portal-native"
                            | "flavors"
                            | "import-staging"
                            | "installation-health"
                            | "linux-vault"
                            | "protocol-backups"
                            | "shared-user-path-resource"
                            | "shortcut-backups"
                            | "scan-cache"
                            | "portal-probe-schedule"
                            | "connection-return-journals"
                    )
                    || visited_state_dirs.contains(dir_name)
                {
                    continue;
                }
                scanned_extra += 1;
                if let Ok(journals) = discover_pending_journals_readonly(&path) {
                    for jrn in journals {
                        let blocked = jrn.state == TxState::RecoveryBlockedExternalChange;
                        issues.push(ConfigHealthIssue {
                            code: if blocked {
                                "recovery_blocked_external_change".into()
                            } else {
                                "pending_wal_transaction".into()
                            },
                            severity: if blocked {
                                "error".into()
                            } else {
                                "warning".into()
                            },
                            component: "tx-journal".into(),
                            summary: format!(
                                "历史目录存在未完成事务 {}（{} / {:?}）",
                                jrn.tx_id, jrn.app, jrn.state
                            ),
                            guidance:
                                "请确认对应安装目录仍存在并点击「重新扫描」，以便在主界面恢复。"
                                    .into(),
                            app: Some(jrn.app),
                            install_root: None,
                            tx_id: Some(jrn.tx_id),
                        });
                    }
                }
                inspect_state_dir_backups_and_markers(&path, None, None, &mut issues);
            }
        }
    }

    let status = if issues.iter().any(|i| i.severity == "error") {
        ConfigHealthStatus::Degraded
    } else if !issues.is_empty() || !pending_transactions.is_empty() {
        ConfigHealthStatus::Warning
    } else {
        ConfigHealthStatus::Healthy
    };

    ConfigHealthReport {
        checked_at: Utc::now().to_rfc3339(),
        status,
        issue_count: issues.len(),
        pending_transaction_count: pending_transactions.len(),
        issues,
        pending_transactions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_store::AuditStore;
    use crate::path_guard::PathGuard;
    use tx_engine::SharedStateRoot;

    #[test]
    fn services_do_not_hide_old_installation_markers() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let base = dir.join("shared");
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.clone()),
            PathGuard::empty(),
            AuditStore::open(dir.join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let marker = |name: &str| {
            let root = base.join(name);
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("portable-staging.json"), b"{}").unwrap();
        };
        for service in [
            "custom-packs",
            "linux-vault",
            "portal-probe-schedule",
            "downgrade-snapshots",
            "js-analysis-cache",
            "portal-native",
            "compatibility-new-source",
            "scan-cache",
            "client-compatibility",
            "flavors",
        ] {
            marker(service);
        }
        assert_eq!(
            inspect_config_health(&coord).status,
            ConfigHealthStatus::Healthy
        );
        marker("legacy-installation");
        assert_eq!(
            inspect_config_health(&coord).status,
            ConfigHealthStatus::Degraded
        );
        assert_eq!(
            fs::read(base.join("legacy-installation/portable-staging.json")).unwrap(),
            b"{}"
        );
        assert!(!dir.join("audit.jsonl").exists());
    }

    #[test]
    fn config_health_detects_corrupt_registries_and_backups_without_overwriting_them() {
        let base = std::env::temp_dir().join(format!(
            "cca_config_health_test_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let shared_dir = base.join("shared");
        let app_root = base.join("Claude");
        fs::create_dir_all(&shared_dir).unwrap();
        fs::create_dir_all(&app_root).unwrap();

        let shared = SharedStateRoot::with_base_dir(shared_dir.clone());
        let coord = OperationCoordinator::new(
            shared.clone(),
            PathGuard::empty(),
            AuditStore::open(base.join("audit.jsonl")),
            crate::default_flavor_id(),
        );

        // Clean state is Healthy (and does NOT create any files!).
        let clean = inspect_config_health(&coord);
        assert_eq!(clean.status, ConfigHealthStatus::Healthy);
        assert_eq!(clean.issue_count, 0);

        // Corrupt `registered-installations.json` and `managed-installs.json` and active backup manifest.
        let reg_path = shared_dir.join("registered-installations.json");
        let managed_path = shared_dir.join("managed-installs.json");
        fs::write(&reg_path, b"{ broken json").unwrap();
        fs::write(&managed_path, b"[corrupt").unwrap();

        let (_, state_dir) = shared.install_dir_for(&app_root).unwrap();
        let backups_dir = shared.backups_dir_for(&state_dir);
        fs::create_dir_all(&backups_dir).unwrap();
        let active_path = backups_dir.join("active.json");
        fs::write(&active_path, b"{ not valid").unwrap();
        // Semantically empty `{}` publish markers MUST be classified as `corrupt_publish_marker`
        // (severity="error"), NEVER misclassified as a valid warning with `phase="unknown"`.
        let empty_dir_publish = state_dir.join("dir-publish.json");
        let empty_staging = state_dir.join("portable-staging.json");
        fs::write(&empty_dir_publish, b"{}").unwrap();
        fs::write(&empty_staging, b"{}").unwrap();

        coord
            .path_guard
            .set_scan(
                vec![crate::path_guard::DetectedRoot {
                    app: "claude".into(),
                    path: app_root.clone(),
                    read_only: false,
                }],
                vec![],
            )
            .unwrap();

        let degraded = inspect_config_health(&coord);
        assert_eq!(degraded.status, ConfigHealthStatus::Degraded);
        let codes: Vec<&str> = degraded.issues.iter().map(|i| i.code.as_str()).collect();
        assert!(
            codes.contains(&"corrupt_registered_installations"),
            "{codes:?}"
        );
        assert!(codes.contains(&"corrupt_managed_installs"), "{codes:?}");
        assert!(codes.contains(&"corrupt_backup_manifest"), "{codes:?}");
        assert_eq!(
            degraded
                .issues
                .iter()
                .filter(|i| i.code == "corrupt_publish_marker" && i.severity == "error")
                .count(),
            2,
            "both empty {{}} publish markers must be reported as corrupt_publish_marker errors: {:?}",
            degraded.issues
        );
        assert!(
            !codes.contains(&"interrupted_publish_marker"),
            "empty {{}} markers must never be reported as valid interrupted_publish_marker: {codes:?}"
        );

        // Crucial invariant: corrupt files remain untouched byte-for-byte!
        assert_eq!(fs::read(&reg_path).unwrap(), b"{ broken json");
        assert_eq!(fs::read(&managed_path).unwrap(), b"[corrupt");
        assert_eq!(fs::read(&active_path).unwrap(), b"{ not valid");
        assert_eq!(fs::read(&empty_dir_publish).unwrap(), b"{}");
        assert_eq!(fs::read(&empty_staging).unwrap(), b"{}");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn config_health_flags_truncated_portable_staging_missing_recovery_fields_as_corrupt_error() {
        let base = std::env::temp_dir().join(format!(
            "cca_config_health_truncated_staging_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let shared_dir = base.join("shared");
        let app_root = base.join("CodexPortable");
        fs::create_dir_all(&shared_dir).unwrap();
        fs::create_dir_all(&app_root).unwrap();

        let shared = SharedStateRoot::with_base_dir(shared_dir);
        let coord = OperationCoordinator::new(
            shared.clone(),
            PathGuard::empty(),
            AuditStore::open(base.join("audit.jsonl")),
            crate::default_flavor_id(),
        );

        let (_, state_dir) = shared.install_dir_for(&app_root).unwrap();
        fs::create_dir_all(&state_dir).unwrap();
        let staging_path = state_dir.join("portable-staging.json");
        // Missing `sourceRoot`, `payloadRoot`, `appVersion`, `copiedFileCount` — recovery cannot
        // deserialize or resume this marker, so ConfigHealth MUST classify it as `corrupt_publish_marker`
        // (`Degraded` / `error`), NEVER as `interrupted_publish_marker` (`Warning`).
        let truncated_payload = br#"{"schemaVersion":1,"txId":"tx-trunc-1","phase":"staging","stagingDir":"C:\\s","destRoot":"C:\\d"}"#;
        fs::write(&staging_path, truncated_payload).unwrap();

        coord
            .path_guard
            .set_scan(
                vec![crate::path_guard::DetectedRoot {
                    app: "codex".into(),
                    path: app_root,
                    read_only: false,
                }],
                vec![],
            )
            .unwrap();

        let report = inspect_config_health(&coord);
        assert_eq!(report.status, ConfigHealthStatus::Degraded);
        assert!(
            report.issues.iter().any(|i| {
                i.code == "corrupt_publish_marker"
                    && i.severity == "error"
                    && i.component == "portable-staging.json"
            }),
            "expected corrupt_publish_marker error for truncated portable-staging.json: {:?}",
            report.issues
        );
        assert!(
            !report
                .issues
                .iter()
                .any(|i| i.code == "interrupted_publish_marker"),
            "truncated marker must never be classified as recoverable warning: {:?}",
            report.issues
        );
        // Read-only invariant: marker bytes remain intact.
        assert_eq!(fs::read(&staging_path).unwrap(), truncated_payload);

        let _ = fs::remove_dir_all(&base);
    }
}
