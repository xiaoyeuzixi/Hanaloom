use hanaloom_core::{
    AppError, RuntimeEntry, Snapshot, ToolInstallation, ToolUpdate, ToolUpdateStatus,
};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn installed_catalog(snapshot: &Snapshot) -> Vec<RuntimeEntry> {
    resolve_catalog(snapshot, crate::catalog::local_catalog())
}

// 两份入口均有效时才额外检查 Node。回退只改变本次选择，不改变安装归属。
fn choose_tool<'a>(
    snapshot: &'a Snapshot,
    runtime: &str,
    has_node: impl Fn(&ToolInstallation) -> bool,
) -> Option<&'a ToolInstallation> {
    let first = snapshot.runnable_tool(runtime)?;
    if first.node_based
        && snapshot.managed_tool(runtime) == Some(first)
        && let Some(system) = snapshot.system_tool(runtime)
        && !has_node(first)
        && (!system.node_based || has_node(system))
    {
        return Some(system);
    }
    Some(first)
}

/// 会话与账号操作沿用设置页的选择。没有替代入口时保留原入口，由启动检查报告具体错误。
pub fn preferred_tool<'a>(snapshot: &'a Snapshot, runtime: &str) -> Option<&'a ToolInstallation> {
    let nodes = std::cell::LazyCell::new(crate::installer::node_availability);
    choose_tool(snapshot, runtime, |tool| nodes(tool))
}

pub fn resolve_catalog(snapshot: &Snapshot, mut runtimes: Vec<RuntimeEntry>) -> Vec<RuntimeEntry> {
    let node_available = crate::installer::node_availability();
    for runtime in &mut runtimes {
        let managed = snapshot.managed_tool(&runtime.id);
        runtime.managed = managed.is_some();
        if let Some(tool) = choose_tool(snapshot, &runtime.id, &node_available) {
            runtime.installed = true;
            // 用户卸载系统 Node 后，仍可通过原安装入口补齐环境，无需先删除 Agent。
            runtime.needs_node = tool.node_based && !node_available(tool);
            runtime.runnable = !runtime.needs_node;
            runtime.using_system = managed != Some(tool);
            runtime.installed_version = Some(tool.version.clone());
        } else if let Some(tool) = managed.filter(|item| Path::new(&item.entry).is_file()) {
            runtime.installed = true;
            runtime.using_system = false;
            runtime.needs_node = false;
            runtime.installed_version = Some(tool.version.clone());
        }
    }
    runtimes
}

pub fn now() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(u32::MAX as u64) as u32
}

pub fn compare_versions(installed: Option<&str>, latest: &str) -> ToolUpdateStatus {
    let Some(current) = installed.and_then(|v| semver::Version::parse(v).ok()) else {
        return ToolUpdateStatus::Unknown;
    };
    let Ok(published) = semver::Version::parse(latest) else {
        return ToolUpdateStatus::Unknown;
    };
    if current.cmp_precedence(&published).is_lt() {
        ToolUpdateStatus::Available
    } else {
        ToolUpdateStatus::Current
    }
}

pub fn needs_check(
    runtime: &RuntimeEntry,
    cached: Option<&ToolUpdate>,
    timestamp: u32,
    force: bool,
) -> bool {
    if !runtime.installed {
        return false;
    }
    let Some(cached) = cached else {
        return true;
    };
    let lifetime = if cached.status == ToolUpdateStatus::Failed {
        300
    } else {
        6 * 3600
    };
    force
        || cached.installed_version != runtime.installed_version
        || timestamp < cached.checked_at
        || timestamp - cached.checked_at >= lifetime
}

pub fn check(runtime: &RuntimeEntry) -> ToolUpdate {
    let mut result = ToolUpdate {
        runtime_id: runtime.id.clone(),
        installed_version: runtime.installed_version.clone(),
        latest_version: None,
        checked_at: now(),
        status: ToolUpdateStatus::Unsupported,
        message: "此安装来源暂不支持自动检查版本。".into(),
    };
    if crate::installer::package(&runtime.id).is_none() {
        return result;
    }
    let recommended = hanaloom_core::adapter_install_version(&runtime.id);
    let installed = runtime.installed_version.as_deref();
    if let Some(compatible) = recommended
        && installed
            .is_some_and(|version| !hanaloom_core::adapter_accepts_version(&runtime.id, version))
    {
        result.status = ToolUpdateStatus::Incompatible;
        result.latest_version = Some(compatible.into());
        result.message = format!("当前版本尚未适配，可安装兼容版本 {compatible}。");
        return result;
    }
    match crate::installer::latest(&runtime.id) {
        Ok(latest) => {
            let compatible = recommended.unwrap_or(&latest);
            result.status = compare_versions(installed, compatible);
            result.message = match result.status {
                ToolUpdateStatus::Available => format!("可更新至 {compatible}"),
                ToolUpdateStatus::Current if installed == Some(latest.as_str()) => {
                    "已是最新版本".into()
                }
                ToolUpdateStatus::Current => "当前版本无需更新。".into(),
                _ => "无法确认当前版本，未判断为待更新。".into(),
            };
            result.latest_version = Some(compatible.into());
        }
        Err(error) => {
            result.status = ToolUpdateStatus::Failed;
            result.message = error.message;
        }
    }
    result
}

