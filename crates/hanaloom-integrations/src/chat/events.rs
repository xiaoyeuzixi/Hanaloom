use hanaloom_core::AppError;
use serde_json::{Value, json};

pub(super) use hanaloom_core::AgentAdapter as Format;

pub(super) struct Decoder {
    format: Format,
    sequence: u32,
    replied: bool,
    final_assistant: bool,
    text_buffer: String,
    pending_edits: std::collections::HashMap<String, Vec<String>>,
}

pub(super) fn exit_code(item: &Value) -> Option<i64> {
    item["exit_code"]
        .as_i64()
        .or_else(|| item["exitCode"].as_i64())
}

/// 进度与文件归属用同一份回执判断，避免把失败的写入计为交付。
pub(super) fn tool_failed(item: &Value) -> bool {
    matches!(
        item["status"].as_str(),
        Some("failed" | "error" | "cancelled" | "canceled")
    ) || item["success"] == false
        || item["is_error"] == true
        || item["isError"] == true
        || item["error"].is_object()
        || item["error"].as_str().is_some_and(|s| !s.is_empty())
        || item["result"]["isError"] == true
        || exit_code(item).is_some_and(|code| code != 0)
}

/// 路径只取自文件编辑工具的结构化参数。消息正文、命令文本和读文件事件没有归属证明。
pub(super) fn edited_paths(format: Format, event: &Value) -> Vec<String> {
    let mut paths = vec![];
    let mut tool = |name: Option<&str>, input: &Value| {
        let Some(name) = name else { return };
        let name = name.to_ascii_lowercase();
        if name == "apply_patch" {
            if let Some(patch) = input.as_str().or_else(|| {
                ["patch", "input", "patchText"]
                    .iter()
                    .find_map(|key| input[key].as_str())
            }) {
                for line in patch.lines() {
                    if let Some(path) = [
                        "*** Update File: ",
                        "*** Add File: ",
                        "*** Delete File: ",
                        "*** Move to: ",
                    ]
                    .iter()
                    .find_map(|prefix| line.strip_prefix(prefix))
                    {
                        paths.push(path.to_owned());
                    }
                }
            }
        } else if (name == "str_replace_editor"
            && matches!(
                input["command"].as_str(),
                Some("create" | "str_replace" | "insert")
            ))
            || [
                "write",
                "edit",
                "multiedit",
                "write_file",
                "edit_file",
                "writefile",
                "replace",
                "replace_in_file",
                "create_file",
                "str_replace",
                "update_file",
            ]
            .contains(&name.as_str())
        {
            for field in ["file_path", "filePath", "path", "filename", "target_file"] {
                if let Some(path) = input[field].as_str() {
                    paths.push(path.to_owned());
                    break;
                }
            }
        }
    };
    match format {
        Format::Codex
            if event["type"] == "item.completed"
                && event["item"]["type"] == "file_change"
                && !tool_failed(&event["item"]) =>
        {
            if let Some(files) = event["item"]["changes"].as_array() {
                paths.extend(
                    files
                        .iter()
                        .filter_map(|v| v["path"].as_str().map(str::to_owned)),
                );
            }
        }
        Format::Claude | Format::Qwen | Format::CodeBuddy if event["type"] == "assistant" => {
            for block in event["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] == "tool_use" {
                    tool(block["name"].as_str(), &block["input"]);
                }
            }
        }
        Format::Native | Format::Pi | Format::Gemini
            if matches!(
                event["type"].as_str(),
                Some("tool_call" | "tool_use" | "tool_execution_start")
            ) =>
        {
            let name = ["name", "tool", "toolName", "tool_name"]
                .iter()
                .find_map(|k| event[k].as_str());
            for field in ["arguments", "args", "input", "parameters"] {
                tool(name, &event[field]);
            }
        }
        Format::OpenCode if event["type"] == "tool_use" => {
            tool(
                event["part"]["tool"].as_str(),
                &event["part"]["state"]["input"],
            );
        }
        _ => (),
    }
    paths
}

impl Decoder {
    pub fn reply_preview(&self) -> &str {
        match self.format {
            Format::Gemini => &self.text_buffer,
            _ => "",
        }
    }

