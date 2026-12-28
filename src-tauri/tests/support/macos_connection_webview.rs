//! macOS connection previews in the bundled renderer. No OS protocol registration,
//! real credential store, external service, or activation of the test window.
// SPDX-License-Identifier: AGPL-3.0-only
use crate::desktop_scheme::external_scheme;
use cca_app_manager_lib::{
    audit_store::AuditStore, commands, connections::ConnectionIpcState,
    coordinator::OperationCoordinator, flavor::BuildFlavor, path_guard::PathGuard,
    process_guard::ProcessProbe, AppState, SharedStateRoot,
};
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager, WebviewWindow};
use workbench::PrivacyMode;

struct Closed;
impl ProcessProbe for Closed {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}
const AUTH: &[u8] = br#"{"tokens":{"access_token":"qa-blank-login"},"other":true}"#;
const CONFIG: &[u8] = b"# preserve me\nmodel = 'qa-original'\n";
const EVENT: &str = "cca://connection-import";

fn hidden(w: &WebviewWindow) {
    assert!(
        !w.is_visible().unwrap() && !w.is_focused().unwrap(),
        "test window must stay hidden"
    );
}
fn eval(w: &WebviewWindow, source: &str) -> Value {
    let (tx, rx) = mpsc::sync_channel(1);
    w.eval_with_callback(source, move |encoded| {
        let _ = tx.send(encoded);
    })
    .unwrap();
    let value = rx.recv_timeout(Duration::from_secs(8)).unwrap();
    serde_json::from_str(&value).expect("JS returned invalid JSON")
}
fn until(w: &WebviewWindow, expr: &str) {
    let start = Instant::now();
    while eval(w, expr) != true {
        if start.elapsed() > Duration::from_secs(18) {
            let diagnostic = eval(
                w,
                r#"(()=>({ready:document.readyState,brand:!!document.querySelector('.brand-name-text'),cards:document.querySelectorAll('[aria-label="外部连接请求"]').length,actions:[...document.querySelectorAll('button')].filter(b=>b.getClientRects().length && /导入|预览|切换|取消请求/.test(b.textContent)).map(b=>[b.textContent.trim().slice(0,20),b.disabled]),issues:[...document.querySelectorAll('[role=alert]')].slice(0,2).map(b=>b.textContent.slice(0,70))}))()"#,
            );
            panic!("unmet renderer assertion {expr} diagnostic {diagnostic}");
        }
        thread::sleep(Duration::from_millis(80));
    }
}
fn click(w: &WebviewWindow, name: &str) {
    until(
        w,
        &format!(
            r#"(()=>{{const b=[...document.querySelectorAll('button')].filter(x=>x.textContent.trim()==={name:?} && !x.matches(':disabled') && x.getClientRects().length); if(b.length!==1)return false; b[0].click(); return true}})()"#
        ),
    );
}
fn pending(w: &WebviewWindow) -> Option<String> {
    commands::get_pending_connection_import(w.state())
        .unwrap()
        .map(|d| d.id)
}
fn gone(w: &WebviewWindow, previous: &str) {
    until(
        w,
        r#"!document.querySelector('[aria-label="外部连接请求"]') && !document.body.textContent.includes('外部连接请求无效或未获此发行版授权') && ![...document.querySelectorAll('button')].some(b=>b.textContent.trim()==='取消预览')"#,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while pending(w).is_some() {
        assert!(
            Instant::now() < deadline,
            "cancel did not discard the native request"
        );
        thread::sleep(Duration::from_millis(50));
    }
    assert!(!commands::discard_connection_import(previous.to_string(), w.state()).unwrap());
    w.app_handle().emit_to("main", EVENT, ()).unwrap();
    thread::sleep(Duration::from_millis(250));
    assert!(pending(w).is_none());
    assert_eq!(
        eval(
            w,
            r#"!document.querySelector('[aria-label="外部连接请求"]') && !document.body.textContent.includes('外部连接请求无效或未获此发行版授权')"#
        ),
        true
    );
    hidden(w);
}
fn deliver(w: &WebviewWindow, uri: &str) -> String {
    assert!(pending(w).is_none());
    assert!(w.state::<ConnectionIpcState>().receive_connection_link(uri));
    let id = pending(w).unwrap();
    w.app_handle().emit_to("main", EVENT, ()).unwrap();
    id
}
fn card(w: &WebviewWindow, id: &str) {
    let check = r#"(()=>{const a=document.querySelectorAll('[aria-label="外部连接请求"]');return a.length===1 && a[0].textContent.includes('Codex')})()"#;
    until(w, check);
    for _ in 0..2 {
        w.app_handle().emit_to("main", EVENT, ()).unwrap();
    }
    thread::sleep(Duration::from_millis(350));
    assert_eq!(eval(w, check), true);
    assert_eq!(pending(w).as_deref(), Some(id));
    hidden(w);
}
fn in_webview<T: Send + 'static>(
    w: &WebviewWindow,
    f: impl FnOnce(&objc2_app_kit::NSView) -> T + Send + 'static,
) -> T {
    let (tx, rx) = mpsc::sync_channel(1);
    w.with_webview(move |platform| {
        // SAFETY: Tauri owns this WKWebView on the main thread for the callback.
        let web = unsafe { &*platform.inner().cast::<objc2_app_kit::NSView>() };
        let _ = tx.send(f(web));
    })
    .unwrap();
    rx.recv_timeout(Duration::from_secs(5)).unwrap()
}

