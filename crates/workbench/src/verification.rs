//! Endpoint verification with a sanitized durable audit record.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use crate::audit_store::sanitize_endpoint_url_for_audit;
use chrono::Utc;
use tx_engine::AuditRecord;
use verifier::{verify_models_zero_cost, ApiProtocol, ModelsCheckReport};

pub async fn verify_endpoint_models(
    base_url: String,
    api_key: String,
    protocol: String,
    coordinator: &crate::coordinator::OperationCoordinator,
) -> Result<ModelsCheckReport, String> {
    let proto = match protocol.as_str() {
        "anthropic" => ApiProtocol::Anthropic,
        "gemini" => ApiProtocol::Gemini,
        _ => ApiProtocol::OpenAi,
    };
    let report = verify_models_zero_cost(&base_url, &api_key, proto)
        .await
        .map_err(|e| e.to_string())?;

    let sanitized_requested = sanitize_endpoint_url_for_audit(&report.requested_url);
    let sanitized_final = sanitize_endpoint_url_for_audit(&report.final_url);

    coordinator.audit_store.try_push(AuditRecord {
        timestamp: Utc::now().to_rfc3339(),
        app: "verifier".into(),
        action: "verify-models".into(),
        root_id: None,
        tx_id: None,
        target_path: sanitized_requested.clone(),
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
    })?;

    Ok(report)
}
