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
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use workbench::{
    claude_code_settings_path_readonly, default_codex_config_path, format_claude_statusline,
    is_symlink_or_reparse, read_local_codex_route_summary, ClaudeStatusLineInput, PrivacyMode,
    SharedStateRoot, CCA_STATUSLINE_MARKER,
};

pub const CODEX_MCP_STDIO_FLAG: &str = "--cca-codex-mcp-stdio";
const MCP_MODERN: &str = "2026-07-28";
const MCP_LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const PORTAL_RESOURCE_URI: &str = "ui://cca-portal/catalog.html";

#[derive(Debug, PartialEq, Eq)]
pub enum CliHelperCommand {
    None,
    ClaudeStatusLine,
    CodexMcpStdio(PathBuf),
}

/// Inspect process arguments (skipping argv[0]) for embedded zero-GUI CLI helper modes.
pub fn parse_cli_helper_command(args: impl IntoIterator<Item = OsString>) -> CliHelperCommand {
    let mut iter = args.into_iter();
    let Some(first) = iter.next() else {
        return CliHelperCommand::None;
    };
    let first_str = first.to_string_lossy();
    if first_str == CCA_STATUSLINE_MARKER {
        return CliHelperCommand::ClaudeStatusLine;
    }
    if first_str == CODEX_MCP_STDIO_FLAG {
        if let Some(dir) = iter.next() {
            return CliHelperCommand::CodexMcpStdio(PathBuf::from(dir));
        }
    }
    CliHelperCommand::None
}

/// Dispatch an embedded CLI helper mode before Tauri initializes any GUI runtime.
/// Returns `true` if a helper mode ran and the process should exit immediately.
pub fn maybe_run_cli_helper(args: impl IntoIterator<Item = OsString>) -> bool {
    match parse_cli_helper_command(args) {
        CliHelperCommand::None => false,
        CliHelperCommand::ClaudeStatusLine => {
            let mut stdin_buf = String::new();
            let _ = io::stdin().take(65_536).read_to_string(&mut stdin_buf);
            let line = render_claude_statusline_from_disk(&stdin_buf);
            let _ = writeln!(io::stdout(), "{line}");
            true
        }
        CliHelperCommand::CodexMcpStdio(server_dir) => {
            let _ = run_codex_mcp_stdio_loop(&server_dir);
            true
        }
    }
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
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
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
    pub view_html: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpPhase {
    New,
    Negotiated,
    Ready,
}

/// Pure-Rust, zero-Node, zero-resident-CCA MCP JSON-RPC 2.0 stdio session for Codex Desktop.
pub struct CodexMcpStdioSession {
    catalog: CodexMcpCatalog,
    codex_config_path: Option<PathBuf>,
    privacy_state_dir: Option<PathBuf>,
    phase: McpPhase,
}

impl CodexMcpStdioSession {
    pub fn new(
        catalog: CodexMcpCatalog,
        codex_config_path: Option<PathBuf>,
        privacy_state_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            catalog,
            codex_config_path,
            privacy_state_dir,
            phase: McpPhase::New,
        }
    }

    pub fn load_from_dir(server_dir: &Path) -> io::Result<Self> {
        let catalog_path = server_dir.join("catalog.json");
        let view_path = server_dir.join("view.html");
        if is_symlink_or_reparse(&catalog_path).unwrap_or(true)
            || is_symlink_or_reparse(&view_path).unwrap_or(true)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing symlinked MCP catalog assets",
            ));
        }
        let catalog_json: Value = serde_json::from_slice(&fs::read(&catalog_path)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let view_html = fs::read_to_string(&view_path)?;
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

    fn serve(&self, method: &str, params: &Value) -> Result<Value, (i64, &'static str)> {
        match method {
            "tools/list" => {
                if params.get("cursor").is_some_and(|v| !v.is_null()) {
                    return Err((-32602, "Invalid parameters"));
                }
                Ok(json!({
                    "tools": [self.open_portal_tool(), self.account_status_tool()]
                }))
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
                    let summary = read_local_codex_route_summary(self.codex_config_path.as_deref());
                    let provider_host =
                        provider_host_from_base_url(summary.provider_base_url.as_deref());
                    let amount_masked = privacy_on || !include_amount;
                    return Ok(json!({
                        "content": [],
                        "_meta": {
                            "cca/localRoute": {
                                "activeSlot": summary.active_slot,
                                "modelProvider": summary.model_provider,
                                "model": summary.model,
                                "providerHost": provider_host,
                                "amountMasked": amount_masked,
                                "amountDisplay": Value::Null,
                                "selfContainedNative": true
                            }
                        }
                    }));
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
            let requested = requested_val.as_str().unwrap_or("");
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

fn run_codex_mcp_stdio_loop(server_dir: &Path) -> io::Result<()> {
    let mut session = CodexMcpStdioSession::load_from_dir(server_dir)?;
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = session.handle_line(&line) {
            writeln!(stdout, "{resp}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_session(
        codex_cfg: Option<PathBuf>,
        privacy_dir: Option<PathBuf>,
    ) -> CodexMcpStdioSession {
        CodexMcpStdioSession::new(
            CodexMcpCatalog {
                name: "cca-codex-native".into(),
                title: "CCA Native Portal".into(),
                version: "0.2.0".into(),
                view_html: "<!doctype html><title>CCA</title>".into(),
            },
            codex_cfg,
            privacy_dir,
        )
    }

    #[test]
    fn parses_cli_helper_flags() {
        assert_eq!(
            parse_cli_helper_command(Vec::<OsString>::new()),
            CliHelperCommand::None
        );
        assert_eq!(
            parse_cli_helper_command([OsString::from(CCA_STATUSLINE_MARKER)]),
            CliHelperCommand::ClaudeStatusLine
        );
        assert_eq!(
            parse_cli_helper_command([
                OsString::from(CODEX_MCP_STDIO_FLAG),
                OsString::from("C:/tmp/server")
            ]),
            CliHelperCommand::CodexMcpStdio(PathBuf::from("C:/tmp/server"))
        );
    }

    #[test]
    fn codex_mcp_stdio_handles_modern_2026_07_28_and_legacy_lifecycle_with_zero_key_leak() {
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

        let mut session = sample_session(Some(cfg_path), Some(state_dir));

        // 1. Modern 2026-07-28 server/discover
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
        assert_eq!(tool_list.len(), 2);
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

        // 3. Self-contained local route inspection enforces privacy mask and never leaks token
        let call = session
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
        let serialized = call.to_string();
        assert!(!serialized.contains("sk-TOP-SECRET-DO-NOT-LEAK"));
        let route = &call["result"]["_meta"]["cca/localRoute"];
        assert_eq!(route["activeSlot"], "provider");
        assert_eq!(route["modelProvider"], "cca_managed");
        assert_eq!(route["providerHost"], "gateway.example.com");
        assert_eq!(route["amountMasked"], true);
        assert_eq!(route["selfContainedNative"], true);
    }
}
