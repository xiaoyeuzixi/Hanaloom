//! 团队是可复用的成员配置。任务保留创建时的分工，正文与执行状态沿用会话记录。
use crate::{
    AppError, ChatStart, ChatStatus, Member, PermissionMode, Session, Snapshot, Store,
    storage::storage_error,
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use ts_rs::TS;
mod projects;
pub use projects::{default_projects_root, new_task_folder};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub id: String,
    pub name: String,
    pub members: Vec<Member>,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub preset: TeamPrompt,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PromptMode {
    Inherit,
    #[default]
    Append,
    Replace,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct TeamPrompt {
    pub shared: String,
    /// 成员正文只保存在 Member 上。
    pub modes: BTreeMap<String, PromptMode>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct PromptLayer {
    pub mode: PromptMode,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct SessionPrompts {
    pub shared: PromptLayer,
    pub members: BTreeMap<String, PromptLayer>,
}

fn merge_prompt(base: String, mode: PromptMode, text: &str) -> String {
    match mode {
        PromptMode::Inherit => base,
        PromptMode::Replace => text.into(),
        PromptMode::Append if text.is_empty() => base,
        PromptMode::Append if base.is_empty() => text.into(),
        PromptMode::Append => format!("{base}\n\n{text}"),
    }
}

/// 预览和原生启动使用同一解析顺序，避免把合并后的内容再写回模板。
pub fn resolve_prompt(
    member: &Member,
    preset: &TeamPrompt,
    prompts: &SessionPrompts,
) -> Result<String, AppError> {
    let mode = preset.modes.get(&member.id).copied().unwrap_or_default();
    let mut text = merge_prompt(preset.shared.clone(), mode, &member.prompt);
    for layer in std::iter::once(&prompts.shared).chain(prompts.members.get(&member.id)) {
        text = merge_prompt(text, layer.mode, &layer.text);
    }
    if text.chars().count() > 12_000 {
        return Err(AppError::new(
            "invalid_prompt",
            &format!("「{}」合并后的提示词超过 12,000 字。", member.name),
        ));
    }
    Ok(text)
}

fn validate_prompts(
    members: &[Member],
    preset: &TeamPrompt,
    prompts: &SessionPrompts,
) -> Result<(), AppError> {
    if preset
        .modes
        .keys()
        .chain(prompts.members.keys())
        .any(|id| !members.iter().any(|m| &m.id == id))
        || std::iter::once(&preset.shared)
            .chain([&prompts.shared.text])
            .chain(prompts.members.values().map(|l| &l.text))
            .any(|s| s.chars().count() > 12_000)
    {
        return Err(AppError::new(
            "invalid_prompt",
            "请检查提示词长度和对应的成员。",
        ));
    }
    for member in members {
        resolve_prompt(member, preset, prompts)?;
    }
    Ok(())
}

/// 任务类型只表达用户选择的目标及其执行边界。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TaskMode {
    Brainstorm,
    DiscussPlan,
    DiscussThenBuild,
    #[default]
    Create,
    Swarm,
    Single,
}

impl TaskMode {
    /// 运行内工具与外部 MCP 公开同一份可创建的任务类型。
    pub const ALL: [Self; 6] = [
        Self::Brainstorm,
        Self::DiscussPlan,
        Self::DiscussThenBuild,
        Self::Create,
        Self::Swarm,
        Self::Single,
    ];

    pub fn read_only(self) -> bool {
        self == Self::Brainstorm || self.reviews_plan()
    }

    pub fn reviews_plan(self) -> bool {
        matches!(self, Self::DiscussPlan | Self::DiscussThenBuild)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TaskSource {
    pub session_id: String,
    pub run_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkTask {
    pub session_id: String,
    /// 主持人是名单里独立运行的普通 Agent，额外占一席。省略即由成员自主协作。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host_id: Option<String>,
    /// 仅用于从发起对话查看任务。工具授权独立校验，不信任界面提交的来源。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<TaskSource>,
    #[serde(default)]
    pub mode: TaskMode,
    pub goal: String,
    pub team_name: Option<String>,
    pub collaborators: Vec<Member>,
    /// 明确选择的启动名单。空数组表示仅保存。
    pub start_members: Vec<String>,
    #[serde(default)]
    pub preset: TeamPrompt,
    #[serde(default)]
    pub prompts: SessionPrompts,
}

impl WorkTask {
    /// 仅由已确认讨论产生的团队创作带有用户确认说明。
    pub fn confirmed_production(&self, state: &Snapshot) -> bool {
        self.mode == TaskMode::Create
            && self.source.as_ref().is_some_and(|source| {
                state.tasks.iter().any(|task| {
                    task.session_id == source.session_id && task.mode == TaskMode::DiscussThenBuild
                })
            })
    }

    /// 只在新建或切换主持人时复制首位工作成员的运行配置，不继承其个人职责。
    fn prepare_host(&mut self, primary: &Member) -> Result<(), AppError> {
        let Some(id) = &self.host_id else {
            return Ok(());
        };
        if matches!(self.mode, TaskMode::Single | TaskMode::Brainstorm)
            || uuid::Uuid::parse_str(id).is_err()
        {
            return Err(AppError::new(
                "invalid_host",
                "单 Agent 和头脑风暴独立完成，不使用主持人。请检查任务和主持人设置。",
            ));
        }
        let find = |key: &str| {
            std::iter::once(primary)
                .chain(&self.collaborators)
                .find(|m| m.id == key)
        };
        let first = self.start_members.iter().find(|m| *m != id);
        if first.is_none() && !self.start_members.is_empty() {
            return Err(AppError::new(
                "invalid_host",
                "主持人只负责协调，请另选工作成员。",
            ));
        }
        if find(id).is_none() {
            let mut host = first.and_then(|key| find(key)).unwrap_or(primary).clone();
            host.id = id.clone();
            host.prompt.clear();
            host.name = "主持人".into();
            let mut suffix = 2;
            while std::iter::once(primary)
                .chain(&self.collaborators)
                .any(|m| m.name == host.name)
            {
                host.name = format!("主持人 {suffix}");
                suffix += 1;
            }
            self.collaborators.push(host);
        }
        if !self.start_members.is_empty() && self.start_members.first() != Some(id) {
            if self.start_members.contains(id) {
                return Err(AppError::new(
                    "invalid_host",
                    "请将主持人作为会话成员，工作成员按原分工并行加入。",
                ));
            }
            self.start_members.insert(0, id.clone());
        }
        Ok(())
    }

    pub fn check_size(&self, total: usize) -> Result<(), AppError> {
        if total > usize::from(crate::MAX_CONCURRENT_RUNS) {
            return Err(AppError::new(
                "team_size",
                "单次任务最多 400 人，包含主持人。",
            ));
        }
        let workers = total.saturating_sub(usize::from(self.host_id.is_some()));
        if self.mode != TaskMode::Swarm && workers >= 10 {
            return Err(AppError::new(
                "swarm_required",
                "10 位及以上的工作成员请使用 Agent 集群。主持人另计。",
            ));
        }
        Ok(())
    }

    fn check_selection(&self, roster: &[Member]) -> Result<(), AppError> {
        let mut available: HashSet<_> = roster.iter().map(|m| &m.id).collect();
        if self.start_members.iter().any(|id| !available.remove(id)) {
            return Err(AppError::new(
                "invalid_selection",
                "启动名单有重复或不存在的成员。",
            ));
        }
        Ok(())
    }

    fn selected_peers(&self) -> Vec<Member> {
        let selected: HashSet<_> = self.start_members.iter().collect();
        self.collaborators
            .iter()
            .filter(|m| selected.contains(&m.id))
            .cloned()
            .collect()
    }
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TaskRun {
    pub session_id: String,
    pub run_id: String,
    pub status: ChatStatus,
    pub agents: u32,
    pub errors: u32,
}

#[derive(Debug, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlanPosition {
    Waiting,
    Agreed,
    Objected,
}

/// 只包含可见的运行进度，不传递成员提示词、连接配置或原始工具数据。
#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TaskMemberActivity {
    pub run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub role: Option<String>,
    pub agent: String,
    pub member_id: String,
    pub name: String,
    pub runtime: String,
    pub status: ChatStatus,
    pub message: String,
    pub activity: Option<String>,
    pub reply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub position: Option<PlanPosition>,
}

/// 只读结果视图，不在聊天记录中再存一份总结。未完成的运行仍可从详情查看过程。
#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TaskResults {
    pub plan: Option<crate::TeamPlan>,
    pub replies: Vec<crate::ChatEntry>,
}

fn invalid() -> AppError {
    AppError::new("invalid_task", "请检查任务名称、目标和成员设置。")
}

pub fn validate_roster(state: &Snapshot, members: &[Member]) -> Result<(), AppError> {
    if members.is_empty() || members.len() > usize::from(crate::MAX_CONCURRENT_RUNS) {
        return Err(invalid());
    }
    let mut seen = HashSet::new();
    for member in members {
        if !seen.insert(&member.id) {
            return Err(AppError::new(
                "duplicate_member",
                "同一成员重复添加，请检查团队。",
            ));
        }
        crate::validate_members(std::slice::from_ref(member), state)?;
    }
    Ok(())
}

impl Snapshot {
    pub fn task(&self, session: &str) -> Option<&WorkTask> {
        self.tasks.iter().find(|t| t.session_id == session)
    }

    pub(crate) fn check_production(
        &self,
        db: &Connection,
        source: &TaskSource,
        proposal: u32,
    ) -> Result<String, AppError> {
        crate::library::ensure_session_open(db, self, &source.session_id)?;
        ensure_discussion_idle(db, &source.session_id)?;
        let latest = latest_request(db, &source.session_id)?;
        if latest.as_ref() != Some(&source.run_id) {
            return Err(AppError::new(
                "discussion_changed",
                "讨论已更新，请查看最新方案。",
            ));
        }
        let plan = crate::peers::review_plan(db, &source.run_id, self)?.ok_or_else(invalid)?;
        if plan.advisory {
            return Err(AppError::new(
                "advisory_only",
                "讨论方案只给出共同建议。只有讨论后制作可以确认开工。",
            ));
        }
        // 已经全员独立认可，仅等待进程退出而被保护性暂停时，保留用户确认权。
        // 仍在运行、手动停止、出错或未认可的成员均不能通过这里。
        let incomplete: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE status<>'completed'
             AND NOT (status='paused' AND payload->>'$.reviewPause' IS NOT NULL)
             AND id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1))",
            [&source.run_id],
            |r| r.get(0),
        )?;
        if incomplete || !plan.unanimous || plan.id != Some(proposal) {
            return Err(AppError::new(
                "discussion_incomplete",
                "所有成员都明确认可当前方案后，才能确认制作。",
            ));
        }
        if self.tasks.iter().any(|t| t.source.as_ref() == Some(source)) {
            return Err(AppError::new(
                "production_exists",
                "这一版方案已有制作任务，请打开原任务。",
            ));
        }
        plan.text.ok_or_else(invalid)
    }

    pub(crate) fn save_team(&mut self, mut team: Team) -> Result<(), AppError> {
        team.name = team.name.trim().into();
        if uuid::Uuid::parse_str(&team.id).is_err()
            || team.name.is_empty()
            || team.name.chars().count() > 80
        {
            return Err(AppError::new(
                "invalid_team",
                "请输入不超过 80 字的团队名称。",
            ));
        }
        validate_roster(self, &team.members)?;
        validate_prompts(&team.members, &team.preset, &SessionPrompts::default())?;
        if !team.project_id.is_empty() && !self.projects.iter().any(|p| p.id == team.project_id) {
            return Err(AppError::new("project_missing", "请选择可用的团队项目。"));
        }
        if let Some(old) = self.teams.iter_mut().find(|item| item.id == team.id) {
            *old = team;
        } else {
            self.teams.push(team);
        }
        Ok(())
    }

    pub(crate) fn save_task(
        &mut self,
        db: &Connection,
        mut session: Session,
        mut task: WorkTask,
    ) -> Result<(), AppError> {
        crate::peers::require_user_session(db, &session.id)?;
        crate::library::ensure_session_open(db, self, &session.id)?;
        if session.archived
            || task.session_id != session.id
            || session.members.len() != 1
            || task.goal.trim().is_empty()
            || task.goal.chars().count() > 20_000
            || task
                .team_name
                .as_ref()
                .is_some_and(|name| name.trim().is_empty() || name.chars().count() > 80)
            || self.chat_draft.as_ref().is_some_and(|d| d.id == session.id)
        {
            return Err(invalid());
        }
        if task.mode == TaskMode::Single && task.start_members.len() > 1 {
            return Err(AppError::new(
                "single_agent",
                "单 Agent 任务只能选择一位成员。",
            ));
        }
        task.prepare_host(&session.members[0])?;
        task.check_size(task.start_members.len())?;
        if task.mode.read_only() {
            for member in session
                .members
                .iter_mut()
                .chain(task.collaborators.iter_mut())
            {
                member.permission = PermissionMode::ReadOnly;
            }
        }
        let mut roster = session.members.clone();
        roster.extend_from_slice(&task.collaborators);
        validate_roster(self, &roster)?;
        task.check_selection(&roster)?;
        validate_prompts(&roster, &task.preset, &task.prompts)?;
        // 首位被选中的成员承载可见会话，名单原来的第一位不享有隐式启动权。
        if let Some(first) = task.start_members.first()
            && let Some(index) = task.collaborators.iter().position(|m| &m.id == first)
        {
            let chosen = task.collaborators.remove(index);
            task.collaborators
                .insert(0, std::mem::replace(&mut session.members[0], chosen));
        }
        if roster.iter().any(|m| {
            !crate::permits_project_mode(
                &m.runtime.0,
                &m.permission,
                !session.project_id.is_empty(),
            )
        }) {
            return Err(AppError::new(
                "permission_unsupported",
                "有成员无法提供所选文件权限，请检查成员设置。",
            ));
        }
        let started: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE session_id=?1)",
            [&session.id],
            |r| r.get(0),
        )?;
        if started {
            return Err(AppError::new(
                "task_started",
                "任务已开始。请在原会话补充要求，或复制为新任务。",
            ));
        }
        if let Some(previous) = self
            .tasks
            .iter_mut()
            .find(|t| t.session_id == task.session_id)
        {
            let old = self
                .sessions
                .iter_mut()
                .find(|s| s.id == session.id)
                .ok_or_else(invalid)?;
            *old = session;
            *previous = task;
        } else {
            if self.sessions.iter().any(|s| s.id == session.id) {
                return Err(invalid());
            }
            self.tasks.push(task);
            self.sessions.push(session);
        }
        Ok(())
    }
}

