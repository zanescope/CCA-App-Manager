//! Antigravity App native LLM Gateway (`AUTH_MODE_ENTERPRISE_GATEWAY` via `AGY_LLM_GATEWAY_*`)
//! and Antigravity/Gemini CLI (`GOOGLE_GEMINI_BASE_URL` + `settings.json`) route planners.
//!
//! Empirically verified on stock Windows Antigravity App `2.38.0` (`language_server.exe`):
//! - `AGY_LLM_GATEWAY_WIRE_PROTOCOL` accepts `"openai"` or `"genai"`
//! - `"openai"` discovers `GET /v1/models` and infers via `POST /v1/chat/completions`
//! - `"genai"` discovers `GET /v1beta/models?pageSize=1000` and infers via
//!   `POST /v1beta/models/{model}:streamGenerateContent?alt=sse`
//! - Switching between Official Google OAuth and Provider Gateway never modifies or erases
//!   user Google OAuth credentials.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{AntigravityError, Result};

/// All environment variable keys managed by CCA for Antigravity App's native gateway mode.
/// Clearing these keys returns `language_server` cleanly to Official Google OAuth without
/// touching stored Google OAuth tokens.
pub const AGY_LLM_GATEWAY_ENV_KEYS: &[&str] = &[
    "AGY_LLM_GATEWAY_URL",
    "AGY_LLM_GATEWAY_API_KEY",
    "AGY_LLM_GATEWAY_WIRE_PROTOCOL",
    "AGY_LLM_GATEWAY_MODELS",
    "AGY_LLM_GATEWAY_EXTRA_MODELS",
    "AGY_LLM_GATEWAY_HEADERS",
    "AGY_LLM_GATEWAY_TIER_PRO",
    "AGY_LLM_GATEWAY_TIER_FLASH",
    "AGY_LLM_GATEWAY_TIER_FLASH_LITE",
];

/// Wire protocol supported by Antigravity `language_server` native gateway mode.
#[derive(ts_rs::TS, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AntigravityGatewayWireProtocol {
    /// OpenAI-compatible gateway (`/v1/models`, `/v1/chat/completions`, `Authorization: Bearer`).
    OpenAi,
    /// Google GenAI / Gemini REST gateway (`/v1beta/models`, `:streamGenerateContent?alt=sse`).
    GenAi,
}

impl AntigravityGatewayWireProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::GenAi => "genai",
        }
    }
}

/// Validated non-secret configuration for an Antigravity App third-party gateway route.
#[derive(ts_rs::TS, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityGatewayRoute {
    pub base_url: String,
    pub wire_protocol: AntigravityGatewayWireProtocol,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub tier_pro: Option<String>,
    #[serde(default)]
    pub tier_flash: Option<String>,
    #[serde(default)]
    pub tier_flash_lite: Option<String>,
}

/// Patch plan for Antigravity CLI (`~/.gemini/antigravity-cli/settings.json`) and
/// Gemini CLI (`GOOGLE_GEMINI_BASE_URL` + `GEMINI_API_KEY`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityCliRoutePlan {
    pub normalized_base_url: String,
    pub settings_json: Value,
    pub env_updates: BTreeMap<String, String>,
}

