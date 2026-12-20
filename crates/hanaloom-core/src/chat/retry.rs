use super::{
    ChatRun, ChatStart, ChatStarted, ChatStatus, RecentContext, load_run, save_run, storage_error,
};
use crate::{AppError, Snapshot, Store, TraceKind, UsageModel, storage::commit_snapshot};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::sync::Arc;

pub(super) fn unavailable() -> AppError {
    AppError::new(
        "retry_unavailable",
        "只能在原项目重试当前会话最后一条未完成的消息，请刷新后确认。",
    )
}

/// 只引用原消息已认领的图片。准备 CLI 和登记运行之间没有暂存文件或待清理的写入。
fn source(
    db: &Connection,
    state: &Snapshot,
    input: &ChatStart,
    author: Option<&str>,
) -> Result<(ChatRun, String), AppError> {
    let id = input.retry_of.as_deref().ok_or_else(unavailable)?;
    let run = load_run(db, id)?.ok_or_else(unavailable)?;
    if !matches!(
        run.status,
        ChatStatus::Failed | ChatStatus::Interrupted | ChatStatus::Cancelled
    ) || run.session_id != input.session.id
        || run.project_id != input.session.project_id
        || input.session.members.len() != 1
        || !state
            .sessions
            .iter()
            .any(|s| s.id == run.session_id && s.project_id == run.project_id && !s.archived)
    {
        return Err(unavailable());
    }
    // 已登记的同号请求只允许回读。新请求即使在另一个窗口提交，也不能越过更新的消息。
    let text = db.query_row(
        "SELECT e.text FROM chat_entries e LEFT JOIN mcp_message_origins o USING(sequence)
         WHERE e.run_id=?1 AND e.role='user' AND o.grant_id IS ?3
         AND (e.sequence=(SELECT max(sequence) FROM chat_entries WHERE session_id=?2 AND role='user')
           OR EXISTS(SELECT 1 FROM chat_runs WHERE id=?4 AND payload->>'$.retryOf'=?1))",
        params![id,run.session_id,author,input.request_id], |row| row.get::<_,String>(0),
    ).optional()?.ok_or_else(unavailable)?;
    crate::browser::require_retry_ready(db, id)?;
    Ok((run, text))
}

pub(super) fn verify(
    db: &Connection,
    state: &Snapshot,
    input: &ChatStart,
    author: Option<&str>,
) -> Result<ChatRun, AppError> {
    let (run, text) = source(db, state, input, author)?;
    if input.text != text || !run.images.iter().map(|i| &i.id).eq(&input.image_ids) {
        return Err(unavailable());
    }
    Ok(run)
}

impl Store {
    /// 重试只复用原消息和图片，权限和模型按本次请求重新校验。
    pub fn prepare_chat_retry(
        &mut self,
        input: &mut ChatStart,
        author: Option<&str>,
    ) -> Result<(), AppError> {
        if !input.text.is_empty() || !input.image_ids.is_empty() {
            return Err(unavailable());
        }
        let state = self.dispatch_snapshot()?;
        let (run, text) = source(&self.connection, &state, input, author)?;
        input.text = text;
        input.image_ids = run.images.into_iter().map(|i| i.id).collect();
        Ok(())
    }

    /// 重试只带入首次尝试之前的历史，避免将同一要求重复发给模型。
    pub fn retry_context(&self, input: &ChatStart, external: bool) -> Result<String, AppError> {
        self.read_chat_context(
            &input.session.id,
            u32::MAX,
            external.then_some(input.session.project_id.as_str()),
            super::HISTORY_BUDGET,
            input.retry_of.as_deref(),
        )
    }
}

impl ChatRun {
    pub fn session_retry_count(&self) -> usize {
        self.session_retries.len()
    }
}

