//! Read-only process guard detecting running Codex (including 26.915+ `ChatGPT.exe` scoped
//! to the target installation root), Claude (`Claude.exe` + `cowork-svc.exe`), and Antigravity
//! processes before mutating archives, executables, or running crash recovery.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

#[cfg(any(windows, test))]
mod codex_restart;
#[cfg(windows)]
pub use codex_restart::wait_for_codex_release;
#[cfg(any(target_os = "linux", test))]
mod linux;
mod ticket;
#[cfg(target_os = "linux")]
pub use linux::{review as review_linux_exit, review_cleanup as review_linux_cleanup};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
#[cfg(test)]
use ticket::linux_start_ticks;
use ticket::ProcessCloseTicket;

use serde::{Deserialize, Serialize};
use tx_engine::ProcessCaptureConfig;
#[cfg(not(target_os = "linux"))]
use tx_engine::{run_command_captured, ProcessCaptureOutput};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveProcessInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<PathBuf>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessCheckReport {
    pub app: String,
    pub running_processes: Vec<String>,
    pub blocking: bool,
    pub guidance: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloseAppProcessesReport {
    pub app: String,
    pub closed_processes: Vec<String>,
    pub remaining_processes: Vec<String>,
    pub already_stopped: bool,
    pub used_force: bool,
    pub guidance: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RunningProcessEntry {
    pid: u32,
    name: String,
    executable_path: Option<PathBuf>,
}

impl RunningProcessEntry {
    fn as_active(&self) -> ActiveProcessInfo {
        ActiveProcessInfo {
            name: self.name.clone(),
            executable_path: self.executable_path.clone(),
        }
    }
}

impl ProcessCheckReport {
    pub(crate) fn into_blocking_error(self) -> Option<crate::WorkbenchError> {
        if !self.blocking {
            return None;
        }
        // An enumeration failure also blocks mutation, but did not identify any running client.
        let code = if self.running_processes.is_empty() {
            crate::ErrorCode::Unknown
        } else {
            crate::ErrorCode::ProcessRunning
        };
        Some(crate::WorkbenchError::new(code, self.guidance))
    }
}

pub struct OperationProbe<'a> {
    normal: &'a dyn ProcessProbe,
    #[cfg(target_os = "linux")]
    reviewed: Option<linux::Reviewed>,
}

impl<'a> OperationProbe<'a> {
    pub fn new(
        normal: &'a dyn ProcessProbe,
        receipt: Option<&str>,
        connection: Option<&str>,
    ) -> Result<Self, crate::WorkbenchError> {
        #[cfg(target_os = "linux")]
        let reviewed = receipt.map(|id| linux::claim(id, connection)).transpose()?;
        #[cfg(not(target_os = "linux"))]
        let _ = connection;
        #[cfg(not(target_os = "linux"))]
        if receipt.is_some() {
            return Err(crate::WorkbenchError::precondition(
                "仅 Linux 支持进程人工确认。",
            ));
        }
        Ok(Self {
            normal,
            #[cfg(target_os = "linux")]
            reviewed,
        })
    }
    pub fn cleanup(
        normal: &'a dyn ProcessProbe,
        receipt: Option<&str>,
        app: &str,
        plan: &str,
    ) -> Result<Self, crate::WorkbenchError> {
        #[cfg(target_os = "linux")]
        {
            let reviewed = receipt
                .map(|id| linux::claim_cleanup(id, app, plan))
                .transpose()?;
            Ok(Self { normal, reviewed })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (app, plan);
            Self::new(normal, receipt, None)
        }
    }
    pub fn probe(&self) -> &dyn ProcessProbe {
        #[cfg(target_os = "linux")]
        if let Some(reviewed) = &self.reviewed {
            return reviewed;
        }
        self.normal
    }
}

/// Injectable process listing trait so `OperationCoordinator` tests can deterministically
/// simulate running vs stopped clients (by process name or full executable path) without
/// launching real host processes.
pub trait ProcessProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String>;

    fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
        Ok(self
            .list_active_process_names()?
            .into_iter()
            .map(|name| ActiveProcessInfo {
                name,
                executable_path: None,
            })
            .collect())
    }

    fn list_for_operation(
        &self,
        _app: &str,
        _root: Option<&Path>,
    ) -> Result<Vec<ActiveProcessInfo>, String> {
        self.list_active_processes()
    }

    /// Only live system probes can confirm a transient exit. Snapshots stay immutable.
    fn can_refresh_processes(&self) -> bool {
        false
    }

    /// Connection profiles are shared with CLI hosts, including npm-installed clients.
    fn list_connection_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
        self.list_active_processes()
    }

    /// Optional hint reporting whether any matched process currently owns a visible top-level
    /// window (`Some(false)` means all matched processes are background/windowless, e.g. tray
    /// residents, services, or orphaned sidecar runtimes).
    fn has_visible_window_for_target(
        &self,
        _app: &str,
        _install_root: Option<&Path>,
        _target_exe_path: Option<&Path>,
    ) -> Option<bool> {
        None
    }

    /// Explicitly close running target processes matching `(app, install_roots, target_exe_paths)`.
    /// Non-system test probes default to a safe read-only check so tests never terminate host
    /// processes; `SystemProcessProbe` implements real OS two-stage shutdown.
    fn close_matching_processes(
        &self,
        app: &str,
        install_roots: &[PathBuf],
        target_exe_paths: &[PathBuf],
    ) -> Result<CloseAppProcessesReport, crate::WorkbenchError> {
        let active = self.list_active_processes().map_err(|err| {
            crate::WorkbenchError::unknown(format!("无法检查目标进程状态：{err}"))
        })?;
        let report =
            evaluate_running_processes_for_targets(app, install_roots, target_exe_paths, &active);
        if !report.blocking {
            return Ok(CloseAppProcessesReport {
                app: app.to_string(),
                closed_processes: vec![],
                remaining_processes: vec![],
                already_stopped: true,
                used_force: false,
                guidance: "目标应用当前未在运行。".into(),
            });
        }
        Err(crate::WorkbenchError::new(
            crate::ErrorCode::ProcessRunning,
            report.guidance,
        ))
    }
}

pub struct SystemProcessProbe;

impl ProcessProbe for SystemProcessProbe {
    fn can_refresh_processes(&self) -> bool {
        cfg!(any(windows, target_os = "linux"))
    }

    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        list_system_process_names()
    }

    fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
        list_system_processes_with_paths()
    }

    fn list_connection_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
        let mut active = self.list_active_processes()?;
        connection_cli::include_hosted_clients(&mut active)?;
        Ok(active)
    }

    fn close_matching_processes(
        &self,
        app: &str,
        install_roots: &[PathBuf],
        target_exe_paths: &[PathBuf],
    ) -> Result<CloseAppProcessesReport, crate::WorkbenchError> {
        close_system_processes_for_targets(app, install_roots, target_exe_paths)
    }

    fn has_visible_window_for_target(
        &self,
        app: &str,
        install_root: Option<&Path>,
        target_exe_path: Option<&Path>,
    ) -> Option<bool> {
        #[cfg(target_os = "windows")]
        {
            let entries = enumerate_windows_process_entries_win32().ok()?;
            let roots: Vec<PathBuf> = install_root.map(Path::to_path_buf).into_iter().collect();
            let exes: Vec<PathBuf> = target_exe_path.map(Path::to_path_buf).into_iter().collect();
            let matched =
                matching_target_process_entries(app, &roots, &exes, &entries, std::process::id());
            if matched.is_empty() {
                return None;
            }
            let pids: HashSet<u32> = matched.iter().map(|e| e.pid).collect();
            Some(win32_close::has_visible_window_for_pids(&pids))
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (app, install_root, target_exe_path);
            None
        }
    }
}

mod connection_cli;

pub fn expected_process_names(app: &str) -> &'static [&'static str] {
    crate::client_adapter::ClientAdapter::find(app).map_or(&[], |adapter| adapter.process_names)
}

pub fn parse_windows_tasklist_csv(stdout: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('"') {
            continue;
        }
        if let Some(end_quote) = trimmed[1..].find('"') {
            let name = trimmed[1..1 + end_quote].trim();
            if !name.is_empty() {
                names.push(name.to_string());
            }
        }
    }
    names
}

fn canonicalize_existing_ancestor(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path;
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            missing.push(name.to_os_string());
        } else {
            break;
        }
        if let Ok(mut canon) = parent.canonicalize() {
            for part in missing.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cursor = parent;
    }
    path.to_path_buf()
}

// Windows package names are also parsed from imported inventory on Unix.
// Never apply Windows separator rules to a native Unix process image.
fn windows_image_cmp(path: &Path) -> String {
    let resolved = canonicalize_existing_ancestor(path);
    let raw = resolved.to_string_lossy().replace('\\', "/");
    raw.strip_prefix("//?/")
        .unwrap_or(&raw)
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn normalize_path_cmp(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(windows_image_cmp(path))
    }
    #[cfg(not(windows))]
    {
        canonicalize_existing_ancestor(path)
    }
}

fn path_is_inside_or_equal(candidate: &Path, root: &Path) -> bool {
    !root.as_os_str().is_empty() && candidate.starts_with(root)
}

fn target_uses_alternate_gui(
    name: &str,
    install_root: Option<&Path>,
    target_exe_path: Option<&Path>,
) -> bool {
    if let Some(exe) = target_exe_path {
        if exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
        {
            return true;
        }
    }
    if let Some(root) = install_root {
        if root.join(name).is_file() || root.join("app").join(name).is_file() {
            return true;
        }
    }
    false
}

#[cfg(any(target_os = "macos", test))]
fn macos_codex_chatgpt_process(process: &ActiveProcessInfo, install_root: Option<&Path>) -> bool {
    const EXECUTABLE: &str = "Contents/MacOS/ChatGPT";
    if !process.name.eq_ignore_ascii_case("ChatGPT") {
        return false;
    }
    match process.executable_path.as_deref() {
        Some(path) => {
            path.ends_with(EXECUTABLE)
                && path
                    .ancestors()
                    .nth(3)
                    .is_some_and(adapter_codex::has_macos_codex_bundle_id)
        }
        None => install_root.is_some_and(|root| {
            root.join(EXECUTABLE).is_file() && adapter_codex::has_macos_codex_bundle_id(root)
        }),
    }
}

pub fn evaluate_running_processes(app: &str, active_names: &[String]) -> ProcessCheckReport {
    let active: Vec<ActiveProcessInfo> = active_names
        .iter()
        .map(|name| ActiveProcessInfo {
            name: name.clone(),
            executable_path: None,
        })
        .collect();
    evaluate_running_processes_for_target(app, None, None, &active)
}

