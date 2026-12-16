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

use super::{file, ProfileError, ProfileFiles, ProviderProfile};
use serde_json::{Map, Value};

pub(super) const CONFIG: &str = "config.json";

type Object = Map<String, Value>;

fn object(bytes: Option<&[u8]>, path: &'static str) -> Result<Object, ProfileError> {
    bytes
        .map(|v| serde_json::from_slice(v).map_err(|_| ProfileError::Invalid(path)))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn encode(obj: &Object) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(obj).expect("serializing a JSON object into memory");
    bytes.push(b'\n');
    bytes
}

fn set(files: &mut ProfileFiles, name: &str, obj: &Object) {
    files.insert(name.into(), Some(encode(obj)));
}

fn merge_field(
    current: &mut Object,
    name: &str,
    old: &Object,
    applied: &Object,
    path: &'static str,
) -> Result<(), ProfileError> {
    if current.get(name) == old.get(name) {
        return Ok(());
    }
    if current.get(name) != applied.get(name) {
        return Err(ProfileError::Conflict(path));
    }
    match old.get(name) {
        Some(v) => {
            current.insert(name.into(), v.clone());
        }
        None => {
            current.remove(name);
        }
    }
    Ok(())
}

pub(super) fn normalize_wire_protocol(raw: Option<&str>) -> Result<&'static str, ProfileError> {
    match raw.map(str::trim) {
        None | Some("") | Some("openai") => Ok("openai"),
        Some("genai") => Ok("genai"),
        _ => Err(ProfileError::Invalid("wire_protocol")),
    }
}

pub(super) fn normalize_gateway_url(raw: &str, wire_protocol: &str) -> String {
    let clean = raw.trim_end_matches('/');
    if wire_protocol == "genai" {
        if let Some(stripped) = clean.strip_suffix("/v1beta") {
            return stripped.trim_end_matches('/').to_owned();
        }
        return clean.to_owned();
    }
    let after_scheme = clean.split_once("://").map(|(_, r)| r).unwrap_or_default();
    if after_scheme.contains('/') {
        clean.to_owned()
    } else {
        format!("{clean}/v1")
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
    Ok(Some(super::ProbeRoute::new(url, token)))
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

    merge_field(&mut config, "gateway", original, &after, CONFIG)?;
    merge_field(&mut config, "models", original, &after, CONFIG)?;

    let mut out = current.clone();
    if config == object(prior, CONFIG)? {
        out.insert(CONFIG.into(), prior.map(<[u8]>::to_vec));
    } else {
        set(&mut out, CONFIG, &config);
    }
    validate_official(&out)?;
    Ok(out)
}
