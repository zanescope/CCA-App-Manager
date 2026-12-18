//! Suite D extended evidence through the native transport against independent loopback servers.
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
use verifier::{
    evidence::{
        estimate_verification, verify_evidence_controlled, BaselineConclusion, BaselineTarget,
        ContextLength, CountFailure, ProbeCheck, ProbeDetails, ProbeVerdict, ToolNegativeResult,
        VerificationSelection,
    },
    ApiProtocol, CancellationToken, VerifierError,
};

const TEST_KEY: &str = "mock-only-evidence-key";
const BASE_KEY: &str = "mock-only-control-key";

struct Request {
    path: String,
    headers: BTreeMap<String, String>,
    body: Value,
}
struct Response {
    status: u16,
    body: Value,
    location: Option<String>,
}
impl Response {
    fn json(body: Value) -> Self {
        Self {
            status: 200,
            body,
            location: None,
        }
    }
    fn bad(body: Value) -> Self {
        Self {
            status: 400,
            body,
            location: None,
        }
    }
}

struct Mock {
    endpoint: String,
    hits: Arc<AtomicUsize>,
    end: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Drop for Mock {
    fn drop(&mut self) {
        self.end.store(true, Ordering::Release);
        let joined = self.thread.take().unwrap().join();
        if !thread::panicking() {
            joined.unwrap();
        }
    }
}
impl Mock {
    fn start(fixture: impl Fn(Request) -> Response + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let end = Arc::new(AtomicBool::new(false));
        let counter = hits.clone();
        let shutdown = end.clone();
        let handle = thread::spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                if let Ok((mut socket, _)) = listener.accept() {
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(3)))
                        .unwrap();
                    let Some(request) = read_request(&mut socket) else {
                        continue;
                    };
                    counter.fetch_add(1, Ordering::Release);
                    let response = fixture(request);
                    let data = serde_json::to_vec(&response.body).unwrap();
                    let loc = response
                        .location
                        .map(|url| format!("Location: {url}\r\n"))
                        .unwrap_or_default();
                    let message = format!("HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{loc}Connection: close\r\n\r\n", response.status, data.len());
                    let _ = socket
                        .write_all(message.as_bytes())
                        .and_then(|_| socket.write_all(&data));
                } else {
                    thread::sleep(Duration::from_millis(2));
                }
            }
        });
        Self {
            endpoint,
            hits,
            end,
            thread: Some(handle),
        }
    }
}

fn read_request(socket: &mut TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut verb = line.split_ascii_whitespace();
    assert_eq!(verb.next(), Some("POST"));
    let path = verb.next()?.to_string();
    let mut headers = BTreeMap::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':')?;
        headers.insert(name.to_ascii_lowercase(), value.trim().to_string());
    }
    let mut bytes = vec![0; headers.get("content-length")?.parse().ok()?];
    reader.read_exact(&mut bytes).ok()?;
    Some(Request {
        path,
        headers,
        body: serde_json::from_slice(&bytes).ok()?,
    })
}

fn select(server: &Mock, protocol: ApiProtocol, checks: &[ProbeCheck]) -> VerificationSelection {
    VerificationSelection {
        protocol,
        checks: checks.to_vec(),
        base_url: server.endpoint.clone(),
        model: "mock-model".into(),
        context_length: ContextLength::Standard,
        baseline: None,
        samples_per_group: 8,
    }
}

