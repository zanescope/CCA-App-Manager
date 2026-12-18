//! A verification plan describes the exact user-selected work before sending a credential.
use crate::{
    normalize_anthropic_base, normalize_gemini_base, normalize_openai_base, ApiProtocol, Result,
    VerifierError,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;
use url::Url;

pub(super) const CACHE_PREFIX_CHARS: u32 = 32_768;
pub(super) const THINKING_OUTPUT: u32 = 1_536;
pub(super) const SHORT_OUTPUT: u32 = 128;
pub(super) const OPEN_OUTPUT: u32 = 256;
const CONTEXT_ROUNDS: u16 = 3;
const BASE_URL_LIMIT: usize = 2048;
const BASE_PATH_SEGMENT_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ProbeCheck {
    ThinkingSignature,
    PromptCache,
    TokenCount,
    NativeTools,
    LongContext,
    Baseline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ContextLength {
    Standard,
    Long,
    Extended,
}

impl ContextLength {
    pub(super) fn chars(self) -> u32 {
        match self {
            Self::Standard => 32_000,
            Self::Long => 128_000,
            Self::Extended => 210_000,
        }
    }
}

#[derive(Clone, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaselineTarget {
    pub base_url: String,
    pub model: String,
}

#[derive(Clone, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerificationSelection {
    pub protocol: ApiProtocol,
    pub base_url: String,
    pub model: String,
    pub checks: Vec<ProbeCheck>,
    pub context_length: ContextLength,
    pub baseline: Option<BaselineTarget>,
    pub samples_per_group: u16,
}

#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProbeEstimate {
    pub check: ProbeCheck,
    pub max_requests: u16,
    pub estimated_input_tokens: u32,
    pub max_output_tokens: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VerificationEstimate {
    pub checks: Vec<ProbeEstimate>,
    pub max_requests: u16,
    pub estimated_input_tokens: u32,
    pub max_output_tokens: u32,
    pub plan_id: String,
}

pub(super) struct Prepared {
    pub selection: VerificationSelection,
    pub target: Url,
    pub baseline: Option<Url>,
    pub estimate: VerificationEstimate,
}

fn normalize(url: &str, protocol: ApiProtocol) -> Result<Url> {
    if url.len() > BASE_URL_LIMIT {
        return Err(VerifierError::InvalidPlan("接口根地址过长"));
    }
    let normalized = match protocol {
        ApiProtocol::OpenAi => normalize_openai_base(url),
        ApiProtocol::Anthropic => normalize_anthropic_base(url),
        ApiProtocol::Gemini => normalize_gemini_base(url),
    }?;
    let parsed =
        Url::parse(&normalized).map_err(|_| VerifierError::InvalidPlan("接口根地址无效"))?;
    if parsed
        .path_segments()
        .is_some_and(|segments| segments.count() > BASE_PATH_SEGMENT_LIMIT)
    {
        return Err(VerifierError::InvalidPlan("接口根地址的路径段过多"));
    }
    Ok(parsed)
}

pub(super) fn gemini_model_id(value: &str) -> Result<&str> {
    let id = value.strip_prefix("models/").unwrap_or(value);
    if id.is_empty() || id.contains(['/', ':']) || matches!(id, "." | "..") {
        return Err(VerifierError::InvalidPlan("Gemini 模型标识无效"));
    }
    Ok(id)
}

fn valid_model(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b':' | b'/'))
        && !value
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
}

fn estimate(check: ProbeCheck, selection: &VerificationSelection) -> ProbeEstimate {
    use ProbeCheck::*;
    let (requests, input, output) = match check {
        ThinkingSignature => (3, 4_096, THINKING_OUTPUT),
        PromptCache => (2, CACHE_PREFIX_CHARS / 4 + 128, SHORT_OUTPUT),
        // The free count endpoint receives the same transcript as the generation
        // endpoint. Account for the text on both calls in the quote.
        TokenCount => (2, 256, SHORT_OUTPUT / 2),
        NativeTools => (2, 384, SHORT_OUTPUT),
        LongContext => (
            CONTEXT_ROUNDS,
            selection.context_length.chars() / 4 + 128,
            SHORT_OUTPUT,
        ),
        Baseline => (4 * selection.samples_per_group, 256, OPEN_OUTPUT),
    };
    ProbeEstimate {
        check,
        max_requests: requests,
        estimated_input_tokens: input * u32::from(requests),
        max_output_tokens: output * u32::from(requests),
    }
}

pub(super) fn prepare(selection: &VerificationSelection) -> Result<Prepared> {
    use ProbeCheck::*;
    let mut selection = selection.clone();
    selection.checks.sort_unstable();
    selection.checks.dedup();
    if !valid_model(&selection.model) || selection.checks.is_empty() {
        return Err(VerifierError::InvalidPlan(
            "请选择核验项目并填写有效的模型标识",
        ));
    }
    if selection.protocol == ApiProtocol::Gemini {
        gemini_model_id(&selection.model)?;
    }
    if selection.checks.contains(&ThinkingSignature) && selection.protocol != ApiProtocol::Anthropic
    {
        return Err(VerifierError::InvalidPlan(
            "思考块签名核验仅适用于 Anthropic Messages",
        ));
    }
    let target = normalize(&selection.base_url, selection.protocol)?;
    selection.base_url = target.to_string();
    let baseline = if selection.checks.contains(&Baseline) {
        let baseline = selection
            .baseline
            .as_mut()
            .ok_or(VerifierError::InvalidPlan("请选择独立基线"))?;
        if !valid_model(&baseline.model) || !(8..=24).contains(&selection.samples_per_group) {
            return Err(VerifierError::InvalidPlan("基线模型或组内样本数无效"));
        }
        if selection.protocol == ApiProtocol::Gemini {
            gemini_model_id(&baseline.model)?;
        }
        let base = normalize(&baseline.base_url, selection.protocol)?;
        if base.origin() == target.origin() {
            return Err(VerifierError::InvalidPlan(
                "测试线路与对照基线必须使用不同源的接口",
            ));
        }
        baseline.base_url = base.to_string();
        Some(base)
    } else {
        selection.baseline = None;
        selection.samples_per_group = 0;
        None
    };
    let serialized =
        serde_json::to_vec(&selection).map_err(|_| VerifierError::InvalidPlan("核验计划无效"))?;
    let plan_id = format!("{:x}", Sha256::digest(serialized));
    let checks: Vec<_> = selection
        .checks
        .iter()
        .map(|&check| estimate(check, &selection))
        .collect();
    let estimate = VerificationEstimate {
        max_requests: checks.iter().map(|check| check.max_requests).sum(),
        estimated_input_tokens: checks
            .iter()
            .map(|check| check.estimated_input_tokens)
            .sum(),
        max_output_tokens: checks.iter().map(|check| check.max_output_tokens).sum(),
        plan_id,
        checks,
    };
    Ok(Prepared {
        selection,
        target,
        baseline,
        estimate,
    })
}

pub fn estimate_verification(selection: &VerificationSelection) -> Result<VerificationEstimate> {
    Ok(prepare(selection)?.estimate)
}
