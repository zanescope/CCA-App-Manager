//! Platform official code-signature verification (`SignatureVerifier` implementation):
//! - Windows: Authenticode verification via `Get-AuthenticodeSignature -LiteralPath` with
//!   pinned Subject + Issuer DN components, compatible with AppLocker / WDAC PowerShell
//!   `ConstrainedLanguage` mode (plain hashtable JSON projection, explicit module import).
//! - macOS: 4-stage gate (`codesign --verify --deep --strict` -> signature-backed
//!   `CFBundleIdentifier` check preventing cross-product confusion within the same Team ID
//!   -> `TeamIdentifier` check -> `RLIMIT_NOFILE` raise + `spctl --assess --type execute`).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::baseline::{CodeSignatureStatus, SignatureVerifier};

/// Pinned official publisher identity for a managed desktop application.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OfficialPublisherPin {
    pub display_name: String,
    /// Exact Windows certificate Subject strings (matched case-insensitively after trim).
    /// Used for Store/MSIX GUID subjects (e.g. `cn=50bdfd77-...`).
    #[serde(default)]
    pub windows_subject_exact: Vec<String>,
    /// Required Windows Subject DN components (all must appear in the normalized DN, e.g.
    /// `o=anthropic, pbc` or `cn=google llc`). Allows matching standard EV/OV signing certs.
    #[serde(default)]
    pub windows_subject_required_components: Vec<String>,
    /// Required Windows Issuer DN component prefixes (e.g. `cn=microsoft marketplace ca`).
    #[serde(default)]
    pub windows_issuer_required_prefixes: Vec<String>,
    /// Required Windows Issuer DN exact components (e.g. `o=microsoft corporation`).
    #[serde(default)]
    pub windows_issuer_required_exact: Vec<String>,
    /// Pinned Apple Developer Team Identifier (e.g. `2DC432GLL2`).
    pub macos_team_id: Option<String>,
    /// Allowed macOS `CFBundleIdentifier` values (checked AFTER `codesign --verify` seals Info.plist).
    #[serde(default)]
    pub macos_bundle_ids: Vec<String>,
}

impl OfficialPublisherPin {
    /// Pinned official publisher anchor for OpenAI Codex Desktop:
    /// - Windows Store/Marketplace re-signed MSIX publisher GUID + Microsoft Marketplace CA issuer.
    /// - macOS Apple Developer Team `2DC432GLL2` + `com.openai.codex` (explicitly excluding
    ///   ChatGPT Classic `com.openai.chat` which shares the same Team ID).
    pub fn openai_codex() -> Self {
        Self {
            display_name: "OpenAI Codex Official".into(),
            windows_subject_exact: vec!["cn=50bdfd77-8903-4850-9ffe-6e8522f64d5b".into()],
            windows_subject_required_components: vec![],
            windows_issuer_required_prefixes: vec!["cn=microsoft marketplace ca".into()],
            windows_issuer_required_exact: vec!["o=microsoft corporation".into()],
            macos_team_id: Some("2DC432GLL2".into()),
            macos_bundle_ids: vec!["com.openai.codex".into()],
        }
    }

    /// Build a verified publisher pin for Anthropic Claude Desktop from hardware-verified
    /// Windows Authenticode Subject/Issuer DN components and/or macOS Team ID.
    /// Pre-pins the official macOS bundle ID (`com.anthropic.claudefordesktop`).
    pub fn anthropic_claude(
        windows_subject_required_components: Vec<String>,
        windows_issuer_required_exact: Vec<String>,
        macos_team_id: Option<String>,
    ) -> Self {
        Self {
            display_name: "Anthropic Claude Official".into(),
            windows_subject_exact: vec![],
            windows_subject_required_components,
            windows_issuer_required_prefixes: vec![],
            windows_issuer_required_exact,
            macos_team_id,
            macos_bundle_ids: vec!["com.anthropic.claudefordesktop".into()],
        }
    }

    /// Build a verified publisher pin for Antigravity Desktop from hardware-verified
    /// Windows Authenticode Subject/Issuer DN components and/or macOS Team ID + Bundle IDs.
    pub fn antigravity(
        windows_subject_required_components: Vec<String>,
        windows_issuer_required_exact: Vec<String>,
        macos_team_id: Option<String>,
        macos_bundle_ids: Vec<String>,
    ) -> Self {
        Self {
            display_name: "Antigravity Official".into(),
            windows_subject_exact: vec![],
            windows_subject_required_components,
            windows_issuer_required_prefixes: vec![],
            windows_issuer_required_exact,
            macos_team_id,
            macos_bundle_ids,
        }
    }