async fn execute(selection: &VerificationSelection) -> verifier::evidence::VerificationEvidence {
    let estimate = estimate_verification(selection).unwrap();
    verify_evidence_controlled(
        selection,
        TEST_KEY,
        BASE_KEY,
        &estimate.plan_id,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
}

fn signed_turn() -> Value {
    json!({"role":"assistant","stop_reason":"tool_use","content":[
        {"type":"thinking","thinking":"","signature":"Abcdefgh9"},
        {"type":"text","text":"synthetic-private-note"},
        {"type":"tool_use","name":"read_fixture_offset","id":"toolu_fixture-1","input":{}}
    ]})
}

fn complete_turn() -> Value {
    json!({"role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"398"}]})
}

#[tokio::test]
async fn anthropic_thinking_cache_count_and_native_tools_use_native_envelopes() {
    let cache_calls = AtomicUsize::new(0);
    let thinking_calls = AtomicUsize::new(0);
    let server = Mock::start(move |request| {
        let Request {
            path,
            headers,
            body,
        } = request;
        assert_eq!(headers.get("x-api-key").map(String::as_str), Some(TEST_KEY));
        assert_eq!(
            headers.get("anthropic-version").map(String::as_str),
            Some("2023-06-01")
        );
        assert!(!headers.contains_key("authorization"));
        if path == "/v1/messages/count_tokens" {
            assert!(body.get("max_tokens").is_none());
            return Response::json(json!({"input_tokens":60}));
        }
        assert_eq!(path, "/v1/messages");
        let messages = &body["messages"];
        if body.get("thinking").is_some() {
            let index = thinking_calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(body["tool_choice"]["type"], "auto");
            assert_eq!(body["tools"].as_array().unwrap().len(), 1);
            assert_eq!(body["tools"][0]["name"], "read_fixture_offset");
            if index == 0 {
                assert_eq!(messages.as_array().unwrap().len(), 1);
                return Response::json(signed_turn());
            }
            let mut expected = signed_turn()["content"].clone();
            assert_eq!(messages.as_array().unwrap().len(), 3);
            assert_eq!(messages[1]["role"], "assistant");
            assert_eq!(
                messages[2],
                json!({"role":"user","content":[
                    {"type":"tool_result","tool_use_id":"toolu_fixture-1","content":"7"}
                ]})
            );
            if index == 2 {
                expected[0]["signature"] = json!("Bbcdefgh9");
                assert_eq!(messages[1]["content"], expected);
                return Response::bad(
                    json!({"type":"error","error":{"type":"invalid_request_error","message":format!("Invalid thinking signature {TEST_KEY}")}}),
                );
            }
            assert_eq!(index, 1);
            assert_eq!(messages[1]["content"], expected);
            return Response::json(complete_turn());
        }
        if messages.is_number() || body["tools"][0]["name"].is_number() {
            assert_ne!(messages.is_number(), body.get("tools").is_some());
            return Response::bad(
                json!({"type":"error","error":{"type":"invalid_request_error","message":TEST_KEY}}),
            );
        }
        if body.get("tools").is_some() {
            assert_eq!(body["tools"][0]["strict"], true);
            let marker = messages[0]["content"]
                .as_str()
                .unwrap()
                .split_whitespace()
                .last()
                .unwrap()
                .trim_end_matches('.');
            return Response::json(
                json!({"content":[{"type":"tool_use","name":"record_marker","input":{"marker":marker}}]}),
            );
        }
        if body.get("system").is_some() {
            let text = body["system"][0]["text"].as_str().unwrap();
            assert_eq!(text.len(), 32768);
            assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
            let first = cache_calls.fetch_add(1, Ordering::SeqCst) == 0;
            return Response::json(json!({"content":[{"type":"text","text":"ready"}],"usage":{
                "input_tokens":2,"output_tokens":3,
                "cache_creation_input_tokens":if first {58} else {0},"cache_read_input_tokens": if first {0} else {58}
            }}));
        }
        Response::json(json!({"content":[{"type":"text","text":TEST_KEY}],"usage":{
            "input_tokens":2,"cache_creation_input_tokens":18,"cache_read_input_tokens":40,"output_tokens":2
        }}))
    });
    let options = select(
        &server,
        ApiProtocol::Anthropic,
        &[
            ProbeCheck::ThinkingSignature,
            ProbeCheck::PromptCache,
            ProbeCheck::TokenCount,
            ProbeCheck::NativeTools,
        ],
    );
    let report = execute(&options).await;
    assert_eq!(report.completed_requests, 10);
    assert!(report
        .probe_reports
        .iter()
        .all(|probe| probe.verdict == ProbeVerdict::Observed));
    assert!(report.probe_reports.iter().any(|probe| matches!(
        &probe.detail,
        ProbeDetails::TokenCount {
            observed: Some(60),
            ..
        }
    )));
    let projected = serde_json::to_string(&report).unwrap();
    for marker in [
        TEST_KEY,
        "Abcdefgh9",
        "Bbcdefgh9",
        "synthetic-private-note",
        "toolu_fixture-1",
    ] {
        assert!(!projected.contains(marker));
    }
}

async fn check_signature_probe(replies: Vec<Response>, expected: ProbeVerdict) {
    let attempts = replies.len();
    let replies = std::sync::Mutex::new(replies.into_iter());
    let server = Mock::start(move |_| replies.lock().unwrap().next().expect("extra request"));
    let report = execute(&select(
        &server,
        ApiProtocol::Anthropic,
        &[ProbeCheck::ThinkingSignature],
    ))
    .await;
    assert_eq!(report.planned_requests, 3);
    assert_eq!(usize::from(report.attempted_requests), attempts);
    assert_eq!(server.hits.load(Ordering::Acquire), attempts);
    let probe = &report.probe_reports[0];
    assert_eq!(probe.verdict, expected);
    let ProbeDetails::ThinkingSignature {
        captured,
        original_accepted,
        modified_rejected,
    } = &probe.detail
    else {
        panic!("wrong probe");
    };
    assert_eq!(*captured, attempts >= 2);
    assert_eq!(*original_accepted, attempts == 3);
    assert_eq!(*modified_rejected, expected == ProbeVerdict::Observed);
}

#[tokio::test]
async fn thinking_requires_one_signed_tool_call_and_never_executes_untrusted_content() {
    let initial = signed_turn();
    let signature = &initial["content"][0];
    let call = &initial["content"][2];
    let mut partial = initial.clone();
    partial["stop_reason"] = json!("max_tokens");
    let mut cases = vec![complete_turn(), partial];
    for blocks in [
        json!([signature]),
        json!([call]),
        json!([signature, call, call]),
        json!([signature, signature, call]),
        json!([signature, {"type":"server_tool_use"}, call]),
    ] {
        cases.push(json!({"stop_reason":"tool_use","content":blocks}));
    }
    for (block, field, value) in [
        (0, "signature", json!("")),
        (0, "signature", json!("malformed\nsignature")),
        (0, "thinking", json!("a".repeat(128 * 1024))),
        (1, "text", json!(TEST_KEY)),
        (2, "id", json!("bad\r\nid")),
        (2, "id", json!("x".repeat(129))),
        (2, "id", json!("")),
        (2, "name", json!("other_tool")),
        (2, "input", json!({"unexpected":true})),
        (2, "payload", json!({"unexpected":true})),
        (2, "caller", json!({"type":"code_execution"})),
    ] {
        let mut invalid = initial.clone();
        invalid["content"][block][field] = value;
        cases.push(invalid);
    }
    for body in cases {
        check_signature_probe(vec![Response::json(body)], ProbeVerdict::Inconclusive).await;
    }
}

#[tokio::test]
async fn thinking_only_mutates_an_accepted_replay_and_requires_a_specific_rejection() {
    let invalid = |message: &str| {
        Response::bad(json!({
            "error":{"type":"invalid_request_error","message":message}
        }))
    };
    let refusal = || {
        let mut response = complete_turn();
        response["stop_reason"] = json!("refusal");
        Response::json(response)
    };
    for original in [
        Response::json(json!({"content":[{"type":"text","text":"397"}]})),
        Response::json(json!({"content":[{"type":"text","text":"not 398"}]})),
        invalid("Invalid thinking signature"),
        refusal(),
        Response::json(signed_turn()),
        Response::json(json!({})),
    ] {
        check_signature_probe(
            vec![Response::json(signed_turn()), original],
            ProbeVerdict::Inconclusive,
        )
        .await;
    }
    for (modified, expected) in [
        (
            invalid("Thinking blocks cannot be modified"),
            ProbeVerdict::Observed,
        ),
        (
            invalid("Invalid `signature` in `thinking` block"),
            ProbeVerdict::Observed,
        ),
        (Response::json(complete_turn()), ProbeVerdict::Mismatch),
        (
            Response::bad(json!({"type":"error","error":{"type":"upstream_error",
            "message":"messages.1.content.0: Invalid signature in thinking block"}})),
            ProbeVerdict::Observed,
        ),
        (
            invalid("messages.1.content.1: tool result cannot be modified"),
            ProbeVerdict::Inconclusive,
        ),
        (
            Response::json(json!({"content":[{"type":"text","text":"398"}]})),
            ProbeVerdict::Inconclusive,
        ),
        (
            Response::json(json!({"content":[{"type":"text","text":"399"}]})),
            ProbeVerdict::Inconclusive,
        ),
        (
            invalid("Invalid signature for API key"),
            ProbeVerdict::Inconclusive,
        ),
        (invalid("Invalid tool result"), ProbeVerdict::Inconclusive),
        (
            invalid("Invalid authentication signature"),
            ProbeVerdict::Inconclusive,
        ),
        (refusal(), ProbeVerdict::Inconclusive),
        (Response::json(json!({})), ProbeVerdict::Inconclusive),
    ] {
        check_signature_probe(
            vec![
                Response::json(signed_turn()),
                Response::json(complete_turn()),
                modified,
            ],
            expected,
        )
        .await;
    }
}

#[tokio::test]
async fn signature_rejection_must_target_the_modified_block() {
    use ProbeVerdict::{Inconclusive, Observed};
    for (index, message, param, expected) in [
        (
            0,
            "messages.1.content.2: Invalid signature for tool_use",
            None,
            Inconclusive,
        ),
        (
            0,
            "Invalid signature for API key. Thinking is enabled.",
            None,
            Inconclusive,
        ),
        (
            0,
            "Invalid signature for tool_use. Thinking blocks are enabled.",
            None,
            Inconclusive,
        ),
        (
            0,
            "messages.1.content.0: Invalid signature for API key",
            None,
            Inconclusive,
        ),
        (
            0,
            "messages[1].content[2]: Invalid thinking signature",
            None,
            Inconclusive,
        ),
        (
            0,
            "messages.3.content.0: Invalid signature in thinking block",
            None,
            Inconclusive,
        ),
        (
            0,
            "Invalid thinking signature",
            Some("messages.1.content.1.signature"),
            Inconclusive,
        ),
        (
            1,
            "messages.1.content.10: Invalid signature",
            None,
            Inconclusive,
        ),
        (
            1,
            "messages.1.content.0: Invalid thinking signature",
            None,
            Inconclusive,
        ),
        (1, "messages.1.content.1: Invalid signature", None, Observed),
        (
            1,
            "messages[1].content[1].signature: Signature is invalid",
            None,
            Observed,
        ),
        (
            1,
            "Invalid signature",
            Some("messages[1].content[1].signature"),
            Observed,
        ),
        (0, "思考块签名无效", None, Observed),
    ] {
        let mut turn = signed_turn();
        turn["content"].as_array_mut().unwrap().swap(0, index);
        let error = json!({"type":"invalid_request_error","message":message,"param":param});
        check_signature_probe(
            vec![
                Response::json(turn),
                Response::json(complete_turn()),
                Response::bad(json!({"type":"error","error":error})),
            ],
            expected,
        )
        .await;
    }
}

#[tokio::test]
async fn claude_bearer_is_target_only_across_all_layers_without_extra_requests() {
    let candidate = Mock::start(|request| {
        assert_eq!(
            request.headers["authorization"],
            format!("Bearer {TEST_KEY}")
        );
        assert!(!request.headers.contains_key("x-api-key"));
        assert_eq!(request.headers["anthropic-version"], "2023-06-01");
        assert_eq!(request.body["model"], "mock-model");
        assert!(request.body["messages"].is_array());
        if request.path == "/v1/messages/count_tokens" {
            return Response::json(json!({"input_tokens":42}));
        }
        assert_eq!(request.path, "/v1/messages");
        Response::json(json!({
            "content":[{"type":"text","text":"answer"}],
            "usage":{"input_tokens":42,"output_tokens":2}
        }))
    });
    let baseline = Mock::start(|request| {
        assert_eq!(request.path, "/v1/messages");
        assert_eq!(request.headers["x-api-key"], BASE_KEY);
        assert_eq!(request.headers["anthropic-version"], "2023-06-01");
        assert!(!request.headers.contains_key("authorization"));
        Response::json(json!({"content":[{"type":"text","text":"answer"}]}))
    });
    let mut options = select(
        &candidate,
        ApiProtocol::Anthropic,
        &[
            ProbeCheck::TokenCount,
            ProbeCheck::LongContext,
            ProbeCheck::Baseline,
        ],
    );
    options.baseline = Some(BaselineTarget {
        base_url: baseline.endpoint.clone(),
        model: "reference-model".into(),
    });
    let estimate = estimate_verification(&options).unwrap();
    let report = verifier::evidence::verify_evidence_with_auth(
        &options,
        TEST_KEY,
        verifier::AuthMode::ClaudeBearer,
        BASE_KEY,
        &estimate.plan_id,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(candidate.hits.load(Ordering::Acquire), 2 + 3 + 16);
    assert_eq!(baseline.hits.load(Ordering::Acquire), 16);
    assert_eq!(report.completed_requests, estimate.max_requests);
    assert_eq!(report.protocol, ApiProtocol::Anthropic);
    let projected = serde_json::to_string(&report).unwrap();
    assert!(!projected.contains(TEST_KEY) && !projected.contains(BASE_KEY));
}

#[tokio::test]
async fn responses_and_gemini_count_and_tool_probes_follow_distinct_protocols() {
    for protocol in [ApiProtocol::OpenAi, ApiProtocol::Gemini] {
        let server = Mock::start(move |request| {
            let Request {
                path,
                headers,
                body,
            } = request;
            let openai = protocol == ApiProtocol::OpenAi;
            assert_eq!(
                headers
                    .get(if openai {
                        "authorization"
                    } else {
                        "x-goog-api-key"
                    })
                    .unwrap(),
                &if openai {
                    format!("Bearer {TEST_KEY}")
                } else {
                    TEST_KEY.to_string()
                }
            );
            assert!(!path.contains(TEST_KEY));
            if path.ends_with(":countTokens") || path.ends_with("/input_tokens") {
                return Response::json(if openai {
                    json!({"input_tokens":42})
                } else {
                    json!({"totalTokens":42})
                });
            }
            let input = if openai {
                assert_eq!(path, "/v1/responses");
                assert_eq!(body["store"], false);
                &body["input"]
            } else {
                assert_eq!(path, "/v1beta/models/mock-model:generateContent");
                &body["contents"]
            };
            let name = if openai {
                &body["tools"][0]["name"]
            } else {
                &body["tools"][0]["functionDeclarations"][0]["name"]
            };
            if input.is_number() || name.is_number() {
                assert_ne!(input.is_number(), body.get("tools").is_some());
                return Response::bad(if openai {
                    json!({"error":{"type":"invalid_request_error","message":TEST_KEY}})
                } else {
                    json!({"error":{"code":400,"status":"INVALID_ARGUMENT","message":TEST_KEY}})
                });
            }
            if body.get("tools").is_some() {
                let ask = if openai {
                    assert_eq!(body["tool_choice"], "required");
                    assert_eq!(body["tools"].as_array().unwrap().len(), 1);
                    assert_eq!(body["tools"][0]["strict"], true);
                    assert_eq!(body["parallel_tool_calls"], false);
                    assert_eq!(input[0]["role"], "user");
                    assert_eq!(input[0]["content"][0]["type"], "input_text");
                    input[0]["content"][0]["text"].as_str().unwrap()
                } else {
                    input[0]["parts"][0]["text"].as_str().unwrap()
                };
                let marker = ask.split_whitespace().last().unwrap().trim_end_matches('.');
                let fields = json!({"marker":marker});
                return Response::json(if openai {
                    json!({"status":"completed","output":[{"type":"function_call","name":"record_marker","arguments":fields.to_string()}]})
                } else {
                    json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"record_marker","args":fields}}]}}]})
                });
            }
            Response::json(if openai {
                json!({"usage":{"input_tokens":42}})
            } else {
                json!({"usageMetadata":{"promptTokenCount":42}})
            })
        });
        let options = select(
            &server,
            protocol,
            &[ProbeCheck::TokenCount, ProbeCheck::NativeTools],
        );
        let report = execute(&options).await;
        assert_eq!(report.completed_requests, 5);
        assert!(report
            .probe_reports
            .iter()
            .all(|probe| probe.verdict == ProbeVerdict::Observed));
    }
}

