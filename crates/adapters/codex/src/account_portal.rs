//! Structural plan for the in-process Windows Codex account sidebar.
//! SPDX-License-Identifier: AGPL-3.0-only

use asar_core::{integrity::read_embedded_asar_hash_file, open_header, AsarPatchSpec, ParsedAsar};
use serde::Serialize;
use std::{fs, io::ErrorKind, path::Path};
use url::{Host, Url};

#[path = "../../shared/portal_compat.rs"]
mod portal_compat;
pub use portal_compat::PluginProbe;
use portal_compat::{embedded, parsed_js, unique};

#[derive(Debug)]
pub struct SidebarBuild {
    pub version: &'static str,
    archive_sha256: &'static str,
    launcher_sha256: &'static str,
    webview_sha256: Option<&'static str>,
    main: &'static str,
}

const LEGACY_VERSION: &str = "26.1120.6357.0";
const BUILDS: [SidebarBuild; 2] = [
    SidebarBuild {
        version: LEGACY_VERSION,
        archive_sha256: "c524092e7df40f372081771fe2afe1b2fdf4920c6df014c5432b4517a5330ba0",
        launcher_sha256: "3faf2e19ac473cffee6b2b27199bd922b5aedeb3c9f5b7c73f2f488f3824bbb3",
        webview_sha256: None,
        main: ".vite/build/early-bootstrap-916-47f4a741fd176386.js",
    },
    SidebarBuild {
        version: "26.1123.13983.0",
        archive_sha256: "3242972edaa620ccb7d50a7bd5cc6c62815d0334ade4303808911e483ae8aed9",
        launcher_sha256: "3a79fd7b59256a5c82ab449aeb5cb665d075be007621ee62a500b40f9097b612",
        webview_sha256: Some("5609ffc31be92c3fea3193bec625386595bdb74b84c48916c096d6ebe191c578"),
        main: ".vite/build/early-bootstrap-916-77d26895ff826498.js",
    },
];

const PRELOAD: &str = ".vite/build/preload.js";
const MODULE: &str = ".vite/build/cca-account-portal.cjs";
const APP_SERVER_HOST: &str = ".vite/build/app-server-host.js";
const ROUTE_MODULE: &str = ".vite/build/cca-route-switch.cjs";
const ROUTE_ADDON: &str = ".vite/build/cca-route-switch.node";
const MARKER: &str = ".vite/build/cca-account-portal-install-v1.json";
const ROUTE_DISABLED: &str = "const routeSwitchEnabled = false;";
const WINDOWS_ENTRYPOINTS_DISABLED: &str = "const windowsEntrypoints = false;";
const EMPTY_WEB_ACTIONS: &str = "const webActions = [];";
const BALANCE_ENABLED: &str = "const balanceEnabled = true;";
const STUB_CJS_MODULE: &[u8] = b"\"use strict\";\nmodule.exports = {};\n";
const PORTAL_WIDGET_JS: &str = include_str!("../../shared/portal-widget.js");
pub const CODEX_ACCOUNT_PORTAL_MAIN_CJS: &[u8] = concat!(
    include_str!("../../shared/portal-main-helpers.cjs"),
    "\n",
    include_str!("account_portal/delegation.cjs"),
    "\n",
    include_str!("account_portal/main.cjs"),
)
.as_bytes();

pub const CCA_CODEX_PORTAL_BEGIN: &str = "/* CCA_CODEX_PORTAL_BEGIN */";
pub const CCA_CODEX_PORTAL_END: &str = "/* CCA_CODEX_PORTAL_END */";
const CCA_CODEX_PORTAL_ORIG_BEGIN: &str = "/* CCA_CODEX_PORTAL_ORIG */";
const CCA_CODEX_PORTAL_ORIG_END: &str = "/* CCA_CODEX_PORTAL_ORIG_END */";

pub const CODEX_SIDEBAR_PRELOAD_ENTRY: &str = PRELOAD;
pub const CODEX_SIDEBAR_OWNED_ENTRIES: &[&str] = &[MARKER, MODULE, ROUTE_MODULE, ROUTE_ADDON];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSidebarPolicy {
    fixture: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    managed_model_discovery: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    allow_custom_endpoints: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    balance: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    balance_helper: Option<(String, String)>,
    validation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    validation_protocol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    balance_cooldown_ms: Option<u64>,
    validation_cooldown_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    balance_format: Option<AccountSidebarBalanceFormat>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    allow_model_key_on_balance_origin: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    windows_menu: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    web_actions: Vec<WebAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    route_switch: Option<RouteSwitchPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    brand_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    badge_icon_data_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    theme_accent: Option<String>,
}

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
struct WebAction {
    id: String,
    label: String,
    url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RouteSwitchPolicy {
    flavor: String,
    allow_custom_endpoints: bool,
    allowed_hosts: Vec<String>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AccountSidebarBalanceFormat {
    ReportedBalance,
    CnyUsage,
    UsdKeyBudget,
    UsdKeyLimit,
    Sub2ApiUsage,
    NewApiTokenUsage {
        scope: AccountSidebarNewApiBalanceScope,
        currency: AccountSidebarBalanceCurrency,
        quota_units_per_currency_unit: f64,
    },
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountSidebarNewApiBalanceScope {
    KeyBudget,
    Wallet,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AccountSidebarBalanceCurrency {
    Cny,
    Usd,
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
    #[error("账户侧栏要求公开 HTTPS 端点。跨域余额查询需要明确授权该端点接收模型密钥。")]
    Endpoint,
    #[error("Codex 账户侧栏的网页操作无效。")]
    WebAction,
    #[error("余额查询需要工作台的绝对路径和小写 SHA-256 摘要。")]
    BalanceHelper,
    #[error("此 Codex 文件组合与受支持的 Windows 原版摘要不符。")]
    UnsupportedBuild,
    #[error("Codex 原侧栏注入位置或启动器完整性摘要与受支持的布局不符。")]
    InvalidLayout,
    #[error("无法验证 Codex 主程序与线路插件的架构一致，请选择与当前副本匹配的插件。")]
    AddonArchitecture,
    #[error("检测到旧版 Codex 配置插件，请先移除配置插件后再执行此操作。")]
    LegacySidebarRequiresRemoval,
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
        Self::configured_endpoints(
            Some((balance, balance_cooldown_secs)),
            validation,
            validation_cooldown_secs,
            None,
            false,
        )
    }

    pub fn validation_only(
        validation: &str,
        validation_cooldown_secs: u32,
    ) -> Result<Self, SidebarError> {
        Self::configured_endpoints(None, validation, validation_cooldown_secs, None, false)
    }

    pub fn configured_balance(
        balance: &str,
        validation: &str,
        balance_cooldown_secs: u32,
        validation_cooldown_secs: u32,
        format: AccountSidebarBalanceFormat,
        allow_model_key_on_balance_origin: bool,
    ) -> Result<Self, SidebarError> {
        Self::configured_endpoints(
            Some((balance, balance_cooldown_secs)),
            validation,
            validation_cooldown_secs,
            Some(format),
            allow_model_key_on_balance_origin,
        )
    }

    fn configured_endpoints(
        balance: Option<(&str, u32)>,
        validation: &str,
        validation_cooldown_secs: u32,
        balance_format: Option<AccountSidebarBalanceFormat>,
        allow_model_key_on_balance_origin: bool,
    ) -> Result<Self, SidebarError> {
        let validation = public_endpoint(validation)?;
        let balance = balance
            .map(|(url, cooldown)| {
                if cooldown == 0 {
                    return Err(SidebarError::Endpoint);
                }
                Ok((public_endpoint(url)?, u64::from(cooldown) * 1_000))
            })
            .transpose()?;
        let separate_origin = balance
            .as_ref()
            .is_some_and(|(endpoint, _)| endpoint.origin() != validation.origin());
        if (separate_origin && !(balance_format.is_some() && allow_model_key_on_balance_origin))
            || validation_cooldown_secs == 0
            || matches!(
                balance_format,
                Some(AccountSidebarBalanceFormat::NewApiTokenUsage {
                    quota_units_per_currency_unit, ..
                }) if !quota_units_per_currency_unit.is_finite() || quota_units_per_currency_unit <= 0.0
            )
        {
            return Err(SidebarError::Endpoint);
        }
        Ok(Self {
            fixture: false,
            managed_model_discovery: false,
            allow_custom_endpoints: false,
            balance: balance.as_ref().map(|(url, _)| url.to_string()),
            balance_helper: None,
            validation_protocol: None,
            validation: validation.to_string(),
            balance_cooldown_ms: balance.map(|(_, cooldown)| cooldown),
            validation_cooldown_ms: u64::from(validation_cooldown_secs) * 1_000,
            balance_format,
            allow_model_key_on_balance_origin: separate_origin,
            windows_menu: false,
            web_actions: Vec::new(),
            route_switch: None,
            brand_name: None,
            badge_icon_data_url: None,
            theme_accent: None,
        })
    }

    /// The staging example and isolated host acceptance use synthetic loopback credentials.
    pub fn fixture(port: u16) -> Result<Self, SidebarError> {
        if port < 1024 {
            return Err(SidebarError::Endpoint);
        }
        Ok(Self {
            fixture: true,
            managed_model_discovery: false,
            allow_custom_endpoints: false,
            balance: Some(format!("http://127.0.0.1:{port}/balance")),
            balance_helper: None,
            validation_protocol: None,
            validation: format!("http://127.0.0.1:{port}/v1/models"),
            balance_cooldown_ms: Some(750),
            validation_cooldown_ms: 750,
            balance_format: None,
            allow_model_key_on_balance_origin: false,
            windows_menu: false,
            web_actions: Vec::new(),
            route_switch: None,
            brand_name: None,
            badge_icon_data_url: None,
            theme_accent: None,
        })
    }

    pub fn validation_only_fixture(port: u16) -> Result<Self, SidebarError> {
        let mut policy = Self::fixture(port)?;
        policy.balance = None;
        policy.balance_cooldown_ms = None;
        Ok(policy)
    }

    /// The executable and digest are supplied only by the native installer.
    pub fn with_balance_helper(mut self, helper: Option<(String, String)>) -> Self {
        if self.balance.is_some() && !self.fixture {
            self.balance_helper = helper;
        }
        self
    }

    fn validate_balance_helper(&self) -> Result<(), SidebarError> {
        if let Some((exe, digest)) = &self.balance_helper {
            if !adapter_shared::valid_helper(exe, digest) {
                return Err(SidebarError::BalanceHelper);
            }
        }
        Ok(())
    }

    pub fn signature(&self) -> Result<String, SidebarError> {
        self.validate_balance_helper()?;
        Ok(asar_core::sha256_hex(&serde_json::to_vec(self)?))
    }

    pub fn with_gateway_policy(
        mut self,
        managed_model_discovery: bool,
        allow_custom_endpoints: bool,
    ) -> Self {
        self.managed_model_discovery = managed_model_discovery;
        self.allow_custom_endpoints = allow_custom_endpoints;
        self
    }

    pub fn with_validation_protocol(
        mut self,
        protocol: Option<String>,
    ) -> Result<Self, SidebarError> {
        if !adapter_shared::valid_model_auth(Some(&self.validation), protocol.as_deref()) {
            return Err(SidebarError::Endpoint);
        }
        self.validation_protocol = protocol;
        Ok(self)
    }

    pub fn with_windows_menu(mut self) -> Self {
        self.windows_menu = true;
        self
    }

    pub fn with_web_actions<'a>(
        mut self,
        actions: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Result<Self, SidebarError> {
        let mut allowed = Vec::<WebAction>::new();
        for (id, label, url) in actions {
            if !matches!(
                id,
                "website" | "homepage" | "balance" | "recharge" | "usage" | "keys"
            ) || allowed.iter().any(|action| action.id == id)
                || label.is_empty()
                || label.len() > 128
                || label.trim() != label
                || label.chars().any(char::is_control)
            {
                return Err(SidebarError::WebAction);
            }
            let url = public_endpoint(url).map_err(|_| SidebarError::WebAction)?;
            allowed.push(WebAction {
                id: id.into(),
                label: label.into(),
                url: url.into(),
            });
        }
        self.web_actions = allowed;
        Ok(self)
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

    pub fn with_branding(
        mut self,
        brand_name: &str,
        badge_icon_data_url: Option<&str>,
        theme_accent: Option<&str>,
    ) -> Result<Self, SidebarError> {
        let name = brand_name.trim();
        let reserved = |s: &str| PORTAL_MARKER.contains(s);
        if name.len() > 128 || !adapter_shared::valid_label(name, reserved) {
            return Err(SidebarError::WebAction);
        }
        let icon = match badge_icon_data_url.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                if !adapter_shared::valid_icon(raw, reserved) {
                    return Err(SidebarError::WebAction);
                }
                Some(raw.to_owned())
            }
            None => None,
        };
        let accent = match theme_accent.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                if !adapter_shared::valid_color(raw) {
                    return Err(SidebarError::WebAction);
                }
                Some(raw.to_owned())
            }
            None => None,
        };
        self.brand_name = Some(name.to_owned());
        self.badge_icon_data_url = icon;
        self.theme_accent = accent;
        Ok(self)
    }

