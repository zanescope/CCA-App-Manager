//! Run the production IPC handlers, profile selection and session cache against an
//! isolated vault. Only the verifier's already classified upstream reply is scripted;
//! its HTTPS, status and JSON classification have separate real socket regressions.
use super::*;
use cca_app_manager_lib::{
    flavor::{BalanceEndpoint, PortalAccountPolicy, ProbeEndpoint, SupportLink},
    portal_account::PortalAccount,
};
use std::{collections::VecDeque, sync::mpsc, time::Duration};
use workbench::{PortalProbeKind as Kind, PortalProbeResult as Outcome};

const BALANCE: &str = "https://gateway.fixture.test/v1/balance";
const MODELS: &str = "https://gateway.fixture.test/v1/models";
const HOME: &str = "https://account.example.org/home";
const ROTATED: &str = "fixture-rotated-provider-key";

#[test]
fn reopening_a_portal_window_honors_pending_probes_and_backoff_without_storing_accounts() {
    use workbench::PortalProbeCooldown;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let scope = "fixture/codex";
    let start = |manual| PortalProbeCooldown::start(dir, scope, manual).unwrap();
    let first = start(false).unwrap();
    assert!(start(true).is_none(), "parallel windows share one probe");
    drop(first); // The reservation also survives a terminated writer.
    assert!(start(false).is_none());
    for failures in 1..=3 {
        start(true).unwrap().finish(5, true).unwrap();
        assert!(start(false).is_none());
        let record = dir
            .join("portal-probe-schedule")
            .join(format!("{}.json", workbench::sha256_hex(scope.as_bytes())));
        let (next, count): (u64, u8) = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(count, failures);
        assert!(next.saturating_sub(now) >= (60 << (failures - 1)) - 2);
    }
    start(true).unwrap().finish(0, false).unwrap();
    assert!(start(false).is_some());
    assert!(PortalProbeCooldown::start(dir, "fixture/claude", false)
        .unwrap()
        .is_some());
}

type View = tauri::WebviewWindow<MockRuntime>;

fn flavor() -> BuildFlavor {
    let mut flavor = super::portal_cases::locked_fixture();
    flavor.client_portal.as_mut().unwrap().status_enabled = true;
    flavor
}

fn policy() -> PortalAccountPolicy {
    let endpoint = |url: &str| ProbeEndpoint {
        url: url.into(),
        cooldown_secs: 60,
    };
    PortalAccountPolicy {
        balance: Some(BalanceEndpoint {
            endpoint: endpoint(BALANCE),
            low_cny: 10.0,
        }),
        validation: Some(endpoint(MODELS)),
        homepage: Some(SupportLink {
            id: "homepage".into(),
            label: "Fixture account help".into(),
            url: HOME.into(),
        }),
        ..PortalAccountPolicy::default()
    }
}

struct Upstream {
    account: PortalAccount,
    calls: Arc<Mutex<Vec<(Kind, bool)>>>,
}

impl Upstream {
    fn new(policy: PortalAccountPolicy, steps: impl IntoIterator<Item = Outcome>) -> Self {
        let steps = Mutex::new(steps.into_iter().collect::<VecDeque<_>>());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let account = PortalAccount::new(policy, move |url, key, kind| {
            let expected_url = match kind {
                Kind::Balance => BALANCE,
                Kind::KeyValidation => MODELS,
            };
            let valid = url == expected_url && (key == KEY || key == ROTATED);
            recorded.lock().unwrap().push((kind, valid));
            let reply = steps
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Outcome::Unavailable);
            Box::pin(async move { reply })
        });
        Self { account, calls }
    }
}

fn assert_calls(calls: &Mutex<Vec<(Kind, bool)>>, expected: &[Kind]) {
    assert_eq!(
        &*calls.lock().unwrap(),
        &expected
            .iter()
            .map(|kind| (*kind, true))
            .collect::<Vec<_>>()
    );
}