#[tokio::test]
async fn responses_count_and_generation_share_input_even_when_counting_is_unavailable() {
    for (count_status, generation_status) in [(404, 400), (404, 200), (200, 400), (200, 200)] {
        let transcript = std::sync::Mutex::new(Value::Null);
        let server = Mock::start(move |request| {
            let body = &request.body;
            let input = &body["input"];
            assert_eq!(input[0]["role"], "user");
            assert_eq!(input[0]["content"][0]["type"], "input_text");
            assert!(input[0]["content"][0]["text"].as_str().is_some());
            if request.path == "/v1/responses/input_tokens" {
                *transcript.lock().unwrap() = input.clone();
                assert!(body.get("max_output_tokens").is_none());
                return Response {
                    status: count_status,
                    // A numeric field in an HTTP error must never supply an independent count.
                    body: json!({"input_tokens":43}),
                    location: None,
                };
            }
            assert_eq!(request.path, "/v1/responses");
            assert_eq!(*input, *transcript.lock().unwrap());
            assert_eq!(body["store"], false);
            assert_eq!(body["max_output_tokens"], 128);
            Response {
                status: generation_status,
                body: json!({"usage":{"input_tokens":42}}),
                location: None,
            }
        });
        let plan = select(&server, ApiProtocol::OpenAi, &[ProbeCheck::TokenCount]);
        let result = execute(&plan).await;
        assert_eq!(result.attempted_requests, 2);
        assert_eq!(result.completed_requests, 2);
        let probe = &result.probe_reports[0];
        let ProbeDetails::TokenCount {
            counted, observed, ..
        } = &probe.detail
        else {
            panic!("missing comparison")
        };
        assert_eq!(*counted, (count_status == 200).then_some(43));
        assert_eq!(*observed, (generation_status == 200).then_some(42));
        assert_eq!(
            probe.verdict,
            if count_status == 200 && generation_status == 200 {
                ProbeVerdict::Observed
            } else {
                ProbeVerdict::Inconclusive
            }
        );
    }
}