fn web_has_focus(web: &objc2_app_kit::NSView) -> bool {
    use objc2_app_kit::NSResponder;
    web.window()
        .and_then(|ns| ns.firstResponder())
        .is_some_and(|current| std::ptr::eq::<NSResponder>(&*current, web as &NSResponder))
}

fn verify_profile_unmask(w: &WebviewWindow) {
    // A new user starts masked. Prove the reason for a disabled field is visible
    // before using the actual toolbar control, just as a user would.
    hidden(w);
    until(
        w,
        r#"(()=>{
          const input=document.getElementById('connection-profile-name');
          const hint=document.getElementById(input?.getAttribute('aria-describedby'));
          return input?.disabled && !input.value && !!hint?.getClientRects().length &&
            hint.textContent.includes('关闭隐私模式') &&
            !!document.querySelector("button[aria-label='隐私模式：已开启']:not(:disabled)");
        })()"#,
    );
    assert!(w.state::<PrivacyMode>().sidebar_hidden());
    w.eval(r#"document.querySelector("button[aria-label='隐私模式：已开启']").click()"#)
        .unwrap();
    until(
        w,
        r#"!!document.querySelector('#connection-profile-name:enabled') &&
            !document.getElementById('connection-privacy-hint') &&
            !!document.querySelector("button[aria-label='隐私模式：已关闭']:not(:disabled)")"#,
    );
    assert!(!w.state::<PrivacyMode>().sidebar_hidden());
    hidden(w);
    println!("A4 fresh profile masked with edit hint, toolbar unmasked the profile field");
}

fn verify_fullscreen_input(w: &WebviewWindow) {
    use objc2::{msg_send, runtime::NSObjectProtocol, sel};
    use objc2_app_kit::{
        NSWindowDelegate, NSWindowDidEnterFullScreenNotification,
        NSWindowDidExitFullScreenNotification, NSWindowWillEnterFullScreenNotification,
        NSWindowWillExitFullScreenNotification,
    };
    use objc2_foundation::{NSNotFound, NSNotification, NSRange, NSString};

    // Use the real, non-secret React field. No scripted composition events, global
    // keyboard events, IME changes or writes to the credential store.
    until(
        w,
        r#"(()=>{
        const e = document.getElementById('connection-profile-name');
        if (!e || e.disabled || !e.getClientRects().length) return false;
        e.focus();
        if (document.activeElement !== e) return false;
        return true;
    })()"#,
    );
    for entering in [true, false] {
        // Exercise Tao's own callbacks without posting to other windows or switching Spaces.
        hidden(w);
        assert!(in_webview(w, move |web| {
            let Some(ns) = web.window() else { return false };
            let Some(d) = ns.delegate() else { return false };
            if ![
                sel!(windowWillEnterFullScreen:),
                sel!(windowDidEnterFullScreen:),
                sel!(windowWillExitFullScreen:),
                sel!(windowDidExitFullScreen:),
            ]
            .into_iter()
            .all(|s| d.respondsToSelector(s))
            {
                return false;
            }
            // SAFETY: AppKit constants and a live NSWindow, confined to the main thread.
            unsafe {
                let note = |name| NSNotification::notificationWithName_object(name, Some(&ns));
                if entering {
                    d.windowWillEnterFullScreen(&note(NSWindowWillEnterFullScreenNotification));
                    d.windowDidEnterFullScreen(&note(NSWindowDidEnterFullScreenNotification));
                } else {
                    d.windowWillExitFullScreen(&note(NSWindowWillExitFullScreenNotification));
                    d.windowDidExitFullScreen(&note(NSWindowDidExitFullScreenNotification));
                }
            }
            true
        }));
        let start = Instant::now();
        while !in_webview(w, web_has_focus) {
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "fullscreen transition lost web responder (entering: {entering})"
            );
            thread::sleep(Duration::from_millis(50));
        }
        hidden(w);
        // Do not refocus after a transition. Only select text if the caret survived.
        assert_eq!(
            eval(
                w,
                r#"(()=>{
        const e = document.getElementById('connection-profile-name');
        if (!e || e.disabled || document.activeElement !== e) return false;
        e.select();
        for (const t of ['compositionstart','compositionupdate','compositionend','input']) {
            delete e.dataset[t];
            e.addEventListener(t, ev => { if (ev.isTrusted) e.dataset[t] = '1' }, {once:true});
        }
        return true;
    })()"#
            ),
            true
        );
        for commit in [false, true] {
            assert!(in_webview(w, move |web| {
                if !web_has_focus(web)
                    || !web.respondsToSelector(sel!(setMarkedText:selectedRange:replacementRange:))
                    || !web.respondsToSelector(sel!(insertText:replacementRange:))
                {
                    return false;
                }
                let text = NSString::from_str(if commit { "验收" } else { "yanshou" });
                let current = NSRange::new(NSNotFound as usize, 0);
                // SAFETY: NSTextInputClient accepts NSString and UTF-16 ranges. Send to
                // this window's verified responder only, never the system event queue.
                unsafe {
                    if commit {
                        let _: () = msg_send![web, insertText: &*text, replacementRange: current];
                    } else {
                        let _: () = msg_send![web, setMarkedText: &*text, selectedRange: NSRange::new(text.length(), 0), replacementRange: current];
                    }
                }
                true
            }));
            let check = if commit {
                "e.value==='验收' && e.dataset.compositionend==='1' && e.dataset.input==='1'"
            } else {
                "e.value==='yanshou' && e.dataset.compositionstart==='1' && e.dataset.compositionupdate==='1' && !e.dataset.compositionend"
            };
            until(
                w,
                &format!(
                    "((e)=>e.id==='connection-profile-name' && {check})(document.activeElement)"
                ),
            );
            assert!(in_webview(w, web_has_focus));
        }
        hidden(w);
    }
    println!("A4 hidden fullscreen delegate callbacks and native Chinese composition verified");
}