fn get(view: &View, refresh: bool) -> Value {
    let data = invoke(
        view,
        "get_client_portal_status",
        json!({
            "client":"codex","refresh":refresh,
            "url":"https://outside.invalid/forged","apiKey":"forged","mode":"invalidKey"
        }),
    )
    .unwrap();
    assert!(!data.to_string().contains(ROTATED));
    assert!(data.get("url").is_none());
    data
}

fn expected(mode: &str) -> Value {
    let mut status = json!({"mode":mode, "lowBalance":false, "balanceCny":null,
        "homepageLabel": if mode=="invalidKey" { Some("Fixture account help") } else { None }});
    if mode == "invalidKey" {
        status["keyStatus"] = json!("invalid");
    }
    status
}

fn valid_key_without_balance() -> Value {
    let mut status = expected("direct");
    status["keyStatus"] = json!("valid");
    status
}

fn home(view: &View) -> Result<Value, Value> {
    invoke(
        view,
        "activate_client_portal_action",
        json!({
            "client":"codex", "actionId":"homepage", "invalidKey":true,
            "url":"https://outside.invalid/forged", "confirm":true
        }),
    )
}

fn select_provider(view: &View, key: &str) {
    let mut request = selection("gateway.fixture.test");
    request["apiKey"] = key.into();
    assert_eq!(confirm(view, &preview(view, request)).unwrap(), "Provider");
}

fn return_official(view: &View) {
    assert_eq!(
        confirm(view, &preview(view, json!({"kind":"official"}))).unwrap(),
        "Official"
    );
}

#[test]
fn live_balance_threshold_transient_cooldown_and_manual_recovery_never_expose_the_key() {
    let f = Fixture::new();
    let upstream = Upstream::new(
        policy(),
        [
            Outcome::Balance { amount_cny: 4.5 },
            Outcome::Unavailable,
            Outcome::Balance { amount_cny: 10.0 },
        ],
    );
    let (_app, view) = f.with_portal_account(flavor(), Some(upstream.account));
    assert_eq!(get(&view, false), expected("official"));
    assert!(home(&view).is_err());
    select_provider(&view, KEY);
    let config = fs::read(f.home.join("config.toml")).unwrap();
    let audit = fs::read(f.root.join("audit.jsonl")).unwrap();
    let public = invoke(&view, "get_build_flavor", json!({}))
        .unwrap()
        .to_string();
    for private in [BALANCE, MODELS, HOME] {
        assert!(!public.contains(private));
    }
    f.memory.fail_slot.store(true, Ordering::SeqCst);
    assert_eq!(get(&view, false), expected("direct"));
    f.memory.fail_slot.store(true, Ordering::SeqCst);
    assert!(home(&view).is_err());
    assert_calls(&upstream.calls, &[]);
    let low = json!({"mode":"live","keyStatus":"valid","lowBalance":true,"balanceCny":4.5,"homepageLabel":null});
    assert_eq!(get(&view, false), low);
    assert_eq!(get(&view, false), low);
    assert!(home(&view).is_err());
    assert_calls(&upstream.calls, &[Kind::Balance]);
    assert_eq!(get(&view, true), expected("direct"));
    assert_eq!(get(&view, false), expected("direct"));
    assert!(home(&view).is_err());
    assert_calls(&upstream.calls, &[Kind::Balance, Kind::Balance]);
    assert_eq!(
        get(&view, true),
        json!({"mode":"live","keyStatus":"valid","lowBalance":false,"balanceCny":10.0,"homepageLabel":null})
    );
    assert_calls(
        &upstream.calls,
        &[Kind::Balance, Kind::Balance, Kind::Balance],
    );
    assert!(f.opened.lock().unwrap().is_empty());
    assert!(fs::read(f.home.join("config.toml")).unwrap() == config);
    assert!(fs::read(f.root.join("audit.jsonl")).unwrap() == audit);
    for privacy in [true, false] {
        // invoke checks every successful response and every rejection for the synthetic API key and OAuth.
        let logs = invoke(&view, "export_audit_logs", json!({"privacyMode":privacy})).unwrap();
        assert!(!logs.to_string().contains(MODELS) && !logs.to_string().contains(BALANCE));
    }
}

