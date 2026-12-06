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

/// Marker substring embedded in CCA-managed `statusLine.command` entries so CCA can
/// distinguish its own command from a user-configured custom `statusLine` (e.g. `ccstatusline`).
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

fn is_cca_managed_statusline(value: &Value) -> bool {
    value
        .as_object()
        .and_then(|o| o.get("command"))
        .and_then(Value::as_str)
        .is_some_and(|cmd| cmd.contains(CCA_STATUSLINE_MARKER))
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
        || !trimmed.contains(CCA_STATUSLINE_MARKER)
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
        let cmd = "cca-helper --cca-claude-statusline";
        assert!(plan_claude_code_statusline_patch(&custom, cmd).is_err());

        let (untouched, removed) = plan_claude_code_statusline_remove(&custom).unwrap();
        assert!(!removed);
        assert_eq!(untouched["statusLine"]["command"], "npx -y ccstatusline");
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
