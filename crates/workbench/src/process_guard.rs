//! Read-only process guard detecting running Codex / Claude / cowork-svc / Antigravity processes
//! before mutating archives, executables, or running crash recovery.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::process::Command;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessCheckReport {
    pub app: String,
    pub running_processes: Vec<String>,
    pub blocking: bool,
    pub guidance: String,
}

/// Injectable process listing trait so `OperationCoordinator` tests can deterministically
/// simulate running vs stopped clients without launching real host processes.
pub trait ProcessProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String>;
}

pub struct SystemProcessProbe;

impl ProcessProbe for SystemProcessProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        list_system_process_names()
    }
}

pub fn expected_process_names(app: &str) -> &'static [&'static str] {
    match app {
        "codex" => &["Codex.exe", "Codex"],
        "claude" => &["Claude.exe", "cowork-svc.exe", "Claude"],
        "antigravity" => &["Antigravity.exe", "Antigravity"],
        _ => &[],
    }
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

pub fn evaluate_running_processes(app: &str, active_names: &[String]) -> ProcessCheckReport {
    let targets = expected_process_names(app);
    let mut running = Vec::new();

    for target in targets {
        if active_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(target))
            && !running
                .iter()
                .any(|r: &String| r.eq_ignore_ascii_case(target))
        {
            running.push((*target).to_string());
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

#[cfg(target_os = "windows")]
fn list_system_process_names() -> Result<Vec<String>, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let output = Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let stdout = checked_stdout(output)?;
    let names = parse_windows_tasklist_csv(&stdout);
    if names.is_empty() {
        return Err("无法解析 tasklist 的进程列表".into());
    }
    Ok(names)
}

#[cfg(not(target_os = "windows"))]
fn list_system_process_names() -> Result<Vec<String>, String> {
    let output = Command::new("ps").args(["-A", "-o", "comm="]).output();
    let stdout = checked_stdout(output)?;
    Ok(stdout
        .lines()
        .filter_map(|line| line.trim().rsplit('/').next())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect())
}

fn checked_stdout(output: std::io::Result<std::process::Output>) -> Result<String, String> {
    let output = output.map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(format!("进程列表命令退出状态为 {}", output.status));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.trim().is_empty() {
        return Err("进程列表为空".into());
    }
    Ok(stdout.into_owned())
}

pub fn check_app_processes_with_probe(app: &str, probe: &dyn ProcessProbe) -> ProcessCheckReport {
    match probe.list_active_process_names() {
        Ok(active) => evaluate_running_processes(app, &active),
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
}
