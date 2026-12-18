//! Opt-in Layer 1–3 verification. Network work follows a native, explicitly quoted plan.
mod checks;
mod plan;
mod protocol;
mod statistics;

pub use plan::{
    estimate_verification, BaselineTarget, ContextLength, ProbeCheck, ProbeEstimate,
    VerificationEstimate, VerificationSelection,
};
pub use statistics::{BaselineConclusion, BaselineStatistics};

use crate::{AuthMode, CancellationToken, Result, VerifierError};
use http_transport::PinnedClients;
use privacy_redact::{sanitize_endpoint_url_for_audit_with_secrets, scrub_known_secrets_in_text};
use protocol::{Adapter, Operation, Reply};
use serde::Serialize;
use statistics::ProbeRng;
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ProbeVerdict {
    Observed,
    Mismatch,
    Inconclusive,
}

// Only closed categories cross IPC. Provider error messages may echo secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CountFailure {
    Authorization,
    ModelUnavailable,
    EndpointUnavailable,
    NotFound,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ToolNegativeResult {
    Native,
    Gateway,
    Other,
    Accepted,
    Unknown,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProbeUsage {
    pub input_tokens: u32,
    pub output_tokens: Option<u32>,
    pub cache_write_tokens: Option<u32>,
    pub cache_read_tokens: Option<u32>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProbeRequestEvidence {
    pub requested_url: String,
    pub status_code: Option<u16>,
    pub latency_ms: u32,
    pub json_object: bool,
    pub usage: Option<ProbeUsage>,
    pub baseline: bool,
}

#[derive(Debug, Serialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProbeDetails {
    ThinkingSignature {
        captured: bool,
        original_accepted: bool,
        modified_rejected: bool,
    },
    PromptCache {
        first: Option<u32>,
        second: Option<u32>,
        first_total: Option<u32>,
        second_total: Option<u32>,
        cache_write: Option<u32>,
    },
    TokenCount {
        counted: Option<u32>,
        observed: Option<u32>,
        tolerance: Option<u32>,
        count_failure: Option<CountFailure>,
    },
    NativeTools {
        schema_valid: bool,
        tool_error: ToolNegativeResult,
        request_error: ToolNegativeResult,
        fingerprint_present: bool,
        service_tier_present: bool,
    },
    LongContext {
        chars_per_request: u32,
        recovered: [u16; 3],
        comparable_usage: u16,
    },
    Baseline(Box<BaselineStatistics>),
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub check: ProbeCheck,
    pub verdict: ProbeVerdict,
    pub detail: ProbeDetails,
    pub requests: Vec<ProbeRequestEvidence>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VerificationEvidence {
    pub probe_reports: Vec<ProbeReport>,
    pub planned_requests: u16,
    pub attempted_requests: u16,
    pub completed_requests: u16,
    pub protocol: crate::ApiProtocol,
    pub model: String,
    pub baseline_origin: Option<String>,
    pub baseline_model: Option<String>,
}

struct Series<'a> {
    requests: Vec<ProbeRequestEvidence>,
    limit: usize,
    secrets: [&'a str; 2],
}

impl Series<'_> {
    async fn send(
        &mut self,
        adapter: &Adapter<'_>,
        operation: Operation,
        body: &serde_json::Value,
        baseline: bool,
    ) -> Result<Reply> {
        if self.requests.len() >= self.limit {
            return Err(VerifierError::InvalidPlan("本次核验已达到批准的请求上限"));
        }
        let endpoint = adapter.endpoint(operation)?;
        let start = std::time::Instant::now();
        let reply = match adapter.call(&endpoint, body).await {
            Ok(reply) => reply,
            Err(
                error @ (VerifierError::Cancelled
                | VerifierError::EmptyApiKey
                | VerifierError::InvalidPlan(_)),
            ) => return Err(error),
            Err(_) => Reply {
                status: 0,
                latency_ms: start.elapsed().as_millis() as u32,
                body: None,
            },
        };
        self.requests.push(ProbeRequestEvidence {
            requested_url: sanitize_endpoint_url_for_audit_with_secrets(
                endpoint.as_str(),
                &self.secrets,
            ),
            status_code: (reply.status != 0).then_some(reply.status),
            latency_ms: reply.latency_ms,
            json_object: reply
                .body
                .as_ref()
                .is_some_and(serde_json::Value::is_object),
            usage: reply.object().and_then(|value| adapter.usage(value)),
            baseline,
        });
        Ok(reply)
    }
}

pub async fn verify_evidence_controlled(
    selection: &VerificationSelection,
    target_key: &str,
    baseline_key: &str,
    plan_id: &str,
    cancel: &CancellationToken,
) -> Result<VerificationEvidence> {
    verify_evidence_with_auth(
        selection,
        target_key,
        AuthMode::ProtocolDefault,
        baseline_key,
        plan_id,
        cancel,
    )
    .await
}

pub async fn verify_evidence_with_auth(
    selection: &VerificationSelection,
    target_key: &str,
    target_auth: AuthMode,
    baseline_key: &str,
    plan_id: &str,
    cancel: &CancellationToken,
) -> Result<VerificationEvidence> {
    let plan = plan::prepare(selection)?;
    if plan.estimate.plan_id != plan_id {
        return Err(VerifierError::InvalidPlan(
            "核验选项已变化，请重新预览请求预算",
        ));
    }
    let pool = PinnedClients::shared();
    let target = Adapter {
        protocol: plan.selection.protocol,
        auth: target_auth,
        base: &plan.target,
        model: &plan.selection.model,
        key: target_key.trim(),
        pool,
        cancel,
    };
    target.validate()?;
    let baseline = plan
        .baseline
        .as_ref()
        .zip(plan.selection.baseline.as_ref())
        .map(|(base, spec)| Adapter {
            protocol: target.protocol,
            auth: AuthMode::ProtocolDefault,
            base,
            model: &spec.model,
            key: baseline_key.trim(),
            pool,
            cancel,
        });
    if let Some(ref baseline) = baseline {
        baseline.validate()?;
    }
    let secrets = [target.key, baseline_key.trim()];
    for (url, model) in std::iter::once((&selection.base_url, &selection.model)).chain(
        selection
            .baseline
            .iter()
            .filter(|_| baseline.is_some())
            .map(|spec| (&spec.base_url, &spec.model)),
    ) {
        let canonical = url::Url::parse(url.trim())
            .map_err(|_| VerifierError::InvalidPlan("接口根地址无效"))?;
        if crate::endpoint_contains_known_secret(&canonical, &secrets)
            // Retain the generic token-prefix check for other credentials
            // pasted into a tenant path, even if neither field holds that key.
            || sanitize_endpoint_url_for_audit_with_secrets(canonical.as_str(), &secrets)
                != canonical.as_str()
            // Free-text redaction skips one- and two-byte keys. Match whole
            // model components too, including Gemini's optional models/ prefix.
            || model.split('/').any(|part| secrets.contains(&part))
            || scrub_known_secrets_in_text(model, &secrets) != *model
        {
            return Err(VerifierError::InvalidPlan(
                "接口地址和模型标识不得包含所填 API Key",
            ));
        }
    }
    let mut seed = [0; 8];
    getrandom::fill(&mut seed)
        .map_err(|_| VerifierError::InvalidPlan("无法生成本次核验的随机样本"))?;
    let mut rng = ProbeRng::new(u64::from_le_bytes(seed));
    let mut reports = Vec::new();
    let mut attempted_requests = 0;
    let mut completed_requests = 0;
    for quote in &plan.estimate.checks {
        if cancel.is_cancelled() {
            return Err(VerifierError::Cancelled);
        }
        let mut series = Series {
            requests: Vec::new(),
            limit: quote.max_requests.into(),
            secrets,
        };
        let (verdict, detail) = match quote.check {
            ProbeCheck::ThinkingSignature => checks::thinking(&mut series, &target).await?,
            ProbeCheck::PromptCache => checks::cache(&mut series, &target, &mut rng).await?,
            ProbeCheck::TokenCount => checks::token_count(&mut series, &target).await?,
            ProbeCheck::NativeTools => checks::tools(&mut series, &target, &mut rng).await?,
            ProbeCheck::LongContext => {
                checks::context(
                    &mut series,
                    &target,
                    plan.selection.context_length,
                    &mut rng,
                )
                .await?
            }
            ProbeCheck::Baseline => {
                checks::baseline(
                    &mut series,
                    &target,
                    baseline.as_ref().expect("normalized baseline"),
                    plan.selection.samples_per_group,
                    &mut rng,
                )
                .await?
            }
        };
        // All attempts consume the budget. Only a received HTTP response
        // (including 4xx and 5xx) counts towards the response total.
        attempted_requests += series.requests.len() as u16;
        completed_requests += series
            .requests
            .iter()
            .filter(|request| request.status_code.is_some())
            .count() as u16;
        reports.push(ProbeReport {
            check: quote.check,
            verdict,
            detail,
            requests: series.requests,
        });
    }
    if cancel.is_cancelled() {
        return Err(VerifierError::Cancelled);
    }
    let clean = |text: &str| scrub_known_secrets_in_text(text, &secrets);
    Ok(VerificationEvidence {
        probe_reports: reports,
        planned_requests: plan.estimate.max_requests,
        attempted_requests,
        completed_requests,
        protocol: target.protocol,
        model: clean(target.model),
        baseline_origin: baseline
            .as_ref()
            .map(|route| clean(&route.base.origin().ascii_serialization())),
        baseline_model: baseline.as_ref().map(|route| clean(route.model)),
    })
}