fn verify_window_focus(w: &WebviewWindow) {
    let has_web_focus = || in_webview(w, web_has_focus);
    hidden(w);
    let size = w.inner_size().unwrap();
    let width = eval(w, "window.innerWidth").as_u64().unwrap();
    assert!(w.is_resizable().unwrap());
    for enabled in [false, true] {
        w.set_resizable(enabled).unwrap();
        assert_eq!(w.is_resizable().unwrap(), enabled);
    }
    w.set_size(tauri::PhysicalSize::new(size.width - 120, size.height - 32))
        .unwrap();
    until(w, &format!("window.innerWidth < {width}"));
    assert!(
        has_web_focus(),
        "resize must return native input to WKWebView"
    );
    w.set_size(size).unwrap();
    until(w, &format!("window.innerWidth === {width}"));
    assert!(has_web_focus());
    hidden(w);
    println!("A4 native WKWebView responder and resize round trip verified");
}

// Dispatch outside a Tauri callback. Re-entering Tao through terminate: while
// its event handler is locked would block the test process on its own lock.
fn request_menu_quit() {
    use objc2::{sel, MainThreadMarker};
    use objc2_app_kit::NSApplication;

    let (tx, rx) = mpsc::sync_channel(1);
    dispatch2::DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(bar) = NSApplication::sharedApplication(mtm).mainMenu() else {
            return;
        };
        for top in bar.itemArray().iter() {
            let Some(menu) = top.submenu() else { continue };
            for (index, item) in menu.itemArray().iter().enumerate() {
                if item.action() == Some(sel!(terminate:))
                    && item.keyEquivalent().to_string().eq_ignore_ascii_case("q")
                    && item.isEnabled()
                {
                    menu.performActionForItemAtIndex(index as isize);
                    let _ = tx.send(());
                    return;
                }
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("native Quit action did not return");
}

fn verify_quit_guard(w: &WebviewWindow) {
    use objc2::{runtime::NSObjectProtocol, sel, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSApplicationTerminateReply};
    use tauri::Listener;
    use workbench::OperationPhase;
    let state = w.state::<AppState>();
    let tracker = &state.coordinator.operation_tracker;
    let (tx, rx) = mpsc::channel();
    let listener = w
        .app_handle()
        .listen_any("cca://quit-blocked", move |event| {
            let _ = tx.send(event.payload().to_owned());
        });
    // Pause a real statusLine install at its own phase transitions. All file operations
    // use this private fixture. The helper command is stored as data and never run.
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    let original = br#"{"unrelated":"keep"}"#;
    fs::write(&settings, original).unwrap();
    let command =
        "'/Applications/Test Only.app/Contents/MacOS/cca-app-manager' --cca-claude-statusline";
    let install = || {
        state
            .coordinator
            .apply_claude_code_statusline_at(&settings, command)
    };
    let (events, received) = mpsc::channel();
    let cancel_handle = w.clone();
    tracker.set_phase_observer(Some(
        move |snapshot: &workbench::ActiveOperationSnapshot, _: &workbench::QuitPolicy| {
            if snapshot.phase == OperationPhase::Preparing {
                let id = &snapshot.progress.as_ref().unwrap().operation_id;
                let state = cancel_handle.state::<AppState>();
                assert_eq!(
                    state.coordinator.operation_tracker.cancel(id),
                    workbench::CancelOutcome::Accepted
                );
            }
        },
    ));
    assert_eq!(
        install().unwrap_err().code,
        workbench::ErrorCode::OperationCancelled
    );
    assert_eq!(fs::read(&settings).unwrap(), original);
    // The observer runs outside the tracker's locks. Wait for the actual AppKit
    // events before allowing the writer to continue, without relying on file size.
    tracker.set_phase_observer(Some(
        move |snapshot: &workbench::ActiveOperationSnapshot, _: &workbench::QuitPolicy| {
            if snapshot.phase.is_point_of_no_return() {
                let (resume, wait) = mpsc::channel();
                events.send((snapshot.clone(), resume)).unwrap();
                wait.recv_timeout(Duration::from_secs(30)).unwrap();
            }
        },
    ));
    thread::scope(|scope| {
        let writer = scope.spawn(install);
        let mut operation = None;
        for phase in [OperationPhase::Committing, OperationPhase::Finishing] {
            let (snapshot, resume) = received.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(snapshot.phase, phase);
            assert_eq!(
                snapshot.operation_kind.as_deref(),
                Some("claude-statusline-install")
            );
            let progress = snapshot.progress.unwrap();
            assert!(!progress.cancellable);
            assert_eq!(
                tracker.cancel(&progress.operation_id),
                workbench::CancelOutcome::PastBoundary
            );
            if phase == OperationPhase::Committing {
                operation = Some(progress.operation_id);
                assert_eq!(fs::read(&settings).unwrap(), original);
            } else {
                assert_eq!(operation.as_ref(), Some(&progress.operation_id));
                let data: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
                assert_eq!(data["statusLine"]["command"], command);
                assert_eq!(data["unrelated"], "keep");
            }
            for action in ["close", "app exit", "menu quit"] {
                hidden(w);
                match action {
                    "close" => w.close().unwrap(),
                    "app exit" => w.app_handle().exit(0),
                    _ => request_menu_quit(),
                }
                let payload = rx
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap_or_else(|_| panic!("{action} was not vetoed in {phase:?}"));
                let policy: Value = serde_json::from_str(&payload).unwrap();
                assert_eq!(policy["phase"], serde_json::to_value(phase).unwrap());
                assert_eq!(policy["operationKind"], "claude-statusline-install");
                assert_eq!(eval(w, "document.readyState"), "complete");
                assert!(rx.try_recv().is_err());
                hidden(w);
            }
            resume.send(()).unwrap();
        }
        assert!(!writer.join().unwrap().unwrap().already_up_to_date);
        assert_eq!(
            tracker.cancel(operation.as_ref().unwrap()),
            workbench::CancelOutcome::NotActive
        );
    });
    tracker.set_phase_observer(
        None::<fn(&workbench::ActiveOperationSnapshot, &workbench::QuitPolicy)>,
    );
    assert_eq!(
        state
            .coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|event| event.action == "statusline-install")
            .count(),
        1
    );
    assert!(
        state
            .coordinator
            .remove_claude_code_statusline_at(&settings)
            .unwrap()
            .removed
    );
    let restored: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(restored, serde_json::json!({"unrelated": "keep"}));
    println!("A4 isolated statusLine install: cancel before commit, late cancel denied, one audit, removed");
    w.app_handle().unlisten(listener);
    assert!(cca_app_manager_lib::evaluate_quit_block(&state).is_none());
    // Ask for the idle decision without terminating the harness before it can report.
    assert!(in_webview(w, |_| {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let app = NSApplication::sharedApplication(mtm);
        app.delegate().is_some_and(|d| {
            d.respondsToSelector(sel!(applicationShouldTerminate:))
                && d.applicationShouldTerminate(&app) == NSApplicationTerminateReply::TerminateNow
        })
    }));
    println!(
        "A4 close, app exit and native Quit vetoed during commit and finishing; idle Quit allowed"
    );
}

fn verify_input_and_zoom(w: &WebviewWindow, hot: &str) {
    let before_width = eval(w, "window.innerWidth").as_u64().unwrap();
    w.set_zoom(1.1).unwrap();
    until(w,&format!("window.innerWidth < {before_width} && document.querySelector('[aria-label=\"外部连接请求\"]').getClientRects().length===1"));
    let zoomed = eval(w, "window.innerWidth");
    w.set_zoom(1.).unwrap();
    until(w, &format!("window.innerWidth === {before_width}"));
    for (button, expected) in [("切换深色主题", "dark"), ("切换浅色主题", "light")] {
        until(
            w,
            &format!(
                r#"(()=>{{const b=[...document.querySelectorAll("button[aria-label='{button}']")].find(b=>b.getClientRects().length);if(!b)return false;b.click();return true;}})()"#
            ),
        );
        until(w,&format!("document.documentElement.dataset.theme==='{expected}' && localStorage.getItem('cca.ui.theme')==='{expected}'"));
        card(w, hot);
    }
    until(
        w,
        r#"(()=>{const e=document.querySelector('[aria-label="外部连接请求"] input[type=password]');if(!e||e.disabled)return false; e.focus();return document.activeElement===e;})()"#,
    );
    until(
        w,
        r#"(()=>{const e=document.activeElement;const v='汉字切换测试';if(!e || e.type!=='password')return false;
        e.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true,data:''}));
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,v);
        e.dispatchEvent(new InputEvent('input',{inputType:'insertCompositionText',isComposing:true,bubbles:true,data:v}));
        e.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:v}));return true;})()"#,
    );
    until(
        w,
        r#"document.activeElement.value==='汉字切换测试' && !document.body.innerText.includes('汉字切换测试')"#,
    );
    println!("A4 zoom {before_width} -> {zoomed} -> {before_width}, dark and light preserved hot request, DOM focus, masked Chinese composition OK");
}

