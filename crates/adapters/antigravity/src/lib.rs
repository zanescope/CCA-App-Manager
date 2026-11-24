//! Antigravity Desktop detection, ASAR injection target verification,
//! brand title display policy, and multi-level Electron cache cleanup.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum BrandTitleMode {
    /// Keep original "Antigravity" title (default).
    English,
    /// Hide top-left brand text.
    Hidden,
    /// Display localized Chinese brand title.
    Translated,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityInstallation {
    pub detected: bool,
    pub install_kind: String, // "windows-user" | "macos-app" | "linux-portable" | "not-found"
    pub install_root: Option<String>,
    pub asar_path: Option<String>,
    pub has_backup: bool,
    pub cache_dirs_found: usize,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityAsarProbe {
    pub valid: bool,
    pub has_preload: bool,
    pub has_menu: bool,
    pub has_tray: bool,
    pub has_utils: bool,
    pub file_count: usize,
    pub unpacked_count: usize,
    pub header_sha256: String,
}

/// Inspect an Antigravity `app.asar` to confirm standard Electron entrypoints exist
/// before attempting any localization injection.
pub fn probe_antigravity_asar(asar_path: &Path) -> asar_core::Result<AntigravityAsarProbe> {
    let parsed = asar_core::parse_asar_file(asar_path)?;
    let entries = parsed.list_entries()?;
    let mut has_preload = false;
    let mut has_menu = false;
    let mut has_tray = false;
    let mut has_utils = false;
    let mut file_count = 0usize;
    let mut unpacked_count = 0usize;

    for e in &entries {
        if e.unpacked {
            unpacked_count += 1;
        } else if !e.is_symlink {
            file_count += 1;
        }
        let lower = e.relative_path.to_ascii_lowercase();
        if lower.ends_with("preload.js") {
            has_preload = true;
        }
        if lower.ends_with("menu.js") {
            has_menu = true;
        }
        if lower.ends_with("tray.js") {
            has_tray = true;
        }
        if lower.ends_with("utils.js") {
            has_utils = true;
        }
    }

    Ok(AntigravityAsarProbe {
        valid: has_preload,
        has_preload,
        has_menu,
        has_tray,
        has_utils,
        file_count,
        unpacked_count,
        header_sha256: parsed.header_sha256(),
    })
}

/// Discover Electron bytecode/HTTP cache directories (`Cache`, `Code Cache`, `GPUCache`,
/// and `Partitions/hub-browser-*` sub-caches) under Antigravity user data folders.
pub fn discover_cache_dirs(app_data_roots: &[PathBuf]) -> Vec<PathBuf> {
    const CACHE_NAMES: &[&str] = &["Cache", "Code Cache", "GPUCache"];
    let mut found = Vec::new();

    for root in app_data_roots {
        if !root.is_dir() {
            continue;
        }
        for name in CACHE_NAMES {
            let p = root.join(name);
            if p.is_dir() {
                found.push(p);
            }
        }
        let partitions = root.join("Partitions");
        if let Ok(entries) = fs::read_dir(&partitions) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("hub-browser-"))
                {
                    for name in CACHE_NAMES {
                        let sub = p.join(name);
                        if sub.is_dir() {
                            found.push(sub);
                        }
                    }
                }
            }
        }
    }
    found
}

fn default_antigravity_userdata_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        let base = PathBuf::from(appdata);
        roots.push(base.join("Antigravity"));
        roots.push(base.join("Antigravity IDE"));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        let base = home.join("Library/Application Support");
        roots.push(base.join("Antigravity"));
        roots.push(base.join("Antigravity IDE"));
    }
    #[cfg(target_os = "linux")]
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        let base = home.join(".config");
        roots.push(base.join("Antigravity"));
        roots.push(base.join("Antigravity IDE"));
    }
    roots
}

pub fn detect_antigravity_installation() -> AntigravityInstallation {
    let cache_dirs_found = discover_cache_dirs(&default_antigravity_userdata_roots()).len();
    let mut notes = Vec::new();

    #[cfg(target_os = "windows")]
    {
        let mut candidates = Vec::new();
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let l = PathBuf::from(local);
            candidates.push(l.join("Programs").join("Antigravity"));
            candidates.push(l.join("Antigravity"));
        }
        candidates.push(PathBuf::from(r"C:\Program Files\Antigravity"));

        for root in candidates {
            let asar = root.join("resources").join("app.asar");
            if asar.is_file() || root.join("Antigravity.exe").is_file() {
                notes.push(
                    "检测到 Windows 版 Antigravity Desktop；汉化采用纯 ASAR 注入且保留 unpacked 标记，不修改主程序文件。"
                        .into(),
                );
                return AntigravityInstallation {
                    detected: true,
                    install_kind: "windows-user".into(),
                    install_root: Some(root.display().to_string()),
                    asar_path: asar.is_file().then(|| asar.display().to_string()),
                    has_backup: false,
                    cache_dirs_found,
                    notes,
                };
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let app = PathBuf::from("/Applications/Antigravity.app");
        let asar = app.join("Contents/Resources/app.asar");
        if asar.is_file() || app.join("Contents/Info.plist").is_file() {
            notes.push(
                "检测到 macOS 版 Antigravity.app；汉化后将同步 Info.plist 校验值并清理字节码缓存。"
                    .into(),
            );
            return AntigravityInstallation {
                detected: true,
                install_kind: "macos-app".into(),
                install_root: Some(app.display().to_string()),
                asar_path: asar.is_file().then(|| asar.display().to_string()),
                has_backup: false,
                cache_dirs_found,
                notes,
            };
        }
    }

    notes
        .push("未在本机默认目录检测到 Antigravity Desktop，可手动指定安装目录或 app.asar。".into());
    AntigravityInstallation {
        detected: false,
        install_kind: "not-found".into(),
        install_root: None,
        asar_path: None,
        has_backup: false,
        cache_dirs_found,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn probe_detects_preload_and_menu_entries() {
        let dir = std::env::temp_dir().join("cca_ag_probe_test");
        let _ = fs::create_dir_all(&dir);
        let asar_path = dir.join("app.asar");

        let mut files = BTreeMap::new();
        files.insert("preload.js".into(), b"window.__init = true;".to_vec());
        files.insert("menu.js".into(), b"module.exports = {};".to_vec());
        let bytes = asar_core::build_asar_from_files(&files).unwrap();
        fs::write(&asar_path, bytes).unwrap();

        let probe = probe_antigravity_asar(&asar_path).unwrap();
        assert!(probe.valid);
        assert!(probe.has_preload);
        assert!(probe.has_menu);
        assert!(!probe.has_tray);
        assert_eq!(probe.file_count, 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
