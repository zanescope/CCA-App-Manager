//! Production verification UI in WebView2 or an opt-in WKWebView process.
#![cfg(any(windows, all(target_os = "macos", feature = "macos-webview-test")))]

#[path = "support/verification_desktop.rs"]
mod desktop;
#[path = "support/deep_verify_loopback.rs"]
mod loopback;

use cca_app_manager_lib::{
    audit_store::AuditStore, coordinator::OperationCoordinator, path_guard::PathGuard,
    process_guard::ProcessProbe, AppState, SharedStateRoot,
};
use serde_json::Value;
use std::{
    fs,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{Listener, WebviewWindow};

struct Stopped;
impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

fn evaluate(window: &WebviewWindow, expression: &str) -> Value {
    let (tx, rx) = mpsc::sync_channel(1);
    window
        .eval_with_callback(expression, move |value| {
            let _ = tx.send(value);
        })
        .unwrap();
    let encoded = rx.recv_timeout(Duration::from_secs(8)).unwrap();
    serde_json::from_str(&encoded).unwrap()
}

fn wait_until(window: &WebviewWindow, expression: &str) {
    let until = Instant::now() + Duration::from_secs(15);
    while evaluate(window, expression) != true {
        assert!(
            Instant::now() < until,
            "unmet WebView assertion: {expression}"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

fn click(window: &WebviewWindow, label: &str, exact: bool) {
    let selector = if exact {
        "b.textContent.trim() === name"
    } else {
        "b.textContent.includes(name)"
    };
    let script = format!(
        r#"(() => {{
        const name = {label:?};
        const button = [...document.querySelectorAll('button')].find(b=>b.getClientRects().length && !b.matches(':disabled') && ({selector}));
        if (button) button.click();
        return !!button;
    }})()"#
    );
    wait_until(window, &script);
}

fn verify(window: &WebviewWindow, endpoint: &str, count: &AtomicUsize) {
    click(window, "高级工具", true);
    click(window, "模型核验", true);
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    other.set_nonblocking(true).unwrap();
    let other_url = format!("http://{}/old", other.local_addr().unwrap());
    let key = loopback::KEY;
    let fields = format!(
        r#"(() => {{
        const base = document.querySelector('input[id$="-base-url"]');
        const apiKey = document.querySelector('input[id$="-api-key"][type=password]');
        const entry = [...document.querySelectorAll('label')].find(i=>i.textContent.trim()==='模型标识')?.querySelector('input');
        if([base,apiKey,entry].some(el=>!el?.getClientRects().length || el.matches(':disabled'))) return false;
        const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set;
        for(const [el,val] of [[base,{other_url:?}],[apiKey,'old-origin-only'],[entry,'fixture-model']]){{
            set.call(el,val); el.dispatchEvent(new Event('input',{{bubbles:true}}));
        }}
        return true;
    }})()"#
    );
    wait_until(window, &fields);
    let change = |selector: &str, value: &str| {
        let edit = format!(
            r#"(() => {{
            const el = document.querySelector({selector:?});
            if (!el || el.matches(':disabled')) return false;
            Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(el,{value:?});
            el.dispatchEvent(new Event('input',{{bubbles:true}}));
            return true;
        }})()"#
        );
        wait_until(window, &edit);
    };
    let base = "input[id$='-base-url']";
    wait_until(
        window,
        "document.querySelector('input[id$=\"-api-key\"]').value==='old-origin-only'",
    );
    change(base, endpoint);
    wait_until(
        window,
        r#"document.querySelector('input[id$="-api-key"]').value==='' &&
        [...document.querySelectorAll('button')].some(b=>b.textContent.trim()==='开始核验' && b.disabled)"#,
    );
    change("input[id$='-api-key']", key);
    assert_eq!(evaluate(window, "(()=>{const x=[...document.querySelectorAll('label')].find(l=>l.textContent.includes('Token 计量'));x?.querySelector('input')?.click();return !!x;})()"),true);
    click(window, "查看请求预算", true);
    wait_until(window,"document.querySelector('[aria-label=\"深度核验请求预算\"]')?.textContent.includes('最多 2 次请求')===true");
    wait_until(
        window,
        r#"(() => {
        const row = document.querySelector('[aria-label="深度核验请求预算"] li')?.textContent;
        return row?.includes('预估输入 8,704 Token') && row.includes('输出上限 128 Token');
    })()"#,
    );
    assert_eq!(count.load(Ordering::Acquire), 0);
    click(window, "确认预算并核验", true);
    // The workbench itself keeps the window and lets the user navigate during the request.
    click(window, "开始使用", false);
    wait_until(window, "document.querySelector('nav [aria-current=page]')?.textContent.includes('开始使用')===true");
    click(window, "高级工具", true);
    click(window, "模型核验", true);
    wait_until(window,"document.querySelector('[aria-label=\"深度核验结果\"]')?.textContent.includes('生成总输入 63')===true");
    assert_eq!(count.load(Ordering::Acquire), 2);
    assert_eq!(
        evaluate(
            window,
            r#"document.querySelector('input[id$="-api-key"][type=password]')?.value??null"#
        ),
        ""
    );
    assert_eq!(
        evaluate(
            window,
            &format!("!document.body.innerText.includes({key:?})")
        ),
        true
    );
    change(base, &other_url);
    wait_until(
        window,
        r#"!document.querySelector('[aria-label="深度核验结果"]')"#,
    );
    assert_eq!(
        other.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

// Only the MSVC build links the application's resource into test executables.
#[cfg(all(windows, target_env = "msvc"))]
#[test]
fn windows_test_host_loads_the_application_icon() {
    for size in [16, 32, 48, 64] {
        let image = tauri::image::Image::from_icon_resource(
            tauri::utils::platform::WINDOWS_APP_ICON_RESOURCE_ID,
            size,
            size,
        )
        .expect("Windows must load the bundled icon from this test executable");
        assert_eq!((image.width(), image.height()), (size, size));
        let (pixels, remainder) = image.rgba().as_chunks::<4>();
        assert!(remainder.is_empty());
        assert!(pixels.iter().any(|pixel| pixel[3] != 0));
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires built frontend and Windows WebView2; run with tauri/custom-protocol"]
fn windows_verification_uses_native_budget_confirmation_and_report() {
    run_verification();
}

/// Both macOS WebView scenarios use an empty credential store, even when a
/// developer runs the test from a session with an unlocked login keychain.
#[cfg(target_os = "macos")]
pub(crate) fn isolated_connections(
    flavor: cca_app_manager_lib::flavor::BuildFlavor,
) -> cca_app_manager_lib::connections::ConnectionIpcState {
    use workbench::{ConnectionError, CredentialVault, SecretBytes};

    struct EmptyVault;
    impl CredentialVault for EmptyVault {
        fn get(&self, _: &str) -> Result<Option<SecretBytes>, ConnectionError> {
            Ok(None)
        }
        fn put(&self, _: &str, _: &[u8]) -> Result<(), ConnectionError> {
            panic!("unexpected vault put")
        }
        fn remove(&self, _: &str) -> Result<(), ConnectionError> {
            panic!("unexpected vault remove")
        }
    }

    cca_app_manager_lib::connections::ConnectionIpcState::new(flavor, Box::new(EmptyVault))
}

pub fn run_verification() {
    assert!(!tauri::is_dev(), "the WebView must load bundled assets");
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let audit = base.join("audit.jsonl");
    let shared = base.join("shared");
    workbench::PrivacyMode::new(&shared).set(false).unwrap();
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared),
            PathGuard::empty(),
            AuditStore::open(audit.clone()),
            "m3b-desktop-fixture",
        ),
        process_probe: Box::new(Stopped),
    };
    #[cfg(windows)]
    let profile = base.join("webview2");
    let mut context = tauri::generate_context!();
    #[cfg(all(windows, target_env = "msvc"))]
    assert!(
        context.default_window_icon().is_some(),
        "the WebView must have the same default icon as the manager"
    );
    context.config_mut().identifier = format!("org.cca.test.verification.p{}", std::process::id());
    context.config_mut().app.windows.clear();
    let (result_tx, result_rx) = mpsc::channel();
    let builder = tauri::Builder::default();
    #[cfg(windows)]
    let builder = builder.any_thread();
    // A second Builder::setup would replace production progress event registration.
    #[cfg(windows)]
    let builder = cca_app_manager_lib::configure(builder, state);
    #[cfg(target_os = "macos")]
    let builder = cca_app_manager_lib::configure_with_connections(
        builder,
        state,
        isolated_connections(cca_app_manager_lib::flavor::BuildFlavor::embedded().clone()),
    );
    let app = builder.build(context).unwrap();
    #[cfg(target_os = "macos")]
    let background = std::env::args().any(|arg| arg == "--background");
    #[cfg(target_os = "macos")]
    let app = if background {
        let mut app = app;
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        app
    } else {
        app
    };
    let mut start = Some(move |app: &tauri::AppHandle| -> tauri::Result<()> {
        let (progress_tx, progress_rx) = mpsc::sync_channel(1);
        app.listen("cca://operation-progress", move |event| {
            let progress: Value = serde_json::from_str(event.payload()).unwrap();
            if progress["operationKind"] == "verify-evidence" && progress["cancellable"] == true {
                let _ = progress_tx.try_send(());
            }
        });
        let builder = tauri::WebviewWindowBuilder::new(
            app,
            "main",
            tauri::WebviewUrl::App("index.html".into()),
        )
        .title("M3B isolated verification")
        .inner_size(1080., 760.)
        .incognito(true);
        #[cfg(windows)]
        let builder = builder.data_directory(profile);
        #[cfg(target_os = "macos")]
        let builder = if background {
            builder.visible(false).focused(false)
        } else {
            builder
        };
        // WKWebView queues scripts before navigation commits, but drops their callbacks.
        let (loaded_tx, loaded_rx) = mpsc::sync_channel(1);
        let window = builder
            .on_page_load(move |_, payload| {
                if payload.event() == tauri::webview::PageLoadEvent::Finished {
                    let _ = loaded_tx.try_send(());
                }
            })
            .build()?;
        let (endpoint, count, server) = loopback::start();
        let endpoint = if std::env::args().any(|a| a == "--localhost")
            || std::env::var_os("CCA_TEST_WEBVIEW_LOCALHOST").is_some_and(|v| v == "1")
        {
            endpoint.replacen("http://127.0.0.1:", "http://localhost:", 1)
        } else {
            endpoint
        };
        let count: Arc<AtomicUsize> = count;
        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                loaded_rx
                    .recv_timeout(Duration::from_secs(if cfg!(target_os = "macos") {
                        20
                    } else {
                        15
                    }))
                    .expect("verification page did not finish loading");
                verify(&window, &endpoint, &count);
                progress_rx
                    .try_recv()
                    .expect("missing verification progress event");
                server.join().unwrap();
                let runs = desktop::verify(&window);
                let record = fs::read_to_string(audit).unwrap();
                assert_eq!(record.matches("verify-evidence").count(), 1 + runs);
                assert!(!record.contains(loopback::KEY));
                assert!(!record.contains(desktop::CONTROL_KEY));
                assert!(!record.contains("fixture-private"));
            }));
            let _ = result_tx.send(result);
            #[cfg(windows)]
            let _ = window.close();
            #[cfg(target_os = "macos")]
            {
                use tauri::Manager;
                window.app_handle().exit(0);
            }
        });
        Ok(())
    });
    let exit = app.run_return(move |app, event| {
        if let tauri::RunEvent::Ready = event {
            start.take().unwrap()(app).unwrap();
        }
    });
    assert_eq!(exit, 0);
    if let Err(error) = result_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
        std::panic::resume_unwind(error);
    }
}
