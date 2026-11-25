//! Platform official code-signature verification (`SignatureVerifier` implementation):
//! - Windows: Authenticode verification via `Get-AuthenticodeSignature -LiteralPath` with
//!   pinned Subject + Issuer DN components, compatible with AppLocker / WDAC PowerShell
//!   `ConstrainedLanguage` mode (plain hashtable JSON projection, explicit module import).
//! - macOS: 4-stage gate (`codesign --verify --deep --strict` -> signature-backed
//!   `CFBundleIdentifier` check preventing cross-product confusion within the same Team ID
//!   -> `TeamIdentifier` check -> `RLIMIT_NOFILE` raise + `spctl --assess --type execute`).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::baseline::{CodeSignatureStatus, SignatureVerifier};

/// Single Windows Authenticode signer profile (e.g. Microsoft Store MSIX re-signing CA vs
/// direct vendor EV/Trusted Signing PE certificate).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowsPublisherProfile {
    pub label: String,
    #[serde(default)]
    pub subject_exact: Vec<String>,
    #[serde(default)]
    pub subject_required_components: Vec<String>,
    #[serde(default)]
    pub issuer_required_prefixes: Vec<String>,
    #[serde(default)]
    pub issuer_required_exact: Vec<String>,
    #[serde(default)]
    pub require_product_identity: bool,
}

/// Pinned official publisher identity for a managed desktop application.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OfficialPublisherPin {
    pub display_name: String,
    #[serde(default)]
    pub windows_subject_exact: Vec<String>,
    #[serde(default)]
    pub windows_subject_required_components: Vec<String>,
    #[serde(default)]
    pub windows_issuer_required_prefixes: Vec<String>,
    #[serde(default)]
    pub windows_issuer_required_exact: Vec<String>,
    #[serde(default)]
    pub windows_additional_profiles: Vec<WindowsPublisherProfile>,
    #[serde(default)]
    pub windows_expected_appx_identity: Option<String>,
    #[serde(default)]
    pub windows_expected_package_marker: Option<String>,
    pub macos_team_id: Option<String>,
    #[serde(default)]
    pub macos_bundle_ids: Vec<String>,
}

impl OfficialPublisherPin {
    /// Pinned official publisher anchor for OpenAI Codex Desktop:
    /// - Windows Store MSIX package publisher GUID (`CN=50BDFD77-...` / `Microsoft Marketplace CA`)
    /// - Windows official OpenAI Codex PE binary (`CN="OpenAI OpCo, LLC"`, `O="OpenAI OpCo, LLC"`,
    ///   issued by `Microsoft ID Verified CS AOC CA*` / `O=Microsoft Corporation`), corroborated
    ///   with product identity (`OpenAI.Codex` / `codex` package metadata) so ChatGPT Classic
    ///   cannot spoof Codex.
    /// - macOS Apple Developer Team `2DC432GLL2` + `com.openai.codex` (explicitly excluding
    ///   ChatGPT Classic `com.openai.chat` which shares the same Team ID).
    pub fn openai_codex() -> Self {
        Self {
            display_name: "OpenAI Codex Official".into(),
            windows_subject_exact: vec!["cn=50bdfd77-8903-4850-9ffe-6e8522f64d5b".into()],
            windows_subject_required_components: vec![],
            windows_issuer_required_prefixes: vec!["cn=microsoft marketplace ca".into()],
            windows_issuer_required_exact: vec!["o=microsoft corporation".into()],
            windows_additional_profiles: vec![WindowsPublisherProfile {
                label: "OpenAI OpCo, LLC (Microsoft Trusted Signing)".into(),
                subject_exact: vec![],
                subject_required_components: vec![
                    "cn=openai opco, llc".into(),
                    "o=openai opco, llc".into(),
                ],
                issuer_required_prefixes: vec!["cn=microsoft id verified cs aoc ca".into()],
                issuer_required_exact: vec!["o=microsoft corporation".into()],
                require_product_identity: true,
            }],
            windows_expected_appx_identity: Some("OpenAI.Codex".into()),
            windows_expected_package_marker: Some("codex".into()),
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
            windows_additional_profiles: vec![],
            windows_expected_appx_identity: None,
            windows_expected_package_marker: Some("claude".into()),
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
            windows_additional_profiles: vec![],
            windows_expected_appx_identity: None,
            windows_expected_package_marker: Some("antigravity".into()),
            macos_team_id,
            macos_bundle_ids,
        }
    }