/// Evaluate running processes scoped to `(app, install_root, target_exe_path)`:
/// - Matches any process executing directly inside `install_root` (catching `app/ChatGPT.exe`,
///   `Codex.exe`, bundled `codex.exe`, and Electron helper processes belonging to THIS copy).
/// - For Codex's `ChatGPT.exe` GUI: when the process's full path is known, blocks ONLY if it
///   belongs to `install_root` / `target_exe_path` (never falsely blocking standalone ChatGPT
///   Desktop running from a different folder). When the path is unavailable (e.g. elevated
///   process or name-only probe), blocks conservatively whenever this installation uses `ChatGPT.exe`.
pub fn evaluate_running_processes_for_target(
    app: &str,
    install_root: Option<&Path>,
    target_exe_path: Option<&Path>,
    active: &[ActiveProcessInfo],
) -> ProcessCheckReport {
    let targets = expected_process_names(app);
    let mut running: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, label: String| {
        if !list
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&label))
        {
            list.push(label);
        }
    };

    // 1. Standard app process name checks.
    for target in targets {
        if active.iter().any(|p| {
            p.name.eq_ignore_ascii_case(target)
                && (p.executable_path.is_none()
                    || (install_root.is_none() && target_exe_path.is_none()))
        }) {
            push_unique(&mut running, (*target).to_string());
        }
    }

    // 2. Target-root executable path matching (covers `ChatGPT.exe` GUI + bundled CLI/helpers
    //    belonging specifically to `install_root` without colliding with unrelated apps).
    let root = install_root.map(normalize_path_cmp);
    let target_exe = target_exe_path.map(normalize_path_cmp);
    if root.is_some() || target_exe.is_some() {
        for process in active {
            if let Some(exe) = &process.executable_path {
                let exe = normalize_path_cmp(exe);
                if root
                    .as_deref()
                    .is_some_and(|root| path_is_inside_or_equal(&exe, root))
                    || target_exe.as_deref() == Some(exe.as_path())
                {
                    push_unique(&mut running, process.name.clone());
                }
            }
        }
    }

    // 3. Codex 26.915+ `ChatGPT.exe` conservative fallback when a process's path cannot be queried
    //    (e.g. elevated process or name-only probe) and this installation actually uses `ChatGPT.exe`.
    if let Some(gui) = crate::client_adapter::ClientAdapter::find(app)
        .and_then(|adapter| adapter.alternate_gui)
        .filter(|name| target_uses_alternate_gui(name, install_root, target_exe_path))
    {
        for proc_info in active {
            if proc_info.name.eq_ignore_ascii_case(gui) && proc_info.executable_path.is_none() {
                push_unique(&mut running, gui.to_string());
            }
        }
    }

    // The renamed macOS bundle and ChatGPT Classic use the same executable name.
    #[cfg(any(target_os = "macos", test))]
    if app == "codex" {
        for process in active.iter().filter(|process| {
            (process.executable_path.is_none()
                || (install_root.is_none() && target_exe_path.is_none()))
                && macos_codex_chatgpt_process(process, install_root)
        }) {
            push_unique(&mut running, process.name.clone());
        }
    }

    let blocking = targets.is_empty() || !running.is_empty();
    let guidance = if targets.is_empty() {
        "未知目标应用，无法确认进程状态。".into()
    } else if blocking {
        format!(
            "检测到目标进程正在运行（{}），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
            running.join("、")
        )
    } else {
        "未检测到冲突进程，可安全执行文件操作。".into()
    };

    ProcessCheckReport {
        app: app.to_string(),
        running_processes: running,
        blocking,
        guidance,
    }
}

pub fn evaluate_running_processes_for_targets(
    app: &str,
    install_roots: &[PathBuf],
    target_exe_paths: &[PathBuf],
    active: &[ActiveProcessInfo],
) -> ProcessCheckReport {
    if install_roots.is_empty() && target_exe_paths.is_empty() {
        return evaluate_running_processes_for_target(app, None, None, active);
    }

    let targets = expected_process_names(app);
    let mut running: Vec<String> = Vec::new();
    let mut push_unique = |label: String| {
        if !running
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&label))
        {
            running.push(label);
        }
    };

    let count = install_roots.len().max(target_exe_paths.len());
    for idx in 0..count {
        let root = install_roots.get(idx).map(PathBuf::as_path);
        let exe = target_exe_paths.get(idx).map(PathBuf::as_path);
        let report = evaluate_running_processes_for_target(app, root, exe, active);
        for name in report.running_processes {
            push_unique(name);
        }
    }

    let blocking = targets.is_empty() || !running.is_empty();
    let guidance = if targets.is_empty() {
        "未知目标应用，无法确认进程状态。".into()
    } else if blocking {
        format!(
            "检测到目标进程正在运行（{}），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
            running.join("、")
        )
    } else {
        "未检测到冲突进程，可安全执行文件操作。".into()
    };

    ProcessCheckReport {
        app: app.to_string(),
        running_processes: running,
        blocking,
        guidance,
    }
}

fn is_codex_packaged_service_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("codex-windows-sandbox-service.exe")
        || name.eq_ignore_ascii_case("CodexSandboxService.exe")
}

fn windowsapps_package_dir_name(exe: &Path) -> Option<String> {
    let norm = windows_image_cmp(exe);
    let segments: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    for pair in segments.windows(2) {
        if pair[0] == "windowsapps" && segments.last() != Some(&pair[1]) {
            return Some(pair[1].to_string());
        }
    }
    None
}

/// Positively identify an executable residing inside the official WindowsApps Store/MSIX
/// package directory of `app` (`OpenAI.Codex_*` or `Claude_*`), excluding auxiliary runtime
/// packages and unrelated apps.
pub fn is_windowsapps_store_client_process(app: &str, exe: &Path) -> bool {
    let Some(pkg_dir) = windowsapps_package_dir_name(exe) else {
        return false;
    };
    if app.eq_ignore_ascii_case("codex") {
        pkg_dir.starts_with("openai.codex_") && !pkg_dir.starts_with("openai.codexprimaryruntime")
    } else if app.eq_ignore_ascii_case("claude") {
        pkg_dir.starts_with("claude_")
    } else {
        false
    }
}

/// Identify Windows Store / MSIX packaged LocalSystem services (such as Claude's
/// `CoworkVMService` -> `WindowsApps\Claude_*\app\resources\cowork-svc.exe` and Codex's
/// `CodexSandboxService` -> `WindowsApps\OpenAI.Codex_*\...\codex-windows-sandbox-service.exe`)
/// that run automatically under `LocalSystem`, cannot be terminated by a standard user, and are
/// managed directly by the official MSIX installer / do not lock unrelated portable copies.
pub fn is_windowsapps_packaged_service_process(app: &str, process: &ActiveProcessInfo) -> bool {
    let matches_service = (app.eq_ignore_ascii_case("claude")
        && process.name.eq_ignore_ascii_case("cowork-svc.exe"))
        || (app.eq_ignore_ascii_case("codex") && is_codex_packaged_service_name(&process.name));
    if !matches_service {
        return false;
    }
    process.executable_path.as_deref().is_some_and(|exe| {
        let norm = windows_image_cmp(exe);
        norm.contains("/windowsapps/")
    })
}

#[cfg(any(target_os = "windows", test))]
fn parse_service_image_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let extracted = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next()?.trim()
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        trimmed[..idx + 4].trim()
    } else {
        trimmed.split_whitespace().next()?
    };
    (!extracted.is_empty()).then(|| PathBuf::from(extracted))
}

#[cfg(target_os = "windows")]
fn query_windows_service_image_path(service_name: &str) -> Option<PathBuf> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    const HKEY_LOCAL_MACHINE: isize = -2147483646; // 0x80000002
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const RRF_RT_REG_EXPAND_SZ: u32 = 0x0000_0004;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            lp_sub_key: *const u16,
            lp_value: *const u16,
            dw_flags: u32,
            pdw_type: *mut u32,
            pv_data: *mut u8,
            pcb_data: *mut u32,
        ) -> i32;
    }

    let subkey: Vec<u16> = OsStr::new(&format!(
        "SYSTEM\\CurrentControlSet\\Services\\{service_name}"
    ))
    .encode_wide()
    .chain(Some(0))
    .collect();
    let value: Vec<u16> = OsStr::new("ImagePath")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut buf = vec![0u16; 1024];
    let mut byte_len = (buf.len() * 2) as u32;
    // SAFETY: Standard read-only Win32 registry query into a stack-owned UTF-16 buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut u8,
            &mut byte_len,
        )
    };
    if status != 0 || byte_len < 2 {
        return None;
    }
    let wide_len = (byte_len as usize / 2).min(buf.len());
    let raw = std::ffi::OsString::from_wide(&buf[..wide_len])
        .to_string_lossy()
        .trim_end_matches('\0')
        .trim()
        .to_string();
    parse_service_image_path(&raw)
}

fn is_protected_system_pid(pid: u32, current_pid: u32) -> bool {
    if pid == 0 || pid == current_pid {
        return true;
    }
    #[cfg(target_os = "windows")]
    if pid == 4 {
        return true;
    }
    #[cfg(not(target_os = "windows"))]
    if pid == 1 {
        return true;
    }
    false
}

/// Match processes that can be positively identified as belonging to `(app, install_roots,
/// target_exe_paths)` for explicit user-confirmed shutdown.
///
/// Safety invariants:
/// - Never matches PID 0, system PID (4 on Windows / 1 on Unix), or `current_pid`.
/// - Never blindly terminates an unknown-path `alternate_gui` (e.g. standalone `ChatGPT.exe`
///   when its full path cannot be queried).
fn matching_target_process_entries(
    app: &str,
    install_roots: &[PathBuf],
    target_exe_paths: &[PathBuf],
    entries: &[RunningProcessEntry],
    current_pid: u32,
) -> Vec<RunningProcessEntry> {
    let targets = expected_process_names(app);
    if targets.is_empty() {
        return Vec::new();
    }

    let roots: Vec<PathBuf> = install_roots
        .iter()
        .map(|p| normalize_path_cmp(p))
        .collect();
    let target_exes: Vec<PathBuf> = target_exe_paths
        .iter()
        .map(|p| normalize_path_cmp(p))
        .collect();

    let mut matched = Vec::new();
    let mut seen_pids = HashSet::new();
    for entry in entries {
        if is_protected_system_pid(entry.pid, current_pid)
            || seen_pids.contains(&entry.pid)
            || is_windowsapps_packaged_service_process(app, &entry.as_active())
        {
            continue;
        }
        // A name can justify a warning, never a request to terminate an unrelated process.
        let by_path = entry.executable_path.as_deref().is_some_and(|exe| {
            let norm = normalize_path_cmp(exe);
            roots
                .iter()
                .any(|root| path_is_inside_or_equal(&norm, root))
                || target_exes.iter().any(|target| target == &norm)
        });
        #[cfg(any(target_os = "macos", test))]
        let by_macos_bundle = app == "codex"
            && entry.executable_path.is_some()
            && macos_codex_chatgpt_process(&entry.as_active(), None);
        #[cfg(not(any(target_os = "macos", test)))]
        let by_macos_bundle = false;
        let by_windows_store = entry
            .executable_path
            .as_deref()
            .is_some_and(|exe| is_windowsapps_store_client_process(app, exe));

        if by_path
            || (roots.is_empty() && target_exes.is_empty() && (by_macos_bundle || by_windows_store))
        {
            seen_pids.insert(entry.pid);
            matched.push(entry.clone());
        }
    }
    matched
}

