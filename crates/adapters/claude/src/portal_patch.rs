//! Windows-only Claude Desktop (`18.35363+`) in-process portal surface anchor verifier
//! and pure-ASAR patch planner:
//! - Main-process hook via `.vite/build/launcher.js` -> `.vite/build/cca-claude-portal-main.cjs`:
//!   leaves native application/tray menus untouched and provides IPC + same-window-bounds
//!   1P <-> 3P relaunch (`deploymentMode` in `<Claude-3p>/claude_desktop_config.json` +
//!   `--claude-first-party-sign-in` / `--restarted-by-app`, preserving `window-state.json` and
//!   1P cookies). Runs BEFORE `require("./index.pre.js")`, outside V8 `.jsc` compile cache scope,
//!   and independent of Vite chunk hashes or UI locale.
//! - 3P sidebar footer via `.vite/build/mainView.js` (Shadow DOM pill mounted ONLY on local 3P
//!   non-`https:` renderer, wired to main-process IPC for masked state & confirmed mode switch).
//!
//! Hard platform safety rule:
//! - Windows ONLY (Squirrel installer or MSIX portable clone with `Claude.exe` PE Integrity sync).
//! - Explicitly REFUSED on macOS `.app` because ad-hoc re-signing after ASAR modification strips
//!   Apple's restricted `com.apple.security.virtualization` entitlement (breaking Cowork VM) and
//!   Team-ID-bound Keychain access groups.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::Path;

use asar_core::{AsarPatchSpec, ParsedAsar, ReplacementSink};
use serde::{Deserialize, Serialize};

use crate::{ClaudeError, Result};

pub const CCA_CLAUDE_PORTAL_BEGIN: &str = "/* CCA_CLAUDE_PORTAL_BEGIN */";
pub const CCA_CLAUDE_PORTAL_END: &str = "/* CCA_CLAUDE_PORTAL_END */";
pub const CLAUDE_LAUNCHER_ENTRY: &str = ".vite/build/launcher.js";
pub const CLAUDE_MAIN_VIEW_PRELOAD: &str = ".vite/build/mainView.js";
pub const CLAUDE_PORTAL_MAIN_MODULE_ENTRY: &str = ".vite/build/cca-claude-portal-main.cjs";
pub const CLAUDE_PORTAL_CONFIG_ENTRY: &str = ".vite/build/cca-claude-portal-config.json";

const TRAY_BUILD_TEMPLATE_MARKER: &str = ".Menu.buildFromTemplate(";
const APP_MENU_SET_MARKER: &str = "setApplicationMenu";
const SKIP_WINDOW_BOUNDS_MARKER: &str = "skipWindowBoundsReset";
#[path = "../../shared/portal_compat.rs"]
mod portal_compat;
#[path = "../../shared/portal_menu.rs"]
mod portal_menu;
pub use portal_compat::PluginProbe;
use portal_compat::{embedded, parsed_js, unique};

const PORTAL_MAIN_CJS: &str = concat!(
    include_str!("../../shared/portal-main-helpers.cjs"),
    "\n",
    include_str!("portal/models.cjs"),
    "\n",
    include_str!("portal/main.cjs"),
);
mod model_hooks;
// Keep the endpoint in the saved config for the key editor and future upgrades.
// Never expose model routing or group management without all native hooks.
fn portal_main(models: &model_hooks::ModelPlan) -> &'static [u8] {
    if models.active {
        PORTAL_MAIN_CJS.as_bytes()
    } else {
        concat!(
            include_str!("../../shared/portal-main-helpers.cjs"),
            "\n",
            include_str!("portal/main.cjs"),
        )
        .as_bytes()
    }
}
const PORTAL_WIDGET_JS: &str = include_str!("../../shared/portal-widget.js");
const PORTAL_PRELOAD_JS: &str = include_str!("portal/preload.js");
const MAIN_STUB: &[u8] = b"\"use strict\";\nmodule.exports = {};\n";
const EMPTY_CONFIG: &[u8] = b"{}\n";

