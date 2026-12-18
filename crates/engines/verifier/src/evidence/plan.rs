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
// The only visible output is one no-argument call or the integer 398.
pub(super) const THINKING_OUTPUT: u32 = 1_024 + 256;
pub(super) const SHORT_OUTPUT: u32 = 128;
pub(super) fn context_output(protocol: ApiProtocol) -> u32 {
    // Some Messages responses include formatting or reasoning before the JSON.
    match protocol {
        ApiProtocol::Anthropic => 256,
        _ => SHORT_OUTPUT,
    }
}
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

fn filler_input_tokens(protocol: ApiProtocol, chars: u32) -> u32 {
    // checks::filler emits 62 ASCII characters per archive note, including
    // the four-digit ID and LF. Round a truncated final note up to a full one.
    const NOTE_CHARS: u32 =
        b"Archive note 0000: spring rain, oak leaves and stone bridges.\n".len() as u32;
    let notes = chars.div_ceil(NOTE_CHARS);
    match protocol {
        ApiProtocol::OpenAi => notes * 16,
        ApiProtocol::Anthropic => notes * 26 + 512,
        // Retain the character estimate until Gemini has its own samples.
        ApiProtocol::Gemini => chars / 4 + 128,
    }
}

fn estimate(check: ProbeCheck, selection: &VerificationSelection) -> ProbeEstimate {
    use ProbeCheck::*;
    let (requests, input, output) = match check {
        ThinkingSignature => (3, 4_096, THINKING_OUTPUT),
        PromptCache => (
            2,
            filler_input_tokens(selection.protocol, CACHE_PREFIX_CHARS),
            SHORT_OUTPUT,
        ),
        TokenCount => (2, 256, SHORT_OUTPUT),
        // Responses with a tool schema reached 5,559 tokens including
        // the gateway overhead reserved below.
        NativeTools if selection.protocol == ApiProtocol::OpenAi => (3, 2_048, SHORT_OUTPUT),
        NativeTools if selection.protocol == ApiProtocol::Anthropic => (3, 1_280, SHORT_OUTPUT),
        NativeTools => (3, 512, SHORT_OUTPUT),
        LongContext => (
            CONTEXT_ROUNDS,
            filler_input_tokens(selection.protocol, selection.context_length.chars()),
            context_output(selection.protocol),
        ),
        Baseline => (4 * selection.samples_per_group, 256, OPEN_OUTPUT),
    };
    // The short Responses metering call reported 4,165 total input tokens.
    // Reserve a fixed allowance on every call, including both baseline routes.
    let input = match selection.protocol {
        ApiProtocol::OpenAi => input + 4_096,
        _ => input,
    };
    // Counting and generating both send the prompt. Only the latter generates output.
    let generations = if check == TokenCount { 1 } else { requests };
    ProbeEstimate {
        check,
        max_requests: requests,
        estimated_input_tokens: input * u32::from(requests),
        max_output_tokens: output * u32::from(generations),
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
    let checks: Vec<_> = selection
        .checks
        .iter()
        .map(|&check| estimate(check, &selection))
        .collect();
    // A changed request or token budget must invalidate earlier confirmations.
    let serialized = serde_json::to_vec(&(&selection, &checks))
        .map_err(|_| VerifierError::InvalidPlan("核验计划无效"))?;
    let plan_id = format!("{:x}", Sha256::digest(serialized));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(
        protocol: ApiProtocol,
        context_length: ContextLength,
        checks: Vec<ProbeCheck>,
    ) -> VerificationEstimate {
        estimate_verification(&VerificationSelection {
            protocol,
            base_url: "https://gateway.example.test".into(),
            model: "fixture-model".into(),
            checks,
            context_length,
            baseline: None,
            samples_per_group: 0,
        })
        .unwrap()
    }

    #[test]
    fn cache_and_context_quotes_cover_measured_total_input() {
        for (protocol, cache_peak, context_peak) in [
            (ApiProtocol::OpenAi, 12_089, 11_968),
            (ApiProtocol::Anthropic, 13_782, 13_620),
        ] {
            let plan = quote(
                protocol,
                ContextLength::Standard,
                vec![ProbeCheck::PromptCache, ProbeCheck::LongContext],
            );
            assert!(plan.checks[0].estimated_input_tokens >= 2 * cache_peak);
            assert!(plan.checks[1].estimated_input_tokens >= 3 * context_peak);
            assert_eq!(plan.max_requests, 5);
            assert_eq!(
                plan.max_output_tokens,
                2 * SHORT_OUTPUT + 3 * context_output(protocol)
            );
        }
    }

    #[test]
    fn context_quotes_scale_the_filler_but_not_the_fixed_overhead() {
        for (protocol, expected) in [
            (ApiProtocol::OpenAi, [37_104, 111_408, 174_912]),
            (ApiProtocol::Anthropic, [41_862, 162_606, 265_800]),
            (ApiProtocol::Gemini, [24_384, 96_384, 157_884]),
        ] {
            let inputs = [
                ContextLength::Standard,
                ContextLength::Long,
                ContextLength::Extended,
            ]
            .map(|length| {
                quote(protocol, length, vec![ProbeCheck::LongContext]).estimated_input_tokens
            });
            assert_eq!(inputs, expected);
        }
    }

    #[test]
    fn counting_quotes_one_generation_and_tools_allow_for_schema_input() {
        for (protocol, metering, tools) in [
            (ApiProtocol::OpenAi, 8_704, 18_432),
            (ApiProtocol::Anthropic, 512, 3_840),
            (ApiProtocol::Gemini, 512, 1_536),
        ] {
            let plan = quote(
                protocol,
                ContextLength::Standard,
                vec![ProbeCheck::TokenCount, ProbeCheck::NativeTools],
            );
            assert_eq!(plan.checks[0].estimated_input_tokens, metering);
            assert_eq!(plan.checks[1].estimated_input_tokens, tools);
            assert_eq!(plan.estimated_input_tokens, metering + tools);
            assert_eq!(plan.checks[0].max_output_tokens, SHORT_OUTPUT);
            assert_eq!(plan.max_requests, 5);
            assert_eq!(plan.max_output_tokens, 4 * SHORT_OUTPUT);
        }
    }

    #[test]
    fn responses_baseline_quotes_include_overhead_on_both_routes() {
        for (samples_per_group, input) in [(8, 139_264), (24, 417_792)] {
            let plan = estimate_verification(&VerificationSelection {
                protocol: ApiProtocol::OpenAi,
                base_url: "https://gateway.example.test".into(),
                model: "fixture-model".into(),
                checks: vec![ProbeCheck::Baseline],
                context_length: ContextLength::Standard,
                baseline: Some(BaselineTarget {
                    base_url: "https://reference.example.test".into(),
                    model: "fixture-model".into(),
                }),
                samples_per_group,
            })
            .unwrap();
            assert_eq!(plan.max_requests, samples_per_group * 4);
            assert_eq!(plan.estimated_input_tokens, input);
        }
    }
}