#[test]
fn restricted_balance_requires_independent_key_rejection_and_old_homepage_access_expires() {
    let f = Fixture::new();
    let upstream = Upstream::new(
        policy(),
        [
            Outcome::AuthRejected,
            Outcome::KeyAccepted,
            Outcome::AuthRejected,
            Outcome::Balance { amount_cny: 27.0 },
        ],
    );
    let (_app, view) = f.with_portal_account(flavor(), Some(upstream.account));
    select_provider(&view, KEY);
    assert_eq!(get(&view, false), valid_key_without_balance());
    assert!(home(&view).is_err());
    assert_calls(&upstream.calls, &[Kind::Balance, Kind::KeyValidation]);
    // This provider allows API usage without access to the balance route.
    assert_eq!(get(&view, true), expected("invalidKey"));
    assert_eq!(get(&view, false), expected("invalidKey"));
    home(&view).expect("homepage must open when key is confirmed invalid");
    assert_calls(
        &upstream.calls,
        &[Kind::Balance, Kind::KeyValidation, Kind::KeyValidation],
    );
    select_provider(&view, ROTATED);
    assert!(home(&view).is_err());
    assert_eq!(get(&view, false)["mode"], "live");
    return_official(&view);
    assert_eq!(get(&view, true), expected("official"));
    assert!(home(&view).is_err());
    assert_calls(
        &upstream.calls,
        &[
            Kind::Balance,
            Kind::KeyValidation,
            Kind::KeyValidation,
            Kind::Balance,
        ],
    );
    assert_eq!(*f.opened.lock().unwrap(), [HOME]);
    let audit = fs::read_to_string(f.root.join("audit.jsonl")).unwrap();
    assert!([KEY, OAUTH, ROTATED].iter().all(|s| !audit.contains(s)));
}

#[test]
fn unsupported_balance_stays_open_circuit_and_unknown_key_responses_stay_direct() {
    let f = Fixture::new();
    let upstream = Upstream::new(
        policy(),
        [
            Outcome::Unsupported,
            Outcome::Unavailable,
            Outcome::AuthRejected,
            Outcome::KeyAccepted,
        ],
    );
    let (_app, view) = f.with_portal_account(flavor(), Some(upstream.account));
    select_provider(&view, KEY);
    assert_eq!(get(&view, false), expected("direct"));
    assert_eq!(get(&view, false), expected("direct"));
    assert!(home(&view).is_err());
    assert_eq!(get(&view, true), expected("invalidKey"));
    home(&view).expect("homepage must open when key is confirmed invalid");
    assert_eq!(get(&view, true), valid_key_without_balance());
    assert!(home(&view).is_err());
    assert_calls(
        &upstream.calls,
        &[
            Kind::Balance,
            Kind::KeyValidation,
            Kind::KeyValidation,
            Kind::KeyValidation,
        ],
    );
}

