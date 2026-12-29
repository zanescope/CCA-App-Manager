use super::*;
use crate::tls_fixture::{redirect, tls_origin};
use std::io::ErrorKind;
use std::net::TcpListener;

const FAKE_KEY: &str = "local-synthetic-private-value";

#[test]
fn model_validation_counts_only_valid_rows_and_keeps_portal_in_sync() {
    for (protocol, array, field) in [
        (ApiProtocol::OpenAi, "data", "id"),
        (ApiProtocol::Anthropic, "data", "id"),
        (ApiProtocol::Gemini, "models", "name"),
    ] {
        let json = serde_json::json!({(array): [{(field):" first "},{(field):null},{},{(field):" "},{(field):"second"}]});
        let (count, names) = models_from_json(protocol, &json, FAKE_KEY).unwrap();
        assert_eq!(count, 2);
        assert_eq!(names, ["first", "second"]);
        assert!(valid_portal_models(protocol, &json, FAKE_KEY));
        let mut picker = vec![];
        collect_protocol_models(&json, FAKE_KEY, &mut picker, protocol);
        assert_eq!(picker, names);
        let empty = serde_json::json!({(array): [{(field):""},{(field):null},{}]});
        assert!(!valid_portal_models(protocol, &empty, FAKE_KEY));
        assert!(!models_from_json(protocol, &empty, FAKE_KEY).is_ok_and(|(n, _)| n > 0));
        let invalid = serde_json::json!({(array): [{(field): "valid"}, {(field): 123}]});
        assert!(models_from_json(protocol, &invalid, FAKE_KEY).is_err());
        assert!(!valid_portal_models(protocol, &invalid, FAKE_KEY));
    }
}

#[test]
fn picker_filters_untrusted_ids_and_preserves_order_beyond_probe_sample() {
    let mut rows: Vec<_> = (0..20)
        .map(|i| serde_json::json!({"id":format!("vendor/model-{i}")}))
        .collect();
    for id in [
        "vendor/model-2",
        "sk-private",
        FAKE_KEY,
        "https://bad",
        "unsafe\nname",
        "",
    ] {
        rows.push(serde_json::json!({"id": id}));
    }
    let mut names = Vec::new();
    collect_models(&serde_json::json!({"data":rows}), FAKE_KEY, &mut names);
    assert_eq!(
        names,
        (0..20)
            .map(|i| format!("vendor/model-{i}"))
            .collect::<Vec<_>>()
    );
}

