//! 安装时按需准备官方便携版。发现工具时只读文件，不启动程序或联网。
use super::{io_error, isolate_install, path_error, process, unsafe_stage, wait_process};
use crate::tool_lifecycle::no_link;
use hanaloom_core::AppError;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Seek},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const DIRECTORY: &str = "node-v24.24.0-win-x64";
const URL: &str = "https://nodejs.org/dist/v24.24.0/node-v24.24.0-win-x64.zip";
// 固定官方 SHASUMS256.txt 中的值，不信任下载时临时返回的校验清单。
const SHA256: &str = "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc";
const NPM: &str = "node_modules/npm/bin/npm-cli.js";
const MAX_BYTES: usize = 48 * 1024 * 1024;
static PRIVATE: OnceLock<PathBuf> = OnceLock::new();
static INSTALL: Mutex<()> = Mutex::new(());
static VERIFIED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// 桌面和后台进程在检测工具前绑定同一应用数据目录。不会写入系统 PATH。
pub fn init_node_runtime(data: &Path) {
    PRIVATE.get_or_init(|| data.join(DIRECTORY));
}

pub(super) fn scratch() -> Result<tempfile::TempDir, AppError> {
    if let Some(data) = PRIVATE.get().and_then(|root| root.parent())
        && no_link(data).is_ok_and(|m| m.is_dir())
        && let Ok(profile) = tempfile::tempdir_in(data)
    {
        return Ok(profile);
    }
    tempfile::tempdir().map_err(|e| path_error(&std::env::temp_dir(), e))
}

fn local_node(root: &Path) -> Option<PathBuf> {
    let node = root.join("node.exe");
    (owned(root) && no_link(&node).is_ok_and(|m| m.is_file())).then_some(node)
}

fn owned(root: &Path) -> bool {
    let marker = root.join(".hanaloom-runtime");
    no_link(root).is_ok_and(|m| m.is_dir())
        && no_link(&marker).is_ok_and(|m| m.is_file() && m.len() == SHA256.len() as u64)
        && fs::read(marker).is_ok_and(|bytes| bytes == SHA256.as_bytes())
}

pub(super) fn candidates() -> impl Iterator<Item = PathBuf> {
    let private = PRIVATE.get().and_then(|root| local_node(root));
    let mut nodes = private
        .into_iter()
        .chain(
            super::search::system_dirs()
                .into_iter()
                .map(|root| root.join(if cfg!(windows) { "node.exe" } else { "node" })),
        )
        .collect::<Vec<_>>();
    // 安装时可能跳过了 PATH 前面的过旧或不完整的 Node。启动 Agent 时沿用通过验证的同一项。
    if let Ok(selected) = VERIFIED.lock()
        && let Some(index) = nodes
            .iter()
            .position(|node| Some(node) == selected.as_ref())
    {
        nodes[..=index].rotate_right(1);
    }
    nodes.into_iter().filter(|node| node.is_file())
}

pub fn node_path() -> Result<PathBuf, AppError> {
    candidates().next().ok_or_else(|| {
        AppError::new(
            "node_missing",
            "未找到 Node.js，请在 Agent 工具中补齐运行环境。",
        )
    })
}

fn cancelled(cancel: &AtomicBool) -> Result<(), AppError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::new("cancelled", "工具操作已取消。"));
    }
    Ok(())
}

