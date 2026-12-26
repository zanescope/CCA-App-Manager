//! Claude Desktop (3P API mode) & Claude Code detection, structural JS literal
//! protection rules, and safe settings patch planning.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

pub mod asar_patch;
pub mod portal_patch;
pub mod statusline;
pub use asar_patch::{
    build_claude_asar_patch_plan, patch_claude_js_literals, plan_claude_asar_files,
    ClaudeDualAsarPatchPlan, JsLiteralPatchStats,
};
pub use portal_patch::{
    build_claude_portal_patch_plan, inspect_claude_portal_installed,
    inspect_claude_portal_surfaces, plan_claude_portal_file, plan_claude_portal_strip_file,
    strip_claude_portal_from_launcher, strip_claude_portal_from_preload, ClaudePortalConfig,
    ClaudePortalPatchPlan, ClaudePortalSurfaceReport, ClaudePortalWebAction,
    CCA_CLAUDE_PORTAL_BEGIN, CCA_CLAUDE_PORTAL_END, CLAUDE_LAUNCHER_ENTRY,
    CLAUDE_MAIN_VIEW_PRELOAD, CLAUDE_PORTAL_CONFIG_ENTRY, CLAUDE_PORTAL_MAIN_MODULE_ENTRY,
};
pub use statusline::{
    format_claude_statusline, plan_claude_code_statusline_patch,
    plan_claude_code_statusline_remove, ClaudeStatusLineInput, ClaudeStatusLinePlan,
    CCA_STATUSLINE_MARKER,
};

#[derive(Debug, Error)]
pub enum ClaudeError {
    #[error("Claude 词库校验失败：{0}")]
    InvalidPack(String),
    #[error("未在目标 ASAR 中找到可安全汉化的 Claude 文案，已中止写入以防版本不兼容。")]
    NoPatchTargetsFound,
    #[error("ASAR 解析或打包失败：{0}")]
    Asar(#[from] asar_core::AsarError),
}

pub type Result<T> = std::result::Result<T, ClaudeError>;

/// Short literals that double as React icon glyph names, event types, or enum keys
/// in Claude Desktop frontend bundles. Shared with `i18n-pack` to keep lint and patch rules aligned.
pub use i18n_pack::PROTECTED_JS_LITERALS as STRUCTURAL_JS_LITERALS;

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeInstallation {
    pub detected: bool,
    pub install_kind: String, // "official-installer" | "msix-store" | "macos-app" | "not-found"
    pub install_root: Option<String>,
    pub app_asar_path: Option<String>,
    pub frontend_asar_path: Option<String>,
    pub exe_path: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,
    pub has_backup: bool,
    #[serde(default)]
    pub localized: bool,
    #[serde(default)]
    pub portal_installed: bool,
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
    static STRUCTURAL_CONTEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:^|[^A-Za-z0-9_$-])(?:as|component|displayName|glyph|[\w$-]*icon(?:Name)?|name|role|type)\s*[:=]\s*$",
        )
        .expect("valid structural context regex")
    });
    STRUCTURAL_CONTEXT.is_match(preceding_context)
}

/// Normalize Anthropic base URL for Claude Code (must NOT end with `/v1`).
pub fn normalize_anthropic_base_url(raw: &str) -> String {
    endpoint_policy::without_v1(raw.trim()).to_owned()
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
        warnings
            .push("检测到旧的 apiKeyHelper 残留字段，写入时将自动清理以防 401 鉴权冲突。".into());
    }
    if haiku_model.is_none() || subagent_model.is_none() {
        warnings.push(
            "建议同时配置 Haiku 与 Subagent 模型映射，防止后台子任务携带旧模型名触发 403。".into(),
        );
    }

    ClaudeCodePatchPlan {
        base_url,
        removed_api_key_helper,
        env_updates,
        warnings,
    }
}

#[cfg(target_os = "macos")]
#[path = "../../shared/macos_cli.rs"]
mod macos_cli;
#[cfg(target_os = "macos")]
use macos_cli::installed as find_on_path;

