use super::{Failure, Progress, StatusCode, Value, json, transport_error};
use std::collections::BTreeMap;

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct Reply {
    text: String,
    calls: BTreeMap<u64, Call>,
    implicit_index: bool,
    finish: Value,
    usage: Value,
    advanced: bool,
}

fn invalid(reason: &str) -> Failure {
    Failure::new(
        StatusCode::BAD_GATEWAY,
        "route_stream_format",
        &format!("模型流式回复{reason}，未执行本次工具调用。"),
        false,
    )
}

/// 兼容服务有时先给 HTTP 200，再以 SSE 错误帧结束。转换中的调用尚未发给 CLI，
/// 可以丢弃残片，用原请求重连。明确拒绝时不能反复消耗额度，服务原文也不写进日志。
fn service_error(error: &Value) -> Failure {
    let number = ["status", "status_code", "statusCode", "code"]
        .iter()
        .find_map(|key| {
            error[key]
                .as_u64()
                .or_else(|| error[key].as_str()?.parse().ok())
        });
    let details = error.to_string().to_lowercase();
    let has = |labels: &[&str]| labels.iter().any(|label| details.contains(label));
    let refusal = if crate::accounts::quota_error(error)
        || number == Some(402)
        || has(&[
            "insufficient_quota",
            "insufficient_balance",
            "insufficient balance",
            "billing_hard_limit",
            "额度不足",
            "余额不足",
        ]) {
        Some("被拒绝，服务报告额度不足")
    } else if matches!(number, Some(401 | 403))
        || has(&[
            "invalid_api_key",
            "invalid api key",
            "authentication_error",
            "permission_denied",
            "unauthorized",
            "forbidden",
            "认证失败",
            "无权访问",
        ])
    {
        Some("被拒绝，请检查当前服务的认证和模型权限")
    } else if has(&[
        "context_length",
        "context length",
        "too many tokens",
        "上下文过长",
        "maximum context",
    ]) {
        Some("超过服务上下文限制")
    } else if has(&[
        "content_filter",
        "content_policy",
        "safety_policy",
        "moderation_blocked",
        "内容审核",
    ]) {
        Some("被服务的内容策略拒绝")
    } else if matches!(number, Some(400..=499)) && !matches!(number, Some(408 | 429))
        || has(&[
            "invalid_request",
            "invalid_parameter",
            "model_not_found",
            "unsupported",
            "不支持当前",
            "参数错误",
        ])
    {
        Some("被拒绝，请检查模型和请求参数")
    } else {
        None
    };
    if let Some(reason) = refusal {
        return invalid(reason);
    }
    let cause = match number {
        Some(408 | 504 | 524) => "上游超时",
        Some(429 | 529) => "上游限流或繁忙",
        _ if has(&["timeout", "timed out", "超时"]) => "上游超时",
        _ if has(&["overloaded", "rate_limit", "capacity", "限流"]) => "上游限流或繁忙",
        _ => "服务端错误",
    };
    Failure::new(
        StatusCode::BAD_GATEWAY,
        "route_incomplete",
        &format!("模型流式回复收到{cause}，未执行本次工具调用。"),
        true,
    )
}