    pub fn origin(&self) -> String {
        Url::parse(&self.validation)
            .expect("validated sidebar URL")
            .origin()
            .ascii_serialization()
    }

    pub fn separate_balance_origin(&self) -> Option<String> {
        self.balance
            .as_ref()
            .filter(|_| self.allow_model_key_on_balance_origin)
            .map(|url| {
                Url::parse(url)
                    .expect("validated sidebar URL")
                    .origin()
                    .ascii_serialization()
            })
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

pub fn stock_sidebar_build(
    archive: &str,
    launcher: &str,
    webview: Option<&str>,
) -> Result<&'static SidebarBuild, SidebarError> {
    BUILDS
        .iter()
        .find(|build| {
            build.archive_sha256 == archive
                && build.launcher_sha256 == launcher
                && build.webview_sha256 == webview
        })
        .ok_or(SidebarError::UnsupportedBuild)
}

/// The split renderer is a compatibility input. The sidebar transaction writes only app.asar
/// and the launcher, so the renderer is checked separately from those two backup roles.
pub fn sidebar_webview_sha256(archive: &Path) -> Result<Option<String>, SidebarError> {
    let webview = archive.with_file_name("webview.asar");
    match fs::symlink_metadata(&webview) {
        Ok(meta)
            if meta.is_file()
                && !fs_guard::is_redirect(&webview, &meta)
                    .map_err(asar_core::AsarError::from)? =>
        {
            Ok(Some(asar_core::file_sha256_hex(&webview)?))
        }
        Ok(_) => Err(SidebarError::InvalidLayout),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(asar_core::AsarError::from(error).into()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsMenuAnchor {
    pub call_anchor: String,
    pub call_prefix: String,
    pub template_var: String,
    pub menu_ids_expr: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSidebarLayout {
    pub version: String,
    pub main_chunk: String,
    pub connection_anchor: String,
    pub local_host_expr: String,
    pub windows_menu: Option<WindowsMenuAnchor>,
    pub already_installed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledSidebarInfo {
    pub schema_version: u8,
    pub requires_stock_restore: bool,
    pub version: String,
    pub main_chunk: Option<String>,
}

#[derive(serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallMarker {
    schema_version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    main_chunk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    removed: Option<bool>,
}

/// Original v1 had no reversible hooks. The current v1 carries the same
/// explicit binding as v3. Keep the on-disk version for diagnostics and
/// classify the shape before resolving any implicit legacy chunk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkerKind {
    Fixed,
    Reversible,
    Removed,
}

impl InstallMarker {
    fn kind(&self) -> Result<MarkerKind, SidebarError> {
        match (
            self.schema_version,
            self.version.as_deref(),
            self.main_chunk.as_deref(),
            self.removed == Some(true),
        ) {
            (1 | 3, None, None, true) => Ok(MarkerKind::Removed),
            (1, None, None, false) => Ok(MarkerKind::Fixed),
            (2, Some(version), None, false) if !version.trim().is_empty() => Ok(MarkerKind::Fixed),
            (1 | 3, Some(version), Some(chunk), false)
                if !version.trim().is_empty() && !chunk.trim().is_empty() =>
            {
                Ok(MarkerKind::Reversible)
            }
            _ => Err(SidebarError::InvalidLayout),
        }
    }

    fn fixed_build(&self, webview: Option<&str>) -> Result<&'static SidebarBuild, SidebarError> {
        if self.kind()? != MarkerKind::Fixed {
            return Err(SidebarError::InvalidLayout);
        }
        let version = self.version.as_deref().unwrap_or(LEGACY_VERSION);
        BUILDS
            .iter()
            .find(|build| build.version == version && build.webview_sha256 == webview)
            .ok_or(SidebarError::UnsupportedBuild)
    }
}

fn read_install_marker(parsed: &ParsedAsar) -> Result<Option<InstallMarker>, SidebarError> {
    let Some(marker) = parsed.entry(MARKER) else {
        return Ok(None);
    };
    if parsed.entry(MODULE).is_none() || marker.size > 512 || marker.unpacked || marker.is_symlink {
        return Err(SidebarError::InvalidLayout);
    }
    let decoded: InstallMarker = serde_json::from_slice(&parsed.read_entry_bytes(MARKER)?)?;
    decoded.kind()?;
    if let Some(chunk) = &decoded.main_chunk {
        if !embedded(parsed, chunk) {
            return Err(SidebarError::InvalidLayout);
        }
    }
    Ok(Some(decoded))
}

/// Fixed builds must use authenticated stock before any replanning.
pub fn needs_sidebar_stock_restore(parsed: &ParsedAsar) -> Result<bool, SidebarError> {
    let Some(marker) = read_install_marker(parsed)? else {
        return Ok(false);
    };
    Ok(marker.kind()? == MarkerKind::Fixed)
}

pub fn has_account_sidebar_in_parsed(parsed: &ParsedAsar) -> Result<bool, SidebarError> {
    Ok(read_install_marker(parsed)?.is_some_and(|marker| marker.removed != Some(true)))
}

pub fn has_account_sidebar(path: &Path) -> Result<bool, SidebarError> {
    let parsed = open_header(path)?;
    has_account_sidebar_in_parsed(&parsed)
}

fn marker_build(
    marker: &[u8],
    webview: Option<&str>,
) -> Result<&'static SidebarBuild, SidebarError> {
    let marker: InstallMarker = serde_json::from_slice(marker)?;
    if marker.removed == Some(true) {
        return Err(SidebarError::UnsupportedBuild);
    }
    marker.fixed_build(webview)
}

/// Fast check for whether the Codex in-process account sidebar marker is currently active.
pub fn has_installed_sidebar_marker(archive: &Path) -> bool {
    let Ok(parsed) = open_header(archive) else {
        return false;
    };
    has_account_sidebar_in_parsed(&parsed).unwrap_or(false)
}

/// Historical fixed-build lookup. A reversible marker never selects a
/// pinned build merely because its version text matches.
pub fn installed_sidebar_build(
    archive: &Path,
    webview: Option<&str>,
) -> Result<Option<&'static SidebarBuild>, SidebarError> {
    let parsed = open_header(archive)?;
    let Some(marker) = read_install_marker(&parsed)? else {
        return Ok(None);
    };
    if marker.removed == Some(true) {
        return Ok(None);
    }
    marker_build(&parsed.read_entry_bytes(MARKER)?, webview).map(Some)
}

pub fn installed_sidebar_info(
    archive: &Path,
    webview: Option<&str>,
) -> Result<Option<InstalledSidebarInfo>, SidebarError> {
    let parsed = open_header(archive)?;
    let Some(marker) = read_install_marker(&parsed)? else {
        return Ok(None);
    };
    let kind = marker.kind()?;
    let (version, main_chunk) = match kind {
        MarkerKind::Removed => return Ok(None),
        MarkerKind::Fixed => {
            let build = marker.fixed_build(webview)?;
            (build.version.to_owned(), Some(build.main.to_owned()))
        }
        MarkerKind::Reversible => (
            marker.version.ok_or(SidebarError::InvalidLayout)?,
            marker.main_chunk,
        ),
    };
    Ok(Some(InstalledSidebarInfo {
        schema_version: marker.schema_version,
        requires_stock_restore: kind == MarkerKind::Fixed,
        version,
        main_chunk,
    }))
}

/// Resolve a pinned build from the authenticated original roles only. A
/// legacy marker is evidence of an old installation, never a stock input.
/// Modern and unmarked layouts keep the existing structural fallback.
pub fn verified_plan_version(
    live: &Path,
    original_archive: &str,
    original_launcher: &str,
    webview: Option<&str>,
) -> Result<Option<String>, SidebarError> {
    let installed = installed_sidebar_info(live, webview)?;
    let original = stock_sidebar_build(original_archive, original_launcher, webview);
    if let Some(legacy) = installed.filter(|info| info.requires_stock_restore) {
        let build = original?;
        if build.version != legacy.version {
            return Err(SidebarError::UnsupportedBuild);
        }
        return Ok(Some(legacy.version));
    }
    Ok(original.ok().map(|build| build.version.to_owned()))
}

fn is_js_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_js_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn is_js_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && is_js_ident_start(bytes[0])
        && bytes[1..].iter().all(|&b| is_js_ident_continue(b))
}

