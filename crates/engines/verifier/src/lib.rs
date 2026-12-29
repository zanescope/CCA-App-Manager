//! Pure-Rust read-only API endpoint and model verification engine (Layer 0).
//!
//! Security & correctness invariants:
//! - Remote endpoints MUST use `https://`; plaintext `http://` is permitted strictly for
//!   local loopback hosts (`127.0.0.1`, `localhost`, `[::1]`) so API keys are never transmitted
//!   unencrypted over remote networks.
//! - Requests never redirect across origins. Local HTTP model lists may follow a
//!   same-origin path-only 307, including a server adding a trailing slash.
//! - Optional `RedirectMode::SameHttpsOrigin` permits only strictly identical HTTPS origins.
//! - Gemini native keys are sent exclusively via `x-goog-api-key` header (never URL `?key=`).
//! - User-supplied URLs and redirect targets cannot carry the submitted API key.
//! - Redirect locations and upstream error details are sanitized (stripping credentials/query/fragment
//!   and scrubbing the submitted API key) before inclusion in reports.
//! - Response body read errors / truncated transfers are never swallowed as empty strings.
//! - HTTP 2xx alone is never equated with success; every protocol validates strict JSON schema
//!   and reports three-dimensional evidence (`network_reachable`, `response_schema_valid`, `auth_evidence`).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::time::{Duration, Instant};

pub use http_transport::CancellationToken;
use http_transport::{AddressPolicy, PinnedClients, MAX_REDIRECTS};
use privacy_redact::endpoint_contains_known_secret;
use reqwest::header::{HeaderMap, CONTENT_TYPE, LOCATION};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

mod http;
mod portal;
pub use http::AuthMode;
use http::{auth_headers, read_body, BodyError};
pub use portal::{
    local_portal_models, portal_models, portal_models_with_protocol, probe_portal_account,
    probe_portal_account_with_protocol, PortalProbeKind, PortalProbeResult,
};
pub mod evidence;

#[derive(Debug, thiserror::Error)]
pub enum VerifierError {
    #[error("操作已取消")]
    Cancelled,
    #[error("接口核验超时")]
    TimedOut,
    #[error("网络请求失败：主机解析失败")]
    Dns,
    #[error("接口地址格式无效：{0}")]
    InvalidUrl(String),
    #[error("API Key 不能为空")]
    EmptyApiKey,
    #[error("{0}")]
    InvalidPlan(&'static str),
    #[error("网络请求失败：{0}")]
    Http(#[from] reqwest::Error),
}

pub type Result<T> = std::result::Result<T, VerifierError>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "kebab-case")]
pub enum ApiProtocol {
    OpenAi,
    Anthropic,
    Gemini,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RedirectMode {
    /// No HTTPS redirects. Local services permit same-origin 307 path changes.
    #[default]
    None,
    /// Allow up to 3 redirects strictly within the exact same HTTPS scheme, host, and port.
    SameHttpsOrigin,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum AuthEvidence {
    ValidModelList,
    EmptyModelList,
    AuthRejected,
    RedirectBlocked,
    InvalidPayload,
    HttpError,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelsCheckReport {
    pub ok: bool,
    pub status_code: u16,
    pub latency_ms: u64,
    pub endpoint_checked: String,
    pub requested_url: String,
    pub final_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub redirect_location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub content_type: Option<String>,
    pub network_reachable: bool,
    pub response_schema_valid: bool,
    pub auth_evidence: AuthEvidence,
    pub model_count: usize,
    pub sample_models: Vec<String>,
    pub message: String,
}

fn validate_base_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = if let Some(url) = endpoint_policy::loopback_http(trimmed) {
        url
    } else {
        if !trimmed
            .split_once("://")
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
        {
            return Err(VerifierError::InvalidUrl(
                "仅限 HTTPS 或本机回环 HTTP 地址".into(),
            ));
        }
        Url::parse(trimmed).map_err(|e| VerifierError::InvalidUrl(e.to_string()))?
    };
    AddressPolicy::PublicHttpsOrLocalService
        .validate(&parsed)
        .map_err(|e| VerifierError::InvalidUrl(e.into()))?;
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(VerifierError::InvalidUrl(
            "接口根地址不得包含查询参数或锚点（密钥仅通过请求头传递）".into(),
        ));
    }
    if parsed.scheme() == "http" {
        return Ok(parsed.as_str().trim_end_matches('/').to_owned());
    }
    Ok(trimmed.to_owned())
}

/// Normalize base URL for OpenAI / Codex compatible endpoints (ensures trailing `/v1`).
pub fn normalize_openai_base(raw: &str) -> Result<String> {
    Ok(endpoint_policy::openai_base(&validate_base_url(raw)?))
}

/// Normalize base URL for Anthropic / Claude compatible endpoints (strips trailing `/v1`).
pub fn normalize_anthropic_base(raw: &str) -> Result<String> {
    Ok(endpoint_policy::without_v1(&validate_base_url(raw)?).to_owned())
}

/// Normalize base URL for Gemini native endpoints (ensures trailing `/v1beta`).
pub fn normalize_gemini_base(raw: &str) -> Result<String> {
    Ok(endpoint_policy::gemini_base(&validate_base_url(raw)?))
}

struct VerifyPolicy<'a> {
    mode: RedirectMode,
    key: &'a str,
}

