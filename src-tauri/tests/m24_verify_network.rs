//! End-to-end loopback Tauri IPC verification boundary tests:
//! - Pasted URL credentials are rejected before connecting
//! - Transport failure (`connection refused`) scrubs full request URL and API key before IPC
//! - Successful response strips MIME parameters on `Content-Type` and scrubs echoed secrets
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use cca_app_manager_lib::{
    audit_store::AuditStore, configure, coordinator::OperationCoordinator, path_guard::PathGuard,
    process_guard::ProcessProbe, AppState, SharedStateRoot,
};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
use tauri::webview::InvokeRequest;

#[path = "support/deep_verify_loopback.rs"]
mod deep_verify_loopback;

struct Stopped;
impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

fn call_ipc(
    webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    body: serde_json::Value,
) -> Result<tauri::ipc::InvokeResponseBody, String> {
    get_ipc_response(
        webview,
        InvokeRequest {
            cmd: cmd.into(),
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
    )
    .map_err(|e| format!("{e:?}"))
}

#[test]
fn verify_endpoint_models_ipc_scrubs_transport_error_url_and_content_type_mime_parameters() {
    let tmp = std::env::temp_dir().join(format!(
        "cca_m24_verify_net_{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(tmp.join("shared")),
            PathGuard::empty(),
            AuditStore::open(tmp.join("audit.jsonl")),
            "community-test",
        ),
        process_probe: Box::new(Stopped),
    };
    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .expect("build mock tauri app");
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("build mock webview");

    // 1. Real transport error (closed loopback port) must NEVER leak request URL path or secret.
    let closed_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let secret = "SYNTHETIC_IPC_ROUTE_KEY_99";
    let err_raw = call_ipc(
        &webview,
        "verify_endpoint_models",
        serde_json::json!({
            "baseUrl": format!("http://127.0.0.1:{closed_port}/tenant/relay"),
            "apiKey": secret,
            "protocol": "openai",
        }),
    )
    .expect_err("closed loopback port must return an IPC error");
    assert!(err_raw.contains("network"), "{err_raw}");
    assert!(
        !err_raw.contains(secret),
        "IPC transport error leaked API key: {err_raw}"
    );
    assert!(
        !err_raw.contains("/tenant/"),
        "IPC transport error leaked request URL path: {err_raw}"
    );

    // Reject pasted credentials before opening any connection, even when encoded.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    for path in [secret.to_owned(), secret.replace('_', "%5F")] {
        let invalid = call_ipc(
            &webview,
            "verify_endpoint_models",
            serde_json::json!({
                "baseUrl": format!("http://{addr}/tenant/{path}"),
                "apiKey": secret,
                "protocol": "openai",
            }),
        )
        .expect_err("credentials in the URL must be rejected");
        assert!(invalid.contains("precondition_failed"), "{invalid}");
        assert!(!invalid.contains(secret) && !invalid.contains(&path));
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    listener.set_nonblocking(false).unwrap();

    // 2. Real loopback 200 response carrying a secret inside Content-Type MIME parameters
    //    and the model list must expose only the MIME essence and scrubbed sample.
    let body = format!(r#"{{"object":"list","data":[{{"id":"gpt-5-{secret}"}}]}}"#);
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json; profile=\"https://internal.test/{secret}\"; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf);
        stream.write_all(&resp).unwrap();
        stream.flush().unwrap();
    });

    let report: serde_json::Value = call_ipc(
        &webview,
        "verify_endpoint_models",
        serde_json::json!({
            "baseUrl": format!("http://{addr}/tenant/relay"),
            "apiKey": secret,
            "protocol": "openai",
        }),
    )
    .expect("loopback verification should succeed")
    .deserialize()
    .expect("deserialize ModelsCheckReport");
    handle.join().unwrap();

    assert_eq!(report["ok"].as_bool(), Some(true));
    assert_eq!(report["sampleModels"][0], "gpt-5-***");
    assert_eq!(report["contentType"].as_str(), Some("application/json"));
    let report_json = serde_json::to_string(&report).unwrap();
    assert!(
        !report_json.contains(secret),
        "sanitized IPC ModelsCheckReport leaked secret: {report_json}"
    );

    // 3. Real loopback 302 redirect carrying a URL-builder percent-encoded secret (`Fixture/Label+Value=`)
    //    plus an ordinary control: EVERY serialized field of ModelsCheckReport (including `message`
    //    and `redirectLocation`), disk `audit.jsonl`, and private export must contain zero raw or
    //    WHATWG-encoded marker.
    let url_builder_secret = "Fixture/Label+Value=";
    for annotated in [false, true] {
        let redir_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let redir_addr = redir_listener.local_addr().unwrap();
        let mut loc = tauri::Url::parse(&format!("http://{redir_addr}/display")).unwrap();
        loc.path_segments_mut().unwrap().push(if annotated {
            url_builder_secret
        } else {
            "control"
        });
        let marker = if annotated {
            loc.path_segments().unwrap().next_back().unwrap().to_owned()
        } else {
            "Fixture%2FLabel+Value=".to_owned()
        };
        let loc_str = loc.to_string();
        let redir_handle = thread::spawn(move || {
            let (mut stream, _) = redir_listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let raw = format!(
                "HTTP/1.1 302 Found\r\nLocation: {loc_str}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(raw.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let redir_report: serde_json::Value = call_ipc(
            &webview,
            "verify_endpoint_models",
            serde_json::json!({
                "baseUrl": format!("http://{redir_addr}"),
                "apiKey": url_builder_secret,
                "protocol": "openai",
            }),
        )
        .expect("loopback 302 verification should return RedirectBlocked report")
        .deserialize()
        .expect("deserialize 302 ModelsCheckReport");
        redir_handle.join().unwrap();

        assert_eq!(redir_report["statusCode"].as_u64(), Some(302));
        assert_eq!(
            redir_report["authEvidence"].as_str(),
            Some("redirect-blocked")
        );
        for (field_name, field_val) in redir_report.as_object().unwrap() {
            let serialized = field_val.to_string();
            assert!(
                !serialized.contains(&marker) && !serialized.contains(url_builder_secret),
                "302 IPC field '{field_name}' (annotated={annotated}) leaked secret marker: {serialized}"
            );
        }
        let disk_jsonl = fs::read_to_string(tmp.join("audit.jsonl")).unwrap();
        assert!(
            !disk_jsonl.contains(&marker) && !disk_jsonl.contains(url_builder_secret),
            "disk audit.jsonl leaked 302 secret marker: {disk_jsonl}"
        );
        let private_export: String = call_ipc(
            &webview,
            "export_audit_logs",
            serde_json::json!({ "privacyMode": true }),
        )
        .expect("export_audit_logs(true)")
        .deserialize()
        .expect("deserialize export json");
        assert!(
            !private_export.contains(&marker) && !private_export.contains(url_builder_secret),
            "private audit export leaked 302 secret marker: {private_export}"
        );
    }

    drop(webview);
    drop(app);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn deep_verification_uses_the_real_budget_command_and_records_only_sanitized_evidence() {
    use deep_verify_loopback::KEY;
    use serde_json::{json, Value};
    use std::sync::atomic::Ordering;
    let temp = tempfile::tempdir().unwrap();
    let audit_path = temp.path().join("audit.jsonl");
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(temp.path().join("shared")),
            PathGuard::empty(),
            AuditStore::open(audit_path.clone()),
            "community-test",
        ),
        process_probe: Box::new(Stopped),
    };
    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let (url, requests, driver) = deep_verify_loopback::start();
    let mut options = json!({
        "protocol":"open-ai","baseUrl":url,"model":"fixture-model","checks":["tokenCount"],
        "contextLength":"standard","baseline":null,"samplesPerGroup":8,
    });
    let budget: Value = call_ipc(
        &webview,
        "estimate_model_verification",
        json!({"selection":options}),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(budget["maxRequests"], 2);
    assert_eq!(requests.load(Ordering::Acquire), 0);
    let mut malformed = options.clone();
    malformed["protocol"] = json!(KEY);
    let invalid = call_ipc(
        &webview,
        "estimate_model_verification",
        json!({"selection":malformed}),
    )
    .unwrap_err();
    assert!(!invalid.contains(KEY));
    options["model"] = json!("changed");
    assert!(call_ipc(
        &webview,
        "run_model_verification",
        json!({
            "selection":options,"planId":budget["planId"],"apiKey":KEY
        })
    )
    .is_err());
    assert_eq!(requests.load(Ordering::Acquire), 0);
    options["model"] = json!("fixture-model");
    let report: Value = call_ipc(
        &webview,
        "run_model_verification",
        json!({
            "selection":options,"planId":budget["planId"],"apiKey":KEY
        }),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    driver.join().unwrap();
    assert_eq!(report["attemptedRequests"], 2);
    assert_eq!(report["completedRequests"], 2);
    assert_eq!(report["probeReports"][0]["detail"]["observed"], 63);
    assert_eq!(report["probeReports"][0]["verdict"], "observed");
    assert_eq!(
        report["probeReports"][0]["requests"][0]["requestedUrl"],
        format!("{url}/v1/responses/input_tokens")
    );
    assert!(!report.to_string().contains(KEY));
    let audit = fs::read_to_string(&audit_path).unwrap();
    assert!(audit.contains("verify-evidence") && !audit.contains(KEY));
    assert_eq!(audit.lines().count(), 1);
    assert!(audit.contains("收到 2 次 HTTP 响应"));
    // The fixture has closed its socket. Repeating the quoted request
    // must preserve the attempt count without reporting any HTTP response.
    let unavailable: Value = call_ipc(
        &webview,
        "run_model_verification",
        json!({"selection":options,"planId":budget["planId"],"apiKey":KEY}),
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(unavailable["attemptedRequests"], 2);
    assert_eq!(unavailable["completedRequests"], 0);
    assert_eq!(unavailable["probeReports"][0]["verdict"], "inconclusive");
    let audit = fs::read_to_string(audit_path).unwrap();
    assert_eq!(audit.lines().count(), 2);
    assert!(audit.contains("尝试 2 / 2 次计划请求，收到 0 次 HTTP 响应"));
    assert!(!audit.contains(KEY));
}
