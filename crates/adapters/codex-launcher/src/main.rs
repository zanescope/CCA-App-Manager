//! Lightweight, zero-console Windows portable wrapper launcher (`LaunchCodex.exe`).
//!
//! Guarantees:
//! - Embeds the `.ccalnch` PE section marker (`CCA_PORTABLE_LAUNCHER_V1_4e7b9a21`) so CCA's
//!   detectors and PE ASAR integrity sync never confuse this wrapper with the real Electron EXE.
//! - Reads and strictly validates `cca-portable-launch.txt` in its own directory (relative
//!   paths only, no `..`, no drive letters, no self-recursion).
//! - Applies child-only environment isolation (`CODEX_CLI_PATH` when not user-overridden,
//!   `CODEX_SPARKLE_ENABLED=false`, removes `CODEX_WINDOWS_REGISTERED_CORE`, CWD=`USERPROFILE`).
//! - Optionally forwards a single strictly validated `codex:` URL argument (rejecting quotes,
//!   whitespace, backslashes, and control characters) for `codex://` protocol activation.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};

/// Stable marker matching `adapter_codex::PORTABLE_LAUNCHER_MARKER`.
#[cfg(windows)]
#[used]
#[link_section = ".ccalnch"]
static CCA_LAUNCHER_MARKER: [u8; 33] = *b"CCA_PORTABLE_LAUNCHER_V1_4e7b9a21";

#[cfg(not(windows))]
#[allow(dead_code)]
static CCA_LAUNCHER_MARKER: [u8; 33] = *b"CCA_PORTABLE_LAUNCHER_V1_4e7b9a21";

const CONFIG_FILE_NAME: &str = "cca-portable-launch.txt";

fn is_symlink_or_reparse(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn validate_relative_launch_target(target: &str) -> Result<(), String> {
    let normalized = target.replace('\\', "/");
    if normalized.contains(':')
        || normalized.starts_with('/')
        || !normalized.to_ascii_lowercase().ends_with(".exe")
    {
        return Err(format!("unsafe or non-exe relative target: {target}"));
    }
    let parts: Vec<Component<'_>> = Path::new(&normalized).components().collect();
    if !parts.iter().all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("invalid path component in target: {target}"));
    }
    let valid_shape = match parts.as_slice() {
        [Component::Normal(name)] => !name
            .to_string_lossy()
            .eq_ignore_ascii_case("launchcodex.exe"),
        [Component::Normal(dir), Component::Normal(name)] => {
            dir.to_string_lossy().eq_ignore_ascii_case("app")
                && !name
                    .to_string_lossy()
                    .eq_ignore_ascii_case("launchcodex.exe")
        }
        _ => false,
    };
    if !valid_shape {
        return Err(format!("unsupported launch target layout: {target}"));
    }
    Ok(())
}

fn parse_portable_launch_config(content: &str) -> Result<(String, bool), String> {
    let mut lines = content.lines();
    let target = lines
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "launch config is empty".to_string())?;
    validate_relative_launch_target(target)?;
    let requires_cli = match lines.next().map(str::trim) {
        None | Some("") | Some("require-cli=1") => true,
        Some("require-cli=0") => false,
        Some(other) => return Err(format!("unknown launch config directive: {other}")),
    };
    if lines.any(|line| !line.trim().is_empty()) {
        return Err("unexpected extra lines in launch config".to_string());
    }
    Ok((target.replace('\\', "/"), requires_cli))
}

fn validate_codex_protocol_url(url: &str) -> Result<(), String> {
    let has_scheme = url
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("codex:"));
    if !has_scheme || url.len() <= 6 {
        return Err("protocol argument must be a non-empty codex: URL".into());
    }
    if url
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\\'))
    {
        return Err("protocol URL contains disallowed characters".into());
    }
    Ok(())
}

fn parse_optional_protocol_arg<I, S>(args: I) -> Result<Option<String>, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = args
        .into_iter()
        .map(|s| s.as_ref().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    match items.as_slice() {
        [] => Ok(None),
        [url] => {
            validate_codex_protocol_url(url)?;
            Ok(Some(url.clone()))
        }
        [flag, url] if flag == "--" => {
            validate_codex_protocol_url(url)?;
            Ok(Some(url.clone()))
        }
        _ => Err("unsupported command-line arguments".into()),
    }
}

fn resolve_working_dir(fallback: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(profile) = env::var_os("USERPROFILE") {
        let p = PathBuf::from(profile);
        if p.is_dir() {
            return p;
        }
    }
    if let Some(home) = env::var_os("HOME") {
        let p = PathBuf::from(home);
        if p.is_dir() {
            return p;
        }
    }
    fallback.to_path_buf()
}

