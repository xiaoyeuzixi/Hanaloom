use crate::storage::{commit_snapshot, storage_error};
use crate::{AppError, Member, Session, Snapshot, Store};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use ts_rs::TS;
pub(crate) mod images;
pub(crate) mod queue;
mod retry;
pub use images::*;
pub use queue::{QueueAction, QueueEdit, QueuedMessage};

#[derive(Serialize, TS)]
pub struct DroppedAttachment {
    pub preview: Option<String>,
    pub name: String,
    pub body: String,
    pub directory: bool,
    pub reference: bool,
}

// 消息不放进全局配置快照；游标只向前增长，重连可补读而不会重播业务。
pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chat_runs (
    id TEXT PRIMARY KEY, session_id TEXT NOT NULL, status TEXT NOT NULL, payload TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS active_chat_runs ON chat_runs(session_id,id)
WHERE status IN ('running','cancelling');
CREATE INDEX IF NOT EXISTS chat_retries ON chat_runs(session_id,payload->>'$.retryOf')
WHERE payload->>'$.retryOf' IS NOT NULL;

CREATE TABLE IF NOT EXISTS chat_entries (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
    run_id TEXT NOT NULL, role TEXT NOT NULL, text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS chat_session_entries ON chat_entries(session_id, sequence);
CREATE INDEX IF NOT EXISTS chat_run_entries ON chat_entries(run_id, sequence);
CREATE TABLE IF NOT EXISTS chat_images (
    id TEXT PRIMARY KEY, run_id TEXT, name TEXT NOT NULL, mime TEXT NOT NULL, bytes BLOB NOT NULL,
    position INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS chat_image_run ON chat_images(run_id,position);
CREATE TABLE IF NOT EXISTS chat_file_edits (
    run_id TEXT NOT NULL, path TEXT NOT NULL, before_text TEXT, after_text TEXT,
    added INTEGER NOT NULL, removed INTEGER NOT NULL, undone INTEGER NOT NULL DEFAULT 0, workspace_ref TEXT,
    PRIMARY KEY(run_id,path)
);
";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ChatStatus {
    Running,
    Cancelling,
    Completed,
    Paused,
    Cancelled,
    Failed,
    Interrupted,
}

impl ChatStatus {
    pub fn active(&self) -> bool {
        matches!(self, Self::Running | Self::Cancelling)
    }
    /// 旧版将讨论暂停保存为失败。名单和完整运行必须对同一条记录给出相同状态。
    pub(crate) fn with_review_pause(self, paused: bool) -> Self {
        if paused && self == Self::Failed {
            Self::Paused
        } else {
            self
        }
    }
    fn key(&self) -> &str {
        match self {
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Completed => "completed",
            Self::Paused => "paused",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ChatRole {
    User,
    Followup,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatEntry {
    #[serde(default)]
    pub images: Vec<ChatImage>,
    #[serde(default)]
    pub external: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub citations: Option<Vec<crate::WebSource>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub paragraph_refs: Option<Vec<String>>,
    pub sequence: u32,
    pub run_id: String,
    pub role: ChatRole,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatRun {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retry_of: Option<String>,
    #[serde(default)]
    pub images: Vec<ChatImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub research: Option<crate::SearchEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub peer: Option<crate::AgentLink>,
    /// 启动时由任务决定。独立构思的关联只供用户查看进度，不能作为成员互访的授权。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(skip)]
    pub independent: bool,
    /// 仅新启动的团队续聊具有此标记，不能把旧版主成员的单独对话公开给队友。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_continuation: Option<bool>,
    /// 用户插话引起的接续独立计量，不占用成员故障唤醒次数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    pub resumed_at: Option<u32>,
    pub id: String,
    pub session_id: String,
    pub member: Member,
    pub project_id: String,
    pub runtime_version: String,
    #[serde(default)]
    pub resolved_model: Option<crate::UsageModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub browser_retry_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(skip)]
    pub(crate) model_connection_failed: bool,
    /// 同一任务成员的唤醒计数由所有队友共享，网络重连不占用它。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wake_count: Option<u8>,
    /// 唤醒前的最后一条记录仅用于恢复上下文，不再作为本次交付或进度。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    pub(crate) wake_after: Option<u32>,
    /// 讨论无法继续时保留原因。与用户手动停止分开，不能按网络故障唤醒。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review_pause: Option<String>,
    pub status: ChatStatus,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatSupplement {
    pub sequence: u32,
    pub host_only: bool,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatPage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queued: Option<Vec<QueuedMessage>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan: Option<crate::TeamPlan>,
    /// 仅供会话所有者回看。按根运行归组，不把插话当成新的任务或覆盖原始输入。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supplements: Option<std::collections::BTreeMap<String, Vec<ChatSupplement>>>,
    pub entries: Vec<ChatEntry>,
    pub runs: Vec<ChatRun>,
    pub active_run: Option<ChatRun>,
    pub next_cursor: Option<u32>,
    #[serde(default)]
    pub peers: Vec<ChatRun>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatStart {
    /// 显式重试使用新的请求号，原文和图片由存储层恢复。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retry_of: Option<String>,
    #[serde(default)]
    pub image_ids: Vec<String>,
    pub request_id: String,
    pub expected_revision: u32,
    pub session: Session,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatStarted {
    pub snapshot: Arc<Snapshot>,
    pub run: ChatRun,
    pub created: bool,
}

/// 发起源由入口构造，序列化的消息不能自称内部成员或受信外部客户端。
#[derive(Clone, Copy)]
pub enum RunOrigin<'a> {
    User,
    /// 用户同时启动多个副本，保持原会话和组合面板的焦点。
    Studio,
    Queued {
        root: &'a str,
        epoch: Option<u64>,
        manual: bool,
    },
    Task {
        epoch: Option<u64>,
    },
    Peer(&'a str),
    Selected {
        task: &'a str,
        round: &'a str,
        epoch: Option<u64>,
    },
    External {
        author: &'a str,
        epoch: u64,
        images: &'a [IncomingImage],
    },
}
impl<'a> RunOrigin<'a> {
    pub fn is_message(self) -> bool {
        matches!(
            self,
            Self::User | Self::Studio | Self::External { .. } | Self::Queued { .. }
        )
    }

    pub fn author(self) -> Option<&'a str> {
        match self {
            Self::External { author, .. } => Some(author),
            Self::Task { epoch: Some(_) } | Self::Queued { epoch: Some(_), .. } => {
                Some("local-mcp")
            }
            _ => None,
        }
    }
    pub fn parent(self) -> Option<&'a str> {
        match self {
            Self::Peer(parent) => Some(parent),
            _ => None,
        }
    }
}

pub(crate) fn settlement_error(error: rusqlite::Error) -> AppError {
    if matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    ) {
        return AppError::new("storage_busy", "数据库正在被使用，等待保存运行结果。");
    }
    storage_error(error)
}

pub(crate) fn run_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatRun> {
    let mut run: ChatRun = serde_json::from_slice(row.get_ref(0)?.as_bytes()?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    run.status = run.status.with_review_pause(run.review_pause.is_some());
    Ok(run)
}

pub(crate) fn load_run(connection: &Connection, id: &str) -> Result<Option<ChatRun>, AppError> {
    connection
        .prepare_cached("SELECT payload FROM chat_runs WHERE id=?1")
        .and_then(|mut stmt| stmt.query_row([id], run_from_row))
        .optional()
        .map_err(storage_error)
}

fn check_replay(
    db: &Connection,
    input: &ChatStart,
    run: &ChatRun,
    sender: RunOrigin<'_>,
) -> Result<(), AppError> {
    let (text, origin): (String, Option<String>) = db
        .query_row(
            "SELECT e.text,o.grant_id FROM chat_entries e LEFT JOIN mcp_message_origins o USING(sequence)
             WHERE e.run_id=?1 AND e.role='user'",
            [&run.id],
            |r| Ok((r.get(0)?,r.get(1)?)),
        )?;
    let original = &run.member;
    let same_source = match (&run.peer, sender) {
        (Some(link), RunOrigin::Peer(id)) => link.parent_run.as_deref() == Some(id),
        (Some(link), RunOrigin::Selected { task, round, .. }) => {
            link.parent_run.is_none() && link.root_session == task && link.root_run == round
        }
        (None, origin) => origin.is_message() || matches!(origin, RunOrigin::Task { .. }),
        _ => false,
    };
    if !same_source
        || origin.as_deref() != sender.author()
        || run.retry_of != input.retry_of
        || !run
            .images
            .iter()
            .map(|image| &image.id)
            .eq(&input.image_ids)
        || run.session_id != input.session.id
        || text != input.text.trim()
        || input.session.members.as_slice() != std::slice::from_ref(original)
        || input.session.project_id != run.project_id
    {
        return Err(AppError::new(
            "request_reused",
            "该发送标识已用于不同内容，请重新发送。",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_idle(connection: &Connection, id: &str) -> Result<(), AppError> {
    let busy: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM chat_runs WHERE session_id=?1 AND status IN ('running','cancelling'))", [id], |r| r.get(0))?;
    if busy {
        return Err(AppError::new(
            "chat_busy",
            "此会话仍在运行，请先停止或等待完成再修改。",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_runtime_idle(connection: &Connection, runtime: &str) -> Result<(), AppError> {
    let mut statement = connection
        .prepare("SELECT payload FROM chat_runs WHERE status IN ('running','cancelling')")?;
    let rows = statement.query_map([], |r| r.get::<_, String>(0))?;
    for row in rows {
        let run: ChatRun =
            serde_json::from_str(&row.map_err(storage_error)?).map_err(storage_error)?;
        if run.member.runtime.0 == runtime {
            return Err(AppError::new(
                "tool_in_use",
                "此工具仍有任务运行，请先停止或等待完成。",
            ));
        }
    }
    Ok(())
}

pub(crate) fn save_run(connection: &Connection, run: &ChatRun) -> Result<(), AppError> {
    connection.execute(
        "UPDATE chat_runs SET status=?2,payload=?3 WHERE id=?1",
        params![
            run.id,
            run.status.key(),
            serde_json::to_string(run).map_err(storage_error)?
        ],
    )?;
    Ok(())
}

pub(crate) fn available_runs(db: &Connection, limit: crate::RunLimit) -> Result<usize, AppError> {
    let active: u32 = db
        .prepare_cached("SELECT count(*) FROM chat_runs WHERE status IN ('running','cancelling')")?
        .query_row([], |r| r.get(0))?;
    Ok(usize::from(limit.get()).saturating_sub(active as usize))
}

pub(crate) fn check_capacity(db: &Connection, limit: crate::RunLimit) -> Result<(), AppError> {
    if available_runs(db, limit)? == 0 {
        return Err(AppError::new(
            "busy",
            &format!("当前运行名额已满（{}），请稍后再试。", limit.get()),
        ));
    }
    Ok(())
}

impl Store {
    /// 网络重试读取原请求，不要求当时的工作工具或模型此刻仍已安装。
    pub fn replay_chat(
        &self,
        input: &ChatStart,
        origin: RunOrigin<'_>,
    ) -> Result<Option<ChatStarted>, AppError> {
        let Some(run) = load_run(&self.connection, &input.request_id)? else {
            return Ok(None);
        };
        check_replay(&self.connection, input, &run, origin)?;
        Ok(Some(ChatStarted {
            snapshot: Arc::new(self.snapshot()?),
            run,
            created: false,
        }))
    }

    /// 准备 CLI 前快速检查，登记运行的事务内还会按最新设置再次核准。
    pub fn check_run_capacity(&self, limit: crate::RunLimit) -> Result<(), AppError> {
        check_capacity(&self.connection, limit)
    }
    pub fn chat_run(&self, id: &str) -> Result<Option<ChatRun>, AppError> {
        load_run(&self.connection, id)
    }

    /// 仅取发起本次运行的用户正文。会话历史、追加消息、私有提示和附件都不随任务转发。
    pub fn run_user_text(&self, run_id: &str) -> Result<String, AppError> {
        self.connection
            .query_row(
                "SELECT text FROM chat_entries WHERE run_id=?1 AND role='user' ORDER BY sequence LIMIT 1",
                [run_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| AppError::new("task_goal", "本轮没有可转交的用户正文，请填写 goal。"))
    }

    pub fn begin_chat(
        &mut self,
        input: ChatStart,
        runtime_version: String,
    ) -> Result<ChatStarted, AppError> {
        self.start_run(input, runtime_version, None, RunOrigin::User)
    }

    /// 入口共享登记事务。协作者不能修改当前项目、可见会话和用户的配置版本。
    pub fn start_run(
        &mut self,
        input: ChatStart,
        runtime_version: String,
        resolved_model: Option<crate::UsageModel>,
        origin: RunOrigin<'_>,
    ) -> Result<ChatStarted, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // 准备期间可能发生跨连接写入，必须在登记事务里重新核对版本。
        let mut state = Self::dispatch_snapshot_from(&tx, self.dispatch_cache.get_mut().as_ref())?;
        let author = origin.author();
        if let Some(run) = load_run(&tx, &input.request_id)? {
            check_replay(&tx, &input, &run, origin)?;
            return Ok(ChatStarted {
                snapshot: state,
                run,
                created: false,
            });
        }
        if state.revision != input.expected_revision {
            return Err(AppError::new(
                "conflict",
                "配置已更新，输入已保留，请核对后再发送。",
            ));
        }
        let retry = input
            .retry_of
            .as_ref()
            .map(|_| retry::verify(&tx, &state, &input, author))
            .transpose()?;
        if uuid::Uuid::parse_str(&input.request_id).is_err()
            || uuid::Uuid::parse_str(&input.session.id).is_err()
            || input.session.title.trim().is_empty()
            || input.session.title.chars().count() > 120
        {
            return Err(AppError::new("invalid_session", "会话标识或名称无效。"));
        }
        if (input.text.trim().is_empty() && input.image_ids.is_empty())
            || input.text.chars().count() > 20_000
        {
            return Err(AppError::new(
                "invalid_message",
                "请输入内容，每条消息最多 20,000 字。",
            ));
        }
        if input.session.archived {
            return Err(AppError::new("archived", "请先恢复此会话再发送。"));
        }
        crate::library::ensure_session_open(&tx, &state, &input.session.id)?;
        crate::validate_members(&input.session.members, &state)?;
        let member = &input.session.members[0];
        if !crate::permits_project_mode(
            &member.runtime.0,
            &member.permission,
            !input.session.project_id.is_empty(),
        ) {
            return Err(AppError::new(
                "permission_unsupported",
                "此 Agent 无法提供所选项目权限。",
            ));
        }
        if state
            .tool_operations
            .iter()
            .any(|o| !o.finished && o.runtime_id == input.session.members[0].runtime.0)
        {
            return Err(AppError::new(
                "tool_busy",
                "此工具正在安装、更新或卸载，请等待完成。",
            ));
        }
        if !input.session.project_id.is_empty()
            && !state
                .projects
                .iter()
                .any(|p| p.id == input.session.project_id)
        {
            return Err(AppError::new(
                "project_missing",
                "项目不存在，请重新选择工作项目。",
            ));
        }
        check_capacity(&tx, state.max_concurrent_runs)?;
        ensure_idle(&tx, &input.session.id)?;
        if origin.is_message()
            && state
                .tasks
                .iter()
                .any(|t| t.session_id == input.session.id && t.mode != crate::TaskMode::Single)
        {
            crate::work::ensure_discussion_idle(&tx, &input.session.id)?;
        }
        if let Some(selection) = &member.model
            && let Some(actual) = &resolved_model
            && (selection.provider_id != actual.provider_id
                || selection.model_id != actual.model_id)
        {
            return Err(AppError::new(
                "model_mismatch",
                "实际连接与选定的服务或型号不一致，已取消本次运行。",
            ));
        }
        if state
            .tasks
            .iter()
            .any(|t| t.session_id == input.session.id && t.mode.read_only())
            && member.permission != crate::PermissionMode::ReadOnly
        {
            return Err(AppError::new(
                "discussion_read_only",
                "讨论会话只允许使用只读权限。请另建任务开始制作。",
            ));
        }
        let peer = crate::peers::authorize(&tx, &state, &input, origin)?;
        if let RunOrigin::Task { epoch } = origin {
            if let Some(epoch) = epoch {
                crate::mcp::authorize_send(&tx, &state, &input, epoch, &[])?;
            }
            if input.request_id != input.session.id
                || !state.sessions.contains(&input.session)
                || !state.tasks.iter().any(|t| {
                    t.session_id == input.session.id
                        && t.goal == input.text
                        && t.start_members.first() == Some(&member.id)
                })
            {
                return Err(AppError::new(
                    "invalid_task",
                    "任务配置已更新，请核对后再启动。",
                ));
            }
        } else if peer.is_none()
            && state.task(&input.session.id).is_some()
            && load_run(&tx, &input.session.id)?.is_none()
        {
            return Err(AppError::new(
                "task_pending",
                "请先在任务中选择要启动的成员。",
            ));
        }
        if let RunOrigin::External { epoch, images, .. } = origin {
            crate::mcp::authorize_send(&tx, &state, &input, epoch, images)?;
            IncomingImage::insert(&tx, images)?;
        }
        if let RunOrigin::Queued {
            root,
            epoch,
            manual,
        } = origin
        {
            queue::claim_turn(&tx, &state, &input, root, epoch, manual)?;
        } else if origin.is_message() {
            queue::ensure_unqueued(&tx, &input.request_id)?;
        }
        let requested = &input.session.members[0];
        let run = ChatRun {
            team_continuation: (origin.is_message()
                && state
                    .task(&input.session.id)
                    .is_some_and(|t| t.mode != crate::TaskMode::Single))
            .then_some(true),
            resumed_at: None,
            independent: state
                .task(peer.as_ref().map_or(&input.session.id, |p| &p.root_session))
                .is_some_and(|t| t.mode == crate::TaskMode::Brainstorm),
            retry_of: input.retry_of,
            images: if let Some(source) = retry {
                source.images
            } else if let RunOrigin::Selected { round, .. } = origin
                && !input.image_ids.is_empty()
            {
                // 授权时已逐项比对同轮原件，子成员复用图片引用，不再认领或复制文件。
                load_run(&tx, round)?
                    .ok_or_else(|| AppError::new("invalid_task", "本轮讨论不存在。"))?
                    .images
            } else {
                images::claim(&tx, &input.request_id, &input.image_ids)?
            },
            research: None,
            peer,
            id: input.request_id,
            session_id: input.session.id.clone(),
            member: requested.clone(),
            project_id: input.session.project_id.clone(),
            runtime_version,
            resolved_model,
            browser_retry_at_ms: None,
            model_connection_failed: false,
            wake_count: None,
            wake_after: None,
            review_pause: None,
            status: ChatStatus::Running,
            message: "正在启动 Agent…".into(),
        };
        tx.execute(
            "INSERT INTO chat_runs VALUES (?1,?2,?3,?4)",
            params![
                run.id,
                run.session_id,
                run.status.key(),
                serde_json::to_string(&run).map_err(storage_error)?
            ],
        )?;
        tx.execute(
            "INSERT INTO chat_entries(session_id,run_id,role,text) VALUES (?1,?2,'user',?3)",
            params![run.session_id, run.id, input.text.trim()],
        )?;
        if let Some(author) = &author {
            tx.execute(
                "INSERT INTO mcp_message_origins(sequence,grant_id) VALUES(?1,?2)",
                params![tx.last_insert_rowid(), author],
            )?;
        }
        if let Some(link) = &run.peer {
            crate::peers::register(&tx, &run, link)?;
        } else {
            let state = Arc::make_mut(&mut state);
            if let Some(existing) = state.sessions.iter_mut().find(|s| s.id == input.session.id) {
                *existing = input.session;
            } else {
                state.sessions.push(input.session);
            }
            // 工具发起的独立任务显示在原对话的项目面板中，不抢走正在查看的对话。
            let from_chat = matches!(origin, RunOrigin::Task { .. })
                && state
                    .task(&run.session_id)
                    .and_then(|task| task.source.as_ref())
                    .is_some_and(|source| {
                        state.active_session_id.as_ref() == Some(&source.session_id)
                            && !state.tasks.iter().any(|t| {
                                t.session_id == source.session_id
                                    && t.mode == crate::TaskMode::DiscussThenBuild
                            })
                    });
            if author.is_none()
                && !from_chat
                && !matches!(origin, RunOrigin::Queued { .. } | RunOrigin::Studio)
            {
                state.open_session(run.session_id.clone());
            }
            commit_snapshot(&tx, state, "chat.started")?;
        }
        crate::inspection::trace(&tx, &run.id, crate::TraceKind::Started, "已启动 Agent")?;
        tx.commit()?;
        self.dispatch_cache.replace(Some(Arc::clone(&state)));
        Ok(ChatStarted {
            snapshot: state,
            run,
            created: true,
        })
    }

    /// 同一回合的消息按提交次序显示；停止之后到达的晚消息不会混入历史。
    pub fn append_chat(&mut self, id: &str, text: &str) -> Result<bool, AppError> {
        if text.is_empty() {
            return Err(AppError::new("empty_reply", "回复内容为空。"));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut run =
            load_run(&tx, id)?.ok_or_else(|| AppError::new("run_missing", "运行不存在。"))?;
        if run.status != ChatStatus::Running {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO chat_entries(session_id,run_id,role,text) VALUES (?1,?2,'assistant',?3)",
            params![run.session_id, id, text],
        )?;
        let waiting = "已收到回复，等待工具确认完成。";
        if run.message != waiting {
            run.message = waiting.into();
            save_run(&tx, &run)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// 返回可见状态是否已更新，调用方据此决定是否通知会话刷新。
    pub fn chat_progress(&mut self, id: &str, message: &str) -> Result<bool, AppError> {
        self.update_chat_progress(id, message, crate::TraceKind::Progress, None)
    }

    /// 工具记录和会话当前状态一起提交，避免成员已经工作却仍显示启动中。
    pub fn chat_tool_progress(&mut self, id: &str, message: &str) -> Result<bool, AppError> {
        self.update_chat_progress(id, message, crate::TraceKind::Tool, None)
    }

    pub fn chat_activity(
        &mut self,
        id: &str,
        step: &crate::ToolActivity,
    ) -> Result<bool, AppError> {
        let data = serde_json::to_string(step).map_err(storage_error)?;
        self.update_chat_progress(id, &step.label, crate::TraceKind::Activity, Some(&data))
    }

    fn update_chat_progress(
        &mut self,
        id: &str,
        message: &str,
        kind: crate::TraceKind,
        detail: Option<&str>,
    ) -> Result<bool, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut run =
            load_run(&tx, id)?.ok_or_else(|| AppError::new("run_missing", "运行不存在。"))?;
        let message: String = message.chars().take(300).collect();
        if run.status != ChatStatus::Running
            || (message == run.message && kind == crate::TraceKind::Progress)
        {
            return Ok(false);
        }
        crate::inspection::trace(&tx, id, kind, detail.unwrap_or(&message))?;
        run.message = message;
        save_run(&tx, &run)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn cancel_chat(&mut self, id: &str) -> Result<ChatRun, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut run =
            load_run(&tx, id)?.ok_or_else(|| AppError::new("run_missing", "运行不存在。"))?;
        if run.status == ChatStatus::Running {
            run.status = ChatStatus::Cancelling;
            run.message = "正在停止，已完成的项目修改会保留。".into();
            save_run(&tx, &run)?;
        }
        tx.commit()?;
        Ok(run)
    }

    pub fn finish_chat(
        &mut self,
        id: &str,
        status: ChatStatus,
        message: &str,
    ) -> Result<ChatRun, AppError> {
        self.finish_chat_with_preview(id, status, message, None, None)
    }

    /// 终态和公开回复一起提交。迟到的进程事件不得覆盖第一次结算。
    pub fn finish_chat_with_preview(
        &mut self,
        id: &str,
        status: ChatStatus,
        message: &str,
        preview: Option<&str>,
        failure: Option<&AppError>,
    ) -> Result<ChatRun, AppError> {
        if status.active() {
            return Err(AppError::new("invalid_transition", "结束状态无效。"));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(settlement_error)?;
        let mut run =
            load_run(&tx, id)?.ok_or_else(|| AppError::new("run_missing", "运行不存在。"))?;
        if run.status.active() {
            // 已接受的停止请求优先于刚到达的正常退出，避免用户看到相互矛盾的状态。
            run.status = if run.review_pause.is_some() {
                ChatStatus::Paused
            } else if run.status == ChatStatus::Cancelling {
                ChatStatus::Cancelled
            } else if status == ChatStatus::Failed
                && failure.is_some_and(|error| error.code == "run_timeout")
            {
                // 无进展超时会终止整个 CLI。按中断结算，允许原队友显式唤醒。
                ChatStatus::Interrupted
            } else {
                status
            };
            run.message = if let Some(reason) = &run.review_pause {
                format!("讨论已暂停。{reason}")
            } else if run.status == ChatStatus::Cancelled {
                "已停止。已有回复和项目修改保留。".into()
            } else {
                message.chars().take(300).collect()
            };
            if run.status == ChatStatus::Failed {
                run.model_connection_failed = run.review_pause.is_none()
                    && failure.is_some_and(AppError::model_connection_failed);
                run.browser_retry_at_ms = failure
                    .filter(|e| e.code == "browser_rate_limited")
                    .and_then(|e| e.retry_at_ms);
            }
            if matches!(
                run.status,
                ChatStatus::Cancelled | ChatStatus::Failed | ChatStatus::Paused
            ) && let Some(text) = preview.filter(|text| !text.trim().is_empty())
            {
                tx.execute(
                    "INSERT INTO chat_entries(session_id,run_id,role,text)
                     SELECT ?1,?2,'assistant',?3 WHERE NOT EXISTS (
                       SELECT 1 FROM chat_entries WHERE run_id=?2 AND role='assistant' AND sequence>?4
                     )",
                    params![run.session_id, id, text, run.wake_after.unwrap_or_default()],
                )
                .map_err(settlement_error)?;
            }
            crate::inspection::trace(&tx, id, crate::TraceKind::Finished, &run.message)?;
            save_run(&tx, &run)?;
        }
        tx.commit().map_err(settlement_error)?;
        Ok(run)
    }

    pub fn active_work_count(&self) -> Result<u32, AppError> {
        self.connection
            .query_row(
                "SELECT (SELECT count(*) FROM chat_runs WHERE status IN ('running','cancelling')) +
              (SELECT count(*) FROM app_state,json_each(payload,'$.toolOperations') AS op
               WHERE app_state.id=1 AND op.value->>'$.finished'=0)",
                [],
                |r| r.get(0),
            )
            .map_err(storage_error)
    }

    /// 退出会关闭数据库和进程树，先将所有运行一并结算，防止下次启动误报崩溃。
    pub fn stop_work_for_exit(&mut self) -> Result<(), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let runs = tx
            .prepare("SELECT payload FROM chat_runs WHERE status IN ('running','cancelling')")?
            .query_map([], run_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        for mut run in runs {
            run.status = ChatStatus::Cancelled;
            run.message = "用户退出了应用，已保存现有回复和修改。".into();
            crate::inspection::trace(&tx, &run.id, crate::TraceKind::Finished, &run.message)?;
            save_run(&tx, &run)?;
        }
        tx.commit().map_err(storage_error)
    }

    pub fn recover_chats(&mut self) -> Result<(), AppError> {
        let ids = self
            .connection
            .prepare("SELECT id FROM chat_runs WHERE status IN ('running','cancelling')")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for id in ids {
            self.finish_chat(
                &id,
                ChatStatus::Interrupted,
                "应用退出时运行已中断。已有回复保留，可发送新消息继续，不会自动重做。",
            )?;
        }
        Ok(())
    }

    pub fn chat_page(&self, session_id: &str, before: Option<u32>) -> Result<ChatPage, AppError> {
        const PAGE_SIZE: usize = 50;
        let mut statement = self.connection.prepare_cached(
            "SELECT e.sequence,e.run_id,e.role,e.text,o.sequence IS NOT NULL
             FROM chat_entries e LEFT JOIN mcp_message_origins o USING(sequence)
             WHERE e.session_id=?1 AND e.sequence<?2 ORDER BY e.sequence DESC LIMIT ?3",
        )?;
        let mut entries = statement
            .query_map(
                params![session_id, before.unwrap_or(u32::MAX), PAGE_SIZE as i64 + 1],
                |r| {
                    Ok(ChatEntry {
                        images: Vec::new(),
                        external: r.get(4)?,
                        paragraph_refs: None,
                        citations: None,
                        sequence: r.get(0)?,
                        run_id: r.get(1)?,
                        role: match r.get_ref(2)?.as_str()? {
                            "user" => ChatRole::User,
                            "followup" => ChatRole::Followup,
                            _ => ChatRole::Assistant,
                        },
                        text: r.get(3)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let more = entries.len() > PAGE_SIZE;
        entries.truncate(PAGE_SIZE);
        entries.reverse();
        self.resolve_citations(&mut entries)?;
        let next_cursor = if more {
            entries.first().map(|e| e.sequence)
        } else {
            None
        };
        // 按首次发言顺序批量读取，续办消息没有对应运行时自然跳过。
        let mut seen = HashSet::new();
        let ids: Vec<_> = entries
            .iter()
            .map(|entry| entry.run_id.as_str())
            .filter(|id| seen.insert(*id))
            .collect();
        let mut query = self.connection.prepare_cached(
            "SELECT r.payload FROM json_each(?1) j JOIN chat_runs r ON r.id=j.value ORDER BY j.key",
        )?;
        let runs: Vec<ChatRun> = query
            .query_map(
                [serde_json::to_string(&ids).map_err(storage_error)?],
                run_from_row,
            )
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)?;
        let peers = crate::peers::on_page(&self.connection, &ids)?;
        let supplements = self.chat_supplements(&ids)?;
        let images: std::collections::HashMap<_, _> = runs
            .iter()
            .filter(|r| !r.images.is_empty())
            .map(|r| (r.id.as_str(), &r.images))
            .collect();
        for entry in &mut entries {
            if entry.role == ChatRole::User
                && let Some(media) = images.get(entry.run_id.as_str())
            {
                entry.images.clone_from(media);
            }
        }
        let active_run = before
            .is_none()
            .then(|| runs.iter().find(|r| r.status.active()).cloned())
            .flatten();
        let plan = if before.is_none()
            && let Some(run) = runs.last()
        {
            let mut plan = self.team_plan(&run.id)?;
            // 提案更新后仍可对照最近的用户要求。工具只收到待处理意见，避免反复传送已处理的正文。
            if let Some(review) = &mut plan
                && review.feedback.is_none()
            {
                review.feedback = self
                    .connection
                    .query_row(
                        "SELECT body->>'$.text' FROM agent_messages
                     WHERE root_run=?1 AND recipient IN ('@team','@host') AND sender='@user'
                     ORDER BY sequence DESC LIMIT 1",
                        [&run.id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if review.feedback.is_none() && run.id != session_id {
                    review.feedback = entries
                        .iter()
                        .find(|entry| {
                            entry.run_id == run.id
                                && entry.role == ChatRole::User
                                && !entry.external
                                && !entry.text.is_empty()
                        })
                        .map(|entry| entry.text.clone());
                }
            }
            plan
        } else {
            None
        };
        Ok(ChatPage {
            queued: if before.is_none() {
                self.queued_messages(session_id)?
            } else {
                None
            },
            supplements,
            plan,
            entries,
            runs,
            active_run,
            next_cursor,
            peers,
        })
    }
    pub fn chat_context(&self, session_id: &str) -> Result<String, AppError> {
        self.chat_context_through(session_id, u32::MAX)
    }

    pub(crate) fn chat_context_through(
        &self,
        session_id: &str,
        through: u32,
    ) -> Result<String, AppError> {
        self.read_chat_context(session_id, through, None, HISTORY_BUDGET, None)
    }

    pub fn session_project_context(
        &self,
        session_id: &str,
        project_id: &str,
    ) -> Result<String, AppError> {
        self.read_chat_context(session_id, u32::MAX, Some(project_id), HISTORY_BUDGET, None)
    }

    pub(crate) fn read_chat_context(
        &self,
        session_id: &str,
        through: u32,
        project: Option<&str>,
        limit: usize,
        retry_of: Option<&str>,
    ) -> Result<String, AppError> {
        const SCOPE: &str = "FROM chat_entries e WHERE e.session_id=?1 AND e.sequence<=?2
            AND (?4 IS NULL OR e.run_id<>?4)
            AND e.run_id NOT IN (SELECT payload->>'$.retryOf' FROM chat_runs
                WHERE session_id=?1 AND payload->>'$.retryOf' IS NOT NULL)
            AND (?3 IS NULL OR EXISTS(SELECT 1 FROM chat_runs r WHERE r.id=e.run_id AND r.payload->>'$.projectId'=?3))";
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT e.sequence,e.role,e.text {SCOPE} ORDER BY e.sequence DESC"
        ))?;
        let mut rows = statement.query(params![session_id, through, project, retry_of])?;
        let mut history = RecentContext::new(String::new());
        history.limit_to(limit);
        let mut omitted = 0;
        while let Some(row) = rows.next()? {
            let role = row.get_ref(1)?.as_str().map_err(storage_error)?;
            let body = row.get_ref(2)?.as_str().map_err(storage_error)?;
            if !history.push(format!("\n[{role}]\n"), body) {
                let boundary: u32 = row.get(0)?;
                omitted = self
                    .connection
                    .prepare_cached(&format!("SELECT count(*) {SCOPE}"))
                    .and_then(|mut s| {
                        s.query_row(params![session_id, boundary, project, retry_of], |r| {
                            r.get(0)
                        })
                    })?;
                break;
            }
        }
        Ok(history.finish(omitted))
    }
}

/// 历史预算。留出余量给最后一条用户消息、技能正文与提示语（总输入上限 256 KiB）。
pub(crate) const HISTORY_BUDGET: usize = 192 * 1024;

/// 保留最新的完整消息；放不下的较早消息整条省略并明确标注，原文仍保存在数据库中。
pub(crate) struct RecentContext {
    header: String,
    entries: Vec<String>,
    used: usize,
    limit: usize,
}

impl RecentContext {
    pub(crate) fn new(header: String) -> Self {
        let used = header.len();
        Self {
            header,
            entries: Vec::new(),
            used,
            limit: HISTORY_BUDGET,
        }
    }

    pub(crate) fn limit_to(&mut self, bytes: usize) {
        self.limit = self.limit.min(bytes);
    }

    // 从最新一条开始读，遇到放不下的整条就停止接收正文。
    pub(crate) fn push(&mut self, mut prefix: String, text: &str) -> bool {
        let size = prefix.len() + text.len() + 1;
        if self.used + size > self.limit {
            return false;
        }
        prefix.push_str(text);
        prefix.push('\n');
        self.entries.push(prefix);
        self.used += size;
        true
    }

    pub(crate) fn finish(mut self, omitted: i64) -> String {
        use std::fmt::Write;
        self.header.reserve(self.used - self.header.len() + 160);
        if omitted > 0 {
            writeln!(self.header, "\n[系统说明]\n因长度预算，此前 {omitted} 条较早消息未随本次发送，原文仍保存在会话中。").unwrap();
        }
        for entry in self.entries.into_iter().rev() {
            self.header.push_str(&entry);
        }
        self.header
    }
}

#[cfg(test)]
mod history_budget_tests {
    use super::*;

    #[test]
    fn oldest_entries_are_omitted_with_a_notice_and_newest_stay_whole() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("history.db")).unwrap();
        let db = &store.connection;
        db.execute_batch(
            "INSERT INTO chat_runs(id,session_id,status,payload) VALUES
            ('run','chat','completed','{\"projectId\":\"selected\"}'),
            ('other','chat','completed','{\"projectId\":\"other\"}');",
        )
        .unwrap();
        let big = "新".repeat(34 * 1024);
        for i in 0_u32..4 {
            db.execute("INSERT INTO chat_entries(session_id,run_id,role,text) VALUES('chat','run','user',?1)",
                [format!("{i}{big}")]).unwrap();
        }
        db.execute("INSERT INTO chat_entries(session_id,run_id,role,text) VALUES('chat','other','user','其他项目')", []).unwrap();
        let text = store.session_project_context("chat", "selected").unwrap();
        assert!(text.len() <= HISTORY_BUDGET + 256);
        assert!(text.contains("3 条较早消息未随本次发送"));
        assert!(text.contains(&format!("\n[user]\n3{big}\n")));
        assert!(!text.contains("其他项目"));
        assert_eq!(
            store.chat_context_through("chat", 1).unwrap(),
            format!("\n[user]\n0{big}\n")
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM chat_entries", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            5
        );
    }
}