fn verify(node: &Path, cancel: &AtomicBool) -> Result<PathBuf, AppError> {
    #[cfg(target_os = "macos")]
    let npm = node
        .parent()
        .and_then(Path::parent)
        .map(|prefix| prefix.join("lib").join(NPM))
        .filter(|entry| entry.is_file())
        .or_else(|| {
            // Homebrew 的 npm 是指向 npm-cli.js 的符号链接。
            let entry = node.with_file_name("npm").canonicalize().ok()?;
            entry.ends_with(NPM).then_some(entry)
        })
        .ok_or_else(|| AppError::new("node_npm_missing", "未找到与 Node.js 配套的 npm。"))?;
    #[cfg(not(target_os = "macos"))]
    let npm = node.with_file_name(NPM);
    if !npm.is_file() {
        return Err(AppError::new(
            "node_npm_missing",
            "Node.js 目录缺少 npm 入口，请检查文件是否完整。",
        ));
    }
    let mut command = process(node);
    let profile = scratch()?;
    let mut output =
        tempfile::tempfile_in(profile.path()).map_err(|e| path_error(profile.path(), e))?;
    isolate_install(&mut command, profile.path());
    // 同一次探测验证 Node 版本、架构以及 npm 的完整依赖，不能只判断文件存在。
    command
        .current_dir(profile.path())
        .args(["-e", "if (parseInt(process.versions.node) < 24 || (process.platform === 'win32' && process.arch !== 'x64')) process.exit(1); require(process.argv[1])"])
        .arg(&npm)
        .arg("--version")
        .stdout(output.try_clone().map_err(io_error)?);
    wait_process(&mut command, cancel, Duration::from_secs(25)).map_err(|error| {
        match error.code.as_str() {
            "tool_exit" => AppError::new(
                "node_probe_failed",
                "Node.js 或 npm 启动验证失败，请检查版本、架构或文件完整性。",
            ),
            "tool_timeout" => AppError::new(
                "node_probe_timeout",
                "Node.js 和 npm 启动验证超时，请重试。",
            ),
            "spawn_failed" => AppError::new(
                "node_spawn",
                "无法启动 Node.js，请检查应用目录的执行权限或安全软件拦截记录。",
            ),
            _ => error,
        }
    })?;
    output.rewind().map_err(io_error)?;
    let mut version = String::new();
    output
        .take(128)
        .read_to_string(&mut version)
        .map_err(io_error)?;
    semver::Version::parse(version.trim()).map_err(|_| {
        AppError::new(
            "node_npm_version",
            "npm 未返回有效版本，请检查 npm 文件是否完整。",
        )
    })?;
    Ok(npm)
}

fn network_error() -> AppError {
    AppError::new(
        "node_download",
        "无法从 nodejs.org 下载运行环境，请检查网络后重试。",
    )
}

fn integrity_error() -> AppError {
    AppError::new(
        "node_integrity",
        "Node.js 下载校验失败，未启用此运行环境。请重试。",
    )
}

async fn download() -> Result<Vec<u8>, AppError> {
    let mut response = crate::http::client()?
        .get(URL)
        .timeout(Duration::from_secs(240))
        .send()
        .await
        .map_err(|_| network_error())?
        .error_for_status()
        .map_err(|_| network_error())?;
    let size = response.content_length().unwrap_or_default();
    if size > MAX_BYTES as u64 {
        return Err(integrity_error());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    while let Some(chunk) = response.chunk().await.map_err(|_| network_error())? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return Err(integrity_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn unpack(bytes: Vec<u8>, stage: &Path, cancel: &AtomicBool) -> Result<(), AppError> {
    cancelled(cancel)?;
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if hash != SHA256 {
        return Err(integrity_error());
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| integrity_error())?;
    for i in 0..archive.len() {
        cancelled(cancel)?;
        let mut entry = archive.by_index(i).map_err(|_| integrity_error())?;
        if !entry.is_file() {
            continue;
        }
        let path = entry.enclosed_name().ok_or_else(integrity_error)?;
        let relative = path
            .strip_prefix(DIRECTORY)
            .map_err(|_| integrity_error())?;
        if !relative.starts_with("node_modules/npm")
            && !["node.exe", "npm.cmd", "npx.cmd", "LICENSE"]
                .iter()
                .any(|name| relative == Path::new(name))
        {
            continue;
        }
        let target = stage.join(relative);
        let parent = target.parent().ok_or_else(integrity_error)?;
        fs::create_dir_all(parent).map_err(|e| path_error(parent, e))?;
        let mut file = fs::File::create_new(&target).map_err(|e| path_error(&target, e))?;
        std::io::copy(&mut entry, &mut file).map_err(|e| path_error(&target, e))?;
    }
    Ok(())
}

// Windows 在进程退出后可能仍短暂占用 node.exe。原目录和目标目录均已核对归属，
// 切换或回滚时只重试占用、拒绝访问，不覆盖其他安装器刚创建的目录。
fn move_runtime(from: &Path, to: &Path) -> Result<(), AppError> {
    for delay in [50, 100, 200, 400, 800, 0] {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 33)) && delay > 0 => {
                std::thread::sleep(Duration::from_millis(delay));
            }
            Err(error) => {
                let mut failure = path_error(to, error);
                failure.code = "node_activate".into();
                return Err(failure);
            }
        }
    }
    unreachable!("最后一次尝试不再重试")
}