fn contains_sentinel_marker(raw: &str) -> bool {
    [
        CCA_CLAUDE_PORTAL_BEGIN,
        CCA_CLAUDE_PORTAL_END,
        "CCA_I18N_BEGIN",
        "CCA_I18N_END",
        "CCA_AG_PORTAL_BEGIN",
        "CCA_AG_PORTAL_END",
    ]
    .iter()
    .any(|m| raw.contains(m))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePortalWebAction {
    pub id: String,
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePortalConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_custom_endpoints: bool,
    /// Native plugin path and SHA-256, only supplied by the native installer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance_helper: Option<(String, String)>,
    pub brand_name: String,
    pub website_url: Option<String>,
    pub allow_mode_relaunch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_icon_data_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ClaudePortalWebAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePortalSurfaceReport {
    pub launcher_entry: String,
    pub main_view_preload: String,
    pub main_process_chunk: String,
    pub has_tray_anchor: bool,
    pub has_app_menu_anchor: bool,
    pub has_window_bounds_relaunch_anchor: bool,
    pub already_installed: bool,
}

#[derive(Debug, Clone)]
pub struct ClaudePortalPatchPlan {
    pub spec: AsarPatchSpec,
    pub report: ClaudePortalSurfaceReport,
    pub already_up_to_date: bool,
    pub touched_entries: Vec<String>,
    pub analysis_degradations: Vec<String>,
}

fn validate_https_website_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || contains_sentinel_marker(trimmed)
    {
        return Err(ClaudeError::InvalidPack("门户网址包含非法字符。".into()));
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err(ClaudeError::InvalidPack("门户网址必须使用 HTTPS。".into()));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(ClaudeError::InvalidPack(
            "门户网址缺少有效主机名或包含不允许的凭据段。".into(),
        ));
    }
    if !endpoint_policy::is_public_authority(authority) {
        return Err(ClaudeError::InvalidPack(
            "门户网址主机名无效或非公网地址。".into(),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_config(config: &ClaudePortalConfig) -> Result<ClaudePortalConfig> {
    if let Some((exe, digest)) = &config.balance_helper {
        if !adapter_shared::valid_helper(exe, digest) || contains_sentinel_marker(exe) {
            return Err(ClaudeError::InvalidPack(
                "余额查询需要工作台的绝对路径和小写 SHA-256 摘要。".into(),
            ));
        }
    }
    let brand_name = config.brand_name.trim().to_string();
    if !adapter_shared::valid_label(&brand_name, contains_sentinel_marker) {
        return Err(ClaudeError::InvalidPack(
            "门户品牌名称无效或包含非法标记。".into(),
        ));
    }
    let website_url = match config.website_url.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(validate_https_website_url(raw)?),
        _ => None,
    };
    let badge_icon_data_url = match config.badge_icon_data_url.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if !adapter_shared::valid_icon(trimmed, contains_sentinel_marker) {
                return Err(ClaudeError::InvalidPack(
                    "门户图标必须是安全的内联 SVG/PNG Data URL。".into(),
                ));
            }
            Some(trimmed.to_string())
        }
        _ => None,
    };
    let theme_accent = match config.theme_accent.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if !adapter_shared::valid_color(trimmed) {
                return Err(ClaudeError::InvalidPack(
                    "门户主题色必须是 6 位十六进制颜色值。".into(),
                ));
            }
            Some(trimmed.to_string())
        }
        _ => None,
    };
    if config.actions.len() > 6 {
        return Err(ClaudeError::InvalidPack(
            "门户快捷链接数量超出上限（最多 6 项）。".into(),
        ));
    }
    let mut actions = Vec::with_capacity(config.actions.len());
    for action in &config.actions {
        let id = action.id.trim().to_string();
        let label = action.label.trim().to_string();
        if !adapter_shared::valid_label(&id, contains_sentinel_marker)
            || !adapter_shared::valid_label(&label, contains_sentinel_marker)
        {
            return Err(ClaudeError::InvalidPack(
                "门户快捷链接包含非法标识、标签或保留哨兵标记。".into(),
            ));
        }
        let url = validate_https_website_url(&action.url)?;
        actions.push(ClaudePortalWebAction { id, label, url });
    }
    if !adapter_shared::valid_model_auth(
        config.model_endpoint.as_deref(),
        config.validation_protocol.as_deref(),
    ) {
        return Err(ClaudeError::InvalidPack("模型端点或认证协议无效。".into()));
    }
    Ok(ClaudePortalConfig {
        validation_protocol: config.validation_protocol.clone(),
        model_endpoint: config
            .model_endpoint
            .as_deref()
            .map(validate_https_website_url)
            .transpose()?,
        allow_custom_endpoints: config.allow_custom_endpoints,
        balance_helper: config.balance_helper.clone(),
        brand_name,
        website_url,
        allow_mode_relaunch: config.allow_mode_relaunch,
        badge_icon_data_url,
        theme_accent,
        actions,
    })
}

const PORTAL_MARKER: adapter_shared::Sentinel<'static> = adapter_shared::Sentinel {
    begin: CCA_CLAUDE_PORTAL_BEGIN,
    end: CCA_CLAUDE_PORTAL_END,
};

fn strip_claude_portal_sentinels(source: &str, launcher: bool) -> Result<String> {
    let edges = if launcher {
        adapter_shared::Edges::Trailing
    } else {
        adapter_shared::Edges::Leading
    };
    PORTAL_MARKER
        .strip(source, edges)
        .map_err(|_| ClaudeError::InvalidPack("检测到损坏的 CCA_CLAUDE_PORTAL 哨兵块。".into()))
}

// Only a standalone, top-level require is a safe place to prepend a statement.
// A string literal, comment or a conditional/nested require is not a launch site.
fn launcher_position(clean: &str) -> Result<usize> {
    use oxc_ast::ast::{Argument, Expression, Statement};
    let missing =
        || ClaudeError::InvalidPack("launcher.js 未能唯一匹配 index.pre.js 启动入口。".into());
    let arena = oxc_allocator::Allocator::default();
    let script = parsed_js(&arena, clean).ok_or_else(missing)?;
    unique(script.program.body.iter().filter_map(|statement| {
        let Statement::ExpressionStatement(expr) = statement else {
            return None;
        };
        let Expression::CallExpression(call) = &expr.expression else {
            return None;
        };
        let [Argument::StringLiteral(path)] = call.arguments.as_slice() else {
            return None;
        };
        (!call.optional
            && matches!(&call.callee, Expression::Identifier(id) if id.name == "require")
            && matches!(
                path.value.as_str(),
                Some("./index.pre.js" | "./index.pre.cjs")
            ))
        .then_some(expr.span.start as usize)
    }))
    .ok_or_else(missing)
}

fn patch_launcher(source: &str) -> Result<String> {
    let clean = strip_claude_portal_from_launcher(source)?;
    let pos = launcher_position(&clean)?;
    let hook = PORTAL_MARKER.wrap(
        r#"try{require("./cca-claude-portal-main.cjs")}catch{}"#,
        adapter_shared::Edges::Trailing,
    );
    let mut out = String::with_capacity(clean.len() + hook.len());
    out.push_str(&clean[..pos]);
    out.push_str(&hook);
    out.push_str(&clean[pos..]);
    Ok(out)
}

const VIEW_PATHS: [&str; 3] = [
    CLAUDE_MAIN_VIEW_PRELOAD,
    ".vite/build/mainView.cjs",
    ".vite/build/mainView.mjs",
];

fn view_entry(parsed: &ParsedAsar) -> Result<&'static str> {
    unique(VIEW_PATHS.into_iter().filter(|name| embedded(parsed, name)))
        .ok_or_else(|| ClaudeError::InvalidPack("无法唯一识别 Claude mainView 预加载入口。".into()))
}

fn module_preload(parsed: &ParsedAsar, path: &str, source: &str) -> bool {
    if path.ends_with(".mjs") {
        return true;
    }
    if path.ends_with(".cjs") {
        return false;
    }
    for filename in [
        ".vite/build/package.json",
        ".vite/package.json",
        "package.json",
    ] {
        if let Ok(data) = parsed.read_entry_utf8(filename) {
            if let Ok(doc) = serde_json::from_str::<serde_json::Value>(&data) {
                if doc["type"] == "module" {
                    return true;
                }
                if doc["type"] == "commonjs" {
                    return false;
                }
            }
            break;
        }
    }
    parsed_js(&oxc_allocator::Allocator::default(), source)
        .is_some_and(|p| p.program.source_type.is_module())
}

