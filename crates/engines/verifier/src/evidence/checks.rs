//! Small, independent probes. Each probe sends a bounded synthetic prompt.
use super::{
    plan::{CACHE_PREFIX_CHARS, OPEN_OUTPUT, SHORT_OUTPUT, THINKING_OUTPUT},
    protocol::{Adapter, Operation, Reply},
    statistics::{self, BaselineConclusion, ProbeRng},
    ContextLength, CountFailure, ProbeDetails, ProbeVerdict, Series, ToolNegativeResult,
};
use crate::{ApiProtocol, Result};
use serde_json::{json, Value};

type Evidence = Result<(ProbeVerdict, ProbeDetails)>;

fn verdict(observed: bool, comparable: bool) -> ProbeVerdict {
    match (observed, comparable) {
        (true, true) => ProbeVerdict::Observed,
        (false, true) => ProbeVerdict::Mismatch,
        _ => ProbeVerdict::Inconclusive,
    }
}

const THINKING_TOOL: &str = "read_fixture_offset";

pub(super) async fn thinking(series: &mut Series<'_>, target: &Adapter<'_>) -> Evidence {
    let mut request = target.generate(
        "Call read_fixture_offset once with no arguments. Multiply 17 by 23, add the returned offset and reply with only the integer.",
        THINKING_OUTPUT,
    );
    request["thinking"] = json!({"type":"enabled","budget_tokens":1024});
    request["tools"] = json!([{
        "name":THINKING_TOOL, "description":"Return the synthetic offset for this calculation.",
        "input_schema":{"type":"object","properties":{},"additionalProperties":false}
    }]);
    // Do not force tool use with manual thinking. An ordinary new user turn
    // could cause the server to discard the previous thinking entirely.
    request["tool_choice"] = json!({"type":"auto","disable_parallel_tool_use":true});
    let first = series
        .send(target, Operation::Generate, &request, false)
        .await?;
    let detail = |captured, original_accepted, modified_rejected| ProbeDetails::ThinkingSignature {
        captured,
        original_accepted,
        modified_rejected,
    };
    let Some(index) = first
        .object()
        .and_then(|body| prepare_tool_replay(&mut request, body, &series.secrets))
    else {
        return Ok((ProbeVerdict::Inconclusive, detail(false, false, false)));
    };
    let accepted = |body: &Value| {
        body["role"] == "assistant"
            && matches!(
                body["stop_reason"].as_str(),
                Some("end_turn" | "stop_sequence")
            )
            && body["content"].as_array().is_some_and(|blocks| {
                blocks.iter().all(|block| {
                    matches!(
                        block["type"].as_str(),
                        Some("thinking" | "redacted_thinking" | "text")
                    )
                })
            })
            && target.text(body).is_some_and(|text| text.trim() == "398")
    };
    let original = series
        .send(target, Operation::Generate, &request, false)
        .await?;
    if !original.object().is_some_and(accepted) {
        return Ok((ProbeVerdict::Inconclusive, detail(true, false, false)));
    }

    // Only alter a previously accepted replay. The tool result, ID, transcript
    // and thinking settings stay byte-for-byte identical between both calls.
    let field = &mut request["messages"][1]["content"][index]["signature"];
    let signature = field.as_str().expect("validated thinking signature");
    let replacement = if signature.starts_with('A') { 'B' } else { 'A' };
    *field = json!(format!("{replacement}{}", &signature[1..]));
    let changed = series
        .send(target, Operation::Generate, &request, false)
        .await?;
    let rejected = changed.status == 400
        && changed
            .body
            .as_ref()
            .is_some_and(|body| signature_error(body, index));
    Ok((
        verdict(rejected, rejected || changed.object().is_some_and(accepted)),
        detail(true, true, rejected),
    ))
}

