use super::*;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use tokio::io::{AsyncBufReadExt, BufReader};

const NONCE: &str = "abcdabcdabcdabcdabcdabcdabcdabcd";
const SECRET: &str = "123456789abcdef0123456789abcdef0";

fn live() -> PortalAccountStatus {
    PortalAccountStatus {
        mode: PortalAccountMode::Live,
        key_status: Some(crate::portal_account::PortalKeyStatus::Valid),
        balance_cny: Some(3.25),
        balance_usd: None,
        low_balance: true,
        homepage_label: Some("fixture private label".into()),
    }
}

fn response(line: &str, nonce: &str) -> serde_json::Value {
    let (tag, body) = line.trim_end_matches('\n').split_once(' ').unwrap();
    let key = hmac::Key::new(hmac::HMAC_SHA256, SECRET.as_bytes());
    hmac::verify(
        &key,
        format!("response\n{nonce}\n{body}").as_bytes(),
        &hex::decode(tag).unwrap(),
    )
    .unwrap();
    serde_json::from_str(body).unwrap()
}

fn signed(prefix: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, SECRET.as_bytes());
    let mac = hmac::sign(&key, format!("request\n{prefix}").as_bytes());
    format!("{prefix} {}\n", hex::encode(mac.as_ref()))
}

async fn assert_signed_privacy_and_balance(preference: &workbench::PrivacyMode, hidden: bool) {
    let service = Service::new(
        SECRET,
        |_| async { Some(live()) },
        || preference.sidebar_hidden(),
    );
    for operation in ["PRIVACY", "READ"] {
        let (mut client, peer) = tokio::io::duplex(512);
        client
            .write_all(signed(&format!("CCA-ACCOUNT/1 {operation} {NONCE}")).as_bytes())
            .await
            .unwrap();
        service.handle(peer).await.unwrap();
        let line = BufReader::new(client)
            .lines()
            .next_line()
            .await
            .unwrap()
            .unwrap();
        let payload = response(&line, NONCE);
        assert_eq!(payload["hidden"], hidden);
        if operation == "READ" {
            assert_eq!(payload["mode"], "live");
            assert_eq!(payload["balanceCny"].as_f64(), (!hidden).then_some(3.25));
            assert_eq!(payload["lowBalance"], !hidden);
        }
    }
}

