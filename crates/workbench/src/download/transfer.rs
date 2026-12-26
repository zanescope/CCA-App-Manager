//! Keep one content lock and one progress ID across pauses and Range probes.
use super::*;
use crate::operation_guard::DownloadAction;
use installer::downloader::{discard_partial_download, partial_download_size, ResumePolicy};
use installer::InstallerError;
use tokio::sync::mpsc::UnboundedReceiver;

pub(super) struct Routes {
    sources: Vec<CatalogSource>,
    automatic: bool,
}

impl Routes {
    /// Only transport changes. The verified catalog entry determines every
    /// candidate URL, the byte count, hash, package identity and install mode.
    pub(super) fn new(
        selected: CatalogSource,
        mut candidates: Vec<CatalogSource>,
        automatic: bool,
        mirrors: &[String],
    ) -> Self {
        let mut sources = vec![selected];
        candidates.sort_by_key(|s| s.priority);
        for candidate in candidates {
            let github = is_github_hosted_url(&candidate.url);
            let mut add = |prefix| {
                if let Ok(url) = resolve_with_mirror_prefix(&candidate.url, prefix) {
                    if !sources.iter().any(|s| s.url == url) {
                        sources.push(CatalogSource {
                            url,
                            ..candidate.clone()
                        });
                    }
                }
            };
            add(None);
            // Never send a private source or a non-GitHub link to a proxy.
            if github {
                for mirror in mirrors {
                    add(Some(mirror.as_str()));
                }
            }
        }
        Self { sources, automatic }
    }
}

fn retained() -> WorkbenchError {
    WorkbenchError::new(ErrorCode::OperationCancelled, "已保留下载进度。")
}

async fn wait_for_action(
    guard: &OperationPhaseGuard<'_>,
    rx: &mut UnboundedReceiver<DownloadAction>,
    state: &str,
    offset: u64,
    total: u64,
) -> Result<DownloadAction, WorkbenchError> {
    guard.transition(OperationPhase::Downloading)?;
    guard.download_status(state, offset, total);
    tokio::select! {
        biased;
        _ = guard.token().cancelled() => Err(WorkbenchError::cancelled()),
        action = rx.recv() => match (state, action) {
            ("confirm-restart", Some(DownloadAction::Restart)) => Ok(DownloadAction::Restart),
            ("confirm-switch", Some(DownloadAction::TryOthers)) => Ok(DownloadAction::TryOthers),
            ("paused" | "retry", Some(DownloadAction::Resume)) => Ok(DownloadAction::Resume),
            _ => Err(retained()),
        }
    }
}

pub(super) async fn transfer(
    entry: &CatalogAppEntry,
    staging: &Path,
    id: &str,
    options: DownloadOptions,
    guard: &OperationPhaseGuard<'_>,
    routes: Routes,
) -> Result<DownloadedArtifact, WorkbenchError> {
    let result = run(entry, staging, id, options, guard, routes).await;
    if guard.token().is_cancelled() {
        discard_partial_download(staging, id)?;
        return Err(WorkbenchError::cancelled());
    }
    result
}

