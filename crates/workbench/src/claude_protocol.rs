//! Unified 3-client (Claude / Codex / Antigravity) Windows URL protocol routing
//! and per-client active installation preferences.
//!
//! Architecture:
//! - Claude, Codex, and Antigravity all share the same non-admin HKCU protocol router:
//!   - `claude://` (`CCA.ClaudeDesktop`)
//!   - `codex://` (`CCA.CodexDesktop`)
//!   - `antigravity://` (`CCA.AntigravityDesktop`)
//! - Before overwriting a pre-existing `HKCU\Software\Classes\{scheme}` entry for the first time,
//!   persists a backup under `<shared_state>/protocol-backups/<app>.json` so switching back or
//!   uninstalling a portable copy cleanly restores or clears the override without touching
//!   unrelated installations.
//! - Registers standard user-scoped Win32 `Capabilities\URLAssociations` + `RegisteredApplications`
//!   so Windows Settings → Default Apps lists the active track cleanly (never forging OS
//!   `UserChoice` hashes).
//! - Only stable, validated installation kinds are persisted. A scan resolves all paths.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tx_engine::{checked_path, create_synced_directories, write_atomic_json, SharedStateRoot};

use crate::{ErrorCode, WorkbenchError};

/// User-scoped Win32 ProgId registered for Claude Desktop.
pub const CLAUDE_WIN32_PROGID: &str = "CCA.ClaudeDesktop";
/// User-scoped Win32 ProgId registered for Codex Desktop.
pub const CODEX_WIN32_PROGID: &str = "CCA.CodexDesktop";
/// User-scoped Win32 ProgId registered for Antigravity Desktop.
pub const ANTIGRAVITY_WIN32_PROGID: &str = "CCA.AntigravityDesktop";

const PREFERENCE_FILE_NAME: &str = "claude-install-track.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientProtocolSpec {
    pub app: &'static str,
    pub scheme: &'static str,
    pub progid: &'static str,
    pub reg_app_name: &'static str,
    pub capabilities_subkey: &'static str,
    pub capabilities_root_subkey: &'static str,
    pub description: &'static str,
    pub pass_double_dash: bool,
}

