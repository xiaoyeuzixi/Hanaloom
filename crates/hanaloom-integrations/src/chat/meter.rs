use super::events::Format;
use hanaloom_core::{ApiProtocol, AppError, TokenReport};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

type Sink = Box<dyn Fn(&str, TokenReport) -> Result<(), AppError> + Send + Sync>;

#[derive(Clone, Default)]
pub(super) struct Meter(Arc<OnceLock<Sink>>);

impl Meter {
    pub fn bind(&self, sink: Sink) {
        let _ = self.0.set(sink);
    }

    pub fn report(&self, id: &str, counts: TokenReport) -> Result<(), AppError> {
        if let Some(sink) = self.0.get() {
            sink(id, counts)?;
        }
        Ok(())
    }
}

pub(super) fn count(value: &Value) -> Option<i64> {
    // 单次请求限定为 JSON 可精确表示的非负整数，畸形字段留空。
    value.as_i64().filter(|n| (0..(1_i64 << 53)).contains(n))
}

pub fn upstream(protocol: &ApiProtocol, value: &Value) -> TokenReport {
    let usage = &value["usage"];
    let (input, output, cached) = match protocol {
        ApiProtocol::OpenAiChat => (
            count(&usage["prompt_tokens"]),
            count(&usage["completion_tokens"]),
            count(&usage["prompt_tokens_details"]["cached_tokens"])
                .or_else(|| count(&usage["prompt_cache_hit_tokens"])),
        ),
        ApiProtocol::OpenAiResponses => (
            count(&usage["input_tokens"]),
            count(&usage["output_tokens"]),
            count(&usage["input_tokens_details"]["cached_tokens"]),
        ),
        _ => return TokenReport::default(),
    };
    TokenReport {
        input,
        output,
        cached,
        total: count(&usage["total_tokens"]),
    }
}

