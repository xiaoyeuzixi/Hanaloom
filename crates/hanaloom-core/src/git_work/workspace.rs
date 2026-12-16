//! 会话只接受相对路径。项目根目录由宿主从持久记录解析。
use super::repository::Repo;
use crate::{AppError, Store};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use ts_rs::TS;

const PREVIEW_BYTES: usize = 96 * 1024;
const PAGE: usize = 160;
mod branches;
mod edits;
#[cfg(test)]
mod tests;
pub use branches::{ProjectGit, WorkspaceAction, ensure_project_git};
pub use edits::{EditCapture, FileEdit, TurnFile};

fn error(message: &str) -> AppError {
    AppError::new("workspace", message)
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ChangeGroup {
    Staged,
    Unstaged,
    Untracked,
    Conflict,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkspaceQuery {
    Roots,
    Directory {
        path: String,
        #[serde(default)]
        offset: u32,
    },
    File {
        path: String,
    },
    TurnChanges,
    TurnFile {
        #[serde(rename = "runId")]
        run_id: String,
        path: String,
        source: bool,
    },
    Changes {
        #[serde(default)]
        offset: u32,
    },
    Diff {
        path: String,
        group: ChangeGroup,
    },
}

#[derive(Serialize, TS)]
pub struct WorkspaceRoot {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, TS)]
pub struct WorkspaceEntry {
    pub name: String,
    pub directory: bool,
    pub linked: bool,
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceChange {
    pub path: String,
    pub previous_path: Option<String>,
    pub group: ChangeGroup,
    pub status: String,
}

#[derive(Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorkspaceResult {
    Roots {
        roots: Vec<WorkspaceRoot>,
    },
    Directory {
        entries: Vec<WorkspaceEntry>,
        more: bool,
    },
    Changes {
        git: bool,
        branch: Option<String>,
        changes: Vec<WorkspaceChange>,
        more: bool,
    },
    TurnChanges {
        files: Vec<TurnFile>,
    },
    Preview {
        text: Option<String>,
        truncated: bool,
    },
    Image {
        url: String,
    },
}

pub struct WorkspaceRead {
    project: PathBuf,
    query: WorkspaceQuery,
    roots: Vec<WorkspaceRoot>,
    saved: Option<WorkspaceResult>,
}

impl Store {
    pub fn workspace_read(
        &self,
        session: &str,
        root: Option<&str>,
        query: WorkspaceQuery,
    ) -> Result<WorkspaceRead, AppError> {
        let state = self.snapshot()?;
        if root.is_some_and(|id| id != "project") {
            return Err(error("此文件不属于当前项目。"));
        }
        let project_id = state
            .sessions
            .iter()
            .find(|s| s.id == session)
            .map(|s| s.project_id.as_str())
            .or_else(|| {
                state
                    .chat_draft
                    .as_ref()
                    .filter(|d| d.id == session)
                    .map(|d| d.project_id.as_str())
            })
            .ok_or_else(|| error("会话已切换或删除，请重新打开。"))?;
        let project = state
            .projects
            .iter()
            .chain(&state.archived_projects)
            .find(|p| p.id == project_id);
        let mut read = WorkspaceRead {
            project: PathBuf::new(),
            query,
            roots: vec![],
            saved: None,
        };
        let Some(project) = project else {
            return if project_id.is_empty() && matches!(read.query, WorkspaceQuery::Roots) {
                Ok(read)
            } else {
                Err(error("此会话没有可用的项目目录。"))
            };
        };
        read.project = PathBuf::from(&project.path);
        if matches!(
            read.query,
            WorkspaceQuery::TurnChanges | WorkspaceQuery::TurnFile { .. }
        ) {
            read.saved = Some(self.turn_result(session, project_id, &read.query)?);
            return Ok(read);
        }
        if matches!(read.query, WorkspaceQuery::Roots) {
            read.roots.push(WorkspaceRoot {
                id: "project".into(),
                name: project.name.clone(),
            });
        }
        Ok(read)
    }
}

impl WorkspaceRead {
    /// 解析会话内可见的位置，绝对路径只交给桌面端的系统文件管理器。
    pub fn location(&self, data: &Path) -> Result<PathBuf, AppError> {
        let WorkspaceQuery::File { path } = &self.query else {
            return Err(error("请选择工作区中的文件或文件夹。"));
        };
        checked(&self.root(data)?, path)
    }

    fn root(&self, _data: &Path) -> Result<PathBuf, AppError> {
        self.project
            .canonicalize()
            .map_err(|_| error("项目文件夹已移动或无法读取。"))
    }

    pub fn execute(self, data: &Path) -> Result<WorkspaceResult, AppError> {
        if matches!(self.query, WorkspaceQuery::Roots) {
            return Ok(WorkspaceResult::Roots { roots: self.roots });
        }
        if matches!(
            self.query,
            WorkspaceQuery::TurnChanges | WorkspaceQuery::TurnFile { .. }
        ) {
            return self.saved.ok_or_else(|| error("无法读取本次变更。"));
        }
        let root = self.root(data)?;
        match self.query {
            WorkspaceQuery::Directory { path, offset } => directory(&root, &path, offset),
            WorkspaceQuery::File { path } => file(&root, &path),
            WorkspaceQuery::Changes { offset } => {
                let Some(changes) = status(&root)? else {
                    return Ok(WorkspaceResult::Changes {
                        git: false,
                        branch: None,
                        changes: vec![],
                        more: false,
                    });
                };
                let (changes, more) = page(changes, offset);
                Ok(WorkspaceResult::Changes {
                    git: true,
                    branch: branches::current(&Repo(&root))?,
                    changes,
                    more,
                })
            }
            WorkspaceQuery::Diff { path, group } => diff(&root, &path, group),
            WorkspaceQuery::Roots
            | WorkspaceQuery::TurnChanges
            | WorkspaceQuery::TurnFile { .. } => unreachable!(),
        }
    }
}

fn page<T>(items: Vec<T>, offset: u32) -> (Vec<T>, bool) {
    let start = offset as usize;
    let more = items.len().saturating_sub(start) > PAGE;
    (items.into_iter().skip(start).take(PAGE).collect(), more)
}

pub(crate) fn valid_name(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    !s.is_empty()
        && !s.ends_with(['.', ' '])
        && !s.contains(['\\', '/', ':', '\0'])
        && !s.eq_ignore_ascii_case(".git")
        && !s.eq_ignore_ascii_case("git~1")
        && !matches!(
            stem.as_str(),
            "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|v| v.len() == 1 && v.as_bytes()[0].is_ascii_digit())
        })
}

