//! Install only the selected signed Windows Codex MSIX for the current user.
//! Keep the legacy IPC command name. Never resolve a different release or
//! write to a portable installation as a side effect of package deployment.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use installer::inspect_msix_manifest_identity;
use serde::{Deserialize, Serialize};
use tx_engine::{file_sha256_hex, next_tx_id, AuditRecord};

use crate::coordinator::{OperationCoordinator, RelocalizeHandoffStatus};
use crate::operation_guard::OperationPhase;
use crate::process_guard::{check_codex_msix_processes_with_probe, ProcessProbe};
use crate::scan::detect_local_app_version;
use crate::{ErrorCode, WorkbenchError};

pub const DEFAULT_CODEX_STORE_PRODUCT_ID: &str = "9PLM9XGG6VKS";
const CODEX_STORE_PACKAGE_NAME: &str = "OpenAI.Codex";

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CodexStoreUpgradeMethod {
    MirrorMsixAppx,
    AlreadyUpToDate,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexStoreUpgradeResult {
    pub method: CodexStoreUpgradeMethod,
    pub before_version: Option<String>,
    pub after_version: Option<String>,
    pub before_package_version: Option<String>,
    pub after_package_version: Option<String>,
    pub store_install_root: Option<String>,
    pub mirror_skipped_reason: Option<String>,
    pub portable_synced: bool,
    pub portable_install_root: Option<String>,
    pub relocalize_status: Option<RelocalizeHandoffStatus>,
    pub summary: String,
}

#[derive(Debug, Clone, Default)]
pub struct CodexStoreUpgradeOptions {
    pub archive_path: Option<PathBuf>,
    pub expected_sha256: Option<String>,
    pub catalog_version: Option<String>,
    pub store_product_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstalledStorePackage {
    pub name: String,
    pub package_family_name: Option<String>,
    pub package_version: String,
    pub install_location: PathBuf,
    pub app_version: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexStorePackageVersions {
    pub cached_package_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cached_app_version: Option<String>,
    pub installed_package_version: Option<String>,
    pub installed_app_version: Option<String>,
}

pub trait StoreUpgradeDriver: Send + Sync {
    fn query_installed_store_codex(&self) -> Result<Option<InstalledStorePackage>, WorkbenchError>;
    fn verify_msix_publisher(&self, msix_path: &Path) -> Result<(), WorkbenchError>;
    fn install_msix_via_appx(&self, msix_path: &Path) -> Result<(), WorkbenchError>;
    /// Keep existing drivers usable. The Windows driver supplies the exact
    /// deployment process on timeout for normal updates as well as reviews.
    fn install_msix_with_owner(
        &self,
        path: &Path,
        _owner: &mut Option<(u32, u64)>,
    ) -> Result<(), WorkbenchError> {
        self.install_msix_via_appx(path)
    }
    /// Separate dispatch so a normal update can never request a downgrade.
    fn replace_verified_msix(
        &self,
        _path: &Path,
        _review: &StoreReview,
        _owner: &mut Option<(u32, u64)>,
    ) -> Result<(), WorkbenchError> {
        Err(WorkbenchError::precondition(
            "当前部署驱动不支持已确认的离线回退。",
        ))
    }
}

pub(crate) fn windows_package_target() -> &'static str {
    match crate::installer_trust::system_architecture() {
        "aarch64" => "windows-arm64",
        "x86_64" => "windows-x64",
        _ => "unsupported",
    }
}
pub(crate) fn accepts_codex_host(abi: binary_inspect::PeAbi) -> bool {
    use binary_inspect::PeAbi;
    matches!(
        (windows_package_target(), abi),
        ("windows-x64", PeAbi::X64)
            | (
                "windows-arm64",
                PeAbi::Arm64 | PeAbi::Arm64Ec | PeAbi::Arm64X
            )
    )
}

pub(crate) fn matches_package_architecture(declared: Option<&str>, platform: &str) -> bool {
    let expected = match platform {
        "windows-x64" => "x64",
        "windows-arm64" => "arm64",
        _ => return false,
    };
    declared.is_some_and(|value| value.eq_ignore_ascii_case(expected))
}

// Package inspection is independent of the machine serving a download. A
// foreign target is a valid download, never a host installation permit.
pub(crate) fn checked_package_version(
    path: &Path,
    platform: &str,
) -> Result<Option<String>, WorkbenchError> {
    let Some(version) = codex_msix_package_version(path) else {
        return Ok(None);
    };
    let identity = inspect_msix_manifest_identity(path)?;
    if !matches_package_architecture(identity.architecture.as_deref(), platform) {
        return Err(WorkbenchError::new(
            ErrorCode::IntegrityMismatch,
            "MSIX 包架构与所选下载平台不一致。",
        ));
    }
    Ok(Some(version))
}

pub(crate) fn codex_msix_package_version(path: &Path) -> Option<String> {
    let identity = inspect_msix_manifest_identity(path).ok()?;
    let mut version_parts = identity.version.split('.');
    if !identity.name.eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME)
        || version_parts.clone().count() != 4
        || !version_parts.all(|part| part.parse::<u16>().is_ok())
    {
        return None;
    }
    Some(identity.version)
}

/// A bounded OS pipe connects the existing CRC-checked ZIP reader to the
/// ASAR index and digest reader. Nothing is materialized on disk in preview.
pub(crate) fn inspect_codex_payload(
    path: &Path,
) -> Result<(installer::MsixManifestIdentity, String), WorkbenchError> {
    std::thread::scope(|scope| {
        let (reader, mut writer) = std::io::pipe()?;
        let task = std::thread::Builder::new()
            .name("msix-payload".into())
            .spawn_scoped(scope, move || {
                asar_core::parser::read_streamed_package_version(reader)
            })?;
        let manifest = installer::archive::inspect_msix_with_app_asar(path, &mut writer);
        drop(writer);
        let parsed = task.join().map_err(|_| invalid_review())?;
        let identity = manifest?;
        let version = parsed?;
        validate_codex_catalog_version(&version)?;
        Ok((identity, version))
    })
}

pub(crate) fn archived_codex_app_version(path: &Path) -> Option<String> {
    inspect_codex_payload(path).ok().map(|(_, version)| version)
}

pub(crate) fn cached_codex_store_versions(
    path: &Path,
    sha256: &str,
    driver: &dyn StoreUpgradeDriver,
) -> Option<CodexStorePackageVersions> {
    let cached_package_version = codex_msix_package_version(path)?;
    if !file_sha256_hex(path).ok()?.eq_ignore_ascii_case(sha256) {
        return None;
    }
    let installed = driver.query_installed_store_codex().ok().flatten();
    Some(CodexStorePackageVersions {
        cached_package_version,
        cached_app_version: archived_codex_app_version(path),
        installed_package_version: installed
            .as_ref()
            .map(|package| package.package_version.clone()),
        installed_app_version: installed.and_then(|package| package.app_version),
    })
}

pub fn validate_store_product_id(raw: Option<&str>) -> Result<String, WorkbenchError> {
    let candidate = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_CODEX_STORE_PRODUCT_ID)
        .to_ascii_uppercase();
    if candidate != DEFAULT_CODEX_STORE_PRODUCT_ID {
        return Err(WorkbenchError::precondition(format!(
            "无效的 Microsoft Store 产品 ID：{candidate}"
        )));
    }
    Ok(candidate)
}

pub use installer::compare_dotted_versions;

pub(crate) fn ensure_no_portable_downgrade(root: &Path, next: &str) -> Result<(), WorkbenchError> {
    if !root.is_dir() || fs::read_dir(root)?.next().is_none() {
        return Ok(());
    }
    let current = detect_codex_app_version_in_root(root)
        .ok_or_else(|| WorkbenchError::precondition("无法核对便携版当前版本，已保留原目录。"))?;
    if !matches!(
        compare_dotted_versions(&current, next),
        Some(Ordering::Less | Ordering::Equal)
    ) {
        return Err(WorkbenchError::precondition(format!(
            "拒绝用 v{next} 覆盖当前便携版 v{current}，请核对版本或选择新目录。"
        )));
    }
    Ok(())
}

pub(crate) fn detect_codex_app_version_in_root(root: &Path) -> Option<String> {
    let payload =
        adapter_codex::resolve_codex_payload_root(root).unwrap_or_else(|_| root.to_path_buf());
    let asar = payload.join("resources").join("app.asar");
    detect_local_app_version(Some(asar.to_str()?), None)
}

#[cfg(any(windows, test))]
fn is_in_use_appx_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("0x80073d02")
        || lower.contains("resources it modifies are currently in use")
        || text.contains("正在使用它修改的资源")
}

#[cfg(any(windows, test))]
fn is_elevation_required_appx_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("0x80070005")
        || lower.contains("0x800702e4")
        || lower.contains("access is denied")
        || lower.contains("unauthorizedaccessexception")
        || lower.contains("requires administrator")
        || lower.contains("administrator privileges")
        || lower.contains("run as administrator")
        || text.contains("拒绝访问")
        || text.contains("需要管理员权限")
        || text.contains("管理员身份")
        || text.contains("请求的操作需要提升")
}

#[cfg(any(windows, test))]
fn is_builtin_admin_appx_error(text: &str, is_builtin_administrator: bool) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("built-in administrator")
        || text.contains("内置管理员")
        || (is_builtin_administrator
            && (lower.contains("0x80073cf9")
                || lower.contains("cannot be activated")
                || text.contains("无法激活")))
}

#[cfg(any(windows, test))]
fn summarize_command_error(output: &str, exit_code: Option<i32>) -> String {
    let trimmed = output
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l
                    .chars()
                    .all(|c| matches!(c, '-' | '\\' | '|' | '/' | '█' | '▒'))
        })
        .collect::<Vec<_>>()
        .join(" ");
    let snippet: String = trimmed.chars().take(240).collect();
    match (snippet.is_empty(), exit_code) {
        (false, Some(code)) => format!("{snippet}（退出码 {code}）"),
        (false, None) => snippet,
        (true, Some(code)) => format!("命令退出码 {code}"),
        (true, None) => "未知错误".to_string(),
    }
}

