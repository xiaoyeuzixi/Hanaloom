use hanaloom_core::{
    AppError, ToolInstallation, ToolOutcome, adapter_accepts_version, adapter_install_version,
};
use serde_json::Value;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(windows)]
mod native_windows;
mod node;
mod search;
pub(crate) mod zcode;
pub use node::{ensure_node, init_node_runtime, node_path};
pub(crate) use search::system_search_paths;

pub fn supported(runtime: &str) -> bool {
    package(runtime).is_some() || (cfg!(windows) && runtime == "zCode")
}

pub struct Package {
    pub runtime: &'static str,
    pub npm: &'static str,
    pub bin: &'static str,
}
pub const PACKAGES: &[Package] = &[
    Package {
        runtime: "codex",
        npm: "@openai/codex",
        bin: "codex",
    },
    Package {
        runtime: "claudeCode",
        npm: "@anthropic-ai/claude-code",
        bin: "claude",
    },
    Package {
        runtime: "deepSeekHarness",
        npm: "@deepseek-ai/dsh",
        bin: "dsh",
    },
    Package {
        runtime: "geminiCli",
        npm: "@google/gemini-cli",
        bin: "gemini",
    },
    Package {
        runtime: "qwenCode",
        npm: "@qwen-code/qwen-code",
        bin: "qwen",
    },
    Package {
        runtime: "openCode",
        npm: "opencode-ai",
        bin: "opencode",
    },
    Package {
        runtime: "copilotCli",
        npm: "@github/copilot",
        bin: "copilot",
    },
    Package {
        runtime: "pi",
        npm: "@earendil-works/pi-coding-agent",
        bin: "pi",
    },
    Package {
        runtime: "codeBuddy",
        npm: "@tencent-ai/codebuddy-code",
        bin: "codebuddy",
    },
    Package {
        runtime: "auggie",
        npm: "@augmentcode/auggie",
        bin: "auggie",
    },
    Package {
        runtime: "kimiCode",
        npm: "@moonshot-ai/kimi-code",
        bin: "kimi",
    },
    Package {
        runtime: "cline",
        npm: "cline",
        bin: "cline",
    },
];

pub fn package(runtime: &str) -> Option<&'static Package> {
    PACKAGES.iter().find(|p| p.runtime == runtime)
}

const LEGACY_PI: Package = Package {
    runtime: "pi",
    npm: "@mariozechner/pi-coding-agent",
    bin: "pi",
};

fn package_sources(runtime: &str) -> impl Iterator<Item = &'static Package> {
    package(runtime)
        .into_iter()
        .chain((runtime == "pi").then_some(&LEGACY_PI))
}

pub(crate) fn install_version(runtime: &str) -> Result<String, AppError> {
    adapter_install_version(runtime)
        .map_or_else(|| latest(runtime), |version| Ok(version.to_owned()))
}

fn io_error(_: impl std::fmt::Display) -> AppError {
    AppError::new("tool_io", "无法读取工具文件或解析安装信息。")
}

fn path_error(path: &Path, error: std::io::Error) -> AppError {
    use std::io::ErrorKind;
    let message = match error.kind() {
        ErrorKind::StorageFull => "目标磁盘空间不足。",
        ErrorKind::ReadOnlyFilesystem => "目标磁盘为只读。",
        ErrorKind::CrossesDevices => "无法跨磁盘移动工具文件。",
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::AlreadyExists => {
            "目录不存在或路径被同名文件占用。"
        }
        #[cfg(windows)]
        _ if matches!(error.raw_os_error(), Some(32 | 33)) => {
            "文件正在使用，请关闭占用它的程序后重试。"
        }
        #[cfg(windows)]
        _ if error.raw_os_error() == Some(206) => "文件路径过长，请缩短目录名。",
        ErrorKind::PermissionDenied => "系统拒绝访问，请检查此路径的读写权限。",
        _ => "工具文件读写失败。",
    };
    let code = error
        .raw_os_error()
        .map(|n| format!(" (OS {n})"))
        .unwrap_or_default();
    AppError::new("tool_io", &format!("{message} · {}{code}", path.display()))
}

