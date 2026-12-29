//! Pure transformations of the selected client's documented configuration files.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

mod antigravity;
mod claude;
mod codex;
mod json;

pub(crate) use claude::{
    desktop_applied_entry_rel_path, desktop_gateway, desktop_gateway_matches, desktop_is_official,
    displaced_gateway, interrupted_desktop_official, observed_desktop_gateway,
    reselected_desktop_baseline, DesktopRetirement, DormantGateway, GATEWAY as DESKTOP_GATEWAY,
};
pub(crate) use codex::{
    codex_live_route, is_official_auth, portal_config_identity, CodexRoute,
    MAX_CODEX_CONTEXT_WINDOW, MIN_CODEX_CONTEXT_WINDOW,
};
pub use codex::{official_history_provider, CODEX_PROVIDER_ID};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ts_rs::TS)]
#[ts(rename = "ConnectionClient")]
#[serde(rename_all = "kebab-case")]
pub enum Client {
    Codex,
    ClaudeCode,
    ClaudeDesktop,
    Antigravity,
}

impl<'de> Deserialize<'de> for Client {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let invalid = || serde::de::Error::custom("无效的客户端标识");
        match String::deserialize(deserializer)
            .map_err(|_| invalid())?
            .as_str()
        {
            "codex" => Ok(Client::Codex),
            "claude-code" => Ok(Client::ClaudeCode),
            "claude-desktop" => Ok(Client::ClaudeDesktop),
            "antigravity" => Ok(Client::Antigravity),
            _ => Err(invalid()),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct ProviderProfile {
    pub base_url: String,
    pub model: String,
    pub sonnet_model: Option<String>,
    pub opus_model: Option<String>,
    pub haiku_model: Option<String>,
    pub subagent_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
}

/// Paths relative to the selected client root. A missing file is represented by None.
pub type ProfileFiles = BTreeMap<String, Option<Vec<u8>>>;

/// Live selectors and the one credential field written by a managed provider switch.
pub(crate) struct ProbeRoute {
    pub base_url: String,
    pub token: Option<zeroize::Zeroizing<String>>,
    wire_protocol: Option<&'static str>,
}

impl ProbeRoute {
    fn new(base_url: &str, token: Option<&str>) -> Self {
        Self {
            base_url: base_url.to_owned(),
            token: token.map(|s| zeroize::Zeroizing::new(s.to_owned())),
            wire_protocol: None,
        }
    }

    pub fn matches_profile(&self, client: Client, profile: &ProviderProfile) -> bool {
        let base = base_url_without_v1(&profile.base_url);
        match client {
            Client::ClaudeDesktop => self.base_url == base,
            Client::Codex => self.base_url.strip_suffix("/v1") == Some(base),
            Client::Antigravity => antigravity::normalize_wire_protocol(
                profile.wire_protocol.as_deref(),
            )
            .is_ok_and(|proto| {
                self.wire_protocol == Some(proto)
                    && self.base_url == antigravity::normalize_gateway_url(&profile.base_url, proto)
            }),
            Client::ClaudeCode => false,
        }
    }
}

pub(crate) use antigravity::{
    antigravity_probe_route, portal_config_identity as antigravity_portal_identity,
};
pub(crate) use claude::desktop_probe_route;
pub(crate) use codex::codex_probe_route;

/// Change a single credential on an already selected route. Never import a
/// host, selector or model from the window requesting the edit.
pub(crate) fn replace_portal_key(
    client: Client,
    files: &mut ProfileFiles,
    profile: &ProviderProfile,
    key: &str,
) -> Result<(), ProfileError> {
    let route = match client {
        Client::Codex => codex_probe_route(file(files, "config.toml")?)?,
        Client::ClaudeDesktop => desktop_probe_route(files)?,
        Client::Antigravity => antigravity_probe_route(files)?,
        _ => None,
    };
    if !route.is_some_and(|r| r.matches_profile(client, profile)) {
        return Err(ProfileError::Conflict("gateway"));
    }
    let invalid = || ProfileError::Invalid("gateway");
    if client == Client::Codex {
        codex::replace_codex_portal_key(files, key)?;
    } else {
        let desktop = client == Client::ClaudeDesktop;
        let path = if desktop {
            claude::GATEWAY
        } else {
            antigravity::CONFIG
        };
        let mut config: serde_json::Value =
            serde_json::from_slice(file(files, path)?.ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
        if desktop {
            config["inferenceGatewayApiKey"] = key.into();
        } else {
            config["gateway"]["apiKey"] = key.into();
        }
        files.insert(
            path.into(),
            Some(serde_json::to_vec_pretty(&config).map_err(|_| invalid())?),
        );
    }
    Ok(())
}

// The caller already verified the live gateway with replace_portal_key.
pub(crate) fn replace_portal_models(
    client: Client,
    files: &mut ProfileFiles,
    profile: &ProviderProfile,
) -> Result<(), ProfileError> {
    let path = match client {
        Client::Codex => return codex::replace_portal_model(files, &profile.model),
        Client::ClaudeDesktop => claude::GATEWAY,
        Client::Antigravity => antigravity::CONFIG,
        Client::ClaudeCode => return Err(ProfileError::Invalid("client")),
    };
    let invalid = || ProfileError::Invalid(path);
    let mut config: serde_json::Value =
        serde_json::from_slice(file(files, path)?.ok_or_else(invalid)?).map_err(|_| invalid())?;
    if client == Client::ClaudeDesktop {
        config["inferenceModels"] = claude::models(profile)?.into();
    } else {
        if !config["models"].is_null() && !config["models"].is_object() {
            return Err(invalid());
        }
        config["models"]["defaultModelId"] = profile.model.clone().into();
    }
    files.insert(
        path.into(),
        Some(serde_json::to_vec_pretty(&config).map_err(|_| invalid())?),
    );
    Ok(())
}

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
        Client::Antigravity => &[antigravity::CONFIG],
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

/// The native clients receive the supplied URL text. Reject spellings that a URL
/// parser would silently repair before comparing its host with the build policy.
pub(crate) fn endpoint_url(raw: &str) -> Result<url::Url, ProfileError> {
    if let Some(local) = endpoint_policy::loopback_http(raw) {
        return Ok(local);
    }
    let invalid = || ProfileError::Invalid("base_url");
    let (scheme, remainder) = raw.split_once("://").ok_or_else(invalid)?;
    let authority = remainder.split('/').next().unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || authority.contains('@')
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(invalid());
    }
    let url = url::Url::parse(raw).map_err(|_| invalid())?;
    if url.host().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || authority.ends_with(':')
        || url.port() == Some(0)
    {
        return Err(invalid());
    }
    Ok(url)
}

pub(crate) fn public_endpoint_url(raw: &str) -> Result<url::Url, ProfileError> {
    let url = endpoint_url(raw)?;
    let authority = raw
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next());
    if url.scheme() != "https" || !authority.is_some_and(endpoint_policy::is_public_authority) {
        return Err(ProfileError::Invalid("base_url"));
    }
    Ok(url)
}

/// Reuse the owned gateway only when the recorded previous provider proves its identity.
pub fn provider_with_previous(
    client: Client,
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    previous: Option<(&ProfileFiles, &str)>,
) -> Result<ProfileFiles, ProfileError> {
    render_provider(
        client,
        current,
        profile,
        api_key,
        ProviderContext {
            previous,
            ..Default::default()
        },
    )
}

pub fn validate_provider_inputs(
    profile: &ProviderProfile,
    api_key: &str,
) -> Result<(), ProfileError> {
    let url = endpoint_url(&profile.base_url)?;
    // The host is separately protected in preview::public_host. Check the
    // path even if the user elects to save after a failed verification.
    if privacy_redact::endpoint_fields_contain_known_secret(&url, &[api_key]) {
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
    if let Some(protocol) = profile.wire_protocol.as_deref() {
        antigravity::normalize_wire_protocol(Some(protocol))?;
    }
    if let Some(window) = profile.context_window {
        if !(codex::MIN_CODEX_CONTEXT_WINDOW..=codex::MAX_CODEX_CONTEXT_WINDOW).contains(&window) {
            return Err(ProfileError::Invalid("context_window"));
        }
    }
    Ok(())
}

pub(crate) fn desktop_dormant_provider(
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    previous: Option<(&ProfileFiles, &str)>,
    dormant: Option<&DormantGateway>,
    applied_entry: Option<&[u8]>,
) -> Result<ProfileFiles, ProfileError> {
    validate_provider_inputs(profile, api_key)?;
    claude::desktop_dormant_provider(current, profile, api_key, previous, dormant, applied_entry)
}

#[derive(Default)]
pub(crate) struct ProviderContext<'a> {
    pub previous: Option<(&'a ProfileFiles, &'a str)>,
    pub dormant: Option<&'a DormantGateway>,
    pub applied_entry: Option<&'a [u8]>,
    pub codex_provider_name: Option<&'a str>,
}

pub(crate) fn render_provider(
    client: Client,
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    context: ProviderContext<'_>,
) -> Result<ProfileFiles, ProfileError> {
    validate_provider_inputs(profile, api_key)?;
    match client {
        Client::Codex => codex::provider(current, profile, api_key, context.codex_provider_name),
        Client::ClaudeCode => claude::code_provider(current, profile, api_key),
        Client::ClaudeDesktop => claude::desktop_provider(
            current,
            profile,
            api_key,
            context.previous,
            context.dormant,
            context.applied_entry,
        ),
        Client::Antigravity => antigravity::provider(current, profile, api_key),
    }
}

/// Whether this local configuration currently selects the subscription route.
pub fn validate_official(client: Client, current: &ProfileFiles) -> Result<(), ProfileError> {
    validate_official_with_entry(client, current, None)
}

pub(crate) fn validate_official_with_entry(
    client: Client,
    current: &ProfileFiles,
    applied_entry: Option<&[u8]>,
) -> Result<(), ProfileError> {
    match client {
        Client::Codex => official_history_provider(current).map(|_| ()),
        Client::ClaudeCode | Client::ClaudeDesktop => {
            claude::validate_official_with_entry(client, current, applied_entry)
        }
        Client::Antigravity => antigravity::validate_official(current),
    }
}

pub fn official(
    client: Client,
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
) -> Result<ProfileFiles, ProfileError> {
    restore(client, current, saved, applied, RestoreContext::default())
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
    restore(
        client,
        current,
        saved,
        applied,
        RestoreContext {
            key: Some(key),
            ..Default::default()
        },
    )
}

#[derive(Default)]
pub(crate) struct RestoreContext<'a> {
    pub key: Option<&'a str>,
    pub last_provider: Option<&'a str>,
    pub applied_entry: Option<&'a [u8]>,
    // The pure API receives the direct result of provider(). Persisted
    // receipts additionally carry the profile that authorized this write.
    pub profile: Option<&'a ProviderProfile>,
}

