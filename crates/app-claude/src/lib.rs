//! Claude Desktop (3P API mode) & Claude Code detection, structural JS literal
//! protection rules, and safe settings patch planning.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::PathBuf;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Short literals that double as React icon glyph names, event types, or enum keys
/// in Claude Desktop frontend bundles. Replacing these statically breaks icons or crashes views.
pub const STRUCTURAL_JS_LITERALS: &[&str] = &[
    "Search",
    "Add",
    "Copy",
    "Check",
    "Tasks",
    "Settings",
    "Command",
    "Cancel",
    "Sort",
    "Voice",
    "Default",
    "Arguments",
    "Normal",
    "All",
    "Application",
    "Medium",
    "Motion",
    "Thinking",
    "Verbose",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeInstallation {
    pub detected: bool,
    pub install_kind: String, // "official-installer" | "msix-store" | "macos-app" | "not-found"
    pub install_root: Option<String>,
    pub app_asar_path: Option<String>,
    pub frontend_asar_path: Option<String>,
    pub exe_path: Option<String>,
    pub has_backup: bool,
    pub cli_detected: bool,
    pub settings_path: Option<String>,
    pub has_stale_api_key_helper: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeCodePatchPlan {
    pub base_url: String,
    pub removed_api_key_helper: bool,
    pub env_updates: Map<String, Value>,
    pub warnings: Vec<String>,
}

/// Returns `true` if a candidate JS literal must NOT be statically translated because it is
/// either a pure lowercase identifier (e.g. `tokens`, `hours`), a high-risk icon/enum name,
/// or appears right after a structural property key (`icon:`, `glyph:`, `role:`, `type:`).
pub fn should_skip_js_replacement(literal_unquoted: &str, preceding_context: &str) -> bool {
    let trimmed = literal_unquoted.trim();
    if trimmed.is_empty() {
        return true;
    }
    // Pure lowercase identifier (e.g. "tokens", "hours", "matches") is nearly always a code key.
    if trimmed
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase())
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return true;
    }
    if STRUCTURAL_JS_LITERALS.contains(&trimmed) {
        return true;
    }
    let ctx_re = Regex::new(
        r"(?i)(?:^|[^A-Za-z0-9_$-])(?:as|component|displayName|glyph|[\w$-]*icon(?:Name)?|name|role|type)\s*[:=]\s*$",
    )
    .expect("valid structural context regex");
    ctx_re.is_match(preceding_context)
}

/// Normalize Anthropic base URL for Claude Code (must NOT end with `/v1`).
pub fn normalize_anthropic_base_url(raw: &str) -> String {
    let mut url = raw.trim().trim_end_matches('/').to_string();
    if let Some(stripped) = url.strip_suffix("/v1") {
        url = stripped.trim_end_matches('/').to_string();
    }
    url
}