// 安装进程共用本次独立的可写目录。系统 TEMP 与 npm 默认缓存可能在其他磁盘或已失效。
fn isolate_install(command: &mut Command, profile: &Path) {
    crate::chat::isolation::apply(command, profile);
    for key in ["TEMP", "TMP", "TMPDIR"] {
        command.env(key, profile);
    }
    command.env("NPM_CONFIG_CACHE", profile.join("npm-cache"));
}

pub(crate) fn inspect_local(
    root: &Path,
    runtime: &str,
) -> Option<(String, Option<ToolInstallation>)> {
    #[cfg(windows)]
    if let Some(tool) = native_windows::inspect(root, runtime) {
        return Some((tool.version.clone(), Some(tool)));
    }
    let mut detected = None;
    for package in package_sources(runtime) {
        let Some((version, installation)) = inspect_package(root, package) else {
            continue;
        };
        if installation.is_some() {
            return Some((version, installation));
        }
        detected.get_or_insert(version);
    }
    detected.map(|version| (version, None))
}

fn inspect_package(root: &Path, package: &Package) -> Option<(String, Option<ToolInstallation>)> {
    let manifest = read_manifest(
        &root
            .join("node_modules")
            .join(package.npm)
            .join("package.json"),
    )
    .ok()?;
    if manifest.get("name").and_then(Value::as_str) != Some(package.npm) {
        return None;
    }
    let version = manifest.get("version")?.as_str()?;
    if semver::Version::parse(version).is_err() {
        return None;
    }
    let installation = if adapter_accepts_version(package.runtime, version) {
        resolve_manifest_entry(root, package, &manifest)
            .ok()
            .map(|(entry, node_based)| ToolInstallation {
                runtime_id: package.runtime.into(),
                version: version.into(),
                root: root.to_string_lossy().into_owned(),
                entry: entry.to_string_lossy().into_owned(),
                node_based,
            })
    } else {
        None
    };
    Some((version.into(), installation))
}

fn valid_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() < 100
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
}

pub fn latest(runtime: &str) -> Result<String, AppError> {
    let package = package(runtime).ok_or_else(|| {
        AppError::new(
            "install_unsupported",
            "该工具尚未核实自动安装源，可查看来源中的安装说明。",
        )
    })?;
    let url = format!(
        "https://registry.npmjs.org/{}/latest",
        package.npm.replace('/', "%2f")
    );
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| AppError::new("registry_network", "无法初始化工具版本检查。"))?
        .get(url)
        .send()
        .map_err(|_| AppError::new("registry_network", "无法检查工具新版本，请检查网络。"))?;
    if !response.status().is_success() {
        return Err(AppError::new(
            "registry_status",
            "工具发布源暂时不可用，请稍后重试。",
        ));
    }
    let mut bytes = Vec::new();
    response
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| AppError::new("registry_network", "无法检查工具新版本，请检查网络。"))?;
    if bytes.len() > 1024 * 1024 {
        return Err(AppError::new("registry_size", "工具版本元数据超过限制。"));
    }
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| AppError::new("version_invalid", "发布源没有返回有效版本。"))?;
    if value.get("name").and_then(Value::as_str) != Some(package.npm) {
        return Err(AppError::new("package_mismatch", "工具包身份校验失败。"));
    }
    value
        .get("version")
        .and_then(Value::as_str)
        .filter(|v| valid_version(v))
        .map(ToOwned::to_owned)
        .ok_or_else(|| AppError::new("version_invalid", "发布源没有返回有效版本。"))
}

fn read_manifest(path: &Path) -> Result<Value, AppError> {
    let file = std::fs::File::open(path).map_err(|e| path_error(path, e))?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| path_error(path, e))?;
    serde_json::from_slice(&bytes).map_err(io_error)
}

// 读取实际安装包的运行要求，不另外维护 Agent 与 Node 版本对照表。
// npm 的复杂范围不一定能由 semver 解析，遇到未知语法时交给实际启动验证。
fn node_requirements(tool: &ToolInstallation) -> Vec<semver::VersionReq> {
    if !cfg!(windows) || !tool.node_based {
        return Vec::new();
    }
    package_sources(&tool.runtime_id)
        .find_map(|source| {
            let path = Path::new(&tool.root)
                .join("node_modules")
                .join(source.npm)
                .join("package.json");
            let manifest = read_manifest(&path).ok()?;
            if manifest["name"] != source.npm || manifest["version"] != tool.version {
                return None;
            }
            manifest
                .pointer("/engines/node")?
                .as_str()?
                .split("||")
                .map(|part| semver::VersionReq::parse(part.trim()))
                .collect::<Result<Vec<_>, _>>()
                .ok()
        })
        .unwrap_or_default()
}