#[tokio::test]
async fn nonempty_metering_keeps_zero_readings_but_never_compares_them() {
    use ApiProtocol::{Anthropic, OpenAi};
    use ProbeVerdict::{Inconclusive, Mismatch, Observed};
    for (protocol, count, total, expected) in [
        (OpenAi, 0, 0, Inconclusive),
        (OpenAi, 0, 4, Inconclusive),
        (Anthropic, 42, 0, Inconclusive),
        (Anthropic, 42, 42, Observed),
        (Anthropic, 42, 51, Mismatch),
    ] {
        let server = Mock::start(move |request| {
            if protocol == OpenAi {
                let text = request.body["input"][0]["content"][0]["text"]
                    .as_str()
                    .unwrap();
                assert!(!text.is_empty());
                if request.path == "/v1/responses/input_tokens" {
                    return Response::json(json!({"input_tokens":count}));
                }
                assert_eq!(request.path, "/v1/responses");
                return Response::json(json!({"usage":{"input_tokens":total}}));
            }
            let text = request.body["messages"][0]["content"].as_str().unwrap();
            assert!(!text.is_empty());
            if request.path == "/v1/messages/count_tokens" {
                return Response::json(json!({"input_tokens":count}));
            }
            assert_eq!(request.path, "/v1/messages");
            // An entirely cached input still has a positive total.
            Response::json(json!({"usage":{"input_tokens":0,"cache_read_input_tokens":total}}))
        });
        let report = execute(&select(&server, protocol, &[ProbeCheck::TokenCount])).await;
        let probe = &report.probe_reports[0];
        assert_eq!(report.attempted_requests, 2);
        assert_eq!(probe.verdict, expected, "count={count}, total={total}");
        assert_eq!(
            probe.requests[1].usage.as_ref().unwrap().input_tokens,
            total
        );
        assert!(matches!(
            probe.detail,
            ProbeDetails::TokenCount {
                counted: Some(a), observed: Some(b), tolerance, count_failure: None
            } if a == count && b == total && tolerance == (expected != Inconclusive).then_some(8)
        ));
    }
}

