//! OS links describe drafts. A provider sent to the user's chosen CC Switch
//! handler can be saved on confirmation, but cannot enter the switch flow.
use super::{ConnectionRequest, OwnedSelection};
use crate::flavor::BuildFlavor;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;
use workbench::{ConnectionClient, IpcError, ProviderProfile, WorkbenchError};
use zeroize::Zeroizing;

const MAX_LINK_BYTES: usize = 8192;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionImportKind {
    Official,
    SavedProvider,
    Provider,
    PortalStatus,
    Rejected,
}

#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PendingConnectionImport {
    pub id: String,
    pub client: Option<ConnectionClient>,
    pub kind: ConnectionImportKind,
    pub provider_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub has_api_key: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preview_on_open: Option<bool>,
}

/// Input only. A malformed IPC value must never be echoed by Tauri's deserializer.
pub struct ImportApiKey(Zeroizing<String>);
impl<'de> Deserialize<'de> for ImportApiKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let invalid = || serde::de::Error::custom("导入密钥格式无效");
        let key = Zeroizing::<String>::deserialize(deserializer).map_err(|_| invalid())?;
        if key.len() > 8192 || key.trim().is_empty() || key.chars().any(char::is_control) {
            return Err(invalid());
        }
        Ok(Self(key))
    }
}

/// Public fields only. Serde's remote derive supplies the field parser while the
/// IPC deserializer below suppresses unknown field names and rejected values.
#[derive(Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[serde(remote = "Self")]
pub struct CcSwitchProvider {
    pub app: String,
    pub endpoint: String,
    #[ts(optional = nullable)]
    pub model: Option<String>,
    #[ts(optional = nullable)]
    pub sonnet_model: Option<String>,
    #[ts(optional = nullable)]
    pub opus_model: Option<String>,
    #[ts(optional = nullable)]
    pub haiku_model: Option<String>,
    #[ts(optional = nullable)]
    pub api_format: Option<String>,
}

impl<'de> Deserialize<'de> for CcSwitchProvider {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::deserialize(deserializer)
            .map_err(|_| serde::de::Error::custom("CC Switch 公开配置格式无效"))
    }
}

/// Pasted profiles and user-confirmed imports use the same local library policy.
pub(crate) fn provided_profile(
    provider: CcSwitchProvider,
    client: ConnectionClient,
    key: ImportApiKey,
    flavor: &BuildFlavor,
) -> Result<ConnectionRequest, IpcError> {
    let draft = ImportDraft::from_cc_switch(provider, flavor)
        .filter(|draft| draft.public.client == Some(client))
        .filter(|draft| draft.accepts_profile_key(&key, flavor))
        .ok_or_else(|| WorkbenchError::precondition("配置无效或与所选客户端不匹配。"))?;
    draft.selection(Some(key))
}

pub(super) struct ImportDraft {
    pub(super) public: PendingConnectionImport,
    pub(super) from_cc_switch: bool,
    profile: Option<ProviderProfile>,
    // Never serialized, put in a preview ticket or used for network verification.
    library_key: Option<ImportApiKey>,
    // A provider's "name" is not the user's key label. Keep the latter native
    // and use it solely for display when a new library entry is confirmed.
    key_name: Option<String>,
    from_portal: bool,
}

impl ImportDraft {
    pub(super) fn from_link(raw: &str, flavor: &BuildFlavor) -> Self {
        let (client, kind, profile, provider_host) = match parse(raw, flavor) {
            Some((client, kind, profile, host)) => (Some(client), kind, profile, host),
            None => (None, ConnectionImportKind::Rejected, None, None),
        };
        let from_portal = matches!(
            raw.split_once('?'),
            Some(("cca://portal" | "cca://portal/", _))
        );
        Self {
            public: PendingConnectionImport {
                id: workbench::next_tx_id("import"),
                client,
                kind,
                provider_host,
                has_api_key: None,
                preview_on_open: (from_portal
                    && (kind == ConnectionImportKind::SavedProvider
                        || (kind == ConnectionImportKind::Official
                            && client == Some(ConnectionClient::Codex))))
                .then_some(true),
            },
            profile,
            library_key: None,
            key_name: None,
            from_portal,
            from_cc_switch: false,
        }
    }

