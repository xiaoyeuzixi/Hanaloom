//! 用户插话沿用原运行、项目和成员。保存收件范围与接回已交付成员在同一事务完成。
use super::unavailable;
use crate::{
    AppError, ChatRun, ChatStarted, ChatStatus, Snapshot, Store,
    chat::{available_runs, load_run, run_from_row, save_run},
    storage::storage_error,
};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{collections::BTreeMap, sync::Arc};

pub struct FeedbackDelivery {
    pub sequence: u32,
    pub active: Vec<String>,
    pub resumed: Vec<ChatStarted>,
}

fn resume(
    db: &Connection,
    state: &Arc<Snapshot>,
    mut run: ChatRun,
    sequence: u32,
) -> Result<ChatStarted, AppError> {
    if run.review_pause.is_some() || run.resumed_at.is_some_and(|last| last >= sequence) {
        return Err(unavailable());
    }
    crate::validate_members(std::slice::from_ref(&run.member), state)?;
    run.status = ChatStatus::Running;
    run.message = "正在接收用户补充…".into();
    run.wake_after = db.query_row(
        "SELECT max(sequence) FROM chat_entries WHERE run_id=?1",
        [&run.id],
        |r| r.get(0),
    )?;
    run.resumed_at = Some(sequence);
    save_run(db, &run)?;
    Ok(ChatStarted {
        run,
        snapshot: state.clone(),
        created: true,
    })
}

pub(super) fn delivery(
    db: &Connection,
    state: &Arc<Snapshot>,
    source: ChatRun,
    hosted: bool,
    resume_completed: bool,
) -> Result<FeedbackDelivery, AppError> {
    let mut receipt = FeedbackDelivery {
        sequence: db.last_insert_rowid() as u32,
        active: Vec::new(),
        resumed: Vec::new(),
    };
    let mut targets = vec![source];
    if !hosted {
        let mut stmt = db.prepare_cached(
            "SELECT r.payload FROM agent_links a JOIN chat_runs r ON r.id=a.run_id
             WHERE a.root_run=?1 AND r.status IN ('running','completed') ORDER BY a.rowid",
        )?;
        let peers = stmt
            .query_map([&targets[0].id], run_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        targets.extend(peers);
    }
    if resume_completed
        && targets
            .iter()
            .filter(|r| r.status == ChatStatus::Completed)
            .count()
            > available_runs(db, state.max_concurrent_runs)?
    {
        return Err(AppError::new(
            "busy",
            "可用运行名额不足，未发送补充。请稍后再试。",
        ));
    }
    for run in targets {
        match run.status {
            ChatStatus::Running => receipt.active.push(run.id),
            ChatStatus::Completed if resume_completed => {
                receipt
                    .resumed
                    .push(resume(db, state, run, receipt.sequence)?)
            }
            ChatStatus::Completed => (),
            _ if hosted => {
                return Err(AppError::new(
                    "host_unavailable",
                    "主持人已停止或运行失败，未向其他成员转发。",
                ));
            }
            _ => (),
        }
    }
    Ok(receipt)
}

impl Store {
    /// CLI 已返回但未取到刚到的原话。仍在原运行内接续，不创建任务或消耗唤醒次数。
    pub fn resume_pending_feedback(
        &mut self,
        id: &str,
        sequence: u32,
    ) -> Result<ChatStarted, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let run = load_run(&tx, id)?
            .filter(|r| r.status == ChatStatus::Running)
            .ok_or_else(unavailable)?;
        let addressed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_messages WHERE root_run=?1 AND sequence=?2
             AND sender='@user' AND (recipient='@team' OR (?3 AND recipient='@host')))",
            params![run.root_run(), sequence, run.peer.is_none()],
            |r| r.get(0),
        )?;
        if !addressed {
            return Err(unavailable());
        }
        let state = Self::dispatch_snapshot_from(&tx, self.dispatch_cache.get_mut().as_ref())?;
        crate::library::ensure_session_open(&tx, &state, run.root_session())?;
        let started = resume(&tx, &state, run, sequence)?;
        tx.commit()?;
        Ok(started)
    }

    pub(crate) fn chat_supplements(
        &self,
        ids: &[&str],
    ) -> Result<Option<BTreeMap<String, Vec<crate::ChatSupplement>>>, AppError> {
        let mut stmt = self.connection.prepare_cached(
            "SELECT m.root_run,m.body->>'$.text',m.sequence,m.recipient='@host' FROM json_each(?1) j JOIN agent_messages m ON m.root_run=j.value
             WHERE m.sender='@user' AND m.recipient IN ('@team','@host') ORDER BY m.sequence",
        )?;
        let mut rows = stmt.query([serde_json::to_string(ids).map_err(storage_error)?])?;
        let mut items = BTreeMap::<String, Vec<crate::ChatSupplement>>::new();
        while let Some(row) = rows.next()? {
            items
                .entry(row.get(0)?)
                .or_default()
                .push(crate::ChatSupplement {
                    text: row.get(1)?,
                    sequence: row.get(2)?,
                    host_only: row.get(3)?,
                });
        }
        Ok((!items.is_empty()).then_some(items))
    }
}
