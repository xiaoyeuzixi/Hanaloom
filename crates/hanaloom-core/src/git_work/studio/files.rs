//! 只从已关联项目读取普通文件。版本清单使用相对路径和内容摘要，复制时再次校验。
use super::{AppError, Store, StudioChange, StudioFile, StudioHunk, StudioPick, conflict, invalid};
use crate::git_work::{
    repository::Repo,
    workspace::{checked, linked, valid_name},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use sha2::{Digest, Sha256};
use similar::{DiffTag, TextDiff};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(super) type Manifest = BTreeMap<String, String>;
const PREVIEW_BYTES: u64 = 3 * 1024 * 1024;

pub(super) struct Tree {
    pub root: Option<PathBuf>,
    pub files: Manifest,
}

fn io(_: std::io::Error) -> AppError {
    AppError::new(
        "studio_io",
        "无法读写版本文件，请检查目录、权限和可用空间。",
    )
}

pub(super) fn allowed(path: &str) -> bool {
    path.split('/').all(|part| {
        let name = part.to_ascii_lowercase();
        valid_name(part)
            && !matches!(
                name.as_str(),
                ".git"
                    | "node_modules"
                    | ".venv"
                    | ".local"
                    | "__pycache__"
                    | ".cache"
                    | "target"
                    | ".env"
                    | ".npmrc"
                    | ".netrc"
                    | ".ssh"
                    | ".aws"
                    | ".credentials"
            )
            && (!name.starts_with(".env.") || name == ".env.example")
            && !name.ends_with(".pem")
            && !name.ends_with(".key")
    })
}

fn enumerate(root: &Path, only: Option<&str>) -> Result<BTreeSet<String>, AppError> {
    let mut out = BTreeSet::new();
    if only.is_some_and(|p| !allowed(p)) {
        return Err(invalid());
    }
    if root.join(".git").exists() {
        let mut args = vec![
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ];
        if let Some(path) = only {
            args.extend(["--", path]);
        }
        let bytes = Repo(root).require(&args, "无法读取项目的 Git 文件清单。")?;
        for name in bytes.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let path = std::str::from_utf8(name).map_err(|_| invalid())?;
            if only.is_none_or(|name| name == path)
                && allowed(path)
                && root.join(path).try_exists().map_err(io)?
            {
                if linked(&fs::symlink_metadata(root.join(path)).map_err(io)?) {
                    continue;
                }
                let file = checked(root, path)?;
                if file.is_file() {
                    out.insert(path.to_owned());
                }
            }
        }
        return Ok(out);
    }
    if let Some(path) = only {
        if root.join(path).try_exists().map_err(io)? && checked(root, path)?.is_file() {
            out.insert(path.to_owned());
        }
        return Ok(out);
    }
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).map_err(io)? {
            let file = entry.map_err(io)?.path();
            let key = file
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(invalid)?
                .replace('\\', "/");
            if !allowed(&key) {
                continue;
            }
            let meta = fs::symlink_metadata(&file).map_err(io)?;
            if linked(&meta) {
                continue;
            }
            if meta.is_dir() {
                pending.push(checked(root, &key)?);
            } else if meta.is_file() {
                out.insert(key);
            }
        }
    }
    Ok(out)
}