pub(super) fn cli(
    format: Format,
    expected_model: &str,
    event: &Value,
) -> Option<(String, TokenReport)> {
    let usage = &event["usage"];
    let get = |key: &str| usage.get(key).and_then(count);
    match (format, event["type"].as_str()?) {
        (Format::Claude, "result") if usage.is_object() => {
            // Claude Code 只取本次 CLI 结束时的汇总。中间 assistant 事件可能重复相同的模型请求。
            let cached = get("cache_read_input_tokens");
            let written = get("cache_creation_input_tokens");
            let input = get("input_tokens")?
                .checked_add(cached.unwrap_or_default())?
                .checked_add(written.unwrap_or_default())?;
            let output = get("output_tokens")?;
            if input == 0 && output == 0 {
                return None;
            }
            Some((
                "result".into(),
                TokenReport {
                    input: Some(input),
                    output: Some(output),
                    cached,
                    total: input.checked_add(output),
                },
            ))
        }
        (Format::Native | Format::Codex, "turn.completed") if usage.is_object() => Some((
            "turn".into(),
            TokenReport {
                input: get("input_tokens"),
                output: get("output_tokens"),
                cached: get("cached_input_tokens"),
                total: get("total_tokens"),
            },
        )),
        (Format::Native, "status") if event["phase"] == "step_end" && usage.is_object() => {
            let key = format!(
                "step:{}:{}",
                event["turn"].as_u64()?,
                event["step"].as_u64()?
            );
            let cached = get("cacheReadTokens");
            // Harness 的 inputTokens 为未缓存输入，缓存命中与写入由协议单列。
            let input = get("inputTokens")
                .and_then(|n| n.checked_add(cached.unwrap_or(0)))
                .and_then(|n| n.checked_add(get("cacheWriteTokens").unwrap_or(0)));
            Some((
                key,
                TokenReport {
                    input,
                    cached,
                    total: get("totalTokens"),
                    output: get("outputTokens"),
                },
            ))
        }
        (Format::Qwen, "result") if get("total_tokens").is_some_and(|n| n > 0) => {
            // Qwen 的会话总输入已包含缓存；其聚合器对未报告的缓存也返回零。
            Some((
                "result".into(),
                TokenReport {
                    input: get("input_tokens"),
                    output: get("output_tokens"),
                    total: get("total_tokens"),
                    cached: get("cache_read_input_tokens").filter(|n| *n > 0),
                },
            ))
        }
        (Format::CodeBuddy, "result") => {
            // 此适配使用 Chat Completions，CLI 总输入包含从缓存读取的部分。
            let input = get("input_tokens")?;
            let output = get("output_tokens")?;
            if input == 0 && output == 0 {
                return None;
            }
            Some((
                "result".into(),
                TokenReport {
                    input: Some(input),
                    output: Some(output),
                    cached: get("cache_read_input_tokens"),
                    total: get("total_tokens"),
                },
            ))
        }
        (Format::Copilot, "assistant.usage") => {
            let data = &event["data"];
            if data["model"].as_str() != Some(expected_model) {
                return None;
            }
            let id = data["apiCallId"].as_str().or(event["id"].as_str())?;
            Some((
                id.into(),
                TokenReport {
                    input: count(&data["inputTokens"]),
                    output: count(&data["outputTokens"]),
                    cached: count(&data["cacheReadTokens"]),
                    total: None,
                },
            ))
        }
        (Format::Pi, "message_end") if event["message"]["role"] == "assistant" => {
            let msg = &event["message"];
            let usage = &msg["usage"];
            let get = |key: &str| usage.get(key).and_then(count);
            // SDK 在未上报时初始化为全零；这里只采集有用量的消息。
            let total = get("totalTokens").filter(|n| *n > 0)?;
            let id = msg["responseId"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| msg["timestamp"].as_i64().map(|n| n.to_string()))?;
            let cached = get("cacheRead");
            let input = get("input")?
                .checked_add(cached?)?
                .checked_add(get("cacheWrite")?);
            Some((
                id,
                TokenReport {
                    input,
                    output: get("output"),
                    total: Some(total),
                    cached: cached.filter(|n| *n > 0),
                },
            ))
        }
        (Format::OpenCode, "step_finish") => {
            let part = &event["part"];
            let id = part["id"].as_str()?;
            // 兼容不同版本的输入/推理细项定义，只采集明确上报的总量。
            let total = count(&part["tokens"]["total"]).filter(|n| *n > 0)?;
            Some((
                id.into(),
                TokenReport {
                    total: Some(total),
                    ..Default::default()
                },
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_counts_uncached_and_cached_input_exactly_once() {
        let mut event = json!({"type":"assistant","usage":{"input_tokens":34,"output_tokens":13,"cache_read_input_tokens":9,"cache_creation_input_tokens":7}});
        assert!(cli(Format::Claude, "model", &event).is_none());
        event["type"] = json!("result");
        let (key, counts) = cli(Format::Claude, "model", &event).unwrap();
        assert_eq!(key, "result");
        assert_eq!(
            counts,
            TokenReport {
                input: Some(50),
                output: Some(13),
                cached: Some(9),
                total: Some(63)
            }
        );
        assert!(
            cli(
                Format::Claude,
                "model",
                &json!({"type":"result","usage":{"input_tokens":0,"output_tokens":0}})
            )
            .is_none()
        );
    }

    #[test]
    fn counts_keep_unknown_separate_from_zero_and_reject_invalid_numbers() {
        let actual = upstream(
            &ApiProtocol::OpenAiChat,
            &json!({"usage":{"prompt_tokens":12,"completion_tokens":4,"prompt_cache_hit_tokens":0,"total_tokens":18}}),
        );
        assert_eq!(
            actual,
            TokenReport {
                input: Some(12),
                output: Some(4),
                cached: Some(0),
                total: Some(18)
            }
        );
        let partial = upstream(
            &ApiProtocol::OpenAiResponses,
            &json!({"usage":{"input_tokens":-1,"output_tokens":2.5,"total_tokens":45}}),
        );
        assert_eq!(
            partial,
            TokenReport {
                total: Some(45),
                ..Default::default()
            }
        );
        let event = json!({"type":"status","phase":"step_end","turn":1,"step":2,"usage":{"inputTokens":12,"cacheReadTokens":3,"cacheWriteTokens":2,"outputTokens":6}});
        let (id, counts) = cli(Format::Native, "model", &event).unwrap();
        assert_eq!(id, "step:1:2");
        assert_eq!(counts.input, Some(17));
        assert_eq!(counts.cached, Some(3));
        assert!(
            cli(
                Format::Native,
                "model",
                &json!({"type":"status","phase":"step_end","turn":1,"step":2})
            )
            .is_none()
        );
    }
}
