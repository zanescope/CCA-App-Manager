//! Native, zero-GUI CLI helper modes embedded inside the single CCA binary:
//!
//! 1. `--cca-claude-statusline`: Official Claude Code `statusLine` command (`settings.json`).
//!    Reads optional session JSON from stdin, inspects active Claude Code route and CCA
//!    privacy mode read-only on disk, and emits one privacy-safe status line to stdout.
//! 2. `--cca-codex-mcp-stdio <server-dir>`: Self-contained native Rust MCP JSON-RPC 2.0 stdio
//!    server for Codex Plugin Marketplace (`_meta["openai/ui"]` global sidebar). Eliminates
//!    both the Node.js dependency and the need for CCA Manager to stay running during daily
//!    Codex sidebar queries, while remaining 100% immune to Codex Desktop ASAR updates.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::ffi::OsString;
use std::fs::File;
#[cfg(any(cca_client_portal, test))]
use std::io::BufRead;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use workbench::{
    claude_code_settings_path_readonly, default_codex_config_path, format_claude_statusline,
    is_symlink_or_reparse, read_local_codex_route_summary, sha256_hex, ClaudeStatusLineInput,
    PrivacyMode, SharedStateRoot, CCA_STATUSLINE_MARKER,
};

pub const CODEX_MCP_STDIO_FLAG: &str = "--cca-codex-mcp-stdio";
const MCP_MODERN: &str = "2026-07-28";
const MCP_LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const PORTAL_RESOURCE_URI: &str = "ui://cca-portal/catalog.html";
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
const MAX_CATALOG_BYTES: u64 = 64 * 1024;
const MAX_VIEW_HTML_BYTES: u64 = 512 * 1024;
#[cfg(any(cca_client_portal, test))]
const MAX_STDIN_LINE_BYTES: usize = 64 * 1024;
const ROUTE_DISPATCH_COOLDOWN: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq, Eq)]
pub enum CliHelperCommand {
    None,
    ClaudeStatusLine,
    PortalBalance(crate::portal::PortalClient),
    CodexMcpStdio(PathBuf),
    Invalid(&'static str),
}

/// Inspect process arguments (skipping argv[0]) for embedded zero-GUI CLI helper modes.
/// Malformed helper invocations return `CliHelperCommand::Invalid` so the binary never
/// silently falls through to launching the GUI.
pub fn parse_cli_helper_command(args: impl IntoIterator<Item = OsString>) -> CliHelperCommand {
    let mut iter = args.into_iter();
    let Some(first) = iter.next() else {
        return CliHelperCommand::None;
    };
    let first_str = first.to_string_lossy();
    use crate::portal::PortalClient;
    let balance_client = match first_str.as_ref() {
        "--cca-claude-portal-balance" => Some(PortalClient::Claude),
        "--cca-codex-portal-balance" => Some(PortalClient::Codex),
        "--cca-antigravity-portal-balance" => Some(PortalClient::Antigravity),
        _ => None,
    };
    if let Some(client) = balance_client {
        return if iter.next().is_none() {
            CliHelperCommand::PortalBalance(client)
        } else {
            CliHelperCommand::Invalid("unexpected balance arguments")
        };
    }
    if first_str == CCA_STATUSLINE_MARKER {
        if iter.next().is_some() {
            return CliHelperCommand::Invalid("unexpected arguments for --cca-claude-statusline");
        }
        return CliHelperCommand::ClaudeStatusLine;
    }
    if first_str == CODEX_MCP_STDIO_FLAG {
        let Some(dir) = iter.next() else {
            return CliHelperCommand::Invalid("missing server directory for --cca-codex-mcp-stdio");
        };
        if dir.is_empty() || iter.next().is_some() {
            return CliHelperCommand::Invalid("invalid arguments for --cca-codex-mcp-stdio");
        }
        return CliHelperCommand::CodexMcpStdio(PathBuf::from(dir));
    }
    CliHelperCommand::None
}

/// Dispatch an embedded CLI helper mode before Tauri initializes any GUI runtime.
/// Returns `Some(exit_code)` if a helper mode was requested and handled (0 on success, non-zero
/// on error or flavor denial), or `None` to continue normal GUI startup.
pub fn maybe_run_cli_helper(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    match parse_cli_helper_command(args) {
        CliHelperCommand::None => None,
        CliHelperCommand::Invalid(msg) => {
            let _ = writeln!(io::stderr(), "CCA CLI helper error: {msg}");
            Some(2)
        }
        CliHelperCommand::PortalBalance(client) => {
            // No renderer-controlled URL, key, profile or config path.
            let snapshot = (|| -> Option<serde_json::Value> {
                let connections = crate::connections::ConnectionIpcState::production();
                connections.account.policy.balance.as_ref()?;
                let state = crate::AppState::production().ok()?;
                let privacy = PrivacyMode::new(state.coordinator.shared_state.base_dir());
                let (identity, amount) =
                    tauri::async_runtime::block_on(crate::commands::profile_balance_snapshot(
                        client,
                        &std::env::var("CCA_PORTAL_BALANCE_REASON").unwrap_or_default(),
                        &privacy,
                        &state,
                        &connections,
                    ))
                    .ok()
                    .flatten()?;
                use crate::portal_account::ProfileAmount;
                Some(match amount {
                    Some(ProfileAmount::Usd { amount_usd }) => {
                        json!({"identity":identity,"currency":"USD","amount":amount_usd})
                    }
                    _ => json!({"identity":identity, "amountCny":amount}),
                })
            })();
            Some(if writeln!(io::stdout(), "{}", json!(snapshot)).is_ok() {
                0
            } else {
                1
            })
        }
        CliHelperCommand::ClaudeStatusLine => {
            let mut stdin_buf = String::new();
            let _ = io::stdin().take(65_536).read_to_string(&mut stdin_buf);
            let line = render_claude_statusline_from_disk(&stdin_buf);
            if writeln!(io::stdout(), "{line}").is_err() {
                return Some(1);
            }
            Some(0)
        }
        CliHelperCommand::CodexMcpStdio(server_dir) => {
            #[cfg(not(any(cca_client_portal, test)))]
            {
                let _ = server_dir;
                let _ = writeln!(
                    io::stderr(),
                    "Codex native MCP helper is disabled in this build."
                );
                Some(2)
            }
            #[cfg(any(cca_client_portal, test))]
            {
                if crate::portal::enabled_portal(
                    crate::flavor::BuildFlavor::embedded(),
                    crate::portal::PortalClient::Codex,
                )
                .is_none()
                {
                    let _ = writeln!(
                        io::stderr(),
                        "Codex portal is not enabled in this build flavor."
                    );
                    return Some(2);
                }
                match run_codex_mcp_stdio_loop(&server_dir) {
                    Ok(()) => Some(0),
                    Err(e) => {
                        let _ = writeln!(io::stderr(), "Codex native MCP helper failed: {e}");
                        Some(1)
                    }
                }
            }
        }
    }
}

fn path_or_ancestor_is_symlink(path: &Path) -> bool {
    for ancestor in path.ancestors() {
        if ancestor.file_name().is_none() {
            continue;
        }
        if is_symlink_or_reparse(ancestor).unwrap_or(true) {
            return true;
        }
    }
    false
}

fn read_bounded_regular_file(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    if path_or_ancestor_is_symlink(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing symlinked or reparse path",
        ));
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not a regular file",
        ));
    }
    if meta.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds maximum permitted size",
        ));
    }
    let mut buf = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds maximum permitted size",
        ));
    }
    Ok(buf)
}

