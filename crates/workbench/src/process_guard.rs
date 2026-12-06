//! Read-only process guard detecting running Codex (including 26.915+ `ChatGPT.exe` scoped
//! to the target installation root), Claude (`Claude.exe` + `cowork-svc.exe`), and Antigravity
//! processes before mutating archives, executables, or running crash recovery.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tx_engine::{run_command_captured, ProcessCaptureConfig, ProcessCaptureOutput};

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

    /// Connection profiles are shared with CLI hosts, including npm-installed clients.
    fn list_connection_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
        self.list_active_processes()
    }
}

pub struct SystemProcessProbe;

impl ProcessProbe for SystemProcessProbe {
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

fn normalize_path_cmp(path: &Path) -> String {
    let resolved = canonicalize_existing_ancestor(path);
    let raw = resolved.to_string_lossy().replace('\\', "/");
    let stripped = raw.strip_prefix("//?/").unwrap_or(&raw);
    #[cfg(windows)]
    {
        stripped.trim_end_matches('/').to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        stripped.trim_end_matches('/').to_string()
    }
}

fn path_is_inside_or_equal(candidate: &str, root: &str) -> bool {
    candidate == root
        || candidate
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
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
        if active.iter().any(|p| p.name.eq_ignore_ascii_case(target)) {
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
                    || target_exe.as_deref() == Some(exe.as_str())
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
        for process in active
            .iter()
            .filter(|process| macos_codex_chatgpt_process(process, install_root))
        {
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

fn process_list_capture_config() -> ProcessCaptureConfig {
    ProcessCaptureConfig::default()
        .with_total_timeout(Duration::from_secs(15))
        .with_max_bytes(4 * 1024 * 1024, 256 * 1024)
}

#[cfg(target_os = "windows")]
fn list_system_processes_with_paths() -> Result<Vec<ActiveProcessInfo>, String> {
    if let Ok(list) = enumerate_windows_processes_win32() {
        if !list.is_empty() {
            return Ok(list);
        }
    }
    Ok(list_system_process_names()?
        .into_iter()
        .map(|name| ActiveProcessInfo {
            name,
            executable_path: None,
        })
        .collect())
}

#[cfg(target_os = "windows")]
fn enumerate_windows_processes_win32() -> Result<Vec<ActiveProcessInfo>, String> {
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

        let executable_path = if entry.th32_process_id != 0 {
            let proc_handle =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32_process_id) };
            if proc_handle != 0 {
                let mut buf = vec![0u16; 1024];
                let mut size = buf.len() as u32;
                let queried = unsafe {
                    QueryFullProcessImageNameW(proc_handle, 0, buf.as_mut_ptr(), &mut size)
                };
                unsafe { CloseHandle(proc_handle) };
                if queried != 0 && size > 0 {
                    buf.truncate(size as usize);
                    Some(PathBuf::from(OsString::from_wide(&buf)))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if !name.is_empty() {
            out.push(ActiveProcessInfo {
                name,
                executable_path,
            });
        }
        ok = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    unsafe { CloseHandle(snapshot) };
    Ok(out)
}

#[cfg(not(target_os = "windows"))]
fn list_system_processes_with_paths() -> Result<Vec<ActiveProcessInfo>, String> {
    let mut cmd = Command::new("ps");
    cmd.args(["-A", "-o", "comm="]).stdin(Stdio::null());
    let output = run_command_captured(&mut cmd, &process_list_capture_config())
        .map_err(|err| err.to_string())?;
    let stdout = checked_stdout(output)?;
    Ok(stdout
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let name = trimmed.rsplit('/').next().unwrap_or(trimmed).to_string();
            let executable_path = trimmed.starts_with('/').then(|| PathBuf::from(trimmed));
            Some(ActiveProcessInfo {
                name,
                executable_path,
            })
        })
        .collect())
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

#[cfg(not(target_os = "windows"))]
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
    match probe.list_active_processes() {
        Ok(active) => {
            evaluate_running_processes_for_target(app, install_root, target_exe_path, &active)
        }
        Err(err) => ProcessCheckReport {
            app: app.into(),
            running_processes: vec![],
            blocking: true,
            guidance: format!("无法检查目标进程，已暂停文件操作。{err}"),
        },
    }
}

pub fn check_app_processes(app: &str) -> ProcessCheckReport {
    check_app_processes_with_probe(app, &SystemProcessProbe)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