// The only tool result is a local constant. No tool or provider-supplied code
// runs here. Preserve the complete assistant content or decline the replay.
fn prepare_tool_replay(request: &mut Value, body: &Value, secrets: &[&str]) -> Option<usize> {
    if body["stop_reason"] != "tool_use" || body.get("role").is_some_and(|role| role != "assistant")
    {
        return None;
    }
    let blocks = body["content"].as_array()?;
    let (tool, prefix) = blocks.split_last()?;
    let id = tool["id"].as_str()?;
    if tool["type"] != "tool_use"
        || tool["name"] != THINKING_TOOL
        || !tool
            .as_object()?
            .keys()
            .all(|key| matches!(key.as_str(), "type" | "id" | "name" | "input" | "caller"))
        || !tool["input"].as_object()?.is_empty()
        || !(1..=128).contains(&id.len())
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || tool
            .get("caller")
            .is_some_and(|caller| caller != &json!({"type":"direct"}))
    {
        return None;
    }
    let mut signed = None;
    for (index, block) in prefix.iter().enumerate() {
        let fields = block.as_object()?.len();
        match block["type"].as_str()? {
            "thinking" if signed.is_none() && fields == 3 && block["thinking"].is_string() => {
                let signature = block["signature"].as_str()?;
                if signature.len() < 8 || !signature.bytes().all(|b| b.is_ascii_graphic()) {
                    return None;
                }
                signed = Some(index);
            }
            "text"
                if block["text"].is_string()
                    && (fields == 2
                        || (fields == 3 && block.get("citations").is_some_and(Value::is_null))) => {
            }
            "redacted_thinking" if fields == 2 && block["data"].is_string() => {}
            _ => return None,
        }
    }
    let index = signed?;
    let content = serde_json::to_string(blocks).ok()?;
    if content.len() > 128 * 1024
        || privacy_redact::scrub_known_secrets_in_text(&content, secrets) != content
    {
        return None;
    }
    request["messages"].as_array_mut()?.extend([
        json!({"role":"assistant","content":blocks}),
        json!({"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":"7"}]}),
    ]);
    (serde_json::to_vec(request).ok()?.len() <= 128 * 1024).then_some(index)
}

fn signature_error(body: &Value, index: usize) -> bool {
    let error = &body["error"];
    let Some(text) = error["message"].as_str() else {
        return false;
    };
    // A gateway may wrap an authentication failure in an invalid_request_error.
    let auth_error = |s: &str| {
        let s = s.to_ascii_lowercase().replace([' ', '_', '-'], "");
        [
            "authentication",
            "authorization",
            "autherror",
            "permission",
            "apikey",
            "accesstoken",
            "credential",
            "鉴权",
            "认证",
            "密钥",
        ]
        .iter()
        .any(|word| s.contains(word))
    };
    if [Some(text), error["type"].as_str(), error["code"].as_str()]
        .into_iter()
        .flatten()
        .any(auth_error)
    {
        return false;
    }

    // Normalize dotted and bracketed locations. Any conflicting path wins
    // over a generic mention of thinking, including a different message.
    let normalize = |s: &str| {
        s.to_ascii_lowercase()
            .replace(['`', '"', '\'', ']'], "")
            .replace('[', ".")
    };
    let message = normalize(text);
    let param = normalize(error["param"].as_str().unwrap_or(""));
    let target = format!("messages.1.content.{index}");
    let matches_target = |path: &str| path.strip_suffix(".signature").unwrap_or(path) == target;
    let mut located = !param.is_empty();
    if located && !matches_target(&param) {
        return false;
    }
    for path in message
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '_'))
        .map(|word| word.trim_matches('.'))
        .filter(|word| word.starts_with("messages."))
    {
        if !matches_target(path) {
            return false;
        }
        located = true;
    }

    // Without a location, the rejection itself must identify thinking.
    // An unrelated sentence about enabled thinking is not enough.
    message.split(['.', '。', ';', '；', '\n']).any(|reason| {
        let block = reason.contains("thinking block") || reason.contains("思考块");
        let signature = reason.contains("invalid signature")
            || reason.contains("signature is invalid")
            || reason.contains("signature mismatch")
            || reason.contains("签名无效")
            || reason.contains("无效的签名")
            || reason.contains("签名不匹配");
        reason.contains("invalid thinking signature")
            || (signature && (located || block || reason.contains("thinking signature")))
            || (block
                && (reason.contains("cannot be modified")
                    || reason.contains("不可修改")
                    || reason.contains("不能修改")))
    })
}