    /// Returns true only when this pin constrains Windows publisher identity.
    pub fn has_windows_pin(&self) -> bool {
        !self.windows_subject_exact.is_empty()
            || !self.windows_subject_required_components.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticodeProbeOutput {
    pub status: String,
    pub status_message: String,
    pub subject: String,
    pub issuer: String,
    pub thumbprint: String,
}

fn normalized_dn_components(dn: &str) -> Vec<String> {
    dn.split(',')
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect()
}

/// Parse JSON output emitted by `build_windows_authenticode_ps_script`.
pub fn parse_authenticode_json(json: &str) -> std::result::Result<AuthenticodeProbeOutput, String> {
    let val: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("无法解析 Authenticode JSON 输出: {e}"))?;
    let field = |k: &str| {
        val.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    Ok(AuthenticodeProbeOutput {
        status: field("status"),
        status_message: field("statusMessage"),
        subject: field("subject"),
        issuer: field("issuer"),
        thumbprint: field("thumbprint"),
    })
}

/// Evaluate a Windows Authenticode probe result against a pinned `OfficialPublisherPin`.
pub fn evaluate_authenticode_report(
    report: &AuthenticodeProbeOutput,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    if report.status.eq_ignore_ascii_case("NotSigned") {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }
    if !report.status.eq_ignore_ascii_case("Valid") {
        let msg = if report.status_message.is_empty() {
            report.status.clone()
        } else {
            format!("{} ({})", report.status, report.status_message)
        };
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("Windows Authenticode 签名未通过校验：{msg}"),
        };
    }

    if !pin.has_windows_pin() {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }

    let subject_norm = report.subject.trim().to_ascii_lowercase();
    let subject_parts = normalized_dn_components(&report.subject);
    let subject_exact_ok = pin.windows_subject_exact.is_empty()
        || pin
            .windows_subject_exact
            .iter()
            .any(|expected| subject_norm == expected.trim().to_ascii_lowercase());
    let subject_components_ok = pin.windows_subject_required_components.iter().all(|req| {
        let r = req.trim().to_ascii_lowercase();
        subject_parts.iter().any(|comp| comp == &r)
    });
    let subject_ok = subject_exact_ok && subject_components_ok;

    let issuer_parts = normalized_dn_components(&report.issuer);
    let issuer_prefixes_ok = pin.windows_issuer_required_prefixes.iter().all(|prefix| {
        let p = prefix.trim().to_ascii_lowercase();
        issuer_parts.iter().any(|comp| comp.starts_with(&p))
    });
    let issuer_exact_ok = pin.windows_issuer_required_exact.iter().all(|req| {
        let r = req.trim().to_ascii_lowercase();
        issuer_parts.iter().any(|comp| comp == &r)
    });

    if subject_ok && issuer_prefixes_ok && issuer_exact_ok {
        CodeSignatureStatus::VerifiedOfficial {
            publisher: format!("{} ({})", pin.display_name, report.subject),
        }
    } else {
        CodeSignatureStatus::VerificationFailed {
            reason: format!(
                "签名有效但发行者不在受信锚点内（subject='{}', issuer='{}'）",
                report.subject, report.issuer
            ),
        }
    }
}

fn ps_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Build a PowerShell Authenticode probe script safe under AppLocker / WDAC `ConstrainedLanguage`
/// mode (plain hashtable projection -> `ConvertTo-Json -Compress`, explicit security module path,
/// `-LiteralPath` avoiding wildcard expansion).
pub fn build_windows_authenticode_ps_script(path: &Path) -> String {
    format!(
        r#"$ErrorActionPreference = 'Stop'
$securityModule = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1'
Import-Module $securityModule -ErrorAction Stop
$sig = Get-AuthenticodeSignature -LiteralPath {quoted_path}
@{{
  status = [string]$sig.Status
  statusMessage = [string]$sig.StatusMessage
  subject = if ($sig.SignerCertificate) {{ [string]$sig.SignerCertificate.Subject }} else {{ '' }}
  issuer = if ($sig.SignerCertificate) {{ [string]$sig.SignerCertificate.Issuer }} else {{ '' }}
  thumbprint = if ($sig.SignerCertificate) {{ [string]$sig.SignerCertificate.Thumbprint }} else {{ '' }}
}} | ConvertTo-Json -Compress"#,
        quoted_path = ps_single_quote(&path.to_string_lossy())
    )
}

/// Pure evaluator for the 4-stage macOS signature + product-identity + Gatekeeper gate.
pub fn evaluate_macos_codesign_gate(
    verify_ok: bool,
    verify_stderr: &str,
    bundle_id: Option<&str>,
    team_id: Option<&str>,
    spctl_ok: bool,
    spctl_stderr: &str,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    if !verify_ok {
        let lower = verify_stderr.to_ascii_lowercase();
        if lower.contains("code object is not signed at all") {
            return CodeSignatureStatus::UnsignedOrUnverified;
        }
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("macOS codesign 完整性校验失败：{}", verify_stderr.trim()),
        };
    }