    /// Returns true only when this pin constrains Windows publisher identity.
    pub fn has_windows_pin(&self) -> bool {
        !self.windows_subject_exact.is_empty()
            || !self.windows_subject_required_components.is_empty()
            || !self.windows_additional_profiles.is_empty()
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

/// Parse an X.500 / RFC 4514 Distinguished Name respecting quoted values containing commas
/// (such as `CN="OpenAI OpCo, LLC", O="OpenAI OpCo, LLC", L=San Francisco, S=California, C=US`),
/// returning normalized lowercase `key=value` components with surrounding quotes stripped.
fn normalized_dn_components(dn: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = dn.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if !in_quotes => {
                if let Some(escaped) = chars.next() {
                    cur.push(escaped);
                }
            }
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                let item = normalize_dn_pair(&cur);
                if !item.is_empty() {
                    parts.push(item);
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let item = normalize_dn_pair(&cur);
    if !item.is_empty() {
        parts.push(item);
    }
    parts
}

fn normalize_dn_pair(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some((k, v)) = trimmed.split_once('=') {
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().trim_matches('"').trim().to_ascii_lowercase();
        format!("{key}={val}")
    } else {
        trimmed.to_ascii_lowercase()
    }
}

fn matches_windows_profile(
    subject_norm: &str,
    subject_parts: &[String],
    issuer_parts: &[String],
    subject_exact: &[String],
    subject_required_components: &[String],
    issuer_required_prefixes: &[String],
    issuer_required_exact: &[String],
) -> bool {
    if subject_exact.is_empty() && subject_required_components.is_empty() {
        return false;
    }
    let subject_exact_ok = subject_exact.is_empty()
        || subject_exact
            .iter()
            .any(|expected| subject_norm == expected.trim().to_ascii_lowercase());
    let subject_components_ok = subject_required_components.iter().all(|req| {
        let r = normalize_dn_pair(req);
        subject_parts.iter().any(|comp| comp == &r)
    });
    let issuer_prefixes_ok = issuer_required_prefixes.iter().all(|prefix| {
        let p = normalize_dn_pair(prefix);
        issuer_parts.iter().any(|comp| comp.starts_with(&p))
    });
    let issuer_exact_ok = issuer_required_exact.iter().all(|req| {
        let r = normalize_dn_pair(req);
        issuer_parts.iter().any(|comp| comp == &r)
    });
    subject_exact_ok && subject_components_ok && issuer_prefixes_ok && issuer_exact_ok
}

fn extract_xml_identity_name(manifest_xml: &str) -> Option<String> {
    let start = manifest_xml.find("<Identity")?;
    let end = manifest_xml[start..].find('>')? + start;
    let tag = &manifest_xml[start..=end];
    let needle = "Name=\"";
    let name_pos = tag.find(needle)? + needle.len();
    let name_end = tag[name_pos..].find('"')? + name_pos;
    let val = tag[name_pos..name_end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

/// Verify that an installation root belongs to the pinned Windows product (defending against
/// cross-product confusion when one publisher like `OpenAI OpCo, LLC` signs multiple products).
pub fn verify_windows_product_identity(
    install_root: &Path,
    pin: &OfficialPublisherPin,
) -> std::result::Result<(), String> {
    let manifest_path = install_root.join("AppxManifest.xml");
    if manifest_path.is_file() {
        if let Some(ref expected_id) = pin.windows_expected_appx_identity {
            let xml = std::fs::read_to_string(&manifest_path)
                .map_err(|e| format!("无法读取 AppxManifest.xml 以核验产品身份：{e}"))?;
            let actual = extract_xml_identity_name(&xml)
                .ok_or_else(|| "AppxManifest.xml 缺少 Identity Name 字段".to_string())?;
            if !actual.eq_ignore_ascii_case(expected_id) {
                return Err(format!(
                    "Windows 包产品身份不匹配：实际 {actual}，期望 {expected_id}"
                ));
            }
            return Ok(());
        }
    }

    if let Some(ref expected_marker) = pin.windows_expected_package_marker {
        let asar_candidates = [
            install_root.join("resources").join("app.asar"),
            install_root.join("app").join("resources").join("app.asar"),
        ];
        if let Some(asar_path) = asar_candidates.into_iter().find(|p| p.is_file()) {
            let parsed = asar_core::parse_asar_file(&asar_path)
                .map_err(|e| format!("无法解析 app.asar 以核验产品身份：{e}"))?;
            let pkg_raw = parsed
                .read_entry_utf8("package.json")
                .map_err(|e| format!("app.asar 缺少 package.json 以核验产品身份：{e}"))?;
            let pkg: serde_json::Value = serde_json::from_str(&pkg_raw)
                .map_err(|e| format!("无法解析 package.json：{e}"))?;
            let name = pkg
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let product = pkg
                .get("productName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let marker = expected_marker.to_ascii_lowercase();
            if !name.contains(&marker) && !product.contains(&marker) {
                return Err(format!(
                    "产品元数据与受信锚点不匹配（name='{name}', productName='{product}', 期望包含 '{marker}'）"
                ));
            }
        }
    }

    Ok(())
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

/// Evaluate a Windows Authenticode probe result against a pinned `OfficialPublisherPin`,
/// optionally corroborating installation product identity when a shared-vendor profile matches.
pub fn evaluate_authenticode_report_with_root(
    report: &AuthenticodeProbeOutput,
    pin: &OfficialPublisherPin,
    install_root: Option<&Path>,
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
    let issuer_parts = normalized_dn_components(&report.issuer);

    if matches_windows_profile(
        &subject_norm,
        &subject_parts,
        &issuer_parts,
        &pin.windows_subject_exact,
        &pin.windows_subject_required_components,
        &pin.windows_issuer_required_prefixes,
        &pin.windows_issuer_required_exact,
    ) {
        return CodeSignatureStatus::VerifiedOfficial {
            publisher: format!("{} ({})", pin.display_name, report.subject),
        };
    }

    for profile in &pin.windows_additional_profiles {
        if matches_windows_profile(
            &subject_norm,
            &subject_parts,
            &issuer_parts,
            &profile.subject_exact,
            &profile.subject_required_components,
            &profile.issuer_required_prefixes,
            &profile.issuer_required_exact,
        ) {
            if profile.require_product_identity {
                if let Some(root) = install_root {
                    if let Err(reason) = verify_windows_product_identity(root, pin) {
                        return CodeSignatureStatus::VerificationFailed { reason };
                    }
                }
            }
            return CodeSignatureStatus::VerifiedOfficial {
                publisher: format!(
                    "{} - {} ({})",
                    pin.display_name, profile.label, report.subject
                ),
            };
        }
    }

    CodeSignatureStatus::VerificationFailed {
        reason: format!(
            "签名有效但发行者不在受信锚点内（subject='{}', issuer='{}'）",
            report.subject, report.issuer
        ),
    }
}

/// Evaluate a Windows Authenticode probe result against a pinned `OfficialPublisherPin`.
pub fn evaluate_authenticode_report(
    report: &AuthenticodeProbeOutput,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    evaluate_authenticode_report_with_root(report, pin, None)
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

/// Extract `CFBundleIdentifier` from either a binary (`bplist00`) or XML macOS `Info.plist`.
pub fn parse_plist_bundle_identifier(plist_bytes: &[u8]) -> Option<String> {
    asar_core::read_macos_plist_bundle_id(plist_bytes)
        .ok()
        .flatten()
}

/// Extract `<key>CFBundleIdentifier</key><string>...</string>` from an XML `Info.plist`.
pub fn parse_xml_bundle_identifier(plist_xml: &str) -> Option<String> {
    parse_plist_bundle_identifier(plist_xml.as_bytes()).or_else(|| {
        let key_pos = plist_xml.find("<key>CFBundleIdentifier</key>")?;
        let after_key = &plist_xml[key_pos + "<key>CFBundleIdentifier</key>".len()..];
        let start = after_key.find("<string>")? + "<string>".len();
        let rest = &after_key[start..];
        let end = rest.find("</string>")?;
        let id = rest[..end].trim();
        (!id.is_empty()).then(|| id.to_string())
    })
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
fn verify_windows_authenticode(
    install_root: &Path,
    path: &Path,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::{run_command_captured, ProcessCaptureConfig};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_authenticode_ps_script(path);
    let mut cmd = Command::new(powershell_executable());
    cmd.env_remove("PSModulePath")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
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
        Ok(report) => evaluate_authenticode_report_with_root(&report, pin, Some(install_root)),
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
    let bundle_id = std::fs::read(&plist_path)
        .ok()
        .and_then(|bytes| parse_plist_bundle_identifier(&bytes));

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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct WindowsStorePackageProbe {
    pub package_name: Option<String>,
    pub package_publisher: Option<String>,
    pub install_location: Option<String>,
    pub signature_kind: Option<String>,
    pub package_status: Option<String>,
    pub cat_status: Option<String>,
    pub cat_subject: Option<String>,
    pub cat_issuer: Option<String>,
}

fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy();
    raw.strip_prefix(r"\\?\")
        .unwrap_or(&raw)
        .trim_end_matches(['\\', '/'])
        .to_string()
}

fn normalize_windows_location_key(path_str: &str) -> String {
    path_str
        .trim()
        .strip_prefix(r"\\?\")
        .unwrap_or(path_str.trim())
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Build a PowerShell `ConstrainedLanguage`-compatible script that loads Windows PowerShell 5.1's
/// built-in `Microsoft.PowerShell.Security` and `Appx` modules by explicit system absolute paths
/// (immune to inherited PowerShell 7 `PSModulePath` `FormatXmlUpdateException`), queries
/// OS-registered AppX/Store package metadata (`Get-AppxPackage`) for `expected_package_name`
/// matching `package_root`, AND runs Authenticode verification on `AppxMetadata\CodeIntegrity.cat`.
pub fn build_windows_store_package_ps_script(
    expected_package_name: &str,
    package_root: &Path,
) -> String {
    let escaped_name = expected_package_name.replace('\'', "''");
    let clean_root = strip_windows_verbatim_prefix(package_root);
    let escaped_root = clean_root.replace('\'', "''");
    let cat_path = format!(r"{clean_root}\AppxMetadata\CodeIntegrity.cat");
    let escaped_cat = cat_path.replace('\'', "''");
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $securityModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Microsoft.PowerShell.Security\\Microsoft.PowerShell.Security.psd1'; \
         $appxModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; \
         Import-Module $securityModule -ErrorAction Stop; \
         Import-Module $appxModule -ErrorAction Stop; \
         $target = '{escaped_root}'; \
         $targetSlash = $target + '\\'; \
         $pkg = Get-AppxPackage -Name '{escaped_name}' | Where-Object {{ $_.InstallLocation -and ($_.InstallLocation -ieq $target -or $_.InstallLocation -ieq $targetSlash) }} | Select-Object -First 1; \
         $catSig = if (Test-Path -LiteralPath '{escaped_cat}') {{ Get-AuthenticodeSignature -LiteralPath '{escaped_cat}' }} else {{ $null }}; \
         $out = @{{ \
           PackageName = if ($pkg) {{ [string]$pkg.Name }} else {{ $null }}; \
           PackagePublisher = if ($pkg) {{ [string]$pkg.Publisher }} else {{ $null }}; \
           InstallLocation = if ($pkg) {{ [string]$pkg.InstallLocation }} else {{ $null }}; \
           SignatureKind = if ($pkg) {{ [string]$pkg.SignatureKind }} else {{ $null }}; \
           PackageStatus = if ($pkg) {{ [string]$pkg.Status }} else {{ $null }}; \
           CatStatus = if ($catSig) {{ [string]$catSig.Status }} else {{ $null }}; \
           CatSubject = if ($catSig -and $catSig.SignerCertificate) {{ [string]$catSig.SignerCertificate.Subject }} else {{ $null }}; \
           CatIssuer = if ($catSig -and $catSig.SignerCertificate) {{ [string]$catSig.SignerCertificate.Issuer }} else {{ $null }} \
         }}; \
         $out | ConvertTo-Json -Compress"
    )
}

pub fn parse_windows_store_package_json(stdout: &str) -> Result<WindowsStorePackageProbe, String> {
    let trimmed = stdout.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Err("Windows Store 包来源查询返回为空".into());
    }
    serde_json::from_str::<WindowsStorePackageProbe>(trimmed)
        .map_err(|e| format!("解析 Windows Store 包来源输出失败：{e}"))
}

/// Build a PowerShell 5.1 script that loads the system `Appx` module by explicit absolute path
/// (immune to inherited PowerShell 7 `PSModulePath`) and returns OS-registered `InstallLocation`
/// directories for healthy Store packages matching `expected_package_name`. Works even under
/// standard user accounts where listing `C:\Program Files\WindowsApps` returns Access Denied.
pub fn build_windows_store_discovery_ps_script(expected_package_name: &str) -> String {
    let escaped_name = expected_package_name.replace('\'', "''");
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $appxModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; \
         Import-Module $appxModule -ErrorAction Stop; \
         $locs = @(Get-AppxPackage -Name '{escaped_name}' | Where-Object {{ $_.InstallLocation -and ([string]$_.SignatureKind -ieq 'Store' -or [string]$_.SignatureKind -eq '3') -and ([string]$_.Status -ieq 'Ok' -or [string]$_.Status -eq '0') }} | ForEach-Object {{ [string]$_.InstallLocation }}); \
         @{{ Locations = $locs }} | ConvertTo-Json -Compress"
    )
}

pub fn parse_windows_store_discovery_json(stdout: &str) -> Result<Vec<PathBuf>, String> {
    let trimmed = stdout.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let val: serde_json::Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("解析 Windows Store 安装路径列表失败：{e}"))?;
    let mut out = Vec::new();
    match val.get("Locations") {
        Some(serde_json::Value::String(s)) => {
            let t = s.trim();
            if !t.is_empty() {
                out.push(PathBuf::from(t));
            }
        }
        Some(serde_json::Value::Array(arr)) => {
            for item in arr {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    let p = PathBuf::from(s);
                    if !out.iter().any(|existing| existing == &p) {
                        out.push(p);
                    }
                }
            }
        }
        _ => {}
    }
    Ok(out)
}

/// Evaluate OS-registered Store package metadata AND `AppxMetadata\CodeIntegrity.cat`
/// Marketplace signature against `pin`.
///
/// Strictly requires:
/// 1. OS-registered AppX package matching `expected_package_name`, `SignatureKind == Store`,
///    `Status == Ok`, `InstallLocation == package_root`, and `Publisher` matching `pin`'s
///    Marketplace subject anchor; AND
/// 2. `AppxMetadata\CodeIntegrity.cat` passes Authenticode (`Status == Valid`) signed by `pin`'s
///    primary Microsoft Store Marketplace publisher + Microsoft Marketplace CA issuer.
pub fn evaluate_windows_store_package_provenance(
    probe: &WindowsStorePackageProbe,
    package_root: &Path,
    expected_package_name: &str,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    if pin.windows_subject_exact.is_empty() {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }
    let Some(pkg_name) = probe
        .package_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return CodeSignatureStatus::UnsignedOrUnverified;
    };
    if !pkg_name.eq_ignore_ascii_case(expected_package_name) {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!(
                "Windows 商店包名称不匹配（期望 {expected_package_name}，实际 {pkg_name}）"
            ),
        };
    }

    let sig_kind = probe.signature_kind.as_deref().unwrap_or("").trim();
    if !(sig_kind.eq_ignore_ascii_case("Store") || sig_kind == "3") {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("包签名类型非官方商店签名（SignatureKind={sig_kind}）"),
        };
    }
    let pkg_status = probe.package_status.as_deref().unwrap_or("").trim();
    if !(pkg_status.eq_ignore_ascii_case("Ok") || pkg_status == "0") {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("商店包注册状态异常（Status={pkg_status}）"),
        };
    }

    let Some(reg_loc) = probe
        .install_location
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return CodeSignatureStatus::VerificationFailed {
            reason: "商店包缺少有效的系统登记 InstallLocation".into(),
        };
    };
    let expected_key = match std::fs::canonicalize(package_root) {
        Ok(c) => normalize_windows_location_key(&c.to_string_lossy()),
        Err(_) => normalize_windows_location_key(&package_root.to_string_lossy()),
    };
    let registered_key = match std::fs::canonicalize(reg_loc) {
        Ok(c) => normalize_windows_location_key(&c.to_string_lossy()),
        Err(_) => normalize_windows_location_key(reg_loc),
    };
    if registered_key != expected_key {
        return CodeSignatureStatus::VerificationFailed {
            reason:
                "目录路径与 Windows 系统登记的商店包安装根目录不一致，已拒绝信任 AppxBlockMap.xml"
                    .into(),
        };
    }

    let pkg_pub = probe.package_publisher.as_deref().unwrap_or("").trim();
    let pub_components = normalized_dn_components(pkg_pub);
    let pub_matches = pin
        .windows_subject_exact
        .iter()
        .any(|expected| pub_components.iter().any(|c| c == expected));
    if !pub_matches {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("商店包注册发布者不匹配预期锚点：{pkg_pub}"),
        };
    }

    let cat_status = probe.cat_status.as_deref().unwrap_or("").trim();
    if !cat_status.eq_ignore_ascii_case("Valid") {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("商店包目录签名 CodeIntegrity.cat 校验未通过（Status={cat_status}）"),
        };
    }
    let cat_subject = probe.cat_subject.as_deref().unwrap_or("").trim();
    let cat_issuer = probe.cat_issuer.as_deref().unwrap_or("").trim();
    let cat_subj_components = normalized_dn_components(cat_subject);
    let cat_iss_components = normalized_dn_components(cat_issuer);
    let cat_subj_ok = pin
        .windows_subject_exact
        .iter()
        .any(|expected| cat_subj_components.iter().any(|c| c == expected));
    let cat_iss_prefix_ok = pin
        .windows_issuer_required_prefixes
        .iter()
        .all(|prefix| cat_iss_components.iter().any(|c| c.starts_with(prefix)));
    let cat_iss_exact_ok = pin
        .windows_issuer_required_exact
        .iter()
        .all(|exact| cat_iss_components.iter().any(|c| c == exact));
    if !(cat_subj_ok && cat_iss_prefix_ok && cat_iss_exact_ok) {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!(
                "CodeIntegrity.cat 证书身份不匹配商店 Marketplace 锚点（Subject={cat_subject}；Issuer={cat_issuer}）"
            ),
        };
    }

    CodeSignatureStatus::VerifiedOfficial {
        publisher: format!("{} ({pkg_pub})", pin.display_name),
    }
}

