//! The production Tab 4 UI and invoke handler in an isolated Windows WebView2.
#![cfg(windows)]

#[path = "support/deep_verify_loopback.rs"]
mod loopback;

use cca_app_manager_lib::{
    audit_store::AuditStore, configure, coordinator::OperationCoordinator, path_guard::PathGuard,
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
use tauri::WebviewWindow;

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
        const button = [...document.querySelectorAll('button')].find(b=>!b.disabled && ({selector}));
        if (button) button.click();
        return !!button;
    }})()"#
    );
    wait_until(window, &script);
}

fn verify(window: &WebviewWindow, endpoint: &str, count: &AtomicUsize) {
    click(window, "模型核验与审计日志", false);
    let key = loopback::KEY;
    let fields = format!(
        r#"(() => {{
        const inputs = [...document.querySelectorAll('input')];
        const base = inputs.find(i=>i.placeholder.includes('api.openai.com'));
        const apiKey = inputs.find(i=>i.type==='password');
        const entry = [...document.querySelectorAll('label')].find(i=>i.textContent.trim()==='模型标识')?.querySelector('input');
        if(!base || base.disabled || !apiKey || !entry) return false;
        const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set;
        for(const [el,val] of [[base,{endpoint:?}],[apiKey,{key:?}],[entry,'fixture-model']]){{
            set.call(el,val); el.dispatchEvent(new Event('input',{{bubbles:true}}));
        }}
        return true;
    }})()"#
    );
    wait_until(window, &fields);
    assert_eq!(evaluate(window, "(()=>{const x=[...document.querySelectorAll('label')].find(l=>l.textContent.includes('Token 计量'));x?.querySelector('input')?.click();return !!x;})()"),true);
    click(window, "查看请求预算", true);
    wait_until(window,"document.querySelector('[aria-label=\"深度核验请求预算\"]')?.textContent.includes('最多 2 次请求')===true");
    assert_eq!(count.load(Ordering::Acquire), 0);
    click(window, "确认预算并核验", true);
    // The workbench itself keeps the window and lets the user navigate during the request.
    click(window, "接口配置", false);
    click(window, "模型核验与审计日志", false);
    wait_until(window,"document.querySelector('[aria-label=\"深度核验结果\"]')?.textContent.includes('生成总输入 63')===true");
    assert_eq!(count.load(Ordering::Acquire), 2);
    assert_eq!(
        evaluate(
            window,
            "document.querySelector('input[type=password]')?.value??null"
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
}

#[test]
#[ignore = "requires built frontend and Windows WebView2; run with tauri/custom-protocol"]
fn windows_tab_four_uses_native_budget_confirmation_and_report() {
    assert!(!tauri::is_dev(), "the WebView must load bundled assets");
    let temp = tempfile::tempdir().unwrap();
    let audit = temp.path().join("audit.jsonl");
    let shared = temp.path().join("shared");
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
    let profile = temp.path().join("webview2");
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = format!("org.cca.test.verification.p{}", std::process::id());
    context.config_mut().app.windows.clear();
    let (result_tx, result_rx) = mpsc::channel();
    let app = configure(tauri::Builder::default().any_thread(), state)
        .setup(move |app| {
            let window = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("M3B isolated verification")
            .inner_size(1080., 760.)
            .incognito(true)
            .data_directory(profile)
            .build()?;
            let (endpoint, count, server) = loopback::start();
            let count: Arc<AtomicUsize> = count;
            thread::spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    verify(&window, &endpoint, &count);
                    server.join().unwrap();
                    let record = fs::read_to_string(audit).unwrap();
                    assert!(record.contains("verify-evidence"));
                    assert!(!record.contains(loopback::KEY));
                }));
                let _ = result_tx.send(result);
                let _ = window.close();
            });
            Ok(())
        })
        .build(context)
        .unwrap();
    assert_eq!(app.run_return(|_, _| {}), 0);
    if let Err(error) = result_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
        std::panic::resume_unwind(error);
    }
}
