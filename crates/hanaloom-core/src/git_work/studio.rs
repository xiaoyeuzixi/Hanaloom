//! 创作工作台。只读连接准备版本，短写事务一并登记项目、会话与版本关系。
mod analysis;
mod decisions;
mod files;
mod history;
pub use analysis::{
    AnalysisMember, AnalysisSource, Finding, FindingKind, SourceKind, StudioAnalysis,
};
pub use decisions::{Decision, DecisionDraft, DecisionRule, DecisionState};
#[cfg(test)]
mod tests;
use crate::{
    AppError, ChatStatus, Member, ModelSelection, NativeModelSelection, PermissionMode, Project,
    Session, Snapshot, Store,
    storage::{commit_snapshot, storage_error},
};
use files::{Manifest, Tree};
pub use history::{StudioEvent, StudioRun, StudioTracking};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};
use ts_rs::TS;
use uuid::Uuid;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS studio_versions (
    id TEXT PRIMARY KEY, owner TEXT NOT NULL, project TEXT NOT NULL,
    child TEXT, child_project TEXT, parent TEXT, kind TEXT NOT NULL, title TEXT NOT NULL,
    created TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    manifest TEXT, start_error TEXT
);
CREATE INDEX IF NOT EXISTS studio_project ON studio_versions(project,owner);
CREATE UNIQUE INDEX IF NOT EXISTS studio_child ON studio_versions(child) WHERE child IS NOT NULL;
CREATE TABLE IF NOT EXISTS studio_blobs (hash TEXT PRIMARY KEY, data BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS studio_nodes (
    id TEXT PRIMARY KEY, run TEXT, tokens INTEGER, elapsed INTEGER, partial INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS studio_tracking (project TEXT PRIMARY KEY, error TEXT);
CREATE TABLE IF NOT EXISTS studio_decisions (
    id TEXT PRIMARY KEY, owner TEXT NOT NULL, project TEXT NOT NULL,
    draft TEXT NOT NULL, baseline TEXT NOT NULL, acknowledged TEXT,
    original_run TEXT, updated TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE INDEX IF NOT EXISTS decisions_by_owner ON studio_decisions(owner,project);
CREATE TRIGGER IF NOT EXISTS studio_node_removed AFTER DELETE ON studio_versions BEGIN
    DELETE FROM studio_nodes WHERE id=OLD.id;
END;
";

fn invalid() -> AppError {
    AppError::new("studio_argument", "请选择有效的会话、项目版本和改动。")
}
fn conflict() -> AppError {
    AppError::new("studio_conflict", "内容或配置已改变，请重新对比后再操作。")
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StudioChoice {
    pub model: Option<ModelSelection>,
    pub native_model: Option<NativeModelSelection>,
    #[serde(default)]
    pub direction: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StudioHunk {
    pub start: u32,
    pub end: u32,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StudioPick {
    pub path: String,
    pub source: String,
    pub before: Option<String>,
    pub after: Option<String>,
    #[serde(default)]
    pub hunks: Vec<StudioHunk>,
}

#[derive(Debug, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum StudioQuery {
    Versions,
    Decisions {
        overview: Option<bool>,
    },
    Analysis {
        run_id: Option<String>,
    },
    History {
        before: Option<u32>,
    },
    Replay {
        run_id: String,
        after: Option<u32>,
    },
    Compare {
        base: String,
        source: String,
    },
    Inspect {
        base: String,
        source: String,
        path: String,
    },
}

#[derive(Debug, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum StudioAction {
    Remember {
        id: Option<String>,
        draft: DecisionDraft,
        run_id: Option<String>,
    },
    Acknowledge {
        id: String,
        observation: String,
    },
    Forget {
        id: String,
    },
    Revisit {
        id: String,
        text: String,
        request_id: String,
    },
    Parallel {
        goal: String,
        choices: Vec<StudioChoice>,
    },
    Combine {
        title: String,
        base: String,
        stamp: String,
        picks: Vec<StudioPick>,
    },
    Checkpoint {
        title: String,
        automatic: Option<bool>,
    },
    Track {
        enabled: bool,
    },
    Fork {
        title: String,
        source: String,
    },
    Restore {
        stamp: String,
        pick: StudioPick,
    },
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StudioChange {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StudioFile {
    pub before: Option<String>,
    pub after: Option<String>,
    pub left_image: Option<String>,
    pub right_image: Option<String>,
    pub hunks: Vec<StudioHunk>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StudioVersion {
    pub id: String,
    pub child: Option<String>,
    pub parent: Option<String>,
    pub kind: String,
    pub title: String,
    pub created: String,
    pub status: Option<ChatStatus>,
    pub error: Option<String>,
    pub run_id: Option<String>,
    #[ts(type = "number | null")]
    pub tokens: Option<i64>,
    #[ts(type = "number | null")]
    pub elapsed_ms: Option<i64>,
    pub partial: bool,
}

#[derive(Debug, Serialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StudioResult {
    Versions {
        versions: Vec<StudioVersion>,
    },
    Decisions {
        decisions: Vec<Decision>,
        watching: bool,
        reminders: BTreeMap<String, u32>,
    },
    Analysis {
        report: Option<StudioAnalysis>,
    },
    History {
        runs: Vec<StudioRun>,
        tracking: StudioTracking,
        next: Option<u32>,
    },
    Replay {
        events: Vec<StudioEvent>,
        next: Option<u32>,
    },
    Compare {
        stamp: String,
        changes: Vec<StudioChange>,
    },
    Inspect {
        file: StudioFile,
    },
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StudioReceipt {
    pub revision: u32,
    pub sessions: Vec<String>,
    pub failures: Vec<String>,
}

struct Copy {
    dir: tempfile::TempDir,
    project: Project,
    session: Session,
    parent: String,
    kind: &'static str,
    text: Option<String>,
}

pub struct StudioPreparation {
    owner: String,
    project: String,
    revision: u32,
    baseline: Option<(String, Tree)>,
    moment: Option<history::Moment>,
    tracking: Option<bool>,
    restore: Option<history::Restore>,
    copies: Vec<Copy>,
}

pub struct StudioCommit {
    pub receipt: StudioReceipt,
    pub launches: Vec<(Session, String)>,
}

fn uid() -> String {
    Uuid::new_v4().to_string()
}

fn session<'a>(state: &'a Snapshot, id: &str) -> Result<&'a Session, AppError> {
    state
        .sessions
        .iter()
        .find(|s| {
            s.id == id
                && !s.archived
                && (s.project_id.is_empty() || state.projects.iter().any(|p| p.id == s.project_id))
        })
        .ok_or_else(invalid)
}

fn project<'a>(state: &'a Snapshot, id: &str) -> Result<&'a Project, AppError> {
    state
        .projects
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(invalid)
}

fn live_project(state: &Snapshot, id: &str) -> Result<Tree, AppError> {
    Tree::live(&project(state, &session(state, id)?.project_id)?.path)
}

impl Store {
    fn studio_source(
        &self,
        state: &Snapshot,
        owner: &Session,
        id: &str,
        only: Option<&str>,
    ) -> Result<Tree, AppError> {
        let live = |project_id: &str| Tree::read(&project(state, project_id)?.path, only);
        if id == "current" {
            return live(&owner.project_id);
        }
        let (child, child_project, manifest): (Option<String>, Option<String>, Option<String>) = self.connection.query_row(
            "SELECT child,child_project,manifest FROM studio_versions WHERE id=?1 AND (owner=?2 OR kind IN ('checkpoint','automatic','safety')) AND project=?3",
            params![id, owner.id, owner.project_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        ).optional()?.ok_or_else(invalid)?;
        if let Some(manifest) = manifest {
            return Ok(Tree {
                root: None,
                files: serde_json::from_str(&manifest).map_err(storage_error)?,
            });
        }
        let saved = child_project.ok_or_else(invalid)?;
        if session(state, &child.ok_or_else(invalid)?)?.project_id != saved {
            return Err(invalid());
        }
        live(&saved)
    }

    fn studio_tree(&self, state: &Snapshot, owner: &Session, id: &str) -> Result<Tree, AppError> {
        self.studio_source(state, owner, id, None)
    }

    pub fn studio_read(&self, owner: &str, query: StudioQuery) -> Result<StudioResult, AppError> {
        let state = self.dispatch_snapshot()?;
        let owner = session(&state, owner)?;
        let tree = |id: &str| self.studio_tree(&state, owner, id);
        match query {
            StudioQuery::Analysis { run_id } => self.studio_analysis(owner, &state, run_id),
            StudioQuery::Decisions { overview } => {
                self.studio_memory(owner, &state, overview.unwrap_or(false))
            }
            StudioQuery::Versions => {
                let mut statement = self.connection.prepare(
                    "SELECT v.id,child,parent,kind,title,created,start_error,
                    coalesce(n.run,(SELECT id FROM chat_runs WHERE session_id=v.child ORDER BY rowid DESC LIMIT 1)),
                    n.tokens,n.elapsed,n.partial,v.child_project FROM studio_versions v LEFT JOIN studio_nodes n ON n.id=v.id
                    WHERE (owner=?1 OR kind IN ('checkpoint','automatic','safety')) AND project=?2 ORDER BY v.rowid DESC")?;
                let mut rows = statement.query(params![owner.id, owner.project_id])?;
                let mut versions = vec![];
                while let Some(row) = rows.next()? {
                    let child: Option<String> = row.get(1)?;
                    if let Some(id) = &child {
                        let Ok(child_session) = session(&state, id) else {
                            continue;
                        };
                        if Some(&child_session.project_id)
                            != row.get::<_, Option<String>>(11)?.as_ref()
                        {
                            continue;
                        }
                    }
                    let run_id: Option<String> = row.get(7)?;
                    let run = run_id
                        .as_deref()
                        .map(|id| self.chat_run(id))
                        .transpose()?
                        .flatten();
                    let status = run.as_ref().map(|r| r.status.clone());
                    let error = match run {
                        Some(r)
                            if r.status == ChatStatus::Failed
                                || r.status == ChatStatus::Interrupted =>
                        {
                            Some(r.message)
                        }
                        None => row.get(6)?,
                        _ => None,
                    };
                    let usage = child
                        .as_ref()
                        .map(|id| self.session_usage(id))
                        .transpose()?
                        .unwrap_or_default();
                    versions.push(StudioVersion {
                        id: row.get(0)?,
                        child,
                        parent: row.get(2)?,
                        kind: row.get(3)?,
                        title: row.get(4)?,
                        created: row.get(5)?,
                        status,
                        error,
                        run_id,
                        tokens: row.get::<_, Option<i64>>(8)?.or(usage.counts.total),
                        elapsed_ms: row.get::<_, Option<i64>>(9)?.or(usage.elapsed_ms),
                        partial: row
                            .get::<_, Option<bool>>(10)?
                            .unwrap_or(usage.partial_time || usage.partial_tokens),
                    });
                }
                Ok(StudioResult::Versions { versions })
            }
            StudioQuery::History { before } => self.studio_history(owner, before),
            StudioQuery::Replay { run_id, after } => {
                self.studio_replay(owner, &run_id, after.unwrap_or(0))
            }
            StudioQuery::Compare { base, source } => {
                let base = tree(&base)?;
                Ok(StudioResult::Compare {
                    stamp: base.stamp(),
                    changes: base.compare(&tree(&source)?),
                })
            }
            StudioQuery::Inspect { base, source, path } => {
                if !files::allowed(&path) {
                    return Err(invalid());
                }
                let preview = |id: &str| {
                    self.studio_source(&state, owner, id, Some(&path))?
                        .preview(self, &path)
                };
                let left = preview(&base)?;
                let right = preview(&source)?;
                Ok(StudioResult::Inspect {
                    file: files::inspect(left.as_deref(), right.as_deref()),
                })
            }
        }
    }

    pub fn studio_prepare(
        &self,
        id: &str,
        revision: u32,
        action: StudioAction,
    ) -> Result<StudioPreparation, AppError> {
        let root = if matches!(
            action,
            StudioAction::Parallel { .. }
                | StudioAction::Combine { .. }
                | StudioAction::Fork { .. }
        ) {
            crate::default_projects_root(&std::env::home_dir().ok_or_else(invalid)?)?
        } else {
            Default::default()
        };
        self.prepare_in(id, revision, action, &root)
    }

    fn prepare_in(
        &self,
        id: &str,
        revision: u32,
        action: StudioAction,
        root: &Path,
    ) -> Result<StudioPreparation, AppError> {
        let state = self.dispatch_snapshot()?;
        if state.revision != revision {
            return Err(conflict());
        }
        let owner = session(&state, id)?;
        let source = project(&state, &owner.project_id)?;
        if !root.as_os_str().is_empty()
            && root.starts_with(std::fs::canonicalize(&source.path).map_err(|_| invalid())?)
        {
            return Err(AppError::new(
                "studio_path",
                "项目包含默认项目目录，请选择更具体的子目录。",
            ));
        }
        let original = owner.members.first().ok_or_else(invalid)?;
        let mut prepared = StudioPreparation {
            owner: owner.id.clone(),
            project: source.id.clone(),
            revision,
            baseline: None,
            copies: vec![],
            tracking: None,
            moment: None,
            restore: None,
        };
        match action {
            StudioAction::Remember { .. }
            | StudioAction::Acknowledge { .. }
            | StudioAction::Forget { .. }
            | StudioAction::Revisit { .. } => return Err(invalid()),
            StudioAction::Track { enabled } => prepared.tracking = Some(enabled),
            StudioAction::Checkpoint { title, automatic } => {
                if title.trim().is_empty() || title.chars().count() > 120 {
                    return Err(invalid());
                }
                history::idle(&self.connection, &source.id)?;
                prepared.moment = Some(history::Moment::manual(
                    self,
                    owner,
                    &source.path,
                    &title,
                    "checkpoint",
                )?);
                prepared.tracking = automatic;
            }
            StudioAction::Fork { title, source } => {
                if title.trim().is_empty() || source == "current" {
                    return Err(invalid());
                }
                let tree = self.studio_tree(&state, owner, &source)?;
                let mut copy = Copy::new(root, &title, original.clone(), &source, "fork", None)?;
                copy.session.members.clone_from(&owner.members);
                tree.copy_to(self, copy.dir.path(), &BTreeMap::new())?;
                prepared.copies.push(copy);
            }
            StudioAction::Restore { stamp, pick } => {
                history::idle(&self.connection, &source.id)?;
                if original.permission == PermissionMode::ReadOnly
                    || state.task(id).is_some_and(|t| t.mode.read_only())
                {
                    return Err(AppError::new(
                        "studio_read_only",
                        "当前会话只读，可以另存为独立副本。",
                    ));
                }
                let moment = history::Moment::manual(self, owner, &source.path, "", "safety")?;
                let target = self.studio_tree(&state, owner, &pick.source)?;
                if target.root.is_some() || moment.tree.stamp() != stamp {
                    return Err(conflict());
                }
                let sources = BTreeMap::from([(pick.source.clone(), target)]);
                let bytes =
                    files::combine(self, &moment.tree, &sources, std::slice::from_ref(&pick))?
                        .remove(&pick.path)
                        .ok_or_else(invalid)?;
                prepared.restore = Some(history::Restore {
                    path: pick.path,
                    before: pick.before,
                    bytes,
                });
                prepared.moment = Some(moment);
            }
            StudioAction::Parallel { goal, choices } => {
                if choices.len() < 2 || goal.trim().is_empty() {
                    return Err(AppError::new(
                        "studio_models",
                        "请填写共同任务并选择至少两个创作版本。",
                    ));
                }
                if choices.len() > state.max_concurrent_runs.get() as usize {
                    return Err(AppError::new(
                        "run_limit",
                        "版本数超过当前并发上限，请减少版本或调整设置。",
                    ));
                }
                let mut inputs = vec![];
                for choice in choices {
                    let mut member = original.clone();
                    member.id = uid();
                    member.model = choice.model;
                    member.native_model = choice.native_model;
                    member.permission = PermissionMode::Workspace;
                    let model = match (&member.model, &member.native_model) {
                        (Some(m), None) => &m.model_id,
                        (None, Some(m)) => &m.model_id,
                        _ => return Err(invalid()),
                    };
                    crate::validate_members(std::slice::from_ref(&member), &state)?;
                    let text = [goal.trim(), choice.direction.trim()]
                        .join("\n\n")
                        .trim()
                        .to_owned();
                    if text.chars().count() > 20_000 {
                        return Err(invalid());
                    }
                    inputs.push((model.clone(), member, text));
                }
                let base = live_project(&state, id)?;
                let parent = uid();
                for (index, (model, member, text)) in inputs.into_iter().enumerate() {
                    let title = format!("{} · {model}", index + 1);
                    let copy = Copy::new(root, &title, member, &parent, "variant", Some(text))?;
                    base.copy_to(self, copy.dir.path(), &BTreeMap::new())?;
                    prepared.copies.push(copy);
                }
                prepared.baseline = Some((parent, base));
            }
            StudioAction::Combine {
                title,
                base,
                stamp,
                picks,
            } => {
                if picks.is_empty() || title.trim().is_empty() {
                    return Err(invalid());
                }
                let tree = self.studio_tree(&state, owner, &base)?;
                if tree.stamp() != stamp {
                    return Err(conflict());
                }
                let mut sources = BTreeMap::new();
                for pick in &picks {
                    if !sources.contains_key(&pick.source) {
                        sources.insert(
                            pick.source.clone(),
                            self.studio_tree(&state, owner, &pick.source)?,
                        );
                    }
                }
                let changes = files::combine(self, &tree, &sources, &picks)?;
                let copy = Copy::new(root, &title, original.clone(), &base, "fusion", None)?;
                tree.copy_to(self, copy.dir.path(), &changes)?;
                prepared.copies.push(copy);
            }
        }
        Ok(prepared)
    }

    pub fn studio_commit(&mut self, prepared: StudioPreparation) -> Result<StudioCommit, AppError> {
        let StudioPreparation {
            owner,
            project,
            revision,
            baseline,
            copies,
            moment,
            tracking,
            restore,
        } = prepared;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Store::snapshot_from(&tx)?;
        if state.revision != revision || session(&state, &owner)?.project_id != project {
            return Err(conflict());
        }
        if let Some(enabled) = tracking {
            history::track(&tx, &project, enabled)?;
        }
        if let Some(moment) = &moment {
            history::idle(&tx, &project)?;
            moment.save(&tx, &owner, &project)?;
        }
        if let Some((id, tree)) = baseline {
            let root = copies.first().ok_or_else(invalid)?.dir.path();
            persist_files(&tx, &tree.files, root)?;
            tx.execute(
                "INSERT INTO studio_versions(id,owner,project,kind,title,manifest)
                VALUES(?1,?2,?3,'baseline','',?4)",
                params![
                    id,
                    owner,
                    project,
                    serde_json::to_string(&tree.files).map_err(storage_error)?
                ],
            )?;
        }
        let mut launches = Vec::new();
        let mut sessions = Vec::new();
        for copy in &copies {
            let child = &copy.session;
            crate::validate_members(&child.members, &state)?;
            tx.execute("INSERT INTO studio_versions(id,owner,project,child,child_project,parent,kind,title)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![uid(), owner, project, child.id, child.project_id, copy.parent, copy.kind, child.title])?;
            state.projects.push(copy.project.clone());
            if copy.kind == "fork"
                && let Some(mut task) = state.task(&owner).cloned()
            {
                task.source = None;
                task.session_id = child.id.clone();
                state.save_task(&tx, child.clone(), task)?;
            } else {
                state.sessions.push(child.clone());
            }
            sessions.push(child.id.clone());
            if let Some(text) = &copy.text {
                launches.push((child.clone(), text.clone()));
            }
        }
        commit_snapshot(&tx, &mut state, "studio.created")?;
        tx.commit()?;
        for copy in copies {
            let _ = copy.dir.keep();
        }
        // 先确保还原前的完整节点已经持久化。替换中断时仍可从这个节点恢复。
        if let Some(change) = restore {
            let root = moment
                .as_ref()
                .and_then(|m| m.tree.root.as_deref())
                .ok_or_else(invalid)?;
            change.apply(root)?;
        }
        Ok(StudioCommit {
            receipt: StudioReceipt {
                revision: state.revision,
                sessions,
                failures: vec![],
            },
            launches,
        })
    }

    pub fn studio_start_failed(&self, child: &str, error: &AppError) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE studio_versions SET start_error=?1 WHERE child=?2",
            params![error.message, child],
        )?;
        Ok(())
    }
}

impl Copy {
    fn new(
        root: &Path,
        title: &str,
        mut member: Member,
        parent: &str,
        kind: &'static str,
        text: Option<String>,
    ) -> Result<Self, AppError> {
        let title: String = title.trim().chars().take(120).collect();
        let name: String = title
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '-')
            .take(28)
            .collect();
        let dir = tempfile::Builder::new()
            .prefix(&format!("Hanaloom-{name}-"))
            .tempdir_in(root)
            .map_err(|_| AppError::new("studio_dir", "无法新建独立版本目录。"))?;
        let project = Project {
            id: uid(),
            name: title.clone(),
            path: dir.path().to_string_lossy().into_owned(),
        };
        member.id = uid();
        let session = Session {
            id: uid(),
            title,
            project_id: project.id.clone(),
            members: vec![member],
            archived: false,
        };
        Ok(Self {
            dir,
            project,
            session,
            parent: parent.to_owned(),
            kind,
            text,
        })
    }
}

fn persist_files(
    tx: &rusqlite::Transaction<'_>,
    files: &Manifest,
    root: &Path,
) -> Result<(), AppError> {
    let mut exists = tx.prepare("SELECT EXISTS(SELECT 1 FROM studio_blobs WHERE hash=?1)")?;
    let mut add = tx.prepare("INSERT INTO studio_blobs(hash,data) VALUES(?1,?2)")?;
    for (name, hash) in files {
        if !exists.query_row([hash], |r| r.get::<_, bool>(0))? {
            let data = files::checked_bytes(root, name, hash)?;
            add.execute(params![hash, data])?;
        }
    }
    Ok(())
}

pub(crate) fn forget(db: &rusqlite::Connection, id: &str, project: bool) -> Result<(), AppError> {
    db.execute(
        if project {
            "DELETE FROM studio_decisions WHERE project=?1"
        } else {
            "DELETE FROM studio_decisions WHERE owner=?1"
        },
        [id],
    )?;
    if project {
        db.execute("DELETE FROM studio_tracking WHERE project=?1", [id])?;
    }
    let deleted = db.execute(
        if project {
            "DELETE FROM studio_versions WHERE project=?1 OR child_project=?1"
        } else {
            "DELETE FROM studio_versions WHERE owner=?1 OR child=?1"
        },
        [id],
    )?;
    if deleted > 0 {
        db.execute("DELETE FROM studio_blobs WHERE hash NOT IN (
            SELECT j.value FROM studio_versions AS v,json_each(v.manifest) AS j WHERE v.manifest IS NOT NULL)", [])?;
    }
    Ok(())
}
