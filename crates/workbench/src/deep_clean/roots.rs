//! Cross-platform filesystem residual trace discovery for Claude, Codex, and Antigravity.
//!
//! Strictly read-only discovery:
//! - Derives every candidate exclusively from fixed OS user-profile roots (`HostDirs`).
//! - Never follows symlinks or Windows reparse points when measuring sizes or walking entries.
//! - Bounds recursive size measurement (`MAX_MEASURE_ENTRIES`) so preview stays responsive.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use fs_guard::is_symlink_or_reparse;
use i18n_pack::TargetApp;

use super::{DeepCleanCategory, DeepCleanItemKind, DeepCleanProtectedSummary, DeepCleanSelection};

const MAX_MEASURE_ENTRIES: usize = 25_000;
const MAX_JSON_INSPECT_BYTES: u64 = 16 * 1024 * 1024;

/// Top-level OAuth / account identity keys scrubbed surgically from `~/.claude.json` and
/// Claude Desktop `config.json` when resetting login state while preserving MCP & projects.
pub const CLAUDE_ACCOUNT_SCRUB_KEYS: &[&str] = &[
    "oauthAccount",
    "accountUuid",
    "oauth:tokenCache",
    "oauth:tokenCacheV2",
    "lastKnownAccountUuid",
];

pub(crate) fn detect_claude_json_account_keys(path: &Path) -> Vec<&'static str> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Vec::new();
    };
    if super::has_symlink_or_reparse_ancestor(path)
        || !meta.is_file()
        || meta.file_type().is_symlink()
        || is_symlink_or_reparse(path).unwrap_or(true)
        || meta.len() > MAX_JSON_INSPECT_BYTES
    {
        return Vec::new();
    }
    let Ok(raw) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(&raw)
    else {
        return Vec::new();
    };
    CLAUDE_ACCOUNT_SCRUB_KEYS
        .iter()
        .copied()
        .filter(|key| map.contains_key(*key))
        .collect()
}

#[derive(Debug, Clone)]
pub struct HostDirs {
    /// Repeat platform discovery after an interactive OS uninstall. A caller
    /// supplying an isolated directory set must never scan the real machine.
    pub(super) from_system: bool,
    pub home_dir: Option<PathBuf>,
    pub roaming_app_data: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub desktop_dir: Option<PathBuf>,
    pub start_menu_programs: Option<PathBuf>,
    pub macos_library: Option<PathBuf>,
    pub applications_dirs: Vec<PathBuf>,
    pub shared_state_base: PathBuf,
    pub managed_install_roots: Vec<PathBuf>,
    pub detected_install_roots: Vec<PathBuf>,
    pub l2_state_dirs: Vec<PathBuf>,
    /// Exclusion only. Never infer a new deletion target from a custom profile or another app.
    pub protected_roots: Vec<PathBuf>,
}

impl HostDirs {
    pub(super) fn is_macos(&self) -> bool {
        self.macos_library.is_some() || !self.applications_dirs.is_empty()
    }

    pub fn from_system(
        shared_state_base: PathBuf,
        managed_install_roots: Vec<PathBuf>,
        detected_install_roots: Vec<PathBuf>,
        l2_state_dirs: Vec<PathBuf>,
    ) -> Self {
        let user_dirs = directories::UserDirs::new();
        let base_dirs = directories::BaseDirs::new();
        let home_dir = user_dirs.as_ref().map(|u| u.home_dir().to_path_buf());
        let desktop_dir = user_dirs
            .as_ref()
            .and_then(|u| u.desktop_dir().map(Path::to_path_buf))
            .or_else(|| home_dir.as_ref().map(|h| h.join("Desktop")));

        #[cfg(windows)]
        let roaming_app_data = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| base_dirs.as_ref().map(|b| b.data_dir().to_path_buf()));
        #[cfg(not(windows))]
        let roaming_app_data = base_dirs.as_ref().map(|b| b.config_dir().to_path_buf());

        #[cfg(windows)]
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| base_dirs.as_ref().map(|b| b.data_local_dir().to_path_buf()));
        #[cfg(not(windows))]
        let local_app_data = base_dirs.as_ref().map(|b| b.data_local_dir().to_path_buf());

        let start_menu_programs = roaming_app_data.as_ref().map(|r| {
            r.join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        });

        let macos_library = {
            #[cfg(target_os = "macos")]
            {
                home_dir.as_ref().map(|h| h.join("Library"))
            }
            #[cfg(not(target_os = "macos"))]
            {
                None
            }
        };

        #[allow(unused_mut)]
        let mut applications_dirs = Vec::new();
        #[cfg(target_os = "macos")]
        {
            applications_dirs.push(PathBuf::from("/Applications"));
            if let Some(ref home) = home_dir {
                applications_dirs.push(home.join("Applications"));
            }
        }

        Self {
            from_system: true,
            home_dir,
            roaming_app_data,
            local_app_data,
            desktop_dir,
            start_menu_programs,
            macos_library,
            applications_dirs,
            shared_state_base,
            managed_install_roots,
            detected_install_roots,
            l2_state_dirs,
            protected_roots: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiscoveredFsCandidate {
    pub category: DeepCleanCategory,
    pub kind: DeepCleanItemKind,
    pub path: PathBuf,
    pub label: String,
    pub detail: String,
    pub bytes: u64,
    pub uninstaller_args: Vec<String>,
    pub body_group: Option<String>,
}

fn strip_verbatim_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(v) = raw.strip_prefix(r"\\?\") {
        v.to_string()
    } else {
        raw.into_owned()
    }
}

pub(crate) fn portable_body_group_id(path: &Path) -> String {
    let norm = strip_verbatim_prefix(path)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    format!("portable:{norm}")
}

fn path_dedup_key(path: &Path) -> String {
    let raw = strip_verbatim_prefix(path).replace('\\', "/");
    #[cfg(windows)]
    {
        raw.trim_end_matches('/').to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.trim_end_matches('/').to_string()
    }
}