#[tokio::test]
async fn fresh_process_masks_live_replies_until_it_restores_the_saved_preference() {
    const STATE: &str = "CCA_TEST_SIDEBAR_PRIVACY_RESTART_ROOT";
    const EXPECTED: &str = "CCA_TEST_SIDEBAR_PRIVACY_RESTART_HIDDEN";
    if let Some(root) = std::env::var_os(STATE) {
        let persisted: bool = std::env::var(EXPECTED).unwrap().parse().unwrap();
        let preference = workbench::PrivacyMode::new(std::path::Path::new(&root));
        // The bridge can answer before the main window has mounted, including on a reload.
        assert_signed_privacy_and_balance(&preference, true).await;
        assert_eq!(preference.read().unwrap(), persisted);
        assert_signed_privacy_and_balance(&preference, persisted).await;
        preference.reset_sidebar();
        assert_signed_privacy_and_balance(&preference, true).await;
        assert_eq!(preference.read().unwrap(), persisted);
        assert_signed_privacy_and_balance(&preference, persisted).await;
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let preference = workbench::PrivacyMode::new(root.path());
    for hidden in [true, false] {
        preference.set(hidden).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sidebar_bridge::tests::fresh_process_masks_live_replies_until_it_restores_the_saved_preference"])
            .env(STATE, root.path())
            .env(EXPECTED, hidden.to_string())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[tokio::test]
async fn amounts_and_homepage_are_a_typed_projection_without_labels_or_urls() {
    let public = serde_json::to_value(Projection::new(&live(), false)).unwrap();
    assert_eq!(
        public,
        serde_json::json!({"mode":"live","balanceCny":3.25,"lowBalance":true,"hidden":false,"homepageAvailable":false})
    );
    let mut invalid = live();
    invalid.mode = PortalAccountMode::InvalidKey;
    let shown = serde_json::to_value(Projection::new(&invalid, false)).unwrap();
    assert_eq!(
        shown,
        serde_json::json!({"mode":"invalidKey","balanceCny":null,"lowBalance":false,"hidden":false,"homepageAvailable":true})
    );
    let hidden = serde_json::to_value(Projection::new(&invalid, true)).unwrap();
    assert_eq!(hidden["balanceCny"], serde_json::Value::Null);
    assert_eq!(hidden["lowBalance"], false);
    assert_eq!(hidden["homepageAvailable"], true);
    assert!(!hidden.to_string().contains("fixture"));
    invalid.homepage_label = None;
    assert!(!Projection::new(&invalid, false).homepage_available);
}

#[tokio::test]
async fn locked_distribution_gate_returns_before_touching_home_or_starting_a_listener() {
    let mut flavor = crate::flavor::BuildFlavor::embedded().clone();
    flavor.client_portal = None;
    let app = tauri::test::mock_builder()
        .manage(ConnectionIpcState::new(
            flavor,
            Box::new(workbench::SystemVault),
        ))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    assert!(start(app.handle()).is_none());
}

#[tokio::test]
async fn preview_only_pairing_does_not_enable_account_reads() {
    let mut flavor = BuildFlavor::embedded().clone();
    flavor.flavor_id = "preview-only".into();
    flavor.client_portal = Some(serde_json::from_value(serde_json::json!({
        "portalId":"navigation", "displayName":"Portal", "allowedPortalHosts":[], "defaultOptIn":true,
        "clients":{"codex":true,"claude":false,"antigravity":false}, "presentations":{"codex":"sidebar"},
        "actions":[{"kind":"manager_deep_link","id":"switch_official","label":"切回官方"}]
    })).unwrap());
    assert!(!bridge_portal(&flavor).unwrap().status_enabled);
    let app = tauri::test::mock_builder()
        .manage(ConnectionIpcState::new(
            flavor.clone(),
            Box::new(workbench::SystemVault),
        ))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    for intent in [Read::Manual, Read::Automatic] {
        assert!(read_portal_account(
            PortalClient::Codex,
            intent,
            app.handle(),
            &app.state::<ConnectionIpcState>()
        )
        .await
        .is_err());
    }
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.presentations.codex = None;
    assert!(bridge_portal(&flavor).is_none());
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.presentations.codex = Some(PortalPresentation::Sidebar);
    portal.actions.clear();
    assert!(bridge_portal(&flavor).is_none());
}

#[tokio::test]
async fn bounded_protocol_rejects_bad_version_nonce_commands_and_trailing_data() {
    let key = hmac::Key::new(hmac::HMAC_SHA256, SECRET.as_bytes());
    let good = signed(&format!("CCA-ACCOUNT/1 READ {NONCE}"));
    for request_text in [
        signed(&format!("CCA-ACCOUNT/2 READ {NONCE}")),
        signed(&format!("CCA-ACCOUNT/1 OTHER {NONCE}")),
        format!("{good}?\n"),
        signed(&format!("CCA-ACCOUNT/1 PRIVACY {}", NONCE.to_uppercase())),
        signed(&format!("CCA-ACCOUNT/1 READ {}", "a".repeat(80))),
        good.trim_end().to_owned(),
        good.replace('\n', "\r\n"),
    ] {
        assert!(request(&mut request_text.as_bytes(), &key).await.is_none());
    }
    let service = Service::new(
        SECRET,
        |_| async { panic!("incomplete frame triggered account read") },
        || true,
    );
    let (mut client, server) = tokio::io::duplex(128);
    client.write_all(b"CCA-ACCOUNT/1 READ ").await.unwrap();
    assert!(
        timeout(HANDSHAKE + Duration::from_secs(2), service.handle(server))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn unpaired_caller_cannot_read_or_refresh_an_account_or_observe_privacy() {
    let service = Service::new(
        SECRET,
        |_| async { panic!("unpaired account read") },
        || panic!("unpaired privacy read"),
    );
    let wrong = hmac::Key::new(hmac::HMAC_SHA256, b"different registration");
    let key = hmac::Key::new(hmac::HMAC_SHA256, SECRET.as_bytes());
    for verb in ["READ", "REFRESH", "PRIVACY"] {
        let prefix = format!("CCA-ACCOUNT/1 {verb} {NONCE}");
        let other = hmac::sign(&wrong, format!("request\n{prefix}").as_bytes());
        let reflected = hmac::sign(&key, format!("response\n{NONCE}\n{prefix}").as_bytes());
        let changed = signed(&prefix).replace(NONCE, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        for frame in [
            format!("{prefix}\n"),
            format!("{prefix} {}\n", hex::encode(other.as_ref())),
            format!("{prefix} {}\n", hex::encode(reflected.as_ref())),
            changed,
        ] {
            let (mut client, server) = tokio::io::duplex(512);
            client.write_all(frame.as_bytes()).await.unwrap();
            client.shutdown().await.unwrap();
            assert!(service.handle(server).await.is_none());
            let mut reply = Vec::new();
            client.read_to_end(&mut reply).await.unwrap();
            assert!(reply.is_empty());
        }
    }
}

#[tokio::test]
async fn in_flight_privacy_switch_masks_the_same_signed_reply_and_heartbeat_skips_account_access() {
    let hidden = Arc::new(AtomicBool::new(false));
    let count = Arc::new(AtomicUsize::new(0));
    let go = Arc::new(tokio::sync::Notify::new());
    let waiting = Arc::new(tokio::sync::Notify::new());
    let service = Arc::new(Service::new(
        SECRET,
        {
            let count = count.clone();
            let go = go.clone();
            let waiting = waiting.clone();
            move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                let go = go.clone();
                let waiting = waiting.clone();
                async move {
                    waiting.notify_one();
                    go.notified().await;
                    Some(live())
                }
            }
        },
        {
            let hidden = hidden.clone();
            move || hidden.load(Ordering::SeqCst)
        },
    ));
    let (mut client, server) = tokio::io::duplex(512);
    let query = {
        let s = service.clone();
        tokio::spawn(async move { s.handle(server).await })
    };
    client
        .write_all(signed(&format!("CCA-ACCOUNT/1 REFRESH {NONCE}")).as_bytes())
        .await
        .unwrap();
    waiting.notified().await;
    hidden.store(true, Ordering::SeqCst);
    let (mut heartbeat, server) = tokio::io::duplex(512);
    heartbeat
        .write_all(signed(&format!("CCA-ACCOUNT/1 PRIVACY {NONCE}")).as_bytes())
        .await
        .unwrap();
    service.handle(server).await.unwrap();
    let line = BufReader::new(heartbeat)
        .lines()
        .next_line()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response(&line, NONCE), serde_json::json!({"hidden":true}));
    go.notify_one();
    query.await.unwrap().unwrap();
    let line = BufReader::new(client)
        .lines()
        .next_line()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        response(&line, NONCE),
        serde_json::json!({"mode":"live","balanceCny":null,"lowBalance":false,"hidden":true,"homepageAvailable":false})
    );
    let (tag, body) = line.split_once(' ').unwrap();
    let key = hmac::Key::new(hmac::HMAC_SHA256, SECRET.as_bytes());
    assert!(hmac::verify(
        &key,
        format!("response\n{}\n{body}", "a".repeat(32)).as_bytes(),
        &hex::decode(tag).unwrap()
    )
    .is_err());
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn overlapping_instances_own_only_their_current_flavor_locator_and_leave_no_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let a_id = "cca-portal-111111111111111111111111";
    let b_id = "cca-portal-222222222222222222222222";
    let dir = temp.path().join(".cca-app-manager/portal-bridge");
    let a = locator::Registration::publish(temp.path(), a_id, SECRET).unwrap();
    let b = locator::Registration::publish(temp.path(), b_id, SECRET).unwrap();
    let newer = locator::Registration::publish(temp.path(), a_id, NONCE).unwrap();
    let file = dir.join(format!("{a_id}.json"));
    drop(a);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&file).unwrap()).unwrap(),
        serde_json::json!({"version":1,"instance":NONCE})
    );
    drop(b);
    assert!(!dir.join(format!("{b_id}.json")).exists());
    assert!(file.is_file());
    drop(newer);
    assert!(!file.exists());
}

