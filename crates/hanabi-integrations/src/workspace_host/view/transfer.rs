//! 先确认整批目标没有被其他人修改，再替换文件。回滚时同样检查内容，不递归删除目录。
use super::*;

fn check_parents(root: &Path, path: &Path) -> Result<(), AppError> {
    let mut dir = root.to_owned();
    for part in std::iter::once(Path::new("")).chain(
        path.parent()
            .into_iter()
            .flat_map(|p| p.iter().map(Path::new)),
    ) {
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() && !linked(&meta) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && dir != root => break,
            _ => return Err(conflict(path)),
        }
    }
    Ok(())
}

fn current(root: &Path, path: &Path, cancel: &AtomicBool) -> Result<Option<Item>, AppError> {
    check_parents(root, path)?;
    let file = root.join(path);
    match fs::symlink_metadata(&file) {
        Ok(meta) if linked(&meta) => Err(conflict(path)),
        Ok(meta) if meta.is_dir() => Ok(Some(Item::Directory)),
        Ok(meta) if meta.is_file() => {
            Ok(Some(Item::File(copy_and_hash(&file, io::sink(), cancel)?)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err(conflict(path)),
    }
}

struct Change<'a> {
    path: &'a Path,
    before: Option<Item>,
    after: Option<Item>,
    backup: Option<PathBuf>,
}

impl Change<'_> {
    fn restore(&self, target: &Path) -> Result<(), AppError> {
        let path = target.join(self.path);
        let actual = current(target, self.path, &AtomicBool::new(false))?;
        if actual == self.before {
            return Ok(());
        }
        if actual != self.after {
            return Err(conflict(self.path));
        }
        let result = match (&self.backup, self.after) {
            (Some(file), _) => fs::rename(file, path),
            (None, Some(Item::Directory)) => fs::remove_dir(path),
            (None, None) => fs::create_dir(path),
            (None, Some(Item::File(_))) => fs::remove_file(path),
        };
        result.map_err(|_| conflict(self.path))
    }
}

pub(super) fn apply(
    source: &Path,
    target: &Path,
    before: &Tree,
    after: &Tree,
    cancel: &AtomicBool,
) -> Result<Vec<PathBuf>, AppError> {
    let mut changes = Vec::new();
    for path in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let old = before.get(path).copied();
        let new = after.get(path).copied();
        if old == new {
            continue;
        }
        stopped(cancel)?;
        if matches!(
            (old, new),
            (Some(Item::Directory), Some(Item::File(_)))
                | (Some(Item::File(_)), Some(Item::Directory))
        ) {
            return Err(conflict(path));
        }
        let actual = current(target, path, cancel)?;
        if actual == new {
            continue;
        }
        if actual != old {
            return Err(conflict(path));
        }
        changes.push(Change {
            path,
            before: old,
            after: new,
            backup: None,
        });
    }
    if changes.is_empty() {
        return Ok(Vec::new());
    }
    // 新目录从浅到深创建，已删除目录从深到浅检查；用户新增的子项会阻止删除。
    changes.sort_by_key(|c| match c.after {
        Some(Item::Directory) => (0, c.path.components().count()),
        None if c.before == Some(Item::Directory) => (2, usize::MAX - c.path.components().count()),
        _ => (1, 0),
    });
    let backup = tempfile::Builder::new()
        .prefix(".hanaloom-sync-")
        .tempdir_in(target)
        .map_err(|_| failed())?;
    let mut applied = 0;
    let result = (|| {
        for (index, change) in changes.iter_mut().enumerate() {
            let path = change.path;
            let dest = target.join(path);
            stopped(cancel)?;
            let pending = if let Some(Item::File(hash)) = change.after {
                check_parents(source, path)?;
                check_parents(target, path)?;
                let mut pending =
                    tempfile::NamedTempFile::new_in(dest.parent().ok_or_else(failed)?)
                        .map_err(|_| conflict(path))?;
                if copy_and_hash(&source.join(path), &mut pending, cancel)? != hash {
                    return Err(conflict(path));
                }
                Some(pending)
            } else {
                None
            };
            if current(target, path, cancel)? != change.before {
                return Err(conflict(path));
            }
            if let Some(Item::File(hash)) = change.before {
                let saved = backup.path().join(index.to_string());
                let output = File::create_new(&saved).map_err(|_| conflict(path))?;
                if copy_and_hash(&dest, output, cancel)? != hash {
                    return Err(conflict(path));
                }
                change.backup = Some(saved);
            }
            stopped(cancel)?;
            match pending {
                Some(file) if change.before.is_some() => {
                    file.persist(&dest).map_err(|_| conflict(path))?;
                }
                Some(file) => {
                    file.persist_noclobber(&dest).map_err(|_| conflict(path))?;
                }
                None if change.after == Some(Item::Directory) => {
                    fs::create_dir(&dest).map_err(|_| conflict(path))?
                }
                None if change.before == Some(Item::Directory) => {
                    fs::remove_dir(&dest).map_err(|_| conflict(path))?
                }
                None => fs::remove_file(&dest).map_err(|_| conflict(path))?,
            }
            applied += 1;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut complete = true;
        for change in changes[..applied].iter().rev() {
            complete &= change.restore(target).is_ok();
        }
        if !complete {
            let folder = backup.keep();
            return Err(AppError::new(
                "workspace_recovery",
                &format!(
                    "同步中断，部分文件随后发生变化。原版本保存在 {}。",
                    folder.display()
                ),
            ));
        }
        return Err(error);
    }
    Ok(changes
        .into_iter()
        .filter(|c| c.before != Some(Item::Directory) && c.after != Some(Item::Directory))
        .map(|c| c.path.to_path_buf())
        .collect())
}
