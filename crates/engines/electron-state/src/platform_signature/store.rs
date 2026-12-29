use super::*;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct WindowsStorePackageProbe {
    // An explicit null means that Get-AppxPackage found no registration.
    // A missing key is an incomplete response from the verification tool.
    #[serde(deserialize_with = "Option::deserialize")]
    pub package_name: Option<String>,
    pub package_family_name: Option<String>,
    pub package_version: Option<String>,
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
           PackageFamilyName = if ($pkg) {{ [string]$pkg.PackageFamilyName }} else {{ $null }}; \
           PackageVersion = if ($pkg) {{ [string]$pkg.Version }} else {{ $null }}; \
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

fn incomplete_signature(status: &str, subject: &str, issuer: &str) -> bool {
    let status = status.trim();
    status.is_empty()
        || status.eq_ignore_ascii_case("UnknownError")
        || (status.eq_ignore_ascii_case("Valid")
            && (subject.trim().is_empty() || issuer.trim().is_empty()))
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
    let cat_subject = probe.cat_subject.as_deref().unwrap_or("").trim();
    let cat_issuer = probe.cat_issuer.as_deref().unwrap_or("").trim();
    if incomplete_signature(cat_status, cat_subject, cat_issuer) {
        return CodeSignatureStatus::VerificationUnavailable {
            reason: "Windows 商店包目录签名校验未返回确定结果，请稍后重试。".into(),
        };
    }
    if !cat_status.eq_ignore_ascii_case("Valid") {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("商店包目录签名 CodeIntegrity.cat 校验未通过（Status={cat_status}）"),
        };
    }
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

use fs_guard::is_symlink_or_reparse;

fn unescape_basic_xml_entities(raw: &str) -> String {
    raw.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn extract_identity_attr(manifest_xml: &str, attr: &str) -> Option<String> {
    let lower = manifest_xml.to_ascii_lowercase();
    let start = lower.find("<identity")?;
    let end = lower[start..].find('>')? + start;
    let tag = &manifest_xml[start..=end];
    let tag_lower = &lower[start..=end];
    let needle = format!("{}=\"", attr.to_ascii_lowercase());
    let mut from = 0usize;
    while let Some(rel) = tag_lower[from..].find(&needle) {
        let pos = from + rel;
        let boundary_ok = pos == 0
            || tag.as_bytes()[pos - 1].is_ascii_whitespace()
            || tag.as_bytes()[pos - 1] == b'<';
        if boundary_ok {
            let val_start = pos + needle.len();
            let val_end = tag[val_start..].find('"')? + val_start;
            let decoded = unescape_basic_xml_entities(tag[val_start..val_end].trim());
            return (!decoded.is_empty()).then_some(decoded);
        }
        from = pos + 1;
    }
    None
}

/// Evaluate an extracted MSIX `AppxSignature.p7x` Authenticode report and `AppxManifest.xml`
/// `<Identity Publisher="..."/>` against `pin` (strictly Store Marketplace pin, or Developer MSIX
/// pin only when `pin.windows_allow_developer_msix` is true; NEVER `windows_additional_profiles`).
pub fn evaluate_extracted_msix_signature_report(
    report: &AuthenticodeProbeOutput,
    manifest_publisher: &str,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    let supports_store = !pin.windows_subject_exact.is_empty();
    let supports_developer =
        pin.windows_allow_developer_msix && !pin.windows_subject_required_components.is_empty();
    if !supports_store && !supports_developer {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }
    if report.status.eq_ignore_ascii_case("NotSigned") {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }
    if incomplete_signature(&report.status, &report.subject, &report.issuer)
        || (report.status.eq_ignore_ascii_case("Valid") && report.thumbprint.trim().is_empty())
    {
        return CodeSignatureStatus::VerificationUnavailable {
            reason: "MSIX AppxSignature.p7x 签名校验未返回确定结果，请稍后重试。".into(),
        };
    }
    if !report.status.eq_ignore_ascii_case("Valid") {
        let msg = if report.status_message.is_empty() {
            report.status.clone()
        } else {
            format!("{} ({})", report.status, report.status_message)
        };
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("MSIX AppxSignature.p7x 签名未通过校验：{msg}"),
        };
    }

    let subj_components = normalized_dn_components(&report.subject);
    let iss_components = normalized_dn_components(&report.issuer);
    let pub_components = normalized_dn_components(manifest_publisher);

    let iss_prefix_ok = pin
        .windows_issuer_required_prefixes
        .iter()
        .all(|prefix| iss_components.iter().any(|c| c.starts_with(prefix)));
    let iss_exact_ok = pin
        .windows_issuer_required_exact
        .iter()
        .all(|exact| iss_components.iter().any(|c| c == exact));
    if !(iss_prefix_ok && iss_exact_ok) {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!(
                "MSIX AppxSignature.p7x 签发者不在受信锚点内（Issuer={}）",
                report.issuer
            ),
        };
    }

    let store_ok = supports_store
        && pin
            .windows_subject_exact
            .iter()
            .any(|expected| subj_components.iter().any(|c| c == expected))
        && pin
            .windows_subject_exact
            .iter()
            .any(|expected| pub_components.iter().any(|c| c == expected));
    let dev_ok = supports_developer
        && pin
            .windows_subject_required_components
            .iter()
            .all(|req| subj_components.iter().any(|c| c == req))
        && pin
            .windows_subject_required_components
            .iter()
            .all(|req| pub_components.iter().any(|c| c == req));

    if !(store_ok || dev_ok) {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!(
                "MSIX 签名发布者与清单位点不匹配（Subject={}；ManifestPublisher={}）",
                report.subject, manifest_publisher
            ),
        };
    }

    CodeSignatureStatus::VerifiedOfficial {
        publisher: format!("{} ({})", pin.display_name, report.subject.trim()),
    }
}

