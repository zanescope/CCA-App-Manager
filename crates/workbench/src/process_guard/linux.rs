//! Linux desktop evidence. A name-only observation can warn, never send a signal.
use std::path::Path;

fn desktop(comm: &str, argv: &[u8]) -> Option<&'static str> {
    let mut args = argv
        .split(|b| *b == 0)
        .filter_map(|s| std::str::from_utf8(s).ok());
    let executable = args.next()?;
    let base = Path::new(executable).file_name()?.to_str()?;
    let app = match comm.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude-desktop" => "Claude",
        "codex" | "codex-desktop" => "Codex",
        "antigravity" | "antigravity-des" => "Antigravity",
        _ => return None,
    };
    let name = app.to_ascii_lowercase();
    if !base.eq_ignore_ascii_case(app) && !base.eq_ignore_ascii_case(&format!("{name}-desktop")) {
        return None;
    }
    let parent = Path::new(executable).parent()?;
    let location = parent
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| {
            n.eq_ignore_ascii_case(app) || n.eq_ignore_ascii_case(&format!("{name}-desktop"))
        });
    let mounted_app = app == "Antigravity"
        && executable.starts_with('/')
        && parent
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.starts_with(".mount_") && v.len() > 7);
    let packaged = mounted_app
        || location
            && (parent.starts_with("/opt")
                || parent.starts_with("/usr/share")
                || parent.starts_with("/usr/lib")
                || parent
                    .components()
                    .any(|part| part.as_os_str().to_string_lossy().starts_with(".mount_"))
                || parent.ends_with(format!(".local/share/{app}"))
                || parent.ends_with(format!(".local/opt/{app}")));
    let evidence = args.into_iter().any(|arg| {
        let arg = arg.to_ascii_lowercase();
        (arg.starts_with("--user-data-dir=") && arg.ends_with(&format!("/{name}")))
            || (arg.starts_with("--app-path=")
                && arg.contains(&format!("/{name}/"))
                && arg.ends_with("/resources/app.asar"))
    });
    (packaged || evidence || base.eq_ignore_ascii_case(&format!("{name}-desktop"))).then_some(app)
}

fn effective_uid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[cfg(target_os = "linux")]
mod live {
    use super::super::{evaluate_running_processes_for_target, RunningProcessEntry};
    use super::*;
    use installer::process_identity::creation_time;
    use std::{
        fs,
        io::Read,
        os::unix::ffi::OsStrExt,
        path::PathBuf,
        sync::Mutex,
        time::{Duration, Instant},
    };

    fn sample(pid: u32) -> Option<(RunningProcessEntry, u64)> {
        let dir = PathBuf::from("/proc").join(pid.to_string());
        let status = fs::read_to_string(dir.join("status")).ok()?;
        if effective_uid(&status)? != rustix::process::geteuid().as_raw() {
            return None;
        }
        let time = creation_time(pid)?;
        let (name, executable_path) = if let Ok(path) = fs::read_link(dir.join("exe")) {
            let bytes = path.as_os_str().as_bytes();
            let image = Path::new(std::ffi::OsStr::from_bytes(
                bytes.strip_suffix(b" (deleted)").unwrap_or(bytes),
            ));
            let name = image.file_name()?.to_string_lossy().into_owned();
            (name, Some(image.to_owned()))
        } else {
            let comm = fs::read_to_string(dir.join("comm")).ok()?;
            let mut line = Vec::new();
            fs::File::open(dir.join("cmdline"))
                .ok()?
                .take(64 * 1024)
                .read_to_end(&mut line)
                .ok()?;
            (desktop(&comm, &line)?.to_owned(), None)
        };
        (creation_time(pid) == Some(time)).then_some((
            RunningProcessEntry {
                pid,
                name,
                executable_path,
            },
            time,
        ))
    }
    fn snapshot() -> std::io::Result<Vec<(RunningProcessEntry, u64)>> {
        Ok(fs::read_dir("/proc")?
            .filter_map(|p| p.ok()?.file_name().to_str()?.parse().ok())
            .filter_map(sample)
            .collect())
    }
    pub(in crate::process_guard) fn entries() -> Result<Vec<RunningProcessEntry>, String> {
        snapshot()
            .map(|items| items.into_iter().map(|(entry, _)| entry).collect())
            .map_err(|e| e.to_string())
    }
    #[derive(Clone, Eq, PartialEq)]
    struct Scope {
        app: String,
        root: PathBuf,
        processes: Vec<(u32, u64)>,
    }
    struct Review {
        scope: Scope,
        id: String,
        when: Instant,
        approved: bool,
    }
    static REVIEW: Mutex<Option<Review>> = Mutex::new(None);

