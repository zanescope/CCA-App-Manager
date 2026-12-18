// Windows acceptance supplement, 2026-12-18. Append to a temporary copy of
// crates/engines/verifier/tests/evidence.rs to reuse its loopback fixtures.
// See model-verification-windows-2026-12-18.md for the command and known failures.

#[tokio::test]
async fn acceptance_truncated_anthropic_answers_should_not_satisfy_the_minimum() {
    let incomplete = |_: Request| {
        Response::json(json!({
            "type":"message","role":"assistant","stop_reason":"max_tokens",
            "content":[{"type":"text","text":"x"}]
        }))
    };
    let target = Mock::start(incomplete);
    let control = Mock::start(incomplete);
    let mut options = select(&target, ApiProtocol::Anthropic, &[ProbeCheck::Baseline]);
    options.baseline = Some(BaselineTarget {
        base_url: control.endpoint.clone(),
        model: "mock-model".into(),
    });
    let report = execute(&options).await;
    let ProbeDetails::Baseline(stat) = &report.probe_reports[0].detail else {
        panic!()
    };
    println!(
        "truncated responses: {} calls, {:?}",
        report.completed_requests, stat
    );
    assert_eq!(stat.conclusion, BaselineConclusion::InsufficientEvidence);
}

#[tokio::test]
async fn acceptance_short_control_key_should_not_be_a_target_model() {
    let reflected = Arc::new(AtomicUsize::new(0));
    let seen = reflected.clone();
    let target = Mock::start(move |req| {
        if req.body["model"] == "QZ" {
            seen.fetch_add(1, Ordering::SeqCst);
        }
        Response::bad(json!({"error":"fixture"}))
    });
    let control = Mock::start(|_| Response::bad(json!({"error":"fixture"})));
    let mut options = select(&target, ApiProtocol::OpenAi, &[ProbeCheck::Baseline]);
    options.model = "QZ".into();
    options.baseline = Some(BaselineTarget {
        base_url: control.endpoint.clone(),
        model: "mock-model".into(),
    });
    let quote = estimate_verification(&options).unwrap();
    let result = verify_evidence_controlled(
        &options,
        TEST_KEY,
        "QZ",
        &quote.plan_id,
        &CancellationToken::new(),
    )
    .await;
    println!(
        "target received control key as model {} times; report retained it = {}",
        reflected.load(Ordering::Acquire),
        result.as_ref().is_ok_and(|r| r.model == "QZ")
    );
    assert_eq!(
        target.hits.load(Ordering::Acquire) + control.hits.load(Ordering::Acquire),
        0
    );
    assert!(matches!(result, Err(VerifierError::InvalidPlan(_))));
}

#[tokio::test]
async fn acceptance_gemini_invalid_model_should_fail_before_confirmation() {
    let server = Mock::start(|_| panic!());
    let mut options = select(&server, ApiProtocol::Gemini, &[ProbeCheck::TokenCount]);
    options.model = "foo/bar".to_string();
    if let Ok(quote) = estimate_verification(&options) {
        let result = verify_evidence_controlled(
            &options,
            TEST_KEY,
            "",
            &quote.plan_id,
            &CancellationToken::new(),
        )
        .await;
        panic!(
            "quoted {} requests, actual requests {}, result {:?}",
            quote.max_requests,
            server.hits.load(Ordering::Acquire),
            result
        );
    }
}

#[tokio::test]
async fn acceptance_absent_server_should_not_count_as_completed() {
    let server = Mock::start(|_| panic!());
    let options = select(&server, ApiProtocol::OpenAi, &[ProbeCheck::TokenCount]);
    drop(server);
    let report = execute(&options).await;
    let probe = &report.probe_reports[0];
    println!(
        "closed port: {:?}, completed {} / {}, {} HTTP responses",
        probe.verdict,
        report.completed_requests,
        report.planned_requests,
        probe
            .requests
            .iter()
            .filter(|r| r.status_code.is_some())
            .count()
    );
    assert_eq!(probe.verdict, ProbeVerdict::Inconclusive);
    assert_eq!(report.completed_requests, 0);
}