impl Reply {
    // 只在结束后把完整调用交给下游。上游可能交错发送多个工具，或把用量放在最后一个空 choices 中。
    fn push(&mut self, line: &[u8]) -> Result<bool, Failure> {
        let Some(data) = line.trim_ascii().strip_prefix(b"data:") else {
            return Ok(false);
        };
        let data = data.trim_ascii();
        if data.is_empty() {
            return Ok(false);
        }
        if data == b"[DONE]" {
            return Ok(true);
        }
        let chunk: Value = serde_json::from_slice(data).map_err(|e| {
            if e.is_eof() {
                Failure::new(
                    StatusCode::BAD_GATEWAY,
                    "route_incomplete",
                    "模型流式回复在 JSON 片段中断，未执行本次工具调用。",
                    true,
                )
            } else {
                invalid("含有无效的 JSON 片段")
            }
        })?;
        if !chunk["error"].is_null() {
            return Err(service_error(&chunk["error"]));
        }
        if chunk["usage"].is_object() {
            self.usage = chunk["usage"].clone();
        }
        let choice = &chunk["choices"][0];
        let reason = &choice["finish_reason"];
        // 有些兼容服务以空字符串占位。它不表示结束，也不能覆盖已经确认的截断或拒绝。
        if !reason.is_null() && !reason.as_str().is_some_and(|s| s.trim().is_empty()) {
            if !reason.is_string() {
                return Err(invalid("的结束标记格式无效"));
            }
            if !self.finish.is_null() && self.finish != *reason {
                return Err(invalid("的结束标记互相冲突"));
            }
            self.advanced |= self.finish.is_null();
            self.finish = reason.clone();
        }
        let delta = &choice["delta"];
        // 只判断是否还有内容到达，不收集或回传思考过程。
        self.advanced |= ["content", "reasoning_content", "reasoning", "refusal"]
            .iter()
            .any(|key| delta[*key].as_str().is_some_and(|s| !s.is_empty()));
        self.text
            .push_str(delta["content"].as_str().unwrap_or_default());
        if delta["tool_calls"].is_null() {
            return Ok(false);
        }
        let parts = delta["tool_calls"]
            .as_array()
            .ok_or_else(|| invalid("的调用列表格式无效"))?;
        for part in parts {
            // 只有整次回复能确定仅有一项调用时才能兼容缺失的下标。
            let index = if part["index"].is_null() {
                if parts.len() != 1 || self.calls.len() > 1 {
                    return Err(invalid("的并行调用缺少序号"));
                }
                self.implicit_index = true;
                self.calls.keys().next().copied().unwrap_or(0)
            } else {
                part["index"]
                    .as_u64()
                    .ok_or_else(|| invalid("的调用序号无效"))?
            };
            if self.implicit_index && !self.calls.is_empty() && !self.calls.contains_key(&index) {
                return Err(invalid("无法确定并行调用的归属"));
            }
            let call = self.calls.entry(index).or_default();
            if let Some(id) = part["id"].as_str().filter(|s| !s.is_empty()) {
                if !call.id.is_empty() && call.id != id {
                    return Err(invalid("的同一序号对应了不同调用"));
                }
                self.advanced |= call.id.is_empty();
                call.id = id.to_owned();
            }
            let name = part["function"]["name"].as_str().unwrap_or_default();
            if !name.is_empty() && call.name != name {
                self.advanced = true;
                call.name.push_str(name);
            }
            let args = part["function"]["arguments"].as_str().unwrap_or_default();
            self.advanced |= !args.is_empty();
            call.arguments.push_str(args);
        }
        Ok(false)
    }

    fn finish(self) -> Result<Value, Failure> {
        if self.finish.is_null() {
            return Err(Failure::new(
                StatusCode::BAD_GATEWAY,
                "route_incomplete",
                "模型流式回复在结束标记之前中断，未执行本次工具调用。",
                true,
            ));
        }
        // 与完整 JSON 共用 wire::Reply 的调用校验。
        let calls: Vec<_> = self.calls.into_values().map(|call| {
            json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments}})
        }).collect();
        Ok(
            json!({"choices":[{"finish_reason":self.finish,"message":{"content":self.text,"tool_calls":calls}}],"usage":self.usage}),
        )
    }
}

