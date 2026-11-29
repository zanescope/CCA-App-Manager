use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Public Tab 3 connection settings. Only these fields cross the build and IPC boundaries.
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
