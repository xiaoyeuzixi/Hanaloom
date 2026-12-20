use super::{
    Repo, WorkspaceQuery, WorkspaceResult, checked, error, linked, preview, status, valid_name,
};
use crate::{AppError, Store, storage::storage_error};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use similar::{ChangeTag, TextDiff};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use ts_rs::TS;

const FILE_LIMIT: usize = 512 * 1024;
const MEMORY_LIMIT: usize = 16 * 1024 * 1024;

#[cfg(test)]
mod tests;

#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnFile {
    pub run_id: String,
    pub path: String,
    pub member: String,
    pub added: u32,
    pub removed: u32,
    pub undone: bool,
    pub created: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_run: Option<String>,
    pub image: bool,
}
pub struct FileEdit {
    path: String,
    before: Option<String>,
    after: Option<String>,
    added: u32,
    removed: u32,
}

impl FileEdit {
    // 新图片只登记入口，不向文本差异表写二进制内容，也不提供文本撤销。
    fn new_image(root: &Path, path: &str) -> bool {
        path.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif"
            )
        }) && checked(root, path).is_ok_and(|file| file.is_file())
    }
}

/// 只核对本次 CLI 成功编辑过的路径，避免把用户或其他 Agent 的改动算进来。
pub struct EditCapture {
    root: PathBuf,
    workspace_ref: String,
    blobs: HashMap<String, String>,
    dirty: HashMap<String, Result<Option<String>, ()>>,
    unobserved: HashSet<String>,
    git: bool,
}

fn workspace_ref(root: &Path) -> Result<String, AppError> {
    let repo = Repo(root);
    let result = repo.run(&["symbolic-ref", "--quiet", "HEAD"])?;
    match result.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&result.stdout)
            .trim_end()
            .to_owned()),
        Some(1) => repo.head(),
        _ if String::from_utf8_lossy(&result.stderr).contains("not a git repository") => {
            Ok("plain".into())
        }
        _ => Err(error("无法核对项目当前的 Git 分支。")),
    }
}

fn plain_text(bytes: Vec<u8>) -> Result<String, ()> {
    if bytes.len() > FILE_LIMIT || bytes.contains(&0) {
        return Err(());
    }
    String::from_utf8(bytes).map_err(|_| ())
}
fn read(root: &Path, path: &str) -> Result<Option<String>, ()> {
    if !path.split('/').all(valid_name) {
        return Err(());
    }
    let mut target = root.to_owned();
    for part in path.split('/') {
        target.push(part);
        match fs::symlink_metadata(&target) {
            Ok(m) if linked(&m) => return Err(()),
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(()),
        }
    }
    let mut bytes = Vec::new();
    fs::File::open(target)
        .map_err(|_| ())?
        .take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    plain_text(bytes).map(Some)
}

fn path_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

fn ignored_paths(repo: &Repo<'_>) -> Result<HashSet<String>, AppError> {
    let (bytes, truncated) = repo.read_limited(
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "--",
            ".",
        ],
        8 * 1024 * 1024,
    )?;
    if truncated {
        return Err(error("忽略路径列表过大，无法确认本轮文件边界。"));
    }
    let list = std::str::from_utf8(&bytes).map_err(|_| error("Git 文件名无法解码。"))?;
    Ok(list
        .split_terminator('\0')
        .map(|s| path_key(s.trim_end_matches('/')))
        .collect())
}

fn unobserved_path(unobserved: &HashSet<String>, path: &str) -> bool {
    let key = path_key(path);
    Path::new(&key)
        .ancestors()
        .filter_map(Path::to_str)
        .any(|p| unobserved.contains(p))
}

