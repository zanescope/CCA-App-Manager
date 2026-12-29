//! Installation-state errors, including propagated Electron format validation failures.
//! SPDX-License-Identifier: AGPL-3.0-only

#[derive(Debug, thiserror::Error)]
pub enum InstallStateError {
    #[error("{0}")]
    CommitGate(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("bundle signing or verification failed: {0}")]
    SignatureFailed(String),
    #[error("官方签名检查暂未完成（{0}），请稍后重试。")]
    SignatureUnavailable(String),
    #[error("invalid ASAR archive: {0}")]
    InvalidArchive(String),
    #[error("unsafe ASAR entry path: {0}")]
    UnsafePath(String),
    #[error("missing file in ASAR: {0}")]
    EntryNotFound(String),
    #[error("missing unpacked sidecar file or directory: {0}")]
    UnpackedSidecarMissing(String),
    #[error("integrity marker not found in executable: {0}")]
    IntegrityMarkerNotFound(String),
    #[error("missing original backup at {0}; refusing to restore")]
    MissingBackup(String),
    #[error("backup integrity mismatch for {path}: expected {expected}, actual {actual}")]
    BackupIntegrityMismatch {
        path: String,
        expected: String,
        actual: String,
    },
    #[error("incompatible backup for current installation: {0}")]
    IncompatibleBackup(String),
    #[error("post-patch verification failed: {0}")]
    ValidationFailed(String),
    #[error("target installation directory is locked by another process ({owner})")]
    TargetLocked { owner: String },
    #[error(
        "unresolved transaction '{tx_id}' ({state}) blocks writes on this installation: {detail}"
    )]
    UnresolvedTransaction {
        tx_id: String,
        state: String,
        detail: String,
    },
    #[error("recovery blocked due to external file modification: {0}")]
    RecoveryBlockedExternalChange(String),
    #[error("baseline state '{state:?}' refuses operation: {detail}")]
    BaselineBlocked {
        state: crate::InstallBaselineState,
        signature_failed: bool,
        detail: String,
    },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, InstallStateError>;

/// Preserve installation API error categories without adding installation policy to asar-core.
impl From<asar_core::AsarError> for InstallStateError {
    fn from(error: asar_core::AsarError) -> Self {
        match error {
            asar_core::AsarError::InvalidArchive(value) => Self::InvalidArchive(value),
            asar_core::AsarError::UnsafePath(value) => Self::UnsafePath(value),
            asar_core::AsarError::EntryNotFound(value) => Self::EntryNotFound(value),
            asar_core::AsarError::UnpackedSidecarMissing(value) => {
                Self::UnpackedSidecarMissing(value)
            }
            asar_core::AsarError::IntegrityMarkerNotFound(value) => {
                Self::IntegrityMarkerNotFound(value)
            }
            asar_core::AsarError::ValidationFailed(value) => Self::ValidationFailed(value),
            asar_core::AsarError::Io(value) => Self::Io(value),
            asar_core::AsarError::Json(value) => Self::Json(value),
        }
    }
}

impl From<tx_engine::TxError> for InstallStateError {
    fn from(error: tx_engine::TxError) -> Self {
        match error {
            tx_engine::TxError::CommitGate(error) => Self::CommitGate(error),
            tx_engine::TxError::UnsafePath(value) => Self::UnsafePath(value),
            tx_engine::TxError::EntryNotFound(value) => Self::EntryNotFound(value),
            tx_engine::TxError::ValidationFailed(value) => Self::ValidationFailed(value),
            tx_engine::TxError::TargetLocked { owner } => Self::TargetLocked { owner },
            tx_engine::TxError::UnresolvedTransaction {
                tx_id,
                state,
                detail,
            } => Self::UnresolvedTransaction {
                tx_id,
                state,
                detail,
            },
            tx_engine::TxError::RecoveryBlockedExternalChange(value) => {
                Self::RecoveryBlockedExternalChange(value)
            }
            tx_engine::TxError::Io(value) => Self::Io(value),
            tx_engine::TxError::Json(value) => Self::Json(value),
        }
    }
}
