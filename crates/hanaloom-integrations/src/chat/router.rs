use super::wire;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use hanaloom_core::{ApiProtocol, AppError, AuthKind, Provider};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use zeroize::Zeroizing;

mod chat_stream;
mod retry;
use retry::Failure;

const MODEL_IDLE: Duration = Duration::from_secs(150);

struct Connection {
    progress: Progress,
    images: Arc<super::image_transfer::ImageTransfer>,
    exhausted: Arc<AtomicBool>,
    endpoint: String,
    key: Zeroizing<String>,
    token: Zeroizing<String>,
    model: String,
    max_effort: bool,
    upstream: ApiProtocol,
    auth_kind: AuthKind,
    downstream: ApiProtocol,
    client: reqwest::Client,
    meter: super::meter::Meter,
}

impl Connection {
    // 直通与协议转换共用上游认证。无密钥服务可能会拒绝空的 Bearer 头。
    fn upstream_post(&self, endpoint: String) -> reqwest::RequestBuilder {
        let request = self.client.post(endpoint);
        if self.key.is_empty() {
            return request;
        }
        match (&self.upstream, &self.auth_kind) {
            (ApiProtocol::Anthropic, AuthKind::ApiKey) => {
                request.header("x-api-key", self.key.as_str())
            }
            (ApiProtocol::Gemini, _) => request.header("x-goog-api-key", self.key.as_str()),
            _ => request.bearer_auth(self.key.as_str()),
        }
    }
}

fn model_client(idle: Duration) -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(30))
        // 成员协作可能等待数十秒。下一次请求不复用长时间空闲的网关连接。
        .pool_idle_timeout(Duration::from_secs(15))
        .user_agent("Hanaloom/0.1")
        // 长回复可能持续数分钟，只在上游停止传输时超时。
        .read_timeout(idle)
        .build()
        .map_err(|_| AppError::new("route_client", "无法初始化兼容路由。"))
}

/// 每次会话独立的回环路由。退出即销毁运行时，取消所有网络任务与监听端口。
pub(super) struct Route {
    pub progress: Progress,
    pub images: Arc<super::image_transfer::ImageTransfer>,
    pub downstream: ApiProtocol,
    pub meter_from_cli: bool,
    pub exhausted: Arc<AtomicBool>,
    runtime: Option<tokio::runtime::Runtime>,
    pub endpoint: String,
    pub meter: super::meter::Meter,
    pub token: Zeroizing<String>,
}

/// 阶段提示可以合并，确切的网络失败要保留到 CLI 退出或下一次请求。
#[derive(Default)]
struct NetworkState {
    cancel: Option<Arc<AtomicBool>>,
    updates: Option<super::UserUpdates>,
    team_notice: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pending: Option<&'static str>,
    reconnect: Option<String>,
    failure: Option<AppError>,
    preview: Option<String>,
}

#[derive(Clone, Default)]
pub(super) struct Progress(Arc<Mutex<NetworkState>>);
impl Progress {
    pub(super) fn bind_user_updates(&self, updates: super::UserUpdates) {
        if let Ok(mut state) = self.0.lock() {
            state.updates = Some(updates);
        }
    }
    pub(super) fn bind_team_notice(&self, check: impl Fn() -> bool + Send + Sync + 'static) {
        if let Ok(mut state) = self.0.lock() {
            state.team_notice = Some(Arc::new(check));
        }
    }

    // CLI 连续执行本地命令时不会经过 Hanaloom 的收件工具。只在本次兼容请求的
    // 最后一条工具回执附一次提示，不插入用户发言，不传递队友正文或重发请求。
    fn notify_team(&self, chat: &mut Value) {
        let Some(last) = chat["messages"].as_array_mut().and_then(|m| m.last_mut()) else {
            return;
        };
        if last["role"] != "tool" {
            return;
        }
        let Value::String(output) = &mut last["content"] else {
            return;
        };
        let check = self.0.lock().ok().and_then(|s| s.team_notice.clone());
        if check.is_some_and(|check| check()) {
            output.push_str("\n[Hanaloom 通知] 有新消息或方案更新，请用 team_chat({}) 查收。");
        }
    }

