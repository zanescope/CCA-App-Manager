//! Codex Desktop 26.915+ Windows portable launch planning, bundled CLI injection,
//! PE launcher wrapper identification, and restricted protocol URL validation.
//!
//! Pure rule module (zero disk writes, zero global environment mutation):
//! - Identifies lightweight portable wrapper launchers via dedicated PE sections
//!   (`.ccalnch` / `.camlnch`) so detectors and ASAR integrity sync NEVER confuse
//!   a wrapper launcher with the real Electron executable (`Codex.exe` / `ChatGPT.exe`).
//! - Detects `codexWindowsAppContainedCore` in `app.asar`'s `package.json`: when true
//!   on Windows portable copies (no MSIX package identity), configures ONLY the child
//!   process with `CODEX_CLI_PATH=<payload>/resources/codex.exe`, removes
//!   `CODEX_WINDOWS_REGISTERED_CORE`, sets `CODEX_SPARKLE_ENABLED=false`, and sets
//!   the child working directory to `USERPROFILE` / `HOME` (never inside the managed
//!   portable directory when a user home exists).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use asar_core::{parse_asar_file, ParsedAsar};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::portable::{resolve_codex_main_exe, resolve_codex_payload_root};
use crate::{CodexError, Result};

/// Stable marker embedded in CCA's own portable launcher PE section (`.ccalnch`).
pub const PORTABLE_LAUNCHER_MARKER: &[u8] = b"CCA_PORTABLE_LAUNCHER_V1_4e7b9a21";

/// Relative-path launch descriptor filename stored at a portable installation root.
pub const PORTABLE_LAUNCH_CONFIG_NAME: &str = "cca-portable-launch.txt";

/// Dedicated PE section names reserved for portable wrapper launchers (both CCA's
/// `.ccalnch` and community `.camlnch` launchers).
const LAUNCHER_PE_SECTIONS: [&[u8; 8]; 2] = [b".ccalnch", b".camlnch"];

/// Maximum executable size inspected for embedded fallback markers (real Electron
/// binaries are 100+ MiB, whereas lightweight native wrappers are < 2 MiB).
const MAX_WRAPPER_FALLBACK_SCAN_BYTES: u64 = 2 * 1024 * 1024;

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexPortableLaunchSpec {
    pub install_root: PathBuf,
    pub payload_root: PathBuf,
    pub exe_path: PathBuf,
    pub bundled_cli_path: Option<PathBuf>,
    pub requires_bundled_cli: bool,
    pub uses_user_cli_override: bool,
    pub working_dir: PathBuf,
    pub disable_sparkle: bool,
    pub clear_registered_core_env: bool,
}