fn patch_preload(source: &str, config: Option<&ClaudePortalConfig>) -> Result<String> {
    inject_preload(source, config, false)
}

fn preload_for(
    parsed: &ParsedAsar,
    view: &str,
    source: &str,
    config: Option<&ClaudePortalConfig>,
) -> Result<String> {
    if module_preload(parsed, view, source) {
        inject_preload(source, config, true)
    } else {
        patch_preload(source, config)
    }
}

fn inject_preload(
    source: &str,
    config: Option<&ClaudePortalConfig>,
    module: bool,
) -> Result<String> {
    let clean = strip_claude_portal_from_preload(source)?;
    if !portal_compat::valid_preload(&clean, true) {
        return Err(ClaudeError::InvalidPack(
            "mainView.js 缺少 contextBridge 入口特征。".into(),
        ));
    }
    let preload = config.map(|cfg| {
        portal_menu::preload(
            PORTAL_PRELOAD_JS,
            &cfg.brand_name,
            cfg.actions
                .iter()
                .map(|a| (a.id.as_str(), a.label.as_str())),
        )
    });
    let preload = preload.as_deref().unwrap_or(PORTAL_PRELOAD_JS);
    let injected = if module {
        if clean.contains("__ccaClaudeElectron") {
            return Err(ClaudeError::InvalidPack(
                "Claude ESM 预加载标识冲突。".into(),
            ));
        }
        let cjs = r#"const electron = typeof require === "function" ? (() => { try { return require("electron"); } catch { return null; } })() : null;"#;
        if preload.matches(cjs).count() != 1 {
            return Err(ClaudeError::InvalidPack(
                "Claude ESM 预加载模板异常。".into(),
            ));
        }
        let esm = preload.replacen(cjs, "const electron = __ccaClaudeElectron;", 1);
        format!("import * as __ccaClaudeElectron from \"electron\";\n{PORTAL_WIDGET_JS}\n{esm}")
    } else {
        format!("{PORTAL_WIDGET_JS}\n{preload}")
    };
    Ok(render_preload(&clean, Some(&injected)))
}
pub(crate) fn render_preload(clean: &str, payload: Option<&str>) -> String {
    let mut text = clean.to_owned();
    if let Some(payload) = payload {
        text.push_str(&PORTAL_MARKER.wrap(payload, adapter_shared::Edges::Leading));
    }
    text
}

fn portal_entries(parsed: &ParsedAsar) -> Result<(String, String)> {
    let preload = view_entry(parsed)?;
    if crate::syntax::bytecode(parsed, preload)
        || crate::syntax::bytecode(parsed, CLAUDE_LAUNCHER_ENTRY)
    {
        return Err(ClaudeError::InvalidPack(
            "Claude 门户核心入口已由字节码接管。".into(),
        ));
    }
    let read = |path: &str| {
        if !embedded(parsed, path) {
            return Err(ClaudeError::InvalidPack(format!("归档缺少内嵌入口 {path}")));
        }
        parsed
            .read_entry_utf8(path)
            .map_err(|_| ClaudeError::InvalidPack(format!("无法读取 {path}")))
    };
    let launcher = read(CLAUDE_LAUNCHER_ENTRY)?;
    if !portal_compat::commonjs_host(parsed, CLAUDE_LAUNCHER_ENTRY, &launcher) {
        return Err(ClaudeError::InvalidPack(
            "当前主进程加载器不能安全使用门户所需的 CommonJS 接口。".into(),
        ));
    }
    Ok((launcher, read(preload)?))
}

/// Preflight the same mandatory launch and renderer surfaces as the planner.
/// No optional menu scan, network or process discovery is required.
pub fn probe_plugin(path: &Path) -> Result<PluginProbe> {
    probe_archive(&asar_core::open_header(path)?, None)
}

/// Also check the configuration the current manager would install, including its pin.
pub fn probe_plugin_for_config(path: &Path, expected: &ClaudePortalConfig) -> Result<PluginProbe> {
    probe_archive(&asar_core::open_header(path)?, Some(expected))
}

fn probe_archive(
    parsed: &ParsedAsar,
    expected: Option<&ClaudePortalConfig>,
) -> Result<PluginProbe> {
    let expected = expected.map(validate_config).transpose()?;
    let (launcher, preload) = portal_entries(parsed)?;
    let next_launcher = patch_launcher(&launcher)?;
    let damaged = || ClaudeError::InvalidPack("Claude 配置插件文件或标记不完整。".into());
    let installed = launcher.contains(CCA_CLAUDE_PORTAL_BEGIN);
    if installed != preload.contains(CCA_CLAUDE_PORTAL_BEGIN)
        || [&launcher, &preload]
            .iter()
            .any(|s| s.matches(CCA_CLAUDE_PORTAL_BEGIN).count() > 1)
    {
        return Err(damaged());
    }
    if !installed
        && parsed.entry(CLAUDE_PORTAL_MAIN_MODULE_ENTRY).is_none()
        && parsed.entry(CLAUDE_PORTAL_CONFIG_ENTRY).is_none()
    {
        preload_for(parsed, view_entry(parsed)?, &preload, None)?;
        return Ok(PluginProbe::default());
    }
    if !embedded(parsed, CLAUDE_PORTAL_MAIN_MODULE_ENTRY)
        || !embedded(parsed, CLAUDE_PORTAL_CONFIG_ENTRY)
    {
        return Err(damaged());
    }
    let main = parsed.read_entry_bytes(CLAUDE_PORTAL_MAIN_MODULE_ENTRY)?;
    let config = parsed.read_entry_bytes(CLAUDE_PORTAL_CONFIG_ENTRY)?;
    if !installed {
        return (main == MAIN_STUB && config == EMPTY_CONFIG)
            .then(PluginProbe::default)
            .ok_or_else(damaged);
    }
    let config: ClaudePortalConfig = serde_json::from_slice(&config).map_err(|_| damaged())?;
    validate_config(&config).map_err(|_| damaged())?;
    let next_preload = preload_for(parsed, view_entry(parsed)?, &preload, Some(&config))?;
    if main.is_empty() || main == MAIN_STUB || !launcher.contains("./cca-claude-portal-main.cjs") {
        return Err(damaged());
    }
    let models = model_hooks::plan(parsed, model_hooks::enabled(&config))?;
    Ok(PluginProbe {
        installed,
        outdated: expected.as_ref().is_some_and(|wanted| wanted != &config)
            || launcher != next_launcher
            || preload != next_preload
            || main != portal_main(&models)
            || !models.edits.is_empty(),
    })
}