pub(super) fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

pub(crate) fn checked(root: &Path, relative: &str) -> Result<PathBuf, AppError> {
    let mut path = root.to_path_buf();
    if relative.is_empty() {
        return Ok(path);
    }
    for piece in relative.split('/') {
        if !valid_name(piece) {
            return Err(error("请选择工作树内的普通相对路径。"));
        }
        path.push(piece);
        let meta = fs::symlink_metadata(&path).map_err(|_| error("文件已移动或不可访问。"))?;
        if linked(&meta) {
            return Err(error("链接目标不在文件预览范围内。"));
        }
    }
    let actual = path
        .canonicalize()
        .map_err(|_| error("无法读取所选路径。"))?;
    if !actual.starts_with(root) {
        return Err(error("路径超出当前工作树。"));
    }
    Ok(actual)
}

fn directory(root: &Path, path: &str, offset: u32) -> Result<WorkspaceResult, AppError> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(checked(root, path)?).map_err(|_| error("无法打开此目录。"))?
    {
        let entry = entry.map_err(|_| error("目录内容已变动，请刷新。"))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !valid_name(&name) {
            continue;
        }
        let meta =
            fs::symlink_metadata(entry.path()).map_err(|_| error("目录内容已变动，请刷新。"))?;
        entries.push(WorkspaceEntry {
            name,
            directory: meta.is_dir(),
            linked: linked(&meta),
        });
    }
    entries.sort_by_cached_key(|e| (!e.directory, e.name.to_lowercase(), e.name.clone()));
    let (entries, more) = page(entries, offset);
    Ok(WorkspaceResult::Directory { entries, more })
}

