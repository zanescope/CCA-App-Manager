//! Version-pinned plan for the in-process Windows Codex account sidebar.
//! SPDX-License-Identifier: AGPL-3.0-only

use asar_core::{integrity::read_embedded_asar_hash_file, open_header, AsarPatchSpec};
use serde::Serialize;
use std::path::Path;
use url::{Host, Url};

pub const STOCK_VERSION: &str = "26.1120.6357.0";
pub const STOCK_ARCHIVE_SHA256: &str =
    "c524092e7df40f372081771fe2afe1b2fdf4920c6df014c5432b4517a5330ba0";
pub const STOCK_LAUNCHER_SHA256: &str =
    "3faf2e19ac473cffee6b2b27199bd922b5aedeb3c9f5b7c73f2f488f3824bbb3";

const MAIN: &str = ".vite/build/early-bootstrap-916-47f4a741fd176386.js";
const PRELOAD: &str = ".vite/build/preload.js";
const MODULE: &str = ".vite/build/cca-account-portal.cjs";
const ROUTE_MODULE: &str = ".vite/build/cca-route-switch.cjs";
const ROUTE_ADDON: &str = ".vite/build/cca-route-switch.node";
const MARKER: &str = ".vite/build/cca-account-portal-install-v1.json";
const ANCHOR: &str = "this.appServerConnectionRegistry.addConnection(oI.n,C)";

const ROUTE_DISABLED: &str = "const routeSwitchEnabled = false;";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSidebarPolicy {
    fixture: bool,
    balance: String,
    validation: String,
    balance_cooldown_ms: u64,
    validation_cooldown_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    route_switch: Option<RouteSwitchPolicy>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RouteSwitchPolicy {
    flavor: String,
    allow_custom_endpoints: bool,
    allowed_hosts: Vec<String>,
}

/// The embedding application supplies these assets only in opted-in builds.
#[derive(Clone, Copy, Debug)]
pub struct AccountSidebarAssets<'a> {
    pub main: &'a [u8],
    pub preload: &'a [u8],
    pub route_switch: Option<(&'a [u8], &'a [u8])>,
}