fn render_claude_statusline_from_disk(stdin_json: &str) -> String {
    let session: Option<Value> = serde_json::from_str(stdin_json.trim()).ok();
    let model = session
        .as_ref()
        .and_then(|v| {
            v.get("model")
                .and_then(|m| {
                    m.get("display_name")
                        .or_else(|| m.get("id"))
                        .and_then(Value::as_str)
                })
                .or_else(|| v.get("model").and_then(Value::as_str))
        })
        .map(str::to_string);

    let active_slot = claude_code_settings_path_readonly()
        .and_then(|p| read_bounded_regular_file(&p, MAX_SETTINGS_BYTES).ok())
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|v| {
            v.get("env")
                .and_then(|e| e.get("ANTHROPIC_BASE_URL"))
                .and_then(Value::as_str)
                .map(|s| !s.trim().is_empty())
        })
        .map(|is_provider| if is_provider { "Provider" } else { "Official" })
        .unwrap_or("Official");

    let amount_masked = SharedStateRoot::default_persistent()
        .map(|root| PrivacyMode::new(root.base_dir()).read().unwrap_or(true))
        .unwrap_or(true);

    format_claude_statusline(&ClaudeStatusLineInput {
        active_slot_label: active_slot,
        model_display: model.as_deref(),
        key_verified: None,
        amount_masked,
        amount_display: None,
    })
}

fn provider_host_from_base_url(base_url: Option<&str>) -> Option<String> {
    let raw = base_url?;
    url::Url::parse(raw)
        .ok()
        .and_then(|parsed| parsed.host_str().map(ToOwned::to_owned))
}

#[derive(Debug, Clone)]
pub struct CodexMcpCatalog {
    pub name: String,
    pub title: String,
    pub version: String,
    pub client: String,
    pub bridge_id: Option<String>,
    pub account_status_url: Option<String>,
    pub official_preview_url: Option<String>,
    pub saved_provider_preview_url: Option<String>,
    pub view_html: String,
}

#[derive(Debug, Clone)]
struct NativePortalRoute {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    receipt: &'static str,
    uri: String,
    last_dispatch: Option<Instant>,
}