/// Locate `.vite/build/launcher.js`, `.vite/build/mainView.js`, and the unique main-process
/// chunk inside Claude Desktop `app.asar` containing the system tray (`Reset Window Position` +
/// `Exit` + `Menu.buildFromTemplate`), `setApplicationMenu`, and `skipWindowBoundsReset` relaunch
/// logic without hardcoding Vite chunk hashes.
pub fn inspect_claude_portal_surfaces(parsed: &ParsedAsar) -> Result<ClaudePortalSurfaceReport> {
    let (launcher, preload) = portal_entries(parsed)?;
    patch_launcher(&launcher)?;
    preload_for(parsed, view_entry(parsed)?, &preload, None)?;
    Ok(surface_report(parsed, &launcher, &preload, true))
}

fn surface_report(
    parsed: &ParsedAsar,
    launcher: &str,
    preload: &str,
    diagnostics: bool,
) -> ClaudePortalSurfaceReport {
    let mut matched_chunks = Vec::new();
    for entry in parsed.entries() {
        if entry.unpacked || entry.is_symlink {
            continue;
        }
        let rel = entry.relative_path.as_str();
        // Detailed diagnostics may examine every chunk. Installation needs
        // only the entry chunk named by the launcher or the stock index chunk.
        if !rel.starts_with(".vite/build/")
            || !rel.ends_with(".js")
            || (!diagnostics
                && !rel.starts_with(".vite/build/index.chunk-")
                && !launcher.contains(rel.trim_start_matches(".vite/build/")))
        {
            continue;
        }
        let Ok(src) = parsed.read_entry_utf8(rel) else {
            continue;
        };
        let has_tray = src.contains(TRAY_BUILD_TEMPLATE_MARKER);
        let has_app_menu = src.contains(APP_MENU_SET_MARKER);
        let has_relaunch = src.contains(SKIP_WINDOW_BOUNDS_MARKER);
        if has_tray && has_relaunch {
            matched_chunks.push((rel.to_string(), has_app_menu));
        }
    }

    let (
        main_process_chunk,
        has_tray_anchor,
        has_app_menu_anchor,
        has_window_bounds_relaunch_anchor,
    ) = if matched_chunks.len() == 1 {
        let (chunk, app_menu) = matched_chunks.remove(0);
        (chunk, true, app_menu, true)
    } else {
        (String::new(), false, false, false)
    };

    ClaudePortalSurfaceReport {
        launcher_entry: CLAUDE_LAUNCHER_ENTRY.into(),
        main_view_preload: view_entry(parsed)
            .unwrap_or(CLAUDE_MAIN_VIEW_PRELOAD)
            .into(),
        main_process_chunk,
        has_tray_anchor,
        has_app_menu_anchor,
        has_window_bounds_relaunch_anchor,
        already_installed: launcher.contains(CCA_CLAUDE_PORTAL_BEGIN)
            || preload.contains(CCA_CLAUDE_PORTAL_BEGIN),
    }
}

/// Build an idempotent Windows-only pure-ASAR portal patch plan for Claude Desktop `18.35363+`
/// in memory. Caller MUST sync `Claude.exe` embedded PE ASAR integrity hash when writing to disk!
pub fn build_claude_portal_patch_plan(
    asar_bytes: &[u8],
    config: &ClaudePortalConfig,
) -> Result<ClaudePortalPatchPlan> {
    plan_claude_portal_with(config, &asar_core::memory_replacement, || {
        Ok(asar_core::parse_asar_bytes(asar_bytes.to_vec())?)
    })
}

/// File-backed variant using `open_header` + replacement sink to keep memory bounded on large ASARs.
pub fn plan_claude_portal_file(
    asar_path: &Path,
    config: &ClaudePortalConfig,
    sink: &ReplacementSink<'_>,
) -> Result<ClaudePortalPatchPlan> {
    plan_claude_portal_with(config, sink, || Ok(asar_core::open_header(asar_path)?))
}

/// Resolve launcher, main-view and optional model hooks on the same
/// language-adjusted view. Neither planner writes an intermediate ASAR.
pub fn plan_on_view(
    view: &ParsedAsar,
    config: &ClaudePortalConfig,
    sink: &ReplacementSink<'_>,
) -> Result<ClaudePortalPatchPlan> {
    plan_claude_portal_with(config, sink, || Ok(view.clone()))
}

pub fn reapply_on_view(
    live: &ParsedAsar,
    view: &ParsedAsar,
    sink: &ReplacementSink<'_>,
) -> Result<AsarPatchSpec> {
    if !probe_archive(live, None)?.installed {
        return Err(ClaudeError::InvalidPack("Claude 门户未安装。".into()));
    }
    let config: ClaudePortalConfig =
        serde_json::from_slice(&live.read_entry_bytes(CLAUDE_PORTAL_CONFIG_ENTRY)?)
            .map_err(|error| ClaudeError::InvalidPack(error.to_string()))?;
    Ok(plan_on_view(view, &config, sink)?.spec)
}

