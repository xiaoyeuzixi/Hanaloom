use super::{ChatRun, ChatStart, ChatStatus, load_run};
use crate::{AppError, Snapshot, Store};
use rusqlite::{Connection, OptionalExtension, params};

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