/// 索引中的干净文件按对象 ID 延迟读取。工作树行尾有转换时，必须记录实际字节。
fn indexed_files(
    repo: &Repo<'_>,
    names: &mut BTreeSet<String>,
    unobserved: &mut HashSet<String>,
) -> Result<HashMap<String, String>, AppError> {
    let (bytes, truncated) = repo.read_limited(
        &["ls-files", "-z", "-v", "--stage", "--eol", "--", "."],
        16 * 1024 * 1024,
    )?;
    let invalid = || error("无法确认工作树文件的基线。");
    if truncated {
        return Err(invalid());
    }
    let mut blobs = HashMap::new();
    for entry in std::str::from_utf8(&bytes)
        .map_err(|_| invalid())?
        .split_terminator('\0')
    {
        let mut fields = entry.splitn(3, '\t');
        let mut index = fields.next().ok_or_else(invalid)?.split_ascii_whitespace();
        let mut endings = fields.next().ok_or_else(invalid)?.split_ascii_whitespace();
        let path = fields.next().ok_or_else(invalid)?;
        let flag = index.next().ok_or_else(invalid)?;
        let mode = index.next().ok_or_else(invalid)?;
        let blob = index.next().ok_or_else(invalid)?;
        if !matches!(mode, "100644" | "100755") {
            unobserved.insert(path_key(path));
            continue;
        }
        let stored = endings.next().and_then(|s| s.strip_prefix("i/"));
        let working = endings.next().and_then(|s| s.strip_prefix("w/"));
        if flag != "H" || stored != working || stored == Some("mixed") {
            names.insert(path.to_owned());
        } else {
            blobs.insert(path_key(path), blob.to_owned());
        }
    }
    Ok(blobs)
}

fn plain_files(root: &Path, unobserved: &mut HashSet<String>) -> Result<Vec<String>, AppError> {
    let mut pending = vec![root.to_owned()];
    let mut files = vec![];
    let mut visited = 0;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).map_err(|_| error("无法记录普通目录基线。"))? {
            let entry = entry.map_err(|_| error("项目内容正在变化。"))?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !valid_name(&name) {
                continue;
            }
            visited += 1;
            if visited > 20_000 {
                return Err(error("普通目录过大，使用 Git 可以只读取已改内容。"));
            }
            let path = entry.path();
            let m = fs::symlink_metadata(&path).map_err(|_| error("项目内容正在变化。"))?;
            let relative = path
                .strip_prefix(root)
                .map_err(|_| error("文件已移出执行目录。"))?
                .to_string_lossy()
                .replace('\\', "/");
            if linked(&m)
                || (m.is_dir()
                    && matches!(
                        name.to_ascii_lowercase().as_str(),
                        "target" | "node_modules" | ".local" | ".venv" | "dist"
                    ))
            {
                unobserved.insert(path_key(&relative));
                continue;
            }
            if m.is_dir() {
                pending.push(path);
            } else if m.is_file() {
                files.push(relative);
            } else {
                unobserved.insert(path_key(&relative));
            }
        }
    }
    Ok(files)
}
impl EditCapture {
    pub fn start(root: &Path) -> Result<Self, AppError> {
        let root = root
            .canonicalize()
            .map_err(|_| error("无法定位执行目录。"))?;
        let repo = Repo(&root);
        let workspace_ref = workspace_ref(&root)?;
        let changes = if workspace_ref == "plain" || repo.ignores_root()? {
            None
        } else {
            status(&root)?
        };
        let git = changes.is_some();
        let mut unobserved = HashSet::new();
        let (blobs, names) = if let Some(changes) = changes {
            unobserved = ignored_paths(&repo)?;
            let mut names = changes
                .into_iter()
                .flat_map(|c| [Some(c.path), c.previous_path])
                .flatten()
                .collect::<BTreeSet<_>>();
            let blobs = indexed_files(&repo, &mut names, &mut unobserved)?;
            (blobs, names)
        } else {
            (
                HashMap::new(),
                plain_files(&root, &mut unobserved)?.into_iter().collect(),
            )
        };
        let mut dirty = HashMap::new();
        let mut size = 0;
        for name in names {
            // Git 对嵌套仓库只报告一个目录；内部文件的原文没有进入本轮基线。
            if root.join(&name).is_dir() {
                unobserved.insert(path_key(name.trim_end_matches('/')));
                continue;
            }
            let value = if size >= MEMORY_LIMIT {
                Err(())
            } else {
                read(&root, &name)
            };
            if let Ok(Some(body)) = &value {
                size += body.len();
            }
            dirty.insert(path_key(&name), value);
        }
        Ok(Self {
            root,
            workspace_ref,
            blobs,
            dirty,
            unobserved,
            git,
        })
    }