pub(crate) fn measure_path_bytes_bounded(path: &Path) -> u64 {
    fn walk(p: &Path, remaining: &mut usize) -> u64 {
        if *remaining == 0 {
            return 0;
        }
        let Ok(meta) = fs::symlink_metadata(p) else {
            return 0;
        };
        if meta.file_type().is_symlink() || is_symlink_or_reparse(p).unwrap_or(true) {
            return 0;
        }
        *remaining = remaining.saturating_sub(1);
        if meta.is_file() {
            return meta.len();
        }
        if meta.is_dir() {
            let mut total = 0u64;
            if let Ok(entries) = fs::read_dir(p) {
                for entry in entries.flatten() {
                    if *remaining == 0 {
                        break;
                    }
                    total = total.saturating_add(walk(&entry.path(), remaining));
                }
            }
            return total;
        }
        0
    }
    let mut budget = MAX_MEASURE_ENTRIES;
    walk(path, &mut budget)
}

struct Collector {
    items: Vec<DiscoveredFsCandidate>,
    seen: HashSet<String>,
}

impl Collector {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            seen: HashSet::new(),
        }
    }

    fn push_existing(
        &mut self,
        category: DeepCleanCategory,
        kind_override: Option<DeepCleanItemKind>,
        path: PathBuf,
        label: impl Into<String>,
        detail: impl Into<String>,
        uninstaller_args: Vec<String>,
    ) {
        self.push_existing_grouped(
            category,
            kind_override,
            path,
            label,
            detail,
            uninstaller_args,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn push_existing_grouped(
        &mut self,
        category: DeepCleanCategory,
        kind_override: Option<DeepCleanItemKind>,
        path: PathBuf,
        label: impl Into<String>,
        detail: impl Into<String>,
        uninstaller_args: Vec<String>,
        body_group: Option<String>,
    ) {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            return;
        };
        if !path.is_absolute()
            || path.to_str().is_none()
            || path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            || super::has_symlink_or_reparse_ancestor(&path)
            || meta.file_type().is_symlink()
            || is_symlink_or_reparse(&path).unwrap_or(true)
            || (kind_override.is_some() && !meta.is_file())
        {
            return;
        }
        let kind = match kind_override {
            Some(k) => k,
            None if meta.is_dir() => DeepCleanItemKind::Directory,
            None if meta.is_file() => DeepCleanItemKind::File,
            None => return,
        };
        let dedup = format!("{:?}::{}", kind, path_dedup_key(&path));
        if !self.seen.insert(dedup) {
            return;
        }
        let bytes = if matches!(
            kind,
            DeepCleanItemKind::NativeUninstaller | DeepCleanItemKind::JsonAccountScrub
        ) {
            0
        } else {
            measure_path_bytes_bounded(&path)
        };
        self.items.push(DiscoveredFsCandidate {
            category,
            kind,
            path,
            label: label.into(),
            detail: detail.into(),
            bytes,
            uninstaller_args,
            body_group,
        });
    }

    fn push_named_children(
        &mut self,
        base: &Path,
        category: DeepCleanCategory,
        names: &[(&str, &str)],
        prefix_label: &str,
    ) {
        if !base.is_dir() || is_symlink_or_reparse(base).unwrap_or(true) {
            return;
        }
        for (name, desc) in names {
            let candidate = base.join(name);
            if candidate.exists() {
                self.push_existing(
                    category,
                    None,
                    candidate,
                    format!("{prefix_label} / {name}"),
                    *desc,
                    Vec::new(),
                );
            }
        }
    }
}

#[test]
fn msix_matches_exact_package_and_thirteen_alphanumeric_publisher_characters() {
    let base = tempfile::tempdir().unwrap();
    let packages = base.path().join("Packages");
    let approved = [
        "Claude_aBC1234567890",
        "Anthropic.Claude_bBC1234567890",
        "OpenAI.Codex_cBC1234567890",
    ];
    for name in approved.into_iter().chain([
        "claude_other_aBC1234567890",
        "Claude_aBC123456789",
        "claude_aBC12345678901",
        "Claude_aBC123456789-",
        "OpenAI.Codex_unrelated_x",
        "OpenAI.CodexPrimaryRuntime_aBC1234567890",
    ]) {
        fs::create_dir_all(packages.join(name)).unwrap();
    }
    let mut expected = approved.map(|name| packages.join(name));
    expected.sort();
    assert_eq!(
        matching_msix_package_dirs(
            base.path(),
            &["claude_", "anthropic.claude_", "openai.codex_"]
        ),
        expected
    );
}