#[cfg(not(target_os = "macos"))]
fn find_on_path(binary: &str) -> bool {
    let matches_in_dir = |dir: &Path| {
        dir.join(binary).is_file()
            || dir.join(format!("{binary}.exe")).is_file()
            || dir.join(format!("{binary}.cmd")).is_file()
            || dir.join(format!("{binary}.bat")).is_file()
            || dir.join(format!("{binary}.ps1")).is_file()
    };
    if std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| matches_in_dir(&dir)))
        .unwrap_or(false)
    {
        return true;
    }
    let mut fallback_dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        fallback_dirs.push(home.join(".local").join("bin"));
        fallback_dirs.push(home.join(".claude").join("local"));
        fallback_dirs.push(home.join(".volta").join("bin"));
        fallback_dirs.push(home.join(".npm-global").join("bin"));
        fallback_dirs.push(home.join(".bun").join("bin"));
    }
    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        fallback_dirs.push(PathBuf::from(appdata).join("npm"));
    }
    #[cfg(not(target_os = "windows"))]
    {
        fallback_dirs.push(PathBuf::from("/opt/homebrew/bin"));
        fallback_dirs.push(PathBuf::from("/usr/local/bin"));
    }
    fallback_dirs.iter().any(|dir| matches_in_dir(dir))
}

