//! Wire formats stop here. Neither endpoint can issue native tool calls.
use super::{ContextBounds, Error, Request, Usage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    #[default]
    Ollama,
    ChatCompletions,
}

impl Protocol {
    pub fn is_ollama(&self) -> bool {
        *self == Self::Ollama
    }

    pub(crate) fn inventory(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Ollama => ("/api/tags", "models", "name"),
            Self::ChatCompletions => ("/v1/models", "data", "id"),
        }
    }

    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Ollama => "/api/generate",
            Self::ChatCompletions => "/v1/chat/completions",
        }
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
            Self::ChatCompletions => {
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
                    body["response_format"] = json!({
                        "type":"json_schema","json_schema":{"name":"decision","schema":schema}
                    });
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

#[derive(Deserialize)]
struct Counts {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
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
}

impl Decoder {
    pub(super) fn push(&mut self, protocol: Protocol, byte: u8) -> Result<Option<Event>, Error> {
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
                    };
                    Some(Event::End {
                        text: row.response,
                        limited: matches!(
                            row.done_reason.ok_or(Error::InvalidStream)?,
                            Finish::Length
                        ),
                        usage,
                    })
                } else if row.done_reason.is_none() {
                    Some(Event::Text(row.response))
                } else {
                    return Err(Error::InvalidStream);
                }
            }
            Protocol::ChatCompletions => {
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
