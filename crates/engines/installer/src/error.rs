//! Error types for the full-lifecycle `installer` engine.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

#[derive(Debug, thiserror::Error)]
pub enum InstallerError {
    #[error("操作已取消")]
    Cancelled,
    #[error("网络请求失败：主机解析失败")]
    Dns,
    #[error("软件清单校验失败：{0}")]
    InvalidManifest(String),
    #[error("软件清单信任摘要不匹配：期望 {expected}，实际 {actual}")]
    ManifestTrustMismatch { expected: String, actual: String },
    #[error("下载地址不安全或格式无效：{0}")]
    InvalidUrl(String),
    #[error("下载重定向被拦截：{0}")]
    RedirectBlocked(String),
    #[error("全部候选下载源均失败：{detail}")]
    AllSourcesFailed {
        detail: String,
        #[source]
        last: Option<Box<InstallerError>>,
    },
    #[error("当前线路不支持从第 {0} 字节续传，已保留下载进度")]
    ResumeUnsupported(u64),
    #[error("{0}")]
    BadResponse(String),
    #[error("安装包完整性校验失败：{0}")]
    IntegrityMismatch(String),
    #[error("压缩包格式无效或存在路径风险：{0}")]
    InvalidArchive(String),
    #[error("不安全的目标路径或符号链接越界：{0}")]
    UnsafePath(String),
    #[error("操作前置条件未满足：{0}")]
    PreconditionFailed(String),
    #[error("{0}")]
    InstallIdConflict(String),
    #[error("{0}")]
    Hook(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("需要人工确认或处理：{0}")]
    ManualReviewRequired(String),
    #[error("需要二次确认后才能删除 L4 用户配置与聊天记录")]
    L4ConfirmationRequired,
    #[error("底层事务或锁错误：{0}")]
    Tx(#[from] tx_engine::TxError),
    #[error("网络错误：{0}")]
    Http(#[from] reqwest::Error),
    #[error("文件读写错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 解析错误：{0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, InstallerError>;