/// Build a safe patch plan for `~/.claude/settings.json` (cleans stale `apiKeyHelper`,
/// normalizes `ANTHROPIC_BASE_URL` without `/v1`, and populates model role mappings to prevent 403).
pub fn plan_claude_code_settings_patch(
    existing_settings: &Value,
    raw_base_url: &str,
    api_key: &str,
    sonnet_model: Option<&str>,
    opus_model: Option<&str>,
    haiku_model: Option<&str>,
    subagent_model: Option<&str>,
) -> ClaudeCodePatchPlan {
    let base_url = normalize_anthropic_base_url(raw_base_url);
    let removed_api_key_helper = existing_settings.get("apiKeyHelper").is_some();

    let mut env_updates = Map::new();
    env_updates.insert("ANTHROPIC_BASE_URL".into(), Value::String(base_url.clone()));
    env_updates.insert(
        "ANTHROPIC_AUTH_TOKEN".into(),
        Value::String(api_key.trim().to_string()),
    );
    if let Some(m) = sonnet_model.filter(|s| !s.trim().is_empty()) {
        env_updates.insert(
            "ANTHROPIC_DEFAULT_SONNET_MODEL".into(),
            Value::String(m.trim().to_string()),
        );
    }
    if let Some(m) = opus_model.filter(|s| !s.trim().is_empty()) {
        env_updates.insert(
            "ANTHROPIC_DEFAULT_OPUS_MODEL".into(),
            Value::String(m.trim().to_string()),
        );
    }
    if let Some(m) = haiku_model.filter(|s| !s.trim().is_empty()) {
        env_updates.insert(
            "ANTHROPIC_DEFAULT_HAIKU_MODEL".into(),
            Value::String(m.trim().to_string()),
        );
    }
    if let Some(m) = subagent_model.filter(|s| !s.trim().is_empty()) {
        env_updates.insert(
            "CLAUDE_CODE_SUBAGENT_MODEL".into(),
            Value::String(m.trim().to_string()),
        );
    }

    let mut warnings = Vec::new();
    if removed_api_key_helper {
        warnings.push("检测到旧的 apiKeyHelper 残留字段，写入时将自动清理以防 401 鉴权冲突。".into());
    }
    if haiku_model.is_none() || subagent_model.is_none() {
        warnings.push("建议同时配置 Haiku 与 Subagent 模型映射，防止后台子任务携带旧模型名触发 403。".into());
    }

    ClaudeCodePatchPlan {
        base_url,
        removed_api_key_helper,
        env_updates,
        warnings,
    }
}

fn find_on_path(binary: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                dir.join(binary).is_file()
                    || dir.join(format!("{binary}.exe")).is_file()
                    || dir.join(format!("{binary}.cmd")).is_file()
            })
        })
        .unwrap_or(false)
}

