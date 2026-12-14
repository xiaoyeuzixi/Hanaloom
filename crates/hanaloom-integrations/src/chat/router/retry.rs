//! 一次模型请求共用一个重连预算。只有尚未交给 CLI 的回复可以丢弃重收。
use super::{Connection, Duration, HeaderMap, Progress, StatusCode, http_error, transport_error};
use hanaloom_core::AppError;
use std::time::SystemTime;

const MAX_RECONNECTS: u8 = 5;

#[derive(Debug)]
pub(super) struct Failure {
    status: StatusCode,
    error: AppError,
    temporary: bool,
    pub(super) retry_after: Option<Duration>,
}

impl Failure {
    pub(super) fn new(status: StatusCode, code: &str, message: &str, temporary: bool) -> Self {
        Self {
            status,
            error: AppError::new(code, message),
            temporary,
            retry_after: None,
        }
    }

    pub(super) fn empty() -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "route_empty",
            "上游模型返回空回复。",
            true,
        )
    }

    pub(super) fn record(self, progress: &Progress, retries: u8) -> (StatusCode, String) {
        let code = if !self.temporary && self.error.model_connection_failed() {
            "route_rejected"
        } else {
            &self.error.code
        };
        let mut message = self.error.message;
        if retries > 0 {
            message.push_str(&format!("已重连 {retries}/{MAX_RECONNECTS} 次。"));
        }
        progress.failed(code, &message);
        (self.status, message)
    }
}

pub(super) fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get("retry-after")?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        SystemTime::from(date)
            .duration_since(SystemTime::now())
            .unwrap_or_default(),
    )
}

fn delay(attempt: u8, minimum: Option<Duration>) -> Duration {
    let base = Duration::from_millis(500 << attempt);
    let jitter = uuid::Uuid::new_v4().as_u128() % (base.as_millis() / 2);
    base.max(minimum.unwrap_or_default())
        .saturating_add(Duration::from_millis(jitter as u64))
}

pub(super) async fn send<T, F>(
    request: reqwest::RequestBuilder,
    state: &Connection,
    receive: impl Fn(reqwest::Response) -> F,
) -> Result<T, (StatusCode, String)>
where
    F: Future<Output = Result<T, Failure>>,
{
    let progress = &state.progress;
    let mut retries = 0;
    loop {
        if progress.stopped() {
            return Err((StatusCode::GONE, "已停止。".into()));
        }
        // JSON 请求体可共享底层字节，重连时不再转换图片、拼装历史或调用任何工具。
        let Some(next) = request.try_clone() else {
            return Err(Failure::new(
                StatusCode::BAD_REQUEST,
                "route_request",
                "无法构造模型请求。",
                false,
            )
            .record(progress, retries));
        };
        let result = match next.send().await {
            Ok(response) if response.status().is_success() => receive(response).await,
            Ok(response) => Err(http_error(response, &state.exhausted).await),
            Err(error) => {
                let phase = if error.is_connect() {
                    "建立连接时"
                } else {
                    "等待响应时"
                };
                Err(transport_error(error, phase))
            }
        };
        let failure = match result {
            Ok(value) => {
                if retries > 0 && !progress.stopped() {
                    progress.recovered(retries);
                }
                return Ok(value);
            }
            Err(failure) => failure,
        };
        if !failure.temporary || retries == MAX_RECONNECTS {
            return Err(failure.record(progress, retries));
        }
        let wait = delay(retries, failure.retry_after);
        let Some(until) = tokio::time::Instant::now().checked_add(wait) else {
            return Err(failure.record(progress, retries));
        };
        retries += 1;
        progress.reconnect(format!(
            "{}将在 {:.1} 秒后重连 · {retries}/{MAX_RECONNECTS}",
            failure.error.message,
            wait.as_secs_f64()
        ));
        // 会话退出会销毁路由运行时，取消等待中的请求。唤起下一次发送前再次核对停止标记。
        tokio::time::sleep_until(until).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_respects_seconds_dates_and_jitter() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "7".parse().unwrap());
        assert_eq!(retry_after(&headers), Some(Duration::from_secs(7)));
        assert!(delay(0, retry_after(&headers)) >= Duration::from_secs(7));
        headers.insert(
            "retry-after",
            "Sun, 06 Nov 1994 08:49:37 GMT".parse().unwrap(),
        );
        assert_eq!(retry_after(&headers), Some(Duration::ZERO));
        headers.insert("retry-after", "unknown".parse().unwrap());
        assert!(retry_after(&headers).is_none());
        for n in 0..MAX_RECONNECTS {
            let base = Duration::from_millis(500 << n);
            assert!((base..base + base / 2).contains(&delay(n, None)));
        }
    }
}