fn matching_msix_package_dirs(local_app_data: &Path, prefixes: &[&str]) -> Vec<PathBuf> {
    let packages = local_app_data.join("Packages");
    if !packages.is_dir() || is_symlink_or_reparse(&packages).unwrap_or(true) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(&packages) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || is_symlink_or_reparse(&path).unwrap_or(true) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if prefixes.iter().any(|prefix| {
                lower.strip_prefix(prefix).is_some_and(|publisher| {
                    publisher.len() == 13 && publisher.bytes().all(|b| b.is_ascii_alphanumeric())
                })
            }) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Exclusions shared with managed uninstall. A registration alone never authorizes
/// recursive removal of a profile (including a different client's profile).
pub(crate) fn profile_roots(dirs: &HostDirs) -> Vec<PathBuf> {
    let mut profiles = Vec::new();
    if let Some(home) = &dirs.home_dir {
        profiles.extend(
            [
                ".codex",
                ".claude",
                ".claude.json",
                ".gemini",
                ".antigravity",
            ]
            .map(|name| home.join(name)),
        );
    }
    let support = dirs
        .macos_library
        .as_ref()
        .map(|p| p.join("Application Support"));
    for base in dirs
        .roaming_app_data
        .iter()
        .chain(&dirs.local_app_data)
        .chain(&support)
    {
        profiles.extend(
            [
                "Codex",
                "Claude",
                "Claude-3p",
                "Claude-Data",
                "Antigravity",
                "Antigravity IDE",
            ]
            .map(|name| base.join(name)),
        );
    }
    if let Some(local) = &dirs.local_app_data {
        profiles.push(local.join("Packages"));
    }
    profiles
}

const ELECTRON_CACHE_SUBDIRS: &[(&str, &str)] = &[
    ("Cache", "Electron HTTP 缓存目录"),
    ("Code Cache", "V8/JS 编译代码缓存"),
    ("GPUCache", "Chromium GPU 着色器缓存"),
    ("GPUPersistentCache", "GPU 持久化缓存"),
    ("DawnGraphiteCache", "Dawn Graphite 渲染缓存"),
    ("DawnWebGPUCache", "Dawn WebGPU 渲染缓存"),
    ("GrShaderCache", "Skia 着色器缓存"),
    ("Crashpad", "崩溃转储缓存目录"),
    ("logs", "客户端运行日志目录"),
];

// Browser databases, offline stores and their Local State encryption envelope can
// contain messages, drafts or attachments. They belong to the full L4 profile.
const ELECTRON_SESSION_ENTRIES: &[(&str, &str)] = &[
    (
        "Network",
        "Chromium 网络与 Cookies 数据库目录（清空后将退出登录）",
    ),
    ("Cookies", "本地登录 Cookie 数据库（清空后将退出登录）"),
    ("Cookies-journal", "Cookie 数据库日志"),
    ("Trust Tokens", "浏览器信任令牌存储"),
    ("DIPS", "站点跟踪保护数据库"),
    ("DIPS-wal", "DIPS 数据库 WAL 日志"),
];

fn collect_claude(dirs: &HostDirs, out: &mut Collector) {
    // L1: Managed portable roots + Squirrel / user-scope dirs + Claude Code native CLI
    for root in &dirs.managed_install_roots {
        out.push_existing_grouped(
            DeepCleanCategory::L1AppBody,
            None,
            root.clone(),
            "Claude 便携副本目录",
            "由本工具创建或纳管的 Claude Desktop 便携副本目录",
            Vec::new(),
            Some(portable_body_group_id(root)),
        );
    }

    if let Some(ref local) = dirs.local_app_data {
        let squirrel = local.join("AnthropicClaude");
        let update_exe = squirrel.join("Update.exe");
        if update_exe.is_file() {
            out.push_existing_grouped(
                DeepCleanCategory::L1AppBody,
                Some(DeepCleanItemKind::NativeUninstaller),
                update_exe,
                "Claude 官网安装版卸载器（Squirrel Update.exe）",
                "执行官方 Update.exe --uninstall -s 卸载官网安装版桌面端",
                vec!["--uninstall".into(), "-s".into()],
                Some("official".into()),
            );
        }
        out.push_existing_grouped(
            DeepCleanCategory::L1AppBody,
            None,
            squirrel,
            "AnthropicClaude 官网安装版目录",
            "Windows 官网安装版 Claude Desktop 主目录及残留更新包",
            Vec::new(),
            Some("official".into()),
        );
        for user_prog in ["Claude", "claude-desktop"] {
            out.push_existing_grouped(
                DeepCleanCategory::L1AppBody,
                None,
                local.join("Programs").join(user_prog),
                format!("Programs\\{user_prog} 安装目录"),
                "用户级 Claude Desktop 程序目录",
                Vec::new(),
                Some("official".into()),
            );
        }

        // L3: LocalAppData logs & updater cache
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            local.join("Claude").join("logs"),
            "LocalAppData\\Claude\\logs",
            "Claude Desktop 本地运行日志",
            Vec::new(),
        );
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            local.join("claude-desktop-updater"),
            "claude-desktop-updater 更新缓存",
            "自动更新下载缓存目录",
            Vec::new(),
        );

        // Claude-Data directory (%LOCALAPPDATA%\Claude-Data -> ant-did & ant-device-registry.json)
        let claude_data = local.join("Claude-Data");
        if claude_data.is_dir() && !is_symlink_or_reparse(&claude_data).unwrap_or(true) {
            out.push_named_children(
                &claude_data,
                DeepCleanCategory::L3SessionAndTraces,
                &[
                    ("ant-did", "Claude Desktop 本地软设备/安装标识文件"),
                    (
                        "ant-device-registry.json",
                        "Claude Desktop 本地设备登记记录文件",
                    ),
                ],
                "LocalAppData\\Claude-Data",
            );
            out.push_existing(
                DeepCleanCategory::L4UserData,
                None,
                claude_data,
                "LocalAppData\\Claude-Data 完整目录",
                "Claude Desktop 辅助数据目录（完整移除仅在勾选 L4 时执行）",
                Vec::new(),
            );
        }

        // Windows MSIX Virtualized Packages (Claude_pzs8sxrjxfjjc etc.)
        for pkg in matching_msix_package_dirs(local, &["claude_", "anthropic.claude_"]) {
            let pkg_name = pkg
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Claude_MSIX");
            out.push_existing(
                DeepCleanCategory::L3CachesAndVm,
                None,
                pkg.join("TempState"),
                format!("MSIX TempState（{pkg_name}）"),
                "微软商店版 Claude 临时缓存目录",
                Vec::new(),
            );
            let roaming_root = pkg.join("LocalCache").join("Roaming");
            if roaming_root.is_dir() && !is_symlink_or_reparse(&roaming_root).unwrap_or(true) {
                if let Ok(entries) = fs::read_dir(&roaming_root) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if let Some(name) =
                            p.file_name().and_then(|n| n.to_str()).map(str::to_owned)
                        {
                            if name.starts_with(".user-data-ids") {
                                out.push_existing(
                                    DeepCleanCategory::L3SessionAndTraces,
                                    None,
                                    p,
                                    format!("MSIX 用户标识文件（{name}）"),
                                    "Windows 商店版 Claude 写入的本地用户/设备追踪标识文件",
                                    Vec::new(),
                                );
                            }
                        }
                    }
                }
            }
            // Secondary ant-did / ant-device-registry.json inside MSIX LocalCache & LocalState
            for (rel_base, base_label) in [
                (
                    pkg.join("LocalCache"),
                    format!("MSIX LocalCache（{pkg_name}）"),
                ),
                (
                    pkg.join("LocalCache").join("Local").join("Claude-Data"),
                    format!("MSIX Local\\Claude-Data（{pkg_name}）"),
                ),
                (
                    pkg.join("LocalState"),
                    format!("MSIX LocalState（{pkg_name}）"),
                ),
            ] {
                out.push_named_children(
                    &rel_base,
                    DeepCleanCategory::L3SessionAndTraces,
                    &[
                        ("ant-did", "MSIX 虚拟化容器内的第二安装标识（ant-did）"),
                        (
                            "ant-device-registry.json",
                            "MSIX 虚拟化容器内的本地设备登记记录",
                        ),
                    ],
                    &base_label,
                );
            }
            let virtual_claude = roaming_root.join("Claude");
            collect_claude_profile_dir(&virtual_claude, "MSIX Roaming\\Claude", out);
        }
    }

    // Standard Roaming profile dirs (%APPDATA%\Claude, %APPDATA%\Claude-3p, ~/.config/Claude)
    if let Some(ref roaming) = dirs.roaming_app_data {
        collect_claude_profile_dir(&roaming.join("Claude"), "AppData\\Claude", out);
        collect_claude_profile_dir(&roaming.join("Claude-3p"), "AppData\\Claude-3p", out);
    }

    // macOS .app & Library paths
    if let Some(ref lib) = dirs.macos_library {
        for profile in ["Claude", "Claude-3p"] {
            collect_claude_profile_dir(
                &lib.join("Application Support").join(profile),
                &format!("Library/Application Support/{profile}"),
                out,
            );
        }
        let mac_claude_data = lib.join("Application Support").join("Claude-Data");
        out.push_named_children(
            &mac_claude_data,
            DeepCleanCategory::L3SessionAndTraces,
            &[
                ("ant-did", "macOS Claude 本地软设备/安装标识文件"),
                (
                    "ant-device-registry.json",
                    "macOS Claude 本地设备登记记录文件",
                ),
            ],
            "Library/Application Support/Claude-Data",
        );
        for cache_name in [
            "com.anthropic.claudefordesktop",
            "com.anthropic.claudefordesktop.ShipIt",
            "com.anthropic.claude-desktop",
            "com.anthropic.claude-desktop.ShipIt",
        ] {
            out.push_existing(
                DeepCleanCategory::L3CachesAndVm,
                None,
                lib.join("Caches").join(cache_name),
                format!("Caches/{cache_name}"),
                "macOS Claude 缓存目录",
                Vec::new(),
            );
        }
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            lib.join("Logs").join("Claude"),
            "Logs/Claude",
            "macOS Claude 运行日志",
            Vec::new(),
        );
        for saved in [
            "com.anthropic.claudefordesktop.savedState",
            "com.anthropic.claude-desktop.savedState",
        ] {
            out.push_existing(
                DeepCleanCategory::L3CachesAndVm,
                None,
                lib.join("Saved Application State").join(saved),
                format!("Saved Application State/{saved}"),
                "macOS 应用窗口恢复状态",
                Vec::new(),
            );
        }
        for http_store in [
            "com.anthropic.claudefordesktop",
            "com.anthropic.claude-desktop",
        ] {
            out.push_existing(
                DeepCleanCategory::L3SessionAndTraces,
                None,
                lib.join("HTTPStorages").join(http_store),
                format!("HTTPStorages/{http_store}"),
                "macOS HTTP Cookie 与存储状态",
                Vec::new(),
            );
        }
        for plist in [
            "com.anthropic.claudefordesktop.plist",
            "com.anthropic.claude-desktop.plist",
        ] {
            out.push_existing(
                DeepCleanCategory::L3SessionAndTraces,
                None,
                lib.join("Preferences").join(plist),
                format!("Preferences/{plist}"),
                "macOS 应用偏好与标识 plist",
                Vec::new(),
            );
        }
    }

    // Claude Code CLI & Home traces (~/.claude, ~/.claude.json, ~/.local/...)
    if let Some(ref home) = dirs.home_dir {
        let dot_claude = home.join(".claude");
        if dot_claude.is_dir() && !is_symlink_or_reparse(&dot_claude).unwrap_or(true) {
            out.push_named_children(
                &dot_claude,
                DeepCleanCategory::L3CachesAndVm,
                &[
                    ("telemetry", "Claude Code 遥测缓存目录"),
                    ("debug", "Claude Code 调试日志目录"),
                    ("cache", "Claude Code 本地缓存目录"),
                    ("statsig", "Claude Code 特性开关本地缓存"),
                    ("shell-snapshots", "Shell 环境快照缓存"),
                ],
                "~/.claude",
            );
            out.push_named_children(
                &dot_claude,
                DeepCleanCategory::L3SessionAndTraces,
                &[
                    (".credentials.json", "Claude Code 本地 OAuth 登录凭据文件"),
                    (".last-cleanup", "Claude Code 本地状态标记文件"),
                ],
                "~/.claude",
            );
            out.push_existing(
                DeepCleanCategory::L4UserData,
                None,
                dot_claude,
                "~/.claude 完整目录（配置、插件、Skills 与会话）",
                "包含 settings.json、projects、sessions、plugins 与 skills；默认保全",
                Vec::new(),
            );
        }
        let claude_json = home.join(".claude.json");
        let claude_json_keys = detect_claude_json_account_keys(&claude_json);
        if !claude_json_keys.is_empty() {
            out.push_existing(
                DeepCleanCategory::L3SessionAndTraces,
                Some(DeepCleanItemKind::JsonAccountScrub),
                claude_json.clone(),
                "~/.claude.json 登录字段窄范围清理（保留 MCP 与项目配置）",
                format!(
                    "仅移除顶层字段：{}；清理前自动创建 SHA-256 校验备份，完整保留 mcpServers、projects 与其余字段",
                    claude_json_keys.join("、")
                ),
                Vec::new(),
            );
        }
        out.push_existing(
            DeepCleanCategory::L4UserData,
            None,
            claude_json,
            "~/.claude.json 全局状态与 MCP 配置",
            "包含 Claude Code 账号、项目信任与全局配置；默认保全",
            Vec::new(),
        );
        if let Ok(entries) = fs::read_dir(home) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Some(name) = p.file_name().and_then(|n| n.to_str()).map(str::to_owned) {
                    if name.starts_with(".claude.json.backup") {
                        let backup_keys = detect_claude_json_account_keys(&p);
                        if !backup_keys.is_empty() {
                            out.push_existing(
                                DeepCleanCategory::L3SessionAndTraces,
                                Some(DeepCleanItemKind::JsonAccountScrub),
                                p.clone(),
                                format!("~/{name} 登录字段窄范围清理"),
                                format!(
                                    "仅移除备份中的顶层登录字段（{}），保留其余项目与配置字段",
                                    backup_keys.join("、")
                                ),
                                Vec::new(),
                            );
                        }
                        out.push_existing(
                            DeepCleanCategory::L4UserData,
                            None,
                            p,
                            format!("~/{name}"),
                            "Claude Code 全局配置自动备份文件",
                            Vec::new(),
                        );
                    }
                }
            }
        }
        // Native Claude Code CLI binaries & XDG caches
        for bin_name in ["claude.exe", "claude"] {
            out.push_existing_grouped(
                DeepCleanCategory::L1AppBody,
                None,
                home.join(".local").join("bin").join(bin_name),
                format!("~/.local/bin/{bin_name}"),
                "原生安装的 Claude Code CLI 可执行文件",
                Vec::new(),
                Some("cli".into()),
            );
        }
        out.push_existing_grouped(
            DeepCleanCategory::L1AppBody,
            None,
            home.join(".local").join("share").join("claude"),
            "~/.local/share/claude",
            "原生安装的 Claude Code 运行文件目录",
            Vec::new(),
            Some("cli".into()),
        );
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            home.join(".cache").join("claude"),
            "~/.cache/claude",
            "Claude Code 本地缓存目录",
            Vec::new(),
        );
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            home.join(".local").join("state").join("claude"),
            "~/.local/state/claude",
            "Claude Code 运行状态与锁文件目录",
            Vec::new(),
        );
    }

    // Shortcuts (Desktop & Start Menu)
    if let Some(ref desktop) = dirs.desktop_dir {
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            Some(DeepCleanItemKind::Shortcut),
            desktop.join("Claude.lnk"),
            "桌面快捷方式：Claude.lnk",
            "残余桌面快捷方式",
            Vec::new(),
        );
    }
    if let Some(ref start_menu) = dirs.start_menu_programs {
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            Some(DeepCleanItemKind::Shortcut),
            start_menu.join("Claude.lnk"),
            "开始菜单快捷方式：Claude.lnk",
            "残余开始菜单快捷方式",
            Vec::new(),
        );
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            Some(DeepCleanItemKind::Shortcut),
            start_menu.join("Anthropic"),
            "开始菜单目录：Anthropic",
            "残余开始菜单文件夹",
            Vec::new(),
        );
    }
}

