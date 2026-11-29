//! Generic transaction, locking, and filesystem error types for `tx-engine`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

#[derive(Debug, thiserror::Error)]
pub enum TxError {
    #[error("{0}")]
    CommitGate(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("unsafe path: {0}")]
    UnsafePath(String),
    #[error("missing transaction entry: {0}")]
    EntryNotFound(String),
    #[error("validation failed: {0}")]
    ValidationFailed(String),
    #[error("target directory is locked by another process ({owner})")]
    TargetLocked { owner: String },
    #[error("unresolved transaction '{tx_id}' ({state}) blocks writes on this target: {detail}")]
    UnresolvedTransaction {
        tx_id: String,
        state: String,
        detail: String,
    },
    #[error("recovery blocked due to external file modification: {0}")]
    RecoveryBlockedExternalChange(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, TxError>;
