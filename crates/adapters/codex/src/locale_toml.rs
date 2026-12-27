//! Semantic TOML editing for Codex `config.toml` (`[desktop] localeOverride`) using `toml_edit`,
//! with immutable first-write `LocaleFieldPatch` persistence and bidirectional conflict protection.
//!
//! Guarantees:
//! - Handles `[ desktop ]`, quoted keys (`"localeOverride"`, `'localeOverride'`), dotted keys,
//!   inline tables, comments, and CRLF/LF preservation without producing duplicate sections/keys.
//! - Records the first-write original state once in `LocaleFieldPatch`; repeat localization NEVER
//!   overwrites the initial undo baseline.
//! - Repeat localization checks `desktop.localeOverride` first: if the user manually changed it
//!   (e.g. `"ja-JP"`), preserves the user's setting unless `force_override == true`.
//! - Undo checks `desktop.localeOverride` first: if still equal to `written_value`, reverts ONLY
//!   that field (removing `[desktop]` only if we created it and it is now empty, and deleting
//!   `config.toml` only if we created it and nothing else remains); if user modified it, detects
//!   the conflict and preserves both the user's locale and all added models/providers/projects/comments.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::ops::Range;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use toml_edit::{Document, Item, Value};

use crate::{CodexError, Result};

/// Immutable first-write field patch record for `config.toml`'s `desktop.localeOverride`.
/// Read-only, zero-secret summary of the active Codex route parsed from `$CODEX_HOME/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCodexRouteSummary {
    pub active_slot: String,
    pub model_provider: String,
    pub model: Option<String>,
    pub provider_base_url: Option<String>,
}