    fn baseline(&self, path: &str) -> Result<Option<String>, ()> {
        if let Some(stored) = self.dirty.get(&path_key(path)) {
            return stored.clone();
        }
        let Some(blob) = self.blobs.get(&path_key(path)) else {
            return Ok(None);
        };
        let repo = Repo(&self.root);
        let (bytes, truncated) = repo
            .read_limited(&["cat-file", "blob", blob], FILE_LIMIT)
            .map_err(|_| ())?;
        if truncated {
            return Err(());
        }
        plain_text(bytes).map(Some)
    }

    fn relative(&self, name: &str) -> Option<String> {
        let path = Path::new(name);
        let rel = if path.is_absolute() {
            let parent = path.parent()?.canonicalize().ok()?;
            parent
                .strip_prefix(&self.root)
                .ok()?
                .join(path.file_name()?)
        } else {
            path.to_owned()
        };
        let path = rel.to_str()?.replace('\\', "/");
        let path = path.strip_prefix("./").unwrap_or(&path);
        path.split('/').all(valid_name).then(|| path.to_owned())
    }
    pub fn finish(&mut self, reported: &BTreeSet<String>) -> Result<Vec<FileEdit>, AppError> {
        let paths: BTreeSet<_> = reported.iter().filter_map(|p| self.relative(p)).collect();
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let current = workspace_ref(&self.root)?;
        if self.workspace_ref != current {
            // 成员在本轮初次建库时，保留开工前的文件原文。已有分支切换仍须拒绝归属。
            if self.workspace_ref != "plain"
                || !current.starts_with("refs/heads/")
                || !self.root.join(".git").is_dir()
                || Repo(&self.root).revision("HEAD^{commit}")?.is_some()
            {
                return Err(error("运行期间工作区切换了分支，无法确认文件归属。"));
            }
            self.workspace_ref = current;
            self.git = true;
        }
        let mut unobserved = self.unobserved.clone();
        if self.git {
            unobserved.extend(ignored_paths(&Repo(&self.root))?);
        }
        let mut edits = Vec::new();
        for path in paths {
            // 未扫描目录中的旧文件即使有编辑回执，也不能据此认定为本轮新建。
            if unobserved_path(&unobserved, &path) {
                continue;
            }
            let Ok(before) = self.baseline(&path) else {
                continue;
            };
            if before.is_none() && FileEdit::new_image(&self.root, &path) {
                edits.push(FileEdit {
                    path,
                    before,
                    after: None,
                    added: 0,
                    removed: 0,
                });
                continue;
            }
            let Ok(after) = read(&self.root, &path) else {
                continue;
            };
            if before == after {
                continue;
            }
            let (added, removed) = line_counts(before.as_deref(), after.as_deref());
            edits.push(FileEdit {
                path,
                before,
                after,
                added,
                removed,
            });
        }
        Ok(edits)
    }
}

fn line_diff<'a>(before: Option<&'a str>, after: Option<&'a str>) -> TextDiff<'a, 'a, 'a, str> {
    TextDiff::configure()
        .timeout(Duration::from_millis(180))
        .diff_lines(before.unwrap_or(""), after.unwrap_or(""))
}

fn line_counts(before: Option<&str>, after: Option<&str>) -> (u32, u32) {
    let mut counts = (0, 0);
    for change in line_diff(before, after).iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => counts.0 += 1,
            ChangeTag::Delete => counts.1 += 1,
            ChangeTag::Equal => (),
        }
    }
    counts
}

