//! Bounded native protocol requests. Raw payloads stay inside the verifier.
use super::ProbeUsage;
use crate::http::{auth_headers, is_json, read_body};
use crate::{ApiProtocol, AuthMode, CancellationToken, Result, VerifierError};
use http_transport::{AddressPolicy, PinnedClients};
use reqwest::header::{HeaderMap, CONTENT_TYPE};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use url::Url;

const BODY_LIMIT: usize = 512 * 1024;
const REQUEST_LIMIT: usize = 512 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(25);
const LARGE_CALL_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const TOOL_NAME: &str = "record_marker";

fn request_timeout(bytes: usize) -> Duration {
    // Cache and context requests carry at least 32,000 ASCII characters.
    // Allow the initial prefill to complete without retrying a billable request.
    if bytes >= 32_000 {
        LARGE_CALL_TIMEOUT
    } else {
        CALL_TIMEOUT
    }
}

pub(super) struct Adapter<'a> {
    pub protocol: ApiProtocol,
    pub auth: AuthMode,
    pub base: &'a Url,
    pub model: &'a str,
    pub key: &'a str,
    pub pool: &'a PinnedClients,
    pub cancel: &'a CancellationToken,
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Generate,
    CountTokens,
}

pub(super) struct Reply {
    pub status: u16,
    pub latency_ms: u32,
    pub body: Option<Value>,
}

impl Reply {
    pub(super) fn object(&self) -> Option<&Value> {
        self.body
            .as_ref()
            .filter(|body| self.status == 200 && body.is_object() && !has_error(body))
    }
}

fn has_error(body: &Value) -> bool {
    crate::reports_failure(body)
        || body.get("error").is_some_and(|e| !e.is_null())
        || body.get("type").and_then(Value::as_str) == Some("error")
}

