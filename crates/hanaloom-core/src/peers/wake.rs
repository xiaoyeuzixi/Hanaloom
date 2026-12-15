//! 显式唤醒只延续原成员的工作，保留同一个收件箱、回执和变更归属。
use super::{AgentSignalKind, running, signal, unavailable};
use crate::{
    AppError, ChatRun, ChatStarted, ChatStatus, Snapshot, Store, TaskMode, TraceKind,
    chat::{check_capacity, ensure_idle, load_run, save_run},
    inspection::trace,
    storage::storage_error,
};
use rusqlite::{TransactionBehavior, params};

pub const MAX_AGENT_WAKES: u8 = 5;

/// 同一次唤醒后的交付只有一条回执，读取和申请返工共用这一判定。
pub(super) const RECEIVED: &str = "SELECT EXISTS(SELECT 1 FROM agent_signals sig
          JOIN chat_runs c ON c.id=sig.target_run AND c.status='running'
          WHERE sig.root_run=?1 AND sig.source_run=?2 AND sig.target_run=?3 AND sig.kind='\"result\"'
          AND sig.sequence>coalesce((SELECT max(sequence) FROM agent_signals WHERE root_run=?1
            AND target_run=?2 AND kind='\"wake\"'),0))";

pub(super) fn received(
    query: &mut rusqlite::CachedStatement<'_>,
    caller: &str,
    target: &ChatRun,
) -> Result<bool, AppError> {
    query
        .query_row(params![target.root_run(), target.id, caller], |row| {
            row.get(0)
        })
        .map_err(storage_error)
}

impl ChatRun {
    // 首位成员还可能有后续私聊。拒绝跨越新回合，避免把新的私聊作为原团队上下文。
    fn has_newer_run(&self, db: &rusqlite::Connection) -> Result<bool, AppError> {
        db.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE session_id=?1 AND rowid>(SELECT rowid FROM chat_runs WHERE id=?2))",
        )?.query_row(params![self.session_id, self.id], |row| row.get(0)).map_err(storage_error)
    }

    /// 仅在同一事务已核实回执后调用。真正唤醒时还会重新检查最新回执。
    pub(super) fn fixable(
        &self,
        db: &rusqlite::Connection,
        state: &Snapshot,
    ) -> Result<bool, AppError> {
        Ok(self.status == ChatStatus::Completed
            && self.review_pause.is_none()
            && self.wake_count.unwrap_or_default() < MAX_AGENT_WAKES
            && super::team_round(db, state, self.root_session(), self.root_run())?
            && state.task(self.root_session()).is_some_and(|task| {
                matches!(task.mode, TaskMode::Create | TaskMode::Swarm)
                    && task.host_id.as_deref().unwrap_or_default() != self.member.id
            })
            && !self.has_newer_run(db)?)
    }

    pub fn wake_available(&self) -> bool {
        self.review_pause.is_none()
            && (self.status == ChatStatus::Interrupted
                || (self.status == ChatStatus::Failed && self.model_connection_failed))
            && self.wake_count.unwrap_or_default() < MAX_AGENT_WAKES
    }

    /// 只允许同组成员邀请尚未表态就离开的讨论者。反对是已表态，不能通过反复唤醒催票。
    pub fn can_rejoin_review(&self, plan: &crate::TeamPlan) -> bool {
        self.status == ChatStatus::Completed
            && self.wake_count.unwrap_or_default() < MAX_AGENT_WAKES
            && !plan.unanimous
            && plan.members.iter().any(|member| {
                member.run_id == self.id && !member.agreed && member.objection.is_none()
            })
    }

    fn check_wake(
        &self,
        db: &rusqlite::Connection,
        state: &Snapshot,
        sender: &ChatRun,
        issue: Option<&str>,
    ) -> Result<(), AppError> {
        if self.id == sender.id
            || self.root_run() != sender.root_run()
            || self.project_id != sender.project_id
            || !super::team_round(db, state, self.root_session(), self.root_run())?
        {
            return Err(unavailable());
        }
        if self.wake_count.unwrap_or_default() >= MAX_AGENT_WAKES {
            return Err(AppError::new(
                "wake_limit",
                "该成员已用完本次任务的 5 次唤醒机会。",
            ));
        }
        if let Some(issue) = issue {
            if issue.trim().is_empty()
                || issue.chars().count() > 20_000
                || !received(&mut db.prepare_cached(RECEIVED)?, &sender.id, self)?
                || !self.fixable(db, state)?
            {
                return Err(AppError::new(
                    "fix_unavailable",
                    "请先取回该成员的最新制作结果，再附上具体缺陷和复现方法。已停止或未交付的成员不会启动。",
                ));
            }
            return Ok(());
        }
        let review = self.status == ChatStatus::Completed
            && super::review_plan(db, self.root_run(), state)?
                .is_some_and(|plan| self.can_rejoin_review(&plan));
        if !self.wake_available() && !review {
            return Err(AppError::new(
                "wake_unavailable",
                "仅可唤醒连接故障、异常中断或尚未对当前方案表态就离开的队友。已停止的成员不会重启。",
            ));
        }
        Ok(())
    }
}