// 以整次实际参与的运行做校验。主持人可能已交付，也可能在有成员报错后被用户停止。
// 准备 CLI 前和登记时均检查一次，不能在两次检查之间越过新消息、改动权限或重复启动。
fn task_members(
    db: &Connection,
    state: &Snapshot,
    input: &ChatStart,
    epoch: Option<u64>,
) -> Result<(ChatRun, Vec<ChatRun>), AppError> {
    let id = input.retry_of.as_deref().ok_or_else(unavailable)?;
    let session = &input.session.id;
    let root = load_run(db, id)?.ok_or_else(unavailable)?;
    if let Some(epoch) = epoch {
        crate::mcp::authorize_send(db, state, input, epoch, &[])?;
        let external: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_entries e JOIN mcp_message_origins o USING(sequence)
             WHERE e.run_id=?1 AND e.role='user' AND o.grant_id='local-mcp')",
            [id],
            |r| r.get(0),
        )?;
        if !external {
            return Err(unavailable());
        }
    }
    let task = state.task(session).ok_or_else(unavailable)?;
    if !input.text.is_empty()
        || !input.image_ids.is_empty()
        || uuid::Uuid::parse_str(&input.request_id).is_err()
        || root.peer.is_some()
        || root.session_id != *session
        || root.project_id != input.session.project_id
        || !state.sessions.contains(&input.session)
        || input.session.members.as_slice() != std::slice::from_ref(&root.member)
        || crate::work::latest_request(db, session)?.as_deref() != Some(id)
        || load_run(db, &input.request_id)?.is_some()
    {
        return Err(unavailable());
    }
    crate::library::ensure_session_open(db, state, session)?;
    let mut runs = vec![root.clone()];
    runs.extend(crate::peers::on_page(db, &[id])?);
    if runs
        .iter()
        .any(|r| r.session_retries.contains(&input.request_id))
    {
        return Ok((root, Vec::new()));
    }
    if state.revision != input.expected_revision {
        return Err(AppError::new("conflict", "会话已更新，请核对后再发送。"));
    }
    super::queue::ensure_unqueued(db, &input.request_id)?;
    crate::work::ensure_discussion_idle(db, session)?;
    let plan = crate::peers::review_plan(db, id, state)?;
    runs.retain(|r| {
        match r.status {
            ChatStatus::Failed | ChatStatus::Interrupted | ChatStatus::Cancelled => true,
            ChatStatus::Paused => !plan.as_ref().is_some_and(|p| p.unanimous),
            // 进程正常退出不代表完成复核。已明确同意或提出异议的成员无需重复表态。
            ChatStatus::Completed => plan.as_ref().is_some_and(|p| {
                !p.unanimous
                    && p.members
                        .iter()
                        .any(|m| m.run_id == r.id && !m.agreed && m.objection.is_none())
            }),
            _ => false,
        }
    });
    if runs.is_empty() {
        return Err(unavailable());
    }
    if runs.len() > super::available_runs(db, state.max_concurrent_runs)? {
        return Err(AppError::new(
            "busy",
            "可用名额不足，暂时无法继续团队任务。",
        ));
    }
    for run in &runs {
        if run.root_session() != session
            || run.root_run() != id
            || run.project_id != root.project_id
            || (task.mode.read_only() && run.member.permission != crate::PermissionMode::ReadOnly)
            || !crate::permits_project_mode(
                &run.member.runtime.0,
                &run.member.permission,
                !run.project_id.is_empty(),
            )
        {
            return Err(unavailable());
        }
        crate::browser::require_retry_ready(db, &run.id)?;
        crate::validate_members(std::slice::from_ref(&run.member), state)?;
        if state
            .tool_operations
            .iter()
            .any(|op| !op.finished && op.runtime_id == run.member.runtime.0)
        {
            return Err(AppError::new(
                "tool_busy",
                "此工具正在安装、更新或卸载，请等待完成。",
            ));
        }
    }
    Ok((root, runs))
}

impl Store {
    pub fn task_retry_members(
        &self,
        input: &ChatStart,
        epoch: Option<u64>,
    ) -> Result<Vec<ChatRun>, AppError> {
        let state = self.dispatch_snapshot()?;
        Ok(task_members(&self.connection, &state, input, epoch)?.1)
    }

