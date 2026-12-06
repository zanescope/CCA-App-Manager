//! Windows-only Claude Desktop (`18.35363+`) in-process portal surface anchor verifier
//! and pure-ASAR patch planner:
//! - Main-process hook via `.vite/build/launcher.js` -> `.vite/build/cca-claude-portal-main.cjs`:
//!   augments system tray (`Tray.prototype.setContextMenu`), application menu
//!   (`Menu.setApplicationMenu` + `BrowserWindow.prototype.setMenu`), and provides same-window-bounds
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

const LAUNCHER_INDEX_PRE_ANCHOR: &str = r#"require("./index.pre.js")"#;
const TRAY_BUILD_TEMPLATE_MARKER: &str = ".Menu.buildFromTemplate(";
const APP_MENU_SET_MARKER: &str = "setApplicationMenu";
const SKIP_WINDOW_BOUNDS_MARKER: &str = "skipWindowBoundsReset";
const PORTAL_MAIN_CJS: &str = include_str!("portal/main.cjs");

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

fn is_non_public_ip_literal(host: &str) -> bool {
    let clean = host.trim_matches(['[', ']']);
    if clean.eq_ignore_ascii_case("localhost") || clean.to_ascii_lowercase().ends_with(".localhost")
    {
        return true;
    }
    if let Ok(ip) = clean.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                let [a, b, c, _] = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_multicast()
                    || v4.is_broadcast()
                    || (a == 100 && (64..=127).contains(&b))
                    || (a == 192 && b == 0 && (c == 0 || c == 2))
                    || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                    || (a == 203 && b == 0 && c == 113)
                    || a >= 224
            }
            std::net::IpAddr::V6(v6) => {
                let [a, b, ..] = v6.segments();
                !((a & 0xe000) == 0x2000
                    && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                    && a != 0x2002
                    && !(a == 0x3fff && b < 0x1000))
            }
        };
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePortalConfig {
    pub brand_name: String,
    pub website_url: Option<String>,
    pub allow_mode_relaunch: bool,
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
    let host = if let Some(after) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = after.split_once(']') else {
            return Err(ClaudeError::InvalidPack("门户网址 IPv6 格式无效。".into()));
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(ClaudeError::InvalidPack("门户网址 IPv6 地址无效。".into()));
        }
        if !tail.is_empty() {
            let Some(port_s) = tail.strip_prefix(':') else {
                return Err(ClaudeError::InvalidPack("门户网址端口格式无效。".into()));
            };
            if port_s.parse::<u16>().ok().filter(|&p| p > 0).is_none() {
                return Err(ClaudeError::InvalidPack("门户网址端口超出范围。".into()));
            }
        }
        ipv6
    } else {
        let mut parts = authority.split(':');
        let h = parts.next().unwrap_or("");
        if let Some(port_s) = parts.next() {
            if parts.next().is_some() || port_s.parse::<u16>().ok().filter(|&p| p > 0).is_none() {
                return Err(ClaudeError::InvalidPack("门户网址端口无效。".into()));
            }
        }
        h
    };
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        || is_non_public_ip_literal(host)
    {
        return Err(ClaudeError::InvalidPack(
            "门户网址主机名无效或非公网地址。".into(),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_config(config: &ClaudePortalConfig) -> Result<ClaudePortalConfig> {
    let brand_name = config.brand_name.trim().to_string();
    if brand_name.is_empty()
        || brand_name.chars().any(char::is_control)
        || contains_sentinel_marker(&brand_name)
    {
        return Err(ClaudeError::InvalidPack(
            "门户品牌名称无效或包含非法标记。".into(),
        ));
    }
    let website_url = match config.website_url.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(validate_https_website_url(raw)?),
        _ => None,
    };
    Ok(ClaudePortalConfig {
        brand_name,
        website_url,
        allow_mode_relaunch: config.allow_mode_relaunch,
    })
}

fn strip_claude_portal_sentinels(source: &str) -> Result<String> {
    let mut out = source.to_string();
    loop {
        let start = out.find(CCA_CLAUDE_PORTAL_BEGIN);
        let end = out.find(CCA_CLAUDE_PORTAL_END);
        match (start, end) {
            (None, None) => break,
            (Some(s), Some(e)) if e >= s => {
                let mut tail_end = e + CCA_CLAUDE_PORTAL_END.len();
                let mut remove_start = s;
                if remove_start > 0 && out.as_bytes()[remove_start - 1] == b'\n' {
                    remove_start -= 1;
                } else if tail_end < out.len() && out.as_bytes()[tail_end] == b'\n' {
                    tail_end += 1;
                }
                out.replace_range(remove_start..tail_end, "");
            }
            _ => {
                return Err(ClaudeError::InvalidPack(
                    "检测到损坏的 CCA_CLAUDE_PORTAL 哨兵块。".into(),
                ));
            }
        }
    }
    Ok(out)
}

fn patch_launcher(source: &str) -> Result<String> {
    let clean = strip_claude_portal_sentinels(source)?;
    let matches: Vec<_> = clean.match_indices(LAUNCHER_INDEX_PRE_ANCHOR).collect();
    if matches.len() != 1 {
        return Err(ClaudeError::InvalidPack(format!(
            "{CLAUDE_LAUNCHER_ENTRY} 未能唯一匹配入口锚点（命中 {} 次）。",
            matches.len()
        )));
    }
    let pos = matches[0].0;
    let hook = format!(
        "{CCA_CLAUDE_PORTAL_BEGIN}\ntry{{require(\"./cca-claude-portal-main.cjs\")}}catch{{}}\n{CCA_CLAUDE_PORTAL_END}\n"
    );
    let mut out = String::with_capacity(clean.len() + hook.len());
    out.push_str(&clean[..pos]);
    out.push_str(&hook);
    out.push_str(&clean[pos..]);
    Ok(out)
}

/// Locate `.vite/build/launcher.js`, `.vite/build/mainView.js`, and the unique main-process
/// chunk inside Claude Desktop `app.asar` containing the system tray (`Reset Window Position` +
/// `Exit` + `Menu.buildFromTemplate`), `setApplicationMenu`, and `skipWindowBoundsReset` relaunch
/// logic without hardcoding Vite chunk hashes.
pub fn inspect_claude_portal_surfaces(parsed: &ParsedAsar) -> Result<ClaudePortalSurfaceReport> {
    if parsed.entry(CLAUDE_LAUNCHER_ENTRY).is_none() {
        return Err(ClaudeError::InvalidPack(format!(
            "归档缺少 {CLAUDE_LAUNCHER_ENTRY}"
        )));
    }
    let launcher = parsed
        .read_entry_utf8(CLAUDE_LAUNCHER_ENTRY)
        .map_err(|_| ClaudeError::InvalidPack("无法读取 launcher.js".into()))?;
    if !launcher.contains(LAUNCHER_INDEX_PRE_ANCHOR) {
        return Err(ClaudeError::InvalidPack(
            "launcher.js 缺少 index.pre.js 启动入口特征。".into(),
        ));
    }

    if parsed.entry(CLAUDE_MAIN_VIEW_PRELOAD).is_none() {
        return Err(ClaudeError::InvalidPack(format!(
            "归档缺少 {CLAUDE_MAIN_VIEW_PRELOAD}"
        )));
    }
    let preload = parsed
        .read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD)
        .map_err(|_| ClaudeError::InvalidPack("无法读取 mainView.js".into()))?;
    if !preload.contains("contextBridge") {
        return Err(ClaudeError::InvalidPack(
            "mainView.js 缺少 contextBridge 入口特征。".into(),
        ));
    }

    let mut matched_chunks = Vec::new();
    for entry in parsed.entries() {
        if entry.unpacked || entry.is_symlink {
            continue;
        }
        let rel = entry.relative_path.as_str();
        if !rel.starts_with(".vite/build/") || !rel.ends_with(".js") {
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

    if matched_chunks.len() != 1 {
        return Err(ClaudeError::InvalidPack(format!(
            "未能唯一锁定 Claude 主进程托盘/切换块（命中 {} 个）",
            matched_chunks.len()
        )));
    }
    let (main_process_chunk, has_app_menu_anchor) = matched_chunks.remove(0);

    Ok(ClaudePortalSurfaceReport {
        launcher_entry: CLAUDE_LAUNCHER_ENTRY.into(),
        main_view_preload: CLAUDE_MAIN_VIEW_PRELOAD.into(),
        main_process_chunk,
        has_tray_anchor: true,
        has_app_menu_anchor,
        has_window_bounds_relaunch_anchor: true,
        already_installed: launcher.contains(CCA_CLAUDE_PORTAL_BEGIN)
            || preload.contains(CCA_CLAUDE_PORTAL_BEGIN),
    })
}

fn render_preload_footer_snippet(config: &ClaudePortalConfig) -> Result<String> {
    let brand_json = serde_json::to_string(&config.brand_name)
        .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?;
    let allow_relaunch = if config.allow_mode_relaunch {
        "true"
    } else {
        "false"
    };
    let has_website = if config.website_url.is_some() {
        "true"
    } else {
        "false"
    };
    Ok(format!(
        r#"(function initCcaClaudeFooter(){{
if(globalThis.__ccaClaudeFooterMounted)return;
if(typeof process!=="undefined"&&process.isMainFrame===false)return;
globalThis.__ccaClaudeFooterMounted=true;
if(typeof document==="undefined"||typeof window==="undefined")return;
const proto=window.location&&window.location.protocol;
const isLocal3p=proto==="app:"||proto==="file:";
if(!isLocal3p)return;
let ipc=null;
try{{ipc=require("electron").ipcRenderer;}}catch{{}}
const mount=()=>{{
  if(!document.body||document.getElementById("cca-claude-footer-host"))return;
  const host=document.createElement("div");
  host.id="cca-claude-footer-host";
  host.style.cssText="position:fixed;left:12px;bottom:10px;z-index:2147483000;font-family:system-ui,-apple-system,sans-serif;";
  const root=host.attachShadow({{mode:"open"}});
  const wrap=document.createElement("div");
  wrap.style.cssText="position:relative;display:inline-flex;flex-direction:column;align-items:flex-start;gap:6px;";
  const panel=document.createElement("div");
  panel.style.cssText="display:none;min-width:210px;padding:10px;border-radius:10px;background:rgba(24,24,27,0.96);color:#f4f4f5;border:1px solid rgba(255,255,255,0.16);box-shadow:0 8px 24px rgba(0,0,0,0.35);font-size:12px;";
  const statusLine=document.createElement("div");
  statusLine.style.cssText="margin-bottom:8px;opacity:0.9;";
  statusLine.textContent="3P 服务商线路 · ****";
  panel.appendChild(statusLine);
  const actions=document.createElement("div");
  actions.style.cssText="display:flex;flex-direction:column;gap:6px;";
  if({allow_relaunch}&&ipc&&typeof ipc.invoke==="function"){{
    const sw1p=document.createElement("button");
    sw1p.type="button";
    sw1p.textContent="切回 1P 官方订阅（同窗口重启）";
    sw1p.style.cssText="padding:5px 8px;border-radius:6px;background:rgba(255,255,255,0.12);color:#fff;border:1px solid rgba(255,255,255,0.16);font-size:12px;cursor:pointer;text-align:left;";
    sw1p.addEventListener("click",()=>{{void ipc.invoke("cca-claude-portal:switch-mode",{{targetMode:"1p"}});}});
    actions.appendChild(sw1p);
  }}
  if({has_website}&&ipc&&typeof ipc.invoke==="function"){{
    const webBtn=document.createElement("button");
    webBtn.type="button";
    webBtn.textContent="打开门户网站";
    webBtn.style.cssText="padding:5px 8px;border-radius:6px;background:transparent;color:#e4e4e7;border:1px solid rgba(255,255,255,0.16);font-size:12px;cursor:pointer;text-align:left;";
    webBtn.addEventListener("click",()=>{{void ipc.invoke("cca-claude-portal:open-website");}});
    actions.appendChild(webBtn);
  }}
  panel.appendChild(actions);
  const btn=document.createElement("button");
  btn.type="button";
  btn.textContent={brand_json}+" · ****";
  btn.style.cssText="padding:4px 10px;border-radius:999px;background:rgba(24,24,27,0.92);color:#f4f4f5;border:1px solid rgba(255,255,255,0.14);font-size:12px;cursor:pointer;";
  btn.dataset.ccaAllowRelaunch="{allow_relaunch}";
  btn.addEventListener("click",()=>{{
    const open=panel.style.display!=="none";
    panel.style.display=open?"none":"block";
    if(!open&&ipc&&typeof ipc.invoke==="function"){{
      void ipc.invoke("cca-claude-portal:get-state").then((st)=>{{
        if(st&&typeof st.mode==="string"){{
          statusLine.textContent=(st.mode==="3p"?"3P 服务商线路":"1P 官方订阅")+" · "+(st.maskedBalance||"****");
          panel.dataset.ccaMode=st.mode;
          panel.dataset.ccaAppMenuHooks=String(st.appMenuHookCount||0);
          panel.dataset.ccaTrayMenuHooks=String(st.trayMenuHookCount||0);
          panel.dataset.ccaSaved3p=st.hasSaved3pProfile?"1":"0";
        }}
      }}).catch(()=>{{}});
    }}
  }});
  wrap.appendChild(panel);
  wrap.appendChild(btn);
  root.appendChild(wrap);
  document.body.appendChild(host);
  if(ipc&&typeof ipc.invoke==="function"){{
    const r=host.getBoundingClientRect();
    void ipc.invoke("cca-claude-portal:get-state",{{footerMounted:true,protocol:String(window.location&&window.location.protocol||""),rect:{{x:r.x,y:r.y,width:r.width,height:r.height}}}}).then((st)=>{{
      if(st&&typeof st.mode==="string"){{
        statusLine.textContent=(st.mode==="3p"?"3P 服务商线路":"1P 官方订阅")+" · "+(st.maskedBalance||"****");
        panel.dataset.ccaMode=st.mode;
        panel.dataset.ccaAppMenuHooks=String(st.appMenuHookCount||0);
        panel.dataset.ccaTrayMenuHooks=String(st.trayMenuHookCount||0);
        panel.dataset.ccaSaved3p=st.hasSaved3pProfile?"1":"0";
      }}
    }}).catch(()=>{{}});
  }}
}};
if(document.readyState==="loading"){{document.addEventListener("DOMContentLoaded",mount,{{once:true}});window.addEventListener("load",mount,{{once:true}});}}
else{{mount();window.addEventListener("load",mount,{{once:true}});}}
setTimeout(mount,400);setTimeout(mount,1500);
}})();"#
    ))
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
    let report = inspect_claude_portal_surfaces(&parsed)?;

    let launcher_orig = parsed
        .read_entry_utf8(CLAUDE_LAUNCHER_ENTRY)
        .map_err(|_| ClaudeError::InvalidPack("无法读取 launcher.js".into()))?;
    let launcher_next = patch_launcher(&launcher_orig)?;

    let preload_orig = parsed
        .read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD)
        .map_err(|_| ClaudeError::InvalidPack("无法读取 mainView.js".into()))?;
    let clean_preload = strip_claude_portal_sentinels(&preload_orig)?;
    let snippet = render_preload_footer_snippet(&validated)?;
    let preload_next =
        format!("{clean_preload}\n{CCA_CLAUDE_PORTAL_BEGIN}\n{snippet}\n{CCA_CLAUDE_PORTAL_END}");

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

    let already_up_to_date = launcher_next == launcher_orig
        && preload_next == preload_orig
        && existing_main_mod.as_deref() == Some(PORTAL_MAIN_CJS.as_bytes())
        && existing_config.as_deref() == Some(config_bytes.as_slice());

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    if !already_up_to_date {
        spec.replace_output(CLAUDE_LAUNCHER_ENTRY, launcher_next.into_bytes(), sink)?;
        spec.replace_output(CLAUDE_MAIN_VIEW_PRELOAD, preload_next.into_bytes(), sink)?;

        let main_mod_payload = sink(PORTAL_MAIN_CJS.as_bytes().to_vec())?;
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

    Ok(ClaudePortalPatchPlan {
        spec,
        report,
        already_up_to_date,
        touched_entries: vec![
            CLAUDE_LAUNCHER_ENTRY.into(),
            CLAUDE_MAIN_VIEW_PRELOAD.into(),
            CLAUDE_PORTAL_MAIN_MODULE_ENTRY.into(),
            CLAUDE_PORTAL_CONFIG_ENTRY.into(),
        ],
    })
}

