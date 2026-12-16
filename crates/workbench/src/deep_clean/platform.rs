//! Platform-specific HKCU registry, OS credential store, Windows MSIX AppxPackage,
//! native uninstaller execution, and diagnostic advisory probes for deep trace cleanup.
//!
//! Strict safety boundaries:
//! - Registry access is restricted exclusively to `HKEY_CURRENT_USER` (`HKCU`) and exact
//!   per-client allowlisted subkeys (never touches `HKLM`).
//! - Credential store enumeration & deletion strictly filters against per-client allowlisted
//!   target/service names and explicitly excludes CCA-App-Manager's own vault (`org.cca-app-manager.*`).
//! - MSIX removal and native uninstaller execution use exact allowlisted package names / verified
//!   executable paths without shell interpolation.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::Path;

use i18n_pack::TargetApp;

use crate::{ErrorCode, WorkbenchError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemTraceEntry {
    pub target: String,
    pub label: String,
    pub detail: String,
}

pub trait SystemTraceBackend: Send + Sync {
    fn list_hkcu_keys(&self, app: TargetApp) -> Vec<SystemTraceEntry>;
    fn delete_hkcu_key(&self, app: TargetApp, subkey: &str) -> Result<(), WorkbenchError>;

    fn list_credentials(&self, app: TargetApp) -> Vec<SystemTraceEntry>;
    fn delete_credential(&self, app: TargetApp, target: &str) -> Result<(), WorkbenchError>;

    fn list_msix_packages(&self, app: TargetApp) -> Vec<SystemTraceEntry>;
    fn remove_msix_package(&self, app: TargetApp, full_name: &str) -> Result<(), WorkbenchError>;

    fn run_native_uninstaller(&self, path: &Path, args: &[&str]) -> Result<(), WorkbenchError>;

    fn inspect_advisories(&self, app: TargetApp) -> Vec<String>;
}

pub struct RealSystemTraceBackend;

pub(crate) const HKCU_RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub(crate) const HKCU_RUN_VALUE_SEP: &str = "::";

pub(crate) fn allowlisted_hkcu_subkeys(app: TargetApp) -> &'static [(&'static str, &'static str)] {
    match app {
        TargetApp::Claude => &[
            (
                r"Software\Classes\claude",
                "Claude URL 协议关联键（claude://）",
            ),
            (r"Software\Anthropic", "Anthropic 当前用户注册表配置项"),
            (r"Software\Claude", "Claude 当前用户注册表配置项"),
            (
                r"Software\Policies\Claude",
                "Claude 当前用户策略注册表残留项（HKCU）",
            ),
            (
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AnthropicClaude",
                "Claude Squirrel 卸载注册表项",
            ),
            (
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Claude",
                "Claude 卸载注册表项",
            ),
        ],
        TargetApp::Codex => &[
            (
                r"Software\Classes\codex",
                "Codex URL 协议关联键（codex://）",
            ),
            (
                r"Software\OpenAI\Codex",
                "OpenAI Codex 当前用户注册表配置项",
            ),
            (
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Codex",
                "Codex 卸载注册表项",
            ),
        ],
        TargetApp::Antigravity => &[
            (
                r"Software\Classes\antigravity",
                "Antigravity URL 协议关联键（antigravity://）",
            ),
            (
                r"Software\Google\Antigravity",
                "Antigravity 当前用户注册表配置项",
            ),
            (
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Antigravity",
                "Antigravity 卸载注册表项",
            ),
        ],
    }
}

pub(crate) fn is_allowlisted_hkcu_run_value(app: TargetApp, value_name: &str) -> bool {
    let lower = value_name.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.contains("cca-app-manager") {
        return false;
    }
    match app {
        TargetApp::Claude => {
            lower == "claude"
                || lower == "anthropicclaude"
                || lower.starts_with("com.anthropic.claude")
                || lower == "claude-desktop"
        }
        TargetApp::Codex => {
            lower == "codex" || lower == "openai.codex" || lower.starts_with("com.openai.codex")
        }
        TargetApp::Antigravity => {
            lower == "antigravity" || lower.starts_with("com.google.antigravity")
        }
    }
}

pub(crate) fn parse_hkcu_run_value_target(target: &str) -> Option<&str> {
    let (subkey, value) = target.split_once(HKCU_RUN_VALUE_SEP)?;
    if subkey.eq_ignore_ascii_case(HKCU_RUN_SUBKEY) && !value.is_empty() {
        Some(value)
    } else {
        None
    }
}

