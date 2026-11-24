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

use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Item, Table, Value};

use crate::{CodexError, Result};

/// Immutable first-write field patch record for `config.toml`'s `desktop.localeOverride`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocaleFieldPatch {
    pub schema_version: u32,
    pub config_path: String,
    pub config_existed_before: bool,
    pub desktop_table_existed_before: bool,
    pub previous_value: Option<String>,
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

fn parse_doc(content: &str) -> Result<DocumentMut> {
    content
        .parse::<DocumentMut>()
        .map_err(|e| CodexError::TomlParse(e.to_string()))
}

/// Read `(desktop_table_exists, desktop.localeOverride)` semantically via `toml_edit`.
fn inspect_desktop_locale(doc: &DocumentMut) -> Result<(bool, Option<String>)> {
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

fn set_desktop_locale_in_doc(
    doc: &mut DocumentMut,
    orig_content: &str,
    target_locale: &str,
) -> Result<()> {
    let nl = if orig_content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };

    if doc.get("desktop").is_some() {
        let table = doc
            .get_mut("desktop")
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| {
                CodexError::InvalidTomlStructure(
                    "config.toml 中的 `desktop` 不是有效的 TOML 表，已拒绝修改。".into(),
                )
            })?;
        if let Some(existing_item) = table.get_mut("localeOverride") {
            let existing_val = existing_item.as_value_mut().ok_or_else(|| {
                CodexError::InvalidTomlStructure(
                    "config.toml 中的 `desktop.localeOverride` 不是值条目，已拒绝修改。".into(),
                )
            })?;
            let decor = existing_val.decor().clone();
            let mut replacement = Value::from(target_locale);
            *replacement.decor_mut() = decor;
            *existing_val = replacement;
        } else {
            table.insert("localeOverride", toml_edit::value(target_locale));
        }
        return Ok(());
    }

    let mut table = Table::new();
    table.insert("localeOverride", toml_edit::value(target_locale));
    if !orig_content.is_empty() {
        table.decor_mut().set_prefix(nl);
    }
    doc.insert("desktop", Item::Table(table));
    Ok(())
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
    let mut doc = parse_doc(orig)?;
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
            set_desktop_locale_in_doc(&mut doc, orig, target_locale)?;
            let updated_patch = if patch.written_value != target_locale {
                let mut next = patch.clone();
                next.written_value = target_locale.to_string();
                Some(next)
            } else {
                None
            };
            return Ok(LocaleApplyPlan::Apply {
                new_config_bytes: doc.to_string().into_bytes(),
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
        set_desktop_locale_in_doc(&mut doc, orig, target_locale)?;
        let mut next = patch.clone();
        next.written_value = target_locale.to_string();
        return Ok(LocaleApplyPlan::Apply {
            new_config_bytes: doc.to_string().into_bytes(),
            patch_to_persist: Some(next),
            previous_value: current_value,
            written_value: target_locale.to_string(),
        });
    }

    // First-time write: capture immutable original baseline in `LocaleFieldPatch`.
    set_desktop_locale_in_doc(&mut doc, orig, target_locale)?;
    let patch = LocaleFieldPatch {
        schema_version: 1,
        config_path: config_path.display().to_string(),
        config_existed_before: config_existed,
        desktop_table_existed_before: desktop_existed,
        previous_value: current_value.clone(),
        written_value: target_locale.to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    Ok(LocaleApplyPlan::Apply {
        new_config_bytes: doc.to_string().into_bytes(),
        patch_to_persist: Some(patch),
        previous_value: current_value,
        written_value: target_locale.to_string(),
    })
}

fn table_has_comments(item: &Item) -> bool {
    match item {
        Item::Table(t) => {
            let prefix_has = t
                .decor()
                .prefix()
                .and_then(|s| s.as_str())
                .is_some_and(|s| s.contains('#'));
            let suffix_has = t
                .decor()
                .suffix()
                .and_then(|s| s.as_str())
                .is_some_and(|s| s.contains('#'));
            prefix_has || suffix_has
        }
        Item::Value(Value::InlineTable(t)) => {
            let prefix_has = t
                .decor()
                .prefix()
                .and_then(|s| s.as_str())
                .is_some_and(|s| s.contains('#'));
            let suffix_has = t
                .decor()
                .suffix()
                .and_then(|s| s.as_str())
                .is_some_and(|s| s.contains('#'));
            prefix_has || suffix_has
        }
        _ => false,
    }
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

    let mut doc = parse_doc(content)?;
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

    if let Some(prev) = &existing_patch.previous_value {
        let table = doc
            .get_mut("desktop")
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| {
                CodexError::InvalidTomlStructure("desktop 表结构异常，无法撤销语言字段".into())
            })?;
        let existing_item = table.get_mut("localeOverride").ok_or_else(|| {
            CodexError::InvalidTomlStructure("缺少待撤销的 localeOverride 字段".into())
        })?;
        let existing_val = existing_item
            .as_value_mut()
            .ok_or_else(|| CodexError::InvalidTomlStructure("localeOverride 不是值条目".into()))?;
        let decor = existing_val.decor().clone();
        let mut restored = Value::from(prev.as_str());
        *restored.decor_mut() = decor;
        *existing_val = restored;

        return Ok(LocaleRevertPlan::RevertConfig {
            new_config_bytes: Some(doc.to_string().into_bytes()),
            remove_patch_state: true,
            restored_value: Some(prev.clone()),
        });
    }

    // `previous_value` was `None` -> remove ONLY `localeOverride`.
    let should_remove_desktop_table = {
        let table = doc
            .get_mut("desktop")
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| {
                CodexError::InvalidTomlStructure("desktop 表结构异常，无法移除语言字段".into())
            })?;
        table.remove("localeOverride");
        let is_empty = table.is_empty();
        !existing_patch.desktop_table_existed_before && is_empty
    };

    if should_remove_desktop_table
        && doc
            .get("desktop")
            .is_some_and(|item| !table_has_comments(item))
    {
        doc.remove("desktop");
    }

    let rendered = doc.to_string();
    if !existing_patch.config_existed_before && doc.is_empty() && rendered.trim().is_empty() {
        return Ok(LocaleRevertPlan::RevertConfig {
            new_config_bytes: None,
            remove_patch_state: true,
            restored_value: None,
        });
    }

    Ok(LocaleRevertPlan::RevertConfig {
        new_config_bytes: Some(rendered.into_bytes()),
        remove_patch_state: true,
        restored_value: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
