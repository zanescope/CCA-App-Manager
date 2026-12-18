//! Suite D uses a local TLS origin and an ephemeral trust anchor. Production always
//! constructs its transport with the platform-independent default trusted roots.
use super::*;
use crate::tls_fixture::{redirect, tls_origin};
use std::io::Read;
use std::net::TcpListener;
use std::thread;

#[tokio::test]
async fn exact_https_origin_is_opt_in_and_preserves_protocol_header_on_the_accepted_hop() {
    let body = r#"{"data":[{"id":"fixture"}]}"#;
    let ok = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (base, pool, direct) = tls_origin(vec![redirect("/same")]);
    let blocked = verify(
        &base,
        "fixture-key",
        ApiProtocol::Anthropic,
        AuthMode::ProtocolDefault,
        RedirectMode::None,
        &pool,
    )
    .await
    .unwrap();
    assert_eq!(blocked.auth_evidence, AuthEvidence::RedirectBlocked);
    assert_eq!(direct.join().unwrap().len(), 1);

    let (base, pool, allowed) = tls_origin(vec![redirect("/same?temporary=one"), ok]);
    let good = verify(
        &base,
        "fixture-key",
        ApiProtocol::Anthropic,
        AuthMode::ProtocolDefault,
        RedirectMode::SameHttpsOrigin,
        &pool,
    )
    .await
    .unwrap();
    assert!(good.ok);
    assert_eq!(good.requested_url, format!("{base}/v1/models"));
    assert_eq!(good.final_url, format!("{base}/same"));
    let reqs = allowed.join().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[1].starts_with("GET /same?temporary=one "));
    assert!(reqs
        .iter()
        .all(|r| r.to_ascii_lowercase().contains("x-api-key: fixture-key")));
}

#[tokio::test]
async fn same_origin_redirects_cannot_replay_the_key_in_the_url() {
    let key = "fixture-key";
    for location in [
        "/tenant/fixture-key",
        "/tenant/fixture%252Dkey",
        "/same?temporary=fixture%2dkey",
    ] {
        let (base, pool, server) = tls_origin(vec![redirect(location)]);
        let report = verify(
            &base,
            key,
            ApiProtocol::Gemini,
            AuthMode::ProtocolDefault,
            RedirectMode::SameHttpsOrigin,
            &pool,
        )
        .await
        .unwrap();
        assert_eq!(report.auth_evidence, AuthEvidence::RedirectBlocked);
        assert_eq!(report.final_url, format!("{base}/v1beta/models"));
        assert_eq!(server.join().unwrap().len(), 1);
        let wire = serde_json::to_string(&report).unwrap();
        assert!(!wire.contains(key) && !wire.contains("fixture%"));
    }
}

#[tokio::test]
async fn different_https_port_downgrade_and_fourth_redirect_are_refused() {
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    for scheme in ["https", "http"] {
        let location = format!("{scheme}://{}/other", sink.local_addr().unwrap());
        let (base, pool, server) = tls_origin(vec![redirect(&location)]);
        let report = verify(
            &base,
            "fixture-key",
            ApiProtocol::Gemini,
            AuthMode::ProtocolDefault,
            RedirectMode::SameHttpsOrigin,
            &pool,
        )
        .await
        .unwrap();
        assert_eq!(report.auth_evidence, AuthEvidence::RedirectBlocked);
        assert_eq!(server.join().unwrap().len(), 1);
        assert_eq!(
            sink.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    let (base, pool, server) = tls_origin(vec![
        redirect("/1"),
        redirect("/2"),
        redirect("/3"),
        redirect("/4"),
    ]);
    let report = verify(
        &base,
        "fixture-key",
        ApiProtocol::OpenAi,
        AuthMode::ProtocolDefault,
        RedirectMode::SameHttpsOrigin,
        &pool,
    )
    .await
    .unwrap();
    assert_eq!(report.auth_evidence, AuthEvidence::RedirectBlocked);
    assert_eq!(report.final_url, format!("{base}/3"));
    assert_eq!(server.join().unwrap().len(), 4);
}

#[tokio::test]
async fn cancellation_interrupts_a_waiting_response_without_waiting_for_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let token = CancellationToken::new();
    let stop = token.clone();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0; 1024];
        let _ = stream.read(&mut buf).unwrap();
        stop.cancel();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let closed = stream.read(&mut buf);
        assert!(
            matches!(closed, Ok(0))
                || closed.is_err_and(|e| matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ))
        );
    });
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        verify_models_controlled(
            &base,
            "fixture",
            ApiProtocol::OpenAi,
            RedirectMode::None,
            &token,
        ),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(VerifierError::Cancelled)));
    tokio::task::spawn_blocking(move || server.join().unwrap())
        .await
        .unwrap();
}