    fn uncertain(app: &str, root: &Path) -> Option<Scope> {
        let mut processes = Vec::new();
        for (entry, time) in snapshot().ok()? {
            if evaluate_running_processes_for_target(app, Some(root), None, &[entry.as_active()])
                .blocking
            {
                if entry.executable_path.is_some() {
                    return None;
                }
                processes.push((entry.pid, time));
            }
        }
        processes.sort_unstable();
        (!processes.is_empty()).then(|| Scope {
            app: app.to_owned(),
            root: root.to_owned(),
            processes,
        })
    }
    pub fn review(
        app: &str,
        root: &Path,
        ticket: Option<&str>,
    ) -> Result<Option<String>, crate::WorkbenchError> {
        let changed = || crate::WorkbenchError::precondition("进程或安装位置已变化，请重新检查。");
        let scope = uncertain(app, root);
        let mut state = REVIEW.lock().map_err(|_| changed())?;
        if let Some(ticket) = ticket {
            let mut old = state
                .take()
                .filter(|r| {
                    !r.approved
                        && r.id == ticket
                        && Some(&r.scope) == scope.as_ref()
                        && r.when.elapsed() < Duration::from_secs(90)
                })
                .ok_or_else(changed)?;
            old.approved = true;
            old.when = Instant::now();
            *state = Some(old);
            return Ok(None);
        }
        let Some(scope) = scope else {
            return Ok(None);
        };
        let id = tx_engine::next_tx_id("review");
        *state = Some(Review {
            scope,
            id: id.clone(),
            when: Instant::now(),
            approved: false,
        });
        Ok(Some(id))
    }
    pub(in crate::process_guard) fn consume(app: &str, root: &Path) -> bool {
        let Ok(mut state) = REVIEW.lock() else {
            return false;
        };
        if !state
            .as_ref()
            .is_some_and(|r| r.approved && r.scope.app == app && r.scope.root == root)
        {
            return false;
        }
        state.take().is_some_and(|r| {
            r.when.elapsed() < Duration::from_secs(10) && uncertain(app, root) == Some(r.scope)
        })
    }
}
#[cfg(target_os = "linux")]
pub use live::review;
#[cfg(target_os = "linux")]
pub(super) use live::{consume, entries};
#[test]
fn only_same_user_desktop_evidence_can_be_reviewed() {
    assert_eq!(effective_uid("Uid:\t0\t1001\t0\t0\n"), Some(1001));
    assert_eq!(effective_uid("Uid:\t0"), None);
    assert_eq!(
        desktop(
            "antigravity\n",
            b"/opt/Antigravity/antigravity\0--type=renderer"
        ),
        Some("Antigravity")
    );
    assert_eq!(desktop("Codex", b"/usr/bin/codex\0exec\0"), None);
    assert_eq!(desktop("claude", b"/usr/local/bin/claude\0--model\0"), None);
    assert_eq!(
        desktop("chrome", b"chrome\0--user-data-dir=/tmp/Antigravity"),
        None
    );
    assert_eq!(
        desktop(
            "antigravity",
            b"/bin/antigravity\0--user-data-dir=/home/me/.config/Antigravity"
        ),
        Some("Antigravity")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn system_probe_refreshes_linux_review_scope() {
    use super::{ProcessProbe, SystemProcessProbe};
    assert!(SystemProcessProbe.can_refresh_processes());
    assert!(!consume("antigravity", Path::new("/tmp/unknown")));
    assert!(SystemProcessProbe
        .list_active_process_names()
        .unwrap()
        .iter()
        .all(|name| !name.is_empty()));
}

#[test]
fn direct_mounted_appimage_is_desktop_evidence_even_without_a_named_parent() {
    assert_eq!(
        desktop(
            "antigravity",
            b"/tmp/.mount_App009/antigravity\0--type=renderer"
        ),
        Some("Antigravity")
    );
    assert_eq!(
        desktop("antigravity", b"/tmp/.mount_App009/chrome\0--type=renderer"),
        None
    );
    assert_eq!(
        desktop("claude", b"/tmp/.mount_App009/claude\0--print"),
        None
    );
}
