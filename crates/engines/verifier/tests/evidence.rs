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
        ContextLength, ProbeCheck, ProbeDetails, ProbeVerdict, VerificationSelection,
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
        if let Some(signature) = messages
            .pointer("/1/content/0/signature")
            .and_then(Value::as_str)
        {
            let index = thinking_calls.fetch_add(1, Ordering::SeqCst);
            if index == 2 {
                assert_eq!(signature.len(), "Abcdefgh9".len());
                assert_eq!(&signature[1..], "bcdefgh9");
                assert_ne!(signature, "Abcdefgh9");
                return Response::bad(
                    json!({"type":"error","error":{"type":"invalid_request_error","message":format!("Invalid thinking signature {TEST_KEY}")}}),
                );
            }
            assert_eq!(signature, "Abcdefgh9");
        } else if body.get("thinking").is_some() {
            assert_eq!(thinking_calls.fetch_add(1, Ordering::SeqCst), 0);
            return Response::json(
                json!({"content":[{"type":"thinking","thinking":"synthetic","signature":"Abcdefgh9"},
                {"type":"text","text":TEST_KEY}]}),
            );
        }
        if messages.is_number() {
            return Response::bad(
                json!({"error":{"type":"invalid_request_error","message":TEST_KEY}}),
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
    assert_eq!(report.completed_requests, 9);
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
    assert!(!projected.contains(TEST_KEY) && !projected.contains("Abcdefgh9"));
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
            if input.is_number() {
                return Response::bad(if openai {
                    json!({"error":{"type":"invalid_request_error","message":TEST_KEY}})
                } else {
                    json!({"error":{"code":400,"status":"INVALID_ARGUMENT","message":TEST_KEY}})
                });
            }
            if body.get("tools").is_some() {
                let ask = if openai {
                    input.as_str().unwrap()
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
        assert_eq!(report.completed_requests, 4);
        assert!(report
            .probe_reports
            .iter()
            .all(|probe| probe.verdict == ProbeVerdict::Observed));
    }
}

fn openai_text(prompt: &str, text: &str) -> Response {
    Response::json(
        json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}],
        "usage":{"input_tokens":prompt.len()/4,"output_tokens":15}}),
    )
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
