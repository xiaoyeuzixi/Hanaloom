use hanaloom_core::*;
use hanaloom_integrations::http;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

async fn server(status: u16, body: &str, extra: &str) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    );
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        loop {
            let mut buffer = [0; 4096];
            let n = socket.read(&mut buffer).await.unwrap();
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..n]);
            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]).to_lowercase();
                let size: usize = headers
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                if request.len() >= end + 4 + size {
                    break;
                }
            }
        }
        let _ = socket.write_all(response.as_bytes()).await;
        String::from_utf8(request).unwrap()
    });
    (address, task)
}

fn provider(base_url: String, protocol: ApiProtocol) -> Provider {
    Provider {
        id: uuid::Uuid::new_v4().to_string(),
        name: "测试".into(),
        base_url,
        protocol,
        auth_kind: AuthKind::ApiKey,
        credential: CredentialRef::None,
        models: vec![ModelEntry {
            id: "fixture-model".into(),
            name: "fixture-model".into(),
            source: "manual".into(),
            capabilities: Default::default(),
        }],
        source: "manual".into(),
        tool_catalog_loaded: false,
    }
}

#[tokio::test]
async fn discovery_preserves_model_ids_without_inventing_capabilities() {
    let (url, request) = server(
        200,
        r#"{"data":[{"id":"CN/custom-model","context_window":131072},{"id":"CN/custom-model"},{"id":"fixture-model","inputTokenLimit":1000000}]}"#,
        "",
    )
    .await;
    let models = http::discover(
        &provider(format!("{url}/v1"), ApiProtocol::OpenAiChat),
        "synthetic-key",
    )
    .await
    .unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "CN/custom-model");
    assert_eq!(models[0].capabilities.context_window, Some(131072));
    assert_eq!(models[1].capabilities.context_window, None);
    let request = request.await.unwrap().to_lowercase();
    assert!(
        request.starts_with("get /v1/models ")
            && request.contains("authorization: bearer synthetic-key")
    );
}

#[tokio::test]
async fn all_four_protocols_send_the_correct_requests_and_require_a_text_response() {
    for (protocol, path, body, header) in [
        (
            ApiProtocol::OpenAiChat,
            "/v1/chat/completions",
            r#"{"choices":[{"message":{"content":"OK"}}]}"#,
            "authorization: bearer",
        ),
        (
            ApiProtocol::OpenAiResponses,
            "/v1/responses",
            r#"{"output":[{"content":[{"type":"output_text","text":"OK"}]}]}"#,
            "authorization: bearer",
        ),
        (
            ApiProtocol::Anthropic,
            "/v1/messages",
            r#"{"content":[{"type":"text","text":"OK"}]}"#,
            "x-api-key:",
        ),
        (
            ApiProtocol::Gemini,
            "/v1/models/fixture-model:generateContent",
            r#"{"candidates":[{"content":{"parts":[{"text":"OK"}]}}]}"#,
            "x-goog-api-key:",
        ),
    ] {
        let (url, request) = server(200, body, "").await;
        let result = http::test_model(
            &provider(format!("{url}/v1"), protocol),
            "synthetic-key",
            "fixture-model",
        )
        .await
        .unwrap();
        assert!(result.succeeded);
        let request = request.await.unwrap();
        assert!(request.starts_with(&format!("POST {path} ")), "{path}");
        assert!(request.to_lowercase().contains(header));
        assert!(!request.contains("temperature") && !request.contains("reasoning_effort"));
    }
}

