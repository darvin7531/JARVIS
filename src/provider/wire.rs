//! Native calls become proposals; only the agent can ask the broker to execute one.
use super::{ContextBounds, Error, Request, Usage};
use jarvis::tool_policy::{validate_tool, ToolRequest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const FUNCTION: &str = "request_tool";

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    #[default]
    Ollama,
    ChatCompletions,
    ChatTools,
}

impl Protocol {
    pub fn is_ollama(&self) -> bool {
        *self == Self::Ollama
    }

    pub(crate) fn inventory(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Ollama => ("/api/tags", "models", "name"),
            Self::ChatCompletions | Self::ChatTools => ("/v1/models", "data", "id"),
        }
    }

    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Ollama => "/api/generate",
            Self::ChatCompletions | Self::ChatTools => "/v1/chat/completions",
        }
    }

    pub(crate) fn native_tools(self, schema: &Value) -> Option<Value> {
        let decision = &schema["oneOf"][0]["properties"];
        let request = &decision["request"];
        if self != Self::ChatTools || decision["kind"]["const"] != "tool" || !request.is_object() {
            return None;
        }
        Some(json!([{"type":"function","function":{
            "name":FUNCTION,"parameters":request,
            "description":"Use this function for a tool decision. Reply in JSON for a claim or continue."
        }}]))
    }

    pub(super) fn payload(
        self,
        r: &Request<'_>,
        bounds: Option<&ContextBounds>,
        schema: Option<&Value>,
        system: Option<&str>,
    ) -> Value {
        let mut body = json!({"model":r.model,"stream":true});
        match self {
            Self::Ollama => {
                body["prompt"] = r.prompt.into();
                body["truncate"] = false.into();
                body["shift"] = false.into();
                body["options"] = json!({"num_predict":r.max_tokens});
                if let Some(bounds) = bounds {
                    body["options"]["num_ctx"] = bounds.window.into();
                }
                if let Some(system) = system {
                    body["system"] = system.into();
                }
                if let Some(schema) = schema {
                    body["format"] = schema.clone();
                }
            }
            Self::ChatCompletions | Self::ChatTools => {
                let mut messages = Vec::new();
                if let Some(system) = system {
                    messages.push(json!({"role":"system","content":system}));
                }
                messages.push(json!({"role":"user","content":r.prompt}));
                body["messages"] = messages.into();
                body["max_tokens"] = r.max_tokens.into();
                body["stream_options"] = json!({"include_usage":true});
                if let Some(schema) = schema {
                    // The compatibility endpoint otherwise overrides model sampling with temperature 1.
                    body["temperature"] = 0.into();
                    if let Some(tools) = self.native_tools(schema) {
                        body["tools"] = tools;
                        body["parallel_tool_calls"] = false.into();
                    } else {
                        body["response_format"] = json!({
                            "type":"json_schema","json_schema":{"name":"decision","schema":schema}
                        });
                    }
                }
            }
        }
        body
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Finish {
    Stop,
    Length,
    ToolCalls,
}

#[derive(Deserialize)]
struct Generate {
    response: String,
    done: bool,
    done_reason: Option<Finish>,
    prompt_eval_count: Option<u64>,
    eval_count: Option<u64>,
    error: Option<Value>,
}

#[derive(Deserialize)]
struct Chunk {
    choices: Vec<Choice>,
    usage: Option<Counts>,
    error: Option<Value>,
}

// Serde also accepts positional arrays for structs. Keep the legacy metadata policy separate.
fn check_shape(data: &str) -> Result<(), Error> {
    fn only(object: &Value, fields: &[&str]) -> bool {
        object
            .as_object()
            .is_some_and(|map| map.keys().all(|key| fields.contains(&key.as_str())))
    }
    let raw: Value = serde_json::from_str(data).map_err(|_| Error::InvalidStream)?;
    let item = &raw["choices"][0];
    let delta = &item["delta"];
    let metadata = [
        "id",
        "object",
        "created",
        "model",
        "system_fingerprint",
        "service_tier",
        "choices",
        "usage",
        "error",
    ];
    let counts = [
        "prompt_tokens",
        "completion_tokens",
        "total_tokens",
        "prompt_tokens_details",
        "completion_tokens_details",
    ];
    if !only(&raw, &metadata) || (!raw["usage"].is_null() && !only(&raw["usage"], &counts)) {
        return Err(Error::InvalidStream);
    }
    if item.is_null() {
        return Ok(());
    }
    if !only(item, &["index", "delta", "finish_reason", "logprobs"])
        || !delta.is_object()
        || (!item["finish_reason"].is_null() && !item["finish_reason"].is_string())
        || (delta.get("tool_calls").is_some() && !delta["tool_calls"][0]["function"].is_object())
    {
        return Err(Error::InvalidStream);
    }
    Ok(())
}

#[derive(Deserialize)]
struct Counts {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
    prompt_tokens_details: Option<PromptDetails>,
    completion_tokens_details: Option<CompletionDetails>,
}

#[derive(Deserialize)]
struct PromptDetails {
    cached_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct CompletionDetails {
    reasoning_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct Choice {
    index: u32,
    delta: Delta,
    finish_reason: Option<Finish>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    role: Option<String>,
    content: Option<String>,
    #[serde(default, deserialize_with = "single_call")]
    tool_calls: Option<Call>,
}

// Absence is fine; null, empty lists and parallel calls are not.
fn single_call<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Call>, D::Error> {
    let [call] = <[Call; 1]>::deserialize(d)?;
    Ok(Some(call))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    index: u32,
    id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    function: Function,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Function {
    name: Option<String>,
    #[serde(default)]
    arguments: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum PlainDecision {
    Claim {
        #[serde(rename = "value")]
        _value: String,
    },
    Continue {},
}

fn proposal(raw: &str) -> Result<String, Error> {
    // ToolRequest uses Value for arguments, which alone would collapse duplicate text keys.
    #[derive(Deserialize)]
    struct Parameters {
        #[serde(rename = "data_class")]
        _data_class: String,
        arguments: Text,
    }
    #[derive(Deserialize)]
    struct Text {
        text: String,
    }
    let request: ToolRequest = serde_json::from_str(raw).map_err(|_| Error::InvalidStream)?;
    let fields: Parameters = serde_json::from_str(raw).map_err(|_| Error::InvalidStream)?;
    if !raw.trim_start().starts_with('{')
        || request.arguments != json!({"text":fields.arguments.text})
    {
        return Err(Error::InvalidStream);
    }
    validate_tool(&request.tool, &request.arguments).map_err(|_| Error::InvalidStream)?;
    Ok(format!(r#"{{"kind":"tool","request":{raw}}}"#))
}

#[derive(Default)]
struct Decision {
    call: bool,
    buffer: String,
    limit: usize,
}

impl Decision {
    fn push(
        &mut self,
        delta: Delta,
        finish: Option<Finish>,
    ) -> Result<Option<(String, Finish)>, Error> {
        let text = delta.content.unwrap_or_default();
        let fragment = if let Some(call) = delta.tool_calls {
            if !text.is_empty() || call.index != 0 {
                return Err(Error::InvalidStream);
            }
            if self.call {
                if call.id.is_some()
                    || call.kind.is_some()
                    || call.function.name.is_some()
                    || call.function.arguments.is_empty()
                {
                    return Err(Error::InvalidStream);
                }
            } else if !self.buffer.is_empty()
                || call.id.as_deref().is_none_or(|id| id.trim().is_empty())
                || call.kind.as_deref() != Some("function")
                || call.function.name.as_deref() != Some(FUNCTION)
            {
                return Err(Error::InvalidStream);
            }
            self.call = true;
            call.function.arguments
        } else {
            if self.call && !text.is_empty() {
                return Err(Error::InvalidStream);
            }
            text
        };
        if fragment.len() > self.limit - self.buffer.len() {
            // A terminal overrun can still settle the provider's actual usage.
            return if finish.is_some() {
                Ok(Some((String::new(), Finish::Length)))
            } else {
                Err(Error::Budget)
            };
        }
        self.buffer.push_str(&fragment);
        let Some(finish) = finish else {
            return Ok(None);
        };
        let output = match finish {
            Finish::Length => String::new(),
            Finish::ToolCalls if self.call => proposal(&self.buffer)?,
            Finish::Stop if !self.call => {
                serde_json::from_str::<PlainDecision>(&self.buffer)
                    .map_err(|_| Error::InvalidStream)?;
                std::mem::take(&mut self.buffer)
            }
            _ => return Err(Error::InvalidStream),
        };
        Ok(Some((output, finish)))
    }
}

pub(super) enum Event {
    Text(String),
    End {
        text: String,
        usage: Usage,
        limited: bool,
    },
}

#[derive(Default)]
pub(super) struct Decoder {
    frame: Vec<u8>,
    finish: Option<(String, Finish)>,
    usage: Option<Usage>,
    decision: Option<Decision>,
    stream_bytes: usize,
}

impl Decoder {
    pub(super) fn new(payload: &Value, limit: usize) -> Self {
        Self {
            decision: payload.get("tools").map(|_| Decision {
                limit,
                ..Decision::default()
            }),
            ..Self::default()
        }
    }

    pub(super) fn push(&mut self, protocol: Protocol, byte: u8) -> Result<Option<Event>, Error> {
        if protocol == Protocol::ChatTools {
            self.stream_bytes += 1;
            if self.stream_bytes > 8 * 1024 * 1024 {
                return Err(Error::Budget);
            }
        }
        self.frame.push(byte);
        if self.frame.len() > 1024 * 1024 + 1 {
            return Err(Error::Budget);
        }
        if byte != b'\n' {
            return Ok(None);
        }
        let event = match protocol {
            Protocol::Ollama => {
                let row: Generate =
                    serde_json::from_slice(&self.frame).map_err(|_| Error::InvalidStream)?;
                if row.error.is_some() {
                    return Err(Error::InvalidStream);
                }
                if row.done {
                    let usage = Usage {
                        input_tokens: row.prompt_eval_count.ok_or(Error::InvalidStream)?,
                        output_tokens: row.eval_count.ok_or(Error::InvalidStream)?,
                        cache_tokens: None,
                        reasoning_tokens: None,
                    };
                    Some(Event::End {
                        text: row.response,
                        limited: match row.done_reason {
                            Some(Finish::Stop) => false,
                            Some(Finish::Length) => true,
                            _ => return Err(Error::InvalidStream),
                        },
                        usage,
                    })
                } else if row.done_reason.is_none() {
                    Some(Event::Text(row.response))
                } else {
                    return Err(Error::InvalidStream);
                }
            }
            Protocol::ChatCompletions | Protocol::ChatTools => {
                if !self.frame.ends_with(b"\n\n") && !self.frame.ends_with(b"\r\n\r\n") {
                    return Ok(None);
                }
                self.chat_chunk()?
            }
        };
        self.frame.clear();
        Ok(event)
    }

    fn chat_chunk(&mut self) -> Result<Option<Event>, Error> {
        let frame = std::str::from_utf8(&self.frame).map_err(|_| Error::InvalidStream)?;
        let mut data = None;
        for line in frame
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with(':'))
        {
            let value = line.strip_prefix("data:").ok_or(Error::InvalidStream)?;
            if data.replace(value.trim()).is_some() {
                return Err(Error::InvalidStream);
            }
        }
        let Some(data) = data else {
            return Ok(None);
        };
        if data == "[DONE]" {
            let (text, finish) = self.finish.take().ok_or(Error::InvalidStream)?;
            return Ok(Some(Event::End {
                text,
                usage: self.usage.take().ok_or(Error::InvalidStream)?,
                limited: matches!(finish, Finish::Length),
            }));
        }
        let mut chunk: Chunk = serde_json::from_str(data).map_err(|_| Error::InvalidStream)?;
        if chunk.error.is_some() || self.usage.is_some() {
            return Err(Error::InvalidStream);
        }
        if self.decision.is_some() {
            check_shape(data)?;
        }
        if let Some(counts) = chunk.usage {
            if self.finish.is_none()
                || !chunk.choices.is_empty()
                || counts.prompt_tokens.checked_add(counts.completion_tokens)
                    != Some(counts.total_tokens)
            {
                return Err(Error::InvalidStream);
            }
            self.usage = Some(Usage {
                input_tokens: counts.prompt_tokens,
                output_tokens: counts.completion_tokens,
                // Subcounts do not reduce the workspace charge or extend the window.
                cache_tokens: counts
                    .prompt_tokens_details
                    .and_then(|d| d.cached_tokens)
                    .filter(|n| *n <= counts.prompt_tokens),
                reasoning_tokens: counts
                    .completion_tokens_details
                    .and_then(|d| d.reasoning_tokens)
                    .filter(|n| *n <= counts.completion_tokens),
            });
            return Ok(None);
        }
        if self.finish.is_some() || chunk.choices.len() != 1 {
            return Err(Error::InvalidStream);
        }
        let choice = chunk.choices.pop().ok_or(Error::InvalidStream)?;
        if choice.index != 0 || !matches!(choice.delta.role.as_deref(), None | Some("assistant")) {
            return Err(Error::InvalidStream);
        }
        if let Some(decision) = &mut self.decision {
            self.finish = decision.push(choice.delta, choice.finish_reason)?;
            return Ok(None);
        }
        if choice.delta.tool_calls.is_some()
            || matches!(choice.finish_reason, Some(Finish::ToolCalls))
        {
            return Err(Error::InvalidStream);
        }
        let text = choice.delta.content.unwrap_or_default();
        if let Some(finish) = choice.finish_reason {
            self.finish = Some((text, finish));
            Ok(None)
        } else {
            Ok(Some(Event::Text(text)))
        }
    }

    pub(super) fn unfinished(&self) -> bool {
        !self.frame.is_empty()
    }
}
