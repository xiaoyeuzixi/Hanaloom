use crate::{
    AppError, Command, ModelEntry, Mutation, Project, Snapshot, ToolInstallation, ToolOperation,
    ToolOperationKind, ToolOutcome, validate_member_edits,
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DATABASE_NAME: &str = "hanaloom.db";
const SCHEMA_VERSION: u32 = 3;
// SQLite 文件标识属于存储格式，产品改名不能使原有数据库失效。
const APPLICATION_ID: u32 = u32::from_be_bytes(*b"Lyra");
#[cfg(test)]
mod recovery_tests;

/// 已有安装沿用原库，避免移动 SQLite 文件或丢失尚未合并的日志。
pub fn database_path(directory: &Path) -> PathBuf {
    let current = directory.join(DATABASE_NAME);
    let previous = directory.join("lyra.db");
    if !current.exists() && previous.is_file() {
        previous
    } else {
        current
    }
}

/// 状态和事件在同一个事务内提交；入口适配层不能单独写数据库。
pub struct Store {
    pub(crate) connection: Connection,
    pub(crate) dispatch_cache: RefCell<Option<Arc<Snapshot>>>,
}

/// 手动新建与讨论转制作共用排重规则。提交失败时由外层事务回收空目录。
fn create_default_project(
    state: &mut Snapshot,
    title: &str,
    created: &mut Option<PathBuf>,
) -> Result<String, AppError> {
    if title.trim().is_empty() {
        return Err(AppError::new("invalid_title", "请填写项目名称。"));
    }
    let home = std::env::home_dir().ok_or_else(|| AppError::new("home", "无法找到用户目录。"))?;
    let root = crate::default_projects_root(&home)?;
    let path = crate::new_task_folder(&root, title)?;
    let id = uuid::Uuid::new_v4().to_string();
    state.projects.push(Project {
        id: id.clone(),
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        path: path.to_string_lossy().into_owned(),
    });
    *created = Some(path);
    Ok(id)
}

/// 只保留一个空闲连接。并发读各用独立事务，不持锁执行查询，也不阻塞写入。
pub struct ReadStore {
    path: PathBuf,
    idle: Mutex<Option<Store>>,
}

impl ReadStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            idle: Mutex::default(),
        }
    }

    pub fn read<T>(&self, read: impl FnOnce(&Store) -> Result<T, AppError>) -> Result<T, AppError> {
        let cached = self.idle.lock().map_err(storage_error)?.take();
        let store = match cached {
            Some(store) => store,
            None => Store::open_reader(&self.path)?,
        };
        let tx = store.connection.unchecked_transaction()?;
        let result = read(&store);
        tx.rollback()?;
        self.idle
            .lock()
            .map_err(storage_error)?
            .get_or_insert(store);
        result
    }
}

pub(crate) fn storage_error(_: impl std::fmt::Display) -> AppError {
    // 错误响应不携带 SQL、个人路径或用户输入，避免传播到界面与日志。
    AppError::new(
        "storage",
        "本地数据读写失败，请检查磁盘空间和目录权限后重试。",
    )
}

// 统一隐藏数据库错误细节。需要区分锁冲突等情况的调用点仍显式转换。
impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        storage_error(error)
    }
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, AppError> {
        Self::open_connection(Connection::open(path)?)
    }

    /// 读取已提交的一致快照，复杂页面查询无需阻塞写入。
    pub fn read_committed<T>(
        path: &Path,
        read: impl FnOnce(&Self) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        ReadStore::new(path.to_owned()).read(read)
    }

    fn open_reader(path: &Path) -> Result<Self, AppError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_millis(500))?;
        Ok(Self {
            connection,
            dispatch_cache: RefCell::default(),
        })
    }

    fn open_connection(mut connection: Connection) -> Result<Self, AppError> {
        connection.busy_timeout(Duration::from_secs(3))?;
        let version: u32 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(AppError::new(
                "newer_database",
                "数据由更新版本创建，请使用对应版本打开。",
            ));
        }
        let application: u32 =
            connection.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if version == 0 && application == 0 {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let occupied: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
                [],
                |row| row.get(0),
            )?;
            if occupied {
                return Err(AppError::new(
                    "unknown_database",
                    "此文件已有其他数据，无法初始化 Hanaloom。",
                ));
            }
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_state (
                    id INTEGER PRIMARY KEY CHECK (id = 1), payload TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS events (
                    revision INTEGER PRIMARY KEY, kind TEXT NOT NULL
                 );",
            )?;
            let initial = serde_json::to_string(&Snapshot::default()).map_err(storage_error)?;
            tx.execute("INSERT OR IGNORE INTO app_state VALUES (1, ?1)", [initial])?;
            install_schema(tx)?;
        } else if application == APPLICATION_ID && matches!(version, 1 | 2) {
            // 包含已提交的 WAL 内容；备份校验通过才升级业务表。
            let path = connection.path().ok_or_else(|| storage_error("path"))?;
            let backup = format!("{path}.v{version}-{}.bak", uuid::Uuid::new_v4());
            connection.execute("VACUUM INTO ?1", [&backup])?;
            let copy = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let check: String = copy.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
            if check != "ok" {
                return Err(AppError::new(
                    "backup_failed",
                    "本地备份校验失败，数据未升级。",
                ));
            }
            Self::snapshot_from(&copy)?;
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let actual: u32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if actual == version {
                if actual == 1 {
                    tx.execute_batch(crate::peers::RECEIPTS)?;
                }
                tx.execute_batch(crate::git_work::studio::SCHEMA)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            } else if actual != SCHEMA_VERSION {
                return Err(storage_error("version"));
            }
            tx.commit()?;
        } else if application != APPLICATION_ID || version != SCHEMA_VERSION {
            return Err(AppError::new(
                "unknown_database",
                "此文件不属于当前版本的 Hanaloom。",
            ));
        }
        // 会话持续落库时，窗口和 MCP 的查询也能读取各自已提交的快照。
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
        // 派生索引可由旧版直接使用。整批安装或回滚，已齐全时不申请写锁。
        let tx = connection.transaction()?;
        tx.execute_batch(crate::peers::LOOKUPS)?;
        tx.execute_batch(crate::chat::queue::SCHEMA)?;
        tx.execute_batch(crate::git_work::studio::SCHEMA)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS previous_preset_catalog (id INTEGER PRIMARY KEY CHECK(id=1), payload TEXT NOT NULL)")?;
        tx.commit()?;
        Ok(Self {
            connection,
            dispatch_cache: RefCell::default(),
        })
    }
}