fn is_js_member_chain(s: &str) -> bool {
    let mut parts = s.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    is_js_ident(first) && parts.all(is_js_ident)
}

fn is_local_host_expr(s: &str) -> bool {
    if s == "\"local\"" || s == "'local'" {
        return true;
    }
    let Some((obj, prop)) = s.split_once('.') else {
        return false;
    };
    obj != "this" && is_js_ident(obj) && is_js_ident(prop)
}

const PORTAL_MARKER: adapter_shared::Sentinel<'static> = adapter_shared::Sentinel {
    begin: CCA_CODEX_PORTAL_BEGIN,
    end: CCA_CODEX_PORTAL_END,
};

/// Strip inline hooks, recovering each wrapped original expression byte for byte.
pub fn strip_codex_portal_inline_sentinels(source: &str) -> Result<String, SidebarError> {
    use adapter_shared::InvalidSentinel;
    let orig = adapter_shared::Sentinel {
        begin: CCA_CODEX_PORTAL_ORIG_BEGIN,
        end: CCA_CODEX_PORTAL_ORIG_END,
    };
    let clean = PORTAL_MARKER
        .rewrite(source, None, |inner| {
            if !orig.contains(inner) {
                return Ok(String::new());
            }
            if inner.matches(orig.begin).count() != 1 || inner.matches(orig.end).count() != 1 {
                return Err(InvalidSentinel);
            }
            let start = inner.find(orig.begin).ok_or(InvalidSentinel)? + orig.begin.len();
            let end = inner.find(orig.end).ok_or(InvalidSentinel)?;
            Ok(inner.get(start..end).ok_or(InvalidSentinel)?.to_owned())
        })
        .map_err(|_| SidebarError::InvalidLayout)?;
    if orig.contains(&clean) {
        return Err(SidebarError::InvalidLayout);
    }
    Ok(clean)
}

/// The Codex preload hook owns one newline at each end.
pub fn strip_codex_portal_preload_sentinels(source: &str) -> Result<String, SidebarError> {
    PORTAL_MARKER
        .strip(source, adapter_shared::Edges::Both)
        .map_err(|_| SidebarError::InvalidLayout)
}

// A comma can delimit a sequence of expressions, but also function arguments
// or array entries. Adding a call in either of the latter changes semantics.
fn in_statement_list(tokens: &[oxc_parser::Token], source: &str) -> bool {
    let mut depth = 0;
    for token in tokens.iter().rev() {
        match token.span().source_text(source) {
            ")" | "]" | "}" => depth += 1,
            "(" | "[" if depth == 0 => return false,
            "{" if depth == 0 => return true,
            "(" | "[" | "{" => depth -= 1,
            _ => {}
        }
    }
    depth == 0
}

// Lex once per candidate chunk. The inserted connection callback only supports
// a static local host and an existing identifier, never calls or computed keys.
fn parse_sidebar_anchors(source: &str) -> Result<Option<SidebarAnchors>, SidebarError> {
    let arena = oxc_allocator::Allocator::default();
    let js = parsed_js(&arena, source).ok_or(SidebarError::InvalidLayout)?;
    let tokens = &js.tokens;
    let text = |i: usize| tokens[i].span().source_text(source);
    let mut found = None;
    for (i, window) in tokens.windows(10).enumerate() {
        if text(i) != "this"
            || !window[..6]
                .iter()
                .map(|t| t.span().source_text(source))
                .eq([
                    "this",
                    ".",
                    "appServerConnectionRegistry",
                    ".",
                    "addConnection",
                    "(",
                ])
        {
            continue;
        }
        let comma = if text(i + 7) == "." { i + 9 } else { i + 7 };
        if comma + 2 >= tokens.len()
            || text(comma) != ","
            || text(comma + 2) != ")"
            || !is_js_ident(text(comma + 1))
        {
            continue;
        }
        let host = tokens[i + 6..comma]
            .iter()
            .map(|t| t.span().source_text(source))
            .collect::<String>();
        if !is_local_host_expr(&host) {
            continue;
        }
        if (i > 0 && !matches!(text(i - 1), "{" | "}" | ";" | ","))
            || (comma + 3 < tokens.len() && !matches!(text(comma + 3), "}" | ";" | ","))
            || !in_statement_list(&tokens[..i], source)
            || found.is_some()
        {
            return Err(SidebarError::InvalidLayout);
        }
        let call = &source[tokens[i].start() as usize..tokens[comma + 2].end() as usize];
        found = Some((call.to_owned(), host));
    }
    let Some((connection_anchor, local_host_expr)) = found else {
        return Ok(None);
    };
    // Replacement is by exact bytes. A duplicate in comments must not redirect
    // the write to an earlier occurrence.
    if source.matches(&connection_anchor).count() != 1 {
        return Err(SidebarError::InvalidLayout);
    }
    let windows_menu = menu_anchor(source, tokens)?;
    Ok(Some(SidebarAnchors {
        connection_anchor,
        local_host_expr,
        windows_menu,
    }))
}

struct SidebarAnchors {
    connection_anchor: String,
    local_host_expr: String,
    windows_menu: Option<WindowsMenuAnchor>,
}

fn menu_anchor(
    source: &str,
    tokens: &[oxc_parser::Token],
) -> Result<Option<WindowsMenuAnchor>, SidebarError> {
    // Bind the application menu to its adjacent edit-submenu lookup. Pop-up
    // menus in the same bundle use buildFromTemplate too.
    let text = |i: usize| tokens[i].span().source_text(source);
    let mut found = None;
    for (i, window) in tokens.windows(23).enumerate() {
        if text(i + 6) != "buildFromTemplate"
            || ![0, 2, 8, 11].iter().all(|&idx| is_js_ident(text(i + idx)))
            || !window[..17]
                .iter()
                .map(|t| t.span().source_text(source))
                .eq([
                    text(i),
                    "=",
                    text(i + 2),
                    ".",
                    "Menu",
                    ".",
                    "buildFromTemplate",
                    "(",
                    text(i + 8),
                    ")",
                    ",",
                    text(i + 11),
                    "=",
                    text(i),
                    ".",
                    "getMenuItemById",
                    "(",
                ])
        {
            continue;
        }
        let mut end = i + 17;
        while end < tokens.len() && (text(end) == "." || is_js_ident(text(end))) {
            end += 1;
        }
        if end < i + 20
            || end + 2 >= tokens.len()
            || text(end - 2) != "."
            || text(end - 1) != "edit"
            || text(end) != ")"
            || !matches!(text(end + 1), "?." | ".")
            || text(end + 2) != "submenu"
        {
            continue;
        }
        let ids = tokens[i + 17..end - 2]
            .iter()
            .map(|t| t.span().source_text(source))
            .collect::<String>();
        if !is_js_member_chain(&ids) {
            continue;
        }
        let start = window[0].start() as usize;
        let open = window[7].end() as usize;
        let call = &source[start..window[9].end() as usize];
        if found.is_some() || source.matches(call).count() != 1 {
            return Err(SidebarError::InvalidLayout);
        }
        found = Some(WindowsMenuAnchor {
            call_anchor: call.to_owned(),
            call_prefix: source[start..open].to_owned(),
            template_var: source[open..window[9].start() as usize].to_owned(),
            menu_ids_expr: ids,
        });
    }
    Ok(found)
}

pub fn inspect_sidebar_layout_in_parsed(
    parsed: &ParsedAsar,
) -> Result<ResolvedSidebarLayout, SidebarError> {
    let preload = crate::preload::Preload::resolve(parsed).ok_or(SidebarError::InvalidLayout)?;
    let clean_preload =
        strip_codex_portal_preload_sentinels(&parsed.read_entry_utf8(preload.path)?)?;
    if !portal_compat::valid_preload(&clean_preload, false) {
        return Err(SidebarError::InvalidLayout);
    }
    let already_installed = has_account_sidebar_in_parsed(parsed)?;

    let mut found = None;
    for entry in parsed.entries() {
        let rel = entry.relative_path.as_str();
        if entry.unpacked
            || entry.is_symlink
            || entry.offset.is_none()
            || !rel.starts_with(".vite/build/")
            || !(rel.ends_with(".js") || rel.ends_with(".cjs") || rel.ends_with(".mjs"))
            || rel == preload.path
            || rel.contains("/cca-")
        {
            continue;
        }
        let Ok(raw) = parsed.read_entry_utf8(rel) else {
            continue;
        };
        if !raw.contains("appServerConnectionRegistry") || !raw.contains("addConnection") {
            continue;
        }
        let clean = strip_codex_portal_inline_sentinels(&raw)?;
        let Some(anchors) = parse_sidebar_anchors(&clean)? else {
            continue;
        };
        if found.is_some() || !portal_compat::commonjs_host(parsed, rel, &clean) {
            return Err(SidebarError::InvalidLayout);
        }
        found = Some((rel.to_owned(), anchors));
    }

    let Some((main_chunk, anchors)) = found else {
        return Err(SidebarError::InvalidLayout);
    };
    let version = parsed
        .extract_package_version()
        .unwrap_or_else(|| "unknown".to_owned());

    Ok(ResolvedSidebarLayout {
        version,
        main_chunk,
        connection_anchor: anchors.connection_anchor,
        local_host_expr: anchors.local_host_expr,
        windows_menu: anchors.windows_menu,
        already_installed,
    })
}

pub fn inspect_sidebar_layout(archive: &Path) -> Result<ResolvedSidebarLayout, SidebarError> {
    let parsed = open_header(archive)?;
    inspect_sidebar_layout_in_parsed(&parsed)
}

/// The public build can inspect the layout without embedding opt-in binaries.
pub fn probe_plugin(path: &Path) -> Result<PluginProbe, SidebarError> {
    probe_plugin_with_assets(path, None)
}

pub fn probe_plugin_with_assets(
    path: &Path,
    assets: Option<AccountSidebarAssets<'_>>,
) -> Result<PluginProbe, SidebarError> {
    probe_archive(&open_header(path)?, assets, None)
}

/// Check the installed binding as well as the executable assets. The expected
/// policy comes from the manager, never the installed application.
pub fn probe_plugin_for_policy(
    path: &Path,
    assets: AccountSidebarAssets<'_>,
    expected: &AccountSidebarPolicy,
) -> Result<PluginProbe, SidebarError> {
    probe_archive(&open_header(path)?, Some(assets), Some(expected))
}