#[tokio::test]
async fn errors_are_redacted_and_redirects_are_not_followed() {
    for (status, body, extra, code) in [
        (
            401,
            r#"{"error":"synthetic-sensitive-content"}"#,
            "",
            "http_401",
        ),
        (
            302,
            "",
            "Location: https://must-not-contact.invalid/\r\n",
            "http_302",
        ),
        (200, r#"{"choices":[]}"#, "", "empty_completion"),
    ] {
        let (url, request) = server(status, body, extra).await;
        let error = http::test_model(
            &provider(url, ApiProtocol::OpenAiChat),
            "synthetic-key",
            "fixture-model",
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, code);
        assert!(!error.message.contains("synthetic"));
        request.await.unwrap();
    }
}

#[tokio::test]
async fn rejects_oversized_and_empty_discovery() {
    for (body, code) in [
        (" ".repeat(4 * 1024 * 1024 + 1), "response_limit"),
        ("{\"data\":[]}".into(), "empty_models"),
    ] {
        let (url, request) = server(200, &body, "").await;
        assert_eq!(
            http::discover(&provider(url, ApiProtocol::OpenAiChat), "")
                .await
                .unwrap_err()
                .code,
            code
        );
        request.await.unwrap();
    }
}

#[test]
fn rejects_credentials_in_urls_and_remote_plaintext() {
    for url in [
        "http://example.com/v1",
        "https://user:pass@example.com",
        "https://example.com?api_key=secret",
        "file:///tmp/config",
    ] {
        assert!(http::normalize_url(url).is_err());
    }
    assert_eq!(
        http::normalize_url("http://127.0.0.1:8000/v1/").unwrap(),
        "http://127.0.0.1:8000/v1"
    );
}

#[tokio::test]
async fn search_protocols_keep_only_traceable_results_and_report_partial_failure() {
    use hanaloom_integrations::research;
    let rows = serde_json::json!({"results":[
        {"url":"https://example.org/page","title":"标题","snippet":"托管摘要","content":"索引摘要"},
        {"url":"https://example.org/page#section","title":"重复"},
        {"url":"file:///local","title":"非法地址"}
    ],"unresponsive_engines":[["engine","timeout"]]});
    for (provider, path, snippet) in [
        (SearchProvider::Searxng, "/search", "索引摘要"),
        (SearchProvider::Deepseek, "/v1/tools/search", "托管摘要"),
        (SearchProvider::Mwmbl, "/api/v2/search/", "索引摘要"),
    ] {
        let (base, received) = server(200, &rows.to_string(), "").await;
        let connection = SearchConnection {
            id: "fixture".into(),
            provider,
            endpoint: format!("{base}{path}"),
            credential_id: None,
            verified_at: None,
        };
        let found = research::search(&connection, "SQLite + Rust", "01234567-89ab-cdef")
            .await
            .unwrap();
        let request = received.await.unwrap();
        if provider == SearchProvider::Deepseek {
            assert!(request.starts_with(&format!("POST {path} ")));
            let (_, body) = request.split_once("\r\n\r\n").unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(body).unwrap(),
                serde_json::json!({"query":"SQLite + Rust","count":5})
            );
        } else {
            assert!(request.starts_with(&format!("GET {path}?q=SQLite+%2B+Rust")));
            assert_eq!(
                request.contains("format=json"),
                provider == SearchProvider::Searxng
            );
        }
        assert_eq!(found.partial, provider == SearchProvider::Searxng);
        assert_eq!(found.sources.len(), 1);
        assert_eq!(found.sources[0].snippet, snippet);
        assert_eq!(found.sources[0].id, "W0123456789ab-1");
    }
}

#[tokio::test]
async fn search_distinguishes_empty_results_from_upstream_and_protocol_errors() {
    use hanaloom_integrations::research;
    for (status, body, code) in [
        (200, r#"{"results":[]}"#, None),
        (
            200,
            r#"{"results":[],"unresponsive_engines":[["engine","timeout"]]}"#,
            Some("search_upstream"),
        ),
        (200, r#"{"wrong":[]}"#, Some("search_protocol")),
        (429, "", Some("search_http_429")),
        (302, "", Some("search_http_302")),
    ] {
        let (base, received) = server(status, body, "").await;
        let connection = SearchConnection {
            id: "fixture".into(),
            provider: SearchProvider::Searxng,
            endpoint: format!("{base}/search"),
            credential_id: None,
            verified_at: None,
        };
        let result = research::search(&connection, "SQLite", "fixture").await;
        if let Some(code) = code {
            assert_eq!(result.err().unwrap().code, code);
        } else {
            assert!(result.unwrap().sources.is_empty());
        }
        received.await.unwrap();
    }
}
