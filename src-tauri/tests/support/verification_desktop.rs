//! Local HTTP fixtures for the bundled verification WebView. No production IPC is stubbed.
use super::{evaluate, loopback};
use cca_app_manager_lib::AppState;
use serde_json::{json, Value};
use std::{
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};

pub const CONTROL_KEY: &str = "SYNTHETIC_CONTROL_KEY";
const SIGNATURE: &str = "Afixture-private-signature";

fn bad(message: &str) -> (u16, Value) {
    (
        400,
        json!({"type":"error","error":{"type":"invalid_request_error","message":message}}),
    )
}

fn claude_signature(body: &Value, model: &str) -> (u16, Value) {
    let turn = &body["messages"][1];
    if turn.is_null() {
        return (
            200,
            json!({"role":"assistant","stop_reason":"tool_use","content":[
                {"type":"text","text":"fixture-private-note"},
                {"type":"thinking","thinking":"fixture-private-thinking","signature":SIGNATURE},
                {"type":"tool_use","name":"read_fixture_offset","id":"toolu_offline","input":{}}
            ]}),
        );
    }
    assert_eq!(turn["content"][1]["thinking"], "fixture-private-thinking");
    assert_eq!(body["messages"][2]["content"][0]["content"], "7");
    let signature = turn["content"][1]["signature"].as_str().unwrap();
    if signature != SIGNATURE {
        assert_eq!(signature, "Bfixture-private-signature");
        match model {
            "wrong-block" => return bad("messages.1.content.2: Invalid signature for tool_use"),
            "key-error" => return bad("Invalid signature for API key. Thinking is enabled."),
            "accept-edited" => (),
            _ => {
                return bad("messages[1].content[1].signature: Invalid signature in thinking block")
            }
        }
    }
    (
        200,
        json!({"role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"398"}]}),
    )
}

fn openai_text(text: &str, model: &str) -> Value {
    let (answer, input, cached) = if text.contains("Reference 1: ") {
        let reference = |i| {
            text.split_once(&format!("Reference {i}: "))
                .unwrap()
                .1
                .lines()
                .next()
                .unwrap()
        };
        let middle = if model == "lost-middle" {
            "lost"
        } else {
            reference(2)
        };
        (
            json!({"first":reference(1),"middle":middle,"last":reference(3)}).to_string(),
            text.len() / 4,
            0,
        )
    } else if text.starts_with("Multiply") {
        let nums: Vec<u32> = text
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|s| s.parse().ok())
            .collect();
        ((nums[0] * nums[1] + nums[2]).to_string(), 30, 0)
    } else if text.starts_with("Describe an imaginary") {
        ("A small town wakes up. The sky is bright.".into(), 30, 0)
    } else {
        assert!(text.contains("only the word ready"));
        ("ready".into(), 8200, 8192)
    };
    json!({"status":"completed","output":[{"type":"message","role":"assistant",
        "content":[{"type":"output_text","text":answer}]}],
        "usage":{"input_tokens":input,"output_tokens":10,"input_tokens_details":{"cached_tokens":cached}}})
}

fn reply(method: &str, path: &str, b: Value) -> (u16, Value) {
    let claude = path.starts_with("/anthropic/");
    let gemini = path.starts_with("/gemini/");
    if method == "GET" {
        assert!(path.ends_with("/models"));
        if path.starts_with("/denied/") {
            return (
                401,
                json!({"error":{"type":"authentication_error","message":"fixture-private-denial"}}),
            );
        }
        return (
            200,
            if gemini {
                json!({"models":[{"name":"models/good"}]})
            } else {
                json!({"data":[{"id":"good"}]})
            },
        );
    }
    assert_eq!(method, "POST");
    let model = if gemini {
        path.split_once("/models/")
            .unwrap()
            .1
            .split_once(':')
            .unwrap()
            .0
    } else {
        b["model"].as_str().unwrap()
    };
    if path.ends_with("/input_tokens")
        || path.ends_with("/count_tokens")
        || path.ends_with(":countTokens")
    {
        if model == "missing" {
            return (
                404,
                json!({"error":{"type":"invalid_request_error","message":"Invalid URL (POST /v1/responses/input_tokens)"}}),
            );
        }
        let n = if matches!(model, "zero" | "partial") {
            0
        } else {
            42
        };
        return (
            200,
            if gemini {
                json!({"totalTokens":n})
            } else {
                json!({"input_tokens":n})
            },
        );
    }
    if b.get("thinking").is_some() {
        assert!(claude);
        return claude_signature(&b, model);
    }
    if b["input"].is_number()
        || b["messages"].is_number()
        || b["contents"].is_number()
        || b["tools"][0]["name"].is_number()
        || b["tools"][0]["functionDeclarations"][0]["name"].is_number()
    {
        return if gemini {
            (
                400,
                json!({"error":{"status":"INVALID_ARGUMENT","code":400,"message":"fixture-private-error"}}),
            )
        } else {
            bad("fixture-private-error")
        };
    }
    if b.get("tools").is_some() {
        let prompt = if gemini {
            &b["contents"][0]["parts"][0]["text"]
        } else if claude {
            &b["messages"][0]["content"]
        } else {
            &b["input"][0]["content"][0]["text"]
        };
        let marker = prompt
            .as_str()
            .unwrap()
            .split_whitespace()
            .last()
            .unwrap()
            .trim_end_matches('.');
        let args = json!({"marker":if model == "different" {"wrong"} else {marker}});
        let result = if claude {
            let reason = if model == "wrong-block" {
                "max_tokens"
            } else {
                "tool_use"
            };
            json!({"stop_reason":reason,"content":[{"type":"tool_use","name":"record_marker","id":"toolu_fixture","input":args}]})
        } else if gemini {
            let reason = if model == "cut" { "MAX_TOKENS" } else { "STOP" };
            json!({"candidates":[{"finishReason":reason,"content":{"parts":[{"functionCall":{"name":"record_marker","args":args}}]}}]})
        } else {
            let outer = if model == "zero" {
                "incomplete"
            } else {
                "completed"
            };
            let inner = if model == "partial" {
                "incomplete"
            } else {
                "completed"
            };
            json!({"status":outer,"output":[{"type":"function_call","status":inner,"name":"record_marker","arguments":args.to_string()}]})
        };
        return (200, result);
    }
    if let Some(text) = b["input"].as_str() {
        return (200, openai_text(text, model));
    }
    if model == "missing" {
        return bad("fixture-private-rejection");
    }
    let n = match model {
        "zero" | "wrong-block" => 0,
        "partial" => 4,
        "different" => 60,
        _ => 42,
    };
    (
        200,
        if claude {
            json!({"usage":{"input_tokens":0,"cache_read_input_tokens":n,"output_tokens":3}})
        } else if gemini {
            json!({"usageMetadata":{"promptTokenCount":n,"candidatesTokenCount":3}})
        } else {
            json!({"status":"completed","usage":{"input_tokens":n,"output_tokens":3}})
        },
    )
}

pub fn verify(window: &WebviewWindow) -> usize {
    // Give the real progress bar a competing cancellable task, as on a slow startup.
    // Only the operation guard is needed here. No external catalog request is made.
    let app = window.state::<AppState>();
    let tracker = &app.coordinator.operation_tracker;
    let background = tracker.enter("catalog-fetch", "", workbench::OperationPhase::Preparing);
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    let control = TcpListener::bind("127.0.0.1:0").unwrap();
    // Deliberately withhold a response until cancellation. Do not rely on a
    // server delay or attempt to cancel before the first connection arrives.
    let pending = TcpListener::bind("127.0.0.1:0").unwrap();
    pending.set_nonblocking(true).unwrap();
    let mut held = None;
    let args = json!({
        "nativeTick": cfg!(target_os = "macos"),
        "pending":format!("http://{}/waiting", pending.local_addr().unwrap()),
        "target":format!("http://{}",target.local_addr().unwrap()), "key":loopback::KEY,
        "control":format!("http://{}/control",control.local_addr().unwrap()), "controlKey":CONTROL_KEY
    });
    let stop = Arc::new(AtomicBool::new(false));
    let count = Arc::new(AtomicUsize::new(0));
    let finished = stop.clone();
    let hits = count.clone();
    let server = thread::spawn(move || {
        target.set_nonblocking(true).unwrap();
        control.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(180);
        while !finished.load(Ordering::Acquire) && Instant::now() < deadline {
            for (listener, key) in [(&target, loopback::KEY), (&control, CONTROL_KEY)] {
                match listener.accept() {
                    Ok((socket, _)) => {
                        hits.fetch_add(1, Ordering::Release);
                        loopback::exchange(socket, key, reply);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
                    Err(e) => panic!("loopback: {e}"),
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
    });
    let script = include_str!("verification_desktop.js");
    window.eval(format!("({script})({args})")).unwrap();
    let until = Instant::now() + Duration::from_secs(165);
    let mut stage = String::new();
    // Drive the test from the existing native poll when WebKit throttles timers.
    let poll = if cfg!(target_os = "macos") {
        r#"(window.dispatchEvent(new Event("cca-verification-tick")), window.__verificationTest || null)"#
    } else {
        "window.__verificationTest || null"
    };
    let state = loop {
        let s = evaluate(window, poll);
        let name = s["stage"].as_str().unwrap_or("starting");
        if stage != name {
            stage = name.to_string();
            eprintln!("WebView: {stage}");
        }
        if s["done"] == true || Instant::now() >= until || server.is_finished() {
            break s;
        }
        if s["cancelling"] == true && held.is_none() {
            match pending.accept() {
                Ok((socket, _)) => {
                    held = Some(socket);
                    window
                        .eval("window.__verificationTest.connected = true")
                        .unwrap();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
                Err(e) => panic!("pending request: {e}"),
            }
        }
        if s["gate"] == true {
            if s["resize"] == true {
                window
                    .set_size(tauri::LogicalSize::new(940., 640.))
                    .unwrap();
            }
            assert_eq!(
                s["expected"],
                count.load(Ordering::Acquire),
                "unexpected request during {stage}"
            );
            window
                .eval("window.__verificationTest.gate = false")
                .unwrap();
        }
        thread::sleep(Duration::from_millis(60));
    };
    stop.store(true, Ordering::Release);
    server.join().unwrap();
    assert_eq!(state["done"], true, "desktop timeout: {state}");
    assert!(state["error"].is_null(), "desktop assertion: {state}");
    assert!(held.is_some());
    assert!(
        tracker
            .snapshot()
            .operations
            .iter()
            .any(|op| { op.operation_kind == "catalog-fetch" && op.cancellable }),
        "cancelling verification must not cancel catalog discovery"
    );
    drop(background);
    assert_eq!(
        pending.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(state["expected"], count.load(Ordering::Acquire));
    eprintln!("WebView desktop summary: {state}");
    state["runs"].as_u64().unwrap() as usize
}
