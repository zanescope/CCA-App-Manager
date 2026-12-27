//! Native account status for the active, managed provider. The renderer only sees the DTO below.
use crate::flavor::PortalAccountPolicy;
use crate::portal::PortalClient;
use serde::Serialize;
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::Arc,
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

/// Existing CNY callers receive a number. Other currencies have an
/// explicit unit so old clients cannot present USD as yuan.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, TS)]
#[serde(untagged)]
pub enum ProfileAmount {
    Cny(f64),
    Usd {
        #[serde(rename = "amountUsd")]
        amount_usd: f64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PortalAccountStatus {
    pub mode: PortalAccountMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key_status: Option<PortalKeyStatus>,
    pub balance_cny: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub balance_usd: Option<f64>,
    pub low_balance: bool,
    pub homepage_label: Option<String>,
}

pub type ProbeFuture<'a> = Pin<Box<dyn Future<Output = PortalProbeResult> + Send + 'a>>;
type Probe = dyn for<'a> Fn(&'a str, &'a str, PortalProbeKind) -> ProbeFuture<'a> + Send + Sync;

pub(crate) enum Read {
    /// The local plugin window and Codex sidebar share the same probe policy.
    Automatic,
    Manual,
    /// Reopening the manager or one of its tabs only reads this identity's cache.
    Workbench,
    WorkbenchRefresh,
    Cached,
}

impl Read {
    fn balance_probe(&self, client: PortalClient) -> PortalProbeKind {
        match self {
            Self::Automatic => client.balance_probe("open"),
            Self::Manual => client.balance_probe("manual"),
            Self::Workbench | Self::WorkbenchRefresh | Self::Cached => PortalProbeKind::Balance,
        }
    }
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

#[derive(Default)]
struct SavedBalance {
    attempted: Option<Instant>,
    last_success: Option<ProfileAmount>,
}

impl SavedBalance {
    fn should_query(&self, manual: bool, requested: Instant) -> bool {
        self.attempted.is_none_or(|at| {
            manual && requested.saturating_duration_since(at) >= Duration::from_secs(5)
        })
    }

    fn record(&mut self, result: Option<ProfileAmount>, at: Instant) {
        self.attempted = Some(at);
        self.last_success = result.or(self.last_success);
    }
}

pub struct PortalAccount {
    pub(crate) policy: PortalAccountPolicy,
    probe: Box<Probe>,
    codex: Mutex<Session>,
    claude: Mutex<Session>,
    antigravity: Mutex<Session>,
    // Workbench only. Native identities include the actual credential and route
    // revision in their digest. Neither keys nor identities reach the renderer.
    saved_balances: Mutex<HashMap<String, Arc<Mutex<SavedBalance>>>>,
    balance_credential_read: Mutex<()>,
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
            saved_balances: Mutex::default(),
            balance_credential_read: Mutex::default(),
            local_cooldown: None,
        }
    }

    pub(crate) fn enable_local_cooldown(&mut self, root: &std::path::Path, flavor: &str) {
        self.local_cooldown = Some((root.to_owned(), flavor.to_owned()));
    }

    pub(crate) fn system(policy: PortalAccountPolicy) -> Self {
        let protocol = policy.validation_protocol.clone();
        Self::new(policy, move |url, key, kind| {
            let protocol = protocol.clone();
            Box::pin(async move {
                workbench::probe_portal_account_with_protocol(url, key, kind, protocol.as_deref())
                    .await
            })
        })
    }

    pub(crate) async fn plugin_profile_balance(
        &self,
        url: &str,
        key: &str,
        kind: PortalProbeKind,
        identity: String,
    ) -> Option<(String, Option<ProfileAmount>)> {
        let result = (self.probe)(url, key, kind).await;
        // Withhold the cache identity when access is denied. A restricted
        // balance endpoint alone does not prove the gateway key is invalid.
        if result == PortalProbeResult::AuthRejected {
            return None;
        }
        Some((identity, Self::profile_amount(result)))
    }

    fn profile_amount(result: PortalProbeResult) -> Option<ProfileAmount> {
        match result {
            PortalProbeResult::Balance { amount_cny } if amount_cny.is_finite() => {
                Some(ProfileAmount::Cny(amount_cny))
            }
            PortalProbeResult::BalanceUsd { amount_usd } if amount_usd.is_finite() => {
                Some(ProfileAmount::Usd { amount_usd })
            }
            _ => None,
        }
    }

    pub(crate) async fn saved_profile_balance(
        &self,
        url: &str,
        manual: bool,
        resolve: impl Fn() -> Option<PortalProbeCredential>,
    ) -> Option<(String, Option<ProfileAmount>)> {
        let requested = Instant::now();
        // The first lookup and a returning probe's consent check can race for
        // the same home lock before either knows the other's identity. Queue only
        // the local reads. Never hold this guard across a probe or a cache wait.
        let read = async || {
            let _guard = self.balance_credential_read.lock().await;
            resolve()
        };
        let credential = read().await?;
        let identity = credential.identity().to_owned();
        let entry = self
            .saved_balances
            .lock()
            .await
            .entry(identity.clone())
            .or_default()
            .clone();
        // Serialize only matching identities. A waiter must recheck consent
        // and the current route before it can use the first request's result.
        let (mut cached, credential) = match entry.try_lock() {
            Ok(cached) => (cached, credential),
            Err(_) => {
                drop(credential);
                let cached = entry.lock().await;
                let current = read()
                    .await
                    .filter(|current| current.identity() == identity)?;
                (cached, current)
            }
        };
        if cached.should_query(manual, requested) {
            let amount = Self::profile_amount(
                (self.probe)(url, credential.key(), PortalProbeKind::Balance).await,
            );
            drop(credential);
            if !read()
                .await
                .is_some_and(|current| current.identity() == identity)
            {
                return None;
            }
            cached.record(amount, Instant::now());
        }
        Some((identity, cached.last_success))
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
            balance_usd: None,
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
            if matches!(intent, Read::Cached | Read::Workbench)
                || automatic_fresh
                || *at >= requested
            {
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
                matches!(intent, Read::Manual | Read::WorkbenchRefresh),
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
                intent.balance_probe(client),
            )
            .await
            {
                PortalProbeResult::BalanceUsd { amount_usd } if amount_usd.is_finite() => {
                    reading.status = self.status(PortalAccountMode::Live);
                    reading.status.balance_usd = Some(amount_usd);
                }
                PortalProbeResult::Balance { amount_cny } if amount_cny.is_finite() => {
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
    fn only_plugin_windows_tag_account_balance_probes() {
        let client = PortalClient::Codex;
        assert_eq!(
            Read::Automatic.balance_probe(client),
            client.balance_probe("open")
        );
        assert_eq!(
            Read::Manual.balance_probe(client),
            client.balance_probe("manual")
        );
        for intent in [Read::Workbench, Read::WorkbenchRefresh, Read::Cached] {
            assert_eq!(intent.balance_probe(client), PortalProbeKind::Balance);
        }
    }

    #[test]
    fn plugin_balance_denial_revokes_cached_amount_but_transient_failures_keep_identity() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for (outcome, expected) in [
            (PortalProbeResult::AuthRejected, None),
            (PortalProbeResult::Unavailable, Some(("saved".into(), None))),
            (
                PortalProbeResult::Balance { amount_cny: 0.0 },
                Some(("saved".into(), Some(ProfileAmount::Cny(0.0)))),
            ),
            (
                PortalProbeResult::BalanceUsd { amount_usd: -1.0 },
                Some((
                    "saved".into(),
                    Some(ProfileAmount::Usd { amount_usd: -1.0 }),
                )),
            ),
        ] {
            let account = PortalAccount::new(Default::default(), move |_, _, _| {
                Box::pin(async move { outcome })
            });
            assert_eq!(
                rt.block_on(account.plugin_profile_balance(
                    "https://fixture.example/balance",
                    "fixture",
                    PortalClient::Codex.balance_probe("manual"),
                    "saved".into(),
                )),
                expected
            );
        }
    }

    #[test]
    fn saved_balance_has_no_automatic_expiration_and_throttles_manual_attempts() {
        let mut cached = SavedBalance::default();
        let now = Instant::now();
        let later = now + Duration::from_secs(24 * 3600);
        assert!(cached.should_query(false, now));
        cached.record(None, now);
        assert!(!cached.should_query(false, later));
        assert!(!cached.should_query(true, now + Duration::from_millis(4999)));
        assert!(cached.should_query(true, now + Duration::from_secs(5)));
        cached.record(Some(ProfileAmount::Cny(0.0)), now + Duration::from_secs(5));
        assert!(!cached.should_query(true, now)); // queued before the first result
        assert!(!cached.should_query(false, later));
        cached.record(None, later);
        assert_eq!(cached.last_success, Some(ProfileAmount::Cny(0.0)));
        assert_eq!(
            serde_json::to_value(cached.last_success).unwrap(),
            serde_json::json!(0.0)
        );
        cached.record(Some(ProfileAmount::Usd { amount_usd: -1.25 }), later);
        cached.record(None, later);
        assert_eq!(
            serde_json::to_value(cached.last_success).unwrap(),
            serde_json::json!({"amountUsd":-1.25})
        );
        assert!(!cached.should_query(true, later));
    }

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
