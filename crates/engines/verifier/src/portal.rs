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
    BalanceUsd { amount_usd: f64 },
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
    request(endpoint, key, (kind, None), policy, pool, timeout, None).await
}

/// A declared validation endpoint uses one credential header only. Balance
/// probes keep their separate Bearer contract, including plugin telemetry.
pub async fn probe_portal_account_with_protocol(
    endpoint: &str,
    key: &str,
    kind: PortalProbeKind,
    validation_protocol: Option<&str>,
) -> PortalProbeResult {
    request(
        endpoint,
        key,
        (kind, validation_protocol),
        AddressPolicy::PublicHttps,
        PinnedClients::shared(),
        PROBE_TIMEOUT,
        None,
    )
    .await
}

/// Same pinned, non-redirecting endpoint as key validation. The caller must
/// filter names for its own client before exposing them to a renderer.
pub async fn portal_models(endpoint: &str, key: &str) -> (PortalProbeResult, Vec<String>) {
    portal_models_with_protocol(endpoint, key, None).await
}

pub async fn portal_models_with_protocol(
    endpoint: &str,
    key: &str,
    validation_protocol: Option<&str>,
) -> (PortalProbeResult, Vec<String>) {
    let mut names = Vec::new();
    let result = request(
        endpoint,
        key,
        (PortalProbeKind::KeyValidation, validation_protocol),
        AddressPolicy::PublicHttps,
        PinnedClients::shared(),
        PROBE_TIMEOUT,
        Some(&mut names),
    )
    .await;
    (result, names)
}

/// For a manual key submission or model picker only. The caller obtains the
/// route from a saved slot and the protocol from the native client policy.
pub async fn local_portal_models(
    base: &str,
    key: &str,
    protocol: ApiProtocol,
) -> (PortalProbeResult, Vec<String>) {
    let unavailable = || (PortalProbeResult::Unavailable, Vec::new());
    if endpoint_policy::loopback_http(base).is_none() || !key.bytes().all(|b| b.is_ascii_graphic())
    {
        return unavailable();
    }
    let Ok(url) = super::model_list_destination(base, key, protocol) else {
        return unavailable();
    };
    let auth = if protocol == ApiProtocol::Anthropic {
        AuthMode::ClaudeBearer
    } else {
        AuthMode::ProtocolDefault
    };
    let Ok(headers) = auth_headers(protocol, key, auth) else {
        return unavailable();
    };
    let policy = super::VerifyPolicy {
        key,
        mode: super::RedirectMode::None,
    };
    tokio::time::timeout(PROBE_TIMEOUT, async {
        let Ok(response) = policy.get(&url, headers, PinnedClients::shared()).await else {
            return unavailable();
        };
        let status = response.status().as_u16();
        if !matches!(status, 200 | 401 | 403)
            || response
                .headers()
                .get(CONTENT_TYPE)
                .is_some_and(|value| !is_json(value))
        {
            return unavailable();
        }
        let Ok(bytes) = read_body(response, MAX_BODY_BYTES).await else {
            return unavailable();
        };
        if status != 200 {
            return (parse_key_rejection(&bytes, status), Vec::new());
        }
        let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
            return unavailable();
        };
        if !valid_portal_models(protocol, &json, key) {
            return unavailable();
        }
        let mut names = Vec::new();
        collect_protocol_models(&json, key, &mut names, protocol);
        (PortalProbeResult::KeyAccepted, names)
    })
    .await
    .unwrap_or_else(|_| unavailable())
}