fn is_valid_portal_ident(s: &str, max_len: usize) -> bool {
    !s.is_empty()
        && s.len() <= max_len
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Strictly validate fixed portal routes from `catalog.json`,
/// matching `sidebar/navigation.cjs::fixedUri` so untrusted widgets or forged catalogs
/// can never inject arbitrary destinations or routes without a configured client portal.
fn validate_fixed_codex_portal_uri(
    catalog: &CodexMcpCatalog,
    raw_uri: Option<&str>,
    expected_action: &str,
    macos: bool,
) -> Option<String> {
    if catalog.client != "codex" {
        return None;
    }
    let uri = raw_uri?;
    // Older packages always used the component scheme. Validate the original
    // query before routing these through the registered macOS manager instead.
    let prefix = crate::portal::host_portal_prefix(macos);
    let query = uri
        .strip_prefix(prefix)
        .or_else(|| uri.strip_prefix(crate::portal::COMPONENT_PREFIX))?;
    let mut parts = query.split('&');
    let flavor = parts.next()?.strip_prefix("flavor=")?;
    let portal = parts.next()?.strip_prefix("portal=")?;
    let app = parts.next()?.strip_prefix("app=")?;
    let action = parts.next()?.strip_prefix("action=")?;
    if parts.next().is_some() {
        return None;
    }
    if app != "codex"
        || action != expected_action
        || !is_valid_portal_ident(flavor, 64)
        || flavor.eq_ignore_ascii_case(workbench::default_flavor_id())
        || !is_valid_portal_ident(portal, 64)
    {
        return None;
    }
    let digest = sha256_hex(format!("{flavor}\0{portal}").as_bytes());
    let expected_bridge_id = format!("cca-portal-{}", &digest[..24]);
    let expected_name = format!("{expected_bridge_id}-sidebar");
    if catalog.bridge_id.as_deref() == Some(expected_bridge_id.as_str())
        && catalog.name == expected_name
    {
        Some(format!("{prefix}{query}"))
    } else {
        None
    }
}

fn default_dispatch_portal_uri(uri: &str) -> io::Result<()> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        let exe = std::env::current_exe()?;
        if path_or_ancestor_is_symlink(&exe) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlinked CCA executable",
            ));
        }
        Command::new(&exe)
            .arg(uri)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("/usr/bin/open")
            .arg(uri)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other("macOS open failed"))
        }
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = uri;
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpPhase {
    New,
    Negotiated,
    Ready,
}

type UriDispatcher = Box<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

/// Pure-Rust, zero-Node, zero-resident-CCA MCP JSON-RPC 2.0 stdio session for Codex Desktop.
pub struct CodexMcpStdioSession {
    catalog: CodexMcpCatalog,
    codex_config_path: Option<PathBuf>,
    privacy_state_dir: Option<PathBuf>,
    session_id: String,
    routes: Vec<NativePortalRoute>,
    dispatcher: UriDispatcher,
    phase: McpPhase,
}

impl CodexMcpStdioSession {
    pub fn new(
        catalog: CodexMcpCatalog,
        codex_config_path: Option<PathBuf>,
        privacy_state_dir: Option<PathBuf>,
    ) -> Self {
        Self::with_dispatcher(
            catalog,
            codex_config_path,
            privacy_state_dir,
            Box::new(default_dispatch_portal_uri),
        )
    }

    pub fn with_dispatcher(
        catalog: CodexMcpCatalog,
        codex_config_path: Option<PathBuf>,
        privacy_state_dir: Option<PathBuf>,
        dispatcher: UriDispatcher,
    ) -> Self {
        let mut routes = Vec::new();
        let macos = cfg!(target_os = "macos");
        if cfg!(windows) || macos {
            if let Some(uri) = validate_fixed_codex_portal_uri(
                &catalog,
                catalog.account_status_url.as_deref(),
                "account_status",
                macos,
            ) {
                routes.push(NativePortalRoute {
                    name: "open_codex_status_page",
                    title: "打开 Codex 本机状态页",
                    description: "按需打开此发行版的 Codex 账户状态窗口。",
                    receipt: "cca/statusPage",
                    uri,
                    last_dispatch: None,
                });
            }
        }
        if let Some(uri) = validate_fixed_codex_portal_uri(
            &catalog,
            catalog.official_preview_url.as_deref(),
            "switch_official",
            macos,
        ) {
            routes.push(NativePortalRoute {
                name: "open_codex_official_preview",
                title: "在本机预览切回官方订阅",
                description: "打开 Codex 官方订阅的本机预览窗口，供用户核对变更并确认。",
                receipt: "cca/officialPreview",
                uri,
                last_dispatch: None,
            });
        }
        if let Some(uri) = validate_fixed_codex_portal_uri(
            &catalog,
            catalog.saved_provider_preview_url.as_deref(),
            "switch_saved_provider",
            macos,
        ) {
            routes.push(NativePortalRoute {
                name: "open_codex_saved_provider_preview",
                title: "在本机预览已保存的 API 线路",
                description: "打开切至已保存 Codex API 线路的本机预览窗口，供用户核对变更并确认。",
                receipt: "cca/savedProviderPreview",
                uri,
                last_dispatch: None,
            });
        }
        let session_id = format!("native-{}", std::process::id());
        Self {
            catalog,
            codex_config_path,
            privacy_state_dir,
            session_id,
            routes,
            dispatcher,
            phase: McpPhase::New,
        }
    }