#[cfg(any(windows, test))]
fn classify_appx_install_failure(
    combined: &str,
    exit_code: Option<i32>,
    is_builtin_administrator: bool,
) -> WorkbenchError {
    let text = exit_code
        .filter(|code| *code != 0)
        .map(|code| format!("{combined} HRESULT 0x{:08X}", code as u32));
    let combined = text.as_deref().unwrap_or(combined);
    if is_in_use_appx_error(combined) {
        return WorkbenchError::new(
            ErrorCode::ProcessRunning,
            "Windows AppX 提示 Codex 应用资源仍被占用（0x80073D02），可能是 Codex 窗口或后台沙盒服务（CodexSandboxService）仍在运行。",
        );
    }
    if combined.to_ascii_lowercase().contains("license")
        || combined.contains("许可证")
        || combined.contains("许可文件")
    {
        return WorkbenchError::precondition(
            "Windows 提示需要离线许可证。请让管理员按 OpenAI 的 Windows 部署指南，使用同版 MSIX 和 ChatGPT-License.xml 预配，或改选便携安装。",
        );
    }
    let summary = summarize_command_error(combined, exit_code);
    if is_builtin_admin_appx_error(combined, is_builtin_administrator)
        || (is_builtin_administrator && is_elevation_required_appx_error(combined))
    {
        return WorkbenchError::new(
            ErrorCode::Permission,
            format!(
                "Windows 拒绝在内置 Administrator 账户下部署 MSIX 系统包：{summary}。Windows 10 默认限制内置超级管理员注册或运行 MSIX 应用，建议在「版本选择」中改选「便携安装」（无需系统包权限且直接支持汉化），或在 secpol.msc 启用「用户账户控制: 用于内置管理员账户的管理员批准模式」并重启系统后再试。"
            ),
        );
    }
    if is_elevation_required_appx_error(combined) {
        return WorkbenchError::new(
            ErrorCode::Permission,
            format!(
                "Add-AppxPackage 安装失败（权限不足）：{summary}。Codex 官方 MSIX 包含系统级沙盒服务，部署需要管理员权限；请允许管理员提权（或以管理员身份运行 CCA-App-Manager），也可在「版本选择」中改选无需管理员权限的「便携安装」。"
            ),
        );
    }
    WorkbenchError::precondition(format!("Add-AppxPackage 安装失败：{summary}"))
}

#[cfg(any(windows, test))]
fn clean_windows_msix_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

#[cfg(any(windows, test))]
fn escape_ps_single_quoted_path(raw: &str) -> Result<String, WorkbenchError> {
    if raw.is_empty() || raw.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "MSIX 部署路径包含无效控制字符。",
        ));
    }
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        // Windows PowerShell 5.1 treats ASCII `'` and Unicode single-quote variants as string delimiters.
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(ch);
        }
        out.push(ch);
    }
    Ok(out)
}

#[cfg(test)]
fn build_elevated_add_appx_encoded_command(
    msix_path: &Path,
    expected_sha256: &str,
    forbidden_output: &Path,
) -> Result<String, WorkbenchError> {
    // Keep the legacy path regression: no user-selected output path
    // may be present in the elevated command, even when it has quotes.
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let encoded = appx_command(msix_path, expected_sha256, false)?;
    let needle: Vec<_> = escape_ps_single_quoted_path(&clean_windows_msix_path(forbidden_output))?
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(!STANDARD
        .decode(&encoded)
        .unwrap()
        .windows(needle.len())
        .any(|window| window == needle));
    Ok(encoded)
}

#[cfg(any(windows, test))]
fn appx_command(
    msix_path: &Path,
    expected_sha256: &str,
    replacement: bool,
) -> Result<String, WorkbenchError> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let force = if replacement {
        " -ForceUpdateFromAnyVersion"
    } else {
        ""
    };
    if !tx_engine::is_sha256_hex(expected_sha256) {
        return Err(WorkbenchError::precondition(
            "缺少所选 Codex MSIX 的有效 SHA-256。",
        ));
    }
    let clean_msix = escape_ps_single_quoted_path(&clean_windows_msix_path(msix_path))?;
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $msix = '{clean_msix}'; \
         $expectedSha = '{expected_sha256}'; \
         try {{ \
           $utlMod = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Microsoft.PowerShell.Utility\\Microsoft.PowerShell.Utility.psd1'; \
           $appxMod = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; \
           if (Test-Path -LiteralPath $utlMod) {{ Import-Module $utlMod -ErrorAction Stop }}; \
           if (Test-Path -LiteralPath $appxMod) {{ Import-Module $appxMod -ErrorAction Stop }}; \
           $actual = (Get-FileHash -LiteralPath $msix -Algorithm SHA256).Hash; \
           if (-not $actual -or ($actual -ine $expectedSha)) {{ throw 'MSIX SHA-256 mismatch before elevated deployment' }}; \
           Add-AppxPackage -Path $msix -ErrorAction Stop{force}; \
           exit 0 \
         }} catch {{ \
           $hr = $_.Exception.HResult; \
           if (($_ | Out-String) -match '0x(8[0-9a-fA-F]{{7}})') {{ $hr = [Convert]::ToInt32($Matches[1],16) }}; \
           if (!$hr) {{ exit 1 }}; exit $hr \
         }}"
    );
    let utf16le: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    Ok(STANDARD.encode(utf16le))
}

#[cfg(windows)]
pub(crate) mod win32_appx {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_CLASS: u32 = 1;
    const TOKEN_ELEVATION_CLASS: u32 = 20;
    const DOMAIN_USER_RID_ADMIN: u32 = 500;
    const SECURITY_NT_NON_UNIQUE: u32 = 21;
    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    const ERROR_CANCELLED: u32 = 1223;
    const WAIT_OBJECT_0: u32 = 0x0000_0000;
    const SW_HIDE: i32 = 0;

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct WindowsAdminTokenInfo {
        pub is_elevated: bool,
        pub is_builtin_administrator: bool,
    }

    #[repr(C)]
    struct SidAndAttributes {
        sid: *const u8,
        attributes: u32,
    }

    #[cfg_attr(target_arch = "x86", repr(C, packed(1)))]
    #[cfg_attr(not(target_arch = "x86"), repr(C))]
    struct ShellExecuteInfoW {
        cb_size: u32,
        f_mask: u32,
        hwnd: isize,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: isize,
        lp_id_list: *mut core::ffi::c_void,
        lp_class: *const u16,
        hkey_class: isize,
        dw_hot_key: u32,
        h_icon_or_monitor: isize,
        h_process: isize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        fn GetExitCodeProcess(h_process: isize, lp_exit_code: *mut u32) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
        fn GetLastError() -> u32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process_handle: isize,
            desired_access: u32,
            token_handle: *mut isize,
        ) -> i32;
        fn GetTokenInformation(
            token_handle: isize,
            token_information_class: u32,
            token_information: *mut u8,
            token_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
        fn IsValidSid(p_sid: *const u8) -> i32;
        fn GetSidIdentifierAuthority(p_sid: *const u8) -> *const [u8; 6];
        fn GetSidSubAuthorityCount(p_sid: *const u8) -> *const u8;
        fn GetSidSubAuthority(p_sid: *const u8, n_sub_authority: u32) -> *const u32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(p_exec_info: *mut ShellExecuteInfoW) -> i32;
    }

    pub(crate) fn inspect_current_process_token() -> WindowsAdminTokenInfo {
        let mut token: isize = 0;
        // SAFETY: Read-only query against the current process pseudo-handle; closed before return.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0
            || token == 0
        {
            return WindowsAdminTokenInfo::default();
        }
        let mut info = WindowsAdminTokenInfo::default();
        let mut elevation: u32 = 0;
        let mut ret_len: u32 = 0;
        if unsafe {
            GetTokenInformation(
                token,
                TOKEN_ELEVATION_CLASS,
                (&mut elevation as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
                &mut ret_len,
            )
        } != 0
        {
            info.is_elevated = elevation != 0;
        }

        let mut needed: u32 = 0;
        unsafe {
            GetTokenInformation(
                token,
                TOKEN_USER_CLASS,
                std::ptr::null_mut(),
                0,
                &mut needed,
            );
        }
        if needed >= std::mem::size_of::<SidAndAttributes>() as u32 && needed <= 4096 {
            let mut aligned = vec![0u64; (needed as usize).div_ceil(8)];
            if unsafe {
                GetTokenInformation(
                    token,
                    TOKEN_USER_CLASS,
                    aligned.as_mut_ptr().cast(),
                    (aligned.len() * 8) as u32,
                    &mut needed,
                )
            } != 0
            {
                let user = unsafe { &*(aligned.as_ptr() as *const SidAndAttributes) };
                if !user.sid.is_null() && unsafe { IsValidSid(user.sid) } != 0 {
                    let auth = unsafe { GetSidIdentifierAuthority(user.sid) };
                    let count_ptr = unsafe { GetSidSubAuthorityCount(user.sid) };
                    if !auth.is_null() && !count_ptr.is_null() {
                        let is_nt_auth = unsafe { *auth } == [0, 0, 0, 0, 0, 5];
                        let count = unsafe { *count_ptr } as u32;
                        if is_nt_auth && count >= 2 {
                            let first = unsafe { GetSidSubAuthority(user.sid, 0) };
                            let last = unsafe { GetSidSubAuthority(user.sid, count - 1) };
                            if !first.is_null() && !last.is_null() {
                                info.is_builtin_administrator = unsafe { *first }
                                    == SECURITY_NT_NON_UNIQUE
                                    && unsafe { *last } == DOMAIN_USER_RID_ADMIN;
                            }
                        }
                    }
                }
            }
        }

        unsafe {
            CloseHandle(token);
        }
        info
    }

    pub(crate) enum ElevatedRunOutcome {
        Completed(i32),
        UserCancelled,
        TimedOut(Option<(u32, u64)>),
        LaunchFailed(u32),
    }

    pub(crate) fn run_elevated_powershell(
        powershell_exe: &Path,
        encoded_command: &str,
        timeout_ms: u32,
    ) -> ElevatedRunOutcome {
        let verb: Vec<u16> = OsStr::new("runas").encode_wide().chain(Some(0)).collect();
        let file: Vec<u16> = powershell_exe
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let params_str = format!(
            "-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand {encoded_command}"
        );
        let params: Vec<u16> = OsStr::new(&params_str)
            .encode_wide()
            .chain(Some(0))
            .collect();

        let mut sei = ShellExecuteInfoW {
            cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
            f_mask: SEE_MASK_NOCLOSEPROCESS,
            hwnd: 0,
            lp_verb: verb.as_ptr(),
            lp_file: file.as_ptr(),
            lp_parameters: params.as_ptr(),
            lp_directory: std::ptr::null(),
            n_show: SW_HIDE,
            h_inst_app: 0,
            lp_id_list: std::ptr::null_mut(),
            lp_class: std::ptr::null(),
            hkey_class: 0,
            dw_hot_key: 0,
            h_icon_or_monitor: 0,
            h_process: 0,
        };

        // SAFETY: All UTF-16 buffers outlive `ShellExecuteExW`; `h_process` is waited and closed.
        let launched = unsafe { ShellExecuteExW(&mut sei) };
        if launched == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_CANCELLED {
                return ElevatedRunOutcome::UserCancelled;
            }
            return ElevatedRunOutcome::LaunchFailed(err);
        }
        if sei.h_process == 0 || sei.h_process == -1 {
            return ElevatedRunOutcome::TimedOut(None);
        }
        let raw_handle = sei.h_process;
        let wait = unsafe { WaitForSingleObject(raw_handle, timeout_ms) };
        if wait != WAIT_OBJECT_0 {
            // A failed wait provides no stronger completion proof than a timeout.
            // Capture the exact elevated process before releasing our only handle.
            let pid =
                unsafe { windows_sys::Win32::System::Threading::GetProcessId(raw_handle as _) };
            let owner = installer::process_identity::handle_time(raw_handle)
                .filter(|_| pid != 0)
                .map(|t| (pid, t));
            unsafe {
                CloseHandle(raw_handle);
            }
            return ElevatedRunOutcome::TimedOut(owner);
        }
        let mut exit_code: u32 = 1;
        let got_code =
            wait == WAIT_OBJECT_0 && unsafe { GetExitCodeProcess(raw_handle, &mut exit_code) } != 0;
        unsafe {
            CloseHandle(raw_handle);
        }
        ElevatedRunOutcome::Completed(if got_code { exit_code as i32 } else { 1 })
    }
}