fn close_scope(roots: &[PathBuf]) -> Result<&Path, crate::WorkbenchError> {
    let [root] = roots else {
        return Err(crate::WorkbenchError::precondition(
            "请先选择一个要关闭的客户端安装目录。",
        ));
    };
    if !root.is_absolute() || root.parent().is_none() {
        return Err(crate::WorkbenchError::precondition(
            "无法核实要关闭的客户端安装目录。",
        ));
    }
    tx_engine::checked_path(root)?;
    Ok(root)
}

fn issue_close_tickets(root: &Path, entries: &[RunningProcessEntry]) -> Vec<ProcessCloseTicket> {
    entries
        .iter()
        .filter_map(|entry| ProcessCloseTicket::issue(root, entry))
        .collect()
}

#[cfg(any(windows, test))]
fn protected_images(root: &Path, target_exes: &[PathBuf], name: &str) -> Vec<PathBuf> {
    let mut expected = target_exes.to_vec();
    if Path::new(name).file_name() == Some(name.as_ref()) {
        for dir in [root.to_owned(), root.join("app")] {
            expected.extend([
                dir.join(name),
                dir.join("resources").join(name),
                dir.join("resources/bin").join(name),
            ]);
        }
    }
    let mut seen = HashSet::new();
    expected
        .into_iter()
        .filter_map(|path| {
            if !path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
                || !path.is_file()
            {
                return None;
            }
            let image = tx_engine::checked_path(&path).ok()?;
            let key = normalize_path_cmp(&image);
            (path_is_inside_or_equal(&key, &normalize_path_cmp(root)) && seen.insert(key))
                .then_some(image)
        })
        .collect()
}

#[cfg(any(windows, test))]
fn record_elevated_exits(
    names: &mut Vec<String>,
    requested: &[(u32, String)],
    after: &[RunningProcessEntry],
) {
    for (pid, name) in requested {
        if after.iter().all(|entry| entry.pid != *pid)
            && !names.iter().any(|known| known.eq_ignore_ascii_case(name))
        {
            names.push(name.clone());
        }
    }
}

fn collect_unique_names(entries: &[RunningProcessEntry]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for entry in entries {
        if !names
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&entry.name))
        {
            names.push(entry.name.clone());
        }
    }
    names
}

#[cfg(any(not(any(windows, target_os = "linux")), test))]
fn parse_unix_ps_pid_comm(stdout: &str) -> Vec<RunningProcessEntry> {
    stdout
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let (pid_str, comm_raw) = trimmed.split_once(|c: char| c.is_ascii_whitespace())?;
            let pid = pid_str.parse::<u32>().ok()?;
            let comm = comm_raw.trim();
            if comm.is_empty() {
                return None;
            }
            let name = comm.rsplit('/').next().unwrap_or(comm).to_string();
            let executable_path = comm.starts_with('/').then(|| PathBuf::from(comm));
            Some(RunningProcessEntry {
                pid,
                name,
                executable_path,
            })
        })
        .collect()
}

fn process_list_capture_config() -> ProcessCaptureConfig {
    ProcessCaptureConfig::default()
        .with_total_timeout(Duration::from_secs(15))
        .with_max_bytes(4 * 1024 * 1024, 256 * 1024)
}

#[cfg(target_os = "windows")]
fn list_system_processes_with_paths() -> Result<Vec<ActiveProcessInfo>, String> {
    // A name-only fallback can both blame another installation and miss a
    // bundled helper. Fail the check instead of presenting either as fact.
    Ok(enumerate_windows_process_entries_win32()?
        .into_iter()
        .map(|entry| entry.as_active())
        .collect())
}

#[cfg(target_os = "windows")]
fn enumerate_windows_process_entries_win32() -> Result<Vec<RunningProcessEntry>, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const INVALID_HANDLE_VALUE: isize = -1;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> isize;
        fn Process32FirstW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn GetExitCodeProcess(h_process: isize, lp_exit_code: *mut u32) -> i32;
        fn GetLastError() -> u32;
        fn QueryFullProcessImageNameW(
            h_process: isize,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
    }

    // SAFETY: Standard Win32 Toolhelp32 snapshot & limited-info query handles, always closed.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot == 0 {
        return Err("CreateToolhelp32Snapshot 调用失败".into());
    }

    let mut entry = ProcessEntry32W {
        dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
        cnt_usage: 0,
        th32_process_id: 0,
        th32_default_heap_id: 0,
        th32_module_id: 0,
        cnt_threads: 0,
        th32_parent_process_id: 0,
        pc_pri_class_base: 0,
        dw_flags: 0,
        sz_exe_file: [0u16; 260],
    };

    let mut out = Vec::new();
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
    while ok != 0 {
        let name_len = entry
            .sz_exe_file
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.sz_exe_file.len());
        let name = OsString::from_wide(&entry.sz_exe_file[..name_len])
            .to_string_lossy()
            .into_owned();

        // A Toolhelp snapshot predates the image query. Never turn a PID
        // that disappeared during enumeration into a name-only blocker.
        const STILL_ACTIVE: u32 = 259;
        const ERROR_INVALID_PARAMETER: u32 = 87;
        let mut gone = false;
        let mut executable_path = if entry.th32_process_id != 0 {
            let proc_handle =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32_process_id) };
            if proc_handle != 0 {
                let mut buf = vec![0u16; 1024];
                let mut size = buf.len() as u32;
                let queried = unsafe {
                    QueryFullProcessImageNameW(proc_handle, 0, buf.as_mut_ptr(), &mut size)
                };
                let mut exit_code = STILL_ACTIVE;
                gone = unsafe { GetExitCodeProcess(proc_handle, &mut exit_code) } != 0
                    && exit_code != STILL_ACTIVE;
                unsafe { CloseHandle(proc_handle) };
                if queried != 0 && size > 0 {
                    buf.truncate(size as usize);
                    Some(PathBuf::from(OsString::from_wide(&buf)))
                } else {
                    None
                }
            } else {
                gone = unsafe { GetLastError() } == ERROR_INVALID_PARAMETER;
                None
            }
        } else {
            None
        };

        // Packaged `LocalSystem` services (`CoworkVMService` / `CodexSandboxService`) run from
        // `WindowsApps`, so non-elevated `OpenProcess` gets `ACCESS_DENIED` (`executable_path == None`).
        // Resolve their world-readable SCM `ImagePath` so portable operations and MSIX deployment
        // never confuse a Store packaged service with a user desktop process.
        if executable_path.is_none() && name.eq_ignore_ascii_case("cowork-svc.exe") {
            if let Some(svc_path) = query_windows_service_image_path("CoworkVMService") {
                if svc_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("cowork-svc.exe"))
                {
                    executable_path = Some(svc_path);
                }
            }
        } else if executable_path.is_none() && is_codex_packaged_service_name(&name) {
            if let Some(svc_path) =
                query_windows_service_image_path("CodexSandboxService.OpenAI.Codex")
                    .or_else(|| query_windows_service_image_path("CodexSandboxService"))
            {
                if svc_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(is_codex_packaged_service_name)
                {
                    executable_path = Some(svc_path);
                }
            }
        }

        if !gone && !name.is_empty() {
            out.push(RunningProcessEntry {
                pid: entry.th32_process_id,
                name,
                executable_path,
            });
        }
        ok = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    // Never treat an interrupted walk as proof that all targets have exited.
    let error = unsafe { GetLastError() };
    unsafe { CloseHandle(snapshot) };
    const ERROR_NO_MORE_FILES: u32 = 18;
    if error != ERROR_NO_MORE_FILES || out.is_empty() {
        return Err(format!("进程列表不完整（系统错误 {error}），请稍后重试。"));
    }
    Ok(out)
}

#[cfg(target_os = "windows")]
mod win32_close {
    use std::collections::HashSet;

    const WM_CLOSE: u32 = 0x0010;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_OBJECT_0: u32 = 0x0000_0000;
    const ERROR_ACCESS_DENIED: u32 = 5;

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(isize, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn GetWindowThreadProcessId(h_wnd: isize, lpdw_process_id: *mut u32) -> u32;
        fn IsWindowVisible(h_wnd: isize) -> i32;
        fn PostMessageW(h_wnd: isize, msg: u32, w_param: usize, l_param: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn TerminateProcess(h_process: isize, u_exit_code: u32) -> i32;
        fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: isize) -> i32;
        fn GetLastError() -> u32;
    }

