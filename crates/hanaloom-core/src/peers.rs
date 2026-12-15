//! 协作只保存归属与消息。启动什么、何时等待、如何使用结果由调用工具的 Agent 决定。
use crate::{
    AppError, ChatRun, ChatStart, ChatStatus, PermissionMode, Snapshot, Store, chat::load_run,
    storage::storage_error,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use ts_rs::TS;
mod feedback;
mod plan;
mod review_guard;
mod wake;
pub use feedback::FeedbackDelivery;
pub(crate) use plan::review as review_plan;
pub use plan::{FeedbackMode, PlanMember, TeamPlan};
pub use review_guard::ReviewGuard;
pub use wake::MAX_AGENT_WAKES;

pub(crate) const SCHEMA:&str = "
CREATE TABLE IF NOT EXISTS run_trace(
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,run_id TEXT NOT NULL,kind TEXT NOT NULL,detail TEXT NOT NULL,
 at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE INDEX IF NOT EXISTS trace_by_run ON run_trace(run_id,sequence);
CREATE TABLE IF NOT EXISTS project_images(run_id TEXT NOT NULL,path TEXT NOT NULL,PRIMARY KEY(run_id,path));
CREATE TABLE IF NOT EXISTS agent_links(
 run_id TEXT PRIMARY KEY,session_id TEXT NOT NULL,root_run TEXT NOT NULL,root_session TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_by_root ON agent_links(root_run,session_id);
CREATE INDEX IF NOT EXISTS agent_by_session ON agent_links(root_session,session_id);
CREATE INDEX IF NOT EXISTS agent_identity ON agent_links(session_id);
CREATE TABLE IF NOT EXISTS agent_messages(
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,root_run TEXT NOT NULL,sender TEXT NOT NULL,recipient TEXT NOT NULL,body TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS recipient_messages ON agent_messages(root_run,recipient,sequence);
CREATE TABLE IF NOT EXISTS agent_signals(
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,root_run TEXT NOT NULL,source_run TEXT NOT NULL,
 target_run TEXT NOT NULL,kind TEXT NOT NULL,at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE INDEX IF NOT EXISTS agent_signal_page ON agent_signals(root_run,sequence);
CREATE TRIGGER IF NOT EXISTS agent_run_removed AFTER DELETE ON chat_runs BEGIN
 DELETE FROM agent_links WHERE run_id=OLD.id;
 DELETE FROM agent_messages WHERE root_run=OLD.id;
 DELETE FROM agent_signals WHERE root_run=OLD.id;
 DELETE FROM project_images WHERE run_id=OLD.id;
END;";

/// 消息正文仍只保留一份。一个成员实际读到同一条群消息只产生一次回执。
pub(crate) const RECEIPTS: &str = "
CREATE TABLE team_receipts(
 post INTEGER NOT NULL,reader TEXT NOT NULL,signal INTEGER NOT NULL UNIQUE,
 PRIMARY KEY(post,reader)
);
CREATE TRIGGER team_receipt_removed AFTER DELETE ON agent_signals BEGIN
 DELETE FROM team_receipts WHERE signal=OLD.sequence;
END;";

// 仅加速派生查询，旧库和新库共用，消息正文和对外格式不变。
pub(crate) const LOOKUPS: &str = r#"
CREATE INDEX IF NOT EXISTS team_results ON agent_signals(root_run,source_run,target_run,sequence)
 WHERE kind='"result"';
CREATE INDEX IF NOT EXISTS team_wakes ON agent_signals(root_run,target_run,sequence)
 WHERE kind='"wake"';
CREATE INDEX IF NOT EXISTS team_assignments ON agent_messages(root_run,recipient,sequence)
 WHERE recipient='@team' AND CASE WHEN json_valid(body) THEN body->>'$.roles' END<>'{}';
CREATE INDEX IF NOT EXISTS team_plans ON agent_messages(root_run,recipient,sequence)
 WHERE recipient='@team' AND CASE WHEN json_valid(body) THEN body->>'$.plan' END IS NOT NULL;
CREATE INDEX IF NOT EXISTS team_feedback ON agent_messages(root_run,recipient,sender,sequence)
 WHERE recipient='@team' AND sender='@user';
CREATE INDEX IF NOT EXISTS team_mentions ON agent_messages(
 root_run,recipient,CASE WHEN json_valid(body) THEN body->>'$.to' END,sequence)
 WHERE recipient='@team' AND CASE WHEN json_valid(body) THEN body->>'$.to' END IS NOT NULL;
CREATE INDEX IF NOT EXISTS session_runs ON chat_runs(session_id);
"#;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub enum AgentSignalKind {
    Start,
    Wake,
    Message,
    Result,
}

/// 只记录已发生的交互及其方向。正文、运行状态、收件箱仍各自只有一份。
#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSignal {
    pub sequence: u32,
    pub source_run: String,
    pub target_run: String,
    pub kind: AgentSignalKind,
    pub at: String,
    /// 仅公开群聊有对应的消息与摘要。私信和旧记录不根据时间推测内容。
    pub post: Option<u32>,
    pub preview: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentWait {
    pub run_id: String,
    /// 空目标代表等待自己的收件箱。
    pub target_run: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentFlow {
    pub signals: Vec<AgentSignal>,
    pub waiting: Vec<AgentWait>,
    /// 按运行标识展示群里最新公布的分工。不会更改成员身份、提示词或运行状态。
    pub roles: BTreeMap<String, String>,
    pub more: bool,
}

fn signal(
    db: &Connection,
    root: &str,
    source: &str,
    target: &str,
    kind: AgentSignalKind,
) -> Result<(), AppError> {
    db.prepare_cached(
        "INSERT INTO agent_signals(root_run,source_run,target_run,kind) VALUES(?1,?2,?3,?4)",
    )?
    .execute(params![
        root,
        source,
        target,
        serde_json::to_string(&kind).map_err(storage_error)?
    ])?;
    Ok(())
}

/// 只用本次运行的公开消息和成员关联校验发送者。读方案时无需额外载入整页群聊。
fn receive_post(
    db: &Connection,
    reader: &ChatRun,
    sequence: u32,
    expected: Option<&str>,
) -> Result<(), AppError> {
    let (sender, read): (String, bool) = db.prepare_cached(
        "SELECT r.id, EXISTS(SELECT 1 FROM team_receipts WHERE post=?1 AND reader=?2)
         FROM agent_messages m LEFT JOIN agent_links a ON a.root_run=m.root_run AND a.session_id=m.sender
         JOIN chat_runs r ON r.id=coalesce(a.run_id,m.root_run) AND r.session_id=m.sender
         WHERE m.sequence=?1 AND m.root_run=?3 AND m.recipient='@team'"
    ).and_then(|mut stmt| stmt.query_row(params![sequence,reader.id,reader.root_run()], |row| Ok((row.get(0)?,row.get(1)?))))
        .optional()?.ok_or_else(unavailable)?;
    if expected.is_some_and(|id| id != sender) || sender == reader.id {
        return Err(unavailable());
    }
    if !read {
        signal(
            db,
            reader.root_run(),
            &sender,
            &reader.id,
            AgentSignalKind::Message,
        )?;
        db.prepare_cached("INSERT INTO team_receipts(post,reader,signal) VALUES(?1,?2,?3)")
            .and_then(|mut stmt| {
                stmt.execute(params![sequence, reader.id, db.last_insert_rowid()])
            })?;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentLink {
    /// 仅实际邀请才有调用方。手选成员平级。
    pub parent_run: Option<String>,
    pub root_run: String,
    pub root_session: String,
    /// 聊天中只显示请求的首行。完整输入留在独立上下文中。
    pub request: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessage {
    pub sequence: u32,
    pub sender: String,
    pub body: String,
}

/// 单人查询在同一个数据库快照内取得。未返回正文时不产生交付回执。
pub struct AgentRead {
    pub target: ChatRun,
    pub inbox: Vec<AgentMessage>,
    pub pending: bool,
    pub output: Option<String>,
    pub can_fix: bool,
    pub can_rejoin: bool,
}

/// 供成员等待和群聊使用；不读取个人提示、工具轨迹和历史回复。
#[derive(Debug, Serialize)]
pub struct TeamPresence {
    #[serde(skip)]
    pub run_id: String,
    pub agent: String,
    pub name: String,
    pub status: ChatStatus,
}

impl TeamPresence {
    /// 按标识优先定位。姓名重复时保留歧义，等待和公布分工都不能猜测收件人。
    pub fn by_identity(members: &[Self]) -> HashMap<&str, Option<&Self>> {
        let mut index = HashMap::with_capacity(members.len() * 2);
        for member in members {
            index
                .entry(member.name.as_str())
                .and_modify(|item| *item = None)
                .or_insert(Some(member));
        }
        for member in members.iter().rev() {
            index.insert(member.agent.as_str(), Some(member));
        }
        index
    }
}

/// 群聊沿用消息表及其递增序号。公开正文与个人收件箱分开，身份从运行记录取得。
#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TeamPost {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan: Option<String>,
    pub sequence: u32,
    pub run_id: String,
    pub name: String,
    pub at: String,
    pub text: String,
    pub reply_to: Option<u32>,
    pub to: Option<String>,
}

impl ChatRun {
    pub fn root_run(&self) -> &str {
        self.peer.as_ref().map_or(&self.id, |p| &p.root_run)
    }
    pub fn root_session(&self) -> &str {
        self.peer
            .as_ref()
            .map_or(&self.session_id, |p| &p.root_session)
    }
}

fn unavailable() -> AppError {
    AppError::new("agent_unavailable", "该 Agent 不属于当前运行或已停止。")
}

/// 只有已核对归属的组内成员才可得到具体状态。发送消息本身不触发唤醒。
fn check_recipient(caller: &str, target: &ChatRun) -> Result<(), AppError> {
    if target.id == caller {
        return Err(AppError::new("agent_unavailable", "请指定另一位队友。"));
    }
    let reason = match target.status {
        ChatStatus::Running => return Ok(()),
        ChatStatus::Completed => {
            "对方已交付，消息未发送。用 agent_read 读取最新结果。若有具体缺陷且 canFix=true，可用 agent_wake 附 issue 请求修复。"
        }
        _ if target.wake_available() => {
            "对方运行中断，消息未发送。用 agent_read 核对故障，仍需协作且 canWake=true 时可用 agent_wake 恢复。"
        }
        _ => "对方当前不可接收消息，未发送。已停止的成员不会重新启动。",
    };
    Err(AppError::new("agent_unavailable", reason))
}
pub(crate) fn require_user_session(db: &Connection, id: &str) -> Result<(), AppError> {
    let owned: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_links WHERE session_id=?1)",
        [id],
        |row| row.get(0),
    )?;
    if owned {
        return Err(unavailable());
    }
    Ok(())
}
fn running(db: &Connection, id: &str) -> Result<ChatRun, AppError> {
    load_run(db, id)?
        .filter(|r| r.status == ChatStatus::Running && !r.independent)
        .ok_or_else(unavailable)
}

pub fn permits_child(parent: &PermissionMode, child: &PermissionMode) -> bool {
    use PermissionMode::*;
    matches!(
        (parent, child),
        (Full, _) | (_, ReadOnly) | (Workspace, Workspace)
    )
}

/// 在登记事务中再次检查发起者。已结束、被撤销或其他项目的运行不能复用旧授权。
pub(crate) fn authorize(
    db: &Connection,
    state: &Snapshot,
    input: &ChatStart,
    origin: crate::RunOrigin<'_>,
) -> Result<Option<AgentLink>, AppError> {
    require_user_session(db, &input.session.id)?;
    let member = &input.session.members[0];
    let (root_id, parent_run) = match origin {
        crate::RunOrigin::Selected { task, round, epoch } => {
            if let Some(epoch) = epoch {
                crate::mcp::check_epoch(db, epoch)?;
            }
            let selected = state
                .task(task)
                .ok_or_else(|| AppError::new("invalid_task", "请核对任务和选中的成员。"))?;
            let chosen = selected.start_members.contains(&member.id)
                && selected.collaborators.contains(member);
            // 只有自主协作能把续聊原文交给平级成员。主持人另行邀请时走 Peer。
            let valid = if round == task {
                chosen && selected.goal == input.text
            } else {
                selected.host_id.is_none()
                    && (chosen || (!selected.mode.read_only() && crate::work::invited_members(
                        db, task, &input.session.project_id, Some(&member.id),
                    )?.contains(member)))
                    && (!selected.mode.read_only() || member.permission == PermissionMode::ReadOnly)
                    && db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM chat_runs r JOIN chat_entries e ON e.run_id=r.id
                         WHERE r.id=?1 AND r.session_id=?2 AND r.status='running'
                         AND r.payload->>'$.teamContinuation'=1 AND e.role='user' AND e.text=?3)",
                        params![round,task,input.text.trim()], |row|row.get::<_,bool>(0)
                    )?
            };
            if !valid {
                return Err(AppError::new("invalid_task", "请核对任务和选中的成员。"));
            }
            (round.to_owned(), None)
        }
        crate::RunOrigin::Peer(parent) => {
            let sender = running(db, parent)?;
            if !permits_child(&sender.member.permission, &member.permission) {
                return Err(unavailable());
            }
            let preset = state
                .tasks
                .iter()
                .any(|t| t.session_id == sender.root_session() && t.collaborators.contains(member));
            if !preset
                && (member.model != sender.member.model
                    || member.native_model != sender.member.native_model
                    || (sender.member.model.is_none() && member.runtime != sender.member.runtime))
            {
                return Err(AppError::new(
                    "agent_model",
                    "临时邀请的成员必须沿用发起方的服务和型号。",
                ));
            }
            (sender.root_run().to_owned(), Some(parent.to_owned()))
        }
        _ => return Ok(None),
    };
    let root = load_run(db, &root_id)?.ok_or_else(unavailable)?;
    if parent_run.is_none() && root.peer.is_some() {
        return Err(unavailable());
    }
    if let Some(task) = state.tasks.iter().find(|t| t.session_id == root.session_id) {
        if task.mode == crate::TaskMode::Single {
            return Err(AppError::new(
                "single_agent",
                "单 Agent 任务不能启动其他成员。",
            ));
        }
        if parent_run.is_some() {
            let participants: u32 = db.query_row(
                "SELECT count(*) + 2 FROM agent_links WHERE root_run=?1",
                [&root_id],
                |r| r.get(0),
            )?;
            task.check_size(participants as usize)?;
        }
    }
    if root.member.id == member.id
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_links a JOIN chat_runs r ON r.id=a.run_id
         WHERE a.root_run=?1 AND json_extract(r.payload,'$.member.id')=?2)",
            params![root.id, member.id],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(AppError::new("member_exists", "该成员已经参加过本次会话。"));
    }
    if input.session.project_id != root.project_id
        || state.sessions.iter().any(|s| s.id == input.session.id)
        || state
            .chat_draft
            .as_ref()
            .is_some_and(|s| s.id == input.session.id)
        || input.retry_of.is_some()
        || match origin {
            crate::RunOrigin::Selected { .. } => !root
                .images
                .iter()
                .map(|image| &image.id)
                .eq(&input.image_ids),
            _ => !input.image_ids.is_empty(),
        }
    {
        return Err(unavailable());
    }
    let request = input
        .text
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(100)
        .collect();
    Ok(Some(AgentLink {
        parent_run,
        root_run: root.id,
        root_session: root.session_id,
        request,
    }))
}

pub(crate) fn register(db: &Connection, run: &ChatRun, link: &AgentLink) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO agent_links(run_id,session_id,root_run,root_session) VALUES(?1,?2,?3,?4)",
        params![run.id, run.session_id, link.root_run, link.root_session],
    )?;
    if let Some(parent) = &link.parent_run {
        signal(db, &link.root_run, parent, &run.id, AgentSignalKind::Start)?;
    }
    Ok(())
}

