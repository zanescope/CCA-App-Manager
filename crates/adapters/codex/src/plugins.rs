//! Pure planner for localizing and restoring Codex Desktop bundled plugin UI metadata
//! (`resources/plugins/openai-bundled/.agents/plugins/marketplace.json` and
//! `resources/plugins/openai-bundled/plugins/<name>/.codex-plugin/plugin.json`).
//!
//! Strictly updates ONLY human-facing display fields (`displayName`, `shortDescription`,
//! `longDescription`, `category`, `defaultPrompt`) while leaving structural fields
//! (`name`, `version`, `hooks`, `mcpServers`, `skills`, icons, URLs) untouched.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use asar_core::sha256_hex;
use i18n_pack::PluginMetadataEntry;
use serde::{Deserialize, Serialize};

pub const CODEX_BUNDLED_MARKETPLACE_KEY: &str = "__marketplace__openai-bundled";
pub const CODEX_PLUGIN_BACKUP_SCHEMA_VERSION: u32 = 1;
const MAX_PLUGIN_JSON_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BundledPluginBackupEntry {
    pub original_text: String,
    pub original_sha256: String,
    pub last_patched_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BundledPluginBackupRecord {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_original_sha256: Option<String>,
    pub entries: BTreeMap<String, BundledPluginBackupEntry>,
}

impl Default for BundledPluginBackupRecord {
    fn default() -> Self {
        Self {
            schema_version: CODEX_PLUGIN_BACKUP_SCHEMA_VERSION,
            primary_original_sha256: None,
            entries: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BundledPluginFilePlan {
    pub rel_path: String,
    pub target_path: PathBuf,
    pub current_sha256: String,
    pub original_text: String,
    pub patched_bytes: Vec<u8>,
    pub patched_sha256: String,
}

fn is_link_or_reparse(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return true;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn is_safe_regular_file(path: &Path) -> bool {
    if is_link_or_reparse(path) {
        return false;
    }
    fs::symlink_metadata(path)
        .map(|m| m.is_file() && m.len() <= MAX_PLUGIN_JSON_BYTES)
        .unwrap_or(false)
}

fn is_safe_real_dir(path: &Path) -> bool {
    !is_link_or_reparse(path)
        && fs::symlink_metadata(path)
            .map(|m| m.is_dir())
            .unwrap_or(false)
}

/// Discover bundled Codex plugin manifests under `<payload_root>/resources/plugins/openai-bundled`,
/// returning `(relative_posix_path_from_payload_root, absolute_path)` pairs in deterministic order.
pub fn discover_codex_bundled_plugin_files(payload_root: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let resources_dir = payload_root.join("resources");
    let plugins_dir = resources_dir.join("plugins");
    let bundled_root = plugins_dir.join("openai-bundled");
    if !is_safe_real_dir(&resources_dir)
        || !is_safe_real_dir(&plugins_dir)
        || !is_safe_real_dir(&bundled_root)
    {
        return found;
    }

    let agents_dir = bundled_root.join(".agents");
    let agents_plugins_dir = agents_dir.join("plugins");
    let marketplace = agents_plugins_dir.join("marketplace.json");
    if is_safe_real_dir(&agents_dir)
        && is_safe_real_dir(&agents_plugins_dir)
        && is_safe_regular_file(&marketplace)
    {
        found.push((
            "resources/plugins/openai-bundled/.agents/plugins/marketplace.json".into(),
            marketplace,
        ));
    }

    let inner_plugins = bundled_root.join("plugins");
    if is_safe_real_dir(&inner_plugins) {
        if let Ok(entries) = fs::read_dir(&inner_plugins) {
            let mut dirs: Vec<(String, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_str()?.to_owned();
                    let p = e.path();
                    is_safe_real_dir(&p).then_some((name, p))
                })
                .collect();
            dirs.sort_by(|a, b| a.0.cmp(&b.0));
            for (plugin_dir_name, plugin_dir) in dirs {
                let meta_dir = plugin_dir.join(".codex-plugin");
                let manifest = meta_dir.join("plugin.json");
                if is_safe_real_dir(&meta_dir) && is_safe_regular_file(&manifest) {
                    found.push((
                        format!(
                            "resources/plugins/openai-bundled/plugins/{plugin_dir_name}/.codex-plugin/plugin.json"
                        ),
                        manifest,
                    ));
                }
            }
        }
    }

    found
}

fn set_string_field_if_changed(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    desired: Option<&str>,
) -> bool {
    let Some(val) = desired.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    if obj.get(key).and_then(|v| v.as_str()) == Some(val) {
        return false;
    }
    obj.insert(key.to_owned(), serde_json::Value::String(val.to_owned()));
    true
}

/// Apply `metadata` translations to a single `marketplace.json` or `plugin.json` UTF-8 text.
/// Returns `Some(updated_bytes)` only when at least one UI field changed.
pub fn plan_codex_plugin_json_text(
    rel_path: &str,
    original_text: &str,
    metadata: &BTreeMap<String, PluginMetadataEntry>,
) -> Option<Vec<u8>> {
    if metadata.is_empty() {
        return None;
    }
    let mut root: serde_json::Value = serde_json::from_str(original_text).ok()?;
    let obj = root.as_object_mut()?;
    let mut changed = false;

    if rel_path.ends_with("/marketplace.json") || rel_path == "marketplace.json" {
        if let Some(mkt) = metadata.get(CODEX_BUNDLED_MARKETPLACE_KEY) {
            if let Some(iface) = obj.get_mut("interface").and_then(|v| v.as_object_mut()) {
                if set_string_field_if_changed(iface, "displayName", mkt.display_name.as_deref()) {
                    changed = true;
                }
            }
        }
        if let Some(plugins) = obj.get_mut("plugins").and_then(|v| v.as_array_mut()) {
            for item in plugins {
                let Some(plugin_obj) = item.as_object_mut() else {
                    continue;
                };
                let Some(name) = plugin_obj
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                else {
                    continue;
                };
                if let Some(meta) = metadata.get(&name) {
                    if set_string_field_if_changed(plugin_obj, "category", meta.category.as_deref())
                    {
                        changed = true;
                    }
                }
            }
        }
    } else if rel_path.ends_with("/plugin.json") || rel_path == "plugin.json" {
        let name = obj.get("name").and_then(|v| v.as_str())?.to_owned();
        let meta = metadata.get(&name)?;
        let iface = obj.get_mut("interface").and_then(|v| v.as_object_mut())?;
        if set_string_field_if_changed(iface, "displayName", meta.display_name.as_deref()) {
            changed = true;
        }
        if set_string_field_if_changed(iface, "shortDescription", meta.short_description.as_deref())
        {
            changed = true;
        }
        if set_string_field_if_changed(iface, "longDescription", meta.long_description.as_deref()) {
            changed = true;
        }
        if set_string_field_if_changed(iface, "category", meta.category.as_deref()) {
            changed = true;
        }
        if !meta.default_prompt.is_empty() {
            let desired_arr = serde_json::Value::Array(
                meta.default_prompt
                    .iter()
                    .map(|s| serde_json::Value::String(s.clone()))
                    .collect(),
            );
            if iface.get("defaultPrompt") != Some(&desired_arr) {
                iface.insert("defaultPrompt".into(), desired_arr);
                changed = true;
            }
        }
    }

    if !changed {
        return None;
    }
    let mut rendered = serde_json::to_vec_pretty(&root).ok()?;
    rendered.push(b'\n');
    Some(rendered)
}

/// Plan bundled plugin localization edits for all discovered plugin manifests under `payload_root`.
pub fn plan_codex_bundled_plugins(
    payload_root: &Path,
    metadata: &BTreeMap<String, PluginMetadataEntry>,
) -> Vec<BundledPluginFilePlan> {
    if metadata.is_empty() {
        return Vec::new();
    }
    let mut plans = Vec::new();
    for (rel_path, target_path) in discover_codex_bundled_plugin_files(payload_root) {
        let Ok(raw_bytes) = fs::read(&target_path) else {
            continue;
        };
        let Ok(original_text) = String::from_utf8(raw_bytes.clone()) else {
            continue;
        };
        let Some(patched_bytes) = plan_codex_plugin_json_text(&rel_path, &original_text, metadata)
        else {
            continue;
        };
        let current_sha256 = sha256_hex(&raw_bytes);
        let patched_sha256 = sha256_hex(&patched_bytes);
        if current_sha256 == patched_sha256 {
            continue;
        }
        plans.push(BundledPluginFilePlan {
            rel_path,
            target_path,
            current_sha256,
            original_text,
            patched_bytes,
            patched_sha256,
        });
    }
    plans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_plugin_and_marketplace_ui_fields_idempotently_preserving_hooks() {
        let mut metadata = BTreeMap::new();
        metadata.insert(
            CODEX_BUNDLED_MARKETPLACE_KEY.into(),
            PluginMetadataEntry {
                display_name: Some("OpenAI 内置".into()),
                ..Default::default()
            },
        );
        metadata.insert(
            "browser".into(),
            PluginMetadataEntry {
                display_name: Some("浏览器".into()),
                short_description: Some("使用 Codex 控制应用内浏览器".into()),
                long_description: Some("控制应用内浏览器进行本地开发调试。".into()),
                category: Some("工程".into()),
                default_prompt: vec!["在 localhost 上测试结账流程".into()],
            },
        );

        let plugin_json = r#"{
  "name": "browser",
  "version": "26.1201.41126",
  "hooks": { "Stop": [{ "server": "node_repl" }] },
  "skills": "./skills/",
  "interface": {
    "displayName": "Browser",
    "shortDescription": "Control the in-app browser",
    "longDescription": "Original English",
    "category": "Engineering",
    "defaultPrompt": ["Test my checkout flow on localhost"],
    "logo": "./assets/browser.png"
  }
}"#;
        let patched = plan_codex_plugin_json_text(
            "resources/plugins/openai-bundled/plugins/browser/.codex-plugin/plugin.json",
            plugin_json,
            &metadata,
        )
        .expect("plugin should patch");
        let patched_str = String::from_utf8(patched).unwrap();
        let val: serde_json::Value = serde_json::from_str(&patched_str).unwrap();
        assert_eq!(val["name"], "browser");
        assert_eq!(val["hooks"]["Stop"][0]["server"], "node_repl");
        assert_eq!(val["interface"]["displayName"], "浏览器");
        assert_eq!(val["interface"]["category"], "工程");
        assert_eq!(val["interface"]["logo"], "./assets/browser.png");
        assert_eq!(
            val["interface"]["defaultPrompt"][0],
            "在 localhost 上测试结账流程"
        );

        // Second pass must be zero-diff idempotent!
        assert!(plan_codex_plugin_json_text(
            "resources/plugins/openai-bundled/plugins/browser/.codex-plugin/plugin.json",
            &patched_str,
            &metadata,
        )
        .is_none());

        let mkt_json = r#"{
  "name": "openai-bundled",
  "interface": { "displayName": "OpenAI Bundled" },
  "plugins": [{ "name": "browser", "category": "Engineering" }]
}"#;
        let patched_mkt = plan_codex_plugin_json_text(
            "resources/plugins/openai-bundled/.agents/plugins/marketplace.json",
            mkt_json,
            &metadata,
        )
        .expect("marketplace should patch");
        let mkt_str = String::from_utf8(patched_mkt).unwrap();
        let mkt_val: serde_json::Value = serde_json::from_str(&mkt_str).unwrap();
        assert_eq!(mkt_val["interface"]["displayName"], "OpenAI 内置");
        assert_eq!(mkt_val["plugins"][0]["category"], "工程");
        assert!(plan_codex_plugin_json_text(
            "resources/plugins/openai-bundled/.agents/plugins/marketplace.json",
            &mkt_str,
            &metadata,
        )
        .is_none());
    }
}
