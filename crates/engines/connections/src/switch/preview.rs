//! The confirmation screen may display field names and a destination host, never raw
//! configuration values. Only known client-owned labels can appear in the diff.
use super::*;

/// URL parsing can lowercase a hostname or convert Unicode labels to ASCII. Avoid
/// exposing an entered or saved key in either spelling of the one dynamic diff label.
pub(super) fn public_host(endpoint: &str, key: &str, previous_key: Option<&str>) -> Option<String> {
    let url = url::Url::parse(endpoint).ok()?;
    let host = url.host_str()?;
    if endpoint_policy::loopback_http(endpoint).is_some() {
        return Some(host.to_owned());
    }
    let (unicode, _) = idna::domain_to_unicode(host);
    let unicode = unicode.to_lowercase();
    for secret in std::iter::once(key).chain(previous_key) {
        let secret = zeroize::Zeroizing::new(secret.trim().to_lowercase());
        if !secret.is_empty()
            && (host.contains(secret.as_str()) || unicode.contains(secret.as_str()))
        {
            return None;
        }
    }
    Some(host.to_owned())
}

#[derive(Debug, Serialize, ts_rs::TS)]
pub struct FieldChange {
    pub file: String,
    pub field: &'static str,
}

fn json_fields(name: &str) -> &'static [(&'static str, &'static str)] {
    match name {
        "settings.json" => &[
            ("env.ANTHROPIC_BASE_URL", "/env/ANTHROPIC_BASE_URL"),
            ("env.ANTHROPIC_AUTH_TOKEN", "/env/ANTHROPIC_AUTH_TOKEN"),
            ("env.ANTHROPIC_API_KEY", "/env/ANTHROPIC_API_KEY"),
            ("env.ANTHROPIC_MODEL", "/env/ANTHROPIC_MODEL"),
            (
                "env.ANTHROPIC_DEFAULT_SONNET_MODEL",
                "/env/ANTHROPIC_DEFAULT_SONNET_MODEL",
            ),
            (
                "env.ANTHROPIC_DEFAULT_OPUS_MODEL",
                "/env/ANTHROPIC_DEFAULT_OPUS_MODEL",
            ),
            (
                "env.ANTHROPIC_DEFAULT_HAIKU_MODEL",
                "/env/ANTHROPIC_DEFAULT_HAIKU_MODEL",
            ),
            (
                "env.CLAUDE_CODE_SUBAGENT_MODEL",
                "/env/CLAUDE_CODE_SUBAGENT_MODEL",
            ),
            ("apiKeyHelper", "/apiKeyHelper"),
            ("model", "/model"),
        ],
        "configLibrary/_meta.json" => &[("appliedId", "/appliedId"), ("entries", "/entries")],
        "claude_desktop_config.json" => &[("deploymentMode", "/deploymentMode")],
        "config.json" => &[
            ("gateway.enabled", "/gateway/enabled"),
            ("gateway.url", "/gateway/url"),
            ("gateway.wireProtocol", "/gateway/wireProtocol"),
            ("gateway.apiKey", "/gateway/apiKey"),
            ("models.defaultModelId", "/models/defaultModelId"),
            ("models.list", "/models/list"),
        ],
        _ => &[
            ("inferenceProvider", "/inferenceProvider"),
            ("inferenceCredentialKind", "/inferenceCredentialKind"),
            ("inferenceGatewayBaseUrl", "/inferenceGatewayBaseUrl"),
            ("inferenceGatewayApiKey", "/inferenceGatewayApiKey"),
            ("inferenceGatewayAuthScheme", "/inferenceGatewayAuthScheme"),
            ("inferenceModels", "/inferenceModels"),
        ],
    }
}
pub(super) fn changes(before: &ProfileFiles, after: &ProfileFiles) -> Result<Vec<FieldChange>> {
    let mut result = Vec::new();
    for (name, old) in before {
        let new = &after[name];
        if old == new {
            continue;
        }
        let mut add = |field| {
            result.push(FieldChange {
                file: name.clone(),
                field,
            })
        };
        match name.as_str() {
            "auth.json" => add("OAuth"),
            "config.toml" => {
                let parse = |bytes: &Option<Vec<u8>>| {
                    std::str::from_utf8(bytes.as_deref().unwrap_or_default())
                        .ok()
                        .and_then(|s| s.parse::<toml_edit::DocumentMut>().ok())
                        .ok_or(Error::Invalid)
                };
                let a = parse(old)?;
                let b = parse(new)?;
                for key in ["model_provider", "model"] {
                    if a.get(key).and_then(|v| v.as_str()) != b.get(key).and_then(|v| v.as_str()) {
                        add(key);
                    }
                }
                for key in ["model_context_window", "model_auto_compact_token_limit"] {
                    if a.get(key).and_then(|v| v.as_integer())
                        != b.get(key).and_then(|v| v.as_integer())
                    {
                        add(key);
                    }
                }
                let managed = |doc: &toml_edit::DocumentMut| {
                    doc.get("model_providers")
                        .and_then(|p| p.get(profiles::CODEX_PROVIDER_ID))
                        .map(ToString::to_string)
                };
                if managed(&a) != managed(&b) {
                    add("model_providers.cca_managed");
                }
            }
            _ => {
                let parse = |bytes: &Option<Vec<u8>>| -> Result<serde_json::Value> {
                    bytes
                        .as_ref()
                        .map(|v| decode(v))
                        .transpose()
                        .map(Option::unwrap_or_default)
                };
                let a = parse(old)?;
                let b = parse(new)?;
                for (label, path) in json_fields(name) {
                    if a.pointer(path) != b.pointer(path) {
                        add(label);
                    }
                }
            }
        }
    }
    Ok(result)
}

/// File names are fixed by the planner. Only the hashes of affected bytes enter the audit.
pub(super) fn audit_note(
    before: &ProfileFiles,
    after: &ProfileFiles,
    history: &str,
) -> Result<String> {
    let changes: std::collections::BTreeMap<_, _> = before
        .iter()
        .filter_map(|(name, bytes)| {
            let next = &after[name];
            (next != bytes).then(|| {
                (
                    name,
                    (
                        bytes.as_deref().map(tx_engine::sha256_hex),
                        next.as_deref().map(tx_engine::sha256_hex),
                    ),
                )
            })
        })
        .collect();
    serde_json::to_string(&serde_json::json!({"configuration":changes,"history":history}))
        .map_err(|_| Error::Invalid)
}