pub(crate) fn ensure_discussion_idle(db: &Connection, session: &str) -> Result<(), AppError> {
    let active: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_runs WHERE status IN ('running','cancelling')
         AND (session_id=?1 OR id IN (SELECT run_id FROM agent_links WHERE root_session=?1)))",
        [session],
        |row| row.get(0),
    )?;
    if active {
        return Err(AppError::new(
            "chat_busy",
            "团队还在整理结论，意见已保留。请等成员结束发言后发送。",
        ));
    }
    Ok(())
}

/// 启动记录和用户原文在同一事务写入。按会话消息索引取最后一次发起，忽略迟到的回复。
pub(crate) fn latest_request(db: &Connection, session: &str) -> Result<Option<String>, AppError> {
    db.prepare_cached("SELECT run_id FROM chat_entries WHERE session_id=?1 AND role='user' ORDER BY sequence DESC LIMIT 1")
        .and_then(|mut stmt| stmt.query_row([session], |row| row.get(0)))
        .optional()
        .map_err(storage_error)
}

/// 临时受邀成员没有写入团队预设。只从同项目的真实团队运行取回原身份，排除旧私聊。
pub(crate) fn invited_members(
    db: &Connection,
    session: &str,
    project: &str,
    member: Option<&str>,
) -> Result<Vec<Member>, AppError> {
    let mut stmt = db.prepare_cached(
        "SELECT c.payload->'$.member',c.status FROM agent_links a JOIN chat_runs c ON c.id=a.run_id
         JOIN chat_runs root ON root.id=a.root_run
         WHERE a.root_session=?1 AND c.payload->>'$.projectId'=?2
           AND (root.id=?1 OR root.payload->>'$.teamContinuation'=1)
           AND (c.payload->>'$.peer.parentRun' IS NOT NULL OR c.status IN ('cancelled','cancelling'))
           AND (?3 IS NULL OR c.payload->>'$.member.id'=?3)
         ORDER BY a.rowid DESC",
    )?;
    let mut rows = stmt.query(rusqlite::params![session, project, member])?;
    let mut members = Vec::new();
    let mut seen = HashSet::new();
    while let Some(row) = rows.next()? {
        let person: Member = serde_json::from_str(row.get_ref(0)?.as_str().map_err(storage_error)?)
            .map_err(storage_error)?;
        // 以最后一次邀请为准。新的停止记录不能被更早的成功交付覆盖。
        if seen.insert(person.id.clone())
            && !matches!(
                row.get_ref(1)?.as_str().map_err(storage_error)?,
                "cancelled" | "cancelling"
            )
        {
            members.push(person);
        }
    }
    Ok(members)
}