pub fn protocol_spec_for_app(app: &str) -> Option<ClientProtocolSpec> {
    match app.trim().to_ascii_lowercase().as_str() {
        "claude" => Some(ClientProtocolSpec {
            app: "claude",
            scheme: "claude",
            progid: CLAUDE_WIN32_PROGID,
            reg_app_name: "CCA-ClaudeDesktop",
            capabilities_subkey: r"Software\CCA-App-Manager\ClaudeProtocol\Capabilities",
            capabilities_root_subkey: r"Software\CCA-App-Manager\ClaudeProtocol",
            description: "Claude Desktop URL protocol handler",
            pass_double_dash: true,
        }),
        "codex" => Some(ClientProtocolSpec {
            app: "codex",
            scheme: "codex",
            progid: CODEX_WIN32_PROGID,
            reg_app_name: "CCA-CodexDesktop",
            capabilities_subkey: r"Software\CCA-App-Manager\CodexProtocol\Capabilities",
            capabilities_root_subkey: r"Software\CCA-App-Manager\CodexProtocol",
            description: "Codex Desktop URL protocol handler",
            pass_double_dash: true,
        }),
        "antigravity" => Some(ClientProtocolSpec {
            app: "antigravity",
            scheme: "antigravity",
            progid: ANTIGRAVITY_WIN32_PROGID,
            reg_app_name: "CCA-AntigravityDesktop",
            capabilities_subkey: r"Software\CCA-App-Manager\AntigravityProtocol\Capabilities",
            capabilities_root_subkey: r"Software\CCA-App-Manager\AntigravityProtocol",
            description: "Antigravity Desktop URL protocol handler",
            pass_double_dash: false,
        }),
        _ => None,
    }
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeInstallOption {
    /// Stable key for selecting one of the installations discovered by the backend.
    pub track: String,
    /// Actual installation kind reported by its adapter.
    pub install_kind: String,
    /// User-facing installation label.
    pub label: String,
    pub install_root: String,
    pub exe_path: Option<String>,
    pub app_version: Option<String>,
    pub active: bool,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeProtocolStatus {
    /// Executable currently configured in `HKCU\Software\Classes\claude\shell\open\command`.
    pub registered_command_exe: Option<String>,
    /// True when a Windows Store MSIX package also registers `windows.protocol\claude`.
    pub msix_protocol_present: bool,
    /// True when `HKCU\Software\Classes\claude` already points to the active Claude executable.
    pub matches_active_exe: bool,
    /// True when our `CCA.ClaudeDesktop` ProgId points to the active Claude executable.
    pub win32_progid_registered: bool,
    /// Explicit Windows `UserChoice` / `UserChoiceLatest` ProgId for `claude://`, if set.
    pub user_choice_progid: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClientProtocolStatus {
    pub scheme: String,
    pub cca_progid: String,
    pub registered_command_exe: Option<String>,
    pub msix_protocol_present: bool,
    pub matches_active_exe: bool,
    pub win32_progid_registered: bool,
    pub user_choice_progid: Option<String>,
}

impl From<&ClientProtocolStatus> for ClaudeProtocolStatus {
    fn from(s: &ClientProtocolStatus) -> Self {
        Self {
            registered_command_exe: s.registered_command_exe.clone(),
            msix_protocol_present: s.msix_protocol_present,
            matches_active_exe: s.matches_active_exe,
            win32_progid_registered: s.win32_progid_registered,
            user_choice_progid: s.user_choice_progid.clone(),
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeProtocolApplyResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_snapshot: Option<crate::scan::ClaudeTrackSnapshot>,
    pub active_track: String,
    pub display_name: String,
    pub target_exe: Option<String>,
    pub win32_registered: bool,
    pub requires_system_default_selection: bool,
    pub opened_system_settings: bool,
    pub status: ClaudeProtocolStatus,
    pub guidance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrackPreferenceRecord {
    schema_version: u8,
    track: String,
    updated_at: String,
}

#[cfg(windows)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProtocolBackupRecord {
    schema_version: u8,
    app: String,
    scheme: String,
    had_preexisting_hkcu: bool,
    preexisting_command: Option<String>,
    preexisting_icon: Option<String>,
    managed_install_root: String,
    managed_exe_path: String,
    updated_at: String,
}

/// "store" keeps the legacy portable-first behavior. New choices are explicit.
pub fn normalize_track(raw: &str) -> Result<&'static str, WorkbenchError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "official" => Ok("official"),
        "msix" => Ok("msix"),
        "portable" => Ok("portable"),
        "store" | "store-msix" | "store-portable" => Ok("store"),
        other => Err(WorkbenchError::precondition(format!(
            "不支持的 Claude 安装渠道标识：{other}。"
        ))),
    }
}

fn track_file(app: &str) -> Result<&'static str, WorkbenchError> {
    match app {
        "claude" => Ok(PREFERENCE_FILE_NAME),
        "codex" => Ok("codex-install-track.json"),
        "antigravity" => Ok("antigravity-install-track.json"),
        _ => Err(WorkbenchError::precondition("未知客户端。")),
    }
}

pub(crate) fn client_track<'a>(app: &str, raw: &'a str) -> Result<&'a str, WorkbenchError> {
    let physical_id = match app {
        "codex" => raw.strip_prefix("portable-"),
        "antigravity" => raw.strip_prefix("linux-appimage-"),
        _ => None,
    };
    if physical_id.is_some_and(|id| {
        tx_engine::is_sha256_hex(id) && !id.bytes().any(|b| b.is_ascii_uppercase())
    }) {
        return Ok(raw);
    }
    standard_track(app, raw)
}

