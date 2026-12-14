use super::invalid;
use hanaloom_core::{
    AppError, EXTENSION_BYTES_LIMIT, EXTENSION_FILE_COUNT, EXTENSION_FILE_LIMIT, ExtensionFile,
    extension_path_valid, validate_extension_files,
};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

pub(super) const MANIFEST_LIMIT: usize = 256 * 1024;

fn read_part(reader: impl Read, limit: usize, overflow: &str) -> Result<Vec<u8>, AppError> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("无法读取包内文件。"))?;
    if bytes.len() > limit {
        return Err(invalid(overflow));
    }
    Ok(bytes)
}

pub(super) fn manifest(reader: impl Read) -> Result<String, AppError> {
    String::from_utf8(read_part(reader, MANIFEST_LIMIT, "清单超过 256 KiB。")?)
        .map_err(|_| invalid("扩展清单需要使用 UTF-8。"))
}

pub(super) fn regular(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    metadata.is_dir() || metadata.is_file()
}

fn skipped(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        ".git" | ".ds_store" | "__macosx" | "node_modules" | "__pycache__" | ".env"
    ) || name.starts_with(".env.")
}

#[derive(Default)]
struct Files {
    files: Vec<ExtensionFile>,
    bytes: usize,
}

impl Files {
    fn push(&mut self, path: &str, reader: impl Read) -> Result<(), AppError> {
        if !extension_path_valid(path) || self.files.len() >= EXTENSION_FILE_COUNT {
            return Err(invalid("包内文件路径无效或文件数量超过 512。"));
        }
        let bytes = read_part(
            reader,
            EXTENSION_FILE_LIMIT.min(EXTENSION_BYTES_LIMIT - self.bytes),
            "包内文件超过单文件 8 MiB 或全包 32 MiB 的上限。",
        )?;
        self.bytes += bytes.len();
        self.files.push(ExtensionFile {
            path: path.into(),
            bytes,
        });
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<ExtensionFile>, AppError> {
        validate_extension_files(&self.files)?;
        self.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok(self.files)
    }
}

pub(super) fn from_directory(manifest: &Path) -> Result<Vec<ExtensionFile>, AppError> {
    let error = || invalid("无法读取所选扩展目录。");
    let root = manifest
        .parent()
        .ok_or_else(error)?
        .canonicalize()
        .map_err(|_| error())?;
    let manifest = root.join(manifest.file_name().ok_or_else(error)?);
    let mut folders = vec![root.clone()];
    let mut files = Files::default();
    let mut visited = 0_u32;
    while let Some(folder) = folders.pop() {
        for child in fs::read_dir(folder).map_err(|_| error())? {
            let child = child.map_err(|_| error())?;
            let path = child.path();
            visited += 1;
            if visited > 4096 {
                return Err(invalid("包内目录过大，请选择扩展所在的文件夹。"));
            }
            if path == manifest || child.file_name().to_str().is_some_and(skipped) {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).map_err(|_| error())?;
            if !regular(&metadata) {
                return Err(invalid("扩展包中存在符号链接或特殊文件。"));
            }
            let canonical = path.canonicalize().map_err(|_| error())?;
            if !canonical.starts_with(&root) {
                return Err(invalid("扩展文件必须位于所选目录内。"));
            }
            let relative = path
                .strip_prefix(&root)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(error)?
                .replace('\\', "/");
            if !extension_path_valid(&relative) {
                return Err(invalid("扩展包中存在 Windows 无法使用的文件路径。"));
            }
            if metadata.is_dir() {
                folders.push(path);
            } else {
                files.push(&relative, fs::File::open(canonical).map_err(|_| error())?)?;
            }
        }
    }
    files.finish()
}

pub(super) fn from_archive(path: &Path) -> Result<(String, Vec<ExtensionFile>), AppError> {
    let failed = || invalid("压缩包无效，请选择 ZIP 或 .skill 文件。");
    let file = fs::File::open(path).map_err(|_| failed())?;
    if file.metadata().map_err(|_| failed())?.len() > 128 * 1024 * 1024 {
        return Err(invalid("压缩包超过 128 MiB。"));
    }
    let mut archive = zip::ZipArchive::new(file).map_err(|_| failed())?;
    if archive.len() > 4096 {
        return Err(invalid("压缩包包含超过 4096 个条目。"));
    }
    let mut source = None;
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(|_| failed())?;
        let name = entry.name().map_err(|_| failed())?;
        let name = name.trim_end_matches('/');
        if name.split('/').any(skipped) {
            continue;
        }
        if !extension_path_valid(name)
            || entry
                .unix_mode()
                .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o040000 | 0o100000))
        {
            return Err(invalid("压缩包中存在无效路径、符号链接或特殊文件。"));
        }
        if entry.is_dir() {
            continue;
        }
        let (folder, filename) = name.rsplit_once('/').unwrap_or(("", name));
        if filename.eq_ignore_ascii_case("SKILL.md") {
            if source.replace((index, folder.to_owned())).is_some() {
                return Err(invalid("压缩包包含多个技能，请选择其中一个文件夹。"));
            }
        } else {
            entries.push((index, name.to_owned()));
        }
    }
    let (index, folder) = source.ok_or_else(|| invalid("压缩包内没有 SKILL.md。"))?;
    let text = manifest(archive.by_index(index).map_err(|_| failed())?)?;
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut files = Files::default();
    for (index, name) in entries {
        if let Some(relative) = name.strip_prefix(&prefix) {
            files.push(relative, archive.by_index(index).map_err(|_| failed())?)?;
        }
    }
    Ok((text, files.finish()?))
}

/// 文件只能写入宿主新建的临时目录，路径复验覆盖持久化记录受损的情况。
pub(super) fn materialize(root: &Path, files: &[ExtensionFile]) -> Result<(), AppError> {
    validate_extension_files(files)?;
    let failed = || {
        AppError::new(
            "extension_files",
            "无法准备扩展文件，请检查文件名和磁盘空间。",
        )
    };
    for file in files {
        let target = root.join(&file.path);
        fs::create_dir_all(target.parent().ok_or_else(failed)?).map_err(|_| failed())?;
        // 独占创建，避免不同路径在 Windows 上指向同一个文件名时覆盖已有内容。
        fs::File::create_new(target)
            .and_then(|mut output| output.write_all(&file.bytes))
            .map_err(|_| failed())?;
    }
    Ok(())
}