/// 每批最多三个网络请求；调用方在阻塞线程执行，不占用数据库锁或窗口线程。
pub fn check_updates(snapshot: &Snapshot, force: bool) -> Vec<ToolUpdate> {
    let timestamp = now();
    let pending = installed_catalog(snapshot)
        .into_iter()
        .filter(|runtime| {
            needs_check(
                runtime,
                snapshot
                    .tool_updates
                    .iter()
                    .find(|u| u.runtime_id == runtime.id),
                timestamp,
                force,
            )
        })
        .collect::<Vec<_>>();
    let mut results = Vec::new();
    for batch in pending.chunks(3) {
        std::thread::scope(|scope| {
            let workers = batch
                .iter()
                .map(|runtime| scope.spawn(move || check(runtime)))
                .collect::<Vec<_>>();
            for worker in workers {
                if let Ok(result) = worker.join() {
                    results.push(result);
                }
            }
        });
    }
    results
}

fn file_error(_: impl std::fmt::Display) -> AppError {
    AppError::new(
        "uninstall_io",
        "卸载未完成，请关闭占用工具文件的程序后重试。",
    )
}

pub(crate) fn no_link(path: &Path) -> Result<std::fs::Metadata, AppError> {
    let metadata = std::fs::symlink_metadata(path).map_err(file_error)?;
    let mut linked = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        linked |= metadata.file_attributes() & 0x400 != 0;
    }
    if linked {
        return Err(AppError::new(
            "unsafe_uninstall",
            "安装目录含链接或重解析点，已停止卸载。",
        ));
    }
    Ok(metadata)
}

fn inspect_tree(path: &Path, directories: &mut usize, depth: usize) -> Result<(), AppError> {
    // 正常的 npm 安装也可能超过十万个条目。每个条目都查链接，仅目录占用遍历预算。
    if !no_link(path)?.is_dir() {
        return Ok(());
    }
    *directories += 1;
    if *directories > 100_000 || depth > 128 {
        return Err(AppError::new(
            "unsafe_uninstall",
            "安装目录规模异常，已停止卸载。",
        ));
    }
    for entry in std::fs::read_dir(path).map_err(file_error)? {
        inspect_tree(&entry.map_err(file_error)?.path(), directories, depth + 1)?;
    }
    Ok(())
}

pub(crate) fn remove_managed_tree(path: &Path) -> Result<(), AppError> {
    inspect_tree(path, &mut 0, 0)?;
    std::fs::remove_dir_all(path).map_err(file_error)
}

