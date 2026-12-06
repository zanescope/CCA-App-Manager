//! Version-pinned plan for the in-process Windows Codex account sidebar.
//! SPDX-License-Identifier: AGPL-3.0-only

use asar_core::{integrity::read_embedded_asar_hash_file, open_header, AsarPatchSpec};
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
    local_host: &'static str,
    windows_menu: Option<(&'static str, &'static str)>,
}

const LEGACY_VERSION: &str = "26.1120.6357.0";
const BUILDS: [SidebarBuild; 2] = [
    SidebarBuild {
        version: LEGACY_VERSION,
        archive_sha256: "c524092e7df40f372081771fe2afe1b2fdf4920c6df014c5432b4517a5330ba0",
        launcher_sha256: "3faf2e19ac473cffee6b2b27199bd922b5aedeb3c9f5b7c73f2f488f3824bbb3",
        webview_sha256: None,
        main: ".vite/build/early-bootstrap-916-47f4a741fd176386.js",
        local_host: "oI.n",
        windows_menu: None,
    },
    SidebarBuild {
        version: "26.1123.13983.0",
        archive_sha256: "3242972edaa620ccb7d50a7bd5cc6c62815d0334ade4303808911e483ae8aed9",
        launcher_sha256: "3a79fd7b59256a5c82ab449aeb5cb665d075be007621ee62a500b40f9097b612",
        webview_sha256: Some("5609ffc31be92c3fea3193bec625386595bdb74b84c48916c096d6ebe191c578"),
        main: ".vite/build/early-bootstrap-916-77d26895ff826498.js",
        local_host: "oC.n",
        windows_menu: Some((
            "eZ=th.Menu.buildFromTemplate(eQ)",
            "eZ=th.Menu.buildFromTemplate(require(\"./cca-account-portal.cjs\").withWindowsMenu(eQ,tm.JzA.view))",
        )),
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

pub fn has_account_sidebar(path: &Path) -> Result<bool, SidebarError> {
    let parsed = open_header(path)?;
    Ok(parsed.entry(MARKER).is_some() && parsed.entry(MODULE).is_some())
}

#[derive(serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallMarker<'a> {
    schema_version: u8,
    version: Option<&'a str>,
}

fn marker_build(
    marker: &[u8],
    webview: Option<&str>,
) -> Result<&'static SidebarBuild, SidebarError> {
    let marker: InstallMarker<'_> = serde_json::from_slice(marker)?;
    let version = match (marker.schema_version, marker.version) {
        (1, None) => LEGACY_VERSION,
        (2, Some(version)) => version,
        _ => return Err(SidebarError::InvalidLayout),
    };
    BUILDS
        .iter()
        .find(|build| build.version == version && build.webview_sha256 == webview)
        .ok_or(SidebarError::UnsupportedBuild)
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
    if marker.size > 256 || marker.unpacked || marker.is_symlink {
        return Err(SidebarError::InvalidLayout);
    }
    marker_build(&parsed.read_entry_bytes(MARKER)?, webview).map(Some)
}

fn replace_anchor(source: &str, anchor: &str, replacement: &str) -> Result<String, SidebarError> {
    if source.matches(anchor).count() != 1 {
        return Err(SidebarError::InvalidLayout);
    }
    Ok(source.replacen(anchor, replacement, 1))
}

pub fn plan_account_sidebar(
    archive: &Path,
    launcher: &Path,
    policy: &AccountSidebarPolicy,
    assets: AccountSidebarAssets<'_>,
) -> Result<AsarPatchSpec, SidebarError> {
    let webview = sidebar_webview_sha256(archive)?;
    let build = stock_sidebar_build(
        &asar_core::file_sha256_hex(archive)?,
        &asar_core::file_sha256_hex(launcher)?,
        webview.as_deref(),
    )?;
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
    let mut main = parsed.read_entry_utf8(build.main)?;
    let host = build.local_host;
    let anchor = format!("this.appServerConnectionRegistry.addConnection({host},C)");
    let policy_json = serde_json::to_string(policy)?;
    let binding = format!(
        "{anchor},require(\"./cca-account-portal.cjs\").install(()=>this.appServerConnectionRegistry.getMaybeConnection({host}),{policy_json})"
    );
    main = replace_anchor(&main, &anchor, &binding)?;
    if let Some((anchor, replacement)) = build.windows_menu.filter(|_| policy.windows_menu) {
        main = replace_anchor(&main, anchor, replacement)?;
    }
    let mut spec = AsarPatchSpec::new();
    spec.replace(build.main, main.into_bytes());
    let mut preload = parsed.read_entry_bytes(PRELOAD)?;
    preload.extend(b"\n");
    let mut source = std::str::from_utf8(assets.preload)
        .map_err(|_| SidebarError::InvalidLayout)?
        .to_owned();
    if policy.balance.is_none() {
        source = replace_anchor(&source, BALANCE_ENABLED, "const balanceEnabled = false;")?;
    }
    if build.windows_menu.is_some() {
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
        spec.insert(ROUTE_MODULE, module.to_vec());
        spec.insert(ROUTE_ADDON, addon.to_vec());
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
    preload.extend(source.as_bytes());
    spec.replace(PRELOAD, preload);
    spec.insert(MODULE, assets.main.to_vec());
    spec.insert(
        MARKER,
        serde_json::to_vec(&InstallMarker {
            schema_version: 2,
            version: Some(build.version),
        })?,
    );
    Ok(spec)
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
}