    pub(super) fn from_cc_switch_link(
        raw: &str,
        flavor: &BuildFlavor,
        selected_handler: bool,
    ) -> Option<Self> {
        if !valid_link_text(raw) {
            return None;
        }
        let (route, query) = raw.split_once('?')?;
        let external = match route {
            "ccswitch://v1/import" => true,
            "cca://v1/import" => false,
            _ => return None,
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut fields = serde_json::Map::new();
        let mut supplied_key = None;
        let mut key_name = None;
        for part in query.split('&') {
            let (key, value) = part.split_once('=')?;
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || !seen.insert(key)
            {
                return None;
            }
            // Keep the key out of the public JSON map. Embedded configs, scripts,
            // profile IDs and auto-enable flags are never instructions to this app.
            if external && selected_handler && key == "apiKey" {
                supplied_key = Some(value);
                continue;
            }
            if external && selected_handler && key == "keyName" {
                key_name = decode_field(value);
                continue;
            }
            if external
                && !matches!(
                    key,
                    "resource"
                        | "app"
                        | "endpoint"
                        | "model"
                        | "sonnetModel"
                        | "opusModel"
                        | "haikuModel"
                        | "apiFormat"
                )
            {
                continue;
            }
            if value.is_empty() {
                return None;
            }
            fields.insert(
                key.to_owned(),
                serde_json::Value::String(decode_field(value)?),
            );
        }
        if fields.remove("resource")? != "provider" {
            return None;
        }
        // Discard the display label. It must never identify an existing local profile.
        if let Some(name) = fields.remove("name") {
            let name = name.as_str()?;
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return None;
            }
        }
        // Reuse the exact IPC field set, including deny_unknown_fields.
        let mut provider: CcSwitchProvider =
            serde_json::from_value(serde_json::Value::Object(fields)).ok()?;
        // CC Switch's minimal provider URL may omit a model. A manager entry
        // needs one, so only use an unambiguous preset for this exact route.
        if supplied_key.is_some() && provider.model.is_none() && provider.sonnet_model.is_none() {
            let client_id = match provider.app.as_str() {
                "claude" => "claude-code",
                "claude-desktop" | "codex" => provider.app.as_str(),
                _ => return None,
            };
            let mut matches = flavor.presets.iter().filter(|preset| {
                preset.base_url == provider.endpoint
                    && preset.wire_protocol.as_deref().unwrap_or("openai") == "openai"
                    && (preset.clients.is_empty()
                        || preset.clients.iter().any(|id| id == client_id))
            });
            let preset = matches.next()?;
            if matches.any(|other| other.model != preset.model) {
                return None;
            }
            provider.model = Some(preset.model.clone());
        }
        let mut draft = Self::from_cc_switch(provider, flavor)?;
        if let Some(encoded) = supplied_key {
            let key = ImportApiKey(Zeroizing::new(decode_field(encoded)?));
            if !draft.accepts_profile_key(&key, flavor) {
                return None;
            }
            draft.library_key = Some(key);
            draft.key_name = key_name;
            draft.public.has_api_key = Some(true);
        }
        Some(draft)
    }

    fn accepts_profile_key(&self, key: &ImportApiKey, flavor: &BuildFlavor) -> bool {
        let (Some(profile), Some(client)) = (&self.profile, self.public.client) else {
            return false;
        };
        let secret = key.0.as_str();
        !secret.is_empty()
            && secret.len() <= 8192
            && !secret.chars().any(|c| c.is_control() || c.is_whitespace())
            && ![
                Some(profile.base_url.as_str()),
                Some(profile.model.as_str()),
                profile.sonnet_model.as_deref(),
                profile.opus_model.as_deref(),
                profile.haiku_model.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|field| field == secret || (secret.len() >= 4 && field.contains(secret)))
            && allow_discovered_profile(profile, client, flavor)
    }

    pub(super) fn into_library_request(
        mut self,
        entered_name: Option<&str>,
    ) -> Option<(ConnectionClient, ConnectionRequest)> {
        let key = self.library_key.take()?;
        let label = entered_name
            .filter(|s| !s.trim().is_empty())
            .or(self.key_name.as_deref());
        let name =
            label.and_then(|s| import_profile_name(&self.profile.as_ref()?.base_url, s, &key.0));
        let mut request = self.selection(Some(key)).ok()?;
        if let OwnedSelection::Provider(_, _, identity) = &mut request.0 {
            identity.name = name;
        }
        Some((self.public.client?, request))
    }