pub(super) fn digest(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

pub(super) fn checked_bytes(root: &Path, name: &str, hash: &str) -> Result<Vec<u8>, AppError> {
    let bytes = fs::read(checked(root, name)?).map_err(io)?;
    if digest(&bytes) != hash {
        return Err(conflict());
    }
    Ok(bytes)
}

impl Tree {
    pub fn live(path: &str) -> Result<Self, AppError> {
        Self::read(path, None)
    }

    pub fn read(path: &str, only: Option<&str>) -> Result<Self, AppError> {
        let root = fs::canonicalize(path).map_err(io)?;
        let mut files = Manifest::new();
        let mut buf = [0u8; 65536];
        for path in enumerate(&root, only)? {
            let mut file = fs::File::open(checked(&root, &path)?).map_err(io)?;
            if only.is_some() && file.metadata().map_err(io)?.len() > PREVIEW_BYTES {
                continue;
            }
            let mut hash = Sha256::new();
            loop {
                let len = file.read(&mut buf).map_err(io)?;
                if len == 0 {
                    break;
                }
                hash.update(&buf[..len]);
            }
            files.insert(path, URL_SAFE_NO_PAD.encode(hash.finalize()));
        }
        Ok(Self {
            root: Some(root),
            files,
        })
    }

    pub fn preview(&self, store: &Store, name: &str) -> Result<Option<Vec<u8>>, AppError> {
        if self.root.is_none()
            && let Some(hash) = self.files.get(name)
        {
            let length: i64 = store.connection.query_row(
                "SELECT length(data) FROM studio_blobs WHERE hash=?1",
                [hash],
                |r| r.get(0),
            )?;
            if length > PREVIEW_BYTES as i64 {
                return Ok(None);
            }
        }
        self.bytes(store, name)
    }

    pub fn stamp(&self) -> String {
        let mut hash = Sha256::new();
        for (name, value) in &self.files {
            hash.update(name);
            hash.update([0]);
            hash.update(value);
        }
        URL_SAFE_NO_PAD.encode(hash.finalize())
    }

    pub fn bytes(&self, store: &Store, name: &str) -> Result<Option<Vec<u8>>, AppError> {
        let Some(hash) = self.files.get(name) else {
            return Ok(None);
        };
        if let Some(root) = &self.root {
            return checked_bytes(root, name, hash).map(Some);
        }
        let data: Vec<u8> = store.connection.query_row(
            "SELECT data FROM studio_blobs WHERE hash=?1",
            [hash],
            |row| row.get(0),
        )?;
        if digest(&data) != *hash {
            return Err(conflict());
        }
        Ok(Some(data))
    }

    pub fn copy_to(
        &self,
        store: &Store,
        root: &Path,
        replacements: &BTreeMap<String, Option<Vec<u8>>>,
    ) -> Result<(), AppError> {
        let paths: BTreeSet<_> = self.files.keys().chain(replacements.keys()).collect();
        for path in paths {
            if !allowed(path) {
                return Err(invalid());
            }
            let original;
            let bytes = if let Some(item) = replacements.get(path) {
                item
            } else {
                original = self.bytes(store, path)?;
                &original
            };
            if let Some(bytes) = bytes {
                let mut dir = root.to_owned();
                let mut parts = path.split('/').peekable();
                while let Some(name) = parts.next() {
                    if parts.peek().is_none() {
                        fs::File::create_new(dir.join(name))
                            .map_err(io)?
                            .write_all(bytes)
                            .map_err(io)?;
                    } else {
                        dir.push(name);
                        if !dir.exists() {
                            fs::create_dir(&dir).map_err(io)?;
                        }
                        if linked(&fs::symlink_metadata(&dir).map_err(io)?)
                            || dir.canonicalize().map_err(io)? != dir
                        {
                            return Err(invalid());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn compare(&self, other: &Tree) -> Vec<StudioChange> {
        let paths: BTreeSet<_> = self.files.keys().chain(other.files.keys()).collect();
        paths
            .into_iter()
            .filter_map(|path| {
                let before = self.files.get(path);
                let after = other.files.get(path);
                (before != after).then(|| StudioChange {
                    path: path.to_owned(),
                    before: before.cloned(),
                    after: after.cloned(),
                })
            })
            .collect()
    }
}

fn text(bytes: Option<&[u8]>) -> Option<&str> {
    let bytes = bytes?;
    (bytes.len() <= 512 * 1024 && !bytes.contains(&0))
        .then(|| std::str::from_utf8(bytes).ok())
        .flatten()
}

fn image(bytes: Option<&[u8]>) -> Option<String> {
    let data = bytes.filter(|b| b.len() as u64 <= PREVIEW_BYTES)?;
    let mime = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if data.starts_with(b"\xff\xd8\xff") {
        "jpeg"
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        "webp"
    } else {
        return None;
    };
    Some(format!(
        "data:image/{mime};base64,{}",
        STANDARD.encode(data)
    ))
}

fn hunks(left: &str, right: &str) -> Vec<StudioHunk> {
    let diff = TextDiff::configure()
        .timeout(std::time::Duration::from_millis(350))
        .diff_lines(left, right);
    diff.ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .map(|op| {
            let old = op.old_range();
            StudioHunk {
                start: old.start as u32,
                end: old.end as u32,
                before: diff.old_slices()[old].concat(),
                after: diff.new_slices()[op.new_range()].concat(),
            }
        })
        .collect()
}

pub(super) fn inspect(left: Option<&[u8]>, right: Option<&[u8]>) -> StudioFile {
    let before = text(left);
    let after = text(right);
    StudioFile {
        hunks: before
            .zip(after)
            .map_or_else(Vec::new, |(l, r)| hunks(l, r)),
        before: before.map(str::to_owned),
        after: after.map(str::to_owned),
        left_image: image(left),
        right_image: image(right),
    }
}

pub(super) fn combine(
    store: &Store,
    base: &Tree,
    sources: &BTreeMap<String, Tree>,
    picks: &[StudioPick],
) -> Result<BTreeMap<String, Option<Vec<u8>>>, AppError> {
    let mut changes = BTreeMap::new();
    let mut edits: BTreeMap<&str, Vec<StudioHunk>> = BTreeMap::new();
    for pick in picks {
        let source = sources.get(&pick.source).ok_or_else(invalid)?;
        let path = pick.path.as_str();
        if !allowed(path)
            || base.files.get(path) != pick.before.as_ref()
            || source.files.get(path) != pick.after.as_ref()
            || pick.before == pick.after
        {
            return Err(conflict());
        }
        if changes.contains_key(path) {
            return Err(overlap());
        }
        let right = source.bytes(store, path)?;
        if pick.hunks.is_empty() {
            if edits.contains_key(path) {
                return Err(overlap());
            }
            changes.insert(path.to_owned(), right);
        } else {
            let left = base.bytes(store, path)?;
            let all = inspect(left.as_deref(), right.as_deref()).hunks;
            for selected in &pick.hunks {
                if !all.contains(selected) {
                    return Err(conflict());
                }
                edits.entry(path).or_default().push(selected.clone());
            }
        }
    }
    for (path, mut blocks) in edits {
        let bytes = base.bytes(store, path)?;
        let original = text(bytes.as_deref()).ok_or_else(invalid)?;
        let mut lines: Vec<_> = original.split_inclusive('\n').collect();
        blocks.sort_by_key(|b| (b.start, b.end));
        for pair in blocks.windows(2) {
            if pair[0].end > pair[1].start || pair[0].start == pair[1].start {
                return Err(overlap());
            }
        }
        for block in blocks.iter().rev() {
            lines.splice(
                block.start as usize..block.end as usize,
                [block.after.as_str()],
            );
        }
        changes.insert(path.to_owned(), Some(lines.concat().into_bytes()));
    }
    Ok(changes)
}

fn overlap() -> AppError {
    AppError::new(
        "studio_overlap",
        "同一位置选中了不同版本，请保留其中一个改动。",
    )
}
