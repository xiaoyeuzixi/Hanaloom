use super::error;
use hanaloom_core::AppError;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, sync::Mutex};

const VERSION: &str = "1.65.2";
static INSTALL: Mutex<Option<PathBuf>> = Mutex::const_new(None);
static PREVIEW_INSTALL: Mutex<()> = Mutex::const_new(());

pub(super) fn node(node: &Path) -> Command {
    let mut cmd = Command::new(node);
    cmd.env_clear()
        .creation_flags(0x08000000)
        .kill_on_drop(true);
    for key in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "PATHEXT",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "SystemDrive",
        "COMSPEC",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

pub(super) async fn prepare(data: &Path) -> Result<(PathBuf, PathBuf), AppError> {
    let mut verified = INSTALL.lock().await;
    let base = data.join("browser-tools");
    let root = base.join(VERSION);
    let package = Path::new("node_modules/playwright-core/index.js");
    // 磁盘上可能只剩旧驱动。本次启动先核对一次运行环境，之后复用同一路径。
    if root.join(package).is_file()
        && let Ok(node_path) = hanaloom_integrations::installer::node_path()
        && verified.as_ref() == Some(&node_path)
    {
        return Ok((node_path, root.join(package)));
    }
    let directory = data.to_owned();
    let (node_path, npm) = tokio::task::spawn_blocking(move || {
        hanaloom_integrations::installer::ensure_node(&directory, &Default::default(), |_, _| {})
    })
    .await
    .map_err(|_| error("准备浏览器运行环境失败，请重试。"))??;
    *verified = Some(node_path.clone());
    if root.join(package).is_file() {
        return Ok((node_path, root.join(package)));
    }
    std::fs::create_dir_all(&base).map_err(|_| error("无法建立浏览器组件目录。"))?;
    let stage = tempfile::tempdir_in(&base).map_err(|_| error("无法准备浏览器组件目录。"))?;
    // 下载到独立目录，全部就绪后一次改名。中途断网或取消不会留下半个可用版本。
    let status = tokio::time::timeout(
        Duration::from_secs(120),
        node(&node_path)
            .arg(npm)
            .args(["install", "--prefix"])
            .arg(stage.path())
            .args([
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                "--no-package-lock",
                "--registry=https://registry.npmjs.org",
                "--userconfig",
                "NUL",
            ])
            .arg(format!("playwright-core@{VERSION}"))
            .current_dir(stage.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await
    .map_err(|_| error("下载浏览器组件超时，请重试。"))?
    .map_err(|_| error("无法启动 npm 下载浏览器组件。"))?;
    if !status.success() || !stage.path().join(package).is_file() {
        return Err(error("浏览器组件下载失败，请检查 npm 网络连接后重试。"));
    }
    std::fs::rename(stage.path(), &root).map_err(|_| error("无法保存浏览器组件。"))?;
    Ok((node_path, root.join(package)))
}

/// 项目截图只使用驱动配套的无头内核。交互式浏览器继续使用用户所选的目标。
pub(super) async fn prepare_preview(data: &Path) -> Result<(Command, PathBuf), AppError> {
    let (node_path, driver) = prepare(data).await?;
    let cache = data.join("browser-tools").join("preview");
    let command = || {
        let mut cmd = node(&node_path);
        cmd.env("PLAYWRIGHT_BROWSERS_PATH", &cache)
            .current_dir(data)
            .stdin(Stdio::null());
        cmd
    };
    // 由固定版本的驱动核对缓存，避免手工猜测构建号或选中用户的浏览器配置目录。
    let _install = PREVIEW_INSTALL.lock().await;
    let status = tokio::time::timeout(
        Duration::from_secs(180),
        command()
            .arg(driver.with_file_name("cli.js"))
            .args(["install", "chromium", "--only-shell"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await
    .map_err(|_| error("准备项目预览内核超时，请检查网络后重试。"))?
    .map_err(|_| error("无法启动项目预览组件安装程序。"))?;
    if !status.success() {
        return Err(error("无法准备项目预览内核，请检查网络和磁盘空间。"));
    }
    Ok((command(), driver))
}
