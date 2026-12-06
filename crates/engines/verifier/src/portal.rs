//! Read-only account probes for a provider selected by the native portal policy.
use std::time::Duration;

use http_transport::{AddressPolicy, PinnedClients};
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::Value;
use url::Url;

use super::{models_from_json, ApiProtocol};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalProbeKind {
    Balance,
    KeyValidation,
}

/// Only evidence the portal can act on crosses this boundary. Provider-supplied text,
/// URLs, model IDs, response headers and transport errors stay out of the result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PortalProbeResult {
    Balance { amount_cny: f64 },
    KeyAccepted,
    AuthRejected,
    Unsupported,
    Unavailable,
}

/// The caller selects the endpoint from the active build and binds the key to the active
/// provider. The transport permits public HTTPS only and never follows a redirect.
pub async fn probe_portal_account(
    endpoint: &str,
    key: &str,
    kind: PortalProbeKind,
) -> PortalProbeResult {
    probe(
        endpoint,
        key,
        kind,
        AddressPolicy::PublicHttps,
        PinnedClients::shared(),
        PROBE_TIMEOUT,
    )
    .await
}

async fn probe(
    endpoint: &str,
    key: &str,
    kind: PortalProbeKind,
    policy: AddressPolicy,
    pool: &PinnedClients,
    timeout: Duration,
) -> PortalProbeResult {
    let Ok(url) = Url::parse(endpoint) else {
        return PortalProbeResult::Unavailable;
    };
    if url.scheme() != "https"
        || url.query().is_some()
        || url.fragment().is_some()
        || key.is_empty()
        || !key.bytes().all(|b| b.is_ascii_graphic())
    {
        return PortalProbeResult::Unavailable;
    }
    let bearer = privacy_redact::SecretString::new(format!("Bearer {key}"));
    let Ok(mut credential) = HeaderValue::from_str(bearer.expose_secret()) else {
        return PortalProbeResult::Unavailable;
    };
    credential.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, credential);
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    tokio::time::timeout(timeout, async {
        let Ok(mut response) = pool.get(policy, &url, headers, timeout).await else {
            return PortalProbeResult::Unavailable;
        };
        let status = response.status().as_u16();
        match status {
            401 | 403 if kind == PortalProbeKind::Balance => {
                return PortalProbeResult::AuthRejected
            }
            404 | 405 | 501 => return PortalProbeResult::Unsupported,
            200 | 401 | 403 => {}
            _ => return PortalProbeResult::Unavailable,
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_BODY_BYTES as u64)
        {
            return PortalProbeResult::Unavailable;
        }
        if let Some(content_type) = response.headers().get(CONTENT_TYPE) {
            let essence = content_type
                .to_str()
                .unwrap_or_default()
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if essence != "application/json"
                && !(essence.starts_with("application/") && essence.ends_with("+json"))
            {
                return PortalProbeResult::Unavailable;
            }
        } else if status != 200 {
            return PortalProbeResult::Unavailable;
        }
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) if chunk.len() <= MAX_BODY_BYTES - bytes.len() => {
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                _ => return PortalProbeResult::Unavailable,
            }
        }
        if status == 200 {
            parse_payload(&bytes, key, kind)
        } else {
            parse_key_rejection(&bytes, status)
        }
    })
    .await
    .unwrap_or(PortalProbeResult::Unavailable)
}

fn parse_key_rejection(bytes: &[u8], status: u16) -> PortalProbeResult {
    let Ok(json) = serde_json::from_slice::<Value>(bytes) else {
        return PortalProbeResult::Unavailable;
    };
    let code = json.get("code").filter(|code| !code.is_null());
    let error_code = json.pointer("/error/code").filter(|code| !code.is_null());
    let confirmed = match (status, code, error_code) {
        (401, None, Some(code)) => code.as_str() == Some("invalid_api_key"),
        (401, Some(code), None) => {
            matches!(code.as_str(), Some("INVALID_API_KEY" | "API_KEY_DISABLED"))
        }
        (403, Some(code), None) => code.as_str() == Some("API_KEY_EXPIRED"),
        _ => false,
    };
    if confirmed {
        PortalProbeResult::AuthRejected
    } else {
        PortalProbeResult::Unavailable
    }
}

fn signals_error(value: &Value) -> bool {
    // A few gateways return 200 with an error envelope and stale or placeholder data.
    // Treat unrecognized status/flag values as inconclusive as well.
    value.get("error").is_some_and(|error| !error.is_null())
        || value.get("type").and_then(Value::as_str) == Some("error")
        || ["success", "ok"].iter().any(|field| {
            value
                .get(field)
                .is_some_and(|flag| flag.as_bool() != Some(true))
        })
        || ["status", "code"].iter().any(|field| {
            value.get(field).is_some_and(|flag| {
                !matches!(flag.as_u64(), Some(0 | 200))
                    && !matches!(flag.as_str(), Some("ok" | "success" | "0" | "200"))
            })
        })
}

fn parse_payload(bytes: &[u8], key: &str, kind: PortalProbeKind) -> PortalProbeResult {
    let Ok(json) = serde_json::from_slice::<Value>(bytes) else {
        return PortalProbeResult::Unavailable;
    };
    if signals_error(&json) {
        return PortalProbeResult::Unavailable;
    }
    match kind {
        PortalProbeKind::KeyValidation => {
            if models_from_json(ApiProtocol::OpenAi, &json, key).is_ok_and(|(count, _)| count > 0) {
                PortalProbeResult::KeyAccepted
            } else {
                PortalProbeResult::Unavailable
            }
        }
        PortalProbeKind::Balance => {
            let data = json.get("data").unwrap_or(&json);
            if signals_error(data) || data.get("currency").and_then(Value::as_str) != Some("CNY") {
                return PortalProbeResult::Unavailable;
            }
            match data.get("balance").and_then(Value::as_f64) {
                // Even the one numeric output can be an echoed credential if a provider
                // uses an all-numeric key. Keep that ambiguous response out of IPC.
                Some(amount_cny)
                    if amount_cny.is_finite() && key.parse::<f64>().ok() != Some(amount_cny) =>
                {
                    PortalProbeResult::Balance { amount_cny }
                }
                _ => PortalProbeResult::Unavailable,
            }
        }
    }
}

#[cfg(test)]
mod tests;
