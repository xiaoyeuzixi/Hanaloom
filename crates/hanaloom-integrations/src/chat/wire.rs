use hanaloom_core::{ApiProtocol, AppError};
use serde_json::{Value, json};

fn unsupported() -> AppError {
    AppError::new("route_format", "此请求含有尚不能转换的协议内容。")
}
fn usage(value: &Value) -> Result<u64, AppError> {
    value.as_u64().ok_or_else(|| {
        AppError::new(
            "route_usage",
            "上游未返回有效用量，无法构造完整的兼容协议回复。",
        )
    })
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

// 兼容模型输出的单、双分隔符，只识别整段调用，不从示例或正文提取参数。
fn printed_tool_calls(body: &str) -> bool {
    let Some((tag, rest)) = body.strip_prefix('<').and_then(|s| s.split_once('>')) else {
        return false;
    };
    let Some(marker) = tag.strip_suffix(" calls") else {
        return false;
    };
    matches!(marker, "｜DSML｜" | "｜｜DSML｜｜")
        && rest.trim_start().starts_with(&format!("<{marker} invoke "))
}

fn text(value: &Value) -> Result<String, AppError> {
    if value.is_null() {
        return Ok(String::new());
    }
    if let Some(text) = value.as_str() {
        return Ok(text.into());
    }
    let mut blocks = Vec::new();
    for block in value.as_array().ok_or_else(unsupported)? {
        if !matches!(
            block["type"].as_str(),
            Some("text" | "input_text" | "output_text")
        ) {
            // 非文本工具结果不能悄悄丢弃成空字符串。
            return Err(unsupported());
        }
        blocks.push(block["text"].as_str().ok_or_else(unsupported)?);
    }
    Ok(blocks.join("\n"))
}

fn anthropic_image(source: &Value) -> Result<Value, AppError> {
    let url = match source["type"].as_str() {
        Some("base64") => format!(
            "data:{};base64,{}",
            source["media_type"].as_str().ok_or_else(unsupported)?,
            source["data"].as_str().ok_or_else(unsupported)?
        ),
        Some("url") => source["url"].as_str().ok_or_else(unsupported)?.into(),
        _ => return Err(unsupported()),
    };
    Ok(json!({"type":"image_url","image_url":{"url":url}}))
}

// Chat 的工具结果承载文本，读取到的图片随同一批结果作为用户图像传入。
// 不把图片丢掉，也不在多条工具结果之间插入用户消息而破坏调用配对。
fn tool_result(protocol: &ApiProtocol, value: &Value) -> Result<(String, Vec<Value>), AppError> {
    let Some(blocks) = value.as_array() else {
        return Ok((text(value)?, vec![]));
    };
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for block in blocks {
        match (protocol, block["type"].as_str()) {
            (_, Some("text"))
            | (ApiProtocol::OpenAiResponses, Some("input_text" | "output_text")) => {
                texts.push(block["text"].as_str().ok_or_else(unsupported)?.to_owned())
            }
            (ApiProtocol::Anthropic, Some("image")) => {
                images.push(anthropic_image(&block["source"])?)
            }
            (ApiProtocol::OpenAiResponses, Some("input_image")) => {
                let url = block["image_url"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(unsupported)?;
                let mut image = json!({"type":"image_url","image_url":{"url":url}});
                if let Some(detail) = block["detail"].as_str() {
                    image["image_url"]["detail"] = json!(detail);
                }
                images.push(image);
            }
            _ => return Err(unsupported()),
        }
    }
    if !images.is_empty() {
        texts.push(format!(
            "工具返回 {} 张图片，图片内容紧随本批工具结果。",
            images.len()
        ));
    }
    Ok((texts.join("\n"), images))
}

/// 转换以 Chat 消息为中间格式；工具调用标识和工具结果必须配对保留。
pub(super) fn to_chat(protocol: &ApiProtocol, input: &Value) -> Result<Value, AppError> {
    if !input["tools"].is_null() && !input["tools"].is_array() {
        return Err(unsupported());
    }
    if *protocol == ApiProtocol::OpenAiChat {
        return Ok(input.clone());
    }
    let mut messages = Vec::new();
    let response_tools = if *protocol == ApiProtocol::OpenAiResponses {
        Some(super::wire_tools::Tools::parse(input)?)
    } else {
        None
    };
    let system = if *protocol == ApiProtocol::Anthropic {
        text(&input["system"])?
    } else {
        text(&input["instructions"])?
    };
    if !system.is_empty() {
        messages.push(json!({"role":"system","content":system}));
    }
    match protocol {
        ApiProtocol::Anthropic => {
            if !input["messages"].is_array() {
                return Err(unsupported());
            }
            for message in items(&input["messages"]) {
                if let Some(content) = message["content"].as_str() {
                    messages.push(json!({"role":message["role"],"content":content}));
                    continue;
                }
                let mut content = Vec::new();
                let mut calls = Vec::new();
                let mut results = Vec::new();
                let mut result_images = Vec::new();
                for block in items(&message["content"]) {
                    match block["type"].as_str() {
                    Some("text") => content.push(json!({"type":"text","text":block["text"]})),
                    Some("image") => {
                        content.push(anthropic_image(&block["source"])?);
                    }
                    Some("tool_use") => calls.push(json!({"id":block["id"],"type":"function","function":{"name":block["name"],"arguments":block["input"].to_string()}})),
                    Some("tool_result") => {
                        let (mut text, images) = tool_result(protocol, &block["content"])?;
                        if block["is_error"] == true {
                            text.insert_str(0, "[tool_error]\n");
                        }
                        results.push(json!({"role":"tool","tool_call_id":block["tool_use_id"],"content":text}));
                        result_images.extend(images);
                    }
                    Some("thinking" | "redacted_thinking") => {},
                    _ => return Err(unsupported()),
                }
                }
                messages.extend(results);
                if !result_images.is_empty() {
                    messages.push(json!({"role":"user","content":result_images}));
                }
                if !content.is_empty() || !calls.is_empty() {
                    let mut m = json!({"role":message["role"],"content":content});
                    if !calls.is_empty() {
                        m["tool_calls"] = json!(calls);
                    }
                    messages.push(m);
                }
            }
        }
        ApiProtocol::OpenAiResponses => {
            if !input["input"].is_array() && !input["input"].is_string() {
                return Err(unsupported());
            }
            if let Some(content) = input["input"].as_str() {
                messages.push(json!({"role":"user","content":content}));
            }
            let mut result_images = Vec::new();
            for item in items(&input["input"]) {
                let kind = item["type"].as_str().unwrap_or("message");
                if !result_images.is_empty()
                    && !matches!(
                        kind,
                        "function_call_output" | "custom_tool_call_output" | "reasoning"
                    )
                {
                    messages
                        .push(json!({"role":"user","content":std::mem::take(&mut result_images)}));
                }
                match kind {
                    "message" => {
                        let content = if item["content"].is_string() {
                            item["content"].clone()
                        } else {
                            let mut blocks = Vec::new();
                            for b in items(&item["content"]) {
                                blocks.push(match b["type"].as_str() {
                                    Some("input_text" | "output_text" | "text") => json!({"type":"text","text":b["text"]}),
                                    Some("input_image") => json!({"type":"image_url","image_url":{"url":b["image_url"]}}),
                                    _ => return Err(unsupported()),
                                });
                            }
                            json!(blocks)
                        };
                        messages.push(json!({"role": if item["role"] == "developer" { json!("system") } else {item["role"].clone()},"content":content}));
                    }
                    "function_call" | "custom_tool_call" => {
                        let name = response_tools
                            .as_ref()
                            .ok_or_else(unsupported)?
                            .name(item)?;
                        let arguments = if kind == "custom_tool_call" {
                            json!({"input":item["input"]}).to_string()
                        } else {
                            item["arguments"]
                                .as_str()
                                .ok_or_else(unsupported)?
                                .to_owned()
                        };
                        let call = json!({"id":item["call_id"],"type":"function","function":{"name":name,"arguments":arguments}});
                        // 并行调用在 Chat 中属于同一条 assistant 消息，所有回执随后连续出现。
                        if let Some(calls) = messages
                            .last_mut()
                            .and_then(|m| m["tool_calls"].as_array_mut())
                        {
                            calls.push(call);
                        } else {
                            messages.push(
                                json!({"role":"assistant","content":null,"tool_calls":[call]}),
                            );
                        }
                    }
                    "function_call_output" | "custom_tool_call_output" => {
                        let (text, images) = tool_result(protocol, &item["output"])?;
                        messages.push(
                            json!({"role":"tool","tool_call_id":item["call_id"],"content":text}),
                        );
                        result_images.extend(images);
                    }
                    // 工具目录由 Tools::parse 处理，不能作为对话内容转发。
                    "reasoning" | "additional_tools" => {}
                    _ => return Err(unsupported()),
                }
            }
            if !result_images.is_empty() {
                messages.push(json!({"role":"user","content":result_images}));
            }
        }
        _ => return Err(unsupported()),
    }
    let mut result = json!({"messages":messages,"stream":false});
    let mut tools = Vec::new();
    for tool in items(&input["tools"]) {
        if *protocol == ApiProtocol::Anthropic {
            tools.push(json!({"type":"function","function":{"name":tool["name"],"description":tool["description"],"parameters":tool["input_schema"]}}));
        }
    }
    if let Some(mapping) = &response_tools {
        tools = mapping.definitions();
    }
    if !tools.is_empty() {
        result["tools"] = json!(tools);
    }
    for field in ["temperature", "top_p", "max_tokens"] {
        if !input[field].is_null() {
            result[field] = input[field].clone();
        }
    }
    if !input["max_output_tokens"].is_null() {
        result["max_tokens"] = input["max_output_tokens"].clone();
    }
    if let Some(effort) = input
        .pointer("/reasoning/effort")
        .or_else(|| input.pointer("/output_config/effort"))
    {
        result["reasoning_effort"] = effort.clone();
    }
    if !input["tool_choice"].is_null() {
        result["tool_choice"] = match input["tool_choice"]["type"].as_str() {
            Some("auto") => json!("auto"),
            Some("none") => json!("none"),
            Some("any") => json!("required"),
            Some("tool" | "function" | "custom") => {
                let name = if let Some(mapping) = &response_tools {
                    mapping.name(&input["tool_choice"])?
                } else {
                    input["tool_choice"]["name"]
                        .as_str()
                        .ok_or_else(unsupported)?
                        .to_owned()
                };
                json!({"type":"function","function":{"name":name}})
            }
            _ if input["tool_choice"].is_string() => input["tool_choice"].clone(),
            _ => return Err(unsupported()),
        };
    }
    Ok(result)
}

pub(super) fn upstream(
    protocol: &ApiProtocol,
    chat: &Value,
    model: &str,
) -> Result<Value, AppError> {
    if *protocol == ApiProtocol::OpenAiChat {
        let mut result = chat.clone();
        result["model"] = json!(model);
        result["stream"] = json!(false);
        result
            .as_object_mut()
            .ok_or_else(unsupported)?
            .remove("stream_options");
        return Ok(result);
    }
    if *protocol != ApiProtocol::OpenAiResponses {
        return Err(unsupported());
    }
    let mut input = Vec::new();
    for m in items(&chat["messages"]) {
        if m["role"] == "tool" {
            input.push(json!({"type":"function_call_output","call_id":m["tool_call_id"],"output":text(&m["content"])?}));
            continue;
        }
        if !m["content"].is_null() {
            let content = if m["content"].is_string() {
                m["content"].clone()
            } else {
                let mut blocks = Vec::new();
                for block in items(&m["content"]) {
                    blocks.push(match block["type"].as_str() {
                        Some("text") => json!({"type":if m["role"]=="assistant" {"output_text"}else{"input_text"},"text":block["text"]}),
                        Some("image_url") => json!({"type":"input_image","image_url":block["image_url"]["url"]}),
                        _ => return Err(unsupported()),
                    });
                }
                json!(blocks)
            };
            if content != json!("") && content != json!([]) {
                input.push(json!({"role":m["role"],"content":content}));
            }
        }
        for call in items(&m["tool_calls"]) {
            input.push(json!({"type":"function_call","call_id":call["id"],"name":call["function"]["name"],"arguments":call["function"]["arguments"]}));
        }
    }
    let mut result = json!({"model":model,"input":input,"stream":false,"store":false});
    let tools: Vec<Value> = items(&chat["tools"]).iter().map(|t| json!({"type":"function","name":t["function"]["name"],"description":t["function"]["description"],"parameters":t["function"]["parameters"]})).collect();
    if !tools.is_empty() {
        result["tools"] = json!(tools);
    }
    if !chat["reasoning_effort"].is_null() {
        result["reasoning"] = json!({"effort":chat["reasoning_effort"]});
    }
    if !chat["max_completion_tokens"].is_null() {
        result["max_output_tokens"] = chat["max_completion_tokens"].clone();
    } else if !chat["max_tokens"].is_null() {
        result["max_output_tokens"] = chat["max_tokens"].clone();
    }
    for field in ["temperature", "top_p"] {
        if !chat[field].is_null() {
            result[field] = chat[field].clone();
        }
    }
    if !chat["tool_choice"].is_null() {
        result["tool_choice"] = if chat["tool_choice"].is_string() {
            chat["tool_choice"].clone()
        } else {
            json!({"type":"function","name":chat["tool_choice"]["function"]["name"]})
        };
    }
    Ok(result)
}

pub(super) struct Reply {
    pub text: String,
    pub calls: Vec<Value>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl Reply {
    #[cfg(test)]
    pub fn parse(protocol: &ApiProtocol, value: &Value) -> Result<Self, AppError> {
        Self::parse_request(protocol, value, &Value::Null)
    }

    pub fn parse_request(
        protocol: &ApiProtocol,
        value: &Value,
        request: &Value,
    ) -> Result<Self, AppError> {
        if (*protocol == ApiProtocol::OpenAiChat
            && value["choices"][0]["finish_reason"] == "length")
            || (*protocol == ApiProtocol::OpenAiResponses
                && value["status"] == "incomplete"
                && value["incomplete_details"]["reason"] == "max_output_tokens")
        {
            // 以最后发出的请求和真实用量为准。目录规格无法说明这次请求为何被截断。
            let limit = ["max_completion_tokens", "max_tokens", "max_output_tokens"]
                .into_iter()
                .find_map(|key| request[key].as_u64().map(|n| format!("{key}={n}")))
                .unwrap_or_else(|| "未指定输出上限".into());
            let count = |paths: &[&str]| {
                paths
                    .iter()
                    .find_map(|path| value["usage"].pointer(path)?.as_u64())
                    .map_or_else(|| "未报告".into(), |n| n.to_string())
            };
            let output = count(&["/completion_tokens", "/output_tokens"]);
            let reasoning = count(&[
                "/completion_tokens_details/reasoning_tokens",
                "/output_tokens_details/reasoning_tokens",
                "/reasoning_tokens",
            ]);
            return Err(AppError::new(
                "route_length",
                &format!(
                    "上游模型服务截断了回复，本次工具调用未执行。发出请求时{limit}。服务报告输出 {output} token，思考 {reasoning} token。"
                ),
            ));
        }
        let mut reply = Self {
            text: String::new(),
            calls: vec![],
            input_tokens: 0,
            output_tokens: 0,
        };
        if *protocol == ApiProtocol::OpenAiChat {
            let choice = &value["choices"][0];
            if !matches!(
                choice["finish_reason"].as_str(),
                Some("stop" | "tool_calls")
            ) {
                return Err(AppError::new(
                    "route_incomplete",
                    "上游模型未完整结束回复。",
                ));
            }
            reply.text = text(&choice["message"]["content"])?;
            reply.calls = items(&choice["message"]["tool_calls"]).to_vec();
        } else if *protocol == ApiProtocol::OpenAiResponses {
            if value["status"] != "completed" {
                return Err(AppError::new(
                    "route_incomplete",
                    "上游模型未完整结束回复。",
                ));
            }
            for item in items(&value["output"]) {
                match item["type"].as_str() {
                    Some("message") => reply.text.push_str(&text(&item["content"])?),
                    Some("function_call") => reply.calls.push(json!({"id":item["call_id"],"type":"function","function":{"name":item["name"],"arguments":item["arguments"]}})),
                    Some("reasoning") => {}, _ => return Err(unsupported()),
                }
            }
        } else {
            return Err(unsupported());
        }
        // 模型有时把原生调用标记写到了正文。它没有执行，不能当回答，也不能从正文执行命令。
        let body = reply.text.trim();
        if reply.calls.is_empty()
            && (value["choices"][0]["finish_reason"] == "tool_calls" || printed_tool_calls(body))
        {
            return Err(AppError::new(
                "route_tool_call",
                "模型未提交可执行的工具调用，本步未执行。请通过原生 tool_calls 提交，勿在正文中打印调用标记。",
            ));
        }
        if body.is_empty() && reply.calls.is_empty() {
            return Err(AppError::new("route_empty", "上游模型返回空回复。"));
        }
        let (input, output) = if *protocol == ApiProtocol::OpenAiChat {
            ("prompt_tokens", "completion_tokens")
        } else {
            ("input_tokens", "output_tokens")
        };
        reply.input_tokens = usage(&value["usage"][input])?;
        reply.output_tokens = usage(&value["usage"][output])?;
        let mut seen = std::collections::HashSet::new();
        for call in &reply.calls {
            if call["id"].as_str().is_none_or(|s| s.trim().is_empty())
                || !seen.insert(&call["id"])
                || call["type"].as_str().is_some_and(|kind| kind != "function")
                || call["function"]["name"]
                    .as_str()
                    .is_none_or(|s| s.trim().is_empty())
                || !call["function"]["arguments"].as_str().is_some_and(|s| {
                    serde_json::from_str::<Value>(s).is_ok_and(|value| value.is_object())
                })
            {
                return Err(AppError::new(
                    "route_tool_call",
                    "工具调用格式无效，本步未执行。请使用独立标识、已声明的函数名和 JSON 对象参数。",
                ));
            }
        }
        Ok(reply)
    }

    pub fn anthropic(&self, model: &str) -> Value {
        let mut content = Vec::new();
        if !self.text.is_empty() {
            content.push(json!({"type":"text","text":self.text}));
        }
        for c in &self.calls {
            content.push(json!({"type":"tool_use","id":c["id"],"name":c["function"]["name"],"input":serde_json::from_str::<Value>(c["function"]["arguments"].as_str().unwrap_or("{}")).unwrap_or(json!({}))}));
        }
        json!({"id":format!("msg_{}",uuid::Uuid::new_v4().simple()),"type":"message","role":"assistant","model":model,"content":content,"stop_reason":if self.calls.is_empty(){"end_turn"}else{"tool_use"},"stop_sequence":null,"usage":{"input_tokens":self.input_tokens,"output_tokens":self.output_tokens}})
    }
    pub fn responses(&self, model: &str) -> Value {
        let mut output = Vec::new();
        if !self.text.is_empty() {
            output.push(json!({"type":"message","id":format!("msg_{}",uuid::Uuid::new_v4().simple()),"role":"assistant","status":"completed","content":[{"type":"output_text","text":self.text,"annotations":[]}]}));
        }
        for c in &self.calls {
            output.push(json!({"type":"function_call","id":format!("fc_{}",uuid::Uuid::new_v4().simple()),"call_id":c["id"],"name":c["function"]["name"],"arguments":c["function"]["arguments"],"status":"completed"}));
        }
        json!({"id":format!("resp_{}",uuid::Uuid::new_v4().simple()),"object":"response","created_at":0,"status":"completed","model":model,"output":output,"usage":{"input_tokens":self.input_tokens,"output_tokens":self.output_tokens,"total_tokens":self.input_tokens+self.output_tokens}})
    }
}

/// 只在上游完整成功后生成协议事件，不把进程退出或中途文本改写为成功。
pub(super) fn stream(protocol: &ApiProtocol, value: &Value) -> String {
    let mut output = String::new();
    let mut emit = |name: &str, data: Value| {
        output.push_str(&format!("event: {name}\ndata: {data}\n\n"));
    };
    if *protocol == ApiProtocol::Anthropic {
        let mut start = value.clone();
        start["content"] = json!([]);
        start["stop_reason"] = Value::Null;
        start["usage"]["output_tokens"] = json!(0);
        emit(
            "message_start",
            json!({"type":"message_start","message":start}),
        );
        for (index, block) in items(&value["content"]).iter().enumerate() {
            let mut empty = block.clone();
            let delta = if block["type"] == "text" {
                empty["text"] = json!("");
                json!({"type":"text_delta","text":block["text"]})
            } else {
                empty["input"] = json!({});
                json!({"type":"input_json_delta","partial_json":block["input"].to_string()})
            };
            emit(
                "content_block_start",
                json!({"type":"content_block_start","index":index,"content_block":empty}),
            );
            emit(
                "content_block_delta",
                json!({"type":"content_block_delta","index":index,"delta":delta}),
            );
            emit(
                "content_block_stop",
                json!({"type":"content_block_stop","index":index}),
            );
        }
        emit(
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":value["stop_reason"],"stop_sequence":null},"usage":{"output_tokens":value["usage"]["output_tokens"]}}),
        );
        emit("message_stop", json!({"type":"message_stop"}));
    } else {
        let mut sequence = 0;
        let mut event = |name: &str, mut data: Value| {
            data["type"] = json!(name);
            data["sequence_number"] = json!(sequence);
            sequence += 1;
            emit(name, data);
        };
        let mut start = value.clone();
        start["status"] = json!("in_progress");
        start["output"] = json!([]);
        event("response.created", json!({"response":start}));
        for (index, item) in items(&value["output"]).iter().enumerate() {
            let mut empty = item.clone();
            empty["status"] = json!("in_progress");
            if item["type"] == "message" {
                empty["content"] = json!([]);
            } else if item["type"] == "custom_tool_call" {
                empty["input"] = json!("");
                if let Some(object) = empty.as_object_mut() {
                    object.remove("arguments");
                }
            } else {
                empty["arguments"] = json!("");
            }
            event(
                "response.output_item.added",
                json!({"output_index":index,"item":empty}),
            );
            if item["type"] == "message" {
                event(
                    "response.content_part.added",
                    json!({"output_index":index,"item_id":item["id"],"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}),
                );
                event(
                    "response.output_text.delta",
                    json!({"output_index":index,"item_id":item["id"],"content_index":0,"delta":item["content"][0]["text"]}),
                );
                event(
                    "response.output_text.done",
                    json!({"output_index":index,"item_id":item["id"],"content_index":0,"text":item["content"][0]["text"]}),
                );
                event(
                    "response.content_part.done",
                    json!({"output_index":index,"item_id":item["id"],"content_index":0,"part":item["content"][0]}),
                );
            } else if item["type"] == "custom_tool_call" {
                event(
                    "response.custom_tool_call_input.delta",
                    json!({"output_index":index,"item_id":item["id"],"delta":item["input"]}),
                );
                event(
                    "response.custom_tool_call_input.done",
                    json!({"output_index":index,"item_id":item["id"],"input":item["input"]}),
                );
            } else {
                event(
                    "response.function_call_arguments.delta",
                    json!({"output_index":index,"item_id":item["id"],"delta":item["arguments"]}),
                );
                event(
                    "response.function_call_arguments.done",
                    json!({"output_index":index,"item_id":item["id"],"arguments":item["arguments"]}),
                );
            }
            event(
                "response.output_item.done",
                json!({"output_index":index,"item":item}),
            );
        }
        event("response.completed", json!({"response":value}));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_calls_cannot_share_a_receipt_id() {
        let call = json!({"id":"x","type":"function","function":{"name":"read","arguments":"{}"}});
        let response = json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[call,call]}}],
            "usage":{"prompt_tokens":2,"completion_tokens":8}});
        assert!(
            matches!(Reply::parse(&ApiProtocol::OpenAiChat,&response),Err(e) if e.code=="route_tool_call")
        );
    }

    #[test]
    fn printed_calls_are_not_receipts_or_executable_arguments() {
        for marker in ["｜DSML｜", "｜｜DSML｜｜"] {
            let body = format!(
                "<{marker} calls>\n<{marker} invoke name=\"read_file\">\n</{marker} invoke>\n</{marker} calls>"
            );
            let parse = |text: &str| {
                Reply::parse(
                    &ApiProtocol::OpenAiChat,
                    &json!({"choices":[{"finish_reason":"stop","message":{"content":text}}],
                        "usage":{"prompt_tokens":8,"completion_tokens":3}}),
                )
            };
            assert!(matches!(parse(&body), Err(e) if e.code == "route_tool_call"));
            let example = format!("格式示例\n```\n{body}\n```");
            let reply = parse(&example).unwrap();
            assert_eq!(reply.text, example);
            assert!(reply.calls.is_empty());
        }
    }

    #[test]
    fn forced_tool_choice_uses_alias_and_unknown_content_is_rejected() {
        let input = json!({"input":"fixture", "tools":[{"type":"namespace","name":"files","tools":[{"type":"function","name":"read","parameters":{"type":"object"}}]}],"tool_choice":{"type":"function","namespace":"files","name":"read"}});
        let chat = to_chat(&ApiProtocol::OpenAiResponses, &input).unwrap();
        assert_eq!(
            chat["tool_choice"]["function"]["name"],
            chat["tools"][0]["function"]["name"]
        );
        let unsupported_result = json!({"input":[{"type":"function_call_output","call_id":"call-1","output":[{"type":"input_audio"}]}]});
        assert!(to_chat(&ApiProtocol::OpenAiResponses, &unsupported_result).is_err());
        assert!(Reply::parse(&ApiProtocol::OpenAiChat, &json!({"choices":[{"finish_reason":"stop","message":{"content":"reply without usage"}}]})).is_err());
    }

    #[test]
    fn additional_tool_catalog_uses_the_same_names_for_calls_and_results() {
        let mut source = json!({"input":[
            {"type":"additional_tools","role":"developer","tools":[
                {"type":"namespace","name":"external","tools":[{"type":"function","name":"read","parameters":{"type":"object"}}]}
            ]},
            {"type":"function_call","name":"read","namespace":"external","call_id":"one","arguments":"{}"},
            {"type":"function_call_output","call_id":"one","output":"ok"},
            {"role":"user","content":"补充原话"}
        ]});
        let request = to_chat(&ApiProtocol::OpenAiResponses, &source).unwrap();
        assert_eq!(request["tools"][0]["function"]["name"], "external__read");
        assert_eq!(
            request["messages"][0]["tool_calls"][0]["function"]["name"],
            "external__read"
        );
        assert_eq!(
            request["messages"][2],
            json!({"role":"user","content":"补充原话"})
        );
        source["tools"] = source["input"][0]["tools"].clone();
        assert!(to_chat(&ApiProtocol::OpenAiResponses, &source).is_err());
    }

    #[test]
    fn responses_parallel_tools_keep_images_after_all_receipts() {
        let input = json!({"tools":[{"type":"function","name":"view_image"},{"type":"custom","name":"edit"}],"input":[
            {"type":"function_call","name":"view_image","arguments":"{}","call_id":"a"},
            {"type":"custom_tool_call","name":"edit","input":"fixture","call_id":"b"},
            {"type":"function_call_output","call_id":"a","output":[{"type":"input_text","text":"frame"},{"type":"input_image","image_url":"data:image/png;base64,YQ==","detail":"high"}]},
            {"type":"reasoning"},
            {"type":"custom_tool_call_output","call_id":"b","output":[{"type":"input_image","image_url":"data:image/png;base64,Yg=="}]},
            {"role":"user","content":"continue"}
        ]});
        let messages = &to_chat(&ApiProtocol::OpenAiResponses, &input).unwrap()["messages"];
        assert_eq!(messages[0]["tool_calls"][1]["id"], "b");
        assert_eq!(messages[1]["tool_call_id"], "a");
        assert!(messages[1]["content"].as_str().unwrap().contains("frame"));
        assert_eq!(messages[2]["tool_call_id"], "b");
        assert_eq!(messages[3]["content"][0]["image_url"]["detail"], "high");
        assert_eq!(
            messages[3]["content"][1]["image_url"]["url"],
            "data:image/png;base64,Yg=="
        );
        assert_eq!(messages[4]["content"], "continue");
        let mut malformed = input;
        malformed["input"][2]["output"][1]["image_url"] = Value::Null;
        assert!(to_chat(&ApiProtocol::OpenAiResponses, &malformed).is_err());
    }

    #[test]
    fn image_messages_preserve_content_through_both_protocols() {
        let input = json!({"messages":[{"role":"user","content":[{"type":"text","text":"fixture"},{"type":"image","source":{"type":"url","url":"https://example.invalid/image.png"}}]}]});
        let chat = to_chat(&ApiProtocol::Anthropic, &input).unwrap();
        let responses = upstream(&ApiProtocol::OpenAiResponses, &chat, "fixture-model").unwrap();
        assert_eq!(
            responses["input"][0]["content"][1]["image_url"],
            "https://example.invalid/image.png"
        );
        assert_eq!(
            to_chat(&ApiProtocol::OpenAiResponses, &responses).unwrap()["messages"],
            chat["messages"]
        );
    }

    #[test]
    fn image_tool_results_follow_all_matching_receipts_and_reach_the_model() {
        let image = json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"aW1hZ2U="}});
        let input = json!({"messages":[
            {"role":"assistant","content":[
                {"type":"tool_use","id":"a","name":"Read","input":{"file_path":"a.png"}},
                {"type":"tool_use","id":"b","name":"Read","input":{"file_path":"b.txt"}}
            ]},
            {"role":"user","content":[
                {"type":"tool_result","tool_use_id":"a","content":[image]},
                {"type":"tool_result","tool_use_id":"b","content":[{"type":"text","text":"text result"}]}
            ]}
        ]});
        let chat = to_chat(&ApiProtocol::Anthropic, &input).unwrap();
        let messages = chat["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[1]["tool_call_id"], "a");
        assert_eq!(messages[2]["tool_call_id"], "b");
        assert_eq!(messages[2]["content"], "text result");
        assert_eq!(messages[3]["role"], "user");
        assert_eq!(
            messages[3]["content"][0]["image_url"]["url"],
            "data:image/png;base64,aW1hZ2U="
        );
        let response = upstream(&ApiProtocol::OpenAiResponses, &chat, "fixture").unwrap();
        assert_eq!(response["input"][4]["content"][0]["type"], "input_image");
        assert_eq!(
            response["input"][4]["content"][0]["image_url"],
            "data:image/png;base64,aW1hZ2U="
        );
        let mut invalid = input;
        invalid["messages"][1]["content"][0]["content"][0]["type"] = json!("unsupported");
        assert!(to_chat(&ApiProtocol::Anthropic, &invalid).is_err());
    }

    #[test]
    fn failed_tool_results_keep_the_diagnostic_and_call_id() {
        let input = json!({"messages":[{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"ps-1","is_error":true,"content":"ParserError: line 2, column 4"}
        ]}]});
        let chat = to_chat(&ApiProtocol::Anthropic, &input).unwrap();
        let result = &chat["messages"][0];
        assert_eq!(result["tool_call_id"], "ps-1");
        assert_eq!(
            result["content"],
            "[tool_error]\nParserError: line 2, column 4"
        );
    }

    #[test]
    fn tool_results_keep_the_call_identity_through_protocol_conversion() {
        let input = json!({"system":"member instructions","messages":[
            {"role":"assistant","content":[{"type":"tool_use","id":"call-7","name":"read_file","input":{"path":"a.txt"}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"call-7","content":[{"type":"text","text":"file content"}]}]}
        ],"tools":[{"name":"read_file","description":"read","input_schema":{"type":"object"}}]});
        let chat = to_chat(&ApiProtocol::Anthropic, &input).unwrap();
        let request = upstream(&ApiProtocol::OpenAiResponses, &chat, "requested-model").unwrap();
        assert_eq!(request["model"], "requested-model");
        assert_eq!(request["input"][1]["call_id"], "call-7");
        assert_eq!(request["input"][2]["call_id"], "call-7");
        assert_eq!(request["input"][2]["output"], "file content");
    }

    #[test]
    fn truncated_and_empty_model_replies_are_not_successes() {
        for value in [
            json!({"choices":[{"finish_reason":"length","message":{"content":"partial"}}]}),
            json!({"choices":[{"finish_reason":"stop","message":{"content":""}}]}),
        ] {
            assert!(Reply::parse(&ApiProtocol::OpenAiChat, &value).is_err());
        }
        assert!(
            Reply::parse(
                &ApiProtocol::OpenAiResponses,
                &json!({"status":"incomplete","output":[]})
            )
            .is_err()
        );
    }

    #[test]
    fn successful_tool_reply_produces_a_complete_anthropic_stream() {
        let reply = Reply::parse(&ApiProtocol::OpenAiChat,&json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{"id":"call-7","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"a.txt\"}"}}]}}],"usage":{"prompt_tokens":11,"completion_tokens":8}})).unwrap();
        let output = reply.anthropic("requested-model");
        assert_eq!(output["stop_reason"], "tool_use");
        assert_eq!(output["content"][0]["id"], "call-7");
        let events = stream(&ApiProtocol::Anthropic, &output);
        assert!(events.contains("input_json_delta"));
        assert!(events.ends_with("data: {\"type\":\"message_stop\"}\n\n"));
    }
}