pub struct WindowsStoreUpgradeDriver;

#[cfg(windows)]
pub(crate) fn resolve_powershell_exe() -> PathBuf {
    if let Some(sys_root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(sys_root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("powershell.exe")
}

#[cfg(windows)]
impl StoreUpgradeDriver for WindowsStoreUpgradeDriver {
    fn query_installed_store_codex(&self) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PsAppxInfo {
            name: String,
            package_family_name: Option<String>,
            version: String,
            install_location: String,
        }

        let ps_cmd = "$ErrorActionPreference = 'Stop'; if ($ExecutionContext.SessionState.LanguageMode -eq 'FullLanguage') { [Console]::OutputEncoding = [Text.Encoding]::UTF8 }; $appxMod = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; if (Test-Path -LiteralPath $appxMod) { Import-Module $appxMod -ErrorAction Stop }; $p = Get-AppxPackage -Name 'OpenAI.Codex' | Where-Object { $_.Name -ieq 'OpenAI.Codex' -and $_.PackageFamilyName -like 'OpenAI.Codex_*' -and $_.InstallLocation } | Sort-Object { [version]$_.Version } -Descending | Select-Object -First 1; if ($p) { [pscustomobject]@{ name = $p.Name; packageFamilyName = $p.PackageFamilyName; version = [string]$p.Version; installLocation = $p.InstallLocation } | ConvertTo-Json -Compress }";
        let output = Command::new(resolve_powershell_exe())
            .args(["-NoProfile", "-NonInteractive", "-Command", ps_cmd])
            .env_remove("PSModulePath")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| WorkbenchError::from(e).context("查询 Codex MSIX 安装状态失败"))?;

        if !output.status.success() {
            return Err(WorkbenchError::precondition(
                "无法核对已安装的 Codex MSIX 版本。",
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout.is_empty() {
            return Ok(None);
        }
        let parsed: PsAppxInfo = serde_json::from_str(&stdout).map_err(|e| {
            WorkbenchError::precondition(format!("解析 Codex MSIX 包信息失败：{e}"))
        })?;
        let install_location = PathBuf::from(&parsed.install_location);
        if !install_location.is_dir() {
            return Err(WorkbenchError::precondition(
                "无法访问已安装的 Codex MSIX 目录。",
            ));
        }
        let registered = crate::store_family::codex(&install_location)?;
        if !parsed.name.eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME)
            || !parsed
                .package_family_name
                .as_ref()
                .is_some_and(|name| name.eq_ignore_ascii_case(&registered.family))
            || parsed.version != registered.version
        {
            return Err(WorkbenchError::precondition(
                "Codex 商店包登记信息已变化，请重新扫描。",
            ));
        }
        let app_version = codex_msix_app_version(&install_location);
        Ok(Some(InstalledStorePackage {
            name: parsed.name,
            package_family_name: Some(registered.family),
            package_version: registered.version,
            install_location,
            app_version,
        }))
    }

    fn verify_msix_publisher(&self, path: &Path) -> Result<(), WorkbenchError> {
        crate::installer_trust::verify_windows_installer(path, "codex").map(|_| ())
    }

    fn install_msix_via_appx(&self, msix_path: &Path) -> Result<(), WorkbenchError> {
        self.install_msix_with_owner(msix_path, &mut None)
    }
    fn install_msix_with_owner(
        &self,
        msix_path: &Path,
        owner: &mut Option<(u32, u64)>,
    ) -> Result<(), WorkbenchError> {
        // A silent application update must never perform a package-only
        // revision. Recheck both axes immediately before the OS handoff.
        if let Some(current) = self.query_installed_store_codex()? {
            let app = archived_codex_app_version(msix_path).ok_or_else(invalid_review)?;
            let package = codex_msix_package_version(msix_path).ok_or_else(invalid_review)?;
            require_ordinary_upgrade(&current, &app, &package)?;
        }
        deploy_windows_package(msix_path, false, owner)
    }
    fn replace_verified_msix(
        &self,
        path: &Path,
        review: &StoreReview,
        owner: &mut Option<(u32, u64)>,
    ) -> Result<(), WorkbenchError> {
        self.verify_msix_publisher(path)?;
        if file_sha256_hex(path)? != review.digest
            || self.query_installed_store_codex()?.as_ref() != Some(&review.installed)
        {
            return Err(invalid_review());
        }
        let needs_force =
            compare_dotted_versions(&review.installed.package_version, &review.package_version)
                .ok_or_else(invalid_review)?
                != Ordering::Less;
        deploy_windows_package(path, needs_force, owner)
    }
}

#[cfg(windows)]
fn deploy_windows_package(
    msix_path: &Path,
    replacement: bool,
    owner: &mut Option<(u32, u64)>,
) -> Result<(), WorkbenchError> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const ELEVATED_APPX_TIMEOUT_MS: u32 = 300_000;

    let ps_exe = resolve_powershell_exe();
    let clean_msix = clean_windows_msix_path(msix_path);
    let token = win32_appx::inspect_current_process_token();

    let mut run_elevated =
        |fallback_output: Option<(&str, Option<i32>)>| -> Result<(), WorkbenchError> {
            let expected_sha = file_sha256_hex(msix_path)?;
            let encoded = appx_command(msix_path, &expected_sha, replacement)?;
            match win32_appx::run_elevated_powershell(&ps_exe, &encoded, ELEVATED_APPX_TIMEOUT_MS) {
                win32_appx::ElevatedRunOutcome::Completed(0) => Ok(()),
                win32_appx::ElevatedRunOutcome::UserCancelled => Err(WorkbenchError::new(
                    ErrorCode::Permission,
                    "已取消管理员权限授权（UAC）。Codex 官方 MSIX 包含系统级沙盒服务，部署需要管理员权限；请重试并在系统 UAC 窗口点击「是」，或改选「便携安装」。",
                )),
                win32_appx::ElevatedRunOutcome::TimedOut(process) => {
                    *owner=process;
                    Err(WorkbenchError::new(
                    ErrorCode::Timeout,
                    "等待管理员 Add-AppxPackage 部署超时，请稍后点击「重新扫描」确认安装状态。",
                ))},
                win32_appx::ElevatedRunOutcome::LaunchFailed(err_code) => {
                    if let Some((raw, code)) = fallback_output {
                        Err(classify_appx_install_failure(
                            raw,
                            code,
                            token.is_builtin_administrator,
                        ))
                    } else {
                        Err(WorkbenchError::new(
                            ErrorCode::Permission,
                            format!(
                                "Add-AppxPackage 无法直接拉起管理员安装进程（系统错误 {err_code}），请在管理员 PowerShell 中运行 Add-AppxPackage，或改选「便携安装」。"
                            ),
                        ))
                    }
                }
                win32_appx::ElevatedRunOutcome::Completed(code) => {
                    // Once the elevated process ran, only its exit code
                    // describes the final attempt. Never mix a previous
                    // non-elevated access denial into HRESULT classification.
                    let effective=if code==1 {fallback_output.map_or("",|(raw,_)|raw)}else{""};
                    Err(classify_appx_install_failure(
                        effective,
                        Some(code),
                        token.is_builtin_administrator,
                    ))
                }
            }
        };

    // When the MSIX manifest explicitly declares machine-level service capabilities
    // (such as Codex's `CodexSandboxService` / `packagedServices`) and the manager is
    // not elevated, directly elevate without asking an extra in-app prompt or wasting
    // a doomed non-elevated attempt.
    let manifest_requires_admin = inspect_msix_manifest_identity(msix_path)
        .map(|id| id.requires_admin_install)
        .unwrap_or(false);
    if replacement || (!token.is_elevated && manifest_requires_admin) {
        return run_elevated(None);
    }

    // An application can reopen after our process check. Let AppX report
    // the conflict so the user can close it without losing unsaved work.
    let output = Command::new(&ps_exe)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$ErrorActionPreference = 'Stop'; if ($ExecutionContext.SessionState.LanguageMode -eq 'FullLanguage') { [Console]::OutputEncoding = [Text.Encoding]::UTF8 }; $appxMod = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; if (Test-Path -LiteralPath $appxMod) { Import-Module $appxMod -ErrorAction Stop }; Add-AppxPackage -Path $env:CCA_MSIX_PATH -ErrorAction Stop",
            ])
            .env("CCA_MSIX_PATH", &clean_msix)
            .env_remove("PSModulePath")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| WorkbenchError::from(e).context("调用 Add-AppxPackage 安装 MSIX 失败"))?;

    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stderr}\n{stdout}");

    // Directly elevate on-demand whenever non-elevated AppX rejects with access denied.
    if !token.is_elevated
        && !is_in_use_appx_error(&combined)
        && is_elevation_required_appx_error(&combined)
    {
        return run_elevated(Some((&combined, output.status.code())));
    }

    Err(classify_appx_install_failure(
        &combined,
        output.status.code(),
        token.is_builtin_administrator,
    ))
}