impl Adapter<'_> {
    fn headers(&self) -> Result<HeaderMap> {
        if self.key.trim().is_empty() || self.key.len() > 8192 {
            return Err(VerifierError::EmptyApiKey);
        }
        auth_headers(self.protocol, self.key, self.auth)
            .map_err(|_| VerifierError::InvalidPlan("鉴权信息包含无效字符"))
    }

    pub(super) fn validate(&self) -> Result<()> {
        self.headers()?;
        self.endpoint(Operation::Generate)?;
        Ok(())
    }

    pub(super) fn counted(&self, body: &Value) -> Option<u32> {
        let field = if self.protocol == ApiProtocol::Gemini {
            "totalTokens"
        } else {
            "input_tokens"
        };
        let count = u32::try_from(body.get(field)?.as_u64()?).ok()?;
        (self.key.parse::<u32>().ok() != Some(count)).then_some(count)
    }

    pub(super) fn endpoint(&self, operation: Operation) -> Result<Url> {
        use ApiProtocol::*;
        use Operation::*;
        let suffix = match (self.protocol, operation) {
            (OpenAi, Generate) => "responses".into(),
            (OpenAi, CountTokens) => "responses/input_tokens".into(),
            (Anthropic, Generate) => "v1/messages".into(),
            (Anthropic, CountTokens) => "v1/messages/count_tokens".into(),
            (Gemini, action) => {
                let model = super::plan::gemini_model_id(self.model)?;
                let verb = match action {
                    Generate => "generateContent",
                    CountTokens => "countTokens",
                };
                format!("models/{model}:{verb}")
            }
        };
        Url::parse(&format!(
            "{}/{suffix}",
            self.base.as_str().trim_end_matches('/')
        ))
        .map_err(|_| VerifierError::InvalidPlan("核验地址无效"))
    }

    pub(super) fn generate(&self, prompt: &str, out: u32) -> Value {
        match self.protocol {
            ApiProtocol::OpenAi => json!({
                "model":self.model,"input":prompt,"max_output_tokens":out,"store":false
            }),
            ApiProtocol::Anthropic => json!({
                "model":self.model,"max_tokens":out,"messages":[{"role":"user","content":prompt}]
            }),
            ApiProtocol::Gemini => json!({
                "contents":[{"role":"user","parts":[{"text":prompt}]}],
                "generationConfig":{"maxOutputTokens":out}
            }),
        }
    }

    pub(super) fn cache_body(&self, prefix: &str, prompt: &str, out: u32) -> Value {
        let mut body = self.generate(prompt, out);
        match self.protocol {
            ApiProtocol::OpenAi => body["input"] = json!(format!("{prefix}\n{prompt}")),
            ApiProtocol::Anthropic => {
                body["system"] =
                    json!([{"type":"text","text":prefix,"cache_control":{"type":"ephemeral"}}]);
            }
            ApiProtocol::Gemini => {
                body["systemInstruction"] = json!({"parts":[{"text":prefix}]});
            }
        }
        body
    }

    // Keep the count request and the short Responses generation on the
    // same explicit message format, including the content part type.
    fn responses_input(prompt: &str) -> Value {
        json!([{"role":"user","content":[{"type":"input_text","text":prompt}]}])
    }

    pub(super) fn count_body(&self, prompt: &str) -> Value {
        match self.protocol {
            ApiProtocol::OpenAi => {
                json!({"model":self.model,"input":Self::responses_input(prompt)})
            }
            ApiProtocol::Anthropic => {
                json!({"model":self.model,"messages":[{"role":"user","content":prompt}]})
            }
            ApiProtocol::Gemini => json!({"contents":[{"role":"user","parts":[{"text":prompt}]}]}),
        }
    }

    pub(super) fn metered_generation(&self, prompt: &str, out: u32) -> Value {
        if self.protocol == ApiProtocol::OpenAi {
            let mut body = self.count_body(prompt);
            body["max_output_tokens"] = json!(out);
            body["store"] = json!(false);
            body
        } else {
            self.generate(prompt, out / 2)
        }
    }

    pub(super) fn tool_body(&self, marker: &str, out: u32) -> Value {
        let prompt = format!("Call record_marker with marker {marker}.");
        let mut body = self.generate(&prompt, out);
        let schema = json!({
            "type":"object","properties":{"marker":{"type":"string"}},"required":["marker"],
            "additionalProperties":false
        });
        match self.protocol {
            ApiProtocol::OpenAi => {
                body["input"] = Self::responses_input(&prompt);
                body["tools"] =
                    json!([{"type":"function","name":TOOL_NAME,"parameters":schema,"strict":true}]);
                // Only one tool is registered. Require it without relying on
                // support for the named-tool variant of tool_choice.
                body["tool_choice"] = json!("required");
                body["parallel_tool_calls"] = json!(false);
            }
            ApiProtocol::Anthropic => {
                body["tools"] = json!([{"name":TOOL_NAME,"input_schema":schema,"strict":true}]);
                body["tool_choice"] =
                    json!({"type":"tool","name":TOOL_NAME,"disable_parallel_tool_use":true});
            }
            ApiProtocol::Gemini => {
                // Gemini's function declaration dialect does not take this JSON Schema keyword.
                let mut schema = schema;
                schema
                    .as_object_mut()
                    .expect("object schema")
                    .remove("additionalProperties");
                body["tools"] =
                    json!([{"functionDeclarations":[{"name":TOOL_NAME,"parameters":schema}]}]);
                body["toolConfig"] = json!({"functionCallingConfig":{"mode":"ANY","allowedFunctionNames":[TOOL_NAME]}});
            }
        }
        body
    }

    pub(super) async fn call(&self, endpoint: &Url, payload: &Value) -> Result<Reply> {
        let headers = self.headers()?;
        let bytes = serde_json::to_vec(payload)
            .map_err(|_| VerifierError::InvalidPlan("核验请求编码失败"))?;
        if bytes.len() > REQUEST_LIMIT {
            return Err(VerifierError::InvalidPlan("核验请求超过允许大小"));
        }
        let timeout = request_timeout(bytes.len());
        let call = async {
            let started = Instant::now();
            let response = self
                .pool
                .post_json(
                    AddressPolicy::PublicHttpsOrLocalService,
                    endpoint,
                    headers,
                    bytes,
                    timeout,
                )
                .await?;
            let status = response.status().as_u16();
            let body = if response.headers().get(CONTENT_TYPE).is_some_and(is_json) {
                read_body(response, BODY_LIMIT)
                    .await
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            } else {
                None
            };
            let latency_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            Ok(Reply {
                status,
                latency_ms,
                body,
            })
        };
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(VerifierError::Cancelled),
            result = tokio::time::timeout(timeout, call) => result.map_err(|_| VerifierError::TimedOut)?,
        }
    }

    pub(super) fn text(&self, response: &Value) -> Option<String> {
        let text: String = match self.protocol {
            ApiProtocol::Anthropic => {
                // Some compatible gateways omit the reason. An explicit partial
                // turn, refusal or tool request is never a completed text sample.
                if let Some(reason) = response.get("stop_reason") {
                    if !matches!(reason.as_str(), Some("end_turn" | "stop_sequence")) {
                        return None;
                    }
                }
                response["content"]
                    .as_array()?
                    .iter()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .collect()
            }
            ApiProtocol::OpenAi if response["status"] == "completed" => response["output"]
                .as_array()?
                .iter()
                .filter(|message| message["type"] == "message" && message["role"] == "assistant")
                .filter_map(|message| message["content"].as_array())
                .flatten()
                .filter(|block| block["type"] == "output_text")
                .filter_map(|block| block["text"].as_str())
                .collect(),
            ApiProtocol::Gemini if response["candidates"][0]["finishReason"] == "STOP" => response
                ["candidates"][0]["content"]["parts"]
                .as_array()?
                .iter()
                .filter(|part| part["thought"] != true)
                .filter_map(|part| part["text"].as_str())
                .collect(),
            _ => return None,
        };
        (!text.trim().is_empty()).then_some(text)
    }

    // A compatible endpoint may omit completion fields. An explicit partial
    // result is inconclusive, even if its arguments already parse correctly.
    pub(super) fn tool_result(&self, response: &Value, marker: &str) -> Option<bool> {
        let unfinished = |item: &Value| item.get("status").is_some_and(|s| s != "completed");
        let fields = match self.protocol {
            ApiProtocol::OpenAi => {
                let call = response["output"].as_array().and_then(|items| {
                    exactly_one(items.iter().filter(|item| item["type"] == "function_call"))
                });
                if unfinished(response)
                    || !response["incomplete_details"].is_null()
                    || call.is_some_and(unfinished)
                {
                    return None;
                }
                call.filter(|call| call["name"] == TOOL_NAME)
                    .and_then(|call| {
                        serde_json::from_str::<Value>(call["arguments"].as_str()?).ok()
                    })
            }
            ApiProtocol::Anthropic => {
                if response.get("stop_reason").is_some_and(|s| s != "tool_use") {
                    return None;
                }
                response["content"]
                    .as_array()
                    .and_then(|items| {
                        exactly_one(items.iter().filter(|item| item["type"] == "tool_use"))
                    })
                    .filter(|call| call["name"] == TOOL_NAME)
                    .map(|call| call["input"].clone())
            }
            ApiProtocol::Gemini => {
                let candidate = &response["candidates"][0];
                if candidate.get("finishReason").is_some_and(|s| s != "STOP") {
                    return None;
                }
                candidate["content"]["parts"]
                    .as_array()
                    .and_then(|parts| {
                        exactly_one(parts.iter().filter_map(|part| part.get("functionCall")))
                    })
                    .filter(|call| call["name"] == TOOL_NAME)
                    .map(|call| call["args"].clone())
            }
        };
        Some(
            fields
                .as_ref()
                .and_then(Value::as_object)
                .is_some_and(|fields| {
                    fields.len() == 1 && fields.get("marker").is_some_and(|value| value == marker)
                }),
        )
    }

    pub(super) fn usage(&self, response: &Value) -> Option<ProbeUsage> {
        let (input, write, read, output) = match self.protocol {
            ApiProtocol::Anthropic => {
                let usage = response.get("usage")?.as_object()?;
                let write = optional_count(usage.get("cache_creation_input_tokens"))?;
                let read = optional_count(usage.get("cache_read_input_tokens"))?;
                let total = usage
                    .get("input_tokens")?
                    .as_u64()?
                    .checked_add(write.unwrap_or(0))?
                    .checked_add(read.unwrap_or(0))?;
                (
                    total,
                    write,
                    read,
                    optional_count(usage.get("output_tokens"))?,
                )
            }
            ApiProtocol::OpenAi => {
                let usage = response.get("usage")?.as_object()?;
                let read = optional_count(
                    usage
                        .get("input_tokens_details")
                        .and_then(|details| details.get("cached_tokens")),
                )?;
                (
                    usage.get("input_tokens")?.as_u64()?,
                    None,
                    read,
                    optional_count(usage.get("output_tokens"))?,
                )
            }
            ApiProtocol::Gemini => {
                let usage = response.get("usageMetadata")?.as_object()?;
                (
                    usage.get("promptTokenCount")?.as_u64()?,
                    None,
                    optional_count(usage.get("cachedContentTokenCount"))?,
                    optional_count(usage.get("candidatesTokenCount"))?,
                )
            }
        };
        if read.is_some_and(|count| count > input) || write.is_some_and(|count| count > input) {
            return None;
        }
        if let Ok(numeric_key) = self.key.parse::<u64>() {
            if [Some(input), write, read, output].contains(&Some(numeric_key)) {
                return None;
            }
        }
        Some(ProbeUsage {
            input_tokens: input.try_into().ok()?,
            output_tokens: output.and_then(|count| count.try_into().ok()),
            cache_write_tokens: write.and_then(|count| count.try_into().ok()),
            cache_read_tokens: read.and_then(|count| count.try_into().ok()),
        })
    }
}

fn exactly_one<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let only = items.next()?;
    items.next().is_none().then_some(only)
}

fn optional_count(value: Option<&Value>) -> Option<Option<u64>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(value) => value.as_u64().map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_inputs_get_a_bounded_prefill_window() {
        assert_eq!(request_timeout(512), Duration::from_secs(25));
        for bytes in [32_000, 32_768, 128_000, 210_000, REQUEST_LIMIT] {
            assert_eq!(request_timeout(bytes), Duration::from_secs(60));
        }
    }
}
