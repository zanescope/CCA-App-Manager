//! Codex Desktop & CLI detection, MSIX portable copy builder, safe `enable_i18n` gate &
//! lexically guarded menu ASAR patching, and `toml_edit` semantic `localeOverride` editing
//! with immutable first-write `LocaleFieldPatch` bidirectional conflict protection.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub mod account_portal;
pub mod asar_patch;
pub mod launch;
pub mod locale_toml;
mod native_menu;
pub mod plugins;
pub mod portable;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use asar_patch::{
    build_codex_asar_patch_spec, patch_i18n_gate_source, patch_js_menu_literals,
    plan_codex_asar_file, CodexAsarPatchPlan, I18nGateResult, I18nGateStatus, JsLiteralPatchStats,
};
mod split_renderer;
pub use launch::{
    build_codex_portable_command, detect_app_contained_core, detect_app_contained_core_in_parsed,
    find_bundled_codex_cli, format_portable_launch_config, has_launcher_pe_section,
    is_portable_launcher_wrapper, parse_portable_launch_config, plan_codex_portable_launch,
    plan_codex_portable_launch_with_process_env, resolve_portable_working_dir,
    validate_codex_protocol_url, CodexPortableLaunchSpec, PORTABLE_LAUNCHER_MARKER,
    PORTABLE_LAUNCH_CONFIG_NAME,
};
pub use locale_toml::{
    default_codex_config_path, plan_apply_locale_override, plan_revert_locale_override,
    read_current_locale_override, read_local_codex_route_summary, LocalCodexRouteSummary,
    LocaleApplyPlan, LocaleFieldPatch, LocaleRevertPlan,
};
pub use plugins::{
    discover_codex_bundled_plugin_files, plan_codex_bundled_plugins, plan_codex_plugin_json_text,
    BundledPluginBackupEntry, BundledPluginBackupRecord, BundledPluginFilePlan,
    CODEX_BUNDLED_MARKETPLACE_KEY,
};
pub use portable::{
    find_codex_exe, parse_appx_manifest_main_executable, resolve_codex_main_exe,
    resolve_codex_payload_root, validate_codex_portable_source,
    validate_codex_portable_source_with_trusted_blockmap, verify_codex_portable_destination,
    verify_codex_portable_destination_with_trusted_blockmap, CodexPortableCloneReport,
    ExpectedCodexPortableDigest, ValidatedCodexSource, VerifiedCodexDestination,
};
pub use split_renderer::adapt_split_renderer;