    /// 恢复的是该成员能看到的记录。草稿、未发送的队列、其他人的私信和工具参数不进入模型。
    pub fn task_retry_input(
        &self,
        run: &ChatRun,
        revision: u32,
    ) -> Result<(ChatStart, String), AppError> {
        let db = &self.connection;
        let state = self.dispatch_snapshot()?;
        let task = state.task(run.root_session()).ok_or_else(unavailable)?;
        let host = task.host_id.as_deref() == Some(&run.member.id);
        let original: String = db.query_row(
            "SELECT text FROM chat_entries WHERE run_id=?1 AND role='user' ORDER BY sequence LIMIT 1",
            [&run.id], |r| r.get(0),
        )?;
        let note = db.query_row(
            "SELECT sequence,body->>'$.text' FROM agent_messages
             WHERE root_run=?1 AND sender='@user' AND (recipient='@team' OR (?2 AND recipient='@host'))
             ORDER BY sequence DESC LIMIT 1",
            params![run.root_run(), host],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        ).optional()?;
        let (latest, text, first) = match note {
            Some((seq, note)) => (seq, note, format!("\n[user]\n{original}\n")),
            None => (0, original, String::new()),
        };
        let budget = super::HISTORY_BUDGET.saturating_sub(text.len() + first.len());
        let mut recent = RecentContext::new(String::new());
        recent.limit_to(budget);
        let mut omitted = 0;
        // 优先保留最近的本人进度。逐条读取，避免把长任务的全部历史、工具参数或报错送回模型。
        let mut steps = db.prepare_cached(
            "SELECT 'assistant',text FROM (
                SELECT text FROM chat_entries WHERE run_id=?1 AND role='assistant' ORDER BY sequence DESC)
             UNION ALL SELECT 'file',path FROM chat_file_edits WHERE run_id=?1 AND undone=0
             UNION ALL SELECT 'activity',label FROM (
                SELECT detail->>'$.label' AS label FROM run_trace
                WHERE run_id=?1 AND kind='\"activity\"'
                AND CASE WHEN json_valid(detail) THEN detail->>'$.phase' END='completed'
                ORDER BY sequence DESC LIMIT 12)",
        )?;
        let mut progress = steps.query([&run.id])?;
        while let Some(row) = progress.next()? {
            let label = row.get_ref(0)?.as_str().map_err(storage_error)?;
            if !recent.push(
                format!("\n[{label}]\n"),
                row.get_ref(1)?.as_str().map_err(storage_error)?,
            ) {
                omitted += 1;
            }
        }
        // 公开消息与私信使用同一递增序号。只读已发送的原文，不产生阅读回执或表态。
        let mut stmt = db.prepare_cached(
            "SELECT m.sender,m.recipient,CASE WHEN m.recipient IN ('@team','@host')
                THEN m.body->>'$.text' ELSE m.body END,m.sequence
             FROM agent_messages m WHERE m.root_run=?1 AND m.sequence<>?5 AND (
                (m.sender='@user' AND (m.recipient='@team' OR (?2 AND m.recipient='@host')))
                OR (NOT ?3 AND m.sender<>'@user' AND (m.recipient IN ('@team',?4) OR m.sender=?4)))
             ORDER BY m.sequence DESC",
        )?;
        let mut rows = stmt.query(params![
            run.root_run(),
            host,
            run.independent,
            run.session_id,
            latest
        ])?;
        while let Some(row) = rows.next()? {
            let sender: String = row.get(0)?;
            let recipient: String = row.get(1)?;
            let label = if sender == "@user" {
                "user".into()
            } else if recipient == "@team" {
                format!("team_chat #{} · {sender}", row.get::<_, u32>(3)?)
            } else {
                format!("agent_send · {sender} → {recipient}")
            };
            if !recent.push(
                format!("\n[{label}]\n"),
                row.get_ref(2)?.as_str().map_err(storage_error)?,
            ) {
                omitted += 1;
            }
        }
        let mut tail = recent.finish(omitted);
        // 公开分工已包含在原群聊正文中，只在那条消息超出预算时补回本人职责。
        if omitted > 0
            && !run.independent
            && let Some(role) = self.team_role(run)?
            && !tail.contains(&role)
        {
            tail.push_str(&format!("\n[team_chat · 分工]\n{role}\n"));
        }
        let keep = budget.saturating_sub(tail.len());
        let mut history = if task.mode == crate::TaskMode::Single {
            self.read_chat_context(
                &run.session_id,
                u32::MAX,
                Some(&run.project_id),
                keep,
                Some(&run.id),
            )?
        } else if run.root_run() != run.root_session() {
            self.team_context_with_limit(
                run.root_session(),
                &run.project_id,
                Some(run.root_run()),
                &run.member.id,
                None,
                keep,
            )?
        } else {
            String::new()
        };
        history.push_str(&first);
        history.push_str(&tail);
        Ok((
            ChatStart {
                session: crate::Session {
                    id: run.session_id.clone(),
                    title: run.member.name.clone(),
                    archived: false,
                    project_id: run.project_id.clone(),
                    members: vec![run.member.clone()],
                },
                request_id: run.id.clone(),
                expected_revision: revision,
                text,
                image_ids: run.images.iter().map(|i| i.id.clone()).collect(),
                retry_of: Some(run.id.clone()),
            },
            history,
        ))
    }

    /// 先备齐所有原模型，再原子恢复未交付者。原会话、收件箱、方案、排队内容和已交付者不变。
    pub fn retry_task(
        &mut self,
        input: &ChatStart,
        epoch: Option<u64>,
        prepared: &[(String, String, UsageModel)],
    ) -> Result<(ChatStarted, Vec<ChatRun>), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::dispatch_snapshot_from(&tx, self.dispatch_cache.get_mut().as_ref())?;
        let (mut root, mut runs) = task_members(&tx, &state, input, epoch)?;
        if runs.is_empty() {
            return Ok((
                ChatStarted {
                    run: root,
                    snapshot: state,
                    created: false,
                },
                runs,
            ));
        }
        if runs.len() != prepared.len() {
            return Err(unavailable());
        }
        for (run, (id, version, model)) in runs.iter_mut().zip(prepared) {
            if run.id != *id {
                return Err(unavailable());
            }
            if run.resolved_model.as_ref().is_some_and(|old| {
                old.provider_id != model.provider_id || old.model_id != model.model_id
            }) || run.member.model.as_ref().is_some_and(|old| {
                old.provider_id != model.provider_id || old.model_id != model.model_id
            }) || run.member.native_model.as_ref().is_some_and(|old| {
                old.profile_id != model.provider_id || old.model_id != model.model_id
            }) {
                return Err(AppError::new(
                    "model_mismatch",
                    "原模型已变化，未重试会话。请检查模型服务。",
                ));
            }
            run.runtime_version.clone_from(version);
            run.resolved_model = Some(model.clone());
            run.session_retries.push(input.request_id.clone());
            run.wake_after = tx.query_row(
                "SELECT max(sequence) FROM chat_entries WHERE run_id=?1",
                [&run.id],
                |r| r.get(0),
            )?;
            run.review_pause = None;
            run.browser_retry_at_ms = None;
            run.status = ChatStatus::Running;
            run.message = "正在重试会话…".into();
            save_run(&tx, run)?;
            crate::inspection::trace(&tx, &run.id, TraceKind::Tool, &run.message)?;
            if run.id == root.id {
                root.clone_from(run);
            }
        }
        commit_snapshot(&tx, Arc::make_mut(&mut state), "chat.retried")?;
        tx.commit()?;
        self.dispatch_cache.replace(Some(state.clone()));
        Ok((
            ChatStarted {
                run: root,
                snapshot: state,
                created: true,
            },
            runs,
        ))
    }
}