/// Validate that a provider endpoint URL is strictly `https://` with no embedded credentials,
/// query string, fragment, whitespace, backslash, or control characters.
pub fn validate_https_endpoint(raw: &str) -> Result<String> {
    if raw
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || raw.is_empty()
    {
        return Err(AntigravityError::InvalidGatewayConfig(
            "服务商地址包含空白、反斜杠或控制字符。".into(),
        ));
    }
    let trimmed = raw;
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(AntigravityError::InvalidGatewayConfig(
            "服务商地址必须使用 https:// 协议。".into(),
        ));
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(AntigravityError::InvalidGatewayConfig(
            "服务商地址仅允许 https:// 协议。".into(),
        ));
    }
    if rest.contains('?') || rest.contains('#') {
        return Err(AntigravityError::InvalidGatewayConfig(
            "服务商地址不能包含查询参数或锚点片段。".into(),
        ));
    }
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(AntigravityError::InvalidGatewayConfig(
            "服务商地址缺少合法主机名或包含嵌入凭据。".into(),
        ));
    }
    let host = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = after_open.split_once(']') else {
            return Err(AntigravityError::InvalidGatewayConfig(
                "IPv6 主机格式无效。".into(),
            ));
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(AntigravityError::InvalidGatewayConfig(
                "IPv6 地址格式无效。".into(),
            ));
        }
        if !tail.is_empty() {
            let Some(port) = tail.strip_prefix(':') else {
                return Err(AntigravityError::InvalidGatewayConfig(
                    "IPv6 端口格式无效。".into(),
                ));
            };
            if port.parse::<u16>().ok().filter(|&p| p > 0).is_none() {
                return Err(AntigravityError::InvalidGatewayConfig(
                    "服务商地址端口超出合法范围（1-65535）。".into(),
                ));
            }
        }
        ipv6
    } else {
        let mut parts = authority.split(':');
        let h = parts.next().unwrap_or_default();
        if let Some(port) = parts.next() {
            if parts.next().is_some() || port.parse::<u16>().ok().filter(|&p| p > 0).is_none() {
                return Err(AntigravityError::InvalidGatewayConfig(
                    "服务商地址端口格式无效或超出范围。".into(),
                ));
            }
        }
        h
    };
    let non_public = host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| match ip {
            std::net::IpAddr::V4(v4) => {
                let [a, b, c, _] = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_multicast()
                    || v4.is_broadcast()
                    || (a == 100 && (64..=127).contains(&b))
                    || (a == 192 && b == 0 && (c == 0 || c == 2))
                    || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                    || (a == 203 && b == 0 && c == 113)
                    || a >= 224
            }
            std::net::IpAddr::V6(v6) => {
                let [a, b, ..] = v6.segments();
                !((a & 0xe000) == 0x2000
                    && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                    && a != 0x2002
                    && !(a == 0x3fff && b < 0x1000))
            }
        });
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        || non_public
    {
        return Err(AntigravityError::InvalidGatewayConfig(
            "服务商主机名无效或指向非公网保留地址。".into(),
        ));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

fn validate_non_control_token(label: &str, value: &str) -> Result<String> {
    if value.chars().any(char::is_control) {
        return Err(AntigravityError::InvalidGatewayConfig(format!(
            "{label} 不能包含控制字符。"
        )));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AntigravityError::InvalidGatewayConfig(format!(
            "{label} 不能为空。"
        )));
    }
    Ok(trimmed.to_string())
}

fn normalize_gateway_url(raw: &str, protocol: AntigravityGatewayWireProtocol) -> Result<String> {
    let clean = validate_https_endpoint(raw)?;
    match protocol {
        AntigravityGatewayWireProtocol::OpenAi => {
            let after_scheme = clean.split_once("://").map(|(_, r)| r).unwrap_or_default();
            if after_scheme.contains('/') {
                Ok(clean)
            } else {
                Ok(format!("{clean}/v1"))
            }
        }
        AntigravityGatewayWireProtocol::GenAi => {
            if let Some(stripped) = clean.strip_suffix("/v1beta") {
                Ok(stripped.trim_end_matches('/').to_string())
            } else {
                Ok(clean)
            }
        }
    }
}