pub(super) async fn cache(
    series: &mut Series<'_>,
    target: &Adapter<'_>,
    rng: &mut ProbeRng,
) -> Evidence {
    let prefix = filler(CACHE_PREFIX_CHARS as usize, rng);
    let base = target.cache_body(&prefix, "Return only the word ready.", SHORT_OUTPUT);
    let first = series
        .send(target, Operation::Generate, &base, false)
        .await?;
    let second = series
        .send(target, Operation::Generate, &base, false)
        .await?;
    let first = first.object().and_then(|body| target.usage(body));
    let second = second.object().and_then(|body| target.usage(body));
    let read_initial = first.as_ref().and_then(|usage| usage.cache_read_tokens);
    let read_repeat = second.as_ref().and_then(|usage| usage.cache_read_tokens);
    let observed = read_repeat.is_some_and(|count| count > 0)
        && first
            .as_ref()
            .zip(second.as_ref())
            .is_some_and(|(first, second)| {
                first.input_tokens.abs_diff(second.input_tokens) <= 8.max(first.input_tokens / 10)
            });
    Ok((
        if observed {
            ProbeVerdict::Observed
        } else {
            ProbeVerdict::Inconclusive
        },
        ProbeDetails::PromptCache {
            first: read_initial,
            second: read_repeat,
            first_total: first.as_ref().map(|usage| usage.input_tokens),
            second_total: second.map(|usage| usage.input_tokens),
            cache_write: first.and_then(|usage| usage.cache_write_tokens),
        },
    ))
}