#[cfg(target_os = "windows")]
fn parse_msix_version_tuple(dir_name: &str) -> Vec<u64> {
    dir_name
        .split('_')
        .nth(1)
        .map(|ver| {
            ver.split('.')
                .filter_map(|seg| seg.parse::<u64>().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Parse a Windows Squirrel `app-X.Y.Z` directory name into numeric version components
/// so `app-1.0.10` sorts strictly higher than `app-1.0.9` (unlike lexicographic sorting).
pub fn parse_app_version_tuple(dir_name: &str) -> Option<(Vec<u64>, bool, String)> {
    let suffix = dir_name.strip_prefix("app-")?;
    if suffix.is_empty() {
        return None;
    }
    let (core, prerelease) = match suffix.split_once('-') {
        Some((c, pre)) => (c, Some(pre.to_string())),
        None => (suffix, None),
    };
    let nums: Option<Vec<u64>> = core.split('.').map(|seg| seg.parse::<u64>().ok()).collect();
    let nums = nums?;
    if nums.is_empty() {
        return None;
    }
    // Stable release (no prerelease tag) ranks higher than prerelease of same numeric tuple.
    let is_stable = prerelease.is_none();
    Some((nums, is_stable, prerelease.unwrap_or_default()))
}

fn compare_app_dir_names(a: &str, b: &str) -> Ordering {
    match (parse_app_version_tuple(a), parse_app_version_tuple(b)) {
        (Some((va, sa, pa)), Some((vb, sb, pb))) => {
            let max_len = va.len().max(vb.len());
            for i in 0..max_len {
                let na = va.get(i).copied().unwrap_or(0);
                let nb = vb.get(i).copied().unwrap_or(0);
                match na.cmp(&nb) {
                    Ordering::Equal => continue,
                    non_eq => return non_eq,
                }
            }
            sa.cmp(&sb).then_with(|| pa.cmp(&pb)).then_with(|| a.cmp(b))
        }
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => a.cmp(b),
    }
}

/// Select the highest numerically-versioned valid `app-*` subdirectory under `base_dir`
/// (requiring at least `resources/app.asar` or `resources/ion-dist.asar` so stale/empty
/// version folders never shadow an active installation).
pub fn select_latest_claude_app_dir(base_dir: &Path) -> Option<PathBuf> {
    if !base_dir.is_dir() {
        return None;
    }
    let entries = fs::read_dir(base_dir).ok()?;
    let mut candidates: Vec<(bool, String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = path.file_name()?.to_str()?.to_string();
            if !name.starts_with("app-") {
                return None;
            }
            let resources = path.join("resources");
            if !resources.join("app.asar").is_file() && !resources.join("ion-dist.asar").is_file() {
                return None;
            }
            // Prefer complete Windows installations that include `Claude.exe` over partial/leftover
            // version directories that contain only ASAR files without an executable!
            let has_exe = path.join("Claude.exe").is_file();
            Some((has_exe, name, path))
        })
        .collect();
    candidates.sort_by(|(has_a, name_a, _), (has_b, name_b, _)| {
        has_a
            .cmp(has_b)
            .then_with(|| compare_app_dir_names(name_a, name_b))
    });
    candidates.pop().map(|(_, _, path)| path)
}

/// Inspect a Squirrel `AnthropicClaude` base directory and build a `ClaudeInstallation`
/// snapshot using numeric version ordering.
pub fn detect_claude_in_base_dir(
    base_dir: &Path,
    cli_detected: bool,
    settings_path: Option<String>,
    has_stale_api_key_helper: bool,
    mut notes: Vec<String>,
) -> Option<ClaudeInstallation> {
    let latest = select_latest_claude_app_dir(base_dir)?;
    let resources = latest.join("resources");
    let app_asar = resources.join("app.asar");
    let ion_asar = resources.join("ion-dist.asar");
    let exe = latest.join("Claude.exe");
    notes.push(
        "检测到官方安装包版 Claude Desktop；汉化前请确保完全退出 Claude.exe 与 cowork-svc.exe。"
            .into(),
    );
    Some(ClaudeInstallation {
        detected: app_asar.is_file() || ion_asar.is_file(),
        install_kind: "official-installer".into(),
        install_root: Some(latest.display().to_string()),
        app_asar_path: app_asar.is_file().then(|| app_asar.display().to_string()),
        frontend_asar_path: ion_asar.is_file().then(|| ion_asar.display().to_string()),
        exe_path: exe.is_file().then(|| exe.display().to_string()),
        app_version: None,
        has_backup: false,
        localized: false,
        portal_installed: false,
        cli_detected,
        settings_path,
        has_stale_api_key_helper,
        notes,
    })
}

pub fn detect_claude_installation() -> ClaudeInstallation {
    detect_claude_installation_with_registered_store_roots(&[])
}

pub fn detect_claude_installation_with_registered_store_roots(
    registered_store_roots: &[PathBuf],
) -> ClaudeInstallation {
    #[cfg(not(target_os = "windows"))]
    let _ = registered_store_roots;
    let cli_detected = find_on_path("claude");
    let settings_file = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(|dir| PathBuf::from(dir).join("settings.json"))
        .or_else(|| {
            directories::UserDirs::new().map(|u| u.home_dir().join(".claude").join("settings.json"))
        });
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
        notes.push("Claude Code settings.json 存在 apiKeyHelper 残留，换站前建议清理。".into());
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local).join("AnthropicClaude");
            if let Some(found) = detect_claude_in_base_dir(
                &base,
                cli_detected,
                settings_path.clone(),
                has_stale_api_key_helper,
                notes.clone(),
            ) {
                return found;
            }
        }

        let program_files = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        let win_apps = program_files.join("WindowsApps");
        let mut msix_candidates: Vec<(bool, Vec<u64>, String, PathBuf)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut consider_msix = |root: PathBuf| {
            if !root.is_dir() {
                return;
            }
            let key = root.to_string_lossy().to_ascii_lowercase();
            if !seen.insert(key) {
                return;
            }
            let resources = root.join("app").join("resources");
            let app_asar = resources.join("app.asar");
            let ion_asar = resources.join("ion-dist.asar");
            if !app_asar.is_file() && !ion_asar.is_file() {
                return;
            }
            let has_exe = root.join("app").join("Claude.exe").is_file();
            let name = root
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let ver = parse_msix_version_tuple(&name);
            msix_candidates.push((has_exe, ver, name, root));
        };

        for reg in registered_store_roots {
            consider_msix(reg.clone());
        }
        if let Ok(entries) = fs::read_dir(&win_apps) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("Claude_") {
                    consider_msix(entry.path());
                }
            }
        }

        msix_candidates.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        if let Some((_, _, _, root)) = msix_candidates.pop() {
            let resources = root.join("app").join("resources");
            let app_asar = resources.join("app.asar");
            let ion_asar = resources.join("ion-dist.asar");
            let exe = root.join("app").join("Claude.exe");
            notes.push(
                "检测到 MSIX / AppX 布局的 Claude Desktop，WindowsApps 受系统 ACL 保护，建议点击「创建便携副本」后再汉化或安装进程内入口。".into(),
            );
            return ClaudeInstallation {
                detected: true,
                install_kind: "msix-store".into(),
                install_root: Some(root.display().to_string()),
                app_asar_path: app_asar.is_file().then(|| app_asar.display().to_string()),
                frontend_asar_path: ion_asar.is_file().then(|| ion_asar.display().to_string()),
                exe_path: exe.is_file().then(|| exe.display().to_string()),
                app_version: None,
                has_backup: false,
                localized: false,
                portal_installed: false,
                cli_detected,
                settings_path,
                has_stale_api_key_helper,
                notes,
            };
        }
    }

    #[cfg(target_os = "macos")]
    if let Some(app) = select_macos_claude_bundle(
        std::iter::once(PathBuf::from("/Applications"))
            .chain(directories::UserDirs::new().map(|user| user.home_dir().join("Applications"))),
    ) {
        let resources = app.join("Contents/Resources");
        let app_asar = resources.join("app.asar");
        let ion_asar = resources.join("ion-dist.asar");
        notes
            .push("已发现 Claude.app。Mac 版暂未核验发布者，汉化暂停，保留还原与接口配置。".into());
        return ClaudeInstallation {
            detected: true,
            install_kind: "macos-app".into(),
            install_root: Some(app.display().to_string()),
            app_asar_path: app_asar.is_file().then(|| app_asar.display().to_string()),
            frontend_asar_path: ion_asar.is_file().then(|| ion_asar.display().to_string()),
            exe_path: None,
            app_version: None,
            has_backup: false,
            localized: false,
            portal_installed: false,
            cli_detected,
            settings_path,
            has_stale_api_key_helper,
            notes,
        };
    }

    notes.push("未在本机默认目录检测到 Claude Desktop（第三方 API 模式汉化目标）。".into());
    ClaudeInstallation {
        detected: false,
        install_kind: "not-found".into(),
        install_root: None,
        app_asar_path: None,
        frontend_asar_path: None,
        exe_path: None,
        app_version: None,
        has_backup: false,
        localized: false,
        portal_installed: false,
        cli_detected,
        settings_path,
        has_stale_api_key_helper,
        notes,
    }
}

