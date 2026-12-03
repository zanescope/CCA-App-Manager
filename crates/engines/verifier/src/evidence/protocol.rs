//! Bounded native protocol requests. Raw payloads stay inside the verifier.
use super::ProbeUsage;
use crate::{ApiProtocol, CancellationToken, Result, VerifierError};
use http_transport::{AddressPolicy, PinnedClients, TransportError};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use url::Url;

const BODY_LIMIT: usize = 512 * 1024;
const REQUEST_LIMIT: usize = 512 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(25);
pub(super) const TOOL_NAME: &str = "record_marker";

pub(super) struct Adapter<'a> {
    pub protocol: ApiProtocol,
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
    body.get("error").is_some_and(|e| !e.is_null())
        || body.get("type").and_then(Value::as_str) == Some("error")
}

fn auth(protocol: ApiProtocol, key: &str) -> Result<HeaderMap> {
    if key.trim().is_empty() || key.len() > 8192 {
        return Err(VerifierError::EmptyApiKey);
    }
    let mut headers = HeaderMap::new();
    let invalid = |_| VerifierError::InvalidPlan("鉴权信息包含无效字符");
    let mut value = HeaderValue::from_str(key).map_err(invalid)?;
    match protocol {
        ApiProtocol::OpenAi => {
            let bearer = privacy_redact::SecretString::new(format!("Bearer {key}"));
            value = HeaderValue::from_str(bearer.expose_secret()).map_err(invalid)?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        ApiProtocol::Anthropic => {
            value.set_sensitive(true);
            headers.insert("x-api-key", value);
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        }
        ApiProtocol::Gemini => {
            value.set_sensitive(true);
            headers.insert("x-goog-api-key", value);
        }
    }
    Ok(headers)
}

impl Adapter<'_> {
    pub(super) fn validate(&self) -> Result<()> {
        auth(self.protocol, self.key)?;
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
                let model = self.model.strip_prefix("models/").unwrap_or(self.model);
                if model.contains(['/', ':']) {
                    return Err(VerifierError::InvalidPlan("Gemini 模型标识无效"));
                }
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

    pub(super) fn count_body(&self, prompt: &str) -> Value {
        match self.protocol {
            ApiProtocol::OpenAi => json!({"model":self.model,"input":prompt}),
            ApiProtocol::Anthropic => {
                json!({"model":self.model,"messages":[{"role":"user","content":prompt}]})
            }
            ApiProtocol::Gemini => json!({"contents":[{"role":"user","parts":[{"text":prompt}]}]}),
        }
    }

    pub(super) fn tool_body(&self, marker: &str, out: u32) -> Value {
        let mut body = self.generate(&format!("Call record_marker with marker {marker}."), out);
        let schema = json!({
            "type":"object","properties":{"marker":{"type":"string"}},"required":["marker"],
            "additionalProperties":false
        });
        match self.protocol {
            ApiProtocol::OpenAi => {
                body["tools"] =
                    json!([{"type":"function","name":TOOL_NAME,"parameters":schema,"strict":true}]);
                body["tool_choice"] = json!({"type":"function","name":TOOL_NAME});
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
        let headers = auth(self.protocol, self.key)?;
        let bytes = serde_json::to_vec(payload)
            .map_err(|_| VerifierError::InvalidPlan("核验请求编码失败"))?;
        if bytes.len() > REQUEST_LIMIT {
            return Err(VerifierError::InvalidPlan("核验请求超过允许大小"));
        }
        let call = async {
            let started = Instant::now();
            let mut response = self
                .pool
                .post_json(
                    AddressPolicy::PublicHttpsOrLocalService,
                    endpoint,
                    headers,
                    bytes,
                    CALL_TIMEOUT,
                )
                .await
                .map_err(|error| match error {
                    TransportError::Policy(reason) => VerifierError::InvalidUrl(reason.into()),
                    TransportError::Dns => VerifierError::Dns,
                    TransportError::Http(error) => VerifierError::Http(error),
                })?;
            let status = response.status().as_u16();
            let json_mime = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .map(|raw| {
                    raw.split(';')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_ascii_lowercase()
                })
                .is_some_and(|mime| {
                    mime == "application/json"
                        || (mime.starts_with("application/") && mime.ends_with("+json"))
                });
            let mut reply = Reply {
                status,
                latency_ms: 0,
                body: None,
            };
            if json_mime
                && response
                    .content_length()
                    .is_none_or(|length| length <= BODY_LIMIT as u64)
            {
                let mut bytes = Vec::new();
                loop {
                    match response.chunk().await {
                        Ok(Some(chunk)) if chunk.len() <= BODY_LIMIT - bytes.len() => {
                            bytes.extend(&chunk)
                        }
                        Ok(None) => {
                            reply.body = serde_json::from_slice(&bytes).ok();
                            break;
                        }
                        _ => break,
                    }
                }
            }
            reply.latency_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            Ok(reply)
        };
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(VerifierError::Cancelled),
            result = tokio::time::timeout(CALL_TIMEOUT, call) => result.map_err(|_| VerifierError::TimedOut)?,
        }
    }

    pub(super) fn text(&self, response: &Value) -> Option<String> {
        let text: String = match self.protocol {
            ApiProtocol::Anthropic => response["content"]
                .as_array()?
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect(),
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

    pub(super) fn tool_result(&self, response: &Value, marker: &str) -> bool {
        let fields = match self.protocol {
            ApiProtocol::OpenAi => response["output"]
                .as_array()
                .and_then(|items| {
                    exactly_one(items.iter().filter(|item| item["type"] == "function_call"))
                })
                .filter(|call| call["name"] == TOOL_NAME)
                .and_then(|call| serde_json::from_str::<Value>(call["arguments"].as_str()?).ok()),
            ApiProtocol::Anthropic => response["content"]
                .as_array()
                .and_then(|items| {
                    exactly_one(items.iter().filter(|item| item["type"] == "tool_use"))
                })
                .filter(|call| call["name"] == TOOL_NAME)
                .map(|call| call["input"].clone()),
            ApiProtocol::Gemini => response["candidates"][0]["content"]["parts"]
                .as_array()
                .and_then(|parts| {
                    exactly_one(parts.iter().filter_map(|part| part.get("functionCall")))
                })
                .filter(|call| call["name"] == TOOL_NAME)
                .map(|call| call["args"].clone()),
        };
        fields
            .as_ref()
            .and_then(Value::as_object)
            .is_some_and(|fields| {
                fields.len() == 1 && fields.get("marker").is_some_and(|value| value == marker)
            })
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
