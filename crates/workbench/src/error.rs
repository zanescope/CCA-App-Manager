//! Stable failure categories at the workbench and desktop boundaries.
use std::{fmt, io};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    ProcessRunning,
    OperationBusy,
    InstallIdConflict,
    L4ConfirmationRequired,
    ManualReviewRequired,
    SignatureFailed,
    IntegrityMismatch,
    UnsafePath,
    Permission,
    CredentialStoreFull,
    CredentialStoreUnavailable,
    Timeout,
    Network,
    PreconditionFailed,
    OperationCancelled,
    Unknown,
}

/// Carries its category from the decision point; the detail is only for display or audit.
#[derive(Debug, Clone)]
pub struct WorkbenchError {
    pub code: ErrorCode,
    pub message: String,
    // A failed planning precondition may allow a second layer to proceed.
    // An unfinished signature check must end the entire recovery pass.
    pub(crate) signature_pending: bool,
}

impl WorkbenchError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            signature_pending: false,
        }
    }
    pub(crate) fn from_state(e: &electron_state::InstallStateError, message: String) -> Self {
        use electron_state::InstallStateError;
        let signature_pending = match e {
            InstallStateError::SignatureUnavailable(_) => true,
            InstallStateError::CommitGate(inner) => inner
                .downcast_ref::<Self>()
                .is_some_and(|error| error.signature_pending),
            _ => false,
        };
        Self {
            code: state_code(e),
            message,
            signature_pending,
        }
    }
    pub fn context(mut self, detail: impl fmt::Display) -> Self {
        self.message = format!("{detail}: {}", self.message);
        self
    }
    pub fn precondition(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::PreconditionFailed, message)
    }
    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unknown, message)
    }
    pub fn cancelled() -> Self {
        Self::new(
            ErrorCode::OperationCancelled,
            crate::operation_guard::OPERATION_CANCELLED,
        )
    }
}

impl fmt::Display for WorkbenchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WorkbenchError {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: ErrorCode,
    pub message: String,
}