// Decode only the flags needed to reconstruct the deployed layers. Never
// treat policy data from a client as an installation policy.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledFlags {
    #[serde(default)]
    fixture: bool,
    #[serde(default)]
    managed_model_discovery: bool,
    #[serde(default)]
    validation: String,
    balance: Option<serde::de::IgnoredAny>,
    route_switch: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    windows_menu: bool,
    #[serde(default)]
    web_actions: Vec<WebAction>,
}

impl InstalledFlags {
    fn wants_host(&self) -> bool {
        wants_model_host(self.fixture, self.managed_model_discovery, &self.validation)
    }
}

fn wants_model_host(fixture: bool, discovery: bool, validation: &str) -> bool {
    !fixture
        && discovery
        && Url::parse(validation).is_ok_and(|url| url.path().trim_end_matches('/') == "/v1/models")
}

fn probe_archive(
    parsed: &ParsedAsar,
    assets: Option<AccountSidebarAssets<'_>>,
    policy: Option<&AccountSidebarPolicy>,
) -> Result<PluginProbe, SidebarError> {
    if let Some(policy) = policy {
        policy.validate_balance_helper()?;
        if policy.route_switch.is_some() != assets.is_some_and(|a| a.route_switch.is_some()) {
            return Err(SidebarError::InvalidLayout);
        }
    }
    let layout = inspect_sidebar_layout_in_parsed(parsed)?;
    let main = parsed.read_entry_utf8(&layout.main_chunk)?;
    let entry = crate::preload::Preload::resolve(parsed).ok_or(SidebarError::InvalidLayout)?;
    let preload = parsed.read_entry_utf8(entry.path)?;
    let marker = read_install_marker(parsed)?;
    if !layout.already_installed {
        if main.contains(CCA_CODEX_PORTAL_BEGIN)
            || preload.contains(CCA_CODEX_PORTAL_BEGIN)
            || (marker.is_none()
                && (parsed.entry(MARKER).is_some() || parsed.entry(MODULE).is_some()))
            || (marker.is_some() && parsed.read_entry_bytes(MODULE)? != STUB_CJS_MODULE)
        {
            return Err(SidebarError::InvalidLayout);
        }
        return Ok(PluginProbe::default());
    }
    let marker = marker.ok_or(SidebarError::InvalidLayout)?;
    if marker.kind()? == MarkerKind::Fixed {
        return Err(SidebarError::LegacySidebarRequiresRemoval);
    }
    if marker.kind()? != MarkerKind::Reversible
        || marker.main_chunk.as_ref() != Some(&layout.main_chunk)
        || marker.version.is_none()
        || !embedded(parsed, MODULE)
        || unique(preload.match_indices(CCA_CODEX_PORTAL_BEGIN)).is_none()
    {
        return Err(SidebarError::InvalidLayout);
    }
    let module = parsed.read_entry_bytes(MODULE)?;
    if module.is_empty() || module == STUB_CJS_MODULE {
        return Err(SidebarError::InvalidLayout);
    }
    let binding = connection_prefix(&layout);
    let (raw, args) = installed_binding(&main, &binding)?;
    let flags: InstalledFlags =
        serde_json::from_str(raw).map_err(|_| SidebarError::InvalidLayout)?;
    let menu = layout.windows_menu.as_ref().filter(|_| flags.windows_menu);
    if main.matches(CCA_CODEX_PORTAL_BEGIN).count() != 1 + usize::from(menu.is_some())
        || menu.is_some_and(|wm| !main.contains(&menu_replacement(wm)))
    {
        return Err(SidebarError::InvalidLayout);
    }
    let block = extract_preload_sentinel_block(&preload)?.ok_or(SidebarError::InvalidLayout)?;
    let route = flags.route_switch.is_some();
    if route && (!embedded(parsed, ROUTE_MODULE) || !embedded(parsed, ROUTE_ADDON)) {
        return Err(SidebarError::InvalidLayout);
    }
    // The planner serializes the requested policy unchanged, even when the
    // optional Windows menu anchor is absent from this version of Codex.
    let policy_changed = match policy {
        Some(policy) => {
            serde_json::to_string(policy)? != raw || &args[raw.len()..] != settings_arg(policy)
        }
        None => false,
    };
    let outdated = if let Some(assets) = assets {
        let expected = portal_preload(
            entry,
            preload_block(
                assets,
                flags.balance.is_some(),
                menu.is_some(),
                &flags.web_actions,
            )?,
        )?;
        let route_changed = match (route, assets.route_switch) {
            (true, Some((js, native))) => {
                parsed.read_entry_bytes(ROUTE_MODULE)? != js
                    || parsed.read_entry_bytes(ROUTE_ADDON)? != native
            }
            (false, None) => false,
            _ => true,
        };
        module != assets.main || block != expected || route_changed
    } else {
        !block.contains(PORTAL_WIDGET_JS)
    };
    Ok(PluginProbe {
        installed: true,
        outdated: outdated
            || policy_changed
            || model_host_update(parsed, flags.wants_host())?.is_some(),
    })
}

// Keep the serialized policy separate from the optional native store.
// Existing installations without this argument must remain upgradeable.
const SETTINGS_ARG: &str = ",void 0,this.options?.settingsStore";

fn settings_arg(policy: &AccountSidebarPolicy) -> &'static str {
    if policy.managed_model_discovery && !policy.fixture {
        SETTINGS_ARG
    } else {
        ""
    }
}

fn installed_binding<'a>(main: &'a str, binding: &str) -> Result<(&'a str, &'a str), SidebarError> {
    let args = unique(main.match_indices(binding))
        .and_then(|(pos, _)| main[pos + binding.len()..].split_once(CCA_CODEX_PORTAL_END))
        .and_then(|(args, _)| args.strip_suffix(')'))
        .ok_or(SidebarError::InvalidLayout)?;
    Ok((args.strip_suffix(SETTINGS_ARG).unwrap_or(args), args))
}

fn connection_prefix(layout: &ResolvedSidebarLayout) -> String {
    format!(
        "{}{CCA_CODEX_PORTAL_BEGIN},require(\"./cca-account-portal.cjs\").install(()=>this.appServerConnectionRegistry.getMaybeConnection({}),",
        layout.connection_anchor, layout.local_host_expr,
    )
}

fn menu_replacement(wm: &WindowsMenuAnchor) -> String {
    format!(
        "{prefix}{CCA_CODEX_PORTAL_BEGIN}require(\"./cca-account-portal.cjs\").withWindowsMenu({CCA_CODEX_PORTAL_ORIG_BEGIN}{tpl}{CCA_CODEX_PORTAL_ORIG_END},{ids}.view){CCA_CODEX_PORTAL_END})",
        prefix = wm.call_prefix,
        tpl = wm.template_var,
        ids = wm.menu_ids_expr,
    )
}

fn replace_anchor(source: &str, anchor: &str, replacement: &str) -> Result<String, SidebarError> {
    if source.matches(anchor).count() != 1 {
        return Err(SidebarError::InvalidLayout);
    }
    Ok(source.replacen(anchor, replacement, 1))
}

fn portal_preload(entry: crate::preload::Preload, block: String) -> Result<String, SidebarError> {
    if !entry.esm {
        return Ok(block);
    }
    let prefix = format!("\n{CCA_CODEX_PORTAL_BEGIN}\n");
    let payload = block
        .strip_prefix(&prefix)
        .ok_or(SidebarError::InvalidLayout)?;
    Ok(format!(
        "{prefix}{}",
        entry.hook(payload.into(), "ipcRenderer", "__ccaCodexSidebarIpc")
    ))
}

fn preload_block(
    assets: AccountSidebarAssets<'_>,
    balance_enabled: bool,
    windows_menu: bool,
    web_actions: &[WebAction],
) -> Result<String, SidebarError> {
    let mut source = std::str::from_utf8(assets.preload)
        .map_err(|_| SidebarError::InvalidLayout)?
        .to_owned();
    if !balance_enabled {
        source = replace_anchor(&source, BALANCE_ENABLED, "const balanceEnabled = false;")?;
    }
    if windows_menu {
        source = replace_anchor(
            &source,
            WINDOWS_ENTRYPOINTS_DISABLED,
            "const windowsEntrypoints = true;",
        )?;
    }
    if assets.route_switch.is_some() {
        source = replace_anchor(&source, ROUTE_DISABLED, "const routeSwitchEnabled = true;")?;
    }
    if !web_actions.is_empty() {
        let labels = web_actions
            .iter()
            .map(|action| [&action.id, &action.label])
            .collect::<Vec<_>>();
        let labels = serde_json::to_string(&labels)?;
        source = replace_anchor(
            &source,
            EMPTY_WEB_ACTIONS,
            &format!("const webActions = {labels};"),
        )?;
    }
    Ok(format!(
        "\n{CCA_CODEX_PORTAL_BEGIN}\n{PORTAL_WIDGET_JS}\n{source}\n{CCA_CODEX_PORTAL_END}\n"
    ))
}

// Recent Desktop builds own the request queue in the existing host utility.
// Keep the original factory intact so removal also works after localization.
fn model_host_patch(source: &str) -> Option<String> {
    let arena = oxc_allocator::Allocator::default();
    let js = parsed_js(&arena, source)?;
    let tokens = &js.tokens;
    if !portal_compat::has_tokens(
        tokens,
        source,
        &["threadStartPreparation", ".", "prepare", "("],
    ) || !portal_compat::has_tokens(tokens, source, &["this", ".", "clientRequestQueue", "="])
        || portal_compat::has_tokens(tokens, source, &["ccaModelHost"])
    {
        return None;
    }
    // Only consider executable factories. Match the bounded call from its
    // tokens so bundler whitespace and source-map comments are immaterial.
    let pattern = regex::Regex::new(
        r"^(?P<host>[\w$]+)=new[\w$]+\(this\.lease,[\w$]+,(?P<options>[\w$]+),[\w$]+,\([\w$,]+\)=>this\.#[\w$]+\((?P<desktop>[\w$]+)\.windowMessage\([\w$,]+\)\),[\w$]+\),$",
    )
    .expect("static utility connection pattern");
    let (end, factory) = unique(tokens.windows(8).enumerate().filter_map(|(i, start)| {
        let at = |n: usize| start[n].span().source_text(source);
        if i == 0
            || at(7) != "lease"
            || at(2) != "new"
            || at(1) != "="
            || !matches!(
                tokens[i - 1].span().source_text(source),
                "let" | "var" | "const" | ","
            )
            || !in_statement_list(&tokens[..i], source)
        {
            return None;
        }
        let call = &tokens[i..tokens.len().min(i + 64)];
        let comma = call
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| {
                pair[0].span().source_text(source) == ")"
                    && pair[1].span().source_text(source) == ","
            })
            .nth(1)?
            .0
            + 1;
        let factory: String = call[..=comma]
            .iter()
            .map(|t| t.span().source_text(source))
            .collect();
        pattern
            .is_match(&factory)
            .then(|| (call[comma].end() as usize, factory))
    }))?;
    let m = pattern.captures(&factory)?;
    let patch = format!(
        r#"{CCA_CODEX_PORTAL_BEGIN}ccaModelHost=(()=>{{try{{if({}.hostId==="local")require("./cca-account-portal.cjs").installModelHost({}.connection,{})}}catch{{}}}})(),{CCA_CODEX_PORTAL_END}"#,
        &m["options"], &m["host"], &m["desktop"]
    );
    let mut out = source.to_owned();
    out.insert_str(end, &patch);
    Some(out)
}