/// 只在用户安装工具或准备浏览器时从阻塞线程调用。多个并发请求共用一次下载。
pub fn ensure_node(
    data: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(&str, &str),
) -> Result<(PathBuf, PathBuf), AppError> {
    ensure_matching(data, cancel, progress, |_| true)
}

pub(super) fn ensure_matching(
    data: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(&str, &str),
    accepts: impl Fn(&Path) -> bool,
) -> Result<(PathBuf, PathBuf), AppError> {
    let _guard = loop {
        cancelled(cancel)?;
        match INSTALL.try_lock() {
            Ok(guard) => break guard,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            Err(TryLockError::Poisoned(_)) => {
                return Err(AppError::new(
                    "node_runtime",
                    "运行环境准备意外中断，请重启应用后重试。",
                ));
            }
        }
    };
    init_node_runtime(data);
    let target = data.join(DIRECTORY);
    if PRIVATE.get() != Some(&target) {
        return Err(unsafe_stage());
    }
    fs::create_dir_all(data).map_err(|e| path_error(data, e))?;
    if !no_link(data).is_ok_and(|m| m.is_dir()) {
        return Err(unsafe_stage());
    }
    for node in candidates().filter(|path| accepts(path)) {
        match verify(&node, cancel) {
            Ok(npm) => {
                if let Ok(mut selected) = VERIFIED.lock() {
                    *selected = Some(node.clone());
                }
                return Ok((node, npm));
            }
            Err(e)
                if matches!(
                    e.code.as_str(),
                    "cancelled" | "tool_process_unconfirmed" | "tool_io"
                ) =>
            {
                return Err(e);
            }
            Err(_) => {}
        }
    }
    cancelled(cancel)?;
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Err(AppError::new(
            "node_platform",
            "请安装 Node.js 24 或更高版本及 npm。自动准备仅支持 Windows x64。",
        ));
    }
    if target.try_exists().map_err(io_error)? && !owned(&target) {
        return Err(unsafe_stage());
    }
    progress(
        "installing",
        "正在从 nodejs.org 下载应用专用的 Node.js 和 npm…",
    );
    // 不等网络超时才响应取消。下载任务随本次安装结束，不保留后台写入。
    let bytes = tokio::runtime::Builder::new_current_thread()
        .enable_all().build().map_err(io_error)?
        .block_on(async {
            tokio::select! {
                result = download() => result,
                _ = async { while !cancel.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(100)).await; } } =>
                    Err(AppError::new("cancelled", "工具操作已取消。")),
            }
        })?;
    cancelled(cancel)?;
    progress("installing", "正在校验并准备 Node.js 和 npm…");
    let stage = tempfile::tempdir_in(data).map_err(|e| path_error(data, e))?;
    let prepared = stage.path().join("runtime");
    unpack(bytes, &prepared, cancel)?;
    let marker = prepared.join(".hanaloom-runtime");
    fs::write(&marker, SHA256).map_err(|e| path_error(&marker, e))?;
    let entry = prepared.join("node.exe");
    if !accepts(&entry) {
        return Err(AppError::new(
            "node_incompatible",
            "此 Agent 需要其他版本的 Node.js，原运行环境已保留。",
        ));
    }
    if let Err(error) = verify(&entry, cancel) {
        // Windows 首次扫描新解压的程序可能短暂占用文件。复用已校验的副本，不重复下载。
        if !matches!(
            error.code.as_str(),
            "node_spawn" | "node_probe_timeout" | "node_probe_failed"
        ) {
            return Err(error);
        }
        cancelled(cancel)?;
        std::thread::sleep(Duration::from_millis(400));
        verify(&entry, cancel)?;
    }
    cancelled(cancel)?;
    // 仅在新副本验收后替换损坏的受管目录，启用失败时恢复旧目录。
    let previous = stage.path().join("previous");
    if target.try_exists().map_err(io_error)? {
        if !owned(&target) {
            return Err(unsafe_stage());
        }
        move_runtime(&target, &previous)?;
    }
    if let Err(error) = move_runtime(&prepared, &target) {
        if previous.exists() && move_runtime(&previous, &target).is_err() {
            let _ = stage.keep();
        }
        return Err(error);
    }
    if let Ok(mut selected) = VERIFIED.lock() {
        *selected = None;
    }
    Ok((target.join("node.exe"), target.join(NPM)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_download_never_creates_a_runtime() {
        let data = tempfile::tempdir().unwrap();
        let error = unpack(vec![1, 2, 3], data.path(), &AtomicBool::new(false)).unwrap_err();
        assert_eq!(error.code, "node_integrity");
        assert!(data.path().read_dir().unwrap().next().is_none());
    }

    #[test]
    fn missing_npm_is_not_a_usable_environment() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("node.exe");
        fs::write(&path, []).unwrap();
        assert_eq!(
            verify(&path, &AtomicBool::new(false)).unwrap_err().code,
            "node_npm_missing"
        );
    }

    #[test]
    fn unrelated_directory_is_neither_used_nor_replaced() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("node.exe");
        fs::write(&path, b"user file").unwrap();
        assert!(!owned(data.path()));
        assert!(local_node(data.path()).is_none());
        assert_eq!(fs::read(path).unwrap(), b"user file");
    }

    #[test]
    fn cancelled_before_download_or_probe() {
        let data = tempfile::tempdir().unwrap();
        let error = ensure_node(data.path(), &AtomicBool::new(true), |_, _| {
            panic!("取消后不应继续准备环境")
        })
        .unwrap_err();
        assert_eq!(error.code, "cancelled");
        assert!(data.path().read_dir().unwrap().next().is_none());
    }

    #[test]
    fn only_a_managed_runtime_with_an_entry_can_be_discovered() {
        let data = tempfile::tempdir().unwrap();
        let root = data.path();
        let marker = root.join(".hanaloom-runtime");
        fs::write(&marker, SHA256).unwrap();
        assert!(owned(root));
        assert!(local_node(root).is_none());
        let node = root.join("node.exe");
        fs::write(&node, []).unwrap();
        assert_eq!(local_node(root), Some(node));
        fs::write(marker, "0".repeat(SHA256.len())).unwrap();
        assert!(!owned(root));
        assert!(local_node(root).is_none());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_npm_resolves_from_prefix_or_symlink() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("工具 目录/bin");
    let npm = temp.path().join("工具 目录/lib").join(NPM);
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(npm.parent().unwrap()).unwrap();
    fs::write(&npm, "console.log('11.0.0')").unwrap();
    let node = bin.join("node");
    std::os::unix::fs::symlink(node_path().unwrap(), &node).unwrap();
    let cancel = AtomicBool::new(false);
    assert_eq!(verify(&node, &cancel).unwrap(), npm);
    let moved = temp.path().join("other").join(NPM);
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(npm, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, bin.join("npm")).unwrap();
    assert_eq!(
        verify(&node, &cancel).unwrap(),
        moved.canonicalize().unwrap()
    );
}
