//! Antigravity Desktop detection, ASAR injection target verification,
//! brand title display policy, and multi-level Electron cache cleanup.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod asar_patch;
pub mod gateway;
mod native_menu;
pub mod portal_patch;
pub mod preload_resolver;
pub mod runtime;
mod standalone_preload;

pub use asar_patch::{
    build_antigravity_asar_patch_plan, plan_antigravity_asar_file,
    plan_antigravity_asar_file_with_record, AntigravityAsarPatchPlan, RecordedAsarPatch,
};
pub use gateway::{
    build_gateway_env_patch, plan_antigravity_cli_official_restore,
    plan_antigravity_cli_provider_patch, validate_https_endpoint, AntigravityCliRoutePlan,
    AntigravityGatewayRoute, AntigravityGatewayWireProtocol, AGY_LLM_GATEWAY_ENV_KEYS,
};
pub use portal_patch::{
    build_antigravity_portal_patch_plan, inspect_antigravity_portal_state,
    plan_antigravity_portal_file, plan_antigravity_portal_strip_file,
    strip_antigravity_portal_from_sources, AntigravityPortalConfig, AntigravityPortalPatchPlan,
    AntigravityPortalWebAction, CCA_AG_PORTAL_BEGIN, CCA_AG_PORTAL_END, PORTAL_MAIN_MODULE_ENTRY,
};
pub use preload_resolver::find_primary_preload_entry;
pub use runtime::{
    render_antigravity_i18n_runtime, upsert_sentinel_block, CCA_I18N_BEGIN, CCA_I18N_END,
};

/// Allowlisted Electron bytecode/HTTP cache subdirectory names eligible for post-patch cleanup.
pub const ALLOWED_CACHE_DIR_NAMES: &[&str] = &["Cache", "Code Cache", "GPUCache"];

#[derive(Debug, Error)]
pub enum AntigravityError {
    #[error("Antigravity 词库校验失败：{0}")]
    InvalidPack(String),
    #[error("目标 app.asar 中未找到 preload.js 入口，已中止注入以防版本不兼容。")]
    MissingPreloadEntrypoint,
    #[error("目标 app.asar 中存在多个无法唯一判定的 preload.js 入口（{0}），已中止注入以防误改非主窗口。")]
    AmbiguousPreloadEntrypoints(String),
    #[error("独立 Antigravity App 的归档未匹配已核验的 preload 入口。请使用与该构建匹配的词库。")]
    UnverifiedAppBuild,
    #[error("检测到损坏的汉化哨兵块：{0}")]
    CorruptSentinelBlock(String),
    #[error("Antigravity 网关配置无效：{0}")]
    InvalidGatewayConfig(String),
    #[error("Antigravity 门户注入锚点校验失败：{0}")]
    PortalAnchorMissing(String),
    #[error("ASAR 解析或打包失败：{0}")]
    Asar(#[from] asar_core::AsarError),
}

pub type Result<T> = std::result::Result<T, AntigravityError>;

#[cfg(any(test, target_os = "linux"))]
pub mod linux_install;

/// Electron reads the nearest package scope for .js. Explicit extensions
/// take precedence, including in a subdirectory with its own package.json.
pub(crate) fn esm_entry(archive: &asar_core::ParsedAsar, path: &str) -> Result<bool> {
    if path.ends_with(".mjs") {
        return Ok(true);
    }
    if path.ends_with(".cjs") {
        return Ok(false);
    }
    let mut scope = path;
    loop {
        let (parent, manifest) = match scope.rsplit_once('/') {
            Some((dir, _)) => (dir, format!("{dir}/package.json")),
            None => ("", "package.json".into()),
        };
        if let Some(meta) = archive.entry(&manifest) {
            if meta.unpacked || meta.is_symlink || meta.size > 2 * 1024 * 1024 {
                return Err(AntigravityError::UnverifiedAppBuild);
            }
            let package: serde_json::Value =
                serde_json::from_str(&archive.read_entry_utf8(&manifest)?)
                    .map_err(|_| AntigravityError::UnverifiedAppBuild)?;
            return Ok(package["type"] == "module");
        }
        if parent.is_empty() {
            return Ok(false);
        }
        scope = parent;
    }
}

/// The standalone Electron App ships a desktop host and MCP app renderer entry.
/// Its main process also creates helper windows with their own preloads.
pub(crate) fn is_standalone_app_archive(parsed: &asar_core::ParsedAsar) -> bool {
    ["dist/desktopHost/main.js", "dist/mcpAppViews.js"]
        .iter()
        .all(|path| parsed.entry(path).is_some())
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum BrandTitleMode {
    /// Keep original "Antigravity" title (default).
    #[default]
    English,
    /// Hide top-left brand text.
    Hidden,
    /// Display localized Chinese brand title.
    Translated,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityInstallation {
    pub detected: bool,
    pub install_kind: String, // "windows-user" | "macos-app" | "linux-portable" | "not-found"
    pub install_root: Option<String>,
    pub asar_path: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,
    pub has_backup: bool,
    #[serde(default)]
    pub localized: bool,
    #[serde(default)]
    pub portal_installed: bool,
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
    let parsed = asar_core::open_header(asar_path)?;
    let entries = parsed.entries();
    let mut has_preload = false;
    let mut has_menu = false;
    let mut has_tray = false;
    let mut has_utils = false;
    let mut file_count = 0usize;
    let mut unpacked_count = 0usize;

    for e in entries {
        if e.unpacked {
            unpacked_count += 1;
        } else if !e.is_symlink {
            file_count += 1;
        }
        let lower = e.relative_path.to_ascii_lowercase();
        if lower.ends_with("preload.js") || standalone_preload::is_main_preload_basename(&lower) {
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

fn is_real_non_link_dir(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                meta.is_dir() && (meta.file_attributes() & 0x400 == 0)
            }
            #[cfg(not(windows))]
            {
                meta.is_dir() && !meta.file_type().is_symlink()
            }
        }
        Err(_) => false,
    }
}

/// Discover Electron bytecode/HTTP cache directories (`Cache`, `Code Cache`, `GPUCache`,
/// and `Partitions/hub-browser-*` sub-caches) under Antigravity user data folders,
/// strictly skipping symlinks and Windows reparse points.
pub fn discover_cache_dirs(app_data_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();

    for root in app_data_roots {
        if !is_real_non_link_dir(root) {
            continue;
        }
        for name in ALLOWED_CACHE_DIR_NAMES {
            let p = root.join(name);
            if is_real_non_link_dir(&p) {
                found.push(p);
            }
        }
        let partitions = root.join("Partitions");
        if is_real_non_link_dir(&partitions) {
            if let Ok(entries) = fs::read_dir(&partitions) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if is_real_non_link_dir(&p)
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("hub-browser-"))
                    {
                        for name in ALLOWED_CACHE_DIR_NAMES {
                            let sub = p.join(name);
                            if is_real_non_link_dir(&sub) {
                                found.push(sub);
                            }
                        }
                    }
                }
            }
        }
    }
    found
}