#[cfg(windows)]
fn is_symlink_or_reparse(path: &Path) -> std::io::Result<bool> {
    use std::os::windows::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)?;
    Ok(meta.file_attributes() & 0x400 != 0)
}

#[cfg(windows)]
fn verify_windows_store_package_provenance(
    package_root: &Path,
    expected_package_name: &str,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::{run_command_captured, ProcessCaptureConfig};

    if pin.windows_subject_exact.is_empty() {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }
    let required_files = [
        package_root.join("AppxManifest.xml"),
        package_root.join("AppxBlockMap.xml"),
        package_root.join("AppxSignature.p7x"),
        package_root.join("AppxMetadata").join("CodeIntegrity.cat"),
    ];
    for req in &required_files {
        if !req.is_file() || is_symlink_or_reparse(req).unwrap_or(true) {
            return CodeSignatureStatus::UnsignedOrUnverified;
        }
    }

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_store_package_ps_script(expected_package_name, package_root);
    let mut cmd = Command::new(powershell_executable());
    cmd.env_remove("PSModulePath")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let cfg = ProcessCaptureConfig::default()
        .with_total_timeout(Duration::from_secs(20))
        .with_max_bytes(256 * 1024, 256 * 1024);
    let output = match run_command_captured(&mut cmd, &cfg) {
        Ok(out) => out,
        Err(err) => {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("执行 Windows 商店包来源核验失败：{err}"),
            };
        }
    };
    if !output.success {
        let stderr = output.stderr_text().trim().to_string();
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("Windows 商店包来源查询命令失败：{stderr}"),
        };
    }
    let stdout = output.stdout_text().trim().to_string();
    match parse_windows_store_package_json(&stdout) {
        Ok(probe) => evaluate_windows_store_package_provenance(
            &probe,
            package_root,
            expected_package_name,
            pin,
        ),
        Err(err) => CodeSignatureStatus::VerificationFailed { reason: err },
    }
}

