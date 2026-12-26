//! Endpoint verification with a sanitized durable audit record.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use crate::operation_guard::OperationPhase;
use crate::redaction::{sanitize_endpoint_url_for_audit_with_secrets, scrub_known_secrets_in_text};
use crate::{ConnectionClient, ErrorCode, WorkbenchError};
use chrono::Utc;
use tx_engine::AuditRecord;
use verifier::evidence::{
    verify_evidence_with_auth, VerificationEstimate, VerificationEvidence, VerificationSelection,
};
use verifier::{
    verify_models_with_auth, ApiProtocol, AuthMode, ModelsCheckReport, RedirectMode, VerifierError,
};

// Match each client's runtime credentials without changing the wire protocol or
// issuing extra requests. Manually entered keys use the protocol's default.
fn verification_auth(
    client: Option<ConnectionClient>,
    protocol: ApiProtocol,
) -> Result<AuthMode, WorkbenchError> {
    use ConnectionClient::{Antigravity, ClaudeCode, ClaudeDesktop, Codex};
    match (client, protocol) {
        (Some(ClaudeCode | ClaudeDesktop), ApiProtocol::Anthropic) => Ok(AuthMode::ClaudeBearer),
        (None, _)
        | (Some(Codex | Antigravity), ApiProtocol::OpenAi)
        | (Some(Antigravity), ApiProtocol::Gemini) => Ok(AuthMode::ProtocolDefault),
        _ => Err(WorkbenchError::precondition(
            "核验协议与配置的客户端不匹配，请重新选择配置。",
        )),
    }
}

fn sanitize_verifier_error(err: VerifierError, api_key: &str) -> WorkbenchError {
    let code = match &err {
        VerifierError::Cancelled => return WorkbenchError::cancelled(),
        VerifierError::TimedOut => ErrorCode::Timeout,
        VerifierError::Http(e) if e.is_timeout() => ErrorCode::Timeout,
        VerifierError::Dns | VerifierError::Http(_) => ErrorCode::Network,
        VerifierError::InvalidUrl(_)
        | VerifierError::EmptyApiKey
        | VerifierError::InvalidPlan(_) => ErrorCode::PreconditionFailed,
    };
    let secrets = [api_key];
    let raw = match err {
        VerifierError::Http(http_err) => {
            // Strip the full request URL from `reqwest::Error` before exposing error text across
            // the IPC boundary so path-embedded secrets or tenant URLs can never leak.
            format!("网络请求失败：{}", http_err.without_url())
        }
        other => other.to_string(),
    };
    WorkbenchError::new(code, scrub_known_secrets_in_text(&raw, &secrets))
}

pub fn estimate_model_verification(
    selection: &VerificationSelection,
) -> Result<VerificationEstimate, WorkbenchError> {
    verifier::evidence::estimate_verification(selection)
        .map_err(|error| sanitize_verifier_error(error, ""))
}

pub async fn run_model_verification(
    selection: VerificationSelection,
    api_key: String,
    baseline_api_key: Option<String>,
    plan_id: String,
    client: Option<ConnectionClient>,
    coordinator: &crate::coordinator::OperationCoordinator,
) -> Result<VerificationEvidence, WorkbenchError> {
    let target = privacy_redact::SecretString::new(api_key);
    let baseline = privacy_redact::SecretString::new(baseline_api_key.unwrap_or_default());
    let auth = verification_auth(client, selection.protocol)?;
    let secrets = [
        target.expose_secret().trim(),
        baseline.expose_secret().trim(),
    ];
    let guard = coordinator.operation_tracker.try_enter(
        "verify-evidence",
        "",
        OperationPhase::Verifying,
    )?;
    let report = verify_evidence_with_auth(
        &selection,
        secrets[0],
        auth,
        secrets[1],
        &plan_id,
        guard.token(),
    )
    .await
    .map_err(|error| {
        let failure = sanitize_verifier_error(error, secrets[0]);
        WorkbenchError::new(
            failure.code,
            scrub_known_secrets_in_text(&failure.message, &secrets),
        )
    })?;
    guard.transition(OperationPhase::Finishing)?;
    coordinator.audit_store.try_push(AuditRecord {
        timestamp: Utc::now().to_rfc3339(),
        app: "verifier".into(),
        action: "verify-evidence".into(),
        root_id: None,
        tx_id: None,
        target_path: sanitize_endpoint_url_for_audit_with_secrets(&selection.base_url, &secrets),
        before_sha256: None,
        after_sha256: None,
        backup_path: None,
        files: vec![],
        note: format!(
            "深度核验完成 {} 个项目，尝试 {} / {} 次计划请求，收到 {} 次 HTTP 响应。",
            report.probe_reports.len(),
            report.attempted_requests,
            report.planned_requests,
            report.completed_requests
        ),
    })?;
    Ok(report)
}

