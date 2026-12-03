//! Small, independent probes. Each probe sends a bounded synthetic prompt.
use super::{
    plan::{CACHE_PREFIX_CHARS, OPEN_OUTPUT, SHORT_OUTPUT, THINKING_OUTPUT},
    protocol::{Adapter, Operation},
    statistics::{self, BaselineConclusion, ProbeRng},
    ContextLength, ProbeDetails, ProbeVerdict, Series,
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

pub(super) async fn thinking(series: &mut Series<'_>, target: &Adapter<'_>) -> Evidence {
    let prompt = "Solve 12 times 37 mentally. Then reply with just the number.";
    let mut initial = target.generate(prompt, THINKING_OUTPUT);
    initial["thinking"] = json!({"type":"enabled","budget_tokens":1024});
    let received = series
        .send(target, Operation::Generate, &initial, false)
        .await?;
    let mut captured = false;
    let mut original_accepted = false;
    let mut modified_rejected = false;
    let mut comparable = false;
    if let Some(content) = received
        .object()
        .and_then(|body| body["content"].as_array())
    {
        let signatures: Vec<_> = content
            .iter()
            .enumerate()
            .filter(|(_, block)| block["type"] == "thinking")
            .filter_map(|(index, block)| block["signature"].as_str().map(|value| (index, value)))
            .collect();
        if let [(index, signature)] = signatures.as_slice() {
            if let Some(altered) = alter_signature(signature) {
                captured = true;
                let mut retry = initial;
                retry["messages"] = json!([
                    {"role":"user","content":prompt},
                    {"role":"assistant","content":content},
                    {"role":"user","content":"Return that result once more."}
                ]);
                if serde_json::to_vec(&retry).is_ok_and(|serialized| serialized.len() <= 128 * 1024)
                {
                    let valid = series
                        .send(target, Operation::Generate, &retry, false)
                        .await?;
                    original_accepted = valid
                        .object()
                        .and_then(|value| target.text(value))
                        .is_some();
                    retry["messages"][1]["content"][*index]["signature"] = json!(altered);
                    let changed = series
                        .send(target, Operation::Generate, &retry, false)
                        .await?;
                    modified_rejected = changed.status == 400
                        && changed.body.as_ref().is_some_and(|value| {
                            value["error"]["type"] == "invalid_request_error"
                                && value["error"]["message"].as_str().is_some_and(|message| {
                                    message.to_ascii_lowercase().contains("signature")
                                        || message.contains("签名")
                                })
                        });
                    comparable =
                        original_accepted && (modified_rejected || changed.object().is_some());
                }
            }
        }
    }
    Ok((
        verdict(original_accepted && modified_rejected, comparable),
        ProbeDetails::ThinkingSignature {
            captured,
            original_accepted,
            modified_rejected,
        },
    ))
}

fn alter_signature(signature: &str) -> Option<String> {
    if signature.len() < 8 || !signature.is_ascii() {
        return None;
    }
    let mut bytes = signature.as_bytes().to_vec();
    let first = bytes.first_mut()?;
    if !first.is_ascii_alphanumeric() {
        return None;
    }
    *first = if *first == b'A' { b'B' } else { b'A' };
    String::from_utf8(bytes).ok()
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
            &target.generate(prompt, SHORT_OUTPUT / 2),
            false,
        )
        .await?
        .object()
        .and_then(|body| target.usage(body))
        .map(|usage| usage.input_tokens);
    let tolerance = counted.map(|count| 8.max(count / 10));
    let comparison = counted
        .zip(observed)
        .zip(tolerance)
        .map(|((expected, actual), slack)| expected.abs_diff(actual) <= slack);
    Ok((
        verdict(comparison == Some(true), comparison.is_some()),
        ProbeDetails::TokenCount {
            counted,
            observed,
            tolerance,
        },
    ))
}

pub(super) async fn tools(
    series: &mut Series<'_>,
    target: &Adapter<'_>,
    rng: &mut ProbeRng,
) -> Evidence {
    let marker = rng.marker();
    let valid = series
        .send(
            target,
            Operation::Generate,
            &target.tool_body(&marker, SHORT_OUTPUT),
            false,
        )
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
    let schema_valid = valid_body.is_some_and(|body| target.tool_result(body, &marker));
    let error_shape = matches!(malformed.status, 400 | 422)
        && malformed.body.as_ref().is_some_and(|body| {
            let error = &body["error"];
            error["message"]
                .as_str()
                .is_some_and(|message| !message.trim().is_empty())
                && match target.protocol {
                    ApiProtocol::OpenAi | ApiProtocol::Anthropic => {
                        error["type"] == "invalid_request_error"
                    }
                    ApiProtocol::Gemini => {
                        error["code"].as_u64() == Some(u64::from(malformed.status))
                            && error["status"] == "INVALID_ARGUMENT"
                    }
                }
        });
    let present = |field| {
        valid_body
            .and_then(|body| body.get(field))
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    };
    let comparable = valid_body.is_some() && (malformed.object().is_some() || error_shape);
    Ok((
        verdict(schema_valid && error_shape, comparable),
        ProbeDetails::NativeTools {
            schema_valid,
            error_shape,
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
        text.push_str("\nReturn only a JSON object with keys first, middle, last and the three Reference values.");
        let response = series
            .send(
                target,
                Operation::Generate,
                &target.generate(&text, SHORT_OUTPUT),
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
        if let Some(values) = target
            .text(body)
            .and_then(|answer| serde_json::from_str::<Value>(answer.trim()).ok())
        {
            if values.as_object().is_some_and(|object| object.len() == 3) {
                readable += 1;
                for (index, name) in ["first", "middle", "last"].iter().enumerate() {
                    if values.get(*name).and_then(Value::as_str) == Some(expected[index].as_str()) {
                        hits[index] += 1;
                    }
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
