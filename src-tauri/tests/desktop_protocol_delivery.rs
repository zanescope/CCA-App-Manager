//! An isolated Windows instance receives real launches via the plugin's native
//! window message. No system protocol association or installed client is needed.
#[cfg(windows)]
mod windows {
    use cca_app_manager_lib::{
        commands::get_pending_connection_import, connections::ConnectionIpcState,
        flavor::BuildFlavor, with_desktop_protocol,
    };
    use serde_json::Value;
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
    use windows_sys::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_NOREMOVE};

    const ROLE: &str = "CCA_TEST_PROTOCOL_DELIVERY_ROLE";
    const INSTANCE: &str = "CCA_TEST_PROTOCOL_DELIVERY_INSTANCE";
    const EVENT: &str = "cca://connection-import";
    const OFFICIAL: &str = "cca://switch-mode?app=codex&mode=official";
    const SAVED: &str = "cca://switch-mode?app=codex&mode=provider";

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
            wait(
                launch("primary", id.as_ref(), &[OFFICIAL]),
                Duration::from_secs(45),
            );
            println!("Windows cold and forwarded protocol activations passed");
            return;
        };
        let id = env::var_os(INSTANCE).unwrap();
        let mut context = mock_context(noop_assets());
        context.config_mut().identifier = id.to_str().unwrap().into();
        let inbox = ConnectionIpcState::new(
            BuildFlavor::embedded().clone(),
            Box::new(workbench::SystemVault),
        );
        let app = with_desktop_protocol(mock_builder(), &inbox)
            .manage(inbox)
            .build(context)
            .unwrap();
        // A secondary process exits from the single-instance plugin, before any UI is built.
        assert_eq!(role, "primary");
        assert_eq!(pending(&app)["kind"], "official");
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

fn main() {
    #[cfg(windows)]
    windows::run();
}
