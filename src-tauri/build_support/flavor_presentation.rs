use super::super::flavor_schema::{
    AntigravityAppOAuth, BalanceEndpoint, Branding, ClaudeAppOAuth, ClientPortal,
    CodexBalanceEndpoint, CodexBalanceResponseFormat, PortalAccountPolicy, PortalAction,
    PortalClients, PortalHostPlacement, PortalPresentation, PortalPresentations, ProbeEndpoint,
    SupportLink,
};
use super::{canonical_host, images, preset_host, valid_id};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BrandingSource {
    app_name: Option<String>,
    subtitle: Option<String>,
    badge_text: Option<String>,
    footer_text: Option<String>,
    theme_accent: Option<String>,
    support_links: Vec<LinkSource>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkSource {
    id: Option<String>,
    label: String,
    url: String,
}

fn text(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.trim() == value
        && !value.chars().any(|c| {
            c.is_control()
                || matches!(c, '<' | '>' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn public_url(raw: &str) -> Result<(String, String), &'static str> {
    let (_, rest) = raw.split_once("://").ok_or("invalid public HTTPS URL")?;
    if raw.len() > 2048
        || rest
            .split('/')
            .next()
            .is_none_or(|authority| authority.contains('%'))
    {
        return Err("invalid public HTTPS URL");
    }
    let host = preset_host(raw).map_err(|_| "invalid public HTTPS URL")?;
    let url = url::Url::parse(raw).map_err(|_| "invalid public HTTPS URL")?;
    Ok((url.to_string(), host))
}

fn public_dns_host(url: &url::Url) -> bool {
    matches!(url.host(), Some(url::Host::Domain(host))
        if host.contains('.') && !host.ends_with(".localhost") && !host.ends_with(".local"))
}

pub(super) fn branding(
    source: BrandingSource,
    logo: Option<&Path>,
    asset: &mut impl FnMut(&Path) -> Result<Vec<u8>, &'static str>,
) -> Result<Branding, &'static str> {
    let default = Branding::default();
    let mut output = Branding {
        app_name: source.app_name.unwrap_or(default.app_name),
        badge_text: source.badge_text.unwrap_or(default.badge_text),
        subtitle: source.subtitle.unwrap_or(default.subtitle),
        footer_text: source.footer_text.unwrap_or_default(),
        theme_accent: source.theme_accent,
        logo_data_url: None,
        support_links: Vec::new(),
    };
    if !text(&output.app_name, 192)
        || !(output.subtitle.is_empty() || text(&output.subtitle, 1024))
        || !(output.badge_text.is_empty() || text(&output.badge_text, 192))
        || !(output.footer_text.is_empty() || text(&output.footer_text, 1024))
        || output.theme_accent.as_ref().is_some_and(|v| {
            v.len() != 7 || !v.starts_with('#') || !v[1..].bytes().all(|b| b.is_ascii_hexdigit())
        })
        || source.support_links.len() > 6
    {
        return Err("invalid public branding");
    }
    let mut ids = BTreeSet::new();
    for (i, link) in source.support_links.into_iter().enumerate() {
        let id = link.id.unwrap_or_else(|| format!("support-{}", i + 1));
        if !valid_id(&id) || id.len() > 64 || !ids.insert(id.clone()) || !text(&link.label, 128) {
            return Err("invalid or duplicate support link");
        }
        output.support_links.push(SupportLink {
            id,
            label: link.label,
            url: public_url(&link.url)?.0,
        });
    }
    output.logo_data_url = logo
        .map(|path| images::data_url(&asset(path)?))
        .transpose()?;
    Ok(output)
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PortalSource {
    enabled: bool,
    portal_id: Option<String>,
    display_name: Option<String>,
    badge_icon_svg_path: Option<PathBuf>,
    #[serde(default)]
    allowed_portal_hosts: Vec<String>,
    #[serde(default = "yes")]
    default_opt_in: bool,
    #[serde(default = "yes")]
    allow_user_toggle: bool,
    #[serde(default = "yes")]
    show_official_switch_action: bool,
    #[serde(default)]
    clients: ClientsSource,
    #[serde(default)]
    actions: Vec<ActionSource>,
    #[serde(default)]
    codex_in_process_sidebar: bool,
    codex_in_process_balance: Option<CodexBalanceSource>,
    claude_app_mcp_url: Option<String>,
    #[serde(rename = "claudeAppOAuth")]
    claude_app_oauth: Option<ClaudeAppOAuth>,
    antigravity_app_mcp_url: Option<String>,
    #[serde(rename = "antigravityAppOAuth")]
    antigravity_app_oauth: Option<AntigravityAppOAuth>,
    live_balance: Option<BalanceSource>,
    key_validation: Option<KeySource>,
    #[serde(default)]
    model_picker: bool,
    #[serde(default)]
    managed_model_discovery: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ClientsSource {
    codex: Option<Placement>,
    claude: Option<Placement>,
    antigravity: Option<Placement>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Placement {
    enabled: bool,
    presentation: Option<PortalPresentation>,
    primary_placement: Option<String>,
    collapsed_placement: Option<String>,
    #[serde(rename = "fallbackFloating")]
    _fallback_floating: Option<bool>,
    inject_native_menu: Option<bool>,
    inject_tray_menu: Option<bool>,
}

impl ClientsSource {
    fn requested_host_placements(&self) -> Vec<PortalHostPlacement> {
        let codex = self.codex.as_ref().filter(|p| p.enabled);
        let claude = self.claude.as_ref().filter(|p| p.enabled);
        let antigravity = self.antigravity.as_ref().filter(|p| p.enabled);
        [
            (
                codex.and_then(|p| p.inject_native_menu) == Some(true),
                PortalHostPlacement::CodexNativeMenu,
            ),
            (
                claude.and_then(|p| p.inject_native_menu) == Some(true),
                PortalHostPlacement::ClaudeNativeMenu,
            ),
            (
                claude.and_then(|p| p.inject_tray_menu) == Some(true),
                PortalHostPlacement::ClaudeTray,
            ),
            (
                antigravity.and_then(|p| p.primary_placement.as_deref())
                    == Some("status_bar_right"),
                PortalHostPlacement::AntigravityDesktopStatusBar,
            ),
        ]
        .into_iter()
        .filter_map(|(requested, placement)| requested.then_some(placement))
        .collect()
    }
}

fn enabled(
    placement: Option<&Placement>,
    primary: &str,
    collapsed: &str,
) -> Result<bool, &'static str> {
    let Some(p) = placement else {
        return Ok(false);
    };
    if p.primary_placement.as_deref().is_some_and(|v| v != primary)
        || p.collapsed_placement
            .as_deref()
            .is_some_and(|v| v != collapsed)
    {
        return Err("unsupported client placement");
    }
    Ok(p.enabled)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeySource {
    enabled: bool,
    endpoint_url: Option<String>,
    protocol: Option<String>,
    auth_header: Option<String>,
    cooldown_sec: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BalanceSource {
    enabled: bool,
    endpoint_url: Option<String>,
    mode: Option<String>,
    refresh_cooldown_sec: Option<u32>,
    low_balance_warn_cny: Option<f64>,
    fallback_to_direct_portal: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CodexBalanceSource {
    endpoint_url: String,
    format: CodexBalanceResponseFormat,
    refresh_cooldown_sec: Option<u32>,
    #[serde(default)]
    allow_model_key_on_balance_origin: bool,
}

#[derive(Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Visibility {
    #[default]
    Always,
    KeyInvalid,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ActionSource {
    OpenUrl {
        id: String,
        label: String,
        url: String,
        #[serde(default, rename = "visibleWhen")]
        visibility: Visibility,
    },
    ManagerDeepLink {
        id: String,
        label: String,
        route: String,
        #[serde(default, rename = "visibleWhen")]
        visibility: Visibility,
    },
}

pub(super) fn portal(
    source: Option<PortalSource>,
    flavor_id: &str,
    asset: &mut impl FnMut(&Path) -> Result<Vec<u8>, &'static str>,
) -> Result<(Option<ClientPortal>, PortalAccountPolicy), &'static str> {
    let mut account = PortalAccountPolicy::default();
    let Some(p) = source.filter(|p| p.enabled) else {
        return Ok((None, account));
    };
    if flavor_id.eq_ignore_ascii_case(super::identity::default_flavor_id()) {
        return Err("clientPortal requires an explicit distributor ID");
    }
    let id = p
        .portal_id
        .filter(|id| valid_id(id) && id.len() <= 64)
        .ok_or("invalid portal ID")?;
    let display_name = p
        .display_name
        .filter(|v| text(v, 192))
        .ok_or("invalid portal display name")?;
    if !p.allow_user_toggle || p.actions.len() > 6 || p.allowed_portal_hosts.len() > 32 {
        return Err("invalid portal controls or limits");
    }
    let hosts: BTreeSet<_> = p
        .allowed_portal_hosts
        .iter()
        .map(|host| canonical_host(host))
        .collect::<Result<_, _>>()?;
    let approved = |raw: &str| {
        let (url, host) = public_url(raw)?;
        hosts
            .contains(&host)
            .then_some(url)
            .ok_or("unlisted portal host")
    };
    account.available_models = p.model_picker;
    if account.available_models && !p.key_validation.as_ref().is_some_and(|key| key.enabled) {
        return Err("modelPicker requires keyValidation");
    }
    if let Some(key) = p.key_validation {
        if (key.enabled && key.endpoint_url.is_none()) || key.cooldown_sec == Some(0) {
            return Err("invalid keyValidation configuration");
        }
        // The gateway endpoint declares its own protocol independently of
        // the desktop client. Never infer credentials from a host or model ID.
        let protocol = match (key.protocol.as_deref(), key.auth_header.as_deref()) {
            (None, None | Some("bearer")) => None,
            (Some("openai"), None | Some("bearer")) => Some("openai"),
            (Some("anthropic"), Some("bearer")) => Some("anthropic-bearer"),
            (Some("anthropic"), None | Some("x-api-key")) => Some("anthropic"),
            (Some("gemini" | "genai"), None | Some("x-goog-api-key")) => Some("gemini"),
            _ => return Err("invalid keyValidation protocol or authHeader"),
        };
        let url = key.endpoint_url.as_deref().map(approved).transpose()?;
        if key.enabled {
            account.validation_protocol = protocol.map(str::to_owned);
            account.validation = Some(ProbeEndpoint {
                url: url.ok_or("missing keyValidation endpoint")?,
                cooldown_secs: key.cooldown_sec.unwrap_or(60),
            });
        }
    }
    if p.managed_model_discovery {
        let endpoint = account
            .validation
            .as_ref()
            .ok_or("managedModelDiscovery requires keyValidation")?;
        let url = url::Url::parse(&endpoint.url).map_err(|_| "invalid model endpoint")?;
        if !matches!(url.path(), "/v1/models" | "/v1/models/")
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("managedModelDiscovery requires a /v1/models endpoint");
        }
        account.managed_model_discovery = true;
    }
    if let Some(probe) = p.live_balance {
        if (probe.enabled && probe.endpoint_url.is_none())
            || probe.mode.as_deref().is_some_and(|v| v != "adaptive")
            || probe.refresh_cooldown_sec == Some(0)
            || probe.low_balance_warn_cny.is_some_and(|n| n < 0.0)
            || probe.fallback_to_direct_portal == Some(false)
        {
            return Err("invalid liveBalance configuration");
        }
        let url = probe.endpoint_url.as_deref().map(approved).transpose()?;
        if probe.enabled {
            account.balance = Some(BalanceEndpoint {
                endpoint: ProbeEndpoint {
                    url: url.ok_or("missing liveBalance endpoint")?,
                    cooldown_secs: probe.refresh_cooldown_sec.unwrap_or(60),
                },
                low_cny: probe.low_balance_warn_cny.unwrap_or(0.0),
            });
        }
    }
    if let Some(balance) = p.codex_in_process_balance {
        if !p.codex_in_process_sidebar
            || balance.refresh_cooldown_sec == Some(0)
            || matches!(
                balance.format,
                CodexBalanceResponseFormat::NewApiTokenUsage {
                    quota_units_per_currency_unit, ..
                } if !quota_units_per_currency_unit.is_finite() || quota_units_per_currency_unit <= 0.0
            )
        {
            return Err("invalid codexInProcessBalance configuration");
        }
        account.codex_in_process_balance = Some(CodexBalanceEndpoint {
            endpoint: ProbeEndpoint {
                url: approved(&balance.endpoint_url)?,
                cooldown_secs: balance.refresh_cooldown_sec.unwrap_or(60),
            },
            format: balance.format,
            allow_model_key_on_balance_origin: balance.allow_model_key_on_balance_origin,
        });
    }
    let presentation =
        |entry: Option<&Placement>, supported| match entry.and_then(|p| p.presentation) {
            Some(value) if value != supported => Err("unsupported client presentation"),
            value => Ok(value.filter(|_| entry.is_some_and(|p| p.enabled))),
        };
    let mut presentations = PortalPresentations {
        codex: presentation(p.clients.codex.as_ref(), PortalPresentation::Sidebar)?,
        claude: presentation(p.clients.claude.as_ref(), PortalPresentation::Sidebar)?,
        antigravity: presentation(
            p.clients.antigravity.as_ref(),
            PortalPresentation::IdeStatusBar,
        )?,
    };
    let clients = PortalClients {
        codex: enabled(
            p.clients.codex.as_ref(),
            "sidebar_bottom",
            "title_bar_right",
        )?,
        claude: enabled(
            p.clients.claude.as_ref(),
            "sidebar_bottom",
            "sidebar_collapsed_bottom",
        )?,
        antigravity: enabled(
            p.clients.antigravity.as_ref(),
            "status_bar_right",
            "title_bar_right",
        )?,
    };
    if !(clients.codex || clients.claude || clients.antigravity) {
        return Err("portal requires an enabled client");
    }
    let has_switch_client = clients.codex || clients.claude;
    let claude_app_mcp_url = p
        .claude_app_mcp_url
        .as_deref()
        .map(|raw| {
            let url = approved(raw)?;
            let endpoint = url::Url::parse(&url).map_err(|_| "invalid Claude MCP URL")?;
            if !clients.claude || endpoint.port().is_some() || !public_dns_host(&endpoint) {
                return Err(
                    "Claude MCP requires an enabled Claude client and public HTTPS on port 443",
                );
            }
            Ok(url)
        })
        .transpose()?;
    if claude_app_mcp_url.is_some() {
        presentations.claude = Some(PortalPresentation::Sidebar);
    }
    if let Some(oauth) = &p.claude_app_oauth {
        if claude_app_mcp_url.is_none() {
            return Err("claudeAppOAuth requires claudeAppMcpUrl");
        }
        if !text(&oauth.client_id, 2048) || !oauth.client_id.is_ascii() {
            return Err("invalid Claude OAuth client ID");
        }
        // OAuth scope tokens allow visible ASCII except double quote and backslash.
        if oauth.scope.as_deref().is_some_and(|scope| {
            scope.split(' ').any(|token| {
                token.is_empty()
                    || !token
                        .bytes()
                        .all(|b| matches!(b, b'!' | b'#'..=b'[' | b']'..=b'~'))
            })
        }) {
            return Err("invalid Claude OAuth scope");
        }
        if let Some(issuers) = &oauth.authorization_server {
            if issuers.is_empty() {
                return Err("Claude OAuth requires at least one issuer when configured");
            }
            for issuer in issuers {
                // Validate the origin but keep the issuer string exactly as advertised by discovery.
                let validated = approved(issuer)?;
                let endpoint =
                    url::Url::parse(&validated).map_err(|_| "invalid Claude OAuth issuer")?;
                if endpoint.port().is_some() || !public_dns_host(&endpoint) {
                    return Err("Claude OAuth issuers require public HTTPS on port 443");
                }
            }
        }
    }
    let antigravity_app_mcp_url = p
        .antigravity_app_mcp_url
        .as_deref()
        .map(|raw| {
            let url = approved(raw)?;
            let endpoint = url::Url::parse(&url).map_err(|_| "invalid Antigravity App MCP URL")?;
            if !clients.antigravity || endpoint.query().is_some() || endpoint.fragment().is_some() {
                return Err("invalid Antigravity App MCP configuration");
            }
            Ok(url)
        })
        .transpose()?;
    if let Some(oauth) = &p.antigravity_app_oauth {
        if antigravity_app_mcp_url.is_none() {
            return Err("antigravityAppOAuth requires antigravityAppMcpUrl");
        }
        if !text(&oauth.client_id, 2048) || !oauth.client_id.is_ascii() {
            return Err("invalid Antigravity OAuth client ID");
        }
    }
    if p.codex_in_process_sidebar {
        if presentations.codex != Some(PortalPresentation::Sidebar) {
            return Err("codexInProcessSidebar requires an enabled Codex sidebar");
        }
        let validation = account
            .validation
            .as_ref()
            .ok_or("codexInProcessSidebar requires keyValidation")?;
        let probe_url = |url: &str| {
            let url = url::Url::parse(url).map_err(|_| "invalid Codex sidebar endpoint")?;
            if !public_dns_host(&url) || url.port() == Some(0) {
                return Err("Codex sidebar requires a public DNS hostname");
            }
            Ok(url)
        };
        let validation = probe_url(&validation.url)?;
        let balance = account
            .codex_in_process_balance
            .as_ref()
            .map(|balance| &balance.endpoint)
            .or_else(|| account.balance.as_ref().map(|balance| &balance.endpoint))
            .map(|balance| probe_url(&balance.url))
            .transpose()?;
        if balance.is_some_and(|balance| balance.origin() != validation.origin())
            && !account
                .codex_in_process_balance
                .as_ref()
                .is_some_and(|balance| balance.allow_model_key_on_balance_origin)
        {
            return Err("Codex sidebar balance origin requires explicit model key authorization");
        }
    }
    let mut actions = Vec::new();
    let mut ids = BTreeSet::new();
    for action in p.actions {
        let (id, label) = match &action {
            ActionSource::OpenUrl { id, label, .. }
            | ActionSource::ManagerDeepLink { id, label, .. } => (id, label),
        };
        if !text(label, 128) || !ids.insert(id.clone()) {
            return Err("invalid or duplicate portal action");
        }
        match action {
            ActionSource::OpenUrl {
                id,
                label,
                url,
                visibility,
            } => {
                if !matches!(
                    id.as_str(),
                    "homepage" | "balance" | "recharge" | "usage" | "keys"
                ) {
                    return Err("invalid portal URL action");
                }
                let url = approved(&url)?;
                if id == "homepage" {
                    // The native status machine alone may authorize this action.
                    account.homepage = Some(SupportLink { id, label, url });
                } else if visibility == Visibility::Always {
                    actions.push(PortalAction::OpenUrl { id, label, url });
                }
            }
            ActionSource::ManagerDeepLink {
                id,
                label,
                route,
                visibility,
            } => {
                if !matches!(id.as_str(), "switch_official" | "switch_saved_provider")
                    || route != "switch-mode"
                    || visibility != Visibility::Always
                {
                    return Err("invalid portal switch action");
                }
                if has_switch_client {
                    actions.push(PortalAction::ManagerDeepLink { id, label });
                }
            }
        }
    }
    if has_switch_client && (!p.show_official_switch_action || !ids.contains("switch_official")) {
        return Err("portal requires an unconditional official switch");
    }
    let has_public_link = actions
        .iter()
        .any(|action| matches!(action, PortalAction::OpenUrl { .. }));
    if !has_switch_client && !has_public_link && antigravity_app_mcp_url.is_none() {
        return Err("no usable portal entry for the enabled clients");
    }
    // The optional IDE extension displays public links. The App account panel is a separate entry.
    if !has_public_link {
        presentations.antigravity = None;
    }
    let badge_icon_data_url = p
        .badge_icon_svg_path
        .as_deref()
        .map(|path| images::data_url(&asset(path)?))
        .transpose()?;
    Ok((
        Some(ClientPortal {
            portal_id: id,
            display_name,
            badge_icon_data_url,
            allowed_portal_hosts: hosts.into_iter().collect(),
            default_opt_in: p.default_opt_in,
            clients,
            presentations,
            requested_host_placements: p.clients.requested_host_placements(),
            status_enabled: account.balance.is_some() || account.validation.is_some(),
            balance_enabled: account.balance.is_some(),
            codex_in_process_sidebar: p.codex_in_process_sidebar,
            claude_app_mcp_url,
            claude_app_oauth: p.claude_app_oauth,
            antigravity_app_mcp_url,
            antigravity_app_oauth: p.antigravity_app_oauth,
            actions,
        }),
        account,
    ))
}