fn collect_claude_profile_dir(profile_dir: &Path, prefix: &str, out: &mut Collector) {
    if !profile_dir.is_dir() || is_symlink_or_reparse(profile_dir).unwrap_or(true) {
        return;
    }
    // High-impact Cowork / Claude Code VM bundles (often 2–15 GB!) & caches
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3CachesAndVm,
        &[
            (
                "vm_bundles",
                "Cowork 本地 Linux 虚拟机镜像（常占 2–15 GB，官方卸载常遗留）",
            ),
            ("claude-code-vm", "Claude Desktop 内置 VM 缓存与镜像目录"),
            ("LevelCache", "Claude 文件索引 LevelDB 缓存目录"),
            ("Sentry", "Sentry 崩溃上报缓存"),
            ("sentry", "Sentry 崩溃上报缓存"),
            ("statsig", "特性开关本地缓存"),
        ],
        prefix,
    );
    if let Ok(entries) = fs::read_dir(profile_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str()).map(str::to_owned) {
                if name.starts_with("config.json.corrupt-") && p.is_file() {
                    out.push_existing(
                        DeepCleanCategory::L3CachesAndVm,
                        None,
                        p,
                        format!("{prefix} / {name}"),
                        "客户端崩溃重命名的损坏配置残留文件",
                        Vec::new(),
                    );
                }
            }
        }
    }
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3CachesAndVm,
        ELECTRON_CACHE_SUBDIRS,
        prefix,
    );
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3SessionAndTraces,
        ELECTRON_SESSION_ENTRIES,
        prefix,
    );
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3SessionAndTraces,
        &[
            ("ant-did", "Claude Desktop 本地安装/设备标识文件"),
            (
                "ant-device-registry.json",
                "Claude Desktop 本地设备登记记录",
            ),
            (
                "config.json.journal",
                "桌面配置日志（未清理可能在重启后恢复旧登录态）",
            ),
        ],
        prefix,
    );
    let desktop_cfg = profile_dir.join("config.json");
    let desktop_keys = detect_claude_json_account_keys(&desktop_cfg);
    if !desktop_keys.is_empty() {
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            Some(DeepCleanItemKind::JsonAccountScrub),
            desktop_cfg,
            format!("{prefix} / config.json 登录字段窄范围清理"),
            format!(
                "仅移除桌面配置顶层登录字段（{}），先创建 SHA-256 备份，保留窗口与常规设置",
                desktop_keys.join("、")
            ),
            Vec::new(),
        );
    }
    out.push_existing(
        DeepCleanCategory::L4UserData,
        None,
        profile_dir.to_path_buf(),
        format!("{prefix} 完整配置目录"),
        "包含 claude_desktop_config.json（MCP 配置）与用户设置；默认保全",
        Vec::new(),
    );
}