    pub(super) fn from_cc_switch(provider: CcSwitchProvider, flavor: &BuildFlavor) -> Option<Self> {
        // CC Switch's "claude" means Claude Code. CCA's legacy alias means Desktop.
        let (client, format) = match provider.app.as_str() {
            "claude" => (ConnectionClient::ClaudeCode, "anthropic"),
            "claude-desktop" => (ConnectionClient::ClaudeDesktop, "anthropic"),
            "codex" => (ConnectionClient::Codex, "openai_responses"),
            _ => return None,
        };
        if provider.api_format.as_deref().is_some_and(|f| f != format) {
            return None;
        }
        for role in [
            &provider.sonnet_model,
            &provider.opus_model,
            &provider.haiku_model,
        ]
        .into_iter()
        .flatten()
        {
            if client == ConnectionClient::Codex || !public_model(role) {
                return None;
            }
        }
        let model = provider.model.or_else(|| provider.sonnet_model.clone())?;
        if !public_model(&model) {
            return None;
        }
        let endpoint = cc_switch_endpoint(&provider.endpoint, flavor)?;
        Some(Self {
            public: PendingConnectionImport {
                id: workbench::next_tx_id("import"),
                client: Some(client),
                kind: ConnectionImportKind::Provider,
                provider_host: public_host(endpoint.host_str()?, flavor),
                has_api_key: None,
                preview_on_open: None,
            },
            profile: Some(ProviderProfile {
                base_url: provider.endpoint,
                model,
                sonnet_model: provider.sonnet_model,
                opus_model: provider.opus_model,
                haiku_model: provider.haiku_model,
                subagent_model: None,
                wire_protocol: None,
                context_window: None,
            }),
            from_portal: false,
            library_key: None,
            key_name: None,
            from_cc_switch: true,
        })
    }

    pub(super) fn selection(
        &self,
        key: Option<ImportApiKey>,
    ) -> Result<ConnectionRequest, IpcError> {
        use ConnectionImportKind::*;
        if self.library_key.is_some() {
            return Err(
                WorkbenchError::precondition("请先导入配置和密钥，再单独应用配置。").into(),
            );
        }
        let selection = match (self.public.kind, &self.profile, key) {
            (Official, None, None) => OwnedSelection::Official,
            (SavedProvider, None, None) => OwnedSelection::SavedProvider {
                from_official: self.from_portal,
                imported: true,
            },
            (Provider, Some(profile), Some(key)) => {
                OwnedSelection::Provider(Box::new(profile.clone()), key.0, Default::default())
            }
            _ => {
                return Err(
                    WorkbenchError::precondition("无法预览此导入，请核对来源和所需凭据。").into(),
                )
            }
        };
        Ok(ConnectionRequest(selection))
    }
}

fn import_profile_name(endpoint: &str, label: &str, secret: &str) -> Option<String> {
    let url = url::Url::parse(endpoint).ok()?;
    let host = url.host_str()?;
    let label = label.trim();
    if label.is_empty()
        || label.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
        || label.contains("://")
        || label.contains("sk-")
        || label.contains("Bearer ")
        || resembles_credential(label)
    {
        return None;
    }
    let name = format!("{host} · {label}");
    (name.chars().count() <= 120 && !name.contains(secret)).then_some(name)
}

type ParsedImport = (
    ConnectionClient,
    ConnectionImportKind,
    Option<ProviderProfile>,
    Option<String>,
);

fn valid_link_text(raw: &str) -> bool {
    raw.len() <= MAX_LINK_BYTES
        && !raw.bytes().any(|b| b.is_ascii_control() || b == b' ')
        && !raw.contains('#')
}

