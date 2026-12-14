//! 按需准备官方 Windows-MCP 的窗口控件组件，使用宿主的授权及回执协议。
use crate::{installer, stdio_rpc};
use hanaloom_core::AppError;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

pub const VERSION: &str = "0.9.1";
const DIRECTORY: &str = "windows-mcp-0.9.1-python-3.14.9";
const ADAPTER: &str = include_str!("windows_mcp_worker.py");
const UIA_LICENSE: &str =
    include_str!("../../../../app/public/licenses/windows-desktop/Apache-2.0.txt");
const MAX_RESPONSE: u64 = 256 * 1024;

struct Asset {
    url: &'static str,
    hash: &'static str,
    limit: usize,
}

const PYTHON: Asset = Asset {
    url: "https://www.python.org/ftp/python/3.14.9/python-3.14.9-embed-amd64.zip",
    hash: "3c01d7cfc666f746a6f064f60fb2156ab0ec464d3d738ab796371a46a9bb24a2",
    limit: 14 * 1024 * 1024,
};
const WINDOWS_MCP: Asset = Asset {
    url: "https://files.pythonhosted.org/packages/f1/1e/1fc255d8f366f004296b7bf86efd4593d118343009861d96a113a6622c83/windows_mcp-0.9.1-py3-none-any.whl",
    hash: "2decd3274276211490c52042ec59b2bd35dd3bc9b43416dff304502df92b4d29",
    limit: 512 * 1024,
};
const COMTYPES: Asset = Asset {
    url: "https://files.pythonhosted.org/packages/03/2f/ca9029d5da14b5a3a103d6061149a4a94a54ab848f56c7d2809dbb36f48c/comtypes-1.4.15-py3-none-any.whl",
    hash: "cda90486de8762ec57d7ce04e68721920911f3f03415cb29afdf7609c427c7e3",
    limit: 384 * 1024,
};

fn install_error() -> AppError {
    AppError::new(
        "desktop_install",
        "Windows-MCP 组件准备失败，请检查网络或磁盘后重试。",
    )
}

fn worker_error() -> AppError {
    AppError::new(
        "desktop_control",
        "Windows-MCP 操作未得到回执，请核对原窗口后重新观察。",
    )
}

pub fn ready(data: &Path) -> bool {
    data.join(DIRECTORY).join("ready").is_file()
}

async fn download(client: &reqwest::Client, asset: &Asset) -> Result<Vec<u8>, AppError> {
    let mut response = client
        .get(asset.url)
        .send()
        .await
        .map_err(|_| install_error())?
        .error_for_status()
        .map_err(|_| install_error())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| install_error())? {
        if bytes.len() + chunk.len() > asset.limit {
            return Err(install_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if hash != asset.hash {
        return Err(AppError::new(
            "desktop_integrity",
            "Windows-MCP 组件的下载校验失败。",
        ));
    }
    Ok(bytes)
}

fn unpack(bytes: Vec<u8>, output: &Path, include: impl Fn(&str) -> bool) -> Result<(), AppError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| install_error())?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| install_error())?;
        if !entry.is_file() || !include(&entry.name().map_err(|_| install_error())?) {
            continue;
        }
        let path = output.join(entry.enclosed_name().ok_or_else(install_error)?);
        fs::create_dir_all(path.parent().ok_or_else(install_error)?)
            .map_err(|_| install_error())?;
        let mut file = fs::File::create_new(path).map_err(|_| install_error())?;
        std::io::copy(&mut entry, &mut file).map_err(|_| install_error())?;
    }
    Ok(())
}

pub async fn install(data: PathBuf) -> Result<(), AppError> {
    if ready(&data) {
        return Ok(());
    }
    if !cfg!(target_arch = "x86_64") {
        return Err(AppError::new(
            "desktop_platform",
            "当前桌面组件支持 Windows x64。",
        ));
    }
    let client = crate::http::client()?;
    let (python, desktop, comtypes) = tokio::try_join!(
        download(&client, &PYTHON),
        download(&client, &WINDOWS_MCP),
        download(&client, &COMTYPES)
    )?;
    tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&data).map_err(|_| install_error())?;
        let stage = tempfile::tempdir_in(&data).map_err(|_| install_error())?;
        let root = stage.path();
        unpack(python, root, |name| !name.ends_with("._pth"))?;
        let packages = root.join("packages");
        unpack(desktop, &packages, |name| {
            name.starts_with("windows_mcp/uia/") || name.ends_with("/licenses/LICENSE.md")
        })?;
        unpack(comtypes, &packages, |name| {
            name.starts_with("comtypes/") || name.ends_with("/licenses/LICENSE.txt")
        })?;
        fs::write(packages.join("windows_mcp/uia/LICENSE.txt"), UIA_LICENSE)
            .map_err(|_| install_error())?;
        fs::File::create_new(root.join("python314._pth"))
            .and_then(|mut file| file.write_all(b"python314.zip\n.\npackages\n"))
            .map_err(|_| install_error())?;
        let mut probe = command(root);
        stdio_rpc::run(
            &mut probe,
            Duration::from_secs(12),
            MAX_RESPONSE,
            install_error,
            |rpc| {
                let result = rpc.call(serde_json::json!({"id": 1, "action": "probe"}), 1)?;
                (result["ok"] == true)
                    .then_some(())
                    .ok_or_else(install_error)
            },
        )?;
        fs::write(root.join("ready"), VERSION).map_err(|_| install_error())?;
        match fs::rename(root, data.join(DIRECTORY)) {
            Ok(()) => Ok(()),
            Err(_) if ready(&data) => Ok(()),
            Err(_) => Err(install_error()),
        }
    })
    .await
    .map_err(|_| install_error())?
}

fn command(root: &Path) -> std::process::Command {
    let mut python = installer::process(&root.join("python.exe"));
    python
        .current_dir(root)
        .args(["-u", "-X", "utf8", "-c", ADAPTER])
        .env("WINDOWS_MCP_UIA_CONNECTION_TIMEOUT_MS", "350")
        .env("WINDOWS_MCP_UIA_TRANSACTION_TIMEOUT_MS", "500")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    python
}

pub fn execute(
    data: &Path,
    request: Value,
    authorize: impl Fn(&dyn Fn() -> Result<(), AppError>) -> Result<(), AppError>,
    apply: impl Fn(&dyn Fn() -> Result<(), AppError>) -> Result<(), AppError>,
) -> Result<Value, AppError> {
    if !ready(data) {
        return Err(AppError::new(
            "desktop_install",
            "请先在桌面侧栏准备 Windows-MCP 组件。",
        ));
    }
    stdio_rpc::run(
        &mut command(&data.join(DIRECTORY)),
        Duration::from_secs(3),
        MAX_RESPONSE,
        worker_error,
        |rpc| {
            authorize(&|| rpc.send(request.clone()))?;
            let first = rpc.receive(1)?;
            if first["prepared"] == true {
                // 入队和权限核对共用同一次授权，等待回执期间释放宿主锁。
                apply(&|| rpc.send(serde_json::json!({"id": 2, "apply": true})))?;
                rpc.receive(2)
            } else {
                authorize(&|| Ok(()))?;
                Ok(first)
            }
        },
    )
}