    pub(super) fn bind_cancel(&self, cancel: Arc<AtomicBool>) {
        if let Ok(mut state) = self.0.lock() {
            state.cancel = Some(cancel);
        }
    }
    fn stopped(&self) -> bool {
        self.0.lock().map_or(true, |s| {
            s.cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
        })
    }
    fn begin(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.failure = None;
            state.preview = None;
            state.pending = Some("已请求模型，等待上游响应…");
        }
    }

    fn preview(&self, text: &str) {
        if !text.is_empty()
            && let Ok(mut state) = self.0.lock()
        {
            state.preview = Some(text.to_owned());
        }
    }

    pub(super) fn take_preview(&self) -> Option<String> {
        self.0.lock().ok()?.preview.take()
    }

    fn set(&self, message: &'static str) {
        if let Ok(mut state) = self.0.lock() {
            state.pending = Some(message);
        }
    }

    fn reconnect(&self, message: String) {
        if let Ok(mut state) = self.0.lock() {
            state.pending = None;
            state.preview = None;
            state.failure = None;
            state.reconnect = Some(message);
        }
    }

    // 收到有效响应后补上恢复记录，避免任务结束时最后一条仍显示“将重连”。
    fn recovered(&self, retries: u8) {
        if let Ok(mut state) = self.0.lock() {
            state.reconnect = Some(format!("第 {retries} 次重连成功，已收到模型响应。"));
        }
    }

    pub(super) fn take_reconnect(&self) -> Option<String> {
        self.0.lock().ok()?.reconnect.take()
    }

    fn failed(&self, code: &str, message: &str) {
        if let Ok(mut state) = self.0.lock() {
            state.failure = Some(AppError::new(code, message));
        }
    }

    fn conversion_error(&self, stage: &str, error: AppError) -> (StatusCode, String) {
        // 只记录本地转换器提供的安全说明，不能把请求体、图片或服务地址写入运行记录。
        let message = format!("本机协议转换失败（{stage}）。{}", error.message);
        self.failed(&error.code, &message);
        (StatusCode::UNPROCESSABLE_ENTITY, message)
    }

    pub(super) fn take_failure(&self) -> Option<AppError> {
        self.0.lock().ok()?.failure.take()
    }

    pub(super) fn take(&self) -> Option<&'static str> {
        let mut state = self.0.lock().ok()?;
        state.pending.take()
    }
}
impl Drop for Route {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
impl Route {
    pub fn start(
        provider: &Provider,
        model: &str,
        downstream: ApiProtocol,
        max_effort: bool,
    ) -> Result<Self, AppError> {
        if !matches!(
            provider.protocol,
            ApiProtocol::OpenAiChat | ApiProtocol::OpenAiResponses
        ) && provider.protocol != downstream
        {
            return Err(AppError::new(
                "route_protocol",
                "此连接尚不支持自动协议转换。",
            ));
        }
        let err = |_| AppError::new("route_start", "无法启动本次会话的本机协议路由。");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(err)?;
        listener.set_nonblocking(true).map_err(err)?;
        let port = listener.local_addr().map_err(err)?.port();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(err)?;
        let token = Zeroizing::new(uuid::Uuid::new_v4().simple().to_string());
        let meter = super::meter::Meter::default();
        let exhausted = Arc::new(AtomicBool::new(false));
        let images = Arc::new(super::image_transfer::ImageTransfer::default());
        let progress = Progress::default();
        let state = Arc::new(Connection {
            progress: progress.clone(),
            images: Arc::clone(&images),
            exhausted: Arc::clone(&exhausted),
            meter: meter.clone(),
            endpoint: crate::http::normalize_url(&provider.base_url)?,
            key: crate::providers::resolve(provider)?,
            token: token.clone(),
            model: model.into(),
            max_effort,
            upstream: provider.protocol.clone(),
            auth_kind: provider.auth_kind.clone(),
            downstream: downstream.clone(),
            client: model_client(MODEL_IDLE)?,
        });
        let path = match downstream {
            ApiProtocol::Anthropic => "/v1/messages",
            ApiProtocol::OpenAiChat => "/v1/chat/completions",
            _ => "/v1/responses",
        };
        let app = if downstream == ApiProtocol::Gemini {
            Router::new().route("/v1beta/models/{*action}", post(handle_gemini))
        } else {
            Router::new().route(path, post(handle))
        };
        let app = app
            // CLI 将本轮图片编码成 base64，并在同一个请求中附带文本历史与工具定义。
            .layer(DefaultBodyLimit::max(
                4 * 1024 * 1024 + hanaloom_core::TURN_IMAGE_BYTES.div_ceil(3) * 4,
            ))
            .with_state(state);
        {
            let _entered = runtime.enter();
            let listener = tokio::net::TcpListener::from_std(listener).map_err(err)?;
            runtime.spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
        }
        Ok(Self {
            progress,
            images,
            meter_from_cli: provider.protocol == downstream,
            downstream: downstream.clone(),
            exhausted,
            runtime: Some(runtime),
            meter,
            endpoint: format!(
                "http://127.0.0.1:{port}{}",
                if downstream == ApiProtocol::Gemini {
                    ""
                } else {
                    "/v1"
                }
            ),
            token,
        })
    }
}

async fn handle_gemini(
    State(state): State<Arc<Connection>>,
    Path(action): Path<String>,
    headers: HeaderMap,
    Json(mut input): Json<Value>,
) -> Response {
    let stream = action.ends_with(":streamGenerateContent");
    if !stream && !action.ends_with(":generateContent") {
        return failure(
            StatusCode::NOT_IMPLEMENTED,
            "此 Gemini 操作尚未适配，不能伪造模型计数或缓存结果。",
        );
    }
    input["stream"] = json!(stream);
    handle(State(state), headers, Json(input)).await
}

fn failure(status: StatusCode, message: &str) -> Response {
    (
        status,
        Json(json!({"type":"error","error":{"type":"api_error","message":message}})),
    )
        .into_response()
}

fn transport_error(error: reqwest::Error, phase: &str) -> Failure {
    // 本机超时不等于上游返回 502；不把包含地址和凭据的原始网络错误透传。
    let (status, code, reason) = if error.is_timeout() {
        (StatusCode::GATEWAY_TIMEOUT, "network_timeout", "超时")
    } else if error.is_connect() {
        (StatusCode::BAD_GATEWAY, "network_connect", "连接失败")
    } else {
        (StatusCode::BAD_GATEWAY, "network", "传输中断")
    };
    let message = format!("本机模型路由{phase}{reason}。此状态由本机产生，未收到上游 HTTP 错误。");
    Failure::new(status, code, &message, !error.is_builder())
}
async fn handle(
    State(state): State<Arc<Connection>>,
    headers: HeaderMap,
    Json(mut input): Json<Value>,
) -> Response {
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let api_key = headers.get("x-api-key").and_then(|v| v.to_str().ok());
    let google_key = headers.get("x-goog-api-key").and_then(|v| v.to_str().ok());
    if headers.contains_key("origin")
        || !(bearer == Some(state.token.as_str())
            || api_key == Some(state.token.as_str())
            || google_key == Some(state.token.as_str()))
    {
        return failure(StatusCode::UNAUTHORIZED, "本次路由凭据无效。");
    }
    let attached = state.images.attach(&state.downstream, &mut input);
    if let Some(updates) = state.progress.0.lock().ok().and_then(|s| s.updates.clone()) {
        updates.attach(&state.downstream, &mut input);
    }
    if state.max_effort {
        // 在协议转换前施加已选模型的参数；默认和其他档位继续使用 CLI 原请求。
        if !input.is_object()
            || ["reasoning", "output_config"].iter().any(|key| {
                input
                    .get(*key)
                    .is_some_and(|v| !v.is_null() && !v.is_object())
            })
        {
            return failure(StatusCode::BAD_REQUEST, "思考配置格式无效。");
        }
        match state.downstream {
            ApiProtocol::OpenAiResponses => input["reasoning"]["effort"] = json!("max"),
            ApiProtocol::OpenAiChat => input["reasoning_effort"] = json!("max"),
            ApiProtocol::Anthropic => input["output_config"]["effort"] = json!("max"),
            ApiProtocol::Gemini => {
                return failure(StatusCode::BAD_REQUEST, "当前协议没有 max 参数。");
            }
        }
    }
    state.progress.begin();
    if state.upstream == state.downstream {
        return match passthrough(&state, &headers, input).await {
            Ok(response) => {
                state.progress.set("模型服务已响应，正在接收回复…");
                if attached {
                    state.images.confirm();
                }
                response
            }
            Err((status, message)) => {
                report_failure(&state.progress, status);
                failure(status, &message)
            }
        };
    }
    let result = forward(&state, &input).await;
    match &result {
        Ok(_) => state.progress.set("模型已返回，Agent 正在处理…"),
        Err((status, _)) => report_failure(&state.progress, *status),
    }
    if attached && result.is_ok() {
        state.images.confirm();
    }
    match result {
        Ok(value) if input["stream"] == true => (
            [
                ("content-type", "text/event-stream"),
                ("cache-control", "no-store"),
            ],
            if state.downstream == ApiProtocol::Gemini {
                format!("data: {value}\n\n")
            } else {
                wire::stream(&state.downstream, &value)
            },
        )
            .into_response(),
        Ok(value) => Json(value).into_response(),
        Err((status, message)) => failure(status, &message),
    }
}

fn report_failure(progress: &Progress, status: StatusCode) {
    progress.set(if status == StatusCode::GATEWAY_TIMEOUT {
        "模型请求超时，等待 Agent 处理…"
    } else {
        "模型请求失败，等待 Agent 处理…"
    });
}

// 同协议保留原始 SSE 与签名块，仅用当前服务凭据替换本次路由令牌。
async fn passthrough(
    state: &Connection,
    headers: &HeaderMap,
    mut input: Value,
) -> Result<Response, (StatusCode, String)> {
    if !input.is_object() {
        return Err((StatusCode::BAD_REQUEST, "无效的模型请求。".into()));
    }
    let stream = input["stream"] == true;
    let endpoint = match state.upstream {
        ApiProtocol::OpenAiChat => format!("{}/chat/completions", state.endpoint),
        ApiProtocol::OpenAiResponses => format!("{}/responses", state.endpoint),
        ApiProtocol::Anthropic => format!(
            "{}/messages",
            if state.endpoint.ends_with("/v1") {
                state.endpoint.clone()
            } else {
                format!("{}/v1", state.endpoint)
            }
        ),
        ApiProtocol::Gemini => {
            input.as_object_mut().unwrap().remove("stream");
            let root = state.endpoint.trim_end_matches("/v1beta");
            let mut url = reqwest::Url::parse(&format!("{root}/v1beta/models/"))
                .map_err(|_| (StatusCode::BAD_REQUEST, "模型地址无效。".into()))?;
            let action = if stream {
                "streamGenerateContent"
            } else {
                "generateContent"
            };
            url.path_segments_mut()
                .map_err(|_| (StatusCode::BAD_REQUEST, "模型地址无效。".into()))?
                .pop_if_empty()
                .push(&format!("{}:{action}", state.model));
            if stream {
                url.query_pairs_mut().append_pair("alt", "sse");
            }
            url.to_string()
        }
    };
    let mut request = state.upstream_post(endpoint);
    if state.upstream != ApiProtocol::Gemini {
        input["model"] = json!(state.model);
    }
    if state.upstream == ApiProtocol::Anthropic {
        request = request.header("anthropic-version", "2023-06-01");
        if let Some(beta) = headers.get("anthropic-beta") {
            request = request.header("anthropic-beta", beta);
        }
    }
    retry::send(request.json(&input), state, |response| {
        passthrough_body(response, stream, &state.progress)
    })
    .await
}

async fn passthrough_body(
    mut response: reqwest::Response,
    stream: bool,
    progress: &Progress,
) -> Result<Response, Failure> {
    if stream {
        use futures_util::StreamExt;
        // 仅首个字节交给 CLI 之前允许重连，已转发的工具片段不能重放。
        let first = response
            .chunk()
            .await
            .map_err(|error| transport_error(error, "接收回复时"))?
            .ok_or_else(Failure::empty)?;
        let chunks = futures_util::stream::try_unfold(
            (response, progress.clone()),
            |(mut res, progress)| async move {
                let Some(chunk) = res.chunk().await.map_err(|error| {
                    progress.set(if error.is_timeout() {
                        "模型回复接收超时，等待 Agent 处理…"
                    } else {
                        "模型回复传输中断，等待 Agent 处理…"
                    });
                    std::io::Error::other(
                        transport_error(error, "接收回复时").record(&progress, 0).1,
                    )
                })?
                else {
                    progress.set("模型回复已接收，Agent 正在处理…");
                    return Ok::<_, std::io::Error>(None);
                };
                Ok(Some((chunk, (res, progress))))
            },
        );
        return Ok((
            [
                ("content-type", "text/event-stream"),
                ("cache-control", "no-store"),
            ],
            axum::body::Body::from_stream(
                futures_util::stream::once(async { Ok(first) }).chain(chunks),
            ),
        )
            .into_response());
    }
    Ok((
        [
            ("content-type", "application/json"),
            ("cache-control", "no-store"),
        ],
        read_reply(response).await?,
    )
        .into_response())
}

async fn forward(state: &Connection, input: &Value) -> Result<Value, (StatusCode, String)> {
    let mut chat = if state.downstream == ApiProtocol::Gemini {
        super::wire_gemini::to_chat(input)
    } else {
        wire::to_chat(&state.downstream, input)
    }
    .map_err(|e| state.progress.conversion_error("读取 Agent 请求", e))?;
    state.progress.notify_team(&mut chat);
    // 工具参数可以逐段接收，但必须在上游正常结束且参数校验通过后才能交给 CLI。
    let stream = input["stream"] == true && state.upstream == ApiProtocol::OpenAiChat;
    let mut corrected = false;
    loop {
        let error = match request_reply(state, &chat, stream).await? {
            Decoded::InvalidCall(error) => error,
            Decoded::Reply(reply) => {
                if state.downstream == ApiProtocol::Anthropic {
                    return Ok(reply.anthropic(&state.model));
                }
                if state.downstream == ApiProtocol::Gemini {
                    return Ok(super::wire_gemini::reply(&reply, &state.model));
                }
                let mut output = reply.responses(&state.model);
                let tools = super::wire_tools::Tools::parse(input)
                    .map_err(|e| state.progress.conversion_error("读取工具目录", e))?;
                match tools.restore(&mut output) {
                    Ok(()) => return Ok(output),
                    Err(e) => e,
                }
            }
        };
        // 此时整个回复都未交给 CLI。只向原模型反馈一次格式问题，不伪造用户发言、
        // 解析正文来执行命令或重新发送任何已经执行的工具。每次模型用量分别计量。
        if corrected
            || chat["tool_choice"] == "none"
            || chat["tools"].as_array().is_none_or(Vec::is_empty)
        {
            return Err(state.progress.conversion_error("解析模型回复", error));
        }
        let Some(history) = chat["messages"].as_array_mut() else {
            return Err(state.progress.conversion_error("解析模型回复", error));
        };
        history.insert(0, json!({"role":"system","content":format!(
            "Hanaloom 工具协议回执：上次生成的这批调用均未执行。{} 请结合原任务重新作答。需要工具时通过本轮声明的原生工具名和 JSON 对象参数调用，不在正文中打印调用标记，不重复已成功的操作。",
            error.message
        )}));
        corrected = true;
        state
            .progress
            .reconnect("工具调用格式有误，本步未执行，正在由原模型修正…".into());
    }
}

enum Decoded {
    Reply(wire::Reply),
    InvalidCall(AppError),
}

async fn request_reply(
    state: &Connection,
    chat: &Value,
    stream: bool,
) -> Result<Decoded, (StatusCode, String)> {
    let mut body = wire::upstream(&state.upstream, chat, &state.model)
        .map_err(|e| state.progress.conversion_error("构造模型请求", e))?;
    if stream {
        body["stream"] = json!(true);
        body["stream_options"] = json!({"include_usage":true});
    }
    let suffix = if state.upstream == ApiProtocol::OpenAiChat {
        "chat/completions"
    } else {
        "responses"
    };
    let request = state
        .upstream_post(format!("{}/{suffix}", state.endpoint))
        .json(&body);
    retry::send(request, state, |response| {
        converted_body(state, &body, response)
    })
    .await
}

async fn converted_body(
    state: &Connection,
    body: &Value,
    response: reqwest::Response,
) -> Result<Decoded, Failure> {
    let sse = response
        .headers()
        .get("content-type")
        .is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"));
    let value: Value = if state.upstream == ApiProtocol::OpenAiChat && sse {
        state.progress.set("模型服务已响应，正在接收回复…");
        chat_stream::read(response, &state.progress, MODEL_IDLE).await?
    } else {
        let bytes = read_reply(response).await?;
        serde_json::from_slice(&bytes).map_err(|e| {
            Failure::new(
                StatusCode::BAD_GATEWAY,
                "route_json",
                "模型服务没有返回有效 JSON。",
                e.is_eof(),
            )
        })?
    };
    state
        .meter
        .report(
            &uuid::Uuid::new_v4().to_string(),
            super::meter::upstream(&state.upstream, &value),
        )
        .map_err(|e| Failure::new(StatusCode::UNPROCESSABLE_ENTITY, &e.code, &e.message, false))?;
    match wire::Reply::parse_request(&state.upstream, &value, body) {
        Ok(reply) => Ok(Decoded::Reply(reply)),
        Err(error) if error.code == "route_tool_call" => Ok(Decoded::InvalidCall(error)),
        Err(error) => {
            let retry = error.code == "route_empty"
                && value["error"].is_null()
                && value["choices"][0]["message"]["refusal"].is_null();
            let message = if matches!(error.code.as_str(), "route_length" | "route_empty") {
                error.message
            } else {
                format!("本机协议转换失败（解析模型回复）。{}", error.message)
            };
            Err(Failure::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                &error.code,
                &message,
                retry,
            ))
        }
    }
}

