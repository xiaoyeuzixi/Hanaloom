//! 固定来源的分段下载。每次只在内存中保留几个分块，重试不重复累计进度。
use super::pack::{Archive, integrity, storage};
use hanaloom_core::AppError;
use reqwest::{Client, StatusCode, Url, header};
use std::{io::SeekFrom, path::Path, time::Duration};
use tokio::{
    io::{AsyncSeekExt, AsyncWriteExt},
    task::JoinSet,
};

const BLOCK: u32 = 1024 * 1024;
const PARALLEL: usize = 4;

fn network() -> AppError {
    AppError::new(
        "voice_network",
        "语音包下载中断，请检查网络能否访问 GitHub 后重试。",
    )
}

fn trusted(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
}

pub(super) fn client() -> Result<Client, AppError> {
    Client::builder()
        .user_agent("Hanaloom")
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 4 && trusted(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| network())
}

async fn block(
    client: &Client,
    url: &Url,
    start: u32,
    size: u32,
) -> Result<(Url, Vec<u8>), AppError> {
    let end = (start + BLOCK).min(size) - 1;
    let expected = (end - start + 1) as usize;
    let mut response = client
        .get(url.clone())
        .header(header::RANGE, format!("bytes={start}-{end}"))
        .send()
        .await
        .map_err(|_| network())?;
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(network());
    }
    if response
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        != Some(format!("bytes {start}-{end}/{size}").as_str())
    {
        return Err(integrity());
    }
    let mut bytes = Vec::with_capacity(expected);
    while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
        if bytes.len() + chunk.len() > expected {
            return Err(integrity());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != expected {
        return Err(network());
    }
    Ok((response.url().clone(), bytes))
}

pub(super) async fn archive(
    client: &Client,
    dest: &Path,
    spec: &Archive,
    mut progress: impl FnMut(u32),
) -> Result<(), AppError> {
    let source = Url::parse(&format!(
        "https://github.com/k2-fsa/sherpa-onnx/releases/download/{}/{}.tar.bz2",
        spec.tag, spec.name
    ))
    .map_err(|_| network())?;
    let mut url = source.clone();
    let mut file = tokio::fs::File::create_new(dest)
        .await
        .map_err(|_| storage())?;
    let size = spec.bytes;
    let mut queue = JoinSet::new();
    let mut next = 0;
    while next < size || !queue.is_empty() {
        while next < size && queue.len() < PARALLEL {
            let (client, source, url, start) = (client.clone(), source.clone(), url.clone(), next);
            next += BLOCK;
            queue.spawn(async move {
                let mut result = block(&client, &url, start, size).await;
                for delay in [1, 3] {
                    if result.is_ok() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                    result = block(&client, &source, start, size).await;
                }
                result.map(|(url, data)| (start, url, data))
            });
        }
        let (offset, resolved, data) = queue
            .join_next()
            .await
            .ok_or_else(network)?
            .map_err(|_| network())??;
        url = resolved;
        file.seek(SeekFrom::Start(offset.into()))
            .await
            .map_err(|_| storage())?;
        file.write_all(&data).await.map_err(|_| storage())?;
        progress(data.len() as u32);
    }
    file.flush().await.map_err(|_| storage())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_are_limited_to_https_release_storage() {
        assert!(trusted(
            &Url::parse("https://release-assets.githubusercontent.com/x?a=b").unwrap()
        ));
        for url in [
            "http://objects.githubusercontent.com/x",
            "https://objects.githubusercontent.com.example.org",
            "https://user@release-assets.githubusercontent.com/x",
            "https://localhost:5000/x",
        ] {
            assert!(!trusted(&Url::parse(url).unwrap()));
        }
    }
}
