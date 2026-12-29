//! A single, process-local capability for the latest checked release.
//! Rechecking invalidates previous results before any asynchronous I/O.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{ManagerUpdateAsset, ManagerUpdateCheckReport, WorkbenchError};

const TICKET_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
pub(super) struct Ticket {
    pub generation: u64,
    pub version: String,
    pub asset: ManagerUpdateAsset,
    flavor: String,
    platform: String,
    issued: Instant,
    exported_name: Option<String>,
    lease: Option<std::sync::Arc<std::fs::File>>,
}

fn stale() -> WorkbenchError {
    WorkbenchError::precondition("管理器更新信息已变更或过期，请重新检查并校验安装包。")
}

impl Ticket {
    fn valid(&self, flavor: &str) -> bool {
        self.flavor == flavor
            && self.platform == crate::installer_trust::manager_platform()
            && self.issued.elapsed() < TICKET_TTL
    }
}

#[derive(Default)]
struct State {
    generation: u64,
    ticket: Option<Ticket>,
    // Pages remain available even if a release has no installer for this ABI.
    page: Option<(String, String, Instant)>,
}

#[derive(Default)]
pub(crate) struct UpdateTickets(Mutex<State>);

impl UpdateTickets {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, WorkbenchError> {
        self.0.lock().map_err(|_| stale())
    }

    pub(super) fn begin_check(&self) -> Result<u64, WorkbenchError> {
        let mut state = self.lock()?;
        state.generation = state.generation.checked_add(1).ok_or_else(stale)?;
        state.ticket = None;
        state.page = None;
        Ok(state.generation)
    }

    pub(super) fn checked(
        &self,
        generation: u64,
        flavor: &str,
        report: &ManagerUpdateCheckReport,
    ) -> Result<(), WorkbenchError> {
        let mut state = self.lock()?;
        if state.generation != generation {
            return Err(stale());
        }
        if !flavor.eq_ignore_ascii_case(crate::default_flavor_id())
            && report.asset.as_ref().is_some_and(|asset| {
                let upstream = format!("{}/download/", super::DEFAULT_MANAGER_RELEASE_PAGE_URL);
                asset
                    .download_url
                    .to_ascii_lowercase()
                    .starts_with(&upstream.to_ascii_lowercase())
            })
        {
            state.ticket = None;
            return Err(WorkbenchError::precondition(
                "当前构建不能使用默认仓库的管理器安装包。",
            ));
        }
        state.page = Some((
            flavor.to_owned(),
            report.release_url.clone(),
            Instant::now(),
        ));
        state.ticket = report
            .asset
            .as_ref()
            .filter(|asset| report.has_update && asset.sha256.is_some())
            .map(|asset| Ticket {
                generation,
                version: report.latest_version.clone(),
                asset: asset.clone(),
                flavor: flavor.to_owned(),
                platform: report.platform.clone(),
                issued: Instant::now(),
                exported_name: None,
                lease: None,
            });
        Ok(())
    }

    pub(super) fn release_page(&self, flavor: &str) -> Result<Option<String>, WorkbenchError> {
        Ok(self
            .lock()?
            .page
            .as_ref()
            .filter(|(owner, _, when)| owner == flavor && when.elapsed() < TICKET_TTL)
            .map(|(_, url, _)| url.clone()))
    }

    pub(super) fn download(
        &self,
        flavor: &str,
        asset: &ManagerUpdateAsset,
    ) -> Result<Ticket, WorkbenchError> {
        self.lock()?
            .ticket
            .as_ref()
            .filter(|t| t.valid(flavor) && t.asset == *asset)
            .cloned()
            .ok_or_else(stale)
    }

    pub(super) fn pin_download(
        &self,
        generation: u64,
        path: &std::path::Path,
    ) -> Result<(), WorkbenchError> {
        let lease = crate::download::package_cache::pin_archive(path)?;
        let mut state = self.lock()?;
        let ticket = state
            .ticket
            .as_mut()
            .filter(|t| t.generation == generation && t.issued.elapsed() < TICKET_TTL)
            .ok_or_else(stale)?;
        ticket.lease = Some(std::sync::Arc::new(lease));
        Ok(())
    }

    pub(crate) fn expire(&self) {
        if let Ok(mut state) = self.lock() {
            if state
                .ticket
                .as_ref()
                .is_some_and(|t| t.issued.elapsed() >= TICKET_TTL)
            {
                state.ticket = None;
            }
        }
    }

    pub(super) fn verified(&self, generation: u64, name: &str) -> Result<(), WorkbenchError> {
        let mut state = self.lock()?;
        let ticket = state
            .ticket
            .as_mut()
            .filter(|t| t.generation == generation && t.issued.elapsed() < TICKET_TTL)
            .ok_or_else(stale)?;
        ticket.exported_name = Some(name.to_owned());
        ticket.issued = Instant::now();
        Ok(())
    }