#[tokio::test]
async fn count_failures_keep_model_auth_and_route_errors_separate() {
    for (status, code, expected) in [
        (401, "", CountFailure::Authorization),
        (403, "model_not_found", CountFailure::Authorization),
        (404, "model_not_found", CountFailure::ModelUnavailable),
        (404, "endpoint_not_found", CountFailure::EndpointUnavailable),
        (404, "invalid_url", CountFailure::EndpointUnavailable),
        (404, "", CountFailure::NotFound),
        (405, "", CountFailure::EndpointUnavailable),
        (503, "", CountFailure::Unknown),
    ] {
        let server = Mock::start(move |request| {
            if request.path == "/v1/messages/count_tokens" {
                return Response {
                    status,
                    body: json!({"error":{"code":code,"message":if code == "invalid_url" {
                        "Invalid URL (POST /v1/messages/count_tokens)"
                    } else { TEST_KEY }}}),
                    location: None,
                };
            }
            Response::json(json!({"usage":{"input_tokens":23}}))
        });
        let report = execute(&select(
            &server,
            ApiProtocol::Anthropic,
            &[ProbeCheck::TokenCount],
        ))
        .await;
        assert_eq!(report.probe_reports[0].verdict, ProbeVerdict::Inconclusive);
        assert!(
            matches!(report.probe_reports[0].detail, ProbeDetails::TokenCount {
            counted: None, observed: Some(23), count_failure: Some(reason), ..
        } if reason == expected)
        );
        assert!(!serde_json::to_string(&report).unwrap().contains(TEST_KEY));
    }
}

#[tokio::test]
async fn tool_rejection_never_substitutes_for_a_valid_call() {
    for protocol in [ApiProtocol::OpenAi, ApiProtocol::Anthropic] {
        let server = Mock::start(|_| {
            Response::bad(json!({
                "type":"error","error":{"type":"invalid_request_error","message":TEST_KEY}
            }))
        });
        let report = execute(&select(&server, protocol, &[ProbeCheck::NativeTools])).await;
        assert_eq!(report.attempted_requests, 3);
        let probe = &report.probe_reports[0];
        assert_eq!(probe.verdict, ProbeVerdict::Inconclusive);
        assert!(matches!(
            probe.detail,
            ProbeDetails::NativeTools {
                schema_valid: false,
                tool_error: ToolNegativeResult::Native,
                request_error: ToolNegativeResult::Native,
                ..
            }
        ));
        assert!(!serde_json::to_string(&report).unwrap().contains(TEST_KEY));
    }
}