#[derive(Debug, thiserror::Error)]
pub enum CodexError {
    #[error("ambiguous enable_i18n usage ({0} unrecognized occurrences); refusing to patch")]
    AmbiguousI18nGate(usize),
    #[error("no patchable enable_i18n gate or menu localization targets found in Codex ASAR")]
    NoPatchTargetsFound,
    #[error("invalid localization pack: {0}")]
    InvalidPack(String),
    #[error("invalid TOML syntax in config.toml: {0}")]
    TomlParse(String),
    #[error("invalid TOML structure in config.toml: {0}")]
    InvalidTomlStructure(String),
    #[error("invalid locale patch state: {0}")]
    InvalidLocaleState(String),
    #[error("invalid portable clone source: {0}")]
    InvalidPortableSource(String),
    #[error("invalid portable clone destination: {0}")]
    InvalidPortableDestination(String),
    #[error("asar error: {0}")]
    Asar(#[from] asar_core::AsarError),
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, CodexError>;

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexInstallation {
    pub detected: bool,
    pub install_kind: String, // "portable" | "msix-store" | "macos-app" | "not-found"
    pub install_root: Option<String>,
    pub asar_path: Option<String>,
    pub exe_path: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,
    pub has_backup: bool,
    #[serde(default)]
    pub localized: bool,
    #[serde(default)]
    pub portal_installed: bool,
    pub cli_detected: bool,
    pub portable_recommended: bool,
    pub notes: Vec<String>,
}

/// Default writable portable directory used when cloning a read-only Windows MSIX Store package.
pub fn default_codex_portable_dir() -> Option<PathBuf> {
    if let Some(user) = directories::UserDirs::new() {
        return Some(user.home_dir().join(".codex").join("zh-cn-patched"));
    }
    directories::BaseDirs::new().map(|b| {
        b.data_local_dir()
            .join("CCA-App-Manager")
            .join("CodexPortable")
    })
}

#[cfg(target_os = "macos")]
#[path = "../../shared/macos_cli.rs"]
mod macos_cli;
#[cfg(target_os = "macos")]
use macos_cli::installed as find_on_path;

#[cfg(not(target_os = "macos"))]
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

/// Read the product identity for discovery. Mutation still requires signature verification.
pub fn has_macos_codex_bundle_id(bundle: &Path) -> bool {
    asar_core::macos_plist_file_has_bundle_id(
        &bundle.join("Contents/Info.plist"),
        "com.openai.codex",
    )
}

#[cfg(any(target_os = "macos", test))]
fn macos_codex_bundles_in(
    directories: impl IntoIterator<Item = PathBuf>,
) -> impl Iterator<Item = PathBuf> {
    directories
        .into_iter()
        .flat_map(|dir| [dir.join("Codex.app"), dir.join("ChatGPT.app")])
        .filter(|bundle| has_macos_codex_bundle_id(bundle))
}

#[cfg(target_os = "macos")]
pub fn discover_macos_codex_bundles() -> impl Iterator<Item = PathBuf> {
    let user_applications =
        directories::UserDirs::new().map(|user| user.home_dir().join("Applications"));
    macos_codex_bundles_in(std::iter::once(PathBuf::from("/Applications")).chain(user_applications))
}

#[cfg(any(target_os = "macos", test))]
#[path = "../../shared/macos_bundle.rs"]
mod macos_bundle;

#[cfg(any(target_os = "macos", test))]
fn select_macos_codex_bundle(
    bundles: impl Iterator<Item = PathBuf>,
) -> Option<(PathBuf, Option<PathBuf>)> {
    let app = macos_bundle::preferred(bundles, &["Codex", "ChatGPT"], false)?;
    let asar = app.join("Contents/Resources/app.asar");
    Some((app, asar.is_file().then_some(asar)))
}

/// Discover valid Windows Microsoft Store (MSIX) `OpenAI.Codex_*` package roots from BOTH:
/// 1. OS-registered `InstallLocation` roots (queried via `Get-AppxPackage`, readable even when
///    listing the protected `WindowsApps` parent directory is denied under standard user accounts), AND
/// 2. Best-effort enumeration of `parent_dir` (e.g. `%ProgramFiles%\WindowsApps`).
///
/// Filters out auxiliary runtime helper packages (`OpenAI.CodexPrimaryRuntime.*`) and non-Codex
/// directories that lack a valid Codex payload layout.
pub fn discover_codex_msix_store_roots_in_dir(
    parent_dir: &std::path::Path,
    registered_roots: &[PathBuf],
) -> Vec<PathBuf> {
    let mut store_candidates: Vec<(bool, String, PathBuf)> = Vec::new();
    let mut consider = |root: PathBuf| {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("openai.codexprimaryruntime") {
            return;
        }
        if resolve_codex_payload_root(&root).is_ok() {
            let is_primary_pkg = lower.starts_with("openai.codex_");
            if !store_candidates
                .iter()
                .any(|(_, _, existing)| existing == &root)
            {
                store_candidates.push((is_primary_pkg, name, root));
            }
        }
    };

    // 1. Direct probe of OS-registered `InstallLocation` paths works even when `parent_dir`
    //    cannot be listed (`Access is denied` on `C:\Program Files\WindowsApps`).
    for reg in registered_roots {
        consider(reg.clone());
    }

    // 2. Best-effort fallback enumeration of `parent_dir` when directory listing is permitted.
    if let Ok(entries) = fs::read_dir(parent_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            if lower.starts_with("openai.codexprimaryruntime") {
                continue;
            }
            if lower.starts_with("openai.codex_")
                || lower.contains("openai.codex")
                || lower.starts_with("codex_")
            {
                consider(entry.path());
            }
        }
    }

    let parse_msix_ver = |name: &str| -> Vec<u64> {
        name.split('_')
            .nth(1)
            .map(|ver| {
                ver.split('.')
                    .filter_map(|seg| seg.parse::<u64>().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    store_candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| parse_msix_ver(&b.1).cmp(&parse_msix_ver(&a.1)))
            .then_with(|| b.1.cmp(&a.1))
    });
    store_candidates
        .into_iter()
        .map(|(_, _, root)| root)
        .collect()
}

/// Read-only discovery of installed Windows Microsoft Store (MSIX) `OpenAI.Codex_*` package roots
/// combining optional OS-registered `InstallLocation` roots and best-effort `%ProgramFiles%\WindowsApps`
/// enumeration, independent of whether a default portable copy exists.
pub fn discover_codex_msix_store_roots_with_registered(
    registered_roots: &[PathBuf],
) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let program_files = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        let win_apps = program_files.join("WindowsApps");
        discover_codex_msix_store_roots_in_dir(&win_apps, registered_roots)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = registered_roots;
        Vec::new()
    }
}