    struct EnumContext<'a> {
        tickets: &'a [super::ProcessCloseTicket],
        posted: usize,
    }

    unsafe extern "system" fn enum_window_cb(hwnd: isize, l_param: isize) -> i32 {
        let ctx = &mut *(l_param as *mut EnumContext<'_>);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let Some(ticket) = ctx.tickets.iter().find(|t| t.process.pid == pid) else {
            return 1;
        };
        // Revalidate at delivery, after any elevated-process enumeration.
        // Hold the handle until the post so the PID cannot be recycled.
        let handle = OpenProcess(0x1000, 0, pid);
        if handle == 0 {
            return 1;
        }
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, &mut owner);
        if owner == pid
            && super::ticket::handle_time(handle) == Some(ticket.started)
            && IsWindowVisible(hwnd) != 0
            && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0
        {
            ctx.posted += 1;
        }
        CloseHandle(handle);
        1
    }

    struct VisibleCheckContext<'a> {
        pids: &'a HashSet<u32>,
        found: bool,
    }

    unsafe extern "system" fn enum_visible_cb(hwnd: isize, l_param: isize) -> i32 {
        let ctx = &mut *(l_param as *mut VisibleCheckContext<'_>);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 && ctx.pids.contains(&pid) && IsWindowVisible(hwnd) != 0 {
            ctx.found = true;
            return 0;
        }
        1
    }

    pub(super) fn has_visible_window_for_pids(pids: &HashSet<u32>) -> bool {
        if pids.is_empty() {
            return false;
        }
        let mut ctx = VisibleCheckContext { pids, found: false };
        // SAFETY: `ctx` lives for the entire synchronous `EnumWindows` traversal on this thread.
        unsafe {
            EnumWindows(
                enum_visible_cb,
                (&mut ctx as *mut VisibleCheckContext<'_>) as isize,
            );
        }
        ctx.found
    }

    pub(super) fn post_wm_close_to_pids(tickets: &[super::ProcessCloseTicket]) -> usize {
        if tickets.is_empty() {
            return 0;
        }
        let mut ctx = EnumContext { tickets, posted: 0 };
        // SAFETY: `ctx` lives for the entire synchronous `EnumWindows` traversal on this thread.
        unsafe {
            EnumWindows(enum_window_cb, (&mut ctx as *mut EnumContext<'_>) as isize);
        }
        ctx.posted
    }

    pub(super) fn terminate_pids(pids: &[(u32, u64)]) -> HashSet<u32> {
        let mut access_denied = HashSet::new();
        for &(pid, started) in pids {
            // SAFETY: Standard Win32 process handle lifecycle; closed before returning.
            let handle = unsafe { OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE | 0x1000, 0, pid) };
            if handle == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_ACCESS_DENIED {
                    access_denied.insert(pid);
                }
                continue;
            }
            // Compare creation FILETIME on the very handle used to terminate.
            if super::ticket::handle_time(handle) != Some(started) {
                unsafe { CloseHandle(handle) };
                continue;
            }
            let terminated = unsafe { TerminateProcess(handle, 1) };
            if terminated == 0 {
                let err = unsafe { GetLastError() };
                let exited = unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0;
                if !exited && err == ERROR_ACCESS_DENIED {
                    access_denied.insert(pid);
                }
            } else {
                unsafe {
                    WaitForSingleObject(handle, 500);
                }
            }
            unsafe {
                CloseHandle(handle);
            }
        }
        access_denied
    }

    pub(super) fn is_current_process_elevated() -> bool {
        crate::store_upgrade::win32_appx::inspect_current_process_token().is_elevated
    }

    pub(super) fn terminate_pids_elevated(targets: &[(u32, std::path::PathBuf, u64)]) -> bool {
        use crate::store_upgrade::{
            resolve_powershell_exe,
            win32_appx::{run_elevated_powershell, ElevatedRunOutcome},
        };

        let Some(encoded) = super::build_elevated_stop_process_encoded_command(targets) else {
            return false;
        };
        let ps_exe = resolve_powershell_exe();
        matches!(
            run_elevated_powershell(&ps_exe, &encoded, 30_000),
            ElevatedRunOutcome::Completed(0)
        )
    }
}

#[cfg(any(target_os = "windows", test))]
fn build_elevated_stop_process_encoded_command(targets: &[(u32, PathBuf, u64)]) -> Option<String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    if targets.is_empty() {
        return None;
    }
    let mut statements = Vec::with_capacity(targets.len());
    for (pid, path, started) in targets {
        if *pid == 0 || *pid == 4 || *started == 0 {
            return None;
        }
        let raw = path.to_string_lossy();
        let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        if clean.is_empty() || clean.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
            return None;
        }
        let mut escaped = String::with_capacity(clean.len());
        for ch in clean.chars() {
            if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                escaped.push(ch);
            }
            escaped.push(ch);
        }
        statements.push(format!(
            "$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue; \
             if ($p) {{ try {{ $held = $p.Handle; \
               if ($held -and $p.Path -and ($p.Path -ieq '{escaped}') -and \
                   ($p.StartTime.ToUniversalTime().ToFileTimeUtc() -eq {started})) {{ \
                 Stop-Process -Id {pid} -Force -ErrorAction Stop \
               }} \
             }} finally {{ $p.Dispose() }} }}"
        ));
    }
    let script = statements.join("; ");
    let utf16le: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    Some(STANDARD.encode(utf16le))
}

#[cfg(any(target_os = "windows", test))]
fn denied_survivors(
    attempted: &[RunningProcessEntry],
    denied: &HashSet<u32>,
    remaining: &[RunningProcessEntry],
) -> Vec<String> {
    let survivors: Vec<_> = remaining
        .iter()
        .filter(|entry| denied.contains(&entry.pid) && attempted.contains(entry))
        .cloned()
        .collect();
    survivors
        .iter()
        .map(|entry| format!("{} (PID {})", entry.name, entry.pid))
        .collect()
}

// A process can disappear between taking a snapshot and looking up its image.
// After a positive sample, require two clean reads, including at the deadline.
fn wait_for_clear<T, E>(
    mut last: T,
    mut snapshot: impl FnMut() -> Result<T, E>,
    blocking: impl Fn(&T) -> bool,
    polls: usize,
    mut pause: impl FnMut(),
) -> Result<T, E> {
    for _ in 0..polls {
        let clear = !blocking(&last);
        pause();
        last = snapshot()?;
        if clear && !blocking(&last) {
            return Ok(last);
        }
    }
    if !blocking(&last) {
        pause();
        last = snapshot()?;
    }
    Ok(last)
}

#[cfg(any(target_os = "windows", test))]
fn settle_after_close<E>(
    mut snapshot: impl FnMut() -> Result<(Vec<RunningProcessEntry>, ProcessCheckReport), E>,
    pause: impl FnMut(),
) -> Result<(Vec<RunningProcessEntry>, ProcessCheckReport), E> {
    wait_for_clear(
        snapshot()?,
        snapshot,
        |(_, report)| report.blocking,
        40,
        pause,
    )
}

#[cfg(target_os = "windows")]
fn close_system_processes_for_targets(
    app: &str,
    install_roots: &[PathBuf],
    target_exe_paths: &[PathBuf],
) -> Result<CloseAppProcessesReport, crate::WorkbenchError> {
    let root = close_scope(install_roots)?;
    let current_pid = std::process::id();
    let list_entries = || {
        enumerate_windows_process_entries_win32()
            .map_err(|err| crate::WorkbenchError::unknown(format!("无法枚举系统进程：{err}")))
    };

    let initial_entries = list_entries()?;
    let initial_matched = matching_target_process_entries(
        app,
        install_roots,
        target_exe_paths,
        &initial_entries,
        current_pid,
    );

    let check_entries = |entries: &[RunningProcessEntry]| {
        let active: Vec<ActiveProcessInfo> = entries
            .iter()
            .map(RunningProcessEntry::as_active)
            .filter(|p| !is_windowsapps_packaged_service_process(app, p))
            .collect();
        evaluate_running_processes_for_targets(app, install_roots, target_exe_paths, &active)
    };
    if initial_matched.is_empty() && !check_entries(&initial_entries).blocking {
        return Ok(CloseAppProcessesReport {
            app: app.to_string(),
            closed_processes: vec![],
            remaining_processes: vec![],
            already_stopped: true,
            used_force: false,
            guidance: "目标应用当前未在运行。".into(),
        });
    }

    let mut closed_names = collect_unique_names(&initial_matched);
    let mut tickets = issue_close_tickets(root, &initial_matched);
    let fresh = list_entries()?;
    tickets.retain(|ticket| fresh.iter().any(|entry| ticket.valid(entry)));
    let initial_pids: HashSet<u32> = tickets.iter().map(|t| t.process.pid).collect();
    // Unknown images do not enter either non-elevated close stage. Only
    // consider names for which this particular installation supplies a real image.
    let mut protected = Vec::new();
    for entry in &initial_entries {
        if entry.executable_path.is_some()
            || is_protected_system_pid(entry.pid, current_pid)
            || !check_entries(std::slice::from_ref(entry)).blocking
        {
            continue;
        }
        let Some(started) = ticket::protected_creation_time(entry.pid) else {
            continue;
        };
        for image in protected_images(root, target_exe_paths, &entry.name) {
            if is_windowsapps_packaged_service_process(
                app,
                &ActiveProcessInfo {
                    name: entry.name.clone(),
                    executable_path: Some(image.clone()),
                },
            ) {
                continue;
            }
            protected.push((entry.pid, image, started, entry.name.clone()));
        }
    }

    // Stage 1: Request graceful close on any visible top-level windows belonging to matched PIDs.
    if !initial_pids.is_empty() && win32_close::post_wm_close_to_pids(&tickets) > 0 {
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(150));
            let now = list_entries()?;
            let remaining = matching_target_process_entries(
                app,
                install_roots,
                target_exe_paths,
                &now,
                current_pid,
            );
            if remaining.is_empty() {
                break;
            }
        }
    }

    // Stage 2: Force-terminate remaining matched processes (e.g. tray-resident, service, or
    // headless orphan sidecar processes that do not close on WM_CLOSE).
    let mut used_force = false;
    let mut denied = HashSet::new();
    let mut attempted = Vec::new();
    for _round in 0..2 {
        if initial_pids.is_empty() {
            break;
        }
        let now = list_entries()?;
        let mut remaining = matching_target_process_entries(
            app,
            install_roots,
            target_exe_paths,
            &now,
            current_pid,
        );
        remaining.retain(|entry| tickets.iter().any(|ticket| ticket.valid(entry)));
        if remaining.is_empty() {
            break;
        }
        used_force = true;
        for name in collect_unique_names(&remaining) {
            if !closed_names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                closed_names.push(name);
            }
        }
        let pids: Vec<_> = remaining
            .iter()
            .filter_map(|entry| {
                let ticket = tickets.iter().find(|t| t.process == *entry)?;
                Some((entry.pid, ticket.started))
            })
            .collect();
        denied = win32_close::terminate_pids(&pids);
        attempted = remaining;
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(120));
            let after = list_entries()?;
            let left = matching_target_process_entries(
                app,
                install_roots,
                target_exe_paths,
                &after,
                current_pid,
            );
            if left.is_empty() {
                break;
            }
        }
    }

    // Stage 3: When target client processes ran elevated (`ERROR_ACCESS_DENIED`) while the
    // manager runs non-elevated, directly elevate a path-bound `Stop-Process` helper without
    // prompting a second in-app confirmation.
    let mut elevated_names = Vec::new();
    if (!denied.is_empty() || !protected.is_empty()) && !win32_close::is_current_process_elevated()
    {
        let now = list_entries()?;
        let remaining_now = matching_target_process_entries(
            app,
            install_roots,
            target_exe_paths,
            &now,
            current_pid,
        );
        let mut to_elevate: Vec<_> = remaining_now
            .iter()
            .filter(|entry| denied.contains(&entry.pid) && attempted.contains(entry))
            .filter_map(|entry| {
                let ticket = tickets.iter().find(|t| t.process == *entry)?;
                Some((entry.pid, entry.executable_path.clone()?, ticket.started))
            })
            .collect();
        for (pid, image, stamp, name) in protected {
            let unchanged = now.iter().any(|entry| {
                entry.pid == pid
                    && entry.name.eq_ignore_ascii_case(&name)
                    && entry.executable_path.as_deref().is_none_or(|current| {
                        normalize_path_cmp(current) == normalize_path_cmp(&image)
                    })
            });
            if unchanged
                && ticket::protected_creation_time(pid) == Some(stamp)
                && tx_engine::checked_path(&image)
                    .is_ok_and(|checked| checked == image && checked.is_file())
            {
                elevated_names.push((pid, name));
                to_elevate.push((pid, image, stamp));
            }
        }
        used_force |= !to_elevate.is_empty();
        if !to_elevate.is_empty() && win32_close::terminate_pids_elevated(&to_elevate) {
            denied.clear();
        } else {
            elevated_names.clear();
        }
    }

    let recheck = || {
        let entries = list_entries()?;
        let check = check_entries(&entries);
        Ok::<_, crate::WorkbenchError>((entries, check))
    };
    let (final_entries, final_check) = settle_after_close(recheck, || {
        std::thread::sleep(Duration::from_millis(250));
    })?;
    if !final_check.blocking {
        record_elevated_exits(&mut closed_names, &elevated_names, &final_entries);
        return Ok(CloseAppProcessesReport {
            app: app.to_string(),
            closed_processes: closed_names.clone(),
            remaining_processes: vec![],
            already_stopped: initial_matched.is_empty() && !used_force,
            used_force,
            guidance: "已确认目标应用退出。".into(),
        });
    }

    let remaining = matching_target_process_entries(
        app,
        install_roots,
        target_exe_paths,
        &final_entries,
        current_pid,
    );
    let denied_names = denied_survivors(&attempted, &denied, &remaining);
    if !denied_names.is_empty() {
        return Err(crate::WorkbenchError::new(
            crate::ErrorCode::Permission,
            format!(
                "未能关闭目标进程（{}）：系统拒绝了关闭请求，复查时进程仍在运行。请从客户端退出后重试。",
                denied_names.join("、")
            ),
        ));
    }

    let describe = |entry: &RunningProcessEntry| format!("{} (PID {})", entry.name, entry.pid);
    if remaining.is_empty() {
        let mut unknown = final_entries
            .iter()
            .filter(|entry| {
                !is_protected_system_pid(entry.pid, current_pid)
                    && !is_windowsapps_packaged_service_process(app, &entry.as_active())
                    && final_check
                        .running_processes
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&entry.name))
            })
            .map(describe)
            .collect::<Vec<_>>();
        if unknown.is_empty() {
            unknown = final_check.running_processes.clone();
        }
        return Err(crate::WorkbenchError::new(
            crate::ErrorCode::ProcessRunning,
            format!(
                "无法确认同名进程的安装位置（{}）。未强制关闭该进程。",
                unknown.join("、")
            ),
        ));
    }
    let ids = remaining.iter().map(|entry| entry.pid).collect();
    let reason = if remaining
        .iter()
        .any(|entry| !initial_pids.contains(&entry.pid))
    {
        "关闭期间出现了新的目标进程"
    } else if win32_close::has_visible_window_for_pids(&ids) {
        "目标窗口尚未退出"
    } else {
        "窗口已关闭，后台进程仍在运行"
    };
    Err(crate::WorkbenchError::new(
        crate::ErrorCode::ProcessRunning,
        format!(
            "{}（{}）。",
            reason,
            remaining
                .iter()
                .map(describe)
                .collect::<Vec<_>>()
                .join("、")
        ),
    ))
}

