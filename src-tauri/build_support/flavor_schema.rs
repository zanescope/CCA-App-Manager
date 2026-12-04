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
    pub branding: Branding,
    pub client_portal: Option<ClientPortal>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionPreset {
    pub id: String,
    pub name: String,
    pub group: Option<String>,
    pub base_url: String,
    pub model: String,
    pub sonnet_model: Option<String>,
    pub opus_model: Option<String>,
    pub haiku_model: Option<String>,
    pub subagent_model: Option<String>,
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
    pub codex_in_process_sidebar: bool,
    #[serde(default)]
    pub antigravity_app_mcp_url: Option<String>,
    pub actions: Vec<PortalAction>,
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
            Self::CodexNativeMenu => "Codex native menu: macOS Services package available; direct application menu pending",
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
    pub balance: Option<BalanceEndpoint>,
    pub validation: Option<ProbeEndpoint>,
    pub homepage: Option<SupportLink>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct BalanceEndpoint {
    pub endpoint: ProbeEndpoint,
    pub low_cny: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct ProbeEndpoint {
    pub url: String,
    pub cooldown_secs: u32,
}