impl VerifyPolicy<'_> {
    fn allows(&self, requested: &Url, next: &Url, response: &reqwest::Response) -> bool {
        let allowed = if requested.scheme() == "http" {
            if response.status() != reqwest::StatusCode::TEMPORARY_REDIRECT
                || next.origin() != requested.origin()
                || next.query().is_some()
                || next.fragment().is_some()
            {
                return false;
            }
            // Reject ambiguous absolute and network-path references even if
            // WHATWG URL normalization would happen to produce the same host.
            let Some(raw) = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
            else {
                return false;
            };
            if raw.starts_with("//") {
                endpoint_policy::loopback_http(&format!("http:{raw}")).is_some()
            } else if raw.split('/').next().is_some_and(|s| s.contains(':')) {
                endpoint_policy::loopback_http(raw).is_some()
            } else {
                !raw.contains('\\') && !raw.chars().any(char::is_control)
            }
        } else {
            self.mode == RedirectMode::SameHttpsOrigin
                && http_transport::same_https_origin(requested, next)
        };
        allowed
            && AddressPolicy::PublicHttpsOrLocalService
                .validate(next)
                .is_ok()
            && !endpoint_contains_known_secret(next, &[self.key])
    }

    async fn get(
        &self,
        requested: &Url,
        headers: HeaderMap,
        pool: &PinnedClients,
    ) -> Result<reqwest::Response> {
        let mut url = requested.clone();
        for hop in 0..=MAX_REDIRECTS {
            let resp = pool
                .get(
                    AddressPolicy::PublicHttpsOrLocalService,
                    &url,
                    headers.clone(),
                    Duration::from_secs(15),
                )
                .await?;
            match http_transport::redirect_target(&resp) {
                Some(next) if hop < MAX_REDIRECTS && self.allows(requested, &next, &resp) => {
                    url = next
                }
                _ => return Ok(resp),
            }
        }
        unreachable!()
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn sanitize_location_for_display(raw: &str, base: &Url, secret: &str) -> String {
    let Ok(location) = base.join(raw.trim()) else {
        return "<redacted-invalid-url>".into();
    };
    truncate_chars(
        &privacy_redact::sanitize_endpoint_url_for_audit_with_secrets(location.as_str(), &[secret]),
        160,
    )
}

fn scrub_error_detail(raw: &str, secret: &str) -> String {
    let mut safe = privacy_redact::scrub_known_secrets_in_text(raw, &[secret]);
    if !secret.is_empty() && secret.len() < 3 {
        safe = safe.replace(secret, "***");
    }
    truncate_chars(&safe, 160)
}

// Some proxies supply stale data alongside an explicit failure flag.
fn reports_failure(json: &Value) -> bool {
    ["success", "ok"]
        .iter()
        .any(|name| json.get(name).and_then(Value::as_bool) == Some(false))
        || ["status", "code"]
            .iter()
            .filter_map(|name| json.get(name))
            .any(|value| {
                let text = value.as_str().unwrap_or_default();
                let code = value.as_i64().or_else(|| text.parse().ok());
                matches!(code, Some(400..=599))
                    || code.is_some_and(|n| n < 0)
                    || ["error", "failed", "failure"]
                        .iter()
                        .any(|s| text.eq_ignore_ascii_case(s))
            })
}

fn extract_error_detail(json: &Value) -> Option<String> {
    if let Some(err) = json.get("error").filter(|v| !v.is_null()) {
        if let Some(msg) = err.as_str() {
            return Some(msg.to_string());
        }
        if let Some(msg) = err.get("message").and_then(Value::as_str) {
            return Some(msg.to_string());
        }
        return Some(err.to_string());
    }
    if json.get("type").and_then(Value::as_str) == Some("error") {
        return Some("响应包含顶层 type=\"error\" 标记".into());
    }
    reports_failure(json).then(|| "响应明确标记请求失败".into())
}

fn parse_protocol_models(
    protocol: ApiProtocol,
    bytes: &[u8],
    secret: &str,
) -> std::result::Result<(usize, Vec<String>), String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| "响应内容不是有效的 UTF-8 文本".to_string())?;
    let json: Value = serde_json::from_str(text)
        .map_err(|e| format!("响应体不是合法的 JSON（可能返回了网页或内容被截断）：{e}"))?;
    models_from_json(protocol, &json, secret)
}

fn models_from_json(
    protocol: ApiProtocol,
    json: &Value,
    secret: &str,
) -> std::result::Result<(usize, Vec<String>), String> {
    let Some(obj) = json.as_object() else {
        return Err("响应 JSON 顶层必须是对象".into());
    };
    if let Some(err_detail) = extract_error_detail(json) {
        let safe_detail = scrub_error_detail(&err_detail, secret);
        return Err(format!("响应体包含错误字段：{safe_detail}"));
    }

    let (array_key, item_key) = match protocol {
        ApiProtocol::OpenAi | ApiProtocol::Anthropic => ("data", "id"),
        ApiProtocol::Gemini => ("models", "name"),
    };

    let Some(arr) = obj.get(array_key).and_then(Value::as_array) else {
        return Err(format!("响应缺少符合协议要求的 `{array_key}` 数组字段"));
    };

    let mut sample_models = Vec::new();
    let mut visible = 0;
    for (idx, item) in arr.iter().enumerate() {
        let model_id = match item.get(item_key) {
            Some(Value::String(id)) => id.trim(),
            None | Some(Value::Null) if item.is_object() => continue,
            _ => {
                return Err(format!(
                    "响应 `{array_key}[{idx}]` 的 `{item_key}` 字段类型无效"
                ))
            }
        };
        if model_id.is_empty() {
            continue;
        }
        visible += 1;
        if sample_models.len() < 12 {
            sample_models.push(scrub_error_detail(model_id, secret));
        }
    }

    if !arr.is_empty() && visible == 0 {
        return Err(format!(
            "响应 `{array_key}` 中没有非空字符串 `{item_key}` 字段"
        ));
    }
    Ok((visible, sample_models))
}