fn model_host_source(raw: &str, enabled: bool) -> Result<String, SidebarError> {
    let clean = strip_codex_portal_inline_sentinels(raw)?;
    Ok(if enabled {
        model_host_patch(&clean).unwrap_or(clean)
    } else {
        clean
    })
}

fn model_host_update(parsed: &ParsedAsar, enabled: bool) -> Result<Option<String>, SidebarError> {
    if !embedded(parsed, APP_SERVER_HOST) {
        return Ok(None);
    }
    let raw = parsed.read_entry_utf8(APP_SERVER_HOST)?;
    let next = model_host_source(&raw, enabled)?;
    if enabled && next != raw && !portal_compat::commonjs_host(parsed, APP_SERVER_HOST, &raw) {
        return Err(SidebarError::InvalidLayout);
    }
    Ok((next != raw).then_some(next))
}

fn plan_model_host(
    parsed: &ParsedAsar,
    spec: &mut AsarPatchSpec,
    enabled: bool,
) -> Result<(), SidebarError> {
    if let Some(next) = model_host_update(parsed, enabled)? {
        spec.replace(APP_SERVER_HOST, next.into_bytes());
    }
    Ok(())
}

fn put_entry(parsed: &ParsedAsar, spec: &mut AsarPatchSpec, path: &str, bytes: Vec<u8>) {
    if parsed.entry(path).is_some() {
        spec.replace(path, bytes);
    } else {
        spec.insert(path, bytes);
    }
}

pub fn plan_account_sidebar(
    archive: &Path,
    launcher: &Path,
    policy: &AccountSidebarPolicy,
    assets: AccountSidebarAssets<'_>,
) -> Result<AsarPatchSpec, SidebarError> {
    policy.validate_balance_helper()?;
    let webview = sidebar_webview_sha256(archive)?;
    let pinned_version = stock_sidebar_build(
        &asar_core::file_sha256_hex(archive)?,
        &asar_core::file_sha256_hex(launcher)?,
        webview.as_deref(),
    )
    .ok()
    .map(|build| build.version.to_owned());

    let parsed = open_header(archive)?;
    if read_embedded_asar_hash_file(launcher, "app.asar")? != parsed.header_sha256()
        || policy.route_switch.is_some() != assets.route_switch.is_some()
    {
        return Err(SidebarError::InvalidLayout);
    }
    plan_on_view(&parsed, policy, assets, pinned_version, Some(launcher))
}

// The optional external balance helper and the embedded routing module are
// independent. Verify the bytes actually inserted or replayed in the archive.
fn verify_route_addon(launcher: Option<&Path>, addon: &[u8]) -> Result<(), SidebarError> {
    let path = launcher.ok_or(SidebarError::AddonArchitecture)?;
    let meta = fs::symlink_metadata(path).map_err(asar_core::AsarError::from)?;
    if !meta.is_file() || fs_guard::is_redirect(path, &meta).map_err(asar_core::AsarError::from)? {
        return Err(SidebarError::InvalidLayout);
    }
    let mut host = fs::File::open(path).map_err(asar_core::AsarError::from)?;
    binary_inspect::verify_addon(&mut host, addon).map_err(|_| SidebarError::AddonArchitecture)?;
    Ok(())
}

/// The caller authenticates the live launcher before projecting the stock
/// layer. An overlaid header intentionally differs from the launcher's slot.
pub fn plan_on_view(
    parsed: &ParsedAsar,
    policy: &AccountSidebarPolicy,
    assets: AccountSidebarAssets<'_>,
    pinned_version: Option<String>,
    launcher: Option<&Path>,
) -> Result<AsarPatchSpec, SidebarError> {
    policy.validate_balance_helper()?;
    if parsed.entry(MARKER).is_some() && parsed.entry(MODULE).is_none() {
        return Err(SidebarError::InvalidLayout);
    }
    if policy.route_switch.is_some() != assets.route_switch.is_some() {
        return Err(SidebarError::InvalidLayout);
    }
    if needs_sidebar_stock_restore(parsed)? {
        return Err(SidebarError::LegacySidebarRequiresRemoval);
    }

    let layout = inspect_sidebar_layout_in_parsed(parsed)?;
    let recorded_version = pinned_version.unwrap_or_else(|| layout.version.clone());

    let raw_main = parsed.read_entry_utf8(&layout.main_chunk)?;
    let mut main = strip_codex_portal_inline_sentinels(&raw_main)?;
    let policy_json = serde_json::to_string(policy)?;
    let settings = settings_arg(policy);
    let binding = format!(
        "{}{policy_json}{settings}){CCA_CODEX_PORTAL_END}",
        connection_prefix(&layout),
    );
    main = replace_anchor(&main, &layout.connection_anchor, &binding)?;
    if let Some(wm) = layout.windows_menu.as_ref().filter(|_| policy.windows_menu) {
        main = replace_anchor(&main, &wm.call_anchor, &menu_replacement(wm))?;
    }

    let mut spec = AsarPatchSpec::for_archive(parsed);
    spec.replace(&layout.main_chunk, main.into_bytes());
    plan_model_host(
        parsed,
        &mut spec,
        wants_model_host(
            policy.fixture,
            policy.managed_model_discovery,
            &policy.validation,
        ),
    )?;

    let entry = crate::preload::Preload::resolve(parsed).ok_or(SidebarError::InvalidLayout)?;
    let raw_preload = parsed.read_entry_utf8(entry.path)?;
    let clean_preload = strip_codex_portal_preload_sentinels(&raw_preload)?;
    let block = preload_block(
        assets,
        policy.balance.is_some(),
        layout.windows_menu.is_some() && policy.windows_menu,
        &policy.web_actions,
    )?;
    if let Some((module, addon)) = assets.route_switch {
        verify_route_addon(launcher, addon)?;
        put_entry(parsed, &mut spec, ROUTE_MODULE, module.to_vec());
        put_entry(parsed, &mut spec, ROUTE_ADDON, addon.to_vec());
    } else {
        if parsed.entry(ROUTE_MODULE).is_some() {
            spec.replace(ROUTE_MODULE, STUB_CJS_MODULE.to_vec());
        }
        if parsed.entry(ROUTE_ADDON).is_some() {
            spec.replace(ROUTE_ADDON, Vec::new());
        }
    }
    let block = portal_preload(entry, block)?;
    let next_preload = format!("{clean_preload}{block}");
    spec.replace(entry.path, next_preload.into_bytes());
    put_entry(parsed, &mut spec, MODULE, assets.main.to_vec());
    put_entry(
        parsed,
        &mut spec,
        MARKER,
        serde_json::to_vec(&InstallMarker {
            schema_version: 1,
            version: Some(recorded_version),
            main_chunk: Some(layout.main_chunk),
            removed: None,
        })?,
    );
    Ok(spec)
}

/// Reproject an already verified sidebar without interpreting its saved
/// routing configuration as new installation authority. Only reviewed entry
/// roles and the exact existing binding may cross into the new view.
pub fn reapply_on_view(
    live: &ParsedAsar,
    view: &ParsedAsar,
    launcher: Option<&Path>,
) -> Result<AsarPatchSpec, SidebarError> {
    // Replaying a legacy binding would copy unversioned edits into the
    // next archive. Only an explicit policy can replace it on verified stock.
    if needs_sidebar_stock_restore(live)? {
        return Err(SidebarError::LegacySidebarRequiresRemoval);
    }
    if !probe_archive(live, None, None)?.installed {
        return Err(SidebarError::InvalidLayout);
    }
    let previous = inspect_sidebar_layout_in_parsed(live)?;
    let target = inspect_sidebar_layout_in_parsed(view)?;
    if previous.main_chunk != target.main_chunk || previous.version != target.version {
        return Err(SidebarError::InvalidLayout);
    }
    let main = live.read_entry_utf8(&previous.main_chunk)?;
    let binding = connection_prefix(&previous);
    let (raw, args) = installed_binding(&main, &binding)?;
    let flags: InstalledFlags = serde_json::from_str(raw)?;
    let mut next = replace_anchor(
        &view.read_entry_utf8(&target.main_chunk)?,
        &target.connection_anchor,
        &format!(
            "{}{args}){CCA_CODEX_PORTAL_END}",
            connection_prefix(&target)
        ),
    )?;
    if let Some(menu) = target.windows_menu.as_ref().filter(|_| flags.windows_menu) {
        next = replace_anchor(&next, &menu.call_anchor, &menu_replacement(menu))?;
    }
    let mut spec = AsarPatchSpec::for_archive(view);
    spec.replace(&target.main_chunk, next.into_bytes());
    let original = crate::preload::Preload::resolve(live).ok_or(SidebarError::InvalidLayout)?;
    let entry = crate::preload::Preload::resolve(view).ok_or(SidebarError::InvalidLayout)?;
    if original.path != entry.path || original.esm != entry.esm {
        return Err(SidebarError::InvalidLayout);
    }
    let active = live.read_entry_utf8(entry.path)?;
    let block = extract_preload_sentinel_block(&active)?.ok_or(SidebarError::InvalidLayout)?;
    let mut preload = strip_codex_portal_preload_sentinels(&view.read_entry_utf8(entry.path)?)?;
    preload.push_str(&block);
    spec.replace(entry.path, preload.into_bytes());
    for path in CODEX_SIDEBAR_OWNED_ENTRIES {
        if live.entry(path).is_some() {
            let bytes = if *path == MARKER {
                // Repacking is a new write. Carry the verified binding,
                // using the current schema even when the source was v3.
                let mut marker = read_install_marker(live)?.ok_or(SidebarError::InvalidLayout)?;
                marker.schema_version = 1;
                serde_json::to_vec(&marker)?
            } else {
                live.read_entry_bytes(path)?
            };
            if *path == ROUTE_ADDON && (flags.route_switch.is_some() || !bytes.is_empty()) {
                verify_route_addon(launcher, &bytes)?;
            }
            put_entry(view, &mut spec, path, bytes);
        }
    }
    plan_model_host(view, &mut spec, flags.wants_host())?;
    Ok(spec)
}