/// 只删除本应用独占的工具目录；用户配置、全局 CLI 和模型凭据不在删除范围。
pub fn uninstall(data_dir: &Path, installation: &ToolInstallation) -> Result<(), AppError> {
    if !crate::installer::supported(&installation.runtime_id) {
        return Err(AppError::new(
            "uninstall_unsupported",
            "只能卸载应用管理的已核实工具。",
        ));
    }
    let data = std::fs::canonicalize(data_dir).map_err(file_error)?;
    let tools = data.join("tools");
    if !tools.try_exists().map_err(file_error)? {
        return Ok(());
    }
    no_link(&tools)?;
    let target = tools.join(&installation.runtime_id);
    if !target.try_exists().map_err(file_error)? {
        return Ok(());
    }
    no_link(&target)?;
    let target = std::fs::canonicalize(&target).map_err(file_error)?;
    if target.parent() != Some(tools.as_path()) || !target.starts_with(&data) {
        return Err(AppError::new(
            "unsafe_uninstall",
            "安装目录超出应用管理范围，已停止卸载。",
        ));
    }
    let registered = Path::new(&installation.root);
    if registered.file_name().is_none()
        || registered
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok())
            .as_deref()
            != Some(target.as_path())
    {
        return Err(AppError::new(
            "unsafe_uninstall",
            "安装记录与应用管理目录不一致，已停止卸载。",
        ));
    }
    // 登记版本已经不存在时，只移除安装记录，保留仍在目录中的其他版本。
    if !registered.try_exists().map_err(file_error)? {
        return Ok(());
    }
    if !no_link(registered)?.is_dir() {
        return Err(AppError::new(
            "unsafe_uninstall",
            "安装记录没有指向有效的版本目录，已停止卸载。",
        ));
    }
    // 递归删除目标由应用目录和白名单工具 ID 推导。
    remove_managed_tree(&target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_copy_fills_a_node_gap_without_changing_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let install = |version: &str| {
            let entry = dir.path().join(version);
            std::fs::write(&entry, "").unwrap();
            ToolInstallation {
                runtime_id: "deepSeekHarness".into(),
                version: version.into(),
                root: dir.path().to_string_lossy().into(),
                entry: entry.to_string_lossy().into(),
                node_based: true,
            }
        };
        let managed = install("0.3.0-rc.4");
        let system = install("0.2.2-rc.5");
        let id = &managed.runtime_id;
        let mut state = Snapshot {
            installations: vec![managed.clone()],
            local_installations: vec![system.clone()],
            ..Default::default()
        };
        let only_system = |tool: &ToolInstallation| tool == &system;
        assert_eq!(choose_tool(&state, id, only_system), Some(&system));
        assert_eq!(state.managed_tool(id), Some(&managed));
        assert_eq!(choose_tool(&state, id, |_| true), Some(&managed));
        assert_eq!(choose_tool(&state, id, |_| false), Some(&managed));
        state.local_installations[0].version = "0.1.0".into();
        assert_eq!(choose_tool(&state, id, |t| t != &managed), Some(&managed));
        state.local_installations[0] = system.clone();
        std::fs::remove_file(&system.entry).unwrap();
        assert_eq!(choose_tool(&state, id, only_system), Some(&managed));
    }

    #[test]
    fn regular_files_do_not_exhaust_the_directory_budget() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("entry.js"), b"").unwrap();
        std::fs::write(root.path().join("package.json"), b"{}").unwrap();
        let mut directories = 99_999;
        inspect_tree(root.path(), &mut directories, 0).unwrap();
        assert_eq!(directories, 100_000);
        std::fs::create_dir(root.path().join("nested")).unwrap();
        for (count, depth) in [(99_999, 0), (0, 128)] {
            let mut visited = count;
            assert_eq!(
                inspect_tree(root.path(), &mut visited, depth)
                    .unwrap_err()
                    .code,
                "unsafe_uninstall"
            );
        }
        assert!(root.path().join("entry.js").is_file());
    }

    #[test]
    fn managed_unrecognized_cli_can_request_compatible_version_without_remote_discovery() {
        let mut runtime = crate::catalog::local_catalog()
            .into_iter()
            .find(|item| item.id == "codex")
            .unwrap();
        runtime.installed = true;
        runtime.managed = true;
        runtime.installed_version = Some("999.0.0".into());
        let target = crate::installer::install_version(&runtime.id).unwrap();
        let update = check(&runtime);
        assert_eq!(update.status, ToolUpdateStatus::Incompatible);
        assert_eq!(update.latest_version.as_deref(), Some(target.as_str()));
        assert!(hanaloom_core::adapter_accepts_version(&runtime.id, &target));
    }

    #[test]
    fn uninstall_keeps_managed_versions_when_registered_ownership_is_uncertain() {
        let data = tempfile::tempdir().unwrap();
        let target = data.path().join("tools/codex");
        let previous = target.join("previous");
        let external = data.path().join("elsewhere");
        std::fs::create_dir_all(&previous).unwrap();
        std::fs::create_dir(&external).unwrap();
        std::fs::write(previous.join("package.json"), "{}").unwrap();
        let mut installation = ToolInstallation {
            runtime_id: "codex".into(),
            version: "1.0.0".into(),
            root: external.to_string_lossy().into_owned(),
            entry: external.join("codex.exe").to_string_lossy().into_owned(),
            node_based: false,
        };
        assert_eq!(
            uninstall(data.path(), &installation).unwrap_err().code,
            "unsafe_uninstall"
        );
        installation.root = target.join("..").to_string_lossy().into_owned();
        assert_eq!(
            uninstall(data.path(), &installation).unwrap_err().code,
            "unsafe_uninstall"
        );
        installation.root = target.join("missing").to_string_lossy().into_owned();
        uninstall(data.path(), &installation).unwrap();
        assert!(previous.join("package.json").is_file());
        assert!(external.is_dir());
    }
}