    if !pin.macos_bundle_ids.is_empty() {
        let Some(actual_bundle) = bundle_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return CodeSignatureStatus::VerificationFailed {
                reason: "应用包缺少受签名保护的 CFBundleIdentifier".into(),
            };
        };
        if !pin.macos_bundle_ids.iter().any(|b| b == actual_bundle) {
            let hint = if actual_bundle == "com.openai.chat" {
                "（检测到 ChatGPT Classic，非 Codex 桌面端）"
            } else {
                ""
            };
            return CodeSignatureStatus::VerificationFailed {
                reason: format!(
                    "CFBundleIdentifier 不匹配：实际 {actual_bundle}，期望 {:?}{hint}",
                    pin.macos_bundle_ids
                ),
            };
        }
    }

    if let Some(ref expected_team) = pin.macos_team_id {
        match team_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(actual) if actual == expected_team => {}
            Some(actual) => {
                return CodeSignatureStatus::VerificationFailed {
                    reason: format!("TeamIdentifier 不匹配：实际 {actual}，期望 {expected_team}"),
                };
            }
            None => {
                return CodeSignatureStatus::VerificationFailed {
                    reason: "签名中未包含 TeamIdentifier".into(),
                };
            }
        }
    }

    if !spctl_ok {
        let trimmed = spctl_stderr.trim();
        if trimmed.to_ascii_lowercase().contains("too many open files") {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!(
                    "Gatekeeper 评估因系统打开文件数达到上限而中断（并非签名无效），请关闭部分占用句柄的程序或提高 maxfiles 后重试：{trimmed}"
                ),
            };
        }
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("macOS Gatekeeper 拒绝该应用包：{trimmed}"),
        };
    }

    let team_suffix = team_id.map(|t| format!(" ({t})")).unwrap_or_default();
    CodeSignatureStatus::VerifiedOfficial {
        publisher: format!("{}{team_suffix}", pin.display_name),
    }
}

/// Extract `TeamIdentifier=<id>` from `codesign -dv --verbose=2` stderr output.
pub fn parse_macos_team_identifier(codesign_dv_stderr: &str) -> Option<String> {
    codesign_dv_stderr
        .lines()
        .find_map(|line| line.strip_prefix("TeamIdentifier="))
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty() && val != "not set")
}

/// Extract `<key>CFBundleIdentifier</key><string>...</string>` from an XML `Info.plist`.
pub fn parse_xml_bundle_identifier(plist_xml: &str) -> Option<String> {
    let key_pos = plist_xml.find("<key>CFBundleIdentifier</key>")?;
    let after_key = &plist_xml[key_pos + "<key>CFBundleIdentifier</key>".len()..];
    let start = after_key.find("<string>")? + "<string>".len();
    let rest = &after_key[start..];
    let end = rest.find("</string>")?;
    let id = rest[..end].trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// Production platform `SignatureVerifier` backed by Windows Authenticode and macOS
/// `codesign` + `spctl`, pinned to an explicit `OfficialPublisherPin`.
#[derive(Debug, Clone)]
pub struct PlatformSignatureVerifier {
    pin: OfficialPublisherPin,
}

impl PlatformSignatureVerifier {
    pub fn new(pin: OfficialPublisherPin) -> Self {
        Self { pin }
    }

    pub fn for_openai_codex() -> Self {
        Self::new(OfficialPublisherPin::openai_codex())
    }
}

#[cfg(windows)]
fn powershell_executable() -> std::path::PathBuf {
    std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .map(|w| {
            w.join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        })
        .filter(|p| p.is_file())
        .unwrap_or_else(|| std::path::PathBuf::from("powershell.exe"))
}

#[cfg(windows)]
fn verify_windows_authenticode(path: &Path, pin: &OfficialPublisherPin) -> CodeSignatureStatus {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::{run_command_captured, ProcessCaptureConfig};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_authenticode_ps_script(path);
    let mut cmd = Command::new(powershell_executable());
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let cfg = ProcessCaptureConfig::default()
        .with_total_timeout(Duration::from_secs(20))
        .with_max_bytes(256 * 1024, 256 * 1024);
    let output = match run_command_captured(&mut cmd, &cfg) {
        Ok(out) => out,
        Err(err) => {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("执行 PowerShell Authenticode 校验失败：{err}"),
            };
        }
    };
    if !output.success {
        let stderr = output.stderr_text().trim().to_string();
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("Authenticode 校验命令失败：{stderr}"),
        };
    }
    let stdout = output.stdout_text().trim().to_string();
    match parse_authenticode_json(&stdout) {
        Ok(report) => evaluate_authenticode_report(&report, pin),
        Err(err) => CodeSignatureStatus::VerificationFailed { reason: err },
    }
}