fn json_response(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn declared_validation_uses_exactly_one_protocol_and_never_retries_a_credential() {
    let openai = r#"{"data":[{"id":"fixture"}]}"#;
    let anthropic = r#"{"data":[{"id":"fixture","type":"model","display_name":"Fixture","created_at":"2026-01-01T00:00:00Z"}],"has_more":false}"#;
    let gemini = r#"{"models":[{"name":"models/fixture","supportedGenerationMethods":["generateContent"]}]}"#;
    for (declared, payload, header, version) in [
        (None, openai, "authorization: Bearer", false),
        (Some("openai"), openai, "authorization: Bearer", false),
        (Some("anthropic"), anthropic, "x-api-key:", true),
        (
            Some("anthropic-bearer"),
            anthropic,
            "authorization: Bearer",
            true,
        ),
        (Some("gemini"), gemini, "x-goog-api-key:", false),
    ] {
        let (origin, pool, server) = tls_origin(vec![json_response(payload)]);
        let mut names = vec![];
        let result = request(
            &format!("{origin}/configured/verification"),
            FAKE_KEY,
            (PortalProbeKind::KeyValidation, declared),
            AddressPolicy::PublicHttpsOrLocalService,
            &pool,
            Duration::from_secs(5),
            Some(&mut names),
        )
        .await;
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        let wire = &requests[0];
        assert_eq!(wire.matches(FAKE_KEY).count(), 1);
        assert!(wire
            .lines()
            .any(|line| line.eq_ignore_ascii_case(&format!("{header} {FAKE_KEY}"))));
        assert_eq!(
            wire.to_ascii_lowercase()
                .contains("anthropic-version: 2023-06-01"),
            version
        );
        assert_eq!(result, PortalProbeResult::KeyAccepted, "{declared:?}");
        assert_eq!(names, ["fixture"]);
    }
    let (origin, pool, server) = tls_origin(vec![json_response(openai)]);
    let result = request(
        &format!("{origin}/v1/models"),
        FAKE_KEY,
        (PortalProbeKind::KeyValidation, Some("gemini")),
        AddressPolicy::PublicHttpsOrLocalService,
        &pool,
        Duration::from_secs(5),
        None,
    )
    .await;
    assert_eq!(result, PortalProbeResult::Unavailable);
    assert_eq!(server.join().unwrap().len(), 1);
}

async fn request_fixture(response: String, kind: PortalProbeKind) -> PortalProbeResult {
    let (origin, pool, server) = tls_origin(vec![response]);
    let result = probe(
        &format!("{origin}/configured/read-only"),
        FAKE_KEY,
        kind,
        AddressPolicy::PublicHttpsOrLocalService,
        &pool,
        Duration::from_secs(5),
    )
    .await;
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 1);
    let lines: Vec<_> = requests[0].lines().collect();
    assert_eq!(lines[0], "GET /configured/read-only HTTP/1.1");
    assert_eq!(requests[0].matches(FAKE_KEY).count(), 1);
    assert!(lines
        .iter()
        .any(|line| line.eq_ignore_ascii_case(&format!("authorization: Bearer {FAKE_KEY}"))));
    assert!(!format!("{result:?}").contains(FAKE_KEY));
    result
}

#[tokio::test]
async fn plugin_balance_headers_reach_tls_origin_without_leaking_to_other_requests() {
    let mut probes = Vec::new();
    for client in ["codex", "claude", "antigravity"] {
        for reason in [
            "startup", "timer", "manual", "turn", "open", "focus", "switch", "auto",
        ] {
            probes.push(PortalProbeKind::PluginBalance { client, reason });
        }
        // Exercise the same origin and client pool after the tagged requests.
        probes.extend([PortalProbeKind::Balance, PortalProbeKind::KeyValidation]);
    }
    let responses = probes
        .iter()
        .map(|kind| match kind {
            PortalProbeKind::KeyValidation => json_response(r#"{"data":[{"id":"fixture"}]}"#),
            _ => json_response(r#"{"currency":"CNY","balance":1.25}"#),
        })
        .collect();
    let (origin, pool, server) = tls_origin(responses);
    for &kind in &probes {
        let result = probe(
            &format!("{origin}/account"),
            FAKE_KEY,
            kind,
            AddressPolicy::PublicHttpsOrLocalService,
            &pool,
            Duration::from_secs(5),
        )
        .await;
        let expected = if kind == PortalProbeKind::KeyValidation {
            PortalProbeResult::KeyAccepted
        } else {
            PortalProbeResult::Balance { amount_cny: 1.25 }
        };
        assert_eq!(result, expected);
    }
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), probes.len());
    for (request, kind) in requests.iter().zip(probes) {
        assert!(request.starts_with("GET /account HTTP/1.1\r\n"));
        assert_eq!(request.matches(FAKE_KEY).count(), 1);
        let tags: Vec<_> = request
            .lines()
            .filter_map(|line| line.split_once(": "))
            .filter(|(name, _)| name.to_ascii_lowercase().starts_with("x-cca-"))
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .collect();
        if let PortalProbeKind::PluginBalance { client, reason } = kind {
            assert_eq!(tags.len(), 3);
            for (name, value) in [
                ("x-cca-source", "plugin"),
                ("x-cca-client", client),
                ("x-cca-refresh-reason", reason),
            ] {
                assert!(tags.contains(&(name.to_owned(), value)));
            }
        } else {
            assert!(tags.is_empty());
        }
    }
}