fn standard_track(app: &str, raw: &str) -> Result<&'static str, WorkbenchError> {
    match (app, raw) {
        ("claude" | "codex" | "antigravity", "macos-system") if cfg!(target_os = "macos") => {
            Ok("macos-system")
        }
        ("claude" | "codex" | "antigravity", "macos-user") if cfg!(target_os = "macos") => {
            Ok("macos-user")
        }
        ("codex", "macos-system-codex") if cfg!(target_os = "macos") => Ok("macos-system-codex"),
        ("codex", "macos-user-codex") if cfg!(target_os = "macos") => Ok("macos-user-codex"),
        ("claude", _) => normalize_track(raw),
        ("codex", "system") => Ok("system"),
        ("codex", "portable") => Ok("portable"),
        ("antigravity", "windows-user") => Ok("windows-user"),
        ("antigravity", "windows-user-alt") => Ok("windows-user-alt"),
        ("antigravity", "windows-system") => Ok("windows-system"),
        ("antigravity", "linux-appimage") => Ok("linux-appimage"),
        ("antigravity", "linux-opt") => Ok("linux-opt"),
        ("antigravity", "linux-system") => Ok("linux-system"),
        ("antigravity", "linux-user-opt") => Ok("linux-user-opt"),
        ("antigravity", "linux-user") => Ok("linux-user"),
        _ => Err(WorkbenchError::precondition("该客户端不支持此安装类型。")),
    }
}

pub(crate) fn read_client_track(state: &SharedStateRoot, app: &str) -> Option<String> {
    let raw = fs::read_to_string(state.base_dir().join(track_file(app).ok()?)).ok()?;
    let parsed: TrackPreferenceRecord = serde_json::from_str(&raw).ok()?;
    client_track(app, &parsed.track).ok().map(str::to_string)
}

pub(crate) fn write_client_track<'a>(
    state: &SharedStateRoot,
    app: &str,
    track: &'a str,
) -> Result<&'a str, WorkbenchError> {
    let canonical = client_track(app, track)?;
    create_synced_directories(state.base_dir())?;
    let path = state.base_dir().join(track_file(app)?);
    let record = TrackPreferenceRecord {
        schema_version: 1,
        track: canonical.into(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    write_atomic_json(&path, &record, &format!("{app}-track"))?;
    Ok(canonical)
}

pub fn read_preferred_claude_track(state: &SharedStateRoot) -> Option<String> {
    read_client_track(state, "claude")
}

pub fn write_preferred_claude_track(
    state: &SharedStateRoot,
    track: &str,
) -> Result<&'static str, WorkbenchError> {
    write_client_track(state, "claude", standard_track("claude", track)?)
}

pub fn clear_preferred_claude_track(state: &SharedStateRoot) -> Result<(), WorkbenchError> {
    let path = state.base_dir().join(PREFERENCE_FILE_NAME);
    if path.is_file() {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Strip Windows extended-length prefixes (`\\?\` / `//?/`) for human/registry command paths.
pub fn strip_extended_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix("//?/UNC/"))
    {
        return PathBuf::from(format!(r"\\{stripped}"));
    }
    if let Some(stripped) = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
    {
        return PathBuf::from(stripped);
    }
    path.to_path_buf()
}

pub fn normalize_exe_compare_key(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    let unprefixed = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix("//?/"))
        .unwrap_or(trimmed);
    let slashes = unprefixed.replace('\\', "/");
    #[cfg(windows)]
    {
        slashes.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        slashes
    }
}

pub fn path_is_inside_root(exe_or_path: &str, root: &Path) -> bool {
    let target = normalize_exe_compare_key(exe_or_path);
    let root_key = normalize_exe_compare_key(&root.to_string_lossy());
    let root_trimmed = root_key.trim_end_matches('/');
    let target_trimmed = target.trim_end_matches('/');
    !root_trimmed.is_empty()
        && (target_trimmed == root_trimmed
            || target_trimmed.starts_with(&format!("{root_trimmed}/")))
}

pub fn format_protocol_command(
    exe_path: &Path,
    pass_double_dash: bool,
) -> Result<String, WorkbenchError> {
    let clean = strip_extended_prefix(exe_path);
    let display = clean.to_string_lossy();
    if display.is_empty() || display.contains('"') || display.chars().any(|c| c.is_control()) {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "目标可执行文件路径包含非法字符，已拒绝写入协议注册表。",
        ));
    }
    if pass_double_dash {
        Ok(format!("\"{display}\" -- \"%1\""))
    } else {
        Ok(format!("\"{display}\" \"%1\""))
    }
}