#[tokio::test]
async fn tool_success_requires_a_finished_response_and_call_even_with_valid_arguments() {
    use ApiProtocol::{Anthropic, Gemini, OpenAi};
    use ProbeVerdict::{Inconclusive, Observed};
    for (protocol, finish, call_status, expected) in [
        (OpenAi, "incomplete", "completed", Inconclusive),
        (OpenAi, "incomplete", "incomplete", Inconclusive),
        (OpenAi, "completed", "incomplete", Inconclusive),
        (OpenAi, "completed", "in_progress", Inconclusive),
        (OpenAi, "completed", "completed", Observed),
        (Anthropic, "max_tokens", "", Inconclusive),
        (Anthropic, "refusal", "", Inconclusive),
        (Anthropic, "tool_use", "", Observed),
        (Gemini, "MAX_TOKENS", "", Inconclusive),
        (Gemini, "STOP", "", Observed),
    ] {
        let server = Mock::start(move |request| {
            let body = &request.body;
            let (name, prompt) = match protocol {
                OpenAi => (
                    &body["tools"][0]["name"],
                    &body["input"][0]["content"][0]["text"],
                ),
                Anthropic => (&body["tools"][0]["name"], &body["messages"][0]["content"]),
                Gemini => (
                    &body["tools"][0]["functionDeclarations"][0]["name"],
                    &body["contents"][0]["parts"][0]["text"],
                ),
            };
            if !name.is_string() {
                return Response::bad(if protocol == Gemini {
                    json!({"error":{"code":400,"status":"INVALID_ARGUMENT","message":"Wrong type"}})
                } else {
                    json!({"type":"error","error":{"type":"invalid_request_error","message":"Wrong type"}})
                });
            }
            let marker = prompt
                .as_str()
                .unwrap()
                .split_whitespace()
                .last()
                .unwrap()
                .trim_end_matches('.');
            let args = json!({"marker":marker});
            Response::json(match protocol {
                OpenAi => {
                    json!({"status":finish,"output":[{"type":"function_call","name":"record_marker",
                    "call_id":"call_fixture","status":call_status,"arguments":args.to_string()}]})
                }
                Anthropic => {
                    json!({"stop_reason":finish,"content":[{"type":"tool_use","name":"record_marker",
                    "id":"toolu_fixture","input":args}]})
                }
                Gemini => json!({"candidates":[{"finishReason":finish,"content":{"parts":[
                    {"functionCall":{"name":"record_marker","args":args}}
                ]}}]}),
            })
        });
        let report = execute(&select(&server, protocol, &[ProbeCheck::NativeTools])).await;
        let probe = &report.probe_reports[0];
        assert_eq!(report.attempted_requests, 3);
        assert_eq!(probe.verdict, expected, "{finish} / {call_status}");
        assert!(matches!(
            probe.detail,
            ProbeDetails::NativeTools {
                schema_valid, tool_error: ToolNegativeResult::Native,
                request_error: ToolNegativeResult::Native, ..
            } if schema_valid == (expected == Observed)
        ));
    }
}

#[tokio::test]
async fn valid_tool_and_nonstandard_rejection_show_a_format_difference() {
    for status in [400, 503] {
        let server = Mock::start(move |request| {
            if request.body["tools"][0]["name"].is_number() {
                assert!(request.body["input"].is_array());
                return Response::bad(
                    json!({"error":{"type":"invalid_request_error","message":TEST_KEY}}),
                );
            }
            if request.body["input"].is_number() {
                return Response {
                    status,
                    body: json!({"error":{"type":"gateway_error","message":TEST_KEY}}),
                    location: None,
                };
            }
            let prompt = request.body["input"][0]["content"][0]["text"]
                .as_str()
                .unwrap();
            let marker = prompt
                .split_whitespace()
                .last()
                .unwrap()
                .trim_end_matches('.');
            Response::json(json!({"status":"completed","output":[{
                "type":"function_call","name":"record_marker",
                "arguments":json!({"marker":marker}).to_string()
            }]}))
        });
        let selection = select(&server, ApiProtocol::OpenAi, &[ProbeCheck::NativeTools]);
        let report = execute(&selection).await;
        let probe = &report.probe_reports[0];
        assert!(matches!(
            probe.detail,
            ProbeDetails::NativeTools {
                schema_valid: true,
                tool_error: ToolNegativeResult::Native,
                request_error,
                ..
            } if request_error == if status == 400 {
                ToolNegativeResult::Gateway
            } else {
                ToolNegativeResult::Unknown
            }
        ));
        assert_eq!(
            probe.verdict,
            if status == 400 {
                ProbeVerdict::Mismatch
            } else {
                ProbeVerdict::Inconclusive
            }
        );
        assert!(!serde_json::to_string(&report).unwrap().contains(TEST_KEY));
    }
}

fn openai_text(prompt: &str, text: &str) -> Response {
    Response::json(
        json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}],
        "usage":{"input_tokens":prompt.len()/4,"output_tokens":15}}),
    )
}

#[tokio::test]
async fn messages_context_requires_complete_unambiguous_results() {
    for (mode, verdict) in [
        ("json", ProbeVerdict::Observed),
        ("wrong", ProbeVerdict::Mismatch),
        ("truncated", ProbeVerdict::Inconclusive),
        ("duplicate", ProbeVerdict::Inconclusive),
        ("prose", ProbeVerdict::Inconclusive),
    ] {
        let server = Mock::start(move |request| {
            assert_eq!(request.body["max_tokens"], 256);
            let input = request.body["messages"][0]["content"].as_str().unwrap();
            let marker = |n| {
                input
                    .split_once(&format!("Reference {n}: "))
                    .unwrap()
                    .1
                    .lines()
                    .next()
                    .unwrap()
            };
            let text = json!({
                "first":marker(1),
                "middle":if mode == "wrong" {"wrong"} else {marker(2)},
                "last":marker(3)
            })
            .to_string();
            let answer = match mode {
                "prose" => format!("Possibly: {text}"),
                "duplicate" => text.replacen('{', "{\"first\":\"another\",", 1),
                _ => format!("```json\r\n{text}\r\n```"),
            };
            Response::json(json!({
                "content":[{"type":"text","text":answer}],
                "stop_reason": if mode == "truncated" {"max_tokens"} else {"end_turn"},
                "usage":{"input_tokens":13620, "output_tokens":91}
            }))
        });
        let options = select(&server, ApiProtocol::Anthropic, &[ProbeCheck::LongContext]);
        assert_eq!(
            estimate_verification(&options).unwrap().max_output_tokens,
            768
        );
        let report = execute(&options).await;
        assert_eq!(report.attempted_requests, 3);
        assert_eq!(report.probe_reports[0].verdict, verdict, "mode={mode}");
        assert!(!serde_json::to_string(&report).unwrap().contains("VX-"));
    }
}

