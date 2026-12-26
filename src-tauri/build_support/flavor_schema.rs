use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Validated public settings embedded in the desktop binary and returned by get_build_flavor.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BuildFlavor {
    pub schema_version: u32,
    pub flavor_id: String,
    pub allow_custom_endpoints: bool,
    pub always_allow_official_subscription: bool,
    #[serde(default)]
    pub allowed_endpoint_hosts: Vec<String>,
    pub default_preset_id: Option<String>,
    #[serde(default)]
    pub presets: Vec<ConnectionPreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub catalog_manifest_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub catalog_verify_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirror_base_urls: Vec<String>,
    pub branding: Branding,
    pub client_portal: Option<ClientPortal>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionPreset {
    pub id: String,
    pub name: String,
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<String>,
    pub base_url: String,
    pub model: String,
    pub sonnet_model: Option<String>,
    pub opus_model: Option<String>,
    pub haiku_model: Option<String>,
    pub subagent_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wire_protocol: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Branding {
    pub app_name: String,
    pub subtitle: String,
    pub badge_text: String,
    pub footer_text: String,
    pub theme_accent: Option<String>,
    pub logo_data_url: Option<String>,
    pub support_links: Vec<SupportLink>,
}

impl Default for Branding {
    fn default() -> Self {
        Self {
            app_name: "CCA-App-Manager".into(),
            subtitle: "Codex、Claude 与 Antigravity 桌面端统一管理工具：支持安装、汉化、接口配置与模型核验（无遥测上报，所有文件改动均留存 SHA-256 记录）".into(),
            badge_text: "AGPL-3.0-only · 开源可审计".into(),
            footer_text: String::new(),
            theme_accent: None,
            logo_data_url: None,
            support_links: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
pub struct SupportLink {
    pub id: String,
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClientPortal {
    pub portal_id: String,
    pub display_name: String,
    pub badge_icon_data_url: Option<String>,
    pub allowed_portal_hosts: Vec<String>,
    pub default_opt_in: bool,
    pub clients: PortalClients,
    #[serde(default)]
    pub presentations: PortalPresentations,
    #[serde(default)]
    pub requested_host_placements: Vec<PortalHostPlacement>,
    #[serde(default)]
    pub status_enabled: bool,
    #[serde(default)]
    pub balance_enabled: bool,
    #[serde(default)]
    pub codex_in_process_sidebar: bool,
    #[serde(default)]
    pub claude_app_mcp_url: Option<String>,
    #[serde(
        default,
        rename = "claudeAppOAuth",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub claude_app_oauth: Option<ClaudeAppOAuth>,
    #[serde(default)]
    pub antigravity_app_mcp_url: Option<String>,
    #[serde(
        default,
        rename = "antigravityAppOAuth",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub antigravity_app_oauth: Option<AntigravityAppOAuth>,
    pub actions: Vec<PortalAction>,
}

/// Public registration settings for a managed Claude 3P connector.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaudeAppOAuth {
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub authorization_server: Option<Vec<String>>,
}

/// Public PKCE registration for an Antigravity App account connector.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AntigravityAppOAuth {
    pub client_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
pub struct PortalClients {
    pub codex: bool,
    pub claude: bool,
    pub antigravity: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS, Default)]
#[serde(default)]
pub struct PortalPresentations {
    pub codex: Option<PortalPresentation>,
    pub claude: Option<PortalPresentation>,
    pub antigravity: Option<PortalPresentation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PortalPresentation {
    Sidebar,
    IdeStatusBar,
    MacServicesMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PortalHostPlacement {
    CodexNativeMenu,
    ClaudeNativeMenu,
    ClaudeTray,
    AntigravityDesktopStatusBar,
}

impl std::fmt::Display for PortalHostPlacement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::CodexNativeMenu => "Codex native menu: pinned Windows portable build with in-process sidebar opt-in; macOS Services package available",
            Self::ClaudeNativeMenu => "Claude native menu: macOS Services package available; direct application menu pending",
            Self::ClaudeTray => "Claude Desktop tray menu: no supported registration found",
            Self::AntigravityDesktopStatusBar => "Antigravity Desktop status bar: no supported registration found; IDE VSIX is separate",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PortalAction {
    OpenUrl {
        id: String,
        label: String,
        url: String,
    },
    ManagerDeepLink {
        id: String,
        label: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct PortalAccountPolicy {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed_model_discovery: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub available_models: bool,
    pub balance: Option<BalanceEndpoint>,
    pub validation: Option<ProbeEndpoint>,
    /// Native-only validation policy. Absence preserves legacy Bearer gateways.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_protocol: Option<String>,
    pub homepage: Option<SupportLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_in_process_balance: Option<CodexBalanceEndpoint>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct CodexBalanceEndpoint {
    pub endpoint: ProbeEndpoint,
    pub format: CodexBalanceResponseFormat,
    pub allow_model_key_on_balance_origin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CodexBalanceResponseFormat {
    ReportedBalance,
    CnyUsage,
    UsdKeyBudget,
    UsdKeyLimit,
    Sub2ApiUsage,
    NewApiTokenUsage {
        scope: CodexNewApiBalanceScope,
        currency: CodexBalanceCurrency,
        quota_units_per_currency_unit: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CodexNewApiBalanceScope {
    KeyBudget,
    Wallet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum CodexBalanceCurrency {
    Cny,
    Usd,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct BalanceEndpoint {
    pub endpoint: ProbeEndpoint,
    pub low_cny: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ProbeEndpoint {
    pub url: String,
    pub cooldown_secs: u32,
}
