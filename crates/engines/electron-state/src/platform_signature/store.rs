use super::*;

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
    let p7x_path = format!(r"{clean_root}\AppxSignature.p7x");
    let escaped_p7x = p7x_path.replace('\'', "''");
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $securityModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Microsoft.PowerShell.Security\\Microsoft.PowerShell.Security.psd1'; \
         $appxModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; \
         Import-Module $securityModule -ErrorAction Stop; \
         Import-Module $appxModule -ErrorAction Stop; \
         $target = '{escaped_root}'; \
         $targetSlash = $target + '\\'; \
         $pkg = Get-AppxPackage -Name '{escaped_name}' | Where-Object {{ $_.InstallLocation -and ($_.InstallLocation -ieq $target -or $_.InstallLocation -ieq $targetSlash) }} | Select-Object -First 1; \
         $isDev = $pkg -and ([string]$pkg.SignatureKind -ieq 'Developer' -or [string]$pkg.SignatureKind -eq '4'); \
         $isStore = $pkg -and ([string]$pkg.SignatureKind -ieq 'Store' -or [string]$pkg.SignatureKind -eq '3'); \
         $sigTarget = if ($isStore -and (Test-Path -LiteralPath '{escaped_cat}')) {{ '{escaped_cat}' }} elseif ($isDev -and (Test-Path -LiteralPath '{escaped_p7x}')) {{ '{escaped_p7x}' }} else {{ $null }}; \
         $catSig = if ($sigTarget) {{ Get-AuthenticodeSignature -LiteralPath $sigTarget }} else {{ $null }}; \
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
    build_windows_store_discovery_ps_script_with_options(expected_package_name, false)
}

pub fn build_windows_store_discovery_ps_script_with_options(
    expected_package_name: &str,
    allow_developer_msix: bool,
) -> String {
    let escaped_name = expected_package_name.replace('\'', "''");
    let sig_filter = if allow_developer_msix {
        "([string]$_.SignatureKind -ieq 'Store' -or [string]$_.SignatureKind -eq '3' -or [string]$_.SignatureKind -ieq 'Developer' -or [string]$_.SignatureKind -eq '4')"
    } else {
        "([string]$_.SignatureKind -ieq 'Store' -or [string]$_.SignatureKind -eq '3')"
    };
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $appxModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; \
         Import-Module $appxModule -ErrorAction Stop; \
         $locs = @(Get-AppxPackage -Name '{escaped_name}' | Where-Object {{ $_.InstallLocation -and {sig_filter} -and ([string]$_.Status -ieq 'Ok' -or [string]$_.Status -eq '0') }} | ForEach-Object {{ [string]$_.InstallLocation }}); \
         @{{ Locations = $locs }} | ConvertTo-Json -Compress"
    )
}