async fn http_error(mut response: reqwest::Response, exhausted: &AtomicBool) -> Failure {
    let status = response.status();
    let mut temporary = matches!(status.as_u16(), 408 | 429 | 500 | 502..=504 | 520..=524 | 529);
    let retry_after = retry::retry_after(response.headers());
    let mut empty = status == StatusCode::PAYMENT_REQUIRED;
    let mut reason = "";
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        let mut body = Vec::new();
        while let Ok(Ok(Some(part))) =
            tokio::time::timeout(Duration::from_secs(2), response.chunk()).await
        {
            if body.len() + part.len() > 8192 {
                break;
            }
            body.extend_from_slice(&part);
        }
        if let Ok(error) = serde_json::from_slice::<Value>(&body) {
            // 只保留可分辨故障类型的提示，不透传可能带账号或地址的服务原文。
            let details = error.to_string().to_lowercase();
            if crate::accounts::quota_error(&error) {
                temporary = false;
                empty = status == StatusCode::TOO_MANY_REQUESTS;
                reason = "服务报告额度不足。";
            } else if [
                "no available",
                "no healthy",
                "no channel",
                "无可用",
                "暂无可用",
                "overloaded",
                "capacity",
            ]
            .iter()
            .any(|k| details.contains(k))
            {
                reason = "服务报告当前无可用通道或负载过高。";
            } else if [
                "context length",
                "context_length",
                "too many tokens",
                "too large",
                "上下文过长",
            ]
            .iter()
            .any(|k| details.contains(k))
            {
                reason = "服务报告请求或上下文过长。";
                temporary = false;
            } else if details.contains("unsupported") || details.contains("不支持") {
                reason = "服务报告不支持当前请求参数。";
                temporary = false;
            }
        }
    }
    if empty {
        exhausted.store(true, Ordering::Relaxed);
    }
    let message = format!("上游模型服务返回 HTTP {}。{reason}", status.as_u16());
    let mut failure = Failure::new(
        status,
        &format!("http_{}", status.as_u16()),
        &message,
        temporary,
    );
    failure.retry_after = retry_after;
    failure
}

