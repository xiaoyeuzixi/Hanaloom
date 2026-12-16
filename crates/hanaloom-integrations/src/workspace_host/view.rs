//! 没有原生工作区隔离的 CLI 共用同一实现。只有明确交接或运行结束才同步代码。
use super::failed;
use crate::chat::ChatOutput;
use hanaloom_core::{AppError, PermissionMode};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

#[cfg(test)]
mod tests;
mod transfer;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Item {
    Directory,
    File([u8; 32]),
}

type Tree = BTreeMap<PathBuf, Item>;
static PUBLISH: Mutex<()> = Mutex::new(());

struct State {
    baseline: Tree,
    published: BTreeSet<PathBuf>,
}

pub(crate) struct Workspace {
    root: PathBuf,
    work: PathBuf,
    excluded: BTreeSet<PathBuf>,
    state: Mutex<State>,
}

fn stopped(cancel: &AtomicBool) -> Result<(), AppError> {
    if cancel.load(Ordering::Acquire) {
        return Err(AppError::new("cancelled", "已停止。"));
    }
    Ok(())
}

fn conflict(path: &Path) -> AppError {
    AppError::new(
        "workspace_conflict",
        &format!(
            "「{}」在同步期间有变化或无法安全写入。已保留原项目版本。",
            path.display()
        ),
    )
}

fn linked(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn copy_and_hash(
    path: &Path,
    mut output: impl Write,
    cancel: &AtomicBool,
) -> Result<[u8; 32], AppError> {
    let error = |_| conflict(path.file_name().map(Path::new).unwrap_or(path));
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(error)?;
    let meta = input.metadata().map_err(error)?;
    if !meta.is_file() || linked(&meta) {
        return Err(conflict(path));
    }
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        stopped(cancel)?;
        let n = input.read(&mut buffer).map_err(error)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        output.write_all(&buffer[..n]).map_err(error)?;
    }
    Ok(hash.finalize().into())
}

fn shared_dir(path: &Path) -> bool {
    matches!(
        path.file_name()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some(".git" | ".svn" | ".hg" | "node_modules" | ".venv")
    ) || path.join("CACHEDIR.TAG").is_file()
}

/// 只有建副本时可以确定排除项。后续新增的链接、或用链接替换文件的情况必须中断，
/// 否则一次跳过就会被误判为删除整个目录。包含隐藏文件以及空目录。
fn scan(
    root: &Path,
    destination: Option<&Path>,
    excluded: &mut BTreeSet<PathBuf>,
    cancel: &AtomicBool,
) -> Result<Tree, AppError> {
    let mut files = Tree::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(dir) = pending.pop() {
        stopped(cancel)?;
        let source = root.join(&dir);
        let meta = fs::symlink_metadata(&source).map_err(|_| failed())?;
        if linked(&meta) || !meta.is_dir() {
            return Err(conflict(&dir));
        }
        for entry in fs::read_dir(source).map_err(|_| failed())? {
            stopped(cancel)?;
            let entry = entry.map_err(|_| failed())?;
            let relative = dir.join(entry.file_name());
            // 运行中从项目工具新建的 Git 元数据不属于成员的文件交付，也不复制到其他副本。
            if excluded.contains(&relative) {
                continue;
            }
            let meta = fs::symlink_metadata(entry.path()).map_err(|_| conflict(&relative))?;
            if entry.file_name().eq_ignore_ascii_case(".git")
                && (destination.is_none() || !meta.is_dir())
            {
                continue;
            }
            if linked(&meta) {
                if destination.is_none() {
                    return Err(conflict(&relative));
                }
                excluded.insert(relative);
                continue;
            }
            if meta.is_dir() {
                if let Some(dest) = destination {
                    if shared_dir(&entry.path()) {
                        junction::create(entry.path(), dest.join(&relative))
                            .map_err(|_| conflict(&relative))?;
                        excluded.insert(relative);
                        continue;
                    }
                    fs::create_dir(dest.join(&relative)).map_err(|_| conflict(&relative))?;
                }
                files.insert(relative.clone(), Item::Directory);
                pending.push(relative);
            } else if meta.is_file() {
                let hash = if let Some(dest) = destination {
                    let output =
                        File::create_new(dest.join(&relative)).map_err(|_| conflict(&relative))?;
                    copy_and_hash(&entry.path(), output, cancel)?
                } else {
                    copy_and_hash(&entry.path(), io::sink(), cancel)?
                };
                files.insert(relative, Item::File(hash));
            } else {
                return Err(conflict(&relative));
            }
        }
    }
    Ok(files)
}

