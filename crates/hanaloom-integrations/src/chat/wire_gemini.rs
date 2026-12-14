use hanaloom_core::AppError;
use serde_json::{Value, json};

fn unsupported(field: &str) -> AppError {
    AppError::new(
        "route_gemini",
        &format!("Gemini 请求字段 {field} 无法转换为当前服务协议。"),
    )
}

/// Gemini 的工具结果可能没有 ID，仅允许按未消费的同名调用顺序配对。
pub(super) fn to_chat(input: &Value) -> Result<Value, AppError> {
    let mut messages = Vec::new();
    let mut pending = Vec::<(String, String)>::new();
    let mut sequence = 0;
    if let Some(system) = input.get("systemInstruction") {
        let mut parts = Vec::new();
        for part in system["parts"]
            .as_array()
            .ok_or_else(|| unsupported("systemInstruction.parts"))?
        {
            parts.push(
                part["text"]
                    .as_str()
                    .ok_or_else(|| unsupported("systemInstruction.parts.text"))?,
            );
        }
        messages.push(json!({"role":"system","content":parts.join("\n")}));
    }
    for content in input["contents"]
        .as_array()
        .ok_or_else(|| unsupported("contents"))?
    {
        let role = match content["role"].as_str() {
            Some("model") => "assistant",
            Some("user") | None => "user",
            _ => return Err(unsupported("contents.role")),
        };
        let mut blocks = Vec::new();
        let mut calls = Vec::new();
        let mut results = Vec::new();
        for part in content["parts"]
            .as_array()
            .ok_or_else(|| unsupported("contents.parts"))?
        {
            // CLI 给合成历史补的占位签名不含推理状态；真实签名仍不能跨协议丢弃。
            let synthetic = part["thoughtSignature"] == "skip_thought_signature_validator";
            if (part.get("thoughtSignature").is_some() || part["thought"] == true) && !synthetic {
                return Err(unsupported("thought/thoughtSignature"));
            }
            if synthetic && part["thought"] == true {
                continue;
            }
            if let Some(text) = part["text"].as_str() {
                blocks.push(json!({"type":"text","text":text}));
            } else if let Some(data) = part.get("inlineData") {
                let mime = data["mimeType"]
                    .as_str()
                    .ok_or_else(|| unsupported("inlineData.mimeType"))?;
                if !mime.starts_with("image/") {
                    return Err(unsupported("非图片 inlineData"));
                }
                let data = data["data"]
                    .as_str()
                    .ok_or_else(|| unsupported("inlineData.data"))?;
                blocks.push(json!({"type":"image_url","image_url":{"url":format!("data:{mime};base64,{data}")}}));
            } else if let Some(call) = part.get("functionCall") {
                if role != "assistant" {
                    return Err(unsupported("functionCall.role"));
                }
                let name = call["name"]
                    .as_str()
                    .ok_or_else(|| unsupported("functionCall.name"))?;
                if !call["args"].is_object() {
                    return Err(unsupported("functionCall.args"));
                }
                sequence += 1;
                let id = call["id"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("gemini-call-{sequence}"));
                pending.push((name.into(), id.clone()));
                calls.push(json!({"id":id,"type":"function","function":{"name":name,"arguments":call["args"].to_string()}}));
            } else if let Some(result) = part.get("functionResponse") {
                let name = result["name"]
                    .as_str()
                    .ok_or_else(|| unsupported("functionResponse.name"))?;
                let id = result["id"].as_str();
                let position = pending
                    .iter()
                    .position(|(n, i)| n == name && id.is_none_or(|id| id == i))
                    .ok_or_else(|| unsupported("functionResponse 调用配对"))?;
                let (_, id) = pending.remove(position);
                if !result["response"].is_object() {
                    return Err(unsupported("functionResponse.response"));
                }
                results.push(json!({"role":"tool","tool_call_id":id,"content":result["response"].to_string()}));
            } else {
                return Err(unsupported("contents.parts 内容类型"));
            }
        }
        messages.extend(results);
        if !blocks.is_empty() || !calls.is_empty() {
            let mut message = json!({"role":role,"content":blocks});
            if !calls.is_empty() {
                message["tool_calls"] = json!(calls);
            }
            messages.push(message);
        }
    }
    let mut output = json!({"messages":messages});
    let mut tools = Vec::new();
    if let Some(groups) = input.get("tools") {
        for group in groups.as_array().ok_or_else(|| unsupported("tools"))? {
            for function in group["functionDeclarations"]
                .as_array()
                .ok_or_else(|| unsupported("tools.functionDeclarations"))?
            {
                let parameters = function
                    .get("parametersJsonSchema")
                    .or_else(|| function.get("parameters"))
                    .cloned()
                    .unwrap_or(json!({"type":"object","properties":{}}));
                tools.push(json!({"type":"function","function":{"name":function["name"],"description":function["description"].as_str().unwrap_or(""),"parameters":parameters}}));
            }
        }
    }
    if !tools.is_empty() {
        output["tools"] = json!(tools);
    }
    for (source, target) in [
        ("temperature", "temperature"),
        ("topP", "top_p"),
        ("maxOutputTokens", "max_tokens"),
    ] {
        if let Some(value) = input["generationConfig"].get(source) {
            output[target] = value.clone();
        }
    }
    if let Some(config) = input.get("toolConfig").filter(|v| !v.is_null()) {
        let fields = config
            .as_object()
            .ok_or_else(|| unsupported("toolConfig"))?;
        if fields.keys().any(|key| key != "functionCallingConfig") {
            return Err(unsupported("toolConfig 扩展字段"));
        }
        if let Some(calling) = config.get("functionCallingConfig") {
            let fields = calling
                .as_object()
                .ok_or_else(|| unsupported("functionCallingConfig"))?;
            if fields.keys().any(|key| key != "mode") {
                return Err(unsupported("functionCallingConfig 限定工具"));
            }
            output["tool_choice"] = json!(match calling["mode"].as_str() {
                None | Some("MODE_UNSPECIFIED" | "AUTO") => "auto",
                Some("NONE") => "none",
                Some("ANY") => "required",
                _ => return Err(unsupported("functionCallingConfig.mode")),
            });
        }
    }
    // 未实现的结构化响应不能默默降为自由文本。
    if input["generationConfig"].get("responseSchema").is_some() {
        return Err(unsupported("generationConfig.responseSchema"));
    }
    Ok(output)
}