/// Build the exact `AGY_LLM_GATEWAY_*` environment variable map for launching
/// Antigravity `language_server` in third-party gateway mode.
pub fn build_gateway_env_patch(
    route: &AntigravityGatewayRoute,
    api_key: &str,
) -> Result<BTreeMap<String, String>> {
    let url = normalize_gateway_url(&route.base_url, route.wire_protocol)?;
    let key = validate_non_control_token("API 密钥", api_key)?;

    let mut env = BTreeMap::new();
    env.insert("AGY_LLM_GATEWAY_URL".into(), url);
    env.insert("AGY_LLM_GATEWAY_API_KEY".into(), key);
    env.insert(
        "AGY_LLM_GATEWAY_WIRE_PROTOCOL".into(),
        route.wire_protocol.as_str().into(),
    );

    if !route.models.is_empty() {
        let mut cleaned = Vec::with_capacity(route.models.len());
        for model in &route.models {
            let m = validate_non_control_token("模型名", model)?;
            if m.contains(',') {
                return Err(AntigravityError::InvalidGatewayConfig(
                    "模型名中不能包含逗号。".into(),
                ));
            }
            cleaned.push(m);
        }
        env.insert("AGY_LLM_GATEWAY_MODELS".into(), cleaned.join(","));
    }

    for (env_key, opt_val, label) in [
        ("AGY_LLM_GATEWAY_TIER_PRO", &route.tier_pro, "Pro 档位模型"),
        (
            "AGY_LLM_GATEWAY_TIER_FLASH",
            &route.tier_flash,
            "Flash 档位模型",
        ),
        (
            "AGY_LLM_GATEWAY_TIER_FLASH_LITE",
            &route.tier_flash_lite,
            "Flash Lite 档位模型",
        ),
    ] {
        if let Some(raw_val) = opt_val {
            if !raw_val.trim().is_empty() {
                env.insert(env_key.into(), validate_non_control_token(label, raw_val)?);
            }
        }
    }

    Ok(env)
}

/// Plan a lossless provider switch for Antigravity CLI (`~/.gemini/antigravity-cli/settings.json`)
/// and Gemini CLI (`GOOGLE_GEMINI_BASE_URL` + `GEMINI_API_KEY`), preserving unrelated keys.
pub fn plan_antigravity_cli_provider_patch(
    existing_settings: &Value,
    raw_base_url: &str,
    api_key: &str,
) -> Result<AntigravityCliRoutePlan> {
    let normalized_base_url =
        normalize_gateway_url(raw_base_url, AntigravityGatewayWireProtocol::GenAi)?;
    let key = validate_non_control_token("API 密钥", api_key)?;

    let mut root = match existing_settings {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        _ => {
            return Err(AntigravityError::InvalidGatewayConfig(
                "Antigravity CLI settings.json 根节点必须为 JSON 对象。".into(),
            ));
        }
    };
    root.insert("modelProvider".into(), Value::String("gemini".into()));

    let mut env_updates = BTreeMap::new();
    env_updates.insert("GOOGLE_GEMINI_BASE_URL".into(), normalized_base_url.clone());
    env_updates.insert("GEMINI_API_KEY".into(), key);

    Ok(AntigravityCliRoutePlan {
        normalized_base_url,
        settings_json: Value::Object(root),
        env_updates,
    })
}