#[cfg(target_os = "linux")]
fn enumerate_unix_process_entries() -> Result<Vec<RunningProcessEntry>, String> {
    linux::entries()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn enumerate_unix_process_entries() -> Result<Vec<RunningProcessEntry>, String> {
    let mut cmd = Command::new("ps");
    cmd.args(["-A", "-o", "pid=,comm="]).stdin(Stdio::null());
    let output = run_command_captured(&mut cmd, &process_list_capture_config())
        .map_err(|err| err.to_string())?;
    let stdout = checked_stdout(output)?;
    let entries = parse_unix_ps_pid_comm(&stdout);
    Ok(entries)
}

#[cfg(not(target_os = "windows"))]
fn list_system_processes_with_paths() -> Result<Vec<ActiveProcessInfo>, String> {
    Ok(enumerate_unix_process_entries()?
        .into_iter()
        .map(|entry| entry.as_active())
        .collect())
}

#[cfg(not(target_os = "windows"))]
fn send_unix_signal(
    signal: libc::c_int,
    tickets: &[ProcessCloseTicket],
    live: &[RunningProcessEntry],
) -> Result<bool, crate::WorkbenchError> {
    let mut denied = false;
    for ticket in tickets {
        let Some(entry) = live.iter().find(|entry| ticket.valid(entry)) else {
            continue;
        };
        // pid 0 or a negative pid would signal an entire process group.
        let Ok(pid) = libc::pid_t::try_from(entry.pid) else {
            continue;
        };
        if pid <= 1 || is_protected_system_pid(entry.pid, std::process::id()) {
            continue;
        }
        // SAFETY: the PID is positive and still matches the initial process lifetime.
        if unsafe { libc::kill(pid, signal) } != 0 {
            let error = std::io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::ESRCH) => continue,
                Some(libc::EPERM) => denied = true,
                _ => return Err(error.into()),
            }
        }
    }
    Ok(denied)
}

#[cfg(not(target_os = "windows"))]
fn close_system_processes_for_targets(
    app: &str,
    install_roots: &[PathBuf],
    target_exe_paths: &[PathBuf],
) -> Result<CloseAppProcessesReport, crate::WorkbenchError> {
    let root = close_scope(install_roots)?;
    let current_pid = std::process::id();
    let list_entries = || {
        enumerate_unix_process_entries()
            .map_err(|err| crate::WorkbenchError::unknown(format!("无法枚举系统进程：{err}")))
    };

    let initial_entries = list_entries()?;
    let initial_matched = matching_target_process_entries(
        app,
        install_roots,
        target_exe_paths,
        &initial_entries,
        current_pid,
    );

    if initial_matched.is_empty() {
        let active: Vec<ActiveProcessInfo> = initial_entries
            .iter()
            .map(RunningProcessEntry::as_active)
            .filter(|p| !is_windowsapps_packaged_service_process(app, p))
            .collect();
        let check =
            evaluate_running_processes_for_targets(app, install_roots, target_exe_paths, &active);
        if !check.blocking {
            return Ok(CloseAppProcessesReport {
                app: app.to_string(),
                closed_processes: vec![],
                remaining_processes: vec![],
                already_stopped: true,
                used_force: false,
                guidance: "目标应用当前未在运行。".into(),
            });
        }
        return Err(crate::WorkbenchError::new(
            crate::ErrorCode::Permission,
            format!(
                "检测到疑似目标进程正在运行（{}），但无法确认其安装路径或权限不足，请手动退出后再试。",
                check.running_processes.join("、")
            ),
        ));
    }

    let mut closed_names = collect_unique_names(&initial_matched);
    let tickets = issue_close_tickets(root, &initial_matched);
    let mut access_denied = send_unix_signal(libc::SIGTERM, &tickets, &list_entries()?)?;
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(150));
        let now = list_entries()?;
        let remaining = matching_target_process_entries(
            app,
            install_roots,
            target_exe_paths,
            &now,
            current_pid,
        );
        if remaining.is_empty() {
            break;
        }
    }

    // Stage 2: SIGKILL fallback for stubborn or headless background processes.
    let mut used_force = false;
    for _round in 0..2 {
        let now = list_entries()?;
        let mut remaining = matching_target_process_entries(
            app,
            install_roots,
            target_exe_paths,
            &now,
            current_pid,
        );
        remaining.retain(|entry| tickets.iter().any(|ticket| ticket.valid(entry)));
        if remaining.is_empty() {
            break;
        }
        used_force = true;
        for name in collect_unique_names(&remaining) {
            if !closed_names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                closed_names.push(name);
            }
        }
        access_denied |= send_unix_signal(libc::SIGKILL, &tickets, &remaining)?;
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(120));
            let after = list_entries()?;
            let left = matching_target_process_entries(
                app,
                install_roots,
                target_exe_paths,
                &after,
                current_pid,
            );
            if left.is_empty() {
                break;
            }
        }
    }

    std::thread::sleep(Duration::from_millis(150));

    let final_entries = list_entries()?;
    let final_active: Vec<ActiveProcessInfo> = final_entries
        .iter()
        .map(RunningProcessEntry::as_active)
        .filter(|p| !is_windowsapps_packaged_service_process(app, p))
        .collect();
    let final_check =
        evaluate_running_processes_for_targets(app, install_roots, target_exe_paths, &final_active);
    if !final_check.blocking {
        return Ok(CloseAppProcessesReport {
            app: app.to_string(),
            closed_processes: closed_names.clone(),
            remaining_processes: vec![],
            already_stopped: false,
            used_force,
            guidance: format!("已关闭目标应用进程（{}）。", closed_names.join("、")),
        });
    }

    if access_denied {
        return Err(crate::WorkbenchError::new(
            crate::ErrorCode::Permission,
            format!(
                "未能关闭目标进程（{}）：权限不足，请手动退出后重试。",
                final_check.running_processes.join("、")
            ),
        ));
    }

    Err(crate::WorkbenchError::new(
        crate::ErrorCode::ProcessRunning,
        format!(
            "仍有目标进程未能自动关闭（{}），请手动结束后重试。",
            final_check.running_processes.join("、")
        ),
    ))
}

#[cfg(target_os = "windows")]
fn list_system_process_names() -> Result<Vec<String>, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut cmd = Command::new("tasklist");
    cmd.args(["/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let output = run_command_captured(&mut cmd, &process_list_capture_config())
        .map_err(|err| err.to_string())?;
    let stdout = checked_stdout(output)?;
    let names = parse_windows_tasklist_csv(&stdout);
    if names.is_empty() {
        return Err("无法解析 tasklist 的进程列表".into());
    }
    Ok(names)
}

#[cfg(target_os = "linux")]
fn list_system_process_names() -> Result<Vec<String>, String> {
    Ok(linux::entries()?
        .into_iter()
        .map(|entry| entry.name)
        .collect())
}
#[cfg(not(any(windows, target_os = "linux")))]
fn list_system_process_names() -> Result<Vec<String>, String> {
    let mut cmd = Command::new("ps");
    cmd.args(["-A", "-o", "comm="]).stdin(Stdio::null());
    let output = run_command_captured(&mut cmd, &process_list_capture_config())
        .map_err(|err| err.to_string())?;
    let stdout = checked_stdout(output)?;
    Ok(stdout
        .lines()
        .filter_map(|line| line.trim().rsplit('/').next())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect())
}

#[cfg(not(target_os = "linux"))]
fn checked_stdout(output: ProcessCaptureOutput) -> Result<String, String> {
    if !output.success {
        let code = output
            .exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "unknown".into());
        return Err(format!("进程列表命令退出状态为 {code}"));
    }
    if output.stdout_truncated {
        return Err("进程列表输出超过安全捕获上限，已暂停文件操作以避免漏判".into());
    }
    let stdout = output.stdout_text();
    if stdout.trim().is_empty() {
        return Err("进程列表为空".into());
    }
    Ok(stdout)
}

