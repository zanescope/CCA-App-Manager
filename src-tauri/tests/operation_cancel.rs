//! Exercise operation IDs through the same invoke handler and emitted events as the desktop UI.
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use cca_app_manager_lib::{
    audit_store::AuditStore, configure, coordinator::OperationCoordinator, path_guard::PathGuard,
    process_guard::ProcessProbe, AppState, SharedStateRoot,
};
use serde_json::{json, Value};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{
    get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY,
};
use tauri::webview::InvokeRequest;
use tauri::{Listener, WebviewWindow};

struct Stopped;
impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

fn invoke(view: &WebviewWindow<MockRuntime>, command: &str, body: Value) -> Result<Value, Value> {
    let response = get_ipc_response(
        view,
        InvokeRequest {
            cmd: command.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )?;
    Ok(response.deserialize().unwrap())
}

fn start_verify(
    view: &WebviewWindow<MockRuntime>,
    service: &TcpListener,
) -> mpsc::Receiver<Result<Value, Value>> {
    let view = view.clone();
    let url = format!("http://{}", service.local_addr().unwrap());
    let (done, result) = mpsc::channel();
    thread::spawn(move || {
        let _ = done.send(invoke(
            &view,
            "verify_endpoint_models",
            json!({"baseUrl":url, "apiKey":"fixture-key","protocol":"openai"}),
        ));
    });
    result
}

// Receiving an actual HTTP header means the request is waiting for the response.
// No scheduling sleeps are used to choose which side wins cancellation.
fn receive_request(service: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stream = loop {
        match service.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("verification request not received: {e}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut header = Vec::new();
    let mut buf = [0; 1024];
    while !header.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0 && header.len() < 8192);
        header.extend_from_slice(&buf[..n]);
    }
    stream
}

#[test]
fn waiting_verification_cancels_by_its_own_id_and_next_request_keeps_default_redirect_policy() {
    let base = std::env::temp_dir().join(format!(
        "cca-ipc-operation-cancel-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let ledger = base.join("audit.jsonl");
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("shared")),
            PathGuard::empty(),
            AuditStore::open(ledger.clone()),
            "fixture",
        ),
        process_probe: Box::new(Stopped),
    };
    let mut app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    // Run the production setup callback that connects the tracker to Tauri's event bus.
    #[allow(deprecated)]
    app.run_iteration(|_, _| {});
    let (send, events) = mpsc::channel();
    let listener = app.listen_any("cca://operation-progress", move |event| {
        let _ = send.send(serde_json::from_str::<Value>(event.payload()).unwrap());
    });
    let view = tauri::WebviewWindowBuilder::new(&app, "test", Default::default())
        .build()
        .unwrap();
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    service.set_nonblocking(true).unwrap();

    let first = start_verify(&view, &service);
    let waiting = receive_request(&service);
    let state = invoke(&view, "get_operation_snapshot", json!({})).unwrap();
    let old = state["progress"]["operationId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(state["phase"], "verifying");
    assert_eq!(state["progress"]["cancellable"], true);
    assert_eq!(
        invoke(&view, "cancel_operation", json!({"operationId":old})).unwrap(),
        "accepted"
    );
    // Keep the TCP stream open: the cancellation must interrupt a pending response.
    let error = first
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    assert_eq!(error["code"], "operation_cancelled");
    drop(waiting);
    assert_eq!(
        invoke(&view, "get_operation_snapshot", json!({})).unwrap()["busy"],
        false
    );
    assert!(AuditStore::open(ledger.clone()).list().unwrap().is_empty());

    let second = start_verify(&view, &service);
    let mut response = receive_request(&service);
    let state = invoke(&view, "get_operation_snapshot", json!({})).unwrap();
    let new = state["progress"]["operationId"].as_str().unwrap();
    assert_ne!(new, old);
    assert_eq!(
        invoke(&view, "cancel_operation", json!({"operationId":old})).unwrap(),
        "not-active"
    );
    assert_eq!(
        invoke(&view, "get_operation_snapshot", json!({})).unwrap()["progress"]["cancellable"],
        true
    );
    write!(
        response,
        "HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    drop(response);
    let report = second
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(report["authEvidence"], "redirect-blocked");
    assert_eq!(service.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    let rows = AuditStore::open(ledger).list().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].action, "verify-models");

    let events: Vec<_> = events.try_iter().collect();
    for (id, phases) in [
        (&old[..], vec!["verifying", "verifying", "idle"]),
        (new, vec!["verifying", "finishing", "idle"]),
    ] {
        let stream: Vec<_> = events.iter().filter(|e| e["operationId"] == id).collect();
        assert_eq!(
            stream
                .iter()
                .map(|e| e["phase"].as_str().unwrap())
                .collect::<Vec<_>>(),
            phases
        );
        assert_eq!(
            stream
                .iter()
                .map(|e| e["cancellable"].as_bool().unwrap())
                .collect::<Vec<_>>(),
            [true, false, false]
        );
        assert_eq!(
            stream
                .iter()
                .map(|e| e["revision"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
    }
    app.unlisten(listener);
    std::fs::remove_dir_all(base).unwrap();
}