impl From<WorkbenchError> for IpcError {
    fn from(error: WorkbenchError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

fn io_code(error: &io::Error) -> ErrorCode {
    match error.kind() {
        io::ErrorKind::PermissionDenied => ErrorCode::Permission,
        io::ErrorKind::TimedOut => ErrorCode::Timeout,
        _ => ErrorCode::Unknown,
    }
}

fn tx_code(error: &tx_engine::TxError) -> ErrorCode {
    use tx_engine::TxError::*;
    match error {
        CommitGate(error) => error
            .downcast_ref::<WorkbenchError>()
            .map(|e| e.code)
            .or_else(|| {
                error
                    .downcast_ref::<connections::ConnectionError>()
                    .map(connection_code)
            })
            .unwrap_or(ErrorCode::Unknown),
        UnsafePath(_) => ErrorCode::UnsafePath,
        TargetLocked { .. } => ErrorCode::OperationBusy,
        UnresolvedTransaction { .. } | RecoveryBlockedExternalChange(_) => {
            ErrorCode::ManualReviewRequired
        }
        EntryNotFound(_) | ValidationFailed(_) => ErrorCode::PreconditionFailed,
        Io(e) => io_code(e),
        Json(_) => ErrorCode::Unknown,
    }
}

fn connection_code(error: &connections::ConnectionError) -> ErrorCode {
    use connections::ConnectionError::*;
    match error {
        Invalid | Conflict | LastProfileInUse | Endpoint | ManagedDesktop => {
            ErrorCode::PreconditionFailed
        }
        Pending => ErrorCode::ManualReviewRequired,
        Busy => ErrorCode::ProcessRunning,
        VaultFull => ErrorCode::CredentialStoreFull,
        Vault(_) => ErrorCode::CredentialStoreUnavailable,
        Io(err) => io_code(err),
        Transaction(err) => tx_code(err),
    }
}

impl From<connections::ConnectionError> for WorkbenchError {
    fn from(error: connections::ConnectionError) -> Self {
        if let connections::ConnectionError::Transaction(tx_engine::TxError::CommitGate(source)) =
            error
        {
            return match source.downcast::<WorkbenchError>() {
                Ok(guard) => *guard,
                Err(source) => match source.downcast::<connections::ConnectionError>() {
                    Ok(guard) => Self::from(*guard),
                    Err(_) => Self::precondition("连接配置最终核验失败，请重新预览。"),
                },
            };
        }
        Self::new(connection_code(&error), error.to_string())
    }
}

impl From<tx_engine::TxError> for WorkbenchError {
    fn from(e: tx_engine::TxError) -> Self {
        Self::new(tx_code(&e), e.to_string())
    }
}
impl From<io::Error> for WorkbenchError {
    fn from(e: io::Error) -> Self {
        Self::new(io_code(&e), e.to_string())
    }
}
impl From<serde_json::Error> for WorkbenchError {
    fn from(e: serde_json::Error) -> Self {
        Self::unknown(e.to_string())
    }
}
fn installer_code(error: &installer::InstallerError) -> ErrorCode {
    use installer::InstallerError::*;
    match error {
        Cancelled => ErrorCode::OperationCancelled,
        Hook(error) => error
            .downcast_ref::<WorkbenchError>()
            .map(|e| e.code)
            .unwrap_or(ErrorCode::Unknown),
        InstallIdConflict(_) => ErrorCode::InstallIdConflict,
        L4ConfirmationRequired => ErrorCode::L4ConfirmationRequired,
        ManualReviewRequired(_) => ErrorCode::ManualReviewRequired,
        UnsafePath(_) => ErrorCode::UnsafePath,
        ManifestTrustMismatch { .. } | IntegrityMismatch(_) => ErrorCode::IntegrityMismatch,
        AllSourcesFailed { last, .. } => last
            .as_deref()
            .map(installer_code)
            .unwrap_or(ErrorCode::Network),
        Dns | RedirectBlocked(_) | BadResponse(_) => ErrorCode::Network,
        InvalidUrl(msg) if msg.contains("网络地址") || msg.contains("解析") => {
            ErrorCode::Network
        }
        Http(e) if e.is_timeout() => ErrorCode::Timeout,
        Http(_) => ErrorCode::Network,
        ResumeUnsupported(_)
        | InvalidManifest(_)
        | InvalidUrl(_)
        | InvalidArchive(_)
        | PreconditionFailed(_) => ErrorCode::PreconditionFailed,
        Io(e) => io_code(e),
        Tx(e) => tx_code(e),
        Json(_) => ErrorCode::Unknown,
    }
}

impl From<installer::InstallerError> for WorkbenchError {
    fn from(error: installer::InstallerError) -> Self {
        if matches!(error, installer::InstallerError::Cancelled) {
            return Self::cancelled();
        }
        Self::new(installer_code(&error), error.to_string())
    }
}

pub(crate) fn state_code(e: &electron_state::InstallStateError) -> ErrorCode {
    use electron_state::InstallStateError::*;
    match e {
        CommitGate(error) => error
            .downcast_ref::<WorkbenchError>()
            .map(|e| e.code)
            .unwrap_or(ErrorCode::Unknown),
        SignatureFailed(_) => ErrorCode::SignatureFailed,
        SignatureUnavailable(_) => ErrorCode::PreconditionFailed,
        UnsafePath(_) => ErrorCode::UnsafePath,
        TargetLocked { .. } => ErrorCode::OperationBusy,
        UnresolvedTransaction { .. } | RecoveryBlockedExternalChange(_) => {
            ErrorCode::ManualReviewRequired
        }
        BackupIntegrityMismatch { .. } | IntegrityMarkerNotFound(_) | ValidationFailed(_) => {
            ErrorCode::IntegrityMismatch
        }
        BaselineBlocked {
            signature_failed: true,
            ..
        } => ErrorCode::SignatureFailed,
        BaselineBlocked { .. }
        | InvalidArchive(_)
        | EntryNotFound(_)
        | UnpackedSidecarMissing(_)
        | MissingBackup(_)
        | IncompatibleBackup(_) => ErrorCode::PreconditionFailed,
        Io(e) => io_code(e),
        Json(_) => ErrorCode::Unknown,
    }
}
impl From<electron_state::InstallStateError> for WorkbenchError {
    fn from(e: electron_state::InstallStateError) -> Self {
        Self::from_state(&e, e.to_string())
    }
}
impl From<asar_core::AsarError> for WorkbenchError {
    fn from(e: asar_core::AsarError) -> Self {
        Self::from(electron_state::InstallStateError::from(e))
    }
}
impl From<i18n_pack::PackError> for WorkbenchError {
    fn from(e: i18n_pack::PackError) -> Self {
        use i18n_pack::PackError::*;
        let code = match &e {
            Sha256Mismatch { .. } => ErrorCode::IntegrityMismatch,
            UnsafeManifestPath(_) => ErrorCode::UnsafePath,
            Io(e) => io_code(e),
            Json(_) => ErrorCode::Unknown,
            UnsupportedPack { .. } | ManifestMetadataMismatch { .. } | LintFailed(..) => {
                ErrorCode::PreconditionFailed
            }
        };
        Self::new(code, e.to_string())
    }
}

impl From<adapter_codex::CodexError> for WorkbenchError {
    fn from(e: adapter_codex::CodexError) -> Self {
        use adapter_codex::CodexError::*;
        let detail = e.to_string();
        let code = match e {
            Asar(e) => Self::from(e).code,
            Io(e) => io_code(&e),
            Json(_) => ErrorCode::Unknown,
            AmbiguousI18nGate(_)
            | NoPatchTargetsFound
            | InvalidPack(_)
            | TomlParse(_)
            | InvalidTomlStructure(_)
            | InvalidLocaleState(_)
            | InvalidPortableSource(_)
            | InvalidPortableDestination(_) => ErrorCode::PreconditionFailed,
        };
        Self::new(code, detail)
    }
}
impl From<adapter_claude::ClaudeError> for WorkbenchError {
    fn from(e: adapter_claude::ClaudeError) -> Self {
        let detail = e.to_string();
        let code = match e {
            adapter_claude::ClaudeError::Asar(e) => Self::from(e).code,
            adapter_claude::ClaudeError::InvalidPack(_)
            | adapter_claude::ClaudeError::NoPatchTargetsFound => ErrorCode::PreconditionFailed,
        };
        Self::new(code, detail)
    }
}
impl From<adapter_antigravity::AntigravityError> for WorkbenchError {
    fn from(e: adapter_antigravity::AntigravityError) -> Self {
        let detail = e.to_string();
        use adapter_antigravity::AntigravityError::*;
        let code = match e {
            Asar(e) => Self::from(e).code,
            InvalidPack(_)
            | AmbiguousPreloadEntrypoints(_)
            | MissingPreloadEntrypoint
            | UnverifiedAppBuild
            | CorruptSentinelBlock(_)
            | InvalidGatewayConfig(_)
            | PortalAnchorMissing(_) => ErrorCode::PreconditionFailed,
        };
        Self::new(code, detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_variants_control_codes_even_with_identical_misleading_detail() {
        const DETAIL: &str = "正在运行 / signature / SHA-256 / L4 / timed out / unsafe path";
        let cases = [
            (
                WorkbenchError::from(tx_engine::TxError::TargetLocked {
                    owner: DETAIL.into(),
                }),
                ErrorCode::OperationBusy,
            ),
            (
                WorkbenchError::from(tx_engine::TxError::RecoveryBlockedExternalChange(
                    DETAIL.into(),
                )),
                ErrorCode::ManualReviewRequired,
            ),
            (
                WorkbenchError::from(installer::InstallerError::InstallIdConflict(DETAIL.into())),
                ErrorCode::InstallIdConflict,
            ),
            (
                WorkbenchError::from(installer::InstallerError::L4ConfirmationRequired),
                ErrorCode::L4ConfirmationRequired,
            ),
            (
                WorkbenchError::from(installer::InstallerError::IntegrityMismatch(DETAIL.into())),
                ErrorCode::IntegrityMismatch,
            ),
            (
                WorkbenchError::from(installer::InstallerError::UnsafePath(DETAIL.into())),
                ErrorCode::UnsafePath,
            ),
            (
                WorkbenchError::from(installer::InstallerError::PreconditionFailed(DETAIL.into())),
                ErrorCode::PreconditionFailed,
            ),
            (
                WorkbenchError::from(installer::InstallerError::Cancelled),
                ErrorCode::OperationCancelled,
            ),
            (
                WorkbenchError::from(io::Error::new(io::ErrorKind::PermissionDenied, DETAIL)),
                ErrorCode::Permission,
            ),
            (
                WorkbenchError::from(io::Error::new(io::ErrorKind::TimedOut, DETAIL)),
                ErrorCode::Timeout,
            ),
            (
                WorkbenchError::from(connections::ConnectionError::VaultFull),
                ErrorCode::CredentialStoreFull,
            ),
            (
                WorkbenchError::from(connections::ConnectionError::Vault(DETAIL.into())),
                ErrorCode::CredentialStoreUnavailable,
            ),
            (
                WorkbenchError::from(tx_engine::TxError::CommitGate(Box::new(
                    connections::ConnectionError::VaultFull,
                ))),
                ErrorCode::CredentialStoreFull,
            ),
            (WorkbenchError::unknown(DETAIL), ErrorCode::Unknown),
        ];
        for (error, expected) in cases {
            let wire = serde_json::to_value(IpcError::from(error)).unwrap();
            let decoded: IpcError = serde_json::from_value(wire).unwrap();
            assert_eq!(decoded.code, expected);
            assert!(!decoded.message.is_empty());
        }
        let aggregate = installer::InstallerError::AllSourcesFailed {
            detail: DETAIL.into(),
            last: Some(Box::new(installer::InstallerError::IntegrityMismatch(
                "test".into(),
            ))),
        };
        assert_eq!(
            WorkbenchError::from(aggregate).code,
            ErrorCode::IntegrityMismatch
        );
    }
}