fn plan_claude_portal_with(
    config: &ClaudePortalConfig,
    sink: &ReplacementSink<'_>,
    open: impl FnOnce() -> Result<ParsedAsar>,
) -> Result<ClaudePortalPatchPlan> {
    if cfg!(target_os = "macos") {
        return Err(ClaudeError::InvalidPack(
            "macOS Claude.app 禁止 ASAR 重签注入（会破坏 Cowork 虚拟化权限）；请使用 Remote MCP 与 macOS Services。".into(),
        ));
    }
    let validated = validate_config(config)?;
    let parsed = open()?;
    let (launcher_orig, preload_orig) = portal_entries(&parsed)?;
    let launcher_next = patch_launcher(&launcher_orig)?;
    let view = view_entry(&parsed)?;
    let preload_next = preload_for(&parsed, view, &preload_orig, Some(&validated))?;
    let report = surface_report(&parsed, &launcher_orig, &preload_orig, false);

    let config_bytes = serde_json::to_vec_pretty(&validated)
        .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?;

    let main_mod_exists = parsed.entry(CLAUDE_PORTAL_MAIN_MODULE_ENTRY).is_some();
    let existing_main_mod = if main_mod_exists {
        parsed
            .read_entry_bytes(CLAUDE_PORTAL_MAIN_MODULE_ENTRY)
            .ok()
    } else {
        None
    };
    let config_exists = parsed.entry(CLAUDE_PORTAL_CONFIG_ENTRY).is_some();
    let existing_config = if config_exists {
        parsed.read_entry_bytes(CLAUDE_PORTAL_CONFIG_ENTRY).ok()
    } else {
        None
    };

    let hooks = model_hooks::plan(&parsed, model_hooks::enabled(&validated))?;
    let analysis_degradations = if model_hooks::enabled(&validated) && !hooks.active {
        vec![if hooks.shadowed {
            "model_hooks:bytecode"
        } else {
            "model_hooks:incomplete"
        }
        .into()]
    } else {
        Vec::new()
    };
    let main = portal_main(&hooks);
    let already_up_to_date = hooks.edits.is_empty()
        && launcher_next == launcher_orig
        && preload_next == preload_orig
        && existing_main_mod.as_deref() == Some(main)
        && existing_config.as_deref() == Some(config_bytes.as_slice());

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    if !already_up_to_date {
        spec.replace_output(CLAUDE_LAUNCHER_ENTRY, launcher_next.into_bytes(), sink)?;
        spec.replace_output(view, preload_next.into_bytes(), sink)?;

        let main_mod_payload = sink(main.to_vec())?;
        if main_mod_exists {
            spec.replacements
                .insert(CLAUDE_PORTAL_MAIN_MODULE_ENTRY.into(), main_mod_payload);
        } else {
            spec.insertions
                .insert(CLAUDE_PORTAL_MAIN_MODULE_ENTRY.into(), main_mod_payload);
        }

        let config_payload = sink(config_bytes)?;
        if config_exists {
            spec.replacements
                .insert(CLAUDE_PORTAL_CONFIG_ENTRY.into(), config_payload);
        } else {
            spec.insertions
                .insert(CLAUDE_PORTAL_CONFIG_ENTRY.into(), config_payload);
        }
    }

    let mut touched_entries = vec![
        CLAUDE_LAUNCHER_ENTRY.into(),
        view.into(),
        CLAUDE_PORTAL_MAIN_MODULE_ENTRY.into(),
        CLAUDE_PORTAL_CONFIG_ENTRY.into(),
    ];
    for (name, data) in hooks.edits {
        spec.replace_output(&name, data, sink)?;
        touched_entries.push(name);
    }
    Ok(ClaudePortalPatchPlan {
        spec,
        report,
        already_up_to_date,
        touched_entries,
        analysis_degradations,
    })
}

/// Inspect whether a Claude `app.asar` currently contains CCA portal sentinels or bundled helper.
pub fn inspect_claude_portal_installed(asar_path: &Path) -> Result<bool> {
    let parsed = asar_core::open_header(asar_path)?;
    inspect_claude_portal_in_archive(&parsed)
}

pub fn inspect_claude_portal_in_archive(parsed: &asar_core::ParsedAsar) -> Result<bool> {
    let has_launcher_sentinel = parsed
        .read_entry_utf8(CLAUDE_LAUNCHER_ENTRY)
        .map(|s| s.contains(CCA_CLAUDE_PORTAL_BEGIN))
        .unwrap_or(false);
    if has_launcher_sentinel {
        return Ok(true);
    }
    let has_preload_sentinel = VIEW_PATHS.iter().any(|view| {
        parsed
            .read_entry_utf8(view)
            .map(|s| s.contains(CCA_CLAUDE_PORTAL_BEGIN))
            .unwrap_or(false)
    });
    Ok(has_preload_sentinel)
}

/// Build a strip-only patch plan that removes all `CCA_CLAUDE_PORTAL` sentinels and neutralizes
/// the helper module while preserving any localization edits in `app.asar`.
pub fn plan_claude_portal_strip_file(
    asar_path: &Path,
    sink: &ReplacementSink<'_>,
) -> Result<ClaudePortalPatchPlan> {
    let parsed = asar_core::open_header(asar_path)?;
    let view = view_entry(&parsed)?;
    let report = inspect_claude_portal_surfaces(&parsed).unwrap_or(ClaudePortalSurfaceReport {
        launcher_entry: CLAUDE_LAUNCHER_ENTRY.into(),
        main_view_preload: view.into(),
        main_process_chunk: String::new(),
        has_tray_anchor: false,
        has_app_menu_anchor: false,
        has_window_bounds_relaunch_anchor: false,
        already_installed: true,
    });
    let launcher_orig = parsed
        .read_entry_utf8(CLAUDE_LAUNCHER_ENTRY)
        .map_err(|_| ClaudeError::InvalidPack("无法读取 launcher.js".into()))?;
    let preload_orig = parsed
        .read_entry_utf8(view)
        .map_err(|_| ClaudeError::InvalidPack("无法读取 mainView.js".into()))?;

    let launcher_next = strip_claude_portal_from_launcher(&launcher_orig)?;
    let preload_next = strip_claude_portal_from_preload(&preload_orig)?;

    let main_mod_exists = parsed.entry(CLAUDE_PORTAL_MAIN_MODULE_ENTRY).is_some();
    let main_mod_is_stub = main_mod_exists
        && parsed
            .read_entry_bytes(CLAUDE_PORTAL_MAIN_MODULE_ENTRY)
            .ok()
            .as_deref()
            == Some(MAIN_STUB);
    let cfg_exists = parsed.entry(CLAUDE_PORTAL_CONFIG_ENTRY).is_some();
    let cfg_is_empty = cfg_exists
        && parsed
            .read_entry_bytes(CLAUDE_PORTAL_CONFIG_ENTRY)
            .ok()
            .as_deref()
            == Some(EMPTY_CONFIG);

    let hooks = model_hooks::plan(&parsed, false)?.edits;
    let already_up_to_date = hooks.is_empty()
        && launcher_next == launcher_orig
        && preload_next == preload_orig
        && (!main_mod_exists || main_mod_is_stub)
        && (!cfg_exists || cfg_is_empty);

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    let mut touched = Vec::new();
    for (name, data) in hooks {
        spec.replace_output(&name, data, sink)?;
        touched.push(name);
    }
    if launcher_next != launcher_orig {
        spec.replace_output(CLAUDE_LAUNCHER_ENTRY, launcher_next.into_bytes(), sink)?;
        touched.push(CLAUDE_LAUNCHER_ENTRY.into());
    }
    if preload_next != preload_orig {
        spec.replace_output(view, preload_next.into_bytes(), sink)?;
        touched.push(view.into());
    }
    if main_mod_exists && !main_mod_is_stub {
        spec.replace_output(CLAUDE_PORTAL_MAIN_MODULE_ENTRY, MAIN_STUB.to_vec(), sink)?;
        touched.push(CLAUDE_PORTAL_MAIN_MODULE_ENTRY.into());
    }
    if cfg_exists && !cfg_is_empty {
        spec.replace_output(CLAUDE_PORTAL_CONFIG_ENTRY, EMPTY_CONFIG.to_vec(), sink)?;
        touched.push(CLAUDE_PORTAL_CONFIG_ENTRY.into());
    }

    Ok(ClaudePortalPatchPlan {
        spec,
        report,
        already_up_to_date,
        touched_entries: touched,
        analysis_degradations: Vec::new(),
    })
}