#[cfg(not(windows))]
impl StoreUpgradeDriver for WindowsStoreUpgradeDriver {
    fn query_installed_store_codex(&self) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
        Ok(None)
    }

    fn verify_msix_publisher(&self, _path: &Path) -> Result<(), WorkbenchError> {
        Err(WorkbenchError::precondition(
            "Codex MSIX 离线安装仅支持 Windows 系统。",
        ))
    }

    fn install_msix_via_appx(&self, _msix_path: &Path) -> Result<(), WorkbenchError> {
        Err(WorkbenchError::precondition(
            "Codex MSIX 离线安装仅支持 Windows 系统。",
        ))
    }
}

/// The package release and the app's package.json version use different
/// numbering schemes. A normalized AppX fallback is not an application release.
pub(crate) fn codex_msix_app_version(root: &Path) -> Option<String> {
    let payload = adapter_codex::resolve_codex_payload_root(root).ok()?;
    let asar = payload.join("resources").join("app.asar");
    detect_local_app_version(asar.to_str(), None)
}

/// Also used as a single portable directory suffix. Never pass an unchecked
/// manifest label into a destination path.
pub fn validate_codex_catalog_version(raw: &str) -> Result<(), WorkbenchError> {
    let mut segments = raw.split('.');
    if raw.len() > 64
        || !matches!(segments.clone().count(), 3 | 4)
        || !segments.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        || compare_dotted_versions(raw, raw).is_none()
    {
        return Err(WorkbenchError::precondition(
            "Codex 版本号无效，请重新选择版本。",
        ));
    }
    Ok(())
}

