use hanaloom_core::{
    AppError,
    maintenance::{RunCacheAction, RunCacheResult},
};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

static ACTIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);
static SWEEP: Mutex<()> = Mutex::new(());

pub(crate) struct RunProfile {
    directory: tempfile::TempDir,
    cache: Option<PathBuf>,
    // 先析构临时目录，再解除登记。清理不会和本轮正常退出竞争。
    _registration: Registration,
}

struct Registration(PathBuf);

impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() {
            active.remove(&self.0);
        }
    }
}

impl RunProfile {
    pub(crate) fn new(parent: &Path, prefix: &str) -> io::Result<Self> {
        let resolved_parent = fs::canonicalize(parent)?;
        let mut active = ACTIVE
            .lock()
            .map_err(|_| io::Error::other("无法登记临时运行目录"))?;
        let directory = tempfile::Builder::new()
            .prefix(prefix)
            .rand_bytes(6)
            .tempdir_in(parent)?;
        let name = directory
            .path()
            .file_name()
            .ok_or_else(|| io::Error::other("临时目录缺少名称"))?;
        let key = resolved_parent.join(name);
        active.insert(key.clone());
        Ok(Self {
            directory,
            cache: None,
            _registration: Registration(key),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        self.cache
            .as_deref()
            .unwrap_or_else(|| self.directory.path())
    }

    #[cfg(windows)]
    pub(crate) fn restricted(&self) -> bool {
        self.cache.is_some()
    }

    #[cfg(windows)]
    pub(crate) fn restrict(&mut self) -> Result<(), AppError> {
        let path = self.directory.path().join("runtime");
        crate::workspace_host::initialize_cache(&path)?;
        self.cache = Some(path);
        Ok(())
    }
}

fn profile_name(name: &str) -> bool {
    name.split_once('-').is_some_and(|(kind, suffix)| {
        matches!(kind, "chat" | "agent" | "harness")
            && suffix.len() == 6
            && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn profile_bytes(path: &Path, root: &Path, projects: &[PathBuf]) -> io::Result<Option<u64>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || linked(&metadata) {
        return Ok(None);
    }
    let resolved = fs::canonicalize(path)?;
    if resolved.parent() != Some(root)
        || projects
            .iter()
            .any(|project| resolved.starts_with(project) || project.starts_with(&resolved))
    {
        return Ok(None);
    }
    let workspace = resolved.join("workspace");
    let metadata = match fs::symlink_metadata(&workspace) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_dir()
        || linked(&metadata)
        || fs::read_dir(workspace)?.next().transpose()?.is_some()
    {
        return Ok(None);
    }
    if !fs::symlink_metadata(resolved.join("tmp")).is_ok_and(|m| m.is_dir() && !linked(&m)) {
        return Ok(None);
    }
    let mut pending = vec![resolved];
    let mut bytes = 0u64;
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if linked(&metadata) {
                return Ok(None);
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if metadata.is_file() {
                bytes = bytes.saturating_add(metadata.len());
            } else {
                return Ok(None);
            }
        }
    }
    Ok(Some(bytes))
}

/// 仅枚举运行目录的直属临时配置，目录枚举与新配置登记共用一把短锁。
pub fn manage(
    data: &Path,
    action: RunCacheAction,
    projects: impl FnOnce() -> Result<Vec<PathBuf>, AppError>,
) -> Result<RunCacheResult, AppError> {
    let unavailable = || AppError::new("run_cache", "无法读取临时缓存，请检查本机应用目录权限。");
    let _sweep = SWEEP
        .try_lock()
        .map_err(|_| AppError::new("run_cache_busy", "正在检查或清理缓存，请稍后重试。"))?;
    let projects = projects()?;
    let mut result = RunCacheResult::default();
    let root = fs::canonicalize(data)
        .map_err(|_| unavailable())?
        .join("runs");
    match fs::symlink_metadata(&root) {
        Ok(metadata) if metadata.is_dir() && !linked(&metadata) => (),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(result),
        _ => return Err(unavailable()),
    }
    let candidates = {
        let active = ACTIVE.lock().map_err(|_| unavailable())?;
        let mut candidates = Vec::new();
        for entry in fs::read_dir(&root).map_err(|_| unavailable())? {
            let entry = entry.map_err(|_| unavailable())?;
            let name = entry.file_name();
            if !name.to_str().is_some_and(profile_name) {
                continue;
            }
            let path = entry.path();
            if active.contains(&path) {
                result.retained += 1;
            } else {
                candidates.push(path);
            }
        }
        candidates
    };
    for path in candidates {
        let bytes = match profile_bytes(&path, &root, &projects) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                result.retained += 1;
                continue;
            }
            Err(_) => {
                result.errors += 1;
                continue;
            }
        };
        if matches!(action, RunCacheAction::Clean) {
            // 已核对实际根路径和工作区。标准库删除不会跟随子项中的符号链接。
            if fs::remove_dir_all(&path).is_ok() {
                result.removed += 1;
                result.removed_bytes = result.removed_bytes.saturating_add(bytes);
            } else {
                result.errors += 1;
                if let Ok(Some(remaining)) = profile_bytes(&path, &root, &projects) {
                    result.profiles += 1;
                    result.bytes = result.bytes.saturating_add(remaining);
                }
            }
        } else {
            result.profiles += 1;
            result.bytes = result.bytes.saturating_add(bytes);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning_only_removes_unclaimed_profiles_with_empty_workspaces() {
        let data = tempfile::tempdir().unwrap();
        let runs = data.path().join("runs");
        fs::create_dir(&runs).unwrap();
        let residue = runs.join("agent-123456");
        let project = runs.join("chat-123456");
        let delivery = runs.join("harness-123456");
        let unknown = runs.join("chat-abcdef");
        let worktree = runs.join("git-workspaces");
        let live = RunProfile::new(&runs, "agent-").unwrap();
        for path in [residue.as_path(), &project, &delivery, live.path()] {
            fs::create_dir_all(path.join("workspace")).unwrap();
            fs::create_dir_all(path.join("tmp")).unwrap();
            fs::write(path.join("tmp/trace"), b"abc").unwrap();
        }
        fs::create_dir_all(unknown.join("workspace")).unwrap();
        fs::write(delivery.join("workspace/成品.txt"), b"delivery").unwrap();
        fs::create_dir(&worktree).unwrap();
        fs::write(worktree.join("notes"), b"worktree").unwrap();
        let workspace = fs::canonicalize(project.join("workspace")).unwrap();
        let scan = |action| manage(data.path(), action, || Ok(vec![workspace.clone()])).unwrap();
        let before = scan(RunCacheAction::Inspect);
        assert_eq!((before.profiles, before.bytes, before.retained), (1, 3, 4));
        assert!(residue.exists());

        let first = scan(RunCacheAction::Clean);
        assert_eq!(
            (first.removed, first.removed_bytes, first.errors),
            (1, 3, 0)
        );
        assert!(!residue.exists());
        assert_eq!(fs::read(live.path().join("tmp/trace")).unwrap(), b"abc");
        assert_eq!(fs::read(project.join("tmp/trace")).unwrap(), b"abc");
        assert_eq!(
            fs::read(delivery.join("workspace/成品.txt")).unwrap(),
            b"delivery"
        );
        assert_eq!(fs::read(worktree.join("notes")).unwrap(), b"worktree");

        let repeated = scan(RunCacheAction::Clean);
        assert_eq!(
            (repeated.removed, repeated.profiles, repeated.errors),
            (0, 0, 0)
        );
    }
}