/// 部分 CLI 会重建终端环境，Windows PowerShell 随后把模块缓存写到工作目录。
/// 只忽略副本里新出现且文件头匹配的缓存，不修改原项目的同名文件和已有目录。
fn omit_shell_cache(work: &Path, baseline: &Tree, next: &mut Tree) {
    let path = Path::new("Microsoft/Windows/PowerShell/ModuleAnalysisCache");
    if baseline.contains_key(path) || !matches!(next.get(path), Some(Item::File(_))) {
        return;
    }
    let mut magic = [0; 13];
    if OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(work.join(path))
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_err()
        || &magic != b"PSMODULECACHE"
    {
        return;
    }
    next.remove(path);
    for dir in path.ancestors().skip(1) {
        if dir.as_os_str().is_empty()
            || baseline.contains_key(dir)
            || next.keys().any(|p| p.parent() == Some(dir))
        {
            break;
        }
        next.remove(dir);
    }
}

impl Workspace {
    pub(crate) fn preview_dir(&self) -> &Path {
        &self.work
    }

    pub(crate) fn prepare(
        command: &mut Command,
        profile: &Path,
        mode: &PermissionMode,
        cancel: &AtomicBool,
    ) -> Result<Option<Self>, AppError> {
        let root = command.get_current_dir().ok_or_else(failed)?.to_owned();
        let work = profile.join("workspace");
        if mode != &PermissionMode::Workspace || root == work {
            return Ok(None);
        }
        let real = root.canonicalize().map_err(|_| failed())?;
        if real.parent().is_none()
            || work
                .canonicalize()
                .map_err(|_| failed())?
                .starts_with(&real)
        {
            return Err(AppError::new(
                "workspace_root",
                "请选择与 Hanaloom 运行缓存分开的项目目录。",
            ));
        }
        let mut excluded = BTreeSet::new();
        let baseline = scan(&root, Some(&work), &mut excluded, cancel)?;
        command.current_dir(&work);
        Ok(Some(Self {
            root,
            work,
            excluded,
            state: Mutex::new(State {
                baseline,
                published: BTreeSet::new(),
            }),
        }))
    }

    pub(crate) fn map_event(&self, mut event: ChatOutput) -> ChatOutput {
        match &mut event {
            ChatOutput::Reply(text) | ChatOutput::Preview(text) | ChatOutput::Tool(text) => {
                let from = self.work.to_string_lossy();
                let to = self.root.to_string_lossy();
                *text = text
                    .replace(from.as_ref(), to.as_ref())
                    .replace(&from.replace('\\', "/"), &to.replace('\\', "/"));
            }
            _ => {}
        }
        event
    }

    /// 发送前提交自己的修改，接收后仅更新本地仍与基线一致的文件。
    pub(crate) fn sync(&self, outgoing: bool, cancel: &AtomicBool) -> Result<(), AppError> {
        let mut state = self.state.lock().map_err(|_| failed())?;
        let (source, target) = if outgoing {
            (&self.work, &self.root)
        } else {
            (&self.root, &self.work)
        };
        let mut next = scan(source, None, &mut self.excluded.clone(), cancel)?;
        if outgoing {
            omit_shell_cache(source, &state.baseline, &mut next);
        }
        let _guard = PUBLISH.lock().map_err(|_| failed())?;
        let paths = transfer::apply(source, target, &state.baseline, &next, cancel)?;
        for path in paths {
            if outgoing {
                state.published.insert(path);
            } else {
                state.published.remove(&path);
            }
        }
        state.baseline = next;
        Ok(())
    }

    pub(crate) fn published(&self) -> Result<Vec<String>, AppError> {
        let state = self.state.lock().map_err(|_| failed())?;
        Ok(state
            .published
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect())
    }
}
