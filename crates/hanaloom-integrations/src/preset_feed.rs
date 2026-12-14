use hanaloom_core::{AppError, CATALOG_BYTES, PresetPackage};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;

const ENDPOINT: &str = "repos/xiaoyeuzixi/Hanaloom/contents/catalog/model-presets.json?ref=main";
const RAW: &str = "application/vnd.github.raw+json";

fn unavailable() -> AppError {
    AppError::new(
        "catalog_offline",
        "无法读取发布仓库的预设目录。请检查网络。私有仓库需要本机 GitHub CLI 已登录并有读取权限。",
    )
}

/// 只从发布仓库读取 JSON。私有阶段将身份验证留给用户已有的 GitHub CLI。
pub async fn fetch() -> Result<PresetPackage, AppError> {
    let client = reqwest::Client::builder()
        .user_agent("Hanaloom")
        .timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| unavailable())?;
    let response = client
        .get(format!("https://api.github.com/{ENDPOINT}"))
        .header("Accept", RAW)
        .send()
        .await
        .map_err(|_| unavailable())?;
    let bytes = match response.status().as_u16() {
        200 => {
            let mut response = response;
            let mut buffer = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
                if buffer.len() + chunk.len() > CATALOG_BYTES {
                    return Err(oversized());
                }
                buffer.extend_from_slice(&chunk);
            }
            buffer
        }
        401 | 403 | 404 => tokio::time::timeout(Duration::from_secs(7), authenticated())
            .await
            .map_err(|_| unavailable())??,
        _ => return Err(unavailable()),
    };
    PresetPackage::decode(&bytes)
}

fn oversized() -> AppError {
    AppError::new("catalog_size", "预设目录超过允许的大小，已保留当前版本。")
}

async fn authenticated() -> Result<Vec<u8>, AppError> {
    let mut command = tokio::process::Command::new("gh");
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .args([
            "api",
            "--hostname",
            "github.com",
            "-H",
            &format!("Accept: {RAW}"),
            ENDPOINT,
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| unavailable())?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .ok_or_else(unavailable)?
        .take((CATALOG_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| unavailable())?;
    if bytes.len() > CATALOG_BYTES {
        return Err(oversized());
    }
    if !child.wait().await.map_err(|_| unavailable())?.success() {
        return Err(unavailable());
    }
    Ok(bytes)
}