#[cfg(any(target_os = "macos", test))]
#[path = "../../shared/macos_bundle.rs"]
mod macos_bundle;

#[cfg(any(target_os = "macos", test))]
fn select_macos_claude_bundle(directories: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let bundles = directories
        .into_iter()
        .map(|directory| directory.join("Claude.app"))
        .filter(|app| {
            asar_core::macos_plist_file_has_bundle_id(
                &app.join("Contents/Info.plist"),
                "com.anthropic.claudefordesktop",
            )
        });
    macos_bundle::preferred(bundles, &["Claude"], true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn macos_discovery_checks_bundle_identity_and_prefers_patchable_installations() {
        let root = std::env::temp_dir().join(format!(
            "cca-claude-mac-bundles-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let system = root.join("system/Applications");
        let user = root.join("user/Applications");
        let system_app = system.join("Claude.app");
        let user_app = user.join("Claude.app");
        let write_identity = |app: &Path, id: &str| {
            fs::create_dir_all(app.join("Contents/Resources")).unwrap();
            fs::write(
                app.join("Contents/Info.plist"),
                format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"),
            )
            .unwrap();
        };
        let select = || select_macos_claude_bundle([system.clone(), user.clone()]);
        let system_archive = system_app.join("Contents/Resources/app.asar");
        write_identity(&system_app, "com.example.claude");
        fs::write(&system_archive, b"fixture").unwrap();
        assert_eq!(select(), None);

        write_identity(&user_app, "com.anthropic.claudefordesktop");
        assert_eq!(select(), Some(user_app.clone()));
        fs::write(
            user_app.join("Contents/Resources/ion-dist.asar"),
            b"fixture",
        )
        .unwrap();
        assert_eq!(select(), Some(user_app.clone()));

        fs::remove_file(&system_archive).unwrap();
        write_identity(&system_app, "com.anthropic.claudefordesktop");
        assert_eq!(select(), Some(user_app.clone()));
        fs::write(&system_archive, b"fixture").unwrap();
        assert_eq!(select(), Some(system_app.clone()));
        // A partial system update must not shadow the complete user installation.
        fs::write(user_app.join("Contents/Resources/app.asar"), b"fixture").unwrap();
        assert_eq!(select(), Some(user_app.clone()));
        let frontend = system_app.join("Contents/Resources/ion-dist.asar");
        fs::write(&frontend, b"fixture").unwrap();
        assert_eq!(select(), Some(system_app.clone()));
        fs::remove_file(system_archive).unwrap();
        assert_eq!(select(), Some(user_app));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn structural_js_guard_protects_keys_and_icons() {
        assert!(should_skip_js_replacement("tokens", "label:"));
        assert!(should_skip_js_replacement("Add", "title:"));
        assert!(should_skip_js_replacement("Settings", "label:"));
        assert!(should_skip_js_replacement("CustomWidget", "primaryIcon: "));
        assert!(!should_skip_js_replacement("New Conversation", "title: "));
        assert!(should_skip_js_replacement(
            "New Conversation",
            "前缀IconNAME =\t"
        ));
        assert!(!should_skip_js_replacement(
            "New Conversation",
            "username: "
        ));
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

    #[test]
    fn numeric_semver_selects_app_1_0_10_over_1_0_9_and_skips_incomplete_dirs() {
        let base = std::env::temp_dir().join(format!(
            "cca_claude_semver_sort_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);

        // Older 1.0.9 (lexicographically greater than "1.0.10"!)
        let v9 = base.join("app-1.0.9").join("resources");
        fs::create_dir_all(&v9).unwrap();
        fs::write(v9.join("app.asar"), b"old").unwrap();

        // Newer 1.0.10 with both app.asar and ion-dist.asar + Claude.exe
        let v10_root = base.join("app-1.0.10");
        let v10 = v10_root.join("resources");
        fs::create_dir_all(&v10).unwrap();
        fs::write(v10.join("app.asar"), b"new-main").unwrap();
        fs::write(v10.join("ion-dist.asar"), b"new-ui").unwrap();
        fs::write(v10_root.join("Claude.exe"), b"exe").unwrap();

        // Incomplete leftover 1.0.11 with ASAR ONLY (missing Claude.exe) must NOT shadow complete 1.0.10!
        let v11 = base.join("app-1.0.11").join("resources");
        fs::create_dir_all(&v11).unwrap();
        fs::write(v11.join("app.asar"), b"partial-no-exe").unwrap();

        // Completely empty 1.0.12 without any ASAR must also be ignored!
        fs::create_dir_all(base.join("app-1.0.12").join("resources")).unwrap();

        // Prerelease 1.0.10-beta.1 must rank lower than stable 1.0.10!
        let v10_beta = base.join("app-1.0.10-beta.1").join("resources");
        fs::create_dir_all(&v10_beta).unwrap();
        fs::write(v10_beta.join("app.asar"), b"beta").unwrap();

        let detected = detect_claude_in_base_dir(&base, false, None, false, vec![]).unwrap();
        assert!(detected.detected);
        assert_eq!(
            detected.install_root.as_deref(),
            Some(v10_root.to_string_lossy().as_ref())
        );
        assert!(detected.app_asar_path.is_some());
        assert!(detected.frontend_asar_path.is_some());
        assert!(detected.exe_path.is_some());

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn registered_store_roots_detect_claude_developer_msix_with_numeric_version_sort() {
        let base = std::env::temp_dir().join(format!(
            "cca-claude-msix-detect-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);

        let older = base.join("Claude_18.900.1.0_x64__pzs8sxrjxfjjc");
        fs::create_dir_all(older.join("app").join("resources")).unwrap();
        fs::write(older.join("app").join("resources").join("app.asar"), b"old").unwrap();
        fs::write(older.join("app").join("Claude.exe"), b"exe").unwrap();

        let newer = base.join("Claude_18.35363.2.0_x64__pzs8sxrjxfjjc");
        fs::create_dir_all(newer.join("app").join("resources")).unwrap();
        fs::write(newer.join("app").join("resources").join("app.asar"), b"new").unwrap();
        fs::write(
            newer.join("app").join("resources").join("ion-dist.asar"),
            b"ion",
        )
        .unwrap();
        fs::write(newer.join("app").join("Claude.exe"), b"exe").unwrap();

        assert_eq!(
            parse_msix_version_tuple("Claude_18.35363.2.0_x64__pzs8sxrjxfjjc"),
            vec![18, 35363, 2, 0]
        );
        assert!(
            parse_msix_version_tuple("Claude_18.35363.2.0_x64__pzs8sxrjxfjjc")
                > parse_msix_version_tuple("Claude_18.900.1.0_x64__pzs8sxrjxfjjc")
        );

        let detected =
            detect_claude_installation_with_registered_store_roots(&[older, newer.clone()]);
        assert!(detected.detected);
        // Only assert MSIX selection when host has no native Squirrel install taking precedence.
        if detected.install_kind == "msix-store" {
            assert!(detected
                .install_root
                .as_deref()
                .is_some_and(|r| r.contains("18.35363.2.0")));
            assert!(detected.app_asar_path.is_some());
            assert!(detected.exe_path.is_some());
        }

        let _ = fs::remove_dir_all(&base);
    }
}
