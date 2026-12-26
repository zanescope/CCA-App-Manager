//! Official, zero-patch Claude Code `statusLine` configuration planner and privacy-safe
//! status formatter (`~/.claude/settings.json`).
//!
//! Uses Claude Code's documented `statusLine` (`{ "type": "command", "command": "..." }`)
//! hook so CLI users see their active CCA route and key verification status without binary
//! patching or extra background daemons. Refuses to overwrite non-CCA user `statusLine`
//! commands unless explicitly owned by CCA.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::{ClaudeError, Result};

/// Sole argument of the CCA-managed Claude Code status line helper.
pub const CCA_STATUSLINE_MARKER: &str = "--cca-claude-statusline";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeStatusLinePlan {
    pub settings_json: Value,
    pub command: String,
    pub already_up_to_date: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeStatusLineInput<'a> {
    pub active_slot_label: &'a str,
    pub model_display: Option<&'a str>,
    pub key_verified: Option<bool>,
    pub amount_masked: bool,
    pub amount_display: Option<&'a str>,
}

// Both the installer and the upgrade path emit one quoted absolute executable
// followed by exactly one argument. A wrapper may mention the same flag.
fn is_statusline_command(command: &str) -> bool {
    let Some(executable) = command
        .strip_suffix(CCA_STATUSLINE_MARKER)
        .and_then(|s| s.strip_suffix(' '))
    else {
        return false;
    };
    let Some(path) = executable
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .or_else(|| {
            executable
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
        })
    else {
        return false;
    };
    let absolute = path.starts_with('/')
        || path.starts_with(r"\\")
        || matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
    absolute
        && !path
            .chars()
            .any(|c| c.is_control() || matches!(c, '\'' | '"' | '$' | '`'))
}

fn is_cca_managed_statusline(value: &Value) -> bool {
    // Extra fields (e.g. padding) are user edits, not ours to remove.
    value.as_object().is_some_and(|entry| {
        entry.len() == 2
            && entry.get("type").and_then(Value::as_str) == Some("command")
            && entry
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(is_statusline_command)
    })
}

/// Plan a safe, conflict-checked installation of CCA's Claude Code `statusLine` entry.
/// Rejects commands containing control characters or missing `CCA_STATUSLINE_MARKER`,
/// and refuses to clobber an existing third-party `statusLine` configuration.
pub fn plan_claude_code_statusline_patch(
    existing_settings: &Value,
    helper_command: &str,
) -> Result<ClaudeStatusLinePlan> {
    let trimmed = helper_command.trim();
    if helper_command.chars().any(char::is_control)
        || trimmed.is_empty()
        || !is_statusline_command(trimmed)
    {
        return Err(ClaudeError::InvalidPack(
            "Claude Code statusLine 命令无效或缺少 CCA 托管标识。".into(),
        ));
    }

    let mut root = match existing_settings {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        _ => {
            return Err(ClaudeError::InvalidPack(
                "Claude Code settings.json 根节点必须为 JSON 对象。".into(),
            ));
        }
    };

    if let Some(existing) = root.get("statusLine") {
        if !existing.is_null() && !is_cca_managed_statusline(existing) {
            return Err(ClaudeError::InvalidPack(
                "检测到用户自定义 statusLine 配置，已拒绝覆盖。".into(),
            ));
        }
    }

    let desired = json!({
        "type": "command",
        "command": trimmed,
    });
    let already_up_to_date = root.get("statusLine") == Some(&desired);
    root.insert("statusLine".into(), desired);

    Ok(ClaudeStatusLinePlan {
        settings_json: Value::Object(root),
        command: trimmed.to_string(),
        already_up_to_date,
    })
}

/// Remove a CCA-managed `statusLine` entry from `~/.claude/settings.json`.
/// Preserves user-authored `statusLine` configurations untouched.
pub fn plan_claude_code_statusline_remove(existing_settings: &Value) -> Result<(Value, bool)> {
    let mut root = match existing_settings {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        _ => {
            return Err(ClaudeError::InvalidPack(
                "Claude Code settings.json 根节点必须为 JSON 对象。".into(),
            ));
        }
    };

    let removed = if root
        .get("statusLine")
        .is_some_and(is_cca_managed_statusline)
    {
        root.remove("statusLine");
        true
    } else {
        false
    };
    Ok((Value::Object(root), removed))
}

/// Strip ANSI/OSC/CSI terminal escape sequences and C0/C1 control characters and clamp length
/// so untrusted stdin fields (e.g. `model.display_name`) can never spoof terminal output.
fn sanitize_terminal_segment(raw: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_chars));
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    // CSI sequence ends at 0x40..=0x7E
                    for ch in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    // OSC sequence ends at BEL (\x07) or ST (\x1b\\)
                    while let Some(ch) = chars.next() {
                        if ch == '\x07' {
                            break;
                        }
                        if ch == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            continue;
        }
        if out.chars().count() >= max_chars {
            break;
        }
        out.push(c);
    }
    out.trim().to_string()
}