#[cfg(target_os = "macos")]
fn try_raise_nofile_soft_limit(min_soft: u64) {
    #[repr(C)]
    struct RLimit {
        rlim_cur: u64,
        rlim_max: u64,
    }
    const RLIMIT_NOFILE: i32 = 8;
    const RLIM_INFINITY: u64 = u64::MAX >> 1;
    extern "C" {
        fn getrlimit(resource: i32, rlp: *mut RLimit) -> i32;
        fn setrlimit(resource: i32, rlp: *const RLimit) -> i32;
    }
    let mut lim = RLimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `lim` is a valid stack struct matching Darwin `struct rlimit`.
    unsafe {
        if getrlimit(RLIMIT_NOFILE, &mut lim) == 0 {
            let target = if lim.rlim_max >= RLIM_INFINITY {
                min_soft
            } else {
                min_soft.min(lim.rlim_max)
            };
            if lim.rlim_cur < target {
                lim.rlim_cur = target;
                let _ = setrlimit(RLIMIT_NOFILE, &lim);
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn verify_macos_bundle(bundle_root: &Path, pin: &OfficialPublisherPin) -> CodeSignatureStatus {
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::{run_command_captured, ProcessCaptureConfig};

    let cfg = ProcessCaptureConfig::default()
        .with_total_timeout(Duration::from_secs(30))
        .with_max_bytes(512 * 1024, 512 * 1024);

    let mut verify_cmd = Command::new("/usr/bin/codesign");
    verify_cmd
        .args(["--verify", "--deep", "--strict"])
        .arg(bundle_root)
        .stdin(Stdio::null());
    let verify_out = match run_command_captured(&mut verify_cmd, &cfg) {
        Ok(out) => out,
        Err(err) => {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("执行 codesign 校验失败：{err}"),
            };
        }
    };
    let verify_stderr = verify_out.stderr_text();
    if !verify_out.success {
        return evaluate_macos_codesign_gate(false, &verify_stderr, None, None, false, "", pin);
    }

    let plist_path = bundle_root.join("Contents").join("Info.plist");
    let bundle_id = std::fs::read_to_string(&plist_path)
        .ok()
        .and_then(|xml| parse_xml_bundle_identifier(&xml));

    let mut dv_cmd = Command::new("/usr/bin/codesign");
    dv_cmd
        .args(["-dv", "--verbose=2"])
        .arg(bundle_root)
        .stdin(Stdio::null());
    let dv_out = run_command_captured(&mut dv_cmd, &cfg).ok();
    let team_id = dv_out
        .as_ref()
        .and_then(|o| parse_macos_team_identifier(&o.stderr_text()));

    try_raise_nofile_soft_limit(32_768);
    let mut spctl_cmd = Command::new("/usr/sbin/spctl");
    spctl_cmd
        .args(["--assess", "--type", "execute"])
        .arg(bundle_root)
        .stdin(Stdio::null());
    let spctl_out = match run_command_captured(&mut spctl_cmd, &cfg) {
        Ok(out) => out,
        Err(err) => {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("执行 spctl 评估失败：{err}"),
            };
        }
    };
    let spctl_stderr = spctl_out.stderr_text();

    evaluate_macos_codesign_gate(
        true,
        &verify_stderr,
        bundle_id.as_deref(),
        team_id.as_deref(),
        spctl_out.success,
        &spctl_stderr,
        pin,
    )
}

impl SignatureVerifier for PlatformSignatureVerifier {
    fn verify_installation(
        &self,
        install_root: &Path,
        exe_path: Option<&Path>,
    ) -> CodeSignatureStatus {
        #[cfg(windows)]
        {
            let _ = install_root;
            match exe_path {
                Some(exe) if exe.is_file() => verify_windows_authenticode(exe, &self.pin),
                _ => CodeSignatureStatus::UnsignedOrUnverified,
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = exe_path;
            verify_macos_bundle(install_root, &self.pin)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (install_root, exe_path);
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_authenticode_pins_both_subject_and_marketplace_issuer() {
        let pin = OfficialPublisherPin::openai_codex();

        let valid = parse_authenticode_json(
            r#"{
              "status":"Valid",
              "statusMessage":"Signature verified.",
              "subject":"CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B",
              "issuer":"CN=Microsoft Marketplace CA G 028, O=Microsoft Corporation, C=US",
              "thumbprint":"ABCDEF"
            }"#,
        )
        .unwrap();
        assert!(matches!(
            evaluate_authenticode_report(&valid, &pin),
            CodeSignatureStatus::VerifiedOfficial { .. }
        ));

        let wrong_issuer = parse_authenticode_json(
            r#"{
              "status":"Valid",
              "statusMessage":"Signature verified.",
              "subject":"CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B",
              "issuer":"CN=Contoso CA, O=Contoso, C=US",
              "thumbprint":"ABCDEF"
            }"#,
        )
        .unwrap();
        assert!(matches!(
            evaluate_authenticode_report(&wrong_issuer, &pin),
            CodeSignatureStatus::VerificationFailed { .. }
        ));

        let unsigned = parse_authenticode_json(
            r#"{"status":"NotSigned","statusMessage":"","subject":"","issuer":"","thumbprint":""}"#,
        )
        .unwrap();
        assert_eq!(
            evaluate_authenticode_report(&unsigned, &pin),
            CodeSignatureStatus::UnsignedOrUnverified
        );
    }

    #[test]
    fn macos_codesign_gate_blocks_chatgpt_classic_same_team_and_detects_nofile_exhaustion() {
        let pin = OfficialPublisherPin::openai_codex();

        assert!(matches!(
            evaluate_macos_codesign_gate(
                true,
                "",
                Some("com.openai.codex"),
                Some("2DC432GLL2"),
                true,
                "",
                &pin
            ),
            CodeSignatureStatus::VerifiedOfficial { .. }
        ));

        // Same OpenAI Team ID `2DC432GLL2`, WRONG product `com.openai.chat` -> REJECTED!
        let classic = evaluate_macos_codesign_gate(
            true,
            "",
            Some("com.openai.chat"),
            Some("2DC432GLL2"),
            true,
            "",
            &pin,
        );
        match classic {
            CodeSignatureStatus::VerificationFailed { reason } => {
                assert!(reason.contains("ChatGPT Classic"), "got: {reason}");
            }
            other => panic!("expected VerificationFailed for ChatGPT Classic, got {other:?}"),
        }

        // Gatekeeper `Too many open files` must NOT report signature rejection.
        let nofile = evaluate_macos_codesign_gate(
            true,
            "",
            Some("com.openai.codex"),
            Some("2DC432GLL2"),
            false,
            "/Applications/Codex.app: Too many open files",
            &pin,
        );
        match nofile {
            CodeSignatureStatus::VerificationFailed { reason } => {
                assert!(reason.contains("打开文件数达到上限"));
                assert!(reason.contains("并非签名无效"));
            }
            other => panic!("expected VerificationFailed with nofile guidance, got {other:?}"),
        }

        assert_eq!(
            parse_macos_team_identifier("Authority=Developer ID\nTeamIdentifier=2DC432GLL2\n"),
            Some("2DC432GLL2".to_string())
        );
        assert_eq!(
            parse_xml_bundle_identifier(
                "<dict><key>CFBundleIdentifier</key><string>com.openai.codex</string></dict>"
            ),
            Some("com.openai.codex".to_string())
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_authenticode_script_runs_under_constrained_language_mode() {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        let exe = std::env::current_exe().expect("resolve current test binary");
        let prod_script = build_windows_authenticode_ps_script(&exe);
        let wrapped = format!(
            "$ErrorActionPreference = 'Stop'\n$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'\nif ($ExecutionContext.SessionState.LanguageMode -ne 'ConstrainedLanguage') {{ throw 'failed to enter ConstrainedLanguage' }}\n{prod_script}\n"
        );
        let out = Command::new(powershell_executable())
            .args(["-NoProfile", "-NonInteractive", "-Command", &wrapped])
            .creation_flags(0x0800_0000)
            .output()
            .expect("spawn powershell for ConstrainedLanguage test");
        assert!(
            out.status.success(),
            "Authenticode script failed under ConstrainedLanguage: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report = parse_authenticode_json(String::from_utf8_lossy(&out.stdout).trim())
            .expect("parse ConstrainedLanguage Authenticode JSON");
        assert!(!report.status.is_empty());
    }
}
