//! Pure-Rust zero-cost API key verification (`GET /v1/models`) and minimal
//! connectivity probe for OpenAI-compatible and Anthropic-compatible endpoints.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum VerifierError {
    #[error("invalid endpoint URL: {0}")]
    InvalidUrl(String),
    #[error("empty API key")]
    EmptyApiKey,
    #[error("http request error: {0}")]
    Http(#[from] reqwest::Error),
}

pub type Result<T> = std::result::Result<T, VerifierError>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ApiProtocol {
    OpenAi,
    Anthropic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsCheckReport {
    pub ok: bool,
    pub status_code: u16,
    pub latency_ms: u64,
    pub endpoint_checked: String,
    pub model_count: usize,
    pub sample_models: Vec<String>,
    pub message: String,
}

/// Normalize base URL for OpenAI / Codex Responses API (ensures trailing `/v1`).
pub fn normalize_openai_base(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed).map_err(|e| VerifierError::InvalidUrl(e.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(VerifierError::InvalidUrl(
            "only http and https schemes are supported".into(),
        ));
    }
    if trimmed.ends_with("/v1") {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}/v1"))
    }
}

/// Normalize base URL for Anthropic / Claude Code (strips trailing `/v1`).
pub fn normalize_anthropic_base(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed).map_err(|e| VerifierError::InvalidUrl(e.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(VerifierError::InvalidUrl(
            "only http and https schemes are supported".into(),
        ));
    }
    Ok(trimmed
        .strip_suffix("/v1")
        .unwrap_or(trimmed)
        .trim_end_matches('/')
        .to_string())
}

/// Zero-cost API key & endpoint check via `GET /v1/models`.
pub async fn verify_models_zero_cost(
    raw_base_url: &str,
    api_key: &str,
    protocol: ApiProtocol,
) -> Result<ModelsCheckReport> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err(VerifierError::EmptyApiKey);
    }

    let endpoint = match protocol {
        ApiProtocol::OpenAi => format!("{}/models", normalize_openai_base(raw_base_url)?),
        ApiProtocol::Anthropic => format!("{}/v1/models", normalize_anthropic_base(raw_base_url)?),
    };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("CCA-App-Manager/0.1.0")
        .build()?;

    let mut req = client.get(&endpoint);
    req = match protocol {
        ApiProtocol::OpenAi => req.bearer_auth(key),
        ApiProtocol::Anthropic => req
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01"),
    };

    let started = Instant::now();
    let resp = req.send().await?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();

    let mut sample_models = Vec::new();
    let mut model_count = 0usize;
    if let Ok(json) = serde_json::from_str::<Value>(&body_text) {
        if let Some(arr) = json.get("data").and_then(Value::as_array) {
            model_count = arr.len();
            for item in arr.iter().take(12) {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    sample_models.push(id.to_string());
                }
            }
        }
    }

    let ok = status.is_success();
    let message = if ok {
        format!("零成本验 Key 通过：返回 {model_count} 个可见模型（耗时 {latency_ms} ms）。")
    } else {
        format!(
            "接口返回 HTTP {}（耗时 {} ms）：请检查 Key、分组权限或网络代理。",
            status.as_u16(),
            latency_ms
        )
    };

    Ok(ModelsCheckReport {
        ok,
        status_code: status.as_u16(),
        latency_ms,
        endpoint_checked: endpoint,
        model_count,
        sample_models,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_normalization_enforces_protocol_rules() {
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
        assert!(normalize_openai_base("ftp://invalid.example").is_err());
    }
}