fn verify_privacy_shortcut(w: &WebviewWindow) {
    // A heartbeat may be masked during startup even with a saved "show"
    // preference. Start only when the renderer has acknowledged the read.
    let check = |masked: bool| {
        let label = if masked {
            "隐私模式：已开启"
        } else {
            "隐私模式：已关闭"
        };
        until(
            w,
            &format!(r#"!!document.querySelector("button[aria-label='{label}']:not(:disabled)")"#),
        );
        assert_eq!(w.state::<PrivacyMode>().sidebar_hidden(), masked);
        hidden(w);
    };
    check(false);
    for expected in [true, false] {
        let key = r#"(()=>{const e=new KeyboardEvent('keydown',{key:'P',metaKey:true,shiftKey:true,bubbles:true,cancelable:true});
        document.body.dispatchEvent(e);return e.defaultPrevented})()"#;
        assert_eq!(eval(w, key), true);
        check(expected);
    }
    println!("A4/D2 privacy shortcut matched the sidebar after each acknowledged change");
}

fn verify_command_navigation(w: &WebviewWindow, request: &str) {
    // Local DOM events in the real WKWebView, never global keyboard input.
    let id = deliver(w, request);
    card(w, &id);
    for (key, tab) in [("2", "清理与卸载"), ("3", "高级工具"), ("1", "开始使用")] {
        let js = format!(
            r#"(()=>{{const e=new KeyboardEvent('keydown',{{key:'{key}',metaKey:true,bubbles:true,cancelable:true}});
            document.body.dispatchEvent(e);return e.defaultPrevented}})()"#
        );
        assert_eq!(eval(w, &js), true);
        until(
            w,
            &format!(
                r#"document.querySelector("nav.tabs [aria-current=page]")?.textContent.includes('{tab}')"#
            ),
        );
        if key == "2" {
            gone(w, &id);
        }
        hidden(w);
    }
    assert!(pending(w).is_none());
    println!("A4 command shortcuts switched tabs, dismissed one pending request without replay");
}