pub(crate) fn is_allowlisted_hkcu_subkey(app: TargetApp, subkey: &str) -> bool {
    if let Some(value_name) = parse_hkcu_run_value_target(subkey) {
        return is_allowlisted_hkcu_run_value(app, value_name);
    }
    allowlisted_hkcu_subkeys(app)
        .iter()
        .any(|(allowed, _)| allowed.eq_ignore_ascii_case(subkey))
}

pub(crate) fn credential_target_matches_app(app: TargetApp, target_name: &str) -> bool {
    let trimmed = target_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Never touch CCA-App-Manager's own connection slots or unrelated Windows credentials.
    if lower.starts_with("org.cca-app-manager.") || lower.contains("cca-app-manager") {
        return false;
    }
    match app {
        TargetApp::Claude => {
            lower == "claude code-credentials"
                || lower.starts_with("claude code-credentials")
                || lower == "claude safe storage"
                || lower.starts_with("claude safe storage")
                || lower.starts_with("anthropicclaude")
                || lower.starts_with("claude.ai")
                || lower.contains("com.anthropic.claude")
                || lower.starts_with("claude-desktop")
        }
        TargetApp::Codex => {
            lower == "codex safe storage"
                || lower.starts_with("codex safe storage")
                || lower.contains("com.openai.codex")
                || lower.starts_with("openai-codex")
        }
        TargetApp::Antigravity => {
            lower == "antigravity safe storage"
                || lower.starts_with("antigravity safe storage")
                || lower.contains("com.google.antigravity")
        }
    }
}

pub(crate) fn msix_package_matches_app(app: TargetApp, package_full_name: &str) -> bool {
    let trimmed = package_full_name.trim();
    if trimmed.is_empty() || trimmed.contains(['\'', '"', ';', '|', '&', '$', '`', '\r', '\n', ' '])
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    match app {
        TargetApp::Claude => lower.starts_with("claude_") || lower.starts_with("anthropic.claude_"),
        TargetApp::Codex => {
            lower.starts_with("openai.codex_") || lower.starts_with("openai.codexprimaryruntime.")
        }
        TargetApp::Antigravity => false,
    }
}

#[cfg(target_os = "macos")]
fn macos_credential_services(app: TargetApp) -> &'static [(&'static str, &'static str)] {
    match app {
        TargetApp::Claude => &[
            (
                "Claude Code-credentials",
                "macOS 钥匙串：Claude Code OAuth 凭据",
            ),
            (
                "Claude Safe Storage",
                "macOS 钥匙串：Claude Desktop 加密存储密钥",
            ),
        ],
        TargetApp::Codex => &[(
            "Codex Safe Storage",
            "macOS 钥匙串：Codex Desktop 加密存储密钥",
        )],
        TargetApp::Antigravity => &[(
            "Antigravity Safe Storage",
            "macOS 钥匙串：Antigravity Desktop 加密存储密钥",
        )],
    }
}

#[cfg(windows)]
mod win_native {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::ptr;

    use crate::{ErrorCode, WorkbenchError};

    type Hkey = isize;
    const HKEY_CURRENT_USER: Hkey = -2147483647isize; // 0x80000001
    const HKEY_LOCAL_MACHINE: Hkey = -2147483646isize; // 0x80000002
    const KEY_READ: u32 = 0x20019;
    const KEY_WRITE: u32 = 0x20006;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_MORE_DATA: i32 = 234;
    const ERROR_NO_MORE_ITEMS: i32 = 259;

    const CRED_TYPE_GENERIC: u32 = 1;
    const ERROR_NOT_FOUND: u32 = 1168;