    pub fn load_from_dir(server_dir: &Path) -> io::Result<Self> {
        if path_or_ancestor_is_symlink(server_dir) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlinked MCP server directory",
            ));
        }
        let catalog_path = server_dir.join("catalog.json");
        let view_path = server_dir.join("view.html");
        let catalog_bytes = read_bounded_regular_file(&catalog_path, MAX_CATALOG_BYTES)?;
        let view_bytes = read_bounded_regular_file(&view_path, MAX_VIEW_HTML_BYTES)?;
        let catalog_json: Value = serde_json::from_slice(&catalog_bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let view_html = String::from_utf8(view_bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let catalog = CodexMcpCatalog {
            name: catalog_json
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("cca-portal")
                .to_string(),
            title: catalog_json
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("CCA Portal")
                .to_string(),
            version: catalog_json
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or(env!("CARGO_PKG_VERSION"))
                .to_string(),
            client: catalog_json
                .get("client")
                .and_then(Value::as_str)
                .unwrap_or("codex")
                .to_string(),
            bridge_id: catalog_json
                .get("bridgeId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            account_status_url: catalog_json
                .get("accountStatusUrl")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            official_preview_url: catalog_json
                .get("officialPreviewUrl")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            saved_provider_preview_url: catalog_json
                .get("savedProviderPreviewUrl")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            view_html,
        };
        let privacy_dir = SharedStateRoot::default_persistent()
            .ok()
            .map(|root| root.base_dir().to_path_buf());
        Ok(Self::new(catalog, default_codex_config_path(), privacy_dir))
    }

    fn server_info(&self) -> Value {
        json!({ "name": self.catalog.name, "version": self.catalog.version })
    }

    fn capabilities() -> Value {
        json!({ "tools": {}, "resources": {} })
    }

    fn supported_versions() -> Value {
        let mut versions = vec![MCP_MODERN];
        versions.extend_from_slice(MCP_LEGACY);
        json!(versions)
    }

    fn privacy_masked(&self) -> bool {
        self.privacy_state_dir
            .as_deref()
            .map(|dir| PrivacyMode::new(dir).read().unwrap_or(true))
            .unwrap_or(true)
    }

    fn open_portal_tool(&self) -> Value {
        json!({
            "name": "open_portal",
            "title": self.catalog.title,
            "description": "展示此发行版的公开服务目录。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "_meta": {
                "ui": {
                    "resourceUri": PORTAL_RESOURCE_URI,
                    "visibility": ["app"]
                },
                "openai/ui": {
                    "entrypoints": [{ "type": "global" }]
                }
            }
        })
    }

    fn widget_account_status_tool(&self) -> Value {
        json!({
            "name": "read_account_status",
            "title": "读取账户状态",
            "description": "离线只读当前 Codex 活动线路与隐私遮罩状态（不泄露密钥）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "intent": { "type": "string", "enum": ["privacy", "read", "refresh"] }
                },
                "required": ["intent"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "_meta": {
                "ui": { "visibility": ["app"] }
            }
        })
    }

    fn account_status_tool(&self) -> Value {
        json!({
            "name": "read_codex_account_status",
            "title": "读取 Codex 本地线路状态",
            "description": "离线只读当前 Codex 活动线路与隐私遮罩状态（不泄露密钥）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "includeAmount": { "type": "boolean" }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "_meta": {
                "ui": { "visibility": ["app"] }
            }
        })
    }

    fn route_tool(route: &NativePortalRoute) -> Value {
        json!({
            "name": route.name,
            "title": route.title,
            "description": route.description,
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "_meta": {
                "ui": { "visibility": ["app"] }
            }
        })
    }

    fn local_route_meta(&self, privacy_on: bool, amount_masked: bool) -> Value {
        let summary = read_local_codex_route_summary(self.codex_config_path.as_deref());
        let provider_host = if privacy_on {
            None
        } else {
            provider_host_from_base_url(summary.provider_base_url.as_deref())
        };
        let model_provider = if privacy_on {
            Value::Null
        } else {
            Value::String(summary.model_provider)
        };
        let model = if privacy_on {
            Value::Null
        } else {
            summary.model.map(Value::String).unwrap_or(Value::Null)
        };
        json!({
            "activeSlot": summary.active_slot,
            "modelProvider": model_provider,
            "model": model,
            "providerHost": provider_host,
            "amountMasked": amount_masked,
            "amountDisplay": Value::Null,
            "selfContainedNative": true
        })
    }

    fn serve(&mut self, method: &str, params: &Value) -> Result<Value, (i64, &'static str)> {
        match method {
            "tools/list" => {
                if params.get("cursor").is_some_and(|v| !v.is_null()) {
                    return Err((-32602, "Invalid parameters"));
                }
                let mut tools = vec![
                    self.open_portal_tool(),
                    self.widget_account_status_tool(),
                    self.account_status_tool(),
                ];
                for route in &self.routes {
                    tools.push(Self::route_tool(route));
                }
                Ok(json!({ "tools": tools }))
            }
            "tools/call" => {
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return Err((-32602, "Invalid parameters"));
                };
                let args = params.get("arguments");
                if name == "open_portal" {
                    if let Some(a) = args {
                        if !a.as_object().is_some_and(|o| o.is_empty()) {
                            return Err((-32602, "Invalid parameters"));
                        }
                    }
                    return Ok(json!({
                        "content": [{ "type": "text", "text": "已打开服务目录。请选择链接。" }]
                    }));
                }
                if name == "read_account_status" {
                    let Some(obj) = args.and_then(Value::as_object) else {
                        return Err((-32602, "Invalid parameters"));
                    };
                    if obj.len() != 1 {
                        return Err((-32602, "Invalid parameters"));
                    }
                    let Some(intent) = obj.get("intent").and_then(Value::as_str) else {
                        return Err((-32602, "Invalid parameters"));
                    };
                    if !matches!(intent, "privacy" | "read" | "refresh") {
                        return Err((-32602, "Invalid parameters"));
                    }
                    let privacy_on = self.privacy_masked();
                    let local_route = self.local_route_meta(privacy_on, true);
                    let active_slot = local_route["activeSlot"].as_str().unwrap_or("official");
                    let portal_account = if intent == "privacy" {
                        json!({ "hidden": privacy_on })
                    } else if active_slot == "official" {
                        json!({ "hidden": privacy_on, "mode": "official" })
                    } else {
                        json!({ "hidden": privacy_on, "mode": "live" })
                    };
                    let status_via_tool = self
                        .routes
                        .iter()
                        .any(|r| r.name == "open_codex_status_page");
                    return Ok(json!({
                        "content": [],
                        "_meta": {
                            "cca/portalAccount": portal_account,
                            "cca/portalSession": self.session_id,
                            "cca/statusPageViaTool": status_via_tool,
                            "cca/localRoute": local_route
                        }
                    }));
                }
                if name == "read_codex_account_status" {
                    let include_amount = match args {
                        None => false,
                        Some(v) => {
                            let Some(obj) = v.as_object() else {
                                return Err((-32602, "Invalid parameters"));
                            };
                            if obj.keys().any(|k| k != "includeAmount") {
                                return Err((-32602, "Invalid parameters"));
                            }
                            match obj.get("includeAmount") {
                                None => false,
                                Some(b) => b.as_bool().ok_or((-32602, "Invalid parameters"))?,
                            }
                        }
                    };
                    let privacy_on = self.privacy_masked();
                    let amount_masked = privacy_on || !include_amount;
                    let local_route = self.local_route_meta(privacy_on, amount_masked);
                    return Ok(json!({
                        "content": [],
                        "_meta": {
                            "cca/localRoute": local_route
                        }
                    }));
                }
                if let Some(route_idx) = self.routes.iter().position(|r| r.name == name) {
                    if let Some(a) = args {
                        if !a.as_object().is_some_and(|o| o.is_empty()) {
                            return Err((-32602, "Invalid parameters"));
                        }
                    }
                    let now = Instant::now();
                    let receipt = self.routes[route_idx].receipt;
                    let uri = self.routes[route_idx].uri.clone();
                    let outcome = if self.routes[route_idx]
                        .last_dispatch
                        .is_some_and(|last| now.duration_since(last) < ROUTE_DISPATCH_COOLDOWN)
                    {
                        "busy"
                    } else {
                        match (self.dispatcher)(&uri) {
                            Ok(()) => {
                                self.routes[route_idx].last_dispatch = Some(now);
                                "dispatched"
                            }
                            Err(_) => "unavailable",
                        }
                    };
                    let mut out = json!({
                        "content": [],
                        "_meta": { receipt: outcome }
                    });
                    if outcome != "dispatched" {
                        out["isError"] = json!(true);
                    }
                    return Ok(out);
                }
                Err((-32602, "Invalid parameters"))
            }
            "resources/list" => {
                if params.get("cursor").is_some_and(|v| !v.is_null()) {
                    return Err((-32602, "Invalid parameters"));
                }
                Ok(json!({
                    "resources": [{
                        "uri": PORTAL_RESOURCE_URI,
                        "name": "portal-catalog",
                        "title": self.catalog.title,
                        "mimeType": "text/html;profile=mcp-app"
                    }]
                }))
            }
            "resources/templates/list" => {
                if params.get("cursor").is_some_and(|v| !v.is_null()) {
                    return Err((-32602, "Invalid parameters"));
                }
                Ok(json!({ "resourceTemplates": [] }))
            }
            "resources/read" => {
                if params.get("uri").and_then(Value::as_str) != Some(PORTAL_RESOURCE_URI) {
                    return Err((-32002, "Unknown resource"));
                }
                Ok(json!({
                    "contents": [{
                        "uri": PORTAL_RESOURCE_URI,
                        "mimeType": "text/html;profile=mcp-app",
                        "text": self.catalog.view_html,
                        "_meta": {
                            "ui": { "csp": { "connectDomains": [], "resourceDomains": [] } }
                        }
                    }]
                }))
            }
            _ => Err((-32601, "Method not found")),
        }
    }

    /// Process a single NDJSON JSON-RPC 2.0 request line. Returns `None` for notifications.
    pub fn handle_line(&mut self, line: &str) -> Option<Value> {
        let request: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": "Parse error" }
                }));
            }
        };
        let Some(obj) = request.as_object() else {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid request" }
            }));
        };
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid request" }
            }));
        }
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid request" }
            }));
        };

        let Some(id) = obj.get("id") else {
            if self.phase == McpPhase::Negotiated && method == "notifications/initialized" {
                self.phase = McpPhase::Ready;
            }
            return None;
        };
        if !(id.is_string() || id.is_i64() || id.is_u64()) {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid request ID" }
            }));
        }

        let empty_params = json!({});
        let params = obj.get("params").unwrap_or(&empty_params);
        if !params.is_object() {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32602, "message": "Invalid parameters" }
            }));
        }

        // Modern MCP 2026-07-28 per-request protocol version negotiation (stateless-compatible).
        if let Some(requested_val) = params
            .get("_meta")
            .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
        {
            let Some(requested) = requested_val.as_str() else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Invalid parameters" }
                }));
            };
            if requested != MCP_MODERN {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32022,
                        "message": "Unsupported protocol version",
                        "data": { "supported": Self::supported_versions(), "requested": requested_val }
                    }
                }));
            }
            if !params
                .get("_meta")
                .and_then(|m| m.get("io.modelcontextprotocol/clientCapabilities"))
                .is_some_and(Value::is_object)
            {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Invalid parameters" }
                }));
            }
            let reply = if method == "server/discover" {
                Ok(json!({
                    "supportedVersions": Self::supported_versions(),
                    "capabilities": Self::capabilities()
                }))
            } else if method == "ping" {
                Ok(json!({}))
            } else {
                self.serve(method, params)
            };
            return Some(match reply {
                Ok(mut result) => {
                    if let Some(map) = result.as_object_mut() {
                        map.insert("resultType".into(), json!("complete"));
                        let meta_entry = map.entry("_meta").or_insert_with(|| json!({}));
                        if let Some(meta_obj) = meta_entry.as_object_mut() {
                            meta_obj.insert(
                                "io.modelcontextprotocol/serverInfo".into(),
                                self.server_info(),
                            );
                        }
                        if matches!(
                            method,
                            "server/discover"
                                | "tools/list"
                                | "resources/list"
                                | "resources/read"
                                | "resources/templates/list"
                        ) {
                            map.insert("ttlMs".into(), json!(60_000));
                            map.insert("cacheScope".into(), json!("public"));
                        }
                    }
                    json!({ "jsonrpc": "2.0", "id": id, "result": result })
                }
                Err((code, msg)) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": code, "message": msg }
                }),
            });
        }

        if method == "initialize" {
            let Some(requested) = params.get("protocolVersion").and_then(Value::as_str) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Invalid parameters" }
                }));
            };
            if self.phase != McpPhase::New {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Invalid parameters" }
                }));
            }
            self.phase = McpPhase::Negotiated;
            let chosen = if MCP_LEGACY.contains(&requested) {
                requested
            } else {
                MCP_LEGACY[0]
            };
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "capabilities": Self::capabilities(),
                    "serverInfo": self.server_info(),
                    "protocolVersion": chosen
                }
            }));
        }

        if method == "ping" {
            return Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
        }

        if self.phase != McpPhase::Ready {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32600, "message": "Not initialized" }
            }));
        }

        match self.serve(method, params) {
            Ok(result) => Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
            Err((code, msg)) => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": msg }
            })),
        }
    }
}