/// Restore Antigravity CLI `settings.json` back to official login by removing `modelProvider: "gemini"`
/// while preserving all unrelated user keys.
pub fn plan_antigravity_cli_official_restore(existing_settings: &Value) -> Result<Value> {
    let mut root = match existing_settings {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        _ => {
            return Err(AntigravityError::InvalidGatewayConfig(
                "Antigravity CLI settings.json 根节点必须为 JSON 对象。".into(),
            ));
        }
    };
    if root
        .get("modelProvider")
        .and_then(Value::as_str)
        .is_some_and(|v| v.eq_ignore_ascii_case("gemini"))
    {
        root.remove("modelProvider");
    }
    Ok(Value::Object(root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_openai_and_genai_gateway_env_patches() {
        let openai_route = AntigravityGatewayRoute {
            base_url: "https://gateway.example.com/".into(),
            wire_protocol: AntigravityGatewayWireProtocol::OpenAi,
            models: vec!["gpt-5".into(), "claude-sonnet-4-5".into()],
            tier_pro: Some("gpt-5".into()),
            tier_flash: Some("claude-sonnet-4-5".into()),
            tier_flash_lite: None,
        };
        let env = build_gateway_env_patch(&openai_route, "sk-test-123").unwrap();
        assert_eq!(env["AGY_LLM_GATEWAY_URL"], "https://gateway.example.com/v1");
        assert_eq!(env["AGY_LLM_GATEWAY_API_KEY"], "sk-test-123");
        assert_eq!(env["AGY_LLM_GATEWAY_WIRE_PROTOCOL"], "openai");
        assert_eq!(env["AGY_LLM_GATEWAY_MODELS"], "gpt-5,claude-sonnet-4-5");
        assert_eq!(env["AGY_LLM_GATEWAY_TIER_PRO"], "gpt-5");
        assert_eq!(env["AGY_LLM_GATEWAY_TIER_FLASH"], "claude-sonnet-4-5");
        assert!(!env.contains_key("AGY_LLM_GATEWAY_TIER_FLASH_LITE"));

        let genai_route = AntigravityGatewayRoute {
            base_url: "https://gemini-proxy.example.com/v1beta/".into(),
            wire_protocol: AntigravityGatewayWireProtocol::GenAi,
            models: vec![],
            tier_pro: None,
            tier_flash: None,
            tier_flash_lite: None,
        };
        let genai_env = build_gateway_env_patch(&genai_route, "AIza-test").unwrap();
        assert_eq!(
            genai_env["AGY_LLM_GATEWAY_URL"],
            "https://gemini-proxy.example.com"
        );
        assert_eq!(genai_env["AGY_LLM_GATEWAY_WIRE_PROTOCOL"], "genai");
        assert!(!genai_env.contains_key("AGY_LLM_GATEWAY_MODELS"));
    }

    #[test]
    fn rejects_non_https_credentials_queries_and_control_chars() {
        for bad in [
            "http://gateway.example.com",
            "https://user:pass@gateway.example.com",
            "https://gateway.example.com?x=1",
            "https://gateway.example.com#frag",
            "https://gateway.example.com\n",
            "https://gateway.example.com\\path",
            "https://",
        ] {
            let route = AntigravityGatewayRoute {
                base_url: bad.into(),
                wire_protocol: AntigravityGatewayWireProtocol::OpenAi,
                models: vec![],
                tier_pro: None,
                tier_flash: None,
                tier_flash_lite: None,
            };
            assert!(
                build_gateway_env_patch(&route, "sk-ok").is_err(),
                "expected rejection for {bad}"
            );
        }

        let valid_route = AntigravityGatewayRoute {
            base_url: "https://gateway.example.com/v1".into(),
            wire_protocol: AntigravityGatewayWireProtocol::OpenAi,
            models: vec!["bad,model".into()],
            tier_pro: None,
            tier_flash: None,
            tier_flash_lite: None,
        };
        assert!(build_gateway_env_patch(&valid_route, "sk-ok").is_err());
    }

    #[test]
    fn cli_settings_roundtrip_preserves_unrelated_keys() {
        let initial = json!({
            "theme": "dark",
            "telemetry": false
        });
        let patched = plan_antigravity_cli_provider_patch(
            &initial,
            "https://gemini.example.com/v1beta",
            "AIza-cli-key",
        )
        .unwrap();
        assert_eq!(patched.normalized_base_url, "https://gemini.example.com");
        assert_eq!(patched.settings_json["modelProvider"], "gemini");
        assert_eq!(patched.settings_json["theme"], "dark");
        assert_eq!(
            patched.env_updates["GOOGLE_GEMINI_BASE_URL"],
            "https://gemini.example.com"
        );
        assert_eq!(patched.env_updates["GEMINI_API_KEY"], "AIza-cli-key");

        let restored = plan_antigravity_cli_official_restore(&patched.settings_json).unwrap();
        assert!(restored.get("modelProvider").is_none());
        assert_eq!(restored["theme"], "dark");
        assert_eq!(restored["telemetry"], false);
    }
}