pub fn format_claude_protocol_command(exe_path: &Path) -> Result<String, WorkbenchError> {
    format_protocol_command(exe_path, true)
}

pub fn parse_exe_from_protocol_command(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let candidate = rest[..end].trim();
        return (!candidate.is_empty()).then(|| candidate.to_string());
    }
    trimmed
        .split_whitespace()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn client_progid_display_name(app: &str, install_kind: &str) -> &'static str {
    match (app, install_kind) {
        ("claude", "official-installer") => "Claude Desktop（官网安装版）",
        ("claude", "msix-store") => "Claude Desktop（微软商店版）",
        ("claude", "portable") => "Claude Desktop（便携副本）",
        ("codex", "portable") => "Codex Desktop（便携副本）",
        ("codex", "msix-store") => "Codex Desktop（微软商店版）",
        ("antigravity", _) => "Antigravity",
        ("claude", _) => "Claude Desktop",
        ("codex", _) => "Codex Desktop",
        _ => "Desktop Client",
    }
}

pub fn claude_progid_display_name(install_kind: &str, _has_msix_store: bool) -> &'static str {
    client_progid_display_name("claude", install_kind)
}

#[cfg(windows)]
fn protocol_backup_path(state: &SharedStateRoot, app: &str) -> PathBuf {
    state
        .base_dir()
        .join("protocol-backups")
        .join(format!("{app}.json"))
}

pub fn probe_client_protocol_status(
    app: &str,
    active_exe: Option<&str>,
) -> Option<ClientProtocolStatus> {
    let spec = protocol_spec_for_app(app)?;
    #[cfg(not(windows))]
    {
        let _ = (spec, active_exe);
        None
    }
    #[cfg(windows)]
    {
        Some(win_reg::probe_status(spec, active_exe))
    }
}

pub fn probe_claude_protocol_status(active_exe: Option<&str>) -> Option<ClaudeProtocolStatus> {
    probe_client_protocol_status("claude", active_exe).map(|s| ClaudeProtocolStatus::from(&s))
}

