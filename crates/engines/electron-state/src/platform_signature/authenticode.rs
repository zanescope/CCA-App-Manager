use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticodeProbeOutput {
    pub status: String,
    pub status_message: String,
    pub subject: String,
    pub issuer: String,
    pub thumbprint: String,
    #[serde(default)]
    pub product_name: String,
    #[serde(default)]
    pub product_version: String,
}

/// Parse an X.500 / RFC 4514 Distinguished Name respecting quoted values containing commas
/// (such as `CN="OpenAI OpCo, LLC", O="OpenAI OpCo, LLC", L=San Francisco, S=California, C=US`),
/// returning normalized lowercase `key=value` components with surrounding quotes stripped.
pub(super) fn normalized_dn_components(dn: &str) -> Vec<String> {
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
    asar_core::appx_identity_attribute(manifest_xml, "Name")
}

/// Verify that an installation root belongs to the pinned Windows product (defending against
/// cross-product confusion when one publisher like `OpenAI OpCo, LLC` signs multiple products).
pub fn verify_windows_product_identity(
    install_root: &Path,
    pin: &OfficialPublisherPin,
) -> std::result::Result<(), String> {
    check_product(install_root, pin).map_err(|reason| reason.to_string())
}

#[derive(Debug, thiserror::Error)]
enum ProductError {
    #[error("{0}")]
    Mismatch(String),
    #[error("产品元数据暂时无法读取，请稍后重试。")]
    Unavailable,
}

impl From<asar_core::AsarError> for ProductError {
    fn from(value: asar_core::AsarError) -> Self {
        match value {
            asar_core::AsarError::Io(_) => Self::Unavailable,
            _ => Self::Mismatch("无法从 app.asar 解析有效的产品元数据。".into()),
        }
    }
}

fn product_file(path: &Path) -> Result<Option<PathBuf>, ProductError> {
    let path = tx_engine::checked_path(path).map_err(|error| match error {
        tx_engine::TxError::Io(_) => ProductError::Unavailable,
        _ => ProductError::Mismatch("产品文件路径不安全。".into()),
    })?;
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(ProductError::Unavailable),
        Ok(metadata)
            if metadata.is_file()
                && !fs_guard::is_redirect(&path, &metadata)
                    .map_err(|_| ProductError::Unavailable)? =>
        {
            Ok(Some(path))
        }
        Ok(_) => Err(ProductError::Mismatch(
            "产品文件必须为非重定向的普通文件。".into(),
        )),
    }
}

fn check_product(install_root: &Path, pin: &OfficialPublisherPin) -> Result<(), ProductError> {
    use ProductError::Mismatch;
    if let Some(ref expected) = pin.windows_expected_appx_identity {
        if let Some(path) = product_file(&install_root.join("AppxManifest.xml"))? {
            let xml = std::fs::read_to_string(path).map_err(|_| ProductError::Unavailable)?;
            let actual = extract_xml_identity_name(&xml)
                .ok_or_else(|| Mismatch("AppxManifest.xml 缺少 Identity Name 字段".into()))?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(Mismatch(format!(
                    "Windows 包产品身份不匹配：实际 {actual}，期望 {expected}"
                )));
            }
        }
    }
    // A matching adjacent manifest cannot stand in for the product itself.
    if let Some(ref expected_marker) = pin.windows_expected_package_marker {
        let mut found = false;
        for relative in ["resources/app.asar", "app/resources/app.asar"] {
            let Some(asar_path) = product_file(&install_root.join(relative))? else {
                continue;
            };
            found = true;
            let parsed = asar_core::open_header(&asar_path)?;
            let pkg_raw = parsed.read_entry_utf8("package.json")?;
            let pkg: serde_json::Value = serde_json::from_str(&pkg_raw)
                .map_err(|_| Mismatch("无法解析 package.json。".into()))?;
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
                return Err(Mismatch(format!(
                    "产品元数据与受信锚点不匹配（name='{name}', productName='{product}', 期望包含 '{marker}'）"
                )));
            }
        }
        if !found {
            return Err(Mismatch("缺少核对 Windows 产品身份所需的 app.asar".into()));
        }
    }

    Ok(())
}

// An unfamiliar SignatureStatus is not a completed signer verdict.
pub(super) fn incomplete_signature(status: &str, subject: &str, issuer: &str) -> bool {
    let status = status.trim();
    if status.eq_ignore_ascii_case("Valid") {
        return subject.trim().is_empty() || issuer.trim().is_empty();
    }
    ![
        "NotSigned",
        "HashMismatch",
        "NotTrusted",
        "NotSupportedFileFormat",
        "Incompatible",
    ]
    .iter()
    .any(|name| status.eq_ignore_ascii_case(name))
}