pub fn default_antigravity_userdata_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        let base = PathBuf::from(appdata);
        roots.push(base.join("Antigravity"));
        roots.push(base.join("Antigravity IDE"));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        // The standalone App and IDE are separate macOS products.
        roots.push(home.join("Library/Application Support/Antigravity"));
    }
    #[cfg(target_os = "linux")]
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        let base = directories::BaseDirs::new()
            .map(|b| b.config_dir().to_path_buf())
            .unwrap_or_else(|| home.join(".config"));
        roots.push(base.join("Antigravity"));
        roots.push(base.join("Antigravity IDE"));
    }
    roots
}

#[cfg(any(target_os = "macos", test))]
const MACOS_APP_ASAR: &str = "Contents/Resources/app.asar";

#[cfg(any(target_os = "macos", test))]
#[path = "../../shared/macos_bundle.rs"]
mod macos_bundle;

#[cfg(any(target_os = "macos", test))]
fn select_macos_antigravity_app(directories: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let apps = directories
        .into_iter()
        .map(|directory| directory.join("Antigravity.app"))
        .filter(|app| {
            is_real_non_link_dir(app)
                && asar_core::macos_plist_file_has_bundle_id(
                    &app.join("Contents/Info.plist"),
                    "com.google.antigravity",
                )
        });
    macos_bundle::preferred(apps, &["Antigravity"], false)
}

#[cfg(target_os = "windows")]
fn windows_installations(cache_dirs_found: usize) -> Vec<AntigravityInstallation> {
    let mut candidates = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push((local.join("Programs").join("Antigravity"), "windows-user"));
        candidates.push((local.join("Antigravity"), "windows-user"));
    }
    for programs in adapter_shared::program_files_roots() {
        candidates.push((programs.join("Antigravity"), "windows-system"));
    }

    candidates.into_iter().filter_map(|(root,kind)| {
        if !is_real_non_link_dir(&root) {
            return None;
        }
        let asar = root.join("resources").join("app.asar");
        (asar.is_file() || root.join("Antigravity.exe").is_file()).then(|| AntigravityInstallation {
            detected: true,
            install_kind: kind.into(),
            install_root: Some(root.display().to_string()),
            asar_path: asar.is_file().then(|| asar.display().to_string()),
            app_version: None,
            has_backup: false,
            localized: false,
            portal_installed: false,
            cache_dirs_found,
            notes: vec!["检测到 Windows 版 Antigravity Desktop；汉化采用纯 ASAR 注入且保留 unpacked 标记，不修改主程序文件。".into()],
        })
    }).collect()
}