/// Inspect a PE executable header (without loading large binaries into memory) to check
/// whether it is a lightweight portable launcher wrapper rather than the real Electron GUI EXE.
pub fn is_portable_launcher_wrapper(exe_path: &Path) -> bool {
    let Ok(meta) = fs::metadata(exe_path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let Ok(mut file) = File::open(exe_path) else {
        return false;
    };
    let mut header = vec![0u8; 64 * 1024];
    let Ok(n) = file.read(&mut header) else {
        return false;
    };
    header.truncate(n);

    if has_launcher_pe_section(&header) {
        return true;
    }

    // Secondary check for tiny non-PE test fixtures or wrapper stubs containing our marker.
    if meta.len() <= MAX_WRAPPER_FALLBACK_SCAN_BYTES {
        if let Ok(full) = fs::read(exe_path) {
            if full
                .windows(PORTABLE_LAUNCHER_MARKER.len())
                .any(|w| w == PORTABLE_LAUNCHER_MARKER)
            {
                return true;
            }
        }
    }
    false
}

/// Parse DOS + PE COFF section headers in `buf` and return `true` if any section name
/// matches `.ccalnch` or `.camlnch`.
pub fn has_launcher_pe_section(buf: &[u8]) -> bool {
    if buf.len() < 0x40 || &buf[0..2] != b"MZ" {
        return false;
    }
    let pe_offset = u32::from_le_bytes([buf[0x3c], buf[0x3d], buf[0x3e], buf[0x3f]]) as usize;
    if pe_offset.checked_add(24).is_none_or(|end| end > buf.len()) {
        return false;
    }
    if &buf[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return false;
    }
    let section_count = u16::from_le_bytes([buf[pe_offset + 6], buf[pe_offset + 7]]) as usize;
    let opt_header_size = u16::from_le_bytes([buf[pe_offset + 20], buf[pe_offset + 21]]) as usize;
    let Some(table_start) = pe_offset
        .checked_add(24)
        .and_then(|v| v.checked_add(opt_header_size))
    else {
        return false;
    };
    for idx in 0..section_count {
        let Some(sec_start) = table_start.checked_add(idx * 40) else {
            break;
        };
        let Some(sec_end) = sec_start.checked_add(8) else {
            break;
        };
        if sec_end > buf.len() {
            break;
        }
        let name = &buf[sec_start..sec_end];
        if LAUNCHER_PE_SECTIONS
            .iter()
            .any(|expected| name == expected.as_slice())
        {
            return true;
        }
    }
    false
}

/// Read `codexWindowsAppContainedCore` from a parsed `app.asar`'s `package.json`.
pub fn detect_app_contained_core_in_parsed(parsed: &ParsedAsar) -> bool {
    let Ok(raw) = parsed.read_entry_utf8("package.json") else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    match json.get("codexWindowsAppContainedCore") {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
        }
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        _ => false,
    }
}

/// Inspect `app.asar` on disk for the `codexWindowsAppContainedCore` bootstrap flag.
pub fn detect_app_contained_core(asar_path: &Path) -> Result<bool> {
    let parsed = parse_asar_file(asar_path)?;
    Ok(detect_app_contained_core_in_parsed(&parsed))
}

/// Locate the bundled Codex CLI binary inside `payload_root` (modern `resources/codex.exe`
/// first, then legacy `resources/bin/codex.exe`, plus Unix equivalents).
pub fn find_bundled_codex_cli(payload_root: &Path) -> Option<PathBuf> {
    let candidates = [
        payload_root.join("resources").join("codex.exe"),
        payload_root.join("resources").join("bin").join("codex.exe"),
        payload_root.join("resources").join("codex"),
        payload_root.join("resources").join("bin").join("codex"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// Choose the child process working directory: prefer `USERPROFILE`, then `HOME`, and
/// fall back to `fallback` (the payload directory) only if neither exists as a directory.
/// This keeps Codex's default file dialogs and new projects outside the managed install folder.
pub fn resolve_portable_working_dir(
    user_profile: Option<&OsStr>,
    home: Option<&OsStr>,
    fallback: &Path,
) -> PathBuf {
    for raw in [user_profile, home].into_iter().flatten() {
        if raw.to_string_lossy().trim().is_empty() {
            continue;
        }
        let candidate = PathBuf::from(raw);
        if candidate.is_dir() {
            return candidate;
        }
    }
    fallback.to_path_buf()
}

fn has_non_empty_env_override(val: Option<&OsStr>) -> bool {
    val.is_some_and(|v| !v.to_string_lossy().trim().is_empty())
}

fn is_symlink_or_reparse(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                meta.file_attributes() & 0x400 != 0
            }
            #[cfg(not(windows))]
            {
                meta.file_type().is_symlink()
            }
        }
        Err(_) => false,
    }
}

fn ensure_contained_non_link(root: &Path, target: &Path, label: &str) -> Result<PathBuf> {
    if is_symlink_or_reparse(target) {
        return Err(CodexError::InvalidPortableDestination(format!(
            "便携启动拒绝通过符号链接或重解析点访问{label}: {}",
            target.display()
        )));
    }
    for ancestor in target.ancestors().take_while(|p| p.starts_with(root)) {
        if is_symlink_or_reparse(ancestor) {
            return Err(CodexError::InvalidPortableDestination(format!(
                "便携启动路径中包含符号链接或重解析点（{label}）: {}",
                ancestor.display()
            )));
        }
    }
    let canonical = target.canonicalize()?;
    if !canonical.starts_with(root) {
        return Err(CodexError::InvalidPortableDestination(format!(
            "{label} 实际路径越出已授权的便携安装目录: {}",
            canonical.display()
        )));
    }
    Ok(canonical)
}