fn collect_codex(dirs: &HostDirs, out: &mut Collector) {
    for root in &dirs.managed_install_roots {
        out.push_existing_grouped(
            DeepCleanCategory::L1AppBody,
            None,
            root.clone(),
            "Codex 便携副本目录",
            "由本工具安装或纳管的 Codex Desktop 便携副本目录",
            Vec::new(),
            Some(portable_body_group_id(root)),
        );
    }
    if let Some(ref home) = dirs.home_dir {
        let default_portable = home.join(".codex").join("zh-cn-patched");
        out.push_existing_grouped(
            DeepCleanCategory::L1AppBody,
            None,
            default_portable.clone(),
            "~/.codex/zh-cn-patched 便携副本",
            "Codex Desktop 便携副本目录",
            Vec::new(),
            Some(portable_body_group_id(&default_portable)),
        );
    }
    if let Some(ref local) = dirs.local_app_data {
        let legacy_portable = local.join("CCA-App-Manager").join("CodexPortable");
        out.push_existing_grouped(
            DeepCleanCategory::L1AppBody,
            None,
            legacy_portable.clone(),
            "CodexPortable 便携副本目录",
            "Codex Desktop 便携副本目录",
            Vec::new(),
            Some(portable_body_group_id(&legacy_portable)),
        );
        for pkg in matching_msix_package_dirs(local, &["openai.codex_"]) {
            let pkg_name = pkg
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("OpenAI.Codex");
            out.push_existing(
                DeepCleanCategory::L3CachesAndVm,
                None,
                pkg.join("TempState"),
                format!("MSIX TempState（{pkg_name}）"),
                "微软商店版 Codex 临时缓存目录",
                Vec::new(),
            );
            let virtual_codex = pkg.join("LocalCache").join("Roaming").join("Codex");
            collect_codex_profile_dir(&virtual_codex, "MSIX Roaming\\Codex", out);
        }
    }
    if let Some(ref roaming) = dirs.roaming_app_data {
        collect_codex_profile_dir(&roaming.join("Codex"), "AppData\\Codex", out);
    }
    if let Some(ref lib) = dirs.macos_library {
        collect_codex_profile_dir(
            &lib.join("Application Support").join("Codex"),
            "Library/Application Support/Codex",
            out,
        );
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            lib.join("Caches").join("com.openai.codex"),
            "Caches/com.openai.codex",
            "macOS Codex 缓存目录",
            Vec::new(),
        );
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            lib.join("Logs").join("com.openai.codex"),
            "Logs/com.openai.codex",
            "macOS Codex 日志目录",
            Vec::new(),
        );
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            None,
            lib.join("Preferences").join("com.openai.codex.plist"),
            "Preferences/com.openai.codex.plist",
            "macOS Codex 偏好与标识 plist",
            Vec::new(),
        );
    }

    if let Some(ref home) = dirs.home_dir {
        let dot_codex = home.join(".codex");
        if dot_codex.is_dir() && !is_symlink_or_reparse(&dot_codex).unwrap_or(true) {
            out.push_named_children(
                &dot_codex,
                DeepCleanCategory::L3CachesAndVm,
                &[
                    ("Cache", "Codex 本地缓存目录"),
                    ("tmp", "Codex 临时目录"),
                    ("logs", "Codex 日志目录"),
                    ("log", "Codex 日志目录"),
                ],
                "~/.codex",
            );
            // Orphaned `..codex-global-state.json*.tmp-*` temporary leak files commonly left behind on Windows.
            if let Ok(entries) = fs::read_dir(&dot_codex) {
                let mut tmp_files = Vec::new();
                for entry in entries.flatten() {
                    let p = entry.path();
                    if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                        if name
                            .strip_prefix("..codex-global-state.json.tmp-")
                            .is_some_and(|suffix| {
                                !suffix.is_empty()
                                    && suffix
                                        .bytes()
                                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                            })
                            && p.is_file()
                        {
                            tmp_files.push(p);
                        }
                    }
                }
                tmp_files.sort();
                for p in tmp_files {
                    let name = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("temp-file")
                        .to_string();
                    out.push_existing(
                        DeepCleanCategory::L3CachesAndVm,
                        None,
                        p,
                        format!("~/.codex/{name}"),
                        "Codex 异常遗留的全局状态临时文件（可安全删除）",
                        Vec::new(),
                    );
                }
            }
            out.push_named_children(
                &dot_codex,
                DeepCleanCategory::L3SessionAndTraces,
                &[("auth.json", "Codex 本地账号登录令牌（清理后需重新登录）")],
                "~/.codex",
            );
            out.push_existing(
                DeepCleanCategory::L4UserData,
                None,
                dot_codex,
                "~/.codex 完整目录（config.toml、会话与历史记录）",
                "包含 config.toml、sessions、state_*.sqlite 与 history.jsonl；默认保全",
                Vec::new(),
            );
        }
    }

    if let Some(ref desktop) = dirs.desktop_dir {
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            Some(DeepCleanItemKind::Shortcut),
            desktop.join("Codex.lnk"),
            "桌面快捷方式：Codex.lnk",
            "残余桌面快捷方式",
            Vec::new(),
        );
    }
    if let Some(ref start_menu) = dirs.start_menu_programs {
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            Some(DeepCleanItemKind::Shortcut),
            start_menu.join("Codex.lnk"),
            "开始菜单快捷方式：Codex.lnk",
            "残余开始菜单快捷方式",
            Vec::new(),
        );
    }
}