/// Format a single-line, privacy-safe status string for Claude Code's `statusLine` stdout.
/// When `amount_masked` is true, never outputs balance amounts even if `amount_display` is `Some`.
pub fn format_claude_statusline(input: &ClaudeStatusLineInput<'_>) -> String {
    let mut parts = Vec::with_capacity(4);
    let slot = sanitize_terminal_segment(input.active_slot_label, 32);
    parts.push(format!(
        "CCA: {}",
        if slot.is_empty() { "Official" } else { &slot }
    ));
    if let Some(model) = input
        .model_display
        .map(|s| sanitize_terminal_segment(s, 64))
        .filter(|s| !s.is_empty())
    {
        parts.push(model);
    }
    match input.key_verified {
        Some(true) => parts.push("Key: OK".into()),
        Some(false) => parts.push("Key: Invalid".into()),
        None => parts.push("Key: Unverified".into()),
    }
    if input.amount_masked {
        parts.push("Bal: ****".into());
    } else if let Some(amount) = input
        .amount_display
        .map(|s| sanitize_terminal_segment(s, 32))
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("Bal: {amount}"));
    } else {
        parts.push("Bal: --".into());
    }
    parts.join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_idempotently_and_removes_without_touching_other_settings() {
        let initial = json!({
            "env": { "ANTHROPIC_BASE_URL": "https://api.example.com" },
            "theme": "dark"
        });
        let cmd = "\"C:/Program Files/CCA/cca-status.exe\" --cca-claude-statusline";
        let p1 = plan_claude_code_statusline_patch(&initial, cmd).unwrap();
        assert!(!p1.already_up_to_date);
        assert_eq!(p1.settings_json["statusLine"]["type"], "command");
        assert_eq!(p1.settings_json["statusLine"]["command"], cmd);
        assert_eq!(p1.settings_json["theme"], "dark");

        let p2 = plan_claude_code_statusline_patch(&p1.settings_json, cmd).unwrap();
        assert!(p2.already_up_to_date);

        let (restored, removed) = plan_claude_code_statusline_remove(&p2.settings_json).unwrap();
        assert!(removed);
        assert!(restored.get("statusLine").is_none());
        assert_eq!(restored["theme"], "dark");
    }

    #[test]
    fn refuses_to_overwrite_or_remove_custom_user_statusline() {
        let custom = json!({
            "statusLine": {
                "type": "command",
                "command": "npx -y ccstatusline"
            }
        });
        let cmd = "'/Applications/CCA.app/Contents/MacOS/cca' --cca-claude-statusline";
        assert!(plan_claude_code_statusline_patch(&custom, cmd).is_err());

        let (untouched, removed) = plan_claude_code_statusline_remove(&custom).unwrap();
        assert!(!removed);
        assert_eq!(untouched["statusLine"]["command"], "npx -y ccstatusline");
    }

    #[test]
    fn statusline_only_updates_the_generated_command_and_preserves_user_edits() {
        let first =
            "'/Applications/早期 版本.app/Contents/MacOS/cca-app-manager' --cca-claude-statusline";
        let moved =
            "'/Applications/新 版本.app/Contents/MacOS/cca-app-manager' --cca-claude-statusline";
        let settings = json!({"theme":"dark"});
        let installed = plan_claude_code_statusline_patch(&settings, first).unwrap();
        let updated = plan_claude_code_statusline_patch(&installed.settings_json, moved).unwrap();
        assert_eq!(updated.settings_json["statusLine"]["command"], moved);
        assert_eq!(
            plan_claude_code_statusline_remove(&updated.settings_json).unwrap(),
            (settings, true)
        );

        for user_entry in [
            json!({"type":"command", "command":format!("{first} | my-formatter")}),
            json!({"type":"command", "command":"echo --cca-claude-statusline"}),
            json!({"type":"command", "command":format!("MY_TTY=1 {first}")}),
            json!({"type":"command", "command":format!("{first}-preview")}),
            json!({"type":"command", "command":first, "padding":1}),
            json!({"type":"custom", "command":first}),
        ] {
            let custom = json!({"statusLine":user_entry});
            assert!(plan_claude_code_statusline_patch(&custom, moved).is_err());
            assert_eq!(
                plan_claude_code_statusline_remove(&custom).unwrap(),
                (custom, false)
            );
        }
    }

    #[test]
    fn formatter_enforces_privacy_mask() {
        let masked = format_claude_statusline(&ClaudeStatusLineInput {
            active_slot_label: "Provider",
            model_display: Some("claude-sonnet-4-5"),
            key_verified: Some(true),
            amount_masked: true,
            amount_display: Some("$12.34"),
        });
        assert!(!masked.contains("12.34"));
        assert!(masked.contains("Bal: ****"));

        let revealed = format_claude_statusline(&ClaudeStatusLineInput {
            active_slot_label: "Provider",
            model_display: Some("claude-sonnet-4-5"),
            key_verified: Some(true),
            amount_masked: false,
            amount_display: Some("$12.34"),
        });
        assert!(revealed.contains("Bal: $12.34"));
    }
}