#[cfg(windows)]
fn discover_windows_store_package_roots(expected_package_name: &str) -> Vec<PathBuf> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::{run_command_captured, ProcessCaptureConfig};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_store_discovery_ps_script(expected_package_name);
    let mut cmd = Command::new(powershell_executable());
    cmd.env_remove("PSModulePath")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let cfg = ProcessCaptureConfig::default()
        .with_total_timeout(Duration::from_secs(15))
        .with_max_bytes(128 * 1024, 128 * 1024);
    let Ok(output) = run_command_captured(&mut cmd, &cfg) else {
        return Vec::new();
    };
    if !output.success {
        return Vec::new();
    }
    parse_windows_store_discovery_json(output.stdout_text().trim()).unwrap_or_default()
}

impl SignatureVerifier for PlatformSignatureVerifier {
    fn verify_installation(
        &self,
        install_root: &Path,
        exe_path: Option<&Path>,
    ) -> CodeSignatureStatus {
        #[cfg(windows)]
        {
            match exe_path {
                Some(exe) if exe.is_file() => {
                    verify_windows_authenticode(install_root, exe, &self.pin)
                }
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

    fn verify_store_package_provenance(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> CodeSignatureStatus {
        #[cfg(windows)]
        {
            verify_windows_store_package_provenance(package_root, expected_package_name, &self.pin)
        }
        #[cfg(not(windows))]
        {
            let _ = (package_root, expected_package_name);
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }

    fn discover_store_package_roots(&self, expected_package_name: &str) -> Vec<PathBuf> {
        #[cfg(windows)]
        {
            discover_windows_store_package_roots(expected_package_name)
        }
        #[cfg(not(windows))]
        {
            let _ = expected_package_name;
            Vec::new()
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

        // Real binary (`bplist00`) Info.plist must ALSO parse cleanly!
        let mut bplist_bytes = Vec::new();
        let dict = plist::Dictionary::from_iter([(
            "CFBundleIdentifier",
            plist::Value::String("com.openai.codex".into()),
        )]);
        plist::Value::Dictionary(dict)
            .to_writer_binary(&mut bplist_bytes)
            .unwrap();
        assert!(bplist_bytes.starts_with(b"bplist"));
        assert_eq!(
            parse_plist_bundle_identifier(&bplist_bytes),
            Some("com.openai.codex".to_string())
        );
    }

    #[test]
    fn windows_authenticode_accepts_official_openai_opco_exe_and_blocks_wrong_product() {
        let pin = OfficialPublisherPin::openai_codex();
        let openai_exe = parse_authenticode_json(
            r#"{
              "status":"Valid",
              "statusMessage":"Signature verified.",
              "subject":"CN=\"OpenAI OpCo, LLC\", O=\"OpenAI OpCo, LLC\", L=San Francisco, S=California, C=US",
              "issuer":"CN=Microsoft ID Verified CS AOC CA 04, O=Microsoft Corporation, C=US",
              "thumbprint":"ABCDEF"
            }"#,
        )
        .unwrap();

        let tmp =
            std::env::temp_dir().join(format!("cca_sig_product_check_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let codex_dir = tmp.join("codex");
        let chatgpt_dir = tmp.join("chatgpt");
        std::fs::create_dir_all(&codex_dir).unwrap();
        std::fs::create_dir_all(&chatgpt_dir).unwrap();
        std::fs::write(
            codex_dir.join("AppxManifest.xml"),
            r#"<Package><Identity Name="OpenAI.Codex" Version="26.1120.5083.0" /></Package>"#,
        )
        .unwrap();
        std::fs::write(
            chatgpt_dir.join("AppxManifest.xml"),
            r#"<Package><Identity Name="OpenAI.ChatGPT-Desktop" Version="1.2026.1.0" /></Package>"#,
        )
        .unwrap();

        assert!(matches!(
            evaluate_authenticode_report_with_root(&openai_exe, &pin, Some(&codex_dir)),
            CodeSignatureStatus::VerifiedOfficial { .. }
        ));
        assert!(matches!(
            evaluate_authenticode_report_with_root(&openai_exe, &pin, Some(&chatgpt_dir)),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
        let _ = std::fs::remove_dir_all(&tmp);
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

    #[test]
    fn windows_store_package_provenance_requires_registered_store_root_and_marketplace_catalog() {
        let pin = OfficialPublisherPin::openai_codex();
        let pkg_root = Path::new(
            r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0",
        );

        let valid_probe = parse_windows_store_package_json(
            r#"{
              "PackageName":"OpenAI.Codex",
              "PackagePublisher":"CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B",
              "InstallLocation":"C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0",
              "SignatureKind":"Store",
              "PackageStatus":"Ok",
              "CatStatus":"Valid",
              "CatSubject":"CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B",
              "CatIssuer":"CN=Microsoft Marketplace CA G 024, OU=AOC, O=Microsoft Corporation, L=Redmond, S=Washington, C=US"
            }"#,
        )
        .unwrap();
        assert!(matches!(
            evaluate_windows_store_package_provenance(&valid_probe, pkg_root, "OpenAI.Codex", &pin),
            CodeSignatureStatus::VerifiedOfficial { .. }
        ));

        // 1. Forged/copied directory that is NOT the OS-registered Store InstallLocation MUST fail!
        let attacker_dir = Path::new(r"C:\Temp\FakeStoreCopy");
        assert!(matches!(
            evaluate_windows_store_package_provenance(
                &valid_probe,
                attacker_dir,
                "OpenAI.Codex",
                &pin
            ),
            CodeSignatureStatus::VerificationFailed { .. }
        ));

        // 2. Sideloaded / Developer package (`SignatureKind != Store`) MUST fail!
        let mut sideloaded = valid_probe.clone();
        sideloaded.signature_kind = Some("Developer".into());
        assert!(matches!(
            evaluate_windows_store_package_provenance(&sideloaded, pkg_root, "OpenAI.Codex", &pin),
            CodeSignatureStatus::VerificationFailed { .. }
        ));

        // 3. Invalid or non-Marketplace CodeIntegrity.cat MUST fail!
        let mut bad_cat = valid_probe.clone();
        bad_cat.cat_issuer = Some("CN=Rogue CA, O=Untrusted".into());
        assert!(matches!(
            evaluate_windows_store_package_provenance(&bad_cat, pkg_root, "OpenAI.Codex", &pin),
            CodeSignatureStatus::VerificationFailed { .. }
        ));

        // 4. Unregistered package (`PackageName = null`) stays `UnsignedOrUnverified`.
        let unregistered = parse_windows_store_package_json(r#"{"PackageName":null}"#).unwrap();
        assert!(matches!(
            evaluate_windows_store_package_provenance(
                &unregistered,
                pkg_root,
                "OpenAI.Codex",
                &pin
            ),
            CodeSignatureStatus::UnsignedOrUnverified
        ));

        // 5. OS-registered Store InstallLocation discovery script & parser handle single string,
        //    array, and empty outputs, and load Appx via explicit system path.
        let disc_script = build_windows_store_discovery_ps_script("OpenAI.Codex");
        assert!(
            disc_script.contains(r"System32\WindowsPowerShell\v1.0\Modules\Appx\Appx.psd1")
                && !disc_script.contains("Import-Module Appx"),
            "Store discovery script must use explicit system Appx.psd1 path: {disc_script}"
        );
        assert_eq!(
            parse_windows_store_discovery_json(
                r#"{"Locations":"C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0"}"#
            )
            .unwrap(),
            vec![PathBuf::from(
                r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0"
            )]
        );
        assert_eq!(
            parse_windows_store_discovery_json(
                r#"{"Locations":["C:\\Program Files\\WindowsApps\\A","C:\\Program Files\\WindowsApps\\B","C:\\Program Files\\WindowsApps\\A"]}"#
            )
            .unwrap(),
            vec![
                PathBuf::from(r"C:\Program Files\WindowsApps\A"),
                PathBuf::from(r"C:\Program Files\WindowsApps\B"),
            ]
        );
        assert!(parse_windows_store_discovery_json(r#"{"Locations":[]}"#)
            .unwrap()
            .is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn windows_store_and_authenticode_scripts_survive_inherited_ps7_module_path() {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        let exe = std::env::current_exe().expect("resolve current test binary");
        let store_script =
            build_windows_store_package_ps_script("OpenAI.Codex", Path::new(r"C:\Fake\Pkg"));
        assert!(
            store_script.contains(r"System32\WindowsPowerShell\v1.0\Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1"),
            "Store probe script must load Microsoft.PowerShell.Security via explicit system path: {store_script}"
        );
        assert!(
            store_script.contains(r"System32\WindowsPowerShell\v1.0\Modules\Appx\Appx.psd1"),
            "Store probe script must load Appx via explicit system path: {store_script}"
        );
        assert!(
            !store_script.contains("Import-Module Microsoft.PowerShell.Security")
                && !store_script.contains("Import-Module Appx"),
            "Store probe script must NEVER import modules by bare name: {store_script}"
        );

        // Simulate an inherited PowerShell 7 `PSModulePath` containing incompatible/corrupt
        // manifests for BOTH `Microsoft.PowerShell.Security` and `Appx` that would throw
        // `FormatXmlUpdateException` / load failure if imported by bare name.
        let tmp = std::env::temp_dir().join(format!(
            "cca_ps7_modpath_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let fake_sec = tmp.join("Microsoft.PowerShell.Security");
        let fake_appx = tmp.join("Appx");
        std::fs::create_dir_all(&fake_sec).unwrap();
        std::fs::create_dir_all(&fake_appx).unwrap();
        std::fs::write(
            fake_sec.join("Microsoft.PowerShell.Security.psd1"),
            "@{ ModuleVersion = '9.9.9'; FormatsToProcess = @('broken.ps1xml') }",
        )
        .unwrap();
        std::fs::write(fake_sec.join("broken.ps1xml"), "<Configuration><BROKEN").unwrap();
        std::fs::write(
            fake_appx.join("Appx.psd1"),
            "@{ ModuleVersion = '9.9.9'; FormatsToProcess = @('broken.ps1xml') }",
        )
        .unwrap();
        std::fs::write(fake_appx.join("broken.ps1xml"), "<Configuration><BROKEN").unwrap();

        // 1. Even with a poisoned `PSModulePath` explicitly injected into the child process,
        //    explicit system-path imports of BOTH `Microsoft.PowerShell.Security.psd1` and
        //    `Appx.psd1` plus Authenticode probing MUST succeed cleanly!
        let auth_script = build_windows_authenticode_ps_script(&exe);
        let probe_both = format!(
            "$ErrorActionPreference = 'Stop'; \
             $appxModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; \
             Import-Module $appxModule -ErrorAction Stop; \
             {auth_script}"
        );
        let out = Command::new(powershell_executable())
            .env("PSModulePath", &tmp)
            .args(["-NoProfile", "-NonInteractive", "-Command", &probe_both])
            .creation_flags(0x0800_0000)
            .output()
            .expect("spawn powershell with poisoned PSModulePath");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "Explicit system module imports must survive poisoned PSModulePath! stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report = parse_authenticode_json(String::from_utf8_lossy(&out.stdout).trim())
            .expect("parse Authenticode JSON under poisoned PSModulePath");
        assert!(!report.status.is_empty());
    }
}