impl Store {
    pub fn can_request_fix(&self, caller: &str, target: &ChatRun) -> Result<bool, AppError> {
        Ok(caller != target.id
            && received(
                &mut self.connection.prepare_cached(RECEIVED)?,
                caller,
                target,
            )?
            && target.fixable(&self.connection, self.dispatch_snapshot()?.as_ref())?)
    }

    pub fn wake_target(&self, caller: &str, agent: &str) -> Result<ChatRun, AppError> {
        self.wake_target_for(caller, agent, None)
    }

    pub fn wake_target_for(
        &self,
        caller: &str,
        agent: &str,
        issue: Option<&str>,
    ) -> Result<ChatRun, AppError> {
        let sender = running(&self.connection, caller)?;
        let target = self.resolve_target(&sender, agent)?;
        target.check_wake(
            &self.connection,
            self.dispatch_snapshot()?.as_ref(),
            &sender,
            issue,
        )?;
        Ok(target)
    }

    /// 以读取到的唤醒次数做并发校验。准备期间即使别的成员已唤醒又失败，也不得补发。
    pub fn wake_agent(
        &mut self,
        caller: &str,
        expected: &ChatRun,
        revision: u32,
    ) -> Result<ChatStarted, AppError> {
        self.wake_agent_for(caller, expected, revision, None)
    }

    pub fn wake_agent_for(
        &mut self,
        caller: &str,
        expected: &ChatRun,
        revision: u32,
        issue: Option<&str>,
    ) -> Result<ChatStarted, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = Self::dispatch_snapshot_from(&tx, self.dispatch_cache.get_mut().as_ref())?;
        let sender = running(&tx, caller)?;
        let mut target = load_run(&tx, &expected.id)?.ok_or_else(unavailable)?;
        target.check_wake(&tx, &state, &sender, issue)?;
        if target.wake_count != expected.wake_count
            || target.status != expected.status
            || state.revision != revision
            || target.member != expected.member
            || target.project_id != expected.project_id
        {
            return Err(AppError::new(
                "wake_changed",
                "成员状态或设置已经变化，请重新查看队友状态。",
            ));
        }
        let root = target.root_session();
        if !state
            .tasks
            .iter()
            .any(|task| task.session_id == root && task.mode != TaskMode::Single)
            || !state.sessions.iter().any(|session| {
                session.id == root && !session.archived && session.project_id == target.project_id
            })
            || !state.desktop_tools.hanaloom_tools
        {
            return Err(unavailable());
        }
        crate::library::ensure_session_open(&tx, &state, root)?;
        crate::validate_members(std::slice::from_ref(&target.member), &state)?;
        check_capacity(&tx, state.max_concurrent_runs)?;
        ensure_idle(&tx, &target.session_id)?;
        if issue.is_none() && target.has_newer_run(&tx)? {
            return Err(unavailable());
        }
        let count = target.wake_count.unwrap_or_default() + 1;
        let label = if let Some(issue) = issue {
            tx.execute(
                "INSERT INTO agent_messages(root_run,sender,recipient,body) VALUES(?1,?2,?3,?4)",
                params![
                    target.root_run(),
                    sender.session_id,
                    target.session_id,
                    issue.trim()
                ],
            )?;
            format!(
                "{} 请求修复交付问题 · {count}/{MAX_AGENT_WAKES}",
                sender.member.name
            )
        } else {
            format!(
                "{} 唤醒了本成员 · {count}/{MAX_AGENT_WAKES}",
                sender.member.name
            )
        };
        target.status = ChatStatus::Running;
        target.wake_after = tx.query_row(
            "SELECT max(sequence) FROM chat_entries WHERE run_id=?1",
            [&target.id],
            |row| row.get(0),
        )?;
        target.message = label.clone();
        target.model_connection_failed = false;
        target.wake_count = Some(count);
        save_run(&tx, &target)?;
        trace(&tx, &target.id, TraceKind::Tool, &label)?;
        signal(
            &tx,
            target.root_run(),
            caller,
            &target.id,
            AgentSignalKind::Wake,
        )?;
        tx.commit()?;
        Ok(ChatStarted {
            snapshot: state,
            run: target,
            created: true,
        })
    }
}
