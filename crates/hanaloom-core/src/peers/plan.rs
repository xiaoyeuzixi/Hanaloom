//! 两种方案都按同一版正文收集明确表态。进程退出、聊天措辞均不代表同意。
use super::{running, unavailable};
use crate::{AppError, Snapshot, Store, TaskMode};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub enum FeedbackMode {
    Record,
    Live,
    Queued(Option<u64>),
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PlanMember {
    pub run_id: String,
    pub name: String,
    /// 记录人持有正文，其他人须实际通过工具收到过同一版本。
    pub read: bool,
    pub agreed: bool,
    pub objection: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TeamPlan {
    /// 推荐方案达成共识即交付，不能进入制作。
    pub advisory: bool,
    /// 最近方案或用户意见的消息序号。修订时必须引用它，防止覆盖刚收到的意见。
    pub id: Option<u32>,
    pub text: Option<String>,
    pub feedback: Option<String>,
    pub members: Vec<PlanMember>,
    pub unanimous: bool,
    // 仅本次运行内的 team_plan read 返回对照材料，桌面和外部 MCP 的状态结构不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    reference: Option<Box<PlanReference>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanReference {
    original_request: Option<String>,
    user_updates: Vec<String>,
    #[serde(skip)]
    update_sequences: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    omitted_updates: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    superseded_plan: Option<SupersededPlan>,
}

impl TeamPlan {
    /// 只确认本次读方案实际返回的用户消息。省略的长历史和对其他成员隐藏的补充不在内。
    pub fn feedback_sequences(&self) -> impl Iterator<Item = u32> + '_ {
        self.reference
            .iter()
            .flat_map(|r| r.update_sequences.iter().copied())
            .chain(self.id.filter(|_| self.feedback.is_some()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SupersededPlan {
    id: u32,
    text: String,
}

fn changed() -> AppError {
    AppError::new(
        "plan_changed",
        "方案或用户意见已更新，请用 team_plan 的 read 查看最新内容和 id。",
    )
}

/// 公开发言是唯一记录。普通群聊正文即使写了“同意”也没有受信任的操作字段。
pub(crate) fn review(
    db: &Connection,
    root: &str,
    state: &Snapshot,
) -> Result<Option<TeamPlan>, AppError> {
    let session: Option<String> = db
        .prepare_cached("SELECT r.session_id FROM chat_runs r
         JOIN chat_runs first ON first.id=r.session_id AND first.session_id=r.session_id WHERE r.id=?1")
        .and_then(|mut stmt| stmt.query_row([root], |row| row.get(0)))
        .optional()?;
    let Some(task) = session
        .as_deref()
        .and_then(|id| state.task(id))
        .filter(|t| t.mode.reviews_plan())
    else {
        return Ok(None);
    };
    let selected = &task.start_members;
    let mut plan = TeamPlan {
        advisory: task.mode == TaskMode::DiscussPlan,
        id: None,
        text: None,
        feedback: None,
        members: Vec::new(),
        unanimous: false,
        reference: None,
    };
    if let Some((id, kind, text)) = db
        .prepare_cached(
            "SELECT sequence,body->>'$.plan',body->>'$.text' FROM agent_messages
         WHERE root_run=?1 AND recipient IN ('@team','@host')
           AND CASE WHEN json_valid(body) THEN body->>'$.plan' END IN ('propose','feedback')
         ORDER BY sequence DESC LIMIT 1",
        )
        .and_then(|mut stmt| {
            stmt.query_row([root], |r| {
                Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?))
            })
        })
        .optional()?
    {
        plan.id = Some(id);
        if kind == "propose" {
            plan.text = Some(text);
        } else {
            plan.feedback = Some(text);
        }
    }
    let mut stmt = db.prepare_cached(
        "SELECT r.id,r.payload->>'$.member.id',r.payload->>'$.member.name',m.body->>'$.plan',m.body->>'$.text',
            (r.session_id=(SELECT sender FROM agent_messages WHERE sequence=?2)
              OR EXISTS(SELECT 1 FROM team_receipts WHERE post=?2 AND reader=r.id))
         FROM chat_runs r LEFT JOIN agent_messages m ON m.sequence=(
           SELECT sequence FROM agent_messages WHERE root_run=?1 AND recipient='@team'
           AND sender=r.session_id AND sequence>?2 AND body->>'$.replyTo'=?2
           AND CASE WHEN json_valid(body) THEN body->>'$.plan' END IN ('agree','object')
           ORDER BY sequence DESC LIMIT 1)
         WHERE r.id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1)
         ORDER BY r.rowid"
    )?;
    let mut ids = std::collections::HashSet::new();
    let mut rows = stmt.query(params![root, plan.id])?;
    while let Some(row) = rows.next()? {
        ids.insert(row.get::<_, String>(1)?);
        let choice: Option<String> = row.get(3)?;
        plan.members.push(PlanMember {
            run_id: row.get(0)?,
            name: row.get(2)?,
            read: plan.text.is_some() && row.get(5)?,
            agreed: choice.as_deref() == Some("agree"),
            objection: if choice.as_deref() == Some("object") {
                row.get(4)?
            } else {
                None
            },
        });
    }
    plan.unanimous = plan.text.is_some()
        && !selected.is_empty()
        && selected.iter().all(|id| ids.contains(id))
        && plan.members.iter().all(|m| m.read && m.agreed);
    Ok(Some(plan))
}

/// 只从本次讨论所在项目的根会话取用户原文。当前待处理意见已在 feedback 内，
/// 换稿后它才进入 userUpdates。旧提案仅在没有有效正文时供对照，不参与表态。
fn reference(
    db: &Connection,
    actor: &crate::ChatRun,
    plan: &TeamPlan,
    host_only: bool,
) -> Result<Box<PlanReference>, AppError> {
    let mut stmt = db
        .prepare_cached(
            "WITH roots AS (
               SELECT r.id,r.rowid AS pos,r.payload->>'$.retryOf' AS retry FROM chat_runs r
               WHERE r.session_id=?1 AND r.payload->>'$.projectId'=?2
                 AND r.rowid<=(SELECT rowid FROM chat_runs WHERE id=?3)
             ), notes AS (
               SELECT r.pos,0 AS seq,CASE WHEN r.id=?1 THEN 'request' ELSE 'update' END AS kind,e.text
               FROM roots r JOIN chat_entries e ON e.run_id=r.id AND e.role='user' AND r.retry IS NULL
               WHERE r.id=?1 OR NOT ?6 OR ?7
               UNION ALL
               SELECT r.pos,m.sequence,'update',m.body->>'$.text' FROM roots r JOIN agent_messages m
                 ON m.root_run=r.id AND (m.recipient='@team' OR (?7 AND m.recipient='@host'))
                 AND m.sender='@user' AND m.sequence<>?4
             ), previous AS (
               SELECT r.pos,m.sequence,'previous',m.body->>'$.text' FROM roots r JOIN agent_messages m
                 ON m.root_run=r.id AND m.recipient='@team'
               WHERE ?5 AND CASE WHEN json_valid(m.body) THEN m.body->>'$.plan' END='propose'
               ORDER BY m.sequence DESC LIMIT 1
             )
             SELECT * FROM notes UNION ALL SELECT * FROM previous ORDER BY pos DESC,seq DESC",
        )?;
    let mut rows = stmt.query(params![
        actor.root_session(),
        actor.project_id,
        actor.root_run(),
        plan.id.unwrap_or_default(),
        plan.text.is_none(),
        host_only,
        actor.peer.is_none()
    ])?;
    let mut data = Box::<PlanReference>::default();
    let mut remaining = crate::chat::HISTORY_BUDGET;
    while let Some(row) = rows.next()? {
        let text: String = row.get(3)?;
        match row.get::<_, String>(2)?.as_str() {
            "request" => data.original_request = Some(text),
            "previous" => {
                data.superseded_plan = Some(SupersededPlan {
                    id: row.get(1)?,
                    text,
                });
            }
            _ if text.is_empty() => (),
            _ if text.len() > remaining || data.omitted_updates.is_some() => {
                *data.omitted_updates.get_or_insert(0) += 1;
            }
            _ => {
                remaining -= text.len();
                data.user_updates.push(text);
                let sequence: u32 = row.get(1)?;
                if sequence != 0 {
                    data.update_sequences.push(sequence);
                }
            }
        }
    }
    data.user_updates.reverse();
    data.update_sequences.reverse();
    Ok(data)
}

impl Store {
    pub fn team_plan(&self, root: &str) -> Result<Option<TeamPlan>, AppError> {
        review(&self.connection, root, self.dispatch_snapshot()?.as_ref())
    }

    /// 主持人收到的私有修改仍会使旧版表态失效。成员只能看到版本变化及后续公开提案。
    pub fn member_plan(&self, actor: &crate::ChatRun) -> Result<Option<TeamPlan>, AppError> {
        let state = self.dispatch_snapshot()?;
        let mut plan = review(&self.connection, actor.root_run(), &state)?;
        if actor.peer.is_some()
            && state
                .task(actor.root_session())
                .is_some_and(|t| t.host_id.is_some())
            && let Some(plan) = &mut plan
        {
            plan.feedback = None;
        }
        Ok(plan)
    }

    /// 工具只接受当前调用者的身份，所有表态与方案变更都在写入事务中再次核对。
    pub fn plan_action(
        &mut self,
        caller: &str,
        action: &str,
        id: Option<u32>,
        text: &str,
    ) -> Result<TeamPlan, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actor = running(&tx, caller)?;
        let root = actor.root_run();
        let state = Self::dispatch_snapshot_from(&tx, self.dispatch_cache.get_mut().as_ref())?;
        let plan = review(&tx, root, &state)?.ok_or_else(unavailable)?;
        let me = plan
            .members
            .iter()
            .find(|m| m.run_id == caller)
            .ok_or_else(unavailable)?;
        let text = text.trim();
        if text.chars().count() > 20_000 {
            return Err(AppError::new(
                "plan_length",
                "方案或意见请控制在 20,000 字以内。",
            ));
        }
        if action != "read" && plan.id != id {
            return Err(changed());
        }
        let mut write = false;
        match action {
            "read" => (),
            "propose" if !text.is_empty() => {
                write = plan.text.as_deref() != Some(text);
                // 已认可的决定不能被随手润色覆盖。真正需要更改时，任何成员都可以先指出问题。
                if write
                    && plan.members.iter().any(|m| m.agreed)
                    && plan.members.iter().all(|m| m.objection.is_none())
                {
                    return Err(AppError::new(
                        "plan_reviewing",
                        "当前方案已有人认可，尚无异议。可选建议请留在群聊。若有实质问题，先用 object 说明原因，再合并修改。",
                    ));
                }
            }
            "agree" | "object" => {
                if id.is_none() || plan.text.is_none() {
                    return Err(changed());
                }
                if !me.read {
                    return Err(AppError::new(
                        "plan_unread",
                        "请先用 team_plan 的 read 阅读完整方案，再独立表态。",
                    ));
                }
                if action == "object" && text.is_empty() {
                    return Err(AppError::new(
                        "plan_reason",
                        "请在 text 里说明需要解决的具体问题。",
                    ));
                }
                write = if action == "agree" {
                    !me.agreed
                } else {
                    me.objection.as_deref() != Some(text)
                };
            }
            "propose" => {
                return Err(AppError::new("plan_text", "请在 text 填写完整方案。"));
            }
            _ => {
                return Err(AppError::new(
                    "plan_action",
                    "请使用 read、propose、agree 或 object。提交方案请填写完整 text。",
                ));
            }
        }
        let mut result = if write {
            let message = if action == "agree" {
                "我认可这份方案。"
            } else {
                text
            };
            tx.execute(
                "INSERT INTO agent_messages(root_run,sender,recipient,body)
                 VALUES(?1,?2,'@team',json_object('plan',?3,'text',?4,'replyTo',?5,'at',strftime('%Y-%m-%dT%H:%M:%fZ','now')))",
                params![root,actor.session_id,action,message,id],
            )?;
            review(&tx, root, &state)?.ok_or_else(unavailable)?
        } else {
            plan
        };
        let hosted = state
            .task(actor.root_session())
            .is_some_and(|t| t.host_id.is_some());
        if hosted && actor.peer.is_some() {
            result.feedback = None;
        }
        if action == "read" {
            result.reference = Some(reference(&tx, &actor, &result, hosted)?);
        }
        if action == "read"
            && let Some(sequence) = result.id.filter(|_| result.text.is_some())
            && let Some(member) = result
                .members
                .iter_mut()
                .find(|m| m.run_id == caller && !m.read)
        {
            super::receive_post(&tx, &actor, sequence, None)?;
            member.read = true;
        }
        tx.commit()?;
        Ok(result)
    }

    /// 仅用户入口可投递补充。收件范围由已保存的任务确定。
    pub fn discussion_feedback(
        &mut self,
        session: &str,
        root: &str,
        request: &str,
        text: &str,
    ) -> Result<(), AppError> {
        self.post_feedback(session, root, request, text, None)
            .map(|_| ())
    }

    /// 桌面与 MCP 共用同一个去重键。重发已收妥的意见不要求讨论仍在进行。
    pub fn post_feedback(
        &mut self,
        session: &str,
        root: &str,
        request: &str,
        text: &str,
        external: Option<(u64, u32)>,
    ) -> Result<bool, AppError> {
        self.accept_feedback(session, root, request, text, external, FeedbackMode::Record)
            .map(|receipt| receipt.is_some())
    }

    /// 运行服务持有登记锁时，可原子接回先结束的收件人。重放请求不再启动或投递。
    pub fn accept_feedback(
        &mut self,
        session: &str,
        root: &str,
        request: &str,
        text: &str,
        external: Option<(u64, u32)>,
        mode: FeedbackMode,
    ) -> Result<Option<super::FeedbackDelivery>, AppError> {
        let text = text.trim();
        if uuid::Uuid::parse_str(request).is_err()
            || text.is_empty()
            || text.chars().count() > 20_000
        {
            return Err(AppError::new(
                "invalid_message",
                "请输入不超过 20,000 字的意见。",
            ));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((epoch, _)) = external {
            crate::mcp::check_epoch(&tx, epoch)?;
        }
        let source = crate::chat::load_run(&tx, root)?.ok_or_else(unavailable)?;
        if source.session_id != session || source.peer.is_some() {
            return Err(unavailable());
        }
        let existing: Option<String> = tx
            .query_row(
                "SELECT body->>'$.text' FROM agent_messages WHERE root_run=?1 AND sender='@user'
             AND body->>'$.request'=?2",
                params![root, request],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(old) = existing {
            return if old == text {
                Ok(None)
            } else {
                Err(changed())
            };
        }
        if let Some((_, revision)) = external
            && Store::dispatch_settings(&tx)?.1 != revision
        {
            return Err(AppError::new("conflict", "会话已更新，请核对后再发送。"));
        }
        let state = Self::dispatch_snapshot_from(&tx, self.dispatch_cache.get_mut().as_ref())?;
        let task = state
            .task(session)
            .filter(|t| t.mode != TaskMode::Single)
            .ok_or_else(unavailable)?;
        let hosted = task.host_id.is_some();
        if task.start_members.first() != Some(&source.member.id)
            || task
                .host_id
                .as_ref()
                .is_some_and(|id| id != &source.member.id)
            || !super::team_round(&tx, &state, session, root)?
            || !state
                .sessions
                .iter()
                .any(|s| s.id == session && !s.archived && s.project_id == source.project_id)
        {
            return Err(unavailable());
        }
        crate::library::ensure_session_open(&tx, &state, session)?;
        // 成员可能先于同伴结束。最后一位退出后由原会话开始新的用户请求。
        let listening: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE status='running'
             AND id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1))",
            [root],
            |r| r.get(0),
        )?;
        if !listening {
            return Err(AppError::new(
                "discussion_closing",
                "团队已经结束或正在整理结论，未发送这条补充。请在原会话继续。",
            ));
        }
        if let FeedbackMode::Queued(epoch) = mode {
            if let Some(epoch) = epoch {
                crate::mcp::check_epoch(&tx, epoch)?;
            }
            crate::chat::queue::consume(&tx, session, root, request, text, epoch)?;
        } else {
            crate::chat::queue::ensure_unqueued(&tx, request)?;
        }
        tx.execute(
            "INSERT INTO agent_messages(root_run,sender,recipient,body)
             VALUES(?1,'@user',?4,json_object('plan','feedback','text',?2,'request',?3,
             'at',strftime('%Y-%m-%dT%H:%M:%fZ','now')))",
            params![root, text, request, if hosted { "@host" } else { "@team" }],
        )?;
        let receipt = super::feedback::delivery(
            &tx,
            &state,
            source,
            hosted,
            !matches!(mode, FeedbackMode::Record),
        )?;
        tx.commit()?;
        Ok(Some(receipt))
    }
}