pub(crate) fn restore(
    client: Client,
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
    context: RestoreContext<'_>,
) -> Result<ProfileFiles, ProfileError> {
    match client {
        Client::Codex => codex::official(
            current,
            saved,
            applied,
            context.profile.is_none_or(|p| p.context_window.is_some()),
        ),
        Client::ClaudeCode | Client::ClaudeDesktop => claude::official(
            client,
            current,
            saved,
            applied,
            context.key,
            context.last_provider,
            context.applied_entry,
        ),
        Client::Antigravity => antigravity::official(current, saved, applied),
    }
}

fn base_url_without_v1(url: &str) -> &str {
    // Legacy profiles can already contain more than one version suffix.
    let mut base = url;
    loop {
        let stripped = endpoint_policy::without_v1(base);
        if stripped.len() == base.len() {
            return base;
        }
        base = stripped;
    }
}

#[cfg(test)]
mod tests;

// Read-only recognition only. A control-shaped value is never metadata.
fn timestamp_key(key: &str) -> bool {
    matches!(key, "updatedAt" | "createdAt" | "updated_at" | "created_at")
}

fn host_timestamp(key: &str, text: Option<&str>, number: Option<u64>) -> bool {
    timestamp_key(key)
        && (number.is_some()
            || text
                .is_some_and(|s| !s.is_empty() && s.len() <= 64 && !s.contains(char::is_control)))
}
