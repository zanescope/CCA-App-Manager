//! Version-pinned plan for the in-process Windows Codex account sidebar.
//! SPDX-License-Identifier: AGPL-3.0-only

use asar_core::{
    integrity::read_embedded_asar_hash_file, open_header, AsarPatchSpec, ParsedAsar,
    ReplacementSink,
};
use serde::Serialize;
use std::{fs, io::ErrorKind, path::Path};
use url::{Host, Url};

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
const ROUTE_MODULE: &str = ".vite/build/cca-route-switch.cjs";
const ROUTE_ADDON: &str = ".vite/build/cca-route-switch.node";
const MARKER: &str = ".vite/build/cca-account-portal-install-v1.json";
const ROUTE_DISABLED: &str = "const routeSwitchEnabled = false;";
const WINDOWS_ENTRYPOINTS_DISABLED: &str = "const windowsEntrypoints = false;";
const EMPTY_WEB_ACTIONS: &str = "const webActions = [];";
const BALANCE_ENABLED: &str = "const balanceEnabled = true;";
const STUB_CJS_MODULE: &[u8] = b"\"use strict\";\nmodule.exports = {};\n";
const PORTAL_WIDGET_JS: &str = include_str!("../../shared/portal-widget.js");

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
    #[serde(skip_serializing_if = "Option::is_none")]
    balance: Option<String>,
    validation: String,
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