fn collect_codex_profile_dir(profile_dir: &Path, prefix: &str, out: &mut Collector) {
    if !profile_dir.is_dir() || is_symlink_or_reparse(profile_dir).unwrap_or(true) {
        return;
    }
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3CachesAndVm,
        ELECTRON_CACHE_SUBDIRS,
        prefix,
    );
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3SessionAndTraces,
        ELECTRON_SESSION_ENTRIES,
        prefix,
    );
    out.push_existing(
        DeepCleanCategory::L4UserData,
        None,
        profile_dir.to_path_buf(),
        format!("{prefix} 完整目录"),
        "Codex Desktop 应用状态目录；默认保全",
        Vec::new(),
    );
}

fn collect_antigravity(dirs: &HostDirs, out: &mut Collector) {
    for root in &dirs.managed_install_roots {
        out.push_existing_grouped(
            DeepCleanCategory::L1AppBody,
            None,
            root.clone(),
            "Antigravity 便携副本目录",
            "由本工具安装或纳管的 Antigravity 便携副本目录",
            Vec::new(),
            Some(portable_body_group_id(root)),
        );
    }
    // Include the legacy Programs path even for an interrupted installation.
    // Every other path comes exclusively from the platform scanner.
    let legacy = dirs
        .local_app_data
        .as_ref()
        .filter(|_| cfg!(any(windows, test)))
        .map(|local| local.join("Programs/Antigravity"));
    for root in dirs.detected_install_roots.iter().chain(legacy.iter()) {
        if dirs.is_macos()
            || dirs
                .managed_install_roots
                .iter()
                .any(|managed| path_dedup_key(managed) == path_dedup_key(root))
        {
            continue;
        }
        let group = Some(format!("native:{}", path_dedup_key(root)));
        let uninstaller = root.join("Uninstall Antigravity.exe");
        if cfg!(any(windows, test)) && uninstaller.is_file() {
            out.push_existing_grouped(
                DeepCleanCategory::L1AppBody,
                Some(DeepCleanItemKind::NativeUninstaller),
                uninstaller,
                "Antigravity 官方卸载程序（Uninstall Antigravity.exe）",
                "运行所选目录的卸载向导，确认本体离场后再清理",
                Vec::new(),
                group,
            );
        } else {
            out.push_existing_grouped(
                DeepCleanCategory::L1AppBody,
                None,
                root.clone(),
                "Antigravity 桌面应用目录",
                "按所选物理安装目录处理，系统安装包由系统包管理器卸载",
                Vec::new(),
                group,
            );
        }
    }
    if let Some(ref local) = dirs.local_app_data {
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            local.join("antigravity-updater"),
            "antigravity-updater 更新缓存与历史安装包",
            "自动更新器下载缓存（常含 170+ MB 旧版 installer.exe）",
            Vec::new(),
        );
        out.push_named_children(
            &local.join("Antigravity"),
            DeepCleanCategory::L3CachesAndVm,
            ELECTRON_CACHE_SUBDIRS,
            "LocalAppData\\Antigravity",
        );
    }

    if let Some(ref roaming) = dirs.roaming_app_data {
        collect_antigravity_profile_dir(&roaming.join("Antigravity"), "AppData\\Antigravity", out);
        collect_antigravity_profile_dir(
            &roaming.join("Antigravity IDE"),
            "AppData\\Antigravity IDE",
            out,
        );
    }

    if let Some(ref lib) = dirs.macos_library {
        collect_antigravity_profile_dir(
            &lib.join("Application Support").join("Antigravity"),
            "Library/Application Support/Antigravity",
            out,
        );
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            lib.join("Caches").join("com.google.antigravity"),
            "Caches/com.google.antigravity",
            "macOS Antigravity 缓存目录",
            Vec::new(),
        );
        out.push_existing(
            DeepCleanCategory::L3CachesAndVm,
            None,
            lib.join("Saved Application State")
                .join("com.google.antigravity.savedState"),
            "Saved Application State/com.google.antigravity.savedState",
            "macOS 窗口恢复状态",
            Vec::new(),
        );
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            None,
            lib.join("Preferences").join("com.google.antigravity.plist"),
            "Preferences/com.google.antigravity.plist",
            "macOS 偏好与标识 plist",
            Vec::new(),
        );
    }

    if let Some(ref home) = dirs.home_dir {
        let ag_gemini = home.join(".gemini").join("antigravity");
        if ag_gemini.is_dir() && !is_symlink_or_reparse(&ag_gemini).unwrap_or(true) {
            out.push_named_children(
                &ag_gemini,
                DeepCleanCategory::L3CachesAndVm,
                &[
                    ("cache", "Antigravity Agent 缓存目录"),
                    ("crashes", "崩溃日志转储目录"),
                    ("log", "Agent 运行日志目录"),
                    ("cli.log", "CLI 运行日志文件"),
                ],
                "~/.gemini/antigravity",
            );
            out.push_named_children(
                &ag_gemini,
                DeepCleanCategory::L3SessionAndTraces,
                &[("installation_id", "Antigravity 本地安装标识文件")],
                "~/.gemini/antigravity",
            );
            out.push_existing(
                DeepCleanCategory::L4UserData,
                None,
                ag_gemini,
                "~/.gemini/antigravity（对话、知识库、Brain 与 MCP）",
                "包含本地 Agent 对话记录、artifacts、knowledge 与插件数据；默认保全",
                Vec::new(),
            );
        }
        out.push_existing(
            DeepCleanCategory::L4UserData,
            None,
            home.join(".antigravity"),
            "~/.antigravity 配置目录",
            "Antigravity 用户配置目录；默认保全",
            Vec::new(),
        );
    }

    if let Some(ref desktop) = dirs.desktop_dir {
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            Some(DeepCleanItemKind::Shortcut),
            desktop.join("Antigravity.lnk"),
            "桌面快捷方式：Antigravity.lnk",
            "残余桌面快捷方式",
            Vec::new(),
        );
    }
    if let Some(ref start_menu) = dirs.start_menu_programs {
        out.push_existing(
            DeepCleanCategory::L3SessionAndTraces,
            Some(DeepCleanItemKind::Shortcut),
            start_menu.join("Antigravity.lnk"),
            "开始菜单快捷方式：Antigravity.lnk",
            "残余开始菜单快捷方式",
            Vec::new(),
        );
    }
}