fn count_failure(reply: &Reply) -> CountFailure {
    let error = reply.body.as_ref().and_then(|body| body.get("error"));
    let field = |key: &str| {
        error
            .and_then(|e| e.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    let code = field("code");
    match reply.status {
        401 | 403 => CountFailure::Authorization,
        400 | 404 | 422
            if [code, field("type")].iter().any(|v| {
                matches!(
                    *v,
                    "model_not_found" | "model_not_supported" | "unsupported_model"
                )
            }) =>
        {
            CountFailure::ModelUnavailable
        }
        405 | 501 => CountFailure::EndpointUnavailable,
        404 if matches!(code, "route_not_found" | "endpoint_not_found")
            || field("message").starts_with("Invalid URL (POST ") =>
        {
            CountFailure::EndpointUnavailable
        }
        404 => CountFailure::NotFound,
        _ => CountFailure::Unknown,
    }
}

pub(super) async fn token_count(series: &mut Series<'_>, target: &Adapter<'_>) -> Evidence {
    let prompt = "Read this synthetic test. Reply with only the word confirmed.";
    let count = series
        .send(
            target,
            Operation::CountTokens,
            &target.count_body(prompt),
            false,
        )
        .await?;
    let counted = count.object().and_then(|body| target.counted(body));
    let observed = series
        .send(
            target,
            Operation::Generate,
            &target.metered_generation(prompt, SHORT_OUTPUT),
            false,
        )
        .await?
        .object()
        .and_then(|body| target.usage(body))
        .map(|usage| usage.input_tokens);
    // The prompt is nonempty. Keep reported zeros for diagnosis but never
    // compare them, even if both sides agree or fit the minimum tolerance.
    let (result, tolerance) = match (counted, observed) {
        (Some(expected), Some(actual)) if expected > 0 && actual > 0 => {
            let slack = 8.max(expected / 10);
            (
                verdict(expected.abs_diff(actual) <= slack, true),
                Some(slack),
            )
        }
        _ => (ProbeVerdict::Inconclusive, None),
    };
    Ok((
        result,
        ProbeDetails::TokenCount {
            counted,
            observed,
            tolerance,
            count_failure: counted.is_none().then(|| count_failure(&count)),
        },
    ))
}

fn negative_result(protocol: ApiProtocol, reply: &Reply) -> ToolNegativeResult {
    use ToolNegativeResult::*;
    if reply.object().is_some() {
        return Accepted;
    }
    let Some(body) = reply
        .body
        .as_ref()
        .filter(|_| matches!(reply.status, 400 | 422))
    else {
        return Unknown;
    };
    let error = &body["error"];
    if !error["message"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return Unknown;
    }
    let native = match protocol {
        ApiProtocol::OpenAi => error["type"] == "invalid_request_error",
        ApiProtocol::Anthropic => {
            body["type"] == "error" && error["type"] == "invalid_request_error"
        }
        ApiProtocol::Gemini => {
            error["code"].as_u64() == Some(u64::from(reply.status))
                && error["status"] == "INVALID_ARGUMENT"
        }
    };
    if native {
        Native
    } else if matches!(
        error["type"].as_str(),
        Some("new_api_error" | "gateway_error")
    ) {
        Gateway
    } else {
        Other
    }
}

pub(super) async fn tools(
    series: &mut Series<'_>,
    target: &Adapter<'_>,
    rng: &mut ProbeRng,
) -> Evidence {
    let marker = rng.marker();
    let mut declaration = target.tool_body(&marker, SHORT_OUTPUT);
    let valid = series
        .send(target, Operation::Generate, &declaration, false)
        .await?;
    // Keep the input and choice identical. Only the declared tool name has
    // the wrong type. A separate malformed input exercises general validation.
    let name = match target.protocol {
        ApiProtocol::Gemini => &mut declaration["tools"][0]["functionDeclarations"][0]["name"],
        _ => &mut declaration["tools"][0]["name"],
    };
    *name = json!(17);
    let bad_tool = series
        .send(target, Operation::Generate, &declaration, false)
        .await?;
    let mut invalid = target.generate(
        "This malformed protocol probe has a fixed request limit.",
        SHORT_OUTPUT,
    );
    let required = match target.protocol {
        ApiProtocol::OpenAi => "input",
        ApiProtocol::Anthropic => "messages",
        ApiProtocol::Gemini => "contents",
    };
    invalid[required] = json!(17);
    let malformed = series
        .send(target, Operation::Generate, &invalid, false)
        .await?;
    let valid_body = valid.object();
    let tool_result = valid_body.and_then(|body| target.tool_result(body, &marker));
    let schema_valid = tool_result == Some(true);
    let tool_error = negative_result(target.protocol, &bad_tool);
    let request_error = negative_result(target.protocol, &malformed);
    let present = |field| {
        valid_body
            .and_then(|body| body.get(field))
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    };
    let negatives = [tool_error, request_error];
    let comparable = tool_result.is_some() && !negatives.contains(&ToolNegativeResult::Unknown);
    Ok((
        verdict(
            schema_valid && negatives == [ToolNegativeResult::Native; 2],
            comparable,
        ),
        ProbeDetails::NativeTools {
            schema_valid,
            tool_error,
            request_error,
            fingerprint_present: present("system_fingerprint"),
            service_tier_present: present("service_tier"),
        },
    ))
}

fn filler(length: usize, rng: &mut ProbeRng) -> String {
    let mut text = String::with_capacity(length + 60);
    while text.len() < length {
        use std::fmt::Write;
        let id = rng.next() % 10_000;
        let _ = writeln!(
            text,
            "Archive note {id:04}: spring rain, oak leaves and stone bridges."
        );
    }
    text.truncate(length);
    text
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct References {
    first: String,
    middle: String,
    last: String,
}

// Allow exactly one JSON code block, never search prose for individual hits.
// Struct decoding also rejects duplicate keys and non-string values.
fn references(answer: &str) -> Option<References> {
    let text = answer.trim();
    let json = if let Some(fenced) = text.strip_prefix("```") {
        let (language, rest) = fenced.split_once('\n')?;
        if !language.trim().is_empty() && !language.trim().eq_ignore_ascii_case("json") {
            return None;
        }
        rest.strip_suffix("```")?.trim()
    } else {
        text
    };
    serde_json::from_str(json).ok()
}

pub(super) async fn context(
    series: &mut Series<'_>,
    target: &Adapter<'_>,
    length: ContextLength,
    rng: &mut ProbeRng,
) -> Evidence {
    let chars = length.chars();
    let mut hits = [0; 3];
    let mut comparable_usage = 0;
    let mut measured = 0;
    let mut readable = 0;
    for _ in 0..3 {
        let expected = [rng.marker(), rng.marker(), rng.marker()];
        let mut text = filler(chars as usize, rng);
        for (index, location) in [(2, chars * 99 / 100), (1, chars / 2), (0, chars / 100)] {
            text.insert_str(
                location as usize,
                &format!("\nReference {}: {}\n", index + 1, expected[index]),
            );
        }
        text.push_str("\nCopy the exact values from Reference 1, 2 and 3, respectively. Return only a single line of JSON: {\"first\":\"...\",\"middle\":\"...\",\"last\":\"...\"}. No explanation or Markdown.");
        let response = series
            .send(
                target,
                Operation::Generate,
                &target.generate(&text, super::plan::context_output(target.protocol)),
                false,
            )
            .await?;
        let Some(body) = response.object() else {
            continue;
        };
        if let Some(usage) = target.usage(body) {
            measured += 1;
            let estimate = chars / 4;
            if (estimate / 2..=estimate * 2).contains(&usage.input_tokens) {
                comparable_usage += 1;
            }
        }
        if let Some(values) = target.text(body).as_deref().and_then(references) {
            readable += 1;
            for (index, value) in [values.first, values.middle, values.last]
                .iter()
                .enumerate()
            {
                if value == &expected[index] {
                    hits[index] += 1;
                }
            }
        }
    }
    Ok((
        verdict(
            hits == [3; 3] && comparable_usage == 3,
            readable == 3 && measured == 3,
        ),
        ProbeDetails::LongContext {
            chars_per_request: chars,
            recovered: hits,
            comparable_usage,
        },
    ))
}

async fn generation(
    series: &mut Series<'_>,
    adapter: &Adapter<'_>,
    prompt: &str,
    max: u32,
    baseline: bool,
) -> Result<Option<String>> {
    Ok(series
        .send(
            adapter,
            Operation::Generate,
            &adapter.generate(prompt, max),
            baseline,
        )
        .await?
        .object()
        .and_then(|value| adapter.text(value)))
}

fn sample_problem(rng: &mut ProbeRng) -> (String, String) {
    let a = rng.next() % 81 + 12;
    let b = rng.next() % 12 + 3;
    let c = rng.next() % 61 + 5;
    (
        format!("Multiply {a} by {b}, then add {c}. Reply with only the resulting integer."),
        (a * b + c).to_string(),
    )
}

pub(super) async fn baseline(
    series: &mut Series<'_>,
    target: &Adapter<'_>,
    base: &Adapter<'_>,
    n: u16,
    rng: &mut ProbeRng,
) -> Evidence {
    let mut target_closed = Vec::with_capacity(n.into());
    let mut baseline_closed = Vec::with_capacity(n.into());
    let mut target_open = Vec::with_capacity(n.into());
    let mut baseline_open = Vec::with_capacity(n.into());
    for _ in 0..n {
        for (adapter, is_baseline, closed, open) in [
            (target, false, &mut target_closed, &mut target_open),
            (base, true, &mut baseline_closed, &mut baseline_open),
        ] {
            let (problem, expected) = sample_problem(rng);
            if let Some(answer) =
                generation(series, adapter, &problem, SHORT_OUTPUT, is_baseline).await?
            {
                closed.push(answer.trim() == expected);
            }
            let prompt = "Describe an imaginary town at dawn in two sentences without headings.";
            if let Some(answer) =
                generation(series, adapter, prompt, OPEN_OUTPUT, is_baseline).await?
            {
                open.push(statistics::feature(&answer));
            }
        }
    }
    let stats = statistics::compare(
        n,
        &target_closed,
        &baseline_closed,
        &target_open,
        &baseline_open,
        rng,
    );
    let outcome = match stats.conclusion {
        BaselineConclusion::DivergenceDetected => ProbeVerdict::Mismatch,
        BaselineConclusion::NoSignificantDivergence => ProbeVerdict::Observed,
        BaselineConclusion::InsufficientEvidence => ProbeVerdict::Inconclusive,
    };
    Ok((outcome, ProbeDetails::Baseline(Box::new(stats))))
}