// Claude official requests stop at the request card. Codex portal requests
// can open a preview immediately. Check both dismissal stages in the real renderer.
fn verify_claude_cancellation(w: &WebviewWindow, link: &str, confirmation: &str) {
    let desktop = PathBuf::from(std::env::var_os("HOME").unwrap())
        .join("Library/Application Support/Claude-3p");
    let config = desktop.join("claude_desktop_config.json");
    let meta = desktop.join("configLibrary/_meta.json");
    assert!(!config.try_exists().unwrap() && !meta.try_exists().unwrap());
    for preview_first in [false, true] {
        let request = deliver(w, link);
        until(
            w,
            r#"(()=>{const cards=document.querySelectorAll('[aria-label="外部连接请求"]');
            return cards.length===1 && cards[0].textContent.includes('Claude Desktop · 官方订阅')
              && [...cards[0].querySelectorAll('button')].some(b=>b.innerText.trim()==='取消请求' && !b.disabled && b.getClientRects().length)
              && !document.querySelector('[aria-label="变更预览"]')})()"#,
        );
        assert_eq!(eval(w, confirmation), false);
        if preview_first {
            click(w, "预览变更");
            until(w, confirmation);
            assert_eq!(pending(w).as_deref(), Some(request.as_str()));
            assert_eq!(
                eval(w, r#"!document.body.innerText.includes('取消请求')"#),
                true
            );
            click(w, "取消预览");
        } else {
            click(w, "取消请求");
        }
        gone(w, &request);
        assert!(!config.try_exists().unwrap() && !meta.try_exists().unwrap());
    }
    println!(
        "D5 Claude Desktop request and preview dismissed separately, no replay or config writes"
    );
}

// Only admit the public routes of the embedded flavor, never arbitrary deep links.
#[derive(Clone, Copy, PartialEq)]
enum ColdAction {
    Official,
    Saved,
    Status,
}

fn cold_target(link: &str) -> (&'static str, ColdAction) {
    let flavor = BuildFlavor::embedded();
    let portal = flavor.client_portal.as_ref().expect("no portal");
    for (host, enabled) in [
        ("codex", portal.clients.codex),
        ("claude", portal.clients.claude),
    ] {
        for (action, target) in [
            ("switch_official", ColdAction::Official),
            ("switch_saved_provider", ColdAction::Saved),
            ("account_status", ColdAction::Status),
        ] {
            if enabled
                && link
                    == format!(
                        "{}://portal?flavor={}&portal={}&app={host}&action={action}",
                        external_scheme(),
                        flavor.flavor_id,
                        portal.portal_id
                    )
            {
                return (host, target);
            }
        }
    }
    panic!("expected an enabled client's local portal link");
}

fn verify_cold_service(w: &WebviewWindow, host: &str, action: ColdAction, home: &std::path::Path) {
    hidden(w);
    if action == ColdAction::Status {
        let page = format!(
            r#"document.querySelector('.client-portal [aria-label="客户端总览"]')?.dataset.value === {host:?}"#
        );
        until(w, &page);
        assert!(pending(w).is_none());
        w.app_handle().emit_to("main", EVENT, ()).unwrap();
        thread::sleep(Duration::from_millis(350));
        assert!(pending(w).is_none());
        assert_eq!(eval(w, &page), true);
        assert_eq!(
            eval(
                w,
                r#"!document.querySelector('[aria-label="外部连接请求"]')"#
            ),
            true
        );
        println!("D5 cold {host} status: selected correct client, consumed without preview");
        return;
    }
    let id = pending(w).expect("service request missing");
    let name = if host == "claude" {
        "Claude Desktop"
    } else {
        "Codex"
    };
    let single = format!(
        r#"(()=>{{const cards=document.querySelectorAll('[aria-label="外部连接请求"]');
        return cards.length===1 && cards[0].textContent.includes({name:?})}})()"#
    );
    until(w, &single);
    let no_confirm =
        r#"![...document.querySelectorAll('button')].some(b=>b.textContent.trim()==='确认切换')"#;
    // EmptyVault deliberately contains no saved provider. Never fall back to another slot.
    if action == ColdAction::Saved {
        until(
            w,
            "document.body.innerText.includes('此客户端没有已保存的 API 线路')",
        );
        assert_eq!(eval(w, no_confirm), true);
        click(w, "取消请求");
        gone(w, &id);
        println!("D5 cold {host} saved: missing route blocked, request cancelled, no replay");
        return;
    }
    if host == "claude" {
        click(w, "预览变更");
        if std::env::args().any(|arg| arg == "--expect-claude-conflict") {
            until(
                w,
                "document.body.innerText.includes('请核对 Claude Desktop 的线路配置')",
            );
            assert_eq!(eval(w, no_confirm), true);
            click(w, "取消请求");
            gone(w, &id);
            assert_eq!(
                eval(
                    w,
                    r#"!document.body.innerText.includes('请核对 Claude Desktop 的线路配置')"#
                ),
                true
            );
            println!("D1 cold {host} conflict: preview blocked, request cancelled, no replay");
            return;
        }
    }
    let confirm = r#"[...document.querySelectorAll('button')].filter(b=>b.textContent.trim()==='确认切换').length===1"#;
    until(w, confirm);
    for _ in 0..2 {
        w.app_handle().emit_to("main", EVENT, ()).unwrap();
    }
    thread::sleep(Duration::from_millis(350));
    assert_eq!(pending(w).as_deref(), Some(id.as_str()));
    assert_eq!(eval(w, &single), true);
    assert_eq!(eval(w, confirm), true);
    click(w, "取消预览");
    gone(w, &id);
    assert_eq!(fs::read(home.join("config.toml")).unwrap(), CONFIG);
    assert_eq!(fs::read(home.join("auth.json")).unwrap(), AUTH);
    println!("D1 cold {host} service URL: one preview, cancelled, no replay");
}

