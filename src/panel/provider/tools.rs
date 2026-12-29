//! Translate only the submitted catalog. Provider calls are inert until owner review.
use super::{Result, FAILED};
use serde_json::{json, Value};

const INVALID: &str = "invalid_prompt";
const MAX_ARGS: usize = 16 * 1024;

pub(super) fn attach<'a>(
    body: &mut Value,
    tools: &'a Value,
    anthropic: bool,
) -> Result<Vec<&'a str>> {
    let list = tools.as_array().ok_or(INVALID)?;
    if !(1..=32).contains(&list.len()) {
        return Err(INVALID);
    }
    let mut names = Vec::new();
    let mut native = Vec::new();
    for spec in list {
        let name = spec["name"].as_str().ok_or(INVALID)?;
        let description = spec["description"].as_str().ok_or(INVALID)?;
        let schema = &spec["inputSchema"];
        if spec.as_object().ok_or(INVALID)?.len() != 3
            || !(1..=64).contains(&name.len())
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || names.contains(&name)
            || description.len() > 4096
            || schema["type"] != "object"
            || schema.to_string().len() > 16 * 1024
        {
            return Err(INVALID);
        }
        names.push(name);
        native.push(if anthropic {
            json!({"name":name,"description":description,"input_schema":schema})
        } else {
            json!({"type":"function","function":{
                "name":name,"description":description,"parameters":schema}})
        });
    }
    body["tools"] = native.into();
    if anthropic {
        body["tool_choice"] = json!({"type":"auto","disable_parallel_tool_use":true});
    } else {
        body["parallel_tool_calls"] = false.into();
    }
    Ok(names)
}

fn encoded_arguments(arguments: &Value) -> Option<String> {
    arguments.as_object()?;
    let encoded = arguments.to_string();
    (encoded.len() <= MAX_ARGS).then_some(encoded)
}

pub(super) fn replay(
    body: &mut Value,
    items: &Value,
    names: &[&str],
    anthropic: bool,
) -> Result<()> {
    let list = items.as_array().ok_or(INVALID)?;
    if !(1..=8).contains(&list.len()) || items.to_string().len() > 64 * 1024 {
        return Err(INVALID);
    }
    let messages = body["messages"].as_array_mut().ok_or(INVALID)?;
    for (index, item) in list.iter().enumerate() {
        let name = item["name"].as_str().ok_or(INVALID)?;
        let result = item["result"].as_str().ok_or(INVALID)?;
        let arguments = &item["arguments"];
        let encoded = encoded_arguments(arguments).ok_or(INVALID)?;
        if item.as_object().ok_or(INVALID)?.len() != 3
            || !names.contains(&name)
            || !(1..=16 * 1024).contains(&result.len())
        {
            return Err(INVALID);
        }
        let id = format!("call_{}", index + 1);
        if anthropic {
            messages.push(json!({"role":"assistant","content":[{
                "type":"tool_use","id":id,"name":name,"input":arguments}]}));
            messages.push(json!({"role":"user","content":[{
                "type":"tool_result","tool_use_id":id,"content":result}]}));
        } else {
            messages.push(json!({"role":"assistant","tool_calls":[{
                "id":id,"type":"function","function":{"name":name,"arguments":encoded}}]}));
            messages.push(json!({"role":"tool","tool_call_id":id,"content":result}));
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Call {
    name: String,
    arguments: String,
}

impl Call {
    pub(super) fn openai(call: &mut Option<Self>, calls: &Value) -> Result<()> {
        let [part] = calls.as_array().ok_or(FAILED)?.as_slice() else {
            return Err(FAILED);
        };
        let function = &part["function"];
        if part["index"] != 0 || !function.is_object() {
            return Err(FAILED);
        }
        if call.is_none() {
            if part["type"] != "function" || part["id"].as_str().is_none_or(|s| s.trim().is_empty())
            {
                return Err(FAILED);
            }
        } else if !part["id"].is_null() || !part["type"].is_null() {
            return Err(FAILED);
        }
        let current = call.get_or_insert_with(Self::default);
        if !function["name"].is_null() {
            let name = function["name"].as_str().ok_or(FAILED)?;
            if current.name.len() + name.len() > 64 {
                return Err(FAILED);
            }
            current.name.push_str(name);
        }
        if let Some(args) = function.get("arguments") {
            current.append(args)?;
        }
        Ok(())
    }

    pub(super) fn anthropic(block: &Value) -> Result<Self> {
        let name = block["name"].as_str().ok_or(FAILED)?;
        if name.len() > 64
            || block["id"].as_str().is_none_or(|s| s.trim().is_empty())
            || block["input"] != json!({})
        {
            return Err(FAILED);
        }
        Ok(Self {
            name: name.into(),
            arguments: String::new(),
        })
    }

    pub(super) fn append(&mut self, value: &Value) -> Result<()> {
        let fragment = value.as_str().ok_or(FAILED)?;
        if self.arguments.len() + fragment.len() > MAX_ARGS {
            return Err(FAILED);
        }
        self.arguments.push_str(fragment);
        Ok(())
    }

    pub(super) fn proposal(
        self,
        names: &[&str],
        anthropic: bool,
        key: Option<&str>,
    ) -> Result<Value> {
        if !names.contains(&self.name.as_str()) {
            return Err(FAILED);
        }
        let arguments: Value = if anthropic && self.arguments.is_empty() {
            json!({})
        } else {
            serde_json::from_str(&self.arguments).map_err(|_| FAILED)?
        };
        let encoded = encoded_arguments(&arguments).ok_or(FAILED)?;
        // Check decoded JSON too: the provider can split or escape a reflected key.
        if key.is_some_and(|k| {
            self.name.contains(k) || self.arguments.contains(k) || encoded.contains(k)
        }) {
            return Err(FAILED);
        }
        Ok(json!({"name":self.name,"arguments":arguments}))
    }
}