/// Cryptographically verify a standalone extracted MSIX directory (`AppxManifest.xml` +
/// `AppxBlockMap.xml` + `AppxSignature.p7x`) using an injectable Authenticode probe on
/// `AppxSignature.p7x`:
/// 1. `AppxManifest.xml` confirms `<Identity Name="<expected_package_name>">`;
/// 2. `AppxManifest.xml` matches `AppxBlockMap.xml` 64 KiB block hashes;
/// 3. `AppxSignature.p7x` binds `AppxBlockMap.xml`'s exact SHA-256 via `AXBM`;
/// 4. `AppxSignature.p7x` passes Authenticode (`Valid`) with Subject/Issuer and Manifest Publisher
///    matching `pin`.
pub fn verify_extracted_msix_artifacts<F>(
    package_root: &Path,
    expected_package_name: &str,
    pin: &OfficialPublisherPin,
    sig_probe: F,
) -> CodeSignatureStatus
where
    F: FnOnce(&Path) -> std::result::Result<AuthenticodeProbeOutput, String>,
{
    const MAX_MANIFEST_BYTES: u64 = 2 * 1024 * 1024;
    const MAX_BLOCKMAP_BYTES: u64 = 32 * 1024 * 1024;
    const MAX_P7X_BYTES: u64 = 2 * 1024 * 1024;

    let supports_store = !pin.windows_subject_exact.is_empty();
    let supports_developer =
        pin.windows_allow_developer_msix && !pin.windows_subject_required_components.is_empty();
    if !supports_store && !supports_developer {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }

    let manifest_path = package_root.join("AppxManifest.xml");
    let bm_path = package_root.join("AppxBlockMap.xml");
    let p7x_path = package_root.join("AppxSignature.p7x");
    if !manifest_path.exists() || !bm_path.exists() || !p7x_path.exists() {
        return CodeSignatureStatus::UnsignedOrUnverified;
    }
    for (path, max_len, label) in [
        (&manifest_path, MAX_MANIFEST_BYTES, "AppxManifest.xml"),
        (&bm_path, MAX_BLOCKMAP_BYTES, "AppxBlockMap.xml"),
        (&p7x_path, MAX_P7X_BYTES, "AppxSignature.p7x"),
    ] {
        if is_symlink_or_reparse(path).unwrap_or(true) {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("{label} 为不安全的符号链接或重解析点"),
            };
        }
        let Ok(meta) = std::fs::metadata(path) else {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("无法读取 {label} 元数据"),
            };
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > max_len {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("{label} 不是有效常规文件或体积异常"),
            };
        }
    }

    let Ok(manifest_bytes) = std::fs::read(&manifest_path) else {
        return CodeSignatureStatus::VerificationFailed {
            reason: "无法读取 AppxManifest.xml".into(),
        };
    };
    let Ok(manifest_xml) = std::str::from_utf8(&manifest_bytes) else {
        return CodeSignatureStatus::VerificationFailed {
            reason: "AppxManifest.xml 不是有效 UTF-8".into(),
        };
    };
    let Some(actual_name) = extract_identity_attr(manifest_xml, "Name") else {
        return CodeSignatureStatus::VerificationFailed {
            reason: "AppxManifest.xml 缺少 Identity Name 字段".into(),
        };
    };
    if !actual_name.eq_ignore_ascii_case(expected_package_name) {
        return CodeSignatureStatus::VerificationFailed {
            reason: format!(
                "MSIX 包身份名称不匹配（期望 {expected_package_name}，实际 {actual_name}）"
            ),
        };
    }
    let Some(manifest_publisher) = extract_identity_attr(manifest_xml, "Publisher") else {
        return CodeSignatureStatus::VerificationFailed {
            reason: "AppxManifest.xml 缺少 Identity Publisher 字段".into(),
        };
    };

    let Ok(bm_bytes) = std::fs::read(&bm_path) else {
        return CodeSignatureStatus::VerificationFailed {
            reason: "无法读取 AppxBlockMap.xml".into(),
        };
    };
    let Ok(bm_xml) = std::str::from_utf8(&bm_bytes) else {
        return CodeSignatureStatus::VerificationFailed {
            reason: "AppxBlockMap.xml 不是有效 UTF-8".into(),
        };
    };
    if asar_core::verify_file_against_appx_blockmap(bm_xml, &["AppxManifest.xml"], &manifest_bytes)
        != Some(true)
    {
        return CodeSignatureStatus::VerificationFailed {
            reason: "AppxManifest.xml 未通过 AppxBlockMap.xml 分块哈希校验".into(),
        };
    }

    let Ok(p7x_bytes) = std::fs::read(&p7x_path) else {
        return CodeSignatureStatus::VerificationFailed {
            reason: "无法读取 AppxSignature.p7x".into(),
        };
    };
    let bm_sha = tx_engine::sha256_hex(&bm_bytes);
    if let Err(reason) = verify_p7x_bytes_bind_blockmap_sha256(&p7x_bytes, &bm_sha) {
        return CodeSignatureStatus::VerificationFailed { reason };
    }

    match sig_probe(&p7x_path) {
        Ok(report) => evaluate_extracted_msix_signature_report(&report, &manifest_publisher, pin),
        Err(reason) => CodeSignatureStatus::VerificationUnavailable { reason },
    }
}