#[derive(Clone, Debug, Serialize)]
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
    #[error("此 Codex 文件组合与受支持的 Windows 原版摘要不符。")]
    UnsupportedBuild,
    #[error("Codex 原侧栏注入位置或启动器完整性摘要与受支持的布局不符。")]
    InvalidLayout,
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
            balance: balance.as_ref().map(|(url, _)| url.to_string()),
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
            balance: Some(format!("http://127.0.0.1:{port}/balance")),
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

    pub fn signature(&self) -> Result<String, SidebarError> {
        Ok(asar_core::sha256_hex(&serde_json::to_vec(self)?))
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
            if !matches!(id, "homepage" | "balance" | "recharge" | "usage" | "keys")
                || allowed.iter().any(|action| action.id == id)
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
        if name.is_empty()
            || name.len() > 128
            || name.chars().any(char::is_control)
            || name.contains(CCA_CODEX_PORTAL_BEGIN)
            || name.contains(CCA_CODEX_PORTAL_END)
        {
            return Err(SidebarError::WebAction);
        }
        let icon = match badge_icon_data_url.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let valid = raw.starts_with("data:image/svg+xml;base64,")
                    || raw.starts_with("data:image/png;base64,");
                if !valid
                    || raw.len() > 700_000
                    || raw.chars().any(char::is_control)
                    || raw.contains(CCA_CODEX_PORTAL_BEGIN)
                    || raw.contains(CCA_CODEX_PORTAL_END)
                {
                    return Err(SidebarError::WebAction);
                }
                Some(raw.to_owned())
            }
            None => None,
        };
        let accent = match theme_accent.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                if raw.len() != 7
                    || !raw.starts_with('#')
                    || !raw[1..].bytes().all(|b| b.is_ascii_hexdigit())
                {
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
        Ok(meta) if meta.is_file() && !fs_guard::metadata_is_link(&meta) => {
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

fn read_install_marker(parsed: &ParsedAsar) -> Result<Option<InstallMarker>, SidebarError> {
    let Some(marker) = parsed.entry(MARKER) else {
        return Ok(None);
    };
    if parsed.entry(MODULE).is_none() {
        return Ok(None);
    }
    if marker.size > 512 || marker.unpacked || marker.is_symlink {
        return Err(SidebarError::InvalidLayout);
    }
    let decoded: InstallMarker = serde_json::from_slice(&parsed.read_entry_bytes(MARKER)?)?;
    Ok(Some(decoded))
}

pub fn has_account_sidebar_in_parsed(parsed: &ParsedAsar) -> Result<bool, SidebarError> {
    let Some(marker) = read_install_marker(parsed)? else {
        return Ok(false);
    };
    Ok(marker.removed != Some(true))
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
    let version = match (marker.schema_version, marker.version.as_deref()) {
        (1, None) => LEGACY_VERSION,
        (2, Some(version)) => version,
        _ => return Err(SidebarError::InvalidLayout),
    };
    BUILDS
        .iter()
        .find(|build| build.version == version && build.webview_sha256 == webview)
        .ok_or(SidebarError::UnsupportedBuild)
}

/// Fast check for whether the Codex in-process account sidebar marker is currently active.
pub fn has_installed_sidebar_marker(archive: &Path) -> bool {
    let Ok(parsed) = open_header(archive) else {
        return false;
    };
    has_account_sidebar_in_parsed(&parsed).unwrap_or(false)
}

pub fn installed_sidebar_build(
    archive: &Path,
    webview: Option<&str>,
) -> Result<Option<&'static SidebarBuild>, SidebarError> {
    let parsed = open_header(archive)?;
    let Some(marker) = parsed.entry(MARKER) else {
        return Ok(None);
    };
    if parsed.entry(MODULE).is_none() {
        return Ok(None);
    }
    if marker.size > 512 || marker.unpacked || marker.is_symlink {
        return Err(SidebarError::InvalidLayout);
    }
    let bytes = parsed.read_entry_bytes(MARKER)?;
    let decoded: InstallMarker = serde_json::from_slice(&bytes)?;
    if decoded.removed == Some(true) {
        return Ok(None);
    }
    marker_build(&bytes, webview).map(Some)
}

pub fn installed_sidebar_info(
    archive: &Path,
    webview: Option<&str>,
) -> Result<Option<InstalledSidebarInfo>, SidebarError> {
    let parsed = open_header(archive)?;
    let Some(marker) = read_install_marker(&parsed)? else {
        return Ok(None);
    };
    if marker.removed == Some(true) {
        return Ok(None);
    }
    match marker.schema_version {
        1 => {
            if marker.version.is_some() || webview.is_some() {
                return Err(SidebarError::InvalidLayout);
            }
            Ok(Some(InstalledSidebarInfo {
                schema_version: 1,
                version: LEGACY_VERSION.to_owned(),
                main_chunk: Some(BUILDS[0].main.to_owned()),
            }))
        }
        2 => {
            let version = marker.version.ok_or(SidebarError::InvalidLayout)?;
            let build = BUILDS
                .iter()
                .find(|build| build.version == version && build.webview_sha256 == webview)
                .ok_or(SidebarError::UnsupportedBuild)?;
            Ok(Some(InstalledSidebarInfo {
                schema_version: 2,
                version: build.version.to_owned(),
                main_chunk: Some(build.main.to_owned()),
            }))
        }
        3 => {
            let version = marker.version.ok_or(SidebarError::InvalidLayout)?;
            let main_chunk = marker.main_chunk.ok_or(SidebarError::InvalidLayout)?;
            if parsed.entry(&main_chunk).is_none() {
                return Err(SidebarError::InvalidLayout);
            }
            Ok(Some(InstalledSidebarInfo {
                schema_version: 3,
                version,
                main_chunk: Some(main_chunk),
            }))
        }
        _ => Err(SidebarError::InvalidLayout),
    }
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

/// Remove all inline `CCA_CODEX_PORTAL_BEGIN..END` sentinel blocks from a main-process chunk,
/// restoring any wrapped `CCA_CODEX_PORTAL_ORIG..ORIG_END` expression byte-for-byte.
pub fn strip_codex_portal_inline_sentinels(source: &str) -> Result<String, SidebarError> {
    let mut out = source.to_owned();
    loop {
        let start = out.find(CCA_CODEX_PORTAL_BEGIN);
        let end = out.find(CCA_CODEX_PORTAL_END);
        match (start, end) {
            (None, None) => {
                if out.contains(CCA_CODEX_PORTAL_ORIG_BEGIN)
                    || out.contains(CCA_CODEX_PORTAL_ORIG_END)
                {
                    return Err(SidebarError::InvalidLayout);
                }
                return Ok(out);
            }
            (Some(s), Some(e)) if s < e => {
                let inner = &out[s + CCA_CODEX_PORTAL_BEGIN.len()..e];
                if inner.contains(CCA_CODEX_PORTAL_BEGIN) {
                    return Err(SidebarError::InvalidLayout);
                }
                let replacement = if inner.contains(CCA_CODEX_PORTAL_ORIG_BEGIN)
                    || inner.contains(CCA_CODEX_PORTAL_ORIG_END)
                {
                    if inner.matches(CCA_CODEX_PORTAL_ORIG_BEGIN).count() != 1
                        || inner.matches(CCA_CODEX_PORTAL_ORIG_END).count() != 1
                    {
                        return Err(SidebarError::InvalidLayout);
                    }
                    let os = inner
                        .find(CCA_CODEX_PORTAL_ORIG_BEGIN)
                        .ok_or(SidebarError::InvalidLayout)?;
                    let oe = inner
                        .find(CCA_CODEX_PORTAL_ORIG_END)
                        .ok_or(SidebarError::InvalidLayout)?;
                    if os >= oe {
                        return Err(SidebarError::InvalidLayout);
                    }
                    inner[os + CCA_CODEX_PORTAL_ORIG_BEGIN.len()..oe].to_owned()
                } else {
                    String::new()
                };
                out.replace_range(s..e + CCA_CODEX_PORTAL_END.len(), &replacement);
            }
            _ => return Err(SidebarError::InvalidLayout),
        }
    }
}

/// Remove the appended `CCA_CODEX_PORTAL_BEGIN..END` block from `.vite/build/preload.js`,
/// restoring exact original preload bytes.
pub fn strip_codex_portal_preload_sentinels(source: &str) -> Result<String, SidebarError> {
    let mut out = source.to_owned();
    loop {
        let start = out.find(CCA_CODEX_PORTAL_BEGIN);
        let end = out.find(CCA_CODEX_PORTAL_END);
        match (start, end) {
            (None, None) => return Ok(out),
            (Some(s), Some(e)) if s < e => {
                let inner = &out[s + CCA_CODEX_PORTAL_BEGIN.len()..e];
                if inner.contains(CCA_CODEX_PORTAL_BEGIN) {
                    return Err(SidebarError::InvalidLayout);
                }
                let remove_start = if s > 0 && out.as_bytes()[s - 1] == b'\n' {
                    s - 1
                } else {
                    s
                };
                let mut remove_end = e + CCA_CODEX_PORTAL_END.len();
                if out.as_bytes().get(remove_end) == Some(&b'\n') {
                    remove_end += 1;
                }
                out.replace_range(remove_start..remove_end, "");
            }
            _ => return Err(SidebarError::InvalidLayout),
        }
    }
}

fn discover_connection_anchor(source: &str) -> Result<Option<(String, String)>, SidebarError> {
    const PREFIX: &str = "this.appServerConnectionRegistry.addConnection(";
    let mut candidates: Vec<(String, String, bool)> = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = source[offset..].find(PREFIX) {
        let pos = offset + rel;
        let args_start = pos + PREFIX.len();
        offset = args_start;
        let tail = &source[args_start..];
        let Some(close_rel) = tail.find(')') else {
            continue;
        };
        if close_rel > 96 {
            continue;
        }
        let args_raw = &tail[..close_rel];
        if args_raw.contains('(') || args_raw.contains('\n') {
            continue;
        }
        let Some((arg1_raw, arg2_raw)) = args_raw.split_once(',') else {
            continue;
        };
        if arg2_raw.contains(',') {
            continue;
        }
        let arg1 = arg1_raw.trim();
        let arg2 = arg2_raw.trim();
        if !is_local_host_expr(arg1) || !is_js_ident(arg2) {
            continue;
        }
        let before = &source[pos.saturating_sub(120)..pos];
        let has_ctor = before.contains("this.appServerConnectionRegistry=new ");
        let full_call = source[pos..args_start + close_rel + 1].to_owned();
        candidates.push((full_call, arg1.to_owned(), has_ctor));
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    if candidates.len() == 1 {
        let (call, host, _) = candidates.into_iter().next().unwrap();
        return Ok(Some((call, host)));
    }
    let narrowed: Vec<_> = candidates
        .into_iter()
        .filter(|(_, _, ctor)| *ctor)
        .collect();
    if narrowed.len() == 1 {
        let (call, host, _) = narrowed.into_iter().next().unwrap();
        return Ok(Some((call, host)));
    }
    Err(SidebarError::InvalidLayout)
}

fn discover_windows_menu_anchor(source: &str) -> Result<Option<WindowsMenuAnchor>, SidebarError> {
    const NEEDLE: &str = ".Menu.buildFromTemplate(";
    let bytes = source.as_bytes();
    let mut matches: Vec<WindowsMenuAnchor> = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = source[offset..].find(NEEDLE) {
        let dot_pos = offset + rel;
        let arg_start = dot_pos + NEEDLE.len();
        offset = arg_start;

        // Parse `<electron_mod>` immediately left of `.Menu.buildFromTemplate(`.
        let mut elec_start = dot_pos;
        while elec_start > 0 && is_js_ident_continue(bytes[elec_start - 1]) {
            elec_start -= 1;
        }
        let electron_mod = &source[elec_start..dot_pos];
        if !is_js_ident(electron_mod) || elec_start == 0 || bytes[elec_start - 1] != b'=' {
            continue;
        }
        let eq_pos = elec_start - 1;
        if eq_pos == 0 || bytes[eq_pos - 1] == b'=' || bytes[eq_pos - 1] == b'!' {
            continue;
        }
        let mut var_start = eq_pos;
        while var_start > 0 && is_js_ident_continue(bytes[var_start - 1]) {
            var_start -= 1;
        }
        let menu_var = &source[var_start..eq_pos];
        if !is_js_ident(menu_var) {
            continue;
        }

        // Parse `(<tpl_var>)`
        let tail = &source[arg_start..];
        let Some(close_rel) = tail.find(')') else {
            continue;
        };
        if close_rel > 48 {
            continue;
        }
        let tpl_var = tail[..close_rel].trim();
        if !is_js_ident(tpl_var) {
            continue;
        }

        // Verify immediately following `,<edit_var>=<menu_var>.getMenuItemById(<menu_ids>.edit)?.submenu`
        let after = &tail[close_rel + 1..];
        let Some(after_comma) = after.strip_prefix(',') else {
            continue;
        };
        let Some((edit_var, after_eq)) = after_comma.split_once('=') else {
            continue;
        };
        if edit_var.len() > 32 || !is_js_ident(edit_var) {
            continue;
        }
        let expected_call = format!("{menu_var}.getMenuItemById(");
        let Some(after_get) = after_eq.strip_prefix(&expected_call) else {
            continue;
        };
        let Some((id_arg, after_id_close)) = after_get.split_once(')') else {
            continue;
        };
        if id_arg.len() > 64 {
            continue;
        }
        if !(after_id_close.starts_with("?.submenu") || after_id_close.starts_with(".submenu")) {
            continue;
        }
        let Some(menu_ids_expr) = id_arg.strip_suffix(".edit") else {
            continue;
        };
        if !is_js_member_chain(menu_ids_expr) {
            continue;
        }

        matches.push(WindowsMenuAnchor {
            call_anchor: source[var_start..arg_start + close_rel + 1].to_owned(),
            call_prefix: source[var_start..arg_start].to_owned(),
            template_var: tpl_var.to_owned(),
            menu_ids_expr: menu_ids_expr.to_owned(),
        });
    }
    match matches.len() {
        0 => Ok(None),
        1 => Ok(matches.into_iter().next()),
        _ => Err(SidebarError::InvalidLayout),
    }
}

pub fn inspect_sidebar_layout_in_parsed(
    parsed: &ParsedAsar,
) -> Result<ResolvedSidebarLayout, SidebarError> {
    let Some(preload_entry) = parsed.entry(PRELOAD) else {
        return Err(SidebarError::InvalidLayout);
    };
    if preload_entry.unpacked || preload_entry.is_symlink || preload_entry.offset.is_none() {
        return Err(SidebarError::InvalidLayout);
    }
    let already_installed = has_account_sidebar_in_parsed(parsed)?;

    let mut found: Option<(String, String, String, Option<WindowsMenuAnchor>)> = None;
    for entry in parsed.entries() {
        let rel = entry.relative_path.as_str();
        if entry.unpacked
            || entry.is_symlink
            || entry.offset.is_none()
            || !rel.starts_with(".vite/build/")
            || !rel.ends_with(".js")
            || rel == PRELOAD
            || rel.contains("/cca-")
        {
            continue;
        }
        let Ok(raw) = parsed.read_entry_utf8(rel) else {
            continue;
        };
        if !raw.contains("this.appServerConnectionRegistry.addConnection(") {
            continue;
        }
        let clean = strip_codex_portal_inline_sentinels(&raw)?;
        let Some((connection_anchor, local_host_expr)) = discover_connection_anchor(&clean)? else {
            continue;
        };
        if found.is_some() {
            return Err(SidebarError::InvalidLayout);
        }
        let windows_menu = discover_windows_menu_anchor(&clean)?;
        found = Some((
            rel.to_owned(),
            connection_anchor,
            local_host_expr,
            windows_menu,
        ));
    }

    let Some((main_chunk, connection_anchor, local_host_expr, windows_menu)) = found else {
        return Err(SidebarError::InvalidLayout);
    };
    let version = parsed
        .extract_package_version()
        .unwrap_or_else(|| "unknown".to_owned());

    Ok(ResolvedSidebarLayout {
        version,
        main_chunk,
        connection_anchor,
        local_host_expr,
        windows_menu,
        already_installed,
    })
}

pub fn inspect_sidebar_layout(archive: &Path) -> Result<ResolvedSidebarLayout, SidebarError> {
    let parsed = open_header(archive)?;
    inspect_sidebar_layout_in_parsed(&parsed)
}

fn replace_anchor(source: &str, anchor: &str, replacement: &str) -> Result<String, SidebarError> {
    if source.matches(anchor).count() != 1 {
        return Err(SidebarError::InvalidLayout);
    }
    Ok(source.replacen(anchor, replacement, 1))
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
    if let Some(marker) = read_install_marker(&parsed)? {
        if marker.removed != Some(true) && marker.schema_version < 3 {
            return Err(SidebarError::LegacySidebarRequiresRemoval);
        }
    }

    let layout = inspect_sidebar_layout_in_parsed(&parsed)?;
    let recorded_version = pinned_version.unwrap_or_else(|| layout.version.clone());

    let raw_main = parsed.read_entry_utf8(&layout.main_chunk)?;
    let mut main = strip_codex_portal_inline_sentinels(&raw_main)?;
    let host = &layout.local_host_expr;
    let policy_json = serde_json::to_string(policy)?;
    let binding = format!(
        "{anchor}{CCA_CODEX_PORTAL_BEGIN},require(\"./cca-account-portal.cjs\").install(()=>this.appServerConnectionRegistry.getMaybeConnection({host}),{policy_json}){CCA_CODEX_PORTAL_END}",
        anchor = layout.connection_anchor,
    );
    main = replace_anchor(&main, &layout.connection_anchor, &binding)?;
    if let Some(wm) = layout.windows_menu.as_ref().filter(|_| policy.windows_menu) {
        let replacement = format!(
            "{prefix}{CCA_CODEX_PORTAL_BEGIN}require(\"./cca-account-portal.cjs\").withWindowsMenu({CCA_CODEX_PORTAL_ORIG_BEGIN}{tpl}{CCA_CODEX_PORTAL_ORIG_END},{ids}.view){CCA_CODEX_PORTAL_END})",
            prefix = wm.call_prefix,
            tpl = wm.template_var,
            ids = wm.menu_ids_expr,
        );
        main = replace_anchor(&main, &wm.call_anchor, &replacement)?;
    }

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    spec.replace(&layout.main_chunk, main.into_bytes());

    let raw_preload = parsed.read_entry_utf8(PRELOAD)?;
    let clean_preload = strip_codex_portal_preload_sentinels(&raw_preload)?;
    let mut source = std::str::from_utf8(assets.preload)
        .map_err(|_| SidebarError::InvalidLayout)?
        .to_owned();
    if policy.balance.is_none() {
        source = replace_anchor(&source, BALANCE_ENABLED, "const balanceEnabled = false;")?;
    }
    if layout.windows_menu.is_some() && policy.windows_menu {
        source = replace_anchor(
            &source,
            WINDOWS_ENTRYPOINTS_DISABLED,
            "const windowsEntrypoints = true;",
        )?;
    }
    if let Some((module, addon)) = assets.route_switch {
        if !addon.starts_with(b"MZ") {
            return Err(SidebarError::InvalidLayout);
        }
        source = replace_anchor(&source, ROUTE_DISABLED, "const routeSwitchEnabled = true;")?;
        put_entry(&parsed, &mut spec, ROUTE_MODULE, module.to_vec());
        put_entry(&parsed, &mut spec, ROUTE_ADDON, addon.to_vec());
    } else {
        if parsed.entry(ROUTE_MODULE).is_some() {
            spec.replace(ROUTE_MODULE, STUB_CJS_MODULE.to_vec());
        }
        if parsed.entry(ROUTE_ADDON).is_some() {
            spec.replace(ROUTE_ADDON, Vec::new());
        }
    }
    if !policy.web_actions.is_empty() {
        let labels = policy
            .web_actions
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
    let next_preload = format!(
        "{clean_preload}\n{CCA_CODEX_PORTAL_BEGIN}\n{PORTAL_WIDGET_JS}\n{source}\n{CCA_CODEX_PORTAL_END}\n"
    );
    spec.replace(PRELOAD, next_preload.into_bytes());
    put_entry(&parsed, &mut spec, MODULE, assets.main.to_vec());
    put_entry(
        &parsed,
        &mut spec,
        MARKER,
        serde_json::to_vec(&InstallMarker {
            schema_version: 3,
            version: Some(recorded_version),
            main_chunk: Some(layout.main_chunk),
            removed: None,
        })?,
    );
    Ok(spec)
}

/// Strip ONLY the Codex account sidebar sentinels and neutralize injected sidebar entries while
/// preserving any coexisting localization edits inside `app.asar`.
pub fn plan_account_sidebar_strip(archive: &Path) -> Result<AsarPatchSpec, SidebarError> {
    let parsed = open_header(archive)?;
    let Some(marker) = read_install_marker(&parsed)? else {
        return Err(SidebarError::InvalidLayout);
    };
    if marker.removed == Some(true) || marker.schema_version < 3 {
        return Err(SidebarError::InvalidLayout);
    }
    let main_chunk = marker.main_chunk.ok_or(SidebarError::InvalidLayout)?;
    let raw_main = parsed.read_entry_utf8(&main_chunk)?;
    let clean_main = strip_codex_portal_inline_sentinels(&raw_main)?;
    let raw_preload = parsed.read_entry_utf8(PRELOAD)?;
    let clean_preload = strip_codex_portal_preload_sentinels(&raw_preload)?;

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    if clean_main != raw_main {
        spec.replace(&main_chunk, clean_main.into_bytes());
    }
    if clean_preload != raw_preload {
        spec.replace(PRELOAD, clean_preload.into_bytes());
    }
    spec.replace(MODULE, STUB_CJS_MODULE.to_vec());
    if parsed.entry(ROUTE_MODULE).is_some() {
        spec.replace(ROUTE_MODULE, STUB_CJS_MODULE.to_vec());
    }
    if parsed.entry(ROUTE_ADDON).is_some() {
        spec.replace(ROUTE_ADDON, Vec::new());
    }
    spec.replace(
        MARKER,
        serde_json::to_vec(&InstallMarker {
            schema_version: 3,
            version: None,
            main_chunk: None,
            removed: Some(true),
        })?,
    );
    Ok(spec)
}

fn extract_connection_sentinel_block(live_main: &str) -> Result<Option<String>, SidebarError> {
    const CONN_MARKER: &str =
        "/* CCA_CODEX_PORTAL_BEGIN */,require(\"./cca-account-portal.cjs\").install(";
    let Some(start) = live_main.find(CONN_MARKER) else {
        return Ok(None);
    };
    let tail = &live_main[start..];
    let Some(end_rel) = tail.find(CCA_CODEX_PORTAL_END) else {
        return Err(SidebarError::InvalidLayout);
    };
    Ok(Some(
        tail[..end_rel + CCA_CODEX_PORTAL_END.len()].to_owned(),
    ))
}

fn has_windows_menu_sentinel_block(live_main: &str) -> bool {
    live_main.contains(
        "/* CCA_CODEX_PORTAL_BEGIN */require(\"./cca-account-portal.cjs\").withWindowsMenu(",
    )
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

/// Preserve an active v3 Codex account sidebar when re-planning localization from the original
/// English backup archive, so localization and the config plugin cleanly coexist in both orders.
pub fn preserve_active_codex_sidebar_in_plan(
    live_asar: &Path,
    spec: &mut AsarPatchSpec,
    sink: &ReplacementSink<'_>,
) -> Result<(), SidebarError> {
    let live = open_header(live_asar)?;
    let Some(marker) = read_install_marker(&live)? else {
        return Ok(());
    };
    if marker.removed == Some(true) {
        return Ok(());
    }
    if marker.schema_version < 3 {
        return Err(SidebarError::LegacySidebarRequiresRemoval);
    }
    let main_chunk = marker.main_chunk.ok_or(SidebarError::InvalidLayout)?;

    if let Some(planned_payload) = spec.replacements.get(&main_chunk) {
        let planned_bytes = planned_payload.read_bytes()?;
        let mut planned_main =
            String::from_utf8(planned_bytes).map_err(|_| SidebarError::InvalidLayout)?;
        planned_main = strip_codex_portal_inline_sentinels(&planned_main)?;
        let live_main = live.read_entry_utf8(&main_chunk)?;
        let conn_block =
            extract_connection_sentinel_block(&live_main)?.ok_or(SidebarError::InvalidLayout)?;
        let (conn_anchor, _) =
            discover_connection_anchor(&planned_main)?.ok_or(SidebarError::InvalidLayout)?;
        planned_main = replace_anchor(
            &planned_main,
            &conn_anchor,
            &format!("{conn_anchor}{conn_block}"),
        )?;
        if has_windows_menu_sentinel_block(&live_main) {
            let wm =
                discover_windows_menu_anchor(&planned_main)?.ok_or(SidebarError::InvalidLayout)?;
            let replacement = format!(
                "{prefix}{CCA_CODEX_PORTAL_BEGIN}require(\"./cca-account-portal.cjs\").withWindowsMenu({CCA_CODEX_PORTAL_ORIG_BEGIN}{tpl}{CCA_CODEX_PORTAL_ORIG_END},{ids}.view){CCA_CODEX_PORTAL_END})",
                prefix = wm.call_prefix,
                tpl = wm.template_var,
                ids = wm.menu_ids_expr,
            );
            planned_main = replace_anchor(&planned_main, &wm.call_anchor, &replacement)?;
        }
        spec.replace_output(main_chunk, planned_main.into_bytes(), sink)?;
    }

    if let Some(planned_preload_payload) = spec.replacements.get(PRELOAD) {
        let live_preload = live.read_entry_utf8(PRELOAD)?;
        if let Some(block) = extract_preload_sentinel_block(&live_preload)? {
            let planned_bytes = planned_preload_payload.read_bytes()?;
            let planned_str =
                String::from_utf8(planned_bytes).map_err(|_| SidebarError::InvalidLayout)?;
            let clean = strip_codex_portal_preload_sentinels(&planned_str)?;
            let merged = format!("{clean}{block}");
            spec.replace_output(PRELOAD, merged.into_bytes(), sink)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_sidebar_gate_binds_archive_launcher_and_renderer_to_the_same_build() {
        let [legacy, split] = &BUILDS;
        let select = |main: &SidebarBuild, launcher: &SidebarBuild, webview: &SidebarBuild| {
            stock_sidebar_build(
                main.archive_sha256,
                launcher.launcher_sha256,
                webview.webview_sha256,
            )
            .map(|build| build.version)
        };
        assert_eq!(select(legacy, legacy, legacy).unwrap(), "26.1120.6357.0");
        assert_eq!(select(split, split, split).unwrap(), "26.1123.13983.0");
        for (main, exe, webview) in [
            (legacy, legacy, split),
            (legacy, split, legacy),
            (legacy, split, split),
            (split, legacy, legacy),
            (split, legacy, split),
            (split, split, legacy),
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
        let (conn_anchor, host_expr) = discover_connection_anchor(sample_261209)
            .unwrap()
            .expect("26.1209 local connection anchor");
        assert_eq!(
            conn_anchor,
            r#"this.appServerConnectionRegistry.addConnection("local",R)"#
        );
        assert_eq!(host_expr, r#""local""#);

        let wm = discover_windows_menu_anchor(sample_261209)
            .unwrap()
            .expect("26.1209 windows menu anchor");
        assert_eq!(wm.call_anchor, "e6=tm.Menu.buildFromTemplate(e5)");
        assert_eq!(wm.call_prefix, "e6=tm.Menu.buildFromTemplate(");
        assert_eq!(wm.template_var, "e5");
        assert_eq!(wm.menu_ids_expr, "tf.JzA");

        let legacy_261123 = r#"
            this.appServerConnectionRegistry.addConnection(oC.n,C);
            eZ=th.Menu.buildFromTemplate(eQ),e1=eZ.getMenuItemById(tm.JzA.edit)?.submenu;
        "#;
        let (legacy_conn, legacy_host) = discover_connection_anchor(legacy_261123)
            .unwrap()
            .expect("legacy connection anchor");
        assert_eq!(
            legacy_conn,
            "this.appServerConnectionRegistry.addConnection(oC.n,C)"
        );
        assert_eq!(legacy_host, "oC.n");
        let legacy_wm = discover_windows_menu_anchor(legacy_261123)
            .unwrap()
            .expect("legacy menu anchor");
        assert_eq!(legacy_wm.template_var, "eQ");
        assert_eq!(legacy_wm.menu_ids_expr, "tm.JzA");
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
            discover_connection_anchor(dup_conn),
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