#[test]
fn missing_or_cross_origin_evidence_never_grants_a_forged_homepage() {
    for (validation, balance, expected_requests) in [
        (None, BALANCE, vec![Kind::Balance]),
        (
            Some("https://other.fixture.test/v1/models"),
            BALANCE,
            vec![Kind::Balance],
        ),
        (
            Some(MODELS),
            "https://other.fixture.test/v1/balance",
            vec![Kind::KeyValidation],
        ),
        (None, "https://gateway.fixture.test:8443/balance", vec![]),
    ] {
        let f = Fixture::new();
        let mut p = policy();
        p.validation = validation.map(|s| ProbeEndpoint {
            url: s.into(),
            cooldown_secs: 60,
        });
        p.balance.as_mut().unwrap().endpoint.url = balance.into();
        let outcome = if expected_requests == [Kind::KeyValidation] {
            Outcome::KeyAccepted
        } else {
            Outcome::AuthRejected
        };
        let upstream = Upstream::new(p, [outcome]);
        let (_app, view) = f.with_portal_account(flavor(), Some(upstream.account));
        select_provider(&view, KEY);
        let expected_direct = if expected_requests == [Kind::KeyValidation] {
            valid_key_without_balance()
        } else {
            expected("direct")
        };
        assert_eq!(get(&view, false), expected_direct);
        assert!(home(&view).is_err());
        assert_calls(&upstream.calls, &expected_requests);
        let config = f.home.join("config.toml");
        let active = fs::read_to_string(&config).unwrap();
        fs::write(&config, active.replace(KEY, "")).unwrap();
        let mode = if expected_requests.is_empty() {
            "direct"
        } else {
            "invalidKey"
        };
        assert_eq!(get(&view, false), expected(mode));
        assert_eq!(home(&view).is_ok(), mode == "invalidKey");
        fs::write(&config, active).unwrap();
        assert!(home(&view).is_err());
        assert_calls(&upstream.calls, &expected_requests);
    }
}

#[test]
fn switching_official_while_balance_is_in_flight_drops_stale_evidence_before_revalidation() {
    for delayed in [
        Outcome::Balance { amount_cny: 2.0 },
        Outcome::AuthRejected,
        Outcome::Unsupported,
    ] {
        let f = Fixture::new();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let (entered, started) = mpsc::channel();
        let (release, pending) = tokio::sync::oneshot::channel::<()>();
        let pending = Mutex::new(Some(pending));
        let account = PortalAccount::new(policy(), move |url, key, kind| {
            recorded
                .lock()
                .unwrap()
                .push((kind, url == BALANCE && key == KEY));
            let gate = pending.lock().unwrap().take();
            let _ = entered.send(());
            Box::pin(async move {
                if let Some(gate) = gate {
                    let _ = gate.await;
                    delayed
                } else {
                    Outcome::Balance { amount_cny: 21.0 }
                }
            })
        });
        let (_app, view) = f.with_portal_account(flavor(), Some(account));
        select_provider(&view, KEY);
        std::thread::scope(|scope| {
            let reading = scope.spawn(|| get(&view, true));
            started.recv_timeout(Duration::from_secs(20)).unwrap();
            return_official(&view);
            release.send(()).unwrap();
            assert_eq!(reading.join().unwrap(), expected("official"));
        });
        assert!(home(&view).is_err());
        assert_calls(&calls, &[Kind::Balance]);
        select_provider(&view, KEY);
        assert_eq!(get(&view, false)["balanceCny"], 21.0);
        assert_calls(&calls, &[Kind::Balance, Kind::Balance]);
    }
}

#[test]
fn manual_balance_only_uses_active_saved_credentials_and_honors_privacy() {
    let f = Fixture::new();
    let upstream = Upstream::new(policy(), [Outcome::Balance { amount_cny: 12.34 }]);
    let (_app, view) = f.with_portal_account(flavor(), Some(upstream.account));
    select_provider(&view, KEY);
    let profiles = invoke(&view, "list_connection_profiles", json!({"client":"codex"})).unwrap();
    let id = profiles[0]["id"].as_str().unwrap();
    let query = |profile: &str| {
        invoke(&view,"query_profile_balance",json!({"client":"codex","profileId":profile,"url":"https://other.invalid","apiKey":"untrusted"})).unwrap()
    };
    let privacy =
        |hidden: bool| invoke(&view, "set_privacy_mode", json!({"privacyMode":hidden})).unwrap();
    privacy(true);
    assert!(query(id).is_null());
    privacy(false);
    assert!(query("unknown").is_null());
    assert_eq!(query(id), json!(12.34));
    return_official(&view);
    assert!(query(id).is_null());
    assert_calls(&upstream.calls, &[Kind::Balance]);
}