pub(super) fn reply(reply: &super::wire::Reply, model: &str) -> Value {
    let mut parts = Vec::new();
    if !reply.text.is_empty() {
        parts.push(json!({"text":reply.text}));
    }
    for call in &reply.calls {
        parts.push(json!({"functionCall":{"id":call["id"],"name":call["function"]["name"],"args":serde_json::from_str::<Value>(call["function"]["arguments"].as_str().unwrap_or("{}")).unwrap_or(json!({}))}}));
    }
    json!({"candidates":[{"content":{"role":"model","parts":parts},"finishReason":"STOP","index":0}],"modelVersion":model,"usageMetadata":{"promptTokenCount":reply.input_tokens,"candidatesTokenCount":reply.output_tokens,"totalTokenCount":reply.input_tokens+reply.output_tokens}})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_history_keeps_tool_calls_without_accepting_real_signatures() {
        let mut request = json!({"contents":[
            {"role":"model","parts":[{"text":"Synthetic startup","thought":true,"thoughtSignature":"skip_thought_signature_validator"}]},
            {"role":"model","parts":[{"functionCall":{"id":"call-1","name":"read","args":{}},"thoughtSignature":"skip_thought_signature_validator"}]},
            {"role":"user","parts":[{"functionResponse":{"id":"call-1","name":"read","response":{"text":"read result"}}}]}
        ]});
        let chat = to_chat(&request).unwrap();
        assert_eq!(chat["messages"].as_array().unwrap().len(), 2);
        assert_eq!(chat["messages"][0]["tool_calls"][0]["id"], "call-1");
        assert_eq!(chat["messages"][1]["tool_call_id"], "call-1");
        request["contents"][1]["parts"][0]["thoughtSignature"] = json!("opaque-real-signature");
        assert!(
            to_chat(&request)
                .unwrap_err()
                .message
                .contains("thoughtSignature")
        );
    }

    #[test]
    fn tool_selection_preserves_modes_and_rejects_untranslated_constraints() {
        let mut request = json!({"contents":[{"parts":[{"text":"read"}]}],"toolConfig":{"functionCallingConfig":{"mode":"AUTO"}}});
        for (mode, choice) in [("AUTO", "auto"), ("NONE", "none"), ("ANY", "required")] {
            request["toolConfig"]["functionCallingConfig"]["mode"] = json!(mode);
            assert_eq!(to_chat(&request).unwrap()["tool_choice"], choice);
        }
        request["toolConfig"]["functionCallingConfig"]["allowedFunctionNames"] = json!(["read"]);
        assert!(to_chat(&request).unwrap_err().message.contains("限定工具"));
    }
    #[test]
    fn tool_pairing_preserves_ids_and_rejects_unknown_results() {
        let mut request = json!({"contents":[{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"test"}}}]},{"role":"user","parts":[{"functionResponse":{"name":"read","response":{"content":"value"}}}]}]});
        let chat = to_chat(&request).unwrap();
        assert_eq!(
            chat["messages"][0]["tool_calls"][0]["id"],
            chat["messages"][1]["tool_call_id"]
        );
        request["contents"][1]["parts"][0]["functionResponse"]["name"] = json!("other");
        assert!(to_chat(&request).is_err());
        assert!(to_chat(&json!({"contents":[{"parts":[{"videoMetadata":{}}]}]})).is_err());
    }
}