#[tokio::test]
async fn context_places_three_fresh_targets_and_requires_all_positions_and_usage() {
    let seen = std::sync::Mutex::new(std::collections::BTreeSet::new());
    let server = Mock::start(move |request| {
        let prompt = request.body["input"].as_str().unwrap();
        let mut values = serde_json::Map::new();
        for (index, name) in ["first", "middle", "last"].iter().enumerate() {
            let label = format!("Reference {}: ", index + 1);
            let (prefix, suffix) = prompt.split_once(&label).unwrap();
            let distance = prefix.len() * 100 / prompt.len();
            assert!(distance.abs_diff([1, 50, 99][index]) <= 2);
            let marker = suffix.lines().next().unwrap();
            assert!(seen.lock().unwrap().insert(marker.to_string()));
            values.insert((*name).to_string(), json!(marker));
        }
        openai_text(prompt, &Value::Object(values).to_string())
    });
    let mut options = select(&server, ApiProtocol::OpenAi, &[ProbeCheck::LongContext]);
    for (setting, expected) in [
        (ContextLength::Standard, 32000),
        (ContextLength::Long, 128000),
        (ContextLength::Extended, 210000),
    ] {
        options.context_length = setting;
        let report = execute(&options).await;
        assert!(matches!(
            report.probe_reports[0].detail,
            ProbeDetails::LongContext {
                recovered: [3, 3, 3],
                comparable_usage: 3,
                chars_per_request
            } if chars_per_request == expected
        ));
        assert_eq!(report.probe_reports[0].verdict, ProbeVerdict::Observed);
        assert!(!serde_json::to_string(&report).unwrap().contains("VX-"));
    }
}

fn statistical_fixture(key: &'static str, kind: &'static str) -> Mock {
    Mock::start(move |request| {
        assert_eq!(request.headers["authorization"], format!("Bearer {key}"));
        let prompt = request.body["input"].as_str().unwrap();
        if kind == "unusable" {
            return Response::bad(json!({"error":{"message":key}}));
        }
        let response = if prompt.starts_with("Multiply") {
            let parts: Vec<_> = prompt
                .split(|ch: char| !ch.is_ascii_digit())
                .filter_map(|part| part.parse::<u32>().ok())
                .collect();
            if kind == "closed-different" {
                "0".into()
            } else {
                (parts[0] * parts[1] + parts[2]).to_string()
            }
        } else if kind == "open-different" {
            "ZZZZ ZZZZ ZZZZ".into()
        } else {
            "Morning light crossed the water. Mist lifted over the market.".into()
        };
        openai_text(prompt, &response)
    })
}

#[tokio::test]
async fn separate_baseline_produces_three_statistical_states() {
    let baseline = statistical_fixture(BASE_KEY, "same");
    for (kind, verdict) in [
        ("closed-different", BaselineConclusion::DivergenceDetected),
        ("open-different", BaselineConclusion::DivergenceDetected),
        ("same", BaselineConclusion::NoSignificantDivergence),
        ("unusable", BaselineConclusion::InsufficientEvidence),
    ] {
        let candidate = statistical_fixture(TEST_KEY, kind);
        let mut options = select(&candidate, ApiProtocol::OpenAi, &[ProbeCheck::Baseline]);
        options.baseline = Some(BaselineTarget {
            base_url: baseline.endpoint.clone(),
            model: "mock-model".into(),
        });
        if kind == "same" {
            let baseline_hits = baseline.hits.load(Ordering::Acquire);
            let mut pasted_key = options.clone();
            // Reject a pasted baseline credential even if it is percent-encoded in the target URL.
            pasted_key.base_url =
                format!("{}/{}", candidate.endpoint, BASE_KEY.replace('-', "%2d"));
            let quote = estimate_verification(&pasted_key).unwrap();
            assert!(matches!(
                verify_evidence_controlled(
                    &pasted_key,
                    TEST_KEY,
                    BASE_KEY,
                    &quote.plan_id,
                    &CancellationToken::new()
                )
                .await,
                Err(VerifierError::InvalidPlan(_))
            ));
            assert_eq!(candidate.hits.load(Ordering::Acquire), 0);
            assert_eq!(baseline.hits.load(Ordering::Acquire), baseline_hits);
        }
        let report = execute(&options).await;
        assert_eq!(report.completed_requests, 32);
        let ProbeDetails::Baseline(stat) = &report.probe_reports[0].detail else {
            panic!("missing baseline")
        };
        assert_eq!(stat.conclusion, verdict);
        assert_eq!(stat.samples_per_group, 8);
        if kind != "unusable" {
            assert_eq!(
                stat.proportions_p.unwrap() <= stat.alpha / 2.,
                kind == "closed-different"
            );
            assert_eq!(
                stat.mmd_p.unwrap() <= stat.alpha / 2.,
                kind == "open-different"
            );
        }
        assert!(report.probe_reports[0].requests.iter().all(|request| {
            let endpoint = if request.baseline {
                &baseline.endpoint
            } else {
                &candidate.endpoint
            };
            request.requested_url == format!("{endpoint}/v1/responses")
        }));
        let projected = serde_json::to_string(&report).unwrap();
        assert!(
            !projected.contains(BASE_KEY)
                && !projected.contains(TEST_KEY)
                && !projected.contains("Morning light")
        );
    }
}