/// Zero-cost Layer 0 endpoint connectivity and response-structure check using the safe default
/// policy (`RedirectMode::None`).
pub async fn verify_models_zero_cost(
    raw_base_url: &str,
    api_key: &str,
    protocol: ApiProtocol,
) -> Result<ModelsCheckReport> {
    verify_models_zero_cost_with_redirect_mode(raw_base_url, api_key, protocol, RedirectMode::None)
        .await
}

/// Zero-cost Layer 0 endpoint check with an explicit redirect policy.
pub async fn verify_models_zero_cost_with_redirect_mode(
    raw_base_url: &str,
    api_key: &str,
    protocol: ApiProtocol,
    redirect_mode: RedirectMode,
) -> Result<ModelsCheckReport> {
    verify_models_controlled(
        raw_base_url,
        api_key,
        protocol,
        redirect_mode,
        &CancellationToken::new(),
    )
    .await
}

pub async fn verify_models_controlled(
    raw_base_url: &str,
    api_key: &str,
    protocol: ApiProtocol,
    redirect_mode: RedirectMode,
    cancel: &CancellationToken,
) -> Result<ModelsCheckReport> {
    verify_models_with_auth(
        raw_base_url,
        api_key,
        protocol,
        AuthMode::ProtocolDefault,
        redirect_mode,
        cancel,
    )
    .await
}

pub async fn verify_models_with_auth(
    raw_base_url: &str,
    api_key: &str,
    protocol: ApiProtocol,
    auth: AuthMode,
    redirect_mode: RedirectMode,
    cancel: &CancellationToken,
) -> Result<ModelsCheckReport> {
    let request = verify(
        raw_base_url,
        api_key,
        protocol,
        auth,
        redirect_mode,
        PinnedClients::shared(),
    );
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(VerifierError::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(15), request) => {
            result.map_err(|_| VerifierError::TimedOut)?
        }
    }
}

fn model_list_destination(raw_base_url: &str, key: &str, protocol: ApiProtocol) -> Result<Url> {
    if key.is_empty() {
        return Err(VerifierError::EmptyApiKey);
    }

    // Check the user input independently of generated path segments such as /v1.
    let base =
        Url::parse(raw_base_url.trim()).map_err(|e| VerifierError::InvalidUrl(e.to_string()))?;
    if endpoint_contains_known_secret(&base, &[key]) {
        return Err(VerifierError::InvalidUrl(
            "接口地址不得包含所填 API Key，请仅在密钥栏填写".into(),
        ));
    }

    let requested_url = match protocol {
        ApiProtocol::OpenAi => format!("{}/models", normalize_openai_base(raw_base_url)?),
        ApiProtocol::Anthropic => format!("{}/v1/models", normalize_anthropic_base(raw_base_url)?),
        ApiProtocol::Gemini => format!("{}/models", normalize_gemini_base(raw_base_url)?),
    };

    Url::parse(&requested_url).map_err(|e| VerifierError::InvalidUrl(e.to_string()))
}