#[cfg(unix)]
#[test]
fn unix_shared_directory_and_symlinks_fail_closed() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".cca-app-manager");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(locator::Registration::publish(temp.path(), "test", SECRET).is_err());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    symlink(temp.path(), dir.join("portal-bridge")).unwrap();
    assert!(locator::Registration::publish(temp.path(), "test", SECRET).is_err());
}

#[cfg(windows)]
#[test]
fn windows_private_acl_rejects_world_readable_locator_and_writable_directory() {
    let home = tempfile::tempdir().unwrap();
    let id = "cca-portal-000000000000000000000001";
    let guard = locator::Registration::publish(home.path(), id, SECRET).unwrap();
    let dir = home.path().join(".cca-app-manager/portal-bridge");
    let file = dir.join(format!("{id}.json"));
    let icacls =
        std::path::Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/icacls.exe");
    let allow = |path: &std::path::Path, access: &str| {
        let result = std::process::Command::new(&icacls)
            .arg(path)
            .arg("/grant")
            .arg(access)
            .output()
            .unwrap();
        assert!(result.status.success());
    };
    windows::private_acl(&file).unwrap();
    allow(&file, "*S-1-1-0:R");
    assert!(windows::private_acl(&file).is_err());
    assert!(locator::Registration::publish(home.path(), id, NONCE).is_err());
    allow(&dir, "*S-1-1-0:F");
    assert!(windows::private_directory(&dir).is_err());
    assert!(locator::Registration::publish(home.path(), "other", NONCE).is_err());
    drop(guard);
}