fn install_schema(tx: rusqlite::Transaction<'_>) -> Result<(), AppError> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS dispatch_state ON app_state(
            json_extract(payload,'$.maxConcurrentRuns'),json_extract(payload,'$.revision')
        );",
    )?;
    tx.execute_batch(crate::chat::SCHEMA)?;
    tx.execute_batch(crate::usage::SCHEMA)?;
    tx.execute_batch(crate::accounts::SCHEMA)?;
    tx.execute_batch(crate::peers::SCHEMA)?;
    tx.execute_batch(crate::peers::RECEIPTS)?;
    crate::mcp::install(&tx)?;
    tx.execute_batch(crate::extensions::SCHEMA)?;
    tx.execute_batch(crate::research::SCHEMA)?;
    tx.execute_batch(crate::control_history::SCHEMA)?;
    tx.execute_batch(crate::git_work::studio::SCHEMA)?;
    tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit().map_err(storage_error)
}

impl Store {
    pub fn snapshot(&self) -> Result<Snapshot, AppError> {
        Self::snapshot_from(&self.connection)
    }

    /// 只读事务和运行入口按版本复用已提交的配置。写事务内的临时修改不能进入缓存。
    pub fn dispatch_snapshot(&self) -> Result<Arc<Snapshot>, AppError> {
        if !self.connection.is_autocommit() && !self.connection.is_readonly(rusqlite::MAIN_DB)? {
            return self.snapshot().map(Arc::new);
        }
        self.committed_snapshot()
    }

    /// 仅供已确认尚未改写配置的事务使用，绝不能缓存可能回滚的 app_state。
    pub(crate) fn committed_snapshot(&self) -> Result<Arc<Snapshot>, AppError> {
        let mut cache = self.dispatch_cache.borrow_mut();
        let state = Self::dispatch_snapshot_from(&self.connection, cache.as_ref())?;
        *cache = Some(Arc::clone(&state));
        Ok(state)
    }

    pub(crate) fn dispatch_snapshot_from(
        db: &Connection,
        cached: Option<&Arc<Snapshot>>,
    ) -> Result<Arc<Snapshot>, AppError> {
        if let Some(state) = cached
            && Self::dispatch_settings(db)?.1 == state.revision
        {
            return Ok(Arc::clone(state));
        }
        Self::snapshot_from(db).map(Arc::new)
    }

