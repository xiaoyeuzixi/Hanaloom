use super::{io_error, node_path, process, wait_process};
use hanaloom_core::{AppError, ToolInstallation};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub(crate) fn system_bundle() -> Option<PathBuf> {
    let system = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let user = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs"));
    [system, user]
        .into_iter()
        .flatten()
        .map(|p| p.join("ZCode/resources/glm"))
        .find(|p| p.join("zcode.cjs").is_file() && p.join(".node-bundle-meta.json").is_file())
}

fn version(entry: &Path, cancel: &AtomicBool) -> Result<String, AppError> {
    let private = tempfile::tempdir().map_err(io_error)?;
    let output = private.path().join("version.txt");
    let mut cmd = process(&node_path()?);
    crate::chat::isolation::apply(&mut cmd, private.path());
    cmd.env("ZCODE_DATA_BASE_DIR", private.path())
        .current_dir(private.path())
        .arg(entry)
        .arg("--version")
        .stdout(fs::File::create(&output).map_err(io_error)?);
    wait_process(&mut cmd, cancel, Duration::from_secs(25))?;
    let value = fs::read_to_string(output).map_err(io_error)?;
    semver::Version::parse(value.trim())
        .map(|v| v.to_string())
        .map_err(|_| AppError::new("zcode_version", "ZCode 未返回有效的 CLI 版本。"))
}

pub(super) fn verify(tool: &ToolInstallation, cancel: &AtomicBool) -> Result<(), AppError> {
    let entry = Path::new(&tool.root).join("zcode.cjs");
    if Path::new(&tool.entry) != entry || version(&entry, cancel)? != tool.version {
        return Err(AppError::new(
            "version_mismatch",
            "ZCode 入口或版本已改变，请重新安装。",
        ));
    }
    Ok(())
}

// 只复制 CLI 发行资源，跳过备份和链接；任何失败都在激活新版本之前返回。
fn copy_asset(src: &Path, dest: &Path, cancel: &AtomicBool) -> Result<(), AppError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::new("cancelled", "安装已取消。"));
    }
    let meta = fs::symlink_metadata(src).map_err(io_error)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(AppError::new("zcode_link", "CLI 资源包含重解析点。"));
        }
    }
    if meta.is_dir() {
        fs::create_dir(dest).map_err(io_error)?;
        for child in fs::read_dir(src).map_err(io_error)? {
            let child = child.map_err(io_error)?;
            copy_asset(&child.path(), &dest.join(child.file_name()), cancel)?;
        }
    } else if meta.is_file() {
        fs::copy(src, dest).map_err(io_error)?;
    } else {
        return Err(AppError::new("zcode_asset", "不支持的 CLI 资源类型。"));
    }
    Ok(())
}

pub(super) fn install(
    data: &Path,
    cancel: &AtomicBool,
    previous: Option<ToolInstallation>,
    progress: impl Fn(&str, &str),
) -> Result<ToolInstallation, AppError> {
    let source = if let Some(source) = system_bundle() {
        source
    } else {
        let winget = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("Microsoft/WindowsApps/winget.exe"))
            .filter(|p| p.is_file())
            .ok_or_else(|| {
                AppError::new(
                    "winget_missing",
                    "需要 Windows 应用安装程序（WinGet）来安装 ZCode。",
                )
            })?;
        progress("installing", "正在通过 WinGet 安装 ZCode 官方 Windows 包…");
        let mut cmd = process(&winget);
        cmd.args([
            "install",
            "--id",
            "ZhipuAI.ZCode",
            "--exact",
            "--source",
            "winget",
            "--silent",
            "--no-upgrade",
            "--disable-interactivity",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ]);
        wait_process(&mut cmd, cancel, Duration::from_secs(600))?;
        system_bundle()
            .ok_or_else(|| AppError::new("zcode_missing", "未在标准安装位置找到 ZCode CLI。"))?
    };
    let metadata = super::read_manifest(&source.join(".node-bundle-meta.json"))?;
    if metadata["entry"] != "zcode.cjs"
        || !metadata["platform"]
            .as_str()
            .is_some_and(|s| s.starts_with("win32-"))
    {
        return Err(AppError::new(
            "zcode_bundle",
            "不支持此版本的 Windows CLI 安装布局。",
        ));
    }
    if let Some(previous) = previous {
        let bundled = version(&source.join("zcode.cjs"), cancel)?;
        if matches!(
            crate::tool_lifecycle::compare_versions(Some(&previous.version), &bundled),
            hanaloom_core::ToolUpdateStatus::Current
        ) && Path::new(&previous.root)
            .join("provider/zcode-builtin.json")
            .is_file()
            && verify(&previous, cancel).is_ok()
        {
            return Ok(previous);
        }
    }
    progress("installing", "正在准备供 Hanaloom 使用的 ZCode CLI…");
    let root = data.join("tools/zCode");
    fs::create_dir_all(&root).map_err(io_error)?;
    let stage = tempfile::Builder::new()
        .prefix("cli-")
        .tempdir_in(root)
        .map_err(io_error)?;
    for name in [
        "zcode.cjs",
        ".node-bundle-meta.json",
        "packages",
        "node-runtime",
    ] {
        copy_asset(&source.join(name), &stage.path().join(name), cancel)?;
    }
    let resources = source
        .parent()
        .ok_or_else(|| AppError::new("zcode_missing", "找不到 ZCode 资源目录。"))?;
    copy_asset(
        &resources.join("config/provider"),
        &stage.path().join("provider"),
        cancel,
    )?;
    for item in ["licenses", "THIRD-PARTY-NOTICES.md"] {
        let path = resources.join(item);
        if path.exists() {
            copy_asset(&path, &stage.path().join(item), cancel)?;
        }
    }
    progress("verifying", "正在验证 ZCode CLI…");
    let entry = stage.path().join("zcode.cjs");
    let version = version(&entry, cancel)?;
    Ok(ToolInstallation {
        runtime_id: "zCode".into(),
        version,
        entry: entry.to_string_lossy().into_owned(),
        root: stage.keep().to_string_lossy().into_owned(),
        node_based: true,
    })
}
