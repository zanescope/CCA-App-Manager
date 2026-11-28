//! File mutation audit schema and durable sink contract for installation transactions.
//! SPDX-License-Identifier: AGPL-3.0-only

use serde::{Deserialize, Serialize};

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditFileRecord {
    pub target_path: String,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditRecord {
    pub timestamp: String,
    pub app: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tx_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub root_id: Option<String>,
    pub target_path: String,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub backup_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<AuditFileRecord>,
    pub note: String,
}

/// Abstract audit sink allowing `install-state` WAL finalization to deduplicate terminal
/// audit records by `(tx_id, action)` across restarts.
pub trait AuditSink {
    fn append_idempotent(&self, record: AuditRecord) -> std::result::Result<(), String>;
}