fn parse(raw: &str, flavor: &BuildFlavor) -> Option<ParsedImport> {
    if !valid_link_text(raw) {
        return None;
    }
    let (route, query) = raw.strip_prefix("cca://")?.split_once('?')?;
    // Windows ShellExecute serializes an empty authority path as "/". Strip exactly
    // one trailing slash before matching the route, without normalizing segments or query bytes.
    let route = route.strip_suffix('/').unwrap_or(route);
    if route == "portal" {
        return crate::portal::query_target(query, flavor)
            .map(|(client, kind)| (client, kind, None, None));
    }
    let mut fields = std::collections::BTreeMap::new();
    for field in query.split('&') {
        let (key, value) = field.split_once('=')?;
        if !matches!(key, "app" | "mode" | "preset" | "baseUrl" | "model")
            || value.is_empty()
            || fields.insert(key, value).is_some()
        {
            return None;
        }
    }
    let client = match fields.remove("app")? {
        "codex" => ConnectionClient::Codex,
        "claude-code" => ConnectionClient::ClaudeCode,
        "claude-desktop" | "claude" => ConnectionClient::ClaudeDesktop,
        "antigravity" | "agy" => ConnectionClient::Antigravity,
        _ => return None,
    };
    let profile = match (route, fields.len()) {
        ("switch-mode", 1) => {
            let kind = match *fields.get("mode")? {
                "official" => ConnectionImportKind::Official,
                "provider" => ConnectionImportKind::SavedProvider,
                _ => return None,
            };
            return Some((client, kind, None, None));
        }
        ("import", 1) => {
            let id = fields.get("preset")?;
            let preset = flavor.presets.iter().find(|p| p.id == *id)?;
            ProviderProfile {
                base_url: preset.base_url.clone(),
                model: preset.model.clone(),
                sonnet_model: preset.sonnet_model.clone(),
                opus_model: preset.opus_model.clone(),
                haiku_model: preset.haiku_model.clone(),
                subagent_model: preset.subagent_model.clone(),
                wire_protocol: None,
                context_window: None,
            }
        }
        ("import", 2) => {
            let base = *fields.get("baseUrl")?;
            if base.contains([':', '/', '?', '\\']) {
                return None;
            }
            let model = decode_field(fields.get("model")?)?;
            if model.len() > 256 || model.trim() != model || model.chars().any(char::is_control) {
                return None;
            }
            ProviderProfile {
                base_url: decode_field(base)?,
                model,
                sonnet_model: None,
                opus_model: None,
                haiku_model: None,
                subagent_model: None,
                wire_protocol: None,
                context_window: None,
            }
        }
        _ => return None,
    };
    let endpoint = checked_endpoint(&profile.base_url, flavor)?;
    Some((
        client,
        ConnectionImportKind::Provider,
        Some(profile),
        public_host(endpoint.host_str()?, flavor),
    ))
}

fn checked_endpoint(base_url: &str, flavor: &BuildFlavor) -> Option<url::Url> {
    let endpoint = flavor
        .endpoint_policy()
        .validated_import_endpoint(base_url)
        .ok()?;
    let host = endpoint.host_str()?;
    // URL canonicalization folds ASCII host case, including the common AIza key prefix.
    let sensitive = workbench::redaction::mask_sensitive(host) != host
        || host
            .split('.')
            .any(|label| label.len() >= 12 && label.starts_with("aiza"));
    if sensitive {
        return None;
    }
    Some(endpoint)
}

fn public_host(host: &str, flavor: &BuildFlavor) -> Option<String> {
    // Only embedded public hosts are safe to display before the engine can compare a
    // destination with the current and saved credentials, including their DNS spellings.
    flavor
        .allowed_endpoint_hosts
        .iter()
        .find(|public| public.eq_ignore_ascii_case(host))
        .cloned()
}