/// Parse JSON output emitted by `build_windows_authenticode_ps_script`.
pub fn parse_authenticode_json(json: &str) -> std::result::Result<AuthenticodeProbeOutput, String> {
    parse_authenticode_with_format_check(json, || false)
}

pub(super) fn parse_authenticode_with_format_check(
    json: &str,
    unsupported_format: impl FnOnce() -> bool,
) -> std::result::Result<AuthenticodeProbeOutput, String> {
    let val: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("无法解析 Authenticode JSON 输出: {e}"))?;
    let field = |k: &str| {
        val.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let mut status = field("status");
    // Windows PowerShell may report UnknownError for an unsupported file.
    // Only a complete, signer-less response and the matching native status
    // can establish a definitive rejection. Never use a localized message
    // or a successful second check to promote an indeterminate result.
    if status.eq_ignore_ascii_case("UnknownError")
        && ["subject", "issuer", "thumbprint"]
            .iter()
            .all(|name| val.get(name).and_then(|v| v.as_str()) == Some(""))
        && unsupported_format()
    {
        status = "NotSupportedFileFormat".into();
    }
    if incomplete_signature(&status, &field("subject"), &field("issuer"))
        || (status.eq_ignore_ascii_case("Valid") && field("thumbprint").is_empty())
    {
        return Err("Authenticode 未返回完整的签名结论".into());
    }
    Ok(AuthenticodeProbeOutput {
        status,
        status_message: field("statusMessage"),
        subject: field("subject"),
        issuer: field("issuer"),
        thumbprint: field("thumbprint"),
        product_name: field("productName"),
        product_version: field("productVersion"),
    })
}

/// Evaluate a Windows Authenticode probe result against a pinned `OfficialPublisherPin`,
/// optionally corroborating installation product identity when a shared-vendor profile matches.
pub fn evaluate_authenticode_report_with_root(
    report: &AuthenticodeProbeOutput,
    pin: &OfficialPublisherPin,
    install_root: Option<&Path>,
) -> CodeSignatureStatus {
    if incomplete_signature(&report.status, &report.subject, &report.issuer)
        || (report.status.eq_ignore_ascii_case("Valid") && report.thumbprint.trim().is_empty())
    {
        return CodeSignatureStatus::VerificationUnavailable {
            reason: "Authenticode 未返回完整的签名结论".into(),
        };
    }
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

    // Standalone installers and Store packages have their own identity
    // checks. Installed hosts must check their marker on both signing paths.
    let verified = |publisher: String, require_identity: bool| {
        if let Some(root) = install_root
            .filter(|_| require_identity || pin.windows_expected_package_marker.is_some())
        {
            if let Err(error) = check_product(root, pin) {
                return match error {
                    ProductError::Mismatch(reason) => {
                        CodeSignatureStatus::VerificationFailed { reason }
                    }
                    ProductError::Unavailable => CodeSignatureStatus::VerificationUnavailable {
                        reason: error.to_string(),
                    },
                };
            }
        }
        CodeSignatureStatus::VerifiedOfficial { publisher }
    };
    if matches_windows_profile(
        &subject_norm,
        &subject_parts,
        &issuer_parts,
        &pin.windows_subject_exact,
        &pin.windows_subject_required_components,
        &pin.windows_issuer_required_prefixes,
        &pin.windows_issuer_required_exact,
    ) {
        return verified(format!("{} ({})", pin.display_name, report.subject), false);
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
            return verified(
                format!(
                    "{} - {} ({})",
                    pin.display_name, profile.label, report.subject
                ),
                profile.require_product_identity,
            );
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
$info = (Get-Item -LiteralPath {quoted_path}).VersionInfo
@{{
  productName = [string]$info.ProductName
  productVersion = [string]$info.ProductVersion
  status = [string]$sig.Status
  statusMessage = [string]$sig.StatusMessage
  subject = if ($sig.SignerCertificate) {{ [string]$sig.SignerCertificate.Subject }} else {{ '' }}
  issuer = if ($sig.SignerCertificate) {{ [string]$sig.SignerCertificate.Issuer }} else {{ '' }}
  thumbprint = if ($sig.SignerCertificate) {{ [string]$sig.SignerCertificate.Thumbprint }} else {{ '' }}
}} | ConvertTo-Json -Compress"#,
        quoted_path = ps_single_quote(&path.to_string_lossy())
    )
}

