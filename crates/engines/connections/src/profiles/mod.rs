//! Pure transformations of the selected client's documented configuration files.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

mod claude;
mod codex;

pub(crate) use codex::is_official_auth;
pub use codex::{official_history_provider, CODEX_PROVIDER_ID};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Client {
    Codex,
    ClaudeCode,
    ClaudeDesktop,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderProfile {
    pub base_url: String,
    pub model: String,
    pub sonnet_model: Option<String>,
    pub opus_model: Option<String>,
    pub haiku_model: Option<String>,
    pub subagent_model: Option<String>,
}

/// Paths relative to the selected client root. A missing file is represented by None.
pub type ProfileFiles = BTreeMap<String, Option<Vec<u8>>>;

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("无法识别客户端配置格式：{0}")]
    Invalid(&'static str),
    #[error("客户端配置与已记录的槽位存在冲突：{0}")]
    Conflict(&'static str),
}

pub fn paths(client: Client) -> &'static [&'static str] {
    match client {
        Client::Codex => &["config.toml", "auth.json"],
        Client::ClaudeCode => &[claude::SETTINGS],
        Client::ClaudeDesktop => &[claude::GATEWAY, claude::META, claude::DESKTOP],
    }
}

fn file<'a>(files: &'a ProfileFiles, name: &'static str) -> Result<Option<&'a [u8]>, ProfileError> {
    files
        .get(name)
        .map(|data| data.as_deref())
        .ok_or(ProfileError::Invalid(name))
}

pub fn provider(
    client: Client,
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
) -> Result<ProfileFiles, ProfileError> {
    provider_with_previous(client, current, profile, api_key, None)
}

/// Reuse the owned gateway only when the recorded previous provider proves its identity.
pub fn provider_with_previous(
    client: Client,
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    previous: Option<(&ProfileFiles, &str)>,
) -> Result<ProfileFiles, ProfileError> {
    let url = url::Url::parse(&profile.base_url).map_err(|_| ProfileError::Invalid("base_url"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || profile.base_url.trim() != profile.base_url
        || profile.base_url.chars().any(char::is_control)
    {
        return Err(ProfileError::Invalid("base_url"));
    }
    if api_key.trim().is_empty() || api_key.chars().any(char::is_control) {
        return Err(ProfileError::Invalid("api_key"));
    }
    for model in std::iter::once(Some(&profile.model))
        .chain([
            profile.sonnet_model.as_ref(),
            profile.opus_model.as_ref(),
            profile.haiku_model.as_ref(),
            profile.subagent_model.as_ref(),
        ])
        .flatten()
    {
        if model.trim().is_empty() || model.trim() != model || model.chars().any(char::is_control) {
            return Err(ProfileError::Invalid("model"));
        }
    }
    match client {
        Client::Codex => codex::provider(current, profile, api_key),
        Client::ClaudeCode => claude::code_provider(current, profile, api_key),
        Client::ClaudeDesktop => claude::desktop_provider(current, profile, api_key, previous),
    }
}

/// Whether this local configuration currently selects the subscription route.
pub fn validate_official(client: Client, current: &ProfileFiles) -> Result<(), ProfileError> {
    match client {
        Client::Codex => official_history_provider(current).map(|_| ()),
        Client::ClaudeCode | Client::ClaudeDesktop => claude::validate_official(client, current),
    }
}

pub fn official(
    client: Client,
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
) -> Result<ProfileFiles, ProfileError> {
    restore(client, current, saved, applied, None)
}

/// The engine supplies the stored provider key to distinguish an unused plaintext
/// desktop gateway from a credential that the native client has already encrypted.
pub fn official_with_key(
    client: Client,
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
    key: &str,
) -> Result<ProfileFiles, ProfileError> {
    restore(client, current, saved, applied, Some(key))
}

fn restore(
    client: Client,
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
    key: Option<&str>,
) -> Result<ProfileFiles, ProfileError> {
    match client {
        Client::Codex => codex::official(current, saved, applied),
        Client::ClaudeCode | Client::ClaudeDesktop => {
            claude::official(client, current, saved, applied, key)
        }
    }
}

fn base_url_without_v1(url: &str) -> &str {
    // Split at the authority so a host literally named "v1" is never trimmed.
    let path_start = url
        .find("://")
        .and_then(|i| url[i + 3..].find('/').map(|j| i + 3 + j));
    let Some(start) = path_start else { return url };
    let mut end = url.trim_end_matches('/').len();
    while url
        .get(start..end)
        .is_some_and(|path| path.ends_with("/v1"))
    {
        end = url[..end - 3].trim_end_matches('/').len();
    }
    &url[..end]
}

#[cfg(test)]
mod tests;