fn verify(w: &WebviewWindow, home: PathBuf, audit: PathBuf) {
    hidden(w);
    let flavor = BuildFlavor::embedded();
    let name = flavor.branding.app_name.as_str();
    until(w,&format!("Array.from(document.querySelectorAll('.brand-name-text')).some(x=>x.textContent.trim()==={name:?})"));
    let logo = flavor.branding.logo_data_url.as_deref().unwrap_or_default();
    if !flavor
        .flavor_id
        .eq_ignore_ascii_case(workbench::default_flavor_id())
    {
        until(w, &format!("document.title==={name:?}"));
    }
    if !logo.is_empty() {
        until(w,"Array.from(document.querySelectorAll('img.brand-logo')).some(x=>x.complete && x.naturalWidth>0 && x.naturalHeight>0)");
        let src=eval(w,"Array.from(document.querySelectorAll('img.brand-logo')).find(x=>x.complete && x.naturalWidth>0)?.getAttribute('src')||''");
        assert!(
            src.as_str() == Some(logo),
            "rendered image does not match build flavor"
        );
        let dim=eval(w,"(()=>{const i=document.querySelector('img.brand-logo');return [i.naturalWidth,i.naturalHeight]})()");
        println!("BRAND loaded dimensions={dim} exact_image_match=true");
    } else {
        println!("BRAND no embedded image");
    }
    verify_window_focus(w);
    let cold = pending(w).unwrap();
    card(w, &cold);
    click(w, "取消请求");
    gone(w, &cold);
    verify_profile_unmask(w);
    verify_fullscreen_input(w);
    println!("A5 cold native inbox rendered once, repeated wakeup kept same request, dismissed");
    let scheme = external_scheme();
    let uri = if let Some(preset) = flavor
        .presets
        .iter()
        .find(|p| p.clients.is_empty() || p.clients.iter().any(|s| s == "codex"))
    {
        format!("{scheme}://import?app=codex&preset={}", preset.id)
    } else if flavor.allow_custom_endpoints {
        format!(
            "{scheme}://import?app=codex&baseUrl=https%3A%2F%2Fexample.invalid%2Fv1&model=qa-model"
        )
    } else {
        let host = flavor
            .allowed_endpoint_hosts
            .first()
            .expect("no allowed hosts");
        format!("{scheme}://import?app=codex&baseUrl=https%3A%2F%2F{host}%2Fv1&model=qa-model")
    };
    let hot = deliver(w, &uri);
    assert_ne!(hot, cold);
    card(w, &hot);
    hidden(w);
    verify_input_and_zoom(w, &hot);
    assert_eq!(
        eval(
            w,
            r#"(()=>{const e=new KeyboardEvent('keydown',{key:'2',metaKey:true,bubbles:true,cancelable:true});
        document.activeElement.dispatchEvent(e);return !e.defaultPrevented && document.activeElement.type==='password'})()"#
        ),
        true
    );
    assert_eq!(pending(w).as_deref(), Some(hot.as_str()));
    until(
        w,
        r#"(()=>{const e=document.querySelector('[aria-label="外部连接请求"] input[type=password]');if(!e||e.disabled)return false; Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,'qa-not-a-real-key-001'); e.dispatchEvent(new Event('input',{bubbles:true})); return true})()"#,
    );
    click(w, "预览变更");
    let confirmation = r#"[...document.querySelectorAll('button')].filter(b=>b.textContent.trim()==='确认切换').length===1"#;
    until(w, confirmation);
    card(w, &hot);
    assert_eq!(eval(w, confirmation), true);
    assert_eq!(eval(w,"!document.body.innerText.includes('qa-not-a-real-key-001') && !document.body.innerText.includes('qa-blank-login')"),true);
    click(w, "取消预览");
    gone(w, &hot);
    println!(
        "A5 hot native import + one real preview + cancel; replay wakeup cannot resurrect request"
    );
    if let Some(claude) = flavor.client_portal.as_ref().filter(|p| p.clients.claude) {
        let link = format!(
            "{scheme}://portal?flavor={}&portal={}&app=claude&action=switch_official",
            flavor.flavor_id, claude.portal_id
        );
        verify_claude_cancellation(w, &link, confirmation);
    }
    // Use the same portal, client and action for both links. With no Codex
    // portal the only assertion available is rejection of an unissued link.
    let portal = flavor.client_portal.as_ref().filter(|p| p.clients.codex);
    let portal_id = portal.map_or("qa-disabled", |p| p.portal_id.as_str());
    let link = |id: &str| {
        format!("{scheme}://portal?flavor={id}&portal={portal_id}&app=codex&action=switch_official")
    };
    let wrong_edition = "qa-wrong-edition";
    assert_ne!(wrong_edition, flavor.flavor_id);
    if portal.is_some() {
        let accepted = deliver(w, &link(&flavor.flavor_id));
        until(w, confirmation);
        card(w, &accepted);
        assert_eq!(eval(w, confirmation), true);
        click(w, "取消预览");
        gone(w, &accepted);
    }
    let wrong = deliver(w, &link(wrong_edition));
    until(
        w,
        r#"document.body.textContent.includes('外部连接请求无效或未获此发行版授权') && !document.querySelector('[aria-label="外部连接请求"]')"#,
    );
    assert_eq!(
        eval(w, "!document.body.innerText.includes('qa-wrong-edition')"),
        true
    );
    click(w, "关闭导入");
    gone(w, &wrong);
    verify_command_navigation(w, &uri);
    verify_privacy_shortcut(w);
    assert_eq!(fs::read(home.join("config.toml")).unwrap(), CONFIG);
    assert_eq!(fs::read(home.join("auth.json")).unwrap(), AUTH);
    let records = match fs::read_to_string(audit) {
        Ok(records) => records,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("could not read the test audit log: {error}"),
    };
    assert!(!records.contains("qa-not-a-real-key-001") && !records.contains("qa-blank-login"));
    if portal.is_some() {
        println!("A5 accepted issued portal link, rejected changed flavor alone");
    } else {
        println!("A5 rejected unissued link with no Codex portal");
    }
    verify_quit_guard(w);
    println!("A5 synthetic auth/config byte-identical; hidden and unfocused");
}

