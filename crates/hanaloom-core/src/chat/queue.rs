//! 待发内容独立于聊天记录、团队工具和模型上下文。确认插入与正常续聊都在落库时消费同一条消息。
use super::{ChatStart, load_run};
use crate::{AppError, Snapshot, Store, TaskMode, work::latest_request};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chat_queue (
    sequence INTEGER PRIMARY KEY, session_id TEXT NOT NULL, root TEXT NOT NULL,
    request_id TEXT UNIQUE NOT NULL, text TEXT NOT NULL, epoch INTEGER, error TEXT
);
CREATE INDEX IF NOT EXISTS chat_queue_session ON chat_queue(session_id,sequence) WHERE text<>'';";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum QueueAction {
    Enqueue,
    Insert,
    Send,
    Remove,
}

#[derive(Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueEdit {
    pub action: QueueAction,
    pub session_id: String,
    pub root: String,
    pub request_id: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub request_id: String,
    pub root: String,
    pub text: String,
    pub external: bool,
    pub error: Option<String>,
    #[serde(skip)]
    #[ts(skip)]
    pub epoch: Option<u64>,
}

fn changed() -> AppError {
    AppError::new("queue_changed", "待发消息或团队状态已变化，请刷新后查看。")
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<QueuedMessage> {
    let epoch = r.get::<_, Option<i64>>(3)?.map(|v| v as u64);
    Ok(QueuedMessage {
        request_id: r.get(0)?,
        root: r.get(1)?,
        text: r.get(2)?,
        external: epoch.is_some(),
        epoch,
        error: r.get(4)?,
    })
}

fn completed(db: &Connection, session: &str, root: &str) -> Result<bool, AppError> {
    Ok(latest_request(db, session)?.as_deref() == Some(root)
        && db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM chat_runs WHERE status<>'completed'
             AND id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1))",
            [root],
            |r| r.get::<_, bool>(0),
        )?)
}

pub(crate) fn ensure_unqueued(db: &Connection, request: &str) -> Result<(), AppError> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_queue WHERE request_id=?1)",
        [request],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(changed());
    }
    Ok(())
}

pub(crate) fn consume(
    db: &Connection,
    session: &str,
    root: &str,
    request: &str,
    text: &str,
    epoch: Option<u64>,
) -> Result<(), AppError> {
    if db.execute(
        "DELETE FROM chat_queue WHERE session_id=?1 AND root=?2 AND request_id=?3 AND text=?4 AND epoch IS ?5",
        params![session,root,request,text,epoch.map(|v|v as i64)],
    )? != 1 {
        return Err(changed());
    }
    Ok(())
}

