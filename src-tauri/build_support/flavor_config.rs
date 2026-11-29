use super::flavor_schema::BuildFlavor;
use serde::{de::IgnoredAny, Deserialize};
use std::collections::{BTreeMap, BTreeSet};
use url::{Host, Url};

// Other M3A/M3B sections are owned by their respective features. Keep only their
// top-level names during deserialization, so their contents cannot reach the binary.
#[derive(Deserialize)]
struct Source {
    #[serde(flatten)]
    connections: BuildFlavor,
    #[serde(flatten)]
    other: BTreeMap<String, IgnoredAny>,
}

pub fn compile(input: Option<&[u8]>) -> Result<BuildFlavor, &'static str> {
    let Some(bytes) = input else {
        return Ok(BuildFlavor {
            schema_version: 2,
            flavor_id: "community".into(),
            allow_custom_endpoints: true,
            always_allow_official_subscription: true,
            allowed_endpoint_hosts: Vec::new(),
            default_preset_id: None,
            presets: Vec::new(),
        });
    };
    let source: Source = serde_json::from_slice(bytes).map_err(|_| "invalid flavor fields")?;
    if source.other.keys().any(|field| {
        !matches!(
            field.as_str(),
            "branding"
                | "clientPortal"
                | "mirrorBaseUrls"
                | "catalogManifestUrl"
                | "catalogVerifySha256"
                | "remotePresetManifestUrl"
                | "remotePresetVerifySha256"
        )
    }) {
        return Err("unexpected flavor field");
    }
    let mut flavor = source.connections;
    if flavor.schema_version != 2 || !valid_id(&flavor.flavor_id) {
        return Err("invalid flavor identity or schemaVersion");
    }
    if !flavor.always_allow_official_subscription {
        return Err("alwaysAllowOfficialSubscription must be true");
    }
    let mut hosts: BTreeSet<String> = flavor
        .allowed_endpoint_hosts
        .iter()
        .map(|host| canonical_host(host))
        .collect::<Result<_, _>>()?;
    let mut ids = BTreeSet::new();
    for preset in &flavor.presets {
        if !valid_id(&preset.id) || !ids.insert(preset.id.as_str()) {
            return Err("invalid or duplicate preset ID");
        }
        for value in [
            Some(&preset.name),
            preset.group.as_ref(),
            Some(&preset.model),
            preset.sonnet_model.as_ref(),
            preset.opus_model.as_ref(),
            preset.haiku_model.as_ref(),
            preset.subagent_model.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if value.trim().is_empty()
                || value.trim() != value
                || value.chars().any(char::is_control)
            {
                return Err("invalid preset label or model");
            }
        }
        hosts.insert(preset_host(&preset.base_url)?);
    }
    if flavor
        .default_preset_id
        .as_ref()
        .is_some_and(|id| !ids.contains(id.as_str()))
    {
        return Err("defaultPresetId does not identify a preset");
    }
    flavor.allowed_endpoint_hosts = hosts.into_iter().collect();
    Ok(flavor)
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn canonical_host(raw: &str) -> Result<String, &'static str> {
    const ERROR: &str = "expected an exact host in the endpoint policy";
    if raw.is_empty()
        || raw.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '%' | '/' | '\\' | '@' | '?' | '#' | '*')
        })
    {
        return Err(ERROR);
    }
    let host = Host::parse(raw).map_err(|_| ERROR)?;
    if let Host::Domain(domain) = &host {
        if !domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }) {
            return Err(ERROR);
        }
    }
    Ok(host.to_string())
}

fn preset_host(raw: &str) -> Result<String, &'static str> {
    const ERROR: &str = "presets require an HTTPS base URL without credentials, query or fragment";
    let (scheme, remainder) = raw.split_once("://").ok_or(ERROR)?;
    let authority = remainder.split('/').next().ok_or(ERROR)?;
    if !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || authority.contains('@')
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(ERROR);
    }
    let url = Url::parse(raw).map_err(|_| ERROR)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ERROR);
    }
    canonical_host(url.host_str().ok_or(ERROR)?)
}