fn collect_antigravity_profile_dir(profile_dir: &Path, prefix: &str, out: &mut Collector) {
    if !profile_dir.is_dir() || is_symlink_or_reparse(profile_dir).unwrap_or(true) {
        return;
    }
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3CachesAndVm,
        ELECTRON_CACHE_SUBDIRS,
        prefix,
    );
    let partitions = profile_dir.join("Partitions");
    if partitions.is_dir() && !is_symlink_or_reparse(&partitions).unwrap_or(true) {
        if let Ok(entries) = fs::read_dir(&partitions) {
            for entry in entries.flatten() {
                let part_dir = entry.path();
                if !part_dir.is_dir() || is_symlink_or_reparse(&part_dir).unwrap_or(true) {
                    continue;
                }
                if let Some(name) = part_dir.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("hub-browser-") {
                        out.push_named_children(
                            &part_dir,
                            DeepCleanCategory::L3CachesAndVm,
                            &[
                                ("Cache", "内置浏览器分区缓存"),
                                ("Code Cache", "内置浏览器代码缓存"),
                                ("GPUCache", "内置浏览器 GPU 缓存"),
                            ],
                            &format!("{prefix}/Partitions/{name}"),
                        );
                    }
                }
            }
        }
    }
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3SessionAndTraces,
        ELECTRON_SESSION_ENTRIES,
        prefix,
    );
    out.push_named_children(
        profile_dir,
        DeepCleanCategory::L3SessionAndTraces,
        &[
            (".updaterId", "Antigravity 更新器设备标识文件"),
            ("credential-user-scope", "本地用户范围登录凭据缓存目录"),
        ],
        prefix,
    );
    out.push_existing(
        DeepCleanCategory::L4UserData,
        None,
        profile_dir.to_path_buf(),
        format!("{prefix} 完整配置目录"),
        "包含 Antigravity 完整桌面配置与状态；默认保全",
        Vec::new(),
    );
}