/// Read-only discovery of installed Windows Microsoft Store (MSIX) `OpenAI.Codex_*` package roots
/// under `%ProgramFiles%\WindowsApps`, independent of whether a default portable copy exists.
pub fn discover_codex_msix_store_roots() -> Vec<PathBuf> {
    discover_codex_msix_store_roots_with_registered(&[])
}

/// Detect local Codex Desktop (portable, MSIX/Store, or macOS app) and Codex CLI installations.
pub fn detect_codex_installation() -> CodexInstallation {
    detect_codex_installation_in_home(None)
}

/// Detect local Codex Desktop installations, prioritizing `<codex_home>/zh-cn-patched` when a
/// custom or isolated `CODEX_HOME` directory is configured.
pub fn detect_codex_installation_in_home(
    codex_home: Option<&std::path::Path>,
) -> CodexInstallation {
    detect_codex_installation_in_home_with_registered_store_roots(codex_home, &[])
}

/// Same as `detect_codex_installation_in_home`, additionally accepting OS-registered Store
/// `InstallLocation` paths (e.g. from `Get-AppxPackage`) so Store discovery succeeds even when
/// `C:\Program Files\WindowsApps` parent directory listing is denied under a standard user account.
pub fn detect_codex_installation_in_home_with_registered_store_roots(
    codex_home: Option<&std::path::Path>,
    registered_store_roots: &[PathBuf],
) -> CodexInstallation {
    #[cfg(not(target_os = "windows"))]
    let _ = registered_store_roots;
    let cli_detected = find_on_path("codex");
    let mut notes = Vec::new();

    // A migrated Windows portable copy must never shadow a macOS application.
    if let Some(home) = codex_home.filter(|_| !cfg!(target_os = "macos")) {
        let candidate = home.join("zh-cn-patched");
        let payload = resolve_codex_payload_root(&candidate).unwrap_or_else(|_| candidate.clone());
        let asar = payload.join("resources").join("app.asar");
        let exe = resolve_codex_main_exe(&candidate, &payload);
        if asar.is_file() || exe.is_some() {
            notes.push("已检测到可写便携目录，可直接进行汉化与一键还原。".into());
            return CodexInstallation {
                detected: true,
                install_kind: "portable".into(),
                install_root: Some(candidate.display().to_string()),
                asar_path: asar.is_file().then(|| asar.display().to_string()),
                exe_path: exe.map(|p| p.display().to_string()),
                app_version: None,
                has_backup: false,
                localized: false,
                portal_installed: false,
                cli_detected,
                portable_recommended: false,
                notes,
            };
        }
    }

    #[cfg(target_os = "windows")]
    {
        let mut portable_candidates: Vec<PathBuf> = Vec::new();
        if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
            portable_candidates.push(home.join(".codex").join("zh-cn-patched"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let local_path = PathBuf::from(local);
            portable_candidates.push(local_path.join("CCA-App-Manager").join("CodexPortable"));
            portable_candidates.push(local_path.join("Programs").join("Codex"));
            portable_candidates.push(local_path.join("Codex").join("app"));
        }
        portable_candidates.push(PathBuf::from(r"C:\CodexZhPlain"));

        for root in portable_candidates {
            let payload = resolve_codex_payload_root(&root).unwrap_or_else(|_| root.clone());
            let asar = payload.join("resources").join("app.asar");
            let exe = resolve_codex_main_exe(&root, &payload);
            if asar.is_file() || exe.is_some() {
                notes.push("已检测到可写便携目录，可直接进行汉化与一键还原。".into());
                return CodexInstallation {
                    detected: true,
                    install_kind: "portable".into(),
                    install_root: Some(root.display().to_string()),
                    asar_path: asar.is_file().then(|| asar.display().to_string()),
                    exe_path: exe.map(|p| p.display().to_string()),
                    app_version: None,
                    has_backup: false,
                    localized: false,
                    portal_installed: false,
                    cli_detected,
                    portable_recommended: false,
                    notes,
                };
            }
        }

        // Check protected WindowsApps directory + OS-registered Store InstallLocations:
        // Filter out runtime helper packages (e.g. `OpenAI.CodexPrimaryRuntime.*`) that lack
        // `resources/app.asar`, and use `resolve_codex_main_exe` so `AppxManifest.xml`
        // (`Executable="app/ChatGPT.exe"`) takes precedence over the ~20 KB `Codex.exe` shim!
        for root in discover_codex_msix_store_roots_with_registered(registered_store_roots) {
            if let Ok(payload) = resolve_codex_payload_root(&root) {
                let resolved_asar = payload.join("resources").join("app.asar");
                let resolved_exe = resolve_codex_main_exe(&root, &payload);
                notes.push(
                    "检测到微软商店 (MSIX) 版 Codex：WindowsApps 受系统保护，建议采用副本模式解包至用户目录再汉化。"
                        .into(),
                );
                return CodexInstallation {
                    detected: true,
                    install_kind: "msix-store".into(),
                    install_root: Some(root.display().to_string()),
                    asar_path: resolved_asar
                        .is_file()
                        .then(|| resolved_asar.display().to_string()),
                    exe_path: resolved_exe.map(|p| p.display().to_string()),
                    app_version: None,
                    has_backup: false,
                    localized: false,
                    portal_installed: false,
                    cli_detected,
                    portable_recommended: true,
                    notes,
                };
            }
        }
    }

    #[cfg(target_os = "macos")]
    if let Some((app, asar)) = select_macos_codex_bundle(discover_macos_codex_bundles()) {
        notes.push("macOS 汉化会同步应用包完整性信息并在本地重签，内置插件清单保留原文。".into());
        return CodexInstallation {
            detected: true,
            install_kind: "macos-app".into(),
            install_root: Some(app.display().to_string()),
            asar_path: asar.map(|path| path.display().to_string()),
            exe_path: None,
            app_version: None,
            has_backup: false,
            localized: false,
            portal_installed: false,
            cli_detected,
            portable_recommended: false,
            notes,
        };
    }

    notes.push("未在本机默认目录检测到 Codex Desktop，可先通过安装向导下载或手动选择目录。".into());
    CodexInstallation {
        detected: false,
        install_kind: "not-found".into(),
        install_root: None,
        asar_path: None,
        exe_path: None,
        app_version: None,
        has_backup: false,
        localized: false,
        portal_installed: false,
        cli_detected,
        portable_recommended: false,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_discovery_checks_identity_for_both_names_and_prefers_a_complete_installation() {
        let root = std::env::temp_dir().join(format!(
            "cca-codex-mac-bundles-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let system = root.join("system/Applications");
        let user = root.join("user/Applications");
        let write_bundle = |bundle: &Path, id: &str, complete| {
            fs::create_dir_all(bundle.join("Contents/Resources")).unwrap();
            fs::write(
                bundle.join("Contents/Info.plist"),
                format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"),
            )
            .unwrap();
            if complete {
                fs::write(bundle.join("Contents/Resources/app.asar"), b"fixture").unwrap();
            }
        };
        let current = user.join("ChatGPT.app");
        write_bundle(&system.join("ChatGPT.app"), "com.openai.chat", true);
        let discover = || macos_codex_bundles_in([system.clone(), user.clone()]);
        assert_eq!(select_macos_codex_bundle(discover()), None);

        write_bundle(&current, "com.openai.codex", true);
        let current_asar = current.join("Contents/Resources/app.asar");
        assert_eq!(
            select_macos_codex_bundle(discover()),
            Some((current.clone(), Some(current_asar.clone())))
        );

        let legacy = system.join("Codex.app");
        write_bundle(&legacy, "com.openai.codex", false);
        assert_eq!(
            select_macos_codex_bundle(discover()),
            Some((current, Some(current_asar)))
        );
        let legacy_asar = legacy.join("Contents/Resources/app.asar");
        fs::write(&legacy_asar, b"fixture").unwrap();
        assert_eq!(
            select_macos_codex_bundle(discover()),
            Some((legacy.clone(), Some(legacy_asar)))
        );
        let current = user.join("ChatGPT.app");
        let add_exe = |app: &Path, name: &str| {
            let dir = app.join("Contents/MacOS");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                app.join("Contents/Info.plist"),
                format!("<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>com.openai.codex</string><key>CFBundleExecutable</key><string>{name}</string></dict></plist>"),
            )
            .unwrap();
            let exe = dir.join(name);
            fs::write(&exe, b"executable fixture").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            }
            exe
        };
        add_exe(&current, "ChatGPT");
        let selected = || select_macos_codex_bundle(discover()).unwrap().0;
        assert_eq!(selected(), current);
        let exe = add_exe(&legacy, "Codex");
        assert_eq!(selected(), legacy);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(selected(), current);
        }
        fs::write(&exe, b"").unwrap();
        assert_eq!(selected(), current);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn patch_i18n_gate_handles_safe_and_ambiguous_cases() {
        let safe = r#"const statsig = {get: (key, fallback) => fallback}, cfg = statsig; const flag = statsig.get("enable_i18n", false); const b = cfg.get('enable_i18n', !1);"#;
        let (res, out) = patch_i18n_gate_source(safe);
        assert_eq!(res.status, I18nGateStatus::Patched);
        assert_eq!(res.changed_count, 2);
        assert!(out.contains(r#"get("enable_i18n", true)"#));
        assert!(out.contains(r#"get('enable_i18n', !0)"#));

        let ambiguous = r#"const statsig={get:(key,fallback)=>fallback};const k = "enable_i18n"; statsig.get("enable_i18n", false);"#;
        let (res2, out2) = patch_i18n_gate_source(ambiguous);
        assert_eq!(res2.status, I18nGateStatus::Ambiguous);
        assert_eq!(res2.ambiguous_count, 1);
        assert_eq!(out2, ambiguous);

        let comment_only = "// stats.get('enable_i18n', false)\nconst ok = 1;";
        let (res3, out3) = patch_i18n_gate_source(comment_only);
        assert_eq!(res3.status, I18nGateStatus::Missing);
        assert_eq!(out3, comment_only);

        let helptext = r#"const help = "stats.get('enable_i18n', false)";"#;
        let (res4, out4) = patch_i18n_gate_source(helptext);
        assert_eq!(res4.status, I18nGateStatus::Missing);
        assert_eq!(out4, helptext);

        let suffix_fn = r#"function forget(a, b) { return [a, b]; } forget("enable_i18n", false);"#;
        let (res5, out5) = patch_i18n_gate_source(suffix_fn);
        assert_eq!(res5.status, I18nGateStatus::Ambiguous);
        assert_eq!(res5.ambiguous_count, 1);
        assert_eq!(out5, suffix_fn);
    }

    #[test]
    fn discover_store_roots_uses_readable_registered_location_even_when_parent_dir_is_unenumerable()
    {
        let base = std::env::temp_dir().join(format!(
            "cca_codex_reg_store_disc_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&base);
        let unenumerable_parent = base.join("not_a_listable_dir");
        fs::create_dir_all(&base).unwrap();
        // A regular file cannot be enumerated with `fs::read_dir` (simulating `WindowsApps` Access Denied).
        fs::write(&unenumerable_parent, b"blocked").unwrap();
        assert!(fs::read_dir(&unenumerable_parent).is_err());

        let pkg_root = base.join("OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");
        let runtime_root = base.join("OpenAI.CodexPrimaryRuntime_1.0.0_x64__2p2nqsd0c76g0");
        fs::create_dir_all(pkg_root.join("app").join("resources")).unwrap();
        fs::write(
            pkg_root.join("app").join("resources").join("app.asar"),
            b"dummy",
        )
        .unwrap();
        fs::create_dir_all(runtime_root.join("resources")).unwrap();
        fs::write(runtime_root.join("resources").join("app.asar"), b"dummy").unwrap();

        let found = discover_codex_msix_store_roots_in_dir(
            &unenumerable_parent,
            &[runtime_root, pkg_root.clone()],
        );
        assert_eq!(found, vec![pkg_root]);
        let _ = fs::remove_dir_all(&base);
    }
}
