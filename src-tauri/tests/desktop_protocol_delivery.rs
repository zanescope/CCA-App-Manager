//! An isolated Windows instance receives real launches via the plugin's native
//! window message. No system protocol association or installed client is needed.
#[cfg(windows)]
mod windows {
    use cca_app_manager_lib::{
        commands::get_pending_connection_import, connections::ConnectionIpcState,
        flavor::BuildFlavor, with_desktop_protocol,
    };
    use serde_json::{json, Value};
    use std::{
        env,
        ffi::OsStr,
        mem::MaybeUninit,
        os::windows::process::CommandExt,
        process::{Child, Command},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    use tauri::{
        test::{mock_builder, mock_context, noop_assets, MockRuntime},
        App, Listener, Manager, WebviewWindowBuilder,
    };
    use windows_sys::Win32::UI::{
        Shell::UrlCanonicalizeW,
        WindowsAndMessaging::{PeekMessageW, MSG, PM_NOREMOVE},
    };

    const ROLE: &str = "CCA_TEST_PROTOCOL_DELIVERY_ROLE";
    const INSTANCE: &str = "CCA_TEST_PROTOCOL_DELIVERY_INSTANCE";
    const EVENT: &str = "cca://connection-import";
    const OFFICIAL: &str = "cca://switch-mode?app=codex&mode=official";
    const SAVED: &str = "cca://switch-mode?app=codex&mode=provider";
    const CLAUDE_STATUS: &str =
        "cca://portal?flavor=ProtocolTest&portal=test-portal&app=claude&action=account_status";
    const CODEX_STATUS: &str =
        "cca://portal?flavor=ProtocolTest&portal=test-portal&app=codex&action=account_status";
    const CODEX_OFFICIAL_PREVIEW: &str =
        "cca://portal?flavor=ProtocolTest&portal=test-portal&app=codex&action=switch_official";

    fn shell_uri(raw: &str) -> String {
        let input: Vec<_> = raw.encode_utf16().chain([0]).collect();
        let mut output = [0u16; 1024];
        let mut length = output.len() as u32;
        // SAFETY: input is NUL-terminated and length is the capacity of the output buffer.
        let result =
            unsafe { UrlCanonicalizeW(input.as_ptr(), output.as_mut_ptr(), &mut length, 0) };
        assert_eq!(result, 0);
        let url = String::from_utf16(&output[..length as usize]).unwrap();
        assert_eq!(url, raw.replacen('?', "/?", 1));
        url
    }

    fn launch(role: &str, id: &OsStr, args: &[&str]) -> Child {
        Command::new(env::current_exe().unwrap())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .env(ROLE, role)
            .env(INSTANCE, id)
            .args(args)
            .spawn()
            .unwrap()
    }

    fn wait(mut child: Child, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let mut message = MaybeUninit::<MSG>::uninit();
            // SAFETY: PeekMessageW dispatches synchronous messages to this
            // thread's native instance window. Its output buffer is valid.
            unsafe {
                PeekMessageW(
                    message.as_mut_ptr(),
                    std::ptr::null_mut(),
                    0,
                    0,
                    PM_NOREMOVE,
                )
            };
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "activation fixture exited with {status}");
                return;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("timed out waiting for the protocol delivery fixture");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn pending(app: &App<MockRuntime>) -> Value {
        serde_json::to_value(get_pending_connection_import(app.state()).unwrap()).unwrap()
    }

    pub fn run() {
        let Some(role) = env::var_os(ROLE) else {
            let id = format!("org.cca.test.protocol.p{}", std::process::id());
            // Keep the original cold activation, then start a separate instance with the
            // exact URI form Windows hands the registered handler for a portal link.
            wait(
                launch(
                    "cold-official",
                    format!("{id}.official").as_ref(),
                    &[OFFICIAL],
                ),
                Duration::from_secs(45),
            );
            wait(
                launch("primary", id.as_ref(), &[&shell_uri(CLAUDE_STATUS)]),
                Duration::from_secs(45),
            );
            println!("Windows cold and forwarded protocol activations passed");
            return;
        };
        let id = env::var_os(INSTANCE).unwrap();
        let mut context = mock_context(noop_assets());
        context.config_mut().identifier = id.to_str().unwrap().into();
        let mut flavor = BuildFlavor::embedded().clone();
        flavor.flavor_id = "ProtocolTest".into();
        flavor.client_portal = Some(serde_json::from_value(json!({
            "portalId": "test-portal", "displayName": "Protocol Test", "statusEnabled": true,
            "allowedPortalHosts": [], "defaultOptIn": false,
            "clients": {"codex": true, "claude": true, "antigravity": false},
            "actions": [{"kind":"manager_deep_link", "id":"switch_official", "label":"Official"}]
        })).unwrap());
        let inbox = ConnectionIpcState::new(flavor, Box::new(workbench::SystemVault));
        let app = with_desktop_protocol(mock_builder(), &inbox)
            .manage(inbox)
            .build(context)
            .unwrap();
        // A secondary process exits from the single-instance plugin, before any UI is built.
        if role == "cold-official" {
            assert_eq!(pending(&app)["kind"], "official");
            assert!(pending(&app).get("previewOnOpen").is_none());
            return;
        }
        assert_eq!(role, "primary");
        let cold = pending(&app);
        assert_eq!(cold["kind"], "portalStatus");
        assert_eq!(cold["client"], "claude-desktop");
        let main = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let other = WebviewWindowBuilder::new(&app, "other", Default::default())
            .build()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let wrong = tx.clone();
        other.listen(EVENT, move |_| {
            let _ = wrong.send(String::from("wrong-window"));
        });
        main.listen(EVENT, move |e| {
            let _ = tx.send(e.payload().to_owned());
        });
        for (url, client) in [(CODEX_STATUS, "codex"), (CLAUDE_STATUS, "claude-desktop")] {
            wait(
                launch("secondary", &id, &[&shell_uri(url)]),
                Duration::from_secs(12),
            );
            assert_eq!(rx.try_recv().unwrap(), "null");
            assert!(rx.try_recv().is_err());
            let navigation = pending(&app);
            assert_eq!(navigation["kind"], "portalStatus");
            assert_eq!(navigation["client"], client);
            assert!(navigation.get("confirmation").is_none());
        }
        wait(
            launch("secondary", &id, &[&shell_uri(CODEX_OFFICIAL_PREVIEW)]),
            Duration::from_secs(12),
        );
        assert_eq!(rx.try_recv().unwrap(), "null");
        assert!(rx.try_recv().is_err());
        let official = pending(&app);
        assert_eq!(official["client"], "codex");
        assert_eq!(official["kind"], "official");
        assert_eq!(official["previewOnOpen"], true);
        assert!(official.get("confirmation").is_none());
        wait(launch("secondary", &id, &[SAVED]), Duration::from_secs(12));
        assert_eq!(rx.try_recv().unwrap(), "null");
        assert!(rx.try_recv().is_err());
        let saved = pending(&app);
        assert_eq!(saved["kind"], "savedProvider");
        // An extra argument cannot be mistaken for a supported activation.
        wait(
            launch("secondary", &id, &[OFFICIAL, "--confirm"]),
            Duration::from_secs(12),
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(pending(&app), saved);
        wait(
            launch(
                "secondary",
                &id,
                &["cca://switch-mode?app=codex&mode=official&apiKey=private-fixture-value"],
            ),
            Duration::from_secs(12),
        );
        assert_eq!(rx.try_recv().unwrap(), "null");
        assert!(rx.try_recv().is_err());
        let rejected = pending(&app);
        assert_eq!(rejected["kind"], "rejected");
        assert!(!rejected.to_string().contains("private-fixture-value"));
    }
}

#[cfg(target_os = "linux")]
#[path = "support/linux_activation.rs"]
mod linux_activation;

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::args().any(|arg| arg == "--check-linux-activation")
        || std::env::var_os("CCA_TEST_PRIVATE_ACTIVATION").is_some()
    {
        linux_activation::run();
    }
    #[cfg(windows)]
    windows::run();
}