fn build_launch_command(
    launcher_dir: &Path,
    protocol_url: Option<&str>,
    existing_cli_env: Option<&OsStr>,
) -> Result<Command, String> {
    if is_symlink_or_reparse(launcher_dir) {
        return Err("launcher directory is a symlink or reparse point".into());
    }
    let config_path = launcher_dir.join(CONFIG_FILE_NAME);
    if !config_path.is_file() || is_symlink_or_reparse(&config_path) {
        return Err("missing or untrusted cca-portable-launch.txt".into());
    }
    let content = fs::read_to_string(&config_path)
        .map_err(|e| format!("failed to read {CONFIG_FILE_NAME}: {e}"))?;
    let (rel_exe, requires_cli) = parse_portable_launch_config(&content)?;

    let canonical_root = launcher_dir
        .canonicalize()
        .map_err(|e| format!("failed to canonicalize launcher root: {e}"))?;
    let target_exe = canonical_root.join(&rel_exe);
    if !target_exe.is_file() || is_symlink_or_reparse(&target_exe) {
        return Err("target GUI executable is missing or untrusted".into());
    }
    let canonical_exe = target_exe
        .canonicalize()
        .map_err(|e| format!("failed to canonicalize target executable: {e}"))?;
    if !canonical_exe.starts_with(&canonical_root) {
        return Err("target executable escaped portable root".into());
    }

    let payload_dir = canonical_exe
        .parent()
        .ok_or_else(|| "cannot resolve target executable parent directory".to_string())?;
    let has_user_cli_override = existing_cli_env
        .and_then(OsStr::to_str)
        .is_some_and(|s| !s.trim().is_empty());

    let bundled_cli = payload_dir.join("resources").join("codex.exe");
    let resolved_bundled_cli = if bundled_cli.is_file() && !is_symlink_or_reparse(&bundled_cli) {
        let canon_cli = bundled_cli
            .canonicalize()
            .map_err(|e| format!("failed to canonicalize bundled CLI: {e}"))?;
        if !canon_cli.starts_with(&canonical_root) {
            return Err("bundled CLI escaped portable root".into());
        }
        Some(canon_cli)
    } else {
        None
    };

    if requires_cli && !has_user_cli_override && resolved_bundled_cli.is_none() {
        return Err("required bundled resources/codex.exe is missing".into());
    }

    let mut cmd = Command::new(&canonical_exe);
    cmd.current_dir(resolve_working_dir(&canonical_root));
    cmd.env_remove("CODEX_WINDOWS_REGISTERED_CORE");
    cmd.env("CODEX_SPARKLE_ENABLED", "false");
    if !has_user_cli_override {
        if let Some(ref cli) = resolved_bundled_cli {
            cmd.env("CODEX_CLI_PATH", cli);
        }
    }
    if let Some(url) = protocol_url {
        validate_codex_protocol_url(url)?;
        cmd.arg("--").arg(url);
    }
    Ok(cmd)
}

fn run() -> Result<(), String> {
    let exe_path = env::current_exe().map_err(|e| format!("cannot locate current_exe: {e}"))?;
    let launcher_dir = exe_path
        .parent()
        .ok_or_else(|| "cannot locate launcher parent directory".to_string())?;
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let protocol_url = parse_optional_protocol_arg(&raw_args)?;
    let existing_cli_env = env::var_os("CODEX_CLI_PATH");
    let mut cmd = build_launch_command(
        launcher_dir,
        protocol_url.as_deref(),
        existing_cli_env.as_deref(),
    )?;
    cmd.spawn()
        .map_err(|e| format!("failed to launch Codex portable executable: {e}"))?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_launch_configs_and_rejects_traversal_or_self_recursion() {
        assert_eq!(
            parse_portable_launch_config("app/ChatGPT.exe\nrequire-cli=1\n").unwrap(),
            ("app/ChatGPT.exe".to_string(), true)
        );
        assert_eq!(
            parse_portable_launch_config("Codex.exe\nrequire-cli=0\n").unwrap(),
            ("Codex.exe".to_string(), false)
        );
        assert!(parse_portable_launch_config("LaunchCodex.exe\nrequire-cli=1\n").is_err());
        assert!(parse_portable_launch_config("../evil.exe\nrequire-cli=0\n").is_err());
        assert!(parse_portable_launch_config("C:/Windows/cmd.exe\nrequire-cli=0\n").is_err());
    }

    #[test]
    fn validates_protocol_arguments_strictly() {
        assert_eq!(parse_optional_protocol_arg::<_, &str>([]).unwrap(), None);
        assert_eq!(
            parse_optional_protocol_arg(["codex://open?thread=1"]).unwrap(),
            Some("codex://open?thread=1".to_string())
        );
        assert_eq!(
            parse_optional_protocol_arg(["--", "codex://auth?code=abc"]).unwrap(),
            Some("codex://auth?code=abc".to_string())
        );
        assert!(parse_optional_protocol_arg(["--inspect=9229"]).is_err());
        assert!(parse_optional_protocol_arg(["https://evil.example"]).is_err());
        assert!(parse_optional_protocol_arg(["codex://open --evil"]).is_err());
        assert!(parse_optional_protocol_arg(["codex://open\"quoted"]).is_err());
    }

    #[test]
    fn builds_isolated_command_with_bundled_cli_and_protocol_url() {
        let base = env::temp_dir().join(format!("cca-codex-launcher-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let app_dir = base.join("app");
        let res_dir = app_dir.join("resources");
        fs::create_dir_all(&res_dir).unwrap();
        fs::write(app_dir.join("ChatGPT.exe"), b"MZ-FAKE").unwrap();
        fs::write(res_dir.join("codex.exe"), b"MZ-CLI").unwrap();
        fs::write(
            base.join(CONFIG_FILE_NAME),
            "app/ChatGPT.exe\nrequire-cli=1\n",
        )
        .unwrap();

        let cmd = build_launch_command(&base, Some("codex://open?id=42"), None).unwrap();
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert_eq!(
            args,
            vec![OsStr::new("--"), OsStr::new("codex://open?id=42")]
        );
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "CODEX_SPARKLE_ENABLED" && v == Some(OsStr::new("false"))));
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "CODEX_WINDOWS_REGISTERED_CORE" && v.is_none()));
        assert!(cmd.get_envs().any(|(k, v)| {
            k == "CODEX_CLI_PATH" && v.is_some_and(|p| p.to_string_lossy().ends_with("codex.exe"))
        }));

        let _ = fs::remove_dir_all(&base);
    }
}
