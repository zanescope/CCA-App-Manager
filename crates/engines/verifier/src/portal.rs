//! Read-only account probes for a provider selected by the native portal policy.
use std::time::Duration;

use super::http::{auth_headers, is_json, read_body};
use http_transport::{AddressPolicy, PinnedClients};
use reqwest::header::{HeaderValue, ACCEPT, CONTENT_TYPE};
use serde_json::Value;
use url::Url;

use super::{models_from_json, ApiProtocol, AuthMode};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalProbeKind {
    Balance,
    PluginBalance {
        client: &'static str,
        reason: &'static str,
    },
    KeyValidation,
}

/// Only evidence the portal can act on crosses this boundary. Provider-supplied text,
/// URLs, model IDs, response headers and transport errors stay out of the result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PortalProbeResult {
    Balance { amount_cny: f64 },
    KeyAccepted,
    AuthRejected,
    PermissionDenied,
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
    let Ok(mut headers) = auth_headers(ApiProtocol::OpenAi, key, AuthMode::ProtocolDefault) else {
        return PortalProbeResult::Unavailable;
    };
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    // Request-local telemetry only. The pooled client also serves the workbench
    // and credential checks, neither of which should inherit these headers.
    if let PortalProbeKind::PluginBalance { client, reason } = kind {
        headers.insert("x-cca-source", HeaderValue::from_static("plugin"));
        headers.insert("x-cca-client", HeaderValue::from_static(client));
        headers.insert("x-cca-refresh-reason", HeaderValue::from_static(reason));
    }
    tokio::time::timeout(timeout, async {
        let Ok(response) = pool.get(policy, &url, headers, timeout).await else {
            return PortalProbeResult::Unavailable;
        };
        let status = response.status().as_u16();
        match status {
            401 | 403 if kind != PortalProbeKind::KeyValidation => {
                return PortalProbeResult::AuthRejected
            }
            404 | 405 | 501 => return PortalProbeResult::Unsupported,
            200 | 401 | 403 => {}
            _ => return PortalProbeResult::Unavailable,
        }
        match response.headers().get(CONTENT_TYPE) {
            Some(value) if is_json(value) => {}
            None if status == 200 => {}
            _ => return PortalProbeResult::Unavailable,
        }
        let Ok(bytes) = read_body(response, MAX_BODY_BYTES).await else {
            return PortalProbeResult::Unavailable;
        };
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
    // New API uses an empty code for both bad tokens and forbidden groups.
    // Do not forward server messages (which can echo secrets) to the renderer.
    if code.is_none()
        && error_code.and_then(Value::as_str) == Some("")
        && json.pointer("/error/type").and_then(Value::as_str) == Some("new_api_error")
    {
        let message = json
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let reason = message
            .split_once(" (request id:")
            .map_or(message, |(reason, _)| reason);
        if status == 401
            && matches!(
                reason,
                "无效的令牌" | "令牌无效" | "Invalid token" | "invalid token"
            )
        {
            return PortalProbeResult::AuthRejected;
        }
        if status == 403
            && ((reason.contains("分组") && reason.contains("无权"))
                || reason.to_ascii_lowercase().contains("permission denied"))
        {
            return PortalProbeResult::PermissionDenied;
        }
    }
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
        PortalProbeKind::Balance | PortalProbeKind::PluginBalance { .. } => {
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
