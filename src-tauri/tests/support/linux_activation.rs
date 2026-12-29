//! Real session bus, disposable instance ID and native inbox. No system handler.
use cca_app_manager_lib::{
    commands::get_pending_connection_import, connections::ConnectionIpcState, flavor::BuildFlavor,
    with_desktop_protocol,
};
use std::{
    env,
    process::Command,
    time::{Duration, Instant},
};
use tauri::{
    test::{mock_builder, mock_context, noop_assets},
    Manager,
};

const ID: &str = "CCA_TEST_PRIVATE_ACTIVATION";
const LINK: &str = "cca://switch-mode?app=codex&mode=official";

fn forward(id: &str, extra: &[&str]) {
    let mut child = Command::new(env::current_exe().unwrap())
        .env(ID, id)
        .env("XDG_ACTIVATION_TOKEN", "fixture_TIME42")
        .args(["--ozone-platform=wayland", LINK, "--enable-wayland-ime"])
        .args(extra)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("D-Bus forward timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Receiver(std::sync::mpsc::Sender<Vec<String>>);

#[zbus::interface(name = "org.SingleInstance.DBus")]
impl Receiver {
    fn execute_callback(&self, argv: Vec<String>, cwd: String) {
        assert!(cwd.is_empty());
        self.0.send(argv).unwrap();
    }
}

// Inspect a separate delivery before exercising the production listener.
// Otherwise a fallback to the plugin's argv-only transport could pass.
fn check_forwarded_token(id: &str) {
    let id = format!("{id}.capture");
    let name = format!("{id}.SingleInstance");
    let path = format!("/{}", name.replace('.', "/"));
    let (out, input) = std::sync::mpsc::channel();
    let _bus = zbus::blocking::connection::Builder::session()
        .unwrap()
        .serve_at(path.as_str(), Receiver(out))
        .unwrap()
        .name(name.as_str())
        .unwrap()
        .build()
        .unwrap();
    forward(&id, &[]);
    let argv = input.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(
        &argv[1..],
        [
            "--ozone-platform=wayland",
            LINK,
            "--enable-wayland-ime",
            "--xdg-activation-token=fixture_TIME42"
        ]
    );
}

pub fn run() {
    let secondary = env::var(ID).ok();
    let id = secondary
        .clone()
        .unwrap_or_else(|| format!("org.cca.test.delivery.p{}", std::process::id()));
    if secondary.is_none() {
        check_forwarded_token(&id);
    }
    let mut context = mock_context(noop_assets());
    context.config_mut().identifier = id.clone();
    let state = ConnectionIpcState::new(
        BuildFlavor::embedded().clone(),
        Box::new(workbench::SystemVault),
    );
    let app = with_desktop_protocol(mock_builder(), &state)
        .manage(state)
        .build(context)
        .unwrap();
    assert!(secondary.is_none(), "second instance did not forward");
    let pending =
        || serde_json::to_value(get_pending_connection_import(app.state()).unwrap()).unwrap();
    assert!(pending().is_null());
    forward(&id, &[LINK]);
    assert!(pending().is_null());
    forward(&id, &[]);
    let record = pending();
    assert_eq!(record["kind"], "official");
    assert!(record.get("confirmation").is_none());
    assert!(!record.to_string().contains("fixture_TIME42"));
    println!("Linux D-Bus delivery: isolated duplicate refused, single link admitted");
}