/// Verify that a signed MSIX `AppxSignature.p7x` blob (`PKCX` + PKCS#7 DER `SignedData`)
/// cryptographically binds `AppxBlockMap.xml` by containing `AXBM || sha256(AppxBlockMap.xml)`
/// inside the authenticated `SPC_INDIRECT_DATA_CONTENT` `APPX` digest table.
pub fn verify_p7x_bytes_bind_blockmap_sha256(
    p7x_bytes: &[u8],
    blockmap_sha256_hex: &str,
) -> Result<(), String> {
    if !p7x_bytes.starts_with(b"PKCX") {
        return Err("AppxSignature.p7x 缺少有效 PKCX 魔数头".into());
    }
    if blockmap_sha256_hex.len() != 64 {
        return Err("AppxBlockMap.xml SHA-256 摘要长度无效".into());
    }
    let mut expected_raw = [0u8; 32];
    for (idx, chunk) in blockmap_sha256_hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .enumerate()
    {
        let s = std::str::from_utf8(chunk).map_err(|_| "无效的十六进制摘要".to_string())?;
        expected_raw[idx] =
            u8::from_str_radix(s, 16).map_err(|_| "无效的十六进制摘要".to_string())?;
    }
    // OID 1.3.6.1.4.1.311.2.1.4 (SPC_INDIRECT_DATA_CONTENT)
    const SPC_INDIRECT_DATA_OID: &[u8] = &[
        0x06, 0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x01, 0x04,
    ];
    let oid_pos = p7x_bytes
        .windows(SPC_INDIRECT_DATA_OID.len())
        .position(|w| w == SPC_INDIRECT_DATA_OID)
        .ok_or_else(|| "AppxSignature.p7x 缺少 SPC_INDIRECT_DATA_CONTENT 签名载荷".to_string())?;
    let payload_window = &p7x_bytes[oid_pos..p7x_bytes.len().min(oid_pos + 1024)];
    let appx_pos = payload_window
        .windows(4)
        .position(|w| w == b"APPX")
        .ok_or_else(|| "AppxSignature.p7x 签名载荷缺少 APPX 摘要表".to_string())?;
    let table_window = &payload_window[appx_pos..payload_window.len().min(appx_pos + 320)];
    let mut needle = [0u8; 36];
    needle[..4].copy_from_slice(b"AXBM");
    needle[4..].copy_from_slice(&expected_raw);
    if !table_window.windows(needle.len()).any(|w| w == needle) {
        return Err("AppxSignature.p7x 中的 AXBM 签名摘要与当前 AppxBlockMap.xml 不一致".into());
    }
    Ok(())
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
    let supports_store = !pin.windows_subject_exact.is_empty();
    let supports_developer =
        pin.windows_allow_developer_msix && !pin.windows_subject_required_components.is_empty();
    if !supports_store && !supports_developer {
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
    let is_store_sig = sig_kind.eq_ignore_ascii_case("Store") || sig_kind == "3";
    let is_dev_sig = sig_kind.eq_ignore_ascii_case("Developer") || sig_kind == "4";
    if !((is_store_sig && supports_store) || (is_dev_sig && supports_developer)) {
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
    let pub_matches = if is_store_sig {
        pin.windows_subject_exact
            .iter()
            .any(|expected| pub_components.iter().any(|c| c == expected))
    } else {
        pin.windows_subject_required_components
            .iter()
            .all(|req| pub_components.iter().any(|c| c == req))
    };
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
    let cat_subj_ok = if is_store_sig {
        pin.windows_subject_exact
            .iter()
            .any(|expected| cat_subj_components.iter().any(|c| c == expected))
    } else {
        pin.windows_subject_required_components
            .iter()
            .all(|req| cat_subj_components.iter().any(|c| c == req))
    };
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
use fs_guard::is_symlink_or_reparse;

#[cfg(windows)]
pub(super) fn verify_windows_store_package_provenance(
    package_root: &Path,
    expected_package_name: &str,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::{run_command_captured, ProcessCaptureConfig};

    let supports_store = !pin.windows_subject_exact.is_empty();
    let supports_developer =
        pin.windows_allow_developer_msix && !pin.windows_subject_required_components.is_empty();
    if !supports_store && !supports_developer {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }
    let mut required_files = vec![
        package_root.join("AppxManifest.xml"),
        package_root.join("AppxBlockMap.xml"),
        package_root.join("AppxSignature.p7x"),
    ];
    if !supports_developer {
        required_files.push(package_root.join("AppxMetadata").join("CodeIntegrity.cat"));
    }
    for req in &required_files {
        if !req.is_file() || is_symlink_or_reparse(req).unwrap_or(true) {
            return CodeSignatureStatus::UnsignedOrUnverified;
        }
    }
    let cat_path = package_root.join("AppxMetadata").join("CodeIntegrity.cat");
    if cat_path.try_exists().unwrap_or(false) && is_symlink_or_reparse(&cat_path).unwrap_or(true) {
        return CodeSignatureStatus::VerificationFailed {
            reason: "CodeIntegrity.cat 为不安全的符号链接".into(),
        };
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
        Ok(probe) => {
            let status = evaluate_windows_store_package_provenance(
                &probe,
                package_root,
                expected_package_name,
                pin,
            );
            let is_dev_sig = probe
                .signature_kind
                .as_deref()
                .map(str::trim)
                .is_some_and(|k| k.eq_ignore_ascii_case("Developer") || k == "4");
            if matches!(status, CodeSignatureStatus::VerifiedOfficial { .. }) && is_dev_sig {
                let p7x_path = package_root.join("AppxSignature.p7x");
                let bm_path = package_root.join("AppxBlockMap.xml");
                let p7x_meta = match std::fs::metadata(&p7x_path) {
                    Ok(m) if m.len() <= 2 * 1024 * 1024 => m,
                    _ => {
                        return CodeSignatureStatus::VerificationFailed {
                            reason: "AppxSignature.p7x 不可读或体积异常".into(),
                        };
                    }
                };
                let _ = p7x_meta;
                let (Ok(p7x_bytes), Ok(bm_bytes)) =
                    (std::fs::read(&p7x_path), std::fs::read(&bm_path))
                else {
                    return CodeSignatureStatus::VerificationFailed {
                        reason: "无法读取 AppxSignature.p7x 或 AppxBlockMap.xml".into(),
                    };
                };
                let bm_sha = tx_engine::sha256_hex(&bm_bytes);
                if let Err(reason) = verify_p7x_bytes_bind_blockmap_sha256(&p7x_bytes, &bm_sha) {
                    return CodeSignatureStatus::VerificationFailed { reason };
                }
            }
            status
        }
        Err(err) => CodeSignatureStatus::VerificationFailed { reason: err },
    }
}

#[cfg(windows)]
pub(super) fn discover_windows_store_package_roots(
    expected_package_name: &str,
    allow_developer_msix: bool,
) -> Vec<PathBuf> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::{run_command_captured, ProcessCaptureConfig};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = build_windows_store_discovery_ps_script_with_options(
        expected_package_name,
        allow_developer_msix,
    );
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

#[cfg(test)]
mod p7x_and_discovery_tests {
    use super::*;

    #[test]
    fn verify_p7x_bytes_binds_exact_axbm_blockmap_digest_and_rejects_forgery() {
        let blockmap_sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let mut digest_bytes = [0u8; 32];
        for (i, chunk) in blockmap_sha
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
        {
            digest_bytes[i] = u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap();
        }
        let mut p7x = Vec::new();
        p7x.extend_from_slice(b"PKCX");
        p7x.extend_from_slice(&[0x30, 0x82, 0x01, 0x00]);
        // SPC_INDIRECT_DATA_CONTENT OID 1.3.6.1.4.1.311.2.1.4
        p7x.extend_from_slice(&[
            0x06, 0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x01, 0x04,
        ]);
        p7x.extend_from_slice(b"APPX");
        p7x.extend_from_slice(b"AXPC");
        p7x.extend_from_slice(&[0xAA; 32]);
        p7x.extend_from_slice(b"AXBM");
        p7x.extend_from_slice(&digest_bytes);

        assert!(verify_p7x_bytes_bind_blockmap_sha256(&p7x, blockmap_sha).is_ok());

        // Mismatched blockmap hash must fail
        let wrong_sha = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        assert!(verify_p7x_bytes_bind_blockmap_sha256(&p7x, wrong_sha).is_err());

        // Missing PKCX header must fail
        let mut bad_magic = p7x.clone();
        bad_magic[0] = b'X';
        assert!(verify_p7x_bytes_bind_blockmap_sha256(&bad_magic, blockmap_sha).is_err());
    }

    #[test]
    fn windows_store_discovery_script_gates_developer_signature_kind_per_app() {
        let store_only =
            build_windows_store_discovery_ps_script_with_options("OpenAI.Codex", false);
        assert!(store_only.contains("SignatureKind -eq '3'"));
        assert!(!store_only.contains("SignatureKind -eq '4'"));
        assert!(!store_only.contains("'Developer'"));

        let claude_dev = build_windows_store_discovery_ps_script_with_options("Claude", true);
        assert!(claude_dev.contains("SignatureKind -eq '3'"));
        assert!(claude_dev.contains("SignatureKind -eq '4'"));
        assert!(claude_dev.contains("'Developer'"));

        let verify_dev = build_windows_store_package_ps_script(
            "Claude",
            Path::new(r"C:\Program Files\WindowsApps\Claude_18.35363.2.0_x64__pzs8sxrjxfjjc"),
        );
        assert!(verify_dev.contains("AppxSignature.p7x"));
        assert!(verify_dev.contains("CodeIntegrity.cat"));
        assert!(!verify_dev.contains("Claude.exe"));
    }
}
