//! Native account status for the active, managed provider. The renderer only sees the DTO below.
use crate::flavor::PortalAccountPolicy;
use crate::portal::PortalClient;
use serde::Serialize;
use std::{
    future::Future,
    pin::Pin,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use ts_rs::TS;
use workbench::{PortalProbeContext, PortalProbeCredential, PortalProbeKind, PortalProbeResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PortalAccountMode {
    Official,
    Direct,
    Live,
    InvalidKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PortalKeyStatus {
    Valid,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PortalAccountStatus {
    pub mode: PortalAccountMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key_status: Option<PortalKeyStatus>,
    pub balance_cny: Option<f64>,
    pub low_balance: bool,
    pub homepage_label: Option<String>,
}

pub type ProbeFuture<'a> = Pin<Box<dyn Future<Output = PortalProbeResult> + Send + 'a>>;
type Probe = dyn for<'a> Fn(&'a str, &'a str, PortalProbeKind) -> ProbeFuture<'a> + Send + Sync;

pub(crate) enum Read {
    Automatic,
    Manual,
    Cached,
}

#[derive(Default)]
struct Session {
    // This marker is derived by the connection engine and never leaves native memory.
    identity: String,
    cached: Option<(Instant, PortalAccountStatus)>,
    cooldown: Duration,
    failures: u32,
    // 404/405/501 describe the configured balance route and last for the application session.
    unsupported: bool,
    // A balance permission denial with an accepted key is specific to the current identity.
    balance_denied: bool,
}

impl Session {
    fn forget_identity(&mut self) {
        self.identity.clear();
        self.cached = None;
        self.failures = 0;
        self.balance_denied = false;
    }

    fn cache(&mut self, reading: Reading) -> PortalAccountStatus {
        self.cooldown = if reading.transient {
            let delay = 60_u64.saturating_mul(1 << self.failures.min(3)).min(300);
            self.failures = self.failures.saturating_add(1);
            Duration::from_secs(delay.max(reading.cooldown.into()))
        } else {
            self.failures = 0;
            Duration::from_secs(reading.cooldown.into())
        };
        self.cached = Some((Instant::now(), reading.status.clone()));
        reading.status
    }
}

struct Reading {
    status: PortalAccountStatus,
    cooldown: u32,
    transient: bool,
}

pub struct PortalAccount {
    pub(crate) policy: PortalAccountPolicy,
    probe: Box<Probe>,
    codex: Mutex<Session>,
    claude: Mutex<Session>,
    antigravity: Mutex<Session>,
    local_cooldown: Option<(std::path::PathBuf, String)>,
}

impl PortalAccount {
    pub fn new(
        policy: PortalAccountPolicy,
        probe: impl for<'a> Fn(&'a str, &'a str, PortalProbeKind) -> ProbeFuture<'a>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        Self {
            policy,
            probe: Box::new(probe),
            codex: Mutex::default(),
            claude: Mutex::default(),
            antigravity: Mutex::default(),
            local_cooldown: None,
        }
    }

    pub(crate) fn enable_local_cooldown(&mut self, root: &std::path::Path, flavor: &str) {
        self.local_cooldown = Some((root.to_owned(), flavor.to_owned()));
    }

    pub(crate) fn system(policy: PortalAccountPolicy) -> Self {
        Self::new(policy, |url, key, kind| {
            Box::pin(workbench::probe_portal_account(url, key, kind))
        })
    }

    pub(crate) async fn profile_balance(&self, url: &str, key: &str) -> Option<f64> {
        match (self.probe)(url, key, PortalProbeKind::Balance).await {
            PortalProbeResult::Balance { amount_cny } if amount_cny.is_finite() => Some(amount_cny),
            _ => None,
        }
    }

    fn status(&self, mode: PortalAccountMode) -> PortalAccountStatus {
        PortalAccountStatus {
            mode,
            key_status: match mode {
                PortalAccountMode::InvalidKey => Some(PortalKeyStatus::Invalid),
                PortalAccountMode::Live => Some(PortalKeyStatus::Valid),
                _ => None,
            },
            balance_cny: None,
            low_balance: false,
            homepage_label: if mode == PortalAccountMode::InvalidKey {
                self.policy.homepage.as_ref().map(|home| home.label.clone())
            } else {
                None
            },
        }
    }

    fn ready(
        &self,
        session: &mut Session,
        context: PortalProbeContext,
    ) -> Result<PortalProbeCredential, PortalAccountStatus> {
        let mode = match context {
            PortalProbeContext::Ready(credential) => return Ok(credential),
            PortalProbeContext::Official => PortalAccountMode::Official,
            PortalProbeContext::MissingKey => PortalAccountMode::InvalidKey,
            PortalProbeContext::Unavailable => PortalAccountMode::Direct,
        };
        session.forget_identity();
        Err(self.status(mode))
    }

    pub(crate) async fn read<F, Fut>(
        &self,
        client: PortalClient,
        intent: Read,
        context: F,
    ) -> PortalAccountStatus
    where
        F: Fn() -> Fut,
        Fut: Future<Output = PortalProbeContext>,
    {
        let requested = Instant::now();
        let session = match client {
            PortalClient::Codex => &self.codex,
            PortalClient::Claude => &self.claude,
            PortalClient::Antigravity => &self.antigravity,
        };
        if self.policy.balance.is_none() && self.policy.validation.is_none() {
            return self.status(PortalAccountMode::Direct);
        }
        let mut session = session.lock().await;
        let credential = match self.ready(&mut session, context().await) {
            Ok(credential) => credential,
            Err(status) => return status,
        };
        if session.identity != credential.identity() {
            session.forget_identity();
            session.identity = credential.identity().to_owned();
        }
        if let Some((at, status)) = &session.cached {
            let automatic_fresh = matches!(intent, Read::Automatic)
                && (status.mode == PortalAccountMode::InvalidKey
                    || at.elapsed() < session.cooldown);
            if matches!(intent, Read::Cached) || automatic_fresh || *at >= requested {
                return status.clone();
            }
        }
        if matches!(intent, Read::Cached) {
            return self.status(PortalAccountMode::Direct);
        }

        let window_probe = if let Some((root, flavor)) = &self.local_cooldown {
            let scope = format!("{flavor}/{client:?}");
            match workbench::PortalProbeCooldown::start(
                root,
                &scope,
                matches!(intent, Read::Manual),
            ) {
                Ok(Some(permit)) => Some(permit),
                _ => return self.status(PortalAccountMode::Direct),
            }
        } else {
            None
        };
        let mut reading = Reading {
            status: self.status(PortalAccountMode::Direct),
            cooldown: 60,
            transient: false,
        };
        let balance = self.policy.balance.as_ref().filter(|b| {
            !session.unsupported
                && !session.balance_denied
                && credential.permits_endpoint(&b.endpoint.url)
        });
        let validation = self
            .policy
            .validation
            .as_ref()
            .filter(|v| credential.permits_endpoint(&v.url));
        let mut check_key = balance.is_none();
        let mut denied = false;
        let mut unsupported = false;
        let mut balance_denied = false;
        if let Some(balance) = balance {
            reading.cooldown = balance.endpoint.cooldown_secs;
            match (self.probe)(
                &balance.endpoint.url,
                credential.key(),
                PortalProbeKind::Balance,
            )
            .await
            {
                PortalProbeResult::Balance { amount_cny } => {
                    reading.status = self.status(PortalAccountMode::Live);
                    reading.status.balance_cny = Some(amount_cny);
                    reading.status.low_balance = amount_cny < balance.low_cny;
                }
                PortalProbeResult::Unsupported => {
                    unsupported = true;
                    check_key = true;
                }
                PortalProbeResult::AuthRejected => {
                    denied = true;
                    check_key = true;
                    reading.transient = true;
                }
                _ => reading.transient = true,
            }
        }

        if let Some(validation) = validation.filter(|_| check_key) {
            if balance.is_some() {
                if let Err(status) = self.check_identity(&mut session, context().await) {
                    return status;
                }
            }
            reading.cooldown = validation.cooldown_secs;
            match (self.probe)(
                &validation.url,
                credential.key(),
                PortalProbeKind::KeyValidation,
            )
            .await
            {
                PortalProbeResult::AuthRejected => {
                    reading.status = self.status(PortalAccountMode::InvalidKey);
                    reading.transient = false;
                }
                PortalProbeResult::KeyAccepted => {
                    reading.status.key_status = Some(PortalKeyStatus::Valid);
                    balance_denied = denied;
                    reading.transient = false;
                }
                _ => reading.transient = true,
            }
        }
        drop(credential);
        if let Err(status) = self.check_identity(&mut session, context().await) {
            return status;
        }
        session.unsupported |= unsupported;
        session.balance_denied |= balance_denied;
        if let Some(permit) = window_probe {
            let _ = permit.finish(reading.cooldown.into(), reading.transient);
        }
        session.cache(reading)
    }

    fn check_identity(
        &self,
        session: &mut Session,
        context: PortalProbeContext,
    ) -> Result<(), PortalAccountStatus> {
        let current = self.ready(session, context)?;
        if session.identity == current.identity() {
            return Ok(());
        }
        session.forget_identity();
        Err(self.status(PortalAccountMode::Direct))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_failures_back_off_and_a_success_resets_the_cooldown() {
        let mut session = Session::default();
        let account = PortalAccount::system(Default::default());
        let reading = |transient, cooldown| Reading {
            status: account.status(PortalAccountMode::Direct),
            cooldown,
            transient,
        };
        for seconds in [60, 120, 240, 300, 300] {
            session.cache(reading(true, 1));
            assert_eq!(session.cooldown, Duration::from_secs(seconds));
        }
        session.cache(reading(false, 17));
        assert_eq!(session.cooldown, Duration::from_secs(17));
        session.cache(reading(true, 3));
        assert_eq!(session.cooldown, Duration::from_secs(60));
    }
}
