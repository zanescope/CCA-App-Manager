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

#[cfg(any(test, target_os = "linux"))]
mod permits {
    use crate::WorkbenchError;
    use std::{
        collections::HashMap,
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };
    #[derive(Clone)]
    pub(super) struct Scope {
        pub(super) app: String,
        root: Option<PathBuf>,
        pub(super) processes: Vec<(u32, u64)>,
    }
    impl Scope {
        pub(super) fn new(app: &str, root: Option<&Path>, processes: Vec<(u32, u64)>) -> Self {
            Self {
                app: app.into(),
                root: root.map(Path::to_owned),
                processes,
            }
        }
        pub(super) fn covers(
            &self,
            app: &str,
            root: Option<&Path>,
            pid: u32,
            start: u64,
            verified: bool,
        ) -> bool {
            !verified
                && self.app == app
                && self.root.as_deref() == root
                && self.processes.contains(&(pid, start))
        }
    }
    struct Entry {
        scope: Scope,
        when: Instant,
        approved: bool,
    }
    #[derive(Default)]
    pub(super) struct Permits(HashMap<String, Entry>);
    fn changed() -> WorkbenchError {
        WorkbenchError::precondition("进程、安装位置或确认已变化，请重新检查。")
    }
    impl Permits {
        fn insert(&mut self, scope: Scope, approved: bool) -> String {
            self.0
                .retain(|_, item| item.when.elapsed() < Duration::from_secs(90));
            if self.0.len() >= 32 {
                if let Some(oldest) = self
                    .0
                    .iter()
                    .min_by_key(|(_, v)| v.when)
                    .map(|(k, _)| k.clone())
                {
                    self.0.remove(&oldest);
                }
            }
            let id = uuid::Uuid::new_v4().simple().to_string();
            self.0.insert(
                id.clone(),
                Entry {
                    scope,
                    when: Instant::now(),
                    approved,
                },
            );
            id
        }
        pub(super) fn issue(&mut self, scope: Scope) -> String {
            self.insert(scope, false)
        }
        pub(super) fn approve(
            &mut self,
            id: &str,
            current: Scope,
        ) -> Result<Option<String>, WorkbenchError> {
            let old = self.0.remove(id).ok_or_else(changed)?;
            if old.approved
                || old.when.elapsed() >= Duration::from_secs(90)
                || old.scope.app != current.app
                || old.scope.root != current.root
                || current
                    .processes
                    .iter()
                    .any(|p| !old.scope.processes.contains(p))
            {
                return Err(changed());
            }
            // Already exited: retry through the normal probe, without any exception.
            Ok((!current.processes.is_empty()).then(|| self.insert(current, true)))
        }
        pub(super) fn take(
            &mut self,
            id: &str,
            connection: Option<&str>,
        ) -> Result<Scope, WorkbenchError> {
            let entry = self.0.get(id).ok_or_else(changed)?;
            if !entry.approved
                || entry.when.elapsed() >= Duration::from_secs(90)
                || match connection {
                    None => entry.scope.root.is_none(),
                    Some(app) => entry.scope.root.is_some() || entry.scope.app != app,
                }
            {
                return Err(changed());
            }
            Ok(self.0.remove(id).ok_or_else(changed)?.scope)
        }
    }

    #[test]
    fn an_expired_challenge_or_approval_never_authorizes_a_connection_retry() {
        let mut permits = Permits::default();
        let scope = Scope::new("antigravity", None, vec![(17, 120)]);
        let stale = permits.issue(scope.clone());
        permits.0.get_mut(&stale).unwrap().when -= Duration::from_secs(91);
        assert!(permits.approve(&stale, scope.clone()).is_err());

        let challenge = permits.issue(scope.clone());
        let approval = permits.approve(&challenge, scope.clone()).unwrap().unwrap();
        permits.0.get_mut(&approval).unwrap().when -= Duration::from_secs(91);
        assert!(permits.take(&approval, Some("antigravity")).is_err());
        let new = permits.issue(scope.clone());
        let changed = Scope::new("antigravity", None, vec![(17, 121)]);
        assert!(permits.approve(&new, changed).is_err());

        let retry = permits.issue(scope.clone());
        let approved = permits.approve(&retry, scope).unwrap().unwrap();
        assert!(permits.take(&approved, Some("antigravity")).is_ok());
        assert!(permits.take(&approved, Some("antigravity")).is_err());
    }
}
#[cfg(target_os = "linux")]
mod live {
    use super::super::{evaluate_running_processes_for_target, RunningProcessEntry};
    use super::*;
    use installer::process_identity::creation_time;
    use std::{fs, io::Read, os::unix::ffi::OsStrExt, path::PathBuf, sync::Mutex};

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
    use super::super::{connection_cli, ActiveProcessInfo, ProcessProbe};
    use super::permits::{Permits, Scope};
    use crate::WorkbenchError;
    static REVIEWS: std::sync::LazyLock<Mutex<Permits>> = std::sync::LazyLock::new(Mutex::default);

