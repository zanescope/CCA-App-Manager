//! Configuration switching for an explicitly selected local client profile.
use std::fmt;
use zeroize::Zeroizing;

pub struct SecretBytes(Zeroizing<Vec<u8>>);
impl SecretBytes {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
}
impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("管理员配置接管了 Claude Desktop，或系统无法确认本地配置的优先级。")]
    ManagedDesktop,
    #[error("系统凭据库存储空间不足。")]
    VaultFull,
    #[error("系统凭据存储不可用：{0}")]
    Vault(String),
    #[error("连接配置或槽位记录无法验证。")]
    Invalid,
    #[error("配置在预览后发生变化，请重新预览或核对未决切换。")]
    Conflict,
    #[error("请先切回官方，再删除最后一个档案。")]
    LastProfileInUse,
    #[error("此发行版未授权这个服务商地址。")]
    Endpoint,
    #[error("客户端正在使用配置，或当前操作不允许写入。")]
    Busy,
    #[error("存在未完成的连接切换，请先恢复。")]
    Pending,
    #[error("连接事务未能完成文件读写。")]
    Io(#[from] std::io::Error),
    #[error("连接事务的持久化或加锁操作失败。")]
    Transaction(#[from] tx_engine::TxError),
}

mod compatible_profiles;
mod desktop_policy;
mod public_import;
pub use compatible_profiles::compatible_profiles;
pub use desktop_policy::require_local_desktop_configuration;
pub use public_import::local_profiles;
mod switch;
pub use profiles::{Client, ProviderProfile};
pub use switch::{
    require_no_pending_switch, CodexHistorySummary, CodexHistorySyncResult, CodexLiveCommit,
    CodexLiveEdit, ConnectionEngine, ConnectionStatus, EndpointPolicy, FieldChange, FileChange,
    OfficialProfile, PortalKeyTarget, PortalProbeContext, PortalProbeCredential, ProfileChoice,
    ProfileEntry, SavedConnectionProfile, Selection, Slot, SwitchPreview,
};

impl From<profiles::ProfileError> for ConnectionError {
    fn from(value: profiles::ProfileError) -> Self {
        match value {
            profiles::ProfileError::Invalid(_) => Self::Invalid,
            profiles::ProfileError::Conflict(_) => Self::Conflict,
        }
    }
}
impl From<history::HistoryError> for ConnectionError {
    fn from(value: history::HistoryError) -> Self {
        match value {
            history::HistoryError::Conflict => Self::Conflict,
            history::HistoryError::Io(e) => Self::Io(e),
            history::HistoryError::Database(ref e)
                if matches!(
                    e.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                Self::Busy
            }
            _ => Self::Invalid,
        }
    }
}
pub mod claude_history;
pub mod history;
pub mod profiles;
pub mod vault;