fn meets_requirements(path: &Path, requirements: &[semver::VersionReq]) -> bool {
    #[cfg(windows)]
    if !requirements.is_empty() {
        return native_windows::node_version(path)
            .and_then(|v| semver::Version::parse(&v).ok())
            .is_some_and(|version| requirements.iter().any(|r| r.matches(&version)));
    }
    #[cfg(not(windows))]
    let _ = (path, requirements);
    true
}

pub(crate) fn node_availability() -> impl Fn(&ToolInstallation) -> bool {
    let nodes: Vec<_> = node::candidates().collect();
    move |tool| {
        let requirements = node_requirements(tool);
        nodes
            .iter()
            .any(|path| meets_requirements(path, &requirements))
    }
}

pub fn process(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    // 安装与版本检查不继承模型凭据、Node 注入参数或项目环境变量。
    command.env_clear();
    for key in [
        "PATH",
        "PATHEXT",
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "COMSPEC",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    if executable
        .file_name()
        .is_some_and(|name| name == "node.exe" || (cfg!(target_os = "macos") && name == "node"))
    {
        add_node_path(&mut command, executable);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

// Agent 可能再启动 node、npm 或 npx。其他程序和系统 PATH 保持原样。
fn add_node_path(command: &mut Command, node: &Path) {
    if let Some(root) = node.parent() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(value) = std::env::join_paths(
            std::iter::once(root.to_owned())
                .chain(std::env::split_paths(&path).filter(|p| p != root)),
        ) {
            command.env("PATH", value);
        }
    }
}

fn stop(child: &mut std::process::Child) {
    if child.try_wait().is_ok_and(|status| status.is_some()) {
        return;
    }
    #[cfg(windows)]
    {
        if let Some(system) = std::env::var_os("SystemRoot") {
            let _ = process(&PathBuf::from(system).join("System32/taskkill.exe"))
                .args(["/PID", &child.id().to_string(), "/T", "/F"])
                .status();
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn unconfirmed_process() -> AppError {
    AppError::new(
        "tool_process_unconfirmed",
        "无法确认安装进程已全部退出，本次临时文件已保留。",
    )
}

pub fn wait_process(
    command: &mut Command,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<(), AppError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::new("cancelled", "工具操作已取消。"));
    }
    let mut child = command
        .spawn()
        .map_err(|_| AppError::new("spawn_failed", "无法启动安装器或工具，请检查运行环境。"))?;
    let guard = match crate::process_guard::ProcessGuard::attach(&child) {
        Ok(guard) => guard,
        Err(_) => {
            stop(&mut child);
            return Err(unconfirmed_process());
        }
    };
    let start = Instant::now();
    let result = loop {
        if cancel.load(Ordering::Relaxed) || start.elapsed() > timeout {
            break Err(if cancel.load(Ordering::Relaxed) {
                AppError::new("cancelled", "工具操作已取消，原版本保留。")
            } else {
                AppError::new(
                    "tool_timeout",
                    "操作超时，原版本保留。请检查网络或稍后重试。",
                )
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                break if status.success() {
                    Ok(())
                } else {
                    Err(AppError::new(
                        "tool_exit",
                        "安装或启动验证未通过，原版本保留。请检查网络、Node 版本和官方要求。",
                    ))
                };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => {
                break Err(AppError::new(
                    "tool_wait",
                    "无法读取工具进程状态，已停止此次操作。",
                ));
            }
        }
    };
    if !guard.settle(&mut child) {
        stop(&mut child);
        return Err(unconfirmed_process());
    }
    result
}

pub fn resolve_entry(root: &Path, package: &Package) -> Result<(PathBuf, bool), AppError> {
    let manifest = read_manifest(
        &root
            .join("node_modules")
            .join(package.npm)
            .join("package.json"),
    )?;
    resolve_manifest_entry(root, package, &manifest)
}

fn resolve_manifest_entry(
    root: &Path,
    package: &Package,
    manifest: &Value,
) -> Result<(PathBuf, bool), AppError> {
    if manifest.get("name").and_then(Value::as_str) != Some(package.npm) {
        return Err(AppError::new("package_mismatch", "安装后的包身份不匹配。"));
    }
    let launch_root = std::path::absolute(root).map_err(io_error)?;
    let package_root = root.join("node_modules").join(package.npm);
    let bin = manifest
        .get("bin")
        .and_then(|v| {
            v.as_str()
                .or_else(|| v.get(package.bin).and_then(Value::as_str))
        })
        .ok_or_else(|| AppError::new("bin_missing", "发行包没有预期命令入口。"))?;
    let mut entry_path = package_root.join(bin);
    // 禁止运行包安装脚本；新版发行包的 Windows 启动器由同版本平台依赖提供。
    #[cfg(all(windows, target_arch = "x86_64"))]
    if let Some((platform, executable)) = match package.runtime {
        "claudeCode" => Some(("@anthropic-ai/claude-code-win32-x64", "claude.exe")),
        "openCode" => Some(("opencode-windows-x64", "bin/opencode.exe")),
        "cline" => Some(("@cline/cli-windows-x64", "bin/cline.exe")),
        _ => None,
    } && (manifest["optionalDependencies"].get(platform).is_some()
        || manifest["dependencies"].get(platform).is_some()
        || !matches!(
            entry_path.extension().and_then(|s| s.to_str()),
            Some("js" | "mjs" | "cjs")
        ))
    {
        entry_path = [root, package_root.as_path()]
            .into_iter()
            .map(|location| location.join("node_modules").join(platform))
            .find_map(|platform_root| {
                let platform_manifest = read_manifest(&platform_root.join("package.json")).ok()?;
                let binary = platform_root.join(executable);
                (platform_manifest.get("name").and_then(Value::as_str) == Some(platform)
                    && matching_versions(manifest, &platform_manifest)
                    && binary.is_file())
                .then_some(binary)
            })
            .ok_or_else(|| AppError::new("package_mismatch", "工具平台包身份或版本不一致。"))?;
    }
    let entry = std::fs::canonicalize(entry_path).map_err(io_error)?;
    let root = std::fs::canonicalize(root).map_err(io_error)?;
    if !entry.starts_with(&root) || !entry.is_file() {
        return Err(AppError::new(
            "unsafe_entry",
            "工具命令入口超出了本次安装目录。",
        ));
    }
    // canonicalize 的 Windows 扩展前缀会使部分 Node 入口报 EISDIR。
    // 完成真实目标边界检查后，用已校验的相对路径构造普通启动路径。
    let entry = launch_root.join(entry.strip_prefix(&root).map_err(io_error)?);
    let extension = entry.extension().and_then(|s| s.to_str()).unwrap_or("");
    let node_based = if ["js", "mjs", "cjs"].contains(&extension) {
        true
    } else if extension == "exe" {
        false
    } else {
        let mut prefix = [0; 128];
        let count = std::fs::File::open(&entry)
            .map_err(io_error)?
            .read(&mut prefix)
            .map_err(io_error)?;
        if String::from_utf8_lossy(&prefix[..count])
            .lines()
            .next()
            .is_some_and(|l| l.starts_with("#!") && l.contains("node"))
        {
            true
        } else {
            return Err(AppError::new(
                "entry_unsupported",
                "该发行包需要尚未支持的启动方式，请使用官方安装方式。",
            ));
        }
    };
    Ok((entry, node_based))
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn matching_versions(package: &Value, platform: &Value) -> bool {
    let Some(version) = package.get("version").and_then(Value::as_str) else {
        return false;
    };
    semver::Version::parse(version).is_ok()
        && platform.get("version").and_then(Value::as_str) == Some(version)
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
mod platform_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn platform_versions_must_be_present_valid_and_identical() {
        for (package, platform) in [
            (json!({}), json!({})),
            (json!({"version":"unknown"}), json!({"version":"unknown"})),
            (json!({"version":"1.2.3"}), json!({"version":"1.2.4"})),
        ] {
            assert!(!matching_versions(&package, &platform));
        }
        assert!(matching_versions(
            &json!({"version":"1.2.3"}),
            &json!({"version":"1.2.3"})
        ));
    }
}

pub fn verify_installation(
    installation: &ToolInstallation,
    cancel: &AtomicBool,
) -> Result<(), AppError> {
    if installation.runtime_id == "zCode" {
        return zcode::verify(installation, cancel);
    }
    let mut verify = tool_program(installation)?;
    let profile = node::scratch()?;
    isolate_install(&mut verify, profile.path());
    verify
        .arg("--version")
        .current_dir(profile.path())
        .env("DSH_HOME", profile.path());
    wait_process(&mut verify, cancel, Duration::from_secs(25))
}

/// 执行已选发行包入口。重新核对版本和入口，避免外部升级改变本次进程。
pub fn tool_program(installation: &ToolInstallation) -> Result<Command, AppError> {
    let root = Path::new(&installation.root);
    let (entry, node_based) = if installation.runtime_id == "zCode" {
        (PathBuf::from(&installation.entry), true)
    } else {
        let packages = package_sources(&installation.runtime_id)
            .filter_map(|package| inspect_package(root, package)?.1);
        #[cfg(windows)]
        let packages = packages.chain(
            std::iter::once_with(|| native_windows::inspect(root, &installation.runtime_id))
                .flatten(),
        );
        let candidate = packages
            .into_iter()
            .find(|candidate| candidate == installation)
            .ok_or_else(|| {
                AppError::new("version_mismatch", "工具的版本或入口已变化，请重新检测。")
            })?;
        (PathBuf::from(candidate.entry), candidate.node_based)
    };
    if node_based {
        let requirements = node_requirements(installation);
        let node = node::candidates()
            .find(|p| meets_requirements(p, &requirements))
            .ok_or_else(|| {
                AppError::new(
                    "node_missing",
                    "未找到兼容的 Node.js，请在 Agent 工具中补齐运行环境。",
                )
            })?;
        let mut command = process(&node);
        command.arg(entry);
        Ok(command)
    } else {
        let mut command = process(&entry);
        if let Ok(node) = node_path() {
            add_node_path(&mut command, &node);
        }
        Ok(command)
    }
}

fn unsafe_stage() -> AppError {
    AppError::new(
        "unsafe_stage",
        "工具目录含链接、重解析点或超出了应用管理范围。",
    )
}

fn managed_stage_parent(
    data_dir: &Path,
    package: &Package,
    create: bool,
) -> Result<(PathBuf, PathBuf), AppError> {
    if create {
        std::fs::create_dir_all(data_dir).map_err(|e| path_error(data_dir, e))?;
    }
    let tools = data_dir.join("tools");
    let target = tools.join(package.runtime);
    for path in [data_dir, &tools, &target] {
        if create && path != data_dir {
            std::fs::create_dir(path)
                .or_else(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        Ok(())
                    } else {
                        Err(error)
                    }
                })
                .map_err(|e| path_error(path, e))?;
        }
        if !crate::tool_lifecycle::no_link(path).is_ok_and(|meta| meta.is_dir()) {
            return Err(unsafe_stage());
        }
    }
    let data = std::fs::canonicalize(data_dir).map_err(io_error)?;
    let resolved = std::fs::canonicalize(&target).map_err(io_error)?;
    if resolved != data.join("tools").join(package.runtime) {
        return Err(unsafe_stage());
    }
    Ok((target, resolved))
}

fn reserve_stage(data_dir: &Path, package: &Package, version: &str) -> Result<PathBuf, AppError> {
    let (target, _) = managed_stage_parent(data_dir, package, true)?;
    let stage = target.join(format!("{version}-{}", uuid::Uuid::new_v4()));
    // 独占新建，绝不采用已有路径作为本次安装目录。
    std::fs::create_dir(&stage).map_err(|e| path_error(&stage, e))?;
    Ok(stage)
}

fn remove_failed_stage(data_dir: &Path, package: &Package, stage: &Path) -> Result<(), AppError> {
    // Windows 报告进程退出时，文件句柄有时还未释放。每次重试都重新检查目录边界。
    #[cfg(windows)]
    for delay in [25, 50, 100, 200, 400] {
        match try_remove_stage(data_dir, package, stage) {
            Err(error) if matches!(error.code.as_str(), "uninstall_io" | "tool_io") => {
                std::thread::sleep(Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    try_remove_stage(data_dir, package, stage)
}

fn try_remove_stage(data_dir: &Path, package: &Package, stage: &Path) -> Result<(), AppError> {
    let (_, parent) = managed_stage_parent(data_dir, package, false)?;
    let expected = parent.join(stage.file_name().ok_or_else(unsafe_stage)?);
    if !crate::tool_lifecycle::no_link(stage).is_ok_and(|meta| meta.is_dir())
        || std::fs::canonicalize(stage).map_err(io_error)? != expected
    {
        return Err(unsafe_stage());
    }
    crate::tool_lifecycle::remove_managed_tree(&expected)
}

fn with_stage<T>(
    data_dir: &Path,
    package: &Package,
    version: &str,
    install: impl FnOnce(&Path) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let root = reserve_stage(data_dir, package, version)?;
    let mut result = install(&root);
    if let Err(error) = &mut result
        && error.code != "tool_process_unconfirmed"
        && remove_failed_stage(data_dir, package, &root).is_err()
    {
        error.message.push_str(" 本次未完成的临时文件已保留。");
    }
    result
}

/// 只缺少运行环境时，先验证已有入口。系统安装和应用副本始终分别登记。
pub fn install_or_repair(
    runtime: &str,
    data_dir: &Path,
    cancel: Arc<AtomicBool>,
    previous: Option<ToolInstallation>,
    repair_only: bool,
    progress: impl Fn(&str, &str),
) -> Result<ToolOutcome, AppError> {
    // 同时补齐多个 Agent 时，共用的 Node 可能已经就绪。不能因此转成下载 Agent。
    let managed = previous.as_ref().filter(|tool| {
        tool.runtime_id == runtime
            && Path::new(&tool.entry).is_file()
            && adapter_accepts_version(runtime, &tool.version)
    });
    let existing = managed.cloned().or_else(|| {
        system_search_paths()
            .iter()
            .find_map(|root| inspect_local(root, runtime)?.1)
    });
    let has_node = node_availability();
    if let Some(tool) = existing.filter(|tool| repair_only || (tool.node_based && !has_node(tool)))
    {
        if tool.node_based {
            let requirements = node_requirements(&tool);
            node::ensure_matching(data_dir, &cancel, &progress, |p| {
                meets_requirements(p, &requirements)
            })?;
        }
        progress("verifying", "正在验证已安装版本…");
        verify_installation(&tool, &cancel)?;
        return Ok(if managed.is_some() {
            ToolOutcome::Managed(tool)
        } else {
            ToolOutcome::System(tool)
        });
    }
    if repair_only {
        return Err(AppError::new(
            "installation_missing",
            "安装记录已变化，请重新检测。",
        ));
    }
    install(runtime, data_dir, cancel, previous, progress).map(ToolOutcome::Managed)
}

pub fn install(
    runtime: &str,
    data_dir: &Path,
    cancel: Arc<AtomicBool>,
    previous: Option<ToolInstallation>,
    progress: impl Fn(&str, &str),
) -> Result<ToolInstallation, AppError> {
    if !supported(runtime) {
        return Err(AppError::new(
            "install_unsupported",
            "该工具尚未核实自动安装源。",
        ));
    }
    progress("checking", "正在确定安装版本并检查运行环境…");
    let (node, npm) = ensure_node(data_dir, &cancel, &progress)?;
    let Some(package) = package(runtime) else {
        return zcode::install(data_dir, &cancel, previous, progress);
    };
    let version = install_version(runtime)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::new("cancelled", "工具操作已取消。"));
    }
    if let Some(previous) = previous
        && adapter_accepts_version(runtime, &previous.version)
        && crate::tool_lifecycle::compare_versions(Some(&previous.version), &version)
            == hanaloom_core::ToolUpdateStatus::Current
        && Path::new(&previous.entry).is_file()
    {
        progress("verifying", "正在验证已安装版本…");
        verify_installation(&previous, &cancel)?;
        return Ok(previous);
    }
    with_stage(data_dir, package, &version, |root| {
        let profile = node::scratch()?;
        let config = profile.path().join("empty.npmrc");
        std::fs::write(&config, "").map_err(|e| path_error(&config, e))?;
        progress("installing", "正在下载并安装，首次安装可能需要几分钟…");
        let mut command = process(&node);
        isolate_install(&mut command, profile.path());
        command
            .arg(&npm)
            .arg("install")
            .arg("--prefix")
            .arg(root)
            .args([
                "--no-audit",
                "--no-fund",
                "--ignore-scripts",
                "--registry=https://registry.npmjs.org",
            ])
            .arg("--userconfig")
            .arg(&config)
            .arg(format!("{}@{version}", package.npm))
            .current_dir(root);
        wait_process(&mut command, &cancel, Duration::from_secs(600))?;
        progress("verifying", "正在验证命令入口…");
        let (entry, node_based) = resolve_entry(root, package)?;
        let installation = ToolInstallation {
            runtime_id: runtime.into(),
            version: version.clone(),
            root: root.to_string_lossy().into_owned(),
            entry: entry.to_string_lossy().into_owned(),
            node_based,
        };
        let requirements = node_requirements(&installation);
        if !meets_requirements(&node, &requirements) {
            node::ensure_matching(data_dir, &cancel, &progress, |p| {
                meets_requirements(p, &requirements)
            })?;
        }
        verify_installation(&installation, &cancel)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::new("cancelled", "工具操作已取消，原版本保留。"));
        }
        Ok(installation)
    })
}

#[cfg(test)]
mod stage_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn file_errors_distinguish_drive_access_and_locks() {
        let target = Path::new(r"D:\工具 根目录\资源");
        for (code, expected) in [
            (5, "拒绝访问"),
            (32, "正在使用"),
            (112, "空间不足"),
            (183, "同名文件"),
            (206, "路径过长"),
        ] {
            let failure = path_error(target, std::io::Error::from_raw_os_error(code));
            assert!(failure.message.contains(expected), "{}", failure.message);
            assert!(
                failure
                    .message
                    .contains(&format!("{} (OS {code})", target.display()))
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn installed_package_declares_its_own_node_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("node_modules/@deepseek-ai/dsh");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("cli.js"), "").unwrap();
        let tool = |range: &str| {
            let manifest = serde_json::json!({"name":"@deepseek-ai/dsh","version":"0.3.0-rc.3","bin":{"dsh":"cli.js"},"engines":{"node":range}});
            std::fs::write(package.join("package.json"), manifest.to_string()).unwrap();
            inspect_local(dir.path(), "deepSeekHarness")
                .unwrap()
                .1
                .unwrap()
        };
        let ranges = node_requirements(&tool("^24.22.3 || >=26.13.1"));
        for (version, valid) in [
            ("24.18.0", false),
            ("24.22.3", true),
            ("25.0.0", false),
            ("26.13.1", true),
        ] {
            let version = semver::Version::parse(version).unwrap();
            assert_eq!(ranges.iter().any(|r| r.matches(&version)), valid);
        }
        assert!(node_requirements(&tool(">=18 || unspecified")).is_empty());
    }

    #[test]
    fn system_packages_keep_the_detected_version_and_only_reuse_supported_entries() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let packages = root.join("node_modules");
        for (name, bin, version) in [
            ("@openai/codex", "codex", "0.144.5"),
            ("@deepseek-ai/dsh", "dsh", "0.2.2-rc.5"),
            (LEGACY_PI.npm, "pi", "0.73.1"),
        ] {
            let folder = packages.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            let manifest = serde_json::json!({
                "name": name, "version": version, "bin": { (bin): "cli.js" }
            });
            std::fs::write(folder.join("package.json"), manifest.to_string()).unwrap();
            std::fs::write(folder.join("cli.js"), b"").unwrap();
        }
        let (version, codex) = inspect_local(root, "codex").unwrap();
        assert_eq!(version, "0.144.5");
        assert!(codex.is_none());
        let (_, harness) = inspect_local(root, "deepSeekHarness").unwrap();
        let harness = harness.unwrap();
        assert!(Path::new(&harness.entry).is_file());
        let (_, pi) = inspect_local(root, "pi").unwrap();
        assert_eq!(pi.unwrap().version, "0.73.1");
    }

    #[cfg(windows)]
    #[test]
    fn isolated_process_resolves_windows_commands_and_captures_output() {
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let output = process(&shell)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$ErrorActionPreference='Stop'; cmd /d /c echo hanaloom-process-ok",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "hanaloom-process-ok"
        );
    }

    #[test]
    fn failed_stage_cleanup_preserves_active_versions_and_unconfirmed_files() {
        let data = tempfile::tempdir().unwrap();
        let codex = package("codex").unwrap();
        let active = data.path().join("tools/codex/active");
        std::fs::create_dir_all(&active).unwrap();
        let active_file = active.join("keep.json");
        std::fs::write(&active_file, b"active").unwrap();
        let project = tempfile::tempdir().unwrap();
        let project_file = project.path().join("keep.txt");
        std::fs::write(&project_file, b"user").unwrap();
        for code in ["tool_exit", "tool_process_unconfirmed", "cancelled"] {
            let mut stage = PathBuf::new();
            let result: Result<(), AppError> = with_stage(data.path(), codex, "1.2.3", |root| {
                stage = root.to_owned();
                std::fs::write(root.join("transient.txt"), b"npm").unwrap();
                Err(AppError::new(code, "验收夹具"))
            });
            assert_eq!(result.unwrap_err().code, code);
            assert_eq!(stage.exists(), code == "tool_process_unconfirmed");
        }
        assert_eq!(std::fs::read(active_file).unwrap(), b"active");
        assert_eq!(std::fs::read(project_file).unwrap(), b"user");
        assert_eq!(
            remove_failed_stage(data.path(), codex, project.path())
                .unwrap_err()
                .code,
            "unsafe_stage"
        );
    }

    #[cfg(windows)]
    #[test]
    fn stage_with_an_external_link_is_retained() {
        let data = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let kept = project.path().join("keep.txt");
        std::fs::write(&kept, b"user").unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let package = package("codex").unwrap();
        let mut stage = PathBuf::new();
        let result: Result<(), AppError> = with_stage(data.path(), package, "1.2.3", |root| {
            stage = root.to_owned();
            let mut command = process(&system.join("cmd.exe"));
            command.raw_arg(format!(
                r#"/d /c mklink /J linked "{}""#,
                project.path().display()
            ));
            command.current_dir(root);
            assert!(command.status().unwrap().success());
            Err(AppError::new("tool_exit", "验收夹具"))
        });
        assert!(result.unwrap_err().message.contains("已保留"));
        assert!(std::fs::symlink_metadata(stage.join("linked")).is_ok());
        assert_eq!(std::fs::read(kept).unwrap(), b"user");
    }

    #[cfg(windows)]
    use std::os::windows::process::CommandExt;

    #[cfg(windows)]
    #[test]
    fn cancelled_stage_recovers_after_a_temporary_file_lock() {
        use std::os::windows::fs::OpenOptionsExt;

        let data = tempfile::tempdir().unwrap();
        let codex = package("codex").unwrap();
        let stage = reserve_stage(data.path(), codex, "1.2.3").unwrap();
        let lock = std::fs::File::options()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(stage.join("transient.txt"))
            .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                drop(lock);
            });
            remove_failed_stage(data.path(), codex, &stage).unwrap();
        });
        assert!(!stage.exists());
    }

    #[cfg(windows)]
    #[test]
    fn running_install_can_stop_and_reclaim_its_stage() {
        let data = tempfile::tempdir().unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let codex = package("codex").unwrap();
        let mut stage = PathBuf::new();
        let error = with_stage(data.path(), codex, "1.2.3", |root| {
            stage = root.to_owned();
            let mut cmd = process(&system.join("cmd.exe"));
            cmd.args([
                "/d",
                "/c",
                "echo ready>started.txt & ping -n 30 127.0.0.1 >nul",
            ])
            .current_dir(root);
            let cancel = AtomicBool::new(false);
            std::thread::scope(|scope| {
                let worker =
                    scope.spawn(|| wait_process(&mut cmd, &cancel, Duration::from_secs(8)));
                let deadline = Instant::now() + Duration::from_secs(3);
                while !root.join("started.txt").is_file() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(root.join("started.txt").is_file());
                cancel.store(true, Ordering::Relaxed);
                worker.join().unwrap()
            })
        })
        .unwrap_err();
        assert_eq!(error.code, "cancelled");
        assert!(!stage.exists());
    }
}