impl Store {
    pub fn record_file_edits(
        &mut self,
        run: &str,
        capture: &EditCapture,
        edits: &[FileEdit],
    ) -> Result<(), AppError> {
        if edits.is_empty() {
            return Ok(());
        }
        let tx = self.connection.transaction()?;
        for e in edits {
            if e.before.is_none() && e.after.is_none() {
                tx.execute(
                    "INSERT OR IGNORE INTO project_images(run_id,path) SELECT id,?2 FROM chat_runs WHERE id=?1",
                    params![run, e.path],
                )?;
                continue;
            }
            let inserted = tx.execute("INSERT OR IGNORE INTO chat_file_edits(run_id,path,before_text,after_text,added,removed,workspace_ref) SELECT ?1,?2,?3,?4,?5,?6,?7 WHERE EXISTS(SELECT 1 FROM chat_runs WHERE id=?1)", params![run,e.path,e.before,e.after,e.added,e.removed,capture.workspace_ref])?;
            if inserted != 0 {
                continue;
            }
            // 仅在唤醒前后的内容首尾吻合时合并，避免将中途队友改写的内容纳入本次撤销。
            let previous: Option<Option<String>> = tx
                .query_row(
                    "SELECT before_text FROM chat_file_edits e JOIN chat_runs r ON r.id=e.run_id
                 WHERE run_id=?1 AND path=?2 AND after_text IS ?3 AND workspace_ref=?4
                 AND undone=0 AND (r.payload->>'$.wakeCount'>0 OR r.payload->>'$.wakeAfter' IS NOT NULL)",
                    params![run, e.path, e.before, capture.workspace_ref],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(before) = previous {
                if before == e.after {
                    tx.execute(
                        "DELETE FROM chat_file_edits WHERE run_id=?1 AND path=?2",
                        params![run, e.path],
                    )?;
                } else {
                    let (added, removed) = line_counts(before.as_deref(), e.after.as_deref());
                    tx.execute("UPDATE chat_file_edits SET after_text=?3,added=?4,removed=?5 WHERE run_id=?1 AND path=?2",
                        params![run,e.path,e.after,added,removed])?;
                }
            }
        }
        tx.commit().map_err(storage_error)
    }
    fn edit_run(
        &self,
        session: &str,
        project: &str,
        run: &str,
    ) -> Result<crate::ChatRun, AppError> {
        let r = self
            .chat_run(run)?
            .ok_or_else(|| error("没有找到本次运行。"))?;
        if self.root_session(&r.session_id)? != self.root_session(session)?
            || r.project_id != project
        {
            return Err(error("此项变更不属于当前会话项目。"));
        }
        Ok(r)
    }
    pub(super) fn turn_result(
        &self,
        session: &str,
        project: &str,
        query: &WorkspaceQuery,
    ) -> Result<WorkspaceResult, AppError> {
        if let WorkspaceQuery::TurnFile {
            run_id,
            path,
            source,
        } = query
        {
            self.edit_run(session, project, run_id)?;
            let (before, after, _) = self.edit_content(run_id, path)?;
            let text = if *source {
                after.or(before).unwrap_or_default()
            } else {
                line_diff(before.as_deref(), after.as_deref())
                    .unified_diff()
                    .context_radius(3)
                    .to_string()
            };
            let truncated = text.len() > super::PREVIEW_BYTES;
            return Ok(preview(text.into_bytes(), truncated));
        }
        let root = self.root_session(session)?;
        // 每次委托只按运行 ID 关联一次。协作者继续使用同一上下文时，文件仍归属原来那一轮。
        let mut stmt = self.connection.prepare(
            "WITH visible(run_id,source_run) AS (
                SELECT id,NULL FROM chat_runs WHERE session_id=?1
                UNION ALL SELECT run_id,root_run FROM agent_links WHERE root_session=?1
             )
             SELECT r.id,e.path,r.payload->>'$.member.name',e.added,e.removed,e.undone,
               e.before_text IS NULL AND e.after_text IS NOT NULL,v.source_run,0,r.rowid
             FROM visible v JOIN chat_runs r ON r.id=v.run_id
             JOIN chat_file_edits e ON e.run_id=r.id
             WHERE r.payload->>'$.projectId'=?2
             UNION ALL
             SELECT r.id,f.path,r.payload->>'$.member.name',0,0,0,1,v.source_run,1,r.rowid
             FROM visible v JOIN chat_runs r ON r.id=v.run_id
             JOIN project_images f ON f.run_id=r.id
             WHERE r.payload->>'$.projectId'=?2
             ORDER BY 10 DESC,9,2",
        )?;
        let files = stmt
            .query_map(params![root, project], |r| {
                Ok(TurnFile {
                    run_id: r.get(0)?,
                    path: r.get(1)?,
                    member: r.get(2)?,
                    added: r.get(3)?,
                    removed: r.get(4)?,
                    undone: r.get(5)?,
                    created: r.get(6)?,
                    source_run: r.get(7)?,
                    image: r.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(WorkspaceResult::TurnChanges { files })
    }
    fn edit_content(
        &self,
        run: &str,
        path: &str,
    ) -> Result<(Option<String>, Option<String>, bool), AppError> {
        self.connection.query_row("SELECT before_text, after_text, undone FROM chat_file_edits WHERE run_id=?1 AND path=?2",params![run,path],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?
            .ok_or_else(|| error("本轮未记录此文件。"))
    }
    pub(super) fn undo_turn(
        &mut self,
        session: &str,
        project: &str,
        root: &Path,
        run: &str,
    ) -> Result<(), AppError> {
        self.edit_run(session, project, run)?;
        let paths = self
            .connection
            .prepare("SELECT path FROM chat_file_edits WHERE run_id=?1 AND undone=0 ORDER BY path")?
            .query_map([run], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        // 先检查整轮，任何已知的后续编辑都会阻止整批操作。中途 I/O 失败时可按逐文件回执继续。
        for path in &paths {
            let (before, after, _) = self.edit_content(run, path)?;
            let current = read(root, path).map_err(|_| error("无法核对当前文件。"))?;
            if current != after && current != before {
                return Err(error(&format!("「{path}」随后又有修改，本轮尚未撤销。")));
            }
        }
        for path in paths {
            self.undo_file(session, project, root, run, &path)?;
        }
        Ok(())
    }
    pub(super) fn undo_file(
        &mut self,
        session: &str,
        project: &str,
        root: &Path,
        run: &str,
        path: &str,
    ) -> Result<(), AppError> {
        let entry = self.edit_run(session, project, run)?;
        if entry.status.active() {
            return Err(error("请在 Agent 停止后再撤销变更。"));
        }
        let (before, after, undone) = self.edit_content(run, path)?;
        if undone {
            return Ok(());
        }
        let origin: Option<String> = self.connection.query_row(
            "SELECT workspace_ref FROM chat_file_edits WHERE run_id=?1 AND path=?2",
            params![run, path],
            |r| r.get(0),
        )?;
        let origin = origin
            .ok_or_else(|| error("此历史回合未保存分支信息，可从差异核对原文后手动恢复。"))?;
        if origin != workspace_ref(root)? {
            return Err(error("工作区已切换，请回到本轮原来的分支再撤销。"));
        }
        let current = read(root, path).map_err(|_| error("无法核对当前文件。"))?;
        if current != after && current != before {
            return Err(error("文件随后又有修改，已保留当前内容。"));
        }
        if current != before {
            let parent = checked(root, path.rsplit_once('/').map_or("", |(p, _)| p))?;
            let target = parent.join(path.rsplit('/').next().unwrap_or(""));
            let failed = |_| error("未能恢复文件，请检查文件权限。");
            if let Some(content) = &before {
                let mut tmp = tempfile::NamedTempFile::new_in(&parent).map_err(failed)?;
                if let Ok(m) = target.metadata() {
                    tmp.as_file()
                        .set_permissions(m.permissions())
                        .map_err(failed)?;
                }
                tmp.write_all(content.as_bytes()).map_err(failed)?;
                tmp.as_file().sync_all().map_err(failed)?;
                if after.is_none() {
                    tmp.persist_noclobber(target)
                } else {
                    tmp.persist(target)
                }
                .map_err(|_| error("未能替换此文件。"))?;
            } else {
                fs::remove_file(target).map_err(failed)?;
            }
        }
        self.connection.execute(
            "UPDATE chat_file_edits SET undone=1 WHERE run_id=?1 AND path=?2",
            params![run, path],
        )?;
        Ok(())
    }
}