/// Inspect Codex `config.toml` read-only without ever reading or returning API keys or tokens.
pub fn read_local_codex_route_summary(config_toml_path: Option<&Path>) -> LocalCodexRouteSummary {
    const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
    let fallback = LocalCodexRouteSummary {
        active_slot: "official".into(),
        model_provider: "openai".into(),
        model: None,
        provider_base_url: None,
    };
    let Some(path) = config_toml_path else {
        return fallback;
    };
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return fallback;
    };
    if fs_guard::is_redirect(path, &meta).unwrap_or(true)
        || !meta.is_file()
        || meta.len() > MAX_CONFIG_BYTES
    {
        return fallback;
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return fallback;
    };
    let Ok(doc) = Document::parse(raw) else {
        return fallback;
    };
    let active_profile = doc
        .get("profile")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|name| doc.get("profiles").and_then(|t| t.get(name)));
    let lookup_str = |key: &str| -> Option<String> {
        active_profile
            .and_then(|p| p.get(key))
            .or_else(|| doc.get(key))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let model = lookup_str("model");
    let model_provider = lookup_str("model_provider").unwrap_or_else(|| "openai".into());
    let openai_base_url = lookup_str("openai_base_url");
    let custom_provider = !model_provider.eq_ignore_ascii_case("openai");
    let provider_base_url = if custom_provider {
        doc.get("model_providers")
            .and_then(|t| t.get(&model_provider))
            .and_then(|p| p.get("base_url"))
            .and_then(|u| u.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or(openai_base_url)
    } else {
        openai_base_url
    };
    let is_provider = custom_provider || provider_base_url.is_some();
    LocalCodexRouteSummary {
        active_slot: if is_provider {
            "provider".into()
        } else {
            "official".into()
        },
        model_provider,
        model,
        provider_base_url,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocaleFieldPatch {
    pub schema_version: u32,
    pub config_path: String,
    pub config_existed_before: bool,
    pub desktop_table_existed_before: bool,
    pub previous_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_literal: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    added_header_newline: bool,
    // Older v1 writers created an explicit [desktop] if the table was initially missing.
    // Current writers create a dotted key and therefore never own a later explicit header.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    created_desktop_as_dotted_key: bool,
    pub written_value: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocaleApplyPlan {
    /// Write updated `config.toml` bytes; `patch_to_persist` is `Some` on first write (or when
    /// `written_value` updates while preserving the immutable initial baseline fields).
    Apply {
        new_config_bytes: Vec<u8>,
        patch_to_persist: Option<LocaleFieldPatch>,
        previous_value: Option<String>,
        written_value: String,
    },
    /// `desktop.localeOverride` already holds the target locale and matches `LocaleFieldPatch`.
    NoOpAlreadyApplied { written_value: String },
    /// User manually modified `desktop.localeOverride` after our initial write; preserved intact!
    SkippedUserModified {
        current_value: Option<String>,
        expected_written_value: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocaleRevertPlan {
    /// Clean field-level undo: `new_config_bytes == Some(bytes)` writes updated TOML;
    /// `new_config_bytes == None` deletes `config.toml` (only when `!config_existed_before`
    /// and the file contains zero remaining keys/comments).
    RevertConfig {
        new_config_bytes: Option<Vec<u8>>,
        remove_patch_state: bool,
        restored_value: Option<String>,
    },
    /// Config file was already absent and did not exist before our first write.
    CleanAlreadyAbsent { remove_patch_state: bool },
    /// Conflict detected (user modified or deleted `localeOverride` / config):
    /// leave `config.toml` 100% untouched and retain `LocaleFieldPatch` until explicit resolution.
    ConflictPreserved {
        current_value: Option<String>,
        expected_written_value: String,
        reason: String,
    },
}

/// Resolve the default Codex `config.toml` path (`$CODEX_HOME/config.toml` or `~/.codex/config.toml`).
pub fn default_codex_config_path() -> Option<PathBuf> {
    if let Ok(codex_home) = std::env::var("CODEX_HOME") {
        let trimmed = codex_home.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("config.toml"));
        }
    }
    directories::UserDirs::new().map(|u| u.home_dir().join(".codex").join("config.toml"))
}

fn parse_doc(content: &str) -> Result<Document<&str>> {
    Document::parse(content).map_err(|e| CodexError::TomlParse(e.to_string()))
}

/// Read `(desktop_table_exists, desktop.localeOverride)` semantically via `toml_edit`.
fn inspect_desktop_locale(doc: &Document<&str>) -> Result<(bool, Option<String>)> {
    let Some(desktop_item) = doc.get("desktop") else {
        return Ok((false, None));
    };
    let Some(table) = desktop_item.as_table_like() else {
        return Err(CodexError::InvalidTomlStructure(
            "config.toml 中的 `desktop` 不是有效的 TOML 表，已拒绝修改。".into(),
        ));
    };
    let Some(locale_item) = table.get("localeOverride") else {
        return Ok((true, None));
    };
    let Some(val) = locale_item.as_str() else {
        return Err(CodexError::InvalidTomlStructure(
            "config.toml 中的 `desktop.localeOverride` 不是字符串类型，已拒绝修改。".into(),
        ));
    };
    Ok((true, Some(val.to_string())))
}

/// Read the current `desktop.localeOverride` value from TOML text semantically.
pub fn read_current_locale_override(content: &str) -> Result<Option<String>> {
    let doc = parse_doc(content)?;
    let (_, value) = inspect_desktop_locale(&doc)?;
    Ok(value)
}

fn span(item: &Item) -> Result<Range<usize>> {
    item.span()
        .ok_or_else(|| CodexError::InvalidTomlStructure("缺少 TOML 源位置".into()))
}

fn locale_item<'a>(doc: &'a Document<&str>) -> Option<&'a Item> {
    doc.get("desktop")?.as_table_like()?.get("localeOverride")
}

fn valid_literal(literal: &str, value: &str) -> bool {
    let source = format!("v={literal}");
    Document::parse(&source).is_ok_and(|doc| {
        let item = &doc["v"];
        item.as_str() == Some(value) && item.span() == Some(2..source.len())
    })
}

fn quoted_locale(value: &str, original: &str) -> String {
    for quotes in ["\"\"\"", "'''", "'", "\""] {
        if original.starts_with(quotes) {
            let literal = format!("{quotes}{value}{quotes}");
            if valid_literal(&literal, value) {
                return literal;
            }
            break;
        }
    }
    Value::from(value).to_string()
}

// All offsets come from the immutable parser. Rendering DocumentMut would normalize unrelated
// comments, line terminators and the final newline, including inside multiline string literals.
fn write_locale(content: &str, doc: &Document<&str>, value: &str) -> Result<(String, bool)> {
    let mut output = content.to_owned();
    if let Some(item) = locale_item(doc) {
        let range = span(item)?;
        let literal = quoted_locale(value, &content[range.clone()]);
        output.replace_range(range, &literal);
        return Ok((output, false));
    }

    let literal = Value::from(value).to_string();
    let row = format!("localeOverride = {literal}");
    let nl = if content
        .split_once('\n')
        .is_some_and(|(head, _)| head.ends_with('\r'))
    {
        "\r\n"
    } else {
        "\n"
    };
    if let Some(desktop) = doc.get("desktop") {
        if let Some(inline) = desktop.as_inline_table() {
            let comma = if inline.is_empty() { "" } else { "," };
            output.insert_str(span(desktop)?.start + 1, &format!("{row}{comma}"));
            return Ok((output, false));
        }
        if desktop
            .as_table()
            .is_some_and(|t| !t.is_implicit() && !t.is_dotted())
        {
            let header_end = span(desktop)?.end;
            if let Some(line_end) = content[header_end..].find('\n') {
                output.insert_str(header_end + line_end + 1, &format!("{row}{nl}"));
                return Ok((output, false));
            }
            output.push_str(&format!("{nl}{row}"));
            return Ok((output, true));
        }
    }
    // A dotted root key can precede arbitrary root keys, dotted siblings and [desktop.child].
    // Putting it at the start even preserves an unrelated unterminated last line.
    let start = if content.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    output.insert_str(start, &format!("desktop.{row}{nl}"));
    Ok((output, false))
}

/// Plan a semantic `desktop.localeOverride` write with bidirectional conflict protection.
///
/// - When `existing_patch` is `None`: captures the first-write original baseline into a new
///   `LocaleFieldPatch` and writes `target_locale`.
/// - When `existing_patch` is `Some(patch)`:
///   - NEVER overwrites `config_existed_before`, `desktop_table_existed_before`, `previous_value`,
///     or `created_at`.
///   - Checks whether the live `desktop.localeOverride` still matches `patch.written_value`.
///     If the user manually modified it (e.g. `"ja-JP"`) and `!force_override`, returns
///     `LocaleApplyPlan::SkippedUserModified` without altering `config.toml` or `LocaleFieldPatch`.
pub fn plan_apply_locale_override(
    config_path: &Path,
    current_content: Option<&str>,
    existing_patch: Option<&LocaleFieldPatch>,
    target_locale: &str,
    force_override: bool,
) -> Result<LocaleApplyPlan> {
    if target_locale.trim().is_empty() {
        return Err(CodexError::InvalidLocaleState(
            "目标语言标识不能为空".into(),
        ));
    }

    let config_existed = current_content.is_some();
    let orig = current_content.unwrap_or("");
    let doc = parse_doc(orig)?;
    let (desktop_existed, current_value) = inspect_desktop_locale(&doc)?;

    if let Some(patch) = existing_patch {
        if patch.schema_version != 1 {
            return Err(CodexError::InvalidLocaleState(format!(
                "不支持的 LocaleFieldPatch schemaVersion: {}",
                patch.schema_version
            )));
        }

        // Check whether user manually altered `desktop.localeOverride` since our write.
        let still_matches_written = current_value.as_deref() == Some(patch.written_value.as_str());
        if !still_matches_written {
            if !force_override {
                return Ok(LocaleApplyPlan::SkippedUserModified {
                    current_value,
                    expected_written_value: patch.written_value.clone(),
                });
            }
            // Explicit user-approved force override: preserve initial undo baseline fields!
            let (written, added_header_newline) = write_locale(orig, &doc, target_locale)?;
            let reinserted = current_value.is_none();
            let updated_patch = if patch.written_value != target_locale
                || (reinserted && patch.added_header_newline != added_header_newline)
            {
                let mut next = patch.clone();
                next.written_value = target_locale.to_string();
                if reinserted {
                    next.added_header_newline = added_header_newline;
                }
                Some(next)
            } else {
                None
            };
            return Ok(LocaleApplyPlan::Apply {
                new_config_bytes: written.into_bytes(),
                patch_to_persist: updated_patch,
                previous_value: current_value,
                written_value: target_locale.to_string(),
            });
        }

        // Current value still matches our previous write.
        if patch.written_value == target_locale {
            return Ok(LocaleApplyPlan::NoOpAlreadyApplied {
                written_value: target_locale.to_string(),
            });
        }

        // Upgrading target locale (e.g. zh-CN -> zh-TW) with zero user conflict:
        // keep first-write undo baseline immutable and update only `written_value`.
        let (written, _) = write_locale(orig, &doc, target_locale)?;
        let mut next = patch.clone();
        next.written_value = target_locale.to_string();
        return Ok(LocaleApplyPlan::Apply {
            new_config_bytes: written.into_bytes(),
            patch_to_persist: Some(next),
            previous_value: current_value,
            written_value: target_locale.to_string(),
        });
    }

    // First-time write: capture immutable original baseline in `LocaleFieldPatch`.
    let (written, added_header_newline) = write_locale(orig, &doc, target_locale)?;
    let patch = LocaleFieldPatch {
        schema_version: 1,
        config_path: config_path.display().to_string(),
        config_existed_before: config_existed,
        desktop_table_existed_before: desktop_existed,
        previous_value: current_value.clone(),
        previous_literal: locale_item(&doc)
            .map(span)
            .transpose()?
            .map(|range| orig[range].to_owned()),
        added_header_newline,
        created_desktop_as_dotted_key: !desktop_existed,
        written_value: target_locale.to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    Ok(LocaleApplyPlan::Apply {
        new_config_bytes: written.into_bytes(),
        patch_to_persist: Some(patch),
        previous_value: current_value,
        written_value: target_locale.to_string(),
    })
}

fn line_start(content: &str, offset: usize) -> usize {
    let start = content[..offset].rfind('\n').map_or(0, |index| index + 1);
    if start == 0 && content.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        start
    }
}

fn assignment_line(content: &str, key_start: usize, value_end: usize) -> Range<usize> {
    let suffix = &content[value_end..];
    let end = suffix
        .find('\n')
        .map_or(content.len(), |i| value_end + i + 1);
    // The inline comment, if any, is user text. Leave it as a standalone comment.
    let end = if content[value_end..end].contains('#') {
        value_end
    } else {
        end
    };
    line_start(content, key_start)..end
}

fn remove_locale(content: &str, doc: &Document<&str>, patch: &LocaleFieldPatch) -> Result<String> {
    let desktop = &doc["desktop"];
    let table = desktop.as_table_like().expect("validated desktop table");
    let key = table.key("localeOverride").expect("validated locale key");
    let key_start = key.span().expect("parsed locale key").start;
    let value = table.get("localeOverride").expect("validated locale value");
    let value_end = span(value)?.end;
    let mut output = content.to_owned();
    if desktop.is_inline_table() {
        // The parser attaches whitespace and comments between tokens to their decor.
        // Locate the separator itself so that adjacent user comments are retained.
        let after = value
            .as_value()
            .and_then(|v| v.decor().suffix())
            .and_then(|r| r.span())
            .map_or(value_end, |r| r.end);
        let before = key
            .leaf_decor()
            .prefix()
            .and_then(|r| r.span())
            .map_or(key_start, |r| r.start);
        if content[after..].starts_with(',') {
            output.remove(after);
            output.replace_range(key_start..value_end, "");
        } else {
            output.replace_range(key_start..value_end, "");
            if content[..before].ends_with(',') {
                output.remove(before - 1);
            }
        }
        return Ok(output);
    }
    let line = assignment_line(content, key_start, value_end);
    if patch.added_header_newline
        && line.end == content.len()
        && !content.ends_with('\n')
        && desktop
            .as_table()
            .is_some_and(|t| !t.is_dotted() && !t.is_implicit())
    {
        // We added the newline following an otherwise unterminated [desktop] header. A user
        // may since have moved the key, added neighboring lines or supplied a final newline.
        let header = span(desktop)?;
        if content
            .get(header.end..line.start)
            .is_some_and(|gap| gap.lines().count() == 1)
        {
            let start = content[..line.start]
                .trim_end_matches('\n')
                .trim_end_matches('\r')
                .len();
            output.replace_range(start..line.end, "");
            return Ok(output);
        }
    }
    output.replace_range(line, "");
    // Older managers created an explicit section. Remove it only while it is still empty
    // and its header does not carry a user comment. Dotted entries have no header to drop.
    let Some(section) = desktop
        .as_table()
        .filter(|t| !t.is_implicit() && !t.is_dotted())
    else {
        return Ok(output);
    };
    let has_header_comment = [section.decor().prefix(), section.decor().suffix()]
        .into_iter()
        .flatten()
        .filter_map(|raw| raw.span())
        .any(|range| content[range].contains('#'));
    if !patch.desktop_table_existed_before
        && !patch.created_desktop_as_dotted_key
        && table.len() == 1
        && !has_header_comment
    {
        let header = span(desktop)?;
        output.replace_range(assignment_line(content, header.start, header.end), "");
    }
    Ok(output)
}

/// Plan a field-level conflict-checked undo of `desktop.localeOverride`.
///
/// - If current `desktop.localeOverride != existing_patch.written_value`, returns
///   `LocaleRevertPlan::ConflictPreserved` and leaves `config.toml` + `LocaleFieldPatch` intact.
/// - Otherwise reverts ONLY `desktop.localeOverride` (preserving 100% of user-added models,
///   providers, projects, and comments), removing `[desktop]` only if we created it and it is
///   now empty without user comments, and deleting `config.toml` only if we created it and
///   nothing else remains.
pub fn plan_revert_locale_override(
    current_content: Option<&str>,
    existing_patch: &LocaleFieldPatch,
) -> Result<LocaleRevertPlan> {
    if existing_patch.schema_version != 1 {
        return Err(CodexError::InvalidLocaleState(format!(
            "不支持的 LocaleFieldPatch schemaVersion: {}",
            existing_patch.schema_version
        )));
    }

    let Some(content) = current_content else {
        if !existing_patch.config_existed_before {
            return Ok(LocaleRevertPlan::CleanAlreadyAbsent {
                remove_patch_state: true,
            });
        }
        return Ok(LocaleRevertPlan::ConflictPreserved {
            current_value: None,
            expected_written_value: existing_patch.written_value.clone(),
            reason: "config.toml 已被用户删除或移动，未自动重建配置文件。".into(),
        });
    };

    let doc = parse_doc(content)?;
    let (_, current_value) = inspect_desktop_locale(&doc)?;

    if current_value.as_deref() != Some(existing_patch.written_value.as_str()) {
        return Ok(LocaleRevertPlan::ConflictPreserved {
            current_value: current_value.clone(),
            expected_written_value: existing_patch.written_value.clone(),
            reason: format!(
                "检测到 config.toml 中 desktop.localeOverride 已被手动修改为 {:?}（原写入值 {:?}），已保留用户设置与全部新增配置。",
                current_value, existing_patch.written_value
            ),
        });
    }

    let output = if let Some(previous) = &existing_patch.previous_value {
        let range = span(locale_item(&doc).expect("validated locale value"))?;
        let live = &content[range.clone()];
        let literal = existing_patch
            .previous_literal
            .as_ref()
            .filter(|original| {
                valid_literal(original, previous)
                    && quoted_locale(&existing_patch.written_value, original) == live
            })
            .cloned()
            .unwrap_or_else(|| quoted_locale(previous, live));
        let mut output = content.to_owned();
        output.replace_range(range, &literal);
        output
    } else {
        remove_locale(content, &doc, existing_patch)?
    };
    let remove_file = !existing_patch.config_existed_before && output.trim().is_empty();
    Ok(LocaleRevertPlan::RevertConfig {
        new_config_bytes: (!remove_file).then(|| output.into_bytes()),
        remove_patch_state: true,
        restored_value: existing_patch.previous_value.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(content: &str) -> (String, LocaleFieldPatch) {
        let LocaleApplyPlan::Apply {
            new_config_bytes,
            patch_to_persist: Some(patch),
            ..
        } = plan_apply_locale_override(
            Path::new("config.toml"),
            Some(content),
            None,
            "zh-CN",
            false,
        )
        .unwrap()
        else {
            panic!("expected a locale edit")
        };
        (String::from_utf8(new_config_bytes).unwrap(), patch)
    }

    fn undo(content: &str, patch: &LocaleFieldPatch) -> String {
        let LocaleRevertPlan::RevertConfig {
            new_config_bytes: Some(bytes),
            ..
        } = plan_revert_locale_override(Some(content), patch).unwrap()
        else {
            panic!("expected a field-level restore")
        };
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn replaces_only_the_locale_literal_and_restores_its_original_spelling() {
        for (old, translated) in [
            ("'en-US'", "'zh-CN'"),
            (r#""en\u002dUS""#, r#""zh-CN""#),
            ("'''en-US'''", "'''zh-CN'''"),
        ] {
            let original = format!("# head\r\nmodel = '''a\r\nb'''\n[ desktop ] # h\r\n'localeOverride' = {old} # literal\nlast = 'en-US'");
            let (written, patch) = apply(&original);
            assert_eq!(
                written,
                original.replacen(
                    &format!("= {old} # literal"),
                    &format!("= {translated} # literal"),
                    1
                )
            );
            assert_eq!(undo(&written, &patch), original);
            let concurrent = written.replace("last = 'en-US'", "last = \"ja\" # changed");
            assert_eq!(
                undo(&concurrent, &patch),
                original.replace("last = 'en-US'", "last = \"ja\" # changed")
            );
        }
    }

    #[test]
    fn inserting_a_missing_locale_round_trips_all_source_bytes() {
        for original in [
            "",
            "# untouched\r\nmodel = 'custom'",
            "\u{feff}model = 'custom'",
            "\u{feff}[desktop]",
            "[desktop] # end",
            "[desktop]\r\n",
            "[desktop]\r\ntheme = 'dark'\n[network]\r\nretry = 3",
            "desktop.theme = 'dark'\r\n# last",
            "[desktop.window]\r\nsize = 5",
            "desktop = { theme='dark', color='blue' } # last",
            "desktop = {}",
        ] {
            let (written, patch) = apply(original);
            assert_eq!(
                read_current_locale_override(&written).unwrap().as_deref(),
                Some("zh-CN")
            );
            assert_eq!(undo(&written, &patch), original);
        }
    }

    #[test]
    fn removal_keeps_user_comments_neighbors_and_legacy_v1_records() {
        let original = "[desktop] # header\r\ntheme = 'dark'\n[next]\r\nx = 1";
        let (new, patch) = apply(original);
        let expected =
            "[desktop] # header\r\nlocaleOverride = \"zh-CN\"\r\ntheme = 'dark'\n[next]\r\nx = 1";
        assert_eq!(new, expected);
        let extra = new.replace("\"zh-CN\"", "\"zh-CN\" # user note");
        assert_eq!(
            undo(&extra, &patch),
            original.replace("theme", " # user note\r\ntheme")
        );

        let (_, patch) = apply("desktop = { theme = 'dark' }");
        let rearranged =
            "desktop = { theme = 'light', # preserve, punctuation\r\nlocaleOverride = \"zh-CN\" }";
        let result = undo(rearranged, &patch);
        assert_eq!(
            result,
            "desktop = { theme = 'light' # preserve, punctuation\r\n }"
        );
        assert_eq!(read_current_locale_override(&result).unwrap(), None);

        let mut legacy = serde_json::to_value(apply("# start").1).unwrap();
        let fields = legacy.as_object_mut().unwrap();
        fields.remove("previousLiteral");
        fields.remove("addedHeaderNewline");
        fields.remove("createdDesktopAsDottedKey");
        let legacy = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            undo(
                "model='m'\r\n[desktop]\r\nlocaleOverride = \"zh-CN\"\r\n",
                &legacy
            ),
            "model='m'\r\n"
        );
        let commented =
            "# desktop settings\r\n[desktop]\r\nlocaleOverride = \"zh-CN\"\r\n[other]\nx = 1";
        assert_eq!(
            undo(commented, &legacy),
            "# desktop settings\r\n[desktop]\r\n[other]\nx = 1"
        );
        let (_, bare_header) = apply("[desktop]");
        let moved = "model = 'm'\r\ndesktop.localeOverride = 'zh-CN'";
        assert_eq!(undo(moved, &bare_header), "model = 'm'\r\n");
        let concurrent =
            "# start\r\n[desktop] # keep section\r\nlocaleOverride = \"zh-CN\"\r\ntheme = 'dark'";
        assert_eq!(
            undo(concurrent, &legacy),
            "# start\r\n[desktop] # keep section\r\ntheme = 'dark'"
        );
    }

    #[test]
    fn forced_reinsertion_owns_only_the_newly_required_header_newline() {
        for (original, edited) in [("[desktop]\n", "[desktop]"), ("[desktop]", "[desktop]\n")] {
            let (_, first) = apply(original);
            let LocaleApplyPlan::Apply {
                new_config_bytes,
                patch_to_persist: Some(updated),
                ..
            } = plan_apply_locale_override(
                Path::new("config.toml"),
                Some(edited),
                Some(&first),
                "zh-CN",
                true,
            )
            .unwrap()
            else {
                panic!("a forced reinsertion must store its newline ownership")
            };
            assert_eq!(updated.created_at, first.created_at);
            assert_eq!(updated.previous_value, first.previous_value);
            let live = String::from_utf8(new_config_bytes).unwrap();
            assert!(matches!(
                plan_apply_locale_override(
                    Path::new("config.toml"),
                    Some(&live),
                    Some(&updated),
                    "zh-CN",
                    false
                )
                .unwrap(),
                LocaleApplyPlan::NoOpAlreadyApplied { .. }
            ));
            assert_eq!(undo(&live, &updated), edited);
        }
    }

    #[test]
    fn a_new_dotted_key_never_owns_a_later_explicit_desktop_section() {
        let (_, patch) = apply("model = 'm'");
        let reordered = "model = 'm'\n[desktop]\r\nlocaleOverride = 'zh-CN'";
        assert_eq!(undo(reordered, &patch), "model = 'm'\n[desktop]\r\n");
        let own_section = "model = 'm'\n[desktop]";
        let LocaleApplyPlan::Apply {
            new_config_bytes,
            patch_to_persist: Some(next),
            ..
        } = plan_apply_locale_override(
            Path::new("config.toml"),
            Some(own_section),
            Some(&patch),
            "zh-CN",
            true,
        )
        .unwrap()
        else {
            panic!("expected reinserted field")
        };
        assert_eq!(
            undo(&String::from_utf8(new_config_bytes).unwrap(), &next),
            own_section
        );
    }

    #[test]
    fn handles_spaced_desktop_header_and_quoted_keys_without_duplication() {
        let cfg_path = Path::new("/tmp/codex/config.toml");
        let initial = "# Top comment\nmodel = \"gpt-5\"\n\n[ desktop ]\n\"localeOverride\" = \"en-US\" # keep inline\ntheme = \"dark\"\n";

        let plan =
            plan_apply_locale_override(cfg_path, Some(initial), None, "zh-CN", false).unwrap();
        let (applied_bytes, patch) = match plan {
            LocaleApplyPlan::Apply {
                new_config_bytes,
                patch_to_persist,
                ..
            } => (new_config_bytes, patch_to_persist.unwrap()),
            other => panic!("expected Apply, got {other:?}"),
        };
        let applied_str = String::from_utf8(applied_bytes).unwrap();
        assert_eq!(applied_str.matches("desktop").count(), 1);
        assert_eq!(applied_str.matches("localeOverride").count(), 1);
        assert!(applied_str.contains("[ desktop ]"));
        assert!(applied_str.contains("\"localeOverride\" = \"zh-CN\" # keep inline"));
        assert!(applied_str.contains("theme = \"dark\""));
        assert!(patch.config_existed_before);
        assert!(patch.desktop_table_existed_before);
        assert_eq!(patch.previous_value.as_deref(), Some("en-US"));

        // Clean revert restores exact initial bytes!
        let revert = plan_revert_locale_override(Some(&applied_str), &patch).unwrap();
        let reverted_bytes = match revert {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: Some(b),
                remove_patch_state: true,
                restored_value,
            } => {
                assert_eq!(restored_value.as_deref(), Some("en-US"));
                b
            }
            other => panic!("expected RevertConfig, got {other:?}"),
        };
        assert_eq!(String::from_utf8(reverted_bytes).unwrap(), initial);
    }

    #[test]
    fn suite_b_bidirectional_conflict_protection_and_user_additions_preservation() {
        let cfg_path = Path::new("/tmp/codex/config.toml");
        let initial = "# User Codex config\nmodel = \"gpt-5\"\n";

        // 1. First localize: creates [desktop]\nlocaleOverride = "zh-CN" and records initial baseline.
        let (after_first, patch) = match plan_apply_locale_override(
            cfg_path,
            Some(initial),
            None,
            "zh-CN",
            false,
        )
        .unwrap()
        {
            LocaleApplyPlan::Apply {
                new_config_bytes,
                patch_to_persist,
                ..
            } => (
                String::from_utf8(new_config_bytes).unwrap(),
                patch_to_persist.unwrap(),
            ),
            other => panic!("expected Apply, got {other:?}"),
        };
        assert!(!patch.desktop_table_existed_before);
        assert_eq!(patch.previous_value, None);

        // 2. Clean round-trip with NO user edits restores byte-identical original!
        let clean_rev = plan_revert_locale_override(Some(&after_first), &patch).unwrap();
        match clean_rev {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: Some(b),
                remove_patch_state: true,
                ..
            } => assert_eq!(String::from_utf8(b).unwrap(), initial),
            other => panic!("expected byte-exact clean revert, got {other:?}"),
        }

        // 3. User adds new model provider, project settings, and comments AFTER localization,
        //    keeping localeOverride = "zh-CN" untouched.
        let user_added_toml = format!(
            "{after_first}\n# Added after localization\n[model_providers.custom]\nbase_url = \"https://api.example.com/v1\"\n\n[projects.\"/work/demo\"]\ntrust_level = \"trusted\"\n"
        );
        // Repeat localization is an idempotent no-op and preserves all user additions.
        assert_eq!(
            plan_apply_locale_override(
                cfg_path,
                Some(&user_added_toml),
                Some(&patch),
                "zh-CN",
                false
            )
            .unwrap(),
            LocaleApplyPlan::NoOpAlreadyApplied {
                written_value: "zh-CN".into()
            }
        );
        // Restore removes ONLY [desktop] + localeOverride while preserving 100% of user additions!
        match plan_revert_locale_override(Some(&user_added_toml), &patch).unwrap() {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: Some(bytes),
                remove_patch_state: true,
                ..
            } => {
                let text = String::from_utf8(bytes).unwrap();
                assert!(!text.contains("localeOverride"));
                assert!(!text.contains("[desktop]"));
                assert!(text.contains("# Added after localization"));
                assert!(text.contains("base_url = \"https://api.example.com/v1\""));
                assert!(text.contains("trust_level = \"trusted\""));
            }
            other => panic!("expected clean revert preserving user additions, got {other:?}"),
        }

        // 4. User manually changes localeOverride to "ja-JP" AND adds comments/providers!
        let user_changed_ja = user_added_toml.replace("\"zh-CN\"", "\"ja-JP\"");
        // Repeat localization MUST detect user modification and skip overwriting back to "zh-CN"!
        assert_eq!(
            plan_apply_locale_override(
                cfg_path,
                Some(&user_changed_ja),
                Some(&patch),
                "zh-CN",
                false
            )
            .unwrap(),
            LocaleApplyPlan::SkippedUserModified {
                current_value: Some("ja-JP".into()),
                expected_written_value: "zh-CN".into(),
            }
        );
        // Restore MUST detect conflict, keep "ja-JP" + all added config intact, and retain patch!
        match plan_revert_locale_override(Some(&user_changed_ja), &patch).unwrap() {
            LocaleRevertPlan::ConflictPreserved {
                current_value,
                expected_written_value,
                ..
            } => {
                assert_eq!(current_value.as_deref(), Some("ja-JP"));
                assert_eq!(expected_written_value, "zh-CN");
            }
            other => panic!("expected ConflictPreserved, got {other:?}"),
        }
    }

    #[test]
    fn newly_created_config_deletes_on_clean_revert_but_survives_if_user_added_content() {
        let cfg_path = Path::new("/tmp/codex/config.toml");
        let (created_bytes, patch) =
            match plan_apply_locale_override(cfg_path, None, None, "zh-CN", false).unwrap() {
                LocaleApplyPlan::Apply {
                    new_config_bytes,
                    patch_to_persist,
                    ..
                } => (new_config_bytes, patch_to_persist.unwrap()),
                other => panic!("expected Apply, got {other:?}"),
            };
        assert!(!patch.config_existed_before);
        let created_str = String::from_utf8(created_bytes).unwrap();

        // No user additions -> clean revert returns None (delete file).
        assert_eq!(
            plan_revert_locale_override(Some(&created_str), &patch).unwrap(),
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: None,
                remove_patch_state: true,
                restored_value: None,
            }
        );

        // User adds a model key -> clean revert removes [desktop] but keeps the file!
        let with_model = format!("model = \"gpt-5\"\n\n{created_str}");
        match plan_revert_locale_override(Some(&with_model), &patch).unwrap() {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: Some(bytes),
                remove_patch_state: true,
                ..
            } => {
                let text = String::from_utf8(bytes).unwrap();
                assert!(text.contains("model = \"gpt-5\""));
                assert!(!text.contains("localeOverride"));
                assert!(!text.contains("[desktop]"));
            }
            other => panic!("expected file preserved with user model, got {other:?}"),
        }
    }

    #[test]
    fn handles_single_quoted_keys_inline_tables_dotted_keys_and_crlf() {
        let cfg_path = Path::new("/tmp/codex/config.toml");

        // 1. Single-quoted key + CRLF
        let crlf_single = "model = \"gpt-5\"\r\n\r\n[ desktop ]\r\n'localeOverride' = 'en-US'\r\n";
        let (bytes1, patch1) =
            match plan_apply_locale_override(cfg_path, Some(crlf_single), None, "zh-CN", false)
                .unwrap()
            {
                LocaleApplyPlan::Apply {
                    new_config_bytes,
                    patch_to_persist,
                    ..
                } => (new_config_bytes, patch_to_persist.unwrap()),
                other => panic!("expected Apply, got {other:?}"),
            };
        let s1 = String::from_utf8(bytes1).unwrap();
        assert_eq!(s1.matches("localeOverride").count(), 1);
        assert_eq!(
            read_current_locale_override(&s1).unwrap().as_deref(),
            Some("zh-CN")
        );
        let rev1 = plan_revert_locale_override(Some(&s1), &patch1).unwrap();
        match rev1 {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: Some(b),
                ..
            } => assert_eq!(
                read_current_locale_override(&String::from_utf8(b).unwrap())
                    .unwrap()
                    .as_deref(),
                Some("en-US")
            ),
            other => panic!("expected revert, got {other:?}"),
        }

        // 2. Inline table `desktop = { theme = "dark" }`
        let inline = "desktop = { theme = \"dark\" }\n";
        let (bytes2, patch2) =
            match plan_apply_locale_override(cfg_path, Some(inline), None, "zh-CN", false).unwrap()
            {
                LocaleApplyPlan::Apply {
                    new_config_bytes,
                    patch_to_persist,
                    ..
                } => (new_config_bytes, patch_to_persist.unwrap()),
                other => panic!("expected Apply, got {other:?}"),
            };
        let s2 = String::from_utf8(bytes2).unwrap();
        assert_eq!(s2.matches("desktop").count(), 1);
        assert_eq!(
            read_current_locale_override(&s2).unwrap().as_deref(),
            Some("zh-CN")
        );
        match plan_revert_locale_override(Some(&s2), &patch2).unwrap() {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: Some(b),
                ..
            } => {
                let text = String::from_utf8(b).unwrap();
                assert!(text.contains("theme = \"dark\""));
                assert_eq!(read_current_locale_override(&text).unwrap(), None);
            }
            other => panic!("expected revert, got {other:?}"),
        }

        // 3. Dotted key `desktop.localeOverride = "en-US"`
        let dotted = "desktop.localeOverride = \"en-US\"\n";
        let (bytes3, patch3) =
            match plan_apply_locale_override(cfg_path, Some(dotted), None, "zh-CN", false).unwrap()
            {
                LocaleApplyPlan::Apply {
                    new_config_bytes,
                    patch_to_persist,
                    ..
                } => (new_config_bytes, patch_to_persist.unwrap()),
                other => panic!("expected Apply, got {other:?}"),
            };
        let s3 = String::from_utf8(bytes3).unwrap();
        assert_eq!(s3.matches("localeOverride").count(), 1);
        assert_eq!(
            read_current_locale_override(&s3).unwrap().as_deref(),
            Some("zh-CN")
        );
        match plan_revert_locale_override(Some(&s3), &patch3).unwrap() {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: Some(b),
                ..
            } => assert_eq!(String::from_utf8(b).unwrap(), dotted),
            other => panic!("expected byte-exact dotted revert, got {other:?}"),
        }

        // 4. Existing file without trailing newline round-trips cleanly
        let no_nl = "model = \"gpt-5\"";
        let (bytes4, patch4) = match plan_apply_locale_override(
            cfg_path,
            Some(no_nl),
            None,
            "zh-CN",
            false,
        )
        .unwrap()
        {
            LocaleApplyPlan::Apply {
                new_config_bytes,
                patch_to_persist,
                ..
            } => (new_config_bytes, patch_to_persist.unwrap()),
            other => panic!("expected Apply, got {other:?}"),
        };
        let s4 = String::from_utf8(bytes4).unwrap();
        assert!(
            !s4.contains("\n\n\n"),
            "should not emit double blank lines: {s4:?}"
        );
        assert_eq!(
            read_current_locale_override(&s4).unwrap().as_deref(),
            Some("zh-CN")
        );
        match plan_revert_locale_override(Some(&s4), &patch4).unwrap() {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes: Some(b),
                ..
            } => {
                let text = String::from_utf8(b).unwrap();
                assert_eq!(text.trim_end_matches('\n'), no_nl);
                assert!(!text.contains("[desktop]"));
                assert!(!text.contains("localeOverride"));
            }
            other => panic!("expected clean no-trailing-newline revert, got {other:?}"),
        }

        // 5. User deletes localeOverride key manually -> repeat skips & restore detects conflict!
        let user_deleted_key = "model = \"gpt-5\"\n\n[desktop]\ntheme = \"dark\"\n";
        assert_eq!(
            plan_apply_locale_override(
                cfg_path,
                Some(user_deleted_key),
                Some(&patch4),
                "zh-CN",
                false
            )
            .unwrap(),
            LocaleApplyPlan::SkippedUserModified {
                current_value: None,
                expected_written_value: "zh-CN".into(),
            }
        );
        assert!(matches!(
            plan_revert_locale_override(Some(user_deleted_key), &patch4).unwrap(),
            LocaleRevertPlan::ConflictPreserved {
                current_value: None,
                ..
            }
        ));

        // 6. Invalid TOML syntax fails closed without modifying anything!
        assert!(matches!(
            plan_apply_locale_override(cfg_path, Some("[desktop\nbroken = "), None, "zh-CN", false),
            Err(CodexError::TomlParse(_))
        ));
    }
}