    #[repr(C)]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written_low: u32,
        last_written_high: u32,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut core::ffi::c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: Hkey,
            subkey: *const u16,
            options: u32,
            sam_desired: u32,
            result: *mut Hkey,
        ) -> i32;
        fn RegDeleteTreeW(hkey: Hkey, subkey: *const u16) -> i32;
        fn RegEnumValueW(
            hkey: Hkey,
            index: u32,
            value_name: *mut u16,
            ch_value_name: *mut u32,
            reserved: *mut u32,
            value_type: *mut u32,
            data: *mut u8,
            cb_data: *mut u32,
        ) -> i32;
        fn RegEnumKeyExW(
            hkey: Hkey,
            index: u32,
            name: *mut u16,
            ch_name: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            ch_class: *mut u32,
            last_write_time: *mut core::ffi::c_void,
        ) -> i32;
        fn RegDeleteValueW(hkey: Hkey, value_name: *const u16) -> i32;
        fn RegCloseKey(hkey: Hkey) -> i32;

        fn CredEnumerateW(
            filter: *const u16,
            flags: u32,
            count: *mut u32,
            credentials: *mut *mut *mut CredentialW,
        ) -> i32;
        fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut core::ffi::c_void);
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLastError() -> u32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe fn from_wide_ptr(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        OsString::from_wide(slice).to_string_lossy().into_owned()
    }

    pub fn hkcu_subkey_exists(subkey: &str) -> bool {
        let wide = to_wide(subkey);
        let mut handle: Hkey = 0;
        // SAFETY: `wide` is NUL-terminated and `handle` is valid writable storage.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide.as_ptr(), 0, KEY_READ, &mut handle) };
        if status == ERROR_SUCCESS {
            // SAFETY: `handle` was successfully opened above.
            unsafe {
                RegCloseKey(handle);
            }
            true
        } else {
            false
        }
    }

    pub fn hklm_subkey_exists(subkey: &str) -> bool {
        let wide = to_wide(subkey);
        let mut handle: Hkey = 0;
        // SAFETY: Read-only probe against HKLM; handle is immediately closed if opened.
        let status =
            unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide.as_ptr(), 0, KEY_READ, &mut handle) };
        if status == ERROR_SUCCESS {
            unsafe {
                RegCloseKey(handle);
            }
            true
        } else {
            false
        }
    }

    pub fn list_hkcu_value_names(subkey: &str) -> Vec<String> {
        let wide = to_wide(subkey);
        let mut handle: Hkey = 0;
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide.as_ptr(), 0, KEY_READ, &mut handle) };
        if status != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut names = Vec::new();
        let mut index = 0u32;
        loop {
            let mut buf = vec![0u16; 512];
            let mut len = buf.len() as u32;
            let res = unsafe {
                RegEnumValueW(
                    handle,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if res == ERROR_NO_MORE_ITEMS {
                break;
            }
            if res == ERROR_SUCCESS && len > 0 {
                let s = OsString::from_wide(&buf[..len as usize])
                    .to_string_lossy()
                    .into_owned();
                if !s.is_empty() {
                    names.push(s);
                }
            }
            index = index.saturating_add(1);
            if index >= 512 {
                break;
            }
        }
        unsafe {
            RegCloseKey(handle);
        }
        names.sort();
        names.dedup();
        names
    }

    pub fn list_installed_msix_full_names() -> Option<Vec<String>> {
        let wide = to_wide(
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages",
        );
        let mut handle: Hkey = 0;
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide.as_ptr(), 0, KEY_READ, &mut handle) };
        if status != ERROR_SUCCESS {
            return None;
        }
        let mut names = Vec::new();
        let mut saw_any = false;
        let mut index = 0u32;
        let mut buf = vec![0u16; 512];
        loop {
            let mut len = buf.len() as u32;
            let res = unsafe {
                RegEnumKeyExW(
                    handle,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if res == ERROR_NO_MORE_ITEMS {
                break;
            }
            if res == ERROR_MORE_DATA {
                if buf.len() >= 4096 {
                    index = index.saturating_add(1);
                    continue;
                }
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            if res != ERROR_SUCCESS {
                break;
            }
            index = index.saturating_add(1);
            saw_any = true;
            if len > 0 {
                let s = OsString::from_wide(&buf[..len as usize])
                    .to_string_lossy()
                    .into_owned();
                if !s.is_empty() {
                    names.push(s);
                }
            }
        }
        unsafe {
            RegCloseKey(handle);
        }
        saw_any.then_some(names)
    }

    pub fn delete_hkcu_value(subkey: &str, value_name: &str) -> Result<(), WorkbenchError> {
        let wide_sub = to_wide(subkey);
        let mut handle: Hkey = 0;
        let open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide_sub.as_ptr(),
                0,
                KEY_READ | KEY_WRITE,
                &mut handle,
            )
        };
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if open != ERROR_SUCCESS {
            return Err(WorkbenchError::new(
                ErrorCode::Permission,
                format!("打开 HKCU\\{subkey} 失败（系统错误码 {open}）"),
            ));
        }
        let wide_val = to_wide(value_name);
        let status = unsafe { RegDeleteValueW(handle, wide_val.as_ptr()) };
        unsafe {
            RegCloseKey(handle);
        }
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(WorkbenchError::new(
                ErrorCode::Permission,
                format!("清理 HKCU\\{subkey} 自启项 {value_name} 失败（系统错误码 {status}）"),
            ))
        }
    }

    pub fn delete_hkcu_subkey(subkey: &str) -> Result<(), WorkbenchError> {
        let wide = to_wide(subkey);
        let mut handle: Hkey = 0;
        // SAFETY: Verify we can open with write access under HKCU before deleting tree.
        let open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide.as_ptr(),
                0,
                KEY_READ | KEY_WRITE,
                &mut handle,
            )
        };
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if open == ERROR_SUCCESS {
            unsafe {
                RegCloseKey(handle);
            }
        }
        // SAFETY: `HKEY_CURRENT_USER` + NUL-terminated allowlisted subkey deletes only that user subkey.
        let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide.as_ptr()) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(WorkbenchError::new(
                ErrorCode::Permission,
                format!("清理 HKCU 注册表项 {subkey} 失败（系统错误码 {status}）"),
            ))
        }
    }

    pub fn enumerate_generic_credential_targets() -> Vec<String> {
        let mut count: u32 = 0;
        let mut creds: *mut *mut CredentialW = ptr::null_mut();
        // SAFETY: `filter = null` enumerates current user's credentials; freed via `CredFree`.
        let ok = unsafe { CredEnumerateW(ptr::null(), 0, &mut count, &mut creds) };
        if ok == 0 || creds.is_null() {
            return Vec::new();
        }
        let mut out = Vec::new();
        // SAFETY: `creds` points to `count` valid `*mut CredentialW` entries until `CredFree`.
        unsafe {
            let slice = std::slice::from_raw_parts(creds, count as usize);
            for &entry_ptr in slice {
                if !entry_ptr.is_null() {
                    let entry = &*entry_ptr;
                    if entry.cred_type == CRED_TYPE_GENERIC && !entry.target_name.is_null() {
                        let name = from_wide_ptr(entry.target_name);
                        if !name.is_empty() {
                            out.push(name);
                        }
                    }
                }
            }
            CredFree(creds.cast());
        }
        out.sort();
        out.dedup();
        out
    }

    pub fn delete_generic_credential(target: &str) -> Result<(), WorkbenchError> {
        let wide = to_wide(target);
        // SAFETY: `wide` is NUL-terminated target name verified against allowlist.
        let ok = unsafe { CredDeleteW(wide.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok != 0 {
            return Ok(());
        }
        let code = unsafe { GetLastError() };
        if code == ERROR_NOT_FOUND {
            Ok(())
        } else {
            Err(WorkbenchError::new(
                ErrorCode::Permission,
                format!("清理 Windows 凭据管理器条目 {target} 失败（错误码 {code}）"),
            ))
        }
    }
}

impl SystemTraceBackend for RealSystemTraceBackend {
    fn list_hkcu_keys(&self, app: TargetApp) -> Vec<SystemTraceEntry> {
        #[cfg(windows)]
        {
            let mut entries: Vec<SystemTraceEntry> = allowlisted_hkcu_subkeys(app)
                .iter()
                .filter(|(subkey, _)| win_native::hkcu_subkey_exists(subkey))
                .map(|(subkey, desc)| SystemTraceEntry {
                    target: (*subkey).to_string(),
                    label: format!("HKCU\\{subkey}"),
                    detail: (*desc).to_string(),
                })
                .collect();
            for value_name in win_native::list_hkcu_value_names(HKCU_RUN_SUBKEY) {
                if is_allowlisted_hkcu_run_value(app, &value_name) {
                    entries.push(SystemTraceEntry {
                        target: format!("{HKCU_RUN_SUBKEY}{HKCU_RUN_VALUE_SEP}{value_name}"),
                        label: format!("HKCU\\...\\Run 自启值：{value_name}"),
                        detail: "当前用户开机自启注册表值（仅删除该客户端单项，不影响其他软件）"
                            .into(),
                    });
                }
            }
            entries
        }
        #[cfg(not(windows))]
        {
            let _ = app;
            Vec::new()
        }
    }

    fn delete_hkcu_key(&self, app: TargetApp, subkey: &str) -> Result<(), WorkbenchError> {
        if !is_allowlisted_hkcu_subkey(app, subkey) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("拒绝删除白名单之外的注册表项：{subkey}"),
            ));
        }
        #[cfg(windows)]
        {
            if let Some(value_name) = parse_hkcu_run_value_target(subkey) {
                win_native::delete_hkcu_value(HKCU_RUN_SUBKEY, value_name)
            } else {
                win_native::delete_hkcu_subkey(subkey)
            }
        }
        #[cfg(not(windows))]
        {
            Ok(())
        }
    }

    fn list_credentials(&self, app: TargetApp) -> Vec<SystemTraceEntry> {
        #[cfg(windows)]
        {
            win_native::enumerate_generic_credential_targets()
                .into_iter()
                .filter(|name| credential_target_matches_app(app, name))
                .map(|name| SystemTraceEntry {
                    target: name.clone(),
                    label: format!("Windows 凭据：{name}"),
                    detail: "Windows 凭据管理器中的该客户端登录/加密凭据".into(),
                })
                .collect()
        }
        #[cfg(target_os = "macos")]
        {
            use std::process::{Command, Stdio};
            macos_credential_services(app)
                .iter()
                .filter(|(service, _)| {
                    Command::new("/usr/bin/security")
                        .args(["find-generic-password", "-s", service])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .is_ok_and(|s| s.success())
                })
                .map(|(service, desc)| SystemTraceEntry {
                    target: (*service).to_string(),
                    label: format!("Keychain：{service}"),
                    detail: (*desc).to_string(),
                })
                .collect()
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = app;
            Vec::new()
        }
    }

    fn delete_credential(&self, app: TargetApp, target: &str) -> Result<(), WorkbenchError> {
        if !credential_target_matches_app(app, target) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("拒绝删除白名单之外的凭据条目：{target}"),
            ));
        }
        #[cfg(windows)]
        {
            win_native::delete_generic_credential(target)
        }
        #[cfg(target_os = "macos")]
        {
            use std::process::{Command, Stdio};
            let status = Command::new("/usr/bin/security")
                .args(["delete-generic-password", "-s", target])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| WorkbenchError::new(ErrorCode::Permission, e.to_string()))?;
            if status.success() {
                Ok(())
            } else {
                Err(WorkbenchError::new(
                    ErrorCode::Permission,
                    format!("清理 macOS 钥匙串条目 {target} 失败"),
                ))
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            Ok(())
        }
    }

    fn list_msix_packages(&self, app: TargetApp) -> Vec<SystemTraceEntry> {
        #[cfg(windows)]
        {
            if matches!(app, TargetApp::Antigravity) {
                return Vec::new();
            }
            if let Some(all_full_names) = win_native::list_installed_msix_full_names() {
                let mut entries: Vec<SystemTraceEntry> = all_full_names
                    .into_iter()
                    .filter(|full_name| msix_package_matches_app(app, full_name))
                    .map(|full_name| SystemTraceEntry {
                        target: full_name.clone(),
                        label: format!("MSIX 商店包：{full_name}"),
                        detail: "通过 Windows Remove-AppxPackage 卸载微软商店版应用包".into(),
                    })
                    .collect();
                entries.sort_by(|a, b| a.target.cmp(&b.target));
                entries.dedup_by(|a, b| a.target.eq_ignore_ascii_case(&b.target));
                return entries;
            }

            use std::os::windows::process::CommandExt;
            use std::process::{Command, Stdio};
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let pattern = match app {
                TargetApp::Claude => "Claude",
                TargetApp::Codex => "OpenAI.Codex*",
                TargetApp::Antigravity => return Vec::new(),
            };
            let script = format!(
                "Get-AppxPackage -Name '{pattern}' -ErrorAction SilentlyContinue | ForEach-Object {{ $_.PackageFullName }}"
            );
            let Ok(output) = Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
            else {
                return Vec::new();
            };
            if !output.status.success() {
                return Vec::new();
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let mut entries = Vec::new();
            for line in stdout.lines() {
                let full_name = line.trim();
                if msix_package_matches_app(app, full_name) {
                    entries.push(SystemTraceEntry {
                        target: full_name.to_string(),
                        label: format!("MSIX 商店包：{full_name}"),
                        detail: "通过 Windows Remove-AppxPackage 卸载微软商店版应用包".into(),
                    });
                }
            }
            entries
        }
        #[cfg(not(windows))]
        {
            let _ = app;
            Vec::new()
        }
    }

    fn remove_msix_package(&self, app: TargetApp, full_name: &str) -> Result<(), WorkbenchError> {
        if !msix_package_matches_app(app, full_name) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("拒绝卸载非目标应用的 MSIX 包：{full_name}"),
            ));
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use std::process::{Command, Stdio};
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let script = format!("Remove-AppxPackage -Package '{full_name}' -ErrorAction Stop");
            let output = Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| {
                    WorkbenchError::precondition(format!("调用 Remove-AppxPackage 失败：{e}"))
                })?;
            if output.status.success() {
                Ok(())
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Err(WorkbenchError::precondition(format!(
                    "卸载 MSIX 包 {full_name} 未成功：{}",
                    if stderr.is_empty() {
                        "请先完全退出应用或在系统设置中卸载"
                    } else {
                        &stderr
                    }
                )))
            }
        }
        #[cfg(not(windows))]
        {
            Ok(())
        }
    }

    fn run_native_uninstaller(&self, path: &Path, args: &[&str]) -> Result<(), WorkbenchError> {
        use std::process::{Command, Stdio};
        if !path.is_file() || fs_guard::is_symlink_or_reparse(path).unwrap_or(true) {
            return Err(WorkbenchError::precondition(format!(
                "官方卸载程序不存在或为符号链接：{}",
                path.display()
            )));
        }
        let mut cmd = Command::new(path);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(parent) = path.parent() {
            cmd.current_dir(parent);
        }
        let status = cmd.status().map_err(|e| {
            WorkbenchError::precondition(format!("启动官方卸载程序 {} 失败：{e}", path.display()))
        })?;
        if status.success() {
            Ok(())
        } else {
            Err(WorkbenchError::precondition(format!(
                "官方卸载程序已退出（退出码 {:?}），请确认是否已完成卸载或被手动取消。",
                status.code()
            )))
        }
    }

    fn inspect_advisories(&self, app: TargetApp) -> Vec<String> {
        let mut advisories = Vec::new();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use std::process::{Command, Stdio};
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            if app == TargetApp::Claude {
                if let Ok(out) = Command::new("sc.exe")
                    .args(["query", "CoworkVMService"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                {
                    if out.status.success() {
                        let text = String::from_utf8_lossy(&out.stdout);
                        let running = text.contains("RUNNING");
                        advisories.push(format!(
                            "检测到 Windows 后台服务 CoworkVMService（{}）。彻底移除该系统服务需在管理员终端执行：Stop-Service CoworkVMService -Force; sc.exe delete CoworkVMService",
                            if running { "运行中" } else { "已注册" }
                        ));
                    }
                }
                if let Ok(out) = Command::new("schtasks.exe")
                    .args(["/Query", "/TN", "ClaudeStartup"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                {
                    if out.status.success() {
                        advisories.push(
                            "检测到 Windows 计划任务 ClaudeStartup：彻底移除可在终端执行 schtasks /Delete /TN ClaudeStartup /F。"
                                .into(),
                        );
                    }
                }
                if win_native::hklm_subkey_exists(r"SOFTWARE\Policies\Claude") {
                    advisories.push(
                        "检测到系统级策略键 HKLM\\SOFTWARE\\Policies\\Claude：本工具不改写 HKLM，如需清除请在管理员权限下手动核对。"
                            .into(),
                    );
                }
                if let Ok(local) = std::env::var("LOCALAPPDATA") {
                    let alias = Path::new(&local)
                        .join("Microsoft")
                        .join("WindowsApps")
                        .join("claude.exe");
                    if alias.exists() {
                        advisories.push(
                            "检测到 WindowsApps 应用执行别名 claude.exe：若卸载桌面版后终端 claude 命令仍被拦截，可在「系统设置 → 应用 → 高级应用设置 → 应用执行别名」中关闭 Claude 别名。".into(),
                        );
                    }
                }
            }
            if app == TargetApp::Codex {
                advisories.push(
                    "若卸载微软商店版 Codex 后其他 Electron 应用出现 GPU/沙箱异常退出，可检查 %LOCALAPPDATA%\\Programs 的安全权限是否遗留 CodexSandboxUsers 继承项。".into(),
                );
            }
        }
        #[cfg(not(windows))]
        {
            let _ = app;
        }
        match app {
            TargetApp::Claude => advisories.push(
                "清理边界说明：本工具仅清理本机客户端残留与白名单内的登录字段/凭据，完整保留本工具接口配置（org.cca-app-manager.*）；不会修改浏览器 claude.ai 站点数据、系统 TPM 硬件密钥（Claude-HwKey-*）、Windows WAM 账户或代理/网络配置，也不能解除服务端封禁。"
                    .into(),
            ),
            TargetApp::Codex | TargetApp::Antigravity => advisories.push(
                "清理边界说明：清理过程严格隔离本工具自身接口配置与凭据库（org.cca-app-manager.*），不会修改浏览器网页会话或第三方无关应用。"
                    .into(),
            ),
        }
        advisories
    }
}