pub fn discover_filesystem_candidates(
    app: TargetApp,
    dirs: &HostDirs,
) -> Vec<DiscoveredFsCandidate> {
    let mut out = Collector::new();
    // On macOS both data_dir and config_dir may point into Library/Application Support.
    // Windows Squirrel, MSIX, .lnk and CLI rules do not belong in that directory.
    let mac_dirs;
    let dirs = if dirs.is_macos() {
        for bundle in super::macos::bundles(app, dirs) {
            out.push_existing_grouped(
                DeepCleanCategory::L1AppBody,
                None,
                bundle.path,
                bundle.label,
                "仅移到废纸篓。失败时保留应用并停止后续清理。",
                Vec::new(),
                Some(bundle.group),
            );
        }
        mac_dirs = HostDirs {
            roaming_app_data: None,
            local_app_data: None,
            desktop_dir: None,
            start_menu_programs: None,
            managed_install_roots: Vec::new(),
            // CLI executables, their state and IDE profiles have separate ownership.
            home_dir: None,
            ..dirs.clone()
        };
        &mac_dirs
    } else {
        dirs
    };

    // L2: CCA tool state dirs associated with this app's known roots
    for state_dir in &dirs.l2_state_dirs {
        // Keep target.lock, registration, publish markers and recovery state.
        for (child, label) in [("backups", "汉化备份集"), ("tx", "已完成的事务日志")] {
            let path = state_dir.join(child);
            if path.is_dir()
                && fs::read_dir(&path).is_ok_and(|mut entries| entries.next().is_some())
            {
                out.push_existing(
                    DeepCleanCategory::L2ToolState,
                    None,
                    path,
                    label,
                    "仅清理本安装对应的工具数据，未完成事务会阻止执行",
                    Vec::new(),
                );
            }
        }
    }

    match app {
        TargetApp::Claude => collect_claude(dirs, &mut out),
        TargetApp::Codex => collect_codex(dirs, &mut out),
        TargetApp::Antigravity => collect_antigravity(dirs, &mut out),
    }

    if dirs.is_macos() && app == TargetApp::Claude {
        // Cowork disks can contain user state. Only remove them with the whole
        // desktop profile following the separate L4 confirmation.
        out.items.retain(|item| {
            !matches!(
                item.path.file_name().and_then(|s| s.to_str()),
                Some("vm_bundles" | "claude-code-vm")
            )
        });
    }

    out.items
}

fn any_path_exists(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| fs::symlink_metadata(p).is_ok())
}

/// Build an explicit "Protected Data" summary (inspired by Claude Cage & claude-local-cleanup)
/// so users can verify at a glance which personal configs, projects, skills, MCP definitions,
/// and CCA's own vault remain untouched under the active selection.
pub fn collect_protected_summaries(
    app: TargetApp,
    dirs: &HostDirs,
    selection: &DeepCleanSelection,
) -> Vec<DeepCleanProtectedSummary> {
    let mut items = vec![DeepCleanProtectedSummary {
        label: "CCA-App-Manager 本工具配置与接口凭据库".into(),
        detail: "org.cca-app-manager.* 密钥槽、镜像源配置与审计记录永久受保护，任何模式均不触碰"
            .into(),
        present: true,
    }];

    if selection.include_l4_user_data {
        return items;
    }

    match app {
        TargetApp::Claude => {
            if let Some(ref home) = dirs.home_dir {
                let dot = home.join(".claude");
                items.push(DeepCleanProtectedSummary {
                    label: "Claude Code 对话、项目与会话（~/.claude/projects、sessions、history.jsonl）"
                        .into(),
                    detail: "保留本地编程历史与会话记录".into(),
                    present: any_path_exists(&[
                        dot.join("projects"),
                        dot.join("sessions"),
                        dot.join("history.jsonl"),
                    ]),
                });
                items.push(DeepCleanProtectedSummary {
                    label:
                        "Skills、Plugins、Hooks 与设置（~/.claude/skills、plugins、settings.json）"
                            .into(),
                    detail: "保留自定义技能、插件、钩子与模型设置".into(),
                    present: any_path_exists(&[
                        dot.join("skills"),
                        dot.join("plugins"),
                        dot.join("hooks"),
                        dot.join("settings.json"),
                    ]),
                });
                items.push(DeepCleanProtectedSummary {
                    label: "全局 MCP 与项目信任（~/.claude.json）".into(),
                    detail: if selection.include_l3_session_and_traces && !dirs.is_macos() {
                        "仅窄范围移除顶层登录字段（先备份原件），完整保留 mcpServers 与项目配置"
                            .into()
                    } else {
                        "完整保留 ~/.claude.json".into()
                    },
                    present: fs::symlink_metadata(home.join(".claude.json")).is_ok(),
                });
            }
            let mut mcp_paths = Vec::new();
            if let Some(ref roaming) = dirs.roaming_app_data {
                mcp_paths.push(roaming.join("Claude").join("claude_desktop_config.json"));
            }
            if let Some(ref local) = dirs.local_app_data {
                for pkg in matching_msix_package_dirs(local, &["claude_", "anthropic.claude_"]) {
                    mcp_paths.push(
                        pkg.join("LocalCache")
                            .join("Roaming")
                            .join("Claude")
                            .join("claude_desktop_config.json"),
                    );
                }
            }
            if let Some(ref lib) = dirs.macos_library {
                mcp_paths
                    .push(lib.join("Application Support/Claude-3p/claude_desktop_config.json"));
                mcp_paths.push(
                    lib.join("Application Support")
                        .join("Claude")
                        .join("claude_desktop_config.json"),
                );
            }
            items.push(DeepCleanProtectedSummary {
                label: "Claude Desktop MCP 配置（claude_desktop_config.json）".into(),
                detail: "完整保留桌面端 MCP 服务器配置".into(),
                present: any_path_exists(&mcp_paths),
            });
        }
        TargetApp::Codex => {
            if let Some(ref home) = dirs.home_dir {
                let dot = home.join(".codex");
                items.push(DeepCleanProtectedSummary {
                    label: "Codex 配置（~/.codex/config.toml）".into(),
                    detail: "完整保留模型与接口配置".into(),
                    present: fs::symlink_metadata(dot.join("config.toml")).is_ok(),
                });
                items.push(DeepCleanProtectedSummary {
                    label: "Codex 会话与历史记录（~/.codex/sessions、history.jsonl）".into(),
                    detail: "保留全部对话与工作区会话数据".into(),
                    present: any_path_exists(&[
                        dot.join("sessions"),
                        dot.join("archived_sessions"),
                        dot.join("history.jsonl"),
                        dot.join("session_index.jsonl"),
                    ]) || connections::history::active_databases(&dot)
                        .is_ok_and(|dbs| !dbs.is_empty()),
                });
            }
        }
        TargetApp::Antigravity => {
            if let Some(ref home) = dirs.home_dir {
                let ag = home.join(".gemini").join("antigravity");
                items.push(DeepCleanProtectedSummary {
                    label: "Antigravity 对话、Brain 与知识库（~/.gemini/antigravity）".into(),
                    detail: "保留对话产物、知识库、Skills 与插件状态".into(),
                    present: any_path_exists(&[
                        ag.join("brain"),
                        ag.join("conversations"),
                        ag.join("knowledge"),
                    ]),
                });
            }
        }
    }

    items
}
