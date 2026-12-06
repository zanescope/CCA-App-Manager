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
    let app_exe_path = format!(r"{clean_root}\app\{expected_package_name}.exe");
    let escaped_app_exe = app_exe_path.replace('\'', "''");
    let root_exe_path = format!(r"{clean_root}\{expected_package_name}.exe");
    let escaped_root_exe = root_exe_path.replace('\'', "''");
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $securityModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Microsoft.PowerShell.Security\\Microsoft.PowerShell.Security.psd1'; \
         $appxModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; \
         Import-Module $securityModule -ErrorAction Stop; \
         Import-Module $appxModule -ErrorAction Stop; \
         $target = '{escaped_root}'; \
         $targetSlash = $target + '\\'; \
         $pkg = Get-AppxPackage -Name '{escaped_name}' | Where-Object {{ $_.InstallLocation -and ($_.InstallLocation -ieq $target -or $_.InstallLocation -ieq $targetSlash) }} | Select-Object -First 1; \
         $sigTarget = if (Test-Path -LiteralPath '{escaped_cat}') {{ '{escaped_cat}' }} elseif (Test-Path -LiteralPath '{escaped_app_exe}') {{ '{escaped_app_exe}' }} elseif (Test-Path -LiteralPath '{escaped_root_exe}') {{ '{escaped_root_exe}' }} else {{ $null }}; \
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
pub(super) fn discover_windows_store_package_roots(expected_package_name: &str) -> Vec<PathBuf> {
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