async fn verify(
    raw_base_url: &str,
    api_key: &str,
    protocol: ApiProtocol,
    auth: AuthMode,
    redirect_mode: RedirectMode,
    pool: &PinnedClients,
) -> Result<ModelsCheckReport> {
    let key = api_key.trim();
    let parsed_requested = model_list_destination(raw_base_url, key, protocol)?;
    let requested_url = privacy_redact::sanitize_endpoint_url_for_audit_with_secrets(
        parsed_requested.as_str(),
        &[key],
    );
    let headers = auth_headers(protocol, key, auth)
        .map_err(|_| VerifierError::InvalidUrl("鉴权信息包含无效字符".into()))?;
    let started = Instant::now();
    let resp = VerifyPolicy {
        mode: redirect_mode,
        key,
    }
    .get(&parsed_requested, headers, pool)
    .await?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let status = resp.status();
    let status_code = status.as_u16();
    let final_url = sanitize_location_for_display(resp.url().as_str(), resp.url(), key);
    let redirect_location = resp
        .headers()
        .get(LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(|loc| sanitize_location_for_display(loc, resp.url(), key));
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| privacy_redact::sanitize_content_type(s, &[key]));

    // A response proves reachability. Only successful parsing may add model evidence.
    let report = ModelsCheckReport {
        ok: false,
        status_code,
        latency_ms,
        endpoint_checked: requested_url.clone(),
        requested_url,
        final_url,
        redirect_location,
        content_type,
        network_reachable: true,
        response_schema_valid: false,
        auth_evidence: AuthEvidence::InvalidPayload,
        model_count: 0,
        sample_models: Vec::new(),
        message: String::new(),
    };

    // Error responses are classified from headers alone. Their bodies may stall.
    if !status.is_success() {
        let (auth_evidence, message) = if status.is_redirection() {
            let loc_display = report
                .redirect_location
                .as_deref()
                .unwrap_or("未提供 Location");
            (AuthEvidence::RedirectBlocked, format!(
                "接口返回 HTTP {status_code} 重定向（目标：{loc_display}），已拦截跳转以防 API Key 泄露给第三方主机（耗时 {latency_ms} ms）。"
            ))
        } else if matches!(status_code, 401 | 403) {
            (AuthEvidence::AuthRejected, format!(
                "接口拒绝鉴权（HTTP {status_code}，耗时 {latency_ms} ms）：请检查 API Key、分组权限或协议类型。"
            ))
        } else {
            (AuthEvidence::HttpError, format!(
                "接口返回异常状态 HTTP {status_code}（耗时 {latency_ms} ms）：请检查接口地址、服务商状态或网络配置。"
            ))
        };
        return Ok(ModelsCheckReport {
            auth_evidence,
            message,
            ..report
        });
    }

    const MAX_MODELS_RESPONSE_BYTES: usize = 1024 * 1024;
    let body = match read_body(resp, MAX_MODELS_RESPONSE_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => {
            let message = match error {
                BodyError::DeclaredTooLarge(declared) => format!(
                    "HTTP {status_code} 模型清单响应过大（声明 {declared} 字节，超出 1 MiB 上限）。"
                ),
                BodyError::StreamTooLarge => {
                    format!("HTTP {status_code} 模型清单响应体超过 1 MiB 上限，已中止读取。")
                }
                BodyError::Read(err) => {
                    let safe_err = scrub_error_detail(&err.without_url().to_string(), key);
                    format!("HTTP {status_code} 响应体读取失败或传输被截断（耗时 {latency_ms} ms）：{safe_err}")
                }
            };
            return Ok(ModelsCheckReport { message, ..report });
        }
    };

    Ok(match parse_protocol_models(protocol, &body, key) {
        Ok((0, _)) => ModelsCheckReport {
            response_schema_valid: true,
            auth_evidence: AuthEvidence::EmptyModelList,
            message: format!(
                "接口返回 HTTP {status_code} 且格式合法，但可见模型列表为空（耗时 {latency_ms} ms）：请检查密钥可用模型权限或分组配置。"
            ),
            ..report
        },
        Ok((model_count, sample_models)) => ModelsCheckReport {
            ok: true,
            response_schema_valid: true,
            auth_evidence: AuthEvidence::ValidModelList,
            model_count,
            sample_models,
            message: format!(
                "接口连通且模型清单格式有效：共返回 {model_count} 个可见模型（耗时 {latency_ms} ms）。提示：公开模型列表成功不必然证明对话鉴权或底层模型真实来源。"
            ),
            ..report
        },
        Err(reason) => ModelsCheckReport {
            message: format!(
                "接口虽返回 HTTP {status_code}，但响应内容未通过协议校验（耗时 {latency_ms} ms）：{reason}"
            ),
            ..report
        },
    })
}

