//! A deep link describes a draft. Only the native password prompt's separate IPC argument
//! can supply a key, and only the regular confirmation command can apply a plan.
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

pub(super) struct ImportDraft {
    pub(super) public: PendingConnectionImport,
    profile: Option<ProviderProfile>,
}

impl ImportDraft {
    pub(super) fn from_link(raw: &str, flavor: &BuildFlavor) -> Self {
        let (client, kind, profile, provider_host) = match parse(raw, flavor) {
            Some((client, kind, profile, host)) => (Some(client), kind, profile, host),
            None => (None, ConnectionImportKind::Rejected, None, None),
        };
        Self {
            public: PendingConnectionImport {
                id: workbench::next_tx_id("import"),
                client,
                kind,
                provider_host,
                // Only an approved Codex portal action requests the read-only diff on arrival.
                // Ordinary switch-mode links retain their explicit preview step.
                preview_on_open: (kind == ConnectionImportKind::Official
                    && client == Some(ConnectionClient::Codex)
                    && matches!(
                        raw.split_once('?'),
                        Some(("cca://portal" | "cca://portal/", _))
                    ))
                .then_some(true),
            },
            profile,
        }
    }

    pub(super) fn selection(
        &self,
        key: Option<ImportApiKey>,
    ) -> Result<ConnectionRequest, IpcError> {
        use ConnectionImportKind::*;
        let selection = match (self.public.kind, &self.profile, key) {
            (Official, None, None) => OwnedSelection::Official,
            (SavedProvider, None, None) => OwnedSelection::SavedProvider,
            (Provider, Some(profile), Some(key)) => {
                OwnedSelection::Provider(profile.clone(), key.0)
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

type ParsedImport = (
    ConnectionClient,
    ConnectionImportKind,
    Option<ProviderProfile>,
    Option<String>,
);

fn parse(raw: &str, flavor: &BuildFlavor) -> Option<ParsedImport> {
    if raw.len() > MAX_LINK_BYTES
        || raw.bytes().any(|b| b.is_ascii_control() || b == b' ')
        || raw.contains('#')
    {
        return None;
    }
    let (route, query) = raw.strip_prefix("cca://")?.split_once('?')?;
    // Windows ShellExecute serializes an empty authority path as "/". Strip exactly
    // one trailing slash before matching the route, without normalizing segments or query bytes.
    let route = route.strip_suffix('/').unwrap_or(route);
    if route == "portal" {
        if let Some(client) = crate::portal::account_query_target(query, flavor) {
            return Some((client, ConnectionImportKind::PortalStatus, None, None));
        }
        return crate::portal::official_query_target(query, flavor)
            .map(|client| (client, ConnectionImportKind::Official, None, None));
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
            }
        }
        _ => return None,
    };
    let endpoint = flavor
        .endpoint_policy()
        .validated_endpoint(&profile.base_url)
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
    // Only embedded public hosts are safe to display before the engine can compare a
    // destination with the current and saved credentials, including their DNS spellings.
    let public_host = flavor
        .allowed_endpoint_hosts
        .iter()
        .find(|public| public.eq_ignore_ascii_case(host))
        .cloned();
    Some((
        client,
        ConnectionImportKind::Provider,
        Some(profile),
        public_host,
    ))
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