/// Read a single NDJSON line bounded to `max_bytes` so malicious or corrupted stdin
/// cannot cause unbounded memory allocation. Returns `Ok(Some(Ok(line)))` for normal lines,
/// `Ok(Some(Err(())))` when a line exceeded `max_bytes` (with remainder drained to `\n`),
/// and `Ok(None)` on EOF.
#[cfg(any(cca_client_portal, test))]
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Option<Result<String, ()>>> {
    let mut buf = Vec::new();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() && !oversized {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if !oversized && buf.len().saturating_add(pos) <= max_bytes {
                buf.extend_from_slice(&available[..pos]);
            } else {
                oversized = true;
            }
            reader.consume(pos + 1);
            break;
        } else {
            let len = available.len();
            if !oversized && buf.len().saturating_add(len) <= max_bytes {
                buf.extend_from_slice(available);
            } else {
                oversized = true;
                buf.clear();
            }
            reader.consume(len);
        }
    }
    if oversized {
        return Ok(Some(Err(())));
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    match String::from_utf8(buf) {
        Ok(line) => Ok(Some(Ok(line))),
        Err(_) => Ok(Some(Err(()))),
    }
}

#[cfg(any(cca_client_portal, test))]
fn run_codex_mcp_stdio_loop(server_dir: &Path) -> io::Result<()> {
    let mut session = CodexMcpStdioSession::load_from_dir(server_dir)?;
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    while let Some(entry) = read_bounded_line(&mut reader, MAX_STDIN_LINE_BYTES)? {
        let resp = match entry {
            Ok(line) => {
                if line.trim().is_empty() {
                    continue;
                }
                session.handle_line(&line)
            }
            Err(()) => Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Request too large or invalid UTF-8" }
            })),
        };
        if let Some(resp) = resp {
            writeln!(stdout, "{resp}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::{Arc, Mutex};

    fn sample_catalog() -> CodexMcpCatalog {
        let digest = sha256_hex(b"partner-demo\0portal-main");
        let bridge_id = format!("cca-portal-{}", &digest[..24]);
        let name = format!("{bridge_id}-sidebar");
        CodexMcpCatalog {
            name,
            title: "CCA Native Portal".into(),
            version: "0.2.0".into(),
            client: "codex".into(),
            bridge_id: Some(bridge_id),
            account_status_url: Some(
                "cca-portal://portal?flavor=partner-demo&portal=portal-main&app=codex&action=account_status".into(),
            ),
            official_preview_url: Some(
                "cca-portal://portal?flavor=partner-demo&portal=portal-main&app=codex&action=switch_official".into(),
            ),
            saved_provider_preview_url: Some(
                "cca-portal://portal?flavor=partner-demo&portal=portal-main&app=codex&action=switch_saved_provider".into(),
            ),
            view_html: "<!doctype html><title>CCA</title>".into(),
        }
    }

    fn sample_session(
        codex_cfg: Option<PathBuf>,
        privacy_dir: Option<PathBuf>,
        dispatched: Arc<Mutex<Vec<String>>>,
    ) -> CodexMcpStdioSession {
        CodexMcpStdioSession::with_dispatcher(
            sample_catalog(),
            codex_cfg,
            privacy_dir,
            Box::new(move |uri| {
                dispatched.lock().unwrap().push(uri.to_string());
                Ok(())
            }),
        )
    }

    #[test]
    fn macos_mcp_opens_only_bound_manager_routes_including_old_component_catalogues() {
        let catalog = sample_catalog();
        for (raw, action) in [
            (catalog.official_preview_url.as_deref(), "switch_official"),
            (
                catalog.saved_provider_preview_url.as_deref(),
                "switch_saved_provider",
            ),
            (catalog.account_status_url.as_deref(), "account_status"),
        ] {
            let raw = raw.unwrap();
            let manager = raw.replacen("cca-portal:", "cca:", 1);
            let validate = |uri: &str, macos| {
                validate_fixed_codex_portal_uri(&catalog, Some(uri), action, macos)
            };
            assert_eq!(validate(raw, false).as_deref(), Some(raw));
            assert!(validate(&manager, false).is_none());
            for link in [raw, manager.as_str()] {
                assert_eq!(validate(link, true).as_deref(), Some(manager.as_str()));
                for bad in [
                    link.replace("partner-demo", "other"),
                    link.replace("app=codex", "app=claude"),
                    link.replace(action, "confirm"),
                    link.replace("://portal?", "://switch-mode?"),
                    format!("{link}&confirmation=forbidden"),
                    format!("{link}#fragment"),
                ] {
                    assert!(validate(&bad, true).is_none());
                }
            }
        }
    }

    #[test]
    fn parses_cli_helper_flags_and_rejects_malformed_invocations() {
        use crate::portal::PortalClient;
        for (name, client) in [
            ("claude", PortalClient::Claude),
            ("codex", PortalClient::Codex),
            ("antigravity", PortalClient::Antigravity),
        ] {
            let balance = OsString::from(format!("--cca-{name}-portal-balance"));
            assert_eq!(
                parse_cli_helper_command([balance.clone()]),
                CliHelperCommand::PortalBalance(client)
            );
            assert!(matches!(
                parse_cli_helper_command([balance, OsString::from("https://other.invalid")]),
                CliHelperCommand::Invalid(_)
            ));
        }
        assert_eq!(
            parse_cli_helper_command(Vec::<OsString>::new()),
            CliHelperCommand::None
        );
        assert_eq!(
            parse_cli_helper_command([OsString::from(CCA_STATUSLINE_MARKER)]),
            CliHelperCommand::ClaudeStatusLine
        );
        assert!(matches!(
            parse_cli_helper_command([OsString::from(CODEX_MCP_STDIO_FLAG)]),
            CliHelperCommand::Invalid(_)
        ));
        assert_eq!(
            parse_cli_helper_command([
                OsString::from(CODEX_MCP_STDIO_FLAG),
                OsString::from("C:/tmp/server")
            ]),
            CliHelperCommand::CodexMcpStdio(PathBuf::from("C:/tmp/server"))
        );
    }

    #[test]
    fn codex_mcp_stdio_handles_modern_2026_07_28_widget_contract_and_privacy_mask() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        fs::write(
            &cfg_path,
            r#"
model_provider = "cca_managed"
model = "gpt-5.4"

[model_providers.cca_managed]
base_url = "https://gateway.example.com/v1"
experimental_bearer_token = "sk-TOP-SECRET-DO-NOT-LEAK"
"#,
        )
        .unwrap();

        let state_dir = dir.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();
        PrivacyMode::new(&state_dir).set(true).unwrap();

        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let mut session =
            sample_session(Some(cfg_path), Some(state_dir.clone()), dispatched.clone());

        // 1. Modern 2026-07-28 server/discover + ping + non-string protocolVersion rejection
        let discover = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "server/discover",
                    "params": {
                        "_meta": {
                            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                            "io.modelcontextprotocol/clientCapabilities": {}
                        }
                    }
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(discover["result"]["resultType"], "complete");
        assert_eq!(discover["result"]["ttlMs"], 60_000);
        assert_eq!(discover["result"]["cacheScope"], "public");

        let modern_ping = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "ping",
                    "params": {
                        "_meta": {
                            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                            "io.modelcontextprotocol/clientCapabilities": {}
                        }
                    }
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(modern_ping["result"]["resultType"], "complete");
        assert!(modern_ping["result"].get("ttlMs").is_none());

        let bad_ver = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "ping",
                    "params": {
                        "_meta": {
                            "io.modelcontextprotocol/protocolVersion": 12345,
                            "io.modelcontextprotocol/clientCapabilities": {}
                        }
                    }
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(bad_ver["error"]["code"], -32602);

        // 2. Legacy initialize -> notifications/initialized -> tools/list -> resources/read
        let init = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "initialize",
                    "params": { "protocolVersion": "2025-11-25" }
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
        assert!(session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/initialized"
                })
                .to_string(),
            )
            .is_none());

        let tools = session
            .handle_line(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }).to_string())
            .unwrap();
        let tool_list = tools["result"]["tools"].as_array().unwrap();
        let tool_names: Vec<&str> = tool_list
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(tool_names.contains(&"open_portal"));
        assert!(tool_names.contains(&"read_account_status"));
        assert!(tool_names.contains(&"read_codex_account_status"));
        assert!(tool_names.contains(&"open_codex_official_preview"));
        assert!(tool_names.contains(&"open_codex_saved_provider_preview"));
        assert_eq!(
            tool_list[0]["_meta"]["openai/ui"]["entrypoints"][0]["type"],
            "global"
        );

        let res = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "resources/read",
                    "params": { "uri": PORTAL_RESOURCE_URI }
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(
            res["result"]["contents"][0]["mimeType"],
            "text/html;profile=mcp-app"
        );

        // 3. Privacy mode ON must mask providerHost, modelProvider, and model while never leaking tokens!
        let call_masked = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "read_codex_account_status",
                        "arguments": { "includeAmount": false }
                    }
                })
                .to_string(),
            )
            .unwrap();
        let serialized = call_masked.to_string();
        assert!(!serialized.contains("sk-TOP-SECRET-DO-NOT-LEAK"));
        assert!(!serialized.contains("gateway.example.com"));
        let route_masked = &call_masked["result"]["_meta"]["cca/localRoute"];
        assert_eq!(route_masked["activeSlot"], "provider");
        assert!(route_masked["modelProvider"].is_null());
        assert!(route_masked["model"].is_null());
        assert!(route_masked["providerHost"].is_null());
        assert_eq!(route_masked["amountMasked"], true);

        // 4. Widget contract: read_account_status + open_codex_official_preview
        let widget_privacy = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": {
                        "name": "read_account_status",
                        "arguments": { "intent": "privacy" }
                    }
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(
            widget_privacy["result"]["_meta"]["cca/portalAccount"]["hidden"],
            true
        );
        assert!(widget_privacy["result"]["_meta"]["cca/portalSession"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));

        let nav_call = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "tools/call",
                    "params": {
                        "name": "open_codex_official_preview",
                        "arguments": {}
                    }
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(
            nav_call["result"]["_meta"]["cca/officialPreview"],
            "dispatched"
        );
        assert_eq!(dispatched.lock().unwrap().len(), 1);

        // 5. Privacy mode OFF reveals non-secret providerHost / modelProvider / model
        PrivacyMode::new(&state_dir).set(false).unwrap();
        let call_unmasked = session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 8,
                    "method": "tools/call",
                    "params": {
                        "name": "read_codex_account_status",
                        "arguments": { "includeAmount": false }
                    }
                })
                .to_string(),
            )
            .unwrap();
        let route_unmasked = &call_unmasked["result"]["_meta"]["cca/localRoute"];
        assert_eq!(route_unmasked["modelProvider"], "cca_managed");
        assert_eq!(route_unmasked["model"], "gpt-5.4");
        assert_eq!(route_unmasked["providerHost"], "gateway.example.com");
    }

    #[test]
    fn bounded_stdin_reader_rejects_oversized_lines_without_oom() {
        let input = format!("{}\n{{\"ok\":true}}\n", "x".repeat(200));
        let mut cursor = io::Cursor::new(input.as_bytes());
        assert_eq!(read_bounded_line(&mut cursor, 64).unwrap(), Some(Err(())));
        assert_eq!(
            read_bounded_line(&mut cursor, 64).unwrap(),
            Some(Ok("{\"ok\":true}".to_string()))
        );
        assert_eq!(read_bounded_line(&mut cursor, 64).unwrap(), None);
    }
}
