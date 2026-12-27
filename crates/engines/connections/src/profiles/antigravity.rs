//! Lossless configuration switching for Antigravity (`~/.gemini/config/config.json`).
//!
//! Empirically verified on stock Windows Antigravity `2.40.0` (`language_server.exe`
//! `admincontrols.loadUserConfigSettings`):
//! - Top-level `gateway` (`enabled`, `url`, `wireProtocol`, `apiKey`) enters native
//!   `AUTH_MODE_ENTERPRISE_GATEWAY` without modifying `app.asar`, `Antigravity.exe`,
//!   environment variables, or stored Google OAuth tokens.
//! - Top-level `models.defaultModelId` selects the default model while allowing Tier 3
//!   gateway model discovery (`GET /v1/models` for `"openai"`, `GET /v1beta/models` for
//!   `"genai"`) and Tier 4 fallback to keep all gateway models available.
//! - Unrelated keys in `config.json` (`plugins`, `sidecars`, `skills`, `user_settings`,
//!   `conversation_groups`, etc.) are preserved across both directions.

use super::json::{merge_field, object, set, store_restored, Object};
use super::{file, ProfileError, ProfileFiles, ProviderProfile};
use serde_json::Value;

pub(super) const CONFIG: &str = "config.json";

pub(crate) fn portal_config_identity(files: &ProfileFiles) -> Result<Value, ProfileError> {
    // Startup plugin discovery rewrites config.json even while the key editor
    // is open. Keep all other fields, including the full gateway and models.
    let mut config = object(file(files, CONFIG)?, CONFIG)?;
    config.remove("plugins");
    Ok(Value::Object(config))
}

pub(super) fn normalize_wire_protocol(raw: Option<&str>) -> Result<&'static str, ProfileError> {
    match raw.map(str::trim) {
        None | Some("") | Some("openai") => Ok("openai"),
        Some("genai") => Ok("genai"),
        _ => Err(ProfileError::Invalid("wire_protocol")),
    }
}

pub(super) fn normalize_gateway_url(raw: &str, wire_protocol: &str) -> String {
    if wire_protocol == "genai" {
        endpoint_policy::genai_gateway(raw).to_owned()
    } else {
        endpoint_policy::openai_gateway(raw)
    }
}

fn has_gateway_route(config: &Object) -> Result<bool, ProfileError> {
    match config.get("gateway") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Object(gw)) => {
            let enabled = gw.get("enabled").and_then(Value::as_bool);
            let has_url = gw
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            let has_key = gw
                .get("apiKey")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            let has_headers = gw
                .get("customHeaders")
                .and_then(Value::as_object)
                .is_some_and(|m| !m.is_empty());
            Ok(enabled == Some(true)
                || (enabled != Some(false) && has_url)
                || has_key
                || has_headers)
        }
        Some(_) => Err(ProfileError::Invalid(CONFIG)),
    }
}

pub(super) fn validate_official(current: &ProfileFiles) -> Result<(), ProfileError> {
    let config = object(file(current, CONFIG)?, CONFIG)?;
    if has_gateway_route(&config)? {
        return Err(ProfileError::Conflict(CONFIG));
    }
    Ok(())
}

pub(crate) fn antigravity_probe_route(
    current: &ProfileFiles,
) -> Result<Option<super::ProbeRoute>, ProfileError> {
    let config = object(file(current, CONFIG)?, CONFIG)?;
    let Some(Value::Object(gw)) = config.get("gateway") else {
        return Ok(None);
    };
    if gw.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let Some(url) = gw
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let token = gw
        .get("apiKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let wire = match gw.get("wireProtocol") {
        None => "openai",
        Some(Value::String(s)) if s == "openai" => "openai",
        Some(Value::String(s)) if s == "genai" => "genai",
        _ => return Ok(None),
    };
    if gw
        .get("customHeaders")
        .is_some_and(|value| !value.is_null() && !value.as_object().is_some_and(Object::is_empty))
    {
        return Ok(None);
    }
    let mut route = super::ProbeRoute::new(url, token);
    route.wire_protocol = Some(wire);
    Ok(Some(route))
}