pub fn strip_claude_portal_from_preload(source: &str) -> Result<String> {
    if PORTAL_MARKER.contains(source)
        && (source.matches(CCA_CLAUDE_PORTAL_BEGIN).count() != 1
            || source.matches(CCA_CLAUDE_PORTAL_END).count() != 1
            || !source.trim_end().ends_with(CCA_CLAUDE_PORTAL_END))
    {
        return Err(ClaudeError::InvalidPack("Claude 线路组件边界异常".into()));
    }
    strip_claude_portal_sentinels(source, false)
}

/// A language plan is derived from the authenticated backup. A portal installed
/// afterwards is owned by the live client, even if the backup has an older one.
pub fn preserve_live_preload_portal(planned: &str, live: &str) -> Result<String> {
    let mut clean = strip_claude_portal_from_preload(planned)?;
    let Some((_, footer)) = live.split_once(CCA_CLAUDE_PORTAL_BEGIN) else {
        if live.contains(CCA_CLAUDE_PORTAL_END) {
            return Err(ClaudeError::InvalidPack(
                "Claude 线路组件缺少起始标记".into(),
            ));
        }
        return Ok(clean);
    };
    if footer.contains(CCA_CLAUDE_PORTAL_BEGIN)
        || footer.matches(CCA_CLAUDE_PORTAL_END).count() != 1
        || !footer.trim_end().ends_with(CCA_CLAUDE_PORTAL_END)
    {
        return Err(ClaudeError::InvalidPack("Claude 线路组件边界异常".into()));
    }
    clean.push('\n');
    clean.push_str(CCA_CLAUDE_PORTAL_BEGIN);
    clean.push_str(footer);
    Ok(clean)
}