#[tokio::test]
async fn anthropic_partial_turns_cannot_supply_baseline_samples() {
    let partial = |_: Request| {
        Response::json(json!({
            "stop_reason":"max_tokens", "content":[{"type":"text","text":"x"}]
        }))
    };
    let candidate = Mock::start(partial);
    let baseline = Mock::start(partial);
    let mut options = select(&candidate, ApiProtocol::Anthropic, &[ProbeCheck::Baseline]);
    options.baseline = Some(BaselineTarget {
        base_url: baseline.endpoint.clone(),
        model: "control".into(),
    });
    let report = execute(&options).await;
    assert_eq!(
        (report.attempted_requests, report.completed_requests),
        (32, 32)
    );
    let ProbeDetails::Baseline(stats) = &report.probe_reports[0].detail else {
        panic!("missing baseline")
    };
    assert_eq!(stats.conclusion, BaselineConclusion::InsufficientEvidence);
    assert_eq!(
        [
            stats.candidate_closed_samples,
            stats.baseline_closed_samples,
            stats.candidate_open_samples,
            stats.baseline_open_samples
        ],
        [0; 4]
    );
    assert!(stats.proportions_p.is_none() && stats.mmd_p.is_none());
}

#[tokio::test]
async fn short_credentials_cannot_be_used_as_either_model_name() {
    let candidate = Mock::start(|_| panic!("unexpected candidate request"));
    let baseline = Mock::start(|_| panic!("unexpected baseline request"));
    for (model, control) in [
        ("QZ", "control"),
        ("target", "X"),
        ("X", "control"),
        ("target", "QZ"),
    ] {
        let mut options = select(&candidate, ApiProtocol::OpenAi, &[ProbeCheck::Baseline]);
        options.model = model.into();
        options.baseline = Some(BaselineTarget {
            base_url: baseline.endpoint.clone(),
            model: control.into(),
        });
        let quote = estimate_verification(&options).unwrap();
        assert!(matches!(
            verify_evidence_controlled(
                &options,
                "X",
                "QZ",
                &quote.plan_id,
                &CancellationToken::new()
            )
            .await,
            Err(VerifierError::InvalidPlan(_))
        ));
    }
    assert_eq!(candidate.hits.load(Ordering::Acquire), 0);
    assert_eq!(baseline.hits.load(Ordering::Acquire), 0);
}

#[test]
fn gemini_preview_applies_the_same_model_rules_to_both_routes() {
    let candidate = Mock::start(|_| panic!("unexpected candidate request"));
    let baseline = Mock::start(|_| panic!("unexpected baseline request"));
    let mut options = select(&candidate, ApiProtocol::Gemini, &[ProbeCheck::Baseline]);
    for invalid in [
        "foo/bar",
        "foo:bar",
        "models/",
        "models/a/b",
        "models/a:countTokens",
    ] {
        options.model = "models/mock-model".into();
        options.baseline = Some(BaselineTarget {
            base_url: baseline.endpoint.clone(),
            model: invalid.into(),
        });
        assert!(estimate_verification(&options).is_err());
        options.baseline.as_mut().unwrap().model = "mock-model".into();
        assert_eq!(estimate_verification(&options).unwrap().max_requests, 32);
        options.model = invalid.into();
        assert!(estimate_verification(&options).is_err());
    }
}

#[tokio::test]
async fn connection_failures_consume_attempts_without_http_responses() {
    let candidate = Mock::start(|_| panic!("unexpected request"));
    let options = select(&candidate, ApiProtocol::OpenAi, &[ProbeCheck::TokenCount]);
    drop(candidate);
    let report = execute(&options).await;
    assert_eq!(
        (
            report.planned_requests,
            report.attempted_requests,
            report.completed_requests
        ),
        (2, 2, 0)
    );
    assert_eq!(report.probe_reports[0].verdict, ProbeVerdict::Inconclusive);
    assert!(report.probe_reports[0]
        .requests
        .iter()
        .all(|r| r.status_code.is_none()));
}

#[tokio::test]
async fn stale_quote_and_invalid_baseline_stop_before_network_and_redirects_stay_blocked() {
    let destination = Mock::start(|_| panic!("redirect forwarded"));
    let url = destination.endpoint.clone();
    let origin = Mock::start(move |_| Response {
        status: 307,
        body: json!({"error":TEST_KEY}),
        location: Some(url.clone()),
    });
    let mut options = select(&origin, ApiProtocol::OpenAi, &[ProbeCheck::PromptCache]);
    let estimate = estimate_verification(&options).unwrap();
    options.model = "another-model".into();
    assert!(matches!(
        verify_evidence_controlled(
            &options,
            TEST_KEY,
            "",
            &estimate.plan_id,
            &CancellationToken::new()
        )
        .await,
        Err(VerifierError::InvalidPlan(_))
    ));
    assert_eq!(origin.hits.load(Ordering::Acquire), 0);
    let report = execute(&options).await;
    assert_eq!(report.probe_reports[0].verdict, ProbeVerdict::Inconclusive);
    assert!(report.probe_reports[0]
        .requests
        .iter()
        .all(|request| request.status_code == Some(307)));
    assert_eq!(destination.hits.load(Ordering::Acquire), 0);
    options.checks = vec![ProbeCheck::Baseline];
    options.baseline = Some(BaselineTarget {
        base_url: format!("{}/nested", origin.endpoint),
        model: "mock-model".into(),
    });
    assert!(estimate_verification(&options).is_err());
}

#[tokio::test]
async fn cancellation_interrupts_an_in_flight_native_probe_and_sends_no_followup() {
    let server = Mock::start(|_| {
        thread::sleep(Duration::from_millis(400));
        Response::json(json!({"usage":{"input_tokens":42}}))
    });
    let options = select(&server, ApiProtocol::OpenAi, &[ProbeCheck::PromptCache]);
    let quote = estimate_verification(&options).unwrap();
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    let counter = server.hits.clone();
    let control = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            while counter.load(Ordering::Acquire) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            signal.cancel();
        })
        .await
        .unwrap();
    });
    let result = verify_evidence_controlled(&options, TEST_KEY, "", &quote.plan_id, &cancel).await;
    control.await.unwrap();
    assert!(matches!(result, Err(VerifierError::Cancelled)));
    assert_eq!(server.hits.load(Ordering::Acquire), 1);
}