#[cfg(windows)]
pub(super) fn powershell_executable() -> std::path::PathBuf {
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
pub fn probe_windows_authenticode(
    path: &Path,
) -> std::result::Result<AuthenticodeProbeOutput, String> {
    probe_authenticode(path, None).map_err(|err| err.to_string())
}

#[cfg(windows)]
pub fn probe_windows_authenticode_with_timeout(
    path: &Path,
    timeout: std::time::Duration,
) -> std::io::Result<AuthenticodeProbeOutput> {
    probe_authenticode(path, Some(timeout))
}

#[cfg(windows)]
fn probe_authenticode(
    path: &Path,
    timeout: Option<std::time::Duration>,
) -> std::io::Result<AuthenticodeProbeOutput> {
    use std::io::{Error, ErrorKind};
    use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};
    use std::process::{Command, Stdio};
    use tx_engine::ProcessCaptureConfig;

    // Preserve the same on-disk input while waiting and across a full retry.
    // Keep the handle read-only, never promote it to a mutation target.
    let _input = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .map_err(|e| Error::new(e.kind(), "无法固定待校验文件，请检查文件是否正被替换"))?;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_authenticode_ps_script(path);
    let mut cmd = Command::new(powershell_executable());
    cmd.env_remove("PSModulePath")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let cfg = ProcessCaptureConfig::default()
        .with_total_timeout(timeout.unwrap_or(std::time::Duration::from_secs(20)))
        .with_max_bytes(256 * 1024, 256 * 1024);
    let output = if timeout.is_some() {
        super::probe::capture_once(&mut cmd, &cfg)?
    } else {
        super::probe::capture(&mut cmd, &cfg)?
    };
    if !output.success {
        return Err(Error::other(format!(
            "Authenticode 进程异常退出，退出码 {:?}",
            output.exit_code
        )));
    }
    let stdout = output.stdout_text().trim().to_string();
    parse_authenticode_with_format_check(&stdout, || {
        native_trust_status(path)
            == Some(windows_sys::Win32::Foundation::TRUST_E_SUBJECT_FORM_UNKNOWN)
    })
    .map_err(|err| Error::new(ErrorKind::InvalidData, err))
}

#[cfg(windows)]
pub(super) fn verify_windows_authenticode(
    install_root: &Path,
    path: &Path,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    match probe_windows_authenticode(path) {
        Ok(report) => evaluate_authenticode_report_with_root(&report, pin, Some(install_root)),
        Err(reason) => CodeSignatureStatus::VerificationUnavailable { reason },
    }
}

/// Fast, in-process Windows Authenticode signature verification using Win32 `WinVerifyTrust`
/// (`WINTRUST_ACTION_GENERIC_VERIFY_V2`). Used for verifying post-pack dual-signed PE binaries
/// inside `app.asar.unpacked/` without spawning PowerShell or blocking on online CRL/OCSP lookups.
#[cfg(windows)]
pub fn verify_windows_pe_wintrust(path: &Path) -> bool {
    native_trust_status(path) == Some(0)
}

#[cfg(windows)]
pub(super) fn native_trust_status(path: &Path) -> Option<i32> {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Security::WinTrust::{
        WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
        WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    let file = File::open(path).ok()?;
    let display = path.to_string_lossy();
    let trimmed = display.strip_prefix(r"\\?\").unwrap_or(&display);
    let chosen: &OsStr = if trimmed.encode_utf16().count() < 260 {
        OsStr::new(trimmed)
    } else {
        path.as_os_str()
    };
    let wide: Vec<u16> = chosen.encode_wide().chain(std::iter::once(0)).collect();

    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        hFile: file.as_raw_handle(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut trust_data: WINTRUST_DATA = unsafe { std::mem::zeroed() };
    trust_data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
    trust_data.dwUIChoice = WTD_UI_NONE;
    trust_data.fdwRevocationChecks = WTD_REVOKE_NONE;
    trust_data.dwUnionChoice = WTD_CHOICE_FILE;
    trust_data.Anonymous = WINTRUST_DATA_0 {
        pFile: &mut file_info,
    };
    trust_data.dwStateAction = WTD_STATEACTION_VERIFY;
    trust_data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;

    let mut action_guid = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: `trust_data` and `file_info` are properly initialized, live across both
    // `WinVerifyTrust` calls, and `hFile` remains open until after `WTD_STATEACTION_CLOSE`.
    let status = unsafe {
        WinVerifyTrust(
            INVALID_HANDLE_VALUE,
            &mut action_guid,
            (&mut trust_data as *mut WINTRUST_DATA).cast(),
        )
    };
    trust_data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        let _ = WinVerifyTrust(
            INVALID_HANDLE_VALUE,
            &mut action_guid,
            (&mut trust_data as *mut WINTRUST_DATA).cast(),
        );
    }
    Some(status)
}
