use super::{Repo, Store, WorkspaceQuery, WorkspaceRead, error, status};
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, sync::Mutex};
use ts_rs::TS;

// 界面与多个成员共用这把锁，只有第一次调用会真正建库。
static INIT: Mutex<()> = Mutex::new(());

/// 本地代码项目复用已有仓库和当前分支。只新建空仓库，不暂存、提交或配置远端。
pub fn ensure_project_git(root: &Path) -> Result<ProjectGit, AppError> {
    let created = initialize(root, "main")?;
    let inside = Repo(root).text(
        &["rev-parse", "--is-inside-work-tree"],
        "无法确认 Git 工作区，已保留原目录。",
    )?;
    if inside != "true" {
        return Err(error("当前目录不在可用的 Git 工作区内。"));
    }
    Ok(ProjectGit {
        created,
        has_commits: !created && Repo(root).revision("HEAD^{commit}")?.is_some(),
    })
}

/// 未产生首次提交是正常状态，避免每个成员都去运行一次会失败的 git log。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGit {
    pub created: bool,
    pub has_commits: bool,
}

pub(super) fn initialize(root: &Path, branch: &str) -> Result<bool, AppError> {
    let _guard = INIT.lock().map_err(|_| error("无法锁定 Git 初始化。"))?;
    let root = root.canonicalize().map_err(|_| error("项目目录已移动。"))?;
    for parent in root.ancestors() {
        match fs::symlink_metadata(parent.join(".git")) {
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(error("无法检查项目或上级目录的 Git 状态。")),
        }
    }
    let repo = Repo(&root);
    let found = repo.run(&["rev-parse", "--git-dir"])?;
    if found.status.success() {
        return Ok(false);
    }
    if !String::from_utf8_lossy(&found.stderr).contains("not a git repository") {
        return Err(error("无法确认 Git 仓库状态，已保留原目录。"));
    }
    repo.require(&["init", "-b", branch], "无法在此项目初始化 Git。")?;
    Ok(true)
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkspaceAction {
    Reveal {
        root: Option<String>,
        path: String,
    },
    Initialize {
        branch: String,
    },
    CreateBranch {
        branch: String,
    },
    UndoFile {
        #[serde(rename = "runId")]
        run_id: String,
        path: String,
    },
    UndoTurn {
        #[serde(rename = "runId")]
        run_id: String,
    },
}

pub(super) fn current(repo: &Repo<'_>) -> Result<Option<String>, AppError> {
    let head = repo.run(&["symbolic-ref", "--short", "-q", "HEAD"])?;
    match head.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&head.stdout).trim_end().to_owned(),
        )),
        Some(1) => Ok(None),
        _ => Err(error("无法读取当前 Git 分支。")),
    }
}

impl Store {
    pub fn workspace_action(
        &mut self,
        session: &str,
        expected_project: &str,
        action: WorkspaceAction,
    ) -> Result<Option<WorkspaceRead>, AppError> {
        let (root, query) = match &action {
            WorkspaceAction::Reveal { root, path } => {
                (root.as_deref(), WorkspaceQuery::File { path: path.clone() })
            }
            _ => (None, WorkspaceQuery::Roots),
        };
        let reveal = matches!(action, WorkspaceAction::Reveal { .. });
        let read = self.workspace_read(session, root, query)?;
        let snapshot = self.snapshot()?;
        let project = snapshot
            .projects
            .iter()
            .chain(snapshot.archived_projects.iter().filter(|_| reveal))
            .find(|p| p.id == expected_project && std::path::Path::new(&p.path) == read.project)
            .ok_or_else(|| error("会话项目已切换或归档，请重新打开侧栏。"))?;
        if reveal {
            return Ok(Some(read));
        }
        if snapshot
            .sessions
            .iter()
            .any(|s| s.id == session && s.archived)
        {
            return Err(error("请先恢复此会话。"));
        }
        let root = read
            .project
            .canonicalize()
            .map_err(|_| error("项目目录已移动。"))?;
        if let WorkspaceAction::UndoFile { run_id, path } = action {
            self.undo_file(session, &project.id, &root, &run_id, &path)?;
            return Ok(None);
        }
        if let WorkspaceAction::UndoTurn { run_id } = action {
            self.undo_turn(session, &project.id, &root, &run_id)?;
            return Ok(None);
        }
        let (name, init) = match &action {
            WorkspaceAction::Initialize { branch } => (branch.as_str(), true),
            WorkspaceAction::CreateBranch { branch } => (branch.as_str(), false),
            WorkspaceAction::Reveal { .. }
            | WorkspaceAction::UndoFile { .. }
            | WorkspaceAction::UndoTurn { .. } => unreachable!(),
        };
        let repo = Repo(&root);
        if name.is_empty()
            || name.len() > 200
            || name.starts_with('-')
            || name == "HEAD"
            || name.contains("@{")
            || !repo
                .run(&["check-ref-format", &format!("refs/heads/{name}")])?
                .status
                .success()
        {
            return Err(error("分支名无效，请使用例如 feature/sidebar 的名称。"));
        }
        if status(&root)?.is_none() {
            if !init {
                return Err(error("此项目尚未初始化 Git。"));
            }
            if !initialize(&root, name)? {
                return Err(error("项目或上级目录已存在 Git 仓库，请刷新变更。"));
            }
            return Ok(None);
        }
        repo.root()?;
        if current(&repo)?.as_deref() == Some(name) {
            return Ok(None);
        }
        if init {
            return Err(error("此项目已在使用 Git，请选择新建分支。"));
        }
        if repo.revision("HEAD^{commit}")?.is_some() {
            repo.require(
                &["switch", "-c", name],
                "未能创建分支，请检查是否重名或有未完成的 Git 操作。",
            )?;
        } else {
            let reference = format!("refs/heads/{name}");
            if repo.revision(&reference)?.is_some() {
                return Err(error("同名分支已存在。"));
            }
            // 空仓库尚无提交，HEAD 指向的新名称会在首次提交时成为实际分支。
            repo.require(
                &["symbolic-ref", "HEAD", &reference],
                "无法设置首次提交的分支。",
            )?;
        }
        Ok(None)
    }
}