#[tokio::test(flavor = "multi_thread")]
async fn production_node_reader_authenticates_local_socket_and_rejects_wrong_flavor() {
    let temp = tempfile::tempdir().unwrap();
    let id = "cca-portal-765432107654321076543210";
    let mut random = [0; 16];
    SystemRandom::new().fill(&mut random).unwrap();
    let instance = hex::encode(random);
    let tag = instance_tag(id, &instance);
    let listener = endpoint::Listener::bind(&tag[..32]).unwrap();
    let _registration = locator::Registration::publish(temp.path(), id, &instance).unwrap();
    let wrong_id = "cca-portal-000000000000000000000000";
    let _misplaced = locator::Registration::publish(temp.path(), wrong_id, &instance).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let service = Arc::new(Service::new(
        &instance,
        {
            let count = count.clone();
            move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                async { Some(live()) }
            }
        },
        || false,
    ));
    let server = tokio::spawn(serve(listener, service));
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/portal_package/sidebar/account.cjs");
    let home = temp.path().to_owned();
    let values = tokio::task::spawn_blocking(move || {
        [id, wrong_id].map(|bridge_id| {
            let script = "const {read}=require(process.argv[1]); (async()=>{const id=process.argv[2]; console.log(JSON.stringify([await read(id,'privacy'),await read(id,'read')]));})().catch(()=>process.exit(1))";
            let result = std::process::Command::new("node").args(["-e", script])
                .arg(&file).arg(bridge_id).env("USERPROFILE",&home).env("HOME",&home).output().unwrap();
            assert!(result.status.success());
            serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
        })
    }).await.unwrap();
    server.abort();
    assert_eq!(values[0][0]["value"], serde_json::json!({"hidden":false}));
    assert_eq!(
        values[0][1]["value"],
        serde_json::json!({"mode":"live","balanceCny":3.25,"lowBalance":true,"hidden":false,"homepageAvailable":false})
    );
    let session = values[0][0]["session"].as_str().unwrap();
    assert_eq!(session.len(), 64);
    assert_ne!(session, instance);
    assert_eq!(values[0][1]["session"], session);
    assert_eq!(values[1], serde_json::json!([null, null]));
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