/// Discovered routes are editable drafts. A locked client must have an exact
/// matching option, or its form would silently substitute the default preset.
pub(crate) fn allow_discovered_profile(
    profile: &ProviderProfile,
    client: ConnectionClient,
    flavor: &BuildFlavor,
) -> bool {
    let protocol = profile.wire_protocol.as_deref().unwrap_or("openai");
    if !matches!(protocol, "openai" | "genai")
        || (client != ConnectionClient::Antigravity && protocol != "openai")
        || (client != ConnectionClient::Codex && profile.context_window.is_some())
        || profile
            .context_window
            .is_some_and(|w| !(4_096..=10_000_000).contains(&w))
        || cc_switch_endpoint(&profile.base_url, flavor).is_none()
        || !public_model(&profile.model)
        || [
            &profile.sonnet_model,
            &profile.opus_model,
            &profile.haiku_model,
            &profile.subagent_model,
        ]
        .into_iter()
        .flatten()
        .any(|value| !public_model(value))
    {
        return false;
    }
    let client_id = match client {
        ConnectionClient::Codex => "codex",
        ConnectionClient::ClaudeCode => "claude-code",
        ConnectionClient::ClaudeDesktop => "claude-desktop",
        ConnectionClient::Antigravity => "antigravity",
    };
    flavor.allow_custom_endpoints
        || flavor.presets.iter().any(|preset| {
            preset.base_url == profile.base_url
                && preset.wire_protocol.as_deref().unwrap_or("openai") == protocol
                && (preset.clients.is_empty() || preset.clients.iter().any(|id| id == client_id))
        })
}

fn public_model(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:@+[]~".contains(&b))
        && !value.contains("://")
        && !resembles_credential(value)
}

fn cc_switch_endpoint(value: &str, flavor: &BuildFlavor) -> Option<url::Url> {
    if value.len() > 2048 {
        return None;
    }
    let rest = value.strip_prefix("https://")?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty()
        || authority.ends_with(':')
        || !authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~+-/".contains(&b))
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || resembles_credential(rest)
    {
        return None;
    }
    let endpoint = checked_endpoint(value, flavor)?;
    let host = endpoint.host_str()?;
    // Reject spellings that would silently change the host, e.g. shortened IPv4.
    if endpoint.port() == Some(0)
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.split('.').any(str::is_empty)
        || (!host.starts_with('[') && !host.eq_ignore_ascii_case(authority.split(':').next()?))
    {
        return None;
    }
    Some(endpoint)
}

fn resembles_credential(value: &str) -> bool {
    // Apply token detection to bare text. The URL redactor hides even public hosts.
    let lower = value.to_ascii_lowercase();
    workbench::redaction::mask_sensitive(value) != value
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .any(|part| {
                (part.len() >= 9 && (part.starts_with("sk-") || part.starts_with("sk_")))
                    || (part.len() >= 12 && part.starts_with("aiza"))
                    || (part.len() >= 20
                        && ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
                            .iter()
                            .any(|prefix| part.starts_with(prefix)))
            })
        || (lower.contains("eyj") && lower.contains(".eyj") && lower.matches('.').count() >= 2)
}