fn sanitize_verification_report(mut report: ModelsCheckReport, api_key: &str) -> ModelsCheckReport {
    let secrets = [api_key];
    report.endpoint_checked =
        sanitize_endpoint_url_for_audit_with_secrets(&report.endpoint_checked, &secrets);
    report.requested_url =
        sanitize_endpoint_url_for_audit_with_secrets(&report.requested_url, &secrets);
    report.final_url = sanitize_endpoint_url_for_audit_with_secrets(&report.final_url, &secrets);
    if let Some(loc) = report.redirect_location.take() {
        report.redirect_location =
            Some(sanitize_endpoint_url_for_audit_with_secrets(&loc, &secrets));
    }
    report.content_type = report
        .content_type
        .take()
        .and_then(|ct| privacy_redact::sanitize_content_type(&ct, &secrets));
    if report.auth_evidence == verifier::AuthEvidence::RedirectBlocked {
        // Construct redirect display message directly from the already-sanitized
        // `redirect_location` so structured and prose fields can never drift.
        let loc_display = report
            .redirect_location
            .as_deref()
            .unwrap_or("未提供 Location");
        report.message = format!(
            "接口返回 HTTP {} 重定向（目标：{}），已拦截跳转以防 API Key 泄露给第三方主机（耗时 {} ms）。",
            report.status_code, loc_display, report.latency_ms
        );
    }
    report.message = scrub_known_secrets_in_text(&report.message, &secrets);
    report.sample_models = report
        .sample_models
        .into_iter()
        .map(|m| scrub_known_secrets_in_text(&m, &secrets))
        .collect();
    report
}

fn build_verification_audit_record(report: &ModelsCheckReport, api_key: &str) -> AuditRecord {
    let secrets = [api_key];
    let sanitized_requested =
        sanitize_endpoint_url_for_audit_with_secrets(&report.requested_url, &secrets);
    let sanitized_final = sanitize_endpoint_url_for_audit_with_secrets(&report.final_url, &secrets);

    AuditRecord {
        timestamp: Utc::now().to_rfc3339(),
        app: "verifier".into(),
        action: "verify-models".into(),
        root_id: None,
        tx_id: None,
        target_path: sanitized_requested,
        before_sha256: None,
        after_sha256: None,
        backup_path: None,
        files: vec![],
        note: format!(
            "L0 模型列表检查：HTTP {}，结构校验={}，结果={:?}，可见模型 {} 个，最终地址={}（{} ms）",
            report.status_code,
            if report.response_schema_valid { "通过" } else { "失败" },
            report.auth_evidence,
            report.model_count,
            sanitized_final,
            report.latency_ms
        ),
    }
}

pub async fn verify_endpoint_models(
    base_url: String,
    api_key: String,
    protocol: String,
    coordinator: &crate::coordinator::OperationCoordinator,
) -> Result<ModelsCheckReport, WorkbenchError> {
    verify_endpoint_models_with_redirects(base_url, api_key, protocol, false, None, coordinator)
        .await
}