pub fn check_app_processes_with_probe(app: &str, probe: &dyn ProcessProbe) -> ProcessCheckReport {
    check_app_processes_for_target_with_probe(app, None, None, probe)
}

pub fn check_app_processes_for_target_with_probe(
    app: &str,
    install_root: Option<&Path>,
    target_exe_path: Option<&Path>,
    probe: &dyn ProcessProbe,
) -> ProcessCheckReport {
    check_before_operation(app, install_root, target_exe_path, probe, false)
}

pub fn check_app_processes_for_installer_launch(
    app: &str,
    install_root: Option<&Path>,
    probe: &dyn ProcessProbe,
) -> ProcessCheckReport {
    check_before_operation(app, install_root, None, probe, true)
}

/// Evaluate running processes that could conflict with deploying `OpenAI.Codex` via MSIX/AppX:
/// - When an existing MSIX `install_root` is known, checks processes inside that root (excluding
///   the `LocalSystem` `CodexSandboxService`).
/// - When no MSIX package is currently installed (`install_root == None`), blocks ONLY on
///   processes inside `WindowsApps\OpenAI.Codex_*` or unknown-path `Codex.exe`/`Codex` entries,
///   never falsely blocking on standalone `codex.exe` CLI or separate portable Codex copies.
pub fn evaluate_codex_msix_deployment_processes(
    install_root: Option<&Path>,
    active: &[ActiveProcessInfo],
) -> ProcessCheckReport {
    let filtered: Vec<ActiveProcessInfo> = active
        .iter()
        .filter(|p| !is_windowsapps_packaged_service_process("codex", p))
        .cloned()
        .collect();
    if let Some(root) = install_root {
        return evaluate_running_processes_for_target("codex", Some(root), None, &filtered);
    }

    let targets = expected_process_names("codex");
    let mut running: Vec<String> = Vec::new();
    let mut push_unique = |label: String| {
        if !running
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&label))
        {
            running.push(label);
        }
    };

    for process in &filtered {
        match process.executable_path.as_deref() {
            Some(exe) if is_windowsapps_store_client_process("codex", exe) => {
                push_unique(process.name.clone());
            }
            Some(_) => {}
            None => {
                for target in targets {
                    if process.name.eq_ignore_ascii_case(target) {
                        push_unique((*target).to_string());
                    }
                }
            }
        }
    }

    let blocking = targets.is_empty() || !running.is_empty();
    let guidance = if targets.is_empty() {
        "未知目标应用，无法确认进程状态。".into()
    } else if blocking {
        format!(
            "检测到目标进程正在运行（{}），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
            running.join("、")
        )
    } else {
        "未检测到冲突进程，可安全执行文件操作。".into()
    };

    ProcessCheckReport {
        app: "codex".into(),
        running_processes: running,
        blocking,
        guidance,
    }
}

pub fn check_codex_msix_processes_with_probe(
    install_root: Option<&Path>,
    probe: &dyn ProcessProbe,
) -> ProcessCheckReport {
    if let Some(root) = install_root {
        return check_app_processes_for_installer_launch("codex", Some(root), probe);
    }
    let read = || {
        let active = probe.list_active_processes()?;
        Ok::<_, String>(evaluate_codex_msix_deployment_processes(None, &active))
    };
    let unavailable = |err| ProcessCheckReport {
        app: "codex".into(),
        running_processes: vec![],
        blocking: true,
        guidance: format!("无法检查目标进程，已暂停文件操作。{err}"),
    };
    let mut report = match read() {
        Ok(report) => report,
        Err(err) => return unavailable(err),
    };
    if !report.blocking || report.running_processes.is_empty() {
        return report;
    }
    let mut visible = probe.has_visible_window_for_target("codex", None, None);
    if visible != Some(true) && probe.can_refresh_processes() {
        report = match wait_for_clear(
            report,
            read,
            |r| r.blocking,
            6,
            || {
                std::thread::sleep(Duration::from_millis(150));
            },
        ) {
            Ok(report) if !report.blocking => return report,
            Ok(report) => report,
            Err(err) => return unavailable(err),
        };
        visible = probe.has_visible_window_for_target("codex", None, None);
    }
    if visible == Some(false) {
        report.guidance = format!(
            "检测到目标进程正在运行（{}），当前均为后台无窗口进程（可能驻留在系统托盘或后台服务），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
            report.running_processes.join("、")
        );
    }
    report
}

fn check_before_operation(
    app: &str,
    root: Option<&Path>,
    exe: Option<&Path>,
    probe: &dyn ProcessProbe,
    installer: bool,
) -> ProcessCheckReport {
    let read = || {
        let mut active = probe.list_for_operation(app, root)?;
        if installer {
            active.retain(|p| !is_windowsapps_packaged_service_process(app, p));
        }
        Ok::<_, String>(evaluate_running_processes_for_target(
            app, root, exe, &active,
        ))
    };
    let unavailable = |err| ProcessCheckReport {
        app: app.into(),
        running_processes: vec![],
        blocking: true,
        guidance: format!("无法检查目标进程，已暂停文件操作。{err}"),
    };
    let mut report = match read() {
        Ok(report) => report,
        Err(err) => return unavailable(err),
    };
    if !report.blocking || report.running_processes.is_empty() {
        return report;
    }
    let mut visible = probe.has_visible_window_for_target(app, root, exe);
    if visible != Some(true) && probe.can_refresh_processes() {
        // A user may have just closed the window. Re-read the process list,
        // never authorise a write merely because no window was found.
        report = match wait_for_clear(
            report,
            read,
            |r| r.blocking,
            6,
            || {
                std::thread::sleep(Duration::from_millis(150));
            },
        ) {
            Ok(report) if !report.blocking => return report,
            Ok(report) => report,
            Err(err) => return unavailable(err),
        };
        visible = probe.has_visible_window_for_target(app, root, exe);
    }
    if visible == Some(false) {
        report.guidance = format!(
            "检测到目标进程正在运行（{}），当前均为后台无窗口进程（可能驻留在系统托盘或后台服务），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
            report.running_processes.join("、")
        );
    }
    report
}