/// Strip ONLY the Codex account sidebar sentinels and neutralize injected sidebar entries while
/// preserving any coexisting localization edits inside `app.asar`.
pub fn plan_account_sidebar_strip(archive: &Path) -> Result<AsarPatchSpec, SidebarError> {
    let parsed = open_header(archive)?;
    let Some(marker) = read_install_marker(&parsed)? else {
        return Err(SidebarError::InvalidLayout);
    };
    if marker.kind()? != MarkerKind::Reversible {
        return Err(SidebarError::InvalidLayout);
    }
    let main_chunk = marker.main_chunk.ok_or(SidebarError::InvalidLayout)?;
    let raw_main = parsed.read_entry_utf8(&main_chunk)?;
    let clean_main = strip_codex_portal_inline_sentinels(&raw_main)?;
    let entry = crate::preload::Preload::resolve(&parsed).ok_or(SidebarError::InvalidLayout)?;
    let raw_preload = parsed.read_entry_utf8(entry.path)?;
    let clean_preload = strip_codex_portal_preload_sentinels(&raw_preload)?;

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    if clean_main != raw_main {
        spec.replace(&main_chunk, clean_main.into_bytes());
    }
    if clean_preload != raw_preload {
        spec.replace(entry.path, clean_preload.into_bytes());
    }
    spec.replace(MODULE, STUB_CJS_MODULE.to_vec());
    plan_model_host(&parsed, &mut spec, false)?;
    if parsed.entry(ROUTE_MODULE).is_some() {
        spec.replace(ROUTE_MODULE, STUB_CJS_MODULE.to_vec());
    }
    if parsed.entry(ROUTE_ADDON).is_some() {
        spec.replace(ROUTE_ADDON, Vec::new());
    }
    spec.replace(
        MARKER,
        serde_json::to_vec(&InstallMarker {
            schema_version: 1,
            version: None,
            main_chunk: None,
            removed: Some(true),
        })?,
    );
    Ok(spec)
}