#[cfg(windows)]
pub(super) fn verify_windows_extracted_msix_provenance(
    package_root: &Path,
    expected_package_name: &str,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    verify_extracted_msix_artifacts(package_root, expected_package_name, pin, |p7x_path| {
        probe_windows_authenticode(p7x_path)
    })
}

#[cfg(windows)]
pub(super) fn verify_windows_store_package_provenance(
    package_root: &Path,
    expected_package_name: &str,
    pin: &OfficialPublisherPin,
    verified: &mut Option<WindowsStorePackageProbe>,
) -> CodeSignatureStatus {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::ProcessCaptureConfig;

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
    let output = match super::probe::capture(&mut cmd, &cfg) {
        Ok(out) => out,
        Err(err) => {
            return CodeSignatureStatus::VerificationUnavailable {
                reason: format!("Windows 商店包来源核验未完成：{err}"),
            };
        }
    };
    if !output.success {
        return CodeSignatureStatus::VerificationUnavailable {
            reason: "Windows 商店包来源查询异常退出，请稍后重试。".into(),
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
            if matches!(status, CodeSignatureStatus::VerifiedOfficial { .. }) {
                *verified = Some(probe);
            }
            status
        }
        Err(_) => CodeSignatureStatus::VerificationUnavailable {
            reason: "无法解析 Windows 商店包来源核验结果，请稍后重试。".into(),
        },
    }
}