pub fn check_app_processes(app: &str) -> ProcessCheckReport {
    check_app_processes_with_probe(app, &SystemProcessProbe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_preflight_requires_two_clear_scans_and_never_ignores_a_failed_scan() {
        struct Exiting(&'static str, std::cell::Cell<u32>, bool);
        impl ProcessProbe for Exiting {
            fn can_refresh_processes(&self) -> bool {
                true
            }
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                let round = self.1.get();
                self.1.set(round + 1);
                match round {
                    0 | 2 => Ok(vec![self.0.into()]),
                    1 if self.2 => Err("snapshot failed".into()),
                    _ => Ok(vec![]),
                }
            }
        }
        for (app, name) in [
            ("claude", "Claude.exe"),
            ("codex", "ChatGPT.exe"),
            ("antigravity", "Antigravity.exe"),
        ] {
            let probe = Exiting(name, 0.into(), false);
            let report = check_app_processes_for_target_with_probe(
                app,
                Some(Path::new("portable")),
                Some(Path::new(name)),
                &probe,
            );
            assert!(!report.blocking, "{app}");
            assert_eq!(probe.1.get(), 5);
            let failed = Exiting(name, 0.into(), true);
            let report = check_app_processes_for_target_with_probe(
                app,
                Some(Path::new("portable")),
                Some(Path::new(name)),
                &failed,
            );
            assert!(report.blocking && report.running_processes.is_empty());
            assert!(report.guidance.contains("snapshot failed"));
        }
    }

    #[test]
    fn review_close_home_is_explicit_and_only_confirmed_elevated_exits_reach_the_audit() {
        assert!(close_scope(&[]).is_err());
        assert!(close_scope(&["first".into(), "second".into()]).is_err());
        assert!(close_scope(&[PathBuf::new()]).is_err());
        let temp = tempfile::tempdir().unwrap();
        let selected = temp.path().canonicalize().unwrap();
        assert_eq!(
            close_scope(std::slice::from_ref(&selected)).unwrap(),
            selected
        );
        let mut names = vec![];
        let requested = vec![
            (41, "cowork-svc.exe".into()),
            (41, "cowork-svc.exe".into()),
            (42, "codex.exe".into()),
        ];
        let survivor = RunningProcessEntry {
            pid: 42,
            name: "codex.exe".into(),
            executable_path: None,
        };
        record_elevated_exits(&mut names, &requested, &[survivor]);
        assert_eq!(names, ["cowork-svc.exe"]);
    }

    #[test]
    fn review_elevated_close_considers_nested_helpers_only_in_the_selected_installation() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        for (name, relative) in [
            ("cowork-svc.exe", "resources/cowork-svc.exe"),
            ("codex.exe", "resources/bin/codex.exe"),
            ("cowork-svc.exe", "app/resources/cowork-svc.exe"),
            ("codex.exe", "app/resources/bin/codex.exe"),
        ] {
            let root = base.join(name).join(if relative.starts_with("app/") {
                "nested"
            } else {
                "flat"
            });
            let image = root.join(relative);
            let other = base.join("unrelated").join(relative);
            for file in [&image, &other] {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, b"fixture").unwrap();
            }
            assert_eq!(protected_images(&root, &[other], name), vec![image]);
            assert!(protected_images(&root, &[], "../codex.exe").is_empty());
        }
    }

    #[test]
    fn close_ticket_is_specific_to_one_snapshot_and_process_birth() {
        let root = PathBuf::from("target");
        let entry = RunningProcessEntry {
            pid: 9422,
            name: "client".into(),
            executable_path: Some(root.join("client")),
        };
        let ticket = ProcessCloseTicket {
            root,
            process: entry.clone(),
            started: 5044,
        };
        assert!(ticket.matches(&entry, Some(5044)));
        assert!(!ticket.matches(&entry, Some(5045)));
        assert!(!ticket.matches(&entry, None));
        let mut other = entry.clone();
        other.pid += 1;
        assert!(!ticket.matches(&other, Some(5044)));
        let mut other = entry.clone();
        other.executable_path = Some(PathBuf::from("other/client"));
        assert!(!ticket.matches(&other, Some(5044)));
    }

    #[test]
    fn linux_stat_parser_handles_process_names_with_spaces_and_right_parentheses() {
        assert_eq!(
            linux_start_ticks(
                "1234 (app ) ) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 9876 20"
            ),
            Some(9876)
        );
        assert_eq!(linux_start_ticks("1234 (app) Z 4"), None);
    }

    #[test]
    fn shutdown_denials_and_installation_boundaries_apply_to_all_windows_clients() {
        for (app, name) in [
            ("claude", "Claude.exe"),
            ("codex", "ChatGPT.exe"),
            ("codex", "codex.exe"),
            ("antigravity", "Antigravity.exe"),
            ("antigravity", "language_server_windows_x64.exe"),
        ] {
            let root = PathBuf::from("portable");
            let process = RunningProcessEntry {
                pid: 1400,
                name: name.into(),
                executable_path: Some(root.join(name)),
            };
            let other = RunningProcessEntry {
                executable_path: Some(Path::new("portable-other").join(name)),
                ..process.clone()
            };
            let unknown = RunningProcessEntry {
                executable_path: None,
                ..process.clone()
            };
            let denied = HashSet::from([process.pid]);
            let trial = std::slice::from_ref(&process);
            assert!(denied_survivors(trial, &denied, &[other.clone(), unknown.clone()]).is_empty());
            assert_eq!(
                denied_survivors(trial, &denied, trial),
                vec![format!("{name} (PID 1400)")]
            );
            assert_eq!(
                matching_target_process_entries(
                    app,
                    &[root],
                    &[],
                    &[other, unknown, process.clone()],
                    123
                ),
                vec![process],
            );
        }
    }

    #[test]
    fn shutdown_waits_for_delayed_exit_and_a_second_clear_sample() {
        for (blocked, expected) in [(0, 2), (9, 11), (40, 42), (41, 41)] {
            let mut calls = 0;
            let (_, report) = settle_after_close(
                || {
                    calls += 1;
                    let active = if calls <= blocked {
                        vec!["Claude.exe".into()]
                    } else {
                        vec![]
                    };
                    Ok::<_, ()>((vec![], evaluate_running_processes("claude", &active)))
                },
                || {},
            )
            .unwrap();
            assert_eq!(calls, expected);
            assert_eq!(report.blocking, blocked >= 41);
        }
        let mut samples = [false, true, true, false, false].into_iter();
        let (_, report) = settle_after_close(
            || {
                let active = if samples.next().unwrap() {
                    vec!["Claude.exe".into()]
                } else {
                    vec![]
                };
                Ok::<_, ()>((vec![], evaluate_running_processes("claude", &active)))
            },
            || {},
        )
        .unwrap();
        assert!(samples.next().is_none());
        assert!(!report.blocking);
        assert_eq!(
            settle_after_close(|| Err("probe failed"), || {}),
            Err("probe failed")
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_snapshot_keeps_live_process_and_ignores_exited_child_with_open_handle() {
        use std::os::windows::process::CommandExt;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .creation_flags(0x0800_0000)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        assert!(child.wait().unwrap().success());
        let entries = enumerate_windows_process_entries_win32().unwrap();
        assert!(entries.iter().any(|entry| entry.pid == std::process::id()));
        assert!(!entries.iter().any(|entry| entry.pid == child.id()));
    }

    #[test]
    fn process_denial_only_applies_to_the_same_surviving_target() {
        let first = RunningProcessEntry {
            pid: 1200,
            name: "Claude.exe".into(),
            executable_path: Some(PathBuf::from("portable/Claude.exe")),
        };
        let other = RunningProcessEntry {
            pid: 1201,
            ..first.clone()
        };
        let reused = RunningProcessEntry {
            executable_path: Some(PathBuf::from("other/Claude.exe")),
            ..first.clone()
        };
        let denied = HashSet::from([first.pid]);
        let initial = [first.clone(), other.clone()];
        assert!(denied_survivors(&initial, &denied, &[other, reused]).is_empty());
        assert!(denied_survivors(&initial, &denied, &[]).is_empty());
        assert_eq!(
            denied_survivors(&initial, &denied, &[first]),
            vec!["Claude.exe (PID 1200)"]
        );
    }

    #[test]
    fn renamed_macos_codex_blocks_shared_writes_and_classic_is_ignored() {
        let root = std::env::temp_dir().join(format!(
            "cca-codex-mac-processes-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bundle = |subdir: &str, id: &str| {
            let app = root.join(subdir).join("ChatGPT.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"),
            )
            .unwrap();
            let executable = app.join("Contents/MacOS/ChatGPT");
            std::fs::write(&executable, b"fixture").unwrap();
            (
                app,
                ActiveProcessInfo {
                    name: "ChatGPT".into(),
                    executable_path: Some(executable),
                },
            )
        };
        let (codex, codex_process) = bundle("current", "com.openai.codex");
        let (classic, classic_process) = bundle("classic", "com.openai.chat");
        let (_, user_copy) = bundle("home", "com.openai.codex");
        assert!(
            !evaluate_running_processes_for_target(
                "codex",
                Some(&codex),
                None,
                std::slice::from_ref(&user_copy)
            )
            .blocking
        );
        assert!(evaluate_running_processes_for_target("codex", None, None, &[user_copy]).blocking);
        assert!(
            evaluate_running_processes_for_target("codex", None, None, &[codex_process]).blocking
        );
        assert!(
            !evaluate_running_processes_for_target("codex", Some(&codex), None, &[classic_process])
                .blocking
        );

        let unknown_path = [ActiveProcessInfo {
            name: "ChatGPT".into(),
            executable_path: None,
        }];
        assert!(
            evaluate_running_processes_for_target("codex", Some(&codex), None, &unknown_path)
                .blocking
        );
        assert!(
            !evaluate_running_processes_for_target("codex", Some(&classic), None, &unknown_path)
                .blocking
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn detects_claude_and_cowork_svc_from_tasklist_csv() {
        let csv = concat!(
            "\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\r\n",
            "\"Claude.exe\",\"1234\",\"Console\",\"1\",\"120,000 K\"\r\n",
            "\"cowork-svc.exe\",\"5678\",\"Console\",\"1\",\"22,000 K\"\r\n"
        );
        let parsed = parse_windows_tasklist_csv(csv);
        let report = evaluate_running_processes("claude", &parsed);
        assert!(report.blocking);
        assert_eq!(
            report.running_processes,
            vec!["Claude.exe", "cowork-svc.exe"]
        );
        assert!(!evaluate_running_processes("codex", &parsed).blocking);
    }

    #[test]
    fn parse_service_image_path_extracts_quoted_and_unquoted_paths() {
        assert_eq!(
            parse_service_image_path(
                r#""C:\Program Files\WindowsApps\Claude_18.35363.2.0_x64__pzs8sxrjxfjjc\app\resources\cowork-svc.exe" --service"#
            ),
            Some(PathBuf::from(
                r"C:\Program Files\WindowsApps\Claude_18.35363.2.0_x64__pzs8sxrjxfjjc\app\resources\cowork-svc.exe"
            ))
        );
        assert_eq!(
            parse_service_image_path(r"C:\Apps\Claude\cowork-svc.exe --flag"),
            Some(PathBuf::from(r"C:\Apps\Claude\cowork-svc.exe"))
        );
        assert_eq!(parse_service_image_path("   "), None);
    }

    #[test]
    fn windowsapps_cowork_service_does_not_block_portable_claude_or_installer_launch() {
        struct MixedProbe(Vec<ActiveProcessInfo>);
        impl ProcessProbe for MixedProbe {
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                Ok(self.0.iter().map(|p| p.name.clone()).collect())
            }
            fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
                Ok(self.0.clone())
            }
        }

        let store_root =
            PathBuf::from(r"C:\Program Files\WindowsApps\Claude_18.35363.2.0_x64__pzs8sxrjxfjjc");
        let portable_root = PathBuf::from(r"C:\Users\demo\.claude\portable-app");
        let cowork_store = ActiveProcessInfo {
            name: "cowork-svc.exe".into(),
            executable_path: Some(store_root.join(r"app\resources\cowork-svc.exe")),
        };
        assert!(is_windowsapps_packaged_service_process(
            "claude",
            &cowork_store
        ));

        // 1. Portable Claude localization/sync is NOT blocked by Store CoworkVMService.
        let portable_report = evaluate_running_processes_for_target(
            "claude",
            Some(&portable_root),
            None,
            std::slice::from_ref(&cowork_store),
        );
        assert!(!portable_report.blocking);

        // 2. Official installer launch on Store Claude is NOT blocked by Store CoworkVMService alone.
        let installer_only_svc = check_app_processes_for_installer_launch(
            "claude",
            Some(&store_root),
            &MixedProbe(vec![cowork_store.clone()]),
        );
        assert!(!installer_only_svc.blocking);

        // 3. Running Claude.exe GUI STILL blocks installer launch strictly.
        let claude_gui = ActiveProcessInfo {
            name: "Claude.exe".into(),
            executable_path: Some(store_root.join(r"app\Claude.exe")),
        };
        let installer_with_gui = check_app_processes_for_installer_launch(
            "claude",
            Some(&store_root),
            &MixedProbe(vec![cowork_store, claude_gui]),
        );
        assert!(installer_with_gui.blocking);
        assert_eq!(installer_with_gui.running_processes, vec!["Claude.exe"]);
    }

    #[test]
    fn blocks_codex_chatgpt_exe_inside_target_root_without_falsely_blocking_standalone_chatgpt() {
        let codex_root = PathBuf::from(r"C:\Managed\CodexPortable");
        let codex_gui = codex_root.join("app").join("ChatGPT.exe");
        let standalone_chatgpt = PathBuf::from(r"C:\Program Files\ChatGPT\ChatGPT.exe");

        // Running standalone ChatGPT Desktop in another directory must NOT block Codex!
        let standalone_only = vec![ActiveProcessInfo {
            name: "ChatGPT.exe".into(),
            executable_path: Some(standalone_chatgpt),
        }];
        let rep_standalone = evaluate_running_processes_for_target(
            "codex",
            Some(&codex_root),
            Some(&codex_gui),
            &standalone_only,
        );
        assert!(
            !rep_standalone.blocking,
            "standalone ChatGPT must not block Codex"
        );

        // Running Codex's own `app/ChatGPT.exe` MUST block!
        let codex_running = vec![ActiveProcessInfo {
            name: "ChatGPT.exe".into(),
            executable_path: Some(codex_gui.clone()),
        }];
        let rep_codex = evaluate_running_processes_for_target(
            "codex",
            Some(&codex_root),
            Some(&codex_gui),
            &codex_running,
        );
        assert!(rep_codex.blocking);
        assert_eq!(rep_codex.running_processes, vec!["ChatGPT.exe"]);

        // Name-only fallback (e.g. elevated process with unknown path) still blocks conservatively
        // when this Codex install uses `ChatGPT.exe`.
        let unknown_path = vec![ActiveProcessInfo {
            name: "ChatGPT.exe".into(),
            executable_path: None,
        }];
        let rep_fallback = evaluate_running_processes_for_target(
            "codex",
            Some(&codex_root),
            Some(&codex_gui),
            &unknown_path,
        );
        assert!(rep_fallback.blocking);
    }

    #[test]
    fn normalizes_deleted_leaf_against_canonical_ancestor_root() {
        let parent = tempfile::tempdir().unwrap();
        let canonical_parent = parent.path().canonicalize().unwrap();
        let deleted_canonical_root = canonical_parent.join("codex-a");
        let deleted_uncanonical_exe = parent.path().join("codex-a").join("ChatGPT.exe");
        let active = vec![ActiveProcessInfo {
            name: "ChatGPT.exe".into(),
            executable_path: Some(deleted_uncanonical_exe),
        }];
        let rep = evaluate_running_processes_for_target(
            "codex",
            Some(&deleted_canonical_root),
            None,
            &active,
        );
        assert!(
            rep.blocking,
            "deleted executable under existing ancestor must match canonicalized root"
        );
        assert_eq!(rep.running_processes, vec!["ChatGPT.exe"]);
    }

    #[test]
    fn target_process_matching_excludes_self_system_and_standalone_chatgpt() {
        let codex_root = PathBuf::from(r"C:\Managed\CodexPortable");
        let codex_gui = codex_root.join("app").join("ChatGPT.exe");
        let standalone = PathBuf::from(r"C:\Program Files\ChatGPT\ChatGPT.exe");
        let ag_root = PathBuf::from(r"C:\Users\demo\AppData\Local\Programs\Antigravity");
        let ag_exe = ag_root.join("Antigravity.exe");
        let current_pid = 9001;

        let entries = vec![
            RunningProcessEntry {
                pid: 0,
                name: "Antigravity.exe".into(),
                executable_path: Some(ag_exe.clone()),
            },
            RunningProcessEntry {
                pid: current_pid,
                name: "Antigravity.exe".into(),
                executable_path: Some(ag_exe.clone()),
            },
            RunningProcessEntry {
                pid: 21352,
                name: "Antigravity.exe".into(),
                executable_path: Some(ag_exe.clone()),
            },
            RunningProcessEntry {
                pid: 31001,
                name: "ChatGPT.exe".into(),
                executable_path: Some(standalone),
            },
            RunningProcessEntry {
                pid: 31002,
                name: "ChatGPT.exe".into(),
                executable_path: None,
            },
            RunningProcessEntry {
                pid: 31003,
                name: "ChatGPT.exe".into(),
                executable_path: Some(codex_gui.clone()),
            },
        ];

        let ag_matched = matching_target_process_entries(
            "antigravity",
            std::slice::from_ref(&ag_root),
            &[],
            &entries,
            current_pid,
        );
        assert_eq!(
            ag_matched.iter().map(|e| e.pid).collect::<Vec<_>>(),
            vec![21352]
        );

        let codex_matched = matching_target_process_entries(
            "codex",
            std::slice::from_ref(&codex_root),
            std::slice::from_ref(&codex_gui),
            &entries,
            current_pid,
        );
        assert_eq!(
            codex_matched.iter().map(|e| e.pid).collect::<Vec<_>>(),
            vec![31003]
        );

        assert!(matching_target_process_entries(
            "unknown-app",
            std::slice::from_ref(&ag_root),
            &[],
            &entries,
            current_pid,
        )
        .is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn unix_process_comparison_preserves_native_bytes_and_backslashes() {
        use std::os::unix::ffi::OsStrExt;
        let root = Path::new("/tmp/client");
        let unix_backslash = Path::new(r"/tmp/client\sidecar/helper");
        let invalid_a = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/client\xfe"));
        let invalid_b = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/client\xff/helper"));
        for (dir, image) in [(root, unix_backslash), (invalid_a, invalid_b)] {
            let process = ActiveProcessInfo {
                name: "helper".into(),
                executable_path: Some(image.to_owned()),
            };
            assert!(
                !evaluate_running_processes_for_target("claude", Some(dir), None, &[process])
                    .blocking
            );
        }
    }

    #[test]
    fn parses_unix_ps_pid_and_comm_including_spaces() {
        let sample = concat!(
            "  1 /sbin/launchd\n",
            " 4242 /Applications/Antigravity.app/Contents/MacOS/Antigravity\n",
            " 4243 /Applications/Claude.app/Contents/Frameworks/Claude Helper.app/Contents/MacOS/Claude Helper\n",
            " 9999 codex\n"
        );
        let parsed = parse_unix_ps_pid_comm(sample);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[1].pid, 4242);
        assert_eq!(parsed[1].name, "Antigravity");
        assert_eq!(
            parsed[1].executable_path,
            Some(PathBuf::from(
                "/Applications/Antigravity.app/Contents/MacOS/Antigravity"
            ))
        );
        assert_eq!(parsed[2].pid, 4243);
        assert_eq!(parsed[2].name, "Claude Helper");
        assert_eq!(parsed[3].pid, 9999);
        assert_eq!(parsed[3].name, "codex");
        assert_eq!(parsed[3].executable_path, None);
    }

    #[test]
    fn enriches_guidance_when_only_background_windowless_processes_remain() {
        struct BackgroundOnlyProbe;
        impl ProcessProbe for BackgroundOnlyProbe {
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                Ok(vec!["Antigravity.exe".into()])
            }
            fn has_visible_window_for_target(
                &self,
                _app: &str,
                _install_root: Option<&Path>,
                _target_exe_path: Option<&Path>,
            ) -> Option<bool> {
                Some(false)
            }
        }

        let report = check_app_processes_with_probe("antigravity", &BackgroundOnlyProbe);
        assert!(report.blocking);
        assert_eq!(report.running_processes, vec!["Antigravity.exe"]);
        assert!(report
            .guidance
            .contains("检测到目标进程正在运行（Antigravity.exe）"));
        assert!(report.guidance.contains("后台无窗口进程"));
    }

    #[test]
    fn codex_packaged_sandbox_service_and_msix_scoping_handle_store_and_cli_cleanly() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};

        struct MixedProbe(Vec<ActiveProcessInfo>);
        impl ProcessProbe for MixedProbe {
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                Ok(self.0.iter().map(|p| p.name.clone()).collect())
            }
            fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
                Ok(self.0.clone())
            }
        }

        let store_root = PathBuf::from(
            r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1212.5555.0_x64__2p2nqsd0c76g0",
        );
        let sandbox_svc = ActiveProcessInfo {
            name: "codex-windows-sandbox-service.exe".into(),
            executable_path: Some(
                store_root.join(r"app\resources\codex-windows-sandbox-service.exe"),
            ),
        };
        let store_gui = ActiveProcessInfo {
            name: "ChatGPT.exe".into(),
            executable_path: Some(store_root.join(r"app\ChatGPT.exe")),
        };
        let standalone_cli = ActiveProcessInfo {
            name: "codex.exe".into(),
            executable_path: Some(PathBuf::from(
                r"C:\Users\Administrator\AppData\Roaming\npm\node_modules\@openai\codex\vendor\codex.exe",
            )),
        };

        assert!(is_windowsapps_packaged_service_process(
            "codex",
            &sandbox_svc
        ));
        assert!(!is_windowsapps_packaged_service_process(
            "claude",
            &sandbox_svc
        ));

        // Store `CodexSandboxService` alone must not block installer launch or fresh MSIX deploy.
        assert!(
            !check_app_processes_for_installer_launch(
                "codex",
                Some(&store_root),
                &MixedProbe(vec![sandbox_svc.clone(), standalone_cli.clone()]),
            )
            .blocking
        );
        assert!(
            !check_codex_msix_processes_with_probe(
                None,
                &MixedProbe(vec![sandbox_svc.clone(), standalone_cli.clone()]),
            )
            .blocking
        );

        // Store GUI process blocks both update and unscanned fresh MSIX deploy.
        let rep = check_codex_msix_processes_with_probe(
            None,
            &MixedProbe(vec![sandbox_svc.clone(), store_gui.clone()]),
        );
        assert!(rep.blocking);
        assert_eq!(rep.running_processes, vec!["ChatGPT.exe"]);

        // When `install_roots` is empty (e.g. before first scan), `matching_target_process_entries`
        // closes only verified `WindowsApps\OpenAI.Codex_*` user processes — never `CodexSandboxService`,
        // standalone CLI, or auxiliary `OpenAI.CodexPrimaryRuntime_*`.
        let entries = vec![
            RunningProcessEntry {
                pid: 4101,
                name: sandbox_svc.name.clone(),
                executable_path: sandbox_svc.executable_path.clone(),
            },
            RunningProcessEntry {
                pid: 4102,
                name: standalone_cli.name.clone(),
                executable_path: standalone_cli.executable_path.clone(),
            },
            RunningProcessEntry {
                pid: 4103,
                name: "helper.exe".into(),
                executable_path: Some(PathBuf::from(
                    r"C:\Program Files\WindowsApps\OpenAI.CodexPrimaryRuntime_1.0.0.0_x64__2p2nqsd0c76g0\helper.exe",
                )),
            },
            RunningProcessEntry {
                pid: 4104,
                name: store_gui.name.clone(),
                executable_path: store_gui.executable_path.clone(),
            },
        ];
        let matched = matching_target_process_entries("codex", &[], &[], &entries, 999);
        assert_eq!(
            matched.iter().map(|e| e.pid).collect::<Vec<_>>(),
            vec![4104]
        );

        // Elevated `Stop-Process` script binds PID to exact expected executable path.
        let encoded = build_elevated_stop_process_encoded_command(&[(
            4104,
            PathBuf::from(r"\\?\C:\Apps\O'Neil\ChatGPT.exe"),
            12345678,
        )])
        .unwrap();
        let bytes = STANDARD.decode(encoded).unwrap();
        let (units, tail) = bytes.as_chunks::<2>();
        assert!(
            tail.is_empty(),
            "incomplete UTF-16 unit in the encoded command"
        );
        let utf16: Vec<_> = units.iter().copied().map(u16::from_le_bytes).collect();
        let script = String::from_utf16(&utf16).unwrap();
        assert!(script.contains("Get-Process -Id 4104"));
        assert!(script.contains("ToFileTimeUtc() -eq 12345678"));
        assert!(script.contains(r"$p.Path -ieq 'C:\Apps\O''Neil\ChatGPT.exe'"));
        assert!(script.contains("Stop-Process -Id 4104 -Force"));
        assert!(build_elevated_stop_process_encoded_command(&[(
            0,
            PathBuf::from("a.exe"),
            12345678
        )])
        .is_none());
    }
}