pub fn detect_antigravity_installation() -> AntigravityInstallation {
    detect_antigravity_installations().0
}

/// Keep the historical default along with every other physical installation.
pub fn detect_antigravity_installations() -> (AntigravityInstallation, Vec<AntigravityInstallation>)
{
    let count = discover_cache_dirs(&default_antigravity_userdata_roots()).len();
    #[cfg(target_os = "windows")]
    {
        let mut copies = windows_installations(count).into_iter();
        if let Some(first) = copies.next() {
            return (first, copies.collect());
        }
    }
    #[cfg(target_os = "linux")]
    {
        let mut candidates = vec![
            PathBuf::from("/opt/Antigravity"),
            PathBuf::from("/usr/share/antigravity"),
        ];
        if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
            candidates.push(home.join(".local/share/Antigravity"));
            candidates.push(home.join(".local/opt/Antigravity"));
        }
        if let Some(mount) = linux_install::appimages().into_iter().next() {
            if !candidates.contains(&mount) {
                candidates.push(mount);
            }
        }
        let mut copies = candidates.into_iter().filter_map(|root| {
            if !is_real_non_link_dir(&root) {
                return None;
            }
            let asar = root.join("resources").join("app.asar");
            (is_real_non_link_dir(&root.join("resources"))
                && fs::symlink_metadata(&asar).is_ok_and(|meta| meta.is_file()))
            .then(|| AntigravityInstallation {
                detected: true,
                install_kind: linux_install::kind(&root).into(),
                install_root: Some(root.display().to_string()),
                asar_path: Some(asar.display().to_string()),
                app_version: None,
                has_backup: false,
                localized: false,
                portal_installed: false,
                cache_dirs_found: count,
                notes: vec!["已检测 Linux 桌面版，系统包和只读挂载仅供检查。".into()],
            })
        });
        if let Some(first) = copies.next() {
            return (first, copies.collect());
        }
    }
    (detect_other_installation(count), Vec::new())
}

fn detect_other_installation(cache_dirs_found: usize) -> AntigravityInstallation {
    #[cfg(target_os = "macos")]
    if let Some(app) = select_macos_antigravity_app(
        std::iter::once(PathBuf::from("/Applications"))
            .chain(directories::UserDirs::new().map(|user| user.home_dir().join("Applications"))),
    ) {
        let asar = app.join(MACOS_APP_ASAR);
        return AntigravityInstallation {
            detected: true,
            install_kind: "macos-app".into(),
            install_root: Some(app.display().to_string()),
            asar_path: asar.is_file().then(|| asar.display().to_string()),
            app_version: None,
            has_backup: false,
            localized: false,
            portal_installed: false,
            cache_dirs_found,
            notes: vec![
                "已发现 Antigravity App。Mac 版暂未核验发布者，汉化暂停，保留还原与原生插件入口。"
                    .into(),
            ],
        };
    }

    AntigravityInstallation {
        detected: false,
        install_kind: "not-found".into(),
        install_root: None,
        asar_path: None,
        app_version: None,
        has_backup: false,
        localized: false,
        portal_installed: false,
        cache_dirs_found,
        notes: vec![
            "未在本机默认目录检测到 Antigravity Desktop，可手动指定安装目录或 app.asar。".into(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn macos_discovery_prefers_an_app_with_asar_and_excludes_ide_bundles() {
        let temp = tempfile::tempdir().unwrap();
        let system_dir = temp.path().join("system/Applications");
        let user_dir = temp.path().join("user/Applications");
        let select = || select_macos_antigravity_app([system_dir.clone(), user_dir.clone()]);
        let add_bundle = |bundle: &Path, id: &str| {
            fs::create_dir_all(bundle.join("Contents/Resources")).unwrap();
            fs::write(
                bundle.join("Contents/Info.plist"),
                format!(
                    "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"
                ),
            )
            .unwrap();
        };

        let ide_id = "com.google.antigravity-ide";
        let app_id = "com.google.antigravity";
        let system_app = system_dir.join("Antigravity.app");
        let user_app = user_dir.join("Antigravity.app");

        add_bundle(&system_dir.join("Antigravity IDE.app"), ide_id);
        add_bundle(&system_app, ide_id);
        fs::write(system_app.join(MACOS_APP_ASAR), b"not an App archive").unwrap();
        assert_eq!(select(), None);

        add_bundle(&user_app, app_id);
        fs::write(user_app.join(MACOS_APP_ASAR), b"user App archive").unwrap();
        assert_eq!(select(), Some(user_app.clone()));

        add_bundle(&system_app, app_id);
        fs::remove_file(system_app.join(MACOS_APP_ASAR)).unwrap();
        assert_eq!(select(), Some(user_app));

        fs::write(system_app.join(MACOS_APP_ASAR), b"system App archive").unwrap();
        assert_eq!(select(), Some(system_app));
    }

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