pub(crate) fn check_codex_version(
    selected: &str,
    package_version: Option<&str>,
    app_version: Option<&str>,
) -> Result<(), WorkbenchError> {
    validate_codex_catalog_version(selected)?;
    let actual = if selected.split('.').count() == 4 {
        package_version
    } else {
        app_version
    };
    if actual != Some(selected) {
        return Err(WorkbenchError::new(
            ErrorCode::IntegrityMismatch,
            format!(
                "所选 Codex 版本 v{selected} 与实际版本（{}）不符，请重新选择安装包。",
                actual.unwrap_or("无法核实")
            ),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoreReview {
    installed: InstalledStorePackage,
    pub(crate) package_version: String,
    pub(crate) app_version: String,
    digest: String,
}

impl StoreReview {
    pub(crate) fn source_package_version(&self) -> &str {
        &self.installed.package_version
    }

    pub(crate) fn comparison_versions(&self) -> (&str, &str) {
        let from = self
            .installed
            .app_version
            .as_deref()
            .expect("validated package");
        rollback_axis(
            from,
            &self.app_version,
            Some(&self.installed.package_version),
            Some(&self.package_version),
        )
    }
}

/// v1 snapshots store a single strictly decreasing pair. A shell rollback
/// is still a rollback even if the embedded application has not changed.
pub(crate) fn rollback_axis<'a>(
    from: &'a str,
    to: &'a str,
    current: Option<&'a str>,
    target: Option<&'a str>,
) -> (&'a str, &'a str) {
    if compare_dotted_versions(from, to) == Some(Ordering::Equal) {
        if let Some(pair) = current
            .zip(target)
            .filter(|(a, b)| compare_dotted_versions(a, b) == Some(Ordering::Greater))
        {
            return pair;
        }
    }
    (from, to)
}

fn invalid_review() -> WorkbenchError {
    WorkbenchError::precondition("Codex 商店安装的包身份、内部版本或当前安装已变化，请重新预览。")
}

/// A shell version never stands in for the embedded release. Inspect both
/// before asking for consent. Signature verification repeats at deployment.
pub(crate) fn review_store_package(
    archive: &Path,
    selected: &str,
    digest: &str,
    installed: InstalledStorePackage,
) -> Result<StoreReview, WorkbenchError> {
    let (identity, release) = inspect_codex_payload(archive)?;
    let current = installed
        .app_version
        .as_deref()
        .ok_or_else(invalid_review)?;
    let family = installed
        .package_family_name
        .as_deref()
        .ok_or_else(invalid_review)?;
    let arch =
        matches_package_architecture(identity.architecture.as_deref(), windows_package_target());
    if !arch
        || !identity.has_signature
        || !identity.has_blockmap
        || identity.publisher.is_none()
        || !identity.name.eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME)
        || !installed
            .name
            .eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME)
        || !family.to_ascii_lowercase().starts_with("openai.codex_")
        || !installer::is_stable_version(&release)
        || codex_msix_package_version(archive).as_ref() != Some(&identity.version)
    {
        return Err(invalid_review());
    }
    check_codex_version(selected, Some(&identity.version), Some(&release))?;
    compare_dotted_versions(&installed.package_version, &identity.version)
        .ok_or_else(invalid_review)?;
    // A newer shell may still contain an older application. Only the reviewed
    // path may reinstall, revise a package, or restore an older payload.
    let app = compare_dotted_versions(current, &release).ok_or_else(invalid_review)?;
    if app.is_lt() {
        return Err(invalid_review());
    }
    Ok(StoreReview {
        installed,
        package_version: identity.version,
        app_version: release,
        digest: digest.into(),
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingAppx {
    already_present: bool,
    owner: Option<(u32, u64)>,
    digest: String,
    package_version: String,
    app_version: Option<String>,
}

impl OperationCoordinator {
    /// Startup maintenance only. Never infer completion from age or delete
    /// an unidentified child, even if the staging directory looks familiar.
    pub fn settle_completed_msix(
        &self,
        driver: &dyn StoreUpgradeDriver,
    ) -> Result<usize, WorkbenchError> {
        let downloads = tx_engine::checked_path(&self.shared_state.base_dir().join("downloads"))?;
        if !downloads.try_exists()? {
            return Ok(0);
        }
        let mut removed = 0;
        for dir in fs::read_dir(&downloads)? {
            let dir = dir?;
            if !dir.file_type()?.is_dir()
                || !dir.file_name().to_string_lossy().starts_with("cca-msix-")
            {
                continue;
            }
            let root = tx_engine::checked_path(&dir.path())?;
            let marker = tx_engine::checked_path(&root.join("pending-appx.json"))?;
            if !marker.try_exists()? || !marker.is_file() || marker.metadata()?.len() > 4096 {
                continue;
            }
            let _lock = self.shared_state.try_acquire_lock(
                &root,
                &self.flavor_id,
                &next_tx_id("appx-settle"),
                "appx-settle",
            )?;
            let Ok(receipt) = serde_json::from_slice::<PendingAppx>(&fs::read(&marker)?) else {
                continue;
            };
            // For a same-version reinstall, the old registration by itself
            // cannot prove that the elevated process has released the alias.
            if let Some((pid, start)) = receipt.owner {
                if pid == 0 || start == 0 || installer::process_identity::may_be_running(pid, start)
                {
                    continue;
                }
                // Process exit releases only the checked staging artifact.
                // It proves neither installation success nor client health.
            } else {
                if receipt.already_present {
                    continue;
                }
                let Some(installed) = driver.query_installed_store_codex()? else {
                    continue;
                };
                if installed.name != CODEX_STORE_PACKAGE_NAME
                    || installed.package_version != receipt.package_version
                    || receipt.app_version.is_some() && receipt.app_version != installed.app_version
                {
                    continue;
                }
            }
            let alias = tx_engine::checked_path(&root.join("ChatGPT.msix"))?;
            if !tx_engine::is_sha256_hex(&receipt.digest)
                || codex_msix_package_version(&alias).as_ref() != Some(&receipt.package_version)
                || !alias.is_file()
                || !file_sha256_hex(&alias)?.eq_ignore_ascii_case(&receipt.digest)
                || fs::read_dir(&root)?.count() != 2
            {
                continue;
            }
            fs::remove_file(alias)?;
            fs::remove_file(marker)?;
            fs::remove_dir(&root)?;
            removed += 1;
        }
        Ok(removed)
    }
}

#[cfg(any(test, windows))]
fn require_ordinary_upgrade(
    current: &InstalledStorePackage,
    app: &str,
    package: &str,
) -> Result<(), WorkbenchError> {
    if compare_dotted_versions(
        current.app_version.as_deref().ok_or_else(invalid_review)?,
        app,
    ) != Some(Ordering::Less)
        || compare_dotted_versions(&current.package_version, package) != Some(Ordering::Less)
    {
        return Err(WorkbenchError::precondition(
            "应用或 MSIX 包未升级，请重新核对版本并使用确认操作。",
        ));
    }
    Ok(())
}

fn inspect_selected_package(
    path: &Path,
    selected: &str,
) -> Result<(String, String), WorkbenchError> {
    validate_codex_catalog_version(selected)?;
    let (identity, app_version) = inspect_codex_payload(path)?;
    if !matches_package_architecture(identity.architecture.as_deref(), windows_package_target()) {
        return Err(WorkbenchError::new(
            ErrorCode::IntegrityMismatch,
            "无法确认 MSIX 包架构适用于本机。",
        ));
    }
    if !identity.name.eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME)
        || !identity.has_blockmap
        || !identity.has_signature
        || identity.version.split('.').count() != 4
        || !identity
            .version
            .split('.')
            .all(|p| p.parse::<u16>().is_ok())
    {
        return Err(WorkbenchError::new(
            ErrorCode::IntegrityMismatch,
            "安装包不是有效的 Codex MSIX。",
        ));
    }
    check_codex_version(selected, Some(&identity.version), Some(&app_version))?;
    Ok((identity.version, app_version))
}

fn ensure_not_older(current: &str, next: &str) -> Result<(), WorkbenchError> {
    match compare_dotted_versions(current, next) {
        Some(Ordering::Less | Ordering::Equal) => Ok(()),
        Some(Ordering::Greater) => Err(WorkbenchError::precondition(format!(
            "所选 Codex 版本 v{next} 低于已安装版本 v{current}，仅支持下载。"
        ))),
        None => Err(WorkbenchError::precondition(
            "无法核对 Codex 版本，已停止安装，仅支持下载。",
        )),
    }
}

/// A versioned destination must still respect the active portable installation.
/// A registered system package is never a portable update target.
pub(crate) fn check_codex_portable_roots(
    owner: &OperationCoordinator,
    roots: &[PathBuf],
    target_app: Option<&str>,
    target_package: Option<&str>,
) -> Result<(), WorkbenchError> {
    for root in roots.iter().filter(|root| root.is_dir()) {
        let installed_package = crate::scan::codex_portable_origin(owner, root)?;
        let installed_app = detect_codex_app_version_in_root(root);
        let packages = installed_package.as_deref().zip(target_package);
        let releases = installed_app.as_deref().zip(target_app);
        if releases.is_none() {
            return Err(WorkbenchError::precondition(
                "无法核对 Codex 版本，已停止安装，仅支持下载。",
            ));
        }
        for (current, next) in packages.into_iter().chain(releases) {
            ensure_not_older(current, next)?;
        }
    }
    Ok(())
}

impl OperationCoordinator {
    pub(crate) fn codex_portable_roots(&self) -> Result<Vec<PathBuf>, WorkbenchError> {
        let inventory = self.path_guard.snapshot_roots();
        let selected = inventory
            .iter()
            .find(|root| root.app == "codex")
            .filter(|root| !root.read_only)
            .map(|root| root.path.clone());
        if selected.as_ref().is_some_and(|root| !root.is_dir()) {
            return Err(WorkbenchError::precondition(
                "当前 Codex 便携副本已移动，请重新扫描并选择。",
            ));
        }
        let roots: Vec<_> = inventory
            .into_iter()
            .filter(|r| r.app == "codex" && !r.read_only && r.path.is_dir())
            .map(|r| r.path)
            .collect();
        // The scanner orders the selected physical copy first. Fall back to
        // registration order only when the active installation is the Store.
        if roots.len() > 1 {
            let registered = self.load_registered_portable_installations_checked()?;
            if let Some(root) = selected {
                return Ok(vec![root]);
            }
            for entry in registered.iter().rev() {
                if entry.app == "codex" && Path::new(&entry.primary_asar).is_file() {
                    if let Some(root) = roots
                        .iter()
                        .find(|root| **root == Path::new(&entry.install_root))
                    {
                        return Ok(vec![root.clone()]);
                    }
                }
            }
        }
        Ok(roots)
    }

    pub fn upgrade_codex_msix_store(
        &self,
        options: &CodexStoreUpgradeOptions,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexStoreUpgradeResult, WorkbenchError> {
        self.upgrade_codex_msix_store_with_driver(options, &WindowsStoreUpgradeDriver, probe)
    }

    pub fn upgrade_codex_msix_store_with_driver(
        &self,
        options: &CodexStoreUpgradeOptions,
        driver: &dyn StoreUpgradeDriver,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexStoreUpgradeResult, WorkbenchError> {
        self.deploy_store_package(options, driver, probe, None)
    }

    pub(crate) fn deploy_store_package(
        &self,
        options: &CodexStoreUpgradeOptions,
        driver: &dyn StoreUpgradeDriver,
        probe: &dyn ProcessProbe,
        review: Option<&StoreReview>,
    ) -> Result<CodexStoreUpgradeResult, WorkbenchError> {
        let mut owner = None;
        self.deploy_store_tracked(options, driver, probe, review, None, &mut owner)
    }

    pub(crate) fn deploy_store_tracked(
        &self,
        options: &CodexStoreUpgradeOptions,
        driver: &dyn StoreUpgradeDriver,
        probe: &dyn ProcessProbe,
        review: Option<&StoreReview>,
        snapshot_id: Option<&str>,
        timed_out_owner: &mut Option<(u32, u64)>,
    ) -> Result<CodexStoreUpgradeResult, WorkbenchError> {
        validate_store_product_id(options.store_product_id.as_deref())?;
        let archive = options.archive_path.as_deref().ok_or_else(|| {
            WorkbenchError::precondition("请先下载所选版本的 Codex MSIX 离线安装包。")
        })?;
        let expected = options
            .expected_sha256
            .as_deref()
            .filter(|s| tx_engine::is_sha256_hex(s))
            .ok_or_else(|| WorkbenchError::precondition("缺少所选 Codex MSIX 的有效 SHA-256。"))?;
        let selected = options
            .catalog_version
            .as_deref()
            .ok_or_else(|| WorkbenchError::precondition("请指定 Codex 安装版本。"))?;
        validate_codex_catalog_version(selected)?;
        let tx_id = next_tx_id("codex-msix");
        let guard = self.operation_tracker.enter_for_targets(
            "codex-store-upgrade",
            &tx_id,
            vec![CODEX_STORE_PACKAGE_NAME.to_owned()],
        )?;
        guard.transition(OperationPhase::Verifying)?;
        if fs_guard::is_symlink_or_reparse(archive)? || !archive.is_file() {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "所选 MSIX 文件不存在或路径不安全。",
            ));
        }
        // Authenticode and AppX require a .msix extension. Create a private
        // temporary alias for .verified cache files and hold the same file
        // read-only through hash, signature, payload checks and deployment.
        let _pinned = crate::download::package_cache::pin_cached(&self.shared_state, archive)?;
        let mut temporary = None;
        let linked;
        let archive = if archive
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("msix"))
        {
            archive
        } else {
            let staging = self.shared_state.base_dir().join("downloads");
            fs::create_dir_all(&staging)?;
            let dir = tempfile::Builder::new()
                .prefix("cca-msix-")
                .tempdir_in(tx_engine::checked_path(&staging)?)?;
            linked = dir.path().join("ChatGPT.msix");
            temporary = Some(dir);
            if fs::hard_link(archive, &linked).is_err() {
                fs::copy(archive, &linked)?;
            }
            &linked
        };
        let _read_lock = crate::installer_trust::lock_installer(archive)?;
        if !file_sha256_hex(archive)?.eq_ignore_ascii_case(expected) {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                "所选 Codex MSIX 摘要不匹配，已停止安装。",
            ));
        }
        guard.checkpoint()?;
        driver.verify_msix_publisher(archive)?;
        guard.checkpoint()?;
        let (target, target_app) = inspect_selected_package(archive, selected)?;
        guard.checkpoint()?;
        let before = driver.query_installed_store_codex()?;
        if let Some(review) = review {
            if before.as_ref() != Some(&review.installed)
                || review.package_version != target
                || review.app_version != target_app
                || !review.digest.eq_ignore_ascii_case(expected)
            {
                return Err(invalid_review());
            }
        } else if let Some(installed) = &before {
            let current = installed
                .app_version
                .as_deref()
                .ok_or_else(invalid_review)?;
            ensure_not_older(current, &target_app)?;
        }
        let before_pkg_version = before.as_ref().map(|p| p.package_version.clone());
        let before_version = before.as_ref().and_then(|p| p.app_version.clone());
        let order = before
            .as_ref()
            .map(|installed| {
                compare_dotted_versions(&installed.package_version, &target).ok_or_else(|| {
                    WorkbenchError::precondition("无法比较当前和目标 MSIX 包版本，已停止安装。")
                })
            })
            .transpose()?;
        let (method, after) = match (before, order) {
            (Some(_), Some(Ordering::Greater)) if review.is_none() => {
                return Err(WorkbenchError::precondition(format!(
                    "所选 Codex MSIX v{target} 低于本机包版本，仅支持下载。"
                )));
            }
            (Some(installed), Some(Ordering::Equal)) if review.is_none() => {
                (CodexStoreUpgradeMethod::AlreadyUpToDate, installed)
            }
            (installed, _) => {
                let report = check_codex_msix_processes_with_probe(
                    installed.as_ref().map(|p| p.install_location.as_path()),
                    probe,
                );
                if let Some(blocked) = report.into_blocking_error() {
                    return Err(blocked);
                }
                if let Some(id) = snapshot_id {
                    self.require_available_snapshot(i18n_pack::TargetApp::Codex, id)?;
                }
                guard.transition(OperationPhase::Committing)?;
                let mut owner = None;
                let result = if let Some(proof) = review {
                    driver.replace_verified_msix(archive, proof, &mut owner)
                } else {
                    driver.install_msix_with_owner(archive, &mut owner)
                };
                if let Err(error) = result {
                    if error.code == ErrorCode::Timeout {
                        *timed_out_owner = owner;
                        if let Some(temp) = temporary.take() {
                            let retained = temp.keep();
                            let pending = PendingAppx {
                                already_present: order == Some(Ordering::Equal),
                                owner,
                                digest: expected.to_owned(),
                                package_version: target.clone(),
                                app_version: Some(target_app.clone()),
                            };
                            tx_engine::write_atomic_json(
                                &retained.join("pending-appx.json"),
                                &pending,
                                &tx_id,
                            )?;
                        }
                    }
                    return Err(error);
                }
                let after = driver.query_installed_store_codex()?.ok_or_else(|| {
                    WorkbenchError::precondition(
                        "离线安装命令已退出，尚未检测到 Codex MSIX。请重新扫描。",
                    )
                })?;
                (CodexStoreUpgradeMethod::MirrorMsixAppx, after)
            }
        };
        if !after.name.eq_ignore_ascii_case(CODEX_STORE_PACKAGE_NAME)
            || after.package_version != target
            || after.app_version.as_deref() != Some(&target_app)
            || review.is_some_and(|r| {
                after.app_version.as_ref() != Some(&r.app_version)
                    || after.package_family_name != r.installed.package_family_name
            })
        {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                format!("未检测到预期的 Codex MSIX 包版本 v{target}，请重新扫描。"),
            ));
        }
        check_codex_version(
            selected,
            Some(&after.package_version),
            after.app_version.as_deref(),
        )?;
        guard.transition(OperationPhase::Finishing)?;
        let store_root = after.install_location.display().to_string();
        let detail = match &before_pkg_version {
            Some(prev) if prev != &target => format!("MSIX v{prev} → v{target}"),
            _ => format!("MSIX v{target}"),
        };
        let summary = if method == CodexStoreUpgradeMethod::AlreadyUpToDate {
            format!("本机已安装 Codex v{target_app}（{detail}），无需重复安装。")
        } else {
            let action = match before_version
                .as_deref()
                .and_then(|v| compare_dotted_versions(v, &target_app))
            {
                Some(Ordering::Greater) => "回退",
                Some(Ordering::Equal) if order == Some(Ordering::Equal) => "重装",
                Some(Ordering::Equal) if order == Some(Ordering::Greater) => "包回退",
                Some(Ordering::Equal) => "包修订",
                Some(Ordering::Less) => "更新",
                None => "安装",
            };
            format!("Codex v{target_app} 官方离线{action}完成（{detail}）。")
        };
        let _ = self.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "codex".into(),
            action: "codex-store-upgrade".into(),
            root_id: None,
            tx_id: Some(tx_id),
            target_path: store_root.clone(),
            before_sha256: None,
            after_sha256: Some(expected.into()),
            backup_path: None,
            files: vec![],
            note: summary.clone(),
        });
        Ok(CodexStoreUpgradeResult {
            method,
            before_version,
            after_version: after.app_version,
            before_package_version: before_pkg_version,
            after_package_version: Some(target),
            store_install_root: Some(store_root),
            mirror_skipped_reason: None,
            portable_synced: false,
            portable_install_root: None,
            relocalize_status: None,
            summary,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_store::AuditStore;
    use crate::path_guard::PathGuard;
    use crate::SharedStateRoot;
    use installer::build_zip_from_files;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    struct IdleProbe;
    impl ProcessProbe for IdleProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec![])
        }
    }

    struct RunningProbe;
    impl ProcessProbe for RunningProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec!["Codex.exe".into()])
        }
    }

    #[derive(Default)]
    struct MockDriver {
        installed: Mutex<Option<InstalledStorePackage>>,
        next: Option<InstalledStorePackage>,
        error: Option<ErrorCode>,
        reject_signature: bool,
        appx_calls: Mutex<usize>,
        timeout_owner: Option<(u32, u64)>,
    }
    impl StoreUpgradeDriver for MockDriver {
        fn verify_msix_publisher(&self, path: &Path) -> Result<(), WorkbenchError> {
            assert_eq!(path.extension().unwrap(), "msix");
            if self.reject_signature {
                return Err(WorkbenchError::new(
                    ErrorCode::SignatureFailed,
                    "bad signature",
                ));
            }
            Ok(())
        }
        fn query_installed_store_codex(
            &self,
        ) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
            Ok(self.installed.lock().unwrap().clone())
        }
        fn install_msix_with_owner(
            &self,
            path: &Path,
            owner: &mut Option<(u32, u64)>,
        ) -> Result<(), WorkbenchError> {
            *owner = self.timeout_owner;
            self.install_msix_via_appx(path)
        }
        fn replace_verified_msix(
            &self,
            path: &Path,
            review: &StoreReview,
            _owner: &mut Option<(u32, u64)>,
        ) -> Result<(), WorkbenchError> {
            assert_eq!(file_sha256_hex(path).unwrap(), review.digest);
            self.install_msix_via_appx(path)
        }
        fn install_msix_via_appx(&self, _: &Path) -> Result<(), WorkbenchError> {
            *self.appx_calls.lock().unwrap() += 1;
            if let Some(code) = self.error {
                return Err(WorkbenchError::new(code, "AppX error"));
            }
            *self.installed.lock().unwrap() = self.next.clone();
            Ok(())
        }
    }

    const PACKAGE: &str = "26.1209.2770.0";
    const RELEASE: &str = "26.1209.32027";

    fn installed(version: &str) -> InstalledStorePackage {
        InstalledStorePackage {
            name: CODEX_STORE_PACKAGE_NAME.into(),
            package_family_name: None,
            package_version: version.into(),
            install_location: PathBuf::from("store"),
            app_version: Some(RELEASE.into()),
        }
    }

    fn make_msix_fixture(dir: &Path, version: &str) -> (PathBuf, String) {
        let mut files = BTreeMap::new();
        files.insert("[Content_Types].xml".into(), b"<Types/>".to_vec());
        files.insert(
            "AppxManifest.xml".into(),
            format!(
                r#"<?xml version="1.0"?><Package><Identity Name="OpenAI.Codex" Version="{version}" ProcessorArchitecture="{}" Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" /></Package>"#,if cfg!(target_arch="aarch64"){"arm64"}else{"x64"}
            )
            .into_bytes(),
        );
        files.insert("AppxBlockMap.xml".into(), b"<BlockMap/>".to_vec());
        files.insert("AppxSignature.p7x".into(), b"sig".to_vec());
        let (asar, _) = asar_core::fixture::AsarFixtureBuilder::new()
            .with_package_version("codex-desktop", RELEASE)
            .build_bytes()
            .unwrap();
        files.insert("app/resources/app.asar".into(), asar);
        let bytes = build_zip_from_files(&files).unwrap();
        let path = dir.join(format!("codex-{version}.msix"));
        fs::write(&path, &bytes).unwrap();
        let sha = file_sha256_hex(&path).unwrap();
        (path, sha)
    }

    fn make_coordinator(root: &Path) -> OperationCoordinator {
        OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            PathGuard::empty(),
            AuditStore::open(root.join("audit.jsonl")),
            crate::default_flavor_id(),
        )
    }

    fn options(base: &Path, selected: &str) -> CodexStoreUpgradeOptions {
        let (msix, sha) = make_msix_fixture(base, PACKAGE);
        CodexStoreUpgradeOptions {
            archive_path: Some(msix),
            expected_sha256: Some(sha),
            catalog_version: Some(selected.into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_three_part_label_must_not_hide_a_portable_package_rollback() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("portable");
        fs::create_dir_all(root.join("resources")).unwrap();
        fs::write(
            root.join("AppxManifest.xml"),
            br#"<Package><Identity Name="OpenAI.Codex" Version="26.1209.2771.0" /></Package>"#,
        )
        .unwrap();
        asar_core::fixture::AsarFixtureBuilder::new()
            .with_package_version("codex", RELEASE)
            .write_to_disk(&root.join("resources/app.asar"))
            .unwrap();
        let before = tx_engine::file_sha256_hex(&root.join("resources/app.asar")).unwrap();
        assert!(ensure_no_portable_downgrade(&root, RELEASE).is_ok());
        assert!(check_codex_portable_roots(
            &make_coordinator(temp.path()),
            std::slice::from_ref(&root),
            Some(RELEASE),
            Some(PACKAGE)
        )
        .is_err());
        assert_eq!(
            tx_engine::file_sha256_hex(&root.join("resources/app.asar")).unwrap(),
            before
        );
    }

    #[test]
    fn export_requires_declared_architecture_even_for_a_known_package_version() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("unknown.msix");
        let bytes = installer::build_zip_from_files(&BTreeMap::from([(
            "AppxManifest.xml".into(),
            br#"<Package><Identity Name="OpenAI.Codex" Version="26.1209.2770.0" /></Package>"#
                .to_vec(),
        )]))
        .unwrap();
        fs::write(&path, bytes).unwrap();
        assert_eq!(codex_msix_package_version(&path).as_deref(), Some(PACKAGE));
        assert_eq!(
            checked_package_version(&path, "windows-x64")
                .unwrap_err()
                .code,
            ErrorCode::IntegrityMismatch
        );
    }

    #[test]
    fn codex_package_without_a_readable_payload_is_not_a_release() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("AppxManifest.xml"),
            br#"<Package><Identity Name="OpenAI.Codex" Version="26.1209.2770.0" /></Package>"#,
        )
        .unwrap();
        assert!(detect_codex_app_version_in_root(dir.path()).is_none());
    }

    fn transition_vectors() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/client_version_governance.json"
        ))
        .unwrap()
    }

    #[test]
    fn four_part_selection_cannot_mask_a_payload_downgrade_or_unknown_origin() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let selected = options(tmp.path(), PACKAGE);
        for app in [Some("26.1212.42001".to_string()), None] {
            let mut before = installed("26.1209.2769.0");
            before.app_version = app;
            let driver = MockDriver {
                installed: Mutex::new(Some(before)),
                next: Some(installed(PACKAGE)),
                ..Default::default()
            };
            assert!(coord
                .upgrade_codex_msix_store_with_driver(&selected, &driver, &IdleProbe)
                .is_err());
            assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
        }
    }

    #[test]
    fn reviewed_transition_tracks_both_identities_for_either_legacy_label() {
        let dir = tempfile::tempdir().unwrap();
        let (file, digest) = make_msix_fixture(dir.path(), PACKAGE);
        let data = transition_vectors();
        assert_eq!(data["codexTarget"]["appVersion"], RELEASE);
        assert_eq!(data["codexTarget"]["packageVersion"], PACKAGE);
        for row in data["codexTransitions"].as_array().unwrap() {
            let mut before = installed(row["packageVersion"].as_str().unwrap());
            before.package_family_name = Some("OpenAI.Codex_fixture".into());
            before.app_version = row["appVersion"].as_str().map(str::to_owned);
            let decision = row["decision"].as_str().unwrap();
            assert_eq!(
                require_ordinary_upgrade(&before, RELEASE, PACKAGE).is_ok(),
                decision == "upgrade",
                "{row}"
            );
            for selected in [PACKAGE, RELEASE] {
                let review = review_store_package(&file, selected, &digest, before.clone());
                match decision {
                    "same" | "package-revision" | "downgrade" => {
                        let review = review.unwrap_or_else(|e| panic!("{row}: {e:?}"));
                        let (from, to) = review.comparison_versions();
                        assert_eq!(
                            compare_dotted_versions(from, to) == Some(Ordering::Greater),
                            decision == "downgrade",
                            "{row}"
                        );
                    }
                    "conflict" | "upgrade" | "unknown" => assert!(review.is_err(), "{row}"),
                    unexpected => panic!("invalid transition {unexpected}"),
                }
            }
        }
    }

    #[test]
    fn shell_only_rollback_still_requires_a_snapshot_even_with_the_same_inner_release() {
        let dir = tempfile::tempdir().unwrap();
        let (file, digest) = make_msix_fixture(dir.path(), PACKAGE);
        let mut before = installed("26.1209.2771.0");
        before.package_family_name = Some("OpenAI.Codex_fixture".into());
        for label in [PACKAGE, RELEASE] {
            let review = review_store_package(&file, label, &digest, before.clone()).unwrap();
            assert_eq!(review.comparison_versions(), ("26.1209.2771.0", PACKAGE));
            assert_eq!(review.app_version, RELEASE);
        }
    }

    #[test]
    fn only_reviewed_signed_and_double_bound_msix_can_use_the_replacement_route() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let temp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(temp.path());
        let selected = options(temp.path(), RELEASE);
        let file = selected.archive_path.as_ref().unwrap();
        let sha = selected.expected_sha256.as_ref().unwrap();
        let mut current = installed("26.1212.8412.0");
        current.app_version = Some("26.1212.42001".into());
        current.package_family_name = Some("OpenAI.Codex_fixture".into());
        let mut target = installed(PACKAGE);
        target.package_family_name = current.package_family_name.clone();
        let driver = MockDriver {
            installed: Mutex::new(Some(current.clone())),
            next: Some(target.clone()),
            ..Default::default()
        };
        assert!(coord
            .upgrade_codex_msix_store_with_driver(&selected, &driver, &IdleProbe)
            .is_err());
        assert!(review_store_package(file, "26.1199.1111", sha, current.clone()).is_err());
        let review = review_store_package(file, RELEASE, sha, current.clone()).unwrap();
        let wrong = MockDriver {
            installed: Mutex::new(Some(current.clone())),
            reject_signature: true,
            ..Default::default()
        };
        assert!(coord
            .deploy_store_package(&selected, &wrong, &IdleProbe, Some(&review))
            .is_err());
        assert_eq!(*wrong.appx_calls.lock().unwrap(), 0);
        current.app_version = Some("26.1212.42002".into());
        *driver.installed.lock().unwrap() = Some(current);
        assert!(coord
            .deploy_store_package(&selected, &driver, &IdleProbe, Some(&review))
            .is_err());
        assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
        *driver.installed.lock().unwrap() = Some(review.installed.clone());
        let done = coord
            .deploy_store_package(&selected, &driver, &IdleProbe, Some(&review))
            .unwrap();
        assert_eq!(done.after_version.as_deref(), Some(RELEASE));
        assert_eq!(done.after_package_version.as_deref(), Some(PACKAGE));
        let same = review_store_package(file, PACKAGE, sha, target).unwrap();
        coord
            .deploy_store_package(&selected, &driver, &IdleProbe, Some(&same))
            .unwrap();
        assert_eq!(*driver.appx_calls.lock().unwrap(), 2);
        for force in [true, false] {
            let encoded = appx_command(file, sha, force).unwrap();
            let bytes = STANDARD.decode(encoded).unwrap();
            let (units, remaining) = bytes.as_chunks::<2>();
            assert!(remaining.is_empty(), "incomplete UTF-16 code unit");
            let script = String::from_utf16(
                &units
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            assert_eq!(script.contains("-ForceUpdateFromAnyVersion"), force);
            assert!(script.contains("exit $hr"));
            assert!(script.contains("Get-FileHash"));
        }
    }

    #[test]
    fn reinstall_timeout_cannot_be_settled_by_the_preexisting_version() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let mut selected = options(tmp.path(), RELEASE);
        let cache = tmp.path().join("reinstall.verified");
        fs::rename(selected.archive_path.as_ref().unwrap(), &cache).unwrap();
        selected.archive_path = Some(cache.clone());
        let mut before = installed(PACKAGE);
        before.package_family_name = Some("OpenAI.Codex_fixture".into());
        let review = review_store_package(
            &cache,
            RELEASE,
            selected.expected_sha256.as_ref().unwrap(),
            before.clone(),
        )
        .unwrap();
        let driver = MockDriver {
            installed: Mutex::new(Some(before)),
            error: Some(ErrorCode::Timeout),
            ..Default::default()
        };
        let err = coord
            .deploy_store_package(&selected, &driver, &IdleProbe, Some(&review))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Timeout);
        assert_eq!(coord.settle_completed_msix(&driver).unwrap(), 0);
        assert!(cache.is_file());
    }

    #[test]
    fn exited_deployer_settles_only_its_unchanged_staging_even_if_installation_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let mut selected = options(tmp.path(), RELEASE);
        let cache = tmp.path().join("download.verified");
        fs::rename(selected.archive_path.as_ref().unwrap(), &cache).unwrap();
        selected.archive_path = Some(cache.clone());
        let pid = std::process::id();
        let birth = installer::process_identity::creation_time(pid).unwrap();
        let driver = MockDriver {
            timeout_owner: Some((pid, birth)),
            error: Some(ErrorCode::Timeout),
            ..Default::default()
        };
        assert_eq!(
            coord
                .upgrade_codex_msix_store_with_driver(&selected, &driver, &IdleProbe)
                .unwrap_err()
                .code,
            ErrorCode::Timeout
        );
        let downloads = coord.shared_state.base_dir().join("downloads");
        let dir = fs::read_dir(downloads)
            .unwrap()
            .flatten()
            .find(|e| e.path().is_dir())
            .unwrap()
            .path();
        let marker = dir.join("pending-appx.json");
        let mut pending: PendingAppx = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        assert_eq!(pending.owner, Some((pid, birth)));
        fs::write(&marker, serde_json::to_vec(&pending).unwrap()).unwrap();
        assert_eq!(coord.settle_completed_msix(&driver).unwrap(), 0);
        pending.owner = Some((pid, birth.saturating_sub(1).max(1)));
        fs::write(&marker, serde_json::to_vec(&pending).unwrap()).unwrap();
        let extra = dir.join("not-owned");
        fs::write(&extra, "user").unwrap();
        assert_eq!(coord.settle_completed_msix(&driver).unwrap(), 0);
        fs::remove_file(extra).unwrap();
        assert_eq!(coord.settle_completed_msix(&driver).unwrap(), 1);
        assert!(!dir.exists() && cache.is_file());
        assert!(driver.installed.lock().unwrap().is_none());
    }

    #[test]
    fn timeout_keeps_the_owned_msix_alias_and_hresult_survives_without_a_log() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let mut selected = options(tmp.path(), RELEASE);
        let cache = tmp.path().join("download.verified");
        fs::rename(selected.archive_path.as_ref().unwrap(), &cache).unwrap();
        selected.archive_path = Some(cache.clone());
        let driver = MockDriver {
            error: Some(ErrorCode::Timeout),
            ..Default::default()
        };
        let err = coord
            .upgrade_codex_msix_store_with_driver(&selected, &driver, &IdleProbe)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Timeout);
        let downloads = coord.shared_state.base_dir().join("downloads");
        let paths: Vec<_> = fs::read_dir(&downloads)
            .unwrap()
            .map(|r| r.unwrap().path())
            .filter(|p| p.is_dir())
            .collect();
        assert_eq!(paths.len(), 1);
        let alias = paths[0].join("ChatGPT.msix");
        assert_eq!(
            file_sha256_hex(&alias).unwrap(),
            selected.expected_sha256.unwrap()
        );
        assert!(cache.exists());
        assert_eq!(coord.settle_completed_msix(&driver).unwrap(), 0);
        assert!(alias.is_file());
        *driver.installed.lock().unwrap() = Some(installed(PACKAGE));
        assert_eq!(coord.settle_completed_msix(&driver).unwrap(), 1);
        assert!(!alias.exists() && cache.exists());
        assert_eq!(
            classify_appx_install_failure("", Some(0x80073d02u32 as i32), false).code,
            ErrorCode::ProcessRunning
        );
    }

    #[test]
    fn cached_store_versions_are_bound_to_the_verified_package_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let (msix, sha) = make_msix_fixture(tmp.path(), PACKAGE);
        let driver = MockDriver {
            installed: Mutex::new(Some(installed(PACKAGE))),
            ..Default::default()
        };
        assert_eq!(
            cached_codex_store_versions(&msix, &sha, &driver),
            Some(CodexStorePackageVersions {
                cached_package_version: PACKAGE.into(),
                cached_app_version: Some(RELEASE.into()),
                installed_package_version: Some(PACKAGE.into()),
                installed_app_version: Some(RELEASE.into()),
            })
        );
        assert!(cached_codex_store_versions(&msix, &"0".repeat(64), &driver).is_none());
        *driver.installed.lock().unwrap() = None;
        let candidate = cached_codex_store_versions(&msix, &sha, &driver).unwrap();
        assert_eq!(candidate.cached_package_version, PACKAGE);
        assert_eq!(candidate.installed_package_version, None);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
    }

    #[test]
    fn verified_cache_alias_is_checked_before_unpacking_and_removed_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let cache = coord.shared_state.base_dir().join("downloads");
        fs::create_dir_all(&cache).unwrap();
        let file = cache.join("blob.verified");
        fs::write(&file, b"not a zip").unwrap();
        let opts = CodexStoreUpgradeOptions {
            archive_path: Some(file.clone()),
            expected_sha256: Some(file_sha256_hex(&file).unwrap()),
            catalog_version: Some(RELEASE.into()),
            ..Default::default()
        };
        let driver = MockDriver {
            reject_signature: true,
            ..Default::default()
        };
        let err = coord
            .upgrade_codex_msix_store_with_driver(&opts, &driver, &IdleProbe)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::SignatureFailed);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
        assert!(file.is_file());
    }

    #[test]
    fn fresh_and_update_require_the_selected_release_or_package() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        for selected in [RELEASE, PACKAGE] {
            for previous in [None, Some(installed("26.1201.5006.0"))] {
                let driver = MockDriver {
                    installed: Mutex::new(previous),
                    next: Some(installed(PACKAGE)),
                    ..Default::default()
                };
                let report = coord
                    .upgrade_codex_msix_store_with_driver(
                        &options(tmp.path(), selected),
                        &driver,
                        &IdleProbe,
                    )
                    .unwrap();
                assert_eq!(report.method, CodexStoreUpgradeMethod::MirrorMsixAppx);
                assert_eq!(report.after_package_version.as_deref(), Some(PACKAGE));
                assert_eq!(report.after_version.as_deref(), Some(RELEASE));
                assert!(!report.portable_synced);
                assert_eq!(*driver.appx_calls.lock().unwrap(), 1);
            }
        }
    }

    #[test]
    fn missing_archive_bad_hash_mislabeled_package_and_downgrade_never_deploy() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let driver = MockDriver::default();
        let good = options(tmp.path(), RELEASE);
        for bad in [
            CodexStoreUpgradeOptions {
                archive_path: None,
                ..good.clone()
            },
            CodexStoreUpgradeOptions {
                expected_sha256: None,
                ..good.clone()
            },
            CodexStoreUpgradeOptions {
                expected_sha256: Some("f".repeat(64)),
                ..good.clone()
            },
            CodexStoreUpgradeOptions {
                catalog_version: None,
                ..good.clone()
            },
            options(tmp.path(), "26.1209.2771.0"),
            options(tmp.path(), "26.1209.32026"),
            options(tmp.path(), "../../escape"),
            options(tmp.path(), "26..."),
        ] {
            coord
                .upgrade_codex_msix_store_with_driver(&bad, &driver, &RunningProbe)
                .expect_err("invalid package must not trigger app shutdown or deployment");
        }
        *driver.installed.lock().unwrap() = Some(installed("26.1209.2771.0"));
        let err = coord
            .upgrade_codex_msix_store_with_driver(&good, &driver, &RunningProbe)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::PreconditionFailed);
        *driver.installed.lock().unwrap() = Some(installed(PACKAGE));
        let report = coord
            .upgrade_codex_msix_store_with_driver(&good, &driver, &RunningProbe)
            .unwrap();
        assert_eq!(report.method, CodexStoreUpgradeMethod::AlreadyUpToDate);
        *driver.installed.lock().unwrap() = None;
        let err = coord
            .upgrade_codex_msix_store_with_driver(&good, &driver, &RunningProbe)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ProcessRunning);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
    }

    #[test]
    fn deployment_errors_are_returned_and_never_trigger_another_installer() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let opts = options(tmp.path(), RELEASE);
        for code in [
            ErrorCode::SignatureFailed,
            ErrorCode::ProcessRunning,
            ErrorCode::PreconditionFailed,
        ] {
            let driver = MockDriver {
                error: Some(code),
                ..Default::default()
            };
            assert_eq!(
                coord
                    .upgrade_codex_msix_store_with_driver(&opts, &driver, &IdleProbe)
                    .unwrap_err()
                    .code,
                code
            );
            assert_eq!(*driver.appx_calls.lock().unwrap(), 1);
        }
    }

    #[test]
    fn wrong_post_install_version_does_not_report_success() {
        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let opts = options(tmp.path(), RELEASE);
        for next in [
            None,
            Some(installed("26.1209.4107.0")),
            Some(InstalledStorePackage {
                app_version: Some("26.1209.32028".into()),
                ..installed(PACKAGE)
            }),
            Some(InstalledStorePackage {
                app_version: None,
                ..installed(PACKAGE)
            }),
        ] {
            let driver = MockDriver {
                next,
                ..Default::default()
            };
            coord
                .upgrade_codex_msix_store_with_driver(&opts, &driver, &IdleProbe)
                .unwrap_err();
            assert_eq!(*driver.appx_calls.lock().unwrap(), 1);
        }
    }

    #[test]
    fn validates_store_product_id_strictly() {
        assert_eq!(validate_store_product_id(None).unwrap(), "9PLM9XGG6VKS");
        assert_eq!(
            validate_store_product_id(Some("9plm9xgg6vks")).unwrap(),
            "9PLM9XGG6VKS"
        );
        assert!(validate_store_product_id(Some("9PLM9XGG6VKS;calc")).is_err());
        assert!(validate_store_product_id(Some("short")).is_err());
    }

    #[test]
    fn fresh_msix_install_ignores_standalone_cli_and_portable_copy_but_blocks_store_gui() {
        use crate::process_guard::ActiveProcessInfo;

        struct ScopedProbe(Vec<ActiveProcessInfo>);
        impl ProcessProbe for ScopedProbe {
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                Ok(self.0.iter().map(|p| p.name.clone()).collect())
            }
            fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
                Ok(self.0.clone())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let coord = make_coordinator(tmp.path());
        let opts = options(tmp.path(), RELEASE);

        // Standalone CLI `codex.exe`, separate portable `ChatGPT.exe`, and `CodexSandboxService`
        // running under WindowsApps must NOT falsely block MSIX installation!
        let non_conflicting = ScopedProbe(vec![
            ActiveProcessInfo {
                name: "codex.exe".into(),
                executable_path: Some(PathBuf::from(
                    r"C:\Users\Administrator\AppData\Roaming\npm\node_modules\@openai\codex\vendor\codex.exe",
                )),
            },
            ActiveProcessInfo {
                name: "ChatGPT.exe".into(),
                executable_path: Some(PathBuf::from(
                    r"C:\Users\Administrator\AppData\Local\CCA-App-Manager\Apps\codex\app\ChatGPT.exe",
                )),
            },
            ActiveProcessInfo {
                name: "codex-windows-sandbox-service.exe".into(),
                executable_path: Some(PathBuf::from(
                    r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1209.2770.0_x64__2p2nqsd0c76g0\app\resources\codex-windows-sandbox-service.exe",
                )),
            },
        ]);
        let driver = MockDriver {
            installed: Mutex::new(None),
            next: Some(installed(PACKAGE)),
            ..Default::default()
        };
        let report = coord
            .upgrade_codex_msix_store_with_driver(&opts, &driver, &non_conflicting)
            .unwrap();
        assert_eq!(report.method, CodexStoreUpgradeMethod::MirrorMsixAppx);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 1);

        // Running WindowsApps `OpenAI.Codex_*` GUI process MUST still block MSIX deployment.
        let conflicting_store = ScopedProbe(vec![ActiveProcessInfo {
            name: "ChatGPT.exe".into(),
            executable_path: Some(PathBuf::from(
                r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1201.5006.0_x64__2p2nqsd0c76g0\app\ChatGPT.exe",
            )),
        }]);
        let blocked_driver = MockDriver {
            installed: Mutex::new(None),
            next: Some(installed(PACKAGE)),
            ..Default::default()
        };
        let err = coord
            .upgrade_codex_msix_store_with_driver(&opts, &blocked_driver, &conflicting_store)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ProcessRunning);
        assert_eq!(*blocked_driver.appx_calls.lock().unwrap(), 0);
    }

    #[test]
    fn classifies_appx_privilege_builtin_admin_and_encoded_elevation_script() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};

        let in_use = classify_appx_install_failure("HRESULT 0x80073D02", Some(1), false);
        assert_eq!(in_use.code, ErrorCode::ProcessRunning);

        let access_denied = classify_appx_install_failure(
            "Add-AppxPackage : 拒绝访问。(0x80070005)",
            Some(1),
            false,
        );
        assert_eq!(access_denied.code, ErrorCode::Permission);
        assert!(access_denied.message.contains("Add-AppxPackage"));
        assert!(access_denied.message.contains("便携安装"));

        let builtin_admin = classify_appx_install_failure(
            "Add-AppxPackage : 部署失败，HRESULT: 0x80073CF9",
            Some(1),
            true,
        );
        assert_eq!(builtin_admin.code, ErrorCode::Permission);
        assert!(builtin_admin.message.contains("内置 Administrator"));
        assert!(builtin_admin.message.contains("secpol.msc"));

        let sha = "a".repeat(64);
        let encoded = build_elevated_add_appx_encoded_command(
            Path::new(r"\\?\C:\Users\O'Brien‘Test\Downloads\ChatGPT.msix"),
            &sha,
            Path::new(r"C:\Temp\cca'err.log"),
        )
        .unwrap();
        let bytes = STANDARD.decode(encoded).unwrap();
        let (units, tail) = bytes.as_chunks::<2>();
        assert!(
            tail.is_empty(),
            "incomplete UTF-16 unit in the encoded command"
        );
        let utf16: Vec<_> = units.iter().copied().map(u16::from_le_bytes).collect();
        let script = String::from_utf16(&utf16).unwrap();
        assert!(!script.contains(r"\\?\"));
        assert!(script.contains(r"C:\Users\O''Brien‘‘Test\Downloads\ChatGPT.msix"));
        assert!(script.contains("Get-FileHash -LiteralPath $msix -Algorithm SHA256"));
        assert!(!script.contains("Set-Content") && !script.contains("$errFile"));
        assert!(script.contains("exit $hr"));
        assert!(script.contains("Add-AppxPackage -Path $msix -ErrorAction Stop"));

        assert!(build_elevated_add_appx_encoded_command(
            Path::new("bad\npath.msix"),
            &sha,
            Path::new("err.log"),
        )
        .is_err());
        assert!(build_elevated_add_appx_encoded_command(
            Path::new("good.msix"),
            "not-a-sha",
            Path::new("err.log"),
        )
        .is_err());

        #[cfg(windows)]
        {
            let _ = win32_appx::inspect_current_process_token();
        }
    }
}
