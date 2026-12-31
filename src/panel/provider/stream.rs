use super::{tools::Call, Result, FAILED};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

fn matches_model(requested: &str, returned: &str) -> bool {
    let Some(suffix) = returned.strip_prefix(requested) else {
        return false;
    };
    if suffix.is_empty() {
        return true;
    }
    // Providers can resolve an alias to a dated model snapshot.
    match suffix.as_bytes() {
        [b'-', y @ ..] if y.len() == 8 => y.iter().all(u8::is_ascii_digit),
        bytes if bytes.len() == 11 => bytes.iter().enumerate().all(|(i, b)| match i {
            0 | 5 | 8 => *b == b'-',
            _ => b.is_ascii_digit(),
        }),
        _ => false,
    }
}

enum Block {
    Text,
    Tool,
}

pub(super) struct Decoder<'a> {
    model: &'a str,
    anthropic: bool,
    input: Option<u64>,
    output: Option<u64>,
    complete: Option<bool>,
    done: bool,
    index: u64,
    block: Option<Block>,
    allow_tools: bool,
    call: Option<Call>,
    invalid_call: bool,
}

impl<'a> Decoder<'a> {
    pub(super) fn new(model: &'a str, anthropic: bool, allow_tools: bool) -> Self {
        Self {
            model,
            anthropic,
            input: None,
            output: None,
            complete: None,
            done: false,
            index: 0,
            block: None,
            allow_tools,
            call: None,
            invalid_call: false,
        }
    }

    pub(super) fn event<'b>(&mut self, value: &'b Value) -> Result<&'b str> {
        if self.done || !value["error"].is_null() {
            return Err(FAILED);
        }
        if self.anthropic {
            return self.message(value);
        }
        if self.output.is_some() {
            return Err(FAILED);
        }
        if value
            .get("model")
            .is_some_and(|id| id.as_str().is_none_or(|s| !matches_model(self.model, s)))
        {
            return Err(FAILED);
        }
        let choices = value["choices"].as_array().ok_or(FAILED)?;
        let usage = &value["usage"];
        if !usage.is_null() {
            let input = usage["prompt_tokens"].as_u64().ok_or(FAILED)?;
            let output = usage["completion_tokens"].as_u64().ok_or(FAILED)?;
            let total = input.checked_add(output).ok_or(FAILED)?;
            let terminal = matches!(choices, [choice] if !choice["finish_reason"].is_null());
            if !(terminal || choices.is_empty() && self.complete.is_some())
                || usage["total_tokens"] != total
            {
                return Err(FAILED);
            }
            self.input = Some(input);
            self.output = Some(output);
            if choices.is_empty() {
                return Ok("");
            }
        }
        let [choice] = choices.as_slice() else {
            return Err(FAILED);
        };
        let delta = &choice["delta"];
        if self.complete.is_some()
            || choice["index"] != 0
            || !delta.is_object()
            || !delta["function_call"].is_null()
            || !delta["refusal"].is_null()
            || (!delta["role"].is_null() && delta["role"] != "assistant")
        {
            return Err(FAILED);
        }
        if !delta["tool_calls"].is_null() {
            if !self.allow_tools {
                return Err(FAILED);
            }
            // A rejected proposal must not discard a later valid usage frame.
            self.invalid_call |= Call::openai(&mut self.call, &delta["tool_calls"]).is_err();
        }
        self.complete = match &choice["finish_reason"] {
            Value::Null => None,
            reason if reason == "stop" => Some(self.call.is_none()),
            reason if reason == "tool_calls" && self.allow_tools => Some(self.call.is_some()),
            reason if reason == "length" || reason == "content_filter" => Some(false),
            _ => return Err(FAILED),
        };
        match &delta["content"] {
            Value::Null => Ok(""),
            Value::String(s) => Ok(s),
            _ => Err(FAILED),
        }
    }

    fn message<'b>(&mut self, value: &'b Value) -> Result<&'b str> {
        let kind = value["type"].as_str().ok_or(FAILED)?;
        let delta = &value["delta"];
        let ready = self.input.is_some() && self.complete.is_none();
        let current = ready && value["index"] == self.index;
        match kind {
            "ping" => (),
            "message_start" if self.input.is_none() => {
                let m = &value["message"];
                if m["role"] != "assistant"
                    || !matches_model(self.model, m["model"].as_str().ok_or(FAILED)?)
                {
                    return Err(FAILED);
                }
                let usage = &m["usage"];
                let mut input = usage["input_tokens"].as_u64().ok_or(FAILED)?;
                for name in ["cache_read_input_tokens", "cache_creation_input_tokens"] {
                    if let Some(count) = usage.get(name) {
                        input = input
                            .checked_add(count.as_u64().ok_or(FAILED)?)
                            .ok_or(FAILED)?;
                    }
                }
                self.input = Some(input);
            }
            "content_block_start" if current && self.block.is_none() => {
                let block = &value["content_block"];
                if block["type"] == "text" {
                    self.block = Some(Block::Text);
                    return block["text"].as_str().ok_or(FAILED);
                }
                if !self.allow_tools || block["type"] != "tool_use" {
                    return Err(FAILED);
                }
                self.block = Some(Block::Tool);
                self.invalid_call |= self.call.is_some();
                self.call = Call::anthropic(block).ok();
                self.invalid_call |= self.call.is_none();
            }
            "content_block_delta" if current => match self.block {
                Some(Block::Text) if delta["type"] == "text_delta" => {
                    return delta["text"].as_str().ok_or(FAILED);
                }
                Some(Block::Tool) if delta["type"] == "input_json_delta" => {
                    if let Some(call) = &mut self.call {
                        self.invalid_call |= call.append(&delta["partial_json"]).is_err();
                    }
                }
                _ => return Err(FAILED),
            },
            "content_block_stop" if current && self.block.is_some() => {
                self.block = None;
                self.index += 1;
            }
            "message_delta" if ready && self.block.is_none() && self.index > 0 => {
                self.complete = Some(match delta["stop_reason"].as_str() {
                    Some("end_turn" | "stop_sequence") => self.call.is_none(),
                    Some("tool_use") if self.allow_tools => self.call.is_some(),
                    Some("max_tokens" | "refusal" | "model_context_window_exceeded") => false,
                    _ => return Err(FAILED),
                });
                self.output = Some(value["usage"]["output_tokens"].as_u64().ok_or(FAILED)?);
            }
            "message_stop" if self.complete.is_some() => self.done = true,
            _ => return Err(FAILED),
        }
        Ok("")
    }

    pub(super) fn result(&self) -> Result<(u64, u64, bool)> {
        match (self.done, self.input, self.output, self.complete) {
            (true, Some(i), Some(o), Some(ok)) if i > 0 && o > 0 => Ok((i, o, ok)),
            _ => Err(FAILED),
        }
    }
}