pub(super) fn provider(
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
) -> Result<ProfileFiles, ProfileError> {
    let wire_protocol = normalize_wire_protocol(profile.wire_protocol.as_deref())?;
    let mut config = object(file(current, CONFIG)?, CONFIG)?;

    // Reject malformed non-object gateway/models sections rather than silently overwriting them.
    if let Some(existing_gw) = config.get("gateway") {
        if !existing_gw.is_null() && !existing_gw.is_object() {
            return Err(ProfileError::Invalid(CONFIG));
        }
    }
    let mut models = match config.get("models") {
        None | Some(Value::Null) => Object::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(ProfileError::Invalid(CONFIG)),
    };

    let mut gw = Object::new();
    gw.insert("enabled".into(), Value::Bool(true));
    gw.insert(
        "url".into(),
        Value::String(normalize_gateway_url(&profile.base_url, wire_protocol)),
    );
    gw.insert("wireProtocol".into(), Value::String(wire_protocol.into()));
    gw.insert("apiKey".into(), Value::String(api_key.into()));
    config.insert("gateway".into(), Value::Object(gw));

    // Omit inline `models.list` so Antigravity performs Tier 3 gateway discovery and
    // exposes all models served by the gateway while using `defaultModelId` as default.
    models.remove("list");
    models.insert(
        "defaultModelId".into(),
        Value::String(profile.model.clone()),
    );
    config.insert("models".into(), Value::Object(models));

    let mut out = current.clone();
    set(&mut out, CONFIG, &config);
    Ok(out)
}

pub(super) fn official(
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
) -> Result<ProfileFiles, ProfileError> {
    let prior = file(saved, CONFIG)?;
    let old = object(prior, CONFIG)?;
    let after = object(file(applied, CONFIG)?, CONFIG)?;
    let now = file(current, CONFIG)?;
    if now.is_none() && prior.is_some() {
        return Err(ProfileError::Conflict(CONFIG));
    }
    let mut config = object(now, CONFIG)?;
    let empty = Object::new();
    let clean_official = !has_gateway_route(&old)?;
    let original = if clean_official { &old } else { &empty };

    let mut expected = after.clone();
    match config.get("gateway") {
        None | Some(Value::Null) => {
            // The desktop host can remove the gateway when returning to OAuth.
            config.remove("gateway");
            expected.remove("gateway");
        }
        Some(Value::Object(gateway)) if gateway.get("enabled") == Some(&Value::Bool(false)) => {
            // Disabled is safe only if all remaining routing fields still
            // belong to the recorded provider. Never clear an external key.
            let prior = after
                .get("gateway")
                .and_then(Value::as_object)
                .ok_or(ProfileError::Conflict(CONFIG))?;
            if gateway
                .iter()
                .any(|(field, value)| field != "enabled" && prior.get(field) != Some(value))
            {
                return Err(ProfileError::Conflict(CONFIG));
            }
            expected.insert("gateway".into(), Value::Object(gateway.clone()));
        }
        _ => {}
    }
    merge_field(&mut config, "gateway", original, &expected, CONFIG)?;
    if let Some(Value::Object(models)) = config.get_mut("models") {
        let prior = original
            .get("models")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let applied = after
            .get("models")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        if let Some(value) = models.get("defaultModelId") {
            if !value.is_string() {
                return Err(ProfileError::Conflict(CONFIG));
            }
        }
        // Selecting a different model in the host is not a change of route.
        match prior.get("defaultModelId") {
            Some(value) => {
                models.insert("defaultModelId".into(), value.clone());
            }
            None => {
                models.remove("defaultModelId");
            }
        }
        // A list added outside the manager after the switch belongs to the
        // user. Only a verified startup overlay has already been removed.
        if prior.contains_key("list")
            || applied.contains_key("list")
            || !models.get("list").is_some_and(Value::is_array)
        {
            merge_field(models, "list", prior, applied, CONFIG)?;
        }
        if models.is_empty() && !original.contains_key("models") {
            config.remove("models");
        }
    } else {
        merge_field(&mut config, "models", original, &after, CONFIG)?;
    }

    let mut out = current.clone();
    if has_gateway_route(&config)? {
        return Err(ProfileError::Conflict(CONFIG));
    }
    store_restored(&mut out, CONFIG, prior, &old, &config);
    Ok(out)
}