/// Build a read-only launch specification for a portable Codex installation without mutating
/// disk or process-global environment variables. Strictly verifies that the payload directory,
/// GUI executable, `app.asar`, and bundled CLI contain no symlinks/reparse points and stay
/// contained inside `install_root`.
pub fn plan_codex_portable_launch(
    install_root: &Path,
    user_cli_override: Option<&OsStr>,
    user_profile: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<CodexPortableLaunchSpec> {
    if is_symlink_or_reparse(install_root) {
        return Err(CodexError::InvalidPortableDestination(format!(
            "拒绝启动符号链接或重解析点安装目录: {}",
            install_root.display()
        )));
    }
    let canonical_root = install_root.canonicalize()?;
    let raw_payload = resolve_codex_payload_root(&canonical_root)?;
    let payload_root = ensure_contained_non_link(&canonical_root, &raw_payload, "应用负载目录")?;
    let raw_exe = resolve_codex_main_exe(&canonical_root, &payload_root).ok_or_else(|| {
        CodexError::InvalidPortableDestination(format!(
            "便携目录 {} 中未找到有效的 Codex/ChatGPT 主程序（已跳过启动器包装文件）。",
            payload_root.display()
        ))
    })?;
    let exe_path = ensure_contained_non_link(&canonical_root, &raw_exe, "主程序文件")?;
    let raw_asar = payload_root.join("resources").join("app.asar");
    let asar_path = ensure_contained_non_link(&canonical_root, &raw_asar, "app.asar")?;
    let requires_bundled_cli = detect_app_contained_core(&asar_path)?;
    let bundled_cli_path = match find_bundled_codex_cli(&payload_root) {
        Some(cli) => Some(ensure_contained_non_link(
            &canonical_root,
            &cli,
            "随包 Codex CLI",
        )?),
        None => None,
    };
    let uses_user_cli_override = has_non_empty_env_override(user_cli_override);

    if requires_bundled_cli && !uses_user_cli_override && bundled_cli_path.is_none() {
        return Err(CodexError::InvalidPortableDestination(format!(
            "该 Codex 版本启用了应用包内嵌核心（codexWindowsAppContainedCore），但 {} 中缺少随包 resources/codex.exe，便携启动将无法初始化。",
            payload_root.display()
        )));
    }

    let working_dir = resolve_portable_working_dir(user_profile, home, &payload_root);

    Ok(CodexPortableLaunchSpec {
        install_root: canonical_root,
        payload_root,
        exe_path,
        bundled_cli_path,
        requires_bundled_cli,
        uses_user_cli_override,
        working_dir,
        disable_sparkle: true,
        clear_registered_core_env: true,
    })
}

/// Construct a direct `std::process::Command` (never via `cmd` or PowerShell) from a
/// validated `CodexPortableLaunchSpec`, applying child-only environment isolation.
pub fn build_codex_portable_command(spec: &CodexPortableLaunchSpec) -> Command {
    let mut cmd = Command::new(&spec.exe_path);
    cmd.current_dir(&spec.working_dir);
    if spec.clear_registered_core_env {
        cmd.env_remove("CODEX_WINDOWS_REGISTERED_CORE");
    }
    if spec.disable_sparkle {
        cmd.env("CODEX_SPARKLE_ENABLED", "false");
    }
    if !spec.uses_user_cli_override {
        if let Some(ref cli) = spec.bundled_cli_path {
            cmd.env("CODEX_CLI_PATH", cli);
        }
    }
    cmd
}

/// Format a portable launch configuration file (`cca-portable-launch.txt`) pointing to a
/// validated relative executable path inside the portable root.
pub fn format_portable_launch_config(
    relative_exe: &str,
    requires_bundled_cli: bool,
) -> Result<String> {
    validate_relative_launch_target(relative_exe)?;
    let normalized = relative_exe.replace('\\', "/");
    let flag = if requires_bundled_cli { "1" } else { "0" };
    Ok(format!("{normalized}\nrequire-cli={flag}\n"))
}

/// Parse and validate a portable launch configuration file, rejecting absolute paths,
/// drive prefixes, `..` traversal, and root launcher self-recursion.
pub fn parse_portable_launch_config(content: &str) -> Result<(String, bool)> {
    let mut lines = content.lines();
    let target = lines
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CodexError::InvalidPortableDestination(
                "便携启动配置为空，缺少目标可执行文件路径。".into(),
            )
        })?;
    validate_relative_launch_target(target)?;
    let requires_cli = match lines.next().map(str::trim) {
        None | Some("") | Some("require-cli=1") => true,
        Some("require-cli=0") => false,
        Some(other) => {
            return Err(CodexError::InvalidPortableDestination(format!(
                "便携启动配置包含无法识别的参数行: {other}"
            )));
        }
    };
    if lines.any(|line| !line.trim().is_empty()) {
        return Err(CodexError::InvalidPortableDestination(
            "便携启动配置包含多余的未知内容。".into(),
        ));
    }
    Ok((target.replace('\\', "/"), requires_cli))
}