    pub fn confirmed_edits(&mut self, event: &Value) -> Vec<String> {
        if matches!(self.format, Format::Native | Format::Pi | Format::Gemini) {
            let Some(id) = ["callId", "toolCallId", "tool_id"]
                .iter()
                .find_map(|k| event[k].as_str())
            else {
                return vec![];
            };
            if matches!(
                event["type"].as_str(),
                Some("tool_result" | "tool_execution_end")
            ) {
                let paths = self.pending_edits.remove(id).unwrap_or_default();
                return if tool_failed(event) { vec![] } else { paths };
            }
            let paths = edited_paths(self.format, event);
            if !paths.is_empty() {
                self.pending_edits.insert(id.to_owned(), paths);
            }
            return vec![];
        }
        if matches!(
            self.format,
            Format::Claude | Format::CodeBuddy | Format::Qwen
        ) {
            let mut completed = Vec::new();
            for block in event["message"]["content"].as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("tool_use") if let Some(id) = block["id"].as_str() => {
                        let single = json!({"type":"assistant","message":{"content":[block]}});
                        let paths = edited_paths(self.format, &single);
                        if !paths.is_empty() {
                            self.pending_edits.insert(id.into(), paths);
                        }
                    }
                    Some("tool_result") if let Some(id) = block["tool_use_id"].as_str() => {
                        if let Some(paths) = self.pending_edits.remove(id)
                            && !tool_failed(block)
                        {
                            completed.extend(paths);
                        }
                    }
                    _ => (),
                }
            }
            return completed;
        }
        edited_paths(self.format, event)
    }
    pub fn new(format: Format) -> Self {
        Self {
            format,
            sequence: 0,
            replied: false,
            final_assistant: false,
            text_buffer: String::new(),
            pending_edits: Default::default(),
        }
    }

    fn reply(&mut self, text: String) -> Option<Value> {
        if text.trim().is_empty() {
            return None;
        }
        self.sequence += 1;
        self.replied = true;
        Some(
            json!({"type":"item.completed","item":{"id":format!("reply-{}",self.sequence),"type":"agent_message","text":text}}),
        )
    }

    // Kimi print 不发结束事件：仅完整、无待执行工具的 assistant + 成功退出才可结束。
    pub fn completed_on_exit(&self) -> bool {
        matches!(self.format, Format::Kimi) && self.final_assistant
    }

    // 各工具按自己的正式协议判定结束，不能把中间文字或空退出当成成功。
    pub fn convert(&mut self, event: Value) -> Result<Option<Value>, AppError> {
        let kind = event["type"].as_str().unwrap_or("");
        let text = |content: &Value| -> String {
            content
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter(|v| v["type"] == "text")
                        .filter_map(|v| v["text"].as_str())
                        .collect()
                })
                .unwrap_or_default()
        };
        let done = || Some(json!({"type":"turn.completed"}));
        let failed = || {
            if crate::accounts::quota_error(&event)
                || event
                    .get("reason")
                    .is_some_and(crate::accounts::quota_error)
            {
                return AppError::new("account_empty", "当前账号额度已用尽。");
            }
            let detail = [
                event.pointer("/error/data/message"),
                event.pointer("/error/message"),
                event.get("error"),
                event.get("message"),
                event.pointer("/message/errorMessage"),
                event.get("errors"),
                event.pointer("/reason/error/message"),
                event.pointer("/reason/message"),
                event.pointer("/reason/error"),
                event.get("reason"),
                event.get("text"),
                event.get("finishReason"),
                event.get("result"),
                event.pointer("/data/message"),
                event.get("subtype"),
            ]
            .into_iter()
            .flatten()
            .find(|v| !v.is_null() && **v != json!(""))
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            })
            .unwrap_or_default();
            // 原生 CLI 的终止事件也可能直接携带网关状态，不让它退化为无法恢复的通用退出。
            let status = [
                "/error/status",
                "/error/statusCode",
                "/reason/error/status",
                "/statusCode",
            ]
            .iter()
            .filter_map(|path| event.pointer(path)?.as_u64())
            .next()
            .or_else(|| {
                let (code, body) = detail
                    .trim()
                    .strip_prefix("HTTP ")
                    .unwrap_or(detail.trim())
                    .split_once(':')?;
                let body = serde_json::from_str::<Value>(body).ok()?;
                (body.get("error").is_some() || body["type"] == "upstream_error")
                    .then(|| code.parse().ok())
                    .flatten()
            });
            if let Some(code @ (408 | 500 | 502 | 503 | 504)) = status {
                return AppError::new(
                    &format!("http_{code}"),
                    &format!("上游模型服务返回 HTTP {code}。"),
                );
            }
            AppError::new("agent_failed", &format!("Agent 返回失败状态。{detail}"))
        };
        Ok(match self.format {
            Format::Native
                if kind == "final"
                    && event.pointer("/reason/kind").and_then(Value::as_str)
                        != Some("completed") =>
            {
                return Err(failed());
            }
            Format::Native | Format::Codex => Some(event),
            Format::Claude | Format::Qwen | Format::CodeBuddy => match kind {
                "system" if event["subtype"] == "init" => Some(json!({"type":"turn.started"})),
                "assistant" => self.reply(text(&event["message"]["content"])),
                "result" => {
                    if event["is_error"] == true
                        || event["subtype"].as_str().is_some_and(|s| s != "success")
                    {
                        return Err(failed());
                    }
                    if !self.replied {
                        Some(
                            json!({"type":"final","reason":{"kind":"completed"},"text":event["result"].as_str().unwrap_or("")}),
                        )
                    } else {
                        done()
                    }
                }
                "error" => return Err(failed()),
                _ => None,
            },
            Format::Pi => match kind {
                "message_end" if event["message"]["role"] == "assistant" => {
                    if matches!(
                        event["message"]["stopReason"].as_str(),
                        Some("error" | "aborted")
                    ) {
                        return Err(failed());
                    }
                    self.reply(text(&event["message"]["content"]))
                }
                "agent_end" => done(),
                "error" => return Err(failed()),
                _ => None,
            },
            Format::OpenCode => match kind {
                "text" => self.reply(event["part"]["text"].as_str().unwrap_or("").into()),
                "step_finish" if event["part"]["reason"] == "stop" => done(),
                "error" => return Err(failed()),
                _ => None,
            },
            Format::Copilot => match kind {
                "tool.execution_start" => Some(json!({"type":"tool_call"})),
                "tool.execution_complete" => Some(json!({"type":"tool_result"})),
                "assistant.turn_start" => Some(json!({"type":"status"})),
                "assistant.message" => {
                    self.reply(event["data"]["content"].as_str().unwrap_or("").into())
                }
                "result" if event["exitCode"] == 0 => done(),
                "result" => return Err(failed()),
                "session.error" => return Err(failed()),
                _ => None,
            },
            Format::Kimi => {
                if kind == "error" {
                    return Err(failed());
                }
                match event["role"].as_str() {
                    Some("assistant") => {
                        self.final_assistant =
                            event["tool_calls"].as_array().is_none_or(|v| v.is_empty())
                                && event["content"]
                                    .as_str()
                                    .is_some_and(|v| !v.trim().is_empty());
                        self.reply(event["content"].as_str().unwrap_or("").into())
                    }
                    Some("tool") => {
                        self.final_assistant = false;
                        None
                    }
                    _ => None,
                }
            }
            Format::ZCode => match kind {
                "result" => {
                    if !matches!(
                        event.pointer("/projection/status").and_then(Value::as_str),
                        Some("idle" | "completed")
                    ) || event["response"]
                        .as_str()
                        .is_none_or(|s| s.trim().is_empty())
                    {
                        return Err(AppError::new(
                            "zcode_result",
                            "ZCode 没有返回已完成的非空答复。",
                        ));
                    }
                    Some(
                        json!({"type":"final","reason":{"kind":"completed"},"text":event["response"]}),
                    )
                }
                "error" => return Err(failed()),
                _ => None,
            },
            Format::Cline => match kind {
                "run_result" => {
                    if event["finishReason"] != "completed" {
                        return Err(failed());
                    }
                    let result = event["text"].as_str().unwrap_or("");
                    // Cline 的提交工具给公开答复包一层回执，只在与本次工具原文相符时去除。
                    let answer = [
                        "Submission recorded (verified): ",
                        "Submission recorded (unverified): ",
                    ]
                    .iter()
                    .find_map(|prefix| result.strip_prefix(prefix))
                    .filter(|s| !s.is_empty() && *s == self.text_buffer)
                    .unwrap_or(result);
                    Some(json!({"type":"final","reason":{"kind":"completed"},"text":answer}))
                }
                "run_aborted" | "error" => return Err(failed()),
                "agent_event" => {
                    let inner = &event["event"];
                    if inner["type"] == "content_start"
                        && inner["contentType"] == "tool"
                        && inner["toolName"] == "submit_and_exit"
                    {
                        self.text_buffer = inner["input"]["summary"]
                            .as_str()
                            .unwrap_or_default()
                            .into();
                    }
                    Some(json!({"type":"status"}))
                }
                _ => None,
            },
            Format::Gemini => match kind {
                "message" if event["role"] == "assistant" => {
                    let value = event["content"].as_str().unwrap_or("");
                    if event["delta"] == true {
                        self.text_buffer.push_str(value);
                    } else {
                        self.text_buffer = value.into();
                    }
                    None
                }
                "result" => {
                    if event["status"] != "success" {
                        return Err(failed());
                    }
                    Some(
                        json!({"type":"final","reason":{"kind":"completed"},"text":std::mem::take(&mut self.text_buffer)}),
                    )
                }
                "error" if event["severity"] != "warning" => return Err(failed()),
                _ => None,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_tool_results_do_not_confirm_file_edits() {
        let mut decoder = Decoder::new(Format::Native);
        let start =
            json!({"type":"tool_call","callId":"a","tool":"write","input":{"path":"page.html"}});
        for failure in [
            json!({"status":"failed"}),
            json!({"exitCode":1}),
            json!({"success":false}),
            json!({"is_error":true}),
            json!({"error":"write failed"}),
        ] {
            decoder.confirmed_edits(&start);
            let mut end = failure;
            end["type"] = json!("tool_result");
            end["callId"] = json!("a");
            assert!(decoder.confirmed_edits(&end).is_empty());
        }
        decoder.confirmed_edits(&start);
        assert_eq!(
            decoder.confirmed_edits(&json!({"type":"tool_result","callId":"a","exitCode":0})),
            ["page.html"]
        );
    }

    #[test]
    fn upstream_status_is_recoverable_but_a_task_message_is_not() {
        let mut decoder = Decoder::new(Format::Native);
        let failure = |message: &str| json!({"type":"final","reason":{"kind":"error","error":{"message":message}}});
        let error = decoder
            .convert(failure(
                r#"502: {"message":"connection details","type":"upstream_error"}"#,
            ))
            .unwrap_err();
        assert_eq!(error.code, "http_502");
        assert!(!error.message.contains("connection details"));
        for text in [
            "502: 文件校验未通过",
            "任务要求检查 HTTP 502",
            r#"401: {"error":"auth"}"#,
        ] {
            assert!(
                !decoder
                    .convert(failure(text))
                    .unwrap_err()
                    .model_connection_failed()
            );
        }
        let event = json!({"type":"error","error":{"status":503,"message":"overload"}});
        assert_eq!(
            Decoder::new(Format::Pi).convert(event).unwrap_err().code,
            "http_503"
        );
    }
    #[test]
    fn kimi_requires_a_final_assistant_without_pending_tool_calls() {
        let mut decoder = Decoder::new(Format::Kimi);
        assert!(!decoder.completed_on_exit());
        decoder
            .convert(json!({"role":"assistant","content":"working","tool_calls":[{"id":"a"}]}))
            .unwrap();
        assert!(!decoder.completed_on_exit());
        decoder
            .convert(json!({"role":"tool","content":"done"}))
            .unwrap();
        assert!(!decoder.completed_on_exit());
        decoder
            .convert(json!({"role":"assistant","content":"final answer"}))
            .unwrap();
        assert!(decoder.completed_on_exit());
        assert!(
            decoder
                .convert(json!({"type":"error","message":"failed after output"}))
                .is_err()
        );
    }

    #[test]
    fn cline_unwraps_only_the_public_answer_observed_in_its_submission() {
        let mut decoder = Decoder::new(Format::Cline);
        let answer = r#"{"status":"ok"}"#;
        let receipt = format!("Submission recorded (verified): {answer}");
        let done = json!({"type":"run_result","finishReason":"completed","text":receipt});
        assert_eq!(
            decoder.convert(done.clone()).unwrap().unwrap()["text"],
            receipt
        );
        decoder
            .convert(
                json!({"type":"agent_event","event":{"type":"content_start","contentType":"tool",
            "toolName":"submit_and_exit","input":{"summary":answer,"verified":true}}}),
            )
            .unwrap();
        assert_eq!(decoder.convert(done).unwrap().unwrap()["text"], answer);
    }

    #[test]
    fn long_cline_submissions_and_gemini_deltas_retain_the_full_answer() {
        let chunk = "核对".repeat(50_000);
        let answer = format!("{chunk}{chunk}完成");
        let mut cline = Decoder::new(Format::Cline);
        cline
            .convert(json!({"type":"agent_event","event":{
                "type":"content_start","contentType":"tool","toolName":"submit_and_exit",
                "input":{"summary":answer}
            }}))
            .unwrap();
        let result = cline
            .convert(json!({"type":"run_result","finishReason":"completed",
                "text":format!("Submission recorded (verified): {answer}")}))
            .unwrap()
            .unwrap();
        assert!(result["text"] == answer);

        let mut gemini = Decoder::new(Format::Gemini);
        for content in [chunk.as_str(), chunk.as_str(), "完成"] {
            gemini
                .convert(
                    json!({"type":"message","role":"assistant","delta":true,"content":content}),
                )
                .unwrap();
        }
        assert!(gemini.reply_preview() == answer);
        let result = gemini
            .convert(json!({"type":"result","status":"success"}))
            .unwrap()
            .unwrap();
        assert!(result["text"] == answer);
    }

    #[test]
    fn cline_and_gemini_require_successful_results() {
        let mut cline = Decoder::new(Format::Cline);
        assert!(
            cline
                .convert(json!({"type":"run_result","finishReason":"aborted","text":"partial"}))
                .is_err()
        );
        assert_eq!(
            cline
                .convert(json!({"type":"run_result","finishReason":"completed","text":"final"}))
                .unwrap()
                .unwrap()["text"],
            "final"
        );
        let mut gemini = Decoder::new(Format::Gemini);
        for content in ["Hello", " world"] {
            assert!(
                gemini
                    .convert(
                        json!({"type":"message","role":"assistant","content":content,"delta":true})
                    )
                    .unwrap()
                    .is_none()
            );
        }
        assert!(!gemini.completed_on_exit());
        assert_eq!(
            gemini
                .convert(json!({"type":"result","status":"success"}))
                .unwrap()
                .unwrap()["text"],
            "Hello world"
        );
        assert!(
            gemini
                .convert(json!({"type":"result","status":"error"}))
                .is_err()
        );
    }
    #[test]
    fn copilot_requires_its_success_result_and_rejects_failure() {
        let mut decoder = Decoder::new(Format::Copilot);
        let started = json!({"type":"tool.execution_start","data":{"toolName":"view","arguments":{"path":"test.txt"}}});
        assert_eq!(
            decoder.convert(started).unwrap().unwrap()["type"],
            "tool_call"
        );
        let failed_tool = json!({"type":"tool.execution_complete","data":{"success":false,"result":{"error":"文件不存在"}}});
        assert_eq!(
            decoder.convert(failed_tool).unwrap().unwrap()["type"],
            "tool_result"
        );
        assert!(!decoder.completed_on_exit());
        assert!(
            decoder
                .convert(json!({"type":"session.shutdown"}))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            decoder
                .convert(json!({"type":"result","exitCode":0}))
                .unwrap()
                .unwrap()["type"],
            "turn.completed"
        );
        assert!(
            decoder
                .convert(json!({"type":"result","exitCode":1}))
                .is_err()
        );
        assert!(decoder.convert(json!({"type":"result"})).is_err());
    }
    #[test]
    fn claude_text_followed_by_error_is_never_a_completed_turn() {
        let mut decoder = Decoder::new(Format::Claude);
        assert!(decoder.convert(json!({"type":"assistant","message":{"content":[{"type":"text","text":"partial"}]}})).unwrap().is_some());
        assert!(
            decoder
                .convert(
                    json!({"type":"result","subtype":"error_during_execution","is_error":true})
                )
                .is_err()
        );
    }
}
