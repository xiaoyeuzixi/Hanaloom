use crate::{AppError, Project, Snapshot, Store, View, storage::storage_error};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use ts_rs::TS;

mod search;
pub use search::{HistoryCursor, HistoryHit, HistoryQuery, HistoryResults};

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeletionEntry {
    pub id: String,
    pub title: String,
}

fn project_missing() -> AppError {
    AppError::new("project_missing", "项目记录已移除，请刷新列表。")
}

pub(crate) fn session_missing() -> AppError {
    AppError::new("session_missing", "会话记录已移除，请刷新列表。")
}

fn archived_error() -> AppError {
    AppError::new("archived", "请先恢复所属项目或会话。")
}

pub(crate) fn find_project<'a>(state: &'a Snapshot, id: &str) -> Result<&'a Project, AppError> {
    state
        .projects
        .iter()
        .chain(&state.archived_projects)
        .find(|p| p.id == id)
        .ok_or_else(project_missing)
}

pub(crate) fn project_of(
    db: &Connection,
    state: &Snapshot,
    session: &str,
) -> Result<Option<String>, AppError> {
    if let Some(s) = state.sessions.iter().find(|s| s.id == session) {
        return Ok(Some(s.project_id.clone()));
    }
    db.query_row("SELECT r.payload->>'$.projectId' FROM agent_links a JOIN chat_runs r ON r.id=a.run_id WHERE a.session_id=?1 LIMIT 1",
        [session], |r| r.get(0)).optional().map_err(storage_error)
}

pub(crate) fn ensure_session_open(
    db: &Connection,
    state: &Snapshot,
    id: &str,
) -> Result<(), AppError> {
    if state.sessions.iter().any(|s| s.id == id && s.archived)
        || (!state.archived_projects.is_empty()
            && project_of(db, state, id)?
                .is_some_and(|project| state.archived_projects.iter().any(|p| p.id == project)))
    {
        return Err(archived_error());
    }
    Ok(())
}

fn ensure_idle(db: &Connection, id: &str) -> Result<(), AppError> {
    let busy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE status IN ('running','cancelling') AND
           (session_id=?1 OR id IN (SELECT run_id FROM agent_links WHERE root_session=?1)))",
        [id],
        |row| row.get(0),
    )?;
    if busy {
        return Err(AppError::new(
            "chat_busy",
            "还有运行中的 Agent，请先停止或等待完成。",
        ));
    }
    Ok(())
}

fn clear_active(state: &mut Snapshot, id: &str) {
    if state.active_session_id.as_deref() == Some(id) {
        state.active_session_id = None;
        if state.view == View::Chat {
            state.navigate(View::Sessions);
        }
    }
}

pub(crate) fn archive_project(
    db: &Connection,
    state: &mut Snapshot,
    id: &str,
    archived: bool,
) -> Result<(), AppError> {
    find_project(state, id)?;
    if archived {
        let Some(index) = state.projects.iter().position(|p| p.id == id) else {
            return Ok(());
        };
        for s in state.sessions.iter().filter(|s| s.project_id == id) {
            ensure_idle(db, &s.id)?;
        }
        if let Some(current) = state.active_session_id.clone()
            && state
                .sessions
                .iter()
                .any(|s| s.id == current && s.project_id == id)
        {
            clear_active(state, &current);
        }
        if state
            .chat_draft
            .as_ref()
            .is_some_and(|d| d.project_id == id)
        {
            state.chat_draft = None;
        }
        if state.active_project_id.as_deref() == Some(id) {
            state.active_project_id = None;
        }
        state.archived_projects.push(state.projects.remove(index));
    } else if let Some(index) = state.archived_projects.iter().position(|p| p.id == id) {
        state.projects.push(state.archived_projects.remove(index));
    }
    Ok(())
}

pub(crate) fn delete_project(
    db: &Connection,
    state: &mut Snapshot,
    id: &str,
) -> Result<(), AppError> {
    find_project(state, id)?;
    crate::git_work::studio::forget(db, id, true)?;
    for s in state.sessions.iter_mut().filter(|s| s.project_id == id) {
        ensure_idle(db, &s.id)?;
        s.project_id.clear();
    }
    for team in state.teams.iter_mut().filter(|t| t.project_id == id) {
        team.project_id.clear();
    }
    if let Some(draft) = state.chat_draft.as_mut().filter(|d| d.project_id == id) {
        draft.project_id.clear();
    }
    state.projects.retain(|p| p.id != id);
    state.archived_projects.retain(|p| p.id != id);
    if state.active_project_id.as_deref() == Some(id) {
        state.active_project_id = None;
    }
    Ok(())
}

pub(crate) fn archive_session(
    db: &Connection,
    state: &mut Snapshot,
    id: &str,
    archived: bool,
) -> Result<(), AppError> {
    ensure_idle(db, id)?;
    let session = state
        .sessions
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(session_missing)?;
    if state
        .archived_projects
        .iter()
        .any(|p| p.id == session.project_id)
    {
        return Err(archived_error());
    }
    session.archived = archived;
    if archived {
        clear_active(state, id);
    }
    Ok(())
}

fn deletion_scope(state: &Snapshot, id: &str) -> Result<Vec<DeletionEntry>, AppError> {
    let session = state
        .sessions
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(session_missing)?;
    Ok(vec![DeletionEntry {
        id: id.into(),
        title: session.title.clone(),
    }])
}

impl Store {
    pub fn root_session(&self, id: &str) -> Result<String, AppError> {
        Ok(self
            .connection
            .query_row(
                "SELECT root_session FROM agent_links WHERE session_id=?1 LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| id.to_owned()))
    }
    pub fn project_folder(&self, id: &str) -> Result<std::path::PathBuf, AppError> {
        Ok(find_project(&self.snapshot()?, id)?.path.clone().into())
    }
    pub fn session_delete_scope(&self, id: &str) -> Result<Vec<DeletionEntry>, AppError> {
        deletion_scope(&self.snapshot()?, id)
    }
}

pub(crate) fn delete_session(
    db: &Connection,
    state: &mut Snapshot,
    id: &str,
    confirmed: &[String],
) -> Result<Vec<DeletionEntry>, AppError> {
    let visible = deletion_scope(state, id)?;
    if confirmed != [id] {
        return Err(AppError::new(
            "confirmation_required",
            "请重新查看并确认本次要永久删除的会话。",
        ));
    }
    ensure_idle(db, id)?;
    crate::git_work::studio::forget(db, id, false)?;
    // 先冻结本次作用域。删除运行时触发器会同步删除关联，不能边删除边重新查范围。
    let sessions: String = db.query_row(
        "SELECT json_group_array(session_id) FROM (SELECT ?1 AS session_id UNION SELECT session_id FROM agent_links WHERE root_session=?1)",
        [id],|r| r.get(0))?;
    for table in ["run_trace", "model_usage", "chat_file_edits", "chat_images"] {
        db.execute(&format!("DELETE FROM {table} WHERE run_id IN (SELECT id FROM chat_runs WHERE session_id IN (SELECT value FROM json_each(?1)))"),
            [&sessions])?;
    }
    for table in ["chat_entries", "chat_runs", "chat_queue", "control_history"] {
        db.execute(
            &format!("DELETE FROM {table} WHERE session_id IN (SELECT value FROM json_each(?1))"),
            [&sessions],
        )?;
    }
    state.sessions.retain(|s| s.id != id);
    state.tasks.retain(|task| task.session_id != id);
    clear_active(state, id);
    Ok(visible)
}