pub(super) fn claim_turn(
    db: &Connection,
    state: &Snapshot,
    input: &ChatStart,
    root: &str,
    epoch: Option<u64>,
    manual: bool,
) -> Result<(), AppError> {
    let session = &input.session.id;
    if let Some(epoch) = epoch {
        crate::mcp::authorize_send(db, state, input, epoch, &[])?;
    }
    if !state.sessions.contains(&input.session)
        || state
            .task(session)
            .is_none_or(|t| t.mode == TaskMode::Single)
        || load_run(db, root)?
            .is_none_or(|r| r.session_id != *session || r.project_id != input.session.project_id)
        || !input.image_ids.is_empty()
        || input.retry_of.is_some()
    {
        return Err(changed());
    }
    if !manual {
        let first: String = db
            .query_row(
                "SELECT request_id FROM chat_queue WHERE session_id=?1 AND root=?2
                 AND text<>'' ORDER BY sequence LIMIT 1",
                params![session, root],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(changed)?;
        if first != input.request_id || !completed(db, session, root)? {
            return Err(changed());
        }
    }
    consume(db, session, root, &input.request_id, &input.text, epoch)?;
    if !manual {
        // 只有正常结束的链条才向前推进。手动处理一条暂停消息不会重启其余内容。
        db.execute(
            "UPDATE chat_queue SET root=?3 WHERE session_id=?1 AND root=?2 AND text<>''",
            params![session, root, input.request_id],
        )?;
    }
    Ok(())
}

impl Store {
    pub(super) fn queued_messages(
        &self,
        session: &str,
    ) -> Result<Option<Vec<QueuedMessage>>, AppError> {
        let mut stmt = self.connection.prepare_cached(
            "SELECT request_id,root,text,epoch,error FROM chat_queue WHERE session_id=?1 AND text<>'' ORDER BY sequence",
        )?;
        let items = stmt
            .query_map([session], row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((!items.is_empty()).then_some(items))
    }

    /// 外部客户端只能处理当前授权下自己排入的消息。桌面用户可以移除任何待发消息。
    pub fn edit_queue(
        &mut self,
        edit: &QueueEdit,
        external: Option<(u64, u32)>,
    ) -> Result<bool, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let epoch = external.map(|v| v.0);
        if let Some(epoch) = epoch {
            crate::mcp::check_epoch(&tx, epoch)?;
        }
        let QueueEdit {
            action,
            session_id: session,
            root,
            request_id: request,
            text,
        } = edit;
        let text = text.trim();
        if uuid::Uuid::parse_str(request).is_err()
            || text.chars().count() > 20_000
            || (*action == QueueAction::Enqueue) == text.is_empty()
        {
            return Err(AppError::new(
                "invalid_message",
                "排队时请填写不超过 20,000 字的正文。操作已有消息时只需指定消息编号。",
            ));
        }
        let existing = tx
            .query_row(
                "SELECT session_id,root,text,epoch FROM chat_queue WHERE request_id=?1",
                [request],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<i64>>(3)?.map(|v| v as u64),
                    ))
                },
            )
            .optional()?;
        if let Some((sid, prior, body, owner)) = existing {
            if sid != *session || (epoch.is_some() && owner != epoch) {
                return Err(changed());
            }
            if body.is_empty() || (*action == QueueAction::Enqueue && body == text && epoch == owner) {
                return Ok(false);
            }
            if prior != *root || *action == QueueAction::Enqueue {
                return Err(changed());
            }
        } else if *action != QueueAction::Enqueue || tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE id=?1) OR EXISTS(
             SELECT 1 FROM agent_messages WHERE root_run=?2 AND sender='@user' AND body->>'$.request'=?1)",
            params![request, root],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        let state = Self::dispatch_snapshot_from(&tx, self.dispatch_cache.get_mut().as_ref())?;
        if external.is_some_and(|(_, rev)| rev != state.revision) {
            return Err(AppError::new("conflict", "会话已更新，请核对后再发送。"));
        }
        match action {
            QueueAction::Enqueue => {
                let run = load_run(&tx, root)?.ok_or_else(changed)?;
                if run.session_id != *session
                    || run.peer.is_some()
                    || state.task(session).is_none_or(|t| {
                        t.mode == TaskMode::Single
                            || t.start_members.first() != Some(&run.member.id)
                    })
                    || !state
                        .sessions
                        .iter()
                        .any(|s| s.id == *session && !s.archived && s.project_id == run.project_id)
                    || latest_request(&tx, session)?.as_ref() != Some(root)
                {
                    return Err(changed());
                }
                crate::library::ensure_session_open(&tx, &state, session)?;
                tx.execute("INSERT INTO chat_queue(session_id,root,request_id,text,epoch) VALUES(?1,?2,?3,?4,?5)",
                    params![session,root,request,text,epoch.map(|v|v as i64)])?;
            }
            QueueAction::Remove => {
                // 清空正文，保留请求号，避免迟到的重传把已移除的内容重新排入。
                tx.execute(
                    "UPDATE chat_queue SET text='',error=NULL WHERE request_id=?1",
                    [request],
                )?;
            }
            QueueAction::Send | QueueAction::Insert => {}
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn next_queued(
        &self,
        session: &str,
        root: &str,
        request: Option<&str>,
    ) -> Result<Option<QueuedMessage>, AppError> {
        let item = self
            .connection
            .prepare_cached(
                "SELECT request_id,root,text,epoch,error FROM chat_queue
                 WHERE session_id=?1 AND root=?2 AND text<>''
                 AND (?3 IS NULL OR request_id=?3) ORDER BY sequence LIMIT 1",
            )?
            .query_row(params![session, root, request], row)
            .optional()?;
        if request.is_none() && item.is_some() && !completed(&self.connection, session, root)? {
            return Ok(None);
        }
        Ok(item)
    }

    pub fn queue_failed(&self, request: &str, message: &str) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE chat_queue SET error=?2 WHERE text<>'' AND root=(
               SELECT root FROM chat_queue WHERE request_id=?1 AND text<>'')",
            params![request, message],
        )?;
        Ok(())
    }
}