/// Returns `true` when an MSIX `PackageFullName` (`<Name>_<Version>_<Arch>_<ResId>_<PubId>`)
/// belongs strictly to `expected_package_name` (the trailing `_` excludes sibling package names
/// such as `OpenAI.CodexPrimaryRuntime_...` when looking up `OpenAI.Codex`).
#[cfg(any(windows, test))]
fn package_full_name_matches_expected(full_name: &str, expected_package_name: &str) -> bool {
    let expected = expected_package_name.trim();
    if expected.is_empty() || full_name.len() <= expected.len() {
        return false;
    }
    let bytes = full_name.as_bytes();
    bytes[expected.len()] == b'_' && full_name[..expected.len()].eq_ignore_ascii_case(expected)
}

/// Fast read-only check for a candidate Windows Store / MSIX package root discovered via the
/// AppModel Registry repository. Write/clone/upgrade flows still execute full cryptographic
/// `verify_windows_store_package_provenance`.
#[cfg(any(windows, test))]
fn validate_discovered_store_package_root(
    root: &Path,
    expected_package_name: &str,
    allow_developer_msix: bool,
) -> bool {
    if !root.is_dir() || is_symlink_or_reparse(root).unwrap_or(true) {
        return false;
    }
    let manifest_path = root.join("AppxManifest.xml");
    if !manifest_path.is_file() || is_symlink_or_reparse(&manifest_path).unwrap_or(true) {
        return false;
    }
    let cat_path = root.join("AppxMetadata").join("CodeIntegrity.cat");
    let has_store_cat = cat_path.is_file() && !is_symlink_or_reparse(&cat_path).unwrap_or(true);
    let has_dev_p7x = allow_developer_msix && {
        let p7x_path = root.join("AppxSignature.p7x");
        p7x_path.is_file() && !is_symlink_or_reparse(&p7x_path).unwrap_or(true)
    };
    if !has_store_cat && !has_dev_p7x {
        return false;
    }
    let Ok(meta) = std::fs::metadata(&manifest_path) else {
        return false;
    };
    if meta.len() == 0 || meta.len() > 2 * 1024 * 1024 {
        return false;
    }
    let Ok(xml) = std::fs::read_to_string(&manifest_path) else {
        return false;
    };
    extract_identity_attr(&xml, "Name")
        .is_some_and(|name| name.eq_ignore_ascii_case(expected_package_name.trim()))
}