fn emit(text: &str) -> Result<()> {
    if !text.is_empty() {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{}", json!({"delta":text}))
            .and_then(|_| stdout.flush())
            .map_err(|_| FAILED)?;
    }
    Ok(())
}

pub(super) struct Reply {
    pub estimated: bool,
    pub input: u64,
    pub output: u64,
    pub text: String,
    pub content: Result<Option<Value>>,
}

pub(super) fn read(
    mut reader: impl BufRead,
    model: &str,
    anthropic: bool,
    key: Option<&[u8]>,
    names: &[&str],
    batch: bool,
) -> Result<Reply> {
    let mut line = String::new();
    let mut size = reader.read_line(&mut line).map_err(|_| FAILED)?;
    if !line.starts_with("HTTP/1.1 200 ") && !line.starts_with("HTTP/1.0 200 ") {
        return Err(FAILED);
    }
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|_| FAILED)?;
        size += n;
        if n == 0 || size > 65536 {
            return Err(FAILED);
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
    }
    let mut stream = Decoder::new(model, anthropic, !names.is_empty());
    let mut data = None;
    let mut event = None;
    let mut total = 0;
    let mut pending = String::new();
    let key = key
        .map(std::str::from_utf8)
        .transpose()
        .map_err(|_| FAILED)?;
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|_| FAILED)?;
        if n == 0 {
            break;
        }
        size += n;
        if size > 4 * 1024 * 1024 || n > 65536 || !line.ends_with('\n') || stream.done {
            return Err(FAILED);
        }
        let line = line.trim_end();
        if line.starts_with(':') {
            continue;
        }
        if let Some(part) = line.strip_prefix("data:") {
            if data.replace(part.trim().to_owned()).is_some() {
                return Err(FAILED);
            }
            continue;
        }
        if let Some(kind) = line.strip_prefix("event:") {
            if !anthropic || event.replace(kind.trim().to_owned()).is_some() {
                return Err(FAILED);
            }
            continue;
        }
        if !line.is_empty() {
            return Err(FAILED);
        }
        let Some(frame) = data.take() else {
            if event.is_some() {
                return Err(FAILED);
            }
            continue;
        };
        if !anthropic && frame == "[DONE]" {
            stream.done = true;
            continue;
        }
        let v: Value = serde_json::from_str(&frame).map_err(|_| FAILED)?;
        if event.take().is_some_and(|kind| v["type"] != kind) {
            return Err(FAILED);
        }
        let text = stream.event(&v)?;
        total += text.len();
        if total > 262144 {
            continue;
        }
        pending.push_str(text);
        if batch {
            continue;
        }
        // Never echo a reflected auth token, including one split between deltas.
        let mut end = pending.len();
        if let Some(key) = key {
            if pending.contains(key) {
                return Err(FAILED);
            }
            for i in (1..=key.len().min(end)).rev() {
                if pending.ends_with(&key[..i]) {
                    end -= i;
                    break;
                }
            }
        }
        emit(&pending[..end])?;
        pending.drain(..end);
    }
    // A validated text-only stop can be distinguished from an interrupted stream.
    // The dispatcher still rejects it unless the owner opted into estimates.
    let estimated = !anthropic
        && stream.done
        && stream.complete == Some(true)
        && stream.input.is_none()
        && stream.output.is_none()
        && stream.call.is_none()
        && !stream.invalid_call
        && total > 0
        && total <= 262144;
    let (input, output, complete) = if estimated {
        (0, 0, true)
    } else {
        stream.result()?
    };
    if !batch {
        emit(&pending)?;
    }
    let reflected = key.is_some_and(|k| pending.contains(k));
    let content = if !complete || stream.invalid_call || total > 262144 || reflected {
        Err(FAILED)
    } else if let Some(call) = stream.call {
        call.proposal(names, anthropic, key).map(Some)
    } else if total > 0 {
        Ok(None)
    } else {
        Err(FAILED)
    };
    Ok(Reply {
        estimated,
        input,
        output,
        text: pending,
        content,
    })
}