    /// 从同一份快照的覆盖索引读取，避免每次启动都解析所有会话和模型。
    pub(crate) fn dispatch_settings(db: &Connection) -> Result<(u32, u32), AppError> {
        db.prepare_cached(
            "SELECT json_extract(payload,'$.maxConcurrentRuns'),json_extract(payload,'$.revision')
             FROM app_state INDEXED BY dispatch_state LIMIT 1",
        )
        .and_then(|mut stmt| stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?))))
        .map_err(storage_error)
    }

    pub fn snapshot_if_changed(&self, known: Option<u32>) -> Result<Option<Snapshot>, AppError> {
        if let Some(revision) = known
            && Self::dispatch_settings(&self.connection)?.1 == revision
        {
            return Ok(None);
        }
        self.snapshot().map(Some)
    }

    /// 本机探测结果只更新目录事实，应用的安装和卸载记录独立保存。
    pub fn observe_local_tools(
        &mut self,
        mut tools: Vec<ToolInstallation>,
    ) -> Result<(Snapshot, bool), AppError> {
        tools.sort_unstable_by(|a, b| a.runtime_id.cmp(&b.runtime_id));
        let tx = self.connection.transaction()?;
        let mut state = Self::snapshot_from(&tx)?;
        let changed = state.local_installations != tools;
        if changed {
            state.local_installations = tools;
            commit_snapshot(&tx, &mut state, "tool.local_detected")?;
        }
        tx.commit()?;
        Ok((state, changed))
    }

    pub(crate) fn snapshot_from(db: &Connection) -> Result<Snapshot, AppError> {
        db.query_row("SELECT payload FROM app_state WHERE id = 1", [], |r| {
            Ok(serde_json::from_slice(r.get_ref(0)?.as_bytes()?))
        })?
        .map_err(storage_error)
    }

    pub fn apply(&mut self, mutation: Mutation) -> Result<Snapshot, AppError> {
        self.apply_with_removed_sessions(mutation)
            .map(|(state, _)| state)
    }

    /// 只登记本次运行在授权根中新建的直接子目录。默认根由宿主提供，不能由工具参数指定。
    pub fn register_subproject(
        &mut self,
        run_id: &str,
        path: &Path,
        default_root: Option<&Path>,
    ) -> Result<(Project, u32), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::snapshot_from(&tx)?;
        let project = Self::agent_project(&tx, &mut state, run_id, path, default_root)?;
        commit_snapshot(&tx, &mut state, "project.created")?;
        tx.commit()?;
        Ok((project, state.revision))
    }

    fn agent_project(
        tx: &Connection,
        state: &mut Snapshot,
        run_id: &str,
        path: &Path,
        default_root: Option<&Path>,
    ) -> Result<Project, AppError> {
        let denied = || {
            AppError::new(
                "project_scope",
                "只能在本次授权的项目或默认目录下创建项目。",
            )
        };
        let run = crate::chat::load_run(tx, run_id)?
            .filter(|run| {
                run.status == crate::ChatStatus::Running
                    && run.peer.is_none()
                    && run.member.permission != crate::PermissionMode::ReadOnly
            })
            .ok_or_else(denied)?;
        let parent = if run.project_id.is_empty() {
            default_root.ok_or_else(denied)?
        } else {
            Path::new(
                &state
                    .projects
                    .iter()
                    .find(|p| p.id == run.project_id)
                    .ok_or_else(denied)?
                    .path,
            )
        };
        let path = path.canonicalize().map_err(storage_error)?;
        if !path.is_dir()
            || path.parent() != Some(parent)
            || state
                .projects
                .iter()
                .chain(&state.archived_projects)
                .any(|p| Path::new(&p.path) == path)
        {
            return Err(denied());
        }
        let project = Project {
            id: uuid::Uuid::new_v4().to_string(),
            name: path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(denied)?
                .to_owned(),
            path: path.to_str().ok_or_else(denied)?.to_owned(),
        };
        state.projects.push(project.clone());
        Ok(project)
    }

    /// 新项目、团队归属和任务一起提交。来源取自真实运行，保存不会启动任何成员。
    pub fn save_agent_task(
        &mut self,
        run_id: &str,
        revision: u32,
        team_id: Option<&str>,
        mut session: crate::Session,
        mut task: crate::WorkTask,
        created: Option<(&Path, &Path)>,
    ) -> Result<Snapshot, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::snapshot_from(&tx)?;
        let run = crate::chat::load_run(&tx, run_id)?
            .filter(|r| {
                r.status == crate::ChatStatus::Running
                    && r.peer.is_none()
                    && state.revision == revision
            })
            .ok_or_else(|| AppError::new("conflict", "会话已停止或配置已改变，请核对后再保存。"))?;
        validate_session_name(&session.id, &session.title)?;
        if let Some((root, path)) = created {
            session.project_id = Self::agent_project(&tx, &mut state, run_id, path, Some(root))?.id;
        }
        validate_chat_project(&state, &session.project_id)?;
        if let Some(id) = team_id {
            let team = state
                .teams
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or_else(|| AppError::new("team_missing", "团队已移除。"))?;
            if team.project_id.is_empty() {
                team.project_id.clone_from(&session.project_id);
            }
        }
        task.source = Some(crate::TaskSource {
            session_id: run.session_id,
            run_id: run.id,
        });
        state.save_task(&tx, session, task)?;
        commit_snapshot(&tx, &mut state, "task.saved")?;
        tx.commit()?;
        Ok(state)
    }

    /// 返回同一事务实际删除的会话，供桌面清理对应的本机输入草稿。
    pub fn apply_with_removed_sessions(
        &mut self,
        mutation: Mutation,
    ) -> Result<(Snapshot, Vec<crate::DeletionEntry>), AppError> {
        let mut created = None;
        let result = self.apply_transaction(mutation, &mut created);
        if result.is_err()
            && let Some(path) = created
        {
            // 仅回收本次独占创建、仍为空的目录。数据库提交失败也走相同的回滚路径。
            let _ = std::fs::remove_dir(path);
        }
        result
    }

    fn apply_transaction(
        &mut self,
        mutation: Mutation,
        created: &mut Option<std::path::PathBuf>,
    ) -> Result<(Snapshot, Vec<crate::DeletionEntry>), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::snapshot_from(&tx)?;
        // 定位发言或进入刚启动的任务时，成员可能同时推进修订号。只允许在原导航位置上完成跳转。
        let current = match &mutation.command {
            Command::OpenSession {
                origin: Some(from), ..
            } => {
                from.view == state.view
                    && from.session_id == state.active_session_id
                    && from.draft_id.as_deref() == state.chat_draft.as_ref().map(|d| d.id.as_str())
            }
            _ => state.revision == mutation.expected_revision,
        };
        if !current {
            return Err(AppError::new(
                "conflict",
                "配置已发生变化。你的输入已保留，请刷新状态后再保存。",
            ));
        }
        let mut removed = Vec::new();
        let kind = match mutation.command {
            Command::SaveTeam { team } => {
                state.save_team(team)?;
                "team.saved"
            }
            Command::DeleteTeam { team_id } => {
                let index = state
                    .teams
                    .iter()
                    .position(|t| t.id == team_id)
                    .ok_or_else(|| AppError::new("team_missing", "团队已移除。"))?;
                state.teams.remove(index);
                "team.deleted"
            }
            Command::SaveTask { session, mut task } => {
                validate_session_name(&session.id, &session.title)?;
                validate_chat_project(&state, &session.project_id)?;
                task.source = state
                    .tasks
                    .iter()
                    .find(|t| t.session_id == session.id)
                    .and_then(|t| t.source.clone());
                state.save_task(&tx, session, task)?;
                "task.saved"
            }
            Command::ConfirmProduction {
                discussion,
                proposal,
                mut session,
                mut task,
            } => {
                let approved = state.check_production(&tx, &discussion, proposal)?;
                validate_session_name(&session.id, &session.title)?;
                validate_chat_project(&state, &session.project_id)?;
                if task.mode != crate::TaskMode::Create
                    || task.start_members.is_empty()
                    || state.sessions.iter().any(|s| s.id == session.id)
                {
                    return Err(AppError::new(
                        "invalid_production",
                        "请核对本次制作成员与任务。",
                    ));
                }
                // 制作以所有人实际审阅的原文为准，不能由页面临时替换成未讨论的内容。
                if task.goal != approved {
                    return Err(AppError::new(
                        "discussion_changed",
                        "方案有变化，请先交给团队讨论。",
                    ));
                }
                task.source = Some(discussion);
                if session.project_id.is_empty() {
                    session.project_id =
                        create_default_project(&mut state, &session.title, created)?;
                }
                state.save_task(&tx, session, task)?;
                "task.saved"
            }
            Command::CreateProject { title } => {
                state.active_project_id =
                    Some(create_default_project(&mut state, &title, created)?);
                "project.created"
            }
            Command::AddProject { path } => {
                let input = Path::new(&path);
                if !input.is_absolute() || !input.is_dir() {
                    return Err(AppError::new("invalid_path", "请选择存在的项目文件夹。"));
                }
                let canonical = std::fs::canonicalize(input).map_err(storage_error)?;
                let path = canonical
                    .to_str()
                    .ok_or_else(|| AppError::new("invalid_path", "项目路径不是有效 Unicode。"))?
                    .to_owned();
                let name = canonical
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("项目")
                    .to_owned();
                let existing_id = state
                    .projects
                    .iter()
                    .find(|p| p.path == path)
                    .map(|p| p.id.clone());
                if state.archived_projects.iter().any(|p| p.path == path) {
                    return Err(AppError::new(
                        "archived",
                        "项目已归档，请在「全部会话 → 已归档」中恢复。",
                    ));
                }
                if let Some(id) = existing_id {
                    if state.active_project_id.as_ref() == Some(&id) {
                        return Ok((state, removed));
                    }
                    state.active_project_id = Some(id);
                } else {
                    let id = uuid::Uuid::new_v4().to_string();
                    state.active_project_id = Some(id.clone());
                    state.projects.push(Project { id, name, path });
                }
                "project.opened"
            }
            Command::SetProjectArchived {
                project_id,
                archived,
            } => {
                crate::library::archive_project(&tx, &mut state, &project_id, archived)?;
                "project.archive_changed"
            }
            Command::DeleteProject {
                project_id,
                confirmed,
            } => {
                if !confirmed {
                    return Err(AppError::new(
                        "confirmation_required",
                        "请先确认永久删除此项目记录。",
                    ));
                }
                crate::library::delete_project(&tx, &mut state, &project_id)?;
                "project.deleted"
            }
            Command::SetSessionArchived {
                session_id,
                archived,
            } => {
                crate::library::archive_session(&tx, &mut state, &session_id, archived)?;
                "session.archive_changed"
            }
            Command::RenameSession { session_id, title } => {
                validate_session_name(&session_id, &title)?;
                crate::library::ensure_session_open(&tx, &state, &session_id)?;
                let session = state
                    .sessions
                    .iter_mut()
                    .find(|s| s.id == session_id)
                    .ok_or_else(|| AppError::new("session_missing", "请选择已保存的普通会话。"))?;
                session.title = title.trim().into();
                "session.renamed"
            }
            Command::DeleteSession {
                session_id,
                confirmed_sessions,
            } => {
                removed = crate::library::delete_session(
                    &tx,
                    &mut state,
                    &session_id,
                    &confirmed_sessions,
                )?;
                "session.deleted"
            }
            Command::SetTheme { theme } => {
                state.theme = theme;
                "theme.changed"
            }
            Command::SetLanguage { language } => {
                state.language = language;
                "appearance.language_changed"
            }
            Command::SetReducedMotion { enabled } => {
                state.reduced_motion = enabled;
                "appearance.motion_changed"
            }
            Command::SetWindowCloseBehavior { behavior } => {
                state.window_close_behavior = behavior;
                "window.close_behavior_changed"
            }
            Command::SetDesktopTools { settings } => {
                state.desktop_tools = settings;
                "tools.desktop_settings_changed"
            }
            Command::SetMaxConcurrentRuns { limit } => {
                state.max_concurrent_runs = crate::RunLimit::try_from(limit)?;
                "run.capacity_changed"
            }
            Command::SetAccountEnabled { id, enabled } => {
                if !state.account_exists(&id)
                    && !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM linked_quota_account WHERE id=?1)",
                        [&id],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    return Err(AppError::new("account_missing", "账号已移除。"));
                }
                state.accounts.disabled.retain(|key| key != &id);
                if !enabled {
                    state.accounts.disabled.push(id);
                }
                "accounts.policy_changed"
            }
            Command::SetAccountLabel { id, mut label } => {
                if !state.account_exists(&id)
                    && !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM linked_quota_account WHERE id=?1)",
                        [&id],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    return Err(AppError::new("account_missing", "账号已移除。"));
                }
                label.name = label.name.trim().into();
                if label.name.chars().count() > 80
                    || label.tags.len() > 12
                    || label.tags.iter().any(|t| t.chars().count() > 32)
                {
                    return Err(AppError::new(
                        "account_label",
                        "别名最多 80 字，可设 12 个标签，每个最多 32 字。",
                    ));
                }
                label.tags.retain(|t| !t.trim().is_empty());
                if label.name.is_empty() && label.tags.is_empty() {
                    state.accounts.labels.remove(&id);
                } else {
                    state.accounts.labels.insert(id, label);
                }
                "accounts.labels_changed"
            }
            Command::SaveLoginProfile { mut profile } => {
                let valid_id = profile
                    .id
                    .strip_prefix("codex:login:")
                    .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
                let dir = Path::new(&profile.directory);
                if !valid_id
                    || profile.name.trim().is_empty()
                    || profile.name.chars().count() > 80
                    || !dir.is_absolute()
                    || !dir.is_dir()
                {
                    return Err(AppError::new(
                        "invalid_account",
                        "请填写名称并选择已有的 Codex 登录目录。",
                    ));
                }
                let path = dir.canonicalize().map_err(storage_error)?;
                if state
                    .accounts
                    .profiles
                    .iter()
                    .any(|p| p.id != profile.id && Path::new(&p.directory) == path)
                {
                    return Err(AppError::new("duplicate_account", "此登录目录已经添加。"));
                }
                profile.directory = path.to_string_lossy().into_owned();
                if let Some(old) = state
                    .accounts
                    .profiles
                    .iter_mut()
                    .find(|p| p.id == profile.id)
                {
                    if old.directory != profile.directory {
                        tx.execute("DELETE FROM account_quota WHERE id=?1", [&profile.id])?;
                    }
                    *old = profile;
                } else {
                    state.accounts.profiles.push(profile);
                }
                "accounts.profile_saved"
            }
            Command::RemoveLoginProfile { id } => {
                if !state.accounts.profiles.iter().any(|p| p.id == id) {
                    return Err(AppError::new("account_missing", "请选择已添加的登录目录。"));
                }
                state.accounts.forget(&id);
                tx.execute("DELETE FROM account_quota WHERE id=?1", [&id])?;
                "accounts.profile_removed"
            }
            Command::SaveSession { session } => {
                crate::peers::require_user_session(&tx, &session.id)?;
                crate::chat::ensure_idle(&tx, &session.id)?;
                if let Some(old) = state.sessions.iter().find(|s| s.id == session.id) {
                    if old.archived != session.archived {
                        crate::library::archive_session(
                            &tx,
                            &mut state,
                            &session.id,
                            session.archived,
                        )?;
                    } else {
                        crate::library::ensure_session_open(&tx, &state, &session.id)?;
                    }
                }
                validate_session_name(&session.id, &session.title)?;
                validate_chat_project(&state, &session.project_id)?;
                let previous = state.sessions.iter().find(|s| s.id == session.id);
                validate_member_edits(
                    &session.members,
                    &state,
                    previous.map(|s| s.members.as_slice()),
                )?;
                if state
                    .tasks
                    .iter()
                    .any(|t| t.session_id == session.id && t.mode.read_only())
                    && session.members[0].permission != crate::PermissionMode::ReadOnly
                {
                    return Err(AppError::new(
                        "discussion_read_only",
                        "讨论会话始终只读。请另建任务开始制作。",
                    ));
                }
                if let Some(existing) = state.sessions.iter_mut().find(|s| s.id == session.id) {
                    *existing = session;
                } else {
                    state.sessions.push(session);
                }
                "session.saved"
            }
            Command::SelectProject { project_id } => {
                if !state.projects.iter().any(|p| p.id == project_id) {
                    return Err(AppError::new(
                        "project_missing",
                        "项目不存在，请先添加文件夹。",
                    ));
                }
                state.active_project_id = Some(project_id);
                "project.selected"
            }
            Command::Navigate { view } => {
                state.navigate(view);
                "view.changed"
            }
            Command::SetSettingsTab { tab } => {
                state.settings_tab = tab;
                "settings.tab_changed"
            }
            Command::OpenSession { session_id, .. } => {
                if !state.sessions.iter().any(|s| s.id == session_id) {
                    return Err(AppError::new("session_missing", "会话不存在，请刷新列表。"));
                }
                state.open_session(session_id);
                "session.opened"
            }
            Command::SetSessionProject {
                session_id,
                project_id,
            } => {
                validate_chat_project(&state, &project_id)?;
                crate::library::ensure_session_open(&tx, &state, &session_id)?;
                if let Some(session) = state.sessions.iter_mut().find(|s| s.id == session_id) {
                    crate::chat::ensure_idle(&tx, &session_id)?;
                    session.project_id = project_id;
                } else if let Some(draft) = state.chat_draft.as_mut().filter(|d| d.id == session_id)
                {
                    draft.project_id = project_id;
                } else {
                    return Err(AppError::new("session_missing", "会话已切换，请重新打开。"));
                }
                "session.project_changed"
            }
            Command::NewChat { project_id } => {
                let project_id = project_id.unwrap_or_default();
                validate_chat_project(&state, &project_id)?;
                state.navigate(crate::View::Chat);
                state.chat_draft = Some(crate::ChatDraft {
                    id: uuid::Uuid::new_v4().to_string(),
                    project_id,
                });
                state.active_session_id = None;
                "session.new"
            }
            Command::SetToolEnabled {
                runtime_id,
                enabled,
            } => {
                validate_runtime_id(&runtime_id)?;
                crate::chat::ensure_runtime_idle(&tx, &runtime_id)?;
                if state
                    .tool_operations
                    .iter()
                    .any(|o| !o.finished && o.runtime_id == runtime_id)
                {
                    return Err(AppError::new(
                        "tool_busy",
                        "请等待此工具的安装、更新或卸载完成。",
                    ));
                }
                state.disabled_runtimes.retain(|id| id != &runtime_id);
                if !enabled {
                    state.disabled_runtimes.push(runtime_id);
                }
                "tool.enabled.changed"
            }
            Command::RecordToolUpdates { updates } => {
                for update in updates {
                    validate_runtime_id(&update.runtime_id)?;
                    if update.message.len() > 1000
                        || update
                            .latest_version
                            .as_ref()
                            .is_some_and(|v| v.len() > 100)
                    {
                        return Err(AppError::new("invalid_update", "工具版本信息无效。"));
                    }
                    if let Some(old) = state
                        .tool_updates
                        .iter_mut()
                        .find(|u| u.runtime_id == update.runtime_id)
                    {
                        *old = update;
                    } else {
                        state.tool_updates.push(update);
                    }
                }
                "tool.updates.checked"
            }
            Command::RemoveToolInstallation { runtime_id } => {
                remove_tool_installation(&tx, &mut state, runtime_id)?;
                "tool.uninstalled"
            }
            Command::RecordToolOperation { operation } => {
                record_tool_operation(&tx, &mut state, operation)?;
                "tool.operation.changed"
            }
            Command::SetSearchConnection { connection } => {
                state.search = connection;
                "search.connection_changed"
            }
            Command::ActivateTool { installation } => {
                activate_tool(&mut state, installation)?;
                "tool.activated"
            }
            Command::AssignToolModels { mut assignment } => {
                if crate::agent_adapter(&assignment.runtime_id).is_none()
                    || assignment.provider_ids.len() > 200
                    || assignment.provider_ids.iter().any(|id| {
                        !state
                            .providers
                            .iter()
                            .any(|p| &p.id == id && crate::provider_assignable(p))
                    })
                {
                    return Err(AppError::new(
                        "invalid_assignment",
                        "只能分配自己添加的模型服务；工具已有模型仅供原工具使用。",
                    ));
                }
                assignment.provider_ids.sort();
                assignment.provider_ids.dedup();
                if let Some(old) = state
                    .tool_models
                    .iter_mut()
                    .find(|b| b.runtime_id == assignment.runtime_id)
                {
                    *old = assignment;
                } else {
                    state.tool_models.push(assignment);
                }
                "tool.models.changed"
            }
            Command::ConfigureModel { settings } => {
                let provider = state
                    .providers
                    .iter()
                    .find(|p| {
                        p.id == settings.provider_id
                            && p.models.iter().any(|m| m.id == settings.model_id)
                    })
                    .ok_or_else(|| {
                        AppError::new("invalid_model_settings", "请选择当前服务中的有效模型。")
                    })?;
                crate::reasoning::validate_binding(
                    &settings,
                    &provider.protocol,
                    state.catalog_entries(),
                )?;
                if settings
                    .context_window
                    .is_some_and(|n| !(1024..=100_000_000).contains(&n))
                {
                    return Err(AppError::new(
                        "invalid_model_settings",
                        "请选择有效模型；上下文需填写 1,024 至 100,000,000 个 token，或留空使用默认值。",
                    ));
                }
                if let Some(old) = state.model_settings.iter_mut().find(|s| {
                    s.provider_id == settings.provider_id && s.model_id == settings.model_id
                }) {
                    *old = settings;
                } else {
                    state.model_settings.push(settings);
                }
                "model.settings.changed"
            }
            Command::AssignProviderTools {
                provider_id,
                runtime_ids,
            } => {
                assign_provider_tools(&mut state, &provider_id, runtime_ids)?;
                "tool.models.changed"
            }
            Command::SaveProvider {
                provider,
                runtime_ids,
            } => {
                if uuid::Uuid::parse_str(&provider.id).is_err()
                    || provider.name.trim().is_empty()
                    || provider.name.chars().count() > 80
                    || provider.base_url.len() > 2048
                {
                    return Err(AppError::new(
                        "invalid_provider",
                        "服务名称、地址或模型数量不符合要求。",
                    ));
                }
                validate_provider_models(&provider.models)?;
                let provider_id = provider.id.clone();
                if let Some(old) = state.providers.iter_mut().find(|p| p.id == provider.id) {
                    if old.base_url != provider.base_url
                        || old.protocol != provider.protocol
                        || old.auth_kind != provider.auth_kind
                        || old.credential != provider.credential
                    {
                        tx.execute("DELETE FROM account_quota WHERE id=?1", [&provider.id])?;
                    }
                    *old = provider;
                } else {
                    state.providers.push(provider);
                }
                if let Some(runtime_ids) = runtime_ids {
                    assign_provider_tools(&mut state, &provider_id, runtime_ids)?;
                }
                "provider.saved"
            }
            Command::RemoveProvider { provider_id } => {
                let index = state
                    .providers
                    .iter()
                    .position(|p| p.id == provider_id)
                    .ok_or_else(|| AppError::new("provider_missing", "服务已移除，请刷新设置。"))?;
                if !crate::provider_assignable(&state.providers[index]) {
                    return Err(AppError::new(
                        "native_readonly",
                        "原工具的连接由该工具管理，只能移除手动添加的模型服务。",
                    ));
                }
                // 保留成员原先选定的标识，避免空模型在下次启动时改用工具默认账号。
                state.providers.remove(index);
                state.accounts.forget(&provider_id);
                tx.execute("DELETE FROM account_quota WHERE id=?1", [&provider_id])?;
                for binding in &mut state.tool_models {
                    binding.provider_ids.retain(|id| id != &provider_id);
                }
                state
                    .model_settings
                    .retain(|s| s.provider_id != provider_id);
                "provider.removed"
            }
        };
        commit_snapshot(&tx, &mut state, kind)?;
        tx.commit()?;
        Ok((state, removed))
    }

    /// 验证后的版本切换与成功回执一次提交，重启不会把已激活的安装记为中断。
    pub fn finish_tool_operation(
        &mut self,
        id: &str,
        outcome: ToolOutcome,
    ) -> Result<Snapshot, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::snapshot_from(&tx)?;
        let index = state
            .tool_operations
            .iter()
            .position(|operation| operation.id == id && !operation.finished)
            .ok_or_else(|| AppError::new("tool_operation_missing", "没有找到进行中的工具操作。"))?;
        let pending = &state.tool_operations[index];
        let message = match (pending.kind, outcome) {
            (Some(ToolOperationKind::Install), ToolOutcome::Managed(installation))
                if installation.runtime_id == pending.runtime_id =>
            {
                activate_tool(&mut state, installation)?;
                "安装验证通过。"
            }
            (Some(ToolOperationKind::Install), ToolOutcome::System(tool))
                if tool.runtime_id == pending.runtime_id && tool.usable() =>
            {
                state
                    .local_installations
                    .retain(|i| i.runtime_id != tool.runtime_id);
                state.local_installations.push(tool);
                state
                    .local_installations
                    .sort_unstable_by(|a, b| a.runtime_id.cmp(&b.runtime_id));
                "运行环境已就绪，已复用系统安装。"
            }
            (Some(ToolOperationKind::Uninstall), ToolOutcome::Removed) => {
                let runtime_id = pending.runtime_id.clone();
                remove_tool_installation(&tx, &mut state, runtime_id)?;
                "已卸载应用内版本并停用。"
            }
            _ => {
                return Err(AppError::new(
                    "invalid_operation",
                    "工具操作与安装结果不一致。",
                ));
            }
        };
        let operation = &mut state.tool_operations[index];
        operation.finished = true;
        operation.phase = "completed".into();
        operation.error_code = None;
        operation.message = message.into();
        commit_snapshot(&tx, &mut state, "tool.operation.changed")?;
        tx.commit()?;
        Ok(state)
    }
}