#[cfg(windows)]
fn discover_windows_store_package_roots_via_registry(
    expected_package_name: &str,
    allow_developer_msix: bool,
) -> Option<Vec<PathBuf>> {
    use std::collections::HashSet;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_READ, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn read_package_root_folder(hkey: HKEY) -> Option<String> {
        let val_name = to_wide("PackageRootFolder");
        let mut reg_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if status != ERROR_SUCCESS
            || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
            || !(2..=32 * 1024).contains(&byte_len)
        {
            return None;
        }
        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let mut actual_len = (buf.len() * 2) as u32;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr().cast::<u8>(),
                &mut actual_len,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let wide_len = (actual_len as usize) / 2;
        let slice = &buf[..wide_len.min(buf.len())];
        let trimmed = slice.split(|&c| c == 0).next().unwrap_or(slice);
        let text = OsString::from_wide(trimmed)
            .to_string_lossy()
            .trim()
            .to_string();
        (!text.is_empty()).then_some(text)
    }

    let repo_path = to_wide(
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages",
    );
    let mut repo_key: HKEY = std::ptr::null_mut();
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            repo_path.as_ptr(),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut repo_key,
        )
    };
    if open_status != ERROR_SUCCESS || repo_key.is_null() {
        return None;
    }

    let mut results: Vec<PathBuf> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut saw_any_subkey = false;
    let mut index: u32 = 0;
    let mut name_buf = vec![0u16; 512];

    loop {
        let mut name_len = name_buf.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                repo_key,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status == ERROR_MORE_DATA {
            if name_buf.len() >= 4096 {
                index = index.saturating_add(1);
                continue;
            }
            name_buf.resize(name_buf.len() * 2, 0);
            continue;
        }
        if status != ERROR_SUCCESS {
            break;
        }
        index = index.saturating_add(1);
        saw_any_subkey = true;
        let subkey_name = OsString::from_wide(&name_buf[..name_len as usize])
            .to_string_lossy()
            .into_owned();
        if !package_full_name_matches_expected(&subkey_name, expected_package_name) {
            continue;
        }
        let subkey_wide = to_wide(&subkey_name);
        let mut pkg_key: HKEY = std::ptr::null_mut();
        let pkg_status = unsafe {
            RegOpenKeyExW(
                repo_key,
                subkey_wide.as_ptr(),
                0,
                KEY_READ | KEY_WOW64_64KEY,
                &mut pkg_key,
            )
        };
        if pkg_status != ERROR_SUCCESS || pkg_key.is_null() {
            continue;
        }
        let root_folder = read_package_root_folder(pkg_key);
        unsafe {
            RegCloseKey(pkg_key);
        }
        if let Some(folder) = root_folder {
            let root = PathBuf::from(&folder);
            if validate_discovered_store_package_root(
                &root,
                expected_package_name,
                allow_developer_msix,
            ) && seen_keys.insert(normalize_windows_location_key(&folder))
            {
                results.push(root);
            }
        }
    }

    unsafe {
        RegCloseKey(repo_key);
    }
    saw_any_subkey.then_some(results)
}