// Form URL decoding is normally forgiving of invalid escapes and invalid UTF-8. Reject both
// at this boundary so different spellings cannot produce different native/renderer requests.
fn decode_field(value: &str) -> Option<String> {
    let mut bytes = value.bytes();
    let mut decoded = Vec::with_capacity(value.len());
    while let Some(b) = bytes.next() {
        decoded.push(match b {
            b'%' => {
                let hi = char::from(bytes.next()?).to_digit(16)?;
                let lo = char::from(bytes.next()?).to_digit(16)?;
                (hi * 16 + lo) as u8
            }
            b'+' => b' ',
            other => other,
        });
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str =
        "cca://v1/import?resource=provider&app=claude&endpoint=https%3A%2F%2Fgateway.test";

    fn flavor() -> BuildFlavor {
        let mut flavor = BuildFlavor::embedded().clone();
        flavor.allow_custom_endpoints = false;
        flavor.allowed_endpoint_hosts = vec!["gateway.test".to_owned()];
        flavor
    }

    #[test]
    fn cc_switch_roles_are_retained_only_in_the_native_draft() {
        let link = format!(
            "{LINK}&name=Example+AI&sonnetModel=s&opusModel=o&haikuModel=h&apiFormat=anthropic"
        );
        let draft = ImportDraft::from_cc_switch_link(&link, &flavor(), false).unwrap();
        assert!(draft.from_cc_switch && !draft.from_portal);
        assert_eq!(draft.public.client, Some(ConnectionClient::ClaudeCode));
        assert_eq!(draft.public.provider_host.as_deref(), Some("gateway.test"));
        assert_eq!(draft.public.preview_on_open, None);
        assert!(draft.selection(None).is_err());
        let profile = draft.profile.unwrap();
        assert_eq!(profile.model, "s");
        assert_eq!(profile.sonnet_model.as_deref(), Some("s"));
        assert_eq!(profile.opus_model.as_deref(), Some("o"));
        assert_eq!(profile.haiku_model.as_deref(), Some("h"));
    }

    #[test]
    fn unselected_handler_keeps_only_public_fields_and_requires_a_local_key() {
        let flavor = flavor();
        let link = LINK.replace("cca://", "ccswitch://");
        let raw = format!("{link}&model=m&name=example&apiKey=discarded%FF&enabled=true&config=opaque&usageScript=opaque");
        let draft = ImportDraft::from_cc_switch_link(&raw, &flavor, false).unwrap();
        assert!(draft.public.has_api_key.is_none());
        assert_eq!(draft.public.client, Some(ConnectionClient::ClaudeCode));
        assert_eq!(draft.public.preview_on_open, None);
        assert!(draft.selection(None).is_err());
        assert_eq!(draft.profile.unwrap().model, "m");
        for invalid in [
            raw.replace("v1/import", "v2/import"),
            raw.replace("resource=provider", "resource=mcp"),
            raw.replace("gateway.test", "unlisted.test"),
            raw.replace("model=m", "model=sk-secret-example"),
            format!("{raw}&apiKey=other"),
            format!("{raw}&app=codex"),
            format!("{raw}&%61pp=codex"),
        ] {
            assert!(ImportDraft::from_cc_switch_link(&invalid, &flavor, false).is_none());
        }
    }

    #[test]
    fn chosen_handler_stages_one_library_key_and_never_previews_it() {
        let mut flavor = flavor();
        flavor.allow_custom_endpoints = true;
        let link = LINK.replace("cca://", "ccswitch://");
        let raw = format!("{link}&sonnetModel=s&opusModel=o&haikuModel=h&apiKey=demo%2B%25%3D%26%252B&enabled=true&config=opaque&usageScript=opaque");
        let draft = ImportDraft::from_cc_switch_link(&raw, &flavor, true).unwrap();
        let public = serde_json::to_value(&draft.public).unwrap();
        assert_eq!(public["hasApiKey"], true);
        assert!(public.get("previewOnOpen").is_none());
        assert!(!public.to_string().contains("demo"));
        assert!(!public.to_string().contains("opaque"));
        assert!(draft.selection(None).is_err());
        assert!(draft
            .selection(Some(ImportApiKey(Zeroizing::new("other".into()))))
            .is_err());
        let (client, request) = draft.into_library_request(None).unwrap();
        assert_eq!(client, ConnectionClient::ClaudeCode);
        let workbench::ConnectionSelection::Provider(profile, key) = request.selection() else {
            panic!("expected a library provider")
        };
        assert_eq!(profile.base_url, "https://gateway.test");
        assert_eq!(profile.model, "s");
        assert_eq!(profile.opus_model.as_deref(), Some("o"));
        assert_eq!(profile.haiku_model.as_deref(), Some("h"));
        assert!(key == "demo+%=&%2B");
    }

    #[test]
    fn key_label_is_private_and_only_names_a_confirmed_new_entry() {
        let mut flavor = flavor();
        flavor.allow_custom_endpoints = true;
        let link = LINK.replace("cca://", "ccswitch://");
        let name = |suffix: &str, typed: Option<&str>| {
            let raw = format!("{link}&name=Vendor&model=m&apiKey=fixture-secret{suffix}");
            let draft = ImportDraft::from_cc_switch_link(&raw, &flavor, true).unwrap();
            let public = serde_json::to_string(&draft.public).unwrap();
            assert!(!public.contains("Vendor") && !public.contains("Server"));
            let (_, request) = draft.into_library_request(typed).unwrap();
            let identity = request.profile_identity().unwrap();
            assert!(identity.id.is_none());
            identity.name.clone()
        };
        assert_eq!(name("", None), None);
        assert_eq!(
            name("&keyName=Test-Server", None).as_deref(),
            Some("gateway.test · Test-Server")
        );
        assert_eq!(
            name("&keyName=Test-Server", Some("设备 A")).as_deref(),
            Some("gateway.test · 设备 A")
        );
        for invalid in [
            "%0A",
            "bad%FF",
            "sk-test-fixture",
            "a%0Ab",
            "a%E2%80%AEb",
            "fixture-secret",
        ] {
            assert_eq!(name(&format!("&keyName={invalid}"), None), None);
        }
        assert_eq!(name("", Some(&"x".repeat(121))), None);
    }

    #[test]
    fn minimal_link_uses_only_an_unambiguous_same_client_and_endpoint_preset() {
        let mut flavor = flavor();
        let link = LINK.replace("cca://", "ccswitch://") + "&name=Example&apiKey=demo%2Bkey";
        let preset: crate::flavor::ConnectionPreset = serde_json::from_value(serde_json::json!({
            "id":"demo", "name":"Demo", "clients":["claude-code"],
            "baseUrl":"https://gateway.test", "model":"preset-model"
        }))
        .unwrap();
        flavor.presets = vec![preset.clone()];
        let draft = ImportDraft::from_cc_switch_link(&link, &flavor, true).unwrap();
        assert_eq!(draft.profile.unwrap().model, "preset-model");
        assert!(ImportDraft::from_cc_switch_link(
            &link.replace("app=claude", "app=codex"),
            &flavor,
            true
        )
        .is_none());
        assert!(ImportDraft::from_cc_switch_link(
            &link.replace("gateway.test", "gateway.test%2Fother"),
            &flavor,
            true
        )
        .is_none());
        flavor.presets.push(crate::flavor::ConnectionPreset {
            model: "different".into(),
            ..preset
        });
        assert!(ImportDraft::from_cc_switch_link(&link, &flavor, true).is_none());
        let explicit =
            ImportDraft::from_cc_switch_link(&(link + "&model=specified"), &flavor, true).unwrap();
        assert_eq!(explicit.profile.unwrap().model, "specified");
    }

    #[test]
    fn chosen_handler_rejects_ambiguous_invalid_and_disallowed_profiles() {
        let mut flavor = flavor();
        let link = LINK.replace("cca://", "ccswitch://");
        let base = format!("{link}&model=m&apiKey=");
        assert!(ImportDraft::from_cc_switch_link(&format!("{base}demo"), &flavor, true).is_none());
        flavor.allow_custom_endpoints = true;
        for suffix in [
            "",
            "bad%FF",
            "bad%",
            "a+b",
            "a%00b",
            "a%0Ab",
            "a&apiKey=b",
            "m",
            "gateway",
        ] {
            assert!(
                ImportDraft::from_cc_switch_link(&format!("{base}{suffix}"), &flavor, true)
                    .is_none()
            );
        }
        let public =
            ImportDraft::from_cc_switch_link(&format!("{link}&model=m"), &flavor, true).unwrap();
        assert!(public.public.has_api_key.is_none());
        assert!(public.into_library_request(None).is_none());
    }

    #[test]
    fn cc_switch_only_accepts_public_configuration_on_our_exact_route() {
        let flavor = flavor();
        let valid = format!("{LINK}&model=m");
        assert!(ImportDraft::from_cc_switch_link(&valid, &flavor, true).is_some());
        for invalid in [
            valid.replace("cca://", "other://"),
            valid.replace("v1/import", "v1/import/"),
            valid.replace("gateway.test", "unlisted.test"),
            valid.replace("gateway.test", "gateway.test%2F..%2Fv1"),
            valid.replace("gateway.test", "gateway.test%2Fsk-example-secret"),
            valid.replace("model=m", "model=%FF"),
            valid.replace("model=m", "model=sk-example-secret"),
            format!("{valid}&apiFormat=openai_responses"),
            format!("{valid}&apiKey=example"),
            format!("{valid}&usageScript=example"),
            format!("{valid}&config=example"),
            format!("{valid}&enabled=true"),
            format!("{valid}&model=m"),
            format!("{valid}&name={}", "x".repeat(MAX_LINK_BYTES)),
        ] {
            assert!(ImportDraft::from_cc_switch_link(&invalid, &flavor, true).is_none());
        }
    }

    #[test]
    fn invalid_provider_never_echoes_an_unknown_field() {
        let error = serde_json::from_value::<CcSwitchProvider>(serde_json::json!({
            "private-field-name": "private-value"
        }))
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "CC Switch 公开配置格式无效");
    }
}