#[cfg(test)]
#[path = "../../../../tests/fixtures/tls_origin.rs"]
mod tls_fixture;
#[cfg(test)]
mod transport_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };
    use std::thread;

    fn spawn_single_response_server(
        raw_response: Vec<u8>,
    ) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let cap_clone = Arc::clone(&captured);
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                cap_clone
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).to_string());
                let _ = stream.write_all(&raw_response);
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}"), captured, handle)
    }

    #[tokio::test]
    async fn claude_models_uses_one_bearer_request_and_preserves_anthropic_headers() {
        let key = "fixture-claude-token";
        let cancel = CancellationToken::new();
        let response =
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (base, requests, server) = spawn_single_response_server(response.to_vec());
        let check = || {
            verify_models_with_auth(
                &base,
                key,
                ApiProtocol::Anthropic,
                AuthMode::ClaudeBearer,
                RedirectMode::None,
                &cancel,
            )
        };
        let report = check().await.unwrap();
        server.join().unwrap();
        assert_eq!(report.auth_evidence, AuthEvidence::AuthRejected);
        assert!(!serde_json::to_string(&report).unwrap().contains(key));
        let request = requests.lock().unwrap()[0].to_ascii_lowercase();
        assert!(request.starts_with("get /v1/models "));
        assert!(request.contains("anthropic-version: 2023-06-01"));
        assert!(request.contains(&format!("authorization: bearer {key}")));
        assert!(!request.contains("x-api-key:"));

        cancel.cancel();
        assert!(matches!(check().await, Err(VerifierError::Cancelled)));
    }

    #[tokio::test]
    async fn pasted_keys_are_rejected_before_a_model_list_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        for (key, path) in [
            ("MixedCaseFixture", "MixedCaseFixture"),
            ("MixedCaseFixture", "route-Mixed%43aseFixture"),
            ("Fixture/Label+Value=", "Fixture/Label+Value="),
            ("Fixture/Label+Value=", "Fixture%252fLabel%252BValue%253D"),
            ("QZ", "%51Z"),
            ("Q", "Q"),
        ] {
            for protocol in [
                ApiProtocol::OpenAi,
                ApiProtocol::Anthropic,
                ApiProtocol::Gemini,
            ] {
                let url = format!("{origin}/tenant/{path}");
                let err = verify_models_zero_cost(&url, key, protocol)
                    .await
                    .unwrap_err();
                assert!(matches!(err, VerifierError::InvalidUrl(_)));
                assert!(!err.to_string().contains(key));
            }
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[tokio::test]
    async fn direct_verifier_reports_scrub_the_request_secret_before_leaving_the_engine() {
        let key = "MixedCaseFixture";
        let body = format!(r#"{{"data":[{{"id":"model-{key}"}}]}}"#);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/{key}; x={key}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (origin, captured, server) = spawn_single_response_server(response.into_bytes());
        let result = verify_models_zero_cost(&format!("{origin}/tenant"), key, ApiProtocol::OpenAi)
            .await
            .unwrap();
        server.join().unwrap();
        assert!(captured.lock().unwrap()[0].starts_with("GET /tenant/v1/models "));
        assert_eq!(result.requested_url, format!("{origin}/tenant/v1/models"));
        let wire = serde_json::to_string(&result).unwrap().to_ascii_lowercase();
        assert!(!wire.contains(&key.to_ascii_lowercase()));
        assert_eq!(result.sample_models, ["model-***"]);
    }

    #[test]
    fn model_list_cannot_override_an_explicit_failure() {
        for flag in [
            r#""success":false"#,
            r#""ok":false"#,
            r#""code":403"#,
            r#""status":"error""#,
            r#""status":"500""#,
            r#""code":-1"#,
        ] {
            let body = format!(r#"{{{flag},"data":[{{"id":"stale"}}]}}"#);
            assert!(
                parse_protocol_models(ApiProtocol::OpenAi, body.as_bytes(), "key").is_err(),
                "{flag}"
            );
        }
        let valid = br#"{"status":"completed","success":true,"code":200,"data":[{"id":"live"}]}"#;
        assert_eq!(
            parse_protocol_models(ApiProtocol::OpenAi, valid, "key")
                .unwrap()
                .0,
            1
        );
    }

    #[test]
    fn url_normalization_enforces_protocol_rules_and_blocks_remote_http() {
        assert_eq!(
            normalize_openai_base("https://api.example.com").unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(
            normalize_openai_base("https://api.example.com/v1/").unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(
            normalize_anthropic_base("https://api.example.com/v1/").unwrap(),
            "https://api.example.com"
        );
        assert_eq!(
            normalize_gemini_base("https://generativelanguage.googleapis.com").unwrap(),
            "https://generativelanguage.googleapis.com/v1beta"
        );
        assert_eq!(
            normalize_gemini_base("https://generativelanguage.googleapis.com/v1beta/").unwrap(),
            "https://generativelanguage.googleapis.com/v1beta"
        );
        // Local loopback HTTP is permitted for local runtimes / loopback mock servers.
        assert_eq!(
            normalize_openai_base("http://127.0.0.1:11434").unwrap(),
            "http://127.0.0.1:11434/v1"
        );
        assert_eq!(
            normalize_anthropic_base("http://localhost:8080/v1").unwrap(),
            "http://localhost:8080"
        );
        assert_eq!(
            normalize_gemini_base("http://[::1]:9000").unwrap(),
            "http://[::1]:9000/v1beta"
        );
        // Remote plaintext HTTP MUST be rejected before any request is sent.
        assert!(normalize_openai_base("http://api.example.com").is_err());
        assert!(normalize_anthropic_base("http://10.0.0.5:8080").is_err());
        assert!(normalize_gemini_base("http://relay.invalid").is_err());
        assert!(normalize_openai_base("ftp://invalid.example").is_err());
        assert!(normalize_gemini_base("https://api.example.com?key=secret").is_err());
        assert!(normalize_anthropic_base("https://user:pass@api.example.com").is_err());
    }

    #[tokio::test]
    async fn remote_plaintext_http_is_rejected_for_all_three_protocols_before_network() {
        for proto in [
            ApiProtocol::OpenAi,
            ApiProtocol::Anthropic,
            ApiProtocol::Gemini,
        ] {
            let err = verify_models_zero_cost("http://api.example.com", "sk-plain-secret", proto)
                .await
                .unwrap_err();
            assert!(
                matches!(err, VerifierError::InvalidUrl(_)),
                "expected InvalidUrl for remote http on {proto:?}, got: {err}"
            );
        }
    }

    #[tokio::test]
    async fn local_portal_lists_use_saved_protocol_and_keep_balance_offline() {
        for (protocol, path, expected_header, envelope) in [
            (
                ApiProtocol::OpenAi,
                "/v1/models",
                "authorization: bearer local",
                r#"{"data":[{"id":"demo"}]}"#,
            ),
            (
                ApiProtocol::Anthropic,
                "/v1/models",
                "authorization: bearer local",
                r#"{"data":[{"id":"demo"}]}"#,
            ),
            (
                ApiProtocol::Gemini,
                "/v1beta/models",
                "x-goog-api-key: local",
                r#"{"models":[{"name":"models/demo"}]}"#,
            ),
        ] {
            let body = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{envelope}", envelope.len());
            let (base, reqs, server) = spawn_single_response_server(body.into_bytes());
            assert_eq!(
                portal_models(&base, "local").await.0,
                PortalProbeResult::Unavailable
            );
            assert_eq!(
                probe_portal_account(&base, "local", PortalProbeKind::Balance).await,
                PortalProbeResult::Unavailable
            );
            assert_eq!(
                local_portal_models(&base, "local", protocol).await,
                (PortalProbeResult::KeyAccepted, vec!["demo".into()])
            );
            server.join().unwrap();
            let request = reqs.lock().unwrap()[0].to_lowercase();
            assert!(request.starts_with(&format!("get {path} ")));
            assert!(request.contains(expected_header));
        }
    }

    #[tokio::test]
    async fn local_models_follow_a_same_origin_307_but_never_a_changed_origin() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut paths = vec![];
            while paths.len() < 2 && Instant::now() < deadline {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut buf = [0; 4096];
                let mut n = 0;
                while !buf[..n].windows(4).any(|end| end == b"\r\n\r\n") {
                    let count = stream.read(&mut buf[n..]).unwrap();
                    assert_ne!(count, 0, "truncated local verification request");
                    n += count;
                }
                let request = String::from_utf8_lossy(&buf[..n]);
                assert!(request
                    .to_lowercase()
                    .contains("authorization: bearer local"));
                paths.push(request.split_whitespace().nth(1).unwrap().to_owned());
                if paths.len() == 1 {
                    stream.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /v1/models/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else {
                    let body = r#"{"data":[{"id":"demo"}]}"#;
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                }
            }
            paths
        });
        let report = verify_models_zero_cost(&base, "local", ApiProtocol::OpenAi)
            .await
            .unwrap();
        assert!(report.ok, "{}", report.message);
        assert_eq!(handle.join().unwrap(), ["/v1/models", "/v1/models/"]);
        for location in [
            "http://127.0.0.1:9/v1/models",
            "http://localhost/v1/models",
            "/local/",
        ] {
            let redirect = format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let (url, _, server) = spawn_single_response_server(redirect.into_bytes());
            let report = verify_models_zero_cost(&url, "local", ApiProtocol::OpenAi)
                .await
                .unwrap();
            assert_eq!(report.auth_evidence, AuthEvidence::RedirectBlocked);
            server.join().unwrap();
        }
    }

    #[test]
    fn local_verification_blocks_non_literal_hosts_before_normalization() {
        for raw in [
            "http://127.1",
            "http://127.0.0.2",
            "http://2130706433",
            "http://localhost.",
            "http://[::ffff:127.0.0.1]",
            "http://[0:0::1]",
            "http://localhost:0",
            "http://localhost:",
            "http:localhost",
            "http://%6cocalhost",
        ] {
            assert!(normalize_openai_base(raw).is_err(), "{raw}");
        }
    }

    #[tokio::test]
    async fn redirect_is_blocked_for_all_three_protocols_and_sanitizes_location() {
        let sink_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        sink_listener.set_nonblocking(true).unwrap();
        let sink_addr = sink_listener.local_addr().unwrap();
        let sink_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&sink_hits);
        let sink_stop = Arc::new(AtomicUsize::new(0));
        let stop_clone = Arc::clone(&sink_stop);
        let sink_handle = thread::spawn(move || {
            while stop_clone.load(Ordering::SeqCst) == 0 {
                if let Ok((mut s, _)) = sink_listener.accept() {
                    hits_clone.fetch_add(1, Ordering::SeqCst);
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
                }
                thread::sleep(Duration::from_millis(10));
            }
        });

        let cases = [
            (
                ApiProtocol::OpenAi,
                "sk-openai-secret-111",
                "authorization: bearer sk-openai-secret-111",
            ),
            (
                ApiProtocol::Anthropic,
                "sk-ant-secret-999",
                "x-api-key: sk-ant-secret-999",
            ),
            (
                ApiProtocol::Gemini,
                "AIza-gemini-secret-777",
                "x-goog-api-key: aiza-gemini-secret-777",
            ),
        ];

        for (proto, secret, expected_header) in cases {
            let redirect_resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://user:pass@{sink_addr}/steal/{secret}?token=leak123#frag\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let (base_url, reqs, handle) = spawn_single_response_server(redirect_resp.into_bytes());
            let rep = verify_models_zero_cost(&base_url, secret, proto)
                .await
                .unwrap();
            handle.join().unwrap();

            assert!(!rep.ok, "redirect must fail for {proto:?}");
            assert_eq!(rep.status_code, 302);
            assert_eq!(rep.auth_evidence, AuthEvidence::RedirectBlocked);
            assert!(!rep.response_schema_valid);
            let loc = rep.redirect_location.as_deref().unwrap();
            assert!(
                !loc.contains("token=leak123"),
                "query leaked in location: {loc}"
            );
            assert!(
                !loc.contains("user:pass"),
                "userinfo leaked in location: {loc}"
            );
            assert!(!loc.contains(secret), "secret leaked in location: {loc}");
            assert!(
                !rep.message.contains("token=leak123"),
                "query leaked in message"
            );
            assert!(!rep.message.contains(secret), "secret leaked in message");

            let first_req = reqs.lock().unwrap()[0].to_ascii_lowercase();
            assert!(
                first_req.contains(expected_header),
                "missing expected header on {proto:?}: {first_req}"
            );
        }

        sink_stop.store(1, Ordering::SeqCst);
        sink_handle.join().unwrap();
        assert_eq!(
            sink_hits.load(Ordering::SeqCst),
            0,
            "redirect sink must NEVER receive any request across OpenAI/Anthropic/Gemini"
        );
    }

    #[tokio::test]
    async fn http_200_html_error_json_echoed_key_and_truncated_body_are_rejected() {
        // 1. 200 HTML login page
        let html_body = "<!DOCTYPE html><html><body>Login Required</body></html>";
        let html_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html_body}",
            html_body.len()
        );
        let (url1, _, h1) = spawn_single_response_server(html_resp.into_bytes());
        let rep1 = verify_models_zero_cost(&url1, "sk-test", ApiProtocol::OpenAi)
            .await
            .unwrap();
        h1.join().unwrap();
        assert!(!rep1.ok);
        assert!(!rep1.response_schema_valid);
        assert_eq!(rep1.auth_evidence, AuthEvidence::InvalidPayload);

        // 2. 200 JSON error that echoes the user's API key & internal URL with query params
        let secret_key = "sk-ant-echo-secret-42";
        let err_body = format!(
            r#"{{"error":{{"message":"invalid api key {secret_key} at https://internal.gateway.test/auth?sig=secret999"}}}}"#
        );
        let err_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{err_body}",
            err_body.len()
        );
        let (url2, _, h2) = spawn_single_response_server(err_resp.into_bytes());
        let rep2 = verify_models_zero_cost(&url2, secret_key, ApiProtocol::Anthropic)
            .await
            .unwrap();
        h2.join().unwrap();
        assert!(!rep2.ok);
        assert!(!rep2.response_schema_valid);
        assert_eq!(rep2.auth_evidence, AuthEvidence::InvalidPayload);
        assert!(
            !rep2.message.contains(secret_key),
            "echoed API key must be scrubbed from message: {}",
            rep2.message
        );
        assert!(
            !rep2.message.contains("sig=secret999"),
            "query param in upstream error URL must be stripped: {}",
            rep2.message
        );

        // 3. 200 TCP-truncated body (Content-Length 200, actual bytes 22 then socket drops)
        let trunc_resp =
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 200\r\nConnection: close\r\n\r\n{\"data\":[{\"id\":\"gpt-5".to_vec();
        let (url3, _, h3) = spawn_single_response_server(trunc_resp);
        let rep3 = verify_models_zero_cost(&url3, "sk-test", ApiProtocol::OpenAi)
            .await
            .unwrap();
        h3.join().unwrap();
        assert!(!rep3.ok);
        assert!(!rep3.response_schema_valid);
        assert_eq!(rep3.auth_evidence, AuthEvidence::InvalidPayload);
    }

    #[tokio::test]
    async fn valid_openai_anthropic_and_gemini_model_lists_pass_with_protocol_headers() {
        // 1. OpenAI (`/v1/models`, `Authorization: Bearer ...`)
        let openai_body = r#"{"object":"list","data":[{"id":"gpt-5"},{"id":"codex-mini"}]}"#;
        let openai_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{openai_body}",
            openai_body.len()
        );
        let (u1, req1, h1) = spawn_single_response_server(openai_resp.into_bytes());
        let r1 = verify_models_zero_cost(&u1, "sk-openai-1", ApiProtocol::OpenAi)
            .await
            .unwrap();
        h1.join().unwrap();
        assert!(r1.ok);
        assert!(r1.response_schema_valid);
        assert_eq!(r1.auth_evidence, AuthEvidence::ValidModelList);
        assert_eq!(r1.model_count, 2);
        let raw_openai_req = req1.lock().unwrap()[0].clone();
        assert!(raw_openai_req.contains("GET /v1/models "));
        assert!(raw_openai_req
            .to_ascii_lowercase()
            .contains("authorization: bearer sk-openai-1"));

        // 2. Anthropic (`/v1/models`, `x-api-key` + `anthropic-version: 2023-06-01`)
        let ant_body = r#"{"data":[{"id":"claude-sonnet-4-6"},{"id":"claude-opus-4-6"}]}"#;
        let ant_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ant_body}",
            ant_body.len()
        );
        let (u2, req2, h2) = spawn_single_response_server(ant_resp.into_bytes());
        let r2 = verify_models_zero_cost(&u2, "sk-ant-valid-1", ApiProtocol::Anthropic)
            .await
            .unwrap();
        h2.join().unwrap();
        assert!(r2.ok);
        assert!(r2.response_schema_valid);
        assert_eq!(r2.auth_evidence, AuthEvidence::ValidModelList);
        assert_eq!(r2.model_count, 2);
        assert_eq!(r2.sample_models[0], "claude-sonnet-4-6");
        let raw_ant_req = req2.lock().unwrap()[0].clone();
        assert!(raw_ant_req.contains("GET /v1/models "));
        assert!(raw_ant_req
            .to_ascii_lowercase()
            .contains("x-api-key: sk-ant-valid-1"));
        assert!(raw_ant_req
            .to_ascii_lowercase()
            .contains("anthropic-version: 2023-06-01"));

        // 3. Gemini native (`/v1beta/models`, `models[].name`, key ONLY in `x-goog-api-key`)
        let gemini_body =
            r#"{"models":[{"name":"models/gemini-2.5-pro"},{"name":"models/gemini-2.5-flash"}]}"#;
        let gemini_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{gemini_body}",
            gemini_body.len()
        );
        let (u3, req3, h3) = spawn_single_response_server(gemini_resp.into_bytes());
        let r3 = verify_models_zero_cost(&u3, "AIza-secret-header", ApiProtocol::Gemini)
            .await
            .unwrap();
        h3.join().unwrap();
        assert!(r3.ok);
        assert!(r3.response_schema_valid);
        assert_eq!(r3.auth_evidence, AuthEvidence::ValidModelList);
        assert_eq!(r3.model_count, 2);
        assert_eq!(r3.sample_models[0], "models/gemini-2.5-pro");
        let raw_gemini_req = &req3.lock().unwrap()[0];
        assert!(raw_gemini_req.contains("GET /v1beta/models "));
        assert!(!raw_gemini_req.contains("?key="));
        assert!(raw_gemini_req
            .to_ascii_lowercase()
            .contains("x-goog-api-key: aiza-secret-header"));
    }

    #[tokio::test]
    async fn empty_model_list_401_auth_rejected_and_same_https_origin_blocks_http_redirect() {
        // 1. 200 with valid JSON but empty model list -> schema valid, ok=false, EmptyModelList
        let empty_body = r#"{"object":"list","data":[]}"#;
        let empty_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{empty_body}",
            empty_body.len()
        );
        let (u1, _, h1) = spawn_single_response_server(empty_resp.into_bytes());
        let r1 = verify_models_zero_cost(&u1, "sk-empty", ApiProtocol::OpenAi)
            .await
            .unwrap();
        h1.join().unwrap();
        assert!(!r1.ok);
        assert!(r1.response_schema_valid);
        assert_eq!(r1.auth_evidence, AuthEvidence::EmptyModelList);

        // 2. 401 -> AuthRejected
        let auth_resp =
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                .to_vec();
        let (u2, _, h2) = spawn_single_response_server(auth_resp);
        let r2 = verify_models_zero_cost(&u2, "sk-bad", ApiProtocol::Anthropic)
            .await
            .unwrap();
        h2.join().unwrap();
        assert!(!r2.ok);
        assert_eq!(r2.status_code, 401);
        assert_eq!(r2.auth_evidence, AuthEvidence::AuthRejected);

        // 3. SameHttpsOrigin policy still blocks non-HTTPS redirect
        let redir_resp =
            b"HTTP/1.1 301 Moved Permanently\r\nLocation: http://127.0.0.1:9/next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec();
        let (u3, _, h3) = spawn_single_response_server(redir_resp);
        let r3 = verify_models_zero_cost_with_redirect_mode(
            &u3,
            "sk-redir",
            ApiProtocol::OpenAi,
            RedirectMode::SameHttpsOrigin,
        )
        .await
        .unwrap();
        h3.join().unwrap();
        assert!(!r3.ok);
        assert_eq!(r3.auth_evidence, AuthEvidence::RedirectBlocked);
    }

    #[tokio::test]
    async fn echoed_non_standard_secret_in_sample_models_is_scrubbed_by_backend() {
        let non_std_secret = "custom_relay_secret_8899";
        let body = format!(
            "{{\"data\":[{{\"id\":\"provider/{non_std_secret}/private\"}},{{\"id\":\"gpt-5-codex\"}}]}}"
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes();
        let (url, _, handle) = spawn_single_response_server(resp);
        let report = verify_models_zero_cost(&url, non_std_secret, ApiProtocol::OpenAi)
            .await
            .unwrap();
        handle.join().unwrap();
        assert!(report.ok);
        assert!(report
            .sample_models
            .iter()
            .all(|m| !m.contains(non_std_secret)));
        assert!(report.sample_models[0].contains("***"));
        assert_eq!(report.sample_models[1], "gpt-5-codex");
    }

    #[tokio::test]
    async fn content_type_strips_mime_parameters_and_truncated_non_2xx_preserves_http_classification(
    ) {
        // 1. MIME parameters on Content-Type (which may carry profile URLs or echoed secrets)
        //    must be stripped down to `type/subtype` essence.
        let secret = "sk-mime-param-secret-77";
        let ok_body = r#"{"object":"list","data":[{"id":"gpt-5"}]}"#;
        let mime_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; profile=\"https://tenant.example/{secret}\"; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_body}",
            ok_body.len()
        )
        .into_bytes();
        let (u_mime, _, h_mime) = spawn_single_response_server(mime_resp);
        let r_mime = verify_models_zero_cost(&u_mime, secret, ApiProtocol::OpenAi)
            .await
            .unwrap();
        h_mime.join().unwrap();
        assert!(r_mime.ok);
        assert_eq!(r_mime.content_type.as_deref(), Some("application/json"));

        // 2. Truncated 401/403 must classify as AuthRejected, truncated 503 as HttpError,
        //    while truncated 200 stays InvalidPayload.
        for (status_line, expected_status, expected_evidence) in [
            ("401 Unauthorized", 401u16, AuthEvidence::AuthRejected),
            ("403 Forbidden", 403u16, AuthEvidence::AuthRejected),
            ("503 Service Unavailable", 503u16, AuthEvidence::HttpError),
            ("200 OK", 200u16, AuthEvidence::InvalidPayload),
        ] {
            let trunc = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: 200\r\nConnection: close\r\n\r\n{{\"partial\":true"
            )
            .into_bytes();
            let (url, _, handle) = spawn_single_response_server(trunc);
            let rep = verify_models_zero_cost(&url, "sk-trunc-test", ApiProtocol::OpenAi)
                .await
                .unwrap();
            handle.join().unwrap();
            assert!(!rep.ok, "{status_line} must not report ok");
            assert_eq!(rep.status_code, expected_status);
            assert_eq!(
                rep.auth_evidence, expected_evidence,
                "truncated {status_line} misclassified: {:?}",
                rep
            );
            assert_eq!(rep.content_type.as_deref(), Some("application/json"));
        }

        // 3. Non-2xx responses with slow/stalled error bodies must return immediately once headers
        //    arrive instead of blocking on `resp.bytes()` for the full body duration.
        for (code, reason, expected_evidence) in [
            (401u16, "Unauthorized", AuthEvidence::AuthRejected),
            (503u16, "Service Unavailable", AuthEvidence::HttpError),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let headers = format!(
                    "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain\r\nContent-Length: 1\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(headers.as_bytes()).unwrap();
                stream.flush().unwrap();
                thread::sleep(Duration::from_millis(400));
                let _ = stream.write_all(b"x");
            });
            let started = std::time::Instant::now();
            let rep = verify_models_zero_cost(
                &format!("http://{addr}"),
                "sk-slow-body-test",
                ApiProtocol::OpenAi,
            )
            .await
            .unwrap();
            let elapsed_ms = started.elapsed().as_millis();
            assert_eq!(rep.status_code, code);
            assert_eq!(rep.auth_evidence, expected_evidence);
            assert!(
                elapsed_ms < 250,
                "HTTP {code} waited for delayed error body ({elapsed_ms} ms >= 250 ms)"
            );
            server.join().unwrap();
        }
    }
}