fn matrix_service(proto: ApiProtocol, key: &'static str, incomplete: bool) -> Mock {
    Mock::start(move |req| {
        let b = &req.body;
        let text = match proto {
            ApiProtocol::OpenAi => {
                assert_eq!(req.headers["authorization"], format!("Bearer {key}"));
                b["input"].as_str().unwrap()
            }
            ApiProtocol::Anthropic => {
                assert_eq!(req.headers["x-api-key"], key);
                b["messages"][0]["content"].as_str().unwrap()
            }
            ApiProtocol::Gemini => {
                assert_eq!(req.headers["x-goog-api-key"], key);
                b["contents"][0]["parts"][0]["text"].as_str().unwrap()
            }
        };
        let (answer, input, cache) = if text.contains("Reference 1: ") {
            let mut marks = json!({});
            for (index, name) in ["first", "middle", "last"].iter().enumerate() {
                let suffix = text
                    .split_once(&format!("Reference {}: ", index + 1))
                    .unwrap()
                    .1;
                marks[*name] = json!(suffix.lines().next().unwrap());
            }
            if incomplete {
                marks["middle"] = json!("unrelated");
            }
            (marks.to_string(), text.len() / 4, 0)
        } else if text.starts_with("Multiply") {
            let numbers: Vec<_> = text
                .split(|ch: char| !ch.is_ascii_digit())
                .filter_map(|s| s.parse::<u32>().ok())
                .collect();
            ((numbers[0] * numbers[1] + numbers[2]).to_string(), 30, 0)
        } else if text.starts_with("Describe an imaginary") {
            ("A small town wakes up. The sky is bright.".into(), 30, 0)
        } else {
            assert!(text.contains("only the word ready"));
            ("ready".into(), 8200, 8192)
        };
        Response::json(match proto {
            ApiProtocol::Anthropic => {
                json!({"role":"assistant","type":"message","stop_reason":"end_turn",
                "content":[{"type":"text","text":answer}],
                "usage":{"input_tokens":input-cache,"cache_read_input_tokens":cache,"output_tokens":10}})
            }
            ApiProtocol::OpenAi => json!({"status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":answer}]}],
                "usage":{"input_tokens":input,"input_tokens_details":{"cached_tokens":cache},"output_tokens":10}}),
            ApiProtocol::Gemini => {
                json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"text":answer}]}}],
                "usageMetadata":{"promptTokenCount":input,"cachedContentTokenCount":cache,"candidatesTokenCount":10}})
            }
        })
    })
}
#[tokio::test]
async fn acceptance_protocol_cache_context_baseline() {
    for proto in [
        ApiProtocol::OpenAi,
        ApiProtocol::Anthropic,
        ApiProtocol::Gemini,
    ] {
        let target = matrix_service(proto, TEST_KEY, false);
        let baseline = matrix_service(proto, BASE_KEY, false);
        let mut options = select(
            &target,
            proto,
            &[
                ProbeCheck::PromptCache,
                ProbeCheck::LongContext,
                ProbeCheck::Baseline,
            ],
        );
        options.baseline = Some(BaselineTarget {
            base_url: baseline.endpoint.clone(),
            model: "control".into(),
        });
        let quote = estimate_verification(&options).unwrap();
        assert_eq!(quote.max_requests, 37);
        assert_eq!(
            target.hits.load(Ordering::Acquire) + baseline.hits.load(Ordering::Acquire),
            0
        );
        let report = execute(&options).await;
        assert!(
            report
                .probe_reports
                .iter()
                .all(|p| p.verdict == ProbeVerdict::Observed),
            "{:?}",
            report.probe_reports
        );
        assert_eq!(target.hits.load(Ordering::Acquire), 21);
        assert_eq!(baseline.hits.load(Ordering::Acquire), 16);
        let serialized = serde_json::to_string(&report).unwrap();
        for secret in [TEST_KEY, BASE_KEY, "VX-", "small town"] {
            assert!(!serialized.contains(secret));
        }
        let mut l2 = select(&target, proto, &[ProbeCheck::LongContext]);
        for len in [ContextLength::Long, ContextLength::Extended] {
            l2.context_length = len;
            let result = execute(&l2).await;
            assert_eq!(result.probe_reports[0].verdict, ProbeVerdict::Observed);
        }
        let wrong = matrix_service(proto, TEST_KEY, true);
        let wrong_result = execute(&select(&wrong, proto, &[ProbeCheck::LongContext])).await;
        let p = &wrong_result.probe_reports[0];
        assert_eq!(p.verdict, ProbeVerdict::Mismatch);
        assert!(matches!(
            p.detail,
            ProbeDetails::LongContext {
                recovered: [3, 0, 3],
                comparable_usage: 3,
                ..
            }
        ));
        println!("{proto:?}: positive and negative controls OK; {} target + {} baseline + {} wrong-marker calls",
            target.hits.load(Ordering::Acquire),baseline.hits.load(Ordering::Acquire),wrong.hits.load(Ordering::Acquire));
    }
}