#[tokio::test]
async fn exact_read_only_endpoint_and_protocol_evidence_expose_no_remote_text() {
    let response = json_response(&format!(
        r#"{{"data":{{"currency":"CNY","balance":64.50,"receipt":"{FAKE_KEY}"}}}}"#
    ));
    let balance = request_fixture(response, PortalProbeKind::Balance).await;
    assert_eq!(balance, PortalProbeResult::Balance { amount_cny: 64.5 });
    let key = request_fixture(
        json_response(&format!(r#"{{"data":[{{"id":"{FAKE_KEY}"}}]}}"#)),
        PortalProbeKind::KeyValidation,
    )
    .await;
    assert_eq!(key, PortalProbeResult::KeyAccepted);
}

#[tokio::test]
async fn redirects_never_receive_credentials_and_non_success_does_not_read_error_body() {
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    for target in [
        format!(
            "https://{}/next?secret={FAKE_KEY}",
            sink.local_addr().unwrap()
        ),
        "/same-origin-second-hop".into(),
    ] {
        let result = request_fixture(redirect(&target), PortalProbeKind::KeyValidation).await;
        assert_eq!(result, PortalProbeResult::Unavailable);
    }
    assert_eq!(sink.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    for (code, expected) in [
        (401, PortalProbeResult::AuthRejected),
        (403, PortalProbeResult::AuthRejected),
        (404, PortalProbeResult::Unsupported),
        (405, PortalProbeResult::Unsupported),
        (501, PortalProbeResult::Unsupported),
        (429, PortalProbeResult::Unavailable),
        (503, PortalProbeResult::Unavailable),
        (206, PortalProbeResult::Unavailable),
    ] {
        // These bodies would all fail to read, including the credential echoed by the origin.
        let wire = format!(
            "HTTP/1.1 {code} Fixture\r\nContent-Length: 1048577\r\nConnection: close\r\n\r\n{FAKE_KEY}"
        );
        assert_eq!(
            request_fixture(wire, PortalProbeKind::Balance).await,
            expected
        );
    }
}

#[tokio::test]
async fn key_rejection_requires_a_complete_typed_credential_error() {
    for (status, body, expected) in [
        (
            401,
            r#"{"error":{"type":"new_api_error","code":"","message":"无效的令牌 (request id: example)"}}"#,
            PortalProbeResult::AuthRejected,
        ),
        (
            403,
            r#"{"error":{"type":"new_api_error","code":"","message":"无权使用该分组"}}"#,
            PortalProbeResult::PermissionDenied,
        ),
        (
            401,
            r#"{"error":{"type":"new_api_error","code":"","message":"无效的令牌或余额不足"}}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            403,
            r#"{"error":{"type":"new_api_error","code":"","message":"分组额度不足"}}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            401,
            r#"{"error":{"type":"unknown","code":"","message":"无效的令牌"}}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            401,
            r#"{"error":{"code":"invalid_api_key"}}"#,
            PortalProbeResult::AuthRejected,
        ),
        (
            401,
            r#"{"code":"INVALID_API_KEY"}"#,
            PortalProbeResult::AuthRejected,
        ),
        (
            401,
            r#"{"code":"API_KEY_DISABLED"}"#,
            PortalProbeResult::AuthRejected,
        ),
        (
            403,
            r#"{"code":"API_KEY_EXPIRED"}"#,
            PortalProbeResult::AuthRejected,
        ),
        (
            401,
            r#"{"error":{"message":"invalid token or exhausted quota"}}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            403,
            r#"{"code":"INSUFFICIENT_BALANCE"}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            403,
            r#"{"code":"GROUP_DISABLED"}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            429,
            r#"{"code":"API_KEY_QUOTA_EXHAUSTED"}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            401,
            r#"{"code":403,"error":{"code":"invalid_api_key"}}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            401,
            r#"{"code":"INVALID_API_KEY","error":{"code":"insufficient_quota"}}"#,
            PortalProbeResult::Unavailable,
        ),
        (
            401,
            "<html>single sign-on</html>",
            PortalProbeResult::Unavailable,
        ),
    ] {
        let response = json_response(body).replace("200 OK", &format!("{status} Fixture"));
        assert_eq!(
            request_fixture(response, PortalProbeKind::KeyValidation).await,
            expected,
            "{status} {body}"
        );
    }
    let response = json_response(r#"{"error":{"code":"invalid_api_key"}}"#)
        .replace("200 OK", "401 Fixture")
        .replace("application/json", "text/html");
    assert_eq!(
        request_fixture(response, PortalProbeKind::KeyValidation).await,
        PortalProbeResult::Unavailable
    );
}

#[tokio::test]
async fn even_a_redirect_to_a_valid_same_origin_balance_is_never_followed() {
    let (origin, pool, server) = tls_origin(vec![
        redirect("/unapproved-destination"),
        json_response(r#"{"balance":2,"currency":"CNY"}"#),
    ]);
    let paths = ["/configured-balance", "/independent-refresh"];
    let mut results = Vec::new();
    for path in paths {
        results.push(
            probe(
                &format!("{origin}{path}"),
                FAKE_KEY,
                PortalProbeKind::Balance,
                AddressPolicy::PublicHttpsOrLocalService,
                &pool,
                Duration::from_secs(3),
            )
            .await,
        );
    }
    assert_eq!(
        results,
        [
            PortalProbeResult::Unavailable,
            PortalProbeResult::Balance { amount_cny: 2.0 }
        ]
    );
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), paths.len());
    for (request, path) in requests.iter().zip(paths) {
        assert!(request.starts_with(&format!("GET {path} HTTP/1.1\r\n")));
    }
}

#[test]
fn currency_is_preserved_for_plugin_balances() {
    let input = br#"{"currency":"USD","balance":-2.7}"#;
    assert_ne!(
        parse_payload(
            input,
            FAKE_KEY,
            PortalProbeKind::PluginBalance {
                client: "claude",
                reason: "manual"
            }
        ),
        PortalProbeResult::Unavailable
    );
}

#[test]
fn portal_models_accept_protocol_native_rows_but_require_one_nonempty_id() {
    for payload in [
        r#"{"data":[{"id":""},{"id":"claude-3"}]}"#,
        r#"{"models":[{"name":"models/gemini-4"},{"name":""}]}"#,
    ] {
        assert_eq!(
            parse_payload(payload.as_bytes(), FAKE_KEY, PortalProbeKind::KeyValidation),
            PortalProbeResult::KeyAccepted
        );
    }
}

#[test]
fn unsupported_units_billing_limits_error_documents_and_empty_models_are_inconclusive() {
    let amount = |body: &str| parse_payload(body.as_bytes(), FAKE_KEY, PortalProbeKind::Balance);
    for body in [
        r#"{"currency":"CNY","balance":0}"#,
        r#"{"data":{"currency":"CNY","balance":0}}"#,
    ] {
        assert_eq!(amount(body), PortalProbeResult::Balance { amount_cny: 0.0 });
    }
    for body in [
        r#"{"balance":10}"#,
        r#"{"balance":10,"currency":"EUR"}"#,
        r#"{"balance":10,"currency":"usd"}"#,
        r#"{"currency":"CNY","hard_limit_usd":10}"#,
        r#"{"currency":"CNY","balance":"123.45"}"#,
        r#"{"currency":"CNY","balance":1e400}"#,
        r#"{"balance":10,"currency":"CNY","success":false}"#,
        r#"{"status":"error","data":{"balance":10,"currency":"CNY"}}"#,
        r#"{"code":-1,"data":{"balance":10,"currency":"CNY"}}"#,
        r#"{"data":{"balance":10,"currency":"CNY","error":{"message":"secret"}}}"#,
        "<html>sign in</html>",
    ] {
        assert_eq!(amount(body), PortalProbeResult::Unavailable);
    }
    assert_eq!(
        parse_payload(
            br#"{"currency":"CNY","balance":34567}"#,
            "34567",
            PortalProbeKind::Balance
        ),
        PortalProbeResult::Unavailable
    );
    for body in [
        r#"{}"#,
        r#"{"data":[1]}"#,
        r#"{"data":[]}"#,
        r#"{"data":[{"id":" "}]}"#,
        r#"{"data":[{"id":"fake"}],"error":"private"}"#,
        r#"{"data":[{"id":"fake"}],"ok":false}"#,
        r#"{"data":[{"id":"fake"}],"code":403}"#,
    ] {
        assert_eq!(
            parse_payload(body.as_bytes(), FAKE_KEY, PortalProbeKind::KeyValidation),
            PortalProbeResult::Unavailable
        );
    }
}

#[tokio::test]
async fn truncated_html_and_oversized_responses_fall_back() {
    let body = r#"{"balance":12,"currency":"CNY"}"#;
    for wire in [
        json_response(body).replace("application/json", "text/html"),
        format!("HTTP/1.1 200 OK\r\nContent-Length: 9000\r\n\r\n{body}"),
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            MAX_BODY_BYTES + 1
        ),
    ] {
        assert_eq!(
            request_fixture(wire, PortalProbeKind::Balance).await,
            PortalProbeResult::Unavailable
        );
    }
    // Both sizes contain a valid JSON document followed by JSON whitespace. Chunked
    // encoding omits Content-Length, so the streaming cap has to enforce the limit.
    for (size, expected) in [
        (
            MAX_BODY_BYTES,
            PortalProbeResult::Balance { amount_cny: 12.0 },
        ),
        (MAX_BODY_BYTES + 1, PortalProbeResult::Unavailable),
    ] {
        let pad = " ".repeat(size - body.len());
        let wire = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{size:x}\r\n{body}{pad}\r\n0\r\n\r\n");
        assert_eq!(
            request_fixture(wire, PortalProbeKind::Balance).await,
            expected
        );
    }
}

#[tokio::test]
async fn production_rejects_loopback_and_malformed_keys_before_sending_any_data() {
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    let address = sink.local_addr().unwrap();
    for (url, key) in [
        (format!("https://{address}/balance"), FAKE_KEY),
        (format!("http://{address}/balance"), FAKE_KEY),
        (format!("https://{address}/balance?token=bad"), FAKE_KEY),
        (format!("https://{address}/balance#secret"), FAKE_KEY),
        (format!("https://{address}/balance"), "bad\r\nkey"),
    ] {
        assert_eq!(
            probe_portal_account(&url, key, PortalProbeKind::Balance).await,
            PortalProbeResult::Unavailable
        );
    }
    assert_eq!(sink.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[tokio::test]
async fn overall_timeout_covers_a_server_that_never_completes_tls() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        probe(
            &format!("https://{address}/key"),
            FAKE_KEY,
            PortalProbeKind::KeyValidation,
            AddressPolicy::PublicHttpsOrLocalService,
            &PinnedClients::default(),
            Duration::from_millis(75),
        ),
    )
    .await
    .expect("the bounded request must finish");
    assert_eq!(result, PortalProbeResult::Unavailable);
}

#[test]
fn workbench_balance_keeps_dollar_units_and_rejects_numeric_key_echoes() {
    for kind in [
        PortalProbeKind::Balance,
        PortalProbeKind::PluginBalance {
            client: "codex",
            reason: "manual",
        },
    ] {
        for (amount, key) in [(-2.5, "-2.5"), (0.0, "0"), (3.25, "3.25")] {
            let data = format!(r#"{{"data":{{"currency":"USD","balance":{amount}}}}}"#);
            assert_eq!(
                parse_payload(data.as_bytes(), FAKE_KEY, kind),
                PortalProbeResult::BalanceUsd { amount_usd: amount }
            );
            assert_eq!(
                parse_payload(data.as_bytes(), key, kind),
                PortalProbeResult::Unavailable
            );
        }
        for invalid in [
            r#"{"currency":"USD","balance":"1"}"#,
            r#"{"currency":"USD","balance":5,"success":false}"#,
            r#"{"currency":"EUR","balance":1}"#,
        ] {
            assert_eq!(
                parse_payload(invalid.as_bytes(), FAKE_KEY, kind),
                PortalProbeResult::Unavailable
            );
        }
    }
}