pub fn register_client_win32_protocol(
    state: &SharedStateRoot,
    app: &str,
    install_root: &Path,
    exe_path: &Path,
    icon_exe: &Path,
    display_name: &str,
) -> Result<(), WorkbenchError> {
    let spec = protocol_spec_for_app(app)
        .ok_or_else(|| WorkbenchError::precondition(format!("不支持协议注册的客户端：{app}")))?;
    let checked_exe = checked_path(exe_path)?;
    if !checked_exe.is_file() || fs_guard::is_symlink_or_reparse(&checked_exe).unwrap_or(true) {
        return Err(WorkbenchError::precondition(format!(
            "目标可执行文件不存在或不受信任，无法更新 {}:// 协议。",
            spec.scheme
        )));
    }
    let checked_icon = checked_path(icon_exe).unwrap_or_else(|_| checked_exe.clone());
    let command = format_protocol_command(&checked_exe, spec.pass_double_dash)?;
    let icon_path = format!("{},0", strip_extended_prefix(&checked_icon).display());

    #[cfg(windows)]
    {
        let backup_path = protocol_backup_path(state, spec.app);
        let existing_backup: Option<ProtocolBackupRecord> = fs::read(&backup_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());

        let (had_preexisting_hkcu, preexisting_command, preexisting_icon) =
            if let Some(prev) = existing_backup {
                (
                    prev.had_preexisting_hkcu,
                    prev.preexisting_command,
                    prev.preexisting_icon,
                )
            } else {
                let (cmd_opt, icon_opt) = win_reg::read_direct_hkcu_handler(spec.scheme);
                let is_existing_non_empty = cmd_opt.is_some();
                (is_existing_non_empty, cmd_opt, icon_opt)
            };

        win_reg::write_protocol_entries(spec, &command, &icon_path, display_name)?;

        if let Some(parent) = backup_path.parent() {
            let _ = create_synced_directories(parent);
        }
        let rec = ProtocolBackupRecord {
            schema_version: 1,
            app: spec.app.into(),
            scheme: spec.scheme.into(),
            had_preexisting_hkcu,
            preexisting_command,
            preexisting_icon,
            managed_install_root: strip_extended_prefix(install_root).display().to_string(),
            managed_exe_path: strip_extended_prefix(&checked_exe).display().to_string(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        let _ = write_atomic_json(&backup_path, &rec, "proto-backup");
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (state, install_root, command, icon_path, display_name);
        Err(WorkbenchError::precondition(
            "仅 Windows 支持自定义协议回调切换。",
        ))
    }
}

pub fn clear_or_restore_client_protocol(
    state: &SharedStateRoot,
    app: &str,
    removed_root: Option<&Path>,
) -> Result<(), WorkbenchError> {
    let Some(spec) = protocol_spec_for_app(app) else {
        return Ok(());
    };
    #[cfg(not(windows))]
    {
        let _ = (state, spec, removed_root);
        Ok(())
    }
    #[cfg(windows)]
    {
        let backup_path = protocol_backup_path(state, spec.app);
        let backup: Option<ProtocolBackupRecord> = fs::read(&backup_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());

        // Ownership guard: if uninstalling a specific portable root while another installation
        // (e.g. Official Claude) currently owns the protocol, leave the active owner untouched!
        if let Some(root) = removed_root {
            let status = win_reg::probe_status(spec, None);
            let backup_owned = backup
                .as_ref()
                .is_some_and(|b| path_is_inside_root(&b.managed_install_root, root));
            let hkcu_owned = status
                .registered_command_exe
                .as_deref()
                .is_some_and(|exe| path_is_inside_root(exe, root));
            let progid_owned = win_reg::read_progid_exe(spec.progid)
                .as_deref()
                .is_some_and(|exe| path_is_inside_root(exe, root));
            if !backup_owned && !hkcu_owned && !progid_owned {
                return Ok(());
            }
        }

        // Remove CCA's ProgId + Capabilities + RegisteredApplications registration.
        win_reg::remove_cca_progid_entries(spec);

        // For HKCU\Software\Classes\{scheme}: restore a valid pre-CCA official command if its
        // executable still exists outside `removed_root`; otherwise delete our override cleanly
        // so Windows Store MSIX `windows.protocol\{scheme}` takes over cleanly.
        let restored = if let Some(ref rec) = backup {
            if let Some(ref pre_cmd) = rec.preexisting_command {
                let pre_exe = parse_exe_from_protocol_command(pre_cmd);
                let still_valid = pre_exe.as_deref().is_some_and(|exe| {
                    let p = Path::new(exe);
                    p.is_file() && removed_root.is_none_or(|r| !path_is_inside_root(exe, r))
                });
                if still_valid {
                    let icon = rec.preexisting_icon.as_deref().unwrap_or("");
                    win_reg::write_direct_hkcu_handler(spec.scheme, pre_cmd, icon).is_ok()
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if !restored {
            let (cur_cmd, _) = win_reg::read_direct_hkcu_handler(spec.scheme);
            let should_delete_direct = match (
                removed_root,
                cur_cmd.as_deref().and_then(parse_exe_from_protocol_command),
            ) {
                (Some(root), Some(exe)) => path_is_inside_root(&exe, root),
                (None, _) => true,
                (Some(_), None) => false,
            };
            if should_delete_direct {
                win_reg::delete_direct_hkcu_handler(spec.scheme);
            }
        }

        if backup_path.is_file() {
            let _ = fs::remove_file(&backup_path);
        }
        Ok(())
    }
}

pub fn open_windows_default_apps_settings() -> Result<(), WorkbenchError> {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg("ms-settings:defaultapps")
            .spawn()
            .map(|_| ())
            .map_err(|e| WorkbenchError::unknown(format!("打开系统默认应用设置失败：{e}")))
    }
    #[cfg(not(windows))]
    {
        Err(WorkbenchError::precondition(
            "仅 Windows 支持打开系统默认应用设置。",
        ))
    }
}

#[cfg(windows)]
mod win_reg {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW,
        RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT,
        HKEY_CURRENT_USER, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    fn wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn read_reg_sz(root: HKEY, subkey: &str, value_name: Option<&str>) -> Option<String> {
        let subkey_w = wide_null(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Passing valid null-terminated UTF-16 key name and out-pointer.
        let status = unsafe {
            RegOpenKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                KEY_QUERY_VALUE | KEY_WOW64_64KEY,
                &mut hkey,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let val_w = value_name.map(wide_null);
        let val_ptr = val_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let mut reg_type = 0u32;
        let mut byte_len = 0u32;
        // SAFETY: First query gets required byte size for the open HKEY.
        let size_status = unsafe {
            RegQueryValueExW(
                hkey,
                val_ptr,
                std::ptr::null_mut(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if size_status != ERROR_SUCCESS || byte_len == 0 || byte_len > 65536 {
            unsafe { RegCloseKey(hkey) };
            return None;
        }
        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let mut actual_bytes = (buf.len() * 2) as u32;
        // SAFETY: Buffer size matches `actual_bytes`.
        let read_status = unsafe {
            RegQueryValueExW(
                hkey,
                val_ptr,
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr().cast::<u8>(),
                &mut actual_bytes,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if read_status != ERROR_SUCCESS {
            return None;
        }
        let words = (actual_bytes as usize) / 2;
        let slice = &buf[..words.min(buf.len())];
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let text = String::from_utf16_lossy(&slice[..end]).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    fn has_any_subkey(root: HKEY, subkey: &str) -> bool {
        let subkey_w = wide_null(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Read-only key open with KEY_ENUMERATE_SUB_KEYS.
        let status = unsafe {
            RegOpenKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                KEY_ENUMERATE_SUB_KEYS | KEY_WOW64_64KEY,
                &mut hkey,
            )
        };
        if status != ERROR_SUCCESS {
            return false;
        }
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        // SAFETY: Enumerating index 0 into valid stack buffer.
        let enum_status = unsafe {
            RegEnumKeyExW(
                hkey,
                0,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        unsafe { RegCloseKey(hkey) };
        enum_status == ERROR_SUCCESS && enum_status != ERROR_NO_MORE_ITEMS
    }

    fn write_reg_sz(
        root: HKEY,
        subkey: &str,
        value_name: Option<&str>,
        value: &str,
    ) -> Result<(), WorkbenchError> {
        let subkey_w = wide_null(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Creates or opens HKCU subkey with KEY_SET_VALUE.
        let status = unsafe {
            RegCreateKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                std::ptr::null_mut(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(WorkbenchError::unknown(format!(
                "无法创建或打开注册表项 {subkey}（错误码 {status}）。"
            )));
        }
        let val_w = value_name.map(wide_null);
        let val_ptr = val_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let data_w = wide_null(value);
        let byte_len = (data_w.len() * 2) as u32;
        // SAFETY: `data_w` is null-terminated UTF-16 matching `byte_len`.
        let set_status = unsafe {
            RegSetValueExW(
                hkey,
                val_ptr,
                0,
                REG_SZ,
                data_w.as_ptr().cast::<u8>(),
                byte_len,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if set_status != ERROR_SUCCESS {
            return Err(WorkbenchError::unknown(format!(
                "写入注册表项 {subkey} 失败（错误码 {set_status}）。"
            )));
        }
        Ok(())
    }

    fn delete_reg_tree(root: HKEY, subkey: &str) {
        let subkey_w = wide_null(subkey);
        // SAFETY: Deletes user-scoped HKCU subkey tree if present.
        unsafe {
            let _ = RegDeleteTreeW(root, subkey_w.as_ptr());
        }
    }

    fn delete_reg_value(root: HKEY, subkey: &str, value_name: &str) {
        let subkey_w = wide_null(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Opens HKCU subkey to delete a single named value.
        let status = unsafe {
            RegOpenKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                KEY_SET_VALUE | KEY_WOW64_64KEY,
                &mut hkey,
            )
        };
        if status != ERROR_SUCCESS {
            return;
        }
        let val_w = wide_null(value_name);
        // SAFETY: Deleting named value from valid open handle.
        unsafe {
            let _ = RegDeleteValueW(hkey, val_w.as_ptr());
            RegCloseKey(hkey);
        }
    }

    pub(super) fn read_direct_hkcu_handler(scheme: &str) -> (Option<String>, Option<String>) {
        let cmd = read_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"Software\Classes\{scheme}\shell\open\command"),
            None,
        );
        let icon = read_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"Software\Classes\{scheme}\DefaultIcon"),
            None,
        );
        (cmd, icon)
    }

    pub(super) fn read_progid_exe(progid: &str) -> Option<String> {
        read_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"Software\Classes\{progid}\shell\open\command"),
            None,
        )
        .as_deref()
        .and_then(parse_exe_from_protocol_command)
    }

    pub(super) fn write_direct_hkcu_handler(
        scheme: &str,
        command: &str,
        icon_path: &str,
    ) -> Result<(), WorkbenchError> {
        let base = format!(r"Software\Classes\{scheme}");
        write_reg_sz(HKEY_CURRENT_USER, &base, None, &format!("URL:{scheme}"))?;
        write_reg_sz(HKEY_CURRENT_USER, &base, Some("URL Protocol"), "")?;
        if !icon_path.is_empty() {
            write_reg_sz(
                HKEY_CURRENT_USER,
                &format!(r"{base}\DefaultIcon"),
                None,
                icon_path,
            )?;
        }
        write_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"{base}\shell\open\command"),
            None,
            command,
        )?;
        Ok(())
    }

    pub(super) fn delete_direct_hkcu_handler(scheme: &str) {
        delete_reg_tree(HKEY_CURRENT_USER, &format!(r"Software\Classes\{scheme}"));
    }

    pub(super) fn remove_cca_progid_entries(spec: ClientProtocolSpec) {
        delete_reg_tree(
            HKEY_CURRENT_USER,
            &format!(r"Software\Classes\{}", spec.progid),
        );
        delete_reg_tree(HKEY_CURRENT_USER, spec.capabilities_root_subkey);
        delete_reg_value(
            HKEY_CURRENT_USER,
            r"Software\RegisteredApplications",
            spec.reg_app_name,
        );
    }

    pub(super) fn probe_status(
        spec: ClientProtocolSpec,
        active_exe: Option<&str>,
    ) -> ClientProtocolStatus {
        let active_key = active_exe.map(normalize_exe_compare_key);
        let (registered_cmd, _) = read_direct_hkcu_handler(spec.scheme);
        let registered_command_exe = registered_cmd
            .as_deref()
            .and_then(parse_exe_from_protocol_command);
        let matches_active_exe = match (&registered_command_exe, &active_key) {
            (Some(reg), Some(active)) => normalize_exe_compare_key(reg) == *active,
            _ => false,
        };

        let progid_exe = read_progid_exe(spec.progid);
        let win32_progid_registered = match (&progid_exe, &active_key) {
            (Some(reg), Some(active)) => normalize_exe_compare_key(reg) == *active,
            _ => false,
        };

        let msix_protocol_present = has_any_subkey(
            HKEY_CLASSES_ROOT,
            &format!(
                r"Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\PackageRepository\Extensions\windows.protocol\{}",
                spec.scheme
            ),
        );

        let user_choice_progid = read_reg_sz(
            HKEY_CURRENT_USER,
            &format!(
                r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{}\UserChoiceLatest\ProgId",
                spec.scheme
            ),
            Some("ProgId"),
        )
        .or_else(|| {
            read_reg_sz(
                HKEY_CURRENT_USER,
                &format!(
                    r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{}\UserChoice",
                    spec.scheme
                ),
                Some("ProgId"),
            )
        });

        ClientProtocolStatus {
            scheme: spec.scheme.into(),
            cca_progid: spec.progid.into(),
            registered_command_exe,
            msix_protocol_present,
            matches_active_exe,
            win32_progid_registered,
            user_choice_progid,
        }
    }

    pub(super) fn write_protocol_entries(
        spec: ClientProtocolSpec,
        command: &str,
        icon_path: &str,
        display_name: &str,
    ) -> Result<(), WorkbenchError> {
        // 1. Direct HKCU handler (effective immediately when no competing MSIX intercepts).
        write_direct_hkcu_handler(spec.scheme, command, icon_path)?;

        // 2. Official Win32 ProgId + Capabilities + RegisteredApplications so Windows Settings
        //    → Default Apps lists this exact client alongside any Microsoft Store app.
        let prog_base = format!(r"Software\Classes\{}", spec.progid);
        write_reg_sz(HKEY_CURRENT_USER, &prog_base, None, display_name)?;
        write_reg_sz(HKEY_CURRENT_USER, &prog_base, Some("URL Protocol"), "")?;
        write_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"{prog_base}\Application"),
            Some("ApplicationName"),
            display_name,
        )?;
        write_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"{prog_base}\Application"),
            Some("ApplicationIcon"),
            icon_path,
        )?;
        write_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"{prog_base}\DefaultIcon"),
            None,
            icon_path,
        )?;
        write_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"{prog_base}\shell\open\command"),
            None,
            command,
        )?;
        write_reg_sz(
            HKEY_CURRENT_USER,
            spec.capabilities_subkey,
            Some("ApplicationName"),
            display_name,
        )?;
        write_reg_sz(
            HKEY_CURRENT_USER,
            spec.capabilities_subkey,
            Some("ApplicationDescription"),
            spec.description,
        )?;
        write_reg_sz(
            HKEY_CURRENT_USER,
            &format!(r"{}\URLAssociations", spec.capabilities_subkey),
            Some(spec.scheme),
            spec.progid,
        )?;
        write_reg_sz(
            HKEY_CURRENT_USER,
            r"Software\RegisteredApplications",
            Some(spec.reg_app_name),
            spec.capabilities_subkey,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_protocol_commands_roundtrip() {
        let exe = PathBuf::from(r"\\?\C:\Users\demo\.claude\portable-app\app\Claude.exe");
        let cmd = format_claude_protocol_command(&exe).unwrap();
        assert_eq!(
            cmd,
            r#""C:\Users\demo\.claude\portable-app\app\Claude.exe" -- "%1""#
        );
        let parsed = parse_exe_from_protocol_command(&cmd).unwrap();
        assert_eq!(
            normalize_exe_compare_key(&parsed),
            normalize_exe_compare_key(r"C:\Users\demo\.claude\portable-app\app\Claude.exe")
        );

        let ag_cmd = format_protocol_command(
            Path::new(r"C:\Users\demo\Antigravity\Antigravity.exe"),
            false,
        )
        .unwrap();
        assert_eq!(
            ag_cmd,
            r#""C:\Users\demo\Antigravity\Antigravity.exe" "%1""#
        );
    }

    #[test]
    fn rejects_quotes_or_control_chars_in_protocol_exe() {
        let bad = PathBuf::from("C:\\Users\\demo\\cl\"aude.exe");
        assert!(format_claude_protocol_command(&bad).is_err());
    }

    #[test]
    fn preferred_track_persists_validates_and_folds_legacy_store_values() {
        let temp = tempfile::tempdir().unwrap();
        let state = SharedStateRoot::with_base_dir(temp.path().to_path_buf());
        assert_eq!(read_preferred_claude_track(&state), None);
        assert!(write_preferred_claude_track(&state, "invalid").is_err());
        assert_eq!(
            write_preferred_claude_track(&state, "store-msix").unwrap(),
            "store"
        );
        assert_eq!(
            read_preferred_claude_track(&state).as_deref(),
            Some("store")
        );
        assert_eq!(
            write_preferred_claude_track(&state, "store-portable").unwrap(),
            "store"
        );
        assert_eq!(
            read_preferred_claude_track(&state).as_deref(),
            Some("store")
        );
        assert_eq!(
            write_preferred_claude_track(&state, "official").unwrap(),
            "official"
        );
        assert_eq!(
            read_preferred_claude_track(&state).as_deref(),
            Some("official")
        );
        clear_preferred_claude_track(&state).unwrap();
        assert_eq!(read_preferred_claude_track(&state), None);
    }

    #[test]
    fn protocol_spec_covers_all_three_clients() {
        assert_eq!(protocol_spec_for_app("claude").unwrap().scheme, "claude");
        assert_eq!(protocol_spec_for_app("codex").unwrap().scheme, "codex");
        assert_eq!(
            protocol_spec_for_app("antigravity").unwrap().scheme,
            "antigravity"
        );
        assert!(protocol_spec_for_app("unknown").is_none());
    }
}