pub(super) async fn read(
    mut response: reqwest::Response,
    progress: &Progress,
    idle: std::time::Duration,
) -> Result<Value, Failure> {
    let mut line = Vec::new();
    let mut reply = Reply::default();
    let mut published = 0;
    let mut next = std::time::Instant::now();
    // HTTP 层读到保活注释也会重置超时。兼容路由尚未把调用交给 CLI，
    // 按实际增量沿用原来的空闲时限和同一个重连预算，避免无限等心跳。
    let mut deadline = tokio::time::Instant::now() + idle;
    loop {
        let stalled = || {
            Failure::new(
                StatusCode::GATEWAY_TIMEOUT,
                "network_timeout",
                "模型流式回复长时间没有新内容，本机等待超时。未执行本次工具调用。",
                true,
            )
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(stalled());
        }
        let Some(chunk) = tokio::time::timeout_at(deadline, response.chunk())
            .await
            .map_err(|_| stalled())?
            .map_err(|e| transport_error(e, "接收回复时"))?
        else {
            break;
        };
        // 每行处理后复用缓冲区。心跳、重复字段和已处理的帧不占用后续回复的空间。
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            line.try_reserve(part.len())
                .map_err(|_| invalid("接收时本机内存不足"))?;
            line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                if reply.push(&line)? {
                    return reply.finish();
                }
                // 只预览公开正文，工具参数必须完整校验后才交给 CLI。
                if reply.text.len() > published && std::time::Instant::now() >= next {
                    progress.preview(&reply.text);
                    published = reply.text.len();
                    next = std::time::Instant::now() + std::time::Duration::from_millis(120);
                }
                line.clear();
            }
        }
        if std::mem::take(&mut reply.advanced) {
            deadline = tokio::time::Instant::now() + idle;
        }
    }
    reply.push(&line)?;
    reply.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_replies_can_keep_advancing_without_visible_text() {
        let mut reply = Reply::default();
        for delta in [
            json!({"reasoning_content":"a"}),
            json!({"reasoning":"b"}),
            json!({"tool_calls":[{"index":0,"id":"x","function":{"name":"read"}}]}),
            json!({"tool_calls":[{"index":0,"function":{"arguments":"{}"}}]}),
        ] {
            let frame = format!("data: {}", json!({"choices":[{"delta":delta}]}));
            assert!(!reply.push(frame.as_bytes()).unwrap());
            assert!(std::mem::take(&mut reply.advanced));
            assert!(reply.text.is_empty());
        }
        for frame in [
            ": ping",
            "data: {}",
            "data: {\"choices\":[{\"delta\":{\"content\":\"\"}}]}",
        ] {
            assert!(!reply.push(frame.as_bytes()).unwrap());
            assert!(!reply.advanced);
        }
    }

    #[test]
    fn blank_finish_is_never_a_terminal_event_and_conflicts_are_rejected() {
        let mut reply = Reply::default();
        let blank = br#"data: {"choices":[{"finish_reason":" ","delta":{}}]}"#;
        reply.push(blank).unwrap();
        assert!(reply.finish().is_err());
        for last in ["length", "content_filter", "stop", "function_call"] {
            let mut reply = Reply::default();
            reply.push(blank).unwrap();
            let end = br#"data: {"choices":[{"finish_reason":"tool_calls","delta":{}}]}"#;
            reply.push(end).unwrap();
            reply.push(blank).unwrap();
            reply.push(end).unwrap();
            assert_eq!(reply.finish, "tool_calls");
            let data = format!(r#"data: {{"choices":[{{"finish_reason":"{last}"}}]}}"#);
            assert!(reply.push(data.as_bytes()).is_err());
        }
        assert!(
            Reply::default()
                .push(br#"data: {"choices":[{"finish_reason":false}]}"#)
                .is_err()
        );
    }

    #[test]
    fn reconstructs_interleaved_calls_and_usage_but_rejects_partial_output() {
        let mut reply = Reply::default();
        reply.push(br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read","arguments":"{"}},{"index":1,"id":"b","function":{"name":"write","arguments":"{}"}}]}}]}"#).unwrap();
        reply.push(br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"}"}}]},"finish_reason":"tool_calls"}]}"#).unwrap();
        reply
            .push(br#"data: {"choices":[],"usage":{"prompt_tokens":32,"completion_tokens":4}}"#)
            .unwrap();
        let value = reply.finish().unwrap();
        assert_eq!(
            value["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
            "{}"
        );
        assert_eq!(value["choices"][0]["message"]["tool_calls"][1]["id"], "b");
        assert_eq!(value["usage"]["prompt_tokens"], 32);
        let mut interrupted = Reply::default();
        interrupted
            .push(br#"data: {"choices":[{"delta":{"content":"unfinished"}}]}"#)
            .unwrap();
        assert!(interrupted.finish().is_err());
    }

    #[test]
    fn optional_index_and_repeated_names_are_safe_for_a_single_call() {
        let mut reply = Reply::default();
        assert!(!reply.push(b"data: \r\n").unwrap());
        reply.push(br#"data: {"choices":[{"delta":{"tool_calls":[{"id":"a","function":{"name":"agent_","arguments":"{"}}]}}]}"#).unwrap();
        reply.push(br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"list"}}]}}]}"#).unwrap();
        reply.push(br#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"name":"agent_list","arguments":"}"}}]},"finish_reason":"tool_calls"}]}"#).unwrap();
        let value = reply.finish().unwrap();
        let call = &value["choices"][0]["message"]["tool_calls"][0];
        assert_eq!(call["function"]["arguments"], "{}");
        assert_eq!(call["function"]["name"], "agent_list");
        assert_eq!(call["id"], "a");
    }

    #[test]
    fn rejects_conflicting_stream_ids_and_ambiguous_parallel_fragments() {
        for data in [
            br#"data: {"choices":[{"delta":{"tool_calls":[{"id":"a"},{"id":"b"}]}}]}"#.as_slice(),
            br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a"},{"index":0,"id":"b"}]}}]}"#,
            br#"data: {"choices":[{"delta":{"tool_calls":[{"index":-1,"id":"a"}]}}]}"#,
        ] {
            assert!(Reply::default().push(data).is_err());
        }
        let mut reply = Reply::default();
        reply
            .push(br#"data: {"choices":[{"delta":{"tool_calls":[{"id":"a"}]}}]}"#)
            .unwrap();
        assert!(
            reply
                .push(br#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"id":"b"}]}}]}"#)
                .is_err()
        );
        let error = Reply::default()
            .push(br#"data: {"error":{"message":"private-body"}}"#)
            .unwrap_err();
        let message = error.record(&Progress::default(), 0).1;
        assert!(message.contains("服务端错误") && !message.contains("private-body"));
        assert!(
            Reply::default()
                .push(b"data: {")
                .unwrap_err()
                .record(&Progress::default(), 0)
                .1
                .contains("JSON")
        );
        assert!(
            Reply::default()
                .finish()
                .unwrap_err()
                .record(&Progress::default(), 0)
                .1
                .contains("中断")
        );
    }
}