impl Store {
    /// 仅向同任务的 Agent 返回原来可邀请的名单。临时成员也必须沿用原先的权限与型号。
    pub fn team_roster(&self, run: &crate::ChatRun) -> Result<Vec<Member>, AppError> {
        let state = self.dispatch_snapshot()?;
        let Some(task) = state.task(run.root_session()) else {
            return Ok(vec![]);
        };
        let mut roster = task.collaborators.clone();
        if run.root_run() != run.root_session() {
            let known = roster.iter().map(|m| m.id.clone()).collect::<HashSet<_>>();
            roster.extend(
                invited_members(&self.connection, run.root_session(), &run.project_id, None)?
                    .into_iter()
                    .filter(|m| !known.contains(&m.id)),
            );
        }
        Ok(roster)
    }

    /// 根运行号和会话必须匹配，续聊不能混入其他回合或旧的返工前回复。
    pub fn task_results(&self, session: &str, root: &str) -> Result<TaskResults, AppError> {
        let state = self.dispatch_snapshot()?;
        let task = state.task(session).ok_or_else(invalid)?;
        let valid = self
            .connection
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM chat_runs WHERE id=?2 AND session_id=?1)")
            .and_then(|mut stmt| stmt.query_row([session, root], |row| row.get::<_, bool>(0)))?;
        if !valid {
            return Err(invalid());
        }
        let mut stmt = self.connection.prepare_cached(
            "SELECT e.sequence,r.id,e.text FROM chat_runs r
             JOIN chat_entries e ON e.sequence=(SELECT c.sequence FROM chat_entries c
               WHERE c.run_id=r.id AND c.role='assistant' AND length(trim(c.text))>0
               AND c.sequence>coalesce(r.payload->>'$.wakeAfter',0) ORDER BY c.sequence DESC LIMIT 1)
             WHERE r.id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1)
             AND r.status='completed' ORDER BY r.rowid",
        )?;
        let mut replies = stmt
            .query_map([root], |row| {
                Ok(crate::ChatEntry {
                    sequence: row.get(0)?,
                    run_id: row.get(1)?,
                    text: row.get(2)?,
                    role: crate::ChatRole::Assistant,
                    images: Vec::new(),
                    external: false,
                    citations: None,
                    paragraph_refs: None,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        self.resolve_citations(&mut replies)?;
        Ok(TaskResults {
            plan: if task.mode.reviews_plan() {
                crate::peers::review_plan(&self.connection, root, &state)?
            } else {
                None
            },
            replies,
        })
    }

    /// 外部调用只能定位可确认的方案。实际制作仍由桌面用户点击时重新核对。
    pub fn check_production_request(
        &self,
        source: &TaskSource,
        proposal: u32,
    ) -> Result<(), AppError> {
        self.dispatch_snapshot()?
            .check_production(&self.connection, source, proposal)
            .map(|_| ())
    }

    /// 方案可能省略预算、单位等原始条件。制作时只沿用用户在确认前给出的公开要求，
    /// 不把队友的草稿、私信和其他项目的上下文交给制作成员。
    pub fn production_context(&self, task: &WorkTask, project: &str) -> Result<String, AppError> {
        let Some(source) = &task.source else {
            return Ok(String::new());
        };
        let mut query = self.connection.prepare_cached(
            "WITH roots AS (
                SELECT r.id,r.rowid AS pos FROM chat_runs r JOIN chat_runs approved
                ON approved.id=?2 AND approved.session_id=?1 AND r.rowid<=approved.rowid
                WHERE r.session_id=?1 AND r.payload->>'$.projectId'=approved.payload->>'$.projectId'
                AND (r.payload->>'$.projectId'=?3 OR r.payload->>'$.projectId'='')
             ), notes AS (
                SELECT r.pos,0 AS seq,e.text FROM roots r JOIN chat_entries e ON e.run_id=r.id
                WHERE e.role='user' AND (r.id=?1 OR NOT ?4)
                UNION ALL
                SELECT r.pos,m.sequence,m.body->>'$.text' FROM roots r JOIN agent_messages m
                ON m.root_run=r.id AND m.sender='@user' AND m.recipient='@team'
             ) SELECT text FROM notes ORDER BY pos DESC,seq DESC",
        )?;
        let hosted = self
            .dispatch_snapshot()?
            .task(&source.session_id)
            .is_some_and(|t| t.host_id.is_some());
        let mut rows = query.query(rusqlite::params![
            source.session_id,
            source.run_id,
            project,
            hosted
        ])?;
        let mut context = crate::chat::RecentContext::new(String::new());
        let mut omitted = 0;
        while let Some(row) = rows.next()? {
            let text: String = row.get(0)?;
            if task.goal.contains(text.trim()) {
                continue;
            }
            if omitted > 0 || !context.push("\n[确认前的用户要求]\n".into(), &text) {
                omitted += 1;
            }
        }
        Ok(context.finish(omitted))
    }

    /// 从原会话继续时，讨论共享公开方案，独立构思与制作只接续本人的答复。
    pub fn discussion_context(&self, input: &ChatStart) -> Result<String, AppError> {
        let member = input.session.members.first().ok_or_else(invalid)?;
        self.member_context(input, &member.id)
    }

    pub fn member_context(&self, input: &ChatStart, member: &str) -> Result<String, AppError> {
        self.team_context(
            &input.session.id,
            &input.session.project_id,
            input.retry_of.as_deref(),
            member,
            None,
        )
    }

    pub fn team_context(
        &self,
        session: &str,
        project: &str,
        exclude: Option<&str>,
        member: &str,
        before: Option<u32>,
    ) -> Result<String, AppError> {
        self.team_context_with_limit(
            session,
            project,
            exclude,
            member,
            before,
            crate::chat::HISTORY_BUDGET,
        )
    }

    pub(crate) fn team_context_with_limit(
        &self,
        session: &str,
        project: &str,
        exclude: Option<&str>,
        member: &str,
        before: Option<u32>,
        budget: usize,
    ) -> Result<String, AppError> {
        let state = self.dispatch_snapshot()?;
        let task = state.task(session).ok_or_else(invalid)?;
        let is_host = task.host_id.as_deref() == Some(member);
        let mut stmt = self
            .connection
            .prepare_cached(
                "WITH rounds AS (
               SELECT r.id,r.rowid AS position,r.status FROM chat_runs r WHERE r.session_id=?1
               AND r.payload->>'$.projectId'=?2 AND (?3 IS NULL OR r.id<>?3)
               AND r.id NOT IN (SELECT payload->>'$.retryOf' FROM chat_runs
                 WHERE session_id=?1 AND payload->>'$.retryOf' IS NOT NULL)
               AND (r.id=?1 OR r.payload->>'$.teamContinuation'=1 OR EXISTS (SELECT 1 FROM agent_links a JOIN chat_runs c ON c.id=a.run_id
                 WHERE a.root_run=r.id AND c.payload->>'$.peer.parentRun' IS NULL)
                 OR ?6))
             , latest AS (
               SELECT * FROM rounds r WHERE NOT ?5 ORDER BY EXISTS (
                 SELECT 1 FROM agent_messages m WHERE m.root_run=r.id AND m.recipient='@team'
                   AND m.body->>'$.plan'='propose') DESC, position DESC LIMIT 1)
             , unfinished AS (
               SELECT r.id,r.position FROM rounds r WHERE r.position=(SELECT max(position) FROM rounds)
                 AND NOT ?5
                 AND EXISTS (SELECT 1 FROM chat_runs c WHERE c.id IN (
                   SELECT r.id UNION ALL SELECT run_id FROM agent_links WHERE root_run=r.id)
                   AND c.payload->>'$.reviewPause' IS NOT NULL)
                 AND NOT EXISTS (SELECT 1 FROM agent_messages m WHERE m.root_run=r.id
                   AND m.recipient='@team' AND m.body->>'$.plan'='propose'))
             , history AS (
               SELECT r.position,0 AS ord,e.role,e.text FROM rounds r JOIN chat_entries e ON e.run_id=r.id
                 WHERE e.role='user' AND (r.id=?1 OR ?7)
               UNION ALL
               SELECT r.position,m.sequence,'user',m.body->>'$.text' FROM rounds r JOIN agent_messages m
                 ON m.root_run=r.id AND m.sender='@user' AND (m.recipient='@team' OR (?8 AND m.recipient='@host'))
                 AND (?9 IS NULL OR m.sequence<?9)
               UNION ALL
               SELECT r.position,1,'agent_start',e.text FROM rounds r JOIN agent_links a ON a.root_run=r.id
                 JOIN chat_runs c ON c.id=a.run_id AND c.payload->>'$.member.id'=?4
                 JOIN chat_entries e ON e.run_id=c.id AND e.role='user'
                 WHERE c.payload->>'$.peer.parentRun' IS NOT NULL
               UNION ALL
               SELECT r.position,m.sequence,'team_chat',m.body->>'$.text'
               FROM rounds r JOIN agent_messages m ON m.root_run=r.id AND m.recipient='@team'
                 AND CASE WHEN json_valid(m.body) THEN m.body->>'$.roles' END<>'{}'
                 AND NOT ?10
               UNION ALL
               SELECT r.position,2147483647,'assistant',(
                 SELECT e.text FROM chat_runs c JOIN chat_entries e ON e.run_id=c.id
                 WHERE c.id IN (SELECT r.id UNION ALL SELECT run_id FROM agent_links WHERE root_run=r.id)
                   AND c.payload->>'$.member.id'=?4 AND (c.status='completed' OR ?9 IS NOT NULL) AND e.role='assistant'
                   AND length(trim(e.text))>0 ORDER BY e.sequence DESC LIMIT 1)
               FROM rounds r WHERE ?5
               UNION ALL
               SELECT r.position,m.sequence,'未定稿的公开意见 · '||(c.payload->>'$.member.name'),
                 substr(m.body->>'$.text',1,1200)
               FROM unfinished r JOIN agent_messages m ON m.root_run=r.id AND m.recipient='@team'
                 AND m.body->>'$.plan' IS NULL AND m.sequence=(
                   SELECT max(n.sequence) FROM agent_messages n WHERE n.root_run=m.root_run
                     AND n.sender=m.sender AND n.recipient='@team' AND n.body->>'$.plan' IS NULL)
               LEFT JOIN agent_links a ON a.root_run=r.id AND a.session_id=m.sender
               JOIN chat_runs c ON c.id=coalesce(a.run_id,r.id)
               UNION ALL
               SELECT r.position,m.sequence,'未解决的成员异议',m.body->>'$.text'
               FROM latest r JOIN agent_messages m ON m.root_run=r.id AND m.recipient='@team'
                 AND m.body->>'$.plan'='object' AND m.body->>'$.replyTo'=(
                   SELECT sequence FROM agent_messages WHERE root_run=r.id AND recipient='@team'
                     AND body->>'$.plan'='propose' ORDER BY sequence DESC LIMIT 1)
                 AND NOT EXISTS (SELECT 1 FROM agent_messages n WHERE n.root_run=r.id
                   AND n.recipient='@team' AND n.sender=m.sender AND n.sequence>m.sequence
                   AND n.body->>'$.plan' IN ('agree','object'))
               UNION ALL
               SELECT r.position,2147483647,'assistant',coalesce(
                 (SELECT m.body->>'$.text' FROM agent_messages m WHERE m.root_run=r.id
                   AND m.recipient='@team' AND m.body->>'$.plan'='propose' ORDER BY m.sequence DESC LIMIT 1),
                 (SELECT e.text FROM chat_entries e WHERE e.run_id=r.id AND e.role='assistant'
                   AND ?7 AND r.status='completed' ORDER BY e.sequence DESC LIMIT 1))
               FROM latest r)
             SELECT role,text FROM history WHERE text IS NOT NULL ORDER BY position DESC,ord DESC",
            )?;
        let mut rows = stmt.query(rusqlite::params![
            session,
            project,
            exclude,
            member,
            !task.mode.reviews_plan(),
            task.mode.read_only() && task.start_members.len() == 1,
            task.host_id.is_none() || is_host,
            is_host,
            before,
            task.mode == TaskMode::Brainstorm
        ])?;
        let mut context = crate::chat::RecentContext::new(String::new());
        context.limit_to(budget);
        let mut omitted = 0;
        while let Some(row) = rows.next()? {
            let role: String = row.get(0)?;
            let text: String = row.get(1)?;
            if omitted > 0 || !context.push(format!("\n[{role}]\n"), &text) {
                omitted += 1;
            }
        }
        Ok(context.finish(omitted))
    }

    /// 主持人独收续聊，可按需邀请原成员。自主协作沿用用户选中的成员。
    pub fn discussion_members(
        &mut self,
        input: &ChatStart,
    ) -> Result<Option<Vec<Member>>, AppError> {
        let state = self.dispatch_snapshot()?;
        let Some(task) = state
            .task(&input.session.id)
            .filter(|task| task.mode != TaskMode::Single)
        else {
            return Ok(None);
        };
        if self.chat_run(&task.session_id)?.is_none() {
            return Err(AppError::new("task_pending", "请先启动任务。"));
        }
        ensure_discussion_idle(&self.connection, &task.session_id)?;
        let mut peers = task.selected_peers();
        if task.start_members.first() != input.session.members.first().map(|m| &m.id)
            || peers.len() + 1 != task.start_members.len()
            || (task.mode.read_only()
                && peers
                    .iter()
                    .any(|m| m.permission != PermissionMode::ReadOnly))
            || !state
                .sessions
                .iter()
                .any(|s| s.id == task.session_id && s.project_id == input.session.project_id)
        {
            return Err(AppError::new(
                "invalid_selection",
                "原团队成员或项目已变化，请核对后再继续。",
            ));
        }
        if task.host_id.is_some() {
            peers.clear();
        } else if !task.mode.read_only() {
            let selected = task.start_members.iter().collect::<HashSet<_>>();
            peers.extend(
                invited_members(
                    &self.connection,
                    &task.session_id,
                    &input.session.project_id,
                    None,
                )?
                .into_iter()
                .filter(|m| !selected.contains(&m.id)),
            );
            task.check_size(peers.len() + 1)?;
        }
        if peers.len() + 1
            > crate::chat::available_runs(&self.connection, state.max_concurrent_runs)?
        {
            return Err(AppError::new(
                "busy",
                "可用名额不足，暂时无法继续团队任务。",
            ));
        }
        Ok(Some(peers))
    }

    /// 任务面板展示最新一次团队请求。成员立场来自原始表态，和进程是否结束分开。
    pub fn task_activity(&self, id: &str) -> Result<Vec<TaskMemberActivity>, AppError> {
        let state = self.dispatch_snapshot()?;
        let Some(task) = state.task(id).filter(|t| t.mode != TaskMode::Single) else {
            return self.round_activity(id);
        };
        let Some(root) = latest_request(&self.connection, id)? else {
            return self.round_activity(id);
        };
        let mut members = self.round_activity(&root)?;
        if task.mode.reviews_plan()
            && let Some(plan) = crate::peers::review_plan(&self.connection, &root, &state)?
        {
            for (member, vote) in members.iter_mut().zip(plan.members) {
                if member.run_id == vote.run_id {
                    member.position = Some(if vote.agreed {
                        PlanPosition::Agreed
                    } else if vote.objection.is_some() {
                        PlanPosition::Objected
                    } else {
                        PlanPosition::Waiting
                    });
                }
            }
        }
        Ok(members)
    }

    pub fn round_activity(&self, id: &str) -> Result<Vec<TaskMemberActivity>, AppError> {
        let mut roles = self.team_roles(id)?;
        let mut stmt = self.connection.prepare_cached(
            "SELECT r.payload, (SELECT substr(text,1,2000) FROM chat_entries e WHERE e.run_id=r.id AND e.role='assistant' AND e.sequence>coalesce(r.payload->>'$.wakeAfter',0) ORDER BY sequence DESC LIMIT 1),
                 (SELECT substr(json_extract(t.detail,'$.label'),1,180) FROM run_trace t
                  WHERE t.run_id=r.id AND t.kind='\"activity\"' ORDER BY t.sequence DESC LIMIT 1)
             FROM chat_runs r WHERE r.id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1)
             ORDER BY r.rowid"
        )?;
        stmt.query_map([id], |row| {
            let run = crate::chat::run_from_row(row)?;
            Ok(TaskMemberActivity {
                role: roles.remove(&run.id),
                run_id: run.id,
                agent: run.session_id,
                member_id: run.member.id,
                name: run.member.name,
                runtime: run.member.runtime.0,
                status: run.status,
                message: run.message,
                activity: row.get(2)?,
                reply: row.get(1)?,
                position: None,
            })
        })?
        .collect::<Result<_, _>>()
        .map_err(storage_error)
    }

    /// 每个任务采用同一个请求号作为启动凭据。重复点击或断线后重试不会再次启动成员。
    pub fn task_input(
        &self,
        id: &str,
        revision: u32,
    ) -> Result<(ChatStart, Vec<Member>, TaskMode), AppError> {
        let state = self.dispatch_snapshot()?;
        let task = state.task(id).ok_or_else(invalid)?;
        let session = state
            .sessions
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(invalid)?;
        let selected = task.selected_peers();
        if self.chat_run(id)?.is_none() {
            task.check_size(task.start_members.len())?;
            if state.revision != revision {
                return Err(AppError::new("conflict", "任务已更新，请核对后再启动。"));
            }
            if task.start_members.first() != session.members.first().map(|m| &m.id)
                || task.start_members.len() != 1 + selected.len()
            {
                return Err(AppError::new(
                    "invalid_selection",
                    "请先选择本次要启动的成员。",
                ));
            }
            let mut roster = session.members.clone();
            roster.extend_from_slice(&selected);
            validate_roster(&state, &roster)?;
            if task.mode.read_only()
                && roster
                    .iter()
                    .any(|m| m.permission != PermissionMode::ReadOnly)
            {
                return Err(AppError::new(
                    "discussion_read_only",
                    "讨论阶段只允许使用只读权限，请核对成员设置。",
                ));
            }
            crate::library::ensure_session_open(&self.connection, &state, id)?;
            if roster.len()
                > crate::chat::available_runs(&self.connection, state.max_concurrent_runs)?
            {
                return Err(AppError::new(
                    "busy",
                    "当前空闲运行名额不足，任务已保留。请稍后启动或调整并发上限。",
                ));
            }
        }
        Ok((
            ChatStart {
                request_id: id.into(),
                expected_revision: revision,
                session: session.clone(),
                text: task.goal.clone(),
                image_ids: vec![],
                retry_of: None,
            },
            selected,
            task.mode,
        ))
    }

    pub fn task_runs(&self) -> Result<Vec<TaskRun>, AppError> {
        self.task_runs_for(&self.dispatch_snapshot()?.tasks)
    }

    /// MCP 只需当前页的运行状态，界面则使用全量名单。两者共用相同的统计规则。
    pub fn task_runs_for(&self, tasks: &[WorkTask]) -> Result<Vec<TaskRun>, AppError> {
        if tasks.is_empty() {
            return Ok(Vec::new());
        }
        let tasks: Vec<_> = tasks
            .iter()
            .map(|t| (&t.session_id, t.mode != TaskMode::Single))
            .collect();
        let mut stmt=self.connection.prepare_cached(
            "SELECT r.session_id,r.id,CASE
             WHEN EXISTS(SELECT 1 FROM agent_links a JOIN chat_runs c ON c.id=a.run_id WHERE a.root_run=r.id AND c.status='running') THEN 'running'
             WHEN r.status NOT IN ('running','cancelling') AND EXISTS(SELECT 1 FROM agent_links a JOIN chat_runs c ON c.id=a.run_id WHERE a.root_run=r.id AND c.status='cancelling') THEN 'cancelling'
             WHEN r.status NOT IN ('running','cancelling') AND (r.payload->>'$.reviewPause' IS NOT NULL OR EXISTS(
                 SELECT 1 FROM agent_links a JOIN chat_runs c ON c.id=a.run_id WHERE a.root_run=r.id AND c.payload->>'$.reviewPause' IS NOT NULL)) THEN 'paused'
             ELSE r.status END,1+(SELECT count(DISTINCT session_id) FROM agent_links WHERE root_run=r.id),
             (r.status IN ('failed','interrupted') AND r.payload->>'$.reviewPause' IS NULL)+(SELECT count(*) FROM agent_links a JOIN chat_runs c ON c.id=a.run_id WHERE a.root_run=r.id AND c.status IN ('failed','interrupted') AND c.payload->>'$.reviewPause' IS NULL)
             FROM json_each(?1) t JOIN chat_runs r ON r.session_id=t.value->>0 AND r.id=CASE
             WHEN t.value->>1 THEN
               (SELECT e.run_id FROM chat_entries e WHERE e.session_id=t.value->>0 AND e.role='user' ORDER BY e.sequence DESC LIMIT 1)
             ELSE t.value->>0 END"
        )?;
        let mut rows = stmt.query([serde_json::to_string(&tasks).map_err(storage_error)?])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            let status: String = row.get(2)?;
            items.push(TaskRun {
                session_id: row.get(0)?,
                run_id: row.get(1)?,
                status: ChatStatus::deserialize(serde_json::Value::String(status))
                    .map_err(storage_error)?,
                agents: row.get(3)?,
                errors: row.get(4)?,
            });
        }
        Ok(items)
    }
}
