//! Codex Desktop & CLI detection, MSIX portable copy builder, safe `enable_i18n` gate &
//! lexically guarded menu ASAR patching, and `toml_edit` semantic `localeOverride` editing
//! with immutable first-write `LocaleFieldPatch` bidirectional conflict protection.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub mod asar_patch;
pub mod launch;
pub mod locale_toml;
pub mod portable;

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use asar_patch::{
    build_codex_asar_patch_spec, patch_i18n_gate_source, patch_js_menu_literals,
    CodexAsarPatchPlan, I18nGateResult, I18nGateStatus, JsLiteralPatchStats,
};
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
    read_current_locale_override, LocaleApplyPlan, LocaleFieldPatch, LocaleRevertPlan,
};
pub use portable::{
    find_codex_exe, parse_appx_manifest_main_executable, resolve_codex_main_exe,
    resolve_codex_payload_root, validate_codex_portable_source,
    validate_codex_portable_source_with_trusted_blockmap, verify_codex_portable_destination,
    verify_codex_portable_destination_with_trusted_blockmap, CodexPortableCloneReport,
    ExpectedCodexPortableDigest, ValidatedCodexSource, VerifiedCodexDestination,
};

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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexInstallation {
    pub detected: bool,
    pub install_kind: String, // "portable" | "msix-store" | "macos-app" | "not-found"
    pub install_root: Option<String>,
    pub asar_path: Option<String>,
    pub exe_path: Option<String>,
    pub has_backup: bool,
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

/// Read-only discovery of installed Windows Microsoft Store (MSIX) `OpenAI.Codex_*` package roots
/// under `%ProgramFiles%\WindowsApps`, independent of whether a default portable copy exists.
/// Filters out auxiliary runtime helper packages (`OpenAI.CodexPrimaryRuntime.*`).
pub fn discover_codex_msix_store_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let program_files = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        let win_apps = program_files.join("WindowsApps");
        let Ok(entries) = fs::read_dir(&win_apps) else {
            return Vec::new();
        };
        let mut store_candidates: Vec<(bool, String, PathBuf)> = Vec::new();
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
                let root = entry.path();
                if resolve_codex_payload_root(&root).is_ok() {
                    let is_primary_pkg = lower.starts_with("openai.codex_");
                    store_candidates.push((is_primary_pkg, name, root));
                }
            }
        }
        store_candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        store_candidates
            .into_iter()
            .map(|(_, _, root)| root)
            .collect()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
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
    let cli_detected = find_on_path("codex");
    let mut notes = Vec::new();

    if let Some(home) = codex_home {
        let candidate = home.join("zh-cn-patched");
        let payload = resolve_codex_payload_root(&candidate).unwrap_or_else(|_| candidate.clone());
        let asar = payload.join("resources").join("app.asar");
        let exe = find_codex_exe(&payload);
        if asar.is_file() || exe.is_some() {
            notes.push("已检测到可写便携目录，可直接进行汉化与一键还原。".into());
            return CodexInstallation {
                detected: true,
                install_kind: "portable".into(),
                install_root: Some(candidate.display().to_string()),
                asar_path: asar.is_file().then(|| asar.display().to_string()),
                exe_path: exe.map(|p| p.display().to_string()),
                has_backup: false,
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
                    has_backup: false,
                    cli_detected,
                    portable_recommended: false,
                    notes,
                };
            }
        }

        // Check protected WindowsApps directory (best effort read-only probe):
        // Filter out runtime helper packages (e.g. `OpenAI.CodexPrimaryRuntime.*`) that lack
        // `resources/app.asar`, and use `resolve_codex_main_exe` so `AppxManifest.xml`
        // (`Executable="app/ChatGPT.exe"`) takes precedence over the ~20 KB `Codex.exe` shim!
        let win_apps = PathBuf::from(r"C:\Program Files\WindowsApps");
        if let Ok(entries) = fs::read_dir(&win_apps) {
            let mut store_candidates: Vec<(bool, String, PathBuf, PathBuf)> = Vec::new();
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
                    let root = entry.path();
                    if let Ok(payload) = resolve_codex_payload_root(&root) {
                        let is_primary_pkg = lower.starts_with("openai.codex_");
                        store_candidates.push((is_primary_pkg, name, root, payload));
                    }
                }
            }
            store_candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            if let Some((_, _, root, payload)) = store_candidates.into_iter().next() {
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
                    has_backup: false,
                    cli_detected,
                    portable_recommended: true,
                    notes,
                };
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let app = PathBuf::from("/Applications/Codex.app");
        let asar = app.join("Contents/Resources/app.asar");
        if asar.is_file() || app.join("Contents/Info.plist").is_file() {
            notes.push("macOS 版修改 app.asar 后需同步 Info.plist 与本地重签名。".into());
            return CodexInstallation {
                detected: true,
                install_kind: "macos-app".into(),
                install_root: Some(app.display().to_string()),
                asar_path: asar.is_file().then(|| asar.display().to_string()),
                exe_path: None,
                has_backup: false,
                cli_detected,
                portable_recommended: false,
                notes,
            };
        }
    }

    notes.push("未在本机默认目录检测到 Codex Desktop，可先通过安装向导下载或手动选择目录。".into());
    CodexInstallation {
        detected: false,
        install_kind: "not-found".into(),
        install_root: None,
        asar_path: None,
        exe_path: None,
        has_backup: false,
        cli_detected,
        portable_recommended: false,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_i18n_gate_handles_safe_and_ambiguous_cases() {
        let safe = r#"const flag = statsig.get("enable_i18n", false); const b = cfg.get('enable_i18n', !1);"#;
        let (res, out) = patch_i18n_gate_source(safe);
        assert_eq!(res.status, I18nGateStatus::Patched);
        assert_eq!(res.changed_count, 2);
        assert!(out.contains(r#"get("enable_i18n", true)"#));
        assert!(out.contains(r#"get('enable_i18n', !0)"#));

        let ambiguous = r#"const k = "enable_i18n"; statsig.get("enable_i18n", false);"#;
        let (res2, out2) = patch_i18n_gate_source(ambiguous);
        assert_eq!(res2.status, I18nGateStatus::Ambiguous);
        assert_eq!(res2.ambiguous_count, 1);
        assert_eq!(out2, ambiguous);
    }
}
