use super::flavor_schema::{BuildFlavor, ConnectionPreset, PortalAccountPolicy};

#[derive(Debug)]
pub struct CompiledFlavor {
    pub public: BuildFlavor,
    pub account: PortalAccountPolicy,
}
use serde::{de::IgnoredAny, Deserialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
};
use url::{Host, Url};

#[path = "../../compatibility/identity.rs"]
mod identity;
#[path = "flavor_images.rs"]
mod images;
#[path = "flavor_presentation.rs"]
mod presentation;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    schema_version: u32,
    flavor_id: String,
    allow_custom_endpoints: bool,
    always_allow_official_subscription: bool,
    #[serde(default)]
    allowed_endpoint_hosts: Vec<String>,
    default_preset_id: Option<String>,
    #[serde(default)]
    presets: Vec<ConnectionPreset>,
    #[serde(default)]
    catalog_manifest_url: Option<String>,
    #[serde(default)]
    catalog_verify_sha256: Option<String>,
    #[serde(default)]
    mirror_base_urls: Vec<String>,
    branding: Option<presentation::BrandingSource>,
    client_portal: Option<presentation::PortalSource>,
    #[serde(flatten)]
    other: BTreeMap<String, IgnoredAny>,
}

/// The shell, window icon and native portal must resolve the same asset.
pub fn resolve_asset_path(config: Option<&Path>, asset: &Path) -> std::path::PathBuf {
    config
        .and_then(Path::parent)
        .unwrap_or(Path::new("."))
        .join(asset)
}

/// Paths in a flavor file are relative to that file. The watcher receives the files
/// actually used by this compilation, including its logo and optional portal badge.
pub fn compile_from_paths(
    config: Option<&Path>,
    logo: Option<&Path>,
    mut watch: impl FnMut(&Path),
) -> Result<CompiledFlavor, &'static str> {
    let mut read = |path: &Path, max: u64| {
        if path
            .to_str()
            .is_none_or(|s| s.is_empty() || s.chars().any(char::is_control))
        {
            return Err("invalid build input path");
        }
        watch(path);
        if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= max) {
            return Err("invalid build input file or size");
        }
        let mut data = Vec::new();
        fs::File::open(path)
            .and_then(|f| f.take(max + 1).read_to_end(&mut data))
            .map_err(|_| "unreadable build input")?;
        if data.len() as u64 > max {
            return Err("oversized build input");
        }
        Ok(data)
    };
    let bytes = config.map(|path| read(path, 1024 * 1024)).transpose()?;
    compile(bytes.as_deref(), logo, |path| {
        read(&resolve_asset_path(config, path), 512 * 1024)
    })
}

pub fn compile(
    input: Option<&[u8]>,
    logo: Option<&Path>,
    mut asset: impl FnMut(&Path) -> Result<Vec<u8>, &'static str>,
) -> Result<CompiledFlavor, &'static str> {
    let source = match input {
        Some(bytes) => serde_json::from_slice(bytes).map_err(|_| "invalid flavor fields")?,
        None => Source {
            schema_version: 1,
            flavor_id: identity::default_flavor_id().into(),
            allow_custom_endpoints: true,
            always_allow_official_subscription: true,
            allowed_endpoint_hosts: Vec::new(),
            default_preset_id: None,
            presets: Vec::new(),
            catalog_manifest_url: None,
            catalog_verify_sha256: None,
            mirror_base_urls: Vec::new(),
            branding: None,
            client_portal: None,
            other: BTreeMap::new(),
        },
    };
    if source.other.keys().any(|field| {
        !matches!(
            field.as_str(),
            "remotePresetManifestUrl" | "remotePresetVerifySha256"
        )
    }) {
        return Err("unexpected flavor field");
    }
    let catalog_manifest_url = match source.catalog_manifest_url {
        Some(raw) => {
            preset_host(&raw)?;
            Some(raw)
        }
        None => None,
    };
    let catalog_verify_sha256 = match source.catalog_verify_sha256 {
        Some(raw) => {
            if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("catalogVerifySha256 must be a 64-character hex SHA-256 digest");
            }
            Some(raw.to_ascii_lowercase())
        }
        None => None,
    };
    let mut mirror_base_urls = Vec::with_capacity(source.mirror_base_urls.len());
    for raw in source.mirror_base_urls {
        preset_host(&raw)?;
        mirror_base_urls.push(raw);
    }
    // Configurations from the previous release remain valid inputs.
    // Both producers serialize the same current wire format after validation.
    if !matches!(source.schema_version, 1 | 2) || !valid_id(&source.flavor_id) {
        return Err("invalid flavor identity or schemaVersion");
    }
    let mut flavor = BuildFlavor {
        schema_version: 1,
        flavor_id: source.flavor_id,
        allow_custom_endpoints: source.allow_custom_endpoints,
        always_allow_official_subscription: source.always_allow_official_subscription,
        allowed_endpoint_hosts: source.allowed_endpoint_hosts,
        default_preset_id: source.default_preset_id,
        presets: source.presets,
        catalog_manifest_url,
        catalog_verify_sha256,
        mirror_base_urls,
        branding: Default::default(),
        client_portal: None,
    };
    // A retired built-in ID must never become a custom build with access to
    // the default user's preferences or permission to enable a portal.
    let id = flavor.flavor_id.to_ascii_lowercase();
    if hex::encode(ring::digest::digest(&ring::digest::SHA256, id.as_bytes()))
        == identity::default_channel().state_id
        || id == identity::default_flavor_id()
    {
        flavor.flavor_id = identity::default_flavor_id().into();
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
        let mut preset_clients = BTreeSet::new();
        for client in &preset.clients {
            if !matches!(
                client.as_str(),
                "codex" | "claude-desktop" | "claude-code" | "antigravity"
            ) || !preset_clients.insert(client.as_str())
            {
                return Err("invalid or duplicate preset client");
            }
        }
        if let Some(protocol) = preset.wire_protocol.as_deref() {
            if !matches!(protocol, "openai" | "genai") {
                return Err("invalid preset wireProtocol");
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
    flavor.branding =
        presentation::branding(source.branding.unwrap_or_default(), logo, &mut asset)?;
    let (portal, account) =
        presentation::portal(source.client_portal, &flavor.flavor_id, &mut asset)?;
    if (portal.as_ref().is_some_and(|p| p.codex_in_process_sidebar)
        || account.managed_model_discovery)
        && !flavor.allow_custom_endpoints
    {
        let endpoint = account
            .validation
            .as_ref()
            .expect("sidebar validation validated");
        let host = preset_host(&endpoint.url)?;
        if !flavor.allowed_endpoint_hosts.contains(&host) {
            return Err("Codex sidebar origin is not allowed by the locked endpoint policy");
        }
    }
    flavor.client_portal = portal;
    Ok(CompiledFlavor {
        public: flavor,
        account,
    })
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