pub async fn verify_endpoint_models_with_redirects(
    base_url: String,
    api_key: String,
    protocol: String,
    allow_same_origin_redirects: bool,
    client: Option<ConnectionClient>,
    coordinator: &crate::coordinator::OperationCoordinator,
) -> Result<ModelsCheckReport, WorkbenchError> {
    let secret = privacy_redact::SecretString::new(api_key);
    let api_key = secret.expose_secret().as_str();
    let guard =
        coordinator
            .operation_tracker
            .try_enter("verify-models", "", OperationPhase::Verifying)?;
    let mode = if allow_same_origin_redirects {
        RedirectMode::SameHttpsOrigin
    } else {
        RedirectMode::None
    };
    let proto = match protocol.as_str() {
        "anthropic" => ApiProtocol::Anthropic,
        "gemini" => ApiProtocol::Gemini,
        "openai" | "open-ai" => ApiProtocol::OpenAi,
        _ => return Err(WorkbenchError::precondition("核验协议无效。")),
    };
    let auth = verification_auth(client, proto)?;
    let report = verify_models_with_auth(&base_url, api_key, proto, auth, mode, guard.token())
        .await
        .map_err(|e| sanitize_verifier_error(e, api_key))?;
    guard.transition(OperationPhase::Finishing)?;
    let report = sanitize_verification_report(report, api_key);

    coordinator
        .audit_store
        .try_push(build_verification_audit_record(&report, api_key))?;

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_store::AuditStore;
    use verifier::AuthEvidence;

    #[test]
    fn verification_matches_the_client_and_keeps_manual_anthropic_keys_separate() {
        use ApiProtocol::{Anthropic, Gemini, OpenAi};
        use ConnectionClient::{Antigravity, ClaudeCode, ClaudeDesktop, Codex};
        for protocol in [OpenAi, Anthropic, Gemini] {
            assert_eq!(
                verification_auth(None, protocol).unwrap(),
                AuthMode::ProtocolDefault
            );
            assert_eq!(
                verification_auth(Some(Codex), protocol).is_ok(),
                protocol == OpenAi
            );
            assert_eq!(
                verification_auth(Some(Antigravity), protocol).is_ok(),
                protocol != Anthropic
            );
            for client in [ClaudeCode, ClaudeDesktop] {
                let auth = verification_auth(Some(client), protocol);
                if protocol == Anthropic {
                    assert_eq!(auth.unwrap(), AuthMode::ClaudeBearer);
                } else {
                    assert!(auth.is_err());
                }
            }
        }
    }

    #[test]
    fn verification_audit_record_scrubs_known_api_key_from_url_path_before_persisting() {
        let marker = "SYNTHETIC_FIXTURE_VALUE";
        let dir = std::env::temp_dir().join(format!(
            "cca_verify_audit_scrub_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("audit.jsonl");
        let store = AuditStore::open(log_path.clone());

        let report = ModelsCheckReport {
            ok: true,
            status_code: 200,
            latency_ms: 12,
            endpoint_checked: format!("http://127.0.0.1:41234/tenant/{marker}/v1/models"),
            requested_url: format!("http://127.0.0.1:41234/tenant/{marker}/v1/models"),
            final_url: format!("http://127.0.0.1:41234/tenant/{marker}/v1/models"),
            redirect_location: None,
            content_type: Some("application/json".into()),
            network_reachable: true,
            response_schema_valid: true,
            auth_evidence: AuthEvidence::ValidModelList,
            model_count: 1,
            sample_models: vec!["fixture-model".into()],
            message: "ok".into(),
        };
        store
            .try_push(build_verification_audit_record(&report, marker))
            .unwrap();

        let disk = std::fs::read_to_string(&log_path).unwrap();
        assert!(!disk.contains(marker), "disk JSONL leaked api key: {disk}");
        let private_rows = store.list_with_privacy(true).unwrap();
        assert_eq!(private_rows.len(), 1);
        assert!(!private_rows[0].target_path.contains(marker));
        assert!(!private_rows[0].note.contains(marker));
        let private_export = store.export_json(true).unwrap();
        assert!(!private_export.contains(marker));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verification_audit_record_scrubs_url_builder_percent_encoded_secret_before_persisting() {
        let secret = "Fixture/Label+Value=";
        let mut built = url::Url::parse("http://127.0.0.1:41234/tenant").unwrap();
        built
            .path_segments_mut()
            .unwrap()
            .push(secret)
            .push("v1")
            .push("models");
        let built_url = built.to_string();
        assert!(
            built_url.contains("Fixture%2FLabel+Value="),
            "expected url::Url::path_segments_mut to percent-encode '/': {built_url}"
        );

        let dir = std::env::temp_dir().join(format!(
            "cca_verify_audit_url_builder_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("audit.jsonl");
        let store = AuditStore::open(log_path.clone());

        let report = ModelsCheckReport {
            ok: true,
            status_code: 200,
            latency_ms: 9,
            endpoint_checked: built_url.clone(),
            requested_url: built_url.clone(),
            final_url: built_url,
            redirect_location: None,
            content_type: Some("application/json".into()),
            network_reachable: true,
            response_schema_valid: true,
            auth_evidence: AuthEvidence::ValidModelList,
            model_count: 1,
            sample_models: vec!["fixture-model".into()],
            message: "ok".into(),
        };
        store
            .try_push(build_verification_audit_record(&report, secret))
            .unwrap();

        let disk = std::fs::read_to_string(&log_path).unwrap();
        let private_rows = store.list_with_privacy(true).unwrap();
        let private_export = store.export_json(true).unwrap();
        for forbidden in ["Fixture", "Label", "Value", "%2F"] {
            assert!(
                !disk.contains(forbidden),
                "disk JSONL leaked '{forbidden}': {disk}"
            );
            assert!(
                !private_rows[0].target_path.contains(forbidden),
                "private target_path leaked '{forbidden}': {}",
                private_rows[0].target_path
            );
            assert!(
                !private_rows[0].note.contains(forbidden),
                "private note leaked '{forbidden}': {}",
                private_rows[0].note
            );
            assert!(
                !private_export.contains(forbidden),
                "private export leaked '{forbidden}': {private_export}"
            );
        }
        // Returned `ModelsCheckReport` itself must ALSO scrub the URL-builder percent-encoded
        // secret before reaching any frontend UI/state (even with privacy mode OFF)!
        let sanitized_report = sanitize_verification_report(report, secret);
        for field in [
            sanitized_report.endpoint_checked.as_str(),
            sanitized_report.requested_url.as_str(),
            sanitized_report.final_url.as_str(),
            sanitized_report.message.as_str(),
        ] {
            for forbidden in ["Fixture", "Label", "Value", "%2F"] {
                assert!(
                    !field.contains(forbidden),
                    "sanitized report leaked '{forbidden}': {field}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verification_scrubs_short_two_char_secret_from_returned_report_and_audit_without_corrupting_other_segments(
    ) {
        let short_secret = "QZ";
        let raw_url = "http://127.0.0.1:41234/tenant/QZ/v1/models";
        let report = ModelsCheckReport {
            ok: true,
            status_code: 200,
            latency_ms: 5,
            endpoint_checked: raw_url.into(),
            requested_url: raw_url.into(),
            final_url: raw_url.into(),
            redirect_location: Some("http://127.0.0.1:41234/next/QZ/v1/models".into()),
            content_type: Some("application/json".into()),
            network_reachable: true,
            response_schema_valid: true,
            auth_evidence: AuthEvidence::ValidModelList,
            model_count: 1,
            sample_models: vec!["fixture-model".into()],
            message: "ok".into(),
        };

        let sanitized = sanitize_verification_report(report, short_secret);
        assert!(
            !sanitized.endpoint_checked.contains("QZ"),
            "{}",
            sanitized.endpoint_checked
        );
        assert!(
            !sanitized.requested_url.contains("QZ"),
            "{}",
            sanitized.requested_url
        );
        assert!(
            !sanitized.final_url.contains("QZ"),
            "{}",
            sanitized.final_url
        );
        assert!(
            !sanitized
                .redirect_location
                .as_deref()
                .unwrap_or("")
                .contains("QZ"),
            "{:?}",
            sanitized.redirect_location
        );
        // Unrelated path segments (`tenant`, `v1`, `models`) must remain intact.
        assert!(
            sanitized.final_url.contains("/tenant/***/v1/models"),
            "{}",
            sanitized.final_url
        );

        let dir = std::env::temp_dir().join(format!(
            "cca_verify_short_key_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("audit.jsonl");
        let store = AuditStore::open(log_path.clone());
        store
            .try_push(build_verification_audit_record(&sanitized, short_secret))
            .unwrap();

        let disk = std::fs::read_to_string(&log_path).unwrap();
        let private_rows = store.list_with_privacy(true).unwrap();
        let private_export = store.export_json(true).unwrap();
        assert!(
            !disk.contains("QZ"),
            "disk JSONL leaked short secret: {disk}"
        );
        assert!(!private_rows[0].target_path.contains("QZ"));
        assert!(!private_rows[0].note.contains("QZ"));
        assert!(!private_export.contains("QZ"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verification_error_sanitizer_and_mime_parameters_scrub_secrets_before_ipc() {
        let secret = "TOPSECRET_ROUTE_KEY_99";
        let err_msg = sanitize_verifier_error(
            VerifierError::InvalidUrl(format!("http://remote.example/tenant/{secret}/v1/models")),
            secret,
        );
        assert!(
            !err_msg.message.contains(secret),
            "sanitized verifier error leaked API key: {err_msg}"
        );

        let raw_report = ModelsCheckReport {
            ok: true,
            status_code: 200,
            latency_ms: 4,
            endpoint_checked: format!("http://127.0.0.1:41234/tenant/{secret}/v1/models"),
            requested_url: format!("http://127.0.0.1:41234/tenant/{secret}/v1/models"),
            final_url: format!("http://127.0.0.1:41234/tenant/{secret}/v1/models"),
            redirect_location: None,
            content_type: Some(format!(
                "application/json; profile=\"https://internal.test/{secret}\"; charset=utf-8"
            )),
            network_reachable: true,
            response_schema_valid: true,
            auth_evidence: AuthEvidence::ValidModelList,
            model_count: 1,
            sample_models: vec!["gpt-5".into()],
            message: "ok".into(),
        };
        let sanitized = sanitize_verification_report(raw_report, secret);
        assert_eq!(sanitized.content_type.as_deref(), Some("application/json"));
        assert!(!sanitized.endpoint_checked.contains(secret));
        assert!(!sanitized.final_url.contains(secret));
    }
}