async fn run(
    entry: &CatalogAppEntry,
    staging: &Path,
    id: &str,
    mut options: DownloadOptions,
    guard: &OperationPhaseGuard<'_>,
    mut routes: Routes,
) -> Result<DownloadedArtifact, WorkbenchError> {
    let mut commands = guard.download_controls();
    let total = entry.size_bytes;
    let mut attempt = entry.clone();
    let mut index = 0;
    let mut automatic = routes.automatic;
    let mut unknown = false;
    let mut retried = false;
    let mut restart = None;
    let mut first_full = None;
    let mut prioritize = true;
    loop {
        guard.checkpoint()?;
        let offset = partial_download_size(staging, id)?;
        if prioritize && automatic {
            route_history::prioritize(staging, &mut routes.sources, offset > 0);
            prioritize = false;
        }
        let restarting = restart.take() == Some(offset) && offset > 0;
        let state = if restarting {
            "restarting"
        } else if index != 0 {
            "switching"
        } else if offset > 0 {
            "resuming"
        } else {
            "connecting"
        };
        guard.download_status(state, offset.min(total), total);
        attempt.sources = vec![routes.sources[index].clone()];
        options.resume_policy = if restarting {
            ResumePolicy::RestartAt(offset)
        } else {
            ResumePolicy::RequireRange
        };
        let first = std::sync::atomic::AtomicBool::new(true);
        let progress = |received, size| {
            if first.swap(false, std::sync::atomic::Ordering::Relaxed) {
                if received < size {
                    let _ = guard.transition(OperationPhase::Downloading);
                }
                let status = if received == size {
                    "verifying"
                } else if received > 0 {
                    "continued"
                } else {
                    "receiving"
                };
                guard.download_status(status, received, size);
            } else if received == size {
                guard.download_status("verifying", received, size);
            } else {
                guard.report_bytes(received, size);
            }
        };
        // Dropping the network future closes its stream and file without running
        // the cancel cleanup. The next attempt reads the actual on-disk offset.
        let started = std::time::Instant::now();
        let result = tokio::select! {
            biased;
            _ = guard.token().cancelled() => return Err(WorkbenchError::cancelled()),
            Some(DownloadAction::Pause) = commands.recv() => None,
            response = download_verified_artifact_controlled(&attempt, staging, id, &options, guard.token(), &progress) => Some(response),
        };
        let source = &routes.sources[index];
        let saved = match result {
            Some(Ok(artifact)) => {
                if artifact.resumed_from_bytes < total {
                    route_history::record(
                        staging,
                        source,
                        started,
                        total - artifact.resumed_from_bytes,
                        true,
                        (artifact.resumed_from_bytes > 0).then_some(true),
                    );
                }
                // A pause accepted during the very last write still gates installation.
                if matches!(commands.try_recv(), Ok(DownloadAction::Pause)) {
                    wait_for_action(guard, &mut commands, "paused", total, total).await?;
                }
                return Ok(artifact);
            }
            None => {
                let bytes = partial_download_size(staging, id)?;
                wait_for_action(guard, &mut commands, "paused", bytes, total).await?;
                index = 0;
                prioritize = true;
                first_full = None;
                unknown = false;
                retried = false;
                continue;
            }
            Some(Err(InstallerError::ResumeUnsupported(bytes))) => {
                route_history::record(staging, source, started, 0, false, Some(false));
                first_full.get_or_insert(index);
                bytes
            }
            Some(Err(error)) => {
                let error = WorkbenchError::from(error);
                if !matches!(error.code, ErrorCode::Network | ErrorCode::Timeout) {
                    return Err(error);
                }
                let bytes = partial_download_size(staging, id)?;
                route_history::record(
                    staging,
                    source,
                    started,
                    bytes.saturating_sub(offset),
                    false,
                    (offset > 0 && bytes > offset).then_some(true),
                );
                if bytes == 0 {
                    // With no progress to lose, the catalog's ordinary retry policy applies.
                    return Err(error);
                }
                if !retried && index == 0 {
                    retried = true;
                    continue;
                }
                // A timeout proves nothing about Range support.
                unknown = true;
                bytes
            }
        };
        if index + 1 < routes.sources.len() {
            if !automatic {
                wait_for_action(guard, &mut commands, "confirm-switch", saved, total).await?;
                automatic = true;
            }
            if index == 0 {
                route_history::prioritize(staging, &mut routes.sources[1..], true);
            }
            index += 1;
            continue;
        }
        if unknown {
            wait_for_action(guard, &mut commands, "retry", saved, total).await?;
            prioritize = true;
            index = 0;
        } else {
            wait_for_action(guard, &mut commands, "confirm-restart", saved, total).await?;
            index = first_full.unwrap_or(0);
            restart = Some(saved);
        }
        retried = false;
        unknown = false;
        first_full = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_guard::OperationStateTracker;

    fn source(url: &str) -> CatalogSource {
        CatalogSource {
            url: url.into(),
            kind: "mirror".into(),
            priority: 1,
            region_hint: None,
        }
    }

    #[test]
    fn fallback_preserves_every_configured_https_mirror_and_rejects_bad_prefixes() {
        let github = source("https://github.com/org/repo/releases/download/test/archive");
        let routes = Routes::new(
            github.clone(),
            vec![github.clone()],
            true,
            &[
                "https://one.example.org".into(),
                "https://one.example.org/".into(),
                "https://127.0.0.1/".into(),
                "http://two.example.org/".into(),
                "https://two.example.org/custom/".into(),
                "https://two.example.org/?q=".into(),
            ],
        );
        assert_eq!(routes.sources.len(), 3);
        assert_eq!(
            routes.sources[1].url,
            format!("https://one.example.org/{}", github.url)
        );
        assert_eq!(
            routes.sources[2].url,
            format!("https://two.example.org/custom/{}", github.url)
        );
    }

    #[test]
    fn resume_routes_share_one_catalog_and_never_proxy_a_non_github_url() {
        let direct = source("https://example.com/package.zip");
        let github = source("https://github.com/org/repo/releases/download/test/abc");
        let routes = Routes::new(
            direct.clone(),
            vec![direct.clone(), github.clone(), github],
            false,
            &[
                "https://gh-proxy.com/".into(),
                "https://unlisted.invalid/".into(),
                "http://unlisted.invalid/".into(),
            ],
        );
        assert!(!routes.automatic);
        assert_eq!(routes.sources.len(), 4);
        assert_eq!(routes.sources[0], direct);
        assert_eq!(
            routes.sources[3].url,
            format!("https://unlisted.invalid/{}", routes.sources[1].url)
        );
        assert_eq!(
            routes.sources[2].url,
            format!("https://gh-proxy.com/{}", routes.sources[1].url)
        );
    }

    #[tokio::test]
    async fn pause_and_confirmation_are_scoped_to_the_live_transfer_and_exact_prompt() {
        let tracker = OperationStateTracker::new();
        let guard = tracker.enter("catalog-download:claude", "", OperationPhase::Downloading);
        let mut rx = guard.download_controls();
        guard.download_status("receiving", 80, 100);
        let id = tracker.snapshot().progress.unwrap().operation_id;
        assert!(!tracker.control_download(&id, "restart", 0));
        assert!(!tracker.control_download("other", "pause", 0));
        assert!(tracker.control_download(&id, "pause", 0));
        assert!(!tracker.control_download(&id, "pause", 0));
        assert_eq!(rx.try_recv().unwrap(), DownloadAction::Pause);
        for (state, action, cmd) in [
            ("paused", "resume", DownloadAction::Resume),
            ("confirm-switch", "try-others", DownloadAction::TryOthers),
            ("retry", "resume", DownloadAction::Resume),
            ("confirm-restart", "restart", DownloadAction::Restart),
        ] {
            let wait = wait_for_action(&guard, &mut rx, state, 80, 100);
            let user = async {
                let p = tracker.snapshot().progress.unwrap();
                assert_eq!(p.completed_bytes, Some(80));
                assert_eq!(p.download_state.as_deref(), Some(state));
                assert!(!tracker.control_download(&id, "restart", p.revision - 1));
                assert!(tracker.control_download(&id, action, p.revision));
                assert!(!tracker.control_download(&id, action, p.revision));
            };
            let (result, _) = tokio::join!(biased; wait, user);
            assert_eq!(result.unwrap(), cmd);
        }
        let (result, _) = tokio::join!(biased;
            wait_for_action(&guard, &mut rx, "confirm-restart", 80, 100),
            async { assert!(tracker.control_download(&id, "keep", 0)); }
        );
        assert_eq!(result.unwrap_err().message, "已保留下载进度。");
        assert!(!guard.token().is_cancelled());
        guard.transition(OperationPhase::Finishing).unwrap();
        assert!(!tracker.control_download(&id, "resume", 0));
        drop(guard);
        assert!(!tracker.control_download(&id, "pause", 0));
    }

    #[tokio::test]
    async fn cancel_while_paused_interrupts_the_wait_without_confirmation() {
        let tracker = OperationStateTracker::new();
        let guard = tracker.enter("catalog-download:codex", "", OperationPhase::Downloading);
        let mut rx = guard.download_controls();
        let (result, _) = tokio::join!(biased;
            wait_for_action(&guard, &mut rx, "paused", 8, 10),
            async {
                let id = tracker.snapshot().progress.unwrap().operation_id;
                tracker.cancel(&id);
                assert!(!tracker.control_download(&id, "resume", 0));
            }
        );
        assert_eq!(result.unwrap_err().code, ErrorCode::OperationCancelled);
        assert!(guard.token().is_cancelled());
    }
}