fn validate_relative_launch_target(target: &str) -> Result<()> {
    let normalized = target.replace('\\', "/");
    if normalized.contains(':')
        || normalized.starts_with('/')
        || !normalized.to_ascii_lowercase().ends_with(".exe")
    {
        return Err(CodexError::InvalidPortableDestination(format!(
            "便携启动目标路径不安全或不是相对 .exe 路径: {target}"
        )));
    }
    let parts: Vec<Component<'_>> = Path::new(&normalized).components().collect();
    let all_normal = parts.iter().all(|c| matches!(c, Component::Normal(_)));
    if !all_normal {
        return Err(CodexError::InvalidPortableDestination(format!(
            "便携启动目标路径包含越界或非法段: {target}"
        )));
    }
    let valid_shape = match parts.as_slice() {
        [Component::Normal(name)] => {
            let lower = name.to_string_lossy().to_ascii_lowercase();
            lower != "launchcodex.exe"
        }
        [Component::Normal(dir), Component::Normal(_)] => {
            dir.to_string_lossy().eq_ignore_ascii_case("app")
        }
        _ => false,
    };
    if !valid_shape {
        return Err(CodexError::InvalidPortableDestination(format!(
            "便携启动目标层级不受支持（仅允许根目录主程序或 app/<exe>）: {target}"
        )));
    }
    Ok(())
}

/// Strictly validate a single `codex:` protocol URL before passing it to the GUI executable,
/// rejecting whitespace, control characters, quotes, and backslashes that could split shell args.
pub fn validate_codex_protocol_url(url: &str) -> Result<()> {
    let has_scheme = url
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("codex:"));
    if !has_scheme || url.len() <= 6 {
        return Err(CodexError::InvalidPortableDestination(
            "协议链接必须为非空的 codex: URL。".into(),
        ));
    }
    if url
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\\'))
    {
        return Err(CodexError::InvalidPortableDestination(
            "协议链接包含不允许的空白、引号、反斜杠或控制字符。".into(),
        ));
    }
    Ok(())
}