/// Inspect whether a Claude `app.asar` currently contains CCA portal sentinels or bundled helper.
pub fn inspect_claude_portal_installed(asar_path: &Path) -> Result<bool> {
    let parsed = asar_core::open_header(asar_path)?;
    let has_launcher_sentinel = parsed
        .read_entry_utf8(CLAUDE_LAUNCHER_ENTRY)
        .map(|s| s.contains(CCA_CLAUDE_PORTAL_BEGIN))
        .unwrap_or(false);
    let has_preload_sentinel = parsed
        .read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD)
        .map(|s| s.contains(CCA_CLAUDE_PORTAL_BEGIN))
        .unwrap_or(false);
    Ok(has_launcher_sentinel || has_preload_sentinel)
}

/// Build a strip-only patch plan that removes all `CCA_CLAUDE_PORTAL` sentinels and neutralizes
/// the helper module while preserving any localization edits in `app.asar`.
pub fn plan_claude_portal_strip_file(
    asar_path: &Path,
    sink: &ReplacementSink<'_>,
) -> Result<ClaudePortalPatchPlan> {
    let parsed = asar_core::open_header(asar_path)?;
    let report = inspect_claude_portal_surfaces(&parsed).unwrap_or(ClaudePortalSurfaceReport {
        launcher_entry: CLAUDE_LAUNCHER_ENTRY.into(),
        main_view_preload: CLAUDE_MAIN_VIEW_PRELOAD.into(),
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
        .read_entry_utf8(CLAUDE_MAIN_VIEW_PRELOAD)
        .map_err(|_| ClaudeError::InvalidPack("无法读取 mainView.js".into()))?;

    let launcher_next = strip_claude_portal_sentinels(&launcher_orig)?;
    let preload_next = strip_claude_portal_sentinels(&preload_orig)?;

    let stub = b"\"use strict\";\nmodule.exports = {};\n";
    let empty_cfg = b"{}\n";
    let main_mod_exists = parsed.entry(CLAUDE_PORTAL_MAIN_MODULE_ENTRY).is_some();
    let main_mod_is_stub = main_mod_exists
        && parsed
            .read_entry_bytes(CLAUDE_PORTAL_MAIN_MODULE_ENTRY)
            .ok()
            .as_deref()
            == Some(stub.as_slice());
    let cfg_exists = parsed.entry(CLAUDE_PORTAL_CONFIG_ENTRY).is_some();
    let cfg_is_empty = cfg_exists
        && parsed
            .read_entry_bytes(CLAUDE_PORTAL_CONFIG_ENTRY)
            .ok()
            .as_deref()
            == Some(empty_cfg.as_slice());

    let already_up_to_date = launcher_next == launcher_orig
        && preload_next == preload_orig
        && (!main_mod_exists || main_mod_is_stub)
        && (!cfg_exists || cfg_is_empty);

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    let mut touched = Vec::new();
    if launcher_next != launcher_orig {
        spec.replace_output(CLAUDE_LAUNCHER_ENTRY, launcher_next.into_bytes(), sink)?;
        touched.push(CLAUDE_LAUNCHER_ENTRY.into());
    }
    if preload_next != preload_orig {
        spec.replace_output(CLAUDE_MAIN_VIEW_PRELOAD, preload_next.into_bytes(), sink)?;
        touched.push(CLAUDE_MAIN_VIEW_PRELOAD.into());
    }
    if main_mod_exists && !main_mod_is_stub {
        spec.replace_output(CLAUDE_PORTAL_MAIN_MODULE_ENTRY, stub.to_vec(), sink)?;
        touched.push(CLAUDE_PORTAL_MAIN_MODULE_ENTRY.into());
    }
    if cfg_exists && !cfg_is_empty {
        spec.replace_output(CLAUDE_PORTAL_CONFIG_ENTRY, empty_cfg.to_vec(), sink)?;
        touched.push(CLAUDE_PORTAL_CONFIG_ENTRY.into());
    }

    Ok(ClaudePortalPatchPlan {
        spec,
        report,
        already_up_to_date,
        touched_entries: touched,
    })
}

pub fn strip_claude_portal_from_preload(source: &str) -> Result<String> {
    strip_claude_portal_sentinels(source)
}

pub fn strip_claude_portal_from_launcher(source: &str) -> Result<String> {
    strip_claude_portal_sentinels(source)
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
    fn discovers_hash_independent_claude_surfaces_and_patches_launcher_and_preload_idempotently() {
        let original = mock_claude_18_asar();
        let cfg = ClaudePortalConfig {
            brand_name: "CCA Claude".into(),
            website_url: Some("https://portal.example.com".into()),
            allow_mode_relaunch: true,
        };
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

            let parsed = asar_core::parse_asar_bytes(patched).unwrap();
            assert!(parsed.entry(CLAUDE_PORTAL_MAIN_MODULE_ENTRY).is_some());
            assert!(parsed.entry(CLAUDE_PORTAL_CONFIG_ENTRY).is_some());

            let orig_parsed = asar_core::parse_asar_bytes(original).unwrap();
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
                brand_name: "CCA Claude".into(),
                website_url: Some(bad.into()),
                allow_mode_relaunch: true,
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

        let cfg = ClaudePortalConfig {
            brand_name: "CCA Claude".into(),
            website_url: Some("https://portal.example.com".into()),
            allow_mode_relaunch: true,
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
