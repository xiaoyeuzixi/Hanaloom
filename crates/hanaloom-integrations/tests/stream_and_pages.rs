use hanaloom_core::*;
use hanaloom_integrations::http;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

async fn serve(
    bodies: Vec<&'static str>,
    content_type: &'static str,
) -> (Provider, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1beta", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for body in bodies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut buffer = [0; 4096];
                let n = socket.read(&mut buffer).await.unwrap();
                bytes.extend_from_slice(&buffer[..n]);
                if n == 0 {
                    break;
                }
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                    let size: usize = headers
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + size {
                        break;
                    }
                }
            }
            requests.push(String::from_utf8(bytes).unwrap());
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
        requests
    });
    (
        Provider {
            id: uuid::Uuid::new_v4().to_string(),
            name: "测试".into(),
            base_url: url,
            protocol: ApiProtocol::OpenAiResponses,
            auth_kind: AuthKind::ApiKey,
            credential: CredentialRef::None,
            models: vec![ModelEntry {
                id: "fixture".into(),
                name: "fixture".into(),
                source: "manual".into(),
                capabilities: Default::default(),
            }],
            source: "manual".into(),
            tool_catalog_loaded: false,
        },
        task,
    )
}

#[tokio::test]
async fn responses_stream_requires_completed_event_and_handles_crlf() {
    let complete = "event: response.completed\r\ndata: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"content\":[{\"text\":\"OK\"}]}]}}\r\n\r\n";
    let (provider, request) = serve(vec![complete], "text/event-stream").await;
    assert!(
        http::test_model(&provider, "synthetic-key", "fixture")
            .await
            .unwrap()
            .succeeded
    );
    let requests = request.await.unwrap();
    assert!(
        requests[0].contains("\"stream\":true")
            && requests[0].contains("\"store\":false")
            && requests[0].contains("input_text")
    );
    let (provider, request) = serve(
        vec!["data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n"],
        "text/event-stream",
    )
    .await;
    assert_eq!(
        http::test_model(&provider, "", "fixture")
            .await
            .unwrap_err()
            .code,
        "incomplete_stream"
    );
    request.await.unwrap();
}

#[tokio::test]
async fn gemini_discovery_reads_the_next_page_on_the_same_endpoint() {
    let (mut provider, requests) = serve(
        vec![
            r#"{"models":[{"name":"models/first"}],"nextPageToken":"second-page"}"#,
            r#"{"models":[{"name":"models/second"}]}"#,
        ],
        "application/json",
    )
    .await;
    provider.protocol = ApiProtocol::Gemini;
    let models = http::discover(&provider, "").await.unwrap();
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert!(requests.await.unwrap()[1].starts_with("GET /v1beta/models?pageToken=second-page "));
}
