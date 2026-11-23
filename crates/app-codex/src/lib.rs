//! Codex Desktop & CLI detection, safe `enable_i18n` gate patching,
//! Base64-snapshotted `localeOverride = "zh-CN"` editing, and transient Windows lock retries.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use regex::Regex;
use serde::{Deserialize, Serialize};

/// Backoff delays (ms) for transient Windows Defender / file handle locks (Win32 5/32/33).
pub const WINDOWS_FS_RETRY_DELAYS_MS: [u64; 8] = [50, 100, 200, 400, 800, 1_600, 2_500, 5_000];

#[derive(Debug, thiserror::Error)]
pub enum CodexError {
    #[error("ambiguous enable_i18n usage ({0} unrecognized occurrences); refusing to patch")]
    AmbiguousI18nGate(usize),
    #[error("duplicate [desktop] or localeOverride section in config.toml; refusing to modify")]
    DuplicateLocaleConfig,
    #[error("invalid locale snapshot state: {0}")]
    InvalidLocaleState(String),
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum I18nGateStatus {
    Missing,
    AlreadyEnabled,
    Patched,
    Ambiguous,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct I18nGateResult {
    pub status: I18nGateStatus,
    pub changed_count: usize,
    pub recognized_count: usize,
    pub ambiguous_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocaleStateSnapshot {
    pub version: u32,
    pub existed: bool,
    pub content_base64: String,
}

pub fn is_transient_windows_fs_error(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

pub fn retry_transient_fs<T, F>(mut op: F) -> io::Result<T>
where
    F: FnMut() -> io::Result<T>,
{
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(val) => return Ok(val),
            Err(err) if is_transient_windows_fs_error(&err) && attempt < WINDOWS_FS_RETRY_DELAYS_MS.len() => {
                thread::sleep(Duration::from_millis(WINDOWS_FS_RETRY_DELAYS_MS[attempt]));
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

/// Safely rewrite Statsig `get("enable_i18n", false)` / `get("enable_i18n", !1)` fallbacks.
/// Rejects modification if any `enable_i18n` occurrence does not match the known safe call shape.
pub fn patch_i18n_gate_source(source: &str) -> (I18nGateResult, String) {
    let key_re =
        Regex::new(r#"(?:"enable_i18n"|'enable_i18n'|`enable_i18n`)"#).expect("valid key regex");
    let call_re = Regex::new(
        r#"(?P<prefix>(?:[\w$?]+\.)?get\(\s*(?:"enable_i18n"|'enable_i18n'|`enable_i18n`)\s*,\s*)(?P<val>false|true|!1|!0)(?P<suffix>\s*\))"#,
    )
    .expect("valid call regex");

    let key_count = key_re.find_iter(source).count();
    if key_count == 0 {
        return (
            I18nGateResult {
                status: I18nGateStatus::Missing,
                changed_count: 0,
                recognized_count: 0,
                ambiguous_count: 0,
            },
            source.to_string(),
        );
    }

    let captures: Vec<_> = call_re.captures_iter(source).collect();
    if captures.len() != key_count {
        return (
            I18nGateResult {
                status: I18nGateStatus::Ambiguous,
                changed_count: 0,
                recognized_count: captures.len(),
                ambiguous_count: key_count.saturating_sub(captures.len()),
            },
            source.to_string(),
        );
    }

    let mut changed = 0usize;
    let patched = call_re
        .replace_all(source, |caps: &regex::Captures| {
            let prefix = &caps["prefix"];
            let val = &caps["val"];
            let suffix = &caps["suffix"];
            match val {
                "false" => {
                    changed += 1;
                    format!("{prefix}true{suffix}")
                }
                "!1" => {
                    changed += 1;
                    format!("{prefix}!0{suffix}")
                }
                _ => format!("{prefix}{val}{suffix}"),
            }
        })
        .into_owned();

    let status = if changed > 0 {
        I18nGateStatus::Patched
    } else {
        I18nGateStatus::AlreadyEnabled
    };

    (
        I18nGateResult {
            status,
            changed_count: changed,
            recognized_count: captures.len(),
            ambiguous_count: 0,
        },
        patched,
    )
}

pub fn capture_locale_state(config_path: &Path) -> Result<LocaleStateSnapshot> {
    if config_path.exists() {
        let bytes = fs::read(config_path)?;
        Ok(LocaleStateSnapshot {
            version: 1,
            existed: true,
            content_base64: BASE64.encode(bytes),
        })
    } else {
        Ok(LocaleStateSnapshot {
            version: 1,
            existed: false,
            content_base64: String::new(),
        })
    }
}

/// Apply `[desktop]\nlocaleOverride = "zh-CN"` into `config.toml` while preserving comments and other keys.
pub fn apply_zh_cn_locale_text(content: &str) -> Result<String> {
    let newline = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let section_re = Regex::new(r"(?m)^[\t ]*\[([^\]\r\n]+)\][\t ]*(?:#.*)?\r?$").unwrap();
    let sections: Vec<_> = section_re.captures_iter(content).collect();
    let desktops: Vec<(usize, regex::Match)> = sections
        .iter()
        .enumerate()
        .filter(|(_, c)| &c[1] == "desktop")
        .map(|(i, c)| (i, c.get(0).unwrap()))
        .collect();

    if desktops.len() > 1 {
        return Err(CodexError::DuplicateLocaleConfig);
    }

    if desktops.is_empty() {
        let block = format!("[desktop]{newline}localeOverride = \"zh-CN\"{newline}");
        if content.is_empty() {
            return Ok(block);
        }
        let sep = if content.ends_with('\n') {
            newline.to_string()
        } else {
            format!("{newline}{newline}")
        };
        return Ok(format!("{content}{sep}{block}"));
    }

    let (sec_idx, header_match) = desktops[0];
    let header_end = content[header_match.end()..]
        .find('\n')
        .map(|offset| header_match.end() + offset + 1)
        .unwrap_or(content.len());
    let section_end = if sec_idx + 1 < sections.len() {
        sections[sec_idx + 1].get(0).unwrap().start()
    } else {
        content.len()
    };

    let body = &content[header_end..section_end];
    let key_re = Regex::new(r"(?m)^[\t ]*localeOverride[\t ]*=[^\r\n]*").unwrap();
    let matches: Vec<_> = key_re.find_iter(body).collect();
    if matches.len() > 1 {
        return Err(CodexError::DuplicateLocaleConfig);
    }

    if matches.is_empty() {
        let needs_nl = header_end == content.len() && !content.ends_with('\n');
        let insertion = if needs_nl {
            format!("{newline}localeOverride = \"zh-CN\"{newline}")
        } else {
            format!("localeOverride = \"zh-CN\"{newline}")
        };
        Ok(format!(
            "{}{}{}",
            &content[..header_end],
            insertion,
            &content[header_end..]
        ))
    } else {
        let m = matches[0];
        let abs_start = header_end + m.start();
        let abs_end = header_end + m.end();
        Ok(format!(
            "{}localeOverride = \"zh-CN\"{}",
            &content[..abs_start],
            &content[abs_end..]
        ))
    }
}

pub fn restore_locale_snapshot(config_path: &Path, snapshot: &LocaleStateSnapshot) -> Result<()> {
    if snapshot.version != 1 {
        return Err(CodexError::InvalidLocaleState(format!(
            "unsupported snapshot version {}",
            snapshot.version
        )));
    }
    if snapshot.existed {
        let bytes = BASE64
            .decode(&snapshot.content_base64)
            .map_err(|e| CodexError::InvalidLocaleState(e.to_string()))?;
        if let Some(parent) = config_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(config_path, bytes)?;
    } else if config_path.exists() {
        fs::remove_file(config_path)?;
    }
    Ok(())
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

/// Detect local Codex Desktop (portable, MSIX/Store, or macOS app) and Codex CLI installations.
pub fn detect_codex_installation() -> CodexInstallation {
    let cli_detected = find_on_path("codex");
    let mut notes = Vec::new();

    #[cfg(target_os = "windows")]
    {
        let mut portable_candidates: Vec<PathBuf> = Vec::new();
        if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
            portable_candidates.push(home.join(".codex").join("zh-cn-patched"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let local_path = PathBuf::from(local);
            portable_candidates.push(local_path.join("Programs").join("Codex"));
            portable_candidates.push(local_path.join("Codex").join("app"));
        }
        portable_candidates.push(PathBuf::from(r"C:\CodexZhPlain"));

        for root in portable_candidates {
            let asar = root.join("resources").join("app.asar");
            if asar.is_file() {
                let exe = root.join("Codex.exe");
                let has_backup = asar_core::default_backup_path(&asar).exists();
                notes.push("已检测到可写便携／副本目录，可直接进行无锁汉化与一键还原。".into());
                return CodexInstallation {
                    detected: true,
                    install_kind: "portable".into(),
                    install_root: Some(root.display().to_string()),
                    asar_path: Some(asar.display().to_string()),
                    exe_path: exe.is_file().then(|| exe.display().to_string()),
                    has_backup,
                    cli_detected,
                    portable_recommended: false,
                    notes,
                };
            }
        }

        // Check protected WindowsApps directory (best effort read-only probe)
        let win_apps = PathBuf::from(r"C:\Program Files\WindowsApps");
        if let Ok(entries) = fs::read_dir(&win_apps) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.to_ascii_lowercase().contains("openai.codex")
                    || name.to_ascii_lowercase().starts_with("codex_")
                {
                    let root = entry.path();
                    let asar = root.join("app").join("resources").join("app.asar");
                    let alt_asar = root.join("resources").join("app.asar");
                    let resolved_asar = if asar.is_file() {
                        Some(asar)
                    } else if alt_asar.is_file() {
                        Some(alt_asar)
                    } else {
                        None
                    };
                    notes.push(
                        "检测到微软商店 (MSIX) 版 Codex：WindowsApps 受系统保护，建议采用副本模式解包至用户目录再汉化。"
                            .into(),
                    );
                    return CodexInstallation {
                        detected: true,
                        install_kind: "msix-store".into(),
                        install_root: Some(root.display().to_string()),
                        asar_path: resolved_asar.map(|p| p.display().to_string()),
                        exe_path: None,
                        has_backup: false,
                        cli_detected,
                        portable_recommended: true,
                        notes,
                    };
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let app = PathBuf::from("/Applications/Codex.app");
        let asar = app.join("Contents/Resources/app.asar");
        if asar.is_file() {
            let has_backup = asar_core::default_backup_path(&asar).exists();
            notes.push("macOS 版修改 app.asar 后需同步 Info.plist 与 ad-hoc 签名。".into());
            return CodexInstallation {
                detected: true,
                install_kind: "macos-app".into(),
                install_root: Some(app.display().to_string()),
                asar_path: Some(asar.display().to_string()),
                exe_path: None,
                has_backup,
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

    #[test]
    fn apply_zh_cn_locale_preserves_existing_sections() {
        let initial = "model = \"gpt-6.1-sol\"\n\n[desktop]\ntheme = \"dark\"\n";
        let updated = apply_zh_cn_locale_text(initial).unwrap();
        assert!(updated.contains("theme = \"dark\""));
        assert!(updated.contains("localeOverride = \"zh-CN\""));

        let replaced = apply_zh_cn_locale_text("[desktop]\nlocaleOverride = \"en-US\"\n").unwrap();
        assert_eq!(replaced, "[desktop]\nlocaleOverride = \"zh-CN\"\n");
    }
}