async fn read_reply(mut response: reqwest::Response) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| transport_error(error, "读取回复时"))?
    {
        bytes.try_reserve(chunk.len()).map_err(|_| {
            let message = "接收模型回复时本机内存不足。";
            Failure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "route_memory",
                message,
                false,
            )
        })?;
        bytes.extend_from_slice(&chunk);
    }
    if bytes.trim_ascii().is_empty() {
        return Err(Failure::empty());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn pending_mail_only_adds_a_hint_to_the_next_tool_receipt() {
        let progress = Progress::default();
        let pending = Arc::new(AtomicBool::new(true));
        let flag = pending.clone();
        progress.bind_team_notice(move || flag.swap(false, Ordering::AcqRel));
        let mut chat = json!({"messages":[{"role":"user","content":"核对"}]});
        let before = chat.clone();
        progress.notify_team(&mut chat);
        assert_eq!(chat, before);
        assert!(pending.load(Ordering::Acquire));
        chat["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"role":"tool","content":"执行成功"}));
        progress.notify_team(&mut chat);
        progress.notify_team(&mut chat);
        let text = chat["messages"][1]["content"].as_str().unwrap();
        assert!(text.starts_with("执行成功"));
        assert_eq!(text.matches("team_chat").count(), 1);
        assert_eq!(chat["messages"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn keepalives_do_not_hide_a_stalled_conversion_or_replay_partial_tools() {
        let upstream = Router::new().route(
            "/stream",
            post(|| async {
                let chunks = futures_util::stream::unfold(0, |n| async move {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let frame = match n {
                        0 => "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"write\",\"arguments\":\"{\"}}]}}]}\n\n",
                        _ if n % 2 == 0 => "data: {\"choices\":[{\"delta\":{}}]}\n\n",
                        _ => ": keep-alive\n\n",
                    };
                    Some((Ok::<_, std::io::Error>(frame), n + 1))
                });
                axum::body::Body::from_stream(chunks)
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/stream", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let response = model_client(Duration::from_secs(2))
            .unwrap()
            .post(url)
            .send()
            .await
            .unwrap();
        let progress = Progress::default();
        let error = tokio::time::timeout(
            Duration::from_secs(3),
            chat_stream::read(response, &progress, Duration::from_millis(220)),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(error.record(&progress, 0).0, StatusCode::GATEWAY_TIMEOUT);
        assert!(progress.take_failure().unwrap().model_connection_failed());
        assert!(progress.take_preview().is_none());
        server.abort();
    }

    #[tokio::test]
    async fn model_stream_times_out_only_when_chunks_stop_arriving() {
        let upstream = Router::new().route(
            "/stream",
            post(|| async {
                let chunks = futures_util::stream::unfold(0, |n| async move {
                    if n == 4 {
                        std::future::pending::<()>().await;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Some((Ok::<_, std::io::Error>("data: progress\n\n"), n + 1))
                });
                axum::body::Body::from_stream(chunks)
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/stream", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let client = model_client(Duration::from_millis(280)).unwrap();
        let mut response = client.post(url).send().await.unwrap();
        let mut bytes = Vec::new();
        while bytes.len() < 4 * b"data: progress\n\n".len() {
            bytes.extend(response.chunk().await.unwrap().unwrap());
        }
        assert_eq!(bytes, b"data: progress\n\n".repeat(4));
        let stalled = tokio::time::timeout(Duration::from_secs(3), response.chunk()).await;
        assert!(stalled.unwrap().unwrap_err().is_timeout());
        server.abort();
    }

    #[tokio::test]
    async fn same_protocol_delivers_first_event_while_the_upstream_is_open() {
        use futures_util::{StreamExt, stream};
        let release = Arc::new(tokio::sync::Notify::new());
        let gate = release.clone();
        let upstream = Router::new().route(
            "/responses",
            post(move |Json(input): Json<Value>| {
                assert_eq!(input["reasoning"]["effort"], "max");
                let gate = gate.clone();
                async move {
                    let first = stream::once(async { Ok::<_, std::io::Error>("data: first\n\n") });
                    let last = stream::once(async move {
                        gate.notified().await;
                        Ok("data: last\n\n")
                    });
                    axum::body::Body::from_stream(first.chain(last))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Provider {
            id: "fixture".into(),
            name: "fixture".into(),
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            protocol: ApiProtocol::OpenAiResponses,
            auth_kind: AuthKind::Bearer,
            credential: hanaloom_core::CredentialRef::None,
            models: vec![],
            source: "manual".into(),
            tool_catalog_loaded: false,
        };
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let route =
            Route::start(&provider, "selected", ApiProtocol::OpenAiResponses, true).unwrap();
        let mut response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("{}/responses", route.endpoint))
            .bearer_auth(route.token.as_str())
            .timeout(Duration::from_secs(5))
            .json(&json!({"stream":true,"input":"test","reasoning":{"effort":"xhigh"}}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            &response.chunk().await.unwrap().unwrap()[..],
            b"data: first\n\n"
        );
        release.notify_one();
        assert_eq!(response.text().await.unwrap(), "data: last\n\n");
        server.abort();
    }

    #[tokio::test]
    async fn streamed_tools_keep_usage_without_inventing_output_limits() {
        let upstream = Router::new().route(
            "/chat/completions",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["stream"], true);
                assert_eq!(body["stream_options"]["include_usage"], true);
                assert_eq!(body["tools"][0]["function"]["name"], "read_file");
                for key in ["max_tokens", "max_output_tokens", "max_completion_tokens"] {
                    assert!(body.get(key).is_none());
                }
                let truncated = body["messages"][0]["content"] == "truncated";
                let mut data = if truncated {
                    String::new()
                } else {
                    format!(": {}\n\n", "x".repeat(8 * 1024 * 1024))
                };
                data.push_str("data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-a\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\"}}]}}]}\n\n");
                if truncated {
                    data.push_str("data: {\"choices\":[{\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":18,\"completion_tokens\":8192,\"completion_tokens_details\":{\"reasoning_tokens\":120}}}\n\n");
                } else {
                    data.push_str("data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":18,\"completion_tokens\":24698}}\n\n");
                }
                data.push_str("data: [DONE]\n\n");
                ([("content-type", "text/event-stream")], data)
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Provider {
            id: "fixture".into(),
            name: "fixture".into(),
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            protocol: ApiProtocol::OpenAiChat,
            auth_kind: AuthKind::ApiKey,
            credential: hanaloom_core::CredentialRef::None,
            models: vec![],
            source: "manual".into(),
            tool_catalog_loaded: false,
        };
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let route =
            Route::start(&provider, "selected", ApiProtocol::OpenAiResponses, false).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let send = |text: &str| {
            client
                .post(format!("{}/responses", route.endpoint))
                .bearer_auth(route.token.as_str())
                .json(&json!({"input":text,"stream":true,"tools":[{"type":"function","name":"read_file","parameters":{"type":"object"}}]}))
                .send()
        };
        let result = send("read").await.unwrap().text().await.unwrap();
        assert!(result.contains("response.completed") && result.contains("call-a"));
        assert!(result.contains("\"output_tokens\":24698"));
        let rejected = send("truncated").await.unwrap();
        assert_eq!(rejected.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let message = rejected.text().await.unwrap();
        assert!(!message.contains("call-a") && !message.contains("response.completed"));
        assert!(message.contains("未指定输出上限") && message.contains("8192"));
        assert!(message.contains("思考 120"));
        assert_eq!(route.progress.take_failure().unwrap().code, "route_length");
        server.abort();
    }

    #[tokio::test]
    async fn converted_request_discards_partial_tools_then_returns_one_complete_reply() {
        let (route, calls, server) = fixture(ApiProtocol::OpenAiResponses, |n| match n {
            0 => StatusCode::BAD_GATEWAY.into_response(),
            1 => ([("content-type","text/event-stream")],
                "data: {\"choices\":[{\"delta\":{\"content\":\"partial\",\"tool_calls\":[{\"index\":0,\"id\":\"discard\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\"}}]}}]}\n\n").into_response(),
            2 => Json(json!({"choices":[{"finish_reason":"stop","message":{"content":" "}}]})).into_response(),
            _ => Json(json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{"id":"only-once","function":{"name":"read_file","arguments":"{}"}}]}}],"usage":{"prompt_tokens":7,"completion_tokens":3}})).into_response()
        }).await;
        let result = request(&route)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let output = result.text().await.unwrap();
        assert!(
            output.contains("only-once")
                && !output.contains("discard")
                && !output.contains("partial")
        );
        assert!(route.progress.take_failure().is_none());
        assert!(route.progress.take_preview().is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        server.abort();
    }

    async fn fixture(
        downstream: ApiProtocol,
        reply: impl Fn(usize) -> Response + Send + Sync + 'static,
    ) -> (Route, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let reply = Arc::new(reply);
        let upstream = Router::new().route(
            "/chat/completions",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let reply = reply.clone();
                let n = count.fetch_add(1, Ordering::SeqCst);
                async move {
                    if ["authorization", "x-api-key", "x-goog-api-key"]
                        .iter()
                        .any(|key| headers.contains_key(*key))
                    {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    assert_eq!(body["model"], "fixture");
                    assert_eq!(body["messages"][0]["content"], "once");
                    reply(n)
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Provider {
            id: "fixture".into(),
            name: "fixture".into(),
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            protocol: ApiProtocol::OpenAiChat,
            auth_kind: AuthKind::Bearer,
            credential: hanaloom_core::CredentialRef::None,
            models: vec![],
            source: "manual".into(),
            tool_catalog_loaded: false,
        };
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        (
            Route::start(&provider, "fixture", downstream, false).unwrap(),
            calls,
            server,
        )
    }

    fn request(route: &Route) -> reqwest::RequestBuilder {
        let (path, body) = if route.downstream == ApiProtocol::OpenAiChat {
            (
                "chat/completions",
                json!({"stream":true,"messages":[{"role":"user","content":"once"}]}),
            )
        } else {
            (
                "responses",
                json!({"input":"once","stream":true,"tools":[{"type":"function","name":"read_file","parameters":{"type":"object"}}]}),
            )
        };
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("{}/{path}", route.endpoint))
            .bearer_auth(route.token.as_str())
            .json(&body)
    }

    #[tokio::test]
    async fn keyless_routes_omit_auth_headers_on_direct_and_converted_requests() {
        for protocol in [ApiProtocol::OpenAiChat, ApiProtocol::OpenAiResponses] {
            let (route, calls, server) = fixture(protocol, |_| {
                Json(json!({
                    "choices":[{"finish_reason":"stop","message":{"content":"ok"}}],
                    "usage":{"prompt_tokens":2,"completion_tokens":1}
                }))
                .into_response()
            })
            .await;
            let response = request(&route).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            server.abort();
        }
    }

    #[tokio::test]
    async fn streamed_service_error_reconnects_without_replaying_unfinished_edits() {
        let (route, calls, server) = fixture(ApiProtocol::OpenAiResponses, |n| match n {
            0 => ([("content-type","text/event-stream")],
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"discard\",\"function\":{\"name\":\"edit\",\"arguments\":\"{\"}}]}}]}\n\ndata: {\"error\":{\"message\":\"private-body\"}}\n\n").into_response(),
            _ => Json(json!({"choices":[{"finish_reason":"stop","message":{"content":"recovered"}}],"usage":{"prompt_tokens":10,"completion_tokens":3}})).into_response()
        }).await;
        let output = request(&route)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(
            output.contains("recovered")
                && !output.contains("discard")
                && !output.contains("private-body")
        );
        assert_eq!(
            route.progress.take_reconnect().as_deref(),
            Some("第 1 次重连成功，已收到模型响应。")
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn explicit_stream_refusals_end_without_retry_or_private_details() {
        for detail in [
            json!({"code":"insufficient_quota"}),
            json!({"status":"401"}),
            json!({"type":"invalid_request_error"}),
            json!({"code":"context_length_exceeded"}),
            json!({"code":"content_filter"}),
            json!({"statusCode":402}),
        ] {
            let (route, calls, server) = fixture(ApiProtocol::OpenAiResponses, move |_| {
                let mut detail = detail.clone();
                detail["message"] = json!("private-body");
                (
                    [("content-type", "text/event-stream")],
                    format!("data: {}\n\n", json!({"error":detail})),
                )
                    .into_response()
            })
            .await;
            let response = request(&route).send().await.unwrap();
            assert!(!response.status().is_success());
            assert!(!response.text().await.unwrap().contains("private-body"));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert!(
                !route
                    .progress
                    .take_failure()
                    .unwrap()
                    .model_connection_failed()
            );
            server.abort();
        }
    }

    #[tokio::test]
    async fn exactly_five_reconnects_preserve_final_http_failure() {
        let (route, calls, server) = fixture(ApiProtocol::OpenAiChat, |n| {
            if n < 5 {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            }
            .into_response()
        })
        .await;
        let response = request(&route).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(calls.load(Ordering::SeqCst), 6);
        let failure = route.progress.take_failure().unwrap();
        assert_eq!(failure.code, "http_503");
        assert!(failure.message.contains("5/5"));
        assert!(response.text().await.unwrap().contains("5/5"));
        server.abort();
    }

    #[tokio::test]
    async fn rejected_requests_and_quota_do_not_reconnect() {
        for status in [
            StatusCode::BAD_REQUEST,
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::UNPROCESSABLE_ENTITY,
        ] {
            let (route, calls, server) = fixture(ApiProtocol::OpenAiResponses, move |_| {
                (
                    status,
                    Json(json!({"error":{"code":"insufficient_quota","message":"private-body"}})),
                )
                    .into_response()
            })
            .await;
            let response = request(&route).send().await.unwrap();
            assert_eq!(response.status(), status);
            assert!(!response.text().await.unwrap().contains("private-body"));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(
                route.exhausted.load(Ordering::Acquire),
                status == StatusCode::TOO_MANY_REQUESTS
            );
            server.abort();
        }
    }

    #[tokio::test]
    async fn stopping_during_backoff_prevents_the_next_request() {
        let (route, calls, server) = fixture(ApiProtocol::OpenAiChat, |_| {
            StatusCode::BAD_GATEWAY.into_response()
        })
        .await;
        let cancel = Arc::new(AtomicBool::new(false));
        route.progress.bind_cancel(cancel.clone());
        let sending = tokio::spawn(request(&route).send());
        let label = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(label) = route.progress.take_reconnect() {
                    break label;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(label.contains("1/5") && label.contains("502"));
        cancel.store(true, Ordering::Release);
        assert_eq!(sending.await.unwrap().unwrap().status(), StatusCode::GONE);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn empty_native_stream_reconnects_but_bytes_already_sent_are_never_replayed() {
        let (route, calls, server) = fixture(ApiProtocol::OpenAiChat, |n| {
            if n == 0 {
                "".into_response()
            } else {
                "data: first\n\n".into_response()
            }
        })
        .await;
        assert_eq!(
            request(&route).send().await.unwrap().text().await.unwrap(),
            "data: first\n\n"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn local_timeout_is_not_reported_as_an_upstream_http_failure() {
        let upstream = Router::new()
            .route("/error", post(|| async { StatusCode::BAD_GATEWAY }))
            .route(
                "/wait",
                post(|| async {
                    std::future::pending::<()>().await;
                    StatusCode::OK
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let response = client
            .post(format!("{endpoint}/error"))
            .send()
            .await
            .unwrap();
        let progress = Progress::default();
        let upstream_error = http_error(response, &AtomicBool::new(false))
            .await
            .record(&progress, 0);
        assert_eq!(upstream_error.0, StatusCode::BAD_GATEWAY);
        assert_eq!(upstream_error.1, "上游模型服务返回 HTTP 502。");
        assert_eq!(progress.take_failure().unwrap().code, "http_502");
        let error = client
            .post(format!("{endpoint}/wait"))
            .timeout(Duration::from_millis(80))
            .send()
            .await
            .unwrap_err();
        let local_error = transport_error(error, "等待响应时").record(&progress, 0);
        assert_eq!(local_error.0, StatusCode::GATEWAY_TIMEOUT);
        assert!(local_error.1.contains("本机产生"));
        assert!(!local_error.1.contains(&endpoint));
        assert_eq!(progress.take_failure().unwrap().code, "network_timeout");
        server.abort();
    }

    #[tokio::test]
    async fn messages_route_preserves_tool_names_results_and_rejects_incomplete_calls() {
        let upstream = Router::new().route(
            "/chat/completions",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["stream"], false);
                assert_eq!(body["tools"][0]["function"]["name"], "read_file");
                let corrected = body["messages"][0]["role"] == "system";
                let prompt = &body["messages"][usize::from(corrected)]["content"];
                if corrected {
                    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
                    assert_eq!(body["messages"][1]["role"], "user");
                    assert!(body["messages"][0]["content"].as_str().unwrap().contains("未执行"));
                    assert_ne!(body["tool_choice"], "none");
                    assert!(matches!(prompt.as_str(), Some("incomplete" | "plain-call")));
                    if prompt == "plain-call" {
                        return Json(json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{"id":"corrected-1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"test.txt\"}"}}]}}],"usage":{"prompt_tokens":12,"completion_tokens":4}}));
                    }
                }
                if prompt == "incomplete" {
                    assert!(body["messages"].as_array().unwrap().len() <= 2);
                    return Json(json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{"id":"bad","function":{"name":"read_file","arguments":"{"}}]}}],"usage":{"prompt_tokens":8,"completion_tokens":3}}));
                }
                if prompt == "truncated" || prompt == "plain-call" {
                    assert_eq!(body["max_tokens"], 8192);
                    if body["messages"].as_array().unwrap().len() == 1 {
                        if prompt == "plain-call" {
                            return Json(json!({"choices":[{"finish_reason":"stop","message":{"content":"<｜｜DSML｜｜ calls>\n<｜｜DSML｜｜ invoke name=\"read_file\">\n</｜｜DSML｜｜ invoke>\n</｜｜DSML｜｜ calls>"}}],"usage":{"prompt_tokens":10,"completion_tokens":18}}));
                        }
                        return Json(json!({"choices":[{"finish_reason":"length","message":{"tool_calls":[{"id":"partial"}]}}],"usage":{"prompt_tokens":10,"completion_tokens":8192}}));
                    }
                    panic!("协议路由不得代替用户追加指令");
                }
                let message = if body["messages"].as_array().unwrap().len() > 1 {
                    assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "read-1");
                    assert_eq!(body["messages"][2]["role"], "tool");
                    assert_eq!(body["messages"][2]["tool_call_id"], "read-1");
                    assert_eq!(body["messages"][2]["content"], "actual file content");
                    json!({"content":"verified"})
                } else {
                    json!({"content":null,"tool_calls":[{"id":"read-1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"test.txt\"}"}}]})
                };
                Json(json!({"choices":[{"finish_reason":if message["tool_calls"].is_array() {"tool_calls"} else {"stop"},"message":message}],"usage":{"prompt_tokens":8,"completion_tokens":3}}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Provider {
            id: "fixture".into(),
            name: "fixture".into(),
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            protocol: ApiProtocol::OpenAiChat,
            auth_kind: AuthKind::ApiKey,
            credential: hanaloom_core::CredentialRef::None,
            models: vec![],
            source: "manual".into(),
            tool_catalog_loaded: false,
        };
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let route = Route::start(&provider, "selected", ApiProtocol::Anthropic, false).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut input = json!({"messages":[{"role":"user","content":"read test.txt"}],"tools":[{"name":"read_file","input_schema":{"type":"object","properties":{"path":{"type":"string"}}}}]});
        let send = |input: Value| {
            client
                .post(format!("{}/messages", route.endpoint))
                .header("x-api-key", route.token.as_str())
                .json(&input)
                .send()
        };
        let response: Value = send(input.clone()).await.unwrap().json().await.unwrap();
        assert_eq!(response["stop_reason"], "tool_use");
        let mut attempt = input.clone();
        attempt["max_tokens"] = json!(8192);
        attempt["messages"][0]["content"] = json!("truncated");
        assert_eq!(
            send(attempt.clone()).await.unwrap().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let reason = route.progress.take_failure().unwrap();
        assert_eq!(reason.code, "route_length");
        assert!(reason.message.contains("max_tokens=8192"));
        attempt["messages"][0]["content"] = json!("plain-call");
        let fixed: Value = send(attempt).await.unwrap().json().await.unwrap();
        assert_eq!(fixed["content"].as_array().unwrap().len(), 1);
        assert_eq!(fixed["content"][0]["id"], "corrected-1");
        assert_eq!(fixed["content"][0]["input"]["path"], "test.txt");
        assert!(route.progress.take_failure().is_none());
        assert!(
            route
                .progress
                .take_reconnect()
                .unwrap()
                .contains("原模型修正")
        );
        let mut disabled = input.clone();
        disabled["tool_choice"] = json!({"type":"none"});
        disabled["max_tokens"] = json!(8192);
        disabled["messages"][0]["content"] = json!("plain-call");
        assert_eq!(
            send(disabled).await.unwrap().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(response["content"][0]["name"], "read_file");
        assert_eq!(response["content"][0]["input"]["path"], "test.txt");
        let stream = wire::stream(&ApiProtocol::Anthropic, &response);
        assert!(stream.contains("\"name\":\"read_file\""));
        input["messages"].as_array_mut().unwrap().extend([
            json!({"role":"assistant","content":response["content"]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"read-1","content":"actual file content"}]}),
        ]);
        let result: Value = send(input.clone()).await.unwrap().json().await.unwrap();
        assert_eq!(result["content"][0]["text"], "verified");
        input["messages"] = json!([{"role":"user","content":"incomplete"}]);
        assert_eq!(
            send(input).await.unwrap().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            route.progress.take_failure().unwrap().code,
            "route_tool_call"
        );
        server.abort();
    }

    #[tokio::test]
    async fn native_anthropic_route_keeps_blocks_and_replaces_loopback_authentication() {
        let server = Router::new().route(
            "/v1/messages",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                assert!(
                    !headers.contains_key("x-api-key") && !headers.contains_key("authorization")
                );
                assert_eq!(body["model"], "selected");
                assert_eq!(body["stream"], true);
                assert_eq!(headers["anthropic-beta"], "fixture-feature");
                "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Provider {
            id: "fixture".into(),
            name: "fixture".into(),
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            protocol: ApiProtocol::Anthropic,
            auth_kind: AuthKind::ApiKey,
            credential: hanaloom_core::CredentialRef::None,
            models: vec![],
            source: "manual".into(),
            tool_catalog_loaded: false,
        };
        let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let route = Route::start(&provider, "selected", ApiProtocol::Anthropic, false).unwrap();
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("{}/messages", route.endpoint))
            .header("x-api-key", route.token.as_str())
            .header("anthropic-beta", "fixture-feature")
            .json(&json!({"model":"other","stream":true}))
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        assert_eq!(
            response.text().await.unwrap(),
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
        );
        task.abort();
    }

    #[tokio::test]
    async fn route_authentication_model_lock_and_shutdown_are_enforced() {
        const MODEL: &str = "deepseek-v4.1-flash-1214";
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let upstream=Router::new().route("/chat/completions",post(move |Json(body):Json<Value>| {
            let counter=Arc::clone(&counter);
            async move {
                assert_eq!(body["model"],MODEL);
                assert_eq!(body["reasoning_effort"], "max");
                counter.fetch_add(1,Ordering::SeqCst);
                Json(json!({"choices":[{"finish_reason":"stop","message":{"content":"fixture reply"}}],"usage":{"prompt_tokens":8,"completion_tokens":3}}))
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Provider {
            id: "fixture".into(),
            name: "fixture".into(),
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            protocol: ApiProtocol::OpenAiChat,
            auth_kind: hanaloom_core::AuthKind::ApiKey,
            credential: hanaloom_core::CredentialRef::None,
            models: vec![],
            source: "manual".into(),
            tool_catalog_loaded: false,
        };
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let resolved =
            super::super::resolved_model(&hanaloom_core::Snapshot::default(), &provider, MODEL);
        assert_eq!(
            resolved.preset.unwrap().definition.unwrap().id,
            "deepseek-v4.1-flash"
        );
        let route =
            Route::start(&provider, &resolved.model_id, ApiProtocol::Anthropic, true).unwrap();
        let url = format!("{}/messages", route.endpoint);
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let input = json!({"model":"unrequested-fallback","messages":[{"role":"user","content":"fixture"}],"stream":true});
        assert_eq!(
            client
                .post(&url)
                .json(&input)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .post(&url)
                .header("origin", "https://example.invalid")
                .header("x-api-key", route.token.as_str())
                .json(&input)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let response = client
            .post(&url)
            .header("x-api-key", route.token.as_str())
            .json(&input)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        let output = response.text().await.unwrap();
        assert!(output.contains("fixture reply") && output.contains("message_stop"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        drop(route);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(client.post(&url).json(&input).send().await.is_err());
        server.abort();
    }
}
