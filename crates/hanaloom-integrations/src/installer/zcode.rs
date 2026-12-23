use super::{node_path, path_error, process, wait_process};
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
    let defaults = [system, user]
        .into_iter()
        .flatten()
        .map(|p| p.join("ZCode"));
    #[cfg(windows)]
    let defaults = defaults.chain(super::search::registered_paths(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\268ce9e6-a30b-5890-ad18-d4b3ebba5377",
        "InstallLocation",
    ));
    defaults
        .filter(|root| root.is_absolute())
        .find_map(|root| bundle_at(&root))
        .or_else(|| {
            super::search::system_dirs()
                .iter()
                .find_map(|p| path_bundle(p))
        })
}

fn path_bundle(path: &Path) -> Option<PathBuf> {
    // PATH 只接受完整的桌面发行布局，不解释命令包装器，也不把同名编辑器当做 CLI。
    let name = path.file_name()?;
    let parent = path.parent().filter(|_| name.eq_ignore_ascii_case("bin"));
    [Some(path), parent]
        .into_iter()
        .flatten()
        .filter(|root| root.join("ZCode.exe").is_file())
        .find_map(bundle_at)
}

fn bundle_at(root: &Path) -> Option<PathBuf> {
    let resources = root.join("resources");
    let source = resources.join("glm");
    if !source.join("zcode.cjs").is_file()
        || !source.join("packages").is_dir()
        || !source.join("node-runtime").is_dir()
        || !resources.join("config/provider").is_dir()
    {
        return None;
    }
    let metadata = super::read_manifest(&source.join(".node-bundle-meta.json")).ok()?;
    (metadata["entry"] == "zcode.cjs"
        && metadata["platform"]
            .as_str()
            .is_some_and(|s| s.starts_with("win32-")))
    .then_some(source)
}

fn version(entry: &Path, cancel: &AtomicBool) -> Result<String, AppError> {
    let private = super::node::scratch()?;
    let output = private.path().join("version.txt");
    let mut cmd = process(&node_path()?);
    super::isolate_install(&mut cmd, private.path());
    cmd.env("ZCODE_DATA_BASE_DIR", private.path())
        .current_dir(private.path())
        .arg(entry)
        .arg("--version")
        .stdout(fs::File::create(&output).map_err(|e| path_error(&output, e))?);
    wait_process(&mut cmd, cancel, Duration::from_secs(25))?;
    let value = fs::read_to_string(&output).map_err(|e| path_error(&output, e))?;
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
    let meta = fs::symlink_metadata(src).map_err(|e| path_error(src, e))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(AppError::new("zcode_link", "CLI 资源包含重解析点。"));
        }
    }
    if meta.is_dir() {
        fs::create_dir(dest).map_err(|e| path_error(dest, e))?;
        for child in fs::read_dir(src).map_err(|e| path_error(src, e))? {
            let child = child.map_err(|e| path_error(src, e))?;
            copy_asset(&child.path(), &dest.join(child.file_name()), cancel)?;
        }
    } else if meta.is_file() {
        fs::copy(src, dest).map_err(|e| path_error(dest, e))?;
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
    fs::create_dir_all(&root).map_err(|e| path_error(&root, e))?;
    let stage = tempfile::Builder::new()
        .prefix("cli-")
        .tempdir_in(&root)
        .map_err(|e| path_error(&root, e))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moved_bundle_requires_matching_cli_metadata_and_resources() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("自定义 目录");
        let source = root.join("resources/glm");
        for dir in [
            "bin",
            "resources/glm/packages",
            "resources/glm/node-runtime",
            "resources/config/provider",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join("ZCode.exe"), []).unwrap();
        assert!(path_bundle(&root).is_none());
        fs::write(source.join("zcode.cjs"), []).unwrap();
        let meta = source.join(".node-bundle-meta.json");
        fs::write(&meta, r#"{"entry":"other.cjs","platform":"win32-x64"}"#).unwrap();
        assert!(bundle_at(&root).is_none());
        fs::write(&meta, r#"{"entry":"zcode.cjs","platform":"win32-x64"}"#).unwrap();
        assert_eq!(path_bundle(&root), Some(source.clone()));
        assert_eq!(path_bundle(&root.join("bin")), Some(source.clone()));
        fs::remove_file(root.join("ZCode.exe")).unwrap();
        assert!(path_bundle(&root).is_none());
        assert_eq!(bundle_at(&root), Some(source));
    }
}