#[cfg(windows)]
pub(super) fn discover_windows_store_package_roots(
    expected_package_name: &str,
    allow_developer_msix: bool,
) -> Vec<PathBuf> {
    if let Some(roots) = discover_windows_store_package_roots_via_registry(
        expected_package_name,
        allow_developer_msix,
    ) {
        return roots;
    }

    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::ProcessCaptureConfig;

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
    let Ok(output) = super::probe::capture(&mut cmd, &cfg) else {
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
    fn missing_package_name_field_is_not_an_unregistered_app() {
        assert!(parse_windows_store_package_json("{}").is_err());
        assert!(parse_windows_store_package_json(r#"{"PackageName":null}"#).is_ok());
    }

    #[test]
    fn store_distinguishes_inconclusive_authenticode_from_rejection() {
        let pin = OfficialPublisherPin::openai_codex();
        let publisher = "CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B";
        let root = Path::new("fixture");
        for status in ["", "UnknownError", "Valid", "HashMismatch", "NotTrusted"] {
            let probe = WindowsStorePackageProbe {
                package_name: Some("OpenAI.Codex".into()),
                package_publisher: Some(publisher.into()),
                install_location: Some(root.display().to_string()),
                package_status: Some("Ok".into()),
                signature_kind: Some("Store".into()),
                cat_status: Some(status.into()),
                ..Default::default()
            };
            let report = AuthenticodeProbeOutput {
                status: status.into(),
                status_message: String::new(),
                subject: publisher.into(),
                issuer: String::new(),
                thumbprint: String::new(),
                product_name: String::new(),
                product_version: String::new(),
            };
            for decision in [
                evaluate_windows_store_package_provenance(&probe, root, "OpenAI.Codex", &pin),
                evaluate_extracted_msix_signature_report(&report, publisher, &pin),
            ] {
                if matches!(status, "" | "UnknownError" | "Valid") {
                    assert!(
                        matches!(
                            decision,
                            CodeSignatureStatus::VerificationUnavailable { .. }
                        ),
                        "{decision:?}"
                    );
                } else {
                    assert!(matches!(
                        decision,
                        CodeSignatureStatus::VerificationFailed { .. }
                    ));
                }
            }
        }
    }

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

    #[test]
    fn registry_package_full_name_and_root_validation_match_strict_package_boundaries() {
        assert!(package_full_name_matches_expected(
            "OpenAI.Codex_26.1209.5187.0_x64__2p2nqsd0c76g0",
            "OpenAI.Codex"
        ));
        assert!(package_full_name_matches_expected(
            "openai.codex_26.1209.5187.0_x64__2p2nqsd0c76g0",
            "OpenAI.Codex"
        ));
        assert!(!package_full_name_matches_expected(
            "OpenAI.CodexPrimaryRuntime_1.0.0.0_x64__2p2nqsd0c76g0",
            "OpenAI.Codex"
        ));
        assert!(package_full_name_matches_expected(
            "Claude_19.9903.1.0_x64__pzs8sxrjxfjjc",
            "Claude"
        ));
        assert!(!package_full_name_matches_expected("Claude", "Claude"));
        assert!(!package_full_name_matches_expected(
            "ClaudeExtra_1.0.0.0_x64__abc",
            "Claude"
        ));

        let tmp = std::env::temp_dir().join(format!(
            "cca-store-reg-disc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dev_root = tmp.join("Claude_19.9903.1.0_x64__pzs8sxrjxfjjc");
        std::fs::create_dir_all(&dev_root).unwrap();
        std::fs::write(
            dev_root.join("AppxManifest.xml"),
            r#"<Package><Identity Name="Claude" Version="19.9903.1.0" /></Package>"#,
        )
        .unwrap();
        std::fs::write(dev_root.join("AppxSignature.p7x"), b"PKCX").unwrap();

        // Developer-signed package passes only when allow_developer_msix is true.
        assert!(!validate_discovered_store_package_root(
            &dev_root, "Claude", false
        ));
        assert!(validate_discovered_store_package_root(
            &dev_root, "Claude", true
        ));
        assert!(!validate_discovered_store_package_root(
            &dev_root,
            "OpenAI.Codex",
            true
        ));

        // Adding Store CodeIntegrity.cat makes store-only discovery succeed too.
        std::fs::create_dir_all(dev_root.join("AppxMetadata")).unwrap();
        std::fs::write(
            dev_root.join("AppxMetadata").join("CodeIntegrity.cat"),
            b"cat",
        )
        .unwrap();
        assert!(validate_discovered_store_package_root(
            &dev_root, "Claude", false
        ));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn base64_std(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
            let triple = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((triple >> 6) & 0x3F) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(triple & 0x3F) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    fn synthetic_p7x_for_blockmap(blockmap_bytes: &[u8]) -> Vec<u8> {
        let bm_sha = tx_engine::sha256_hex(blockmap_bytes);
        let mut raw = [0u8; 32];
        for (i, chunk) in bm_sha.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            raw[i] = u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap();
        }
        let mut p7x = Vec::new();
        p7x.extend_from_slice(b"PKCX");
        p7x.extend_from_slice(&[0x30, 0x82, 0x01, 0x00]);
        p7x.extend_from_slice(&[
            0x06, 0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x01, 0x04,
        ]);
        p7x.extend_from_slice(b"APPX");
        p7x.extend_from_slice(b"AXBM");
        p7x.extend_from_slice(&raw);
        p7x
    }

    #[test]
    fn verify_extracted_msix_artifacts_authenticates_full_chain_and_rejects_tampering() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let dir = std::env::temp_dir().join(format!(
            "cca-msix-verify-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let manifest = r#"<?xml version="1.0" encoding="utf-8"?>
<Package><Identity Name="OpenAI.Codex" Version="26.1201.5006.0" Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" /></Package>"#;
        let manifest_sha_hex = tx_engine::sha256_hex(manifest.as_bytes());
        let mut manifest_sha_raw = [0u8; 32];
        for (i, chunk) in manifest_sha_hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
        {
            manifest_sha_raw[i] =
                u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap();
        }
        let bm_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<BlockMap xmlns="http://schemas.microsoft.com/appx/2010/blockmap" HashMethod="http://www.w3.org/2001/04/xmlenc#sha256">
  <File Name="AppxManifest.xml" Size="{}" LfhSize="46"><Block Hash="{}"/></File>
</BlockMap>"#,
            manifest.len(),
            base64_std(&manifest_sha_raw)
        );
        let p7x = synthetic_p7x_for_blockmap(bm_xml.as_bytes());

        std::fs::write(dir.join("AppxManifest.xml"), manifest).unwrap();
        std::fs::write(dir.join("AppxBlockMap.xml"), &bm_xml).unwrap();
        std::fs::write(dir.join("AppxSignature.p7x"), &p7x).unwrap();

        let pin = OfficialPublisherPin::openai_codex();
        let valid_report = AuthenticodeProbeOutput {
            status: "Valid".into(),
            status_message: "Signature verified.".into(),
            subject: "CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B".into(),
            issuer: "CN=Microsoft Marketplace CA G 028, OU=EOC, O=Microsoft Corporation, L=Redmond, S=Washington, C=US".into(),
            thumbprint: "B4F96185".into(),
            product_name: String::new(),
            product_version: String::new(),
        };

        let interrupted = verify_extracted_msix_artifacts(&dir, "OpenAI.Codex", &pin, |_| {
            Err("verification timed out".to_string())
        });
        assert!(
            !matches!(interrupted, CodeSignatureStatus::VerificationFailed { .. }),
            "{interrupted:?}"
        );
        assert!(matches!(
            interrupted,
            CodeSignatureStatus::VerificationUnavailable { .. }
        ));

        // Full valid chain succeeds
        assert!(matches!(
            verify_extracted_msix_artifacts(&dir, "OpenAI.Codex", &pin, |_| Ok(
                valid_report.clone()
            )),
            CodeSignatureStatus::VerifiedOfficial { .. }
        ));

        // Wrong expected package name fails
        assert!(matches!(
            verify_extracted_msix_artifacts(&dir, "OpenAI.ChatGPT", &pin, |_| Ok(
                valid_report.clone()
            )),
            CodeSignatureStatus::VerificationFailed { .. }
        ));

        // Wrong Authenticode issuer fails
        let mut wrong_issuer = valid_report.clone();
        wrong_issuer.issuer = "CN=Untrusted SelfSigned CA, O=Evil Corp".into();
        assert!(matches!(
            verify_extracted_msix_artifacts(&dir, "OpenAI.Codex", &pin, |_| Ok(wrong_issuer)),
            CodeSignatureStatus::VerificationFailed { .. }
        ));

        // Tampered AppxBlockMap.xml fails AXBM digest binding before trusting blockmap
        std::fs::write(
            dir.join("AppxBlockMap.xml"),
            format!("{bm_xml}\n<!--tampered-->"),
        )
        .unwrap();
        assert!(matches!(
            verify_extracted_msix_artifacts(&dir, "OpenAI.Codex", &pin, |_| Ok(
                valid_report.clone()
            )),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
        std::fs::write(dir.join("AppxBlockMap.xml"), &bm_xml).unwrap();

        // Tampered AppxManifest.xml fails blockmap hash verification
        std::fs::write(dir.join("AppxManifest.xml"), format!("{manifest} ")).unwrap();
        assert!(matches!(
            verify_extracted_msix_artifacts(&dir, "OpenAI.Codex", &pin, |_| Ok(valid_report)),
            CodeSignatureStatus::VerificationFailed { .. }
        ));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