pub fn detect_claude_installation() -> ClaudeInstallation {
    let cli_detected = find_on_path("claude");
    let settings_file = directories::UserDirs::new()
        .map(|u| u.home_dir().join(".claude").join("settings.json"));
    let (settings_path, has_stale_api_key_helper) = match settings_file {
        Some(p) if p.is_file() => {
            let stale = fs::read_to_string(&p)
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .and_then(|v| v.get("apiKeyHelper").cloned())
                .is_some();
            (Some(p.display().to_string()), stale)
        }
        Some(p) => (Some(p.display().to_string()), false),
        None => (None, false),
    };

    let mut notes = Vec::new();
    if has_stale_api_key_helper {
        notes.push("~/.claude/settings.json 存在 apiKeyHelper 残留，换站前建议清理。".into());
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local).join("AnthropicClaude");
            if base.is_dir() {
                if let Ok(entries) = fs::read_dir(&base) {
                    let mut app_dirs: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| {
                            p.is_dir()
                                && p.file_name()
                                    .and_then(|n| n.to_str())
                                    .is_some_and(|n| n.starts_with("app-"))
                        })
                        .collect();
                    app_dirs.sort();
                    if let Some(latest) = app_dirs.pop() {
                        let resources = latest.join("resources");
                        let app_asar = resources.join("app.asar");
                        let ion_asar = resources.join("ion-dist.asar");
                        let exe = latest.join("Claude.exe");
                        let has_backup = asar_core::default_backup_path(&app_asar).exists()
                            || asar_core::default_backup_path(&ion_asar).exists();
                        notes.push("检测到官网安装包版 Claude Desktop；汉化前请确保结束 Claude.exe 与 cowork-svc.exe。".into());
                        return ClaudeInstallation {
                            detected: app_asar.is_file() || ion_asar.is_file(),
                            install_kind: "official-installer".into(),
                            install_root: Some(latest.display().to_string()),
                            app_asar_path: app_asar.is_file().then(|| app_asar.display().to_string()),
                            frontend_asar_path: ion_asar.is_file().then(|| ion_asar.display().to_string()),
                            exe_path: exe.is_file().then(|| exe.display().to_string()),
                            has_backup,
                            cli_detected,
                            settings_path,
                            has_stale_api_key_helper,
                            notes,
                        };
                    }
                }
            }
        }

        let win_apps = PathBuf::from(r"C:\Program Files\WindowsApps");
        if let Ok(entries) = fs::read_dir(&win_apps) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("Claude_") {
                    let root = entry.path();
                    let resources = root.join("app").join("resources");
                    let app_asar = resources.join("app.asar");
                    let ion_asar = resources.join("ion-dist.asar");
                    notes.push("检测到 MSIX / AppX 布局的 Claude Desktop，WindowsApps 受系统 ACL 保护。".into());
                    return ClaudeInstallation {
                        detected: true,
                        install_kind: "msix-store".into(),
                        install_root: Some(root.display().to_string()),
                        app_asar_path: app_asar.is_file().then(|| app_asar.display().to_string()),
                        frontend_asar_path: ion_asar.is_file().then(|| ion_asar.display().to_string()),
                        exe_path: None,
                        has_backup: false,
                        cli_detected,
                        settings_path,
                        has_stale_api_key_helper,
                        notes,
                    };
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let app = PathBuf::from("/Applications/Claude.app");
        let resources = app.join("Contents/Resources");
        let app_asar = resources.join("app.asar");
        let ion_asar = resources.join("ion-dist.asar");
        if app_asar.is_file() || ion_asar.is_file() {
            let has_backup = asar_core::default_backup_path(&app_asar).exists()
                || asar_core::default_backup_path(&ion_asar).exists();
            notes.push("检测到 macOS Claude.app；Electron 37+ 汉化后需同步 Electron Framework 摘要槽位并保留虚拟化权限。".into());
            return ClaudeInstallation {
                detected: true,
                install_kind: "macos-app".into(),
                install_root: Some(app.display().to_string()),
                app_asar_path: app_asar.is_file().then(|| app_asar.display().to_string()),
                frontend_asar_path: ion_asar.is_file().then(|| ion_asar.display().to_string()),
                exe_path: None,
                has_backup,
                cli_detected,
                settings_path,
                has_stale_api_key_helper,
                notes,
            };
        }
    }

    notes.push("未在本机默认目录检测到 Claude Desktop（第三方 API 模式汉化目标）。".into());
    ClaudeInstallation {
        detected: false,
        install_kind: "not-found".into(),
        install_root: None,
        app_asar_path: None,
        frontend_asar_path: None,
        exe_path: None,
        has_backup: false,
        cli_detected,
        settings_path,
        has_stale_api_key_helper,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn structural_js_guard_protects_keys_and_icons() {
        assert!(should_skip_js_replacement("tokens", "label:"));
        assert!(should_skip_js_replacement("Add", "title:"));
        assert!(should_skip_js_replacement("Settings", "label:"));
        assert!(should_skip_js_replacement("CustomWidget", "primaryIcon: "));
        assert!(!should_skip_js_replacement("New Conversation", "title: "));
    }

    #[test]
    fn claude_code_patch_strips_v1_and_flags_stale_helper() {
        let existing = json!({ "apiKeyHelper": "/old/helper.sh" });
        let plan = plan_claude_code_settings_patch(
            &existing,
            "https://api.example.com/v1/",
            "sk-test-123",
            Some("claude-sonnet-5-5"),
            Some("claude-opus-5-5"),
            Some("claude-haiku-5-5"),
            Some("claude-haiku-5-5"),
        );
        assert_eq!(plan.base_url, "https://api.example.com");
        assert!(plan.removed_api_key_helper);
        assert_eq!(
            plan.env_updates.get("ANTHROPIC_BASE_URL").unwrap(),
            "https://api.example.com"
        );
        assert_eq!(
            plan.env_updates.get("CLAUDE_CODE_SUBAGENT_MODEL").unwrap(),
            "claude-haiku-5-5"
        );
    }
}