pub(crate) fn on_page(db: &Connection, ids: &[&str]) -> Result<Vec<ChatRun>, AppError> {
    let mut stmt=db.prepare_cached("SELECT r.payload FROM agent_links a JOIN chat_runs r ON r.id=a.run_id WHERE a.root_run IN (SELECT value FROM json_each(?1)) ORDER BY a.rowid")?;
    stmt.query_map(
        [serde_json::to_string(ids).map_err(storage_error)?],
        super::chat::run_from_row,
    )?
    .collect::<Result<_, _>>()
    .map_err(storage_error)
}

/// 主持人的续聊可能尚未邀请任何成员。旧版主成员的私人会话继续隔离。
fn team_round(
    db: &Connection,
    state: &Snapshot,
    session: &str,
    round: &str,
) -> Result<bool, AppError> {
    if state.task(session).is_none() {
        return Ok(false);
    }
    if session == round {
        return Ok(true);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE session_id=?1 AND id=?2
            AND payload->>'$.teamContinuation'=1) OR EXISTS(
           SELECT 1 FROM agent_links a JOIN chat_runs r ON r.id=a.run_id
           WHERE a.root_session=?1 AND a.root_run=?2 AND r.payload->>'$.peer.parentRun' IS NULL)",
        params![session, round],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

const LATEST_OUTPUT: &str = "SELECT text FROM chat_entries WHERE run_id=?1 AND role='assistant'
    AND sequence>?2 AND length(trim(text))>0 ORDER BY sequence DESC LIMIT 1";

fn latest_output(
    query: &mut rusqlite::CachedStatement<'_>,
    target: &ChatRun,
) -> Result<Option<String>, AppError> {
    query
        .query_row(
            params![target.id, target.wake_after.unwrap_or_default()],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage_error)
}

impl Store {
    pub fn team_member(&self, run: &ChatRun) -> Result<bool, AppError> {
        Ok(run.peer.is_some()
            || team_round(
                &self.connection,
                self.dispatch_snapshot()?.as_ref(),
                &run.session_id,
                &run.id,
            )?)
    }

    /// 仅在打开运行图时读取。初次取最近一页，随后沿游标补读，同一毫秒的多条消息也不会合并丢失。
    pub fn agent_flow(
        &self,
        root: &str,
        after: Option<u32>,
        before: Option<u32>,
    ) -> Result<AgentFlow, AppError> {
        const PAGE: usize = 256;
        if after.is_some() && before.is_some() {
            return Err(AppError::new("cursor", "请选择一个读取方向。"));
        }
        let order = if after.is_some() { "ASC" } else { "DESC" };
        let mut stmt = self.connection.prepare_cached(&format!(
            "SELECT s.sequence,s.source_run,s.target_run,s.kind,s.at,m.sequence,
                        substr(json_extract(m.body,'$.text'),1,200)
                 FROM agent_signals s
                 LEFT JOIN team_receipts t ON t.signal=s.sequence AND t.reader=s.target_run
                 LEFT JOIN agent_messages m ON m.sequence=t.post AND m.root_run=s.root_run
                       AND m.recipient='@team'
                 WHERE s.root_run=?1 AND s.sequence>?2 AND s.sequence<?3
                 ORDER BY s.sequence {order} LIMIT ?4"
        ))?;
        let mut rows = stmt.query(params![
            root,
            after.unwrap_or_default(),
            before.unwrap_or(u32::MAX),
            PAGE as i64 + 1
        ])?;
        let mut signals = Vec::new();
        while let Some(row) = rows.next()? {
            signals.push(AgentSignal {
                sequence: row.get(0)?,
                source_run: row.get(1)?,
                target_run: row.get(2)?,
                kind: serde_json::from_str(&row.get::<_, String>(3)?).map_err(storage_error)?,
                at: row.get(4)?,
                post: row.get(5)?,
                preview: row.get(6)?,
            });
        }
        let more = signals.len() > PAGE;
        signals.truncate(PAGE);
        if after.is_none() {
            signals.reverse();
        }
        Ok(AgentFlow {
            signals,
            waiting: vec![],
            roles: self.team_roles(root)?,
            more,
        })
    }

    /// 完成与取回是两件事。只有调用者确实读到协作者的最终输出才记录回传。
    pub fn agent_result_read(&self, caller: &str, attempt: &str) -> Result<(), AppError> {
        let tx = self.connection.unchecked_transaction()?;
        let reader = running(&tx, caller)?;
        let source = load_run(&tx, attempt)?
            .filter(|r| {
                r.status == ChatStatus::Completed
                    && r.session_id != reader.session_id
                    && r.root_run() == reader.root_run()
            })
            .ok_or_else(unavailable)?;
        if !self.team_member(&source)?
            || latest_output(&mut tx.prepare_cached(LATEST_OUTPUT)?, &source)?.is_none()
        {
            return Err(unavailable());
        }
        self.record_result(&mut tx.prepare_cached(wake::RECEIVED)?, &reader, &source)?;
        tx.commit().map_err(storage_error)
    }

    fn record_result(
        &self,
        query: &mut rusqlite::CachedStatement<'_>,
        reader: &ChatRun,
        source: &ChatRun,
    ) -> Result<(), AppError> {
        // 分批等待、超时重读和重复读取同一结果只产生一次回传。返工后需要新的回执。
        if !wake::received(query, &reader.id, source)? {
            signal(
                &self.connection,
                reader.root_run(),
                &source.id,
                &reader.id,
                AgentSignalKind::Result,
            )?;
        }
        Ok(())
    }

    /// 只返回同一用户请求中的实例。实例标识是独立会话号，后续消息可沿用此前的上下文。
    pub fn agent_runs(&self, caller: &str) -> Result<Vec<ChatRun>, AppError> {
        let current = running(&self.connection, caller)?;
        let root = load_run(&self.connection, current.root_run())?.ok_or_else(unavailable)?;
        let mut runs = vec![root];
        let mut stmt=self.connection.prepare_cached("SELECT r.payload FROM agent_links a JOIN chat_runs r ON r.id=a.run_id WHERE a.root_run=?1 ORDER BY a.rowid")?;
        for row in stmt.query_map([current.root_run()], crate::chat::run_from_row)? {
            runs.push(row?);
        }
        Ok(runs)
    }

    /// 已经加入过本次请求的人沿用运行状态，不能再当成可邀请的名单成员。
    pub fn invitable_members(
        &self,
        caller: &ChatRun,
        runs: &[ChatRun],
    ) -> Result<Vec<crate::Member>, AppError> {
        let joined = runs
            .iter()
            .map(|r| &r.member.id)
            .collect::<std::collections::HashSet<_>>();
        let mut roster = self.team_roster(caller)?;
        roster.retain(|m| {
            permits_child(&caller.member.permission, &m.permission) && !joined.contains(&m.id)
        });
        Ok(roster)
    }

    pub fn agent_target(&self, caller: &str, agent: &str) -> Result<ChatRun, AppError> {
        let sender = running(&self.connection, caller)?;
        if agent == sender.session_id {
            return Ok(sender);
        }
        self.resolve_target(&sender, agent)
    }

    fn resolve_target(&self, sender: &ChatRun, agent: &str) -> Result<ChatRun, AppError> {
        let root = sender.root_run();
        if agent == sender.root_session() {
            return load_run(&self.connection, root)?.ok_or_else(unavailable);
        }
        if let Some(run) = self.connection.prepare_cached(
            "SELECT r.payload FROM agent_links a JOIN chat_runs r ON r.id=a.run_id WHERE a.root_run=?1 AND a.session_id=?2"
        )?.query_row([root,agent],crate::chat::run_from_row).optional()? {
            return Ok(run);
        }
        // 先匹配实例标识，再按组内姓名查找。只解码命中者，第二条即可判定重名。
        let mut stmt = self.connection.prepare_cached(
            "SELECT payload FROM chat_runs WHERE id IN
             (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1)
             AND payload->>'$.member.name'=?2 LIMIT 2",
        )?;
        let mut matches = stmt.query([root, agent])?;
        let Some(row) = matches.next()? else {
            // 只有续聊中尚未加入的原成员需要邀请。查收、发信和等待都不能自行启动成员。
            if sender.team_continuation == Some(true) {
                let runs = self.agent_runs(&sender.id)?;
                let roster = self.invitable_members(sender, &runs)?;
                let mut candidates = roster.iter().filter(|m| m.id == agent || m.name == agent);
                if let Some(member) = candidates.next() {
                    if candidates.next().is_some() {
                        return Err(AppError::new(
                            "agent_ambiguous",
                            "有重名的待邀请成员，请在 agent_list 的 roster 中核对 memberId。",
                        ));
                    }
                    return Err(AppError::new(
                        "agent_not_joined",
                        &format!(
                            "该原成员尚未加入本次协作。可用 agent_start 传 memberId=\"{}\" 和 message 邀请本人，无需新建成员。",
                            member.id
                        ),
                    ));
                }
            }
            return Err(unavailable());
        };
        let target = crate::chat::run_from_row(row)?;
        if matches.next()?.is_some() {
            return Err(AppError::new(
                "agent_ambiguous",
                "有重名队友，请用 agent_list 中的 agent 标识指定收件人。",
            ));
        }
        Ok(target)
    }

    pub fn agent_output(
        &self,
        caller: &str,
        agent: &str,
    ) -> Result<(ChatRun, Option<String>), AppError> {
        let target = self.agent_target(caller, agent)?;
        // 任务首轮的首位成员与其他成员平级。普通单聊和后续私聊不公开。
        let answer = if self.team_member(&target)? {
            latest_output(&mut self.connection.prepare_cached(LATEST_OUTPUT)?, &target)?
        } else {
            None
        };
        Ok((target, answer))
    }

    /// 等待时仅在收到私信、超时或对方退出时取正文。读取和签收间不能夹入一次唤醒。
    pub fn read_agent(
        &self,
        caller: &str,
        agent: &str,
        wait_after: Option<u32>,
        expired: bool,
    ) -> Result<AgentRead, AppError> {
        let tx = self.connection.unchecked_transaction()?;
        let reader = running(&tx, caller)?;
        let target = self.resolve_target(&reader, agent)?;
        let inbox = match wait_after {
            Some(after) => self.inbox_for(&reader, after)?,
            None => Vec::new(),
        };
        let pending =
            wait_after.is_some() && !expired && target.status.active() && inbox.is_empty();
        let mut result = AgentRead {
            target,
            inbox,
            pending,
            output: None,
            can_fix: false,
            can_rejoin: false,
        };
        if !pending {
            let target = &result.target;
            let state = self.committed_snapshot()?;
            if target.peer.is_some() || team_round(&tx, &state, &target.session_id, &target.id)? {
                result.output = latest_output(&mut tx.prepare_cached(LATEST_OUTPUT)?, target)?;
            }
            if target.status == ChatStatus::Completed {
                if result.output.is_some() && target.session_id != reader.session_id {
                    self.record_result(&mut tx.prepare_cached(wake::RECEIVED)?, &reader, target)?;
                    result.can_fix = target.fixable(&tx, &state)?;
                }
                result.can_rejoin = review_plan(&tx, reader.root_run(), &state)?
                    .is_some_and(|plan| target.can_rejoin_review(&plan));
            }
        }
        tx.commit()?;
        Ok(result)
    }

    /// 名单和回执必须一致。若等待期间有成员被唤醒，整批回滚后重新读取。
    /// 每次只向调用方交出一份结果，避免在大团队里同时保留所有长回复。
    pub fn collect_deliveries<T>(
        &self,
        caller: &str,
        members: &[&TeamPresence],
        mut render: impl FnMut(&ChatRun, Option<String>, bool) -> T,
    ) -> Result<Option<Vec<T>>, AppError> {
        let tx = self.connection.unchecked_transaction()?;
        let reader = running(&tx, caller)?;
        let state = self.committed_snapshot()?;
        // 同一批复用语句，避免在每位成员之间清空绑定并重新编译查询。
        let mut outputs = self.connection.prepare_cached(LATEST_OUTPUT)?;
        let mut receipts = self.connection.prepare_cached(wake::RECEIVED)?;
        let mut results = Vec::with_capacity(members.len());
        for member in members.iter().filter(|m| !m.status.active()) {
            let target = load_run(&tx, &member.run_id)?
                .filter(|r| {
                    r.root_run() == reader.root_run()
                        && r.session_id == member.agent
                        && r.session_id != reader.session_id
                })
                .ok_or_else(unavailable)?;
            if target.status != member.status {
                return Ok(None);
            }
            let output = if target.status == ChatStatus::Completed
                && (target.peer.is_some()
                    || team_round(&tx, &state, &target.session_id, &target.id)?)
            {
                latest_output(&mut outputs, &target)?
            } else {
                None
            };
            let can_fix = if output.is_some() {
                self.record_result(&mut receipts, &reader, &target)?;
                target.fixable(&tx, &state)?
            } else {
                false
            };
            results.push(render(&target, output, can_fix));
        }
        tx.commit()?;
        Ok(Some(results))
    }

    pub fn team_has_peer(&self, root: &str, caller: &str) -> Result<bool, AppError> {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE id<>?2 AND status='running'
             AND id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1))",
                params![root, caller],
                |row| row.get(0),
            )
            .map_err(storage_error)
    }

    pub fn team_presence(&self, root: &str) -> Result<Vec<TeamPresence>, AppError> {
        let mut stmt = self.connection.prepare_cached(
            "SELECT id,session_id,payload->>'$.member.name',payload->'$.status',
                    payload->>'$.reviewPause' IS NOT NULL FROM chat_runs
             WHERE id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1)
             ORDER BY rowid",
        )?;
        let mut rows = stmt.query([root])?;
        let mut members = Vec::new();
        while let Some(row) = rows.next()? {
            members.push(TeamPresence {
                run_id: row.get(0)?,
                agent: row.get(1)?,
                name: row.get(2)?,
                status: serde_json::from_str::<ChatStatus>(&row.get::<_, String>(3)?)
                    .map_err(storage_error)?
                    .with_review_pause(row.get(4)?),
            });
        }
        Ok(members)
    }

    pub fn team_post(
        &mut self,
        caller: &str,
        text: &str,
        reply_to: Option<u32>,
        to: Option<&str>,
    ) -> Result<u32, AppError> {
        self.team_post_with_roles(caller, text, reply_to, to, &BTreeMap::new())
    }

    /// 分工是公开消息的一部分。以本组运行标识解析同名成员，保留历次修订供用户核对。
    pub fn team_post_with_roles(
        &mut self,
        caller: &str,
        text: &str,
        reply_to: Option<u32>,
        to: Option<&str>,
        roles: &BTreeMap<String, String>,
    ) -> Result<u32, AppError> {
        let tx = self.connection.unchecked_transaction()?;
        let sender = running(&tx, caller)?;
        let root = sender.root_run();
        let mut text = text.trim().to_owned();
        let mut published = BTreeMap::new();
        if !roles.is_empty() {
            let members = self.team_presence(root)?;
            let identities = TeamPresence::by_identity(&members);
            let mut lines = Vec::new();
            for (key, description) in roles {
                let key = key.trim();
                let description = description.trim();
                if description.is_empty()
                    || description.chars().count() > 160
                    || description.contains(char::is_control)
                {
                    return Err(AppError::new(
                        "team_role",
                        "每人的分工请写在一行内，填写 1 至 160 字的职责和具体交付。",
                    ));
                }
                if !identities.contains_key(key) && sender.team_continuation == Some(true) {
                    // 公布分工不能顺带邀请。未加入的原成员沿用私信和等待的可操作回执。
                    self.resolve_target(&sender, key)?;
                }
                let target = identities
                    .get(key)
                    .ok_or_else(|| {
                        AppError::new(
                            "team_role",
                            "roles 的键须是本组完整姓名或 agent 标识，请核对名单。",
                        )
                    })?
                    .ok_or_else(|| {
                        AppError::new("agent_ambiguous", "成员重名，请用 agent 标识公布分工。")
                    })?;
                if published
                    .insert(target.run_id.clone(), description.to_owned())
                    .is_some()
                {
                    return Err(AppError::new("team_role", "同一位成员只需填写一次分工。"));
                }
                lines.push(format!("{} · {}", target.name, description));
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&lines.join("\n"));
        }
        if text.is_empty() || text.chars().count() > 20_000 {
            return Err(AppError::new(
                "invalid_message",
                "群聊发言须为 1 至 20,000 字。",
            ));
        }
        let mention = to
            .map(|name| self.resolve_target(&sender, name))
            .transpose()?;
        if let Some(target) = &mention {
            check_recipient(caller, target)?;
        }
        if let Some(sequence) = reply_to {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_messages
                 WHERE sequence=?1 AND root_run=?2 AND recipient='@team')",
                params![sequence, root],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(AppError::new(
                    "reply_missing",
                    "请用本次群聊里的 sequence 回复，或省略 replyTo 直接发言。",
                ));
            }
        }
        tx.execute(
            "INSERT INTO agent_messages(root_run,sender,recipient,body)
             VALUES(?1,?2,'@team',json_object('text',?3,'replyTo',?4,'to',?5,'at',strftime('%Y-%m-%dT%H:%M:%fZ','now'),'roles',json(?6)))",
            params![root, sender.session_id, text, reply_to, mention.map(|r|r.member.name),serde_json::to_string(&published).map_err(storage_error)?],
        )?;
        let sequence = tx.last_insert_rowid() as u32;
        tx.commit()?;
        Ok(sequence)
    }

    /// 只以群聊为准，按发言序号覆盖本次涉及的人。私信与个人提示不进入看板。
    pub fn team_roles(&self, root: &str) -> Result<BTreeMap<String, String>, AppError> {
        let mut stmt = self.connection.prepare_cached(
            "SELECT j.key,j.value FROM agent_messages m,json_each(m.body,'$.roles') j
             WHERE m.root_run=?1 AND m.recipient='@team'
               AND CASE WHEN json_valid(m.body) THEN m.body->>'$.roles' END<>'{}'
               AND json_type(m.body,'$.roles')='object'
             ORDER BY m.sequence",
        )?;
        stmt.query_map([root], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(Iterator::collect)
            .map_err(storage_error)
    }

    /// 单人收件和详情只取本人最后一次公开分工，避免每位成员都构建整张分工表。
    pub fn team_role(&self, run: &ChatRun) -> Result<Option<String>, AppError> {
        self.connection
            .prepare_cached(
                "SELECT j.value FROM agent_messages m,json_each(m.body,'$.roles') j
             WHERE m.root_run=?1 AND m.recipient='@team'
               AND CASE WHEN json_valid(m.body) THEN m.body->>'$.roles' END<>'{}' AND j.key=?2
             ORDER BY m.sequence DESC LIMIT 1",
            )?
            .query_row(params![run.root_run(), run.id], |row| row.get(0))
            .optional()
            .map_err(storage_error)
    }

    /// 聊天面板和当前成员共用这一份发言。不会混入点对点消息、个人提示或工具输入。
    pub fn team_posts(&self, root: &str, after: u32) -> Result<Vec<TeamPost>, AppError> {
        self.team_page(root, Some(after))
    }

    /// 仅返回未读用户补充、点名或本人私信的最新序号。通知不读取正文，也不生成已读回执。
    pub fn pending_team_notice(
        &self,
        run: &ChatRun,
        public_after: u32,
        private_after: u32,
    ) -> Result<u32, AppError> {
        // 四种通知各取命中的最新序号，避免每位成员在每次用工具前都扫描所有普通发言。
        self.connection
            .prepare_cached(
                "SELECT max(
                   coalesce((SELECT max(sequence) FROM agent_messages
                     WHERE root_run=?1 AND recipient=?2 AND sequence>?3),0),
                   coalesce((SELECT max(sequence) FROM agent_messages
                     WHERE root_run=?1 AND (recipient='@team' OR (?1=?6 AND recipient='@host')) AND sequence>?4
                     AND sender='@user'),0),
                   coalesce((SELECT max(sequence) FROM agent_messages
                     WHERE root_run=?1 AND recipient='@team' AND sequence>?4
                     AND CASE WHEN json_valid(body) THEN body->>'$.to' END=?5),0),
                   coalesce((SELECT max(sequence) FROM agent_messages
                     WHERE root_run=?1 AND recipient='@team' AND sequence>?4 AND sender<>?2
                     AND CASE WHEN json_valid(body) THEN body->>'$.plan' END='propose'
                     AND NOT EXISTS(SELECT 1 FROM team_receipts
                       WHERE post=agent_messages.sequence AND reader=?6)),0))",
            )?
            .query_row(
                params![
                    run.root_run(),
                    run.session_id,
                    private_after,
                    public_after,
                    run.member.name,
                    run.id
                ],
                |row| row.get(0),
            )
            .map_err(storage_error)
    }

    /// 制作期间只有用户的补充需要打断交付等待。正文仍沿群聊游标读取，不复制成私信。
    pub fn has_team_feedback(&self, root: &str, after: u32) -> Result<bool, AppError> {
        self.has_feedback(root, after, false)
    }

    pub fn has_member_feedback(&self, run: &ChatRun, after: u32) -> Result<bool, AppError> {
        self.has_feedback(run.root_run(), after, run.peer.is_none())
    }

    fn has_feedback(&self, root: &str, after: u32, root_member: bool) -> Result<bool, AppError> {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_messages WHERE root_run=?1 AND sequence>?2
             AND (recipient='@team' OR (?3 AND recipient='@host')) AND sender='@user')",
                params![root, after, root_member],
                |row| row.get(0),
            )
            .map_err(storage_error)
    }

    /// 成员按游标接续。发起者首次查看只需最近一页，避免长讨论永远停留在开头。
    pub fn team_page(&self, root: &str, after: Option<u32>) -> Result<Vec<TeamPost>, AppError> {
        self.public_posts(root, after, false, false)
    }

    /// @host 与 @team 分开保存。工具只能用当前运行的身份收件。
    pub fn member_posts(&self, run: &ChatRun, after: u32) -> Result<Vec<TeamPost>, AppError> {
        self.public_posts(
            run.root_run(),
            Some(after),
            run.independent,
            run.peer.is_none(),
        )
    }

    /// 独立构思只能收到用户的原话，旧任务里曾经公开过的同伴发言也不转交。
    pub fn user_feedback(&self, root: &str, after: u32) -> Result<Vec<TeamPost>, AppError> {
        self.public_posts(root, Some(after), true, false)
    }

    fn public_posts(
        &self,
        root: &str,
        after: Option<u32>,
        user_only: bool,
        root_member: bool,
    ) -> Result<Vec<TeamPost>, AppError> {
        let order = if after.is_some() { "ASC" } else { "DESC" };
        let mut stmt = self.connection.prepare_cached(
            &format!("SELECT m.sequence,r.id,json_extract(r.payload,'$.member.name'),json_extract(m.body,'$.at'),
                    json_extract(m.body,'$.text'),json_extract(m.body,'$.replyTo'),json_extract(m.body,'$.to'),
                    json_extract(m.body,'$.plan'),m.sender='@user'
             FROM agent_messages m
             LEFT JOIN agent_links a ON a.root_run=m.root_run AND a.session_id=m.sender
             JOIN chat_runs r ON r.id=coalesce(a.run_id,m.root_run)
             WHERE m.root_run=?1 AND (m.recipient='@team' OR (?4 AND m.recipient='@host'))
               AND m.sequence>?2 AND (NOT ?3 OR m.sender='@user')
             ORDER BY m.sequence {order} LIMIT 32"),
        )?;
        let mut posts = stmt
            .query_map(
                params![root, after.unwrap_or_default(), user_only, root_member],
                |row| {
                    Ok(TeamPost {
                        plan: row.get(7)?,
                        sequence: row.get(0)?,
                        run_id: if row.get::<_, bool>(8)? {
                            String::new()
                        } else {
                            row.get(1)?
                        },
                        name: if row.get::<_, bool>(8)? {
                            "用户".into()
                        } else {
                            row.get(2)?
                        },
                        at: row.get(3)?,
                        text: row.get(4)?,
                        reply_to: row.get(5)?,
                        to: row.get(6)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        if after.is_none() {
            posts.reverse();
        }
        Ok(posts)
    }

    /// 仅在群聊工具向本次读取者返回新消息时记录方向，界面浏览和历史翻页不产生交互。
    pub fn team_received(&mut self, caller: &str, posts: &[TeamPost]) -> Result<(), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let reader = running(&tx, caller)?;
        for post in posts
            .iter()
            .filter(|post| !post.run_id.is_empty() && post.run_id != caller)
        {
            receive_post(&tx, &reader, post.sequence, Some(&post.run_id))?;
        }
        tx.commit().map_err(storage_error)
    }

    pub fn agent_send(&mut self, caller: &str, agent: &str, body: &str) -> Result<i64, AppError> {
        if body.trim().is_empty() || body.chars().count() > 20_000 {
            return Err(AppError::new(
                "invalid_message",
                "消息须为 1 至 20,000 字。",
            ));
        }
        let tx = self.connection.unchecked_transaction()?;
        let sender = running(&tx, caller)?;
        let target = self.resolve_target(&sender, agent)?;
        check_recipient(caller, &target)?;
        tx.execute(
            "INSERT INTO agent_messages(root_run,sender,recipient,body) VALUES(?1,?2,?3,?4)",
            params![
                sender.root_run(),
                sender.session_id,
                target.session_id,
                body
            ],
        )?;
        let sequence = tx.last_insert_rowid();
        signal(
            &tx,
            sender.root_run(),
            caller,
            &target.id,
            AgentSignalKind::Message,
        )?;
        tx.commit()?;
        Ok(sequence)
    }

    pub fn agent_inbox(&self, caller: &str, after: u32) -> Result<Vec<AgentMessage>, AppError> {
        self.inbox_for(&running(&self.connection, caller)?, after)
    }

    fn inbox_for(&self, sender: &ChatRun, after: u32) -> Result<Vec<AgentMessage>, AppError> {
        let mut stmt=self.connection.prepare_cached("SELECT sequence,sender,body FROM agent_messages WHERE root_run=?1 AND recipient=?2 AND sequence>?3 ORDER BY sequence LIMIT 20")?;
        stmt.query_map(params![sender.root_run(), sender.session_id, after], |r| {
            Ok(AgentMessage {
                sequence: r.get(0)?,
                sender: r.get(1)?,
                body: r.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()
        .map_err(storage_error)
    }

    pub fn active_peers(&self, id: &str) -> Result<Vec<String>, AppError> {
        let mut stmt=self.connection.prepare_cached("SELECT a.run_id FROM agent_links a JOIN chat_runs r ON r.id=a.run_id WHERE a.root_run=?1 AND r.status='running'")?;
        stmt.query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()
            .map_err(storage_error)
    }
}