pub(crate) fn validate_provider_models(models: &[ModelEntry]) -> Result<(), AppError> {
    if models.len() > 5000 {
        return Err(AppError::new(
            "invalid_provider",
            "服务模型数量不能超过 5,000。",
        ));
    }
    if models
        .iter()
        .any(|model| model.id.trim().is_empty() || model.id.len() > 512)
    {
        return Err(AppError::new("invalid_model", "模型 ID 不能为空或过长。"));
    }
    Ok(())
}

pub(crate) fn record_tool_operation(
    db: &Connection,
    state: &mut Snapshot,
    operation: ToolOperation,
) -> Result<(), AppError> {
    if uuid::Uuid::parse_str(&operation.id).is_err()
        || operation.runtime_id.len() > 200
        || operation.message.len() > 1000
    {
        return Err(AppError::new(
            "invalid_operation",
            "工具操作标识或说明无效。",
        ));
    }
    if !operation.finished {
        crate::chat::ensure_runtime_idle(db, &operation.runtime_id)?;
        if state
            .tool_operations
            .iter()
            .any(|o| !o.finished && o.runtime_id == operation.runtime_id && o.id != operation.id)
        {
            return Err(AppError::new("tool_busy", "此工具已有进行中的操作。"));
        }
    }
    if let Some(old) = state
        .tool_operations
        .iter_mut()
        .find(|o| o.id == operation.id)
    {
        *old = operation;
    } else {
        state.tool_operations.push(operation);
    }
    if state.tool_operations.len() > 100 {
        let mut excess = state.tool_operations.len() - 100;
        state.tool_operations.retain(|operation| {
            if excess > 0 && operation.finished {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }
    Ok(())
}

fn activate_tool(state: &mut Snapshot, installation: ToolInstallation) -> Result<(), AppError> {
    if installation.runtime_id.is_empty()
        || installation.runtime_id.len() > 200
        || installation.version.len() > 100
        || !Path::new(&installation.entry).is_file()
    {
        return Err(AppError::new(
            "invalid_installation",
            "工具尚未通过安装验证。",
        ));
    }
    state
        .tool_updates
        .retain(|u| u.runtime_id != installation.runtime_id);
    if let Some(old) = state
        .installations
        .iter_mut()
        .find(|i| i.runtime_id == installation.runtime_id)
    {
        *old = installation;
    } else {
        state.installations.push(installation);
    }
    Ok(())
}

fn remove_tool_installation(
    tx: &rusqlite::Transaction<'_>,
    state: &mut Snapshot,
    runtime_id: String,
) -> Result<(), AppError> {
    validate_runtime_id(&runtime_id)?;
    crate::chat::ensure_runtime_idle(tx, &runtime_id)?;
    state.installations.retain(|i| i.runtime_id != runtime_id);
    state.tool_updates.retain(|u| u.runtime_id != runtime_id);
    if !state.disabled_runtimes.contains(&runtime_id) {
        state.disabled_runtimes.push(runtime_id);
    }
    Ok(())
}

fn validate_runtime_id(id: &str) -> Result<(), AppError> {
    if id.is_empty()
        || id.len() > 200
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:./".contains(&b))
    {
        return Err(AppError::new(
            "invalid_runtime",
            "请选择有效的 Agent 工具。",
        ));
    }
    Ok(())
}

fn assign_provider_tools(
    state: &mut Snapshot,
    provider_id: &str,
    mut runtime_ids: Vec<String>,
) -> Result<(), AppError> {
    if !state
        .providers
        .iter()
        .any(|p| p.id == provider_id && crate::provider_assignable(p))
        || runtime_ids.len() > 200
        || runtime_ids
            .iter()
            .any(|id| crate::agent_adapter(id).is_none())
    {
        return Err(AppError::new(
            "invalid_assignment",
            "请选择有效的 Agent；只有自己添加的模型服务可以分配。",
        ));
    }
    runtime_ids.sort();
    runtime_ids.dedup();
    for binding in &mut state.tool_models {
        binding.provider_ids.retain(|id| id != provider_id);
    }
    for runtime_id in runtime_ids {
        add_provider_binding(state, provider_id, &runtime_id)?;
    }
    Ok(())
}

/// 调用方已核对工具与服务的归属。保留现有顺序，仅补入缺少的分配。
pub(crate) fn add_provider_binding(
    state: &mut Snapshot,
    provider_id: &str,
    runtime_id: &str,
) -> Result<bool, AppError> {
    if let Some(binding) = state
        .tool_models
        .iter_mut()
        .find(|b| b.runtime_id == runtime_id)
    {
        if binding.provider_ids.iter().any(|id| id == provider_id) {
            return Ok(false);
        }
        if binding.provider_ids.len() >= 200 {
            return Err(AppError::new(
                "invalid_assignment",
                "此工具已分配过多服务。",
            ));
        }
        binding.provider_ids.push(provider_id.into());
    } else {
        state.tool_models.push(crate::ToolModels {
            runtime_id: runtime_id.into(),
            provider_ids: vec![provider_id.into()],
        });
    }
    Ok(true)
}

pub(crate) fn commit_snapshot(
    tx: &rusqlite::Transaction<'_>,
    state: &mut Snapshot,
    kind: &str,
) -> Result<(), AppError> {
    state.revision = state
        .revision
        .checked_add(1)
        .ok_or_else(|| AppError::new("revision_limit", "数据版本已达到上限，请升级应用。"))?;
    let payload = serde_json::to_string(&state).map_err(storage_error)?;
    tx.execute("UPDATE app_state SET payload = ?1 WHERE id = 1", [payload])?;
    // 事件只保存变化类别；不重复记录目标、提示词和潜在敏感内容。
    tx.execute(
        "INSERT INTO events (revision, kind) VALUES (?1, ?2)",
        params![state.revision, kind],
    )?;
    Ok(())
}

fn validate_session_name(id: &str, title: &str) -> Result<(), AppError> {
    if uuid::Uuid::parse_str(id).is_err() || title.trim().is_empty() || title.chars().count() > 120
    {
        return Err(AppError::new(
            "invalid_session",
            "会话需要有效标识和 1 至 120 字的名称。",
        ));
    }
    Ok(())
}

fn validate_chat_project(state: &Snapshot, id: &str) -> Result<(), AppError> {
    if id.is_empty() || state.projects.iter().any(|p| p.id == id) {
        Ok(())
    } else {
        Err(AppError::new("project_missing", "项目不存在，请重新选择。"))
    }
}