// Use our own delegate only. No call to open, Launch Services, or another process.
// Post the event outside the current Tao callback, before constructing "main".
fn send_to_appkit(links: Vec<String>) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        use objc2_app_kit::{NSApplication, NSApplicationDelegate};
        use objc2_foundation::{NSArray, NSString, NSURL};
        let app = NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
        let urls = links
            .iter()
            .map(|s| NSURL::URLWithString(&NSString::from_str(s)).unwrap())
            .collect::<Vec<_>>();
        let delegate = app.delegate().unwrap();
        delegate.application_openURLs(&app, &NSArray::from_retained_slice(&urls));
    });
}

pub fn run() {
    assert!(
        std::env::args().any(|a| a == "--background"),
        "connection checks require --background"
    );
    assert!(!tauri::is_dev());
    // The runner sets these to an isolated directory before starting WebKit.
    let root = fs::canonicalize(std::env::temp_dir()).unwrap();
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let isolated = fs::canonicalize(&home).unwrap();
    assert!(isolated.starts_with(&root) && isolated != root);
    let fixed = std::env::var_os("CFFIXED_USER_HOME").expect("CFFIXED_USER_HOME");
    assert_eq!(fs::canonicalize(fixed).unwrap(), isolated);
    for (key, subdir) in [("CLAUDE_CONFIG_DIR", ".claude"), ("CODEX_HOME", ".codex")] {
        let expected = home.join(subdir);
        if let Some(value) = std::env::var_os(key) {
            assert_eq!(PathBuf::from(value), expected, "unexpected {key}");
        }
        match fs::symlink_metadata(&expected) {
            Ok(meta) => assert!(meta.is_dir() && !meta.is_symlink()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => panic!("could not check {key}: {e}"),
        }
    }
    let tmp = tempfile::tempdir_in(&root).unwrap();
    let base = tmp.path().to_path_buf();
    let shared = base.join("shared");
    let audit = base.join("audit.jsonl");
    let home = base.join("codex");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), CONFIG).unwrap();
    fs::write(home.join("auth.json"), AUTH).unwrap();
    let guard = PathGuard::empty();
    guard.allow_root(&home).unwrap();
    let flavor = BuildFlavor::embedded().clone();
    let privacy = PrivacyMode::new(&shared);
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(shared.clone()),
            guard,
            AuditStore::open(audit.clone()),
            &flavor.flavor_id,
        )
        .with_codex_config_path(home.join("config.toml")),
        process_probe: Box::new(Closed),
    };
    let connections = crate::verification::isolated_connections(flavor);
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = format!("org.cca.test.a5.p{}", std::process::id());
    context.config_mut().app.windows.clear();
    // Only local read and preview commands. No app scans, browser dispatch, sync,
    // write/confirm path, live service commands, or production keychain.
    let mut app = tauri::Builder::default()
        .on_window_event(cca_app_manager_lib::desktop_window_event)
        .manage(connections)
        .manage(state)
        .manage(privacy)
        .invoke_handler(tauri::generate_handler![
            commands::get_build_flavor,
            commands::get_audit_logs,
            commands::get_privacy_mode,
            commands::set_privacy_mode,
            commands::get_connection_status,
            commands::list_connection_profiles,
            commands::get_pending_connection_import,
            commands::discard_connection_import,
            commands::preview_connection_import,
            commands::discard_connection_preview,
        ])
        .build(context)
        .unwrap();
    cca_app_manager_lib::install_macos_quit_guard(app.handle()).unwrap();
    app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
    let (done, finished) = mpsc::channel();
    let scheme = external_scheme();
    let cold_link =
        std::env::args().find_map(|arg| arg.strip_prefix("--cold-service=").map(str::to_owned));
    let (cold_link, target) = if std::env::args().any(|arg| arg == "--antigravity-status") {
        assert!(cold_link.is_none(), "only one cold launch case per process");
        use cca_app_manager_lib::portal::{account_link, PortalClient};
        let issued = account_link(BuildFlavor::embedded(), PortalClient::Antigravity)
            .expect("select an App-only configuration with account status enabled");
        let (_, route) = issued.split_once("://").expect("issued local portal URL");
        (
            Some(format!("{scheme}://{route}")),
            Some(("antigravity", ColdAction::Status)),
        )
    } else {
        let target = cold_link.as_deref().map(cold_target);
        (cold_link, target)
    };
    if std::env::args().any(|arg| arg == "--expect-claude-conflict") {
        assert!(matches!(target, Some(("claude", ColdAction::Official))));
    }
    let link =
        cold_link.unwrap_or_else(|| format!("{scheme}://switch-mode?app=codex&mode=official"));
    let foreign = if scheme == "cca" {
        "unregistered-fixture"
    } else {
        "cca"
    };
    // Launch Services may split one open call into two one-URL callbacks.
    // Only the last, independent click should reach the cold inbox.
    let mut deliveries = [
        (
            vec![format!("{foreign}://switch-mode?app=codex&mode=official")],
            false,
        ),
        (vec![link.clone(), link.clone()], false),
        (vec![link.clone()], true),
        (vec![link.clone()], false),
        (vec![link], false),
    ]
    .into_iter();
    let mut expected = deliveries.next();
    let mut mac_opens = crate::protocol_activation::MacOpenBatch::default();
    let mut launch = Some(move |app: &tauri::AppHandle| {
        let (loaded, ready) = mpsc::channel();
        let w = tauri::WebviewWindowBuilder::new(
            app,
            "main",
            tauri::WebviewUrl::App("index.html".into()),
        )
        .title("A5 isolated hidden")
        .inner_size(1120., 760.)
        .visible(false)
        .focused(false)
        .incognito(true)
        .on_navigation(|url| matches!(url.scheme(), "tauri" | "about" | "data"))
        .on_page_load(move |_, event| {
            if matches!(event.event(), tauri::webview::PageLoadEvent::Finished) {
                let _ = loaded.send(());
            }
        })
        .build()
        .unwrap();
        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ready
                    .recv_timeout(Duration::from_secs(22))
                    .expect("page did not finish");
                match target {
                    Some((host, action)) => verify_cold_service(&w, host, action, &home),
                    None => verify(&w, home, audit),
                }
            }));
            let _ = done.send(result);
            w.app_handle().exit(0);
        });
    });
    let exit = app.run_return(move |app, event| {
        match event {
            tauri::RunEvent::Ready => send_to_appkit(expected.as_ref().unwrap().0.clone()),
            tauri::RunEvent::Opened { urls } => {
                // Never call the production focus path with a live window.
                assert!(app.webview_windows().is_empty());
                let (requested, adjacent) = expected.take().expect("unexpected URL event");
                assert!(urls.iter().map(tauri::Url::as_str)
                    .eq(requested.iter().map(String::as_str)));
                mac_opens.receive(app, urls);
                expected = deliveries.next();
                let next = expected.as_ref().map(|(links, _)| links.clone());
                if adjacent {
                    send_to_appkit(next.unwrap());
                    return;
                }
                let app = app.clone();
                let start = if next.is_none() { launch.take() } else { None };
                let delay = crate::protocol_activation::MacOpenBatch::QUIET * 2;
                dispatch2::DispatchQueue::main().after(delay.try_into().unwrap(), move || {
                    let pending = commands::get_pending_connection_import(app.state()).unwrap();
                    if let Some(links) = next {
                        assert!(pending.is_none(), "foreign, multiple or split URLs were accepted");
                        send_to_appkit(links);
                    } else {
                        assert!(pending.is_some());
                        println!("A5 AppKit → Opened: foreign, multiple and split URLs rejected, one cold request");
                        start.unwrap()(&app);
                    }
                }).unwrap();
            }
            tauri::RunEvent::ExitRequested { api, .. }
                if cca_app_manager_lib::block_application_exit(app) =>
            {
                api.prevent_exit()
            }
            // AppKit can exit directly with code 0. Make that a failing test if a commit was active.
            tauri::RunEvent::Exit
                if cca_app_manager_lib::evaluate_quit_block(&app.state::<AppState>()).is_some() =>
            {
                eprintln!("native Quit interrupted a protected operation");
                std::process::exit(1);
            }
            _ => {}
        }
    });
    assert_eq!(exit, 0);
    if let Err(err) = finished.recv_timeout(Duration::from_secs(5)).unwrap() {
        std::panic::resume_unwind(err);
    }
    println!("A5 bundled WKWebView pass (AppKit delegate, no Launch Services)");
}