fn extract_preload_sentinel_block(live_preload: &str) -> Result<Option<String>, SidebarError> {
    let Some(start) = live_preload.find(CCA_CODEX_PORTAL_BEGIN) else {
        return Ok(None);
    };
    let Some(end) = live_preload.find(CCA_CODEX_PORTAL_END) else {
        return Err(SidebarError::InvalidLayout);
    };
    if start >= end {
        return Err(SidebarError::InvalidLayout);
    }
    let prefix_start = if start > 0 && live_preload.as_bytes()[start - 1] == b'\n' {
        start - 1
    } else {
        start
    };
    let mut suffix_end = end + CCA_CODEX_PORTAL_END.len();
    if live_preload.as_bytes().get(suffix_end) == Some(&b'\n') {
        suffix_end += 1;
    }
    Ok(Some(live_preload[prefix_start..suffix_end].to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_host_is_local_unambiguous_and_reversible() {
        let factory =
            "let h=new A(this.lease,e,d,a,(e,t,r,n)=>this.#ec(i.windowMessage(e,t,r,n)),l),p=1;";
        let source =
            format!("this.clientRequestQueue=q;this.threadStartPreparation.prepare(e);{factory}");
        let patched = model_host_patch(&source).unwrap();
        assert!(patched.contains(r#"if(d.hostId==="local")require("./cca-account-portal.cjs").installModelHost(h.connection,i)"#));
        assert_eq!(
            strip_codex_portal_inline_sentinels(&patched).unwrap(),
            source
        );
        assert!(model_host_patch(&source.replace("prepare(", "changed(")).is_none());
        assert!(model_host_patch(&format!("{source}{factory}")).is_none());
        assert!(model_host_patch(factory).is_none());
        assert!(model_host_patch(&source.replace("let h=", "let h\n = /* host */ ")).is_some());
        assert!(model_host_patch(&source.replace("this.lease", "this . lease")).is_some());
        assert!(model_host_patch(&format!("/*{source}*/")).is_none());
        assert!(model_host_patch(&format!("const s = '{source}';")).is_none());
        assert!(model_host_patch(&source.replace(factory, &format!("/*{factory}*/"))).is_none());
        assert!(model_host_patch(&format!("const ccaModelHost=1;{source}")).is_none());
        assert_eq!(model_host_source(&patched, true).unwrap(), patched);
        assert_eq!(model_host_source(&patched, false).unwrap(), source);
        let changed = patched.replace("prepare(", "changed(");
        assert_eq!(
            model_host_source(&changed, true).unwrap(),
            source.replace("prepare(", "changed(")
        );
    }

    #[test]
    fn legacy_plan_requires_the_exact_original_triplet_before_accepting_a_new_layer() {
        use asar_core::fixture::AsarFixtureBuilder;
        use std::io::Write;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        for (index, build) in BUILDS.iter().enumerate() {
            let path = std::env::temp_dir().join(format!(
                "cca-sidebar-r5-{}-{unique}-{index}.asar",
                std::process::id()
            ));
            let mut fixture = AsarFixtureBuilder::new();
            let marker = if index == 0 {
                serde_json::json!({"schemaVersion":1})
            } else {
                serde_json::json!({"schemaVersion":2,"version":build.version})
            };
            fixture
                .add_text(MARKER, marker.to_string())
                .add_text(MODULE, "legacy")
                .add_text(PRELOAD, "legacy");
            fs::File::create_new(&path)
                .unwrap()
                .write_all(&fixture.build_bytes().unwrap().0)
                .unwrap();
            let legacy = open_header(&path).unwrap();
            assert!(needs_sidebar_stock_restore(&legacy).unwrap());
            assert!(matches!(
                reapply_on_view(&legacy, &legacy, None),
                Err(SidebarError::LegacySidebarRequiresRemoval)
            ));
            assert_eq!(
                verified_plan_version(
                    &path,
                    build.archive_sha256,
                    build.launcher_sha256,
                    build.webview_sha256
                )
                .unwrap()
                .as_deref(),
                Some(build.version)
            );
            assert!(verified_plan_version(
                &path,
                "changed",
                build.launcher_sha256,
                build.webview_sha256
            )
            .is_err());
            assert!(verified_plan_version(
                &path,
                build.archive_sha256,
                "changed",
                build.webview_sha256
            )
            .is_err());
            assert!(verified_plan_version(
                &path,
                build.archive_sha256,
                build.launcher_sha256,
                Some("changed")
            )
            .is_err());
            drop(legacy);
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn reversible_markers_strip_to_v1_without_mutating_the_source() {
        use asar_core::fixture::AsarFixtureBuilder;
        use std::io::Write;

        for (index, schema) in [1, 3].into_iter().enumerate() {
            let path = std::env::temp_dir().join(format!(
                "cca-sidebar-strip-{}-{}-{index}.asar",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
            ));
            let chunk = ".vite/build/desktop-main.js";
            let marker = serde_json::json!({
                "schemaVersion":schema, "version":"26.1218.42203", "mainChunk":chunk
            });
            let bytes = AsarFixtureBuilder::new()
                .add_text(chunk, "module.exports={};")
                .add_text(MARKER, marker.to_string())
                .add_text(MODULE, "module.exports={install(){}};")
                .add_text(PRELOAD, "void 0;")
                .build_bytes()
                .unwrap()
                .0;
            fs::File::create_new(&path)
                .unwrap()
                .write_all(&bytes)
                .unwrap();
            let plan = plan_account_sidebar_strip(&path).unwrap();
            let removed = plan.replacements[MARKER].read_bytes().unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&removed).unwrap(),
                serde_json::json!({"schemaVersion":1,"removed":true})
            );
            let original = open_header(&path).unwrap();
            let stripped = asar_core::AsarOverlay::new(original).apply(plan).unwrap();
            assert!(!has_account_sidebar_in_parsed(stripped.view()).unwrap());
            assert!(!needs_sidebar_stock_restore(stripped.view()).unwrap());
            assert_eq!(fs::read(&path).unwrap(), bytes);
            drop(stripped);
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn incomplete_or_wrong_schema_markers_fail_closed() {
        use asar_core::fixture::AsarFixtureBuilder;
        use std::io::Write;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        for (index, marker) in [
            serde_json::json!({"schemaVersion":1,"mainChunk":".vite/build/main.js"}),
            serde_json::json!({"schemaVersion":1,"version":"26.1123.13983.0"}),
            serde_json::json!({"schemaVersion":2,"version":"26.1123.13983.0","mainChunk":".vite/build/main.js"}),
            serde_json::json!({"schemaVersion":3,"version":"26.1123.13983.0"}),
            serde_json::json!({"schemaVersion":4,"version":"26.1123.13983.0","mainChunk":".vite/build/main.js"}),
        ]
        .into_iter()
        .enumerate()
        {
            let path = std::env::temp_dir().join(format!(
                "cca-sidebar-v1-{}-{unique}-{index}.asar",
                std::process::id()
            ));
            let mut fixture = AsarFixtureBuilder::new();
            fixture
                .add_text(".vite/build/main.js", "module.exports={};")
                .add_text(MARKER, marker.to_string())
                .add_text(MODULE, "module.exports={};")
                .add_text(PRELOAD, "module.exports={};");
            fs::File::create_new(&path)
                .unwrap()
                .write_all(&fixture.build_bytes().unwrap().0)
                .unwrap();
            let parsed = open_header(&path).unwrap();
            assert!(installed_sidebar_info(&path, None).is_err());
            assert!(needs_sidebar_stock_restore(&parsed).is_err());
            assert!(has_account_sidebar_in_parsed(&parsed).is_err());
            assert!(reapply_on_view(&parsed, &parsed, None).is_err());
            drop(parsed);
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn stock_sidebar_gate_binds_archive_launcher_and_renderer_to_the_same_build() {
        let [first, split] = &BUILDS;
        let select = |main: &SidebarBuild, launcher: &SidebarBuild, webview: &SidebarBuild| {
            stock_sidebar_build(
                main.archive_sha256,
                launcher.launcher_sha256,
                webview.webview_sha256,
            )
            .map(|build| build.version)
        };
        assert_eq!(select(first, first, first).unwrap(), "26.1120.6357.0");
        assert_eq!(select(split, split, split).unwrap(), "26.1123.13983.0");
        for (main, exe, webview) in [
            (first, first, split),
            (first, split, first),
            (first, split, split),
            (split, first, first),
            (split, first, split),
            (split, split, first),
        ] {
            assert!(matches!(
                select(main, exe, webview),
                Err(SidebarError::UnsupportedBuild)
            ));
        }
        assert!(
            stock_sidebar_build(split.archive_sha256, split.launcher_sha256, Some("changed"))
                .is_err()
        );
        assert!(
            stock_sidebar_build("new-release", split.launcher_sha256, split.webview_sha256)
                .is_err()
        );
    }

    #[test]
    fn installed_sidebar_marker_uses_its_original_renderer_and_reads_legacy_installs() {
        let [legacy, split] = &BUILDS;
        let v1 = br#"{"schemaVersion":1}"#;
        let v2 = br#"{"schemaVersion":2,"version":"26.1123.13983.0"}"#;
        assert_eq!(marker_build(v1, None).unwrap().version, legacy.version);
        assert_eq!(
            marker_build(v2, split.webview_sha256).unwrap().version,
            split.version
        );
        assert!(marker_build(v1, split.webview_sha256).is_err());
        assert!(marker_build(v2, None).is_err());
        assert!(marker_build(br#"{"schemaVersion":2}"#, split.webview_sha256).is_err());
        assert!(marker_build(
            br#"{"schemaVersion":2,"version":"99.1"}"#,
            split.webview_sha256
        )
        .is_err());
    }

    #[test]
    fn patch_anchors_require_a_unique_match() {
        assert_eq!(
            replace_anchor("a,b,c", "b", "portal").unwrap(),
            "a,portal,c"
        );
        assert!(replace_anchor("a,c", "b", "portal").is_err());
        assert!(replace_anchor("a,b,b,c", "b", "portal").is_err());
    }

    #[test]
    fn native_menu_is_opted_in_and_bound_to_the_install_review() {
        let policy = AccountSidebarPolicy::fixture(61913).unwrap();
        assert!(!policy.windows_menu);
        let original = policy.signature().unwrap();
        let policy = policy.with_windows_menu();
        assert!(policy.windows_menu);
        assert_ne!(policy.signature().unwrap(), original);
    }

    #[test]
    fn model_auth_is_signed_and_omission_preserves_the_legacy_signature() {
        let policy =
            AccountSidebarPolicy::validation_only("https://api.example.test/v1/models", 18)
                .unwrap();
        let legacy = policy.signature().unwrap();
        let configured = policy
            .clone()
            .with_validation_protocol(Some("anthropic".into()))
            .unwrap();
        assert_eq!(
            serde_json::to_value(&configured).unwrap()["validationProtocol"],
            "anthropic"
        );
        assert_ne!(configured.signature().unwrap(), legacy);
        let reset = configured.with_validation_protocol(None).unwrap();
        assert_eq!(reset.signature().unwrap(), legacy);
        assert!(policy
            .with_validation_protocol(Some("unknown".into()))
            .is_err());
    }

    #[test]
    fn validation_only_scope_has_no_balance_endpoint_or_authorization() {
        let validation = "https://api.example.test/v1/models";
        let policy = AccountSidebarPolicy::validation_only(validation, 18).unwrap();
        assert_eq!(policy.origin(), "https://api.example.test");
        assert_eq!(policy.separate_balance_origin(), None);
        assert_eq!(
            serde_json::to_value(&policy).unwrap(),
            serde_json::json!({"fixture":false,"validation":validation,"validationCooldownMs":18_000})
        );
        let with_balance = AccountSidebarPolicy::configured(
            "https://api.example.test/balance",
            validation,
            60,
            18,
        )
        .unwrap();
        assert_ne!(
            with_balance.signature().unwrap(),
            policy.signature().unwrap()
        );
        assert!(AccountSidebarPolicy::validation_only(validation, 0).is_err());
        assert!(
            AccountSidebarPolicy::validation_only("http://127.0.0.1:61913/models", 18).is_err()
        );
    }

    #[test]
    fn balance_helper_is_checked_for_review_but_never_embedded_in_fixtures() {
        let validation = "https://api.example.test/models";
        let policy = AccountSidebarPolicy::configured(
            "https://api.example.test/balance",
            validation,
            60,
            18,
        )
        .unwrap();
        let helper = Some((
            format!("C:/工作台 目录/portal-{}.node", "a".repeat(64)),
            "a".repeat(64),
        ));
        let pinned = policy.clone().with_balance_helper(helper.clone());
        assert_ne!(pinned.signature().unwrap(), policy.signature().unwrap());
        for (exe, digest) in [
            ("manager.exe", "a".repeat(64)),
            ("C:/fixture/manager.cmd", "a".repeat(64)),
            ("C:/manager.exe", "A".repeat(64)),
            ("C:/manager.exe", "a".repeat(63)),
            ("C:/fixture/\nmanager.exe", "a".repeat(64)),
        ] {
            let invalid = policy
                .clone()
                .with_balance_helper(Some((exe.into(), digest)));
            assert!(matches!(
                invalid.signature(),
                Err(SidebarError::BalanceHelper)
            ));
        }
        for isolated in [
            AccountSidebarPolicy::fixture(61913).unwrap(),
            AccountSidebarPolicy::validation_only(validation, 60).unwrap(),
        ] {
            assert!(isolated
                .with_balance_helper(helper.clone())
                .balance_helper
                .is_none());
        }
    }

    #[test]
    fn web_actions_bind_the_install_review_to_public_https_destinations() {
        let base = AccountSidebarPolicy::fixture(61913).unwrap();
        let configured = base
            .clone()
            .with_web_actions([
                (
                    "balance",
                    "查看余额",
                    "https://account.example.test/balance",
                ),
                ("homepage", "访问官网", "https://account.example.test/"),
                ("website", "品牌官网", "https://brand.example.test/"),
            ])
            .unwrap();
        assert_ne!(configured.signature().unwrap(), base.signature().unwrap());
        assert_eq!(
            configured.web_actions[1].url,
            "https://account.example.test/"
        );
        for invalid in [
            ("other", "查看余额", "https://account.example.test/balance"),
            ("balance", "查看余额", "file:///example"),
            (
                "homepage",
                "访问官网",
                "https://account.example.test/?identity=fixture",
            ),
            ("keys", "API 密钥", "https://account.local/"),
        ] {
            assert!(matches!(
                base.clone().with_web_actions([invalid]),
                Err(SidebarError::WebAction)
            ));
        }
    }

    #[test]
    fn dynamic_anchors_discover_26_1209_and_legacy_layouts_without_pinned_hashes() {
        let sample_261209 = r#"
            this.appServerConnectionRegistry.addConnection(t,this.createAndRegisterRemoteConnection(e));
            this.appServerConnectionRegistry.addConnection(e,r);
            this.executionHostRegistry.add("local",F),this.appServerConnectionRegistry=new tk.Qjw,this.appServerConnectionRegistry.addConnection("local",R),this.cumberbatchController=new ei0();
            this.appServerConnectionRegistry.addConnection(this.durableThreadHostConfig.id,e);
            const popup=tm.Menu.buildFromTemplate(p);
            let e6=tm.Menu.buildFromTemplate(e5),e8=e6.getMenuItemById(tf.JzA.edit)?.submenu;
        "#;
        let modern = parse_sidebar_anchors(sample_261209)
            .unwrap()
            .expect("26.1209 local connection anchor");
        assert_eq!(
            modern.connection_anchor,
            r#"this.appServerConnectionRegistry.addConnection("local",R)"#
        );
        assert_eq!(modern.local_host_expr, r#""local""#);

        let wm = modern.windows_menu.expect("26.1209 windows menu anchor");
        assert_eq!(wm.call_anchor, "e6=tm.Menu.buildFromTemplate(e5)");
        assert_eq!(wm.call_prefix, "e6=tm.Menu.buildFromTemplate(");
        assert_eq!(wm.template_var, "e5");
        assert_eq!(wm.menu_ids_expr, "tf.JzA");

        let legacy_261123 = r#"
            this.appServerConnectionRegistry.addConnection(oC.n,C);
            eZ=th.Menu.buildFromTemplate(eQ),e1=eZ.getMenuItemById(tm.JzA.edit)?.submenu;
        "#;
        let legacy = parse_sidebar_anchors(legacy_261123)
            .unwrap()
            .expect("legacy connection anchor");
        assert_eq!(
            legacy.connection_anchor,
            "this.appServerConnectionRegistry.addConnection(oC.n,C)"
        );
        assert_eq!(legacy.local_host_expr, "oC.n");
        let legacy_wm = legacy.windows_menu.expect("legacy menu anchor");
        assert_eq!(legacy_wm.template_var, "eQ");
        assert_eq!(legacy_wm.menu_ids_expr, "tm.JzA");
    }

    #[test]
    fn discover_static_anchors_across_formatting_and_ignore_non_code() {
        let connection =
            "this .appServerConnectionRegistry /* 客户端 */ .addConnection( 'local', R )";
        let main = format!(
            "{connection}; let menu = e.Menu.buildFromTemplate( items ), edit = menu.getMenuItemById( names.ids.edit ).submenu;"
        );
        let found = parse_sidebar_anchors(&main).unwrap().unwrap();
        assert_eq!(found.connection_anchor, connection);
        assert_eq!(found.local_host_expr, "'local'");
        let menu = found.windows_menu.unwrap();
        assert_eq!(menu.template_var, " items ");
        assert_eq!(menu.menu_ids_expr, "names.ids");
        for decoy in [
            format!("// {connection}"),
            format!("const label = \"{connection}\";"),
            connection.replace("'local'", "getHost()"),
            connection.replace("R )", "createClient() )"),
        ] {
            assert!(parse_sidebar_anchors(&decoy).unwrap().is_none());
        }
        for unsafe_source in [
            format!("if (ready) {connection};"),
            format!("send(first, {connection}, last);"),
            format!("const a = [first, {connection}, last];"),
            format!("// {connection}\n{main}"),
            format!("{main}\n{connection};"),
            format!("{main}\nlet broken = ;"),
        ] {
            assert!(parse_sidebar_anchors(&unsafe_source).is_err());
        }
    }

    #[test]
    fn agy_review_esm_bootstrap_rejects_unbound_cjs_injections() {
        for path in [".vite/build/bootstrap.js", ".vite/build/bootstrap.mjs"] {
            let archive = asar_core::fixture::AsarFixtureBuilder::new()
                .add_text("package.json", r#"{"version":"31.0.0","type":"module"}"#)
                .add_text(
                    path,
                    r#"this.appServerConnectionRegistry.addConnection("local",R);"#,
                )
                .add_text(PRELOAD, "export const ready=true;")
                .build_bytes()
                .unwrap()
                .0;
            let stock = asar_core::parse_asar_bytes(archive).unwrap();
            let policy = AccountSidebarPolicy::fixture(29311).unwrap();
            let assets = AccountSidebarAssets {
                main: b"module.exports={};",
                preload: include_bytes!("account_portal/preload.js"),
                route_switch: None,
            };
            assert!(
                plan_on_view(&stock, &policy, assets, None, None).is_err(),
                "{path}"
            );
        }
    }

    #[test]
    fn esm_sidebar_preload_survives_reapply_and_strips_to_exact_stock() {
        use asar_core::{fixture::AsarFixtureBuilder, AsarOverlay};
        for path in [".vite/build/preload.mjs", PRELOAD] {
            let src = "export const ready=true;\n//# sourceMappingURL=bootstrap.map";
            let bytes = AsarFixtureBuilder::new()
                .add_text("package.json", r#"{"version":"29.4.8","type":"module"}"#)
                .add_text(
                    ".vite/build/bootstrap.cjs",
                    r#"this.appServerConnectionRegistry.addConnection("local",R);"#,
                )
                .add_text(path, src)
                .build_bytes()
                .unwrap()
                .0;
            let stock = asar_core::parse_asar_bytes(bytes.clone()).unwrap();
            let policy = AccountSidebarPolicy::configured(
                "https://unit.example/balance",
                "https://unit.example/models",
                60,
                10,
            )
            .unwrap();
            let assets = AccountSidebarAssets {
                main: b"module.exports={install(){}};",
                preload: include_bytes!("account_portal/preload.js"),
                route_switch: None,
            };
            let plan = plan_on_view(&stock, &policy, assets, None, None).unwrap();
            let patched = String::from_utf8(plan.replacements[path].read_bytes().unwrap()).unwrap();
            assert!(!patched.contains("require(\"electron\")"));
            assert!(patched.contains(" from \"electron\""));
            assert_eq!(strip_codex_portal_preload_sentinels(&patched).unwrap(), src);
            let installed = AsarOverlay::new(stock).apply(plan).unwrap();
            assert_eq!(
                probe_archive(installed.view(), Some(assets), Some(&policy)).unwrap(),
                PluginProbe {
                    installed: true,
                    outdated: false
                }
            );
            let clean = asar_core::parse_asar_bytes(bytes).unwrap();
            let again = reapply_on_view(installed.view(), &clean, None).unwrap();
            assert_eq!(
                again.replacements[path].read_bytes().unwrap(),
                patched.as_bytes()
            );
            let current = installed.view().read_entry_bytes(MARKER).unwrap();
            let mut old: InstallMarker = serde_json::from_slice(&current).unwrap();
            assert_eq!(old.schema_version, 1);
            old.schema_version = 3;
            let mut previous = AsarPatchSpec::for_archive(installed.view());
            previous.replace(MARKER, serde_json::to_vec(&old).unwrap());
            let prior = installed.apply(previous).unwrap();
            assert!(
                probe_archive(prior.view(), Some(assets), Some(&policy))
                    .unwrap()
                    .installed
            );
            let upgraded = reapply_on_view(prior.view(), &clean, None).unwrap();
            let migrated = AsarOverlay::new(clean).apply(upgraded).unwrap();
            assert_eq!(migrated.view().read_entry_bytes(MARKER).unwrap(), current);
            assert_eq!(
                migrated.view().read_entry_bytes(path).unwrap(),
                patched.as_bytes()
            );
            assert_eq!(
                read_install_marker(prior.view())
                    .unwrap()
                    .unwrap()
                    .schema_version,
                3
            );
        }
    }

    #[test]
    fn probe_distinguishes_stock_current_stale_and_partial_installs() {
        use asar_core::fixture::AsarFixtureBuilder;
        const CHUNK: &str = ".vite/build/bootstrap-new.cjs";
        let with_host = |main: &str, preload: &str, installed: bool, host: Option<&str>| {
            let mut b = AsarFixtureBuilder::new();
            b.add_text(CHUNK, main).add_text(PRELOAD, preload);
            if let Some(src) = host {
                b.add_text(APP_SERVER_HOST, src);
            }
            if installed {
                let marker = serde_json::json!({
                    "schemaVersion": 3,
                    "version": "26.9999",
                    "mainChunk": CHUNK,
                });
                b.add_text(MODULE, "module.exports={install(){}};")
                    .add_text(MARKER, marker.to_string());
            }
            asar_core::parse_asar_bytes(b.build_bytes().unwrap().0).unwrap()
        };
        let archive =
            |main: &str, preload: &str, installed| with_host(main, preload, installed, None);
        let assets = AccountSidebarAssets {
            main: b"module.exports={install(){}};",
            preload: b"const routeSwitchEnabled = false;",
            route_switch: None,
        };
        let connection = r#"this.appServerConnectionRegistry.addConnection("local",R)"#;
        let stock = archive(&format!("{connection};"), "void 0;", false);
        assert_eq!(
            probe_archive(&stock, None, None).unwrap(),
            PluginProbe::default()
        );

        let policy = AccountSidebarPolicy::configured(
            "https://unit.example/balance",
            "https://unit.example/models",
            60,
            10,
        )
        .unwrap()
        .with_windows_menu()
        .with_balance_helper(Some((
            format!("C:/fixture/portal-{}.node", "a".repeat(64)),
            "a".repeat(64),
        )));
        let raw = serde_json::to_string(&policy).unwrap();
        let main = format!(
            r#"{connection}{CCA_CODEX_PORTAL_BEGIN},require("./cca-account-portal.cjs").install(()=>this.appServerConnectionRegistry.getMaybeConnection("local"),{raw}){CCA_CODEX_PORTAL_END};"#
        );
        let block = format!(
            "void 0;{}",
            preload_block(assets, true, false, &[]).unwrap()
        );
        let installed = archive(&main, &block, true);
        let managed = policy.clone().with_gateway_policy(true, false);
        let managed_json = serde_json::to_string(&managed).unwrap();
        let factory = "this.clientRequestQueue=q;this.threadStartPreparation.prepare(e);let h=new A(this.lease,e,d,a,(e,t,r,n)=>this.#ec(i.windowMessage(e,t,r,n)),l),p=1;";
        let mut enabled = managed.clone();
        enabled.validation = "https://unit.example/v1/models".into();
        let script = main.replace(
            &raw,
            &format!("{}{SETTINGS_ARG}", serde_json::to_string(&enabled).unwrap()),
        );
        for (host, stale) in [
            (factory, true),
            (&model_host_patch(factory).unwrap(), false),
            ("newHost();", false),
        ] {
            let probe = probe_archive(
                &with_host(&script, &block, true, Some(host)),
                Some(assets),
                Some(&enabled),
            )
            .unwrap();
            assert_eq!(
                probe,
                PluginProbe {
                    installed: true,
                    outdated: stale
                }
            );
        }
        for arg in ["", SETTINGS_ARG] {
            let script = main.replace(&raw, &format!("{managed_json}{arg}"));
            let result = probe_archive(
                &archive(&script, &block, true),
                Some(assets),
                Some(&managed),
            )
            .unwrap();
            assert!(result.installed);
            assert_eq!(result.outdated, arg.is_empty());
        }
        assert_eq!(
            probe_archive(&installed, Some(assets), Some(&policy)).unwrap(),
            PluginProbe {
                installed: true,
                outdated: false
            }
        );
        assert!(
            !probe_archive(&installed, Some(assets), None)
                .unwrap()
                .outdated
        );
        for (exe, digest) in [
            (
                format!("C:/other/portal-{}.node", "a".repeat(64)),
                "a".repeat(64),
            ),
            (
                format!("C:/fixture/portal-{}.node", "b".repeat(64)),
                "b".repeat(64),
            ),
        ] {
            let wanted = policy.clone().with_balance_helper(Some((exe, digest)));
            assert!(
                probe_archive(&installed, Some(assets), Some(&wanted))
                    .unwrap()
                    .outdated
            );
        }
        let update = AccountSidebarAssets {
            main: b"updated",
            ..assets
        };
        assert!(
            probe_archive(&installed, Some(update), Some(&policy))
                .unwrap()
                .outdated
        );
        assert!(probe_archive(&archive(&main, &block, false), None, None).is_err());
        assert!(probe_archive(&archive(&main, "void 0;", true), None, None).is_err());
        assert!(probe_archive(
            &archive(&main.replace("getMaybeConnection", "unknown"), &block, true),
            None,
            None
        )
        .is_err());
    }

    #[test]
    fn sentinel_wrap_and_strip_roundtrip_restores_exact_original_source() {
        let orig_main = r#"a(),this.appServerConnectionRegistry=new tk.Qjw,this.appServerConnectionRegistry.addConnection("local",R),e6=tm.Menu.buildFromTemplate(e5),e8=e6.getMenuItemById(tf.JzA.edit)?.submenu;"#;
        let patched_main = format!(
            r#"a(),this.appServerConnectionRegistry=new tk.Qjw,this.appServerConnectionRegistry.addConnection("local",R){CCA_CODEX_PORTAL_BEGIN},require("./cca-account-portal.cjs").install(()=>this.appServerConnectionRegistry.getMaybeConnection("local"),{{"fixture":true}}){CCA_CODEX_PORTAL_END},e6=tm.Menu.buildFromTemplate({CCA_CODEX_PORTAL_BEGIN}require("./cca-account-portal.cjs").withWindowsMenu({CCA_CODEX_PORTAL_ORIG_BEGIN}e5{CCA_CODEX_PORTAL_ORIG_END},tf.JzA.view){CCA_CODEX_PORTAL_END}),e8=e6.getMenuItemById(tf.JzA.edit)?.submenu;"#
        );
        assert_eq!(
            strip_codex_portal_inline_sentinels(&patched_main).unwrap(),
            orig_main
        );

        let orig_preload = "(()=>{module.exports={}})();\n//# sourceMappingURL=preload.js.map";
        let patched_preload = format!(
            "{orig_preload}\n{CCA_CODEX_PORTAL_BEGIN}\n;(() => {{}})();\n{CCA_CODEX_PORTAL_END}\n"
        );
        assert_eq!(
            strip_codex_portal_preload_sentinels(&patched_preload).unwrap(),
            orig_preload
        );
    }

    #[test]
    fn ambiguous_or_corrupted_sentinels_fail_closed() {
        let dup_conn = r#"
            this.appServerConnectionRegistry.addConnection("local",R);
            this.appServerConnectionRegistry.addConnection("local",S);
        "#;
        assert!(matches!(
            parse_sidebar_anchors(dup_conn),
            Err(SidebarError::InvalidLayout)
        ));
        assert!(matches!(
            strip_codex_portal_inline_sentinels("foo /* CCA_CODEX_PORTAL_BEGIN */ bar"),
            Err(SidebarError::InvalidLayout)
        ));
        assert!(matches!(
            strip_codex_portal_inline_sentinels("foo /* CCA_CODEX_PORTAL_END */ bar"),
            Err(SidebarError::InvalidLayout)
        ));
    }
}