pub fn strip_claude_portal_from_launcher(source: &str) -> Result<String> {
    strip_claude_portal_sentinels(source, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::fixture::AsarFixtureBuilder;

    fn mock_claude_18_asar() -> Vec<u8> {
        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text(
                CLAUDE_LAUNCHER_ENTRY,
                "\"use strict\";require(\"./index.pre.js\");\n",
            )
            .add_text(
                CLAUDE_MAIN_VIEW_PRELOAD,
                "const c=require('electron');c.contextBridge.exposeInMainWorld('electronIntl',{});",
            )
            .add_text(
                ".vite/build/index.chunk-HASH1234.js",
                r#"function tray(){let a={defaultMessage:"Reset Window Position"};let b={defaultMessage:"Exit"};return u.Menu.buildFromTemplate([a,b])}function setM(m){u.Menu.setApplicationMenu(m)}async function sw(){await zT("1p",{skipWindowBoundsReset:!0})}"#,
            );
        builder.build_bytes().unwrap().0
    }

    #[test]
    fn identifies_standalone_require_without_dependence_on_quote_style() {
        let source =
            "/* require(\"./index.pre.js\") */ require /* changed */ ( './index.pre.js' );";
        let applied = patch_launcher(source).unwrap();
        assert_eq!(strip_claude_portal_from_launcher(&applied).unwrap(), source);
        let next = "'use strict';\r\nrequire('./index.pre.cjs');";
        let applied = patch_launcher(next).unwrap();
        assert_eq!(patch_launcher(&applied).unwrap(), applied);
        assert_eq!(strip_claude_portal_from_launcher(&applied).unwrap(), next);
        for bad in [
            "const s = 'require(\"./index.pre.js\")';",
            "if (ok) require('./index.pre.js');",
            "require('./index.pre.js'); require(\"./index.pre.js\");",
            "require(dynamicPath);",
            "require('./index.pre.js').init();",
        ] {
            assert!(patch_launcher(bad).is_err(), "{bad}");
        }
        assert!(patch_preload("// contextBridge.exposeInMainWorld('unsafe',{})", None).is_err());
    }

    #[test]
    fn model_auth_roundtrips_without_changing_legacy_config() {
        let raw = serde_json::json!({
            "brandName":"Fixture", "allowModeRelaunch":true, "websiteUrl":null,
        });
        let read = |raw| serde_json::from_value::<ClaudePortalConfig>(raw).unwrap();
        let mut json = serde_json::to_value(read(raw)).unwrap();
        assert!(json.get("validationProtocol").is_none());
        json["validationProtocol"] = "anthropic-bearer".into();
        assert!(validate_config(&read(json.clone())).is_err());
        json["modelEndpoint"] = "https://api.example.com/v1/models".into();
        let config = validate_config(&read(json.clone())).unwrap();
        assert_eq!(serde_json::to_value(config).unwrap(), json);
        json["validationProtocol"] = "unknown".into();
        assert!(validate_config(&read(json)).is_err());
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn partial_host_keeps_panel_and_endpoint_without_model_runtime() {
        let cfg: ClaudePortalConfig = serde_json::from_value(serde_json::json!({
            "brandName":"Fixture", "allowModeRelaunch":true,
            "modelEndpoint":"https://api.example.com/v1/models"
        }))
        .unwrap();
        let original = mock_claude_18_asar();
        let plan = build_claude_portal_patch_plan(&original, &cfg).unwrap();
        let out = asar_core::patch_asar_with_spec(original, &plan.spec).unwrap();
        let archive = asar_core::parse_asar_bytes(out.bytes).unwrap();
        let main = archive
            .read_entry_utf8(CLAUDE_PORTAL_MAIN_MODULE_ENTRY)
            .unwrap();
        assert!(!main.contains("const __ccaCreateClaudeModels ="));
        assert!(main.contains("cca-claude-portal:edit-key"));
        assert_eq!(
            probe_archive(&archive, Some(&cfg)).unwrap(),
            PluginProbe {
                installed: true,
                outdated: false
            }
        );
        // Preserve the original discovery preference for a future supported host.
        let saved: ClaudePortalConfig = serde_json::from_slice(
            &archive
                .read_entry_bytes(CLAUDE_PORTAL_CONFIG_ENTRY)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(saved.model_endpoint, cfg.model_endpoint);
        assert!(
            plan_on_view(&archive, &cfg, &asar_core::memory_replacement)
                .unwrap()
                .already_up_to_date
        );
    }

    #[test]
    fn discovers_hash_independent_claude_surfaces_and_patches_launcher_and_preload_idempotently() {
        let original = mock_claude_18_asar();
        let cfg = ClaudePortalConfig {
            model_endpoint: None,
            validation_protocol: None,
            allow_custom_endpoints: false,
            balance_helper: Some((
                format!("C:/fixture/portal-{}.node", "a".repeat(64)),
                "a".repeat(64),
            )),
            brand_name: "CCA Claude".into(),
            website_url: Some("https://portal.example.com".into()),
            allow_mode_relaunch: true,
            badge_icon_data_url: None,
            theme_accent: None,
            actions: Vec::new(),
        };
        for (exe, hash) in [
            ("manager.exe", "a".repeat(64)),
            ("C:/fixture/manager.exe", "F".repeat(64)),
            ("C:/fixture/manager.exe", "g".repeat(64)),
        ] {
            let mut invalid = cfg.clone();
            invalid.balance_helper = Some((exe.into(), hash));
            assert!(validate_config(&invalid).is_err());
        }
        #[cfg(target_os = "macos")]
        {
            let err = build_claude_portal_patch_plan(&original, &cfg)
                .expect_err("macOS must refuse ASAR portal re-signing to protect Cowork VM");
            assert!(
                err.to_string().contains("Cowork"),
                "unexpected macOS error: {err}"
            );
        }
        #[cfg(not(target_os = "macos"))]
        {
            let plan1 = build_claude_portal_patch_plan(&original, &cfg).unwrap();
            assert!(!plan1.already_up_to_date);
            assert_eq!(plan1.report.launcher_entry, CLAUDE_LAUNCHER_ENTRY);
            assert_eq!(
                plan1.report.main_process_chunk,
                ".vite/build/index.chunk-HASH1234.js"
            );
            assert!(plan1.report.has_tray_anchor);
            assert!(plan1.report.has_app_menu_anchor);
            assert!(plan1.report.has_window_bounds_relaunch_anchor);

            let patched = asar_core::patch_asar_with_spec(original.clone(), &plan1.spec)
                .unwrap()
                .bytes;
            let plan2 = build_claude_portal_patch_plan(&patched, &cfg).unwrap();
            assert!(plan2.already_up_to_date);

            let parsed = asar_core::parse_asar_bytes(patched.clone()).unwrap();
            assert_eq!(
                probe_archive(&parsed, None).unwrap(),
                PluginProbe {
                    installed: true,
                    outdated: false
                }
            );
            let mut wanted = cfg.clone();
            wanted.brand_name = format!("  {}  ", cfg.brand_name);
            assert!(!probe_archive(&parsed, Some(&wanted)).unwrap().outdated);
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
                wanted.balance_helper = Some((exe, digest));
                assert!(probe_archive(&parsed, Some(&wanted)).unwrap().outdated);
            }
            assert!(parsed.entry(CLAUDE_PORTAL_MAIN_MODULE_ENTRY).is_some());
            let mut changed = AsarPatchSpec::for_archive(&parsed);
            changed.replace(
                CLAUDE_PORTAL_MAIN_MODULE_ENTRY,
                b"module.exports = { install() {} };".to_vec(),
            );
            let stale = asar_core::patch_asar_with_spec(patched.clone(), &changed).unwrap();
            assert!(
                probe_archive(
                    &asar_core::parse_asar_bytes(stale.bytes).unwrap(),
                    Some(&cfg)
                )
                .unwrap()
                .outdated
            );
            changed.replace(CLAUDE_PORTAL_CONFIG_ENTRY, EMPTY_CONFIG.to_vec());
            let partial = asar_core::patch_asar_with_spec(patched, &changed).unwrap();
            assert!(probe_archive(
                &asar_core::parse_asar_bytes(partial.bytes).unwrap(),
                Some(&cfg)
            )
            .is_err());
            let saved: ClaudePortalConfig =
                serde_json::from_str(&parsed.read_entry_utf8(CLAUDE_PORTAL_CONFIG_ENTRY).unwrap())
                    .unwrap();
            assert_eq!(saved.balance_helper, cfg.balance_helper);
            assert!(!parsed
                .read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD)
                .unwrap()
                .contains("C:/fixture/portal-"));

            let orig_parsed = asar_core::parse_asar_bytes(original).unwrap();
            assert_eq!(
                probe_archive(&orig_parsed, Some(&cfg)).unwrap(),
                PluginProbe::default()
            );
            let stripped_preload = strip_claude_portal_from_preload(
                &parsed.read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD).unwrap(),
            )
            .unwrap();
            assert_eq!(
                stripped_preload,
                orig_parsed
                    .read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD)
                    .unwrap()
            );
            let stripped_launcher = strip_claude_portal_from_launcher(
                &parsed.read_entry_utf8(CLAUDE_LAUNCHER_ENTRY).unwrap(),
            )
            .unwrap();
            assert_eq!(
                stripped_launcher,
                orig_parsed.read_entry_utf8(CLAUDE_LAUNCHER_ENTRY).unwrap()
            );
        }
    }

    #[test]
    fn rejects_non_https_or_credential_bearing_website_url() {
        let original = mock_claude_18_asar();
        for bad in [
            "http://portal.example.com",
            "https://user:pass@portal.example.com",
            "javascript:alert(1)",
        ] {
            let cfg = ClaudePortalConfig {
                model_endpoint: None,
                validation_protocol: None,
                allow_custom_endpoints: false,
                balance_helper: None,
                brand_name: "CCA Claude".into(),
                website_url: Some(bad.into()),
                allow_mode_relaunch: true,
                badge_icon_data_url: None,
                theme_accent: None,
                actions: Vec::new(),
            };
            assert!(build_claude_portal_patch_plan(&original, &cfg).is_err());
        }
    }

    #[test]
    #[ignore = "Reads stock Windows Claude app.asar and Claude.exe in memory when CCA_TEST_CLAUDE_ASAR and CCA_TEST_CLAUDE_EXE are set"]
    fn real_stock_claude_18_in_memory_surfaces_and_pe_sync() {
        let asar_path = std::env::var("CCA_TEST_CLAUDE_ASAR").expect("set CCA_TEST_CLAUDE_ASAR");
        let exe_path = std::env::var("CCA_TEST_CLAUDE_EXE").expect("set CCA_TEST_CLAUDE_EXE");
        let original_asar = std::fs::read(&asar_path).expect("read stock Claude app.asar");
        let original_exe = std::fs::read(&exe_path).expect("read stock Claude.exe");

        // CI can exercise a stock build with discovery requested, even when
        // that particular build should only receive the basic panel.
        let expected_models = std::env::var("CCA_TEST_CLAUDE_MODEL_RUNTIME").ok();
        let cfg = ClaudePortalConfig {
            model_endpoint: expected_models
                .as_ref()
                .map(|_| "https://api.example.com/v1/models".into()),
            validation_protocol: None,
            allow_custom_endpoints: false,
            balance_helper: None,
            brand_name: "CCA Claude".into(),
            website_url: Some("https://portal.example.com".into()),
            allow_mode_relaunch: true,
            badge_icon_data_url: None,
            theme_accent: None,
            actions: Vec::new(),
        };
        let plan1 = build_claude_portal_patch_plan(&original_asar, &cfg)
            .expect("stock Claude 18.35363 app.asar must satisfy all surface anchors");
        assert!(plan1.report.has_tray_anchor);
        assert!(plan1.report.has_app_menu_anchor);
        assert!(plan1.report.has_window_bounds_relaunch_anchor);

        let outcome = asar_core::patch_asar_with_spec(original_asar.clone(), &plan1.spec)
            .expect("patch Claude app.asar in memory");

        let old_header = asar_core::parse_asar_bytes(original_asar.clone())
            .unwrap()
            .header_sha256();
        assert_eq!(
            asar_core::read_embedded_asar_hash_bytes(&original_exe, "app.asar")
                .expect("stock Claude.exe must expose app.asar integrity hash"),
            old_header
        );
        let orig_ion_hash =
            asar_core::read_embedded_asar_hash_bytes(&original_exe, "ion-dist.asar")
                .expect("stock Claude.exe must expose ion-dist.asar integrity hash");
        let mut exe_buf = original_exe.clone();
        let replaced = asar_core::sync_embedded_asar_hash_bytes(
            &mut exe_buf,
            "app.asar",
            &outcome.header_sha256,
        )
        .expect("Claude.exe PE integrity hash sync must succeed");
        assert!(replaced);
        assert_eq!(exe_buf.len(), original_exe.len());
        assert_eq!(
            asar_core::read_embedded_asar_hash_bytes(&exe_buf, "app.asar").unwrap(),
            outcome.header_sha256
        );
        assert_eq!(
            asar_core::read_embedded_asar_hash_bytes(&exe_buf, "ion-dist.asar").unwrap(),
            orig_ion_hash
        );

        let plan2 = build_claude_portal_patch_plan(&outcome.bytes, &cfg).unwrap();
        assert!(plan2.already_up_to_date);

        let parsed = asar_core::parse_asar_bytes(outcome.bytes).unwrap();
        if let Some(expected) = expected_models {
            let full = match expected.as_str() {
                "full" => true,
                "panel" => false,
                _ => panic!("CCA_TEST_CLAUDE_MODEL_RUNTIME must be full or panel"),
            };
            assert_eq!(model_hooks::plan(&parsed, true).unwrap().active, full);
            let main = parsed
                .read_entry_utf8(CLAUDE_PORTAL_MAIN_MODULE_ENTRY)
                .unwrap();
            assert_eq!(main.contains("const __ccaCreateClaudeModels ="), full);
            assert!(!probe_archive(&parsed, Some(&cfg)).unwrap().outdated);
            let restored = model_hooks::plan(&parsed, false).unwrap();
            assert_eq!(!restored.edits.is_empty(), full);
            let clean = asar_core::parse_asar_bytes(original_asar.clone()).unwrap();
            for (name, bytes) in restored.edits {
                assert_eq!(bytes, clean.read_entry_bytes(&name).unwrap(), "{name}");
            }
        }
        let orig_parsed = asar_core::parse_asar_bytes(original_asar).unwrap();
        assert_eq!(
            strip_claude_portal_from_launcher(
                &parsed.read_entry_utf8(CLAUDE_LAUNCHER_ENTRY).unwrap()
            )
            .unwrap(),
            orig_parsed.read_entry_utf8(CLAUDE_LAUNCHER_ENTRY).unwrap()
        );
        assert_eq!(
            strip_claude_portal_from_preload(
                &parsed.read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD).unwrap()
            )
            .unwrap(),
            orig_parsed
                .read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD)
                .unwrap()
        );
    }
}