async fn request(
    endpoint: &str,
    key: &str,
    (kind, declared): (PortalProbeKind, Option<&str>),
    policy: AddressPolicy,
    pool: &PinnedClients,
    timeout: Duration,
    models: Option<&mut Vec<String>>,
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
    let (protocol, auth) = match (kind, declared) {
        (PortalProbeKind::KeyValidation, Some("anthropic")) => {
            (ApiProtocol::Anthropic, AuthMode::ProtocolDefault)
        }
        (PortalProbeKind::KeyValidation, Some("anthropic-bearer")) => {
            (ApiProtocol::Anthropic, AuthMode::ClaudeBearer)
        }
        (PortalProbeKind::KeyValidation, Some("gemini")) => {
            (ApiProtocol::Gemini, AuthMode::ProtocolDefault)
        }
        (PortalProbeKind::KeyValidation, None | Some("openai"))
        | (PortalProbeKind::Balance | PortalProbeKind::PluginBalance { .. }, _) => {
            (ApiProtocol::OpenAi, AuthMode::ProtocolDefault)
        }
        (PortalProbeKind::KeyValidation, Some(_)) => return PortalProbeResult::Unavailable,
    };
    let Ok(mut headers) = auth_headers(protocol, key, auth) else {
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
            if kind == PortalProbeKind::KeyValidation && declared.is_some() {
                let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
                    return PortalProbeResult::Unavailable;
                };
                if !valid_portal_models(protocol, &json, key) {
                    return PortalProbeResult::Unavailable;
                }
                if let Some(names) = models {
                    collect_protocol_models(&json, key, names, protocol);
                }
                return PortalProbeResult::KeyAccepted;
            }
            let result = parse_payload(&bytes, key, kind);
            if let (PortalProbeResult::KeyAccepted, Some(names)) = (result, models) {
                if let Ok(json) = serde_json::from_slice::<Value>(&bytes) {
                    collect_models(&json, key, names);
                }
            }
            result
        } else {
            parse_key_rejection(&bytes, status)
        }
    })
    .await
    .unwrap_or(PortalProbeResult::Unavailable)
}

fn collect_models(json: &Value, key: &str, names: &mut Vec<String>) {
    collect_protocol_models(json, key, names, response_protocol(json))
}

fn response_protocol(json: &Value) -> ApiProtocol {
    if json.get("models").is_some() && json.get("data").is_none() {
        ApiProtocol::Gemini
    } else if json.get("has_more").is_some() {
        ApiProtocol::Anthropic
    } else {
        ApiProtocol::OpenAi
    }
}

fn valid_portal_models(protocol: ApiProtocol, json: &Value, key: &str) -> bool {
    if signals_error(json) {
        return false;
    }
    let (array, field) = if protocol == ApiProtocol::Gemini {
        ("models", "name")
    } else {
        ("data", "id")
    };
    let mut valid = json.clone();
    if let Some(rows) = valid[array].as_array_mut() {
        rows.retain(|row| !row[field].as_str().is_some_and(|id| id.trim().is_empty()));
    }
    models_from_json(protocol, &valid, key).is_ok_and(|(count, _)| count > 0)
}

fn collect_protocol_models(
    json: &Value,
    key: &str,
    names: &mut Vec<String>,
    protocol: ApiProtocol,
) {
    let mut seen = std::collections::HashSet::new();
    let (array, field) = if protocol == ApiProtocol::Gemini {
        ("models", "name")
    } else {
        ("data", "id")
    };
    for row in json[array].as_array().into_iter().flatten() {
        let Some(id) = row[field].as_str().map(str::trim) else {
            continue;
        };
        let id = if protocol == ApiProtocol::Gemini {
            id.strip_prefix("models/").unwrap_or(id)
        } else {
            id
        };
        if id.is_empty()
            || id.len() > 256
            || id.contains(key)
            || id.to_ascii_lowercase().starts_with("sk-")
            || id.contains("://")
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._:/+@[]".contains(&b))
            || !seen.insert(id)
        {
            continue;
        }
        names.push(id.to_owned());
        if names.len() == 2048 {
            break;
        }
    }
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
            if valid_portal_models(response_protocol(&json), &json, key) {
                PortalProbeResult::KeyAccepted
            } else {
                PortalProbeResult::Unavailable
            }
        }
        PortalProbeKind::Balance | PortalProbeKind::PluginBalance { .. } => {
            let data = json.get("data").unwrap_or(&json);
            let currency = data.get("currency").and_then(Value::as_str);
            if signals_error(data)
                || !(currency == Some("CNY")
                    || (currency == Some("USD")
                        && matches!(kind, PortalProbeKind::PluginBalance { .. })))
            {
                return PortalProbeResult::Unavailable;
            }
            match data.get("balance").and_then(Value::as_f64) {
                // Even the one numeric output can be an echoed credential if a provider
                // uses an all-numeric key. Keep that ambiguous response out of IPC.
                Some(amount_cny)
                    if amount_cny.is_finite() && key.parse::<f64>().ok() != Some(amount_cny) =>
                {
                    if currency == Some("USD") {
                        PortalProbeResult::BalanceUsd {
                            amount_usd: amount_cny,
                        }
                    } else {
                        PortalProbeResult::Balance { amount_cny }
                    }
                }
                _ => PortalProbeResult::Unavailable,
            }
        }
    }
}

#[cfg(test)]
mod tests;
