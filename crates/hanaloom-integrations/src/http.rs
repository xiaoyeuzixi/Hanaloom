use hanaloom_core::{
    ApiProtocol, AppError, ModelCapabilities, ModelEntry, ModelTestResult, Provider,
};
use reqwest::{Client, Response, Url};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub fn normalize_url(value: &str) -> Result<String, AppError> {
    let url = Url::parse(value.trim())
        .map_err(|_| AppError::new("invalid_url", "请输入有效的服务地址。"))?;
    let local = url.host_str().is_some_and(|h| {
        h == "localhost"
            || h == "[::1]"
            || h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if url.host_str().is_none()
        || !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(AppError::new(
            "invalid_url",
            "服务地址须使用 HTTPS（本机可使用 HTTP），且不包含账号、密钥、查询参数或片段。",
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub fn client() -> Result<Client, AppError> {
    // 禁止重定向，避免提供方把带凭据的请求转发到另一个地址。
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(40))
        .user_agent("Hanaloom/0.1")
        .build()
        .map_err(|_| AppError::new("network", "无法初始化网络连接。"))
}

fn endpoint(provider: &Provider, suffix: &str) -> Result<Url, AppError> {
    let mut base = normalize_url(&provider.base_url)?;
    if provider.protocol == ApiProtocol::Anthropic && !base.ends_with("/v1") {
        base.push_str("/v1");
    }
    Url::parse(&format!("{base}/{suffix}"))
        .map_err(|_| AppError::new("invalid_url", "无法构造服务接口地址。"))
}

fn authenticate(
    builder: reqwest::RequestBuilder,
    provider: &Provider,
    secret: &str,
) -> reqwest::RequestBuilder {
    let protocol = &provider.protocol;
    let builder = if *protocol == ApiProtocol::Anthropic {
        builder.header("anthropic-version", "2023-06-01")
    } else {
        builder
    };
    if secret.is_empty() {
        return builder;
    }
    match protocol {
        ApiProtocol::Anthropic if provider.auth_kind == hanaloom_core::AuthKind::Bearer => {
            builder.bearer_auth(secret)
        }
        ApiProtocol::Anthropic => builder.header("x-api-key", secret),
        ApiProtocol::Gemini => builder.header("x-goog-api-key", secret),
        _ => builder.bearer_auth(secret),
    }
}

pub async fn read_json(mut response: Response) -> Result<Value, AppError> {
    let status = response.status();
    if !status.is_success() {
        if status.as_u16() == 400 {
            // 只识别已知的协议提示，不把服务端正文或回显的凭据展示给用户。
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(network_error)? {
                if bytes.len() + chunk.len() > 8192 {
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            let text = String::from_utf8_lossy(&bytes).to_lowercase();
            for (needle, code, message) in [
                (
                    "stream",
                    "requires_stream",
                    "服务要求流式请求，请检查所选接口的兼容性。",
                ),
                (
                    "instructions",
                    "requires_instructions",
                    "服务要求提供 instructions 字段。",
                ),
                (
                    "input",
                    "invalid_input",
                    "服务拒绝了当前输入格式，请检查接口协议。",
                ),
                (
                    "model",
                    "invalid_model_protocol",
                    "服务不接受此模型与协议的组合，请核对模型 ID 和接口。",
                ),
            ] {
                if text.contains(needle) {
                    return Err(AppError::new(code, message));
                }
            }
        }
        let message = match status.as_u16() {
            401 => "服务拒绝了凭据，请检查密钥或原生认证配置。",
            403 => "当前凭据无权访问此服务或模型。",
            404 | 405 => "此服务未提供所选接口，请检查协议和地址；模型也可手动添加。",
            429 => "服务请求过多或额度受限，请稍后重试。",
            300..=399 => "服务返回了重定向。为保护密钥，请填写最终接口地址。",
            502 => "上游模型服务返回 HTTP 502，请稍后重试。",
            500..=599 => "模型服务暂时不可用，请稍后重试。",
            _ => "服务未接受请求，请核对协议和模型 ID。",
        };
        return Err(AppError::new(&format!("http_{}", status.as_u16()), message));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
            return Err(AppError::new(
                "response_limit",
                "服务响应过大，已停止读取。",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| {
        AppError::new(
            "invalid_response",
            "服务没有返回预期的 JSON，请检查接口地址。",
        )
    })
}

fn network_error(error: reqwest::Error) -> AppError {
    // 不返回 reqwest 原始错误，其中可能包含本地服务地址和请求信息。
    if error.is_timeout() {
        AppError::new("network_timeout", "连接超时，请检查网络、代理和服务地址。")
    } else if error.is_connect() {
        AppError::new(
            "network_connect",
            "无法连接模型服务，请检查网络、代理与 HTTPS 证书。",
        )
    } else if error.is_builder() {
        AppError::new(
            "request_invalid",
            "无法构造请求，请检查凭据格式与系统代理协议。",
        )
    } else {
        AppError::new("network", "连接中断，请检查网络、代理和服务地址。")
    }
}

pub async fn discover(provider: &Provider, secret: &str) -> Result<Vec<ModelEntry>, AppError> {
    tokio::time::timeout(Duration::from_secs(40), discover_pages(provider, secret))
        .await
        .map_err(|_| AppError::new("network", "获取模型超时，请稍后重试或手动添加模型 ID。"))?
}

async fn discover_pages(provider: &Provider, secret: &str) -> Result<Vec<ModelEntry>, AppError> {
    let client = client()?;
    let mut cursor: Option<String> = None;
    let mut models = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..50 {
        let mut url = endpoint(provider, "models")?;
        if let Some(cursor) = &cursor {
            let parameter = match provider.protocol {
                ApiProtocol::Gemini => "pageToken",
                ApiProtocol::Anthropic => "after_id",
                _ => "after",
            };
            url.query_pairs_mut().append_pair(parameter, cursor);
        }
        let json = read_json(
            authenticate(client.get(url), provider, secret)
                .send()
                .await
                .map_err(network_error)?,
        )
        .await?;
        let array = json
            .get("data")
            .or_else(|| json.get("models"))
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AppError::new(
                    "invalid_response",
                    "接口未返回模型列表，可以手动添加模型 ID。",
                )
            })?;
        for item in array {
            let Some(raw) = item
                .get("id")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let id = if provider.protocol == ApiProtocol::Gemini {
                raw.strip_prefix("models/").unwrap_or(raw)
            } else {
                raw
            };
            if id.trim().is_empty() || id.len() > 512 || !seen.insert(id.to_owned()) {
                continue;
            }
            let name = item
                .get("displayName")
                .or_else(|| item.get("display_name"))
                .and_then(Value::as_str)
                .filter(|n| n.len() <= 512)
                .unwrap_or(id);
            models.push(ModelEntry {
                id: id.into(),
                name: name.into(),
                source: "discovered".into(),
                capabilities: ModelCapabilities {
                    // 只读取服务明确声明的总窗口。独立的输入上限不能当成总窗口。
                    context_window: ["context_window", "context_length", "contextWindow"]
                        .into_iter()
                        .filter_map(|key| item.get(key)?.as_u64())
                        .find(|n| (1024..=100_000_000).contains(n))
                        .map(|n| n as u32),
                    ..Default::default()
                },
            });
            if models.len() > 5000 {
                return Err(AppError::new(
                    "model_limit",
                    "模型超过 5,000 项，请缩小服务目录或手动添加所需模型。",
                ));
            }
        }
        let next = if provider.protocol == ApiProtocol::Gemini {
            json.get("nextPageToken").and_then(Value::as_str)
        } else if json.get("has_more").and_then(Value::as_bool) == Some(true) {
            Some(json.get("last_id").and_then(Value::as_str).ok_or_else(|| {
                AppError::new("pagination", "模型列表缺少分页游标，请手动添加模型。")
            })?)
        } else {
            None
        };
        match next.filter(|n| !n.is_empty()) {
            Some(next) if next.len() <= 4096 && cursor.as_deref() != Some(next) => {
                cursor = Some(next.into())
            }
            Some(_) => {
                return Err(AppError::new(
                    "pagination",
                    "模型分页未继续前进，请手动添加所需模型。",
                ));
            }
            None => {
                if models.is_empty() {
                    return Err(AppError::new(
                        "empty_models",
                        "服务返回空模型列表，可以手动添加模型 ID。",
                    ));
                }
                models.sort_by(|a, b| a.id.cmp(&b.id));
                return Ok(models);
            }
        }
    }
    Err(AppError::new(
        "pagination_limit",
        "模型列表超过 50 页，请手动添加所需模型。",
    ))
}

pub async fn test_model(
    provider: &Provider,
    secret: &str,
    model_id: &str,
) -> Result<ModelTestResult, AppError> {
    if !provider.models.iter().any(|m| m.id == model_id) {
        return Err(AppError::new("model_missing", "请先添加或获取此模型。"));
    }
    let prompt = "Reply with exactly OK.";
    let (url, body) = match provider.protocol {
        ApiProtocol::OpenAiChat => (
            endpoint(provider, "chat/completions")?,
            json!({"model":model_id,"messages":[{"role":"user","content":prompt}],"stream":false}),
        ),
        ApiProtocol::OpenAiResponses => (
            endpoint(provider, "responses")?,
            json!({"model":model_id,"input":[{"role":"user","content":[{"type":"input_text","text":prompt}]}],"instructions":"Reply briefly.","store":false,"stream":true}),
        ),
        ApiProtocol::Anthropic => (
            endpoint(provider, "messages")?,
            json!({"model":model_id,"messages":[{"role":"user","content":prompt}],"max_tokens":128}),
        ),
        ApiProtocol::Gemini => {
            let mut url = endpoint(provider, "models/")?;
            url.path_segments_mut()
                .map_err(|_| AppError::new("invalid_url", "模型接口地址无效。"))?
                .pop_if_empty()
                .push(&format!("{model_id}:generateContent"));
            (url, json!({"contents":[{"parts":[{"text":prompt}]}]}))
        }
    };
    let start = Instant::now();
    let json = read_completion(
        authenticate(client()?.post(url).json(&body), provider, secret)
            .send()
            .await
            .map_err(network_error)?,
    )
    .await?;
    let text = match provider.protocol {
        ApiProtocol::OpenAiChat => json
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        ApiProtocol::OpenAiResponses => json
            .get("output")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|m| m.get("content").and_then(Value::as_array))
            .flatten()
            .filter_map(|c| c.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        ApiProtocol::Anthropic => json
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| c.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        ApiProtocol::Gemini => json
            .pointer("/candidates/0/content/parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| c.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
    };
    if text.trim().is_empty() {
        return Err(AppError::new(
            "empty_completion",
            "请求完成但没有收到文本回复，不能标记模型测试通过。",
        ));
    }
    Ok(ModelTestResult {
        succeeded: true,
        elapsed_ms: start.elapsed().as_millis().min(u32::MAX as u128) as u32,
        message: "已收到模型真实文本回复。此结果不代表 CLI 工具调用能力已验证。".into(),
    })
}

async fn read_completion(mut response: Response) -> Result<Value, AppError> {
    let streaming = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    if !response.status().is_success() || !streaming {
        return read_json(response).await;
    }
    let mut pending = Vec::new();
    let mut total = 0;
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        total += chunk.len();
        if total > 4 * 1024 * 1024 {
            return Err(AppError::new(
                "response_limit",
                "服务响应过大，已停止读取。",
            ));
        }
        pending.extend_from_slice(&chunk);
        loop {
            let boundary = pending
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|p| (p, 2))
                .or_else(|| {
                    pending
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map(|p| (p, 4))
                });
            let Some((end, separator)) = boundary else {
                break;
            };
            let frame = String::from_utf8_lossy(&pending[..end]);
            let data = frame
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim_start)
                .collect::<Vec<_>>()
                .join("\n");
            if let Ok(value) = serde_json::from_str::<Value>(&data) {
                match value.get("type").and_then(Value::as_str) {
                    Some("response.completed") => {
                        return value.get("response").cloned().ok_or_else(|| {
                            AppError::new("invalid_response", "完成事件缺少模型响应。")
                        });
                    }
                    Some("response.failed" | "response.incomplete" | "error") => {
                        return Err(AppError::new(
                            "stream_failed",
                            "模型流式响应未完成，请核对服务额度与模型兼容性。",
                        ));
                    }
                    _ => {}
                }
            }
            pending.drain(..end + separator);
        }
    }
    Err(AppError::new(
        "incomplete_stream",
        "连接已结束，但未收到模型完成事件。",
    ))
}