    pub(super) fn take_for_launch(
        &self,
        flavor: &str,
        name: &str,
        sha: &str,
    ) -> Result<Ticket, WorkbenchError> {
        self.lock()?
            .ticket
            .take_if(|t| {
                t.valid(flavor)
                    && t.exported_name.as_deref() == Some(name)
                    && t.asset.sha256.as_deref() == Some(sha)
            })
            .ok_or_else(stale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> ManagerUpdateCheckReport {
        ManagerUpdateCheckReport {
            current_version: "1.0.0".into(),
            latest_version: "2.0.0".into(),
            has_update: true,
            platform: crate::installer_trust::manager_platform(),
            release_url: "https://updates.example.org/releases".into(),
            release_name: None,
            published_at: None,
            release_notes: None,
            checked_source_url: "https://updates.example.org/latest.json".into(),
            asset: Some(ManagerUpdateAsset {
                file_name: "setup.exe".into(),
                download_url: "https://updates.example.org/setup.exe".into(),
                size_bytes: 25,
                sha256: Some("b".repeat(64)),
            }),
        }
    }

    #[test]
    fn dedicated_channel_cannot_issue_a_ticket_for_an_upstream_manager_binary() {
        let tickets = UpdateTickets::default();
        let mut report = sample();
        report.asset.as_mut().unwrap().download_url = format!(
            "{}/download/v2.0.0/setup.exe",
            super::super::DEFAULT_MANAGER_RELEASE_PAGE_URL
        );
        let generation = tickets.begin_check().unwrap();
        assert!(tickets.checked(generation, "Dedicated", &report).is_err());
        assert!(tickets
            .download("Dedicated", report.asset.as_ref().unwrap())
            .is_err());
        tickets
            .checked(generation, crate::default_flavor_id(), &report)
            .unwrap();
        tickets
            .download(crate::default_flavor_id(), report.asset.as_ref().unwrap())
            .unwrap();
    }

    #[test]
    fn invalid_github_api_paths_do_not_become_custom_update_endpoints() {
        for path in [
            "user",
            "repos/org/repo/issues",
            "repos/org/bad%2Frepo/releases/latest",
            "repos/org/repo/releases/assets/123",
        ] {
            assert!(
                super::super::normalize_manager_update_url(
                    Some(&format!("https://api.github.com/{path}")),
                    installer::AddressPolicy::PublicHttps,
                )
                .is_err(),
                "{path}"
            );
        }
    }

    #[test]
    fn launch_requires_exact_download_and_expires_on_recheck_or_use() {
        let tickets = UpdateTickets::default();
        let mut report = sample();
        let asset = report.asset.clone().unwrap();
        let sha = asset.sha256.as_deref().unwrap();
        let initial = tickets.begin_check().unwrap();
        tickets.checked(initial, "A", &report).unwrap();
        assert!(tickets.download("B", &asset).is_err());
        let mut tampered = asset.clone();
        tampered.size_bytes += 1;
        assert!(tickets.download("A", &tampered).is_err());
        tampered = asset.clone();
        tampered.download_url.push('x');
        assert!(tickets.download("A", &tampered).is_err());
        assert!(tickets.take_for_launch("A", "setup.exe", sha).is_err());
        let bound = tickets.download("A", &asset).unwrap();
        tickets.verified(bound.generation, "setup-2.exe").unwrap();
        assert!(tickets.take_for_launch("A", "setup.exe", sha).is_err());
        assert!(tickets.take_for_launch("A", "setup-2.exe", "bad").is_err());
        assert!(tickets.take_for_launch("B", "setup-2.exe", sha).is_err());
        assert_eq!(
            tickets
                .take_for_launch("A", "setup-2.exe", sha)
                .unwrap()
                .version,
            "2.0.0"
        );
        assert!(tickets.take_for_launch("A", "setup-2.exe", sha).is_err());
        let next = tickets.begin_check().unwrap();
        tickets.checked(next, "A", &report).unwrap();
        tickets.lock().unwrap().ticket.as_mut().unwrap().issued -= TICKET_TTL;
        assert!(tickets.download("A", &asset).is_err());
        assert!(tickets.verified(next, "setup.exe").is_err());
        let last = tickets.begin_check().unwrap();
        assert!(tickets.checked(next, "A", &report).is_err());
        report.asset = None;
        tickets.checked(last, "A", &report).unwrap();
        assert!(tickets.download("A", &asset).is_err());
        report = sample();
        report.platform = "other-architecture".into();
        tickets.checked(last, "A", &report).unwrap();
        assert!(tickets.download("A", &asset).is_err());
    }
}