/// Convenience helper for passing process env into `plan_codex_portable_launch`.
pub fn plan_codex_portable_launch_with_process_env(
    install_root: &Path,
) -> Result<CodexPortableLaunchSpec> {
    let cli_override: Option<OsString> = std::env::var_os("CODEX_CLI_PATH");
    let user_profile: Option<OsString> = std::env::var_os("USERPROFILE");
    let home: Option<OsString> = std::env::var_os("HOME");
    plan_codex_portable_launch(
        install_root,
        cli_override.as_deref(),
        user_profile.as_deref(),
        home.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find_codex_exe;
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "cca-codex-launch-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_synthetic_pe_with_section(section_name: &[u8; 8]) -> Vec<u8> {
        let mut buf = vec![0u8; 0x200];
        buf[0..2].copy_from_slice(b"MZ");
        let pe_offset: u32 = 0x80;
        buf[0x3c..0x40].copy_from_slice(&pe_offset.to_le_bytes());
        let p = pe_offset as usize;
        buf[p..p + 4].copy_from_slice(b"PE\0\0");
        buf[p + 6..p + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        buf[p + 20..p + 22].copy_from_slice(&0x20u16.to_le_bytes()); // optional header size
        let sec = p + 24 + 0x20;
        buf[sec..sec + 8].copy_from_slice(section_name);
        buf
    }

    #[test]
    fn launcher_pe_section_prevents_wrapper_from_being_detected_as_gui_exe() {
        let dir = temp_dir("pe-wrapper");
        let nested_app = dir.join("app");
        fs::create_dir_all(nested_app.join("resources")).unwrap();

        // Root wrapper EXE carries `.ccalnch` PE section -> MUST be ignored by `find_codex_exe`!
        let wrapper_bytes = build_synthetic_pe_with_section(b".ccalnch");
        fs::write(dir.join("Codex.exe"), &wrapper_bytes).unwrap();
        assert!(is_portable_launcher_wrapper(&dir.join("Codex.exe")));
        assert!(find_codex_exe(&dir).is_none());

        // Upstream `.camlnch` PE wrapper section must also be detected and skipped!
        let cam_wrapper_bytes = build_synthetic_pe_with_section(b".camlnch");
        fs::write(dir.join("ChatGPT.exe"), &cam_wrapper_bytes).unwrap();
        assert!(is_portable_launcher_wrapper(&dir.join("ChatGPT.exe")));
        assert!(find_codex_exe(&dir).is_none());
        fs::remove_file(dir.join("ChatGPT.exe")).unwrap();

        // Real nested `app/ChatGPT.exe` + 20 KB auxiliary `app/Codex.exe` (dual-EXE layout):
        // AppxManifest.xml AND ASAR hash tie-break MUST both select `app/ChatGPT.exe`!
        fs::write(nested_app.join("Codex.exe"), b"20KB-AUX-SHIM-NO-ASAR-HASH").unwrap();
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("codex-desktop", "26.930.3930")
            .add_text("dist/main.js", "console.log('ok');");
        let header_sha = builder
            .write_to_disk(&nested_app.join("resources").join("app.asar"))
            .unwrap();
        let real_exe = nested_app.join("ChatGPT.exe");
        fs::write(
            &real_exe,
            build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
        )
        .unwrap();

        assert!(!is_portable_launcher_wrapper(&real_exe));
        assert_eq!(
            find_codex_exe(&nested_app).as_deref(),
            Some(real_exe.as_path())
        );
        assert_eq!(resolve_codex_payload_root(&dir).unwrap(), nested_app);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_contained_core_requires_bundled_cli_and_isolates_child_env_and_cwd() {
        let dir = temp_dir("contained-core");
        let install_root = dir.join("Codex 中文 & 'Test'");
        let payload = install_root.join("app");
        let user_home = dir.join("UserHome");
        fs::create_dir_all(payload.join("resources")).unwrap();
        fs::create_dir_all(&user_home).unwrap();

        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text(
                "package.json",
                r#"{"name":"codex-desktop","version":"26.915.31029","codexWindowsAppContainedCore":"1"}"#,
            )
            .add_text("dist/main.js", "console.log('ok');");
        let header_sha = builder
            .write_to_disk(&payload.join("resources").join("app.asar"))
            .unwrap();
        let real_exe = payload.join("ChatGPT.exe");
        fs::write(
            &real_exe,
            build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
        )
        .unwrap();

        // Missing bundled CLI without override -> explicit failure!
        let err =
            plan_codex_portable_launch(&install_root, None, Some(user_home.as_os_str()), None)
                .unwrap_err();
        assert!(err.to_string().contains("codexWindowsAppContainedCore"));

        // Explicit user override succeeds even when bundled CLI is absent and leaves CODEX_CLI_PATH untouched.
        let override_spec = plan_codex_portable_launch(
            &install_root,
            Some(OsStr::new("C:\\custom\\codex.exe")),
            Some(user_home.as_os_str()),
            None,
        )
        .unwrap();
        assert!(override_spec.requires_bundled_cli);
        assert!(override_spec.uses_user_cli_override);
        let override_cmd = build_codex_portable_command(&override_spec);
        assert!(
            !override_cmd.get_envs().any(|(k, _)| k == "CODEX_CLI_PATH"),
            "explicit user CODEX_CLI_PATH must not be overwritten"
        );

        // Bundled `resources/codex.exe` present -> injected into child env only, Sparkle disabled, CWD = USERPROFILE!
        let bundled_cli = payload.join("resources").join("codex.exe");
        fs::write(&bundled_cli, b"CODEX-CLI-BIN").unwrap();
        let spec = plan_codex_portable_launch(
            &install_root,
            Some(OsStr::new("   ")), // whitespace-only override treated as unset
            Some(user_home.as_os_str()),
            None,
        )
        .unwrap();
        assert!(spec.requires_bundled_cli);
        assert!(!spec.uses_user_cli_override);
        assert_eq!(
            spec.bundled_cli_path.as_deref(),
            Some(bundled_cli.canonicalize().unwrap().as_path())
        );
        assert_eq!(spec.working_dir, user_home);

        let cmd = build_codex_portable_command(&spec);
        assert_eq!(cmd.get_current_dir(), Some(user_home.as_path()));
        assert!(cmd.get_envs().any(|(k, v)| k == "CODEX_CLI_PATH"
            && v == Some(spec.bundled_cli_path.as_ref().unwrap().as_os_str())));
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "CODEX_SPARKLE_ENABLED" && v == Some(OsStr::new("false"))));
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "CODEX_WINDOWS_REGISTERED_CORE" && v.is_none()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_payload_without_contained_core_flag_allows_missing_cli_and_validates_configs() {
        let dir = temp_dir("legacy-payload");
        fs::create_dir_all(dir.join("resources")).unwrap();
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("codex-desktop", "1.0.0")
            .add_text("dist/main.js", "console.log('legacy');");
        let header_sha = builder
            .write_to_disk(&dir.join("resources").join("app.asar"))
            .unwrap();
        fs::write(
            dir.join("Codex.exe"),
            build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
        )
        .unwrap();

        let spec = plan_codex_portable_launch(&dir, None, None, None).unwrap();
        assert!(!spec.requires_bundled_cli);
        assert!(spec.bundled_cli_path.is_none());
        assert_eq!(spec.working_dir, dir.canonicalize().unwrap());

        // Launch config roundtrip & path-safety checks
        let formatted = format_portable_launch_config(r"app\ChatGPT.exe", true).unwrap();
        assert_eq!(
            parse_portable_launch_config(&formatted).unwrap(),
            ("app/ChatGPT.exe".to_string(), true)
        );
        assert!(parse_portable_launch_config("../evil.exe\nrequire-cli=1\n").is_err());
        assert!(parse_portable_launch_config("C:\\Codex\\Codex.exe\nrequire-cli=1\n").is_err());
        assert!(parse_portable_launch_config("LaunchCodex.exe\nrequire-cli=1\n").is_err());

        // Protocol URL validation
        assert!(validate_codex_protocol_url("codex://open?thread=123").is_ok());
        assert!(validate_codex_protocol_url("codex:").is_err());
        assert!(validate_codex_protocol_url("https://example.com").is_err());
        assert!(validate_codex_protocol_url("codex://open --evil").is_err());
        assert!(validate_codex_protocol_url("codex://open\"quoted").is_err());
        assert!(validate_codex_protocol_url("codex://open\\slash").is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
