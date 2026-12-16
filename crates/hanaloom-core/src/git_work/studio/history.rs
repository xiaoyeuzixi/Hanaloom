//! 时间线对已有执行记录做分页投影。快照只来自实际读取过的文件，回放不会执行命令。
use super::{
    AppError, ChatStatus, Session, Store, StudioResult, Tree, conflict, files, invalid,
    persist_files, project, session, storage_error, uid,
};
use crate::git_work::workspace::checked;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::{fs, io::Write, path::Path};
use ts_rs::TS;

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StudioTracking {
    pub enabled: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StudioRun {
    pub run_id: String,
    pub title: String,
    pub model: String,
    pub status: ChatStatus,
    pub sequence: u32,
    pub at: Option<String>,
    #[ts(type = "number | null")]
    pub tokens: Option<i64>,
    #[ts(type = "number | null")]
    pub elapsed_ms: Option<i64>,
    pub partial: bool,
    pub paths: Vec<String>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StudioEvent {
    pub sequence: u32,
    pub run_id: String,
    pub at: String,
    pub member: String,
    pub kind: String,
    pub detail: String,
}

pub(super) struct Moment {
    pub tree: Tree,
    title: String,
    kind: &'static str,
    run: Option<String>,
    tokens: Option<i64>,
    elapsed: Option<i64>,
    partial: bool,
}

pub(super) fn idle(db: &Connection, project: &str) -> Result<(), AppError> {
    let busy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE status IN ('running','cancelling')
        AND payload->>'$.projectId'=?1)",
        [project],
        |r| r.get(0),
    )?;
    if busy {
        return Err(AppError::new(
            "studio_busy",
            "项目仍有成员在工作，请在结束后保存或还原。",
        ));
    }
    Ok(())
}

pub(super) fn track(db: &Connection, project: &str, enabled: bool) -> Result<(), AppError> {
    if enabled {
        db.execute(
            "INSERT OR REPLACE INTO studio_tracking(project) VALUES(?1)",
            [project],
        )?;
    } else {
        db.execute("DELETE FROM studio_tracking WHERE project=?1", [project])?;
    }
    Ok(())
}

impl Moment {
    pub fn manual(
        store: &Store,
        owner: &Session,
        path: &str,
        title: &str,
        kind: &'static str,
    ) -> Result<Self, AppError> {
        let last=store.connection.query_row("SELECT id FROM chat_runs WHERE session_id=?1 AND payload->>'$.projectId'=?2 ORDER BY rowid DESC LIMIT 1",
            params![owner.id,owner.project_id],|r| r.get::<_,String>(0)).optional()?;
        let usage = store.session_usage(&owner.id)?;
        let current = usage
            .requests
            .iter()
            .find(|item| Some(&item.run_id) == last.as_ref());
        Ok(Self {
            tree: Tree::live(path)?,
            title: title.trim().to_owned(),
            kind,
            run: last,
            tokens: current.and_then(|v| v.counts.total),
            elapsed: current.and_then(|v| v.elapsed_ms),
            partial: current.is_some_and(|v| v.partial_time || v.partial_tokens),
        })
    }