// Run the real publisher and the packaged Node reader under the same private HOME.
// Never change the test runner's environment or use the user's credential store.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a status-enabled Codex sidebar build and Node"]
fn macos_sidebar_publishes_on_first_launch_and_restart() {
    use std::{fs, process::Command};
    const PHASE: &str = "CCA_TEST_SIDEBAR_PROFILE_PHASE";
    let Some(phase) = std::env::var_os(PHASE) else {
        let home = tempfile::Builder::new()
            .prefix("cca-sidebar-test-")
            .tempdir()
            .unwrap();
        for phase in ["first", "restart"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "sidebar_bridge::tests::macos_sidebar_publishes_on_first_launch_and_restart",
                ])
                .env(PHASE, phase)
                .env("HOME", home.path())
                .env("CFFIXED_USER_HOME", home.path())
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{phase}: {stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    };
    let home = std::env::home_dir().unwrap();
    assert_eq!(home.parent(), Some(std::env::temp_dir().as_path()));
    assert!(home
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("cca-sidebar-test-"));
    assert!(phase == "first" || phase == "restart");
    let flavor = BuildFlavor::embedded().clone();
    let portal = bridge_portal(&flavor).expect("Codex sidebar disabled");
    assert!(portal.status_enabled);
    let id = package_name(&flavor, &portal.portal_id);
    let dir = home.join(".cca-app-manager/portal-bridge");
    let file = dir.join(format!("{id}.json"));
    assert_eq!(dir.exists(), phase == "restart");
    assert!(!file.exists());

    struct NoVault;
    impl workbench::CredentialVault for NoVault {
        fn get(
            &self,
            _: &str,
        ) -> Result<Option<workbench::SecretBytes>, workbench::ConnectionError> {
            panic!("unexpected vault read")
        }
        fn put(&self, _: &str, _: &[u8]) -> Result<(), workbench::ConnectionError> {
            panic!("unexpected vault write")
        }
        fn remove(&self, _: &str) -> Result<(), workbench::ConnectionError> {
            panic!("unexpected vault delete")
        }
    }
    let app = tauri::test::mock_builder()
        .manage(ConnectionIpcState::new(flavor, Box::new(NoVault)))
        .manage(workbench::PrivacyMode::new(&home.join("shared")))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let bridge = start(app.handle()).expect("sidebar did not publish");
    let reader = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/portal_package/sidebar/account.cjs");
    let check = |expected: bool| {
        let script = r#"const {read} = require(process.argv[1]);
          read(process.argv[2], "privacy").then(reply => {
            if (reply?.value?.hidden !== (process.argv[3] === "true")) process.exitCode = 1;
          }).catch(() => process.exitCode = 2);"#;
        assert!(Command::new("node")
            .args(["-e", script])
            .arg(&reader)
            .arg(&id)
            .arg(expected.to_string())
            .status()
            .unwrap()
            .success());
    };
    let privacy = app.state::<workbench::PrivacyMode>();
    check(true);
    assert_eq!(privacy.read().unwrap(), phase == "first");
    if phase == "first" {
        privacy.set(false).unwrap();
    }
    check(false);
    let record: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let tag = instance_tag(&id, record["instance"].as_str().unwrap());
    let socket = std::path::Path::new("/tmp")
        .join(format!("cca-acct-{}", rustix::process::geteuid().as_raw()))
        .join(format!("{}.sock", &tag[..32]));
    assert!(socket.exists());
    drop(bridge);
    assert!(!file.exists());
    let deadline = Instant::now() + Duration::from_secs(3);
    while socket.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!socket.exists());
}

#[test]
fn dollar_projection_omits_amount_when_private_and_never_copies_the_yuan_warning() {
    let mut status = live();
    status.balance_cny = None;
    status.balance_usd = Some(-3.25);
    let visible = serde_json::to_value(Projection::new(&status, false)).unwrap();
    assert_eq!(visible["balanceUsd"], -3.25);
    assert_eq!(visible["lowBalance"], false);
    assert!(visible["balanceCny"].is_null());
    let hidden = serde_json::to_value(Projection::new(&status, true)).unwrap();
    assert!(hidden.get("balanceUsd").is_none());
    status.balance_cny = Some(2.);
    let ambiguous = serde_json::to_value(Projection::new(&status, false)).unwrap();
    assert!(ambiguous["balanceCny"].is_null() && ambiguous.get("balanceUsd").is_none());
}