#[derive(Debug, thiserror::Error)]
pub enum SidebarError {
    #[error("账户侧栏的余额和密钥核验端点必须是同源、无凭据及查询参数的公开 HTTPS 地址。")]
    Endpoint,
    #[error("此 Codex 文件组合与受支持的 Windows 原版摘要不符。")]
    UnsupportedBuild,
    #[error("Codex 原侧栏注入位置或启动器完整性摘要与固定构建不符。")]
    InvalidLayout,
    #[error(transparent)]
    Asar(#[from] asar_core::AsarError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl AccountSidebarPolicy {
    pub fn configured(
        balance: &str,
        validation: &str,
        balance_cooldown_secs: u32,
        validation_cooldown_secs: u32,
    ) -> Result<Self, SidebarError> {
        let balance = public_endpoint(balance)?;
        let validation = public_endpoint(validation)?;
        if balance.origin() != validation.origin()
            || balance_cooldown_secs == 0
            || validation_cooldown_secs == 0
        {
            return Err(SidebarError::Endpoint);
        }
        Ok(Self {
            fixture: false,
            balance: balance.to_string(),
            validation: validation.to_string(),
            balance_cooldown_ms: u64::from(balance_cooldown_secs) * 1_000,
            validation_cooldown_ms: u64::from(validation_cooldown_secs) * 1_000,
            route_switch: None,
        })
    }

    /// The staging example and isolated host acceptance use synthetic loopback credentials.
    pub fn fixture(port: u16) -> Result<Self, SidebarError> {
        if port < 1024 {
            return Err(SidebarError::Endpoint);
        }
        Ok(Self {
            fixture: true,
            balance: format!("http://127.0.0.1:{port}/balance"),
            validation: format!("http://127.0.0.1:{port}/v1/models"),
            balance_cooldown_ms: 750,
            validation_cooldown_ms: 750,
            route_switch: None,
        })
    }

    pub fn signature(&self) -> Result<String, SidebarError> {
        Ok(asar_core::sha256_hex(&serde_json::to_vec(self)?))
    }

    pub fn with_route_switch(
        mut self,
        flavor: &str,
        allow_custom_endpoints: bool,
        allowed_hosts: impl IntoIterator<Item = String>,
    ) -> Self {
        self.route_switch = Some(RouteSwitchPolicy {
            flavor: flavor.to_owned(),
            allow_custom_endpoints,
            allowed_hosts: allowed_hosts.into_iter().collect(),
        });
        self
    }

    pub fn origin(&self) -> String {
        // Both constructors validate the single origin before retaining the URLs.
        Url::parse(&self.balance)
            .expect("validated sidebar URL")
            .origin()
            .ascii_serialization()
    }
}

fn public_endpoint(value: &str) -> Result<Url, SidebarError> {
    let url = Url::parse(value).map_err(|_| SidebarError::Endpoint)?;
    let Some(Host::Domain(host)) = url.host() else {
        return Err(SidebarError::Endpoint);
    };
    if url.scheme() != "https"
        || !host.contains('.')
        || host.ends_with('.')
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
    {
        return Err(SidebarError::Endpoint);
    }
    Ok(url)
}

pub fn is_stock_sidebar_build(archive: &str, launcher: &str) -> bool {
    archive == STOCK_ARCHIVE_SHA256 && launcher == STOCK_LAUNCHER_SHA256
}

pub fn has_account_sidebar(path: &Path) -> Result<bool, SidebarError> {
    let parsed = open_header(path)?;
    Ok(parsed.entry(MARKER).is_some() && parsed.entry(MODULE).is_some())
}

pub fn plan_account_sidebar(
    archive: &Path,
    launcher: &Path,
    policy: &AccountSidebarPolicy,
    assets: AccountSidebarAssets<'_>,
) -> Result<AsarPatchSpec, SidebarError> {
    if !is_stock_sidebar_build(
        &asar_core::file_sha256_hex(archive)?,
        &asar_core::file_sha256_hex(launcher)?,
    ) {
        return Err(SidebarError::UnsupportedBuild);
    }
    let parsed = open_header(archive)?;
    if read_embedded_asar_hash_file(launcher, "app.asar")? != parsed.header_sha256()
        || parsed.entry(MARKER).is_some()
        || parsed.entry(MODULE).is_some()
        || parsed.entry(ROUTE_MODULE).is_some()
        || parsed.entry(ROUTE_ADDON).is_some()
        || policy.route_switch.is_some() != assets.route_switch.is_some()
    {
        return Err(SidebarError::InvalidLayout);
    }
    let main = parsed.read_entry_utf8(MAIN)?;
    if main.matches(ANCHOR).count() != 1 {
        return Err(SidebarError::InvalidLayout);
    }
    let policy_json = serde_json::to_string(policy)?;
    let binding = format!(
        "{ANCHOR},require(\"./cca-account-portal.cjs\").install(()=>this.appServerConnectionRegistry.getMaybeConnection(oI.n),{policy_json})"
    );
    let mut spec = AsarPatchSpec::new();
    spec.replace(MAIN, main.replacen(ANCHOR, &binding, 1).into_bytes());
    let mut preload = parsed.read_entry_bytes(PRELOAD)?;
    preload.extend(b"\n");
    if let Some((module, addon)) = assets.route_switch {
        let source =
            std::str::from_utf8(assets.preload).map_err(|_| SidebarError::InvalidLayout)?;
        if source.matches(ROUTE_DISABLED).count() != 1 || !addon.starts_with(b"MZ") {
            return Err(SidebarError::InvalidLayout);
        }
        preload.extend(
            source
                .replacen(ROUTE_DISABLED, "const routeSwitchEnabled = true;", 1)
                .as_bytes(),
        );
        spec.insert(ROUTE_MODULE, module.to_vec());
        spec.insert(ROUTE_ADDON, addon.to_vec());
    } else {
        preload.extend(assets.preload);
    }
    spec.replace(PRELOAD, preload);
    spec.insert(MODULE, assets.main.to_vec());
    spec.insert(MARKER, br#"{"schemaVersion":1}"#.to_vec());
    Ok(spec)
}