    pub fn save(
        &self,
        tx: &rusqlite::Transaction<'_>,
        owner: &str,
        project: &str,
    ) -> Result<(), AppError> {
        let manifest = serde_json::to_string(&self.tree.files).map_err(storage_error)?;
        let previous = tx
            .query_row(
                "SELECT v.id,v.manifest FROM studio_versions v JOIN studio_nodes n ON n.id=v.id
            WHERE v.project=?1 ORDER BY v.rowid DESC LIMIT 1",
                [project],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        if self.kind == "automatic" && previous.as_ref().is_some_and(|p| p.1 == manifest) {
            return Ok(());
        }
        persist_files(
            tx,
            &self.tree.files,
            self.tree.root.as_deref().ok_or_else(invalid)?,
        )?;
        let id = uid();
        tx.execute("INSERT INTO studio_versions(id,owner,project,parent,kind,title,manifest) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![id,owner,project,previous.map(|p|p.0),self.kind,self.title,manifest])?;
        tx.execute(
            "INSERT INTO studio_nodes(id,run,tokens,elapsed,partial) VALUES(?1,?2,?3,?4,?5)",
            params![id, self.run, self.tokens, self.elapsed, self.partial],
        )?;
        Ok(())
    }
}

pub(super) struct Restore {
    pub path: String,
    pub before: Option<String>,
    pub bytes: Option<Vec<u8>>,
}

impl Restore {
    pub fn apply(self, root: &Path) -> Result<(), AppError> {
        let (folder, file) = self.path.rsplit_once('/').unwrap_or(("", &self.path));
        let failed = |_| {
            AppError::new(
                "studio_restore",
                "还原未完成，已保存还原前节点。请检查目标目录和写入权限。",
            )
        };
        if self.before.is_none() && self.bytes.is_some() && !folder.is_empty() {
            // 恢复被整目录删除的文件时逐层核对，不能经由符号链接或目录联接写到项目外。
            let mut parent = root.to_owned();
            for piece in folder.split('/') {
                parent.push(piece);
                match fs::create_dir(&parent) {
                    Ok(()) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(failed(e)),
                }
                let meta = fs::symlink_metadata(&parent).map_err(failed)?;
                if !meta.is_dir()
                    || crate::git_work::workspace::linked(&meta)
                    || parent.canonicalize().map_err(failed)? != parent
                {
                    return Err(conflict());
                }
            }
        }
        let parent = checked(root, folder)?;
        let target = parent.join(file);
        let check = || -> Result<(), AppError> {
            if let Some(expected) = &self.before {
                files::checked_bytes(root, &self.path, expected)?;
            } else if target.try_exists().map_err(failed)? {
                return Err(conflict());
            }
            Ok(())
        };
        match self.bytes {
            Some(bytes) => {
                let mut tmp = tempfile::NamedTempFile::new_in(&parent).map_err(failed)?;
                tmp.write_all(&bytes).map_err(failed)?;
                tmp.as_file().sync_all().map_err(failed)?;
                check()?;
                if self.before.is_some() {
                    tmp.as_file()
                        .set_permissions(fs::metadata(&target).map_err(failed)?.permissions())
                        .map_err(failed)?;
                    tmp.persist(&target).map_err(|e| failed(e.error))?;
                } else {
                    tmp.persist_noclobber(&target)
                        .map_err(|e| failed(e.error))?;
                }
            }
            None => {
                check()?;
                fs::remove_file(&target).map_err(failed)?;
            }
        }
        Ok(())
    }
}

impl Store {
    fn studio_tracking(&self, project: &str) -> Result<StudioTracking, AppError> {
        let result = self
            .connection
            .query_row(
                "SELECT error FROM studio_tracking WHERE project=?1",
                [project],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(StudioTracking {
            enabled: result.is_some(),
            error: result.flatten(),
        })
    }

    pub fn studio_capture_path(
        &self,
        project: &str,
    ) -> Result<Option<std::path::PathBuf>, AppError> {
        if project.is_empty()
            || !self.studio_tracking(project)?.enabled
            || idle(&self.connection, project).is_err()
        {
            return Ok(None);
        }
        Ok(self
            .connection
            .path()
            .filter(|p| !p.is_empty())
            .map(Into::into))
    }

    /// 仅项目空闲时读取目录。建立独立的短事务，避免文件遍历持有主会话锁。
    pub fn studio_capture(
        path: &Path,
        owner: &str,
        project_id: &str,
        root_run: &str,
    ) -> Result<(), AppError> {
        let mut store = Self::open(path)?;
        let state = store.dispatch_snapshot()?;
        let session = session(&state, owner)?;
        if session.project_id != project_id || !store.studio_tracking(project_id)?.enabled {
            return Ok(());
        }
        let result = (|| {
            let row=store.connection.query_row("SELECT substr(text,1,72) FROM chat_entries WHERE run_id=?1 AND role='user' AND session_id=?2",
                params![root_run,owner],|r|r.get::<_,String>(0)).optional()?;
            let Some(title) = row else { return Ok(()) };
            let moment = Moment::manual(
                &store,
                session,
                &project(&state, project_id)?.path,
                &title,
                "automatic",
            )?;
            if moment.run.as_deref() != Some(root_run) {
                return Ok(());
            }
            let tx = store
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if idle(&tx, project_id).is_err()
                || !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM studio_tracking WHERE project=?1)",
                    [project_id],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Ok(());
            }
            let latest = Store::snapshot_from(&tx)?;
            if !latest
                .sessions
                .iter()
                .any(|s| s.id == owner && !s.archived && s.project_id == project_id)
            {
                return Ok(());
            }
            let last: String = tx.query_row(
                "SELECT id FROM chat_runs WHERE session_id=?1 ORDER BY rowid DESC LIMIT 1",
                [owner],
                |r| r.get(0),
            )?;
            if last != root_run {
                return Ok(());
            }
            moment.save(&tx, owner, project_id)?;
            tx.execute(
                "UPDATE studio_tracking SET error=NULL WHERE project=?1",
                [project_id],
            )?;
            tx.commit()?;
            Ok::<_, AppError>(())
        })();
        if let Err(e) = &result {
            store.connection.execute(
                "UPDATE studio_tracking SET error=?1 WHERE project=?2",
                params![e.message, project_id],
            )?;
        }
        result
    }

    pub(super) fn studio_history(
        &self,
        owner: &Session,
        before: Option<u32>,
    ) -> Result<StudioResult, AppError> {
        let mut stmt=self.connection.prepare("SELECT r.id,r.rowid,
        coalesce((SELECT substr(text,1,200) FROM chat_entries WHERE run_id=r.id AND role='user' LIMIT 1),''),
        (SELECT at FROM run_trace WHERE run_id=r.id ORDER BY sequence LIMIT 1)
        FROM chat_runs r WHERE r.session_id=?1 AND (?2 IS NULL OR r.rowid<?2) AND r.payload->>'$.projectId'=?3
        ORDER BY r.rowid DESC LIMIT 33")?;
        let mut rows = stmt.query(params![owner.id, before, owner.project_id])?;
        let usage = self.session_usage(&owner.id)?;
        let mut runs = vec![];
        let mut next = None;
        while let Some(row) = rows.next()? {
            if runs.len() == 32 {
                next = runs.last().map(|r: &StudioRun| r.sequence);
                break;
            }
            let id: String = row.get(0)?;
            let run = self.chat_run(&id)?.ok_or_else(invalid)?;
            let mut edits=self.connection.prepare("SELECT DISTINCT path FROM chat_file_edits WHERE run_id IN (
                SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1) ORDER BY path LIMIT 200")?;
            let paths = edits
                .query_map([&id], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let u = usage.requests.iter().find(|q| q.run_id == id);
            runs.push(StudioRun {
                run_id: id,
                sequence: row.get(1)?,
                title: row.get(2)?,
                at: row.get(3)?,
                status: run.status,
                model: run.resolved_model.map_or(run.member.name, |m| m.model_id),
                paths,
                tokens: u.and_then(|q| q.counts.total),
                elapsed_ms: u.and_then(|q| q.elapsed_ms),
                partial: u.is_some_and(|q| q.partial_tokens || q.partial_time),
            });
        }
        Ok(StudioResult::History {
            runs,
            tracking: self.studio_tracking(&owner.project_id)?,
            next,
        })
    }

    pub(super) fn studio_replay(
        &self,
        owner: &Session,
        root: &str,
        after: u32,
    ) -> Result<StudioResult, AppError> {
        let run = self.chat_run(root)?.ok_or_else(invalid)?;
        if run.session_id != owner.id || run.project_id != owner.project_id || run.peer.is_some() {
            return Err(invalid());
        }
        // 仅回放工具公开标签和阶段，避免将终端原文、私人提示或工具参数暴露给外部客户端。
        let mut stmt = self.connection.prepare(
            r#"SELECT t.sequence,t.run_id,t.at,r.payload->>'$.member.name',
            json_extract(t.kind,'$'), CASE WHEN t.kind='"activity"' THEN
                coalesce(t.detail->>'$.label','') || ' · ' || coalesce(t.detail->>'$.phase','')
            ELSE substr(t.detail,1,2000) END
            FROM run_trace t JOIN chat_runs r ON r.id=t.run_id WHERE t.sequence>?2
            AND t.run_id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1)
            AND t.kind IN ('"started"','"tool"','"activity"','"summary"','"finished"')
            ORDER BY t.sequence LIMIT 101"#,
        )?;
        let mut events = stmt
            .query_map(params![root, after], |r| {
                Ok(StudioEvent {
                    sequence: r.get(0)?,
                    run_id: r.get(1)?,
                    at: r.get(2)?,
                    member: r.get(3)?,
                    kind: r.get(4)?,
                    detail: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let next = if events.len() > 100 {
            events.pop();
            events.last().map(|e| e.sequence)
        } else {
            None
        };
        Ok(StudioResult::Replay { events, next })
    }
}