    fn changed() -> WorkbenchError {
        WorkbenchError::precondition("进程或安装位置已变化，请重新检查。")
    }
    pub fn review(
        app: &str,
        root: Option<&Path>,
        ticket: Option<&str>,
    ) -> Result<Option<String>, WorkbenchError> {
        if !matches!(app, "codex" | "claude" | "antigravity") {
            return Err(changed());
        }
        let mut pids = vec![];
        for (entry, time) in snapshot()? {
            if evaluate_running_processes_for_target(app, root, None, &[entry.as_active()]).blocking
            {
                if entry.executable_path.is_some() {
                    return if ticket.is_some() {
                        Err(changed())
                    } else {
                        Ok(None)
                    };
                }
                pids.push((entry.pid, time));
            }
        }
        let scope = Scope::new(app, root, pids);
        let mut state = REVIEWS.lock().map_err(|_| changed())?;
        match ticket {
            Some(id) => state.approve(id, scope),
            None if scope.processes.is_empty() => Ok(None),
            None => Ok(Some(state.issue(scope))),
        }
    }

    // The approval lives on one explicit IPC call. Background scans and
    // concurrent operations always use the original, unfiltered system probe.
    pub(in crate::process_guard) struct Reviewed(Scope);
    pub(in crate::process_guard) fn claim(
        id: &str,
        connection: Option<&str>,
    ) -> Result<Reviewed, WorkbenchError> {
        REVIEWS
            .lock()
            .map_err(|_| changed())?
            .take(id, connection)
            .map(Reviewed)
    }
    impl Reviewed {
        fn observed(
            &self,
            app: &str,
            root: Option<&Path>,
        ) -> Result<Vec<ActiveProcessInfo>, String> {
            Ok(snapshot()
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter_map(|(entry, start)| {
                    let covered =
                        self.0
                            .covers(app, root, entry.pid, start, entry.executable_path.is_some())
                            && entry.name.eq_ignore_ascii_case(app);
                    (!covered).then(|| entry.as_active())
                })
                .collect())
        }
    }
    impl ProcessProbe for Reviewed {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            super::super::list_system_process_names()
        }
        fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
            super::super::list_system_processes_with_paths()
        }
        fn list_for_operation(
            &self,
            app: &str,
            root: Option<&Path>,
        ) -> Result<Vec<ActiveProcessInfo>, String> {
            self.observed(app, root)
        }
        fn list_connection_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
            let mut active = self.observed(&self.0.app, None)?;
            connection_cli::include_hosted_clients(&mut active)?;
            Ok(active)
        }
        fn can_refresh_processes(&self) -> bool {
            true
        }
    }

    #[test]
    fn deleted_fixture_is_still_identified_by_its_original_path_and_start_time() {
        let temp = tempfile::tempdir().unwrap();
        let exe = temp.path().join("antigravity");
        fs::copy("/bin/sleep", &exe).unwrap();
        let mut child = std::process::Command::new(&exe).arg("15").spawn().unwrap();
        let pid = child.id();
        let before = sample(pid);
        fs::remove_file(&exe).unwrap();
        let after = sample(pid);
        let _ = child.kill();
        child.wait().unwrap();
        let (entry, time) = after.unwrap();
        assert_eq!(before.unwrap().1, time);
        assert_eq!(entry.executable_path.as_deref(), Some(exe.as_path()));
    }
}
#[cfg(target_os = "linux")]
pub use live::review;
#[cfg(target_os = "linux")]
pub(super) use live::{claim, entries, Reviewed};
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
    assert!(claim("unknown", None).is_err());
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

#[cfg(test)]
mod review_tests {
    use super::permits::*;
    use std::path::Path;
    #[test]
    fn an_approval_only_follows_its_explicit_retry_and_all_rechecks_in_that_retry() {
        let mut table = Permits::default();
        let root = Path::new("/fixture");
        let scope = Scope::new("antigravity", Some(root), vec![(42, 99)]);
        let first = table.issue(scope.clone());
        let second = table.issue(scope.clone());
        let id = table.approve(&first, scope.clone()).unwrap().unwrap();
        assert!(table.take("background", None).is_err());
        let retry = table.take(&id, None).unwrap();
        assert!(table.take(&id, None).is_err());
        for _ in 0..2 {
            assert!(retry.covers("antigravity", Some(root), 42, 99, false));
        }
        assert!(!retry.covers("antigravity", Some(root), 42, 100, false));
        assert!(!retry.covers("antigravity", Some(root), 42, 99, true));
        assert!(!retry.covers("codex", Some(root), 42, 99, false));
        assert!(!retry.covers("antigravity", Some(Path::new("/second")), 42, 99, false));
        assert!(!retry.covers("antigravity", None, 42, 99, false));
        let empty = Scope::new("antigravity", Some(root), Vec::new());
        assert!(table.approve(&second, empty).unwrap().is_none());
        let connection = Scope::new("antigravity", None, vec![(1, 9)]);
        let challenge = table.issue(connection.clone());
        assert!(table.take(&challenge, Some("antigravity")).is_err());
        let id = table.approve(&challenge, connection).unwrap().unwrap();
        assert!(table.take(&id, None).is_err());
        assert!(table.take(&id, Some("claude")).is_err());
        assert!(table.take(&id, Some("antigravity")).is_ok());
    }
}