fn preview(mut bytes: Vec<u8>, truncated: bool) -> WorkspaceResult {
    bytes.truncate(PREVIEW_BYTES);
    if truncated
        && let Err(e) = std::str::from_utf8(&bytes)
        && e.error_len().is_none()
    {
        bytes.truncate(e.valid_up_to());
    }
    let text = if bytes.contains(&0) {
        None
    } else {
        String::from_utf8(bytes).ok()
    };
    WorkspaceResult::Preview {
        text: text.map(|s| s.trim_start_matches('\u{feff}').to_owned()),
        truncated,
    }
}

fn file(root: &Path, path: &str) -> Result<WorkspaceResult, AppError> {
    let target = checked(root, path)?;
    if !target.is_file() {
        return Err(error("请选择普通文件。"));
    }
    let mut bytes = vec![];
    let failed = |_| error("无法读取此文件。");
    let mut input = fs::File::open(&target).map_err(failed)?;
    input
        .by_ref()
        .take(PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    let name = target.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if let Ok(mime) = crate::chat::images::image_mime(name, &bytes) {
        let available = crate::chat::IMAGE_BYTES + 1 - bytes.len();
        input
            .take(available as u64)
            .read_to_end(&mut bytes)
            .map_err(failed)?;
        if bytes.len() > crate::chat::IMAGE_BYTES {
            return Err(error("图片超过 8 MiB，请在文件夹中打开原图。"));
        }
        return Ok(WorkspaceResult::Image {
            url: format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
        });
    }
    let truncated = bytes.len() > PREVIEW_BYTES;
    Ok(preview(bytes, truncated))
}

pub(super) fn status(root: &Path) -> Result<Option<Vec<WorkspaceChange>>, AppError> {
    let repo = Repo(root);
    let prefix = repo.run(&["rev-parse", "--show-prefix"])?;
    if !prefix.status.success() {
        if String::from_utf8_lossy(&prefix.stderr).contains("not a git repository") {
            return Ok(None);
        }
        return Err(error("无法访问 Git 仓库，请检查项目权限。"));
    }
    let prefix = std::str::from_utf8(&prefix.stdout)
        .map_err(|_| error("Git 目录名无法解码。"))?
        .trim_end_matches(['\r', '\n']);
    let (bytes, overflow) = repo.read_limited(
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--find-renames",
            "--",
            ".",
        ],
        8 * 1024 * 1024,
    )?;
    if overflow {
        return Err(error("当前变更列表过大，请选择更小的项目目录。"));
    }
    let records = std::str::from_utf8(&bytes).map_err(|_| error("Git 文件名无法解码。"))?;
    let mut records = records.split_terminator('\0');
    let mut changes = vec![];
    while let Some(record) = records.next() {
        let code = record
            .get(..2)
            .ok_or_else(|| error("无法识别 Git 状态。"))?;
        let name = record.get(3..).ok_or_else(|| error("Git 状态缺少路径。"))?;
        let source = if code.contains(['R', 'C']) {
            records.next().and_then(|s| s.strip_prefix(prefix))
        } else {
            None
        };
        let Some(path) = name.strip_prefix(prefix) else {
            continue;
        };
        let mut add = |group, status: &str| {
            changes.push(WorkspaceChange {
                path: path.into(),
                previous_path: source.map(str::to_owned),
                group,
                status: status.into(),
            })
        };
        match code {
            "??" => add(ChangeGroup::Untracked, "?"),
            "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU" => add(ChangeGroup::Conflict, code),
            _ => {
                if &code[..1] != " " {
                    add(ChangeGroup::Staged, &code[..1]);
                }
                if &code[1..] != " " {
                    add(ChangeGroup::Unstaged, &code[1..]);
                }
            }
        }
    }
    Ok(Some(changes))
}

fn diff(root: &Path, path: &str, group: ChangeGroup) -> Result<WorkspaceResult, AppError> {
    let change = status(root)?
        .unwrap_or_default()
        .into_iter()
        .find(|c| c.path == path && c.group == group)
        .ok_or_else(|| error("这项变更已更新，请重新选择。"))?;
    if group == ChangeGroup::Untracked {
        return file(root, path);
    }
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--relative",
        "--find-renames",
    ];
    if group == ChangeGroup::Staged {
        args.push("--cached");
    }
    args.extend(["--", path]);
    if let Some(previous) = change.previous_path.as_deref() {
        args.push(previous);
    }
    let (bytes, truncated) = Repo(root).read_limited(&args, PREVIEW_BYTES)?;
    Ok(preview(bytes, truncated))
}
